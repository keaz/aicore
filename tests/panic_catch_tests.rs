//! `panic.catch`: a program goes on after a panic (MEM-T6, #474).
//!
//! The programs run under `liyana run --check-leaks`, which finds a value that a
//! caught panic released twice or never. `Lease` prints when it is dropped.
//! `tests/panic_cleanup_tests.rs` tests what each function releases.

use std::fs;
use std::process::{Command, Output};
use std::thread;

use liyana::diagnostics::Severity;
use tempfile::tempdir;

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

/// `fail` panics for every number from 1 on. A lease from 900 on panics in its
/// `drop` method.
const PRELUDE: &str = r#"
import std.box;
import std.bytes;
import std.concurrent;
import std.fs;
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
    run_with(source, "--check-leaks")
}

fn run_with(source: &str, flag: &str) -> Output {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    fs::write(&file, format!("{PRELUDE}{source}")).expect("write source");
    Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .arg(flag)
        .current_dir(dir.path())
        .env("LIYANA_LEAK_TRACE", "1")
        .output()
        .expect("run aic")
}

/// Runs `items` and a `main` with `body`, and compares the lines that it prints.
/// `PANIC` stands for the message of `fail`, and `EMPTY` for that of a read in a
/// place without a value.
fn assert_output_with(items: &str, body: &str, expected: &[&str], code: i32) -> String {
    let source = with_main(items, body);
    assert_lines(&run_program(&source), expected, code)
}

fn with_main(items: &str, body: &str) -> String {
    format!(
        "{items}
fn main() -> Int effects {{ concurrency, fs, io, net, panic, time }} capabilities {{ concurrency, fs, io, net, time }} {{
{body}
0
}}
"
    )
}

fn assert_lines(output: &Output, expected: &[&str], code: i32) -> String {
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
    // The condition of a type gives a note, with its place in the next line.
    let is_note = |line: &&str| line.starts_with("note[E4003]") || line.starts_with("  --> ");
    let lines: Vec<&str> = stdout.lines().filter(|line| !is_note(line)).collect();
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
        match panic.catch(|| string.repeat("ab", 9223372036854775807)) {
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
enum Link { Next(Box[Int]), End }
struct State { cell: Box[Int], chain: Chain, text: String, items: Vec[Int], link: Link }
struct Job { names: Map[String, Int], call: Fn(Int) -> Int, shape: dyn Shape, n: Int }

fn next_cell(cell: Box[Int], n: Int) -> Box[Int] { let more = fail(n); let mut c = cell; *c = *c + more; c }
fn next_chain(chain: Chain, n: Int) -> Chain { let more = fail(n); Node(more, box.new_box(chain)) }
fn next_text(text: String, n: Int) -> String { let more = fail(n); f"{text}{more}" }
fn next_items(items: Vec[Int], n: Int) -> Vec[Int] { let more = fail(n); vec.push(items, more) }
fn next_job(job: Job, n: Int) -> Job { let more = fail(n); let mut j = job; j.n = more; j }
fn next_link(link: Link, n: Int) -> Link { let more = fail(n); match link { Next(cell) => Next(next_cell(cell, more)), End => link } }
fn total(chain: Chain) -> Int { match chain { Node(n, rest) => n + total(*rest), End => 0 } }
fn first(chain: Chain) -> Int { match chain { Node(n, _) => n, End => -1 } }

impl State {
    fn change(&mut self, part: Int) -> () {
        if part == 0 { self.cell = next_cell(self.cell, 1); };
        if part == 1 { self.chain = next_chain(self.chain, 1); };
        if part == 2 { self.text = next_text(self.text, 1); };
        if part == 3 { self.items = next_items(self.items, 1); };
        if part == 4 { self.link = next_link(self.link, 1); };
    }
}
fn change_job(job: RefMut[Job]) -> () { *job = next_job(*job, 1); }
fn new_state() -> State {
    State { cell: box.new_box(9), chain: Node(5, box.new_box(End())), text: "text", items: [1, 2], link: Next(box.new_box(3)) }
}
"#,
        r#"
        let m = new_mutex(new_state());
        for part in 0..5 {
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
        say(panic.catch(|| -> Int { match Some(s.cell) { Some(_) => 1, None => 2 } }));
        say(panic.catch(|| -> Int { total(s.chain) }));
        say(panic.catch(|| -> Int { match s.link { Next(cell) => *cell, End => 0 } }));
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
            "PANIC", "PANIC", "PANIC", "PANIC", "PANIC", "EMPTY", "EMPTY", "EMPTY", "EMPTY",
            "EMPTY", "EMPTY", "EMPTY", "EMPTY", "value 0", "value 0", "-1 '' 0", "14", "PANIC",
            "EMPTY", "EMPTY", "value 0",
        ],
        0,
    );
}

/// The check of an invariant comes after the change, and a panic can leave a place
/// empty. So a `drop` method and a lock whose mark the program removed can show a
/// struct whose invariant is false. This is why `liyana check --solver` does not take the invariant of an argument as a fact.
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

/// `assert_output_with` with the leak check, without the optimizer, with all of it, and
/// with AddressSanitizer.
fn assert_in_each_build(items: &str, body: &str, expected: &[&str]) {
    for flag in ["--check-leaks", "-O0", "--release", "--asan"] {
        println!("{flag}");
        assert_lines(&run_with(&with_main(items, body), flag), expected, 0);
    }
}

/// The compiler leaves out checks that follow from the condition of a type: `share` has
/// none for 0. So a place that waits for its new value keeps such parts, and only the
/// rest of it is empty. `gone` shows it after a panic, and `back` after no panic.
#[test]
fn a_place_without_its_value_keeps_the_conditions_of_its_types() {
    assert_in_each_build(
        r#"
type Port = Int where 1 <= self && self <= 65535;
newtype Odd = Int where self % 2 == 1;
type Name = String where self.len() > 0;
struct Entry { all: Vec[Int], port: Port, odd: Odd, name: Name }
struct Pair[T] { left: T, all: Vec[Int] }
enum Step { One(Entry), Two(Port, Vec[Int]), Three(Name) }
enum Way { Known(Entry), Open(Int, Vec[Int]) }

fn entry() -> Entry { Entry { all: [1], port: Port(80), odd: Odd(3), name: Name(f"n{1}") } }
fn share(port: Port) -> Int { 100 / port }
fn at_least_one(port: Port) -> Int ensures result >= 1 { port as Int }
fn show(e: Entry) -> String { f"{e.all.len()} {at_least_one(e.port)} {share(e.port)} {e.odd.0} {e.name.len()}" }
fn next(e: Entry, n: Int) -> Entry {
    let more = 10 / n;
    Entry { all: vec.push(e.all, more), port: e.port, odd: e.odd, name: e.name }
}

trait Part[T] {
    fn text(self: T) -> String;
}
struct Owner[T: Part] { part: T }
impl[T: Part] Drop[Owner[T]] {
    fn drop(self: Owner[T]) -> () effects { concurrency, io } capabilities { concurrency, io } { println_str(self.part.text()); }
}

struct Inner { entry: Entry }
impl Inner { fn change(&mut self, n: Int) -> () { self.entry = next(self.entry, n); } }
impl Part[Inner] { fn text(self: Inner) -> String { show(self.entry) } }
impl Part[Entry] { fn text(self: Entry) -> String { show(self) } }
impl Part[Vec[Entry]] { fn text(self: Vec[Entry]) -> String { show(self[0]) } }
impl Part[Box[Entry]] { fn text(self: Box[Entry]) -> String { show(*self) } }
impl Part[Pair[Port]] { fn text(self: Pair[Port]) -> String { f"{self.all.len()} {self.left as Int}" } }
impl Part[Step] {
    fn text(self: Step) -> String {
        match self { One(e) => show(e), Two(p, v) => f"two {p as Int} {v.len()}", Three(name) => f"three {name.len()}" }
    }
}
impl Part[Way] {
    fn text(self: Way) -> String { match self { Known(e) => show(e), Open(n, v) => f"open {n} {v.len()}" } }
}

fn next_step(step: Step, n: Int) -> Step {
    match step {
        One(e) => One(next(e, n)),
        Two(p, v) => Two(p, vec.push(v, 10 / n)),
        Three(name) => if n == 0 { Three(Name(f"{10 / n}")) } else { Three(name) },
    }
}
fn next_way(way: Way, n: Int) -> Way {
    match way { Known(e) => Known(next(e, n)), Open(m, v) => Open(m, vec.push(v, 10 / n)) }
}
fn next_pair(pair: Pair[Port], n: Int) -> Pair[Port] { Pair { left: pair.left, all: vec.push(pair.all, 10 / n) } }

fn change(e: RefMut[Entry], n: Int) -> () { *e = next(*e, n); }
fn change_first(all: RefMut[Vec[Entry]], n: Int) -> () { (*all)[0] = next((*all)[0], n); }
fn change_box(b: RefMut[Box[Entry]], n: Int) -> () { **b = next(**b, n); }
fn change_step(step: RefMut[Step], n: Int) -> () { *step = next_step(*step, n); }
fn change_way(way: RefMut[Way], n: Int) -> () { *way = next_way(*way, n); }
fn change_pair(pair: RefMut[Pair[Port]], n: Int) -> () { *pair = next_pair(*pair, n); }

fn all(n: Int) -> () effects { concurrency, io, panic } capabilities { concurrency, io } {
    let _ = panic.catch(|| -> () { let mut o = Owner { part: entry() }; change(&mut o.part, n); });
    let _ = panic.catch(|| -> () { let mut o = Owner { part: Inner { entry: entry() } }; o.part.change(n); });
    let _ = panic.catch(|| -> () { let mut o = Owner { part: [entry()] }; change_first(&mut o.part, n); });
    let _ = panic.catch(|| -> () { let mut o = Owner { part: box.new_box(entry()) }; change_box(&mut o.part, n); });
    let _ = panic.catch(|| -> () { let mut o = Owner { part: Pair { left: Port(5), all: [1] } }; change_pair(&mut o.part, n); });
    for step in [One(entry()), Two(Port(9), [1]), Three(Name(f"n{2}"))] {
        let _ = panic.catch(|| -> () { let mut o = Owner { part: step }; change_step(&mut o.part, n); });
    };
    let _ = panic.catch(|| -> () { let mut o = Owner { part: Known(entry()) }; change_way(&mut o.part, n); });
}
fn in_a_lock(n: Int) -> () effects { concurrency, io, panic } capabilities { concurrency, io } {
    let m = new_mutex(entry());
    let _ = panic.catch(|| -> () {
        let Ok(guard) = lock(m) else { return };
        let mut g = guard;
        change(&mut g.value, n);
    });
    let _ = clear_panic(m);
    match lock(m) { Ok(guard) => println_str(show(guard.value)), Err(_) => println_str("wrong") };
}
"#,
        r#"
        println_str("gone");
        all(0);
        in_a_lock(0);
        println_str("back");
        all(1);
        in_a_lock(1);
        "#,
        &[
            "gone",
            "0 80 1 3 2",
            "0 80 1 3 2",
            "0 80 1 3 2",
            "0 80 1 3 2",
            "0 5",
            "0 80 1 3 2",
            "two 9 0",
            "three 2",
            "open 0 0",
            "0 80 1 3 2",
            "back",
            "2 80 1 3 2",
            "2 80 1 3 2",
            "2 80 1 3 2",
            "2 80 1 3 2",
            "2 5",
            "2 80 1 3 2",
            "two 9 2",
            "three 2",
            "2 80 1 3 2",
            "2 80 1 3 2",
        ],
    );
}

/// The same for a value with a `drop` method in it, which ends once, an `Option`, a tuple,
/// a value that a closure has, and the frame of an `async fn`.
#[test]
fn an_empty_place_ends_each_value_once_and_keeps_conditions() {
    assert_in_each_build(
        CONDITIONS,
        r#"
        println_str("gone");
        all(0);
        println_str("back");
        all(1);
        "#,
        &[
            "gone",
            "drop 4",
            "1 80 n1, lease 0, 1 80 n1, 5 1",
            "1 80 n1, lease 4, none, 5 1",
            "drop 4",
            "1 80 n1, lease 4, 1 80 n1, 5 0",
            "drop 4",
            "0 80 n1",
            "1 80 n1",
            "back",
            "2 80 n1, lease 4, 1 80 n1, 5 1",
            "drop 4",
            "1 80 n1, lease 4, 2 80 n1, 5 1",
            "drop 4",
            "1 80 n1, lease 4, 1 80 n1, 5 2",
            "drop 4",
            "2 80 n1",
            "1 80 n1",
        ],
    );
    let frame = format!(
        "{CONDITIONS}{}",
        r#"async fn later(n: Int) -> Int { n }
async fn in_a_frame(n: Int) -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let mut o = Owner { entry: entry() };
    let first = await later(1);
    change(&mut o.entry, first);
    let zero = await later(n);
    change(&mut o.entry, zero);
    let last = await later(3);
    last + o.entry.all.len()
}

async fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    println_str(f"{await in_a_frame(1)}");
    await in_a_frame(0)
}
"#
    );
    for flag in ["--check-leaks", "--release"] {
        assert_lines(&run_with(&frame, flag), &["3 80 n1", "6", "0 80 n1"], 1);
    }
}

const CONDITIONS: &str = r#"
type Port = Int where 1 <= self && self <= 65535;
type Name = String where self.len() > 0;
struct Entry { all: Vec[Int], port: Port, name: Name }
struct Own { entry: Entry, lease: Lease }
struct Owner { entry: Entry }
struct Many { own: Own, maybe: Option[Entry], pair: (Port, Vec[Int]) }

fn entry() -> Entry { Entry { all: [1], port: Port(80), name: Name(f"n{1}") } }
fn show(e: Entry) -> String { f"{e.all.len()} {e.port as Int} {e.name}" }
fn next(e: Entry, n: Int) -> Entry { let more = 10 / n; Entry { all: vec.push(e.all, more), port: e.port, name: e.name } }
fn next_own(own: Own, n: Int) -> Own effects { concurrency, io } capabilities { concurrency, io } {
    let more = 10 / n;
    Own { entry: next(own.entry, more), lease: own.lease }
}
fn next_pair(pair: (Port, Vec[Int]), n: Int) -> (Port, Vec[Int]) { (pair.0, vec.push(pair.1, 10 / n)) }
fn next_maybe(maybe: Option[Entry], n: Int) -> Option[Entry] { match maybe { Some(e) => Some(next(e, n)), None => None } }

fn change(e: RefMut[Entry], n: Int) -> () { *e = next(*e, n); }
fn change_own(own: RefMut[Own], n: Int) -> () effects { concurrency, io } capabilities { concurrency, io } { *own = next_own(*own, n); }
fn change_pair(pair: RefMut[(Port, Vec[Int])], n: Int) -> () { *pair = next_pair(*pair, n); }
fn change_maybe(maybe: RefMut[Option[Entry]], n: Int) -> () { *maybe = next_maybe(*maybe, n); }

impl Drop[Owner] {
    fn drop(self: Owner) -> () effects { concurrency, io } capabilities { concurrency, io } { println_str(show(self.entry)); }
}
impl Drop[Many] {
    fn drop(self: Many) -> () effects { concurrency, io } capabilities { concurrency, io } {
        let maybe = match self.maybe { Some(e) => show(e), None => "none" };
        println_str(f"{show(self.own.entry)}, lease {self.own.lease.id}, {maybe}, {self.pair.0 as Int} {self.pair.1.len()}");
    }
}
fn many() -> Many { Many { own: Own { entry: entry(), lease: lease(4) }, maybe: Some(entry()), pair: (Port(5), [1]) } }

fn all(n: Int) -> () effects { concurrency, io, panic } capabilities { concurrency, io } {
    let _ = panic.catch(|| -> () { let mut m = many(); change_own(&mut m.own, n); });
    let _ = panic.catch(|| -> () { let mut m = many(); change_maybe(&mut m.maybe, n); });
    let _ = panic.catch(|| -> () { let mut m = many(); change_pair(&mut m.pair, n); });
    let shared = entry();
    let work = |k: Int| -> () { let mut o = Owner { entry: shared }; change(&mut o.entry, k); };
    let _ = panic.catch(|| work(n));
    println_str(show(shared));
}
"#;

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
            scope.spawn(support::corpus::in_new_thread(move || {
                errors(&format!("{source}\nfn main() -> Int {{ 0 }}\n"))
            }))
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
