//! Numbers and `Bool` in an f-string (#658). Their texts have no block of their own: the
//! function has room for them on its stack until the text of the f-string is complete.

use std::fs;
use std::process::{Command, Output};

use tempfile::tempdir;

mod support;

fn assert_lines(output: &Output, expected: &[&str], how: &str) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "{how}: {stderr}");
    assert!(output.status.success(), "{how}: {stderr}");
}

/// Every kind of build prints the same.
fn assert_prints(source: &str, expected: &[&str]) {
    let folder = tempdir().expect("a folder");
    let program = folder.path().join("main.liy");
    fs::write(&program, source).expect("write the program");
    let aic = |args: &[&str]| {
        let mut command = Command::new(support::liyana());
        command.args(args).current_dir(folder.path());
        command.output().expect("run aic")
    };
    let mut options = vec![
        &["run"][..],
        &["run", "--release"],
        &["run", "--check-leaks"],
        &["run", "--count-memory"],
    ];
    if cfg!(unix) {
        options.push(&["run", "--asan"]);
    }
    for options in options {
        let output = aic(&[options, &["main.liy"]].concat());
        assert_lines(&output, expected, &format!("{options:?}"));
    }
    let built = aic(&["build", "--debug-info", "main.liy", "-o", "with_debug_info"]);
    let errors = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{errors}");
    let output = Command::new(folder.path().join("with_debug_info")).output();
    assert_lines(&output.expect("run the program"), expected, "--debug-info");
}

#[test]
fn the_smallest_and_the_largest_number_of_each_type() {
    assert_prints(
        r#"
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    let (a, b): (Int8, UInt8) = (-128i8, 255u8);
    println_str(f"{a} {127i8} {0u8} {b}");
    let (a, b): (Int16, UInt16) = (-32768i16, 65535u16);
    println_str(f"{a} {32767i16} {0u16} {b}");
    let (a, b): (Int32, UInt32) = (-2147483648i32, 4294967295u32);
    println_str(f"{a} {2147483647i32} {0u32} {b}");
    let (a, b): (Int, UInt64) = (-9223372036854775808, 18446744073709551615u64);
    println_str(f"{a} {9223372036854775807} {0u64} {b}");
    let a: Int128 = -170141183460469231731687303715884105728i128;
    let b: UInt128 = 340282366920938463463374607431768211455u128;
    println_str(f"{a} {170141183460469231731687303715884105727i128} {0u128} {b}");
    println_str(f"{a}{b}{a}");
    println_str(f"{true}{false} {a < 0i128} {b == 0u128}");
    0
}
"#,
        &[
            "-128 127 0 255",
            "-32768 32767 0 65535",
            "-2147483648 2147483647 0 4294967295",
            "-9223372036854775808 9223372036854775807 0 18446744073709551615",
            "-170141183460469231731687303715884105728 170141183460469231731687303715884105727 0 340282366920938463463374607431768211455",
            "-170141183460469231731687303715884105728340282366920938463463374607431768211455-170141183460469231731687303715884105728",
            "truefalse true false",
        ],
    );
}

/// `aic_rt_float_text` has at most 24 bytes; `tests/runtime/old_numbers.c` checks it for
/// many numbers. These have the most digits.
#[test]
fn floats_with_the_most_digits() {
    assert_prints(
        r#"
import std.io;
import std.string;

fn main() -> Int effects { io } capabilities { io } {
    let small = -2.2250738585072014e-308;
    let nothing = 0.0;
    println_str(f"{small}|{-1.7976931348623157e308}|{5e-324}|{-0.00012345678901234567}");
    println_str(f"{f"{small}".len()}");
    println_str(f"{-3.4028235e38f32}|{1.1754944e-38f32}|{0.1f32}");
    println_str(f"{-0.0}|{1.0 / nothing}|{-1.0 / nothing}|{nothing / nothing}|{1e16}|{2.0}");
    0
}
"#,
        &[
            "-2.2250738585072014e-308|-1.7976931348623157e+308|5e-324|-0.00012345678901234567",
            "24",
            "-3.4028235e+38|1.1754944e-38|0.1",
            "-0.0|inf|-inf|NaN|1e+16|2.0",
        ],
    );
}

#[test]
fn each_number_has_its_own_bytes_until_the_text_is_complete() {
    assert_prints(
        r#"
import std.io;
import std.traits;
import std.vec;

enum Color { Red, Blue }
impl Display[Color] {
    fn display(self: Color) -> String {
        match self { Color::Red => f"red{1}{2}", Color::Blue => "blue" }
    }
}
#[derive(Display)]
struct Meters(Int);

fn label(n: Int) -> String { f"<{n}{n + 1}{n + 2}>" }
fn show[T: Display](x: T, n: Int) -> String { f"{n}{x}{n + 1}" }

fn main() -> Int effects { io } capabilities { io } {
    let n = 7;
    println_str(f"{n}{n + 1}{n + 2}{n + 3}{n + 4}{n + 5}{n + 6}{n + 7}{n + 8}{n + 9}{n + 10}");
    // An f-string inside of another one, between two numbers.
    println_str(f"{n} {f"{n * 2} {f"{n * 3}/{n * 4}"} {n * 5}"} {n * 6}");
    println_str(f"{n}{label(1)}{n + 1}{label(4)}{n + 2}");
    // The text of the type of the program is no number.
    println_str(f"{n} {Color::Red} {Color::Blue} {Meters(12)} {n + 1}");
    println_str(show(true, 1) + show(2.5, 2) + show("text", 3) + show(Color::Red, 4));
    println_str(f"{if n > 3 { f"{n}+{n}" } else { "no" }} {match n { 7 => 70, _ => 0 }}");
    // The same place is used again.
    let texts = [f"a{n}", f"b{n + 1}", f"c{n + 2}{n + 3}"];
    println_str(f"{texts[0]} {texts[1]} {texts[2]}");
    let mut text = "";
    for i in 0..5 { text = f"{text}{i}{i * i},"; };
    println_str(text);
    let mut changed = 1;
    println_str(f"{changed} {{changed}} {'x'} { { changed += 1; changed } } {changed}");
    0
}
"#,
        &[
            "7891011121314151617",
            "7 14 21/28 35 42",
            "7<123>8<456>9",
            "7 red12 blue 12 8",
            "1true222.533text44red125",
            "7+7 70",
            "a7 b8 c910",
            "00,11,24,39,416,",
            "1 {changed} x 2 2",
        ],
    );
}

#[test]
fn a_number_stays_over_an_await() {
    assert_prints(
        r#"
import std.fs;
import std.io;
import std.path;

async fn read(file: String) -> String effects { fs, concurrency } capabilities { fs, concurrency } {
    match await async_read_text_submit(file) { Ok(text) => text, Err(_) => "no file" }
}

async fn show(n: Int, x: Float64, file: String) -> String effects { fs, concurrency } capabilities { fs, concurrency } {
    f"{n + 1} {x * 2.0} {n == 4} {await read(file)} {n + 2} {f"<{n}{await read(file)}{n * 3}>"} {-n}"
}

async fn main() -> Int effects { io, fs, concurrency, env } capabilities { io, fs, concurrency, env } {
    let folder = match fs.temp_dir("aic_number_text_") { Ok(path) => path, Err(_) => "" };
    let file = path.join(folder, "a.txt");
    let _ = write_text(file, "file");
    println_str(await show(4, 1.25, file));
    let _ = delete(file);
    let _ = delete(folder);
    0
}
"#,
        &["5 2.5 true file 6 <4file12> -4"],
    );
}

/// The parts run from left to right. A panic in one of them ends the parts before it
/// once, and `--check-leaks` and `--asan` see a second or a missing end.
#[test]
fn a_panic_in_a_later_part_ends_the_parts_before_it() {
    assert_prints(
        r#"
import std.io;
import std.panic;
import std.traits;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Lease { id: Int }
impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } { println_str(f"drop {self.id}"); }
}
impl Display[Lease] { fn display(self: Lease) -> String { f"lease {self.id}" } }

fn say(text: String) -> String effects { io } capabilities { io } { println_str(text); f"{text}{1}" }
fn lease(id: Int) -> Lease effects { io } capabilities { io } { println_str(f"make {id}"); Lease { id: id } }

fn show(b: Int) -> String effects { io } capabilities { io } {
    f"{b}{say("first")}{b == 0}{lease(b)}{1 / b}{say("last")}{b + 1}"
}

fn main() -> Int effects { io } capabilities { io } {
    for b in 0..2 {
        match panic.catch(|| -> String { show(b) }) {
            Ok(text) => println_str(text),
            Err(info) => println_str(info.message),
        };
    };
    0
}
"#,
        &[
            "first",
            "make 0",
            "drop 0",
            "division_by_zero{op:div,type:Int}: integer division by zero",
            "first",
            "make 1",
            "last",
            "drop 1",
            "1first1falselease 11last12",
        ],
    );
}

#[test]
fn many_turns_and_deep_calls_need_no_more_stack() {
    assert_prints(
        r#"
import std.io;
import std.string;

fn deep(n: Int) -> Int {
    if n == 0 { return 0; };
    let a = f"{n} and {n + 1}";
    let b = f"{0.5} {n > 3} {n * 2} {f"[{n}|{n + 5}]"}";
    let c = f"last {n}";
    let more = deep(n - 1);
    more + (a.len() + b.len() + c.len()) % 2
}

fn main() -> Int effects { io } capabilities { io } {
    let mut sum = 0;
    for i in 0..1000000 { sum += f"{i} {i + 1}".len() + f"{i}-{i > 5}".len(); };
    println_str(f"{sum} {deep(10000)}");
    0
}
"#,
        &["23666682 4458"],
    );
}
