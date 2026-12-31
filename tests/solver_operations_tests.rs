//! What `liyana check --solver` says about operations that can stop a program (#615).
//!
//! The tests that need `z3` are ignored; `make solver-check` runs them.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::tempdir;

mod support;

/// Each function has one place that arguments break.
const BREAKING: &str = r#"import std.vec;
struct Range { low: Int, high: Int } invariant low <= high
enum Price { Free, Each(Int, Int) }
fn add(a: Int, b: Int) -> Int { a + b }
fn share(total: Int, count: Int) -> Int { total / count }
fn half(least: Int8, by: Int8) -> Int8 requires by < 0 { least / by }
fn shifted(a: Int, by: Int) -> Int { a << by }
fn negated(a: Int8) -> Int8 { -a }
fn width(r: Range) -> Int { r.high - r.low }
fn cost(price: Price) -> Int { match price { Free => 0, Each(count, cents) => count * cents } }
fn pick(v: Vec[Int], i: Int) -> Int requires i >= 0 { v[i] }
fn total(v: Vec[Int]) -> Int { let mut sum = 0; for x in v { sum += x; } sum }
fn put(v: Vec[Int], i: Int) -> Vec[Int] { let mut w = v; w[i] = 3; w }
fn raise(v: Vec[Int]) -> Vec[Int] requires v.len() > 0 { let mut w = v; w[0] += 1; w }
fn pushed(v: Vec[Int], i: Int) -> Int requires i >= 0 { let w = vec.push(v, 1); w[i] }
fn removed(v: Vec[Int]) -> Int requires v.len() > 0 { let w = vec.remove_at(v, 0); w[0] }
fn joined(a: Vec[Int], b: Vec[Int]) -> Int { let w = vec.append(a, b); w[2] }
fn taken(v: Vec[Int]) -> Int requires v.len() > 0 { let (_, w) = vec.take_at(v, 0); w[0] }
"#;

/// `z3` proves the index and the sum. The compiler needs a clause for each of them.
const MISSING: &str = r#"import std.vec;
struct Split { whole: Int, rest: Int }
fn clamp(i: Int, n: Int) -> Int requires n > 0 {
    if i < 0 { 0 } else if i >= n { n - 1 } else { i }
}
fn near(v: Vec[Int], i: Int) -> Int { if v.len() > 0 { v[clamp(i, v.len())] } else { 0 } }
fn split(n: Int, by: Int) -> Split requires by > 0 {
    if n < 0 { Split { whole: 0, rest: 0 } }
    else if n > 1000 { Split { whole: 0, rest: 1 } }
    else { Split { whole: n / by, rest: n % by } }
}
fn both(n: Int, by: Int) -> Int requires by > 0 && by < 1000 {
    let s = split(n, by);
    s.whole + s.rest
}
"#;

/// `z3` proves the division, and the compiler proves no clause about `odd`.
const NOT_FOR_THE_COMPILER: &str = r#"
fn odd(n: Int) -> Int { if n % 2 == 1 && n % 4 == 2 { 0 } else { 1 } }
fn part(n: Int) -> Int { 10 / odd(n) }
"#;

/// `z3` needs what `std` says about the lengths of `w` and `rest`.
const AFTER_STD: &str = r#"import std.vec;
fn clamp(i: Int, n: Int) -> Int requires n > 0 {
    if i < 0 { 0 } else if i >= n { n - 1 } else { i }
}
fn inserted(v: Vec[Int], i: Int) -> Int { let w = vec.insert(v, 0, 1); w[clamp(i, v.len() + 1)] }
fn shorter(v: Vec[Int], i: Int) -> Int requires v.len() > 1 {
    let (_, rest) = vec.take_at(v, 0);
    rest[clamp(i, v.len() - 1)]
}
"#;

const MAIN: &str = "fn main() -> Int { 0 }\n";

/// `PATH` with a program `z3` before all others that writes the file `started` and fails.
fn path_without_z3(dir: &Path) -> OsString {
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).expect("folder");
    let z3 = bin.join("z3");
    let started = dir.join("started");
    let script = format!("#!/bin/sh\n: > '{}'\nexit 1\n", started.display());
    fs::write(&z3, script).expect("write z3");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&z3, fs::Permissions::from_mode(0o755)).expect("permissions");
    }
    let old = std::env::var_os("PATH").unwrap_or_default();
    let all = std::iter::once(bin).chain(std::env::split_paths(&old));
    std::env::join_paths(all).expect("PATH")
}

fn aic(args: &[&str], file: &Path) -> Command {
    let mut command = Command::new(support::liyana());
    command.arg(args[0]).arg(file).args(&args[1..]);
    command
}

fn output(command: &mut Command) -> Output {
    command.output().expect("run aic")
}

/// The diagnostics of `liyana check --json` for `source`.
fn check(source: &str, args: &[&str]) -> Vec<Value> {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("operations.aic");
    fs::write(&file, source).expect("write source");
    let args = [&["check", "--json"], args].concat();
    let output = output(&mut aic(&args, &file));
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!("{error}: {}", String::from_utf8_lossy(&output.stderr));
    })
}

fn with_code<'d>(diagnostics: &'d [Value], code: &str) -> Vec<&'d Value> {
    let found = diagnostics.iter().filter(|it| it["code"] == code);
    found.collect()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("no text: {value}"))
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn a_program_stops_for_each_reported_input() {
    let diagnostics = check(
        &format!("{BREAKING}{MAIN}"),
        &["--solver", "--max-errors", "100"],
    );
    let notes = with_code(&diagnostics, "E4029");
    let functions = BREAKING.lines().filter(|line| line.starts_with("fn "));
    assert_eq!(notes.len(), functions.count(), "{diagnostics:#?}");
    let dir = tempdir().expect("tempdir");
    for note in notes {
        assert_eq!(note["severity"], "note", "{note}");
        let call = &note["tried_call"];
        let arguments = call["arguments"].as_array().expect("arguments");
        let arguments = arguments.iter().map(|it| text(&it["value"]));
        let arguments = arguments.collect::<Vec<_>>().join(", ");
        let function = text(&call["function"]);
        let main = format!("fn main() -> Int {{ let _found = {function}({arguments}); 0 }}\n");
        let file = dir.path().join(format!("{function}.aic"));
        fs::write(&file, format!("{BREAKING}{main}")).expect("write source");
        let run = output(&mut aic(&["run"], &file));
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert!(!run.status.success(), "{main}{stderr}");
        // The program names the place of the note.
        let start = note["spans"][0]["start"].as_u64().expect("start") as usize;
        let line = 1 + BREAKING[..start].matches('\n').count();
        let place = format!("{function}.aic:{line}:");
        assert!(stderr.contains(&place), "{main}{stderr}");
    }
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn the_compiler_proves_a_place_with_the_proposed_clause() {
    let source = format!("{MISSING}{MAIN}");
    let proved = |diagnostics: &[Value]| {
        let notes = with_code(diagnostics, "E4005").into_iter().cloned();
        let is_operation = |it: &Value| text(&it["message"]).contains("never stops the program");
        notes.filter(is_operation).collect::<Vec<_>>()
    };
    let notes = proved(&check(&source, &["--solver"]));
    assert_eq!(notes.len(), 2, "{notes:#?}");
    let mut changed = source.clone();
    let mut fixes = Vec::new();
    for note in &notes {
        for fix in note["suggested_fixes"].as_array().expect("fixes") {
            // `liyana diag apply-fixes` leaves it to the programmer.
            assert_eq!(fix["confidence"], "guess", "{fix}");
            let start = fix["start"].as_u64().expect("start") as usize;
            fixes.push((start, text(&fix["replacement"]).to_string()));
        }
    }
    assert_eq!(fixes.len(), 2, "{notes:#?}");
    fixes.sort();
    for (start, clause) in fixes.iter().rev() {
        changed.insert_str(*start, clause);
    }
    assert!(
        changed.contains("ensures result >= 0 && result < n {"),
        "{changed}"
    );

    // The compiler alone, with a `z3` that does not work.
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("changed.aic");
    fs::write(&file, &changed).expect("write source");
    let mut command = aic(&["check", "--show-checks"], &file);
    let checks = output(command.env("PATH", path_without_z3(dir.path())));
    let stdout = String::from_utf8_lossy(&checks.stdout);
    assert!(checks.status.success(), "{changed}{stdout}");
    assert!(stdout.contains(" proved, 0 open\n"), "{changed}{stdout}");
    assert!(!dir.path().join("started").exists());

    // Nothing is left to propose.
    assert_eq!(proved(&check(&changed, &["--solver"])), Vec::<Value>::new());
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn a_clause_that_the_compiler_does_not_prove_is_no_proposal() {
    let source = format!("{NOT_FOR_THE_COMPILER}{MAIN}");
    let diagnostics = check(&source, &["--solver"]);
    let notes = with_code(&diagnostics, "E4005");
    let [note] = notes.as_slice() else {
        panic!("{diagnostics:#?}");
    };
    assert_eq!(note["help"], Value::Array(Vec::new()), "{note}");
    assert_eq!(note["suggested_fixes"], Value::Array(Vec::new()), "{note}");
}

/// The clauses of the functions in C are in `std`. The solver reads them there.
#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn the_solver_knows_what_std_says_about_a_length() {
    let diagnostics = check(&format!("{AFTER_STD}{MAIN}"), &["--solver"]);
    let notes = with_code(&diagnostics, "E4005").into_iter();
    let notes = notes.filter(|it| text(&it["message"]).contains("never stops the program"));
    assert_eq!(notes.count(), 2, "{diagnostics:#?}");
    assert_eq!(with_code(&diagnostics, "E4029"), Vec::<&Value>::new());
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn questions_about_operations_refuse_no_program() {
    let errors = |diagnostics: Vec<Value>| {
        let errors = diagnostics
            .iter()
            .filter(|it| it["severity"] == "error")
            .map(|it| format!("{} {}", it["code"], it["message"]));
        errors.collect::<Vec<_>>()
    };
    let refused = "fn f(a: Int, b: Int) -> Int { let c: Bool = a; a / b }\n";
    for source in [BREAKING, MISSING, NOT_FOR_THE_COMPILER, refused] {
        let source = format!("{source}{MAIN}");
        let plain = errors(check(&source, &[]));
        let asked = errors(check(&source, &["--solver"]));
        assert_eq!(plain, asked, "{source}");
        assert_eq!(plain.is_empty(), !source.starts_with(refused), "{source}");
    }
}

#[test]
fn a_check_and_a_program_are_the_same_with_and_without_z3() {
    let dir = tempdir().expect("tempdir");
    let without = path_without_z3(dir.path());
    let refused = "fn f(n: Int) -> Int ensures result > 5 { 3 }\n";
    for (index, source) in [BREAKING, MISSING, refused].into_iter().enumerate() {
        let file = dir.path().join("same.aic");
        fs::write(&file, format!("{source}{MAIN}")).expect("write source");
        let with_z3 = output(&mut aic(&["check"], &file));
        let mut command = aic(&["check"], &file);
        assert_eq!(with_z3, output(command.env("PATH", &without)), "{source}");
        assert_eq!(with_z3.status.success(), index < 2, "{source}");

        // All functions, because `main` calls none.
        let program = dir.path().join("same.o");
        let path = program.to_str().expect("path");
        let args = ["build", "--artifact", "obj", "--all-functions", "-o", path];
        let mut programs = Vec::new();
        for path in [None, Some(&without)] {
            let _ = fs::remove_file(&program);
            let mut command = aic(&args, &file);
            if let Some(path) = path {
                command.env("PATH", path);
            }
            let built = output(&mut command);
            let stderr = String::from_utf8_lossy(&built.stderr);
            assert_eq!(built.status.success(), index < 2, "{source}{stderr}");
            programs.push(fs::read(&program).ok());
        }
        assert_eq!(programs[0].is_some(), index < 2, "{source}");
        assert!(programs[0] == programs[1], "the programs differ: {source}");
    }
    let started = dir.path().join("started");
    assert!(
        !started.exists(),
        "only `liyana check --solver` starts `z3`"
    );
}

#[test]
fn without_z3_there_is_one_clear_error() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("none.aic");
    fs::write(&file, format!("{BREAKING}{MAIN}")).expect("write source");
    let mut command = aic(&["check", "--json", "--solver"], &file);
    let checked = output(command.env("PATH", path_without_z3(dir.path())));
    assert!(!checked.status.success());
    let diagnostics: Vec<Value> = serde_json::from_slice(&checked.stdout).expect("JSON");
    let errors = diagnostics.iter().filter(|it| it["severity"] == "error");
    let errors = errors.collect::<Vec<_>>();
    let [error] = errors.as_slice() else {
        panic!("{diagnostics:#?}");
    };
    assert_eq!(error["code"], "E4009");
    assert!(
        text(&error["help"][0]).contains("without `--solver`"),
        "{error}"
    );
    assert!(with_code(&diagnostics, "E4029").is_empty());
}
