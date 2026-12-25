//! `panic.catch`: a program goes on after a panic (MEM-T6, #474).
//!
//! The programs run under `aic run --check-leaks`, which finds a value that a
//! caught panic released twice or never. `Lease` prints when it is dropped.
//! `tests/panic_cleanup_tests.rs` tests what each function releases.

use std::fs;
use std::process::{Command, Output};
use std::thread;

use aicore::diagnostics::Severity;
use aicore::driver::{run_frontend, run_on_compiler_stack};
use tempfile::tempdir;

mod support;

/// `fail` panics for every number from 1 on. A lease from 900 on panics in its
/// `drop` method.
const PRELUDE: &str = r#"
import std.box;
import std.bytes;
import std.concurrent;
import std.fs;
import std.http_server;
import std.io;
import std.json;
import std.map;
import std.net;
import std.panic;
import std.string;
import std.time;
import std.tls;
import std.traits;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { concurrency, io } capabilities { concurrency, io }; }
struct Lease { id: Int }
impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { concurrency, io } capabilities { concurrency, io } {
        println_str(f"drop {self.id}");
        if self.id >= 900 { let _ = fail(self.id); };
    }
}
struct Total { sum: Int }
impl Total {
    fn add(&mut self, n: Int) -> () { self.sum = self.sum + n; }
}

fn fail(n: Int) -> Int { let v = [n]; v[n] }
fn lease(id: Int) -> Lease { Lease { id: id } }
fn look(l: Lease, n: Int) -> Int { l.id + fail(n) }

fn say(result: Result[Int, PanicInfo]) -> () effects { io } capabilities { io } {
    match result {
        Ok(value) => println_str(f"value {value}"),
        Err(info) => println_str(f"panic: {info.message}"),
    }
}
fn name(error: ConcurrencyError) -> String {
    match error { Panic => "marked", Timeout => "timeout", Closed => "closed", _ => "other" }
}
"#;

const OUT_OF_BOUNDS: &str = "panic: index_out_of_bounds{op:index}: index is out of bounds";
const EMPTY_PLACE: &str = "panic: empty_place: an earlier panic left this place without a value";

fn run_program(source: &str) -> Output {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    fs::write(&file, format!("{PRELUDE}{source}")).expect("write source");
    Command::new(support::aic())
        .arg("run")
        .arg(&file)
        .arg("--check-leaks")
        .current_dir(dir.path())
        .env("AIC_LEAK_TRACE", "1")
        .output()
        .expect("run aic")
}

/// Runs `items` and a `main` with `body`, and compares the lines that it prints.
/// `PANIC` stands for the message of `fail`, and `EMPTY` for that of a read in a
/// place without a value.
fn assert_output_with(items: &str, body: &str, expected: &[&str], code: i32) -> String {
    let output = run_program(&format!(
        "{items}
fn main() -> Int effects {{ concurrency, fs, io, net, panic, time }} capabilities {{ concurrency, fs, io, net, time }} {{
{body}
0
}}
"
    ));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected: Vec<&str> = expected
        .iter()
        .map(|line| match *line {
            "PANIC" => OUT_OF_BOUNDS,
            "EMPTY" => EMPTY_PLACE,
            line => line,
        })
        .collect();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(code), "stderr={stderr}");
    assert!(!stderr.contains("_detected"), "{stderr}");
    stderr.into_owned()
}

fn assert_output(body: &str, expected: &[&str]) -> String {
    assert_output_with("", body, expected, 0)
}

#[test]
fn catch_returns_the_result_or_what_is_known_about_the_panic() {
    let stderr = assert_output(
        r#"
        say(panic.catch(|| fail(0)));
        say(panic.catch(|| fail(1)));
        let text = "x";
        match panic.catch(|| -> String { f"{text}{fail(0)}" }) {
            Ok(value) => println_str(value),
            Err(_) => println_str("wrong"),
        };
        match panic.catch(|| -> () { println_str("body"); }) {
            Ok(_) => println_str("unit"),
            Err(_) => println_str("wrong"),
        };
        match panic.catch(|| -> Result[Vec[String], String] { Ok([text, text]) }) {
            Ok(Ok(items)) => println_int(items.len),
            _ => println_str("wrong"),
        };
        match panic.catch(|| -> Float { if text == "x" { io.panic(f"no {text}"); }; 1.5 }) {
            Ok(_) => println_str("wrong"),
            Err(info) => println_str(f"{info.message}, {info.file}, {info.line > 50}, {info.column > 0}"),
        };
        match panic.catch(|| -> Int { io.panic("") }) {
            Ok(_) => println_str("wrong"),
            Err(info) => println_str(info.message),
        };
        match panic.catch(|| string.repeat("ab", 0 - 1)) {
            Ok(value) => println_str(f"[{value}]"),
            Err(info) => println_str(f"[{info.file}] line {info.line}"),
        };
        "#,
        &[
            "value 0",
            "PANIC",
            "x0",
            "body",
            "unit",
            "2",
            "no x, main.aic, true, true",
            "panic without a message",
            "[] line 0",
        ],
    );
    // The message goes to standard error too.
    assert!(stderr.contains("AICore panic at "), "{stderr}");
    assert!(stderr.contains(": no x\n"), "{stderr}");
}

#[test]
fn a_caught_panic_releases_what_the_body_owns_once() {
    assert_output(
        r#"
        let outside = lease(1);
        let inside = lease(2);
        let text = f"shared {outside.id}";
        say(panic.catch(|| {
            let own = lease(3);
            let more = [text, text];
            look(inside, 0) + look(own, more.len)
        }));
        println_str(text);
        match panic.catch(|| lease(4)) {
            Ok(value) => println_str(f"got {value.id}"),
            Err(_) => println_str("wrong"),
        };
        match panic.catch(|| -> Lease { let a = lease(5); let _ = fail(a.id); a }) {
            Ok(_) => println_str("wrong"),
            Err(_) => println_str("no lease"),
        };
        println_str(f"still {outside.id}");
        "#,
        &[
            "drop 3", "PANIC",
            // The closure owns this one. It ends with the statement.
            "drop 2", "shared 1", "got 4", "drop 4", "drop 5", "no lease", "still 1", "drop 1",
        ],
    );
}

/// The place that changes is around the panic: the elements of a vector behind a
/// reference, and a struct that checks its invariant after a method.
#[test]
fn a_caught_panic_after_a_change_of_a_part_releases_each_value_once() {
    assert_output_with(
        r#"
struct Part { n: Int }
impl Part { fn put(&mut self, l: Lease, n: Int) -> Lease { self.n = n; lease(l.id + 1) } }
struct Whole { name: String, part: Part, own: Lease } invariant part.n > 0 && string.len(name) == 2
fn whole(id: Int) -> Whole { Whole { name: f"n{id}", part: Part { n: 1 }, own: lease(id) } }
fn swap(r: RefMut[Lease], l: Lease, n: Int) -> Int effects { concurrency, io } capabilities { concurrency, io } { *r = l; fail(n) }
fn text(r: Ref[String], n: Int) -> Int { string.len(*r) + fail(n) }
"#,
        r#"
        // The method returns a value with a `drop` method, then the check panics.
        say(panic.catch(|| { let mut w = whole(1); w.part.put(lease(3), 0).id }));
        say(panic.catch(|| { let mut all = [whole(1), whole(2)]; all[1].part.put(lease(5), 0).id }));
        // It holds.
        say(panic.catch(|| { let mut w = whole(1); w.part.put(lease(3), 2).id }));
        // References to elements.
        say(panic.catch(|| { let mut v = [lease(1), lease(2)]; swap(&mut v[0], lease(3), 1) }));
        say(panic.catch(|| { let mut v = [lease(1), lease(2)]; swap(&mut v[2], lease(3), 0) }));
        let words = [f"a{1}", f"b{2}"];
        say(panic.catch(|| text(&words[1], 1)));
        say(panic.catch(|| text(&words[1], 0)));
        println_str(words[1]);
        "#,
        &[
            "drop 4",
            "drop 3",
            "drop 1",
            "panic: contract_violation{kind:invariant,owner:Whole}: invariant failed in Whole",
            "drop 6",
            "drop 5",
            "drop 1",
            "drop 2",
            "panic: contract_violation{kind:invariant,owner:Whole}: invariant failed in Whole",
            "drop 4",
            "drop 3",
            "drop 1",
            "value 4",
            "drop 1",
            "drop 3",
            "drop 2",
            "PANIC",
            "drop 1",
            "drop 2",
            "PANIC",
            "PANIC",
            "value 2",
            "b2",
        ],
        0,
    );
}

#[test]
fn catch_works_inside_itself_in_tasks_and_in_drop() {
    assert_output_with(
        r#"
struct Careful { id: Int }
impl Drop[Careful] {
    fn drop(self: Careful) -> () effects { concurrency, io } capabilities { concurrency, io } {
        // Also while another panic leaves its owner.
        let id = self.id;
        say(panic.catch(|| fail(id)));
        println_str(f"careful {self.id}");
    }
}
fn retry[T](times: Int, body: Fn() -> T) -> Option[T] {
    let mut left = times;
    while left > 0 {
        if let Ok(value) = panic.catch(body) { return Some(value); };
        left = left - 1;
    };
    None()
}
"#,
        r#"
        say(panic.catch(|| -> Int {
            let own = lease(1);
            let inner = panic.catch(|| look(own, 1));
            let n = match inner { Ok(_) => 0, Err(_) => 7 };
            println_str("inner");
            n + fail(n)
        }));
        say(panic.catch(|| -> Int { let c = Careful { id: 2 }; fail(c.id) }));
        println_str(match retry(3, || fail(1)) { Some(_) => "some", None => "none" });
        println_str(match retry(3, || fail(0)) { Some(_) => "some", None => "none" });
        let Ok(task) = try_spawn(|| -> Int {
            let first = panic.catch(|| fail(1));
            match first { Ok(_) => 1, Err(_) => 40 + fail(0) }
        }) else { return 1; };
        match join_value(task) {
            Ok(value) => println_int(value),
            Err(_) => println_str("wrong"),
        };
        "#,
        &[
            "drop 1",
            "inner",
            "PANIC",
            "PANIC",
            "careful 2",
            "PANIC",
            "none",
            "some",
            "40",
        ],
        0,
    );
}

#[test]
fn a_panic_in_drop_during_a_caught_panic_ends_the_program() {
    let stderr = assert_output_with(
        "",
        r#"
        say(panic.catch(|| -> Int { let l = lease(901); fail(1) + l.id }));
        println_str("not here");
        "#,
        &["drop 901"],
        1,
    );
    let expected = "a `drop` method panicked during another panic";
    assert!(stderr.contains(expected), "{stderr}");
    // Without another panic it is a panic like any other.
    assert_output(
        r#"
        say(panic.catch(|| -> Int { let l = lease(901); l.id }));
        println_str("goes on");
        "#,
        &["drop 901", "PANIC", "goes on"],
    );
}

#[test]
fn a_lock_whose_guard_ended_in_a_panic_is_marked() {
    assert_output_with(
        r#"
struct Counter { count: Mutex[Int] }
impl Drop[Counter] {
    fn drop(self: Counter) -> () effects { concurrency, io } capabilities { concurrency, io } {
        // This guard starts and ends while the panic runs, but not because of it.
        match lock(self.count) {
            Ok(guard) => { let mut g = guard; g.value = g.value + 1; unlock_guard(g); },
            Err(error) => println_str(name(error)),
        }
    }
}
fn show(m: Mutex[Int]) -> () effects { concurrency, io } capabilities { concurrency, io } {
    match lock(m) {
        Ok(guard) => println_int(guard.value),
        Err(error) => println_str(name(error)),
    }
}
fn cleared(result: Result[Bool, ConcurrencyError]) -> String {
    match result { Ok(true) => "cleared", Ok(false) => "no mark", Err(error) => name(error) }
}
"#,
        r#"
        let m = new_mutex(1);
        let work = || -> Int {
            let Ok(guard) = lock(m) else { return 0; };
            let mut g = guard;
            g.value = 5;
            fail(g.value)
        };
        say(panic.catch(work));
        show(m);
        match try_lock(m) { Ok(_) => println_str("wrong"), Err(error) => println_str(name(error)) };
        println_str(cleared(clear_panic(m)));
        println_str(cleared(clear_panic(m)));
        show(m);

        // The guard ended before the panic.
        say(panic.catch(|| -> Int {
            let n = match lock(m) { Ok(guard) => guard.value, Err(_) => 0 };
            fail(n)
        }));
        show(m);
        say(panic.catch(|| -> Int { let c = Counter { count: m }; fail(1) + (match try_lock(c.count) { Ok(g) => g.value, Err(_) => 0 }) }));
        show(m);

        let rw = new_rwlock("old");
        say(panic.catch(|| -> Int {
            let Ok(guard) = write_lock(rw) else { return 0; };
            let mut g = guard;
            g.value = "half";
            fail(string.len(g.value))
        }));
        match read_lock(rw) { Ok(text) => println_str(text), Err(error) => println_str(name(error)) };
        match write_lock(rw) { Ok(_) => println_str("wrong"), Err(error) => println_str(name(error)) };
        println_str(cleared(clear_rwlock_panic(rw)));
        match read_lock(rw) { Ok(text) => println_str(text), Err(error) => println_str(name(error)) };

        // A task that waits for the lock sees the mark, too.
        let Ok(task) = try_spawn(|| -> Int {
            let Ok(guard) = lock(m) else { return 0; };
            sleep_ms(30);
            fail(guard.value)
        }) else { return 1; };
        sleep_ms(10);
        show(m);
        match join_value(task) { Err(Panic) => println_str("task"), _ => println_str("wrong") };
        let _ = close_lock(m);
        println_str(cleared(clear_panic(m)));
        "#,
        &[
            "PANIC", "marked", "marked", "cleared", "no mark", "5", "PANIC", "5", "PANIC", "6",
            "PANIC", "marked", "marked", "cleared", "half", "marked", "task", "closed",
        ],
        0,
    );
}

/// The acceptance of #474: the client of a handler that panics gets status 500, and
/// the server goes on.
#[test]
fn a_panic_in_a_request_handler_gives_status_500() {
    let items = r#"
fn answer(m: Mutex[Int], request: Request) -> ResponseView effects { io, concurrency } capabilities { io, concurrency } {
    let _held = lease(string.len(request.path));
    let Ok(guard) = lock(m) else { return text_response(503, "locked"); };
    let mut g = guard;
    g.value = g.value + 1;
    if string.starts_with(request.path, "/fail") { let _ = fail(g.value); };
    if request.path == "/last" {
        return http_server.response(200, map.insert(map.new_map(), "connection", "close"), "last");
    };
    text_response(200, f"{request.path}{request.body}")
}
// What the client gets: the status, `connection` and the body, or the end.
fn ask(client: TcpStream, path: String, header: String, body: String) -> () effects { io, net } capabilities { io, net } {
    let _ = tcp_send(client, bytes.from_string(f"POST {path} HTTP/1.1\r\n{header}\r\n\r\n{body}"));
    match tcp_recv(client, 4096, 5000) {
        Ok(data) => {
            let text = bytes.to_string_lossy(data);
            let lines = string.split(text, "\r\n");
            let closes = if string.contains(text, "connection: close") { " closes" } else { "" };
            println_str(f"{lines[0]}{closes} [{lines[lines.len - 1]}]");
        },
        Err(_) => println_str("the connection ended"),
    }
}
fn said(result: Result[Int, ServerError]) -> String {
    match result {
        Ok(n) => f"answered {n}",
        Err(InvalidRequest) => "not a request",
        Err(BodyTooLarge) => "too large",
        Err(_) => "other error",
    }
}
"#;
    let stderr = assert_output_with(
        items,
        r#"
        let Ok(listener) = listen("127.0.0.1:0") else { return 1; };
        let Ok(address) = tcp_local_addr(listener) else { return 1; };
        let Ok(m) = try_new_mutex(0) else { return 1; };
        let Ok(server) = try_spawn(|| -> Vec[String] {
            let mut log: Vec[String] = [];
            let handler = |request: Request| -> ResponseView { answer(m, request) };
            loop {
                let Ok(connection) = accept(listener, 5000) else { break; };
                let result = serve_requests(connection, 200, 5000, handler);
                log = vec.push(log, said(result));
                if log.len == 6 { break; };
            };
            log = vec.push(log, match async_serve(listener, 200, 5000, 5000, handler) {
                Ok(n) => f"wrote {n > 0}",
                Err(_) => "wrong",
            });
            log
        }) else { return 1; };
        let connect = || tcp_connect(address, 5000);

        // The panic ends the request and the connection, not the server.
        let Ok(first) = connect() else { return 2; };
        ask(first, "/a", "content-length: 2", "hi");
        ask(first, "/fail", "host: test", "");
        ask(first, "/b", "host: test", "");
        let Ok(second) = connect() else { return 2; };
        ask(second, "/b", "host: test", "");
        println_str(match clear_panic(m) { Ok(true) => "cleared", _ => "wrong" });
        ask(second, "/b", "host: test", "");
        let _ = tcp_close(second);

        // The client or the handler asks for the end.
        let Ok(third) = connect() else { return 2; };
        ask(third, "/c", "Connection: Close", "");
        ask(third, "/c", "host: test", "");
        let Ok(fourth) = connect() else { return 2; };
        ask(fourth, "/last", "host: test", "");
        ask(fourth, "/c", "host: test", "");

        // A request that cannot be read reaches no handler.
        let Ok(fifth) = connect() else { return 2; };
        ask(fifth, "/no path", "host: test", "");
        let Ok(sixth) = connect() else { return 2; };
        ask(sixth, "/c", "content-length: 5000", "");

        let Ok(last) = connect() else { return 2; };
        ask(last, "/failing", "host: test", "");
        match join_value(server) {
            Ok(log) => println_str(string.join(log, ", ")),
            Err(_) => println_str("the server ended"),
        };
        "#,
        &[
            "drop 2",
            "HTTP/1.1 200 OK [/ahi]",
            "drop 5",
            "HTTP/1.1 500 Internal Server Error closes []",
            "the connection ended",
            "drop 2",
            "HTTP/1.1 503 Service Unavailable [locked]",
            "cleared",
            "drop 2",
            "HTTP/1.1 200 OK [/b]",
            "drop 2",
            "HTTP/1.1 200 OK closes [/c]",
            "the connection ended",
            "drop 5",
            "HTTP/1.1 200 OK closes [last]",
            "the connection ended",
            "the connection ended",
            "the connection ended",
            "drop 8",
            "HTTP/1.1 500 Internal Server Error closes []",
            "answered 2, answered 2, answered 1, answered 1, not a request, too large, wrote true",
        ],
        0,
    );
    assert_eq!(stderr.matches("AICore panic").count(), 2, "{stderr}");
}

/// When the connection of `serve_requests` goes on and when it ends. Each client
/// prints what it gets, with `|` for a line end.
#[test]
fn serve_requests_follows_the_rules_of_a_connection() {
    let items = r#"
fn answer(request: Request) -> ResponseView {
    let headers: Map[String, String] = map.new_map();
    if request.path == "/last" {
        return http_server.response(200, map.insert(headers, "Connection", "x, Close"), "last");
    };
    let status: UInt16 = if request.path == "/none" { 204 } else { 200 };
    http_server.response(status, headers, f"{request.method} {request.path} {request.body}")
}
fn said(result: Result[Int, ServerError]) -> String {
    match result {
        Ok(n) => f"answered {n}",
        Err(ConnectionClosed) => "closed",
        Err(Timeout) => "timeout",
        Err(_) => "other error",
    }
}
// Sends the parts one after the other. A client that `stops` sends no more, and the
// others wait for the server.
fn client(address: String, stops: Bool, parts: Vec[String]) -> () effects { io, net, time } capabilities { io, net, time } {
    let Ok(connection) = tcp_connect(address, 5000) else { return (); };
    for part in parts {
        if part == "wait" {
            sleep_ms(1300);
        } else if part == "ask" {
            let Ok(asked) = tcp_recv(connection, 4096, 8000) else { return (); };
            println_str(string.replace(bytes.to_string_lossy(asked), "\r\n", "|"));
        } else {
            let _ = tcp_send(connection, bytes.from_string(part));
        };
    };
    if stops { let _ = tcp_shutdown_write(connection); };
    let mut text = "";
    loop {
        let Ok(data) = tcp_recv(connection, 4096, 8000) else { break; };
        text = f"{text}{bytes.to_string_lossy(data)}";
    };
    println_str(string.replace(text, "\r\n", "|"));
}
fn get(path: String) -> String { f"GET {path} HTTP/1.1\r\nhost: test\r\n\r\n" }
"#;
    let stderr = assert_output_with(
        items,
        r#"
        let Ok(listener) = listen("127.0.0.1:0") else { return 1; };
        let Ok(address) = tcp_local_addr(listener) else { return 1; };
        let Ok(server) = try_spawn(|| -> String {
            let mut log: Vec[String] = [];
            while log.len < 12 {
                let Ok(connection) = accept(listener, 8000) else { break; };
                log = vec.push(log, said(serve_requests(connection, 65536, 2500, answer)));
            };
            string.join(log, ", ")
        }) else { return 1; };

        let (a, b) = (get("/a"), get("/b"));
        // Requests that come together, with and without a body, and empty lines.
        client(address, true, [f"{a}{b}"]);
        client(address, true, [
            "POST /c HTTP/1.1\r\ncontent-length: 2\r\n\r\nhi\r\nPOST /d HTTP/1.1\r\n",
            f"transfer-encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n\r\n{a}",
        ]);
        // HTTP/1.0 ends after the answer, except when the request says it.
        let old = "GET /a HTTP/1.0\r\n";
        client(address, false, [f"{old}\r\n"]);
        client(address, false, [f"{old}Connection: Keep-Alive\r\n\r\n{old}\r\n"]);
        // The header is a list, and its name and values have no case.
        client(address, false, [get("/last")]);
        client(address, false, [
            "GET /a HTTP/1.1\r\nconnection: closed\r\n\r\nGET /b HTTP/1.1\r\nCONNECTION: x , CLOSE\r\n\r\n",
        ]);
        // Nothing follows the headers of these answers.
        let none = get("/none");
        client(address, true, [f"HEAD /h HTTP/1.1\r\n\r\n{none}{a}"]);
        // The client ends or waits between two requests, or inside of one.
        client(address, true, []);
        client(address, true, [a, "GET /b HTTP/1.1\r\nho"]);
        client(address, false, [a, "wait", b]);
        client(address, false, [f"{a}G"]);
        // The client sends the body only after the server asks for it.
        client(address, true, ["POST /w HTTP/1.1\r\nExpect: 100-Continue\r\ncontent-length: 2\r\n\r\n", "ask", "hi"]);

        match join_value(server) {
            Ok(log) => println_str(log),
            Err(_) => println_str("the server ended"),
        };
        "#,
        &[
            "HTTP/1.1 200 OK|content-length: 7||GET /a HTTP/1.1 200 OK|content-length: 7||GET /b ",
            "HTTP/1.1 200 OK|content-length: 10||POST /c hiHTTP/1.1 200 OK|content-length: 11||POST /d abc\
             HTTP/1.1 200 OK|content-length: 7||GET /a ",
            "HTTP/1.1 200 OK|connection: close|content-length: 7||GET /a ",
            "HTTP/1.1 200 OK|connection: keep-alive|content-length: 7||GET /a \
             HTTP/1.1 200 OK|connection: close|content-length: 7||GET /a ",
            "HTTP/1.1 200 OK|connection: close|content-length: 4||last",
            "HTTP/1.1 200 OK|content-length: 7||GET /a \
             HTTP/1.1 200 OK|connection: close|content-length: 7||GET /b ",
            "HTTP/1.1 200 OK|content-length: 8||HTTP/1.1 204 No Content||\
             HTTP/1.1 200 OK|content-length: 7||GET /a ",
            "",
            "HTTP/1.1 200 OK|content-length: 7||GET /a ",
            "HTTP/1.1 200 OK|content-length: 7||GET /a HTTP/1.1 200 OK|content-length: 7||GET /b ",
            "HTTP/1.1 200 OK|content-length: 7||GET /a ",
            "HTTP/1.1 100 Continue||",
            "HTTP/1.1 200 OK|content-length: 10||POST /w hi",
            "answered 2, answered 3, answered 1, answered 2, answered 1, answered 2, answered 3, \
             answered 0, closed, answered 2, timeout, answered 1",
        ],
        0,
    );
    assert_eq!(stderr, "");
}

/// The bytes that come together with a request belong to the next read of the
/// connection, whatever reads it, and never to another connection.
#[test]
fn bytes_after_a_request_reach_the_next_read() {
    let items = r#"
fn text(result: Result[Bytes, NetError]) -> String {
    match result { Ok(data) => bytes.to_string_lossy(data), Err(Timeout) => "timeout", Err(_) => "error" }
}
fn path(result: Result[Request, ServerError]) -> String {
    match result { Ok(request) => f"{request.path}[{request.body}]", Err(_) => "no request" }
}
"#;
    assert_output_with(
        items,
        r#"
        let Ok(listener) = listen("127.0.0.1:0") else { return 1; };
        let Ok(address) = tcp_local_addr(listener) else { return 1; };
        let connect = |data: String| -> TcpStream {
            let Ok(client) = tcp_connect(address, 5000) else { panic("no connection"); };
            let _ = tcp_send(client, bytes.from_string(data));
            let _ = tcp_shutdown_write(client);
            let _ = tcp_recv(client, 1, 0);
            client
        };
        let one = "GET /one HTTP/1.1\r\n\r\n";
        let two = "GET /two HTTP/1.1\r\ncontent-length: 1\r\n\r\n2";

        let _a = connect(f"{one}abcdefg");
        let Ok(first) = accept(listener, 5000) else { return 2; };
        println_str(path(read_request(first, 4096, 2000)));
        println_str(text(tcp_recv(first, 2, 2000)));
        println_str(text(async_tcp_recv(first, 3, 2000)));
        println_str(text(tcp_stream_recv(first, 100, 2000)));
        println_str(text(tcp_recv(first, 100, 2000)));

        let _b = connect(f"{one}{two}{one}rest");
        let Ok(second) = accept(listener, 5000) else { return 2; };
        println_str(path(async_read_request(second, 4096, 2000)));
        println_str(path(read_request(second, 4096, 2000)));
        println_str(path(async_read_request(second, 4096, 2000)));
        // The rest is not the answer of a TLS server.
        match tls_connect(second, "localhost", default_tls_config()) {
            Ok(_) => println_str("wrong"),
            Err(ProtocolError) => println_str("protocol error"),
            Err(_) => println_str("other error"),
        };

        // Bytes that nobody reads end with their connection.
        for n in 0..3 {
            let _c = connect(f"{one}lost {n}");
            let Ok(third) = accept(listener, 5000) else { return 2; };
            println_str(path(read_request(third, 4096, 2000)));
            let _ = tcp_close(third);
            let _d = connect("own");
            let Ok(fourth) = accept(listener, 5000) else { return 2; };
            println_str(text(tcp_recv(fourth, 100, 2000)));
        };
        "#,
        &[
            "/one[]",
            "ab",
            "cde",
            "fg",
            "error",
            "/one[]",
            "/two[2]",
            "/one[]",
            "protocol error",
            "/one[]",
            "own",
            "/one[]",
            "own",
            "/one[]",
            "own",
        ],
        0,
    );
}

/// `*place = next(*place)` and `self.part = next(self.part)` hand the old value
/// to the call. When the call panics, the place has no value: a lock can still
/// give it out. The read of a box, a closure or a `dyn` value is a panic then,
/// and other values are empty.
#[test]
fn a_place_that_a_panic_left_empty_panics_or_reads_as_empty() {
    assert_output_with(
        r#"
trait Shape { fn area(self: Self) -> Int; }
struct Square { side: Int }
impl Shape[Square] { fn area(self: Square) -> Int { self.side * self.side } }

enum Chain { Node(Int, Box[Chain]), End }
struct State { cell: Box[Int], chain: Chain, text: String, items: Vec[Int] }
struct Job { names: Map[String, Int], call: Fn(Int) -> Int, shape: dyn Shape, n: Int }

fn next_cell(cell: Box[Int], n: Int) -> Box[Int] { let more = fail(n); let mut c = cell; *c = *c + more; c }
fn next_chain(chain: Chain, n: Int) -> Chain { let more = fail(n); Node(more, box.new_box(chain)) }
fn next_text(text: String, n: Int) -> String { let more = fail(n); f"{text}{more}" }
fn next_items(items: Vec[Int], n: Int) -> Vec[Int] { let more = fail(n); vec.push(items, more) }
fn next_job(job: Job, n: Int) -> Job { let more = fail(n); let mut j = job; j.n = more; j }
fn total(chain: Chain) -> Int { match chain { Node(n, rest) => n + total(*rest), End => 0 } }
fn first(chain: Chain) -> Int { match chain { Node(n, _) => n, End => -1 } }

impl State {
    fn change(&mut self, part: Int) -> () {
        if part == 0 { self.cell = next_cell(self.cell, 1); };
        if part == 1 { self.chain = next_chain(self.chain, 1); };
        if part == 2 { self.text = next_text(self.text, 1); };
        if part == 3 { self.items = next_items(self.items, 1); };
    }
}
fn change_job(job: RefMut[Job]) -> () { *job = next_job(*job, 1); }
fn new_state() -> State {
    State { cell: box.new_box(9), chain: Node(5, box.new_box(End())), text: "text", items: [1, 2] }
}
"#,
        r#"
        let m = new_mutex(new_state());
        for part in 0..4 {
            say(panic.catch(|| -> Int {
                let Ok(guard) = lock(m) else { return 0; };
                let mut g = guard;
                g.value.change(part);
                1
            }));
            let _ = clear_panic(m);
        };
        let Ok(guard) = lock(m) else { return 1; };
        let mut g = guard;
        let s = g.value;
        say(panic.catch(|| -> Int { *s.cell }));
        say(panic.catch(|| -> Int { let mut own = s; *own.cell = 4; *own.cell }));
        say(panic.catch(|| -> Int { if s.cell == box.new_box(1) { 1 } else { 2 } }));
        say(panic.catch(|| -> Int { if s.cell < box.new_box(1) { 1 } else { 2 } }));
        say(panic.catch(|| -> Int { string.len(s.cell.debug()) }));
        say(panic.catch(|| -> Int { string.len(s.cell.clone().debug()) }));
        say(panic.catch(|| -> Int { match json.encode(s.cell) { Ok(_) => 1, Err(_) => 2 } }));
        say(panic.catch(|| -> Int { total(s.chain) }));
        println_str(f"{first(s.chain)} '{s.text}' {s.items.len}");
        g.value = new_state();
        println_int(*g.value.cell + total(g.value.chain));
        unlock_guard(g);

        let names: Map[String, Int] = map.new_map();
        let jobs = new_mutex(Job { names: map.insert(names, "a", 1), call: |n: Int| -> Int { n + 1 }, shape: Square { side: 3 }, n: 7 });
        say(panic.catch(|| -> Int {
            let Ok(guard) = lock(jobs) else { return 0; };
            let mut g = guard;
            change_job(&mut g.value);
            1
        }));
        let _ = clear_panic(jobs);
        let read = |part: Int| -> Int {
            let Ok(guard) = try_lock(jobs) else { return 0; };
            if part == 0 { return (guard.value.call)(1); };
            if part == 1 { return guard.value.shape.area(); };
            map.size(guard.value.names) + guard.value.n
        };
        for part in 0..3 {
            say(panic.catch(|| -> Int { read(part) }));
            let _ = clear_panic(jobs);
        };
        "#,
        &[
            "PANIC", "PANIC", "PANIC", "PANIC", "EMPTY", "EMPTY", "EMPTY", "EMPTY", "EMPTY",
            "EMPTY", "EMPTY", "EMPTY", "0 '' 0", "14", "PANIC", "EMPTY", "EMPTY", "value 0",
        ],
        0,
    );
}

/// The check of an invariant comes after the change, and a panic can leave a place
/// empty. So a `drop` method and a lock whose mark the program removed can show a
/// struct whose invariant is false. This is why `aic check --solver` does not take the invariant of an argument as a fact.
#[test]
fn a_panic_can_leave_a_struct_whose_invariant_is_false() {
    assert_output_with(
        r#"
struct Counter { count: Int } invariant count > 0
impl Drop[Counter] {
    fn drop(self: Counter) -> () effects { concurrency, io } capabilities { concurrency, io } { println_int(self.count); }
}
struct Names { all: Vec[Int], limit: Int } invariant vec_len(all) > 0 && limit > 0
fn longer(names: Names, n: Int) -> Names {
    let more = fail(n);
    Names { all: vec.push(names.all, more), limit: names.limit }
}
fn change(r: RefMut[Names]) -> () { *r = longer(*r, 1); }
fn show(m: Mutex[Names]) -> () effects { concurrency, io } capabilities { concurrency, io } {
    let _ = clear_panic(m);
    match lock(m) {
        Ok(guard) => println_str(f"{vec_len(guard.value.all)} {guard.value.limit}"),
        Err(_) => println_str("wrong"),
    }
}
"#,
        r#"
        let _ = panic.catch(|| -> Int { let mut c = Counter { count: 1 }; c.count = -7; 0 });
        let emptied = new_mutex(Names { all: [1], limit: 1 });
        let _ = panic.catch(|| -> Int {
            let Ok(guard) = lock(emptied) else { return 0; };
            let mut g = guard;
            change(&mut g.value);
            0
        });
        show(emptied);
        let changed = new_mutex(Names { all: [1], limit: 1 });
        let _ = panic.catch(|| -> Int {
            let Ok(guard) = lock(changed) else { return 0; };
            let mut g = guard;
            g.value.limit = -8;
            0
        });
        show(changed);
        "#,
        &["-7", "0 0", "1 -8"],
        0,
    );
}

/// The acceptance of #474: the loop holds each kind of value when it panics.
#[test]
fn ten_thousand_caught_panics_release_everything() {
    let stderr = assert_output_with(
        r#"
fn half(n: Int) -> Int { if n == 0 { 0 } else { half(n - 1) + n / n } }
async fn later(text: String, n: Int) -> Int { string.len(text) + fail(n) }
"#,
        r#"
        let m = new_mutex("start");
        let text = f"shared {1 > 0}";
        let mut caught = 0;
        for i in 0..10000 {
            let result = panic.catch(|| -> Int {
                let own = f"{text} {i}";
                let words = [own, text, f"{own}!"];
                let mut table: Map[String, Int] = map.new_map();
                table = map.insert(table, own, i);
                let keep = |n: Int| -> Int { words.len + n + string.len(own) };
                let Ok(guard) = lock(m) else { return 0; };
                let mut g = guard;
                g.value = f"{own} {map.size(table)}";
                match i % 4 {
                    0 => keep(fail(1)),
                    1 => 1 / (half(40) - 40),
                    2 => io.panic(f"{own} {keep(1)}"),
                    _ => fail(string.len(words[2]) + string.len(g.value)),
                }
            });
            match result {
                Err(info) => { caught = caught + (if string.len(info.message) > 5 { 1 } else { 0 }); },
                Ok(_) => { },
            };
            let _ = clear_panic(m);
        };
        println_int(caught);
        "#,
        &["10000"],
        0,
    );
    assert_eq!(stderr.matches("AICore panic").count(), 10_000);
}

// ---- E1340 and E1341 ----

/// The errors of a program, as `CODE message`.
fn errors(source: &str) -> Vec<String> {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, format!("{PRELUDE}{source}")).expect("write source");
    let front = run_on_compiler_stack("panic_catch", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    let errors = front.diagnostics.iter();
    errors
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|diagnostic| format!("{} {}", diagnostic.code, diagnostic.message))
        .collect()
}

/// Each case is a program without `main`, and the start of each of its errors.
fn check_all(cases: &[(&str, &[&str])]) {
    let found: Vec<Vec<String>> = thread::scope(|scope| {
        let runs = cases.iter().map(|(source, _)| {
            scope.spawn(move || errors(&format!("{source}\nfn main() -> Int {{ 0 }}\n")))
        });
        let runs: Vec<_> = runs.collect();
        runs.into_iter()
            .map(|run| run.join().expect("check a program"))
            .collect()
    });
    for ((source, expected), found) in cases.iter().zip(&found) {
        let matches = found.len() == expected.len()
            && found.iter().zip(*expected).all(|(f, e)| f.starts_with(e));
        assert!(
            matches,
            "{source}\nexpected {expected:#?}\nfound {found:#?}"
        );
    }
}

#[test]
fn no_mutable_reference_reaches_the_body() {
    let direct = "E1340 a closure that captured the `RefMut` 'n' cannot run in 'panic.catch'";
    check_all(&[
        (
            "fn f(n: RefMut[Int]) -> () { let _ = panic.catch(|| { *n = 1; }); }",
            &[direct],
        ),
        // A read does not make it better: another name could change the value.
        (
            "fn f(n: RefMut[Int]) -> Int { match panic.catch(|| *n) { Ok(v) => v, Err(_) => 0 } }",
            &[direct],
        ),
        (
            "fn f() -> Int { let mut x = 1; let n = &mut x; let _ = panic.catch(|| { *n = 2; }); x }",
            &[direct],
        ),
        // A handler for `std.http_server` runs in `panic.catch`, too.
        (
            "fn f(n: RefMut[Int], c: TcpStream) -> () effects { net } capabilities { net } {
                let _ = serve_requests(c, 9, 9, |r: Request| -> ResponseView { *n = 1; text_response(200, r.path) });
             }",
            &[direct],
        ),
        // Through a name, another closure, and both.
        (
            "fn f(n: RefMut[Int]) -> () { let g = || { *n = 1; }; let _ = panic.catch(g); }",
            &[direct],
        ),
        (
            "fn f(n: RefMut[Int]) -> () { let g = || { *n = 1; }; let _ = panic.catch(|| g()); }",
            &[direct],
        ),
        (
            "fn f(n: RefMut[Int], c: Bool) -> () {
                let g = if c { || { *n = 1; } } else { || { } };
                let h = || g();
                let _ = panic.catch(h);
            }",
            &[direct],
        ),
        (
            "fn each(items: Vec[Int], f: Fn(Int) -> () effects { change }) -> () { for i in items { f(i); } }
             fn f(n: RefMut[Int]) -> () {
                let _ = panic.catch(|| each([1, 2], |i: Int| -> () { *n = *n + i; }));
             }",
            &[direct],
        ),
        // Through functions that pass the closure on.
        (
            "fn safe(body: Fn() -> () effects { change }) -> Bool { match panic.catch(body) { Ok(_) => true, Err(_) => false } }
             fn outer(body: Fn() -> () effects { change }) -> Bool { let again = || body(); safe(again) }
             fn f(n: RefMut[Int]) -> Bool { outer(|| { *n = 1; }) }",
            &["E1340 a closure that captured the `RefMut` 'n' cannot run in 'panic.catch', where 'outer' runs it"],
        ),
        (
            "trait Runs { fn run(self: Self, body: Fn() -> () effects { change }) -> (); }
             struct A { }
             struct B { }
             impl Runs[A] { fn run(self: A, body: Fn() -> () effects { change }) -> () { body(); } }
             impl Runs[B] { fn run(self: B, body: Fn() -> () effects { change }) -> () { let _ = panic.catch(body); } }
             fn f(r: dyn Runs, n: RefMut[Int]) -> () { r.run(|| { *n = 1; }); }",
            &["E1340 a closure that captured the `RefMut` 'n' cannot run in 'panic.catch', where 'run' runs it"],
        ),
    ]);
}

#[test]
fn the_body_can_read_references_and_use_its_own() {
    check_all(&[
        (
            "fn f(n: Ref[Int]) -> Int { match panic.catch(|| *n) { Ok(v) => v, Err(_) => 0 } }",
            &[],
        ),
        (
            "fn set(n: RefMut[Int]) -> () { *n = 5; }
             fn f() -> Int {
                match panic.catch(|| { let mut x = 1; set(&mut x); x }) { Ok(v) => v, Err(_) => 0 }
             }",
            &[],
        ),
        // The two ways out of `E1340` that its help names.
        (
            "fn f(n: RefMut[Int]) -> Int {
                let value = &*n;
                match panic.catch(|| *value) { Ok(v) => v, Err(_) => 0 }
             }",
            &[],
        ),
        (
            "fn f(n: RefMut[Int]) -> () {
                let old = *n;
                if let Ok(v) = panic.catch(|| old + 1) { *n = v; };
             }",
            &[],
        ),
        // A function that only calls the closure.
        (
            "fn run(body: Fn() -> () effects { change }) -> () { body(); let _ = panic.catch(|| 1); }
             fn f(n: RefMut[Int]) -> () { run(|| { *n = 1; }); }",
            &[],
        ),
        // Another function with the name.
        (
            "fn catch(body: Fn() -> () effects { change }) -> () { body() }
             fn f(n: RefMut[Int]) -> () { catch(|| { *n = 1; }); }",
            &[],
        ),
    ]);
}

#[test]
fn the_body_changes_no_captured_variable() {
    let change = "E1341 the body of 'panic.catch' cannot";
    check_all(&[
        (
            "fn f() -> Int { let mut n = 1; let _ = panic.catch(|| { n = 2; }); n }",
            &["E1341 the body of 'panic.catch' cannot assign to captured variable 'n'"],
        ),
        (
            "fn f() -> Int { let mut t = Total { sum: 1 }; let _ = panic.catch(|| t.add(2)); t.sum }",
            &["E1341 the body of 'panic.catch' cannot call `&mut self` method 'add' on captured variable 't'"],
        ),
        (
            "fn set(n: RefMut[Int]) -> () { *n = 5; }
             fn f() -> Int { let mut n = 1; let _ = panic.catch(|| set(&mut n)); n }",
            &["E1341 the body of 'panic.catch' cannot mutably borrow captured variable 'n'"],
        ),
        (
            "fn f() -> Int { let mut n = 1; let mut v = [1]; let _ = panic.catch(|| { n = 2; v[0] = 3; }); n + v[0] }",
            &[change, change],
        ),
        // The rule for all closures stays for the others, and for a closure in the
        // body.
        (
            "fn f() -> Int { let mut n = 1; let g = || { n = 2; }; let _ = panic.catch(g); n }",
            &["E1289 closure cannot assign to captured variable 'n'"],
        ),
        (
            "fn f() -> () { let _ = panic.catch(|| { let mut n = 1; let g = || { n = 2; }; g(); }); }",
            &["E1289 closure cannot assign to captured variable 'n'"],
        ),
        // Its own variables are free.
        (
            "fn f() -> () { let _ = panic.catch(|| { let mut t = Total { sum: 1 }; t.add(2); t.sum }); }",
            &[],
        ),
    ]);
}
