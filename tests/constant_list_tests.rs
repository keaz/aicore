//! Lists and tuples as the values of constants and field defaults (#758). See "Constant lists" in
//! `docs/reference/types.md`.

use std::fmt::Write;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::tempdir;

mod support;

fn aic(folder: &Path, source: &str, args: &[&str], env: &[(&str, &str)]) -> Output {
    std::fs::write(folder.join("main.liy"), source).expect("write the program");
    Command::new(support::liyana())
        .args(args)
        .arg("main.liy")
        .current_dir(folder)
        .envs(env.iter().copied())
        .output()
        .expect("run aic")
}

fn text(output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    format!("{stdout}{}", String::from_utf8_lossy(&output.stderr))
}

const ALL_KINDS: &str = r#"module main;
import std.io;
import std.string;
import std.vec;

struct Port(Int) invariant self.0 > 0;
struct Pair(Int8, String);
newtype Code = UInt16;
struct Request {
    methods: Vec[String] = ["GET", "HEAD"],
    limits: (Int, Bool) = (10, true),
    none: Vec[Int] = [],
}
trait Table[T] {
    const ROWS: Vec[Int];
    const NAMES: (Int, Vec[String]) = (1, ["own"]);
}
struct Small {}
impl Table[Small] { const ROWS: Vec[Int] = [7, BASE, BASE * 2]; }
struct Holder[T] { value: T }
impl[T] Holder[T] { const SIZES: Vec[Int] = [BASE, 2]; }

const BASE: Int = 40;
const NUMBERS: Vec[Int] = [1, -2, BASE + 1, 9223372036854775807];
const BYTES: Vec[UInt8] = [0, 128, 255];
const WIDE: Vec[Int128] = [170141183460469231731687303715884105727i128, -1];
const HALVES: Vec[Float32] = [0.5, -1.25];
const FLAGS: Vec[Bool] = [true, false, BASE > 1];
const LETTERS: Vec[Char] = ['a', 'é', '😀'];
const WORDS: Vec[String] = ["one", "", "zwölf", "a" + "b"];
const PORTS: Vec[Port] = [Port(80), Port(BASE)];
const PAIRS: Vec[Pair] = [Pair(-1, "minus"), Pair(1, "plus")];
const CODES: Vec[Code] = [Code(1), Code(65535)];
const RANGES: Vec[(Int, UInt8, String)] = [(1, 2, "first"), (3, 4, "second")];
const NESTED: Vec[Vec[String]] = [["a", "b"], [], WORDS];
const EMPTY: Vec[String] = [];
const ORIGIN: (Int, String) = (3, "three");

fn rows[T: Table]() -> String { f"{T::ROWS.len()} {T::ROWS[1]} {T::NAMES.0} {T::NAMES.1[0]}" }
fn joined(words: Vec[String]) -> String { string.join(words, ",") }

fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{NUMBERS[0]} {NUMBERS[1]} {NUMBERS[2]} {NUMBERS[3]} {NUMBERS.len()}");
    println_str(f"{BYTES[1]} {BYTES[2]} {WIDE[0]} {WIDE[1]} {HALVES[0]} {HALVES[1]}");
    println_str(f"{FLAGS[0]} {FLAGS[1]} {FLAGS[2]} {LETTERS[0]}{LETTERS[1]}{LETTERS[2]}");
    println_str(joined(WORDS));
    println_str(f"{PORTS[1].0} {PAIRS[0].0} {PAIRS[1].1} {CODES[1].0}");
    for range in RANGES {
        let (first, second, name) = range;
        println_str(f"{first} {second} {name}");
    }
    for words in NESTED { println_str(f"[{joined(words)}]"); }
    println_str(f"{EMPTY.len()} {ORIGIN.0} {ORIGIN.1}");

    // A change makes a copy, and the constant stays as it is.
    let mut words = WORDS;
    words[0] = "changed";
    words = words.push("more");
    let nested = NESTED.push(["c"]);
    let shorter = NUMBERS.pop();
    println_str(f"{joined(words)} {joined(WORDS)} {nested.len()} {NESTED.len()} {shorter.len()} {NUMBERS.len()}");

    let request = Request {};
    println_str(f"{joined(request.methods)} {request.limits.0} {request.limits.1} {request.none.len()}");
    let sizes = Holder::SIZES::[Int];
    println_str(f"{Small::ROWS[2]} {sizes[0]} {sizes.len()}");
    println_str(rows::[Small]());
    0
}
"#;

#[test]
fn a_constant_has_lists_and_tuples_of_all_kinds() {
    let wanted = "1 -2 41 9223372036854775807 4
128 255 170141183460469231731687303715884105727 -1 0.5 -1.25
true false true aé😀
one,,zwölf,ab
40 -1 plus 65535
1 2 first
3 4 second
[a,b]
[]
[one,,zwölf,ab]
0 3 three
changed,,zwölf,ab,more one,,zwölf,ab 4 3 3 4
GET,HEAD 10 true 0
80 40 2
3 40 1 own
";
    for (args, env) in [
        (&["run", "--check-leaks"][..], &[][..]),
        (&["run", "--release"], &[]),
        (&["run"], &[("LIYANA_ASAN", "1")]),
    ] {
        let folder = tempdir().expect("make a folder");
        let output = aic(folder.path(), ALL_KINDS, args, env);
        assert_eq!(text(&output), wanted, "{args:?}");
    }
}

/// The use of a table and the read of its elements ask for no memory.
#[test]
fn a_constant_list_needs_no_memory() {
    let source = r#"module main;
import std.string;
import std.vec;
const NUMBERS: Vec[Int] = [5, 6, 7, 8];
const NAMES: Vec[(String, Int)] = [("one", 1), ("two", 2)];
fn number(index: Int) -> Int { NUMBERS[index] }
fn all(numbers: Vec[Int]) -> Int {
    let mut sum = 0;
    for number in numbers { sum += number; }
    sum
}
fn main() -> Int {
    let mut sum = all(NUMBERS);
    for index in 0..4 { sum += number(index); }
    for item in NAMES { sum += item.1 + item.0.len(); }
    if sum == 61 { 0 } else { sum }
}
"#;
    for optimizer in ["-O0", "--release"] {
        let folder = tempdir().expect("make a folder");
        let args = [
            "run",
            "--propagate-exit-code",
            optimizer,
            "--count-memory",
            "--count-memory-output",
            "counts.json",
        ];
        let output = aic(folder.path(), source, &args, &[]);
        assert_eq!(output.status.code(), Some(0), "{}", text(&output));
        let report = std::fs::read_to_string(folder.path().join("counts.json"));
        let report: Value = serde_json::from_str(&report.expect("a report")).expect("JSON");
        let counts = &report["counts"];
        // The runtime needs memory for itself.
        assert_eq!(
            counts["allocate"]["count"], counts["bookkeeping"]["count"],
            "{optimizer}: {counts:#}"
        );
    }
}

#[test]
fn a_table_with_100000_numbers_builds() {
    let mut source =
        String::from("module main;\nimport std.io;\nimport std.vec;\nconst TABLE: Vec[Int] = [\n");
    for number in 0..100_000 {
        writeln!(source, "    {},", number * 7 % 1000).expect("write text");
    }
    source.push_str(
        "];\nfn main() -> Int effects { io } capabilities { io } {\n    let mut sum = 0;\n    for number in TABLE { sum += number; }\n    print_int(sum + TABLE[99999] + TABLE.len());\n    0\n}\n",
    );
    let folder = tempdir().expect("make a folder");
    let output = aic(folder.path(), &source, &["run"], &[]);
    let sum: i64 = (0..100_000).map(|number| number * 7 % 1000).sum();
    let wanted = sum + 99_999 * 7 % 1000 + 100_000;
    assert_eq!(text(&output), format!("{wanted}\n"));
}

#[test]
fn a_wrong_constant_list_is_an_error() {
    let cases = [
        ("const A: Vec[UInt8] = [1, 256];", "0", "E1204", "256"),
        (
            "const N: Int = 200; const A: Vec[UInt8] = [100 + 1, 2 * 100 + 56];",
            "0",
            "E1317",
            "UInt8",
        ),
        (
            "const A: Vec[Int] = [1, true];",
            "0",
            "E1288",
            "element 1 of the list has type 'Bool'",
        ),
        (
            "const A: Vec[Int] = [\"a\"];",
            "0",
            "E1288",
            "elements of type 'Int'",
        ),
        ("const A: Int = [1];", "0", "E1288", "expects type 'Int'"),
        (
            "fn one() -> Int { 1 } const A: Vec[Int] = [1, one()];",
            "0",
            "E1287",
            "cannot call functions",
        ),
        (
            "const A: Vec[Int] = [1, A[0]];",
            "0",
            "E1287",
            "cannot call functions",
        ),
        (
            "const A: Vec[Vec[Int]] = [[1], [1 / 0]];",
            "0",
            "E1317",
            "divides by zero",
        ),
        (
            "struct Port(Int) invariant self.0 > 0; const A: Vec[Port] = [Port(1), Port(0)];",
            "0",
            "E1317",
            "breaks the invariant of 'Port'",
        ),
        (
            "trait Drop[T] { fn drop(self: T) -> (); } struct Own(Int); impl Drop[Own] { fn drop(self: Own) -> () {} } const A: Vec[Own] = [Own(1)];",
            "0",
            "E1287",
            "a list of 'Own'",
        ),
        (
            "const A: Vec[Int] = [1, 2, 3];",
            "A[3]",
            "E1320",
            "index 3 is always out of bounds: the constant list has 3 elements",
        ),
        (
            "const A: Vec[Int] = [1, 2, 3]; const LAST: Int = 2;",
            "A[LAST] + A[LAST + 1]",
            "E1320",
            "index 3",
        ),
        ("const A: Vec[Int] = [1];", "A[-1]", "E1320", "index -1"),
        ("const A: Vec[Int] = [];", "A[0]", "E1320", "0 elements"),
    ];
    for (items, value, code, message) in cases {
        let source =
            format!("module main;\nimport std.vec;\n{items}\nfn main() -> Int {{ {value} }}\n");
        let folder = tempdir().expect("make a folder");
        let output = aic(folder.path(), &source, &["check"], &[]);
        let errors = text(&output);
        assert_eq!(output.status.code(), Some(1), "{items}: {errors}");
        assert_eq!(errors.matches("error[").count(), 1, "{items}: {errors}");
        assert!(
            errors.contains(&format!("error[{code}]")),
            "{items}: {errors}"
        );
        assert!(errors.contains(message), "{items}: {errors}");
    }

    // A local name hides the constant, and `vec.get` has an answer for each index.
    let source = "module main;\nimport std.vec;\nconst LIST: Vec[Int] = [1];\nfn second(LIST: Vec[Int]) -> Int { LIST[1] }\nfn main() -> Int { second([4, 0]) + vec.get(LIST, 5).unwrap_or(0) }\n";
    let folder = tempdir().expect("make a folder");
    let output = aic(folder.path(), source, &["check"], &[]);
    assert_eq!(output.status.code(), Some(0), "{}", text(&output));
}
