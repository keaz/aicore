//! Proofs of contract clauses with integer intervals.
//!
//! `ProofState::True` removes the check at run time, so a proof must cover
//! each value and each path that the program can have. What the prover does
//! not understand is an unknown value or a path that can be taken; it never
//! leaves anything out.

use std::collections::BTreeMap;

use crate::ast::{BinOp, UnaryOp};
use crate::const_eval::{self, IntKind};
use crate::ir;
use crate::span::Span;

/// With more paths than this through a body, the prover gives up.
const MAX_PATHS: usize = 64;

/// A condition that splits into more places than this narrows nothing.
const MAX_PLACES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProofState {
    /// The clause is true for each value and cannot panic itself.
    True,
    /// The clause is never true.
    False,
    Unknown,
}

/// What is known about an `ensures` clause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EnsuresProof {
    /// The clause is true for each value that a call returns, and cannot panic
    /// itself.
    True,
    /// The clause is false for each value, also for one that no call returns.
    AlwaysFalse,
    /// Some call returns the value at this place, and the clause is false for
    /// it.
    BrokenAt(Span),
    Unknown,
}

/// The names of the types of a program.
pub(crate) trait TypeNames {
    fn type_name(&self, id: ir::TypeId) -> Option<&str>;
}

impl TypeNames for Vec<ir::TypeDef> {
    fn type_name(&self, id: ir::TypeId) -> Option<&str> {
        let def = self.iter().find(|def| def.id == id)?;
        Some(&def.repr)
    }
}

impl TypeNames for BTreeMap<ir::TypeId, String> {
    fn type_name(&self, id: ir::TypeId) -> Option<&str> {
        self.get(&id).map(String::as_str)
    }
}

/// Proves a `requires` clause for all arguments.
pub(super) fn prove_requires(
    func: &ir::Function,
    clause: &ir::Expr,
    types: &dyn TypeNames,
) -> ProofState {
    Env::of_params(func, types).verdict(clause)
}

/// The first `requires` clause that is never true after the ones before it, so
/// no argument fulfills them together.
pub(super) fn contradicting_requires<'f>(
    func: &'f ir::Function,
    types: &dyn TypeNames,
) -> Option<&'f ir::Expr> {
    let clauses = func.requires_clauses();
    if clauses.len() < 2 {
        return None;
    }
    let mut places = vec![Env::of_params(func, types)];
    clauses.into_iter().find(|clause| {
        let split = std::mem::take(&mut places).into_iter();
        places = split.flat_map(|env| env.split(clause, true)).collect();
        if places.len() > MAX_PATHS {
            places = vec![Env::of_params(func, types)];
        }
        places.is_empty()
    })
}

/// Proves an `invariant` for all values of the fields.
pub(super) fn prove_invariant(
    fields: &[ir::Field],
    invariant: &ir::Expr,
    types: &dyn TypeNames,
) -> ProofState {
    let fields = fields.iter().map(|field| (&field.name, field.ty));
    Env::new(fields, types).verdict(invariant)
}

/// Proves an `ensures` clause for each path through the body. The body only
/// runs after each `requires` clause was true.
pub(super) fn prove_ensures(
    func: &ir::Function,
    clause: &ir::Expr,
    types: &dyn TypeNames,
) -> EnsuresProof {
    let env = Env::of_params(func, types);
    let returned = Value::of_type(func.ret_type, types);
    match env.clone().with_result(returned).verdict(clause) {
        ProofState::True => return EnsuresProof::True,
        ProofState::False => return EnsuresProof::AlwaysFalse,
        ProofState::Unknown => {}
    }

    let starts = match &func.requires {
        Some(requires) => env.split(requires, true),
        None => vec![env],
    };
    let mut paths = Vec::new();
    for start in starts {
        collect_block_paths(&func.body, start, &mut paths);
    }
    if paths.is_empty() || paths.len() > MAX_PATHS {
        return EnsuresProof::Unknown;
    }
    let mut all_true = true;
    for path in &paths {
        let value = match path.result {
            Outcome::Value(expr) => Evaluation::of_body(&path.env).int(expr),
            Outcome::Unit | Outcome::Any => None,
        };
        let result = returned.with_range(value.map(|value| value.range));
        if result.is_impossible() {
            // Each result overflows, so no call returns here.
            continue;
        }
        match path.env.clone().with_result(result).verdict(clause) {
            ProofState::True => {}
            ProofState::False if path.is_taken() => return EnsuresProof::BrokenAt(path.span),
            ProofState::False | ProofState::Unknown => all_true = false,
        }
    }
    if all_true {
        EnsuresProof::True
    } else {
        EnsuresProof::Unknown
    }
}

/// The integers from `lower` to `upper`; `None` is no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IntRange {
    lower: Option<i128>,
    upper: Option<i128>,
}

impl IntRange {
    const ALL: IntRange = IntRange {
        lower: None,
        upper: None,
    };

    fn of_kind(kind: IntKind) -> Self {
        // `IntKind::max` is too small for `UInt128`.
        let has_max = kind.signed || kind.bits < 128;
        Self {
            lower: Some(kind.min()),
            upper: has_max.then(|| kind.max()),
        }
    }

    fn exactly(value: i128) -> Self {
        Self {
            lower: Some(value),
            upper: Some(value),
        }
    }

    fn single_value(self) -> Option<i128> {
        self.lower.filter(|_| self.lower == self.upper)
    }

    fn is_empty(self) -> bool {
        matches!((self.lower, self.upper), (Some(lower), Some(upper)) if lower > upper)
    }

    fn meet(self, other: Self) -> Self {
        let tighter = |a: Option<i128>, b: Option<i128>, pick: fn(i128, i128) -> i128| match (a, b)
        {
            (Some(a), Some(b)) => Some(pick(a, b)),
            (a, b) => a.or(b),
        };
        Self {
            lower: tighter(self.lower, other.lower, i128::max),
            upper: tighter(self.upper, other.upper, i128::min),
        }
    }

    /// Whether each value of this range is in `limits`.
    fn is_within(self, limits: Self) -> bool {
        self.meet(limits) == self
    }

    // A bound that does not fit `i128` is no bound.

    fn plus(self, other: Self) -> Self {
        Self {
            lower: self
                .lower
                .zip(other.lower)
                .and_then(|(a, b)| a.checked_add(b)),
            upper: self
                .upper
                .zip(other.upper)
                .and_then(|(a, b)| a.checked_add(b)),
        }
    }

    fn minus(self, other: Self) -> Self {
        Self {
            lower: self
                .lower
                .zip(other.upper)
                .and_then(|(a, b)| a.checked_sub(b)),
            upper: self
                .upper
                .zip(other.lower)
                .and_then(|(a, b)| a.checked_sub(b)),
        }
    }

    /// `self < other`.
    fn less(self, other: Self) -> Outcomes {
        Outcomes {
            yes: !matches!((self.lower, other.upper), (Some(a), Some(b)) if a >= b),
            no: !matches!((self.upper, other.lower), (Some(a), Some(b)) if a < b),
            panics: false,
        }
    }

    fn equal(self, other: Self) -> Outcomes {
        let same_value = self.single_value().is_some() && self == other;
        Outcomes {
            yes: !self.meet(other).is_empty(),
            no: !same_value,
            panics: false,
        }
    }
}

/// What can happen when a condition runs.
#[derive(Debug, Clone, Copy)]
struct Outcomes {
    yes: bool,
    no: bool,
    panics: bool,
}

impl Outcomes {
    const ANY: Outcomes = Outcomes {
        yes: true,
        no: true,
        panics: true,
    };
    const YES_OR_NO: Outcomes = Outcomes {
        panics: false,
        ..Outcomes::ANY
    };

    fn only(value: bool) -> Self {
        Self {
            yes: value,
            no: !value,
            panics: false,
        }
    }

    fn negated(self) -> Self {
        Self {
            yes: self.no,
            no: self.yes,
            ..self
        }
    }

    /// `self && rhs`: the right side runs only after a `true`.
    fn and(self, rhs: Self) -> Self {
        Self {
            yes: self.yes && rhs.yes,
            no: self.no || (self.yes && rhs.no),
            panics: self.panics || (self.yes && rhs.panics),
        }
    }

    /// `self || rhs`: the right side runs only after a `false`.
    fn or(self, rhs: Self) -> Self {
        self.negated().and(rhs.negated()).negated()
    }

    /// `self == rhs`.
    fn equal(self, rhs: Self) -> Self {
        Self {
            yes: (self.yes && rhs.yes) || (self.no && rhs.no),
            no: (self.yes && rhs.no) || (self.no && rhs.yes),
            panics: self.panics || rhs.panics,
        }
    }

    /// Whether nothing but `value` can happen.
    fn is_only(self, value: bool) -> bool {
        self.yes == value && self.no != value && !self.panics
    }
}

/// What is known about a parameter, a field or a result.
#[derive(Debug, Clone, Copy)]
enum Value {
    /// `kind` is unknown for a type with a name of its own.
    Int {
        range: IntRange,
        kind: Option<IntKind>,
    },
    /// A `Bool`, `Char` or `String`: always equal to itself.
    Plain,
    /// A reference: the value behind it can change.
    Reference,
    /// Any other type. It can be different from itself (NaN, an own `Eq`),
    /// and code of the program can run when it is compared.
    Other,
}

impl Value {
    fn of_type(ty: ir::TypeId, types: &dyn TypeNames) -> Self {
        let name = types.type_name(ty).unwrap_or("<?>");
        match (IntKind::from_type_name(name), name) {
            (Some(kind), _) => Value::Int {
                range: IntRange::of_kind(kind),
                kind: Some(kind),
            },
            (None, "Bool" | "Char" | "String") => Value::Plain,
            (None, _) if name.starts_with("Ref[") || name.starts_with("RefMut[") => {
                Value::Reference
            }
            (None, _) => Value::Other,
        }
    }

    /// The value when it is an integer in `range` too.
    fn with_range(self, range: Option<IntRange>) -> Self {
        match (self, range) {
            (Value::Int { range, kind }, Some(other)) => Value::Int {
                range: range.meet(other),
                kind,
            },
            (Value::Other, Some(range)) => Value::Int { range, kind: None },
            (value, _) => value,
        }
    }

    fn is_impossible(self) -> bool {
        matches!(self, Value::Int { range, .. } if range.is_empty())
    }
}

/// The parameters of a function at one place of its body. Nothing can write
/// to a parameter, so a fact about one stays true.
#[derive(Debug, Clone)]
struct Env<'f> {
    values: BTreeMap<String, Value>,
    /// The conditions on the way to this place that the values do not show, and
    /// whether each one was true.
    unknown_conditions: Vec<(&'f ir::Expr, bool)>,
}

impl<'f> Env<'f> {
    fn new<'n>(
        names: impl Iterator<Item = (&'n String, ir::TypeId)>,
        types: &dyn TypeNames,
    ) -> Self {
        Self {
            values: names
                .map(|(name, ty)| (name.clone(), Value::of_type(ty, types)))
                .collect(),
            unknown_conditions: Vec::new(),
        }
    }

    fn of_params(func: &ir::Function, types: &dyn TypeNames) -> Self {
        let params = func.params.iter().map(|param| (&param.name, param.ty));
        Self::new(params, types)
    }

    /// The place of an `ensures` clause, where `result` is the returned value.
    fn with_result(mut self, result: Value) -> Self {
        self.values.insert("result".to_string(), result);
        self
    }

    /// Whether `clause` is true at this place. A clause that can panic is not
    /// always true.
    fn verdict(self, clause: &'f ir::Expr) -> ProofState {
        let can_panic = Evaluation::of_clause(clause, &self).logic(clause).panics;
        if self.clone().split(clause, true).is_empty() {
            ProofState::False
        } else if !can_panic && self.split(clause, false).is_empty() {
            ProofState::True
        } else {
            ProofState::Unknown
        }
    }

    /// The places where `cond` is `truth`: none when it cannot be, and several
    /// for `a || b`.
    fn split(self, cond: &'f ir::Expr, truth: bool) -> Vec<Self> {
        let outcomes = Evaluation::of_body(&self).logic(cond);
        if !(if truth { outcomes.yes } else { outcomes.no }) {
            return Vec::new();
        }
        match &cond.kind {
            ir::ExprKind::Unary {
                op: UnaryOp::Not,
                expr,
            } => self.split(expr, !truth),
            ir::ExprKind::Binary {
                op: op @ (BinOp::And | BinOp::Or),
                lhs,
                rhs,
            } => {
                let mut unsplit = self.clone();
                // The right side runs after this value of the left side.
                let goes_on = *op == BinOp::And;
                let mut envs = if truth == goes_on {
                    Vec::new()
                } else {
                    self.clone().split(lhs, truth)
                };
                for env in self.split(lhs, goes_on) {
                    envs.extend(env.split(rhs, truth));
                }
                if envs.len() > MAX_PLACES {
                    // `(a || b) && (c || d) && ...` doubles with each part.
                    unsplit.unknown_conditions.push((cond, truth));
                    return vec![unsplit];
                }
                envs
            }
            _ if Evaluation::of_clause(cond, &self)
                .logic(cond)
                .is_only(truth) =>
            {
                vec![self]
            }
            _ => self.narrow(cond, truth).into_iter().collect(),
        }
    }

    /// This place after a condition without `&&`, `||` and `!`. A comparison
    /// of a name with an integer literal narrows the name.
    fn narrow(mut self, cond: &'f ir::Expr, truth: bool) -> Option<Self> {
        let narrowed = name_and_range(cond, truth).and_then(|(name, range)| {
            let value = self.values.get(name)?.with_range(Some(range));
            let is_narrowed = matches!(value, Value::Int { .. });
            is_narrowed.then(|| (name.to_string(), value))
        });
        let Some((name, value)) = narrowed else {
            self.unknown_conditions.push((cond, truth));
            return Some(self);
        };
        if value.is_impossible() {
            return None;
        }
        self.values.insert(name, value);
        Some(self)
    }

    /// Whether some arguments lead to this place. Each parameter can have each
    /// of its values here, so its values show whether one simple condition can
    /// hold. Two of them can exclude each other (`a > b && b > a`), and nothing
    /// is known about a call or a product.
    fn is_reached(&self) -> bool {
        match self.unknown_conditions.as_slice() {
            [] => true,
            [(cond, truth)] => {
                let outcomes = Evaluation::of_body(self).logic(cond);
                self.is_simple(cond) && (if *truth { outcomes.yes } else { outcomes.no })
            }
            _ => false,
        }
    }

    /// Whether `cond` is a `Bool` parameter, or compares a parameter with a
    /// different one or with an integer.
    fn is_simple(&self, cond: &ir::Expr) -> bool {
        let ir::ExprKind::Binary { lhs, rhs, .. } = &cond.kind else {
            return self.param(cond).is_some();
        };
        match (self.param(lhs), self.param(rhs)) {
            (Some(left), Some(right)) => left != right,
            (Some(_), None) => int_literal(rhs).is_some(),
            (None, Some(_)) => int_literal(lhs).is_some(),
            (None, None) => false,
        }
    }

    /// The name of the parameter `expr`, when it can have each value of its type.
    fn param<'e>(&self, expr: &'e ir::Expr) -> Option<&'e str> {
        let ir::ExprKind::Var(name) = &expr.kind else {
            return None;
        };
        let value = self.values.get(name)?;
        matches!(value, Value::Int { .. } | Value::Plain).then_some(name)
    }
}

/// For `name < literal` and the like: the name and the range that it has when
/// the comparison is `truth`.
fn name_and_range(cond: &ir::Expr, truth: bool) -> Option<(&str, IntRange)> {
    let ir::ExprKind::Binary { op, lhs, rhs } = &cond.kind else {
        return None;
    };
    let (name, op, value) = match (&lhs.kind, &rhs.kind) {
        (ir::ExprKind::Var(name), _) => (name, *op, int_literal(rhs)?),
        (_, ir::ExprKind::Var(name)) => (name, flipped(*op), int_literal(lhs)?),
        _ => return None,
    };
    let op = if truth { op } else { inverted(op) };
    let (lower, upper) = match op {
        BinOp::Lt => (None, Some(value.checked_sub(1)?)),
        BinOp::Le => (None, Some(value)),
        BinOp::Gt => (Some(value.checked_add(1)?), None),
        BinOp::Ge => (Some(value), None),
        BinOp::Eq => (Some(value), Some(value)),
        _ => return None,
    };
    Some((name, IntRange { lower, upper }))
}

/// The comparison with its sides exchanged. Other operators stay.
fn flipped(op: BinOp) -> BinOp {
    match op {
        BinOp::Lt => BinOp::Gt,
        BinOp::Le => BinOp::Ge,
        BinOp::Gt => BinOp::Lt,
        BinOp::Ge => BinOp::Le,
        other => other,
    }
}

/// The opposite comparison. Other operators stay.
fn inverted(op: BinOp) -> BinOp {
    match op {
        BinOp::Lt => BinOp::Ge,
        BinOp::Le => BinOp::Gt,
        BinOp::Gt => BinOp::Le,
        BinOp::Ge => BinOp::Lt,
        BinOp::Eq => BinOp::Ne,
        BinOp::Ne => BinOp::Eq,
        other => other,
    }
}

/// The value of an integer literal or a negated one (`-5`).
fn int_literal(expr: &ir::Expr) -> Option<i128> {
    match &expr.kind {
        ir::ExprKind::Int(value, ..) => i128::try_from(*value).ok(),
        ir::ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => match &expr.kind {
            ir::ExprKind::Int(value, ..) => 0i128.checked_sub_unsigned(*value),
            _ => None,
        },
        _ => None,
    }
}

/// One way through a body to a result.
struct Path<'f> {
    env: Env<'f>,
    result: Outcome<'f>,
    /// The place of the result.
    span: Span,
}

enum Outcome<'f> {
    Value(&'f ir::Expr),
    Unit,
    /// The body has code that the prover does not follow, so the result can be
    /// any value.
    Any,
}

impl Path<'_> {
    /// Whether some call takes this path and returns.
    fn is_taken(&self) -> bool {
        self.env.is_reached()
            && match self.result {
                Outcome::Value(result) => self.gives_value(result),
                Outcome::Unit => true,
                Outcome::Any => false,
            }
    }

    /// Whether `result` has a value for some arguments that lead here.
    fn gives_value(&self, result: &ir::Expr) -> bool {
        let evaluation = Evaluation::of_clause(result, &self.env);
        match evaluation.int(result) {
            Some(number) if !number.panics => true,
            // With one operation and without other conditions, the arguments
            // give each value of the range.
            Some(number) => {
                self.env.unknown_conditions.is_empty()
                    && is_one_operation(result)
                    && !number.range.meet(evaluation.limits).is_empty()
            }
            None => has_value(result),
        }
    }
}

/// Whether `expr` is one sum, difference or negation of literals and different
/// names.
fn is_one_operation(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => matches!(expr.kind, ir::ExprKind::Var(_)),
        ir::ExprKind::Binary {
            op: BinOp::Add | BinOp::Sub,
            lhs,
            rhs,
        } => match (&lhs.kind, &rhs.kind) {
            (ir::ExprKind::Var(left), ir::ExprKind::Var(right)) => left != right,
            (ir::ExprKind::Var(_), _) => int_literal(rhs).is_some(),
            (_, ir::ExprKind::Var(_)) => int_literal(lhs).is_some(),
            _ => false,
        },
        _ => false,
    }
}

/// Whether `expr` always has a value: it has no call and no operator.
fn has_value(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Int(..)
        | ir::ExprKind::Float(..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_) => true,
        ir::ExprKind::Borrow { expr, .. } => has_value(expr),
        ir::ExprKind::FieldAccess { base, .. } => has_value(base),
        ir::ExprKind::Call { callee, args, .. } => {
            let makes_value = matches!(
                &callee.kind,
                ir::ExprKind::Var(name) if matches!(name.as_str(), "Ok" | "Err" | "Some" | "None")
            );
            makes_value && args.iter().all(has_value)
        }
        _ => false,
    }
}

fn collect_block_paths<'f>(block: &'f ir::Block, env: Env<'f>, paths: &mut Vec<Path<'f>>) {
    match &block.tail {
        _ if !block.stmts.is_empty() => paths.push(Path {
            env,
            result: Outcome::Any,
            span: block.span,
        }),
        Some(tail) => collect_expr_paths(tail, env, paths),
        None => paths.push(Path {
            env,
            result: Outcome::Unit,
            span: block.span,
        }),
    }
}

fn collect_expr_paths<'f>(expr: &'f ir::Expr, env: Env<'f>, paths: &mut Vec<Path<'f>>) {
    if paths.len() > MAX_PATHS {
        return;
    }
    match &expr.kind {
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            if !stays(cond) {
                paths.push(Path {
                    env: env.clone(),
                    result: Outcome::Any,
                    span: cond.span,
                });
            }
            for (block, truth) in [(then_block, true), (else_block, false)] {
                for env in env.clone().split(cond, truth) {
                    collect_block_paths(block, env, paths);
                }
            }
        }
        // `return e` as the last expression gives `e`.
        ir::ExprKind::Return { expr: Some(value) } => collect_expr_paths(value, env, paths),
        _ => paths.push(Path {
            env,
            result: Outcome::Value(expr),
            span: expr.span,
        }),
    }
}

/// Whether the function goes on after `expr`, when it does not panic or run
/// forever: it has no `return` and no `?`.
fn stays(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Int(..)
        | ir::ExprKind::Float(..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_) => true,
        ir::ExprKind::Unary { expr, .. } | ir::ExprKind::Borrow { expr, .. } => stays(expr),
        ir::ExprKind::FieldAccess { base, .. } => stays(base),
        ir::ExprKind::Binary { lhs, rhs, .. } => stays(lhs) && stays(rhs),
        ir::ExprKind::Call { callee, args, .. } => stays(callee) && args.iter().all(stays),
        _ => false,
    }
}

/// An integer expression.
#[derive(Debug, Clone, Copy)]
struct Number {
    /// The value, when there is one.
    range: IntRange,
    panics: bool,
}

/// The evaluation of expressions at one place.
struct Evaluation<'e> {
    env: &'e Env<'e>,
    /// Arithmetic with a result outside of these limits can panic.
    limits: IntRange,
}

impl<'e> Evaluation<'e> {
    /// Evaluates code of the body. A panic there ends the call, so no result
    /// is left to check.
    fn of_body(env: &'e Env) -> Self {
        Self {
            env,
            limits: IntRange::ALL,
        }
    }

    /// Evaluates a clause. It proves nothing when it panics itself: the type
    /// of its arithmetic is the one of a name, a literal with a suffix or
    /// `Int`, so a result must fit all of them.
    fn of_clause(clause: &ir::Expr, env: &'e Env) -> Self {
        let mut evaluation = Self {
            env,
            limits: IntRange::of_kind(IntKind::INT),
        };
        evaluation.limit_to_types_in(clause);
        evaluation
    }

    fn limit_to_types_in(&mut self, expr: &ir::Expr) {
        let kind = match &expr.kind {
            ir::ExprKind::Int(_, None) => return,
            ir::ExprKind::Int(_, Some(literal)) => {
                Some(const_eval::literal_suffix_kind(literal.kind))
            }
            ir::ExprKind::Var(name) => match self.value(name) {
                Value::Int { kind, .. } => kind,
                _ => return,
            },
            ir::ExprKind::Unary { expr, .. } => return self.limit_to_types_in(expr),
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.limit_to_types_in(lhs);
                return self.limit_to_types_in(rhs);
            }
            // `int` and `logic` know nothing about the rest.
            _ => return,
        };
        // Nothing is sure to fit a type without a known size.
        let limits = kind.map_or(IntRange::exactly(0), IntRange::of_kind);
        self.limits = self.limits.meet(limits);
    }

    fn value(&self, name: &str) -> Value {
        self.env.values.get(name).copied().unwrap_or(Value::Other)
    }

    /// What can happen when the condition `expr` runs.
    fn logic(&self, expr: &ir::Expr) -> Outcomes {
        match &expr.kind {
            ir::ExprKind::Bool(value) => Outcomes::only(*value),
            ir::ExprKind::Var(name) => match self.value(name) {
                Value::Plain => Outcomes::YES_OR_NO,
                _ => Outcomes::ANY,
            },
            ir::ExprKind::Unary {
                op: UnaryOp::Not,
                expr,
            } => self.logic(expr).negated(),
            ir::ExprKind::Binary { op, lhs, rhs } => match op {
                BinOp::And => self.logic(lhs).and(self.logic(rhs)),
                BinOp::Or => self.logic(lhs).or(self.logic(rhs)),
                _ => self.comparison(*op, lhs, rhs),
            },
            _ => Outcomes::ANY,
        }
    }

    fn comparison(&self, op: BinOp, lhs: &ir::Expr, rhs: &ir::Expr) -> Outcomes {
        let holds_for_equal = match op {
            BinOp::Eq | BinOp::Le | BinOp::Ge => true,
            BinOp::Ne | BinOp::Lt | BinOp::Gt => false,
            _ => return Outcomes::ANY,
        };
        if let (ir::ExprKind::Var(left), ir::ExprKind::Var(right)) = (&lhs.kind, &rhs.kind) {
            if left == right && matches!(self.value(left), Value::Int { .. } | Value::Plain) {
                return Outcomes::only(holds_for_equal);
            }
        }
        let (Some(left), Some(right)) = (self.int(lhs), self.int(rhs)) else {
            return match op {
                BinOp::Eq => self.logic(lhs).equal(self.logic(rhs)),
                BinOp::Ne => self.logic(lhs).equal(self.logic(rhs)).negated(),
                _ => Outcomes::ANY,
            };
        };
        let outcomes = if same_int_expr(lhs, rhs) {
            Outcomes::only(holds_for_equal)
        } else {
            match op {
                BinOp::Lt => left.range.less(right.range),
                BinOp::Ge => left.range.less(right.range).negated(),
                BinOp::Gt => right.range.less(left.range),
                BinOp::Le => right.range.less(left.range).negated(),
                BinOp::Eq => left.range.equal(right.range),
                _ => left.range.equal(right.range).negated(),
            }
        };
        Outcomes {
            panics: left.panics || right.panics,
            ..outcomes
        }
    }

    /// The value of `expr`, or `None` when nothing is known about it.
    fn int(&self, expr: &ir::Expr) -> Option<Number> {
        if let Some(value) = int_literal(expr) {
            return Some(Number {
                range: IntRange::exactly(value),
                panics: false,
            });
        }
        let (range, panics) = match &expr.kind {
            ir::ExprKind::Var(name) => {
                let Value::Int { range, .. } = self.value(name) else {
                    return None;
                };
                return Some(Number {
                    range,
                    panics: false,
                });
            }
            ir::ExprKind::Unary {
                op: UnaryOp::Neg,
                expr,
            } => {
                let value = self.int(expr)?;
                (IntRange::exactly(0).minus(value.range), value.panics)
            }
            ir::ExprKind::Binary { op, lhs, rhs } => {
                let (left, right) = (self.int(lhs)?, self.int(rhs)?);
                let values = left.range.single_value().zip(right.range.single_value());
                let of_values = |compute: fn(i128, i128) -> Option<i128>| {
                    let (left, right) = values?;
                    compute(left, right).map(IntRange::exactly)
                };
                let range = match op {
                    BinOp::Add => left.range.plus(right.range),
                    BinOp::Sub => left.range.minus(right.range),
                    BinOp::Mul => of_values(i128::checked_mul)?,
                    BinOp::Div => of_values(i128::checked_div)?,
                    BinOp::Mod => of_values(i128::checked_rem)?,
                    _ => return None,
                };
                (range, left.panics || right.panics)
            }
            _ => return None,
        };
        Some(Number {
            range,
            panics: panics || !range.is_within(self.limits),
        })
    }
}

/// Whether two integer expressions have the same value.
fn same_int_expr(lhs: &ir::Expr, rhs: &ir::Expr) -> bool {
    match (&lhs.kind, &rhs.kind) {
        (ir::ExprKind::Int(a, ..), ir::ExprKind::Int(b, ..)) => a == b,
        (ir::ExprKind::Var(a), ir::ExprKind::Var(b)) => a == b,
        (
            ir::ExprKind::Unary {
                op: UnaryOp::Neg,
                expr: a,
            },
            ir::ExprKind::Unary {
                op: UnaryOp::Neg,
                expr: b,
            },
        ) => same_int_expr(a, b),
        (
            ir::ExprKind::Binary {
                op: op_a,
                lhs: lhs_a,
                rhs: rhs_a,
            },
            ir::ExprKind::Binary {
                op: op_b,
                lhs: lhs_b,
                rhs: rhs_b,
            },
        ) => {
            op_a == op_b
                && matches!(op_a, BinOp::Add | BinOp::Sub)
                && same_int_expr(lhs_a, lhs_b)
                && same_int_expr(rhs_a, rhs_b)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::contracts::verify_static;
    use crate::{ir_builder::build, parser::parse};

    /// The code of the verdict about the only clause of `source`.
    fn verdict(source: &str) -> String {
        let (program, diagnostics) = parse(source, "test.aic");
        assert!(diagnostics.is_empty(), "{source}\n{diagnostics:#?}");
        let program = build(&program.expect("program"));
        let mut verdicts = verify_static(&program, "test.aic");
        assert_eq!(verdicts.len(), 1, "{source}\n{verdicts:#?}");
        verdicts.remove(0).code
    }

    fn assert_verdicts(expected: &str, sources: &[&str]) {
        for source in sources {
            assert_eq!(verdict(source), expected, "{source}");
        }
    }

    #[test]
    fn each_path_through_a_body_counts() {
        assert_verdicts(
            "E4002",
            &[
                "fn f(x: Int, y: Int) -> Int ensures result > 0 { if x > 0 && y > 0 { 1 } else { -1 } }",
                "fn f(x: Int, y: Int) -> Int ensures result > 0 { if x > 0 || y > 0 { 1 } else { -1 } }",
                "fn f(x: Int, y: Int) -> Int ensures result > 0 { if x > 0 && y > 0 { 1 } else if x > 0 || y > 0 { 2 } else { -1 } }",
                "fn f(x: Int) -> Int ensures result > 0 { if !(x < 5) { x } else { -1 } }",
            ],
        );
        assert_verdicts(
            "E4005",
            &[
                "fn f(x: Int, y: Int) -> Int ensures result > 0 { if x > 0 && y > 0 { x } else { 1 } }",
                "fn f(x: Int) -> Int ensures result > 0 { if x > 0 || x <= 0 { 1 } else { -1 } }",
                "fn f(x: Int) -> Int ensures result != 0 { if x > 3 || x < -3 { x } else { 1 } }",
                "fn f(x: Int) -> Int ensures result > 0 { if x < 1 { return 1 } else { return x } }",
            ],
        );
    }

    #[test]
    fn only_a_path_that_some_call_takes_breaks_a_clause() {
        let function = |condition: &str, result: &str| {
            format!("fn f(x: Int, y: Int, on: Bool) -> Int ensures result > 0 {{ if {condition} {{ {result} }} else {{ 1 }} }}")
        };
        for condition in ["x > y", "x != 5", "on", "!on", "true", "x == x"] {
            assert_eq!(verdict(&function(condition, "-1")), "E4002", "{condition}");
        }
        // The first three are never true, and the prover does not see it.
        for condition in [
            "g(x)",
            "x * x < 0",
            "x > y && y > x",
            "x + 1 > y",
            "on && x > y",
        ] {
            assert_eq!(verdict(&function(condition, "-1")), "E4003", "{condition}");
        }
        // Here the condition is true, but no call returns `x - y`.
        assert_eq!(
            verdict("fn f(x: UInt8, y: UInt8) -> UInt8 ensures result > 9 { if x < y { if x < 9 { x - y } else { 10 } } else { 10 } }"),
            "E4003"
        );
        assert_eq!(verdict(&function("x < 5", "x - 9")), "E4002");
        assert_eq!(verdict(&function("x < 5", "x / 9 - 9")), "E4003");
    }

    #[test]
    fn a_body_runs_only_when_its_requirements_hold() {
        let verdict_of_ensures = |requires: &str| {
            let source = format!("fn f(x: Int, y: Int) -> Int requires {requires} ensures result > 0 {{ if x > y {{ x }} else {{ y }} }}");
            let (program, diagnostics) = parse(&source, "test.aic");
            assert!(diagnostics.is_empty(), "{source}\n{diagnostics:#?}");
            let program = build(&program.expect("program"));
            let verdicts = verify_static(&program, "test.aic");
            let ensures = verdicts.last().expect("a verdict");
            assert!(ensures.message.contains("ensures"), "{ensures:#?}");
            ensures.code.clone()
        };
        assert_eq!(verdict_of_ensures("x > 0 && y > 0"), "E4005");
        assert_eq!(verdict_of_ensures("x > 0 requires y > 0"), "E4005");
        assert_eq!(verdict_of_ensures("x > 0"), "E4003");
        assert_eq!(verdict_of_ensures("x < 0 && y < 0"), "E4002");
        assert_eq!(verdict_of_ensures("x < 0 && y < 0 && g(x)"), "E4003");
    }

    #[test]
    fn a_long_condition_is_not_split_without_limit() {
        let parts = (0..40).map(|n| format!("(x < {n} || y > {n})"));
        let condition = parts.collect::<Vec<_>>().join(" && ");
        let body = format!("if {condition} {{ 1 }} else {{ -1 }}");
        let source = format!("fn f(x: Int, y: Int) -> Int ensures result > 0 {{ {body} }}");
        assert_eq!(verdict(&source), "E4003");
        assert_eq!(verdict(&source.replace("{ -1 }", "{ 2 }")), "E4005");
    }

    #[test]
    fn code_that_the_prover_does_not_follow_proves_nothing() {
        assert_verdicts(
            "E4003",
            &[
                // The function can end in the condition.
                "fn f(x: Int) -> Int ensures result > 0 { if g(if x > 0 { return -5 } else { 3 }) { 1 } else { 1 } }",
                "fn f(x: Int) -> Int ensures result > 0 { if (if x > 0 { return -5 } else { 3 }) > 0 { 1 } else { 1 } }",
                "fn f(x: Int) -> Int ensures result > 0 { if x > 0 { let y = 0 - x; y } else { 1 } }",
                "fn f(x: Int) -> Int ensures result > 0 { if x > 0 { g(x) } else { 1 } }",
                // The value behind a reference can change after the condition.
                "fn f(x: RefMut[Int]) -> Int ensures result > 0 { if x > 0 { if g(x) { x } else { 1 } } else { 1 } }",
                // The second branch cannot run, but the prover does not see it.
                "fn f(x: Int, y: Int) -> Int ensures result > 0 { if x > y { if y > x { -1 } else { 1 } } else { 1 } }",
                "fn f(x: Int) -> Int ensures x > 0 { if x > 0 { 1 } else { stop() } }",
            ],
        );
    }

    #[test]
    fn a_value_can_be_different_from_itself() {
        assert_verdicts(
            "E4003",
            &[
                "fn f(x: Float) -> Int requires x == x { 1 }",
                "fn f(x: Float) -> Int requires x != x { 1 }",
                "fn f(x: Float32, y: Float32) -> Int requires x + y <= x + y { 1 }",
                "fn f(x: Float) -> Float ensures result == result { x }",
                "fn f(x: Option[Float]) -> Int requires x == x { 1 }",
                "fn f[T: Eq](x: T) -> Int requires x == x { 1 }",
                "struct S { v: Float } invariant v == v",
            ],
        );
        assert_verdicts(
            "E4005",
            &[
                "fn f(x: UInt8) -> Int requires x == x { 1 }",
                "fn f(x: String) -> Int requires x == x { 1 }",
                "fn f(x: Bool) -> Bool ensures result == result { x }",
            ],
        );
    }

    #[test]
    fn a_clause_that_can_panic_is_not_proved() {
        assert_verdicts(
            "E4003",
            &[
                "fn f(x: Int) -> Int requires x + 1 == x + 1 { 1 }",
                "fn f(x: Int) -> Int requires -x == -x { 1 }",
                "fn f(x: Int) -> Int requires 10 / x > 1 || true { 1 }",
                "fn f(x: Int) -> Int requires !(10 / x > 1 && false) { 1 }",
                "fn f(x: Int) -> Int requires g(x) || true { 1 }",
                "fn f(x: Int) -> Int requires 200u8 + 100u8 > 5u8 { 1 }",
                "fn f(x: Int) -> Int ensures result + 1 > 5 { if x > 5 { x } else { 6 } }",
                "struct S { v: Int } invariant v + 1 == v + 1",
            ],
        );
        assert_verdicts(
            "E4005",
            &[
                "fn f(x: Int) -> Int requires true || 10 / x > 1 { 1 }",
                "fn f(x: Int) -> Int ensures result - 1 > 4 { if x > 5 { x } else { 6 } }",
                // The sum in the body ends the call when it overflows.
                "fn f(x: Int) -> Int ensures result > 5 { if x > 5 { x + 1 } else { 6 } }",
            ],
        );
    }

    #[test]
    fn the_parts_of_a_clause_count_together() {
        assert_verdicts(
            "E4001",
            &[
                "fn f(x: Int) -> Int requires x > 5 && x < 3 { 1 }",
                "fn f(x: Int) -> Int requires (x > 5 || x < -5) && x == 0 { 1 }",
                "fn f(x: Int, on: Bool) -> Int requires !(x > 5 || x <= 5 || on) { 1 }",
                "fn f(x: Int8) -> Int requires x > 126 && x != 127 && x > 127 { 1 }",
            ],
        );
        assert_verdicts(
            "E4002",
            &["fn f(x: Int) -> Int ensures result > 5 && result < 3 { g(x) }"],
        );
        assert_verdicts("E4004", &["struct S { v: Int } invariant v > 5 && v < 3"]);
        assert_verdicts(
            "E4005",
            &[
                "fn f(x: Int) -> Int requires x < 5 || x >= 5 { 1 }",
                "fn f(x: Int) -> Int requires !(x > 5 && x < 3) { 1 }",
                "fn f(x: Int) -> Int requires x < 5 || x > 3 && x != 2 { 1 }",
            ],
        );
        assert_verdicts(
            "E4003",
            &[
                "fn f(x: Int) -> Int requires x > 5 && x < 7 { 1 }",
                // Not true for NaN.
                "fn f(x: Float) -> Int requires x < 5.0 || x >= 5.0 { 1 }",
                // True when it does not panic.
                "fn f(x: Int) -> Int requires x + 1 > 5 || x < 5 { 1 }",
            ],
        );
    }

    #[test]
    fn requirements_that_exclude_each_other_are_an_error() {
        let verdicts = |clauses: &str| {
            let source = format!("fn f(x: Int, y: Int) -> Int {clauses} {{ 1 }}");
            let (program, diagnostics) = parse(&source, "test.aic");
            assert!(diagnostics.is_empty(), "{source}\n{diagnostics:#?}");
            let program = build(&program.expect("program"));
            let verdicts = verify_static(&program, "test.aic");
            verdicts
                .into_iter()
                .map(|verdict| {
                    (
                        verdict.code,
                        source[verdict.spans[0].start..verdict.spans[0].end].to_string(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let found = |code: &str, clause: &str| (code.to_string(), clause.to_string());
        assert_eq!(
            verdicts("requires x > 5 requires y > 0 requires x < 3 requires y > 9"),
            [
                found("E4003", "x > 5"),
                found("E4003", "y > 0"),
                found("E4001", "x < 3"),
                found("E4003", "y > 9"),
            ]
        );
        assert_eq!(
            verdicts("requires x > 5 requires y > 0 requires x < 7"),
            [
                found("E4003", "x > 5"),
                found("E4003", "y > 0"),
                found("E4003", "x < 7"),
            ]
        );
        // One clause that is never true is reported alone.
        assert_eq!(
            verdicts("requires x > 5 requires false requires x < 3"),
            [
                found("E4003", "x > 5"),
                found("E4001", "false"),
                found("E4003", "x < 3"),
            ]
        );
    }

    #[test]
    fn types_limit_integers() {
        assert_verdicts(
            "E4005",
            &[
                "fn f(x: UInt8) -> Int requires x >= 0 && x <= 255 { 1 }",
                "fn f(x: Int8) -> Int8 ensures result >= -128 { g(x) }",
                "fn f(x: UInt128) -> Int requires x >= 0 { 1 }",
            ],
        );
        assert_verdicts(
            "E4001",
            &[
                "fn f(x: UInt8) -> Int requires x < 0 { 1 }",
                "fn f(x: Int8) -> Int requires x > 127 { 1 }",
            ],
        );
        // `i128` does not hold the largest `UInt128`.
        assert_verdicts(
            "E4003",
            &["fn f(x: UInt128) -> Int requires x <= 170141183460469231731687303715884105727 { 1 }"],
        );
    }
}
