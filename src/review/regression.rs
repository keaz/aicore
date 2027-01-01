//! `--bug-fix`: whether a new test fails on the base and passes on the candidate.
//!
//! The base is one more copy, which gets the new and the changed tests of the candidate and
//! what only tests use ([`parts`]). It never gets code of the program, so a test that needs
//! such code has no answer. Both sides run each test twice with the same seed, the same
//! time limit and the rules of the base.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;

use super::assertions::{is_assert, is_in_tests, is_snapshot, without_name};
use super::pairs::Pairs;
use super::version::{Function, Source, Version};
use super::{Check, Found, Item, Options};
use crate::attr_test_runner::run_attribute_tests_with_settings;
use crate::diagnostics::Lines;
use crate::lexer::{self, TokenKind};
use crate::project_files::ProjectFile;
use crate::property_test_runner::run_property_tests_with_settings;
use crate::test_functions::TestKind;
use crate::test_harness::{CaseEnd, HarnessCase};
use crate::test_program::RunSettings;

mod parts;

use parts::{test_files, Parts};

/// How often each side runs a test. Another result in one of the runs says that the test
/// proves nothing.
const RUNS: usize = 2;

/// The longest text of a result in the report.
const MAX_DETAILS: usize = 2_000;

/// What the check did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Regression {
    /// How often each side ran a test.
    pub runs: usize,
    /// What the copy of the base got from the candidate.
    pub put_in_base: Vec<PutIn>,
    pub tests: Vec<RegressionTest>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PutIn {
    /// The file in the candidate.
    pub file: String,
    /// The file in the copy of the base, which can have another path.
    pub base_file: String,
    /// The tests, and what only tests use. Empty for a file that is there for tests only,
    /// which the base gets as a whole.
    pub items: Vec<String>,
}

/// A new or changed test.
#[derive(Debug, Clone, Serialize)]
pub struct RegressionTest {
    /// `attribute` or `property`.
    pub kind: &'static str,
    pub file: String,
    pub name: String,
    pub reason: &'static str,
    /// Whether the test shows the defect, by its result or because a person says so.
    pub shows_defect: bool,
    /// The result of each run.
    pub base: Vec<&'static str>,
    pub candidate: Vec<&'static str>,
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Passed,
    /// An assertion of the tests failed.
    Assertion,
    /// The test returned an `Err`.
    Error,
    /// Something else stopped the test.
    Panic,
    NotBuilt,
    TooLong,
}

impl End {
    fn text(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Assertion => "assertion_failed",
            Self::Error => "returned_error",
            Self::Panic => "panicked",
            Self::NotBuilt => "does_not_compile",
            Self::TooLong => "timeout",
        }
    }
}

#[derive(Debug, Clone)]
struct Run {
    end: End,
    details: String,
}

/// The file and the name of a test.
type Key = (String, String);

struct Selected<'v> {
    path: &'v str,
    source: &'v Source,
    function: &'v Function,
}

pub(super) struct Sides<'v> {
    pub(super) old: &'v Version,
    pub(super) new: &'v Version,
    pub(super) pairs: &'v Pairs,
}

/// `base` makes one more copy of the base. `settings` are the ones that the tests of the
/// candidate ran with, or `None` when these did not run.
pub(super) fn check(
    sides: &Sides,
    base: impl FnOnce() -> Result<Version, String>,
    settings: Option<&RunSettings>,
    options: &Options,
    found: &mut Found,
) -> Regression {
    let mut report = Regression {
        runs: RUNS,
        ..Regression::default()
    };
    let mut is_shown = false;
    let mut is_open = whole_programs(sides, found, &mut is_shown);
    let selected = selected(sides);
    if !selected.is_empty() {
        let mut stop = |message: String| {
            let message = format!("the new tests did not run on the base: {message}");
            found.unknown(Item::new(Check::RegressionTests, "not_run", message));
        };
        let Some(settings) = settings else {
            stop("the tests of the candidate did not run".to_string());
            return report;
        };
        let base = match base() {
            Ok(base) => base,
            Err(error) => {
                stop(error);
                return report;
            }
        };
        let mut base = Base {
            copy: base,
            whole: BTreeSet::new(),
        };
        let placed = match base.put_in(sides, &selected, options, &mut report.put_in_base) {
            Ok(placed) => placed,
            Err(error) => {
                stop(base.copy.without_folder(&error));
                return report;
            }
        };
        let on_candidate = selected.iter().map(Selected::key).collect();
        let on_base = placed.values().flatten().cloned().collect();
        let results = runs(sides.new, on_candidate, settings, options.seed, |_, _| true);
        let results = results.and_then(|of_candidate| {
            let is_of_tests = |path: &str, at| base.is_of_tests(path, at);
            let of_base = runs(&base.copy, on_base, settings, options.seed, is_of_tests)?;
            Ok((of_candidate, of_base))
        });
        let (of_candidate, of_base) = match results {
            Ok(results) => results,
            Err(error) => {
                let error = sides.new.without_folder(&error);
                stop(base.copy.without_folder(&error));
                return report;
            }
        };
        for test in &selected {
            let place = placed.get(&test.key()).and_then(Option::as_ref);
            let of_base = place.map(|it| of_base.get(it).map_or(&[][..], Vec::as_slice));
            let of_candidate = of_candidate.get(&test.key());
            let of_candidate = of_candidate.map_or(&[][..], Vec::as_slice);
            let words = NewWords { sides, test };
            let answer = answer(of_base, of_candidate, &words);
            let shows_defect = answer.report(sides.new, test, of_base, of_candidate, found);
            is_shown |= shows_defect == Some(true);
            is_open |= shows_defect.is_none();
            let texts = |runs: &[Run]| runs.iter().map(|it| it.end.text()).collect();
            report.tests.push(RegressionTest {
                kind: match test.function.test {
                    Some(TestKind::Property { .. }) => "property",
                    _ => "attribute",
                },
                file: test.path.to_string(),
                name: test.function.name.clone(),
                reason: answer.reason,
                shows_defect: shows_defect == Some(true),
                base: texts(of_base.unwrap_or_default()),
                candidate: texts(of_candidate),
            });
        }
    }
    // A test without an answer can still be the one.
    if !is_shown && !is_open {
        let message = "no new or changed test shows the defect: a test of a bug fix fails on the \
                       base and passes on the candidate";
        found.proved(Item::new(
            Check::RegressionTests,
            "no_regression_test",
            message,
        ));
    }
    report
}

/// The new and the changed tests of the candidate. A test with another name or in another
/// file is no new one.
fn selected<'v>(sides: &Sides<'v>) -> Vec<Selected<'v>> {
    let old_sources = sides.old.sources.values();
    let old_functions = old_sources.flat_map(|it| &it.functions);
    let old_tests = old_functions.filter(|it| it.test.is_some());
    let old_tests: BTreeSet<_> = old_tests.map(without_name).collect();
    let mut selected = Vec::new();
    for (path, source) in sides.new.sources.iter().filter(|(_, it)| !it.is_fixture) {
        let tests = source.functions.iter().filter(|it| it.test.is_some());
        let new = tests.filter(|it| !old_tests.contains(&without_name(it)));
        selected.extend(new.map(|function| Selected {
            path,
            source,
            function,
        }));
    }
    selected
}

/// The programs that are tests as a whole. `liyana` runs none of them on the base. The answer
/// says whether one of them is open.
fn whole_programs(sides: &Sides, found: &mut Found, is_shown: &mut bool) -> bool {
    let Sides { old, new, .. } = sides;
    let mut is_open = false;
    let programs = new.sources.iter().filter(|(_, source)| source.is_fixture);
    let programs = programs.map(|(path, _)| path.as_str());
    let files = new.files.checksums.keys();
    let files = files.filter(|path| new.is_in_project(path) && is_snapshot(path));
    for path in programs.chain(files.map(|path| new.in_project(path))) {
        if old.checksum(path) == new.checksum(path) {
            continue;
        }
        let message = "a new or changed test program; only functions with `#[test]` and \
                       `#[property]` run on the base";
        let item = Item::new(Check::RegressionTests, "unsupported", message).at(path, 0);
        match found.open(item) {
            true => *is_shown = true,
            false => is_open = true,
        }
    }
    is_open
}

impl Selected<'_> {
    fn key(&self) -> Key {
        (self.path.to_string(), self.function.name.clone())
    }
}

/// The copy of the base with the tests of the candidate.
struct Base {
    copy: Version,
    /// The files that are there for tests only.
    whole: BTreeSet<String>,
}

impl Base {
    /// Puts the tests in. The answer has the place of each test, or `None` for one that
    /// cannot be put in.
    fn put_in(
        &mut self,
        sides: &Sides,
        selected: &[Selected],
        options: &Options,
        report: &mut Vec<PutIn>,
    ) -> Result<BTreeMap<Key, Option<Key>>, String> {
        let Sides { old, new, pairs } = sides;
        let (old_files, new_files) = (test_files(old), test_files(new));
        self.whole.clone_from(&old_files);
        let mut modules: BTreeMap<String, String> = BTreeMap::new();
        for (path, source) in &old.sources {
            modules.extend(source.module.clone().map(|it| (it, path.clone())));
        }
        // The files of the tests, with the data that they read.
        for path in new.files.checksums.keys() {
            if !new.is_in_project(path) {
                continue;
            }
            let path = new.in_project(path);
            let is_wanted = match new.sources.get(path) {
                Some(source) => !source.is_fixture && new_files.contains(path),
                None => is_data_of_tests(path, options),
            };
            if !is_wanted || old.checksum(path) == new.checksum(path) {
                continue;
            }
            // The base has code of the program there, or in another file for this module.
            let module = new.sources.get(path).and_then(|it| it.module.as_ref());
            let is_of_program = old.sources.iter().any(|(file, source)| {
                let is_same =
                    file == path || (module.is_some() && source.module.as_ref() == module);
                is_same && !old_files.contains(file)
            });
            if is_of_program {
                continue;
            }
            let before = pairs.old_path(path).filter(|it| old_files.contains(*it));
            if let Some(before) = before.filter(|it| !new.sources.contains_key(*it)) {
                remove(&self.copy.path(before))?;
                self.whole.remove(before);
                modules.retain(|_, file| file != before);
            }
            if let Some(module) = module {
                modules.insert(module.clone(), path.to_string());
            }
            if new.sources.contains_key(path) {
                self.whole.insert(path.to_string());
            }
            copy(&new.path(path), &self.copy.path(path))?;
            report.push(PutIn {
                file: path.to_string(),
                base_file: path.to_string(),
                items: Vec::new(),
            });
        }
        let is_missing = |module: &[String]| {
            let module = module.join(".");
            let mut sources = new.sources.values();
            !modules.contains_key(&module) && sources.any(|it| it.module.as_ref() == Some(&module))
        };

        let mut placed = BTreeMap::new();
        let mut files: BTreeMap<&str, Vec<&Selected>> = BTreeMap::new();
        for test in selected {
            files.entry(test.path).or_default().push(test);
        }
        for (path, tests) in files {
            let source = tests[0].source;
            if new_files.contains(path) && self.whole.contains(path) {
                // An import of a module that only the candidate has would stop each test of
                // the file, and not only the ones that need it.
                let text = parts::without_imports(source, is_missing);
                write(&self.copy.path(path), &text)?;
                placed.extend(tests.iter().map(|it| (it.key(), Some(it.key()))));
                continue;
            }
            let base_file = pairs.old_path(path).filter(|it| {
                // A test that moved from the program to a file of its own is new there.
                !new_files.contains(path) || old_files.contains(*it)
            });
            let has_module = |it: &String| modules.contains_key(it);
            let is_taken = base_file.is_none() && source.module.as_ref().is_some_and(has_module);
            let before = match base_file {
                Some(file) => old.sources[file].program.is_some().then(|| {
                    let text = &old.sources[file].text;
                    Some(text.as_str())
                }),
                None => (!is_taken && !old.path(path).exists()).then_some(None),
            };
            let names = tests.iter().map(|it| it.function.name.as_str());
            let names = names.collect::<BTreeSet<_>>();
            let merged = before.and_then(|before| parts::merge(before, source, &names, is_missing));
            let Some(merged) = merged else {
                placed.extend(tests.iter().map(|it| (it.key(), None)));
                continue;
            };
            let base_file = base_file.unwrap_or(path);
            write(&self.copy.path(base_file), &merged.text)?;
            for test in &tests {
                let name = test.function.name.clone();
                let place = merged.items.contains(&name);
                let place = place.then(|| (base_file.to_string(), name));
                placed.insert(test.key(), place);
            }
            report.push(PutIn {
                file: path.to_string(),
                base_file: base_file.to_string(),
                items: merged.items.into_iter().collect(),
            });
        }
        Ok(placed)
    }

    /// Whether the text at `line` and `column` of a file is an assertion of the tests.
    fn is_of_tests(&self, path: &str, (line, column): (usize, usize)) -> bool {
        let text = fs::read_to_string(self.copy.path(path)).unwrap_or_default();
        let lines = Lines::new(&text);
        let mut places = text.char_indices().map(|(at, _)| at);
        let Some(at) = places.find(|at| lines.position(*at) == (line, column)) else {
            return false;
        };
        is_assertion_at(&text[at..])
            && (self.whole.contains(path) || Parts::of(&text).is_of_tests(at))
    }
}

/// Whether `text` starts with a call such as `assert_eq(..)`, `testing.fail(..)` or
/// `panic(..)`.
fn is_assertion_at(text: &str) -> bool {
    let line = text.lines().next().unwrap_or_default();
    let (tokens, _) = lexer::lex(line, "");
    let mut name = None;
    for token in tokens {
        match token.kind {
            TokenKind::Ident(text) => name = Some(text),
            TokenKind::Dot => {}
            _ => break,
        }
    }
    name.is_some_and(|it| is_assert(&it) || it == "panic")
}

/// Whether the path has data that the tests read. The rules, the packages and the C code
/// are those of the base.
fn is_data_of_tests(path: &str, options: &Options) -> bool {
    const NO_DATA: [&str; 10] = ["liy", "aic", "a", "c", "cc", "cpp", "dylib", "h", "o", "so"];
    let name = path.rsplit('/').next().unwrap_or(path);
    let extension = name.rsplit_once('.').map_or("", |(_, it)| it);
    is_in_tests(path)
        && !matches!(
            ProjectFile::of(name),
            Some(ProjectFile::Manifest | ProjectFile::Lock)
        )
        && !NO_DATA.contains(&extension)
        && !is_snapshot(path)
        && options.sandbox_config.as_deref() != Some(path)
}

fn cannot(what: &str, path: &Path, error: &std::io::Error) -> String {
    format!("cannot {what} `{}`: {error}", path.display())
}

/// The files of a commit are read-only. So a file that is there makes room for the new one.
/// The new one is read-only too, because a test has to find the same on both sides.
fn write(path: &Path, text: &str) -> Result<(), String> {
    make_room(path)?;
    fs::write(path, text).map_err(|error| cannot("write", path, &error))?;
    protect(path)
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    make_room(to)?;
    fs::copy(from, to).map_err(|error| cannot("write", to, &error))?;
    protect(to)
}

fn make_room(path: &Path) -> Result<(), String> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(|error| cannot("make", folder, &error))?;
    }
    match fs::symlink_metadata(path) {
        Ok(_) => remove(path),
        Err(_) => Ok(()),
    }
}

fn protect(path: &Path) -> Result<(), String> {
    let protected = fs::metadata(path).and_then(|it| {
        let mut permissions = it.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions)
    });
    protected.map_err(|error| cannot("protect", path, &error))
}

fn remove(path: &Path) -> Result<(), String> {
    fs::remove_file(path).map_err(|error| cannot("remove", path, &error))
}

/// Runs the tests. `is_of_tests` says whether a place in a file is an assertion of a test.
fn runs(
    version: &Version,
    mut tests: BTreeSet<Key>,
    settings: &RunSettings,
    seed: u64,
    is_of_tests: impl Fn(&str, (usize, usize)) -> bool,
) -> Result<BTreeMap<Key, Vec<Run>>, String> {
    let root = version.root();
    let mut runs: BTreeMap<Key, Vec<Run>> = BTreeMap::new();
    for _ in 0..RUNS {
        if tests.is_empty() {
            break;
        }
        let only = tests
            .iter()
            .map(|(file, name)| (root.join(file), name.clone()));
        let settings = RunSettings {
            only: Some(Arc::new(only.collect())),
            ..settings.clone()
        };
        let cases = || {
            let tests = run_attribute_tests_with_settings(&root, None, seed, &settings)?;
            let properties = run_property_tests_with_settings(&root, None, seed, &settings)?;
            Ok::<_, anyhow::Error>([tests.cases, properties.cases].concat())
        };
        for case in cases().map_err(|error| format!("{error:#}"))? {
            let path = version.short(&case.file);
            let (file, name) = path.split_once("::").unwrap_or((path.as_str(), ""));
            let key = (file.to_string(), name.to_string());
            let run = Run {
                end: end_of(version, file, &case, &is_of_tests),
                details: shown_details(&version.without_folder(&case.details)),
            };
            // Another run gives the same.
            if matches!(run.end, End::NotBuilt | End::TooLong) {
                tests.remove(&key);
            }
            runs.entry(key).or_default().push(run);
        }
    }
    Ok(runs)
}

fn end_of(
    version: &Version,
    file: &str,
    case: &HarnessCase,
    is_of_tests: impl Fn(&str, (usize, usize)) -> bool,
) -> End {
    match case.end {
        CaseEnd::Passed => return End::Passed,
        CaseEnd::NotBuilt => return End::NotBuilt,
        CaseEnd::TooLong => return End::TooLong,
        CaseEnd::Failed => {}
    }
    // A test with `#[should_panic]` that did not.
    if case.details.starts_with("expected panic") {
        return End::Assertion;
    }
    // A program can write such a text itself, and the real one is the last.
    let Some((_, panic)) = case.details.rsplit_once("Liyana panic") else {
        return End::Panic;
    };
    let Some(place) = panic.strip_prefix(" at ") else {
        // The runner calls `test_result`, so this assertion has no place.
        return match panic.contains("message: the test returned Err(") {
            true => End::Error,
            false => End::Panic,
        };
    };
    let place = || {
        let (place, _) = place.split_once(": ")?;
        let (place, column) = place.rsplit_once(':')?;
        let (path, line) = place.rsplit_once(':')?;
        Some((path, (line.parse().ok()?, column.parse().ok()?)))
    };
    let Some((path, at)) = place() else {
        return End::Panic;
    };
    // The path starts at the package of the test.
    let folders = Path::new(file).ancestors().skip(1);
    let mut paths = folders.map(|it| it.join(path).to_string_lossy().replace('\\', "/"));
    let path = paths.find(|it| version.path(it).is_file());
    match path.is_some_and(|it| is_of_tests(&it, at)) {
        true => End::Assertion,
        false => End::Panic,
    }
}

/// The part of the details that is the same in each run.
fn shown_details(details: &str) -> String {
    let end = details.find("stack backtrace:").unwrap_or(details.len());
    let details = details[..end].trim_end();
    match details.char_indices().nth(MAX_DETAILS) {
        Some((end, _)) => format!("{}...", &details[..end]),
        None => details.to_string(),
    }
}

/// The words that only the program of the candidate has.
struct NewWords<'v> {
    sides: &'v Sides<'v>,
    test: &'v Selected<'v>,
}

impl NewWords<'_> {
    /// Whether an error on the base is about a name that only the candidate has.
    fn explain(&self, details: &str) -> bool {
        let of_tests = test_files(self.sides.new);
        let sources = self.sides.new.sources.iter();
        let sources = sources.filter(|(path, _)| !of_tests.contains(*path));
        let new = sources.flat_map(|(_, source)| parts::words_of_program(source));
        let new: BTreeSet<_> = new.collect();
        let old = self.sides.old.sources.values();
        let old: BTreeSet<_> = old.flat_map(|it| parts::words(&it.text)).collect();
        let used: BTreeSet<_> = parts::words(&self.test.source.text).collect();
        let is_part = |letter: char| letter.is_alphanumeric() || letter == '_';
        let mut named = details.split(|letter| !is_part(letter));
        named.any(|it| new.contains(it) && used.contains(it) && !old.contains(it))
    }
}

struct Answer {
    reason: &'static str,
    message: &'static str,
    kind: Kind,
}

enum Kind {
    Evidence,
    Finding,
    /// A person can say that the test shows the defect.
    Open,
    Unknown,
}

/// What the runs of a test say. `base` is `None` for a test that the base cannot have.
fn answer(base: Option<&[Run]>, candidate: &[Run], words: &NewWords) -> Answer {
    let answer = |kind, reason, message| Answer {
        reason,
        message,
        kind,
    };
    let has = |runs: &[Run], end| runs.iter().any(|it| it.end == end);
    let differs = |runs: &[Run]| runs.iter().any(|it| it.end != runs[0].end);
    if has(candidate, End::TooLong) {
        let message = "does not end in time on the candidate";
        return answer(Kind::Unknown, "timeout", message);
    }
    if differs(candidate) {
        let message = "has another result in each run on the candidate";
        return answer(Kind::Unknown, "flaky", message);
    }
    if candidate.is_empty() || !has(candidate, End::Passed) {
        let message = "does not pass on the candidate";
        return answer(Kind::Finding, "fails_on_candidate", message);
    }
    let Some(base) = base else {
        let message = "cannot be put into the base without code of the program";
        return answer(Kind::Open, "not_separable", message);
    };
    if has(base, End::TooLong) {
        let message = "does not end in time on the base";
        return answer(Kind::Open, "timeout_on_base", message);
    }
    if differs(base) {
        let message = "has another result in each run on the base";
        return answer(Kind::Unknown, "flaky", message);
    }
    match base.first().map(|it| (it.end, &it.details)) {
        Some((End::Assertion, _)) => {
            let message = "fails on the base and passes on the candidate";
            answer(Kind::Evidence, "fails_on_base", message)
        }
        Some((End::Passed, _)) => {
            let message = "passes on the base too, so it does not show the defect";
            answer(Kind::Finding, "passes_on_base", message)
        }
        Some((End::Error, _)) => {
            let message = "returns an `Err` on the base, and no assertion says that this is the \
                           defect";
            answer(Kind::Open, "error_on_base", message)
        }
        Some((End::Panic, _)) => {
            let message = "stops on the base, but at no assertion of a test";
            answer(Kind::Open, "panics_on_base", message)
        }
        Some((End::NotBuilt, details)) if words.explain(details) => {
            let message = "needs a name that only the candidate has";
            answer(Kind::Open, "new_api", message)
        }
        Some((End::NotBuilt | End::TooLong, _)) | None => {
            let message = "does not compile on the base";
            answer(Kind::Open, "does_not_compile", message)
        }
    }
}

impl Answer {
    /// Puts the answer into the report. The result says whether the test shows the defect,
    /// and is `None` when nobody knows.
    fn report(
        &self,
        new: &Version,
        test: &Selected,
        base: Option<&[Run]>,
        candidate: &[Run],
        found: &mut Found,
    ) -> Option<bool> {
        let Function { name, start, .. } = test.function;
        // The run that is not as good as the others says why.
        let details = |runs: &[Run]| {
            let runs = runs.iter();
            let run = runs.max_by_key(|it| it.end != End::Passed)?;
            let text = match run.end {
                End::Passed => "passed".to_string(),
                _ => run.details.clone(),
            };
            Some(Value::from(text))
        };
        let message = format!("the test `{name}` {}", self.message);
        let item = Item::new(Check::RegressionTests, self.reason, message)
            .of(new.module(test.path), name)
            .at(test.path, new.line_at(test.path, *start))
            .values(details(base.unwrap_or_default()), details(candidate));
        match self.kind {
            Kind::Evidence => {
                found.note(item);
                Some(true)
            }
            Kind::Finding => {
                found.proved(item);
                Some(false)
            }
            Kind::Open => found.open(item).then_some(true),
            Kind::Unknown => {
                found.unknown(item);
                None
            }
        }
    }
}
