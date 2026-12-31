//! What a panic releases on its way out, and where it ends (MEM-T6, #474).
//!
//! `Lease` prints when it is dropped, so the expected output of each program
//! states what is dropped, how often and in which order. Each case runs in a task
//! of its own, because a panic ends there: `run` prints `panic` for it and goes
//! on. Programs run under `liyana run --check-leaks`: a block that the panic did not
//! release, or released twice, fails the test.
//!
//! `scripts/ci/memory-fuzz.py --panics` does the same with random programs.

use std::process::{Command, Output};

use tempfile::tempdir;

mod support;

/// `look` borrows its argument and `keep` takes it. `fail` panics for every
/// number from 1 on. A lease from 900 on panics in its `drop` method.
const PRELUDE: &str = r#"
import std.box;
import std.concurrent;
import std.fs;
import std.io;
import std.map;
import std.string;
import std.traits;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Lease { id: Int }
impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } {
        println_str(f"drop {self.id}");
        if self.id >= 900 { let _ = fail(self.id); };
    }
}
struct Pair { a: Lease, b: Lease }

fn fail(n: Int) -> Int { let v = [n]; v[n] }
fn lease(id: Int) -> Lease { Lease { id: id } }
fn look(l: Lease, n: Int) -> Int { l.id + fail(n) }
fn keep(l: Lease, n: Int) -> Int effects { io } capabilities { io } { (vec.vec_of(l)).len + fail(n) }

fn run(work: Fn() -> Int effects { io, concurrency }) -> () effects { io, concurrency } capabilities { io, concurrency } {
    match try_spawn(work) {
        Ok(task) => match join_value(task) {
            Ok(value) => println_str(f"value {value}"),
            Err(Panic) => println_str("panic"),
            Err(_) => println_str("other error"),
        },
        Err(_) => println_str("no task"),
    }
}
"#;

fn run_program(source: &str) -> Output {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    std::fs::write(&file, format!("{PRELUDE}{source}")).expect("write source");
    Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .arg("--check-leaks")
        .current_dir(dir.path())
        .env("LIYANA_LEAK_TRACE", "1")
        .output()
        .expect("run aic")
}

fn assert_ends(source: &str, expected: &str, code: i32) -> String {
    let output = run_program(source);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected: Vec<&str> = expected.split(';').map(str::trim).collect();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(code), "stderr={stderr}");
    assert!(!stderr.contains("_detected"), "{stderr}");
    stderr.into_owned()
}

/// Runs each function of `cases`, which is `fn name() -> Int { .. }` with the
/// effect `io`. `expected` has the output of each one.
fn assert_cases(cases: &[(&str, &str)]) {
    assert_cases_with("", cases);
}

/// The same for cases that use the items in `items`.
fn assert_cases_with(items: &str, cases: &[(&str, &str)]) {
    let mut functions = items.to_string();
    let mut calls = String::new();
    let mut expected = Vec::new();
    for (index, (body, output)) in cases.iter().enumerate() {
        functions += &format!(
            "fn case{index}() -> Int effects {{ io }} capabilities {{ io }} {{ {body} }}\n"
        );
        calls += &format!("println_str(\"case {index}\"); run(|| -> Int {{ case{index}() }});\n");
        expected.push(format!("case {index}; {output}"));
    }
    let main = "fn main() -> Int effects { io, concurrency } capabilities { io, concurrency }";
    let source = format!("{functions}{main} {{\n{calls}0\n}}\n");
    assert_ends(&source, &expected.join("; "), 0);
}

#[test]
fn a_last_use_preserves_capture_order_during_task_unwinding() {
    assert_ends(
        r#"
fn pass[T](x: T) -> T { x }
fn capturing(l: Lease) -> (Fn() -> Int effects { io }) capabilities { io } {
    || -> Int { l.id }
}
fn consume(f: Fn() -> Int effects { io }) -> Int effects { io } capabilities { io } { f() }
fn work() -> Int effects { io } capabilities { io } {
    let pure = |n: Int| -> Int { n + 1 };
    let value = capturing(lease(8));
    let alias = value;
    println_str(f"alias {value()}");
    let keep = lease(5);
    let n = consume(pass(alias));
    println_str(f"before {n}");
    fail(pure(0))
}
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    run(|| -> Int { work() });
    0
}
"#,
        "alias 8; before 8; drop 5; drop 8; panic",
        0,
    );
}

#[test]
fn a_panic_in_a_trait_method_releases_only_the_owned_values() {
    assert_cases_with(
        r#"
trait Check { fn read(self: Self) -> Int effects { io } capabilities { io }; }
struct Plain { n: Int }
impl Check[Plain] { fn read(self: Plain) -> Int effects { io } capabilities { io } { fail(self.n) } }
struct Owned { token: Lease }
impl Check[Owned] { fn read(self: Owned) -> Int effects { io } capabilities { io } { fail(self.token.id) } }
"#,
        &[
            (
                "let a = lease(1); let item: dyn Check = Plain { n: 1 }; item.read()",
                "drop 1; panic",
            ),
            (
                "let a = lease(1); let item: dyn Check = Owned { token: lease(2) }; item.read()",
                "drop 2; drop 1; panic",
            ),
        ],
    );
}

#[test]
fn a_panic_releases_what_each_frame_owns() {
    assert_cases(&[
        // The callee borrows the first lease: its owner releases it, once.
        (
            "let a = lease(1); let b = lease(2); look(a, 1) + b.id",
            "drop 2; drop 1; panic",
        ),
        // The callee took the lease and releases it. The caller does not.
        ("let a = lease(1); keep(a, 1)", "drop 1; panic"),
        ("look(lease(1), 1)", "drop 1; panic"),
        // An argument that waits for the next one.
        ("Pair { a: lease(1), b: lease(fail(2)) }.a.id", "drop 1; panic"),
        ("let p = Pair { a: lease(1), b: lease(2) }; let q = p.a; fail(q.id)", "drop 1; drop 2; panic"),
        ("let f = |l: Lease, n: Int| -> Int { l.id + n }; f(lease(1), fail(1))", "drop 1; panic"),
        ("let l = lease(1); let f = |n: Int| -> Int { fail(n) + l.id }; f(1)", "drop 1; panic"),
        // Text and vectors, which the leak check sees.
        ("let t = f\"a{1}\"; let v = [t, f\"{t}b\"]; if v[1] == f\"{t}{fail(1)}\" { 1 } else { 0 }", "panic"),
    ]);
}

#[test]
fn a_panic_leaves_blocks_loops_and_branches() {
    assert_cases(&[
        (
            "let a = lease(1); let n = { let b = lease(2); look(b, 1) }; a.id + n",
            "drop 2; drop 1; panic",
        ),
        (
            "let a = if fail(0) == 0 { lease(1) } else { lease(2) };
             let b = match a.id { 1 => lease(3), _ => lease(4) }; fail(a.id + b.id)",
            "drop 3; drop 1; panic",
        ),
        (
            "match Some(lease(1)) { Some(l) => look(l, 1), None => 0 }",
            "drop 1; panic",
        ),
        (
            "for l in [lease(1), lease(2), lease(3)] { println_str(f\"saw {l.id}\"); if l.id == 2 { let _ = fail(2); }; }; 0",
            "saw 1; drop 1; saw 2; drop 2; drop 3; panic",
        ),
        (
            "let mut l = lease(1); let mut i = 0;
             while i < 5 { l = lease(10 + i); if i == 1 { let _ = fail(i); }; i = i + 1; }; l.id",
            "drop 1; drop 10; drop 11; panic",
        ),
        // A consuming view has already handed two strings to another
        // vector. Unwinding must release those and the unread suffix once.
        (
            "let mut out: Vec[String] = [];
             let mut all: Vec[String] = [];
             for i in 0..5 { all = all.push(f\"item {i}\"); };
             for text in all {
                 out = out.push(text);
                 if out.len == 2 { println_str(out[1]); let _ = fail(2); };
             };
             out.len",
            "item 1; panic",
        ),
        // The new value waits while the program looks for its place.
        ("let mut v = [lease(1)]; v[4] = lease(2); v.len", "drop 2; drop 1; panic"),
        // `return` runs the `drop` methods of the scope.
        ("let a = lease(1); let b = lease(900); if a.id == 1 { return b.id; }; 0", "drop 900; drop 1; panic"),
    ]);
}

#[test]
fn a_panic_after_a_change_through_a_reference_leaves_the_new_value_to_the_caller() {
    let items = r#"
fn first(p: RefMut[Pair], n: Int) -> () effects { io } capabilities { io } { p.a = lease(3); p.b = lease(4 + fail(n)); }
fn whole(l: RefMut[Lease], new: Lease, n: Int) -> Int effects { io } capabilities { io } { *l = new; fail(n) }
fn put(v: RefMut[Vec[Lease]], i: Int) -> () effects { io } capabilities { io } { v[0] = lease(3); v[i] = lease(4); }
fn grow(v: RefMut[Vec[String]], n: Int) -> () { *v = vec.push(*v, f"a{n}"); v[0] = f"b{n}"; v[n] = f"c{n}"; }
"#;
    assert_cases_with(
        items,
        &[
            ("let mut p = Pair { a: lease(1), b: lease(2) }; first(&mut p, 1); p.a.id", "drop 1; drop 3; drop 2; panic"),
            ("let mut l = lease(1); whole(&mut l, lease(2), 1)", "drop 1; drop 2; panic"),
            // The old value panics in its `drop` method.
            ("let mut l = lease(900); whole(&mut l, lease(2), 0)", "drop 900; drop 2; panic"),
            ("let mut v = [lease(1), lease(2)]; put(&mut v, 2); v.len", "drop 1; drop 4; drop 3; drop 2; panic"),
            // An argument behind the reference panics.
            ("let mut p = Pair { a: lease(1), b: lease(2) }; whole(&mut p.a, lease(3), fail(1))", "drop 3; drop 1; drop 2; panic"),
            ("let mut b = box.new_box(Pair { a: lease(1), b: lease(2) }); whole(&mut (*b).a, lease(3), 1)", "drop 1; drop 3; drop 2; panic"),
            ("let mut v = [f\"x{1}\"]; let w = v; grow(&mut v, 5); w.len", "panic"),
        ],
    );
}

#[test]
fn a_panic_in_a_method_that_changes_its_receiver_leaves_the_new_value_there() {
    let items = r#"
struct Room { pair: Pair, last: Lease }
impl Pair { fn turn(&mut self, l: Lease, n: Int) -> Int effects { io } capabilities { io } { self.a = l; fail(n) } }
fn lent(p: RefMut[Pair], n: Int) -> Int effects { io } capabilities { io } { p.turn(lease(4), n) }

struct Node { id: Int, up: Vec[Box[Hold]] }
struct Hold { nodes: Vec[Node] }
impl Hold { fn set(&mut self, v: Vec[Node], n: Int) -> Int { self.nodes = v; fail(n) } }
fn set(h: RefMut[Hold], v: Vec[Node]) -> Int { h.set(v, 1) }
struct Both { hold: Box[Hold], nodes: Vec[Node] }
impl Drop[Both] {
    fn drop(self: Both) -> () effects { io } capabilities { io } {
        let more = vec.push(self.nodes, Node { id: 2, up: [self.hold] });
        println_str(f"drop {self.nodes.len} {more.len}");
    }
}
fn both() -> Both {
    let mut v: Vec[Node] = vec.new_vec_with_capacity(8);
    v = vec.push(v, Node { id: 1, up: [] });
    Both { hold: box.new_box(Hold { nodes: [] }), nodes: v }
}
"#;
    assert_cases_with(
        items,
        &[
            (
                "let mut r = Room { pair: Pair { a: lease(1), b: lease(2) }, last: lease(3) }; r.pair.turn(lease(4), 1)",
                "drop 1; drop 4; drop 2; drop 3; panic",
            ),
            ("let mut b = box.new_box(Pair { a: lease(1), b: lease(2) }); (*b).turn(lease(4), 1)", "drop 1; drop 4; drop 2; panic"),
            ("let mut p = Pair { a: lease(1), b: lease(2) }; lent(&mut p, 1)", "drop 1; drop 4; drop 2; panic"),
            ("let mut p = Pair { a: lease(1), b: lease(2) }; p.turn(lease(4), fail(1))", "drop 4; drop 1; drop 2; panic"),
            // The box has the buffer of `nodes` now. An element with this box may
            // not go into the same buffer, which would keep itself alive.
            ("let mut x = both(); (*x.hold).set(x.nodes, 1)", "drop 1 2; panic"),
            ("let mut x = both(); set(&mut *x.hold, x.nodes)", "drop 1 2; panic"),
        ],
    );
}

/// An element of a `Vec` as a reference or as a receiver.
#[test]
fn a_panic_at_an_element_releases_the_vector_and_the_arguments() {
    let items = r#"
struct Mark { n: Int, name: String }
impl Mark {
    fn hit(&mut self, l: Lease, s: String, n: Int) -> Int effects { io } capabilities { io } { self.n = l.id; self.name = s; (vec.vec_of(l)).len + fail(n) }
    fn copy[T](&mut self, l: Lease, x: T, n: Int) -> Int effects { io } capabilities { io } { self.n = (vec.vec_of(x)).len; (vec.vec_of(l)).len + fail(n) }
}
fn marks() -> Vec[Mark] { [Mark { n: 1, name: f"a{1}" }, Mark { n: 2, name: f"b{2}" }] }
fn swap(r: RefMut[Lease], l: Lease, n: Int) -> Int effects { io } capabilities { io } { *r = l; fail(n) }
fn into(l: Lease, r: RefMut[Lease]) -> Int effects { io } capabilities { io } { *r = l; 1 }
fn two(a: Ref[Lease], l: Lease, b: Ref[Lease]) -> Int { a.id + l.id + b.id }
"#;
    assert_cases_with(
        items,
        &[
            ("let mut v = [lease(1), lease(2)]; swap(&mut v[0], lease(3), 1)", "drop 1; drop 3; drop 2; panic"),
            ("let mut v = [lease(1), lease(2)]; into(lease(3), &mut v[2])", "drop 3; drop 1; drop 2; panic"),
            ("let mut v = [lease(1), lease(2)]; into(lease(3), &mut v[fail(1)])", "drop 3; drop 1; drop 2; panic"),
            ("let v = [lease(1), lease(2)]; two(&v[0], lease(3), &v[2])", "drop 3; drop 1; drop 2; panic"),
            ("let mut v = [lease(1), lease(901)]; let r = &mut v[1]; *r = lease(6); r.id", "drop 901; drop 1; drop 6; panic"),
            ("let mut v = marks(); v[1].hit(lease(3), f\"c{3}\", 1)", "drop 3; panic"),
            ("let mut v = marks(); v[2].hit(lease(3), f\"c{3}\", 0)", "panic"),
            // The last argument shrinks the vector, so the element is gone when
            // the call starts. The other arguments are ready then.
            ("let mut v = marks(); v[1].hit(lease(3), f\"c{3}\", { v = []; 0 })", "drop 3; panic"),
            ("let mut v = marks(); let l = lease(3); let s = f\"c{3}\"; v[1].copy(l, s, { v = []; 0 })", "drop 3; panic"),
        ],
    );
}

/// A method does not know the structs around its receiver, so the call checks
/// their invariants. The result of the method is ready then.
#[test]
fn a_method_that_breaks_an_invariant_around_its_receiver_panics() {
    let items = r#"
struct Part { n: Int }
impl Part { fn put(&mut self, l: Lease, n: Int) -> Lease { self.n = n; lease(l.id + 1) } }
struct Whole { name: String, part: Part, boxed: Box[Part], parts: Vec[Part], own: Lease }
    invariant self.part.n > 0 && (*self.boxed).n > 0 && self.parts[0].n > 0 && string.len(self.name) == 2
impl Whole { fn low(&mut self) -> Int effects { io } capabilities { io } { self.part.put(lease(3), 0).id } }
struct Outer { whole: Whole } invariant self.whole.part.n < 10
struct Beside[T] { part: Part, other: T } invariant self.part.n > 0
fn whole() -> Whole {
    Whole { name: f"n{1}", part: Part { n: 1 }, boxed: box.new_box(Part { n: 1 }), parts: [Part { n: 1 }], own: lease(1) }
}
"#;
    assert_cases_with(
        items,
        &[
            ("let mut w = whole(); w.part.put(lease(3), 0).id", "drop 4; drop 3; drop 1; panic"),
            ("let mut w = whole(); Part::put(w.part, lease(3), 0).id", "drop 4; drop 3; drop 1; panic"),
            ("let mut w = whole(); (*w.boxed).put(lease(3), 0).id", "drop 4; drop 3; drop 1; panic"),
            ("let mut w = whole(); w.parts[0].put(lease(3), 0).id", "drop 4; drop 3; drop 1; panic"),
            ("let mut all = [whole()]; all[0].part.put(lease(3), 0).id", "drop 4; drop 3; drop 1; panic"),
            ("let mut w = whole(); let r = &mut w; r.part.put(lease(3), 0).id", "drop 4; drop 3; drop 1; panic"),
            ("let mut w = whole(); w.low()", "drop 4; drop 3; drop 1; panic"),
            ("let mut o = Outer { whole: whole() }; o.whole.part.put(lease(3), 10).id", "drop 4; drop 3; drop 1; panic"),
            ("let mut b = Beside { part: Part { n: 1 }, other: lease(1) }; b.part.put(lease(3), 0).id", "drop 4; drop 3; drop 1; panic"),
            // All of them hold.
            ("let mut o = Outer { whole: whole() }; o.whole.part.put(lease(3), 9).id + fail(1)", "drop 4; drop 3; drop 1; panic"),
        ],
    );
}

/// The register of a reference is the slot that it refers to. The end of the
/// reference is not the end of the value there.
#[test]
fn a_panic_releases_the_place_that_a_reference_names() {
    let items = r#"
const NAME: String = "name";
trait Turn { fn turn(self: Self, r: RefMut[Lease], l: Lease) -> Int effects { io } capabilities { io }; }
struct Turner { own: Lease }
impl Turn[Turner] {
    fn turn(self: Turner, r: RefMut[Lease], l: Lease) -> Int effects { io } capabilities { io } { *r = l; fail(self.own.id) }
}
fn see(r: Ref[Lease], n: Int) -> Int { r.id + fail(n) }
fn size(r: Ref[String]) -> Int { fail(string.len(*r)) }
fn put(r: RefMut[String], s: String, n: Int) -> Int { *r = f"{s}{*r}"; fail(n) }
fn down(r: Ref[Lease], l: Lease, n: Int) -> Int effects { io } capabilities { io } { if n == 0 { fail(r.id) } else { down(r, lease(l.id + 1), n - 1) } }
"#;
    assert_cases_with(
        items,
        &[
            // A temporary with a name, in a block of its own.
            ("let a = lease(1); a.id + { let b = lease(2); see(&b, 0) } + { let c = lease(3); see(&c, 1) }", "drop 2; drop 3; drop 1; panic"),
            ("let a = lease(1); see(&a, fail(1))", "drop 1; panic"),
            ("let a = lease(1); let b = lease(2); let r = if a.id == 1 { &a } else { &b }; see(r, 1)", "drop 2; drop 1; panic"),
            ("let a = lease(1); let b = lease(2); let mut r = &a; r = &b; fail(r.id)", "drop 2; drop 1; panic"),
            ("let l = lease(1); size(&NAME) + l.id", "drop 1; panic"),
            // Calls through a value, and one that replaces its caller.
            ("let mut s = f\"a{1}\"; let f = put; f(&mut s, f\"b{2}\", 1)", "panic"),
            ("let mut a = lease(1); let f = |r: RefMut[Lease], l: Lease| -> Int { *r = l; fail(1) }; f(&mut a, lease(2))", "drop 1; drop 2; panic"),
            ("let mut a = lease(1); let d: dyn Turn = Turner { own: lease(7) }; d.turn(&mut a, lease(2))", "drop 1; drop 7; drop 2; panic"),
            ("let a = lease(1); down(&a, lease(5), 2)", "drop 7; drop 6; drop 5; drop 1; panic"),
        ],
    );
}

#[test]
fn a_panic_releases_a_place_that_waits_for_the_call_once() {
    let items = r#"
struct Bag { name: String, tags: Vec[String] }
fn bag(n: Int) -> Bag { Bag { name: f"n{n}", tags: [f"t{n}"] } }
fn over(all: Bag, r: Ref[String], n: Int) -> Int {
    let mut b = all;
    b.name = f"gone{n}";
    b.tags = vec.push(b.tags, *r);
    string.len(*r) + b.tags.len + fail(n)
}
fn boxed(all: Box[Bag], r: Ref[String], n: Int) -> Int {
    let mut b = all;
    (*b).name = f"gone{n}";
    string.len(*r) + string.len((*b).name) + fail(n)
}
fn late(all: Bag, f: Fn(Int) -> Int, n: Int) -> Int {
    let mut b = all;
    b.name = f"gone{n}";
    f(1) + fail(n)
}
"#;
    assert_cases_with(
        items,
        &[
            // The callee panics, another argument does, and the caller does later.
            ("let b = bag(1); over(b, &b.name, 1)", "panic"),
            ("let b = bag(1); over(b, &b.name, fail(1))", "panic"),
            ("let b = bag(1); over(b, &b.name, 0) + fail(1)", "panic"),
            (
                "let b = box.new_box(bag(1)); boxed(b, &(*b).name, 1)",
                "panic",
            ),
            (
                "let b = box.new_box(bag(1)); boxed(b, &(*b).name, fail(1))",
                "panic",
            ),
            (
                "let b = box.new_box(bag(1)); boxed(b, &(*b).name, 0) + fail(1)",
                "panic",
            ),
            (
                "let b = bag(1); late(b, |n: Int| -> Int { string.len(b.name) + fail(n) }, 0)",
                "panic",
            ),
            (
                "let b = bag(1); late(b, |n: Int| -> Int { string.len(b.name) + n }, fail(1))",
                "panic",
            ),
        ],
    );
}

#[test]
fn a_panic_in_drop_does_not_keep_the_other_values() {
    assert_cases(&[
        ("let a = lease(1); let b = lease(900); let c = lease(2); a.id + b.id + c.id", "drop 2; drop 900; drop 1; panic"),
        ("let p = Pair { a: lease(900), b: lease(1) }; p.a.id", "drop 900; drop 1; panic"),
        ("let v = [lease(1), lease(900), lease(2)]; v.len", "drop 1; drop 900; drop 2; panic"),
        ("let b = box.new_box(Pair { a: lease(900), b: lease(1) }); let v = [(b, lease(2))]; v.len", "drop 900; drop 1; drop 2; panic"),
        ("let mut a = lease(900); a = lease(1); a.id", "drop 900; drop 1; panic"),
        ("let mut p = Pair { a: lease(900), b: lease(1) }; p.a = lease(2); p.a.id", "drop 900; drop 2; drop 1; panic"),
        ("let mut v = [lease(1), lease(900), lease(2)]; v = vec.remove_at(v, 1); v.len", "drop 900; drop 1; drop 2; panic"),
        ("let mut v = [lease(1), lease(900), lease(2)]; v = vec.clear(v); v.len", "drop 1; drop 900; drop 2; panic"),
    ]);
}

#[test]
fn a_panic_in_a_method_of_a_core_trait_releases_what_the_operation_made() {
    let source = r#"
struct Key { id: Int, text: String }
fn key(id: Int) -> Key { Key { id: id, text: f"k{id}" } }
impl Eq[Key] { fn eq(self: Key, other: Key) -> Bool { fail(self.id / 5) == 0 && self.id == other.id } }
impl Hash[Key] { fn hash(self: Key) -> UInt64 { 7u64 } }
impl Clone[Key] { fn clone(self: Key) -> Key { Key { id: self.id + fail(self.id / 5), text: f"{self.text}'" } } }
impl Debug[Key] { fn debug(self: Key) -> String { f"key {self.id + fail(self.id / 5)}" } }

fn copies() -> Int { let v = [key(1), key(2), key(5)]; v.clone().len }
fn pair() -> Int { let v = (key(1), key(5)); v.clone().0.id }
fn text() -> Int effects { io } capabilities { io } { println_str([key(1), key(5)].debug()); 0 }
fn text_of_map() -> Int effects { io } capabilities { io } {
    let m = map.insert(map.insert(map.new_map(), 1, key(1)), 2, key(5));
    println_str(m.debug());
    0
}
fn insert() -> Int { map.size(map.insert(map.insert(map.new_map(), key(5), f"v{1}"), key(6), f"v{2}")) }
fn same() -> Int {
    let m = map.insert(map.new_map(), 1, key(5));
    let n = map.insert(map.new_map(), 1, key(6));
    if m == n { 1 } else { 0 }
}
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    run(|| -> Int { copies() });
    run(|| -> Int { pair() });
    run(|| -> Int { text() });
    run(|| -> Int { text_of_map() });
    run(|| -> Int { insert() });
    run(|| -> Int { same() });
    0
}
"#;
    assert_ends(source, "panic; panic; panic; panic; panic; panic", 0);
}

#[test]
fn a_panic_ends_a_lock_a_channel_and_a_task() {
    let source = r#"
fn locked() -> Result[Int, ConcurrencyError] effects { io, concurrency } capabilities { io, concurrency } {
    let m = try_new_mutex(lease(1))?;
    let g = lock(m)?;
    Ok(guard_value(g).id + fail(1))
}
fn sent() -> Result[Int, ConcurrencyError] effects { io, concurrency } capabilities { io, concurrency } {
    let (tx, rx): (Sender[Lease], Receiver[Lease]) = buffered_channel(2);
    let _ = send(tx, lease(2));
    let _ = send(tx, lease(3));
    let first = match recv(rx) { Ok(l) => l, Err(_) => lease(0) };
    Ok(first.id + fail(1))
}
fn result_of_a_task() -> Result[Int, ConcurrencyError] effects { io, concurrency } capabilities { io, concurrency } {
    let task = try_spawn(|| -> Lease { lease(4) })?;
    let l = join_value(task)?;
    Ok(l.id + fail(1))
}
fn value(result: Result[Int, ConcurrencyError]) -> Int { match result { Ok(n) => n, Err(_) => 0 - 1 } }
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    run(|| -> Int { value(locked()) });
    run(|| -> Int { value(sent()) });
    run(|| -> Int { value(result_of_a_task()) });
    0
}
"#;
    assert_ends(
        source,
        "drop 1; panic; drop 2; drop 3; panic; drop 4; panic",
        0,
    );
}

/// `main` is a boundary too: the values go away before the process ends.
#[test]
fn a_panic_in_main_runs_drop_and_exits_with_1() {
    let source = r#"
async fn leaf(l: Lease, n: Int) -> Int effects { io } capabilities { io } {
    let own = lease(2);
    l.id + own.id + fail(n)
}
async fn middle(n: Int) -> Int effects { io, concurrency, fs } capabilities { io, concurrency, fs } {
    let own = lease(3);
    let text = f"text {n}";
    let found = match await async_read_text_submit("no such file") { Ok(_) => 1, Err(_) => 0 };
    let sum = await leaf(lease(1), n);
    println_str(text);
    own.id + sum + found
}
async fn main() -> Int effects { io, concurrency, fs } capabilities { io, concurrency, fs } {
    let kept = lease(4);
    println_str(f"{await middle(0)}");
    kept.id + await middle(1)
}
"#;
    let stderr = assert_ends(
        source,
        "drop 2; drop 1; text 0; drop 3; 6; drop 2; drop 1; drop 3; drop 4",
        1,
    );
    assert!(stderr.contains("AICore panic at "), "{stderr}");
    assert!(stderr.contains("index_out_of_bounds"), "{stderr}");
}

/// Two panics at the same time have no place to go to.
#[test]
fn a_panic_in_drop_while_another_one_cleans_up_ends_the_process() {
    let source = r#"
fn work() -> Int effects { io } capabilities { io } {
    let first = lease(1);
    let second = lease(900);
    let third = lease(2);
    first.id + second.id + look(third, 1)
}
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    run(|| -> Int { work() });
    println_str("not here");
    0
}
"#;
    let stderr = assert_ends(source, "drop 2; drop 900", 1);
    assert_eq!(stderr.matches("AICore panic at ").count(), 2, "{stderr}");
    assert!(
        stderr.contains("a `drop` method panicked during another panic"),
        "{stderr}"
    );
}

/// `self.cell` has no value while `next` runs. A `drop` method that reads it
/// because `next` panicked is a second panic, and no access to a null pointer.
#[test]
fn a_drop_method_that_reads_a_place_without_a_value_ends_the_process() {
    let source = r#"
struct Inner { cell: Box[Int], text: String }
struct Outer { inner: Inner }
impl Drop[Outer] {
    fn drop(self: Outer) -> () effects { io } capabilities { io } {
        println_str(f"text '{self.inner.text}'");
        println_int(*self.inner.cell);
    }
}
fn next(cell: Box[Int], n: Int) -> Box[Int] { box.new_box(*cell + fail(n)) }
impl Inner { fn change(&mut self, n: Int) -> () { self.cell = next(self.cell, n); } }
fn main() -> Int effects { io } capabilities { io } {
    let mut outer = Outer { inner: Inner { cell: box.new_box(9), text: "a" } };
    outer.inner.change(0);
    println_int(*outer.inner.cell);
    outer.inner.change(1);
    println_str("not here");
    0
}
"#;
    let stderr = assert_ends(source, "9; text 'a'", 1);
    assert!(
        stderr.contains("empty_place: an earlier panic left this place without a value"),
        "{stderr}"
    );
    assert!(
        stderr.contains("a `drop` method panicked during another panic"),
        "{stderr}"
    );
}
