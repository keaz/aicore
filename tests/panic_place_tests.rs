//! The place in the source that the message of a panic names.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use tempfile::{tempdir, TempDir};

mod support;

const MAIN: &str = r#"import std.concurrent;
import std.env;
import std.io;
import std.panic;
import std.string;
import std.testing;
import std.vec;
import shop.stock;
import util.half;

struct Mine { n: Int }
impl Share[Mine] { fn parts(self: Mine) -> Int { self.n } }

fn above_5(n: Int) -> Int requires n > 5 { n }
fn number(text: String) -> Int { match string.parse_int(text) { Ok(n) => n, Err(_) => 0 } }
fn check(n: Int) -> () effects { panic } { assert(n > 0); }

fn main() -> Int effects { io, env, panic, concurrency } capabilities { io, env, concurrency } {
    let which = match env.arg_at(1) { Some(text) => number(text), None => 0 };
    let zero = which - which;
    let value = match which {
        1 => 10 / zero,
        2 => above_5(zero),
        3 => [1][zero + 4],
        4 => { io.panic(f"é {zero}"); 0 }
        5 => { let f = |n: Int| -> Int { 5 / n }; f(zero) }
        6 => stock.pick([1], zero + 1),
        7 => stock.first([1]),
        8 => stock.even(zero + 3),
        9 => { let e = Even { n: zero + 3 }; e.n }
        10 => stock.positive(zero),
        11 => Mine { n: zero }.share(),
        12 => stock.shares(Mine { n: zero }),
        13 => stock.later(zero)(),
        14 => stock.say(zero),
        15 => half.part(1, zero),
        16 => { assert_eq(zero, 1); 0 }
        17 => { check(zero); 0 }
        18 => { stock.stocked(zero); 0 }
        19 => { let text = "é"; assert_ne_msg(text, "é", "same"); 0 }
        20 => { let f: Fn(Bool) -> () effects { panic } = assert; f(false); 0 }
        21 => { assert(string.repeat("a", zero - 1) == ""); 0 }
        22 => match concurrent.join(concurrent.spawn(|| stock.pick([1], 7))) {
            Ok(v) => v,
            Err(_) => 0,
        },
        _ => 0,
    };
    println_int(value);
    0
}
"#;

const STOCK: &str = r#"// This file has other lines than the one with `main`.
//
//
//
module shop.stock;

import std.io;
import std.testing;
import std.vec;

pub trait Share[T] {
    fn parts(self: T) -> Int;
    fn share(self: T) -> Int { 100 / self.parts() }
}
pub struct Even { pub n: Int } invariant n % 2 == 0

pub fn pick(xs: Vec[Int], i: Int) -> Int { xs[i] }
pub fn first[T](xs: Vec[T]) -> T { xs[3] }
pub fn even(n: Int) -> Int { Even { n: n }.n }
pub fn positive(n: Int) -> Int ensures result > 0 { n }
pub fn shares[T: Share](one: T) -> Int { one.share() }
pub fn later(n: Int) -> Fn() -> Int { || 7 / n }
pub fn say(n: Int) -> Int effects { panic } { if n == 0 { panic("no stock"); }; n }
pub fn stocked(n: Int) -> () effects { panic } { assert_msg(n > 0, "empty"); }
"#;

const HALF: &str = "module util.half;\n\npub fn part(n: Int, by: Int) -> Int { n / by }\n";

/// `app` is a package. It uses `util`, a package in the folder next to it.
fn packages() -> TempDir {
    let dir = tempdir().expect("tempdir");
    for (path, text) in [
        (
            "app/liyana.toml",
            "[package]\nname = \"app\"\n\n[dependencies]\nutil = { path = \"../util\" }\n",
        ),
        ("app/src/main.liy", MAIN),
        ("app/src/shop/stock.liy", STOCK),
        ("util/liyana.toml", "[package]\nname = \"util\"\n"),
        ("util/src/half.liy", HALF),
    ] {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("create folder");
        fs::write(path, text).expect("write file");
    }
    dir
}

fn aic(args: &[&str], folder: &Path) -> Output {
    let mut command = Command::new(support::liyana());
    command.args(args).current_dir(folder);
    command.output().expect("run aic")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `file:line:column` of the text `at` in the line of `file` that has `line`.
fn place(file: &str, line: &str, at: &str) -> String {
    let source = match file {
        "src/main.liy" => MAIN,
        "src/shop/stock.liy" => STOCK,
        _ => HALF,
    };
    let mut lines = source.lines().zip(1..).filter(|(it, _)| it.contains(line));
    let (found, number) = lines
        .next()
        .unwrap_or_else(|| panic!("no line with {line}"));
    assert!(lines.next().is_none(), "two lines with {line}");
    let start = found.find(line).expect("line");
    let offset = start + found[start..].find(at).expect("text in the line");
    let column = found[..offset].chars().count() + 1;
    format!("{file}:{number}:{column}")
}

#[test]
fn a_panic_names_the_file_of_the_code() {
    let main = |line, at| Some(place("src/main.liy", line, at));
    let stock = |line, at| Some(place("src/shop/stock.liy", line, at));
    let even = || stock("pub struct Even", "n % 2");
    let share = || stock("100 / self", "100");
    let expected = [
        main("1 => 10 / zero", "10 / zero"),
        main("fn above_5", "n > 5"),
        main("[1][zero + 4]", "[1]"),
        main("io.panic", "f\""),
        main("5 / n", "5 / n"),
        stock("pub fn pick", "xs[i]"),
        stock("pub fn first", "xs[3]"),
        even(),
        even(),
        stock("ensures", "result"),
        share(),
        share(),
        stock("7 / n", "7 / n"),
        stock("fn say", "\"no"),
        Some(place("util/src/half.liy", "n / by", "n / by")),
        // The assertions of `std` name the place of their call.
        main("assert_eq", "assert_eq"),
        main("fn check", "assert"),
        stock("assert_msg", "assert_msg"),
        main("assert_ne_msg", "assert_ne_msg"),
        // A function value does not know its call.
        None,
        // The arguments of an assertion run before it.
        None,
        stock("pub fn pick", "xs[i]"),
    ];
    let dir = packages();
    let app = dir.path().join("app");
    for build in [
        &["build", ".", "-o", "app"][..],
        &["build", ".", "--release", "-o", "app"],
    ] {
        let built = aic(build, &app);
        assert!(built.status.success(), "{}", text(&built.stderr));
        for (which, expected) in (1..).zip(&expected) {
            let output = Command::new(app.join("app"))
                .arg(which.to_string())
                .output();
            let message = text(&output.expect("run the program").stderr);
            let start = match expected {
                Some(place) => format!("Liyana panic at {place}: "),
                None => "Liyana panic: ".to_string(),
            };
            assert!(message.starts_with(&start), "{which}: {start}\n{message}");
        }
        // The program does not have the folders of this computer in it.
        let program = text(&fs::read(app.join("app")).expect("read the program"));
        let folder = dir.path().file_name().expect("name").to_string_lossy();
        assert!(!program.contains(&*folder));
    }
}

#[test]
fn a_panic_in_a_test_names_the_file_of_the_user() {
    let dir = packages();
    let app = dir.path().join("app");
    fs::create_dir(app.join("tests")).expect("create folder");
    let source = r#"import std.testing;
import std.vec;
import shop.stock;

#[test]
fn equal() -> () { assert_eq(1 + 1, 3); }
#[test]
fn in_the_package() -> () { assert_eq(stock.pick([1], 2), 1); }
#[test]
fn failed() -> () { let text = "é"; fail(text); }
#[property(iterations = 3)]
fn law(n: Int) -> () { assert_eq(n, n + 1); }
"#;
    fs::write(app.join("tests/stock_test.liy"), source).expect("write tests");
    let without_import = "#[test]\nfn plain() -> () { assert(1 > 2); }\n";
    fs::write(app.join("tests/plain_test.liy"), without_import).expect("write tests");
    let output = aic(&["test", "."], &app);
    let report = text(&output.stdout) + &text(&output.stderr);
    for place in [
        "tests/stock_test.liy:6:20: assertion failed: assert_eq".to_string(),
        place("src/shop/stock.liy", "pub fn pick", "xs[i]") + ": index_out_of_bounds",
        "tests/stock_test.liy:10:37: assertion failed: fail".to_string(),
        "tests/stock_test.liy:12:24: assertion failed: assert_eq".to_string(),
        "tests/plain_test.liy:2:20: assert failed".to_string(),
    ] {
        let message = format!("Liyana panic at {place}");
        assert!(report.contains(&message), "{message}\n{report}");
    }
}

#[test]
fn catch_knows_the_file_of_a_panic() {
    let dir = packages();
    let app = dir.path().join("app");
    let main = r#"import std.io;
import std.panic;
import std.testing;
import shop.stock;

fn show(result: Result[Int, PanicInfo]) -> () effects { io } capabilities { io } {
    match result {
        Ok(value) => println_int(value),
        Err(info) => println_str(f"[{info.file}] {info.line}:{info.column}"),
    }
}

fn main() -> Int effects { io } capabilities { io } {
    show(panic.catch(|| stock.positive(0)));
    show(panic.catch(|| -> Int { fail("here"); 1 }));
    show(panic.catch(|| -> Int { let f: Fn(String) -> () effects { panic } = fail; f("no"); 1 }));
    show(panic.catch(|| stock.positive(4)));
    0
}
"#;
    fs::write(app.join("src/main.liy"), main).expect("write main");
    let built = aic(&["build", ".", "-o", "app"], &app);
    assert!(built.status.success(), "{}", text(&built.stderr));
    let output = Command::new(app.join("app"))
        .output()
        .expect("run the program");
    let stock = place("src/shop/stock.liy", "ensures", "result").replacen(':', "] ", 1);
    assert_eq!(
        text(&output.stdout),
        format!("[{stock}\n[src/main.liy] 15:34\n[] 0:0\n4\n"),
        "{}",
        text(&output.stderr)
    );
}

/// `if cond { n += 1 }` adds 1 or 0 without a branch, but `--debug-info` keeps the block. All
/// builds count the same, ask each condition once and in order, and stop at the same place.
#[test]
fn a_conditional_step_is_the_same_in_each_build() {
    let source = r#"import std.io;
import std.panic;
import std.vec;

fn up(n: Int, by: Bool) -> Int { let mut count = n; if by { count += 1; }; count }
fn down(n: Int, by: Bool) -> Int {
    let mut count = n;
    if by { count = count - 1; };
    count
}
fn show(result: Result[Int, PanicInfo]) -> () effects { io } capabilities { io } {
    match result {
        Ok(value) => println_int(value),
        Err(info) => println_str(f"{info.line}:{info.column} {info.message}"),
    }
}
fn is_large(n: Int) -> Bool effects { io } capabilities { io } { print_str(f"{n} "); n > 1 }

fn main() -> Int effects { io } capabilities { io } {
    for kind in 0..4 {
        let mut list: Vec[Int] = [];
        for at in 0..3000 {
            // Always, never, at one of 1000, and at some that no processor can guess.
            list = list.push(match kind { 0 => 9, 1 => 0, 2 => at % 1000 / 999 * 9, _ => at * at % 1009 % 10 });
        };
        let mut steps = 0;
        for n in list { if n > 4 { steps += 1; }; };
        let kept = vec.filter_vec(list, |n: Int| -> Bool { n > 4 });
        println_str(f"{steps} {vec.count(list, |n: Int| -> Bool { n > 4 })} {kept.len}");
    };
    println_int(vec.count([3, 1, 2], is_large));
    let max = 9223372036854775807;
    println_int(up(max, false));
    println_int(down(-max - 1, false));
    show(panic.catch(|| up(max, true)));
    show(panic.catch(|| down(-max - 1, true)));
    0
}
"#;
    let random = (0..3000).filter(|at| at * at % 1009 % 10 > 4).count();
    let mut expected = String::new();
    for count in [3000, 0, 3, random] {
        expected += &format!("{count} {count} {count}\n");
    }
    expected += "3 1 2 2\n9223372036854775807\n-9223372036854775808\n";
    expected += "5:61 integer_overflow{op:add,type:Int}: Int addition overflows\n";
    expected += "8:21 integer_overflow{op:sub,type:Int}: Int subtraction overflows\n";
    let dir = tempdir().expect("tempdir");
    fs::write(dir.path().join("main.liy"), source).expect("write the source");
    for options in [
        &[][..],
        &["--release"],
        &["--debug-info"],
        &["--count-memory"],
    ] {
        let build = [&["build", "main.liy", "-o", "app"][..], options].concat();
        let built = aic(&build, dir.path());
        assert!(built.status.success(), "{}", text(&built.stderr));
        let mut program = Command::new(dir.path().join("app"));
        let output = program.current_dir(dir.path()).output();
        let output = output.expect("run the program");
        assert_eq!(text(&output.stdout), expected, "{options:?}");
    }
}
