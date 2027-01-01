//! `<<`, `>>` and `>>>` with each integer type: the bits that stay, and the panic for an amount
//! that is negative or not smaller than the number of bits.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use tempfile::tempdir;

mod support;

/// The name, whether it has a sign, and the number of bits.
const TYPES: &[(&str, bool, u32)] = &[
    ("Int", true, 64),
    ("Int8", true, 8),
    ("Int16", true, 16),
    ("Int32", true, 32),
    ("Int64", true, 64),
    ("Int128", true, 128),
    ("ISize", true, 64),
    ("UInt8", false, 8),
    ("UInt16", false, 16),
    ("UInt32", false, 32),
    ("UInt64", false, 64),
    ("UInt128", false, 128),
    ("USize", false, 64),
];
const SHIFTS: &[(&str, &str)] = &[("<<", "shl"), (">>", "shr"), (">>>", "ushr")];

const PRELUDE: &str = "import std.io;\nimport std.panic;\nimport std.vec;\n\
    fn show(result: Result[String, PanicInfo]) -> () effects { io } capabilities { io } {\n\
        match result {\n\
            Ok(value) => println_str(value),\n\
            Err(info) => println_str(info.message),\n\
        }\n\
    }\n";

/// The number of the type that has these bits, as text.
fn text(bits_of_value: u128, signed: bool, bits: u32) -> String {
    let unused = 128 - bits;
    if signed {
        ((bits_of_value << unused) as i128 >> unused).to_string()
    } else {
        ((bits_of_value << unused) >> unused).to_string()
    }
}

/// `value op amount` for an amount from 0 to `bits - 1`.
fn shifted(value: u128, op: &str, amount: u32, signed: bool, bits: u32) -> String {
    let unused = 128 - bits;
    let result = match op {
        "<<" => value << amount,
        ">>" if signed => ((value << unused) as i128 >> unused >> amount) as u128,
        _ => (value << unused) >> unused >> amount,
    };
    text(result, signed, bits)
}

/// Builds `source` with `options`, and gives what the program prints.
fn output(folder: &Path, source: &str, options: &[&str]) -> String {
    let file = folder.join("main.liy");
    fs::write(&file, source).expect("write the source");
    let program = folder.join("program");
    let mut build = Command::new(support::liyana());
    build.arg("build").arg(&file).arg("-o").arg(&program);
    let built = build.args(options).output().expect("run liyana build");
    let errors = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{options:?}: {errors}");
    let ran = Command::new(&program).output().expect("run the program");
    let errors = String::from_utf8_lossy(&ran.stderr);
    assert!(ran.status.success(), "{options:?}: {errors}");
    String::from_utf8(ran.stdout).expect("UTF-8")
}

fn check_output(source: &str, expected: &[String]) {
    let folder = tempdir().expect("a folder");
    for options in [&[][..], &["--release"]] {
        let found = output(folder.path(), source, options);
        let found = found.lines().collect::<Vec<_>>();
        for (line, (found, expected)) in found.iter().zip(expected).enumerate() {
            assert_eq!(found, expected, "line {line} with {options:?}");
        }
        assert_eq!(found.len(), expected.len(), "{options:?}");
    }
}

#[test]
fn every_width_panics_for_a_shift_out_of_range() {
    let mut functions = String::new();
    let mut calls = String::new();
    let mut expected = Vec::new();
    for (ty, signed, bits) in TYPES.iter().copied() {
        let all_ones = u128::MAX >> (128 - bits);
        let lowest = 1u128 << (bits - 1);
        // The highest number, and a pattern with both ends set.
        let highest = if signed { all_ones >> 1 } else { all_ones };
        let values = [1, lowest | 5, all_ones];
        for (op, name) in SHIFTS {
            let call = format!("{name}_{}", ty.to_lowercase());
            functions += &format!(
                "fn {call}(x: {ty}, n: {ty}) -> () effects {{ io }} capabilities {{ io }} {{\n\
                     show(panic.catch(|| f\"{{x {op} n}}\"));\n\
                     show(panic.catch(|| {{ let mut y = x; y {op}= n; f\"{{y}}\" }}));\n\
                 }}\n"
            );
            for value in values {
                let x = text(value, signed, bits);
                for amount in [0, 1, bits / 2, bits - 1] {
                    calls += &format!("    {call}({x}, {amount});\n");
                    let result = shifted(value, op, amount, signed, bits);
                    expected.extend([result.clone(), result]);
                }
            }
            let mut wrong = vec![u128::from(bits), u128::from(bits) + 1, highest];
            if signed {
                wrong.extend([all_ones, lowest]);
            }
            for amount in wrong {
                let n = text(amount, signed, bits);
                calls += &format!("    {call}(1, {n});\n");
                let message = format!(
                    "shift_out_of_range{{op:{name},type:{ty}}}: {ty} shift amount is not in 0..{bits}"
                );
                expected.extend([message.clone(), message]);
            }
        }
    }
    let source = format!(
        "{PRELUDE}{functions}fn main() -> Int effects {{ io }} capabilities {{ io }} {{\n{calls}    0\n}}\n"
    );
    check_output(&source, &expected);
}

#[test]
fn compound_shifts_of_fields_and_elements_have_the_check() {
    let source = format!(
        "{PRELUDE}{}",
        r#"
struct Flags { bits: UInt16 }

fn field(n: UInt16) -> String {
    let mut flags = Flags { bits: 3 };
    flags.bits <<= n;
    f"{flags.bits}"
}
fn element(n: Int32) -> String {
    let mut words = [-8i32, 7i32];
    words[0] >>= n;
    words[1] >>>= n;
    f"{words[0]} {words[1]}"
}
fn amount_first(n: Int) -> Int effects { io } capabilities { io } {
    println_str("the amount");
    n
}
const LARGE: Int = 70;

fn main() -> Int effects { io } capabilities { io } {
    show(panic.catch(|| field(15)));
    show(panic.catch(|| field(16)));
    show(panic.catch(|| element(1)));
    show(panic.catch(|| element(32)));
    show(panic.catch(|| f"{1 << amount_first(-1)}"));
    show(panic.catch(|| f"{1 << LARGE}"));
    show(panic.catch(|| f"{1 << (LARGE & 63)}"));
    0
}
"#
    );
    let expected = [
        "32768",
        "shift_out_of_range{op:shl,type:UInt16}: UInt16 shift amount is not in 0..16",
        "-4 3",
        "shift_out_of_range{op:shr,type:Int32}: Int32 shift amount is not in 0..32",
        "the amount",
        "shift_out_of_range{op:shl,type:Int}: Int shift amount is not in 0..64",
        "shift_out_of_range{op:shl,type:Int}: Int shift amount is not in 0..64",
        "64",
    ];
    check_output(&source, &expected.map(str::to_string));
}

/// The REPL calculates by itself, and has the same rules.
#[test]
fn the_repl_reports_wrong_shifts_and_overflow() {
    let cases = [
        ("1 << 6", "64 : Int"),
        (
            "1 << 64",
            "error: shift_out_of_range{op:shl,type:Int}: Int shift amount is not in 0..64",
        ),
        (
            "1 >> -1",
            "error: shift_out_of_range{op:shr,type:Int}: Int shift amount is not in 0..64",
        ),
        (
            "1 >>> 70",
            "error: shift_out_of_range{op:ushr,type:Int}: Int shift amount is not in 0..64",
        ),
        ("-16 >>> 60", "15 : Int"),
        (
            "let low = -9223372036854775808",
            "low = -9223372036854775808 : Int",
        ),
        (
            "low - 1",
            "error: integer_overflow{op:sub,type:Int}: Int subtraction overflows",
        ),
        (
            "low + low",
            "error: integer_overflow{op:add,type:Int}: Int addition overflows",
        ),
        (
            "low * 2",
            "error: integer_overflow{op:mul,type:Int}: Int multiplication overflows",
        ),
        (
            "low / -1",
            "error: integer_overflow{op:div,type:Int}: Int division overflows",
        ),
        ("low % -1", "0 : Int"),
        (
            "-low",
            "error: integer_overflow{op:neg,type:Int}: Int negation overflows",
        ),
    ];
    let mut repl = Command::new(support::liyana())
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("run liyana repl");
    let mut input = repl.stdin.take().expect("stdin");
    for (line, _) in cases {
        writeln!(input, "{line}").expect("write a line");
    }
    writeln!(input, ":quit").expect("write the last line");
    drop(input);
    let output = repl.wait_with_output().expect("wait for the REPL");
    let output = String::from_utf8(output.stdout).expect("UTF-8");
    let answers = output.lines().skip(1).collect::<Vec<_>>();
    for ((line, expected), found) in cases.iter().zip(&answers) {
        assert_eq!(found, expected, "{line}");
    }
    assert_eq!(answers.len(), cases.len() + 1, "{output}");
}
