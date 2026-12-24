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

/// `fail` panics for every number from 1 on. A lease from 900 on panics in its
/// `drop` method.
const PRELUDE: &str = r#"
import std.concurrent;
import std.fs;
import std.io;
import std.map;
import std.panic;
import std.string;
import std.time;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { concurrency, io }; }
struct Lease { id: Int }
impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { concurrency, io } {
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

fn run_program(source: &str) -> Output {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    fs::write(&file, format!("{PRELUDE}{source}")).expect("write source");
    Command::new(env!("CARGO_BIN_EXE_aic"))
        .arg("run")
        .arg(&file)
        .arg("--check-leaks")
        .current_dir(dir.path())
        .env("AIC_LEAK_TRACE", "1")
        .output()
        .expect("run aic")
}

/// Runs `items` and a `main` with `body`, and compares the lines that it prints.
/// `PANIC` stands for the message of `fail`.
fn assert_output_with(items: &str, body: &str, expected: &[&str], code: i32) -> String {
    let output = run_program(&format!(
        "{items}
fn main() -> Int effects {{ concurrency, fs, io, panic, time }} capabilities {{ concurrency, fs, io, time }} {{
{body}
0
}}
"
    ));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected: Vec<&str> = expected
        .iter()
        .map(|line| {
            if *line == "PANIC" {
                OUT_OF_BOUNDS
            } else {
                line
            }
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
            Err(info) => println_str(f"{info.message}, {info.line > 50}, {info.column > 0}"),
        };
        match panic.catch(|| -> Int { io.panic("") }) {
            Ok(_) => println_str("wrong"),
            Err(info) => println_str(info.message),
        };
        match panic.catch(|| string.repeat("ab", 0 - 1)) {
            Ok(value) => println_str(f"[{value}]"),
            Err(info) => println_str(f"line {info.line}"),
        };
        "#,
        &[
            "value 0",
            "PANIC",
            "x0",
            "body",
            "unit",
            "2",
            "no x, true, true",
            "panic without a message",
            "line 0",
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

#[test]
fn catch_works_inside_itself_in_tasks_and_in_drop() {
    assert_output_with(
        r#"
struct Careful { id: Int }
impl Drop[Careful] {
    fn drop(self: Careful) -> () effects { concurrency, io } {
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
    fn drop(self: Counter) -> () effects { concurrency, io } {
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
        let text = f"shared {m.handle > 0}";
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
            "fn each(items: Vec[Int], f: Fn(Int) -> ()) -> () { for i in items { f(i); } }
             fn f(n: RefMut[Int]) -> () {
                let _ = panic.catch(|| each([1, 2], |i: Int| -> () { *n = *n + i; }));
             }",
            &[direct],
        ),
        // Through functions that pass the closure on.
        (
            "fn safe(body: Fn() -> ()) -> Bool { match panic.catch(body) { Ok(_) => true, Err(_) => false } }
             fn outer(body: Fn() -> ()) -> Bool { let again = || body(); safe(again) }
             fn f(n: RefMut[Int]) -> Bool { outer(|| { *n = 1; }) }",
            &["E1340 a closure that captured the `RefMut` 'n' cannot run in 'panic.catch', where 'outer' runs it"],
        ),
        (
            "trait Runs { fn run(self: Self, body: Fn() -> ()) -> (); }
             struct A { }
             struct B { }
             impl Runs[A] { fn run(self: A, body: Fn() -> ()) -> () { body(); } }
             impl Runs[B] { fn run(self: B, body: Fn() -> ()) -> () { let _ = panic.catch(body); } }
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
            "fn run(body: Fn() -> ()) -> () { body(); let _ = panic.catch(|| 1); }
             fn f(n: RefMut[Int]) -> () { run(|| { *n = 1; }); }",
            &[],
        ),
        // Another function with the name.
        (
            "fn catch(body: Fn() -> ()) -> () { body() }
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
