//! `m[key]` and `map.get(m, key)` read a value in the place where the map keeps it (#666).
//! The program gets an owner of the value when the map changes before the last use, so the
//! output is the same as with an owner for each read.
//!
//! Each case runs with a map of its own and with one that other threads can reach. The
//! programs run with AddressSanitizer, which sees each use of a released value.

use std::process::Command;
use std::thread;

use tempfile::tempdir;

mod support;

const PRELUDE: &str = r#"import std.concurrent;
import std.io;
import std.map;
import std.option;
import std.panic;
import std.string;
import std.traits;
import std.vec;

struct Info { name: String, list: Vec[Int] }
struct Bag { a: Info, n: Int }
struct Hold { m: Map[String, Info] }
impl Hold {
    fn wipe(&mut self) -> Int { let _ = map.clear(self.m); 1 }
    fn both(&mut self, a: Info) -> String { let _ = map.clear(self.m); show(a) }
}

fn info(i: Int) -> Info { Info { name: f"n{i}", list: [i, i + 1, i + 2] } }
fn raised(i: Info) -> Info { let mut c = i; c.list[0] = 77; c }
fn show(i: Info) -> String { f"{i.name}:{i.list.debug()}" }
fn see(a: Info, n: Int) -> String { f"{show(a)} {n}" }
fn show_list(a: Vec[Int], n: Int) -> String { f"{a.debug()} {n}" }
fn renew(a: Info, m: RefMut[Map[String, Info]]) -> String { *m = map.new_map(); show(a) }
fn two(a: Info, b: Info, h: RefMut[Hold]) -> String { h.wipe(); show(a) + show(b) }
fn wipe(m: Map[String, Info]) -> (Map[String, Info], Int) { map.clear(m); (m, 1) }
fn cleared(m: RefMut[Map[String, Info]]) -> Vec[Int] { map.clear(*m); [1, 2, 3] }
fn have(m: Map[String, Info], key: String) -> Map[String, Info] {
    if map.contains_key(m, key) { m } else { map.insert(m, key, info(5)) }
}

fn own() -> Map[String, Info] {
    let m: Map[String, Info] = map.new_map();
    for i in 0..3 { map.insert(m, f"k{i}", info(i)); };
    m
}

// The same entries, in a map that other threads can reach when `all` is true.
fn table(all: Bool) -> Map[String, Info] effects { concurrency } capabilities { concurrency } {
    if !all { return own(); };
    let Ok(shared) = try_arc_new(own()) else { return map.new_map() };
    let Ok(view) = arc_get(shared) else { return map.new_map() };
    view
}
"#;

fn run(option: &str, source: &str) -> String {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, format!("{PRELUDE}{source}")).expect("write program");
    let output = Command::new(support::liyana())
        .args(["run", option])
        .arg(&file)
        .output()
        .expect("run aic");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{option}: {stderr}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Each case is the body of a function with the parameter `all`, and the text that it
/// returns.
fn assert_cases(cases: &[(&str, &str)]) {
    let (mut functions, mut calls) = (String::new(), String::new());
    for (index, (body, _)) in cases.iter().enumerate() {
        functions += &format!(
            "fn case{index}(all: Bool) -> String effects {{ concurrency }} \
             capabilities {{ concurrency }} {{ {body} }}\n"
        );
        calls += &format!("println_str(case{index}(all));\n");
    }
    let source = format!(
        "{functions}fn main() -> Int effects {{ concurrency, io }} \
         capabilities {{ concurrency, io }} {{\nfor all in [false, true] {{\n{calls}}};\n0\n}}\n"
    );
    let output = run("--asan", &source);
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(lines.len(), 2 * cases.len(), "{output}");
    for (index, line) in lines.iter().enumerate() {
        let (body, expected) = cases[index % cases.len()];
        let all = index >= cases.len();
        assert_eq!(*line, expected, "all={all}: {body}");
    }
}

/// The map changes after an operand read a value, and before the expression uses it.
#[test]
fn an_operand_that_changes_the_map_leaves_the_value_before_it() {
    assert_cases(&[
        (
            r#"let m = table(all); see(m["k1"], map.size(map.clear(m)))"#,
            "n1:[1, 2, 3] 0",
        ),
        (
            r#"let m = table(all); see(m["k1"], wipe(m).1)"#,
            "n1:[1, 2, 3] 1",
        ),
        (
            r#"let mut m = table(all); renew(m["k1"], &mut m)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); f"{m["k1"].name} {map.size(map.clear(m))}""#,
            "n1 0",
        ),
        (
            r#"let m = table(all); m["k1"].name + f" {map.size(map.clear(m))}""#,
            "n1 0",
        ),
        (
            r#"let m = table(all); show_list(m["k1"].list, wipe(m).1)"#,
            "[1, 2, 3] 1",
        ),
        (
            r#"let m = table(all); f"{m["k1"].list[{ let _ = map.clear(m); 1 }]}""#,
            "2",
        ),
        (
            r#"let mut h = Hold { m: own() }; h.both(h.m["k1"])"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let mut h = Hold { m: own() }; see(h.m["k1"], h.wipe())"#,
            "n1:[1, 2, 3] 1",
        ),
        (
            r#"let mut h = Hold { m: own() }; two(h.m["k1"], h.m["k2"], &mut h)"#,
            "n1:[1, 2, 3]n2:[2, 3, 4]",
        ),
        (
            r#"let m = table(all); let b = Bag { a: m["k1"], n: wipe(m).1 }; show(b.a)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); let b = (m["k1"], wipe(m).1); show(b.0)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let mut m = table(all); if m["k1"].list == cleared(&mut m) { "equal" } else { "other" }"#,
            "equal",
        ),
        (
            r#"let m = table(all); let kept = [m["k1"], map.insert(m, "k1", info(8))["k1"]]; show(kept[0]) + show(kept[1])"#,
            "n1:[1, 2, 3]n8:[8, 9, 10]",
        ),
    ]);
}

/// The guard of an arm runs before the arm uses the value.
#[test]
fn a_guard_that_changes_the_map_leaves_the_matched_value() {
    assert_cases(&[
        (
            r#"let m = table(all); match m["k1"] { it if { let _ = map.clear(m); it.list.len() > 0 } => show(it), _ => "no" }"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); match map.get(m, "k1") { Some(it) if it.list.len() > 5 || { let _ = map.clear(m); false } => show(it), Some(it) => show(it), None => "no" }"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); match map.get(m, "k1") { Some(Info { name, list }) if wipe(m).1 == 1 => name + list.debug(), _ => "no" }"#,
            "n1[1, 2, 3]",
        ),
    ]);
}

/// A name, a part, a second name, a reference and a closure stand for a value of the map.
#[test]
fn a_name_keeps_its_value_when_the_map_changes() {
    assert_cases(&[
        (
            r#"let m = table(all); let it = m["k1"]; map.remove(m, "k1"); show(it)"#,
            "n1:[1, 2, 3]",
        ),
        // The second read says nothing about the first name.
        (
            r#"let m = table(all); let a = m["k1"]; map.remove(m, "k1"); let b = m["k2"]; show(a) + show(b)"#,
            "n1:[1, 2, 3]n2:[2, 3, 4]",
        ),
        (
            r#"let m = table(all); let it = m["k1"].list; let _ = wipe(m); it.debug()"#,
            "[1, 2, 3]",
        ),
        (
            r#"let mut m = own(); let it = m["k1"]; m = map.insert(m, "k1", info(9)); show(it) + show(m["k1"])"#,
            "n1:[1, 2, 3]n9:[9, 10, 11]",
        ),
        (
            r#"let mut m = own(); let it = m["k1"]; m = map.new_map(); show(it)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let mut m = own(); let it = m["k1"]; for i in 0..200 { m = map.insert(m, f"g{i}", info(i)); }; show(it)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); let it = map.get(m, "k1"); let _ = wipe(m); match it { Some(x) => show(x), None => "no" }"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); let x = m["k1"]; let it = x; map.remove(m, "k1"); show(it)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); let x = m["k1"]; let it = &x; map.remove(m, "k1"); show(*it)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let mut m = table(all); let r = &m; let it = (*r)["k1"]; let _ = map.clear(m); show(it)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let mut m = table(all); let it = m["k1"]; let r = &mut m; map.clear(*r); show(it)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); let x = m["k1"]; let it = || -> String { show(x) }; let _ = map.clear(m); it()"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = own(); let it = m["k1"]; let f = || -> () { map.clear(m); }; f(); show(it)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); let it = if map.size(m) > 1 { m["k1"] } else { m["k2"] }; let _ = map.clear(m); show(it)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); let it = { let x = m["k1"]; x.list }; let _ = map.clear(m); it.debug()"#,
            "[1, 2, 3]",
        ),
        (
            r#"let mut m = own(); let it = m["k1"]; let n = m; map.clear(n); show(it)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); let it = map.remove(m, "k0")["k1"]; let _ = map.clear(m); show(it)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); let mut it = m["k1"]; it.list[0] = 7; show(it) + show(m["k1"])"#,
            "n1:[7, 2, 3]n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); let mut out = ""; for x in m["k1"].list { let _ = map.clear(m); out += f"{x} "; }; out"#,
            "1 2 3 ",
        ),
    ]);
}

/// `m` and `second` start with one storage, and a change of one never shows in the other.
#[test]
fn two_maps_of_one_arc_do_not_change_each_other() {
    assert_cases(&[
        (
            r#"let Ok(shared) = try_arc_new(own()) else { return "" }; let Ok(m) = arc_get(shared) else { return "" }; let Ok(second) = arc_get(shared) else { return "" }; let it = m["k1"]; let _ = wipe(second); show(it)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let Ok(shared) = try_arc_new(own()) else { return "" }; let Ok(m) = arc_get(shared) else { return "" }; let Ok(second) = arc_get(shared) else { return "" }; let it = m["k1"].list; let _ = wipe(second); it.debug()"#,
            "[1, 2, 3]",
        ),
        (
            r#"let Ok(shared) = try_arc_new(own()) else { return "" }; let Ok(m) = arc_get(shared) else { return "" }; let Ok(second) = arc_get(shared) else { return "" }; see(m["k1"], wipe(second).1)"#,
            "n1:[1, 2, 3] 1",
        ),
        (
            r#"let Ok(shared) = try_arc_new(own()) else { return "" }; let Ok(m) = arc_get(shared) else { return "" }; let Ok(second) = arc_get(shared) else { return "" }; let Some(it) = map.get(m, "k1") else { return "" }; map.insert(second, "k1", info(7)); show(it) + show(m["k1"]) + show(second["k1"])"#,
            "n1:[1, 2, 3]n1:[1, 2, 3]n7:[7, 8, 9]",
        ),
        (
            r#"let Ok(shared) = try_arc_new(own()) else { return "" }; let Ok(m) = arc_get(shared) else { return "" }; let Ok(second) = arc_get(shared) else { return "" }; let it = if map.size(m) > 1 { m["k1"] } else { info(1) }; let part = it.name; let _ = wipe(second); part + show(it)"#,
            "n1n1:[1, 2, 3]",
        ),
        (
            r#"let Ok(shared) = try_arc_new(own()) else { return "" }; let Ok(m) = arc_get(shared) else { return "" }; let Ok(second) = arc_get(shared) else { return "" }; let mut out = ""; for i in 0..3 { let it = m[f"k{i}"]; map.remove(second, f"k{i}"); if i == 1 { continue; }; out += show(it); }; out"#,
            "n0:[0, 1, 2]n2:[2, 3, 4]",
        ),
        (
            r#"let Ok(shared) = try_arc_new(own()) else { return "" }; let Ok(m) = arc_get(shared) else { return "" }; let Ok(second) = arc_get(shared) else { return "" }; let mut kept = info(0); for i in 0..3 { let it = m[f"k{i}"]; if it.list.len() > 2 { kept = it; }; map.remove(second, f"k{i}"); }; show(kept)"#,
            "n2:[2, 3, 4]",
        ),
    ]);
}

/// A value of one turn is alive in the next one, after the map changed.
#[test]
fn a_loop_reads_and_changes_a_map() {
    assert_cases(&[
        (
            r#"let mut m = table(all); let mut kept = info(0); let mut out = ""; for i in 0..4 { out += show(kept); have(m, "k1"); let it = m["k1"]; kept = it; map.remove(m, "k1"); if i > 1 { break; }; map.insert(m, "k1", info(i)); }; out + show(kept)"#,
            "n0:[0, 1, 2]n1:[1, 2, 3]n0:[0, 1, 2]n1:[1, 2, 3]",
        ),
        (
            r#"let mut m = own(); let mut out = ""; let mut i = 0; while i < 3 { i += 1; have(m, "k1"); let it = m["k1"]; if i == 2 { continue; }; m = map.insert(m, "k1", info(i)); out += show(it); }; out"#,
            "n1:[1, 2, 3]n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); let mut kept: Vec[Info] = []; for i in 0..3 { let it = m[f"k{i}"]; kept = kept.push(it); }; map.clear(m); show(kept[0]) + show(kept[2])"#,
            "n0:[0, 1, 2]n2:[2, 3, 4]",
        ),
    ]);
}

/// `map.update` gives the value to a function that can write to it without a copy. A name
/// for the value then has an owner, so the function makes its copy first.
#[test]
fn an_update_in_its_place_leaves_the_value_read_before() {
    assert_cases(&[
        (
            r#"let m = table(all); let it = m["k1"]; let _ = map.update(m, "k1", info(9), |v| raised(v)); show(it) + show(m["k1"])"#,
            "n1:[1, 2, 3]n1:[77, 2, 3]",
        ),
        (
            r#"let m = table(all); let it = m["k1"].list; let _ = map.update(m, "k1", info(9), |v| raised(v)); it.debug() + show(m["k1"])"#,
            "[1, 2, 3]n1:[77, 2, 3]",
        ),
        (
            r#"let mut m = table(all); let it = m["k1"]; let r = &mut m; let _ = map.update(*r, "k1", info(9), |v| raised(v)); show(it)"#,
            "n1:[1, 2, 3]",
        ),
        (
            r#"let m = table(all); match map.get(m, "k1") { Some(it) => { let _ = map.update(m, "k1", info(9), |v| raised(v)); show(it) }, None => "no" }"#,
            "n1:[1, 2, 3]",
        ),
        // The function itself reads the value from before.
        (
            r#"let m = table(all); let it = m["k1"]; let _ = map.update(m, "k1", info(9), |v| Info { name: v.name + it.name, list: raised(v).list }); show(it) + show(m["k1"])"#,
            "n1:[1, 2, 3]n1n1:[77, 2, 3]",
        ),
        // It reads the same map.
        (
            r#"let mut m = table(all); let it = m["k0"]; let r = &mut m; let _ = map.update(*r, "k1", info(9), |v| Info { name: (*r)["k0"].name, list: v.list }); show(it) + show(m["k1"])"#,
            "n0:[0, 1, 2]n0:[1, 2, 3]",
        ),
        // A value of the map is the first value of a new key.
        (
            r#"let m = table(all); let _ = map.update(m, "k7", m["k0"], |v| raised(v)); show(m["k7"]) + show(m["k0"])"#,
            "n0:[77, 1, 2]n0:[0, 1, 2]",
        ),
        (
            r#"let m = table(all); see(m["k1"], map.size(map.update(m, "k1", info(9), |v| raised(v))))"#,
            "n1:[1, 2, 3] 3",
        ),
    ]);
}

/// The comparison of two keys is code of the program. When it panics, the function that
/// reads the map releases what it owns.
#[test]
fn a_panic_in_a_comparison_of_keys_releases_everything() {
    let source = r#"
struct Key { id: Int }
impl Hash[Key] { fn hash(self: Key) -> UInt64 { 1.hash() } }
impl Eq[Key] {
    fn eq(self: Key, other: Key) -> Bool {
        let list = [1];
        list[if self.id == 2 && other.id == 2 { 5 } else { 0 }] == 1 && self.id == other.id
    }
}
fn read(i: Int) -> Int {
    let m: Map[Key, Vec[String]] = map.new_map();
    for k in 0..4 { map.insert(m, Key { id: k }, [f"text {k}"]); };
    let own = f"text {i}";
    let first = m[Key { id: 0 }];
    let it = m[Key { id: i }];
    own.len() + it[0].len() + first[0].len()
}
fn main() -> Int effects { io } capabilities { io } {
    for i in 1..4 {
        match panic.catch(|| -> Int { read(i) }) {
            Ok(n) => println_int(n),
            Err(_) => println_str("stopped"),
        };
    };
    0
}
"#;
    assert_eq!(run("--check-leaks", source), "18\nstopped\n18\n");
}

/// The ways to change a map in the tests below, and what a wrong program would see then: a
/// released value, or the number 77.
const CHANGES: [&str; 2] = ["map.clear", "raise"];

/// Runs each body with each of `CHANGES` in the place of `CHANGE`. All of them print the
/// value from before the change.
fn assert_unchanged(functions: &str, bodies: &[(&str, &str)]) {
    thread::scope(|scope| {
        for change in CHANGES {
            scope.spawn(support::corpus::in_new_thread(move || {
                let mut source = String::from(
                    "fn raise(m: Map[String, Info]) -> Map[String, Info] { \
                     map.update(m, \"k1\", info(9), |v| raised(v)) }\n",
                );
                source += functions;
                let mut calls = String::new();
                for (index, (_, body)) in bodies.iter().enumerate() {
                    source += &format!(
                        "fn case{index}() -> String effects {{ concurrency }} \
                         capabilities {{ concurrency }} {{ {body} }}\n"
                    );
                    calls += &format!("println_str(case{index}());\n");
                }
                source += &format!(
                    "fn main() -> Int effects {{ concurrency, io }} \
                     capabilities {{ concurrency, io }} {{\n{calls}0\n}}\n"
                );
                let output = run("--asan", &source.replace("CHANGE", change));
                let lines: Vec<&str> = output.lines().collect();
                assert_eq!(lines.len(), bodies.len(), "{output}");
                for (line, (way, _)) in lines.iter().zip(bodies) {
                    assert_eq!(*line, "n1:[1, 2, 3]", "{change}: {way}");
                }
            }));
        }
    });
}

/// Two names can stand for the same map, and a change through one of them concerns the
/// values that were read through the other one.
#[test]
fn a_change_through_another_name_leaves_the_value_before_it() {
    let functions = r#"
struct Two { a: Map[String, Info], b: Map[String, Info] }
fn head(v: Vec[Map[String, Info]]) -> Map[String, Info] { v[0] }
fn eat(v: Vec[Map[String, Info]]) -> Int { let mut w = v; w = []; w.len }
fn wiped(m: RefMut[Map[String, Info]]) -> Int { CHANGE(*m); 1 }
fn both(a: Map[String, Info], b: Map[String, Info]) -> (Map[String, Info], String) { let it = a["k1"]; CHANGE(b); (b, show(it)) }
fn moved(a: Map[String, Info], b: Map[String, Info]) -> (Map[String, Info], String) { let c = b; let it = a["k1"]; CHANGE(c); (c, show(it)) }
fn any[V](a: Map[String, V], b: Map[String, V], shown: Fn(V) -> String) -> (Map[String, V], String) { let it = a["k1"]; map.clear(b); (b, shown(it)) }
fn parts(a: Two, b: Two) -> (Two, String) { let it = a.a["k1"]; CHANGE(b.a); (b, show(it)) }
fn lent(a: Map[String, Info], r: RefMut[Map[String, Info]]) -> String { let it = a["k1"]; CHANGE(*r); show(it) }
fn lent_all(a: Map[String, Info], r: RefMut[Vec[Map[String, Info]]]) -> String { let it = a["k1"]; CHANGE((*r)[0]); show(it) }
"#;
    assert_unchanged(
        functions,
        &[
            (
                "two names",
                r#"let v = [own(), own()]; let a = v[0]; let b = v[0]; let it = a["k1"]; CHANGE(b); show(it)"#,
            ),
            (
                "element, then a name",
                r#"let v = [own(), own()]; let it = v[0]["k1"]; let b = v[0]; CHANGE(b); show(it)"#,
            ),
            (
                "name, then the element",
                r#"let v = [own(), own()]; let a = v[0]; let it = a["k1"]; CHANGE(v[0]); show(it)"#,
            ),
            (
                "name on one path",
                r#"let v = [own()]; let a = if v.len > 0 { v[0] } else { own() }; let it = a["k1"]; CHANGE(v[0]); show(it)"#,
            ),
            (
                "name of a name",
                r#"let v = [own()]; let a = v[0]; let b = a; let c = v[0]; let it = b["k1"]; CHANGE(c); show(it)"#,
            ),
            (
                "the element gets a new map",
                r#"let mut v = [own(), own()]; let a = v[0]; let it = a["k1"]; v[0] = own(); show(it)"#,
            ),
            (
                "the vector gets a new value",
                r#"let mut v = [own(), own()]; let a = v[0]; let it = a["k1"]; v = [own()]; show(it)"#,
            ),
            (
                "the vector goes away",
                r#"let v = [own(), own()]; let a = v[0]; let it = a["k1"]; let _ = eat(v); show(it)"#,
            ),
            (
                "name in an outer scope",
                r#"let mut a = own(); let it = { let v = [own()]; a = v[0]; a["k1"] }; show(it)"#,
            ),
            ("two arguments", r#"let v = [own()]; both(v[0], v[0]).1"#),
            (
                "two names as arguments",
                r#"let v = [own()]; let a = v[0]; let b = v[0]; both(a, b).1"#,
            ),
            (
                "an argument with another variable",
                r#"let v = [own()]; moved(v[0], v[0]).1"#,
            ),
            (
                "arguments of a generic function",
                r#"let v = [own()]; any(v[0], v[0], |v: Info| -> String { show(v) }).1"#,
            ),
            (
                "parts of two arguments",
                r#"let v = [Two { a: own(), b: own() }]; parts(v[0], v[0]).1"#,
            ),
            (
                "an argument and a reference",
                r#"let mut v = [own()]; let a = v[0]; lent(a, &mut v[0])"#,
            ),
            (
                "an argument and a reference to the vector",
                r#"let mut v = [own()]; let a = v[0]; lent_all(a, &mut v)"#,
            ),
            (
                "the result of a function",
                r#"let v = [own()]; let a = head(v); let it = a["k1"]; CHANGE(head(v)); show(it)"#,
            ),
            (
                "a result without a name",
                r#"let v = [own()]; let it = head(v)["k1"]; CHANGE(v[0]); show(it)"#,
            ),
            (
                "a change of a result",
                r#"let v = [own()]; let it = v[0]["k1"]; CHANGE(head(v)); show(it)"#,
            ),
            (
                "an operand",
                r#"let v = [own()]; let mut b = v[0]; see(v[0]["k1"], wiped(&mut b)).replace(" 1", "")"#,
            ),
            (
                "a `match`",
                r#"let v = [own()]; let b = v[0]; match map.get(v[0], "k1") { Some(it) => { CHANGE(b); show(it) }, None => "none" }"#,
            ),
            (
                "a guard",
                r#"let v = [own()]; let mut b = v[0]; match map.get(v[0], "k1") { Some(it) if wiped(&mut b) > 5 => "no", Some(it) => show(it), None => "none" }"#,
            ),
            (
                "a guard with parts of the value",
                r#"let v = [own()]; let mut b = v[0]; match v[0]["k1"] { Info { name, list } if wiped(&mut b) > 5 => "no", Info { name, list } => show(Info { name: name, list: list }) }"#,
            ),
            (
                "parts of a struct",
                r#"let v = [Two { a: own(), b: own() }]; let p = v[0]; let q = v[0]; let it = p.a["k1"]; CHANGE(q.a); show(it)"#,
            ),
            (
                "an `Option`",
                r#"let v = [Some(own())]; let p = v[0]; let q = v[0]; let it = match p { Some(m) => m["k1"], None => info(9) }; match q { Some(m) => { CHANGE(m); }, None => () }; show(it)"#,
            ),
            (
                "a name in a pattern",
                r#"let v = [own()]; match vec.get(v, 0) { Some(a) => { let it = a["k1"]; let b = v[0]; CHANGE(b); show(it) }, None => "none" }"#,
            ),
            (
                "a change in the next turn",
                r#"let v = [own(), own()]; let mut n = 0; let mut b = v[1]; let mut last = info(1); while n < 2 { let it = v[0]["k1"]; if n == 0 { CHANGE(b); last = it; }; b = v[0]; n += 1; }; show(last)"#,
            ),
            (
                "the argument comes back",
                r#"let v = [own()]; let it = v[0]["k1"]; let b = v[0]; let c = map.insert(b, "z", info(7)); CHANGE(c); show(it)"#,
            ),
            (
                "an `Arc`",
                r#"let s = arc_new(own()); let Ok(a) = arc_get(s) else { return "none" }; let Ok(b) = arc_get(s) else { return "none" }; let it = a["k1"]; CHANGE(b); show(it)"#,
            ),
            (
                "an `Arc` of a map with a name",
                r#"let m = own(); let it = m["k1"]; let s = arc_new(m); let Ok(b) = arc_get(s) else { return "none" }; CHANGE(b); show(it)"#,
            ),
            (
                "a vector in an `Arc`",
                r#"let s = arc_new([own()]); let Ok(a) = arc_get(s) else { return "none" }; let Ok(b) = arc_get(s) else { return "none" }; let it = a[0]["k1"]; CHANGE(b[0]); show(it)"#,
            ),
            (
                "a lock",
                r#"let Ok(x) = try_new_mutex(own()) else { return "none" }; let it = { let Ok(g) = lock(x) else { return "none" }; g.value["k1"] }; let Ok(h) = lock(x) else { return "none" }; CHANGE(h.value); show(it)"#,
            ),
            (
                "two readers",
                r#"let x = new_rwlock(own()); let Ok(a) = read_lock(x) else { return "none" }; let Ok(b) = read_lock(x) else { return "none" }; let it = a["k1"]; CHANGE(b); show(it)"#,
            ),
        ],
    );
}

/// Each function can get the map of a `ThreadLocal` and change it, so a read of a map of
/// such a type gives an owner.
#[test]
fn a_map_in_a_thread_local_keeps_no_borrowed_value() {
    let functions = r#"
struct Wrap[T] { tl: ThreadLocal[T] }
impl[T] Wrap[T] { fn now(self) -> T effects { concurrency } capabilities { concurrency } { tl_get(self.tl) } }
struct Two { a: Map[String, Info], b: Map[String, Info] }
struct Slot[T] { tl: ThreadLocal[T] }
impl[T] Slot[T] { fn put(self, value: T) -> () effects { concurrency } capabilities { concurrency } { tl_set(self.tl, value); } }
fn cell_of[T](f: Fn() -> T) -> ThreadLocal[T] effects { concurrency } capabilities { concurrency } { thread_local(f) }
fn cell() -> ThreadLocal[Map[String, Info]] effects { concurrency } capabilities { concurrency } { thread_local(|| -> Map[String, Info] { own() }) }
fn change(tl: ThreadLocal[Map[String, Info]]) -> Int effects { concurrency } capabilities { concurrency } { CHANGE(tl_get(tl)); 1 }
fn read_then(m: Map[String, Info], f: Fn() -> Int effects { concurrency }) -> String effects { concurrency } capabilities { concurrency } { let it = m["k1"]; f(); show(it) }
"#;
    assert_unchanged(
        functions,
        &[
            (
                "two names",
                r#"let tl = cell(); let a = tl_get(tl); let b = tl_get(tl); let it = a["k1"]; CHANGE(b); show(it)"#,
            ),
            (
                "a change in a call",
                r#"let tl = cell(); let a = tl_get(tl); let it = a["k1"]; change(tl); show(it)"#,
            ),
            (
                "an operand",
                r#"let tl = cell(); see(tl_get(tl)["k1"], change(tl)).replace(" 1", "")"#,
            ),
            (
                "a `match`",
                r#"let tl = cell(); match map.get(tl_get(tl), "k1") { Some(it) => { change(tl); show(it) }, None => "none" }"#,
            ),
            (
                "an argument and a closure",
                r#"let tl = cell(); read_then(tl_get(tl), || -> Int { change(tl) })"#,
            ),
            (
                "a new map in the `ThreadLocal`",
                r#"let tl = cell(); let a = tl_get(tl); let it = a["k1"]; tl_set(tl, own()); show(it)"#,
            ),
            (
                "a vector of maps",
                r#"let tl = thread_local(|| -> Vec[Map[String, Info]] { [own()] }); let a = tl_get(tl); let b = tl_get(tl); let it = a[0]["k1"]; CHANGE(b[0]); show(it)"#,
            ),
            (
                "a generic method puts the map in",
                r#"let w = Slot { tl: cell() }; w.put(own()); let it = tl_get(w.tl)["k1"]; change(w.tl); show(it)"#,
            ),
            (
                "a generic function puts the map in",
                r#"let tl = cell_of(|| -> Two { Two { a: own(), b: own() } }); let a = tl_get(tl); let b = tl_get(tl); let it = a.a["k1"]; CHANGE(b.a); show(it)"#,
            ),
            (
                "a generic wrapper",
                r#"let w = Wrap { tl: cell() }; let it = w.now()["k1"]; change(w.tl); show(it)"#,
            ),
        ],
    );
}

/// A closure that captured a `RefMut` changes the map behind it when it runs. The function
/// that runs it, and each one that hands it on, only know its type.
#[test]
fn a_closure_that_changes_the_map_keeps_no_borrowed_value() {
    let functions = r#"
struct Holder { m: Map[String, Info] }
impl Holder { fn then[effect E](self, f: Fn() -> Int effects { E }) -> String effects { E } { let it = self.m["k1"]; f(); show(it) } }
fn then[effect E](m: Map[String, Info], f: Fn() -> Int effects { E }) -> String effects { E } { let it = m["k1"]; f(); show(it) }
fn hand_on[effect E](m: Map[String, Info], f: Fn() -> Int effects { E }) -> String effects { E } { let it = m["k1"]; then(m, f); show(it) }
fn behind[effect E](r: Ref[Map[String, Info]], f: Fn() -> Int effects { E }) -> String effects { E } { let it = (*r)["k1"]; f(); show(it) }
fn lend[effect E](m: Map[String, Info], f: Fn(Info) -> String effects { E }) -> String effects { E } { f(m["k1"]) }
fn after[effect E](x: Info, f: Fn() -> Int effects { E }) -> String effects { E } { f(); show(x) }
fn first(x: Info, n: Int) -> String { show(x) }
"#;
    assert_unchanged(
        functions,
        &[
            (
                "an argument",
                r#"let mut m = own(); let r = &mut m; then(*r, || -> Int { CHANGE(*r); 1 })"#,
            ),
            (
                "an element as the argument",
                r#"let mut v = [own(), own()]; let r = &mut v; then((*r)[0], || -> Int { CHANGE((*r)[0]); 1 })"#,
            ),
            (
                "a closure with a name",
                r#"let mut m = own(); let r = &mut m; let f = || -> Int { CHANGE(*r); 1 }; then(*r, f)"#,
            ),
            (
                "a function hands the closure on",
                r#"let mut m = own(); let r = &mut m; hand_on(*r, || -> Int { CHANGE(*r); 1 })"#,
            ),
            (
                "the closure takes the map away",
                r#"let mut v = [own(), own()]; let r = &mut v; then((*r)[0], || -> Int { (*r)[0] = own(); CHANGE((*r)[0]); 1 })"#,
            ),
            (
                "the closure only assigns",
                r#"let mut v = [own(), own()]; let r = &mut v; let text = then((*r)[0], || -> Int { *r = []; 1 }); let c = own(); CHANGE(c); text"#,
            ),
            (
                "a method",
                r#"let mut h = Holder { m: own() }; let r = &mut h; (*r).then(|| -> Int { CHANGE((*r).m); 1 })"#,
            ),
            (
                "a reference to the map",
                r#"let mut v = [own(), own()]; let r = &mut v; behind(&(*r)[0], || -> Int { CHANGE((*r)[0]); 1 })"#,
            ),
            (
                "the closure gets the value",
                r#"let mut m = own(); let r = &mut m; lend(*r, |it: Info| -> String { CHANGE(*r); show(it) })"#,
            ),
            (
                "a value as the argument",
                r#"let mut m = own(); let r = &mut m; after((*r)["k1"], || -> Int { CHANGE(*r); 1 })"#,
            ),
            (
                "a value with a name as the argument",
                r#"let mut m = own(); let r = &mut m; let f = || -> Int { CHANGE(*r); 1 }; let it = (*r)["k1"]; after(it, f)"#,
            ),
            (
                "a call in a later operand",
                r#"let mut m = own(); let r = &mut m; let f = || -> Int { CHANGE(*r); 1 }; first((*r)["k1"], f())"#,
            ),
            (
                "a call in the arm of a `match`",
                r#"let mut m = own(); let r = &mut m; let f = || -> Int { CHANGE(*r); 1 }; match map.get(*r, "k1") { Some(it) => { f(); show(it) }, None => "none" }"#,
            ),
        ],
    );
}
