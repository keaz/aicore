//! `liyana check --show-checks`: the places that can stop a program, and what is proved.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use jsonschema::JSONSchema;
use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

const SCHEMA: &str = include_str!("../docs/agent-tooling/schemas/checks-report.schema.json");

/// For each kind a place that is proved and one that is not. The names of the functions say
/// which.
const KINDS: &str = r#"import std.io;
import std.vec;

struct Pair { low: Int, high: Int } invariant low <= high
type Port = Int where self > 0;

fn half(n: Int) -> Int requires n >= 0 { n / 2 }

fn open_overflow(a: Int, b: Int) -> Int { a + b }
fn proved_overflow(a: Int) -> Int { if a < 100 { a + 1 } else { 0 } }
fn open_index(v: Vec[Int], i: Int) -> Int { v[i] }
fn proved_index(v: Vec[Int], i: Int) -> Int { if i >= 0 && i < v.len() { v[i] } else { 0 } }
fn open_assignment(v: Vec[Int]) -> Vec[Int] { let mut w = v; w[0] = 1; w }
fn proved_assignment(v: Vec[Int]) -> Vec[Int] {
    let mut w = v;
    if w.len() > 0 { w[0] = 1; };
    w
}
fn open_division(a: Int, b: Int) -> Int { a / b }
fn proved_division(a: Int, b: Int) -> Int { if b > 0 { a / b } else { 0 } }
fn open_shift(a: Int, n: Int) -> Int { a << n }
fn proved_shift(a: Int, n: Int) -> Int { if n >= 0 && n < 64 { a << n } else { 0 } }
fn open_requires(a: Int) -> Int { half(a) }
fn proved_requires(a: Int) -> Int { if a > 0 { half(a) } else { 0 } }
fn open_ensures(a: Int) -> Int ensures result > 0 { a }
fn proved_ensures(a: Int) -> Int ensures result > 0 { if a > 0 { a } else { 1 } }
fn open_new_value(a: Int, b: Int) -> Pair { Pair { low: a, high: b } }
fn proved_new_value(a: Int) -> Pair { Pair { low: a, high: a } }
fn open_field(p: Pair, a: Int) -> Pair { let mut q = p; q.high = a; q }
fn proved_field(p: Pair, a: Int) -> Pair {
    let mut q = p;
    if a >= q.low { q.high = a; };
    q
}
fn open_type(a: Int) -> Port { Port(a) }
fn proved_type(a: Int) -> Port { if a > 0 { Port(a) } else { Port(1) } }
fn open_loop(n: Int) -> Int { let mut i = 0; while i < 3 invariant i < n { i += 1; }; i }
fn proved_loop(n: Int) -> Int { let mut i = 0; while i < 3 invariant i <= 3 { i += 1; }; i }
fn open_panic(n: Int) -> Int effects { panic } { if n > 3 { panic("large") } else { n } }
fn proved_panic(n: Int) -> Int effects { panic } {
    if n > 3 && n < 2 { panic("never") } else { n }
}

fn main() -> Int { half(4) }
"#;

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("make the folder");
    fs::write(path, text).expect("write the file");
}

fn program(text: &str) -> TempDir {
    let folder = tempdir().expect("a folder");
    write(folder.path(), "main.liy", text);
    folder
}

fn check(folder: &Path, args: &[&str]) -> Output {
    // The answers need no other program.
    Command::new(support::liyana())
        .arg("check")
        .args(args)
        .current_dir(folder)
        .output()
        .expect("run aic")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The report for `args`, which must be as the schema says.
fn report(folder: &Path, args: &[&str]) -> (Value, Option<i32>) {
    let out = check(folder, &[args, &["--json"]].concat());
    let text = stdout(&out);
    let report: Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{error}: {text}{}", String::from_utf8_lossy(&out.stderr)));
    let schema: Value = serde_json::from_str(SCHEMA).expect("the schema is JSON");
    let schema = JSONSchema::compile(&schema).expect("a schema");
    if let Err(errors) = schema.validate(&report) {
        let errors: Vec<String> = errors
            .map(|error| format!("{}: {error}", error.instance_path))
            .collect();
        panic!("not as the schema says: {errors:#?}\n{text}");
    }
    (report, out.status.code())
}

/// The places of the function `name`: the kind, the detail and the answer.
fn places(report: &Value, name: &str) -> Vec<(String, String, String)> {
    let functions = report["programs"][0]["functions"].as_array();
    let functions = functions.expect("functions").iter();
    let of_name = functions.filter(|it| it["key"].as_str().expect("a key").ends_with(name));
    let places = of_name.flat_map(|it| it["places"].as_array().expect("places"));
    let text = |it: &Value| it.as_str().unwrap_or_default().to_string();
    places
        .map(|it| (text(&it["kind"]), text(&it["detail"]), text(&it["answer"])))
        .collect()
}

#[test]
fn each_kind_has_a_proved_and_an_open_place() {
    let folder = program(KINDS);
    let (report, code) = report(folder.path(), &["main.liy", "--show-checks=all"]);
    assert_eq!(code, Some(0));
    for (name, kind, detail) in [
        ("overflow", "overflow", ""),
        ("index", "index", "element"),
        ("assignment", "index", "assignment"),
        ("division", "division", ""),
        ("shift", "shift", ""),
        ("requires", "requires", ""),
        ("ensures", "ensures", ""),
        ("new_value", "invariant", "new value"),
        ("field", "invariant", "changed field"),
        ("type", "invariant", "condition of a type"),
        ("loop", "invariant", "loop"),
        ("panic", "panic", ""),
    ] {
        let answers = |head: &str| {
            let places = places(&report, &format!("{head}_{name}"));
            let of_kind = places
                .into_iter()
                .filter(|it| it.0 == kind && it.1 == detail);
            of_kind.map(|it| it.2).collect::<Vec<_>>()
        };
        assert_eq!(answers("open"), ["open"], "{name}");
        let proved = answers("proved");
        assert!(!proved.is_empty(), "{name}");
        let expected = if name == "panic" {
            "not_reached"
        } else {
            "proved"
        };
        assert!(proved.iter().all(|it| it == expected), "{name}: {proved:?}");
    }
}

#[test]
fn an_open_place_has_its_condition_and_what_is_known() {
    let folder = program(
        "import std.vec;\n\nfn at(v: Vec[Int], i: Int) -> Int {\n    if i > 2 { v[i] } else { 0 }\n}\n\n\
         fn main() -> Int { at([1], 0) }\n",
    );
    let out = check(folder.path(), &["main.liy", "--show-checks"]);
    assert!(out.status.success(), "an open place is no error");
    let expected = "main.liy:4:16: index (element): `v[i]` in at\n    \
                    not proved: i < v.len()\n    \
                    known: i is 3 or more (a parameter); v.len() is from 0 to 72057594037927936\n\
                    checks: 1 place, 0 proved, 1 open\n  index     1 place, 0 proved, 1 open\n";
    assert_eq!(stdout(&out), expected);
    let (report, _) = report(folder.path(), &["main.liy", "--show-checks"]);
    let program = &report["programs"][0];
    assert_eq!(
        program["functions"][0]["places"][0],
        json!({
            "kind": "index",
            "detail": "element",
            "number": 1,
            "answer": "open",
            "line": 4,
            "column": 16,
            "source": "v[i]",
            "missing": ["i < v.len()"],
            "known": ["i is 3 or more (a parameter)", "v.len() is from 0 to 72057594037927936"],
        })
    );
    let counts = json!({
        "index": {
            "proved": 0, "not_reached": 0, "proved_with_invariant": 0, "counter": 0,
            "accepted": 0, "open": 1, "without_check": 0,
        }
    });
    assert_eq!(program["counts"], counts);
}

#[test]
fn a_slow_counter_has_its_own_words() {
    let folder = program(
        "import std.vec;\n\nstruct Cell { n: Int }\n\n\
         fn local(v: Vec[Int]) -> Int {\n    let mut n = 0;\n    for x in v { if x > 0 { n += 1; }; };\n    n\n}\n\n\
         fn field(v: Vec[Int]) -> Int {\n    let mut c = Cell { n: 0 };\n    for _x in v { c.n += 1; };\n    c.n\n}\n\n\
         fn main() -> Int { local([1]) + field([]) }\n",
    );
    let out = check(folder.path(), &["main.liy", "--show-checks=all"]);
    let text = stdout(&out);
    let line = "main.liy:7:29: overflow needs more than 100 years: `n += 1;` in local\n";
    assert!(text.contains(line), "{text}");
    assert!(
        text.contains("overflow open: `c.n += 1;` in field"),
        "{text}"
    );
    let counts = "  overflow  3 places, 0 proved, 1 needs more than 100 years, 2 open\n";
    assert!(text.contains(counts), "{text}");
    let open = stdout(&check(folder.path(), &["main.liy", "--show-checks"]));
    assert!(!open.contains("in local"), "a counter is not open: {open}");
}

/// The functions `yes_..` have a slow counter, and the functions `no_..` do not.
const COUNTERS: &str = r#"import std.io;
import std.vec;

const START: Int = 5;

struct Cell {
    n: Int,
}

fn yes_simple(v: Vec[Int]) -> Int {
    let mut n = 0;
    for x in v {
        if x > 3 {
            n += 1;
        };
    };
    n
}

fn yes_written(v: Vec[Int]) -> Int {
    let mut n = START;
    for x in v {
        if x > 3 {
            n = n + 1;
            continue;
        };
        n = 1 + n;
    };
    n
}

fn yes_down(v: Vec[Int]) -> Int {
    let mut n = -4;
    for x in v {
        for y in v {
            if y == x {
                n -= 1;
            } else {
                n = 0;
            };
        };
        n -= 1;
    };
    n
}

fn no_two_steps(v: Vec[Int]) -> Int {
    let mut n = 0;
    for x in v {
        n += 1;
        n += 1;
    };
    n
}

fn no_step_of_two(v: Vec[Int]) -> Int {
    let mut n = 0;
    for x in v {
        n += 2;
    };
    n
}

fn no_start(v: Vec[Int], a: Int) -> Int {
    let mut n = a;
    for x in v {
        n += 1;
    };
    n
}

fn no_other_value(v: Vec[Int]) -> Int {
    let mut n = 0;
    for x in v {
        n += 1;
        if x > 3 {
            n = x;
        };
    };
    n
}

fn no_field(v: Vec[Int]) -> Int {
    let mut c = Cell { n: 0 };
    for x in v {
        c.n += 1;
    };
    c.n
}

fn change(n: RefMut[Int]) -> () {
    *n = 9223372036854775807;
}

fn no_reference(v: Vec[Int]) -> Int {
    let mut n = 0;
    for x in v {
        change(&mut n);
        n += 1;
    };
    n
}

fn no_small_type(v: Vec[Int]) -> Int {
    let mut n = 0u8;
    for x in v {
        n += 1u8;
    };
    n as Int
}

fn no_below_zero(v: Vec[Int]) -> UInt64 {
    let mut n = 3u64;
    for x in v {
        n -= 1u64;
    };
    n
}

fn no_same_name(v: Vec[Int]) -> Int {
    let mut n = 0;
    for x in v {
        let mut n = x;
        n += 1;
    };
    n
}

fn no_far_start(v: Vec[Int]) -> Int {
    let mut n = 9223372036854775800;
    for x in v {
        n += 1;
    };
    n
}

fn main() -> Int effects { io } capabilities { io } {
    let v = [1, 4, 5];
    print_int(yes_simple(v));
    0
}
"#;

#[test]
fn only_a_local_that_a_pass_changes_by_1_is_a_slow_counter() {
    let folder = program(COUNTERS);
    let (report, _) = report(folder.path(), &["main.liy", "--show-checks=all"]);
    let functions = report["programs"][0]["functions"].as_array();
    let mut seen = 0;
    for function in functions.expect("functions") {
        let key = function["key"].as_str().expect("a key");
        let expected = match key {
            _ if key.starts_with("yes_") => "counter",
            _ if key.starts_with("no_") => "open",
            _ => continue,
        };
        for (kind, _, answer) in places(&report, key) {
            assert_eq!((&*kind, &*answer), ("overflow", expected), "{key}");
            seen += 1;
        }
    }
    assert_eq!(seen, 16);
}

#[test]
fn the_answers_need_no_solver_and_no_other_program() {
    let folder = program(KINDS);
    let args = ["main.liy", "--show-checks=all", "--json"];
    let normal = check(folder.path(), &args);
    let without_programs = Command::new(support::liyana())
        .arg("check")
        .args(args)
        .current_dir(folder.path())
        .env("PATH", folder.path())
        .output()
        .expect("run aic");
    assert!(normal.status.success(), "{normal:?}");
    assert_eq!(stdout(&normal), stdout(&without_programs));
}

#[test]
fn only_the_functions_of_the_package_are_in_the_list() {
    let folder = tempdir().expect("a folder");
    let root = folder.path();
    write(root, "liyana.toml", "[package]\nname = \"shop\"\nmain = \"src/main.liy\"\n\n[dependencies]\nutil = { path = \"util\" }\n");
    write(root, "src/main.liy", "module shop.main;\n\nimport shop.stock;\nimport util.half;\n\nfn main() -> Int { stock.add(1, half.part(2, 1)) }\n\n#[test]\nfn it_adds() -> () { let _ = stock.add(1, 2); }\n");
    write(
        root,
        "src/stock.liy",
        "module shop.stock;\n\npub fn add(a: Int, b: Int) -> Int { a + b }\n",
    );
    write(
        root,
        "util/liyana.toml",
        "[package]\nname = \"util\"\nmain = \"src/main.liy\"\n",
    );
    write(
        root,
        "util/src/main.liy",
        "module util.main;\n\nfn main() -> Int { 0 }\n",
    );
    write(
        root,
        "util/src/half.liy",
        "module util.half;\n\npub fn part(a: Int, b: Int) -> Int { a / b }\n",
    );
    let locked = Command::new(support::liyana())
        .args(["lock", "."])
        .current_dir(root)
        .output()
        .expect("run liyana lock");
    assert!(locked.status.success(), "{locked:?}");
    let text = stdout(&check(root, &[".", "--show-checks"]));
    assert!(
        text.contains("src/stock.liy:3:37: overflow: `a + b` in shop.stock::add"),
        "{text}"
    );
    assert!(!text.contains("part"), "a dependency: {text}");
    assert!(!text.contains("std"), "{text}");
    assert!(
        text.contains("  1 test function is not in the list\n"),
        "{text}"
    );
}

/// Each function divides by `z` when its condition is false. The condition is always true in
/// a function with a name that begins with `always`, and in no other one.
const RESULTS_OF_METHODS: &str = r#"
fn always_1(a: Int, b: Int, z: Int) -> Int requires b <= 0 { let m = a.saturating_sub(b); if m >= a { 0 } else { 100 / z } }
fn always_2(a: Int, b: Int, z: Int) -> Int requires a >= 5 { let m = a.saturating_add(b); if m >= b { 0 } else { 100 / z } }
fn always_3(a: UInt8, b: UInt8, z: Int) -> Int { let m = a.saturating_sub(b); if m <= a { 0 } else { 100 / z } }
fn always_4(a: UInt8, b: UInt8, z: Int) -> Int { let m = a.saturating_add(b); if m >= a { 0 } else { 100 / z } }
fn always_5(a: Int, z: Int) -> Int requires a > 9 { let m = a.saturating_sub(4); if m == a - 4 { 0 } else { 100 / z } }
fn always_6(a: Int, z: Int) -> Int { let m = a.saturating_to_u8(); if 256 > m as Int { 0 } else { 100 / z } }
fn small_1(a: Int, b: Int, z: Int) -> Int requires a >= 5 { let m = b.saturating_sub(a); if m < b { 0 } else { 100 / z } }
fn small_2(a: Int, b: Int, z: Int) -> Int { let m = a.saturating_sub(b); if m <= a { 0 } else { 100 / z } }
fn large_1(a: Int, b: Int, z: Int) -> Int requires a >= 0 && b > 0 { let m = a.saturating_add(b); if m > a { 0 } else { 100 / z } }
fn large_2(a: UInt8, b: UInt8, z: Int) -> Int { let m = a.saturating_add(b); if m as Int == a as Int + b as Int { 0 } else { 100 / z } }
fn below_1(a: UInt8, b: UInt8, z: Int) -> Int { let m = a.saturating_sub(b); if m as Int == a as Int - b as Int { 0 } else { 100 / z } }
fn wraps(a: Int, z: Int) -> Int requires a >= 0 { let m = a.wrapping_add(1); if m > a { 0 } else { 100 / z } }
fn main() -> Int { 0 }
"#;

#[test]
fn a_saturating_function_has_its_limits_as_its_result() {
    let folder = program(RESULTS_OF_METHODS);
    let (report, _) = report(folder.path(), &["main.liy", "--show-checks=all"]);
    let names = RESULTS_OF_METHODS.lines().filter_map(|line| {
        let (name, _) = line.strip_prefix("fn ")?.split_once('(')?;
        Some(name).filter(|name| *name != "main")
    });
    let mut count = 0;
    for name in names {
        let places = places(&report, name);
        let division = places.iter().find(|(kind, _, _)| kind == "division");
        let (_, _, answer) = division.expect("a division");
        assert_eq!(
            answer != "open",
            name.starts_with("always"),
            "{name}: {answer}"
        );
        count += 1;
    }
    assert_eq!(count, 12);
}

#[test]
fn a_program_with_errors_has_no_list() {
    let folder = program("fn main() -> Int { missing(1) }\n");
    let out = check(folder.path(), &["main.liy", "--show-checks"]);
    assert_eq!(out.status.code(), Some(1));
    let text = stdout(&out);
    assert!(
        text.contains("not computed, because the program has errors"),
        "{text}"
    );
    let (report, code) = report(folder.path(), &["main.liy", "--show-checks"]);
    assert_eq!(
        (code, &report["programs"], &report["ok"]),
        (Some(1), &Value::Null, &json!(false))
    );
}

#[test]
fn the_list_does_not_go_with_other_reports() {
    let folder = program("fn main() -> Int { 0 }\n");
    for other in [
        "--sarif",
        "--show-holes",
        "--report-shares",
        "--report-ownership",
    ] {
        let out = check(folder.path(), &["main.liy", "--show-checks", other]);
        assert_eq!(out.status.code(), Some(2), "{other}: {out:?}");
    }
}

#[test]
fn a_program_without_places_says_so() {
    let folder = program("fn main() -> Int { 0 }\n");
    let text = stdout(&check(folder.path(), &["main.liy", "--show-checks"]));
    assert_eq!(text, "checks: no place can stop the program\n");
}

#[test]
fn a_check_without_the_option_is_as_before() {
    let folder = program(KINDS);
    let text = stdout(&check(folder.path(), &["main.liy"]));
    assert!(!text.contains("not proved:"), "{text}");
    assert!(!text.contains("checks:"), "{text}");
}

#[test]
fn the_reference_shows_the_real_output() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let example = "examples/verify/show_checks.liy";
    let output = stdout(&check(root, &[example, "--show-checks"]));
    // The notes about the contracts come first.
    let list = &output[output.find("show_checks.liy:17").expect("the list")..];
    let page = fs::read_to_string(root.join("docs/reference/contracts.md")).expect("the page");
    let shown = format!("$ liyana check {example} --show-checks\n{list}```\n");
    assert!(page.contains(&shown), "the page does not have:\n{shown}");
}

/// Nobody can prove the clause where the value is called, so the place where the function
/// becomes a value stays open.
#[test]
fn a_function_with_a_clause_that_becomes_a_value_is_an_open_place() {
    let folder = program(
        "import std.vec;\n\
         struct Holder { change: Fn(Int) -> Int }\n\
         fn needs(n: Int) -> Int requires n > 0 { n }\n\
         fn local(n: Int) -> Int { let change = needs; change(n) }\n\
         fn argument(v: Vec[Int]) -> Vec[Int] { vec.map_vec(v, needs) }\n\
         fn field() -> Holder { Holder { change: needs } }\n\
         fn result() -> Fn(Int) -> Int { needs }\n\
         fn main() -> Int { 0 }\n",
    );
    let (report, _) = report(folder.path(), &["main.liy", "--show-checks=all"]);
    let open = ["requires", "function value", "open"].map(str::to_string);
    let open: (String, String, String) = open.into();
    for name in ["local", "argument", "field", "result"] {
        assert_eq!(places(&report, name), [open.clone()], "{name}");
    }
}

/// `tl_get` stops for the result of a `thread_local` that failed. `try_thread_local` says that
/// its result has a value.
#[test]
fn a_thread_local_of_try_thread_local_has_a_value() {
    let folder = program(
        r#"import std.concurrent;

fn proved_here() -> Int effects { concurrency } capabilities { concurrency } {
    let Ok(depth) = concurrent.try_thread_local(|| -> Int { 7 }) else { return 0; };
    concurrent.tl_get(depth)
}
fn proved_in_a_task() -> Int effects { concurrency } capabilities { concurrency } {
    let Ok(depth) = concurrent.try_thread_local(|| -> Int { 7 }) else { return 0; };
    let Ok(task) = concurrent.try_spawn(|| -> Int { concurrent.tl_get(depth) }) else { return 0; };
    concurrent.join(task).unwrap_or(0)
}
fn open_old() -> Int effects { concurrency } capabilities { concurrency } {
    concurrent.tl_get(concurrent.thread_local(|| -> Int { 7 }))
}
fn open_argument(depth: ThreadLocal[Int]) -> Int effects { concurrency } { concurrent.tl_get(depth) }
fn main() -> Int { 0 }
"#,
    );
    let (report, _) = report(folder.path(), &["main.liy", "--show-checks=all"]);
    for (name, answer) in [
        ("proved_here", "proved"),
        ("proved_in_a_task", "proved"),
        ("open_old", "open"),
        ("open_argument", "open"),
    ] {
        let places = places(&report, name);
        let answers = places.iter().map(|it| (it.0.as_str(), it.2.as_str()));
        assert_eq!(
            answers.collect::<Vec<_>>(),
            [("requires", answer)],
            "{name}"
        );
    }
}
