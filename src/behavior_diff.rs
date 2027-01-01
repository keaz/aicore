//! Which functions give another result in the new version of a program
//! (`liyana diff --behavior`).
//!
//! [`definitions`] says which functions can do something else. Each of them that has no
//! effects runs in both versions with the same arguments ([`crate::contracts::versions`]).
//! Without a difference, the solver looks for a proof that there is none. Only with such a
//! proof the report says "equal".

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use serde::Serialize;

use self::definitions::{Change, Definitions};
use crate::contracts::solver::{list, Prover};
use crate::contracts::trial::reason_to_skip;
use crate::contracts::versions::{Comparison, Difference, End, OneSided, Versions};
use crate::diagnostics::{shown_text, Diagnostic, TriedValue};
use crate::driver::{has_errors, run_frontend_with_options, FrontendOptions, FrontendOutput};
use crate::ir;

mod definitions;

/// The most steps of one call, when nothing else is said.
pub const DEFAULT_MAX_STEPS: u32 = 20_000;

/// The version of `docs/agent-tooling/schemas/behavior-diff.schema.json`.
const SCHEMA_VERSION: &str = "1.0";

const CONTRACT_NOTE: &str = "a change of the contract does not count for \
    `--fail-on-difference`; use `liyana diff --semantic --fail-on-breaking`";
const SOLVER_NOTE: &str = "a difference that only the solver found does not count for \
    `--fail-on-difference`, because it is not found without `z3`";

/// The report of `liyana diff --behavior`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct BehaviorReport {
    pub schema_version: &'static str,
    pub phase: &'static str,
    /// Whether the two versions could be compared.
    pub ok: bool,
    /// Why not.
    pub error: Option<ReportError>,
    pub old: String,
    pub new: String,
    /// The most steps of one call. All calls of a function have 25 times as many.
    pub max_steps: u32,
    pub solver: SolverUse,
    /// `None` when nothing was compared, so that nobody reads it as "no change".
    pub summary: Option<Summary>,
    pub functions: Option<Vec<FunctionReport>>,
    pub notes: Vec<String>,
}

/// A version of the program has errors.
#[derive(Debug, Clone, Serialize)]
pub struct ReportError {
    pub message: String,
    pub diagnostics: Vec<Diagnostic>,
}

/// Whether `z3` ran.
#[derive(Debug, Clone, Default, Serialize)]
pub struct SolverUse {
    pub name: &'static str,
    pub ran: bool,
    /// Why it did not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Summary {
    /// Functions of the package whose code is the same, and all that it uses too.
    pub unchanged: usize,
    pub different: usize,
    pub no_difference: usize,
    pub same_when_both_return: usize,
    pub equal: usize,
    pub not_compared: usize,
    /// Functions with calls that only one version accepts. They have one of the results
    /// above too.
    pub contract_changes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FunctionResult {
    /// A call has two different ends.
    Different,
    /// No tried call has. Another one can.
    NoDifference,
    /// Proved: the results are the same for all arguments with which both versions return.
    SameWhenBothReturn,
    /// Proved: for all arguments, both return the same result or both stop.
    Equal,
    NotCompared,
}

#[derive(Debug, Clone, Serialize)]
pub struct FunctionReport {
    pub function: String,
    /// The place in the new version, or in the old one for a function that is gone.
    pub file: String,
    pub line: usize,
    /// The function, type or constant whose code is different. It is the function itself,
    /// or something that it uses.
    pub changed: String,
    pub result: FunctionResult,
    /// The calls that both versions accept and that ended in both.
    pub calls: usize,
    pub different_calls: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub example: Option<ComparedCall>,
    /// The calls that say nothing, because they have more than `max_steps` steps.
    #[serde(skip_serializing_if = "is_zero")]
    pub calls_over_limit: usize,
    /// The first of them that ended in one version.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_once: Option<OneVersion>,
    /// The calls with an operation or a result that a run does not know.
    #[serde(skip_serializing_if = "is_zero")]
    pub unknown_calls: usize,
    /// The calls that only one version accepts.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub contract_changes: Vec<OneVersion>,
    /// The first call that stops in both versions for different reasons. It is no difference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_stop: Option<OtherStop>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proof: Option<Proof>,
    /// Why the function was not compared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// A call that ends in two ways.
#[derive(Debug, Clone, Serialize)]
pub struct ComparedCall {
    pub arguments: Vec<TriedValue>,
    pub old: CallEnd,
    pub new: CallEnd,
    /// `runs` or `z3`.
    pub found_by: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CallEnd {
    /// The result, as a literal of the language.
    Returns(String),
    /// Why the program stops.
    Stops(String),
}

/// What only one version does.
#[derive(Debug, Clone, Serialize)]
pub struct OneVersion {
    /// `old` or `new`.
    pub version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calls: Option<usize>,
    /// The first of these calls.
    pub arguments: Vec<TriedValue>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OtherStop {
    pub arguments: Vec<TriedValue>,
    pub old: CallEnd,
    pub new: CallEnd,
}

#[derive(Debug, Clone, Serialize)]
pub struct Proof {
    pub by: &'static str,
    /// What is true for all arguments that both versions accept.
    pub proves: Vec<&'static str>,
}

impl BehaviorReport {
    fn new(max_steps: u32) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            phase: "behavior_diff",
            ok: true,
            max_steps,
            solver: SolverUse {
                name: Z3,
                ..SolverUse::default()
            },
            ..Self::default()
        }
    }

    /// Whether a run found a difference. The answer is the same with and without `z3`.
    pub fn has_difference(&self) -> bool {
        let mut examples = self
            .functions
            .iter()
            .flatten()
            .filter_map(|it| it.example.as_ref());
        examples.any(|example| example.found_by == RUNS)
    }
}

const RUNS: &str = "runs";
const Z3: &str = "z3";

/// Compares two versions of a program or a package.
pub fn diff_files(old: &Path, new: &Path, max_steps: u32) -> anyhow::Result<BehaviorReport> {
    let mut report = BehaviorReport::new(max_steps);
    (report.old, report.new) = (old.display().to_string(), new.display().to_string());
    let load = |path: &Path| run_frontend_with_options(path, FrontendOptions::default());
    let (old, new) = (load(old)?, load(new)?);
    for (front, version) in [(&old, "old"), (&new, "new")] {
        if has_errors(&front.diagnostics) {
            let diagnostics = front.diagnostics.iter().filter(|it| it.is_error());
            report.ok = false;
            report.error = Some(ReportError {
                message: format!("the {version} version has errors"),
                diagnostics: diagnostics.cloned().collect(),
            });
            return Ok(report);
        }
    }
    compare(&old, &new, Prover::find(), &mut report);
    Ok(report)
}

/// Compares two versions of a program that the caller compiled, for `liyana review`. Both have
/// no errors. The solver runs only when `uses_solver` says so.
pub(crate) fn diff_programs(
    old: &FrontendOutput,
    new: &FrontendOutput,
    max_steps: u32,
    uses_solver: bool,
) -> BehaviorReport {
    let mut report = BehaviorReport::new(max_steps);
    let prover = match uses_solver {
        true => Prover::find(),
        false => Err("it was not requested".to_string()),
    };
    compare(old, new, prover, &mut report);
    report
}

/// The functions of the package, with their files. The default bodies of traits are the last
/// items of a program.
fn functions(front: &FrontendOutput) -> BTreeMap<ir::SymbolId, (&ir::Function, &str)> {
    let items = front.package_items().map(|(index, _)| index);
    let bodies = front.package_functions_of_traits().map(|func| func.symbol);
    let bodies = bodies.collect::<BTreeSet<_>>();
    let is_body =
        |item: &ir::Item| matches!(item, ir::Item::Function(func) if bodies.contains(&func.symbol));
    let bodies = (front.ast.items.len()..front.ir.items.len())
        .filter(|index| is_body(&front.ir.items[*index]));
    let items = items.chain(bodies);
    let items = items.filter_map(|index| Some((index, front.ir.items.get(index)?)));
    let functions = items.flat_map(|(index, item)| {
        let file = front.file_of_item(index);
        let functions = item.functions_with_code().iter();
        functions.map(move |func| (func.symbol, (func, file)))
    });
    functions.collect()
}

fn compare(
    old: &FrontendOutput,
    new: &FrontendOutput,
    prover: Result<Prover, String>,
    report: &mut BehaviorReport,
) {
    let (old_definitions, new_definitions) =
        (Definitions::of_program(old), Definitions::of_program(new));
    let changes = new_definitions.changes_since(&old_definitions);
    let (old_functions, new_functions) = (functions(old), functions(new));
    let mut summary = Summary::default();
    let mut entries = Vec::new();
    let mut lines = Lines::default();
    let mut pairs = Vec::new();
    let (prover, reason) = match prover {
        Ok(prover) => (Some(prover), None),
        Err(reason) => (None, Some(reason)),
    };
    let programs = ((&old.ir, &old.typecheck), (&new.ir, &new.typecheck));
    let versions = Versions::new(programs.0, programs.1, report.max_steps, prover);
    for (symbol, (func, file)) in &new_functions {
        let Some(check) = reason_to_skip(func) else {
            continue;
        };
        let Some(change) = changes.get(symbol) else {
            summary.unchanged += 1;
            continue;
        };
        let name = shown_text(func.name.clone());
        let changed = match change {
            Change::Own => name.clone(),
            Change::Uses(cause) => cause.clone(),
        };
        let mut entry = FunctionReport::new(name, file, lines.of(file, func), changed);
        let before = old_definitions.same_function(&new_definitions, *symbol);
        let before = before.and_then(|symbol| Some(old_functions.get(&symbol)?.0));
        match before {
            None => entry.reason = Some("only the new version has it".to_string()),
            Some(before) => {
                let check = check.and_then(|()| {
                    reason_to_skip(before)
                        .unwrap_or(Ok(()))
                        .map_err(|reason| format!("in the old version, {reason}"))
                });
                let check = check.and_then(|()| match has_same_signature(old, before, new, func) {
                    true => Ok(()),
                    false => Err("its signature is another one".to_string()),
                });
                let check = check.and_then(|()| match versions.other_type(before, func) {
                    None => Ok(()),
                    Some(ty) => Err(format!("the type `{ty}` in its signature has other parts")),
                });
                match check {
                    Ok(()) => pairs.push((entries.len(), (before, *func))),
                    Err(reason) => entry.reason = Some(reason),
                }
            }
        }
        entries.push(entry);
    }
    let compared = pairs.iter().map(|(_, pair)| *pair).collect::<Vec<_>>();
    let results = versions.compare_all(&compared);
    let mut failure = None;
    for ((index, _), result) in pairs.iter().zip(results) {
        failure = failure.or(result.failure.clone());
        entries[*index].add(result, report.max_steps);
    }
    for (symbol, (func, file)) in &old_functions {
        let is_gone = new_definitions
            .same_function(&old_definitions, *symbol)
            .is_none();
        if is_gone && reason_to_skip(func).is_some() {
            let name = shown_text(func.name.clone());
            let line = lines.of(file, func);
            let mut entry = FunctionReport::new(name.clone(), file, line, name);
            entry.reason = Some("only the old version has it".to_string());
            entries.push(entry);
        }
    }
    entries.sort_by(|a, b| (&a.file, a.line, &a.function).cmp(&(&b.file, b.line, &b.function)));
    for entry in &entries {
        *match entry.result {
            FunctionResult::Different => &mut summary.different,
            FunctionResult::NoDifference => &mut summary.no_difference,
            FunctionResult::SameWhenBothReturn => &mut summary.same_when_both_return,
            FunctionResult::Equal => &mut summary.equal,
            FunctionResult::NotCompared => &mut summary.not_compared,
        } += 1;
        summary.contract_changes += usize::from(!entry.contract_changes.is_empty());
    }
    report.solver.reason = reason.or(failure);
    report.solver.ran = report.solver.reason.is_none() && !pairs.is_empty();
    if summary.contract_changes > 0 {
        report.notes.push(CONTRACT_NOTE.to_string());
    }
    let mut examples = entries.iter().filter_map(|it| it.example.as_ref());
    if examples.any(|example| example.found_by == Z3) {
        report.notes.push(SOLVER_NOTE.to_string());
    }
    (report.summary, report.functions) = (Some(summary), Some(entries));
}

/// Whether the parameters and the results have types with the same names.
fn has_same_signature(
    old: &FrontendOutput,
    before: &ir::Function,
    new: &FrontendOutput,
    func: &ir::Function,
) -> bool {
    let types = |front: &FrontendOutput, func: &ir::Function| {
        let ids = func.params.iter().map(|param| param.ty);
        let names = ids.chain([func.ret_type]).map(|id| {
            let mut types = front.ir.types.iter();
            types.find(|def| def.id == id).map(|def| def.repr.clone())
        });
        names.collect::<Vec<_>>()
    };
    types(old, before) == types(new, func)
}

/// The lines of functions, for the reader.
#[derive(Default)]
struct Lines(BTreeMap<String, Vec<usize>>);

impl Lines {
    fn of(&mut self, file: &str, func: &ir::Function) -> usize {
        let ends = self.0.entry(file.to_string()).or_insert_with(|| {
            let source = fs::read_to_string(file).unwrap_or_default();
            source.match_indices('\n').map(|(at, _)| at).collect()
        });
        1 + ends.partition_point(|end| *end < func.span.start)
    }
}

impl FunctionReport {
    fn new(function: String, file: &str, line: usize, changed: String) -> Self {
        Self {
            function,
            file: file.to_string(),
            line,
            changed,
            result: FunctionResult::NotCompared,
            calls: 0,
            different_calls: 0,
            example: None,
            calls_over_limit: 0,
            ended_once: None,
            unknown_calls: 0,
            contract_changes: Vec::new(),
            other_stop: None,
            proof: None,
            reason: None,
        }
    }

    fn add(&mut self, found: Comparison, max_steps: u32) {
        self.calls = found.calls;
        self.different_calls = found.different;
        self.calls_over_limit = found.too_long;
        self.unknown_calls = found.unknown;
        let found_by = if found.is_from_solver { Z3 } else { RUNS };
        self.example = found.example.map(|example| {
            let Difference {
                arguments,
                old,
                new,
            } = example;
            ComparedCall {
                arguments,
                old: old.into(),
                new: new.into(),
                found_by,
            }
        });
        self.ended_once = found.ended_once.map(|(arguments, is_new)| OneVersion {
            version: if is_new { "new" } else { "old" },
            calls: None,
            arguments,
        });
        self.other_stop = found.other_stop.map(|it| OtherStop {
            arguments: it.arguments,
            old: it.old.into(),
            new: it.new.into(),
        });
        let one_sided = [("old", found.only_old), ("new", found.only_new)];
        for (version, OneSided { calls, arguments }) in one_sided {
            if calls > 0 {
                self.contract_changes.push(OneVersion {
                    version,
                    calls: Some(calls),
                    arguments,
                });
            }
        }
        let proof = found
            .proof
            .filter(|proof| proof.of_results && found.different == 0);
        self.result = match proof {
            _ if found.different > 0 => FunctionResult::Different,
            Some(proof) => {
                let mut proves = vec!["same_result_when_both_return"];
                proves.extend(proof.of_ends.then_some("both_return_or_both_stop"));
                self.proof = Some(Proof { by: Z3, proves });
                match proof.of_ends {
                    true => FunctionResult::Equal,
                    false => FunctionResult::SameWhenBothReturn,
                }
            }
            None if found.calls > 0 => FunctionResult::NoDifference,
            None => {
                self.reason = Some(match found.no_calls {
                    Some(reason) => reason,
                    None if found.too_long > 0 => {
                        format!("the calls need more than {max_steps} steps")
                    }
                    None if found.unknown > 0 => {
                        "it uses something that a run cannot do, or its result cannot be \
                         compared"
                            .to_string()
                    }
                    None => "no tried arguments are accepted by both versions".to_string(),
                });
                FunctionResult::NotCompared
            }
        };
    }
}

impl From<End> for CallEnd {
    fn from(end: End) -> Self {
        match end {
            End::Returned(value) => CallEnd::Returns(value),
            End::Stopped(reason) => CallEnd::Stops(reason),
        }
    }
}

/// The report for a reader. The files in the working directory have a short path.
pub fn render(report: &BehaviorReport) -> String {
    let folder = std::env::current_dir().and_then(fs::canonicalize);
    let folder = folder.unwrap_or_default();
    let mut out = String::new();
    let mut line = |line: String| {
        let _ = writeln!(out, "{line}");
    };
    let (Some(summary), Some(entries)) = (&report.summary, &report.functions) else {
        return out;
    };
    let Summary {
        unchanged,
        not_compared,
        ..
    } = summary;
    let compared = entries.len() - not_compared;
    let functions = if compared == 1 {
        "function"
    } else {
        "functions"
    };
    line(format!(
        "behavior: {compared} changed {functions} compared, {not_compared} not compared, \
         {unchanged} unchanged"
    ));
    for entry in entries {
        let file = Path::new(&entry.file);
        let file = file.strip_prefix(&folder).unwrap_or(file).display();
        let place = format!("{file}:{}: '{}'", entry.line, entry.function);
        let cause = match entry.changed == entry.function {
            true => String::new(),
            false => format!(" (it uses '{}', which changed)", entry.changed),
        };
        let calls = calls_text(entry.calls);
        line(match entry.result {
            FunctionResult::Different => {
                format!(
                    "  {place} differs in {} of {calls}{cause}",
                    entry.different_calls
                )
            }
            FunctionResult::NoDifference => {
                format!("  {place}: {calls} gave no difference, which is no proof{cause}")
            }
            FunctionResult::SameWhenBothReturn => format!(
                "  {place} is the same when both versions return (proved by z3); it is \
                 not proved that both return for the same arguments{cause}"
            ),
            FunctionResult::Equal => format!(
                "  {place} is equal (proved by z3): for all arguments that both versions \
                 accept, both return the same result or both stop{cause}"
            ),
            FunctionResult::NotCompared => {
                let reason = entry.reason.as_deref().unwrap_or_default();
                format!("  {place} was not compared: {reason}{cause}")
            }
        });
        if let Some(example) = &entry.example {
            let by = match example.found_by {
                Z3 => " (found by z3)",
                _ => "",
            };
            line(format!("    {}{by}", arguments_text(&example.arguments)));
            line(format!("      old {}", end_text(&example.old)));
            line(format!("      new {}", end_text(&example.new)));
        }
        if let Some(stop) = &entry.other_stop {
            let arguments = arguments_text(&stop.arguments);
            line(format!("    both stop for different reasons {arguments}"));
            line(format!("      old {}", end_text(&stop.old)));
            line(format!("      new {}", end_text(&stop.new)));
        }
        for change in &entry.contract_changes {
            let calls = calls_text(change.calls.unwrap_or_default());
            line(format!(
                "    contract: only the {} version accepts {calls}, the first {}",
                change.version,
                arguments_text(&change.arguments)
            ));
        }
        let over = entry.calls_over_limit;
        if over > 0 && entry.result != FunctionResult::NotCompared {
            let calls = calls_text(over);
            let verb = if over == 1 { "has" } else { "have" };
            let limit = report.max_steps;
            line(format!("    {calls} {verb} more than {limit} steps"));
        }
        if let Some(once) = &entry.ended_once {
            line(format!(
                "    only the {} version ended {} within {} steps (`--max-steps` allows more)",
                once.version,
                arguments_text(&once.arguments),
                report.max_steps
            ));
        }
        if entry.unknown_calls > 0 && entry.result != FunctionResult::NotCompared {
            line(format!(
                "    {} did not say anything: a run does not know an operation or the result",
                calls_text(entry.unknown_calls)
            ));
        }
    }
    if let Some(reason) = report.solver.reason.as_ref().filter(|_| compared > 0) {
        line(format!(
            "solver: z3 did not run, so nothing is proved: {reason}"
        ));
    } else if report.solver.ran {
        line("solver: z3 ran".to_string());
    }
    for note in &report.notes {
        line(format!("note: {note}"));
    }
    out
}

fn calls_text(calls: usize) -> String {
    match calls {
        1 => "1 call".to_string(),
        calls => format!("{calls} calls"),
    }
}

fn arguments_text(arguments: &[TriedValue]) -> String {
    let arguments = arguments.iter();
    let arguments = arguments.map(|it| (it.name.clone(), it.value.clone()));
    let arguments = arguments.collect::<Vec<_>>();
    match arguments.is_empty() {
        true => "without arguments".to_string(),
        false => format!("for {}", list(&arguments)),
    }
}

fn end_text(end: &CallEnd) -> String {
    match end {
        CallEnd::Returns(value) => format!("returns `{value}`"),
        CallEnd::Stops(reason) => format!("stops: {reason}"),
    }
}
