//! Proofs of contract clauses with integer intervals.
//!
//! `ProofState::True` removes the check at run time, so a proof must cover
//! each value and each path that the program can have. What the prover does
//! not understand is an unknown value or a path that can be taken; it never
//! leaves anything out.

use std::collections::BTreeMap;
use std::rc::Rc;

use super::old;
use super::values::{IntRange, Outcomes, Value};
use crate::ast::{BinOp, IntPatternValue as ExactInt, UnaryOp};
use crate::condition_ranges::Allowed;
use crate::const_eval::{self, IntKind};
use crate::ir;
use crate::quantifiers::{quantifier, Domain, Quantifier};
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
    /// The clause is true for each value of the type of the result, also for one that no
    /// call returns. So it says nothing about the function.
    SaysNothing,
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

impl EnsuresProof {
    /// Whether the clause needs no check at run time.
    pub(super) fn is_proved(self) -> bool {
        matches!(self, Self::SaysNothing | Self::True)
    }
}

/// The names of the types of a program.
pub(crate) trait TypeNames {
    fn type_name(&self, id: ir::TypeId) -> Option<&str>;

    /// The values that `node` can give because it reads the value inside of a type with a
    /// condition. Only a program that the type checker accepted knows this.
    fn allowed_at(&self, _node: ir::NodeId) -> Option<&Allowed> {
        None
    }
}

impl TypeNames for ir::Program {
    fn type_name(&self, id: ir::TypeId) -> Option<&str> {
        self.types.type_name(id)
    }

    fn allowed_at(&self, node: ir::NodeId) -> Option<&Allowed> {
        self.allowed_at.get(&node).map(|allowed| allowed.as_ref())
    }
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

/// Proves `clause` for all arguments that the `requires` clauses of `func` allow, in a
/// program that the type checker accepted. `ProofState::False` when it is not true for
/// some of them.
pub(super) fn prove_allowed(
    func: &ir::Function,
    clause: &ir::Expr,
    constants: Rc<Constants>,
    types: &dyn TypeNames,
) -> ProofState {
    let mut env = Env::checked(constants, types);
    for param in &func.params {
        env.bind(&param.name, Value::of_type(param.ty, types), true);
    }
    let starts = match &func.requires {
        Some(requires) => env.split(requires, true),
        None => vec![env],
    };
    let mut verdict = ProofState::True;
    for start in starts {
        let is_reached = start.is_reached();
        match start.verdict(clause) {
            ProofState::True => {}
            ProofState::False if is_reached => return ProofState::False,
            ProofState::False | ProofState::Unknown => verdict = ProofState::Unknown,
        }
    }
    verdict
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
    match env.clone().with_result(returned.clone()).verdict(clause) {
        ProofState::True => return EnsuresProof::SaysNothing,
        ProofState::False => return EnsuresProof::AlwaysFalse,
        ProofState::Unknown => {}
    }

    let starts = match &func.requires {
        Some(requires) => env.split(requires, true),
        None => vec![env],
    };
    let follows = |start: &Env| {
        let any_result = start.clone().with_result(returned.clone());
        any_result.verdict(clause) == ProofState::True
    };
    if !starts.is_empty() && starts.iter().all(follows) {
        // It only repeats what `requires` says.
        return EnsuresProof::SaysNothing;
    }
    if func.is_extern {
        // The compiler does not see what C code returns.
        return EnsuresProof::Unknown;
    }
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
        let result = match path.result {
            Outcome::Value(expr) if matches!(expr.kind, ir::ExprKind::StructInit { .. }) => {
                let made = Evaluation::of_body(&path.env).value(expr);
                returned.clone().when(&made)
            }
            _ => returned.clone().with_range(value.map(|value| value.range)),
        };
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

/// The integer and `Bool` constants of a program.
#[derive(Debug)]
pub(super) struct Constants {
    /// The constants of modules whose names stand for one constant.
    pub(super) names: BTreeMap<String, Value>,
    /// The constants of types (`Header::SIZE`), by the node of each use.
    pub(super) paths: BTreeMap<ir::NodeId, Value>,
}

/// What is known at one place of the program. A fact is about a name that
/// nothing can write to, so it stays true.
#[derive(Clone)]
pub(super) struct Env<'f> {
    /// The names in scope; a later one hides an earlier one.
    names: Vec<Name>,
    /// The constants of the program, when the place knows them.
    constants: Option<Rc<Constants>>,
    types: &'f dyn TypeNames,
    /// Whether a condition narrows a field of a struct too. Before the type
    /// checker has marked each `*r`, a field can be behind a reference.
    narrows_fields: bool,
    /// The conditions on the way to this place that the values do not show, and
    /// whether each one was true.
    unknown_conditions: Vec<(&'f ir::Expr, bool)>,
}

/// The places after a condition.
struct Split<'f> {
    /// The places where it is true.
    yes: Vec<Env<'f>>,
    /// The places where it is false.
    no: Vec<Env<'f>>,
}

#[derive(Debug, Clone)]
struct Name {
    name: Rc<str>,
    value: Value,
    /// Whether nothing can write to it.
    is_fixed: bool,
}

impl<'f> Env<'f> {
    pub(super) fn new<'n>(
        names: impl Iterator<Item = (&'n String, ir::TypeId)>,
        types: &'f dyn TypeNames,
    ) -> Self {
        let mut env = Self {
            names: Vec::new(),
            constants: None,
            types,
            narrows_fields: false,
            unknown_conditions: Vec::new(),
        };
        for (name, ty) in names {
            env.bind(name, Value::of_type(ty, types), true);
        }
        env
    }

    fn of_params(func: &ir::Function, types: &'f dyn TypeNames) -> Self {
        let params = func.params.iter().map(|param| (&param.name, param.ty));
        Self::new(params, types)
    }

    /// A place outside of all functions, in a program that the type checker
    /// accepted.
    pub(super) fn checked(constants: Rc<Constants>, types: &'f dyn TypeNames) -> Self {
        Self {
            names: Vec::new(),
            constants: Some(constants),
            types,
            narrows_fields: true,
            unknown_conditions: Vec::new(),
        }
    }

    pub(super) fn bind(&mut self, name: &str, value: Value, is_fixed: bool) {
        self.names.push(Name {
            name: name.into(),
            value,
            is_fixed,
        });
    }

    /// The number of names in scope, for [`Self::leave_scope`].
    pub(super) fn scope(&self) -> usize {
        self.names.len()
    }

    pub(super) fn leave_scope(&mut self, scope: usize) {
        self.names.truncate(scope);
    }

    /// What is known when the program comes from one of `places`, which have the
    /// same names in scope. `None` when there is no such place.
    pub(super) fn join(places: impl IntoIterator<Item = Self>) -> Option<Self> {
        let mut places = places.into_iter();
        let mut all = places.next()?;
        for place in places {
            for (name, other) in all.names.iter_mut().zip(&place.names) {
                name.value = name.value.join(&other.value);
            }
            all.unknown_conditions.clear();
        }
        Some(all)
    }

    /// The place of an `ensures` clause, where `result` is the returned value.
    fn with_result(mut self, result: Value) -> Self {
        self.bind("result", result, true);
        self
    }

    fn get(&self, name: &str) -> Option<&Name> {
        self.names.iter().rev().find(|it| *it.name == *name)
    }

    /// What is known about the value of a name, of a field or of the constant of a
    /// type.
    pub(super) fn value_of_place(&self, place: &ir::Expr) -> Value {
        match &place.kind {
            ir::ExprKind::Var(name) => match self.get(name) {
                Some(name) => name.value.clone(),
                None => {
                    let constants = self.constants.as_ref();
                    let constant = constants.and_then(|constants| constants.names.get(name));
                    constant.cloned().unwrap_or(Value::Other)
                }
            },
            ir::ExprKind::Call { is_path: true, .. } => {
                let constants = self.constants.as_ref();
                let constant = constants.and_then(|constants| constants.paths.get(&place.node));
                constant.cloned().unwrap_or(Value::Other)
            }
            ir::ExprKind::FieldAccess { base, field } => {
                let value = self.value_of_place(base).field(field);
                match self.types.allowed_at(place.node) {
                    Some(allowed) => value.allowed_by(allowed),
                    None => value,
                }
            }
            _ => Value::Other,
        }
    }

    /// Whether `clause` is true at this place. A clause that can panic is not
    /// always true.
    pub(super) fn verdict(self, clause: &'f ir::Expr) -> ProofState {
        let can_panic = Evaluation::of_clause(clause, &self).logic(clause).panics;
        let split = self.split_both(clause, 1);
        if split.yes.is_empty() {
            ProofState::False
        } else if !can_panic && split.no.is_empty() {
            ProofState::True
        } else {
            ProofState::Unknown
        }
    }

    pub(super) fn is_never_true(&self, clause: &'f ir::Expr) -> bool {
        self.clone().split(clause, true).is_empty()
    }

    /// The places where `cond` is `truth`: none when it cannot be, and several
    /// for `a || b`.
    pub(super) fn split(self, cond: &'f ir::Expr, truth: bool) -> Vec<Self> {
        let split = self.split_both(cond, 1);
        if truth {
            split.yes
        } else {
            split.no
        }
    }

    /// Finds both outcomes in one walk: the right side of `a && b` runs after one
    /// value of `a`, and the result has the other value of `a` too. A walk for
    /// each would double the work with each level.
    ///
    /// The caller walks `cond` for `places` places. The parts to the right run
    /// for each place that is left of them, so this number has a limit too.
    fn split_both(self, cond: &'f ir::Expr, places: usize) -> Split<'f> {
        let (op, lhs, rhs) = match &cond.kind {
            ir::ExprKind::Unary {
                op: UnaryOp::Not,
                expr,
            } => {
                let Split { yes, no } = self.split_both(expr, places);
                return Split { yes: no, no: yes };
            }
            ir::ExprKind::Binary {
                op: op @ (BinOp::And | BinOp::Or),
                lhs,
                rhs,
            } => (*op, lhs, rhs),
            _ => {
                let split = |truth| self.split_simple(cond, truth).into_iter().collect();
                let (yes, no) = (split(true), split(false));
                return Split { yes, no };
            }
        };
        let mut split = self.clone().split_both(lhs, places);
        // The right side runs after this value of the left side.
        let after_left = std::mem::take(match op {
            BinOp::And => &mut split.yes,
            _ => &mut split.no,
        });
        let places = places * after_left.len();
        if places > MAX_PLACES {
            let unsplit = |truth| self.unsplit(cond, truth).into_iter().collect();
            let (yes, no) = (unsplit(true), unsplit(false));
            return Split { yes, no };
        }
        for env in after_left {
            let after_right = env.split_both(rhs, places);
            split.yes.extend(after_right.yes);
            split.no.extend(after_right.no);
        }
        for (envs, truth) in [(&mut split.yes, true), (&mut split.no, false)] {
            if envs.len() > MAX_PLACES {
                // `(a || b) && (c || d) && ...` doubles with each part.
                *envs = self.unsplit(cond, truth).into_iter().collect();
            }
        }
        split
    }

    /// This place when `cond`, a condition without `&&`, `||` and `!`, is
    /// `truth`. `None` when it cannot be.
    fn split_simple(&self, cond: &'f ir::Expr, truth: bool) -> Option<Self> {
        if !Evaluation::of_body(self).logic(cond).can_be(truth) {
            return None;
        }
        let of_clause = Evaluation::of_clause(cond, self).logic(cond);
        match of_clause.is_only(truth) {
            true => Some(self.clone()),
            false => self.clone().narrow(cond, truth),
        }
    }

    /// This place when `cond` is `truth`, without what its parts say. `None` when
    /// it cannot be.
    fn unsplit(&self, cond: &'f ir::Expr, truth: bool) -> Option<Self> {
        let can_be = Evaluation::of_body(self).logic(cond).can_be(truth);
        can_be.then(|| {
            let mut env = self.clone();
            env.unknown_conditions.push((cond, truth));
            env
        })
    }

    /// This place after a condition without `&&`, `||` and `!`. A comparison
    /// narrows the names in it. `None` when a value is left with no number.
    fn narrow(mut self, cond: &'f ir::Expr, truth: bool) -> Option<Self> {
        let is_shown = match &cond.kind {
            ir::ExprKind::Binary { op, lhs, rhs } if op.is_comparison() => {
                let op = if truth { *op } else { inverted(*op) };
                self.narrow_integers(op, lhs, rhs)?
            }
            _ => self.narrow_place(cond, Value::Bool(Outcomes::only(truth)))?,
        };
        if !is_shown {
            self.unknown_conditions.push((cond, truth));
        }
        Some(self)
    }

    /// Narrows both sides of the comparison `lhs op rhs`, which is true. The
    /// result tells whether the values show all of it.
    fn narrow_integers(&mut self, op: BinOp, lhs: &ir::Expr, rhs: &ir::Expr) -> Option<bool> {
        let evaluation = Evaluation::of_body(self);
        let range = |expr| evaluation.int(expr).map(|number| number.range);
        let (left, right) = match (range(lhs), range(rhs)) {
            (None, None) => return Some(false),
            // A name of an unknown type is an integer here too.
            (left, right) => (
                left.unwrap_or(IntRange::ALL),
                right.unwrap_or(IntRange::ALL),
            ),
        };
        let (new_left, new_right) = match op {
            BinOp::Lt => (left.below(right), right.above(left)),
            BinOp::Le => (left.at_most(right.upper), right.at_least(left.lower)),
            BinOp::Gt => (left.above(right), right.below(left)),
            BinOp::Ge => (left.at_least(right.lower), right.at_most(left.upper)),
            BinOp::Eq => (left.meet(right), right.meet(left)),
            BinOp::Ne => (left.without(right), right.without(left)),
            _ => return Some(false),
        };
        let left_is_shown = self.narrow_place(lhs, Value::int(new_left, None))?;
        let right_is_shown = self.narrow_place(rhs, Value::int(new_right, None))?;
        // With a number on one side, the range of the other side shows it all.
        let is_shown = (left_is_shown && int_literal(rhs).is_some())
            || (right_is_shown && int_literal(lhs).is_some());
        Some(is_shown && op != BinOp::Ne)
    }

    /// This place when `place` has the value `known` too. `None` when there is
    /// no such value.
    pub(super) fn with_place(mut self, place: &ir::Expr, known: Value) -> Option<Self> {
        self.narrow_place(place, known)?;
        Some(self)
    }

    /// Notes that `place` has the value `known` too. The result tells whether the
    /// value of a name shows it now. `None` when there is no such value.
    fn narrow_place(&mut self, place: &ir::Expr, known: Value) -> Option<bool> {
        let mut path = Vec::new();
        let mut root = place;
        let narrows_fields = self.narrows_fields || self.types.allowed_at(place.node).is_some();
        while let ir::ExprKind::FieldAccess { base, field } = &root.kind {
            if crate::ast::is_dereference(field) || !narrows_fields {
                return Some(false);
            }
            path.push(field.as_str());
            root = base;
        }
        path.reverse();
        let value = self.value_of_place(place).when(&known);
        let value = match (value, &known) {
            (Value::Other, Value::Bool(_)) => known,
            (Value::Reference, _) => return Some(false),
            (value, _) => value,
        };
        if value.is_impossible() {
            return None;
        }
        let ir::ExprKind::Var(root) = &root.kind else {
            return Some(false);
        };
        let mut names = self.names.iter_mut().rev();
        let Some(name) = names.find(|it| *it.name == **root && it.is_fixed) else {
            return Some(false);
        };
        let Some(value) = name.value.with_field(&path, value) else {
            return Some(false);
        };
        name.value = value;
        // The invariant of a struct can exclude the value of a field.
        Some(path.is_empty())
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
                self.is_simple(cond) && outcomes.can_be(*truth)
            }
            _ => false,
        }
    }

    /// Whether `cond` compares a parameter with a different one or with an
    /// integer.
    fn is_simple(&self, cond: &ir::Expr) -> bool {
        let ir::ExprKind::Binary { lhs, rhs, .. } = &cond.kind else {
            return false;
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
        let value = &self.get(name)?.value;
        let has_each = matches!(value, Value::Int { .. } | Value::Bool(_) | Value::Plain);
        has_each.then_some(name)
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
pub(super) struct Evaluation<'e, 'f> {
    env: &'e Env<'f>,
    /// Arithmetic with a result outside of these limits can panic.
    limits: IntRange,
}

impl<'e, 'f> Evaluation<'e, 'f> {
    /// Evaluates code of the body. A panic there ends the call, so no result
    /// is left to check.
    pub(super) fn of_body(env: &'e Env<'f>) -> Self {
        Self {
            env,
            limits: IntRange::ALL,
        }
    }

    /// Evaluates a clause. It proves nothing when it panics itself: the type
    /// of its arithmetic is the one of a name, a literal with a suffix or
    /// `Int`, so a result must fit all of them.
    fn of_clause(clause: &ir::Expr, env: &'e Env<'f>) -> Self {
        let mut evaluation = Self {
            env,
            limits: IntRange::of_kind(IntKind::INT),
        };
        evaluation.limit_to_types_in(clause);
        evaluation
    }

    fn limit_to_types_in(&mut self, expr: &ir::Expr) {
        // What this verifier knows about a name is true all the time.
        let expr = old::without_old(expr);
        let kind = match &expr.kind {
            ir::ExprKind::Int(_, None) => return,
            ir::ExprKind::Int(_, Some(literal)) => {
                Some(const_eval::literal_suffix_kind(literal.kind))
            }
            ir::ExprKind::Var(_)
            | ir::ExprKind::FieldAccess { .. }
            | ir::ExprKind::Call { is_path: true, .. } => match self.env.value_of_place(expr) {
                Value::Int { kind, .. } => kind,
                _ => return,
            },
            ir::ExprKind::Unary { expr, .. } => return self.limit_to_types_in(expr),
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.limit_to_types_in(lhs);
                return self.limit_to_types_in(rhs);
            }
            _ => match cast(expr) {
                Some((kind, value)) => {
                    self.limit_to_types_in(value);
                    Some(kind)
                }
                // `int` and `logic` know nothing about the rest.
                None => return,
            },
        };
        // Nothing is sure to fit a type without a known size.
        let limits = kind.map_or(IntRange::exactly(0), IntRange::of_kind);
        self.limits = self.limits.meet(limits);
    }

    /// What can happen when the condition `expr` runs.
    pub(super) fn logic(&self, expr: &ir::Expr) -> Outcomes {
        let expr = old::without_old(expr);
        match &expr.kind {
            ir::ExprKind::Bool(value) => Outcomes::only(*value),
            ir::ExprKind::Var(_)
            | ir::ExprKind::FieldAccess { .. }
            | ir::ExprKind::Call { is_path: true, .. } => match self.env.value_of_place(expr) {
                Value::Bool(outcomes) => Outcomes {
                    panics: outcomes.panics || !is_place(expr),
                    ..outcomes
                },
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
            ir::ExprKind::Block { .. } => match quantifier(expr) {
                Some(parts) => self.quantified(&parts),
                None => Outcomes::ANY,
            },
            _ => Outcomes::ANY,
        }
    }

    /// What can happen when a quantifier over a range of integers runs.
    fn quantified(&self, parts: &Quantifier<'_, ir::Expr>) -> Outcomes {
        let Domain::Range {
            start,
            end,
            is_inclusive,
        } = parts.domain
        else {
            return Outcomes::ANY;
        };
        let (Some(first), Some(last)) = (self.int(start), self.int(end)) else {
            return Outcomes::ANY;
        };
        let one = IntRange::exactly(1);
        let stop = match is_inclusive {
            true => last.range,
            false => last.range.minus(one),
        };
        // The values that some round can have.
        let values = IntRange {
            lower: first.range.lower,
            upper: stop.upper,
        };
        let without_rounds = Outcomes {
            panics: first.panics || last.panics,
            ..Outcomes::only(parts.is_forall())
        };
        if values.is_empty() {
            return without_rounds;
        }
        let kind = self.kind(start).or_else(|| self.kind(end));
        let mut env = self.env.clone();
        env.bind(parts.binding, Value::int(values, kind), true);
        let mut inner = Evaluation {
            env: &env,
            limits: self.limits,
        };
        inner.limit_to_types_in(parts.condition);
        let round = inner.logic(parts.condition);
        // Without a round that decides, the result is the one without rounds.
        let can_decide = round.can_be(!parts.is_forall());
        let has_round = first
            .range
            .upper
            .zip(stop.lower)
            .is_some_and(|(a, b)| a <= b);
        let is_decided = has_round && !round.can_be(parts.is_forall());
        let result = match (can_decide, is_decided) {
            (false, _) => Outcomes::only(parts.is_forall()),
            (true, true) => Outcomes::only(!parts.is_forall()),
            (true, false) => Outcomes::ANY,
        };
        Outcomes {
            panics: without_rounds.panics || round.panics,
            ..result
        }
    }

    fn comparison(&self, op: BinOp, lhs: &ir::Expr, rhs: &ir::Expr) -> Outcomes {
        let holds_for_equal = match op {
            BinOp::Eq | BinOp::Le | BinOp::Ge => true,
            BinOp::Ne | BinOp::Lt | BinOp::Gt => false,
            _ => return Outcomes::ANY,
        };
        if is_same_place(lhs, rhs) {
            let value = self.env.value_of_place(lhs);
            if matches!(value, Value::Int { .. } | Value::Bool(_) | Value::Plain) {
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
        let is_never_equal = self.excludes(lhs, right) || self.excludes(rhs, left);
        let outcomes = if same_int_expr(lhs, rhs) {
            Outcomes::only(holds_for_equal)
        } else if is_never_equal && matches!(op, BinOp::Eq | BinOp::Ne) {
            Outcomes::only(op == BinOp::Ne)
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

    /// Whether the condition of a type excludes the only value of `other` from those of
    /// `place`: `self != 0` leaves numbers on both sides.
    fn excludes(&self, place: &ir::Expr, other: Number) -> bool {
        let allowed = self.env.types.allowed_at(old::without_old(place).node);
        let number = other.range.single_value().map(ExactInt::from);
        let both = allowed.zip(number);
        both.is_some_and(|(allowed, number)| allowed.is_integer() && !allowed.contains(number))
    }

    /// The value of `expr`, or `None` when nothing is known about it.
    fn int(&self, expr: &ir::Expr) -> Option<Number> {
        let expr = old::without_old(expr);
        if let Some(value) = int_literal(expr) {
            return Some(Number {
                range: IntRange::exactly(value),
                panics: false,
            });
        }
        let (range, panics) = match &expr.kind {
            ir::ExprKind::Var(_)
            | ir::ExprKind::FieldAccess { .. }
            | ir::ExprKind::Call { is_path: true, .. } => {
                return Some(Number {
                    range: self.env.value_of_place(expr).range()?,
                    panics: !is_place(expr),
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
                let range = match op {
                    BinOp::Add => left.range.plus(right.range),
                    BinOp::Sub => left.range.minus(right.range),
                    BinOp::Mul => left.range.times(right.range),
                    BinOp::Div => left.range.divided_by(right.range)?,
                    BinOp::Mod => left.range.remainder(right.range)?,
                    _ => return None,
                };
                (range, left.panics || right.panics)
            }
            _ => {
                let (kind, value) = cast(expr)?;
                let value = self.int(value)?;
                let limits = IntRange::of_kind(kind);
                // A number that does not fit wraps around.
                let fits = value.range.is_within(limits);
                return Some(Number {
                    range: if fits { value.range } else { limits },
                    ..value
                });
            }
        };
        Some(Number {
            range,
            panics: panics || !range.is_within(self.limits),
        })
    }

    /// What is known about the value of `expr`, when it has one.
    pub(super) fn value(&self, expr: &ir::Expr) -> Value {
        let expr = old::without_old(expr);
        match &expr.kind {
            ir::ExprKind::Var(_)
            | ir::ExprKind::FieldAccess { .. }
            | ir::ExprKind::Call { is_path: true, .. } => {
                return self.env.value_of_place(expr);
            }
            ir::ExprKind::StructInit { fields, .. } => {
                let fields = fields.iter();
                return Value::of_fields(
                    fields.map(|(name, value, _)| (name.clone(), self.value(value))),
                );
            }
            ir::ExprKind::Borrow {
                mutable: false,
                expr,
            } => {
                let field = crate::ast::REFERENCE_FIELD.to_string();
                return Value::of_fields([(field, self.value(expr))]);
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                // One place for each block: more would double with each `if` in a
                // block.
                let Split { yes, no } = self.env.clone().split_both(cond, 1);
                let of_blocks = [(then_block, yes), (else_block, no)].map(|(block, places)| {
                    let env = Env::join(places)?;
                    Some(Evaluation::of_body(&env).value_of_block(block))
                });
                let values = of_blocks.into_iter().flatten();
                let value = values.reduce(|value, other| value.join(&other));
                return value.unwrap_or(Value::Other);
            }
            ir::ExprKind::Block { block } => return self.value_of_block(block),
            _ => {}
        }
        match self.int(expr) {
            Some(number) => Value::int(number.range, self.kind(expr)),
            None => match is_condition(expr) {
                true => Value::Bool(self.logic(expr)),
                false => Value::Other,
            },
        }
    }

    fn value_of_block(&self, block: &ir::Block) -> Value {
        match &block.tail {
            Some(tail) if block.stmts.is_empty() => self.value(tail),
            _ => Value::Other,
        }
    }

    /// The type of an integer expression, when something in it tells.
    fn kind(&self, expr: &ir::Expr) -> Option<IntKind> {
        let expr = old::without_old(expr);
        match &expr.kind {
            ir::ExprKind::Int(_, literal) => {
                let literal = literal.as_ref()?;
                Some(const_eval::literal_suffix_kind(literal.kind))
            }
            ir::ExprKind::Unary { expr, .. } => self.kind(expr),
            ir::ExprKind::Binary { lhs, rhs, .. } => self.kind(lhs).or_else(|| self.kind(rhs)),
            ir::ExprKind::Var(_)
            | ir::ExprKind::FieldAccess { .. }
            | ir::ExprKind::Call { is_path: true, .. } => match self.env.value_of_place(expr) {
                Value::Int { kind, .. } => kind,
                _ => None,
            },
            _ => cast(expr).map(|(kind, _)| kind),
        }
    }
}

/// Whether `expr` names a value: a name, a constant, or a part of one. Code that makes a
/// value can panic first.
fn is_place(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Var(_) | ir::ExprKind::Call { is_path: true, .. } => true,
        ir::ExprKind::FieldAccess { base, .. } => is_place(old::without_old(base)),
        _ => false,
    }
}

/// Whether both expressions read the same name, or the same field of it.
fn is_same_place(lhs: &ir::Expr, rhs: &ir::Expr) -> bool {
    match (&lhs.kind, &rhs.kind) {
        (ir::ExprKind::Var(left), ir::ExprKind::Var(right)) => left == right,
        (
            ir::ExprKind::FieldAccess {
                base: left,
                field: left_field,
            },
            ir::ExprKind::FieldAccess {
                base: right,
                field: right_field,
            },
        ) => left_field == right_field && is_same_place(left, right),
        _ => false,
    }
}

/// Whether both expressions are the same, without a call.
pub(super) fn is_same_value(lhs: &ir::Expr, rhs: &ir::Expr) -> bool {
    is_same_place(lhs, rhs) || same_int_expr(lhs, rhs)
}

/// Whether the operator of `expr` gives a `Bool`.
fn is_condition(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Bool(_) => true,
        ir::ExprKind::Unary { op, .. } => *op == UnaryOp::Not,
        ir::ExprKind::Binary { op, .. } => {
            op.is_comparison() || matches!(op, BinOp::And | BinOp::Or)
        }
        _ => false,
    }
}

/// The type and the value of a cast to an integer type (`n as UInt8`).
fn cast(expr: &ir::Expr) -> Option<(IntKind, &ir::Expr)> {
    let ir::ExprKind::Call { callee, args, .. } = &expr.kind else {
        return None;
    };
    let (ir::ExprKind::Var(name), [value]) = (&callee.kind, args.as_slice()) else {
        return None;
    };
    let target = name.strip_prefix(crate::ast::CAST_BUILTIN_PREFIX)?;
    Some((IntKind::from_type_name(target)?, value))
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
        let (program, diagnostics) = parse(source, "test.liy");
        assert!(diagnostics.is_empty(), "{source}\n{diagnostics:#?}");
        let program = build(&program.expect("program"));
        let mut verdicts = verify_static(&program, "test.liy");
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
        for condition in [
            "x > y",
            "x != 5",
            "on",
            "!on",
            "true",
            "x == x",
            "on && x > y",
        ] {
            assert_eq!(verdict(&function(condition, "-1")), "E4002", "{condition}");
        }
        // The first three are never true, and the prover does not see it.
        for condition in ["g(x)", "x * x < 0", "x > y && y > x", "x + 1 > y"] {
            assert_eq!(verdict(&function(condition, "-1")), "E4003", "{condition}");
        }
        // Here the condition is true, but no call returns `x - y`.
        assert_eq!(
            verdict("fn f(x: UInt8, y: UInt8) -> UInt8 ensures result > 9 { if x < y { if x < 9 { x - y } else { 10 } } else { 10 } }"),
            "E4003"
        );
        assert_eq!(verdict(&function("x < 5", "x - 9")), "E4002");
        assert_eq!(verdict(&function("x < 5", "x / 9 - 9")), "E4002");
        assert_eq!(verdict(&function("x < 5", "g(x) - 9")), "E4003");
    }

    #[test]
    fn a_body_runs_only_when_its_requirements_hold() {
        let verdict_of_ensures = |requires: &str| {
            let source = format!("fn f(x: Int, y: Int) -> Int requires {requires} ensures result > 0 {{ if x > y {{ x }} else {{ y }} }}");
            let (program, diagnostics) = parse(&source, "test.liy");
            assert!(diagnostics.is_empty(), "{source}\n{diagnostics:#?}");
            let program = build(&program.expect("program"));
            let verdicts = verify_static(&program, "test.liy");
            let ensures = verdicts.last().expect("a verdict");
            assert!(ensures.message.contains("ensures"), "{ensures:#?}");
            ensures.code.clone()
        };
        assert_eq!(verdict_of_ensures("x > 0 && y > 0"), "E4005");
        assert_eq!(verdict_of_ensures("x > 0 requires y > 0"), "E4005");
        // After `x <= y`, `y` is not less than `x`.
        assert_eq!(verdict_of_ensures("x > 0"), "E4005");
        assert_eq!(verdict_of_ensures("x > -1"), "E4003");
        assert_eq!(verdict_of_ensures("x < 0 && y < 0"), "E4002");
        assert_eq!(verdict_of_ensures("x < 0 && y < 0 && g(x)"), "E4003");
    }

    #[test]
    fn a_clause_that_no_result_breaks_says_nothing() {
        assert_verdicts(
            "E4018",
            &[
                "fn f(n: Int) -> Int ensures result >= 0 || result < 0 { n / 2 }",
                "fn f(n: Int) -> Int ensures true { g(n) }",
                "fn f(n: Int) -> UInt8 ensures result >= 0 { g(n) }",
                "struct S { v: UInt8 } invariant v >= 0",
            ],
        );
        // Another result would break these.
        assert_verdicts(
            "E4005",
            &[
                "fn f(n: Int) -> Int ensures result >= 1 { 1 }",
                "fn f(n: Int) -> Int ensures result >= 0 || n < 0 { if n < 0 { n } else { 3 } }",
            ],
        );
        let last_verdict = |source: &str| {
            let (program, _) = parse(source, "test.liy");
            let mut verdicts = verify_static(&build(&program.expect("program")), "test.liy");
            verdicts.pop().expect("a verdict").code
        };
        for (clauses, code) in [
            ("requires n >= 0 && n < 100 ensures result >= 1", "E4005"),
            // They only repeat what `requires` says.
            ("requires n > 3 ensures n > 3", "E4018"),
            ("requires n > 3 ensures n > 1 || result > 1", "E4018"),
            // Only some arguments break it.
            ("requires n > 3 ensures n > 4", "E4003"),
        ] {
            let source = format!("fn next(n: Int) -> Int {clauses} {{ n + 1 }}");
            assert_eq!(last_verdict(&source), code, "{clauses}");
        }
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

    /// `levels` conditions inside of each other, in all shapes: the inner one is on
    /// the left or on the right, and the operators change or stay.
    fn nested_conditions(levels: usize) -> Vec<String> {
        let mut conditions = vec!["x > 0".to_string(); 6];
        for n in 1..levels {
            let op = if n % 2 == 0 { "&&" } else { "||" };
            let part = format!("(y > {n} || y < -{n})");
            for (shape, condition) in conditions.iter_mut().enumerate() {
                *condition = match shape {
                    0 => format!("({condition}) {op} y > {n}"),
                    1 => format!("y > {n} {op} ({condition})"),
                    2 => format!("({condition}) && {part}"),
                    3 => format!("{part} && ({condition})"),
                    4 => format!("!({condition}) {op} {part}"),
                    _ => format!("{part} {op} !({condition})"),
                };
            }
        }
        conditions
    }

    #[test]
    fn the_work_for_a_condition_does_not_double_with_each_level() {
        for condition in nested_conditions(60) {
            // With `!`, each `y` fulfills the clause: a `y` that the outer part
            // excludes makes an inner one true.
            let expected = match condition.contains("!(") {
                true => "E4018",
                false => "E4003",
            };
            let source = format!("fn f(x: Int, y: Int) -> Int requires {condition} {{ 1 }}");
            assert_eq!(verdict(&source), expected, "{condition}");
            let source = format!("fn f(x: Int, y: Int) -> Int ensures result > 0 {{ if {condition} {{ 1 }} else {{ 2 }} }}");
            assert_eq!(verdict(&source), "E4005", "{condition}");
        }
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
            "E4018",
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
            "E4018",
            &["fn f(x: Int) -> Int requires true || 10 / x > 1 { 1 }"],
        );
        assert_verdicts(
            "E4005",
            &[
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
            "E4018",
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
            let (program, diagnostics) = parse(&source, "test.liy");
            assert!(diagnostics.is_empty(), "{source}\n{diagnostics:#?}");
            let program = build(&program.expect("program"));
            let verdicts = verify_static(&program, "test.liy");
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
            "E4018",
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
