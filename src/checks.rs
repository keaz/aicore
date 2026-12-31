//! The report of the places that can stop a program: `liyana check --show-checks`.
//!
//! A program checks an index, an addition and a `requires` clause when it runs. The report
//! says which of these checks the compiler proves, and for each other one what is missing.
//! The proofs are in `contracts::places`. They need no other program and no time limit, so
//! the answers are the same on each computer.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

use serde::Serialize;

use crate::ast;
use crate::contracts::places::{places_of, Kind, Place, State};
use crate::cost::report::{one_line_from, Files};
use crate::diagnostics::{Diagnostic, Lines};
use crate::driver::FrontendOutput;
use crate::ir;
use crate::package_loader::{source_text, ON_DISK};
use crate::panic_setting::{accepted_for, Judge, PanicSetting, Product};
use crate::program_tests::is_test;
use crate::type_names::{shown_in, written};

/// The version of the form of the report.
pub const SCHEMA_VERSION: &str = "1.0";

/// The depth of a place in the JSON: `{"programs": [{"functions": [{"places": [{`.
const PLACE_DEPTH: usize = 7;
/// The longest text of the source in a line of the report.
const MAX_SOURCE: usize = 60;

/// The answer for an open place that the function accepts with `#[may_panic(..)]`.
pub(crate) const ACCEPTED: &str = "accepted";

/// Which places the report has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// Those that the compiler does not prove, also when a function accepts them.
    Open,
    All,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub schema_version: &'static str,
    pub phase: &'static str,
    /// The program has no errors. An open place is no error.
    pub ok: bool,
    pub compiler_version: &'static str,
    pub form: Form,
    pub diagnostics: Vec<Diagnostic>,
    /// `null` when the program has errors.
    pub programs: Option<Vec<ProgramChecks>>,
}

/// The functions of one entry file. A function that several programs of a package have is
/// only in the first one.
#[derive(Debug, Clone, Serialize)]
pub struct ProgramChecks {
    /// Empty for a file outside of a package.
    pub package: String,
    pub input: String,
    /// The number of places of each kind, also of those that the report leaves out.
    pub counts: BTreeMap<&'static str, Counts>,
    /// The functions for `liyana test`, which the report leaves out.
    pub tests_left_out: usize,
    /// `[checks]` of `liyana.toml`. `null` without it.
    pub setting: Option<Setting>,
    pub functions: Vec<FunctionChecks>,
}

/// What a package with `[checks] panic = ".."` says, and what this means for the program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Setting {
    /// `warn` or `deny`.
    pub panic: &'static str,
    /// The package has a `main` function, so a proof with an invariant is enough. It holds for
    /// this program only, and not for another one that uses the package.
    pub is_program: bool,
    /// The number of places that `deny` does not allow.
    pub refused: usize,
    /// The packages in the program without `panic = "deny"`, other than `std`.
    pub dependencies_that_can_stop: Vec<String>,
    /// The packages with `panic = "deny"` whose proofs count on an invariant that this program,
    /// or a program that uses this package, can break.
    pub dependencies_with_lost_proofs: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct Counts {
    pub proved: usize,
    /// The program never gets there, so the place cannot stop it.
    pub not_reached: usize,
    /// Proved when the invariants of structs from other code are true, see
    /// [`PlaceEntry::relies_on`]. They are not in `proved`.
    pub proved_with_invariant: usize,
    /// Counters that need more than 100 years to overflow. This is no proof.
    pub counter: usize,
    /// Not proved, and the function has a `#[may_panic(..)]` for this kind.
    pub accepted: usize,
    pub open: usize,
    /// How many of the proved places of the kind `overflow` have no check in the program, see
    /// [`PlaceEntry::has_check`]. They are in the other numbers too.
    pub without_check: usize,
}

impl Counts {
    pub(crate) fn add(&mut self, other: Counts) {
        self.proved += other.proved;
        self.not_reached += other.not_reached;
        self.proved_with_invariant += other.proved_with_invariant;
        self.counter += other.counter;
        self.accepted += other.accepted;
        self.open += other.open;
        self.without_check += other.without_check;
    }

    fn all(self) -> usize {
        let proved = self.proved + self.not_reached + self.proved_with_invariant;
        proved + self.counter + self.accepted + self.open
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FunctionChecks {
    /// The module and the name: `shop::Order::total`.
    pub key: String,
    pub file: String,
    pub line: usize,
    /// The function is so large that the compiler did not look at all of it. The places
    /// without an answer are open.
    pub is_too_large: bool,
    pub places: Vec<PlaceEntry>,
    #[serde(skip)]
    declared_at: DeclaredAt,
    /// Also of the places that the report leaves out.
    #[serde(skip)]
    pub(crate) counts: BTreeMap<Kind, Counts>,
}

/// The file of a function, its start there, and its name.
type DeclaredAt = (String, usize, String);

/// The functions that a report has already. The programs of a package share most of their
/// functions, and the first program of a function has its places.
#[derive(Debug, Default)]
pub struct Reported(BTreeSet<DeclaredAt>);

#[derive(Debug, Clone, Serialize)]
pub struct PlaceEntry {
    pub kind: &'static str,
    /// Which one of the kind, such as `map key`.
    #[serde(skip_serializing_if = "str::is_empty")]
    pub detail: &'static str,
    /// The number of the place among those of its kind in the function, from 1.
    pub number: usize,
    pub answer: &'static str,
    /// Whether the program checks the place when it runs. Only for the kind `overflow`: a
    /// build leaves out the checks of some proved operations.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_check: Option<bool>,
    pub line: usize,
    pub column: usize,
    /// The first line of the place in the source.
    pub source: String,
    /// The structs whose invariants the proof counts on, although the function did not make
    /// or change the value itself.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub relies_on: Vec<String>,
    /// Why the function accepts the place, from its `#[may_panic(..)]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The conditions that the compiler does not prove.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    /// What the compiler knows about the values in them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub known: Vec<String>,
}

impl Report {
    /// `programs` is `None` when the program has errors.
    pub fn new(
        form: Form,
        programs: Option<Vec<ProgramChecks>>,
        diagnostics: Vec<Diagnostic>,
    ) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            phase: "show-checks",
            ok: programs.as_ref().is_some_and(|programs| {
                let mut settings = programs.iter().filter_map(|it| it.setting.as_ref());
                settings.all(|it| it.refused == 0)
            }),
            compiler_version: env!("CARGO_PKG_VERSION"),
            form,
            diagnostics,
            programs: programs.map(|programs| {
                let programs = programs.into_iter();
                programs.map(|it| it.in_form(form)).collect()
            }),
        }
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        one_line_from(PLACE_DEPTH, self)
    }
}

impl ProgramChecks {
    /// Counts the places, and leaves out those that `form` does not have.
    fn in_form(mut self, form: Form) -> Self {
        for function in &mut self.functions {
            for (kind, counts) in &function.counts {
                self.counts.entry(kind.name()).or_default().add(*counts);
            }
            if form == Form::Open {
                let is_open = |it: &PlaceEntry| [State::Open.name(), ACCEPTED].contains(&it.answer);
                function.places.retain(is_open);
            }
        }
        self.functions.retain(|it| !it.places.is_empty());
        self
    }
}

/// The functions of the package that the report is about, each with the number of its item, and
/// how many tests it leaves out.
pub(crate) fn functions_with_places(
    front: &FrontendOutput,
) -> (Vec<(&ir::Function, usize)>, usize) {
    let is_own = |module: &str| front.resolution.is_module_of_entry_package(module);
    functions_of(front, |module| module.is_none_or(is_own))
}

/// The functions of the modules that `wants` names, each with the number of its item, and how
/// many tests are not among them.
pub(crate) fn functions_of(
    front: &FrontendOutput,
    wants: impl Fn(Option<&str>) -> bool,
) -> (Vec<(&ir::Function, usize)>, usize) {
    let mut tests_left_out = 0;
    let mut functions: Vec<(&ir::Function, usize)> = Vec::new();
    for (index, item) in front.ir.items.iter().enumerate() {
        let module = front.item_modules.get(index).and_then(Option::as_ref);
        let module = module.map(|module| module.join("."));
        if !wants(module.as_deref()) {
            continue;
        }
        match front.ast.items.get(index) {
            Some(ast::Item::Function(func)) if is_test(&func.attrs) => tests_left_out += 1,
            // The default bodies and the contracts are functions of their own.
            Some(ast::Item::Trait(_)) => {}
            Some(_) => {
                // A method with the default body of its trait is only in the trait.
                let written = item.functions().iter();
                let written = written.filter(|it| it.default_method.is_none());
                functions.extend(written.map(|func| (func, index)));
            }
            None => {
                if let ir::Item::Function(func) = item {
                    if func.default_method.is_function_of_trait() {
                        functions.push((func, index));
                    }
                }
            }
        }
    }
    (functions, tests_left_out)
}

/// Looks for the places in the functions of the package. The program must have no errors.
/// The files have names from the folder `root`.
pub fn program_checks(
    front: &FrontendOutput,
    root: &Path,
    reported: &mut Reported,
) -> ProgramChecks {
    let files = Files::new(front, root);
    let (mut functions, tests_left_out) = functions_with_places(front);
    let own = functions.iter().map(|(func, _)| func.symbol).collect();
    functions.retain(|(func, item)| reported.0.insert(declared_at(front, func, *item)));
    let judge = Judge::of(front, &ON_DISK, Product::Program);
    let (found, refused) = checks_of(front, &files, &own, &functions, judge.as_ref());
    ProgramChecks {
        package: files.package(&front.file),
        input: files.name(&front.file),
        counts: BTreeMap::new(),
        tests_left_out,
        setting: judge.map(|judge| Setting::new(front, &judge, refused)),
        functions: found,
    }
}

fn declared_at(front: &FrontendOutput, func: &ir::Function, item: usize) -> DeclaredAt {
    let file = front.file_of_item(item).to_string();
    (file, func.span.start, written(&func.name).into_owned())
}

/// The functions with a place among `functions`, which are of the package with the functions
/// `own`, and how many of the places `judge` refuses.
pub(crate) fn checks_of(
    front: &FrontendOutput,
    files: &Files,
    own: &BTreeSet<ir::SymbolId>,
    functions: &[(&ir::Function, usize)],
    judge: Option<&Judge>,
) -> (Vec<FunctionChecks>, usize) {
    let items: BTreeMap<_, _> = functions.iter().map(|(it, at)| (it.symbol, *at)).collect();
    let by_symbol: BTreeMap<_, _> = functions.iter().map(|(it, _)| (it.symbol, *it)).collect();
    let mut texts: BTreeMap<&str, String> = BTreeMap::new();
    let mut found = Vec::new();
    let mut refused = 0;
    for checks in places_of(&front.ir, own, functions.iter().map(|(func, _)| *func)) {
        if checks.places.is_empty() {
            continue;
        }
        let (func, item) = (by_symbol[&checks.function], items[&checks.function]);
        let file = front.file_of_item(item);
        let text = texts
            .entry(file)
            .or_insert_with(|| source_text(&ON_DISK, file).unwrap_or_default());
        let lines = Lines::new(text);
        let module = front.item_modules[item].as_ref().map(|it| it.join("."));
        let mut numbers: BTreeMap<Kind, usize> = BTreeMap::new();
        let mut counts: BTreeMap<Kind, Counts> = BTreeMap::new();
        let places = checks.places.into_iter().map(|place| {
            let number = numbers.entry(place.kind).or_default();
            *number += 1;
            let accepted = accepted_for(&func.attrs, place.kind);
            let judge = judge.filter(|_| accepted.is_none());
            refused += usize::from(judge.is_some_and(|it| it.refuses(func, file, &place)));
            let reason = accepted.filter(|_| place.state == State::Open);
            let reason = reason.map(|(_, reason)| reason);
            let of_kind = counts.entry(place.kind).or_default();
            of_kind.add(match reason {
                Some(_) => Counts {
                    accepted: 1,
                    ..Counts::default()
                },
                None => place.state.counts(),
            });
            of_kind.without_check += usize::from(place.has_check == Some(false));
            entry(place, *number, reason, text, &lines, module.as_deref())
        });
        let places = places.collect();
        found.push(FunctionChecks {
            key: key_of(module.as_deref(), &written(&func.name)),
            file: files.name(file),
            line: lines.position(func.span.start).0,
            is_too_large: checks.is_cut,
            places,
            declared_at: declared_at(front, func, item),
            counts,
        });
    }
    found.sort_by(|a, b| {
        let (a, b) = ((&a.file, &a.declared_at), (&b.file, &b.declared_at));
        a.cmp(&b)
    });
    (found, refused)
}

/// The module and the name: `shop::Order::total`.
pub(crate) fn key_of(module: Option<&str>, name: &str) -> String {
    match module {
        Some(module) => format!("{module}::{name}"),
        None => name.to_string(),
    }
}

impl Setting {
    fn new(front: &FrontendOutput, judge: &Judge, refused: usize) -> Self {
        Self {
            panic: judge.setting.name(),
            is_program: judge.counts_on_invariants,
            refused: match judge.setting {
                PanicSetting::Deny => refused,
                PanicSetting::Warn => 0,
            },
            dependencies_that_can_stop: judge.dependencies_that_can_stop(front),
            dependencies_with_lost_proofs: judge.dependencies_with_lost_proofs(front, &ON_DISK),
        }
    }
}

impl State {
    pub(crate) fn name(self) -> &'static str {
        match self {
            State::Proved => "proved",
            State::NotReached => "not_reached",
            State::WithInvariant => "proved_with_invariant",
            State::Counter => "counter",
            State::Open => "open",
        }
    }

    fn counts(self) -> Counts {
        let is = |state| usize::from(self == state);
        Counts {
            proved: is(State::Proved),
            not_reached: is(State::NotReached),
            proved_with_invariant: is(State::WithInvariant),
            counter: is(State::Counter),
            accepted: 0,
            open: is(State::Open),
            without_check: 0,
        }
    }
}

pub(crate) fn entry(
    place: Place,
    number: usize,
    reason: Option<&str>,
    text: &str,
    lines: &Lines,
    module: Option<&str>,
) -> PlaceEntry {
    let (line, column) = lines.position(place.span.start);
    let shown = |texts: Vec<String>| {
        let texts = texts.into_iter();
        texts
            .map(|it| shown_in(&it, module).into_owned())
            .collect::<Vec<_>>()
    };
    let source = text.get(place.span.start..place.span.end);
    PlaceEntry {
        kind: place.kind.name(),
        detail: place.detail,
        number,
        answer: match reason {
            Some(_) => ACCEPTED,
            None => place.state.name(),
        },
        has_check: place.has_check,
        line,
        column,
        source: one_line(source.unwrap_or_default()),
        relies_on: shown(place.relies_on),
        reason: reason.map(str::to_string),
        missing: shown(place.missing),
        known: shown(place.known),
    }
}

/// The first line of `source`, or its start when it is long.
pub(crate) fn one_line(source: &str) -> String {
    let first = source.lines().next().unwrap_or_default().trim_end();
    let mut short: String = first.chars().take(MAX_SOURCE).collect();
    if short.len() < source.trim_end().len() {
        short.push_str(" ..");
    }
    short
}

/// The report as text. The diagnostics are not in it.
pub fn render(report: &Report) -> String {
    let Some(programs) = &report.programs else {
        return "checks: not computed, because the program has errors\n".to_string();
    };
    let mut out = String::new();
    let mut counts: BTreeMap<&str, Counts> = BTreeMap::new();
    let mut tests = 0;
    for program in programs {
        tests += program.tests_left_out;
        for (kind, of_kind) in &program.counts {
            counts.entry(kind).or_default().add(*of_kind);
        }
        for function in &program.functions {
            write_function(&mut out, function, report.form);
        }
    }
    let mut all = Counts::default();
    counts.values().for_each(|it| all.add(*it));
    let _ = match all.all() {
        0 => writeln!(out, "checks: no place can stop the program"),
        _ => writeln!(out, "checks: {}", written_counts(all)),
    };
    for kind in Kind::ALL {
        if let Some(counts) = counts.get(kind.name()) {
            let _ = writeln!(out, "  {:<10}{}", kind.name(), written_counts(*counts));
        }
    }
    let _ = match tests {
        0 => Ok(()),
        1 => writeln!(out, "  1 test function is not in the list"),
        _ => writeln!(out, "  {tests} test functions are not in the list"),
    };
    let settings = programs
        .iter()
        .filter_map(|it| Some((&it.package, it.setting.as_ref()?)));
    let panics = counts.get(Kind::Panic.name()).map_or(0, |it| it.open);
    write_settings(
        &mut out,
        settings.collect(),
        all.proved_with_invariant,
        panics,
    );
    out
}

/// What the packages say about panics. The programs of a package share its setting.
fn write_settings(
    out: &mut String,
    settings: Vec<(&String, &Setting)>,
    with_invariant: usize,
    panics: usize,
) {
    if panics > 0 && !settings.is_empty() {
        let calls = match panics {
            1 => "1 call".to_string(),
            _ => format!("{panics} calls"),
        };
        let _ = writeln!(
            out,
            "  {calls} of `panic`, `assert` and the like can stop the program, and the setting \
             allows this"
        );
    }
    let mut packages: BTreeMap<&String, Setting> = BTreeMap::new();
    for (package, setting) in settings {
        let Some(all) = packages.get_mut(package) else {
            packages.insert(package, setting.clone());
            continue;
        };
        all.refused += setting.refused;
        let with = |all: &mut Vec<String>, names: &[String]| {
            let new = names.iter().filter(|name| !all.contains(name));
            let new = new.cloned().collect::<Vec<_>>();
            all.extend(new);
        };
        with(
            &mut all.dependencies_that_can_stop,
            &setting.dependencies_that_can_stop,
        );
        with(
            &mut all.dependencies_with_lost_proofs,
            &setting.dependencies_with_lost_proofs,
        );
    }
    for (package, setting) in packages {
        let _ = write!(out, "  {package} has `panic = \"{}\"`", setting.panic);
        let _ = match setting.refused {
            0 => writeln!(out),
            1 => writeln!(out, ", which does not allow 1 place"),
            refused => writeln!(out, ", which does not allow {refused} places"),
        };
        if with_invariant > 0 && setting.is_program {
            let _ = writeln!(
                out,
                "  a proof with an invariant is only for this program, and not for others that \
                 use {package}"
            );
        }
        if !setting.dependencies_that_can_stop.is_empty() {
            let names = setting.dependencies_that_can_stop.join(", ");
            let _ = writeln!(out, "  packages without `panic = \"deny\"`: {names}");
        }
        if !setting.dependencies_with_lost_proofs.is_empty() {
            let names = setting.dependencies_with_lost_proofs.join(", ");
            let whose = match setting.is_program {
                true => "this program",
                false => "a program with this package",
            };
            let _ = writeln!(
                out,
                "  packages with a proof that {whose} can break: {names}"
            );
        }
    }
}

pub(crate) fn written_counts(counts: Counts) -> String {
    let places = match counts.all() {
        1 => "1 place".to_string(),
        all => format!("{all} places"),
    };
    let mut text = format!("{places}, {} proved", counts.proved + counts.not_reached);
    if counts.proved_with_invariant > 0 {
        let _ = write!(
            text,
            ", {} proved with an invariant",
            counts.proved_with_invariant
        );
    }
    if counts.without_check > 0 {
        let _ = write!(text, " ({} without a check)", counts.without_check);
    }
    let _ = match counts.counter {
        0 => Ok(()),
        1 => write!(text, ", 1 needs more than 100 years"),
        counters => write!(text, ", {counters} need more than 100 years"),
    };
    if counts.accepted > 0 {
        let _ = write!(text, ", {} accepted", counts.accepted);
    }
    let _ = write!(text, ", {} open", counts.open);
    if counts.not_reached > 0 {
        let _ = write!(text, " ({} never reached)", counts.not_reached);
    }
    text
}

/// `the invariants of `A` and `B``.
fn invariants_of(structs: &[String]) -> String {
    let names = structs.iter().map(|it| format!("`{it}`"));
    let names = names.collect::<Vec<_>>();
    match names.split_last() {
        Some((last, [])) => format!("the invariant of {last}"),
        Some((last, before)) => format!("the invariants of {} and {last}", before.join(", ")),
        None => String::new(),
    }
}

fn write_function(out: &mut String, function: &FunctionChecks, form: Form) {
    for place in &function.places {
        let detail = match place.detail {
            "" => String::new(),
            detail => format!(" ({detail})"),
        };
        let _ = write!(
            out,
            "{}:{}:{}: {}{detail}",
            function.file, place.line, place.column, place.kind
        );
        if form == Form::All || place.answer == ACCEPTED {
            let answer = match place.answer {
                "not_reached" => "never reached",
                "counter" => "needs more than 100 years",
                "proved_with_invariant" => "proved",
                answer => answer,
            };
            let _ = write!(out, " {answer}");
            if !place.relies_on.is_empty() {
                let _ = write!(out, ", with {}", invariants_of(&place.relies_on));
            }
            if place.has_check == Some(false) {
                let _ = write!(out, ", without a check");
            }
        }
        let _ = writeln!(out, ": `{}` in {}", place.source, function.key);
        if let Some(reason) = &place.reason {
            let _ = writeln!(out, "    reason: {reason}");
        }
        for (index, missing) in place.missing.iter().enumerate() {
            let head = if index == 0 {
                "not proved:"
            } else {
                "       and:"
            };
            let _ = writeln!(out, "    {head} {missing}");
        }
        if !place.known.is_empty() {
            let _ = writeln!(out, "    known: {}", place.known.join("; "));
        }
    }
    if function.is_too_large && !function.places.is_empty() {
        let _ = writeln!(
            out,
            "{}:{}: {} is too large for the compiler, so the rest of it has no proofs",
            function.file, function.line, function.key
        );
    }
}
