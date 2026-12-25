//! Runs a function with given arguments, to confirm an example of the solver and to
//! find arguments for tests (`aic testgen`).
//!
//! The solver answers a question that the walk wrote. A mistake on the way would
//! make a correct program an error, so an example counts only when a run of the
//! function with these arguments gets to the clause and the clause is false there.
//! The run stops at everything that it does not know.

use std::fmt;
use std::ops::Range;

use super::floats::Float;
use super::program::{Data, DataName, Type, TypeArgs, TypedProgram};
use super::walk::{is_written_by, path_of, root_name, written_receiver};
use super::Site;
use crate::ast::{
    BinOp, IntPatternValue as ExactInt, RangeBound, UnaryOp, CAST_BUILTIN_PREFIX,
    CONVERT_BUILTIN_PREFIX, FOR_RANGE_STEP_BUILTIN, REFERENCE_FIELD,
};
use crate::const_eval::{ConstValue, IntKind};
use crate::contracts::calls::{all_args, conjuncts};
use crate::contracts::old::{old_value, old_values};
use crate::contracts::rounds::Question;
use crate::formatter::escape_aic_string_literal;
use crate::ir;
use crate::loop_clauses::{condition, is_measure, measure};
use crate::ownership::base_of;
use crate::span::Span;

/// The most expressions that a run evaluates.
const MAX_STEPS: u32 = 200_000;
const MAX_CALL_DEPTH: usize = 100;
/// What `panic` in `std.io` calls.
const PANIC_INTRINSIC: &str = "aic_io_panic_intrinsic";
/// What `len`, `byte_count` and `is_empty` in `std.string` call.
const LENGTH_INTRINSIC: &str = "aic_string_len_intrinsic";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Value {
    Int {
        value: ExactInt,
        kind: IntKind,
    },
    Float(Float),
    Bool(bool),
    Text(String),
    Unit,
    /// A struct or a tuple.
    Struct {
        ty: DataName,
        fields: Vec<(String, Value)>,
    },
    Enum {
        ty: DataName,
        /// The name and the number of the variant.
        name: String,
        variant: usize,
        payload: Option<Box<Value>>,
    },
    /// A value that the run does not know, as the program writes it.
    Written(String),
    /// A value that the run does not know. It can only go from place to place.
    Any,
}

impl Value {
    /// The value as the program writes it, with `..` and `_` for the parts that are
    /// not known.
    pub(crate) fn text(&self) -> Option<String> {
        match self {
            Value::Int { value, .. } => Some(value.to_string()),
            Value::Float(value) => Some(value.to_string()),
            Value::Bool(value) => Some(value.to_string()),
            Value::Text(text) => Some(format!("\"{}\"", escape_aic_string_literal(text))),
            Value::Unit => Some("()".to_string()),
            Value::Struct { ty, fields } => {
                let is_known = |(_, field): &(String, Value)| field.text().is_some();
                let name = base_of(ty);
                (fields.is_empty() || fields.iter().any(is_known)).then(|| match name {
                    "Tuple" => fields_text("", fields),
                    _ if fields.is_empty() => format!("{name} {{}}"),
                    _ => fields_text(name, fields),
                })
            }
            Value::Enum {
                ty, name, payload, ..
            } => {
                let name = match base_of(ty) {
                    "Option" | "Result" => name.clone(),
                    ty => format!("{ty}::{name}"),
                };
                Some(match payload.as_deref() {
                    None => name,
                    Some(Value::Struct { ty: inside, fields }) if is_part_of(inside, ty) => {
                        fields_text(&name, fields)
                    }
                    Some(payload) => {
                        let payload = payload.text().unwrap_or("_".to_string());
                        format!("{name}({payload})")
                    }
                })
            }
            Value::Written(text) => Some(text.clone()),
            Value::Any => None,
        }
    }

    fn field(&self, name: &str) -> Option<&Value> {
        self.part(&[name.to_string()])
    }

    /// The part at the end of `path`.
    fn part(&self, path: &[String]) -> Option<&Value> {
        let Some((name, rest)) = path.split_first() else {
            return Some(self);
        };
        let Value::Struct { fields, .. } = self else {
            return None;
        };
        let (_, field) = fields.iter().find(|(field, _)| field == name)?;
        field.part(rest)
    }

    /// Writes `new` to the part at the end of `path`.
    fn set(&mut self, path: &[String], new: Value) {
        let Some((name, rest)) = path.split_first() else {
            *self = new;
            return;
        };
        if let Value::Struct { fields, .. } = self {
            if let Some((_, field)) = fields.iter_mut().find(|(field, _)| field == name) {
                field.set(rest, new);
            }
        }
    }
}

/// Whether the struct `inside` has the values of a variant of the enum `ty`:
/// `Pair(1, 2)` or `Move { x: 1 }`.
pub(crate) fn is_part_of(inside: &str, ty: &str) -> bool {
    let inside = base_of(inside);
    let rest = inside.strip_prefix(base_of(ty));
    inside == "Tuple" || rest.is_some_and(|rest| rest.starts_with("__"))
}

/// `name { a: 1, b: 2 }` or `name(1, 2)`.
fn fields_text(name: &str, fields: &[(String, Value)]) -> String {
    if fields.is_empty() {
        return name.to_string();
    }
    if fields[0].0 == "0" {
        let fields = fields.iter().map(|(_, value)| value.text());
        let fields = fields.map(|text| text.unwrap_or("_".to_string()));
        return format!("{name}({})", fields.collect::<Vec<_>>().join(", "));
    }
    let known = fields.iter();
    let known = known.filter_map(|(name, value)| Some(format!("{name}: {}", value.text()?)));
    let mut parts = known.collect::<Vec<_>>();
    if parts.len() < fields.len() {
        parts.push("..".to_string());
    }
    format!("{name} {{ {} }}", parts.join(", "))
}

/// A clause that is false in a run.
#[derive(Debug, Clone)]
pub(crate) struct Broken<'p> {
    pub(crate) clause: &'p ir::Expr,
    pub(super) site: Site,
    /// The names that the clause can use, with their values.
    names: Vec<(String, Value)>,
    /// The place of the result.
    pub(super) result: Option<Span>,
}

impl Broken<'_> {
    /// Whether the clause is a measure, which is negative or not smaller.
    pub(crate) fn is_measure(&self) -> bool {
        match self.site {
            Site::Clause(question) => !matches!(question, Question::Start(_) | Question::Again(_)),
            _ => false,
        }
    }

    /// The value of a name or a field in the clause.
    pub(super) fn value_of(&self, place: &ir::Expr) -> Option<&Value> {
        match &place.kind {
            ir::ExprKind::Var(name) => {
                let found = self.names.iter().rfind(|(it, _)| it == name);
                found.map(|(_, value)| value)
            }
            ir::ExprKind::FieldAccess { base, field } => match field.as_str() {
                REFERENCE_FIELD => self.value_of(base),
                _ => self.value_of(base)?.field(field),
            },
            _ => None,
        }
    }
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
/// clause of `func` or a clause that must be true in the code of `func` itself.
pub(super) fn first_broken<'p>(
    program: &TypedProgram<'p>,
    func: &'p ir::Function,
    args: Vec<Value>,
) -> Option<Broken<'p>> {
    // A `drop` method runs where nobody sees it, and it could stop the program.
    if func.params.iter().any(|param| program.can_drop(param.ty)) {
        return None;
    }
    let mut run = Run::new(program, MAX_STEPS);
    for arg in &args {
        // Only a panic can leave a struct whose invariant is false.
        if !matches!(run.has_true_invariants(arg), Ok(true)) {
            return None;
        }
    }
    let names = func.params.iter().map(|param| param.name.clone());
    run.locals = names.zip(args).collect();
    for clause in func.requires_clauses() {
        if !matches!(run.value(clause), Ok(Value::Bool(true))) {
            return None;
        }
    }
    match run.body(func, None) {
        Err(Stop::Broken(broken)) if run.depth_of_broken == 0 => Some(broken),
        _ => None,
    }
}

/// One side of a comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Number {
    Int(ExactInt),
    Float(Float),
}

impl Number {
    fn of(value: &Value) -> Option<Self> {
        match value {
            Value::Int { value, .. } => Some(Number::Int(*value)),
            Value::Float(value) => Some(Number::Float(*value)),
            _ => None,
        }
    }

    /// How much more this number is than `other`. Between two floats it counts the
    /// floats, so the difference to the next one is 1.
    pub(crate) fn difference(self, other: Self) -> Option<ExactInt> {
        match (self, other) {
            (Number::Int(a), Number::Int(b)) => a.checked_op(BinOp::Sub, b),
            (Number::Float(a), Number::Float(b)) => a.difference(b),
            _ => None,
        }
    }
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Number::Int(value) => value.fmt(f),
            Number::Float(value) => value.fmt(f),
        }
    }
}

/// What a run came by.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Event<'p> {
    /// Two numbers met in the comparison or the pattern with this node.
    Compared {
        node: ir::NodeId,
        /// `None` for a pattern.
        comparison: Option<&'p ir::Expr>,
        op: BinOp,
        left: Number,
        right: Number,
    },
    /// The run took this way: the number of an arm of a `match`, 0 for the first block
    /// of an `if` and 1 for the second, 0 when a comparison of texts is true and 1 when
    /// it is false, or 0, 1 or 2 for a loop that ended after no
    /// full pass, one or more. (A `for` breaks its last pass.)
    Took { node: ir::NodeId, way: usize },
}

/// Whether a clause is true in a run. One that panics is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    Yes,
    No,
    /// The run does not know a part of it.
    Unknown,
}

/// A part of a contract that is on one side of an `&&`, or all of it.
#[derive(Debug, Clone)]
pub(crate) struct Answered<'p> {
    pub(crate) clause: &'p ir::Expr,
    pub(crate) answer: Answer,
    /// The events of this clause.
    pub(crate) events: Range<usize>,
}

/// How the run of a body ends.
#[derive(Debug, Clone)]
pub(crate) enum End<'p> {
    Returned,
    Panicked,
    /// A contract is broken, here or in a function that this one calls.
    Broken(Broken<'p>),
    /// The run stopped after the most steps that it may have.
    TooLong,
    Unknown,
}

/// All that a run of a function with given arguments did.
#[derive(Debug, Clone)]
pub(crate) struct Observed<'p> {
    pub(crate) events: Vec<Event<'p>>,
    /// The invariants of the structs in the arguments.
    pub(crate) invariants: Vec<Answered<'p>>,
    /// The `requires` clauses, or the invariant of the struct itself.
    pub(crate) conditions: Vec<Answered<'p>>,
    /// The first events of the body and of the `ensures` clauses.
    pub(crate) body: usize,
    pub(crate) ensures: usize,
    /// `None` when the body did not run, because a clause before it is not true.
    pub(crate) end: Option<End<'p>>,
    pub(crate) steps: u32,
}

/// Runs `func` with `args` and tells what it did. A run has at most `max_steps`.
pub(crate) fn observe_call<'p>(
    program: &TypedProgram<'p>,
    func: &'p ir::Function,
    type_args: &TypeArgs,
    args: &[Value],
    max_steps: u32,
) -> Observed<'p> {
    let mut run = Run::new(program, max_steps);
    run.events = Some(Vec::new());
    let mut invariants = Vec::new();
    for arg in args {
        run.answer_invariants(arg, &mut invariants);
    }
    let names = func.params.iter().map(|param| param.name.clone());
    let names = names.zip(args.iter().cloned()).collect::<Vec<_>>();
    let mut conditions = Vec::new();
    for clause in func.requires_clauses() {
        run.answer(clause, &names, type_args, &mut conditions);
    }
    let body = run.event_count();
    let mut clauses = invariants.iter().chain(&conditions);
    let end = clauses.all(|it| it.answer == Answer::Yes).then(|| {
        run.locals = names;
        run.type_args = type_args.clone();
        run.depth = 0;
        match run.body(func, None) {
            Ok(_) => End::Returned,
            Err(Stop::Panic) => End::Panicked,
            Err(Stop::Broken(broken)) => End::Broken(broken),
            Err(_) if run.steps > run.max_steps => End::TooLong,
            Err(_) => End::Unknown,
        }
    });
    Observed {
        body,
        ensures: run.ensures.unwrap_or(run.event_count()),
        events: run.events.unwrap_or_default(),
        invariants,
        conditions,
        end,
        steps: run.steps,
    }
}

/// Tells whether the struct `value` has a true invariant.
pub(crate) fn observe_struct<'p>(
    program: &TypedProgram<'p>,
    value: &Value,
    max_steps: u32,
) -> Observed<'p> {
    let mut run = Run::new(program, max_steps);
    run.events = Some(Vec::new());
    let mut invariants = Vec::new();
    let mut conditions = Vec::new();
    if let Value::Struct { ty, fields } = value {
        for (_, field) in fields {
            run.answer_invariants(field, &mut invariants);
        }
        if let Some((owner, clause)) = program.invariant(ty) {
            let type_args = program.args_of(owner, ty);
            run.answer(clause, fields, &type_args, &mut conditions);
        }
    }
    Observed {
        body: run.event_count(),
        ensures: run.event_count(),
        events: run.events.unwrap_or_default(),
        invariants,
        conditions,
        end: None,
        steps: run.steps,
    }
}

struct Run<'p, 'c> {
    program: &'c TypedProgram<'p>,
    /// The names of the present function.
    locals: Vec<(String, Value)>,
    /// The types behind its type parameters.
    type_args: TypeArgs,
    steps: u32,
    max_steps: u32,
    /// How many calls are open.
    depth: usize,
    /// The value of `depth` in the function that broke a contract.
    depth_of_broken: usize,
    /// What happened, when somebody wants to know.
    events: Option<Vec<Event<'p>>>,
    /// The number of events before the first `ensures` clause of the function itself.
    ensures: Option<usize>,
}

impl<'p, 'c> Run<'p, 'c> {
    fn new(program: &'c TypedProgram<'p>, max_steps: u32) -> Self {
        Self {
            program,
            locals: Vec::new(),
            type_args: TypeArgs::new(),
            steps: 0,
            max_steps,
            depth: 0,
            depth_of_broken: 0,
            events: None,
            ensures: None,
        }
    }

    fn step(&mut self) -> Result<(), Stop<'p>> {
        self.steps += 1;
        match self.steps > self.max_steps {
            true => Err(Stop::Unknown),
            false => Ok(()),
        }
    }

    fn event_count(&self) -> usize {
        self.events.as_ref().map_or(0, Vec::len)
    }

    fn happens(&mut self, event: impl FnOnce() -> Event<'p>) {
        if let Some(events) = &mut self.events {
            events.push(event());
        }
    }

    /// Two numbers meet at the pattern `node`.
    fn meets_pattern(&mut self, node: ir::NodeId, left: Number, op: BinOp, right: Number) {
        self.happens(|| Event::Compared {
            node,
            comparison: None,
            op,
            left,
            right,
        });
    }

    /// Adds the answer of each part of `clause`, which sees only `names`.
    fn answer(
        &mut self,
        clause: &'p ir::Expr,
        names: &[(String, Value)],
        type_args: &TypeArgs,
        answers: &mut Vec<Answered<'p>>,
    ) {
        for clause in conjuncts(clause) {
            let start = self.event_count();
            self.locals = names.to_vec();
            self.type_args = type_args.clone();
            self.depth = 0;
            let answer = match self.condition(clause) {
                Ok(true) => Answer::Yes,
                Ok(false) | Err(Stop::Panic | Stop::Broken(_)) => Answer::No,
                Err(_) => Answer::Unknown,
            };
            answers.push(Answered {
                clause,
                answer,
                events: start..self.event_count(),
            });
        }
    }

    /// Adds the answers of the invariants of all structs in `value`.
    fn answer_invariants(&mut self, value: &Value, answers: &mut Vec<Answered<'p>>) {
        match value {
            Value::Struct { ty, fields } => {
                for (_, field) in fields {
                    self.answer_invariants(field, answers);
                }
                if let Some((owner, clause)) = self.program.invariant(ty) {
                    let type_args = self.program.args_of(owner, ty);
                    self.answer(clause, fields, &type_args, answers);
                }
            }
            Value::Enum {
                payload: Some(payload),
                ..
            } => self.answer_invariants(payload, answers),
            _ => {}
        }
    }

    /// Runs the body and the `ensures` clauses of `func`, with its arguments in
    /// `locals`. Its measure must be smaller than that of the caller in `outer`, which
    /// comes with the node of the call.
    fn body(
        &mut self,
        func: &'p ir::Function,
        outer: Option<(ir::NodeId, ExactInt)>,
    ) -> Result<Value, Stop<'p>> {
        for old in func.ensures_clauses().into_iter().flat_map(old_values) {
            let value = self.value(old.value)?;
            self.locals.push((old.name.to_string(), value));
        }
        if let (Some((node, outer)), Some(own)) = (outer, measure(&func.body)) {
            let value = self.measured(own.value)?;
            if outer < ExactInt::from(0u128) || value >= outer {
                let site = Site::Clause(Question::Call(node));
                return Err(self.broken(own.value, site, self.depth - 1, None));
            }
        }
        let names = self.locals.len();
        let (value, span) = match self.block(&func.body) {
            Ok(value) => {
                let tail = func.body.tail.as_ref();
                (value, tail.map_or(func.body.span, |tail| tail.span))
            }
            Err(Stop::Return(value, span)) => (value, span),
            Err(stop) => return Err(stop),
        };
        let value = self.converted(value, &self.type_with_id(func.ret_type));
        // The parameters and the old values. Only `&mut self` can have another value
        // now.
        self.locals.truncate(names);
        self.locals.push(("result".to_string(), value.clone()));
        if self.depth == 0 {
            self.ensures = Some(self.event_count());
        }
        for clause in func.ensures_clauses() {
            if !self.condition(clause)? {
                return Err(self.broken(clause, Site::Return, self.depth, Some(span)));
            }
        }
        Ok(value)
    }

    /// The run stops because `clause` is false for the present names.
    fn broken(
        &mut self,
        clause: &'p ir::Expr,
        site: Site,
        depth: usize,
        result: Option<Span>,
    ) -> Stop<'p> {
        self.depth_of_broken = depth;
        Stop::Broken(Broken {
            clause,
            site,
            names: std::mem::take(&mut self.locals),
            result,
        })
    }

    /// Runs `work` in other code, which sees only `names`.
    fn with_names<R>(
        &mut self,
        names: Vec<(String, Value)>,
        args: TypeArgs,
        work: impl FnOnce(&mut Self) -> Result<R, Stop<'p>>,
    ) -> Result<R, Stop<'p>> {
        let locals = std::mem::replace(&mut self.locals, names);
        let args = std::mem::replace(&mut self.type_args, args);
        // Only a run that goes on needs its names again.
        let result = work(self)?;
        self.locals = locals;
        self.type_args = args;
        Ok(result)
    }

    /// Whether the invariants of all structs in `value` are true.
    fn has_true_invariants(&mut self, value: &Value) -> Result<bool, Stop<'p>> {
        match value {
            Value::Struct { ty, fields } => {
                for (_, field) in fields {
                    if !self.has_true_invariants(field)? {
                        return Ok(false);
                    }
                }
                let Some((owner, clause)) = self.program.invariant(ty) else {
                    return Ok(true);
                };
                let args = self.program.args_of(owner, ty);
                self.with_names(fields.clone(), args, |run| run.condition(clause))
            }
            Value::Enum {
                payload: Some(payload),
                ..
            } => self.has_true_invariants(payload),
            _ => Ok(true),
        }
    }

    /// The program checks the invariant of the struct `value` at `site`.
    fn check_invariant(&mut self, value: &Value, site: Site) -> Result<(), Stop<'p>> {
        let Value::Struct { ty, fields } = value else {
            return Ok(());
        };
        let Some((owner, clause)) = self.program.invariant(ty) else {
            return Ok(());
        };
        let args = self.program.args_of(owner, ty);
        self.with_names(fields.clone(), args, |run| match run.condition(clause)? {
            true => Ok(()),
            false => Err(run.broken(clause, site, run.depth, None)),
        })
    }

    fn type_with_id(&self, id: ir::TypeId) -> Type {
        self.program.type_with_id(id, &self.type_args)
    }

    /// `value` in a place of the type `ty`. The type checker allows only a type that
    /// has each value of the other one.
    fn converted(&self, value: Value, ty: &Type) -> Value {
        match (value, ty) {
            (Value::Int { value, .. }, Type::Int(kind)) => Value::Int { value, kind: *kind },
            (Value::Struct { ty: old, fields }, Type::Data(new))
                if base_of(&old) == base_of(new) =>
            {
                let Data::Struct { fields: types, .. } = self.program.data(new) else {
                    return Value::Any;
                };
                let fields = fields.into_iter().zip(types);
                let fields =
                    fields.map(|((name, value), (_, ty))| (name, self.converted(value, &ty)));
                Value::Struct {
                    ty: new.clone(),
                    fields: fields.collect(),
                }
            }
            (
                Value::Enum {
                    ty: old,
                    name,
                    variant,
                    payload,
                },
                Type::Data(new),
            ) if base_of(&old) == base_of(new) => {
                let Data::Enum(variants) = self.program.data(new) else {
                    return Value::Any;
                };
                let payload = payload.map(|payload| match &variants[variant].1 {
                    Some(ty) => Box::new(self.converted(*payload, ty)),
                    None => payload,
                });
                Value::Enum {
                    ty: new.clone(),
                    name,
                    variant,
                    payload,
                }
            }
            (value, _) => value,
        }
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
                let value = match is_measure(name) {
                    true => self.clause(expr)?,
                    false => self.value(expr)?,
                };
                let ty = match ty {
                    Some(ty) => self.type_with_id(*ty),
                    None => self.program.type_of_binding(*symbol, &self.type_args),
                };
                let value = self.converted(value, &ty);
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
            } => self.assign(target, path, *op, expr)?,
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

    fn assign(
        &mut self,
        target: &str,
        path: &[ir::PlaceProjection],
        op: Option<BinOp>,
        expr: &'p ir::Expr,
    ) -> Result<(), Stop<'p>> {
        let new = self.value(expr)?;
        let path = path.iter().map(|step| match step {
            ir::PlaceProjection::Field { name, .. } => Ok(name.clone()),
            ir::PlaceProjection::Index { .. } => Err(Stop::Unknown),
        });
        let path = path.collect::<Result<Vec<_>, _>>()?;
        let local = self.local(target)?;
        let old = local.part(&path).cloned().ok_or(Stop::Unknown)?;
        let ty = type_of(&old);
        let new = match op {
            Some(op) => self.operation(op, old, new)?,
            None => self.converted(new, &ty),
        };
        self.write(target, &path, new, expr)
    }

    /// The program writes `value` to the part of `name` at the end of `path`. The
    /// write has the node of `source`.
    fn write(
        &mut self,
        name: &str,
        path: &[String],
        value: Value,
        source: &ir::Expr,
    ) -> Result<(), Stop<'p>> {
        let local = self.local(name)?;
        local.part(path).ok_or(Stop::Unknown)?;
        local.set(path, value);
        // The program checks the structs around the place, from the inside out.
        for length in (0..path.len()).rev() {
            if let Some(around) = self.local(name)?.part(&path[..length]).cloned() {
                self.check_invariant(&around, Site::Write(source.node))?;
            }
        }
        Ok(())
    }

    fn local(&mut self, name: &str) -> Result<&mut Value, Stop<'p>> {
        let local = self.locals.iter_mut().rfind(|(local, _)| local == name);
        local.map(|(_, value)| value).ok_or(Stop::Unknown)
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
        self.step()?;
        match self.program.constant_of_type(expr.node) {
            Some(ConstValue::Int {
                value,
                kind: Some(kind),
            }) => {
                return Ok(Value::Int {
                    value: *value,
                    kind: *kind,
                });
            }
            Some(ConstValue::Float {
                value,
                width: Some(width),
            }) => return Ok(Value::Float(Float::new(*value, *width))),
            Some(ConstValue::Bool(value)) => return Ok(Value::Bool(*value)),
            _ => {}
        }
        match &expr.kind {
            ir::ExprKind::Int(value, _) => match self.type_of(expr) {
                Type::Int(kind) => Ok(Value::Int {
                    value: ExactInt::from(*value),
                    kind,
                }),
                _ => Ok(Value::Any),
            },
            ir::ExprKind::Bool(value) => Ok(Value::Bool(*value)),
            ir::ExprKind::Unit => Ok(Value::Unit),
            ir::ExprKind::String(text) => Ok(Value::Text(text.clone())),
            ir::ExprKind::Float(value, _) => Ok(match self.program.float_width(expr) {
                Some(width) => Value::Float(Float::new(*value, width)),
                None => Value::Any,
            }),
            ir::ExprKind::Char(_) => Ok(Value::Any),
            ir::ExprKind::Var(name) => self.name(name),
            ir::ExprKind::Unary { op, expr } => match (op, self.value(expr)?) {
                (UnaryOp::Not, Value::Bool(value)) => Ok(Value::Bool(!value)),
                (UnaryOp::Neg, Value::Int { value, kind }) => fitting(Some(-value), kind),
                (UnaryOp::Neg, Value::Float(value)) => Ok(Value::Float(value.negated())),
                _ => Err(Stop::Unknown),
            },
            ir::ExprKind::Binary { op, lhs, rhs } => match op {
                BinOp::And => Ok(Value::Bool(self.condition(lhs)? && self.condition(rhs)?)),
                BinOp::Or => Ok(Value::Bool(self.condition(lhs)? || self.condition(rhs)?)),
                _ => {
                    let left = self.value(lhs)?;
                    let right = self.value(rhs)?;
                    let sides = (Number::of(&left), Number::of(&right));
                    if let (true, (Some(left), Some(right))) = (op.is_comparison(), sides) {
                        self.happens(|| Event::Compared {
                            node: expr.node,
                            comparison: Some(expr),
                            op: *op,
                            left,
                            right,
                        });
                    }
                    let is_text = matches!(left, Value::Text(_));
                    let value = self.operation(*op, left, right)?;
                    if let (true, Value::Bool(is_true)) = (is_text, &value) {
                        self.happens(|| Event::Took {
                            node: expr.node,
                            way: usize::from(!is_true),
                        });
                    }
                    Ok(value)
                }
            },
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                let is_true = self.condition(cond)?;
                self.happens(|| Event::Took {
                    node: expr.node,
                    way: usize::from(!is_true),
                });
                self.block(if is_true { then_block } else { else_block })
            }
            ir::ExprKind::Match { expr: value, arms } => {
                let value = self.value(value)?;
                let scope = self.locals.len();
                for (way, arm) in arms.iter().enumerate() {
                    if self.matches(&arm.pattern, &value)?
                        && match &arm.guard {
                            Some(guard) => self.condition(guard)?,
                            None => true,
                        }
                    {
                        self.happens(|| Event::Took {
                            node: expr.node,
                            way,
                        });
                        let result = self.value(&arm.body)?;
                        self.locals.truncate(scope);
                        return Ok(result);
                    }
                    self.locals.truncate(scope);
                }
                Err(Stop::Unknown)
            }
            ir::ExprKind::While { cond, body, label } => {
                self.repeat(expr.node, Some(cond), body, label.as_ref())
            }
            ir::ExprKind::Loop { body, label } => {
                self.repeat(expr.node, None, body, label.as_ref())
            }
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
                match old_value(expr) {
                    Some(old) => self.name(old.name),
                    None => self.block(block),
                }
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
            ir::ExprKind::Borrow {
                mutable: false,
                expr,
            } => self.value(expr),
            ir::ExprKind::Try { expr: operand } => match self.value(operand)? {
                Value::Enum {
                    name,
                    payload: Some(payload),
                    ..
                } if name == "Some" || name == "Ok" => Ok(*payload),
                rest @ Value::Enum { .. } => Err(Stop::Return(rest, expr.span)),
                _ => Err(Stop::Unknown),
            },
            ir::ExprKind::StructInit { fields, .. } => self.struct_literal(expr, fields),
            ir::ExprKind::FieldAccess { base, field } => {
                let base = self.value(base)?;
                match field.as_str() {
                    REFERENCE_FIELD if !matches!(base, Value::Any | Value::Written(_)) => Ok(base),
                    _ => base.field(field).cloned().ok_or(Stop::Unknown),
                }
            }
            _ => Err(Stop::Unknown),
        }
    }

    fn type_of(&self, expr: &ir::Expr) -> Type {
        self.program.type_of(expr, &self.type_args)
    }

    /// A struct or a tuple with the `fields` of a literal.
    fn struct_literal(
        &mut self,
        expr: &'p ir::Expr,
        fields: &'p [(String, ir::Expr, Span)],
    ) -> Result<Value, Stop<'p>> {
        let mut values = Vec::new();
        for (name, field, _) in fields {
            values.push((name, self.value(field)?));
        }
        let Type::Data(ty) = self.type_of(expr) else {
            return Err(Stop::Unknown);
        };
        let Data::Struct { def, fields } = self.program.data(&ty) else {
            return Err(Stop::Unknown);
        };
        let mut parts = Vec::new();
        for (index, (name, field_ty)) in fields.into_iter().enumerate() {
            let given = values.iter().position(|(given, _)| **given == name);
            let value = match given {
                Some(given) => values.swap_remove(given).1,
                None => {
                    let field = def.and_then(|def| def.fields.get(index));
                    let default = field.and_then(|field| field.default_value.as_ref());
                    let default = default.ok_or(Stop::Unknown)?;
                    self.with_names(Vec::new(), TypeArgs::new(), |run| run.value(default))?
                }
            };
            parts.push((name, self.converted(value, &field_ty)));
        }
        let value = Value::Struct { ty, fields: parts };
        self.check_invariant(&value, Site::Node(expr.node))?;
        Ok(value)
    }

    fn name(&mut self, name: &str) -> Result<Value, Stop<'p>> {
        if let Some((_, value)) = self.locals.iter().rfind(|(local, _)| local == name) {
            return Ok(value.clone());
        }
        let constant = self.program.constant(name).ok_or(Stop::Unknown)?;
        let nothing = TypeArgs::new();
        let ty = self.program.type_with_id(constant.ty, &nothing);
        let value = self.with_names(Vec::new(), nothing, |run| run.value(constant.value))?;
        Ok(self.converted(value, &ty))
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
            (ir::PatternKind::String(expected), Value::Text(text)) => Ok(expected == text),
            (ir::PatternKind::Int(expected, _), Value::Int { value, .. }) => {
                let sides = (Number::Int(*value), Number::Int(*expected));
                self.meets_pattern(pattern.node, sides.0, BinOp::Eq, sides.1);
                Ok(expected == value)
            }
            (ir::PatternKind::Float(expected), Value::Float(value)) => {
                let expected = value.with_value(*expected);
                let sides = (Number::Float(*value), Number::Float(expected));
                self.meets_pattern(pattern.node, sides.0, BinOp::Eq, sides.1);
                value.compare(BinOp::Eq, expected).ok_or(Stop::Unknown)
            }
            (
                ir::PatternKind::Range {
                    start,
                    end,
                    inclusive,
                },
                Value::Int { value, .. },
            ) => {
                let number = Number::Int(*value);
                if let Some(RangeBound::Int(start)) = start {
                    self.meets_pattern(pattern.node, number, BinOp::Ge, Number::Int(*start));
                }
                if let Some(RangeBound::Int(end)) = end {
                    let op = if *inclusive { BinOp::Le } else { BinOp::Lt };
                    self.meets_pattern(pattern.node, number, op, Number::Int(*end));
                }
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
            (
                ir::PatternKind::Variant { name, args },
                Value::Enum {
                    ty,
                    variant,
                    payload,
                    ..
                },
            ) => {
                let index = self.program.variant(ty, name).ok_or(Stop::Unknown)?;
                if index != *variant {
                    return Ok(false);
                }
                match (args.as_slice(), payload) {
                    ([], _) => Ok(true),
                    ([arg], Some(payload)) => self.matches(arg, payload),
                    (args, Some(payload)) => self.tuple_matches(args, payload),
                    (_, None) => Err(Stop::Unknown),
                }
            }
            (ir::PatternKind::Variant { args, .. }, Value::Struct { .. }) => {
                self.tuple_matches(args, value)
            }
            (ir::PatternKind::Struct { fields, .. }, Value::Struct { .. }) => {
                for field in fields {
                    let part = value.field(&field.name).ok_or(Stop::Unknown)?;
                    if !self.matches(&field.pattern, part)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => Err(Stop::Unknown),
        }
    }

    /// Whether the patterns `args` match the fields of `value`.
    fn tuple_matches(&mut self, args: &[ir::Pattern], value: &Value) -> Result<bool, Stop<'p>> {
        let fields = match value {
            Value::Struct { fields, .. } if fields.len() == args.len() => fields,
            _ => return Err(Stop::Unknown),
        };
        for (arg, (_, field)) in args.iter().zip(fields) {
            if !self.matches(arg, field)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The value of a loop clause or a measure. The program works it out only when it is
    /// not proved, so the run does not know whether a panic in it happens.
    fn clause(&mut self, expr: &'p ir::Expr) -> Result<Value, Stop<'p>> {
        self.value(expr).map_err(|stop| match stop {
            Stop::Panic | Stop::Broken(_) => Stop::Unknown,
            stop => stop,
        })
    }

    fn measured(&mut self, expr: &'p ir::Expr) -> Result<ExactInt, Stop<'p>> {
        match self.clause(expr)? {
            Value::Int { value, .. } => Ok(value),
            _ => Err(Stop::Unknown),
        }
    }

    fn repeat(
        &mut self,
        node: ir::NodeId,
        cond: Option<&'p ir::Expr>,
        body: &'p ir::Block,
        label: Option<&'p String>,
    ) -> Result<Value, Stop<'p>> {
        let scope = self.locals.len();
        let is_here = |target: Option<&String>| target.is_none() || target == label;
        let (invariants, cond) = cond.map_or((Vec::new(), None), |cond| {
            let (invariants, cond) = condition(cond);
            (invariants, Some(cond))
        });
        let measure = measure(body).map(|it| it.value);
        let mut last = None;
        let mut passes = 0;
        let value = loop {
            // An empty loop has no other expression to count.
            self.step()?;
            for invariant in &invariants {
                let question = match passes {
                    0 => Question::Start(invariant.node),
                    _ => Question::Again(invariant.node),
                };
                if self.clause(invariant)? != Value::Bool(true) {
                    let site = Site::Clause(question);
                    return Err(self.broken(invariant, site, self.depth, None));
                }
            }
            if let Some(cond) = cond {
                if !self.condition(cond)? {
                    break Value::Unit;
                }
            }
            if let Some(measure) = measure {
                let value = self.measured(measure)?;
                let question = if value < ExactInt::from(0u128) {
                    Some(Question::Bounded(measure.node))
                } else {
                    let is_smaller = last.is_none_or(|last| value < last);
                    (!is_smaller).then_some(Question::Smaller(measure.node))
                };
                if let Some(question) = question {
                    let site = Site::Clause(question);
                    return Err(self.broken(measure, site, self.depth, None));
                }
                last = Some(value);
            }
            match self.block(body) {
                Ok(_) => {}
                Err(Stop::Break(target, value)) if is_here(target) => {
                    self.locals.truncate(scope);
                    break value;
                }
                Err(Stop::Continue(target)) if is_here(target) => {}
                Err(stop) => return Err(stop),
            }
            self.locals.truncate(scope);
            passes = 2.min(passes + 1);
        };
        self.happens(|| Event::Took { node, way: passes });
        Ok(value)
    }

    fn call(
        &mut self,
        expr: &'p ir::Expr,
        name: &'p ir::Expr,
        args: &'p [ir::Expr],
        symbol: Option<ir::SymbolId>,
    ) -> Result<Value, Stop<'p>> {
        let symbol = self.program.callee(expr.node, symbol);
        let Some(func) = symbol.and_then(|symbol| self.program.function(symbol)) else {
            let ir::ExprKind::Var(name) = &name.kind else {
                return Err(Stop::Unknown);
            };
            if symbol.is_some() || self.locals.iter().any(|(local, _)| local == name) {
                return Err(Stop::Unknown);
            }
            let mut values = Vec::new();
            for arg in args {
                values.push(self.value(arg)?);
            }
            return match (self.variant(expr, name, &values), values.as_slice()) {
                (Some(value), _) => Ok(value),
                (None, [value]) => builtin(name, value),
                _ => Err(Stop::Unknown),
            };
        };
        if func.is_intrinsic && func.name == PANIC_INTRINSIC {
            return Err(Stop::Panic);
        }
        if let (true, LENGTH_INTRINSIC, [text]) = (func.is_intrinsic, func.name.as_str(), args) {
            return match (self.value(text)?, self.type_of(expr)) {
                (Value::Text(text), Type::Int(kind)) => Ok(Value::Int {
                    value: ExactInt::from(text.len() as u128),
                    kind,
                }),
                _ => Err(Stop::Unknown),
            };
        }
        let is_known = !func.is_extern && !func.is_intrinsic;
        let receiver = written_receiver(self.program, expr, name, args);
        if receiver.is_some_and(|receiver| is_written_by(self.program, receiver, args)) {
            // The method gets the receiver as the arguments leave it.
            return Err(Stop::Unknown);
        }
        // The contract of a trait method is known, but not the code that runs.
        let is_trait_method = symbol.is_some_and(|it| self.program.is_trait_method(it));
        let type_args = self.program.type_args(expr.node, func, &self.type_args);
        let type_args = type_args.or(is_trait_method.then(TypeArgs::new));
        let type_args = type_args.ok_or(Stop::Unknown)?;
        let args = all_args(func, name, args).filter(|_| is_known);
        let mut entry = Vec::new();
        for (param, arg) in func.params.iter().zip(args.ok_or(Stop::Unknown)?) {
            let value = self.value(arg)?;
            let ty = self.program.type_with_id(param.ty, &type_args);
            entry.push((param.name.clone(), self.converted(value, &ty)));
        }
        if self.depth == MAX_CALL_DEPTH {
            return Err(Stop::Unknown);
        }
        let outer = match self.program.checks.open_call(expr.node) {
            Some(own) => match self.local(own)? {
                Value::Int { value, .. } => Some((expr.node, *value)),
                _ => return Err(Stop::Unknown),
            },
            None => None,
        };
        self.depth += 1;
        let (value, written) = self.with_names(entry, type_args, |run| {
            for clause in func.requires_clauses() {
                if !run.condition(clause)? {
                    let site = Site::Node(expr.node);
                    return Err(run.broken(clause, site, run.depth - 1, None));
                }
            }
            if is_trait_method {
                return Err(Stop::Unknown);
            }
            let value = run.body(func, outer)?;
            Ok((value, run.locals.swap_remove(0).1))
        })?;
        self.depth -= 1;
        if let Some(receiver) = receiver {
            let root = root_name(receiver).ok_or(Stop::Unknown)?;
            self.write(root, &path_of(receiver), written, name)?;
        }
        Ok(value)
    }

    /// The variant `name` with `values`. `None` when the call makes no variant.
    fn variant(&self, expr: &ir::Expr, name: &str, values: &[Value]) -> Option<Value> {
        let Type::Data(ty) = self.type_of(expr) else {
            return None;
        };
        let variant = self.program.variant(&ty, name)?;
        let Data::Enum(variants) = self.program.data(&ty) else {
            return None;
        };
        let (name, payload) = &variants[variant];
        let payload = match (payload, values) {
            (None, []) => None,
            (Some(ty), [value]) => Some(self.converted(value.clone(), ty)),
            // More values are a tuple.
            (Some(Type::Data(ty)), values) => {
                let Data::Struct { fields, .. } = self.program.data(ty) else {
                    return None;
                };
                let fields = fields.into_iter().zip(values);
                let fields = fields
                    .map(|((name, ty), value)| (name, self.converted(value.clone(), &ty)))
                    .collect();
                let ty = ty.clone();
                Some(Value::Struct { ty, fields })
            }
            _ => return None,
        };
        Some(Value::Enum {
            name: name.to_string(),
            payload: payload.map(Box::new),
            ty,
            variant,
        })
    }

    /// `a op b` for an operator other than `&&` and `||`.
    fn operation(&self, op: BinOp, a: Value, b: Value) -> Result<Value, Stop<'p>> {
        if matches!(op, BinOp::Eq | BinOp::Ne) {
            let is_equal = self.is_equal(&a, &b).ok_or(Stop::Unknown)?;
            return Ok(Value::Bool(is_equal == (op == BinOp::Eq)));
        }
        match (a, b) {
            (Value::Int { value: a, .. }, Value::Int { value: b, .. }) if op.is_comparison() => {
                Ok(Value::Bool(match op {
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
            (Value::Float(a), Value::Float(b)) => {
                let value = match op.is_comparison() {
                    true => a.compare(op, b).map(Value::Bool),
                    false => a.arithmetic(op, b).map(Value::Float),
                };
                value.ok_or(Stop::Unknown)
            }
            _ => Err(Stop::Unknown),
        }
    }

    /// Whether `a == b`. `None` when the run does not know a part of them, or when
    /// the program has its own way to compare them.
    fn is_equal(&self, a: &Value, b: &Value) -> Option<bool> {
        let is_plain = |a: &str, b: &str| {
            let is_same = base_of(a) == base_of(b);
            is_same && !self.program.has_own_equality(a)
        };
        match (a, b) {
            (Value::Int { value: a, .. }, Value::Int { value: b, .. }) => Some(a == b),
            (Value::Float(a), Value::Float(b)) => a.compare(BinOp::Eq, *b),
            (Value::Bool(a), Value::Bool(b)) => Some(a == b),
            (Value::Text(a), Value::Text(b)) => Some(a == b),
            (Value::Unit, Value::Unit) => Some(true),
            (
                Value::Struct { ty, fields },
                Value::Struct {
                    ty: other,
                    fields: others,
                },
            ) if is_plain(ty, other) => {
                let mut is_equal = true;
                for ((_, a), (_, b)) in fields.iter().zip(others) {
                    is_equal &= self.is_equal(a, b)?;
                }
                Some(is_equal)
            }
            (
                Value::Enum {
                    ty,
                    variant,
                    payload,
                    ..
                },
                Value::Enum {
                    ty: other_ty,
                    variant: other,
                    payload: other_payload,
                    ..
                },
            ) if is_plain(ty, other_ty) => match (payload, other_payload) {
                _ if variant != other => Some(false),
                (Some(a), Some(b)) => self.is_equal(a, b),
                _ => Some(true),
            },
            _ => None,
        }
    }
}

fn type_of(value: &Value) -> Type {
    match value {
        Value::Int { kind, .. } => Type::Int(*kind),
        Value::Struct { ty, .. } | Value::Enum { ty, .. } => Type::Data(ty.clone()),
        Value::Bool(_) => Type::Bool,
        Value::Unit => Type::Unit,
        Value::Float(_) | Value::Text(_) | Value::Written(_) | Value::Any => Type::unknown(),
    }
}

/// The result of an operation, which panics when `kind` does not have it.
fn fitting<'p>(value: Option<ExactInt>, kind: IntKind) -> Result<Value, Stop<'p>> {
    match value.filter(|value| kind.contains(*value)) {
        Some(value) => Ok(Value::Int { value, kind }),
        None => Err(Stop::Panic),
    }
}

fn builtin<'p>(name: &str, value: &Value) -> Result<Value, Stop<'p>> {
    // `x as Float64` and `x.to_f64()`
    let round = name.strip_prefix(CONVERT_BUILTIN_PREFIX);
    let round = round.and_then(|name| name.strip_prefix("round:"));
    let target = round.or(name.strip_prefix(CAST_BUILTIN_PREFIX));
    if let Some(width) = target.and_then(Float::width_of) {
        return match value {
            Value::Int { value, .. } => Ok(Value::Float(Float::of_int(*value, width))),
            Value::Float(value) => Ok(Value::Float(value.converted(width))),
            _ => Err(Stop::Unknown),
        };
    }
    let Value::Int { value, kind } = *value else {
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
