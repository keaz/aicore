//! `map.update` (#654): it changes a value in its place, with one search and without a
//! second owner of the value.
//!
//! Each program runs without optimization under `--check-leaks`, which reports a key or
//! value that is never released and stops at one that is released twice, then with
//! `--release`, and then as a program in 16 parts.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::tempdir;

mod support;

const PRELUDE: &str = r#"
import std.box;
import std.concurrent;
import std.io;
import std.map;
import std.option;
import std.panic;
import std.string;
import std.traits;
import std.vec;

type Lists = Map[Int, Vec[Int]];

// The entries of a map. Each list starts with its key.
fn start() -> Lists { let m: Lists = map.new_map(); for key in 0..4 { map.insert(m, key, [key]); }; m }
fn show(name: String, m: Lists) -> () effects { io } capabilities { io } {
    let mut out = f"{name} {map.size(m)}:";
    for entry in map.entries(m) { if entry.key < 10 { out = f"{out} {entry.key}={entry.value.debug()}"; }; };
    println_str(out);
}

// All keys have the same hash, and the notes of two equal keys can be different.
struct Same { id: Int, note: String }
impl Hash[Same] { fn hash(self: Same) -> UInt64 { 7 } }
impl Eq[Same] { fn eq(self: Same, other: Same) -> Bool { self.id == other.id } }
"#;

fn aic(args: &[&str], parts: &str, file: &Path) -> Output {
    Command::new(support::aic())
        .args(args)
        .arg(file)
        .env("AIC_LEAK_TRACE", "1")
        .env("AIC_BUILD_PARTS", parts)
        .output()
        .expect("run aic")
}

fn assert_lines(source: &str, expected: &[&str]) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    std::fs::write(&file, format!("{PRELUDE}{source}")).expect("write source");
    for (option, parts) in [("--check-leaks", "1"), ("--release", "1"), ("-O0", "16")] {
        let output = aic(&["run", option], parts, &file);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            stdout.lines().collect::<Vec<_>>(),
            expected,
            "{option} stderr={stderr}"
        );
        assert_eq!(output.status.code(), Some(0), "{option} stderr={stderr}");
    }
}

#[test]
fn update_changes_an_entry_or_adds_one() {
    assert_lines(
        r#"
fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let mut m = start();
    let Ok(calls) = try_atomic_int(0) else { return 1; };
    m = map.update(m, 9, [70], |v| { let _ = atomic_add(calls, 1); vec.push(v, 1) });
    m = map.update(m, 1, [70], |v| { let _ = atomic_add(calls, 1); vec.push(v, 1) });
    show(f"{atomic_load(calls)} calls,", m);

    // Another owner of the value keeps it.
    let kept = map.get(m, 1).unwrap_or([]);
    map.update(m, 1, [], |v| { let mut list = v; list[0] = 50; list });
    show(f"kept {kept.debug()},", m);

    // The function can use another map of the same type.
    let other = start();
    map.update(m, 2, [], |v| {
        map.update(other, 2, [], |w| vec.push(w, 5));
        map.update(other, 7, [], |w| vec.push(w, 6));
        show("other", other);
        vec.push(v, map.size(other))
    });
    show("two maps", m);

    // The storage grows, also with the new entry of an update.
    for key in 100..200 { map.update(m, key, [key], |v| vec.push(v, key)); };
    for key in 100..200 { map.update(m, key, [], |v| vec.push(v, 1)); };
    let mut sum = 0;
    for key in 100..200 { let v = m[key]; sum = sum + v.len * 1000 + v[0] - v[1] + v[2]; };
    show(f"sum {sum},", m);

    // A removed key is new again.
    map.remove(m, 3);
    map.update(m, 3, [60], |v| vec.push(v, 61));
    map.clear(m);
    map.update(m, 3, [62], |v| v);
    show("cleared", m);
    0
}
"#,
        &[
            "2 calls, 5: 0=[0] 1=[1, 1] 2=[2] 3=[3] 9=[70, 1]",
            "kept [1, 1], 5: 0=[0] 1=[50, 1] 2=[2] 3=[3] 9=[70, 1]",
            "other 5: 0=[0] 1=[1] 2=[2, 5] 3=[3] 7=[6]",
            "two maps 5: 0=[0] 1=[50, 1] 2=[2, 5] 3=[3] 9=[70, 1]",
            "sum 300100, 105: 0=[0] 1=[50, 1] 2=[2, 5] 3=[3] 9=[70, 1]",
            "cleared 1: 3=[62]",
        ],
    );
}

/// The first key stays, as with `insert`, and an update does not change the order.
#[test]
fn update_keeps_the_key_and_the_order() {
    assert_lines(
        r#"
fn main() -> Int effects { io } capabilities { io } {
    let m: Map[Same, Vec[String]] = map.new_map();
    for turn in 0..60 {
        let key = Same { id: (turn * 7) % 20, note: f"note {turn}" };
        map.update(m, key, [f"first {turn}"], |v| vec.push(v, f"turn {turn}"));
    };
    let all = map.entries(m);
    println_str(f"{all.len} {all[0].key.id} {all[1].key.id} {all[19].key.id}");
    println_str(f"{all[1].key.note} {all[1].value.debug()}");
    let mut entries = 0;
    for entry in all { if entry.value.len == 4 { entries = entries + 1; }; };
    println_int(entries);
    0
}
"#,
        &[
            "20 0 7 13",
            r#"note 1 ["first 1", "turn 1", "turn 21", "turn 41"]"#,
            "20",
        ],
    );
}

#[test]
fn update_works_for_each_kind_of_key_and_value() {
    assert_lines(
        r#"
trait Speak { fn speak(self: Self) -> String; }
struct Dog { name: String, tags: Vec[String] }
impl Speak[Dog] { fn speak(self: Dog) -> String { f"{self.name} {self.tags.debug()}" } }
#[derive(Hash)]
enum Shape { Dot, Line(Int), Text(String) }
struct Big { a: Int, b: String, c: Vec[Int], d: Option[String], e: (Int, Float) }

fn count[K](keys: Vec[K]) -> Map[K, Int] {
    let m: Map[K, Int] = map.new_map();
    for key in keys { map.update(m, key, 0, |n| n + 1); };
    m
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(count([3, 1, 3]).debug());
    println_str(count(["b", "a", "b", "b"]).debug());
    println_str(count([true, false, true]).debug());
    println_str(count(['x', 'x', 'y']).debug());
    println_str(count([(1, "a"), (2, "b"), (1, "a")]).debug());
    println_str(count([Some("a"), None, Some("a")]).debug());
    println_str(count([["a", "b"], [], ["a", "b"]]).debug());
    println_int(map.size(count([Dot, Line(1), Line(2), Text("t"), Line(1), Text("t")])));
    println_int(map.size(count([18446744073709551615u64, 1u64])));

    let units: Map[Int, ()] = map.new_map();
    map.update(units, 1, (), |u| u);
    map.update(units, 1, (), |u| u);
    println_int(map.size(units));

    let texts: Map[String, String] = map.new_map();
    for n in 0..5 { map.update(texts, "t", f"start {n}", |t| f"{t}, {n}"); };
    println_str(texts["t"]);

    let flags: Map[Int, Bool] = map.new_map();
    for n in 0..3 { map.update(flags, 1, false, |b| !b); };
    println_str(flags.debug());

    let bigs: Map[Int, Big] = map.new_map();
    for n in 0..3 {
        map.update(bigs, 1, Big { a: 0, b: "", c: [], d: None, e: (0, 0.5) }, |big| {
            Big { a: big.a + n, b: f"{big.b}{n}", c: vec.push(big.c, n), d: Some(big.b), e: (n, big.e.1 * 2.0) }
        });
    };
    let big = bigs[1];
    println_str(f"{big.a} {big.b} {big.c.debug()} {big.d.debug()} {big.e.0} {big.e.1}");

    let jobs: Map[String, Fn(Int) -> Int] = map.new_map();
    for n in 1..4 { map.update(jobs, "job", |x: Int| -> Int { x }, |job| |x: Int| -> Int { job(x) * 10 + n }); };
    match map.get(jobs, "job") { Some(job) => println_int(job(7)), None => println_int(0) };

    let pets: Map[Int, dyn Speak] = map.new_map();
    let rex: dyn Speak = Dog { name: "rex", tags: [] };
    for n in 0..2 {
        map.update(pets, 1, rex, |old| -> dyn Speak { Dog { name: old.speak(), tags: [f"{n}"] } });
    };
    println_str(pets[1].speak());

    let boxes: Map[Int, Box[Int]] = map.new_map();
    for n in 0..4 { map.update(boxes, 1, box.new_box(100), |b| box.new_box(*b + n)); };
    println_int(*boxes[1]);
    0
}
"#,
        &[
            "{1: 1, 3: 2}",
            r#"{"a": 1, "b": 3}"#,
            "{false: 1, true: 2}",
            "{'x': 2, 'y': 1}",
            r#"{(1, "a"): 2, (2, "b"): 1}"#,
            r#"{None: 1, Some("a"): 2}"#,
            r#"{[]: 1, ["a", "b"]: 2}"#,
            "4",
            "2",
            "1",
            "start 0, 0, 1, 2, 3, 4",
            "{1: true}",
            r#"3 012 [0, 1, 2] Some("01") 2 4.0"#,
            "7123",
            r#"rex [] ["0"] ["1"]"#,
            "106",
        ],
    );
}

/// The entry of the call is gone, and everything else stays. The map uses the places of the
/// lost entries again.
#[test]
fn a_panic_in_the_function_loses_only_its_entry() {
    assert_lines(
        r#"
fn main() -> Int effects { io, panic } capabilities { io } {
    let m = start();
    // The closure keeps the map between its calls.
    let run = |step: String, key: Int| -> Bool {
        match step {
            "remove" => { map.remove(m, key); },
            "has" => (),
            "fail" | "add" => { map.update(m, key, [key, 8], |v| { if step == "fail" { panic(f"no {v.debug()}") } else { vec.push(v, 9) } }); },
            _ => show(step, m),
        };
        map.contains_key(m, key)
    };
    let fails = |step: String, key: Int| -> Bool { panic.catch(|| { let _ = run(step, key); }).is_err() };
    // A known key, a new one, and the lost one again.
    let results = [fails("fail", 1), fails("fail", 8), fails("add", 2), fails("add", 1)];
    let _ = run(results.debug(), 0);
    // Many lost entries, in a map with an index.
    for turn in 0..40 {
        for key in 100..130 { let _ = fails("add", key); };
        for key in 100..130 { let _ = fails(if key % 3 != 0 { "fail" } else { "add" }, key); };
    };
    let mut found = 0;
    for key in 100..130 { if run("has", key) { found = found + 1; }; };
    let _ = run(f"found {found},", 0);
    for key in 100..130 { let _ = run("remove", key); };
    let _ = run("removed", 0);
    0
}
"#,
        &[
            "[true, true, false, false] 4: 0=[0] 1=[1, 8, 9] 2=[2, 9] 3=[3]",
            "found 10, 14: 0=[0] 1=[1, 8, 9] 2=[2, 9] 3=[3]",
            "removed 4: 0=[0] 1=[1, 8, 9] 2=[2, 9] 3=[3]",
        ],
    );
}

/// The comparison of the keys can panic too. The map did not lose the entry then.
#[test]
fn a_panic_in_the_comparison_changes_nothing() {
    assert_lines(
        r#"
struct Key { id: Int, name: String }
impl Hash[Key] { fn hash(self: Key) -> UInt64 { 7 } }
impl Eq[Key] {
    fn eq(self: Key, other: Key) -> Bool {
        let ids = [0, 1, 2];
        ids[self.id] == ids[other.id]
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let m: Map[Key, Vec[String]] = map.new_map();
    // The closure keeps the map between its calls.
    let run = |id: Int| -> String {
        if id > 0 {
            let key = Key { id: id, name: f"key {id}" };
            map.update(m, key, [f"first {id}"], |v| vec.push(v, f"turn {id}"));
        };
        map.values(m).debug()
    };
    for id in [1, 2, 3, 1] {
        let failed = panic.catch(|| { let _ = run(id); }).is_err();
        println_str(f"{failed} {run(0)}");
    };
    0
}
"#,
        &[
            r#"false [["first 1", "turn 1"]]"#,
            r#"false [["first 1", "turn 1"], ["first 2", "turn 2"]]"#,
            r#"true [["first 1", "turn 1"], ["first 2", "turn 2"]]"#,
            r#"false [["first 1", "turn 1", "turn 1"], ["first 2", "turn 2"]]"#,
        ],
    );
}

/// The functions in the map own a value with a `drop` method, which adds its number.
#[test]
fn each_value_ends_once() {
    assert_lines(
        r#"
trait Drop[T] { fn drop(self: T) -> () effects { concurrency } capabilities { concurrency }; }
struct Noisy { number: Int, seen: AtomicInt }
impl Drop[Noisy] {
    fn drop(self: Noisy) -> () effects { concurrency } capabilities { concurrency } {
        let _ = atomic_add(self.seen, self.number);
    }
}
type Job = Fn() -> Int effects { concurrency };

fn job(number: Int, seen: AtomicInt) -> (Fn() -> Int effects { concurrency }) effects { concurrency } capabilities { concurrency } {
    let noisy = Noisy { number: number, seen: seen };
    || -> Int { noisy.number }
}

fn main() -> Int effects { concurrency, io, panic } capabilities { concurrency, io } {
    let Ok(seen) = try_atomic_int(0) else { return 1; };
    {
        let m: Map[Int, Job] = map.new_map();
        map.update(m, 1, job(1, seen), |f| f);
        println_int(atomic_load(seen));
        map.update(m, 1, job(10, seen), |f| f);
        println_int(atomic_load(seen));
        map.update(m, 1, job(100, seen), |_f| job(1000, seen));
        println_int(atomic_load(seen));
    };
    println_int(atomic_load(seen));
    let end = panic.catch(|| {
        let m: Map[Int, Job] = map.new_map();
        map.insert(m, 1, job(10000, seen));
        map.update(m, 1, job(20000, seen), |f| if f() > 0 { panic("lost") } else { f });
    });
    println_str(f"{end.is_err()} {atomic_load(seen)}");
    0
}
"#,
        &["0", "10", "111", "1111", "true 31111"],
    );
}

/// The map from an `Arc` is another map, so nothing that the function does with it changes the
/// one that `update` works on.
#[test]
fn the_function_gets_another_map_from_an_arc() {
    assert_lines(
        r#"
fn fill(m: Lists) -> Lists { map.clear(m); for key in 0..4 { map.insert(m, key, [key]); }; m }

fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let shared = arc_new(start());
    let Ok(m) = arc_get(shared) else { return 1; };
    map.update(m, 1, [], |v| vec.push(v, 7));
    show("plain", m);
    fill(m);
    let a = arc_clone(shared);
    map.update(m, 1, [], |v| { let Ok(same) = arc_get(a) else { return v; }; vec.push(v, map.get(same, 1).unwrap_or([8, 8, 8, 8]).len) });
    show("reads the key", m);
    fill(m);
    let b = arc_clone(shared);
    map.update(m, 1, [], |v| { let Ok(same) = arc_get(b) else { return v; }; for key in 100..200 { map.insert(same, key, []); }; vec.push(v, 7) });
    show("grows", m);
    fill(m);
    let c = arc_clone(shared);
    map.update(m, 1, [], |v| { let Ok(same) = arc_get(c) else { return v; }; map.remove(same, 1); vec.push(v, 7) });
    show("removes the key", m);
    fill(m);
    let d = arc_clone(shared);
    map.update(m, 9, [], |v| { let Ok(same) = arc_get(d) else { return v; }; map.insert(same, 9, [60, 61]); vec.push(v, 7) });
    show("inserts the key", m);
    fill(m);
    let e = arc_clone(shared);
    map.update(m, 1, [], |v| { let Ok(same) = arc_get(e) else { return v; }; map.clear(same); vec.push(v, 7) });
    show("clears", m);
    fill(m);
    let f = arc_clone(shared);
    map.update(m, 1, [], |v| { let Ok(same) = arc_get(f) else { return v; }; map.update(same, 1, [], |w| vec.push(w, 5)); vec.push(v, 7) });
    show("nested", m);
    0
}
"#,
        &[
            "plain 4: 0=[0] 1=[1, 7] 2=[2] 3=[3]",
            "reads the key 4: 0=[0] 1=[1, 1] 2=[2] 3=[3]",
            "grows 4: 0=[0] 1=[1, 7] 2=[2] 3=[3]",
            "removes the key 4: 0=[0] 1=[1, 7] 2=[2] 3=[3]",
            "inserts the key 5: 0=[0] 1=[1] 2=[2] 3=[3] 9=[7]",
            "clears 4: 0=[0] 1=[1, 7] 2=[2] 3=[3]",
            "nested 4: 0=[0] 1=[1, 7] 2=[2] 3=[3]",
        ],
    );
}

/// A map that only one thread has can also reach the function: through a `RefMut`. It does
/// not have the key while the function runs, and the result of the function is what stays.
/// `tl_get` gives another map, so nothing that the function does with that one shows here.
#[test]
fn the_function_can_use_the_same_map_in_one_thread() {
    assert_lines(
        r#"
fn asks(m: RefMut[Lists]) -> () { map.update(*m, 1, [], |v| vec.push(v, map.size(*m) * 10 + map.get(*m, 1).unwrap_or([]).len)); }
fn grows(m: RefMut[Lists]) -> () { map.update(*m, 1, [], |v| { for key in 100..200 { map.insert(*m, key, []); }; vec.push(v, 7) }); }
fn removes(m: RefMut[Lists]) -> () { map.update(*m, 1, [], |v| { map.remove(*m, 0); map.remove(*m, 1); map.remove(*m, 3); vec.push(v, 7) }); }
fn inserts(m: RefMut[Lists]) -> () { map.update(*m, 1, [], |v| { map.insert(*m, 1, [5]); map.insert(*m, 6, v); vec.push(v, 7) }); }
fn clears(m: RefMut[Lists]) -> () { map.update(*m, 1, [], |v| { map.clear(*m); map.insert(*m, 8, []); vec.push(v, 7) }); }
fn nested(m: RefMut[Lists]) -> () { map.update(*m, 1, [], |v| { map.update(*m, 1, [], |w| vec.push(w, 5)); vec.push(v, 7) }); }
fn others(m: RefMut[Lists]) -> () {
    map.update(*m, 1, [], |v| {
        map.update(*m, 2, [], |w| vec.push(w, 5));
        map.update(*m, 8, [], |w| vec.push(w, 5));
        vec.push(v, 7)
    });
}

fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let mut a = start(); asks(&mut a); show("asks", a);
    let mut b = start(); grows(&mut b); show("grows", b);
    let mut c = start(); removes(&mut c); show("removes", c);
    let mut d = start(); inserts(&mut d); show("inserts", d);
    let mut e = start(); clears(&mut e); show("clears", e);
    let mut f = start(); nested(&mut f); show("nested", f);
    let mut g = start(); others(&mut g); show("others", g);

    let Ok(local) = try_thread_local(start) else { return 1; };
    let mine = tl_get(local);
    map.update(mine, 1, [], |v| { let other = map.insert(tl_get(local), 7, v); vec.push(v, map.size(other)) });
    show("thread", mine);
    show("kept", tl_get(local));
    0
}
"#,
        &[
            "asks 4: 0=[0] 1=[1, 30] 2=[2] 3=[3]",
            "grows 104: 0=[0] 1=[1, 7] 2=[2] 3=[3]",
            "removes 2: 1=[1, 7] 2=[2]",
            "inserts 5: 0=[0] 1=[1, 7] 2=[2] 3=[3] 6=[1]",
            "clears 2: 1=[1, 7] 8=[]",
            "nested 4: 0=[0] 1=[1, 7] 2=[2] 3=[3]",
            "others 5: 0=[0] 1=[1, 7] 2=[2, 5] 3=[3] 8=[5]",
            "thread 4: 0=[0] 1=[1, 5] 2=[2] 3=[3]",
            "kept 4: 0=[0] 1=[1] 2=[2] 3=[3]",
        ],
    );
}

/// `vec.push` in the function adds to the list in its place. With `get` and `insert`, each
/// call copies the list. No report shows a second owner of the value.
#[test]
fn a_list_in_a_map_changes_without_a_copy() {
    let source = |body: &str| {
        format!(
            "import std.io;\nimport std.map;\nimport std.option;\nimport std.vec;\n\
             fn main() -> Int effects {{ io }} capabilities {{ io }} {{\n    \
             let mut m: Map[Int, Vec[Int]] = map.new_map();\n    \
             for n in 0..2000 {{ {body} }};\n    println_int(m[1].len);\n    0\n}}\n"
        )
    };
    let update = source(
        "m = map.update(m, n % 2, [], |v| { let mut list = vec.push(v, n); list[0] = n; list });",
    );
    let insert = source(
        "let mut list = vec.push(map.get(m, n % 2).unwrap_or([]), n); list[0] = n; \
         m = map.insert(m, n % 2, list);",
    );
    let allocations = |source: &str| {
        let dir = tempdir().expect("tempdir");
        let file = dir.path().join("main.aic");
        std::fs::write(&file, source).expect("write source");
        let shares = aic(&["check", "--report-shares"], "1", &file);
        let shares = String::from_utf8_lossy(&shares.stdout).into_owned();
        assert!(shares.contains("shares: none"), "{shares}");
        let output = Command::new(support::aic())
            .args(["run", "--check-leaks"])
            .arg(&file)
            .env("AIC_LEAK_STATS", "1")
            .output()
            .expect("run aic");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "1000\n");
        let stderr = String::from_utf8_lossy(&output.stderr);
        let usage = stderr
            .lines()
            .find(|line| line.contains("\"memory_usage\""))
            .unwrap_or_else(|| panic!("missing memory_usage in {stderr}"));
        let usage: serde_json::Value = serde_json::from_str(usage).expect("usage json");
        usage["allocations"].as_u64().expect("allocations")
    };
    let (update, insert) = (allocations(&update), allocations(&insert));
    assert!(update < 100, "{update} allocations");
    assert!(insert > 1900, "{insert} allocations");
}
