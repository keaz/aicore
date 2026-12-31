//! Contracts of trait methods, which `impl` blocks take over (VERIFY-T5, #491).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use liyana::diagnostics::{Diagnostic, Severity};
use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::run_frontend;

/// A package with the modules `files`. The entry is the module `main`. The `module` lines
/// are added.
fn package(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"contracts\"\nmain = \"main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), manifest).expect("write liyana.toml");
    for (module, source) in files {
        let file = dir.path().join(format!("{module}.liy"));
        std::fs::write(file, format!("module {module};\n{source}")).expect("write source");
    }
    let entry = dir.path().join("main.liy");
    (dir, entry)
}

fn diagnostics(files: &[(&str, &str)]) -> Vec<Diagnostic> {
    let (_dir, entry) = package(files);
    run_frontend(&entry).expect("frontend").diagnostics
}

fn shown(diagnostic: &Diagnostic) -> String {
    format!("{} {}", diagnostic.code, diagnostic.message)
}

/// The errors of `source`: the code and the message.
fn errors(source: &str) -> Vec<String> {
    let diagnostics = diagnostics(&[("main", source)]);
    let errors = diagnostics
        .iter()
        .filter(|it| it.severity == Severity::Error);
    errors.map(shown).collect()
}

/// The diagnostics with the code `code` in `source`: only the message.
fn messages(source: &str, code: &str) -> Vec<String> {
    let diagnostics = diagnostics(&[("main", source)]);
    let found = diagnostics.into_iter().filter(|it| it.code == code);
    found.map(|it| it.message).collect()
}

fn aic(args: &[&str], path: &Path) -> Output {
    Command::new(support::liyana())
        .args(args)
        .arg(path)
        .output()
        .expect("run aic")
}

/// Runs a package and checks the printed lines.
fn assert_lines(files: &[(&str, &str)], expected: &[&str]) {
    let (_dir, entry) = package(files);
    let output = aic(&["run", "--check-leaks"], &entry);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

/// Runs each expression of `calls` in a task of its own, with the declarations
/// `declarations`. The output has a line for each: the value, or `panic` and the kind and
/// the owner of the broken contract.
fn assert_outcomes(declarations: &str, calls: &[(&str, &str)]) {
    let mut source = format!("import std.io;\nimport std.concurrent;\n{declarations}\n");
    // The compiler does not know this value, so no call is an error.
    source += "fn hidden(n: Int) -> Int { let mut v = 0; let mut left = n; \
               while left != 0 { if left > 0 { left -= 1; v += 1; } else { left += 1; v -= 1; }; }; v }\n";
    for (index, (call, _)) in calls.iter().enumerate() {
        source += &format!("fn call_{index}() -> Int {{ {call} }}\n");
    }
    source += "fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {\n";
    for index in 0..calls.len() {
        source += &format!(
            "    match join_value(spawn(|| -> Int {{ call_{index}() }})) {{\n        \
             Ok(value) => println_str(f\"{{value}}\"),\n        \
             Err(_) => println_str(\"panic\"),\n    }};\n"
        );
    }
    source += "    0\n}\n";
    let (_dir, entry) = package(&[("main", &source)]);
    let output = aic(&["run"], &entry);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut panics = stderr
        .lines()
        .filter_map(|line| Some(line.split_once("contract_violation{")?.1.split_once('}')?.0));
    let found = stdout.lines().map(|line| match line {
        "panic" => format!("panic {}", panics.next().unwrap_or("without a contract")),
        line => line.to_string(),
    });
    let found: Vec<_> = calls.iter().map(|(call, _)| *call).zip(found).collect();
    let expected: Vec<_> = calls
        .iter()
        .map(|(call, it)| (*call, it.to_string()))
        .collect();
    assert_eq!(found, expected, "stderr={stderr}");
}

/// `Meter` takes over the contract. `Tank` requires less and ensures more.
const SCORES: &str = r#"
struct Meter { value: Int }
struct Tank { level: Int }
trait Score[T] {
    fn score(self: T, bonus: Int) -> Int
        requires bonus > 0
        ensures result >= bonus;
}
impl Score[Meter] {
    fn score(self: Meter, extra: Int) -> Int { self.value + extra }
}
impl Score[Tank] {
    fn score(self: Tank, bonus: Int) -> Int
        requires bonus >= -10
        ensures result != 50
    { if bonus < 0 { 0 } else { bonus + self.level } }
}
trait DynScore {
    fn points(self: Self, bonus: Int) -> Int requires bonus > 0 ensures result >= bonus;
}
impl DynScore[Meter] { fn points(self: Meter, extra: Int) -> Int { self.value + extra } }
impl DynScore[Tank] {
    fn points(self: Tank, bonus: Int) -> Int requires bonus >= -10 ensures result != 50 {
        if bonus < 0 { 0 } else { bonus + self.level }
    }
}
fn meter(value: Int) -> Meter { Meter { value: value } }
fn tank(level: Int) -> Tank { Tank { level: level } }
fn bound[T: Score](it: T, n: Int) -> Int { it.score(n) }
fn dynamic(it: dyn DynScore, n: Int) -> Int { it.points(n) }
"#;

#[test]
fn a_method_checks_its_contract_for_each_kind_of_call() {
    assert_outcomes(
        SCORES,
        &[
            // Taken over.
            ("meter(3).score(4)", "7"),
            ("bound(meter(3), 4)", "7"),
            ("dynamic(meter(3), 4)", "7"),
            (
                "meter(3).score(hidden(0))",
                "panic kind:requires,owner:Meter::score",
            ),
            (
                "bound(meter(3), hidden(0))",
                "panic kind:requires,owner:Meter::score",
            ),
            (
                "dynamic(meter(3), hidden(0))",
                "panic kind:requires,owner:Meter::points",
            ),
            (
                "meter(hidden(-1)).score(4)",
                "panic kind:ensures,owner:Meter::score",
            ),
            (
                "bound(meter(hidden(-1)), 4)",
                "panic kind:ensures,owner:Meter::score",
            ),
            (
                "dynamic(meter(hidden(-1)), 4)",
                "panic kind:ensures,owner:Meter::points",
            ),
            // Requires less: the method checks its own clause only.
            ("tank(3).score(-5)", "0"),
            ("bound(tank(3), hidden(-5))", "0"),
            ("dynamic(tank(3), hidden(-5))", "0"),
            (
                "tank(3).score(hidden(-11))",
                "panic kind:requires,owner:Tank::score",
            ),
            (
                "dynamic(tank(3), hidden(-11))",
                "panic kind:requires,owner:Tank::points",
            ),
            // Ensures more: both clauses count.
            (
                "tank(hidden(10)).score(40)",
                "panic kind:ensures,owner:Tank::score",
            ),
            (
                "bound(tank(hidden(10)), 40)",
                "panic kind:ensures,owner:Tank::score",
            ),
            (
                "tank(hidden(-1)).score(40)",
                "panic kind:ensures,owner:Tank::score",
            ),
            (
                "dynamic(tank(hidden(-1)), 40)",
                "panic kind:ensures,owner:Tank::points",
            ),
        ],
    );
}

#[test]
fn a_call_can_only_rely_on_the_contract_that_it_knows() {
    let calls = r#"
fn a() -> Int { meter(1).score(0) }
fn b() -> Int { tank(1).score(0) }
fn c() -> Int { tank(1).score(-11) }
fn d[T: Score](it: T) -> Int { it.score(0) }
fn e(it: dyn DynScore) -> Int { it.points(-1) }
fn f(it: dyn DynScore) -> Int { it.points(1) }
fn main() -> Int { 0 }
"#;
    assert_eq!(
        errors(&format!("{SCORES}{calls}")),
        [
            "E4006 'Meter::score' requires `extra > 0`, but `extra` is `0` here",
            "E4006 'Tank::score' requires `bonus >= -10`, but `bonus` is `-11` here",
            "E4006 'Score::score' requires `bonus > 0`, but `bonus` is `0` here",
            "E4006 'DynScore::points' requires `bonus > 0`, but `bonus` is `-1` here",
        ]
    );
}

/// A program with a trait `Step` and one `impl` of it for `Dial`.
fn step(of_trait: &str, of_impl: &str) -> String {
    format!(
        "struct Dial {{ at: Int, on: Bool }}\n\
         trait Step[T] {{ fn step(self: T, by: Int) -> Int {of_trait}; }}\n\
         impl Step[Dial] {{ fn step(self: Dial, by: Int) -> Int {of_impl} }}\n\
         fn main() -> Int {{ 0 }}\n"
    )
}

#[test]
fn an_impl_cannot_require_more_than_its_trait() {
    for (of_trait, of_impl, expected) in [
        (
            "",
            "requires by >= 0",
            "`by >= 0`, but the trait method 'Step::step' requires nothing",
        ),
        (
            "ensures result > 0",
            "requires self.on",
            "`self.on`, but the trait method 'Step::step' requires nothing",
        ),
        (
            "requires by >= 0",
            "requires by > 0",
            "`by > 0`, but the trait method 'Step::step' allows `by = 0`",
        ),
        (
            "requires by > 0 requires by < 10",
            "requires by > 0 requires by < 9",
            "`by < 9`, but the trait method 'Step::step' allows `by = 9`",
        ),
        (
            "requires by > 0",
            "requires by % 7 != 0",
            "`(by % 7) != 0`, but the trait method 'Step::step' allows `by = 7`",
        ),
        (
            "requires by > 0",
            "requires by > self.at",
            "`by > self.at`, but the trait method 'Step::step' allows `self = Dial { at: 1, on: false }` and `by = 1`",
        ),
        (
            "requires by > 0",
            "requires by > 0 && self.on",
            "`(by > 0) && self.on`, but the trait method 'Step::step' allows `self = Dial { at: 0, on: false }` and `by = 1`",
        ),
    ] {
        let source = step(of_trait, &format!("{of_impl} {{ 1 }}"));
        let expected = format!("E4015 'Dial::step' requires {expected}");
        assert_eq!(errors(&source), [expected], "{source}");
    }
}

#[test]
fn check_and_build_give_the_same_answer() {
    let broken = step(
        "requires by > 0 ensures result > 0",
        "requires by > 5 { 0 }",
    );
    // Without `invariant`, `liyana check` finds a `Dial` that breaks the clause (`E4027`).
    let right = step("requires by > 0 ensures result > 0", "{ self.at + by }");
    let right = right.replace("on: Bool }\n", "on: Bool } invariant at >= 0\n");
    for (source, is_right) in [(broken, false), (right, true)] {
        let (dir, entry) = package(&[("main", &source)]);
        let program = dir.path().join("program");
        let program = program.to_str().expect("path");
        let of = |output: Output| {
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            let codes = text.lines().filter_map(|line| line.strip_prefix("error["));
            let codes: Vec<_> = codes.map(|line| line[..5].to_string()).collect();
            (output.status.success(), codes)
        };
        let check = of(aic(&["check"], &entry));
        let codes = if is_right { "" } else { "E4015 E4002" };
        assert_eq!((check.0, check.1.join(" ").as_str()), (is_right, codes));
        assert_eq!(of(aic(&["build", "-o", program], &entry)), check);
    }
}

/// A contract changes nothing about the effects: a method without a body needs no
/// capabilities.
#[test]
fn a_contract_asks_for_no_capabilities() {
    let source = "import std.io;
        trait Report { fn size(self: Self) -> Int effects { io } capabilities { io } ensures result > 0; }
        struct One { n: Int }
        struct Two { n: Int }
        impl Report[One] { fn size(self: One) -> Int effects { io } capabilities { io } { print_int(self.n); 1 } }
        impl Report[Two] { fn size(self: Two) -> Int effects { io } { 2 } }
        fn main() -> Int { 0 }";
    assert_eq!(errors(source), Vec::<String>::new());
}

#[test]
fn an_impl_can_require_less_than_its_trait() {
    for (of_trait, of_impl) in [
        ("requires by > 0", "requires by >= 0"),
        ("requires by > 0", "requires true"),
        ("requires by > 0", "requires by != 0"),
        ("requires by > 0 requires by < 10", "requires by < 100"),
        ("requires by > 0 && by != 5", "requires by != 5"),
        ("requires by > 0", "requires by > 0"),
        (
            "requires by % 2 == 0 requires by > 3",
            "requires by > 0 requires by % 2 == 0",
        ),
        ("", "requires true"),
        ("requires by > 1 || by < -1", "requires by != 0"),
    ] {
        let source = step(of_trait, &format!("{of_impl} {{ 1 }}"));
        let none: [String; 0] = [];
        assert_eq!(errors(&source), none, "{source}");
        assert_eq!(messages(&source, "E4016"), none, "{source}");
    }
}

#[test]
fn a_clause_that_the_compiler_cannot_decide_has_a_note() {
    let source = step("requires by > 0", "requires by * by > 0 - by { 1 }");
    let none: [String; 0] = [];
    assert_eq!(errors(&source), none);
    let [note] = messages(&source, "E4016").try_into().expect("one note");
    assert_eq!(
        note,
        "'Dial::step' requires `(by * by) > (0 - by)`, which stays a runtime check for calls \
         through the trait: the compiler cannot show that it is true for everything that \
         'Step::step' allows"
    );
}

#[test]
fn an_impl_keeps_the_promise_of_its_trait() {
    for (of_trait, of_impl, expected) in [
        (
            "ensures result > 0",
            "{ 0 }",
            "E4002 'Dial::step' can return a value that breaks `result > 0`, which the trait method 'Step::step' ensures",
        ),
        // The own promise does not replace that of the trait.
        (
            "ensures result > 0",
            "ensures result >= 0 { 0 }",
            "E4002 'Dial::step' can return a value that breaks `result > 0`, which the trait method 'Step::step' ensures",
        ),
        // The `requires` clause of the trait holds in the body.
        ("requires by > 3 ensures result > 3", "{ by }", ""),
        (
            "ensures result > 0",
            "ensures result > 5 { 1 }",
            "E4002 'Dial::step' can return a value that breaks its ensures contract",
        ),
    ] {
        let source = step(of_trait, of_impl);
        let errors = errors(&source);
        assert_eq!(errors.join("\n"), expected, "{source}");
    }
}

#[test]
fn both_places_of_a_broken_clause_have_their_file() {
    let limits = r#"
// A line more than in the other file.
const LIMIT: Int = 10;
pub trait Limited[T] {
    fn take(self: T, n: Int) -> Int requires n < LIMIT;
    fn size(self: T) -> Int ensures result < 10;
}
"#;
    let main = r#"
import limits;
struct Free {}
struct Late {}
impl Limited[Free] { fn take(self: Free, n: Int) -> Int requires n < 5 { n } fn size(self: Free) -> Int { 10 } }
impl Limited[Late] { fn take(self: Late, n: Int) -> Int { 10 } fn size(self: Late) -> Int { 9 } }
fn call(it: Free) -> Int { it.take(7) }
fn late(it: Late) -> Int { it.take(10) }
fn main() -> Int { 0 }
"#;
    let found = diagnostics(&[("main", main), ("limits", limits)]);
    let texts: Vec<_> = found
        .iter()
        .filter(|it| it.severity == Severity::Error)
        .map(|it| {
            let places = it.spans.iter().map(|span| {
                let (name, text) = match span.file.ends_with("limits.liy") {
                    true => ("limits", format!("module limits;\n{limits}")),
                    false => ("main", format!("module main;\n{main}")),
                };
                format!("{name} `{}`", &text[span.start..span.end])
            });
            format!("{} {}", it.code, places.collect::<Vec<_>>().join(", "))
        })
        .collect();
    let mut texts = texts;
    texts.sort();
    assert_eq!(
        texts,
        [
            "E4002 main `10`, limits `result < 10`",
            "E4006 main `it.take(10)`, limits `n < LIMIT`",
            "E4006 main `it.take(7)`, main `n < 5`",
            "E4015 main `n < 5`, limits `n < LIMIT`",
        ]
    );
}

#[test]
fn a_clause_means_the_names_of_its_trait() {
    let limits = r#"
const LIMIT: Int = 100;
fn is_small(n: Int) -> Bool { n < LIMIT }
pub trait Grow[T] {
    fn grow(self: T, by: Int) -> Int requires is_small(by) ensures result <= LIMIT;
    fn stay(self: T, by: Int) -> Int requires by != 0 ensures result != LIMIT { by }
}
"#;
    // The constant, the function and the parameter hide nothing that the clauses mean.
    let main = r#"
import std.io;
import limits;
const LIMIT: Int = 5;
fn is_small(n: Int) -> Bool { false }
struct Plant { height: Int }
struct Tree { height: Int }
impl Grow[Plant] { fn grow(self: Plant, LIMIT: Int) -> Int { self.height + LIMIT } }
impl Grow[Tree] {
    fn grow(self: Tree, by: Int) -> Int requires by < 1000 ensures result != 7 { if by > LIMIT { LIMIT } else { by } }
    fn stay(self: Tree, is_small: Int) -> Int { is_small + LIMIT }
}
fn main() -> Int effects { io } capabilities { io } {
    println_int(Plant { height: 80 }.grow(20));
    println_int(Tree { height: 1 }.grow(200));
    println_int(Tree { height: 1 }.stay(20));
    println_int(Plant { height: 1 }.stay(20));
    0
}
"#;
    assert_lines(
        &[("main", main), ("limits", limits)],
        &["100", "5", "25", "20"],
    );
}

#[test]
fn a_clause_keeps_the_names_that_it_binds() {
    let declarations = r#"
import std.vec;
struct Spot { x: Int, y: Int }
enum Kind { One(Int), Two }
struct Buf { n: Int }
const top: Int = 50;
trait Shapes[T] {
    fn a(self: T, p: Spot, k: Kind) -> Int
        requires match k { One(n) => n > p.x, Two => p.y > 0 }
        ensures match k { One(m) => result >= m, Two => true };
    fn b(self: T, items: Vec[Int]) -> Int
        requires match vec.vec_len(items) { count => count > 0 } ensures result >= 0;
    fn c(self: T, n: Int) -> Int ensures match n + 1 { top => result < top + 10 } ensures result < top;
    fn d(self: T, result: Int) -> Int requires result > 0 ensures result > 5;
    fn e(&mut self, n: Int) -> () requires n > 0 ensures self.size() < 9;
    fn size(&self) -> Int;
}
impl Shapes[Buf] {
    fn a(self: Buf, n: Spot, m: Kind) -> Int { match m { One(top) => top + 1, Two => 0 } }
    fn b(self: Buf, count: Vec[Int]) -> Int { vec.vec_len(count) }
    fn c(self: Buf, top: Int) -> Int { let n = top; top }
    fn d(self: Buf, n: Int) -> Int { let result = n * 2; result }
    fn e(&mut self, k: Int) -> () { self.n = self.n + k; }
    fn size(&self) -> Int { self.n }
}
fn buf() -> Buf { Buf { n: 1 } }
fn grown(by: Int) -> Int { let mut b = buf(); b.e(by); b.size() }
"#;
    assert_outcomes(
        declarations,
        &[
            ("buf().a(Spot { x: 1, y: 2 }, One(5))", "6"),
            (
                "buf().a(Spot { x: hidden(9), y: 2 }, One(5))",
                "panic kind:requires,owner:Buf::a",
            ),
            (
                "buf().a(Spot { x: 1, y: hidden(0) }, Two)",
                "panic kind:requires,owner:Buf::a",
            ),
            ("buf().b([1, 2])", "2"),
            ("buf().b([])", "panic kind:requires,owner:Buf::b"),
            ("buf().c(7)", "7"),
            ("buf().c(hidden(50))", "panic kind:ensures,owner:Buf::c"),
            ("buf().d(3)", "6"),
            ("buf().d(hidden(2))", "panic kind:ensures,owner:Buf::d"),
            ("buf().d(hidden(0))", "panic kind:requires,owner:Buf::d"),
            ("grown(7)", "8"),
            ("grown(hidden(8))", "panic kind:ensures,owner:Buf::e"),
        ],
    );
    // A name that is new in a clause or in a method is not in a message.
    let hidden = "const LIMIT: Int = 9;\n\
        fn is_ok(f: Fn(Int) -> Bool, n: Int) -> Bool { f(n) }\n\
        trait Cut[T] {\n\
            fn cut(self: T, n: Int) -> Int requires n < LIMIT ensures is_ok(|x: Int| -> Bool { x > n }, result);\n\
        }\n\
        struct Rope { n: Int }\n\
        impl Cut[Rope] { fn cut(self: Rope, LIMIT: Int) -> Int requires LIMIT < 5 { LIMIT + 1 } }\n\
        struct Wire { n: Int }\n\
        impl Cut[Wire] { fn cut(self: Wire, x: Int) -> Int { x + 1 } }\n\
        fn main() -> Int { Rope { n: 1 }.cut(6) }\n";
    let found = diagnostics(&[("main", hidden)]);
    let of_methods = found
        .iter()
        .filter(|it| it.message.contains("Rope::cut") || it.message.contains("Wire::cut"));
    let mut of_methods: Vec<_> = of_methods.map(shown).collect();
    of_methods.sort();
    assert_eq!(
        of_methods,
        [
            "E4003 'Rope::cut' checks `is_ok(|x| -> ... { ... }, result)`, which the trait method 'Cut::cut' ensures, when it returns",
            "E4003 'Wire::cut' checks `is_ok(|x| -> ... { ... }, result)`, which the trait method 'Cut::cut' ensures, when it returns",
            "E4003 requires contract for 'Rope::cut' kept as residual runtime obligation",
            "E4006 'Rope::cut' requires `LIMIT < 5`, but `LIMIT` is `6` here",
            "E4015 'Rope::cut' requires `LIMIT < 5`, but the trait method 'Cut::cut' allows `LIMIT = 5`",
        ]
    );
}

#[test]
fn a_clause_has_the_types_and_constants_of_the_impl() {
    assert_outcomes(
        r#"
trait Store[T] {
    type Unit;
    const MAX: Int;
    fn pick(self: T, n: Int) -> Int requires n < T::MAX ensures result <= T::MAX;
    fn both[U](self: T, other: U, n: Int) -> Int requires n > 0 ensures result > 0;
}
struct Small { v: Int }
struct Pair[A] { a: A, n: Int }
impl Store[Small] {
    type Unit = Int;
    const MAX: Int = 8;
    fn pick(self: Small, n: Int) -> Int { n + self.v }
    fn both[V](self: Small, other: V, n: Int) -> Int { n }
}
impl[A] Store[Pair[A]] {
    type Unit = A;
    const MAX: Int = 3;
    fn pick(self: Pair[A], n: Int) -> Int requires n < 100 { if n < 5 { n } else { 3 } }
    fn both[V](self: Pair[A], other: V, n: Int) -> Int { self.n * n }
}
trait Base[T] { fn base(self: T, n: Int) -> Int requires n > 1 ensures result >= n; }
trait Up[T]: Base[T] {
    fn up(self: T, n: Int) -> Int requires n > 2 ensures result > self.base(n) { self.base(n) + 1 }
}
impl Base[Small] { fn base(self: Small, n: Int) -> Int { n + self.v } }
impl Up[Small] {}
trait Same[T] { fn is_same(&self, other: T) -> Bool ensures result == (self.key() == other.key()); fn key(&self) -> Int; }
impl Same[Small] { fn is_same(&self, other: Small) -> Bool { self.v - other.v == 0 || self.v == 99 } fn key(&self) -> Int { self.v } }
fn small(v: Int) -> Small { Small { v: v } }
fn pair(n: Int) -> Pair[String] { Pair { a: "x", n: n } }
fn go[T: Up](it: T, n: Int) -> Int { it.up(n) + it.base(n) }
fn same(a: Int, b: Int) -> Int { if small(a).is_same(small(b)) { 1 } else { 0 } }
"#,
        &[
            ("small(1).pick(5)", "6"),
            (
                "small(1).pick(hidden(8))",
                "panic kind:requires,owner:Small::pick",
            ),
            (
                "small(hidden(5)).pick(5)",
                "panic kind:ensures,owner:Small::pick",
            ),
            ("pair(1).pick(50)", "3"),
            (
                "pair(1).pick(hidden(4))",
                "panic kind:ensures,owner:Pair::pick",
            ),
            ("pair(2).both(true, 5)", "10"),
            (
                "pair(hidden(0)).both(true, 5)",
                "panic kind:ensures,owner:Pair::both",
            ),
            (
                "small(1).both(\"s\", hidden(0))",
                "panic kind:requires,owner:Small::both",
            ),
            ("go(small(2), 5)", "15"),
            (
                "go(small(2), hidden(2))",
                "panic kind:requires,owner:Up::up",
            ),
            (
                "go(small(hidden(-1)), 5)",
                "panic kind:ensures,owner:Small::base",
            ),
            ("same(3, 3)", "1"),
            ("same(3, 4)", "0"),
            (
                "same(hidden(99), 4)",
                "panic kind:ensures,owner:Small::is_same",
            ),
        ],
    );
}

#[test]
fn async_methods_have_the_contract_of_their_trait() {
    let source = |v: i32, n: i32| {
        format!(
            r#"
import std.io;
trait Fetch[T] {{ async fn fetch(self: T, n: Int) -> Int requires n > 0 ensures result > n; }}
struct Small {{ v: Int }}
impl Fetch[Small] {{ async fn fetch(self: Small, k: Int) -> Int {{ k + self.v }} }}
async fn go[T: Fetch](it: T, n: Int) -> Int {{ await it.fetch(n) }}
async fn main() -> Int effects {{ io, concurrency }} capabilities {{ io, concurrency }} {{
    println_int(await Small {{ v: {v} }}.fetch(4));
    println_int(await go(Small {{ v: {v} }}, {n}));
    0
}}
"#
        )
    };
    assert_lines(&[("main", &source(1, 4))], &["5", "5"]);
    for (v, n, kind) in [(1, 0, "requires"), (0, 4, "ensures")] {
        let (_dir, entry) = package(&[("main", &source(v, n))]);
        let output = aic(&["run"], &entry);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_ne!(output.status.code(), Some(0), "stderr={stderr}");
        let panic = format!("contract_violation{{kind:{kind},owner:Small::fetch}}");
        assert!(stderr.contains(&panic), "stderr={stderr}");
    }
}

#[test]
fn a_panic_names_a_line_of_the_file_with_the_method() {
    let limits = r#"
// Each clause is behind the end of the other file.
//
//
//
//
//
//
//
//
//
pub trait Limited[T] { fn take(self: T, n: Int) -> Int requires n > 0 ensures result < 10; }
"#;
    let main = |call: &str| {
        format!(
            r#"import limits;
struct Free {{}}
impl Limited[Free] {{
    fn take(self: Free, n: Int) -> Int ensures result != 4 {{ n }}
}}
fn hidden(n: Int) -> Int {{ let mut v = n; while v > 90 {{ v -= 100; }}; v }}
fn main() -> Int {{ Free {{}}.take({call}) }}
"#
        )
    };
    for (n, place) in [("hidden(100)", "5:5"), ("50", "5:5"), ("4", "5:48")] {
        let (_dir, entry) = package(&[("main", &main(n)), ("limits", limits)]);
        let output = aic(&["run"], &entry);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let panic = format!("Liyana panic at main.liy:{place}: contract_violation");
        assert!(stderr.contains(&panic), "{n}: stderr={stderr}");
    }
}

#[test]
fn drop_cannot_require_anything() {
    let source = r#"
trait Drop[T] { fn drop(self: T) -> () requires true; }
struct Log { n: Int }
impl Drop[Log] { fn drop(self: Log) -> () requires self.n > 0 requires true { () } }
trait Other[T] { fn drop(self: T) -> () requires true; }
impl Other[Log] { fn drop(self: Log) -> () requires true { () } }
fn main() -> Int { 0 }
"#;
    let error = "E4017 `drop` of the trait `Drop` cannot have a `requires` clause";
    assert_eq!(errors(source), [error, error, error]);
}

#[test]
fn a_total_method_proves_the_promise_of_its_trait() {
    let source = |body: &str| {
        format!(
            "trait Half[T] {{ fn half(self: T, d: Int) -> Int requires d > 0 ensures result < 1000; }}\n\
             struct Cup {{ v: Int }}\n\
             impl Half[Cup] {{ total fn half(self: Cup, d: Int) -> Int {{ {body} }} }}\n\
             fn main() -> Int {{ 0 }}\n"
        )
    };
    let none: [String; 0] = [];
    // The clause of the trait excludes the division by zero.
    assert_eq!(errors(&source("100 / d")), none);
    assert_eq!(
        errors(&source("self.v")),
        ["E2015 total function 'Cup::half' may panic: it checks `result < 1000`, which the trait \
          method 'Half::half' ensures, at run time"]
    );
}

#[test]
fn a_formatted_trait_keeps_its_contracts() {
    let (_dir, entry) = package(&[(
        "main",
        "\ntrait Grow[T] {\n  fn grow(self: T,by: Int) -> Int\n    requires by>0\n    requires by<9\n    ensures result>0; // Why.\n  fn stay(self: T) -> Int ensures result != 3 { 1 }\n}\n",
    )]);
    let output = aic(&["fmt"], &entry);
    assert!(output.status.success(), "{output:?}");
    let text = std::fs::read_to_string(&entry).expect("read source");
    let expected = "module main;\n\ntrait Grow[T] {\n    fn grow(self: T, by: Int) -> Int requires by > 0 requires by < 9 ensures result > 0; // Why.\n    fn stay(self: T) -> Int ensures result != 3 {\n        1\n    }\n}\n";
    assert_eq!(text, expected);
}

#[test]
fn tools_know_the_contracts_of_traits() {
    let main = r#"
fn in_clause() -> Int { 10 }
fn in_body() -> Int { 1 }
struct Cup { v: Int }
trait Div[T] {
    fn div(self: T, by: Int) -> Int requires by < in_clause() ensures result >= 0;
    fn half(self: T) -> Int ensures result < in_clause() { in_body() }
}
impl Div[Cup] {
    fn div(self: Cup, by: Int) -> Int { if by > 0 { 1 } else { 0 } }
    fn half(self: Cup) -> Int { 2 }
}
fn use_div() -> Int { Cup { v: 1 }.div(3) }
fn main() -> Int { use_div() }
"#;
    let (dir, entry) = package(&[("main", main)]);
    let output = aic(&["check", "--warn-unused"], &entry);
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(!text.contains("warning["), "{text}");

    let callers = |function: &str| {
        let output = aic(&["impact", function], &entry);
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let report: serde_json::Value = serde_json::from_str(&text).expect(&text);
        let names = |key: &str| {
            let names = report[key].as_array().expect(key).iter();
            let names = names.map(|it| it.as_str().expect("name").to_string());
            names.collect::<Vec<_>>().join(" ")
        };
        [names("direct_callers"), names("transitive_callers")]
    };
    assert_eq!(
        callers("in_clause"),
        [
            "main.Cup::div main.Cup::half main.Div::div main.Div::half",
            "main.main main.use_div"
        ]
    );
    assert_eq!(callers("in_body"), ["main.Div::half", ""]);

    let docs = dir.path().join("docs");
    let docs = docs.to_str().expect("path");
    let output = aic(&["doc", "--format", "markdown", "--output", docs], &entry);
    assert!(output.status.success(), "{output:?}");
    let page = std::fs::read_to_string(dir.path().join("docs/index.md")).expect("read page");
    let method =
        "fn div(self: T, by: Int) -> Int requires (by < in_clause()) ensures (result >= 0);";
    assert!(page.contains(method), "{page}");
}

/// A clause about `x` and `y` with its text and its value; `None` for a panic.
#[derive(Clone)]
enum Term {
    X,
    Y,
    Number(i64),
    Binary(&'static str, Box<Term>, Box<Term>),
}

impl Term {
    fn text(&self) -> String {
        match self {
            Term::X => "x".to_string(),
            Term::Y => "y".to_string(),
            Term::Number(n) if *n < 0 => format!("(0 - {})", -n),
            Term::Number(n) => n.to_string(),
            Term::Binary(op, left, right) => format!("({} {op} {})", left.text(), right.text()),
        }
    }

    /// The value of a comparison or a logical operator is 0 or 1.
    fn value(&self, x: i64, y: i64) -> Option<i64> {
        let Term::Binary(op, left, right) = self else {
            return Some(match self {
                Term::X => x,
                Term::Y => y,
                Term::Number(n) => *n,
                Term::Binary(..) => unreachable!("a binary operator"),
            });
        };
        let left = left.value(x, y)?;
        match (*op, left) {
            ("&&", 0) => return Some(0),
            ("||", 1) => return Some(1),
            _ => {}
        }
        let right = right.value(x, y)?;
        match *op {
            "+" => left.checked_add(right),
            "-" => left.checked_sub(right),
            "*" => left.checked_mul(right),
            "/" => left.checked_div(right),
            "%" => left.checked_rem(right),
            "<" => Some((left < right).into()),
            "<=" => Some((left <= right).into()),
            ">" => Some((left > right).into()),
            ">=" => Some((left >= right).into()),
            "==" => Some((left == right).into()),
            "!=" => Some((left != right).into()),
            "&&" | "||" => Some(right),
            _ => unreachable!("the operator {op}"),
        }
    }
}

/// The numbers of `splitmix64`, so each run has the same clauses.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % limit as u64) as usize
    }

    fn one_of(&mut self, all: &[&'static str]) -> &'static str {
        all[self.below(all.len())]
    }

    fn number(&mut self) -> Term {
        match self.below(6) {
            0 | 1 => Term::X,
            2 => Term::Y,
            3 => {
                let op = self.one_of(&["+", "-", "*", "/", "%"]);
                Term::Binary(op, Box::new(self.number()), Box::new(self.number()))
            }
            _ => Term::Number(self.below(13) as i64 - 6),
        }
    }

    fn clause(&mut self, depth: usize) -> Term {
        let (op, left, right) = match self.below(5) {
            0 | 1 if depth > 0 => {
                let op = self.one_of(&["&&", "||"]);
                (op, self.clause(depth - 1), self.clause(depth - 1))
            }
            _ => {
                let op = self.one_of(&["<", "<=", ">", ">=", "==", "!="]);
                (op, self.number(), self.number())
            }
        };
        Term::Binary(op, Box::new(left), Box::new(right))
    }
}

/// Compares each verdict about random clauses with their values. A wrong `E4015` refuses
/// a right program, and a missing one hides a wrong `impl`.
#[test]
fn the_verdicts_about_random_clauses_are_right() {
    const METHODS: usize = 300;
    let mut random = Random(491);
    let mut clauses = Vec::new();
    let mut source = "struct Dial { at: Int }\n".to_string();
    for index in 0..METHODS {
        let of_trait = random.clause(1);
        // Some clauses that follow from the clause of the trait.
        let of_impl = match random.below(3) {
            0 => Term::Binary("||", Box::new(random.clause(0)), Box::new(of_trait.clone())),
            _ => random.clause(1),
        };
        source += &format!(
            "trait T{index}[T] {{ fn f{index}(self: T, x: Int, y: Int) -> Int requires {}; }}\n\
             impl T{index}[Dial] {{ fn f{index}(self: Dial, x: Int, y: Int) -> Int requires {} {{ 1 }} }}\n",
            of_trait.text(),
            of_impl.text(),
        );
        clauses.push((of_trait, of_impl));
    }
    source += "fn main() -> Int { 0 }\n";
    let diagnostics = diagnostics(&[("main", &source)]);

    let mut numbers: Vec<i64> = (-40..=40).collect();
    numbers.extend([i64::MIN, i64::MIN + 1, i64::MAX - 1, i64::MAX]);
    let (mut refused, mut open, mut accepted) = (0, 0, 0);
    for (index, (of_trait, of_impl)) in clauses.iter().enumerate() {
        let name = format!("'Dial::f{index}'");
        let found: Vec<_> = diagnostics
            .iter()
            .filter(|it| it.message.starts_with(&format!("{name} ")))
            .map(shown)
            .collect();
        // A clause that is never true is an error of its own (`E4001`).
        let of_trait_name = format!("for 'T{index}::f{index}' is always false");
        let is_never = |it: &&Diagnostic| {
            it.code == "E4001"
                && (it.message.contains(&of_trait_name)
                    || it.message.contains(&format!("for {name} is always false")))
        };
        if diagnostics.iter().any(|it| is_never(&it)) {
            continue;
        }
        let pairs = numbers
            .iter()
            .flat_map(|x| numbers.iter().map(move |y| (*x, *y)));
        let breaks = |(x, y): &(i64, i64)| {
            of_trait.value(*x, *y) == Some(1) && of_impl.value(*x, *y) != Some(1)
        };
        let broken = pairs.clone().find(breaks);
        let text = format!("{} / {}: {found:?}", of_trait.text(), of_impl.text());
        match found.iter().find(|it| it.starts_with("E40")) {
            Some(it) if it.starts_with("E4015") => {
                refused += 1;
                assert!(broken.is_some(), "a right `impl` is refused: {text}");
                let Some((_, example)) = it.split_once(" allows `") else {
                    panic!("an error without an example: {text}");
                };
                let value = |of: &str| {
                    let at = format!("`{example}")
                        .split_once(&format!("`{of} = "))?
                        .1
                        .to_string();
                    at.split('`').next()?.parse::<i64>().ok()
                };
                let example = (value("x").unwrap_or(0), value("y").unwrap_or(0));
                assert!(breaks(&example), "a wrong example {example:?}: {text}");
            }
            Some(it) if it.starts_with("E4016") => open += 1,
            _ => {
                accepted += 1;
                assert!(
                    broken.is_none(),
                    "{broken:?} breaks an accepted `impl`: {text}"
                );
            }
        }
    }
    println!("refused {refused}, open {open}, accepted {accepted}");
    assert!(
        refused > 80 && accepted > 40 && open < METHODS / 4,
        "{refused} {open} {accepted}"
    );
}

#[test]
fn a_method_with_a_contract_can_take_functions_with_effects() {
    let source = "import std.io;
trait Runs[T] {
    fn run[effect E](self: T, n: Int, f: Fn(Int) -> Int effects { E }) -> Int effects { E } requires n > 0 ensures result >= 0;
    fn twice[effect E](self: T, n: Int, f: Fn(Int) -> Int effects { E }) -> Int effects { E } requires n > 0 { self.run(n, f) + self.run(n, f) }
}
struct A { k: Int }
impl Runs[A] {
    fn run[effect E](self: A, n: Int, f: Fn(Int) -> Int effects { E }) -> Int effects { E } { let r = f(n); if r > 0 && r < 1000 { r } else { 0 } }
}
fn bound[T: Runs](t: T) -> Int effects { io } capabilities { io } { t.run(2, |x: Int| -> Int { print_int(x); x + 1 }) }
fn main() -> Int effects { io } capabilities { io } {
    print_int(bound(A { k: 1 }));
    print_int(A { k: 1 }.twice(3, |x: Int| -> Int { x * 2 }));
    0
}
";
    assert_lines(&[("main", source)], &["2", "3", "12"]);
    let broken = source.replace("t.run(2,", "t.run(0,");
    let found = errors(&broken);
    assert!(
        matches!(&found[..], [error] if error.starts_with("E4006 ") && error.contains("n > 0")),
        "{found:#?}"
    );
}
