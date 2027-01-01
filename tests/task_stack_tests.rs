//! A task on a thread with a stack of a given size (#665). See "Running out of stack" in
//! `docs/reference/memory.md`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::tempdir;

#[cfg(unix)]
#[path = "support/memory.rs"]
mod memory;
mod support;

const STACK_OVERFLOW: i32 = 70;
const OVERFLOW_MESSAGE: &str =
    "Liyana runtime: stack overflow: the program has too many nested calls\n";
const LEVELS: i64 = 200_000;

/// The sum after the call uses each parameter, so the call is not in tail position and LLVM
/// cannot make a loop of it. The parameters need more than 48 bytes on the stack for each call,
/// so 200,000 levels do not fit into the 8 MiB of a normal task.
const WALK: &str = r"
fn walk(n: Int, a: Int, b: Int, c: Int, d: Int, e: Int, f: Int) -> Int {
    if n == 0 { return a + b + c + d + e + f; };
    let below = walk(n - 1, b + n, c, d + 1, e, f + n % 7, a);
    (below ^ (a + b * 3)) % 1000003 + (c ^ d) % 1009 + (e ^ f) % 13
}
";

/// `walk` in Rust, with a list instead of nested calls.
fn walk(levels: i64) -> i64 {
    let mut calls = Vec::new();
    let mut call = [1, 2, 3, 4, 5, 6];
    for n in (1..=levels).rev() {
        calls.push(call);
        let [a, b, c, d, e, f] = call;
        call = [b + n, c, d + 1, e, f + n % 7, a];
    }
    let end = call.iter().sum();
    let above = |below: i64, [a, b, c, d, e, f]: [i64; 6]| {
        (below ^ (a + b * 3)) % 1_000_003 + (c ^ d) % 1009 + (e ^ f) % 13
    };
    calls.into_iter().rev().fold(end, above)
}

fn source(functions: &str, body: &str) -> String {
    format!(
        "module main;
import std.concurrent;
import std.io;
import std.string;
import std.traits;
import std.vec;
{functions}
fn main() -> Int effects {{ io, panic, concurrency }} capabilities {{ io, concurrency }} {{
{body}
    0
}}
"
    )
}

fn text_of(output: &Output) -> String {
    [&output.stdout, &output.stderr]
        .map(|bytes| String::from_utf8_lossy(bytes))
        .concat()
}

fn build(folder: &Path, source: &str, flags: &[&str], env: &[(&str, &str)]) -> PathBuf {
    let file = folder.join("main.liy");
    let program = folder.join("program");
    std::fs::write(&file, source).expect("write source");
    let output = Command::new(support::liyana())
        .arg("build")
        .arg(&file)
        .args(flags)
        .arg("-o")
        .arg(&program)
        .envs(env.iter().copied())
        .output()
        .expect("run liyana build");
    assert!(output.status.success(), "{}", text_of(&output));
    program
}

fn run(source: &str, flags: &[&str], env: &[(&str, &str)]) -> Output {
    let folder = tempdir().expect("tempdir");
    let program = build(folder.path(), source, flags, env);
    Command::new(program).output().expect("run program")
}

fn assert_ends(output: &Output, code: i32, stdout: &str, stderr: &str) {
    assert_eq!(String::from_utf8_lossy(&output.stderr), stderr);
    assert_eq!(String::from_utf8_lossy(&output.stdout), stdout);
    assert_eq!(output.status.code(), Some(code));
}

/// Prints the result of `walk`.
fn walk_in_a_task(start: &str, levels: i64) -> String {
    let body = format!(
        r#"    println_str("start");
    let Ok(task) = concurrent.{start}|| -> Int {{ walk({levels}, 1, 2, 3, 4, 5, 6) }}) else {{ return 9; }};
    match concurrent.join(task) {{ Ok(sum) => print_int(sum), Err(_) => println_str("no result") }}"#
    );
    source(WALK, &body)
}

const NORMAL: &str = "try_spawn(";
const LARGE: &str = "try_spawn_with_stack(268435456, ";

#[test]
fn a_deep_recursion_works_in_a_task_with_a_large_stack() {
    let result = format!("start\n{}\n", walk(LEVELS));
    for flags in [&[][..], &["--release"]] {
        let output = run(&walk_in_a_task(NORMAL, LEVELS), flags, &[]);
        assert_ends(&output, STACK_OVERFLOW, "start\n", OVERFLOW_MESSAGE);
        let output = run(&walk_in_a_task(LARGE, LEVELS), flags, &[]);
        assert_ends(&output, 0, &result, "");
    }
}

/// ThreadSanitizer has a list of the open calls of a thread, with room for 65,536.
#[test]
fn a_deep_recursion_works_with_a_sanitizer() {
    let result = format!("start\n{}\n", walk(LEVELS));
    for sanitizer in ["LIYANA_ASAN", "LIYANA_TSAN"] {
        let output = run(&walk_in_a_task(LARGE, LEVELS), &[], &[(sanitizer, "1")]);
        assert_ends(&output, 0, &result, "");
    }
}

/// The main thread and a panic below 65,536 calls: the list has the right calls afterwards.
#[test]
fn thread_sanitizer_reports_a_race_after_a_deep_panic() {
    let functions = r#"
extern "C" fn touch() -> () effects {};

fn fall(n: Int) -> Int effects { panic } {
    if n == 0 { panic("deep"); };
    1 + fall(n - 1) * (n % 5) % 1000
}
fn racy() -> () { unsafe { touch() } }
"#;
    let body = r#"    let caught = panic.catch(|| -> Int { fall(200000) });
    println_str(match caught { Ok(_) => "no panic", Err(_) => "caught" });
    let Ok(task) = concurrent.try_spawn(|| -> () { racy() }) else { return 9; };
    racy();
    let _done = concurrent.join(task);"#;
    let source =
        source(functions, body).replace("import std.io;", "import std.io;\nimport std.panic;");
    let folder = tempdir().expect("tempdir");
    let path = |name: &str| folder.path().join(name);
    let manifest = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n\n\
                    [native]\nobjects = [\"touch.o\"]\n";
    std::fs::create_dir(path("src")).expect("create folder");
    std::fs::write(path("liyana.toml"), manifest).expect("write manifest");
    std::fs::write(path("src/main.liy"), source).expect("write source");
    let code = "int shared;\nvoid touch(void) { shared++; }\n";
    std::fs::write(path("touch.c"), code).expect("write C");
    let run = |command: &mut Command| {
        let output = command.current_dir(folder.path()).output().expect("run");
        assert!(output.status.success(), "{}", text_of(&output));
    };
    run(Command::new("clang").args(["-g", "-fsanitize=thread", "-c", "touch.c"]));
    let build = ["build", ".", "-o", "program"];
    run(Command::new(support::liyana())
        .args(build)
        .env("LIYANA_TSAN", "1"));
    let program = path("program");
    let output = Command::new(program)
        .env("LIYANA_BACKTRACE", "0")
        .output()
        .expect("run program");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "caught\n");
    let report = String::from_utf8_lossy(&output.stderr);
    assert_eq!(report.matches("data race").count(), 2, "{report}");
    assert!(report.contains("racy"), "{report}");
    assert!(!report.contains("fall"), "{report}");
}

#[test]
fn an_overflow_of_a_stack_with_a_size_ends_the_program_with_the_message() {
    for start in [
        "try_spawn_with_stack(1, ",
        "try_spawn_with_stack(1000000, ",
        LARGE,
    ] {
        for flags in [&[][..], &["--release"]] {
            let output = run(&walk_in_a_task(start, 100_000_000), flags, &[]);
            assert_ends(&output, STACK_OVERFLOW, "start\n", OVERFLOW_MESSAGE);
        }
    }
}

/// Each level needs less than 200 bytes, so a stack with the half of its size would be too small.
#[test]
fn a_task_has_the_stack_that_it_asks_for() {
    let functions = r"
fn deep(n: Int) -> Int { if n == 0 { 0 } else { 1 + deep(n - 1) * (n % 5) % 1000 } }
";
    let body = r"    for size in [16777216, 33554432, 67108864] {
        let Ok(task) = concurrent.try_spawn_with_stack(size, || -> Int { deep(size / 200) }) else { return 9; };
        if concurrent.join(task).is_err() { return 8; };
    };";
    let source = source(functions, body);
    assert_ends(&run(&source, &[], &[]), 0, "", "");
}

#[test]
fn a_size_that_cannot_work_is_an_error() {
    let functions = r#"
trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}
struct Note { text: String }
impl Drop[Note] {
    fn drop(self: Note) -> () effects { io } capabilities { io } { println_str(f"end of {self.text}"); }
}

fn start(size: Int, name: String) -> String effects { io, concurrency } capabilities { io, concurrency } {
    let note = Note { text: name };
    match concurrent.try_spawn_with_stack(size, || -> Int { note.text.len() }) {
        Ok(task) => f"length {concurrent.join(task).unwrap_or(-1)}",
        Err(InvalidInput) => "invalid",
        Err(Io) => "refused",
        Err(_) => "another error",
    }
}
"#;
    let body = r#"    for size in [0, -1, -9223372036854775807 - 1, 9223372036854775807, 4611686018427387904, 1152921504606846976, 1, 65536, 65537, 300001] {
        println_str(f"{size}: {start(size, "note")}");
    };"#;
    let source = source(functions, body);
    let mut wanted = String::new();
    for (size, answer) in [
        ("0", "invalid"),
        ("-1", "invalid"),
        ("-9223372036854775808", "invalid"),
        ("9223372036854775807", "refused"),
        ("4611686018427387904", "refused"),
        ("1152921504606846976", "refused"),
        ("1", "length 4"),
        ("65536", "length 4"),
        ("65537", "length 4"),
        ("300001", "length 4"),
    ] {
        wanted += &format!("end of note\n{size}: {answer}\n");
    }
    for check in ["LIYANA_CHECK_LEAKS", "LIYANA_ASAN", "LIYANA_TSAN"] {
        let output = run(&source, &[], &[(check, "1")]);
        assert_ends(&output, 0, &wanted, "");
    }
}

/// The smallest stack has room for what a small task does, also with a sanitizer.
#[test]
fn the_smallest_stack_has_room_for_a_panic_and_for_texts() {
    let body = r#"    let Ok(task) = concurrent.try_spawn_with_stack(1, || -> Int {
        println_str(f"{1.5} {"text".to_upper()} {[1, 2, 3].debug()}");
        panic("from a small stack")
    }) else { return 9; };
    println_str(match concurrent.join(task) { Err(Panic) => "panic", _ => "no panic" });"#;
    let source = source("", body);
    for env in [&[][..], &[("LIYANA_ASAN", "1")], &[("LIYANA_TSAN", "1")]] {
        for flags in [&[][..], &["--debug-info"]] {
            let output = run(&source, flags, env);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("from a small stack"), "{stderr}");
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert_eq!(stdout, "1.5 TEXT [1, 2, 3]\npanic\n", "{stderr}");
            assert_eq!(output.status.code(), Some(0), "{stderr}");
        }
    }
}

/// Each task uses more than 16 MiB of its stack, so all of them together would need 4 GB.
#[cfg(unix)]
#[test]
fn the_memory_of_a_stack_goes_back_to_the_system() {
    let body = r#"    let mut sum = 0;
    for _ in 0..256 {
        let Ok(task) = concurrent.try_spawn_with_stack(1073741824, || -> Int { walk(400000, 1, 2, 3, 4, 5, 6) }) else { return 9; };
        sum = sum + concurrent.join(task).unwrap_or(0) % 2;
    };
    let _ = sum;"#;
    let folder = tempdir().expect("tempdir");
    let program = build(folder.path(), &source(WALK, body), &["--release"], &[]);
    let memory = memory::peak_memory(&program);
    assert!(memory > 16 << 20, "{memory} bytes: the tasks used less");
    assert!(memory < 256 << 20, "{memory} bytes");
}

/// Such a task ends, panics and is cancelled as each other one. A cancelled task that did not
/// start yet does not run, so the program waits until it does.
#[test]
fn a_task_with_a_large_stack_is_a_normal_task() {
    let functions = r#"
trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}
struct Note { text: String }
impl Drop[Note] {
    fn drop(self: Note) -> () effects { io } capabilities { io } { println_str(f"end of {self.text}"); }
}

fn started(name: String, panics: Bool) -> Task[Note] effects { io, panic, concurrency } capabilities { io, concurrency } {
    let note = Note { text: f"{name}, captured" };
    let Ok(task) = concurrent.try_spawn_with_stack(268435456, || -> Note {
        if panics { panic("stop"); };
        Note { text: f"result with {note.text.len()}" }
    }) else { panic("no thread") };
    task
}
"#;
    let body = r#"    match concurrent.join(started("first", false)) { Ok(note) => println_str(note.text), Err(_) => () };
    println_str(match concurrent.join(started("second", true)) { Err(Panic) => "panic", _ => "no panic" });
    let Ok((tx, rx)) = concurrent.try_channel::[Int]() else { return 9; };
    let Ok((runs, started)) = concurrent.try_channel::[Bool]() else { return 9; };
    let Ok(waiting) = concurrent.try_spawn_with_stack(100000000, || -> Int {
        let _ = concurrent.send(runs, true);
        concurrent.recv(rx).unwrap_or(-1)
    }) else { return 9; };
    if concurrent.recv(started).is_err() { return 8; };
    let same = waiting;
    print_int(match concurrent.cancel_task(waiting) { Ok(true) => 1, _ => 2 });
    print_int(match concurrent.send(tx, 5) { Ok(_) => 1, Err(_) => 2 });
    println_str(match concurrent.join(same) { Err(Cancelled) => "no result", Err(_) => "another error", Ok(_) => "a result" });"#;
    let source = source(functions, body);
    let wanted = "end of first, captured\nresult with 15\nend of result with 15\n\
                  end of second, captured\npanic\n1\n1\nno result\n";
    for check in ["LIYANA_CHECK_LEAKS", "LIYANA_ASAN", "LIYANA_TSAN"] {
        let output = run(&source, &[], &[(check, "1")]);
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            wanted,
            "{check}: {output:?}"
        );
        assert_eq!(output.status.code(), Some(0), "{check}: {output:?}");
    }
}

/// WebAssembly has one stack, and its size is fixed when the program is built.
#[test]
fn a_program_for_webassembly_gets_an_error() {
    let folder = tempdir().expect("tempdir");
    let file = folder.path().join("main.liy");
    std::fs::write(&file, walk_in_a_task(LARGE, 10)).expect("write source");
    let program = folder.path().join("main.wasm");
    let output = Command::new(support::liyana())
        .args(["build", "--target", "wasm32", "-o"])
        .args([&program, &file])
        .output()
        .expect("run liyana build");
    let text = text_of(&output);
    if text.contains("wasm32-unknown-unknown") {
        eprintln!("no toolchain for WebAssembly: {text}");
        return;
    }
    assert!(output.status.success(), "{text}");
    let bytes = std::fs::read(&program).expect("read program");
    let has = |name: &str| {
        bytes
            .windows(name.len())
            .any(|part| part == name.as_bytes())
    };
    assert!(has("aic_rt_box_release"), "the closure ends");
    assert!(!has("aic_rt_conc_spawn_fn"), "the host starts no thread");
}
