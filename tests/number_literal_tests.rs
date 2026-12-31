//! The type of a number literal without a suffix, of the other values that get
//! their type from a value beside them (`[]`, `None()`), and of branches with
//! integers of different types.
//!
//! A literal takes the type that its context expects, and next to a value it takes the
//! type of that value, on both sides. Most lines call `wrapping_add` or `~`,
//! whose results say the width.

use std::process::Command;

use tempfile::tempdir;

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

const DECLARATIONS: &str = r#"
import std.io;
import std.range;
import std.vec;

struct Pair[T] { a: T, b: T }
enum Shape { Dot(UInt8), Line(UInt8, Float32), Down(Int8) }
enum Both[T] { Two(T, T), Zero }

fn same[T](a: T, b: T) -> T { a }
fn fold[T, U](items: Vec[T], start: U, step: Fn(U, T) -> U) -> U {
    let mut result = start;
    for item in items { result = step(result, item); };
    result
}
fn first(bytes: Vec[UInt8]) -> UInt8 { bytes[0] }
fn flip(byte: UInt8) -> UInt8 { ~byte }
"#;

fn program(declarations: &str, body: &str) -> String {
    format!(
        "{DECLARATIONS}{declarations}\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n{body}\n    0\n}}\n"
    )
}

/// Runs `cases`, each a statement with the line that it prints.
fn assert_prints(declarations: &str, cases: &[(&str, &str)]) {
    let body: Vec<_> = cases
        .iter()
        .map(|(source, _)| format!("    if true {{ {source} }};"))
        .collect();
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, program(declarations, &body.join("\n"))).expect("write source");
    let output = Command::new(support::liyana())
        .args(["run", "--check-leaks"])
        .arg(&file)
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let printed: Vec<_> = stdout.lines().collect();
    let expected: Vec<_> = cases.iter().map(|(_, line)| *line).collect();
    assert_eq!(printed, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

/// The first error of a program with the statement `source`.
fn first_error(source: &str) -> String {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, program("", source)).expect("write source");
    let front = run_on_compiler_stack("number literals", move || run_frontend(&file));
    let front = front.expect("start the checker").expect("run the checker");
    let error = front.diagnostics.into_iter().find(|it| it.is_error());
    error.map_or(String::new(), |it| format!("{} {}", it.code, it.message))
}

#[test]
fn a_literal_takes_the_type_of_the_other_operand() {
    assert_prints(
        "",
        &[
            (
                "let n = 5u64; println_str(f\"{3 < n} {5 == n} {9 <= n}\");",
                "true true false",
            ),
            (
                "let n = 5u8; println_str(f\"{(3 + n).wrapping_add(250)}\");",
                "2",
            ),
            (
                "let n = 7u8; println_str(f\"{100 / n} {100 % n} {4 & n}\");",
                "14 2 4",
            ),
            (
                "let n = 5u8; println_str(f\"{~(2 * (1 + n))} {~((1 + 2) * n)}\");",
                "243 240",
            ),
            (
                "let n = 5i8; println_str(f\"{-3 < n} {1 + 2 < n} {~5 < n}\");",
                "true true true",
            ),
            (
                "let n = 250u8; println_str(f\"{~5 == n} {n == ~5}\");",
                "true true",
            ),
            (
                "let n = 5.5f32; println_str(f\"{3.0 < n} {1.5 + n} {-1.5 * n}\");",
                "true 7.0 -8.25",
            ),
            ("let n = 5i128; println_str(f\"{3 < n}\");", "true"),
            (
                "let n = 5u64; println_str(f\"{9223372036854775808 > n}\");",
                "true",
            ),
            (
                "let o: Option[UInt8] = Some(3); println_str(f\"{Some(3) == o} {o == Some(4)}\");",
                "true false",
            ),
            (
                "let t = (3u8, 1.5f32); println_str(f\"{(3, 1.5) == t} {t == (4, 1.5)}\");",
                "true false",
            ),
            (
                "let v = [3u8]; println_str(f\"{[3] == v} {v == [4]}\");",
                "true false",
            ),
        ],
    );
}

#[test]
fn a_literal_takes_the_type_that_the_context_expects() {
    assert_prints(
        "",
        &[
            ("let n: UInt8 = ~5; println_str(f\"{n} {flip(~5)}\");", "250 5"),
            ("let mut n = 1u8; n = ~(1 + 2); println_str(f\"{n}\");", "252"),
            ("let n: Int32 = -(1 + 2); println_str(f\"{n.wrapping_sub(2147483647)}\");", "2147483646"),
            ("let n: Int8 = -(-(3)); println_str(f\"{n.wrapping_add(127)}\");", "-126"),
            ("let v: Vec[Int16] = [1, 2]; println_str(f\"{v[1].wrapping_add(32767)}\");", "-32767"),
            ("println_str(f\"{~first([5, 6])}\");", "250"),
            ("let v: Vec[Vec[UInt8]] = [[], [1, 2]]; println_str(f\"{~v[1][1]}\");", "253"),
            ("let v: Vec[Option[UInt8]] = [Some(3), None]; println_str(f\"{v == [Some(3), None]}\");", "true"),
            ("let v: Vec[(UInt8, Float32)] = [(3, 1.5)]; println_str(f\"{~v[0].0} {v[0].1}\");", "252 1.5"),
            ("let n = 200u8; let v: Vec[Int] = [n, 300]; println_str(f\"{v[0] + v[1]}\");", "500"),
            ("let r: Range[UInt8] = 0..3; for n in r { println_str(f\"{~n}\"); break; };", "255"),
            ("let n: UInt8 = same(3, 4); println_str(f\"{~n}\");", "252"),
            ("let n: UInt64 = loop { break 18446744073709551615; }; println_str(f\"{n}\");", "18446744073709551615"),
        ],
    );
}

#[test]
fn a_literal_takes_the_type_of_a_value_beside_it() {
    assert_prints(
        "",
        &[
            ("let n = 2u8; for x in 0..n { println_str(f\"{~x}\"); break; };", "255"),
            ("let n = 2i8; for x in -1..=n { println_str(f\"{x.wrapping_sub(127)}\"); break; };", "-128"),
            ("let n = 3u8; for x in n..5 { println_str(f\"{~x}\"); break; };", "252"),
            ("let n = 18446744073709551615u64; for x in 18446744073709551614..n { println_str(f\"{x}\"); };", "18446744073709551614"),
            ("let n = 2u8; let r = 0..n; for x in r { println_str(f\"{~x}\"); break; };", "255"),
            ("let n = 7u8; let v = [1, 2, n, 4]; println_str(f\"{~v[0]} {~v[3]}\");", "254 251"),
            ("let n = 2.5f32; let v = [1.5, n]; println_str(f\"{v[0] == 1.5f32}\");", "true"),
            ("let n = 7u8; println_str(f\"{~same(3, n)} {~same(n, 3)}\");", "252 248"),
            ("let n = 7u64; println_str(f\"{same(3, n)}\");", "3"),
            ("println_str(f\"{fold([1, 2], 3, |a, b| a + b)}\");", "6"),
            ("let n = 7u8; let p = Pair { a: 3, b: n }; println_str(f\"{~p.a}\");", "252"),
            ("let n = 7u8; let p = Pair { b: n, a: 3 }; println_str(f\"{~p.a}\");", "252"),
            ("let n = 7u8; match Two(3, n) { Two(a, _) => println_str(f\"{~a}\"), Zero => () };", "252"),
            ("let n = 7u8; match Two(n, 3) { Two(_, b) => println_str(f\"{~b}\"), Zero => () };", "252"),
            ("match Dot(3) { Dot(a) => println_str(f\"{~a}\"), _ => () };", "252"),
            ("match Line(3, 1.5) { Line(a, b) => println_str(f\"{~a} {b}\"), _ => () };", "252 1.5"),
            ("match Down(-3) { Down(a) => println_str(f\"{a}\"), _ => () };", "-3"),
            ("let n = 7u8; let x = if n > 3 { 3 } else { n }; println_str(f\"{~x}\");", "252"),
            ("let n = 7u8; let x = if n < 3 { n } else { 3 }; println_str(f\"{~x}\");", "252"),
            ("let n = 7u8; let x = if n < 3 { 1 } else if n < 5 { n } else { 3 }; println_str(f\"{~x}\");", "252"),
            ("let n = 7u64; let x = match n { 7 => 0, _ => n }; println_str(f\"{~x}\");", "18446744073709551615"),
            ("let n = 7u64; let x = match n { 1 => n, _ => 0 }; println_str(f\"{~x}\");", "18446744073709551615"),
        ],
    );
}

#[test]
fn parts_give_each_other_their_types_in_any_order() {
    // The empty values before the part that says their type were `E1212`.
    assert_prints(
        r#"
struct Node[T] { kids: Vec[T], item: T }
struct Three[T] { a: Option[T], b: Vec[Option[T]], c: T }
enum Tree[T] { Many(Vec[Tree[T]], T), Leaf }
fn kids[T](node: Node[T]) -> Int { vec_len(node.kids) }
"#,
        &[
            ("let n = Node { kids: [], item: 1.5 }; println_str(f\"{vec_len(n.kids)} {n.item}\");", "0 1.5"),
            ("let n = Node { kids: [], item: \"a\" }; println_str(f\"{vec_len(n.kids)} {n.item}\");", "0 a"),
            ("let n = 7u8; let p = Node { kids: [3], item: n }; println_str(f\"{~p.kids[0]}\");", "252"),
            ("println_str(f\"{kids(Node { kids: vec.new_vec(), item: 3 })}\");", "0"),
            ("let t = Three { a: None, b: [None()], c: 7u8 }; println_str(f\"{t.a == Some(7u8)} {~t.c}\");", "false 248"),
            ("let t = Three { b: [], a: Some(3), c: 7u8 }; println_str(f\"{t.a == Some(3u8)}\");", "true"),
            ("match Many([], 1.5) { Many(v, x) => println_str(f\"{vec_len(v)} {x}\"), Leaf => () };", "0 1.5"),
            ("match Many([Leaf(), Many([], \"b\")], \"a\") { Many(v, x) => println_str(f\"{vec_len(v)} {x}\"), Leaf => () };", "2 a"),
        ],
    );
}

#[test]
fn constants_follow_the_same_rule() {
    // `~5` was `-6` here, so the comparison was false.
    assert_prints(
        r#"
const LIMIT: UInt8 = 250;
const IS_LIMIT: Bool = ~5 == LIMIT;
const BELOW: Bool = 3 < LIMIT;
const INVERTED: UInt8 = ~5;
const NEXT: UInt8 = 1 + LIMIT;
"#,
        &[(
            "println_str(f\"{IS_LIMIT} {BELOW} {INVERTED} {NEXT}\");",
            "true true 250 251",
        )],
    );
}

#[test]
fn a_literal_outside_of_the_type_is_a_range_error() {
    let cases = [
        (
            "let n = 5u8; let _ = 300 < n;",
            "'300' is out of range for type 'UInt8'",
        ),
        (
            "let n = 5u8; let _ = -3 < n;",
            "'-3' is out of range for type 'UInt8'",
        ),
        (
            "let v: Vec[UInt8] = [300];",
            "'300' is out of range for type 'UInt8'",
        ),
        (
            "let n: UInt8 = ~300;",
            "'300' is out of range for type 'UInt8'",
        ),
        (
            "let n = 5u8; for x in n..300 { let _ = x; };",
            "'300' is out of range for type 'UInt8'",
        ),
        (
            "let n = 5u8; let _ = same(300, n);",
            "'300' is out of range for type 'UInt8'",
        ),
        (
            "let s = Dot(300);",
            "'300' is out of range for type 'UInt8'",
        ),
        (
            "let n = 5u8; let _ = 200 + 100 < n;",
            "always overflows 'UInt8'",
        ),
    ];
    for (source, expected) in cases {
        let error = first_error(source);
        assert!(error.contains(expected), "{source}: {error}");
    }
}

#[test]
fn integers_of_different_types_meet_in_the_widest_type_of_the_paths() {
    // `if c { i } else { n }` failed in the build, and the other order in the check.
    let declarations = r#"
fn pick(c: Bool, n: UInt8, i: Int) -> Int { if c { n } else { i } }
fn byte(n: Int) -> UInt8 { if n > 100 { 250 } else { byte(n + 50) } }
fn big(n: Int) -> Int { n * 1000 }
fn tail(c: Bool) -> Int { if c { byte(3) } else { big(3) } }
fn turn(k: UInt8, i: Int, n: UInt8, m: Int16) -> Int {
    let value = loop {
        if k == 0 { break n; };
        if k == 1 { break m; };
        break i;
    };
    value + 1000
}
"#;
    let head = "let i = 300; let n = 200u8; let m = -5i8; let c = n > 3;";
    let cases = [
        ("let x = if c { n } else { i }; println_str(f\"{x + 1000}\");", "1200"),
        ("let x = if c { i } else { n }; println_str(f\"{x + 1000}\");", "1300"),
        ("let x: Int = if !c { i } else if c { n } else { m }; println_str(f\"{x + 1000}\");", "1200"),
        ("println_str(f\"{pick(true, n, i)} {pick(false, n, i)} {tail(true)} {tail(false)}\");", "200 300 250 3000"),
        ("let x = match n { 1 => m, 200 => n, _ => i }; println_str(f\"{x + 1000}\");", "1200"),
        ("let x = match m { -5 => m, _ => 7i16 }; println_str(f\"{x.wrapping_sub(32767)}\");", "32764"),
        ("println_str(f\"{turn(0, i, n, -6)} {turn(1, i, n, -6)} {turn(2, i, n, -6)}\");", "1200 994 1300"),
        ("let x = 'o: loop { loop { if c { break 'o n; }; break; }; break 'o i; }; println_str(f\"{x + 1000}\");", "1200"),
        // The expected type holds both, and neither of them holds the other.
        ("let x: Int = if c { m } else { n }; let y: Int = match n { 1 => m, _ => n }; println_str(f\"{x} {y}\");", "-5 200"),
        ("let x: Int = loop { if !c { break m; }; break n; }; println_str(f\"{x}\");", "200"),
        ("let o = Some(if c { n } else { i }); println_str(f\"{o == Some(200)}\");", "true"),
        ("let x = if let Some(k) = Some(n) { k } else { i }; println_str(f\"{x + 1000}\");", "1200"),
        // The same for a part of a type.
        ("let o = loop { if !c { break None; }; break Some(n); }; println_str(f\"{o == Some(200u8)}\");", "true"),
    ];
    let cases = cases.map(|(source, line)| (format!("{head} {source}"), line));
    let cases: Vec<_> = cases
        .iter()
        .map(|(source, line)| (source.as_str(), *line))
        .collect();
    assert_prints(declarations, &cases);
}

#[test]
fn paths_without_a_common_type_are_errors() {
    let head = "let i = 300; let n = 200u8; let m = -5i8; let c = n > 3;";
    let cases = [
        ("let x = if c { m } else { n };", "E1220"),
        ("let x = match n { 1 => m, _ => n };", "E1221"),
        (
            "let x = loop { if c { break m; }; break n; };",
            "E1274 break type 'UInt8' does not match loop break type 'Int8'",
        ),
        // The second `if` is a path of the first one and needs a type of its own.
        (
            "let x = if c { i } else if c { n } else { m };",
            "E1220 if branches must have same type (then 'UInt8', else 'Int8')",
        ),
        ("while c { break n; };", "E1274"),
        ("let x = if c { Some(n) } else { Some(i) };", "E1220"),
        (
            "let x: UInt8 = if c { n } else { i };",
            "E1204 let binding 'x' expected type 'UInt8', found 'Int'",
        ),
    ];
    for (source, expected) in cases {
        let error = first_error(&format!("{head} {source}"));
        assert!(error.starts_with(expected), "{source}: {error}");
    }
}

#[test]
fn a_suffix_and_the_expected_type_go_first() {
    let cases = [
        // Nothing says the type of the parts.
        (
            "let p = Pair { a: [], b: [] };",
            "E1204 cannot infer concrete type for let binding",
        ),
        ("let n = 3u8; let _ = 3u16 < n;", "E1232"),
        // The sum is an `Int` here. A sum of `UInt8` could overflow.
        ("let n = 3u8; let x: Int = n + 3;", "E1230"),
        ("let n = 3u8; let x: Int = 3 + n;", "E1230"),
        // The count does not say the type of the value.
        ("let n = 3u8; let x: UInt64 = 1 << n;", "E1230"),
        ("let n = 3u8; let _ = 1 << n;", "E1230"),
        ("let n = 3.5; let _ = 2 * n;", "E1230"),
        (
            "let v: Vec[Int] = [1, \"a\"];",
            "E1214 the elements of this list have type 'Int', found 'String'",
        ),
    ];
    for (source, expected) in cases {
        let error = first_error(source);
        assert!(error.starts_with(expected), "{source}: {error}");
    }
}
