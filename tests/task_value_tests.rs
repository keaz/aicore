//! A value with one owner that goes into a new task as an argument (#759):
//! `concurrent.try_spawn_with` and `concurrent.try_scope_spawn_with`.

use std::process::{Command, Output};

use tempfile::tempdir;

mod support;

/// A value that says when it ends.
const HEAD: &str = r#"module main;
import std.bytes;
import std.concurrent;
import std.io;
import std.net;
import std.option;
import std.result;
import std.string;
import std.traits;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}
struct Note { text: String }
impl Drop[Note] {
    fn drop(self: Note) -> () effects { io } capabilities { io } { println_str(f"end of {self.text}"); }
}
"#;

/// Builds the program and runs it with a check, `limits` holds for the run only.
fn run(source: &str, check: &str, limits: &[(&str, &str)]) -> Output {
    let folder = tempdir().expect("make a folder");
    let file = folder.path().join("main.liy");
    let program = folder.path().join("program");
    std::fs::write(&file, source).expect("write the program");
    let output = Command::new(support::liyana())
        .args(["build", "-o"])
        .args([&program, &file])
        .env(check, "1")
        .output()
        .expect("run liyana build");
    assert!(output.status.success(), "{output:?}");
    Command::new(program)
        .envs(limits.iter().copied())
        .output()
        .expect("run the program")
}

fn assert_prints(source: &str, limits: &[(&str, &str)], wanted: &str) {
    for check in ["LIYANA_CHECK_LEAKS", "LIYANA_ASAN", "LIYANA_TSAN"] {
        let output = run(source, check, limits);
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            wanted,
            "{check}: {output:?}"
        );
        assert_eq!(output.status.code(), Some(0), "{check}: {output:?}");
    }
}

/// `tcp_close` takes the stream itself, which a closure cannot give away.
#[test]
fn a_task_owns_the_connection_that_it_gets() {
    let source = format!(
        r#"{HEAD}
fn answer(stream: TcpStream, word: String) -> Bool effects {{ net }} capabilities {{ net }} {{
    let _ = net.tcp_send(stream, bytes.from_string(word));
    net.tcp_close(stream).is_ok()
}}

fn talk(scope: Option[Scope]) -> () effects {{ concurrency, io, net, time }} capabilities {{ concurrency, io, net, time }} {{
    let Ok(listener) = net.tcp_listen("127.0.0.1:0") else {{ return }};
    let address = net.tcp_local_addr(listener).unwrap_or("");
    let Ok(client) = net.tcp_connect(address, 5000) else {{ return }};
    let Ok(stream) = net.tcp_accept(listener, 5000) else {{ return }};
    let word = "hello";
    let started = match scope {{
        Some(scope) => concurrent.try_scope_spawn_with(scope, stream, |stream| -> Bool {{ answer(stream, word) }}),
        None => concurrent.try_spawn_with(stream, |stream| -> Bool {{ answer(stream, word) }}),
    }};
    let Ok(task) = started else {{ return }};
    println_str(match net.tcp_stream_recv_exact(client, 5, 5000) {{
        Ok(data) => bytes.to_string_lossy(data),
        Err(e) => e.debug(),
    }});
    println_str(match net.tcp_stream_recv_exact(client, 1, 5000) {{ Ok(_) => "more", Err(e) => e.debug() }});
    println_str(f"closed: {{concurrent.join(task).unwrap_or(false)}}");
}}

fn main() -> Int effects {{ concurrency, io, net, time }} capabilities {{ concurrency, io, net, time }} {{
    talk(None());
    let _ = concurrent.try_scoped(|scope: Scope| -> () {{ talk(Some(scope)) }});
    0
}}
"#
    );
    let talk = "hello\nConnectionClosed\nclosed: true\n";
    assert_prints(&source, &[], &talk.repeat(2));
}

/// The value ends once: in the task, after a panic of the task, or here when no task starts.
#[test]
fn the_value_of_a_task_ends_once() {
    let source = format!(
        r#"{HEAD}
fn main() -> Int effects {{ concurrency, io }} capabilities {{ concurrency, io }} {{
    let Ok(runs) = concurrent.try_spawn_with(Note {{ text: "first" }}, |note| -> Int {{ note.text.len() }}) else {{ return 1 }};
    println_str(f"result {{concurrent.join(runs).unwrap_or(-1)}}");

    let Ok(back) = concurrent.try_spawn_with(Note {{ text: "second" }}, |note| -> Note {{ note }}) else {{ return 2 }};
    println_str(match concurrent.join(back) {{ Ok(note) => f"back: {{note.text}}", Err(_) => "no note" }});

    let Ok(panics) = concurrent.try_spawn_with(Note {{ text: "third" }}, |note| -> Int {{
        if note.text.len() == 5 {{ panic("stop"); }};
        1
    }}) else {{ return 3 }};
    println_str(match concurrent.join(panics) {{ Err(Panic) => "panic", _ => "no panic" }});
    0
}}
"#
    );
    let wanted = "end of first\nresult 5\nback: second\nend of second\nend of third\npanic\n";
    assert_prints(&source, &[], wanted);

    let source = format!(
        r#"{HEAD}
fn started(result: Result[Task[Int], ConcurrencyError]) -> String {{
    match result {{ Ok(_) => "started", Err(e) => e.debug() }}
}}

fn main() -> Int effects {{ concurrency, io }} capabilities {{ concurrency, io }} {{
    let Ok((tx, rx)) = concurrent.try_channel::[Int]() else {{ return 1 }};
    let Ok(first) = concurrent.try_spawn(|| -> Int {{ concurrent.recv(rx).unwrap_or(-1) }}) else {{ return 2 }};
    println_str(started(concurrent.try_spawn_with(Note {{ text: "no thread" }}, |note| -> Int {{ note.text.len() }})));
    let _ = concurrent.send(tx, 1);
    println_str(f"first: {{concurrent.join(first).unwrap_or(-1)}}");
    0
}}
"#
    );
    // The one task that may exist is `first`, and the one channel is that of `first`.
    let wanted = "end of no thread\nIo\nfirst: 1\n";
    assert_prints(&source, &[("LIYANA_RT_LIMIT_CONC_TASKS", "1")], wanted);
    assert_prints(&source, &[("LIYANA_RT_LIMIT_CONC_CHANNELS", "1")], wanted);
}
