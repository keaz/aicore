//! `LIYANA_CHECK_PROOFS=1`: a program keeps the checks that the compiler proves, and says that
//! the proof is wrong when one of them fails.
//!
//! No proof of the compiler is known to be wrong. So most tests use
//! `LIYANA_CHECK_PROOFS=wrong`, which says that each place is proved. Then each check that fails
//! is a wrong proof, and the program must say so.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use liyana::codegen::{emit_llvm, ArtifactKind, LinkOptions};
use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::run_frontend;

const WRONG_PROOF: &str = "AICore compiler error: a proof is wrong at ";

/// The first argument says which place stops the program.
const EVERY_KIND: &str = r#"import std.env;
import std.io;
import std.map;
import std.range;
import std.string;
import std.vec;

struct Interval {
    low: Int,
    high: Int,
} invariant low <= high

struct Port(Int) invariant 1 <= self.0 && self.0 <= 65535;

struct Counter {
    value: Int,
}

struct Limited {
    counter: Counter,
} invariant counter.value < 3

struct Cell {
    n: Int,
}

impl Counter {
    fn bump(&mut self) -> () {
        self.value = self.value + 1;
    }

    fn take(self, n: Int) -> Int requires n > 0 {
        self.value - n
    }
}

trait Shape {
    fn scaled(self, by: Int) -> Int requires by > 0 ensures result >= 0;

    fn twice(self, by: Int) -> Int {
        self.scaled(by)
    }
}

struct Square(Int);

impl Shape[Square] {
    fn scaled(self, by: Int) -> Int {
        self.0 * by
    }
}

fn positive(n: Int) -> Int requires n > 0 {
    n
}

fn first_of[T](items: Vec[T], n: Int) -> Int requires n > 0 {
    n + items.len()
}

fn tail(n: Int) -> Int {
    positive(n)
}

fn at_end(n: Int) -> Int ensures result > 0 {
    n
}

fn at_return(n: Int) -> Int ensures result > 0 {
    if n < 5 {
        return n;
    };
    1
}

fn at_error(n: Option[Int], m: Int) -> Option[Int] ensures m > 0 {
    let known = n?;
    Some(known)
}

fn unchanged(n: Int) -> Int ensures result == old(n) {
    n + 1
}

fn loops(n: Int) -> Int {
    let mut i = 0;
    while i < 3 invariant i < n {
        i = i + 1;
    };
    i
}

fn endless(step: Int) -> Int {
    let mut i = 0;
    while i < 3 decreases 3 - i {
        i = i + step;
    };
    i
}

fn deep(n: Int, step: Int) -> Int decreases n {
    if n == 0 { 0 } else { deep(n - step, step) }
}

fn run(n: Int, zero: Int, max: Int) -> Int effects { io, panic } capabilities { io } {
    let list = [1, 2, 3];
    match n {
        1 => max + 1,
        2 => zero - max - 2,
        3 => max * 2,
        4 => -(zero - max - 1),
        5 => {
            let mut x = max;
            x += 1;
            x
        },
        6 => {
            let mut c = Counter { value: max };
            c.value += 1;
            c.value
        },
        7 => 1 / zero,
        8 => (zero - max - 1) / (zero - 1),
        9 => 1 % zero,
        10 => 1 << (max - 1),
        11 => {
            let mut x = 1;
            x <<= max - 1;
            x
        },
        12 => list[zero + 3],
        13 => list[1..zero + 9].len(),
        14 => {
            let mut items = list;
            items[zero + 3] = 1;
            items.len()
        },
        15 => {
            let mut items = [Cell { n: 1 }, Cell { n: 2 }];
            items[zero + 2].n = 1;
            items.len()
        },
        16 => {
            let mut items = [Counter { value: 1 }, Counter { value: 2 }];
            items[zero + 2].bump();
            items.len()
        },
        17 => positive(zero) + 1,
        18 => Counter { value: 1 }.take(zero),
        19 => {
            let shape: dyn Shape = Square(3);
            shape.scaled(zero)
        },
        20 => first_of(list, zero),
        21 => tail(zero),
        22 => at_end(zero),
        23 => at_return(zero),
        24 => match at_error(None, zero) {
            Some(value) => value,
            None => 0,
        },
        25 => unchanged(zero),
        26 => Interval { low: 1, high: zero }.low,
        27 => {
            let mut pair = Interval { low: 0, high: 3 };
            pair.high = zero - 1;
            pair.low
        },
        28 => {
            let mut limited = Limited { counter: Counter { value: 2 } };
            limited.counter.bump();
            limited.counter.value
        },
        29 => Port(zero).0,
        30 => loops(zero + 2),
        31 => endless(zero),
        32 => deep(3, zero),
        33 => panic("stop"),
        34 => unreachable("stop"),
        35 => if "abc"[zero + 3] == "a" { 1 } else { 2 },
        36 => "abc"[1..zero + 9].len(),
        37 => {
            let ages: Map[String, Int] = map.new_map();
            ages["ann"]
        },
        38 => Square(zero - 3).scaled(1),
        39 => Square(3).twice(zero),
        40 => {
            let add = |x: Int| -> Int { x + max };
            add(1)
        },
        41 => { let rest = list[zero + 5..]; rest.len() },
        42 => list[zero - 1],
        43 => 1 >>> (zero - 1),
        44 => {
            let mut total = max;
            for item in list {
                total = total + item;
            };
            total
        },
        45 => io.panic("stop"),
        _ => 0,
    }
}

fn main() -> Int effects { io, env, panic } capabilities { io, env } {
    let arguments = env.args();
    let n = match string.parse_int(arguments[1]) {
        Ok(n) => n,
        Err(_) => 0,
    };
    let more = arguments.len();
    print_int(run(n, more - 2, 9223372036854775807 - more + 2));
    0
}
"#;

/// The last case of `run` in [`EVERY_KIND`].
const CASES: usize = 45;

/// A program with places that are all proved, also in `std` and in a function that only one
/// of its callers calls with a good argument.
const PROVED: &str = r#"import std.io;
import std.vec;

fn half(n: Int) -> Int requires n >= 0 ensures result >= 0 && result <= n { n / 2 }

fn sum(values: Vec[Int]) -> Int {
    let mut total = 0;
    let mut i = 0;
    while i < values.len() {
        let value = values[i];
        if value > 0 && value < 10 && total < 1000 {
            total += value;
        };
        i += 1;
    };
    total
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(sum([1, 2, 3]) + half(8));
    0
}
"#;

struct Program {
    _folder: TempDir,
    file: PathBuf,
}

/// Builds `source` with `LIYANA_CHECK_PROOFS=mode`, or without the variable.
fn build(source: &str, mode: Option<&str>) -> Program {
    let folder = tempdir().expect("a folder");
    let source_file = folder.path().join("main.aic");
    fs::write(&source_file, source).expect("write the program");
    let file = folder.path().join("program");
    let out = aic(&["build"], &source_file, mode)
        .arg("-o")
        .arg(&file)
        .output()
        .expect("run aic");
    assert!(out.status.success(), "{}", text(&out));
    Program {
        _folder: folder,
        file,
    }
}

fn aic(args: &[&str], file: &Path, mode: Option<&str>) -> Command {
    let mut command = Command::new(support::liyana());
    command
        .args(args)
        .arg(file)
        .env_remove("LIYANA_CHECK_PROOFS")
        .env_remove("AIC_CHECK_PROOFS");
    if let Some(mode) = mode {
        command.env("LIYANA_CHECK_PROOFS", mode);
    }
    command
}

impl Program {
    fn run(&self, args: &[&str]) -> Output {
        Command::new(&self.file)
            .args(args)
            .env("LIYANA_BACKTRACE", "0")
            .output()
            .expect("run the program")
    }
}

fn text(out: &Output) -> String {
    [&out.stdout, &out.stderr]
        .map(|text| String::from_utf8_lossy(text))
        .concat()
}

#[test]
fn a_wrong_proof_of_each_kind_is_found() {
    let program = build(EVERY_KIND, Some("wrong"));
    for case in 1..=CASES {
        let out = program.run(&[&case.to_string()]);
        let text = text(&out);
        assert!(text.contains(WRONG_PROOF), "case {case}: {text}");
        assert!(text.contains("main.aic:"), "case {case}: {text}");
        // It is a defect of the compiler and no panic, so it has not the exit code of one.
        assert_eq!(out.status.code(), None, "case {case}: {text}");
    }
}

#[test]
fn a_check_that_is_not_proved_fails_as_in_a_normal_build() {
    let (normal, checked) = (build(EVERY_KIND, None), build(EVERY_KIND, Some("1")));
    for case in 0..=CASES {
        let args = [&*case.to_string()];
        let (normal, checked) = (normal.run(&args), checked.run(&args));
        assert_eq!(text(&normal), text(&checked), "case {case}");
        assert_eq!(normal.status.code(), checked.status.code(), "case {case}");
        assert_eq!(normal.status.success(), case == 0, "case {case}");
    }
}

#[test]
fn a_right_proof_changes_nothing() {
    for mode in [None, Some("1"), Some("wrong")] {
        let out = build(PROVED, mode).run(&[]);
        assert_eq!(text(&out), "10\n", "{mode:?}");
        assert!(out.status.success(), "{mode:?}");
    }
}

#[test]
fn a_program_cannot_catch_a_wrong_proof() {
    let source = r#"import std.io;
import std.panic;
import std.vec;

fn at(values: Vec[Int], i: Int) -> Int { values[i] }

fn main() -> Int effects { io, panic } capabilities { io } {
    match panic.catch(|| at([1, 2], 5)) {
        Ok(value) => print_int(value),
        Err(_) => print_str("caught"),
    };
    0
}
"#;
    let normal = build(source, None).run(&[]);
    assert!(text(&normal).contains("caught"), "{}", text(&normal));
    let wrong = build(source, Some("wrong")).run(&[]);
    assert!(text(&wrong).contains(WRONG_PROOF), "{}", text(&wrong));
    assert!(!text(&wrong).contains("caught"), "{}", text(&wrong));
}

/// The LLVM IR of a program shows each of its checks.
#[test]
fn a_normal_program_has_nothing_for_the_proofs() {
    let folder = tempdir().expect("a folder");
    let file = folder.path().join("main.aic");
    fs::write(&file, PROVED).expect("write the program");
    let front = run_frontend(&file).expect("the program");
    let program = front.lowered_for(ArtifactKind::Exe, &LinkOptions::default());
    let ir = emit_llvm(&program, "main.aic").expect("the IR").llvm_ir;
    assert!(ir.contains("aic_rt_panic"), "{ir}");
    assert!(!ir.contains("proved_call"), "{ir}");
    assert!(!ir.contains("checked_panic"), "{ir}");
}
