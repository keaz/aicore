//! Programs with a list of arguments, without a shell: `run_program` and its family in
//! `std.proc` (#558).
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use tempfile::tempdir;

mod support;

/// `text` makes one line of a result, so a test can list what it wants.
const PRELUDE: &str = r#"
import std.concurrent;
import std.fs;
import std.io;
import std.net;
import std.proc;
import std.signal;
import std.string;
import std.vec;

fn name_of(err: ProcError) -> String {
    match err {
        NotFound => "NotFound",
        PermissionDenied => "PermissionDenied",
        InvalidInput => "InvalidInput",
        Io => "Io",
        UnknownProcess => "UnknownProcess",
    }
}
fn text(result: Result[ProcResult, ProcError]) -> String {
    match result {
        Ok(out) => f"{out.status} {out.stdout}{out.stderr}",
        Err(err) => name_of(err),
    }
}
fn ending(started: Result[ProcHandle, ProcError]) -> String effects { proc } capabilities { proc } {
    match started {
        Ok(handle) => match wait(handle) {
            Ok(status) => f"{status}",
            Err(err) => name_of(err),
        },
        Err(err) => name_of(err),
    }
}
fn options(stdin: String, cwd: String, env: Vec[String], timeout_ms: Int) -> RunOptions {
    RunOptions { stdin: stdin, cwd: cwd, env: env, timeout_ms: timeout_ms }
}
"#;

const MAIN: &str = "fn main() -> Int effects { io, proc, env, net, fs, concurrency } \
    capabilities { io, proc, env, net, fs, concurrency }";

/// Prints its arguments, each between brackets.
const SHOW: &str = "#!/bin/sh\nfor word in \"$@\"; do printf '[%s]' \"$word\"; done\n";

fn write_script(path: &Path, text: &str, mode: u32) {
    fs::write(path, text).expect("write a script");
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("set its rights");
}

/// Runs the body of a `main` in a folder with the script `show`, and gives what it prints.
fn output_of(body: &str) -> String {
    output_with(body, &["--check-leaks"])
}

fn output_with(body: &str, options: &[&str]) -> String {
    let dir = tempdir().expect("tempdir");
    let dir = dir.path();
    write_script(&dir.join("show"), SHOW, 0o755);
    write_script(&dir.join("no-right"), SHOW, 0o644);
    fs::create_dir(dir.join("folder")).expect("make a folder");
    write_script(&dir.join("folder/local"), "#!/bin/sh\npwd -P\n", 0o755);
    fs::write(dir.join("folder/data"), "text of data").expect("write a file");
    let file = dir.join("main.aic");
    fs::write(&file, format!("{PRELUDE}\n{MAIN} {{\n{body}\n0\n}}\n")).expect("write a program");
    let output = Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .args(options)
        .current_dir(dir)
        .output()
        .expect("run aic");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8(output.stdout).expect("UTF-8");
    assert_eq!(output.status.code(), Some(0), "{stdout}{stderr}");
    stdout
}

fn assert_lines(body: &str, expected: &[&str]) {
    let output = output_of(body);
    assert_eq!(output.lines().collect::<Vec<_>>(), expected);
}

#[test]
fn each_argument_arrives_unchanged() {
    let output = output_of(
        r#"
    let args = ["a b", "it's \"so\"", "; echo INJECTED", "$(echo x)", "`echo x`", "$HOME", "*",
        "", "two\nlines", "back\\slash", "-n", "é", "a|b>c&"];
    println_str(text(run_program("./show", args)));
    println_str(text(run_program_with("./show", args, options("", "", [], 0))));
    println_str(text(pipe_programs([vec.append(["./show"], args), ["cat"]])));
    let write = ["-c", "exec ./show \"$@\" > out", "sh"];
    println_str(ending(spawn_program("sh", vec.append(write, args))));
    match read_text("out") { Ok(out) => println_str(out), Err(_) => println_str("no file") };
"#,
    );
    let words = "[a b][it's \"so\"][; echo INJECTED][$(echo x)][`echo x`][$HOME][*][]\
        [two\nlines][back\\slash][-n][é][a|b>c&]";
    assert_eq!(
        output,
        format!("0 {words}\n0 {words}\n0 {words}\n0\n{words}\n")
    );
}

#[test]
fn a_program_that_does_not_start_is_an_error() {
    assert_lines(
        r#"
    let zero = "\u{0}";
    for name in ["no-such-program", "./no-such-program", "folder/none/x"] {
        println_str(f"{text(run_program(name, []))} {ending(spawn_program(name, []))}");
    }
    for name in ["./no-right", "./folder"] {
        println_str(f"{text(run_program(name, []))} {ending(spawn_program(name, []))}");
    }
    for name in ["", zero, f"./show{zero}"] {
        println_str(f"{text(run_program(name, []))} {ending(spawn_program(name, []))}");
    }
    println_str(text(run_program("./show", ["a", f"b{zero}c"])));
    println_str(ending(spawn_program("./show", [f"{zero}"])));
    println_str(text(run_program_with("./show", [], options("", f"folder{zero}", [], 0))));
    println_str(text(run_program_with("./show", [], options("", "", [f"A={zero}"], 0))));
    println_str(text(run_program_with("./show", [], options("", "", ["no value"], 0))));
    println_str(text(run_program_with("./show", [], options("", "", [], -1))));
    println_str(text(run_program_with("./show", [], options("", "no-folder", [], 0))));
    println_str(ending(spawn_program_with("./show", [], options("", "", [], 1))));
    let none: Vec[Vec[String]] = [];
    println_str(text(pipe_programs(none)));
    println_str(text(pipe_programs([["echo"], []])));
"#,
        &[
            "NotFound NotFound",
            "NotFound NotFound",
            "NotFound NotFound",
            "PermissionDenied PermissionDenied",
            "PermissionDenied PermissionDenied",
            "InvalidInput InvalidInput",
            "InvalidInput InvalidInput",
            "InvalidInput InvalidInput",
            "InvalidInput",
            "InvalidInput",
            "InvalidInput",
            "InvalidInput",
            "InvalidInput",
            "InvalidInput",
            "NotFound",
            "InvalidInput",
            "InvalidInput",
            "InvalidInput",
        ],
    );
}

/// The program before the missing one would run for a minute.
#[test]
fn a_missing_program_in_a_pipe_stops_the_others() {
    let start = Instant::now();
    assert_lines(
        r#"println_str(text(pipe_programs([["sleep", "60"], ["no-such-program"], ["cat"]])));"#,
        &["NotFound"],
    );
    assert!(start.elapsed() < Duration::from_secs(60));
}

#[test]
fn options_work_as_with_the_shell() {
    let start = Instant::now();
    assert_lines(
        r#"
    println_str(text(run_program_with("cat", ["data", "-"], options("|input", "folder", [], 0))));
    let say = ["-c", "printf \"$A $B\""];
    println_str(text(run_program_with("sh", say, options("", "", ["A=1", "B=x y", "A=2"], 0))));
    let place = text(run_program_with("./local", [], options("", "folder", [], 0)));
    println_str(f"{string.contains(place, "/folder\n")}");
    println_str(text(run_program("sh", ["-c", "echo out; printf err >&2; exit 7"])));
    println_str(text(run_program("sh", ["-c", "kill -9 $$"])));
    println_str(text(run_program("cat", [])));
    println_str(text(run_program_with("sleep", ["60"], options("", "", [], 50))));
    println_str(text(run_program_with("echo", ["-"], options("", "", [], 60000))));
    println_str(text(pipe_programs_with([["sleep", "60"], ["cat"]], options("", "", [], 50))));
    let upper = [["cat"], ["tr", "a-z", "A-Z"]];
    println_str(text(pipe_programs_with(upper, options("text", "", [], 60000))));
    let read = ["-c", "read -r line; exit $line"];
    println_str(ending(spawn_program_with("sh", read, options("9\n", "", [], 0))));
"#,
        &[
            "0 text of data|input",
            "0 2 x y",
            "true",
            "7 out",
            "err",
            "137 ",
            "0 ",
            "124 ",
            "0 -",
            "",
            "124 ",
            "0 TEXT",
            "9",
        ],
    );
    assert!(start.elapsed() < Duration::from_secs(60));
}

/// The child has the PATH of its options, so the program comes from there too.
#[test]
fn a_name_is_searched_in_the_path_of_the_child() {
    assert_lines(
        r#"
    println_str(text(run_program_with("local", [], options("", "", ["PATH=/bin:nothing"], 0))));
    println_str(text(run_program_with("show", ["a"], options("", "", ["PATH=/bin:"], 0))));
    println_str(text(run_program_with("data", [], options("", "", ["PATH=folder:/bin"], 0))));
    println_str(text(run_program_with("sh", ["-c", "echo $PATH"], options("", "", ["PATH=folder:/bin"], 0))));
    println_str(text(run_with("echo $PATH", options("", "", ["PATH=nothing"], 0))));
"#,
        &[
            "NotFound",
            "0 [a]",
            "PermissionDenied",
            "0 folder:/bin",
            "",
            "0 nothing",
            "",
        ],
    );
}

/// The shell functions join nothing: each command has its own shell, and a comment ends with it.
#[test]
fn each_command_of_a_pipe_has_its_own_shell() {
    assert_lines(
        r#"
    println_str(text(pipe("echo b; echo a # note", "sort # note")));
    println_str(text(pipe_chain(["echo b; echo a # note", "cat; echo c", "sort -r"])));
    println_str(text(run("echo a # note")));
    println_str(text(pipe("echo a", "")));
    let missing = text(pipe("no-such-program", "cat; exit 4"));
    println_str(f"{string.contains(missing, "4 ")}");
"#,
        &[
            "0 a",
            "b",
            "",
            "0 c",
            "b",
            "a",
            "",
            "0 a",
            "",
            "InvalidInput",
            "true",
        ],
    );
}

/// A server that waits for `SIGTERM` blocks it. Its children must still end with it.
#[test]
fn a_child_of_a_program_that_waits_for_signals_ends_with_one() {
    assert_lines(
        r#"
    match register_shutdown_handlers() { Ok(_) => (), Err(_) => println_str("no signals") };
    let stops = "kill -TERM $$; echo it runs on";
    println_str(text(run_program("sh", ["-c", stops])));
    println_str(text(run(stops)));
    println_str(ending(spawn_program("sh", ["-c", stops])));
"#,
        &["143 ", "143 ", "143"],
    );
}

#[test]
fn a_sandbox_without_processes_refuses_all_of_them() {
    let policy = tempdir().expect("tempdir");
    let file = policy.path().join("policy.json");
    let rules = r#"{ "profile": "test", "permissions": { "fs": true, "net": true, "proc": false, "time": true } }"#;
    fs::write(&file, rules).expect("write a policy");
    let output = output_with(
        r#"
    println_str(text(run_program("echo", ["a"])));
    println_str(text(run_program_with("echo", ["a"], options("", "", [], 0))));
    println_str(text(pipe_programs([["echo", "a"], ["cat"]])));
    println_str(text(pipe_programs_with([["echo", "a"], ["cat"]], options("", "", [], 0))));
    println_str(ending(spawn_program("echo", ["a"])));
    println_str(ending(spawn_program_with("echo", ["a"], options("", "", [], 0))));
"#,
        &["--sandbox-config", file.to_str().expect("UTF-8")],
    );
    assert_eq!(output, "PermissionDenied\n".repeat(6));
}

/// As `run_with`, see `a_program_cannot_change_the_limits_of_its_sandbox` in `execution_tests`.
#[test]
fn a_program_cannot_give_its_children_other_limits() {
    let policy = tempdir().expect("tempdir");
    let file = policy.path().join("policy.json");
    let rules = r#"{ "profile": "test", "permissions": { "fs": true, "net": false, "proc": true, "time": true } }"#;
    fs::write(&file, rules).expect("write a policy");
    let output = output_with(
        r#"
    let opened = options("", "", ["TEA=green", "LIYANA_SANDBOX_ALLOW_NET=1"], 0);
    println_str(text(run_program_with("echo", ["a"], opened)));
    println_str(text(pipe_programs_with([["echo", "a"], ["cat"]], opened)));
    println_str(ending(spawn_program_with("echo", ["a"], opened)));
    let show = "echo $TEA $LIYANA_SANDBOX_ALLOW_NET";
    println_str(text(run_program_with("sh", ["-c", show], options("", "", ["TEA=green"], 0))));
"#,
        &["--sandbox-config", file.to_str().expect("UTF-8")],
    );
    let expected = format!("{}0 green 0\n\n", "PermissionDenied\n".repeat(3));
    assert_eq!(output, expected);
}

/// A program that has a connection of its parent would keep it open, and could read it.
#[test]
fn a_program_gets_no_open_file_of_its_parent() {
    let look = "for n in 3 4 5 6 7 8 9; do if (: >&$n) 2>/dev/null; then echo open $n; fi; done";
    assert_lines(
        &r#"
    let listener = tcp_listen("127.0.0.1:0");
    let look = "LOOK";
    println_str(text(run_program("/bin/sh", ["-c", look])));
    println_str(text(pipe_programs([["/bin/sh", "-c", look], ["cat"]])));
    println_str(ending(spawn_program("/bin/sh", ["-c", look])));
    println_str(text(run(look)));
    println_str(text(run_with(look, options("", "", [], 0))));
    println_str(ending(proc.spawn(look)));
    match listener { Ok(_) => println_str("listens"), Err(_) => println_str("no socket") };
"#
        .replace("LOOK", look),
        &["0 ", "0 ", "0", "0 ", "0 ", "0", "listens"],
    );
}

#[test]
fn tasks_start_programs_at_the_same_time() {
    assert_lines(
        r#"
    let one = |id: Int| -> Int {
        let mut right = 0;
        for i in 0..25 {
            let word = f"{id} {i}";
            let input = string.repeat(word, 2000);
            let out = text(pipe_programs_with([["cat", "-"], ["cat"]], options(input, "", [], 0)));
            let said = text(run_program("printf", ["%s", word]));
            let none = text(run_program("no-such-program", [word]));
            if out == f"0 {input}" && said == f"0 {word}" && none == "NotFound" { right += 1; }
        }
        right
    };
    let mut tasks: Vec[Task[Int]] = [];
    for id in 0..4 {
        match concurrent.try_spawn(|| -> Int { one(id) }) {
            Ok(task) => { tasks = tasks.push(task); },
            Err(_) => println_str("no task"),
        };
    }
    let mut right = 0;
    for task in tasks { right += match concurrent.join(task) { Ok(n) => n, Err(_) => 0 }; }
    println_str(f"{right}");
"#,
        &["100"],
    );
}
