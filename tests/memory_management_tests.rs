//! Reference-counted heap memory (#470, ADR 0001).
//!
//! Every program runs under `liyana run --check-leaks`. That build of the runtime
//! reports blocks that are still live at exit, and stops at a double release,
//! a use of a released block and a write to a released block. A test
//! therefore fails on a leak as well as on a value that is freed too early.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::tempdir;

#[cfg(unix)]
#[path = "support/memory.rs"]
mod memory;
mod support;

/// A program with `import std.probe;` can make a handle out of a number.
fn run_with_leak_check(source: &str, args: &[&str], env: &[(&str, &str)]) -> Output {
    let dir = tempdir().expect("tempdir");
    let probe = include_str!("support/probe.liy");
    std::fs::create_dir(dir.path().join("std")).expect("make std");
    std::fs::write(dir.path().join("std/probe.liy"), probe).expect("write std.probe");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write source");
    run_file_with_leak_check(&file, args, env)
}

/// Runs `file`. The folder `std` next to it can add modules to the `std` of the compiler.
fn run_file_with_leak_check(file: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(support::liyana());
    let std = file.with_file_name("std");
    if std.is_dir() {
        command.env("LIYANA_STD_ROOT", std);
    }
    command.arg("run").arg(file).arg("--check-leaks");
    if !args.is_empty() {
        command.arg("--").args(args);
    }
    command
        .env("LIYANA_LEAK_TRACE", "1")
        .envs(env.iter().copied())
        .output()
        .expect("run aic")
}

fn assert_clean_output(source: &str, expected: &[&str]) {
    let output = run_with_leak_check(source, &[], &[]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        expected,
        "stderr={stderr}"
    );
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

/// `Noisy` prints when its owner goes away.
const NOISY: &str = r#"
import std.concurrent;
import std.io;
import std.json;
import std.map;
import std.string;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }

struct Noisy { name: String }

impl Drop[Noisy] {
    fn drop(self: Noisy) -> () effects { io } capabilities { io } { println_str(f"drop {self.name}"); }
}

fn make(name: String) -> Noisy { Noisy { name: name } }
"#;

fn assert_drop_order(body: &str, expected: &[&str]) {
    assert_clean_output(&format!("{NOISY}{body}"), expected);
}

fn memory_usage(source: &str, iterations: &str) -> (String, u64, u64) {
    let output = run_with_leak_check(source, &[iterations], &[("LIYANA_LEAK_STATS", "1")]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
    let line = stderr
        .lines()
        .find(|line| line.contains("\"memory_usage\""))
        .unwrap_or_else(|| panic!("missing memory_usage in {stderr}"));
    let usage: serde_json::Value = serde_json::from_str(line).expect("usage json");
    (
        String::from_utf8_lossy(&output.stdout).trim().to_string(),
        usage["allocations"].as_u64().expect("allocations"),
        usage["peak_bytes"].as_u64().expect("peak_bytes"),
    )
}

#[test]
fn million_iteration_string_and_vec_workload_runs_in_constant_memory() {
    let source = r#"
import std.env;
import std.io;
import std.string;
import std.vec;

struct Row { id: Int, name: String, tags: Vec[String] }

fn row(i: Int) -> Row { Row { id: i, name: f"row {i}", tags: [f"tag {i}", "static"] } }
fn weight(r: Row) -> Int { len(r.name) + r.tags.len }

fn work(n: Int) -> Int {
    let mut total = 0;
    let mut text = "";
    let mut rows: Vec[Row] = vec.new_vec();
    let mut i = 0;
    while i < n {
        text = f"{text}x";
        if len(text) > 16 { text = ""; }
        rows = vec.push(rows, row(i));
        if rows.len == 8 { rows = vec.new_vec(); }
        let parts = string.split(string.to_upper(f"value {i}"), " ");
        let label = match vec.get(parts, 1) { Some(p) => p, None => "" };
        total = total + weight(row(i)) + len(label) % 3;
        i = i + 1;
    }
    total
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let text = match env.arg_at(1) { Some(v) => v, None => "0" };
    print_int(work(match string.parse_int(text) { Ok(n) => n, Err(_) => 0 }));
    0
}
"#;
    let (_, small_allocations, small_peak) = memory_usage(source, "1000");
    let (total, allocations, peak) = memory_usage(source, "1000000");
    assert_eq!(total, "12078080");
    assert!(
        allocations > small_allocations * 900,
        "the workload must allocate in every iteration: {small_allocations} and {allocations}"
    );
    // The numbers in the strings are three digits longer; nothing else grows.
    assert!(
        peak < small_peak + 512,
        "peak grew from {small_peak} to {peak} bytes"
    );
}

/// The text, pattern, result vector and saved groups all have different lifetimes.
#[test]
#[cfg(unix)]
fn regex_captures_survive_the_scan_and_the_other_matches() {
    assert_clean_output(
        r#"
import std.io;
import std.regex;
import std.string;
import std.testing;
import std.vec;

fn last_pair(text: String) -> Vec[RegexMatch] effects { panic } {
    let Ok(re) = regex.compile_with_flags("(é)?([a-z]+)", regex.flag_case_insensitive()) else { panic("pattern") };
    let Ok(items) = regex.find_all(re, text) else { panic("search") };
    assert_eq(items.len, 128);
    for i in 0..64 {
        let a = items[2 * i];
        let b = items[2 * i + 1];
        assert_eq(a.start, 7 * i);
        assert_eq(a.end, 7 * i + 3);
        assert_eq(a.full, "Éa");
        assert(a.groups == ["É", "a"]);
        assert_eq(b.start, 7 * i + 4);
        assert_eq(b.end, 7 * i + 6);
        assert_eq(b.full, "bc");
        assert(b.groups == ["", "bc"]);
    };
    [items[126], items[127]]
}

fn saved_group() -> String effects { panic } {
    let pair = last_pair(string.repeat("Éa bc ", 64));
    let changed = vec.set(pair[0].groups, 0, "new");
    assert_eq(changed[0], "new");
    assert_eq(pair[0].groups[0], "É");
    pair[1].groups[1]
}

fn main() -> Int effects { io, panic } capabilities { io } {
    let saved = saved_group();
    let re = Regex { pattern: "[a-z]", flags: 0 };
    let Err(InvalidInput) = regex.find_all(re, "a\0b") else { return 1 };
    let Err(InvalidInput) = regex.find_all(Regex { pattern: "x\0", flags: 0 }, "x") else { return 2 };
    let Err(InvalidPattern) = regex.find_all(Regex { pattern: "(", flags: 0 }, "x") else { return 3 };
    let Err(InvalidInput) = regex.find_all(Regex { pattern: ".", flags: 8 }, "x") else { return 4 };
    let Err(UnsupportedFeature) = regex.find_all(Regex { pattern: ".", flags: 6 }, "x") else { return 5 };
    println_str(saved);
    0
}
"#,
        &["bc"],
    );
}

#[test]
fn copies_share_storage_and_changes_stay_private() {
    assert_clean_output(
        r#"
import std.bytes;
import std.io;
import std.string;
import std.vec;

struct Item { name: String, tags: Vec[String] }
struct Shelf { items: Vec[Item], labels: Vec[Vec[Int]] }

fn rename(shelf: Shelf, name: String) -> Shelf {
    let mut own = shelf;
    own.items[0].name = name;
    own.items[0].tags[1] = f"{name}-tag";
    own.labels[1][0] = 99;
    own
}

fn grow(values: Vec[Int]) -> Vec[Int] {
    let mut own = values;
    for i in 0..5 { own = vec.push(own, i * 100); }
    own
}

fn show(shelf: Shelf) -> () effects { io } capabilities { io } {
    let label = shelf.labels[1][0];
    println_str(f"{shelf.items[0].name} {shelf.items[0].tags[1]} {label}");
}

fn main() -> Int effects { io } capabilities { io } {
    let base = Shelf {
        items: [Item { name: f"book{1}", tags: ["a", f"b{2}"] }],
        labels: [[1, 2], [3, 4]],
    };
    let changed = rename(base, f"film{3}");
    let again = rename(changed, "game");
    show(base);
    show(changed);
    show(again);
    let numbers = [1, 2, 3];
    let grown = grow(numbers);
    let other = grow(grown);
    let last = other[12];
    println_str(f"{numbers.len} {grown.len} {other.len} {last}");
    let data = bytes.from_string(f"abc{4}");
    let joined = bytes.concat(data, data);
    println_str(f"{bytes.byte_len(data)} {bytes.byte_len(joined)}");
    let popped = vec.pop(grown);
    let front = vec.remove_at(grown, 0);
    let (first, second) = (grown[0], front[0]);
    println_str(f"{grown.len} {popped.len} {front.len} {first} {second}");
    0
}
"#,
        &[
            "book1 b2 3",
            "film3 film3-tag 99",
            "game game-tag 99",
            "3 8 13 400",
            "4 8",
            "8 7 7 1 2",
        ],
    );
}

#[test]
fn locals_fields_and_overwritten_values_drop_in_order() {
    assert_drop_order(
        r#"
struct Pair { left: Noisy, right: Noisy }

fn keep(n: Noisy) -> Noisy { n }

fn main() -> Int effects { io } capabilities { io } {
    let first = make("first");
    let mut second = make("second");
    second = make("second again");
    println_str("overwritten");
    let mut pair = Pair { left: make("left"), right: make("right") };
    pair.left = make("left again");
    println_str("field");
    let copy = keep(first);
    let block = { let inner = make("inner"); let gone = make("gone"); inner };
    println_str(f"block {block.name}");
    make("statement");
    let _ = make("discarded");
    let (kept, _) = (make("kept"), make("skipped"));
    println_str("end");
    0
}
"#,
        &[
            "drop second",
            "overwritten",
            "drop left",
            "field",
            "drop gone",
            "block inner",
            "drop statement",
            "drop discarded",
            "drop skipped",
            "end",
            "drop kept",
            "drop inner",
            "drop first",
            "drop left again",
            "drop right",
            "drop second again",
        ],
    );
}

#[test]
fn early_exits_release_what_is_in_scope() {
    assert_drop_order(
        r#"
fn check(ok: Bool, name: String) -> Result[Noisy, String] {
    if ok { Ok(make(name)) } else { Err(f"no {name}") }
}

fn steps(ok: Bool) -> Result[Int, String] effects { io } capabilities { io } {
    let held = make("held");
    let a = check(true, "a")?;
    let b = check(ok, "b")?;
    println_str(f"both {a.name} {b.name}");
    Ok(1)
}

fn search(names: Vec[String], wanted: String) -> Noisy effects { io } capabilities { io } {
    for name in names {
        let seen = make(f"seen {name}");
        if name == "skip" { continue; }
        if name == wanted { return make(f"found {name}"); }
    }
    make("none")
}

fn main() -> Int effects { io } capabilities { io } {
    let bad = steps(false);
    println_str(match bad { Ok(_) => "ok", Err(e) => e });
    let good = steps(true);
    let found = search(["x", "skip", "y", "z"], "y");
    println_str(found.name);
    let mut n = 0;
    let value = loop {
        let temp = make(f"round {n}");
        n = n + 1;
        if n == 2 { break make("broken out"); }
    };
    println_str(value.name);
    'outer: for i in 0..3 {
        let outer = make(f"outer {i}");
        for j in 0..3 {
            let inner = make(f"inner {i}{j}");
            if j == 1 { continue 'outer; }
            if i == 1 { break 'outer; }
        }
    }
    println_str("end");
    0
}
"#,
        &[
            "drop a",
            "drop held",
            "no b",
            "both a b",
            "drop b",
            "drop a",
            "drop held",
            "drop seen x",
            "drop seen skip",
            "drop seen y",
            "found y",
            "drop round 0",
            "drop round 1",
            "broken out",
            "drop inner 00",
            "drop inner 01",
            "drop outer 0",
            "drop inner 10",
            "drop outer 1",
            "end",
            "drop broken out",
            "drop found y",
        ],
    );
}

#[test]
fn collections_enums_and_patterns_own_their_parts() {
    assert_drop_order(
        r#"
enum Shape { Dot(Noisy), Line(Noisy, Noisy), Empty }

fn describe(shape: Shape) -> String {
    match shape {
        Dot(n) => n.name,
        Line(a, _) => a.name,
        Empty => "empty",
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let nested = [[make("a")], [make("b"), make("c")]];
    let second = nested[1];
    println_str(f"{second.len} {second[0].name}");
    let shapes = [Dot(make("dot")), Line(make("from"), make("to")), Empty];
    for shape in shapes { println_str(describe(shape)); }
    let maybe = Some(make("maybe"));
    if let Some(inner) = maybe { println_str(inner.name); }
    let mut items = [make("one"), make("two")];
    items[0] = make("three");
    println_str("replaced");
    items = [];
    println_str("end");
    0
}
"#,
        &[
            "2 b",
            "dot",
            "drop dot",
            "from",
            "drop from",
            "drop to",
            "empty",
            "maybe",
            "drop one",
            "replaced",
            "drop three",
            "drop two",
            "end",
            "drop maybe",
            "drop a",
            "drop b",
            "drop c",
        ],
    );
}

#[test]
fn a_moved_value_drops_once_in_the_scope_of_its_new_owner() {
    assert_drop_order(
        r#"
struct Pair { left: Noisy, right: Noisy }
struct Lease { id: Int }
impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } { println_str(f"end lease {self.id}"); }
}

fn finish(n: Noisy) -> () effects { io } capabilities { io } {
    let own = [n];
    println_str(f"finish {own[0].name}");
}
fn branch(moves: Bool) -> () effects { io } capabilities { io } {
    let one = make(f"branch {moves}");
    if moves { finish(one); }
    println_str("after branch");
}
fn check(n: Noisy, fails: Bool) -> Result[Noisy, String] effects { io } capabilities { io } {
    if fails { Err("failed") } else { Ok(n) }
}
fn passed(fails: Bool) -> Result[Int, String] effects { io } capabilities { io } {
    let held = make(f"held {fails}");
    let got = check(held, fails)?;
    println_str(f"passed {got.name}");
    Ok(1)
}
async fn frame(n: Noisy) -> Int effects { io } capabilities { io } {
    let own = n;
    println_str(f"frame {own.name}");
    1
}
fn keeper(n: Noisy) -> (Fn() -> Int effects { io }) capabilities { io } { || -> Int { len(n.name) } }

async fn main() -> Int effects { io } capabilities { io } {
    branch(true);
    branch(false);
    let mut kept: Vec[Noisy] = vec.new_vec();
    for i in 0..2 {
        let item = make(f"loop {i}");
        kept = vec.push(kept, item);
    }
    kept = vec.new_vec();
    let pair = Pair { left: make("left"), right: make("right") };
    finish(pair.left);
    println_str("field moved");
    let _ = passed(true);
    let _ = passed(false);
    let sent = make("sent");
    let _ = await frame(sent);
    {
        let captured = make("captured");
        let size = keeper(captured);
        println_str(f"size {size()}");
    }
    let lease = Lease { id: 1 };
    let _ = Some(lease);
    let text = match json.parse("{\"id\":2}") { Ok(v) => v, Err(_) => json.encode_null() };
    let decoded: Result[Lease, JsonError] = json.decode_with(text, None);
    println_str(match decoded { Ok(l) => f"decoded {l.id}", Err(_) => "bad json" });
    println_str("end");
    0
}
"#,
        &[
            "finish branch true",
            "drop branch true",
            "after branch",
            "after branch",
            "drop branch false",
            "drop loop 0",
            "drop loop 1",
            "finish left",
            "drop left",
            "field moved",
            "drop held true",
            "passed held false",
            "drop held false",
            "frame sent",
            "drop sent",
            "size 8",
            "drop captured",
            "end lease 1",
            "decoded 2",
            "end",
            "end lease 2",
            "drop right",
        ],
    );
}

#[test]
fn a_loop_over_values_with_a_drop_method_allocates_nothing() {
    let source = r#"
import std.env;
import std.io;
import std.string;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Lease { id: Int }
impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } { if self.id < 0 { println_str("negative"); } }
}

fn check(lease: Lease) -> Int { lease.id % 3 }
fn pass(lease: Lease) -> Lease { lease }

fn main() -> Int effects { io, env } capabilities { io, env } {
    let text = match env.arg_at(1) { Some(v) => v, None => "0" };
    let limit = match string.parse_int(text) { Ok(n) => n, Err(_) => 0 };
    let mut total = 0;
    for i in 0..limit {
        let lease = pass(Lease { id: i });
        total = total + check(lease);
    }
    print_int(total);
    0
}
"#;
    let (_, allocations_for_none, _) = memory_usage(source, "0");
    let (total, allocations, _) = memory_usage(source, "1000000");
    assert_eq!(total, "999999");
    assert_eq!(allocations, allocations_for_none);
}

/// `for _ in items` ends each item before the body, but only when the loop owns it. The
/// items of a list stay with the list. A `Box` and `Option[Box[T]]` were ended there.
#[test]
fn a_loop_without_a_name_leaves_the_items_in_the_list() {
    assert_clean_output(
        r#"
import std.box;
import std.io;
import std.map;
import std.vec;

trait Shape { fn area(self: Self) -> Int; }
struct Square { side: Int }
impl Shape[Square] { fn area(self: Square) -> Int { self.side * self.side } }
struct Cell { value: Box[Int], name: String }
enum Link { Next(Box[Int]), End }

fn adder(n: Int) -> Fn(Int) -> Int { |x: Int| -> Int { x + n } }
fn rounds[T](items: Vec[T]) -> Int {
    let mut n = 0;
    for _ in items { n += 1; };
    for _ in items { for _ in items { n += 10; }; };
    n
}

fn main() -> Int effects { io } capabilities { io } {
    let boxes = [box.new_box(1), box.new_box(2)];
    let shapes: Vec[dyn Shape] = [Square { side: 3 }];
    let calls = [adder(1), adder(2)];
    let cells = [Cell { value: box.new_box(4), name: f"n{1}" }];
    let options = [Some(box.new_box(5)), None];
    let links = [Next(box.new_box(6)), End()];
    let mut n = 0;
    for _ in boxes { n += 1; };
    for _ in shapes { n += 1; };
    for _ in calls { n += 1; };
    for _ in cells { n += 1; };
    for _ in options { n += 1; };
    for _ in links { n += 1; };
    println_int(n);
    println_int(rounds(boxes) + rounds(shapes) + rounds(calls) + rounds(cells) + rounds(options) + rounds(links));
    println_int(*boxes[0] + *boxes[1] + shapes[0].area() + (calls[1])(10));
    println_str(f"{*cells[0].value} {cells[0].name}");
    println_int(match options[0] { Some(one) => *one, None => 0 });
    println_int(match links[0] { Next(one) => *one, End => 0 });
    let named: Map[String, Box[Int]] = map.insert(map.new_map(), "a", box.new_box(7));
    for _ in named { };
    for _ in [box.new_box(8), box.new_box(9)] { n += 1; };
    println_int(n + *map.get(named, "a").unwrap_or(box.new_box(0)));
    0
}
"#,
        &["10", "190", "24", "4 n1", "5", "6", "19"],
    );
}

/// The scope has the finished arguments until the call, also when a function value is
/// called.
#[test]
fn an_early_exit_ends_the_finished_arguments_of_a_function_value() {
    assert_drop_order(
        r#"
struct Pair { n: Noisy, count: Int }

fn number(ok: Bool) -> Result[Int, String] { if ok { Ok(1) } else { Err("no number") } }

fn call(f: Fn(Noisy, Int) -> Pair, name: String, ok: Bool) -> Result[Pair, String] effects { io } capabilities { io } {
    Ok(f(make(name), number(ok)?))
}

fn give(f: Fn(Noisy, Int) -> Pair, n: Noisy, ok: Bool) -> Result[Pair, String] effects { io } capabilities { io } {
    Ok(f(n, number(ok)?))
}

fn main() -> Int effects { io } capabilities { io } {
    let pair = |n: Noisy, count: Int| -> Pair { Pair { n: n, count: count } };
    let a = call(pair, "a", false);
    println_str("a ended");
    let b = call(pair, "b", true);
    let c = give(pair, make("c"), false);
    println_str("c ended");
    let mut text = f"first {1}";
    let both = |x: String, y: String| -> String { f"{x}, {y}" };
    println_str(both(text, { text = f"second {2}"; text }));
    0
}
"#,
        &[
            "drop a",
            "a ended",
            "drop c",
            "c ended",
            "first 1, second 2",
            "drop b",
        ],
    );
}

#[test]
fn a_last_use_of_a_closure_preserves_a_sibling_read_and_a_thread_copy() {
    assert_clean_output(
        r#"
import std.concurrent;
import std.io;
struct Action { label: String, run: Fn(Int) -> String }
fn make(label: String) -> Action {
    Action { label: label, run: |i: Int| -> String { f"{label}:{i}" } }
}
fn pass[T](x: T) -> T { x }
fn choose(a: Action, early: Bool) -> Action {
    if early { return pass(a); };
    a
}
fn describe(name: String, a: Action) -> String {
    let next = choose(a, false);
    f"{name}={next.run(3)}"
}
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let a = make(f"job{7}");
    let again = a;
    let Ok(task) = try_spawn(|| -> String {
        let local = choose(again, true);
        describe(local.label, local)
    }) else { return 1; };
    let local = choose(a, false);
    println_str(f"{local.run(4)}");
    println_str(match join_value(task) { Ok(v) => v, Err(_) => "failed" });
    0
}
"#,
        &["job7:4", "job7=job7:3"],
    );
}

#[test]
fn a_record_can_move_only_if_every_closure_can_end_early() {
    assert_drop_order(
        r#"
struct Pair { first: Fn() -> Int effects { io }, last: Fn() -> Int effects { io } }
fn plain(n: Int) -> (Fn() -> Int effects { io }) capabilities { io } {
    || -> Int { n }
}
fn loud(v: Noisy) -> (Fn() -> Int effects { io }) capabilities { io } {
    || -> Int { len(v.name) }
}
fn pass[T](x: T) -> T { x }
fn sum(p: Pair) -> Int effects { io } capabilities { io } {
    let q = pass(p);
    q.first() + q.last()
}
fn main() -> Int effects { io } capabilities { io } {
    {
        let p = Pair { first: plain(1), last: loud(make("last")) };
        let n = sum(p);
        println_str(f"result {n}");
    };
    {
        let p = Pair { first: loud(make("first")), last: plain(2) };
        let n = sum(p);
        println_str(f"result {n}");
    };
    println_str("done");
    0
}
"#,
        &["result 5", "drop last", "result 7", "drop first", "done"],
    );
}

#[test]
fn a_last_use_keeps_the_end_of_a_nested_capture_at_scope_exit() {
    assert_drop_order(
        r#"
struct Action { run: Fn() -> Int effects { io } }
fn wrap(value: Noisy) -> (Fn() -> Int effects { io }) capabilities { io } {
    let inner = || -> Int { len(value.name) };
    || -> Int { inner() + 1 }
}
fn pass[T](x: T) -> T { x }
fn finish(a: Action) -> Int effects { io } capabilities { io } {
    let copy = pass(a);
    return copy.run();
}
fn main() -> Int effects { io } capabilities { io } {
    {
        let owned = wrap(make("outer"));
        let alias = owned;
        println_str(f"one {owned()}");
        let last = Action { run: alias };
        println_str(f"two {finish(last)}");
        println_str("before scope end");
    };
    println_str("after scope end");
    0
}
"#,
        &[
            "one 6",
            "two 6",
            "before scope end",
            "drop outer",
            "after scope end",
        ],
    );
}

#[test]
fn closures_keep_their_captures_until_the_last_copy() {
    assert_drop_order(
        r#"
fn greeter(name: String) -> Fn(String) -> String {
    let greeting = f"hello {name}";
    |suffix: String| -> String { f"{greeting}{suffix}" }
}

fn holder() -> (Fn() -> Int effects { io }) capabilities { io } {
    let held = make("captured");
    let numbers = [1, 2, 3];
    let inner = || -> Int { numbers.len + len(held.name) };
    || -> Int { inner() + 1 }
}

fn apply(f: Fn() -> Int effects { io }, times: Int) -> Int effects { io } capabilities { io } {
    if times == 0 { 0 } else { f() + apply(f, times - 1) }
}

struct Handler { name: String, run: Fn(String) -> String }

fn main() -> Int effects { io } capabilities { io } {
    let greet = greeter(f"w{0}rld");
    let handlers = [Handler { name: "a", run: greet }, Handler { name: "b", run: greeter("x") }];
    for handler in handlers { println_str(handler.run("!")); }
    println_str(greet("?"));
    {
        let work = holder();
        println_int(apply(work, 3));
    }
    println_str("end");
    0
}

fn println_int(n: Int) -> () effects { io } capabilities { io } { println_str(f"{n}"); }
"#,
        &[
            "hello w0rld!",
            "hello x!",
            "hello w0rld?",
            "36",
            "drop captured",
            "end",
        ],
    );
}

#[test]
fn trait_objects_generics_and_recursion_release_their_values() {
    assert_drop_order(
        r#"
trait Animal { fn name(self: Self) -> String effects { io }; fn part(self: Self) -> Noisy; }
struct Dog { tag: Noisy }
struct Cat { names: Vec[String] }
impl Animal[Dog] {
    fn name(self: Dog) -> String { self.tag.name }
    fn part(self: Dog) -> Noisy { self.tag }
}
impl Animal[Cat] {
    fn name(self: Cat) -> String { self.names[0] }
    fn part(self: Cat) -> Noisy { make(f"cat {self.names[1]}") }
}

struct Wrapper[T] { value: T, history: Vec[T] }
fn wrap[T](value: T) -> Wrapper[T] { Wrapper { value: value, history: [value, value] } }
fn latest[T](w: Wrapper[T]) -> T { w.history[1] }
fn hold[T](value: T) -> Wrapper[T] { Wrapper { value: value, history: [] } }
fn open[T](w: Wrapper[T]) -> T { w.value }

fn repeat(text: String, n: Int) -> String {
    if n == 0 { "" } else { f"{text}{repeat(text, n - 1)}" }
}

fn main() -> Int effects { io } capabilities { io } {
    let dog: dyn Animal = Dog { tag: make("rex") };
    let cat: dyn Animal = Cat { names: [f"tom{1}", "tail"] };
    let animals = [dog, cat];
    let again = animals;
    for animal in again { println_str(f"{animal.name()} {animal.part().name}"); }
    let words = wrap(repeat("ab", 3));
    println_str(latest(words));
    let noisy = open(hold(make("wrapped")));
    println_str(noisy.name);
    0
}
"#,
        &[
            "rex rex",
            "tom1 cat tail",
            "drop cat tail",
            "ababab",
            "wrapped",
            "drop wrapped",
            "drop rex",
        ],
    );
}

#[test]
fn async_frames_release_captures_and_locals_once() {
    assert_drop_order(
        r#"
async fn leaf(name: String) -> Noisy effects { io } capabilities { io } { let local = make(f"local {name}"); make(name) }

async fn middle(n: Noisy, fail: Bool) -> Result[Int, String] effects { io } capabilities { io } {
    let before = make("before");
    let got = await leaf("leaf");
    if fail { return Err(f"failed with {got.name}"); }
    println_str(f"{n.name} {got.name}");
    Ok(len(got.name))
}

async fn count(limit: Int) -> Int {
    let mut words: Vec[String] = vec.new_vec();
    for i in 0..limit { words = vec.push(words, f"w{i}"); let one = await size(words); }
    words.len
}
async fn size(words: Vec[String]) -> Int { words.len }

async fn main() -> Int effects { io } capabilities { io } {
    let ok = await middle(make("argument"), false);
    println_str("--");
    let failed = await middle(make("second"), true);
    println_str(match failed { Ok(_) => "ok", Err(e) => e });
    let never = middle(make("never awaited"), false);
    let n = await count(20);
    println_str(f"{n}");
    0
}
"#,
        &[
            "drop local leaf",
            "argument leaf",
            "drop leaf",
            "drop before",
            "drop argument",
            "--",
            "drop local leaf",
            "drop leaf",
            "drop before",
            "drop second",
            "failed with leaf",
            "20",
            "drop never awaited",
        ],
    );
}

#[test]
fn values_that_cross_threads_are_independent_copies() {
    assert_clean_output(
        r#"
import std.concurrent;
import std.io;
import std.string;
import std.vec;

struct Job { id: Int, words: Vec[String] }

fn total(job: Job) -> Int {
    let mut n = job.id;
    for word in job.words { n = n + len(word); }
    n
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let shared = Job { id: 1, words: [f"one{1}", "two"] };
    let mut sum = 0;
    for i in 0..20 {
        let task: Task[Int] = spawn_named(f"worker{i}", || -> Int { total(shared) + i });
        for _ in 0..50 { sum = sum + total(shared) % 2; }
        sum = sum + (match join_value(task) { Ok(n) => n, Err(_) => 0 });
    }
    println_str(f"{sum}");

    let (tx, rx): (Sender[Job], Receiver[Job]) = buffered_channel(8);
    for i in 0..5 { let _ = send(tx, Job { id: i, words: [f"job{i}"] }); }
    for _ in 0..3 {
        match recv(rx) { Ok(job) => println_str(f"{job.id} {job.words[0]}"), Err(_) => () };
    }
    // Two values are still in the channel when it closes.
    let _closed = close_receiver(rx);

    let counter: Mutex[Job] = new_mutex(shared);
    for i in 0..3 {
        match lock(counter) {
            Ok(guard) => {
                let old = guard.value;
                let next = Job { id: old.id + 1, words: vec.push(old.words, f"new{i}") };
                unlock_guard(guard_set(guard, next));
            },
            Err(_) => (),
        };
    }
    match lock(counter) {
        Ok(guard) => {
            println_str(f"{guard.value.id} {guard.value.words.len} {shared.words.len}");
            unlock_guard(guard);
        },
        Err(_) => (),
    };
    0
}
"#,
        &["350", "0 job0", "1 job1", "2 job2", "4 5 2"],
    );
}

#[test]
fn a_value_that_crosses_threads_drops_once() {
    // Each thread and channel works with a copy. The last one runs `drop`.
    assert_drop_order(
        r#"
struct Crate { item: Noisy, more: Vec[Noisy] }

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    {
        let shared = Crate { item: make("item"), more: [make("more")] };
        let task: Task[Int] = spawn_named("worker", || -> Int { len(shared.item.name) + shared.more.len });
        println_str(match join_value(task) { Ok(n) => f"joined {n}", Err(_) => "failed" });
    }
    let (tx, rx): (Sender[Crate], Receiver[Crate]) = buffered_channel(2);
    let sent = Crate { item: make("sent"), more: [] };
    let _ = send(tx, sent);
    println_str("sent");
    match recv(rx) { Ok(got) => println_str(f"got {got.item.name}"), Err(_) => () };
    let _closed = close_receiver(rx);
    println_str("end");
    0
}
"#,
        &[
            "drop item",
            "drop more",
            "joined 5",
            "sent",
            "got sent",
            "drop sent",
            "end",
        ],
    );
}

/// `Lease` prints a part at its end that the functions below change.
const LEASE: &str = r#"
struct Lease { name: String, uses: Vec[String] }
struct Desk { lease: Lease, note: String }
struct Slot[T] { value: T }

impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } { println_str(f"end {self.name} {self.uses.len}"); }
}

impl Lease {
    fn count(&mut self) -> () { self.uses = vec.push(self.uses, f"use {self.uses.len}"); }
    fn more(self: Lease) -> Lease { let mut mine = self; mine.count(); mine }
}

trait Counted[T] { fn mark(&mut self) -> (); }
impl Counted[Desk] { fn mark(&mut self) -> () { self.lease.count(); } }

fn lease(name: String) -> Lease { Lease { name: f"{name}{1}", uses: [] } }
fn bump(l: RefMut[Lease]) -> () { l.uses = vec.push(l.uses, "again"); }
"#;

/// The end of a value has to see each change, also when a function made it in a variable of
/// its own.
#[test]
fn a_changed_parameter_ends_with_its_changes() {
    let body = r#"
fn by_method(l: Lease) -> () effects { io } capabilities { io } { let mut mine = l; mine.count(); }
fn by_reference(l: Lease) -> () effects { io } capabilities { io } { let mut mine = l; bump(&mut mine); bump(&mut mine); }
fn by_assignment(l: Lease) -> () effects { io } capabilities { io } { let mut mine = l; mine.uses = ["x", "y", mine.name]; }
fn of_part(d: Desk) -> () effects { io } capabilities { io } { let mut mine = d.lease; mine.count(); }
fn of_tuple(pair: (Lease, Int)) -> () effects { io } capabilities { io } { let (l, n) = pair; let mut mine = l; for _ in 0..n { mine.count(); } }
fn of_option(slot: Option[Lease]) -> () effects { io } capabilities { io } { if let Some(l) = slot { let mut mine = l; mine.count(); } }
fn in_box(b: Box[Lease]) -> () effects { io } capabilities { io } { let mut mine = b; (*mine).count(); }
fn in_holder(l: Lease) -> () effects { io } capabilities { io } { let mut desk = Desk { lease: l, note: "n" }; desk.lease.count(); }
fn generic[T: Counted](x: T) -> () { let mut mine = Slot { value: x }; mine.value.mark(); }
fn passes_on(l: Lease) -> () effects { io } capabilities { io } { by_method(l); }
fn early(l: Lease, stop: Bool) -> Int effects { io } capabilities { io } {
    let mut mine = l;
    mine.count();
    if stop { return 1; }
    println_str("late");
    2
}
fn returns(l: Lease, keep: Bool) -> Option[Lease] effects { io } capabilities { io } {
    let mut mine = l;
    mine.count();
    if keep { Some(mine) } else { None }
}
fn down(l: Lease, n: Int) -> () effects { io } capabilities { io } { let mut mine = l; if n > 0 { mine.count(); down(mine, n - 1); } }
fn new_value(l: Lease) -> () effects { io } capabilities { io } { let mut mine = l; mine = lease("new"); mine.count(); }

fn main() -> Int effects { io } capabilities { io } {
    let a = lease("method"); by_method(a);
    let b = lease("reference"); by_reference(b);
    let c = lease("assignment"); by_assignment(c);
    let d = Desk { lease: lease("part"), note: "n" }; of_part(d);
    of_tuple((lease("tuple"), 3));
    of_option(Some(lease("option")));
    let boxed = new_box(lease("box")); in_box(boxed);
    in_holder(lease("holder"));
    generic(Desk { lease: lease("generic"), note: "n" });
    let e = lease("pass"); passes_on(e);
    println_int(early(lease("early"), true));
    let kept = returns(lease("kept"), true);
    let gone = returns(lease("gone"), false);
    println_str("kept");
    down(lease("down"), 4);
    let f = lease("dropped"); let _ = f.more().more();
    let g = lease("read"); println_int(g.more().uses.len);
    let h = lease("replaced"); new_value(h); println_int(h.uses.len);
    let change = by_method; change(lease("value"));
    println_str("done");
    0
}
"#;
    assert_clean_output(
        &format!("import std.box;\n{NOISY}{LEASE}{body}"),
        &[
            "end method1 1",
            "end reference1 2",
            "end assignment1 3",
            "end part1 1",
            "end tuple1 3",
            "end option1 1",
            "end box1 1",
            "end holder1 1",
            "end generic1 1",
            "end pass1 1",
            "end early1 1",
            "1",
            "end gone1 1",
            "kept",
            "end down1 4",
            "end dropped1 2",
            "1",
            "end read1 1",
            "end new1 1",
            "0",
            "end value1 1",
            "done",
            "end replaced1 0",
            "end kept1 1",
        ],
    );
}

/// The end of a lock guard stores its value, so a change of the guard has to reach it.
#[test]
fn a_guard_that_a_function_changes_stores_the_change() {
    assert_clean_output(
        r#"
import std.concurrent;
import std.io;
import std.vec;

fn add(g: MutexGuard[Int]) -> () effects { concurrency } capabilities { concurrency } { let mut mine = g; mine.value += 1; }
fn note(g: MutexGuard[Vec[String]], text: String) -> () effects { concurrency } capabilities { concurrency } {
    let mut mine = g;
    mine.value = vec.push(mine.value, f"{text}{mine.value.len}");
}

fn work(count: Mutex[Int], notes: RwLock[Vec[String]]) -> Int effects { concurrency } capabilities { concurrency } {
    for i in 0..100 {
        match lock(count) { Ok(g) => add(g), Err(_) => () };
        if i % 10 == 0 {
            match write_lock(notes) { Ok(g) => note(g, "n"), Err(_) => () };
        }
    }
    0
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let Ok(count) = try_new_mutex(0) else { return 1; };
    let Ok(notes) = try_new_rwlock(["start"]) else { return 1; };
    let mut tasks: Vec[Task[Int]] = [];
    for _ in 0..4 {
        let Ok(task) = try_spawn(|| -> Int { work(count, notes) }) else { return 1; };
        tasks = vec.push(tasks, task);
    }
    for task in tasks { let _ = join_value(task); }
    match lock(count) { Ok(g) => println_int(g.value), Err(_) => println_str("no lock") };
    match read_lock(notes) { Ok(all) => { println_int(all.len); println_str(all[40]); }, Err(_) => println_str("no lock") };
    let _ = close_lock(count);
    0
}
"#,
        &["400", "41", "n40"],
    );
}

/// Each way adds one to the value in the lock, and gives the lock back.
#[test]
fn every_way_to_change_a_guard_reaches_the_lock() {
    assert_clean_output(
        r#"
import std.concurrent;
import std.io;

struct Hold { guard: MutexGuard[Int], note: Int }

fn add(g: MutexGuard[Int]) -> () effects { concurrency } capabilities { concurrency } { let mut mine = g; mine.value += 1; }
fn of_field(h: Hold) -> () effects { concurrency } capabilities { concurrency } { let mut mine = h.guard; mine.value += h.note; }
fn in_field(h: Hold) -> () effects { concurrency } capabilities { concurrency } { let mut mine = h; mine.guard.value += mine.note; }
fn of_tuple(pair: (MutexGuard[Int], Int)) -> () effects { concurrency } capabilities { concurrency } { let (g, n) = pair; let mut mine = g; mine.value += n; }
fn passed_on(g: MutexGuard[Int]) -> () effects { concurrency } capabilities { concurrency } { let mine = g; add(mine); }
fn same[T](x: T) -> T { let mine = x; mine }
fn through(g: MutexGuard[Int]) -> () effects { concurrency } capabilities { concurrency } { let mut mine = same(g); mine.value += 1; }
fn set(g: MutexGuard[Int]) -> () effects { concurrency } capabilities { concurrency } { let mine = guard_set(g, g.value + 1); }
fn set_and_drop(g: MutexGuard[Int]) -> () effects { concurrency } capabilities { concurrency } { let _ = guard_set(g, g.value + 1); }
fn set_and_return(g: MutexGuard[Int]) -> MutexGuard[Int] { guard_set(g, g.value + 1) }

fn change(way: Int, g: MutexGuard[Int]) -> () effects { concurrency } capabilities { concurrency } {
    match way {
        0 => of_field(Hold { guard: g, note: 1 }),
        1 => in_field(Hold { guard: g, note: 1 }),
        2 => of_tuple((g, 1)),
        3 => passed_on(g),
        4 => through(g),
        5 => set(g),
        6 => set_and_drop(g),
        _ => { let _ = set_and_return(g); },
    }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let Ok(count) = try_new_mutex(0) else { return 1; };
    for way in 0..8 {
        match lock_timeout(count, 1000) { Ok(g) => change(way, g), Err(_) => println_str("the lock is closed") };
        match lock_timeout(count, 1000) { Ok(g) => println_int(g.value), Err(_) => println_str("the lock is closed") };
    }
    match lock(count) { Ok(g) => { let _ = guard_set(g, 20); }, Err(_) => () };
    match lock(count) { Ok(g) => println_int(g.value), Err(_) => println_str("no lock") };
    0
}
"#,
        &["1", "2", "3", "4", "5", "6", "7", "8", "20"],
    );
}

const SEND_LOOP: &str = r#"
import std.concurrent;
import std.env;
import std.io;
import std.string;
import std.vec;

fn total(words: Vec[String]) -> Int {
    let mut n = 0;
    for word in words { n = n + len(word); }
    n
}

fn turns() -> Int effects { env } capabilities { env } {
    let text = match env.arg_at(1) { Some(v) => v, None => "0" };
    match string.parse_int(text) { Ok(n) => n, Err(_) => 0 }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let Ok(pair) = try_buffered_channel::[Vec[String]](1) else { return 1; };
    let (tx, rx) = pair;
    let mut words = [f"one{1}", f"two{2}", "static"];
    for _ in 0..turns() {
        BODY
        words = match recv(rx) { Ok(got) => got, Err(_) => [] };
    }
    let _closed = close_receiver(rx);
    println_str(f"{total(words)}");
    0
}
"#;

#[test]
fn sending_a_value_with_one_owner_allocates_nothing() {
    // The queue of the channel gets its memory with the first message, and keeps it.
    let source = SEND_LOOP.replace("BODY", "let _ = send(tx, words);");
    let (one, allocations_for_one, _) = memory_usage(&source, "1");
    let (text, allocations, _) = memory_usage(&source, "10000");
    assert_eq!((one.as_str(), text.as_str()), ("14", "14"));
    assert_eq!(allocations, allocations_for_one);
}

#[test]
fn sending_copies_only_the_blocks_with_several_owners() {
    // The sender keeps the list: its buffer and the two texts that are not
    // static data need a copy for the other thread.
    let source = SEND_LOOP.replace(
        "BODY",
        "let kept = words; let _ = send(tx, words); n = n + kept.len;",
    );
    let source = source.replace("let mut words", "let mut n = 0; let mut words");
    let source = source.replace("{total(words)}", "{total(words)} {n}");
    let (_, few, _) = memory_usage(&source, "10");
    let (text, many, _) = memory_usage(&source, "1010");
    assert_eq!(text, "14 3030");
    assert_eq!(many - few, 3 * 1000);

    // Only the text has another owner, so only the text is copied.
    let source = SEND_LOOP.replace(
        "BODY",
        "let first = words[0]; let mut own: Vec[String] = []; own = vec.push(own, first); let _ = send(tx, own); n = n + len(first);",
    );
    let source = source.replace("let mut words", "let mut n = 0; let mut words");
    let source = source.replace("{total(words)}", "{total(words)} {n}");
    let (_, few, _) = memory_usage(&source, "10");
    let (text, many, _) = memory_usage(&source, "1010");
    assert_eq!(text, "4 4040");
    assert_eq!(many - few, 2 * 1000, "a buffer and a copy of the text");
}

#[test]
fn an_arc_gives_its_value_to_threads_without_a_copy() {
    let source = r#"
import std.concurrent;
import std.env;
import std.io;
import std.string;
import std.vec;

fn read(shared: Arc[Vec[String]], turns: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let mut n = 0;
    for _ in 0..turns {
        match arc_get(shared) {
            Ok(words) => { for word in words { let part = word; n = n + len(part); } },
            Err(_) => (),
        };
    }
    n
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let text = match env.arg_at(1) { Some(v) => v, None => "0" };
    let turns = match string.parse_int(text) { Ok(n) => n, Err(_) => 0 };
    let Ok(shared) = try_arc_new([f"one{1}", f"two{2}", "static"]) else { return 1; };
    let mut tasks: Vec[Task[Int]] = [];
    for _ in 0..8 {
        let Ok(own) = try_arc_clone(shared) else { return 1; };
        let Ok(task) = try_spawn(|| -> Int { read(own, turns) }) else { return 1; };
        tasks = vec.push(tasks, task);
    }
    let mut n = 0;
    for task in tasks { n = n + (match join_value(task) { Ok(v) => v, Err(_) => -1 }); }
    println_str(f"{n} {arc_strong_count(shared)}");
    0
}
"#;
    let (none, allocations_for_none, _) = memory_usage(source, "0");
    let (text, allocations, _) = memory_usage(source, "200");
    assert_eq!((none.as_str(), text.as_str()), ("0 1", "22400 1"));
    assert_eq!(allocations, allocations_for_none);
}

#[test]
fn a_change_of_a_shared_value_stays_in_its_thread() {
    assert_clean_output(
        r#"
import std.concurrent;
import std.io;
import std.string;
import std.vec;

struct Page { title: String, lines: Vec[Vec[String]], next: Option[String] }

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let page = Page { title: f"page {1}", lines: [[f"a{1}"], [f"b{2}", "c"]], next: Some(f"page {2}") };
    let kept = page;
    let Ok(shared) = try_arc_new(page) else { return 1; };
    let mut tasks: Vec[Task[String]] = [];
    for id in 0..8 {
        let Ok(own) = try_arc_clone(shared) else { return 1; };
        let Ok(task) = try_spawn(|| -> String {
            match arc_get(own) {
                Ok(got) => {
                    let mut lines = got.lines;
                    lines[1] = vec.push(lines[1], f"{got.title}/{id}");
                    lines = vec.push(lines, [f"end {id}"]);
                    f"{lines[1][2]} {lines[1].len} {lines.len}"
                },
                Err(_) => "gone",
            }
        }) else { return 1; };
        tasks = vec.push(tasks, task);
    }
    for task in tasks { println_str(match join_value(task) { Ok(v) => v, Err(_) => "failed" }); }
    let mut mine = kept;
    mine.title = f"{mine.title}!";
    println_str(f"{mine.title} {kept.title} {kept.lines[1].len} {kept.lines.len}");
    println_str(match arc_get(shared) {
        Ok(got) => {
            let next = match got.next { Some(n) => n, None => "none" };
            f"{got.title} {got.lines[1].len} {next}"
        },
        Err(_) => "gone",
    });
    0
}
"#,
        &[
            "page 1/0 3 3",
            "page 1/1 3 3",
            "page 1/2 3 3",
            "page 1/3 3 3",
            "page 1/4 3 3",
            "page 1/5 3 3",
            "page 1/6 3 3",
            "page 1/7 3 3",
            "page 1! page 1 2 2",
            "page 1 2 page 2",
        ],
    );
}

#[test]
fn every_kind_of_value_can_cross_threads() {
    // Closures, trait objects, enums, futures, recursive types, maps and a value
    // that is larger than the space that the runtime has for a value in its
    // tables.
    assert_clean_output(
        r#"
import std.box;
import std.concurrent;
import std.io;
import std.map;
import std.string;
import std.traits;
import std.vec;

trait Shape { fn name(self: Self) -> String; }
struct Square { label: String }
impl Shape[Square] { fn name(self: Square) -> String { f"square {self.label}" } }

enum Step { Stop, Say(String), Many(Vec[Vec[String]]) }

struct Wide { a: String, b: String, c: String, d: String, e: Vec[String], f: Int }

enum Chain { End, Link(String, Box[Chain]) }

fn text(chain: Chain) -> String {
    match chain { End => ".", Link(word, rest) => f"{word} {text(*rest)}" }
}

fn show(step: Step) -> String {
    match step {
        Stop => "stop",
        Say(text) => text,
        Many(steps) => {
            let mut out = "";
            for words in steps {
                for word in words { out = f"{out}[{word}]"; }
            }
            out
        },
    }
}

async fn greet(name: String, words: Vec[String]) -> String { f"{name} {words.len}" }
async fn greet_twice(name: String) -> String {
    let first = await greet(name, [name, f"x{name}"]);
    f"{first} {name}"
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let name = f"n{1}";
    let say = || -> String { f"closure {name}" };
    let Ok(shared) = try_arc_new(say) else { return 1; };
    let Ok(first) = try_spawn(|| -> String {
        match arc_get(shared) { Ok(f) => f(), Err(_) => "gone" }
    }) else { return 1; };
    println_str(match join_value(first) { Ok(v) => v, Err(_) => "failed" });
    println_str(say());

    let shape: dyn Shape = Square { label: name };
    let Ok(held) = try_arc_new(shape) else { return 1; };
    println_str(match arc_get(held) { Ok(s) => s.name(), Err(_) => "gone" });
    println_str(shape.name());

    let steps = Many([[name, "still"], [f"deep {name}"]]);
    let Ok(steps_channel) = try_buffered_channel::[Vec[Step]](2) else { return 1; };
    let _ = send(steps_channel.0, [steps, Stop(), Say(name)]);
    let Ok(second) = try_spawn(|| -> String {
        match recv(steps_channel.1) {
            Ok(got) => {
                let mut out = "";
                for step in got { out = f"{out}{show(step)} "; }
                out
            },
            Err(_) => "gone",
        }
    }) else { return 1; };
    println_str(match join_value(second) { Ok(v) => v, Err(_) => "failed" });
    println_str(show(steps));
    let _closed = close_receiver(steps_channel.1);

    let wide = Wide { a: name, b: f"b{2}", c: "c", d: name, e: [name, f"e{3}"], f: 7 };
    let Ok(lock_of_wide) = try_new_rwlock(wide) else { return 1; };
    let Ok(third) = try_spawn(|| -> String {
        match read_lock(lock_of_wide) { Ok(w) => f"{w.a}{w.b}{w.c}{w.d}{w.e[1]}{w.f}", Err(_) => "gone" }
    }) else { return 1; };
    println_str(match join_value(third) { Ok(v) => v, Err(_) => "failed" });
    println_str(match read_lock(lock_of_wide) { Ok(w) => f"{w.e.len} {wide.e.len}", Err(_) => "gone" });
    let _closed_lock = close_rwlock(lock_of_wide);

    let mut chain = Link(name, box.new_box(Link(f"b{4}", box.new_box(End()))));
    let Ok(shared_chain) = try_arc_new(chain) else { return 1; };
    let Ok(chains) = try_buffered_channel::[Vec[Chain]](1) else { return 1; };
    let _ = send(chains.0, [chain, chain, Link("new", box.new_box(chain))]);
    let Ok(fourth) = try_spawn(|| -> String {
        let mut out = match arc_get(shared_chain) { Ok(c) => text(c), Err(_) => "gone" };
        match recv(chains.1) {
            Ok(got) => { for c in got { out = f"{out} {text(c)}"; } },
            Err(_) => { out = "gone"; },
        }
        out
    }) else { return 1; };
    println_str(match join_value(fourth) { Ok(v) => v, Err(_) => "failed" });
    chain = match chain { Link(word, rest) => Link(f"{word}!", rest), End => End() };
    println_str(text(chain));
    let _closed_chains = close_receiver(chains.1);

    let mut notes: Map[String, Vec[String]] = map.new_map();
    notes = map.insert(notes, name, wide.e);
    let Ok(maps) = try_buffered_channel::[Map[String, Vec[String]]](1) else { return 1; };
    let _ = send(maps.0, notes);
    let Ok(fifth) = try_spawn(|| -> String {
        let Ok(got) = recv(maps.1) else { return "gone"; };
        map.insert(got, "new", [f"new{5}"]);
        let Some(words) = map.get(got, "n1") else { return "lost"; };
        let longer = vec.push(words, "more");
        f"{longer.debug()} {map.size(got)}"
    }) else { return 1; };
    println_str(vec.push(wide.e, name).debug());
    println_str(match join_value(fifth) { Ok(v) => v, Err(_) => "failed" });
    let _closed_maps = close_receiver(maps.1);

    // Nobody runs these. They end with the last owner.
    let Ok(waiting) = try_arc_new(greet_twice(name)) else { return 1; };
    println_str(f"{arc_strong_count(waiting)} {name}");
    0
}
"#,
        &[
            "closure n1",
            "closure n1",
            "square n1",
            "square n1",
            "[n1][still][deep n1] stop n1 ",
            "[n1][still][deep n1]",
            "n1b2cn1e37",
            "2 2",
            "n1 b4 . n1 b4 . n1 b4 . new n1 b4 .",
            "n1! b4 .",
            r#"["n1", "e3", "n1"]"#,
            r#"["n1", "e3", "more"] 2"#,
            "1 n1",
        ],
    );
}

#[test]
fn a_guard_changes_the_value_of_a_mutex_in_place() {
    let source = r#"
import std.concurrent;
import std.env;
import std.io;
import std.string;
import std.vec;

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let text = match env.arg_at(1) { Some(v) => v, None => "0" };
    let turns = match string.parse_int(text) { Ok(n) => n, Err(_) => 0 };
    let start: Vec[Int] = vec.new_vec_with_capacity(2000);
    let Ok(numbers) = try_new_mutex(start) else { return 1; };
    for i in 0..turns {
        match lock(numbers) {
            Ok(held) => {
                let mut guard = held;
                guard.value = vec.push(guard.value, i);
                unlock_guard(guard);
            },
            Err(_) => (),
        };
    }
    match lock(numbers) {
        Ok(guard) => { println_str(f"{guard.value.len}"); unlock_guard(guard); },
        Err(_) => (),
    };
    0
}
"#;
    let (_, few, _) = memory_usage(source, "10");
    let (length, many, _) = memory_usage(source, "1010");
    assert_eq!(length, "1010");
    assert_eq!(many, few);
}

/// Nine kinds of changes behind a lock, each with a lock of its own. The program gets
/// the number of the kind and how often it runs.
const CHANGES_BEHIND_A_LOCK: &str = r#"
import std.box;
import std.concurrent;
import std.env;
import std.io;
import std.string;
import std.vec;

struct State {
    names: Vec[String],
    total: Int,
}

struct Node {
    name: String,
    next: Option[Box[Node]],
}

fn line(i: Int) -> String {
    f"line {i}"
}

fn lines(count: Int) -> Vec[String] {
    let mut all: Vec[String] = [];
    for i in 0..count {
        all = vec.push(all, line(i));
    };
    all
}

fn pushes(count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let start: Vec[String] = [];
    let Ok(shared) = try_new_mutex(start) else { return 0 - 1; };
    for i in 0..count {
        let Ok(taken) = lock(shared) else { return 0 - 1; };
        let mut guard = taken;
        guard.value = vec.push(guard.value, line(i));
    };
    let Ok(guard) = lock(shared) else { return 0 - 1; };
    guard.value.len
}

fn fields(count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let Ok(shared) = try_new_mutex(State { names: [], total: 0 }) else { return 0 - 1; };
    for i in 0..count {
        let Ok(taken) = lock(shared) else { return 0 - 1; };
        let mut guard = taken;
        guard.value.names = vec.push(guard.value.names, line(i));
        guard.value.total += 1;
    };
    let Ok(guard) = lock(shared) else { return 0 - 1; };
    guard.value.names.len + guard.value.total
}

fn boxed(count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let Ok(shared) = try_new_mutex(new_box(State { names: [], total: 0 })) else { return 0 - 1; };
    for i in 0..count {
        let Ok(taken) = lock(shared) else { return 0 - 1; };
        let mut guard = taken;
        (*guard.value).names = vec.push((*guard.value).names, line(i));
        (*guard.value).total += 1;
    };
    let Ok(guard) = lock(shared) else { return 0 - 1; };
    (*guard.value).names.len + (*guard.value).total
}

fn sets(count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let Ok(shared) = try_new_mutex(lines(count)) else { return 0 - 1; };
    for i in 0..count {
        let Ok(taken) = lock(shared) else { return 0 - 1; };
        let mut guard = taken;
        guard.value[i] = "x";
    };
    let Ok(guard) = lock(shared) else { return 0 - 1; };
    guard.value.len
}

fn texts(count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let Ok(shared) = try_new_mutex(lines(count)) else { return 0 - 1; };
    for i in 0..count {
        let Ok(taken) = lock(shared) else { return 0 - 1; };
        let mut guard = taken;
        guard.value[i] += "x";
    };
    let Ok(guard) = lock(shared) else { return 0 - 1; };
    guard.value[count - 1].len()
}

fn rows(count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let mut start: Vec[Vec[Int]] = [];
    for i in 0..count {
        start = vec.push(start, [i]);
    };
    let Ok(shared) = try_new_mutex(start) else { return 0 - 1; };
    for i in 0..count {
        let Ok(taken) = lock(shared) else { return 0 - 1; };
        let mut guard = taken;
        guard.value[0] = vec.push(guard.value[0], i);
    };
    let Ok(guard) = lock(shared) else { return 0 - 1; };
    guard.value[0].len
}

fn list(count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let Ok(shared) = try_new_mutex(Node { name: "end", next: None }) else { return 0 - 1; };
    for i in 0..count {
        let Ok(taken) = lock(shared) else { return 0 - 1; };
        let mut guard = taken;
        guard.value = Node { name: line(i), next: Some(new_box(guard.value)) };
    };
    let Ok(guard) = lock(shared) else { return 0 - 1; };
    guard.value.name.len()
}

fn queue(count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let Ok(shared) = try_new_mutex(lines(count)) else { return 0 - 1; };
    for i in 0..count {
        let Ok(taken) = lock(shared) else { return 0 - 1; };
        let mut guard = taken;
        guard.value = vec.push(guard.value, line(i));
        guard.value = vec.remove_at(guard.value, 0);
    };
    let Ok(guard) = lock(shared) else { return 0 - 1; };
    guard.value.len
}

fn readers(count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let start: Vec[String] = [];
    let Ok(shared) = try_new_rwlock(start) else { return 0 - 1; };
    let mut seen = 0;
    for i in 0..count {
        let Ok(taken) = write_lock(shared) else { return 0 - 1; };
        let mut guard = taken;
        guard.value = vec.push(guard.value, line(i));
        unlock_guard(guard);
        let Ok(now) = read_lock(shared) else { return 0 - 1; };
        seen = now.len;
    };
    seen
}

fn number_at(words: Vec[String], at: Int) -> Int {
    match words.get(at) {
        Some(word) => match string.parse_int(word) { Ok(n) => n, Err(_) => 0 },
        None => 0,
    }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let words = args();
    let count = number_at(words, 2);
    let result = match number_at(words, 1) {
        1 => pushes(count),
        2 => fields(count),
        3 => boxed(count),
        4 => sets(count),
        5 => texts(count),
        6 => rows(count),
        7 => list(count),
        8 => queue(count),
        _ => readers(count),
    };
    print_int(result);
    0
}
"#;

#[test]
fn an_unlock_costs_as_much_as_the_change() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, CHANGES_BEHIND_A_LOCK).expect("write source");
    let binary = dir.path().join("changes");
    let output = Command::new(support::liyana())
        .args(["build", "--release"])
        .arg(&file)
        .arg("-o")
        .arg(&binary)
        .output()
        .expect("run liyana build");
    assert!(output.status.success(), "{output:?}");
    for kind in 1..=9 {
        // This needs less than a tenth of a second. With a walk through the whole value
        // or a copy of it for each step, it needs a minute and more.
        let mut child = Command::new(&binary)
            .args([kind.to_string(), "300000".to_string()])
            .stdout(Stdio::null())
            .spawn()
            .expect("run the program");
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait().expect("wait for the program") {
                break status;
            }
            if start.elapsed() > Duration::from_secs(30) {
                child.kill().expect("stop the program");
                child.wait().expect("wait for the program");
                panic!("change {kind} takes longer for a longer value");
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(status.success(), "change {kind}: {status}");
    }
}

#[test]
fn threads_change_a_locked_value_in_turn() {
    // One thread makes the same changes without a lock. The runtime that looks for
    // leaks also stops when a walk leaves out a block that is not shared.
    assert_clean_output(
        r#"
import std.box;
import std.char;
import std.concurrent;
import std.io;
import std.string;
import std.vec;

struct Row {
    name: String,
    words: Vec[String],
}

struct Node {
    name: String,
    next: Option[Box[Node]],
}

struct State {
    turn: Int,
    texts: Vec[String],
    rows: Vec[Row],
    grid: Vec[Vec[String]],
    list: Node,
    boxed: Box[Row],
    deep: Box[Box[String]],
    makers: Vec[Fn() -> String],
}

fn start() -> State {
    State {
        turn: 0,
        texts: ["a", "b"],
        rows: [Row { name: "r", words: ["w"] }],
        grid: [["g"], []],
        list: Node { name: "end", next: None },
        boxed: new_box(Row { name: "b", words: [] }),
        deep: new_box(new_box("d")),
        makers: [],
    }
}

fn mark(node: Node, depth: Int) -> Node {
    match node.next {
        Some(next) => if depth == 0 {
            Node { name: node.name + "!", next: Some(next) }
        } else {
            Node { name: node.name, next: Some(new_box(mark(*next, depth - 1))) }
        },
        None => node,
    }
}

fn change_once(state: RefMut[State]) -> () {
    let turn = (*state).turn;
    let mixed = (turn * 7919 + 13) * 104729 % 1000003;
    let word = f"w{turn}";
    let text_at = mixed / 32 % (*state).texts.len;
    let row_at = mixed / 32 % (*state).rows.len;
    let kind = mixed % 24;
    if kind < 3 {
        (*state).texts = vec.push((*state).texts, word);
    } else if kind == 3 {
        (*state).rows = vec.push((*state).rows, Row { name: word, words: (*state).texts });
    } else if kind == 4 {
        (*state).rows[row_at].name += "x";
    } else if kind == 5 {
        (*state).rows[row_at].words = vec.push((*state).rows[row_at].words, word);
    } else if kind == 6 {
        (*state).texts[text_at] = word;
    } else if kind == 7 && (*state).rows.len > 1 {
        (*state).rows = vec.pop((*state).rows);
    } else if kind == 8 {
        (*state).texts = vec.insert((*state).texts, text_at, word);
    } else if kind == 9 && (*state).texts.len > 2 {
        (*state).texts = vec.remove_at((*state).texts, 0);
    } else if kind == 10 && (*state).texts.len > 2 {
        (*state).texts = vec.remove_at(vec.push((*state).texts, word), text_at);
    } else if kind == 11 && (*state).texts.len > 2 {
        let (_, rest) = vec.swap_remove((*state).texts, text_at);
        (*state).texts = rest;
    } else if kind == 12 {
        (*state).texts = vec.reverse(vec.push((*state).texts, word));
    } else if kind == 13 && (*state).rows.len < 60 {
        (*state).rows = vec.append((*state).rows, vec.slice((*state).rows, 0, 2));
    } else if kind == 14 {
        (*state).grid[turn % 2] = vec.push((*state).grid[turn % 2], word);
    } else if kind == 15 {
        (*state).list = Node { name: word, next: Some(new_box((*state).list)) };
    } else if kind == 16 {
        (*state).list = mark((*state).list, turn % 24);
    } else if kind == 17 {
        (*state).rows[row_at] = (*state).rows[0];
    } else if kind == 18 {
        for at in 0..(*state).texts.len {
            (*state).texts[at] += ".";
        };
    } else if kind == 19 {
        (*(*state).boxed).words = vec.push((*(*state).boxed).words, word);
    } else if kind == 20 {
        (*(*state).boxed).name += "y";
        **(*state).deep += "z";
    } else if kind == 21 {
        let text = **(*state).deep;
        (*state).texts = vec.push((*state).texts, text);
    } else if kind == 22 {
        (*state).rows = vec.push((*state).rows, *(*state).boxed);
        (*state).boxed = new_box((*state).rows[row_at]);
    } else {
        (*state).makers = vec.push((*state).makers, || -> String { word });
    };
    (*state).turn = turn + 1;
}

fn change(state: RefMut[State]) -> () {
    for _i in 0..3 {
        change_once(&mut *state);
    };
}

fn mix(sum: Int, text: String) -> Int {
    let mut result = sum;
    for letter in char.chars(text) {
        result = (result * 31 + char.char_to_int(letter)) % 1000000007;
    };
    result * 31 % 1000000007
}

fn digest(state: State) -> Int {
    let mut sum = state.turn;
    for text in state.texts {
        sum = mix(sum, text);
    };
    for row in state.rows {
        sum = mix(sum, row.name);
        for word in row.words {
            sum = mix(sum, word);
        };
    };
    for words in state.grid {
        for word in words {
            sum = mix(sum, word);
        };
    };
    let mut node = state.list;
    let mut left = true;
    while left {
        sum = mix(sum, node.name);
        match node.next {
            Some(next) => { node = *next; },
            None => { left = false; },
        };
    };
    sum = mix(mix(sum, (*state.boxed).name), **state.deep);
    for word in (*state.boxed).words {
        sum = mix(sum, word);
    };
    for maker in state.makers {
        sum = mix(sum, maker());
    };
    sum
}

fn changed_digest(state: State) -> Int {
    let mut mine = state;
    for _i in 0..10 {
        change(&mut mine);
    };
    digest(mine)
}

fn is_kept(turn: Int) -> Bool {
    turn % 11 == 5
}

// Changes the value when it is the turn of this thread, and keeps some states.
fn take_turn(state: RefMut[State], me: Int, count: Int, kept: RefMut[Vec[State]]) -> Bool {
    if (*state).turn >= count {
        return false;
    };
    if (*state).turn / 3 % 3 == me {
        change(&mut *state);
        if is_kept((*state).turn) {
            *kept = vec.push(*kept, *state);
        };
    };
    true
}

fn sum_of(kept: Vec[State]) -> Int {
    let mut sum = 0;
    for state in kept {
        sum = (sum + digest(state)) % 1000000007;
    };
    sum
}

fn on_mutex(shared: Mutex[State], me: Int, count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let mut kept: Vec[State] = [];
    let mut goes_on = true;
    while goes_on {
        goes_on = match lock(shared) {
            Ok(guard) => {
                let mut mine = guard;
                take_turn(&mut mine.value, me, count, &mut kept)
            },
            Err(_) => false,
        };
    };
    sum_of(kept)
}

fn on_rwlock(shared: RwLock[State], me: Int, count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let mut kept: Vec[State] = [];
    let mut goes_on = true;
    while goes_on {
        goes_on = match write_lock(shared) {
            Ok(guard) => {
                let mut mine = guard;
                take_turn(&mut mine.value, me, count, &mut kept)
            },
            Err(_) => false,
        };
    };
    sum_of(kept)
}

// Reads states while others change the value: a state never changes.
fn reads(shared: RwLock[State], count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let mut wrong = 0;
    let mut goes_on = true;
    while goes_on {
        match read_lock(shared) {
            Ok(state) => {
                if digest(state) != digest(state) {
                    wrong += 1;
                };
                goes_on = state.turn < count;
            },
            Err(_) => { goes_on = false; },
        };
    };
    wrong
}

fn taken(shared: RwLock[State], text: String) -> State effects { panic, concurrency } capabilities { concurrency } {
    match write_lock(shared) {
        Ok(guard) => {
            let mut mine = guard;
            let mut last = mine.value;
            mine.value = start();
            last.texts[0] = text;
            last
        },
        Err(_) => { panic("no lock") },
    }
}

fn digest_of(shared: Mutex[State]) -> Int effects { concurrency } capabilities { concurrency } {
    match lock(shared) {
        Ok(guard) => digest(guard.value),
        Err(_) => 0 - 1,
    }
}

fn started(name: String, work: Fn() -> Int effects { panic, concurrency }) -> Task[Int] effects { panic, concurrency } capabilities { concurrency } {
    match try_spawn_named(name, work) {
        Ok(task) => task,
        Err(_) => { panic("no thread") },
    }
}

fn joined(task: Task[Int]) -> Int effects { concurrency } capabilities { concurrency } {
    match join_value(task) {
        Ok(n) => n,
        Err(_) => 0 - 1000000,
    }
}

fn main() -> Int effects { io, panic, concurrency } capabilities { io, concurrency } {
    let count = 300;
    let mut model = start();
    let mut kept = 0;
    while model.turn < count {
        change(&mut model);
        if is_kept(model.turn) {
            kept = (kept + digest(model)) % 1000000007;
        };
    };
    println_str(f"{model.texts.len} {model.rows.len} {model.makers.len}");

    let Ok(mutex) = try_new_mutex(start()) else { return 1; };
    let mut first: Vec[Task[Int]] = [];
    for me in 0..3 {
        first = vec.push(first, started(f"writer{me}", || -> Int { on_mutex(mutex, me, count) }));
    };
    let mut sum = 0;
    for task in first {
        sum = (sum + joined(task)) % 1000000007;
    };
    println_str(f"mutex {sum == kept}");

    let Ok(rwlock) = try_new_rwlock(start()) else { return 2; };
    let reader = started("reader", || -> Int { reads(rwlock, count) });
    let mut second: Vec[Task[Int]] = [];
    for me in 0..3 {
        second = vec.push(second, started(f"writer{me}", || -> Int { on_rwlock(rwlock, me, count) }));
    };
    sum = 0;
    for task in second {
        sum = (sum + joined(task)) % 1000000007;
    };
    println_str(f"rwlock {sum == kept} {joined(reader)}");

    // The value leaves the lock, and goes to other threads. All of them change it.
    let Ok(guard) = lock(mutex) else { return 3; };
    let mut state = guard.value;
    println_str(f"last {digest(state) == digest(model)}");
    let mut expected_state = state;
    expected_state.texts[0] = f"changed {count}";
    let expected_last = digest(expected_state);
    let mut checks: Vec[Task[Int]] = [];
    let mut expected: Vec[Int] = [];
    for _i in 0..20 {
        change(&mut state);
        let now = state;
        expected = vec.push(expected, changed_digest(now));
        checks = vec.push(checks, started("check", || -> Int { changed_digest(now) }));
    };
    let mut same = 0;
    for at in 0..20 {
        if joined(checks[at]) == expected[at] {
            same += 1;
        };
    };
    println_str(f"sent {same}");

    // The value leaves the lock for good, and goes into another one after a change of
    // one element.
    let Ok(next) = try_new_mutex(taken(rwlock, f"changed {count}")) else { return 4; };
    let task = started("last", || -> Int { digest_of(next) });
    println_str(f"alone {joined(task) == expected_last}");
    0
}
"#,
        &[
            "52 37 16",
            "mutex true",
            "rwlock true 0",
            "last true",
            "sent 20",
            "alone true",
        ],
    );
}

#[test]
fn threads_take_values_out_of_boxes_that_they_share() {
    // A check of the inner box must not change it while the outer one has another owner.
    assert_clean_output(
        r#"
import std.box;
import std.concurrent;
import std.io;
import std.string;
import std.vec;

fn take(shared: Arc[Box[Box[String]]], count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let mut bytes = 0;
    for i in 0..count {
        let Ok(nested) = arc_get(shared) else { return 0 - 1; };
        if i % 2 == 0 {
            let mut text = **nested;
            text += "x";
            bytes += len(text);
        } else {
            let inner = *nested;
            let mut kept = [inner, inner];
            kept = vec.push(kept, inner);
            bytes += len(*kept[2]);
        };
    };
    bytes
}

// Counts the inner box after the unlock, while others do the same.
fn keep(shared: Mutex[Box[Box[String]]], count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let mut bytes = 0;
    for i in 0..count {
        let nested = match lock(shared) {
            Ok(guard) => {
                let mut mine = guard;
                if i % 3 == 0 {
                    mine.value = new_box(new_box(f"text {i % 9}"));
                };
                mine.value
            },
            Err(_) => { return 0 - 1; },
        };
        let inner = *nested;
        let mut kept = [inner, inner];
        kept = vec.push(kept, inner);
        bytes += len(*kept[2]);
    };
    bytes
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let Ok(shared) = try_arc_new(new_box(new_box(f"text {1}"))) else { return 1; };
    let mut tasks: Vec[Task[Int]] = [];
    for i in 0..3 {
        let Ok(mine) = try_arc_clone(shared) else { return 3; };
        let Ok(task) = try_spawn_named(f"taker{i}", || -> Int { take(mine, 2000) }) else { return 2; };
        tasks = vec.push(tasks, task);
    };
    let Ok(locked) = try_new_mutex(new_box(new_box(f"text {1}"))) else { return 4; };
    for i in 0..3 {
        let Ok(task) = try_spawn_named(f"keeper{i}", || -> Int { keep(locked, 2000) }) else { return 5; };
        tasks = vec.push(tasks, task);
    };
    for task in tasks {
        println_int(match join_value(task) { Ok(n) => n, Err(_) => 0 });
    };
    0
}
"#,
        &["13000", "13000", "13000", "12000", "12000", "12000"],
    );
}

#[test]
fn a_value_that_left_a_lock_goes_into_another_one_after_a_change() {
    assert_clean_output(
        r#"
import std.concurrent;
import std.io;
import std.vec;

fn taken(rwlock: RwLock[Vec[String]], text: String) -> Vec[String] effects { concurrency } capabilities { concurrency } {
    match write_lock(rwlock) {
        Ok(guard) => {
            let mut mine = guard;
            let mut last = mine.value;
            mine.value = [];
            last[0] = text;
            last
        },
        Err(_) => [],
    }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let count = 7;
    let Ok(rwlock) = try_new_rwlock([f"a{count}", f"b{count}", f"c{count}"]) else { return 1; };
    for _i in 0..2 {
        let Ok(guard) = write_lock(rwlock) else { return 2; };
        let mut mine = guard;
        mine.value = vec.push(mine.value, f"d{count}");
    };
    let Ok(next) = try_new_mutex(taken(rwlock, f"new {count}")) else { return 3; };
    let Ok(guard) = lock(next) else { return 4; };
    println_str(guard.value[0]);
    println_int(guard.value.len);
    0
}
"#,
        &["new 7", "5"],
    );
}

#[test]
fn closing_a_mutex_drops_its_value_once() {
    let source = format!(
        "import std.probe;\n{NOISY}{}",
        r#"
fn state(m: Mutex[Noisy]) -> String effects { io, concurrency } capabilities { io, concurrency } {
    match lock(m) {
        Ok(guard) => { unlock_guard(guard); "open" },
        Err(Closed) => "closed",
        Err(_) => "other",
    }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let Ok(free) = try_new_mutex(make("free")) else { return 1; };
    println_str(state(free));
    println_str(match close_lock(free) { Ok(_) => "closes", Err(_) => "fails" });
    println_str(state(free));

    // A thread waits for the lock while a guard holds the value.
    let Ok(held) = try_new_mutex(make("held")) else { return 1; };
    let Ok(guard) = lock(held) else { return 1; };
    let Ok(waiting) = try_spawn(|| -> String { state(held) }) else { return 1; };
    println_str(match close_lock(held) { Ok(_) => "closes", Err(_) => "fails" });
    println_str(match join_value(waiting) { Ok(text) => text, Err(_) => "failed" });
    println_str(guard.value.name);
    unlock_guard(guard);

    let nothing: Mutex[Noisy] = mutex_of(0);
    println_str(match close_lock(nothing) { Err(NotFound) => "not found", _ => "other" });
    0
}
"#
    );
    assert_clean_output(
        &source,
        &[
            "open",
            "drop free",
            "closes",
            "closed",
            "closes",
            "closed",
            "held",
            "drop held",
            "not found",
        ],
    );
}

#[test]
fn a_constructor_that_fails_returns_an_error_and_drops_its_value() {
    let source = format!(
        "import std.probe;\n{NOISY}{}",
        r#"
fn code(err: ConcurrencyError) -> String {
    match err { Io => "io", InvalidInput => "invalid", NotFound => "not found", _ => "other" }
}

fn wait_for(rx: Receiver[Int]) -> Int effects { concurrency } capabilities { concurrency } {
    match recv(rx) { Ok(n) => n, Err(_) => -1 }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let Ok(open) = try_channel::[Int]() else { return 1; };
    println_str(match try_channel::[Int]() { Ok(_) => "second channel", Err(err) => code(err) });
    println_str(match try_buffered_channel::[Int](0) { Ok(_) => "no room", Err(err) => code(err) });

    let Ok(held) = try_new_mutex(make("held")) else { return 1; };
    println_str(match try_new_mutex(make("refused")) { Ok(_) => "second mutex", Err(err) => code(err) });

    let rx = open.1;
    let Ok(waiting) = try_spawn(|| -> Int { wait_for(rx) }) else { return 1; };
    {
        let crate_name = make("captured");
        println_str(match try_spawn(|| -> Int { len(crate_name.name) }) { Ok(_) => "second task", Err(err) => code(err) });
    }
    let started: Result[Result[Task[Int], ConcurrencyError], ConcurrencyError] = try_scoped(|scope: Scope| -> Result[Task[Int], ConcurrencyError] {
        try_scope_spawn(scope, || -> Int { 1 })
    });
    println_str(match started {
        Ok(task) => match task { Ok(_) => "third task", Err(err) => code(err) },
        Err(_) => "no scope",
    });
    let _ = send(open.0, 5);
    println_str(match join_value(waiting) { Ok(n) => f"joined {n}", Err(_) => "failed" });
    let _closed = close_receiver(rx);

    let gone: Arc[Int] = arc_of(0);
    println_str(match try_arc_clone(gone) { Ok(_) => "a clone of nothing", Err(err) => code(err) });

    let mut all: Vec[Arc[String]] = [];
    let mut last = "";
    while last == "" {
        match try_arc_new(f"text {all.len}") {
            Ok(shared) => { all = vec.push(all, shared); },
            Err(err) => { last = code(err); },
        };
    }
    println_str(f"{all.len} {last}");
    all = [];
    println_str(match try_arc_new("again") { Ok(shared) => f"count {arc_strong_count(shared)}", Err(err) => code(err) });

    match lock(held) { Ok(guard) => { println_str(guard.value.name); unlock_guard(guard); }, Err(_) => () };
    0
}
"#
    );
    let limits = [
        ("LIYANA_RT_LIMIT_CONC_TASKS", "1"),
        ("LIYANA_RT_LIMIT_CONC_CHANNELS", "1"),
        ("LIYANA_RT_LIMIT_CONC_MUTEXES", "1"),
        ("LIYANA_RT_LIMIT_CONC_ARCS", "4096"),
    ];
    let output = run_with_leak_check(&source, &[], &limits);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stdout}{stderr}");
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        [
            "io",
            "invalid",
            "drop refused",
            "io",
            "drop captured",
            "io",
            "io",
            "joined 5",
            "not found",
            "4096 io",
            "count 1",
            "held",
            // Nobody closes the mutex. The leak check empties it.
            "drop held",
        ]
    );
}

/// Only an `async fn` can wait for a future, and a task is none, so no future
/// changes its thread while it waits (`E1256`, `E1258`). But what it keeps over
/// an `await` can be storage that another thread uses at the same time.
#[test]
fn a_waiting_future_can_share_storage_with_another_thread() {
    assert_clean_output(
        r#"
import std.concurrent;
import std.fs;
import std.io;
import std.string;
import std.vec;

async fn size_of(path: String) -> Int effects { concurrency, fs } capabilities { concurrency, fs } {
    match await async_read_text_submit(path) { Ok(text) => len(text), Err(_) => 1000 }
}

async fn named(name: String) -> String effects { concurrency, fs } capabilities { concurrency, fs } {
    let empty = "/dev/null";
    f"{name}-{await size_of(empty)}"
}

fn total(words: Vec[String]) -> Int {
    let mut sum = 0;
    for word in words { sum = sum + len(word); };
    sum
}

fn use_often(shared: Arc[Vec[String]]) -> Int effects { concurrency } capabilities { concurrency } {
    let mut sum = 0;
    for i in 0..500 {
        sum = sum + match arc_get(shared) { Ok(words) => total(vec.push(words, "x")), Err(_) => 0 };
    };
    sum
}

async fn count(words: Vec[String]) -> Int effects { concurrency, fs } capabilities { concurrency, fs } {
    let name = words[0];
    let longer = vec.push(words, f"{name}!");
    let sum = total(vec.push(longer, name)) + await size_of("/dev/null") + len(f"{name}." + await named(name));
    sum + total(longer) * 100
}

async fn main() -> Int effects { io, fs, concurrency } capabilities { io, fs, concurrency } {
    let Ok(shared) = try_arc_new([f"n{1}", f"w{2}"]) else { return 1; };
    let Ok(other) = try_arc_clone(shared) else { return 1; };
    let Ok(task) = try_spawn(|| -> Int { use_often(other) }) else { return 1; };
    let mut here = 0;
    for i in 0..20 {
        let words = match arc_get(shared) { Ok(found) => found, Err(_) => ["none"] };
        here = here + await count(words) + await count(vec.push(words, "own"));
    };
    println_str(f"{here}");
    println_str(match join_value(task) { Ok(sum) => f"{sum}", Err(_) => "failed" });
    0
}
"#,
        &["34700", "2500"],
    );
}

#[test]
fn map_and_set_values_are_owned_by_the_handle() {
    assert_clean_output(
        r#"
import std.io;
import std.map;
import std.set;
import std.vec;

fn fill(n: Int) -> Map[String, String] {
    let m: Map[String, String] = map.new_map();
    for i in 0..n { let _ = map.insert(m, f"k{i % 3}", f"v{i}"); }
    m
}

fn main() -> Int effects { io } capabilities { io } {
    for _ in 0..10 { let m = fill(4); }
    let m = fill(7);
    let _ = map.remove(m, "k0");
    let value = match map.get(m, "k1") { Some(v) => v, None => "none" };
    println_str(f"{map.size(m)} {value} {map.keys(m).len} {map.entries(m)[1].value}");
    let mut words: Set[String] = set.new_set();
    for i in 0..5 { words = set.add(words, f"w{i % 2}"); }
    println_str(f"{set.set_size(words)}");
    0
}
"#,
        &["2 v4 2 v5", "2"],
    );
}

#[test]
fn a_channel_that_holds_its_own_receiver_is_reported() {
    // The message owns the channel and the channel owns the message, so neither
    // goes away. The `Arc` in it stays open too.
    let output = run_with_leak_check(
        r#"
import std.concurrent;

struct Message { text: String, number: Arc[Int], back: Receiver[Message] }

fn main() -> Int effects { concurrency } capabilities { concurrency } {
    let (tx, rx): (Sender[Message], Receiver[Message]) = buffered_channel(2);
    let _ = send(tx, Message { text: f"left behind {1}", number: arc_new(5), back: rx });
    0
}
"#,
        &[],
        &[],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr={stderr}");
    assert!(stderr.contains("\"memory_leak_detected\""), "{stderr}");
    assert!(stderr.contains("left behind"), "{stderr}");
    let handles = open_handles(&stderr);
    assert_eq!(handles, serde_json::json!({"Arc": 1, "Channel": 1}));
}

#[test]
fn a_lock_that_protects_itself_is_reported() {
    let output = run_with_leak_check(
        r#"
import std.concurrent;

struct Node { me: Option[Mutex[Node]], other: Option[RwLock[Node]] }

fn main() -> Int effects { concurrency } capabilities { concurrency } {
    let m = new_mutex(Node { me: None(), other: None() });
    match lock(m) {
        Ok(guard) => unlock_guard(guard_set(guard, Node { me: Some(m), other: None() })),
        Err(_) => (),
    };
    let rw = new_rwlock(Node { me: None(), other: None() });
    match write_lock(rw) {
        Ok(guard) => unlock_guard(guard_set(guard, Node { me: None(), other: Some(rw) })),
        Err(_) => (),
    };
    0
}
"#,
        &[],
        &[],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr={stderr}");
    let handles = open_handles(&stderr);
    assert_eq!(handles, serde_json::json!({"Mutex": 1, "RwLock": 1}));
}

#[test]
fn the_two_ends_of_a_channel_can_go_at_the_same_time() {
    // Two threads end one channel in each round. Every message is dropped, also
    // when the last receiver comes too late to do it.
    assert_clean_output(
        r#"
import std.concurrent;
import std.io;

// The end of a message sends to another channel, so a `drop` method uses a
// channel at the moment when one ends.
struct Note { log: Sender[Int] }
trait Drop[T] { fn drop(self: T) -> () effects { concurrency } capabilities { concurrency }; }
impl Drop[Note] {
    fn drop(self: Note) -> () effects { concurrency } capabilities { concurrency } { let _sent = try_send(self.log, 1); }
}
fn end_each[T](ends: Receiver[T], mine: AtomicInt, other: AtomicInt, spread: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let mut n = 0;
    loop {
        match recv(ends) {
            Ok(end) => {
                n = n + 1;
                atomic_store(mine, n);
                while atomic_load(other) < n { (); };
                let mut wait = n % spread;
                while wait > 0 { wait = wait - 1; };
            },
            Err(_) => { break; },
        };
    };
    n
}
fn start(rounds: Int, log: Sender[Int]) -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let tx_queue = try_buffered_channel::[Sender[Note]](rounds)?;
    let rx_queue = try_buffered_channel::[Receiver[Note]](rounds)?;
    let senders = tx_queue.1;
    let receivers = rx_queue.1;
    for _ in 0..rounds {
        let ends = try_buffered_channel::[Note](1)?;
        let _sent = try_send(ends.0, Note { log: log });
        let _one = try_send(tx_queue.0, ends.0);
        let _two = try_send(rx_queue.0, ends.1);
    };
    let _a = close_sender(tx_queue.0);
    let _b = close_sender(rx_queue.0);
    let a = atomic_int(0);
    let b = atomic_int(0);
    let one = try_spawn(|| -> Int { end_each(senders, a, b, 1) })?;
    let two = try_spawn(|| -> Int { end_each(receivers, b, a, 61) })?;
    Ok(join_value(one)? + join_value(two)?)
}
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let rounds = 5000;
    let Ok(ends) = try_buffered_channel::[Int](rounds) else { return 1; };
    let ended = ends.1;
    print_int(match start(rounds, ends.0) { Ok(n) => n, Err(_) => -1 });
    let _closed = close_sender(ends.0);
    let mut n = 0;
    loop { match recv_timeout(ended, 2000) { Ok(_) => { n = n + 1; }, Err(err) => { println_str(match err { Closed => "closed", _ => "still open" }); break; } }; };
    print_int(n);
    0
}
"#,
        &["10000", "closed", "5000"],
    );
}

/// Real channels and locks for a program that has its own types with these names. Only
/// a module of `std` can read their numbers.
const REAL_HANDLES: &str = r#"
module std.real;
import std.concurrent;
import std.vec;

pub struct Real { tx: Sender[Int], rx: Receiver[Int], m: Mutex[Int] }

pub fn make() -> Result[Real, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let ends = try_buffered_channel::[Int](4)?;
    Ok(Real { tx: ends.0, rx: ends.1, m: try_new_mutex(7)? })
}
pub fn ids(r: Real) -> Vec[Int] { let a = r.tx.handle; let b = r.rx.handle; let c = r.m.handle; [a, b, c] }
pub fn works(r: Real) -> Bool effects { concurrency } capabilities { concurrency } {
    let sent = match send(r.tx, 5) { Ok(_) => true, Err(_) => false };
    let got = match recv(r.rx) { Ok(n) => n, Err(_) => 0 };
    sent && got == 5 && match lock(r.m) { Ok(g) => { let n = g.value; unlock_guard(g); n == 7 }, Err(_) => false }
}
"#;

#[test]
fn writing_a_handle_field_makes_a_second_name() {
    let dir = tempdir().expect("tempdir");
    std::fs::create_dir(dir.path().join("std")).expect("make std");
    std::fs::write(dir.path().join("std/real.liy"), REAL_HANDLES).expect("write module");
    let file = dir.path().join("main.liy");
    std::fs::write(
        &file,
        r#"
module main;
import std.io;
import std.real;
import std.vec;

struct Sender[T] { handle: Int, }
struct Receiver[T] { handle: Int, }
struct Mutex[T] { handle: Int, }
struct Desk { s: Sender[Int], r: Receiver[Int], m: Mutex[Int] }
impl Desk { fn set(&mut self, id: Int) -> Int { self.m.handle = id; self.m.handle } }

fn desk(id: Int) -> Desk { Desk { s: Sender { handle: id }, r: Receiver { handle: id }, m: Mutex { handle: id } } }
fn whole(id: Int) -> Int { let d = desk(id); d.s.handle + d.r.handle + d.m.handle }
fn field(id: Int) -> Int {
    let mut s: Sender[Int] = Sender { handle: 0 };
    s.handle = id;
    let mut d = desk(0);
    d.r.handle = id;
    d.set(id) + d.r.handle + s.handle
}
fn element(id: Int) -> Int {
    let mut desks = [desk(0), desk(9)];
    desks[1].s.handle = id;
    desks[1].r.handle = id;
    desks[0].m.handle = id;
    let copy = desks;
    copy[1].s.handle + copy[1].r.handle + copy[0].m.handle
}
fn changed(id: Int) -> Int {
    let mut d = desk(id * 3);
    d.s.handle -= id * 2;
    d.r.handle /= 3;
    d.m.handle += id;
    d.m.handle -= id * 3;
    d.s.handle + d.r.handle + d.m.handle
}
fn rename(s: RefMut[Sender[Int]], id: Int) -> Int { s.handle = id * 2; s.handle -= id; s.handle }
fn id_of(m: Ref[Mutex[Int]]) -> Int { m.handle }
fn through(id: Int) -> Int {
    let mut d = desk(id);
    let r = &mut d.r;
    *r = Receiver { handle: id };
    let read = r.handle;
    rename(&mut d.s, id) + read + id_of(&d.m)
}
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let Ok(r) = real.make() else { return 1; };
    let mut good = 0;
    for id in real.ids(r) {
        for n in [whole(id), field(id), element(id), changed(id), through(id)] { good = good + if n == id * 3 { 1 } else { 0 }; };
    };
    print_int(good);
    println_str(if real.works(r) { "works" } else { "closed" });
    0
}
"#,
    )
    .expect("write program");
    let output = run_file_with_leak_check(&file, &[], &[]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stdout, "15\nworks\n", "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");

    // The value that was there before ends, as in `tx = Sender { handle: 0 }`. Only a
    // module of `std` can write the field of the real `Sender`.
    let probe = r#"
module std.probe;
import std.concurrent;
import std.io;

fn probe() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let Ok(ends) = try_buffered_channel::[Int](4) else { return 1; };
    let rx = ends.1;
    let mut tx = ends.0;
    let more = tx;
    tx.handle = 0;
    print_int(match send(more, 6) { Ok(_) => 1, Err(_) => 0 });
    let mut last = more;
    last.handle = last.handle + 0;
    print_int(match recv(rx) { Ok(n) => n, Err(_) => -1 });
    println_str(match recv_timeout(rx, 2000) { Ok(_) => "value", Err(err) => match err { Closed => "closed", _ => "still open" } });
    0
}
"#;
    let main = "import std.probe;\nfn main() -> Int effects { io, concurrency } capabilities { io, concurrency } { probe.probe() }\n";
    std::fs::write(dir.path().join("std/probe.liy"), probe).expect("write probe");
    std::fs::write(&file, main).expect("write program");
    let output = run_file_with_leak_check(&file, &[], &[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "1\n6\nclosed\n", "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

/// The kinds and numbers in the report of open handles.
fn open_handles(stderr: &str) -> serde_json::Value {
    let report = stderr
        .lines()
        .find(|line| line.contains("open_handle_detected"))
        .unwrap_or_else(|| panic!("no report in {stderr}"));
    let report: serde_json::Value = serde_json::from_str(report).expect("report json");
    report["handles"].clone()
}

#[test]
fn one_slot_serves_100_000_channels_and_locks() {
    // The limits allow one of each, so each one has to be gone before the next.
    let output = run_with_leak_check(
        r#"
import std.concurrent;
import std.io;

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let mut made = 0;
    for i in 0..100000 {
        let Ok(ends) = try_buffered_channel::[String](2) else { break; };
        let _ = send(ends.0, "unread");
        let Ok(number) = try_new_mutex(i) else { break; };
        let copy = number;
        made = match lock(copy) { Ok(guard) => made + guard.value - i + 1, Err(_) => made };
    };
    print_int(made);
    0
}
"#,
        &[],
        &[
            ("LIYANA_RT_LIMIT_CONC_CHANNELS", "1"),
            ("LIYANA_RT_LIMIT_CONC_MUTEXES", "1"),
        ],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "100000\n",
        "{stderr}"
    );
}

#[test]
fn a_sender_that_leaves_a_list_or_goes_to_a_thread_closes_its_channel() {
    // The old list does not keep the element, and `main` does not keep the
    // sender that the task got.
    assert_clean_output(
        r#"
import std.concurrent;
import std.io;
import std.vec;
struct Peer { name: String, out: Sender[Int] }
fn say(r: Receiver[Int]) -> String effects { concurrency } capabilities { concurrency } { match try_recv(r) { Ok(n) => f"{n}", Err(Empty) => "empty", Err(Closed) => "closed", Err(_) => "other" } }
fn without_second(peers: Vec[Peer]) -> Vec[Peer] { vec.remove_at(peers, 1) }
fn two(peers: Vec[Peer]) -> (Vec[Peer], Int) { let n = peers.len; (without_second(peers), n) }
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let mut peers: Vec[Peer] = [];
    let mut inputs: Vec[Receiver[Int]] = [];
    for i in 0..4 {
        let Ok(ends) = try_buffered_channel::[Int](2) else { return 1; };
        peers = vec.push(peers, Peer { name: f"p{i}", out: ends.0 });
        inputs = vec.push(inputs, ends.1);
    };
    println_str(f"{say(inputs[0])} {say(inputs[1])} {say(inputs[2])} {say(inputs[3])}");
    peers = without_second(peers);
    println_str(f"{say(inputs[0])} {say(inputs[1])} {say(inputs[2])} {say(inputs[3])}");
    peers = vec.remove_at(peers, 0);
    println_str(f"{say(inputs[0])} {say(inputs[1])} {say(inputs[2])} {say(inputs[3])}");
    let (rest, n) = two(peers);
    println_str(f"{rest.len} {n} {say(inputs[0])} {say(inputs[1])} {say(inputs[2])} {say(inputs[3])}");
    let Ok(e) = try_buffered_channel::[Int](2) else { return 1; };
    let mine = e.0;
    let Ok(task) = try_spawn(|| -> Int { match send(mine, 5) { Ok(_) => 1, Err(_) => 0 } }) else { return 2; };
    let _j = join_value(task);
    println_str(f"{say(e.1)} {say(e.1)}");
    0
}
"#,
        &[
            "empty empty empty empty",
            "empty closed empty empty",
            "closed closed empty empty",
            "1 2 closed closed empty closed",
            "5 closed",
        ],
    );
}

#[test]
fn an_element_that_leaves_a_shared_list_closes_its_channel() {
    // `all` still has the element when it leaves `outs`. When `all` ends, the
    // buffer that both used must not keep it.
    assert_clean_output(
        r#"
import std.concurrent;
import std.io;
import std.vec;
fn say(r: Receiver[Int]) -> String effects { concurrency } capabilities { concurrency } { match try_recv(r) { Ok(n) => f"{n}", Err(Empty) => "o", Err(Closed) => "c", Err(_) => "other" } }
fn state(rs: Vec[Receiver[Int]]) -> String effects { concurrency } capabilities { concurrency } { let mut s = ""; for r in rs { s = f"{s}{say(r)}"; }; s }
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let mut outs: Vec[Sender[Int]] = [];
    let mut inputs: Vec[Receiver[Int]] = [];
    for i in 0..5 {
        let Ok(ends) = try_buffered_channel::[Int](2) else { return 1; };
        outs = vec.push(outs, ends.0);
        inputs = vec.push(inputs, ends.1);
    };
    { let all = outs; outs = vec.remove_at(outs, 0); println_str(f"held {state(inputs)} {all.len}"); };
    println_str(f"first {state(inputs)} {outs.len}");
    { let all = outs; outs = vec.pop(outs); println_str(f"held {state(inputs)} {all.len}"); };
    println_str(f"last {state(inputs)} {outs.len}");
    { let all = outs; let taken = vec.take_at(outs, 0); outs = taken.1; println_str(f"held {state(inputs)} {all.len}"); };
    println_str(f"taken {state(inputs)} {outs.len}");
    { let all = outs; let taken = vec.take_at(outs, 1); outs = taken.1; println_str(f"held {state(inputs)} {all.len}"); };
    println_str(f"taken last {state(inputs)} {outs.len}");
    0
}
"#,
        &[
            "held ooooo 5",
            "first coooo 4",
            "held coooo 4",
            "last coooc 3",
            "held coooc 3",
            "taken ccooc 2",
            "held ccooc 2",
            "taken last ccocc 1",
        ],
    );
}

#[test]
fn a_channel_closes_at_the_same_use_when_every_copy_is_counted() {
    // The gates compare the output of these two builds. A receiver that waits
    // for the end of its channel would never return in one of them.
    let source = r#"
import std.concurrent;
import std.io;
import std.vec;
struct Peer { name: String, out: Sender[Int] }
enum Link { Up(Sender[Int]), Down }
fn say(r: Receiver[Int]) -> String effects { concurrency } capabilities { concurrency } { match try_recv(r) { Ok(n) => f"{n}", Err(Empty) => "open", Err(Closed) => "closed", Err(_) => "other" } }
fn uses(tx: Sender[Int]) -> Int effects { concurrency } capabilities { concurrency } { match send(tx, 1) { Ok(_) => 1, Err(_) => 0 } }
fn call_once(f: Fn() -> Int effects { concurrency }) -> Int effects { concurrency } capabilities { concurrency } { f() }
fn keeps(tx: Sender[Int]) -> Vec[Sender[Int]] { [tx] }
fn pair() -> (Sender[Int], Receiver[Int]) effects { concurrency, panic } capabilities { concurrency } {
    match try_buffered_channel::[Int](2) { Ok(ends) => ends, Err(_) => panic("no channel") }
}
fn main() -> Int effects { io, concurrency, panic } capabilities { io, concurrency } {
    let (a, ra) = pair();
    println_str(f"call that uses {uses(a)} {say(ra)} {say(ra)}");
    let (b, rb) = pair();
    { let kept = keeps(b); };
    println_str(f"call that keeps {say(rb)}");
    let (c, rc) = pair();
    { let name = c; println_str(f"name {say(rc)}"); };
    println_str(f"after the name {say(rc)}");
    let (d, rd) = pair();
    let (e, re) = pair();
    { let either = if say(rd) == "open" { d } else { e }; };
    println_str(f"branch {say(rd)} {say(re)}");
    let (f, rf) = pair();
    let peer = Peer { name: "p", out: f };
    { let out = peer.out; };
    println_str(f"field {say(rf)}");
    let (g, rg) = pair();
    let link = Up(g);
    let n = match link { Up(s) => { let t = s; 1 }, Down => 0 };
    println_str(f"match {n} {say(rg)}");
    let (h, rh) = pair();
    { let run = || -> Int { uses(h) }; let n = run(); };
    println_str(f"closure {say(rh)} {say(rh)}");
    let watch = {
        let (producer, watch) = {
            let (sender, receiver) = pair();
            let run = || -> Int { uses(sender) };
            (run, receiver)
        };
        let n = call_once(producer);
        println_str(f"producer {n} {say(watch)} {say(watch)}");
        watch
    };
    println_str(f"after producer {say(watch)}");
    let (i, ri) = pair();
    let Ok(task) = try_spawn(|| -> Int { uses(i) }) else { return 3; };
    let mut got = 0;
    while true { match recv(ri) { Ok(n) => { got = got + n; }, Err(_) => { break; } }; };
    let joined = join_value(task);
    println_str(f"task {got}");
    0
}
"#;
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write source");
    let output = |option: Option<&str>| {
        let output = Command::new(support::liyana())
            .arg("run")
            .arg(&file)
            .arg("--check-leaks")
            .args(option)
            .output()
            .expect("run aic");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(0), "{option:?} stderr={stderr}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let normal = output(None);
    assert!(normal.contains("call that keeps closed\n"), "{normal}");
    assert!(
        normal.contains("producer 1 1 open\nafter producer closed\n"),
        "{normal}"
    );
    assert!(normal.ends_with("task 1\n"), "{normal}");
    assert_eq!(normal, output(Some("--count-every-copy")));
}

#[test]
fn more_than_4096_channels_and_locks_are_open_at_the_same_time() {
    // Their ids are longer than those of the first 4,096.
    assert_clean_output(
        r#"
import std.concurrent;
import std.io;
import std.vec;

fn first(text: String, rx: Receiver[String]) -> String effects { concurrency } capabilities { concurrency } {
    match try_recv(rx) { Ok(got) => f"{text} {got}", Err(_) => f"{text} nothing" }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let mut ends: Vec[(Sender[String], Receiver[String])] = [];
    let mut locks: Vec[Mutex[String]] = [];
    let mut tables: Vec[RwLock[String]] = [];
    for i in 0..5000 {
        let Ok(pair) = try_buffered_channel::[String](1) else { return 1; };
        let _ = send(pair.0, f"m{i}");
        ends = vec.push(ends, pair);
        let Ok(m) = try_new_mutex(f"l{i}") else { return 2; };
        locks = vec.push(locks, m);
        let Ok(rw) = try_new_rwlock(f"r{i}") else { return 3; };
        tables = vec.push(tables, rw);
    };
    let mut wrong = 0;
    for i in 0..5000 {
        let got = first("got", ends[i].1);
        let held = match lock(locks[i]) { Ok(guard) => guard.value, Err(_) => "" };
        let read = match read_lock(tables[i]) { Ok(text) => text, Err(_) => "" };
        if got != f"got m{i}" || held != f"l{i}" || read != f"r{i}" { wrong = wrong + 1; };
    };
    println_str(f"{ends.len} {locks.len} {tables.len} {wrong}");
    0
}
"#,
        &["5000 5000 5000 0"],
    );
}

#[test]
fn results_of_closure_and_trait_object_calls_are_discarded() {
    // What a closure or `dyn` value returns belongs to the caller, as with
    // `let x = open();`.
    assert_clean_output(
        r#"
import std.io;
import std.map;

struct Conn { data: Map[String, Int] }

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
impl Drop[Conn] {
    fn drop(self: Conn) -> () effects { io } capabilities { io } {
        println_str(f"close {map.size(self.data)}");
        map.close_map(self.data);
    }
}

fn connect(size: Int) -> Conn {
    let data: Map[String, Int] = map.new_map();
    for i in 0..size { let _ = map.insert(data, f"k{i}", i); }
    Conn { data: data }
}

trait Opener { fn open(self: Self) -> Conn; }
struct Sized { size: Int }
impl Opener[Sized] { fn open(self: Sized) -> Conn { connect(self.size) } }

fn main() -> Int effects { io } capabilities { io } {
    let open = || -> Conn { connect(1) };
    let _ = open();
    println_str("closure");
    let opener: dyn Opener = Sized { size: 2 };
    let _ = opener.open();
    println_str("trait object");
    let _: Map[String, Int] = (|| -> Map[String, Int] { map.new_map() })();
    let kept = connect(3);
    println_str("end");
    0
}
"#,
        &[
            "close 1",
            "closure",
            "close 2",
            "trait object",
            "end",
            "close 3",
        ],
    );
}

/// Two implementations: `Viewer` only reads its arguments, `Keeper` keeps them.
const READERS: &str = r#"
import std.io;
import std.string;
import std.vec;

trait Score { fn score(self: Self, text: String) -> Int; }
trait Rate[T] { fn rate(self: T, text: String) -> Int; }

struct Viewer { name: String }
struct Keeper { name: String }

fn view(name: String, text: String) -> Int { len(name) * 10 + len(text) }
fn keep(name: String, text: String) -> Int {
    let kept = [text, name];
    len(kept[1]) * 10 + len(kept[0])
}

impl Score[Viewer] { fn score(self: Viewer, text: String) -> Int { view(self.name, text) } }
impl Score[Keeper] { fn score(self: Keeper, text: String) -> Int { keep(self.name, text) } }
impl Rate[Viewer] { fn rate(self: Viewer, text: String) -> Int { view(self.name, text) } }
impl Rate[Keeper] { fn rate(self: Keeper, text: String) -> Int { keep(self.name, text) } }

fn text(n: Int) -> String { f"text {n}" }
"#;

#[test]
fn every_kind_of_call_agrees_with_the_function_on_who_owns_an_argument() {
    assert_clean_output(
        &format!(
            "{READERS}{}",
            r#"
fn through_value(f: Fn(String, String) -> Int, value: String) -> Int { f(value, value) + f(text(1), value) }
fn through_bound[T: Rate](item: T, value: String) -> Int { item.rate(value) + item.rate(text(10)) }
fn through_dyn(item: dyn Score, value: String) -> Int { item.score(value) + item.score(text(10)) }

fn main() -> Int effects { io } capabilities { io } {
    let value = text(100);
    println_int(view(value, value) + view(text(1), "literal"));
    println_int(keep(value, value) + keep(text(1), "literal"));
    println_int(through_value(view, value) + through_value(keep, value));
    println_int(through_bound(Viewer { name: text(1) }, value));
    println_int(through_bound(Keeper { name: text(1) }, value));
    println_int(through_dyn(Viewer { name: text(1) }, value));
    println_int(through_dyn(Keeper { name: text(1) }, value));
    println_str(value);
    0
}
"#
        ),
        &["155", "155", "312", "135", "135", "135", "135", "text 100"],
    );
}

/// Closures, named functions and methods, each with an argument that the function reads, keeps
/// or gives away. The call and the function have to agree, or a value ends twice.
#[test]
fn a_function_value_borrows_what_its_result_cannot_hold() {
    assert_clean_output(
        r#"import std.io;
import std.string;
import std.vec;

struct User { name: String, tags: Vec[String] }
struct Rule { matches: Fn(User) -> Bool, seen: Vec[String] }
enum Entry { One(String), Two(String, String), Nothing }
enum Size { Small, Large(Int) }

trait Judge {
    fn judge(self: Self, user: User) -> Bool;
    fn weigh(self: Self, users: Vec[User], f: Fn(User) -> Int) -> Int;
}
struct Short { most: Int }
struct Known { names: Vec[String] }
impl Judge[Short] {
    fn judge(self: Short, user: User) -> Bool { len(user.name) <= self.most }
    fn weigh(self: Short, users: Vec[User], f: Fn(User) -> Int) -> Int { vec.fold_vec(vec.map_vec(users, f), 0, |a: Int, b: Int| -> Int { a + b }) }
}
impl Judge[Known] {
    fn judge(self: Known, user: User) -> Bool { let names = vec.push(self.names, user.name); names.len > 1 && names[0] == user.name }
    fn weigh(self: Known, users: Vec[User], f: Fn(User) -> Int) -> Int { let all = vec.push(users, user(77)); f(all[0]) + all.len }
}

fn text(prefix: String, n: Int) -> String { f"{prefix}{n}" }
fn user(n: Int) -> User { User { name: text("user", n), tags: [text("a", n), text("b", n)] } }

fn reads(u: User) -> Bool { len(u.name) > 4 }
fn keeps_all(u: User) -> Bool { let all = [u, u]; all.len == 2 && all[1].tags.len == 2 }
fn keeps_part(u: User) -> Bool { let mut tags = u.tags; tags = vec.push(tags, "more"); tags.len == 3 && u.tags.len == 2 }
fn grows(tags: Vec[String]) -> Int { let more = vec.push(tags, "end"); more.len }
fn size_of(u: User) -> Size { if len(u.name) > 5 { Size::Large(len(u.name)) } else { Size::Small() } }

fn ask(f: Fn(User) -> Bool, u: User) -> Bool { f(u) && f(user(500)) && f(u) }
fn ask_once(f: Fn(User) -> Bool, u: User) -> Bool { f(u) }
fn count_of[T](items: Vec[T], f: Fn(T) -> Bool) -> Int { let mut n = 0; for item in items { if f(item) { n += 1; }; }; n }
fn apply[T, U](item: T, f: Fn(T) -> U) -> U { f(item) }
fn both[T](item: T, f: Fn(T, T) -> Bool) -> Bool { f(item, item) }
fn give[T](items: Vec[T], f: Fn(Vec[T]) -> Int) -> Int { f(items) }

fn main() -> Int effects { io } capabilities { io } {
    let users = [user(1), user(22), user(333)];
    println_int(count_of(users, reads) + count_of(users, keeps_all) + count_of(users, keeps_part));
    println_int(count_of(users, |u: User| -> Bool { u.tags.len == 2 }));
    println_int(count_of(users, |u: User| -> Bool { let mut tags = u.tags; tags = vec.push(tags, u.name); tags[2] == u.name }));
    println_int(count_of(users, |u: User| -> Bool { let other = u; let again = other; again.name == u.name }));
    println_int(count_of(users, |u: User| -> Bool { match u { User { name, tags } => { let kept = [name]; kept[0] == name && tags.len == 2 }, } }));
    let entries = [Entry::One(text("one", 1)), Entry::Two(text("t", 1), text("t", 2)), Entry::Nothing()];
    println_int(count_of(entries, |e: Entry| -> Bool { match e { One(t) => { let l = [t, t]; l.len == 2 }, Two(a, b) => { let c = f"{a}{b}"; len(c) == 4 }, Nothing => false, } }));
    if ask(reads, users[0]) { println_str("reads"); } else { println_str("no"); };
    if ask(keeps_all, users[1]) && ask_once(keeps_part, user(9)) { println_str("keeps"); } else { println_str("no"); };
    println_int(give([text("x", 1), text("x", 2)], grows) + give(users, |list: Vec[User]| -> Int { let l = vec.push(list, user(5)); l.len }));
    println_int(users.len);
    let copy = apply(users[0], |u: User| -> User { u });
    println_str(copy.name);
    println_int(apply(user(3), |u: User| -> Int { len(u.name) }));
    println_int(match apply(user(4444), size_of) { Small => 0, Large(n) => n, });
    if both(text("same", 1), |a: String, b: String| -> Bool { a == b }) { println_str("same"); } else { println_str("no"); };
    let judges: Vec[dyn Judge] = [Short { most: 5 }, Known { names: [text("user", 22)] }];
    for judge in judges {
        println_int(count_of(users, |u: User| -> Bool { judge.judge(u) }));
        println_int(judge.weigh(users, |u: User| -> Int { len(u.name) }));
    };
    let rule = Rule { matches: |u: User| -> Bool { len(u.name) > 5 }, seen: [] };
    if (rule.matches)(users[1]) { println_str("rule"); } else { println_str("no"); };
    println_int(vec.count(users, |u: User| -> Bool { len(u.name) > 5 }));
    let found = match vec.find(users, |u: User| -> Bool { len(u.name) == 6 }) { Some(u) => u.name, None => "none" };
    println_str(found);
    let list = vec.fold_vec(users, vec.new_vec(), |out: Vec[String], u: User| -> Vec[String] { vec.push(out, u.name) });
    println_str(string.join(list, ","));
    let sorted = vec.sort(users, |a: User, b: User| -> Bool { len(a.name) > len(b.name) });
    println_str(sorted[0].name);
    println_int(vec.count(vec.map_vec(users, |u: User| -> String { u.name }), |t: String| -> Bool { len(t) > 5 }));
    0
}
"#,
        &[
            "9",
            "3",
            "3",
            "3",
            "3",
            "2",
            "reads",
            "keeps",
            "7",
            "3",
            "user1",
            "5",
            "8",
            "same",
            "1",
            "18",
            "1",
            "9",
            "rule",
            "2",
            "user22",
            "user1,user22,user333",
            "user333",
            "2",
        ],
    );
}

#[test]
fn a_panic_in_a_function_value_releases_what_the_call_lends() {
    assert_clean_output(
        r#"
import std.io;
import std.panic;
import std.string;
import std.vec;

fn text(n: Int) -> String { f"text {n}" }
fn count_loop[T, effect E](items: Vec[T], f: Fn(T) -> Bool effects { E }) -> Int effects { E } {
    let mut n = 0;
    for item in items { if f(item) { n += 1; }; };
    n
}
fn check(word: String, bad: Int) -> Bool effects { panic } {
    let kept = [word, text(9)];
    if word == text(bad) { panic(f"bad {word}"); };
    kept.len == 2
}

fn main() -> Int effects { io, panic } capabilities { io } {
    let words = [text(1), text(2), text(3)];
    for bad in 1..5 {
        match panic.catch(|| vec.count(words, |word: String| -> Bool { check(word, bad) })) {
            Ok(n) => println_int(n),
            Err(info) => println_str(info.message),
        };
        match panic.catch(|| count_loop([text(4), text(bad), text(5)], |word: String| -> Bool { check(word, 2) })) {
            Ok(n) => println_int(n),
            Err(info) => println_str(info.message),
        };
    };
    println_str(words[2]);
    0
}
"#,
        &[
            "bad text 1",
            "3",
            "bad text 2",
            "bad text 2",
            "bad text 3",
            "3",
            "3",
            "3",
            "text 3",
        ],
    );
}

/// `less` panics at its first call, then at its second one, and so on until the sort is done, so
/// each place of the sort is left once with two lists that are half full.
#[test]
fn a_panic_in_the_comparison_of_a_sort_releases_both_lists() {
    assert_clean_output(
        r#"
import std.concurrent;
import std.io;
import std.panic;
import std.traits;
import std.vec;

#[derive(Debug)]
struct Part { key: Int, name: String, more: Option[Vec[String]] }

fn parts(n: Int, order: Int) -> Vec[Part] {
    let mut list: Vec[Part] = [];
    for at in 0..n {
        let key = if order == 0 { at * 7 % 11 } else { if order == 1 { at } else { n - at } };
        let more = if at % 3 == 0 { None } else { Some([f"{at}"]) };
        list = list.push(Part { key: key, name: f"part {at}", more: more });
    };
    list
}

fn main() -> Int effects { concurrency, io, panic } capabilities { concurrency, io } {
    let calls = atomic_int(0);
    let mut panics = 0;
    let mut changed = 0;
    for n in [2, 3, 4, 5, 7, 8, 9, 13, 16, 19, 32] {
        for order in 0..3 {
            let list = parts(n, order);
            let before = list.debug();
            let mut last = 0;
            let mut is_sorted = false;
            while !is_sorted {
                last += 1;
                atomic_store(calls, 0);
                let result = panic.catch(|| vec.sort(list, |a: Part, b: Part| -> Bool {
                    if atomic_add(calls, 1) + 1 == last { io.panic("no order"); };
                    a.key < b.key
                }));
                if result.is_ok() { is_sorted = true; } else { panics += 1; };
                if list.debug() != before { changed += 1; };
            };
        };
    };
    println_str(f"{panics} panics, {changed} changed");
    0
}
"#,
        &["919 panics, 0 changed"],
    );
}

/// The same for more than 512 elements, where the sort writes into the list that it got. `less`
/// panics at each 97th call. The first list has a second owner, and must keep its elements. Only
/// the sort has the other one.
#[test]
fn a_panic_in_the_comparison_of_a_long_sort_releases_the_list_and_the_room() {
    assert_clean_output(
        r#"
import std.concurrent;
import std.io;
import std.panic;
import std.string;
import std.vec;

struct Part { key: Int, name: String, more: Option[Vec[String]] }

fn parts(n: Int) -> Vec[Part] {
    let mut list: Vec[Part] = [];
    for at in 0..n {
        let more = if at % 3 == 0 { None } else { Some([f"{at}"]) };
        list = list.push(Part { key: at * 7919 % 1009, name: f"part {at}", more: more });
    };
    list
}

fn sum(list: Vec[Part]) -> Int {
    let mut sum = 0;
    for part in list {
        let more = match part.more { Some(texts) => texts[0].len(), None => 0 };
        sum = (sum * 31 + part.key + part.name.len() + more) % 1000003;
    };
    sum
}

fn main() -> Int effects { concurrency, io, panic } capabilities { concurrency, io } {
    let calls = atomic_int(0);
    let mut panics = 0;
    let mut changed = 0;
    for n in [513, 1030] {
        let list = parts(n);
        let before = sum(list);
        for is_kept in [true, false] {
            let mut last = 1;
            let mut is_sorted = false;
            while !is_sorted {
                atomic_store(calls, 0);
                let result = panic.catch(|| {
                    let input = if is_kept { list } else { parts(n) };
                    vec.sort(input, |a: Part, b: Part| -> Bool {
                        if atomic_add(calls, 1) + 1 == last { io.panic("no order"); };
                        a.key < b.key
                    }).len()
                });
                if result.is_ok() { is_sorted = true; } else { panics += 1; };
                if sum(list) != before { changed += 1; };
                last += 97;
            };
        };
    };
    println_str(f"{panics > 100}, {changed} changed");
    0
}
"#,
        &["true, 0 changed"],
    );
}

#[test]
fn one_value_can_be_borrowed_changed_and_taken_in_the_same_call() {
    assert_clean_output(
        r#"
import std.io;
import std.string;
import std.vec;

struct Log { text: String, seen: Vec[String] }

impl Log {
    fn add(&mut self, text: String) -> Int {
        self.text = f"{self.text}+{text}";
        self.seen = vec.push(self.seen, text);
        len(text)
    }
    fn restart(&mut self, old: Vec[String]) -> Int {
        self.seen = vec.new_vec();
        self.text = "";
        old.len * 10 + len(old[0])
    }
}

fn extend(taken: Vec[String], read: Vec[String]) -> Vec[String] {
    let longer = vec.push(taken, "end");
    vec.push(longer, f"{read.len}{read[0]}")
}
fn extend_other(read: Vec[String], taken: Vec[String]) -> Vec[String] { extend(taken, read) }

fn main() -> Int effects { io } capabilities { io } {
    let mut log = Log { text: f"text {1}", seen: [f"seen {1}"] };
    println_int(log.add(log.text));
    println_int(log.add(log.seen[0]));
    println_int(log.restart(log.seen));
    println_str(f"[{log.text}] {log.seen.len}");
    let items = [f"item {1}"];
    println_str(extend(items, items)[2]);
    println_str(extend_other(items, items)[2]);
    println_int(items.len);
    let last = [f"last {1}"];
    println_str(extend(last, last)[2]);
    0
}
"#,
        &["6", "6", "36", "[] 0", "1item 1", "1item 1", "1", "1last 1"],
    );
}

#[test]
fn functions_that_call_each_other_borrow_and_take_in_constant_stack() {
    assert_clean_output(
        r#"
import std.io;
import std.string;

fn down(n: Int, label: String, trail: String) -> Int {
    if n == 0 { len(label) * 100 + len(trail) } else { up(n - 1, label, f"{trail}d") }
}
fn up(n: Int, label: String, trail: String) -> Int {
    if n == 0 { len(label) * 100 + len(trail) } else { down(n - 1, label, f"{label}{n % 10}") }
}

fn main() -> Int effects { io } capabilities { io } {
    let label = f"label {1}";
    println_int(down(1000001, label, "start"));
    println_str(label);
    0
}
"#,
        &["709", "label 1"],
    );
}

#[test]
fn a_part_moved_out_of_a_borrowed_parameter_stays_with_the_caller() {
    assert_drop_order(
        r#"
struct Pair { first: Noisy, label: String }

fn look(pair: Pair) -> Int effects { io } capabilities { io } {
    let first = pair.first;
    println_str(f"look {first.name}");
    len(pair.label)
}

fn main() -> Int effects { io } capabilities { io } {
    let pair = Pair { first: make("a"), label: "x" };
    println_int(look(pair));
    println_int(look(pair));
    0
}
"#,
        &["look a", "1", "look a", "1", "drop a"],
    );
}

#[test]
fn a_borrowed_argument_is_released_after_its_last_use() {
    let source = r#"
import std.env;
import std.io;
import std.string;

fn size(text: String) -> Int { len(text) }

fn main() -> Int effects { io, env } capabilities { io, env } {
    let mode = match env.arg_at(1) { Some(v) => v, None => "" };
    let large = string.repeat("x", 1000000);
    let mut total = size(large);
    if mode == "2" {
        let other = string.repeat("y", 1000000);
        total = total + size(other);
    };
    print_int(total);
    0
}
"#;
    let (one, _, one_peak) = memory_usage(source, "1");
    let (two, _, two_peak) = memory_usage(source, "2");
    assert_eq!((one.as_str(), two.as_str()), ("1000000", "2000000"));
    assert!(
        two_peak < one_peak + 1000,
        "the first text is still there: {one_peak} and {two_peak} bytes"
    );
}

/// Types and helpers for the tests of names that borrow. Every string comes
/// from the heap, so a value that is freed too early is found.
const USERS: &str = r#"
import std.io;
import std.string;
import std.vec;

struct User { name: String, tags: Vec[String] }
enum Entry { One(String), Two(String, String), Nothing }

fn text(prefix: String, n: Int) -> String { f"{prefix}{n}" }
fn user(n: Int) -> User { User { name: text("user", n), tags: [text("a", n), text("b", n)] } }
fn keep(u: User) -> User { u }
fn show(items: Vec[String]) -> () effects { io } capabilities { io } {
    let mut line = "";
    for item in items { line = f"{line}{item};"; };
    println_str(line);
}
"#;

fn assert_users_output(body: &str, expected: &[&str]) {
    assert_clean_output(&format!("{USERS}{body}"), expected);
}

#[test]
fn a_name_keeps_its_value_when_the_source_changes() {
    assert_users_output(
        r#"
fn changed() -> String {
    let mut u = user(1);
    let name = u.name;
    u.name = text("new", 1);
    let tags = u.tags;
    u.tags = vec.push(u.tags, text("c", 1));
    f"{name} {u.name} {tags.len} {u.tags.len}"
}

fn moved() -> String {
    let u = user(2);
    let name = u.name;
    let kept = keep(u);
    f"{name} {kept.name}"
}

fn rebuilt() -> User {
    let u = user(3);
    let name = u.name;
    User { name: name, tags: vec.push(u.tags, name) }
}

fn reassigned_in_a_loop() -> String {
    let mut current = text("s", 0);
    let mut line = "";
    for i in 0..3 {
        let before = current;
        current = text(before, i);
        line = f"{line}{before},";
    };
    f"{line}{current}"
}

fn ended_by_an_inner_scope(inner: Bool) -> String {
    let outer = text("outer", 1);
    let picked = if inner { let u = user(4); let name = u.name; name } else { outer };
    f"{picked} {outer}"
}

fn returned_early(stop: Bool) -> String {
    let u = user(5);
    let name = u.name;
    if stop { return name; };
    let tags = u.tags;
    tags[1]
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(changed());
    println_str(moved());
    let u = rebuilt();
    show(u.tags);
    println_str(reassigned_in_a_loop());
    println_str(ended_by_an_inner_scope(true));
    println_str(ended_by_an_inner_scope(false));
    println_str(returned_early(true));
    println_str(returned_early(false));
    0
}
"#,
        &[
            "user1 new1 2 3",
            "user2 user2",
            "a3;b3;user3;",
            "s0,s00,s001,s0012",
            "user4 outer1",
            "outer1 outer1",
            "user5",
            "b5",
        ],
    );
}

#[test]
fn a_name_in_a_pattern_keeps_its_value_when_the_source_changes() {
    assert_users_output(
        r#"
fn changed() -> String {
    let mut found = Some(text("x", 1));
    match found {
        Some(x) => {
            found = None();
            let is_empty = match found { Some(_) => false, None => true };
            f"{x} {is_empty}"
        },
        None => "none",
    }
}

fn moved(entry: Entry) -> Vec[String] {
    let nothing: Vec[String] = [];
    match entry {
        One(a) if len(a) > 5 => vec.push(nothing, a),
        One(a) => [a, a],
        Two(a, b) => vec.push(vec.push(nothing, b), a),
        Nothing => nothing,
    }
}

fn either(result: Result[String, String]) -> Vec[String] {
    match result { Ok(x) | Err(x) => [x] }
}

fn both(result: Result[String, String]) -> String {
    let inner = match result { Ok(x) | Err(x) => x };
    let again = match result { Ok(x) => x, Err(_) => "error" };
    f"{inner} {again}"
}

fn reassigned_in_a_loop() -> String {
    let mut next = Some(text("n", 0));
    let mut line = "";
    let mut i = 0;
    while i < 3 {
        match next {
            Some(value) => {
                i += 1;
                next = if i < 2 { Some(text(value, i)) } else { None() };
                line = f"{line}{value},";
            },
            None => { i += 1; },
        };
    };
    line
}

fn ended_by_an_inner_scope() -> String {
    let part = match user(6) { User { name: name, tags: _ } => name };
    let element = match vec.first(user(7).tags) { Some(tag) => tag, None => "none" };
    f"{part} {element}"
}

fn early(u: User) -> Option[String] {
    let tag = vec.get(u.tags, 1)?;
    Some(tag)
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(changed());
    show(moved(One(text("long text ", 1))));
    show(moved(One(text("t", 1))));
    show(moved(Two(text("t", 1), text("t", 2))));
    show(moved(Nothing()));
    show(either(Ok(text("ok", 1))));
    show(either(Err(text("err", 1))));
    println_str(both(Ok(text("ok", 2))));
    println_str(both(Err(text("err", 2))));
    println_str(reassigned_in_a_loop());
    println_str(ended_by_an_inner_scope());
    match early(user(8)) { Some(tag) => println_str(tag), None => println_str("none") };
    0
}
"#,
        &[
            "x1 true",
            "long text 1;",
            "t1;t1;",
            "t2;t1;",
            "",
            "ok1;",
            "err1;",
            "ok2 ok2",
            "err2 error",
            "n0,n01,",
            "user6 a7",
            "b8",
        ],
    );
}

#[test]
fn a_for_loop_leaves_with_its_item() {
    assert_users_output(
        r#"
fn users() -> Vec[User] { [user(1), user(2), user(3)] }

fn returned(users: Vec[User], name: String) -> Option[User] {
    for u in users { if u.name == name { return Some(u); }; };
    None()
}

fn broken(users: Vec[User], name: String) -> User {
    let mut found = user(0);
    for u in users { if u.name == name { found = u; break; }; };
    found
}

fn part(users: Vec[User], name: String) -> String {
    for u in users { if u.name == name { return u.tags[1]; }; };
    "none"
}

fn from_inside(rows: Vec[Vec[User]], name: String) -> Option[User] {
    'rows: for row in rows {
        for u in row {
            if u.name == "user2" { continue 'rows; };
            if u.name == name { return Some(u); };
        };
    };
    None()
}

// Keeps every item, and leaves with one of them.
fn some_kept(users: Vec[User], name: String) -> Vec[User] {
    let mut out: Vec[User] = [];
    for u in users {
        if u.name == name { return out.push(u); };
        out = out.push(u);
    };
    out
}

fn changed(users: Vec[User], name: String) -> User {
    for u in users {
        if u.name == name {
            let mut own = u;
            own.tags = own.tags.push("new");
            return own;
        };
    };
    user(0)
}

// The loop goes through the items that were there when it started.
fn refilled(name: String) -> User {
    let mut all = users();
    let mut found = user(0);
    for u in all {
        all = [];
        if u.name == name { found = u; break; };
        all = all.push(u);
    };
    all.push(found)[0]
}

fn main() -> Int effects { io } capabilities { io } {
    let kept = users();
    match returned(kept, "user2") { Some(u) => show(u.tags), None => println_str("none") };
    match returned(users(), "user3") { Some(u) => show(u.tags), None => println_str("none") };
    println_str(f"{returned(users(), \"user9\").is_none()}");
    println_str(f"{broken(kept, \"user1\").name} {broken(users(), \"user9\").name}");
    println_str(f"{part(kept, \"user3\")} {part(users(), \"user9\")}");
    let rows = [[user(1), user(2), user(3)], [user(4), user(5)]];
    println_str(f"{from_inside(rows, \"user3\").is_none()} {from_inside(rows, \"user5\").is_some()}");
    println_str(f"{some_kept(users(), \"user2\").len} {some_kept(kept, \"user9\").len}");
    show(changed(kept, "user2").tags);
    show(changed(users(), "user2").tags);
    show(kept[1].tags);
    println_str(refilled("user2").name);
    0
}
"#,
        &[
            "a2;b2;",
            "a3;b3;",
            "true",
            "user1 user0",
            "b3 none",
            "true true",
            "2 3",
            "a2;b2;new;",
            "a2;b2;new;",
            "a2;b2;",
            "user2",
        ],
    );
}

#[test]
fn a_for_loop_that_leaves_with_its_item_ends_the_others_after_it() {
    assert_drop_order(
        r#"
// What a closure holds ends with the last owner of the closure.
struct Named { name: String, call: Fn() -> Int effects { io } }

fn named(name: String) -> Named effects { io } capabilities { io } {
    let noisy = make(name);
    Named { name: name, call: || noisy.name.len() }
}

fn all() -> Vec[Named] effects { io } capabilities { io } {
    [named("one"), named("two"), named("three")]
}

fn returned(items: Vec[Named], name: String) -> Option[Named] effects { io } capabilities { io } {
    for item in items { if item.name == name { return Some(item); }; };
    None()
}

fn main() -> Int effects { io } capabilities { io } {
    let found = returned(all(), "two");
    println_str("returned");
    let mut last = named("none");
    for item in all() {
        println_str(f"see {item.name}");
        if item.name == "two" { last = item; break; };
    };
    println_str(f"end {last.name}");
    if found.is_some() { 0 } else { 1 }
}
"#,
        &[
            "drop one",
            "drop three",
            "returned",
            "see one",
            "see two",
            "drop none",
            "drop one",
            "drop three",
            "end two",
            "drop two",
            "drop two",
        ],
    );
}

#[test]
fn a_for_loop_sees_the_items_that_were_there_when_it_started() {
    assert_users_output(
        r#"
fn pushes() -> Int effects { io } capabilities { io } {
    let mut items = [text("p", 1), text("p", 2)];
    for item in items {
        items = vec.push(items, f"{item}+");
        println_str(item);
    };
    items.len
}

fn replaces() -> Int effects { io } capabilities { io } {
    let mut items = [text("r", 1), text("r", 2)];
    for item in items {
        items = [];
        println_str(item);
        items = vec.push(items, item);
    };
    items.len
}

fn changes_a_field() -> Int effects { io } capabilities { io } {
    let mut u = user(1);
    for tag in u.tags {
        u.tags = vec.push(u.tags, tag);
        println_str(tag);
    };
    u = user(2);
    for tag in u.tags { u = user(3); println_str(tag); };
    u.tags.len
}

fn kept(users: Vec[User]) -> Vec[User] {
    let mut out: Vec[User] = [];
    for u in users { out = vec.push(out, u); };
    out
}

fn find(users: Vec[User], name: String) -> Option[User] {
    for u in users { if u.name == name { return Some(u); }; };
    None()
}

fn last_before(users: Vec[User], stop: String) -> String {
    let mut last = "none";
    for u in users {
        if u.name == stop { break; };
        last = u.name;
    };
    last
}

fn main() -> Int effects { io } capabilities { io } {
    println_int(pushes());
    println_int(replaces());
    println_int(changes_a_field());
    let users = [user(1), user(2), user(3)];
    let copies = kept(users);
    let handed_over = kept([user(4), user(5)]);
    println_int(copies.len + users.len + handed_over.len);
    match find(users, "user2") { Some(u) => show(u.tags), None => println_str("none") };
    println_str(last_before(users, "user3"));
    println_str(last_before(users, "user1"));
    0
}
"#,
        &[
            "p1", "p2", "4", "r1", "r2", "1", "a1", "b1", "a2", "b2", "2", "8", "a2;b2;", "user2",
            "none",
        ],
    );
}

#[test]
fn a_name_keeps_its_value_across_an_await() {
    assert_users_output(
        r#"
async fn next(n: Int) -> Int { n + 1 }
async fn quote(s: String) -> String { f"<{s}>" }

async fn names(n: Int) -> String {
    let mut u = user(n);
    let name = u.name;
    let one = await next(0);
    u = user(n + one);
    let quoted = await quote(name);
    f"{name} {quoted} {u.name}"
}

async fn items(u: User) -> String {
    let mut line = "";
    for tag in u.tags {
        let quoted = await quote(tag);
        line = f"{line}{quoted}{tag}";
    };
    for tag in user(9).tags {
        let one = await next(0);
        line = f"{line},{tag}{one}";
    };
    line
}

async fn parts(found: Option[User]) -> Vec[String] {
    match found {
        Some(u) => {
            let one = await next(0);
            vec.push(u.tags, text("c", one))
        },
        None => [],
    }
}

// The future is dropped while its names still borrow.
fn never_awaited() -> Int { let waiting = names(7); 1 }

async fn main() -> Int effects { io } capabilities { io } {
    let line = await names(1);
    println_str(line);
    let loops = await items(user(3));
    println_str(loops);
    let tags = await parts(Some(user(4)));
    show(tags);
    println_int(never_awaited());
    0
}
"#,
        &[
            "user1 <user1> user2",
            "<a3>a3<b3>b3,a91,b91",
            "a4;b4;c1;",
            "1",
        ],
    );
}

#[test]
fn an_expression_keeps_its_earlier_parts_across_an_await() {
    // `late` waits for a file, so each `await` really leaves the function.
    // What was computed before it has to be in the frame of the future.
    assert_clean_output(
        r#"
import std.fs;
import std.io;
import std.map;
import std.string;
import std.vec;

struct User { name: String, tags: Vec[String] }
fn text(name: String, n: Int) -> String { f"{name}{n}" }

struct Counter { n: Int, log: Vec[String] }
impl Counter {
    fn add(&mut self, k: Int) -> Int {
        self.n = self.n + k;
        self.log = vec.push(self.log, text("k", k));
        self.n
    }
}
fn counter(n: Int) -> Counter { Counter { n: n, log: [text("start", n)] } }
fn joined(a: String, b: String) -> String { f"{a}|{b}" }
fn told(n: Int) -> Int effects { io } capabilities { io } { println_str(f"told {n}"); n }

async fn late() -> Int effects { fs, concurrency } capabilities { fs, concurrency } {
    match await async_read_text_submit("/dev/null") { Ok(t) => len(t), Err(_) => 100 }
}
async fn num(n: Int) -> Int effects { fs, concurrency } capabilities { fs, concurrency } {
    n + await late()
}
async fn word(s: String) -> String effects { fs, concurrency } capabilities { fs, concurrency } {
    text(s, await late())
}
async fn checked(n: Int) -> Result[Int, String] effects { fs, concurrency } capabilities { fs, concurrency } {
    if n > await late() { Ok(n) } else { Err(text("no", n)) }
}

async fn numbers() -> String effects { io, fs, concurrency } capabilities { io, fs, concurrency } {
    let n = 5;
    let sum = await num(1) + await num(2) * await num(3);
    let mixed = told(10) + await num(n) + n;
    let mut v = [1, 2, 3];
    v[await num(1)] = await num(9);
    let mut total = 0;
    while total + 1 < await num(6) { total = total + await num(2); };
    f"{sum} {mixed} {v[await num(1)] + v[await num(2)]} {total} {-(await num(4)) + n}"
}

async fn owned(name: String) -> String effects { fs, concurrency } capabilities { fs, concurrency } {
    let u = User { name: await word("u"), tags: [await word("a"), name, await word("b")] };
    let z = "z";
    let pair = (await word("x"), name, await num(6), await word("y"));
    let line = f"{pair.0} {await word(z)} {pair.3} {pair.2} {await word(pair.1)}";
    let mut tags = "";
    for tag in u.tags { tags = f"{tags}{tag}{await word(tag)};"; };
    f"{u.name} {line} {tags} {joined(name, await word(name))}"
}

async fn receivers() -> String effects { fs, concurrency } capabilities { fs, concurrency } {
    let mut c = counter(1);
    let own = c.add(await num(2)) + c.add(await num(3));
    let temporary = counter(await num(5)).add(await num(6));
    let base = 100;
    let shift = |k: Int| -> Int { k + base };
    let mut m: Map[String, Int] = map.new_map();
    m = map.insert(m, await word("key"), await num(5));
    f"{own} {temporary} {shift(await num(1)) + shift(await num(2))} {map.size(m) + await num(1)}"
}

async fn paths(n: Int) -> Result[String, String] effects { fs, concurrency } capabilities { fs, concurrency } {
    let sum = await num(100) + (await checked(n))? + (await checked(n - 1))?;
    let picked = match (await word("p"), await num(n)) {
        (p, 3) => joined(p, await word("three")),
        (p, _) => p,
    };
    let both = await num(3) > await num(2) && await num(1) == 1;
    Ok(joined(f"{sum} {both}", picked))
}

async fn main() -> Int effects { io, fs, concurrency } capabilities { io, fs, concurrency } {
    println_str(await numbers());
    println_str(await owned("n"));
    println_str(await receivers());
    for n in [3, 2, 1] {
        println_str(match await paths(n) { Ok(text) => text, Err(e) => e });
    };
    0
}
"#,
        &[
            "told 10",
            "7 20 12 6 1",
            "u0 x0 z0 y0 6 n0 a0a00;nn0;b0b00; n|n0",
            "9 11 203 2",
            "105 true|p0|three0",
            "103 true|p0",
            "no0",
        ],
    );
}

/// Instead of `clang`: `main` first makes its future again and again, polls it
/// one time more in each round, and drops it where it waits. The first poll of an
/// operation never finds its result, and the second one waits for it. So each
/// `await` stops once, on a fast machine and on a slow one.
#[cfg(unix)]
const DROPS_AT_EACH_STOP: &str = r##"#!/bin/sh
# stop_once NAME PARAMETERS ARGUMENTS PENDING: a function in place of the poll
# function NAME, which returns PENDING while the operation runs.
stop_once() {
  sed "/^  /s/ i64 @$1(/ i64 @stop_once.$1(/" "$new" > "$new.next"
  mv "$new.next" "$new"
  grep -q "^declare i64 @$1(" "$new" || echo "declare i64 @$1($2)" >> "$new"
  sed -e "s/NAME/$1/g" -e "s/(ARGUMENTS)/($3)/" -e "s/PENDING/$4/" >> "$new" <<'LL'
@stop_once.NAME.op = internal global i64 0
define i64 @stop_once.NAME(ARGUMENTS) {
entry:
  %before = load i64, i64* @stop_once.NAME.op
  %is_known = icmp eq i64 %op, %before
  store i64 %op, i64* @stop_once.NAME.op
  br i1 %is_known, label %ask, label %first
first:
  ret i64 PENDING
ask:
  %rc = call i64 @NAME(ARGUMENTS)
  %runs = icmp eq i64 %rc, PENDING
  br i1 %runs, label %again, label %ended
again:
  call void @aic_rt_time_sleep_ms(i64 1)
  br label %ask
ended:
  ret i64 %rc
}
LL
}
for file in "$@"; do
  case "$file" in
    *.ll)
      new="$file.new"
      sed '/^  /s/ i64 @aic_rt_async_drive(/ i64 @drop_at_each_stop(/' "$file" > "$new"
      grep -q '^declare i64 @aic_rt_async_poll_once' "$file" ||
        echo 'declare i64 @aic_rt_async_poll_once(i8*, i8*, i8*)' >> "$new"
      stop_once aic_rt_conc_join_poll 'i64, i64*' 'i64 %op, i64* %out' 2
      stop_once aic_rt_net_async_poll_int_once 'i64, i64*' 'i64 %op, i64* %out' -1
      stop_once aic_rt_net_async_poll_string_once 'i64, i8**, i64*' \
        'i64 %op, i8** %out, i64* %len' -1
      cat >> "$new" <<'LL'
declare i32 @puts(i8*)
@drop_at_each_stop.text = private constant [5 x i8] c"stop\00"
define i64 @drop_at_each_stop(i8* %last, i8* %last_poll, i8* %out) {
entry:
  br label %round
round:
  %polls = phi i64 [ 0, %entry ], [ %more, %stop ]
  %future = call { i8*, i8*, i8* } @aic_main()
  %frame = extractvalue { i8*, i8*, i8* } %future, 0
  %poll = extractvalue { i8*, i8*, i8* } %future, 1
  %drop = extractvalue { i8*, i8*, i8* } %future, 2
  br label %next
next:
  %count = phi i64 [ 0, %round ], [ %counted, %waits ]
  %enough = icmp eq i64 %count, %polls
  br i1 %enough, label %stop, label %go_on
go_on:
  %rc = call i64 @aic_rt_async_poll_once(i8* %frame, i8* %poll, i8* %out)
  %pending = icmp eq i64 %rc, 1
  br i1 %pending, label %waits, label %finished
waits:
  %counted = add i64 %count, 1
  br label %next
stop:
  call void @aic_rt_async_drop(i8* %frame, i8* %drop)
  %text = getelementptr inbounds [5 x i8], [5 x i8]* @drop_at_each_stop.text, i32 0, i32 0
  %printed = call i32 @puts(i8* %text)
  %more = add i64 %polls, 1
  br label %round
finished:
  call void @aic_rt_async_drop(i8* %frame, i8* %drop)
  ret i64 0
}
LL
      mv "$new" "$file"
      ;;
  esac
done
exec "${LIYANA_REAL_CLANG:-clang}" "$@"
"##;

/// Runs `source` with [`DROPS_AT_EACH_STOP`]. Returns what each round printed.
#[cfg(unix)]
fn rounds_with_a_drop_at_each_stop(source: &str) -> Vec<String> {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempdir().expect("tempdir");
    let clang = dir.path().join("clang.sh");
    std::fs::write(&clang, DROPS_AT_EACH_STOP).expect("write script");
    std::fs::set_permissions(&clang, PermissionsExt::from_mode(0o755)).expect("chmod script");
    let clang = clang.to_str().expect("path");
    let output = run_with_leak_check(source, &[], &[("LIYANA_CLANG", clang)]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stdout}\n{stderr}");
    stdout.split("stop\n").map(str::to_string).collect()
}

#[cfg(unix)]
#[test]
fn a_future_that_is_dropped_while_it_waits_ends_its_network_operation() {
    let start = std::time::Instant::now();
    let rounds = rounds_with_a_drop_at_each_stop(
        r#"
import std.bytes;
import std.concurrent;
import std.io;
import std.net;
import std.probe;
import std.string;
import std.time;

fn listener() -> TcpListener effects { net } capabilities { net } {
    match tcp_listen("127.0.0.1:0") { Ok(l) => l, Err(_) => listener_of(0) }
}
fn address(l: TcpListener) -> String effects { net } capabilities { net } {
    match tcp_local_addr(l) { Ok(a) => a, Err(_) => "" }
}
fn stream(to: String) -> TcpStream effects { net } capabilities { net } {
    match tcp_connect(to, 5000) { Ok(s) => s, Err(_) => stream_of(0) }
}
fn accepted(l: TcpListener) -> TcpStream effects { net } capabilities { net } {
    match tcp_accept(l, 5000) { Ok(s) => s, Err(_) => stream_of(0) }
}
fn comes_later(to: String) -> () effects { net, concurrency, time } capabilities { net, concurrency, time } {
    let _task = try_spawn(|| -> Int {
        sleep_ms(20);
        let s = stream(to);
        sleep_ms(20);
        let _sent = tcp_send(s, bytes.from_string("late"));
        let _end = tcp_recv(s, 10, 5000);
        0
    });
}
async fn accepts(l: TcpListener) -> Int effects { net, concurrency } capabilities { net, concurrency } {
    match await async_accept_submit(l, 60000) {
        Ok(s) => match tcp_close(s) { Ok(_) => 1, Err(_) => 0 },
        Err(_) => -1,
    }
}
async fn receives(s: TcpStream) -> String effects { net, concurrency } capabilities { net, concurrency } {
    match await async_tcp_recv_submit(s, 10, 60000) { Ok(data) => bytes.to_string_lossy(data), Err(_) => "error" }
}
async fn sends(s: TcpStream) -> Int effects { net, concurrency } capabilities { net, concurrency } {
    match await async_tcp_send_submit(s, bytes.from_string("hello")) { Ok(n) => n, Err(_) => -1 }
}
async fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let l = listener();
    comes_later(address(l));
    print_int(await accepts(l.second()));
    comes_later(address(l));
    println_str(await receives(accepted(l)));
    print_int(await sends(stream(address(l))));
    0
}
"#,
    );
    // Three operations, a round without a poll, and the last one without a stop.
    assert_eq!(rounds.len(), 5, "{rounds:?}");
    assert_eq!(rounds.last().map(String::as_str), Some("1\nlate\n5\n"));
    // A drop that waits for its operation takes up to a minute.
    assert!(start.elapsed().as_secs() < 50, "{:?}", start.elapsed());
}

#[cfg(unix)]
#[test]
fn a_future_that_is_dropped_while_it_waits_releases_its_temporaries_once() {
    let rounds = rounds_with_a_drop_at_each_stop(
        r#"
import std.box;
import std.fs;
import std.io;
import std.map;
import std.string;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
trait Say { fn say(self: Self, k: Int) -> Int; }

struct Lease { name: String }
impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } { println_str(f"drop {self.name}"); }
}
impl Lease {
    fn size(self, k: Int) -> Int { len(self.name) + k }
    fn add(&mut self, k: Int) -> Int { len(self.name) + k }
}
struct Pair { first: Lease, second: Lease, tags: Vec[String] }
struct Plain { name: String, tags: Vec[String] }
impl Say[Plain] { fn say(self: Plain, k: Int) -> Int { len(self.name) + k } }

fn lease(name: String) -> Lease effects { io } capabilities { io } {
    println_str(f"make {name}");
    Lease { name: f"{name}" }
}
fn text(p: String, n: Int) -> String { f"{p}{n}" }
fn table(k: String) -> Map[String, Int] { map.insert(map.new_map(), k, 1) }
fn both(a: Lease, b: Lease) -> Int { len(a.name) + len(b.name) }
fn keep(a: Lease, b: Lease) -> Pair { Pair { first: a, second: b, tags: [text("t", 1)] } }
fn sum(a: String, m: Map[String, Int], v: Vec[String], n: Int) -> Int { len(a) + map.size(m) + v.len + n }

async fn late() -> Int effects { fs, concurrency } capabilities { fs, concurrency } {
    match await async_read_text_submit("/dev/null") { Ok(t) => len(t), Err(_) => 100 }
}
async fn word(p: String) -> String effects { fs, concurrency } capabilities { fs, concurrency } {
    text(p, await late())
}
async fn later(name: String) -> Lease effects { io, fs, concurrency } capabilities { io, fs, concurrency } {
    let n = await late();
    lease(name)
}
async fn tried(n: Int) -> Result[Lease, String] effects { io, fs, concurrency } capabilities { io, fs, concurrency } {
    let got = await later("tried");
    if n > 0 { Ok(got) } else { Err("none") }
}

async fn parts_of_a_value() -> Int effects { io, fs, concurrency } capabilities { io, fs, concurrency } {
    let p = Pair { first: lease("a"), second: await later("b"), tags: [text("x", 1), await word("y")] };
    let list = [lease("c"), await later("d"), lease("e")];
    let tuple = (lease("f"), text("s", 1), await word("w"));
    both(p.first, lease("g")) + list.len + len(tuple.1)
}
async fn arguments() -> Int effects { io, fs, concurrency } capabilities { io, fs, concurrency } {
    let a = lease("h");
    let mut p = keep(a, await later("i"));
    p.first = await later("j");
    p.tags = vec.push(p.tags, await word("t"));
    let mut v = [lease("k")];
    v = vec.push(v, await later("l"));
    let n = sum(text("a", 1), table(text("m", 2)), [text("v", 1), await word("v")], await late());
    let q = "q";
    let line = f"{text(q, n)} {await word(text(q, 1))} {p.first.name}";
    len(line) + v.len + lease("m").size(await late()) + lease("n").add(await late())
}
async fn borrowed_and_boxed() -> Int effects { io, fs, concurrency } capabilities { io, fs, concurrency } {
    let b = box.new_box(await later("o"));
    let d: dyn Say = Plain { name: text("n", 1), tags: [await word("p")] };
    let mut total = d.say(await late());
    for l in [lease("p"), lease("q")] { total = total + len(l.name) + await late(); };
    let base = lease("r");
    let shift = |k: Int| -> Int { len(base.name) + k };
    let some = match (lease("s"), await word("u")) { (l, w) => len(l.name) + len(w) };
    total + some + shift(await late()) + len((*b).name)
}
async fn left_early(n: Int) -> Result[Int, String] effects { io, fs, concurrency } capabilities { io, fs, concurrency } {
    let k = both(lease("v"), (await tried(1))?);
    Ok(k + both(lease("w"), (await tried(n))?))
}

async fn main() -> Int effects { io, fs, concurrency } capabilities { io, fs, concurrency } {
    let n = await parts_of_a_value() + await arguments() + await borrowed_and_boxed();
    match await left_early(0) { Ok(_) => n, Err(_) => 0 }
}
"#,
    );
    // The program waits for 22 reads. One round ends before the first of them,
    // and the last one has no stop.
    assert_eq!(rounds.len(), 24, "{rounds:?}");
    for (stops, round) in rounds.iter().enumerate() {
        let names = |what: &str| {
            let mut names = round
                .lines()
                .filter_map(|line| line.strip_prefix(what))
                .collect::<Vec<_>>();
            names.sort_unstable();
            names
        };
        assert_eq!(names("make "), names("drop "), "after {stops} stops");
    }
}

#[test]
fn a_closure_that_is_stored_after_it_was_used_owns_its_captures() {
    assert_users_output(
        r#"
struct Holder { run: Fn(Int) -> String }

fn apply(f: Fn(Int) -> String, n: Int) -> String { f(n) }

fn stored() -> Holder effects { io } capabilities { io } {
    let label = text("stored", 1);
    let f = |n: Int| -> String { f"{label}/{n}" };
    println_str(f(1));
    Holder { run: f }
}

fn returned(early: Bool) -> Fn(Int) -> String effects { io } capabilities { io } {
    let label = text("returned", 1);
    let f = |n: Int| -> String { f"{label}/{n}" };
    println_str(apply(f, 1));
    if early { return f; };
    |n: Int| -> String { f"[{f(n)}]" }
}

fn only_called() -> String {
    let label = text("called", 1);
    let f = |n: Int| -> String { f"{label}/{n}" };
    f"{f(1)} {apply(f, 2)} {label}"
}

fn called_after_a_change() -> String {
    let mut label = text("old", 1);
    let f = |n: Int| -> String { f"{label}/{n}" };
    label = text("new", 1);
    f"{f(1)} {label}"
}

fn returns_its_capture() -> Vec[String] {
    let label = text("capture", 1);
    let f = || -> String { label };
    [f(), f(), label]
}

fn collected() -> Vec[Fn(Int) -> String] {
    let mut all: Vec[Fn(Int) -> String] = [];
    for i in 0..3 {
        let label = text("c", i);
        let f = |n: Int| -> String { f"{label}/{n}" };
        if len(f(i)) > 0 { all = vec.push(all, f); };
    };
    all
}

fn main() -> Int effects { io } capabilities { io } {
    let holder = stored();
    println_str(apply(holder.run, 2));
    println_str(apply(returned(true), 2));
    println_str(apply(returned(false), 2));
    println_str(only_called());
    println_str(called_after_a_change());
    show(returns_its_capture());
    for f in collected() { println_str(f(7)); };
    0
}
"#,
        &[
            "stored1/1",
            "stored1/2",
            "returned1/1",
            "returned1/2",
            "returned1/1",
            "[returned1/2]",
            "called1/1 called1/2 called1",
            "old1/1 new1",
            "capture1;capture1;capture1;",
            "c0/7",
            "c1/7",
            "c2/7",
        ],
    );
}

#[test]
fn long_loops_do_not_use_more_stack() {
    assert_clean_output(
        r#"
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    let mut total = 0;
    let mut i = 0;
    while i < 3000000 {
        let quad = (i, i + 1, i + 2, i + 3);
        let wrapped = Some(quad);
        total = total + (match wrapped { Some(q) => q.3, None => 0 }) % 2;
        i = i + 1;
    }
    print_int(total);
    0
}
"#,
        &["1500000"],
    );
}

/// Programs whose guards look at other values, or change the matched one.
const GUARDS: &str = r#"
struct Holder { item: Option[String], n: Int }

impl Holder {
    fn swap(&mut self, item: Option[String]) -> Bool { self.item = item; true }
}

fn holds(b: Bool) -> Bool { b }
fn nothing() -> Option[String] { None() }
fn or_none(o: Option[String]) -> String { match o { Some(s) => s, None => "none" } }
"#;

fn assert_guards_output(body: &str, expected: &[&str]) {
    assert_users_output(&format!("{GUARDS}{body}"), expected);
}

#[test]
fn a_match_in_a_guard_leaves_the_names_of_the_outer_arm_alone() {
    // Each arm changes the matched value, and still reads its own name then.
    assert_guards_output(
        r#"
fn outer_enum(k: Int) -> String {
    let mut h = Holder { item: Some(text("outer", k)), n: k };
    let inner = Some(text("inner", k));
    match h.item {
        Some(x) if match inner { Some(y) if string.len(y) > k => true, _ => false } => {
            h = Holder { item: Some(text("new", k)), n: 0 };
            let other = text("other", k);
            f"{x} {other} {or_none(h.item)}"
        },
        _ => "wrong arm",
    }
}

fn outer_tuple(k: Int) -> String {
    let mut pair = (text("left", k), text("right", k));
    let inner = (text("inner", k), k);
    match pair {
        (x, y) if match inner { (z, n) if string.len(z) > n => true, _ => false } => {
            pair = (text("new", k), text("newer", k));
            let other = text("other", k);
            f"{x} {y} {other} {pair.0} {pair.1}"
        },
        _ => "wrong arm",
    }
}

fn outer_bool(k: Int) -> String {
    let mut a = Some(text("outer", k));
    let inner = Some(text("inner", k));
    match k > 0 {
        flag if match a {
            Some(x) if match inner { Some(y) if string.len(y) > k => flag, _ => false } => {
                a = None();
                let other = text("other", k);
                string.len(x) == string.len(other)
            },
            _ => false,
        } => or_none(a),
        _ => "wrong arm",
    }
}

fn in_an_argument(k: Int) -> String {
    let mut a = Some(text("outer", k));
    let inner = Some(text("inner", k));
    match a {
        Some(x) if holds(match inner { Some(y) if string.len(y) > k => true, _ => false }) => {
            a = Some(text("new", k));
            let other = text("other", k);
            f"{x} {other} {or_none(a)}"
        },
        _ => "wrong arm",
    }
}

fn in_an_if(k: Int) -> String {
    let mut a = Some(text("outer", k));
    let inner = Some(text("inner", k));
    match a {
        Some(x) if if match inner { Some(y) if string.len(y) > k => true, _ => false } {
            match inner { Some(z) if string.len(z) > 1 => string.len(x) > 1, _ => false }
        } else { false } => {
            a = Some(text("new", k));
            let other = text("other", k);
            f"{x} {other} {or_none(a)}"
        },
        _ => "wrong arm",
    }
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(outer_enum(1));
    println_str(outer_tuple(2));
    println_str(outer_bool(3));
    println_str(in_an_argument(4));
    println_str(in_an_if(5));
    0
}
"#,
        &[
            "outer1 other1 new1",
            "left2 right2 other2 new2 newer2",
            "none",
            "outer4 other4 new4",
            "outer5 other5 new5",
        ],
    );
}

#[test]
fn a_name_that_a_guard_reads_stays_when_the_guard_replaces_its_value() {
    // The guard reads the name for the last time before it puts a new value
    // where the name got its own. The next arms still need the old one.
    assert_guards_output(
        r#"
fn second(b: Bool, t: String) -> Bool { b }

fn in_an_argument(k: Int) -> String {
    let mut best = Some(text("old", k));
    match best {
        Some(x) if second(string.len(x) > 9, if true { best = Some(text("new", k)); "a" } else { "b" }) => "wrong arm",
        Some(y) => f"{y} {or_none(best)}",
        None => "wrong arm",
    }
}

fn puts_the_name_back(k: Int) -> String {
    let mut best = Some(text("old", k));
    match best {
        Some(x) if match (text("a", k), if true { best = Some(x); 1 } else { 2 }) {
            (a, b) if true => true,
            _ => true,
        } => f"{x} {or_none(best)}",
        _ => "wrong arm",
    }
}

fn in_a_guard_of_a_guard(k: Int) -> String {
    let mut best = Some(text("old", k));
    match best {
        Some(x) if match best {
            Some(y) if { best = Some(y); true } => { best = None(); string.len(y) > 1 },
            _ => false,
        } => f"{x} {or_none(best)}",
        _ => "wrong arm",
    }
}

fn in_a_loop(k: Int) -> String {
    let mut best = Some(text("old", k));
    let mut line = "";
    for i in 0..3 {
        match best {
            Some(x) if { best = Some(f"{x}+{i}"); i == 1 } => { line = f"{line}{x} "; },
            Some(y) => { best = None(); line = f"{line}{y} "; best = Some(f"{y}-{i}"); },
            None => { line = "wrong arm"; },
        };
    };
    f"{line}{or_none(best)}"
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(in_an_argument(1));
    println_str(puts_the_name_back(2));
    println_str(in_a_guard_of_a_guard(3));
    println_str(in_a_loop(4));
    0
}
"#,
        &[
            "old1 new1",
            "old2 old2",
            "old3 none",
            "old4 old4-0 old4-0+1 old4-0+1-2",
        ],
    );
}

#[test]
fn a_loop_that_assigns_several_parts_of_a_value_compiles() {
    // The compiler did not end on this one: with each round, the analysis of
    // last uses went from one form of "all of `p` is read" to another.
    assert_clean_output(
        r#"
import std.io;
import std.string;

struct Page { name: String, tags: String, best: Option[String] }

fn page(n: Int) -> Page { Page { name: f"n{n}", tags: f"t{n}", best: Some(f"b{n}") } }

fn main() -> Int effects { io } capabilities { io } {
    let first = page(0);
    let mut p = first;
    for i in 0..4 {
        match p.best {
            Some(x) if if i > 0 { p.name = f"new{i}"; true } else { true } => { p.best = None(); },
            Some(_) => { p = first; },
            None => (),
        };
        if i % 2 == 0 {
            p.tags = f"{p.name}+{i}";
        } else {
            if i > 2 { continue; } else { () };
            println_str(p.tags);
        };
    };
    println_str(f"{p.name} {p.tags} {first.name}");
    0
}
"#,
        &["n0+0", "n0 n0+2 n0"],
    );
}

#[test]
fn nested_loops_and_chains_of_names_do_not_slow_the_compiler_down() {
    // Each loop once took three times as long as the one around it, and each name
    // twice as long as the one before: hours for this program.
    let loops = 20;
    let mut source = String::from(
        "import std.io;\nfn show(a: String, b: String, c: Bool) -> () effects { io } capabilities { io } {\nlet n0 = a; let m0 = b;\n",
    );
    for i in 1..=40 {
        let last = i - 1;
        source.push_str(&format!(
            "let n{i} = if c {{ n{last} }} else {{ m{last} }}; let m{i} = if c {{ m{last} }} else {{ n{last} }};\n"
        ));
    }
    source.push_str("println_str(f\"{n40} {m40}\");\n}\nfn main() -> Int effects { io } capabilities { io } {\nshow(f\"a{1}\", f\"b{2}\", false);\nlet mut s = f\"a{1}\"; let mut t = s;\n");
    for i in 0..loops {
        source.push_str(&format!(
            "for i{i} in 0..1 {{ let u{i} = s; s = f\"{{t}}{{u{i}}}\";\n"
        ));
    }
    source.push_str("t = s;\n");
    source.push_str(&"};\n".repeat(loops));
    source.push_str("println_str(t);\n0\n}\n");
    assert_clean_output(&source, &["a1 b2", &"a1".repeat(loops + 1)]);
}

#[test]
fn names_of_a_value_taken_apart_at_once_keep_their_parts() {
    // The `let` takes a value apart that no other name has. An assignment in
    // the head of the `match` does not make it live shorter.
    assert_users_output(
        r#"
fn from_a_match(u: User) -> String {
    let mut log = "log";
    let User { tags: tags, .. } = match (1, { log = text("new", 1); 1 }) { (a, b) => u };
    f"{vec.vec_len(tags)} {tags[0]} {log}"
}

fn from_a_tuple(k: Int) -> String {
    let mut s = text("old", k);
    let mut o = Some(text("some", k));
    let (a, b) = match (o, if true { o = None(); s = text("new", k); 1 } else { 2 }) { (x, y) => (x, s) };
    let first = match a { Some(q) => q, None => "none" };
    f"{first} {b}"
}

fn main() -> Int effects { io } capabilities { io } {
    let u = user(2);
    println_str(from_a_match(u));
    println_str(from_a_tuple(3));
    show(u.tags);
    0
}
"#,
        &["2 a2 new1", "some3 new3", "a2;b2;"],
    );
}

#[test]
fn a_closure_keeps_what_a_later_argument_replaces() {
    assert_users_output(
        r#"
fn run(f: Fn(Int) -> String, k: Int) -> String { f(k) }

fn as_an_argument(k: Int) -> String {
    let mut s = text("old", k);
    let line = run(|n: Int| -> String { text(s, n) }, if true { s = text("new", k); 1 } else { 2 });
    f"{line} {s}"
}

fn called_at_once(k: Int) -> String {
    let mut s = text("old", k);
    let line = (|n: Int| -> String { text(s, n) })(if true { s = text("new", k); 1 } else { 2 });
    f"{line} {s}"
}

fn through_another_closure(k: Int) -> String {
    let mut s = text("old", k);
    let inner = |n: Int| -> String { text(s, n) };
    let line = run(|n: Int| -> String { text(inner(n), n) }, if true { s = text("new", k); 1 } else { 2 });
    f"{line} {s}"
}

fn from_an_arm(k: Int) -> String {
    let mut s = text("old", k);
    let mut o = Some(text("some", k));
    let line = run(
        match o { Some(x) => |n: Int| -> String { text(x, n) }, None => |n: Int| -> String { text(s, n) } },
        if true { o = None(); s = text("new", k); 1 } else { 2 },
    );
    f"{line} {s}"
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(as_an_argument(1));
    println_str(called_at_once(2));
    println_str(through_another_closure(3));
    println_str(from_an_arm(4));
    0
}
"#,
        &["old11 new1", "old21 new2", "old311 new3", "some41 new4"],
    );
}

#[test]
fn a_guard_that_changes_the_matched_value_does_not_change_the_match() {
    assert_guards_output(
        r#"
fn next_arm(k: Int) -> String {
    let mut h = Holder { item: Some(text("old", k)), n: k };
    let found = match h.item {
        Some(x) if h.swap(nothing()) && string.len(x) > 9 => "wrong arm",
        Some(y) if if true { h.item = Some(text("new", k)); false } else { false } => "wrong arm",
        Some(z) => z,
        None => "wrong arm",
    };
    f"{found} {or_none(h.item)}"
}

fn same_arm(k: Int) -> String {
    let mut h = Holder { item: Some(text("old", k)), n: k };
    let found = match h.item {
        Some(x) if h.swap(Some(text("new", k))) => x,
        _ => "wrong arm",
    };
    f"{found} {or_none(h.item)}"
}

fn tuple(k: Int) -> String {
    let mut a = text("old", k);
    let mut h = Holder { item: Some(text("item", k)), n: k };
    let found = match (a, h.item) {
        (x, _) if if h.swap(nothing()) { a = text("new", k); false } else { false } => x,
        (y, Some(z)) => f"{y} {z}",
        _ => "wrong arm",
    };
    f"{found} {a} {or_none(h.item)}"
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(next_arm(1));
    println_str(same_arm(2));
    println_str(tuple(3));
    0
}
"#,
        &["old1 new1", "old2 new2", "old3 item3 new3 none"],
    );
}

/// The change is inside an argument or a tuple of the guard, next to a use that
/// only borrows the name, or it puts the name itself back.
#[test]
fn a_guard_that_uses_a_name_and_changes_its_source_does_not_change_the_match() {
    assert_guards_output(
        r#"
fn size(s: String) -> Int { len(s) }
fn first(b: Bool, other: String) -> Bool { b }

fn in_an_argument() -> String {
    let mut best: Option[String] = Some(f"old {1}");
    match best {
        Some(x) if first(size(x) > 9, if true { best = Some(f"new {2}"); "a" } else { "b" }) => x,
        Some(y) => y,
        None => "none",
    }
}

fn in_a_tuple() -> String {
    let mut best: Option[String] = Some(f"old {3}");
    match best {
        Some(x) if match (f"{1}", if true { best = Some(x); 1 } else { 2 }) {
            (a, b) if true => true,
            _ => true,
        } => x,
        Some(y) => y,
        None => "none",
    }
}

fn puts_the_name_back() -> String {
    let mut best: Option[String] = Some(f"old {4}");
    match best {
        Some(x) if { best = Some(x); true } => { best = None(); f"{x} {or_none(best)}" },
        Some(y) => y,
        None => "none",
    }
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(in_an_argument());
    println_str(in_a_tuple());
    println_str(puts_the_name_back());
    0
}
"#,
        &["old 1", "old 3", "old 4 none"],
    );
}

/// The assignment has nothing to do with the value that the arms return.
#[test]
fn a_match_with_an_assignment_only_lends_what_its_arms_return() {
    assert_clean_output(
        r#"
import std.io;
import std.vec;

struct User { name: String, tags: Vec[String] }

fn join(v: Vec[String]) -> String {
    let mut all = f"{v.len}";
    for s in v { all = f"{all}/{s}"; };
    all
}

fn in_the_head(user: User) -> () effects { io } capabilities { io } {
    let mut log = "log";
    let User { tags: tags, .. } = match (1, { log = f"head {2}"; 1 }) {
        (a, b) => user,
    };
    println_str(join(tags));
    println_str(log);
}

fn in_a_guard(user: User) -> () effects { io } capabilities { io } {
    let mut log = "log";
    let User { tags: tags, .. } = match true {
        true if if true { log = f"guard {3}"; true } else { true } => user,
        _ => user,
    };
    println_str(join(tags));
    println_str(log);
}

fn main() -> Int effects { io } capabilities { io } {
    let user = User { name: f"n{1}", tags: [f"t{1}", f"u{1}"] };
    in_the_head(user);
    println_str(join(user.tags));
    in_a_guard(user);
    println_str(join(user.tags));
    0
}
"#,
        &[
            "2/t1/u1", "head 2", "2/t1/u1", "2/t1/u1", "guard 3", "2/t1/u1",
        ],
    );
}

/// The variable is empty before each `match`, and the guard fills it. When the guard is
/// false, the function still has to release that value, whatever the arms do.
#[test]
fn a_guard_that_fills_an_empty_variable_leaves_a_value_to_release() {
    let source = format!(
        r#"{NOISY}
fn size(text: String) -> Int {{ string.len(text) }}

fn of_fuzz(k: Int) -> Result[Int, String] {{
    let mut v = f"a{{k}}";
    let list = [v];
    match Some(k) {{
        Some(_) if if k > 0 {{ v = f"b{{k}}"; k > 1 }} else {{ true }} => {{
            v = f"cc{{k}}";
            if size(v) > 2 {{ return Err("left"); }} else {{ () }};
        }},
        Some(_) => {{ }},
        None => {{ }}
    }};
    Ok(list.len())
}}

fn in_a_case(k: Int) -> Vec[Noisy] effects {{ io }} capabilities {{ io }} {{
    let mut v = make(f"a{{k}}");
    let old = [v];
    match Some(k) {{
        Some(n) if {{ v = make(f"b{{n}}"); n == 0 }} => [v],
        _ => old,
    }}
}}

fn in_a_tuple(k: Int) -> Vec[Noisy] effects {{ io }} capabilities {{ io }} {{
    let mut v = make(f"a{{k}}");
    let old = [v];
    match (k, k > 1) {{
        (n, _) if {{ v = make(f"b{{n}}"); n == 0 }} => [v],
        (n, true) if {{ v = make(f"c{{n}}"); n == 5 || n == 2 }} => [v],
        _ => old,
    }}
}}

fn in_a_part(k: Int) -> Vec[Noisy] effects {{ io }} capabilities {{ io }} {{
    let mut v = make(f"a{{k}}");
    let old = [v];
    match Some(Some(k)) {{
        Some(Some(0)) if {{ v = make("b0"); false }} => [v],
        Some(Some(n)) if {{ v = make(f"c{{n}}"); n == 1 }} => [v],
        _ => old,
    }}
}}

/// `None` is the first variant, so the code of `_` could come before the guard.
fn before_a_return(k: Int) -> Vec[Noisy] effects {{ io }} capabilities {{ io }} {{
    let mut v = make(f"a{{k}}");
    let old = [v];
    match Some(k) {{
        Some(n) if {{ v = make(f"b{{n}}"); n == 0 }} => (),
        _ => {{ return old; }},
    }};
    v = make(f"c{{k}}");
    [v]
}}

fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    for k in 0..3 {{
        println_str(match of_fuzz(k) {{ Ok(n) => f"{{n}}", Err(e) => e }});
        for f in [in_a_case, in_a_tuple, in_a_part, before_a_return] {{
            let kept = f(k);
            println_str(f"has {{kept[0].name}}");
        }};
    }};
    0
}}
"#
    );
    let expected = "left,drop a0,has b0,drop b0,drop a0,has b0,drop b0,\
        drop b0,drop c0,has a0,drop a0,drop b0,drop a0,has c0,drop c0,\
        1,drop b1,has a1,drop a1,drop b1,has a1,drop a1,\
        drop a1,has c1,drop c1,drop b1,has a1,drop a1,\
        left,drop b2,has a2,drop a2,drop b2,drop a2,has c2,drop c2,\
        drop c2,has a2,drop a2,drop b2,has a2,drop a2";
    assert_clean_output(&source, &expected.split(',').collect::<Vec<_>>());
}

/// The compiler looks at a loop until nothing changes any more. Here it has to
/// notice that all fields are read, whatever the paths assign.
#[test]
fn a_loop_that_assigns_several_fields_compiles() {
    let source = r#"
import std.io;

struct User { name: String, city: String, note: String }

fn main() -> Int effects { io } capabilities { io } {
    let mut user = User { name: "a", city: "b", note: "c" };
    for turn in 0..3 {
        if turn % 2 == 0 {
            if turn % 2 == 0 {
                println_str(user.city);
                user.note = f"note {turn}";
            };
        };
        if turn % 2 == 0 {
            if turn % 2 == 0 {
                user.city = f"city {turn}";
                continue;
            };
        } else {
            user.name = f"name {turn}";
        };
    };
    println_str(user.name);
    println_str(user.city);
    println_str(user.note);
    0
}
"#;
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write source");
    let mut child = Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .arg("--check-leaks")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run aic");
    let started = Instant::now();
    while child.try_wait().expect("wait for aic").is_none() {
        if started.elapsed() > Duration::from_secs(120) {
            child.kill().expect("stop aic");
            child.wait().expect("wait for aic");
            panic!("the compiler does not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().expect("output of aic");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "b\ncity 0\nname 1\ncity 2\nnote 2\n",
        "stderr={stderr}"
    );
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

/// Maps and values with a `drop` method leave a vector from every place. The
/// leak check fails for a map that stays open or closes twice.
#[test]
fn a_value_leaves_a_vector_and_ends_once() {
    let body = r#"
struct Pair { name: Noisy, m: Map[Int, Int] }

fn four() -> Vec[Noisy] { [make("a"), make("b"), make("c"), make("d")] }
fn pairs() -> Vec[Pair] {
    let mut all: Vec[Pair] = [];
    for i in 0..3 { all = vec.push(all, Pair { name: make(f"pair {i}"), m: map.insert(map.new_map(), i, i) }); };
    all
}
fn maps() -> Vec[Map[Int, Int]] {
    [map.insert(map.new_map(), 7, 0), map.insert(map.new_map(), 7, 1), map.insert(map.new_map(), 7, 2)]
}
fn names(v: Vec[Noisy]) -> String {
    let mut line = "";
    let mut i = 0;
    while i < v.len { line = f"{line}{v[i].name}"; i = i + 1; };
    line
}
fn name_of(item: Option[Noisy]) -> String { match item { Some(n) => n.name, None => "nothing" } }
fn number_of(item: Option[Map[Int, Int]]) -> Int {
    match item { Some(m) => match map.get(m, 7) { Some(n) => n, None => -1 }, None => -2 }
}

fn main() -> Int effects { io } capabilities { io } {
    let mut i = -1;
    while i < 5 {
        if true {
            let (item, rest) = vec.take_at(four(), i);
            println_str(f"take {i}: {name_of(item)}, {names(rest)}");
        };
        if true {
            let (item, rest) = vec.swap_remove(four(), i);
            println_str(f"swap {i}: {name_of(item)}, {names(rest)}");
        };
        let (a, left) = vec.take_at(maps(), i);
        let (b, others) = vec.swap_remove(maps(), i);
        println_str(f"maps {number_of(a)} {number_of(b)} {left.len} {others.len}");
        i = i + 1;
    };
    if true { let (_, rest) = vec.take_at(four(), 1); println_str(names(rest)); };
    if true { let (item, _) = vec.swap_remove(four(), 1); println_str(name_of(item)); };
    vec.take_at(four(), 3);
    println_str("pairs");
    let (first, rest) = vec.swap_remove(pairs(), 0);
    match first { Some(pair) => println_int(map.size(pair.m)), None => () };
    println_int(rest.len);
    0
}
"#;
    let output = run_with_leak_check(&format!("{NOISY}{body}"), &[], &[]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
    let lines: Vec<&str> = stdout.lines().collect();
    let shown: Vec<&str> = (lines.iter().copied())
        .filter(|line| !line.starts_with("drop "))
        .collect();
    assert_eq!(
        shown,
        [
            "take -1: nothing, abcd",
            "swap -1: nothing, abcd",
            "maps -2 -2 3 3",
            "take 0: a, bcd",
            "swap 0: a, dbc",
            "maps 0 0 2 2",
            "take 1: b, acd",
            "swap 1: b, adc",
            "maps 1 1 2 2",
            "take 2: c, abd",
            "swap 2: c, abd",
            "maps 2 2 2 2",
            "take 3: d, abc",
            "swap 3: d, abc",
            "maps -2 -2 3 3",
            "take 4: nothing, abcd",
            "swap 4: nothing, abcd",
            "maps -2 -2 3 3",
            "acd",
            "b",
            "pairs",
            "1",
            "2",
        ],
        "{stdout}"
    );
    // The two vectors of a turn, and the three that lose a part or both.
    for name in ["a", "b", "c", "d"] {
        let ends = lines.iter().filter(|line| **line == format!("drop {name}"));
        assert_eq!(ends.count(), 6 * 2 + 3, "{name} in {stdout}");
    }
    for name in ["pair 0", "pair 1", "pair 2"] {
        let ends = lines.iter().filter(|line| **line == format!("drop {name}"));
        assert_eq!(ends.count(), 1, "{name} in {stdout}");
    }
}

/// The second owner of a vector, a loop over it, a name for an element and an
/// arm of a match see the values from before the removals.
#[test]
fn removals_do_not_change_what_others_read() {
    assert_clean_output(
        r#"
import std.io;
import std.vec;

struct Bag { items: Vec[String] }

fn texts(n: Int) -> Vec[String] {
    let mut v: Vec[String] = [];
    for i in 0..n { v = vec.push(v, f"text {i}"); };
    v
}
fn text_of(item: Option[String]) -> String { match item { Some(s) => s, None => "nothing" } }

fn second_owner() -> () effects { io } capabilities { io } {
    let all = texts(300);
    let (a, front) = vec.take_at(all, 0);
    let (b, middle) = vec.take_at(all, 7);
    let (c, swapped) = vec.swap_remove(all, 7);
    println_str(f"{text_of(a)} {text_of(b)} {text_of(c)}, {front[0]} {middle[7]} {swapped[7]}, {all[0]} {all[7]} {all.len}");
    let mut part = all;
    while part.len > 2 { part = vec.remove_at(part, 0); };
    println_str(f"{part[0]} {part[1]}, {all[0]} {all[299]}");
}

fn in_a_loop() -> () effects { io } capabilities { io } {
    let mut v = texts(400);
    let first = v[0];
    let last = v[399];
    let mut turns = 0;
    let mut seen = "";
    for s in v {
        if v.len > 0 { v = vec.remove_at(v, 0); };
        if v.len > 1 { v = vec.pop(v); };
        turns = turns + 1;
        seen = s;
    };
    println_str(f"{turns} {seen}, {first} {last}, {v.len}");

    let mut bag = Bag { items: texts(400) };
    let kept = bag.items[398];
    turns = 0;
    for s in bag.items {
        let (item, rest) = vec.swap_remove(bag.items, 1);
        bag.items = rest;
        turns = turns + 1;
        seen = s;
    };
    println_str(f"{turns} {seen}, {kept}, {bag.items[0]} {bag.items.len}");
}

fn in_an_arm() -> () effects { io } capabilities { io } {
    let mut v = texts(300);
    match vec.get(v, 5) {
        Some(s) => {
            while v.len > 1 { v = vec.pop(v); };
            println_str(f"{s}, {v[0]}");
        },
        None => println_str("nothing"),
    };
}

fn main() -> Int effects { io } capabilities { io } {
    second_owner();
    in_a_loop();
    in_an_arm();
    0
}
"#,
        &[
            "text 0 text 7 text 7, text 1 text 8 text 299, text 0 text 7 300",
            "text 298 text 299, text 0 text 299",
            "400 text 399, text 0 text 399, 0",
            "400 text 399, text 398, text 0 1",
            "text 5, text 0",
        ],
    );
}

#[test]
fn a_vector_that_lost_most_items_gives_its_room_back() {
    // From the limit review: vectors of one item that had 20,000.
    let kept = r#"
import std.env;
import std.io;
import std.string;
import std.vec;

fn last(n: Int) -> Vec[Int] {
    let mut v: Vec[Int] = [];
    for i in 0..n { v = vec.push(v, i); };
    while v.len > 1 { v = vec.remove_at(v, 0); };
    v
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let text = match env.arg_at(1) { Some(v) => v, None => "0" };
    let count = match string.parse_int(text) { Ok(n) => n, Err(_) => 0 };
    let mut keep: Vec[Vec[Int]] = [];
    for i in 0..count { keep = vec.push(keep, last(20000)); };
    let mut total = 0;
    for v in keep { total = total + v[0]; };
    print_int(total);
    0
}
"#;
    let (_, _, one_peak) = memory_usage(kept, "1");
    let (total, _, peak) = memory_usage(kept, "51");
    assert_eq!(total, (51 * 19_999).to_string());
    assert!(
        peak < one_peak + 100_000,
        "50 vectors of one item hold {} bytes",
        peak - one_peak
    );

    // At the length where the elements just moved, more removals and pushes do
    // not move them again. The same for large elements, where one is enough
    // for a large buffer.
    let steady = r#"
import std.env;
import std.io;
import std.string;
import std.vec;

struct Block { a: (Int, Int, Int, Int, Int, Int, Int, Int), b: (Int, Int, Int, Int, Int, Int, Int, Int), c: (Int, Int, Int, Int, Int, Int, Int, Int), d: (Int, Int, Int, Int, Int, Int, Int, Int), e: Int }

fn block(n: Int) -> Block {
    let part = (n, n, n, n, n, n, n, n);
    Block { a: part, b: part, c: part, d: part, e: n }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let text = match env.arg_at(1) { Some(v) => v, None => "0" };
    let turns = match string.parse_int(text) { Ok(n) => n, Err(_) => 0 };
    let mut v: Vec[Int] = [];
    for i in 0..1024 { v = vec.push(v, i); };
    while v.len > 255 { v = vec.pop(v); };
    let mut blocks: Vec[Block] = [];
    for i in 0..turns {
        v = vec.push(vec.push(v, i), i);
        v = vec.pop(vec.pop(v));
        blocks = vec.pop(vec.push(blocks, block(i)));
    };
    print_int(v.len + blocks.len + vec.vec_cap(v));
    0
}
"#;
    let (capacity, few, _) = memory_usage(steady, "10");
    let (same, many, _) = memory_usage(steady, "10000");
    assert_eq!((capacity.as_str(), same.as_str()), ("765", "765"));
    assert!(many <= few + 10, "{few} and {many} allocations");
}

/// Growth in all situations where the old buffer is still in use, or holds more than the
/// elements of the value.
const GROWTH: &str = r#"
import std.concurrent;
import std.env;
import std.io;
import std.string;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Noisy { id: Int }
impl Drop[Noisy] {
    fn drop(self: Noisy) -> () effects { io } capabilities { io } {
        if self.id % 1000 == 1 { println_str(f"drop {self.id}") } else { () }
    }
}

/// `n` is a power of two, so the buffer is full and the next element needs a larger one.
fn texts(n: Int) -> Vec[String] {
    let mut v: Vec[String] = [];
    for i in 0..n { v = vec.push(v, f"t{i}"); };
    v
}

fn noisy(n: Int) -> Vec[Noisy] {
    let mut v: Vec[Noisy] = [];
    for i in 0..n { v = vec.push(v, Noisy { id: i }); };
    v
}

/// The length and the sum of all numbers, so that each element counts.
fn sum(v: Vec[String]) -> String {
    let mut total = 0;
    for text in v { total += match string.parse_int(string.substring(text, 1, len(text))) { Ok(k) => k, Err(_) => -1 }; };
    f"{v.len}:{total}"
}

fn second_owner(n: Int) -> String {
    let mut v = texts(n);
    let old = v;
    v = vec.push(v, "t1");
    let full = texts(n);
    let more = vec.reserve(full, 1);
    let middle = vec.insert(full, 1, "t2");
    let tried = match vec.try_reserve(full, 1) { Ok(w) => vec.push(w, "t3"), Err(_) => [] };
    f"{sum(old)} {sum(v)} {sum(full)} {sum(more)} {sum(middle)} {sum(tried)} {sum(vec.append(full, full))}"
}

fn from_the_front(n: Int) -> String {
    let mut v = texts(n);
    v = vec.remove_at(v, 0);
    v = vec.remove_at(v, 0);
    let room = vec.vec_cap(v);
    while v.len < room { v = vec.push(v, "t0"); };
    v = vec.push(v, "t5");
    f"{sum(v)} {v[0]}"
}

fn hidden_tail(n: Int) -> String {
    let mut v = texts(n);
    let mut both = "";
    {
        let all = v;
        v = vec.pop(vec.pop(v));
        both = f"{all.len} {v.len}";
    }
    // Only `v` is left, and two texts lie behind it.
    v = vec.reserve(v, 3);
    f"{both} {sum(v)}"
}

fn from_itself(n: Int) -> String {
    let mut v = texts(n);
    v = vec.push(v, v[n - 1]);
    let mut w = texts(n);
    w = vec.insert(w, 1, w[n - 1]);
    f"{sum(v)} {v[n]} {sum(w)} {w[0]} {w[1]} {w[2]} {w[n]}"
}

/// The list is empty after the removals, and starts again behind them or in a new buffer.
fn emptied(n: Int) -> String {
    let mut v = texts(n);
    let mut taken = 0;
    while v.len > 0 {
        taken += len(v[0]);
        v = vec.remove_at(v, 0);
    };
    for i in 0..2 * n + 1 { v = vec.push(v, f"t{i}"); };
    f"{taken} {sum(v)} {v[0]} {v[2 * n]}"
}

fn change(texts: RefMut[Vec[String]], first: String, last: String) -> () {
    (*texts)[0] = first;
    *texts = vec.push(*texts, last);
}

/// The end of a lock gives the texts counts for several threads. The next lock changes
/// the first text and then needs a larger buffer.
fn locked(n: Int) -> String effects { concurrency, env } capabilities { concurrency, env } {
    let Ok(state) = try_new_mutex(texts(n - 1)) else { return "failed"; };
    for round in 0..3 {
        let Ok(taken) = lock(state) else { return "failed"; };
        let mut guard = taken;
        change(&mut guard.value, f"t{n + round}", f"t{round}");
    };
    let Ok(guard) = lock(state) else { return "failed"; };
    f"{sum(guard.value)} {guard.value[0]}"
}

fn closures(n: Int) -> Int {
    let mut v: Vec[Fn() -> Int] = [];
    for i in 0..n { v = vec.push(v, || -> Int { i }); };
    let before = v;
    v = vec.push(v, || -> Int { before.len });
    let last = v[n];
    let mut total = last();
    for f in v { total += f(); };
    total
}

fn try_more(n: Int) -> String {
    let v = texts(n);
    let negative = match vec.try_reserve(v, -1) { Ok(w) => sum(w), Err(_) => "error" };
    let large = match vec.try_reserve(v, 9223372036854775807) { Ok(_) => "room", Err(TooLarge) => "too large", Err(OutOfMemory) => "no memory" };
    match vec.try_reserve(texts(n), 1) {
        Ok(w) => f"{negative} {large} {sum(w)} {vec.vec_cap(w) == 2 * n}",
        Err(_) => "error",
    }
}

fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let n = match env.arg_at(1) { Some(text) => match string.parse_int(text) { Ok(k) => k, Err(_) => 0 }, None => 0 };
    println_str(second_owner(n));
    println_str(from_the_front(n));
    println_str(emptied(n));
    println_str(hidden_tail(n));
    println_str(from_itself(n));
    println_str(locked(n));
    print_int(closures(n));
    println_str(try_more(n));
    {
        let mut v = noisy(n);
        println_str("full");
        v = vec.push(v, Noisy { id: n });
        println_str("grown");
    }
    let failed: Task[Int] = spawn(|| -> Int {
        let mut v = noisy(n);
        v = vec.push(v, Noisy { id: n });
        v = vec.push(v, Noisy { id: 0 });
        v[2 * n].id
    });
    println_str(match join_value(failed) { Ok(_) => "value", Err(_) => "panic" });
    0
}
"#;

fn build_program(dir: &Path, name: &str, source: &str, env: &[(&str, &str)]) -> PathBuf {
    let file = dir.join(format!("{name}.liy"));
    std::fs::write(&file, source).expect("write source");
    let program = dir.join(name);
    let mut command = Command::new(support::liyana());
    command.arg("build").arg(&file).arg("-o").arg(&program);
    let output = command.envs(env.iter().copied()).output();
    let output = output.expect("run liyana build");
    assert!(output.status.success(), "{output:?}");
    program
}

#[test]
fn a_growing_vector_leaves_its_old_buffer_to_others() {
    // The leak check makes each growth without a second owner a `realloc` that moves. A
    // normal program uses `realloc` from 16 KB.
    let dir = tempdir().expect("tempdir");
    let checked = build_program(
        dir.path(),
        "checked",
        GROWTH,
        &[("LIYANA_CHECK_LEAKS", "1")],
    );
    let normal = build_program(dir.path(), "normal", GROWTH, &[]);
    let small = [
        "8:28 9:29 8:28 8:28 9:30 9:31 16:56",
        "7:32 t2",
        "16 17:136 t0 t16",
        "8 6 6:15",
        "9:35 t7 9:35 t0 t7 t1 t7",
        "10:34 t10",
        "44",
        "8:28 too large 8:28 true",
        "full",
        "grown",
        "drop 1",
        "drop 1",
        "panic",
    ];
    let large = [
        "2048:2096128 2049:2096129 2048:2096128 2048:2096128 2049:2096130 2049:2096131 4096:4192256",
        "2047:2096132 t2",
        "9130 4097:8390656 t0 t4096",
        "2048 2046 2046:2092035",
        "2049:2098175 t2047 2049:2098175 t0 t2047 t1 t2047",
        "2050:2096134 t2050",
        "2100224",
        "2048:2096128 too large 2048:2096128 true",
        "full",
        "grown",
        "drop 1",
        "drop 1001",
        "drop 2001",
        "drop 1",
        "drop 1001",
        "drop 2001",
        "panic",
    ];
    for (program, length, expected) in [
        (&checked, "8", &small[..]),
        (&checked, "2048", &large[..]),
        (&normal, "2048", &large[..]),
    ] {
        let output = Command::new(program).arg(length).output().expect("run");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let lines: Vec<_> = stdout.lines().collect();
        assert_eq!(lines, expected, "{length}: {output:?}");
        assert_eq!(output.status.code(), Some(0), "{length}: {output:?}");
    }
}

/// The second owner ends in another thread directly before the growth. Without the wait,
/// it is often still there. ThreadSanitizer sees `realloc` as a write, so the question
/// for the only owner has to order it behind the last read of the other thread.
#[test]
fn a_vector_grows_after_its_second_owner_ended_in_another_thread() {
    let source = r#"
import std.concurrent;
import std.env;
import std.io;
import std.string;
import std.time;
import std.vec;

fn texts(n: Int) -> Vec[String] {
    let mut v: Vec[String] = [];
    for i in 0..n { v = vec.push(v, f"t{i}"); };
    v
}

fn sum(v: Vec[String]) -> Int {
    let mut total = 0;
    for text in v { total += match string.parse_int(string.substring(text, 1, len(text))) { Ok(k) => k, Err(_) => -1 }; };
    total
}

/// The task gets the last `Arc`, so its end leaves only `v`. Only the count of the
/// buffer tells this thread about that.
fn grow(n: Int, wait: Int) -> String effects { concurrency, time } capabilities { concurrency, time } {
    let state = arc_new(texts(n));
    let mut v = match arc_get(state) { Ok(value) => value, Err(_) => [] };
    let task = spawn(|| -> Int {
        match arc_get(state) { Ok(value) => sum(value), Err(_) => -1 }
    });
    if wait > 0 { time.sleep_ms(wait) } else { () };
    v = vec.push(v, "t1");
    v[0] = "t2";
    let grown = sum(v);
    match join_value(task) { Ok(read) => f"{read} {grown}", Err(_) => "panic" }
}

fn main() -> Int effects { io, concurrency, env, time } capabilities { io, concurrency, env, time } {
    let n = match env.arg_at(1) { Some(text) => match string.parse_int(text) { Ok(k) => k, Err(_) => 0 }, None => 0 };
    let first = grow(n, 0);
    for i in 1..40 {
        let next = grow(n, i % 2 * 5);
        if next != first { println_str(f"{i}: {next}") } else { () };
    };
    println_str(first);
    0
}
"#;
    let dir = tempdir().expect("tempdir");
    for (name, variable, lengths) in [
        ("checked", "LIYANA_CHECK_LEAKS", &["8", "2048"][..]),
        ("threads", "LIYANA_TSAN", &["2048"][..]),
    ] {
        let program = build_program(dir.path(), name, source, &[(variable, "1")]);
        for length in lengths {
            let output = Command::new(&program).arg(length).output().expect("run");
            let expected = if *length == "8" {
                "28 31\n"
            } else {
                "2096128 2096131\n"
            };
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert_eq!(stdout, expected, "{name} {length}: {output:?}");
            assert_eq!(output.status.code(), Some(0), "{name} {length}: {output:?}");
        }
    }
}

/// One element after the last growth, the old and the new buffer had 64 MB together, and
/// 96 MB on macOS, which keeps freed buffers in the process.
#[cfg(all(unix, target_pointer_width = "64"))]
#[test]
fn a_large_growing_vector_does_not_need_a_second_buffer() {
    let dir = tempdir().expect("tempdir");
    let source = r#"
import std.vec;

fn main() -> Int {
    let mut v: Vec[Int] = [];
    for i in 0..4194305 { v = vec.push(v, i); };
    v[4194304] - 4194304
}
"#;
    // ThreadSanitizer needs memory of its own.
    let program = build_program(dir.path(), "large", source, &[("LIYANA_TSAN", "0")]);
    let peak = memory::peak_memory(&program);
    assert!(peak > 32 << 20, "{peak} bytes, but the elements need 32 MB");
    assert!(peak < 48 << 20, "{peak} bytes");
}

/// An append in place to a shared buffer must not add an element that leads
/// back to the buffer, which would then keep itself alive. A closure and a `dyn`
/// value can hold the vector they go into, directly or through other values.
#[test]
fn a_vector_never_holds_itself() {
    assert_clean_output(
        r#"
import std.deque;
import std.io;
import std.vec;

trait Shape { fn area(self: Self) -> Int; }
struct Group { items: Vec[dyn Shape], n: Int }
impl Shape[Group] { fn area(self: Group) -> Int { self.n + self.items.len } }
struct Named { name: String, f: Fn() -> Int }
struct Bus { on: Vec[Fn() -> Int], n: Int }
impl Bus { fn add(&mut self, f: Fn() -> Int) -> () { self.on = vec.push(self.on, f); } }

fn total(fs: Vec[Fn() -> Int]) -> Int { let mut t = 0; for f in fs { t = t * 10 + f(); }; t }
fn keep(fs: Vec[Fn() -> Int]) -> Fn() -> Int { || -> Int { fs.len } }
fn room() -> Vec[Fn() -> Int] { vec.new_vec_with_capacity(40) }

fn push_case() -> () effects { io } capabilities { io } {
let mut fs: Vec[Fn() -> Int] = [];
    for i in 0..6 { let before = fs; fs = vec.push(fs, || -> Int { before.len }); };
    let mut total = 0;
    for f in fs { total = total * 10 + f(); };
    println_int(total);
    ()
}

fn insert_case() -> () effects { io } capabilities { io } {
let mut fs: Vec[Fn() -> Int] = [];
    for i in 0..6 { let before = fs; fs = vec.insert(fs, fs.len, || -> Int { before.len }); };
    for i in 0..3 { let before = fs; fs = vec.insert(fs, 0, || -> Int { before.len }); };
    let mut total = 0;
    for f in fs { total = total * 10 + f(); };
    println_int(total);
    ()
}

fn setres_case() -> () effects { io } capabilities { io } {
let mut fs: Vec[Fn() -> Int] = room();
    for i in 0..4 { fs = vec.push(fs, || -> Int { i }); };
    for i in 0..4 { let before = fs; fs = vec.set(fs, i, || -> Int { before[i]() + before.len }); };
    if true { let before = fs; fs = vec.reserve(fs, 5); fs[0] = || -> Int { before.len + 90 }; };
    if true { let before = fs; fs = vec.reserve(fs, 500); fs[1] = || -> Int { before.len + 80 }; };
    let mut total = 0;
    for f in fs { total = total * 100 + f(); };
    println_int(total);
    ()
}

fn append_case() -> () effects { io } capabilities { io } {
let mut fs: Vec[Fn() -> Int] = [];
    for i in 0..4 { let before = fs; fs = vec.append(fs, [|| -> Int { before.len }, || -> Int { 1 }]); };
    fs = vec.append(fs, fs);
    let mut total = 0;
    for f in fs { total = total * 10 + f(); };
    println_int(total);
    ()
}

fn named_case() -> () effects { io } capabilities { io } {
let mut fs: Vec[Option[(Int, Named)]] = [];
    for i in 0..6 { let before = fs; fs = vec.push(fs, Some((i, Named { name: f"n{i}", f: || -> Int { before.len } }))); };
    let mut total = 0;
    for o in fs { match o { Some((i, n)) => { total = total * 10 + (n.f)() + i; }, None => () }; };
    println_int(total);
    ()
}

fn dynv_case() -> () effects { io } capabilities { io } {
let mut shapes: Vec[dyn Shape] = [];
    for i in 0..6 { shapes = vec.push(shapes, Group { items: shapes, n: i * 10 }); };
    let mut areas = 0;
    for shape in shapes { areas = areas + shape.area(); };
    println_int(areas);
    ()
}

fn deq_case() -> () effects { io } capabilities { io } {
let mut q: Deque[Fn() -> Int] = deque.new_deque();
    for i in 0..6 { let before = q; q = deque.push_back(q, || -> Int { deque.deque_len(before) }); };
    println_int(deque.deque_len(q));
    ()
}

fn nested_case() -> () effects { io } capabilities { io } {
let mut vs: Vec[Vec[Fn() -> Int]] = [];
    for i in 0..5 { let before = vs; vs = vec.push(vs, [|| -> Int { before.len }]); };
    let mut total = 0;
    for v in vs { total = total * 10 + v[0](); };
    println_int(total);
    ()
}

fn inner_case() -> () effects { io } capabilities { io } {
let e: Vec[Fn() -> Int] = room(); let d: Vec[Fn() -> Int] = room(); let mut vs: Vec[Vec[Fn() -> Int]] = [e, d];
    for i in 0..5 { let all = vs; let row = vs[0]; let next = vec.push(row, || -> Int { all.len + all[0].len }); vs[0] = next; };
    println_int(total(vs[0]));
    for i in 0..5 { let all = vs; vs[1] = vec.push(vs[1], || -> Int { all[1].len }); };
    println_int(total(vs[1]));
    ()
}

fn places_case() -> () effects { io } capabilities { io } {
let mut bs: Vec[Bus] = [Bus { on: room(), n: 1 }, Bus { on: room(), n: 2 }];
    for i in 0..6 { let b = bs; bs[0].on = vec.push(bs[0].on, || -> Int { b[0].on.len }); };
    for i in 0..6 { let b = bs[1]; bs[1].n = i; bs[1].on = vec.push(b.on, || -> Int { b.n + b.on.len }); };
    bs[0].on[2] = || -> Int { 7 };
    let row = bs[0].on;
    bs[0].on = vec.push(row, keep(row));
    println_int(total(bs[0].on)); println_int(total(bs[1].on));
    ()
}

fn bus_case() -> () effects { io } capabilities { io } {
let mut b = Bus { on: room(), n: 1 };
    for i in 0..6 { b.add(|| -> Int { b.n + b.on.len }); };
    for i in 0..2 { let before = b; b.add(keep(before.on)); b.add(keep(b.on)); };
    println_int(total(b.on));
    ()
}

fn views_case() -> () effects { io } capabilities { io } {
let mut fs: Vec[Fn() -> Int] = room();
    for i in 0..4 { fs = vec.push(fs, || -> Int { i }); };
    for i in 0..4 { let v = vec.remove_at(fs, 0); fs = vec.push(v, keep(v)); };
    println_int(total(fs));
    for i in 0..3 { let v = vec.pop(fs); fs = vec.push(v, keep(v)); fs = vec.push(fs, keep(vec.pop(fs))); };
    println_int(total(fs));
    let (a, rest) = vec.swap_remove(fs, 1); fs = vec.push(rest, keep(rest));
    println_int(total(fs));
    ()
}

fn multi_case() -> () effects { io } capabilities { io } {
let mut fs: Vec[Fn() -> Int] = room();
    for i in 0..4 { let f = keep(fs); let g = || -> Int { f() + 1 }; let h = keep([g, f]); fs = vec.push(vec.push(fs, g), || -> Int { g() + h() }); };
    println_int(total(fs));
    let mut shapes: Vec[dyn Shape] = vec.new_vec_with_capacity(40);
    for i in 0..4 { let g: dyn Shape = Group { items: shapes, n: i }; shapes = vec.push(shapes, Group { items: [g], n: i }); };
    let mut t = 0; for s in shapes { t = t * 10 + s.area(); }; println_int(t);
    ()
}

fn main() -> Int effects { io } capabilities { io } {
    push_case();
    insert_case();
    setres_case();
    append_case();
    named_case();
    dynv_case();
    deq_case();
    nested_case();
    inner_case();
    places_case();
    bus_case();
    views_case();
    multi_case();
    0
}
"#,
        &[
            "12345",
            "876012345",
            "94840607",
            "121416101214161",
            "24690",
            "165",
            "6",
            "1234",
            "23456",
            "1234",
            "173456",
            "213579",
            "1234566789",
            "3333",
            "3333455",
            "3533456",
            "13355779",
            "1234",
        ],
    );
}

/// Only a vector that a heap block holds is copied for this. Other vectors of
/// closures grow in place, also while a second name shares them.
#[test]
fn a_vector_of_closures_grows_in_place() {
    let source = r#"
import std.env;
import std.io;
import std.string;
import std.vec;

struct Bus { on: Vec[Fn() -> Int] }
impl Bus { fn add(&mut self, f: Fn() -> Int) -> () { self.on = vec.push(self.on, f); } }

fn main() -> Int effects { io, env } capabilities { io, env } {
    let text = match env.arg_at(1) { Some(v) => v, None => "0" };
    let turns = match string.parse_int(text) { Ok(n) => n, Err(_) => 0 };
    let mut fs: Vec[Fn() -> Int] = [];
    let mut seen = 0;
    let mut bus = Bus { on: [] };
    for i in 0..turns {
        let before = fs;
        fs = vec.push(fs, || -> Int { 1 });
        bus.add(|| -> Int { 2 });
        seen = seen + before.len;
    };
    print_int(fs.len + bus.on.len);
    0
}
"#;
    let (small, few, _) = memory_usage(source, "1000");
    let (large, many, _) = memory_usage(source, "32000");
    assert_eq!((small.as_str(), large.as_str()), ("2000", "64000"));
    // Two buffers that double five times more.
    assert!(many <= few + 20, "{few} and {many} allocations");
}

#[test]
fn a_box_owns_one_value_wherever_it_is() {
    // #473: fields, closures, vectors, results, async functions, patterns.
    assert_clean_output(
        r#"
import std.box;
import std.io;
import std.map;
import std.string;
import std.vec;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Tag {
    id: Int,
}

impl Drop[Tag] {
    fn drop(self: Tag) -> () effects { io } capabilities { io } {
        io.println_str(f"drop {self.id}");
    }
}

enum List {
    Nil,
    Cons(String, Box[List]),
}

struct Op {
    run: Fn(Op) -> Int,
    left: Int,
}

enum Lazy {
    Done(Int),
    Step(Fn() -> Box[Lazy]),
}

struct Owner {
    tag: Tag,
    next: Option[Box[Owner]],
    call: Fn(Int) -> Int,
}

fn list(n: Int) -> List {
    let mut l = Nil();
    let mut i = 0;
    while i < n {
        l = Cons(f"s{i}", box.new_box(l));
        i = i + 1;
    };
    l
}

fn show(l: List) -> String {
    match l {
        Nil => "",
        Cons(s, rest) => f"{s},{show(*rest)}",
    }
}

fn run(l: Lazy, acc: Int) -> Int {
    match l {
        Done(n) => acc + n,
        Step(f) => {
            run(*f(), acc + 1)
        },
    }
}

fn lazy(n: Int) -> Lazy {
    if n == 0 {
        Done(100)
    } else {
        Step(|| -> Box[Lazy] {
            box.new_box(lazy(n - 1))
        })
    }
}

fn make(n: Int) -> Box[Fn(Int) -> Int] {
    box.new_box(|x: Int| -> Int {
        x + n
    })
}

fn parse(s: String) -> Result[Box[Int], String] {
    if string.len(s) > 0 {
        Ok(box.new_box(string.len(s)))
    } else {
        Err("empty")
    }
}

fn both(a: String, b: String) -> Result[Int, String] {
    let x = parse(a)?;
    let y = *parse(b)?;
    Ok(*x * 10 + y)
}

async fn later(l: List) -> List {
    Cons("later", box.new_box(l))
}

fn pick(a: Box[List], b: Box[List], left: Bool) -> Box[List] {
    if left {
        a
    } else {
        b
    }
}

fn two(l: List) -> String {
    match l {
        Cons(a, Cons(b, _)) if string.len(a) == string.len(b) => f"same {a} {b}",
        Cons(a, Cons(b, rest)) if string.len(b) > 9 => show(*rest),
        Cons(a, Nil) | Cons(_, Cons(a, _)) => f"one {a}",
        Nil => "none",
    }
}

async fn start() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let l = list(3);
    let f = |x: String| -> String {
        f"{x}{show(l)}"
    };
    io.println_str(f("closure "));
    io.println_str(show(l));
    let op = Op {run: |o: Op| -> Int {
        o.left * 2
    }, left: 21};
    io.println_int(op.run(op));
    io.println_int(run(lazy(1000), 0));
    let g = make(5);
    io.println_int((*g)(1) + (*make(7))(1));
    match both("abc", "de") {
        Ok(n) => io.println_int(n),
        Err(e) => io.println_str(e),
    };
    match both("abc", "") {
        Ok(n) => io.println_int(n),
        Err(e) => io.println_str(e),
    };
    let a = await later(l);
    io.println_str(show(a));
    io.println_str(show(*pick(box.new_box(l), box.new_box(a), false)));
    io.println_str(two(l));
    io.println_str(two(list(1)));
    io.println_str(two(list(12)));
    let mut at = list(5);
    let mut seen = 0;
    while let Cons(s, rest) = at {
        seen = seen + string.len(s);
        at = *rest;
    };
    io.println_int(seen);
    let t = Tag {id: 9};
    let o = Owner {tag: Tag {id: 1}, next: Some(box.new_box(Owner {tag: Tag {id: 2}, next: None, call: |x: Int| -> Int {
        x
    }})), call: |x: Int| -> Int {
        x + 1
    }};
    io.println_int(o.call(3));
    let cap = || -> Int {
        t.id
    };
    io.println_int(cap());
    let mut boxes = vec.vec_of(box.new_box(1));
    boxes = vec.push(boxes, box.new_box(2));
    let copy = boxes;
    let mut sum = 0;
    for b in boxes {
        sum = sum + *b;
    };
    io.println_int(sum + vec.vec_len(copy));
    let nested = (box.new_box((1, "x")), 2);
    let (p, q) = nested;
    let (r, s) = *p;
    io.println_str(f"{r}{s}{q}");
    let Cons(h, _) = list(2) else {
        return 1;
    };
    io.println_str(h);
    io.println_str("end");
    0
}

async fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    await start()
}
"#,
        &[
            "closure s2,s1,s0,",
            "s2,s1,s0,",
            "42",
            "1100",
            "14",
            "32",
            "empty",
            "later,s2,s1,s0,",
            "later,s2,s1,s0,",
            "same s2 s1",
            "one s0",
            "same s11 s10",
            "10",
            "4",
            "9",
            "5",
            "1x2",
            "s1",
            "end",
            "drop 9",
            "drop 1",
            "drop 2",
        ],
    );
}

#[test]
fn an_element_that_its_statement_fills_again_changes_in_place() {
    let source = r#"
import std.env;
import std.io;
import std.string;
import std.vec;

struct Row { cells: Vec[Int], name: String }
struct Grid { rows: Vec[Row], lines: Vec[Vec[Int]] }

fn set(v: Vec[Int], at: Int, x: Int) -> Vec[Int] { let mut w = v; w[at] = x; w }
fn mark(r: Row, x: Int) -> Row { let mut s = r; s.cells[1] = x; s }

impl Grid {
    fn step(&mut self, i: Int, x: Int) -> () {
        self.lines[i] = set(self.lines[i], 0, x);
        self.rows[i].cells = set(self.rows[i].cells, 0, x);
        self.rows[i] = mark(self.rows[i], x + self.rows[i].cells[0]);
    }
}

fn update[T](v: RefMut[Vec[T]], i: Int, f: Fn(T) -> T) -> () { v[i] = f(v[i]); }
fn behind(v: RefMut[Vec[Int]], x: Int) -> () { *v = set(*v, 1, x); }

fn work(n: Int) -> Int {
    let mut g = Grid { rows: [Row { cells: [0, 0], name: "a" }, Row { cells: [0, 0], name: "b" }], lines: [[0, 0], [0, 0]] };
    let mut deep = [[[0, 0], [0, 0]], [[0, 0], [0, 0]]];
    let mut k = 0;
    while k < n {
        let i = k % 2;
        g.step(i, k);
        deep[i][1 - i] = set(deep[i][1 - i], 0, k);
        deep[deep.len() - 1][0] = { let row = set(deep[deep.len() - 1][0], 1, k); if i == 0 { set(row, 0, 0) } else { row } };
        update(&mut g.lines, i, |v: Vec[Int]| -> Vec[Int] { set(v, 1, 7) });
        behind(&mut deep[0][0], k);
        k = k + 1;
    }
    g.lines[1][0] + g.lines[0][1] + g.rows[0].cells[1] + deep[1][0][1] + deep[0][0][1]
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let text = match env.arg_at(1) { Some(v) => v, None => "0" };
    print_int(work(match string.parse_int(text) { Ok(n) => n, Err(_) => 0 }));
    0
}
"#;
    let (small_total, small, _) = memory_usage(source, "10");
    let (total, large, _) = memory_usage(source, "10000");
    // 9 + 7 + 2 * 8 + 9 + 9 for 10 turns.
    assert_eq!((small_total.as_str(), total.as_str()), ("50", "50000"));
    // Each turn makes a closure. Everything else stays in its block.
    assert!(
        large - small <= 9990,
        "{small} allocations for 10 turns and {large} for 10000"
    );
}

#[test]
fn a_place_keeps_its_value_while_its_statement_can_need_it() {
    assert_clean_output(
        r#"
import std.box;
import std.io;
import std.panic;
import std.string;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Table { rows: Vec[Vec[Int]] }
struct Grid { lines: Vec[Vec[Int]] }
impl Drop[Table] {
    fn drop(self: Table) -> () effects { io } capabilities { io } {
        println_str(f"rows {show(self.rows[0])}and {show(self.rows[1])}end");
    }
}

fn show(v: Vec[Int]) -> String { let mut s = ""; for x in v { s = f"{s}{x} "; }; s }
fn all(v: Vec[Vec[Int]]) -> String { let mut s = ""; for x in v { s = f"{s}{show(x)}| "; }; s }
fn add(v: Vec[Int], at: Int, n: Int) -> Vec[Int] { let mut w = v; w[at] = w[at] + n; w }
fn both(a: Vec[Int], b: Vec[Int]) -> Vec[Int] { let mut w = a; w[0] = w[0] + b[0]; w[1] = 100 + b[1]; w }
fn try_add(v: Vec[Int], ok: Bool) -> Result[Vec[Int], String] { if ok { Ok(add(v, 0, 7)) } else { Err("no") } }
fn put_two[T](v: RefMut[Vec[T]], i: Int, f: Fn(T, T) -> T) -> () { v[i] = f(v[i], v[i]); }
fn step(v: RefMut[Vec[Vec[Int]]], i: Int, at: Int) -> () { v[i] = add(v[i], at, 1); }
fn move_on(a: RefMut[Vec[Int]], b: RefMut[Vec[Int]]) -> () {
    let mut r = a;
    *r = { let t = add(*r, 0, 1); r = b; t };
}

impl Grid {
    fn attempt(&mut self, i: Int, ok: Bool) -> Result[Int, String] { self.lines[i] = try_add(self.lines[i], ok)?; Ok(1) }
    fn leave(&mut self, i: Int, go: Bool) -> Int {
        self.lines[i] = { let row = add(self.lines[i], 0, 1); if go { return 5; }; row };
        6
    }
}

fn stopped(at: Int) -> Int effects { io } capabilities { io } {
    let mut t = Table { rows: [[1, 2], [3, 4]] };
    step(&mut t.rows, 0, 1);
    step(&mut t.rows, 1, at);
    1
}

fn main() -> Int effects { io } capabilities { io } {
    let mut g = Grid { lines: [[1, 2], [3, 4]] };
    let first = g;
    match g.attempt(0, true) { Ok(n) => println_int(n), Err(e) => println_str(e) };
    match g.attempt(1, false) { Ok(n) => println_int(n), Err(e) => println_str(e) };
    println_int(g.leave(0, false) + g.leave(1, true));
    println_str(f"{all(g.lines)}{all(first.lines)}");

    let mut m = [[1, 2], [3, 4], [5, 6]];
    m[1] = both(m[1], m[1]);
    m[1] = both(m[1], m[0]);
    put_two(&mut m, 2, |a: Vec[Int], b: Vec[Int]| -> Vec[Int] { add(a, 0, b[1]) });
    println_str(all(m));
    let mut i = 0;
    m[i] = { i = 2; add(m[i], 0, 50) };
    m[m.len() - 1] = { let row = add(m[m.len() - 1], 0, 1); m[2] = [0, 0]; row };
    m[1] = { m[0] = add(m[0], 0, 1); add(m[1], 1, m[0][0]) };
    println_str(all(m));
    m[0] = { let row = add(m[0], 1, 1); m = [[9], [9]]; row };
    println_str(all(m));
    let mut n = 0;
    while n < 2 { m[n] = { let row = vec.push(m[n], n); if n == 1 { break; }; n = n + 1; row }; };
    m[1] = { let mut row = m[1]; for x in m[1] { row = vec.push(row, x + m[0][0]); }; row };
    println_str(all(m));

    let mut a = [1, 2];
    let mut b = [3, 4];
    move_on(&mut a, &mut b);
    println_str(f"{show(a)}| {show(b)}");
    let mut boxes = [box.new_box([1, 2]), box.new_box([3, 4])];
    let saved = boxes;
    *boxes[0] = add(*boxes[0], 1, 5);
    boxes[1] = { let c = boxes[1]; box.new_box(add(*c, 0, 9)) };
    println_str(f"{show(*boxes[0])}| {show(*boxes[1])}| {show(*saved[0])}| {show(*saved[1])}");

    // A panic can show that the old value has gone into the new one.
    match panic.catch(|| -> Int { stopped(1) }) { Ok(k) => println_int(k), Err(_) => println_str("stopped") };
    match panic.catch(|| -> Int { stopped(2) }) { Ok(k) => println_int(k), Err(_) => println_str("stopped") };
    0
}
"#,
        &[
            "1",
            "no",
            "11",
            "9 2 | 3 4 | 1 2 | 3 4 | ",
            "1 2 | 7 102 | 11 6 | ",
            "62 6 | 7 164 | 12 6 | ",
            "62 7 | 9 | ",
            "62 7 0 | 9 71 | ",
            "1 2 | 2 2 ",
            "1 7 | 12 4 | 1 2 | 3 4 ",
            "rows 1 3 and 3 5 end",
            "1",
            "rows 1 3 and end",
            "stopped",
        ],
    );
}

#[test]
fn a_change_in_a_shared_box_moves_no_name_away() {
    // The change of `n` gives the box a content of its own. A name for another
    // part must not stay with the old content, which ends with `z`.
    assert_clean_output(
        r#"
import std.box;
import std.io;
import std.string;

struct U { name: String, n: Int }
fn unit(k: Int) -> Box[U] { box.new_box(U { name: f"unit {k}", n: k }) }

fn named() -> String {
    let mut b = unit(1);
    let mut z = b;
    let name = (*b).name;
    (*b).n = 5;
    z = unit(2);
    let extra = unit(3);
    f"{name} {(*b).n} {(*z).name} {(*extra).name}"
}

fn matched() -> String {
    let mut b = unit(1);
    let mut z = b;
    match *b {
        U { name, n } => {
            (*b).n = n + 5;
            z = unit(2);
            let extra = unit(3);
            f"{name} {(*b).n} {(*z).name} {(*extra).name}"
        },
    }
}

fn guarded(limit: Int) -> String {
    let mut b = unit(1);
    let mut z = b;
    match *b {
        U { name, n } if { (*b).n = n + 5; z = unit(2); n > limit } => f"{name} over",
        U { name, n } => { let extra = unit(3); f"{name} {n} {(*b).n} {(*z).name} {(*extra).name}" },
    }
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(named());
    println_str(matched());
    println_str(guarded(4));
    println_str(guarded(0));
    0
}
"#,
        &[
            "unit 1 5 unit 2 unit 3",
            "unit 1 6 unit 2 unit 3",
            "unit 1 1 6 unit 2 unit 3",
            "unit 1 over",
        ],
    );
}

#[test]
fn expressions_and_trees_through_boxes() {
    // An old owner of a tree keeps it when `insert` or `simplify` changes it.
    assert_clean_output(
        r#"
import std.box;
import std.io;
import std.string;
import std.vec;

enum Expr {
    Num(Int),
    Var(String),
    Add(Box[Expr], Box[Expr]),
    Mul(Box[Expr], Box[Expr]),
    Neg(Box[Expr]),
}

fn num(n: Int) -> Box[Expr] {
    box.new_box(Num(n))
}

fn eval(e: Expr, x: Int) -> Int {
    match e {
        Num(n) => n,
        Var(_) => x,
        Add(a, b) => eval(*a, x) + eval(*b, x),
        Mul(a, b) => eval(*a, x) * eval(*b, x),
        Neg(a) => 0 - eval(*a, x),
    }
}

fn simplify(e: Expr) -> Expr {
    match e {
        Add(Num(0), b) => simplify(*b),
        Add(a, Num(0)) => simplify(*a),
        Mul(Num(1), b) => simplify(*b),
        Mul(a, Num(1)) => simplify(*a),
        Mul(Num(0), _) | Mul(_, Num(0)) => Num(0),
        Add(a, b) => Add(box.new_box(simplify(*a)), box.new_box(simplify(*b))),
        Mul(a, b) => Mul(box.new_box(simplify(*a)), box.new_box(simplify(*b))),
        Neg(Neg(a)) => simplify(*a),
        Neg(a) => Neg(box.new_box(simplify(*a))),
        other => other,
    }
}

fn show(e: Expr) -> String {
    match e {
        Num(n) => f"{n}",
        Var(s) => s,
        Add(a, b) => f"({show(*a)} + {show(*b)})",
        Mul(a, b) => f"({show(*a)} * {show(*b)})",
        Neg(a) => f"-{show(*a)}",
    }
}

enum Tree {
    Leaf,
    Node(Box[Tree], Int, Box[Tree]),
}

fn insert(t: Tree, v: Int) -> Tree {
    match t {
        Leaf => Node(box.new_box(Leaf()), v, box.new_box(Leaf())),
        Node(l, x, r) if v < x => Node(box.new_box(insert(*l, v)), x, r),
        Node(l, x, r) if v > x => Node(l, x, box.new_box(insert(*r, v))),
        same => same,
    }
}

fn tree_sum(t: Tree) -> Int {
    match t {
        Leaf => 0,
        Node(l, x, r) => tree_sum(*l) + x + tree_sum(*r),
    }
}

fn walk(t: Tree) -> String {
    match t {
        Leaf => ".",
        Node(l, x, r) => f"({walk(*l)}{x}{walk(*r)})",
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let e = Add(box.new_box(Mul(num(1), box.new_box(Var(f"x{1}")))), box.new_box(Neg(box.new_box(Neg(num(0))))));
    let f = e;
    io.println_str(show(e));
    io.println_int(eval(e, 7));
    io.println_str(show(simplify(e)));
    io.println_str(show(f));
    let mut t = Leaf();
    for v in [5, 2, 8, 1, 9, 3, 5] {
        t = insert(t, v);
    };
    let old = t;
    t = insert(t, 4);
    io.println_str(walk(t));
    io.println_str(walk(old));
    io.println_int(tree_sum(t));
    let f: Box[Fn(Int) -> Int] = box.new_box(|n: Int| -> Int {
        n + tree_sum(old)
    });
    io.println_int((*f)(1));
    let g = *f;
    io.println_int(g(2));
    0
}
"#,
        &[
            "((1 * x1) + --0)",
            "7",
            "(x1 + 0)",
            "((1 * x1) + --0)",
            "(((.1.)2(.3(.4.)))5(.8(.9.)))",
            "(((.1.)2(.3.))5(.8(.9.)))",
            "32",
            "29",
            "30",
        ],
    );
}

#[test]
fn a_list_with_a_million_cells_is_copied_and_released() {
    // Neither a release nor a copy for another thread calls itself for each
    // cell, in a debug build as well.
    assert_clean_output(
        r#"
import std.box;
import std.concurrent;
import std.io;
import std.vec;

enum List {
    Nil,
    Cons(Int, Box[List]),
}

fn build(n: Int) -> List {
    let mut list = Nil();
    let mut i = 0;
    while i < n {
        list = Cons(i, box.new_box(list));
        i = i + 1;
    };
    list
}

fn sum(list: List, acc: Int) -> Int {
    match list {
        Nil => acc,
        Cons(v, rest) => sum(*rest, acc + v),
    }
}

// Changes each cell of a list that somebody else holds as well.
fn double(list: List) -> List {
    let mut at = list;
    let mut out = Nil();
    let mut more = true;
    while more {
        match at {
            Cons(v, rest) => {
                out = Cons(v * 2, box.new_box(out));
                at = *rest;
            },
            Nil => {
                more = false;
            },
        };
    };
    out
}

fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let list = build(1000000);
    let twice = double(list);
    io.println_int(sum(twice, 0));
    let task = concurrent.spawn(|| -> List {
        Cons(sum(list, 0), box.new_box(list))
    });
    match concurrent.join_value(task) {
        Ok(back) => io.println_int(sum(back, 0)),
        Err(_) => io.println_str("join failed"),
    };
    io.println_int(sum(list, 0));
    0
}
"#,
        &["999999000000", "999999000000", "499999500000"],
    );
}

/// `Leaf` has no box, so the code for `==`, `<`, a hash, a copy and JSON must ask for the variant.
/// The code that releases a value does not ask, see `push_owned_payload` (#708).
#[test]
fn the_core_traits_ask_for_the_variant_of_an_enum_without_a_number() {
    assert_clean_output(
        r#"
import std.box;
import std.io;
import std.json;
import std.string;
import std.traits;

#[derive(Ord, Hash, Debug, Clone)]
enum Tree { Leaf, Node { left: Box[Tree], value: Int, right: Box[Tree] } }

#[derive(Ord, Hash, Debug, Clone)]
enum Tail { Text(String, Box[Int]), End }

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
#[derive(Serialize, Deserialize)]
struct Loud { id: Int }
impl Drop[Loud] {
    fn drop(self: Loud) -> () effects { io } capabilities { io } { println_str(f"drop {self.id}") }
}
#[derive(Serialize, Deserialize)]
enum Noisy { Quiet, Sound(Loud, Box[Int]) }

fn node(left: Tree, value: Int, right: Tree) -> Tree {
    Node { left: box.new_box(left), value: value, right: box.new_box(right) }
}

fn read(text: String) -> Result[Noisy, JsonError] { Noisy::from_json(json.parse(text)?) }

fn show(text: String) -> () effects { io } capabilities { io } {
    match read(text) {
        Ok(Sound(loud, number)) => println_str(f"sound {loud.id} {*number}"),
        Ok(Quiet) => println_str("quiet"),
        Err(_) => println_str("error"),
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let small = node(Leaf, 1, Leaf);
    let large = node(small.clone(), 2, Leaf);
    println_str(f"{small == small.clone()} {small == large} {Tree::Leaf == Tree::Leaf} {Tree::Leaf == small} {small == Tree::Leaf}");
    println_str(f"{Tree::Leaf < small} {small < Tree::Leaf} {Tree::Leaf < Tree::Leaf} {small < large}");
    println_str(f"{large.hash() == large.clone().hash()} {Tree::Leaf.hash() == small.hash()}");
    println_str(large.clone().debug());
    let text = Text("a text on the heap", box.new_box(3));
    println_str(f"{text == text.clone()} {text == Tail::End} {text < Tail::End} {Tail::End == Tail::End.clone()}");
    println_str(Tail::End.clone().debug());
    show("{\"tag\":\"Quiet\",\"value\":null}");
    show("{\"tag\":\"Sound\",\"value\":{\"0\":{\"id\":4},\"1\":5}}");
    match Noisy::Quiet.to_json() { Ok(text) => println_str(text.raw), Err(_) => (), };
    0
}
"#,
        &[
            "true false true false false",
            "true false false true",
            "true false",
            "Node { left: Node { left: Leaf, value: 1, right: Leaf }, value: 2, right: Leaf }",
            "true false true true",
            "End",
            "quiet",
            "sound 4 5",
            "drop 4",
            r#"{"tag":"Quiet","value":null}"#,
        ],
    );
}

#[test]
fn a_part_with_the_address_moves_out_of_a_payload_alone() {
    // #708: these enums have no number. Without the box or the closure, a value looks like
    // the variant without a payload, but it still owns the rest.
    assert_clean_output(
        r#"
import std.box;
import std.concurrent;
import std.io;
import std.string;
import std.vec;

enum Named {
    Nobody,
    Person(Box[Int], String, Vec[String]),
}

struct Pair {
    text: String,
    boxed: Box[String],
}

enum Deep {
    Empty,
    Full(Pair, String),
}

enum Late[T] {
    Nothing,
    Some2(T, Fn(Int) -> Int, String),
}

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Loud {
    name: String,
}

impl Drop[Loud] {
    fn drop(self: Loud) -> () effects { io } capabilities { io } {
        println_str(f"drop {self.name}")
    }
}

enum Noisy {
    Quiet,
    Sound(Box[Loud], Loud, String),
}

enum Tree {
    Leaf,
    Node(Box[Tree], String, Box[Tree]),
}

fn text(n: Int) -> String {
    f"text number {n} that is on the heap"
}

fn person(n: Int) -> Named {
    if n % 3 == 0 {
        Nobody()
    } else {
        Person(new_box(n), text(n), [text(n + 1), text(n + 2)])
    }
}

fn only_box(value: Named) -> Int {
    match value {
        Nobody => 0,
        Person(boxed, _, _) => *boxed,
    }
}

fn only_text(value: Named) -> String {
    match value {
        Nobody => "nobody",
        Person(_, name, _) => name,
    }
}

fn keep_box(value: Named) -> Box[Int] {
    match value {
        Nobody => new_box(-1),
        Person(boxed, _, _) => boxed,
    }
}

fn keep_list(value: Named) -> Vec[String] {
    match value {
        Nobody => [],
        Person(_, _, list) => list,
    }
}

fn deep(n: Int) -> Deep {
    if n == 0 {
        Empty()
    } else {
        Full(Pair { text: text(n), boxed: new_box(text(n + 10)) }, text(n + 20))
    }
}

fn inner(value: Deep) -> Box[String] {
    match value {
        Empty => new_box("empty"),
        Full(pair, _) => pair.boxed,
    }
}

fn outer(value: Deep) -> String {
    match value {
        Empty => "empty",
        Full(pair, last) => pair.text + last,
    }
}

fn call(value: Late[String], n: Int) -> Int {
    match value {
        Nothing => 0,
        Some2(name, change, last) => change(n) + name.len() + last.len(),
    }
}

fn change_of(value: Late[String]) -> Fn(Int) -> Int {
    match value {
        Nothing => |x: Int| -> Int { x },
        Some2(_, change, _) => change,
    }
}

fn sound(n: Int) -> Noisy {
    if n == 0 {
        Quiet()
    } else {
        Sound(new_box(Loud { name: f"box {n}" }), Loud { name: f"part {n}" }, text(n))
    }
}

fn take_sound(value: Noisy) -> Box[Loud] {
    match value {
        Quiet => new_box(Loud { name: "quiet" }),
        Sound(boxed, _, _) => boxed,
    }
}

fn build(depth: Int) -> Tree {
    if depth == 0 {
        Leaf()
    } else {
        Node(new_box(build(depth - 1)), text(depth), new_box(build(depth - 1)))
    }
}

fn leftmost(tree: Tree, depth: Int) -> Int {
    match tree {
        Leaf => depth,
        Node(left, _, _) => leftmost(*left, depth + 1),
    }
}

fn size(tree: Tree) -> Int {
    match tree {
        Leaf => 0,
        Node(left, name, right) => size(*left) + size(*right) + name.len(),
    }
}

fn mirror(tree: Tree) -> Tree {
    match tree {
        Leaf => Leaf(),
        Node(left, name, right) => Node(new_box(mirror(*right)), name, new_box(mirror(*left))),
    }
}

fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let mut total = 0;
    for i in 0..6 {
        let kept = person(i);
        total += only_box(person(i)) + only_box(kept);
        total += only_text(person(i)).len() + only_text(kept).len();
        total += *keep_box(person(i)) + *keep_box(kept);
        total += keep_list(person(i)).len() + keep_list(kept).len();
    };
    println_int(total);
    for i in 0..2 {
        let both = deep(i);
        println_str(*inner(deep(i)));
        println_str(outer(deep(i)));
        println_str(*inner(both));
        println_str(outer(both));
    };
    let add = total;
    let late: Late[String] = Some2(text(1), |x: Int| -> Int { x + add }, text(2));
    println_int(call(late, 1));
    println_int(change_of(late)(2));
    let none: Late[String] = Nothing();
    println_int(call(none, 1) + change_of(none)(3));
    for i in 0..3 {
        let taken = take_sound(sound(i));
        println_str(f"has {(*taken).name}");
    };
    let tree = build(6);
    println_int(leftmost(build(5), 0) + leftmost(tree, 0));
    println_int(size(mirror(tree)) - size(tree));
    let Ok(task) = try_spawn(|| -> Tree { mirror(tree) }) else {
        return 1;
    };
    let Ok(back) = concurrent.join(task) else {
        return 1;
    };
    println_int(size(back) - size(tree));
    let mut all: Vec[Named] = [];
    for i in 0..5 {
        all = all.push(person(i));
    };
    let again = all;
    let mut names = 0;
    for one in all {
        names += only_text(one).len();
    };
    for one in again {
        names += keep_list(one).len();
    };
    println_int(names);
    0
}
"#,
        &[
            "348",
            "empty",
            "empty",
            "empty",
            "empty",
            "text number 11 that is on the heap",
            "text number 1 that is on the heaptext number 21 that is on the heap",
            "text number 11 that is on the heap",
            "text number 1 that is on the heaptext number 21 that is on the heap",
            "415",
            "350",
            "3",
            "has quiet",
            "drop quiet",
            "drop part 1",
            "has box 1",
            "drop box 1",
            "drop part 2",
            "has box 2",
            "drop box 2",
            "11",
            "0",
            "0",
            "117",
        ],
    );
}

#[test]
fn boxes_with_one_owner_end_at_any_depth() {
    // Trees with a million levels that lean to the left, to the right and to both sides,
    // and one that ends while a `drop` method runs far inside of another value.
    assert_clean_output(
        r#"
import std.box;
import std.io;

enum Tree {
    Leaf,
    Node(Box[Tree], String, Box[Tree]),
}

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Noisy { id: Int, tree: Tree, next: Option[Box[Noisy]] }
impl Drop[Noisy] {
    fn drop(self: Noisy) -> () effects { io } capabilities { io } {
        let ended = { let tree = lean(1000, self.id); is_node(tree) };
        if self.id % 100 == 0 { println_str(f"drop {self.id} {ended}"); };
    }
}

// `side` 0 leans to the left, 1 to the right, and 2 changes the side at each level.
fn lean(levels: Int, side: Int) -> Tree {
    let mut tree = Tree::Leaf;
    for i in 0..levels {
        let left = if side == 2 { i % 2 == 0 } else { side == 0 };
        tree = if left {
            Tree::Node(new_box(tree), f"n{i}", new_box(Tree::Leaf))
        } else {
            Tree::Node(new_box(Tree::Leaf), f"n{i}", new_box(tree))
        };
    };
    tree
}

fn is_node(tree: Tree) -> Bool {
    match tree { Leaf => false, Node(_, _, _) => true }
}

fn main() -> Int effects { io } capabilities { io } {
    for side in 0..3 {
        println_bool(is_node(lean(1000000, side)));
    };
    let kept = lean(200000, 2);
    let mut chain = Noisy { id: 0, tree: kept, next: None };
    for id in 1..301 {
        chain = Noisy { id: id, tree: lean(300, id % 3), next: Some(new_box(chain)) };
    };
    println_int(chain.id);
    println_bool(is_node(kept));
    0
}
"#,
        &[
            "true",
            "true",
            "true",
            "300",
            "true",
            "drop 300 true",
            "drop 200 true",
            "drop 100 true",
            "drop 0 true",
        ],
    );
}

#[test]
fn drop_methods_in_boxes_inside_of_boxes_run_in_order() {
    // `Plain` has no `drop` method, so its boxes end the short way. The others do not.
    assert_clean_output(
        &format!(
            "import std.box;\n{NOISY}{}",
            r#"
enum Plain { End, More(String, Box[Plain]) }
struct Pair { plain: Plain, first: Box[Box[Noisy]], more: Box[Plain], second: Box[Noisy] }

fn plain(n: Int) -> Plain {
    let mut out = Plain::End;
    for i in 0..n { out = Plain::More(f"p{i}", new_box(out)); };
    out
}

fn pair(name: String) -> Pair {
    Pair {
        plain: plain(300),
        first: new_box(new_box(make(f"{name}1"))),
        more: new_box(plain(300)),
        second: new_box(make(f"{name}2")),
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let one = new_box(pair("a"));
    let two = new_box(new_box(pair("b")));
    let kept = *one;
    println_str("start");
    { let three = new_box(pair("c")); println_str("inner"); };
    println_str("end");
    0
}
"#
        ),
        &[
            "start", "inner", "drop c1", "drop c2", "end", "drop a1", "drop a2", "drop b1",
            "drop b2",
        ],
    );
}

#[test]
fn a_deep_copy_keeps_the_sharing_inside_a_value() {
    // 60 steps that hold the value before twice are 61 cells, not 2^60.
    assert_clean_output(
        r#"
import std.box;
import std.concurrent;
import std.io;
import std.string;
import std.vec;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Tag {
    id: Int,
}

impl Drop[Tag] {
    fn drop(self: Tag) -> () effects { io } capabilities { io } {
        io.println_str(f"drop {self.id}");
    }
}

struct Tags {
    tag: Tag,
    rest: Option[Box[Tags]],
}

enum Twin {
    Leaf(String),
    Both(Box[Twin], Box[Twin]),
}

struct Multi {
    name: String,
    kids: Vec[Multi],
}

struct Deep {
    kids: Vec[Deep],
    next: Option[Box[Deep]],
    n: Int,
}

fn twin(n: Int) -> Twin {
    let mut t = Leaf("leaf");
    let mut i = 0;
    while i < n {
        let b = box.new_box(t);
        t = Both(b, b);
        i = i + 1;
    };
    t
}

fn left(t: Twin) -> Int {
    match t {
        Leaf(s) => string.len(s),
        Both(a, _) => {
            left(*a)
        },
    }
}

fn multi(n: Int) -> Multi {
    let mut m = Multi {name: "m0", kids: vec.new_vec()};
    let mut i = 0;
    while i < n {
        m = Multi {name: f"m{i}", kids: vec.push(vec.vec_of(m), m)};
        i = i + 1;
    };
    m
}

fn first(m: Multi, acc: Int) -> Int {
    match vec.get(m.kids, 0) {
        None => acc,
        Some(k) => {
            first(k, acc + string.len(m.name))
        },
    }
}

fn deep(n: Int) -> Deep {
    let mut d = Deep {kids: vec.new_vec(), next: None, n: 0};
    let mut i = 1;
    while i < n {
        d = if i % 2 == 0 {
            Deep {kids: vec.vec_of(d), next: None, n: i}
        } else {
            Deep {kids: vec.new_vec(), next: Some(box.new_box(d)), n: i}
        };
        i = i + 1;
    };
    d
}

fn count(d: Deep, acc: Int) -> Int {
    match d.next {
        Some(k) => {
            count(*k, acc + d.n)
        },
        None => match vec.get(d.kids, 0) {
            Some(k) => {
                count(k, acc + d.n)
            },
            None => acc + d.n,
        },
    }
}

fn tags(n: Int) -> Tags {
    let mut t = Tags {tag: Tag {id: 0}, rest: None};
    let mut i = 1;
    while i < n {
        t = Tags {tag: Tag {id: i}, rest: Some(box.new_box(t))};
        i = i + 1;
    };
    t
}

fn ids(t: Tags, acc: Int) -> Int {
    match t.rest {
        Some(r) => ids(*r, acc + t.tag.id),
        None => acc + t.tag.id,
    }
}

fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let t = twin(60);
    let task = concurrent.spawn(|| -> Twin {
        Both(box.new_box(t), box.new_box(t))
    });
    match concurrent.join_value(task) {
        Ok(back) => io.println_int(left(back)),
        Err(_) => io.println_str("failed"),
    };
    let m = multi(50);
    let task2 = concurrent.spawn(|| -> Multi {
        m
    });
    match concurrent.join_value(task2) {
        Ok(back) => io.println_int(first(back, 0)),
        Err(_) => io.println_str("failed"),
    };
    io.println_int(first(m, 0));
    let d = deep(100000);
    let task3 = concurrent.spawn(|| -> Deep {
        d
    });
    match concurrent.join_value(task3) {
        Ok(back) => io.println_int(count(back, 0)),
        Err(_) => io.println_str("failed"),
    };
    let g = tags(3);
    let task4 = concurrent.spawn(|| -> Int {
        ids(g, 0)
    });
    match concurrent.join_value(task4) {
        Ok(n) => io.println_int(n),
        Err(_) => io.println_str("failed"),
    };
    io.println_str("end");
    0
}
"#,
        &[
            "4",
            "140",
            "140",
            "4999950000",
            "drop 2",
            "drop 1",
            "drop 0",
            "3",
            "end",
        ],
    );
}

#[test]
fn recursive_types_have_a_json_form() {
    // A box is its contents. A value that is too deep is an error, and a
    // value that cannot be read back runs no `drop`.
    assert_clean_output(
        r#"
import std.box;
import std.io;
import std.json;
import std.string;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

enum List {
    Nil,
    Cons(Int, Box[List]),
}

struct Tree {
    name: String,
    value: Int,
    left: Option[Box[Tree]],
    right: Option[Box[Tree]],
}

struct Tag {
    id: Int,
}

impl Drop[Tag] {
    fn drop(self: Tag) -> () effects { io } capabilities { io } {
        io.println_str(f"drop {self.id}");
    }
}

struct Tags {
    tag: Tag,
    rest: Option[Box[Tags]],
    last: Int,
}

struct Pair {
    a: Box[Int],
    b: Box[String],
    c: Box[()],
}

fn build(n: Int) -> List {
    let mut list = Nil();
    let mut i = 0;
    while i < n {
        list = Cons(i, box.new_box(list));
        i = i + 1;
    };
    list
}

fn sum(list: List, acc: Int) -> Int {
    match list {
        Nil => acc,
        Cons(v, rest) => sum(*rest, acc + v),
    }
}

fn tree(depth: Int, at: Int) -> Option[Box[Tree]] {
    if depth == 0 {
        None
    } else {
        Some(box.new_box(Tree {name: f"n{at}", value: at, left: tree(depth - 1, at * 2), right: tree(depth - 1, at * 2 + 1)}))
    }
}

fn show(t: Option[Box[Tree]]) -> String {
    match t {
        None => ".",
        Some(b) => f"({show((*b).left)}{(*b).name}{show((*b).right)})",
    }
}

fn error_name(e: JsonError) -> String {
    match e {
        InvalidJson => "InvalidJson",
        InvalidType(_) => "InvalidType",
        MissingField(_) => "MissingField",
        InvalidNumber(_) => "InvalidNumber",
        InvalidString(_) => "InvalidString",
        InvalidInput(_) => "InvalidInput",
        Internal => "Internal",
        UnknownVariant(_, text) => text,
    }
}

fn text[T](value: T) -> String {
    match json.encode(value) {
        Ok(v) => match json.stringify(v) {
            Ok(s) => s,
            Err(e) => error_name(e),
        },
        Err(e) => f"error {error_name(e)}",
    }
}

fn tags(s: String) -> () effects { io } capabilities { io } {
    let marker: Option[Tags] = None;
    match json.parse(s) {
        Ok(v) => match json.decode_with(v, marker) {
            Ok(t) => io.println_str(f"tags {t.tag.id} {t.last}"),
            Err(e) => io.println_str(f"error {error_name(e)}"),
        },
        Err(e) => io.println_str(f"parse {error_name(e)}"),
    };
}

fn main() -> Int effects { io } capabilities { io } {
    io.println_str(text(build(3)));
    let marker: Option[List] = None;
    match json.encode(build(60)) {
        Ok(v) => match json.decode_with(v, marker) {
            Ok(l) => io.println_int(sum(l, 0)),
            Err(e) => io.println_str(error_name(e)),
        },
        Err(e) => io.println_str(error_name(e)),
    };
    io.println_str(text(build(1000000)));
    let t = tree(4, 1);
    io.println_str(show(t));
    let tree_marker: Option[Option[Box[Tree]]] = None;
    match json.encode(t) {
        Ok(v) => match json.decode_with(v, tree_marker) {
            Ok(back) => io.println_str(show(back)),
            Err(e) => io.println_str(error_name(e)),
        },
        Err(e) => io.println_str(error_name(e)),
    };
    match json.schema(marker) {
        Ok(s) => io.println_str(s),
        Err(e) => io.println_str(error_name(e)),
    };
    io.println_str(text(Pair {a: box.new_box(4), b: box.new_box("x"), c: box.new_box(())}));
    let kept = Tags {tag: Tag {id: 1}, rest: Some(box.new_box(Tags {tag: Tag {id: 2}, rest: None, last: 3})), last: 4};
    let s = text(kept);
    io.println_str(s);
    tags(s);
    tags("{\"last\":4,\"rest\":{\"tag\":1,\"value\":{\"last\":3,\"rest\":{\"tag\":0,\"value\":null},\"tag\":{\"id\":2}}},\"tag\":{\"id\":\"x\"}}");
    tags("{\"last\":\"no\",\"rest\":{\"tag\":0,\"value\":{\"last\":3,\"rest\":{\"tag\":1,\"value\":null},\"tag\":{\"id\":2}}},\"tag\":{\"id\":7}}");
    io.println_str("end");
    0
}
"#,
        &[
            "{\"tag\":\"Cons\",\"value\":{\"0\":2,\"1\":{\"tag\":\"Cons\",\"value\":{\"0\":1,\"1\":{\"tag\":\"Cons\",\"value\":{\"0\":0,\"1\":{\"tag\":\"Nil\",\"value\":null}}}}}}}",
            "1770",
            "error InvalidInput",
            "((((.n8.)n4(.n9.))n2((.n10.)n5(.n11.)))n1(((.n12.)n6(.n13.))n3((.n14.)n7(.n15.))))",
            "((((.n8.)n4(.n9.))n2((.n10.)n5(.n11.)))n1(((.n12.)n6(.n13.))n3((.n14.)n7(.n15.))))",
            "{\"kind\":\"enum\",\"name\":\"List\",\"tag_encoding\":\"name\",\"variants\":[{\"name\":\"Nil\",\"payload\":null},{\"name\":\"Cons\",\"payload\":{\"kind\":\"struct\",\"name\":\"Tuple[Int, Box[List]]\",\"fields\":[{\"name\":\"0\",\"type\":{\"kind\":\"int\"}},{\"name\":\"1\",\"type\":{\"kind\":\"ref\",\"name\":\"List\"}}]}}]}",
            "{\"a\":4,\"b\":\"x\",\"c\":null}",
            "{\"last\":4,\"rest\":{\"tag\":\"Some\",\"value\":{\"last\":3,\"rest\":{\"tag\":\"None\",\"value\":null},\"tag\":{\"id\":2}}},\"tag\":{\"id\":1}}",
            "tags 1 4",
            "drop 1",
            "drop 2",
            "error InvalidType",
            "error InvalidType",
            "end",
            "drop 1",
            "drop 2",
        ],
    );
}

#[test]
fn deep_values_drop_in_the_order_of_short_ones() {
    // Random trees through `Box`, `Vec` and `Option`, up to 2,000 nodes and
    // several hundred levels. Each one prints its nodes as it goes through its
    // fields in order, and then drops.
    let output = run_with_leak_check(
        r#"
import std.box;
import std.io;
import std.string;
import std.vec;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Node {
    id: Int,
    name: String,
    first: Option[Box[Node]],
    kids: Vec[Node],
    plain: Plain,
    second: Option[Box[Node]],
}

struct Plain {
    text: String,
    inner: Vec[Option[Box[Node]]],
}

impl Drop[Node] {
    fn drop(self: Node) -> () effects { io } capabilities { io } {
        io.println_str(f"drop {self.id}");
    }
}

fn rnd(seed: Int) -> Int {
    (seed * 1103515245 + 12345) % 2147483648
}

fn none_node() -> Option[Box[Node]] {
    None
}

fn leaf(id: Int) -> Node {
    Node {id: id, name: f"n{id}", first: none_node(), kids: vec.new_vec(), plain: Plain {text: f"p{id}", inner: vec.new_vec()}, second: none_node()}
}

struct Chain {
    node: Node,
    order: Vec[Int],
}

fn cat(a: Vec[Int], b: Vec[Int]) -> Vec[Int] {
    let mut out = a;
    for x in b {
        out = vec.push(out, x);
    };
    out
}

fn one(a: Int) -> Vec[Int] {
    vec.vec_of(a)
}

fn boxed(n: Node) -> Option[Box[Node]] {
    Some(box.new_box(n))
}

// A chain of `depth` nodes that hangs in different places, with leaves beside it.
fn chain(depth: Int, start: Int) -> Chain effects { io } capabilities { io } {
    let mut seed = start;
    let mut node = leaf(0);
    let mut order = one(0);
    let mut i = 1;
    while i < depth * 4 {
        seed = rnd(seed);
        let place = seed / 65536 % 5;
        let a = leaf(i);
        let b = leaf(i + 1);
        let c = leaf(i + 2);
        let own = Plain {text: f"t{i}", inner: vec.new_vec()};
        let top = one(i + 3);
        if place == 0 {
            node = Node {id: i + 3, name: "a", first: boxed(node), kids: vec.push(vec.vec_of(a), b), plain: own, second: boxed(c)};
            order = cat(cat(top, order), cat(one(i), cat(one(i + 1), one(i + 2))));
        } else if place == 1 {
            node = Node {id: i + 3, name: "b", first: boxed(a), kids: vec.push(vec.push(vec.vec_of(b), node), c), plain: own, second: none_node()};
            order = cat(cat(top, cat(one(i), one(i + 1))), cat(order, one(i + 2)));
        } else if place == 2 {
            node = Node {id: i + 3, name: "c", first: boxed(a), kids: vec.vec_of(b), plain: Plain {text: "", inner: vec.vec_of(boxed(c))}, second: boxed(node)};
            order = cat(cat(top, cat(one(i), cat(one(i + 1), one(i + 2)))), order);
        } else if place == 3 {
            node = Node {id: i + 3, name: "d", first: none_node(), kids: vec.vec_of(a), plain: Plain {text: "", inner: vec.push(vec.push(vec.vec_of(boxed(b)), boxed(node)), none_node())}, second: boxed(c)};
            order = cat(cat(top, cat(one(i), one(i + 1))), cat(order, one(i + 2)));
        } else {
            node = Node {id: i + 3, name: "e", first: boxed(node), kids: vec.push(vec.push(vec.vec_of(a), b), c), plain: own, second: none_node()};
            order = cat(cat(top, order), cat(one(i), cat(one(i + 1), one(i + 2))));
        };
        i = i + 4;
    };
    Chain {node: node, order: order}
}

fn main() -> Int effects { io } capabilities { io } {
    let mut depth = 1;
    while depth < 500 {
        let built = chain(depth, depth);
        for id in built.order {
            io.println_str(f"walk {id}");
        };
        depth = depth * 3 + 1;
    };
    0
}
"#,
        &[],
        &[],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (mut walked, mut dropped) = (Vec::new(), Vec::new());
    let mut trees = 0;
    for line in stdout.lines().chain(["walk end"]) {
        match line.split_once(' ') {
            Some(("walk", id)) => {
                if !dropped.is_empty() {
                    assert_eq!(walked, dropped);
                    (walked, dropped) = (Vec::new(), Vec::new());
                    trees += 1;
                }
                walked.push(id.to_string());
            }
            Some(("drop", id)) => dropped.push(id.to_string()),
            _ => panic!("unexpected line {line}"),
        }
    }
    assert_eq!(trees, 6);
}

#[test]
fn an_element_never_holds_the_buffer_it_is_in() {
    // Appending writes into the free slots of a shared buffer. An element that
    // holds that buffer would keep it alive forever, so the `Vec` is copied.
    assert_clean_output(
        r#"
import std.box;
import std.deque;
import std.io;
import std.string;
import std.vec;

struct State {
    n: Int,
    history: Vec[State],
}

struct Deep {
    parts: Option[Box[Vec[(Int, Deep)]]],
    n: Int,
}

trait Shape {
    fn area(self: Self) -> Int;
}

struct Group {
    items: Vec[dyn Shape],
    n: Int,
}

impl Shape[Group] {
    fn area(self: Group) -> Int {
        self.n + vec.vec_len(self.items)
    }
}

struct Line {
    q: Deque[Line],
    n: Int,
}

fn main() -> Int effects { io } capabilities { io } {
    let mut s = State {n: 0, history: vec.new_vec()};
    for i in 0..6 {
        s.history = vec.push(s.history, s);
        s.n = i + 1;
    };
    let mut lens = "";
    for old in s.history {
        lens = f"{lens}{old.n}:{vec.vec_len(old.history)} ";
    };
    println_str(f"{lens}{vec.vec_len(s.history)}");

    let mut parts: Vec[(Int, Deep)] = vec.new_vec();
    for i in 0..6 {
        parts = vec.push(parts, (i, Deep {parts: Some(box.new_box(parts)), n: i}));
    };
    println_int(vec.vec_len(parts));

    let mut fs: Vec[Fn() -> Int] = vec.new_vec();
    for i in 0..6 {
        let before = fs;
        fs = vec.push(fs, || -> Int {
            vec.vec_len(before)
        });
    };
    let mut total = 0;
    for f in fs {
        total = total * 10 + f();
    };
    println_int(total);

    let mut shapes: Vec[dyn Shape] = vec.new_vec();
    for i in 0..6 {
        shapes = vec.push(shapes, Group {items: shapes, n: i * 10});
    };
    let mut areas = 0;
    for shape in shapes {
        areas = areas + shape.area();
    };
    println_int(areas);

    let mut v = vec.vec_of(State {n: 1, history: vec.new_vec()});
    for i in 0..4 {
        v = vec.insert(v, vec.vec_len(v), State {n: i, history: v});
        v = vec.append(v, v);
    };
    println_int(vec.vec_len(v));
    0
}
"#,
        &["0:0 1:1 2:2 3:3 4:4 5:5 6", "6", "12345", "165", "46"],
    );
}

#[test]
fn a_value_can_get_a_copy_of_itself() {
    // The numbers are those of deep copies.
    assert_clean_output(
        r#"
import std.box;
import std.io;
import std.vec;

enum List {
    Nil,
    Cons(Int, Box[List]),
}

struct Node {
    n: Int,
    kids: Vec[Node],
    next: Option[Box[Node]],
}

fn len(l: List) -> Int {
    match l {
        Nil => 0,
        Cons(_, r) => 1 + len(*r),
    }
}

fn count(n: Node) -> Int {
    let mut c = 1;
    for k in n.kids {
        c = c + count(k);
    };
    match n.next {
        Some(m) => c + count(*m),
        None => c,
    }
}

impl Node {
    fn adopt_self(&mut self) -> () {
        self.kids = vec.push(self.kids, *box.new_box(Node {n: self.n, kids: self.kids, next: None}));
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let mut b = box.new_box(Nil());
    for i in 0..5 {
        *b = Cons(i, b);
    };
    println_int(len(*b));
    let mut n = box.new_box(Node {n: 1, kids: [], next: None});
    (*n).next = Some(n);
    (*n).kids = vec.push((*n).kids, *n);
    (*n).kids[0] = *n;
    (*n).kids[0].next = Some(n);
    (*n).kids[0].kids = (*n).kids;
    println_int(count(*n));
    let mut v = [Node {n: 1, kids: [], next: None}];
    v[0].kids = v;
    v[0].kids[0].kids = v;
    v[0] = Node {n: 2, kids: v, next: Some(box.new_box(v[0]))};
    println_int(count(v[0]));
    let mut m = *n;
    for i in 0..4 {
        m.adopt_self();
    };
    println_int(count(m));
    0
}
"#,
        &["5", "18", "9", "273"],
    );
}

#[test]
fn the_right_side_of_a_logical_operator_is_a_path_of_its_own() {
    assert_drop_order(
        r#"
fn keep(n: Noisy) -> Bool effects { io } capabilities { io } { let kept = [n]; kept.len() == 1 }
fn is_long(n: Noisy) -> Bool { string.len(n.name) > 1 }
fn close(m: Map[String, Int]) -> Bool { map.close_map(m); true }

fn moves(go: Bool) -> () effects { io } capabilities { io } {
    let first = make(f"first {go}");
    let second = make(f"second {go}");
    let r = go && keep(first);
    println_str(f"and {r}");
    let q = go || keep(second);
    println_str(f"or {q}");
}

fn makes(go: Bool) -> () effects { io } capabilities { io } {
    if go && is_long(make("made")) && is_long(make("x")) { println_str("then"); } else { println_str("else"); };
}

fn assigns(n: Int) -> Int effects { io } capabilities { io } {
    let mut held = make("start");
    let mut i = 0;
    while i < n && ({ held = make(f"turn {i}"); true }) {
        i = i + 1;
        i == 2 && keep(make("last")) && { return i };
    };
    0
}

fn handles(go: Bool) -> Bool {
    let m: Map[String, Int] = map.new_map();
    let made = go && map.contains_key(map.insert(map.new_map(), "c", 3), "c");
    made && close(m)
}

fn name_from(go: Bool) -> String {
    let names = [f"zero", f"one"];
    let mut name = f"none";
    go && { name = names[1]; true };
    name
}

fn main() -> Int effects { io } capabilities { io } {
    moves(true);
    moves(false);
    makes(true);
    makes(false);
    println_int(assigns(5));
    println_int(assigns(1));
    println_str(f"{handles(true)} {handles(false)} {name_from(true)} {name_from(false)}");
    0
}
"#,
        &[
            "drop first true",
            "and true",
            "or true",
            "drop second true",
            "and false",
            "drop second false",
            "or true",
            "drop first false",
            "drop made",
            "drop x",
            "else",
            "else",
            "drop start",
            "drop turn 0",
            "drop last",
            "drop turn 1",
            "2",
            "drop start",
            "drop turn 0",
            "0",
            "true false one none",
        ],
    );
}

/// A struct without fields once had no size, and a `Vec` of such values was
/// always empty.
#[test]
fn values_without_fields_fill_a_vector() {
    assert_clean_output(
        r#"
import std.box;
import std.io;
import std.map;
import std.option;
import std.vec;

struct Nothing { }
struct Origin;
struct Pair { a: Nothing, b: Origin }
enum Kind { Off, On(Nothing) }

fn count[T](v: Vec[T]) -> Int { let mut n = 0; for x in v { n = n + 1; }; n }
fn found[T](o: Option[T]) -> Int { match o { Some(_) => 1, None => 0 } }

fn main() -> Int effects { io } capabilities { io } {
    let v = [Nothing { }, Nothing { }];
    println_str(f"literal {v.len} {count(v)} {count([Origin, Origin, Origin])}");

    let mut w: Vec[Nothing] = vec.new_vec();
    w = vec.push(w, Nothing { });
    w = vec.push(w, v[1]);
    let kept = w;
    w = vec.push(w, Nothing { });
    w[1] = Nothing { };
    let r = &mut w[2];
    *r = Nothing { };
    println_str(f"push {w.len} {kept.len} {found(vec.get(w, 2))} {found(vec.get(w, 3))}");
    println_str(f"more {vec.reverse(w).len} {vec.append(w, v).len} {vec.vec_of(Origin).len}");
    let (taken, rest) = vec.take_at(w, 0);
    println_str(f"take {rest.len} {found(taken)}");

    let pairs = [Pair { a: Nothing { }, b: Origin }];
    println_str(f"pairs {pairs.len} {count(vec.push(pairs, pairs[0]))}");
    let tuples = [(Nothing { }, Origin), (Nothing { }, Origin)];
    let kinds = [On(Nothing { }), Off];
    println_str(f"tuples {tuples.len} kinds {kinds.len}");
    let mut nested = [[Nothing { }], [Nothing { }, Nothing { }]];
    nested[0] = vec.push(nested[0], Nothing { });
    println_str(f"nested {nested[0].len} {nested[1].len}");

    let boxed = [box.new_box(Origin), box.new_box(Origin)];
    let mut m: Map[String, Nothing] = map.new_map();
    m = map.insert(m, "a", Nothing { });
    m = map.insert(m, "b", Nothing { });
    let b = found(map.get(m, "b"));
    println_str(f"boxes {boxed.len} map {map.size(m)} {b}");
    0
}
"#,
        &[
            "literal 2 2 3",
            "push 3 2 1 0",
            "more 3 5 1",
            "take 2 1",
            "pairs 1 2",
            "tuples 2 kinds 2",
            "nested 2 2",
            "boxes 2 map 2 1",
        ],
    );
}

/// A call of the function `total` in a closure once counted as a use of the
/// local `total`, so the closure took it.
#[test]
fn a_closure_leaves_a_local_with_the_name_of_a_called_function() {
    assert_clean_output(
        &format!(
            r#"{NOISY}
fn total(n: Int) -> Int {{ n + 1 }}
fn lent(total: Ref[Noisy]) -> Int {{
    let f = |n: Int| -> Int {{ total(n) }};
    f(3) + len(total.name)
}}

fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    {{
        let total = make("guard");
        let f = |n: Int| -> Int {{ total(n) }};
        let g = |n: Int| -> Int {{ let inner = |m: Int| -> Int {{ total(m) }}; inner(n) + total(n) }};
        println_int(f(1) + g(1));
        println_str(total.name);
        println_int(lent(&total));
        let kept = total;
        println_int(f(2));
        println_str(kept.name);
    }};
    {{
        // The closure uses both.
        let total = make("both");
        let f = |n: Int| -> Int {{ total(n) + len(total.name) }};
        println_int(f(1));
    }};
    {{
        let total = f"text{{total(6)}}";
        let f = |n: Int| -> Int {{ total(n) }};
        println_str(f"{{total}} {{f(1)}}");
    }};
    0
}}
"#
        ),
        &[
            "6",
            "guard",
            "9",
            "3",
            "guard",
            "drop guard",
            "6",
            "drop both",
            "text7 2",
        ],
    );
}

#[test]
fn a_tail_call_after_and_or_or_releases_the_values_of_its_caller() {
    let body = r#"
enum Chain { End, Node(String, Box[Chain]) }

fn holds(chain: Chain, wanted: String) -> Bool {
    match chain {
        End => false,
        Node(value, rest) => value == wanted || holds(*rest, wanted),
    }
}

fn grows(texts: Vec[String], n: Int) -> Bool {
    let text = f"text {n}";
    n == 0 && texts.len() == 3 || n > 0 && grows(vec.push(texts, text), n - 1)
}

fn uses(item: Noisy, n: Int) -> Bool effects { io } capabilities { io } {
    let own = make(f"own {n}");
    println_str(f"{item.name} {n}");
    own.name.len() > 0 && (n == 0 || uses(item, n - 1))
}

fn hands_on(item: Noisy, n: Int) -> Bool effects { io } capabilities { io } {
    n == 0 || hands_on(make(f"{item.name}{n}"), n - 1)
}

fn main() -> Int effects { io } capabilities { io } {
    let mut chain = End();
    for i in 0..1000 { chain = Node(f"value {i}", box.new_box(chain)); }
    println_bool(holds(chain, "value 0"));
    println_bool(holds(chain, "other"));
    println_bool(grows([], 3));
    println_bool(uses(make("item"), 1));
    println_bool(hands_on(make("a"), 2));
    0
}
"#;
    // The same as for these functions with `if` in place of the operators.
    let expected = [
        "true",
        "false",
        "true",
        "item 1",
        "item 0",
        "drop own 0",
        "drop own 1",
        "true",
        "drop item",
        "drop a21",
        "drop a2",
        "drop a",
        "true",
    ];
    assert_clean_output(&format!("import std.box;\n{NOISY}{body}"), &expected);
}

/// Several variants use the code of one arm (#540). Each has its payload in
/// another place, and after a guard that is false each goes to its own next arm.
#[test]
fn variants_that_share_an_arm_keep_their_own_values() {
    let shared = r#"
enum E { A(String), B(String), C(Int), D }
fn ors(e: E) -> String { match e { A(x) | B(x) => f"s{x}", C(n) => f"c{n}", D => "d" } }
fn guards(e: E, k: Int) -> String {
    match e {
        all if k == 0 => ors(all),
        A(x) if k == 1 => f"A1{x}",
        A(x) | B(x) if k < 3 => f"AB{x}",
        C(n) if n > 5 => "big",
        B(x) => f"B{x}",
        rest if k == 9 => f"r{ors(rest)}",
        other => f"o{ors(other)}",
    }
}
fn b(v: Bool, k: Int) -> String {
    match v { true if k == 0 => "t0", x if k == 1 => f"x{x}", false if k == 2 => "f2", y => f"y{y}" }
}
fn early(e: E, k: Int) -> Int { match e { all if k == 0 => { return 7; }, D => { return 8; }, _ => 9 } }
fn main() -> Int effects { io } capabilities { io } {
    for k in 0..4 {
        println_str(guards(A("q"), k)); println_str(guards(B("w"), k)); println_str(guards(C(3), k)); println_str(guards(C(8), k)); println_str(guards(D(), k));
        println_str(f"{b(true, k)} {b(false, k)}"); };
    println_str(guards(D(), 9));
    println_str(guards(A("z"), 9));
    println_int(early(D(), 0) * 100 + early(D(), 1) * 10 + early(A("p"), 1));
    0
}
"#;
    let expected = "sq,sw,c3,c8,d,t0 yfalse,A1q,ABw,oc3,big,od,xtrue xfalse,\
        ABq,ABw,oc3,big,od,ytrue f2,osq,Bw,oc3,big,od,ytrue yfalse,rd,rsz,789";
    assert_clean_output(
        &format!("import std.io;\n{shared}"),
        &expected.split(',').collect::<Vec<_>>(),
    );

    let owned = r#"
enum H { A(Noisy), B(Noisy), M(Map[String, Int]), V(Vec[Int]), N }
fn take(h: H) -> Int { match h { A(n) | B(n) => number(n.name), M(m) => map.size(m), V(v) => v.len(), N => 0 } }
fn one(h: H, k: Int) -> Int {
    match h {
        A(n) | B(n) if number(n.name) == k => number(n.name) * 100,
        all if k == 0 => take(all),
        M(m) => map.size(m) + 1,
        rest => take(rest) + 1000,
    }
}
fn cls(h: H) -> Fn() -> Int { match h { V(v) => || -> Int { v.len() }, other => { let n = take(other); || -> Int { n } } } }
fn main() -> Int effects { io } capabilities { io } {
    for k in 0..3 {
        println_int(one(A(make("1")), k)); println_int(one(B(make("2")), k));
        println_int(one(M(map.new_map()), k)); println_int(one(V([1, 2, 3]), k)); println_int(one(N(), k));
    };
    let f = cls(V([1, 2])); println_int(f());
    let g = cls(B(make("5"))); println_int(g());
    0
}
"#;
    let owned = format!("{NOISY}fn number(text: String) -> Int {{ match string.parse_int(text) {{ Ok(n) => n, Err(_) => -1 }} }}\n{owned}");
    let expected = "1,drop 1,2,drop 2,0,3,0,100,drop 1,1002,drop 2,1,1003,1000,\
        1001,drop 1,200,drop 2,1,1003,1000,2,drop 5,5";
    assert_clean_output(&owned, &expected.split(',').collect::<Vec<_>>());
}

/// Each way in which a step of a loop can make a text longer, with the number of
/// bytes that it adds.
const GROWING_STEPS: [(&str, u64); 18] = [
    ("t = t + \"x\";", 1),
    ("t = t + \"ab\" + \"c\";", 3),
    ("t += \"ab\";", 2),
    ("t = f\"{t}x\";", 1),
    ("let u = t + \"x\"; t = u;", 1),
    ("t = (if i > 3 { t } else { t + \"\" }) + \"x\";", 1),
    ("p.text = p.text + \"x\";", 1),
    ("p.text += \"x\";", 1),
    ("p.add(\"x\");", 1),
    ("p = Page { text: p.text + \"x\", n: p.n + 1 };", 1),
    ("v[1] = v[1] + \"x\";", 1),
    ("v[1] += \"x\";", 1),
    ("v[1] = f\"{v[1]}x\";", 1),
    ("*b = *b + \"x\";", 1),
    ("*b += \"x\";", 1),
    ("add_to(&mut t, \"x\");", 1),
    ("write_to(&mut t, \"x\");", 1),
    ("if i == 0 { t = repeat(\"\", n); }", 1),
];

/// The program gets the number of a step and how often it runs. One build is enough
/// for all of them.
fn growing_text_program(dir: &Path) -> PathBuf {
    let steps: String = GROWING_STEPS
        .iter()
        .enumerate()
        .map(|(number, (step, _))| format!("        if k == {number} {{ {step} }}\n"))
        .collect();
    let source = r#"
import std.box;
import std.env;
import std.io;
import std.string;
import std.vec;

struct Page { text: String, n: Int }
impl Page { fn add(&mut self, s: String) -> () { self.text = self.text + s; } }

fn add_to(out: RefMut[String], s: String) -> () { *out = *out + s; }
fn write_to(out: RefMut[String], s: String) -> () { *out = f"{*out}{s}"; }
fn repeat(text: String, n: Int) -> String { if n == 0 { text } else { repeat(text + "x", n - 1) } }
fn number(at: Int) -> Int effects { env } capabilities { env } {
    match env.arg_at(at) {
        Some(text) => match string.parse_int(text) { Ok(n) => n, Err(_) => -1 },
        None => -1,
    }
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    let k = number(1);
    let n = number(2);
    let mut t = "";
    let mut p = Page { text: "", n: 0 };
    let mut v = ["", ""];
    let mut b = new_box("");
    for i in 0..n {
STEPS    }
    println_int(len(t) + len(p.text) + len(v[1]) + len(*b));
    0
}
"#
    .replace("STEPS", &steps);
    let file = dir.join("main.liy");
    std::fs::write(&file, source).expect("write source");
    let binary = dir.join("growing");
    let output = Command::new(support::liyana())
        .arg("build")
        .arg(&file)
        .arg("-o")
        .arg(&binary)
        .env("LIYANA_CHECK_LEAKS", "1")
        .output()
        .expect("run liyana build");
    assert!(output.status.success(), "{output:?}");
    binary
}

/// Length of the text, allocations and the most bytes in use at a time.
fn growing_text_usage(binary: &Path, step: usize, turns: u64) -> (u64, u64, u64) {
    let output = Command::new(binary)
        .args([step.to_string(), turns.to_string()])
        .env("LIYANA_LEAK_STATS", "1")
        .output()
        .expect("run the program");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    let usage: serde_json::Value = serde_json::from_str(stderr.trim()).expect("only the usage");
    let count = |name: &str| usage[name].as_u64().expect("a number");
    let length = String::from_utf8_lossy(&output.stdout).trim().parse();
    (
        length.expect("the length"),
        count("allocations"),
        count("peak_bytes"),
    )
}

#[test]
fn a_text_that_grows_in_a_loop_doubles_its_storage() {
    let dir = tempdir().expect("tempdir");
    let binary = growing_text_program(dir.path());
    for (number, (step, bytes)) in GROWING_STEPS.into_iter().enumerate() {
        let (_, few, _) = growing_text_usage(&binary, number, 0);
        let (length, allocations, peak) = growing_text_usage(&binary, number, 4000);
        assert_eq!(length, 4000 * bytes, "{step}");
        // 15, 30, 60 .. 15,360 bytes. The first `+` of two can need one of its own.
        let grown = allocations - few;
        assert!(grown <= 14, "{step}: {grown} allocations");
        // The old storage and the new one, which has twice the room.
        assert!(peak <= length * 3 + 1024, "{step}: {peak} bytes");
    }
    // Four times the steps need two allocations more. A copy for each step of the
    // longer run would have 80 GB.
    let (_, fewer, _) = growing_text_usage(&binary, 0, 100_000);
    let (length, more, _) = growing_text_usage(&binary, 0, 400_000);
    assert_eq!((length, more - fewer), (400_000, 2));
}

#[test]
fn a_text_with_a_second_owner_keeps_its_bytes() {
    assert_clean_output(
        r#"
import std.io;
import std.string;
import std.vec;

struct Page { text: String, n: Int }

fn check(n: Int) -> Result[String, String] { if n > 1 { Err("stop") } else { Ok("k") } }
fn all(n: Int) -> Result[String, String] {
    let mut t = "s" + "t";
    for i in 0..n { t = t + check(i)?; }
    Ok(t)
}
fn until_error() -> String {
    let mut t = "u" + "v";
    for i in 0..5 { t = t + match check(i) { Ok(s) => s, Err(_) => { break } }; }
    t
}
fn end(t: String) -> String { t + "." }
fn longer(t: String) -> String { let mut u = t; u += u; u = u + u + u; f"{u}{u}" }
fn write(out: RefMut[String], s: String) -> () { *out = *out + s; *out += "|"; }

fn main() -> Int effects { io } capabilities { io } {
    let mut t = "a";
    t = t + "b";
    let first = t;
    t = t + "c";
    let second = t;
    t += first;
    t = t + "d" + second;
    println_str(f"{first} {second} {t}");
    // The call only reads the text of its caller.
    println_str(f"{end(first)} {end(first)} {longer(first)} {first}");

    let mut p = Page { text: "p" + first, n: 1 };
    let q = p;
    p.text = p.text + "1";
    p.text += "2";
    let mut pages = [p, q, p];
    let before = pages;
    pages[0].text = pages[0].text + pages[1].text;
    pages[2].text += pages[2].text;
    pages[1].text = f"{pages[1].text}{pages[0].text}{{0}}";
    println_str(f"{p.text} {q.text} {before[0].text} {before[1].text} {before[2].text}");
    println_str(f"{pages[0].text} {pages[1].text} {pages[2].text}");

    let mut out = "o" + "0";
    let old = out;
    write(&mut out, "1"); write(&mut out, out); write(&mut out, old);
    println_str(f"{out} {old}");
    let show = |s: String| -> String { out + s };
    println_str(f"{show("x")} {show("y")} {out}");

    println_str(match all(2) { Ok(s) => s, Err(e) => e });
    println_str(match all(3) { Ok(s) => s, Err(e) => e });
    println_str(until_error());
    // Nothing to put behind the text, and nothing before it.
    let mut e = "e" + "f"; let same = e;
    e = e + ""; e += ""; e = f"{e}"; e = "" + e; let mut none = ""; none += ""; none = none + "";
    println_str(f"{e} {same} {none.is_empty()}");
    0
}
"#,
        &[
            "ab abc abcabdabc",
            "ab. ab. abababababababababababab ab",
            "pab12 pab pab12 pab pab12",
            "pab12pab pabpab12pab{0} pab12pab12",
            "o01|o01||o0| o0",
            "o01|o01||o0|x o01|o01||o0|y o01|o01||o0|",
            "stkk",
            "stop",
            "uvkk",
            "ef ef true",
        ],
    );
}

#[test]
fn a_growing_text_leaves_the_text_of_other_threads_as_it_is() {
    assert_clean_output(
        r#"
import std.concurrent;
import std.io;
import std.string;
import std.vec;

fn grown(text: String, id: Int) -> Int {
    let mut t = text;
    for i in 0..500 { t = t + "x"; t += f"{id}"; }
    len(t)
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let mut text = "a" + "b";
    text = text + "c";
    let kept = text;
    let Ok(shared) = try_arc_new(text) else { return 1; };
    let mut tasks: Vec[Task[Int]] = [];
    for id in 0..8 {
        let Ok(own) = try_arc_clone(shared) else { return 1; };
        let Ok(task) = try_spawn(|| -> Int {
            match arc_get(own) { Ok(got) => grown(got, id), Err(_) => -1 }
        }) else { return 1; };
        tasks = vec.push(tasks, task);
    }
    let mut mine = kept;
    for _ in 0..500 { mine += "m"; }
    let mut n = 0;
    for task in tasks { n = n + (match join_value(task) { Ok(v) => v, Err(_) => -1 }); }
    println_str(f"{n} {len(mine)} {kept} {match arc_get(shared) { Ok(got) => got, Err(_) => "gone" }}");
    0
}
"#,
        &["8024 503 abc abc"],
    );
}

/// `sort` changes one list in place and copies the elements between two lists.
#[test]
fn sort_keeps_each_element_and_the_order_of_equal_ones() {
    let source = r##"
import std.io;
import std.panic;
import std.string;
import std.vec;

struct Row { key: Int, at: Int, name: String }

fn rows(n: Int, keys: Int) -> Vec[Row] {
    let mut x = 7;
    let mut made: Vec[Row] = [];
    for at in 0..n {
        x = (x * 1103515245 + 12345) % 2147483648;
        made = made.push(Row { key: x / 65536 % keys, at: at, name: f"row {at}" });
    };
    made
}

// Every row of `before`, and each one once.
fn has_all(before: Vec[Row], after: Vec[Row]) -> Bool {
    let mut seen: Vec[Bool] = [];
    for _ in before { seen = seen.push(false); };
    for row in after {
        if seen[row.at] || row.name != f"row {row.at}" || row.key != before[row.at].key { return false; };
        seen[row.at] = true;
    };
    after.len() == before.len()
}

// Rows with equal keys keep their order.
fn is_in_order(rows: Vec[Row]) -> Bool {
    for i in 1..rows.len() {
        let one = rows[i - 1];
        let two = rows[i];
        if one.key > two.key || (one.key == two.key && one.at > two.at) { return false; };
    };
    true
}

fn is_unchanged(rows: Vec[Row]) -> Bool {
    for i in 0..rows.len() { if rows[i].at != i { return false; }; };
    true
}

fn by_key(rows: Vec[Row], bad: Int) -> Vec[Row] {
    let none: Vec[Bool] = [];
    vec.sort(rows, |a: Row, b: Row| -> Bool {
        if a.at == bad || b.at == bad { none[0] } else { a.key < b.key }
    })
}

fn main() -> Int effects { io } capabilities { io } {
    let mut wrong = 0;
    let mut sizes: Vec[Int] = [63, 64, 65, 127, 128, 129, 1000];
    for n in 0..41 { sizes = sizes.push(n); };
    for n in sizes {
        for keys in [1, 5, 30000] {
            let list = rows(n, keys);
            let sorted = by_key(list, -1);
            if !(has_all(list, sorted) && is_in_order(sorted) && is_unchanged(list)) { wrong = wrong + 1; };
            let again = by_key(sorted, -1);
            if !(has_all(list, again) && is_in_order(again)) { wrong = wrong + 1; };
        };
        let list = rows(n, 9);
        let always = vec.sort(list, |a: Row, b: Row| -> Bool { true });
        let never = vec.sort(list, |a: Row, b: Row| -> Bool { false });
        let senseless = vec.sort(list, |a: Row, b: Row| -> Bool { (a.at * 7 + b.at * 13) % 3 == 0 });
        if !(has_all(list, always) && has_all(list, never) && has_all(list, senseless)) { wrong = wrong + 1; };
    };
    println_int(wrong);
    let mut panics = 0;
    for bad in 0..41 {
        let list = rows(41, 9);
        match panic.catch(|| -> Int { by_key(list, bad).len() }) {
            Ok(_) => (),
            Err(_) => { panics = panics + 1; },
        };
        if !(is_unchanged(list) && has_all(list, list)) { wrong = wrong + 1; };
    };
    println_int(panics);
    println_int(wrong);
    0
}
"##;
    // No list is wrong, 41 comparisons panicked, and still no list is wrong.
    assert_clean_output(source, &["0", "41", "0"]);
}

/// A local list remembers in a loop that it has one owner. Each way to make another
/// owner between two writes has to end that. The program shows the other owners at the
/// end, and a build that checks stops at a write with a wrong answer.
#[test]
fn a_write_in_a_loop_never_changes_another_owner() {
    assert_clean_output(
        r#"import std.box;
import std.io;
import std.vec;

struct Row { name: String, items: Vec[Int] }

fn show(name: String, v: Vec[Int]) -> () effects { io } capabilities { io } {
    let mut out = name;
    for x in v { out = f"{out} {x}"; };
    println_str(out);
}
fn same(v: Vec[Int]) -> Vec[Int] { v }
fn pair(v: Vec[Int]) -> (Vec[Int], Int) { (v, v.len) }
fn add_to(all: RefMut[Vec[Vec[Int]]], v: Vec[Int]) -> () { *all = vec.push(*all, v); }
fn raise(v: RefMut[Vec[Int]], all: RefMut[Vec[Vec[Int]]]) -> () { v[0] = v[0] + 1; *all = vec.push(*all, *v); }
fn small(n: Int) -> Result[Int, String] { if n < 2 { Ok(n) } else { Err("large") } }

fn direct() -> Vec[Vec[Int]] {
    let mut v = [0, 0];
    let mut all: Vec[Vec[Int]] = [];
    for i in 1..4 { v[0] = i; all = vec.push(all, v); v[1] = i; };
    vec.push(all, v)
}
fn through_calls() -> Vec[Vec[Int]] {
    let mut v = [0, 0];
    let mut all: Vec[Vec[Int]] = [];
    for i in 1..3 {
        v[0] = i;
        let a = same(v);
        v[1] = i;
        let (b, n) = pair(v);
        v[0] = 10 * n;
        add_to(&mut all, v);
        v[1] = 7;
        raise(&mut v, &mut all);
        v[1] = 8;
        all = vec.push(vec.push(all, a), b);
    };
    vec.push(all, v)
}
fn in_other_values() -> Vec[Vec[Int]] {
    let mut v = [0, 0];
    let mut all: Vec[Vec[Int]] = [];
    for i in 1..3 {
        v[0] = i;
        let row = Row { name: "row", items: v };
        v[0] = 10 + i;
        let some = Some(v);
        v[0] = 20 + i;
        let cell = box.new_box(v);
        v[0] = 30 + i;
        let get = || -> Vec[Int] { v };
        v[0] = 40 + i;
        let sum = |x: Int| -> Int { v[0] + x };
        v[0] = 50 + i;
        all = vec.push(vec.push(all, row.items), match some { Some(w) => w, None => [] });
        all = vec.push(vec.push(vec.push(all, *cell), get()), [sum(1)]);
    };
    vec.push(all, v)
}
fn with_jumps() -> Result[Vec[Vec[Int]], String] {
    let mut v = [0, 0];
    let mut all: Vec[Vec[Int]] = [];
    let mut i = 0;
    loop {
        i = i + 1;
        v[0] = i;
        if i == 2 { all = vec.push(all, v); continue; } else { () };
        v[1] = v[1] + small(i - 3 * (i / 3))?;
        if i == 4 { all = vec.push(all, v); break; } else { () };
    };
    v[1] = 9;
    for x in v { v[0] = x; v[1] = v[1] + x; };
    Ok(vec.push(all, v))
}
fn nested() -> Vec[Vec[Int]] {
    let mut grid = [[0, 0], [0, 0]];
    let mut row = [5, 5];
    let mut old = grid;
    for i in 0..2 {
        for j in 0..2 {
            grid[i][j] = grid[i][j] + i + j;
            row[j] = i;
            if j == 0 { grid[i] = row; } else { () };
            row[j] = 9;
        };
        if i == 0 { old = grid; } else { row = grid[0]; };
        row[0] = 3;
    };
    vec.push(vec.append(grid, old), row)
}
fn traded() -> Vec[Vec[Int]] {
    let mut a = [1, 1];
    let mut b = [2, 2];
    let mut all: Vec[Vec[Int]] = [];
    for i in 0..3 {
        a[0] = a[0] + 10;
        b[0] = b[0] + 20;
        let c = a;
        a = b;
        b = c;
        a[1] = i;
        let d = if i == 1 { a } else { b };
        a[0] = a[0] + 100;
        b[0] = b[0] + 200;
        all = vec.push(all, d);
    };
    vec.push(vec.push(all, a), b)
}
fn texts() -> Vec[String] {
    let mut v = ["a", "b"];
    let mut kept: Vec[Vec[String]] = [];
    for i in 0..3 {
        v[0] = f"{v[0]}{i}";
        v[1] += "x";
        kept = vec.push(kept, v);
        v[1] += "y";
    };
    [kept[0][0], kept[0][1], kept[2][1], v[0], v[1]]
}

fn main() -> Int effects { io } capabilities { io } {
    for v in direct() { show("direct", v); };
    for v in through_calls() { show("calls", v); };
    for v in in_other_values() { show("values", v); };
    match with_jumps() {
        Ok(all) => for v in all { show("jumps", v); },
        Err(e) => println_str(e),
    };
    for v in nested() { show("nested", v); };
    for v in traded() { show("traded", v); };
    for s in texts() { println_str(s); };
    0
}
"#,
        &[
            "direct 1 0",
            "direct 2 1",
            "direct 3 2",
            "direct 3 3",
            "calls 20 1",
            "calls 21 7",
            "calls 1 0",
            "calls 1 1",
            "calls 20 2",
            "calls 21 7",
            "calls 2 8",
            "calls 2 2",
            "calls 21 8",
            "values 1 0",
            "values 11 0",
            "values 21 0",
            "values 31 0",
            "values 42",
            "values 2 0",
            "values 12 0",
            "values 22 0",
            "values 32 0",
            "values 43",
            "values 52 0",
            "jumps 2 1",
            "jumps 4 2",
            "jumps 9 22",
            "nested 0 6",
            "nested 1 11",
            "nested 0 6",
            "nested 0 0",
            "nested 3 6",
            "traded 11 1",
            "traded 231 1",
            "traded 341 1",
            "traded 452 2",
            "traded 541 1",
            "a0",
            "bx",
            "bxyxyx",
            "a012",
            "bxyxyxy",
        ],
    );
}

/// All variants share the same bytes (#568). Here the payloads have numbers of each size,
/// addresses, floats and structures at the same place, and each variant follows each other
/// one in a local and in a list.
#[test]
fn each_variant_of_an_enum_keeps_its_value() {
    assert_clean_output(
        r#"import std.io;
import std.vec;
import std.box;
import std.string;

trait Shape {
    fn area(self: Self) -> Int;
}

struct Square { side: Int }

impl Shape[Square] {
    fn area(self: Square) -> Int { self.side * self.side }
}

struct Small { a: Bool, b: Int8, c: UInt16, d: Float32 }
struct Mixed { on: Bool, text: String, half: Float32, wide: Int128, last: Char }
struct Nested { first: Bool, inner: Option[Small], list: Vec[String] }

enum Any {
    Nothing,
    Flag(Bool),
    Tiny(Int8),
    Letter(Char),
    Half(Float32),
    Real(Float),
    Whole(Int),
    Huge(UInt128),
    Text(String),
    List(Vec[Int]),
    Parts(Small),
    Wide(Mixed),
    Deep(Nested),
    Cell(Box[Any]),
    Work(Fn(Int) -> Int),
    Thing(dyn Shape),
    Unit(()),
    Pair((Bool, Option[Int])),
    Maybe(Option[Box[Any]]),
    Outcome(Result[String, Int])
}

fn small(n: Int) -> Small {
    Small { a: n % 2 == 1, b: -7, c: 65000, d: 1.5 }
}

fn show_small(s: Small) -> String {
    f"{s.a} {s.b} {s.c} {s.d}"
}

fn show(any: Any) -> String {
    match any {
        Nothing => "nothing",
        Flag(b) => f"flag {b}",
        Tiny(n) => f"tiny {n}",
        Letter(c) => f"letter {c}",
        Half(x) => f"half {x}",
        Real(x) => f"real {x}",
        Whole(n) => f"whole {n}",
        Huge(n) => f"huge {n}",
        Text(t) => f"text {t}",
        List(items) => f"list {items.len()} {items[1]}",
        Parts(s) => f"parts {show_small(s)}",
        Wide(m) => f"wide {m.on} {m.text} {m.half} {m.wide} {m.last}",
        Deep(n) => match n.inner {
            Some(s) => f"deep {n.first} {show_small(s)} {n.list[0]}",
            None => f"deep {n.first} none {n.list.len()}",
        },
        Cell(inner) => f"cell of {show(*inner)}",
        Work(f) => f"work {f(20)}",
        Thing(shape) => f"thing {shape.area()}",
        Unit(_) => "unit",
        Pair(p) => match p.1 {
            Some(n) => f"pair {p.0} {n}",
            None => f"pair {p.0} none",
        },
        Maybe(m) => match m {
            Some(inner) => f"maybe {show(*inner)}",
            None => "maybe not",
        },
        Outcome(r) => match r {
            Ok(t) => f"good {t}",
            Err(code) => f"bad {code}",
        },
    }
}

fn all(name: String) -> Vec[Any] {
    let more = 22;
    let mut items: Vec[Any] = vec.new_vec();
    items = items.push(Nothing());
    items = items.push(Flag(true));
    items = items.push(Tiny(-3));
    items = items.push(Letter('ß'));
    items = items.push(Half(0.25));
    items = items.push(Real(-2.75));
    items = items.push(Whole(-9000000000));
    items = items.push(Huge(340282366920938463463374607431768211455));
    items = items.push(Text(f"to {name}"));
    items = items.push(List([4, 5, 6]));
    items = items.push(Parts(small(1)));
    items = items.push(Wide(Mixed { on: true, text: f"m {name}", half: 3.5, wide: -5, last: 'z' }));
    items = items.push(Deep(Nested { first: true, inner: Some(small(2)), list: [f"l {name}"] }));
    items = items.push(Deep(Nested { first: false, inner: None(), list: [name, name] }));
    items = items.push(Cell(box.new_box(Text(f"in {name}"))));
    items = items.push(Work(|n: Int| -> Int { n + more }));
    items = items.push(Thing(Square { side: 9 }));
    items = items.push(Unit(()));
    items = items.push(Pair((true, Some(12))));
    items = items.push(Pair((false, None())));
    items = items.push(Maybe(Some(box.new_box(Whole(5)))));
    items = items.push(Maybe(None()));
    items = items.push(Outcome(Ok(f"r {name}")));
    items = items.push(Outcome(Err(404)));
    items
}

fn main() -> Int effects { io } capabilities { io } {
    let mut items = all("Ann");
    for item in items {
        print_str(show(item) + "\n");
    };
    // Each variant takes the place of each other one.
    let mut slot: Any = Nothing();
    let mut length = 0;
    for first in items {
        slot = first;
        length = length + show(slot).len();
        for second in items {
            slot = second;
            length = length + show(slot).len();
        };
    };
    print_int(length);
    let last = items.len() - 1;
    for i in 0..last {
        items[i] = items[last - i];
    };
    print_str(show(items[0]) + ", " + show(items[last - 3]) + "\n");
    0
}
"#,
        &[
            "nothing",
            "flag true",
            "tiny -3",
            "letter ß",
            "half 0.25",
            "real -2.75",
            "whole -9000000000",
            "huge 340282366920938463463374607431768211455",
            "text to Ann",
            "list 3 5",
            "parts true -7 65000 1.5",
            "wide true m Ann 3.5 -5 z",
            "deep true false -7 65000 1.5 l Ann",
            "deep false none 2",
            "cell of text in Ann",
            "work 42",
            "thing 81",
            "unit",
            "pair true 12",
            "pair false none",
            "maybe whole 5",
            "maybe not",
            "good r Ann",
            "bad 404",
            "8325",
            "bad 404, maybe whole 5",
        ],
    );
}

/// A payload leaves an enum behind a reference, and the call that gets it panics. The place
/// keeps its variant and what the condition of `Port` needs, and nothing of another variant
/// changes there. The `drop` of the owner reads all of it.
#[test]
fn a_panic_leaves_the_enum_that_gave_its_payload_away_valid() {
    assert_clean_output(
        r#"import std.io;
import std.panic;
import std.result;
import std.string;

type Port = Int where 1 <= self;

struct Ticket { name: String }

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }

impl Drop[Ticket] {
    fn drop(self: Ticket) -> () effects { io } capabilities { io } {
        println_str(f"end {self.name}")
    }
}

struct Open { ticket: Ticket, port: Port }
struct Named { first: String, ticket: Ticket }
enum Way { Known(Open), Text(Named), Other(Ticket) }
struct Owner { way: Way }

// It sees what the panic left in the place.
impl Drop[Owner] {
    fn drop(self: Owner) -> () effects { io } capabilities { io } {
        println_str(match self.way {
            Known(o) => f"known {o.ticket.name.len()} {100 / o.port}",
            Text(n) => f"text {n.first.len()} {n.ticket.name.len()}",
            Other(t) => f"other {t.name.len()}",
        })
    }
}

fn open_again(o: Open, n: Int) -> Open {
    let port = Port(30 + 10 / n);
    Open { ticket: o.ticket, port: port }
}

fn named_again(t: Named, n: Int) -> Named {
    Named { first: f"{t.first} {10 / n}", ticket: t.ticket }
}

fn update(way: RefMut[Way], n: Int) -> () effects { io } capabilities { io } {
    *way = match *way {
        Known(o) => Known(open_again(o, n)),
        Text(t) => Text(named_again(t, n)),
        Other(t) => Text(named_again(Named { first: "other", ticket: t }, n)),
    };
}

fn way(i: Int) -> Way {
    let ticket = Ticket { name: f"t{i}" };
    if i == 0 { Known(Open { ticket: ticket, port: Port(20) }) }
    else if i == 1 { Text(Named { first: f"a longer text {i}", ticket: ticket }) }
    else { Other(ticket) }
}

fn main() -> Int effects { io, panic, concurrency } capabilities { io, concurrency } {
    for n in 0..2 {
        for i in 0..3 {
            println_str(f"-- {n} {i}");
            let done = panic.catch(|| -> () {
                let mut o = Owner { way: way(i) };
                update(&mut o.way, n);
            });
            println_str(if done.is_ok() { "done" } else { "panic" });
        };
    };
    0
}
"#,
        &[
            "-- 0 0",
            "end t0",
            "known 0 5",
            "panic",
            "-- 0 1",
            "end t1",
            "text 15 0",
            "panic",
            "-- 0 2",
            "end t2",
            "other 0",
            "panic",
            "-- 1 0",
            "known 2 2",
            "end t0",
            "done",
            "-- 1 1",
            "text 18 2",
            "end t1",
            "done",
            "-- 1 2",
            "text 8 2",
            "end t2",
            "done",
        ],
    );
}

/// A function can move the payload of one of several variants, or a part of it. The rest
/// ends once, and nothing ends for the variants that the value does not have.
#[test]
fn a_moved_payload_of_an_enum_ends_once() {
    assert_clean_output(
        r#"import std.io;
import std.vec;
import std.string;

struct Ticket { name: String, seat: Int }

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }

impl Drop[Ticket] {
    fn drop(self: Ticket) -> () effects { io } capabilities { io } {
        print_str(f"end {self.name}\n")
    }
}

struct Two { left: Ticket, right: Ticket, note: String }

enum Seat {
    Empty,
    One(Ticket),
    Number(Int),
    Both(Two),
    Named(String),
    Row(Vec[Ticket])
}

fn ticket(name: String) -> Ticket { Ticket { name: name, seat: 4 } }

fn use_ticket(t: Ticket) -> Int effects { io } capabilities { io } {
    print_str(f"use {t.name}\n");
    t.seat
}

fn take(seat: Seat) -> Int effects { io } capabilities { io } {
    match seat {
        Empty => 0,
        One(t) => use_ticket(t),
        Number(n) => n,
        Both(two) => use_ticket(two.left),
        Named(n) => n.len(),
        Row(list) => list.len(),
    }
}

fn first_of(seat: Seat) -> Option[Ticket] {
    match seat {
        One(t) => Some(t),
        Both(two) => Some(two.right),
        _ => None(),
    }
}

fn seats(n: Int) -> Seat {
    if n == 0 { Empty() }
    else if n == 1 { One(ticket("a")) }
    else if n == 2 { Number(77) }
    else if n == 3 { Both(Two { left: ticket("l"), right: ticket("r"), note: "both" }) }
    else if n == 4 { Named("somebody") }
    else { Row([ticket("x"), ticket("y")]) }
}

fn main() -> Int effects { io } capabilities { io } {
    for n in 0..6 {
        print_str(f"-- {n}\n");
        print_int(take(seats(n)));
        match first_of(seats(n)) {
            Some(t) => print_str(f"first {t.name}\n"),
            None => print_str("no first\n"),
        };
        let mut place = seats(n);
        place = seats((n + 2) % 6);
        let result = if n % 2 == 0 { take(place) } else { 0 };
        print_int(result);
    };
    0
}
"#,
        &[
            "-- 0", "0", "no first", "77", "-- 1", "use a", "4", "end a", "first a", "end a",
            "end a", "0", "end l", "end r", "-- 2", "77", "no first", "8", "-- 3", "use l", "4",
            "end l", "end r", "end l", "first r", "end r", "end l", "end r", "0", "end x", "end y",
            "-- 4", "8", "no first", "0", "-- 5", "2", "end x", "end y", "end x", "end y",
            "no first", "end x", "end y", "0", "end a",
        ],
    );
}

/// LLVM moves the first turn of a loop in front of it when the later ones need no question for the
/// owner (#652). Only the normal build does that. The build that counts every copy has no marks, so
/// it shows what is right, and `--check-leaks` stops at a wrong mark.
#[test]
fn a_loop_that_asks_once_writes_the_same_as_one_that_always_asks() {
    let source = r#"import std.concurrent;
import std.io;
import std.panic;
import std.vec;

fn show(name: String, v: Vec[Int]) -> () effects { io } capabilities { io } {
    let mut out = name;
    for x in v { out = f"{out} {x}"; };
    println_str(out);
}
fn sum(v: Vec[Int]) -> Int { let mut n = 0; for x in v { n += x; }; n }

/// The snapshot from before the loop keeps its values, and a loop without a turn copies nothing.
fn before(v: Vec[Int], from: Int, step: Int) -> Vec[Int] {
    let mut list = v;
    let mut i = from;
    while i < list.len { list[i] = 100 + i; i += step; };
    list
}
/// Turns that write nothing.
fn without_writes(v: Vec[Int], limit: Int) -> Vec[Int] {
    let mut list = v;
    for i in 0..v.len { if v[i] > limit { list[i] = 0; } else { () }; };
    list
}
/// A snapshot in turn `at`, before or behind the write.
fn during(at: Int, is_first: Bool) -> Vec[Vec[Int]] {
    let mut v = [0, 0, 0, 0, 0];
    let mut kept: Vec[Int] = [];
    for i in 0..v.len {
        if is_first && i == at { kept = v; } else { () };
        v[i] = i + 1;
        if !is_first && i == at { kept = v; } else { () };
    };
    [kept, v]
}
/// The inner loop writes the list, and the outer loop takes snapshots.
fn nested(every: Int) -> Vec[Vec[Int]] {
    let mut v = [0, 0, 0, 0, 0, 0];
    let mut all: Vec[Vec[Int]] = [];
    for i in 1..5 {
        let mut j = 0;
        while j < v.len { v[j] = v[j] + i; j += i; };
        if i % every == 0 { all = vec.push(all, v); } else { () };
    };
    vec.push(all, v)
}
/// A second list takes the place of the first one, and both have another owner.
fn replaced() -> Vec[Vec[Int]] {
    let a = [1, 1, 1, 1];
    let b = [2, 2, 2, 2];
    let mut v = a;
    for i in 0..4 { v[i] = 9; if i == 1 { v = b; } else { () }; v[3 - i] = 8; };
    [a, b, v]
}
/// `break`, `continue`, `return` and `?` between two writes.
fn leaves(at: Int, how: Int) -> Result[Vec[Int], Vec[Int]] {
    let start = [0, 0, 0, 0, 0];
    let mut v = start;
    let mut i = 0;
    while i < 5 {
        v[i] = 7;
        i += 1;
        if i == at && how == 0 { break; } else { () };
        if i == at && how == 1 { continue; } else { () };
        if i == at && how == 2 { return Ok(v); } else { () };
        if i == at && how == 3 { let _n: Int = Err(vec.push(start, sum(v)))?; } else { () };
        v[i - 1] = v[i - 1] + 1;
    };
    Ok(v)
}
fn set(v: RefMut[Vec[Int]], i: Int) -> Vec[Int] { v[i] = v[i] + 5; *v }
/// Closures, references and tasks get the list between two writes.
fn shared() -> Vec[Vec[Int]] effects { concurrency } capabilities { concurrency } {
    let mut v = [0, 0, 0];
    let mut all: Vec[Vec[Int]] = [];
    let mut sums: Vec[Int] = [];
    for i in 0..3 {
        v[i] = i + 1;
        let get = || -> Vec[Int] { v };
        v[0] += 10;
        let seen = set(&mut v, 1);
        v[2] += 20;
        let own = v;
        let Ok(work) = try_spawn(|| -> Int { let mut mine = own; for k in 0..3 { mine[k] = mine[k] * 2; }; sum(mine) }) else { return all; };
        v[1] += 30;
        sums = vec.push(sums, match join_value(work) { Ok(n) => n, Err(_) => -1 });
        all = vec.push(vec.push(vec.push(all, get()), seen), own);
    };
    vec.push(vec.push(all, v), sums)
}
/// The index is wrong in the turn `at`, after `at` writes. The snapshot and the texts go away.
fn panics(at: Int) -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let start = [1, 1, 1];
    let n = start.len;
    let Ok(seen) = try_atomic_int(0) else { return -1; };
    let result = panic.catch(|| -> Vec[Int] {
        let mut v = start;
        let mut names = [f"a{at}", f"b{at}"];
        for i in 0..5 {
            names[i % 2] = f"{names[i % 2]}{i}";
            v[if i == at { n } else { i % n }] = i;
            let _ = atomic_add(seen, 1);
        };
        v
    });
    let done = match result { Ok(v) => 1000 * sum(v), Err(_) => 500 };
    done + 10 * atomic_load(seen) + sum(start)
}

fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let kept = [1, 2, 3, 4, 5];
    for from in [0, 2, 5] { show(f"before {from}", before(kept, from, 2)); };
    for limit in [0, 3, 9] { show(f"limit {limit}", without_writes(kept, limit)); };
    show("kept", kept);
    for at in 0..6 {
        for v in during(at, true) { show(f"first {at}", v); };
        for v in during(at, false) { show(f"later {at}", v); };
    };
    for every in 1..5 { for v in nested(every) { show(f"nested {every}", v); }; };
    for v in replaced() { show("replaced", v); };
    for how in 0..4 {
        for at in [1, 3, 5] {
            match leaves(at, how) { Ok(v) => show(f"ok {how} {at}", v), Err(v) => show(f"error {how} {at}", v) };
        };
    };
    for v in shared() { show("shared", v); };
    for at in 0..6 { println_str(f"panic {at} {panics(at)}"); };
    0
}
"#;
    let lines = [
        "kept 1 2 3 4 5",
        "before 2 1 2 102 4 104",
        "error 3 3 0 0 0 0 0 23",
        "shared 72 136 192",
        "panic 3 533",
    ];
    assert_same_as_one_that_always_asks(source, &lines);
}

/// The build that counts every copy has no marks, so it writes what is right. `lines` are some of
/// its lines. The other builds have to write the same, and `--check-leaks` stops at a wrong mark.
fn assert_same_as_one_that_always_asks(source: &str, lines: &[&str]) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write source");
    let run = |options: &[&str]| {
        let mut command = Command::new(support::liyana());
        command.arg("run").args(options).arg(&file);
        let output = command.output().expect("run aic");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(0), "{options:?} stderr={stderr}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let always_asks = run(&["--count-every-copy", "--check-leaks"]);
    for line in lines {
        assert!(always_asks.lines().any(|one| one == *line), "{always_asks}");
    }
    for options in [&["--release"][..], &[], &["--release", "--check-leaks"]] {
        assert_eq!(run(options), always_asks, "{options:?}");
    }
}

/// The same for `push`, which also needs a buffer that ends where the list ends (#713). The runtime
/// can add an element to a buffer that has a second owner, and then the next push has to ask again.
/// The length after a push does not come from the runtime, so the last lines look at the index.
#[test]
fn a_loop_that_pushes_writes_the_same_as_one_that_always_asks() {
    let source = r##"import std.concurrent;
import std.io;
import std.panic;
import std.string;
import std.vec;

fn show(name: String, v: Vec[Int]) -> () effects { io } capabilities { io } {
    let mut out = f"{name} {v.len}:";
    for x in v { out = f"{out} {x}"; };
    println_str(out);
}
fn sum(v: Vec[Int]) -> Int { let mut n = 0; for x in v { n = n * 31 % 1000003 + x; }; n }

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Noisy { id: Int }
impl Drop[Noisy] {
    fn drop(self: Noisy) -> () effects { io } capabilities { io } { print_str(f"-{self.id} "); }
}
struct Nothing { }

/// The loop starts with a list that has another owner, and can have no turn.
fn before(v: Vec[Int], limit: Int) -> Vec[Int] {
    let mut list = v;
    for i in 0..limit { list = list.push(100 + i); };
    list
}
/// A snapshot in turn `at`, before or behind the push. It gets elements of its own later.
fn during(limit: Int, at: Int, is_first: Bool) -> Vec[Vec[Int]] {
    let mut v: Vec[Int] = [];
    let mut kept: Vec[Int] = [];
    for i in 0..limit {
        if is_first && i == at { kept = v; };
        v = v.push(i);
        if !is_first && i == at { kept = v; };
        if i > at + 1 { kept = kept.push(-i); };
    };
    [kept, v]
}
/// Each turn leaves a snapshot, and every list gets one more element at the end.
fn all_kept(limit: Int) -> Vec[Vec[Int]] {
    let mut v: Vec[Int] = [];
    let mut all: Vec[Vec[Int]] = [];
    for i in 0..limit { v = v.push(i); all = all.push(v); };
    let mut longer: Vec[Vec[Int]] = [];
    for one in all { longer = longer.push(one.push(1000 + one.len)); };
    longer.push(v)
}
/// Each snapshot gets its element before the list gets the next one, in the same free slot.
fn rivals(step: Int) -> Vec[Vec[Int]] {
    let mut v: Vec[Int] = [];
    let mut all: Vec[Vec[Int]] = [];
    for i in 0..12 {
        v = v.push(i);
        if i % step == 0 { let mut other = v; other = other.push(100 + i); all = all.push(other); };
    };
    all.push(v)
}
/// Writes and pushes in the same turn, with a snapshot between them.
fn mixed(at: Int) -> Vec[Vec[Int]] {
    let mut v = [1, 2, 3];
    let mut kept: Vec[Int] = [];
    for i in 0..12 {
        v[i % v.len] = v[i % v.len] + 10;
        if i == at { kept = v; };
        v = v.push(i);
        v[i % 3] += 100;
        if i == at + 2 { v = kept; };
    };
    [kept, v]
}
/// The list loses elements at both ends between two pushes, with and without another owner.
fn both_ends(is_shared: Bool) -> Vec[Vec[Int]] {
    let mut v: Vec[Int] = [];
    let mut kept: Vec[Vec[Int]] = [];
    for i in 0..40 {
        v = v.push(i);
        if i % 3 == 2 { v = vec.pop(v); };
        if i % 4 == 3 { v = vec.remove_at(v, 0); };
        if i % 9 == 8 { v = vec.slice(v, 1, v.len); };
        if is_shared && i % 10 == 5 { kept = kept.push(v); };
        if i == 30 { v = vec.clear(v); };
        if i == 35 { v = vec.shrink_to_fit(vec.reserve(v, 50)); };
    };
    kept.push(v)
}
/// The buffer grows a few times above 16 KB, and a snapshot holds the old one.
fn large(at: Int) -> Int {
    let mut v: Vec[Int] = vec.reserve(vec.new_vec(), 10);
    let mut kept: Vec[Int] = [];
    for i in 0..9000 { if i == at { kept = v; }; v = v.push(i * 7); };
    let more = kept.push(-1);
    sum(v) + sum(kept) + sum(more) + v.len + kept.len
}
/// `break`, `continue`, `return` and `?` between two pushes.
fn leaves(at: Int, how: Int) -> Result[Vec[Int], Vec[Int]] {
    let mut v: Vec[Int] = [];
    let mut i = 0;
    while i < 6 {
        v = v.push(i);
        i += 1;
        if i == at && how == 0 { break; };
        if i == at && how == 1 { continue; };
        if i == at && how == 2 { return Ok(v); };
        if i == at && how == 3 { let _n: Int = Err(v.push(77))?; };
        v = v.push(-i);
    };
    Ok(v)
}
fn add(v: RefMut[Vec[Int]], x: Int) -> Vec[Int] { *v = (*v).push(x); *v }
/// Closures, references, tasks and a lock get the list between two pushes.
fn shared() -> Vec[Vec[Int]] effects { concurrency } capabilities { concurrency } {
    let mut v: Vec[Int] = [];
    let mut all: Vec[Vec[Int]] = [];
    for i in 0..4 {
        v = v.push(i);
        let get = || -> Vec[Int] { v };
        v = v.push(10 + i);
        let seen = add(&mut v, 20 + i);
        v = v.push(30 + i);
        let own = v;
        let Ok(work) = try_spawn(|| -> Vec[Int] { let mut mine = own; for k in 0..3 { mine = mine.push(k); }; mine }) else { return all; };
        v = v.push(40 + i);
        let Ok(given) = try_new_mutex(v) else { return all; };
        match lock(given) { Ok(guard) => { let mut mine = guard; mine.value = mine.value.push(50 + i); }, Err(_) => () };
        v = v.push(60 + i);
        all = all.push(get()).push(seen).push(own);
        all = all.push(match join_value(work) { Ok(list) => list, Err(_) => [] });
        all = all.push(match lock(given) { Ok(guard) => guard.value, Err(_) => [] });
    };
    all.push(v)
}
/// Elements that own something.
fn texts(limit: Int, at: Int) -> String {
    let mut v: Vec[String] = [];
    let mut kept: Vec[String] = [];
    for i in 0..limit { if i == at { kept = v; }; v = v.push(f"t{i}"); if i % 5 == 4 { v = vec.pop(v); }; };
    f"{string.join(v, ",")} | {string.join(kept.push("end"), ",")}"
}
/// A `drop` method for each element that goes away, also of a push into free room.
fn noisy(limit: Int) -> Int effects { io } capabilities { io } {
    let mut v: Vec[Noisy] = [];
    for i in 0..limit { v = vec.push(v, Noisy { id: i }); if i % 4 == 3 { v = vec.pop(v); }; };
    v.len
}
fn functions(limit: Int) -> Int {
    let mut v: Vec[Fn() -> Int] = [];
    for i in 0..limit { let before = v; v = v.push(|| -> Int { i + before.len }); };
    let mut n = 0;
    for f in v { n = n * 10 + f(); };
    n
}
fn empty(limit: Int) -> Int {
    let mut v: Vec[Nothing] = [];
    let mut kept: Vec[Nothing] = [];
    for i in 0..limit { v = v.push(Nothing { }); if i == 2 { kept = v; }; };
    v.len * 100 + kept.push(Nothing { }).len
}
/// A panic after `at` pushes. The list goes away, and the snapshot stays.
fn panics(at: Int) -> Int {
    let start = [f"a{at}", "b"];
    let wrong = start.len;
    let result = panic.catch(|| -> Int {
        let mut v = start;
        for i in 0..6 { v = v.push(f"{v[if i == at { wrong + at } else { i % wrong }]}{i}"); };
        v.len
    });
    let done = match result { Ok(n) => n, Err(_) => 500 };
    done + start.len + start[0].len()
}
/// Known lengths: a wrong index still panics, with the number of elements in it.
fn index(length: Int, at: Int) -> Int {
    let result = panic.catch(|| -> Int {
        let mut v: Vec[Int] = [];
        for i in 0..length { v = v.push(i + 5); };
        v[at] += 1;
        v[at]
    });
    match result { Ok(n) => n, Err(_) => -1 }
}

fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let kept = [1, 2, 3];
    for limit in [0, 1, 2, 7] { show(f"before {limit}", before(kept, limit)); };
    show("empty", before([], 0));
    show("kept", kept.push(4));
    for at in 0..7 {
        for v in during(10, at, true) { show(f"first {at}", v); };
        for v in during(10, at, false) { show(f"later {at}", v); };
    };
    for v in all_kept(9) { show("all", v); };
    for step in [1, 3] { for v in rivals(step) { show(f"rivals {step}", v); }; };
    for at in [0, 4, 9, 20] { for v in mixed(at) { show(f"mixed {at}", v); }; };
    for v in both_ends(false) { show("ends", v); };
    for v in both_ends(true) { show("shared ends", v); };
    for at in [0, 10, 2048, 5000, 9001] { println_str(f"large {at} {large(at)}"); };
    for how in 0..4 {
        for at in [1, 4, 9] {
            match leaves(at, how) { Ok(v) => show(f"ok {how} {at}", v), Err(v) => show(f"error {how} {at}", v) };
        };
    };
    for v in shared() { show("shared", v); };
    for at in [0, 3, 7, 30] { println_str(texts(17, at)); };
    for limit in [0, 1, 4, 11] { println_str(f"noisy {noisy(limit)}"); };
    println_str(f"functions {functions(6)} empty {empty(0)} {empty(9)}");
    for at in 0..7 { println_str(f"panic {at} {panics(at)}"); };
    for at in [0, 8, 9, 10] { println_str(f"index {at} {index(9, at)} {index(0, at)}"); };
    0
}
"##;
    let lines = [
        "before 2 5: 1 2 3 100 101",
        "kept 4: 1 2 3 4",
        "first 4 8: 0 1 2 3 -6 -7 -8 -9",
        "later 4 9: 0 1 2 3 4 -6 -7 -8 -9",
        "all 4: 0 1 2 1003",
        "rivals 3 5: 0 1 2 3 103",
        "t0,t1,t2,t3,t5,t6,t7,t8,t10,t11,t12,t13,t15,t16 | t0,t1,t2,end",
        "-3 -7 -0 -1 -2 -4 -5 -6 -8 -9 -10 noisy 9",
        "panic 3 504",
        "index 8 14 -1",
        "index 9 -1 -1",
    ];
    assert_same_as_one_that_always_asks(source, &lines);
}
