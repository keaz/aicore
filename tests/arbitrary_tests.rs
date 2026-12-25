//! `Arbitrary` and `Gen` of `std.testing` (TRAIT-T6, #482): the values that a seed or a
//! list of choices makes, in programs that run under `aic run --check-leaks`, and the
//! diagnostics. `src/property_test_runner.rs` tests how `aic test` uses them.

use std::process::Command;

use aicore::diagnostics::Severity;
use aicore::driver::{run_frontend, run_on_compiler_stack};
use tempfile::tempdir;

const PRELUDE: &str = r#"
import std.box;
import std.io;
import std.iterator;
import std.panic;
import std.string;
import std.testing;
import std.traits;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io }; }
"#;

fn assert_lines(source: &str, expected: &[&str]) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    std::fs::write(&file, format!("{PRELUDE}{source}")).expect("write source");
    let output = Command::new(env!("CARGO_BIN_EXE_aic"))
        .args(["run", "--check-leaks"])
        .arg(&file)
        .env("AIC_LEAK_TRACE", "1")
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

/// The errors of a program as `CODE message (help)`.
fn errors(source: &str) -> Vec<String> {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    let source =
        format!("import std.box;\nimport std.testing;\n{source}\nfn main() -> Int {{ 0 }}\n");
    std::fs::write(&path, source).expect("write source");
    let front = run_on_compiler_stack("arbitrary", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    let found = front.diagnostics.iter();
    found
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|it| format!("{} {} ({})", it.code, it.message, it.help.join("; ")))
        .collect()
}

#[test]
fn values_stay_in_their_range_and_reach_all_of_it() {
    assert_lines(
        r#"
#[derive(Eq, Arbitrary)]
enum Color { Red, Green, Blue }

struct Seen { low: Int, high: Int }

fn see(seen: Seen, value: Int) -> Seen {
    Seen {
        low: if value < seen.low { value } else { seen.low },
        high: if value > seen.high { value } else { seen.high },
    }
}

fn range[T: Arbitrary](name: String, number: Fn(T) -> Int) -> () effects { io } capabilities { io } {
    let mut gen = seeded_gen(7u64);
    let first: T = T::arbitrary(&mut gen);
    let start = number(first);
    let mut seen = Seen { low: start, high: start };
    for _ in 0..3000 {
        let value: T = T::arbitrary(&mut gen);
        seen = see(seen, number(value));
    };
    println_str(f"{name} {seen.low} {seen.high}");
}

fn main() -> Int effects { io, panic } capabilities { io } {
    range::[Int]("Int", |n: Int| -> Int { n });
    range::[Int8]("Int8", |n: Int8| -> Int { n as Int });
    range::[Int128]("Int128", |n: Int128| -> Int { if n < 0i128 { -1 } else { 1 } });
    range::[UInt8]("UInt8", |n: UInt8| -> Int { n as Int });
    range::[UInt64]("UInt64", |n: UInt64| -> Int { n.wrapping_to_int() });
    range::[Bool]("Bool", |b: Bool| -> Int { if b { 1 } else { 0 } });
    range::[String]("String", |s: String| -> Int { string.char_count(s) });
    range::[Vec[()]]("Vec", |all: Vec[()]| -> Int { all.len() });
    range::[Option[Bool]]("Option", |b: Option[Bool]| -> Int {
        match b { None => 0, Some(false) => 1, Some(true) => 2 }
    });
    range::[Color]("Color", |c: Color| -> Int { match c { Red => 0, Green => 1, Blue => 2 } });
    let mut gen = seeded_gen(7u64);
    for _ in 0..3000 {
        let number = Float::arbitrary(&mut gen);
        assert(number >= -10000.0 && number <= 10000.0);
        let narrow: Float32 = Arbitrary::arbitrary::[Float32](&mut gen);
        assert(narrow == narrow);
        let letter: Char = Char::arbitrary(&mut gen);
        assert(letter >= ' ' && letter <= '~');
        assert(gen.int_in(5, 5) == 5);
        let small = gen.int_in(-9223372036854775808, -9223372036854775806);
        assert(small <= -9223372036854775806);
    };
    0
}
"#,
        &[
            "Int -100 100",
            "Int8 -100 100",
            "Int128 -1 1",
            "UInt8 0 100",
            "UInt64 0 100",
            "Bool 0 1",
            "String 0 12",
            "Vec 0 8",
            "Option 0 2",
            "Color 0 2",
        ],
    );
}

#[test]
fn the_choices_decide_the_value_and_zero_is_the_simplest() {
    assert_lines(
        r#"
#[derive(Debug, Arbitrary)]
struct Point { x: Int, y: Int }

#[derive(Debug, Arbitrary)]
enum Shape { Deep(Option[Shape2]), Flat { at: Point }, Nested(Box[Shape]), Empty }

#[derive(Debug, Arbitrary)]
enum Shape2 { Only(Int, String) }

fn show[T: Arbitrary + Debug](choices: String) -> () effects { io } capabilities { io } {
    let mut gen = gen_from_text(choices);
    let value: T = T::arbitrary(&mut gen);
    println_str(value.debug());
}

fn main() -> Int effects { io, panic } capabilities { io } {
    show::[(Int, Bool, Char, Float, String, Vec[Int], Option[Int], ())]("");
    show::[Point]("5 101");
    show::[Point]("100 200");
    show::[Point]("-1");
    show::[Vec[Int]]("1 3 1 103 0 9");
    show::[Result[Int, Char]]("0 7");
    show::[Result[Int, Char]]("1 7");
    for i in 0..4 { show::[Shape](f"{i} 1 1 1 1 1"); };
    // The same seed makes the same values, and the choices of one run make them again.
    let mut one = seeded_gen(77u64);
    let mut two = gen_from_text("seed 77");
    let first: Vec[Point] = Arbitrary::arbitrary::[Vec[Point]](&mut one);
    let second: Vec[Point] = Arbitrary::arbitrary::[Vec[Point]](&mut two);
    assert_eq(first.debug(), second.debug());
    let mut choices = "";
    for choice in one.choices { choices = f"{choices} {choice}"; };
    let mut again = gen_from_text(choices);
    let third: Vec[Point] = Arbitrary::arbitrary::[Vec[Point]](&mut again);
    assert_eq(first.debug(), third.debug());
    // Wide ranges: the order is 0 or the nearest number, up, and then down.
    for text in ["0", "10", "11", "31", "99"] {
        let mut gen = gen_from_text(text);
        println_int(gen.int_in(-20, 10));
    };
    let mut gen = gen_from_text("0 1 4 0 1 -1");
    println_str(f"{gen.int_in(3, 9)} {gen.int_in(3, 9)} {gen.pick(3)} {gen.bool()} {gen.bool()}");
    println_int(gen.int_in(-9223372036854775808, 9223372036854775807));
    0
}
"#,
        &[
            "(0, false, 'a', 0.0, \"\", [], None, ())",
            "Point { x: 5, y: -1 }",
            "Point { x: 100, y: -100 }",
            "Point { x: -100, y: 0 }",
            "[3, -3]",
            "Ok(7)",
            "Err('h')",
            "Flat { at: Point { x: 1, y: 1 } }",
            "Empty",
            "Deep(Some(Only(1, \"ba\")))",
            "Nested(Empty)",
            "0",
            "10",
            "-1",
            "-20",
            "-20",
            "3 4 2 false true",
            "-9223372036854775808",
        ],
    );
}

#[test]
fn values_of_recursive_types_end() {
    assert_lines(
        r#"
#[derive(Arbitrary)]
enum Tree { Leaf(Int), Node(Box[Tree], Box[Tree]) }

#[derive(Arbitrary)]
struct Dir { name: String, dirs: Vec[Dir] }

#[derive(Arbitrary)]
struct Link { next: Option[Box[Link]], pair: Option[(Int, Box[Link])] }

/// Its own generator always asks for one more, so only the end of the choices ends it.
enum Long { End, More(Box[Long]) }
impl Arbitrary[Long] {
    fn arbitrary(gen: RefMut[Gen]) -> Long {
        if gen.pick(1000000) == 0 { Long::End } else { More(new_box(Long::arbitrary(gen))) }
    }
}

fn larger(a: Int, b: Int) -> Int { if a > b { a } else { b } }
fn tree(it: Tree) -> Int {
    match it { Leaf(_) => 1, Node(a, b) => 1 + larger(tree(*a), tree(*b)) }
}
fn dir(it: Dir) -> Int {
    let mut most = 0;
    for next in it.dirs { most = larger(most, dir(next)); };
    1 + most
}
fn long(it: Long) -> Int {
    let mut count = 0;
    let mut rest = it;
    loop {
        rest = match rest { More(next) => *next, End => { break; } };
        count += 1;
    };
    count
}

fn main() -> Int effects { io } capabilities { io } {
    let mut gen = seeded_gen(1u64);
    let mut trees = 0;
    let mut dirs = 0;
    for _ in 0..200 {
        trees = larger(trees, tree(Tree::arbitrary(&mut gen)));
        gen.choices = [];
        dirs = larger(dirs, dir(Dir::arbitrary(&mut gen)));
        gen.choices = [];
        let _link = Link::arbitrary(&mut gen);
        gen.choices = [];
    };
    println_int(trees);
    println_int(dirs);
    let mut one = seeded_gen(1u64);
    println_bool(long(Long::arbitrary(&mut one)) <= 2000);
    0
}
"#,
        &["5", "5", "true"],
    );
}

/// Values with a `drop` method: each one runs it once, also when a generator panics in the
/// middle of a value.
#[test]
fn an_impl_of_the_program_goes_first_and_a_panic_leaks_nothing() {
    assert_lines(
        r#"
struct Mark { n: Int }
impl Drop[Mark] {
    fn drop(self: Mark) -> () effects { io } capabilities { io } { print_str(f"-{self.n}"); }
}
impl Arbitrary[Mark] {
    fn arbitrary(gen: RefMut[Gen]) -> Mark {
        let n = gen.pick(6);
        Mark { n: 60 / (5 - n) }
    }
}

#[derive(Arbitrary)]
enum Holds { One(Mark, Box[Mark]), All { marks: Vec[Mark], name: String, last: Option[Mark] } }

fn make(choices: String) -> () effects { io } capabilities { io } {
    let made = catch(|| -> Int {
        let mut gen = gen_from_text(choices);
        let _value: (String, Holds, Mark) = Arbitrary::arbitrary::[(String, Holds, Mark)](&mut gen);
        0
    });
    println_str(match made { Ok(_) => " made", Err(_) => " panic" });
}

fn main() -> Int effects { io, panic } capabilities { io } {
    make("");
    make("1 4 0 0 1 2 3");
    make("1 4 0 0 1 5 3");
    make("0 1 1 1 1 2 0 1 7 0 1 3 4");
    make("0 1 1 1 1 2 1 5");
    make("0 1 1 1 1 2 0 1 7 0 1 3 5");
    let mut panics = 0;
    for seed in 0..300 {
        let made = catch(|| -> Int {
            let mut gen = seeded_gen(seed.wrapping_to_u64());
            let _all: Vec[Vec[Int]] = Arbitrary::arbitrary::[Vec[Vec[Int]]](&mut gen);
            60 / gen.pick(3)
        });
        if made.is_err() { panics += 1; };
    };
    println_bool(panics > 50 && panics < 150);
    0
}
"#,
        &[
            "-12-12-12 made",
            "-15-20-30 made",
            "-15 panic",
            "-15-20-30-60 made",
            "-15-20 panic",
            "-15-20-30 panic",
            "true",
        ],
    );
}

#[test]
fn types_without_a_generator_are_errors() {
    let cases: &[(&str, &[&str])] = &[
        (
            "#[derive(Arbitrary)] struct A { n: Int } invariant n > 0",
            &["E1360", "'A'", "`invariant`", "impl Arbitrary[A]"],
        ),
        (
            "#[derive(Arbitrary)] struct A { next: Box[A] }",
            &["E1360", "no first value", "`Option`"],
        ),
        (
            "#[derive(Arbitrary)] enum A { X(Box[A]), Y { a: Int, b: (Bool, Box[A]) } }",
            &["E1360", "no first value"],
        ),
        (
            "struct B {}\n#[derive(Arbitrary)] struct A { b: Vec[B] }",
            &["E1359", "field 'b'", "impl Arbitrary[B]"],
        ),
        (
            "import std.map;\n#[derive(Arbitrary)] struct A { b: Map[Int, Int] }",
            &["E1359", "field 'b'", "take a `Vec`"],
        ),
        (
            "import std.bytes;\n#[derive(Arbitrary)] struct A { b: Bytes }",
            &["E1359", "field 'b'", "take a `Vec`"],
        ),
        (
            "#[derive(Arbitrary)] struct A { n: Int }\nimpl Arbitrary[A] { fn arbitrary(gen: RefMut[Gen]) -> A { A { n: 1 } } }",
            &["E1351", "Arbitrary"],
        ),
        (
            "struct A { n: Int }\nfn f(gen: RefMut[Gen]) -> A { A::arbitrary(gen) }",
            &["E1218", "'A::arbitrary'", "#[derive(Arbitrary)]"],
        ),
        (
            "#[derive(Arbitrary)] struct P[T] { a: T }\nstruct B {}\nfn f(gen: RefMut[Gen]) -> P[B] { Arbitrary::arbitrary::[P[B]](gen) }",
            &["E1258", "P[B]", "'B'"],
        ),
        (
            "struct A { n: Int }\n#[property] fn f(n: Int, a: (Int, Option[A])) -> () {}",
            &["E1258", "'Tuple[Int, Option[A]]'", "'A' has no `Arbitrary`", "#[derive(Arbitrary)]"],
        ),
        (
            "#[property] fn f(a: Ref[Int]) -> () {}",
            &["E1258", "'Ref[Int]' has no `Arbitrary`"],
        ),
        (
            "#[property] fn f[T: Arbitrary](a: Option[T]) -> () {}",
            &["E1258", "'Option[T]'", "no type for a type parameter"],
        ),
        // The type has an error already.
        (
            "#[property] fn f(a: Nope) -> () {}",
            &["E1228", "'Nope'"],
        ),
        (
            "fn f(gen: RefMut[Gen]) -> Int { gen.int_in(5, 1) }",
            &["E4006", "low <= high"],
        ),
        (
            "fn f(gen: RefMut[Gen]) -> Int { gen.pick(0) }",
            &["E4006", "count > 0"],
        ),
    ];
    for (source, parts) in cases {
        let found = errors(source);
        let [error] = &found[..] else {
            panic!("{source}\nexpected one error, found {found:#?}");
        };
        for part in *parts {
            assert!(error.contains(part), "{source}\nno '{part}' in: {error}");
        }
    }
}

/// The derive for a type is good when an `Option`, a `Vec` or an `impl` ends its values.
#[test]
fn types_with_an_end_have_a_generator() {
    let good = "
#[derive(Arbitrary)] struct A { next: Option[Box[A]], all: Vec[A] }
#[derive(Arbitrary)] enum B { X(Box[B]), Y(C) }
#[derive(Arbitrary)] struct C { b: Result[Box[B], Int], d: D[E] }
#[derive(Arbitrary)] struct D[T] { t: T }
struct E { n: Int }
impl Arbitrary[E] { fn arbitrary(gen: RefMut[Gen]) -> E { E { n: gen.pick(3) } } }
fn f(gen: RefMut[Gen]) -> (A, B, C) { (A::arbitrary(gen), B::arbitrary(gen), C::arbitrary(gen)) }
#[property] fn g(a: A, all: Vec[(B, D[Result[C, E]])]) -> () {}
";
    assert_eq!(errors(good), Vec::<String>::new());
}
