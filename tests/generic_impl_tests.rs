//! Generic inherent and trait implementations: `impl[T] Stack[T] { .. }` and
//! `impl[T: Shape] Describe[T] { .. }`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use liyana::diagnostics::Diagnostic;
use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

/// A project with the modules `files`, such as `("a.one", source)`. The entry is
/// the module `main`. The `module` lines are added.
fn project(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"impls\"\nmain = \"src/main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), manifest).expect("write liyana.toml");
    let source_dir = dir.path().join("src");
    for (module, source) in files {
        let file = source_dir.join(format!("{}.liy", module.replace('.', "/")));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
        let name = match *module {
            "main" => "impls.main",
            module => module,
        };
        std::fs::write(file, format!("module {name};\n{source}")).expect("write source");
    }
    let entry = source_dir.join("main.liy");
    (dir, entry)
}

fn aic(args: &[&str], path: &Path) -> Output {
    Command::new(support::liyana())
        .args(args)
        .arg(path)
        .env("LIYANA_LEAK_TRACE", "1")
        .output()
        .expect("run aic")
}

fn assert_lines_of(files: &[(&str, &str)], expected: &[&str]) {
    let (_dir, entry) = project(files);
    let output = aic(&["run", "--check-leaks"], &entry);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

fn assert_lines(source: &str, expected: &[&str]) {
    assert_lines_of(&[("main", source)], expected);
}

fn diagnostics(source: &str) -> Vec<Diagnostic> {
    diagnostics_of(&[("main", source)])
}

fn diagnostics_of(files: &[(&str, &str)]) -> Vec<Diagnostic> {
    let (_dir, entry) = project(files);
    let front = run_on_compiler_stack("impls", move || run_frontend(&entry));
    let front = front.expect("start the checker").expect("run the checker");
    front.diagnostics
}

/// Checks that `source` has exactly these errors. Each has a code, the text of the
/// source at its first span, and a part of its message. They are in the order of the
/// source, and then of their codes.
fn assert_errors(source: &str, expected: &[(&str, &str, &str)]) {
    let text = format!("module impls.main;\n{source}");
    let diagnostics = diagnostics(source);
    let mut found: Vec<_> = diagnostics
        .iter()
        .map(|diagnostic| {
            let span = diagnostic.spans.first().expect("a span");
            let at = &text[span.start..span.end];
            (diagnostic.code.as_str(), at, diagnostic.message.as_str())
        })
        .collect();
    found.sort_by_key(|(code, at, _)| (at.as_ptr(), *code));
    let matches = found.len() == expected.len()
        && (found.iter().zip(expected)).all(|((code, at, message), (want, start, part))| {
            code == want && at.starts_with(start) && message.contains(part)
        });
    assert!(matches, "found={found:#?}\nexpected={expected:#?}");
}

#[test]
fn a_generic_type_has_the_methods_of_its_impl_blocks() {
    assert_lines(
        r##"
import std.io;
import std.string;
import std.vec;
struct Stack[T] { items: Vec[T] }
impl[T] Stack[T] {
    fn new() -> Stack[T] { Stack { items: vec.new_vec() } }
    fn of(item: T) -> Stack[T] { Stack { items: [item] } }
    fn push(&mut self, item: T) -> () { self.items = vec.push(self.items, item); }
    fn len(self: Stack[T]) -> Int { vec.vec_len(self.items) }
    fn map[U](self: Stack[T], change: Fn(T) -> U) -> Stack[U] {
        let mut out: Stack[U] = Stack::new();
        for item in self.items { out.push(change(item)); }
        out
    }
    fn nested(self: Stack[T]) -> Stack[Stack[T]] { Stack::of(self) }
}
impl Stack[Int] { fn total(self: Stack[Int]) -> Int { let mut n = 0; for x in self.items { n = n + x; } n } }
impl Stack[String] { fn total(self: Stack[String]) -> String { let mut s = ""; for x in self.items { s = f"{s}{x}"; } s } }
// Without type arguments the methods declare the type parameters.
impl Stack { fn first[T](self: Stack[T]) -> T { self.items[0] } }
enum Tree[T] { Leaf(T), Node(Vec[Tree[T]]) }
impl[T] Tree[T] {
    fn leaves(self: Tree[T]) -> Int {
        match self { Leaf(_) => 1, Node(parts) => { let mut n = 0; for part in parts { n = n + part.leaves(); } n } }
    }
}
fn doubled[X](x: Stack[X]) -> Int { x.map(|item: X| -> Int { 2 }).total() }
fn main() -> Int effects { io } capabilities { io } {
    let mut s = Stack::new::[Int]();
    s.push(4);
    s.push(5);
    println_str(f"{s.len()} {s.total()} {s.first()} {doubled(s)}");
    let words = s.map(|n: Int| -> String { f"<{n}>" });
    println_str(f"{words.total()} {words.map::[String, Int](|w: String| -> Int { string.len(w) }).total()}");
    println_int(words.nested().nested().first().first().len());
    println_int(Node([Leaf(true), Node([Leaf(false), Leaf(true)])]).leaves());
    0
}
"##,
        &["2 9 4 4", "<4><5> 6", "2", "3"],
    );
}

#[test]
fn an_impl_can_be_for_every_type_with_a_trait() {
    assert_lines(
        r##"
import std.io;
import std.vec;

trait Show[T] { fn show(self: T) -> String; }
trait Shape[T] { fn area(self: T) -> Int; }
trait Describe[T] { fn describe(self: T) -> String; }

struct Circle { r: Int }
struct Square { s: Int }
struct Tag { name: String }
struct Pair[A] { first: A, second: A }

impl Shape[Circle] { fn area(self: Circle) -> Int { self.r * 3 } }
impl Shape[Square] { fn area(self: Square) -> Int { self.s * self.s } }
impl Show[Int] { fn show(self: Int) -> String { f"{self}" } }
impl[T: Show] Show[Pair[T]] { fn show(self: Pair[T]) -> String { let a = self.first; let b = self.second; f"({a.show()}, {b.show()})" } }
impl[T: Shape] Describe[T] { fn describe(self: T) -> String { f"area {self.area()}" } }
impl Describe[Tag] { fn describe(self: Tag) -> String { self.name } }

fn both[A: Describe, B: Describe](a: A, b: B) -> String { f"{a.describe()} / {b.describe()}" }
fn shape_text[S: Shape](s: S) -> String { s.describe() }
fn shown[S: Show](s: S) -> String { s.show() }

fn main() -> Int effects { io } capabilities { io } {
    println_str(Circle { r: 2 }.describe());
    println_str(Tag { name: "tag" }.describe());
    println_str(both(Square { s: 4 }, Tag { name: "t" }));
    println_str(shape_text(Square { s: 5 }));
    println_str(Pair { first: 1, second: 2 }.show());
    println_str(shown(Pair { first: Pair { first: 1, second: 2 }, second: Pair { first: 3, second: 4 } }));
    0
}
"##,
        &[
            "area 6",
            "tag",
            "area 16 / t",
            "area 25",
            "(1, 2)",
            "((1, 2), (3, 4))",
        ],
    );
}

#[test]
fn generic_impls_work_with_bounds_aliases_and_default_bodies() {
    assert_lines(
        r##"
import std.io;
import std.vec;
type Ints = Stack[Int];
struct Stack[T] { items: Vec[T] }
impl Ints { fn total(self: Ints) -> Int { let mut n = 0; for x in self.items { n = n + x; } n } }
type Named[V] = Stack[V];
impl[V] Named[V] { fn len(self: Named[V]) -> Int { vec.vec_len(self.items) } }

trait To[A, B] { fn to(self: A) -> B; }
struct Meters { n: Int }
impl To[Meters, Int] { fn to(self: Meters) -> Int { self.n } }
impl[T] To[Stack[T], Vec[T]] { fn to(self: Stack[T]) -> Vec[T] { self.items } }

trait Total[T] { fn sum(self: T) -> Int; }
impl[T: Total] Total[Vec[T]] { fn sum(self: Vec[T]) -> Int { let mut n = 0; for x in self { n = n + x.sum(); } n } }
impl Total[Int] { fn sum(self: Int) -> Int { self } }
fn sum_of[T: Total](x: T) -> Int { x.sum() }

trait Mapped[T] { fn mapped[U](self: T, f: Fn(Int) -> U) -> U; }
impl[T: Total] Mapped[Stack[T]] { fn mapped[U](self: Stack[T], f: Fn(Int) -> U) -> U { f(self.items.sum()) } }
fn text_of[M: Mapped](m: M) -> String { m.mapped(|x: Int| -> String { f"n={x}" }) }

trait Sized2[T] { fn size(self: T) -> Int; fn big(self: T) -> Bool { self.size() > 2 } }
impl[T] Sized2[Stack[T]] { fn size(self: Stack[T]) -> Int { self.len() } }
fn is_big[S: Sized2](s: S) -> Bool { s.big() }

fn main() -> Int effects { io } capabilities { io } {
    let s = Stack { items: [1, 2, 3] };
    println_int(s.total());
    println_int(s.len());
    println_int(vec.vec_len(s.to()));
    println_int([[1, 2], [3]].sum());
    println_int(sum_of([[[4]], [[5, 6]]]));
    println_str(text_of(s));
    println_str(s.mapped(|x: Int| -> String { f"m={x}" }));
    println_bool(s.big());
    println_bool(is_big(Stack { items: ["x"] }));
    0
}
"##,
        &["6", "3", "3", "6", "15", "n=6", "m=6", "true", "false"],
    );
}

/// `impl One[W[T]]` did not satisfy the bound for `W[Int]` before.
#[test]
fn a_generic_impl_satisfies_a_bound() {
    assert_lines(
        r##"
import std.io;
import std.vec;
trait One[T] { fn one(self: T) -> Int; }
trait Two[T]: One { fn two(self: T) -> Int { self.one() * 2 } }
trait Mark[T];
struct W[T] { v: T }
struct Plain { n: Int }
impl One[Plain] { fn one(self: Plain) -> Int { self.n } }
impl[T] One[W[T]] { fn one(self: W[T]) -> Int { 1 } }
impl[T: One] Two[T];
impl[T] Mark[W[T]];
struct Held[T: One] { v: T }
fn ask[X: One](x: X) -> Int { x.one() }
fn twice[X: Two](x: X) -> Int { x.two() + ask(x) }
fn marked[X: Mark + One](x: X) -> Int { ask(x) + 10 }
fn wrapped[X](x: X) -> Int { ask(W { v: x }) }
fn main() -> Int effects { io } capabilities { io } {
    println_int(ask(W { v: 1 }));
    println_int(twice(W { v: "a" }) + twice(Plain { n: 5 }));
    println_int(marked(W { v: [1, 2] }));
    println_int(wrapped(2.5) + Held { v: W { v: 1 } }.v.one());
    0
}
"##,
        &["1", "18", "11", "2"],
    );
}

#[test]
fn objects_and_supertraits_use_generic_impls() {
    assert_lines(
        r##"
import std.io;
import std.vec;
trait Speak { fn speak(self: Self) -> String; }
trait Loud: Speak { fn loud(self: Self) -> String { f"{self.speak()}!" } }
trait Show[T] { fn show(self: T) -> String; }
impl Show[Int] { fn show(self: Int) -> String { f"int {self}" } }
impl Show[String] { fn show(self: String) -> String { f"text {self}" } }
struct Pair[A] { first: A, second: A }
impl[A: Show] Speak[Pair[A]] { fn speak(self: Pair[A]) -> String { let a = self.first; let b = self.second; f"{a.show()} and {b.show()}" } }
impl[A: Show] Loud[Pair[A]];
struct Dog { name: String }
impl Speak[Dog] { fn speak(self: Dog) -> String { self.name } }
fn say(x: dyn Speak) -> String { x.speak() }
fn all(xs: Vec[dyn Speak]) -> String { let mut out = ""; for x in xs { out = f"{out}[{x.speak()}]"; } out }
fn of[T: Show](x: T, y: T) -> String { say(Pair { first: x, second: y }) }
fn main() -> Int effects { io } capabilities { io } {
    println_str(say(Pair { first: 1, second: 2 }));
    println_str(say(Pair { first: "a", second: "b" }));
    println_str(all([Pair { first: 1, second: 2 }, Pair { first: "a", second: "b" }, Dog { name: "rex" }]));
    let l: dyn Loud = Pair { first: 3, second: 4 };
    println_str(l.loud());
    println_str(say(l));
    println_str(of("x", "y"));
    0
}
"##,
        &[
            "int 1 and int 2",
            "text a and text b",
            "[int 1 and int 2][text a and text b][rex]",
            "int 3 and int 4!",
            "int 3 and int 4",
            "text x and text y",
        ],
    );
}

/// `Pair` compares its first parts only, so the third key of the map is the first one.
#[test]
fn the_core_traits_use_generic_impls() {
    assert_lines(
        r##"
import std.io;
import std.vec;
import std.traits;
import std.map;

struct Pair[A] { first: A, second: A }
impl[A: Eq] Eq[Pair[A]] { fn eq(self: Pair[A], other: Pair[A]) -> Bool { let a = self.first; a.eq(other.first) } }
impl[A: Ord] Ord[Pair[A]] { fn cmp(self: Pair[A], other: Pair[A]) -> Ordering { let a = self.first; a.cmp(other.first) } }
impl[A: Hash] Hash[Pair[A]] { fn hash(self: Pair[A]) -> UInt64 { let a = self.first; a.hash() } }
impl[A: Display] Display[Pair[A]] { fn display(self: Pair[A]) -> String { f"<{self.first}, {self.second}>" } }
impl[A: Clone] Clone[Pair[A]] { fn clone(self: Pair[A]) -> Pair[A] { let a = self.first; let b = self.second; Pair { first: b.clone(), second: a.clone() } } }
impl[A: Debug] Debug[Pair[A]] { fn debug(self: Pair[A]) -> String { let a = self.first; f"P({a.debug()})" } }

fn swapped[X: Clone](x: Pair[X]) -> Pair[X] { x.clone() }
fn low[X: Ord](a: Pair[X], b: Pair[X]) -> Pair[X] { if a < b { a } else { b } }

fn main() -> Int effects { io } capabilities { io } {
    let a = Pair { first: 1, second: 2 };
    let b = Pair { first: 1, second: 3 };
    println_bool(a == b);
    println_bool(a < Pair { first: 5, second: 0 });
    let t = Pair { first: "x", second: "y" };
    println_str(f"{a} {t}");
    println_str(f"{a.clone()} {swapped(b)}");
    println_str([a, b].debug());
    let l = low(Pair { first: 9, second: 9 }, Pair { first: 4, second: 4 });
    println_str(f"{l}");
    let mut m: Map[Pair[String], Int] = map.new_map();
    m = map.insert(m, Pair { first: "z", second: "1" }, 1);
    m = map.insert(m, Pair { first: "b", second: "1" }, 2);
    m = map.insert(m, Pair { first: "z", second: "2" }, 3);
    println_int(map.size(m));
    for e in m { println_str(f"{e.key} {e.value}"); }
    println_bool([a] == [b]);
    0
}
"##,
        &[
            "true",
            "true",
            "<1, 2> <x, y>",
            "<2, 1> <3, 1>",
            "[P(1), P(1)]",
            "<4, 4>",
            "2",
            "<b, 1> 2",
            "<z, 1> 3",
            "true",
        ],
    );
}

/// `Float` has no `Ord`, and `Bool` has no `Marked`, so these keys stay as they came.
#[test]
fn a_map_uses_an_order_when_its_bounds_hold() {
    assert_lines(
        r##"
import std.io;
import std.traits;
import std.vec;
import std.map;
struct Key[A] { name: String, v: A }
impl[A] Hash[Key[A]] { fn hash(self: Key[A]) -> UInt64 { self.name.hash() } }
impl[A: Ord] Ord[Key[A]] { fn cmp(self: Key[A], other: Key[A]) -> Ordering { let a = self.v; a.cmp(other.v) } }
trait Marked[T] { fn mark(self: T) -> Int; }
impl Marked[Int] { fn mark(self: Int) -> Int { 1 } }
struct Tie[A] { name: String, v: A }
impl[A] Hash[Tie[A]] { fn hash(self: Tie[A]) -> UInt64 { self.name.hash() } }
impl[A: Marked + Eq] Ord[Tie[A]] { fn cmp(self: Tie[A], other: Tie[A]) -> Ordering { other.name.cmp(self.name) } }
fn main() -> Int effects { io } capabilities { io } {
    let mut m: Map[Key[Float], Int] = map.new_map();
    m = map.insert(m, Key { name: "b", v: 1.5 }, 1);
    m = map.insert(m, Key { name: "a", v: 2.5 }, 2);
    for e in m { println_str(f"{e.key.name} {e.value}"); }
    let mut n: Map[Key[Int], Int] = map.new_map();
    n = map.insert(n, Key { name: "b", v: 5 }, 1);
    n = map.insert(n, Key { name: "a", v: 7 }, 2);
    n = map.insert(n, Key { name: "c", v: 6 }, 3);
    for e in n { println_str(f"{e.key.name} {e.value}"); }
    let mut o: Map[Tie[Int], Int] = map.new_map();
    o = map.insert(o, Tie { name: "b", v: 5 }, 1);
    o = map.insert(o, Tie { name: "c", v: 7 }, 2);
    o = map.insert(o, Tie { name: "a", v: 6 }, 3);
    for e in o { println_str(f"{e.key.name} {e.value}"); }
    let mut q: Map[Tie[Bool], Int] = map.new_map();
    q = map.insert(q, Tie { name: "b", v: true }, 1);
    q = map.insert(q, Tie { name: "c", v: true }, 2);
    q = map.insert(q, Tie { name: "a", v: false }, 3);
    for e in q { println_str(f"{e.key.name} {e.value}"); }
    0
}
"##,
        &[
            "b 1", "a 2", "b 1", "c 3", "a 2", "c 2", "b 1", "a 3", "b 1", "c 2", "a 3",
        ],
    );
}

/// The bounds of `Describe` and `Shape` need each other. `Tag` has both, because its own
/// `impl` starts the chain. `Free` has neither, so its two `impl` blocks never meet.
#[test]
fn two_impls_for_one_type_are_an_error() {
    assert_errors(
        r##"
import std.vec;
trait Shape[T] { fn area(self: T) -> Int; }
trait Describe[T] { fn describe(self: T) -> Int; }
trait To[A, B] { fn to(self: A) -> B; }
trait One[T] { fn one(self: T) -> Int; }
struct Tag { n: Int }
struct Free { n: Int }
struct W[T] { v: T }
impl[T: Shape] Describe[T] { fn describe(self: T) -> Int { 1 } }
impl Describe[Tag] { fn describe(self: Tag) -> Int { 2 } }
impl[T: Describe] Shape[T] { fn area(self: T) -> Int { 3 } }
impl[T] To[T, Int] { fn to(self: T) -> Int { 1 } }
impl[U] To[Vec[U], U] { fn to(self: Vec[U]) -> U { self[0] } }
impl[T] One[W[T]] { fn one(self: W[T]) -> Int { 1 } }
impl One[W[Int]] { fn one(self: W[Int]) -> Int { 2 } }
impl One[W[Int]] { fn one(self: W[Int]) -> Int { 3 } }
impl One[Free] { fn one(self: Free) -> Int { 3 } }
impl[T: Shape] One[T] { fn one(self: T) -> Int { 4 } }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1351",
                "impl Describe[Tag]",
                "two `impl` blocks are for 'Describe[Tag]'",
            ),
            (
                "E1351",
                "impl[U] To[Vec[U], U]",
                "two `impl` blocks are for 'To[Vec[Int], Int]'",
            ),
            (
                "E1351",
                "impl One[W[Int]] { fn one(self: W[Int]) -> Int { 2 } }",
                "two `impl` blocks are for 'One[W[Int]]'",
            ),
            (
                "E1105",
                "impl One[W[Int]] { fn one(self: W[Int]) -> Int { 3 } }",
                "conflicting impl for trait 'One'",
            ),
            (
                "E1351",
                "impl One[W[Int]] { fn one(self: W[Int]) -> Int { 3 } }",
                "two `impl` blocks are for 'One[W[Int]]'",
            ),
        ],
    );
}
#[test]
fn two_methods_with_one_name_for_one_type_are_an_error() {
    assert_errors(
        r##"
struct W[T] { v: T }
trait Shape[T] { fn area(self: T) -> Int; }
struct Dot { n: Int }
struct Bar { n: Int }
impl Shape[Dot] { fn area(self: Dot) -> Int { 1 } }
impl[T] W[T] { fn a(self: W[T]) -> Int { 1 } fn b(self: W[T]) -> Int { 1 } }
impl W[Int] { fn a(self: W[Int]) -> Int { 2 } fn c(self: W[Int]) -> Int { 2 } }
impl W[Bool] { fn c(self: W[Bool]) -> Int { 3 } }
impl[T: Shape] W[T] { fn d(self: W[T]) -> Int { 4 } }
impl W[Bar] { fn d(self: W[Bar]) -> Int { 5 } }
impl W[Dot] { fn d(self: W[Dot]) -> Int { 6 } }
impl W { fn b[T](self: W[T]) -> Int { 7 } }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1351",
                "fn a(self: W[Int])",
                "two `impl` blocks have a method 'a' for 'W[Int]'",
            ),
            (
                "E1351",
                "fn d(self: W[Dot])",
                "two `impl` blocks have a method 'd' for 'W[Dot]'",
            ),
            (
                "E1351",
                "fn b[T]",
                "two `impl` blocks have a method 'b' for 'W",
            ),
        ],
    );
}

#[test]
fn a_type_uses_the_impl_whose_bounds_it_has() {
    assert_lines(
        r##"
import std.concurrent;
import std.io;
trait Job[T] { fn run(self: T) -> Int; }
trait Name[T] { fn name(self: T) -> String; }
struct Boxed[T] { v: T }
struct Plain { n: Int }
struct Call { f: Fn(Int) -> Int }
impl Job[Plain] { fn run(self: Plain) -> Int { self.n } }
impl[T: Send] Job[Boxed[T]] { fn run(self: Boxed[T]) -> Int { 1 } }
// A function value is no `Send`, and neither is a struct that has one.
impl Job[Boxed[Call]] { fn run(self: Boxed[Call]) -> Int { let call = self.v; (call.f)(5) } }
impl[T: Send + Job] Name[T] { fn name(self: T) -> String { f"job {self.run()}" } }
impl Name[Boxed[Call]] { fn name(self: Boxed[Call]) -> String { "call" } }
impl[T: Send] Boxed[T] { fn sent(self: Boxed[T]) -> T { self.v } }
impl Boxed[Call] { fn sent(self: Boxed[Call]) -> Int { 9 } }
fn start[T: Job + Name](x: T) -> String { f"{x.run()} {x.name()}" }
fn main() -> Int effects { io } capabilities { io } {
    let call = Boxed { v: Call { f: |x: Int| -> Int { x + 1 } } };
    println_str(start(call));
    println_str(start(Boxed { v: "text" }));
    println_str(start(Boxed { v: Plain { n: 4 } }));
    println_str(f"{call.sent()} {Boxed { v: 3 }.sent()} {Plain { n: 8 }.name()}");
    0
}
"##,
        &["6 call", "1 job 1", "1 job 1", "9 3 job 8"],
    );
}

#[test]
fn a_bound_with_send_needs_a_type_that_can_leave_its_thread() {
    assert_errors(
        r##"
import std.concurrent;
trait Job[T] { fn run(self: T) -> Int; }
struct Boxed[T] { v: T }
impl[T: Send] Job[Boxed[T]] { fn run(self: Boxed[T]) -> Int { 1 } }
impl[T: Send] Boxed[T] { fn sent(self: Boxed[T]) -> Int { 3 } }
impl Job[Boxed[Int]] { fn run(self: Boxed[Int]) -> Int { 3 } }
fn start[T: Job](x: T) -> Int { x.run() }
fn direct(b: Boxed[Fn(Int) -> Int]) -> Int { b.sent() }
fn bound(b: Boxed[Fn(Int) -> Int]) -> Int { start(b) }
fn no_bound[U](b: Boxed[U]) -> Int { b.sent() }
fn no_bound_either[U](b: Boxed[U]) -> Int { start(b) }
fn good[U: Send](b: Boxed[U]) -> Int { b.sent() + start(b) }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1351",
                "impl Job[Boxed[Int]]",
                "two `impl` blocks are for 'Job[Boxed[Int]]'",
            ),
            (
                "E1258",
                "b.sent()",
                "type 'Fn(Int) -> Int' does not satisfy trait bound 'T: Send'",
            ),
            (
                "E1258",
                "start(b)",
                "type 'Boxed[Fn(Int) -> Int]' does not satisfy trait bound 'T: Job'",
            ),
            (
                "E1258",
                "b.sent()",
                "type 'U' does not satisfy trait bound 'T: Send'",
            ),
            (
                "E1258",
                "start(b)",
                "type 'Boxed[U]' does not satisfy trait bound 'T: Job'",
            ),
        ],
    );
}

#[test]
fn an_impl_declares_its_type_parameters() {
    assert_errors(
        r##"
trait Show[T] { fn show(self: T) -> Int; }
struct W[T] { v: T }
struct Two[A, B] { a: A, b: B }
impl Show[W[T]] { fn show(self: W[T]) -> Int { 1 } }
impl[A] Show[Two[A, B]] { fn show(self: Two[A, B]) -> Int { 1 } }
impl W[Elem] { fn get[Elem](self: W[Elem]) -> Elem { self.v } }
impl[T, U] W[T] { fn left(self: W[T]) -> Int { 1 } }
impl[T] W { fn right(self: W[T]) -> Int { 1 } }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1352",
                "impl Show[W[T]]",
                "the `impl` of 'Show[W[T]]' does not declare the type parameter 'T'",
            ),
            (
                "E1352",
                "impl[A] Show[Two[A, B]]",
                "does not declare the type parameter 'B'",
            ),
            (
                "E1352",
                "impl W[Elem]",
                "does not declare the type parameter 'Elem'",
            ),
            (
                "E1352",
                "impl[T, U] W[T]",
                "nothing says what the type parameter 'U' of the `impl` is",
            ),
            (
                "E1352",
                "impl[T] W ",
                "nothing says what the type parameter 'T' of the `impl` is",
            ),
        ],
    );
}

#[test]
fn an_inherent_method_goes_before_one_of_a_trait() {
    assert_lines(
        r##"
import std.io;
import std.traits;
trait Shown[T] { fn shown(self: T) -> String; }
struct Pair[A] { first: A, second: A }
struct Solo { n: Int }
impl[T] Shown[T] { fn shown(self: T) -> String { "trait" } }
impl[A: Eq] Pair[A] { fn shown(self: Pair[A]) -> String { "own" } }
impl Pair[Bool] { fn other(self: Pair[Bool]) -> String { "bool" } }
fn by_bound[T: Shown](x: T) -> String { x.shown() }
fn main() -> Int effects { io } capabilities { io } {
    let pair = Pair { first: 1, second: 2 };
    println_str(f"{pair.shown()} {by_bound(pair)} {Solo { n: 1 }.shown()} {4.shown()}");
    0
}
"##,
        &["own trait trait trait"],
    );
}

#[test]
fn a_header_that_fits_hides_the_traits_also_without_its_bound() {
    let source = r##"
import std.traits;
trait Shown[T] { fn shown(self: T) -> String; }
trait Named[T] { fn named(self: T) -> String; }
struct Pair[A] { first: A, second: A }
struct NoEq { f: Fn(Int) -> Int }
impl[T] Shown[T] { fn shown(self: T) -> String { "trait" } }
impl[A: Eq] Pair[A] { fn shown(self: Pair[A]) -> String { "own" } fn plain(self: Pair[A]) -> Int { 1 } }
impl[A: Eq] Named[Pair[A]] { fn named(self: Pair[A]) -> String { "named" } }
fn a(x: Pair[NoEq]) -> String { x.shown() }
fn b(x: Pair[NoEq]) -> Int { x.plain() }
fn c(x: Pair[NoEq]) -> String { x.named() }
fn main() -> Int { 0 }
"##;
    let missing = "type 'NoEq' does not satisfy trait bound 'A: Eq'";
    assert_errors(
        source,
        &[
            ("E1258", "x.shown()", missing),
            ("E1258", "x.plain()", missing),
            ("E1258", "x.named()", missing),
        ],
    );
    let helps: Vec<_> = (diagnostics(source).iter())
        .map(|it| {
            it.help
                .join("\n")
                .contains("the trait 'Shown' has a method 'shown'")
        })
        .collect();
    assert_eq!(helps, [true, false, false], "{:#?}", diagnostics(source));
}

#[test]
fn the_fix_of_an_old_header_declares_its_type_parameters() {
    let source = "struct W[T] { v: T }\nimpl W[T] { fn get(self: W[T]) -> T { self.v } }\nfn main() -> Int { 0 }\n";
    let found = diagnostics(source);
    let [error] = &found[..] else {
        panic!("{found:#?}");
    };
    let fix = &error.suggested_fixes[0];
    let mut text = format!("module impls.main;\n{source}");
    let place = fix.start.expect("start")..fix.end.expect("end");
    text.replace_range(place, fix.replacement.as_deref().expect("text"));
    assert!(text.contains("impl[T] W[T] {"), "{text}");
    let fixed = text.strip_prefix("module impls.main;\n").expect("module");
    assert_eq!(diagnostics(fixed).len(), 0, "{text}");
    // The methods have the type parameter then.
    assert_errors(
        "struct W[T] { v: T }\nimpl[T] W[T] { fn get[T](self: W[T]) -> T { self.v } }\nimpl[T, T] W[T] {}\nfn main() -> Int { 0 }\n",
        &[
            ("E1111", "T", "type parameter 'T' is declared more than once"),
            ("E1111", "T", "type parameter 'T' is declared more than once"),
        ],
    );
}

#[test]
fn a_header_can_have_an_alias_or_a_path() {
    let shapes = r##"
import std.vec;
pub struct Stack[T] { pub items: Vec[T] }
pub trait Total[T] { fn total(self: T) -> Int; }
impl[T] Stack[T] { pub fn size(self: Stack[T]) -> Int { vec.vec_len(self.items) } }
"##;
    // `Total` is a type here and a trait in the other module.
    let main = r##"
import impls.shapes;
import std.io;
import std.vec;
struct Total[T] { v: T }
type Ints = Stack[Int];
type Wrapped[V] = Stack[Total[V]];
impl[T] Total[T] { fn get(self: Total[T]) -> T { self.v } }
impl[T] impls.shapes.Total[Total[T]] { fn total(self: Total[T]) -> Int { 10 } }
impl Ints { fn sum(self: Ints) -> Int { let mut n = 0; for i in self.items { n = n + i; } n } }
impl[V] Wrapped[V] { fn first(self: Wrapped[V]) -> V { self.items[0].get() } }
impl[T] impls.shapes.Stack[T] { fn double(self: Stack[T]) -> Int { self.size() * 2 } }
fn main() -> Int effects { io } capabilities { io } {
    let ints: Ints = Stack { items: [4, 5] };
    let wrapped = Stack { items: [Total { v: "inner" }] };
    println_str(f"{ints.sum()} {ints.double()} {wrapped.first()} {Total { v: 1 }.total()} {wrapped.size()}");
    0
}
"##;
    assert_lines_of(
        &[("main", main), ("impls.shapes", shapes)],
        &["9 4 inner 10 1"],
    );
    // A trait of an imported module, and the type of another one by its path.
    let main = r##"
import impls.shapes;
import impls.sums;
import std.vec;
impl[T] Total[Stack[T]] { fn total(self: Stack[T]) -> Int { 10 } }
impl impls.sums.Total { fn twice(self: impls.sums.Total) -> Int { self.n * 2 } }
impl Stak[Int] { fn f(self: Stack[Int]) -> Int { 1 } }
impl impls.shapes.Stak[Int] { fn f(self: Stack[Int]) -> Int { 1 } }
impl[T: Total] Nope[T] { fn f(self: T) -> Int { self.total() } }
fn main() -> Int { Stack { items: [1] }.total() + impls.sums.Total { n: 2 }.twice() }
"##;
    let sums = "pub struct Total { pub n: Int }\n";
    let files = [
        ("main", main),
        ("impls.shapes", shapes),
        ("impls.sums", sums),
    ];
    let found = diagnostics_of(&files);
    let shown: Vec<_> = (found.iter())
        .map(|it| (it.code.as_str(), it.message.as_str()))
        .collect();
    let expected = [
        ("E1103", "'Stak' is neither a trait nor a type"),
        ("E1103", "'impls.shapes.Stak' is neither a trait nor a type"),
        ("E1103", "'Nope' is neither a trait nor a type"),
    ];
    assert_eq!(shown, expected, "{found:#?}");
}

/// The help of a bound that a type lacks names what a block with type parameters needs.
#[test]
fn the_help_names_the_bound_of_the_block_that_would_fit() {
    let source = r##"
import std.traits;
trait Shape[T] { fn area(self: T) -> Int; }
trait Describe[T] { fn describe(self: T) -> Int; }
trait Mark[T];
trait Solid[T]: Describe { fn height(self: T) -> Int { 1 } }
struct Sq { side: Int }
struct NoEq { f: Fn(Int) -> Int }
struct Stack[T] { item: T }
struct Held[T: Describe] { v: T }
impl[T: Shape] Describe[T] { fn describe(self: T) -> Int { self.area() } }
impl[T: Shape] Shape[Stack[T]] { fn area(self: Stack[T]) -> Int { self.item.area() } }
impl[T: Eq] Mark[Stack[T]];
impl Solid[Sq];
fn need[T: Describe](x: T) -> Int { x.describe() }
fn mark[T: Mark](x: T) -> Int { 1 }
fn shape[T: Shape](x: T) -> Int { 1 }
fn a(x: Sq) -> Int { need(x) }
fn b(x: Stack[Stack[Sq]]) -> Int { need(x) }
fn c(x: Stack[NoEq]) -> Int { mark(x) }
fn d() -> Int { mark(3) + shape(3) }
fn e[U](x: Stack[U]) -> Int { need(x) }
fn f(x: Held[Sq]) -> Int { 1 }
fn main() -> Int { 0 }
"##;
    let found = diagnostics(source);
    let helps: Vec<_> = found.iter().map(|it| it.help.join("\n")).collect();
    let block = "`impl[T: Shape] Describe[T]` is for";
    let expected = [
        format!("{block} 'Sq' when 'Sq' has `Shape`: add `impl Shape[Sq] {{ .. }}`; or write `impl Describe[Sq] {{ .. }}`"),
        format!("{block} 'Sq' when 'Sq' has `Shape`: add `impl Shape[Sq] {{ .. }}`; or write `impl Describe[Sq] {{ .. }}`"),
        format!("{block} 'Stack[Stack[Sq]]' when 'Sq' has `Shape`: add `impl Shape[Sq] {{ .. }}`; or write `impl Describe[Stack[Stack[Sq]]] {{ .. }}`"),
        "`impl[T: Eq] Mark[Stack[T]]` is for 'Stack[NoEq]' when 'NoEq' has `Eq`: field 'NoEq.f': 'Fn(Int) -> Int' has no `Eq`; or write `impl Mark[Stack[NoEq]];`".to_string(),
        "add `impl Mark[Int];`, or use a type that implements 'Mark'".to_string(),
        "add `impl Shape[Int] { .. }`, or use a type that implements 'Shape'".to_string(),
        format!("{block} 'Stack[U]' when 'U' has `Shape`: add the bound to 'U' (`U: Shape`)"),
        format!("struct 'Held' requires 'T: Describe'; {block} 'Sq' when 'Sq' has `Shape`: add `impl Shape[Sq] {{ .. }}`; or write `impl Describe[Sq] {{ .. }}`"),
    ];
    assert_eq!(helps, expected, "{found:#?}");
}

/// `impl Trait[Type];` says that a type has a trait. A type has no use for it.
#[test]
fn an_impl_of_a_type_has_a_block() {
    let source = r##"
struct W[T] { v: T }
struct P { v: Int }
impl P;
impl[T] W[T];
impl W[Int] {}
fn main() -> Int { 0 }
"##;
    assert_errors(
        source,
        &[
            ("E1103", "impl P;", "unknown trait 'P' in impl"),
            ("E1103", "impl[T] W[T];", "unknown trait 'W' in impl"),
        ],
    );
    for error in diagnostics(source) {
        assert!(error.help[0].contains("is a type"), "{error:#?}");
    }
}

/// An overlap is an error also when the two modules do not know of each other. Each
/// module can have its own methods for a type.
#[test]
fn overlaps_count_for_the_whole_program() {
    let shapes = "pub trait Shape[T] { fn area(self: T) -> Int; }\npub struct W[T] { pub v: T }\n";
    let one = "import impls.shapes;\nimpl[T] Shape[W[T]] { fn area(self: W[T]) -> Int { 1 } }\nimpl[T] W[T] { pub fn size(self: W[T]) -> Int { 1 } }\npub fn one(x: W[Int]) -> Int { x.size() }\n";
    let two = "import impls.shapes;\nimpl Shape[W[Int]] { fn area(self: W[Int]) -> Int { 2 } }\n";
    let main = "import impls.shapes;\nimport impls.one;\nimport impls.two;\nimpl W[Int] { fn size(self: W[Int]) -> Int { 2 } }\nfn main() -> Int { one(W { v: 1 }) + W { v: 1 }.size() }\n";
    let files = [
        ("main", main),
        ("impls.shapes", shapes),
        ("impls.one", one),
        ("impls.two", two),
    ];
    let found = diagnostics_of(&files);
    let [error] = &found[..] else {
        panic!("{found:#?}");
    };
    assert_eq!(error.code, "E1351");
    assert_eq!(error.message, "two `impl` blocks are for 'Shape[W[Int]]'");
    let names: Vec<_> = (error.spans.iter())
        .map(|span| span.file.rsplit('/').next().unwrap_or_default())
        .collect();
    assert_eq!(names.len(), 2);
    assert!(
        names.contains(&"one.liy") && names.contains(&"two.liy"),
        "{names:?}"
    );
}

#[test]
fn a_method_that_needs_endlessly_many_types_is_an_error() {
    let direct = r##"
import std.vec;
struct Stack[T] { items: Vec[T] }
trait Deep[T] { fn deep(self: T, n: Int) -> Int; }
impl Deep[Int] { fn deep(self: Int, n: Int) -> Int { n } }
impl[T] Stack[T] {
    fn grow(self: Stack[T], n: Int) -> Int { if n == 0 { 0 } else { Stack { items: [self] }.grow(n - 1) } }
}
impl[T: Deep] Deep[Stack[T]] {
    fn deep(self: Stack[T], n: Int) -> Int { if n == 0 { 0 } else { Stack { items: [self] }.deep(n - 1) } }
}
fn main() -> Int { Stack { items: [1] }.grow(3) + Stack { items: [1] }.deep(3) }
"##;
    let codes: Vec<_> = (diagnostics(direct).iter())
        .map(|it| it.code.clone())
        .collect();
    assert_eq!(codes, ["E1293", "E1293"]);
    // Through a second method only the build finds it.
    let indirect = r##"
import std.vec;
struct Stack[T] { items: Vec[T] }
impl[T] Stack[T] {
    fn ping(self: Stack[T], n: Int) -> Int { if n == 0 { 0 } else { Stack { items: [self] }.pong(n - 1) } }
    fn pong(self: Stack[T], n: Int) -> Int { self.ping(n) }
}
fn main() -> Int { Stack { items: [1] }.ping(3) }
"##;
    let (_dir, entry) = project(&[("main", indirect)]);
    let output = aic(&["run"], &entry);
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("error[E5037]"), "{text}");
    assert_eq!(text.matches("error[").count(), 1, "{text}");
}

#[test]
fn the_tools_know_the_type_parameters_of_an_impl() {
    let shapes = "pub trait Shape[T] { fn area(self: T) -> Int; }\n";
    let main = "import impls.shapes;\nimport impls.more;\nimport std.vec;\nstruct Stack[T] { items: Vec[T] }\nimpl [ T :Shape , U ]   Pair[T,U] { fn left(self: Pair[T,U]) -> T { self.a } }\nstruct Pair[A, B] { a: A, b: B }\nimpl[T] Stack[T] where T: Shape { fn top[U](self: Stack[T], u: U) -> U { u } }\nfn main() -> Int { 0 }\n";
    let more = "pub fn more() -> Int { 1 }\n";
    let files = [
        ("main", main),
        ("impls.shapes", shapes),
        ("impls.more", more),
    ];
    let (dir, entry) = project(&files);
    assert!(aic(&["fmt"], &entry).status.success());
    let text = std::fs::read_to_string(&entry).expect("read the source");
    for line in [
        "impl[T: Shape, U] Pair[T, U] {",
        "    fn left(self: Pair[T, U]) -> T {",
        "impl[T: Shape] Stack[T] {",
        "    fn top[U](self: Stack[T], u: U) -> U {",
    ] {
        assert!(text.contains(line), "{text}");
    }
    assert!(aic(&["fmt", "--check"], &entry).status.success());

    // The bound of an `impl` uses its module.
    let output = aic(&["check", "--warn-unused"], &entry);
    let shown = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(shown.contains("unused import 'impls.more'"), "{shown}");
    assert!(!shown.contains("unused import 'impls.shapes'"), "{shown}");

    let run = |args: &[&str]| {
        let mut command = Command::new(support::liyana());
        let output = command.args(args).current_dir(dir.path()).output();
        let output = output.expect("run aic");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    let symbols = run(&["symbols", "--project", "."]);
    let head = "impl[T: Shape] Stack[T] { fn top[U](self: Stack[T], u: U) -> U; }";
    assert!(symbols.contains(head), "{symbols}");
    let context = run(&["context", "--for", "function", "left", "--json"]);
    assert!(context.contains("\"name\": \"Pair\""), "{context}");
    assert!(!context.contains("\"name\": \"T\""), "{context}");
    let docs = dir.path().join("api");
    run(&["doc", "src/main.liy", "--output", &docs.to_string_lossy()]);
    let docs = std::fs::read_to_string(docs.join("api.json")).expect("read the documentation");
    let head = "impl[T: Shape] Stack[T] { fn Stack::top[U](self: Stack[T], u: U) -> U; }";
    assert!(docs.contains(head));
}

#[test]
fn drop_can_be_for_all_types_of_a_struct() {
    assert_lines(
        r##"
import std.io;
import std.vec;
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Lease[T] { id: Int, v: T }
impl[T] Drop[Lease[T]] { fn drop(self: Lease[T]) -> () effects { io } capabilities { io } { println_int(self.id) } }
struct Two[A, B] { a: A, b: B }
enum Slot[T] { Full(T), Empty }
impl[T] Drop[Slot[T]] { fn drop(self: Slot[T]) -> () effects { io } capabilities { io } { println_str("slot") } }
fn pass[T](x: Lease[T]) -> Lease[T] { x }
fn main() -> Int effects { io } capabilities { io } {
    let a = Lease { id: 1, v: f"text{1}" };
    let b = Lease { id: 2, v: [1, 2] };
    let c = [Lease { id: 3, v: 1 }, Lease { id: 4, v: 2 }];
    let d = Two { a: Lease { id: 5, v: 2.5 }, b: Full(f"x{1}") };
    let e = pass(a);
    println_str("end");
    0
}
"##,
        &["end", "1", "5", "slot", "3", "4", "2"],
    );
}

/// Only the leases with an `Int` end with `drop`. The function knows nothing of it.
#[test]
fn drop_can_be_for_one_type_of_a_generic_struct() {
    assert_lines(
        r##"
import std.io;
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Lease[T] { v: T, tag: String }
impl Drop[Lease[Int]] { fn drop(self: Lease[Int]) -> () effects { io } capabilities { io } { println_str(f"end {self.tag}") } }
fn apart[T](x: Lease[T]) -> T { let Lease { v, tag } = x; v }
fn keep[T](x: Lease[T]) -> Lease[T] { x }
fn main() -> Int effects { io } capabilities { io } {
    println_int(apart(Lease { v: 5, tag: f"a{1}" }));
    println_str(apart(Lease { v: f"text{5}", tag: f"b{1}" }));
    let c = keep(Lease { v: 6, tag: f"c{1}" });
    let d = keep(Lease { v: f"x{6}", tag: f"d{1}" });
    println_str(d.v);
    0
}
"##,
        &["end a1", "5", "text5", "x6", "end c1"],
    );
}

#[test]
fn a_trait_of_the_language_is_not_for_all_types() {
    assert_errors(
        r##"
import std.traits;
trait Drop[T] { fn drop(self: T) -> (); }
trait Shape[T] { fn area(self: T) -> Int; }
struct Lease[T] { v: T }
struct Held[T: Shape] { v: T }
impl[T] Drop[T] { fn drop(self: T) -> () { () } }
impl[T: Shape] Eq[T] { fn eq(self: T, other: T) -> Bool { self.area() == other.area() } }
impl[T: Shape] Drop[Lease[T]] { fn drop(self: Lease[T]) -> () { () } }
impl[T: Shape] Drop[Held[T]] { fn drop(self: Held[T]) -> () { () } }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1353",
                "impl[T] Drop[T]",
                "`Drop` cannot be implemented for all types",
            ),
            (
                "E1353",
                "impl[T: Shape] Eq[T]",
                "`Eq` cannot be implemented for all types",
            ),
            (
                "E1353",
                "impl[T: Shape] Drop[Lease[T]]",
                "the declaration of 'Lease' has no bound 'T: Shape'",
            ),
        ],
    );
}
