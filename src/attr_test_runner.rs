use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use crate::allocation_limit::{not_counted, AllocationLimit, Allocations};
use crate::diagnostics::Diagnostic;
use crate::driver::diagnostics_pretty;
use crate::settings;
use crate::test_functions::{attribute_errors, TestFile, TestKind};
use crate::test_harness::{collect_aic_files, CaseEnd, HarnessCase, HarnessMode, HarnessReport};
use crate::test_program::RunSettings;
use crate::test_suite::{self, run_files, BuildError, Case, CaseProgram, SuiteOptions};

const ATTRIBUTE_CATEGORY: &str = "attribute-test";
/// A test that failed, with the reason.
type Failure = (String, CaseEnd);

/// How a test ended, and what it requested when it has a limit.
type CaseResult = (Result<String, Failure>, Option<Allocations>);

/// The case of a file with attributes that do nothing.
const ATTRIBUTES_CASE: &str = "<attributes>";

fn env_truthy(name: &str, default: bool) -> bool {
    let Some(raw) = settings::var_os(name) else {
        return default;
    };
    let text = raw.to_string_lossy();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return default;
    }
    !matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    )
}

#[derive(Debug, Clone)]
struct AttributeTestCase {
    file: PathBuf,
    name: String,
    /// The position in the test functions of the file.
    function: usize,
    should_panic: bool,
    returns_result: bool,
    /// The most memory that the test may request.
    limit: Option<AllocationLimit>,
    /// The statement that runs the test.
    call: String,
    /// The errors to report in place of a run.
    attribute_errors: Vec<Diagnostic>,
}

pub fn run_attribute_tests(
    root: &Path,
    filter: Option<&str>,
    seed: u64,
) -> anyhow::Result<HarnessReport> {
    run_attribute_tests_with_settings(root, filter, seed, &RunSettings::default())
}

pub fn run_attribute_tests_with_settings(
    root: &Path,
    filter: Option<&str>,
    seed: u64,
    settings: &RunSettings,
) -> anyhow::Result<HarnessReport> {
    let mut files = Vec::new();
    collect_aic_files(root, &mut files)?;
    files.sort();

    let mut discovered = Vec::new();
    for file in files {
        if is_fixture_harness_path(&file) {
            continue;
        }
        let source = fs::read_to_string(&file)?;
        discovered.extend(discover_attribute_tests(&source, &file));
    }
    discovered.retain(|case| settings.is_wanted(&case.file, &case.name));

    if let Some(raw_filter) = filter {
        let needle = raw_filter.trim().to_ascii_lowercase();
        if !needle.is_empty() {
            discovered.retain(|case| {
                case.name.to_ascii_lowercase().contains(&needle)
                    || case
                        .file
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .contains(&needle)
                    // The test that the filter names can be one that never runs.
                    || !case.attribute_errors.is_empty()
                        && fs::read_to_string(&case.file)
                            .is_ok_and(|text| text.to_ascii_lowercase().contains(&needle))
            });
        }
    }

    let mut report = HarnessReport {
        root: root.to_string_lossy().to_string(),
        mode: HarnessMode::All,
        opt_level: settings.opt_level,
        total: 0,
        passed: 0,
        failed: 0,
        by_category: BTreeMap::new(),
        cases: Vec::new(),
        warnings: Vec::new(),
        replay: None,
    };

    if discovered.is_empty() {
        return Ok(report);
    }

    let mut files: BTreeMap<PathBuf, Vec<AttributeTestCase>> = BTreeMap::new();
    let mut finished = Vec::new();
    for case in discovered {
        if case.attribute_errors.is_empty() {
            files.entry(case.file.clone()).or_default().push(case);
        } else {
            let errors = diagnostics_pretty(&case.attribute_errors);
            finished.push((case, (Err((errors, CaseEnd::NotBuilt)), None)));
        }
    }
    let build = |file: &Path, cases: &[AttributeTestCase]| build_programs(file, cases, settings);
    let run = |case: &AttributeTestCase, program: &CaseProgram| {
        let result = run_attribute_case(case, program, seed);
        let result = result.map_err(|error| (error.to_string(), CaseEnd::of_error(&error)));
        match case.limit {
            Some(limit) => with_limit(result, limit, &case.file, program),
            None => (result, None),
        }
    };
    finished.extend(run_files(files, settings.jobs, build, run)?);
    finished.sort_by(|lhs, rhs| {
        lhs.0
            .file
            .cmp(&rhs.0.file)
            .then(lhs.0.name.cmp(&rhs.0.name))
    });

    for (case, (result, allocations)) in finished {
        let passed = result.is_ok();
        let (details, end) = match result {
            Ok(details) => (details, CaseEnd::Passed),
            Err(failure) => failure,
        };
        report.total += 1;
        *report
            .by_category
            .entry(ATTRIBUTE_CATEGORY.to_string())
            .or_default() += 1;

        if passed {
            report.passed += 1;
        } else {
            report.failed += 1;
        }

        let assertion = if passed {
            None
        } else {
            crate::test_harness::parse_assertion_failure(&details)
        };
        report.cases.push(HarnessCase {
            category: ATTRIBUTE_CATEGORY.to_string(),
            file: format!("{}::{}", case.file.to_string_lossy(), case.name),
            passed,
            details,
            assertion,
            allocations,
            end,
        });
    }

    Ok(report)
}

fn discover_attribute_tests(source: &str, file: &Path) -> Vec<AttributeTestCase> {
    let errors = attribute_errors(source, &file.to_string_lossy());
    let errors = (!errors.is_empty()).then(|| AttributeTestCase {
        file: file.to_path_buf(),
        name: ATTRIBUTES_CASE.to_string(),
        function: 0,
        should_panic: false,
        returns_result: false,
        limit: None,
        call: String::new(),
        attribute_errors: errors,
    });
    let tests = TestFile::new(source);
    // The case with the errors of the attributes has theirs.
    let not_callable = tests.not_callable("");
    let tests = tests.functions().iter().enumerate();
    let tests = tests.filter(|(index, _)| !not_callable.contains_key(index));
    let tests = tests.filter_map(|(index, test)| match test.kind {
        TestKind::Test { should_panic } => Some(AttributeTestCase {
            file: file.to_path_buf(),
            name: test.name.clone(),
            function: index,
            should_panic,
            returns_result: test.returns_result,
            limit: test.limit,
            call: test.call(""),
            attribute_errors: Vec::new(),
        }),
        TestKind::Property { .. } => None,
    });
    errors.into_iter().chain(tests).collect()
}

/// The program of each case, or why the case cannot run. The tests with a limit have a
/// program of their own that counts, so the others keep their speed.
fn build_programs(
    file: &Path,
    cases: &[AttributeTestCase],
    settings: &RunSettings,
) -> Vec<Result<CaseProgram, CaseResult>> {
    let mut programs: BTreeMap<usize, _> = BTreeMap::new();
    for count_memory in [false, true] {
        let settings = RunSettings {
            count_memory,
            ..settings.clone()
        };
        let group = cases.iter().enumerate();
        let group = group.filter(|(_, case)| case.limit.is_some() == count_memory);
        let (numbers, group): (Vec<_>, Vec<_>) = group.unzip();
        if !group.is_empty() {
            programs.extend(
                numbers
                    .into_iter()
                    .zip(build_program(file, &group, &settings)),
            );
        }
    }
    programs.into_values().collect()
}

fn build_program(
    file: &Path,
    cases: &[&AttributeTestCase],
    settings: &RunSettings,
) -> Vec<Result<CaseProgram, CaseResult>> {
    let calls = cases.iter().map(|case| Case {
        function: case.function,
        call: case.call.clone(),
    });
    let imports: &[_] = match cases.iter().any(|case| case.returns_result) {
        true => &["std.io", "std.testing"],
        false => &["std.io"],
    };
    let options = SuiteOptions {
        file,
        imports,
        folder: "aicore-attr-test",
        keeps_folder: env_truthy("LIYANA_TEST_KEEP_HARNESS", false),
        settings,
    };
    let programs = test_suite::build(&calls.collect::<Vec<_>>(), &options);
    let programs = programs.into_iter().map(|program| {
        program.map_err(|error| {
            let details = match error {
                BuildError::Diagnostics(errors) => {
                    let errors = diagnostics_pretty(&errors);
                    format!("attribute test typecheck failed: {}", errors.trim_end())
                }
                BuildError::Other(error) => error,
            };
            (Err((details, CaseEnd::NotBuilt)), None)
        })
    });
    programs.collect()
}

/// The result of a test whose program counted. When the test failed already, that reason
/// comes first.
fn with_limit(
    result: Result<String, Failure>,
    limit: AllocationLimit,
    file: &Path,
    program: &CaseProgram,
) -> CaseResult {
    let file = file.to_string_lossy();
    let counted = Allocations::read(&program.memory_counts(), limit);
    let result = match (result, &counted) {
        (Ok(_), Err(reason)) => Err((not_counted(limit, &file, reason), CaseEnd::Failed)),
        (Ok(details), Ok(counted)) => match counted.problem(limit, &file) {
            Some(problem) => Err((problem, CaseEnd::Failed)),
            None => Ok(format!(
                "{details}, with {} of {} bytes",
                counted.requested_bytes, counted.limit_bytes
            )),
        },
        (Err((details, end)), Ok(counted)) if counted.is_exceeded() => {
            let details = format!("{}\n{}", details.trim_end(), counted.exceeded(limit, &file));
            Err((details, end))
        }
        (failed, _) => failed,
    };
    (result, counted.ok())
}

fn run_attribute_case(
    case: &AttributeTestCase,
    program: &CaseProgram,
    seed: u64,
) -> anyhow::Result<String> {
    let mut command = program.command();
    settings::give(&mut command, "LIYANA_TEST_MODE", "1");
    settings::give(&mut command, "LIYANA_TEST_SEED", seed.to_string());
    if settings::var_os("LIYANA_TEST_TIME_MS").is_none() {
        settings::give(&mut command, "LIYANA_TEST_TIME_MS", "1767225600000");
    }
    let no_real_io_enabled = env_truthy("LIYANA_TEST_NO_REAL_IO", true);
    if settings::var_os("LIYANA_TEST_NO_REAL_IO").is_none() {
        settings::give(&mut command, "LIYANA_TEST_NO_REAL_IO", "1");
    }
    if settings::var_os("LIYANA_TEST_IO_CAPTURE").is_none() {
        settings::give(&mut command, "LIYANA_TEST_IO_CAPTURE", "1");
    }
    if no_real_io_enabled {
        if settings::var_os("LIYANA_SANDBOX_DIAGNOSTIC_JSON").is_none() {
            settings::give(&mut command, "LIYANA_SANDBOX_DIAGNOSTIC_JSON", "1");
        }
        if settings::var_os("LIYANA_SANDBOX_PROFILE").is_none() {
            settings::give(&mut command, "LIYANA_SANDBOX_PROFILE", "mock-isolation");
        }
    }

    let output = program.output(&mut command)?;

    if case.should_panic {
        if output.status.success() {
            anyhow::bail!(
                "expected panic but test exited successfully (status={:?})",
                output.status.code()
            );
        }
        return Ok("panic-observed".to_string());
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        anyhow::bail!(
            "test exited with status {:?}\nstdout:\n{}\nstderr:\n{}",
            output.status.code(),
            stdout,
            stderr
        );
    }

    Ok("passed".to_string())
}

fn is_fixture_harness_path(path: &Path) -> bool {
    path.components().any(|component| {
        let name = component.as_os_str();
        name == OsStr::new("run-pass")
            || name == OsStr::new("compile-fail")
            || name == OsStr::new("golden")
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::{discover_attribute_tests, run_attribute_tests};

    #[test]
    fn discovers_test_and_should_panic_attributes() {
        let source = r#"
#[test]
fn test_addition() -> () { assert_eq(1 + 1, 2); }

#[test]
#[should_panic]
fn test_fails() -> () { assert_eq(1, 2); }
"#;
        let discovered = discover_attribute_tests(source, std::path::Path::new("tests.aic"));
        assert_eq!(discovered.len(), 2);
        assert_eq!(discovered[0].name, "test_addition");
        assert!(!discovered[0].should_panic);
        assert_eq!(discovered[1].name, "test_fails");
        assert!(discovered[1].should_panic);
    }

    #[test]
    fn a_panic_in_a_test_has_the_position_in_its_file() {
        let dir = tempdir().expect("tempdir");
        let source = r#"module panics;
import std.io;

/// The file has an assertion of its own.
fn assert(cond: Bool) -> () effects { panic } {
    if !cond { panic("mine"); };
}

#[test]
fn test_sum() -> () {
    let largest = 9223372036854775807;
    assert_eq(largest + 1, 0);
}

#[test] fn test_own() -> () { assert(false); }
"#;
        fs::write(dir.path().join("panics.aic"), source).expect("write tests");
        let report = run_attribute_tests(dir.path(), None, 7).expect("run tests");
        assert_eq!((report.total, report.failed), (2, 2), "{report:#?}");
        for (name, position) in [
            ("test_sum", "at panics.aic:12:15: "),
            ("test_own", "at panics.aic:6:22: mine"),
        ] {
            let case = report.cases.iter().find(|it| it.file.ends_with(name));
            let details = &case.expect("case").details;
            assert!(details.contains(position), "{details}");
        }
    }

    /// The runner adds imports, effects and `assert`, and gives `main` another name.
    #[test]
    fn a_position_does_not_depend_on_what_the_runner_adds() {
        let dir = tempdir().expect("tempdir");
        let source = r#"module panics; import std.traits; fn zero() -> Int { let z = 0; 1 / z }
struct Pair { a: Int }
impl Eq[Pair] {
    fn eq(self: Pair, other: Pair) -> Bool { let same = self.a == other.a; same || early(self.a) }
}
fn early(n: Int) -> Bool { let z = n - n; n / (z + 1) < 0 }
fn below_5(n: Int) -> Int { let z = 1 / (5 - n); n }
fn call(check: Fn(Bool) -> () effects { panic }) -> () effects { panic } { check(false); }
fn main() -> Int { let z = 0; 2 / z }
#[test] fn first_line() -> () { let _ = zero(); }
#[test] fn of_main() -> () { let x = 1; let y = main(); assert_eq(x, y); }
#[test] fn on_one_line() -> () { let a = 1; assert(a > 1); }
#[test] fn generic() -> () { assert(true); assert_ne("a", "a"); }
#[test] fn with_eq() -> () { assert_eq(Pair { a: below_5(1) }, Pair { a: 2 }); }
#[test] fn argument() -> () { assert_eq(below_5(1), below_5(5)); }
#[test] fn function_value() -> () { assert(true); call(assert); }
"#;
        fs::write(dir.path().join("panics.aic"), source).expect("write tests");
        let report = run_attribute_tests(dir.path(), None, 7).expect("run tests");
        let expected = [
            ("first_line", " at panics.aic:1:65: division_by_zero"),
            ("of_main", " at panics.aic:9:31: division_by_zero"),
            ("on_one_line", " at panics.aic:12:45: assert failed"),
            ("generic", " at panics.aic:13:44: assert_ne failed"),
            ("with_eq", " at panics.aic:14:30: assert_eq failed"),
            ("argument", " at panics.aic:7:37: division_by_zero"),
            // The function value does not know who calls it.
            ("function_value", ": assert failed"),
        ];
        assert_eq!(report.total, expected.len(), "{report:#?}");
        for (name, position) in expected {
            let case = report.cases.iter().find(|it| it.file.ends_with(name));
            let details = &case.expect("case").details;
            let message = format!("AICore panic{position}");
            assert!(details.contains(&message), "{name}: {details}");
        }
    }

    #[test]
    fn runs_attribute_tests_with_filter_and_should_panic() {
        let dir = tempdir().expect("tempdir");
        let test_file = dir.path().join("tests.aic");
        fs::write(
            &test_file,
            r#"
#[test]
fn test_addition() -> () {
    assert_eq(1 + 1, 2);
    assert(true);
    assert_ne(1, 2);
}

#[test]
#[should_panic]
fn test_division_by_zero() -> () {
    assert_eq(1, 2);
}
"#,
        )
        .expect("write tests");

        let all = run_attribute_tests(dir.path(), None, 0).expect("run all");
        assert_eq!(all.total, 2, "report={all:#?}");
        assert_eq!(all.failed, 0, "report={all:#?}");

        let filtered = run_attribute_tests(dir.path(), Some("addition"), 0).expect("run filtered");
        assert_eq!(filtered.total, 1, "report={filtered:#?}");
        assert_eq!(filtered.failed, 0, "report={filtered:#?}");
    }

    #[test]
    fn a_program_with_main_can_have_tests() {
        let dir = tempdir().expect("tempdir");
        let source = r#"import std.io;
struct Shop { main: Int }
impl Shop { fn main(self) -> Int { self.main } }
fn total(shop: Shop) -> Int { shop.main() + shop.main }
fn again(n: Int) -> Int effects { io } capabilities { io } { if n > 0 { main() } else { n } }
#[test]
fn before_main() -> () { assert_eq(total(Shop { main: 2 }), 4); }
fn main() -> Int effects { io } capabilities { io } { print_int(total(Shop { main: 1 })); 7 }
#[test]
fn after_main() -> () { assert_eq(again(1), 7); }
#[property(iterations = 3)]
fn prop_of_total(n: Int32) -> () { assert_eq(total(Shop { main: n as Int }), 2 * (n as Int)); }
"#;
        let file = dir.path().join("main.aic");
        fs::write(&file, source).expect("write source");
        let report = run_attribute_tests(dir.path(), None, 0).expect("run");
        assert_eq!((report.total, report.failed), (2, 0), "{report:#?}");
        let report = crate::property_test_runner::run_property_tests(dir.path(), None, 0);
        let report = report.expect("run");
        assert_eq!((report.total, report.failed), (1, 0), "{report:#?}");

        // A program without `main` gets no other name for a local one.
        let local = "fn f(main: Fn(Int) -> Int) -> Int { main(1) }\n#[test] fn t() -> () { assert_eq(f(|n: Int| -> Int { n }), 1); }\n";
        fs::write(&file, local).expect("write source");
        let report = run_attribute_tests(dir.path(), None, 0).expect("run");
        assert_eq!((report.total, report.failed), (1, 0), "{report:#?}");
    }

    #[test]
    fn a_should_panic_test_can_break_a_contract() {
        // A call that always breaks a contract is an error (`E4006`) elsewhere.
        let dir = tempdir().expect("tempdir");
        let source = |test: &str| {
            format!("fn pos(x: Int) -> Int requires x >= 0 {{ x }}\n{test}\nfn breaks() -> () {{ let _ = pos(-1); }}\n")
        };
        let file = dir.path().join("a.aic");
        fs::write(&file, source("#[test]\n#[should_panic]")).expect("write source");
        let report = run_attribute_tests(dir.path(), None, 0).expect("run");
        assert_eq!((report.total, report.failed), (1, 0), "{report:#?}");

        fs::write(&file, source("#[test]")).expect("write source");
        let report = run_attribute_tests(dir.path(), None, 0).expect("run");
        assert_eq!((report.total, report.failed), (1, 1), "{report:#?}");
        assert!(report.cases[0].details.contains("E4006"), "{report:#?}");
    }

    #[test]
    fn a_test_runs_wherever_its_line_breaks_are() {
        // The runner read the file line by line. It did not run the tests that
        // fail here, without a message, and could not run the others.
        let source = r#"
import std.string;
struct P { x: Int }
#[test] fn one_line() -> () { assert_eq(1, 2); }
#[test]
pub(crate) fn in_the_crate() -> () { assert_eq(1, 2); }
#[test]
#[no_share]
fn other_attribute() -> () { assert_eq(1, 2); }
# [ test ]
fn with_spaces() -> () { assert_eq(1, 2); }
#[test]
/* a note */
fn after_a_comment() -> () { assert_eq(1, 2); }
#[should_panic] #[test] fn panic_first() -> () { assert_eq(1, 2); }
#[test]
fn many_lines(
) -> () {
    assert_eq(1, 1);
}
#[test]
fn blocks() -> () { if true { assert(true); }; let p = P { x: 1 }; assert_eq(p.x, 1); }
#[test]
fn text() -> () { assert_eq("assert(".len(), 7); }
/*
#[test]
fn ghost() -> () { assert(false); }
*/
fn more() -> String { """
    #[test]
    fn ghost() -> () { assert(false); }
    """ }
fn helper() -> () { }
"#;
        let dir = tempdir().expect("tempdir");
        fs::write(dir.path().join("a.aic"), source).expect("write source");
        let report = run_attribute_tests(dir.path(), None, 0).expect("run");
        let name = |file: &str| file.rsplit("::").next().unwrap_or_default().to_string();
        let names = |passed: bool| {
            let cases = report
                .cases
                .iter()
                .filter(move |case| case.passed == passed);
            cases.map(|case| name(&case.file)).collect::<Vec<_>>()
        };
        assert_eq!(
            names(false),
            [
                "after_a_comment",
                "in_the_crate",
                "one_line",
                "other_attribute",
                "with_spaces"
            ],
            "{report:#?}"
        );
        assert_eq!(
            names(true),
            ["blocks", "many_lines", "panic_first", "text"],
            "{report:#?}"
        );
    }

    #[test]
    fn a_file_with_an_unknown_attribute_has_a_failed_case() {
        let dir = tempdir().expect("tempdir");
        let source = "#[tset]\nfn adds() -> () { assert_eq(1, 1); }\n";
        fs::write(dir.path().join("a.aic"), source).expect("write source");
        let source = "#[test]\nfn starts_the_file() { assert_eq(1, 1); }\n";
        fs::write(dir.path().join("b.aic"), source).expect("write source");
        let report = run_attribute_tests(dir.path(), None, 0).expect("run");
        assert_eq!((report.total, report.failed), (2, 1), "{report:#?}");
        assert!(report.cases[0].file.ends_with("a.aic::<attributes>"));
        assert!(
            report.cases[0].details.contains("did you mean `#[test]`?"),
            "{report:#?}"
        );
        // The filter names a test of the file, so it does not hide the reason.
        let filtered = run_attribute_tests(dir.path(), Some("adds"), 0).expect("run");
        assert_eq!(filtered.failed, 1, "{filtered:#?}");
        let other = run_attribute_tests(dir.path(), Some("other"), 0).expect("run");
        assert_eq!(other.total, 0, "{other:#?}");
    }

    #[test]
    fn runs_attribute_tests_with_package_local_imports() {
        let dir = tempdir().expect("tempdir");
        fs::write(
            dir.path().join("aic.toml"),
            "[package]\nname = \"sample\"\nmain = \"src/main.aic\"\n",
        )
        .expect("write manifest");
        fs::create_dir_all(dir.path().join("src/pg")).expect("mkdir src");
        fs::create_dir_all(dir.path().join("tests")).expect("mkdir tests");
        fs::write(
            dir.path().join("src/pg/util.aic"),
            "module pg.util;\npub fn answer() -> Int { 42 }\n",
        )
        .expect("write module");
        fs::write(
            dir.path().join("tests/core_tests.aic"),
            r#"
import pg.util;

#[test]
fn test_imported_package_module() -> () {
    assert_eq(answer(), 42);
}
"#,
        )
        .expect("write tests");

        let report = run_attribute_tests(&dir.path().join("tests"), None, 11).expect("run tests");
        assert_eq!(report.total, 1, "report={report:#?}");
        assert_eq!(report.failed, 0, "report={report:#?}");
    }
}
