//! Methods of a trait with a body, which an `impl` can leave out.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use aicore::diagnostics::Diagnostic;
use aicore::driver::{run_frontend, run_on_compiler_stack};
use tempfile::{tempdir, TempDir};

/// A project with the modules `files`, such as `("a.one", source)`. The entry is
/// the module `main`. The `module` lines are added.
fn project(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"defaults\"\nmain = \"src/main.aic\"\n";
    std::fs::write(dir.path().join("aic.toml"), manifest).expect("write aic.toml");
    let source_dir = dir.path().join("src");
    for (module, source) in files {
        let file = source_dir.join(format!("{}.aic", module.replace('.', "/")));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
        let name = match *module {
            "main" => "defaults.main",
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
    let front = run_on_compiler_stack("default methods", move || run_frontend(&entry));
    let front = front.expect("start the checker").expect("run the checker");
    front.diagnostics
}

/// Checks that `source` has exactly these errors. Each has a code, the text of the
/// source at its first span, and a part of its message. They are in the order of the
/// source, and then of their codes.
fn assert_errors(source: &str, expected: &[(&str, &str, &str)]) {
    let text = format!("module defaults.main;\n{source}");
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
fn an_impl_takes_a_default_body_or_writes_its_own() {
    assert_lines(
        r#"
import std.io;

trait Shape[T] {
    fn area(self: T) -> Int;
    fn twice(self: T) -> Int { self.area() * 2 }
    fn thrice(self: T) -> Int { self.twice() + self.area() }
}

struct Square { side: Int }
struct Point {}
impl Shape[Square] { fn area(self: Square) -> Int { self.side * self.side } }
impl Shape[Point] {
    fn twice(self: Point) -> Int { 100 }
    fn area(self: Point) -> Int { 1 }
}
impl Shape[Int] { fn area(self: Int) -> Int { self } }

fn sum[T: Shape](x: T) -> Int { x.area() + x.twice() + x.thrice() }

fn main() -> Int effects { io } capabilities { io } {
    let s = Square { side: 3 };
    let p = Point {};
    println_str(f"{s.twice()} {s.thrice()} {p.twice()} {p.thrice()} {7.thrice()}");
    println_str(f"{sum(s)} {sum(p)} {sum(7)}");
    let twice: Fn(Square) -> Int = Square::twice;
    println_str(f"{Square::twice(s)} {twice(s)} {Point::twice(p)}");
    0
}
"#,
        &["18 27 100 101 21", "54 202 42", "18 18 100"],
    );
}

#[test]
fn a_trait_object_has_the_default_bodies() {
    assert_lines(
        r#"
import std.io;
import std.vec;

trait Named {
    fn name(self: Self) -> String;
    fn greeting(self: Self) -> String { f"hello {self.name()}" }
    fn loud(&self) -> String { f"{self.greeting()}!" }
}

struct Cat { age: Int }
enum Pet { Fish, Dog(Int) }
impl Named[Cat] {
    fn name(self: Cat) -> String { "cat" }
    fn greeting(self: Cat) -> String { f"meow {self.age}" }
}
impl Named[Pet] {
    fn name(self: Pet) -> String { match self { Fish => "fish", Dog(n) => f"dog {n}" } }
}

fn say(x: dyn Named) -> String { f"{x.greeting()} {x.loud()}" }

fn main() -> Int effects { io } capabilities { io } {
    let all: Vec[dyn Named] = [Cat { age: 4 }, Fish(), Dog(2)];
    for x in all { println_str(say(x)); };
    println_str(Dog(3).loud());
    0
}
"#,
        &[
            "meow 4 meow 4!",
            "hello fish hello fish!",
            "hello dog 2 hello dog 2!",
            "hello dog 3!",
        ],
    );
}

#[test]
fn a_default_body_can_change_self_in_place() {
    assert_lines(
        r#"
import std.io;

trait Counter[T] {
    fn add(&mut self, n: Int) -> ();
    fn total(&self) -> Int;
    fn add_twice(&mut self, n: Int) -> Int { self.add(n); self.add(n); self.total() }
    fn reset(&mut self, to: T) -> () { self = to; }
}

struct Range { low: Int, high: Int } invariant self.low <= self.high
impl Counter[Range] {
    fn add(&mut self, n: Int) -> () { self.high = self.high + n; }
    fn total(&self) -> Int { self.high - self.low }
}
struct Pair { left: Range, right: Range }

fn grow[T: Counter](x: T) -> Int { let mut own = x; own.add_twice(10) }

fn main() -> Int effects { io } capabilities { io } {
    let mut range = Range { low: 1, high: 2 };
    println_str(f"{range.add_twice(3)} {range.total()} {grow(range)} {range.total()}");
    let mut pair = Pair { left: range, right: Range { low: 0, high: 0 } };
    println_str(f"{pair.right.add_twice(1)} {pair.left.total()} {pair.right.total()}");
    pair.left.reset(Range { low: 5, high: 9 });
    println_str(f"{pair.left.total()} {range.total()}");
    0
}
"#,
        &["7 7 27 7", "2 7 2", "4 7"],
    );
}

/// The two types differ only in who wrote the bodies. `METHODS` is empty for `Res`.
const ONE_OWNER: &str = r#"
import std.io;

struct NAME { n: Int }
impl Drop[NAME] {
    fn drop(self: NAME) -> () effects { io } capabilities { io } { println_int(self.n); }
}
impl Ops[NAME] {
    fn tag(&self) -> Int { self.n }
    fn renew(self: NAME) -> NAME { NAME { n: self.n + 1 } }
    METHODS
}

pub fn run() -> () effects { io } capabilities { io } {
    { let a = NAME { n: 10 }; let kept = a.when(true); println_str("kept"); };
    { let a = NAME { n: 20 }; let kept = a.when(false); println_str("gone"); };
    { let a = NAME { n: 30 }; let b = a.renew_twice(); println_int(b.tag()); };
    { let a = NAME { n: 40 }; println_int(a.end(true)); let b = NAME { n: 41 }; println_int(b.end(false)); };
    { let mut a = NAME { n: 50 }; a.fill(NAME { n: 51 }); println_str("filled"); };
    { let a = NAME { n: 60 }; let list = a.listed(NAME { n: 61 }); println_int(list.len()); };
    { let a = NAME { n: 70 }; let f = a.later(); println_int(f()); };
}
"#;

#[test]
fn a_value_with_one_owner_ends_as_with_a_written_body() {
    let bodies = r#"
    fn when(self: T, b: Bool) -> Option[T] { if b { Some(self) } else { None() } }
    fn renew_twice(self: T) -> T { self.renew().renew() }
    fn end(self: T, b: Bool) -> Int { if b { return 1; } else { () }; self.tag() }
    fn fill(&mut self, by: T) -> () { self = by; }
    fn listed(self: T, other: T) -> Vec[T] { [self, other] }
    fn later(self: T) -> Fn() -> Int { let n = self.tag(); || -> Int { n } }
"#;
    let ops = format!(
        "import std.io;\nimport std.vec;\npub trait Ops[T] {{ fn tag(&self) -> Int; fn renew(self: T) -> T; {bodies} }}\n\
         pub trait Drop[T] {{ fn drop(self: T) -> () effects {{ io }} capabilities {{ io }}; }}\n"
    );
    let imports = "import a.ops;\nimport std.vec;\n";
    let of_type = |name: &str, methods: &str| {
        let source = ONE_OWNER.replace("METHODS", methods).replace("NAME", name);
        format!("{imports}{source}")
    };
    let inherited = of_type("Res", "");
    let written = of_type(
        "Hand",
        &bodies
            .replace("self: T", "self: Hand")
            .replace("[T]", "[Hand]")
            .replace(": T)", ": Hand)")
            .replace("-> T ", "-> Hand "),
    );
    let main = r#"
import std.io;
import b.inherited;
import b.written;
fn main() -> Int effects { io } capabilities { io } {
    b.inherited.run();
    println_str("---");
    b.written.run();
    0
}
"#;
    let (_dir, entry) = project(&[
        ("a.ops", &ops),
        ("b.inherited", &inherited),
        ("b.written", &written),
        ("main", main),
    ]);
    let output = aic(&["run", "--check-leaks"], &entry);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stdout}\n{stderr}");
    let (inherited, written) = stdout.split_once("---\n").expect("two parts");
    assert_eq!(inherited, written);
    // Each value ends once.
    for n in [10, 20, 40, 41, 50, 51, 60, 61, 70] {
        let ends = inherited.lines().filter(|line| *line == n.to_string());
        // The bodies of `end` and `later` also return these numbers.
        let printed = usize::from(matches!(n, 41 | 70));
        assert_eq!(ends.count(), 1 + printed, "{inherited}");
    }
}

#[test]
fn a_generic_trait_and_a_generic_type_share_a_default_body() {
    assert_lines(
        r#"
import std.io;

trait Convert[T, U] {
    fn convert(self: T) -> U;
    fn merged(self: T, join: Fn(U, U) -> U) -> U { join(self.convert(), self.convert()) }
    fn both(self: T) -> Pair[T, U] { Pair { from: self, to: self.convert() } }
}
struct Pair[A, B] { from: A, to: B }
struct Meters { n: Int }
impl Convert[Meters, String] { fn convert(self: Meters) -> String { f"{self.n}m" } }
impl Convert[Int, Int] { fn convert(self: Int) -> Int { self + 1 } }

trait Size[T] {
    fn size[V](self: T) -> Int;
    fn pick[U](self: T, small: U, large: U) -> U { if self.size() < 10 { small } else { large } }
    fn copy(self: T) -> T { let own: Self = self; own }
}
struct Wrapper[V] { value: V, size: Int }
impl Size[Wrapper[V]] { fn size[V](self: Wrapper[V]) -> Int { self.size } }

fn main() -> Int effects { io } capabilities { io } {
    let m = Meters { n: 5 };
    println_str(m.merged(|a: String, b: String| -> String { f"{a}+{b}" }));
    println_str(f"{m.both().from.n} {m.both().to} {4.both().to}");
    let w = Wrapper { value: true, size: 3 };
    let v = Wrapper { value: "x", size: 30 };
    println_str(f"{w.pick(1, 2)} {v.pick(1, 2)} {v.pick(true, false)}");
    println_str(f"{v.copy().value} {w.copy().size}");
    0
}
"#,
        &["5m+5m", "5 5m 5", "1 2 false", "x 3"],
    );
}

#[test]
fn a_default_body_keeps_the_names_of_its_module() {
    let shapes = r#"
import a.hidden;
import std.string;

const EXTRA: Int = 5;
type Number = Int;
struct Note { text: String }
fn helper(n: Number) -> Note { Note { text: f"shapes {n + EXTRA}" } }

pub trait Shape[T] {
    fn area(self: T) -> Int;
    fn describe(self: T) -> String { let note = helper(self.area()); f"{note.text} {secret()}" }
}
"#;
    let hidden = "pub fn secret() -> Int { 42 }\n";
    // The same names mean something else here.
    let other = r#"
import a.shapes;

const EXTRA: Int = 900;
fn helper(n: Int) -> Int { n }
pub fn secret() -> Int { helper(EXTRA) }

pub struct Tile { pub side: Int }
impl Shape[Tile] { fn area(self: Tile) -> Int { self.side * self.side } }
"#;
    let equal = r#"
pub trait Shape[T] {
    fn area(self: T) -> Int { 1 }
    fn describe(self: T) -> Int { self.area() + 1 }
}
impl Shape[Bool] {}
pub fn of_bool() -> Int { true.describe() }
"#;
    let main = r#"
import a.shapes;
import b.other;
import b.equal;
import std.io;

fn told[T: Shape](x: T) -> String { x.describe() }

fn main() -> Int effects { io } capabilities { io } {
    let tile = Tile { side: 3 };
    println_str(tile.describe());
    println_str(f"{b.other.secret()} {b.equal.of_bool()}");
    0
}
"#;
    let main = main.replace("fn told[T: Shape](x: T) -> String { x.describe() }\n", "");
    assert_lines_of(
        &[
            ("a.shapes", shapes),
            ("a.hidden", hidden),
            ("b.other", other),
            ("b.equal", equal),
            ("main", &main),
        ],
        &["shapes 14 42", "900 2"],
    );
}

#[test]
fn equal_method_names_of_two_traits_stay_apart() {
    let source = r#"
import std.io;

trait First[T] { fn show(self: T) -> Int { 1 } fn first(self: T) -> Int { self.show() } }
trait Second[T] { fn show(self: T) -> Int { 2 } fn second(self: T) -> Int { self.show() } }

struct Both {}
impl First[Both] {}
impl Second[Both] {}

struct Own {}
impl Own { fn show(self: Own) -> Int { 9 } }
impl First[Own] {}

fn by_first[T: First](x: T) -> Int { x.show() }
fn by_second[T: Second](x: T) -> Int { x.show() }

fn main() -> Int effects { io } capabilities { io } {
    let both = Both {};
    println_str(f"{both.first()} {both.second()} {by_first(both)} {by_second(both)}");
    let own = Own {};
    println_str(f"{own.show()} {own.first()} {by_first(own)}");
    0
}
"#;
    assert_lines(source, &["1 2 1 2", "9 1 1"]);
    let ambiguous = source.replace("both.first()", "both.show()");
    assert_errors(&ambiguous, &[("E2104", "both.show", "show")]);
}

#[test]
fn a_default_body_can_have_effects_and_wait() {
    assert_lines(
        r#"
import std.io;

trait Job[T] {
    async fn load(self: T) -> Int;
    async fn load_twice(self: T) -> Int { let one = await self.load(); one + await self.load() }
    fn report(self: T, label: String) -> () effects { io } capabilities { io } {
        println_str(f"{label} {self.id()}");
    }
    fn id(self: T) -> Int { 0 }
}
struct Task { n: Int }
impl Job[Task] {
    async fn load(self: Task) -> Int { self.n }
    fn id(self: Task) -> Int { self.n }
}
struct Idle {}
impl Job[Idle] { async fn load(self: Idle) -> Int { 5 } }

async fn all[T: Job](x: T) -> Int { await x.load_twice() }

async fn main() -> Int effects { io } capabilities { io } {
    let task = Task { n: 21 };
    task.report("task");
    Idle {}.report("idle");
    println_str(f"{await task.load_twice()} {await all(task)} {await all(Idle {})}");
    0
}
"#,
        &["task 21", "idle 0", "42 42 10"],
    );
}

#[test]
fn a_default_body_can_use_every_kind_of_expression() {
    assert_lines(
        r#"
import std.io;
import std.vec;

trait Walk[T] {
    fn items(self: T) -> Vec[Int];
    fn total(self: T) -> Int { let mut sum = 0; for x in self.items() { sum = sum + x; }; sum }
    fn mapped(self: T, by: Fn(Int) -> Int) -> Vec[Int] {
        let own = |x: Int| -> Int { by(x) + self.total() };
        let mut all: Vec[Int] = [];
        for x in self.items() { if x > 1 { all = all.push(own(x)); } else { () }; };
        all
    }
    fn checked(self: T, ok: Bool) -> Result[Int, String] {
        if ok { Ok(self.total()) } else { Err(f"no {self.total()}") }
    }
    fn next(self: T, ok: Bool) -> Result[Int, String] { let n = self.checked(ok)?; Ok(n + 1) }
    fn even(self: T, n: Int) -> Bool { if n == 0 { true } else { self.odd(n - 1) } }
    fn odd(self: T, n: Int) -> Bool { if n == 0 { false } else { self.even(n - 1) } }
}
struct List { all: Vec[Int] }
impl Walk[List] { fn items(self: List) -> Vec[Int] { self.all } }

fn text(r: Result[Int, String]) -> String { match r { Ok(n) => f"ok {n}", Err(e) => e } }

fn main() -> Int effects { io } capabilities { io } {
    let list = List { all: [1, 2, 3] };
    let mapped = list.mapped(|x: Int| -> Int { x * 10 });
    println_str(f"{list.total()} {mapped.len()} {mapped[0]} {mapped[1]}");
    println_str(f"{text(list.next(true))} {text(list.next(false))} {list.even(101)}");
    0
}
"#,
        &["6 2 26 36", "ok 7 no 6 false"],
    );
}

#[test]
fn a_method_without_a_default_body_is_still_required() {
    assert_errors(
        r#"
trait Shape[T] { fn area(self: T) -> Int; fn sides(self: T) -> Int; fn twice(self: T) -> Int { 2 } }
impl Shape[Int] { fn sides(self: Int) -> Int { 4 } }
impl Shape[Bool] {
    fn area(self: Bool) -> Int { 1 }
    fn sides(self: Bool) -> Int { 4 }
    fn twice(self: Bool) -> Bool { self }
}
impl Shape[Char] {
    fn area(self: Char) -> Int { 1 }
    fn sides(self: Char) -> Int { 4 }
    fn half(self: Char) -> Int { 1 }
}
fn main() -> Int { 0 }
"#,
        &[
            ("E1107", "impl Shape[Int]", "area"),
            ("E1108", "fn twice(self: Bool)", "twice"),
            ("E1109", "fn half", "half"),
        ],
    );
}

#[test]
fn an_error_in_the_declaration_adds_none_at_the_impl() {
    assert_errors(
        r#"
trait Size[T] { fn size(self: T) -> Int { 1 } fn size(self: T) -> Int { 2 } }
trait Two[T, U] { fn two(self: T) -> Int { 1 } }
impl Size[Int] {}
impl Two[Int] {}
fn main() -> Int { 0 }
"#,
        &[
            ("E1107", "fn size(self: T) -> Int { 2 }", "duplicate"),
            ("E1104", "impl Two[Int]", "expects 2 type arguments"),
        ],
    );
}

#[test]
fn every_impl_of_a_trait_gets_its_own_default_methods() {
    let util =
        |text: &str| format!("pub trait Show[T] {{ fn text(self: T) -> String {{ {text} }} }}\n");
    let main = r#"
import a.util;
import b.util;
import std.io;
import std.vec;

trait Size[T] {
    fn size(self: T) -> Int;
    fn twice(self: T) -> Int { self.size() * 2 }
}
trait Tag[T] {
    fn tag(self: T) -> Int { 5 }
    unsafe fn raw(self: T) -> Int { 6 }
}
struct Wrapper[A] { value: A, size: Int = 7 }
type Flags = Wrapper[Bool];
impl Size[Wrapper[Int]] { fn size(self: Wrapper[Int]) -> Int { self.value } }
impl Size[Vec[Int]] { fn size(self: Vec[Int]) -> Int { self.len() } }
impl Size[(Int, Int)] { fn size(self: (Int, Int)) -> Int { self.0 } }
impl Tag[Wrapper[Int]];
impl Tag[Flags] {}
impl a.util.Show[Int];
impl b.util.Show[Bool] {}

fn text_of[T: a.util.Show](x: T) -> String { x.text() }

fn main() -> Int effects { io } capabilities { io } {
    let number = Wrapper { value: 4 };
    let flag = Wrapper { value: true };
    println_str(f"{number.twice()} {number.tag()} {flag.tag()} {flag.size} {[1, 2].twice()} {(5, 1).twice()}");
    println_str(f"{text_of(1)} {true.text()} {unsafe { flag.raw() }}");
    0
}
"#;
    assert_lines_of(
        &[
            ("a.util", &util("\"a\"")),
            ("b.util", &util("\"b\"")),
            ("main", main),
        ],
        &["8 5 5 7 4 10", "a b 6"],
    );
}

#[test]
fn a_default_body_is_checked_once_with_the_trait() {
    // No `impl`, one and two: the errors are the same.
    let trait_def = r#"
trait Bad[T] {
    fn value(self: T) -> Int;
    fn wrong(self: T) -> Int { "text" }
    fn unknown(self: T) -> Int { missing() }
    fn hidden(self: T) -> Int { self.n }
    fn silent(self: T) -> () { println_int(self.value()) }
}
struct One { n: Int }
struct Two { n: Int }
"#;
    let impls = [
        "impl Bad[One] { fn value(self: One) -> Int { self.n } }\n",
        "impl Bad[Two] { fn value(self: Two) -> Int { self.n } }\n",
    ];
    for count in 0..=impls.len() {
        let impls = impls[..count].concat();
        let source = format!("import std.io;\n{trait_def}{impls}fn main() -> Int {{ 0 }}\n");
        assert_errors(
            &source,
            &[
                ("E1202", "{ \"text\" }", "'Bad::wrong' returns 'Int'"),
                ("E1218", "missing", "missing"),
                ("E1229", "self.n", "found 'T'"),
                (
                    "E2001",
                    "fn silent",
                    "'Bad::silent' uses undeclared effects: io",
                ),
                (
                    "E2001",
                    "println_int",
                    "'println_int' requires undeclared effects",
                ),
                (
                    "E2009",
                    "println_int",
                    "'Bad::silent' requires capability 'io'",
                ),
            ],
        );
    }
}

#[test]
fn a_type_that_a_default_body_does_not_fit_is_an_error_at_the_impl() {
    assert_errors(
        r#"
import std.io;
import std.vec;
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
trait Double[T] { fn double(self: T) -> Vec[T] { [self, self] } }
struct Conn { id: Int }
impl Drop[Conn] {
    fn drop(self: Conn) -> () effects { io } capabilities { io } { println_int(self.id); }
}
impl Double[Int] {}
impl Double[Conn] {}
fn main() -> Int { 0 }
"#,
        &[("E1328", "impl Double[Conn", "'Double::double' copies")],
    );
    // The bound of the trait, which the body relies on.
    assert_errors(
        r#"
trait Eqv[T] { fn same(self: T, other: T) -> Bool; }
trait Differ[T: Eqv] { fn differs(self: T, other: T) -> Bool { !self.same(other) } }
struct Plain { n: Int }
impl Eqv[Int] { fn same(self: Int, other: Int) -> Bool { self == other } }
impl Differ[Int] {}
impl Differ[Plain] {}
fn main() -> Int { 0 }
"#,
        &[(
            "E1349",
            "impl Differ[Plain",
            "'Plain' does not implement 'Eqv'",
        )],
    );
}

#[test]
fn drop_has_no_default_body() {
    assert_errors(
        r#"
import std.io;
trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io } { println_str("end"); }
}
struct Conn { id: Int }
impl Drop[Conn] {}
fn main() -> Int { let c = Conn { id: 1 }; 0 }
"#,
        &[("E1342", "{ println_str", "`drop` of the trait `Drop`")],
    );
    // A method with this name in another trait ends nothing.
    assert_lines(
        r#"
import std.io;
trait Bag[T] { fn drop(self: T) -> Int { 7 } }
struct Sack { n: Int }
impl Bag[Sack] {}
fn main() -> Int effects { io } capabilities { io } {
    let sack = Sack { n: 1 };
    println_int(sack.drop());
    println_int(sack.n);
    0
}
"#,
        &["7", "1"],
    );
}

#[test]
fn the_limits_of_trait_methods_hold_for_a_default_body() {
    assert_errors(
        r#"
trait Limits[T] {
    async fn step(&mut self) -> Int { 1 }
    fn none[U](self: T) -> Int { let empty: Option[U] = None(); match empty { Some(_) => 1, None => 0 } }
    fn unused[U](self: T) -> Int { 5 }
}
struct A {}
impl Limits[A] {}
fn hidden[T: Limits](x: T) -> Int { x.unused() + x.none() }

trait Kept { fn me(self: Self) -> Self { self } }
fn object(x: dyn Kept) -> Int { 0 }
fn main() -> Int { 0 }
"#,
        &[
            ("E1299", "&mut self", "'Limits::step'"),
            ("E1212", "x.none()", "U"),
            ("E1370", "x: dyn Kept", "Kept.me"),
        ],
    );
    assert_errors(
        r#"
import std.vec;
trait Twin[T] {
    #[no_share]
    fn twins(self: T, list: Vec[Int]) -> Vec[Vec[Int]] { [list, list] }
}
impl Twin[Int] {}
fn main() -> Int { 0 }
"#,
        &[("E1372", "list", "'list' needs a second owner")],
    );
    let contract = diagnostics(
        "trait C[T] { fn f(self: T) -> Int requires true { 0 } }\nfn main() -> Int { 0 }\n",
    );
    let codes: Vec<_> = contract.iter().map(|it| it.code.as_str()).collect();
    assert_eq!(codes, ["E1089"]);
}

#[test]
fn tools_show_a_default_body_as_a_method_of_its_trait() {
    let named = r#"
pub trait Named[T] {
    fn number(self: T) -> Int;
    fn next(self: T) -> Int { self.number() + 1 }
    fn never(self: T) -> Int { self.number() + 2 }
}
pub struct Item { n: Int }
impl Named[Item] { fn number(self: Item) -> Int { self.n } }
pub fn number_after() -> Int { Item { n: 1 }.next() }
"#;
    let (dir, entry) = project(&[
        ("defaults.named", named),
        (
            "main",
            "import defaults.named;\nfn main() -> Int { number_after() }\n",
        ),
    ]);
    // The module is `src/defaults/named.aic`.
    let test = r#"
import std.testing;
import defaults.named;
#[test]
fn next_adds_one() -> () effects { panic } { assert_eq(number_after(), 2); }
"#;
    std::fs::create_dir(dir.path().join("tests")).expect("create folder");
    std::fs::write(dir.path().join("tests/next.aic"), test).expect("write test");

    let coverage = aic(&["coverage"], dir.path());
    let text = String::from_utf8_lossy(&coverage.stdout).into_owned();
    let report: serde_json::Value = serde_json::from_str(&text).expect(&text);
    let functions: Vec<_> = report["files"]
        .as_array()
        .expect("files")
        .iter()
        .flat_map(|file| file["functions"].as_array().expect("functions"))
        .map(|it| (it["name"].as_str().expect("name"), it["covered"] == true))
        .collect();
    let expected = [
        ("Named::next", true),
        ("Named::never", false),
        ("Item::number", true),
        ("number_after", true),
        ("main", false),
    ];
    for function in expected {
        assert!(functions.contains(&function), "{function:?} in {text}");
    }
    assert_eq!(functions.len(), expected.len(), "{text}");

    let docs = dir.path().join("docs");
    let args = ["doc", "--format", "markdown", "--output"];
    let output = aic(
        &[&args[..], &[docs.to_str().expect("path")]].concat(),
        &entry,
    );
    assert!(output.status.success(), "{output:?}");
    let page = std::fs::read_to_string(docs.join("index.md")).expect("read page");
    let signature = "trait Named[T] { fn number(self: T) -> Int; \
                     fn next(self: T) -> Int { .. } fn never(self: T) -> Int { .. } }";
    assert!(page.contains(signature), "{page}");
    assert!(page.contains("impl Named[Item] { fn Item::number(self: Item) -> Int; }"));

    let ir = aic(&["ir", "--emit", "text"], &entry);
    let ir = String::from_utf8_lossy(&ir.stdout).into_owned();
    assert!(ir.contains("fn Named::next[T: Named](self: T)"), "{ir}");
    assert!(![&page, &ir].iter().any(|text| text.contains('ǁ')));
}
