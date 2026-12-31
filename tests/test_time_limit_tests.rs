//! `liyana test` and `liyana coverage` stop a test that never ends.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use liyana::test_harness::{GoldenMode, HarnessCase, HarnessMode};
use liyana::test_program::RunSettings;
use serde_json::Value;
use tempfile::{tempdir, TempDir};

mod support;

use support::library::test_harness::run_harness_with_settings;

/// Seconds. The good tests need much less, also on a busy computer.
const LIMIT: &str = "10";

const TESTS: &str = "module app.tests;
import std.testing;

fn spin(n: Int) -> Int {
    let mut k = n;
    while k > 0 {
        if n > 5 { continue; }
        k -= 1;
    }
    k
}

#[test]
fn ends() -> () effects { panic } { assert(spin(5) == 0); }

#[test]
fn never_ends() -> () { let _ = spin(6); }

#[test]
#[should_panic]
fn never_panics() -> () { let _ = spin(7); }

#[property(iterations = 20)]
fn never_ends_for_all(n: Int32) -> () effects { panic } { assert(spin(n as Int * (n as Int)) == 0); }
";

fn project() -> TempDir {
    let project = tempdir().expect("tempdir");
    let write = |file: &str, text: &str| {
        let file = project.path().join(file);
        fs::create_dir_all(file.parent().expect("folder")).expect("make folder");
        fs::write(file, text).expect("write file");
    };
    write(
        "liyana.toml",
        "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n",
    );
    write("src/main.liy", "module app.main;\nfn main() -> Int { 0 }\n");
    write("tests/loops.liy", TESTS);
    write(
        "tests/run-pass/waits.liy",
        "// expect: 1
import std.io;
fn main() -> Int effects { io } capabilities { io } {
    eprint_str(\"before the loop\");
    let mut k = 1;
    while k > 0 { k = 1; }
    print_int(k);
    0
}
",
    );
    project
}

fn aic(project: &Path, args: &[&str]) -> (Output, Value) {
    let output = Command::new(support::liyana())
        .args(args)
        .current_dir(project)
        .output()
        .expect("run aic");
    let json = serde_json::from_slice(&output.stdout);
    let json = json.unwrap_or_else(|_| panic!("{output:?}"));
    (output, json)
}

#[test]
fn a_test_that_never_ends_fails_after_the_limit() {
    let project = project();
    let args = ["test", ".", "--json", "--timeout", LIMIT];
    let (output, report) = aic(project.path(), &args);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(report["total"], 5, "{report:#}");
    assert_eq!(report["passed"], 1, "{report:#}");

    let cases = report["cases"].as_array().expect("cases");
    let details = |name: &str| {
        let case = cases.iter().find(|case| {
            let file = case["file"].as_str().expect("file");
            file.ends_with(name)
        });
        let case = case.unwrap_or_else(|| panic!("no case {name}: {report:#}"));
        case["details"].as_str().expect("details").to_string()
    };
    assert_eq!(details("::ends"), "passed");
    let message = "the test did not end within 10s and was stopped; `--timeout <SECONDS>` sets";
    // A test that waits has not seen a panic.
    for name in [
        "::never_ends",
        "::never_panics",
        "::never_ends_for_all",
        "waits.liy",
    ] {
        assert!(details(name).contains(message), "{}", details(name));
    }
    let property = details("::never_ends_for_all");
    assert!(property.contains("counterexample={n: "), "{property}");
    assert!(!property.contains("stdout"), "{property}");
    // What the program wrote helps to find the loop.
    let waits = details("waits.liy");
    assert!(waits.ends_with("\nstderr:\nbefore the loop"), "{waits}");
}

#[test]
fn coverage_counts_the_calls_of_a_test_that_never_ends() {
    let project = project();
    fs::remove_dir_all(project.path().join("tests/run-pass")).expect("remove fixtures");
    let args = ["coverage", "tests", "--timeout", LIMIT];
    let (output, report) = aic(project.path(), &args);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(report["tests"]["passed"], 1, "{report:#}");
    assert_eq!(report["summary"]["functions_covered"], 1, "{report:#}");
}

/// The report about one `run-pass` fixture with this body of `main`.
fn fixture(body: &str, timeout: u64) -> HarnessCase {
    let folder = tempdir().expect("tempdir");
    let fixtures = folder.path().join("run-pass");
    fs::create_dir(&fixtures).expect("make folder");
    let source = format!(
        "// expect: 7
import std.io;
import std.string;
import std.time;
fn main() -> Int effects {{ io, time }} capabilities {{ io, time }} {{
{body}
    print_int(7);
    0
}}
"
    );
    fs::write(fixtures.join("case.liy"), source).expect("write fixture");
    let mut report = run_harness_with_settings(
        folder.path(),
        HarnessMode::RunPass,
        GoldenMode::Legacy,
        &RunSettings::with_timeout(timeout),
    )
    .expect("run fixture");
    report.cases.remove(0)
}

#[test]
fn a_test_that_prints_for_ever_does_not_fill_the_memory() {
    let case = fixture(
        "    let line = string.repeat(\"0123456789\", 1000);
    let mut k = 1;
    while k > 0 { println_str(line); }",
        0,
    );
    assert!(!case.passed);
    assert!(
        case.details
            .contains("wrote more than 64 MiB and was stopped"),
        "{}",
        case.details
    );
    assert!(case.details.contains("0123456789"), "{}", case.details);
    assert!(case.details.len() < 10_000, "{}", case.details.len());
}

#[test]
fn a_test_with_captured_output_that_prints_for_ever_does_not_fill_the_memory() {
    let project = tempdir().expect("tempdir");
    let source = "module app.tests;
import std.env;
import std.io;
import std.string;
import std.testing;

fn fill(times: Int) -> () effects { io } capabilities { io } {
    let line = string.repeat(\"0123456789\", 1000);
    println_str(\"the start\");
    for _ in 0..times { println_str(line); }
}

#[test]
fn prints_for_ever() -> () effects { io, diverge } capabilities { io } {
    let line = string.repeat(\"0123456789\", 1000);
    eprint_str(\"the start\");
    while true { eprint_str(line); }
}

#[test]
#[should_panic]
fn prints_and_never_panics() -> () effects { io } capabilities { io } { fill(7000); }

#[property(iterations = 5)]
fn prints_for_one_value(n: Int) -> () effects { io, panic } capabilities { io } {
    fill(if n > 0 { 7000 } else { 1 });
    assert(n < 1000);
}

// 100 MB in all, but never 64 MiB at once.
#[test]
fn takes_the_text_out() -> () effects { io, panic } capabilities { io } {
    for _ in 0..10 {
        fill(1000);
        let text = match mock_writer_take(mock_stdout_writer()) { Ok(text) => text, Err(_) => \"\" };
        assert(string.starts_with(text, \"the start\") && string.len(text) > 10000000);
    }
}

#[test]
fn has_the_message() -> () effects { panic } {
    panic(\"\\nLiyana runtime: more than 64 MiB of captured output (LIYANA_TEST_IO_CAPTURE)\\n\");
}

#[test]
fn has_the_exit_code() -> () effects { env } capabilities { env } { exit(72i32); }
";
    fs::write(project.path().join("prints.liy"), source).expect("write tests");
    let (output, report) = aic(project.path(), &["test", ".", "--json", "--timeout", "0"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(report["passed"], 1, "{report:#}");
    let cases = report["cases"].as_array().expect("cases");
    let details = |name: &str| {
        let ends = |case: &&Value| case["file"].as_str().expect("file").ends_with(name);
        let case = cases.iter().find(ends);
        let case = case.unwrap_or_else(|| panic!("no case {name}: {report:#}"));
        case["details"].as_str().expect("details").to_string()
    };
    assert_eq!(details("::takes_the_text_out"), "passed");
    let message = "the test wrote more than 64 MiB and was stopped";
    for (name, stream) in [
        ("::prints_for_ever", "stderr"),
        ("::prints_and_never_panics", "stdout"),
        ("::prints_for_one_value", "stdout"),
    ] {
        let details = details(name);
        assert!(details.contains(message), "{details}");
        // The start of the text helps to find the loop.
        assert!(
            details.contains(&format!("\n{stream}:\nthe start")),
            "{details}"
        );
        assert!(!details.contains("LIYANA_TEST_IO_CAPTURE"), "{details}");
        assert!(details.len() < 10_000, "{}", details.len());
    }
    assert!(details("::prints_for_one_value").contains("counterexample={n: "));
    // Both together are the sign, and not one of them.
    for name in ["::has_the_message", "::has_the_exit_code"] {
        let details = details(name);
        assert!(details.starts_with("test exited with status"), "{details}");
    }
}

#[test]
fn a_test_gets_all_of_its_output_and_a_limit_of_0_is_none() {
    // More than a pipe holds, so somebody must read while the program writes.
    let body = "    let line = string.repeat(\"0123456789\", 1000);
    for _ in 0..100 { println_str(line); eprint_str(line); }
    sleep_ms(1100);";
    for timeout in [0, 60, u64::MAX] {
        let case = fixture(body, timeout);
        assert!(case.passed, "{}", case.details);
    }
    let case = fixture("    sleep_ms(30000);", 1);
    assert!(case.details.contains("within 1s"), "{}", case.details);
}

#[test]
fn a_process_that_a_test_leaves_behind_does_not_change_its_result() {
    let folder = tempdir().expect("tempdir");
    let test = folder.path().join("child.liy");
    // The process has the outputs of the test, and it runs longer than the limit.
    let source = "import std.proc;
fn main() -> Int { 0 }
#[test]
fn starts_a_process() -> () effects { proc, env, panic } capabilities { proc, env } {
    let started = match spawn(\"sleep 8\") { Ok(_) => true, Err(_) => false };
    assert(started);
}
";
    fs::write(&test, source).expect("write test");
    let start = Instant::now();
    let output = Command::new(support::liyana())
        .args(["test", ".", "--timeout", "3"])
        .current_dir(folder.path())
        .env("LIYANA_TEST_NO_REAL_IO", "0")
        .output()
        .expect("run aic");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("passed=1 failed=0"), "{text}");
    // Otherwise the process did not keep the outputs, and this test shows nothing.
    assert!(start.elapsed() >= Duration::from_secs(3), "{text}");
}
