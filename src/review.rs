//! `liyana review --base <revision>`: what a change of a project does to its proofs, its tests
//! and its callers, in one report with one verdict.
//!
//! The two versions are copies: the files of a commit, and the files of the checkout or of
//! another commit ([`version`]). Nothing here changes the checkout. The other modules are
//! the checks:
//!
//! - [`programs`] compiles the programs, and asks the other parts of the compiler,
//! - [`api`] reads the changes that `liyana diff --semantic` finds,
//! - [`assertions`] compares the text of the tests,
//! - [`rules`] says what the tests may do, and runs them,
//! - [`regression`] runs the new tests on the base too,
//! - [`evidence`] reads the reports of other tools.
//!
//! A check that was requested and has no answer makes the review incomplete. So a tool that
//! is missing, or a time limit, never looks like a good answer.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::package_git::checkout::{Checkout, Files};
use crate::project_files::ProjectFile;
use crate::semantic_diff::SemanticChange;
use crate::source_files::is_source;
use crate::work_dir::WorkDir;

pub(crate) use self::version::Source as ReviewSource;
use self::version::Version;

mod api;
mod assertions;
mod evidence;
mod pairs;
mod programs;
mod regression;
mod rules;
mod version;

pub use self::evidence::{EvidenceEntry, EvidenceStatus};
pub use self::programs::{Clause, ClauseEvidence, Comparison};
pub use self::regression::{PutIn, Regression, RegressionTest};
pub use self::rules::{is_path_in_project, Rules, TestResult};

/// The version of `docs/agent-tooling/schemas/review.schema.json`.
const SCHEMA_VERSION: &str = "1.0";

/// What the user asked for.
#[derive(Debug, Clone, Serialize)]
pub struct Options {
    /// The folder of the project.
    #[serde(skip)]
    pub path: PathBuf,
    pub base: String,
    /// The commit to review in place of the files of the checkout.
    pub head: Option<String>,
    /// Whether `z3` has to answer.
    pub solver: bool,
    pub offline: bool,
    /// How many seconds a test may run.
    pub timeout: u64,
    pub seed: u64,
    /// The most steps of one call when the two versions are compared.
    pub max_steps: u32,
    /// The path of the policy in the project.
    pub sandbox_config: Option<String>,
    #[serde(skip)]
    pub evidence: Vec<PathBuf>,
    pub require_evidence: Vec<String>,
    /// Whether a new test has to fail on the base.
    pub bug_fix: bool,
    /// The findings that a person accepts, with the reasons.
    #[serde(skip)]
    pub accept: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Findings,
    Incomplete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    /// The two versions are there, and they stay as they are.
    Sources,
    /// The candidate has no errors.
    Compile,
    Contracts,
    /// Effects, capabilities, C code and the packages of others.
    Authority,
    PublicApi,
    Callers,
    /// Variants that a `_` takes.
    Variants,
    /// The text of the tests.
    Assertions,
    /// Clauses, tests and assertions that say nothing.
    WeakChecks,
    /// The run of the tests.
    Tests,
    /// The new tests, which fail on the base when they show the defect.
    RegressionTests,
    OpenPlaces,
    Behavior,
    Solver,
    Evidence,
    Exceptions,
}

const CHECKS: [Check; 16] = [
    Check::Sources,
    Check::Compile,
    Check::Contracts,
    Check::Authority,
    Check::PublicApi,
    Check::Callers,
    Check::Variants,
    Check::Assertions,
    Check::WeakChecks,
    Check::Tests,
    Check::RegressionTests,
    Check::OpenPlaces,
    Check::Behavior,
    Check::Solver,
    Check::Evidence,
    Check::Exceptions,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Passed,
    Findings,
    Unknown,
    NotRequested,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Certainty {
    /// The compiler or a run shows it.
    Proved,
    /// It can be right. A person has to decide.
    Review,
}

/// Something that a reader should know.
#[derive(Debug, Clone, Serialize)]
pub struct Item {
    /// Names the item for `--accept`. Another version of one of the two sides has another
    /// one.
    pub id: String,
    pub check: Check,
    /// The kind of the item, for a program that reads the report.
    pub reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub certainty: Option<Certainty>,
    /// The item has no answer, and a person can give one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub can_be_accepted: bool,
    /// Why a person accepted it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub module: String,
    /// The function, the test, the type or the constant.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub item: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub line: usize,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new: Option<Value>,
}

fn is_zero(line: &usize) -> bool {
    *line == 0
}

impl Item {
    fn new(check: Check, reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            id: String::new(),
            check,
            reason,
            certainty: None,
            can_be_accepted: false,
            accepted: None,
            module: String::new(),
            item: String::new(),
            file: String::new(),
            line: 0,
            message: message.into(),
            old: None,
            new: None,
        }
    }

    fn at(mut self, file: impl Into<String>, line: usize) -> Self {
        (self.file, self.line) = (file.into(), line);
        self
    }

    fn of(mut self, module: impl Into<String>, item: impl Into<String>) -> Self {
        (self.module, self.item) = (module.into(), item.into());
        self
    }

    fn values(mut self, old: Option<Value>, new: Option<Value>) -> Self {
        (self.old, self.new) = (old, new);
        self
    }

    /// The number of the item, with the checksums `sides` of both versions.
    fn number(&self, sides: &str) -> String {
        let text = serde_json::json!([
            sides,
            self.check,
            self.reason,
            self.module,
            self.item,
            self.file,
            self.line,
            self.message,
            self.old,
            self.new,
        ]);
        let number = Sha256::digest(text.to_string());
        let number = number.iter().take(8);
        number.map(|byte| format!("{byte:02x}")).collect()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckReport {
    pub check: Check,
    pub status: Status,
    /// The findings that nobody accepted.
    pub findings: usize,
    pub accepted: usize,
    pub notes: usize,
    pub unknown: usize,
}

/// One of the two versions.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Side {
    /// `commit` or `working_tree`.
    pub kind: &'static str,
    /// The commit, or the one under the changes of the checkout.
    pub commit: Option<String>,
    /// The checksum of all files.
    pub checksum: Option<String>,
    pub files: usize,
    /// The checkout has changes that no commit has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_uncommitted_changes: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ChangedFiles {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Exception {
    pub id: String,
    pub reason: String,
    /// `false` when the report has no finding with this id.
    pub is_used: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Summary {
    pub findings: usize,
    pub accepted: usize,
    pub notes: usize,
    pub unknown: usize,
}

/// The report of `liyana review`.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub schema_version: &'static str,
    pub phase: &'static str,
    pub compiler_version: &'static str,
    pub verdict: Verdict,
    /// The folder of the project in the repository.
    pub project: String,
    pub base: Side,
    pub candidate: Side,
    pub options: Options,
    pub changed_files: ChangedFiles,
    pub summary: Summary,
    pub checks: Vec<CheckReport>,
    /// What stops the verdict `pass`, if nobody accepted it.
    pub findings: Vec<Item>,
    /// What has no answer. It stops the verdict too, also next to findings.
    pub unknown: Vec<Item>,
    /// What is good to know, and normal in a good change.
    pub notes: Vec<Item>,
    pub exceptions: Vec<Exception>,
    /// The clauses of the candidate, and who proved them.
    pub clauses: Vec<Clause>,
    /// The changed functions that ran in both versions.
    pub comparisons: Vec<Comparison>,
    /// What `liyana diff --semantic` finds.
    pub changes: Vec<SemanticChange>,
    pub rules: Rules,
    pub tests: Vec<TestResult>,
    /// The new tests on both sides, for `--bug-fix`.
    pub regression: Regression,
    pub evidence: Vec<EvidenceEntry>,
}

/// What the checks have found so far.
#[derive(Default)]
struct Found {
    findings: Vec<Item>,
    unknown: Vec<Item>,
    notes: Vec<Item>,
    /// The ids that a person accepts, with the reasons.
    accept: BTreeMap<String, String>,
    used: BTreeSet<String>,
    /// How many items have the same number.
    numbers: BTreeMap<String, usize>,
    sides: String,
}

impl Found {
    fn proved(&mut self, item: Item) -> bool {
        self.finding(item, Certainty::Proved)
    }

    fn review(&mut self, item: Item) -> bool {
        self.finding(item, Certainty::Review)
    }

    /// Adds a finding. The answer says whether a person accepted it.
    fn finding(&mut self, mut item: Item, certainty: Certainty) -> bool {
        item.certainty = Some(certainty);
        let is_accepted = self.decide(&mut item);
        self.findings.push(item);
        is_accepted
    }

    /// Adds something without an answer that a person can give. The result says whether a
    /// person did.
    fn open(&mut self, mut item: Item) -> bool {
        item.can_be_accepted = true;
        let is_accepted = self.decide(&mut item);
        self.unknown.push(item);
        is_accepted
    }

    fn decide(&mut self, item: &mut Item) -> bool {
        self.name(item);
        item.accepted = self.accept.get(&item.id).cloned();
        let is_accepted = item.accepted.is_some();
        if is_accepted {
            self.used.insert(item.id.clone());
        }
        is_accepted
    }

    fn unknown(&mut self, mut item: Item) {
        self.name(&mut item);
        self.unknown.push(item);
    }

    fn note(&mut self, mut item: Item) {
        self.name(&mut item);
        self.notes.push(item);
    }

    fn name(&mut self, item: &mut Item) {
        let number = item.number(&self.sides);
        let count = self.numbers.entry(number.clone()).or_default();
        *count += 1;
        item.id = match count {
            1 => number,
            _ => format!("{number}-{count}"),
        };
    }
}

/// Compares the two versions. The report also says why, when a version is not there.
pub fn review(options: Options) -> anyhow::Result<Report> {
    let mut report = Report {
        schema_version: SCHEMA_VERSION,
        phase: "review",
        compiler_version: env!("CARGO_PKG_VERSION"),
        verdict: Verdict::Incomplete,
        project: String::new(),
        base: Side {
            kind: "commit",
            ..Side::default()
        },
        candidate: Side {
            kind: match options.head {
                Some(_) => "commit",
                None => "working_tree",
            },
            ..Side::default()
        },
        options,
        changed_files: ChangedFiles::default(),
        summary: Summary::default(),
        checks: Vec::new(),
        findings: Vec::new(),
        unknown: Vec::new(),
        notes: Vec::new(),
        exceptions: Vec::new(),
        clauses: Vec::new(),
        comparisons: Vec::new(),
        changes: Vec::new(),
        rules: Rules::default(),
        tests: Vec::new(),
        regression: Regression::default(),
        evidence: Vec::new(),
    };
    let mut found = Found {
        accept: report.options.accept.iter().cloned().collect(),
        ..Found::default()
    };
    // The copies go away with this folder, also after a signal.
    let work = WorkDir::new("review")?;
    if let Err((reason, message)) = compare(&mut report, &mut found, work.path()) {
        found.unknown(Item::new(Check::Sources, reason, message));
    }
    finish(&mut report, found);
    Ok(report)
}

/// Why there is nothing to compare: the reason code and the text.
type Missing = (&'static str, String);

fn compare(report: &mut Report, found: &mut Found, work: &Path) -> Result<(), Missing> {
    let options = report.options.clone();
    let folder = options.path.canonicalize();
    let folder = folder.map_err(|error| {
        let path = options.path.display();
        ("no_project", format!("`{path}` cannot be read: {error}"))
    })?;
    let checkout = Checkout::of(&folder).map_err(|error| {
        let path = options.path.display();
        let message = format!("`{path}` is in no checkout of a git repository: {error}");
        ("no_repository", message)
    })?;
    let root = checkout.root().canonicalize();
    let root = root.unwrap_or_else(|_| checkout.root().to_path_buf());
    let project = folder.strip_prefix(&root).unwrap_or(Path::new(""));
    report.project = match project.to_string_lossy() {
        path if path.is_empty() => ".".to_string(),
        path => path.replace('\\', "/"),
    };

    let commit = |name: &str, reason| checkout.commit(name).map_err(|error| (reason, error));
    let copy = |commit: &str, folder: &str, reason| {
        let files = checkout.write_commit(commit, &work.join(folder));
        files.map_err(|error| {
            (
                reason,
                format!("the files of `{commit}` are missing: {error}"),
            )
        })
    };
    let base = commit(&options.base, "missing_base")?;
    let base_files = copy(&base, "base", "missing_base")?;
    report.base.commit = Some(base.clone());
    let files = match &options.head {
        Some(head) => {
            let head = commit(head, "missing_head")?;
            let files = copy(&head, "candidate", "missing_head")?;
            report.candidate.commit = Some(head);
            files
        }
        None => {
            let files = checkout.files(Some(&work.join("candidate")));
            let files = files.map_err(|error| ("unreadable_files", error))?;
            // A repository can have no commit yet, but not when it has a base.
            let head = commit("HEAD", "missing_head")?;
            let committed = match head == base {
                true => base_files.checksum(),
                false => copy(&head, "head", "missing_head")?.checksum(),
            };
            let _ = std::fs::remove_dir_all(work.join("head"));
            report.candidate.commit = Some(head);
            report.candidate.has_uncommitted_changes = Some(files.checksum() != committed);
            files
        }
    };
    for (side, files) in [
        (&mut report.base, &base_files),
        (&mut report.candidate, &files),
    ] {
        side.checksum = Some(files.checksum());
        side.files = files.checksums.len();
    }
    let checksums = [&report.base.checksum, &report.candidate.checksum];
    found.sides = checksums.into_iter().flatten().cloned().collect();
    report.changed_files = changed_files(&base_files, &files);
    let candidate_checksum = files.checksum();
    let version = |folder: &str, files| {
        Version::new(work.join(folder), project, files).map_err(|error| ("unreadable_files", error))
    };
    let old = version("base", base_files)?;
    let new = version("candidate", files)?;
    if !new.root().is_dir() {
        let message = "the candidate has no files in the folder of the project";
        return Err(("no_project", message.to_string()));
    }
    skipped_files(&old, &new, found);

    let pairs = pairs::Pairs::new(&old, &new);
    let programs = programs::check(&old, &new, &pairs, &options, found);
    api::check(&old, &new, &pairs, &programs, found);
    report.changes = programs.changes;
    report.clauses = programs.clauses;
    report.comparisons = programs.comparisons;
    assertions::check(&old, &new, &pairs, found);
    let settings;
    (report.rules, report.tests, settings) = rules::check(&old, &new, &pairs, &options, found);
    if options.bug_fix {
        let one_more = || {
            let folder = "base_with_tests";
            let files = checkout.write_commit(&base, &work.join(folder))?;
            Version::new(work.join(folder), project, files)
        };
        let sides = regression::Sides {
            old: &old,
            new: &new,
            pairs: &pairs,
        };
        report.regression = regression::check(&sides, one_more, settings.as_ref(), &options, found);
    }
    let sides = [&report.base.checksum, &report.candidate.checksum];
    let sides = sides.map(|it| it.clone().unwrap_or_default());
    report.evidence = evidence::check(&options, &sides, found);

    if options.head.is_none() {
        let now = checkout.files(None).map(|files| files.checksum());
        if now.as_ref() != Ok(&candidate_checksum) {
            found.unknown(Item::new(
                Check::Sources,
                "changed_during_run",
                "the files of the checkout changed during the review; run it again",
            ));
        }
    }
    Ok(())
}

fn changed_files(old: &Files, new: &Files) -> ChangedFiles {
    let mut changed = ChangedFiles::default();
    for (path, checksum) in &new.checksums {
        match old.checksums.get(path) {
            None => changed.added.push(path.clone()),
            Some(before) if before != checksum => changed.changed.push(path.clone()),
            Some(_) => {}
        }
    }
    let gone = old.checksums.keys();
    let gone = gone.filter(|path| !new.checksums.contains_key(*path));
    changed.removed = gone.cloned().collect();
    changed
}

/// Symbolic links and submodules are in no copy.
fn skipped_files(old: &Version, new: &Version, found: &mut Found) {
    for path in &new.files.links {
        let message = "a symbolic link, which the review does not follow";
        // A program can need the file behind it.
        let name = path.rsplit('/').next().unwrap_or(path);
        if is_source(Path::new(path)) || ProjectFile::of(name).is_some() {
            found.unknown(Item::new(Check::Sources, "link", message).at(path, 0));
        } else if !old.files.links.contains(path) {
            found.note(Item::new(Check::Sources, "link", message).at(path, 0));
        }
    }
    for path in &new.files.submodules {
        let message = "a submodule, which the review leaves out";
        found.note(Item::new(Check::Sources, "submodule", message).at(path, 0));
    }
}

/// Computes the status of the checks and the verdict.
fn finish(report: &mut Report, mut found: Found) {
    for (id, reason) in &report.options.accept {
        let is_used = found.used.contains(id);
        if !is_used {
            let message = format!(
                "nothing in this review that a person can accept has the id `{id}`; an item gets \
                 another id when one of the two versions changes"
            );
            found.unknown(Item::new(Check::Exceptions, "stale_exception", message));
        }
        report.exceptions.push(Exception {
            id: id.clone(),
            reason: reason.clone(),
            is_used,
        });
    }
    let options = &report.options;
    let is_requested = |check| match check {
        Check::Solver => options.solver,
        Check::Evidence => !options.evidence.is_empty() || !options.require_evidence.is_empty(),
        Check::Exceptions => !options.accept.is_empty(),
        Check::RegressionTests => options.bug_fix,
        _ => true,
    };
    let is_compared = report.candidate.checksum.is_some() && report.base.checksum.is_some();
    for check in CHECKS {
        let count = |items: &[Item], is_counted: fn(&Item) -> bool| {
            let items = items.iter().filter(|it| it.check == check);
            items.filter(|it| is_counted(it)).count()
        };
        let findings = count(&found.findings, |it| it.accepted.is_none());
        let unknown = count(&found.unknown, |it| it.accepted.is_none());
        report.checks.push(CheckReport {
            check,
            status: match () {
                () if !is_requested(check) => Status::NotRequested,
                () if unknown > 0 || !is_compared => Status::Unknown,
                () if findings > 0 => Status::Findings,
                () => Status::Passed,
            },
            findings,
            accepted: count(&found.findings, |it| it.accepted.is_some())
                + count(&found.unknown, |it| it.accepted.is_some()),
            notes: count(&found.notes, |_| true),
            unknown,
        });
    }
    let sum = |number: fn(&CheckReport) -> usize| report.checks.iter().map(number).sum();
    report.summary = Summary {
        findings: sum(|it| it.findings),
        accepted: sum(|it| it.accepted),
        notes: sum(|it| it.notes),
        unknown: sum(|it| it.unknown),
    };
    let has = |status| report.checks.iter().any(|it| it.status == status);
    report.verdict = match () {
        () if has(Status::Unknown) => Verdict::Incomplete,
        () if has(Status::Findings) => Verdict::Findings,
        () => Verdict::Pass,
    };
    for items in [&mut found.findings, &mut found.unknown, &mut found.notes] {
        items.sort_by(|a, b| {
            let key = |it: &Item| (it.check, it.file.clone(), it.line, it.item.clone());
            key(a).cmp(&key(b))
        });
    }
    (report.findings, report.unknown, report.notes) = (found.findings, found.unknown, found.notes);
}

/// The report for a reader.
pub fn render(report: &Report) -> String {
    let mut out = String::new();
    let mut line = |line: String| {
        let _ = writeln!(out, "{line}");
    };
    let Summary {
        findings,
        accepted,
        notes,
        unknown,
    } = report.summary;
    let name = |value: Value| value.as_str().unwrap_or_default().replace('_', " ");
    let verdict = name(serde_json::json!(report.verdict));
    line(format!(
        "review: {verdict} ({findings} findings, {accepted} accepted, {unknown} without an \
         answer, {notes} notes)"
    ));
    let side = |side: &Side| {
        let commit = side.commit.as_deref().unwrap_or("missing");
        let commit = commit.get(..12).unwrap_or(commit);
        match side.has_uncommitted_changes {
            Some(true) => format!("{commit} with changes that are not committed"),
            _ => commit.to_string(),
        }
    };
    line(format!("  base: {}", side(&report.base)));
    line(format!("  candidate: {}", side(&report.candidate)));
    let parts = [
        ("findings", &report.findings),
        ("without an answer", &report.unknown),
        ("notes", &report.notes),
    ];
    for (title, items) in parts {
        if items.is_empty() {
            continue;
        }
        line(format!("{title}:"));
        for item in items {
            let place = match (item.file.as_str(), item.line) {
                ("", _) => String::new(),
                (file, 0) => format!("{file}: "),
                (file, at) => format!("{file}:{at}: "),
            };
            let certainty = match item.certainty {
                Some(Certainty::Review) => ", needs a decision",
                _ => "",
            };
            let check = name(serde_json::json!(item.check));
            line(format!(
                "  {place}{} [{check}: {}{certainty}]",
                item.message, item.reason
            ));
            for (side, value) in [("old", &item.old), ("new", &item.new)] {
                if let Some(value) = value {
                    let text = value.as_str().map_or(value.to_string(), str::to_string);
                    let lines = text.lines().map(str::trim_end);
                    let lines: Vec<_> = lines.filter(|it| !it.is_empty()).collect();
                    let text = lines.join("\n      ");
                    line(format!("    {side}: {text}"));
                }
            }
            match &item.accepted {
                Some(reason) => line(format!("    accepted: {reason}")),
                None if item.certainty.is_some() || item.can_be_accepted => {
                    line(format!("    id: {}", item.id));
                }
                None => {}
            }
        }
    }
    let not_requested = report.checks.iter();
    let not_requested = not_requested.filter(|it| it.status == Status::NotRequested);
    let not_requested = not_requested.map(|it| name(serde_json::json!(it.check)));
    let not_requested = not_requested.collect::<Vec<_>>();
    if !not_requested.is_empty() {
        line(format!("not requested: {}", not_requested.join(", ")));
    }
    out
}
