//! The methods of traits: calls through a bound, signatures in an `impl`, and names.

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
    let manifest = "[package]\nname = \"traits\"\nmain = \"src/main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), manifest).expect("write liyana.toml");
    let source_dir = dir.path().join("src");
    for (module, source) in files {
        let file = source_dir.join(format!("{}.liy", module.replace('.', "/")));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
        let name = match *module {
            "main" => "traits.main",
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
    let (_dir, entry) = project(&[("main", source)]);
    let front = run_on_compiler_stack("traits", move || run_frontend(&entry));
    let front = front.expect("start the checker").expect("run the checker");
    front.diagnostics
}

/// Checks that `source` has exactly these errors. Each has a code, the text of the
/// source at its first span, and a part of its message. They are in the order of the
/// source, and then of their codes.
fn assert_errors(source: &str, expected: &[(&str, &str, &str)]) {
    let text = format!("module traits.main;\n{source}");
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
fn local_and_escaping_trait_receivers_keep_their_values() {
    assert_lines(
        include_str!("support/trait_receivers.liy"),
        &[
            "7", "9", "14", "13", "15", "14", "23", "19", "18", "19", "19", "9",
        ],
    );
}

#[test]
fn a_generic_method_of_a_bound_has_the_types_of_its_arguments() {
    assert_lines(
        r##"
import std.io;
import std.string;
import std.vec;

trait Pick[T] {
    fn choose[U](self: T, a: U, b: U) -> U;
    fn count[U](self: T, a: Option[U], b: Option[U]) -> Int {
        (match a { Some(_) => 1, None => 0 }) + (match b { Some(_) => 1, None => 0 })
    }
    fn none[U](self: T) -> Option[U] { None() }
    fn pair[U, V](self: T, a: U, b: V) -> (V, U) { (b, a) }
    fn list[U](self: T, a: U) -> Vec[U] { vec.push(vec.new_vec(), a) }
    async fn later[U](self: T, a: U) -> U { a }
}
trait Shape { fn area(self: Self) -> Int; }

struct First {}
struct Second {}
struct Square { n: Int }
struct Triple { n: Int }

impl Pick[First] { fn choose[U](self: First, a: U, b: U) -> U { a } }
impl Pick[Second] {
    fn choose[U](self: Second, a: U, b: U) -> U { b }
    fn count[U](self: Second, a: Option[U], b: Option[U]) -> Int { 7 }
}
impl Shape[Square] { fn area(self: Square) -> Int { self.n * self.n } }
impl Shape[Triple] { fn area(self: Triple) -> Int { self.n * 3 } }

fn use_it[P: Pick](p: P) -> Int { p.choose(1, 2) + 3 }
fn mapped[A: Pick, U](p: A, u: U) -> U { p.pair(1, u).0 }
fn both[A: Pick, U: Pick](x: A, u: U) -> Int {
    x.choose(u, u).choose(1, 2) + u.choose(x, x).choose(10, 20)
}
async fn wait[P: Pick](p: P) -> Int { await p.later(4) + 1 }

fn show[P: Pick](p: P) -> () effects { io } capabilities { io } {
    let small: UInt8 = 9;
    let kept: UInt8 = p.choose(small, 7) + 1;
    let none: Option[String] = p.none();
    let made = p.choose(None(), Some("text"));
    let shape: dyn Shape = p.choose(Square { n: 5 }, Triple { n: 5 });
    let of_none = match p.none() { Some(n) => n + 1, None => 2 };
    let of_text = match none { Some(s) => s.len(), None => 0 };
    let of_made = match made { Some(s) => s.len(), None => 0 };
    println_str(f"{use_it(p)} {p.choose(500, small)} {kept} {p.count(None(), Some(3))}");
    println_str(f"{of_none} {of_text} {of_made} {shape.area()} {mapped(p, true)}");
    let long = p.choose(p.choose("a", "b"), "c".repeat(2));
    let call = p.choose(|x: Int| -> Int { x + 1 }, |x: Int| -> Int { x * 10 });
    println_str(f"{long} {call(4)} {p.list(long).len()}");
}

async fn main() -> Int effects { io } capabilities { io } {
    show(First {});
    show(Second {});
    println_int(both(First {}, Second {}));
    println_int(await wait(First {}));
    0
}
"##,
        &[
            "4 500 10 1",
            "2 0 0 25 true",
            "a 5 1",
            "5 9 8 7",
            "2 0 4 15 true",
            "cc 40 1",
            "12",
            "5",
        ],
    );
}

#[test]
fn a_generic_method_of_a_bound_checks_its_arguments() {
    let declarations = r##"
trait Show[T] { fn show(self: T) -> Int; }
impl Show[Int] { fn show(self: Int) -> Int { self } }
trait Pick[T] {
    fn choose[U](self: T, a: U, b: U) -> U;
    fn shown[U: Show](self: T, a: U) -> Int;
    fn made[U](self: T) -> Option[U];
    fn count[U](self: T, a: Option[U]) -> Int;
}
fn main() -> Int { 0 }
"##;
    let cases = [
        (
            "p.choose(1, \"a\")",
            ("E1214", "\"a\"", "expected 'Int', found 'String'"),
        ),
        (
            "p.shown(true)",
            (
                "E1258",
                "p.shown",
                "type 'Bool' does not satisfy trait bound 'U: Show'",
            ),
        ),
        (
            "p.shown(q)",
            (
                "E1258",
                "p.shown",
                "type 'Q' does not satisfy trait bound 'U: Show'",
            ),
        ),
        ("p.choose(q, q)", ("E1202", "", "")),
        (
            "p.count(None())",
            (
                "E1212",
                "p.count",
                "cannot infer generic parameters for 'Pick::count': U",
            ),
        ),
        (
            "match p.made() { Some(_) => 1, None => 0 }",
            ("E1212", "p.made", "'Pick::made': U"),
        ),
        (
            "p.choose(1)",
            ("E1213", "p.choose", "expects 2 args, got 1"),
        ),
        (
            "p.choose(missing, 2)",
            ("E1208", "missing", "unknown symbol"),
        ),
    ];
    for (body, expected) in cases {
        let source = format!("{declarations}fn f[P: Pick, Q](p: P, q: Q) -> Int {{ {body} }}\n");
        assert_errors(&source, &[expected]);
    }
}

#[test]
fn the_types_of_a_signature_count_and_not_their_names() {
    assert_lines(
        r##"
import std.io;

type Num = Int;
type Two[A] = (A, A);

trait Show[T] {
    fn show(self: T) -> Num;
    fn times(self: T, by: Two[Num]) -> Two[T];
}
trait Pick[T] {
    fn choose[U: Show + Mark](self: T, a: U, b: Two[U]) -> U;
}
trait Mark[T];

impl Show[Int] {
    fn show(self: Int) -> Int { self }
    fn times(self: Num, by: (Int, Int)) -> (Int, Int) { (self * by.0, self * by.1) }
}
impl Show[Two[Num]] {
    fn show(self: (Int, Int)) -> Num { self.0 + self.1 }
    fn times(self: Two[Int], by: Two[Int]) -> Two[Two[Int]] { (self, by) }
}
impl Mark[Num];
impl Pick[Bool] {
    fn choose[W: Mark + Show](self: Bool, a: W, b: (W, W)) -> W { if self { a } else { b.1 } }
}

fn shown[T: Show](t: T) -> Int { t.show() + 1 }
fn chosen[P: Pick](p: P) -> Int { p.choose(1, (2, 3)) + 10 }

fn main() -> Int effects { io } capabilities { io } {
    println_int(shown(4));
    println_int(4.times((2, 3)).1);
    println_int(shown((5, 6)));
    println_int(chosen(true));
    println_int(chosen(false));
    0
}
"##,
        &["5", "12", "12", "11", "13"],
    );
}

#[test]
fn another_signature_than_that_of_the_trait_is_an_error() {
    assert_errors(
        r##"
type Num = Int;
type Two[A] = (A, A);
struct Plain {}
trait Show[T] { fn show(self: T) -> Num; }
trait Mark[T];
trait Pick[T] { fn choose[U: Show + Mark](self: T, a: U, b: Option[U]) -> Two[U]; }
impl Show[Plain] { fn show(self: Plain) -> String { "" } }
impl Show[Int] { fn show(self: Int, more: Int) -> Int { more } }
impl Pick[Plain] { fn choose[W: Show](self: Plain, a: W, b: Option[W]) -> (W, W) { (a, a) } }
impl Pick[Int] {
    fn choose[W: Mark + Show](self: Int, a: W, b: Option[Plain]) -> Two[W] { (a, a) }
}
impl Pick[Bool] {
    fn choose(self: Bool, a: Int, b: Option[Int]) -> Two[Int] { (a, a) }
}
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1108",
                "fn show(self: Plain)",
                "expected 'Num', found 'String'",
            ),
            (
                "E1108",
                "fn show(self: Int, more",
                "expected 1 parameter(s), found 2",
            ),
            (
                "E1108",
                "fn choose[W: Show]",
                "expected 'Mark + Show', found 'Show'",
            ),
            (
                "E1108",
                "fn choose[W: Mark + Show]",
                "expected 'Option[W]', found 'Option[Plain]'",
            ),
            (
                "E1108",
                "fn choose(self: Bool",
                "expected 1 generic parameter(s), found 0",
            ),
        ],
    );
}

#[test]
fn self_is_the_type_of_the_impl_in_a_whole_method() {
    assert_lines(
        r##"
import std.io;
trait Shape[T] { fn grow(self: T, by: Int) -> T; fn size(self: T) -> Int; }
struct Sq { n: Int }
struct Tup(Int, Int);
struct Unit;
enum Tree { Leaf(Int), Node { a: Int, b: Int }, End }
struct Pair[A] { a: A, b: A }
impl Shape[Sq] {
    fn grow(self: Self, by: Int) -> Self { let r: Self = Self { n: self.n + by }; r }
    fn size(self: Sq) -> Int { let f = |s: Self| -> Int { s.n }; let list: Option[Self] = Some(self); match list { Some(Self { n }) => n, None => 0 } }
}
impl Sq {
    fn make(n: Int) -> Self { Self { n: n } }
    fn two() -> Self { Self::make(2) }
    fn sum(self, other: Self) -> Int { Self::size(other) + self.size() }
}
impl Tup { fn make(n: Int) -> Self { Self(n, n) } fn sum(self) -> Int { match self { Self(a, b) => a + b } } }
impl Unit { fn make() -> Self { Self } }
impl Tree {
    fn make(n: Int) -> Self { if n == 0 { Self::End } else { if n == 1 { Self::Leaf(5) } else { Self::Node { a: n, b: n } } } }
    fn sum(self) -> Int { match self { Self::Leaf(n) => n, Self::Node { a, b } => a + b, Self::End => 0 } }
}
impl Pair { fn both[A](n: A, m: A) -> Pair[A] { Self { a: n, b: m } } fn first[A](self: Pair[A]) -> A { match self { Self { a, b } => a } } fn third[A](a: A, b: A) -> Pair[A] { Self::both(b, a) } }
fn main() -> Int effects { io } capabilities { io } {
    println_int(Sq::make(3).grow(4).size());
    println_int(Sq::two().sum(Sq::make(5)));
    println_int(Tup::make(3).sum());
    println_int(Tree::make(0).sum() + Tree::make(1).sum() + Tree::make(4).sum());
    println_int(Pair::third(4, 7).first());
    0
}
"##,
        &["7", "7", "6", "13", "7"],
    );
}

#[test]
fn self_can_be_a_type_of_the_language() {
    assert_lines(
        r##"
import std.io;
import std.vec;
type Num = Int;
trait Show[T] { fn show(self: T) -> String; fn zero(self: T) -> T; }
impl Show[Num] { fn show(self: Self) -> String { let n: Self = self + 1; f"{n}" } fn zero(self: Self) -> Self { (self as Self) - self } }
impl Show[Option[Int]] { fn show(self: Self) -> String { match self { Self::Some(n) => f"some {n}", Self::None => "none" } } fn zero(self: Self) -> Self { Self::None } }
impl Show[Vec[Int]] { fn show(self: Self) -> String { f"{self.len()}" } fn zero(self: Self) -> Self { let made: Self = []; made } }
struct Small { n: Int8, next: Option[Int] }
impl Small {
    fn at(n: Int8) -> Self requires n > 0 ensures result.n >= Self::low() { let Self { n: k, .. } = Self { n: n, next: None }; Self { n: k, next: None } }
    fn low() -> Int8 { 1 }
    async fn later(self) -> Self { let all: Vec[Self] = [self]; let mut last = Self::at(1); for s in all { last = s; } last }
}
async fn main() -> Int effects { io } capabilities { io } {
    println_str(3.show());
    println_int(4.zero());
    println_str(Some(1).show());
    println_str(Some(1).zero().show());
    println_str([1, 2].show());
    let last = await Small::at(3).later();
    println_int(last.n);
    0
}
"##,
        &["4", "0", "some 1", "none", "2", "3"],
    );
}

#[test]
fn self_is_the_type_of_its_module() {
    let item = |text: &str| {
        format!(
            r##"
pub trait Make[T] {{ fn make(self: Int) -> String; }}
pub struct Item {{ pub n: Int }}
impl Item {{
    pub fn text(n: Int) -> String {{ let made = Self {{ n: n }}; made.shown() }}
    fn shown(self) -> String {{ match self {{ Self {{ n }} => f"{text} {{n}}" }} }}
}}
"##
        )
    };
    let main = r##"
import std.io;
import a.one;
import a.two;
fn main() -> Int effects { io } capabilities { io } {
    println_str(one.Item::text(1));
    println_str(two.Item::text(2));
    0
}
"##;
    assert_lines_of(
        &[
            ("a.one", &item("one")),
            ("a.two", &item("two")),
            ("main", main),
        ],
        &["one 1", "two 2"],
    );
}

#[test]
fn self_outside_of_an_impl_is_unknown() {
    assert_errors(
        r##"
struct Card { n: Int }
impl Card { fn wrong(self) -> Int { let s: Self = Self { m: 1, n: 1 }; s.n } }
fn f(x: Self) -> Int { 0 }
fn main() -> Int { 0 }
"##,
        &[
            ("E1225", "m: 1", "struct member 'Card.m' does not exist"),
            ("E1228", "x: Self", "unknown type 'Self'"),
        ],
    );
}

#[test]
fn methods_of_several_traits_can_have_one_name() {
    assert_lines(
        r##"
import std.io;
trait Plain[T] { fn label(self: T) -> String; }
trait Fancy[T] { fn label(self: T) -> String; fn stars(self: T) -> Int { 2 } }
trait Convert[T, U] { fn convert(self: T) -> U; }
trait Show { fn label(self: Self) -> String; }
struct Mile { n: Int }
struct Card { n: Int }
impl Plain[Int] { fn label(self: Int) -> String { f"plain {self}" } }
impl Fancy[Int] { fn label(self: Int) -> String { f"* {self} *" } }
impl Convert[Mile, Int] { fn convert(self: Mile) -> Int { self.n * 1609 } }
impl Convert[Mile, String] { fn convert(self: Mile) -> String { f"{self.n} mi" } }
impl Fancy[Card] { fn label(self: Card) -> String { "fancy card" } }
impl Card { fn label(self) -> String { "own card" } }
impl Plain[Card] { fn label(self: Card) -> String { "plain card" } }
impl Show[Card] { fn label(self: Card) -> String { "shown card" } }
fn plain[T: Plain](x: T) -> String { x.label() }
fn fancy[T: Fancy](x: T) -> String { x.label() }
fn shown(x: dyn Show) -> String { x.label() }
trait Metric[T]: Convert[T, Int] + Convert[T, String];
fn main() -> Int effects { io } capabilities { io } {
    println_str(plain(1)); println_str(fancy(2));
    println_str(plain(Card { n: 1 })); println_str(fancy(Card { n: 1 })); println_str(shown(Card { n: 1 }));
    println_str(Card { n: 1 }.label()); println_str(Card::label(Card { n: 1 }));
    let f = Card::label;
    println_str(f(Card { n: 2 }));
    0
}
"##,
        &[
            "plain 1",
            "* 2 *",
            "plain card",
            "fancy card",
            "shown card",
            "own card",
            "own card",
            "own card",
        ],
    );
}

#[test]
fn a_trait_can_be_there_for_several_type_arguments() {
    assert_lines(
        r##"
import std.io;
import std.vec;
import std.string;
trait Convert[T, U] { fn convert(self: T) -> U; fn both(self: T) -> (U, U) { (self.convert(), self.convert()) } }
trait ToInt[T]: Convert[T, Int];
trait ToText[T]: Convert[T, String];
struct Mile { n: Int }
impl Convert[Mile, Int] { fn convert(self: Mile) -> Int { self.n * 1609 } }
impl Convert[Mile, String] { fn convert(self: Self) -> String { f"{self.n} mi" } }
impl ToInt[Mile];
impl ToText[Mile];
trait Size[T] { fn size(self: T) -> Int; fn bump(&mut self) -> (); }
impl Size[Vec[Int]] { fn size(self: Vec[Int]) -> Int { self[0] } fn bump(&mut self) -> () { self[0] = 9; } }
impl Size[Vec[String]] { fn size(self: Vec[String]) -> Int { self[0].len() } fn bump(&mut self) -> () { self[0] = "long"; } }
trait Close[T] { fn drop(self: T) -> Int; }
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Res { n: Int }
impl Close[Res] { fn drop(self: Res) -> Int { self.n } }
impl Drop[Res] { fn drop(self: Res) -> () effects { io } capabilities { io } { println_str(f"end {self.n}"); } }
trait Next[T] { fn next(self: T) -> Int; }
fn int_of[T: ToInt](x: T) -> Int { x.convert() }
fn text_of[T: ToText](x: T) -> String { let (a, b) = x.both(); f"{a} {b}" }
fn size_of[T: Size](x: T) -> Int { x.size() }
fn closed[T: Close](x: T) -> Int { x.drop() }
fn main() -> Int effects { io } capabilities { io } {
    println_int(int_of(Mile { n: 1 })); println_str(text_of(Mile { n: 2 }));
    let a: Vec[Int] = [3]; let mut b: Vec[String] = ["ab"];
    println_int(a.size() + b.size()); println_int(size_of(a) + size_of(b));
    b.bump(); println_int(b.size());
    println_int(closed(Res { n: 5 }));
    0
}
"##,
        &["1609", "2 mi 2 mi", "5", "5", "4", "5", "end 5"],
    );
}

#[test]
fn a_call_has_to_say_which_of_the_methods_it_means() {
    assert_errors(
        r##"
import std.vec;
trait Plain[T] { fn label(self: T) -> String; }
trait Fancy[T] { fn label(self: T) -> String; }
trait Convert[T, U] { fn convert(self: T) -> U; }
trait Size[T] { fn size(self: T) -> Int; }
struct Mile { n: Int }
impl Plain[Int] { fn label(self: Int) -> String { "p" } }
impl Fancy[Int] { fn label(self: Int) -> String { "f" } }
impl Convert[Mile, Int] { fn convert(self: Mile) -> Int { 1 } }
impl Convert[Mile, String] { fn convert(self: Mile) -> String { "m" } }
impl Size[Vec[Int]] { fn size(self: Vec[Int]) -> Int { 1 } }
impl Size[Vec[String]] { fn size(self: Vec[String]) -> Int { 2 } }
fn value() -> String { 1.label() }
fn path() -> String { Int::label(1) }
fn several() -> Int { Mile { n: 1 }.convert() }
fn of_vec(x: Vec[Int]) -> Int { Vec::size(x) }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E2104",
                "1.label()",
                "it comes from trait 'traits.main.Fancy' and trait",
            ),
            ("E2104", "Int::label", "it comes from trait"),
            (
                "E2104",
                "Mile { n: 1 }.convert",
                "is implemented with several type arguments",
            ),
            (
                "E2104",
                "Vec::size",
                "is implemented for several types with this name",
            ),
        ],
    );
}

#[test]
fn one_method_twice_stays_an_error() {
    assert_errors(
        r##"
trait Plain[T] { fn label(self: T) -> Int; }
struct Card { n: Int }
impl Card { fn a(self) -> Int { 1 } }
impl Card { fn a(self) -> Int { 2 } }
impl Plain[Card] { fn label(self: Card) -> Int { 1 } fn label(self: Self) -> Int { 2 } }
impl Plain[Card] { fn label(self: Card) -> Int { 3 } }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1100",
                "fn a(self) -> Int { 2 }",
                "duplicate symbol 'Card::a'",
            ),
            (
                "E1100",
                "fn label(self: Self)",
                "duplicate symbol 'Card::label'",
            ),
            (
                "E1108",
                "fn label(self: Self)",
                "duplicate method 'Plain.label'",
            ),
            (
                "E1105",
                "impl Plain[Card] { fn label(self: Card) -> Int { 3 }",
                "conflicting impl",
            ),
        ],
    );
}

/// `Job::run` may read a file. `Fixed` does not, and `Loud` only prints.
const JOBS: &str = r#"
import std.io;

trait Job[T] {
    fn run(self: T) -> Int effects { fs, io } capabilities { fs, io };
    fn twice(self: T) -> Int effects { fs, io } capabilities { fs, io } { self.run() * 2 }
}
trait Task { fn go(self) -> Int effects { fs, io } capabilities { fs, io }; }
struct Fixed { n: Int }
struct Loud { n: Int }
impl Job[Fixed] { fn run(self: Fixed) -> Int { self.n } }
impl Job[Loud] { fn run(self: Loud) -> Int effects { io } capabilities { io } { println_int(self.n); self.n } }
impl Task[Fixed] { fn go(self) -> Int { self.n + 1 } }
"#;

#[test]
fn an_impl_may_have_fewer_effects_than_its_trait() {
    // A call that knows the type needs only the effects of its method.
    let main = r#"
fn silent() -> Int { Fixed { n: 1 }.run() + Fixed::run(Fixed { n: 2 }) }
fn as_value() -> Int { let run: Fn(Fixed) -> Int = Fixed::run; run(Fixed { n: 3 }) }
fn loud() -> Int effects { io } capabilities { io } { Loud { n: 4 }.run() }
fn any[J: Job](job: J) -> Int effects { fs, io } capabilities { fs, io } { job.run() }
fn dynamic(task: dyn Task) -> Int effects { fs, io } capabilities { fs, io } { task.go() }
fn main() -> Int effects { fs, io } capabilities { fs, io } {
    println_int(silent() + as_value() + loud());
    println_int(any(Fixed { n: 5 }) + any(Loud { n: 6 }) + dynamic(Fixed { n: 7 }));
    println_int(Fixed { n: 8 }.twice());
    0
}
"#;
    assert_lines(&format!("{JOBS}{main}"), &["4", "10", "6", "19", "16"]);
}

#[test]
fn a_call_that_knows_only_the_trait_needs_its_effects() {
    let main = r#"
fn any[J: Job](job: J) -> Int { job.run() }
fn dynamic(task: dyn Task) -> Int { task.go() }
fn inherited() -> Int { Fixed { n: 1 }.twice() }
fn main() -> Int { any(Fixed { n: 1 }) + dynamic(Fixed { n: 1 }) + inherited() }
"#;
    let mut found: Vec<_> = (diagnostics(&format!("{JOBS}{main}")).iter())
        .filter(|it| it.message.starts_with("calling "))
        .map(|it| format!("{} {}", it.code, it.message))
        .collect();
    found.sort();
    let expected = [
        "E2001 calling 'Fixed::twice' requires undeclared effects: fs, io",
        "E2001 calling 'Job::run' requires undeclared effects: fs, io",
        "E2001 calling 'dyn Task.go' requires undeclared effects: fs, io",
    ];
    assert_eq!(found, expected);
}

#[test]
fn an_impl_with_more_effects_than_its_trait_is_an_error() {
    let source = r#"
effect ledger;
trait Job[T] { fn run(self: T) -> Int effects { io }; }
trait Pure[T] { fn get(self: T) -> Int; }
struct A { n: Int }
impl Job[A] { fn run(self: A) -> Int effects { io, net, ledger } { self.n } }
impl Pure[A] { fn get(self: A) -> Int effects { panic } { self.n } }
fn main() -> Int { 0 }
"#;
    let job = "method 'Job.run' does not match trait signature: it has effects that the trait does not declare: ledger, net";
    let pure = "method 'Pure.get' does not match trait signature: it has effects that the trait does not declare: panic";
    assert_errors(
        source,
        &[
            ("E1108", "fn run(self: A)", job),
            ("E1108", "fn get(self: A)", pure),
        ],
    );
    let help = &diagnostics(source)[0].help;
    assert_eq!(
        help[..],
        ["declare `ledger, net` in the method of the trait too, or do without it here"]
    );
}
