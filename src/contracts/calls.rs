//! Calls that always break a `requires` clause.
//!
//! The walk follows the places of a body in the order in which the program
//! reaches them, with what is known about each name there. A call is an error
//! when no value that its arguments can have fulfills a clause. A call that may
//! be right stays a check at run time. `Port(0)` counts as a call whose clause is the
//! condition of the type.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::intervals::{
    contradicting_requires, prove_invariant, prove_requires, Constants, Env, Evaluation,
    ProofState, TypeNames,
};
use super::values::{IntRange, Outcomes, Value};
use crate::ast::{decode_internal_const, BinOp, IntPatternValue, RangeBound};
use crate::const_eval::ConstValue;
use crate::ir;
use crate::span::Span;
use crate::totality::{for_each_child, loop_never_exits, Child};

/// What a call names: a function, or a type with a condition that it makes a value of.
#[derive(Clone, Copy)]
pub(super) enum Callee<'p> {
    Function(&'p ir::Function),
    Type(&'p ir::StructDef),
}

/// A call whose arguments never fulfill `clause` of `callee`.
pub(super) struct BrokenCall<'p> {
    pub(super) callee: Callee<'p>,
    pub(super) clause: &'p ir::Expr,
    pub(super) span: Span,
    /// The names and fields in the clause that something is known about.
    pub(super) values: Vec<(String, String)>,
}

/// The functions of a program that have a `requires` clause, without those that
/// no call can fulfill (`E4001`).
pub(super) struct Callees<'p> {
    functions: BTreeMap<ir::SymbolId, &'p ir::Function>,
    /// The refinement types and the newtypes with a condition, by name.
    conditions: BTreeMap<&'p str, &'p ir::StructDef>,
    constants: Rc<Constants>,
    types: BTreeMap<ir::TypeId, String>,
    program: &'p ir::Program,
}

impl<'p> Callees<'p> {
    /// `None` when no function of the program has such a clause.
    pub(super) fn of_program(program: &'p ir::Program) -> Option<Self> {
        let has_requires = |func: &&ir::Function| {
            func.requires.is_some() && !func.is_extern && !is_never_callable(func, program)
        };
        let functions = functions(program).filter(has_requires);
        let functions = functions.map(|func| (func.symbol, func));
        let mut functions = functions.collect::<BTreeMap<_, _>>();
        // A call through a bound or a `dyn` value names the trait method.
        for (declared, contract) in &program.trait_contracts {
            let contract = functions.get(contract).copied();
            functions.extend(contract.map(|contract| (*declared, contract)));
        }
        for (method, inherited) in &program.inherited_contracts {
            let known = inherited.for_callers.as_deref().filter(has_requires);
            functions.extend(known.map(|known| (*method, known)));
        }
        let conditions = program.items.iter().filter_map(|item| match item {
            ir::Item::Struct(def) if def.shape.is_one_value() => {
                let condition = def.invariant.as_ref()?;
                let state = prove_invariant(&def.fields, condition, program);
                (state != ProofState::False).then_some((def.name.as_str(), def))
            }
            _ => None,
        });
        let conditions = conditions.collect::<BTreeMap<_, _>>();
        if functions.is_empty() && conditions.is_empty() {
            return None;
        }
        let types = program.types.iter();
        let types = types.map(|def| (def.id, def.repr.clone())).collect();
        let constants = Rc::new(constants(program, &types));
        Some(Self {
            functions,
            conditions,
            constants,
            types,
            program,
        })
    }

    /// The function or the trait method that the call `node` names.
    fn symbol_of(&self, node: ir::NodeId, symbol: Option<ir::SymbolId>) -> Option<ir::SymbolId> {
        symbol.or_else(|| self.program.dyn_calls.get(&node).copied())
    }

    /// The broken calls in the contracts and in the body of `func`, without those in the
    /// clauses that it has from its trait. The trait reports them.
    pub(super) fn broken_in_function(&self, func: &'p ir::Function) -> Vec<BrokenCall<'p>> {
        if func.default_method == ir::DefaultMethod::Inherited {
            return Vec::new();
        }
        let breaks_contracts = func.attrs.iter().any(|attr| attr.name == "should_panic");
        let clauses = func.requires.iter().chain(&func.ensures);
        let has_calls = clauses.clone().any(|clause| self.has_calls(clause))
            || self.has_calls_in_block(&func.body);
        if breaks_contracts || !has_calls {
            return Vec::new();
        }
        let mut walk = self.walk();
        for param in &func.params {
            let value = Value::of_type(param.ty, &self.types);
            // `&mut self` can change in the body.
            walk.bind(&param.name, value, !param.mutable_receiver);
        }
        let inherited = self.program.inherited_contracts.get(&func.symbol);
        if let Some(requires) = &func.requires {
            if !inherited.is_some_and(|it| it.has_requires) {
                walk.expr(requires);
            }
            walk.assume(requires);
        }
        let start = walk.env.clone();
        walk.block(&func.body);
        walk.env = start;
        walk.bind("result", Value::of_type(func.ret_type, &self.types), true);
        let of_trait = inherited.map_or(0, |it| it.ensures_count);
        for (index, clause) in func.ensures_clauses().into_iter().enumerate() {
            if index >= of_trait {
                walk.expr(clause);
            }
            walk.assume(clause);
        }
        walk.broken
    }

    /// The broken calls in the invariant of `strukt`.
    pub(super) fn broken_in_struct(&self, strukt: &'p ir::StructDef) -> Vec<BrokenCall<'p>> {
        let mut walk = self.walk();
        if let Some(invariant) = &strukt.invariant {
            for field in &strukt.fields {
                walk.bind(&field.name, Value::of_type(field.ty, &self.types), true);
            }
            walk.expr(invariant);
        }
        walk.broken
    }

    fn walk<'c>(&'c self) -> Walk<'p, 'c> {
        Walk {
            callees: self,
            env: Some(Env::checked(self.constants.clone(), self.program)),
            awaited: None,
            broken: Vec::new(),
        }
    }

    fn has_calls(&self, expr: &ir::Expr) -> bool {
        if let ir::ExprKind::Call { symbol, .. } = &expr.kind {
            let symbol = self.symbol_of(expr.node, *symbol);
            if symbol.is_some_and(|symbol| self.functions.contains_key(&symbol)) {
                return true;
            }
        }
        if matches!(&expr.kind, ir::ExprKind::StructInit { name, .. } if self.conditions.contains_key(name.as_str()))
        {
            return true;
        }
        let mut found = false;
        for_each_child(expr, &mut |child| {
            found = found
                || match child {
                    Child::Expr(expr) => self.has_calls(expr),
                    Child::Block(block) => self.has_calls_in_block(block),
                };
        });
        found
    }

    fn has_calls_in_block(&self, block: &ir::Block) -> bool {
        let in_stmts = block.stmts.iter().any(|stmt| match stmt {
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Assign { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => self.has_calls(expr),
            ir::Stmt::Return { expr, .. } => expr.as_ref().is_some_and(|it| self.has_calls(it)),
        });
        in_stmts || block.tail.as_ref().is_some_and(|tail| self.has_calls(tail))
    }
}

/// Whether the `requires` clauses of `func` are never true.
fn is_never_callable(func: &ir::Function, types: &dyn TypeNames) -> bool {
    let is_false = |clause: &&ir::Expr| prove_requires(func, clause, types) == ProofState::False;
    func.requires_clauses().iter().any(is_false) || contradicting_requires(func, types).is_some()
}

/// The functions and the methods of a program.
pub(super) fn functions(program: &ir::Program) -> impl Iterator<Item = &ir::Function> {
    program.items.iter().flat_map(|item| match item {
        ir::Item::Function(func) => std::slice::from_ref(func),
        ir::Item::Impl(def) => &def.methods,
        _ => &[],
    })
}

pub(super) fn constants(program: &ir::Program, types: &dyn TypeNames) -> Constants {
    let paths = program.constant_values.iter();
    let paths = paths.filter_map(|(node, value)| {
        let value = match value {
            ConstValue::Int { value, kind } => {
                Value::int(IntRange::exactly(value.to_i128()?), *kind)
            }
            ConstValue::Bool(value) => Value::Bool(Outcomes::only(*value)),
            _ => return None,
        };
        Some((*node, value))
    });
    let paths = paths.collect::<BTreeMap<_, _>>();

    let mut names = BTreeMap::new();
    let mut ambiguous = BTreeSet::new();
    let only_paths = Constants {
        names: BTreeMap::new(),
        paths: paths.clone(),
    };
    let only_paths = Env::checked(Rc::new(only_paths), program);
    for func in functions(program) {
        let Some(name) = decode_internal_const(&func.name) else {
            continue;
        };
        let value = func.body.tail.as_ref();
        let value = value.map_or(Value::Other, |it| {
            Evaluation::of_body(&only_paths).value(it)
        });
        let value = Value::of_type(func.ret_type, types).when(&value);
        if names.insert(name.to_string(), value).is_some() {
            ambiguous.insert(name.to_string());
        }
    }
    names.retain(|name, _| !ambiguous.contains(name));
    Constants { names, paths }
}

struct Walk<'p, 'c> {
    callees: &'c Callees<'p>,
    /// What is known at the present place; `None` when the program cannot get
    /// there.
    env: Option<Env<'p>>,
    /// The operand of the last `await`.
    awaited: Option<&'p ir::Expr>,
    broken: Vec<BrokenCall<'p>>,
}

impl<'p> Walk<'p, '_> {
    fn bind(&mut self, name: &str, value: Value, is_fixed: bool) {
        if let Some(env) = &mut self.env {
            env.bind(name, value, is_fixed);
        }
    }

    /// The program goes on only when `cond` is true.
    fn assume(&mut self, cond: &'p ir::Expr) {
        self.env = self.places(cond, true);
    }

    fn places(&self, cond: &'p ir::Expr, truth: bool) -> Option<Env<'p>> {
        Env::join(self.env.clone()?.split(cond, truth))
    }

    fn value(&self, expr: &ir::Expr) -> Value {
        match &self.env {
            Some(env) => Evaluation::of_body(env).value(expr),
            None => Value::Other,
        }
    }

    fn block(&mut self, block: &'p ir::Block) {
        let Some(scope) = self.env.as_ref().map(Env::scope) else {
            return;
        };
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        if let Some(tail) = &block.tail {
            self.expr(tail);
        }
        if let Some(env) = &mut self.env {
            env.leave_scope(scope);
        }
    }

    fn stmt(&mut self, stmt: &'p ir::Stmt) {
        match stmt {
            ir::Stmt::Let {
                name,
                mutable,
                ty,
                pattern,
                expr,
                ..
            } => {
                self.expr(expr);
                let known = self.value(expr);
                let value = match (ty, mutable) {
                    (Some(ty), false) => Value::of_type(*ty, &self.callees.types).when(&known),
                    (Some(ty), true) => Value::of_type(*ty, &self.callees.types),
                    (None, false) => known,
                    (None, true) => type_of(&known),
                };
                if let Some(pattern) = pattern {
                    self.bind_pattern(pattern, &value);
                }
                self.bind(name, value, !mutable);
            }
            ir::Stmt::Assign { expr, .. } | ir::Stmt::Expr { expr, .. } => self.expr(expr),
            ir::Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    self.expr(expr);
                }
                self.env = None;
            }
            ir::Stmt::Assert { expr, .. } => {
                self.expr(expr);
                self.assume(expr);
            }
        }
    }

    fn expr(&mut self, expr: &'p ir::Expr) {
        if self.env.is_none() {
            return;
        }
        match &expr.kind {
            ir::ExprKind::Binary {
                op: op @ (BinOp::And | BinOp::Or),
                lhs,
                rhs,
            } => {
                self.expr(lhs);
                let after_left = self.env.clone();
                self.assume_value(lhs, *op == BinOp::And);
                self.expr(rhs);
                self.env = after_left;
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.expr(cond);
                let mut ends = Vec::new();
                for (block, truth) in [(then_block, true), (else_block, false)] {
                    let start = self.env.clone();
                    self.assume_value(cond, truth);
                    self.block(block);
                    ends.extend(std::mem::replace(&mut self.env, start));
                }
                self.env = Env::join(ends);
            }
            // A fact is about a name that a loop cannot write to, so it holds in
            // each round.
            ir::ExprKind::While { cond, body, .. } => {
                self.expr(cond);
                let start = self.env.clone();
                self.assume_value(cond, true);
                self.block(body);
                let is_endless = matches!(cond.kind, ir::ExprKind::Bool(true));
                self.env = start.filter(|_| !is_endless || !loop_never_exits(body));
            }
            ir::ExprKind::Loop { body, .. } => {
                let start = self.env.clone();
                self.block(body);
                self.env = start.filter(|_| !loop_never_exits(body));
            }
            ir::ExprKind::Break { expr, .. } | ir::ExprKind::Return { expr } => {
                if let Some(expr) = expr {
                    self.expr(expr);
                }
                self.env = None;
            }
            ir::ExprKind::Continue { .. } => self.env = None,
            ir::ExprKind::Match { expr, arms } => {
                self.expr(expr);
                let value = self.value(expr);
                let mut ends = Vec::new();
                for arm in arms {
                    let start = self.env.clone();
                    let scope = start.as_ref().map_or(0, Env::scope);
                    self.arm(arm, expr, &value);
                    if let Some(env) = &mut self.env {
                        env.leave_scope(scope);
                    }
                    ends.extend(std::mem::replace(&mut self.env, start));
                }
                self.env = Env::join(ends);
            }
            ir::ExprKind::Closure { params, body, .. } => {
                let start = self.env.clone();
                for param in params {
                    let value = param
                        .ty
                        .map_or(Value::Other, |ty| Value::of_type(ty, &self.callees.types));
                    self.bind(&param.name, value, true);
                }
                self.block(body);
                self.env = start;
            }
            _ => {
                if let ir::ExprKind::Await { expr } = &expr.kind {
                    self.awaited = Some(expr);
                }
                let is_awaited = self.awaited.is_some_and(|it| std::ptr::eq(it, expr));
                for_each_child(expr, &mut |child| match child {
                    Child::Expr(expr) => self.expr(expr),
                    Child::Block(block) => self.block(block),
                });
                if let ir::ExprKind::StructInit { name, fields } = &expr.kind {
                    self.make(name, fields, expr.span);
                }
                if let ir::ExprKind::Call {
                    callee,
                    args,
                    symbol,
                    ..
                } = &expr.kind
                {
                    let Some(symbol) = self.callees.symbol_of(expr.node, *symbol) else {
                        return;
                    };
                    // An `async fn` only runs when something waits for it.
                    let is_async = |func: &&ir::Function| func.is_async;
                    let is_future = self.callees.functions.get(&symbol).is_some_and(is_async);
                    if is_awaited || !is_future {
                        self.call(symbol, callee, args, expr.span);
                    }
                }
            }
        }
    }

    /// The program goes on only when `cond` is `truth`.
    fn assume_value(&mut self, cond: &'p ir::Expr, truth: bool) {
        self.env = self.places(cond, truth);
    }

    /// Walks an arm of a `match` of `matched`, which has the value `value`.
    fn arm(&mut self, arm: &'p ir::MatchArm, matched: &ir::Expr, value: &Value) {
        if !can_match(&arm.pattern, value) {
            self.env = None;
            return;
        }
        let of_pattern = match arm.pattern.kind {
            ir::PatternKind::Bool(expected) => Some(Value::Bool(Outcomes::only(expected))),
            _ => integers_of(&arm.pattern).map(|range| Value::int(range, None)),
        };
        if let Some(known) = of_pattern {
            self.env = self
                .env
                .take()
                .and_then(|env| env.with_place(matched, known));
        }
        self.bind_pattern(&arm.pattern, value);
        if let Some(guard) = &arm.guard {
            self.expr(guard);
            self.assume(guard);
        }
        self.expr(&arm.body);
    }

    /// Binds the names of `pattern`, which matches `value`.
    fn bind_pattern(&mut self, pattern: &ir::Pattern, value: &Value) {
        match &pattern.kind {
            ir::PatternKind::Var(name) => self.bind(name, value.clone(), true),
            ir::PatternKind::Binding { name, pattern } => {
                let of_pattern = integers_of(pattern);
                self.bind(name, value.clone().with_range(of_pattern), true);
                self.bind_pattern(pattern, value);
            }
            ir::PatternKind::Struct { fields, .. } => {
                for field in fields {
                    self.bind_pattern(&field.pattern, &value.field(&field.name));
                }
            }
            ir::PatternKind::Variant { args, .. } => {
                for arg in args {
                    self.bind_pattern(arg, &Value::Other);
                }
            }
            // Each part binds the same names, to other places of the value.
            ir::PatternKind::Or { patterns } => {
                if let Some(first) = patterns.first() {
                    self.bind_pattern(first, &Value::Other);
                }
            }
            _ => {}
        }
    }

    fn call(&mut self, symbol: ir::SymbolId, name: &ir::Expr, args: &[ir::Expr], span: Span) {
        let (Some(callee), Some(_)) = (self.callees.functions.get(&symbol), &self.env) else {
            return;
        };
        let Some(args) = all_args(callee, name, args) else {
            return;
        };
        let mut entry = Env::checked(self.callees.constants.clone(), self.callees.program);
        for (param, arg) in callee.params.iter().zip(args) {
            let value = Value::of_type(param.ty, &self.callees.types).when(&self.value(arg));
            if value.is_impossible() {
                // The program panics before the call.
                return;
            }
            entry.bind(&param.name, value, true);
        }
        let callee = *callee;
        self.check_clauses(
            Callee::Function(callee),
            callee.requires_clauses(),
            entry,
            span,
        );
    }

    /// `Port(0)`: the constructor checks the condition of the type `name`.
    fn make(&mut self, name: &str, fields: &[(String, ir::Expr, Span)], span: Span) {
        let (Some(def), Some(_)) = (self.callees.conditions.get(name).copied(), &self.env) else {
            return;
        };
        let mut entry = Env::checked(self.callees.constants.clone(), self.callees.program);
        for (field, (_, arg, _)) in def.fields.iter().zip(fields) {
            let value = Value::of_type(field.ty, &self.callees.types).when(&self.value(arg));
            if value.is_impossible() {
                return;
            }
            entry.bind(&field.name, value, true);
        }
        let clauses = def.invariant.iter().collect();
        self.check_clauses(Callee::Type(def), clauses, entry, span);
    }

    /// Notes the first of `clauses` that is never true for the values in `entry`.
    fn check_clauses(
        &mut self,
        callee: Callee<'p>,
        clauses: Vec<&'p ir::Expr>,
        entry: Env,
        span: Span,
    ) {
        let Some(clause) = clauses.into_iter().find(|it| entry.is_never_true(it)) else {
            return;
        };
        let mut parts = conjuncts(clause).into_iter();
        let clause = parts
            .find(|part| entry.is_never_true(part))
            .unwrap_or(clause);
        let mut values = Vec::new();
        describe_values(clause, &entry, &mut values);
        self.broken.push(BrokenCall {
            callee,
            clause,
            span,
            values,
        });
    }
}

/// The arguments of a call of `callee` in the order of its parameters. In
/// `value.method(args)`, the receiver is a part of the called `name`.
pub(super) fn all_args<'e>(
    callee: &ir::Function,
    name: &'e ir::Expr,
    args: &'e [ir::Expr],
) -> Option<Vec<&'e ir::Expr>> {
    let receiver = match &name.kind {
        ir::ExprKind::FieldAccess { base, .. } if args.len() + 1 == callee.params.len() => {
            Some(base.as_ref())
        }
        _ => None,
    };
    let args = receiver.into_iter().chain(args).collect::<Vec<_>>();
    (args.len() == callee.params.len()).then_some(args)
}

/// The parts of `a && b && c`.
pub(crate) fn conjuncts(clause: &ir::Expr) -> Vec<&ir::Expr> {
    match &clause.kind {
        ir::ExprKind::Binary {
            op: BinOp::And,
            lhs,
            rhs,
        } => [conjuncts(lhs), conjuncts(rhs)].concat(),
        _ => vec![clause],
    }
}

/// What the type of `value` says about each of its values.
fn type_of(value: &Value) -> Value {
    match value {
        Value::Int {
            kind: Some(kind), ..
        } => Value::int(IntRange::of_kind(*kind), Some(*kind)),
        Value::Bool(_) => Value::Bool(Outcomes::YES_OR_NO),
        Value::Plain => Value::Plain,
        _ => Value::Other,
    }
}

/// Whether `pattern` can match `value`, as far as numbers and `Bool`s tell.
fn can_match(pattern: &ir::Pattern, value: &Value) -> bool {
    match (&pattern.kind, value) {
        (ir::PatternKind::Bool(expected), Value::Bool(outcomes)) => match expected {
            true => outcomes.yes,
            false => outcomes.no,
        },
        _ => {
            let both = value.range().zip(integers_of(pattern));
            !both.is_some_and(|(range, pattern)| range.meet(pattern).is_empty())
        }
    }
}

/// The integers that `pattern` matches at most, when it is about integers.
fn integers_of(pattern: &ir::Pattern) -> Option<IntRange> {
    match &pattern.kind {
        ir::PatternKind::Int(value, _) => value.to_i128().map(IntRange::exactly),
        ir::PatternKind::Range {
            start,
            end,
            inclusive,
        } => {
            let bound = |bound: &Option<RangeBound>| match bound {
                None => Some(None),
                Some(RangeBound::Int(value)) => IntPatternValue::to_i128(*value).map(Some),
                Some(_) => None,
            };
            let (lower, mut upper) = (bound(start)?, bound(end)?);
            if !inclusive {
                upper = upper.and_then(|upper| upper.checked_sub(1));
            }
            Some(IntRange { lower, upper })
        }
        ir::PatternKind::Or { patterns } => {
            let mut ranges = patterns.iter().map(integers_of);
            let first = ranges.next()??;
            ranges.try_fold(first, |all, range| Some(all.join(range?)))
        }
        ir::PatternKind::Binding { pattern, .. } => integers_of(pattern),
        _ => None,
    }
}

/// Collects a text for each name and field in `clause` that `entry` knows more
/// about than its type tells.
fn describe_values(clause: &ir::Expr, entry: &Env, values: &mut Vec<(String, String)>) {
    each_place(clause, &mut |place| {
        let name = super::text::expr(place);
        let known = describe(&entry.value_of_place(place));
        if let Some(known) = known.filter(|_| values.iter().all(|(other, _)| *other != name)) {
            values.push((name, known));
        }
    });
}

/// Calls `f` for each name and each constant of a type in `clause`, and for each
/// field instead of its name.
pub(crate) fn each_place<'e>(clause: &'e ir::Expr, f: &mut dyn FnMut(&'e ir::Expr)) {
    if matches!(
        clause.kind,
        ir::ExprKind::Var(_)
            | ir::ExprKind::FieldAccess { .. }
            | ir::ExprKind::Call { is_path: true, .. }
    ) {
        return f(clause);
    }
    for_each_child(clause, &mut |child| {
        if let Child::Expr(expr) = child {
            each_place(expr, f);
        }
    });
}

/// "`-1`", "at most `-1`, for example `-1`".
fn describe(value: &Value) -> Option<String> {
    let (range, kind) = match value {
        Value::Bool(outcomes) => {
            let is_known = outcomes.yes != outcomes.no;
            return is_known.then(|| format!("`{}`", outcomes.yes));
        }
        Value::Int { range, kind } => (*range, *kind),
        _ => return None,
    };
    if let Some(value) = range.single_value() {
        return Some(format!("`{value}`"));
    }
    let limits = kind.map_or(IntRange::ALL, IntRange::of_kind);
    let lower = range.lower.filter(|_| range.lower != limits.lower);
    let upper = range.upper.filter(|_| range.upper != limits.upper);
    let text = match (lower, upper) {
        (Some(lower), Some(upper)) => format!("from `{lower}` to `{upper}`"),
        (Some(lower), None) => format!("at least `{lower}`"),
        (None, Some(upper)) => format!("at most `{upper}`"),
        (None, None) => return None,
    };
    let example = 0
        .max(range.lower.unwrap_or(0))
        .min(range.upper.unwrap_or(i128::MAX));
    Some(format!("{text}, for example `{example}`"))
}
