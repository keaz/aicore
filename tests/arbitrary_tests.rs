//! `Arbitrary` and `Gen` of `std.testing` (TRAIT-T6, #482): the values that a seed or a
//! list of choices makes, in programs that run under `aic run --check-leaks`, and the
//! diagnostics. `src/property_test_runner.rs` tests how `aic test` uses them.

use std::process::Command;

use aicore::diagnostics::Severity;
use aicore::driver::{run_frontend, run_on_compiler_stack};
use tempfile::tempdir;

mod support;

const PRELUDE: &str = r#"
import std.box;
import std.char;
import std.io;
import std.iterator;
import std.panic;
import std.string;
import std.testing;
import std.traits;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
"#;

fn assert_lines(source: &str, expected: &[&str]) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    std::fs::write(&file, format!("{PRELUDE}{source}")).expect("write source");
    let output = Command::new(support::aic())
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
fn most_numbers_are_small_and_some_are_at_the_edges_of_their_type() {
    assert_lines(
        r#"
/// Whether 3000 values contain all of `wanted`, and how many of them are small ones.
fn see[T: Arbitrary + Eq](name: String, wanted: Vec[T], is_small: Fn(T) -> Bool) -> ()
effects { io } capabilities { io } {
    let mut missing = wanted;
    let mut small = 0;
    for seed in 0..3000 {
        let mut gen = seeded_gen(seed.wrapping_to_u64());
        let value: T = T::arbitrary(&mut gen);
        if is_small(value) { small += 1; };
        let mut still: Vec[T] = [];
        for item in missing { if item != value { still = vec.push(still, item); }; };
        missing = still;
    };
    println_str(f"{name} {missing.len()} {small > 2610 && small < 2790}");
}

fn main() -> Int effects { io } capabilities { io } {
    see::[Int8]("Int8", [127i8, 126i8, 0i8, -127i8, -128i8], |n: Int8| -> Bool { n >= -100i8 && n <= 100i8 });
    see::[UInt8]("UInt8", [0u8, 127u8, 128u8, 129u8, 254u8, 255u8], |n: UInt8| -> Bool { n <= 100u8 });
    see::[Int16](
        "Int16",
        [32767i16, 32766i16, -32767i16, -32768i16, 255i16, 256i16, 257i16, -127i16, -4096i16, 16385i16],
        |n: Int16| -> Bool { n >= -100i16 && n <= 100i16 },
    );
    see::[Int32]("Int32", [2147483647i32, -2147483648i32], |n: Int32| -> Bool { n >= -100i32 && n <= 100i32 });
    see::[Int](
        "Int",
        [9223372036854775807, 9223372036854775806, 0, -9223372036854775807, -9223372036854775808],
        |n: Int| -> Bool { n >= -100 && n <= 100 },
    );
    see::[UInt64]("UInt64", [0u64, 18446744073709551614u64, 18446744073709551615u64], |n: UInt64| -> Bool { n <= 100u64 });
    see::[Int128](
        "Int128",
        [
            170141183460469231731687303715884105727i128,
            170141183460469231731687303715884105726i128,
            -170141183460469231731687303715884105727i128,
            -170141183460469231731687303715884105728i128,
        ],
        |n: Int128| -> Bool { n >= -100i128 && n <= 100i128 },
    );
    see::[UInt128](
        "UInt128",
        [340282366920938463463374607431768211455u128, 340282366920938463463374607431768211454u128],
        |n: UInt128| -> Bool { n <= 100u128 },
    );
    0
}
"#,
        &[
            "Int8 0 true",
            "UInt8 0 true",
            "Int16 0 true",
            "Int32 0 true",
            "Int 0 true",
            "UInt64 0 true",
            "Int128 0 true",
            "UInt128 0 true",
        ],
    );
}

#[test]
fn floats_and_texts_have_edges_too() {
    assert_lines(
        r#"
fn text_of[T: Display](value: T) -> String { f"{value}" }

fn edges[T: Arbitrary + Display](name: String, wanted: Vec[String]) -> ()
effects { io, panic } capabilities { io } {
    let mut missing = wanted;
    for seed in 0..3000 {
        let mut gen = seeded_gen(seed.wrapping_to_u64());
        let text = text_of::[T](Arbitrary::arbitrary::[T](&mut gen));
        assert(!string.contains(text, "inf") && !string.contains(text, "nan"));
        let mut still: Vec[String] = [];
        for item in missing { if item != text { still = vec.push(still, item); }; };
        missing = still;
    };
    println_str(f"{name} {missing.debug()}");
}

fn main() -> Int effects { io, panic } capabilities { io } {
    edges::[Float]("Float", [
        "0.0", "-0.0", "9007199254740992.0", "-9007199254740991.0", "1.7976931348623157e+308",
        "-1.7976931348623157e+308", "2.2250738585072014e-308", "4.9406564584124654e-324",
    ]);
    edges::[Float32]("Float32", [
        "0.0", "-0.0", "3.4028234663852886e+38", "-3.4028234663852886e+38", "1.1754943508222875e-38",
        "1.4012984643248171e-45",
    ]);
    let mut whole = 0;
    let mut wide = [0, 0, 0, 0, 0];
    for seed in 0..3000 {
        let mut gen = seeded_gen(seed.wrapping_to_u64());
        let number = Float::arbitrary(&mut gen);
        if number >= -10000.0 && number <= 10000.0 { whole += 1; };
        let bytes = string.byte_length(f"{Char::arbitrary(&mut gen)}");
        wide[bytes] = wide[bytes] + 1;
    };
    println_bool(whole > 2700);
    let rare = wide[2] + wide[3] + wide[4];
    println_bool(rare > 210 && rare < 390 && wide[2] > 50 && wide[3] > 50 && wide[4] > 50);
    0
}
"#,
        &["Float []", "Float32 []", "true", "true"],
    );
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

/// How many of 3000 numbers are `low`, others, and `high`.
fn count(low: Int, high: Int, next: Fn(RefMut[Gen]) -> Int) -> (Int, Int, Int) effects { panic } {
    let mut lows = 0;
    let mut highs = 0;
    for seed in 0..3000 {
        let mut gen = seeded_gen(seed.wrapping_to_u64());
        let number = next(&mut gen);
        assert(number >= low && number <= high);
        if number == low { lows += 1; };
        if number == high { highs += 1; };
    };
    (lows, 3000 - lows - highs, highs)
}

fn main() -> Int effects { io, panic } capabilities { io } {
    range::[Bool]("Bool", |b: Bool| -> Int { if b { 1 } else { 0 } });
    range::[String]("String", |s: String| -> Int { string.char_count(s) });
    range::[Vec[()]]("Vec", |all: Vec[()]| -> Int { all.len() });
    range::[Option[Bool]]("Option", |b: Option[Bool]| -> Int {
        match b { None => 0, Some(false) => 1, Some(true) => 2 }
    });
    range::[Color]("Color", |c: Color| -> Int { match c { Red => 0, Green => 1, Blue => 2 } });
    // Both ends of `int_in` come often, and the ways of `pick` are all the same.
    let ranges = [
        (1, 500), (-250, 250), (-900, -401), (-20, 1000000),
        (-9223372036854775808, 9223372036854775807),
    ];
    for range in ranges {
        let (low, high) = range;
        let (lows, others, highs) = count(low, high, |gen: RefMut[Gen]| -> Int { gen.int_in(low, high) });
        println_bool(lows > 120 && highs > 120 && others > 1500);
    };
    let (lows, _, highs) = count(0, 499, |gen: RefMut[Gen]| -> Int { gen.pick(500) });
    println_bool(lows < 20 && highs < 20);
    let mut gen = seeded_gen(7u64);
    assert_eq(gen.int_in(5, 5), 5);
    let small = gen.int_in(-9223372036854775808, -9223372036854775806);
    assert(small <= -9223372036854775806);
    0
}
"#,
        &[
            "Bool 0 1",
            "String 0 12",
            "Vec 0 8",
            "Option 0 2",
            "Color 0 2",
            "true",
            "true",
            "true",
            "true",
            "true",
            "true",
        ],
    );
}

/// The values of a type with a condition fulfill it, or making them would panic. The first
/// and the last one come too. The simplest one, which a list without choices makes, is next
/// to the simplest one of the base: 0, or `a` for a `Char`.
#[test]
fn values_of_types_with_a_condition_fulfill_it() {
    assert_lines(
        r#"
type Port = Int where 1 <= self && self <= 65535;
type Debt = Int where self < -5;
type Gap = Int where self < -10 || self > 20 && self != 30;
type Digit = Char where '0' <= self && self <= '9';
type Yes = Bool where self;
type Big = UInt64 where self >= 18446744073709551610u64;
type Wide = Int128 where self > 170141183460469231731687303715884105720i128;
type Tiny = Int8 where self != 0;
type Unit = Float where 0.0 <= self && self <= 1.0;
#[derive(Arbitrary)]
newtype Percent = pub Int where 0 <= self && self <= 100;
#[derive(Arbitrary)]
struct Server { port: Port, load: Percent }

struct Seen { first: Int, low: Int, high: Int }

fn range[T: Arbitrary](name: String, number: Fn(T) -> Int) -> () effects { io } capabilities { io } {
    let mut simple = gen_from_text("");
    let first = number(T::arbitrary(&mut simple));
    let mut gen = seeded_gen(7u64);
    let mut seen = Seen { first: first, low: first, high: first };
    for _ in 0..3000 {
        let next = number(T::arbitrary(&mut gen));
        if next < seen.low { seen.low = next; };
        if next > seen.high { seen.high = next; };
    };
    println_str(f"{name} {seen.first} {seen.low} {seen.high}");
}

fn main() -> Int effects { io, panic } capabilities { io } {
    range::[Port]("Port", |it: Port| -> Int { it });
    range::[Debt]("Debt", |it: Debt| -> Int { it });
    range::[Gap]("Gap", |it: Gap| -> Int { it });
    range::[Digit]("Digit", |it: Digit| -> Int { char.char_to_int(it) });
    range::[Yes]("Yes", |it: Yes| -> Int { if it { 1 } else { 0 } });
    range::[Big]("Big", |it: Big| -> Int { it.wrapping_to_int() });
    range::[Wide]("Wide", |it: Wide| -> Int { (it - 170141183460469231731687303715884105720i128).wrapping_to_int() });
    range::[Tiny]("Tiny", |it: Tiny| -> Int { it });
    range::[Unit]("Unit", |it: Unit| -> Int { if it == 0.0 { 0 } else if it == 1.0 { 2 } else { 1 } });
    range::[Percent]("Percent", |it: Percent| -> Int { it.0 });
    range::[Server]("Server", |it: Server| -> Int { it.port + it.load.0 });
    range::[Option[Port]]("Option", |it: Option[Port]| -> Int { match it { Some(port) => port, None => 0 } });
    0
}
"#,
        &[
            "Port 1 1 65535",
            "Debt -6 -9223372036854775808 -6",
            "Gap -11 -9223372036854775808 9223372036854775807",
            "Digit 57 48 57",
            "Yes 1 1 1",
            "Big -6 -6 -1",
            "Wide 1 1 7",
            "Tiny 1 -128 127",
            "Unit 0 0 2",
            "Percent 0 0 100",
            "Server 1 1 65635",
            "Option 0 0 65535",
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
    // A number has its side first, and then its distance from 0.
    show::[Point]("0 5 1 1");
    show::[Point]("0 100000 1 100");
    show::[Point]("-1 -1 0 -1");
    show::[(Int8, UInt8, Int8, UInt16)]("0 200 200 1 200 200");
    show::[(Int128, UInt128)]("1 0 7 3 5 4");
    show::[(Int128, UInt128)]("1 64 -9223372036854775808 0 64 -1 -1");
    show::[(Int128, Int128)]("1 64 -1 -1 0 64 -1 -1");
    show::[(Float, Float, Float)]("0 3 1 1 0 0 1 100000");
    show::[(Float, Float32)]("0 -1 0 1 -1");
    show::[Vec[Int]]("1 0 3 1 1 3 0 9");
    show::[Result[Int, Char]]("0 0 7");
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
    // A range with both sides has the side and the distance too, other ranges only this.
    for text in ["0", "0 10", "0 99", "1", "1 1", "1 20", "1 99"] {
        let mut gen = gen_from_text(text);
        println_int(gen.int_in(-20, 10));
    };
    let mut gen = gen_from_text("0 1 4 0 1 1 -1");
    println_str(f"{gen.int_in(3, 9)} {gen.int_in(3, 9)} {gen.pick(3)} {gen.bool()} {gen.bool()}");
    println_int(gen.int_in(-9223372036854775808, 9223372036854775807));
    0
}
"#,
        &[
            "(0, false, 'a', 0.0, \"\", [], None, ())",
            "Point { x: 5, y: -1 }",
            "Point { x: 100000, y: -100 }",
            "Point { x: -9223372036854775808, y: 9223372036854775807 }",
            "(127, 200, -128, 200)",
            "(-7, 44)",
            "(-170141183460469231731687303715884105728, 340282366920938463463374607431768211455)",
            "(-170141183460469231731687303715884105728, 170141183460469231731687303715884105727)",
            "(1.5, -0.0, -100000.0)",
            "(1.7976931348623157e+308, -3.4028234663852886e+38)",
            "[3, -3]",
            "Ok(7)",
            "Err('h')",
            "Flat { at: Point { x: -1, y: -1 } }",
            "Empty",
            "Deep(Some(Only(-1, \"b\")))",
            "Nested(Empty)",
            "0",
            "10",
            "10",
            "0",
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
        (
            "#[derive(Arbitrary)] newtype A = Int where self % 2 == 0;",
            &["E1360", "'A'", "fulfill the condition", "impl Arbitrary[A]"],
        ),
        (
            "type A = Int where self % 2 == 0;\n#[property] fn f(a: Vec[A]) -> () {}",
            &["E1258", "'A' has no `Arbitrary`", "impl Arbitrary[A]"],
        ),
        (
            "type A = Int where self % 2 == 0;\n#[derive(Arbitrary)] struct B { a: A }",
            &["E1359", "field 'a'", "impl Arbitrary[A]"],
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
type F = Int where self % 2 == 0;
impl Arbitrary[F] { fn arbitrary(gen: RefMut[Gen]) -> F { F(2 * gen.pick(3)) } }
type G = Int where self > 5;
#[property] fn h(f: F, all: Vec[(F, G)]) -> () {}
";
    assert_eq!(errors(good), Vec::<String>::new());
}
