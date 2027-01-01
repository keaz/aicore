//! Cleanup of resource handles and last-use transfer at run time (MEM-T3, #471).
//!
//! `Res` holds a map and prints when it is closed, so the expected output of
//! each program states what is closed, how often and in which order. Programs
//! run under `liyana run --check-leaks`: handles that are open at exit, leaked
//! blocks, double releases and uses after a release fail the test.
//!
//! The compile-time side, which moves are errors, is in `ownership_tests.rs`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use tempfile::{tempdir, TempDir};

mod support;

/// `look` and `rename` only use their argument. `take` keeps it in a vector,
/// so it owns the argument and closes it when it returns.
const PRELUDE: &str = r#"
import std.box;
import std.buffer;
import std.bytes;
import std.concurrent;
import std.deque;
import std.io;
import std.map;
import std.net;
import std.probe;
import std.set;
import std.string;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Res { name: String, m: Map[Int, Int] }
impl Drop[Res] {
    fn drop(self: Res) -> () effects { io } capabilities { io } { println_str(f"close {self.name}"); }
}
struct Pair { a: Res, b: Res }

fn open(name: String) -> Res { Res { name: name, m: map.new_map() } }
fn look(r: Res) -> () effects { io } capabilities { io } {
    println_str(f"look {r.name} {map.size(r.m)}");
}
fn rename(r: Res) -> () effects { io } capabilities { io } {
    let same = r;
    println_str(f"rename {same.name}");
}
fn take(r: Res) -> () effects { io } capabilities { io } {
    let held = vec.vec_of(r);
    println_str(f"take {held.len}");
}
fn pass(r: Res) -> Res { r }
fn check(fails: Bool) -> Result[Int, String] { if fails { Err("failed") } else { Ok(1) } }
fn say(result: Result[Int, String]) -> () effects { io } capabilities { io } {
    match result { Ok(n) => println_str(f"ok {n}"), Err(e) => println_str(e) }
}
"#;

fn assert_output(source: &str, expected: &str) {
    let dir = tempdir().expect("tempdir");
    assert_program(dir.path(), &format!("{PRELUDE}{source}"), expected);
}

/// The module `std.probe` of the programs, for ids that are stale and for second names.
const PROBE: &str = include_str!("support/probe.liy");

/// Functions for sockets and processes. A handle `0` is none.
const NET_PRELUDE: &str = r#"
import std.bytes;
import std.concurrent;
import std.io;
import std.net;
import std.option;
import std.panic;
import std.probe;
import std.proc;
import std.string;
import std.time;
import std.tls;
import std.vec;

fn listener() -> TcpListener effects { net } capabilities { net } {
    match tcp_listen("127.0.0.1:0") { Ok(l) => l, Err(_) => listener_of(0) }
}
fn udp() -> UdpSocket effects { net } capabilities { net } {
    match udp_bind("127.0.0.1:0") { Ok(s) => s, Err(_) => udp_of(0) }
}
fn address(l: TcpListener) -> String effects { net } capabilities { net } {
    match tcp_local_addr(l) { Ok(a) => a, Err(_) => "" }
}
fn stream(addr: String) -> TcpStream effects { net } capabilities { net } {
    match tcp_connect(addr, 5000) { Ok(s) => s, Err(_) => stream_of(0) }
}
fn accepted(l: TcpListener) -> TcpStream effects { net } capabilities { net } {
    match tcp_accept(l, 5000) { Ok(s) => s, Err(_) => stream_of(0) }
}
fn child(command: String) -> ProcHandle effects { proc, env } capabilities { proc, env } {
    match proc.spawn(command) { Ok(p) => p, Err(_) => process_of(0) }
}
fn net_error(err: NetError) -> String {
    match err {
        ConnectionClosed => "closed", InvalidInput => "invalid input", Timeout => "timeout",
        Refused => "refused", _ => "other",
    }
}
fn one(ok: Bool) -> Int { if ok { 1 } else { 0 } }
fn joined(started: Result[Task[String], ConcurrencyError]) -> String effects { concurrency } capabilities { concurrency } {
    match started {
        Ok(task) => match join_value(task) { Ok(text) => text, Err(_) => "no result" },
        Err(_) => "no task",
    }
}
"#;

fn assert_net_output(source: &str, expected: &str) {
    let dir = tempdir().expect("tempdir");
    assert_program(dir.path(), &format!("{NET_PRELUDE}{source}"), expected);
}

/// Writes the program and the module `std.probe`, and returns the path of the program. The
/// compiler finds the module when `LIYANA_STD_ROOT` names the folder `std` in `dir`.
fn write_program(dir: &Path, source: &str) -> PathBuf {
    std::fs::create_dir_all(dir.join("std")).expect("make std");
    let probe = format!("{PROBE}{}", tls_files(dir));
    std::fs::write(dir.join("std/probe.liy"), probe).expect("write probe");
    let file = dir.join("main.liy");
    std::fs::write(&file, source).expect("write source");
    file
}

/// Runs `source` in `dir` and compares the lines that it prints.
fn assert_program(dir: &Path, source: &str, expected: &str) {
    assert_program_with(dir, source, expected, &[]);
}

/// Like `assert_program`, with more variables of the environment.
fn assert_program_with(dir: &Path, source: &str, expected: &str, variables: &[(&str, &str)]) {
    let file = write_program(dir, source);
    // Some programs hold more files at the same time than the usual limit.
    let raise = "ulimit -n 8192 2>/dev/null || ulimit -n \"$(ulimit -Hn)\"; exec \"$@\"";
    let output = Command::new("sh")
        .args(["-c", raise, "sh", support::liyana(), "run"])
        .arg(&file)
        .arg("--check-leaks")
        .current_dir(dir)
        .env("LIYANA_STD_ROOT", dir.join("std"))
        .env("LIYANA_LEAK_TRACE", "1")
        .envs(variables.iter().copied())
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected: Vec<&str> = expected.split(';').map(str::trim).collect();
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        expected,
        "stderr={stderr}"
    );
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

#[test]
fn locals_and_unused_results_close_once() {
    assert_output(
        r#"
fn main() -> Int effects { io } capabilities { io } {
    let a = open("a");
    let b = open("b");
    look(a);
    rename(b);
    let c = pass(open("c"));
    let d = c;
    look(d);
    open("statement");
    let _ = open("discarded");
    let e = open("first e");
    let e = open("second e");
    { let e = open("inner e"); look(e); };
    let f = { let kept = open("f"); let gone = open("g"); kept };
    println_str("end");
    0
}
"#,
        "look a 0; rename b; look c 0; close statement; close discarded; look inner e 0; \
         close inner e; close g; end; close f; close second e; close first e; close c; \
         close b; close a",
    );
}

#[test]
fn a_call_closes_what_it_takes_and_nothing_else() {
    assert_output(
        r#"
fn both(a: Res, n: Int, b: Res) -> Int effects { io } capabilities { io } { take(b); look(a); n }
fn call(fails: Bool) -> Result[Int, String] effects { io } capabilities { io } {
    Ok(both(open("a"), check(fails)?, open("b")))
}
fn part(fails: Bool) -> Result[Res, String] { if fails { Err("no part") } else { Ok(open("p2")) } }
fn build(fails: Bool) -> Result[Pair, String] effects { io } capabilities { io } { Ok(Pair { a: open("p1"), b: part(fails)? }) }
fn choose(p: Pair, first: Bool) -> Res effects { io } capabilities { io } { if first { p.a } else { p.b } }
fn id[T](x: T) -> T { x }
fn down(n: Int, r: Res) -> Res { if n == 0 { r } else { down(n - 1, r) } }

fn main() -> Int effects { io } capabilities { io } {
    say(call(true));
    say(call(false));
    match build(true) { Ok(p) => look(p.a), Err(e) => println_str(e) };
    match build(false) { Ok(p) => take(p.b), Err(e) => println_str(e) };
    let chosen = choose(Pair { a: open("c1"), b: open("c2") }, false);
    look(id(id(open("generic"))));
    look(Pair { a: open("f1"), b: open("f2") }.b);
    take(Pair { a: open("g1"), b: open("g2") }.b);
    let deep = down(5, open("recursive"));
    println_str("end");
    0
}
"#,
        "close a; failed; take 1; close b; look a 0; close a; ok 1; \
         close p1; no part; take 1; close p2; close p1; close c1; \
         look generic 0; close generic; look f2 0; close f1; close f2; \
         take 1; close g2; close g1; end; close recursive; close c2",
    );
}

#[test]
fn a_handle_moved_on_one_branch_closes_on_the_others() {
    assert_output(
        r#"
fn branch(moves: Bool) -> () effects { io } capabilities { io } {
    let r = open("r");
    let s = open("s");
    if moves { take(r); } else { look(r); };
    println_str("joined");
}
fn arms(n: Int) -> () effects { io } capabilities { io } {
    let p = Pair { a: open("pa"), b: open("pb") };
    match n { 0 => take(p.a), 1 => take(p.b), _ => () };
    println_str("matched");
}
fn guarded(o: Option[Int]) -> () effects { io } capabilities { io } {
    let r = open("g");
    match o { Some(v) if v > 5 => take(r), Some(_) => look(r), None => () };
    println_str("guarded");
}
fn nested(a: Bool, b: Bool) -> () effects { io } capabilities { io } {
    let r = open("n");
    if a { if b { take(r); } else { () }; } else { let keep = r; look(keep); };
    println_str("nested");
}
fn value(first: Bool) -> Res effects { io } capabilities { io } {
    let x = open("x");
    let y = open("y");
    if first { x } else { y }
}
fn main() -> Int effects { io } capabilities { io } {
    branch(true); branch(false);
    arms(0); arms(1); arms(2);
    guarded(Some(9)); guarded(Some(1)); guarded(None());
    nested(true, true); nested(true, false); nested(false, true);
    look(value(true));
    take(value(false));
    0
}
"#,
        "take 1; close r; joined; close s; look r 0; joined; close s; close r; \
         take 1; close pa; matched; close pb; take 1; close pb; matched; close pa; \
         matched; close pa; close pb; take 1; close g; guarded; look g 0; guarded; close g; \
         guarded; close g; take 1; close n; nested; nested; close n; look n 0; close n; nested; \
         close y; look x 0; close x; close x; take 1; close y",
    );
}

#[test]
fn early_exits_close_what_is_still_owned() {
    assert_output(
        r#"
fn question(fails: Bool) -> Result[Int, String] effects { io } capabilities { io } {
    let r = open("q1");
    let s = open("q2");
    take(s);
    let n = check(fails)?;
    take(r);
    Ok(n)
}
fn returns(early: Bool) -> Int effects { io } capabilities { io } {
    let r = open("r");
    if early { return 1; } else { () };
    take(r);
    println_str("late");
    2
}
fn unwrap(fails: Bool) -> Result[Res, String] effects { io } capabilities { io } {
    let outer = open("outer");
    let inner = (if fails { Err("bad") } else { Ok(open("inner")) })?;
    Ok(inner)
}
fn main() -> Int effects { io } capabilities { io } {
    say(question(true)); say(question(false));
    print_int(returns(true)); print_int(returns(false));
    match unwrap(true) { Ok(r) => look(r), Err(e) => println_str(e) };
    match unwrap(false) { Ok(r) => look(r), Err(e) => println_str(e) };
    0
}
"#,
        "take 1; close q2; close q1; failed; take 1; close q2; take 1; close q1; ok 1; \
         close r; 1; take 1; close r; late; 2; close outer; bad; close outer; look inner 0; \
         close inner",
    );
}

#[test]
fn loops_close_the_handles_of_every_round() {
    assert_output(
        r#"
fn refill(n: Int) -> () effects { io } capabilities { io } {
    let mut r = open("l0");
    let mut i = 0;
    while i < n {
        i = i + 1;
        if i == 2 { continue; } else { () };
        take(r);
        r = open(f"l{i}");
    };
    println_str("refilled");
}
fn leave(moves: Bool) -> () effects { io } capabilities { io } {
    let r = open("b");
    while true {
        if moves { take(r); break; } else { () };
        break;
    };
    println_str("left");
}
fn main() -> Int effects { io } capabilities { io } {
    refill(0); refill(3);
    leave(true); leave(false);
    let mut round = 0;
    let mut current = open("c0");
    loop {
        round = round + 1;
        current = open(f"c{round}");
        let own = open(f"t{round}");
        if round == 2 { break; } else { () };
    };
    look(current);
    let result = loop { let kept = open("kept"); let gone = open("gone"); break kept; };
    'outer: while true {
        let o = open("o");
        while true { let n = open("n"); break 'outer; };
    };
    let v = [open("v0"), open("v1"), open("v2"), open("v3")];
    for r in v {
        if r.name == "v1" { continue; } else { () };
        if r.name == "v2" { break; } else { () };
        look(r);
    };
    println_str("end");
    0
}
"#,
        "refilled; close l0; take 1; close l0; take 1; close l1; refilled; close l3; \
         take 1; close b; left; left; close b; \
         close c0; close t1; close c1; close t2; look c2 0; close gone; close n; close o; \
         look v0 0; close v0; close v1; close v2; close v3; end; close kept; close c2",
    );
}

#[test]
fn parts_of_a_value_close_with_their_new_owner() {
    assert_output(
        r#"
struct Deep { p: Pair, o: Option[Res] }
enum Slot { Held(Res), Two(Res, Int), Empty }
fn main() -> Int effects { io } capabilities { io } {
    let p = Pair { a: open("pa"), b: open("pb") };
    take(p.a);
    look(p.b);
    let t = (open("t0"), open("t1"));
    take(t.1);
    let (u0, u1) = (open("u0"), open("u1"));
    let o: Option[Res] = Some(open("option"));
    let e = Held(open("held"));
    let w = Two(open("two"), 3);
    let r: Result[Res, Res] = Err(open("error"));
    match w { Two(r, n) => { print_int(n); take(r); }, _ => () };
    match e { Held(r) => look(r), Two(r, _) => take(r), Empty => () };
    match o { Some(r) => take(r), None => () };
    match r { Ok(r) => take(r), Err(r) => look(r) };
    let d = Deep { p: Pair { a: open("da"), b: open("db") }, o: Some(open("do")) };
    match d.o { Some(r) => look(r), None => () };
    take(d.p.b);
    println_str("end");
    0
}
"#,
        "take 1; close pa; look pb 0; take 1; close t1; 3; take 1; close two; look held 0; \
         take 1; close option; look error 0; look do 0; take 1; close db; end; close da; \
         close do; close error; close held; close u1; close u0; close t0; close pb",
    );
}

#[test]
fn assignments_and_mutable_methods_close_what_they_replace() {
    assert_output(
        r#"
struct Slot { r: Res, n: Int }
struct Pool { items: Vec[Res], spare: Option[Res] }
impl Pool {
    fn add(&mut self, r: Res) -> () { self.items = vec.push(self.items, r); }
    fn set_spare(&mut self, r: Res) -> () effects { io } capabilities { io } { self.spare = Some(r); }
    fn count(self) -> Int { self.items.len }
    fn drain(self) -> Vec[Res] { self.items }
}
fn main() -> Int effects { io } capabilities { io } {
    let mut s = Slot { r: open("s0"), n: 1 };
    s.r = open("s1");
    println_str("assigned");
    s.n = s.n + 1;
    take(s.r);
    s.r = open("s2");
    let moved = s;
    look(moved.r);
    let mut p = Pool { items: vec.new_vec(), spare: None() };
    p.add(open("p1"));
    p.add(open("p2"));
    p.set_spare(open("spare1"));
    p.set_spare(open("spare2"));
    print_int(p.count());
    let items = p.drain();
    print_int(items.len);
    println_str("end");
    0
}
"#,
        "close s0; assigned; take 1; close s1; look s2 0; close spare1; 2; 2; end; \
         close p1; close p2; close spare2; close s2",
    );
}

/// A skipped slot can still own a string after the snapshot that needed it has gone.
#[test]
fn a_deque_reclaims_skipped_strings_after_a_snapshot() {
    assert_output(
        r#"
fn half() -> Deque[String] effects { io } capabilities { io } {
    let mut d: Deque[String] = deque.new_deque();
    for i in 0..16 { d = deque.push_back(d, f"word {i}"); };
    let saved = d;
    for i in 0..8 {
        let (item, rest) = deque.pop_front(d);
        if item != Some(f"word {i}") { return deque.new_deque(); };
        d = rest;
    };
    let (first, _) = deque.pop_front(saved);
    match first { Some(s) => println_str(s), None => println_str("missing") };
    d
}
fn main() -> Int effects { io } capabilities { io } {
    let mut d = half();
    d = deque.push_back(d, "word 16");
    for i in 8..80 {
        let (item, rest) = deque.pop_front(d);
        if item != Some(f"word {i}") { return 1; };
        d = deque.push_back(rest, f"word {i + 9}");
    };
    let (last, _) = deque.pop_back(d);
    match last { Some(s) => println_str(s), None => println_str("missing") };
    0
}
"#,
        "word 0; word 88",
    );
}

#[cfg(unix)]
#[test]
fn deque_views_drop_every_owner_on_return_and_panic() {
    let dir = tempdir().expect("tempdir");
    let body = r#"
fn leave(reverse: Bool) -> Int effects { io, panic } capabilities { io } {
    let mut d: Deque[Res] = deque.new_deque();
    for i in 0..3 {
        let r = open(f"item {i}");
        d = if reverse { deque.push_front(d, r) } else { deque.push_back(d, r) };
    };
    let (first, rest) = if reverse { deque.pop_back(d) } else { deque.pop_front(d) };
    match first { Some(r) => take(r), None => panic("empty") };
    let (last, kept) = if reverse { deque.pop_front(rest) } else { deque.pop_back(rest) };
    match last { Some(r) => take(r), None => panic("empty") };
    if reverse { panic("stopped"); };
    return deque.deque_len(kept);
}
fn main() -> Int effects { io, panic } capabilities { io } {
    print_int(leave(false));
    println_str(match panic.catch(|| leave(true)) { Ok(_) => "missing panic", Err(info) => info.message });
    0
}
"#;
    let program = format!("import std.panic;\n{PRELUDE}{body}");
    assert_program(
        dir.path(),
        &program,
        "take 1; close item 0; take 1; close item 2; close item 1; 1; \
         take 1; close item 0; take 1; close item 2; close item 1; stopped",
    );
}

#[test]
fn vectors_and_deques_own_their_elements() {
    assert_output(
        r#"
fn main() -> Int effects { io } capabilities { io } {
    let mut v = [open("a"), open("b"), open("c")];
    match vec.get(v, 1) { Some(r) => look(r), None => () };
    println_str("set");
    v = vec.set(v, 1, open("B"));
    v[0] = open("A");
    println_str("pop");
    v = vec.pop(v);
    println_str("insert");
    v = vec.insert(v, 0, open("z"));
    v = vec.remove_at(v, 1);
    v = vec.reverse(v);
    let w = vec.append(v, vec.vec_of(open("w")));
    for r in w { look(r); };
    println_str("deque");
    let mut d: Deque[Res] = deque.new_deque();
    d = deque.push_back(d, open("d1"));
    d = deque.push_back(d, open("d2"));
    d = deque.push_front(d, open("d0"));
    let (first, rest) = deque.pop_front(d);
    match first { Some(r) => take(r), None => () };
    let (last, others) = deque.pop_back(rest);
    println_str("end");
    0
}
"#,
        "look b 0; set; close b; close a; pop; close c; insert; close A; look B 0; close B; \
         look z 0; close z; look w 0; close w; deque; take 1; close d0; end; close d1; close d2",
    );
}

#[test]
fn closures_and_trait_objects_own_what_they_hold() {
    assert_output(
        r#"
trait Shape { fn area(self: Self) -> Int effects { io }; }
struct Square { r: Res, n: Int }
impl Shape[Square] { fn area(self: Square) -> Int { self.n + map.size(self.r.m) } }
fn call(f: Fn() -> Int effects { io }) -> Int effects { io } capabilities { io } { f() }
fn sum(shapes: Vec[dyn Shape]) -> Int effects { io } capabilities { io } {
    let mut total = 0;
    for s in shapes { total = total + s.area(); };
    total
}
fn counter(r: Res) -> (Fn() -> Int effects { io }) capabilities { io } { || -> Int { map.size(r.m) + 1 } }
fn main() -> Int effects { io } capabilities { io } {
    let a = open("a");
    let f = || -> Int { map.size(a.m) };
    let g = f;
    print_int(f() + call(f) + g());
    if true {
        let b = open("b");
        let h = || -> Int { map.size(b.m) + 1 };
        print_int(call(h));
    } else { () };
    print_int(counter(open("returned"))());
    let first: dyn Shape = Square { r: open("d1"), n: 4 };
    print_int(first.area());
    let shapes: Vec[dyn Shape] = vec.push(vec.vec_of(first), Square { r: open("d2"), n: 5 });
    print_int(sum(shapes));
    println_str("end");
    0
}
"#,
        "0; 1; close b; 1; close returned; 4; 9; end; close d2; close d1; close a",
    );
}

#[test]
fn async_frames_close_what_they_own() {
    assert_output(
        r#"
async fn small(n: Int) -> Int { n + 1 }
async fn work(r: Res, n: Int) -> Int effects { io } capabilities { io } {
    look(r);
    let extra = open(f"extra{n}");
    let v = await small(n);
    println_str("resumed");
    take(extra);
    v
}
async fn give(r: Res) -> Res { await small(1); r }
async fn branch(moves: Bool) -> Int effects { io } capabilities { io } {
    let r = open("r");
    if moves { take(r); } else { () };
    let n = await small(2);
    println_str("after");
    n
}
async fn main() -> Int effects { io } capabilities { io } {
    print_int(await work(open("w1"), 1));
    let never_awaited = work(open("w2"), 2);
    let given = await give(open("given"));
    look(given);
    print_int(await branch(true));
    print_int(await branch(false));
    let future = work(open("w3"), 3);
    let moved = future;
    print_int(await moved);
    println_str("end");
    0
}
"#,
        "look w1 0; resumed; take 1; close extra1; close w1; 2; look given 0; take 1; close r; \
         after; 3; after; close r; 3; look w3 0; resumed; take 1; close extra3; close w3; 4; \
         end; close given; close w2",
    );
}

#[test]
fn concurrency_values_close_with_their_last_owner() {
    assert_output(
        r#"
fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let shared = arc_new(open("arc"));
    let second = arc_clone(shared);
    match arc_get(second) { Ok(r) => look(r), Err(_) => println_str("no arc") };
    let guarded = new_mutex(open("m1"));
    match lock(guarded) {
        Ok(guard) => { look(guard_value(guard)); unlock_guard(guard_set(guard, open("m2"))); },
        Err(_) => println_str("no lock"),
    };
    println_str("unlocked");
    let rw = new_rwlock(open("rw"));
    match read_lock(rw) { Ok(r) => look(r), Err(_) => println_str("no read") };
    let (tx, rx): (Sender[Res], Receiver[Res]) = buffered_channel(2);
    match send(tx, open("sent")) { Ok(_) => (), Err(_) => println_str("not sent") };
    match recv(rx) { Ok(r) => take(r), Err(_) => println_str("not received") };
    let _ = close_sender(tx);
    let _ = close_receiver(rx);
    let counts: Map[Int, Int] = map.insert(map.new_map(), 1, 5);
    let task = spawn_named("worker", || -> Int { map.size(counts) + 1 });
    match join_value(task) { Ok(v) => print_int(v), Err(_) => println_str("not joined") };
    println_str("end");
    0
}
"#,
        "look arc 0; look m1 0; close m1; unlocked; look rw 0; take 1; close sent; 2; end; \
         close rw; close m2; close arc",
    );
}

#[test]
fn the_last_copy_closes_a_channel_or_a_lock() {
    // The queue is read to its end after the last sender, and is closed with
    // the last receiver. A guard whose value went away closes its lock.
    assert_output(
        r#"
fn sends(tx: Sender[Res], name: String) -> () effects { io, concurrency } capabilities { io, concurrency } {
    match send(tx, open(name)) { Ok(_) => (), Err(_) => println_str(f"not sent {name}") };
}
fn receives(rx: Receiver[Res]) -> () effects { io, concurrency } capabilities { io, concurrency } {
    match recv(rx) { Ok(r) => println_str(f"got {r.name}"), Err(Closed) => println_str("closed"), Err(_) => println_str("other") };
}
fn half() -> Receiver[Res] effects { io, concurrency } capabilities { io, concurrency } {
    let (tx, rx): (Sender[Res], Receiver[Res]) = buffered_channel(4);
    let second = tx;
    sends(tx, "one");
    sends(second, "two");
    rx
}
fn other_half() -> Sender[Res] effects { io, concurrency } capabilities { io, concurrency } {
    let (tx, rx): (Sender[Res], Receiver[Res]) = buffered_channel(4);
    sends(tx, "left");
    println_str("back");
    tx
}
fn locks() -> Mutex[Res] effects { io, concurrency } capabilities { io, concurrency } {
    let m = new_mutex(open("m"));
    let other = new_mutex(open("n"));
    match lock(m) {
        Ok(guard) => println_str(f"locked {guard.value.name}"),
        Err(_) => println_str("no lock"),
    };
    match try_lock(m) {
        Ok(guard) => { let next = guard_set(guard, open("m2")); println_str(f"set {next.value.name}"); },
        Err(_) => println_str("no lock"),
    };
    m
}
fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let rx = half();
    receives(rx); receives(rx); receives(rx);
    let tx = other_half();
    sends(tx, "late");
    println_str("locks");
    let m = locks();
    match lock(m) { Ok(guard) => { let r = guard.value; println_str(f"took {r.name}") }, Err(_) => println_str("no lock") };
    match lock(m) { Ok(guard) => println_str("again"), Err(Closed) => println_str("closed"), Err(_) => println_str("other") };
    let rw = new_rwlock(open("rw"));
    let rw2 = rw;
    match read_lock(rw) { Ok(r) => look(r), Err(_) => println_str("no read") };
    match write_lock(rw2) { Ok(g) => look(g.value), Err(_) => println_str("no write") };
    println_str("end");
    0
}
"#,
        "got one; close one; got two; close two; closed; back; close left; close late; \
         not sent late; locks; locked m; set m2; close m; close n; took m2; close m2; closed; \
         look rw 0; look rw 0; end; close rw",
    );
}

/// A function value borrows data when its result cannot hold it (#621). A sender is no data: it
/// goes over, so its channel closes at the same place whatever the result is.
#[test]
fn a_function_value_takes_what_a_program_can_see_ending() {
    assert_output(
        r#"
struct Holder[T] { value: T, name: String }
fn line() -> (Sender[Int], Receiver[Int]) effects { io, concurrency } capabilities { io, concurrency } {
    match try_channel() { Ok(both) => both, Err(_) => line() }
}
fn state(rx: Receiver[Int]) -> String effects { io, concurrency } capabilities { io, concurrency } {
    match try_recv(rx) { Ok(n) => f"value {n}", Err(Closed) => "closed", Err(Empty) => "open", Err(_) => "other" }
}
fn count_in[T](items: Vec[T], f: Fn(T) -> Bool) -> Int { vec.count(items, f) }
fn count_loop[T, effect E](items: Vec[T], f: Fn(T) -> Bool effects { E }) -> Int effects { E } {
    let mut n = 0;
    for item in items { if f(item) { n += 1; }; };
    n
}
fn field[T](h: Holder[T], f: Fn(T) -> Bool) -> Bool { f(h.value) }
fn moved[T, effect E](item: T, f: Fn(T) -> Bool, look: Fn() -> String effects { E }) -> String effects { E } {
    let other = item;
    let third = if f(other) { look() } else { "" };
    f"{third} {look()}"
}
fn yes(tx: Sender[Int]) -> Bool { true }
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let (tx1, rx1) = line();
    let f = yes;
    if f(tx1) { println_str(state(rx1)); };
    let (tx2, rx2) = line();
    let g = |tx: Sender[Int]| -> Bool { true };
    if g(tx2) { println_str(state(rx2)); };
    let (tx3, rx3) = line();
    let list = [tx3, tx3];
    let n3 = vec.count(list, yes);
    println_str(f"{n3} {state(rx3)}");
    let (tx4, rx4) = line();
    let n4 = count_in([tx4], yes);
    println_str(f"{n4} {state(rx4)}");
    let (tx5, rx5) = line();
    let (tx6, rx6) = line();
    let n5 = count_loop([tx5, tx6], |tx: Sender[Int]| -> Bool { println_str(f"{state(rx5)} {state(rx6)}"); true });
    println_str(f"{n5} {state(rx5)} {state(rx6)}");
    let (tx7, rx7) = line();
    if field(Holder { value: tx7, name: f"name {n5}" }, yes) { println_str(state(rx7)); };
    let (tx8, rx8) = line();
    println_str(moved(tx8, yes, || state(rx8)));
    let texts = count_in(["a", f"b{n5}"], |text: String| -> Bool { text.len() == 2 });
    let seen = |r: Res| -> Bool { println_str(f"seen {r.name}"); true };
    let a = open("a");
    if seen(a) { println_int(texts); };
    0
}
"#,
        "closed; closed; 2 open; 1 closed; open open; closed open; 2 closed closed; closed; \
         closed closed; seen a; close a; 1",
    );
}

#[test]
fn a_channel_closes_with_its_last_copy_in_another_thread() {
    // Only the worker has the receiver, and it stops when `tx` is gone.
    assert_output(
        r#"
fn worker(rx: Receiver[Res], done: Sender[Int]) -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let mut n = 0;
    loop { match recv(rx) { Ok(r) => { n = n + 1; }, Err(_) => { break; } }; };
    match send(done, n) { Ok(_) => n, Err(_) => -1 }
}
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let (done, results): (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let started = {
        let (tx, rx): (Sender[Res], Receiver[Res]) = buffered_channel(4);
        let started = try_spawn(|| -> Int { worker(rx, done) });
        for i in 0..3 { match send(tx, open(f"r{i}")) { Ok(_) => (), Err(_) => println_str("not sent") }; };
        started
    };
    match recv(results) { Ok(n) => print_int(n), Err(_) => println_str("no result") };
    match started { Ok(task) => match join_value(task) { Ok(n) => print_int(n), Err(_) => println_str("not joined") }, Err(_) => println_str("not started") };
    0
}
"#,
        "close r0; close r1; close r2; 3; 3",
    );
}

#[test]
fn a_guard_gives_its_lock_back_on_every_way_out() {
    assert_output(
        r#"
fn add(log: Mutex[Vec[Int]], value: Int) -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let mut guard = lock(log)?;
    guard.value = vec.push(guard.value, value);
    let n = guard.value.len;
    unlock_guard(guard);
    Ok(n)
}
fn early(log: Mutex[Vec[Int]]) -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let mut guard = lock(log)?;
    guard.value = vec.push(guard.value, 100);
    let Err(e) = add_none() else { return Ok(0); };
    Err(e)
}
fn add_none() -> Result[Int, ConcurrencyError] { Err(Timeout()) }
fn put(names: Mutex[Map[String, String]], name: String) -> Int effects { concurrency } capabilities { concurrency } {
    match lock(names) {
        Ok(g) => {
            let next = map.insert(g.value, name, name);
            let n = map.size(next);
            unlock_guard(guard_set(g, next));
            n
        },
        Err(_) => -1,
    }
}
fn peek(g: MutexGuard[Vec[Int]]) -> Int { g.value.len }
fn held(m: Mutex[Res]) -> Option[MutexGuard[Res]] effects { io, concurrency } capabilities { io, concurrency } {
    match lock(m) { Ok(g) => Some(g), Err(_) => None() }
}
fn state[T](m: Mutex[T]) -> String effects { concurrency } capabilities { concurrency } {
    match try_lock(m) { Ok(_) => "free", Err(Timeout) => "held", Err(Closed) => "closed", Err(_) => "other" }
}
struct Desk { guard: MutexGuard[Res], n: Int }
fn cond(m: Mutex[Res], takes: Bool) -> () effects { io, concurrency } capabilities { io, concurrency } {
    match lock(m) {
        Ok(g) => {
            if takes { let r = vec.vec_of(g.value); println_str(f"took {r.len}"); } else { println_str("left"); };
        },
        Err(_) => println_str("no lock"),
    }
}
fn main() -> Int effects { io, concurrency, env } capabilities { io, concurrency, env } {
    let log = new_mutex([1]);
    match add(log, 2) { Ok(n) => print_int(n), Err(_) => println_str("no") };
    match early(log) { Ok(n) => print_int(n), Err(_) => println_str("early") };
    match add(log, 3) { Ok(n) => print_int(n), Err(_) => println_str("no") };
    match lock(log) { Ok(g) => { let n = peek(g); let s = state(log); println_str(f"{n} {s}"); }, Err(_) => println_str("no") };
    println_str(state(log));
    let names: Mutex[Map[String, String]] = new_mutex(map.new_map());
    print_int(put(names, "a")); print_int(put(names, "b")); print_int(put(names, "a"));
    let one = new_mutex(open("one"));
    match held(one) { Some(g) => { let desk = Desk { guard: g, n: 1 }; let list = [desk]; println_str(f"{list.len} {state(one)}"); }, None => println_str("none") };
    println_str(state(one));
    cond(one, false);
    println_str(state(one));
    cond(one, true);
    println_str(state(one));
    let rw = new_rwlock(open("rw"));
    let ok = match write_lock(rw) { Ok(g) => { let mut h = g; h.value = open("rw2"); let blocked = try_new_mutex(1); true }, Err(_) => false };
    match read_lock(rw) { Ok(r) => println_str(f"{ok} {r.name}"), Err(_) => println_str("no read") };
    println_str("end");
    0
}
"#,
        "2; early; 4; 4 held; free; 1; 2; 2; 1 held; free; left; free; took 1; close one; \
         closed; close rw; true rw2; end; close rw2",
    );
}

/// A part that moved out of a guard and came back leaves the lock open (#745). The lock
/// closes only when a part is still away at the end of the guard.
#[test]
fn a_guard_whose_parts_came_back_opens_its_lock() {
    assert_output(
        r#"
struct Inner { m: Map[Int, String], n: Int }
struct Store { m: Map[Int, String], names: Set[String], inner: Inner, boxed: Box[Inner], maybe: Option[Map[Int, String]], rev: Int }

fn store() -> Store {
    Store {
        m: map.insert(map.new_map(), 1, "old"),
        names: set.new_set(),
        inner: Inner { m: map.new_map(), n: 0 },
        boxed: box.new_box(Inner { m: map.new_map(), n: 0 }),
        maybe: Some(map.new_map()),
        rev: 1,
    }
}
fn state(s: Mutex[Store]) -> String effects { concurrency } capabilities { concurrency } {
    match concurrent.try_lock(s) {
        Ok(g) => f"open {map.size(g.value.m)} {map.size(g.value.inner.m)} {set.set_size(g.value.names)}",
        Err(Closed) => "closed",
        Err(_) => "other",
    }
}
fn step(fails: Bool) -> Result[Int, ConcurrencyError] { if fails { Err(Timeout()) } else { Ok(1) } }
fn use_up(m: Map[Int, String]) -> Int { let list = [m]; list.len() }

fn field(s: Mutex[Store]) -> () effects { concurrency } capabilities { concurrency } {
    let Ok(held) = concurrent.lock(s) else { return () };
    let mut g = held;
    g.value.m = map.insert(g.value.m, 2, "new");
    g.value.names = set.add(g.value.names, "a");
    g.value.rev += 1;
}
fn deep(s: Mutex[Store]) -> () effects { concurrency } capabilities { concurrency } {
    let Ok(held) = concurrent.lock(s) else { return () };
    let mut g = held;
    g.value.inner.m = map.insert(g.value.inner.m, 2, "new");
    g.value.inner = Inner { m: map.insert(g.value.inner.m, 3, "more"), n: 1 };
    let old = g.value.inner.m;
    g.value.inner = Inner { m: old, n: 2 };
}
fn both(s: Mutex[Store], back: Bool) -> () effects { concurrency } capabilities { concurrency } {
    let Ok(held) = concurrent.lock(s) else { return () };
    let mut g = held;
    let a = g.value.m;
    let b = g.value.inner.m;
    g.value.m = b;
    if back { g.value.inner.m = a; };
}
fn early(s: Mutex[Store], fails: Bool) -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let Ok(held) = concurrent.lock(s) else { return Ok(0) };
    let mut g = held;
    let away = g.value.m;
    let n = step(fails)?;
    g.value.m = away;
    Ok(n)
}
fn after(s: Mutex[Store]) -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let mut g = concurrent.lock(s)?;
    g.value.m = map.insert(g.value.m, 5, "x");
    step(true)
}
fn loops(s: Mutex[Store], back: Bool) -> () effects { concurrency } capabilities { concurrency } {
    let Ok(held) = concurrent.lock(s) else { return () };
    let mut g = held;
    let mut seen = 0;
    for i in [1, 2, 3] {
        g.value.m = map.insert(map.new_map(), i, "x");
        seen += use_up(g.value.m);
    }
    if back { g.value.m = map.new_map(); };
}
fn whole(s: Mutex[Store]) -> () effects { concurrency } capabilities { concurrency } {
    let Ok(held) = concurrent.lock(s) else { return () };
    let mut g = held;
    let _ = use_up(g.value.m);
    g.value = store();
}
fn through(g: RefMut[MutexGuard[Store]]) -> () { g.value.m = map.insert(g.value.m, 7, "ref"); }
fn by_ref(s: Mutex[Store]) -> () effects { concurrency } capabilities { concurrency } {
    let Ok(held) = concurrent.lock(s) else { return () };
    let mut g = held;
    through(&mut g);
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let s = concurrent.new_mutex(store());
    field(s); println_str(state(s));
    deep(s); println_str(state(s));
    both(s, true); println_str(state(s));
    let _ = early(s, false); println_str(state(s));
    let _ = after(s); println_str(state(s));
    loops(s, true); println_str(state(s));
    whole(s); println_str(state(s));
    by_ref(s); println_str(state(s));
    println_str("away");
    let t = concurrent.new_mutex(store()); both(t, false); println_str(state(t));
    let u = concurrent.new_mutex(store()); let _ = early(u, true); println_str(state(u));
    let v = concurrent.new_mutex(store()); loops(v, false); println_str(state(v));
    let rw = concurrent.new_rwlock(store());
    if true {
        let Ok(held) = concurrent.write_lock(rw) else { return 1 };
        let mut g = held;
        g.value.m = map.insert(g.value.m, 2, "new");
    }
    println_str(f"rwlock {concurrent.read_lock(rw).is_ok()}");
    0
}
"#,
        "open 2 0 1; open 2 2 1; open 2 2 1; open 2 2 1; open 3 2 1; open 0 2 1; open 1 0 0; \
         open 2 0 0; away; closed; closed; closed; rwlock true",
    );
}

#[test]
fn a_drop_method_on_a_handle_type_runs_for_its_owner() {
    // The second `drop` closes nothing, so the map closes after it.
    assert_output(
        r#"
struct Holder { m: Map[Int, String], n: Int }
impl Drop[Map[Int, String]] {
    fn drop(self: Map[Int, String]) -> () effects { io } capabilities { io } {
        println_str(f"map {map.size(self)}");
        if map.size(self) == 1 { map.close_map(self); };
    }
}
impl Holder {
    fn swap(&mut self) -> Map[Int, String] { let old = self.m; self.m = map.new_map(); old }
}
fn main() -> Int effects { io } capabilities { io } {
    let one: Map[Int, String] = map.insert(map.new_map(), 1, "a");
    let mut h = Holder { m: map.insert(map.insert(map.new_map(), 1, "a"), 2, "b"), n: 1 };
    let old = h.swap();
    map.insert(h.m, 1, "c");
    let closed: Map[Int, String] = map.new_map();
    map.close_map(closed);
    println_str("end");
    0
}
"#,
        "end; map 2; map 1; map 1",
    );
}

#[test]
fn a_drop_method_of_an_alias_runs_for_the_type() {
    assert_output(
        r#"
struct Tag { id: Int }
type Label = Tag;
impl Drop[Label] {
    fn drop(self: Label) -> () effects { io } capabilities { io } { println_str(f"tag {self.id}"); }
}
struct Named[T] { value: T }
type Number = Int;
impl Drop[Named[Number]] {
    fn drop(self: Named[Number]) -> () effects { io } capabilities { io } { println_str(f"named {self.value}"); }
}
fn main() -> Int effects { io } capabilities { io } {
    let a = Tag { id: 1 };
    let b: Label = Tag { id: 2 };
    let c = Named { value: 3 };
    let other = Named { value: true };
    println_str("end");
    0
}
"#,
        "end; named 3; tag 2; tag 1",
    );
}

#[test]
fn std_functions_leave_no_handle_behind() {
    // Only the open-handle report can tell here: these handles print nothing.
    assert_output(
        r#"
fn words(first: String) -> Set[String] { set.add(set.add(set.new_set(), first), "both") }
fn main() -> Int effects { io } capabilities { io } {
    let a = words("a");
    let b = words("b");
    let all = set.union(a, b);
    let common = set.intersection(a, b);
    print_int(set.set_size(all) * 100 + set.set_size(common) * 10 + set.set_size(a));
    let m: Map[String, Int] = map.new_map();
    map.insert(m, "k", 1);
    let n = map.insert(map.insert(m, "l", 2), "k", 3);
    print_int(map.size(n));
    map.insert(map.new_map(), 1, 1);
    let closed: Map[Int, Int] = map.new_map();
    map.close_map(closed);
    0
}
"#,
        "312; 2",
    );
}

#[test]
fn sockets_and_processes_close_with_their_owner() {
    // The system tells what is closed: a connection to a closed listener is
    // refused, and the peer of a closed stream reads the end of the data.
    assert_net_output(
        r#"
struct Server { listener: TcpListener, hits: Int }
fn listens(addr: String) -> String effects { net } capabilities { net } {
    match tcp_connect(addr, 1000) { Ok(_) => "listens", Err(err) => net_error(err) }
}
fn next(s: TcpStream) -> String effects { net } capabilities { net } {
    match tcp_recv(s, 16, 1000) { Ok(data) => bytes.to_string_lossy(data), Err(err) => net_error(err) }
}
fn greet(s: TcpStream) -> Int effects { net } capabilities { net } {
    match tcp_send(s, bytes.from_string("hello")) { Ok(n) => n, Err(_) => 0 }
}
fn keep(s: TcpStream) -> Int { let held = vec.vec_of(s); held.len }
fn served() -> Result[Int, NetError] effects { net } capabilities { net } {
    let l = listener();
    let client = tcp_connect(address(l), 1000)?;
    let server = accepted(l);
    let sent = greet(server);
    let none = tcp_recv(server, 16, 1)?;
    Ok(sent)
}

fn main() -> Int effects { io, net, proc, env, concurrency } capabilities { io, net, proc, env, concurrency } {
    let mut addr = "";
    {
        let server = Server { listener: listener(), hits: 0 };
        addr = address(server.listener);
        println_str(listens(addr));
    };
    println_str(listens(addr));

    let l = listener();
    let client = stream(address(l));
    { let server = accepted(l); println_str(f"sent {greet(server)}"); };
    println_str(next(client));
    println_str(f"end [{next(client)}]");

    let other = stream(address(l));
    println_str(f"kept {keep(accepted(l))}");
    println_str(f"end [{next(other)}]");
    println_str(match served() { Ok(_) => "served", Err(err) => net_error(err) });

    // An explicit close is the end too. The second one is not an error of the
    // program, because `again` is only a second name.
    let mut last = listener();
    let again = last.second();
    last = listener();
    println_str(match tcp_close(again) { Ok(_) => "open", Err(err) => net_error(err) });
    let _closed = tcp_close(last);
    let a = udp();
    let _udp = udp_close(a);
    let p = child("exit 3");
    println_str(match wait(p) { Ok(code) => f"exit {code}", Err(_) => "no exit" });
    let q = child("sleep 30");
    println_str(match kill(q) { Ok(_) => "killed", Err(_) => "not killed" });
    0
}
"#,
        "listens; refused; sent 5; hello; end [closed]; kept 1; end [closed]; timeout; \
         closed; exit 3; killed",
    );
}

#[test]
fn a_poll_keeps_the_status_of_a_process() {
    let source = format!(
        "{NET_PRELUDE}{}",
        r#"
fn ends(p: ProcHandle) -> () effects { proc, time } capabilities { time } {
    while proc.is_running(p).unwrap_or(false) { sleep_ms(5); }
}
fn status(p: ProcHandle) -> String effects { proc } {
    match proc.wait(p) { Ok(code) => f"exit {code}", Err(UnknownProcess) => "unknown", Err(_) => "error" }
}
fn only_polls() -> () effects { proc, env, time, panic } capabilities { proc, env, time } {
    let p = child("exit 4");
    ends(p);
    if p.id() == 0 { panic("no slot") }
}
fn main() -> Int effects { io, proc, env, time, panic } capabilities { io, proc, env, time } {
    let p = child("exit 3");
    let again = p.second();
    ends(p);
    println_str(f"{proc.is_running(p).unwrap_or(true)}");
    println_str(status(p));
    println_str(f"{proc.is_running(again).is_err()}");
    println_str(status(again));

    let q = child("kill -9 $$");
    ends(q);
    println_str(status(q));
    let r = child("exit 5");
    let other = r.second();
    ends(r);
    println_str(f"{proc.kill(r).unwrap_or(false)}");
    println_str(status(other));

    // There are only four slots. The system has no process of this program left.
    for _ in 0..40 { only_polls(); }
    let Ok(own) = proc.current_pid() else { panic("no number") };
    let Ok(left) = proc.run(f"ps -A -o ppid=,stat= | awk '$1 == {own} && $2 ~ /Z/' | wc -l") else { panic("no ps") };
    println_str(string.trim(left.stdout));
    0
}
"#
    );
    let dir = tempdir().expect("tempdir");
    let expected = "false; exit 3; true; unknown; exit 137; true; unknown; 0";
    let limit = [("LIYANA_RT_LIMIT_PROC_HANDLES", "4")];
    assert_program_with(dir.path(), &source, expected, &limit);
}

#[test]
fn a_process_runs_on_without_its_owner() {
    let dir = tempdir().expect("tempdir");
    let source = format!(
        "{NET_PRELUDE}{}",
        r#"
fn start() -> Int effects { proc, env } capabilities { proc, env } {
    let p = child("sleep 0.3; echo done > done.txt");
    one(p.id() > 0)
}
fn main() -> Int effects { io, proc, env, time } capabilities { io, proc, env, time } {
    print_int(start());
    0
}
"#
    );
    assert_program(dir.path(), &source, "1");
    let written = dir.path().join("done.txt");
    let started = Instant::now();
    while std::fs::read_to_string(&written).unwrap_or_default() != "done\n" {
        assert!(started.elapsed() < Duration::from_secs(20), "not written");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_waiting_operation_ends_when_the_owner_of_its_socket_goes_away() {
    // Each task has a second name of the socket and waits for 20 seconds.
    assert_net_output(
        r#"
fn accepts(l: TcpListener) -> String effects { net } capabilities { net } {
    match tcp_accept(l, 20000) { Ok(_) => "accepted", Err(err) => net_error(err) }
}
fn reads(s: TcpStream) -> String effects { net } capabilities { net } {
    match tcp_recv(s, 16, 20000) { Ok(_) => "read", Err(err) => net_error(err) }
}
fn receives(s: UdpSocket) -> String effects { net } capabilities { net } {
    match udp_recv_from(s, 16, 20000) { Ok(_) => "received", Err(err) => net_error(err) }
}
fn accept_waits() -> Result[Task[String], ConcurrencyError] effects { net, concurrency, time } capabilities { net, concurrency, time } {
    let l = listener();
    let other = l.second();
    let task = try_spawn(|| -> String { accepts(other) });
    sleep_ms(200);
    task
}
fn read_waits() -> Result[Task[String], ConcurrencyError] effects { net, concurrency, time } capabilities { net, concurrency, time } {
    let l = listener();
    let client = stream(address(l));
    let server = accepted(l);
    let other = client.second();
    let task = try_spawn(|| -> String { reads(other) });
    sleep_ms(200);
    // The peer stays open until the read has ended.
    let _closed = tcp_close(client);
    sleep_ms(200);
    let _peer = tcp_peer_addr(server);
    task
}
fn receive_waits() -> Result[Task[String], ConcurrencyError] effects { net, concurrency, time } capabilities { net, concurrency, time } {
    let s = udp();
    let other = s.second();
    let task = try_spawn(|| -> String { receives(other) });
    sleep_ms(200);
    task
}
fn sends(s: TcpStream) -> String effects { net } capabilities { net } {
    match tcp_send(s, bytes.from_string(string.repeat("0123456789", 5000000))) { Ok(_) => "sent", Err(err) => net_error(err) }
}
fn send_waits() -> Result[Task[String], ConcurrencyError] effects { net, concurrency, time } capabilities { net, concurrency, time } {
    let l = listener();
    let client = stream(address(l));
    let server = accepted(l);
    let other = client.second();
    // Nobody reads, so the send waits when the buffers are full.
    let task = try_spawn(|| -> String { sends(other) });
    sleep_ms(500);
    let _closed = tcp_close(client);
    sleep_ms(200);
    let _peer = tcp_peer_addr(server);
    task
}
// The end of the owner does not stop the process, so the wait gets its result.
fn exits(p: ProcHandle) -> String effects { proc } capabilities { proc } {
    match wait(p) { Ok(code) => f"exit {code}", Err(_) => "unknown" }
}
fn process_waits() -> Result[Task[String], ConcurrencyError] effects { proc, env, concurrency, time } capabilities { proc, env, concurrency, time } {
    let p = child("sleep 0.6; exit 4");
    let other = p.second();
    let task = try_spawn(|| -> String { exits(other.second()) });
    sleep_ms(200);
    task
}
fn main() -> Int effects { io, net, proc, env, concurrency, time } capabilities { io, net, proc, env, concurrency, time } {
    let start = monotonic_ms();
    println_str(joined(accept_waits()));
    println_str(joined(read_waits()));
    println_str(joined(receive_waits()));
    println_str(joined(send_waits()));
    println_str(joined(process_waits()));
    println_str(if monotonic_ms() - start < 15000 { "in time" } else { "late" });
    let l = listener();
    let other = l.second();
    let _closed = tcp_close(l);
    println_str(accepts(other));
    0
}
"#,
        "closed; closed; closed; closed; exit 4; in time; closed",
    );
}

#[test]
fn a_call_that_times_out_leaves_no_operation_behind() {
    // There is room for 512 operations at the same time.
    assert_net_output(
        r#"
fn timed_out(err: NetError) -> Int { match err { Timeout => 1, _ => 0 } }
fn active() -> Int effects { net, concurrency } capabilities { net, concurrency } {
    match async_runtime_pressure() { Ok(p) => p.active_ops, Err(_) => -1 }
}
fn main() -> Int effects { io, net, concurrency } capabilities { io, net, concurrency } {
    let l = listener();
    let mut timeouts = 0;
    let mut n = 0;
    while n < 600 {
        timeouts = timeouts + match net.async_accept(l, 1) { Ok(_) => 0, Err(err) => timed_out(err) };
        n = n + 1;
    };
    print_int(timeouts);
    print_int(active());
    let client = stream(address(l));
    let server = match net.async_accept(l, 5000) { Ok(s) => s, Err(_) => stream_of(0) };
    print_int(one(server.id() > 0));
    timeouts = 0;
    n = 0;
    while n < 600 {
        timeouts = timeouts + match async_tcp_recv(client, 10, 1) { Ok(_) => 0, Err(err) => timed_out(err) };
        n = n + 1;
    };
    print_int(timeouts);
    // The peer reads nothing, so its buffers are full after some calls.
    let block = bytes.from_string(string.repeat("x", 200000));
    timeouts = 0;
    n = 0;
    while n < 600 {
        timeouts = timeouts + match async_tcp_send(client, block, 1) { Ok(_) => 0, Err(err) => timed_out(err) };
        n = n + 1;
    };
    print_int(one(timeouts > 550));
    print_int(active());
    let _end = async_shutdown();
    0
}
"#,
        "600; 0; 1; 600; 1; 0",
    );
}

#[test]
fn receives_of_one_stream_get_its_data_in_order() {
    assert_net_output(
        r#"
fn receive(s: TcpStream) -> AsyncStringOp effects { net, concurrency } capabilities { net, concurrency } {
    match async_tcp_recv_submit(s, 10, 5000) { Ok(op) => op, Err(_) => string_op_of(0) }
}
fn text(op: AsyncStringOp) -> String effects { net, concurrency } capabilities { net, concurrency } {
    match async_wait_string(op, 5000) { Ok(data) => bytes.to_string_lossy(data), Err(err) => net_error(err) }
}
fn send(s: TcpStream, data: String) -> () effects { net, time } capabilities { net, time } {
    let _sent = tcp_send(s, bytes.from_string(data));
    sleep_ms(80);
}
fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let l = listener();
    let client = stream(address(l));
    let server = accepted(l);
    let one = receive(server);
    let two = receive(server);
    let three = receive(server);
    let four = receive(server);
    sleep_ms(80);
    let _ = send(client, "a");
    let _ = send(client, "b");
    let _ = send(client, "c");
    let _ = send(client, "d");
    println_str(text(one));
    println_str(text(two));
    println_str(text(three));
    println_str(text(four));
    let _end = async_shutdown();
    0
}
"#,
        "a; b; c; d",
    );
}

/// An operation that nobody waits for any more.
const FORGOTTEN: &str = r#"
fn receive(s: TcpStream, count: Int) -> AsyncStringOp effects { net, concurrency } capabilities { net, concurrency } {
    match async_tcp_recv_submit(s, count, 60000) { Ok(op) => op, Err(_) => string_op_of(0) }
}
fn text(op: AsyncStringOp) -> String effects { net, concurrency } capabilities { net, concurrency } {
    match async_wait_string(op, 5000) { Ok(data) => bytes.to_string_lossy(data), Err(err) => net_error(err) }
}
fn read(s: TcpStream, count: Int) -> String effects { net } capabilities { net } {
    match tcp_recv(s, count, 5000) { Ok(data) => bytes.to_string_lossy(data), Err(err) => net_error(err) }
}
fn exact(s: TcpStream, count: Int, wait_ms: Int) -> String effects { net, time } capabilities { net, time } {
    match tcp_stream_recv_exact(s, count, wait_ms) { Ok(data) => bytes.to_string_lossy(data), Err(err) => net_error(err) }
}
fn write(s: TcpStream, data: String) -> () effects { net, time } capabilities { net, time } {
    let _sent = tcp_send(s, bytes.from_string(data));
    sleep_ms(80);
}
fn active() -> Int effects { net, concurrency } capabilities { net, concurrency } {
    match async_runtime_pressure() { Ok(p) => p.active_ops, Err(_) => -1 }
}
fn in_time(start: Int) -> String effects { time } capabilities { time } {
    if monotonic_ms() - start < 5000 { "in time" } else { "late" }
}
"#;

#[test]
fn a_forgotten_receive_gives_its_place_and_its_data_back() {
    // There is room for 512 operations at the same time.
    assert_net_output(
        &format!(
            "{FORGOTTEN}{}",
            r#"
fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let l = listener();
    let client = stream(address(l));
    let server = accepted(l);
    let mut good = 0;
    for i in 0..1500 { good = good + one(receive(server, 3).id() > 0); };
    print_int(good);
    print_int(active());

    // Four receives have data. The operations end in the order of the vector.
    let mut ops: Vec[AsyncStringOp] = vec.new_vec();
    for i in 0..4 { ops = vec.push(ops, receive(server, 3)); };
    write(client, "abcdefghijkl");
    write(client, "mnop");
    ops = vec.new_vec();
    println_str(read(server, 5));
    println_str(read(server, 100));
    println_str(read(server, 100));

    // These two end in the other order.
    let later = receive(server, 3);
    { let first = later; let second = receive(server, 3); write(client, "123456"); };
    println_str(text(later));
    println_str(read(server, 100));

    // A record ends in the middle of the data that arrived with it.
    write(client, "/aabcdefghi");
    println_str(exact(server, 2, 5000));
    { let first = receive(server, 2); sleep_ms(80); let second = receive(server, 2); sleep_ms(80); };
    println_str(exact(server, 9, 5000));

    // A receive that waits gets what another one gives back.
    let waits = { let first = receive(server, 10); write(client, "back"); let second = receive(server, 10); sleep_ms(80); second };
    println_str(text(waits));
    let other = server.second();
    let task = { let first = receive(server, 10); write(client, "again");
        let started = try_spawn(|| -> String { read(other, 10) }); sleep_ms(80); started };
    println_str(joined(task));

    // The last copy ends the operation, also after a cancel.
    let op = receive(server, 10);
    let copy = op;
    println_str(match async_cancel_string(copy) { Ok(done) => f"{done}", Err(_) => "error" });
    println_str(text(op));
    write(client, "end");
    println_str(read(server, 100));
    print_int(active());
    let _end = async_shutdown();
    0
}
"#
        ),
        "1500; 0; abcde; fghijkl; mnop; 123; 456; /a; abcdefghi; back; again; true; other; end; 0",
    );
}

/// A read waits inside of the read of the system, which knows nothing of the time limit of the
/// call, of bytes that go back into the stream, and of a second reader.
#[test]
fn a_read_that_waits_keeps_the_limit_and_the_order_of_the_stream() {
    assert_net_output(
        &format!(
            "{FORGOTTEN}{}",
            r#"
fn times_out(kind: Int, s: TcpStream, packets: UdpSocket, limit_ms: Int) -> Bool effects { net, time } capabilities { net, time } {
    match kind {
        0 => match tcp_recv(s, 10, limit_ms) { Err(Timeout) => true, _ => false },
        1 => match tcp_stream_recv_exact(s, 10, limit_ms) { Err(Timeout) => true, _ => false },
        _ => match udp_recv_from(packets, 10, limit_ms) { Err(Timeout) => true, _ => false },
    }
}
fn all(s: TcpStream, count: Int) -> String effects { net } capabilities { net } {
    let mut text = "";
    while string.len(text) < count { text += read(s, count); };
    text
}
fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let l = listener();
    let client = stream(address(l));
    let server = accepted(l);
    let packets = udp();
    for kind in 0..3 {
        for limit_ms in [0, 30, 99, 100, 101, 260] {
            let started = monotonic_ms();
            let is_over = times_out(kind, server, packets, limit_ms);
            let took = monotonic_ms() - started;
            println_str(if is_over && took >= limit_ms && took < limit_ms + 5000 { "in time" } else { f"{is_over} after {took} ms" });
        };
    };

    // "first" goes back while the task waits in its read, and "second" arrives then.
    let mut good = 0;
    for round in 0..20 {
        let other = server.second();
        let task = {
            let forgotten = receive(server, 10);
            let _sent = tcp_send(client, bytes.from_string("first"));
            sleep_ms(20);
            let started = try_spawn(|| -> String { all(other, 11) });
            sleep_ms(round % 10);
            started
        };
        let _sent = tcp_send(client, bytes.from_string("second"));
        good += one(joined(task) == "firstsecond");
    };
    print_int(good);

    // Two readers at the same time get each byte once.
    let one_name = server.second();
    let other_name = server.second();
    let task = try_spawn(|| -> String { f"{string.len(exact(one_name, 3000, 20000))}" });
    let half = try_spawn(|| -> String { f"{string.len(exact(other_name, 3000, 20000))}" });
    for _ in 0..600 { let _sent = tcp_send(client, bytes.from_string("0123456789")); };
    println_str(f"{joined(task)} {joined(half)}");
    let _closed = tcp_close(server);
    let _end = async_shutdown();
    0
}
"#
        ),
        &format!("{}20; 3000 3000", "in time; ".repeat(18)),
    );
}

/// A read of a record that is not complete gives its bytes back. They belong to the next
/// read of the connection, whatever reads it, and never to another connection.
#[test]
fn bytes_of_half_a_record_reach_the_next_read() {
    assert_net_output(
        &format!(
            "{FORGOTTEN}{}",
            r#"
fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let l = listener();
    let client = stream(address(l));
    let server = accepted(l);
    write(client, "abcdefg");
    println_str(exact(server, 10, 50));
    println_str(read(server, 2));
    println_str(text(receive(server, 3)));
    println_str(match tcp_stream_recv(server, 100, 5000) { Ok(data) => bytes.to_string_lossy(data), Err(err) => net_error(err) });

    // They are not the answer of a TLS server.
    write(client, "rest");
    println_str(exact(server, 10, 50));
    println_str(match tls_connect(server, "localhost", default_tls_config()) {
        Ok(_) => "wrong", Err(ProtocolError) => "protocol error", Err(_) => "other error",
    });

    // Bytes that nobody reads end with their connection.
    for n in 0..3 {
        let from = stream(address(l));
        let to = accepted(l);
        write(from, f"lost {n}");
        println_str(exact(to, 10, 50));
        let _ = tcp_close(to);
        let own = stream(address(l));
        let next = accepted(l);
        write(own, "own");
        println_str(read(next, 100));
    };
    let _end = async_shutdown();
    0
}
"#
        ),
        "timeout; ab; cde; fg; timeout; protocol error; timeout; own; timeout; own; timeout; own",
    );
}

#[test]
fn a_forgotten_accept_or_send_leaves_nothing_behind() {
    assert_net_output(
        &format!(
            "{FORGOTTEN}{}",
            r#"
trait Drop[T] { fn drop(self: T) -> () effects { net, concurrency } capabilities { net, concurrency }; }
/// Its `drop` makes an operation that waits, and forgets it.
struct Peer { s: TcpStream, op: AsyncStringOp }
impl Drop[Peer] {
    fn drop(self: Peer) -> () effects { net, concurrency } capabilities { net, concurrency } {
        let _op = receive(self.s, 10);
    }
}
fn accept(l: TcpListener) -> AsyncAcceptOp effects { net, concurrency } capabilities { net, concurrency } {
    match net.async_accept_submit(l, 60000) { Ok(op) => op, Err(_) => accept_op_of(0) }
}
fn sends(s: TcpStream, data: String) -> Int effects { net, concurrency } capabilities { net, concurrency } {
    match async_tcp_send_submit(s, bytes.from_string(data)) { Ok(op) => one(op.id() > 0), Err(_) => 0 }
}
fn panics(s: TcpStream, l: TcpListener, data: String) -> Int effects { net, concurrency, panic } capabilities { net, concurrency } {
    let waits = accept(l);
    let _sent = sends(s, data);
    let peer = Peer { s: s.second(), op: receive(s, 10) };
    if peer.op.id() > 0 { panic("stop"); };
    1
}
fn main() -> Int effects { io, net, concurrency, time, panic } capabilities { io, net, concurrency, time } {
    let l = listener();
    // The accept did not end yet: the connection stays for the next one.
    { let op = accept(l); sleep_ms(50); };
    let client = stream(address(l));
    let server = accepted(l);
    print_int(one(server.id() > 0));
    // It has a connection: that is closed.
    let gone = { let op = accept(l); let c = stream(address(l)); sleep_ms(80); c };
    println_str(read(gone, 10));

    print_int(sends(server, "hello"));
    println_str(read(client, 5));
    // A send gives its place back at its end, so a program can be too fast.
    let mut sent = 0;
    let mut tries = 0;
    while sent < 600 && tries < 5000 {
        let started = sends(server, "x");
        if started == 0 { sleep_ms(1); };
        sent = sent + started;
        tries = tries + 1;
    };
    let mut size = 0;
    while size < 600 { size = size + match tcp_recv(client, 1000, 5000) { Ok(d) => bytes.byte_len(d), Err(_) => 1000 }; };
    print_int(size);

    // The peer reads nothing, so the send does not end. Nothing waits for it. The closure
    // gets a second name for the socket: as its owner, it would close the socket at its
    // end, and that ends the send.
    let start = monotonic_ms();
    let big = string.repeat("x", 20000000);
    let other = client.second();
    println_str(match panic.catch(|| panics(other, l, big)) { Ok(_) => "no panic", Err(info) => info.message });
    println_str(in_time(start));
    // The small sends are over by then, and this one has started.
    sleep_ms(100);
    print_int(active());
    let _ = tcp_close(client);
    let _end = async_shutdown();
    print_int(active());
    0
}
"#
        ),
        "1; closed; 1; hello; 600; stop; in time; 1; 0",
    );
}

#[test]
fn there_is_no_fixed_number_of_sockets_and_processes() {
    assert_net_output(
        r#"
fn after_each_other(sockets: Int, connections: Int, children: Int) -> () effects { io, net, proc, env } capabilities { io, net, proc, env } {
    let mut good = 0;
    let mut n = 0;
    while n < sockets {
        let l = listener();
        let u = udp();
        good = good + one(l.id() > 0 && u.id() > 0);
        n = n + 1;
    };
    print_int(good);
    let l = listener();
    let addr = address(l);
    good = 0;
    n = 0;
    while n < connections {
        let client = stream(addr);
        let server = accepted(l);
        good = good + one(client.id() > 0 && server.id() > 0);
        n = n + 1;
    };
    print_int(good);
    good = 0;
    n = 0;
    while n < children { let p = child("exit 0"); good = good + one(p.id() > 0); n = n + 1; };
    print_int(good);
}
fn at_the_same_time(sockets: Int, connections: Int, children: Int) -> () effects { io, net, proc, env } capabilities { io, net, proc, env } {
    let mut listeners: Vec[TcpListener] = vec.new_vec();
    let mut udps: Vec[UdpSocket] = vec.new_vec();
    let mut good = 0;
    let mut n = 0;
    while n < sockets {
        let l = listener();
        let u = udp();
        good = good + one(l.id() > 0 && u.id() > 0);
        listeners = vec.push(listeners, l);
        udps = vec.push(udps, u);
        n = n + 1;
    };
    print_int(good);
    let l = listener();
    let addr = address(l);
    let mut streams: Vec[TcpStream] = vec.new_vec();
    good = 0;
    n = 0;
    while n < connections {
        let client = stream(addr);
        let server = accepted(l);
        good = good + one(client.id() > 0 && server.id() > 0);
        streams = vec.push(vec.push(streams, client), server);
        n = n + 1;
    };
    print_int(good);
    let mut processes: Vec[ProcHandle] = vec.new_vec();
    good = 0;
    n = 0;
    while n < children {
        let p = child("exit 0");
        good = good + one(p.id() > 0);
        processes = vec.push(processes, p);
        n = n + 1;
    };
    print_int(good);
}
fn main() -> Int effects { io, net, proc, env } capabilities { io, net, proc, env } {
    after_each_other(10500, 1500, 300);
    at_the_same_time(1000, 300, 100);
    0
}
"#,
        "10500; 1500; 300; 1000; 300; 100",
    );
}

/// A folder with a key and a certificate for a TLS server, or `None` when OpenSSL
/// is not installed.
fn tls_dir() -> Option<TempDir> {
    let dir = tempdir().expect("tempdir");
    let created = Command::new("openssl")
        .current_dir(dir.path())
        .args(["req", "-x509", "-newkey", "rsa:2048", "-sha256", "-nodes"])
        .args(["-days", "8", "-subj", "/CN=localhost"])
        .args(["-addext", "subjectAltName=DNS:localhost"])
        .args(["-keyout", "key.pem", "-out", "cert.pem"])
        .output();
    let library = Command::new("pkg-config")
        .args(["--exists", "openssl"])
        .status();
    if !created.is_ok_and(|made| made.status.success()) || !library.is_ok_and(|s| s.success()) {
        eprintln!("skipped: OpenSSL is not installed");
        return None;
    }
    Some(dir)
}

/// Functions of `std.probe` with the certificate and the key of `tls_dir`, or with empty
/// texts. They are new in each run, and the source of a test must be the same one.
fn tls_files(dir: &Path) -> String {
    let files = [("test_certificate", "cert.pem"), ("test_key", "key.pem")];
    files
        .iter()
        .map(|(name, file)| {
            let text = std::fs::read_to_string(dir.join(file)).unwrap_or_default();
            format!("\nfn {name}() -> String {{\n    {text:?}\n}}\n")
        })
        .collect()
}

/// The two ends of a TLS connection.
const TLS_PRELUDE: &str = r#"
fn server_config() -> TlsConfig {
    TlsConfig {
        verify_server: false, ca_cert_pem: None(), server_name: None(),
        client_cert_pem: Some(test_certificate()), client_key_pem: Some(test_key()),
    }
}
fn tls_error(err: TlsError) -> String {
    match err { ConnectionClosed => "closed", Timeout => "timeout", Io => "io", _ => "other" }
}
fn accept_tls(l: TcpListener) -> TlsStream effects { net } capabilities { net } {
    match tls_accept_timeout(l, server_config(), 10000) { Ok(s) => s, Err(_) => tls_of(0) }
}
fn pair(l: TcpListener) -> (TlsStream, TlsStream) effects { net, concurrency } capabilities { net, concurrency } {
    let other = l.second();
    let accepting = try_spawn(|| -> TlsStream { accept_tls(other) });
    let config = unsafe_insecure_tls_config(Some("localhost"));
    let client = match tls_connect_with_config(stream(address(l)), config) { Ok(s) => s, Err(_) => tls_of(0) };
    let server = match accepting {
        Ok(task) => match join_value(task) { Ok(s) => s, Err(_) => tls_of(0) },
        Err(_) => tls_of(0),
    };
    (client, server)
}
"#;

#[test]
fn a_tls_stream_ends_waits_and_reports_a_closed_peer() {
    let Some(dir) = tls_dir() else { return };
    let source = r#"
fn reads(s: TlsStream) -> String effects { net } capabilities { net } {
    match tls_recv(s, 16, 20000) { Ok(text) => text, Err(err) => tls_error(err) }
}
// The first writes can succeed: the system learns later that the peer is gone.
fn writes(s: TlsStream) -> String effects { net, time } capabilities { net, time } {
    let mut last = "open";
    let mut n = 0;
    while n < 200 && last == "open" {
        last = match tls_send(s, "ping") { Ok(_) => "open", Err(err) => tls_error(err) };
        sleep_ms(10);
        n = n + 1;
    };
    last
}
fn read_waits(l: TcpListener) -> (Result[Task[String], ConcurrencyError], TlsStream) effects { net, concurrency, time } capabilities { net, concurrency, time } {
    let both = pair(l);
    let client = both.0;
    let server = both.1;
    let other = server.second();
    let task = try_spawn(|| -> String { reads(other) });
    sleep_ms(200);
    (task, client)
}
fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let l = listener();
    let start = monotonic_ms();
    let waited = read_waits(l);
    println_str(joined(waited.0));
    println_str(if monotonic_ms() - start < 15000 { "in time" } else { "late" });
    let client = waited.1;
    println_str(writes(client));
    // The reason stays the same for the next write.
    println_str(writes(client));

    // More streams than the old table had places, all open at the same time.
    let mut streams: Vec[TlsStream] = vec.new_vec();
    let mut good = 0;
    let mut n = 0;
    while n < 150 {
        let both = pair(l);
        let client = both.0;
        let server = both.1;
        good = good + one(client.id() > 0 && server.id() > 0);
        streams = vec.push(vec.push(streams, client), server);
        n = n + 1;
    };
    print_int(good);
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{source}"),
        "closed; in time; closed; closed; 150",
    );
}

/// The way to share a connection without a second handle for it, for both transports of
/// `std.tls`: examples/io/shared_connection.liy shows it for TCP.
/// The system resets a connection that is closed with unread bytes, and the other side loses
/// what it did not read yet.
#[test]
fn a_tls_close_with_unread_bytes_does_not_lose_the_last_message() {
    let Some(dir) = tls_dir() else { return };
    let source = r#"
fn last_message(l: TcpListener) -> String effects { net, concurrency, time } capabilities { net, concurrency, time } {
    let (client, server) = pair(l);
    let _ = tls_send(server, "welcome");
    sleep_ms(20);
    let _ = tls_send(client, "last");
    let _ = tls_close(client);
    sleep_ms(20);
    match tls_recv(server, 16, 5000) { Ok(text) => text, Err(err) => tls_error(err) }
}
fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let l = listener();
    let mut arrived = 0;
    let mut n = 0;
    while n < 40 {
        if last_message(l) == "last" { arrived = arrived + 1; };
        n = n + 1;
    };
    println_int(arrived);
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{source}"),
        "40",
    );
}

/// Uses the two ends of a connection. `sender` and `closed` are other names of `client`. The two
/// tests below run it for a TCP and for a TLS connection.
const EXACT_READS: &str = r#"
fn shown(result: Result[Bytes, ByteStreamError]) -> String {
    match result {
        Ok(data) => f"'{bytes.to_string_lossy(data)}'",
        Err(Net(err)) => net_error(err),
        Err(Tls(ProtocolError)) => "invalid input",
        Err(Tls(err)) => tls_error(err),
    }
}
fn is_sent(result: Result[Int, ByteStreamError]) -> String {
    match result { Ok(count) => f"sent {count}", Err(err) => shown(Err(err)) }
}
fn send(s: ByteStream, text: String) -> () effects { net } capabilities { net } {
    let _ = byte_stream_send(s, bytes.from_string(text));
}
fn exact(s: ByteStream, count: Int, timeout_ms: Int) -> () effects { io, net, time } capabilities { io, net, time } {
    println_str(shown(byte_stream_recv_exact(s, count, timeout_ms)));
}
fn rest(s: ByteStream) -> () effects { io, net } capabilities { io, net } {
    println_str(shown(byte_stream_recv(s, 100, 2000)));
}
fn uses(client: ByteStream, sender: ByteStream, closed: ByteStream, server: ByteStream) -> () effects { io, net, time, concurrency } capabilities { io, net, time, concurrency } {
    // The part that came before the timeout is in the next result.
    send(client, "gre");
    exact(server, 5, 100);
    exact(server, 5, 0);
    send(client, "en tea");
    exact(server, 5, 2000);
    exact(server, 0, 0);
    rest(server);
    send(client, "ab");
    exact(server, 3, 100);
    rest(server);

    exact(server, -1, 100);
    exact(server, 1, -1);

    // More than the system holds for a connection, with a sender that waits.
    let text = string.repeat("0123456789", 1000000);
    let task = try_spawn(|| -> String { is_sent(byte_stream_send(sender, bytes.from_string(text))) });
    println_str(match byte_stream_recv_exact(server, 10000000, 1) { Ok(_) => "all", Err(err) => shown(Err(err)) });
    println_bool(shown(byte_stream_recv_exact(server, 10000000, 20000)) == f"'{text}'");
    println_str(joined(task));

    // The stream ends in the middle: the part can be read, and then nothing comes.
    send(client, "part");
    let _ = byte_stream_close(client);
    exact(server, 9, 2000);
    rest(server);
    exact(server, 1, 2000);

    exact(closed, -1, 100);

    // A handle that the program closed is not a wrong argument.
    exact(closed, 1, 100);
    println_str(shown(byte_stream_recv(closed, 1, 100)));
    println_str(is_sent(byte_stream_send(closed, bytes.from_string("x"))));
    match byte_stream_close(closed) { Ok(_) => println_str("closed twice"), Err(err) => println_str(shown(Err(err))) };
    }
fn never_open(s: ByteStream) -> () effects { io, net, time } capabilities { io, net, time } {
    exact(s, 1, 100);
}
"#;

const EXACT_READS_OUTPUT: &str = "timeout; timeout; 'green'; ''; ' tea'; timeout; 'ab'; \
    invalid input; timeout; \
    timeout; true; sent 10000000; \
    closed; 'part'; closed; \
    invalid input; closed; closed; closed; closed; \
    invalid input";

#[test]
fn an_exact_read_of_a_tcp_stream_takes_everything_or_nothing() {
    let source = r#"
fn main() -> Int effects { io, net, time, concurrency } capabilities { io, net, time, concurrency } {
    let l = listener();
    let client = stream(address(l));
    let (sender, closed) = (client.second(), client.second());
    uses(Tcp(client), Tcp(sender), Tcp(closed), Tcp(accepted(l)));
    never_open(Tcp(stream_of(0)));
    0
}
"#;
    assert_net_output(
        &format!("{TLS_PRELUDE}{EXACT_READS}{source}"),
        EXACT_READS_OUTPUT,
    );
}

#[test]
fn an_exact_read_of_a_tls_stream_takes_everything_or_nothing() {
    let Some(dir) = tls_dir() else { return };
    let source = r#"
fn main() -> Int effects { io, net, time, concurrency } capabilities { io, net, time, concurrency } {
    let (client, server) = pair(listener());
    let (sender, closed) = (client.second(), client.second());
    uses(Tls(client), Tls(sender), Tls(closed), Tls(server));
    never_open(Tls(tls_of(0)));
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{EXACT_READS}{source}"),
        EXACT_READS_OUTPUT,
    );
}

/// Several tasks read records from one stream. The bytes of a record stay together.
#[test]
fn exact_reads_of_several_tasks_do_not_mix() {
    let Some(dir) = tls_dir() else { return };
    let source = r#"
fn whole(s: ByteStream, count: Int) -> String effects { net, time } capabilities { net, time } {
    let mut good = 0;
    for _ in 0..count {
        let Ok(data) = byte_stream_recv_exact(s, 40, 20000) else { return "no data"; };
        let text = bytes.to_string_lossy(data);
        let first = string.substring(text, 0, 1);
        good = good + one(text == string.repeat(first, 40));
    };
    f"{good}"
}
fn readers(client: ByteStream, a: ByteStream, b: ByteStream, c: ByteStream) -> () effects { io, net, time, concurrency } capabilities { io, net, time, concurrency } {
    let first = try_spawn(|| -> String { whole(a, 300) });
    let next = try_spawn(|| -> String { whole(b, 300) });
    let last = try_spawn(|| -> String { whole(c, 300) });
    let records = f"{string.repeat("a", 40)}{string.repeat("b", 40)}{string.repeat("c", 40)}";
    let all = string.repeat(records, 300);
    // The parts do not end where the records do.
    let mut at = 0;
    while at < 36000 {
        let _ = byte_stream_send(client, bytes.from_string(string.substring(all, at, at + 90)));
        at = at + 90;
    };
    println_str(joined(first));
    println_str(joined(next));
    println_str(joined(last));
}
fn main() -> Int effects { io, net, time, concurrency } capabilities { io, net, time, concurrency } {
    let l = listener();
    let client = stream(address(l));
    let server = accepted(l);
    readers(Tcp(client), Tcp(server.second()), Tcp(server.second()), Tcp(server.second()));
    let (tls_client, tls_server) = pair(l);
    readers(Tls(tls_client), Tls(tls_server.second()), Tls(tls_server.second()), Tls(tls_server.second()));
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{source}"),
        "300; 300; 300; 300; 300; 300",
    );
}

/// Every function of `std.net` and `std.tls` tells a closed handle from a wrong argument, and
/// `std.io` does not take a closed handle for the end of the input.
#[test]
fn a_closed_handle_has_an_error_of_its_own() {
    let Some(dir) = tls_dir() else { return };
    let source = r#"
fn of[T](result: Result[T, NetError]) -> String {
    match result { Ok(_) => "ok", Err(err) => net_error(err) }
}
fn of_tls[T](result: Result[T, TlsError]) -> String {
    match result { Ok(_) => "ok", Err(ProtocolError) => "invalid input", Err(err) => tls_error(err) }
}
fn of_io[T](result: Result[T, IoError]) -> String {
    match result { Ok(_) => "ok", Err(EndOfInput) => "end", Err(InvalidInput) => "invalid input", Err(_) => "other" }
}
fn tcp(l: TcpListener, s: TcpStream) -> () effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    println_str(f"{of(tcp_accept(l, 10))} {of(tcp_local_addr(l))} {of(tcp_shutdown(stream_of(l.id())))}");
    println_str(f"{of(tcp_send(s, bytes.from_string("x")))} {of(tcp_send_timeout(s, bytes.from_string("x"), 10))} {of(tcp_recv(s, 1, 10))}");
    println_str(f"{of(tcp_peer_addr(s))} {of(tcp_set_nodelay(s, true))} {of(tcp_shutdown_write(s))} {of(async_tcp_recv(s, 1, 100))}");
}
fn udp_all(s: UdpSocket) -> () effects { io, net } capabilities { io, net } {
    println_str(f"{of(udp_local_addr(s))} {of(udp_send_to(s, "127.0.0.1:9", bytes.from_string("x")))} {of(udp_recv_from(s, 1, 10))} {of(udp_close(s))}");
}
fn tls_all(s: TlsStream) -> () effects { io, net, concurrency } capabilities { io, net, concurrency } {
    println_str(f"{of_tls(tls_send(s, "x"))} {of_tls(tls_recv(s, 1, 10))} {of_tls(tls_async_recv(s, 1, 100))}");
    println_str(f"{of_tls(tls_peer_subject(s))} {of_tls(tls_version(s))} {of_tls(tls_close(s))}");
}
fn main() -> Int effects { io, net, time, concurrency } capabilities { io, net, time, concurrency } {
    let l = listener();
    let s = stream(address(l));
    let peer = accepted(l);
    let u = udp();
    let (a, b) = pair(l);
    let (l2, s2, u2, a2) = (l.second(), s.second(), u.second(), a.second());
    let _ = tcp_send(peer, bytes.from_string("unread"));

    // A stream that the program closed is not one that ended.
    let (reader, copy) = (io.tcp_reader(s.second(), 6, 2000), io.tcp_reader(s.second(), 6, 2000));
    let _ = tcp_shutdown_write(peer);
    println_str(of_io(io.stream_copy(reader, io.stdout_writer())));
    println_str(of_io(io.read_stream(copy)));
    println_str(f"{of(tcp_close(l))} {of(tcp_close(s))} {of(udp_close(u))} {of_tls(tls_close(a))}");
    println_str(of_io(io.stream_copy(io.tcp_reader(s2.second(), 6, 2000), io.stdout_writer())));
    println_str(of_io(io.write_stream(io.tcp_writer(s2.second()), "x")));

    println_str(f"{of_tls(tls_connect_with_config(s2.second(), unsafe_insecure_tls_config(None())))} {of_tls(tls_accept_timeout(l2.second(), server_config(), 10))} {of_tls(tls_accept_stream(s2.second(), server_config(), 10))}");
    tcp(l2, s2);
    udp_all(u2);
    tls_all(a2);
    println_str("never open");
    tcp(listener_of(0), stream_of(-1));
    udp_all(udp_of(99999999));
    tls_all(tls_of(0));
    let _ = tls_close(b);
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{source}"),
        "unreadok; end; ok ok ok ok; invalid input; invalid input; closed closed closed; \
         closed closed closed; closed closed closed; closed closed closed closed; \
         closed closed closed closed; closed closed closed; closed closed closed; never open; \
         invalid input invalid input invalid input; invalid input invalid input invalid input; \
         invalid input invalid input invalid input invalid input; \
         invalid input invalid input invalid input invalid input; \
         invalid input invalid input invalid input; invalid input invalid input invalid input",
    );
}

/// The client of a TLS server that never ends its handshake.
const DRIPS: &str = r#"
fn drips(s: TcpStream) -> String effects { net, time } capabilities { net, time } {
    // The start of a handshake record of 512 bytes, which never ends.
    let _ = tcp_send(s, bytes.from_string("\u{16}\u{3}\u{1}\u{2}\u{0}"));
    let mut open = true;
    while open {
        sleep_ms(20);
        open = match tcp_send(s, bytes.from_string("\u{1}")) { Ok(_) => true, Err(_) => false };
    };
    "closed"
}
"#;

/// A server that makes each handshake in a task of the connection answers the other clients while
/// one client is silent and one sends a byte at a time. Both end after the limit of the handshake.
#[test]
fn a_silent_client_does_not_hold_a_tls_server() {
    let Some(dir) = tls_dir() else { return };
    let source = r#"
fn answers(connection: Receiver[TcpStream]) -> String effects { net, concurrency } capabilities { net, concurrency } {
    let Ok(s) = recv(connection) else { return "no connection"; };
    match tls_accept_stream(s, server_config(), 5000) {
        Ok(client) => match tls_send(client, "hello") { Ok(_) => "answered", Err(err) => tls_error(err) },
        Err(err) => tls_error(err),
    }
}
fn serves(l: TcpListener, count: Int, results: Sender[String]) -> () effects { net, concurrency } capabilities { net, concurrency } {
    for _ in 0..count {
        // A channel gives the connection to the task for good.
        let Ok((gives, takes)) = try_buffered_channel::[TcpStream](1) else { return; };
        let _ = send(gives, accepted(l));
        let _task = try_spawn(|| -> () { let _ = send(results, answers(takes)); });
    }
}
fn result_of(results: Receiver[String]) -> String effects { concurrency } capabilities { concurrency } {
    match recv(results) { Ok(text) => text, Err(_) => "no result" }
}
fn main() -> Int effects { io, net, time, concurrency } capabilities { io, net, time, concurrency } {
    let l = listener();
    let other = l.second();
    let Ok((gives, results)) = try_buffered_channel::[String](4) else { return 1; };
    let _server = try_spawn(|| -> () { serves(other, 4, gives) });
    let start = monotonic_ms();
    let silent = stream(address(l));
    let slow = stream(address(l));
    let dripping = try_spawn(|| -> String { drips(slow) });
    for _ in 0..2 {
        let config = unsafe_insecure_tls_config(Some("localhost"));
        println_str(match tls_connect_timeout(stream(address(l)), config, 10000) {
            Ok(client) => match tls_recv(client, 16, 10000) { Ok(text) => text, Err(err) => tls_error(err) },
            Err(err) => tls_error(err),
        });
    };
    // The results come in the order in which the tasks of the server end.
    for _ in 0..4 {
        println_str(result_of(results));
    };
    println_str(match tcp_recv(silent, 1, 5000) { Ok(_) => "data", Err(err) => net_error(err) });
    println_str(joined(dripping));
    let took = monotonic_ms() - start;
    println_str(if took >= 4900 && took < 15000 { "in time" } else { f"{took} ms" });
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{DRIPS}{source}"),
        "hello; hello; answered; answered; timeout; timeout; closed; closed; in time",
    );
}

/// A peer that opens a connection and sends no handshake, or sends it a byte at a time.
#[test]
fn the_time_limit_of_tls_covers_the_handshake() {
    let Some(dir) = tls_dir() else { return };
    let source = r#"
fn in_time(start: Int) -> String effects { time } capabilities { time } {
    let took = monotonic_ms() - start;
    if took >= 290 && took < 5000 { "in time" } else { f"{took} ms" }
}
fn shown(result: Result[TlsStream, TlsError]) -> String {
    match result { Ok(_) => "good", Err(ProtocolError) => "wrong argument", Err(err) => tls_error(err) }
}
fn accepts(l: TcpListener, timeout_ms: Int) -> String effects { net } capabilities { net } {
    match tls_accept_timeout(l, server_config(), timeout_ms) { Ok(_) => "accepted", Err(err) => tls_error(err) }
}
fn connects(l: TcpListener, timeout_ms: Int) -> String effects { net } capabilities { net } {
    match tls_connect_addr(address(l), unsafe_insecure_tls_config(Some("localhost")), timeout_ms) {
        Ok(_) => "connected",
        Err(err) => tls_error(err),
    }
}
fn main() -> Int effects { io, net, time, concurrency } capabilities { io, net, time, concurrency } {
    let l = listener();
    let start = monotonic_ms();
    println_str(f"{connects(l, 300)} {in_time(start)}");
    let _gone = accepted(l);
    let config = unsafe_insecure_tls_config(Some("localhost"));
    let start = monotonic_ms();
    let silent = tls_connect_timeout(stream(address(l)), config, 300);
    println_str(f"{shown(silent)} {in_time(start)}");
    let _gone = accepted(l);
    println_str(shown(tls_connect_timeout(stream(address(l)), config, -1)));
    println_str(shown(tls_accept_stream(accepted(l), server_config(), -1)));

    let silent = stream(address(l));
    let start = monotonic_ms();
    println_str(f"{accepts(l, 300)} {in_time(start)}");
    println_str(match tcp_recv(silent, 1, 2000) { Ok(_) => "data", Err(err) => net_error(err) });

    let slow = stream(address(l));
    let task = try_spawn(|| -> String { drips(slow) });
    let start = monotonic_ms();
    println_str(f"{accepts(l, 300)} {in_time(start)}");
    println_str(joined(task));

    let ends = stream(address(l));
    let _ = tcp_close(ends);
    println_str(accepts(l, 20000));

    // Nobody came, and then the same listener takes a good client.
    println_str(accepts(l, 300));
    let other = l.second();
    let task = try_spawn(|| -> String { accepts(other, 10000) });
    println_str(connects(l, 10000));
    println_str(joined(task));
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{DRIPS}{source}"),
        "timeout in time; timeout in time; wrong argument; wrong argument; \
         timeout in time; closed; timeout in time; closed; closed; timeout; connected; accepted",
    );
}

#[test]
fn copies_of_a_client_share_a_tcp_or_tls_connection_in_a_mutex() {
    let Some(dir) = tls_dir() else { return };
    let source = r#"
struct Client { conn: Mutex[Option[ByteStream]] }
fn send_text(c: Client, text: String) -> Result[Int, String] effects { net, concurrency } {
    let Ok(guard) = lock(c.conn) else { return Err("lock"); };
    match guard.value {
        Some(conn) => {
            let Ok(n) = byte_stream_send(conn, bytes.from_string(text)) else { return Err("send"); };
            if text == "bad" { Err("bad") } else { Ok(n) }
        },
        None => Err("none"),
    }
}
fn close(c: Client) -> Bool effects { net, concurrency } {
    let Ok(held) = lock(c.conn) else { return false; };
    let mut guard = held;
    let taken = guard.value;
    guard.value = None();
    match taken { Some(conn) => match byte_stream_close(conn) { Ok(done) => done, Err(_) => false }, None => false }
}
fn shown(result: Result[Int, String]) -> String {
    match result { Ok(n) => f"{n}", Err(text) => text }
}
fn received(peer: ByteStream, count: Int) -> String effects { net, time } {
    match byte_stream_recv_exact(peer, count, 5000) { Ok(data) => bytes.to_string_lossy(data), Err(_) => "end" }
}
fn use_copies(conn: ByteStream) -> () effects { io, net, concurrency } capabilities { io, concurrency } {
    let first = Client { conn: new_mutex(Some(conn)) };
    let second = first;
    println_str(shown(send_text(first, "one")));
    println_str(shown(send_text(second, "bad")));
    println_str(shown(send_text(first, "three")));
}
fn closes(conn: ByteStream) -> () effects { io, net, concurrency } capabilities { io, concurrency } {
    let first = Client { conn: new_mutex(Some(conn)) };
    let second = first;
    println_bool(close(second));
    println_str(shown(send_text(first, "one")));
    println_bool(close(first));
}
fn both_ways(conn: ByteStream, peer: ByteStream, conn2: ByteStream, peer2: ByteStream) -> () effects { io, net, concurrency, time } capabilities { io, concurrency } {
    // The last copy closes the connection.
    use_copies(conn);
    println_str(received(peer, 11));
    println_str(received(peer, 1));
    closes(conn2);
    println_str(received(peer2, 1));
}
fn tcp_pair(l: TcpListener) -> (ByteStream, ByteStream) effects { net } capabilities { net } {
    let client = stream(address(l));
    let server = match tcp_accept(l, 5000) { Ok(s) => s, Err(_) => stream_of(0) };
    (Tcp(client), Tcp(server))
}
fn tls_pair(l: TcpListener) -> (ByteStream, ByteStream) effects { net, concurrency } capabilities { net, concurrency } {
    let (client, server) = pair(l);
    (Tls(client), Tls(server))
}
fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let l = listener();
    let (a, b) = tcp_pair(l);
    let (c, d) = tcp_pair(l);
    both_ways(a, b, c, d);
    let (e, f) = tls_pair(l);
    let (g, h) = tls_pair(l);
    both_ways(e, f, g, h);
    0
}
"#;
    let each = "3; bad; 5; onebadthree; end; true; none; false; end";
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{source}"),
        &format!("{each}; {each}"),
    );
}

#[test]
fn a_tls_send_ends_when_the_owner_of_its_stream_goes_away() {
    let Some(dir) = tls_dir() else { return };
    // The close comes while the send waits, or between two parts of the text.
    let source = r#"
fn sends(s: TlsStream, text: String) -> String effects { net } capabilities { net } {
    match tls_send(s, text) { Ok(_) => "sent", Err(err) => tls_error(err) }
}
fn reads_slowly(s: TlsStream, begun: Sender[Int]) -> () effects { net, concurrency, time } capabilities { net, concurrency, time } {
    let mut open = true;
    while open {
        open = match tls_recv(s, 65536, 5000) { Ok(_) => true, Err(_) => false };
        let _sent = try_send(begun, 1);
        sleep_ms(1);
    };
}
fn send_waits(l: TcpListener, text: String) -> Result[Task[String], ConcurrencyError] effects { net, concurrency, time } capabilities { net, concurrency, time } {
    let both = pair(l);
    let client = both.0;
    let other = both.1.second();
    let begins: (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let begun = begins.0;
    let _reading = try_spawn(|| -> () { reads_slowly(client, begun) });
    let task = try_spawn(|| -> String { sends(other, text) });
    let _n = recv(begins.1);
    sleep_ms(10);
    task
}
fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let l = listener();
    let text = string.repeat("0123456789", 5000000);
    let mut closed = 0;
    for _ in 0..20 { closed = closed + one(joined(send_waits(l, text)) == "closed"); };
    print_int(closed);
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{source}"),
        "20",
    );
}

#[test]
fn a_forgotten_tls_operation_gives_its_place_and_its_data_back() {
    let Some(dir) = tls_dir() else { return };
    // There is room for 256 operations at the same time.
    let source = r#"
fn receive(s: TlsStream, count: Int) -> AsyncStringOp effects { net, concurrency } capabilities { net, concurrency } {
    match tls_async_recv_submit(s, count, 60000) { Ok(op) => op, Err(_) => string_op_of(0) }
}
fn read(s: TlsStream, count: Int) -> String effects { net } capabilities { net } {
    match tls_recv(s, count, 5000) { Ok(text) => text, Err(err) => tls_error(err) }
}
fn text(op: AsyncStringOp) -> String effects { net, concurrency } capabilities { net, concurrency } {
    match tls_async_wait_string(op, 5000) { Ok(data) => bytes.to_string_lossy(data), Err(err) => tls_error(err) }
}
fn sends(s: TlsStream, data: String) -> Int effects { net, concurrency } capabilities { net, concurrency } {
    match tls_async_send_submit(s, bytes.from_string(data), 60000) { Ok(op) => one(op.id() > 0), Err(_) => 0 }
}
fn active() -> Int effects { net, concurrency } capabilities { net, concurrency } {
    match tls_async_runtime_pressure() { Ok(p) => p.active_ops, Err(_) => -1 }
}
fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let both = pair(listener());
    let client = both.0;
    let server = both.1;
    let mut good = 0;
    for i in 0..600 { good = good + one(receive(server, 3).id() > 0); };
    print_int(good);
    print_int(active());

    let _sent = tls_send(client, "abcdefghijkl");
    // Each receive ends before the next one starts, so they have an order.
    let mut ops: Vec[AsyncStringOp] = vec.new_vec();
    for i in 0..4 { ops = vec.push(ops, receive(server, 3)); sleep_ms(80); };
    let _more = tls_send(client, "mnop");
    ops = vec.new_vec();
    println_str(read(server, 5));
    println_str(read(server, 100));
    println_str(read(server, 100));

    let waits = { let first = receive(server, 10); let _back = tls_send(client, "back"); sleep_ms(80);
        let second = receive(server, 10); sleep_ms(80); second };
    println_str(text(waits));

    print_int(sends(server, "hello"));
    println_str(read(client, 5));
    // The peer reads nothing, so the send does not end. Nothing waits for it.
    let start = monotonic_ms();
    print_int(sends(client, string.repeat("x", 20000000)));
    println_str(if monotonic_ms() - start < 5000 { "in time" } else { "late" });
    // The peer can have the text before the send of it is over.
    sleep_ms(100);
    print_int(active());
    let _end = tls_async_shutdown();
    print_int(active());
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{source}"),
        "600; 0; abcde; fghijkl; mnop; back; 1; hello; 1; in time; 1; 0",
    );
}

#[test]
fn a_send_without_an_owner_has_no_result_for_a_second_name() {
    let Some(dir) = tls_dir() else { return };
    // Whether the send is over when its owner goes away makes no difference.
    let source = r#"
fn sent(op: AsyncIntOp) -> String effects { net, concurrency } capabilities { net, concurrency } {
    match async_wait_int(op, 5000) { Ok(n) => f"sent {n}", Err(err) => match err { NotFound => "not found", _ => net_error(err) } }
}
fn tls_sent(op: AsyncIntOp) -> String effects { net, concurrency } capabilities { net, concurrency } {
    match tls_async_wait_int(op, 5000) { Ok(n) => f"sent {n}", Err(err) => match err { ProtocolError => "not found", _ => tls_error(err) } }
}
fn send(s: TcpStream) -> AsyncIntOp effects { net, concurrency } capabilities { net, concurrency } {
    match async_tcp_send_submit(s, bytes.from_string("hello")) { Ok(op) => op, Err(_) => int_op_of(0) }
}
fn tls_send_later(s: TlsStream) -> AsyncIntOp effects { net, concurrency } capabilities { net, concurrency } {
    match tls_async_send_submit(s, bytes.from_string("hello"), 5000) { Ok(op) => op, Err(_) => int_op_of(0) }
}
fn main() -> Int effects { io, net, concurrency } capabilities { io, net, concurrency } {
    let l = listener();
    let client = stream(address(l));
    let server = accepted(l);
    let both = pair(l);
    let mut found = 0;
    let mut tls_found = 0;
    for _ in 0..50 {
        let other = { let op = send(client); op.second() };
        found = found + one(sent(other) != "not found");
        let tls_other = { let op = tls_send_later(both.0); op.second() };
        tls_found = tls_found + one(tls_sent(tls_other) != "not found");
    };
    print_int(found);
    print_int(tls_found);
    println_str(sent(send(client)));
    println_str(tls_sent(tls_send_later(both.0)));
    let _end = async_shutdown();
    let _tls_end = tls_async_shutdown();
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{source}"),
        "0; 0; sent 5; sent 5",
    );
}

#[test]
fn a_program_can_end_right_after_it_forgets_a_tls_operation() {
    // The thread of the operation still has memory at that moment. The leak
    // report waits for it.
    let Some(dir) = tls_dir() else { return };
    let source = r#"
fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let both = pair(listener());
    let op = match tls_async_recv_submit(both.1, 1000, 60000) { Ok(op) => op, Err(_) => string_op_of(0) };
    sleep_ms(50);
    print_int(one(op.id() > 0));
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{source}"),
        "1",
    );
}

#[test]
fn an_await_in_a_closure_waits_for_every_kind_of_operation() {
    let Some(dir) = tls_dir() else { return };
    let source = r#"
async fn main() -> Int effects { io, net, fs, concurrency } capabilities { io, net, fs, concurrency } {
    let l = listener();
    let both = pair(l);
    let client = both.0;
    let server = both.1;
    let other = client.second();
    let peer = server.second();
    let sends = |text: String| -> Int {
        match await tls_async_send_submit(other, bytes.from_string(text), 5000) { Ok(n) => n, Err(_) => -1 }
    };
    let receives = |ms: Int| -> String {
        match await tls_async_recv_submit(peer, 10, ms) { Ok(data) => bytes.to_string_lossy(data), Err(err) => tls_error(err) }
    };
    print_int(sends("hello"));
    println_str(receives(5000));
    println_str(receives(20));
    let accepts = |ms: Int| -> String {
        match await net.async_accept_submit(l, ms) { Ok(_) => "accepted", Err(err) => net_error(err) }
    };
    println_str(accepts(20));
    let reads = |path: String| -> String {
        match await fs.async_read_text_submit(path) { Ok(text) => text, Err(err) => "no file" }
    };
    let _w = fs.write_text("data.txt", "data");
    println_str(reads("data.txt"));
    println_str(reads("none.txt"));
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("import std.fs;{NET_PRELUDE}{TLS_PRELUDE}{source}"),
        "5; hello; timeout; timeout; data; no file",
    );
}

#[test]
fn a_cancelled_tls_read_leaves_the_data_in_the_stream() {
    let Some(dir) = tls_dir() else { return };
    let source = r#"
fn main() -> Int effects { io, net, concurrency } capabilities { io, net, concurrency } {
    let l = listener();
    let both = pair(l);
    let client = both.0;
    let server = both.1;
    let mut good = 0;
    for i in 0..1000 {
        let op = match tls_async_recv_submit(client, 16, 10000) { Ok(op) => op, Err(_) => string_op_of(0) };
        let _sent = tls_send(server, "ping");
        // The cancel comes at another moment in each round.
        let mut spin = 0;
        while spin < (i % 40) * 40 { spin = spin + 1; };
        let _cancelled = tls_async_cancel_string(op);
        let got = match tls_async_wait_string(op, 10000) {
            Ok(data) => data.byte_len(),
            Err(_) => match tls_recv_bytes(client, 16, 2000) { Ok(data) => data.byte_len(), Err(_) => 0 },
        };
        if got == 4 { good = good + 1; } else { break; };
    };
    print_int(good);
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{source}"),
        "1000",
    );
}

/// Tasks and scopes. `Work` owns a sender, so `gone` waits until the result of a
/// task is released.
const TASK_PRELUDE: &str = r#"
struct Work { r: Res, over: Sender[Int] }
fn gone(rx: Receiver[Int]) -> String effects { concurrency } capabilities { concurrency } {
    match recv(rx) { Ok(n) => f"got {n}", Err(e) => match e { Closed => "over", _ => "error" } }
}
fn code(e: ConcurrencyError) -> String {
    match e { NotFound => "not found", Timeout => "timeout", Cancelled => "cancelled", InvalidInput => "invalid", Panic => "panic", _ => "other" }
}
fn start(name: String, go: Receiver[Int], over: Sender[Int]) -> Task[Work] effects { io, concurrency } capabilities { io, concurrency } {
    spawn(|| -> Work { let _n = recv(go); println_str(f"run {name}"); Work { r: open(name), over: over } })
}
fn signal() -> (Sender[Int], Receiver[Int]) effects { concurrency } capabilities { concurrency } { channel() }
"#;

fn assert_task_output(source: &str, expected: &str) {
    let dir = tempdir().expect("tempdir");
    let imports = "import std.fs;\nimport std.probe;\nimport std.time;";
    let source = format!("{imports}{PRELUDE}{TASK_PRELUDE}{source}");
    assert_program(dir.path(), &source, expected);
}

#[test]
fn a_task_without_an_owner_runs_to_its_end_and_releases_its_result() {
    assert_task_output(
        r#"
fn before_its_end() -> () effects { io, concurrency } capabilities { io, concurrency } {
    let (go, wait) = signal();
    let (over, ends) = signal();
    { let task = start("a", wait, over); println_str("dropped a"); };
    let _sent = send(go, 1);
    println_str(gone(ends));
}
fn unused() -> () effects { io, concurrency } capabilities { io, concurrency } {
    let (go, wait) = signal();
    let (over, ends) = signal();
    start("b", wait, over);
    let _sent = send(go, 1);
    println_str(gone(ends));
}
fn after_its_end() -> () effects { io, concurrency, time } capabilities { io, concurrency, time } {
    let (go, wait) = signal();
    let (over, ends) = signal();
    let task = start("c", wait, over);
    let second = task;
    let _sent = send(go, 1);
    sleep_ms(100);
    println_str(f"still there {second.id() > 0}");
}
fn cancelled() -> () effects { io, concurrency, time } capabilities { io, concurrency, time } {
    let (over, ends) = signal();
    let (begun, begins) = signal();
    {
        let task = spawn(|| -> Work { let _sent = send(begun, 1); sleep_ms(50); Work { r: open("d"), over: over } });
        let _n = recv(begins);
        match cancel_value_task(task) { Ok(_) => println_str("cancel"), Err(e) => println_str(code(e)) };
    };
    println_str(gone(ends));
}
// A handle in a struct literal is a second name of the task and no owner.
fn joined() -> () effects { io, concurrency } capabilities { io, concurrency } {
    let (go, wait) = signal();
    let (over, ends) = signal();
    let task = start("e", wait, over);
    let _sent = send(go, 1);
    let name = task.second();
    let other = task;
    match join_value(name) { Ok(w) => println_str(f"joined {w.r.name}"), Err(e) => println_str(code(e)) };
    match join_value(task) { Ok(_) => println_str("again"), Err(e) => println_str(code(e)) };
    match cancel_value_task(other) { Ok(_) => println_str("cancel"), Err(e) => println_str(code(e)) };
    println_str(gone(ends));
}
fn main() -> Int effects { io, concurrency, time } capabilities { io, concurrency, time } {
    before_its_end();
    unused();
    after_its_end();
    cancelled();
    joined();
    0
}
"#,
        "dropped a; run a; close a; over; run b; close b; over; run c; still there true; close c; \
         cancel; close d; over; run e; joined e; close e; not found; not found; over",
    );
}

#[test]
fn a_join_through_a_second_name_needs_an_owner_when_it_starts() {
    let dir = tempdir().expect("tempdir");
    let source = r#"
import std.concurrent;
import std.io;
import std.probe;
import std.time;

trait Drop[T] { fn drop(self: T) -> () effects { time } capabilities { time }; }
struct Slow { number: Int }
impl Drop[Slow] {
    fn drop(self: Slow) -> () effects { time } capabilities { time } { sleep_ms(1000); }
}
fn result(task: Task[String]) -> String effects { concurrency } capabilities { concurrency } {
    match join_value(task) { Ok(text) => text, Err(err) => match err { NotFound => "not found", _ => "other" } }
}
fn main() -> Int effects { io, concurrency, time } capabilities { io, concurrency, time } {
    // The task runs until `go` gets a value, so this join comes before its end.
    let (go, wait): (Sender[Int], Receiver[Int]) = channel();
    let (over, ends): (Sender[Int], Receiver[Int]) = channel();
    let runs = { let task = spawn(|| -> String { let _n = recv(wait); let _sent = send(over, 1); "result" }); task.second() };
    println_str(result(runs));
    let _sent = send(go, 1);
    let _over = recv(ends);
    // The `drop` of the thread-local value keeps the thread busy after the task has its
    // result.
    let local = thread_local(|| -> Slow { Slow { number: 1 } });
    let late = { let task = spawn(|| -> String { f"result {tl_get(local).number}" }); task.second() };
    sleep_ms(500);
    println_str(result(late));
    // This join waits already when the last owner goes away.
    let early = {
        let task = spawn(|| -> String { sleep_ms(1000); "result" });
        let other = task.second();
        let join = spawn(|| -> String { result(other) });
        sleep_ms(400);
        let _owner = task;
        join
    };
    println_str(match join_value(early) { Ok(text) => text, Err(_) => "no result" });
    0
}
"#;
    assert_program(dir.path(), source, "not found; not found; result");
}

#[test]
fn a_scope_waits_for_tasks_without_an_owner() {
    assert_task_output(
        r#"
fn first() -> Receiver[Int] effects { io, concurrency, time } capabilities { io, concurrency, time } {
    let (over, ends) = signal();
    let n = scoped(|scope: Scope| -> Int {
        scope_spawn(scope, || -> Work { sleep_ms(50); println_str("run a"); Work { r: open("a"), over: over } });
        println_str("body ends");
        5
    });
    println_str(f"scope {n}");
    ends
}
fn report(result: Result[Bool, ConcurrencyError]) -> () effects { io } capabilities { io } {
    match result { Ok(_) => println_str("ok"), Err(e) => println_str(code(e)) }
}
fn main() -> Int effects { io, concurrency, time } capabilities { io, concurrency, time } {
    println_str(gone(first()));
    // The scope still learns that one of its tasks was cancelled.
    scoped(|scope: Scope| -> Int {
        { let slow = scope_spawn(scope, || -> Int { sleep_ms(20); 1 }); let _ = cancel_value_task(slow); };
        report(scope_join_all(scope));
        report(scope_join_all(scope));
        match try_scope_spawn(scope, || -> Int { 1 }) { Ok(_) => println_str("ok"), Err(e) => println_str(code(e)) };
        0
    });
    // The other tasks of a scope still run when one of them stops with a panic.
    scoped(|scope: Scope| -> Int {
        { let one = scope_spawn(scope, || -> Int { 3 }); let _ = scope_spawn(scope, || -> Int { panic("stop") }); println_str(f"{join_value(one).unwrap_or(0)}"); };
        report(scope_join_all(scope));
        0
    });
    0
}
"#,
        "body ends; run a; close a; scope 5; over; cancelled; ok; cancelled; 3; panic",
    );
}

#[test]
fn atomics_and_thread_locals_close_with_their_last_owner() {
    assert_task_output(
        r#"
fn local() -> ThreadLocal[Res] effects { io, concurrency } capabilities { io, concurrency } {
    let here = thread_local(|| -> Res { open("local") });
    let task = spawn(|| -> Int { println_str(f"task {tl_get(here).name}"); 1 });
    let _joined = join_value(task);
    println_str("joined");
    here
}
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    {
        let here = local();
        println_str(f"main {tl_get(here).name}");
        tl_set(here, open("second"));
        println_str(tl_get(here).name);
    };
    println_str("gone");
    let sum = atomic_int(0);
    let on = atomic_bool(true);
    let mut tasks: Vec[Task[Int]] = [];
    for i in 0..8 {
        tasks = vec.push(tasks, spawn(|| -> Int {
            for k in 0..500 { atomic_add(sum, 1); };
            if atomic_swap_bool(on, false) { 1 } else { 0 }
        }));
    };
    let mut swapped = 0;
    for task in tasks { swapped = swapped + match join_value(task) { Ok(n) => n, Err(_) => 100 }; };
    println_str(f"{atomic_load(sum)} {swapped}");
    0
}
"#,
        "task local; close local; joined; main local; close local; second; close second; gone; 4000 1",
    );
}

#[test]
fn tl_get_without_a_thread_local_ends_the_program() {
    // It has no error to return, and it called itself for ever.
    // The number of a `thread_local` that failed is 0.
    for (number, message) in [
        (0, "requires failed in tl_get"),
        (999, "tl_get: the thread-local does not exist"),
    ] {
        let source = format!(
            "import std.concurrent;\nimport std.io;\nimport std.probe;\n\
             fn main() -> Int effects {{ io, concurrency }} \
             capabilities {{ io, concurrency }} {{\n    \
             let gone: ThreadLocal[String] = local_of({number});\n    \
             println_str(tl_get(gone));\n    0\n}}\n"
        );
        ends_with(&source, message);
    }
}

/// Runs a program that has to stop with `message`.
fn ends_with(source: &str, message: &str) {
    let dir = tempdir().expect("tempdir");
    let file = write_program(dir.path(), source);
    let output = Command::new(support::liyana())
        .env("LIYANA_STD_ROOT", dir.path().join("std"))
        .arg("run")
        .arg(&file)
        .output()
        .expect("run aic");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr={stderr}");
    assert!(stderr.contains(message), "{stderr}");
}

#[test]
fn there_is_no_fixed_number_of_tasks_scopes_atomics_and_locks() {
    assert_task_output(
        r#"
fn after_each_other(count: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let mut good = 0;
    let first = { let a = atomic_int(0); a.id() % 65536 };
    let mut slot = 0;
    for i in 0..count {
        spawn(|| -> String { f"nobody reads {i}" });
        let a = atomic_int(i);
        let b = atomic_bool(true);
        let t = thread_local(|| -> Int { i });
        let rw = new_rwlock(i);
        let inside = scoped(|scope: Scope| -> Int { let _task = scope_spawn(scope, || -> Int { i }); i });
        let read = match read_lock(rw) { Ok(n) => n, Err(_) => -1 };
        slot = a.id() % 65536;
        if atomic_load(a) == i && atomic_load_bool(b) && tl_get(t) == i && inside == i && read == i { good = good + 1; };
    };
    // Each atomic uses the place of the one before.
    if slot == first { good } else { 0 }
}
fn waits(stop: AtomicInt, n: Int) -> Task[Int] effects { concurrency, time } capabilities { concurrency, time } {
    spawn(|| -> Int { while atomic_load(stop) == 0 { sleep_ms(5); }; n })
}
fn at_the_same_time(count: Int) -> Int effects { concurrency, time } capabilities { concurrency, time } {
    let stop = atomic_int(0);
    let mut tasks: Vec[Task[Int]] = [];
    let mut numbers: Vec[AtomicInt] = [];
    let mut flags: Vec[AtomicBool] = [];
    let mut locals: Vec[ThreadLocal[Int]] = [];
    for i in 0..count {
        tasks = vec.push(tasks, waits(stop, i));
        numbers = vec.push(numbers, atomic_int(i));
        flags = vec.push(flags, atomic_bool(true));
        locals = vec.push(locals, thread_local(|| -> Int { i }));
    };
    let mut good = 0;
    for i in 0..count {
        if atomic_load(numbers[i]) == i && atomic_load_bool(flags[i]) && tl_get(locals[i]) == i { good = good + 1; };
    };
    atomic_store(stop, 1);
    for i in 0..count {
        match join_value(tasks[i]) { Ok(n) => if n == i { good = good + 1; } else { () }, Err(_) => () };
    };
    good
}
fn scopes(depth: Int) -> Int effects { concurrency } capabilities { concurrency } {
    if depth == 0 { 0 } else { scoped(|scope: Scope| -> Int { 1 + scopes(depth - 1) }) }
}
fn main() -> Int effects { io, concurrency, time } capabilities { io, concurrency, time } {
    print_int(after_each_other(10500));
    print_int(at_the_same_time(1000));
    print_int(scopes(1000));
    0
}
"#,
        "10500; 2000; 1000",
    );
}

#[test]
fn the_last_copy_of_a_file_operation_ends_it() {
    let dir = tempdir().expect("tempdir");
    let made = Command::new("mkfifo")
        .arg(dir.path().join("pipe"))
        .status()
        .expect("run mkfifo");
    assert!(made.success());
    let source = r#"
import std.concurrent;
import std.fs;
import std.io;
import std.probe;
import std.proc;
import std.time;

fn read(path: String) -> AsyncFsTextOp effects { fs, concurrency } capabilities { fs, concurrency } {
    match async_read_text_submit(path) { Ok(op) => op, Err(_) => text_op_of(0) }
}
fn text(op: AsyncFsTextOp) -> String effects { concurrency, time } capabilities { concurrency, time } {
    match async_wait_text(op, 10000) {
        Ok(text) => text,
        Err(err) => match err { NotFound => "not found", _ => "error" },
    }
}
fn active() -> Int effects { fs, concurrency } capabilities { fs, concurrency } {
    match async_runtime_pressure() { Ok(p) => p.active_ops, Err(_) => -1 }
}
fn main() -> Int effects { io, fs, concurrency, time, proc, env } capabilities { io, fs, concurrency, time, proc, env } {
    let _written = write_text("data.txt", "data");
    // 128 can run at the same time. Each one gives its place back at its end.
    let mut good = 0;
    let mut tries = 0;
    while good < 1000 && tries < 20000 {
        let op = read("data.txt");
        if op.id() > 0 { good = good + 1; } else { sleep_ms(1); };
        tries = tries + 1;
    };
    print_int(good);
    while active() > 0 && tries < 30000 { sleep_ms(1); tries = tries + 1; };
    // The copy keeps the operation, and only the first wait gets the result.
    let copy = { let first = read("data.txt"); first };
    let again = copy;
    println_str(text(copy));
    println_str(text(again));
    // A second name does not keep it.
    let other = { let op = read("data.txt"); op.second() };
    println_str(text(other));
    // The write waits until something reads the pipe. The end of its owner does not, and
    // a wait after that does not either.
    let writes = {
        let waits = async_write_text_submit("pipe", "written");
        let _same = waits;
        sleep_ms(20);
        match waits { Ok(op) => op.second(), Err(_) => bool_op_of(0) }
    };
    println_str(match async_wait_bool(writes, 10000) {
        Ok(_) => "result",
        Err(err) => match err { InvalidInput => "invalid input", _ => "error" },
    });
    println_str("goes on");
    println_str(match proc.run("cat pipe") { Ok(done) => done.stdout, Err(_) => "error" });
    tries = 0;
    while active() > 0 && tries < 5000 { sleep_ms(1); tries = tries + 1; };
    print_int(active());
    0
}
"#;
    assert_program(
        dir.path(),
        source,
        "1000; data; error; error; invalid input; goes on; written; 0",
    );
}

/// The objects in the leak report of the program.
fn reported_handles(dir: &Path, source: &str) -> serde_json::Value {
    let file = write_program(dir, &format!("{NET_PRELUDE}{source}"));
    let output = Command::new(support::liyana())
        .current_dir(dir)
        .env("LIYANA_STD_ROOT", dir.join("std"))
        .arg("run")
        .arg(&file)
        .arg("--check-leaks")
        .output()
        .expect("run aic");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report = stderr
        .lines()
        .find(|line| line.contains("open_handle_detected"))
        .unwrap_or_else(|| panic!("no report in {output:?}"));
    let report: serde_json::Value = serde_json::from_str(report).expect("report json");
    report["handles"].clone()
}

#[test]
fn the_leak_report_names_every_kind_of_object() {
    // The program ends while a task still has one of each.
    let source = r#"
fn holds_all(begun: Sender[Int], input: Receiver[Int]) -> Int effects { net, proc, env, concurrency } capabilities { net, proc, env, concurrency } {
    let l = listener();
    let client = stream(address(l));
    let server = accepted(l);
    let socket = udp();
    let process = child("exit 0");
    let lock = new_mutex(1);
    let table = new_rwlock(1);
    let shared = arc_new(1);
    let number = atomic_int(1);
    let flag = atomic_bool(true);
    let local = thread_local(|| -> Int { 1 });
    let waits = net.async_accept_submit(l, 60000);
    scoped(|scope: Scope| -> Int { let _sent = send(begun, 1); let _n = recv(input); 1 })
}
fn main() -> Int effects { net, proc, env, concurrency } capabilities { net, proc, env, concurrency } {
    let (begun, begins): (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let (go, input): (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let task = try_spawn(|| -> Int { let own = go; holds_all(begun, input) });
    let _n = recv(begins);
    0
}
"#;
    let dir = tempdir().expect("tempdir");
    assert_eq!(
        reported_handles(dir.path(), source),
        serde_json::json!({
            "Arc": 1, "AsyncOp": 1, "AtomicBool": 1, "AtomicInt": 1, "Channel": 2, "Mutex": 1, "ProcHandle": 1,
            "RwLock": 1, "Scope": 1, "Task": 1, "TcpListener": 1, "TcpStream": 2,
            "ThreadLocal": 1, "UdpSocket": 1,
        })
    );
}

#[test]
fn the_leak_report_names_a_tls_stream() {
    let Some(dir) = tls_dir() else { return };
    let source = r#"
fn main() -> Int effects { net, concurrency } capabilities { net, concurrency } {
    let (begun, begins): (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let (go, input): (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let task = try_spawn(|| -> Int {
        let own = go;
        let both = pair(listener());
        let _sent = send(begun, 1);
        let _n = recv(input);
        let client = both.0;
        client.id()
    });
    let _n = recv(begins);
    0
}
"#;
    assert_eq!(
        reported_handles(dir.path(), &format!("{TLS_PRELUDE}{source}")),
        serde_json::json!({"Channel": 2, "Task": 1, "TlsStream": 2})
    );
}

/// OpenSSL 3 frees its global data when the process ends, if nobody says that it must not. The
/// leak report waits for the task then, so the task works after that moment.
#[test]
fn a_task_still_uses_tls_after_the_end_of_main() {
    let Some(dir) = tls_dir() else { return };
    let source = r#"
fn says(from: TlsStream, to: TlsStream, text: String) -> String effects { net } capabilities { net } {
    let _sent = tls_send(from, text);
    match tls_recv(to, 64, 10000) { Ok(text) => text, Err(err) => tls_error(err) }
}
fn main() -> Int effects { io, net, concurrency, time } capabilities { io, net, concurrency, time } {
    let (begun, begins): (Sender[Int], Receiver[Int]) = buffered_channel(1);
    let _task = try_spawn(|| -> () {
        let l = listener();
        let (client, server) = pair(l);
        let _sent = send(begun, 1);
        sleep_ms(500);
        println_str(says(client, server, "an old connection"));
        let (client, server) = pair(l);
        println_str(says(client, server, "a new connection"));
    });
    let _n = recv(begins);
    println_str("main ends");
    0
}
"#;
    assert_program(
        dir.path(),
        &format!("{NET_PRELUDE}{TLS_PRELUDE}{source}"),
        "main ends; an old connection; a new connection",
    );
}

#[test]
fn a_last_use_hands_the_value_over_without_a_visible_change() {
    assert_output(
        r#"
struct Doc { title: String, lines: Vec[String] }
impl Doc {
    fn add(&mut self, line: String) -> Int { self.lines = vec.push(self.lines, line); self.lines.len }
}
fn text(n: Int) -> String { f"text {n}" }
fn show(v: Vec[String]) -> () effects { io } capabilities { io } {
    let mut out = "";
    for s in v { out = f"{out}[{s}]"; };
    println_str(out);
}
fn count(v: Vec[String], n: Int) -> Int { v.len * 10 + n }
fn twice(s: String) -> Vec[String] { [s, s] }
fn grow(v: Vec[String], n: Int) -> Vec[String] ensures result.len == v.len + n {
    let mut out = v;
    for i in 0..n { out = vec.push(out, text(i)); };
    out
}
fn first(v: Vec[String]) -> Result[String, String] {
    let head = match vec.get(v, 0) { Some(s) => Ok(s), None => Err("empty") }?;
    Ok(head)
}
fn main() -> Int effects { io } capabilities { io } {
    // Copies stay independent whichever of them is used last.
    let base = twice(text(1));
    let mut copy = base;
    copy[0] = "changed";
    show(copy);
    show(base);

    // An operand evaluated later changes or reads the variable.
    let mut v = twice(text(2));
    print_int(count(v, { v = vec.vec_of("new"); v.len }));
    v = vec.append(v, v);
    v = vec.push(v, f"{v.len}");
    show(v);

    // The last use on one path is not the last one on another.
    let mut kept = text(3);
    let mut round = 0;
    while round < 4 {
        round = round + 1;
        if round == 2 { continue; };
        let taken = kept;
        if round == 3 { kept = text(round); };
        println_str(taken);
    };

    // Fields, and methods that change their receiver.
    let mut doc = Doc { title: text(4), lines: grow(vec.new_vec(), 2) };
    let title = doc.title;
    doc.title = f"{title}!";
    print_int(doc.add(title) + doc.add(doc.title));
    let lines = doc.lines;
    show(lines);

    // Patterns and closures.
    let mut found = Some(text(5));
    match found { Some(s) => { found = None(); println_str(s); }, None => () };
    let words = twice(text(6));
    let read = || -> Int { words.len };
    print_int(read() + read());
    match first(twice(text(7))) { Ok(s) => println_str(s), Err(e) => println_str(e) };
    match first(vec.new_vec()) { Ok(s) => println_str(s), Err(e) => println_str(e) };
    0
}
"#,
        "[changed][text 1]; [text 1][text 1]; 21; [new][new][2]; text 3; text 3; text 3; \
         7; [text 0][text 1][text 4][text 4!]; text 5; 4; text 7; empty",
    );
}

#[test]
fn drop_runs_at_the_end_of_the_scope_after_a_last_use() {
    // A last use that only looks at a value must not drop it earlier. The loop
    // takes the elements out of `v`, and the closure takes `a` over.
    assert_output(
        r#"
struct Tag { name: String }
impl Drop[Tag] { fn drop(self: Tag) -> () effects { io } capabilities { io } { println_str(f"drop {self.name}"); } }
struct Box { tag: Tag, n: Int }
fn use_tag(t: Tag) -> () effects { io } capabilities { io } { println_str(f"use {t.name}"); }
fn main() -> Int effects { io } capabilities { io } {
    let a = Tag { name: "a" };
    let b = Box { tag: Tag { name: "b" }, n: 1 };
    use_tag(a);
    use_tag(b.tag);
    let v = vec.vec_of(Tag { name: "v" });
    for t in v { use_tag(t); };
    let f = || -> () { let held = a.name; () };
    println_str("end");
    0
}
"#,
        "use a; use b; use v; drop v; end; drop a; drop b",
    );
}

/// A variable that owns its value on one path, and is a name for a kept value on another
/// one. What a function returns of it stays open for as long as somebody has it (defect 216).
#[test]
fn a_value_with_an_owner_on_one_path_only_outlives_its_variable() {
    assert_output(
        r#"
fn table() -> Map[String, Int] {
    let m: Map[String, Int] = map.new_map();
    map.insert(m, "k", 1);
    m
}
fn same[T](value: T) -> T { value }
fn maybe(m: Map[String, Int]) -> Option[Map[String, Int]] { Some(m) }
fn either(a: Arc[Map[String, Int]], all: Bool) -> Map[String, Int]
    effects { concurrency } capabilities { concurrency }
{
    if !all { return table(); };
    let Ok(view) = arc_get(a) else { return map.new_map() };
    view
}
fn result(a: Arc[Map[String, Int]], all: Bool) -> Map[String, Int]
    effects { concurrency } capabilities { concurrency }
{
    let m = either(a, all);
    same(m)
}
fn shared(a: Arc[Map[String, Int]], all: Bool) -> String
    effects { concurrency } capabilities { concurrency }
{
    let mut m = either(a, all);
    m = same(m);
    let first = map.size(m);
    m = map.insert(m, "k", 2);
    m = map.update(m, "k", 0, |n: Int| -> Int { n + 1 });
    let second = map.size(m);
    let inner = { let k = either(a, all); maybe(k) };
    let third = match inner { Some(k) => map.size(k), None => 0 };
    f"{first} {second} {third} {map.size(result(a, all))}"
}
fn listed(all: Bool) -> String {
    let maps = [table()];
    let from_block = { let m = if all { maps[0] } else { table() }; same(m) };
    let mut later = table();
    if all { later = maps[0]; };
    let from_later = { let m = later; same(m) };
    let sets = [set.add(set.new_set(), 1)];
    let of_set = { let s = if all { sets[0] } else { set.add(set.new_set(), 2) }; same(s) };
    let buffers = [buffer.new_buffer(8)];
    let of_buffer = { let b = if all { buffers[0] } else { buffer.new_buffer(8) }; same(b) };
    let written = buffer.buf_write_u8(of_buffer, 7).is_ok();
    f"{map.size(from_block)} {map.size(from_later)} {set.set_size(of_set)} {written}"
}
fn drops(all: Bool) -> () effects { io } capabilities { io } {
    let kept = [open("kept")];
    let mut r = if all { kept[0] } else { open("new") };
    r = pass(r);
    r = pass(r);
    look(r);
    let part = { let p = if all { kept[0] } else { open("part") }; pass(p) };
    look(part);
    // Nothing keeps these results.
    let m = if all { kept[0] } else { open("last") };
    for i in 0..2 { let _ = pass(m); };
    println_str("end");
}
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let Ok(a) = try_arc_new(table()) else { return 1 };
    for all in [false, true] {
        println_str(shared(a, all));
        println_str(listed(all));
        drops(all);
    };
    let Ok(m) = arc_get(a) else { return 2 };
    println_int(map.size(m));
    0
}
"#,
        "1 1 1 1;
         1 1 1 true;
         look new 0;
         look part 0;
         end;
         close last;
         close part;
         close new;
         close kept;
         1 1 1 1;
         1 1 1 true;
         look kept 0;
         look kept 0;
         end;
         close kept;
         1",
    );
}

/// Two values share the buffer of a vector, or the cell of a box, and one of them changes.
/// The copy owns the other elements too, so they stay open when the first one goes.
#[test]
fn the_copy_of_a_shared_vector_keeps_its_elements_open() {
    assert_output(
        r#"
struct Node { r: Res, m: Map[Int, Int], next: Option[Box[Node]] }
fn table() -> Map[Int, Int] { map.insert(map.new_map(), 1, 1) }
fn node(name: String) -> Node { Node { r: open(name), m: table(), next: None } }
fn main() -> Int effects { io } capabilities { io } {
    let mut v = [[table(), table()]];
    { let a = v[0]; v[0][0] = map.new_map(); };
    println_str(f"{map.size(v[0][0])} {map.size(v[0][1])}");
    let mut w = [[open("a"), open("b")]];
    { let a = w[0]; w[0][0] = open("c"); println_str("inner"); };
    look(w[0][0]);
    look(w[0][1]);
    w = [];
    let mut n = [node("d")];
    n[0].next = Some(box.new_box(node("e")));
    { let a = n[0]; n[0].r = open("f"); println_str("node"); };
    match n[0].next { Some(x) => println_str(f"{(*x).r.name} {map.size((*x).m)}"), None => () };
    println_str("end");
    0
}
"#,
        "0 1;
         inner;
         close a;
         look c 0;
         look b 0;
         close c;
         close b;
         close d;
         node;
         e 1;
         end;
         close f;
         close e",
    );
}

/// A call gets a value and can change the place of the value through a `RefMut`, a
/// `&mut self` receiver or a closure. The value stays open until the call is over.
#[test]
fn an_argument_stays_open_when_the_call_changes_its_place() {
    assert_output(
        r#"
type Maps = Vec[Map[Int, Int]];
struct Desk { maps: Vec[Map[Int, Int]], own: Map[Int, Int], res: Vec[Res], one: Res }
impl Desk {
    fn swap(&mut self, m: Map[Int, Int]) -> Int { self.maps = []; self.own = map.new_map(); map.size(m) }
    fn change(&mut self, r: Res) -> () effects { io } capabilities { io } { self.res = []; self.one = open("8"); look(r); }
}
fn table() -> Map[Int, Int] { map.insert(map.new_map(), 1, 1) }
fn desk() -> Desk { Desk { maps: [table()], own: table(), res: [open("in")], one: open("one") } }
fn first(v: Maps) -> Map[Int, Int] { v[0] }
fn put(m: Map[Int, Int], r: RefMut[Maps]) -> Int { (*r)[0] = map.new_map(); map.size(m) }
fn empty(m: Map[Int, Int], r: RefMut[Maps]) -> Int { *r = []; map.size(m) }
fn drained(s: Set[Int], r: RefMut[Vec[Set[Int]]]) -> Int { *r = []; set.set_size(s) }
fn inner(m: Map[Int, Int], r: RefMut[Vec[Maps]]) -> Int { (*r)[0][0] = map.new_map(); map.size(m) }
fn generic[T](a: T, r: RefMut[Vec[T]], n: T, f: Fn(Ref[T]) -> Int) -> Int { (*r)[0] = n; f(&a) }
fn after[effect E](m: Map[Int, Int], f: Fn() -> Int effects { E }) -> Int effects { E } { f(); map.size(m) }
fn look_after[effect E](r: Res, f: Fn() -> Int effects { E }) -> () effects { io, E } capabilities { io } { f(); look(r); }
fn seen(x: Res, r: RefMut[Vec[Res]]) -> () effects { io } capabilities { io } { (*r)[0] = open("new"); look(x); }
fn maps() -> String {
    let mut v = [table(), table()];
    let element = put(v[0], &mut v);
    let mut w = [table(), table()];
    let a = w[0];
    let name = put(a, &mut w);
    let mut x = [table()];
    let result = empty(first(x), &mut x);
    let mut y = [table(), table(), table()];
    let r = &mut y;
    let closure = after((*r)[0], || -> Int { (*r)[0] = map.new_map(); 1 });
    let b = (*r)[1];
    let of_name = after(b, || -> Int { *r = []; 1 });
    let mut s = [set.add(set.new_set(), 1)];
    let of_set = drained(s[0], &mut s);
    let mut n = [[table(), table()]];
    let deep = inner(n[0][0], &mut n);
    let mut g = [table()];
    let of_type = generic(g[0], &mut g, map.new_map(), |m: Ref[Map[Int, Int]]| -> Int { map.size(*m) });
    let mut loops = 0;
    let mut l = [table(), table()];
    for i in 0..2 { loops = loops + put(l[i], &mut l); };
    f"{element} {name} {result} {closure} {of_name} {of_set} {deep} {map.size(n[0][1])} {of_type} {loops}"
}
fn main() -> Int effects { io } capabilities { io } {
    println_str(maps());
    let mut d = desk();
    println_str(f"{d.swap(d.maps[0])} {d.maps.len}");
    let mut e = desk();
    println_str(f"{e.swap(e.own)} {map.size(e.own)}");
    d.change(d.res[0]);
    d.change(d.one);
    let mut v = [open("1"), open("2")];
    seen(v[0], &mut v);
    let a = v[1];
    let r = &mut v;
    let f = || -> Int { *r = []; 1 };
    let r = 5;
    look_after(a, f);
    println_str(f"end {r}");
    0
}
"#,
        "1 1 1 1 1 1 1 1 1 2;
         1 0;
         1 0;
         look in 0;
         close in;
         close one;
         look 8 0;
         close 8;
         look 1 0;
         close 1;
         look 2 0;
         close new;
         close 2;
         end 5;
         close in;
         close one;
         close 8",
    );
}

/// A name goes from one part of a value to the next one. The value keeps all of them.
#[test]
fn a_name_walks_down_a_value_that_stays_whole() {
    assert_output(
        r#"
struct Tree { own: Res, parts: Vec[Tree] }
fn tree(name: String, parts: Vec[Tree]) -> Tree { Tree { own: open(name), parts: parts } }
fn walk(x: Tree) -> () effects { io } capabilities { io } {
    let mut at = x;
    while at.parts.len > 0 { at = at.parts[0]; };
    look(at.own);
}
fn main() -> Int effects { io } capabilities { io } {
    let all = tree("top", [tree("mid", [tree("low", [])])]);
    walk(all);
    let mut at = all.parts[0];
    while at.parts.len > 0 { at = at.parts[0]; };
    look(at.own);
    let mut one = tree("old", [tree("new", [])]);
    one = match vec.take_at(one.parts, 0) { (Some(x), _) => x, (None, _) => tree("none", []) };
    println_str("taken");
    look(one.own);
    0
}
"#,
        "look low 0;
         look low 0;
         close old;
         taken;
         look new 0;
         close new;
         close top;
         close mid;
         close low",
    );
}
