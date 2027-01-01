//! A program can have its tests in the file with `main` (defect 99). `liyana check` checks
//! them with what `liyana test` gives them, and `liyana build` and `liyana run` leave them out.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

const MANIFEST: &str = "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n";

fn project(files: &[(&str, &str)]) -> TempDir {
    let project = tempdir().expect("tempdir");
    fs::write(project.path().join("liyana.toml"), MANIFEST).expect("write the manifest");
    fs::create_dir(project.path().join("src")).expect("make src");
    for (file, text) in files {
        fs::write(project.path().join("src").join(file), text).expect("write a file");
    }
    project
}

fn aic(project: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(support::liyana());
    command.args(args).current_dir(project);
    command.output().expect("run aic")
}

fn json_of(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"))
}

/// The code, the line and the message of each error of `liyana check`.
fn check(project: &Path) -> Vec<(String, u64, String)> {
    let found = json_of(&aic(project, &["check", ".", "--json"]));
    let found = found.as_array().or_else(|| found["diagnostics"].as_array());
    let errors = found.expect("diagnostics").iter();
    let errors = errors.filter(|it| it["severity"] == "error").map(|error| {
        let text = |field: &str| error[field].as_str().expect("a text").to_string();
        let line = error["spans"][0]["start_line"].as_u64().expect("a line");
        (text("code"), line, text("message"))
    });
    errors.collect()
}

fn codes(errors: &[(String, u64, String)]) -> Vec<(&str, u64)> {
    let codes = errors.iter().map(|(code, line, _)| (code.as_str(), *line));
    codes.collect()
}

/// Builds and runs the program, whose output is the result.
fn build_and_run(project: &Path) -> Result<String, String> {
    let built = aic(project, &["build", ".", "-o", "program"]);
    let ran = aic(project, &["run", "."]);
    assert_eq!(
        built.status.success(),
        ran.status.success(),
        "{built:?} {ran:?}"
    );
    if !built.status.success() {
        return Err(String::from_utf8_lossy(&built.stdout).into_owned());
    }
    let output = Command::new(project.join("program")).output().expect("run");
    assert_eq!(output.stdout, ran.stdout);
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The name of each test and whether it passed.
fn run_tests(project: &Path) -> Vec<(String, bool)> {
    let report = json_of(&aic(project, &["test", ".", "--json"]));
    let cases = report["cases"].as_array().expect("cases").iter();
    let cases = cases.map(|case| {
        let file = case["file"].as_str().expect("a file");
        let name = file.rsplit("::").next().expect("a name");
        (name.to_string(), case["passed"] == true)
    });
    cases.collect()
}

fn passed(names: &[&str]) -> Vec<(String, bool)> {
    names.iter().map(|name| (name.to_string(), true)).collect()
}

const MAIN: &str = "
fn main() -> Int effects { io } capabilities { io } { print_int(add(2, 3)); 0 }
";

#[test]
fn a_file_with_main_can_have_every_form_of_a_test() {
    let source = r#"module app.main;
import std.io;
struct Point { x: Int, y: Int }
fn add(a: Int, b: Int) -> Int { a + b }
#[test] fn a_no_result() { assert_eq(add(1, 2), 3); }
#[test] fn b_no_effects() -> () { assert_eq(Point { x: 1, y: 2 }, Point { x: 1, y: 2 }); }
#[test] fn c_effects() effects { io } capabilities { io } { print_int(1); assert_ne(1, 2); }
#[test] fn d_empty_clauses() effects { } capabilities { } { print_int(1); assert(true); }
#[test] fn e_contract() requires 1 < 2 ensures 2 < 3 { assert(add(1, 1) == 2); }
#[test] #[should_panic] fn f_panics() { assert(add(1, 2) == 4); }
#[property(iterations = 3)] fn g_property(a: Int8) { assert_eq(add(a as Int, 0), a as Int); }
#[test] fn h_own_name() { let assert = |n: Int| -> Int { n + 1 }; assert_eq(assert(1), 2); }
"#;
    let project = project(&[("main.liy", &format!("{source}{MAIN}"))]);
    assert_eq!(check(project.path()), []);
    assert_eq!(build_and_run(project.path()), Ok("5\n".to_string()));
    let names = [
        "a_no_result",
        "b_no_effects",
        "c_effects",
        "d_empty_clauses",
        "e_contract",
        "f_panics",
        "h_own_name",
        "g_property",
    ];
    assert_eq!(run_tests(project.path()), passed(&names));
}

#[test]
fn an_error_in_a_test_is_for_check_and_not_for_build() {
    let source = r#"module app.main;
import std.io;
fn add(a: Int, b: Int) -> Int { a + b }
#[test] fn wrong_type() { assert_eq(add(1, 2), "3"); }
#[test]
fn wrong_calls() {
    asert(true);
    assert(1);
    assert_eq(1);
    missing("only a test has this text");
}
"#;
    let project = project(&[("main.liy", &format!("{source}{MAIN}"))]);
    let errors = check(project.path());
    let expected = [
        ("E1214", 4),
        ("E1218", 7),
        ("E1214", 8),
        ("E1213", 9),
        ("E1218", 10),
    ];
    assert_eq!(codes(&errors), expected, "{errors:?}");
    assert_eq!(
        errors[0].2,
        "argument 2 to 'assert_eq' expected 'Int', found 'String'"
    );
    assert_eq!(build_and_run(project.path()), Ok("5\n".to_string()));
}

#[test]
fn the_built_program_has_nothing_of_the_tests() {
    let source = r#"module app.main;
import std.io;
fn add(a: Int, b: Int) -> Int { a + b }
#[test] fn has_a_text() { print_str("only a test has this text"); }
"#;
    let project = project(&[("main.liy", &format!("{source}{MAIN}"))]);
    for artifact in ["exe", "obj", "lib"] {
        let args = ["build", ".", "--artifact", artifact, "-o", artifact];
        let output = aic(project.path(), &args);
        assert!(output.status.success(), "{output:?}");
        let built = fs::read(project.path().join(artifact)).expect("read the program");
        for text in ["only a test has this text", "has_a_text"] {
            let mut parts = built.windows(text.len());
            assert!(
                !parts.any(|part| part == text.as_bytes()),
                "{artifact}: {text}"
            );
        }
    }
}

/// `liyana build` keeps such a function, so `liyana check` must not accept its call.
#[test]
fn only_tests_have_the_assertions() {
    let source = "module app.main;
import std.io;
fn add(a: Int, b: Int) -> Int { a + b }
fn is_small(n: Int) -> () effects { panic } { assert(n < 10); }
#[test] fn small() { is_small(3); assert(true); }
";
    let project = project(&[("main.liy", &format!("{source}{MAIN}"))]);
    let errors = check(project.path());
    assert_eq!(codes(&errors), [("E1218", 4)], "{errors:?}");
    let error = build_and_run(project.path()).expect_err("no such function");
    assert!(error.contains("unknown callable 'assert'"), "{error}");
    assert!(!error.contains("did you mean"), "{error}");
}

#[test]
fn a_test_that_the_program_calls_is_a_function_like_the_others() {
    let called = |body: &str| {
        project(&[(
            "main.liy",
            &format!(
                "module app.main;
import std.io;
#[test] fn shows() -> () effects {{ io, panic }} capabilities {{ io }} {{ {body} }}
#[test] fn calls_it() {{ shows(); }}
fn main() -> Int effects {{ io, panic }} capabilities {{ io }} {{ let show = shows; show(); 0 }}
"
            ),
        )])
    };
    let project = called("print_int(4);");
    assert_eq!(check(project.path()), []);
    assert_eq!(build_and_run(project.path()), Ok("4\n".to_string()));
    assert_eq!(run_tests(project.path()), passed(&["calls_it", "shows"]));

    let project = called("assert(true);");
    let errors = check(project.path());
    assert_eq!(codes(&errors), [("E1218", 3)], "{errors:?}");
    assert!(build_and_run(project.path()).is_err());
}

#[test]
fn a_value_with_the_name_of_a_test_is_no_call_of_it() {
    let source = "module app.main;
import std.io;
struct Sum { total: Int }
fn add(a: Int, b: Int) -> Int { let total = a + b; Sum { total: total }.total }
fn twice(half: Int) -> Int { match Some(half) { Some(other) => other * 2, None => 0 } }
#[test] fn total() { assert_eq(add(1, 2), 3); }
#[test] fn half() { assert_eq(twice(2), 4); }
#[test] fn other() { assert(true); }
";
    let project = project(&[("main.liy", &format!("{source}{MAIN}"))]);
    assert_eq!(check(project.path()), []);
    assert_eq!(build_and_run(project.path()), Ok("5\n".to_string()));
}

#[test]
fn the_modules_of_a_project_can_have_tests_too() {
    let main = "module app.main;
import app.calc;
import std.io;
fn add(a: Int, b: Int) -> Int { calc.sum(a, b) }
#[test] fn adds() { assert_eq(add(1, 2), 3); }
";
    let calc = "module app.calc;
pub fn sum(a: Int, b: Int) -> Int { a + b }
#[test] fn sums() { assert_eq(sum(1, 2), 3); assert(sum(1, 1) == 2); }
";
    let main = format!("{main}{MAIN}");
    let first = project(&[("main.liy", &main), ("calc.liy", calc)]);
    assert_eq!(check(first.path()), []);
    assert_eq!(build_and_run(first.path()), Ok("5\n".to_string()));
    assert_eq!(run_tests(first.path()), passed(&["sums", "adds"]));

    // The error in one module does not stop the tests of the others.
    let calc = format!("{calc}#[test] fn wrong() {{ assert(1); }}\n");
    let second = project(&[("main.liy", &main), ("calc.liy", &calc)]);
    let errors = check(second.path());
    assert_eq!(codes(&errors), [("E1214", 4)], "{errors:?}");
    assert_eq!(build_and_run(second.path()), Ok("5\n".to_string()));
    let mut expected = passed(&["sums", "wrong", "adds"]);
    expected[1].1 = false;
    assert_eq!(run_tests(second.path()), expected);
}

#[test]
fn an_assertion_of_the_project_goes_before_the_one_of_the_runner() {
    let main = "module app.main;
import app.expect;
import std.io;
fn add(a: Int, b: Int) -> Int { a + b }
#[test] fn adds() { assert(add(1, 2), \"three\"); }
";
    let main = format!("{main}{MAIN}");
    let expect = |visibility: &str| {
        format!(
            "module app.expect;
import std.io;
{visibility}fn assert(n: Int, text: String) -> () effects {{ panic }} {{ if n != 3 {{ panic(text); }} }}
#[test] fn own() {{ assert(3, \"three\"); }}
"
        )
    };
    let public = project(&[("main.liy", &main), ("expect.liy", &expect("pub "))]);
    assert_eq!(check(public.path()), []);
    assert_eq!(build_and_run(public.path()), Ok("5\n".to_string()));
    assert_eq!(run_tests(public.path()), passed(&["own", "adds"]));

    // Another module cannot call this one.
    let main = main.replace("assert(add(1, 2), \"three\")", "assert(add(1, 2) == 3)");
    let private = project(&[("main.liy", &main), ("expect.liy", &expect(""))]);
    assert_eq!(check(private.path()), []);
    assert_eq!(run_tests(private.path()), passed(&["own", "adds"]));
}

#[test]
fn only_a_test_needs_no_result_type() {
    let source = "module app.main;
import std.io;
fn add(a: Int, b: Int) -> Int { a + b }
fn nothing() { }
#[test] fn wrong_arrow() Int { 3 }
";
    let project = project(&[("main.liy", &format!("{source}{MAIN}"))]);
    let errors = check(project.path());
    assert_eq!(codes(&errors), [("E1006", 4), ("E1006", 5)], "{errors:?}");

    let file = project.path().join("src/main.liy");
    fs::write(&file, "#[test] fn a() { assert(true); }\n").expect("write main");
    let output = aic(project.path(), &["fmt", "src/main.liy"]);
    assert!(output.status.success(), "{output:?}");
    let formatted = fs::read_to_string(&file).expect("read main");
    assert_eq!(formatted, "#[test]\nfn a() -> () {\n    assert(true);\n}\n");
}

/// A warning is only about what the file says.
#[test]
fn unused_warnings_do_not_name_what_a_test_gets() {
    let source = "module app.main;
import std.io;
fn add(a: Int, b: Int) -> Int { a + b }
#[test] fn adds() { assert_eq(add(1, 2), 3); }
#[test] fn has_a_clause() effects { io } capabilities { io } { assert(add(1, 1) == 2); }
";
    let project = project(&[("main.liy", &format!("{source}{MAIN}"))]);
    let output = aic(project.path(), &["check", ".", "--warn-unused"]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(text.matches("warning[").count(), 1, "{text}");
    assert!(
        text.contains("function 'has_a_clause' does not need the capability 'io'"),
        "{text}"
    );
}

#[test]
fn documents_have_no_assertion_of_a_test() {
    let source = "module app.main;
import std.io;
fn add(a: Int, b: Int) -> Int { a + b }
#[test] fn adds() { assert_eq(add(1, 2), 3); }
";
    let project = project(&[("main.liy", &format!("{source}{MAIN}"))]);
    let args = ["doc", "src/main.liy", "--format", "json", "-o", "docs"];
    let output = aic(project.path(), &args);
    assert!(output.status.success(), "{output:?}");
    let files = fs::read_dir(project.path().join("docs")).expect("read docs");
    let files = files.map(|file| file.expect("a file").path());
    let texts: Vec<_> = files
        .filter(|file| file.extension().is_some_and(|it| it == "json"))
        .map(|file| fs::read_to_string(file).expect("read a document"))
        .collect();
    assert!(
        texts.iter().any(|text| text.contains("\"adds\"")),
        "{texts:?}"
    );
    assert!(
        !texts.iter().any(|text| text.contains("assert_eq")),
        "{texts:?}"
    );
}

/// The daemon keeps the result of the front end, which is another one for a build.
#[test]
fn the_daemon_builds_a_program_that_it_checked() {
    let source = "module app.main;
import std.io;
fn add(a: Int, b: Int) -> Int { a + b }
#[test] fn wrong() { assert(1); }
";
    let project = project(&[("main.liy", &format!("{source}{MAIN}"))]);
    let mut daemon = Command::new(support::liyana())
        .arg("daemon")
        .current_dir(project.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the daemon");
    let request = |id: u64, method: &str, params: Value| json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
    let input = "src/main.liy";
    let requests = [
        request(1, "check", json!({ "input": input })),
        request(2, "build", json!({ "input": input, "output": "program" })),
        request(3, "check", json!({ "input": input })),
        request(4, "shutdown", json!({})),
    ];
    let mut stdin = daemon.stdin.take().expect("stdin");
    for request in requests {
        writeln!(stdin, "{request}").expect("write a request");
    }
    drop(stdin);
    let output = daemon.wait_with_output().expect("wait for the daemon");
    let text = String::from_utf8_lossy(&output.stdout);
    let results: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("a response"))
        .collect();
    let has_errors = |index: usize| results[index]["result"]["has_errors"].as_bool();
    assert_eq!(has_errors(0), Some(true), "{text}");
    assert_eq!(has_errors(1), Some(false), "{text}");
    assert_eq!(has_errors(2), Some(true), "{text}");
}
