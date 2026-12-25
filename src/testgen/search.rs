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
use crate::contracts::solver::program::{Data, Type, TypeArgs, TypedProgram};
use crate::ir;
use crate::totality::{for_each_child, Child};

const MAX_RUNS: usize = 2_000;
/// The most expressions in one run and in all of them.
const MAX_STEPS: u32 = 20_000;
const MAX_STEPS_IN_ALL: u64 = 20_000_000;
/// From here on, a value that holds others of its own type ends.
const MAX_DEPTH: usize = 4;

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

pub(super) struct Search<'p, 'c> {
    program: &'c TypedProgram<'p>,
    subject: Subject<'p>,
    type_args: &'c TypeArgs,
    /// The names and the types of the arguments.
    params: Vec<(String, Type)>,
    seed: u64,
    /// The expressions and patterns in the body of the function.
    body: BTreeSet<ir::NodeId>,
    /// The expressions in the contract of the subject itself.
    contract: BTreeSet<ir::NodeId>,
    pub(super) tried: Vec<Tried<'p>>,
    /// The best arguments for each goal.
    pub(super) found: BTreeMap<Goal, usize>,
    /// The arguments as text, so that each list gets one run.
    known: BTreeMap<String, usize>,
    /// What to change next: first the lists that the function almost accepts, then
    /// those that showed something new, then those with few changes.
    open: BTreeSet<(usize, bool, usize, usize)>,
    steps: u64,
}

impl<'p, 'c> Search<'p, 'c> {
    pub(super) fn new(
        program: &'c TypedProgram<'p>,
        subject: Subject<'p>,
        params: Vec<(String, Type)>,
        type_args: &'c TypeArgs,
        seed: u64,
    ) -> Self {
        let mut body = BTreeSet::new();
        let mut contract = BTreeSet::new();
        let clauses = match subject {
            Subject::Function(func) => {
                nodes_of_block(&func.body, &mut body);
                [func.requires.as_ref(), func.ensures.as_ref()]
            }
            Subject::Struct(def) => [def.invariant.as_ref(), None],
        };
        for clause in clauses.into_iter().flatten() {
            nodes_of_expr(clause, &mut contract);
        }
        Self {
            program,
            subject,
            type_args,
            params,
            seed,
            body,
            contract,
            tried: Vec::new(),
            found: BTreeMap::new(),
            known: BTreeMap::new(),
            open: BTreeSet::new(),
            steps: 0,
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
        self.body.contains(&expr.node) || self.contract.contains(&expr.node)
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
        let are_different = are_different(&tried.args);
        if are_different {
            goals.insert(Goal::Different);
        }
        let (body, ensures) = observed.events.split_at(observed.ensures);
        for event in &body[observed.body.min(body.len())..] {
            // Other functions have edges of their own.
            match event {
                Event::Compared { node, .. } if self.body.contains(node) => {
                    goals.extend(edge(event, true));
                }
                Event::Took { node, way } if self.body.contains(node) => {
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
            Value::Int { value, kind } => {
                let whole = |value| Value::Int { value, kind: *kind };
                let moved = |by: i128| {
                    let new = value.checked_op(BinOp::Add, ExactInt::from(by));
                    new.filter(|new| kind.contains(*new))
                };
                let Some((step, next)) = [1, -1]
                    .into_iter()
                    .find_map(|step| Some((step, moved(step)?)))
                else {
                    return;
                };
                let next = self.attempt(with(whole(next)), changes);
                let after = differences(&self.tried[next].observed);
                for (place, (op, before)) in differences(&self.tried[index].observed) {
                    let Some(slope) = after.get(&place).and_then(|(_, it)| it.checked_sub(before))
                    else {
                        continue;
                    };
                    for wanted in edges(op) {
                        let missing = wanted.checked_sub(before).filter(|_| slope != 0);
                        let Some(missing) = missing.and_then(|it| it.checked_mul(step)) else {
                            continue;
                        };
                        let by = missing.div_euclid(slope);
                        let is_whole = missing.rem_euclid(slope) == 0;
                        let other = (!is_whole).then_some(by + slope.signum());
                        for by in [Some(by), other] {
                            if let Some(new) = by.filter(|by| *by != 0).and_then(moved) {
                                self.attempt(with(whole(new)), changes);
                            }
                        }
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

/// The differences between two numbers at which `op` changes its answer.
fn edges(op: BinOp) -> &'static [i128] {
    match op {
        BinOp::Ge | BinOp::Lt => &[0, -1],
        BinOp::Gt | BinOp::Le => &[0, 1],
        _ => &[-1, 0, 1],
    }
}

fn difference(left: ExactInt, right: ExactInt) -> Option<i128> {
    left.to_i128()?.checked_sub(right.to_i128()?)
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
    let difference = difference(*left, *right)?;
    edges(*op).contains(&difference).then_some(Goal::Edge {
        node: *node,
        op: binary_op_symbol(*op),
        difference,
        is_accepted,
    })
}

/// How far apart the sides of each comparison are, when the run gets there first.
fn differences(observed: &Observed) -> BTreeMap<(ir::NodeId, &'static str), (BinOp, i128)> {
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
            if let Some(difference) = difference(*left, *right) {
                let place = (*node, binary_op_symbol(*op));
                differences.entry(place).or_insert((*op, difference));
            }
        }
    }
    differences
}

fn nodes_of_block(block: &ir::Block, nodes: &mut BTreeSet<ir::NodeId>) {
    let statements = block.stmts.iter().filter_map(|stmt| match stmt {
        ir::Stmt::Let { expr, .. }
        | ir::Stmt::Assign { expr, .. }
        | ir::Stmt::Expr { expr, .. }
        | ir::Stmt::Assert { expr, .. } => Some(expr),
        ir::Stmt::Return { expr, .. } => expr.as_ref(),
    });
    for expr in statements.chain(block.tail.as_deref()) {
        nodes_of_expr(expr, nodes);
    }
}

fn nodes_of_expr(expr: &ir::Expr, nodes: &mut BTreeSet<ir::NodeId>) {
    nodes.insert(expr.node);
    if let ir::ExprKind::Match { arms, .. } = &expr.kind {
        for arm in arms {
            nodes_of_pattern(&arm.pattern, nodes);
        }
    }
    for_each_child(expr, &mut |child| match child {
        Child::Expr(expr) => nodes_of_expr(expr, nodes),
        Child::Block(block) => nodes_of_block(block, nodes),
    });
}

fn nodes_of_pattern(pattern: &ir::Pattern, nodes: &mut BTreeSet<ir::NodeId>) {
    nodes.insert(pattern.node);
    match &pattern.kind {
        ir::PatternKind::Binding { pattern, .. } => nodes_of_pattern(pattern, nodes),
        ir::PatternKind::Or { patterns } => {
            for pattern in patterns {
                nodes_of_pattern(pattern, nodes);
            }
        }
        ir::PatternKind::Variant { args, .. } => {
            for arg in args {
                nodes_of_pattern(arg, nodes);
            }
        }
        ir::PatternKind::Struct { fields, .. } => {
            for field in fields {
                nodes_of_pattern(&field.pattern, nodes);
            }
        }
        _ => {}
    }
}

/// Whether there are numbers in `args`, all different and none of them 0.
fn are_different(args: &[Value]) -> bool {
    let places = places(args);
    let numbers = places.iter().filter_map(|path| match part(args, path) {
        Value::Int { value, .. } => value.to_i128(),
        _ => None,
    });
    let numbers = numbers.collect::<Vec<_>>();
    let different = numbers
        .iter()
        .filter(|it| **it != 0)
        .collect::<BTreeSet<_>>();
    !numbers.is_empty() && different.len() == numbers.len()
}

/// The paths of the numbers, `Bool`s and enums in `args`.
fn places(args: &[Value]) -> Vec<Vec<usize>> {
    fn add(value: &Value, path: &mut Vec<usize>, places: &mut Vec<Vec<usize>>) {
        match value {
            Value::Int { .. } | Value::Bool(_) => places.push(path.clone()),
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
            Value::Unit | Value::Written(_) | Value::Any => {}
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
        Type::Other(name) => written(name, seed, label).ok_or_else(|| name.to_string()),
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
fn written(ty: &str, seed: u64, label: &str) -> Option<Value> {
    let text = match ty {
        "String" => {
            let number = super::seeded_index(seed, label, 97);
            let name = label.rsplit('.').next().unwrap_or(label);
            format!("\"{}-{number}\"", super::sanitize_identifier(name))
        }
        "Float" | "Float32" | "Float64" => format!("{}.0", super::seeded_small_int(seed, label)),
        "Char" => "'a'".to_string(),
        ty if ty.starts_with("Vec[") => "[]".to_string(),
        _ => return None,
    };
    Some(Value::Written(text))
}
