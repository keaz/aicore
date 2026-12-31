//! `liyana test` compiles one program for the tests of a file, and each test has a process
//! of its own (#541).

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::{tempdir, TempDir};

mod support;

fn project(files: &[(&str, &str)]) -> TempDir {
    let project = tempdir().expect("tempdir");
    for (file, text) in files {
        fs::write(project.path().join(file), text).expect("write file");
    }
    project
}

fn aic_test(project: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(support::liyana());
    command.args(["test", "."]).args(args).current_dir(project);
    // A stack trace has addresses, which differ in each process.
    command.env("LIYANA_BACKTRACE", "0");
    command
}

fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"))
}

/// The name, the result and the details of each test.
fn cases(report: &Value) -> Vec<(String, bool, String)> {
    let cases = report["cases"].as_array().expect("cases").iter();
    let cases = cases.map(|case| {
        let text = |field: &str| case[field].as_str().expect("a text").to_string();
        let file = text("file");
        let name = file.rsplit("::").next().expect("a name").to_string();
        (name, case["passed"] == true, text("details"))
    });
    cases.collect()
}

fn assert_cases(report: &Value, expected: &[(&str, bool, &str)]) {
    let cases = cases(report);
    assert_eq!(cases.len(), expected.len(), "{report:#}");
    for ((name, passed, details), expected) in cases.iter().zip(expected) {
        let is_same = name == expected.0 && *passed == expected.1;
        assert!(
            is_same && details.contains(expected.2),
            "{expected:?}: {name} {details}"
        );
    }
}

const PROCESSES: &str = "import std.env;
fn mark() -> Bool effects { env } capabilities { env } {
    let had_mark = match env.get(\"MARK\") { Ok(_) => true, Err(_) => false };
    let _ = env.set(\"MARK\", \"1\");
    had_mark
}
#[test] fn a_marks() -> () effects { env } capabilities { env } { assert(!mark()); }
#[test] fn b_panics() { assert_eq(1, 2); }
#[test] fn c_exits() -> () effects { env } capabilities { env } { env.exit(3i32); }
#[test] fn d_never_ends() { let mut n = 1; while n > 0 { n = 1; } }
#[test] #[should_panic] fn e_panics_as_it_should() { assert(false); }
#[test] #[should_panic] fn f_does_not_panic() { assert(true); }
#[test] fn g_has_no_mark() -> () effects { env } capabilities { env } { assert(!mark()); }
#[test] fn h_does_not_see_the_runner() -> () effects { env } capabilities { env } {
    assert(match env.get(\"LIYANA_TEST_CASE\") { Ok(_) => false, Err(_) => true });
}
#[property(iterations = 3)]
fn i_fails(n: Int) -> () effects { env } capabilities { env } { assert(mark() || n == n + 1); }
#[property(iterations = 3)]
fn j_has_no_mark(n: Int) -> () effects { env } capabilities { env } { assert(!mark()); }
";

#[test]
fn a_test_that_ends_its_process_does_not_stop_the_others() {
    let project = project(&[("tests.liy", PROCESSES)]);
    let run = |args: &[&str]| {
        let output = aic_test(project.path(), args).output().expect("run aic");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        report(&output)
    };
    // The number of jobs changes nothing in the report.
    let args = ["--json", "--seed", "5", "--timeout", "4", "--jobs"];
    let one = run(&[&args[..], &["1"]].concat());
    let many = run(&[&args[..], &["6"]].concat());
    assert_eq!(cases(&one), cases(&many));
    assert_cases(
        &many,
        &[
            ("a_marks", true, "passed"),
            ("b_panics", false, "at tests.liy:8:25: assert_eq failed"),
            ("c_exits", false, "test exited with status Some(3)"),
            ("d_never_ends", false, "the test did not end within 4s"),
            ("e_panics_as_it_should", true, "panic-observed"),
            ("f_does_not_panic", false, "expected panic"),
            ("g_has_no_mark", true, "passed"),
            ("h_does_not_see_the_runner", true, "passed"),
            ("i_fails", false, "counterexample={n: "),
            ("j_has_no_mark", true, "passed iterations=3"),
        ],
    );
}

#[test]
fn a_test_with_an_error_does_not_stop_the_others() {
    let tests = "struct Secret { n: Int }
fn hide(n: Int) -> Secret { Secret { n: n } }
#[test] fn a_passes() { assert_eq(hide(1).n, 1); }
#[test] fn b_wrong_type() { let n: Int = \"b\"; }
#[test] fn c_calls_b() { b_wrong_type(); }
#[test] fn d_unknown_name() { assert_eq(nobody(), 1); }
#[property] fn e_no_values(it: Secret) { assert_eq(it.n, it.n); }
#[property(iterations = 2)] fn f_passes(n: Int) { assert_eq(hide(n).n, n); }
";
    let waits = "#[test] async fn waits() -> () { () }
#[tset] fn typing_error() -> () { () }
#[test] fn passes() { assert(true); }
";
    // The error is not in a test, so no test of this file can run.
    let broken = "fn helper() -> Int { \"text\" }
#[test] fn first() { assert(true); }
#[test] fn second() { assert(true); }
";
    let project = project(&[("a.liy", tests), ("b.liy", waits), ("c.liy", broken)]);
    let output = aic_test(project.path(), &["--json"]).output();
    let output = output.expect("run aic");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = report(&output);
    let helper = "attribute test typecheck failed: ";
    assert_cases(
        &report,
        &[
            ("a_passes", true, "passed"),
            ("b_wrong_type", false, "expected type 'Int', found 'String'"),
            ("c_calls_b", false, "expected type 'Int', found 'String'"),
            ("d_unknown_name", false, "nobody"),
            ("<attributes>", false, "E1376"),
            ("passes", true, "passed"),
            ("first", false, helper),
            ("second", false, helper),
            (
                "e_no_values",
                false,
                "property test typecheck failed: error[E1258]",
            ),
            ("f_passes", true, "passed iterations=2"),
        ],
    );
    let details = |name: &str| {
        let case = cases(&report).into_iter().find(|it| it.0 == name);
        case.expect("a case").2
    };
    assert!(!details("d_unknown_name").contains("found 'String'"));

    // The filter chooses the tests that run, and the others do not matter.
    let output = aic_test(project.path(), &["--filter", "a_passes"]).output();
    let output = output.expect("run aic");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}

#[test]
fn a_test_with_an_error_in_a_project_does_not_stop_the_others() {
    let project = project(&[("liyana.toml", MANIFEST)]);
    fs::create_dir(project.path().join("src")).expect("make src");
    let source = "module app.main;
#[test] fn a_wrong_type() { let n: Int = \"a\"; }
#[test] fn b_passes() { assert(true); }
#[property] fn c_wrong_type(n: Int) { let m: String = n; }
#[property(iterations = 2)] fn d_passes(n: Int) { assert_eq(n, n); }
fn main() -> Int { 0 }
";
    fs::write(project.path().join("src/main.liy"), source).expect("write main");
    let whole = project.path().to_string_lossy().into_owned();
    for path in [".", "src", "src/main.liy", &whole] {
        let mut command = Command::new(support::liyana());
        command
            .args(["test", path, "--json"])
            .env("LIYANA_BACKTRACE", "0");
        let output = command.current_dir(project.path()).output();
        let output = output.expect("run aic");
        assert_eq!(output.status.code(), Some(1), "{path}: {output:?}");
        assert_cases(
            &report(&output),
            &[
                ("a_wrong_type", false, "expected type 'Int', found 'String'"),
                ("b_passes", true, "passed"),
                ("c_wrong_type", false, "expected type 'String', found 'Int'"),
                ("d_passes", true, "passed iterations=2"),
            ],
        );
    }
}

const MANIFEST: &str = "[package]
name = \"app\"
version = \"0.1.0\"
main = \"src/main.liy\"
";

/// How often `liyana test` starts clang for a file.
#[cfg(unix)]
fn compiler_runs(tests: &str) -> usize {
    use std::os::unix::fs::PermissionsExt;

    let wrapper = "#!/bin/sh\necho run >> \"$(dirname \"$0\")/runs\"\nexec clang \"$@\"\n";
    let project = project(&[("tests.liy", tests), ("clang.sh", wrapper)]);
    let clang = project.path().join("clang.sh");
    fs::set_permissions(&clang, fs::Permissions::from_mode(0o755)).expect("permissions");
    let output = aic_test(project.path(), &[])
        .env("LIYANA_CLANG", clang)
        .output();
    let output = output.expect("run aic");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let runs = fs::read_to_string(project.path().join("runs")).expect("runs of clang");
    runs.lines().count()
}

#[cfg(unix)]
#[test]
fn more_tests_need_no_more_compiler_runs() {
    let tests = |count: usize| {
        let tests = (0..count).map(|it| {
            format!(
                "#[test] fn t{it}() {{ assert_eq({it}, {it}); }}
#[property(iterations = 2)] fn p{it}(n: Int) {{ assert_eq(n, n); }}\n"
            )
        });
        tests.collect::<String>()
    };
    let one = compiler_runs(&tests(1));
    assert!(one > 0);
    assert_eq!(compiler_runs(&tests(8)), one);
}

#[test]
fn the_number_of_jobs_is_at_least_one() {
    let project = project(&[("tests.liy", "#[test] fn t() { assert(true); }\n")]);
    for jobs in ["0", "-1", "many"] {
        let args = format!("--jobs={jobs}");
        let output = aic_test(project.path(), &[&args]).output().expect("run");
        assert_eq!(output.status.code(), Some(2), "{jobs}: {output:?}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("--jobs <N>"), "{error}");
    }
}
