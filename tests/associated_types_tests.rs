//! `type Item` in a trait and in an `impl`, the paths that name it, such as
//! `T::Item`, and the bounds that it can have.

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
    let manifest = "[package]\nname = \"types\"\nmain = \"src/main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), manifest).expect("write liyana.toml");
    let source_dir = dir.path().join("src");
    for (module, source) in files {
        let file = source_dir.join(format!("{}.liy", module.replace('.', "/")));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
        let name = match *module {
            "main" => "types.main",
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

fn diagnostics_of(files: &[(&str, &str)]) -> Vec<Diagnostic> {
    let (_dir, entry) = project(files);
    let front = run_on_compiler_stack("types", move || run_frontend(&entry));
    let front = front.expect("start the checker").expect("run the checker");
    front.diagnostics
}

/// Checks that `source` has exactly these errors. Each has a code, the text of the
/// source from its first span on, and a part of its message or its help. They are in
/// the order of the source, and then of their codes.
fn assert_errors(source: &str, expected: &[(&str, &str, &str)]) {
    let text = format!("module types.main;\n{source}");
    let diagnostics = diagnostics_of(&[("main", source)]);
    let mut found: Vec<_> = diagnostics
        .iter()
        .map(|diagnostic| {
            let span = diagnostic.spans.first().expect("a span");
            let help = diagnostic.help.join(" | ");
            let shown = format!("{} | {help}", diagnostic.message);
            (diagnostic.code.as_str(), &text[span.start..], shown)
        })
        .collect();
    found.sort_by_key(|(code, at, _)| (at.as_ptr(), *code));
    let matches = found.len() == expected.len()
        && (found.iter().zip(expected)).all(|((code, at, shown), (want, start, part))| {
            code == want && at.starts_with(start) && shown.contains(part)
        });
    assert!(matches, "found={found:#?}\nexpected={expected:#?}");
}

#[test]
fn an_associated_type_follows_the_type_with_the_trait() {
    assert_lines(
        r##"
import std.io;
import std.option;

trait Source[S] {
    type Item;
    fn pull(self: S) -> Option[Self::Item];
    fn rest(self: S) -> S;
}

struct Counter { at: Int, end: Int }

impl Source[Counter] {
    type Item = Int;
    fn pull(self: Counter) -> Option[Self::Item] {
        if self.at < self.end { Some(self.at) } else { None() }
    }
    fn rest(self: Counter) -> Counter { Counter { at: self.at + 1, end: self.end } }
}

struct Words { text: String, left: Int }

impl Source[Words] {
    type Item = String;
    fn pull(self: Words) -> Option[String] {
        if self.left > 0 { Some(self.text) } else { None() }
    }
    fn rest(self: Words) -> Words { Words { text: self.text, left: self.left - 1 } }
}

fn first[S: Source](source: S) -> Option[S::Item] { source.pull() }

fn second[S: Source](source: S) -> Option[S::Item] {
    let next = source.rest();
    next.pull()
}

fn or_else[S: Source](source: S, other: S::Item) -> S::Item {
    match first(source) {
        Some(item) => item,
        None() => other,
    }
}

struct Peeked[S: Source] { head: Option[S::Item], source: S }

fn peek[S: Source](source: S) -> Peeked[S] {
    Peeked { head: source.pull(), source: source.rest() }
}

fn sum[S: Source[Item = Int]](source: S) -> Int {
    let mut total = 0;
    let mut now = source;
    let mut going = true;
    while going {
        match now.pull() {
            Some(n) => { total = total + n; now = now.rest(); },
            None() => { going = false; },
        }
    }
    total
}

fn start() -> Counter::Item { 4 }

fn main() -> Int effects { io } capabilities { io } {
    let counter = Counter { at: 3, end: 6 };
    println_int(or_else(counter, 0));
    match second(counter) { Some(n) => println_int(n), None() => println_int(0) };
    println_str(or_else(Words { text: "hey", left: 1 }, "none"));
    println_str(or_else(Words { text: "hey", left: 0 }, "none"));
    println_int(sum(counter) + start());
    let peeked = peek(Words { text: "ho", left: 2 });
    match peeked.head {
        Some(word) => println_str(word),
        None() => println_str("nothing"),
    };
    let n: Counter::Item = 5;
    println_int(n + 1);
    0
}
"##,
        &["3", "4", "hey", "none", "16", "ho", "6"],
    );
}

#[test]
fn bounds_say_what_an_associated_type_can_do() {
    assert_lines(
        r##"
import std.io;
import std.vec;

trait Show[T] { fn show(self: T) -> String; }
impl Show[Int] { fn show(self: Int) -> String { f"int {self}" } }
impl Show[String] { fn show(self: String) -> String { f"text {self}" } }

trait Pair[P] {
    type Left: Show;
    type Right;
    const NAME: String;
    fn left(self: P) -> Self::Left;
    fn right(self: P) -> Self::Right;
    fn both(self: P) -> (Self::Left, Self::Right) { (self.left(), self.right()) }
}

struct Entry[V] { key: String, value: V }

impl[V] Pair[Entry[V]] {
    type Left = String;
    type Right = V;
    const NAME: String = "entry";
    fn left(self: Entry[V]) -> String { self.key }
    fn right(self: Entry[V]) -> V { self.value }
}

struct Point { x: Int, y: Int }
impl Pair[Point] {
    type Left = Int;
    type Right = Int;
    const NAME: String = "point";
    fn left(self: Point) -> Int { self.x }
    fn right(self: Point) -> Int { self.y }
}

fn show_left[P: Pair](pair: P) -> String {
    let (left, _) = pair.both();
    left.show()
}

fn show_both[P: Pair](pair: P) -> String where P::Right: Show {
    let (left, right) = pair.both();
    let l = left.show();
    let r = right.show();
    let name = P::NAME;
    f"{name}: {l} {r}"
}

fn rights[P: Pair](pairs: Vec[P]) -> Vec[P::Right] {
    let mut found: Vec[P::Right] = vec.new_vec();
    for pair in pairs { found = vec.push(found, pair.right()); }
    found
}

fn add_rights[P: Pair, Q: Pair[Right = Int]](p: P, q: Q) -> Int where P: Pair[Right = Int] {
    p.right() + q.right()
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(show_left(Entry { key: "k", value: 2.5 }));
    println_str(show_both(Entry { key: "k", value: 7 }));
    println_str(show_both(Point { x: 1, y: 2 }));
    let all = rights([Entry { key: "a", value: 7 }, Entry { key: "b", value: 8 }]);
    for n in all { println_int(n + 1); }
    println_int(add_rights(Entry { key: "k", value: 7 }, Point { x: 1, y: 2 }));
    0
}
"##,
        &[
            "text k",
            "entry: text k int 7",
            "point: int 1 int 2",
            "8",
            "9",
            "9",
        ],
    );
}

#[test]
fn a_path_goes_through_a_trait_a_supertrait_and_another_type() {
    assert_lines(
        r##"
import std.io;
import std.vec;

trait Convert[A, B] { type Out; fn convert(self: A, by: B) -> Self::Out; }
struct Mile { n: Int }
impl Convert[Mile, Int] { type Out = String; fn convert(self: Mile, by: Int) -> String { f"{self.n * by} m" } }
impl Convert[Mile, String] { type Out = Int; fn convert(self: Mile, by: String) -> Int { self.n } }

trait ToInt[T]: Convert[T, Int] {}
impl ToInt[Mile] {}
fn text_of[T: ToInt](t: T) -> Convert[T, Int]::Out { t.convert(1000) }
fn text_of2[T: ToInt](t: T) -> T::Out { t.convert(1000) }
fn to_text() -> Convert[Mile, Int]::Out { text_of(Mile { n: 3 }) }

trait Iter2[I] { type Item; fn one(self: I) -> Self::Item; }
trait Iterable2[C] { type Iter: Iter2; fn iter2(self: C) -> Self::Iter; }
struct Ones { n: Int }
impl Iter2[Ones] { type Item = Int; fn one(self: Ones) -> Int { self.n } }
struct Bag { n: Int }
impl Iterable2[Bag] { type Iter = Ones; fn iter2(self: Bag) -> Ones { Ones { n: self.n } } }

fn head[C: Iterable2](c: C) -> C::Iter::Item { let it = c.iter2(); it.one() }

fn head_sum[C: Iterable2](c: C) -> Int where C::Iter: Iter2[Item = Int] { head(c) + c.iter2().one() }

fn main() -> Int effects { io } capabilities { io } {
    println_str(to_text());
    println_int(head(Bag { n: 9 }));
    println_int(head_sum(Bag { n: 9 }));
    let m = Mile { n: 4 };
    println_str(text_of2(m));
    0
}
"##,
        &["3000 m", "9", "18", "4000 m"],
    );
}

#[test]
fn generic_and_blanket_impls_have_associated_types() {
    assert_lines(
        r##"
import std.io;
import std.vec;
// Generic impls, blanket impls, defaults, constants and paths by associated types.
trait Zero[T] { const ZERO: Self; fn add(self: T, other: T) -> T; fn make() -> T; }
impl Zero[Int] { const ZERO: Int = 0; fn add(self: Int, other: Int) -> Int { self + other } fn make() -> Int { 7 } }
trait Source[S] {
    type Item;
    fn pull(self: S) -> Self::Item;
    fn twice(self: S) -> Vec[Self::Item] { [self.pull(), self.pull()] }
    fn with(self: S, other: S::Item) -> Vec[S::Item] { [self.pull(), other] }
}
struct Ints { n: Int }
impl Source[Ints] { type Item = Int; fn pull(self: Ints) -> Int { self.n } }
struct Wrap[S: Source] { inner: S }
impl[S: Source] Source[Wrap[S]] {
    type Item = Option[S::Item];
    fn pull(self: Wrap[S]) -> Option[S::Item] { Some(self.inner.pull()) }
}
impl Vec {
    fn head_of[S: Source](self: Vec[S]) -> Option[S::Item] { match self.get(0) { Some(s) => Some(s.pull()), None() => None() } }
}
impl[S: Source] Wrap[S] {
    fn unwrap(self: Wrap[S]) -> S::Item { self.inner.pull() }
    fn new(s: S) -> Wrap[S] { Wrap { inner: s } }
}
fn sum[S: Source](s: S) -> S::Item where S::Item: Zero {
    let mut total = S::Item::ZERO;
    for x in s.twice() { total = total.add(x); }
    total.add(S::Item::make())
}
trait Doubled[D] { type Out; fn doubled(self: D) -> Self::Out; }
impl[T: Zero] Doubled[T] { type Out = (T, T); fn doubled(self: T) -> (T, T) { (self, self) } }
fn use_doubled[T: Zero](t: T) -> T::Out where T: Doubled { t.doubled() }
fn blanket[T: Zero](t: T) -> Doubled[T]::Out { t.doubled() }

fn main() -> Int effects { io } capabilities { io } {
    let w = Wrap::new(Ints { n: 4 });
    match w.pull() { Some(n) => println_int(n), None() => () };
    println_int(w.unwrap());
    for x in (Ints { n: 5 }).twice() { println_int(x); }
    for x in w.with(None()) { match x { Some(n) => println_int(n), None() => println_str("none") }; }
    println_int(sum(Ints { n: 5 }));
    let (a, b) = blanket(3);
    println_int(a + b);
    let (c, d) = use_doubled(4);
    println_int(c + d);
    match [Ints { n: 1 }].head_of() { Some(n) => println_int(n), None() => () };
    let deep = Wrap::new(Wrap::new(Ints { n: 6 })).pull();
    match deep { Some(Some(n)) => println_int(n), _ => () };
    0
}
"##,
        &["4", "4", "5", "5", "4", "none", "17", "6", "8", "1", "6"],
    );
}

#[test]
fn an_associated_type_decides_which_impl_fits() {
    assert_lines(
        r##"
import std.io;
// Overlap: an associated type decides which impl is the right one.
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
struct Ints { n: Int }
struct Texts { t: String }
impl Source[Ints] { type Item = Int; fn pull(self: Ints) -> Int { self.n } }
impl Source[Texts] { type Item = String; fn pull(self: Texts) -> String { self.t } }
trait Describe[T] { fn describe(self: T) -> String; }
impl[S: Source[Item = Int]] Describe[S] { fn describe(self: S) -> String { let n = self.pull(); f"int source {n}" } }
impl Describe[Texts] { fn describe(self: Texts) -> String { self.t } }
fn desc[T: Describe](t: T) -> String { t.describe() }
fn desc_s[T: Source[Item = Int]](t: T) -> String { t.describe() }
fn main() -> Int effects { io } capabilities { io } {
    println_str(Ints { n: 3 }.describe());
    println_str(desc(Ints { n: 3 }));
    println_str(desc_s(Ints { n: 4 }));
    println_str(desc(Texts { t: "t" }));
    0
}
"##,
        &["int source 3", "int source 3", "int source 4", "t"],
    );
}

#[test]
fn the_traits_of_the_language_hold_for_associated_types() {
    assert_lines(
        r##"
import std.io;
import std.vec;
import std.map;
import std.traits;
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; fn all(self: S) -> Vec[Self::Item]; }
struct Ints { n: Int }
impl Source[Ints] { type Item = Int; fn pull(self: Ints) -> Int { self.n } fn all(self: Ints) -> Vec[Int] { [self.n, 2, self.n] } }
fn count[S: Source](s: S) -> Int where S::Item: Eq {
    let one = s.pull();
    let mut n = 0;
    for x in s.all() { if x == one { n = n + 1; } }
    n
}
fn most[S: Source](s: S) -> S::Item where S::Item: Ord {
    let mut best = s.pull();
    for x in s.all() { if x > best { best = x; } }
    best
}
fn text[S: Source](s: S) -> String where S::Item: Display { let x = s.pull(); f"<{x}>" }
fn dbg[S: Source](s: S) -> String where S::Item: Debug { let x = s.all(); debug_text(x) }
fn index[S: Source](s: S) -> Int where S::Item: Eq + Hash {
    let mut m: Map[S::Item, Int] = map.new_map();
    for x in s.all() { m = map.insert(m, x, 1); }
    map.size(m)
}
fn debug_text[T: Debug](t: T) -> String { t.debug() }
fn plain(x: Int) -> Int { x + 1 }
fn apply[S: Source, U](s: S, f: Fn(S::Item) -> U) -> U { f(s.pull()) }
fn get[S: Source](s: S) -> S::Item { s.pull() }
fn call[A, B](f: Fn(A) -> B, a: A) -> B { f(a) }
struct Kept[S: Source] where S::Item: Debug { item: S::Item }
async fn later[S: Source](s: S) -> S::Item effects { concurrency } capabilities { concurrency } { s.pull() }
async fn run() -> Int effects { concurrency } capabilities { concurrency } { let x = await later(Ints { n: 8 }); x + 1 }
fn main() -> Int effects { io } capabilities { io } {
    println_int(count(Ints { n: 5 }));
    println_int(most(Ints { n: 1 }));
    println_str(text(Ints { n: 1 }));
    println_str(dbg(Ints { n: 1 }));
    println_int(index(Ints { n: 1 }));
    println_int(apply(Ints { n: 1 }, plain));
    println_int(call(|i: Ints| -> Int { get(i) }, Ints { n: 77 }));
    0
}
"##,
        &["2", "2", "<1>", "[1, 2, 1]", "2", "2", "77"],
    );
}

#[test]
fn closures_enums_and_aliases_take_associated_types() {
    assert_lines(
        r##"
import std.io;
import std.vec;
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
struct A { n: Int }
impl Source[A] { type Item = Vec[String]; fn pull(self: A) -> Vec[String] { ["a", "b"] } }
fn map_it[S: Source, U](s: S, f: Fn(S::Item) -> U) -> U { f(s.pull()) }
fn lazily[S: Source](s: S) -> Fn() -> S::Item { || -> S::Item { s.pull() } }
enum Step[S: Source] { More(S::Item, S), Done }
fn step[S: Source](s: S) -> Step[S] { More(s.pull(), s) }
fn drain[S: Source](st: Step[S]) -> Option[S::Item] { match st { More(item, _) => Some(item), Done => None() } }
type Item2[S] = Option[S];
fn alias_use(x: Item2[A::Item]) -> Int { match x { Some(v) => vec.vec_len(v), None() => 0 } }
fn main() -> Int effects { io } capabilities { io } {
    println_int(map_it(A { n: 1 }, |v: Vec[String]| -> Int { vec.vec_len(v) }));
    let f = lazily(A { n: 1 });
    for w in f() { println_str(w); }
    println_int(alias_use(drain(step(A { n: 2 }))));
    0
}
"##,
        &["2", "a", "b", "2"],
    );
}

#[test]
fn a_bound_ties_associated_types_together() {
    assert_lines(
        r##"
import std.io;
import std.vec;
trait Pool[P] { type Item; fn open(self: P) -> Self::Item; }
struct Ints { base: Int }
impl Pool[Ints] { type Item = Int; fn open(self: Ints) -> Int { self.base } }
struct Held[P: Pool] { item: P::Item }
fn use_item[P: Pool](x: P::Item, p: P) -> P::Item { x }
fn eq[A: Pool, B: Pool[Item = A::Item]](a: A, b: B) -> Vec[A::Item] { [a.open(), b.open()] }
fn pair_up[A: Pool, U](a: A, f: Fn(A::Item, U) -> U, u: U) -> U { f(a.open(), u) }
fn conv[A: Pool[Item = T], T](a: A) -> Option[T] { Some(a.open()) }
fn main() -> Int effects { io } capabilities { io } {
    let h: Held[Ints] = Held { item: 4 };
    println_int(h.item + 1);
    let n = use_item(3, Ints { base: 1 });
    println_int(n);
    for x in eq(Ints { base: 1 }, Ints { base: 2 }) { println_int(x); }
    println_int(pair_up(Ints { base: 5 }, |a: Int, b: Int| -> Int { a * b }, 3));
    match conv(Ints { base: 8 }) { Some(x) => println_int(x + 1), None() => () };
    let f = conv(Ints { base: 8 });
    0
}
"##,
        &["5", "3", "1", "2", "15", "9"],
    );
}

#[test]
fn the_bounds_of_a_trait_hold_where_it_is_a_bound() {
    assert_lines(
        r##"
import std.io;
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
trait Show[T] { fn show(self: T) -> String; }
impl Show[Int] { fn show(self: Int) -> String { f"int {self}" } }
trait Ints[S: Source[Item = Int]] { fn more(self: S) -> Int { self.pull() + 1 } }
trait Shown[S: Source] where S::Item: Show { fn text(self: S) -> String { self.pull().show() } }
struct A { n: Int }
impl Source[A] { type Item = Int; fn pull(self: A) -> Int { self.n } }
impl Ints[A] {}
impl Shown[A] {}
fn f[T: Ints](t: T) -> Int { t.pull() + t.more() }
fn g[T: Shown](t: T) -> String { t.pull().show() }
fn h[A: Source, B: Source[Item = A::Item]](a: A, b: B) -> A::Item { let x = a.pull(); let y: A::Item = b.pull(); if true { x } else { y } }
fn k[A: Source[Item = B::Item], B: Source[Item = A::Item]](a: A, b: B) -> A::Item { b.pull() }
fn l[A: Source[Item = T], B: Source[Item = T], T](a: A, b: B) -> T { if false { a.pull() } else { b.pull() } }
fn both[A: Source[Item = T], T: Show](a: A) -> String { a.pull().show() }
fn main() -> Int effects { io } capabilities { io } {
    println_int(f(A { n: 4 }));
    println_str(g(A { n: 4 }));
    println_int(h(A { n: 4 }, A { n: 5 }));
    println_int(k(A { n: 4 }, A { n: 5 }));
    println_int(l(A { n: 4 }, A { n: 5 }));
    println_str(both(A { n: 4 }));
    0
}
"##,
        &["9", "int 4", "4", "5", "5", "int 4"],
    );
}

#[test]
fn a_value_of_an_associated_type_has_one_owner() {
    assert_lines(
        r##"
import std.io;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Conn { id: Int }
impl Drop[Conn] { fn drop(self: Conn) -> () effects { io } capabilities { io } { println_int(self.id) } }

trait Pool[P] {
    type Item;
    fn open(self: P, id: Int) -> Self::Item;
}
struct Conns { base: Int }
impl Pool[Conns] { type Item = Conn; fn open(self: Conns, id: Int) -> Conn { Conn { id: self.base + id } } }
struct Texts { word: String }
impl Pool[Texts] { type Item = String; fn open(self: Texts, id: Int) -> String { let word = self.word; f"{word}{id}" } }

struct Held[P: Pool] { item: P::Item, pool: P }

fn hold[P: Pool](pool: P, id: Int) -> Held[P] { Held { item: pool.open(id), pool: pool } }
fn release[P: Pool](held: Held[P]) -> P::Item { held.item }
fn many[P: Pool](pool: P, n: Int) -> Vec[P::Item] {
    let mut all: Vec[P::Item] = vec.new_vec();
    let mut i = 0;
    while i < n {
        if i == 3 { break; }
        all = vec.push(all, pool.open(i));
        i = i + 1;
    }
    all
}
fn find[P: Pool](pool: P, id: Int) -> Option[P::Item] {
    let kept = pool.open(100);
    let mut i = 0;
    while i < 10 {
        let item = pool.open(i);
        if i == id { return Some(item); }
        i = i + 1;
    }
    None()
}
fn checked[P: Pool](pool: P, ok: Bool) -> Result[P::Item, String] {
    let a = pool.open(50);
    let b = check(ok)?;
    Ok(a)
}
fn check(ok: Bool) -> Result[Int, String] { if ok { Ok(1) } else { Err("bad") } }

fn main() -> Int effects { io } capabilities { io } {
    let pool = Conns { base: 0 };
    let held = hold(pool, 1);
    println_str("held");
    let item = release(held);
    println_str("released");
    let all = many(pool, 5);
    println_int(vec.vec_len(all) + 1000);
    let found = find(pool, 1);
    println_str("found");
    let r = checked(pool, false);
    println_str("checked");
    let texts = many(Texts { word: "w" }, 2);
    for t in texts { println_str(t); }
    let h2 = hold(Texts { word: "z" }, 7);
    println_str(h2.item);
    println_str(release(h2));
    0
}
"##,
        &[
            "held", "released", "1003", "0", "100", "found", "50", "checked", "w0", "w1", "z7",
            "z7", "1", "0", "1", "2", "1",
        ],
    );
}

#[test]
fn a_derive_works_for_a_part_of_an_associated_type() {
    assert_lines(
        r##"
import std.io;
import std.traits;
import std.map;
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
struct A { n: Int }
struct N { x: Float64 }
impl Source[A] { type Item = Int; fn pull(self: A) -> Int { self.n } }
#[derive(Debug, Clone, Eq, Ord, Hash)]
struct Held[S: Source] { item: S::Item, twice: Option[S::Item], own: Int }
#[derive(Debug, Clone)]
enum Slot[S: Source] { Full(S::Item), Named { item: S::Item, n: Int }, Empty }
#[derive(Display)]
struct Label[S: Source] { item: S::Item }
fn hold[S: Source](s: S) -> Held[S] { Held { item: s.pull(), twice: Some(s.pull()), own: 1 } }
fn text[S: Source](s: S) -> String where S::Item: Debug { let h: Held[S] = hold(s); h.debug() }
fn copy[S: Source](s: S) -> Held[S] where S::Item: Clone { let h: Held[S] = hold(s); h.clone() }
fn same[S: Source](s: S, t: S) -> Bool where S::Item: Eq { let h: Held[S] = hold(s); h == hold(t) }
fn less[S: Source](s: S, t: S) -> Bool where S::Item: Ord { let h: Held[S] = hold(s); h < hold(t) }
fn main() -> Int effects { io } capabilities { io } {
  println_str(text(A { n: 3 }));
  println_str(copy(A { n: 4 }).debug());
  let h: Held[A] = hold(A { n: 5 });
  println_str(h.clone().debug());
  println_bool(same(A { n: 1 }, A { n: 1 }));
  println_bool(less(A { n: 1 }, A { n: 2 }));
  let f: Slot[A] = Slot::Full(7);
  println_str(f.clone().debug());
  let g: Slot[A] = Slot::Named { item: 7, n: 2 };
  println_str(g.clone().debug());
  let l: Label[A] = Label { item: 9 };
  println_str(f"{l}");
  let m: Map[Held[A], Int] = map.insert(map.new_map(), h, 42);
  match map.get(m, hold(A { n: 5 })) { Some(x) => println_int(x), None => println_int(0) };
  0
}
"##,
        &[
            "Held { item: 3, twice: Some(3), own: 1 }",
            "Held { item: 4, twice: Some(4), own: 1 }",
            "Held { item: 5, twice: Some(5), own: 1 }",
            "true",
            "true",
            "Full(7)",
            "Named { item: 7, n: 2 }",
            "9",
            "42",
        ],
    );
    assert_errors(
        r##"
import std.traits;
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Conn { n: Int }
impl Drop[Conn] { fn drop(self: Conn) -> () effects { io } capabilities { io } { () } }
struct A { n: Int }
struct Plain { n: Int }
impl Source[A] { type Item = Plain; fn pull(self: A) -> Plain { Plain { n: self.n } } }
impl Source[Plain] { type Item = Conn; fn pull(self: Plain) -> Conn { Conn { n: self.n } } }
#[derive(Debug, Clone, Eq)]
struct Held[S: Source] { item: S::Item }
fn open[S: Source](h: Held[S]) -> String { h.debug() }
fn main() -> Int {
  let h: Held[A] = Held { item: Plain { n: 1 } };
  let t = h.debug();
  let k: Held[Plain] = Held { item: Conn { n: 1 } };
  let c = k.clone();
  let l = h.clone();
  0
}
"##,
        &[
            (
                "E1228",
                "h.debug() }",
                "needs the bound `where S::Item: Debug`",
            ),
            (
                "E1228",
                "h.debug();",
                "field 'Held.item': 'Plain' has no `Debug`",
            ),
            (
                "E1228",
                "k.clone();",
                "field 'Held.item': 'Conn' has no `Clone`",
            ),
            (
                "E1228",
                "h.clone();",
                "write `#[derive(Clone)]` before the declaration of 'Plain'",
            ),
        ],
    );
}

#[test]
fn an_early_exit_takes_an_error_of_an_associated_type() {
    assert_lines(
        r##"
import std.io;
import std.traits;
trait Source[S] { type Item; type Fail; fn pull(self: S) -> Result[Self::Item, Self::Fail]; }
struct A { n: Int }
struct Inner { code: Int }
struct Outer { text: String }
impl IntoError[Inner, Outer] { fn into_error(self: Inner) -> Outer { Outer { text: f"code {self.code}" } } }
impl Source[A] { type Item = Int; type Fail = Inner; fn pull(self: A) -> Result[Int, Inner] { if self.n > 0 { Ok(self.n) } else { Err(Inner { code: self.n }) } } }
fn known(a: A) -> Result[Int, Outer] { let x = a.pull()?; Ok(x + 1) }
fn open[S: Source](s: S) -> Result[S::Item, Outer] where S::Fail: IntoOuter { match s.pull() { Ok(x) => Ok(x), Err(e) => Err(e.outer()) } }
trait IntoOuter[E]: IntoError[E, Outer] { fn outer(self: E) -> Outer; }
impl IntoOuter[Inner] { fn outer(self: Inner) -> Outer { self.into_error() } }
fn asks[S: Source](s: S) -> Result[S::Item, S::Fail] { let x = s.pull()?; Ok(x) }
fn conv[S: Source](s: S) -> Result[S::Item, Outer] where S::Fail: IntoOuter { let x = s.pull()?; Ok(x) }
fn main() -> Int effects { io } capabilities { io } {
  match known(A { n: 0 - 4 }) { Ok(x) => println_int(x), Err(e) => println_str(e.text) };
  match open(A { n: 0 - 5 }) { Ok(x) => println_int(x), Err(e) => println_str(e.text) };
  match asks(A { n: 5 }) { Ok(x) => println_int(x), Err(e) => println_int(e.code) };
  match conv(A { n: 0 - 6 }) { Ok(x) => println_int(x), Err(e) => println_str(e.text) };
  0
}
"##,
        &["code -4", "code -5", "5", "code -6"],
    );
}

#[test]
fn modules_can_have_equal_names_for_traits_and_types() {
    let one = r##"
pub trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
pub struct Item { n: Int }
pub struct Box1 { n: Int }
impl Source[Box1] { type Item = Item; fn pull(self: Box1) -> Item { Item { n: self.n } } }
impl Item { pub fn num(self) -> Int { self.n } }
pub fn box1(n: Int) -> Box1 { Box1 { n: n } }
pub fn first[S: Source](s: S) -> S::Item { s.pull() }
"##;
    let two = r##"
pub trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
pub struct Item { t: String }
pub struct Box2 { t: String }
impl Source[Box2] { type Item = Item; fn pull(self: Box2) -> Item { Item { t: self.t } } }
impl Item { pub fn text(self) -> String { self.t } }
pub fn box2(t: String) -> Box2 { Box2 { t: t } }
pub fn first[S: Source](s: S) -> S::Item { s.pull() }
"##;
    let main = r##"
import std.io;
import a.one;
import b.two;
fn both[A: a.one.Source, B: b.two.Source](x: A, y: B) -> (A::Item, B::Item) { (a.one.first(x), b.two.first(y)) }
fn kept[A: a.one.Source[Item = a.one.Item]](x: A) -> Int { x.pull().num() }
fn direct(x: a.one.Box1::Item, y: b.two.Source[b.two.Box2]::Item) -> Int { x.num() }
fn main() -> Int effects { io } capabilities { io } {
    let (x, y) = both(a.one.box1(3), b.two.box2("t"));
    println_int(x.num());
    println_str(y.text());
    println_int(kept(a.one.box1(4)));
    println_int(direct(x, y));
    0
}
"##;
    assert_lines_of(
        &[("a.one", one), ("b.two", two), ("main", main)],
        &["3", "t", "4", "3"],
    );
}

#[test]
fn an_impl_gives_each_type_of_the_trait_once() {
    assert_errors(
        r##"
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
trait Show[T] { fn show(self: T) -> String; }
trait Named[N] { type Label: Show; fn label(self: N) -> Self::Label; }
trait Twice[T] { type Item; type Item; }
struct A { n: Int }
struct B { n: Int }
struct C { n: Int }
struct D { n: Int }
impl Source[A] { type Item = Int; type Other = Int; fn pull(self: A) -> String { "a" } }
impl Source[B] { fn pull(self: B) -> Int { self.n } }
impl Source[C] { type Item = Int; type Item = String; fn pull(self: C) -> Int { 1 } }
impl Source[D] { type Item = Nope; fn pull(self: D) -> Int { 1 } }
impl Named[A] { type Label = Int; fn label(self: A) -> Int { 1 } }
impl A { type Item = Int; fn two(self) -> Int { 2 } }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1345",
                "Item; }",
                "trait 'Twice' declares the type 'Item' twice",
            ),
            ("E1345", "Other = Int", "trait 'Source' has no type 'Other'"),
            (
                "E1108",
                "fn pull(self: A)",
                "expected 'Int', found 'String'",
            ),
            ("E1345", "Source[B]", "add `type Item = ..;`"),
            (
                "E1345",
                "Item = String",
                "the `impl` has the type 'Item' twice",
            ),
            ("E1228", "type Item = Nope", "unknown type 'Nope'"),
            ("E1108", "fn pull(self: D)", "expected 'Nope', found 'Int'"),
            ("E1258", "type Label = Int", "'Label: Show'"),
            (
                "E1084",
                "type Item = Int; fn two",
                "write `type Item = ..;` outside of the `impl`",
            ),
        ],
    );
}

#[test]
fn a_path_needs_a_trait_with_the_type() {
    assert_errors(
        r##"
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
trait Convert[A, B] { type Out; fn convert(self: A, by: B) -> Self::Out; }
struct A { n: Int }
fn no_bound[S](s: S) -> S::Item { s }
fn no_item[S: Source](s: S) -> S::Items { s }
fn bare[S: Source](s: S) -> Item { s.pull() }
fn equal[S: Source[Items = Int]](s: S) -> Int { 1 }
fn clause[S: Source](s: S) -> Int where S::Items: Source { 1 }
fn of_int(x: Int::Item) -> Int { 1 }
fn of_trait(x: Source::Item) -> Int { 1 }
fn one_argument(x: Convert[A]::Out) -> Int { 1 }
fn main() -> Int { 0 }
"##,
        &[
            ("E1346", "S::Item {", "add the bound `S: Source`"),
            ("E1346", "S::Items {", "did you mean `S::Item`?"),
            ("E1228", "fn bare", "unknown type 'Item'"),
            ("E1202", "{ s.pull() }", "body has type 'S::Item'"),
            ("E1346", "Items = Int", "did you mean 'Item'?"),
            ("E1346", "S::Items: Source", "did you mean `S::Item`?"),
            ("E1346", "Int::Item", "add an `impl` of it for 'Int'"),
            ("E1346", "Source::Item", "write `Source[S]::Item`"),
            ("E1346", "Convert[A]::Out", "write `Convert[A, B]::Out`"),
        ],
    );
}

#[test]
fn two_traits_with_the_type_need_the_full_form() {
    assert_errors(
        r##"
trait Left[S] { type Out; fn l(self: S) -> Self::Out; }
trait Right[S] { type Out; fn r(self: S) -> Self::Out; }
trait Both[S]: Left[S] + Right[S] {}
trait Convert[A, B] { type Out; fn convert(self: A, by: B) -> Self::Out; }
struct Mile { n: Int }
impl Convert[Mile, Int] { type Out = String; fn convert(self: Mile, by: Int) -> String { "" } }
impl Convert[Mile, String] { type Out = Int; fn convert(self: Mile, by: String) -> Int { 1 } }
fn two[S: Both](s: S) -> S::Out { s.l() }
fn right[S: Both](s: S) -> Left[S]::Out { s.l() }
fn mile() -> Mile::Out { 1 }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1347",
                "S::Out {",
                "write `Left[S]::Out` or `Right[S]::Out`",
            ),
            (
                "E1347",
                "Mile::Out",
                "write `Convert[Mile, Int]::Out` or `Convert[Mile, String]::Out`",
            ),
        ],
    );
}

#[test]
fn a_type_that_needs_itself_is_an_error() {
    assert_errors(
        r##"
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
struct A { n: Int }
struct B { n: Int }
struct L[T] { t: T }
impl Source[A] { type Item = B::Item; fn pull(self: A) -> Int { self.n } }
impl Source[B] { type Item = A::Item; fn pull(self: B) -> Int { self.n } }
impl[T: Source] Source[L[T]] { type Item = L[L[T]]::Item; fn pull(self: L[T]) -> Int { 1 } }
fn odd[S: Source[Item = Vec[S::Item]]](s: S) -> S::Item { s.pull() }
fn fine[S: Source[Item = R::Item], R: Source[Item = S::Item]](s: S, r: R) -> S::Item { r.pull() }
fn main() -> Int { 0 }
"##,
        &[
            ("E1347", "type Item = B::Item;", "needs itself"),
            ("E1347", "type Item = A::Item;", "needs itself"),
            ("E1347", "type Item = L[L[T]]::Item;", "needs itself"),
            (
                "E1347",
                "Item = Vec",
                "'S::Item' is a type with 'S::Item' in it",
            ),
        ],
    );
}

#[test]
fn a_bound_with_a_type_is_checked_for_each_use() {
    assert_errors(
        r##"
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
trait Show[T] { fn show(self: T) -> String; }
struct A { n: Int }
struct Texts { t: String }
impl Source[A] { type Item = Int; fn pull(self: A) -> Int { self.n } }
impl Source[Texts] { type Item = String; fn pull(self: Texts) -> String { self.t } }
struct NeedsInt[S: Source[Item = Int]] { s: S }
struct Labeled[S: Source] where S::Item: Show { s: S }
fn need_text[S: Source[Item = String]](s: S) -> String { s.pull() }
fn show_two[S: Source](s: S) -> String where S::Item: Show { s.pull().show() }
fn show_it[S: Source](s: S) -> String { s.pull().show() }
fn call_it[S: Source](s: S) -> String { need_text(s) }
fn call_show[S: Source](s: S) -> String { show_two(s) }
fn wrong[S: Source](s: S) -> Int { s.pull() }
fn known[S: Source[Item = Int]](s: S) -> String { s.pull() }
fn field[S: Source](s: NeedsInt[S]) -> Int { 1 }
fn texts(s: NeedsInt[Texts]) -> Int { 1 }
fn labeled(s: Labeled[Texts]) -> Int { 1 }
fn main() -> Int {
    let a = need_text(A { n: 1 });
    let b = show_two(A { n: 1 });
    let c = NeedsInt { s: Texts { t: "a" } };
    0
}
"##,
        &[
            ("E1228", "s.pull().show()", "add `where S::Item: Show`"),
            (
                "E1348",
                "need_text(s)",
                "add it to the bound of 'S': `S: Source[Item = String]`",
            ),
            ("E1258", "show_two(s)", "add `where S::Item: Show`"),
            (
                "E1202",
                "{ s.pull() }",
                "returns 'Int', but body has type 'S::Item'",
            ),
            (
                "E1202",
                "{ s.pull() }",
                "returns 'String', but body has type 'Int'",
            ),
            (
                "E1348",
                "s: NeedsInt[S]",
                "nothing says that 'S::Item' is 'Int'",
            ),
            ("E1348", "s: NeedsInt[Texts]", "found `Item = String`"),
            ("E1258", "s: Labeled[Texts]", "'S::Item: Show'"),
            (
                "E1348",
                "need_text(A",
                "use a type whose `Item` is 'String'",
            ),
            ("E1258", "show_two(A", "add `impl Show[Int] { .. }`"),
            ("E1348", "NeedsInt { s", "found `Item = String`"),
        ],
    );
}

#[test]
fn the_bounds_of_a_trait_are_checked_in_each_impl() {
    assert_errors(
        r##"
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
trait Show[T] { fn show(self: T) -> String; }
trait Labeled[S] { type Tag: Show; fn tag(self: S) -> Self::Tag; }
trait Ints[S: Source[Item = Int]] { fn more(self: S) -> Int { self.pull() + 1 } }
trait Shown[S: Source] where S::Item: Show { fn text(self: S) -> String { self.pull().show() } }
trait Tool[X] { fn go[Z: Source](self: X, z: Z) -> Int where Z::Item: Show; }
struct A { n: Int }
impl Source[A] { type Item = String; fn pull(self: A) -> String { "" } }
impl Ints[A] {}
impl Shown[A] {}
impl Tool[A] { fn go[Z: Source](self: A, z: Z) -> Int { 2 } }
fn unknown[S: Source[Item = Nope]](s: S) -> Int { 1 }
fn unknown_trait[S: Source](s: S) -> Int where S::Item: Nope { 1 }
fn label[S: Labeled[Tag = A]](s: S) -> Int { 1 }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1348",
                "impl Ints[A]",
                "needs `Item = Int`, found `Item = String`",
            ),
            ("E1258", "impl Shown[A]", "'S::Item: Show'"),
            (
                "E1108",
                "fn go[Z: Source](self: A",
                "expected 'Z::Item: Show', found none",
            ),
            ("E1228", "Item = Nope", "unknown type 'Nope'"),
            ("E1259", "S::Item: Nope", "unknown trait bound 'Nope'"),
            ("E1258", "Tag = A", "'Tag: Show'"),
        ],
    );
}

#[test]
fn generic_code_can_do_what_the_bounds_say() {
    assert_errors(
        r##"
import std.traits;
import std.vec;
import std.map;
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
struct Fns { n: Int }
impl Source[Fns] { type Item = Fn(Int) -> Int; fn pull(self: Fns) -> Fn(Int) -> Int { |x: Int| -> Int { x } } }
fn text[S: Source](s: S) -> String { let x = s.pull(); f"{x}" }
fn less[S: Source](s: S) -> Bool { s.pull() < s.pull() }
fn more[S: Source](s: S) -> Int { s.pull() + 1 }
fn same[S: Source](s: S) -> Bool { s.pull() == s.pull() }
fn outer[S: Source](s: S) -> Bool { same(s) }
fn keyed[S: Source](s: S) -> Map[S::Item, Int] { map.insert(map.new_map(), s.pull(), 1) }
fn main() -> Int {
    let a = outer(Fns { n: 1 });
    let b = keyed(Fns { n: 1 });
    0
}
"##,
        &[
            ("E1204", "x}\"", "needs the bound `where S::Item: Display`"),
            (
                "E1355",
                "s.pull() < s.pull()",
                "needs the bound `where S::Item: Ord`",
            ),
            ("E1230", "s.pull() + 1", "'S::Item' and 'Int'"),
            (
                "E1291",
                "outer(Fns",
                "which 'outer' needs for type parameter 'S::Item'",
            ),
            ("E1361", "keyed(Fns", "cannot be a key of a `Map`"),
        ],
    );
}

#[test]
fn a_type_without_the_trait_of_a_bound_is_one_error() {
    assert_errors(
        r##"
import std.map;
import std.string;
import std.traits;
struct Act { run: Fn(Int) -> Int }
impl Debug[Act] { fn debug(self: Act) -> String { "act" } }
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
trait Graph[G] { type Edges: Source; fn edges(self: G) -> Self::Edges; }
struct Acts { n: Int }
impl Source[Acts] { type Item = Act; fn pull(self: Acts) -> Act { Act { run: |x: Int| -> Int { x } } } }
impl Graph[Act] { type Edges = Acts; fn edges(self: Act) -> Acts { Acts { n: 1 } } }
fn text[S: Source](s: S) -> String where S::Item: Display { f"{s.pull()}" }
fn deep[G: Graph](g: G) -> String where G::Edges::Item: Display { f"{g.edges().pull()}" }
fn same[S: Source](s: S) -> Bool where S::Item: Eq { s.pull() == s.pull() }
fn named[S: Source[Item = T], T](s: S, x: T) -> Bool where S::Item: Eq { s.pull() == x }
fn keyed[S: Source](s: S) -> Int where S::Item: Hash + Eq { map.size(map.insert(map.new_map(), s.pull(), 1)) }
fn debugged[S: Source](s: S) -> Bool where S::Item: Debug { s.pull() == s.pull() }
fn main() -> Int {
    let s = Acts { n: 1 };
    let a = text(s);
    let b = deep(s.pull());
    let c = same(s);
    let d = named(s, s.pull());
    let e = keyed(s);
    let f = debugged(s);
    0
}
"##,
        &[
            ("E1258", "text(s)", "'S::Item: Display'"),
            ("E1258", "deep(s", "'G::Edges::Item: Display'"),
            ("E1258", "same(s)", "'S::Item: Eq'"),
            ("E1258", "named(s", "'S::Item: Eq'"),
            ("E1258", "keyed(s)", "'S::Item: Eq'"),
            ("E1258", "keyed(s)", "'S::Item: Hash'"),
            // This bound says nothing about `==`.
            (
                "E1291",
                "debugged(s)",
                "which 'debugged' needs for type parameter 'S::Item'",
            ),
        ],
    );
}

#[test]
fn a_type_parameter_that_only_a_path_names_is_written_at_the_call() {
    assert_errors(
        r##"
import std.vec;
trait Pool[P] { type Item; fn open(self: P) -> Self::Item; }
struct Ints { base: Int }
impl Pool[Ints] { type Item = Int; fn open(self: Ints) -> Int { self.base } }
fn use_item[P: Pool](x: P::Item) -> Int { 1 }
fn make[P: Pool]() -> Vec[P::Item] { vec.new_vec() }
fn main() -> Int {
    let a = use_item(3);
    let b = use_item::[Ints](3);
    let c = use_item::[Ints]("a");
    let d: Vec[Int] = make();
    let e = make::[Ints]();
    0
}
"##,
        &[
            ("E1212", "use_item(3)", "write the type arguments"),
            ("E1214", "\"a\"", "expected 'Int', found 'String'"),
            ("E1212", "make()", "write the type arguments"),
        ],
    );
}

#[test]
fn a_value_with_a_drop_method_moves_through_a_path() {
    assert_errors(
        r##"
import std.io;
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Conn { id: Int }
impl Drop[Conn] { fn drop(self: Conn) -> () effects { io } capabilities { io } { println_int(self.id) } }
trait Pool[P] { type Item; fn open(self: P) -> Self::Item; }
struct Conns { base: Int }
struct Ints { base: Int }
impl Pool[Conns] { type Item = Conn; fn open(self: Conns) -> Conn { Conn { id: self.base } } }
impl Pool[Ints] { type Item = Int; fn open(self: Ints) -> Int { self.base } }
fn twice[P: Pool](pool: P) -> (P::Item, P::Item) { let a = pool.open(); (a, a) }
fn known[P: Pool[Item = Conn]](pool: P) -> Int { let a = pool.open(); let b = a; let c = a; 1 }
fn main() -> Int effects { io } capabilities { io } {
    let (a, b) = twice(Ints { base: 1 });
    let (c, d) = twice(Conns { base: 1 });
    0
}
"##,
        &[
            ("E1277", "a; 1 }", "use of moved value 'a'"),
            (
                "E1328",
                "twice(Conns",
                "copies values of its type parameter 'P::Item'",
            ),
        ],
    );
}

#[test]
fn heads_and_objects_have_no_associated_types() {
    assert_errors(
        r##"
trait Source[S] { type Item; fn pull(self: S) -> Self::Item; }
trait Describe[T] { fn describe(self: T) -> String; }
impl[S: Source[Item = Int]] Describe[S] { fn describe(self: S) -> String { "int" } }
impl[S: Source[Item = String]] Describe[S] { fn describe(self: S) -> String { "text" } }
trait Go[X] { fn go(self: X) -> Int; }
impl[T: Source] Go[T::Item] { fn go(self: T::Item) -> Int { 1 } }
trait Plain { type Item; fn size(self) -> Int; }
fn dynamic(p: dyn Plain) -> Int { 1 }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1351",
                "impl[S: Source[Item = String]]",
                "two `impl` blocks",
            ),
            (
                "E1352",
                "T::Item] {",
                "the head of an `impl` cannot name an associated type",
            ),
            (
                "E1370",
                "p: dyn Plain",
                "with an associated type cannot be `dyn`",
            ),
        ],
    );
}

#[test]
fn forms_without_a_meaning_are_errors() {
    assert_errors(
        r##"
trait Source[S] { type Item = Int; fn pull(self: S) -> Self::Item; }
trait Many[S] { type Item[U]; }
trait Nested[S] { type Inner: Source[Item = Int]; }
struct A { n: Int }
impl Source[A] { type Item: Many = Int; fn pull(self: A) -> Int { 1 } }
trait Open[S] { pub type Item; }
fn arguments[T: Source](t: T) -> T::Item[Int] { t }
fn main() -> Int { 0 }
"##,
        &[
            ("E1084", "= Int; fn pull", "cannot have a default type"),
            ("E1084", "Item[U]", "cannot have type parameters"),
            (
                "E1084",
                "Item = Int]; }",
                "cannot say what the types of the trait are",
            ),
            ("E1084", ": Many = Int", "cannot have bounds"),
            ("E1084", "pub type Item", "remove the modifier"),
            ("E1084", "[Int] {", "cannot have type arguments"),
        ],
    );
}

#[test]
fn a_bound_says_only_what_an_associated_type_is() {
    assert_errors(
        r##"
trait Source[S] { type Item; type State; fn pull(self: S) -> Self::Item; }
fn arguments[T: Source[Int]](t: T) -> Int { 1 }
fn bound[T: Source[Item: Show + Eq, State = Int]](t: T) -> Int { 1 }
fn clause[T: Source](t: T) -> Int where T::Item = Int, T::State: Eq { 1 }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1059",
                "[Int]](t",
                "write `Source`, or `Source[Item = Int]`",
            ),
            ("E1059", "Item: Show", "`where T::Item: Show + Eq`"),
            ("E1059", "T::Item = Int", "`T: Trait[Item = Int]`"),
        ],
    );
}
