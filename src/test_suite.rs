//! One program for the tests of a file (#541).
//!
//! The `main` of the program runs the test with the number in [`CASE_VARIABLE`], so the
//! runner compiles the file one time and starts the program one time for each test. A
//! panic, a time limit or an `exit` ends only the process of its own test.
//!
//! The builder first checks the file with the rules of `liyana check`, so both commands report
//! the same errors (#544). An error in one test must not stop the others, so the program
//! leaves out each test with an error. An error at another place is the result of all tests.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use crate::codegen::EditedSource;
use crate::contracts::is_about_weak_checks;
use crate::count_memory;
use crate::diagnostics::{attach_positions, Diagnostic, DiagnosticError};
use crate::driver::{diagnostics_pretty, has_errors, run_frontend_on_text, FrontendOutput, Tests};
use crate::effects::every_effect_clause;
use crate::package_loader::Sources;
use crate::program_tests::named_tests;
use crate::project_root::package_cache_root;
use crate::test_functions::TestFile;
use crate::test_jobs::run_all;
use crate::test_program::{RunError, RunSettings, TestProgram};
use crate::work_dir::WorkDir;

/// The number of the test that the program runs.
const CASE_VARIABLE: &str = "LIYANA_TEST_CASE";

/// `main` asks this C function for the number. It has no name with the prefix `aic_`,
/// because the compiler has those for itself. The variable is gone before the program
/// starts, so a test sees the same environment as every other program.
const SELECTED: &str = "case_of_test_runner";
const SELECTED_RUNTIME: &str = "#include <stdint.h>
#include <stdlib.h>

static int64_t selected = -1;

__attribute__((constructor)) static void select_case_of_test_runner(void) {
    const char* text = getenv(\"LIYANA_TEST_CASE\");
    if (text != NULL) {
        selected = strtoll(text, NULL, 10);
        unsetenv(\"LIYANA_TEST_CASE\");
    }
}

int64_t case_of_test_runner(void) {
    return selected;
}
";

/// The program of a test with a limit calls this C function when the test returned a
/// `Result`. The runner looks at the result after that, so its work does not count.
pub(crate) const END_OF_TEST: &str = "end_of_test_runner";
const END_OF_TEST_RUNTIME: &str = "
void aic_rt_count_end(void);

void end_of_test_runner(void) {
    aic_rt_count_end();
}
";

/// A test for [`build`].
pub(crate) struct Case {
    /// The position in [`TestFile::functions`].
    pub(crate) function: usize,
    /// The statements of `main` that run the test.
    pub(crate) call: String,
}

/// How to build the programs of a file.
pub(crate) struct SuiteOptions<'a> {
    pub(crate) file: &'a Path,
    /// The modules that the calls need.
    pub(crate) imports: &'a [&'a str],
    /// The start of the name of the folder for the files of the program.
    pub(crate) folder: &'a str,
    pub(crate) keeps_folder: bool,
    pub(crate) settings: &'a RunSettings,
}

/// Why a test has no program.
#[derive(Debug, Clone)]
pub(crate) enum BuildError {
    Diagnostics(Vec<Diagnostic>),
    Other(String),
}

#[derive(Debug)]
struct Suite {
    program: TestProgram,
    text: String,
    counts_memory: bool,
    /// The folder of the program, which is there as long as this value.
    work: WorkDir,
}

/// The program of a file, for one of its tests.
#[derive(Debug, Clone)]
pub(crate) struct CaseProgram {
    suite: Arc<Suite>,
    number: usize,
}

impl CaseProgram {
    pub(crate) fn command(&self) -> Command {
        let mut command = self.suite.program.command();
        command.env(CASE_VARIABLE, self.number.to_string());
        if self.suite.counts_memory {
            command.env(count_memory::OUTPUT_VARIABLE, self.memory_counts());
        }
        command
    }

    /// The file for the memory counts of the test, when the program counts.
    pub(crate) fn memory_counts(&self) -> PathBuf {
        let folder = self.suite.work.path();
        folder.join(format!("memory-counts-{}.json", self.number))
    }

    /// Runs `command`, which is one of this program.
    pub(crate) fn output(&self, command: &mut Command) -> Result<Output, RunError> {
        self.suite.program.output(command)
    }

    /// The source of the program.
    pub(crate) fn text(&self) -> &str {
        &self.suite.text
    }
}

/// Builds the programs for `cases`, which are tests of the file. The results have the
/// order of the cases.
pub(crate) fn build(
    cases: &[Case],
    options: &SuiteOptions,
) -> Vec<Result<CaseProgram, BuildError>> {
    let source = match fs::read_to_string(options.file) {
        Ok(source) => source,
        Err(error) => {
            let error = BuildError::Other(error.to_string());
            return cases.iter().map(|_| Err(error.clone())).collect();
        }
    };
    let tests = TestFile::of_file(&source, options.file, options.settings.frontend_options());
    let mut builder = Builder {
        broken: tests.not_callable(&options.file.to_string_lossy()),
        tests,
        cases,
        options,
        results: cases.iter().map(|_| None).collect(),
    };
    builder.build();
    let results = builder.results.into_iter();
    let results = results.map(|it| it.expect("each case has a result"));
    results.collect()
}

/// A folder for the changed copy of `file`. The packages of the file are known there.
pub(crate) fn harness_folder(file: &Path, prefix: &str) -> std::io::Result<WorkDir> {
    let base = package_cache_root(file).unwrap_or_else(std::env::temp_dir);
    WorkDir::create_in(&base.join("harness").join(prefix), prefix)
}

struct Builder<'a> {
    tests: TestFile<'a>,
    cases: &'a [Case],
    options: &'a SuiteOptions<'a>,
    /// What is wrong in a test function.
    broken: BTreeMap<usize, Vec<Diagnostic>>,
    results: Vec<Option<Result<CaseProgram, BuildError>>>,
}

/// Why there is no program for some tests.
enum Fault {
    /// These functions have errors.
    InTests(BTreeMap<usize, Vec<Diagnostic>>),
    Elsewhere(BuildError),
}

impl Builder<'_> {
    /// Builds the program, without the tests that have an error.
    fn build(&mut self) {
        let mut group = (0..self.cases.len()).collect::<Vec<_>>();
        let mut left_out: BTreeSet<_> = self.broken.keys().copied().collect();
        self.finish_broken(&mut group);
        while !group.is_empty() {
            match self.attempt(&group, &left_out) {
                Ok(suite) => {
                    let suite = Arc::new(suite);
                    for (number, case) in group.drain(..).enumerate() {
                        let suite = Arc::clone(&suite);
                        self.results[case] = Some(Ok(CaseProgram { suite, number }));
                    }
                }
                Err(Fault::Elsewhere(error)) => {
                    for case in group.drain(..) {
                        self.results[case] = Some(Err(error.clone()));
                    }
                }
                Err(Fault::InTests(errors)) => {
                    left_out.extend(errors.keys());
                    self.broken.extend(errors);
                    self.finish_broken(&mut group);
                }
            }
        }
    }

    /// Takes the cases of the broken functions out of `group`.
    fn finish_broken(&mut self, group: &mut Vec<usize>) {
        group.retain(|case| {
            let errors = self.errors_of(self.cases[*case].function);
            let is_right = errors.is_none();
            if let Some(errors) = errors {
                self.results[*case] = Some(Err(BuildError::Diagnostics(errors)));
            }
            is_right
        });
    }

    /// The errors of the test `function`, and of the tests that it calls.
    fn errors_of(&self, function: usize) -> Option<Vec<Diagnostic>> {
        let mut errors = self.broken.get(&function)?.clone();
        let mut found = vec![function];
        let mut next = 0;
        while let Some(&caller) = found.get(next) {
            next += 1;
            for (other, of_other) in &self.broken {
                if !found.contains(other) && self.tests.names(caller, *other) {
                    found.push(*other);
                    errors.extend(of_other.iter().cloned());
                }
            }
        }
        Some(errors)
    }

    /// Builds the program for the cases of `group` without the functions `left_out`.
    fn attempt(&self, group: &[usize], left_out: &BTreeSet<usize>) -> Result<Suite, Fault> {
        let other = |error: String| Fault::Elsewhere(BuildError::Other(error));
        let checked = self.tests.checkable(left_out);
        let front = self.load(&checked, &[], left_out, Tests::OfEntry)?;
        self.options
            .settings
            .add_warnings(self.warnings(front, &checked));
        let named = named_tests(&checked.text);
        let (program, calls) = self.program(group, left_out, &named);
        let options = self.options;
        let work = harness_folder(options.file, options.folder);
        let mut work = work.map_err(|error| other(error.to_string()))?;
        if options.keeps_folder {
            work.keep();
        }
        let file = work.path().join("test_case.liy");
        fs::write(&file, &program.text).map_err(|error| other(error.to_string()))?;
        let front = self.load(&program, &calls, left_out, Tests::LeftOut)?;
        let runtime = work.path().join("cases.c");
        let end_of_test = match options.settings.count_memory {
            true => END_OF_TEST_RUNTIME,
            false => "",
        };
        let text = format!("{SELECTED_RUNTIME}{end_of_test}");
        fs::write(&runtime, text).map_err(|error| other(error.to_string()))?;
        let compiled = TestProgram::compile(
            &front,
            options.file,
            Some(&program),
            vec![runtime],
            work.path(),
            "test-bin",
            options.settings,
        );
        Ok(Suite {
            program: compiled.map_err(|error| {
                other(match error.downcast_ref::<DiagnosticError>() {
                    Some(DiagnosticError(diagnostic)) => {
                        diagnostics_pretty(std::slice::from_ref(diagnostic))
                    }
                    None => error.to_string(),
                })
            })?,
            text: program.text,
            counts_memory: self.options.settings.count_memory,
            work,
        })
    }

    /// What says nothing, without the tests of the file that are no case.
    fn warnings(&self, front: FrontendOutput, checked: &EditedSource) -> Vec<Diagnostic> {
        let mut found = front.diagnostics;
        found.retain_mut(|diagnostic| {
            let function = self.function_at(diagnostic, &front.file, checked, &[]);
            let is_case = |it| self.cases.iter().any(|case| case.function == it);
            let is_shown = is_about_weak_checks(diagnostic) && function.is_none_or(is_case);
            if is_shown {
                self.move_to_file(diagnostic, &front.file, checked);
            }
            is_shown
        });
        found
    }

    /// The program with `source` in the place of the text of the file. So it imports the
    /// same modules, and an error gets its position in the file.
    fn load(
        &self,
        source: &EditedSource,
        calls: &[(Range<usize>, usize)],
        left_out: &BTreeSet<usize>,
        tests: Tests,
    ) -> Result<FrontendOutput, Fault> {
        let SuiteOptions { file, settings, .. } = self.options;
        let front = run_frontend_on_text(file, &source.text, settings.frontend_options(), tests);
        let front =
            front.map_err(|error| Fault::Elsewhere(BuildError::Other(error.to_string())))?;
        if !has_errors(&front.diagnostics) {
            return Ok(front);
        }
        let mut in_tests: BTreeMap<usize, Vec<Diagnostic>> = BTreeMap::new();
        let mut elsewhere = Vec::new();
        let errors = front.diagnostics.into_iter();
        for mut error in errors.filter(Diagnostic::is_error) {
            let function = self.function_at(&error, &front.file, source, calls);
            self.move_to_file(&mut error, &front.file, source);
            // A test that is left out is unknown. Its own errors say why.
            let start = error.spans.first().filter(|it| it.file == front.file);
            let unknown = start.and_then(|it| self.tests.named_at(it.start));
            let unknown = unknown.filter(|it| left_out.contains(it));
            let errors = match unknown {
                Some(test) if function.is_none() => self.errors_of(test).unwrap_or_default(),
                Some(_) => Vec::new(),
                None => vec![error],
            };
            match function {
                Some(function) => in_tests.entry(function).or_default().extend(errors),
                None => elsewhere.extend(errors),
            }
        }
        Err(match in_tests.is_empty() {
            true => Fault::Elsewhere(BuildError::Diagnostics(elsewhere)),
            false => Fault::InTests(in_tests),
        })
    }

    /// Gives the spans in `source` their places in the file. Text of the runner has none.
    fn move_to_file(&self, error: &mut Diagnostic, file: &str, source: &EditedSource) {
        error.spans.retain_mut(|span| {
            if span.file != file {
                return true;
            }
            // The error can be that the file ends.
            let is_end = span.start == source.text.len();
            let end = is_end.then_some(self.tests.source().len());
            let Some(start) = source.original_offset(span.start).or(end) else {
                return false;
            };
            span.start = start;
            let end = source.original_offset(span.end);
            span.end = end.unwrap_or(self.tests.source().len()).max(start);
            (span.start_line, span.start_column) = (None, None);
            (span.end_line, span.end_column) = (None, None);
            true
        });
        let text = self.tests.source().to_string();
        let sources = Sources::from([(PathBuf::from(file), text)]);
        attach_positions(error.spans.iter_mut(), &sources);
    }

    /// The text of the program, and where `main` calls each function.
    fn program(
        &self,
        group: &[usize],
        left_out: &BTreeSet<usize>,
        named: &BTreeSet<String>,
    ) -> (EditedSource, Vec<(Range<usize>, usize)>) {
        let imports = self.options.imports;
        let mut program = self.tests.runnable(imports, left_out, named);
        let functions = group.iter().map(|case| self.cases[*case].function);
        let signatures = functions.map(|it| self.tests.functions()[it].signature.as_str());
        if self.options.settings.count_memory {
            let declaration = format!("\nextern \"C\" fn {END_OF_TEST}() -> () effects {{ }};");
            program.text.push_str(&declaration);
        }
        program.text.push_str(&format!(
            "\nextern \"C\" fn {SELECTED}() -> Int effects {{ }};\nfn main() -> Int {} {{\n",
            every_effect_clause(signatures)
        ));
        let mut calls = Vec::new();
        for (number, case) in group.iter().enumerate() {
            let Case { function, call } = &self.cases[*case];
            let start = program.text.len();
            program.text.push_str(&format!(
                "    if unsafe {{ {SELECTED}() }} == {number} {{\n{call}    }};\n"
            ));
            calls.push((start..program.text.len(), *function));
        }
        program.text.push_str("    0\n}\n");
        (program, calls)
    }

    /// The test function with the text that `diagnostic` is about.
    fn function_at(
        &self,
        diagnostic: &Diagnostic,
        file: &str,
        program: &EditedSource,
        calls: &[(Range<usize>, usize)],
    ) -> Option<usize> {
        let span = diagnostic.spans.first().filter(|it| it.file == file)?;
        let call = calls.iter().find(|(range, _)| range.contains(&span.start));
        if let Some((_, function)) = call {
            return Some(*function);
        }
        let offset = program.original_offset(span.start)?;
        let mut functions = self.tests.functions().iter();
        functions.position(|it| it.range.contains(&offset))
    }
}

enum Job<C> {
    Build(PathBuf, Vec<C>),
    Run(C, CaseProgram),
}

/// Builds the programs of `files` and runs their tests. `build` gives the program of each
/// case, or the result of a case that cannot run.
pub(crate) fn run_files<C: Send, R: Send>(
    files: BTreeMap<PathBuf, Vec<C>>,
    at_once: NonZeroUsize,
    build: impl Fn(&Path, &[C]) -> Vec<Result<CaseProgram, R>> + Sync,
    run: impl Fn(&C, &CaseProgram) -> R + Sync,
) -> anyhow::Result<Vec<(C, R)>> {
    let results = Mutex::new(Vec::new());
    let finish = |case, result| {
        let mut results = results.lock().expect("results of the tests");
        results.push((case, result));
    };
    let most = files.values().map(Vec::len).sum();
    let jobs = files
        .into_iter()
        .map(|(file, cases)| Job::Build(file, cases));
    run_all(jobs, at_once, most, |job| match job {
        Job::Build(file, cases) => {
            let programs = build(&file, &cases);
            let mut jobs = Vec::new();
            for (case, program) in cases.into_iter().zip(programs) {
                match program {
                    Ok(program) => jobs.push(Job::Run(case, program)),
                    Err(result) => finish(case, result),
                }
            }
            jobs
        }
        Job::Run(case, program) => {
            let result = run(&case, &program);
            finish(case, result);
            Vec::new()
        }
    })?;
    Ok(results.into_inner().expect("results of the tests"))
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;
    use crate::diagnostics::Severity;

    /// What [`build`] gives for all tests of a file: the number of the program of each
    /// test, or the messages of the errors.
    fn programs(source: &str) -> Vec<(String, Result<usize, Vec<String>>)> {
        let folder = tempdir().expect("tempdir");
        let file = folder.path().join("tests.liy");
        fs::write(&file, source).expect("write tests");
        let tests = TestFile::new(source);
        let cases = tests.functions().iter().enumerate();
        let cases = cases.map(|(function, test)| Case {
            function,
            call: format!("        {}();\n", test.name),
        });
        let options = SuiteOptions {
            file: &file,
            imports: &["std.io"],
            folder: "liyana-suite-test",
            keeps_folder: false,
            settings: &RunSettings::default(),
        };
        let mut suites: Vec<Arc<Suite>> = Vec::new();
        let results = build(&cases.collect::<Vec<_>>(), &options);
        let results = results.into_iter().map(|result| match result {
            Ok(CaseProgram { suite, .. }) => {
                let known = suites.iter().position(|it| Arc::ptr_eq(it, &suite));
                Ok(known.unwrap_or_else(|| {
                    suites.push(suite);
                    suites.len() - 1
                }))
            }
            Err(BuildError::Other(error)) => Err(vec![error]),
            Err(BuildError::Diagnostics(diagnostics)) => {
                let errors = diagnostics.into_iter();
                let errors = errors.filter(|it| it.severity == Severity::Error);
                Err(errors.map(|it| it.message).collect())
            }
        });
        let names = tests.functions().iter().map(|it| it.name.clone());
        names.zip(results).collect()
    }

    fn assert_programs(source: &str, expected: &[(&str, Result<usize, &[&str]>)]) {
        let found = programs(source);
        assert_eq!(found.len(), expected.len(), "{found:#?}");
        for ((name, found), (expected_name, expected)) in found.iter().zip(expected) {
            assert_eq!(name, expected_name);
            match (found, expected) {
                (Ok(found), Ok(expected)) => assert_eq!(found, expected, "{name}"),
                (Err(found), Err(expected)) => {
                    assert_eq!(found.len(), expected.len(), "{name}: {found:#?}");
                    let mut pairs = found.iter().zip(expected.iter());
                    assert!(
                        pairs.all(|(it, part)| it.contains(part)),
                        "{name}: {found:#?}"
                    );
                }
                _ => panic!("{name}: {found:#?} and not {expected:#?}"),
            }
        }
    }

    #[test]
    fn all_tests_of_a_file_have_one_program() {
        let tests = (0..8).map(|it| format!("#[test] fn t{it}() {{ assert_eq({it}, {it}); }}\n"));
        let found = programs(&tests.collect::<String>());
        assert_eq!(found.len(), 8);
        assert!(found.iter().all(|(_, it)| *it == Ok(0)), "{found:#?}");
    }

    #[test]
    fn only_a_test_with_an_error_has_no_program() {
        assert_programs(
            r#"fn half(n: Int) -> Int requires n > 1 { n / 2 }
#[test] fn first() { assert_eq(half(4), 2); }
#[test]
fn wrong_type() -> () requires match 1 { 1 => true, _ => false } {
    let n: Int = "text";
}
#[test] fn calls_a_wrong_test() { wrong_type(); }
#[test] fn has_a_parameter(n: Int) { assert_eq(n, n); }
#[test] fn breaks_a_contract() { let _ = half(1); }
#[test] #[should_panic] fn may_break_a_contract() { let _ = half(1); }
#[test] fn no_expression() { let n = ; }
/// The last one.
#[test] fn last() { assert_eq(half(6), 3); }
"#,
            &[
                ("first", Ok(0)),
                ("wrong_type", Err(&["expected type 'Int', found 'String'"])),
                (
                    "calls_a_wrong_test",
                    Err(&["expected type 'Int', found 'String'"]),
                ),
                ("has_a_parameter", Err(&["on a function with parameters"])),
                ("breaks_a_contract", Err(&["'half' requires `n > 1`"])),
                ("may_break_a_contract", Ok(0)),
                ("no_expression", Err(&["expression"])),
                ("last", Ok(0)),
            ],
        );
    }

    #[test]
    fn an_error_outside_of_the_tests_is_one_of_each_test() {
        let error: Result<usize, &[&str]> = Err(&["expected type 'Int', found 'String'"]);
        assert_programs(
            "fn helper() -> Int { let n: Int = \"text\"; n }
#[test] fn first() { assert_eq(1, 1); }
#[test] fn second() { assert_eq(2, 2); }
#[test] fn third() { assert_eq(3, 3); }
",
            &[("first", error), ("second", error), ("third", error)],
        );
        // A function that is no test needs the first test.
        assert_programs(
            "#[test] fn used() -> () effects { panic } { let n: Int = \"text\"; }
fn helper() -> () effects { panic } { used(); }
#[test] fn other() { assert_eq(1, 1); }
",
            &[("used", error), ("other", error)],
        );
    }

    #[test]
    fn the_program_keeps_the_lines_of_the_file() {
        let source = r#"
#[test]
fn test_addition() -> () {
    assert_eq(1 + 1, 2);
    assert_ne(1, 2);
}
#[test]
fn left_out() -> () {
    assert(false);
}
#[test]
fn stays() -> () { assert(true); }
"#;
        let folder = tempdir().expect("tempdir");
        let settings = RunSettings::default();
        let options = SuiteOptions {
            file: &folder.path().join("tests.liy"),
            imports: &["std.io"],
            folder: "liyana-suite-test",
            keeps_folder: false,
            settings: &settings,
        };
        let case = |function, name: &str| Case {
            function,
            call: format!("        {name}();\n"),
        };
        let cases = [
            case(0, "test_addition"),
            case(1, "left_out"),
            case(2, "stays"),
        ];
        let builder = Builder {
            tests: TestFile::new(source),
            cases: &cases,
            options: &options,
            broken: BTreeMap::new(),
            results: Vec::new(),
        };
        let (program, calls) = builder.program(&[0, 2], &BTreeSet::from([1]), &BTreeSet::new());
        let text = &program.text;
        assert!(
            !text.contains("#[test]") && !text.contains("left_out"),
            "{text}"
        );
        for name in ["fn assert(", "fn assert_eq[T](", "fn assert_ne[T]("] {
            assert!(text.contains(name), "{text}");
        }
        let line = |text: &str, part: &str| text.lines().position(|it| it.contains(part));
        for part in ["    assert_ne(1, 2);", "{ assert(true); }"] {
            assert_eq!(line(text, part), line(source, part), "{text}");
        }
        assert!(text.contains(
            "fn main() -> Int effects { io, fs, net, time, rand, env, proc, concurrency, panic, diverge }"
        ));
        // Assertions panic, so the test function gets the `panic` effect.
        assert!(text.contains("fn test_addition() -> () effects { io, panic }"));
        let calls = calls
            .iter()
            .map(|(range, function)| (&text[range.clone()], *function));
        let calls = calls.collect::<Vec<_>>();
        assert!(calls[0].0.contains("test_addition();") && calls[0].1 == 0);
        assert!(calls[1].0.contains("stays();") && calls[1].1 == 2);
        assert!(calls[1].0.contains("== 1 {"), "{calls:?}");
    }
}
