//! Direct loops over the parts of a text (#704) and its characters (#729).
//! Each loop produces one item per turn. The result agrees with the materialized list.
//!
//! Each program runs without optimization under `--check-leaks`, which reports a text
//! that is never released and stops at one that is released twice, then with `--release`,
//! and then as a program in 16 parts.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::tempdir;

mod support;

const PRELUDE: &str = r#"
import std.concurrent;
import std.io;
import std.option;
import std.panic;
import std.string;
import std.vec;

fn shown(parts: Vec[String]) -> String {
    let mut out = f"{parts.len()}:";
    for i in 0..parts.len() { out = f"{out}[{parts[i]}]"; };
    out
}
"#;

fn aic(args: &[&str], parts: &str, file: &Path) -> Output {
    Command::new(support::liyana())
        .args(args)
        .arg(file)
        .env("LIYANA_LEAK_TRACE", "1")
        .env("LIYANA_BUILD_PARTS", parts)
        .output()
        .expect("run aic")
}

fn assert_lines(source: &str, expected: &[&str]) {
    assert_source_lines(&format!("{PRELUDE}{source}"), expected);
}

fn assert_source_lines(source: &str, expected: &[&str]) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write source");
    for (option, parts) in [("--check-leaks", "1"), ("--release", "1"), ("-O0", "16")] {
        let output = aic(&["run", option], parts, &file);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            stdout.lines().collect::<Vec<_>>(),
            expected,
            "{option} stderr={stderr}"
        );
        assert_eq!(output.status.code(), Some(0), "{option} stderr={stderr}");
    }
}

#[test]
fn a_loop_sees_the_parts_of_the_list() {
    assert_lines(
        r#"
// The parts of a loop that has no list. The list has a name in the second loop.
fn both(text: String, delimiter: String) -> () effects { io } capabilities { io } {
    let mut from_loop: Vec[String] = [];
    for part in string.split(text, delimiter) { from_loop = vec.push(from_loop, part); };
    let list = string.split(text, delimiter);
    let mut from_list: Vec[String] = [];
    for part in list { from_list = vec.push(from_list, part); };
    let same = from_loop == list && from_list == list;
    println_str(f"{same} {shown(from_loop)}");
}

fn main() -> Int effects { io } capabilities { io } {
    both("", ",");
    both("", "");
    both("abc", "");
    both(",", ",");
    both(",a", ",");
    both("a,", ",");
    both("a,,b", ",");
    both("aaaaa", "aa");
    both("a\r\nb\r\n\r\n", "\r\n");
    both(string.replace("a\r\nb", "\r", "-"), "\n");
    both("é→é→→𝄞", "→");
    both("ab", "abab");
    both("abab", "abab");
    let mut lines = 0;
    let mut bytes = 0;
    let long = string.repeat("x", 70000);
    for line in string.split(f"{long}\n\n{long}y\n", "\n") { lines += 1; bytes += line.len(); };
    println_str(f"{lines} lines, {bytes} bytes");
    0
}
"#,
        &[
            "true 1:[]",
            "true 1:[]",
            "true 1:[abc]",
            "true 2:[][]",
            "true 2:[][a]",
            "true 2:[a][]",
            "true 3:[a][][b]",
            "true 3:[][][a]",
            "true 4:[a][b][][]",
            "true 2:[a-][b]",
            "true 4:[é][é][][𝄞]",
            "true 1:[ab]",
            "true 2:[][]",
            "4 lines, 140001 bytes",
        ],
    );
}

#[test]
fn the_text_and_the_parts_belong_to_the_program() {
    assert_lines(
        r#"
struct Row { name: String, cells: Vec[String] }

fn first_with(text: String, wanted: String) -> Option[String] {
    for part in text.split(",") {
        if string.contains(part, wanted) { return Some(part); };
    };
    None
}

fn sum(text: String) -> Result[Int, String] {
    let mut sum = 0;
    for part in string.split(text, "+") {
        sum += string.parse_int(part)?;
    };
    Ok(sum)
}

fn main() -> Int effects { io } capabilities { io } {
    // The loop goes on with the text and the delimiter that it began with.
    let mut text = f"one,two,{1 + 2}";
    let before = text;
    let mut delimiter = string.repeat(",", 1);
    let mut kept: Vec[String] = [];
    for part in string.split(text, delimiter) {
        text += f"<{part}";
        delimiter = ";";
        let mut longer = part;
        longer += "!";
        kept = vec.push(vec.push(kept, part), longer);
    };
    println_str(f"{shown(kept)} {text} {before} {delimiter}");

    let mut rows: Vec[Row] = [];
    for line in string.split("a 1 2\nb 3", "\n") {
        let cells = string.split(line, " ");
        rows = vec.push(rows, Row { name: cells[0], cells: cells });
    };
    for row in rows { println_str(f"{row.name} {shown(row.cells)}"); };

    // Loops that end early, or go on with another one.
    println_str(first_with("red,green,blue", "ee").unwrap_or("none"));
    println_str(first_with("red,green,blue", "w").unwrap_or("none"));
    println_str(f"{sum("1+2+3").unwrap_or(0 - 1)} {sum("1+x+3").unwrap_or(0 - 1)}");
    let mut count = 0;
    let mut words = "";
    for _ in string.split("a b c d", " ") { count += 1; if count == 3 { break; }; };
    'lines: for line in string.split("1 2\n3 4\n5 6\n7", "\n") {
        for word in line.split(" ") {
            if word == "3" { continue 'lines; };
            if word == "6" { break 'lines; };
            words += word;
        };
    };
    println_str(f"{count} {words}");

    // The parts have other owners after the loop.
    let mut makers: Vec[Fn() -> String] = [];
    for part in string.split(f"x-{2}-z", "-") { makers = vec.push(makers, || -> String { f"({part})" }); };
    for maker in makers { print_str(maker()); };
    println_str("");
    0
}
"#,
        &[
            "6:[one][one!][two][two!][3][3!] one,two,3<one<two<3 one,two,3 ;",
            "a 3:[a][1][2]",
            "b 2:[b][3]",
            "green",
            "none",
            "6 -1",
            "3 125",
            "(x)(2)(z)",
        ],
    );
}

#[test]
fn a_panic_and_a_future_release_the_text() {
    assert_lines(
        r#"
fn count_until(text: String, stop: String) -> Int effects { panic } {
    let mut count = 0;
    for part in string.split(f"{text},end", ",") {
        if part == stop { panic(f"stop at {part}"); };
        count += 1;
    };
    count
}

async fn one(part: String) -> Int effects { concurrency } capabilities { concurrency } { string.len(part) }

async fn all(text: String) -> Int effects { concurrency } capabilities { concurrency } {
    let mut sum = 0;
    for part in string.split(f"{text},end", ",") {
        let size = await one(part);
        sum = sum * 10 + size + string.len(part);
    };
    sum
}

async fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let text = f"a,b,{3}";
    for stop in ["b", "end", "none"] {
        match panic.catch(|| -> Int { count_until(text, stop) }) {
            Ok(count) => println_str(f"{count}"),
            Err(info) => println_str(info.message),
        };
    };
    let sum = await all(text);
    println_str(f"{sum}");
    0
}
"#,
        &["stop at b", "stop at end", "4", "2226"],
    );
}

/// The text and the delimiter have the values that they would have in the call.
#[test]
fn the_delimiter_and_the_body_can_change_the_text() {
    assert_lines(
        r#"
struct Doc { body: String, sep: String }
fn cut(text: String, by: String) -> Vec[String] { string.split(text, by) }

fn replaced() -> String {
    let mut t = string.repeat("a,", 3);
    let mut out = "";
    for p in string.split(t, { t = string.repeat("b;", 30); string.repeat(",", 1) }) { out += f"[{p}]"; };
    f"{out} {t.len()}"
}
fn grown() -> String {
    let mut t = string.repeat("a,", 3);
    let mut out = "";
    for p in string.split(t, { t += "zz,z"; string.repeat(",", 1) }) { out += f"[{p}]"; };
    f"{out} {t}"
}
fn fields() -> String {
    let mut d = Doc { body: string.repeat("a,", 2), sep: string.repeat(",", 1) };
    let mut out = "";
    for p in d.body.split(d.sep) {
        d.body += p;
        d.sep = "x";
        d = Doc { body: d.body + "!", sep: d.sep };
        out += f"[{p}]";
    };
    f"{out} {d.body} {d.sep}"
}
fn same_text_twice() -> String {
    let t = string.repeat("a", 3);
    let mut out = "";
    for p in t.split(t) { out += f"[{p}]"; };
    for p in cut(t, t) { out += f"<{p}>"; };
    out + t
}
fn chosen(first: Bool) -> String {
    let a = string.repeat("a-", 2);
    let b = string.repeat("b-", 2);
    let mut out = "";
    for p in string.split(if first { a } else { b }, match first { true => "-", false => "b" }) { out += f"[{p}]"; };
    out + a + b
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(replaced());
    println_str(grown());
    println_str(fields());
    println_str(same_text_twice());
    println_str(chosen(true));
    println_str(chosen(false));
    0
}
"#,
        &[
            "[a][a][a][] 60",
            "[a][a][a][] a,a,a,zz,z",
            "[a][a][] a,a,a!a!! x",
            "[][]<><>aaa",
            "[a][a][]a-a-b-b-",
            "[][-][-]a-a-b-b-",
        ],
    );
}

#[test]
fn a_character_loop_matches_the_list_and_indexed_access() {
    assert_source_lines(
        r#"
import std.bytes;
import std.char;
import std.io;
import std.result;
import std.string;
import std.testing;
import std.vec;

fn read_all(text: String) -> Vec[Char] {
    let mut result: Vec[Char] = [];
    for letter in char.chars(text) {
        result = result.push(letter);
    };
    result
}

fn check(text: String) -> () effects { panic } {
    let list = char.chars(text);
    let streamed = read_all(text);
    assert(streamed == list);
    assert(string.char_at(text, -1) == None());
    assert(string.char_at(text, list.len) == None());
    assert(string.char_at(text, list.len + 1) == None());
    let mut escaped: Vec[String] = [];
    for i in 0..list.len {
        let Some(value) = string.char_at(text, i) else { return assert(false) };
        escaped = escaped.push(value);
    };
    for i in 0..streamed.len {
        assert_eq(escaped[i], char.from_chars([streamed[i]]));
    };
}

fn first_nonzero(text: String) -> Option[Char] {
    for letter in char.chars(string.repeat(text, 2)) {
        if letter == '\0' { continue };
        return Some(letter)
    };
    None()
}

fn main() -> Int effects { io, panic } capabilities { io } {
    check("");
    check("a\0ée\u{301}界😀");
    let cut = bytes.byte_substring("😀", 1, 4);
    check(cut);
    assert(read_all(cut) == ['\u{fffd}', '\u{fffd}', '\u{fffd}']);
    assert(first_nonzero("\0🚀") == Some('🚀'));
    assert(first_nonzero("\0") == None());
    let saved = string.char_at(string.repeat("é🚀", 2), 3);
    assert(saved == Some("🚀"));
    let mut seed = 8441;
    for len in 0..128 {
        let mut raw: Vec[UInt8] = [];
        for _ in 0..len {
            seed = seed * 48271 % 2147483647;
            raw = raw.push(seed.wrapping_to_u8());
        };
        let data = bytes.from_byte_values(raw).unwrap_or(bytes.empty());
        check(data.data);
    };
    let mut source = string.repeat("é🚀", 4);
    let mut kept: Vec[Char] = [];
    for letter in char.chars(source) {
        source = "changed";
        kept = kept.push(letter);
        if kept.len == 3 { break };
    };
    assert_eq(source, "changed");
    assert_eq(char.from_chars(kept), "é🚀é");
    println_str("same");
    0
}
"#,
        &["same"],
    );
}
