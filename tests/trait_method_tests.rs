//! The methods of traits: calls through a bound, signatures in an `impl`, and names.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use aicore::diagnostics::Diagnostic;
use aicore::driver::{run_frontend, run_on_compiler_stack};
use tempfile::{tempdir, TempDir};

/// A project with the modules `files`, such as `("a.one", source)`. The entry is
/// the module `main`. The `module` lines are added.
fn project(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"traits\"\nmain = \"src/main.aic\"\n";
    std::fs::write(dir.path().join("aic.toml"), manifest).expect("write aic.toml");
    let source_dir = dir.path().join("src");
    for (module, source) in files {
        let file = source_dir.join(format!("{}.aic", module.replace('.', "/")));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
        let name = match *module {
            "main" => "traits.main",
            module => module,
        };
        std::fs::write(file, format!("module {name};\n{source}")).expect("write source");
    }
    let entry = source_dir.join("main.aic");
    (dir, entry)
}

fn aic(args: &[&str], path: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_aic"))
        .args(args)
        .arg(path)
        .env("AIC_LEAK_TRACE", "1")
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
