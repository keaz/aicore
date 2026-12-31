//! Runs a function with given arguments, to confirm an example of the solver and to
//! find arguments for tests (`liyana testgen`).
//!
//! The solver answers a question that the walk wrote. A mistake on the way would
//! make a correct program an error, so an example counts only when a run of the
//! function with these arguments gets to the clause and the clause is false there.
//! The run stops at everything that it does not know.
//!
//! `liyana check` also runs functions without effects ([`try_call`]) and reports what
//! always fails. So each value here must be the one of the built program. A test
//! compares the two.

use std::borrow::Cow;
use std::fmt;
use std::ops::Range;
use std::rc::Rc;

use self::lists::{element_name, place_in, whole, Items};
use self::maps::Entries;
pub(crate) use self::reasons::{CodePlace, Reason};
use super::floats::Float;
use super::program::{Data, DataName, KnownTypes, NumberedArgs, Type, TypeArgs, TypedProgram};
use super::walk::{is_written_by, path_of, root_name, written_receiver};
use super::Site;
use crate::ast::{
    template_texts, BinOp, IntPatternValue as ExactInt, RangeBound, UnaryOp, ARITH_BUILTIN_PREFIX,
    DISPLAY_BUILTIN, FOR_DISCARD_ITEM_BUILTIN, FOR_RANGE_STEP_BUILTIN, INDEX_PANIC_BUILTIN,
    REFERENCE_FIELD, VEC_LITERAL_BUILTIN,
};
use crate::const_eval::{ConstValue, IntKind};
use crate::contracts::calls::{all_args, conjuncts};
use crate::contracts::old::{old_value, old_values};
use crate::contracts::rounds::Question;
use crate::formatter::escape_aic_string_literal;
use crate::ir;
use crate::loop_clauses::{condition, is_measure, measure};
use crate::ownership::{base_of, FOR_ITERATOR, FOR_NEXT};
use crate::span::Span;

mod lists;
mod maps;
mod numbers;
mod reasons;
mod texts;

/// The most expressions that a run evaluates.
const MAX_STEPS: u32 = 200_000;
const MAX_CALL_DEPTH: usize = 100;
/// The most expressions inside of each other, in all open calls. The compiler needs some
/// of its own stack for each.
const MAX_LEVELS: usize = 4_000;
/// What `panic` in `std.io` calls.
const PANIC_INTRINSIC: &str = "aic_io_panic_intrinsic";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Value {
    Int {
        value: ExactInt,
        kind: IntKind,
    },
    Float(Float),
    Bool(bool),
    Text(String),
    Char(char),
    Unit,
    /// A `Vec`.
    List {
        ty: DataName,
        items: Items,
    },
    /// The number of a map in the run. A map changes in place.
    Map {
        ty: DataName,
        id: usize,
    },
    /// The number of a closure in the run.
    Function(usize),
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
            Value::Char(value) => Some(char_text(*value)),
            Value::Unit => Some("()".to_string()),
            Value::List { items, .. } => {
                let items = items.as_slice().iter().map(Value::text);
                let items = items.collect::<Option<Vec<_>>>()?;
                Some(format!("[{}]", items.join(", ")))
            }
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
            Value::Map { .. } | Value::Function(_) | Value::Any => None,
        }
    }

    fn field(&self, name: &str) -> Option<&Value> {
        self.part(&[name.to_string()])
    }

    /// The part at the end of `path`. A step is a field or, as `[2]`, an element.
    fn part(&self, path: &[String]) -> Option<&Value> {
        let Some((name, rest)) = path.split_first() else {
            return Some(self);
        };
        if let Value::List { items, .. } = self {
            return items.as_slice().get(index_of_step(name)?)?.part(rest);
        }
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
        match self {
            Value::Struct { fields, .. } => {
                if let Some((_, field)) = fields.iter_mut().find(|(field, _)| field == name) {
                    field.set(rest, new);
                }
            }
            Value::List { items, .. } => {
                let item = index_of_step(name).and_then(|index| items.get_mut(index));
                if let Some(item) = item {
                    item.set(rest, new);
                }
            }
            _ => {}
        }
    }
}

/// The step of a path to the element `index` of a list.
fn step_to(index: usize) -> String {
    format!("[{index}]")
}

fn index_of_step(step: &str) -> Option<usize> {
    step.strip_prefix('[')?.strip_suffix(']')?.parse().ok()
}

fn char_text(value: char) -> String {
    match value {
        '\'' => "'\\''".to_string(),
        '"' => "'\"'".to_string(),
        _ => format!("'{}'", escape_aic_string_literal(&value.to_string())),
    }
}

/// How much work a copy of `value` is, or a comparison when `is_deep` is true. It is
/// more than `most` when it does not fit in there.
///
/// The parts of a value can be the same ones many times, so only a limit keeps the
/// count short.
fn work(value: &Value, is_deep: bool, most: usize) -> usize {
    let mut left = most;
    count(value, is_deep, &mut left);
    return match left {
        0 => most.saturating_add(1),
        left => most - left,
    };

    fn count(value: &Value, is_deep: bool, left: &mut usize) {
        let own = match value {
            Value::Text(text) => 1 + text.len() / 16,
            _ => 1,
        };
        *left = left.saturating_sub(own);
        if *left == 0 {
            return;
        }
        match value {
            Value::Struct { fields, .. } => {
                fields.iter().for_each(|(_, it)| count(it, is_deep, left));
            }
            Value::Enum {
                payload: Some(payload),
                ..
            } => count(payload, is_deep, left),
            Value::List { items, .. } if is_deep => {
                items.as_slice().iter().for_each(|it| count(it, true, left));
            }
            _ => {}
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
    pub(crate) names: Names<'p>,
    /// The place of the result.
    pub(super) result: Option<Span>,
    pub(crate) owner: Owner<'p>,
}

/// What the clause belongs to.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Owner<'p> {
    Requires(&'p ir::Function),
    Ensures(&'p ir::Function),
    Invariant(&'p ir::StructDef),
    /// An `invariant` of a loop.
    Loop,
    /// A `decreases` clause.
    Measure,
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
    /// The place is in the present function.
    Panic(Reason, Span),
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
    let names = func
        .params
        .iter()
        .map(|param| Cow::Borrowed(param.name.as_str()));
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

/// How a call that [`try_call`] ran ends.
#[derive(Debug, Clone)]
pub(crate) enum Outcome<'p> {
    /// The contract of the function does not allow these arguments.
    Refused,
    Returned(Value),
    Stopped(Stopped<'p>),
    /// The run stopped after the most steps, or too many calls were open.
    Limit,
    Unknown,
}

/// A program stops, with a panic or at a broken contract.
#[derive(Debug, Clone)]
pub(crate) struct Stopped<'p> {
    pub(crate) why: Why<'p>,
    /// The place of each open call, from the outside to the inside, and then the place
    /// where the program stops.
    pub(crate) places: Vec<CodePlace<'p>>,
}

#[derive(Debug, Clone)]
pub(crate) enum Why<'p> {
    Panic(Reason),
    Broken(Broken<'p>),
}

/// Runs `func`, which has no type parameters, with `args`. The second result is the
/// number of steps. A run has at most `max_steps`. `known` is for the next run too.
pub(crate) fn try_call<'p>(
    program: &TypedProgram<'p>,
    func: &'p ir::Function,
    args: &[Value],
    max_steps: u32,
    known: &mut KnownTypes<'p>,
) -> (Outcome<'p>, u32) {
    let mut run = Run::with_known(program, max_steps, std::mem::take(known));
    let accepted = run.accepts(func, args);
    let outcome = match accepted {
        Ok(true) => {
            run.func = Some(func);
            run.open.clear();
            match run.body(func, None) {
                Ok(value) => Outcome::Returned(value),
                Err(stop) => run.outcome(stop),
            }
        }
        // A clause that stops the program accepts nothing.
        Ok(false) | Err(Stop::Panic(..) | Stop::Broken(_)) => Outcome::Refused,
        Err(stop) => run.outcome(stop),
    };
    *known = std::mem::take(&mut run.known);
    (outcome, run.steps)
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
    let names = func
        .params
        .iter()
        .map(|param| Cow::Borrowed(param.name.as_str()));
    let names = names.zip(args.iter().cloned()).collect::<Vec<_>>();
    let mut conditions = Vec::new();
    for clause in func.requires_clauses() {
        run.answer(clause, &names, type_args, &mut conditions);
    }
    let body = run.event_count();
    let mut clauses = invariants.iter().chain(&conditions);
    let end = clauses.all(|it| it.answer == Answer::Yes).then(|| {
        run.locals = names;
        run.type_args = run.known.numbered(type_args);
        run.depth = 0;
        match run.body(func, None) {
            Ok(_) => End::Returned,
            Err(Stop::Panic(..)) => End::Panicked,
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
            run.answer(clause, &owned(fields), &type_args, &mut conditions);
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

/// Names with their values, the inner ones last.
pub(crate) type Names<'p> = Vec<(Cow<'p, str>, Value)>;

fn owned<'p>(names: &[(String, Value)]) -> Names<'p> {
    let names = names.iter();
    let names = names.map(|(name, value)| (Cow::Owned(name.clone()), value.clone()));
    names.collect()
}

struct Run<'p, 'c> {
    program: &'c TypedProgram<'p>,
    /// The names of the present function.
    locals: Names<'p>,
    /// The types behind its type parameters.
    type_args: NumberedArgs,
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
    /// The present function.
    func: Option<&'p ir::Function>,
    /// The places of the open calls.
    open: Vec<CodePlace<'p>>,
    /// The place of the last broken clause.
    broken_at: Option<Span>,
    /// How many expressions are open.
    levels: usize,
    /// Whether the run ended because too many calls or expressions were open.
    is_too_deep: bool,
    /// The maps of the run. Nothing removes one.
    maps: Vec<Entries>,
    closures: Vec<Closure<'p>>,
    known: KnownTypes<'p>,
}

/// A closure with the values that it captured.
#[derive(Clone)]
struct Closure<'p> {
    params: &'p [ir::ClosureParam],
    ret_type: ir::TypeId,
    body: &'p ir::Block,
    names: Names<'p>,
    type_args: NumberedArgs,
    func: Option<&'p ir::Function>,
}

impl<'p, 'c> Run<'p, 'c> {
    fn new(program: &'c TypedProgram<'p>, max_steps: u32) -> Self {
        Self::with_known(program, max_steps, KnownTypes::default())
    }

    fn with_known(program: &'c TypedProgram<'p>, max_steps: u32, known: KnownTypes<'p>) -> Self {
        Self {
            program,
            locals: Vec::new(),
            type_args: known.numbered(&TypeArgs::new()),
            steps: 0,
            max_steps,
            depth: 0,
            depth_of_broken: 0,
            events: None,
            ensures: None,
            func: None,
            open: Vec::new(),
            broken_at: None,
            levels: 0,
            is_too_deep: false,
            maps: Vec::new(),
            closures: Vec::new(),
            known,
        }
    }

    /// Whether the contract of `func` allows `args`, which the run keeps for the body.
    fn accepts(&mut self, func: &'p ir::Function, args: &[Value]) -> Result<bool, Stop<'p>> {
        for arg in args {
            if !self.has_true_invariants(arg)? {
                return Ok(false);
            }
        }
        let names = func
            .params
            .iter()
            .map(|param| Cow::Borrowed(param.name.as_str()));
        self.locals = names.zip(args.iter().cloned()).collect();
        for clause in func.requires_clauses() {
            if !self.condition(clause)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// What the end of the run means. The open calls are those at this end.
    fn outcome(&mut self, stop: Stop<'p>) -> Outcome<'p> {
        let mut places = std::mem::take(&mut self.open);
        let func = self.func;
        let why = match stop {
            Stop::Panic(reason, span) => {
                places.push(CodePlace { func, span });
                Why::Panic(reason)
            }
            Stop::Broken(broken) => {
                // The place of a broken `requires` is the call.
                let is_call = matches!(broken.owner, Owner::Requires(_));
                let span = self.broken_at.filter(|_| !is_call);
                places.extend(span.map(|span| CodePlace { func, span }));
                Why::Broken(broken)
            }
            _ if self.is_too_deep || self.steps > self.max_steps => return Outcome::Limit,
            _ => return Outcome::Unknown,
        };
        Outcome::Stopped(Stopped { why, places })
    }

    /// Counts `steps` more.
    fn pay(&mut self, steps: usize) -> Result<(), Stop<'p>> {
        let steps = u32::try_from(steps).unwrap_or(u32::MAX);
        self.steps = self.steps.saturating_add(steps);
        match self.steps > self.max_steps {
            true => Err(Stop::Unknown),
            false => Ok(()),
        }
    }

    fn steps_left(&self) -> usize {
        self.max_steps.saturating_sub(self.steps) as usize
    }

    /// Counts the steps for a copy of `value`. A small value costs nothing more.
    fn pay_for_copy(&mut self, value: &Value) -> Result<(), Stop<'p>> {
        let most = self.steps_left().saturating_mul(16);
        self.pay(work(value, false, most) / 16)
    }

    /// Counts the steps for a copy of `values`.
    fn pay_for_all(&mut self, values: &[Value]) -> Result<(), Stop<'p>> {
        let mut most = self.steps_left().saturating_mul(16).saturating_add(16);
        let mut all = 0usize;
        for value in values {
            let own = work(value, false, most);
            all = all.saturating_add(own);
            most = most.saturating_sub(own);
            if most == 0 {
                break;
            }
        }
        self.pay(all / 16)
    }

    fn step(&mut self) -> Result<(), Stop<'p>> {
        self.pay(1)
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
        names: &Names<'p>,
        type_args: &TypeArgs,
        answers: &mut Vec<Answered<'p>>,
    ) {
        for clause in conjuncts(clause) {
            let start = self.event_count();
            self.locals = names.clone();
            self.type_args = self.known.numbered(type_args);
            self.depth = 0;
            let answer = match self.condition(clause) {
                Ok(true) => Answer::Yes,
                Ok(false) | Err(Stop::Panic(..) | Stop::Broken(_)) => Answer::No,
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
                    self.answer(clause, &owned(fields), &type_args, answers);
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
            self.locals.push((Cow::Borrowed(old.name), value));
        }
        if let (Some((node, outer)), Some(own)) = (outer, measure(&func.body)) {
            let value = self.measured(own.value)?;
            if outer < ExactInt::from(0u128) || value >= outer {
                let site = Site::Clause(Question::Call(node));
                let at = (Owner::Measure, own.value.span);
                return Err(self.broken(own.value, site, self.depth - 1, None, at));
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
        self.locals.push((Cow::Borrowed("result"), value.clone()));
        if self.depth == 0 {
            self.ensures = Some(self.event_count());
        }
        for clause in func.ensures_clauses() {
            if !self.condition(clause)? {
                let at = (Owner::Ensures(func), span);
                return Err(self.broken(clause, Site::Return, self.depth, Some(span), at));
            }
        }
        Ok(value)
    }

    /// The run stops because `clause` is false for the present names. The clause belongs
    /// to the owner in `at`, and the program stops at the place there.
    fn broken(
        &mut self,
        clause: &'p ir::Expr,
        site: Site,
        depth: usize,
        result: Option<Span>,
        at: (Owner<'p>, Span),
    ) -> Stop<'p> {
        self.depth_of_broken = depth;
        self.broken_at = Some(at.1);
        Stop::Broken(Broken {
            clause,
            site,
            names: std::mem::take(&mut self.locals),
            result,
            owner: at.0,
        })
    }

    /// Runs `work` in other code, which sees only `names`.
    fn with_names<R>(
        &mut self,
        names: Names<'p>,
        args: NumberedArgs,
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
                let args = self.known.numbered(&args);
                self.with_names(owned(fields), args, |run| run.condition(clause))
            }
            Value::Enum {
                payload: Some(payload),
                ..
            } => self.has_true_invariants(payload),
            _ => Ok(true),
        }
    }

    /// The program checks the invariant of the struct `value` at `site`, which is `at`.
    fn check_invariant(&mut self, value: &Value, site: Site, at: Span) -> Result<(), Stop<'p>> {
        let Value::Struct { ty, fields } = value else {
            return Ok(());
        };
        let Some((owner, clause)) = self.program.invariant(ty) else {
            return Ok(());
        };
        let args = self.program.args_of(owner, ty);
        let open = self.open.len();
        let args = self.known.numbered(&args);
        let checked = self.with_names(owned(fields), args, |run| match run.condition(clause)? {
            true => Ok(()),
            false => {
                let at = (Owner::Invariant(owner), at);
                Err(run.broken(clause, site, run.depth, None, at))
            }
        });
        checked.map_err(|stop| match stop {
            // The clause is not a part of the present function.
            Stop::Panic(reason, _) => {
                if let Some(first) = self.open.get(open) {
                    self.func = first.func;
                }
                self.open.truncate(open);
                Stop::Panic(reason, at)
            }
            stop => stop,
        })
    }

    fn type_with_id(&self, id: ir::TypeId) -> Type {
        self.type_in(id, &self.type_args)
    }

    /// The type `id` in a function with the type arguments `args`.
    fn type_in(&self, id: ir::TypeId, args: &NumberedArgs) -> Type {
        self.known.with_id(self.program, id, args)
    }

    /// The type with a full name.
    fn type_named(&self, name: &str) -> Type {
        self.program.type_named(name, &TypeArgs::new())
    }

    fn data(&self, name: &DataName) -> Rc<Data<'p>> {
        self.known.data(self.program, name)
    }

    /// The type of the part `index` of the tuple or struct type `ty`.
    fn part_type(&self, ty: &Type, index: usize) -> Option<Type> {
        let Type::Data(name) = ty else {
            return None;
        };
        match &*self.data(name) {
            Data::Struct { fields, .. } => Some(fields.get(index)?.1.clone()),
            Data::Enum(_) => None,
        }
    }

    /// The type of the value in the variant `name` of the enum type `ty`.
    fn payload_type(&self, ty: &Type, name: &str) -> Option<Type> {
        let Type::Data(ty) = ty else {
            return None;
        };
        let Data::Enum(variants) = &*self.data(ty) else {
            return None;
        };
        variants.iter().find(|(it, _)| *it == name)?.1.clone()
    }

    /// The variant `name` of the enum type `ty`, with a value that has the right type.
    fn variant_value(
        &self,
        ty: &Type,
        name: &str,
        payload: Option<Value>,
    ) -> Result<Value, Stop<'p>> {
        let Type::Data(ty) = ty else {
            return Err(Stop::Unknown);
        };
        let variant = self.program.variant(ty, name).ok_or(Stop::Unknown)?;
        Ok(Value::Enum {
            ty: ty.clone(),
            name: name.to_string(),
            variant,
            payload: payload.map(Box::new),
        })
    }

    /// `Some(value)` or `None`, of the type `ty`.
    fn option(&self, ty: &Type, value: Option<Value>) -> Result<Value, Stop<'p>> {
        let name = if value.is_some() { "Some" } else { "None" };
        self.variant_value(ty, name, value)
    }

    /// A struct or a tuple of the type `ty` with `values`.
    fn tuple(&self, ty: &Type, values: Vec<Value>) -> Result<Value, Stop<'p>> {
        let Type::Data(ty) = ty else {
            return Err(Stop::Unknown);
        };
        let Data::Struct { fields, .. } = &*self.data(ty) else {
            return Err(Stop::Unknown);
        };
        if fields.len() != values.len() {
            return Err(Stop::Unknown);
        }
        let fields = fields.iter().zip(values);
        let fields = fields.map(|((name, ty), value)| (name.clone(), self.converted(value, ty)));
        Ok(Value::Struct {
            ty: ty.clone(),
            fields: fields.collect(),
        })
    }

    /// `value` in a place of the type `ty`. The type checker allows only a type that
    /// has each value of the other one.
    fn converted(&self, value: Value, ty: &Type) -> Value {
        match (value, ty) {
            (Value::Int { value, .. }, Type::Int(kind)) => Value::Int { value, kind: *kind },
            // The parts have the right types too.
            (
                value @ (Value::List { .. }
                | Value::Map { .. }
                | Value::Struct { .. }
                | Value::Enum { .. }),
                ty,
            ) if type_of(&value) == *ty => value,
            (Value::List { items, .. }, Type::Other(new)) if base_of(new) == "Vec" => {
                let element = element_name(new).map(|it| self.type_named(&it));
                let items = items.as_slice().iter().map(|item| match &element {
                    Some(ty) => self.converted(item.clone(), ty),
                    None => item.clone(),
                });
                Value::List {
                    ty: new.clone(),
                    items: Items::new(items.collect()),
                }
            }
            (Value::Map { ty: old, id }, Type::Other(new)) if base_of(&old) == base_of(new) => {
                Value::Map {
                    ty: new.clone(),
                    id,
                }
            }
            (Value::Struct { ty: old, fields }, Type::Data(new))
                if base_of(&old) == base_of(new) =>
            {
                let Data::Struct { fields: types, .. } = &*self.data(new) else {
                    return Value::Any;
                };
                let fields = fields.into_iter().zip(types);
                let fields =
                    fields.map(|((name, value), (_, ty))| (name, self.converted(value, ty)));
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
                let Data::Enum(variants) = &*self.data(new) else {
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
                self.locals.push((Cow::Borrowed(name), value));
            }
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                span,
            } => self.assign(target, path, *op, expr, *span)?,
            ir::Stmt::Expr { expr, .. } => {
                self.value(expr)?;
            }
            ir::Stmt::Return { expr, span } => return Err(self.returned(expr.as_ref(), *span)?),
            ir::Stmt::Assert { expr, span, .. } => {
                if !self.condition(expr)? {
                    return Err(Stop::Panic(Reason::Assert, *span));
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
        span: Span,
    ) -> Result<(), Stop<'p>> {
        let new = self.value(expr)?;
        let mut steps = Vec::new();
        for step in path {
            steps.push(match step {
                ir::PlaceProjection::Field { name, .. } => name.clone(),
                // The program has the index already, in a variable of its own.
                ir::PlaceProjection::Index { binding, span } => {
                    let index = self.local(binding)?.clone();
                    let list = self.local(target)?.part(&steps);
                    let (Some(Value::List { items, .. }), Value::Int { value, .. }) =
                        (list, &index)
                    else {
                        return Err(Stop::Unknown);
                    };
                    let length = items.len();
                    let Some(place) = place_in(&index, length) else {
                        let found = Some((*value, length));
                        return Err(Stop::Panic(Reason::Index { found }, *span));
                    };
                    if items.is_shared() {
                        self.pay(length / 16)?;
                    }
                    step_to(place)
                }
            });
        }
        let old = self.local(target)?.part(&steps).ok_or(Stop::Unknown)?;
        let new = match op {
            Some(op) => {
                let old = old.clone();
                self.pay_for_copy(&old)?;
                self.operation(op, old, new, span)?
            }
            None => {
                let ty = type_of(old);
                self.converted(new, &ty)
            }
        };
        self.write(target, &steps, new, expr)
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
            let around = self.local(name)?.part(&path[..length]);
            if let Some(around @ Value::Struct { .. }) = around {
                let around = around.clone();
                self.check_invariant(&around, Site::Write(source.node), source.span)?;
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
        if self.levels == MAX_LEVELS {
            self.is_too_deep = true;
            return Err(Stop::Unknown);
        }
        self.levels += 1;
        let value = self.value_inside(expr);
        self.levels -= 1;
        value
    }

    fn value_inside(&mut self, expr: &'p ir::Expr) -> Result<Value, Stop<'p>> {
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
            ir::ExprKind::Char(value) => Ok(Value::Char(*value)),
            ir::ExprKind::TemplateLiteral { template, args } => self.template(template, args),
            ir::ExprKind::Closure {
                params,
                ret_type,
                body,
            } => {
                let names = self.locals.clone();
                self.pay(names.len() / 4)?;
                for (_, value) in &names {
                    self.pay_for_copy(value)?;
                }
                self.closures.push(Closure {
                    params,
                    ret_type: *ret_type,
                    body,
                    names,
                    type_args: self.type_args.clone(),
                    func: self.func,
                });
                Ok(Value::Function(self.closures.len() - 1))
            }
            ir::ExprKind::Var(name) => self.name(name),
            ir::ExprKind::Unary { op, expr: operand } => match (op, self.value(operand)?) {
                (UnaryOp::Not, Value::Bool(value)) => Ok(Value::Bool(!value)),
                (UnaryOp::Neg, Value::Int { value, kind }) => match kind.contains(-value) {
                    true => Ok(Value::Int {
                        value: -value,
                        kind,
                    }),
                    false => Err(Stop::Panic(Reason::Negation { value, kind }, expr.span)),
                },
                (UnaryOp::BitNot, Value::Int { value, kind }) => Ok(Value::Int {
                    value: ExactInt::from_bits(!value.bits(), kind),
                    kind,
                }),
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
                    let value = self.operation(*op, left, right, expr.span)?;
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
                if let Some((list, index)) = self.read_element(expr) {
                    return self.element_at(expr, list, index);
                }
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
                if let Some(value) = self.place(expr) {
                    let copy = self.copy_of(value);
                    return self.paid(copy);
                }
                let base = self.value(base)?;
                match field.as_str() {
                    "len" if matches!(base, Value::List { .. }) => match &base {
                        Value::List { items, .. } => Ok(whole(items.len())),
                        _ => Err(Stop::Unknown),
                    },
                    REFERENCE_FIELD if !matches!(base, Value::Any | Value::Written(_)) => Ok(base),
                    _ => base.field(field).cloned().ok_or(Stop::Unknown),
                }
            }
            _ => Err(Stop::Unknown),
        }
    }

    fn type_of(&self, expr: &ir::Expr) -> Type {
        self.known.of_expr(self.program, expr, &self.type_args)
    }

    /// The list and the index when `expr` reads an element of a `Vec`.
    fn read_element(&self, expr: &'p ir::Expr) -> Option<(&'p ir::Expr, &'p ir::Expr)> {
        let (list, index) = ir::element_read(expr)?;
        let is_list = matches!(self.type_of(list), Type::Other(name) if base_of(&name) == "Vec");
        let is_number = matches!(self.type_of(index), Type::Int(_));
        (is_list && is_number).then_some((list, index))
    }

    /// `list[index]`, which is `expr`.
    fn element_at(
        &mut self,
        expr: &'p ir::Expr,
        list: &'p ir::Expr,
        index: &'p ir::Expr,
    ) -> Result<Value, Stop<'p>> {
        let list = self.value(list)?;
        let index = self.value(index)?;
        let Value::List { items, .. } = list else {
            return Err(Stop::Unknown);
        };
        let is_missing = place_in(&index, items.len()).is_none();
        // It is a `match` with a second arm that panics.
        self.happens(|| Event::Took {
            node: expr.node,
            way: usize::from(is_missing),
        });
        self.element(&items, &index, expr.span)
    }

    /// An f-string.
    fn template(&mut self, template: &str, args: &'p [ir::Expr]) -> Result<Value, Stop<'p>> {
        let mut values = Vec::new();
        for arg in args {
            let value = self.value(arg)?;
            values.push(self.shown(&value)?);
        }
        let texts = template_texts(template);
        if texts.len() != values.len() + 1 {
            return Err(Stop::Unknown);
        }
        let mut whole = String::new();
        for (index, text) in texts.iter().enumerate() {
            whole.push_str(text);
            whole.push_str(values.get(index).map_or("", String::as_str));
        }
        self.pay(whole.len() / 16)?;
        Ok(Value::Text(whole))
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
        let ty = match self.type_of(expr) {
            Type::Data(ty) => ty,
            // The solver does not look into a set. Only the code of `std.set` makes one.
            Type::Other(ty) if base_of(&ty) == "Set" => {
                let fields = values.into_iter();
                let fields = fields.map(|(name, value)| (name.clone(), value)).collect();
                return Ok(Value::Struct { ty, fields });
            }
            _ => return Err(Stop::Unknown),
        };
        let Data::Struct { def, fields } = &*self.data(&ty) else {
            return Err(Stop::Unknown);
        };
        let mut parts = Vec::new();
        for (index, (name, field_ty)) in fields.iter().enumerate() {
            let given = values.iter().position(|(given, _)| *given == name);
            let value = match given {
                Some(given) => values.swap_remove(given).1,
                None => {
                    let field = def.and_then(|def| def.fields.get(index));
                    let default = field.and_then(|field| field.default_value.as_ref());
                    let default = default.ok_or(Stop::Unknown)?;
                    let nothing = self.known.numbered(&TypeArgs::new());
                    self.with_names(Vec::new(), nothing, |run| run.value(default))?
                }
            };
            parts.push((name.clone(), self.converted(value, field_ty)));
        }
        let value = Value::Struct { ty, fields: parts };
        self.check_invariant(&value, Site::Node(expr.node), expr.span)?;
        Ok(value)
    }

    /// The value of a local variable or of a field in one, where it is.
    fn place(&self, expr: &ir::Expr) -> Option<&Value> {
        match &expr.kind {
            ir::ExprKind::Var(name) => {
                let mut locals = self.locals.iter();
                Some(&locals.rfind(|(local, _)| local == name)?.1)
            }
            ir::ExprKind::FieldAccess { base, field } => {
                let base = self.place(base)?;
                match (field.as_str(), base) {
                    ("len", Value::List { .. }) => None,
                    (REFERENCE_FIELD, Value::Any | Value::Written(_)) => None,
                    (REFERENCE_FIELD, base) => Some(base),
                    (field, base) => base.field(field),
                }
            }
            _ => None,
        }
    }

    /// A copy of `value` and its work. `None` when it is more work than the run may do.
    fn copy_of(&self, value: &Value) -> Option<(Value, usize)> {
        let most = self.steps_left().saturating_mul(16);
        let work = work(value, false, most);
        (work <= most).then(|| (value.clone(), work))
    }

    fn paid(&mut self, copy: Option<(Value, usize)>) -> Result<Value, Stop<'p>> {
        let Some((value, work)) = copy else {
            return Err(self.too_much());
        };
        self.pay(work / 16)?;
        Ok(value)
    }

    fn name(&mut self, name: &str) -> Result<Value, Stop<'p>> {
        if let Some((_, value)) = self.locals.iter().rfind(|(local, _)| local == name) {
            let copy = self.copy_of(value);
            return self.paid(copy);
        }
        let constant = self.program.constant(name).ok_or(Stop::Unknown)?;
        let nothing = self.known.numbered(&TypeArgs::new());
        let ty = self.type_in(constant.ty, &nothing);
        let value = self.with_names(Vec::new(), nothing, |run| run.value(constant.value))?;
        Ok(self.converted(value, &ty))
    }

    /// Whether `pattern` matches `value`. The names of the pattern are bound then.
    fn matches(&mut self, pattern: &'p ir::Pattern, value: &Value) -> Result<bool, Stop<'p>> {
        match (&pattern.kind, value) {
            (ir::PatternKind::Wildcard, _) => Ok(true),
            (ir::PatternKind::Var(name), _) => {
                self.locals.push((Cow::Borrowed(name), value.clone()));
                Ok(true)
            }
            (ir::PatternKind::Binding { name, pattern }, _) => {
                self.locals.push((Cow::Borrowed(name), value.clone()));
                self.matches(pattern, value)
            }
            (ir::PatternKind::Unit, Value::Unit) => Ok(true),
            (ir::PatternKind::Bool(expected), Value::Bool(value)) => Ok(expected == value),
            (ir::PatternKind::String(expected), Value::Text(text)) => Ok(expected == text),
            (ir::PatternKind::Char(expected), Value::Char(value)) => Ok(expected == value),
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
                    Some(_) => return Err(Stop::Unknown),
                };
                let is_before = match end {
                    None => true,
                    Some(RangeBound::Int(end)) => value < end || (*inclusive && value == end),
                    Some(_) => return Err(Stop::Unknown),
                };
                Ok(is_after && is_before)
            }
            (
                ir::PatternKind::Range {
                    start,
                    end,
                    inclusive,
                },
                Value::Char(value),
            ) => {
                let bound = |bound: &Option<RangeBound>| match bound {
                    None => Ok(None),
                    Some(RangeBound::Char(bound)) => Ok(Some(*bound)),
                    Some(_) => Err(Stop::Unknown),
                };
                let (start, end) = (bound(start)?, bound(end)?);
                let is_before = |end| *value < end || (*inclusive && *value == end);
                Ok(start.is_none_or(|start| start <= *value) && end.is_none_or(is_before))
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
    fn tuple_matches(&mut self, args: &'p [ir::Pattern], value: &Value) -> Result<bool, Stop<'p>> {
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
            Stop::Panic(..) | Stop::Broken(_) => Stop::Unknown,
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
                    let at = (Owner::Loop, invariant.span);
                    return Err(self.broken(invariant, site, self.depth, None, at));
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
                    let at = (Owner::Measure, measure.span);
                    return Err(self.broken(measure, site, self.depth, None, at));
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
            if symbol.is_some() {
                return Err(Stop::Unknown);
            }
            let local = self.locals.iter().rfind(|(local, _)| local == name);
            let closure = match local {
                Some((_, Value::Function(closure))) => Some(*closure),
                Some(_) => return Err(Stop::Unknown),
                None => None,
            };
            let mut values = Vec::new();
            for arg in args {
                values.push(self.value(arg)?);
            }
            if let Some(closure) = closure {
                return self.call_closure(closure, values, expr.span);
            }
            return match self.variant(expr, name, &values) {
                Some(value) => Ok(value),
                None => self.builtin(expr, name, values),
            };
        };
        if func.is_intrinsic {
            return self.intrinsic(expr, func, args);
        }
        let receiver = written_receiver(self.program, expr, name, args);
        if receiver.is_some_and(|receiver| is_written_by(self.program, receiver, args)) {
            // The method gets the receiver as the arguments leave it.
            return Err(Stop::Unknown);
        }
        // The contract of a trait method is known, but not the code that runs.
        let is_trait_method = symbol.is_some_and(|it| self.program.is_trait_method(it));
        let type_args = self
            .known
            .of_call(self.program, expr.node, func, &self.type_args);
        let type_args =
            type_args.or_else(|| is_trait_method.then(|| self.known.numbered(&TypeArgs::new())));
        let type_args = type_args.ok_or(Stop::Unknown)?;
        let args = all_args(func, name, args);
        let mut entry = Vec::new();
        for (param, arg) in func.params.iter().zip(args.ok_or(Stop::Unknown)?) {
            let value = self.value(arg)?;
            let ty = self.type_in(param.ty, &type_args);
            entry.push((
                Cow::Borrowed(param.name.as_str()),
                self.converted(value, &ty),
            ));
        }
        if self.depth == MAX_CALL_DEPTH {
            self.is_too_deep = true;
            return Err(Stop::Unknown);
        }
        let outer = match self.program.checks.open_call(expr.node) {
            Some(own) => match self.local(own)? {
                Value::Int { value, .. } => Some((expr.node, *value)),
                _ => return Err(Stop::Unknown),
            },
            None => None,
        };
        self.enter(Some(func), expr.span);
        let (value, written) = self.with_names(entry, type_args, |run| {
            for clause in func.requires_clauses() {
                if !run.condition(clause)? {
                    let site = Site::Node(expr.node);
                    let at = (Owner::Requires(func), expr.span);
                    return Err(run.broken(clause, site, run.depth - 1, None, at));
                }
            }
            // Nothing here calls C code.
            if is_trait_method || func.is_extern {
                return Err(Stop::Unknown);
            }
            let value = run.body(func, outer)?;
            let written = match receiver {
                Some(_) => run.locals.swap_remove(0).1,
                None => Value::Unit,
            };
            Ok((value, written))
        })?;
        self.leave();
        if let Some(receiver) = receiver {
            let root = root_name(receiver).ok_or(Stop::Unknown)?;
            self.write(root, &path_of(receiver), written, name)?;
        }
        Ok(value)
    }

    /// A call at `span` in the present function goes into `func`. When the run stops there,
    /// it never leaves, so [`Self::open`] tells the way to the place.
    fn enter(&mut self, func: Option<&'p ir::Function>, span: Span) {
        let caller = std::mem::replace(&mut self.func, func);
        self.open.push(CodePlace { func: caller, span });
        self.depth += 1;
    }

    fn leave(&mut self) {
        self.func = self.open.pop().and_then(|place| place.func);
        self.depth -= 1;
    }

    fn call_closure(
        &mut self,
        closure: usize,
        values: Vec<Value>,
        span: Span,
    ) -> Result<Value, Stop<'p>> {
        let closure = self.closures.get(closure).ok_or(Stop::Unknown)?;
        if closure.params.len() != values.len() {
            return Err(Stop::Unknown);
        }
        if self.depth == MAX_CALL_DEPTH {
            self.is_too_deep = true;
            return Err(Stop::Unknown);
        }
        let most = self.steps_left().saturating_mul(16);
        let captured = closure.names.iter();
        let captured = captured.fold(0usize, |all, (_, it)| match all > most {
            true => all,
            false => all.saturating_add(work(it, false, most)),
        });
        let Closure {
            params,
            ret_type,
            body,
            mut names,
            type_args,
            func,
        } = match captured > most {
            true => return Err(self.too_much()),
            false => closure.clone(),
        };
        self.pay(captured / 16)?;
        for (param, value) in params.iter().zip(values) {
            let ty = param.ty.map(|ty| self.type_in(ty, &type_args));
            let value = match ty {
                Some(ty) => self.converted(value, &ty),
                None => value,
            };
            names.push((Cow::Borrowed(param.name.as_str()), value));
        }
        self.enter(func, span);
        let value = self.with_names(names, type_args, |run| {
            let value = match run.block(body) {
                Err(Stop::Return(value, _)) => value,
                value => value?,
            };
            Ok(run.converted(value, &run.type_with_id(ret_type)))
        })?;
        self.leave();
        Ok(value)
    }

    /// The run stops, because the next operation is more work than it may do.
    fn too_much(&mut self) -> Stop<'p> {
        self.steps = self.max_steps.saturating_add(1);
        Stop::Unknown
    }

    /// A call of a function of `std` that the runtime has.
    fn intrinsic(
        &mut self,
        expr: &'p ir::Expr,
        func: &'p ir::Function,
        args: &'p [ir::Expr],
    ) -> Result<Value, Stop<'p>> {
        if func.name == PANIC_INTRINSIC {
            return Err(Stop::Panic(Reason::Called, expr.span));
        }
        let name = func.name.strip_suffix("_intrinsic").ok_or(Stop::Unknown)?;
        let name = name.strip_prefix("aic_").ok_or(Stop::Unknown)?;
        let (module, name) = name.split_once('_').ok_or(Stop::Unknown)?;
        if !matches!(module, "vec" | "map" | "string" | "char" | "math") {
            return Err(Stop::Unknown);
        }
        let type_args = self
            .known
            .of_call(self.program, expr.node, func, &self.type_args);
        let type_args = type_args.ok_or(Stop::Unknown)?;
        if args.len() != func.params.len() {
            return Err(Stop::Unknown);
        }
        let mut values = Vec::new();
        for (param, arg) in func.params.iter().zip(args) {
            let value = self.value(arg)?;
            let ty = self.type_in(param.ty, &type_args);
            values.push(self.converted(value, &ty));
        }
        let ty = self.type_in(func.ret_type, &type_args);
        match module {
            "vec" => self.list_function(name, values, &ty),
            "map" => self.map_function(name, values, &ty),
            "string" => self.text_function(name, &values, &ty),
            "char" => self.char_function(name, &values, &ty),
            _ => self.math_function(name, &values),
        }
    }

    /// A call that the compiler writes, such as `$as:Float64(x)`.
    fn builtin(
        &mut self,
        expr: &'p ir::Expr,
        name: &str,
        values: Vec<Value>,
    ) -> Result<Value, Stop<'p>> {
        let ty = self.type_of(expr);
        if name == VEC_LITERAL_BUILTIN {
            return self.list_literal(&ty, values);
        }
        if let Some(method) = name.strip_prefix(ARITH_BUILTIN_PREFIX) {
            return self.arithmetic_method(method, &values, &ty);
        }
        match (name, values.as_slice()) {
            (INDEX_PANIC_BUILTIN, []) => {
                let reason = Reason::Index { found: None };
                Err(Stop::Panic(reason, expr.span))
            }
            (DISPLAY_BUILTIN, [value]) => Ok(Value::Text(self.shown(value)?)),
            (FOR_DISCARD_ITEM_BUILTIN, [_, _]) => Ok(Value::Unit),
            (FOR_RANGE_STEP_BUILTIN, [value]) => next_value(value).ok_or(Stop::Unknown),
            // The value is its own iterator.
            (FOR_ITERATOR, [value]) => Ok(value.clone()),
            (FOR_NEXT, [range]) => self.next_of_range(range, &ty),
            (name, [value]) => {
                let converted = self.conversion(name, value, &ty);
                converted.unwrap_or(Err(Stop::Unknown))
            }
            _ => Err(Stop::Unknown),
        }
    }

    /// The next step of a `for` loop over a `Range` whose numbers are not of the type
    /// `Int`. The compiler makes it, and `std.range` has the one for `Int`.
    fn next_of_range(&mut self, range: &Value, ty: &Type) -> Result<Value, Stop<'p>> {
        let part = |name: &str| range.field(name).cloned().ok_or(Stop::Unknown);
        let (start, end) = (part("start")?, part("end")?);
        let Value::Bool(inclusive) = part("inclusive")? else {
            return Err(Stop::Unknown);
        };
        let compared = |op| self.compared(op, &start, &end).ok_or(Stop::Unknown);
        let is_empty = compared(if inclusive { BinOp::Gt } else { BinOp::Ge })?;
        let is_last = inclusive && compared(BinOp::Eq)?;
        let mut rest = range.clone();
        if is_last {
            rest.set(&["inclusive".to_string()], Value::Bool(false));
        } else if !is_empty {
            let next = next_value(&start).ok_or(Stop::Unknown)?;
            rest.set(&["start".to_string()], next);
        }
        let option = self.part_type(ty, 0).ok_or(Stop::Unknown)?;
        let item = self.option(&option, (!is_empty).then_some(start))?;
        self.tuple(ty, vec![item, rest])
    }

    /// The variant `name` with `values`. `None` when the call makes no variant.
    fn variant(&self, expr: &ir::Expr, name: &str, values: &[Value]) -> Option<Value> {
        let Type::Data(ty) = self.type_of(expr) else {
            return None;
        };
        let variant = self.program.variant(&ty, name)?;
        let Data::Enum(variants) = &*self.data(&ty) else {
            return None;
        };
        let (name, payload) = &variants[variant];
        let payload = match (payload, values) {
            (None, []) => None,
            (Some(ty), [value]) => Some(self.converted(value.clone(), ty)),
            // More values are a tuple.
            (Some(Type::Data(ty)), values) => {
                let Data::Struct { fields, .. } = &*self.data(ty) else {
                    return None;
                };
                let fields = fields.iter().zip(values);
                let fields = fields
                    .map(|((name, ty), value)| (name.clone(), self.converted(value.clone(), ty)))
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

    /// `a op b` for an operator other than `&&` and `||`, which is at `span`.
    fn operation(&mut self, op: BinOp, a: Value, b: Value, span: Span) -> Result<Value, Stop<'p>> {
        if matches!(op, BinOp::Eq | BinOp::Ne) {
            let is_equal = self.are_equal(&a, &b)?;
            return Ok(Value::Bool(is_equal == (op == BinOp::Eq)));
        }
        if op.is_comparison() {
            let value = self.compared(op, &a, &b);
            return value.map(Value::Bool).ok_or(Stop::Unknown);
        }
        match (a, b) {
            (
                Value::Int { value: a, kind },
                Value::Int {
                    value: b,
                    kind: other,
                },
            ) if kind == other => numbers::integer_operation(op, a, b, kind, span),
            (Value::Float(a), Value::Float(b)) => {
                let value = a.arithmetic(op, b).map(Value::Float);
                value.ok_or(Stop::Unknown)
            }
            (Value::Text(a), Value::Text(b)) if op == BinOp::Add => {
                self.pay((a.len() + b.len()) / 16)?;
                Ok(Value::Text(a + &b))
            }
            _ => Err(Stop::Unknown),
        }
    }

    /// `a op b` for a comparison of two numbers, texts, characters or `Bool`s.
    fn compared(&self, op: BinOp, a: &Value, b: &Value) -> Option<bool> {
        let order = match (a, b) {
            (Value::Float(a), Value::Float(b)) => return a.compare(op, *b),
            (Value::Int { value: a, .. }, Value::Int { value: b, .. }) => a.cmp(b),
            (Value::Text(a), Value::Text(b)) => a.as_bytes().cmp(b.as_bytes()),
            (Value::Char(a), Value::Char(b)) => a.cmp(b),
            (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
            _ => return None,
        };
        Some(match op {
            BinOp::Eq => order.is_eq(),
            BinOp::Ne => order.is_ne(),
            BinOp::Lt => order.is_lt(),
            BinOp::Le => order.is_le(),
            BinOp::Gt => order.is_gt(),
            BinOp::Ge => order.is_ge(),
            _ => return None,
        })
    }

    /// Whether `a == b`, with the steps for the work.
    fn are_equal(&mut self, a: &Value, b: &Value) -> Result<bool, Stop<'p>> {
        let most = self.steps_left().saturating_mul(16);
        let size = work(a, true, most);
        if size > most {
            return Err(self.too_much());
        }
        self.pay(size / 16)?;
        self.is_equal(a, b).ok_or(Stop::Unknown)
    }

    /// Whether `a == b`. `None` when the run does not know a part of them, or when
    /// the program has its own way to compare them.
    fn is_equal(&self, a: &Value, b: &Value) -> Option<bool> {
        let is_plain = |a: &str, b: &str| {
            // Two sets are equal when they have the same members, which are in a map.
            let is_same = base_of(a) == base_of(b) && base_of(a) != "Set";
            is_same && !self.program.has_own_equality(a)
        };
        match (a, b) {
            (Value::Int { value: a, .. }, Value::Int { value: b, .. }) => Some(a == b),
            (Value::Float(a), Value::Float(b)) => a.compare(BinOp::Eq, *b),
            (Value::Bool(a), Value::Bool(b)) => Some(a == b),
            (Value::Text(a), Value::Text(b)) => Some(a == b),
            (Value::Char(a), Value::Char(b)) => Some(a == b),
            (Value::Unit, Value::Unit) => Some(true),
            (Value::List { items: a, .. }, Value::List { items: b, .. }) => {
                if a.len() != b.len() {
                    return Some(false);
                }
                let mut is_equal = true;
                for (a, b) in a.as_slice().iter().zip(b.as_slice()) {
                    is_equal &= self.is_equal(a, b)?;
                }
                Some(is_equal)
            }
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
        Value::List { ty, .. } | Value::Map { ty, .. } => Type::Other(ty.clone()),
        Value::Bool(_) => Type::Bool,
        Value::Unit => Type::Unit,
        Value::Float(_)
        | Value::Text(_)
        | Value::Char(_)
        | Value::Function(_)
        | Value::Written(_)
        | Value::Any => Type::unknown(),
    }
}

/// A `Vec` of the type `ty` for each of `lists`.
pub(crate) fn items_of(ty: &DataName, lists: Vec<Vec<Value>>) -> Vec<Value> {
    let lists = lists.into_iter().map(|items| Value::List {
        ty: ty.clone(),
        items: Items::new(items),
    });
    lists.collect()
}

/// `Vec[element]`.
fn type_named_vec(element: &str) -> DataName {
    format!("Vec[{element}]").into()
}

/// The next integer or character. A loop asks for it only below its end.
fn next_value(value: &Value) -> Option<Value> {
    match value {
        Value::Int { value, kind } => {
            let next = value.checked_op(BinOp::Add, ExactInt::from(1u128))?;
            kind.contains(next).then_some(Value::Int {
                value: next,
                kind: *kind,
            })
        }
        // No character has a number from U+D800 to U+DFFF.
        Value::Char('\u{D7FF}') => Some(Value::Char('\u{E000}')),
        Value::Char(value) => char::from_u32(*value as u32 + 1).map(Value::Char),
        _ => None,
    }
}
