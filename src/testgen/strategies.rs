//! What each strategy tests.

use std::collections::BTreeMap;

use anyhow::{anyhow, bail};

use super::render::{short, value_text, Arguments, Home, Test, RECEIVER};
use super::search::{edge, variant_of, Goal, Search, Subject, Tried, MAX_STEPS};
use super::target::Target;
use super::TestgenStrategy;
use crate::ast::StructShape;
use crate::contracts::calls::each_place;
use crate::contracts::solver::evaluate::{is_part_of, Answer, End, Event, Value};
use crate::contracts::solver::program::{Data, Type, TypeArgs, TypedProgram};
use crate::contracts::solver::{self, list, Verdict};
use crate::contracts::text;
use crate::driver::FrontendOutput;
use crate::ir;
use crate::totality::{for_each_child, Child};
use crate::type_names::written;

/// The word for the only property of a target.
pub(super) const PROPERTY_NAME: &str = "accepted";

/// The most tests for a target.
const MAX_TESTS: usize = 32;

/// The tests for a target, for each place where they can stand.
pub(super) struct Suite<'t> {
    pub(super) tests: Box<dyn Fn(Home) -> Vec<Test> + 't>,
    /// All arguments in the tests.
    pub(super) values: Vec<Value>,
    /// The names and the declarations of types for the tests.
    pub(super) declarations: Vec<(String, String)>,
    /// The structs and enums that the tests name, besides those of the values.
    pub(super) type_names: Vec<String>,
    pub(super) notes: Vec<String>,
}

impl Suite<'_> {
    /// The text of the declarations.
    pub(super) fn declared(&self) -> String {
        let declarations = self.declarations.iter();
        let declarations = declarations.map(|(_, text)| format!("{text}\n\n"));
        declarations.collect()
    }
}

/// An `if`, a loop, a comparison or a `match` in the body of the target.
enum Branch<'p> {
    /// The condition of an `if`, or a comparison.
    If(&'p ir::Expr),
    Loop(&'p ir::Expr),
    Match(&'p [ir::MatchArm]),
}

/// Arguments for a test, and why the test is there.
struct Case {
    index: usize,
    comment: String,
    name: String,
}

/// The tests that call the function `func`: at the edges of its comparisons, or for
/// each way of its `match` expressions.
pub(super) fn function_suite<'t>(
    target: &'t Target<'t>,
    func: &'t ir::Function,
    strategy: TestgenStrategy,
    use_solver: bool,
) -> anyhow::Result<Suite<'t>> {
    let mut search = search(target, func)?;
    let mut examples = Vec::new();
    if use_solver {
        for args in solver_examples(target, func)? {
            examples.push(search.attempt(search.completed(args), 0));
        }
    }
    let mut branches = BTreeMap::new();
    branches_of_block(&func.body, &mut branches);
    let is_wanted = |goal: &Goal| match (strategy, goal) {
        (TestgenStrategy::Boundary, Goal::Way { node, .. } | Goal::DifferentWay { node, .. }) => {
            matches!(branches.get(node), Some(Branch::If(it) | Branch::Loop(it)) if is_written(target, it))
        }
        (TestgenStrategy::Boundary, Goal::Variant { .. }) => false,
        (TestgenStrategy::Boundary, _) => true,
        (_, Goal::Way { node, .. } | Goal::DifferentWay { node, .. }) => {
            matches!(branches.get(node), Some(Branch::Match(_)))
        }
        (_, goal) => matches!(goal, Goal::Variant { .. }),
    };
    let mut notes = condition_notes(target, &search);
    if strategy == TestgenStrategy::ExhaustiveMatch {
        notes.extend(unreached_arms(target, &search, &branches));
    }
    let (chosen, is_cut) = chosen(&search, is_wanted, &examples);
    let mut cases = Vec::new();
    let mut counts = BTreeMap::new();
    let mut is_unknown = false;
    for (index, goal) in chosen {
        let tried = &search.tried[index];
        let kind = match (&tried.observed.end, tried.is_accepted()) {
            (Some(End::Panicked), _) => "panics",
            (_, true) => "accepts",
            (_, false) => "rejects",
        };
        is_unknown |= matches!(tried.observed.end, Some(End::Unknown));
        let count = counts.entry(kind).or_insert(0);
        *count += 1;
        cases.push(Case {
            index,
            comment: comment(target, func, &search, tried, goal.as_ref(), &branches),
            name: format!("{kind}_{count}"),
        });
    }
    if cases.is_empty() {
        let name = &func.name;
        match notes.as_slice() {
            [] => bail!("`{name}` has no `match` and no parameter of an enum type"),
            notes => bail!("there is no test for `{name}`: {}", notes.join("; ")),
        }
    }
    if is_cut {
        notes.push(format!(
            "there are more cases; these are the first {MAX_TESTS}"
        ));
    }
    if is_unknown {
        notes.push(format!(
            "`liyana testgen` cannot run all of `{}` itself, so it does not know whether the \
             tests that call it pass",
            func.name
        ));
    }
    notes.extend(no_ensures_note(func));
    for case in &cases {
        let word = strategy.test_word();
        let test = format!("test_{}_{word}_{}", target.label, case.name);
        let tried = &search.tried[case.index];
        notes.extend(match &tried.observed.end {
            Some(End::Panicked) => Some(format!(
                "`{test}` expects a panic: `{}` accepts {} and panics. When nobody should \
                 call it so, exclude the arguments with a `requires` clause",
                func.name,
                arguments(func, tried),
            )),
            _ => end_note(target, func, &search, tried, &format!("`{test}` fails now")),
        });
    }
    let values = cases.iter().flat_map(|case| &search.tried[case.index].args);
    let values = values.cloned().collect();
    let tests = move |home| {
        let tests = cases.iter().map(|case| {
            let tried = &search.tried[case.index];
            let expects_panic =
                !tried.is_accepted() || matches!(tried.observed.end, Some(End::Panicked));
            Test {
                comment: case.comment.clone(),
                name: case.name.clone(),
                expects_panic,
                lines: target.call(func, &Arguments::Values(&tried.args), home, !expects_panic),
                ..Test::default()
            }
        });
        tests.collect()
    };
    Ok(Suite {
        tests: Box::new(tests),
        values,
        declarations: Vec::new(),
        type_names: Vec::new(),
        notes,
    })
}

/// Arguments that `func` accepts, for a program that calls it once.
pub(super) fn accepted_call<'t>(
    target: &'t Target<'t>,
    func: &'t ir::Function,
) -> anyhow::Result<(Vec<Value>, Vec<String>)> {
    let search = search(target, func)?;
    let mut notes = condition_notes(target, &search);
    let Some(index) = search.found.get(&Goal::Accepted) else {
        bail!("there is no test for `{}`: {}", func.name, notes.join("; "));
    };
    let tried = &search.tried[*index];
    match tried.observed.end {
        Some(End::Panicked | End::Broken(_)) => notes.push(format!(
            "the `run-pass` fixture fails now, because `{}` panics for {}",
            func.name,
            arguments(func, tried)
        )),
        Some(End::TooLong) => {
            notes.push(long_note("the `run-pass` fixture", func, tried));
        }
        _ => {}
    }
    Ok((tried.args.clone(), notes))
}

/// What a reader should know about the tests of `func` when it promises nothing.
pub(super) fn no_ensures_note(func: &ir::Function) -> Option<String> {
    let name = &func.name;
    func.ensures.is_none().then(|| {
        format!(
            "`{name}` has no `ensures` clause, so the tests with accepted arguments fail only \
             when it panics"
        )
    })
}

/// An error when no test function can call `func`.
pub(super) fn check_can_be_called(func: &ir::Function) -> anyhow::Result<()> {
    let name = &func.name;
    if func.is_extern || func.is_intrinsic {
        bail!("`{name}` has no body in this program");
    }
    if func.is_async || func.is_unsafe {
        bail!("`{name}` is `async` or `unsafe`, and a test function cannot call it");
    }
    Ok(())
}

pub(super) fn search<'t>(
    target: &'t Target<'t>,
    func: &'t ir::Function,
) -> anyhow::Result<Search<'t, 't>> {
    check_can_be_called(func)?;
    let name = &func.name;
    let params = func.params.iter();
    if params
        .clone()
        .any(|param| target.program.can_drop(param.ty))
    {
        bail!(
            "`{name}` has a parameter with a `drop` method, and `liyana testgen` makes no such value"
        );
    }
    let params = params.map(|param| {
        let ty = target.program.type_with_id(param.ty, &target.type_args);
        (param.name.clone(), ty)
    });
    searched(target, Subject::Function(func), params.collect())
}

/// The arguments of a function as a program writes them.
pub(crate) struct ContractArguments {
    /// Arguments that fulfill the `requires` clause.
    pub(crate) accepted: Option<Vec<String>>,
    /// For the parts of the clause that compare two values which are no literals, other
    /// arguments that fulfill the clause and are at the edge of the comparison. A part has
    /// none when `accepted` is at its edge.
    pub(crate) edges: Vec<(usize, Vec<String>)>,
    /// For the parts of the clause with these numbers, arguments that break them.
    pub(crate) refused: Vec<(usize, Vec<String>)>,
}

/// Arguments for the `requires` clause of the function `name` in a checked program.
pub(crate) fn contract_arguments(
    front: &FrontendOutput,
    name: &str,
) -> anyhow::Result<ContractArguments> {
    let mut functions = front.ir.items.iter().filter_map(|item| match item {
        ir::Item::Function(func) => Some(func),
        _ => None,
    });
    let func = functions.find(|func| written(&func.name) == name);
    let func = func.ok_or_else(|| anyhow!("cannot find `{name}` in the checked program"))?;
    let program = TypedProgram::new(&front.ir, &front.typecheck);
    let type_args = TypeArgs::new();
    let params = func.params.iter().map(|param| {
        let ty = program.type_with_id(param.ty, &type_args);
        (param.name.clone(), ty)
    });
    let params = params.collect();
    let mut search = Search::new(&program, Subject::Function(func), params, &type_args, 0);
    run(&mut search)?;
    let texts = |index: &usize| search.tried[*index].args.iter().map(value_text).collect();
    let accepted = search.found.get(&Goal::Accepted);
    let mut edges = Vec::new();
    if let Some(accepted) = accepted.map(|index| &search.tried[*index]) {
        for (part, condition) in accepted.observed.conditions.iter().enumerate() {
            let is_literal = |expr: &ir::Expr| {
                use ir::ExprKind::{Bool, Char, Float, Int, String};
                matches!(
                    expr.kind,
                    Int(..) | Float(..) | Bool(_) | Char(_) | String(_)
                )
            };
            let clause = condition.clause;
            let has_edge = matches!(&clause.kind, ir::ExprKind::Binary { op, lhs, rhs }
                if op.is_comparison() && !is_literal(lhs) && !is_literal(rhs));
            let is_edge = |goal: &Goal| matches!(goal, Goal::Edge { node, is_accepted: true, .. } if *node == clause.node);
            if has_edge && !accepted.goals.iter().any(is_edge) {
                let found = search.found.iter().find(|(goal, _)| is_edge(goal));
                edges.extend(found.map(|(_, index)| (part, texts(index))));
            }
        }
    }
    Ok(ContractArguments {
        accepted: accepted.map(texts),
        edges,
        refused: (search.found.iter())
            .filter_map(|(goal, index)| match goal {
                Goal::Refused(part) => Some((*part, texts(index))),
                _ => None,
            })
            .collect(),
    })
}

/// `ty` has the form that the compiler uses, such as `Fn[Int, Int]`.
fn no_value_of(ty: &str) -> anyhow::Error {
    let ty = crate::formatter::format_type_repr(ty);
    anyhow!("`liyana testgen` cannot make a value of the type `{ty}`")
}

fn searched<'t>(
    target: &'t Target<'t>,
    subject: Subject<'t>,
    params: Vec<(String, Type)>,
) -> anyhow::Result<Search<'t, 't>> {
    let program = &target.program;
    let mut search = Search::new(program, subject, params, &target.type_args, target.seed);
    run(&mut search)?;
    Ok(search)
}

fn run(search: &mut Search) -> anyhow::Result<()> {
    search.run().map_err(|ty| match ty.as_str() {
        "" => anyhow!("`liyana testgen` does not know the type of an argument"),
        ty => no_value_of(ty),
    })
}

/// The arguments with which `func` breaks a contract, from `z3`.
fn solver_examples(target: &Target, func: &ir::Function) -> anyhow::Result<Vec<Vec<Value>>> {
    let front = target.front;
    let functions = front.ir.items.iter().flat_map(|item| match item {
        ir::Item::Function(func) => std::slice::from_ref(func),
        ir::Item::Impl(def) => &def.methods,
        _ => &[],
    });
    let functions = functions.filter(|it| it.symbol == func.symbol);
    let findings = solver::check(
        &front.ir,
        &front.typecheck,
        &functions.collect::<Vec<_>>(),
        None,
    );
    let findings = findings.map_err(|message| {
        anyhow!("E4009: `liyana testgen --solver` cannot use the solver: {message}")
    })?;
    let examples = findings
        .into_iter()
        .filter_map(|finding| match finding.verdict {
            Verdict::Broken(example) => Some(example.arguments),
            _ => None,
        });
    Ok(examples.collect())
}

/// One list of arguments for each goal, without lists that show nothing new. The
/// result tells whether there are more.
fn chosen(
    search: &Search,
    is_wanted: impl Fn(&Goal) -> bool,
    examples: &[usize],
) -> (Vec<(usize, Option<Goal>)>, bool) {
    let mut chosen: Vec<(usize, Option<Goal>)> = Vec::new();
    for index in examples {
        if chosen.iter().all(|(it, _)| it != index) {
            chosen.push((*index, None));
        }
    }
    for (goal, index) in &search.found {
        let best = &search.tried[*index];
        let is_shown = chosen.iter().any(|(index, _)| {
            let tried = &search.tried[*index];
            tried.goals.contains(goal) && tried.refusals <= best.refusals
        });
        if is_wanted(goal) && !is_shown {
            chosen.push((*index, Some(goal.clone())));
        }
    }
    let is_cut = chosen.len() > MAX_TESTS;
    chosen.truncate(MAX_TESTS);
    (chosen, is_cut)
}

/// Why the test with these arguments is there.
fn comment(
    target: &Target,
    func: &ir::Function,
    search: &Search,
    tried: &Tried,
    goal: Option<&Goal>,
    branches: &BTreeMap<ir::NodeId, Branch>,
) -> String {
    match goal {
        None => "An example of the solver.".to_string(),
        Some(goal @ (Goal::Edge { .. } | Goal::Refused(_) | Goal::Different | Goal::Accepted)) => {
            condition_comment(target, search, tried, goal)
        }
        Some(Goal::Way { node, way } | Goal::DifferentWay { node, way }) => {
            format!("{}.", way_text(target, branches, *node, *way))
        }
        Some(Goal::Variant { param, .. }) => {
            let value = value_text(&tried.args[*param]);
            format!("`{}` is `{}`.", func.params[*param].name, short(&value))
        }
    }
}

/// "`a > b` is true" or "The arm `Some(n)`".
fn way_text(
    target: &Target,
    branches: &BTreeMap<ir::NodeId, Branch>,
    node: ir::NodeId,
    way: usize,
) -> String {
    match branches.get(&node) {
        Some(Branch::If(cond)) => {
            let is_true = if way == 0 { "true" } else { "false" };
            format!("`{}` is {is_true}", short(target.text(cond.span)))
        }
        Some(Branch::Loop(expr)) => {
            let head = target.text(expr.span).split('{').next().unwrap_or_default();
            // Without the clauses of the loop.
            let words = head.split_whitespace().collect::<Vec<_>>();
            let is_clause = |word: &&str| ["invariant", "decreases"].contains(word);
            let clauses = words.iter().skip(2).position(is_clause);
            let head = words[..clauses.map_or(words.len(), |at| at + 2)].join(" ");
            let passes = ["no full pass", "one full pass", "more than one full pass"][way];
            format!("`{}` makes {passes}", short(&head))
        }
        Some(Branch::Match(arms)) => format!("The arm `{}`", arm_text(target, &arms[way])),
        None => "Another way through the function".to_string(),
    }
}

fn condition_comment(target: &Target, search: &Search, tried: &Tried, goal: &Goal) -> String {
    let observed = &tried.observed;
    match goal {
        Goal::Edge { is_accepted, .. } => {
            let mut events = observed.events.iter().rev();
            let event = events.find(|event| edge(event, *is_accepted).as_ref() == Some(goal));
            let event = event.and_then(|event| match event {
                Event::Compared {
                    comparison,
                    left,
                    right,
                    ..
                } => Some((comparison, left, right)),
                Event::Took { .. } => None,
            });
            match event {
                Some((Some(comparison), left, right)) => {
                    let comparison = expr_text(target, search, comparison);
                    format!("The edge of `{comparison}`: {left} and {right}.")
                }
                Some((None, left, right)) => {
                    format!("The edge of a pattern: {left} and {right}.")
                }
                None => "The edge of a comparison.".to_string(),
            }
        }
        Goal::Refused(index) => {
            let clause = expr_text(target, search, observed.conditions[*index].clause);
            format!("`{clause}` is false.")
        }
        Goal::Different => "Numbers that differ from each other and from 0.".to_string(),
        _ => "Arguments that are accepted.".to_string(),
    }
}

/// What a reader of the tests should know about the conditions of the target.
fn condition_notes(target: &Target, search: &Search) -> Vec<String> {
    let mut notes = Vec::new();
    let conditions = search.tried.first().map(|it| it.observed.conditions.len());
    for index in 0..conditions.unwrap_or(0) {
        let answers = search.tried.iter().map(|it| &it.observed.conditions[index]);
        let clause = answers
            .clone()
            .next()
            .map(|it| expr_text(target, search, it.clause));
        let clause = clause.unwrap_or_default();
        if answers.clone().all(|it| it.answer == Answer::Unknown) {
            notes.push(format!(
                "`liyana testgen` cannot tell whether `{clause}` is true"
            ));
        } else if !search.found.contains_key(&Goal::Refused(index)) {
            notes.push(format!("there are no arguments that break only `{clause}`, or `liyana testgen` did not find them"));
        }
    }
    if !search.found.contains_key(&Goal::Accepted) {
        notes.push("`liyana testgen` found no arguments that all conditions accept".to_string());
    }
    notes
}

/// What a reader should know about a test that calls `func` with the arguments of `tried`
/// and fails for them. `fails` is "`test_name` fails now".
pub(super) fn end_note(
    target: &Target,
    func: &ir::Function,
    search: &Search,
    tried: &Tried,
    fails: &str,
) -> Option<String> {
    let arguments = arguments(func, tried);
    match &tried.observed.end {
        Some(End::Broken(broken)) => {
            let clause = expr_text(target, search, broken.clause);
            let what = match broken.is_measure() {
                true => format!("the measure `{clause}` is negative or not smaller"),
                false => format!("`{clause}` is false"),
            };
            Some(format!(
                "{fails}, because `{}` is wrong today: {what} for {arguments}. \
                 Change the function and not the test",
                func.name,
            ))
        }
        Some(End::Panicked) => Some(format!(
            "{fails}: `{}` accepts {arguments} and panics. When nobody should call it so, \
             exclude the arguments with a `requires` clause",
            func.name,
        )),
        Some(End::TooLong) => {
            let test = fails.rsplit_once('`').map_or(fails, |(test, _)| test);
            Some(long_note(&format!("{test}`"), func, tried))
        }
        _ => None,
    }
}

/// What a reader should know when nobody saw the end of `func`.
fn long_note(test: &str, func: &ir::Function, tried: &Tried) -> String {
    format!(
        "{test} may run for ever: `{}` did not end after {MAX_STEPS} steps for {}. When it never \
         ends for them, change the function, or exclude them with a `requires` clause",
        func.name,
        arguments(func, tried)
    )
}

/// "`n = 1` and `m = 2`".
fn arguments(func: &ir::Function, tried: &Tried) -> String {
    let values = func.params.iter().zip(&tried.args);
    let values = values.map(|(param, value)| (param.name.clone(), value_text(value)));
    list(&values.collect::<Vec<_>>())
}

/// The arms of the `match` expressions that no arguments lead to.
fn unreached_arms(
    target: &Target,
    search: &Search,
    branches: &BTreeMap<ir::NodeId, Branch>,
) -> Vec<String> {
    let mut notes = Vec::new();
    for (node, branch) in branches {
        let Branch::Match(arms) = branch else {
            continue;
        };
        for (way, arm) in arms.iter().enumerate() {
            let goal = Goal::Way { node: *node, way };
            if !search.found.contains_key(&goal) {
                let arm = arm_text(target, arm);
                notes.push(format!(
                    "`liyana testgen` found no arguments for the arm `{arm}`"
                ));
            }
        }
    }
    notes
}

/// `expr` as the program writes it. The file of the target has only the text of the
/// target itself.
fn expr_text(target: &Target, search: &Search, expr: &ir::Expr) -> String {
    match search.is_in_target(expr) && target.has_text(expr) {
        true => short(target.text(expr.span)),
        false => {
            let text = text::expr(expr);
            short(&match search.type_with_condition(expr) {
                Some(def) => text::in_type(def, text),
                None => text,
            })
        }
    }
}

fn arm_text(target: &Target, arm: &ir::MatchArm) -> String {
    let pattern = short(target.text(arm.pattern.span));
    match &arm.guard {
        Some(guard) => format!("{pattern} if {}", short(target.text(guard.span))),
        None => pattern,
    }
}

/// Whether the program has the text of `expr`, and not only the compiler.
fn is_written(target: &Target, expr: &ir::Expr) -> bool {
    !target.text(expr.span).is_empty()
}

fn branches_of_block<'p>(block: &'p ir::Block, branches: &mut BTreeMap<ir::NodeId, Branch<'p>>) {
    let statements = block.stmts.iter().filter_map(|stmt| match stmt {
        ir::Stmt::Let { expr, .. }
        | ir::Stmt::Assign { expr, .. }
        | ir::Stmt::Expr { expr, .. }
        | ir::Stmt::Assert { expr, .. } => Some(expr),
        ir::Stmt::Return { expr, .. } => expr.as_ref(),
    });
    for expr in statements.chain(block.tail.as_deref()) {
        branches_of_expr(expr, branches);
    }
}

fn branches_of_expr<'p>(expr: &'p ir::Expr, branches: &mut BTreeMap<ir::NodeId, Branch<'p>>) {
    match &expr.kind {
        // The `if` that the compiler makes for a `for` has the span of its condition.
        ir::ExprKind::If { cond, .. } if cond.span != expr.span => {
            branches.insert(expr.node, Branch::If(cond));
        }
        ir::ExprKind::Binary { op, .. } if op.is_comparison() => {
            branches.insert(expr.node, Branch::If(expr));
        }
        ir::ExprKind::While { .. } | ir::ExprKind::Loop { .. } => {
            branches.insert(expr.node, Branch::Loop(expr));
        }
        ir::ExprKind::Match { arms, .. } => {
            branches.insert(expr.node, Branch::Match(arms));
        }
        _ => {}
    }
    for_each_child(expr, &mut |child| match child {
        Child::Expr(expr) => branches_of_expr(expr, branches),
        Child::Block(block) => branches_of_block(block, branches),
    });
}

/// Values that the invariant of a struct accepts and rejects, and writes that break it.
pub(super) fn struct_suite<'t>(
    target: &'t Target<'t>,
    def: &'t ir::StructDef,
) -> anyhow::Result<Suite<'t>> {
    let invariant = def
        .invariant
        .as_ref()
        .ok_or_else(|| match def.shape.is_one_value() {
            true => anyhow!("`{}` has no condition", def.name),
            false => anyhow!("struct `{}` does not declare an invariant", def.name),
        })?;
    let (name, ty) = target.own_type(&def.name);
    if !matches!(ty, Type::Data(_)) {
        bail!("`liyana testgen` cannot make a value of the type `{name}`");
    }
    let search = searched(
        target,
        Subject::Struct(def),
        vec![("value".to_string(), ty)],
    )?;
    let mut notes = condition_notes(target, &search);
    let (chosen, is_cut) = chosen(&search, |_| true, &[]);
    if chosen.is_empty() {
        bail!("there is no test for `{}`: {}", def.name, notes.join("; "));
    }
    if is_cut {
        notes.push(format!(
            "there are more cases; these are the first {MAX_TESTS}"
        ));
    }
    let mut names = Vec::new();
    each_place(invariant, &mut |place| {
        let text = text::expr(place);
        let field = text.split('.').next().unwrap_or_default().to_string();
        if def.fields.iter().any(|it| it.name == field) && !names.contains(&field) {
            names.push(field);
        }
    });
    let mut tests = Vec::new();
    let mut values = Vec::new();
    let mut counts = BTreeMap::new();
    let mut add = |kind: &'static str, comment: String, expects_panic, lines: Vec<String>| {
        let count = counts.entry(kind).or_insert(0);
        *count += 1;
        tests.push(Test {
            comment,
            name: format!("{kind}_{count}"),
            expects_panic,
            lines,
            ..Test::default()
        });
    };
    for (index, goal) in chosen {
        let tried = &search.tried[index];
        let value = &tried.args[0];
        values.push(value.clone());
        let comment = goal.map_or_else(String::new, |goal| {
            condition_comment(target, &search, tried, &goal)
        });
        let binding = if tried.is_accepted() {
            "value"
        } else {
            "_value"
        };
        let mut lines = vec![target.binding(binding, &name, value, false)];
        if tried.is_accepted() && def.shape.is_one_value() {
            // In the condition, `self` is the value inside.
            let inside = match (def.shape, def.fields.first()) {
                (StructShape::Refined, Some(field)) => {
                    let base = target.program.name_with_id(field.ty, &target.type_args);
                    format!(": {} = value", written(&base))
                }
                _ => " = value.0".to_string(),
            };
            lines.push(format!("let {RECEIVER}{inside};"));
            lines.push(format!("assert({});", target.clause(invariant, &[])));
            add("accepts", comment, false, lines);
            continue;
        }
        if tried.is_accepted() {
            lines.extend(
                names
                    .iter()
                    .map(|name| format!("let {name} = value.{name};")),
            );
            lines.push(format!("assert({});", target.text(invariant.span)));
            add("accepts", comment, false, lines);
            continue;
        }
        add("rejects", comment.clone(), true, lines);
        if def.shape.is_one_value() {
            // No code can write to the value inside.
            continue;
        }
        // The same value after a write to one field.
        let write = search.tried.iter().filter(|it| it.is_accepted());
        let write = write.filter_map(|it| Some((&it.args[0], written_field(&it.args[0], value)?)));
        if let Some((before, (field, new))) = write.into_iter().next() {
            let lines = vec![
                target.binding("value", &name, before, true),
                format!("value.{field} = {};", value_text(new)),
            ];
            add("rejects_write", comment, true, lines);
        }
    }
    Ok(Suite {
        tests: Box::new(move |_| tests.clone()),
        values,
        declarations: Vec::new(),
        type_names: Vec::new(),
        notes,
    })
}

/// The one field in which two structs differ, with its value in `after`.
fn written_field<'v>(before: &Value, after: &'v Value) -> Option<(&'v str, &'v Value)> {
    let (Value::Struct { fields: old, .. }, Value::Struct { fields: new, .. }) = (before, after)
    else {
        return None;
    };
    let mut changed = old.iter().zip(new).filter(|(old, new)| old != new);
    let (_, (name, value)) = changed.next()?;
    changed.next().is_none().then_some((name.as_str(), value))
}

/// One test for each variant of an enum, with a `match` that names them all.
pub(super) fn enum_suite<'t>(
    target: &'t Target<'t>,
    def: &'t ir::EnumDef,
) -> anyhow::Result<Suite<'t>> {
    let (name, ty) = target.own_type(&def.name);
    let Type::Data(full_name) = ty else {
        bail!("`liyana testgen` cannot make a value of the type `{name}`");
    };
    let Data::Enum(variants) = target.program.data(&full_name) else {
        bail!("`{name}` is not an enum");
    };
    let mut values = Vec::new();
    let mut tests = Vec::new();
    for (index, (variant, _)) in variants.iter().enumerate() {
        let value = variant_of(&target.program, &full_name, index, target.seed, variant, 0)
            .map_err(|ty| no_value_of(&ty))?;
        let arms = variants
            .iter()
            .enumerate()
            .map(|(other, (variant, payload))| {
                let pattern = match payload {
                    None => String::new(),
                    Some(Type::Data(ty)) if is_part_of(ty, &full_name) => {
                        let Data::Struct { fields, .. } = target.program.data(ty) else {
                            return String::new();
                        };
                        let is_tuple = fields.first().is_some_and(|(name, _)| name == "0");
                        let fields = fields.iter().map(|(name, _)| match is_tuple {
                            true => "_".to_string(),
                            false => format!("{name}: _"),
                        });
                        let fields = fields.collect::<Vec<_>>().join(", ");
                        match is_tuple {
                            true => format!("({fields})"),
                            false => format!(" {{ {fields} }}"),
                        }
                    }
                    Some(_) => "(_)".to_string(),
                };
                format!("{}::{variant}{pattern} => {},", def.name, other == index)
            });
        let arms = arms.collect::<Vec<_>>().join(" ");
        tests.push(Test {
            comment: format!("The variant `{variant}`."),
            name: super::sanitize_identifier(variant),
            expects_panic: false,
            lines: vec![
                target.binding("value", &name, &value, false),
                format!("let is_known = match value {{ {arms} }};"),
                "assert(is_known);".to_string(),
            ],
            ..Test::default()
        });
        values.push(value);
    }
    Ok(Suite {
        tests: Box::new(move |_| tests.clone()),
        values,
        declarations: Vec::new(),
        type_names: Vec::new(),
        notes: Vec::new(),
    })
}
