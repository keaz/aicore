//! Functions that fail when they run (`E4026` to `E4028`).
//!
//! `liyana check` runs the functions of the checked package that have no effects, with a few
//! small arguments, in [`solver::evaluate`]. It reports three things:
//!
//! - a function without parameters always stops the program (`E4026`);
//! - a function returns a result that breaks its own `ensures` (`E4027`);
//! - a function stops for each tried call (`E4028`).
//!
//! A function that stops for some of the calls is no error: it can have a condition that
//! nobody wrote down. `liyana check --show-panics` has these functions, and the reason for
//! each function that did not run. Nothing here says that a function is right.
//!
//! The limits are numbers of steps and no time, so a check ends in the same way on each
//! computer.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use super::solver::arguments::{values_of, Known, Values, MAX_LENGTH};
use super::solver::evaluate::{try_call, Broken, Outcome, Owner, Reason, Stopped, Value, Why};
use super::solver::in_parallel;
use super::solver::list;
use super::solver::program::{Data, KnownTypes, Type, TypeArgs, TypedProgram};
use super::solver::search::choices;
use super::{text, with_place, SourceFiles};
use crate::ast::decode_internal_const;
use crate::diagnostics::{shown_text, Diagnostic, TriedCall, TriedValue};
use crate::driver::{sort_diagnostics, FrontendOutput};
use crate::ir;
use crate::ownership::{base_of, type_args};

/// How much work the calls of a function may do. A run counts its work in steps and not in
/// time, so that a check ends the same way on each machine.
struct Budget {
    /// The most steps of one call.
    of_call: u32,
    /// What is left for all calls.
    left: u64,
}

impl Budget {
    /// For a function without parameters, which gets one call.
    const ONE_CALL: Self = Self::new(20_000, 20_000);
    /// Short values find a mistake early. More steps would make a check slower and find
    /// nothing more in the packages that the limit was measured with.
    const SHORT_VALUES: Self = Self::new(2_000, 5_000);
    /// For the few functions that stopped in each call with short values.
    const LONG_VALUES: Self = Self::new(20_000, 100_000);

    const fn new(of_call: u32, left: u64) -> Self {
        Self { of_call, left }
    }
}

/// Into how many parts the threads of a check divide the functions.
const GROUPS: usize = 64;
/// The most calls of one function with short values, and then with long ones.
const MAX_CALLS: usize = 200;

/// After so many calls without a single known end, the function gets no more calls.
const MAX_UNKNOWN: usize = 20;
/// So many calls have to stop before "each tried call stops" says something.
const MIN_CALLS: usize = 8;
/// The longest text of a value in a message.
const MAX_TEXT: usize = 200;

/// What the runs of one function have shown, for `liyana check --show-panics`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Trial {
    pub function: String,
    pub file: String,
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub result: TrialResult,
    /// The calls that the `requires` clauses allow.
    pub calls: usize,
    /// How many of them stop the program or break `ensures`.
    pub failed: usize,
    /// The first of these.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<TriedCall>,
    /// Why the function did not run, or why the calls say nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrialResult {
    /// An error: each call stops.
    AlwaysStops,
    /// An error: a call breaks `ensures` of the function.
    BreaksEnsures,
    /// Some calls stop, or all of the few.
    CanStop,
    /// No tried call stops. Another one can.
    NoneStops,
    NotTried,
}

/// A call that fails.
struct Failed<'p> {
    args: Vec<Value>,
    stopped: Stopped<'p>,
}

/// The calls of one function.
#[derive(Default)]
struct Calls<'p> {
    accepted: usize,
    failed: Vec<Failed<'p>>,
    /// Calls whose end is not known, and whether a limit is the reason.
    unknown: usize,
    is_limited: bool,
}

/// Runs the functions of the package of the entry file, which has no errors apart from
/// those of the solver, and adds the errors to the diagnostics. The functions in `known` ran
/// for another program of the same check.
pub fn check_by_running(front: &mut FrontendOutput, known: &[Trial]) -> Vec<Trial> {
    let (found, trials) = run_functions(front, known);
    front.diagnostics.extend(found);
    sort_diagnostics(&mut front.diagnostics);
    trials
}

fn run_functions(front: &FrontendOutput, known: &[Trial]) -> (Vec<Diagnostic>, Vec<Trial>) {
    let files = SourceFiles {
        program: &front.ir,
        file: &front.file,
        item_modules: Some(&front.item_modules),
        module_files: Some(&front.module_files),
    };
    let mut functions = Vec::new();
    for (index, _) in front.package_items() {
        let Some(item) = front.ir.items.get(index) else {
            continue;
        };
        let file = files.of_item(index);
        functions.extend(item.functions_with_code().iter().map(|func| (func, file)));
    }
    let own = functions.iter().map(|(func, _)| func.symbol);
    let own = own.collect::<BTreeSet<_>>();
    let known = known.iter().map(|it| (it.file.as_str(), it.start));
    let known = known.collect::<BTreeSet<_>>();
    functions.retain(|(func, file)| !known.contains(&(*file, super::head_of(func).start)));
    let package = Package {
        front,
        files,
        own,
        program: OnceLock::new(),
    };
    // The functions of a group have many types in common.
    let groups = functions.chunks((functions.len() / GROUPS).max(8));
    let results = in_parallel(&groups.collect::<Vec<_>>(), |group| {
        let mut run = Trials::new(&package);
        let functions = group.iter();
        let trials = functions.filter_map(|(func, file)| run.try_function(func, file));
        (trials.collect::<Vec<_>>(), run.errors)
    });
    let (trials, errors): (Vec<_>, Vec<_>) = results.into_iter().unzip();
    let trials = trials.into_iter().flatten().collect();
    let mut errors = errors.into_iter().flatten().collect::<Vec<_>>();
    // Two functions can stop at the same place. The error is for the inner one.
    errors.sort_by_key(|error| error.depth);
    let mut places = BTreeSet::new();
    errors.retain(|error| places.insert(error.place.clone()));
    let diagnostics = errors.into_iter().map(|error| error.diagnostic).collect();
    (diagnostics, trials)
}

/// How a call of [`run_without_arguments`] ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunEnd {
    /// The result, as a literal of the language. A text has no quotes.
    Returned(String),
    /// The start of the message of the built program.
    Stopped(String),
    /// The run met something that it does not know.
    Unknown,
    /// The run had too many steps.
    Limit,
}

/// Runs each function of the package whose name starts with `prefix` and that has no
/// parameters. A test compares the results with those of the built program.
pub fn run_without_arguments<'p>(front: &'p FrontendOutput, prefix: &str) -> Vec<(String, RunEnd)> {
    let program = TypedProgram::new(&front.ir, &front.typecheck);
    let items = front.package_items();
    let functions = items.flat_map(|(index, _)| front.ir.items[index].functions());
    let functions = functions.filter(|it| it.name.starts_with(prefix) && it.params.is_empty());
    let mut known = KnownTypes::default();
    let mut run = |func: &'p ir::Function| {
        let (outcome, _) = try_call(&program, func, &[], Budget::ONE_CALL.of_call, &mut known);
        match outcome {
            Outcome::Returned(Value::Text(text)) => RunEnd::Returned(text),
            Outcome::Returned(value) => {
                let text = value.text();
                text.map_or(RunEnd::Unknown, RunEnd::Returned)
            }
            Outcome::Stopped(stopped) => RunEnd::Stopped(match &stopped.why {
                Why::Panic(reason) => reason.code(),
                Why::Broken(broken) => {
                    let kind = match broken.owner {
                        Owner::Requires(_) => "requires",
                        Owner::Ensures(_) => "ensures",
                        Owner::Invariant(_) => "invariant",
                        Owner::Loop => "loop_invariant",
                        Owner::Measure => "decreases",
                    };
                    format!("contract_violation{{kind:{kind}")
                }
            }),
            Outcome::Limit => RunEnd::Limit,
            Outcome::Refused | Outcome::Unknown => RunEnd::Unknown,
        }
    };
    functions
        .map(|func| (func.name.clone(), run(func)))
        .collect()
}

struct Error {
    diagnostic: Diagnostic,
    /// The number of open calls at the place.
    depth: usize,
    place: (String, usize, usize),
}

struct Package<'p> {
    front: &'p FrontendOutput,
    files: SourceFiles<'p>,
    /// The functions of the package.
    own: BTreeSet<ir::SymbolId>,
    /// Only a program with a function that can run needs it.
    program: OnceLock<TypedProgram<'p>>,
}

/// Why nobody runs `func`. `None` for a function that is no code of its own.
pub(crate) fn reason_to_skip(func: &ir::Function) -> Option<Result<(), String>> {
    let is_const = func.is_const || decode_internal_const(&func.name).is_some();
    let is_written = matches!(
        func.default_method,
        ir::DefaultMethod::None | ir::DefaultMethod::Body
    );
    if is_const || !is_written || func.is_extern || func.is_intrinsic {
        return None;
    }
    let is_test = |attr: &crate::ast::Attribute| {
        matches!(attr.name.as_str(), "test" | "property" | "should_panic")
    };
    let reason = if func.attrs.iter().any(is_test) {
        "it is a test".to_string()
    } else if func.is_async {
        "it is `async`".to_string()
    } else if func.is_unsafe {
        "it is `unsafe`".to_string()
    } else if !func.generics.is_empty() || !func.effect_variables.is_empty() {
        "it has type parameters".to_string()
    } else if !func.effects.is_empty() || !func.capabilities.is_empty() {
        let effects = func.effects.iter().chain(&func.capabilities);
        let effects = effects.map(|it| format!("`{it}`")).collect::<BTreeSet<_>>();
        let effects = effects.into_iter().collect::<Vec<_>>().join(", ");
        format!("it has effects: {effects}")
    } else if func.params.iter().any(|param| param.mutable_receiver) {
        "it changes its receiver".to_string()
    } else {
        return Some(Ok(()));
    };
    Some(Err(reason))
}

struct Trials<'p, 'a> {
    package: &'a Package<'p>,
    known: KnownTypes<'p>,
    errors: Vec<Error>,
}

impl<'p, 'a> Trials<'p, 'a> {
    fn new(package: &'a Package<'p>) -> Self {
        Self {
            package,
            known: KnownTypes::default(),
            errors: Vec::new(),
        }
    }

    fn try_function(&mut self, func: &'p ir::Function, file: &'p str) -> Option<Trial> {
        let head = super::head_of(func);
        let trial = |result, reason: Option<String>| Trial {
            function: shown_text(func.name.clone()),
            file: file.to_string(),
            start: head.start,
            end: head.end,
            line: 0,
            result,
            calls: 0,
            failed: 0,
            example: None,
            reason,
        };
        let not_tried = |reason: String| Some(trial(TrialResult::NotTried, Some(reason)));
        if let Err(reason) = reason_to_skip(func)? {
            return not_tried(reason);
        }
        // The solver has an error in this function already.
        let is_inside = |diagnostic: &Diagnostic| {
            diagnostic.is_error()
                && diagnostic.spans.first().is_some_and(|at| {
                    at.file == file && at.start >= func.span.start && at.end <= func.span.end
                })
        };
        if self.package.front.diagnostics.iter().any(is_inside) {
            return not_tried("it has another error".to_string());
        }
        let calls = match self.calls_of(func) {
            Ok(calls) => calls,
            Err(reason) => return not_tried(reason),
        };
        let mut trial = trial(TrialResult::NoneStops, None);
        trial.calls = calls.0.accepted;
        trial.failed = calls.0.failed.len();
        let (calls, is_certain) = calls;
        let own_ensures = calls.failed.iter().find(|failed| {
            let Why::Broken(broken) = &failed.stopped.why else {
                return false;
            };
            // Another call of the function is open when the depth is larger.
            matches!(broken.owner, Owner::Ensures(it) if std::ptr::eq(it, func))
                && failed.stopped.places.len() == 1
        });
        if let Some(failed) = own_ensures {
            trial.result = TrialResult::BreaksEnsures;
            trial.example = Some(tried_call(func, failed));
            self.report("E4027", func, failed);
            return Some(trial);
        }
        let Some(first) = calls.failed.first() else {
            if calls.accepted == 0 || calls.unknown == calls.accepted {
                trial.result = TrialResult::NotTried;
                trial.reason = Some(match (calls.accepted, calls.is_limited) {
                    (0, _) => "`requires` allows none of the tried arguments".to_string(),
                    (_, true) => "the calls need too many steps".to_string(),
                    (_, false) => "it uses something that a run in `liyana check` cannot do".into(),
                });
            }
            return Some(trial);
        };
        trial.example = Some(tried_call(func, first));
        trial.result = TrialResult::CanStop;
        if is_certain {
            trial.result = TrialResult::AlwaysStops;
            let code = match func.params.is_empty() {
                true => "E4026",
                false => "E4028",
            };
            self.report(code, func, first);
        }
        Some(trial)
    }

    fn typed_program(&self) -> &'a TypedProgram<'p> {
        let front = self.package.front;
        let program = &self.package.program;
        program.get_or_init(|| TypedProgram::new(&front.ir, &front.typecheck))
    }

    /// The calls of `func`, and whether they say that each call stops.
    fn calls_of(&mut self, func: &'p ir::Function) -> Result<(Calls<'p>, bool), String> {
        let mut calls = Calls::default();
        if func.params.is_empty() {
            let mut budget = Budget::ONE_CALL;
            self.call(func, Vec::new(), &mut calls, &mut budget);
            let is_certain = !calls.failed.is_empty();
            return Ok((calls, is_certain));
        }
        let program = self.typed_program();
        let types = types_of(program, func)?;
        let known = Known::of_functions(&[(program, func)]);
        let no_values = |name| format!("`liyana check` makes no values of the type `{name}`");
        let short = values_for(program, &self.known, func, &known, false).map_err(no_values)?;
        let lists = short.iter().map(|it| it.values.clone()).collect::<Vec<_>>();
        let count = lists
            .iter()
            .fold(1usize, |all, it| all.saturating_mul(it.len()));
        let mut budget = Budget::SHORT_VALUES;
        for args in choices(&lists, MAX_CALLS) {
            if !self.call(func, args, &mut calls, &mut budget) {
                break;
            }
            // The function needs something that a run cannot do.
            if calls.unknown == MAX_UNKNOWN && calls.accepted == calls.unknown {
                break;
            }
        }
        let all_stop = |calls: &Calls| {
            let ends = calls.accepted == calls.failed.len();
            ends && calls.accepted > 0 && !calls.is_limited
        };
        if !all_stop(&calls) {
            return Ok((calls, false));
        }
        let are_all = count <= MAX_CALLS && short.iter().all(|it| it.are_all);
        if are_all {
            return Ok((calls, true));
        }
        // It looks as if each call stops. So try harder to find one that does not.
        if !self.can_be_certain(&types, &known) {
            return Ok((calls, false));
        }
        let long = values_for(program, &self.known, func, &known, true).map_err(no_values)?;
        let mut budget = Budget::LONG_VALUES;
        for args in more_choices(&long) {
            if !self.call(func, args, &mut calls, &mut budget) || !all_stop(&calls) {
                return Ok((calls, false));
            }
        }
        let is_certain = all_stop(&calls) && have_one_reason(&calls.failed);
        Ok((calls, is_certain))
    }

    /// Calls `func` with `args`. `false` when the function has no more steps.
    fn call(
        &mut self,
        func: &'p ir::Function,
        args: Vec<Value>,
        calls: &mut Calls<'p>,
        budget: &mut Budget,
    ) -> bool {
        let left = budget.left;
        if left == 0 {
            calls.is_limited = true;
            return false;
        }
        let most = u32::try_from(left).map_or(budget.of_call, |it| it.min(budget.of_call));
        let (outcome, used) = try_call(self.typed_program(), func, &args, most, &mut self.known);
        // The start of a call is work too.
        let used = u64::from(used) + 10;
        budget.left = budget.left.saturating_sub(used);
        match outcome {
            Outcome::Refused => return true,
            Outcome::Returned(_) => {}
            Outcome::Stopped(stopped) => calls.failed.push(Failed { args, stopped }),
            Outcome::Limit => {
                calls.unknown += 1;
                calls.is_limited = true;
            }
            Outcome::Unknown => calls.unknown += 1,
        }
        calls.accepted += 1;
        true
    }

    /// Whether the tried values can stand for all values of `types`. A text or a list in a
    /// list has too many forms, and a number that is larger than each tried length can be
    /// a length.
    fn can_be_certain(&self, types: &[Type], known: &Known) -> bool {
        let mut has_list = false;
        let is_simple = types
            .iter()
            .all(|ty| self.is_simple(ty, false, 0, &mut has_list));
        is_simple && (!has_list || known.largest <= MAX_LENGTH)
    }

    fn is_simple(&self, ty: &Type, is_in_list: bool, depth: usize, has_list: &mut bool) -> bool {
        let program = self.typed_program();
        match ty {
            Type::Int(_) | Type::Bool | Type::Unit | Type::Never => true,
            _ if depth > 4 => false,
            Type::Data(name) => {
                let parts: Vec<Type> = match program.data(name) {
                    Data::Struct { fields, .. } => fields.into_iter().map(|it| it.1).collect(),
                    Data::Enum(variants) => variants.into_iter().filter_map(|it| it.1).collect(),
                };
                let mut parts = parts.iter();
                parts.all(|ty| self.is_simple(ty, is_in_list, depth + 1, has_list))
            }
            Type::Other(name) if base_of(name) == "Vec" => {
                *has_list = true;
                let element = type_args(name).into_iter().next();
                let element = element.map(|it| program.type_named(&it, &TypeArgs::new()));
                !is_in_list
                    && element.is_some_and(|ty| self.is_simple(&ty, true, depth + 1, has_list))
            }
            Type::Other(name) => &**name != "String",
        }
    }

    /// Adds the error `code` for the call `failed` of `func`.
    fn report(&mut self, code: &str, func: &'p ir::Function, failed: &Failed<'p>) {
        let places = &failed.stopped.places;
        let is_own = |func: Option<&ir::Function>| {
            func.is_some_and(|it| self.package.own.contains(&it.symbol))
        };
        // The error is at the innermost place in the package.
        let index = places.iter().rposition(|place| is_own(place.func));
        let (Some(index), Some(inner)) = (index, places.last()) else {
            return;
        };
        let (at, outer) = (&places[index], &places[0]);
        let file_of = |func: Option<&ir::Function>| {
            func.map_or(self.package.files.file, |it| {
                self.package.files.of_symbol(it.symbol)
            })
        };
        let file = file_of(at.func).to_string();
        let call = tried_call(func, failed);
        let name = &func.name;
        let args = call.arguments.iter();
        let args = args.map(|it| (it.name.clone(), it.value.clone()));
        let args = list(&args.collect::<Vec<_>>());
        let reason = call.reason.clone().unwrap_or_default();
        let (message, help) = match code {
            "E4026" => (
                format!("'{name}' always stops the program: {reason}"),
                "change the code that leads to this place, so that '{}' can return",
            ),
            "E4027" => {
                let result = call.result.as_ref();
                let result = result.map_or(String::new(), |it| format!(": it returns `{it}`"));
                let args = match func.params.is_empty() {
                    true => String::new(),
                    false => format!(" for {args}"),
                };
                let clause = match &failed.stopped.why {
                    Why::Broken(broken) => text::expr(broken.clause),
                    Why::Panic(_) => String::new(),
                };
                (
                    format!("'{name}' breaks its own `ensures {clause}`{args}{result}"),
                    "return another value on this path, exclude these arguments with `requires`, \
                     or change the clause",
                )
            }
            _ => (
                format!(
                    "'{name}' stops the program for each argument that `liyana check` tried, such \
                     as {args}: {reason}"
                ),
                "change the code that leads to this place, or say with `requires` which \
                 arguments '{}' accepts",
            ),
        };
        let help = help.replace("{}", name);
        let mut diagnostic = Diagnostic::error(code, message, &file, at.span).with_help(help);
        if index > 0 {
            let label = format!("'{name}' gets there from this call");
            diagnostic = with_place(diagnostic, file_of(outer.func), outer.span, &label);
        }
        if index + 1 < places.len() {
            let label = "the program stops here";
            diagnostic = with_place(diagnostic, file_of(inner.func), inner.span, label);
        }
        if let ("E4027", Why::Broken(broken)) = (code, &failed.stopped.why) {
            let label = "the clause that is false";
            diagnostic = with_place(diagnostic, &file, broken.clause.span, label);
        }
        diagnostic.tried_call = Some(Box::new(call));
        self.errors.push(Error {
            place: (file, at.span.start, at.span.end),
            depth: places.len(),
            diagnostic,
        });
    }
}

/// The types of the parameters of `func`, or the reason why no run can have values of them.
pub(super) fn types_of(program: &TypedProgram, func: &ir::Function) -> Result<Vec<Type>, String> {
    if func.params.iter().any(|param| program.can_drop(param.ty)) {
        return Err("a parameter has a `drop` method".to_string());
    }
    let types = func.params.iter();
    let types = types.map(|param| program.type_with_id(param.ty, &TypeArgs::new()));
    Ok(types.collect())
}

/// The values for each parameter of `func`. The error is the name of a type without values.
pub(super) fn values_for<'p>(
    program: &TypedProgram<'p>,
    types: &KnownTypes<'p>,
    func: &ir::Function,
    known: &Known,
    is_long: bool,
) -> Result<Vec<Values>, String> {
    let values = func.params.iter().map(|param| {
        let ty = program.type_with_id(param.ty, &TypeArgs::new());
        let values = values_of(program, types, &ty, known, is_long);
        values.ok_or_else(|| program.name_with_id(param.ty, &TypeArgs::new()))
    });
    values.collect()
}

/// More calls after the first ones: each value of each parameter, together with one of the
/// first two values or the last value of the others.
pub(super) fn more_choices(values: &[Values]) -> Vec<Vec<Value>> {
    let nth = |values: &Values, place: usize| {
        let value = values.values.get(place).or(values.values.last());
        value.cloned().unwrap_or(Value::Any)
    };
    let mut calls = Vec::new();
    for (index, own) in values.iter().enumerate() {
        for others in [0, 1, usize::MAX] {
            for value in &own.values {
                let args = values.iter().enumerate().map(|(place, it)| match place {
                    place if place == index => value.clone(),
                    _ => nth(it, others),
                });
                calls.push(args.collect());
            }
        }
    }
    let lists = values
        .iter()
        .map(|it| it.values.clone())
        .collect::<Vec<_>>();
    calls.extend(choices(&lists, MAX_CALLS));
    calls
}

/// Whether at least [`MIN_CALLS`] calls stop at the same place and for a reason that other
/// values keep. A call with very large numbers can stop earlier at an overflow, which says
/// nothing about the place.
fn have_one_reason(failed: &[Failed]) -> bool {
    let place = |failed: &Failed| {
        let places = failed.stopped.places.iter();
        let places = places.map(|it| (it.func.map(|func| func.symbol), it.span.start, it.span.end));
        places.collect::<Vec<_>>()
    };
    let is_overflow = |failed: &Failed| {
        let why = &failed.stopped.why;
        matches!(
            why,
            Why::Panic(Reason::Overflow { .. } | Reason::Negation { .. })
        )
    };
    // How far an index is behind the end. A longer list has an element there, unless the
    // index moves with the length.
    let distance = |failed: &Failed| match &failed.stopped.why {
        Why::Panic(Reason::Index {
            found: Some((index, length)),
        }) if !index.is_negative() => Some(index.magnitude().saturating_sub(*length as u128)),
        _ => None,
    };
    let Some(first) = failed.first() else {
        return false;
    };
    let at = place(first);
    let (here, elsewhere): (Vec<_>, Vec<_>) = failed.iter().partition(|it| place(it) == at);
    here.len() >= MIN_CALLS
        && here.iter().all(|it| distance(it) == distance(first))
        && elsewhere.into_iter().all(is_overflow)
}

/// `failed` for the JSON output.
fn tried_call(func: &ir::Function, failed: &Failed) -> TriedCall {
    let result = match &failed.stopped.why {
        Why::Panic(_) => None,
        Why::Broken(broken) => {
            let is_own = matches!(broken.owner, Owner::Ensures(it) if std::ptr::eq(it, func));
            let result = broken.names.iter().rfind(|(name, _)| name == "result");
            result.filter(|_| is_own).map(|(_, value)| shown(value))
        }
    };
    TriedCall {
        function: shown_text(func.name.clone()),
        arguments: shown_arguments(func, &failed.args),
        result,
        reason: Some(reason_of(&failed.stopped)),
    }
}

pub(super) fn shown_arguments(func: &ir::Function, args: &[Value]) -> Vec<TriedValue> {
    let arguments = func.params.iter().zip(args);
    let arguments = arguments.map(|(param, value)| TriedValue {
        name: param.name.clone(),
        value: shown(value),
    });
    arguments.collect()
}

/// Why the program stops, as it is in a message after "it stops:".
pub(super) fn reason_of(stopped: &Stopped) -> String {
    shown_text(match &stopped.why {
        Why::Panic(reason) => reason.to_string(),
        Why::Broken(broken) => broken_reason(broken),
    })
}

pub(super) fn shown(value: &Value) -> String {
    let text = shown_text(value.text().unwrap_or_else(|| "..".to_string()));
    match text.chars().count() > MAX_TEXT {
        true => {
            let start = text.chars().take(MAX_TEXT).collect::<String>();
            format!("{start}..")
        }
        false => text,
    }
}

fn broken_reason(broken: &Broken) -> String {
    let clause = text::expr(broken.clause);
    match broken.owner {
        Owner::Requires(func) => {
            format!("'{}' requires `{clause}`, which is false here", func.name)
        }
        Owner::Ensures(func) => format!("the result of '{}' breaks `ensures {clause}`", func.name),
        Owner::Invariant(def) => {
            let kind = super::clause_of(def);
            let clause = text::in_type(def, clause);
            format!("the {kind} `{clause}` of '{}' is false here", def.name)
        }
        Owner::Loop => format!("the `invariant {clause}` of the loop is false"),
        Owner::Measure => format!("`decreases {clause}` does not get smaller"),
    }
}

/// The lines of `liyana check --show-panics`.
pub fn render(trials: &[Trial]) -> String {
    let mut text = String::new();
    let mut line = |line: String| {
        text.push_str(&line);
        text.push('\n');
    };
    let count = |result: TrialResult| trials.iter().filter(|it| it.result == result).count();
    let not_tried = count(TrialResult::NotTried);
    let ran = trials.len() - not_tried;
    let functions = if ran == 1 { "function" } else { "functions" };
    line(format!(
        "panics: {ran} {functions} ran, {not_tried} did not"
    ));
    for trial in trials {
        let place = format!("{}:{}: '{}'", trial.file, trial.line, trial.function);
        let example = trial.example.as_ref().map(|call| {
            let args = call.arguments.iter();
            let args = args.map(|it| (it.name.clone(), it.value.clone()));
            let args = args.collect::<Vec<_>>();
            let reason = call.reason.as_deref().unwrap_or_default();
            match args.is_empty() {
                true => format!(": {reason}"),
                false => format!(", for {}: {reason}", list(&args)),
            }
        });
        let example = example.unwrap_or_default();
        let (failed, calls) = (trial.failed, trial.calls);
        line(match trial.result {
            TrialResult::AlwaysStops => format!("  {place} always stops{example}"),
            TrialResult::BreaksEnsures => format!("  {place} breaks `ensures`{example}"),
            TrialResult::CanStop => {
                format!("  {place} stops in {failed} of {calls} calls{example}")
            }
            TrialResult::NoneStops => format!("  {place} stops in none of {calls} calls"),
            TrialResult::NotTried => {
                let reason = trial.reason.as_deref().unwrap_or_default();
                format!("  {place} did not run: {reason}")
            }
        });
    }
    line("A function that stops in no call here can still stop for other arguments.".to_string());
    text
}

/// The place of a function head as the reader counts lines.
pub fn attach_lines(trials: &mut [Trial], mut source_of: impl FnMut(&str) -> String) {
    let mut files: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for trial in trials {
        let ends = files.entry(trial.file.clone()).or_insert_with(|| {
            let source = source_of(&trial.file);
            source.match_indices('\n').map(|(at, _)| at).collect()
        });
        trial.line = 1 + ends.partition_point(|end| *end < trial.start);
    }
}
