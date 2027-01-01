//! The report of what the functions of a package cost: `liyana check --report-ownership`.
//!
//! The short form has the answers of the cost model (`docs/adr/0004-cost-model.md`) for
//! each function. The full form also has the places in each function, the calls that lead
//! to an operation, and the values that get a second owner.
//!
//! Two reports of the same program are equal wherever its folder is. So a report has no
//! times, and the files have names from the folder of the program.

mod drains;
mod json;
mod names;
mod sites;
mod text;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use serde::Serialize;

use super::llvm::Place;
use super::model::{Costs, Operation, Unknown};
use super::places::{FilePlaces, Places};
use super::summary::{Fact, Summaries, Witness};
use super::{analyze_lowered, Profile, Settings};
use crate::codegen::{ArtifactKind, LinkOptions};
use crate::diagnostics::{Diagnostic, DiagnosticSpan};
use crate::driver::FrontendOutput;
use crate::ir;
use crate::list_room::{Count, Finder, Reason};
use crate::ownership::{KeptBy, ParameterMode, ShareEntry};
use crate::package_loader::Sources;
use crate::span::Span;
use crate::suggest::closest_name;
use crate::symbol_query::QueryError;
use crate::telemetry;

pub use json::{one_line_from, to_json};
pub(crate) use names::{name_below, Files};
use names::{Declared, Functions};
use sites::{Site, Sites};
pub use text::render;

/// The version of the form of the report. The first number changes when a reader of the
/// old form cannot read the new one.
pub const SCHEMA_VERSION: &str = "2.1";

/// The version of the cost model. Another one can give another answer for the same
/// program.
pub const MODEL_VERSION: &str = "1.0";

/// The answers are the same on each system for which the compiler has the runtime.
pub const TARGET: &str = "native";

/// What the report has for each function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// What a call can do.
    Short,
    /// Also the places, the ways to them and the second owners.
    Full,
}

/// What somebody asks for.
#[derive(Debug, Clone)]
pub struct Request<'a> {
    pub form: Form,
    /// Only the functions with this key or name.
    pub function: Option<&'a str>,
    /// Only the functions that are declared at these places, for `liyana context`,
    /// `liyana query` and an editor.
    pub declared_at: Option<&'a BTreeSet<Declaration>>,
    pub profile: Profile,
    /// The files have names from this folder.
    pub root: &'a Path,
    /// The text of the files that an editor has not saved.
    pub sources: &'a Sources,
}

/// Where the source declares a function: the file as the compiler names it, the start,
/// and the name without the type. All functions of one `#[derive]` start at the same
/// place.
pub type Declaration = (String, usize, String);

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub schema_version: &'static str,
    pub phase: &'static str,
    /// The program has no errors, and it has the function of `--function`.
    pub ok: bool,
    /// The compiler knows all code of all functions in the report. `false` also when
    /// `programs` is `null`.
    pub complete: bool,
    pub compiler_version: &'static str,
    pub model_version: &'static str,
    pub target: &'static str,
    pub profile: &'static str,
    pub form: Form,
    /// The text of `--function`. Without it, the report has all functions of the package.
    pub function: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
    pub error: Option<QueryError>,
    /// `null` when the program has errors.
    pub programs: Option<Vec<ProgramCosts>>,
}

/// The functions of one entry file. A function that several programs of a package have is
/// only in the first one.
#[derive(Debug, Clone, Serialize)]
pub struct ProgramCosts {
    /// Empty for a file outside of a package.
    pub package: String,
    pub input: String,
    /// The hash of the names and the texts of all files of the program.
    pub digest: String,
    pub functions: Vec<FunctionCosts>,
    /// For the error when nothing has the name of `--function`.
    #[serde(skip)]
    pub names: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FunctionCosts {
    /// The module, the name and the types of an instance: `list::first[Int]`.
    pub key: String,
    pub file: String,
    pub line: usize,
    /// In the form of `liyana symbols --json`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<ParameterMode>,
    /// The operations that a call can do. Each other one is absent when `unknown` is
    /// empty, and unknown when it is not.
    pub possible: Vec<&'static str>,
    /// Why the compiler does not know all code that a call can run.
    pub unknown: Vec<&'static str>,
    /// How many places of the function give a value a second owner.
    pub share_count: usize,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub details: Option<Details>,
    /// The key without the types.
    #[serde(skip)]
    function: String,
    #[serde(skip)]
    pub declared_at: Declaration,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Details {
    /// A way to each operation in `possible`.
    pub witnesses: BTreeMap<&'static str, Way>,
    /// The reasons in `unknown`, one for each function that nobody knows.
    pub reasons: Vec<ReasonEntry>,
    /// The places in the function itself, in the order of the source.
    pub sites: Vec<SiteEntry>,
    pub shares: Vec<ShareSite>,
    pub lists: Vec<ListEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub drains: Vec<DrainEntry>,
}

/// A loop that can remove its entries in order using one snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DrainEntry {
    pub collection: String,
    pub next: String,
    pub span: Range,
    pub suggestion: String,
}

/// A list that a loop of the function fills.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ListEntry {
    pub list: String,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(rename = "loop")]
    pub loop_at: Point,
    pub push: Point,
    /// How sure `bound` is as the number of elements.
    pub count: Count,
    pub bound: Option<String>,
    pub elements: Option<u128>,
    /// The statement to write before the loop.
    pub suggestion: Option<String>,
    pub reasons: BTreeSet<Reason>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReasonEntry {
    pub reason: &'static str,
    /// The function that the compiler does not know.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness: Option<Way>,
}

/// The calls from a function to a place. The last step is that place.
#[derive(Debug, Clone, Serialize)]
pub struct Way {
    pub steps: Vec<Step>,
    /// How many steps before the last one are not here.
    #[serde(skip_serializing_if = "is_zero")]
    pub left_out: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Step {
    pub function: String,
    /// The key of the site in that function.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<Position>,
    pub in_loop: bool,
}

/// One place in the code of a function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SiteEntry {
    /// What is at the place, and its number among the equal ones of the function. It does
    /// not depend on the line.
    pub key: String,
    pub kind: &'static str,
    pub origin: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<Range>,
    /// The place runs again on each turn of a loop of this function.
    pub in_loop: bool,
    /// What the place does itself: `always`, or only `sometimes` when it runs.
    pub operations: BTreeMap<&'static str, &'static str>,
    /// The functions of the source that run here.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<String>,
    /// The operations that `calls` can do. `None` for a place without calls.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reaches: Option<Vec<&'static str>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<&'static str>,
}

/// A value that gets a second owner, in the words of `liyana check --report-shares`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShareSite {
    pub value: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub kept_by: KeptBy,
    pub reason: &'static str,
    pub in_loop: bool,
    pub at: Point,
    pub later_use: Option<Point>,
    /// The key of the site with the code for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    /// What can make the second owner unnecessary.
    pub hints: &'static [&'static str],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Position {
    pub file: String,
    #[serde(flatten)]
    pub point: Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Point {
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Range {
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

impl Report {
    /// The report of the programs that were checked, or `None` when they have errors.
    /// `diagnostics` are those of the check to show.
    pub fn new(
        request: &Request,
        programs: Option<Vec<ProgramCosts>>,
        mut diagnostics: Vec<Diagnostic>,
    ) -> Self {
        for span in diagnostics.iter_mut().flat_map(|it| &mut it.spans) {
            span.file = names::name_below(request.root, &span.file);
        }
        let error = request
            .function
            .and_then(|name| missing(name, programs.as_ref()?));
        let programs = programs.map(without_repeated);
        let mut functions = programs.iter().flatten().flat_map(|it| &it.functions);
        Self {
            schema_version: SCHEMA_VERSION,
            phase: "ownership",
            ok: programs.is_some() && error.is_none(),
            complete: programs.is_some()
                && error.is_none()
                && functions.all(|function| function.unknown.is_empty()),
            compiler_version: env!("CARGO_PKG_VERSION"),
            model_version: MODEL_VERSION,
            target: TARGET,
            profile: request.profile.name(),
            form: request.form(),
            function: request.function.map(str::to_string),
            diagnostics,
            error,
            programs,
        }
    }
}

impl Request<'_> {
    /// The report about one function has all that is known about it.
    fn form(&self) -> Form {
        match self.function {
            Some(_) => Form::Full,
            None => self.form,
        }
    }

    fn wants(&self, function: &Declared) -> bool {
        if let Some(places) = self.declared_at {
            return places.contains(&function.declaration());
        }
        match self.function {
            None => function.is_of_package,
            // Another package can have a function with the same name.
            Some(name) if name == function.name && name != function.key => function.is_of_package,
            Some(name) => {
                let mut keys = function.code.keys().map(|types| function.key_of(types));
                name == function.key || keys.any(|key| key == name)
            }
        }
    }

    /// The key without types stands for all instances.
    fn wants_instance(&self, function: &Declared, types: &[String]) -> bool {
        self.function.is_none_or(|name| {
            [&function.key, &function.name, &function.key_of(types)]
                .into_iter()
                .any(|known| known == name)
        })
    }
}

impl FunctionCosts {
    /// The program does not use the function, so it has no code for it.
    pub fn has_no_instance(&self) -> bool {
        self.unknown == [Unknown::NoInstance.name()] && self.possible.is_empty()
    }
}

fn missing(name: &str, programs: &[ProgramCosts]) -> Option<QueryError> {
    if programs.iter().any(|program| !program.functions.is_empty()) {
        return None;
    }
    let names = programs.iter().flat_map(|program| &program.names);
    let closest = closest_name(name, names.map(String::as_str));
    Some(QueryError {
        code: "function_not_found",
        message: format!("no function of the program has the key or the name `{name}`"),
        details: closest.into_iter().collect(),
    })
}

/// A file that `main` does not import is a program of its own, and the two can have
/// functions in common.
fn without_repeated(mut programs: Vec<ProgramCosts>) -> Vec<ProgramCosts> {
    let is_unused = FunctionCosts::has_no_instance;
    // Two files without a module can each have a `main`.
    let name_of = |package: &String, it: &FunctionCosts| {
        (package.clone(), it.file.clone(), it.function.clone())
    };
    let mut used = BTreeSet::new();
    for program in &programs {
        let functions = program.functions.iter().filter(|it| !is_unused(it));
        used.extend(functions.map(|it| name_of(&program.package, it)));
    }
    let mut seen = BTreeSet::new();
    for program in &mut programs {
        let package = program.package.clone();
        program.functions.retain(|function| {
            let is_known_elsewhere =
                is_unused(function) && used.contains(&name_of(&package, function));
            let key = (package.clone(), function.file.clone(), function.key.clone());
            !is_known_elsewhere && seen.insert(key)
        });
    }
    programs
}

/// The costs of the functions of a program without errors.
pub fn program_costs(
    front: &mut FrontendOutput,
    link: &LinkOptions,
    request: &Request,
) -> Result<ProgramCosts, Vec<Diagnostic>> {
    let settings = Settings {
        artifact: match request.profile {
            Profile::Program => ArtifactKind::Exe,
            Profile::Library => ArtifactKind::Lib,
        },
        link,
        is_wasm: false,
    };
    let sources = request.sources;
    let known = front.known_costs.take();
    let (shares, modes, summaries) =
        match known.and_then(|known| known.of_build(&settings, sources)) {
            Some(summaries) => {
                let (shares, modes) = front.all_shares_and_modes();
                (shares, modes, summaries)
            }
            None => {
                let (shares, modes, lowered) = front.lowered_for_report(settings.artifact, link);
                (
                    shares,
                    modes,
                    analyze_lowered(front, &settings, sources, lowered)?,
                )
            }
        };
    Ok(telemetry::timed("cost", "report", || {
        costs_of_functions(front, request, &summaries, shares, &modes)
    }))
}

fn costs_of_functions(
    front: &FrontendOutput,
    request: &Request,
    summaries: &Summaries,
    shares: Vec<ShareEntry>,
    modes: &BTreeMap<ir::SymbolId, Vec<ParameterMode>>,
) -> ProgramCosts {
    let sources = request.sources;
    let files = Files::new(front, request.root);
    let functions = Functions::new(front, summaries, sources);
    let is_full = request.form() == Form::Full;
    let places = match is_full {
        true => Places::read(front, sources),
        false => Places::default(),
    };
    let builder = Builder {
        summaries,
        functions: &functions,
        files: &files,
        sites: Sites::new(summaries.trace(), &functions, &places),
        shares: shares_by_function(&functions, shares),
        finder: Finder::new(front),
        drains: is_full.then(|| drains::Finder::new(front)),
        bodies: front
            .ir
            .items
            .iter()
            .flat_map(ir::Item::functions)
            .map(|function| (function.symbol, function))
            .collect(),
        is_full,
    };
    let mut costs = Vec::new();
    for (at, function) in functions.all.iter().enumerate() {
        if !request.wants(function) {
            continue;
        }
        let parameters = function.symbol.and_then(|symbol| modes.get(&symbol));
        let parameters = parameters.cloned().unwrap_or_default();
        if function.code.is_empty() {
            // The compiler can prove that an invariant holds. Then nothing checks it.
            if function.symbol.is_some() {
                costs.push(builder.without_code(at, parameters));
            }
            continue;
        }
        for (types, code) in &function.code {
            if request.wants_instance(function, types) {
                costs.push(builder.costs_of(at, types, code, parameters.clone()));
            }
        }
    }
    costs.sort_by(|left, right| left.key.cmp(&right.key));
    ProgramCosts {
        package: files.package(&front.file),
        input: files.name(&front.file),
        digest: files.digest(front, sources),
        functions: costs,
        names: names_of(&functions),
    }
}

fn names_of(functions: &Functions) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for function in &functions.all {
        names.insert(function.key.clone());
        if function.is_of_package {
            names.insert(function.name.clone());
        }
    }
    names
}

/// The shares by the index of the function that has them, also those in its closures.
fn shares_by_function(
    functions: &Functions,
    shares: Vec<ShareEntry>,
) -> HashMap<usize, Vec<ShareEntry>> {
    let mut by_file: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, function) in functions.all.iter().enumerate() {
        by_file.entry(&function.file).or_default().push(at);
    }
    let mut found: HashMap<usize, Vec<ShareEntry>> = HashMap::new();
    for share in shares {
        let of_file = by_file.get(share.span.file.as_str()).into_iter().flatten();
        let around = of_file.copied().find(|at| {
            let span = functions.all[*at].span;
            span.start <= share.span.start && share.span.end <= span.end
        });
        if let Some(at) = around {
            found.entry(at).or_default().push(share);
        }
    }
    found
}

struct Builder<'a> {
    summaries: &'a Summaries,
    functions: &'a Functions,
    files: &'a Files,
    sites: Sites<'a>,
    shares: HashMap<usize, Vec<ShareEntry>>,
    finder: Finder<'a>,
    drains: Option<drains::Finder<'a>>,
    bodies: HashMap<ir::SymbolId, &'a ir::Function>,
    is_full: bool,
}

impl Builder<'_> {
    fn without_code(&self, at: usize, parameters: Vec<ParameterMode>) -> FunctionCosts {
        let reason = ReasonEntry {
            reason: Unknown::NoInstance.name(),
            name: None,
            witness: None,
        };
        let details = Details {
            witnesses: BTreeMap::new(),
            reasons: vec![reason],
            sites: Vec::new(),
            shares: self.shares_of(at, &[]),
            lists: self.lists_of(at),
            drains: self.drains_of(at),
        };
        let unknown = vec![Unknown::NoInstance.name()];
        self.entry(at, &[], parameters, Vec::new(), unknown, details)
    }

    fn costs_of(
        &self,
        at: usize,
        types: &[String],
        code: &[String],
        parameters: Vec<ParameterMode>,
    ) -> FunctionCosts {
        let mut costs = Costs::default();
        for symbol in code {
            costs.join(&self.summaries.costs(symbol).unwrap_or_default(), false);
        }
        let possible = costs.operations.keys().map(|it| it.name()).collect();
        let mut unknown: Vec<&str> = costs.unknown.iter().map(Unknown::name).collect();
        unknown.dedup();
        let details = match self.is_full {
            true => self.details_of(at, types, code, &costs),
            false => Details::default(),
        };
        self.entry(at, types, parameters, possible, unknown, details)
    }

    fn entry(
        &self,
        at: usize,
        types: &[String],
        parameters: Vec<ParameterMode>,
        possible: Vec<&'static str>,
        unknown: Vec<&'static str>,
        details: Details,
    ) -> FunctionCosts {
        let function = &self.functions.all[at];
        FunctionCosts {
            key: function.key_of(types),
            file: self.files.name(&function.file),
            line: function.line,
            parameters,
            possible,
            unknown,
            share_count: self.shares.get(&at).map_or(0, Vec::len),
            details: self.is_full.then_some(details),
            function: function.key.clone(),
            declared_at: function.declaration(),
        }
    }

    fn details_of(&self, at: usize, types: &[String], code: &[String], costs: &Costs) -> Details {
        let way = |fact: &Fact| {
            let mut ways = code
                .iter()
                .filter_map(|it| self.summaries.witness(it, fact));
            ways.next().map(|witness| self.way(&witness))
        };
        let witnesses = costs.operations.keys().filter_map(|operation| {
            let way = way(&Fact::Does(*operation))?;
            Some((operation.name(), way))
        });
        let reasons = costs.unknown.iter().map(|unknown| ReasonEntry {
            reason: unknown.name(),
            name: match unknown {
                Unknown::Extern(name) | Unknown::Library(name) | Unknown::Runtime(name) => {
                    Some(name.clone())
                }
                _ => None,
            },
            witness: way(&Fact::Unknown(unknown.clone())),
        });
        let sites = self.sites.of(at, types);
        Details {
            witnesses: witnesses.collect(),
            reasons: reasons.collect(),
            shares: self.shares_of(at, &sites),
            lists: self.lists_of(at),
            drains: self.drains_of(at),
            sites: sites.iter().map(|site| self.site(at, site)).collect(),
        }
    }

    fn way(&self, witness: &Witness) -> Way {
        let steps = witness.steps.iter().map(|step| {
            let point = |place| self.point(&step.source.file, place);
            Step {
                // The frame of an `async fn` has no function of the source.
                function: self
                    .functions
                    .key_of(&step.symbol)
                    .unwrap_or_else(|| step.origin.name().to_string()),
                site: self.sites.key_of(&step.symbol, step.origin, step.place),
                at: step.place.map(|place| Position {
                    file: self.files.name(&step.source.file),
                    point: point(place),
                }),
                in_loop: step.in_loop,
            }
        });
        Way {
            steps: steps.collect(),
            left_out: witness.left_out,
        }
    }

    fn places_of(&self, file: &str) -> Option<&FilePlaces> {
        self.sites.places.files.get(file)
    }

    /// The debug information counts bytes, and the report counts characters.
    fn point(&self, file: &str, place: Place) -> Point {
        let (line, column) = match self.places_of(file) {
            Some(places) => places.lines.position(places.lines.offset(place)),
            None => place,
        };
        Point { line, column }
    }

    fn site(&self, at: usize, site: &Site) -> SiteEntry {
        let places = self.places_of(&self.functions.all[at].file);
        let span = site.range.zip(places).map(|((start, end), places)| {
            let (line, column) = places.lines.position(start);
            let (end_line, end_column) = places.lines.position(end);
            Range {
                line,
                column,
                end_line,
                end_column,
            }
        });
        let when = |always: &bool| if *always { "always" } else { "sometimes" };
        let operations = site.costs.operations.iter();
        let calls: BTreeSet<String> = site
            .calls
            .iter()
            .filter_map(|code| self.functions.key_of(code))
            .collect();
        let mut unknown: Vec<&str> = site.costs.unknown.iter().map(Unknown::name).collect();
        unknown.dedup();
        let reached = site
            .calls
            .iter()
            .flat_map(|it| self.summaries.operations(it));
        let reached: BTreeSet<Operation> = reached.collect();
        SiteEntry {
            key: site.key.clone(),
            kind: match calls.is_empty() {
                true => "operation",
                false => "call",
            },
            origin: site.origin.name(),
            span,
            in_loop: site.in_loop,
            operations: operations
                .map(|(it, always)| (it.name(), when(always)))
                .collect(),
            reaches: (!calls.is_empty())
                .then(|| reached.into_iter().map(Operation::name).collect()),
            calls: calls.into_iter().collect(),
            unknown,
        }
    }

    fn drains_of(&self, at: usize) -> Vec<DrainEntry> {
        let function = &self.functions.all[at];
        let body = function.symbol.and_then(|symbol| self.bodies.get(&symbol));
        let (Some(finder), Some(body), Some(places)) =
            (&self.drains, body, self.places_of(&function.file))
        else {
            return Vec::new();
        };
        finder.of(body, &places.lines)
    }

    fn lists_of(&self, at: usize) -> Vec<ListEntry> {
        let function = &self.functions.all[at];
        let body = function.symbol.and_then(|symbol| self.bodies.get(&symbol));
        let (Some(body), Some(places)) = (body, self.places_of(&function.file)) else {
            return Vec::new();
        };
        let point = |offset| {
            let (line, column) = places.lines.position(offset);
            Point { line, column }
        };
        let lists = self.finder.lists_of(body, places.lines.text());
        let lists = lists.into_iter().map(|it| ListEntry {
            list: it.list,
            ty: it.ty,
            loop_at: point(it.loop_span.start),
            push: point(it.push_span.start),
            count: it.count,
            bound: it.bound,
            elements: it.elements,
            suggestion: it.suggestion,
            reasons: it.reasons,
        });
        lists.collect()
    }

    fn shares_of(&self, at: usize, sites: &[Site]) -> Vec<ShareSite> {
        let starts: BTreeSet<usize> = sites.iter().filter_map(|it| Some(it.range?.0)).collect();
        let places = self.places_of(&self.functions.all[at].file);
        let shares = self.shares.get(&at).into_iter().flatten();
        let share_site = |share: &ShareEntry| {
            let span = Span::new(share.span.start, share.span.end);
            let place = places?.place_of_decision(span, &starts)?;
            let mut at_place = sites
                .iter()
                .filter(|it| it.range.is_some_and(|it| it.0 == place));
            at_place.next().map(|site| site.key.clone())
        };
        shares
            .map(|share| ShareSite {
                value: share.value.clone(),
                ty: share.ty.clone(),
                kept_by: share.kept_by.clone(),
                reason: share.reason,
                in_loop: share.in_loop,
                at: point_of(&share.span),
                later_use: share.later_use.as_ref().map(point_of),
                site: share_site(share),
                hints: match share.later_use {
                    Some(_) => &["move_later_use", "build_new"],
                    None => &["only_read", "build_new"],
                },
            })
            .collect()
    }
}

fn point_of(span: &DiagnosticSpan) -> Point {
    Point {
        line: span.start_line.unwrap_or_default(),
        column: span.start_column.unwrap_or_default(),
    }
}
