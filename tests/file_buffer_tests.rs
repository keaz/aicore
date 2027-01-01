//! Writes to an open file wait in a buffer (`FileHandle` in `std.fs`): when they reach the
//! file, what happens to them at each end of a program, and who gets a late error.
#![cfg(unix)]

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use tempfile::{tempdir, TempDir};

mod support;

/// The buffer of a file, `AIC_RT_FS_BUFFER_BYTES` in the runtime.
const BUFFER: usize = 8192;

const MANIFEST: &str = r#"[package]
name = "buffers"
version = "0.1.0"
main = "src/main.liy"

[native]
libs = ["room"]
search_paths = ["native"]
"#;

/// Takes the limit for the size of a file away, as if somebody made room on a full disk.
const MAKE_ROOM: &str = r#"#include <stdint.h>
#include <sys/resource.h>
int64_t make_room(int64_t unused) {
    (void)unused;
    struct rlimit limit;
    getrlimit(RLIMIT_FSIZE, &limit);
    limit.rlim_cur = limit.rlim_max;
    return setrlimit(RLIMIT_FSIZE, &limit);
}
"#;

const PROGRAM: &str = r#"module buffers.main;

import std.concurrent;
import std.env;
import std.fs;
import std.io;
import std.option;
import std.panic;
import std.string;
import std.time;

extern "C" fn make_room(unused: Int) -> Int effects { };

fn name_of(e: FsError) -> String {
    match e { InvalidInput => "invalid", Io => "io", _ => "other" }
}
fn done(r: Result[Bool, FsError]) -> String { match r { Ok(_) => "ok", Err(e) => name_of(e) } }
fn size(path: String) -> Int effects { fs } capabilities { fs } {
    match fs.metadata(path) { Ok(found) => found.size, Err(_) => -1 }
}
fn put(file: FileHandle, text: String) -> () effects { fs } {
    let _ = fs.file_write_str(file, text);
}
fn padded(number: Int, width: Int) -> String {
    let digits = f"{number}";
    string.repeat(".", width - string.byte_count(digits)) + digits
}
fn say(text: String) -> () effects { io } capabilities { io } {
    println_str(text);
    io.flush_stdout();
}

fn when(file: FileHandle, path: String) -> () effects { fs, io } capabilities { fs, io } {
    put(file, "one");
    say(f"written {size(path)}");
    say(f"flushed {done(fs.file_flush(file))} {size(path)}");
    put(file, "two");
    let rest = string.repeat("x", 8190);
    put(file, rest);
    say(f"does not fit {size(path)}");
    put(file, "yy");
    say(f"fits {size(path)}");
    put(file, string.repeat("z", 8192));
    say(f"large {size(path)}");
    put(file, "end");
    let flushed = io.flush_stream(WriteFile(file)).is_ok();
    say(f"stream {flushed} {size(path)}");
}

fn deep(n: Int) -> Int { if n == 0 { 0 } else { 1 + deep(n + 1) } }

// Nothing here needs memory, so the stack ends inside of a write.
fn write_deep(a: FileHandle, b: FileHandle, short: String, long: String, skip: Int) -> Int
    effects { fs }
{
    if skip < 1 {
        put(a, short);
        put(b, long);
    };
    1 + write_deep(a, b, short, long, skip - 1)
}

// The first `skip` calls write nothing. Each `more` moves the place where the stack ends.
fn overflow_in_a_write(path: String, length: Int, skip: Int, more: Int) -> Int effects { fs }
    capabilities { fs }
{
    let Ok(a) = fs.open_write(path + ".a") else { return 0; };
    let Ok(b) = fs.open_write(path + ".b") else { return 0; };
    further(a, b, padded(7, length - 1) + "\n", skip, more)
}
fn further(a: FileHandle, b: FileHandle, long: String, skip: Int, more: Int) -> Int
    effects { fs }
{
    if more == 0 {
        write_deep(a, b, "short text\n", long, skip)
    } else {
        1 + further(a, b, long, skip, more - 1)
    }
}

fn end(file: FileHandle, way: String) -> () effects { env, fs, io, panic }
    capabilities { env, fs, io }
{
    put(file, "kept");
    if way == "exit" { env.exit(3); };
    if way == "panic" { panic("stop"); };
    if way == "overflow" { println_int(deep(1)); };
    if way == "kill" {
        say("ready");
        let _ = io.read_line();
    };
    if way == "flush and kill" {
        let _ = fs.file_flush(file);
        put(file, "lost");
        say("ready");
        let _ = io.read_line();
    };
}

fn in_task(path: String, way: String) -> () effects { concurrency, env, fs, io, time }
    capabilities { concurrency, env, fs, io, time }
{
    let Ok(task) = concurrent.try_spawn(|| -> Int {
        let Ok(file) = fs.open_write(path) else { return 1; };
        put(file, "kept");
        if way == "task panic" { panic("stop"); };
        say("ready");
        time.sleep_ms(60000);
        0
    }) else { return (); };
    if way == "task panic" {
        let ended = concurrent.join(task).is_ok();
        say(f"joined {ended} {fs.read_text(path).unwrap_or("")}");
    } else {
        let _ = io.read_line();
        if way == "exit" { env.exit(0); };
    };
}

fn fail(file: FileHandle, path: String, way: String) -> () effects { fs, io } capabilities { fs, io } {
    let mut number = 0;
    let mut result = "ok";
    while result == "ok" && number < 1000 {
        number += 1;
        result = done(fs.file_write_str(file, f"{padded(number, 99)}\n"));
    };
    say(f"write {result}");
    say(f"next write {done(fs.file_write_str(file, "no"))}");
    say(f"flush {done(fs.file_flush(file))}");
    if way == "close" {
        say(f"close {done(fs.file_close(file))}");
        return ();
    };
    say(f"room {unsafe { make_room(0) }}");
    say(f"flush {done(fs.file_flush(file))}");
    say(f"write {done(fs.file_write_str(file, "last\n"))}");
    say(f"close {done(fs.file_close(file))}");
    let mut expected = "";
    for i in 1..number {
        expected = expected + f"{padded(i, 99)}\n";
    };
    say(f"complete {fs.read_text(path).unwrap_or("") == expected + "last\n"}");
}

fn both(path: String) -> () effects { fs, io } capabilities { fs, io } {
    let Ok(a) = fs.open_append(path) else { return (); };
    let Ok(b) = fs.open_append(path) else { return (); };
    for i in 0..1000 {
        put(a, f"a{padded(i, 90)}\n");
        put(b, f"b{padded(i, 70)}\n");
    };
}

fn reading(path: String) -> () effects { fs, io } capabilities { fs, io } {
    let Ok(out) = fs.open_write(path) else { return (); };
    put(out, "one ");
    say(f"read a file for writing {fs.file_read_line(out).is_ok()}");
    put(out, "two\n");
    say(f"close {done(fs.file_close(out))}");
    let Ok(file) = fs.open_read(path) else { return (); };
    say(f"write to a file for reading {done(fs.file_write_str(file, "no"))}");
    say(f"flush {done(fs.file_flush(file))}");
    let line = match fs.file_read_line(file) { Ok(Some(line)) => line, _ => "nothing" };
    say(line);
}

fn number_at(at: Int) -> Int effects { env } capabilities { env } {
    string.parse_int(env.arg_at(at).unwrap_or("")).unwrap_or(0)
}

fn main() -> Int effects { concurrency, env, fs, io, panic, time }
    capabilities { concurrency, env, fs, io, time }
{
    let what = env.arg_at(1).unwrap_or("");
    let path = env.arg_at(2).unwrap_or("");
    let way = env.arg_at(3).unwrap_or("");
    match what {
        "copy" => {
            let out = io.stdout_writer();
            let failed = match io.stream_copy(io.stdin_reader(), out) {
                Err(Io) => true,
                _ => false,
            };
            let room = unsafe { make_room(0) };
            let sent = io.write_stream(out, "new").unwrap_or(-1);
            io.flush_stdout();
            io.eprint_str(f"{failed} {room} {sent}");
        },
        "both" => both(path),
        "reading" => reading(path),
        "task" => in_task(path, way),
        "deep" => println_int(overflow_in_a_write(path, number_at(3), number_at(4), number_at(5))),
        _ => {
            let Ok(file) = fs.open_append(path) else { return 1; };
            match what {
                "when" => when(file, path),
                "fail" => fail(file, path, way),
                "pipe" => {
                    put(file, "question\n");
                    let _ = io.read_line();
                },
                _ => end(file, way),
            };
        },
    };
    0
}
"#;

/// The program, compiled once for all tests.
fn program() -> &'static Path {
    static BUILT: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    let (_, program) = BUILT.get_or_init(|| {
        support::corpus::for_all_tests("program", || {
            let dir = tempdir().expect("a directory");
            for folder in ["src", "native"] {
                fs::create_dir(dir.path().join(folder)).expect("make a folder");
            }
            fs::write(dir.path().join("liyana.toml"), MANIFEST).expect("write the manifest");
            fs::write(dir.path().join("src/main.liy"), PROGRAM).expect("write the program");
            fs::write(dir.path().join("native/room.c"), MAKE_ROOM).expect("write the C code");
            for tool in ["clang -c room.c -o room.o", "ar rcs libroom.a room.o"] {
                let mut words = tool.split(' ');
                let mut command = Command::new(words.next().expect("a tool"));
                let made = command
                    .args(words)
                    .current_dir(dir.path().join("native"))
                    .status();
                assert!(made.expect("run the tool").success(), "{tool}");
            }
            let out = Command::new(support::liyana())
                .args(["build", "src/main.liy", "-o", "program"])
                .current_dir(dir.path())
                .output()
                .expect("run aic");
            assert!(out.status.success(), "{out:?}");
            let program = dir.path().join("program");
            (dir, program)
        })
    });
    program
}

fn file() -> (TempDir, PathBuf) {
    let dir = tempdir().expect("a directory");
    let path = dir.path().join("out.txt");
    (dir, path)
}

fn run(what: &str, path: &Path, way: &str) -> Output {
    let mut command = Command::new(program());
    command.args([what]).arg(path).arg(way);
    command.output().expect("run the program")
}

fn text(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).expect("text")
}

/// Starts the program, which then waits for its input.
fn start(what: &str, path: &Path, way: &str) -> Child {
    let mut command = Command::new(program());
    command.arg(what).arg(path).arg(way);
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    command.spawn().expect("start the program")
}

fn wait_until_ready(child: &mut Child) {
    let mut line = String::new();
    let out = child.stdout.as_mut().expect("an output");
    BufReader::new(out).read_line(&mut line).expect("a line");
    assert_eq!(line, "ready\n");
}

#[test]
fn texts_wait_until_the_buffer_is_full_or_flushed() {
    let (_dir, path) = file();
    let out = run("when", &path, "");
    let full = 3 + 3;
    let large = full + 8190 + 2 + BUFFER;
    let expected = format!(
        "written 0\nflushed ok 3\ndoes not fit {full}\nfits {full}\nlarge {large}\nstream true {}\n",
        large + 3
    );
    assert_eq!(text(&out), expected, "{out:?}");
}

#[test]
fn every_end_of_a_program_writes_the_rest() {
    let ends = [("return", 0), ("exit", 3), ("panic", 1), ("overflow", 70)];
    for (way, code) in ends {
        let (_dir, path) = file();
        let out = run("end", &path, way);
        assert_eq!(out.status.code(), Some(code), "{way}: {out:?}");
        assert_eq!(fs::read_to_string(&path).expect("a file"), "kept", "{way}");
    }
}

#[test]
fn a_panic_in_a_task_writes_the_rest() {
    let (_dir, path) = file();
    let out = run("task", &path, "task panic");
    assert_eq!(text(&out), "joined false kept\n", "{out:?}");
}

#[test]
fn the_end_writes_the_file_of_a_task_that_still_runs() {
    for way in ["return", "exit"] {
        let (_dir, path) = file();
        let mut child = start("task", &path, way);
        wait_until_ready(&mut child);
        drop(child.stdin.take());
        assert!(child.wait().expect("an end").success(), "{way}");
        assert_eq!(fs::read_to_string(&path).expect("a file"), "kept", "{way}");
    }
}

/// Lets the stack end inside of a write, and returns how many texts the two files have. All of
/// them have to be whole.
fn overflow_in_a_write(length: usize, skip: usize, more: usize) -> (usize, usize) {
    let (dir, path) = file();
    let mut command = Command::new(program());
    command.arg("deep").arg(&path);
    command.args([length, skip, more].map(|number| number.to_string()));
    let out = command.output().expect("run the program");
    assert_eq!(out.status.code(), Some(70), "{length} {more}: {out:?}");
    let count = |name: &str, text: String| {
        let all = fs::read_to_string(dir.path().join(name)).expect("a file");
        let texts = all.len() / text.len();
        assert!(
            all == text.repeat(texts),
            "{length} {more}: {name} is broken"
        );
        texts
    };
    let long = format!("{}7\n", ".".repeat(length - 2));
    (
        count("out.txt.a", "short text\n".into()),
        count("out.txt.b", long),
    )
}

/// The stack ends at another place of a write in each run. Each text is then in the file whole,
/// or it is the last one and not there. A text of 5,000 bytes fills the buffer each time, so the
/// stack also ends while the buffer goes to the system.
#[test]
fn a_stack_overflow_in_a_write_leaves_whole_texts() {
    let (calls, _) = overflow_in_a_write(20, 0, 0);
    for length in [90, 5000] {
        for more in 0..12 {
            // The buffers are full at different times, so one that is lost shows here.
            let (short, long) = overflow_in_a_write(length, calls - 1000, more);
            assert!(short > 500, "{length} {more}: {short}");
            assert!(
                short == long || short == long + 1,
                "{length} {more}: {short} {long}"
            );
        }
    }
}

/// Both reports are made at the end of the program, when the file can still have a rest.
#[test]
fn the_reports_about_memory_do_not_lose_the_rest() {
    let project = program().parent().expect("a folder");
    for (option, what, way) in [
        ("--check-leaks", "end", "return"),
        ("--check-leaks", "end", "panic"),
        ("--check-leaks", "task", "return"),
        ("--count-memory", "end", "return"),
        ("--count-memory", "end", "exit"),
        ("--count-memory", "end", "panic"),
        ("--count-memory", "task", "return"),
    ] {
        let (dir, path) = file();
        let report = dir.path().join("report.json");
        let mut command = Command::new(support::liyana());
        command.args(["run", "src/main.liy", option]);
        if option == "--count-memory" {
            command.arg("--count-memory-output").arg(&report);
        }
        command.args(["--", what]).arg(&path).arg(way);
        command.current_dir(project);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().expect("start aic");
        if what == "task" {
            wait_until_ready(&mut child);
        }
        let out = child.wait_with_output().expect("an end");
        let kept = fs::read_to_string(&path).expect("a file");
        assert_eq!(kept, "kept", "{option} {what} {way}: {out:?}");
        let counted = option == "--count-memory";
        assert_eq!(report.exists(), counted, "{option} {what} {way}: {out:?}");
        // The task still runs, so its file is open. That is the only thing the report may name.
        let errors = String::from_utf8_lossy(&out.stderr);
        let is_open = option == "--check-leaks" && what == "task";
        assert_eq!(errors.contains(r#""FileHandle":1"#), is_open, "{errors}");
        assert_eq!(errors.contains("memory_leak"), is_open, "{errors}");
    }
}

#[test]
fn a_killed_program_loses_only_what_was_not_flushed() {
    for (way, left) in [("kill", ""), ("flush and kill", "kept")] {
        let (_dir, path) = file();
        let mut child = start("end", &path, way);
        wait_until_ready(&mut child);
        child.kill().expect("kill the program");
        child.wait().expect("an end");
        assert_eq!(fs::read_to_string(&path).expect("a file"), left, "{way}");
    }
}

#[test]
fn a_pipe_gets_each_text_at_once() {
    let (_dir, path) = file();
    let made = Command::new("mkfifo").arg(&path).status();
    assert!(made.expect("run mkfifo").success());
    let mut child = start("pipe", &path, "");
    // Without the text, the program would wait for its input and this test for the line. So
    // the input ends after a while, and the time tells the two apart.
    let input = child.stdin.take();
    let closer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(5));
        drop(input);
    });
    let started = Instant::now();
    let mut line = String::new();
    let pipe = fs::File::open(&path).expect("open the pipe");
    BufReader::new(pipe).read_line(&mut line).expect("a line");
    assert_eq!(line, "question\n");
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "the text came at the end"
    );
    child.kill().expect("end the program");
    child.wait().expect("an end");
    closer.join().expect("the input ends");
}

/// Runs with a limit for the size of a file, which gives an error as a full disk does.
fn run_with_little_room(path: &Path, way: &str) -> String {
    let out = Command::new("sh")
        .args([
            "-c",
            r#"trap '' XFSZ; ulimit -S -f 20; exec "$0" fail "$@""#,
        ])
        .arg(program())
        .arg(path)
        .arg(way)
        .output()
        .expect("run the program");
    assert!(out.status.success(), "{out:?}");
    text(&out)
}

#[test]
fn a_failed_copy_flush_does_not_poison_the_next_write() {
    let (dir, output) = file();
    let input = dir.path().join("input.txt");
    fs::write(&input, "old").expect("input");
    let result = Command::new("sh")
        .args(["-c", r#"trap '' XFSZ; ulimit -S -f 0; exec "$0" copy"#])
        .arg(program())
        .stdin(fs::File::open(input).expect("open input"))
        .stdout(fs::File::create(&output).expect("open output"))
        .output()
        .expect("run the program");
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stderr, b"true 0 3");
    // The C library can keep the old bytes in stdout's buffer after an error.
    let found = fs::read(output).expect("output");
    assert!(found == b"new" || found == b"oldnew", "{found:?}");
}

#[test]
fn a_late_error_reaches_flush_and_close() {
    let (_dir, path) = file();
    let out = run_with_little_room(&path, "close");
    assert_eq!(out, "write io\nnext write io\nflush io\nclose io\n");
}

#[test]
fn after_an_error_the_rest_is_written_once_there_is_room() {
    let (_dir, path) = file();
    let out = run_with_little_room(&path, "again");
    let expected =
        "write io\nnext write io\nflush io\nroom 0\nflush ok\nwrite ok\nclose ok\ncomplete true\n";
    assert_eq!(out, expected);
}

#[test]
fn two_handles_that_append_do_not_cut_a_text() {
    let (_dir, path) = file();
    let out = run("both", &path, "");
    assert!(out.status.success(), "{out:?}");
    let all = fs::read_to_string(&path).expect("a file");
    for (name, length) in [('a', 91), ('b', 71)] {
        let lines: Vec<&str> = all.lines().filter(|line| line.starts_with(name)).collect();
        assert_eq!(lines.len(), 1000);
        for (number, line) in lines.iter().enumerate() {
            assert_eq!(line.len(), length);
            assert!(line.ends_with(&format!(".{number}")), "{line}");
        }
    }
    assert_eq!(all.lines().count(), 2000);
}

#[test]
fn a_handle_reads_or_writes_and_never_both() {
    let (_dir, path) = file();
    let out = run("reading", &path, "");
    let expected = "read a file for writing false\nclose ok\nwrite to a file for reading io\nflush ok\none two\n";
    assert_eq!(text(&out), expected, "{out:?}");
}
