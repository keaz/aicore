use std::fs;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

mod support;

fn run_aic(args: &[&str]) -> Output {
    Command::new(support::liyana())
        .args(args)
        .output()
        .expect("run aic")
}

fn write_fixture_source() -> (TempDir, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let source_path = dir.path().join("suggest_contracts_demo.liy");
    fs::write(
        &source_path,
        concat!(
            "module tests.suggest.contracts;\n",
            "import std.io;\n",
            "fn bounded(i: Int, n: Int) -> Option[Int] {\n",
            "    if i >= 0 && i < n {\n",
            "        Some(i)\n",
            "    } else {\n",
            "        None\n",
            "    }\n",
            "}\n",
            "fn passthrough[T](x: T) -> T effects { io } capabilities { io } {\n",
            "    print_int(1);\n",
            "    x\n",
            "}\n",
        ),
    )
    .expect("write source");
    (dir, source_path.to_string_lossy().to_string())
}

#[test]
fn suggest_contracts_json_output_is_deterministic_and_confidence_bounded() {
    let (_dir, source_path) = write_fixture_source();

    let first = run_aic(&["suggest-contracts", &source_path, "--json"]);
    assert_eq!(
        first.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );

    let second = run_aic(&["suggest-contracts", &source_path, "--json"]);
    assert_eq!(
        second.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&second.stdout),
        String::from_utf8_lossy(&second.stderr)
    );

    assert_eq!(
        first.stdout, second.stdout,
        "json output should be deterministic"
    );

    let payload: Value = serde_json::from_slice(&first.stdout).expect("parse json payload");
    let suggestions = payload["suggestions"]
        .as_array()
        .expect("suggestions array");

    let bounded = suggestions
        .iter()
        .find(|entry| entry["function"] == "bounded")
        .expect("bounded suggestion");
    let requires = bounded["suggested_requires"]
        .as_array()
        .expect("requires array");
    assert!(requires.iter().any(|entry| entry["expr"] == "i >= 0"));
    assert!(requires.iter().any(|entry| entry["expr"] == "i < n"));

    let passthrough = suggestions
        .iter()
        .find(|entry| entry["function"] == "passthrough")
        .expect("passthrough suggestion");
    let ensures = passthrough["suggested_ensures"]
        .as_array()
        .expect("ensures array");
    assert!(ensures.iter().any(|entry| entry["expr"] == "result == x"));

    for suggestion in suggestions {
        for key in ["suggested_requires", "suggested_ensures"] {
            for clause in suggestion[key].as_array().expect("clause array") {
                let confidence = clause["confidence"].as_f64().expect("confidence");
                assert!(
                    (0.0..=1.0).contains(&confidence),
                    "confidence out of range: {confidence}"
                );
            }
        }
    }
}

#[test]
fn suggest_contracts_text_mode_is_human_readable() {
    let (_dir, source_path) = write_fixture_source();
    let output = run_aic(&["suggest-contracts", &source_path]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("text output");
    assert!(stdout.contains("function bounded"));
    assert!(stdout.contains("requires:"));
    assert!(stdout.contains("ensures:"));
    assert!(stdout.contains("confidence="));
}

/// A package with a `std` import, a dependency and two functions named `area`.
fn write_package() -> TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let files = [
        (
            "liyana.toml",
            "[package]\nname = \"shop\"\nmain = \"src/main.liy\"\n\n[dependencies]\nlib = { path = \"lib\" }\n",
        ),
        (
            "src/main.liy",
            "module shop.main;
import std.io;
import shop.shapes;
import lib.numbers;
fn area(x: Int) -> Int { x }
fn log(x: Int) -> () { print_int(x) }
fn unclear(x: Int) -> Int { let y = if number(1) { x } else { 2 }; y }
fn main() -> Int effects { io } { log(size(1)); 0 }
",
        ),
        (
            "src/shapes.liy",
            "module shop.shapes;
import std.traits;
struct Sq { s: Int }
impl Eq[Sq] { fn eq(self: Sq, other: Sq) -> Bool { self.s == other.s } }
fn area(s: Int) -> Int { s }
pub fn size(s: Int) -> Int { s }
",
        ),
        (
            "lib/liyana.toml",
            "[package]\nname = \"lib\"\nmain = \"src/numbers.liy\"\n",
        ),
        (
            "lib/src/numbers.liy",
            "module lib.numbers;\npub fn number(x: Int) -> Bool { true }\n",
        ),
    ];
    for (path, text) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write file");
    }
    dir
}

fn suggested_functions(args: &[&str]) -> Vec<(String, String)> {
    let output = run_aic(args);
    let payload: Value = serde_json::from_slice(&output.stdout).expect("parse json payload");
    let text = |value: &Value| value.as_str().expect("text").to_string();
    let suggestions = payload["suggestions"].as_array().expect("suggestions");
    let names = suggestions.iter();
    names
        .map(|entry| (text(&entry["module"]), text(&entry["function"])))
        .collect()
}

#[test]
fn suggestions_are_for_functions_of_the_package_only() {
    let package = write_package();
    let input = package.path().to_string_lossy().to_string();
    let expected = |names: &[(&str, &str)]| {
        let names = names.iter();
        names
            .map(|(module, name)| (module.to_string(), name.to_string()))
            .collect::<Vec<_>>()
    };

    assert_eq!(
        suggested_functions(&["suggest-effects", &input]),
        expected(&[("shop.main", "log"), ("shop.main", "main")])
    );

    // Contracts are for a program without errors.
    let main = package.path().join("src/main.liy");
    let text = fs::read_to_string(&main).expect("read main");
    let text = text.replace("-> () {", "-> () effects { io } capabilities { io } {");
    let text = text.replace(
        "effects { io } { log",
        "effects { io } capabilities { io } { log",
    );
    fs::write(&main, text).expect("write main");
    // `unclear` has no suggestion, and `number` belongs to another package.
    assert_eq!(
        suggested_functions(&["suggest-contracts", &input, "--json"]),
        expected(&[
            ("shop.shapes", "Sq::eq"),
            ("shop.main", "area"),
            ("shop.shapes", "area"),
            ("shop.main", "main"),
            ("shop.shapes", "size"),
        ])
    );
}

#[test]
fn a_program_with_errors_gets_no_suggestions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.liy");
    fs::write(&path, "fn main() -> Int { nope(1); 0 }\n").expect("write source");
    let path = path.to_string_lossy().to_string();
    let output = run_aic(&["suggest-contracts", &path]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "suggest-contracts: not computed, because the program has errors\n"
    );
    assert_eq!(
        suggested_functions(&["suggest-contracts", &path, "--json"]),
        []
    );
}

/// Functions with `HERE(name)` before the body, and calls with many arguments.
const REFUSING: &str = r#"module app.main;
import std.io;
import std.panic;
import std.string;
import std.vec;
struct Level { at: Int }
fn guard(depth: Int) -> Result[Int, String] HERE(guard) {
    if depth > 200 { return Err("too deep"); }
    Ok(depth)
}
fn pick(name: String, x: Int) -> Int HERE(pick) { if name == "neg" { 0 - x } else { x } }
fn chain(a: Int, b: Int) -> Option[Int] HERE(chain) {
    if a == 0 { None } else if b < a { None } else { Some(b - a) }
}
fn either(a: Int, b: Int) -> Result[Int, String] HERE(either) {
    let k = if a < 0 && b < 0 { return Err("both"); } else { a + b };
    Ok(k)
}
fn inside(v: Vec[Int], i: Int) -> Int effects { panic } HERE(inside) {
    if i < 0 || i >= v.len() || v[i] > 9 { panic("no such place"); 0 } else { v[i] }
}
fn early(a: Int, b: Int) -> Option[Int] HERE(early) {
    if a == 0 { return Some(0); }
    if b > 2 { None } else { Some(b) }
}
fn real(x: Float) -> Option[Float] HERE(real) { if x > 2.0 { None } else { Some(x) } }
impl Level {
    fn up(&mut self, by: Int) -> Int effects { panic } HERE(up) {
        if by == 3 { panic("no"); }
        self.at += by;
        if self.at > 4 { panic("too high"); }
        self.at
    }
}
fn show(call: Fn() -> Option[String] effects { panic }) -> () effects { io } capabilities { io } {
    match panic.catch(call) {
        Ok(Some(text)) => println_str(f"good {text}"),
        _ => println_str("bad"),
    }
}
fn main() -> Int effects { io } capabilities { io } {
    let numbers = [-300, -1, 0, 1, 2, 3, 4, 5, 200, 201];
    for a in numbers {
        show(|| -> Option[String] { guard(a).ok().map(|n| f"guard {n}") });
        show(|| -> Option[String] { let n = pick("neg", a); let k = pick("", a); Some(f"pick {n} {k}") });
        show(|| -> Option[String] { let mut l = Level { at: 2 }; Some(f"up {l.up(a)}") });
        show(|| -> Option[String] { Some(f"inside {inside([4, 11, 6], a)}") });
        for b in numbers {
            show(|| -> Option[String] { chain(a, b).map(|n| f"chain {n}") });
            show(|| -> Option[String] { either(a, b).ok().map(|n| f"either {n}") });
            show(|| -> Option[String] { early(a, b).map(|n| f"early {n}") });
        };
    };
    for x in [0.0 / 0.0, 1.0, 2.0, 2.5] {
        show(|| -> Option[String] { real(x).map(|n| f"real {n}") });
    };
    0
}
"#;

/// The functions still have each result that they had before.
#[test]
fn a_function_with_a_suggested_precondition_accepts_each_good_argument() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.liy");
    let file = path.to_string_lossy().to_string();
    let write = |clauses: &[&(String, String)]| {
        let mut text = REFUSING.to_string();
        for (function, clause) in clauses {
            let place = format!("HERE({function})");
            text = text.replace(&place, &format!("requires {clause} {place}"));
        }
        let parts = text.split("HERE(").enumerate();
        let parts = parts.map(|(index, part)| match index {
            0 => part,
            _ => part.split_once(')').expect("name").1,
        });
        fs::write(&path, parts.collect::<String>()).expect("write source");
    };
    let run = || {
        let output = run_aic(&["run", &file]);
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{text}");
        let lines = text
            .lines()
            .filter(|line| *line == "bad" || line.starts_with("good"));
        lines.map(str::to_string).collect::<Vec<_>>()
    };

    write(&[]);
    let before = run();
    assert_eq!(before.len(), 10 * (4 + 10 * 3) + 4);
    let output = run_aic(&["suggest-contracts", &file, "--json"]);
    let payload: Value = serde_json::from_slice(&output.stdout).expect("parse json payload");
    let mut clauses = Vec::new();
    for entry in payload["suggestions"].as_array().expect("suggestions") {
        let function = entry["function"].as_str().expect("name");
        let function = function.rsplit("::").next().expect("name");
        for clause in entry["suggested_requires"].as_array().expect("requires") {
            let clause = clause["expr"].as_str().expect("clause");
            clauses.push((function.to_string(), clause.to_string()));
        }
    }
    let shown = clauses
        .iter()
        .map(|(name, clause)| format!("{name}: {clause}"));
    assert_eq!(
        shown.collect::<Vec<_>>(),
        [
            "up: by != 3",
            "chain: a != 0",
            "chain: b >= a",
            "either: a >= 0 || b >= 0",
            "guard: depth <= 200",
            "inside: i < v.len()",
            "inside: i >= 0",
            "inside: v[i] <= 9",
            "real: !(x > 2.0)",
        ]
    );

    let mut choices = clauses
        .iter()
        .map(|clause| vec![clause])
        .collect::<Vec<_>>();
    choices.push(clauses.iter().collect());
    for choice in choices {
        write(&choice);
        assert_eq!(run(), before, "{choice:?}");
    }
}
