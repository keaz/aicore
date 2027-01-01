//! What the compiler knows about the costs of single functions: `liyana context --ownership`,
//! `liyana query --ownership`, and the hover of an editor that asks for it.
//!
//! The facts are those of the ownership report ([`super::report`]). An answer has the most
//! important ones, says how many it leaves out, and has the command for all of them.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;

use super::compare::cost_order;
use super::contracts::{self, Promise};
use super::report::{self, Declaration, Form, FunctionCosts, ProgramCosts, ShareSite, SiteEntry};
use super::Profile;
use crate::driver::{
    resolve_native_link_options, run_frontend_for_costs, FrontendOptions, FrontendOutput,
};
use crate::ir;
use crate::machine_paths::canonical_machine_path;
use crate::ownership::keeper_words;
use crate::package_loader::Sources;
use crate::parameter_modes::{ModeIndex, MAX_PROGRAMS};
use crate::project_root::find_project_root;
use crate::type_names::written;

/// How many entries each list of an answer has at most.
const SHOWN: usize = 5;

/// What an answer has for each function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    /// What a call can do, and what the attributes promise.
    Short,
    /// Also the most important places, and the command for the report.
    Places,
}

/// The build and the cost model that the answers are for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Basis {
    pub model_version: &'static str,
    pub target: &'static str,
    pub profile: &'static str,
}

impl Default for Basis {
    fn default() -> Self {
        Self {
            model_version: report::MODEL_VERSION,
            target: report::TARGET,
            profile: Profile::Program.name(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// `instances` has the answers.
    Known,
    /// The program has other errors than broken promises, so nothing is known.
    ProgramHasErrors,
    /// The source has no code for the function: a method that a trait only declares, or a
    /// function of C or of the runtime.
    NoBody,
    /// The symbol is a type, a constant or something else that nobody calls.
    NotAFunction,
    /// Nobody looked: no program could be loaded, or the query has too many of them.
    NotChecked,
}

/// What is known about one function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Evidence {
    pub status: Status,
    /// The `digest` of the program in the report, for the same texts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// The attributes about costs. Missing when the compiler has not read the function.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub promises: Option<Vec<Promise>>,
    /// The function, or each instance of a generic one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instances: Option<Listed<InstanceCosts>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstanceCosts {
    pub key: String,
    /// As in the report: each other operation is absent when `unknown` is empty.
    pub possible: Vec<&'static str>,
    pub unknown: Vec<&'static str>,
    pub share_count: usize,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub top: Option<Top>,
}

/// The places that cost most.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Top {
    pub sites: Listed<SiteEntry>,
    pub shares: Listed<ShareSite>,
    /// The command for everything that is known, also about the functions that this one
    /// calls.
    pub evidence: Vec<String>,
}

/// The first entries of a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Listed<T> {
    pub entries: Vec<T>,
    pub returned: usize,
    pub total: usize,
    pub complete: bool,
}

impl<T> Listed<T> {
    fn first_of(mut entries: Vec<T>) -> Self {
        let total = entries.len();
        entries.truncate(SHOWN);
        Self {
            returned: entries.len(),
            total,
            complete: entries.len() == total,
            entries,
        }
    }
}

impl Evidence {
    pub fn without_answer(status: Status) -> Self {
        Self {
            status,
            digest: None,
            promises: None,
            instances: None,
        }
    }
}

/// The functions that somebody asks about, and what the programs say.
pub struct EvidenceIndex<'a> {
    detail: Detail,
    sources: &'a Sources,
    /// The functions for which another program can have a better answer.
    open: BTreeSet<Declaration>,
    found: BTreeMap<Declaration, Evidence>,
    /// The entry files of the programs that were added.
    entries: BTreeSet<String>,
}

impl<'a> EvidenceIndex<'a> {
    /// `functions` have the canonical path of their file. `sources` has the text of the
    /// files that differ from the one on disk.
    pub fn new(
        functions: impl IntoIterator<Item = Declaration>,
        detail: Detail,
        sources: &'a Sources,
    ) -> Self {
        Self {
            detail,
            sources,
            open: functions.into_iter().collect(),
            found: BTreeMap::new(),
            entries: BTreeSet::new(),
        }
    }

    /// Whether another program can have a better answer for one of the functions.
    pub fn is_open(&self) -> bool {
        !self.open.is_empty()
    }

    /// The answer for a function that [`EvidenceIndex::new`] got.
    pub fn take(&mut self, function: &Declaration) -> Evidence {
        let found = self.found.remove(function);
        found.unwrap_or_else(|| Evidence::without_answer(Status::NotChecked))
    }

    /// Answers for the functions of a compiled program. `liyana check <input>` checks it.
    pub fn add(&mut self, front: &mut FrontendOutput, input: &Path) {
        self.entries
            .insert(canonical_machine_path(Path::new(&front.file)));
        // The names of the files in the program, by their canonical paths.
        let files = front.module_files.values().chain([&front.file]);
        let files: BTreeMap<String, String> = files
            .map(|file| (canonical_machine_path(Path::new(file)), file.clone()))
            .collect();
        let of_program = |function: &Declaration| {
            let (file, start, name) = function;
            Some((files.get(file)?.clone(), *start, name.clone()))
        };
        let asked = self.open.iter();
        let asked: Vec<(Declaration, Declaration)> = asked
            .filter_map(|function| Some((of_program(function)?, function.clone())))
            .collect();
        if asked.is_empty() {
            return;
        }
        let declared_at: BTreeSet<Declaration> = asked.iter().map(|it| it.0.clone()).collect();
        let program = self.costs_of(front, &declared_at);
        let mut costs: BTreeMap<&Declaration, Vec<&FunctionCosts>> = BTreeMap::new();
        for function in program.iter().flat_map(|program| &program.functions) {
            costs
                .entry(&function.declared_at)
                .or_default()
                .push(function);
        }
        let declared = declared_functions(front, &declared_at);
        for (here, function) in asked {
            let costs = costs.remove(&here).unwrap_or_default();
            let has_code = costs.iter().any(|it| !it.has_no_instance());
            let promises = declared.get(&here).map(|function| {
                contracts::promises(function, &here.0, &front.diagnostics, has_code)
            });
            let evidence = match &program {
                None => Evidence {
                    promises,
                    ..Evidence::without_answer(Status::ProgramHasErrors)
                },
                // The program has the file and not the function, for example because the
                // text on disk is another one now.
                Some(_) if promises.is_none() => continue,
                Some(_) if costs.is_empty() => Evidence {
                    promises,
                    ..Evidence::without_answer(Status::NoBody)
                },
                Some(program) => self.known(program, promises, &costs, input),
            };
            if evidence.status != Status::ProgramHasErrors {
                self.open.remove(&function);
            }
            self.found.insert(function, evidence);
        }
    }

    /// Compiles the files of the functions without an answer, and those of a program with
    /// errors: a file can be right when another one is wrong. `modes` gets the programs
    /// too.
    pub fn complete(&mut self, modes: &mut ModeIndex) {
        let files = self.open.iter().map(|(file, _, _)| file.clone());
        let files: BTreeSet<String> = files.filter(|it| !self.entries.contains(it)).collect();
        if files.len() > MAX_PROGRAMS {
            return;
        }
        for file in files {
            // An earlier program can have had the file.
            if self.open.iter().any(|function| function.0 == file) {
                self.add_program(Path::new(&file), modes);
            }
        }
    }

    /// Compiles the program at `path`, a file or a project, and adds it. One that cannot be
    /// loaded adds nothing.
    pub fn add_program(&mut self, path: &Path, modes: &mut ModeIndex) {
        let options = FrontendOptions::default();
        if let Ok(mut front) = run_frontend_for_costs(path, options, self.sources) {
            // The modes come second: they need no analysis when the costs did one.
            self.add(&mut front, path);
            modes.add(&front);
        }
    }

    /// `None` for a program with other errors than broken promises.
    fn costs_of(
        &self,
        front: &mut FrontendOutput,
        declared_at: &BTreeSet<Declaration>,
    ) -> Option<ProgramCosts> {
        let mut errors = front.diagnostics.iter().filter(|it| it.is_error());
        if !errors.all(contracts::is_about_promise) {
            return None;
        }
        let root = find_project_root(Path::new(&front.file));
        let link = resolve_native_link_options(&root).ok()?;
        let request = report::Request {
            form: match self.detail {
                Detail::Short => Form::Short,
                Detail::Places => Form::Full,
            },
            function: None,
            declared_at: Some(declared_at),
            profile: Profile::Program,
            root: &root,
            sources: self.sources,
        };
        report::program_costs(front, &link, &request).ok()
    }

    fn known(
        &self,
        program: &ProgramCosts,
        promises: Option<Vec<Promise>>,
        costs: &[&FunctionCosts],
        input: &Path,
    ) -> Evidence {
        let instances = costs.iter().map(|costs| InstanceCosts {
            key: costs.key.clone(),
            possible: costs.possible.clone(),
            unknown: costs.unknown.clone(),
            share_count: costs.share_count,
            top: top_of(costs, input),
        });
        let has_places = self.detail == Detail::Places;
        Evidence {
            status: Status::Known,
            digest: has_places.then(|| program.digest.clone()),
            promises,
            instances: Some(Listed::first_of(instances.collect())),
        }
    }
}

/// The functions of the program that are declared at `places`, with their attributes. A
/// method with a default body is there twice; both have the attributes.
fn declared_functions<'f>(
    front: &'f FrontendOutput,
    places: &BTreeSet<Declaration>,
) -> BTreeMap<Declaration, &'f ir::Function> {
    let files: BTreeSet<&str> = places.iter().map(|(file, _, _)| file.as_str()).collect();
    let mut found = BTreeMap::new();
    for (at, item) in front.ir.items.iter().enumerate() {
        let file = front.file_of_item(at);
        if !files.contains(file) {
            continue;
        }
        for function in item.functions() {
            let name = written(&function.name);
            let name = name.rsplit("::").next().unwrap_or_default();
            let place = (file.to_string(), function.span.start, name.to_string());
            if places.contains(&place) {
                found.entry(place).or_insert(function);
            }
        }
    }
    found
}

/// The places that run again in a loop come first, then those with the most costly work.
/// Equal ones stay in the order of the source.
fn top_of(costs: &FunctionCosts, input: &Path) -> Option<Top> {
    let details = costs.details.as_ref()?;
    let mut sites = details.sites.clone();
    sites.sort_by_key(|site| (Reverse(site.in_loop), site_order(site)));
    let mut shares = details.shares.clone();
    shares.sort_by_key(|share| Reverse(share.in_loop));
    let command = [
        "liyana",
        "check",
        &input.to_string_lossy(),
        "--report-ownership",
        "--function",
        &costs.key,
        "--json",
    ];
    Some(Top {
        sites: Listed::first_of(sites),
        shares: Listed::first_of(shares),
        evidence: command.map(str::to_string).to_vec(),
    })
}

/// A place with code that nobody knows can copy.
fn site_order(site: &SiteEntry) -> usize {
    let reached = site.reaches.iter().flatten();
    let known = site.operations.keys().chain(reached);
    let unknown = site.unknown.first().map(|_| &"copy");
    let all = known.chain(unknown).map(|name| cost_order(name));
    all.min().unwrap_or(usize::MAX)
}

/// The answer for a reader, one line for each fact.
pub fn lines(evidence: &Evidence) -> Vec<String> {
    let mut lines = Vec::new();
    match evidence.status {
        Status::Known => {}
        Status::ProgramHasErrors => lines.push("unknown: the program has errors".to_string()),
        Status::NoBody => lines.push("unknown: the source has no code for it".to_string()),
        Status::NotAFunction => lines.push("none: this is no function".to_string()),
        Status::NotChecked => lines.push("unknown: no program with it was checked".to_string()),
    }
    let instances = evidence.instances.as_ref();
    for instance in instances.iter().flat_map(|it| &it.entries) {
        let possible = match instance.possible.as_slice() {
            [] => "none".to_string(),
            possible => possible.join(", "),
        };
        let unknown = match instance.unknown.as_slice() {
            [] => String::new(),
            unknown => format!(", and unknown ({})", unknown.join(", ")),
        };
        lines.push(format!("{}: {possible}{unknown}", instance.key));
        let Some(top) = &instance.top else { continue };
        lines.extend(
            top.sites
                .entries
                .iter()
                .map(|site| format!("  {}", site_line(site))),
        );
        lines.extend(left_out(&top.sites, "  ", "places"));
        lines.extend(top.shares.entries.iter().map(|share| {
            let in_loop = if share.in_loop { ", in a loop" } else { "" };
            let keeper = keeper_words(share.kept_by.kind, share.kept_by.name.as_deref());
            let (at, value) = (share.at, &share.value);
            format!(
                "  {}:{} second owner of {value}{in_loop}: {keeper}",
                at.line, at.column
            )
        }));
        lines.extend(left_out(&top.shares, "  ", "second owners"));
        lines.push(format!("  all: {}", shell_text(&top.evidence)));
    }
    lines.extend(instances.and_then(|all| left_out(all, "", "instances")));
    for promise in evidence.promises.iter().flatten() {
        let status = promise.status.words();
        lines.push(format!("#[{}]: {status}", promise.attribute));
    }
    lines
}

fn site_line(site: &SiteEntry) -> String {
    let at = site.span.map(|it| format!("{}:{} ", it.line, it.column));
    let in_loop = if site.in_loop { ", in a loop" } else { "" };
    let reached = site.reaches.iter().flatten();
    let mut work: Vec<&str> = site.operations.keys().chain(reached).copied().collect();
    work.sort_by_key(|name| (cost_order(name), *name));
    work.dedup();
    if !site.unknown.is_empty() {
        work.push("unknown");
    }
    let work = match work.as_slice() {
        [] => "none".to_string(),
        work => work.join(", "),
    };
    format!("{}{}{in_loop}: {work}", at.unwrap_or_default(), site.key)
}

/// The command as somebody writes it in a shell.
fn shell_text(command: &[String]) -> String {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "_-./:=".contains(c);
    let words = command.iter().map(|word| match word.chars().all(is_plain) {
        true => word.clone(),
        false => format!("'{}'", word.replace('\'', r"'\''")),
    });
    words.collect::<Vec<_>>().join(" ")
}

fn left_out<T>(list: &Listed<T>, indent: &str, what: &str) -> Option<String> {
    let count = list.total - list.returned;
    (count > 0).then(|| format!("{indent}and {count} more {what}"))
}
