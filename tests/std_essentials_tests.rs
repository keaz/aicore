//! `std.rand` secure functions, `std.testing` and `std.args` (REL-T7), and
//! the compiler fixes they needed: trait-bound methods in files with a
//! `module` line, `Char` method receivers, `Ok(())` payloads, resources moved
//! into returned structs, and panic locations inside std.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::tempdir;

mod support;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn aic(cwd: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(support::aic());
    command
        .args(args)
        .current_dir(cwd)
        .env("AIC_STD_ROOT", repo_root().join("std"))
        .env("AIC_BACKTRACE", "0");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("run aic")
}

/// Runs `source` with `aic run`, passing `args` to the program.
fn run(source: &str, args: &[&str], envs: &[(&str, &str)]) -> (bool, String, String) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    fs::write(&file, source).expect("write program");
    let file = file.to_string_lossy().to_string();
    let check = aic(dir.path(), &["check", &file], envs);
    assert!(
        check.status.success(),
        "aic check failed:\n{}{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let mut run_args = vec!["run", file.as_str()];
    if !args.is_empty() {
        run_args.push("--");
        run_args.extend_from_slice(args);
    }
    let output = aic(dir.path(), &run_args, envs);
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n"),
    )
}

fn run_ok(source: &str, args: &[&str]) -> String {
    let (ok, stdout, stderr) = run(source, args, &[]);
    assert!(ok, "program failed\nstdout:\n{stdout}\nstderr:\n{stderr}");
    stdout
}

/// The panic report of a program that is expected to fail.
fn run_panics(source: &str) -> String {
    let (ok, stdout, stderr) = run(source, &[], &[]);
    assert!(!ok, "program passed but should panic\nstdout:\n{stdout}");
    stderr
}

const SECURE_RAND: &str = r#"
import std.io;
import std.rand;
import std.bytes;
import std.crypto;

fn code(err: RandError) -> String {
    match err {
        InvalidInput => "invalid",
        Unavailable => "unavailable",
        Internal => "internal",
    }
}

fn bytes_len(count: Int) -> String effects { rand } capabilities { rand } {
    match secure_bytes(count) {
        Ok(data) => f"{bytes.byte_len(data)}",
        Err(err) => code(err),
    }
}

fn in_range(lo: Int, hi: Int) -> String effects { rand } capabilities { rand } {
    match secure_range(lo, hi) {
        Ok(value) => if value >= lo && value < hi { "in" } else { f"out {value}" },
        Err(err) => code(err),
    }
}

fn main() -> Int effects { io, rand } capabilities { io, rand } {
    print_str(f"bytes {bytes_len(32)} {bytes_len(0)} {bytes_len(-1)}\n");
    let first = match secure_bytes(32) { Ok(data) => crypto.hex_encode(data), Err(_) => "" };
    let second = match secure_bytes(32) { Ok(data) => crypto.hex_encode(data), Err(_) => "" };
    let distinct = if first != second && first != "" { "distinct" } else { "same" };
    print_str(f"draws {distinct}\n");
    let mut all_in = true;
    let mut seen_low = false;
    let mut seen_high = false;
    let mut round = 0;
    while round < 400 {
        match secure_range(-2, 2) {
            Ok(value) => {
                if value < -2 || value >= 2 { all_in = false; }
                if value == -2 { seen_low = true; }
                if value == 1 { seen_high = true; }
            },
            Err(_) => { all_in = false; },
        };
        round = round + 1;
    }
    print_str(f"range {all_in} {seen_low} {seen_high}\n");
    print_str(f"bounds {in_range(5, 6)} {in_range(5, 5)} {in_range(7, 3)} {in_range(-9223372036854775807 - 1, 9223372036854775807)}\n");
    let single = match secure_range(-3, -2) { Ok(value) => value, Err(_) => 0 };
    print_str(f"single {single}\n");
    let a = match secure_int() { Ok(value) => value, Err(_) => 0 };
    let b = match secure_int() { Ok(value) => value, Err(_) => 0 };
    print_str(f"ints {a != b}\n");
    print_str(f"crypto {bytes.byte_len(crypto.random_bytes(16))}\n");
    0
}
"#;

#[test]
fn secure_rand_reads_the_os_generator() {
    let stdout = run_ok(SECURE_RAND, &[]);
    assert_eq!(
        stdout,
        "bytes 32 0 invalid\n\
         draws distinct\n\
         range true true true\n\
         bounds in invalid invalid in\n\
         single -3\n\
         ints true\n\
         crypto 16\n"
    );
}

#[test]
fn secure_rand_is_not_affected_by_test_seeds() {
    let source = r#"
import std.io;
import std.rand;

fn main() -> Int effects { io, rand } capabilities { io, rand } {
    let secure = match secure_int() { Ok(value) => value, Err(_) => 0 };
    print_str(f"{random_int()} {secure}\n");
    0
}
"#;
    let envs = [("AIC_TEST_SEED", "7"), ("AIC_TEST_MODE", "1")];
    let (ok_a, first, err_a) = run(source, &[], &envs);
    let (ok_b, second, err_b) = run(source, &[], &envs);
    assert!(ok_a && ok_b, "{err_a}{err_b}");
    let first: Vec<&str> = first.split_whitespace().collect();
    let second: Vec<&str> = second.split_whitespace().collect();
    assert_eq!(first[0], second[0], "the seeded PRNG repeats");
    assert_ne!(first[1], second[1], "the secure generator ignores the seed");
}

#[test]
fn testing_assertions_pass_silently() {
    let source = r#"
import std.io;
import std.testing;

fn main() -> Int effects { io, panic } capabilities { io } {
    assert(1 < 2);
    assert_msg(true, "unused");
    assert_eq(1 + 2, 3);
    assert_eq("abc", "abc");
    assert_eq('x', 'x');
    assert_eq(2.5, 2.5);
    assert_eq(true, true);
    let small: UInt8 = 200;
    assert_eq(small, small);
    assert_ne(1, 2);
    assert_ne_msg("a", "b", "unused");
    assert_eq_msg(4, 4, "unused");
    print_str("done\n");
    0
}
"#;
    assert_eq!(run_ok(source, &[]), "done\n");
}

fn failing(body: &str) -> String {
    let source = format!(
        "import std.testing;\n\nfn main() -> Int effects {{ panic }} {{\n    {body}\n    0\n}}\n"
    );
    run_panics(&source)
}

#[test]
fn testing_failures_print_structured_reports() {
    let cases = [
        (
            "assert_eq(1 + 2, 4);",
            "AICore panic at main.aic:4:5: assertion failed: assert_eq\n  left: 3\n  right: 4\n",
        ),
        (
            r#"assert_eq_msg("a\"b\nc\\d", "it's", "names differ");"#,
            "AICore panic at main.aic:4:5: assertion failed: assert_eq\n  left: \"a\\\"b\\nc\\\\d\"\n  right: \"it's\"\n  message: names differ\n",
        ),
        (
            r"assert_eq('a', '\n');",
            "AICore panic at main.aic:4:5: assertion failed: assert_eq\n  left: 'a'\n  right: '\\n'\n",
        ),
        (
            "assert_eq(1.5, 2.25);",
            "AICore panic at main.aic:4:5: assertion failed: assert_eq\n  left: 1.5\n  right: 2.25\n",
        ),
        (
            r#"assert_ne_msg(7, 7, "ids must differ\nsecond line");"#,
            "AICore panic at main.aic:4:5: assertion failed: assert_ne\n  left: 7\n  right: 7\n  message: ids must differ\\nsecond line\n",
        ),
        (
            "assert(false);",
            "AICore panic at main.aic:4:5: assertion failed: assert\n",
        ),
        (
            r#"assert_msg(1 > 2, "one is not above two");"#,
            "AICore panic at main.aic:4:5: assertion failed: assert\n  message: one is not above two\n",
        ),
        (
            r#"fail("unreachable branch");"#,
            "AICore panic at main.aic:4:5: assertion failed: fail\n  message: unreachable branch\n",
        ),
    ];
    for (body, expected) in cases {
        let stderr = failing(body);
        assert!(
            stderr.starts_with(expected),
            "body: {body}\nexpected prefix:\n{expected}\nstderr:\n{stderr}"
        );
    }
}

#[test]
fn testing_rejects_types_without_equality() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    fs::write(
        &file,
        "import std.testing;\n\nstruct P { x: Int }\n\nfn main() -> Int effects { panic } {\n    assert_eq(P { x: 1 }, P { x: 1 });\n    0\n}\n",
    )
    .expect("write");
    let output = aic(dir.path(), &["check", &file.to_string_lossy()], &[]);
    assert!(!output.status.success());
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(text.contains("AssertValue"), "{text}");
}

#[test]
fn attribute_tests_use_std_testing_reports() {
    let dir = tempdir().expect("tempdir");
    fs::write(
        dir.path().join("sums.aic"),
        r#"import std.testing;

fn add(a: Int, b: Int) -> Int {
    a + b
}

#[test]
fn adds_small_numbers() -> () {
    assert_eq(add(1, 2), 3);
    assert_ne_msg(add(1, 1), 3, "one plus one");
}

#[test]
fn reports_mismatch() -> () {
    assert_eq_msg(add(2, 2), 5, "deliberate failure");
}

#[test]
#[should_panic]
fn fail_panics() -> () {
    fail("expected");
}
"#,
    )
    .expect("write tests");
    let output = aic(dir.path(), &["test", ".", "--json"], &[]);
    assert!(!output.status.success(), "one test fails on purpose");
    let report: Value = serde_json::from_slice(&output.stdout).expect("json report");
    assert_eq!(report["total"], 3);
    assert_eq!(report["failed"], 1);
    let cases = report["cases"].as_array().expect("cases");
    let failed = cases
        .iter()
        .find(|case| case["passed"] == false)
        .expect("failed case");
    assert!(failed["file"]
        .as_str()
        .unwrap()
        .ends_with("::reports_mismatch"));
    assert_eq!(
        failed["assertion"],
        serde_json::json!({
            "assertion": "assert_eq",
            "left": "4",
            "right": "5",
            "message": "deliberate failure"
        })
    );
    for case in cases.iter().filter(|case| case["passed"] == true) {
        assert!(case.get("assertion").is_none(), "{case}");
    }
}

const ARGS_PROGRAM: &str = r#"
import std.io;
import std.args;
import std.string;
import std.vec;

fn options() -> ArgParser {
    let p = parser("greet", "Print a greeting.");
    let p = flag_bool(p, "loud", "l", "Print in upper case");
    let p = flag_int(p, "times", "n", "How often to greet", 1);
    let p = flag_string(p, "sep", "", "Separator", ", ");
    let p = required_string(p, "lang", "", "Language code");
    let p = positional(p, "name", "Who to greet");
    rest(p, "extra", "More names")
}

fn kind_name(kind: ArgsErrorKind) -> String {
    match kind {
        HelpRequested => "HelpRequested",
        UnknownFlag => "UnknownFlag",
        MissingValue => "MissingValue",
        InvalidValue => "InvalidValue",
        MissingRequired => "MissingRequired",
        UnexpectedArgument => "UnexpectedArgument",
        InvalidDeclaration => "InvalidDeclaration",
        UndeclaredName => "UndeclaredName",
        WrongKind => "WrongKind",
    }
}

fn show(argv: Vec[String]) -> () effects { io } capabilities { io } {
    match parse(options(), argv) {
        Ok(a) => {
            let loud = match get_bool(a, "loud") { Ok(v) => f"{v}", Err(e) => kind_name(e.kind) };
            let times = match get_int(a, "times") { Ok(v) => f"{v}", Err(e) => kind_name(e.kind) };
            let sep = match get_string(a, "sep") { Ok(v) => v, Err(e) => kind_name(e.kind) };
            let lang = match get_string(a, "lang") { Ok(v) => v, Err(e) => kind_name(e.kind) };
            let name = match get_positional(a, "name") { Ok(v) => v, Err(e) => kind_name(e.kind) };
            let extra = string.join(rest_values(a), "+");
            let wrong = match get_int(a, "loud") { Ok(_) => "no", Err(e) => e.message };
            let missing = match get_bool(a, "nope") { Ok(_) => "no", Err(e) => kind_name(e.kind) };
            let given = is_given(a, "times");
            print_str(f"ok loud={loud} times={times} sep=[{sep}] lang={lang} name={name} extra={extra} given={given} | {wrong} | {missing}\n");
        },
        Err(e) => print_str(f"err {kind_name(e.kind)} name={e.name} value={e.value}: {e.message}\n"),
    }
}

fn with(base: Vec[String], items: Vec[String]) -> Vec[String] {
    vec.append(base, items)
}

fn main() -> Int effects { io } capabilities { io } {
    let base = vec.push(vec.vec_of("--lang=en"), "Ann");
    show(base);
    show(with(base, vec.push(vec.push(vec.push(vec.push(vec.vec_of("-l"), "--times"), "-3"), "Bob"), "Cy")));
    show(with(base, vec.push(vec.push(vec.vec_of("-n=4"), "--sep"), " / ")));
    show(with(base, vec.push(vec.push(vec.vec_of("--"), "--loud"), "-x")));
    show(with(base, vec.vec_of("--loud=false")));
    show(with(base, vec.vec_of("-")));
    show(with(base, vec.vec_of("--loud=maybe")));
    show(with(base, vec.vec_of("--times=abc")));
    show(with(base, vec.vec_of("--times")));
    show(with(base, vec.vec_of("--bogus")));
    show(with(base, vec.vec_of("-lx")));
    show(vec.vec_of("Ann"));
    show(vec.vec_of("--lang=en"));
    show(with(base, vec.vec_of("-h")));
    let tool = parser("tool", "");
    match parse(tool, vec.vec_of("stray")) {
        Ok(_) => print_str("tool ok\n"),
        Err(e) => print_str(error_text(tool, e)),
    };
    0
}
"#;

#[test]
fn args_parse_flags_positionals_and_errors() {
    let stdout = run_ok(ARGS_PROGRAM, &[]);
    let expected = "\
ok loud=false times=1 sep=[, ] lang=en name=Ann extra= given=false | --loud is a Bool flag, not Int | UndeclaredName
ok loud=true times=-3 sep=[, ] lang=en name=Ann extra=Bob+Cy given=true | --loud is a Bool flag, not Int | UndeclaredName
ok loud=false times=4 sep=[ / ] lang=en name=Ann extra= given=true | --loud is a Bool flag, not Int | UndeclaredName
ok loud=false times=1 sep=[, ] lang=en name=Ann extra=--loud+-x given=false | --loud is a Bool flag, not Int | UndeclaredName
ok loud=false times=1 sep=[, ] lang=en name=Ann extra= given=false | --loud is a Bool flag, not Int | UndeclaredName
ok loud=false times=1 sep=[, ] lang=en name=Ann extra=- given=false | --loud is a Bool flag, not Int | UndeclaredName
err InvalidValue name=loud value=maybe: --loud expects true or false, found 'maybe'
err InvalidValue name=times value=abc: --times expects an integer, found 'abc'
err MissingValue name=times value=: --times needs a value
err UnknownFlag name=--bogus value=: unknown flag '--bogus'
err UnknownFlag name=-lx value=: unknown flag '-lx'
err MissingRequired name=lang value=: missing required flag --lang
err MissingRequired name=name value=: missing argument <name>
err HelpRequested name=help value=: help requested
error: unexpected argument 'stray'
usage: tool [options]
run 'tool --help' for more information
";
    assert_eq!(stdout, expected);
}

#[test]
fn args_help_text_and_declaration_errors() {
    let source = r#"
import std.io;
import std.args;
import std.vec;

fn declared(p: ArgParser) -> String {
    match parse(p, vec.new_vec()) {
        Ok(_) => "ok",
        Err(e) => e.message,
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let p = parser("greet", "Print a greeting.");
    let p = flag_bool(p, "loud", "l", "Print in upper case");
    let p = flag_int(p, "times", "n", "How often to greet", 1);
    let p = flag_string(p, "sep", "", "Separator", ", ");
    let p = flag_string(p, "prefix", "", "Line prefix", "");
    let p = required_int(p, "port", "p", "Port to use");
    let p = positional(p, "name", "Who to greet");
    let p = rest(p, "extra", "More names");
    print_str(help_text(p));
    print_str(error_text(p, ArgsError { kind: HelpRequested, name: "help", value: "", message: "help requested" }));
    print_str(declared(flag_bool(parser("x", ""), "help", "", "")) + "\n");
    print_str(declared(flag_bool(parser("x", ""), "verbose", "h", "")) + "\n");
    print_str(declared(flag_bool(parser("x", ""), "", "", "")) + "\n");
    print_str(declared(flag_bool(parser("x", ""), "a", "ab", "")) + "\n");
    print_str(declared(flag_bool(flag_bool(parser("x", ""), "a", "q", ""), "b", "q", "")) + "\n");
    print_str(declared(flag_bool(flag_int(parser("x", ""), "a", "", "", 0), "a", "", "")) + "\n");
    print_str(declared(positional(flag_bool(parser("x", ""), "a", "", ""), "a", "")) + "\n");
    print_str(declared(rest(positional(parser("x", ""), "a", ""), "a", "")) + "\n");
    0
}
"#;
    let help = "\
usage: greet [options] <name> [extra...]

Print a greeting.

arguments:
  <name>                 Who to greet
  [extra...]             More names

options:
  -l, --loud             Print in upper case
  -n, --times <int>      How often to greet (default: 1)
      --sep <string>     Separator (default: \", \")
      --prefix <string>  Line prefix
  -p, --port <int>       Port to use (required)
  -h, --help             Print this help
";
    let stdout = run_ok(source, &[]);
    let declarations = "\
the flag name 'help' is reserved for --help
the short name 'h' is reserved for -h
flag name '' must be non-empty and written without dashes
short name 'ab' of --a must be one character
the short name 'q' is declared twice
the name 'a' is declared twice
the name 'a' is declared twice
the name 'a' is declared twice
";
    assert_eq!(stdout, format!("{help}{help}{declarations}"));
}

#[test]
fn args_parse_env_reads_the_program_arguments() {
    let source = r#"
import std.io;
import std.args;

fn main() -> Int effects { io, env } capabilities { io, env } {
    let p = flag_int(parser("count", ""), "times", "n", "Repeat count", 1);
    let p = positional(p, "word", "Word to repeat");
    match parse_env(p) {
        Ok(a) => {
            let times = match get_int(a, "times") { Ok(v) => v, Err(_) => 0 };
            let word = match get_positional(a, "word") { Ok(v) => v, Err(_) => "" };
            print_str(f"{word} x{times}\n");
            0
        },
        Err(e) => {
            print_str(error_text(p, e));
            2
        },
    }
}
"#;
    assert_eq!(run_ok(source, &["-n", "3", "hey"]), "hey x3\n");
    let (ok, stdout, _) = run(source, &["--times"], &[]);
    assert!(!ok);
    assert!(
        stdout.starts_with("error: --times needs a value\n"),
        "{stdout}"
    );
}

#[test]
fn trait_bound_methods_resolve_in_files_with_a_module_line() {
    let source = r#"module demo.show;

import std.io;
import std.string;

trait Show[T] {
    fn show(self: T) -> String;
}

impl Show[Int] {
    fn show(self: Int) -> String {
        int_to_string(self)
    }
}

impl Show[Char] {
    fn show(self: Char) -> String {
        f"{self}"
    }
}

fn describe[T: Show](v: T) -> String {
    v.show()
}

fn main() -> Int effects { io } capabilities { io } {
    print_str(describe(5) + describe('x') + "\n");
    0
}
"#;
    assert_eq!(run_ok(source, &[]), "5x\n");
}

#[test]
fn unit_payloads_and_resources_in_returned_structs() {
    let source = r#"
import std.io;
import std.map;

struct Holder {
    m: Map[String, String],
}

fn check(x: Int) -> Result[(), Int] {
    if x > 0 {
        return Err(x);
    }
    Ok(())
}

fn in_struct() -> Holder {
    let mut m: Map[String, String] = map.new_map();
    m = map.insert(m, "a", "1");
    Holder { m: m }
}

fn in_result() -> Result[Holder, Int] {
    let mut m: Map[String, String] = map.new_map();
    m = map.insert(m, "a", "1");
    m = map.insert(m, "b", "2");
    Ok(Holder { m: m })
}

fn early(flag: Bool) -> Result[Holder, Int] {
    let mut m: Map[String, String] = map.new_map();
    m = map.insert(m, "c", "3");
    if flag {
        return Ok(Holder { m: m });
    }
    Err(0)
}

fn main() -> Int effects { io } capabilities { io } {
    let ok = match check(0) { Ok(_) => "ok", Err(_) => "err" };
    let err = match check(4) { Ok(_) => 0, Err(v) => v };
    let a = map.size(in_struct().m);
    let b = match in_result() { Ok(h) => map.size(h.m), Err(_) => -1 };
    let c = match early(true) { Ok(h) => map.size(h.m), Err(_) => -1 };
    print_str(f"{ok} {err} {a} {b} {c}\n");
    0
}
"#;
    assert_eq!(run_ok(source, &[]), "ok 4 1 2 1\n");
}

#[test]
fn a_panic_inside_std_has_no_place() {
    let source =
        "import std.string;\n\nfn main() -> Int {\n    string.repeat(\"ab\", 0 - 1).byte_length()\n}\n";
    let in_std = run_panics(source);
    assert!(in_std.starts_with("AICore panic: "), "{in_std}");
    let source =
        "import std.io;\n\nfn main() -> Int effects { panic } {\n    panic(\"here\");\n    0\n}\n";
    let in_entry = run_panics(source);
    assert!(
        in_entry.starts_with("AICore panic at main.aic:4:11: here"),
        "{in_entry}"
    );
}

/// A `String` can have a NUL character, and a text does not end there.
#[test]
fn string_functions_keep_the_text_after_a_nul_character() {
    let source = r#"
import std.bytes;
import std.io;
import std.string;
import std.vec;

fn show(label: String, text: String) -> () effects { io } capabilities { io } {
    let visible = replace(text, "\0", "0");
    let length = byte_length(text);
    println_str(f"{label} {length} {visible}");
}

fn main() -> Int effects { io } capabilities { io } {
    let text = " a\0b ";
    show("format", f"<{text}>");
    show("trim", trim(text));
    show("start", trim_start(text));
    show("end", trim_end(text));
    show("upper", to_upper(text));
    show("lower", to_lower(text));
    show("replace", replace(text, "b", "c\0"));
    show("same", replace(text, "x", "y"));
    show("empty", replace(text, "", "y"));
    show("repeat", repeat(text, 2));
    show("substring", substring(text, 1, 4));
    show("bytes", bytes.byte_substring(text, 1, 4));
    show("join", join([text, "c"], "\0"));
    match char_at(text, 2) { Some(one) => show("char_at", one), None => () };
    match char_at(text, 3) { Some(one) => show("char_at", one), None => () };
    0
}
"#;
    assert_eq!(
        run_ok(source, &[]).lines().collect::<Vec<_>>(),
        [
            "format 7 < a0b >",
            "trim 3 a0b",
            "start 4 a0b ",
            "end 4  a0b",
            "upper 5  A0B ",
            "lower 5  a0b ",
            "replace 6  a0c0 ",
            "same 5  a0b ",
            "empty 5  a0b ",
            "repeat 10  a0b  a0b ",
            "substring 3 a0b",
            "bytes 3 a0b",
            "join 7  a0b 0c",
            "char_at 1 0",
            "char_at 1 b",
        ]
    );
}
