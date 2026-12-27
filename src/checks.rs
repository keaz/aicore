//! The report of the places that can stop a program: `aic check --show-checks`.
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
use crate::program_tests::is_test;
use crate::type_names::{shown_in, written};

/// The version of the form of the report.
pub const SCHEMA_VERSION: &str = "1.0";

/// The depth of a place in the JSON: `{"programs": [{"functions": [{"places": [{`.
const PLACE_DEPTH: usize = 7;
/// The longest text of the source in a line of the report.
const MAX_SOURCE: usize = 60;

/// Which places the report has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// Those that the compiler does not prove.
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
    /// The functions for `aic test`, which the report leaves out.
    pub tests_left_out: usize,
    pub functions: Vec<FunctionChecks>,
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
    pub open: usize,
}

impl Counts {
    fn add(&mut self, other: Counts) {
        self.proved += other.proved;
        self.not_reached += other.not_reached;
        self.proved_with_invariant += other.proved_with_invariant;
        self.counter += other.counter;
        self.open += other.open;
    }

    fn all(self) -> usize {
        self.proved + self.not_reached + self.proved_with_invariant + self.counter + self.open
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
    #[serde(skip)]
    counts: BTreeMap<Kind, Counts>,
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
    pub line: usize,
    pub column: usize,
    /// The first line of the place in the source.
    pub source: String,
    /// The structs whose invariants the proof counts on, although the function did not make
    /// or change the value itself.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub relies_on: Vec<String>,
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
            ok: programs.is_some(),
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
                let is_open = |it: &PlaceEntry| it.answer == State::Open.name();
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
    let mut tests_left_out = 0;
    let mut functions: Vec<(&ir::Function, usize)> = Vec::new();
    for (index, _) in front.package_items() {
        // A method with the default body of its trait is only in the trait.
        let written = front.ir.items[index].functions().iter();
        let written = written.filter(|it| it.default_method.is_none());
        match &front.ast.items[index] {
            ast::Item::Function(func) if is_test(&func.attrs) => tests_left_out += 1,
            ast::Item::Trait(_) => {}
            _ => functions.extend(written.map(|func| (func, index))),
        }
    }
    let of_traits: BTreeSet<_> = front
        .package_functions_of_traits()
        .map(|func| func.symbol)
        .collect();
    for (index, item) in front
        .ir
        .items
        .iter()
        .enumerate()
        .skip(front.ast.items.len())
    {
        let own = item.functions().iter();
        let own = own.filter(|func| of_traits.contains(&func.symbol));
        functions.extend(own.map(|func| (func, index)));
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
    let declared_at = |func: &ir::Function, item| {
        let file = front.file_of_item(item).to_string();
        (file, func.span.start, written(&func.name).into_owned())
    };
    functions.retain(|(func, item)| reported.0.insert(declared_at(func, *item)));
    let items: BTreeMap<_, _> = functions.iter().map(|(it, at)| (it.symbol, *at)).collect();
    let by_symbol: BTreeMap<_, _> = functions.iter().map(|(it, _)| (it.symbol, *it)).collect();
    let mut texts: BTreeMap<&str, String> = BTreeMap::new();
    let mut found = Vec::new();
    for checks in places_of(&front.ir, functions.iter().map(|(func, _)| *func)) {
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
        let name = written(&func.name).into_owned();
        let mut numbers: BTreeMap<Kind, usize> = BTreeMap::new();
        let mut counts: BTreeMap<Kind, Counts> = BTreeMap::new();
        let places = checks.places.into_iter().map(|place| {
            let number = numbers.entry(place.kind).or_default();
            *number += 1;
            counts
                .entry(place.kind)
                .or_default()
                .add(place.state.counts());
            entry(place, *number, text, &lines, module.as_deref())
        });
        let places = places.collect();
        found.push(FunctionChecks {
            key: match &module {
                Some(module) => format!("{module}::{name}"),
                None => name.clone(),
            },
            file: files.name(file),
            line: lines.position(func.span.start).0,
            is_too_large: checks.is_cut,
            places,
            declared_at: declared_at(func, item),
            counts,
        });
    }
    found.sort_by(|a, b| {
        let (a, b) = ((&a.file, &a.declared_at), (&b.file, &b.declared_at));
        a.cmp(&b)
    });
    ProgramChecks {
        package: files.package(&front.file),
        input: files.name(&front.file),
        counts: BTreeMap::new(),
        tests_left_out,
        functions: found,
    }
}

impl State {
    fn name(self) -> &'static str {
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
            open: is(State::Open),
        }
    }
}

fn entry(
    place: Place,
    number: usize,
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
        answer: place.state.name(),
        line,
        column,
        source: one_line(source.unwrap_or_default()),
        relies_on: shown(place.relies_on),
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
    out
}

fn written_counts(counts: Counts) -> String {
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
    let _ = match counts.counter {
        0 => Ok(()),
        1 => write!(text, ", 1 needs more than 100 years"),
        counters => write!(text, ", {counters} need more than 100 years"),
    };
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
        if form == Form::All {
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
        }
        let _ = writeln!(out, ": `{}` in {}", place.source, function.key);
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
