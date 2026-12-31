//! Constants and functions of a trait or an `impl` that a path names by a type:
//! `T::SIZE`, `Self::SIZE`, `Header::SIZE`, `Packet::SIZE::[Header]`, `T::zero()`.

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
    let manifest = "[package]\nname = \"items\"\nmain = \"src/main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), manifest).expect("write liyana.toml");
    let source_dir = dir.path().join("src");
    for (module, source) in files {
        let file = source_dir.join(format!("{}.liy", module.replace('.', "/")));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
        let name = match *module {
            "main" => "items.main",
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
    let front = run_on_compiler_stack("items", move || run_frontend(&entry));
    let front = front.expect("start the checker").expect("run the checker");
    front.diagnostics
}

/// Checks that `source` has exactly these errors. Each has a code, the text of the
/// source from its first span on, and a part of its message or its help. They are in
/// the order of the source, and then of their codes.
fn assert_errors(source: &str, expected: &[(&str, &str, &str)]) {
    let text = format!("module items.main;\n{source}");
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
fn a_constant_has_a_value_for_each_type() {
    assert_lines(
        r##"
import std.io;
import std.vec;
trait Packet[T] {
    const SIZE: Int;
    const LIMIT: Int = Self::SIZE * 8;
    const NAME: String = "packet";
    fn room(self: T, n: Int) -> Int { n * Self::SIZE }
}
struct Header { n: Int }
struct Stack[T] { items: Vec[T] }
impl Packet[Header] { const SIZE: Int = 12; const NAME: String = "header"; }
impl[T: Packet] Packet[Stack[T]] { const SIZE: Int = T::SIZE + Self::EXTRA; }
impl[T] Stack[T] { const EXTRA: Int = 100; const DOUBLE: Int = Self::EXTRA * 2; }
impl Header { const SIDES: Int = 4; const MORE: Int = Self::SIDES + Header::SIZE; }
type Head = Header;
fn size_of[T: Packet](x: T) -> Int { T::SIZE * 2 }
fn show[T: Packet]() -> String { f"{T::NAME} {T::SIZE} {T::LIMIT}" }
const TOTAL: Int = Header::SIZE * 3;
fn main() -> Int effects { io } capabilities { io } {
    println_int(Header::SIZE + Header::MORE + Head::SIDES);
    println_int(size_of(Header { n: 1 }));
    println_str(show::[Header]());
    println_str(show::[Stack[Header]]());
    println_int(Stack::SIZE::[Header] + Stack::DOUBLE::[Int]);
    println_int(Packet::SIZE::[Stack[Stack[Header]]]);
    println_int(Header { n: 2 }.room(3));
    println_int(TOTAL);
    0
}
"##,
        &[
            "32",
            "24",
            "header 12 96",
            "packet 112 896",
            "312",
            "212",
            "36",
            "36",
        ],
    );
}

#[test]
fn constants_have_every_type_and_place_of_a_module_constant() {
    assert_lines(
        r##"
import std.io;
import std.vec;
import std.traits;
trait Num[T] { const ZERO: T; const LOW: T; fn plus(self: T, o: T) -> T; }
impl Num[Int] { const ZERO: Int = 0; const LOW: Int = -9223372036854775808; fn plus(self: Int, o: Int) -> Int { self + o } }
impl Num[Int8] { const ZERO: Int8 = 0; const LOW: Int8 = -128; fn plus(self: Int8, o: Int8) -> Int8 { self + o } }
impl Num[Float32] { const ZERO: Float32 = 0.0; const LOW: Float32 = -1.5; fn plus(self: Float32, o: Float32) -> Float32 { self + o } }
fn sum[T: Num](items: Vec[T]) -> T { let mut total = T::ZERO; for item in items { total = total.plus(item); } total }
fn low[T: Num](x: T) -> T { T::LOW }
trait Info[T] {
    const NAME: String;
    const WIDE: Bool = false;
    const MARK: Char = 'x';
    const HUGE: UInt128 = 340282366920938463463374607431768211455;
    fn describe(self: T) -> String { f"{Self::NAME} {Self::WIDE} {Self::MARK}" }
}
struct A { n: Int = A::START, m: Int = A::START + 1, s: String = A::NAME }
impl A { const START: Int = 5; const DOUBLE: Int = A::START * 2; }
impl Info[A] { const NAME: String = "aaa"; }
const WHO: String = A::NAME;
const SMALL: Int8 = Num::LOW::[Int8];
fn twice(n: Int) -> Int requires n > A::START ensures result >= A::DOUBLE { n * 2 }
total fn either(x: Int) -> Int { if x > 0 { A::DOUBLE } else { A::START } }
fn main() -> Int effects { io } capabilities { io } {
    println_int(sum([1, 2, 3]));
    println_str(f"{sum([1i8, 2i8])} {low(1i8)} {low(1)} {low(1.0f32)} {sum([1.5f32])}");
    let a = A { };
    println_str(f"{a.n} {a.m} {a.s} {a.describe()}");
    println_str(f"{WHO} {SMALL} {A::HUGE}");
    println_int(twice(6) + either(1));
    let add = |x: Int| -> Int { x + A::DOUBLE };
    println_int(add(1));
    match 5 { n if n == A::START => println_str("start"), _ => println_str("other") }
    0
}
"##,
        &[
            "6",
            "3 -128 -9223372036854775808 -1.5 1.5",
            "5 6 aaa aaa false x",
            "aaa -128 340282366920938463463374607431768211455",
            "22",
            "11",
            "start",
        ],
    );
}

#[test]
fn supertraits_and_paths_of_traits_name_their_items() {
    assert_lines(
        r##"
import std.io;
trait Named[T] { const NAME: String = "base"; const ID: Int; fn id() -> Int { Self::ID } }
trait Sub[T]: Named {
    const WHO: String = Self::NAME;
    const TWICE: Int = Self::ID * 2;
    fn both(self: T) -> Int { Self::TWICE + Self::ID + Self::id() }
}
struct A { n: Int }
impl Named[A] { const ID: Int = 7; }
impl Sub[A];
fn all[T: Sub](x: T) -> String { f"{T::NAME} {T::ID} {T::WHO} {T::TWICE} {T::id()} {x.both()}" }
trait Left[T] { const V: Int; }
trait Right[T] { const V: Int; }
impl Left[A] { const V: Int = 1; }
impl Right[A] { const V: Int = 2; }
fn sides[T: Left + Right](x: T) -> Int { Left::V::[T] * 10 + Right::V::[T] }
trait Convert[A, B] { const K: Int; fn convert(a: A) -> B; }
impl Convert[A, Int] { const K: Int = 1; fn convert(a: A) -> Int { a.n } }
impl Convert[A, String] { const K: Int = 2; fn convert(a: A) -> String { f"s{a.n}" } }
struct Held[T] { v: T }
impl Held[Int] { const S: Int = 1; fn of() -> Int { Self::S } }
impl Held[Bool] { const S: Int = 2; fn of() -> Int { Self::S } }
type HeldInt = Held[Int];
type HeldBool = Held[Bool];
fn main() -> Int effects { io } capabilities { io } {
    println_str(all(A { n: 1 }));
    println_int(sides(A { n: 1 }));
    println_int(Convert::K::[A, Int] + Convert::K::[A, String] * 10);
    println_str(Convert::convert::[A, String](A { n: 4 }));
    println_int(HeldInt::S * 10 + HeldBool::of());
    0
}
"##,
        &["base 7 base 14 7 28", "12", "21", "s4", "12"],
    );
}

#[test]
fn a_type_parameter_has_the_functions_of_its_bounds() {
    assert_lines(
        r##"
import std.io;
import std.vec;
import std.traits;
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
trait Maker[T] {
    fn make(n: Int) -> T;
    fn log(n: Int) -> () effects { io } capabilities { io };
    fn list() -> Vec[T] { [Self::make(3), Self::make(4)] }
    fn first[U](a: U, b: U) -> U { a }
}
struct Plain { n: Int }
struct Lease { n: Int }
struct Pair[A, B] { a: A, b: B }
impl Drop[Lease] { fn drop(self: Lease) -> () effects { io } capabilities { io } { println_str(f"drop {self.n}"); } }
impl Maker[Plain] {
    fn make(n: Int) -> Plain { Plain { n: n } }
    fn log(n: Int) -> () effects { io } capabilities { io } { println_str(f"plain {n}"); }
}
impl Maker[Lease] {
    fn make(n: Int) -> Lease { Lease { n: n } }
    fn log(n: Int) -> () effects { io } capabilities { io } { println_str(f"lease {n}"); }
}
impl[A: Maker, B: Maker] Maker[Pair[A, B]] {
    fn make(n: Int) -> Pair[A, B] { Pair { a: A::make(n), b: B::make(n + 1) } }
    fn log(n: Int) -> () effects { io } capabilities { io } { A::log(n); B::log(n + 1); }
}
fn build[T: Maker](n: Int) -> T { T::make(n) }
fn lists[T: Maker]() -> Int effects { io } capabilities { io } {
    T::log(5);
    let count = |n: Int| -> Int { vec.vec_len(T::list()) + n };
    count(T::first::[Int](1, 9))
}
fn same[T: Eq](a: T, b: T) -> Bool { T::eq(a, b) }
fn main() -> Int effects { io } capabilities { io } {
    println_int(build::[Plain](7).n);
    println_int(lists::[Plain]());
    println_int(lists::[Lease]());
    let pair: Pair[Plain, Lease] = build(10);
    println_int(pair.a.n + pair.b.n);
    Maker::log::[Pair[Lease, Plain]](1);
    println_bool(same([1, 2], [1, 2]));
    0
}
"##,
        &[
            "7", "plain 5", "3", "lease 5", "drop 3", "drop 4", "3", "21", "lease 1", "plain 2",
            "true", "drop 11",
        ],
    );
}

#[test]
fn self_is_the_type_of_the_impl_block() {
    // A path with `Self` finds the functions of this block's type only.
    assert_lines(
        r##"
import std.io;
import std.vec;
trait Named[T] { const ID: Int; fn name() -> String; fn show(self: T) -> String; }
impl Named[Vec[Int]] { const ID: Int = 1; fn name() -> String { "ints" } fn show(self: Vec[Int]) -> String { f"{Self::name()} {Self::ID}" } }
impl Named[Vec[String]] { const ID: Int = 2; fn name() -> String { "strings" } fn show(self: Vec[String]) -> String { f"{Self::name()} {Self::ID}" } }
fn main() -> Int effects { io } capabilities { io } {
    let ints: Vec[Int] = [1];
    let strings: Vec[String] = ["a"];
    println_str(ints.show());
    println_str(strings.show());
    0
}
"##,
        &["ints 1", "strings 2"],
    );
}

#[test]
fn a_module_uses_the_constants_of_another_one() {
    let shapes = r##"
pub trait Packet[T] { const SIZE: Int; const TWICE: Int = Self::SIZE * 2; fn make() -> T; }
pub struct Header { pub n: Int }
impl Packet[Header] { const SIZE: Int = 42; fn make() -> Header { Header { n: 42 } } }
impl Header { pub const OPEN: Int = 4; const HIDDEN: Int = 5; }
"##;
    let more = "\npub trait Packet[T] { const SIZE: Int; }\n";
    let main = r##"
import std.io;
import items.shapes;
import items.more;
struct Mine { n: Int }
impl shapes.Packet[Mine] { const SIZE: Int = 1; fn make() -> Mine { Mine { n: 1 } } }
impl more.Packet[Mine] { const SIZE: Int = 2; }
struct Header { n: Int }
impl Header { const OPEN: Int = 1; }
const SUM: Int = shapes.Header::OPEN * 10 + Header::OPEN;
fn sizes[T: shapes.Packet + more.Packet](x: T) -> Int { shapes.Packet::SIZE::[T] + more.Packet::SIZE::[T] * 10 }
fn main() -> Int effects { io } capabilities { io } {
    println_int(shapes.Header::SIZE + shapes.Header::TWICE);
    println_int(SUM);
    println_int(sizes(Mine { n: 1 }));
    println_int(shapes.Packet::make::[shapes.Header]().n + items.more.Packet::SIZE::[Mine]);
    0
}
"##;
    let files = [
        ("main", main),
        ("items.shapes", shapes),
        ("items.more", more),
    ];
    assert_lines_of(&files, &["126", "41", "21", "44"]);

    let hidden = "\nimport items.shapes;\nfn main() -> Int { Header::HIDDEN }\n";
    let found = diagnostics_of(&[("main", hidden), ("items.shapes", shapes)]);
    let [diagnostic] = &found[..] else {
        panic!("{found:#?}");
    };
    assert_eq!(diagnostic.code, "E2102");
    assert!(diagnostic.help.join(" ").contains("pub const"));
}

#[test]
fn an_impl_has_the_constants_of_its_trait() {
    assert_errors(
        r##"
trait Packet[T] { const A: Int; const B: Int = 1; fn f(self: T) -> Int; const A: Int; }
struct One { n: Int }
struct Two { n: Int }
struct Three { n: Int }
struct Four { n: Int }
impl Packet[One] { fn f(self: One) -> Int { 1 } }
impl Packet[Two] { const A: Int = 1; const C: Int = 3; fn f(self: Two) -> Int { 1 } }
impl Packet[Three] { fn A() -> Int { 1 } const f: Int = 2; }
impl Packet[Four] { const A: Bool = true; fn f(self: Four) -> Int { 1 } }
impl Four { const X: Int = 1; const X: Int = 2; }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1345",
                "const A: Int; }",
                "trait 'Packet' declares 'A' twice",
            ),
            ("E1345", "impl Packet[One]", "add `const A: Int = ..;`"),
            (
                "E1345",
                "const C",
                "constant 'C' is not declared by trait 'Packet'",
            ),
            (
                "E1345",
                "fn A()",
                "'A' is a constant in trait 'Packet', and a method",
            ),
            (
                "E1345",
                "const f",
                "'f' is a method in trait 'Packet', and a constant",
            ),
            (
                "E1348",
                "const A: Bool",
                "has the type 'Bool', and trait 'Packet' declares 'Int'",
            ),
            ("E1100", "const X: Int = 2", "duplicate symbol 'Four::X'"),
        ],
    );
}

#[test]
fn a_constant_that_needs_itself_is_an_error() {
    assert_errors(
        r##"
import std.vec;
trait Packet[T] { const A: Int = Self::B; const B: Int = Self::A; }
struct One { n: Int }
struct Two { n: Int }
impl Packet[One] { const A: Int = 1; }
impl Packet[Two];
impl[T: Packet] Packet[Vec[T]] { const A: Int = T::B + Self::B; const B: Int = Packet::A::[Vec[T]]; }
struct Three { n: Int }
impl Three { const Y: Int = LIMIT; }
const LIMIT: Int = Three::Y;
fn main() -> Int { One::B }
"##,
        &[
            ("E1347", "impl Packet[Two]", "Two::A -> Two::B -> Two::A"),
            ("E1347", "T::B + Self::B", "Vec::A -> Vec::B -> Vec::A"),
            ("E1347", "LIMIT;", "Three::Y -> LIMIT -> Three::Y"),
        ],
    );
}

#[test]
fn an_overflow_is_never_a_wrong_number() {
    assert_errors(
        r##"
struct One { n: Int }
impl One { const X: Int8 = 100 + 100; const Z: Int = 1 / 0; }
struct Held[T] { v: T }
trait Size[T] { const SIZE: Int8; }
impl Size[One] { const SIZE: Int8 = 100; }
impl[T: Size] Held[T] { const TWICE: Int8 = T::SIZE + T::SIZE; }
fn main() -> Int { let x = Held::TWICE::[One]; 0 }
"##,
        &[
            ("E1317", "100 + 100", "it overflows 'Int8'"),
            ("E1317", "1 / 0", "it divides by zero"),
            ("E1317", "T::SIZE + T::SIZE", "'Held::TWICE' with T = One"),
        ],
    );

    // The type is known when the generic function runs only.
    let source = r##"
trait Size[T] { const SIZE: Int8; }
struct Held[T] { v: T }
impl Size[Int] { const SIZE: Int8 = 100; }
impl[T: Size] Size[Held[T]] { const SIZE: Int8 = T::SIZE + 100; }
fn size_of[T: Size](x: T) -> Int8 { T::SIZE }
fn main() -> Int { if size_of(Held { v: 1 }) > 0 { 1 } else { 2 } }
"##;
    let (_dir, entry) = project(&[("main", source)]);
    let output = aic(&["run"], &entry);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("integer_overflow"), "{output:?}");

    assert_errors(
        r##"
trait Size[T] { const SIZE: Int; const MORE: Int = Self::SIZE + 1; const SAME: Int = Self::SIZE; }
impl Size[Int] { const SIZE: Int = 60 + 1; }
struct Held[T] { v: T }
impl[T: Size] Size[Held[T]] { const SIZE: Int = T::SIZE; }
total fn good[T: Size](x: T) -> Int { if Int::MORE > 0 { T::SIZE } else { T::SAME } }
total fn bad[T: Size](x: T) -> Int { T::MORE }
fn main() -> Int { 0 }
"##,
        &[("E2015", "T::MORE", "may panic")],
    );
}

#[test]
fn the_value_of_a_constant_is_known_at_compile_time() {
    assert_errors(
        r##"
struct One { n: Int }
fn f() -> Int { 1 }
impl One { const A: Int = "a"; const B: Int = f(); const C: Int = One::g(); const D: Int = One::g; fn g() -> Int { 2 } }
const N: Int = One::NONE;
fn main() -> Int { One::A() }
"##,
        &[
            ("E1288", "\"a\"", "expects type 'Int', found 'String'"),
            ("E1287", "f()", "cannot call functions"),
            ("E1287", "One::g()", "cannot call functions"),
            ("E1287", "One::g;", "can only reference other constants"),
            ("E1288", "One::g;", "expects type 'Int'"),
            ("E1208", "One::NONE", "unknown symbol"),
            ("E1218", "One::A()", "write it without parentheses"),
        ],
    );
}

#[test]
fn a_path_that_fits_twice_or_never_is_an_error() {
    assert_errors(
        r##"
trait Left[T] { const V: Int; fn g() -> Int; }
trait Right[T] { const V: Int; fn g() -> Int; }
trait Convert[A, B] { const K: Int; }
struct One { n: Int }
impl Left[One] { const V: Int = 1; fn g() -> Int { 1 } }
impl Right[One] { const V: Int = 2; fn g() -> Int { 1 } }
impl Convert[One, Int] { const K: Int = 1; }
impl Convert[One, String] { const K: Int = 2; }
fn a[T: Left + Right](x: T) -> Int { T::V + T::g() }
fn b() -> Int { One::V + One::K }
fn c() -> Int { Left::V }
fn d() -> Int { Left::V::[Int] }
fn e[T](x: T) -> Int { T::V + Left::V::[T] }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1347",
                "T::V + T::g()",
                "`Left::V::[T]` or `Right::V::[T]`",
            ),
            (
                "E2104",
                "T::g()",
                "`Left::g::[T](..)` or `Right::g::[T](..)`",
            ),
            (
                "E1347",
                "One::V + One::K",
                "`Left::V::[One]` or `Right::V::[One]`",
            ),
            (
                "E1347",
                "One::K",
                "`Convert::K::[One, Int]` or `Convert::K::[One, String]`",
            ),
            ("E1312", "Left::V }", "does not say which type"),
            ("E1258", "Left::V::[Int]", "'Int' does not implement 'Left'"),
            ("E1346", "T::V + Left", "no bound of 'T' has an item 'V'"),
            ("E1258", "Left::V::[T]", "add the bound to 'T' (`T: Left`)"),
        ],
    );
}

/// `One::V` is a pattern (`tests/constant_pattern_tests.rs`).
#[test]
fn a_constant_of_a_type_parameter_is_no_pattern() {
    let source = "\ntrait Packet[T] { const V: Int; }\nfn f[T: Packet](x: T) -> Int { match 1 { T::V => 1, _ => 2 } }\nfn main() -> Int { 0 }\n";
    let found = diagnostics_of(&[("main", source)]);
    let found = found.iter().find(|it| it.code == "E1245").expect("E1245");
    assert!(found.help.join(" ").contains("`value if value == T::V`"));
}

#[test]
fn a_trait_with_a_constant_is_no_object() {
    assert_errors(
        r##"
trait Shape { const SIDES: Int; fn area(self) -> Int; }
fn area(shape: dyn Shape) -> Int { shape.area() }
fn main() -> Int { 0 }
"##,
        &[
            (
                "E1370",
                "shape: dyn Shape",
                "a trait with an associated constant cannot be `dyn`",
            ),
            (
                "E1370",
                "shape.area()",
                "a trait with an associated constant cannot be `dyn`",
            ),
        ],
    );
}

#[test]
fn the_tools_know_constants() {
    let main = "/// A packet.\npub trait Packet[T] {\n    const   SIZE:Int; // the size\n    // The limit.\n    const LIMIT: Int=Self::SIZE*8;\n}\nstruct Header { n: Int }\nimpl Packet[Header] { const SIZE :Int = 12; }\nimpl Header { pub const SIDES: Int = 4; }\nfn main() -> Int { Header::SIDES + Packet :: SIZE :: [ Header ] }\n";
    let (dir, entry) = project(&[("main", main)]);
    let output = aic(&["fmt"], &entry);
    assert!(output.status.success(), "{output:?}");
    let text = std::fs::read_to_string(&entry).expect("read the source");
    for line in [
        "    const SIZE: Int; // the size\n    // The limit.\n    const LIMIT: Int = Self::SIZE * 8;\n",
        "    const SIZE: Int = 12;\n",
        "    pub const SIDES: Int = 4;\n",
        "    Header::SIDES + Packet::SIZE::[Header]\n",
    ] {
        assert!(text.contains(line), "{text}");
    }
    assert!(aic(&["fmt", "--check"], &entry).status.success());

    let run = |args: &[&str]| {
        let mut command = Command::new(support::liyana());
        let output = command.args(args).current_dir(dir.path()).output();
        let output = output.expect("run aic");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    let symbols = run(&["symbols", "--project", "."]);
    let head = "trait Packet[T] { const SIZE: Int; const LIMIT: Int; }";
    assert!(symbols.contains(head), "{symbols}");
    let docs = dir.path().join("api");
    run(&["doc", "src/main.liy", "--output", &docs.to_string_lossy()]);
    let docs = std::fs::read_to_string(docs.join("api.json")).expect("read the documentation");
    for head in [
        "trait Packet[T] { const SIZE: Int; const LIMIT: Int = ..; }",
        "impl Packet[Header] { const SIZE: Int; }",
    ] {
        assert!(docs.contains(head));
    }
    let coverage = run(&["coverage", "src/main.liy"]);
    assert!(coverage.contains("\"functions_total\": 1"), "{coverage}");
    let metrics = run(&["metrics", "src/main.liy"]);
    assert!(!metrics.contains("SIZE"), "{metrics}");
}
