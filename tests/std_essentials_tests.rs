//! `std.rand` secure functions and `std.testing` (REL-T7), and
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
    let mut command = Command::new(support::liyana());
    command
        .args(args)
        .current_dir(cwd)
        .env("LIYANA_STD_ROOT", repo_root().join("std"))
        .env("LIYANA_BACKTRACE", "0");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("run aic")
}

/// Runs `source` with `liyana run`, passing `args` to the program.
fn run(source: &str, args: &[&str], envs: &[(&str, &str)]) -> (bool, String, String) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    fs::write(&file, source).expect("write program");
    let file = file.to_string_lossy().to_string();
    let check = aic(dir.path(), &["check", &file], envs);
    assert!(
        check.status.success(),
        "liyana check failed:\n{}{}",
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
    let envs = [("LIYANA_TEST_SEED", "7"), ("LIYANA_TEST_MODE", "1")];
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
            "Liyana panic at main.liy:4:5: assertion failed: assert_eq\n  left: 3\n  right: 4\n",
        ),
        (
            r#"assert_eq_msg("a\"b\nc\\d", "it's", "names differ");"#,
            "Liyana panic at main.liy:4:5: assertion failed: assert_eq\n  left: \"a\\\"b\\nc\\\\d\"\n  right: \"it's\"\n  message: names differ\n",
        ),
        (
            r"assert_eq('a', '\n');",
            "Liyana panic at main.liy:4:5: assertion failed: assert_eq\n  left: 'a'\n  right: '\\n'\n",
        ),
        (
            "assert_eq(1.5, 2.25);",
            "Liyana panic at main.liy:4:5: assertion failed: assert_eq\n  left: 1.5\n  right: 2.25\n",
        ),
        (
            r#"assert_ne_msg(7, 7, "ids must differ\nsecond line");"#,
            "Liyana panic at main.liy:4:5: assertion failed: assert_ne\n  left: 7\n  right: 7\n  message: ids must differ\\nsecond line\n",
        ),
        (
            "assert(false);",
            "Liyana panic at main.liy:4:5: assertion failed: assert\n",
        ),
        (
            r#"assert_msg(1 > 2, "one is not above two");"#,
            "Liyana panic at main.liy:4:5: assertion failed: assert\n  message: one is not above two\n",
        ),
        (
            r#"fail("unreachable branch");"#,
            "Liyana panic at main.liy:4:5: assertion failed: fail\n  message: unreachable branch\n",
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
    let file = dir.path().join("main.liy");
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
        dir.path().join("sums.liy"),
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
        "import std.string;\n\nfn main() -> Int {\n    string.repeat(\"ab\", 9223372036854775807).byte_length()\n}\n";
    let in_std = run_panics(source);
    assert!(in_std.starts_with("Liyana panic: "), "{in_std}");
    let source =
        "import std.io;\n\nfn main() -> Int effects { panic } {\n    panic(\"here\");\n    0\n}\n";
    let in_entry = run_panics(source);
    assert!(
        in_entry.starts_with("Liyana panic at main.liy:4:11: here"),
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

/// `substring` and `char_at` read a text eight bytes at a time where they can, and only
/// as far as they have to.
#[test]
fn parts_of_a_text_count_characters_of_every_width() {
    let source = r#"
import std.io;
import std.string;
import std.vec;

fn joined(all: Vec[String], start: Int, end: Int) -> String {
    let mut out = "";
    for i in 0..all.len {
        if i >= start && i < end { out = out + all[i]; };
    };
    out
}

fn wrong_parts(all: Vec[String]) -> Int {
    let text = string.join(all, "");
    let mut wrong = 0;
    for start in -2..all.len + 3 {
        for end in -2..all.len + 3 {
            if string.substring(text, start, end) != joined(all, start, end) { wrong += 1; };
        };
        let one = string.char_at(text, start).unwrap_or("none");
        let expected = if start >= 0 && start < all.len { all[start] } else { "none" };
        if one != expected { wrong += 1; };
    };
    wrong
}

fn letters(n: Int) -> Vec[String] {
    let mut out: Vec[String] = [];
    for i in 0..n { out = out.push(string.substring("abcdefghijklmnopqrstuvwxyz", i, i + 1)); };
    out
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(wrong_parts([]));
    print_int(wrong_parts(letters(8)));
    print_int(wrong_parts(letters(26)));
    for at in 0..18 {
        let mut mixed = letters(18);
        mixed[at] = "é";
        mixed[(at + 5) % 18] = "€";
        mixed[(at + 11) % 18] = "😀";
        print_int(wrong_parts(mixed));
    };
    0
}
"#;
    let printed: String = run_ok(source, &[]).lines().collect();
    assert_eq!(printed, "0".repeat(21));
}

/// Each function cuts a text into the same characters as `char.chars`, also when some of its
/// bytes belong to none: the start of a character, an overlong form, a surrogate, a number
/// above the last character, and the other bytes that UTF-8 does not have.
#[test]
fn every_function_sees_the_same_characters_in_broken_text() {
    let source = r#"import std.bytes;
import std.char;
import std.io;
import std.range;
import std.string;
import std.vec;

fn data(values: Vec[UInt8]) -> String effects { panic } {
    let Ok(made) = bytes.from_byte_values(values) else { panic("no bytes") };
    made.data
}

fn lossy(text: String) -> String {
    string.bytes_to_string_lossy(Bytes { data: text })
}

fn alone(c: Char) -> String {
    char.from_chars([c])
}

// How often a function sees other characters than `char.chars`.
fn differences(text: String, count: Int) -> Int {
    let all = char.chars(text);
    let mut wrong = 0;
    if all.len() != count || string.char_count(text) != count { wrong += 1; };
    if lossy(text) != char.from_chars(all) { wrong += 1; };
    for i in 0..string.char_count(text) {
        if text[i] != alone(all[i]) { wrong += 1; };
        if string.char_at(text, i) != Some(alone(all[i])) { wrong += 1; };
        for j in i..count + 1 {
            let part = string.substring(text, i, j);
            if char.chars(part) != vec.slice(all, i, j) { wrong += 1; };
            if string.substring(text, 0, i) + part + string.substring(text, j, count) != text {
                wrong += 1;
            };
            if text[i..j] != part || range.slice_string_by(text, i..j) != Some(part) { wrong += 1; };
        };
    };
    if string.char_at(text, -1).is_some() || string.char_at(text, count).is_some() { wrong += 1; };
    if string.substring(text, -5, count + 5) != text { wrong += 1; };
    if range.slice_string(text, 0, Some(count + 1), false).is_some() { wrong += 1; };
    if lossy(string.to_upper(text)) != string.to_upper(lossy(text)) { wrong += 1; };
    if lossy(string.to_lower(text)) != string.to_lower(lossy(text)) { wrong += 1; };
    if string.trim(f"\u{a0} {text}\u{2003}\n") != text { wrong += 1; };
    wrong
}

fn main() -> Int effects { io, panic } capabilities { io } {
    // Each byte of these is a character of its own.
    let broken = [
        data([0xC3]),
        data([0xE2, 0x82]),
        data([0xF0, 0x9F, 0x98]),
        data([0xC0, 0xAF]),
        data([0xE0, 0x80, 0xAF]),
        data([0xF0, 0x80, 0x80, 0xAF]),
        data([0xED, 0xA0, 0x80]),
        data([0xF4, 0x90, 0x80, 0x80]),
        data([0xA9]),
        data([0xFF]),
        data([0xE2, 0x82, 0xC3]),
    ];
    let mut results: Vec[Int] = [];
    results = results.push(differences("", 0));
    results = results.push(differences("abcdefghijklmnopqrs", 19));
    results = results.push(differences("abcdefghé€😀Äxyz", 15));
    for bad in broken {
        let more = string.byte_count(bad);
        results = results.push(differences(bad, more));
        results = results.push(differences(bad + "é€😀 abcdefghij", more + 14));
        results = results.push(differences("abcdefghiÄ" + bad + "é€ jklmnopqrs", more + 23));
        results = results.push(differences("éb€😀 abcdefghij" + bad, more + 15));
    };
    let mut sum = 0;
    for one in results { sum += one; };
    println_str(f"{results.len()} texts, {sum} differences");
    0
}
"#;
    assert_eq!(run_ok(source, &[]), "47 texts, 0 differences\n");
}
