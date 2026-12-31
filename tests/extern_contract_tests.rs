//! The clauses of `extern` functions (#614): the program checks them at each call of C code,
//! and the proofs of the callers use what `ensures` says.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::{tempdir, TempDir};

mod support;

/// Each C function writes a line, so that a test sees whether it ran.
const LIBRARY: &str = r#"#include <stdint.h>
#include <stdio.h>

typedef struct { const char *ptr; int64_t len; int64_t cap; } text;

static void ran(const char *name) { printf("C: %s\n", name); fflush(stdout); }

int64_t c_root(int64_t n) {
    ran("root");
    int64_t root = 0;
    while ((root + 1) * (root + 1) <= n) root++;
    return root;
}
int64_t c_wrong(int64_t n) { ran("wrong"); return n - 100; }
int64_t c_count(const char *p, int64_t len, int64_t cap) { ran("count"); return len; }
text c_same(const char *p, int64_t len, int64_t cap) { ran("same"); return (text){p, len, cap}; }
int64_t c_open(const char *p, int64_t len, int64_t cap) { ran("open"); return len == 3 ? 0 : 4096; }
void c_close(int64_t handle) { ran("close"); }
"#;

const WRAPPER: &str = r#"module c;

import std.io;
import std.string;

extern "C" fn c_root(n: Int) -> Int effects { io }
    requires n >= 0
    requires n < 1_000_000
    ensures result >= 0 && result * result <= n;

extern "C" fn c_wrong(n: Int) -> Int effects { io } ensures result >= 0;

extern "C" fn c_count(text: String) -> Int effects { io }
    requires !text.is_empty()
    ensures result == text.len();

extern "C" fn c_same(text: String) -> String effects { io } ensures result == text;

extern "C" fn c_open(name: String) -> Int effects { io } ensures result != 0;

extern "C" fn c_close(handle: Int) -> () effects { io } requires handle != 0;

pub fn root(n: Int) -> Int effects { io } capabilities { io } {
    unsafe { c_root(n) }
}

pub fn wrong(n: Int) -> Int effects { io } capabilities { io } {
    let found = unsafe { c_wrong(n) };
    println_int(found);
    found
}

pub fn count(text: String) -> Int effects { io } capabilities { io } {
    unsafe { c_count(text) }
}

pub fn same(text: String) -> String effects { io } capabilities { io } {
    unsafe { c_same(text) }
}

pub fn open_and_close(name: String) -> () effects { io } capabilities { io } {
    unsafe { c_close(c_open(name)) }
}

pub fn close(handle: Int) -> () effects { io } capabilities { io } {
    unsafe { c_close(handle) }
}

pub fn root_as_value() -> (Fn(Int) -> Int effects { io }) capabilities { io } {
    unsafe { c_root }
}
"#;

const MAIN: &str = r#"module main;

import std.env;
import std.io;
import std.vec;
import c;

async fn later(n: Int) -> Int effects { io } capabilities { io } {
    c.root(n)
}

async fn main() -> Int effects { concurrency, env, io } capabilities { concurrency, env, io } {
    let args = env.args();
    let count = args.len();
    match args[1] {
        "all" => {
            println_int(c.root(17));
            println_int(c.count(f"four{count}"));
            println_str(c.same(f"text {count}"));
            c.open_and_close("data");
            println_int(await later(26));
        },
        "requires" => println_int(c.root(0 - count)),
        "second requires" => println_int(c.root(count * 1_000_000)),
        "ensures" => println_int(c.wrong(count)),
        "text" => println_int(c.count("")),
        "no handle" => c.open_and_close("abc"),
        "closed handle" => c.close(count - 2),
        "async" => println_int(await later(0 - count)),
        _ => {
            let root = c.root_as_value();
            println_int(root(0 - count));
        },
    };
    0
}
"#;

/// The clauses can stop the program themselves, or have a false clause after them.
const STOPPING: &str = r#"module main;

import std.env;
import std.io;
import std.vec;

extern "C" fn c_same_number(n: Int) -> Int effects { io }
    ensures 100 / result >= 0
    ensures result != 0;

extern "C" fn c_index(n: Int) -> Int effects { io }
    ensures [7, 8, 9][result] > 0
    ensures result >= 0 && result < 3;

extern "C" fn c_not_zero(n: Int) -> Int effects { io }
    requires 100 / n >= 0
    requires n != 0;

extern "C" fn c_small(n: Int) -> Int effects { io }
    requires n + 9_223_372_036_854_775_807 < 0
    requires n < 1;

extern "C" fn c_no_promise(n: Int) -> Int effects { io } requires n >= 0;

fn above_zero(n: Int) -> Int effects { io } capabilities { io }
    requires n >= 0
    ensures result > 0
{
    unsafe { c_no_promise(n) }
}

fn main() -> Int effects { env, io } capabilities { env, io } {
    let args = env.args();
    let zero = args.len() - 2;
    let found = unsafe {
        match args[1] {
            "division" => c_same_number(zero),
            "index" => c_index(zero + 5),
            "division before" => c_not_zero(zero),
            "overflow before" => c_small(zero + 5),
            _ => above_zero(zero),
        }
    };
    println_int(found);
    0
}
"#;

const SAME_NUMBER: &str = r#"#include <stdint.h>
#include <stdio.h>

static int64_t same(int64_t n) { printf("C\n"); fflush(stdout); return n; }

int64_t c_same_number(int64_t n) { return same(n); }
int64_t c_index(int64_t n) { return same(n); }
int64_t c_not_zero(int64_t n) { return same(n); }
int64_t c_small(int64_t n) { return same(n); }
int64_t c_no_promise(int64_t n) { return same(n); }
"#;

/// A project with the C library.
fn project() -> TempDir {
    project_of(&[("src/c.liy", WRAPPER), ("src/main.liy", MAIN)], LIBRARY)
}

fn project_of(sources: &[(&str, &str)], library: &str) -> TempDir {
    let folder = tempdir().expect("a folder");
    let write = |file: &str, text: &str| {
        let file = folder.path().join(file);
        fs::create_dir_all(file.parent().expect("a folder")).expect("make the folder");
        fs::write(file, text).expect("write a file");
    };
    write(
        "liyana.toml",
        "[package]\nname = \"clauses\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n\n[native]\nobjects = [\"native/library.o\"]\n",
    );
    for (file, source) in sources {
        write(file, source);
    }
    write("native/library.c", library);
    let clang = Command::new("clang")
        .args(["-c", "native/library.c", "-o", "native/library.o"])
        .current_dir(folder.path())
        .status()
        .expect("run clang");
    assert!(clang.success());
    folder
}

fn aic(folder: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(support::liyana());
    command.args(args).current_dir(folder);
    command
        .env_remove("LIYANA_CHECK_PROOFS")
        .env_remove("AIC_CHECK_PROOFS")
        .env("LIYANA_BACKTRACE", "0");
    command
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn build(folder: &Path, name: &str, options: &[&str], mode: Option<&str>) {
    let mut command = aic(folder, &["build", "src/main.liy", "-o", name]);
    command.args(options);
    if let Some(mode) = mode {
        command.env("LIYANA_CHECK_PROOFS", mode);
    }
    let out = command.output().expect("run aic");
    assert!(out.status.success(), "{}", text(&out.stdout));
}

fn run(folder: &Path, name: &str, case: &str) -> Output {
    Command::new(folder.join(name))
        .arg(case)
        .env("LIYANA_BACKTRACE", "0")
        .output()
        .expect("run the program")
}

/// What stops the program: the case, what it prints before, the clause, and the source at
/// the place of the call.
const STOPS: &[(&str, &str, &str, &str)] = &[
    (
        "requires",
        "",
        "requires failed in c_root, a C function: `n >= 0` is false",
        "c_root(n) }",
    ),
    (
        "second requires",
        "",
        "requires failed in c_root, a C function: `n < 1000000` is false",
        "c_root(n) }",
    ),
    // The line with the result of `c_wrong` is missing: nothing runs after the call.
    (
        "ensures",
        "C: wrong\n",
        "ensures failed in c_wrong, a C function: `result >= 0` is false",
        "c_wrong(n) }",
    ),
    (
        "text",
        "",
        "requires failed in c_count, a C function: ",
        "c_count(text) }",
    ),
    (
        "no handle",
        "C: open\n",
        "ensures failed in c_open, a C function: `result != 0` is false",
        "c_open(name)) }",
    ),
    (
        "closed handle",
        "",
        "requires failed in c_close, a C function: `handle != 0` is false",
        "c_close(handle) }",
    ),
    (
        "async",
        "",
        "requires failed in c_root, a C function: `n >= 0` is false",
        "c_root(n) }",
    ),
];

fn assert_stops(folder: &Path, program: &str) {
    let source = fs::read_to_string(folder.join("src/c.liy")).expect("read the wrapper");
    for (case, printed, clause, call) in STOPS {
        let out = run(folder, program, case);
        let error = text(&out.stderr);
        assert!(!out.status.success(), "{program} {case}");
        assert_eq!(text(&out.stdout), *printed, "{program} {case}: {error}");
        assert!(error.contains(clause), "{program} {case}: {error}");
        let at = source.find(call).expect("the call");
        let line = source[..at].matches('\n').count() + 1;
        let place = format!("src/c.liy:{line}:");
        assert!(error.contains(&place), "{program} {case}, {place} {error}");
    }
}

#[test]
fn a_broken_clause_stops_the_program_at_the_call_in_each_build() {
    let folder = project();
    let folder = folder.path();
    for (name, options) in [("program", &[][..]), ("release", &["--release"][..])] {
        build(folder, name, options, None);
        let out = run(folder, name, "all");
        assert!(out.status.success(), "{name}: {}", text(&out.stderr));
        assert_eq!(
            text(&out.stdout),
            "C: root\n4\nC: count\n5\nC: same\ntext 2\nC: open\nC: close\nC: root\n5\n",
            "{name}"
        );
        assert_stops(folder, name);
        // A call through a function value has the checks too, but no place in the source.
        let out = run(folder, name, "value");
        assert_eq!(text(&out.stdout), "", "{name}");
        let error = text(&out.stderr);
        assert!(
            error.contains("requires failed in c_root, a C function"),
            "{name}: {error}"
        );
    }
}

/// What a clause says is a fact only after its check. The division in `100 / result >= 0` has
/// its own check for 0, also when the clause itself or a later one excludes 0.
#[test]
fn a_clause_is_no_fact_inside_of_its_own_check() {
    let folder = project_of(&[("src/main.liy", STOPPING)], SAME_NUMBER);
    let folder = folder.path();
    for (name, options) in [("program", &[][..]), ("release", &["--release"][..])] {
        build(folder, name, options, None);
        for (case, printed, reason) in [
            ("division", "C\n", "division_by_zero"),
            ("index", "C\n", "index_out_of_bounds"),
            ("division before", "", "division_by_zero"),
            ("overflow before", "", "integer_overflow"),
            // Nothing is known about the result, so the check of the caller stays.
            ("no promise", "C\n", "ensures failed in above_zero"),
        ] {
            let out = run(folder, name, case);
            let error = text(&out.stderr);
            assert_eq!(text(&out.stdout), printed, "{name} {case}: {error}");
            assert!(error.contains(reason), "{name} {case}: {error}");
        }
    }
}

/// With `LIYANA_CHECK_PROOFS=1`, a program says that a proof is wrong when a proved check fails.
/// What `ensures` says about C code is never proved, so the message for it stays the same.
#[test]
fn the_claim_of_c_code_is_no_proof_of_the_compiler() {
    let folder = project();
    build(folder.path(), "program", &[], Some("1"));
    for case in ["ensures", "no handle"] {
        let error = text(&run(folder.path(), "program", case).stderr);
        assert!(
            error.contains("Liyana panic at src/c.liy:"),
            "{case}: {error}"
        );
        assert!(!error.contains("a proof is wrong"), "{case}: {error}");
    }
}

/// The codes and the messages of `liyana check --json` that are no notes.
fn findings(source: &str) -> Vec<String> {
    let folder = tempdir().expect("a folder");
    fs::write(folder.path().join("main.liy"), source).expect("write the program");
    let out = aic(folder.path(), &["check", "--json", "main.liy"]);
    let out = { out }.output().expect("run aic");
    let found: Vec<Value> = serde_json::from_slice(&out.stdout).expect("a list");
    let found = found.iter().filter(|it| it["severity"] != "note");
    found
        .map(|it| {
            let text = |key: &str| it[key].as_str().expect("a text").to_string();
            format!("{} {}", text("code"), text("message"))
        })
        .collect()
}

#[test]
fn check_reads_the_clauses_like_those_of_other_functions() {
    for (clauses, expected) in [
        ("effects { } requires x > 0 ensures result >= x", &[][..]),
        ("effects { } ensures result == old(x) + 1", &[]),
        ("effects { } requires is_small(x)", &[]),
        ("effects { } requires false", &["E4001 requires contract for 'c' is always false"]),
        (
            "effects { } requires x > 5 requires x < 3",
            &["E4001 requires contracts for 'c' are never true together"],
        ),
        (
            "effects { } requires x > 5 ensures x > 2",
            &["E4018 ensures contract for 'c' is true for each result, so it says nothing"],
        ),
        ("effects { } requires x", &["E1200 requires contract must have type Bool"]),
        ("effects { } ensures result", &["E1201 ensures contract must have type Bool"]),
        (
            "effects { io } requires is_shown(x)",
            &["E2002 contracts must be pure; effectful call found"],
        ),
        (
            "effects { } decreases x",
            &["E4011 an `extern` function has no body in Liyana, so it cannot have a `decreases` clause"],
        ),
        (
            "effects { } requires x > 0 capabilities { io }",
            &["E1066 extern function declarations cannot have capabilities or a second effects clause"],
        ),
    ] {
        let source = format!(
            "import std.io;
extern \"C\" fn c(x: Int) -> Int {clauses};
fn is_small(x: Int) -> Bool {{ x < 100 }}
fn is_shown(x: Int) -> Bool effects {{ io }} capabilities {{ io }} {{ println_int(x); true }}
fn main() -> Int {{ 0 }}
"
        );
        assert_eq!(findings(&source), expected, "{clauses}");
    }
}

#[test]
fn a_call_that_always_breaks_a_clause_is_an_error() {
    let source = "extern \"C\" fn c(x: Int) -> Int effects { } requires x > 0;
fn main() -> Int { unsafe { c(0) } }
";
    let expected = "E4006 'c' requires `x > 0`, but `x` is `0` here";
    assert_eq!(findings(source), [expected]);
}

const FACTS: &str = r#"extern "C" fn labs(x: Int) -> Int effects { } requires x > -100 ensures result >= 0;
extern "C" fn plain(x: Int) -> Int effects { };
extern "C" fn no_promise(x: Int) -> Int effects { } requires x > 0;

fn known(x: Int) -> Int requires x > 0 { 100 / (unsafe { labs(x) } + 1) }
fn unknown(x: Int) -> Int { 100 / unsafe { plain(x) } }
fn still_unknown(x: Int) -> Int requires x > 0 { 100 / unsafe { no_promise(x) } }
fn unknown_result(x: Int) -> Int requires x > 0 ensures result > 0 { unsafe { no_promise(x) } }
fn after(x: Int) -> Int ensures result > -100 { let _ = unsafe { labs(x) }; x }

fn main() -> Int { 0 }
"#;

/// `ensures` of the C function is a fact for the callers. The clause itself stays open in the
/// list, because the program can stop there. Without such a clause, nothing is known about the
/// result, also when the function has a `requires` clause and so a body with a check.
#[test]
fn the_proofs_of_a_caller_use_the_claim_and_the_claim_stays_open() {
    let folder = tempdir().expect("a folder");
    fs::write(folder.path().join("main.liy"), FACTS).expect("write the program");
    let out = aic(
        folder.path(),
        &["check", "--show-checks=all", "--json", "main.liy"],
    )
    .output();
    let report: Value = serde_json::from_slice(&out.expect("run aic").stdout).expect("a report");
    let functions = report["programs"][0]["functions"]
        .as_array()
        .expect("the functions");
    let places = functions.iter().flat_map(|function| {
        let places = function["places"].as_array().expect("the places");
        places.iter().map(|place| {
            let text = |of: &Value| of.as_str().expect("a text").to_string();
            let key = text(&function["key"]);
            format!("{key} {} {}", text(&place["kind"]), text(&place["answer"]))
        })
    });
    let places: Vec<_> = places.filter(|it| !it.contains("overflow")).collect();
    assert_eq!(
        places,
        [
            "labs ensures open",
            "known division proved",
            "known requires proved",
            "unknown division open",
            "still_unknown division open",
            "still_unknown requires proved",
            "unknown_result ensures open",
            "unknown_result requires proved",
            "after ensures proved",
            "after requires open",
        ]
    );
}

/// `liyana check` runs functions without effects (#586). It must not run C code, but it sees that
/// a call breaks a clause.
#[test]
fn a_run_in_check_does_not_call_c_code() {
    let folder = tempdir().expect("a folder");
    let source = "extern \"C\" fn puts(text: String) -> Int32 effects { };
extern \"C\" fn labs(x: Int) -> Int effects { } requires x < 100;
fn prints(x: Int) -> Int { let _ = unsafe { puts(\"C CODE RAN\") }; 10 / x }
fn calls(x: Int) -> Int { unsafe { labs(x) } }
fn main() -> Int { 0 }
";
    fs::write(folder.path().join("main.liy"), source).expect("write the program");
    let out = aic(folder.path(), &["check", "--show-panics", "main.liy"]).output();
    let out = out.expect("run aic");
    let out = text(&out.stdout) + &text(&out.stderr);
    assert!(!out.contains("C CODE RAN"), "{out}");
    assert!(out.contains("'prints' did not run"), "{out}");
    assert!(out.contains("'calls' stops in"), "{out}");
    assert!(
        out.contains("'labs' requires `x < 100`, which is false here"),
        "{out}"
    );
}

#[test]
fn a_changed_clause_is_in_the_semantic_diff() {
    let folder = tempdir().expect("a folder");
    let write = |file: &str, clauses: &str| {
        let source = format!(
            "extern \"C\" fn labs(x: Int) -> Int effects {{ }}{clauses};\nfn main() -> Int {{ 0 }}\n"
        );
        fs::write(folder.path().join(file), source).expect("write a version");
    };
    write("none.liy", "");
    write("one.liy", " requires x > -9 ensures result >= 0");
    write("two.liy", " requires x > -5 ensures result >= 0");
    let changes = |old: &str, new: &str| {
        let out = aic(folder.path(), &["diff", "--semantic", old, new]).output();
        let report: Value = serde_json::from_slice(&out.expect("run aic").stdout).expect("JSON");
        let changes = report["changes"].as_array().expect("the changes").iter();
        let changes = changes.map(|it| {
            format!(
                "{} {}",
                it["kind"].as_str().expect("a kind"),
                it["breaking"]
            )
        });
        changes.collect::<Vec<_>>()
    };
    let added = ["requires_changed true", "ensures_changed false"];
    assert_eq!(changes("none.liy", "one.liy"), added);
    assert_eq!(changes("one.liy", "two.liy"), ["requires_changed true"]);
    assert!(changes("two.liy", "two.liy").is_empty());
}

#[test]
fn the_formatter_keeps_the_clauses() {
    let folder = tempdir().expect("a folder");
    let file = folder.path().join("main.liy");
    let source = "extern \"C\" fn c(x: Int) -> Int effects { } requires x > 0 && x < 9 requires x != 5 ensures result == old(x);
fn main() -> Int { 0 }
";
    fs::write(&file, source).expect("write the program");
    let format = || {
        let out = aic(folder.path(), &["fmt", "main.liy"])
            .output()
            .expect("run aic");
        assert!(out.status.success(), "{}", text(&out.stderr));
        fs::read_to_string(&file).expect("read the program")
    };
    let first = format();
    let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    for clause in ["requires x != 5", "ensures result == old(x);"] {
        assert!(words(&first).contains(clause), "{first}");
    }
    assert_eq!(format(), first);
}

/// The type of a function value does not say that a call of it is unsafe, so the program needs
/// `unsafe` where it makes the value.
#[test]
fn an_unsafe_function_is_a_value_only_in_unsafe() {
    let source = |a: &str, b: &str| {
        format!(
            "extern \"C\" fn c(x: Int) -> Int effects {{ }};
unsafe fn raw(x: Int) -> Int {{ x }}
unsafe fn inner() -> Int {{ let f = raw; f(1) }}
fn apply(f: Fn(Int) -> Int) -> Int {{ f(1) }}
fn main() -> Int {{ let f = {a}; apply({b}) + f(2) }}
"
        )
    };
    assert_eq!(
        findings(&source("c", "raw")),
        [
            "E2122 use of extern \"C\" function 'c' as a value requires an explicit unsafe boundary",
            "E2122 use of unsafe function 'raw' as a value requires an explicit unsafe boundary",
        ]
    );
    let allowed = source("unsafe { c }", "|x: Int| -> Int { unsafe { raw(x) } }");
    assert!(findings(&allowed).is_empty());
}
