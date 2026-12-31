//! `#[allocation_limit(N)]`: a test that fails when it requests more memory (#583).

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

/// The file `limits.liy` with `text`, in a folder of its own.
fn project(text: &str) -> TempDir {
    let project = tempdir().expect("tempdir");
    fs::write(project.path().join("limits.liy"), text).expect("write file");
    project
}

fn aic(project: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(support::liyana());
    command.args(args).current_dir(project);
    command.env("LIYANA_BACKTRACE", "0");
    command.output().expect("run aic")
}

/// The report of `liyana test --json`.
fn report(project: &Path, args: &[&str]) -> Value {
    let output = aic(project, &[&["test", ".", "--json"], args].concat());
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"))
}

struct Case {
    name: String,
    passed: bool,
    details: String,
    allocations: Value,
}

fn cases(report: &Value) -> Vec<Case> {
    let cases = report["cases"].as_array().expect("cases").iter();
    let cases = cases.map(|case| {
        let text = |field: &str| case[field].as_str().expect("a text").to_string();
        Case {
            name: text("file").rsplit("::").next().expect("a name").into(),
            passed: case["passed"] == true,
            details: text("details"),
            allocations: case["allocations"].clone(),
        }
    });
    cases.collect()
}

/// The name of each test, whether it passed, a part of its details, and the bytes.
type Expected = (&'static str, bool, &'static str, Option<u64>);

fn assert_cases(report: &Value, expected: &[Expected]) {
    let cases = cases(report);
    assert_eq!(cases.len(), expected.len(), "{report:#}");
    for (case, (name, passed, details, bytes)) in cases.iter().zip(expected) {
        assert_eq!(case.name, *name);
        assert_eq!(case.passed, *passed, "{name}: {}", case.details);
        assert!(case.details.contains(details), "{name}: {}", case.details);
        let requested = case.allocations["requested_bytes"].as_u64();
        assert_eq!(requested, *bytes, "{name}: {}", case.details);
    }
}

/// `numbers(count)` requests `8 * count` bytes.
const NUMBERS: &str = "import std.io;
import std.vec;
import std.string;
import std.concurrent;
import std.time;
import std.env;
import std.panic;
fn numbers(count: Int) -> Vec[Int] {
    let mut values = vec.new_vec_with_capacity(count);
    for number in 0..count { values = values.push(number); };
    values
}
";

#[test]
fn a_test_passes_up_to_its_limit() {
    let project = project(&format!(
        "{NUMBERS}
#[test] #[allocation_limit(80)] fn a_exact() {{ assert_eq(numbers(10).len(), 10); }}
#[allocation_limit(79)] #[test] fn b_one_more() {{ assert_eq(numbers(10).len(), 10); }}
#[test] #[allocation_limit(0)] fn c_nothing() {{ println_str(\"hello\"); assert_eq(\"hello\".len(), 5); }}
#[test] #[allocation_limit(0)] fn d_no_assertion() {{ let _n = 1; }}
#[test] fn e_no_limit() {{ assert_eq(numbers(10).len(), 10); }}
#[test] #[allocation_limit(80)]
fn f_freed_memory_counts() {{ assert_eq(numbers(10).len() + numbers(10).len(), 20); }}
#[test] #[allocation_limit(80)]
fn g_result() -> Result[Int, String] {{ Ok(numbers(10).len()) }}
"
    ));
    let report = report(project.path(), &[]);
    assert_cases(
        &report,
        &[
            ("a_exact", true, "passed, with 80 of 80 bytes", Some(80)),
            ("b_one_more", false, "error[E1388]", Some(80)),
            ("c_nothing", true, "passed, with 0 of 0 bytes", Some(0)),
            ("d_no_assertion", true, "passed", Some(0)),
            ("e_no_limit", true, "passed", None),
            ("f_freed_memory_counts", false, "160 bytes", Some(160)),
            ("g_result", true, "passed", Some(80)),
        ],
    );
    // A test with a limit can fail, so it checks something.
    assert_eq!(report["warnings"], json!([]), "{report:#}");
}

#[test]
fn the_message_names_the_places_with_the_most_bytes() {
    let project = project(&format!(
        "{NUMBERS}
fn text() -> String {{ \"ab\".repeat(20) }}
#[test]
#[allocation_limit(100)]
fn four_places() {{
    let twice = [numbers(20).len(), numbers(10).len()];
    let name = f\"{{twice[0]}}\";
    assert_eq(text().len() + name.len(), 42);
}}
"
    ));
    let output = aic(project.path(), &["test", "."]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (_, message) = stdout.split_once("-> ").expect("a message");
    let (message, _) = message.split_once("\nreplay").expect("a replay");
    // The line in `std` moves with each change of the file, so look it up.
    let line = include_str!("../std/string.liy")
        .lines()
        .position(|line| line.contains("aic_string_repeat_intrinsic(s, count)"))
        .expect("the body of `repeat`")
        + 1;
    assert_eq!(
        message,
        format!(
            "error[E1388]: the test requested 300 bytes of memory, and its limit is 100
  --> ./limits.liy:16:1
      = most of them come from:
        240 bytes: limits.liy:9:22 in `numbers`
        41 bytes: std/string.liy:{line}:5 in `repeat`
        16 bytes: limits.liy:18:17 in `four_places`"
        )
    );

    let report = report(project.path(), &[]);
    let allocations = &cases(&report)[0].allocations;
    assert_eq!(allocations["limit_bytes"], 100);
    assert_eq!(allocations["complete"], true);
    let first = json!({
        "file": "limits.liy", "line": 9, "column": 22, "function": "numbers", "bytes": 240
    });
    assert_eq!(allocations["places"][0], first);
    assert_eq!(allocations["places"].as_array().map(Vec::len), Some(3));
}

#[test]
fn another_reason_to_fail_comes_first() {
    let project = project(&format!(
        "{NUMBERS}
fn deep(n: Int) -> Int {{ 1 + deep(n + 1) }}
#[test] #[allocation_limit(80)] fn a_assertion() {{ assert_eq(numbers(10).len(), 11); }}
#[test] #[allocation_limit(79)] fn b_both() {{ assert_eq(numbers(10).len(), 11); }}
#[test] #[allocation_limit(0)] fn c_stack() {{ assert_eq(deep(numbers(10).len()), 1); }}
#[test] #[allocation_limit(0)]
fn d_time() -> () effects {{ panic, time }} capabilities {{ time }} {{
    assert_eq(numbers(10).len(), 10);
    sleep_ms(100_000);
}}
#[test] #[allocation_limit(80)]
fn e_error() -> Result[Int, String] {{ Err(f\"no {{numbers(10).len()}}\") }}
#[test] #[allocation_limit(0)] fn f_not_built() {{ assert_eq(numbers(true).len(), 1); }}
"
    ));
    let report = report(project.path(), &["--timeout", "3"]);
    assert_cases(
        &report,
        &[
            ("a_assertion", false, "assert_eq failed", Some(80)),
            ("b_both", false, "assert_eq failed", Some(80)),
            ("c_stack", false, "stack overflow", None),
            ("d_time", false, "did not end within 3s", None),
            ("e_error", false, "no 10", Some(86)),
            (
                "f_not_built",
                false,
                "attribute test typecheck failed",
                None,
            ),
        ],
    );
    let cases = cases(&report);
    let positions = |case: &Case| {
        let exceeded = case.details.find("E1388");
        (case.details.find("assert_eq failed"), exceeded)
    };
    assert!(matches!(positions(&cases[0]), (Some(_), None)));
    assert!(matches!(positions(&cases[1]), (Some(first), Some(second)) if first < second));
    for case in &cases[2..4] {
        assert!(!case.details.contains("E138"), "{}", case.details);
    }
}

#[test]
fn a_test_that_has_to_panic_can_have_a_limit() {
    let project = project(&format!(
        "{NUMBERS}
fn deep(n: Int) -> Int {{ 1 + deep(n + 1) }}
trait Drop[T] {{ fn drop(self: T) -> (); }}
struct Loud {{ id: Int }}
impl Drop[Loud] {{ fn drop(self: Loud) -> () {{ let _all = numbers(100); }} }}
fn fails(n: Int) -> Int effects {{ panic }} {{
    let loud = Loud {{ id: n }};
    if n > 1 {{ panic(\"no\") }};
    loud.id
}}
#[test] #[should_panic] #[allocation_limit(80)]
fn a_panics() {{ assert_eq(numbers(10).len(), 11); }}
#[test] #[should_panic] #[allocation_limit(79)]
fn b_requests_too_much() {{ assert_eq(numbers(10).len(), 11); }}
#[test] #[should_panic] #[allocation_limit(80)]
fn c_does_not_panic() {{ assert_eq(numbers(10).len(), 10); }}
#[test] #[should_panic] #[allocation_limit(80)] fn d_crashes() {{ assert_eq(deep(0), 1); }}
#[test] #[allocation_limit(799)]
fn e_drop_methods_of_a_panic() {{
    let failed = match panic.catch(|| -> Int {{ fails(2) }}) {{ Ok(_) => false, Err(_) => true }};
    assert(failed);
}}
"
    ));
    assert_cases(
        &report(project.path(), &[]),
        &[
            ("a_panics", true, "with 80 of 80 bytes", Some(80)),
            ("b_requests_too_much", false, "E1388", Some(80)),
            ("c_does_not_panic", false, "expected panic", Some(80)),
            ("d_crashes", false, "E1389", None),
            // `catch` keeps the message and the name of the file.
            ("e_drop_methods_of_a_panic", false, "E1388", Some(814)),
        ],
    );
}

#[test]
fn threads_and_tasks_count_and_have_to_end() {
    let effects = "-> () effects { panic, concurrency, time } capabilities { concurrency, time }";
    let start = "match concurrent.try_spawn";
    let project = project(&format!(
        "{NUMBERS}
fn start(count: Int, wait: Int) -> Task[Int] effects {{ panic, concurrency, time }} capabilities {{ concurrency, time }} {{
    {start}(|| -> Int {{ let n = numbers(count).len(); sleep_ms(wait); n }}) {{
        Ok(task) => task,
        Err(_) => panic(\"no task\"),
    }}
}}
fn result(task: Task[Int]) -> Int effects {{ concurrency }} {{
    match concurrent.join_value(task) {{ Ok(n) => n, Err(_) => 0 }}
}}
async fn later(count: Int) -> Int {{ numbers(count).len() }}
#[test] #[allocation_limit(8_100)]
fn a_waits() {effects} {{ assert_eq(result(start(1000, 0)), 1000); }}
#[test] #[allocation_limit(7_999)]
fn b_requests_too_much() {effects} {{ assert_eq(result(start(1000, 0)), 1000); }}
#[test] #[allocation_limit(1_000_000)]
fn c_leaves_one() {effects} {{ let _task = start(1, 100_000); assert_eq(numbers(10).len(), 10); }}
#[test] #[allocation_limit(79)]
fn d_leaves_one_and_has_too_much() {effects} {{
    let _task = start(0, 100_000);
    assert_eq(numbers(10).len(), 10);
}}
#[test] #[allocation_limit(0)] fn e_async() {{ let _frame = later(5); }}
"
    ));
    let report = report(project.path(), &[]);
    let cases = cases(&report);
    let texts: Vec<_> = cases.iter().map(|it| it.details.as_str()).collect();
    let [a, b, c, d, e] = &cases[..] else {
        panic!("{report:#}");
    };
    assert!(a.passed, "{texts:#?}");
    assert!(texts[1].contains("8000 bytes: limits.liy:9:22 in `numbers`"));
    assert!(texts[2].starts_with(
        "error[E1389]: nobody knows how much memory the test requested: other threads still ran at its end"
    ));
    assert_eq!(c.allocations["complete"], false);
    // What is known is enough to say no.
    assert!(texts[3].starts_with("error[E1388]: the test requested at least "));
    assert!(texts[4].starts_with("error[E1388]"), "{}", texts[4]);
    assert!([b, c, d, e].iter().all(|it| !it.passed));
}

#[test]
fn the_number_does_not_depend_on_the_level() {
    let project = project(&format!(
        "import std.map;
{NUMBERS}
struct Order {{ name: String, lines: Vec[Int] }}
fn order(count: Int) -> Order {{
    let mut lines: Vec[Int] = vec.new_vec();
    for line in 0..count {{ lines = lines.push(line * 3); }};
    Order {{ name: f\"order {{count}}\", lines: lines }}
}}
#[test] #[allocation_limit(0)] fn a_not_used() {{ let _order = order(3); }}
#[test] #[allocation_limit(0)] fn b_grows() {{ assert_eq(order(1000).lines.len(), 1000); }}
#[test] #[allocation_limit(0)] fn c_map() {{
    let mut ages: Map[String, Int] = map.new_map();
    for index in 0..200 {{ ages = ages.insert(f\"k{{index}}\", index); }};
    assert_eq(ages.size(), 200);
}}
#[test] #[allocation_limit(0)]
fn d_text() -> () effects {{ panic }} {{ assert_eq(string.join(\"a,b,c\".split(\",\"), \"-\").to_upper(), \"A-B-C\"); }}
"
    ));
    let allocations = |args: &[&str]| {
        let cases = cases(&report(project.path(), args));
        let bytes = cases.iter().map(|it| it.allocations.clone());
        bytes.collect::<Vec<_>>()
    };
    // The numbers are the same on macOS and on Linux.
    let expected = allocations(&["-O0"]);
    let bytes: Vec<_> = expected
        .iter()
        .map(|it| it["requested_bytes"].clone())
        .collect();
    assert_eq!(bytes, [40, 16363, 23034, 90]);
    for args in [&[][..], &["-O2"], &["--release"]] {
        assert_eq!(allocations(args), expected, "{args:?}");
    }
}

#[test]
fn check_finds_wrong_limits_and_test_reports_them() {
    let wrong = "#[test] #[allocation_limit(-1)] fn a() { assert_eq(1 + 1, 2); }
#[allocation_limit(5)] fn b() -> Int { 5 }
#[property] #[allocation_limit(5)] fn c(n: Int8) { assert_eq(n / 1, n); }
fn main() -> Int { b() }
";
    let project = project(wrong);
    let output = aic(project.path(), &["check", "limits.liy"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert_eq!(stdout.matches("error[E1387]").count(), 3, "{stdout}");
    assert!(stdout.contains("`#[no_alloc]`"), "{stdout}");

    let report = report(project.path(), &[]);
    let cases = cases(&report);
    assert_eq!(cases[0].name, "<attributes>", "{report:#}");
    assert_eq!(cases[0].details.matches("error[E1387]").count(), 3);
    assert!(!cases[0].passed);
}

/// Only the tests with a limit pay for the counts, and nothing of the runner reaches them.
#[test]
fn other_tests_keep_their_program() {
    let project = project(&format!(
        "{NUMBERS}
fn is_set(name: String) -> Bool effects {{ env }} capabilities {{ env }} {{
    match env.get(name) {{ Ok(_) => true, Err(_) => false }}
}}
#[test] fn a_plain() {{ assert_eq(numbers(10).len(), 10); }}
#[test] #[allocation_limit(100)]
fn b_counts() -> () effects {{ panic, env }} capabilities {{ env }} {{
    assert(!is_set(\"LIYANA_COUNT_MEMORY_OUTPUT\") && !is_set(\"LIYANA_TEST_CASE\"));
}}
"
    ));
    let harness = |filter: &str| {
        let mut command = Command::new(support::liyana());
        command.args(["test", ".", "--filter", filter]);
        command.current_dir(project.path());
        let kept = tempdir().expect("tempdir");
        command.env("LIYANA_TEST_KEEP_HARNESS", "1");
        command.env("TMPDIR", kept.path());
        let output = command.output().expect("run aic");
        assert!(output.status.success(), "{output:?}");
        let mut folders = vec![
            kept.path().to_path_buf(),
            project.path().join(".liyana-cache"),
        ];
        let mut programs = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                match path.is_dir() {
                    true => folders.push(path),
                    false if path.ends_with("test-bin") => programs.push(path),
                    false => {}
                }
            }
        }
        let is_counting = |path: &std::path::PathBuf| {
            let program = fs::read(path).expect("a program");
            let mark = b"aicore_memory_counts";
            program.windows(mark.len()).any(|it| it == mark)
        };
        programs.iter().map(is_counting).collect::<Vec<_>>()
    };
    assert_eq!(harness("a_plain"), [false]);
    assert!(harness("b_counts").contains(&true));
}
