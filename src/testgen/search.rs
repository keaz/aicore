//! Looks for arguments at the edges of a function: where a comparison changes its
//! answer, and for each way of a `match`.
//!
//! A run of the compiler ([`observe_call`]) tells what the function does with given
//! arguments. The search starts with one list of arguments and changes one number,
//! `Bool` or variant at a time. Two runs tell how the difference between the sides of
//! a comparison follows a number, and so the value of the number at the edge. It is
//! finished when there is nothing new to try, or after a fixed number of runs.

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{BinOp, IntPatternValue as ExactInt};
use crate::const_eval::binary_op_symbol;
use crate::contracts::solver::evaluate::{
    observe_call, observe_struct, Answer, Answered, Event, Observed, Value,
};
use crate::contracts::solver::floats::Float;
use crate::contracts::solver::program::{Data, Type, TypeArgs, TypedProgram};
use crate::ir;
use crate::totality::{for_each_child, Child};

const MAX_RUNS: usize = 2_000;
/// The most expressions in one run and in all of them.
pub(super) const MAX_STEPS: u32 = 20_000;
const MAX_STEPS_IN_ALL: u64 = 20_000_000;
/// The most bytes in a text.
const MAX_TEXT: usize = 300;
/// From here on, a value that holds others of its own type ends.
const MAX_DEPTH: usize = 4;

/// Where the search looks for another answer of a comparison with a float.
const FAR_FLOATS: [f64; 7] = [0.0, 1.0, -1.0, 1e6, -1e6, 1e18, -1e18];
/// How often it does that for one comparison and one part of the arguments.
const MAX_FAR_LOOKS: usize = 3;
/// The runs on the way to an edge show little, so the search changes them last.
const CHANGES_ON_THE_WAY: usize = 10;

/// What the arguments are for.
pub(super) enum Subject<'p> {
    Function(&'p ir::Function),
    /// The one argument is a value of this struct, and its invariant is the condition.
    Struct(&'p ir::StructDef),
}

/// Something that arguments can show. The order is the one of the tests.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Goal {
    /// The left side of a comparison is so much more than the right one.
    Edge {
        node: ir::NodeId,
        op: &'static str,
        difference: i128,
        is_accepted: bool,
    },
    /// The function takes this way, and the numbers in the arguments differ from each
    /// other and from 0. At the edges, two values are often equal, and a mistake that
    /// mixes them up has no effect there.
    DifferentWay { node: ir::NodeId, way: usize },
    /// The function takes this way of an `if` or a `match`.
    Way { node: ir::NodeId, way: usize },
    /// The argument with the number `param` is this variant.
    Variant { param: usize, variant: usize },
    /// The condition with this number is false.
    Refused(usize),
    /// The function accepts the arguments, and their numbers differ in the same way.
    Different,
    /// The function accepts the arguments.
    Accepted,
}

/// A list of arguments with its run.
pub(super) struct Tried<'p> {
    pub(super) args: Vec<Value>,
    pub(super) observed: Observed<'p>,
    pub(super) goals: BTreeSet<Goal>,
    /// How many conditions are not true.
    pub(super) refusals: usize,
    /// How many changes lead here.
    changes: usize,
}

impl Tried<'_> {
    pub(super) fn is_accepted(&self) -> bool {
        self.refusals == 0 && self.can_be_made()
    }

    /// Whether the program can make the arguments.
    pub(super) fn can_be_made(&self) -> bool {
        all_true(&self.observed.invariants)
    }
}

fn all_true(answers: &[Answered]) -> bool {
    answers.iter().all(|it| it.answer == Answer::Yes)
}

/// What the search needs of a piece of the program.
#[derive(Default)]
struct Parts {
    /// The expressions and patterns.
    nodes: BTreeSet<ir::NodeId>,
    /// The texts that something is compared with.
    texts: BTreeSet<String>,
}

pub(super) struct Search<'p, 'c> {
    program: &'c TypedProgram<'p>,
    subject: Subject<'p>,
    type_args: &'c TypeArgs,
    /// The names and the types of the arguments.
    params: Vec<(String, Type)>,
    seed: u64,
    /// The body of the function.
    body: Parts,
    /// The contract of the subject itself.
    contract: Parts,
    /// The types of the conditions of newtypes and refinement types, by the expressions
    /// in them.
    conditions: BTreeMap<ir::NodeId, &'p ir::StructDef>,
    pub(super) tried: Vec<Tried<'p>>,
    /// The best arguments for each goal.
    pub(super) found: BTreeMap<Goal, usize>,
    /// The arguments as text, so that each list gets one run.
    known: BTreeMap<String, usize>,
    /// What to change next: first the lists that the function almost accepts, then
    /// those that showed something new, then those with few changes.
    open: BTreeSet<(usize, bool, usize, usize)>,
    steps: u64,
    /// How often [`Self::close_in`] looked at a comparison.
    far_looks: BTreeMap<(ir::NodeId, Vec<usize>), usize>,
}

impl<'p, 'c> Search<'p, 'c> {
    pub(super) fn new(
        program: &'c TypedProgram<'p>,
        subject: Subject<'p>,
        params: Vec<(String, Type)>,
        type_args: &'c TypeArgs,
        seed: u64,
    ) -> Self {
        let mut body = Parts::default();
        let mut contract = Parts::default();
        let clauses = match subject {
            Subject::Function(func) => {
                parts_of_block(&func.body, &mut body);
                [func.requires.as_ref(), func.ensures.as_ref()]
            }
            Subject::Struct(def) => [def.invariant.as_ref(), None],
        };
        for clause in clauses.into_iter().flatten() {
            parts_of_expr(clause, &mut contract);
        }
        let mut conditions = BTreeMap::new();
        for (def, condition) in program.conditions() {
            let mut parts = Parts::default();
            parts_of_expr(condition, &mut parts);
            conditions.extend(parts.nodes.into_iter().map(|node| (node, def)));
        }
        Self {
            program,
            subject,
            type_args,
            params,
            seed,
            body,
            contract,
            conditions,
            tried: Vec::new(),
            found: BTreeMap::new(),
            known: BTreeMap::new(),
            open: BTreeSet::new(),
            steps: 0,
            far_looks: BTreeMap::new(),
        }
    }

    /// Looks for arguments for all goals. The error is the name of a type that the
    /// search has no value for.
    pub(super) fn run(&mut self) -> Result<(), String> {
        let params = self.params.iter();
        let start = params.map(|(name, ty)| start(self.program, ty, self.seed, name, 0));
        let start = start.collect::<Result<Vec<_>, _>>()?;
        self.attempt(start, 0);
        while let Some((_, _, changes, index)) = self.open.pop_first() {
            for path in places(&self.tried[index].args) {
                self.change(index, &path, changes + 1);
                if self.tried.len() >= MAX_RUNS || self.steps >= MAX_STEPS_IN_ALL {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// Whether the target itself has `expr`, and not a function that it calls.
    pub(super) fn is_in_target(&self, expr: &ir::Expr) -> bool {
        self.body.nodes.contains(&expr.node) || self.contract.nodes.contains(&expr.node)
    }

    /// The newtype or refinement type whose condition has `expr`.
    pub(super) fn type_with_condition(&self, expr: &ir::Expr) -> Option<&'p ir::StructDef> {
        self.conditions.get(&expr.node).copied()
    }

    /// `args` with a value for each part that is not known.
    pub(super) fn completed(&self, args: Vec<Value>) -> Vec<Value> {
        let args = args.into_iter().zip(&self.params);
        args.map(|(value, (name, ty))| completed(self.program, value, ty, self.seed, name))
            .collect()
    }

    /// Runs with `args`, when no run had them. The result is the number of the run.
    pub(super) fn attempt(&mut self, args: Vec<Value>, changes: usize) -> usize {
        let text = args.iter().filter_map(Value::text).collect::<Vec<_>>();
        let text = text.join(", ");
        if let Some(index) = self.known.get(&text) {
            return *index;
        }
        let observed = match (&self.subject, args.as_slice()) {
            (Subject::Function(func), args) => {
                observe_call(self.program, func, self.type_args, args, MAX_STEPS)
            }
            (Subject::Struct(_), args) => observe_struct(self.program, &args[0], MAX_STEPS),
        };
        self.steps += u64::from(observed.steps);
        let is_true = |it: &&Answered| it.answer == Answer::Yes;
        let clauses = observed.invariants.iter().chain(&observed.conditions);
        let unmet = clauses.filter(|it| !is_true(it)).count();
        let refusals = observed.conditions.iter().filter(|it| !is_true(it));
        let mut tried = Tried {
            refusals: refusals.count(),
            goals: BTreeSet::new(),
            args,
            observed,
            changes,
        };
        tried.goals = self.goals(&tried);
        let index = self.tried.len();
        let mut is_new = false;
        for goal in &tried.goals {
            is_new |= !self.found.contains_key(goal);
            let best = self.found.entry(goal.clone()).or_insert(index);
            if self
                .tried
                .get(*best)
                .is_some_and(|best| tried.refusals < best.refusals)
            {
                *best = index;
            }
        }
        self.known.insert(text, index);
        self.open.insert((unmet, !is_new, tried.changes, index));
        self.tried.push(tried);
        index
    }

    /// What the arguments of a run show.
    fn goals(&self, tried: &Tried<'p>) -> BTreeSet<Goal> {
        let mut goals = BTreeSet::new();
        let observed = &tried.observed;
        if !tried.can_be_made() {
            return goals;
        }
        for (index, condition) in observed.conditions.iter().enumerate() {
            let is_refused = condition.answer == Answer::No;
            if is_refused {
                goals.insert(Goal::Refused(index));
            }
            if is_refused || tried.is_accepted() {
                let events = &observed.events[condition.events.clone()];
                goals.extend(events.iter().filter_map(|it| edge(it, !is_refused)));
            }
        }
        if !tried.is_accepted() {
            return goals;
        }
        goals.insert(Goal::Accepted);
        if let Subject::Function(_) = self.subject {
            // The first and the last value that a type allows.
            let of_types = observed.invariants.iter();
            let of_types = of_types.filter(|it| self.type_with_condition(it.clause).is_some());
            let events = of_types.flat_map(|it| &observed.events[it.events.clone()]);
            goals.extend(events.filter_map(|it| edge(it, true)));
        }
        let are_different = are_different(&tried.args);
        if are_different {
            goals.insert(Goal::Different);
        }
        let (body, ensures) = observed.events.split_at(observed.ensures);
        for event in &body[observed.body.min(body.len())..] {
            // Other functions have edges of their own.
            match event {
                Event::Compared { node, .. } if self.body.nodes.contains(node) => {
                    goals.extend(edge(event, true));
                }
                Event::Took { node, way } if self.body.nodes.contains(node) => {
                    let (node, way) = (*node, *way);
                    goals.insert(Goal::Way { node, way });
                    if are_different {
                        goals.insert(Goal::DifferentWay { node, way });
                    }
                }
                _ => {}
            }
        }
        goals.extend(ensures.iter().filter_map(|it| edge(it, true)));
        for (param, arg) in tried.args.iter().enumerate() {
            if let Value::Enum { variant, .. } = arg {
                let variant = *variant;
                goals.insert(Goal::Variant { param, variant });
            }
        }
        goals
    }

    /// Changes the part at `path` of the arguments with the number `index`.
    fn change(&mut self, index: usize, path: &[usize], changes: usize) {
        let args = self.tried[index].args.clone();
        let with = |value: Value| {
            let mut args = args.clone();
            *part_mut(&mut args, path) = value;
            args
        };
        match part(&args, path) {
            value @ (Value::Int { .. } | Value::Float(_) | Value::Text(_)) => {
                let mut next = None;
                for step in [1i128, -1].map(ExactInt::from) {
                    if let Some(new) = moved(value, step) {
                        let index = self.attempt(with(new), changes);
                        next = next.or(Some((step, index)));
                    }
                }
                let Some((step, next)) = next else {
                    return;
                };
                let after = differences(&self.tried[next].observed);
                for (place, (op, before)) in differences(&self.tried[index].observed) {
                    let after = after.get(&place);
                    let Some(slope) = after.and_then(|(_, after)| difference(*after, before))
                    else {
                        continue;
                    };
                    for wanted in edges(op) {
                        let missing = difference(ExactInt::from(*wanted), before);
                        let missing = missing.and_then(|it| it.checked_op(BinOp::Mul, step));
                        let ways = missing.map(|missing| quotients(missing, slope));
                        for by in ways.into_iter().flatten().flatten() {
                            if let Some(new) = moved(value, by) {
                                self.attempt(with(new), changes);
                            }
                        }
                    }
                }
                if let Value::Float(value) = value {
                    self.close_in(*value, index, path, changes);
                }
                if let Value::Text(_) = value {
                    let texts = self.body.texts.union(&self.contract.texts);
                    for text in texts.cloned().collect::<Vec<_>>() {
                        self.attempt(with(Value::Text(text)), changes);
                    }
                }
            }
            Value::Bool(value) => {
                self.attempt(with(Value::Bool(!value)), changes);
            }
            Value::Enum { ty, variant, .. } => {
                let Data::Enum(variants) = self.program.data(ty) else {
                    return;
                };
                for other in 0..variants.len() {
                    let label = format!("{path:?}");
                    let new = variant_of(self.program, ty, other, self.seed, &label, path.len());
                    if let Some(new) = new.ok().filter(|_| other != *variant) {
                        self.attempt(with(new), changes);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Search<'_, '_> {
    /// Looks for the edges of the comparisons that no run is at. A sum that is rounded
    /// does not follow its parts step by step, so two runs do not tell where an edge is.
    /// This halves the way between two floats that give a comparison different answers.
    fn close_in(&mut self, start: Float, index: usize, path: &[usize], changes: usize) {
        let args = self.tried[index].args.clone();
        for place in differences(&self.tried[index].observed).into_keys() {
            let is_edge = |goal: &Goal| matches!(goal, Goal::Edge { node, .. } if *node == place.0);
            let looks = self.far_looks.entry((place.0, path.to_vec())).or_insert(0);
            if *looks == MAX_FAR_LOOKS || self.found.keys().any(is_edge) {
                continue;
            }
            *looks += 1;
            let is_more = |search: &mut Self, value: Float| {
                let mut args = args.clone();
                *part_mut(&mut args, path) = Value::Float(value);
                let index = search.attempt(args, changes + CHANGES_ON_THE_WAY);
                let (op, difference) = *differences(&search.tried[index].observed).get(&place)?;
                Some(match op {
                    BinOp::Ge | BinOp::Lt => !difference.is_negative(),
                    _ => !difference.is_negative() && difference.magnitude() != 0,
                })
            };
            let Some(first) = is_more(self, start) else {
                continue;
            };
            for far in FAR_FLOATS.map(|far| start.with_value(far)) {
                if is_more(self, far) != Some(!first) {
                    continue;
                }
                let (mut near, mut far) = (start, far);
                while let Some(middle) = near.between(far).filter(|it| *it != near) {
                    match is_more(self, middle) {
                        Some(answer) if answer == first => near = middle,
                        Some(_) => far = middle,
                        None => break,
                    }
                }
                break;
            }
        }
    }
}

/// A number that is `by` more than `value`, or a text that is `by` bytes longer.
fn moved(value: &Value, by: ExactInt) -> Option<Value> {
    match value {
        Value::Int { value, kind } => {
            let new = value.checked_op(BinOp::Add, by);
            let value = new.filter(|new| kind.contains(*new))?;
            Some(Value::Int { value, kind: *kind })
        }
        Value::Float(value) => value.moved(by).map(Value::Float),
        Value::Text(text) => {
            let length = i128::try_from(text.len())
                .ok()?
                .checked_add(by.to_i128()?)?;
            let length = usize::try_from(length).ok().filter(|it| *it <= MAX_TEXT)?;
            Some(Value::Text(match text.get(..length) {
                Some(start) => start.to_string(),
                None if length < text.len() => return None,
                None => format!("{text}{}", "a".repeat(length - text.len())),
            }))
        }
        _ => None,
    }
}

/// The differences between two numbers at which `op` changes its answer.
fn edges(op: BinOp) -> &'static [i128] {
    match op {
        BinOp::Ge | BinOp::Lt => &[0, -1],
        BinOp::Gt | BinOp::Le => &[0, 1],
        _ => &[-1, 0, 1],
    }
}

fn difference(left: ExactInt, right: ExactInt) -> Option<ExactInt> {
    left.checked_op(BinOp::Sub, right)
}

/// `a / b` when it is whole, else the whole numbers on both sides of it. Without 0.
fn quotients(a: ExactInt, b: ExactInt) -> [Option<ExactInt>; 2] {
    let near = a.checked_op(BinOp::Div, b);
    let rest = a.checked_op(BinOp::Mod, b);
    let away = ExactInt::new(a.is_negative() != b.is_negative(), 1);
    let is_whole = rest.is_none_or(|rest| rest.magnitude() == 0);
    let far = near.filter(|_| !is_whole);
    let far = far.and_then(|near| near.checked_op(BinOp::Add, away));
    [near.filter(|near| near.magnitude() != 0), far]
}

/// The goal of a comparison whose sides are at the edge.
pub(super) fn edge(event: &Event, is_accepted: bool) -> Option<Goal> {
    let Event::Compared {
        node,
        op,
        left,
        right,
        ..
    } = event
    else {
        return None;
    };
    let difference = left.difference(*right)?.to_i128()?;
    edges(*op).contains(&difference).then_some(Goal::Edge {
        node: *node,
        op: binary_op_symbol(*op),
        difference,
        is_accepted,
    })
}

/// How far apart the sides of each comparison are, when the run gets there first.
fn differences(observed: &Observed) -> BTreeMap<(ir::NodeId, &'static str), (BinOp, ExactInt)> {
    let mut differences = BTreeMap::new();
    for event in &observed.events {
        if let Event::Compared {
            node,
            op,
            left,
            right,
            ..
        } = event
        {
            if let Some(difference) = left.difference(*right) {
                let place = (*node, binary_op_symbol(*op));
                differences.entry(place).or_insert((*op, difference));
            }
        }
    }
    differences
}

fn parts_of_block(block: &ir::Block, parts: &mut Parts) {
    let statements = block.stmts.iter().filter_map(|stmt| match stmt {
        ir::Stmt::Let { expr, .. }
        | ir::Stmt::Assign { expr, .. }
        | ir::Stmt::Expr { expr, .. }
        | ir::Stmt::Assert { expr, .. } => Some(expr),
        ir::Stmt::Return { expr, .. } => expr.as_ref(),
    });
    for expr in statements.chain(block.tail.as_deref()) {
        parts_of_expr(expr, parts);
    }
}

fn parts_of_expr(expr: &ir::Expr, parts: &mut Parts) {
    parts.nodes.insert(expr.node);
    match &expr.kind {
        ir::ExprKind::Match { arms, .. } => {
            for arm in arms {
                parts_of_pattern(&arm.pattern, parts);
            }
        }
        ir::ExprKind::Binary {
            op: BinOp::Eq | BinOp::Ne,
            lhs,
            rhs,
        } => {
            for side in [lhs, rhs] {
                if let ir::ExprKind::String(text) = &side.kind {
                    parts.texts.insert(text.clone());
                }
            }
        }
        _ => {}
    }
    for_each_child(expr, &mut |child| match child {
        Child::Expr(expr) => parts_of_expr(expr, parts),
        Child::Block(block) => parts_of_block(block, parts),
    });
}

fn parts_of_pattern(pattern: &ir::Pattern, parts: &mut Parts) {
    parts.nodes.insert(pattern.node);
    match &pattern.kind {
        ir::PatternKind::String(text) => {
            parts.texts.insert(text.clone());
        }
        ir::PatternKind::Binding { pattern, .. } => parts_of_pattern(pattern, parts),
        ir::PatternKind::Or { patterns } => {
            for pattern in patterns {
                parts_of_pattern(pattern, parts);
            }
        }
        ir::PatternKind::Variant { args, .. } => {
            for arg in args {
                parts_of_pattern(arg, parts);
            }
        }
        ir::PatternKind::Struct { fields, .. } => {
            for field in fields {
                parts_of_pattern(&field.pattern, parts);
            }
        }
        _ => {}
    }
}

/// Whether there are numbers in `args`, all different and none of them 0.
fn are_different(args: &[Value]) -> bool {
    let places = places(args);
    let numbers = places.iter().filter_map(|path| match part(args, path) {
        Value::Int { value, .. } => Some((value.magnitude() == 0, value.to_string())),
        // The text of -0.0 differs from that of 0.0.
        Value::Float(value) => Some((value.is_zero(), value.to_string())),
        _ => None,
    });
    let numbers = numbers.collect::<Vec<_>>();
    let has_zero = numbers.iter().any(|(is_zero, _)| *is_zero);
    let different = numbers.iter().collect::<BTreeSet<_>>();
    !numbers.is_empty() && !has_zero && different.len() == numbers.len()
}

/// The paths of the numbers, `Bool`s, texts and enums in `args`.
fn places(args: &[Value]) -> Vec<Vec<usize>> {
    fn add(value: &Value, path: &mut Vec<usize>, places: &mut Vec<Vec<usize>>) {
        match value {
            Value::Int { .. } | Value::Float(_) | Value::Bool(_) | Value::Text(_) => {
                places.push(path.clone())
            }
            Value::Struct { fields, .. } => {
                for (index, (_, field)) in fields.iter().enumerate() {
                    path.push(index);
                    add(field, path, places);
                    path.pop();
                }
            }
            Value::Enum { payload, .. } => {
                places.push(path.clone());
                if let Some(payload) = payload {
                    path.push(0);
                    add(payload, path, places);
                    path.pop();
                }
            }
            Value::Char(_)
            | Value::Unit
            | Value::List { .. }
            | Value::Map { .. }
            | Value::Function(_)
            | Value::Written(_)
            | Value::Any => {}
        }
    }
    let mut places = Vec::new();
    for (index, arg) in args.iter().enumerate() {
        add(arg, &mut vec![index], &mut places);
    }
    places
}

fn part<'v>(args: &'v [Value], path: &[usize]) -> &'v Value {
    let mut value = &args[path[0]];
    for step in &path[1..] {
        value = match value {
            Value::Struct { fields, .. } => &fields[*step].1,
            Value::Enum {
                payload: Some(payload),
                ..
            } => payload,
            other => other,
        };
    }
    value
}

fn part_mut<'v>(args: &'v mut [Value], path: &[usize]) -> &'v mut Value {
    let mut value = &mut args[path[0]];
    for step in &path[1..] {
        value = match value {
            Value::Struct { fields, .. } => &mut fields[*step].1,
            Value::Enum {
                payload: Some(payload),
                ..
            } => payload,
            other => other,
        };
    }
    value
}

/// `value` with a small value for each part that is not known.
fn completed(program: &TypedProgram, value: Value, ty: &Type, seed: u64, label: &str) -> Value {
    match (value, ty) {
        (Value::Any, ty) => start(program, ty, seed, label, 0).unwrap_or(Value::Any),
        (Value::Struct { ty: name, fields }, Type::Data(data)) => {
            let Data::Struct { fields: types, .. } = program.data(data) else {
                return Value::Any;
            };
            let fields = fields
                .into_iter()
                .zip(types)
                .map(|((field, value), (_, ty))| {
                    let label = format!("{label}.{field}");
                    (field, completed(program, value, &ty, seed, &label))
                });
            Value::Struct {
                ty: name,
                fields: fields.collect(),
            }
        }
        (
            Value::Enum {
                ty: name,
                name: variant_name,
                variant,
                payload,
            },
            Type::Data(data),
        ) => {
            let Data::Enum(variants) = program.data(data) else {
                return Value::Any;
            };
            let ty = variants.get(variant).and_then(|(_, ty)| ty.as_ref());
            let payload = payload.map(|payload| match ty {
                Some(ty) => Box::new(completed(program, *payload, ty, seed, label)),
                None => payload,
            });
            Value::Enum {
                ty: name,
                name: variant_name,
                variant,
                payload,
            }
        }
        (value, _) => value,
    }
}

/// A small value of the type `ty`. The error is the name of a type without one.
pub(super) fn start(
    program: &TypedProgram,
    ty: &Type,
    seed: u64,
    label: &str,
    depth: usize,
) -> Result<Value, String> {
    match ty {
        Type::Int(kind) => Ok(Value::Int {
            value: ExactInt::from(i128::from(super::seeded_small_int(seed, label))),
            kind: *kind,
        }),
        Type::Bool => Ok(Value::Bool(super::seeded_index(seed, label, 2) == 0)),
        Type::Unit => Ok(Value::Unit),
        Type::Never => Err("!".to_string()),
        Type::Other(name) if &**name == "String" => {
            let number = super::seeded_index(seed, label, 97);
            let name = label.rsplit('.').next().unwrap_or(label);
            let name = super::sanitize_identifier(name);
            Ok(Value::Text(format!("{name}-{number}")))
        }
        Type::Other(name) => match Float::width_of(name) {
            Some(width) => {
                let value = super::seeded_small_int(seed, label) as f64;
                Ok(Value::Float(Float::new(value, width)))
            }
            None => written(name).ok_or_else(|| name.to_string()),
        },
        Type::Data(name) if depth > 4 * MAX_DEPTH => Err(name.to_string()),
        Type::Data(name) => match program.data(name) {
            Data::Struct { fields, .. } => {
                let fields = fields.into_iter().map(|(field, ty)| {
                    let label = format!("{label}.{field}");
                    let value = start(program, &ty, seed, &label, depth + 1)?;
                    Ok((field, value))
                });
                Ok(Value::Struct {
                    ty: name.clone(),
                    fields: fields.collect::<Result<_, String>>()?,
                })
            }
            Data::Enum(variants) => {
                let is_plain = |(_, payload): &(&str, Option<Type>)| payload.is_none();
                let plain = variants.iter().position(is_plain);
                let seeded = super::seeded_index(seed, label, variants.len());
                let variant = plain.filter(|_| depth >= MAX_DEPTH).unwrap_or(seeded);
                variant_of(program, name, variant, seed, label, depth)
            }
        },
    }
}

/// The variant with this number of the enum `ty`, with a small value inside.
pub(super) fn variant_of(
    program: &TypedProgram,
    ty: &str,
    variant: usize,
    seed: u64,
    label: &str,
    depth: usize,
) -> Result<Value, String> {
    let Data::Enum(variants) = program.data(ty) else {
        return Err(ty.to_string());
    };
    let (name, payload) = variants.get(variant).ok_or_else(|| ty.to_string())?;
    let label = format!("{label}.{name}");
    let payload = payload.as_ref();
    let payload = payload.map(|ty| start(program, ty, seed, &label, depth + 1));
    Ok(Value::Enum {
        ty: ty.into(),
        name: name.to_string(),
        variant,
        payload: payload.transpose()?.map(Box::new),
    })
}

/// A value of a type that the run does not know.
fn written(ty: &str) -> Option<Value> {
    let text = match ty {
        "Char" => "'a'".to_string(),
        ty if ty.starts_with("Vec[") => "[]".to_string(),
        _ => return None,
    };
    Some(Value::Written(text))
}
