use std::fs;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

mod support;

fn run_aic(args: &[&str]) -> Output {
    Command::new(support::aic())
        .args(args)
        .output()
        .expect("run aic")
}

fn write_fixture_source() -> (TempDir, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let source_path = dir.path().join("suggest_contracts_demo.aic");
    fs::write(
        &source_path,
        concat!(
            "module tests.suggest.contracts;\n",
            "import std.io;\n",
            "fn bounded(i: Int, n: Int) -> Int {\n",
            "    if i >= 0 && i < n {\n",
            "        i\n",
            "    } else {\n",
            "        0\n",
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
            "aic.toml",
            "[package]\nname = \"shop\"\nmain = \"src/main.aic\"\n\n[dependencies]\nlib = { path = \"lib\" }\n",
        ),
        (
            "src/main.aic",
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
            "src/shapes.aic",
            "module shop.shapes;
import std.traits;
struct Sq { s: Int }
impl Eq[Sq] { fn eq(self: Sq, other: Sq) -> Bool { self.s == other.s } }
fn area(s: Int) -> Int { s }
pub fn size(s: Int) -> Int { s }
",
        ),
        (
            "lib/aic.toml",
            "[package]\nname = \"lib\"\nmain = \"src/numbers.aic\"\n",
        ),
        (
            "lib/src/numbers.aic",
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
    let main = package.path().join("src/main.aic");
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
    let path = dir.path().join("main.aic");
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
