//! Compiles the programs of the candidate, and those of the base next to them.
//!
//! The two versions of a program are in memory only while they are compared, because a
//! project can have hundreds of programs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;

use super::pairs::Pairs;
use super::version::{tokens, Version};
use super::{Check, Found, Item, Options};
use crate::behavior_diff::{self, CallEnd, FunctionReport, FunctionResult};
use crate::checks::{program_checks, FunctionChecks, PlaceEntry, Reported};
use crate::contracts::trial::{check_by_running, Trial, TrialResult};
use crate::contracts::{check_with_solver, is_about_weak_checks};
use crate::diagnostics::{
    attach_line_columns, dedup_diagnostics, ClauseKind, Diagnostic, ProofMethod,
};
use crate::driver::{has_errors, FrontendOptions, FrontendOutput};
use crate::impact::Graph;
use crate::ir;
use crate::machine_paths::canonical_machine_path;
use crate::ownership::visit_block;
use crate::package_check::{check_package, packages_of};
use crate::package_loader::ON_DISK;
use crate::project_files::ProjectFile;
use crate::semantic_diff::project::Project;
use crate::semantic_diff::SemanticChange;
use crate::source_files::{is_source, names_of, MAIN_FILES};

/// The longest text of a clause in the report.
const MAX_SOURCE: usize = 200;

/// A clause of the candidate. `proof` and `runtime_check` do not depend on each other: a
/// build does not ask the solver, so a clause that only the solver proved is still checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Clause {
    pub about: ClauseKind,
    pub module: String,
    pub function: String,
    pub file: String,
    pub line: usize,
    /// The first line of the clause, or of the call for a clause of another function.
    pub source: String,
    pub proof: ProofMethod,
    /// Whether the program checks it when it runs.
    pub runtime_check: bool,
    pub evidence: ClauseEvidence,
    /// The calls with chosen arguments that did not break the clause. They prove nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sampled_calls: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClauseEvidence {
    Proved,
    /// Some calls ran. Another one can break the clause.
    Sampled,
    /// Nothing says whether it holds.
    Unresolved,
    /// The solver was asked, and it is not there.
    Unavailable,
}

/// A changed function that ran in both versions with the same arguments.
#[derive(Debug, Clone, Serialize)]
pub struct Comparison {
    pub function: String,
    pub file: String,
    pub line: usize,
    /// The function, the type or the constant that changed.
    pub changed: String,
    pub result: FunctionResult,
    pub evidence: ClauseEvidence,
    /// The calls that ended in both versions.
    pub calls: usize,
    pub different_calls: usize,
    /// Why the function did not run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A `match` of the candidate.
pub(super) struct Match {
    pub(super) file: String,
    pub(super) start: usize,
    /// The arm that takes all other values, or the `match` itself.
    pub(super) rest: usize,
    /// The variants that it names.
    pub(super) names: BTreeSet<String>,
    /// The type of the value.
    pub(super) ty: String,
    /// The text, without comments and line breaks.
    pub(super) tokens: String,
}

/// What the programs of the candidate say.
pub(super) struct Programs {
    pub(super) changes: Vec<SemanticChange>,
    pub(super) clauses: Vec<Clause>,
    pub(super) comparisons: Vec<Comparison>,
    pub(super) matches: Vec<Match>,
    pub(super) graph: Graph,
    /// The errors, for the check of the callers.
    pub(super) errors: Vec<Diagnostic>,
    pub(super) old_project: Project,
    pub(super) new_project: Project,
}

#[derive(Default)]
struct State {
    old_project: Project,
    new_project: Project,
    graph: Graph,
    clauses: Vec<Clause>,
    comparisons: Vec<Comparison>,
    matches: Vec<Match>,
    trials: Vec<Trial>,
    errors: Vec<Diagnostic>,
    /// Errors of programs that no package has, and that the base has too.
    known_errors: Vec<Diagnostic>,
    weak: Vec<Diagnostic>,
    old_weak: BTreeSet<(String, String, String)>,
    /// The functions whose places are in `new_places` already.
    seen: BTreeSet<(String, String)>,
    old_seen: BTreeSet<(String, String)>,
    reported: Reported,
    old_reported: Reported,
    new_places: Vec<FunctionChecks>,
    /// How often the base has an open place: the function, the kind and the text.
    old_places: BTreeMap<(String, String), usize>,
    /// The solver has no answer, with the reason.
    no_solver: Option<String>,
}

struct Review<'v> {
    candidate: crate::package_loader::LoadRequest<'static>,
    base: crate::package_loader::LoadRequest<'static>,
    old: &'v Version,
    new: &'v Version,
    pairs: &'v Pairs,
    options: &'v Options,
}

pub(super) fn check(
    old: &Version,
    new: &Version,
    pairs: &Pairs,
    options: &Options,
    found: &mut Found,
) -> Programs {
    let mut review = Review {
        candidate: crate::package_loader::LoadRequest::new(&ON_DISK),
        base: crate::package_loader::LoadRequest::new(&ON_DISK),
        old,
        new,
        pairs,
        options,
    };
    let mut state = State::default();
    let root = new.root();
    let mut checked = BTreeSet::new();
    let has = |name: &str| root.join(name).exists();
    let manifests = [ProjectFile::Manifest, ProjectFile::Workspace];
    let mut manifests = manifests.iter().filter_map(|kind| kind.find(&root));
    let mains = names_of("main");
    let mut mains = MAIN_FILES
        .into_iter()
        .chain(mains.iter().map(String::as_str));
    if manifests.next().is_some() || mains.any(has) {
        let mut check = |path: &Path| {
            let files = review.add(path, true, &mut state, found)?;
            checked.extend(files.values().map(|file| new.short(file)));
            Ok(files)
        };
        let result = match packages_of(&root) {
            Ok(packages) => {
                let mut packages = packages.iter();
                packages.try_for_each(|package| check_package(package, &ON_DISK, &mut check))
            }
            Err(error) => {
                state.errors.push(error);
                Ok(())
            }
        };
        if let Err(error) = result {
            let message = new.without_folder(&format!("{error:#}"));
            let message = format!("the project cannot be checked: {message}");
            found.unknown(Item::new(Check::Compile, "not_checked", message));
        }
    }
    for path in review.other_programs(&checked) {
        if checked.contains(&path) {
            continue;
        }
        match review.add(&new.path(&path), false, &mut state, found) {
            Ok(files) => checked.extend(files.values().map(|file| new.short(file))),
            Err(error) => {
                let message = new.without_folder(&format!("{error:#}"));
                let message = format!("the program cannot be checked: {message}");
                found.unknown(Item::new(Check::Compile, "not_checked", message).at(&path, 0));
            }
        }
        checked.insert(path);
    }
    review.finish(state, found)
}

impl Review<'_> {
    /// The programs that no package of the project has, such as tests and examples. A
    /// program that the change does not reach says the same as before.
    fn other_programs(&self, checked: &BTreeSet<String>) -> Vec<String> {
        let (old, new) = (self.old, self.new);
        let last = |module: &str| module.rsplit('.').next().unwrap_or(module).to_string();
        let paths = old.sources.keys().chain(new.sources.keys());
        let changed: BTreeSet<_> = paths
            .filter(|path| old.checksum(path) != new.checksum(path))
            .collect();
        let is_manifest = |path: &str| {
            let name = path.rsplit('/').next().unwrap_or(path);
            ProjectFile::of(name).is_some_and(|kind| kind != ProjectFile::Registry)
        };
        let files = old.files.checksums.keys().chain(new.files.checksums.keys());
        let reaches_all = files
            .filter(|path| {
                is_manifest(path) || is_source(Path::new(path)) && !new.is_in_project(path)
            })
            .any(|path| old.files.checksums.get(path) != new.files.checksums.get(path));
        // The names are the last parts of the modules, because the file that imports one can
        // leave out the start. So a name can stand for too many modules, and for none less.
        let sides = [old, new].into_iter().flat_map(|it| &it.sources);
        let of_changed = sides.filter(|(path, _)| changed.contains(path));
        let mut reached: BTreeSet<String> = of_changed
            .filter_map(|(_, source)| source.module.as_deref().map(last))
            .collect();
        let imports = |path: &str| {
            let program = new.sources[path].program.as_ref();
            let imports = program.map(|it| it.imports.as_slice()).unwrap_or_default();
            let names = imports.iter().filter_map(|it| it.path.last().cloned());
            names.collect::<BTreeSet<_>>()
        };
        loop {
            let more = new.sources.iter().filter_map(|(path, source)| {
                let module = last(source.module.as_deref()?);
                (!reached.contains(&module) && !imports(path).is_disjoint(&reached))
                    .then_some(module)
            });
            let more = more.collect::<Vec<_>>();
            if more.is_empty() {
                break;
            }
            reached.extend(more);
        }
        let is_wanted = |path: &&String| {
            let is_test_of_errors = ["compile-fail", "golden"];
            let mut parts = path.split('/');
            !checked.contains(*path)
                && !parts.any(|part| is_test_of_errors.contains(&part))
                && (reaches_all || changed.contains(*path) || !imports(path).is_disjoint(&reached))
        };
        let wanted = new.sources.keys().filter(is_wanted).cloned();
        let wanted = wanted.collect::<Vec<_>>();
        // A program that imports a module of the others checks that module too.
        let imported: BTreeSet<_> = wanted.iter().flat_map(|path| imports(path)).collect();
        let is_imported = |path: &String| {
            let module = new.sources[path].module.as_deref();
            module.is_some_and(|it| imported.contains(&last(it)))
        };
        let (last, first): (Vec<_>, Vec<_>) = wanted.into_iter().partition(is_imported);
        [first, last].concat()
    }

    /// Checks the program at `path` of the candidate, and gives the files that it has.
    fn add(
        &mut self,
        path: &Path,
        is_of_package: bool,
        state: &mut State,
        found: &mut Found,
    ) -> anyhow::Result<BTreeMap<String, String>> {
        let options = FrontendOptions {
            offline: self.options.offline,
        };
        let mut front = self.candidate.frontend(path, options)?;
        let files = front.module_files.clone();
        let entry = self
            .new
            .short(&canonical_machine_path(Path::new(&front.file)));
        let label = Some(entry.as_str());
        let old_path = self.pairs.old_path(&entry);
        let mut before =
            old_path.and_then(|path| self.base.frontend(&self.old.path(path), options).ok());
        attach_line_columns(&mut front.diagnostics);

        let old_errors: BTreeSet<_> = before
            .iter()
            .flat_map(|front| &front.diagnostics)
            .filter(|it| it.is_error())
            .map(|it| self.key_of_error(self.old, it))
            .collect();
        if has_errors(&front.diagnostics) && !is_of_package {
            let mut errors = front.diagnostics.iter().filter(|it| it.is_error());
            if errors.all(|it| old_errors.contains(&self.key_of_error(self.new, it))) {
                let errors = front.diagnostics.into_iter().filter(Diagnostic::is_error);
                state.known_errors.extend(errors);
                return Ok(files);
            }
        }

        state.graph.add(&front, label);
        self.add_matches(&front, state);
        state.new_project.add_program(&mut front);
        if let Some(before) = &mut before {
            state.old_project.add_program(before);
            let weak = before.diagnostics.iter();
            let weak = weak.filter(|it| is_about_weak_checks(it));
            state
                .old_weak
                .extend(weak.map(|it| self.key_of_error(self.old, it)));
        }
        if !has_errors(&front.diagnostics) {
            let root = self.new.root();
            for function in program_checks(&front, &root, &mut state.reported).functions {
                if state
                    .seen
                    .insert((function.file.clone(), function.key.clone()))
                {
                    state.new_places.push(function);
                }
            }
            match before.filter(|before| !has_errors(&before.diagnostics)) {
                Some(before) => {
                    self.add_old_places(&before, state);
                    self.compare(&before, &front, state, found);
                }
                None if old_path.is_some() => {
                    for check in [Check::OpenPlaces, Check::Behavior] {
                        let message = "the base has errors in this program, so there is nothing \
                                       to compare";
                        found.unknown(Item::new(check, "base_has_errors", message).at(&entry, 0));
                    }
                }
                None => {}
            }
            if self.options.solver {
                check_with_solver(&mut front);
            }
            let trials = check_by_running(&mut front, &state.trials);
            state.trials.extend(trials);
        }
        front.check_panic_setting(&ON_DISK);
        dedup_diagnostics(&mut front.diagnostics);
        attach_line_columns(&mut front.diagnostics);
        for diagnostic in front.diagnostics {
            if diagnostic.code == "E4009" {
                state.no_solver = Some(self.new.without_folder(&diagnostic.message));
            } else if diagnostic.is_error() {
                state.errors.push(diagnostic);
            } else {
                if is_about_weak_checks(&diagnostic) {
                    state.weak.push(diagnostic.clone());
                }
                self.add_clause(&diagnostic, state);
            }
        }
        Ok(files)
    }

    /// The code, the function and the text of an error, which are the same in both versions
    /// when lines above it are new.
    fn key_of_error(&self, version: &Version, error: &Diagnostic) -> (String, String, String) {
        let (file, at) = place_of(version, error);
        let function = version.function_at(&file, at);
        let function = function.map_or_else(String::new, |it| it.name.clone());
        let label = match std::ptr::eq(version, self.new) {
            true => self.pairs.label(self.new, &file),
            false => self.pairs.old_label(self.old, self.new, &file),
        };
        let message = version.without_folder(&error.message);
        let source = source_of(version, error);
        (
            format!("{} {label}::{function}", error.code),
            message,
            source,
        )
    }

    fn add_clause(&self, diagnostic: &Diagnostic, state: &mut State) {
        let Some(about) = diagnostic.clause else {
            return;
        };
        let (file, at) = place_of(self.new, diagnostic);
        if self.new.sources.get(&file).is_none() {
            return;
        }
        let function = self.new.function_at(&file, at);
        let clause = Clause {
            about: about.about,
            module: self.new.module(&file),
            function: function.map_or_else(String::new, |it| it.name.clone()),
            line: self.new.line_at(&file, at),
            file,
            source: source_of(self.new, diagnostic),
            proof: about.proof,
            runtime_check: about.runtime_check,
            evidence: ClauseEvidence::Unresolved,
            sampled_calls: None,
        };
        if !state.clauses.contains(&clause) {
            state.clauses.push(clause);
        }
    }

    fn add_old_places(&self, front: &FrontendOutput, state: &mut State) {
        for function in program_checks(front, &self.old.root(), &mut state.old_reported).functions {
            let label = self.pairs.old_label(self.old, self.new, &function.file);
            let name = name_of(self.old, &function);
            if !state.old_seen.insert((label.clone(), name.to_string())) {
                continue;
            }
            for place in function.places.iter().filter(|it| it.answer == "open") {
                let key = (format!("{label}::{name}"), place_text(place));
                *state.old_places.entry(key).or_default() += 1;
            }
        }
    }

    fn compare(
        &self,
        before: &FrontendOutput,
        front: &FrontendOutput,
        state: &mut State,
        found: &mut Found,
    ) {
        let options = self.options;
        let report = behavior_diff::diff_programs(before, front, options.max_steps, options.solver);
        for function in report.functions.into_iter().flatten() {
            let file = self.new.short(&function.file);
            let is_known = |it: &Comparison| it.file == file && it.function == function.function;
            if self.new.sources.get(&file).is_none() || state.comparisons.iter().any(is_known) {
                continue;
            }
            self.note_other_result(&file, &function, found);
            state.comparisons.push(Comparison {
                evidence: match function.result {
                    FunctionResult::Equal | FunctionResult::SameWhenBothReturn => {
                        ClauseEvidence::Proved
                    }
                    FunctionResult::Different | FunctionResult::NoDifference => {
                        ClauseEvidence::Sampled
                    }
                    FunctionResult::NotCompared => ClauseEvidence::Unresolved,
                },
                function: function.function,
                file,
                line: function.line,
                changed: function.changed,
                result: function.result,
                calls: function.calls,
                different_calls: function.different_calls,
                reason: function.reason,
            });
        }
    }

    fn note_other_result(&self, file: &str, function: &FunctionReport, found: &mut Found) {
        let Some(example) = &function.example else {
            return;
        };
        let arguments = example.arguments.iter();
        let arguments = arguments.map(|it| format!("{}: {}", it.name, it.value));
        let arguments = arguments.collect::<Vec<_>>().join(", ");
        let name = &function.function;
        let end = |end: &CallEnd| match end {
            CallEnd::Returns(value) => format!("returns {value}"),
            CallEnd::Stops(reason) => format!("stops: {reason}"),
        };
        let message = format!("`{name}({arguments})` has another result");
        let item = Item::new(Check::Behavior, "other_result", message)
            .of(self.new.module(file), name)
            .at(file, function.line)
            .values(
                Some(end(&example.old).into()),
                Some(end(&example.new).into()),
            );
        found.note(item);
    }

    /// The `match` expressions that the source has. Others come from `if let` and `?`.
    fn add_matches(&self, front: &FrontendOutput, state: &mut State) {
        for (index, _) in front.package_items() {
            let file = self.new.short(front.file_of_item(index));
            let Some(source) = self.new.sources.get(&file) else {
                continue;
            };
            for func in front.ir.items[index].functions() {
                visit_block(&func.body, &mut |expr| {
                    let ir::ExprKind::Match { expr: value, arms } = &expr.kind else {
                        return;
                    };
                    let text = source.text.get(expr.span.start..expr.span.end);
                    let text = text.unwrap_or_default();
                    let is_known = |it: &Match| it.file == file && it.start == expr.span.start;
                    if !text.starts_with("match") || state.matches.iter().any(is_known) {
                        return;
                    }
                    let mut names = BTreeSet::new();
                    arms.iter()
                        .for_each(|arm| add_names(&arm.pattern, &mut names));
                    let rest = arms.iter().find(|arm| {
                        use ir::PatternKind::{Var, Wildcard};
                        arm.guard.is_none() && matches!(arm.pattern.kind, Var(_) | Wildcard)
                    });
                    let ty = front.typecheck.expr_types.get(&value.node);
                    state.matches.push(Match {
                        file: file.clone(),
                        start: expr.span.start,
                        rest: rest.map_or(expr.span.start, |arm| arm.pattern.span.start),
                        names,
                        ty: ty.cloned().unwrap_or_default(),
                        tokens: tokens(text),
                    });
                });
            }
        }
    }

    fn finish(&self, mut state: State, found: &mut Found) -> Programs {
        for (version, project, is_old) in [
            (self.old, &mut state.old_project, true),
            (self.new, &mut state.new_project, false),
        ] {
            for (path, source) in &version.sources {
                let label = match is_old {
                    true => self.pairs.old_label(self.old, self.new, path),
                    false => self.pairs.label(self.new, path),
                };
                if let Some(program) = source.program.clone() {
                    project.add_file(&version.path(path), &label, program);
                }
            }
        }
        let changes = state.new_project.changes_since(&mut state.old_project);
        dedup_diagnostics(&mut state.errors);
        dedup_diagnostics(&mut state.known_errors);
        let key = |error: &Diagnostic| self.key_of_error(self.new, error);
        let errors: BTreeSet<_> = state.errors.iter().map(key).collect();
        state.known_errors.retain(|it| !errors.contains(&key(it)));
        dedup_diagnostics(&mut state.weak);
        self.report_errors(&state, found);
        self.report_weak_checks(&state, found);
        self.report_places(&state, found);
        let clauses = self.with_evidence(state.clauses, &state.trials, &state.no_solver);
        if let Some(reason) = state.no_solver {
            found.unknown(Item::new(Check::Solver, "unavailable", reason));
        }
        Programs {
            changes,
            clauses,
            comparisons: state.comparisons,
            matches: state.matches,
            graph: state.graph,
            errors: state.errors,
            old_project: state.old_project,
            new_project: state.new_project,
        }
    }

    fn report_errors(&self, state: &State, found: &mut Found) {
        for error in &state.known_errors {
            let (file, at) = place_of(self.new, error);
            let line = self.new.line_at(&file, at);
            let message = self.new.without_folder(&error.message);
            let message = format!("{}: {message}; the base has this error too", error.code);
            found.note(Item::new(Check::Compile, "known_error", message).at(file, line));
        }
        if state.errors.is_empty() {
            return;
        }
        // The rules of contracts come after the types, so the types are known then.
        let has_other = |it: &&Diagnostic| !it.code.starts_with("E4");
        let mut checks = vec![Check::OpenPlaces, Check::Behavior];
        if state.errors.iter().any(|it| has_other(&it)) {
            checks.extend([Check::Callers, Check::Variants, Check::WeakChecks]);
        }
        for check in checks {
            let message = "the candidate has errors, so this check did not see all of it";
            found.unknown(Item::new(check, "does_not_compile", message));
        }
    }

    fn report_weak_checks(&self, state: &State, found: &mut Found) {
        for diagnostic in &state.weak {
            if state
                .old_weak
                .contains(&self.key_of_error(self.new, diagnostic))
            {
                continue;
            }
            let (file, at) = place_of(self.new, diagnostic);
            if self.new.sources.get(&file).is_none() {
                continue;
            }
            let function = self.new.function_at(&file, at);
            let message = self.new.without_folder(&diagnostic.message);
            let message = format!("{}: {message}", diagnostic.code);
            let item = Item::new(Check::WeakChecks, "says_nothing", message)
                .of(
                    self.new.module(&file),
                    function.map_or("", |it| it.name.as_str()),
                )
                .at(&file, self.new.line_at(&file, at))
                .values(None, Some(source_of(self.new, diagnostic).into()));
            found.proved(item);
        }
    }

    fn report_places(&self, state: &State, found: &mut Found) {
        let mut before = state.old_places.clone();
        for function in &state.new_places {
            if self.new.sources.get(&function.file).is_none() {
                continue;
            }
            let label = self.pairs.label(self.new, &function.file);
            let name = name_of(self.new, function);
            let function_name = format!("{label}::{name}");
            let mut places: Vec<_> = function.places.iter().collect();
            places.retain(|it| it.answer == "open");
            // First the places with the same text, then those that only look different now:
            // `b * a` for `a * b` stops the program as often as before.
            places.retain(|place| {
                let count = before.get_mut(&(function_name.clone(), place_text(place)));
                count.is_none_or(|count| !take_one(count))
            });
            places.retain(|place| {
                let kind = place_kind(place);
                let mut same = before.iter_mut().filter(|((of, text), count)| {
                    *of == function_name && text.starts_with(&kind) && **count > 0
                });
                same.next().is_none_or(|(_, count)| !take_one(count))
            });
            for place in places {
                let kind = match place.detail {
                    "" => place.kind.replace('_', " "),
                    detail => format!("{} ({detail})", place.kind.replace('_', " ")),
                };
                let message = format!(
                    "the compiler does not prove this place, so it can stop the program: {kind}"
                );
                let item = Item::new(Check::OpenPlaces, "new_open_place", message)
                    .of(self.new.module(&function.file), name)
                    .at(&function.file, place.line)
                    .values(None, Some(place.source.clone().into()));
                found.note(item);
            }
        }
    }

    /// Says for each clause what is known about it.
    fn with_evidence(
        &self,
        mut clauses: Vec<Clause>,
        trials: &[Trial],
        no_solver: &Option<String>,
    ) -> Vec<Clause> {
        let mut calls: BTreeMap<(String, String), usize> = BTreeMap::new();
        let mut never_stops = BTreeSet::new();
        for trial in trials {
            let file = self.new.short(&trial.file);
            let Some(function) = self.new.function_at(&file, trial.start) else {
                continue;
            };
            let key = (file, function.name.clone());
            if trial.result == TrialResult::NoneStops {
                never_stops.insert(key.clone());
            }
            calls.insert(key, trial.calls.saturating_sub(trial.failed));
        }
        for clause in &mut clauses {
            if clause.proof != ProofMethod::None {
                clause.evidence = ClauseEvidence::Proved;
                continue;
            }
            let key = (clause.file.clone(), clause.function.clone());
            let calls = calls.get(&key).copied().filter(|calls| *calls > 0);
            clause.sampled_calls = calls.filter(|_| match clause.about {
                // A call that breaks it is no call of the function.
                ClauseKind::Requires | ClauseKind::Invariant => false,
                ClauseKind::Ensures => true,
                // A call that stops can stop here.
                _ => never_stops.contains(&key),
            });
            clause.evidence = match clause.sampled_calls {
                _ if no_solver.is_some() => ClauseEvidence::Unavailable,
                Some(_) => ClauseEvidence::Sampled,
                None => ClauseEvidence::Unresolved,
            };
        }
        clauses.sort_by(|a, b| (&a.file, a.line, a.about).cmp(&(&b.file, b.line, b.about)));
        clauses
    }
}

/// The file in the project and the first byte of a diagnostic.
pub(super) fn place_of(version: &Version, diagnostic: &Diagnostic) -> (String, usize) {
    let span = diagnostic.spans.first();
    span.map_or((String::new(), 0), |it| (version.short(&it.file), it.start))
}

/// The first line of the code that a diagnostic is about.
fn source_of(version: &Version, diagnostic: &Diagnostic) -> String {
    let (file, start) = place_of(version, diagnostic);
    let text = version.sources.get(&file);
    let end = diagnostic.spans.first().map_or(start, |it| it.end);
    let text = text.and_then(|it| it.text.get(start..end));
    let line = text.unwrap_or_default().lines().next().unwrap_or_default();
    line.trim_end().chars().take(MAX_SOURCE).collect()
}

/// The name without the module.
fn name_of<'f>(version: &Version, function: &'f FunctionChecks) -> &'f str {
    let source = version.sources.get(&function.file);
    let module = source.and_then(|it| it.module.as_deref());
    let name = module.and_then(|it| function.key.strip_prefix(it)?.strip_prefix("::"));
    name.unwrap_or(&function.key)
}

fn place_kind(place: &PlaceEntry) -> String {
    format!("{}\n{}\n", place.kind, place.detail)
}

fn place_text(place: &PlaceEntry) -> String {
    place_kind(place) + &place.source
}

/// Whether there was one left.
fn take_one(count: &mut usize) -> bool {
    let has_one = *count > 0;
    *count -= usize::from(has_one);
    has_one
}

/// The variants that a pattern names, without the names of their types.
fn add_names(pattern: &ir::Pattern, names: &mut BTreeSet<String>) {
    use ir::PatternKind as Kind;
    match &pattern.kind {
        Kind::Variant { name, args } => {
            names.insert(name.clone());
            args.iter().for_each(|it| add_names(it, names));
        }
        Kind::Struct { name, fields, .. } => {
            names.insert(name.clone());
            fields.iter().for_each(|it| add_names(&it.pattern, names));
        }
        Kind::Or { patterns } => patterns.iter().for_each(|it| add_names(it, names)),
        Kind::Binding { pattern, .. } => add_names(pattern, names),
        // The type checker decides whether a name is a variant or a new name.
        Kind::Var(name) if name.starts_with(char::is_uppercase) => {
            names.insert(name.clone());
        }
        _ => {}
    }
}
