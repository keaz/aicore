//! The walk through a function: from its code to the questions for the solver.
//!
//! The walk goes once through the body, in the order in which the program does.
//! A [`State`] says which condition leads to a place and which value each name
//! has there. Where two ways meet, a value is one or the other. A place that the
//! walk does not know the value of gets a new free name, so the solver tries each
//! value of its type.

use std::collections::BTreeSet;

use super::program::{Constant, Type, TypedProgram};
use super::terms::{Term, Terms, Unknown};
use super::Place;
use crate::ast::{
    BinOp, IntPatternValue as ExactInt, RangeBound, UnaryOp, CAST_BUILTIN_PREFIX,
    FOR_RANGE_STEP_BUILTIN,
};
use crate::const_eval::IntKind;
use crate::contracts::calls::all_args;
use crate::contracts::text;
use crate::ir;
use crate::totality::{for_each_child, range_for_loop, Child};

/// A longer expression is cut in a message.
const MAX_TEXT: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Value {
    Int { term: Term, kind: IntKind },
    Bool(Term),
    Unit,
    Other,
}

/// A name that the program can use at a place.
#[derive(Debug, Clone)]
struct Local {
    name: String,
    value: Value,
    is_mutable: bool,
    /// Something else can write to it: a `&mut` reference or a closure.
    is_shared: bool,
}

/// What is true at a place that the program can get to.
#[derive(Debug, Clone)]
struct State {
    /// The condition under which the program gets here.
    path: Term,
    locals: Vec<Local>,
}

/// A way out of a function or a loop.
struct Exit {
    state: State,
    value: Value,
}

struct LoopExits<'p> {
    label: Option<&'p String>,
    /// How many names the program can use around the loop.
    scope: usize,
    exits: Vec<Exit>,
}

/// A clause that the solver has to prove.
pub(super) struct Obligation<'p> {
    pub(super) place: Place<'p>,
    pub(super) clause: &'p ir::Expr,
    /// True when the program gets to the clause, and it is false or panics.
    pub(super) is_open: Term,
    /// True when the program gets to the clause, and it is false.
    pub(super) is_broken: Term,
}

/// The questions about one function.
pub(super) struct Questions<'p> {
    pub(super) terms: Terms,
    /// The parameters of the function. A parameter without a term has a type that
    /// the solver knows nothing about.
    pub(super) params: Vec<(&'p ir::Param, Type, Option<Term>)>,
    pub(super) obligations: Vec<Obligation<'p>>,
}

/// Collects the clauses that `func` has to fulfill, without those that `is_proved`
/// knows about.
pub(super) fn questions<'p>(
    program: &TypedProgram<'p>,
    is_proved: &dyn Fn(&'p ir::Function, &'p ir::Expr) -> bool,
    func: &'p ir::Function,
) -> Questions<'p> {
    let mut walk = Walk {
        program,
        is_proved,
        terms: Terms::default(),
        state: Some(State {
            path: Term::Bool(true),
            locals: Vec::new(),
        }),
        returns: Vec::new(),
        loops: Vec::new(),
        obligations: Vec::new(),
        awaited: None,
        return_type: program.type_with_id(func.ret_type),
        is_inside_call: false,
    };
    let mut params = Vec::new();
    for param in &func.params {
        let ty = program.type_with_id(param.ty);
        let (value, term) = walk.input(ty);
        params.push((param, ty, term));
        walk.bind_param(param, value);
    }
    walk.function(func);
    Questions {
        terms: walk.terms,
        params,
        obligations: walk.obligations,
    }
}

struct Walk<'p, 'c> {
    program: &'c TypedProgram<'p>,
    is_proved: &'c dyn Fn(&'p ir::Function, &'p ir::Expr) -> bool,
    terms: Terms,
    /// `None` when the program cannot get to the present place.
    state: Option<State>,
    returns: Vec<Exit>,
    loops: Vec<LoopExits<'p>>,
    obligations: Vec<Obligation<'p>>,
    /// The operand of the last `await`.
    awaited: Option<ir::NodeId>,
    return_type: Type,
    /// The walk is in a contract of a called function. That function has the
    /// obligations there.
    is_inside_call: bool,
}

impl<'p> Walk<'p, '_> {
    fn function(&mut self, func: &'p ir::Function) {
        for clause in func.requires_clauses() {
            self.require(clause, None);
        }
        let Some(start) = self.state.clone() else {
            return;
        };
        let result = self.block(&func.body);
        self.return_value(result, func.body.tail.as_deref());
        let clauses = func.ensures_clauses();
        for exit in std::mem::take(&mut self.returns) {
            self.state = Some(State {
                path: exit.state.path,
                locals: start.locals.clone(),
            });
            self.bind("result", exit.value, false);
            for clause in &clauses {
                let is_proved = (self.is_proved)(func, clause);
                self.require(clause, (!is_proved).then_some(Place::Return));
            }
        }
    }

    /// The program goes on only when `clause` is true. This is a question for the
    /// solver when the clause has a `place`.
    fn require(&mut self, clause: &'p ir::Expr, place: Option<Place<'p>>) {
        let Some(before) = self.path() else {
            return;
        };
        let value = self.condition(clause);
        let after = self.path().unwrap_or(Term::Bool(false));
        self.assume(value);
        let Some(place) = place else {
            return;
        };
        let is_true = self.terms.and(after, value);
        let is_not_true = self.terms.not(is_true);
        let is_open = self.terms.and(before, is_not_true);
        let is_false = self.terms.not(value);
        let is_broken = self.terms.and(after, is_false);
        // The program gets to the clause on more than one way.
        let known = self.obligations.iter_mut().find(|known| {
            let is_same_place = match (known.place, place) {
                (Place::Call { node: a, .. }, Place::Call { node: b, .. }) => a == b,
                (Place::Return, Place::Return) => true,
                _ => false,
            };
            is_same_place && std::ptr::eq(known.clause, clause)
        });
        match known {
            Some(known) => {
                known.is_open = self.terms.or(known.is_open, is_open);
                known.is_broken = self.terms.or(known.is_broken, is_broken);
            }
            None => self.obligations.push(Obligation {
                place,
                clause,
                is_open,
                is_broken,
            }),
        }
    }

    fn path(&self) -> Option<Term> {
        self.state.as_ref().map(|state| state.path)
    }

    /// The program goes on only when `cond` is true.
    fn assume(&mut self, cond: Term) {
        if let Some(state) = &mut self.state {
            state.path = self.terms.and(state.path, cond);
            if state.path == Term::Bool(false) {
                self.state = None;
            }
        }
    }

    /// The state when `cond` is false. The walk goes on with the other one.
    fn split(&mut self, cond: Term) -> Option<State> {
        let start = self.state.clone();
        let opposite = self.terms.not(cond);
        self.assume(opposite);
        let other = std::mem::replace(&mut self.state, start);
        self.assume(cond);
        other
    }

    /// The place where the `exits` meet, and the value there.
    fn join(&mut self, exits: Vec<Exit>) -> (Option<State>, Value) {
        let mut joined: Option<Exit> = None;
        for first in exits.into_iter().rev() {
            joined = Some(match joined {
                None => first,
                Some(second) => {
                    let is_first = first.state.path;
                    let locals = first.state.locals.into_iter().zip(second.state.locals);
                    let locals = locals.map(|(a, b)| Local {
                        value: self.choose(is_first, a.value, b.value),
                        is_shared: a.is_shared || b.is_shared,
                        ..a
                    });
                    let locals = locals.collect();
                    let path = self.terms.or(is_first, second.state.path);
                    Exit {
                        state: State { path, locals },
                        value: self.choose(is_first, first.value, second.value),
                    }
                }
            });
        }
        match joined {
            Some(exit) => (Some(exit.state), exit.value),
            None => (None, Value::Other),
        }
    }

    fn choose(&mut self, cond: Term, a: Value, b: Value) -> Value {
        match (a, b) {
            (
                Value::Int { term: a, kind },
                Value::Int {
                    term: b,
                    kind: other,
                },
            ) if kind == other => {
                let term = self.terms.choose(cond, a, b);
                Value::Int { term, kind }
            }
            (Value::Bool(a), Value::Bool(b)) => Value::Bool(self.terms.choose(cond, a, b)),
            (Value::Unit, Value::Unit) => Value::Unit,
            _ => Value::Other,
        }
    }

    fn bind(&mut self, name: &str, value: Value, is_mutable: bool) {
        if let Some(state) = &mut self.state {
            state.locals.push(Local {
                name: name.to_string(),
                value,
                is_mutable,
                is_shared: false,
            });
        }
    }

    fn bind_param(&mut self, param: &ir::Param, value: Value) {
        self.bind(&param.name, value, param.mutable_receiver);
        if param.mutable_receiver {
            self.share(Some(&param.name));
        }
    }

    fn scope(&self) -> usize {
        self.state.as_ref().map_or(0, |state| state.locals.len())
    }

    fn leave_scope(&mut self, scope: usize) {
        if let Some(state) = &mut self.state {
            state.locals.truncate(scope);
        }
    }

    fn local(&mut self, name: &str) -> Option<&mut Local> {
        let locals = &mut self.state.as_mut()?.locals;
        locals.iter_mut().rev().find(|local| local.name == name)
    }

    /// A new value of the type `ty`, with its term.
    fn input(&mut self, ty: Type) -> (Value, Option<Term>) {
        match ty {
            Type::Int(kind) => {
                let term = self.terms.input(Some(kind));
                (Value::Int { term, kind }, Some(term))
            }
            Type::Bool => {
                let term = self.terms.input(None);
                (Value::Bool(term), Some(term))
            }
            Type::Unit => (Value::Unit, None),
            Type::Never | Type::Other => (Value::Other, None),
        }
    }

    /// Any value of the type `ty`, for the expression `text`.
    fn any(&mut self, ty: Type, text: &str) -> Value {
        let what = format!("the value of `{text}`");
        match ty {
            Type::Int(kind) => {
                let term = self.terms.unknown(Some(kind), Unknown { what });
                Value::Int { term, kind }
            }
            Type::Bool => Value::Bool(self.terms.unknown(None, Unknown { what })),
            Type::Unit => Value::Unit,
            Type::Never | Type::Other => Value::Other,
        }
    }

    /// Any value of the type of `expr`.
    fn unknown(&mut self, expr: &ir::Expr) -> Value {
        let ty = self.program.type_of(expr);
        self.any(ty, &short_text(expr))
    }

    /// Any value of the type of `expr`, when its code returns at all.
    fn unknown_code(&mut self, expr: &ir::Expr) -> Value {
        let ty = self.program.type_of(expr);
        self.may_return(expr);
        if ty == Type::Never {
            self.state = None;
        }
        self.any(ty, &short_text(expr))
    }

    fn may_return(&mut self, expr: &ir::Expr) {
        let what = format!("what `{}` does", short_text(expr));
        let returns = self.terms.unknown(None, Unknown { what });
        self.assume(returns);
    }

    /// `value` in a place of the type `ty`.
    fn converted(&mut self, value: Value, ty: Type, expr: &ir::Expr) -> Value {
        match (value, ty) {
            (Value::Int { term, .. }, Type::Int(kind)) => Value::Int { term, kind },
            (Value::Bool(_), Type::Bool) | (Value::Unit, Type::Unit) => value,
            _ => self.any(ty, &short_text(expr)),
        }
    }

    fn block(&mut self, block: &'p ir::Block) -> Value {
        let scope = self.scope();
        for stmt in &block.stmts {
            if self.state.is_none() {
                return Value::Other;
            }
            self.stmt(stmt);
        }
        let value = match &block.tail {
            Some(tail) => self.value(tail),
            None => Value::Unit,
        };
        self.leave_scope(scope);
        value
    }

    fn stmt(&mut self, stmt: &'p ir::Stmt) {
        match stmt {
            ir::Stmt::Let {
                symbol,
                name,
                mutable,
                ty,
                pattern,
                expr,
                ..
            } => {
                let mut value = self.value(expr);
                let ty = match ty {
                    Some(ty) => self.program.type_with_id(*ty),
                    None => match self.program.type_of_binding(*symbol) {
                        Type::Other => type_of(value),
                        ty => ty,
                    },
                };
                value = self.converted(value, ty, expr);
                if let Some(pattern) = pattern {
                    self.pattern(pattern, value);
                }
                self.bind(name, value, *mutable);
            }
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                ..
            } => {
                let new = self.value(expr);
                let writes_target = names_written(self.program, expr).contains(target.as_str());
                let Some(local) = self.local(target).filter(|_| path.is_empty()) else {
                    return;
                };
                let old = local.value;
                let value = match (op, old) {
                    (_, Value::Other) => Value::Other,
                    (Some(op), Value::Int { kind, .. }) => {
                        match self.operation(*op, old, new, expr) {
                            Some(value) if !writes_target => value,
                            _ => self.any(Type::Int(kind), target),
                        }
                    }
                    (Some(_), _) => self.any(type_of(old), target),
                    (None, _) => self.converted(new, type_of(old), expr),
                };
                if let Some(local) = self.local(target) {
                    local.value = value;
                }
            }
            ir::Stmt::Expr { expr, .. } => {
                self.value(expr);
            }
            ir::Stmt::Return { expr, .. } => self.return_expr(expr.as_ref()),
            ir::Stmt::Assert { expr, .. } => {
                let cond = self.condition(expr);
                self.assume(cond);
            }
        }
    }

    fn return_expr(&mut self, expr: Option<&'p ir::Expr>) {
        let value = expr.map_or(Value::Unit, |expr| self.value(expr));
        self.return_value(value, expr);
    }

    /// The function returns `value`, which `expr` gives.
    fn return_value(&mut self, value: Value, expr: Option<&ir::Expr>) {
        let value = match expr {
            Some(expr) => self.converted(value, self.return_type, expr),
            None => value,
        };
        self.returns.extend({
            let state = self.state.take();
            state.map(|state| Exit { state, value })
        });
    }

    /// The value of `expr` as a condition.
    fn condition(&mut self, expr: &'p ir::Expr) -> Term {
        let value = self.value(expr);
        match self.converted(value, Type::Bool, expr) {
            Value::Bool(term) => term,
            _ => unreachable!("a `Bool`"),
        }
    }

    fn value(&mut self, expr: &'p ir::Expr) -> Value {
        if self.state.is_none() {
            return Value::Other;
        }
        match &expr.kind {
            ir::ExprKind::Int(value, _) => match self.program.type_of(expr) {
                Type::Int(kind) => Value::Int {
                    term: Term::Int(ExactInt::from(*value)),
                    kind,
                },
                _ => Value::Other,
            },
            ir::ExprKind::Bool(value) => Value::Bool(Term::Bool(*value)),
            ir::ExprKind::Unit => Value::Unit,
            ir::ExprKind::Float(..) | ir::ExprKind::Char(_) | ir::ExprKind::String(_) => {
                Value::Other
            }
            ir::ExprKind::Var(name) => self.name(name, expr),
            ir::ExprKind::Unary { op, expr: inner } => self.unary(*op, inner, expr),
            ir::ExprKind::Binary { op, lhs, rhs } => match op {
                BinOp::And | BinOp::Or => self.logic(*op, lhs, rhs),
                _ => {
                    let (a, b) = (self.value(lhs), self.value(rhs));
                    if self.state.is_none() {
                        return Value::Other;
                    }
                    match self.operation(*op, a, b, expr) {
                        Some(value) => value,
                        None => self.unknown_code(expr),
                    }
                }
            },
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                let cond = self.condition(cond);
                let other = self.split(cond);
                let mut exits = Vec::new();
                let value = self.block(then_block);
                exits.extend(self.exit(value));
                self.state = other;
                let value = self.block(else_block);
                exits.extend(self.exit(value));
                self.meet(exits)
            }
            ir::ExprKind::Match { expr, arms } => self.match_arms(expr, arms),
            ir::ExprKind::While { cond, body, label } => {
                self.repeat(expr, Some(cond), body, label.as_ref())
            }
            ir::ExprKind::Loop { body, label } => self.repeat(expr, None, body, label.as_ref()),
            ir::ExprKind::Break { expr, label } => {
                let value = expr.as_ref().map_or(Value::Unit, |it| self.value(it));
                let exit = self.exit(value);
                let is_target =
                    |frame: &&mut LoopExits| label.is_none() || frame.label == label.as_ref();
                let frame = self.loops.iter_mut().rev().find(is_target);
                if let (Some(frame), Some(mut exit)) = (frame, exit) {
                    exit.state.locals.truncate(frame.scope);
                    frame.exits.push(exit);
                }
                Value::Other
            }
            ir::ExprKind::Continue { .. } => {
                self.state = None;
                Value::Other
            }
            ir::ExprKind::Return { expr } => {
                self.return_expr(expr.as_deref());
                Value::Other
            }
            ir::ExprKind::Block { block } | ir::ExprKind::UnsafeBlock { block } => {
                self.block(block)
            }
            ir::ExprKind::Call {
                callee,
                args,
                symbol,
                ..
            } => self.call(expr, callee, args, *symbol),
            ir::ExprKind::Closure { params, body, .. } => {
                self.closure(params, body);
                Value::Other
            }
            ir::ExprKind::Borrow { mutable, expr } => {
                self.value(expr);
                if *mutable {
                    self.share(root_name(expr));
                }
                Value::Other
            }
            ir::ExprKind::Await { expr: operand } => {
                self.awaited = Some(operand.node);
                match self.value(operand) {
                    Value::Other => self.unknown_code(expr),
                    result => result,
                }
            }
            ir::ExprKind::Try { expr: operand } => {
                self.value(operand);
                let what = format!("the value of `{}`", short_text(operand));
                let goes_on = self.terms.unknown(None, Unknown { what });
                let other = self.split(goes_on);
                let start = std::mem::replace(&mut self.state, other);
                self.return_value(Value::Other, Some(expr));
                self.state = start;
                self.unknown(expr)
            }
            ir::ExprKind::TemplateLiteral { args, .. } => {
                for arg in args {
                    self.value(arg);
                }
                self.unknown_code(expr)
            }
            ir::ExprKind::StructInit { fields, .. } => {
                for (_, value, _) in fields {
                    self.value(value);
                }
                Value::Other
            }
            ir::ExprKind::FieldAccess { base, .. } => {
                self.value(base);
                self.unknown(expr)
            }
        }
    }

    /// Ends the present way with `value`.
    fn exit(&mut self, value: Value) -> Option<Exit> {
        let state = self.state.take()?;
        Some(Exit { state, value })
    }

    /// Goes on where the `exits` meet.
    fn meet(&mut self, exits: Vec<Exit>) -> Value {
        let (state, value) = self.join(exits);
        self.state = state;
        value
    }

    fn name(&mut self, name: &str, expr: &ir::Expr) -> Value {
        if let Some(local) = self.local(name) {
            let (value, is_shared) = (local.value, local.is_shared);
            return match is_shared {
                true => self.any(type_of(value), name),
                false => value,
            };
        }
        let Some(Constant { value, ty }) = self.program.constant(name) else {
            return self.unknown(expr);
        };
        // The compiler works out the value of a constant, so it cannot panic.
        let state = self.state.clone();
        if let Some(state) = &mut self.state {
            state.locals.clear();
        }
        let known = self.value(value);
        let known = self.converted(known, self.program.type_with_id(ty), expr);
        self.state = state;
        known
    }

    fn logic(&mut self, op: BinOp, lhs: &'p ir::Expr, rhs: &'p ir::Expr) -> Value {
        let left = self.condition(lhs);
        // The right side runs only when the left one does not decide.
        let needs_right = match op {
            BinOp::And => left,
            _ => self.terms.not(left),
        };
        let other = self.split(needs_right);
        let right = self.condition(rhs);
        let value = Value::Bool(Term::Bool(op == BinOp::Or));
        let mut exits = Vec::new();
        exits.extend(self.exit(Value::Bool(right)));
        exits.extend(other.map(|state| Exit { state, value }));
        self.meet(exits);
        Value::Bool(match op {
            BinOp::And => self.terms.and(left, right),
            _ => self.terms.or(left, right),
        })
    }

    fn unary(&mut self, op: UnaryOp, operand: &'p ir::Expr, expr: &ir::Expr) -> Value {
        match (op, self.value(operand)) {
            (UnaryOp::Not, Value::Bool(term)) => Value::Bool(self.terms.not(term)),
            (UnaryOp::Neg, Value::Int { term, kind }) => {
                let zero = Term::Int(ExactInt::from(0u128));
                let term = self.terms.arithmetic(BinOp::Sub, zero, term);
                self.fitting(term, kind)
            }
            _ => self.unknown_code(expr),
        }
    }

    /// `a op b`, or `None` when the solver does not know the operation. `&&` and
    /// `||` are not among them.
    fn operation(&mut self, op: BinOp, a: Value, b: Value, expr: &ir::Expr) -> Option<Value> {
        match (a, b) {
            (Value::Bool(a), Value::Bool(b)) => match op {
                BinOp::Eq | BinOp::Ne => Some(Value::Bool(self.terms.compare(op, a, b))),
                _ => None,
            },
            (Value::Int { term: a, .. }, Value::Int { term: b, .. }) if op.is_comparison() => {
                Some(Value::Bool(self.terms.compare(op, a, b)))
            }
            (
                Value::Int { term: a, kind },
                Value::Int {
                    term: b,
                    kind: other,
                },
            ) if kind == other => {
                match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mul => {}
                    BinOp::Div | BinOp::Mod => {
                        let zero = Term::Int(ExactInt::from(0u128));
                        let can_divide = self.terms.compare(BinOp::Ne, b, zero);
                        self.assume(can_divide);
                        if self.state.is_none() {
                            return Some(self.unknown(expr));
                        }
                    }
                    _ => return None,
                }
                let term = self.terms.arithmetic(op, a, b);
                Some(self.fitting(term, kind))
            }
            _ => None,
        }
    }

    /// The result `term` of an operation, which panics when it does not fit.
    fn fitting(&mut self, term: Term, kind: IntKind) -> Value {
        let fits = self.terms.fits(term, kind);
        self.assume(fits);
        Value::Int { term, kind }
    }

    fn match_arms(&mut self, matched: &'p ir::Expr, arms: &'p [ir::MatchArm]) -> Value {
        let value = self.value(matched);
        let scope = self.scope();
        let mut exits = Vec::new();
        for (index, arm) in arms.iter().enumerate() {
            if self.state.is_none() {
                break;
            }
            let matches = self.pattern(&arm.pattern, value);
            // The type checker made sure that the arms match each value.
            let is_last = index + 1 == arms.len();
            let mut rest = self.split(match is_last {
                true => Term::Bool(true),
                false => matches,
            });
            if let Some(rest) = &mut rest {
                rest.locals.truncate(scope);
            }
            if let Some(guard) = &arm.guard {
                let cond = self.condition(guard);
                let mut failed = self.split(cond);
                if let Some(failed) = &mut failed {
                    failed.locals.truncate(scope);
                }
                let ways = [failed, rest].into_iter().flatten();
                let ways = ways.map(|state| Exit {
                    state,
                    value: Value::Unit,
                });
                rest = self.join(ways.collect()).0;
            }
            let result = self.value(&arm.body);
            self.leave_scope(scope);
            exits.extend(self.exit(result));
            self.state = rest;
        }
        self.meet(exits)
    }

    /// Whether `pattern` matches `value`. Its names are bound after this.
    fn pattern(&mut self, pattern: &'p ir::Pattern, value: Value) -> Term {
        match (&pattern.kind, value) {
            (ir::PatternKind::Wildcard, _) => Term::Bool(true),
            (ir::PatternKind::Var(name), _) => {
                self.bind(name, value, false);
                Term::Bool(true)
            }
            (ir::PatternKind::Binding { name, pattern }, _) => {
                self.bind(name, value, false);
                self.pattern(pattern, value)
            }
            (ir::PatternKind::Unit, _) => Term::Bool(true),
            (ir::PatternKind::Bool(expected), Value::Bool(term)) => match expected {
                true => term,
                false => self.terms.not(term),
            },
            (ir::PatternKind::Int(expected, _), Value::Int { term, .. }) => {
                self.terms.equal(term, Term::Int(*expected))
            }
            (
                ir::PatternKind::Range {
                    start,
                    end,
                    inclusive,
                },
                Value::Int { term, .. },
            ) => {
                let bound = |bound: &Option<RangeBound>| match bound {
                    Some(RangeBound::Int(value)) => Some(Term::Int(*value)),
                    _ => None,
                };
                let below = match inclusive {
                    true => BinOp::Le,
                    false => BinOp::Lt,
                };
                let mut matches = Term::Bool(true);
                if let Some(start) = bound(start) {
                    matches = self.terms.compare(BinOp::Le, start, term);
                }
                if let Some(end) = bound(end) {
                    let is_below = self.terms.compare(below, term, end);
                    matches = self.terms.and(matches, is_below);
                }
                matches
            }
            (ir::PatternKind::Or { patterns }, _) => {
                let mut matches = Term::Bool(false);
                let scope = self.scope();
                for (index, pattern) in patterns.iter().enumerate() {
                    let part = self.pattern(pattern, value);
                    matches = self.terms.or(matches, part);
                    if index + 1 < patterns.len() {
                        self.leave_scope(scope);
                    }
                }
                // Each part binds the same names, to different parts of the value.
                if let Some(state) = &mut self.state {
                    let names = state.locals.drain(scope..);
                    let names = names.map(|local| local.name).collect::<Vec<_>>();
                    for name in names {
                        self.bind(&name, Value::Other, false);
                    }
                }
                matches
            }
            (ir::PatternKind::Variant { args, .. }, _) => {
                for arg in args {
                    self.pattern(arg, Value::Other);
                }
                self.unknown_match()
            }
            (ir::PatternKind::Struct { fields, .. }, _) => {
                for field in fields {
                    self.pattern(&field.pattern, Value::Other);
                }
                self.unknown_match()
            }
            _ => self.unknown_match(),
        }
    }

    fn unknown_match(&mut self) -> Term {
        let what = "which pattern of a `match` fits".to_string();
        self.terms.unknown(None, Unknown { what })
    }

    /// Walks a loop. Its state stands for the start of any round: the names that
    /// the loop writes to can have each value then.
    fn repeat(
        &mut self,
        expr: &'p ir::Expr,
        cond: Option<&'p ir::Expr>,
        body: &'p ir::Block,
        label: Option<&'p String>,
    ) -> Value {
        let counter = range_for_loop(body).filter(|_| cond.is_none());
        let counter = counter.filter(|it| it.terminates).map(|it| it.counter);
        let first = counter.and_then(|name| {
            let first = self.local(&name)?.value;
            Some((name, first))
        });
        let written = names_written(self.program, expr);
        let Some(state) = &self.state else {
            return Value::Other;
        };
        for index in 0..state.locals.len() {
            let Some(state) = &self.state else {
                break;
            };
            let Local { name, value, .. } = state.locals[index].clone();
            if written.contains(name.as_str()) {
                let value = self.any(type_of(value), &name);
                if let Some(state) = &mut self.state {
                    state.locals[index].value = value;
                }
            }
        }
        // The counter of `for i in a..b` only grows.
        if let Some((name, Value::Int { term: first, .. })) = first {
            if let Some(Value::Int { term, .. }) = self.local(&name).map(|it| it.value) {
                let has_grown = self.terms.compare(BinOp::Le, first, term);
                self.assume(has_grown);
            }
        }
        self.loops.push(LoopExits {
            label,
            scope: self.scope(),
            exits: Vec::new(),
        });
        if let Some(cond) = cond {
            let cond = self.condition(cond);
            let end = self.split(cond);
            if let Some(frame) = self.loops.last_mut() {
                let value = Value::Unit;
                frame.exits.extend(end.map(|state| Exit { state, value }));
            }
        }
        self.block(body);
        let exits = self.loops.pop().map_or(Vec::new(), |frame| frame.exits);
        self.meet(exits)
    }

    /// Something else can write to `name` from here on.
    fn share(&mut self, name: Option<&str>) {
        if let Some(local) = name.and_then(|name| self.local(name)) {
            local.is_shared = true;
        }
    }

    /// Walks a closure, which can run at any later place.
    fn closure(&mut self, params: &'p [ir::ClosureParam], body: &'p ir::Block) {
        for name in names_in_block(body) {
            if self.local(name).is_some_and(|local| local.is_mutable) {
                self.share(Some(name));
            }
        }
        let start = self.state.clone();
        for param in params {
            let ty = param
                .ty
                .map_or(Type::Other, |ty| self.program.type_with_id(ty));
            let value = self.any(ty, &param.name);
            self.bind(&param.name, value, false);
        }
        let returns = std::mem::take(&mut self.returns);
        let loops = std::mem::take(&mut self.loops);
        self.block(body);
        (self.returns, self.loops) = (returns, loops);
        self.state = start;
    }

    fn call(
        &mut self,
        expr: &'p ir::Expr,
        name: &'p ir::Expr,
        args: &'p [ir::Expr],
        symbol: Option<ir::SymbolId>,
    ) -> Value {
        let is_awaited = self.awaited == Some(expr.node);
        let mut values = Vec::new();
        match &name.kind {
            ir::ExprKind::FieldAccess { base, .. } if symbol.is_some() => {
                values.push(self.value(base));
                if self.program.changes_receiver(expr.node) {
                    self.share(root_name(base));
                }
            }
            ir::ExprKind::Var(_) => {}
            _ => {
                self.value(name);
            }
        }
        for arg in args {
            values.push(self.value(arg));
        }
        if self.state.is_none() {
            return Value::Other;
        }
        if let (ir::ExprKind::Var(name), None, [value]) = (&name.kind, symbol, values.as_slice()) {
            if let Some(value) = self.builtin(name, *value) {
                return value;
            }
        }
        let func = symbol.and_then(|symbol| self.program.function(symbol));
        // Nothing checks a contract of code that is not AICore.
        let is_code = |func: &&ir::Function| !func.is_extern && !func.is_intrinsic;
        let func = func.filter(|func| values.len() == func.params.len());
        let func = func.filter(is_code);
        let args = func.and_then(|func| all_args(func, name, args));
        let (Some(func), Some(args)) = (func, args) else {
            return self.unknown_code(expr);
        };
        if func.is_async && !is_awaited {
            // The function does not run yet.
            return Value::Other;
        }
        let mut entry = Vec::new();
        for ((param, arg), value) in func.params.iter().zip(args).zip(values) {
            let ty = self.program.type_with_id(param.ty);
            entry.push((param, self.converted(value, ty, arg)));
        }
        let place = (!self.is_inside_call).then_some(Place::Call {
            node: expr.node,
            span: expr.span,
            callee: func,
        });
        self.run_contract(func, &entry, None, place);
        if self.state.is_none() {
            return Value::Other;
        }
        if !func.is_total {
            self.may_return(expr);
        }
        let ty = match self.program.type_with_id(func.ret_type) {
            Type::Never => {
                self.state = None;
                return Value::Other;
            }
            // A type parameter.
            Type::Other if !func.is_async => self.program.type_of(expr),
            ty => ty,
        };
        let result = self.any(ty, &short_text(expr));
        self.run_contract(func, &entry, Some(result), None);
        result
    }

    /// Runs the `requires` clauses of `func` with the arguments `entry`, or its
    /// `ensures` clauses when there is a `result`.
    fn run_contract(
        &mut self,
        func: &'p ir::Function,
        entry: &[(&'p ir::Param, Value)],
        result: Option<Value>,
        place: Option<Place<'p>>,
    ) {
        let clauses = match result {
            None => func.requires_clauses(),
            Some(_) => func.ensures_clauses(),
        };
        let Some(state) = self.state.as_mut().filter(|_| !clauses.is_empty()) else {
            return;
        };
        let locals = std::mem::take(&mut state.locals);
        for (param, value) in entry {
            self.bind_param(param, *value);
        }
        if let Some(result) = result {
            self.bind("result", result, false);
        }
        let was_inside = std::mem::replace(&mut self.is_inside_call, true);
        for clause in clauses {
            self.require(clause, place.filter(|_| !(self.is_proved)(func, clause)));
        }
        self.is_inside_call = was_inside;
        if let Some(state) = &mut self.state {
            state.locals = locals;
        }
    }

    /// The value of the builtin `name` for `value`.
    fn builtin(&mut self, name: &str, value: Value) -> Option<Value> {
        let Value::Int { term, kind } = value else {
            return None;
        };
        if let Some(target) = name.strip_prefix(CAST_BUILTIN_PREFIX) {
            let kind = IntKind::from_type_name(target)?;
            // `as` never loses a part of a number.
            return Some(Value::Int { term, kind });
        }
        if name == FOR_RANGE_STEP_BUILTIN {
            let one = Term::Int(ExactInt::from(1u128));
            let term = self.terms.arithmetic(BinOp::Add, term, one);
            return Some(self.fitting(term, kind));
        }
        None
    }
}

fn type_of(value: Value) -> Type {
    match value {
        Value::Int { kind, .. } => Type::Int(kind),
        Value::Bool(_) => Type::Bool,
        Value::Unit => Type::Unit,
        Value::Other => Type::Other,
    }
}

/// `expr` as the program writes it, cut when it is long.
fn short_text(expr: &ir::Expr) -> String {
    let text = text::expr(expr);
    let line = text.lines().next().unwrap_or_default();
    match line.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None if line.len() < text.len() => format!("{line}..."),
        None => text,
    }
}

/// The variable that a place is a part of. A reference stands for another place.
fn root_name(place: &ir::Expr) -> Option<&str> {
    match &ir::place_steps(place).last()?.kind {
        ir::ExprKind::Var(name) => Some(name),
        _ => None,
    }
}

/// The names that `expr` can write to.
fn names_written<'e>(program: &TypedProgram, expr: &'e ir::Expr) -> BTreeSet<&'e str> {
    let mut names = BTreeSet::new();
    each_part(Child::Expr(expr), &mut |part| match part {
        Part::Target(name) => names.extend([name]),
        Part::Expr(expr) => match &expr.kind {
            ir::ExprKind::Borrow {
                mutable: true,
                expr,
            } => names.extend(root_name(expr)),
            ir::ExprKind::Closure { body, .. } => names.extend(names_in_block(body)),
            ir::ExprKind::Call { callee, .. } if program.changes_receiver(expr.node) => {
                if let ir::ExprKind::FieldAccess { base, .. } = &callee.kind {
                    names.extend(root_name(base));
                }
            }
            _ => {}
        },
    });
    names
}

/// All names in `block`.
fn names_in_block(block: &ir::Block) -> BTreeSet<&str> {
    let mut names = BTreeSet::new();
    each_part(Child::Block(block), &mut |part| match part {
        Part::Target(name) => names.extend([name]),
        Part::Expr(expr) => {
            if let ir::ExprKind::Var(name) = &expr.kind {
                names.extend([name.as_str()]);
            }
        }
    });
    names
}

enum Part<'e> {
    Expr(&'e ir::Expr),
    /// The variable that an assignment writes to.
    Target(&'e str),
}

/// Calls `f` for each expression and each assignment in `code`.
fn each_part<'e>(code: Child<'e>, f: &mut dyn FnMut(Part<'e>)) {
    let block = match code {
        Child::Expr(expr) => {
            f(Part::Expr(expr));
            return for_each_child(expr, &mut |child| each_part(child, f));
        }
        Child::Block(block) => block,
    };
    for stmt in &block.stmts {
        match stmt {
            ir::Stmt::Assign { target, expr, .. } => {
                f(Part::Target(target));
                each_part(Child::Expr(expr), f);
            }
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => each_part(Child::Expr(expr), f),
            ir::Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    each_part(Child::Expr(expr), f);
                }
            }
        }
    }
    if let Some(tail) = &block.tail {
        each_part(Child::Expr(tail), f);
    }
}
