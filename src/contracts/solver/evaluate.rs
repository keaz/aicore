//! Runs a function with given arguments, to confirm an example of the solver.
//!
//! The solver answers a question that the walk wrote. A mistake on the way would
//! make a correct program an error, so an example counts only when a run of the
//! function with these arguments gets to the clause and the clause is false there.
//! The run stops at everything that it does not know.

use super::program::{Type, TypedProgram};
use crate::ast::{
    BinOp, IntPatternValue as ExactInt, RangeBound, UnaryOp, CAST_BUILTIN_PREFIX,
    FOR_RANGE_STEP_BUILTIN,
};
use crate::const_eval::IntKind;
use crate::contracts::calls::all_args;
use crate::ir;
use crate::span::Span;

/// The most expressions that a run evaluates.
const MAX_STEPS: u32 = 200_000;
const MAX_CALL_DEPTH: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Value {
    Int {
        value: ExactInt,
        kind: IntKind,
    },
    Bool(bool),
    Unit,
    /// A value that the run does not know. It can only go from place to place.
    Any,
}

impl Value {
    /// The value as the program writes it.
    pub(super) fn text(&self) -> Option<String> {
        match self {
            Value::Int { value, .. } => Some(value.to_string()),
            Value::Bool(value) => Some(value.to_string()),
            Value::Unit => Some("()".to_string()),
            Value::Any => None,
        }
    }
}

/// A clause that is false in a run.
#[derive(Debug)]
pub(super) struct Broken<'p> {
    pub(super) clause: &'p ir::Expr,
    /// The call whose `requires` clause this is. `None` for an `ensures` clause.
    pub(super) call: Option<ir::NodeId>,
    /// The names that the clause can use, with their values.
    pub(super) names: Vec<(String, Value)>,
    /// The place of the result.
    pub(super) result: Option<Span>,
}

/// Why a run does not go on to the next expression.
enum Stop<'p> {
    Broken(Broken<'p>),
    Panic,
    /// The run does not know what the program does here.
    Unknown,
    Return(Value, Span),
    Break(Option<&'p String>, Value),
    Continue(Option<&'p String>),
}

/// Runs `func`. The result is the first broken contract, when it is an `ensures`
/// clause of `func` or a `requires` clause of a function that `func` itself calls.
pub(super) fn first_broken<'p>(
    program: &TypedProgram<'p>,
    func: &'p ir::Function,
    args: Vec<Value>,
) -> Option<Broken<'p>> {
    let mut run = Run {
        program,
        locals: Vec::new(),
        steps: 0,
        depth: 0,
        depth_of_broken: 0,
    };
    let names = func.params.iter().map(|param| param.name.clone());
    run.locals = names.zip(args).collect();
    for clause in func.requires_clauses() {
        if !matches!(run.value(clause), Ok(Value::Bool(true))) {
            return None;
        }
    }
    match run.body(func) {
        Err(Stop::Broken(broken)) if run.depth_of_broken == 0 => Some(broken),
        _ => None,
    }
}

struct Run<'p, 'c> {
    program: &'c TypedProgram<'p>,
    /// The names of the present function.
    locals: Vec<(String, Value)>,
    steps: u32,
    /// How many calls are open.
    depth: usize,
    /// The value of `depth` in the function that broke a contract.
    depth_of_broken: usize,
}

impl<'p> Run<'p, '_> {
    /// Runs the body and the `ensures` clauses of `func`, with its arguments in
    /// `locals`.
    fn body(&mut self, func: &'p ir::Function) -> Result<Value, Stop<'p>> {
        let entry = self.locals.clone();
        let (value, span) = match self.block(&func.body) {
            Ok(value) => {
                let tail = func.body.tail.as_ref();
                (value, tail.map_or(func.body.span, |tail| tail.span))
            }
            Err(Stop::Return(value, span)) => (value, span),
            Err(stop) => return Err(stop),
        };
        let value = self.converted(value, func.ret_type);
        self.locals = entry;
        self.locals.push(("result".to_string(), value.clone()));
        for clause in func.ensures_clauses() {
            if !self.condition(clause)? {
                self.depth_of_broken = self.depth;
                return Err(Stop::Broken(Broken {
                    clause,
                    call: None,
                    names: std::mem::take(&mut self.locals),
                    result: Some(span),
                }));
            }
        }
        Ok(value)
    }

    /// `value` in a place of the type `ty`.
    fn converted(&self, value: Value, ty: ir::TypeId) -> Value {
        of_type(value, self.program.type_with_id(ty))
    }

    fn block(&mut self, block: &'p ir::Block) -> Result<Value, Stop<'p>> {
        let scope = self.locals.len();
        for stmt in &block.stmts {
            self.stmt(stmt)?;
        }
        let value = match &block.tail {
            Some(tail) => self.value(tail)?,
            None => Value::Unit,
        };
        self.locals.truncate(scope);
        Ok(value)
    }

    fn stmt(&mut self, stmt: &'p ir::Stmt) -> Result<(), Stop<'p>> {
        match stmt {
            ir::Stmt::Let {
                symbol,
                name,
                ty,
                pattern,
                expr,
                ..
            } => {
                let value = self.value(expr)?;
                let value = match (ty, self.program.type_of_binding(*symbol)) {
                    (Some(ty), _) => self.converted(value, *ty),
                    (None, Type::Other) => value,
                    (None, ty) => of_type(value, ty),
                };
                if let Some(pattern) = pattern {
                    if !self.matches(pattern, &value)? {
                        return Err(Stop::Unknown);
                    }
                }
                self.locals.push((name.clone(), value));
            }
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                ..
            } => {
                let new = self.value(expr)?;
                let local = self.locals.iter().rposition(|(name, _)| name == target);
                let index = local.filter(|_| path.is_empty()).ok_or(Stop::Unknown)?;
                let old = self.locals[index].1.clone();
                self.locals[index].1 = match (op, &old) {
                    (Some(op), _) => operation(*op, old, new)?,
                    (None, Value::Int { kind, .. }) => of_type(new, Type::Int(*kind)),
                    (None, _) => new,
                };
            }
            ir::Stmt::Expr { expr, .. } => {
                self.value(expr)?;
            }
            ir::Stmt::Return { expr, span } => return Err(self.returned(expr.as_ref(), *span)?),
            ir::Stmt::Assert { expr, .. } => {
                if !self.condition(expr)? {
                    return Err(Stop::Panic);
                }
            }
        }
        Ok(())
    }

    fn returned(&mut self, expr: Option<&'p ir::Expr>, span: Span) -> Result<Stop<'p>, Stop<'p>> {
        Ok(match expr {
            Some(expr) => Stop::Return(self.value(expr)?, expr.span),
            None => Stop::Return(Value::Unit, span),
        })
    }

    fn condition(&mut self, expr: &'p ir::Expr) -> Result<bool, Stop<'p>> {
        match self.value(expr)? {
            Value::Bool(value) => Ok(value),
            _ => Err(Stop::Unknown),
        }
    }

    fn value(&mut self, expr: &'p ir::Expr) -> Result<Value, Stop<'p>> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err(Stop::Unknown);
        }
        match &expr.kind {
            ir::ExprKind::Int(value, _) => match self.program.type_of(expr) {
                Type::Int(kind) => Ok(Value::Int {
                    value: ExactInt::from(*value),
                    kind,
                }),
                _ => Ok(Value::Any),
            },
            ir::ExprKind::Bool(value) => Ok(Value::Bool(*value)),
            ir::ExprKind::Unit => Ok(Value::Unit),
            ir::ExprKind::Float(..) | ir::ExprKind::Char(_) | ir::ExprKind::String(_) => {
                Ok(Value::Any)
            }
            ir::ExprKind::Var(name) => self.name(name),
            ir::ExprKind::Unary { op, expr } => match (op, self.value(expr)?) {
                (UnaryOp::Not, Value::Bool(value)) => Ok(Value::Bool(!value)),
                (UnaryOp::Neg, Value::Int { value, kind }) => fitting(Some(-value), kind),
                _ => Err(Stop::Unknown),
            },
            ir::ExprKind::Binary { op, lhs, rhs } => match op {
                BinOp::And => Ok(Value::Bool(self.condition(lhs)? && self.condition(rhs)?)),
                BinOp::Or => Ok(Value::Bool(self.condition(lhs)? || self.condition(rhs)?)),
                _ => {
                    let left = self.value(lhs)?;
                    operation(*op, left, self.value(rhs)?)
                }
            },
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => match self.condition(cond)? {
                true => self.block(then_block),
                false => self.block(else_block),
            },
            ir::ExprKind::Match { expr, arms } => {
                let value = self.value(expr)?;
                let scope = self.locals.len();
                for arm in arms {
                    if self.matches(&arm.pattern, &value)?
                        && match &arm.guard {
                            Some(guard) => self.condition(guard)?,
                            None => true,
                        }
                    {
                        let result = self.value(&arm.body)?;
                        self.locals.truncate(scope);
                        return Ok(result);
                    }
                    self.locals.truncate(scope);
                }
                Err(Stop::Unknown)
            }
            ir::ExprKind::While { cond, body, label } => {
                self.repeat(Some(cond), body, label.as_ref())
            }
            ir::ExprKind::Loop { body, label } => self.repeat(None, body, label.as_ref()),
            ir::ExprKind::Break { expr, label } => {
                let value = match expr {
                    Some(expr) => self.value(expr)?,
                    None => Value::Unit,
                };
                Err(Stop::Break(label.as_ref(), value))
            }
            ir::ExprKind::Continue { label } => Err(Stop::Continue(label.as_ref())),
            ir::ExprKind::Return { expr: value } => {
                Err(self.returned(value.as_deref(), expr.span)?)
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
            // A call runs its `async fn` at once, because the run does not know
            // other uses of a future.
            ir::ExprKind::Await { expr } => match expr.kind {
                ir::ExprKind::Call { .. } => self.value(expr),
                _ => Err(Stop::Unknown),
            },
            _ => Err(Stop::Unknown),
        }
    }

    fn name(&mut self, name: &str) -> Result<Value, Stop<'p>> {
        if let Some((_, value)) = self.locals.iter().rfind(|(local, _)| local == name) {
            return Ok(value.clone());
        }
        let constant = self.program.constant(name).ok_or(Stop::Unknown)?;
        let locals = std::mem::take(&mut self.locals);
        let value = self.value(constant.value)?;
        self.locals = locals;
        Ok(self.converted(value, constant.ty))
    }

    /// Whether `pattern` matches `value`. The names of the pattern are bound then.
    fn matches(&mut self, pattern: &ir::Pattern, value: &Value) -> Result<bool, Stop<'p>> {
        match (&pattern.kind, value) {
            (ir::PatternKind::Wildcard, _) => Ok(true),
            (ir::PatternKind::Var(name), _) => {
                self.locals.push((name.clone(), value.clone()));
                Ok(true)
            }
            (ir::PatternKind::Binding { name, pattern }, _) => {
                self.locals.push((name.clone(), value.clone()));
                self.matches(pattern, value)
            }
            (ir::PatternKind::Unit, Value::Unit) => Ok(true),
            (ir::PatternKind::Bool(expected), Value::Bool(value)) => Ok(expected == value),
            (ir::PatternKind::Int(expected, _), Value::Int { value, .. }) => Ok(expected == value),
            (
                ir::PatternKind::Range {
                    start,
                    end,
                    inclusive,
                },
                Value::Int { value, .. },
            ) => {
                let is_after = match start {
                    None => true,
                    Some(RangeBound::Int(start)) => start <= value,
                    Some(RangeBound::Char(_)) => return Err(Stop::Unknown),
                };
                let is_before = match end {
                    None => true,
                    Some(RangeBound::Int(end)) => value < end || (*inclusive && value == end),
                    Some(RangeBound::Char(_)) => return Err(Stop::Unknown),
                };
                Ok(is_after && is_before)
            }
            (ir::PatternKind::Or { patterns }, _) => {
                let scope = self.locals.len();
                for pattern in patterns {
                    if self.matches(pattern, value)? {
                        return Ok(true);
                    }
                    self.locals.truncate(scope);
                }
                Ok(false)
            }
            _ => Err(Stop::Unknown),
        }
    }

    fn repeat(
        &mut self,
        cond: Option<&'p ir::Expr>,
        body: &'p ir::Block,
        label: Option<&'p String>,
    ) -> Result<Value, Stop<'p>> {
        let scope = self.locals.len();
        let is_here = |target: Option<&String>| target.is_none() || target == label;
        loop {
            // An empty loop has no other expression to count.
            self.steps += 1;
            if self.steps > MAX_STEPS {
                return Err(Stop::Unknown);
            }
            if let Some(cond) = cond {
                if !self.condition(cond)? {
                    return Ok(Value::Unit);
                }
            }
            match self.block(body) {
                Ok(_) => {}
                Err(Stop::Break(target, value)) if is_here(target) => {
                    self.locals.truncate(scope);
                    return Ok(value);
                }
                Err(Stop::Continue(target)) if is_here(target) => {}
                Err(stop) => return Err(stop),
            }
            self.locals.truncate(scope);
        }
    }

    fn call(
        &mut self,
        expr: &'p ir::Expr,
        name: &'p ir::Expr,
        args: &'p [ir::Expr],
        symbol: Option<ir::SymbolId>,
    ) -> Result<Value, Stop<'p>> {
        let Some(func) = symbol.and_then(|symbol| self.program.function(symbol)) else {
            return match (&name.kind, args) {
                (ir::ExprKind::Var(name), [arg]) => {
                    let value = self.value(arg)?;
                    builtin(name, value)
                }
                _ => Err(Stop::Unknown),
            };
        };
        let is_known = !func.is_extern
            && !func.is_intrinsic
            && !func.params.iter().any(|param| param.mutable_receiver);
        let args = all_args(func, name, args).filter(|_| is_known);
        let mut entry = Vec::new();
        for (param, arg) in func.params.iter().zip(args.ok_or(Stop::Unknown)?) {
            let value = self.value(arg)?;
            entry.push((param.name.clone(), self.converted(value, param.ty)));
        }
        if self.depth == MAX_CALL_DEPTH {
            return Err(Stop::Unknown);
        }
        let locals = std::mem::replace(&mut self.locals, entry);
        self.depth += 1;
        for clause in func.requires_clauses() {
            if !self.condition(clause)? {
                self.depth_of_broken = self.depth - 1;
                return Err(Stop::Broken(Broken {
                    clause,
                    call: Some(expr.node),
                    names: std::mem::take(&mut self.locals),
                    result: None,
                }));
            }
        }
        let value = self.body(func)?;
        self.depth -= 1;
        self.locals = locals;
        Ok(value)
    }
}

/// `value` in a place of the type `ty`. The type checker allows only a type that
/// has each value of the other one.
fn of_type(value: Value, ty: Type) -> Value {
    match (value, ty) {
        (Value::Int { value, .. }, Type::Int(kind)) => Value::Int { value, kind },
        (value, _) => value,
    }
}

/// `a op b` for an operator other than `&&` and `||`.
fn operation<'p>(op: BinOp, a: Value, b: Value) -> Result<Value, Stop<'p>> {
    match (a, b) {
        (Value::Bool(a), Value::Bool(b)) => match op {
            BinOp::Eq => Ok(Value::Bool(a == b)),
            BinOp::Ne => Ok(Value::Bool(a != b)),
            _ => Err(Stop::Unknown),
        },
        (Value::Int { value: a, .. }, Value::Int { value: b, .. }) if op.is_comparison() => {
            Ok(Value::Bool(match op {
                BinOp::Eq => a == b,
                BinOp::Ne => a != b,
                BinOp::Lt => a < b,
                BinOp::Le => a <= b,
                BinOp::Gt => a > b,
                _ => a >= b,
            }))
        }
        (
            Value::Int { value: a, kind },
            Value::Int {
                value: b,
                kind: other,
            },
        ) if kind == other => match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                fitting(a.checked_op(op, b), kind)
            }
            _ => Err(Stop::Unknown),
        },
        _ => Err(Stop::Unknown),
    }
}

/// The result of an operation, which panics when `kind` does not have it.
fn fitting<'p>(value: Option<ExactInt>, kind: IntKind) -> Result<Value, Stop<'p>> {
    match value.filter(|value| kind.contains(*value)) {
        Some(value) => Ok(Value::Int { value, kind }),
        None => Err(Stop::Panic),
    }
}

fn builtin<'p>(name: &str, value: Value) -> Result<Value, Stop<'p>> {
    let Value::Int { value, kind } = value else {
        return Err(Stop::Unknown);
    };
    if let Some(target) = name.strip_prefix(CAST_BUILTIN_PREFIX) {
        let kind = IntKind::from_type_name(target).ok_or(Stop::Unknown)?;
        return Ok(Value::Int { value, kind });
    }
    if name == FOR_RANGE_STEP_BUILTIN {
        return fitting(value.checked_op(BinOp::Add, ExactInt::from(1u128)), kind);
    }
    Err(Stop::Unknown)
}
