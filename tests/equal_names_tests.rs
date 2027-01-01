//! Which function a call runs when several modules have one with its name.
//!
//! The checker decides it, and code generation does not search by name. Two
//! traits can both have a method `show`, and each module can have its own `odd`.

use std::path::PathBuf;
use std::process::Command;

use liyana::diagnostics::Diagnostic;
use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

/// A project with the modules `files`, such as `("a.one", source)`. The entry is
/// the module `main`. The `module` lines are added.
fn project(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"equal_names\"\nmain = \"src/main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), manifest).expect("write liyana.toml");
    let source_dir = dir.path().join("src");
    for (module, source) in files {
        let file = source_dir.join(format!("{}.liy", module.replace('.', "/")));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
        let name = match *module {
            "main" => "equal_names.main",
            module => module,
        };
        std::fs::write(file, format!("module {name};\n{source}")).expect("write source");
    }
    let entry = source_dir.join("main.liy");
    (dir, entry)
}

fn assert_lines(files: &[(&str, &str)], expected: &[&str]) {
    let (_dir, entry) = project(files);
    let output = Command::new(support::liyana())
        .args(["run", "--check-leaks"])
        .arg(&entry)
        .env("LIYANA_LEAK_TRACE", "1")
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

fn diagnostics(files: &[(&str, &str)]) -> Vec<Diagnostic> {
    let (_dir, entry) = project(files);
    let front = run_on_compiler_stack("equal names", move || run_frontend(&entry));
    let front = front.expect("start the checker").expect("run the checker");
    front.diagnostics
}

#[test]
fn a_recursive_tail_call_stays_in_its_module() {
    // The jump to a function that calls the caller back went to the first
    // function with the name.
    assert_lines(
        &[
            (
                "a.two",
                "pub fn odd(n: Int) -> Int { 77 }\npub fn last(n: Int) -> Int { odd(n) }\n",
            ),
            (
                "b.one",
                r#"
pub fn even(n: Int) -> Int { if n == 0 { 1 } else { odd(n - 1) } }
pub fn odd(n: Int) -> Int { if n == 0 { 0 } else { even(n - 1) } }
"#,
            ),
            (
                "main",
                r#"
import a.two;
import b.one;
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{b.one.even(1000000)} {b.one.odd(3)} {a.two.last(1)}");
    0
}
"#,
            ),
        ],
        &["1 1 77"],
    );
}

const POINT: (&str, &str) = ("m.pt", "pub struct P { pub v: Int }\n");

const SHOW_A: (&str, &str) = (
    "a.one",
    r#"
import m.pt;
pub trait ShowA[T] { fn show(self: T) -> Int; }
impl ShowA[Int] { fn show(self: Int) -> Int { self + 1 } }
impl ShowA[P] { fn show(self: P) -> Int { self.v + 1 } }
pub fn shown[T: ShowA](x: T) -> Int { x.show() }
"#,
);

const SHOW_B: (&str, &str) = (
    "b.two",
    r#"
import m.pt;
pub trait ShowB[T] { fn show(self: T) -> Int; }
impl ShowB[Int] { fn show(self: Int) -> Int { self + 1000 } }
impl ShowB[P] { fn show(self: P) -> Int { self.v + 1000 } }
pub fn shown[T: ShowB](x: T) -> Int { x.show() }
pub fn direct(p: P) -> Int { p.show() }
"#,
);

#[test]
fn a_call_through_a_bound_runs_the_method_of_its_trait() {
    assert_lines(
        &[
            POINT,
            SHOW_A,
            SHOW_B,
            (
                "main",
                r#"
import a.one;
import b.two;
import m.pt;
import std.io;

struct Holder[T] { x: T }
struct Count { n: Int }
impl Count {
    fn one[T: ShowA](self: Count, x: T) -> Int { x.show() + self.n }
    fn two[T: ShowB](self: Count, x: T) -> Int { x.show() + self.n }
}
fn outer_one[X: ShowA](x: X) -> Int { a.one.shown(x) + x.show() }
fn outer_two[X: ShowB](x: X) -> Int { b.two.shown(x) + x.show() }
fn behind_one[T: ShowA](x: Ref[T]) -> Int { x.show() }
fn behind_two[T: ShowB](x: Ref[T]) -> Int { x.show() }
fn field_one[T: ShowA](h: Holder[T]) -> Int { h.x.show() }
fn field_two[T: ShowB](h: Holder[T]) -> Int { h.x.show() }
fn in_closure[T: ShowB](x: T) -> Int { let f = |n: Int| -> Int { x.show() + n }; f(0) }
fn in_contract[T: ShowB](x: T) -> Int requires x.show() > 500 ensures result == x.show() { x.show() }
fn again[T: ShowB](x: T, n: Int) -> Int { if n == 0 { x.show() } else { again(x, n - 1) } }

fn main() -> Int effects { io } capabilities { io } {
    let p = P { v: 1 };
    println_str(f"{a.one.shown(1)} {b.two.shown(1)} {a.one.shown(p)} {b.two.shown(p)} {b.two.direct(p)}");
    println_str(f"{outer_one(1)} {outer_two(1)} {behind_one(&p)} {behind_two(&p)}");
    println_str(f"{field_one(Holder { x: p })} {field_two(Holder { x: p })}");
    println_str(f"{in_closure(p)} {in_contract(p)} {again(p, 3)}");
    let count = Count { n: 1 };
    println_str(f"{count.one(p)} {count.two(p)}");
    0
}
"#,
            ),
        ],
        &[
            "2 1001 2 1001 1001",
            "4 2002 2 1001",
            "2 1001",
            "1001 1001 1001",
            "3 1002",
        ],
    );
}

#[test]
fn methods_with_one_name_can_differ_in_every_way() {
    // The result, the type parameters, `&mut self`, `async`, and what happens to
    // the receiver: one method reads it, the other gives it away.
    let first = r#"
import m.kinds;
import std.string;
pub trait NameA[T] { fn name(self: T) -> Int; }
impl NameA[Int] { fn name(self: Int) -> Int { 5 } }
pub trait ConvA[T] { fn conv[U](self: T, u: U) -> Int; }
impl ConvA[Int] { fn conv[U](self: Int, u: U) -> Int { self + 1 } }
pub trait BumpA[T] { fn bump(&mut self) -> Int; }
impl BumpA[Q] { fn bump(&mut self) -> Int { self.n = self.n + 1; self.n } }
pub trait KeepA[T] { fn keep(self: T) -> Int; }
impl KeepA[H] { fn keep(self: H) -> Int { self.t.len() } }
pub trait LoadA[T] { async fn load(self: T) -> Int; }
impl LoadA[Int] { async fn load(self: Int) -> Int { self + 1 } }
"#;
    let second = r#"
import m.kinds;
pub trait NameB[T] { fn name(self: T) -> String; }
impl NameB[Int] { fn name(self: Int) -> String { "five" } }
pub trait ConvB[T] { fn conv[U](self: T, u: U) -> Int; }
impl ConvB[Int] { fn conv[U](self: Int, u: U) -> Int { self + 1000 } }
pub trait BumpB[T] { fn bump(&mut self) -> Int; }
impl BumpB[Q] { fn bump(&mut self) -> Int { self.n = self.n + 100; self.n } }
pub trait KeepB[T] { fn keep(self: T) -> Int; }
fn renamed(h: H) -> H { H { t: h.t } }
impl KeepB[H] { fn keep(self: H) -> Int { let h = renamed(self); 9 } }
pub trait LoadB[T] { async fn load(self: T) -> Int; }
impl LoadB[Int] { async fn load(self: Int) -> Int { self + 1000 } }
"#;
    assert_lines(
        &[
            (
                "m.kinds",
                "pub struct Q { pub n: Int }\npub struct H { pub t: String }\n",
            ),
            ("a.first", first),
            ("b.second", second),
            (
                "main",
                r#"
import a.first;
import b.second;
import m.kinds;
import std.io;

fn name_a[T: NameA](x: T) -> Int { x.name() }
fn name_b[T: NameB](x: T) -> String { x.name() }
fn conv_a[T: ConvA](x: T, s: String) -> Int { x.conv(s) }
fn conv_b[T: ConvB](x: T, s: String) -> Int { x.conv(s) }
fn bump_a[T: BumpA](x: T) -> Int { let mut y = x; y.bump(); y.bump() }
fn bump_b[T: BumpB](x: T) -> Int { let mut y = x; y.bump(); y.bump() }
fn keep_a[T: KeepA](x: T) -> Int { x.keep() }
fn keep_b[T: KeepB](x: T) -> Int { x.keep() }
async fn load_a[T: LoadA](x: T) -> Int { await x.load() }
async fn load_b[T: LoadB](x: T) -> Int { await x.load() }

async fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{name_a(1)} {name_b(1)}");
    let text = "x";
    println_str(f"{conv_a(1, text)} {conv_b(1, text)}");
    println_str(f"{bump_a(Q { n: 0 })} {bump_b(Q { n: 0 })}");
    let name = f"a{text}";
    println_str(f"{keep_a(H { t: name })} {keep_b(H { t: name })}");
    println_str(f"{await load_a(1)} {await load_b(1)}");
    0
}
"#,
            ),
        ],
        &["5 five", "2 1001", "2 200", "2 9", "2 1001"],
    );
}

#[test]
fn a_call_that_two_traits_can_answer_is_an_error() {
    let found = diagnostics(&[
        POINT,
        SHOW_A,
        SHOW_B,
        (
            "c.same",
            r#"
import m.pt;
pub trait Same[T] { fn eq(self: T, other: T) -> Bool; }
impl Same[P] { fn eq(self: P, other: P) -> Bool { true } }
"#,
        ),
        (
            "main",
            r#"
import a.one;
import b.two;
import c.same;
import m.pt;
import std.traits;

fn on_a_value(p: P) -> Int { p.show() }
fn by_path(p: P) -> Int { P::show(p) }
fn as_a_value(p: P) -> Int { let f: Fn(P) -> Int = P::show; f(p) }
fn next_to_std(p: P, q: P) -> Bool { p.eq(q) }
fn two_bounds[T: ShowA + ShowB](x: T) -> Int { x.show() }
fn one_bound_twice[T: ShowA + ShowA](x: T) -> Int { x.show() }

fn main() -> Int { 0 }
"#,
        ),
    ]);
    let errors: Vec<_> = found.iter().filter(|it| it.is_error()).collect();
    let messages: Vec<_> = errors.iter().map(|it| it.message.as_str()).collect();
    let of_point =
        "ambiguous method 'show' of 'P': it comes from trait 'a.one.ShowA' and trait 'b.two.ShowB'";
    assert_eq!(
        messages,
        [
            of_point,
            of_point,
            of_point,
            "ambiguous method 'eq' of 'P': it comes from trait 'c.same.Same' and trait 'std.traits.Eq'",
            "ambiguous method 'show' of 'T': the bounds 'ShowA' and 'ShowB' declare it",
        ]
    );
    assert!(errors.iter().all(|it| it.code == "E2104"), "{errors:#?}");
    let help = "a bound says which trait to use: call `value.show(..)` in a function such as `fn show_of[T: ShowA](value: T)`";
    assert!(errors[0].help.iter().any(|it| it.starts_with(help)));
    let help = "pass the value to a function with one of the bounds, such as `fn show_of[T: ShowA](value: T)`";
    assert!(errors[4].help.iter().any(|it| it.starts_with(help)));
}

#[test]
fn a_direct_call_takes_an_inherent_method_or_the_only_visible_trait() {
    assert_lines(
        &[
            (
                "m.pt",
                r#"
pub struct P { pub v: Int }
pub struct Own { pub v: Int }
impl Own { pub fn show(self: Own) -> Int { 7 } }
"#,
            ),
            SHOW_A,
            SHOW_B,
            (
                "c.own",
                r#"
import a.one;
import b.two;
import m.pt;
impl ShowA[Own] { fn show(self: Own) -> Int { self.v + 1 } }
pub fn both(x: Own) -> Int { x.show() * 10 + a.one.shown(x) }
"#,
            ),
            (
                "c.sees_a",
                r#"
import a.one;
import m.pt;
pub fn direct(p: P) -> Int { p.show() }
pub fn by_path(p: P) -> Int { P::show(p) }
pub fn as_a_value(p: P) -> Int { let f: Fn(P) -> Int = P::show; f(p) }
"#,
            ),
            (
                "c.hidden",
                r#"
import m.pt;
trait Hidden[T] { fn show(self: T) -> Int; }
impl Hidden[P] { fn show(self: P) -> Int { 30 } }
pub fn direct(p: P) -> Int { p.show() }
"#,
            ),
            (
                "c.total",
                "pub trait Total[T] { fn total(self: T) -> Int; }\n",
            ),
            (
                "c.ints",
                r#"
import c.total;
import std.vec;
impl Total[Vec[Int]] { fn total(self: Vec[Int]) -> Int { self[0] } }
"#,
            ),
            (
                "c.texts",
                r#"
import c.total;
import std.vec;
impl Total[Vec[String]] { fn total(self: Vec[String]) -> Int { 500 } }
"#,
            ),
            (
                "main",
                r#"
import b.two;
import c.hidden;
import c.ints;
import c.own;
import c.sees_a;
import c.texts;
import c.total;
import m.pt;
import std.io;
import std.vec;

fn of[T: Total](x: T) -> Int { x.total() }

fn main() -> Int effects { io } capabilities { io } {
    let p = P { v: 1 };
    println_str(f"{c.own.both(Own { v: 1 })}");
    println_str(f"{p.show()} {c.hidden.direct(p)}");
    println_str(f"{c.sees_a.direct(p)} {c.sees_a.by_path(p)} {c.sees_a.as_a_value(p)}");
    let ints = [3, 4];
    let texts = ["a"];
    println_str(f"{of(ints)} {of(texts)} {ints.total()} {texts.total()}");
    0
}
"#,
            ),
        ],
        &["72", "1001 30", "2 2 2", "3 500 3 500"],
    );
}

#[test]
fn a_loop_and_the_end_of_a_value_take_the_method_of_their_trait() {
    // A module that comes first has a trait with a method `iter`, `next` or
    // `drop` for the same type.
    assert_lines(
        &[
            (
                "m.kinds",
                r#"
import std.vec;
pub struct Tick { pub n: Int }
pub struct Bag { pub n: Int }
impl Bag { pub fn iter(self: Bag) -> Vec[Int] { [self.n, 5] } }
pub struct File { pub n: Int }
impl File { pub fn number(self: File) -> Int { self.n } }
"#,
            ),
            (
                "a.page",
                r#"
import m.kinds;
import std.io;
pub trait Page[T] { fn iter(self: T) -> Int; }
impl Page[Bag] { fn iter(self: Bag) -> Int { 9 } }
impl Page[Tick] { fn iter(self: Tick) -> Int { 9 } }
pub trait Turn[T] { fn next(self: T) -> Int; }
impl Turn[Tick] { fn next(self: Tick) -> Int { 9 } }
pub trait Bin[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
impl Bin[File] {
    fn drop(self: File) -> () effects { io } capabilities { io } { println_str("bin"); }
}
"#,
            ),
            (
                "b.real",
                r#"
import m.kinds;
import std.io;
import std.iterator;
impl Iterator[Tick] {
    type Item = Int;
    fn next(self: Tick) -> IterStep[Int, Tick] {
        let item = if self.n < 2 { Some(self.n) } else { None() };
        IterStep { item: item, iter: Tick { n: self.n + 1 } }
    }
}
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
impl Drop[File] {
    fn drop(self: File) -> () effects { io } capabilities { io } { println_str("drop"); }
}
pub fn use_file() -> () effects { io } capabilities { io } {
    let file = File { n: 1 };
    println_str(f"file {file.number()}");
}
"#,
            ),
            (
                "main",
                r#"
import a.page;
import b.real;
import m.kinds;
import std.io;
import std.iterator;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let bag = Bag { n: 2 };
    for x in bag { println_str(f"bag {x}"); };
    let tick = Tick { n: 0 };
    for x in tick { println_str(f"tick {x}"); };
    b.real.use_file();
    0
}
"#,
            ),
        ],
        &["bag 2", "bag 5", "tick 0", "tick 1", "file 1", "drop"],
    );
}

#[test]
fn trait_objects_and_core_traits_keep_their_own_methods() {
    assert_lines(
        &[
            POINT,
            (
                "a.first",
                "import m.pt;\npub trait First { fn show(self: Self) -> Int; }\nimpl First[P] { fn show(self: P) -> Int { self.v + 10 } }\n",
            ),
            (
                "b.second",
                "import m.pt;\npub trait Second { fn show(self: Self) -> Int; }\nimpl Second[P] { fn show(self: P) -> Int { self.v + 20 } }\n",
            ),
            (
                "c.same",
                r#"
import m.pt;
pub trait Same[T] { fn eq(self: T, other: T) -> Bool; }
impl Same[P] { fn eq(self: P, other: P) -> Bool { true } }
impl Same[Int] { fn eq(self: Int, other: Int) -> Bool { true } }
"#,
            ),
            (
                "main",
                r#"
import a.first;
import b.second;
import c.same;
import m.pt;
import std.io;
import std.traits;

fn equal[T: Eq](a: T, b: T) -> Bool { a.eq(b) }
fn same[T: Same](a: T, b: T) -> Bool { a.eq(b) }

fn main() -> Int effects { io } capabilities { io } {
    let p = P { v: 1 };
    let q = P { v: 2 };
    let first: dyn First = p;
    let second: dyn Second = p;
    println_str(f"{first.show()} {second.show()}");
    println_str(f"{p == q} {equal(p, q)} {same(p, q)} {equal(1, 2)} {same(1, 2)}");
    0
}
"#,
            ),
        ],
        &["11 21", "false false true false true"],
    );
}

/// A module with a trait `Show` and a type `Id`, whose methods add `more`.
fn show_module(more: &str) -> String {
    let source = r#"
import m.pt;
pub struct Id { pub n: Int }
pub fn id() -> Id { Id { n: 5 } }
pub trait Show[T] { fn show(self: T) -> Int; }
impl Show[P] { fn show(self: P) -> Int { self.v + MORE } }
impl Show[Id] { fn show(self: Id) -> Int { self.n + MORE } }
pub fn shown[T: Show](x: T) -> Int { x.show() }
pub trait Text { fn text(self: Self) -> Int; }
impl Text[P] { fn text(self: P) -> Int { self.v + MORE } }
"#;
    source.replace("MORE", more)
}

#[test]
fn traits_with_one_name_have_their_own_methods() {
    let (first, second) = (show_module("1"), show_module("1000"));
    assert_lines(
        &[
            POINT,
            ("a.util", &first),
            ("b.util", &second),
            (
                "main",
                r#"
import a.util;
import b.util;
import m.pt;
import std.io;

fn first[T: a.util.Show](x: T) -> Int { x.show() }
fn second[T: b.util.Show](x: T) -> Int { x.show() }

fn main() -> Int effects { io } capabilities { io } {
    let p = P { v: 1 };
    println_str(f"{a.util.shown(p)} {b.util.shown(p)} {first(p)} {second(p)}");
    println_str(f"{a.util.id().show()} {b.util.id().show()}");
    let one: dyn a.util.Text = p;
    let two: dyn b.util.Text = p;
    println_str(f"{one.text()} {two.text()}");
    0
}
"#,
            ),
        ],
        &["2 1001 2 1001", "6 1005", "2 1001"],
    );
    let found = diagnostics(&[
        POINT,
        ("a.util", &first),
        ("b.util", &second),
        (
            "main",
            r#"
import a.util;
import b.util;
import m.pt;
fn direct(p: P) -> Int { p.show() }
fn bounds[T: a.util.Show + b.util.Show](x: T) -> Int { x.show() }
fn main() -> Int { 0 }
"#,
        ),
    ]);
    let errors: Vec<_> = found.iter().filter(|it| it.is_error()).collect();
    let messages: Vec<_> = errors.iter().map(|it| it.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "ambiguous method 'show' of 'P': it comes from trait 'a.util.Show' and trait 'b.util.Show'",
            "ambiguous method 'show' of 'T': the bounds 'a.util.Show' and 'b.util.Show' declare it",
        ]
    );
    let help = "a bound says which trait to use: call `value.show(..)` in a function such as `fn show_of[T: a.util.Show](value: T)`";
    assert!(errors[0].help.iter().any(|it| it.starts_with(help)));
}

#[test]
fn a_trait_of_the_program_is_not_the_core_trait_with_its_name() {
    // A bound on the `Eq` of `std.traits` took the `Eq` of the other module.
    assert_lines(
        &[
            POINT,
            (
                "c.mine",
                r#"
import m.pt;
pub trait Eq[T] { fn eq(self: T, other: T) -> Bool; }
impl Eq[P] { fn eq(self: P, other: P) -> Bool { true } }
pub fn equal[T: Eq](a: T, b: T) -> Bool { a.eq(b) }
pub fn direct(a: P, b: P) -> Bool { a.eq(b) }
"#,
            ),
            (
                "c.real",
                r#"
import m.pt;
import std.traits;
pub fn equal[T: Eq](a: T, b: T) -> Bool { a.eq(b) }
pub fn direct(a: P, b: P) -> Bool { a.eq(b) }
"#,
            ),
            (
                "main",
                r#"
import c.mine;
import c.real;
import m.pt;
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    let p = P { v: 1 };
    let q = P { v: 2 };
    println_str(f"{c.mine.equal(p, q)} {c.mine.direct(p, q)}");
    println_str(f"{p == q} {c.real.equal(p, q)} {c.real.direct(p, q)}");
    0
}
"#,
            ),
        ],
        &["true true", "false false false"],
    );
}

#[test]
fn the_main_of_the_entry_file_starts_the_program() {
    // The first `main` started it, and that is the one of an import.
    let imported = r#"
import std.io;
pub fn main() -> Bool effects { io } capabilities { io } {
    println_str("imported");
    true
}
"#;
    let calls_it = r#"
import a.tool;
import std.io;
fn main() -> Int effects { io } capabilities { io } {
    println_str("entry");
    if a.tool.main() { 0 } else { 1 }
}
"#;
    assert_lines(
        &[("a.tool", imported), ("main", calls_it)],
        &["entry", "imported"],
    );
    let does_not = r#"
import a.tool;
import std.io;
async fn main() -> Int effects { io } capabilities { io } {
    println_str("entry");
    0
}
"#;
    assert_lines(&[("a.tool", imported), ("main", does_not)], &["entry"]);
}

#[test]
fn the_syntax_for_lists_works_beside_other_things_with_the_name_vec() {
    // `v[i]`, `[1, 2]`, `v[1..]` and `v.len()` are calls of functions in `std`. A local with
    // the name `vec` hid the module, and the checker did not come to an end. With two modules
    // of this name, the calls were ambiguous.
    assert_lines(
        &[
            ("a.vec", "pub fn twice(n: Int) -> Int { n * 2 }\n"),
            (
                "main",
                r#"
import a.vec;
import std.bytes;
import std.io;
import std.map;
import std.range;
import std.string;
import std.vec;

struct Shelf { vec: Vec[Int] }

fn of_params(vec: Vec[Int], string: String) -> Int { vec[0] + vec.len() + string.len() }

fn main() -> Int effects { io, panic } capabilities { io } {
    println_int(a.vec.twice(4));
    let std = 1;
    let vec = [1, 2, 3];
    let more = [vec[0], vec[1] + std, 7];
    println_int(vec.len() + more[2] + vec[1..].len());
    let map: Map[String, Int] = map.new_map();
    let map = map.insert("a", 5);
    println_int(map["a"] + map.size());
    let string = "abc";
    println_str(string[0..2]);
    let bytes = bytes.from_string(string);
    println_int(bytes[1] + bytes.byte_len());
    let add = |range: Int| -> Int { vec[range] + more.len() + std };
    println_int(add(1));
    for range in 0..vec.len() { println_int(vec[range] * 10); };
    println_int(of_params([4, 5], string));
    let shelf = Shelf { vec: vec };
    println_int(shelf.vec[2] + shelf.vec.len());
    0
}
"#,
            ),
        ],
        &["8", "12", "6", "ab", "101", "6", "10", "20", "30", "9", "6"],
    );
}

#[test]
fn a_message_about_a_contract_has_the_short_name_of_a_method() {
    // `items.len()` stands for a call with the full path of its module.
    let found = diagnostics(&[(
        "main",
        r#"
import std.vec;
fn down(items: Vec[Int]) -> Int decreases items.len() { down(items) }
fn main() -> Int { down([1]) }
"#,
    )]);
    let error = found.iter().find(|it| it.is_error()).expect("an error");
    let message = &error.message;
    assert!(message.contains("`vec.vec_len(items)`"), "{message}");
    assert!(!message.contains("std.vec"), "{message}");
}

#[test]
fn functions_with_one_name_infer_their_own_signatures() {
    // The types that the checker found for `_` belonged to the name. So the call in `b.two`
    // needed an `Int`, and the use of a parameter in its own function did not count.
    assert_lines(
        &[
            (
                "a.one",
                r#"
fn next(p: _) -> _ { p + 1 }
fn shown(p: _) -> Int { let s = f"{p}"; p + 1 }
pub fn go() -> Int { next(2) + shown(3) }
"#,
            ),
            (
                "b.two",
                r#"
import std.string;
fn next(p: _) -> _ { f"<{p}>" }
fn shown(p: _) -> Int { let s = f"{p}"; len(p) }
pub fn go() -> String { f"{next("x")} {shown("abc")}" }
"#,
            ),
            (
                "main",
                r#"
import a.one;
import b.two;
import std.io;

fn next(p: _) -> _ { !p }

fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{a.one.go()} {b.two.go()} {next(true)}");
    0
}
"#,
            ),
        ],
        &["7 <x> 3 false"],
    );
}
