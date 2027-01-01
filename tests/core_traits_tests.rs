//! The core traits of `std.traits` (TRAIT-T5, #481): equality, order, hash,
//! text and clone of nested data, in programs that run under
//! `liyana run --check-leaks`, and the diagnostics of types without a trait.
//!
//! Every program here passes `liyana check` first, so a program that the checker
//! accepts and the code generator refuses fails its test.

use std::process::{Command, Output};

use liyana::diagnostics::Severity;
use tempfile::tempdir;

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

const PRELUDE: &str = r#"
import std.box;
import std.bytes;
import std.deque;
import std.io;
import std.map;
import std.set;
import std.string;
import std.traits;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
"#;

fn aic(command: &[&str], source: &str) -> Output {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write source");
    Command::new(support::liyana())
        .arg(command[0])
        .arg(&file)
        .args(&command[1..])
        .env("LIYANA_LEAK_TRACE", "1")
        .output()
        .expect("run aic")
}

fn assert_lines(source: &str, expected: &[&str]) {
    let output = aic(&["run", "--check-leaks"], source);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        expected,
        "stderr={stderr}"
    );
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

/// The errors of a program as `CODE message (help)`.
fn errors(source: &str) -> Vec<String> {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.liy");
    std::fs::write(&path, source).expect("write source");
    let front = run_on_compiler_stack("core traits", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    front
        .diagnostics
        .iter()
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|it| format!("{} {} ({})", it.code, it.message, it.help.join("; ")))
        .collect()
}

/// Each program has exactly one error, which has all the given parts.
fn assert_errors(cases: &[(&str, &[&str])]) {
    for (source, parts) in cases {
        let found = errors(&format!("{source}\nfn main() -> Int {{ 0 }}\n"));
        let [error] = &found[..] else {
            panic!("{source}\nexpected one error, found {found:#?}");
        };
        for part in *parts {
            assert!(error.contains(part), "{source}\nno '{part}' in: {error}");
        }
    }
}

/// The programs print lists of results with `debug()`.
#[test]
fn equality_and_order_follow_the_structure() {
    assert_lines(
        &format!(
            "{PRELUDE}{}",
            r#"
struct Name { first: String, last: String }
struct Pair[A, B] { left: A, right: B }
enum Tree { Leaf(Name), Many(Vec[Name]), Both((Name, Name)), Nothing }

fn name(a: String, b: String) -> Name { Name { first: f"{a}-", last: f"{b}-" } }
fn same[T](a: T, b: T) -> Bool { a == b }

fn main() -> Int effects { io } capabilities { io } {
    let n = name("a", "b");
    let many = [name("x", "y"), n];
    println_str([n == name("a", "b"), n != name("a", "c"), same(many, [name("x", "y"), n])].debug());
    let tree = Tree::Many(many);
    println_str([tree == Tree::Many(many), tree == Tree::Many([n]), tree == Tree::Nothing].debug());
    println_str([Tree::Both((n, n)) == Tree::Both((n, n)), Tree::Leaf(n) == Tree::Nothing].debug());
    let some = [Some(n), None];
    let p = Pair { left: some, right: 1.5 };
    println_str([p == Pair { left: some, right: 1.5 }, p == Pair { left: [Some(n)], right: 1.5 }].debug());
    println_str([(1, 2) < (1, 3), [1, 2] < [1], [1] < [1, 2], None < Some(0), false < true].debug());
    let ok: Result[Int, String] = Ok(9);
    println_str([ok < Err("a"), ok == Ok(9), ok >= Ok(10), ("a", 'x') > ("a", 'b')].debug());
    println_str([[] == [1], None == Some(n), () == (), (n, ()) == (n, ())].debug());
    let nan = 0.0 / 0.0;
    println_str([nan == nan, (nan, 1) != (nan, 1), 0.0 == -0.0, nan < 1.0].debug());
    0
}
"#
        ),
        &[
            "[true, true, true]",
            "[true, false, false]",
            "[true, false]",
            "[true, false]",
            "[true, false, true, true, true]",
            "[true, true, false, true]",
            "[false, false, true, true]",
            "[false, true, true, false]",
        ],
    );
}

/// An `impl` of the program decides for a value alone, inside other values and
/// in generic functions. `Loud::debug` and `Loud::clone` keep their argument,
/// so each call gets a reference of its own.
#[test]
fn an_impl_of_the_program_also_decides_inside_other_values() {
    assert_lines(
        &format!(
            "{PRELUDE}{}",
            r#"
struct Loud { text: String }
impl Eq[Loud] {
    fn eq(self: Loud, other: Loud) -> Bool { string.to_upper(self.text) == string.to_upper(other.text) }
}
impl Ord[Loud] {
    fn cmp(self: Loud, other: Loud) -> Ordering { string.to_upper(self.text).cmp(string.to_upper(other.text)) }
}
impl Hash[Loud] { fn hash(self: Loud) -> UInt64 { string.to_upper(self.text).hash() } }
impl Display[Loud] { fn display(self: Loud) -> String { self.text } }
impl Debug[Loud] { fn debug(self: Loud) -> String { let kept = [self]; f"loud {kept[0]}" } }
impl Clone[Loud] { fn clone(self: Loud) -> Loud { let kept = [self]; Loud { text: f"{kept[0]}!" } } }

struct Box[T] { value: T }
impl Eq[Box[Int]] { fn eq(self: Box[Int], other: Box[Int]) -> Bool { true } }

fn loud(text: String) -> Loud { Loud { text: f"{text}" } }
fn sorted[T: Ord](items: Vec[T]) -> Vec[T] {
    let mut out: Vec[T] = vec.new_vec();
    for item in items {
        let mut at = 0;
        for other in out { if other <= item { at = at + 1; } else { () }; };
        out = vec.insert(out, at, item);
    };
    out
}
fn show[T: Display + Debug](x: T) -> String { f"{x} is {x.debug()}" }
fn copies[T: Clone + Eq + Hash](x: T) -> Bool { x == x.clone() && x.hash() == x.clone().hash() }

fn main() -> Int effects { io } capabilities { io } {
    let a = loud("Hi");
    let b = loud("hI");
    println_str([a == b, Some(a) == Some(b), [(a, 1)] == [(b, 1)], (a, 1) == (b, 2), a.eq(b)].debug());
    println_str([a.hash() == b.hash(), [a].hash() == [b].hash(), a <= b, a < b].debug());
    println_str(f"{a} {show(b)}");
    println_str(sorted([loud("c"), loud("B"), loud("a")]).debug());
    println_str(sorted([Some((2, "b")), None, Some((1, "z")), Some((2, "a"))]).debug());
    let list = [Some(a), None];
    println_str((list.clone(), list).debug());
    println_str([copies([1, 2]), copies(a), copies(Some("x"))].debug());
    println_str([Box { value: 1 } == Box { value: 2 }, Box { value: "a" } == Box { value: "b" }].debug());
    0
}
"#
        ),
        &[
            "[true, true, true, false, true]",
            "[true, true, true, false]",
            "Hi hI is loud hI",
            "[loud a, loud B, loud c]",
            "[None, Some((1, \"z\")), Some((2, \"a\")), Some((2, \"b\"))]",
            "([Some(loud Hi!), None], [Some(loud Hi), None])",
            "[true, false, true]",
            "[true, false]",
        ],
    );
}

/// `Lease` prints when it ends, so a copy or an early end would be seen.
#[test]
fn values_with_one_owner_are_only_borrowed() {
    let source = format!(
        "{PRELUDE}{}",
        r#"
struct Lease { id: Int, name: String }
impl Drop[Lease] { fn drop(self: Lease) -> () effects { io } capabilities { io } { println_str(f"end {self.name}"); } }

struct Index { name: String, items: Map[String, Int] }
impl Debug[Index] { fn debug(self: Index) -> String { f"{self.name}{self.items.debug()}" } }
impl Clone[Index] {
    fn clone(self: Index) -> Index {
        let mut items: Map[String, Int] = map.new_map();
        for entry in map.entries(self.items) { items = map.insert(items, entry.key, entry.value); };
        Index { name: f"{self.name}", items: items }
    }
}

fn index(name: String, n: Int) -> Index {
    let mut items: Map[String, Int] = map.new_map();
    items = map.insert(items, "b", n);
    items = map.insert(items, "a", 1);
    Index { name: name, items: items }
}

#[no_share]
fn quiet(a: Vec[Index], b: Vec[Index]) -> String { f"{a == b} {a != b} {a.debug()}" }

fn main() -> Int effects { io } capabilities { io } {
    let a = Lease { id: 1, name: "a" };
    let b = Lease { id: 1, name: "b" };
    println_str([a == b, a == Lease { id: 1, name: "a" }, vec.contains([a], b)].debug());
    println_str("compared");
    let x = [index("x", 2), index("y", 3)];
    let y = x.clone();
    println_str(quiet(x, y));
    println_str([x[0] == y[1], Some(x[0].clone()) == None].debug());
    0
}
"#
    );
    assert_lines(
        &source,
        &[
            "[false, true, false]",
            "end a",
            "end a",
            "compared",
            "true false [x{\"a\": 1, \"b\": 2}, y{\"a\": 1, \"b\": 3}]",
            "[false, false]",
            "end b",
        ],
    );
}

#[test]
fn collections_compare_and_show_their_items() {
    assert_lines(
        &format!(
            "{PRELUDE}{}",
            r#"
fn queue(items: Vec[Int], first: Int) -> Deque[Int] {
    let mut q: Deque[Int] = deque.new_deque();
    for item in items { q = deque.push_back(q, item); };
    deque.push_front(q, first)
}

fn main() -> Int effects { io } capabilities { io } {
    let mut m: Map[Int, String] = map.new_map();
    m = map.insert(m, 5, "x");
    m = map.insert(m, 2, "y");
    let mut n: Map[Int, String] = map.new_map();
    n = map.insert(n, 2, "y");
    let before = m == n;
    n = map.insert(n, 5, "x");
    println_str((before, m == n, m).debug());
    let mut s: Set[String] = set.new_set();
    println_str(s.debug());
    s = set.add(set.add(s, "b"), "a");
    println_str((s == s, s).debug());
    let q = queue([1, 2], 0);
    let mut r: Deque[Int] = deque.new_deque();
    for item in [0, 1, 2] { r = deque.push_back(r, item); };
    println_str((q, q == r, q.hash() == r.hash(), q < r, q < queue([1, 3], 0), q.clone() == r).debug());
    let b = bytes.from_string("ab\n\"");
    println_str((b, b == b.clone(), b < bytes.from_string("ac")).debug());
    println_str((200u8, -5i128, 'c', '\'', "a\\\t\u{1}é", 1.5f32, true, (), Err::[Int, String]("no")).debug());
    println_str(f"{7u8.display()} {'c'.display()} {(2.5).display()}");
    0
}
"#
        ),
        &[
            "(false, true, {2: \"y\", 5: \"x\"})",
            "{}",
            "(true, {\"a\", \"b\"})",
            "([0, 1, 2], true, true, false, true, true)",
            "(b\"ab\\n\\\"\", true, true)",
            "(200, -5, 'c', '\\'', \"a\\\\\\t\\u{1}é\", 1.5, true, (), Err(\"no\"))",
            "7 c 2.5",
        ],
    );
}

/// The numbers are from an independent model of the hash. They must not change:
/// a program can store them.
#[test]
fn hashes_are_the_same_everywhere() {
    assert_lines(
        &format!(
            "{PRELUDE}{}",
            r#"
fn main() -> Int effects { io } capabilities { io } {
    println_str((1.hash(), "x".hash(), [1, 2, 3].hash()).debug());
    println_str([1.hash() == 2.hash(), "".hash() == "x".hash(), [1, 2].hash() == [2, 1].hash()].debug());
    let empty: Vec[Int] = [];
    println_str([[[1], empty].hash() == [empty, [1]].hash(), (1, 2).hash() == (2, 1).hash()].debug());
    0
}
"#
        ),
        &[
            "(15724123639184602563, 3226519638585798126, 9051870556185906256)",
            "[false, false, false]",
            "[false, false]",
        ],
    );
}

/// The left operand keeps its value while the right one changes the variable,
/// and a method on a displayed value runs once.
#[test]
fn operands_are_evaluated_once_and_in_order() {
    assert_lines(
        &format!(
            "{PRELUDE}{}",
            r#"
fn next(v: Vec[Int]) -> Vec[Int] effects { io } capabilities { io } { println_str("next"); vec.push(v, 1) }

fn main() -> Int effects { io } capabilities { io } {
    let mut v = [1];
    let list_is_same = v == { v = next(v); v };
    let mut s = "a";
    let text_is_same = s == { s = f"{s}b"; s };
    println_str((list_is_same, v, text_is_same, s).debug());
    let last = [1, 2];
    println_str(f"{last.len()} {last.clone() == [1, 2]} {next(last).debug()}");
    0
}
"#
        ),
        &[
            "next",
            "(false, [1, 1], false, \"ab\")",
            "next",
            "2 true [1, 2, 1]",
        ],
    );
}

/// The search compares with `==`, not the bytes of the items: the strings in
/// the structs are different buffers with the same text.
#[test]
fn vector_search_uses_equality() {
    assert_lines(
        &format!(
            "{PRELUDE}{}",
            r#"
struct P { x: Int, name: String }
struct Loose { id: Int, note: String }
impl Eq[Loose] { fn eq(self: Loose, other: Loose) -> Bool { self.id == other.id } }
fn has[T](v: Vec[T], x: T) -> Bool { vec.contains(v, x) }

fn main() -> Int effects { io } capabilities { io } {
    let text = f"a{1}";
    let ps = [P { x: 1, name: text }, P { x: 2, name: f"b{1}" }];
    let p = P { x: 2, name: f"b{1}" };
    println_str([vec.contains(ps, p), has(ps, P { x: 1, name: "a1" }), has(ps, P { x: 1, name: "a2" })].debug());
    println_str([vec.index_of(ps, p), vec.index_of([1, 2], 3), vec.index_of(["a", "b"], "b")].debug());
    println_str([has([Loose { id: 1, note: "x" }], Loose { id: 1, note: "y" }), has([0.0], -0.0), has([Some(1), None], None)].debug());
    0
}
"#
        ),
        &[
            "[true, true, false]",
            "[Some(1), None, Some(1)]",
            "[true, true, true]",
        ],
    );
}

/// Traits and enums of the program with the same names change no operator, and
/// the operators need no import.
const LIST: &str = r#"
enum List { Nil, Cons(Int, Box[List]) }

impl Ord[List] {
    fn cmp(self: List, other: List) -> Ordering {
        match (self, other) {
            (Cons(a, rest), Cons(b, more)) => (a, rest).cmp((b, more)),
            (Nil, Nil) => Equal(),
            (Nil, _) => Less(),
            (_, Nil) => Greater(),
        }
    }
}
impl Hash[List] {
    fn hash(self: List) -> UInt64 {
        match self { Nil => 0.hash(), Cons(item, rest) => (item, rest).hash() }
    }
}
impl Debug[List] {
    fn debug(self: List) -> String {
        match self { Nil => "Nil", Cons(item, rest) => f"Cons({item}, {rest.debug()})" }
    }
}
impl Clone[List] {
    fn clone(self: List) -> List {
        match self { Nil => Nil(), Cons(item, rest) => Cons(item, rest.clone()) }
    }
}

fn list(count: Int, last: Int) -> List {
    let mut out = Cons(last, box.new_box(Nil()));
    for i in 0..count { out = Cons(i, box.new_box(out)); };
    out
}
"#;

#[test]
fn a_box_has_the_traits_of_its_contents() {
    assert_lines(
        &format!(
            "{PRELUDE}{LIST}{}",
            r#"
struct Counted { id: Int }
impl Clone[Counted] { fn clone(self: Counted) -> Counted { Counted { id: self.id + 1 } } }

struct Loose { id: Int, note: String, rest: Option[Box[Loose]] }
impl Eq[Loose] {
    fn eq(self: Loose, other: Loose) -> Bool { self.id == other.id && self.rest == other.rest }
}
struct Pair { left: Option[Box[Pair]], loose: Loose, right: Option[Box[Pair]] }

struct Tag { id: Int, next: Option[Box[Tag]] }
type Tagged = Tag;
impl Drop[Tagged] { fn drop(self: Tag) -> () effects { io } capabilities { io } { println_str(f"drop {self.id}"); } }

fn loose(id: Int, note: String, last: Int) -> Loose {
    Loose { id: id, note: note, rest: Some(box.new_box(Loose { id: last, note: note, rest: None() })) }
}
fn pair(count: Int, note: String, last: Int) -> Pair {
    let mut out = Pair { left: None(), loose: loose(0, note, last), right: None() };
    for i in 0..count {
        let end = Pair { left: None(), loose: loose(i, note, i), right: None() };
        out = if i % 2 == 0 {
            Pair { left: Some(box.new_box(out)), loose: loose(i, note, i), right: Some(box.new_box(end)) }
        } else {
            Pair { left: Some(box.new_box(end)), loose: loose(i, note, i), right: Some(box.new_box(out)) }
        };
    };
    out
}

fn main() -> Int effects { io } capabilities { io } {
    let text = "a";
    let a = box.new_box((1, "a"));
    println_str([a == box.new_box((1, f"{text}")), a == box.new_box((2, "a")), a < box.new_box((1, "b"))].debug());
    println_str(f"{a.debug()} {a.hash() == (1, text).hash()} {box.new_box(()) == box.new_box(())}");
    let counted = box.new_box(Counted { id: 1 });
    let copy = counted.clone();
    println_str(f"{(*counted).id} {(*copy).id}");

    let l = list(2, 7);
    println_str(l.debug());
    println_str([l == list(2, 7), l == list(2, 8), l == list(1, 7), l < list(2, 8), l.clone() == l].debug());
    println_str([l.hash() == list(2, 7).hash(), l.hash() == list(2, 8).hash()].debug());
    println_str([vec.contains([list(1, 1), l], list(2, 7)), vec.contains([l], list(1, 1))].debug());

    // `impl Eq` runs while the comparison of a deeper value waits.
    println_str([pair(1000, "a", 1) == pair(1000, "b", 1), pair(1000, "a", 1) == pair(1000, "b", 2)].debug());

    let t: Tagged = Tag { id: 1, next: Some(box.new_box(Tag { id: 2, next: None() })) };
    println_str(f"{t == t}");
    0
}
"#
        ),
        &[
            "[true, false, true]",
            "(1, \"a\") true true",
            "1 2",
            "Cons(1, Cons(0, Cons(7, Nil)))",
            "[true, false, false, true, true]",
            "[true, false]",
            "[true, false]",
            "[true, false]",
            "true",
            "drop 1",
            "drop 2",
        ],
    );
}

/// The depths that `docs/reference/core-traits.md` promises.
#[test]
fn deep_values_compare_without_more_stack() {
    assert_lines(
        &format!(
            "{PRELUDE}{LIST}{}",
            r#"
struct Dir { name: String, dirs: Vec[Dir] }
fn dir(depth: Int, name: String) -> Dir {
    let mut out = Dir { name: name, dirs: [] };
    for i in 0..depth { out = Dir { name: "d", dirs: [Dir { name: "x", dirs: [] }, out] }; };
    out
}

fn main() -> Int effects { io } capabilities { io } {
    println_str([list(1000000, 1) == list(1000000, 1), list(1000000, 1) == list(1000000, 2)].debug());
    println_str([dir(200000, "a") == dir(200000, "a"), dir(200000, "a") == dir(200000, "b")].debug());
    let l = list(100000, 1);
    println_str([l < list(100000, 2), l.hash() == list(100000, 1).hash(), l.clone() == l].debug());
    println_int(string.len(list(10000, 1).debug()));
    0
}
"#
        ),
        &[
            "[true, false]",
            "[true, false]",
            "[true, true, true]",
            "118902",
        ],
    );
}

#[test]
fn only_the_traits_of_std_have_a_meaning_for_operators() {
    assert_lines(
        r#"
import std.io;
enum Ordering { Initial, Last(String) }
trait Eq[T] { fn eq(self: T, other: T) -> Bool; }
trait Show[T] { fn display(self: T) -> String; }
struct P { x: Int, o: Ordering }
impl Eq[P] { fn eq(self: P, other: P) -> Bool { false } }
impl Show[P] { fn display(self: P) -> String { "shown" } }
fn same[T: Eq](a: T, b: T) -> Bool { a.eq(b) }

fn main() -> Int effects { io } capabilities { io } {
    let p = P { x: 1, o: Last("z") };
    println_str(f"{p == p} {p.eq(p)} {same(p, p)} {p.o == Initial} {p.display()} {(1, p.x) < (2, 0)}");
    0
}
"#,
        &["true false false false shown true"],
    );
}

#[test]
fn types_without_a_trait_are_errors_that_name_the_reason() {
    assert_errors(&[
        (
            "struct In { f: Fn(Int) -> Int } struct Out { name: String, inner: Option[In] }
            fn f(a: Out, b: Out) -> Bool { a == b }",
            &[
                "E1291",
                "'Out'",
                "field 'Out.inner'",
                "field 'In.f'",
                "'Fn(Int) -> Int' has no `Eq`",
            ],
        ),
        (
            "import std.fs; enum Cell { Num(Int), Open(FileHandle) }
            fn f(a: Cell, b: Cell) -> Bool { a != b }",
            &["E1291", "variant 'Cell::Open'", "'FileHandle' has no `Eq`"],
        ),
        (
            "import std.vec; struct F { f: Fn(Int) -> Int }
            fn has[T](v: Vec[T], x: T) -> Bool { vec.contains(v, x) }
            fn f(v: Vec[F], x: F) -> Bool { has(v, x) }",
            &["E1291", "which 'has' needs for type parameter 'T'"],
        ),
        (
            // A bound with another trait says nothing about `==`.
            "import std.traits; struct F { f: Fn(Int) -> Int }
            impl Debug[F] { fn debug(self: F) -> String { \"f\" } }
            fn same[T: Debug](a: T, b: T) -> Bool { a == b }
            fn f(a: F, b: F) -> Bool { same(a, b) }",
            &["E1291", "which 'same' needs for type parameter 'T'"],
        ),
        (
            "struct P { x: Int } fn f(a: P, b: P) -> Bool { a < b }",
            &[
                "E1355",
                "'P'",
                "`import std.traits;`",
                "`impl Ord[P] { fn cmp(self: P, other: P) -> Ordering { .. } }`",
            ],
        ),
        (
            "fn f(a: (Float, Int), b: (Float, Int)) -> Bool { a >= b }",
            &["E1355", "NaN has no place in an order"],
        ),
        (
            "fn f[T](a: T, b: T) -> Bool { a < b }",
            &["E1355", "needs the bound `T: Ord`"],
        ),
        (
            "import std.traits; struct P { x: Int } fn f(p: P) -> String { f\"{p}\" }",
            &[
                "E1204",
                "'P'",
                "add `impl Display[P] { fn display(self: P) -> String { .. } }`",
            ],
        ),
        (
            "import std.vec; fn f(v: Vec[Int]) -> String { f\"{v}\" }",
            &["E1204"],
        ),
        (
            "fn f[T](x: T) -> String { f\"{x}\" }",
            &["E1204", "needs the bound `T: Display`"],
        ),
        (
            "import std.traits; fn f(x: (Int, Float)) -> UInt64 { x.hash() }",
            &[
                "E1228",
                "'Float64' has no `Hash`",
                "NaN is not equal to itself",
            ],
        ),
        (
            "fn f(x: Int) -> UInt64 { x.hash() }",
            &[
                "E1228",
                "`hash` is the method of the core trait `Hash`",
                "add `import std.traits;`",
            ],
        ),
        (
            "import std.map; import std.traits;
            fn f(m: Map[String, Int]) -> Map[String, Int] { m.clone() }",
            &["E1228", "'Map[String, Int]' has no `Clone`"],
        ),
        (
            "import std.box; import std.map; import std.traits;
            fn f(m: Box[Map[String, Int]]) -> Box[Map[String, Int]] { m.clone() }",
            &["E1228", "'Map[String, Int]' has no `Clone`"],
        ),
        (
            "import std.box; struct Call { run: Fn(Int) -> Int, next: Option[Box[Call]] }
            fn f(a: Call, b: Call) -> Bool { a == b }",
            &["E1291", "field 'Call.run'", "'Fn(Int) -> Int' has no `Eq`"],
        ),
        (
            "import std.box; struct Node { id: Int, next: Option[Box[Node]] }
            fn f(a: Node, b: Node) -> Bool { a < b }",
            &["E1355", "`impl Ord[Node]"],
        ),
        (
            "import std.box; fn f(b: Box[Int]) -> String { f\"{b}\" }",
            &["E1204", "'Box[Int]' has no `Display`"],
        ),
        (
            "import std.traits; struct P { x: Int }
            fn g[T: Hash](x: T) -> T { x } fn f(p: P) -> P { g(p) }",
            &["E1258", "'P' has no `Hash`", "`impl Hash[P]"],
        ),
        (
            "fn f(a: Option[Int], b: Option[String]) -> Bool { a < b }",
            &["E1232", "'Option[Int]' and 'Option[String]'"],
        ),
    ]);
}

#[test]
fn an_impl_is_for_a_type_of_the_program_and_only_borrows() {
    let lease = "import std.traits; import std.vec; trait Drop[T] { fn drop(self: T) -> (); }
        struct Lease { id: Int } impl Drop[Lease] { fn drop(self: Lease) -> () { () } }";
    let keeps = format!(
        "{lease} fn end(x: Lease) -> Int {{ let kept = [x]; kept[0].id }}
        impl Eq[Lease] {{ fn eq(self: Lease, other: Lease) -> Bool {{ end(other) == self.id }} }}"
    );
    let returns =
        format!("{lease} impl Clone[Lease] {{ fn clone(self: Lease) -> Lease {{ self }} }}");
    assert_errors(&[
        (
            "import std.traits; impl Eq[Int] { fn eq(self: Int, other: Int) -> Bool { true } }",
            &[
                "E1356",
                "`Eq` cannot be implemented for 'Int'",
                "'Int' has `Eq` already",
            ],
        ),
        (
            "import std.traits; import std.vec;
            impl Display[Vec[Int]] { fn display(self: Vec[Int]) -> String { \"\" } }",
            &[
                "E1356",
                "'Vec[Int]'",
                "put the value into a struct of the program",
            ],
        ),
        (
            &keeps,
            &["E1357", "'Lease::eq' takes 'other' over", "have one owner"],
        ),
        (&returns, &["E1357", "'Lease::clone' takes 'self' over"]),
    ]);
}

#[test]
fn total_functions_compare_only_with_total_methods() {
    let types = "import std.traits; struct P { x: Int }
        impl Eq[P] { fn eq(self: P, other: P) -> Bool { self.x == other.x } }
        struct T { x: Int } impl Eq[T] { total fn eq(self: T, other: T) -> Bool { self.x == other.x } }
        total fn same[A](a: A, b: A) -> Bool { a == b }
        total fn fine(a: T, b: T) -> Bool { a == b && Some(a) != Some(b) && a.eq(b) && same(a, b) && (1, 2) < (1, 3) }";
    let direct = format!("{types} total fn f(a: Option[P], b: Option[P]) -> Bool {{ a == b }}");
    let generic = format!("{types} fn f(a: P) -> Bool {{ same(a, a) }}");
    assert_errors(&[
        (
            &direct,
            &["E2013", "'f' calls 'P::eq', which is not `total`"],
        ),
        (&generic, &["E2013", "'same' calls 'P::eq' for 'A' = 'P'"]),
    ]);
}

#[test]
fn comparing_and_formatting_make_no_second_owner() {
    let source = format!(
        "{PRELUDE}{}",
        r#"
struct Name { first: String, last: String }
impl Debug[Name] { fn debug(self: Name) -> String { f"{self.first} {self.last}" } }
impl Display[Name] { fn display(self: Name) -> String { self.debug() } }
fn f(a: Vec[Option[Name]], b: Vec[Option[Name]], n: Name) -> String {
    f"{a == b} {a != b} {n} {a.debug()} {vec.contains(b, a[0])} {[1].hash()}"
}
fn main() -> Int { 0 }
"#
    );
    let output = aic(&["check", "--report-shares"], &source);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("shares: none"), "{stdout}");
}
