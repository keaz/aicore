//! A program that gets no memory, or no more stack, ends with a message
//! (MEM-T15, step 3.14). See "Running out of memory" in `docs/reference/memory.md`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use tempfile::tempdir;

mod support;

const STACK_OVERFLOW: i32 = 70;
const OUT_OF_MEMORY: i32 = 71;

fn build(source: &Path, flags: &[&str], env: &[(&str, &str)]) -> PathBuf {
    let binary = source.with_extension("bin");
    let output = Command::new(support::liyana())
        .arg("build")
        .arg(source)
        .args(flags)
        .arg("-o")
        .arg(&binary)
        .envs(env.iter().copied())
        .output()
        .expect("run liyana build");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    binary
}

/// A program that hangs fails the test.
fn run(binary: &Path, env: &[(&str, &str)]) -> Output {
    let mut child = Command::new(binary)
        .envs(env.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run program");
    let deadline = Instant::now() + Duration::from_secs(120);
    while child.try_wait().expect("poll program").is_none() {
        if Instant::now() > deadline {
            child.kill().expect("stop program");
            child.wait().expect("wait for program");
            panic!("the program hangs with {env:?}");
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    child.wait_with_output().expect("program output")
}

fn run_source(source: &str, flags: &[&str]) -> Output {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write source");
    run(&build(&file, flags, &[]), &[])
}

fn assert_ends(output: &Output, code: i32, stdout: &str, message: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), stdout);
    assert_eq!(stderr, message);
}

/// Lets each allocation of the program fail in turn. The program must end with
/// the message each time, after a part of its output that is correct. A request
/// of `try_reserve` is different: the program goes on, and says so with
/// `no memory` when it gets the error.
fn assert_no_allocation_fails_silently(name: &str, source: &str) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write source");
    let binary = build(&file, &[], &[("LIYANA_CHECK_LEAKS", "1")]);
    let whole = run(&binary, &[]);
    assert_eq!(whole.status.code(), Some(0), "{name}: {whole:?}");
    let whole = String::from_utf8_lossy(&whole.stdout);
    for number in 1.. {
        let output = run(
            &binary,
            &[("LIYANA_TEST_FAIL_ALLOCATION", &number.to_string())],
        );
        let place = format!("{name}, allocation {number}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let note = format!("Liyana runtime: allocation {number} fails for a test\n");
        let Some(message) = stderr.strip_prefix(&note) else {
            assert_eq!(output.status.code(), Some(0), "{place}: {stderr}");
            assert_eq!(stdout, whole, "{place}");
            assert!(number > 10, "{name} has only {number} allocations");
            return;
        };
        if output.status.code() == Some(0) {
            assert_eq!(message, "", "{place}");
            assert!(
                stdout == whole
                    || stdout.contains("no memory")
                    || stdout.contains("not enough memory"),
                "{place}: {stdout}"
            );
            continue;
        }
        assert_eq!(
            output.status.code(),
            Some(OUT_OF_MEMORY),
            "{place}: {stderr}"
        );
        assert!(
            message.starts_with("Liyana runtime: out of memory: cannot allocate ")
                && message.ends_with(" bytes\n")
                && message.lines().count() == 1,
            "{place}: {stderr}"
        );
        assert!(whole.starts_with(&*stdout), "{place}: {stdout}");
    }
}

#[test]
fn no_allocation_of_a_value_fails_silently() {
    assert_no_allocation_fails_silently(
        "values",
        r#"
import std.box;
import std.io;
import std.map;
import std.string;
import std.traits;
import std.vec;

trait Speak { fn speak(self: Self) -> String; }
struct Dog { name: String }
impl Speak[Dog] { fn speak(self: Dog) -> String { f"{self.name}!" } }

struct Tree { name: String, kids: Vec[Tree], twin: Option[Box[Tree]] }

fn tree(depth: Int) -> Tree {
    let twin = if depth > 0 { Some(box.new_box(tree(depth - 1))) } else { None };
    let mut kids: Vec[Tree] = [];
    if depth > 1 { kids = [tree(0), tree(depth - 2)]; };
    Tree { name: f"tree {depth}", kids: kids, twin: twin }
}

fn room_for(v: Vec[String], count: Int) -> String {
    match vec.try_reserve(v, count) {
        Ok(items) => vec.push(items, "last").debug(),
        Err(_) => "no memory",
    }
}

/// Nobody else has the list, so its buffer can get another size.
fn room_for_own(count: Int) -> String {
    let mut v: Vec[String] = [];
    for i in 0..4 { v = vec.push(v, f"own {i}"); };
    room_for(vec.reserve(v, 1), count)
}

fn main() -> Int effects { io } capabilities { io } {
    let mut names: Vec[String] = [];
    for i in 0..9 { names = vec.push(names, f"name {i}"); };
    names = vec.insert(names, 2, "second");
    let other = vec.reverse(vec.append(vec.slice(names, 1, 4), names));
    println_str(string.join(other, ","));
    println_str(room_for(names, 6));
    println_str(room_for(names, 7).to_upper());
    println_str(room_for_own(5));
    println_str(string.split("a b c", " ").debug());

    let mut jobs: Map[(Int, String), Fn(Int) -> Int] = map.new_map();
    for i in 0..10 { jobs = map.insert(jobs, (i, f"job {i}"), |x: Int| -> Int { x + vec.vec_len(names) + i }); };
    match map.get(jobs, (7, "job 7")) { Some(job) => print_int(job(100)), None => print_int(0) };

    let mut text = names[0];
    for name in names { text = text + name + "-"; text += name; text = f"{text}/{name}"; };
    println_str(f"{names[0]} {text}");

    let speaker: dyn Speak = Dog { name: f"rex {vec.vec_len(names)}" };
    println_str(speaker.speak());
    let big = tree(4);
    let mut second = tree(4);
    println_str((big.kids.len(), second.name, big.name == second.name).debug());
    second.name = "changed";
    println_str(second.name);
    0
}
"#,
    );
}

#[test]
fn no_allocation_of_a_task_or_a_future_fails_silently() {
    assert_no_allocation_fails_silently(
        "tasks",
        r#"
import std.concurrent;
import std.io;
import std.traits;
import std.vec;

async fn text(n: Int) -> String { f"text {n}" }

async fn both(n: Int) -> String {
    let first = await text(n);
    let second = await text(n + 1);
    f"{first} {second}"
}

fn numbers(name: String, count: Int) -> Vec[String] {
    let mut out: Vec[String] = [];
    for i in 0..count { out = vec.push(out, f"{name} {i}"); };
    out
}

async fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    println_str(await both(1));
    let name = f"task {vec.vec_len([1, 2])}";
    let task = concurrent.spawn(|| -> Vec[String] { numbers(name, 6) });
    match concurrent.join_value(task) {
        Ok(items) => println_str(items.debug()),
        Err(_) => println_str("no result"),
    };
    0
}
"#,
    );
}

#[test]
fn no_allocation_of_an_example_fails_silently() {
    for name in [
        "core/try_reserve.liy",
        "data/config_json.liy",
        "data/json_derive.liy",
        "data/map_headers.liy",
        "data/regex_capture_groups.liy",
        "io/atomic_counter_vs_mutex.liy",
        "io/structured_concurrency.liy",
    ] {
        let file = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(name);
        let source = std::fs::read_to_string(&file).expect("read example");
        assert_no_allocation_fails_silently(name, &source);
    }
}

/// What the program printed before is not lost, and the message has the size.
#[test]
fn a_size_that_no_memory_has_ends_the_program_with_a_message() {
    let source = |statement: &str| {
        format!(
            "import std.io;\nimport std.vec;\n\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n    println_str(\"start\");\n    let v: Vec[Int] = {statement};\n    print_int(vec.vec_len(v));\n    0\n}}\n"
        )
    };
    for (statement, size) in [
        (
            "vec.reserve([1], 4999999999999999)",
            "40000000000000000 bytes",
        ),
        // This buffer could grow in place.
        (
            "vec.reserve(vec.range(0, 4096), 4999999999999999)",
            "40000000000032760 bytes",
        ),
        (
            "vec.new_vec_with_capacity(9223372036854775807)",
            "9223372036854775807 times 8 bytes",
        ),
    ] {
        assert_ends(
            &run_source(&source(statement), &[]),
            OUT_OF_MEMORY,
            "start\n",
            &format!("Liyana runtime: out of memory: cannot allocate {size}\n"),
        );
    }
}

#[test]
fn try_reserve_returns_an_error_for_a_size_that_cannot_work() {
    let output = run_source(
        r#"
import std.io;
import std.traits;
import std.vec;

fn try_room(v: Vec[String], count: Int) -> String {
    match vec.try_reserve(v, count) {
        Ok(items) => f"{vec.vec_cap(items) >= vec.vec_len(items) + count} {items.debug()}",
        Err(TooLarge) => "too large",
        Err(OutOfMemory) => "no memory",
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let v = ["a", f"b{1}"];
    println_str(try_room(v, 100));
    println_str(try_room(v, 0));
    println_str(try_room(v, -7));
    println_str(try_room(v, 1099511627774));
    println_str(try_room(v, 9223372036854775807));
    println_str(v.debug());
    0
}
"#,
        &[],
    );
    assert_ends(
        &output,
        0,
        "true [\"a\", \"b1\"]\ntrue [\"a\", \"b1\"]\ntrue [\"a\", \"b1\"]\ntoo large\ntoo large\n[\"a\", \"b1\"]\n",
        "",
    );
}

const OVERFLOW_MESSAGE: &str =
    "Liyana runtime: stack overflow: the program has too many nested calls\n";

#[test]
fn a_recursion_that_is_too_deep_ends_the_program_with_a_message() {
    let source = r#"
import std.concurrent;
import std.io;
import std.vec;

fn depth_of(n: Int, seen: Vec[Int]) -> Int {
    if n == 0 { return vec.vec_len(seen); };
    let below = depth_of(n - 1, vec.push(seen, n % 7));
    below + n % 3
}

fn deep(n: Int) -> Int { if n == 0 { 0 } else { 1 + deep(n - 1) * (n % 5) % 1000 } }

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    println_str("start");
    START
    0
}
"#;
    for (start, name) in [
        ("print_int(deep(100000000));", "main thread"),
        (
            "print_int(match concurrent.join_value(concurrent.spawn(|| -> Int { deep(100000000) })) { Ok(n) => n, Err(_) => -1 });",
            "task",
        ),
    ] {
        for flags in [&[][..], &["--release"]] {
            let output = run_source(&source.replace("START", start), flags);
            assert_eq!(output.status.code(), Some(STACK_OVERFLOW), "{name}: {output:?}");
            assert_ends(&output, STACK_OVERFLOW, "start\n", OVERFLOW_MESSAGE);
        }
    }
    // A recursion of this depth has room on both stacks.
    let both = "print_int(deep(20000)); print_int(match concurrent.join_value(concurrent.spawn(|| -> Int { deep(20000) })) { Ok(n) => n, Err(_) => -1 });";
    let output = run_source(&source.replace("START", both), &[]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(lines.len(), 3, "{stdout}");
    assert_eq!(lines[1], lines[2]);
}

#[test]
fn room_before_a_loop_fails_before_the_first_turn() {
    // The report on the ownership says that `reserve` belongs before such a loop. It then
    // also fails there: none of the output of the loop is written, and no memory is asked
    // for when the loop has no turn.
    let program = |room: &str, count: &str| {
        format!(
            "module main;
import std.io;
import std.vec;

fn fill(n: Int) -> Vec[Int] effects {{ io }} capabilities {{ io }} {{
    let mut v: Vec[Int] = [];
    {room}
    for i in 0..n {{
        if i % 4 == 0 {{ print_int(i); }}
        v = vec.push(v, i);
    }}
    v
}}

fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let v = fill({count});
    print_int(100 + v.len());
    0
}}
"
        )
    };
    let dir = tempdir().expect("tempdir");
    let ends = |room: &str, count: &str, number: &str| {
        let file = dir.path().join("main.liy");
        std::fs::write(&file, program(room, count)).expect("write source");
        let binary = build(&file, &[], &[("LIYANA_CHECK_LEAKS", "1")]);
        let output = run(&binary, &[("LIYANA_TEST_FAIL_ALLOCATION", number)]);
        let text = String::from_utf8_lossy(&output.stdout).replace('\n', " ");
        (output.status.code(), text)
    };
    let room = "v = vec.reserve(v, n);";
    let failed = Some(OUT_OF_MEMORY);
    let text = |text: &str| text.to_string();
    // The first allocation belongs to the runtime.
    assert_eq!(ends("", "9", "3"), (failed, text("0 4 ")));
    assert_eq!(ends(room, "9", "2"), (failed, text("")));
    assert_eq!(ends(room, "9", "3"), (Some(0), text("0 4 8 109 ")));
    for count in ["0", "-5"] {
        assert_eq!(ends(room, count, "2"), (Some(0), text("100 ")));
    }
}

#[test]
fn an_output_allocation_failure_preserves_the_first_map_effect() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("map.liy");
    std::fs::write(
        &source,
        r#"
import std.io;
import std.vec;
fn effect(n: Int) -> Int effects { io } capabilities { io } { print_int(n); n }
fn main() -> Int effects { io } capabilities { io } {
    let input = [1, 2, 3, 4, 5];
    print_int(0);
    let out = vec.map_vec(input, effect);
    print_int(out.len);
    0
}
"#,
    )
    .unwrap();
    let binary = build(&source, &["--release"], &[("LIYANA_CHECK_LEAKS", "1")]);
    // An eager allocation for all five elements would fail after printing
    // 0 but before the mapper has printed 1.
    let mut saw_first = false;
    for n in 1..=16 {
        let output = run(&binary, &[("LIYANA_TEST_FAIL_ALLOCATION", &n.to_string())]);
        if output.status.success() {
            assert_eq!(output.stdout, b"0\n1\n2\n3\n4\n5\n5\n");
            break;
        }
        assert_eq!(output.status.code(), Some(OUT_OF_MEMORY));
        assert_ne!(output.stdout, b"0\n");
        saw_first |= output.stdout == b"0\n1\n";
    }
    assert!(saw_first);
}

#[test]
fn known_size_output_buffers_still_report_allocation_failure() {
    assert_no_allocation_fails_silently(
        "pairs",
        r#"
import std.io;
import std.vec;
fn main() -> Int effects { io } capabilities { io } {
    for n in 1..6 {
        let input = [n, n + 1, n + 2, n + 3, n + 4];
        let entries = vec.enumerate(input);
        let pairs = vec.zip(entries, input);
        print_int(pairs[4].left.value + pairs[4].right);
    };
    0
}
"#,
    );
}
