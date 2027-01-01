//! Supertraits: `trait Solid[T]: Shape { .. }`.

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
    let manifest = "[package]\nname = \"supertraits\"\nmain = \"src/main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), manifest).expect("write liyana.toml");
    let source_dir = dir.path().join("src");
    for (module, source) in files {
        let file = source_dir.join(format!("{}.liy", module.replace('.', "/")));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
        let name = match *module {
            "main" => "supertraits.main",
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
    let front = run_on_compiler_stack("supertraits", move || run_frontend(&entry));
    let front = front.expect("start the checker").expect("run the checker");
    front.diagnostics
}

/// Checks that `source` has exactly these errors. Each has a code, the text of the
/// source at its first span, and a part of its message. They are in the order of the
/// source, and then of their codes.
fn assert_errors(source: &str, expected: &[(&str, &str, &str)]) {
    let text = format!("module supertraits.main;\n{source}");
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
fn a_bound_gives_the_methods_of_all_supertraits() {
    assert_lines(
        r##"
import std.io;

trait Named[T] { fn name(self: T) -> String; }
trait Shape[T]: Named { fn area(self: T) -> Int; }
trait Convert[T, U] { fn convert(self: T) -> U; }
trait Solid[T]: Shape + Convert[T, Int] {
    fn height(self: T) -> Int;
    fn volume(self: T) -> Int { self.area() * self.height() }
    fn text(self: T) -> String { f"{self.name()} {self.volume()} {self.convert()}" }
}
trait Heavy[T]: Solid { fn weight(self: T) -> Int { self.volume() * 2 } }

struct Crate { side: Int }
impl Named[Crate] { fn name(self: Crate) -> String { "crate" } }
impl Shape[Crate] { fn area(self: Crate) -> Int { self.side * self.side } }
impl Convert[Crate, Int] { fn convert(self: Crate) -> Int { self.side + 100 } }
impl Solid[Crate] { fn height(self: Crate) -> Int { self.side } }
impl Heavy[Crate] {}

fn area_of[T: Shape](x: T) -> Int { x.area() }
fn describe[T: Solid](x: T) -> String { f"{x.text()} {area_of(x)}" }
fn all[T: Heavy](x: T) -> String {
    let number: Int = x.convert();
    f"{describe(x)} {x.name()} {x.weight()} {number}"
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(all(Crate { side: 3 }));
    println_str(Crate { side: 2 }.text());
    0
}
"##,
        &["crate 27 103 9 crate 54 103", "crate 8 102"],
    );
}

#[test]
fn a_trait_that_two_paths_reach_counts_once() {
    assert_lines(
        r##"
import std.io;

trait Base[T] { fn id(self: T) -> Int; }
trait Left[T]: Base { fn left(self: T) -> Int { self.id() + 1 } }
trait Right[T]: Base { fn right(self: T) -> Int { self.id() + 2 } }
trait Both[T]: Left + Right { fn both(self: T) -> Int { self.left() * self.right() + self.id() } }

struct Item { n: Int }
impl Base[Item] { fn id(self: Item) -> Int { self.n } }
impl Left[Item] {}
impl Right[Item] {}
impl Both[Item] {}

fn one[T: Both](x: T) -> Int { x.id() + x.both() }
fn two[T: Left + Right](x: T) -> Int { x.id() + x.left() + x.right() }

fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{one(Item { n: 1 })} {two(Item { n: 1 })}");
    0
}
"##,
        &["8 6"],
    );
}

#[test]
fn a_method_hides_the_one_with_its_name_in_a_supertrait() {
    assert_lines(
        r##"
import std.io;

trait Shape { fn label(self: Self) -> String; fn area(self: Self) -> Int; }
trait Solid: Shape { fn label(self: Self) -> String { f"solid {self.area()}" } }
trait Plain[T] { fn label(self: T) -> String; }
trait Fancy[T]: Plain { fn label(self: T) -> String { "fancy" } }

struct Cube { side: Int }
impl Shape[Cube] {
    fn label(self: Cube) -> String { "cube" }
    fn area(self: Cube) -> Int { self.side * self.side }
}
impl Solid[Cube] {}
impl Plain[Int] { fn label(self: Int) -> String { "plain" } }
impl Fancy[Int] {}

fn fancy[T: Fancy](x: T) -> String { x.label() }
fn plain[T: Plain](x: T) -> String { x.label() }

fn main() -> Int effects { io } capabilities { io } {
    let cube: dyn Solid = Cube { side: 2 };
    let shape: dyn Shape = cube;
    println_str(f"{cube.label()}, {shape.label()}");
    println_str(f"{fancy(1)}, {plain(1)}, {1.label()}");
    0
}
"##,
        &["solid 4, cube", "fancy, plain, fancy"],
    );
}

#[test]
fn a_dyn_value_has_the_methods_of_the_supertraits() {
    assert_lines(
        r##"
import std.io;
import std.string;
import std.vec;

trait Named { fn name(self: Self) -> String; }
trait Shape: Named { fn area(self: Self) -> Int; fn twice(self: Self) -> Int { self.area() * 2 } }
trait Convert[T, U] { fn convert(self: T) -> U; }
trait Solid: Shape + Convert[Self, Int] {
    fn volume(self: Self) -> Int;
    fn text(self: Self) -> String { f"{self.name()} {self.area()} {self.volume()}" }
}

struct Cube { side: Int, label: String }
impl Named[Cube] { fn name(self: Cube) -> String { self.label } }
impl Shape[Cube] { fn area(self: Cube) -> Int { self.side * self.side } }
impl Convert[Cube, Int] { fn convert(self: Cube) -> Int { self.side + 100 } }
impl Solid[Cube] { fn volume(self: Cube) -> Int { self.side * self.side * self.side } }

struct Holder { shape: dyn Shape, count: Int }

fn show(x: dyn Named) -> String { x.name() }
fn as_shape(x: dyn Solid) -> dyn Shape { x }
fn maybe(x: dyn Solid) -> Option[dyn Named] { Some(x) }
fn pick[T](a: T, b: T, first: Bool) -> T { if first { a } else { b } }

fn main() -> Int effects { io } capabilities { io } {
    let solid: dyn Solid = Cube { side: 3, label: "c".repeat(3) };
    println_str(f"{solid.text()} {solid.convert()} {solid.twice()} {show(solid)}");
    let shape = as_shape(solid);
    println_str(f"{shape.area()} {show(shape)}");
    let holder = Holder { shape: solid, count: 2 };
    println_int(holder.shape.area() * holder.count);
    println_str(match maybe(solid) { Some(x) => x.name(), None => "" });
    println_int(pick(shape, solid, false).twice());
    let mut shapes: Vec[dyn Shape] = [solid, Cube { side: 1, label: "one" }];
    shapes = vec.push(shapes, solid);
    for x in shapes { println_str(f"{x.name()} {x.area()}"); };
    let mut last: dyn Shape = Cube { side: 5, label: "five" };
    println_int(last.area());
    last = solid;
    println_int(last.area());
    0
}
"##,
        &[
            "ccc 9 27 103 18 ccc",
            "9 ccc",
            "18",
            "ccc",
            "18",
            "ccc 9",
            "one 1",
            "ccc 9",
            "25",
            "9",
        ],
    );
}

#[test]
fn a_converted_dyn_value_keeps_its_box() {
    assert_lines(
        r##"
import std.io;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
trait Named { fn name(self: Self) -> String; }
trait Resource: Named + Drop { fn size(self: Self) -> Int; }

struct Lock { label: String }
impl Drop[Lock] {
    fn drop(self: Lock) -> () effects { io } capabilities { io } { println_str(f"end of {self.label}"); }
}
impl Named[Lock] { fn name(self: Lock) -> String { self.label } }
impl Resource[Lock] { fn size(self: Lock) -> Int { 7 } }

fn show(x: dyn Named) -> () effects { io } capabilities { io } { println_str(x.name()); }
fn make(label: String) -> dyn Resource { Lock { label: label } }

fn main() -> Int effects { io } capabilities { io } {
    let one: dyn Resource = Lock { label: "one" };
    println_int(one.size());
    let named: dyn Named = one;
    show(named);
    show(make("two"));
    println_str("last line");
    0
}
"##,
        &["7", "one", "two", "end of two", "last line", "end of one"],
    );
}

#[test]
fn an_argument_has_one_owner_in_a_method_of_a_supertrait() {
    assert_lines(
        r##"
import std.io;
import std.string;
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Lease { name: String }
impl Drop[Lease] { fn drop(self: Lease) -> () effects { io } capabilities { io } { println_str(f"end {self.name}"); } }
trait Keeper { fn keep(self: Self, l: Lease, note: String) -> Int; }
trait Store: Keeper { fn id(self: Self) -> Int; }
struct A { n: Int }
struct B { n: Int }
struct Held { l: Lease, note: String }
fn size(h: Held) -> Int { h.note.len() }
impl Keeper[A] { fn keep(self: A, l: Lease, note: String) -> Int { l.name.len() + note.len() } }
impl Keeper[B] { fn keep(self: B, l: Lease, note: String) -> Int { size(Held { l: l, note: note }) } }
impl Store[A] { fn id(self: A) -> Int { self.n } }
impl Store[B] { fn id(self: B) -> Int { self.n } }
fn run(s: dyn Store, text: String) -> Int effects { io } capabilities { io } {
    let r = s.keep(Lease { name: text }, "x".repeat(s.id()));
    println_int(r);
    let k: dyn Keeper = s;
    k.keep(Lease { name: "k".repeat(2) }, text)
}
fn main() -> Int effects { io } capabilities { io } {
    println_int(run(A { n: 3 }, "aa".repeat(1)));
    println_int(run(B { n: 4 }, "bb".repeat(1)));
    0
}
"##,
        &["end aa", "5", "end kk", "4", "end bb", "4", "end kk", "2"],
    );
}

#[test]
fn core_traits_can_be_supertraits() {
    assert_lines(
        r##"
import std.io;
import std.map;
import std.traits;

trait Key[T]: Eq + Hash + Ord + Display + Debug + Clone { fn length(self: T) -> Int; }
trait Shown: Display + Debug + Hash { fn width(self: Self) -> Int; }

struct Id { n: Int }
impl Eq[Id] { fn eq(self: Id, other: Id) -> Bool { self.n == other.n } }
impl Hash[Id] { fn hash(self: Id) -> UInt64 { self.n.hash() } }
impl Display[Id] { fn display(self: Id) -> String { f"id {self.n}" } }
impl Debug[Id] { fn debug(self: Id) -> String { f"Id({self.n})" } }
impl Shown[Id] { fn width(self: Id) -> Int { 1 } }
impl Shown[Int] { fn width(self: Int) -> Int { 2 } }
impl Shown[String] { fn width(self: String) -> Int { 3 } }
impl Key[Int] { fn length(self: Int) -> Int { 4 } }
impl Key[String] { fn length(self: String) -> Int { 5 } }

fn larger[K: Key](a: K, b: K) -> K { if a < b { b } else { a } }
fn both[K: Key](a: K, b: K) -> String {
    let copy = a.clone();
    f"{a} {b.debug()} {copy == a} {a == b} {a.hash() == copy.hash()} {larger(a, b)} {a.length()}"
}
fn text(x: dyn Shown) -> String { f"{x.display()} {x.debug()} {x.width()}" }

fn main() -> Int effects { io } capabilities { io } {
    println_str(both(3, 4));
    println_str(both("a", "b"));
    let id: dyn Shown = Id { n: 6 };
    let third = text("s");
    println_str(f"{text(id)}, {text(8)}, {third}");
    let number: dyn Shown = 6;
    println_bool(id.hash() == number.hash());
    0
}
"##,
        &[
            "3 4 true false true 4 4",
            "a \"b\" true false true b 5",
            "id 6 Id(6) 1, 8 8 2, s \"s\" 3",
            "true",
        ],
    );
}

#[test]
fn a_supertrait_can_have_type_arguments() {
    let traits = r##"
import std.io;
trait Convert[T, U] { fn convert(self: T) -> U; }
trait Dual[T]: Convert[T, Int] + Convert[T, String] { fn id(self: T) -> Int; }
trait Pair[T, U]: Convert[T, U] { fn twice(self: T) -> (U, U) { (self.convert(), self.convert()) } }
struct Mile { n: Int }
struct Yard { n: Int }
impl Convert[Mile, Int] { fn convert(self: Mile) -> Int { self.n } }
impl Convert[Yard, String] { fn convert(self: Yard) -> String { f"{self.n} yd" } }
impl Pair[Mile, Int] {}
impl Pair[Yard, String] {}
trait Number[T]: Convert[T, Int];
impl Number[Mile];
fn number[T: Number](x: T) -> Int { x.convert() }
"##;
    assert_lines(
        &format!(
            "{traits}{}",
            r##"
fn main() -> Int effects { io } capabilities { io } {
    let texts = Yard { n: 5 }.twice();
    let mile = Mile { n: 6 };
    println_str(f"{texts.0} {texts.1} {mile.twice().1} {number(mile)}");
    0
}
"##
        ),
        &["5 yd 5 yd 6 6"],
    );
    assert_errors(
        &format!(
            "{traits}{}",
            "fn both[T: Dual](x: T) -> Int { x.convert() }\nfn main() -> Int { 0 }\n"
        ),
        &[(
            "E2104",
            "x.convert()",
            "the bounds 'Convert[T, Int]' and 'Convert[T, String]' declare it",
        )],
    );
}

#[test]
fn an_impl_needs_an_impl_of_each_supertrait() {
    assert_errors(
        r##"
trait Shape[T] { fn area(self: T) -> Int; }
trait Tag[T];
trait Convert[T, U] { fn convert(self: T) -> U; }
trait Solid[T]: Shape + Tag + Convert[T, Int] { fn volume(self: T) -> Int { self.area() } }
trait Heavy[T]: Solid {}
struct Cube { side: Int }
struct Wrap[T] { item: T }
impl Convert[Cube, String] { fn convert(self: Cube) -> String { "" } }
impl Solid[Cube] {}
impl Heavy[Int] {}
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1349",
                "impl Solid[Cube]",
                "'Cube' does not implement 'Convert[Cube, Int]'",
            ),
            (
                "E1349",
                "impl Solid[Cube]",
                "'Cube' does not implement 'Shape', a supertrait of 'Solid'",
            ),
            (
                "E1349",
                "impl Solid[Cube]",
                "'Cube' does not implement 'Tag'",
            ),
            (
                "E1349",
                "impl Heavy[Int]",
                "'Int' does not implement 'Solid'",
            ),
        ],
    );
    let help = |source: &str| {
        let mut found = diagnostics(source);
        let first = found.pop().expect("an error");
        assert_eq!(first.code, "E1349");
        first.help.join("\n")
    };
    let text = help("trait A[T] { fn a(self: T) -> Int; }\ntrait B[T]: A {}\nimpl B[Int] {}\nfn main() -> Int { 0 }\n");
    assert!(text.contains("add `impl A[Int] { .. }`"), "{text}");
    let text = help("trait A[T];\ntrait B[T]: A;\nimpl B[Int];\nfn main() -> Int { 0 }\n");
    assert!(text.contains("add `impl A[Int];`"), "{text}");
}

#[test]
fn wrong_supertraits_are_errors() {
    assert_errors(
        r##"
trait One[T]: Two {}
trait Two[T]: Three {}
trait Three[T]: One {}
trait Own[T]: Own {}
trait Shape[T] { fn area(self: T) -> Int; }
trait Twice[T]: Shape + Shape {}
trait Unknown[T]: Missing {}
trait Convert[T, U] { fn convert(self: T) -> U; }
trait Few[T]: Convert {}
trait Other[T]: Shape[Int] {}
trait Good[T]: Convert[T, Int] + Convert[T, Bool] {}
fn main() -> Int { 0 }
"##,
        &[
            ("E1350", "Two", "cycle"),
            ("E1350", "Own", "its own supertrait"),
            ("E1350", "Shape", "twice"),
            ("E1259", "Missing", "unknown supertrait 'Missing'"),
            ("E1350", "Convert", "type argument"),
            ("E1350", "Shape[Int]", "'Shape' is for 'Int'"),
        ],
    );
}

#[test]
fn a_list_of_supertraits_needs_names() {
    let first_code = |declaration: &str| {
        let found = diagnostics(&format!("{declaration}\nfn main() -> Int {{ 0 }}\n"));
        found.first().map(|it| it.code.clone()).unwrap_or_default()
    };
    assert_eq!(first_code("trait Solid[T]: {}"), "E1059");
    assert_eq!(
        first_code("trait Shape[T];\ntrait Solid[T]: Shape +;"),
        "E1059"
    );
    assert_eq!(
        first_code("trait Shape[T];\ntrait Solid[T]: Shape Shape;"),
        "E1054"
    );
    assert_eq!(first_code("trait Shape[T];\ntrait Solid[T]: Shape;"), "");
    assert_eq!(
        first_code("trait Shape[T];\ntrait Solid[T: Shape];\nimpl Solid[Int];"),
        "E1349"
    );
}

#[test]
fn a_trait_object_needs_object_safe_supertraits() {
    assert_errors(
        r##"
import std.traits;
import std.vec;
trait Shape { fn area(self: Self) -> Int; }
trait Solid: Shape { fn volume(self: Self) -> Int; }
trait Left { fn who(self: Self) -> Int; }
trait Right { fn who(self: Self) -> Int; }
trait Both: Left + Right { fn id(self: Self) -> Int; }
trait Same: Eq { fn id(self: Self) -> Int; }
fn up(x: dyn Solid) -> dyn Shape { x }
fn down(x: dyn Shape) -> dyn Solid { x }
fn all(x: Vec[dyn Solid]) -> Vec[dyn Shape] { x }
fn who(x: dyn Both) -> Int { x.who() }
fn same(x: dyn Same) -> Int { 0 }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1202",
                "{ x }",
                "returns 'dyn Solid', but body has type 'dyn Shape'",
            ),
            ("E1202", "{ x }", "returns 'Vec[dyn Shape]'"),
            (
                "E2104",
                "x.who()",
                "the supertraits 'Left' and 'Right' declare it",
            ),
            (
                "E1370",
                "x: dyn Same",
                "the supertrait method 'Eq.eq' is not object-safe",
            ),
        ],
    );
}

#[test]
fn marker_traits_and_drop_can_be_supertraits() {
    assert_errors(
        r##"
import std.fs;
trait Drop[T] { fn drop(self: T) -> (); }
trait Shared[T]: Send + Sync { fn id(self: T) -> Int; }
trait Lease[T]: Drop { fn end(self: T) -> () { self.drop() } }
struct Conn { id: Int }
impl Shared[Conn] { fn id(self: Conn) -> Int { self.id } }
impl Shared[FileHandle] { fn id(self: FileHandle) -> Int { 0 } }
impl Lease[Int] {}
fn send[T: Send](x: T) -> Int { 1 }
fn through[T: Shared](x: T) -> Int { send(x) }
fn main() -> Int { through(Conn { id: 1 }) }
"##,
        &[
            ("E1374", "self.drop()", "drop"),
            ("E1349", "impl Shared[FileHandle]", "'Send'"),
            ("E1349", "impl Shared[FileHandle]", "'Sync'"),
            (
                "E1349",
                "impl Lease[Int]",
                "'Int' does not implement 'Drop'",
            ),
        ],
    );
}

#[test]
fn supertraits_work_between_modules() {
    let shapes = r##"
import std.io;
trait Sealed[T] { fn secret(self: T) -> Int; }
pub trait Shape[T]: Sealed { fn area(self: T) -> Int { self.secret() * 2 } }
pub struct Cube { side: Int }
pub fn cube(side: Int) -> Cube { Cube { side: side } }
impl Sealed[Cube] { fn secret(self: Cube) -> Int { self.side } }
impl Shape[Cube] {}
"##;
    let main = r##"
import std.io;
import supertraits.shapes;
trait Solid[T]: shapes.Shape { fn volume(self: T) -> Int { self.area() * 10 } }
impl Solid[shapes.Cube] {}
fn all[T: Solid](x: T) -> Int { x.area() + x.volume() }
fn main() -> Int effects { io } capabilities { io } {
    println_int(all(shapes.cube(3)));
    0
}
"##;
    assert_lines_of(&[("main", main), ("supertraits.shapes", shapes)], &["66"]);
    let outside = r##"
import supertraits.shapes;
struct Mine { n: Int }
impl shapes.Shape[Mine] {}
trait Bad[T]: shapes.Sealed {}
fn main() -> Int { 0 }
"##;
    let (_dir, entry) = project(&[("main", outside), ("supertraits.shapes", shapes)]);
    let front = run_on_compiler_stack("supertraits", move || run_frontend(&entry));
    let front = front.expect("start the checker").expect("run the checker");
    let found: Vec<_> = (front.diagnostics.iter())
        .map(|it| (it.code.as_str(), it.help.join("\n")))
        .collect();
    let codes: Vec<_> = found.iter().map(|(code, _)| *code).collect();
    assert_eq!(codes, ["E1349", "E2102"], "{found:?}");
    assert!(found[0].1.contains("is private in module"), "{found:?}");
}

#[test]
fn generic_types_can_implement_a_trait_with_supertraits() {
    assert_lines(
        r##"
import std.io;
trait Sized[T] { fn size(self: T) -> Int; }
trait Stored[T]: Sized {
    fn count(self: T) -> Int;
    fn bytes(self: T) -> Int { self.size() * self.count() }
}
struct Pair[A] { first: A, second: A }
impl[A] Sized[Pair[A]] { fn size(self: Pair[A]) -> Int { 2 } }
impl[A] Stored[Pair[A]] { fn count(self: Pair[A]) -> Int { 8 } }
fn main() -> Int effects { io } capabilities { io } {
    println_int(Pair { first: "a", second: "b" }.bytes());
    0
}
"##,
        &["16"],
    );
}

#[test]
fn a_default_body_can_await_a_method_of_a_supertrait() {
    assert_lines(
        r##"
import std.io;
trait Source[T] { async fn load(self: T) -> Int; }
trait Cached[T]: Source { async fn twice(self: T) -> Int { let n = await self.load(); n * 2 } }
struct Disk { n: Int }
impl Source[Disk] { async fn load(self: Disk) -> Int { self.n } }
impl Cached[Disk] {}
async fn both[T: Cached](x: T) -> Int { (await x.load()) + (await x.twice()) }
async fn main() -> Int effects { io } capabilities { io } {
    println_int(await both(Disk { n: 7 }));
    0
}
"##,
        &["21"],
    );
}

#[test]
fn the_formatter_and_the_documentation_show_supertraits() {
    let source = "trait Shape[T] { fn area(self: T) -> Int; }\ntrait Convert[T, U] { fn convert(self: T) -> U; }\ntrait Solid[T] : Shape+Convert[ T,Int ] { fn volume(self: T) -> Int; }\ntrait Mark[T]:Shape;\nfn main() -> Int { 0 }\n";
    let (_dir, entry) = project(&[("main", source)]);
    let output = aic(&["fmt"], &entry);
    assert!(output.status.success(), "{output:?}");
    let text = std::fs::read_to_string(&entry).expect("read the source");
    for line in [
        "trait Solid[T]: Shape + Convert[T, Int] {",
        "trait Mark[T]: Shape;",
    ] {
        assert!(text.contains(line), "{text}");
    }
    assert!(aic(&["check"], &entry).status.success());
}

#[test]
fn an_impl_satisfies_the_bounds_of_the_trait() {
    assert_errors(
        r##"
trait Show[T] { fn show(self: T) -> Int; }
trait Pair[T, U: Show] { fn pair(self: T, other: U) -> Int; }
trait Own[T: Show] { fn own(self: T) -> Int; }
struct A { n: Int }
struct B { n: Int }
impl Show[A] { fn show(self: A) -> Int { 1 } }
impl Pair[A, A] { fn pair(self: A, other: A) -> Int { 1 } }
impl Pair[A, B] { fn pair(self: A, other: B) -> Int { 2 } }
impl Own[A] { fn own(self: A) -> Int { 1 } }
impl Own[B] { fn own(self: B) -> Int { 1 } }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1258",
                "impl Pair[A, B]",
                "type 'B' does not satisfy trait bound 'U: Show'",
            ),
            ("E1349", "impl Own[B]", "'B' does not implement 'Show'"),
        ],
    );
}

#[test]
fn paths_become_an_object_of_a_trait_or_its_supertrait() {
    assert_lines(
        r##"
import std.io;
import std.string;
import std.vec;
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
trait Named { fn name(self: Self) -> String; }
trait Shape: Named { fn area(self: Self) -> Int; }
struct Square { side: Int, label: String }
struct Lease { id: Int }
struct Tag { text: String }
impl Drop[Lease] { fn drop(self: Lease) -> () effects { io } capabilities { io } { println_str(f"end {self.id}"); } }
impl Named[Square] { fn name(self: Square) -> String { self.label } }
impl Named[Lease] { fn name(self: Lease) -> String { f"lease {self.id}" } }
impl Named[Tag] { fn name(self: Tag) -> String { self.text } }
impl Shape[Square] { fn area(self: Square) -> Int { self.side * self.side } }
impl Shape[Lease] { fn area(self: Lease) -> Int { self.id } }
struct Holder { shape: dyn Shape }
fn square(n: Int) -> Square { Square { side: n, label: "sq".repeat(n) } }
fn pick(n: Int, other: dyn Shape) -> dyn Shape {
    if n == 0 { square(3) } else if n == 1 { Lease { id: 7 } } else { other }
}
fn of_match(n: Int, other: dyn Shape) -> dyn Named {
    match n { 0 => square(2), 1 => Lease { id: 8 }, 2 => { let made = Tag { text: "t".repeat(3) }; made }, _ => other }
}
fn named(x: dyn Named) -> String { x.name() }
fn by_name(a: Square, b: Lease, c: Bool) -> String { named(if c { a } else { b }) }
fn early(c: Int, a: Square) -> dyn Named { let shape: dyn Named = if c == 0 { return Tag { text: "early" }; } else { if c == 1 { a } else { Lease { id: 9 } } }; shape }
fn main() -> Int effects { io } capabilities { io } {
    for n in 0..3 { let s = pick(n, square(1)); println_str(f"{s.name()} {s.area()}"); }
    for n in 0..4 { println_str(of_match(n, square(1)).name()); }
    println_str(by_name(square(2), Lease { id: 1 }, true));
    println_str(by_name(square(2), Lease { id: 2 }, false));
    for n in 0..3 { println_str(early(n, square(4)).name()); }
    let kept = square(5);
    for flag in [true, false] {
        let holder = Holder { shape: if flag { kept } else { Lease { id: 3 } } };
        println_int(holder.shape.area());
    }
    let list: Vec[dyn Named] = [if kept.side == 5 { kept } else { Tag { text: "no" } }, Tag { text: "yes" }];
    for item in list { println_str(item.name()); }
    println_str(kept.label);
    0
}
"##,
        &[
            "sqsqsq 9",
            "lease 7 7",
            "end 7",
            "sq 1",
            "sqsq",
            "lease 8",
            "end 8",
            "ttt",
            "sq",
            "sqsq",
            "end 1",
            "lease 2",
            "end 2",
            "early",
            "sqsqsqsq",
            "lease 9",
            "end 9",
            "25",
            "3",
            "end 3",
            "sqsqsqsqsq",
            "yes",
            "sqsqsqsqsq",
        ],
    );
}
