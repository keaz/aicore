//! Reference-counted heap memory (#470, ADR 0001).
//!
//! Every program runs under `aic run --check-leaks`. That build of the runtime
//! reports blocks that are still live at exit, and stops at a double release,
//! a use of a released block and a write to a released block. A test
//! therefore fails on a leak as well as on a value that is freed too early.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::tempdir;

fn run_with_leak_check(source: &str, args: &[&str], env: &[(&str, &str)]) -> Output {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    std::fs::write(&file, source).expect("write source");
    run_file_with_leak_check(&file, args, env)
}

fn run_file_with_leak_check(file: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_aic"));
    command.arg("run").arg(file).arg("--check-leaks");
    if !args.is_empty() {
        command.arg("--").args(args);
    }
    command
        .env("AIC_LEAK_TRACE", "1")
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

trait Drop[T] { fn drop(self: T) -> () effects { io }; }

struct Noisy { name: String }

impl Drop[Noisy] {
    fn drop(self: Noisy) -> () effects { io } { println_str(f"drop {self.name}"); }
}

fn make(name: String) -> Noisy { Noisy { name: name } }
"#;

fn assert_drop_order(body: &str, expected: &[&str]) {
    assert_clean_output(&format!("{NOISY}{body}"), expected);
}

fn memory_usage(source: &str, iterations: &str) -> (String, u64, u64) {
    let output = run_with_leak_check(source, &[iterations], &[("AIC_LEAK_STATS", "1")]);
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
    fn drop(self: Lease) -> () effects { io } { println_str(f"end lease {self.id}"); }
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
fn check(n: Noisy, fails: Bool) -> Result[Noisy, String] {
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
fn keeper(n: Noisy) -> Fn() -> Int { || -> Int { len(n.name) } }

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

trait Drop[T] { fn drop(self: T) -> () effects { io }; }
struct Lease { id: Int }
impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } { if self.id < 0 { println_str("negative"); } }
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

#[test]
fn closures_keep_their_captures_until_the_last_copy() {
    assert_drop_order(
        r#"
fn greeter(name: String) -> Fn(String) -> String {
    let greeting = f"hello {name}";
    |suffix: String| -> String { f"{greeting}{suffix}" }
}

fn holder() -> Fn() -> Int {
    let held = make("captured");
    let numbers = [1, 2, 3];
    let inner = || -> Int { numbers.len + len(held.name) };
    || -> Int { inner() + 1 }
}

fn apply(f: Fn() -> Int, times: Int) -> Int {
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
trait Animal { fn name(self: Self) -> String; fn part(self: Self) -> Noisy; }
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
async fn leaf(name: String) -> Noisy { let local = make(f"local {name}"); make(name) }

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
    for i in 0..5 { send(tx, Job { id: i, words: [f"job{i}"] }); }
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
    send(tx, sent);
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
fn an_open_channel_is_reported_as_a_leak() {
    let output = run_with_leak_check(
        r#"
import std.concurrent;

fn main() -> Int effects { concurrency } capabilities { concurrency } {
    let (tx, rx): (Sender[String], Receiver[String]) = buffered_channel(2);
    send(tx, "left behind");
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
}

#[test]
fn an_open_handle_is_reported() {
    // The `Arc` has no owner that could close it while it waits in the channel.
    let output = run_with_leak_check(
        r#"
import std.concurrent;

fn main() -> Int effects { concurrency } capabilities { concurrency } {
    let (tx, rx): (Sender[Arc[Int]], Receiver[Arc[Int]]) = buffered_channel(2);
    send(tx, arc_new(5));
    send(tx, arc_new(6));
    0
}
"#,
        &[],
        &[],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr={stderr}");
    let report = stderr
        .lines()
        .find(|line| line.contains("open_handle_detected"))
        .unwrap_or_else(|| panic!("no report in {stderr}"));
    let report: serde_json::Value = serde_json::from_str(report).expect("report json");
    assert_eq!(report["count"], 2);
    assert_eq!(report["handles"]["Arc"], 2);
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

trait Drop[T] { fn drop(self: T) -> () effects { io }; }
impl Drop[Conn] {
    fn drop(self: Conn) -> () effects { io } {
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

#[test]
fn a_refused_http_request_leaves_nothing_behind() {
    assert_clean_output(
        r#"
import std.bytes;
import std.http_server;
import std.io;
import std.net;

fn attempt(listener: Int, addr: String, text: String) -> Int effects { net, concurrency } capabilities { net, concurrency } {
    let client = match tcp_connect(addr, 1000) { Ok(h) => h, Err(_) => 0 };
    let server = match http_server.async_accept(listener, 1000) { Ok(h) => h, Err(_) => 0 };
    let _sent = tcp_send(client, bytes.from_string(text));
    let refused = match http_server.async_read_request(server, 4096, 1000) { Ok(_) => 0, Err(_) => 1 };
    let _client = tcp_close(client);
    let _server = http_server.close(server);
    refused
}

fn main() -> Int effects { io, net, concurrency } capabilities { io, net, concurrency } {
    let listener = match http_server.listen("127.0.0.1:0") { Ok(h) => h, Err(_) => 0 };
    let addr = match tcp_local_addr(listener) { Ok(v) => v, Err(_) => "" };
    let method = attempt(listener, addr, "BREW /pot HTTP/1.1\r\nHost: a\r\n\r\n");
    let length = attempt(listener, addr, "POST / HTTP/1.1\r\nHost: a\r\nContent-Length: x\r\n\r\n");
    let _closed = http_server.close(listener);
    print_int(method * 10 + length);
    0
}
"#,
        &["11"],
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

#[test]
fn vectors_have_no_json_form() {
    // JSON text would have to carry the address of the buffer, which keeps no
    // reference to it.
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    std::fs::write(
        &file,
        r#"
import std.json;
import std.vec;

struct Basket { name: String, items: Vec[String] }

fn main() -> Int {
    let direct = json.encode([1, 2, 3]);
    let nested = json.encode(Basket { name: "a", items: ["b"] });
    0
}
"#,
    )
    .expect("write source");
    let output = Command::new(env!("CARGO_BIN_EXE_aic"))
        .arg("check")
        .arg(&file)
        .output()
        .expect("run aic");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert_eq!(text.matches("error[E1319]").count(), 2, "{text}");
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
