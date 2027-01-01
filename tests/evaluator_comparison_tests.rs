//! `liyana check` runs functions in the compiler (`src/contracts/solver/evaluate.rs`). Each
//! result has to be the one of the built program, in debug and in release. A difference is
//! a defect of the compiler.

use std::collections::BTreeMap;
use std::process::Command;

use liyana::contracts::trial::{run_without_arguments, RunEnd};
use tempfile::tempdir;

mod support;

use support::library::driver::run_frontend;

/// Checks that each of `cases`, which are expressions, gives the same text or the same
/// panic in the compiler and in the built programs. `helpers` are the functions for them.
/// At most `unknown` cases can be unknown to the compiler.
fn compare(helpers: &str, cases: &[String], unknown: usize) {
    let mut source = String::from(
        "import std.io;\nimport std.panic;\nimport std.string;\nimport std.vec;\n\
         import std.char;\nimport std.map;\nimport std.set;\nimport std.math;\nimport std.range;\n",
    );
    source.push_str(helpers);
    source.push_str(
        "\nfn report(name: String, end: Result[String, PanicInfo]) -> () effects { io } capabilities { io } {\n\
         \x20   match end {\n        Ok(text) => println_str(f\"{name} ok {text}\"),\n\
         \x20       Err(info) => println_str(f\"{name} panic {info.message}\"),\n    }\n}\n",
    );
    for (index, case) in cases.iter().enumerate() {
        source.push_str(&format!("fn case_{index}() -> String {{ {case} }}\n"));
    }
    let mut parts = Vec::new();
    for (part, chunk) in (0..cases.len()).collect::<Vec<_>>().chunks(50).enumerate() {
        let calls = chunk
            .iter()
            .map(|it| format!("    report(\"case_{it}\", panic.catch(case_{it}));\n"));
        let calls = calls.collect::<String>();
        source.push_str(&format!(
            "fn part_{part}() -> () effects {{ io }} capabilities {{ io }} {{\n{calls}}}\n"
        ));
        parts.push(format!("    part_{part}();\n"));
    }
    source.push_str(&format!(
        "fn main() -> Int effects {{ io }} capabilities {{ io }} {{\n{}    0\n}}\n",
        parts.concat()
    ));

    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, &source).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    let errors = front.diagnostics.iter().filter(|it| it.is_error());
    let errors = errors.map(|it| {
        let at = it.spans[0].start;
        let line = source[at..].lines().next().unwrap_or_default();
        format!("{} {}: {line}", it.code, it.message)
    });
    let errors = errors.collect::<Vec<_>>();
    assert!(errors.is_empty(), "{errors:#?}");
    let ends = run_without_arguments(&front, "case_");
    let ends = ends.into_iter().collect::<BTreeMap<_, _>>();
    assert_eq!(ends.len(), cases.len());

    for release in [false, true] {
        let program = dir.path().join(if release { "release" } else { "debug" });
        let mut build = Command::new(support::liyana());
        build.arg("build").arg(&file).arg("-o").arg(&program);
        if release {
            build.arg("--release");
        }
        let built = build.output().expect("run liyana build");
        assert!(
            built.status.success(),
            "{}{}",
            String::from_utf8_lossy(&built.stdout),
            String::from_utf8_lossy(&built.stderr)
        );
        let output = Command::new(&program).output().expect("run the program");
        assert!(output.status.success(), "{:?}", output.status);
        let output = String::from_utf8(output.stdout).expect("UTF-8");
        let lines = output.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), cases.len());
        let mut wrong = Vec::new();
        let mut not_known = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            let name = format!("case_{index}");
            let real = line.strip_prefix(&format!("{name} ")).expect("the name");
            let is_same = match &ends[&name] {
                RunEnd::Returned(text) => real.strip_prefix("ok ") == Some(text),
                RunEnd::Stopped(code) => real
                    .strip_prefix("panic ")
                    .is_some_and(|message| !code.is_empty() && message.starts_with(code)),
                RunEnd::Unknown | RunEnd::Limit => {
                    not_known.push(&cases[index]);
                    true
                }
            };
            if !is_same {
                wrong.push(format!(
                    "{}\n    compiler: {:?}\n    program:  {real}",
                    cases[index], ends[&name]
                ));
            }
        }
        assert!(
            wrong.is_empty(),
            "release: {release}, {} of {} are wrong\n{}",
            wrong.len(),
            cases.len(),
            wrong.join("\n")
        );
        assert!(
            not_known.len() <= unknown,
            "{} of {} are unknown: {not_known:#?}",
            not_known.len(),
            cases.len()
        );
    }
}

/// The name, the suffix of the methods, the smallest and the largest value.
const INTEGERS: [(&str, &str, &str, &str); 10] = [
    ("Int8", "i8", "-128", "127"),
    ("Int16", "i16", "-32768", "32767"),
    ("Int32", "i32", "-2147483648", "2147483647"),
    (
        "Int64",
        "i64",
        "-9223372036854775808",
        "9223372036854775807",
    ),
    (
        "Int128",
        "i128",
        "-170141183460469231731687303715884105728",
        "170141183460469231731687303715884105727",
    ),
    ("UInt8", "u8", "0", "255"),
    ("UInt16", "u16", "0", "65535"),
    ("UInt32", "u32", "0", "4294967295"),
    ("UInt64", "u64", "0", "18446744073709551615"),
    (
        "UInt128",
        "u128",
        "0",
        "340282366920938463463374607431768211455",
    ),
];

fn is_signed(ty: &str) -> bool {
    ty.starts_with("Int")
}

/// The values of an integer type to calculate with.
fn numbers(min: &str, max: &str, ty: &str) -> Vec<String> {
    let mut numbers = vec![min, max, "1", "7", "100"];
    numbers.push(if is_signed(ty) { "-1" } else { "2" });
    numbers.into_iter().map(String::from).collect()
}

#[test]
fn operators_of_integers_give_the_result_of_the_program() {
    let mut helpers = String::new();
    let mut cases = Vec::new();
    for (ty, _, min, max) in INTEGERS {
        for (name, op) in [
            ("add", "+"),
            ("sub", "-"),
            ("mul", "*"),
            ("div", "/"),
            ("rem", "%"),
            ("and", "&"),
            ("or", "|"),
            ("xor", "^"),
        ] {
            helpers.push_str(&format!(
                "fn {name}_{ty}(a: {ty}, b: {ty}) -> String {{ f\"{{a {op} b}}\" }}\n"
            ));
            for a in numbers(min, max, ty) {
                for b in numbers(min, max, ty) {
                    cases.push(format!("{name}_{ty}({a}, {b})"));
                }
            }
        }
        let bits: usize = ty
            .trim_start_matches(|c: char| !c.is_ascii_digit())
            .parse()
            .expect("bits");
        for (name, op) in [("shl", "<<"), ("shr", ">>"), ("ushr", ">>>")] {
            helpers.push_str(&format!(
                "fn {name}_{ty}(a: {ty}, b: {ty}) -> String {{ f\"{{a {op} b}}\" }}\n"
            ));
            for a in numbers(min, max, ty) {
                for by in [0, 1, bits - 1, bits.min(127)] {
                    cases.push(format!("{name}_{ty}({a}, {by})"));
                }
                if is_signed(ty) {
                    cases.push(format!("{name}_{ty}({a}, -1)"));
                }
            }
        }
        helpers.push_str(&format!(
            "fn not_{ty}(a: {ty}) -> String {{ f\"{{~a}}\" }}\n"
        ));
        helpers.push_str(&format!(
            "fn less_{ty}(a: {ty}, b: {ty}) -> String {{ f\"{{a < b}} {{a >= b}} {{a == b}}\" }}\n"
        ));
        for a in numbers(min, max, ty) {
            cases.push(format!("not_{ty}({a})"));
            cases.push(format!("less_{ty}({a}, 7)"));
        }
        if is_signed(ty) {
            helpers.push_str(&format!(
                "fn neg_{ty}(a: {ty}) -> String {{ f\"{{-a}}\" }}\n"
            ));
            for a in numbers(min, max, ty) {
                cases.push(format!("neg_{ty}({a})"));
            }
        }
    }
    compare(&helpers, &cases, 0);
}

#[test]
fn methods_and_conversions_of_integers_give_the_result_of_the_program() {
    let mut helpers = String::new();
    let mut cases = Vec::new();
    for (ty, _, min, max) in INTEGERS {
        helpers.push_str(&format!(
            "fn show_{ty}(v: Option[{ty}]) -> String {{ match v {{ Some(x) => f\"{{x}}\", None => \"none\" }} }}\n"
        ));
        for method in [
            "wrapping_add",
            "wrapping_sub",
            "wrapping_mul",
            "saturating_add",
            "saturating_sub",
            "saturating_mul",
            "checked_add",
            "checked_sub",
            "checked_mul",
            "checked_div",
            "checked_rem",
        ] {
            let result = match method.starts_with("checked") {
                true => format!("show_{ty}(a.{method}(b))"),
                false => format!("f\"{{a.{method}(b)}}\""),
            };
            helpers.push_str(&format!(
                "fn {method}_{ty}(a: {ty}, b: {ty}) -> String {{ {result} }}\n"
            ));
            for a in numbers(min, max, ty) {
                for b in [min, max, "7"] {
                    cases.push(format!("{method}_{ty}({a}, {b})"));
                }
            }
        }
        let is_signed = is_signed(ty);
        for method in ["wrapping_neg", "checked_neg", "saturating_neg"] {
            if method == "saturating_neg" && !is_signed {
                continue;
            }
            let result = match method.starts_with("checked") {
                true => format!("show_{ty}(a.{method}())"),
                false => format!("f\"{{a.{method}()}}\""),
            };
            helpers.push_str(&format!(
                "fn {method}_{ty}(a: {ty}) -> String {{ {result} }}\n"
            ));
            for a in numbers(min, max, ty) {
                cases.push(format!("{method}_{ty}({a})"));
            }
        }
    }
    for (from, _, min, max) in INTEGERS {
        for (to, suffix, _, _) in INTEGERS {
            if from == to {
                continue;
            }
            helpers.push_str(&format!(
                "fn to_{from}_{to}(a: {from}) -> String {{ f\"{{a.wrapping_to_{suffix}()}} \
                 {{a.saturating_to_{suffix}()}} {{show_{to}(a.checked_to_{suffix}())}}\" }}\n"
            ));
            for a in numbers(min, max, from) {
                cases.push(format!("to_{from}_{to}({a})"));
            }
        }
    }
    compare(&helpers, &cases, 0);
}

#[test]
fn floats_give_the_result_of_the_program() {
    let mut helpers = String::from(
        "fn sign(x: Float) -> String { if x < 0.0 { \"-\" } else { if x > 0.0 { \"+\" } else { if x == 0.0 { \"0\" } else { \"nan\" } } } }\n\
         fn order(a: Float, b: Float) -> String { f\"{a < b} {a <= b} {a > b} {a >= b} {a == b} {a != b}\" }\n\
         fn is_sum(a: Float, b: Float, c: Float) -> String { f\"{a + b == c} {a - b == c} {a * b == c} {a / b == c}\" }\n\
         fn single(a: Float) -> String { let x = a.to_f32(); f\"{x.to_f64() == a}\" }\n\
         fn from_int(a: Int) -> String { f\"{a.to_f64() == 9007199254740992.0}\" }\n\
         fn exact(x: Float) -> String { f\"{sign(math.sqrt(x))} {math.trunc(x) == x} {math.floor_float(x) < x} {math.ceil_float(x) > x} {math.round_float(x) == math.trunc(x)} {math.abs_float(x) == x}\" }\n",
    );
    let floats = [
        "0.0",
        "-0.0",
        "1.0",
        "-1.0",
        "0.1",
        "0.2",
        "0.3",
        "0.5",
        "1.5",
        "2.5",
        "-2.5",
        "1.0e300",
        "-1.0e300",
        "4.0",
        "300.7",
        "9007199254740993.0",
    ];
    let mut cases = Vec::new();
    for a in floats {
        cases.push(format!("single({a})"));
        cases.push(format!("exact({a})"));
        cases.push(format!("sign({a} * 1.0e300)"));
        cases.push(format!("sign({a} / {a})"));
        for b in ["0.0", "0.1", "0.2", "1.0e300"] {
            cases.push(format!("order({a}, {b})"));
            cases.push(format!("is_sum({a}, {b}, 0.30000000000000004)"));
        }
    }
    for a in ["9007199254740992", "9007199254740993", "9007199254740994"] {
        cases.push(format!("from_int({a})"));
    }
    for (to, suffix, _, _) in INTEGERS {
        helpers.push_str(&format!(
            "fn show_{to}(v: Option[{to}]) -> String {{ match v {{ Some(x) => f\"{{x}}\", None => \"none\" }} }}\n\
             fn to_{to}(a: Float) -> String {{ f\"{{a.saturating_to_{suffix}()}} {{show_{to}(a.checked_to_{suffix}())}}\" }}\n"
        ));
        cases.extend(floats.iter().map(|a| format!("to_{to}({a})")));
        cases.push(format!("to_{to}(0.0 / nothing())"));
    }
    helpers.push_str("fn nothing() -> Float { 0.0 }\n");
    compare(&helpers, &cases, 0);
}

#[test]
fn texts_and_characters_give_the_result_of_the_program() {
    let helpers = r#"
fn num(v: Option[Int]) -> String { match v { Some(x) => f"{x}", None => "none" } }
fn text(v: Option[String]) -> String { match v { Some(x) => f"<{x}>", None => "none" } }
fn all(v: Vec[String]) -> String { let mut out = f"{v.len()}"; for s in v { out = f"{out}<{s}>"; } out }
fn first(v: Option[Vec[String]]) -> String { match v { Some(x) => all(x), None => "none" } }
fn parsed(s: String) -> String { match string.parse_int(s) { Ok(n) => f"{n}", Err(e) => e } }
fn kinds(c: Char) -> String { f"{char.is_digit(c)} {char.is_alpha(c)} {char.is_whitespace(c)} {char.char_to_int(c)} {c}" }
fn code(n: Int) -> String { match char.int_to_char(n) { Some(c) => f"{c}", None => "none" } }
fn codes(s: String) -> String { let mut out = ""; for c in char.chars(s) { out = f"{out}{char.char_to_int(c)},"; } out }
fn order(a: String, b: String) -> String { f"{a < b} {a <= b} {a > b} {a >= b} {a == b} {a != b} {string.compare(a, b)}" }
fn joined(a: String, b: String) -> String { let mut t = a; t += b; t = t + "!"; t }
fn slice(s: String, a: Int, b: Int) -> String { s[a..b] }
fn char_range(a: Char, b: Char) -> String { let mut n = 0; for c in a..=b { n += 1; } f"{n}" }
fn class(c: Char) -> String { match c { 'a'..='f' => "low", 'A'..'F' => "up", '\'' => "quote", _ => "other" } }
"#;
    let texts = [
        "",
        "a",
        "ab",
        "abab",
        " a b ",
        "h\u{e9}llo w\u{f6}rld",
        "\u{1F600}x\u{1F600}",
        "a,b,,c",
        ",",
        "\u{a0}\u{2003}x\u{3000}",
    ];
    let mut cases = Vec::new();
    for s in texts {
        cases.push(format!(
            "f\"{{string.len(\"{s}\")}} {{string.char_count(\"{s}\")}} {{string.is_empty(\"{s}\")}} {{string.is_ascii(\"{s}\")}} {{string.byte_length(\"{s}\")}}\""
        ));
        cases.push(format!(
            "f\"<{{string.trim(\"{s}\")}}><{{string.trim_start(\"{s}\")}}><{{string.trim_end(\"{s}\")}}>\""
        ));
        cases.push(format!("codes(\"{s}\")"));
        cases.push(format!("char.from_chars(char.chars(\"{s}\"))"));
        for part in ["", "a", "b", ",", "\u{e9}", "ab"] {
            cases.push(format!(
                "f\"{{string.contains(\"{s}\", \"{part}\")}} {{string.starts_with(\"{s}\", \"{part}\")}} {{string.ends_with(\"{s}\", \"{part}\")}}\""
            ));
            cases.push(format!(
                "f\"{{num(string.index_of(\"{s}\", \"{part}\"))}} {{num(string.last_index_of(\"{s}\", \"{part}\"))}}\""
            ));
            cases.push(format!("all(string.split(\"{s}\", \"{part}\"))"));
            cases.push(format!("first(string.split_first(\"{s}\", \"{part}\"))"));
            cases.push(format!("string.replace(\"{s}\", \"{part}\", \"-\")"));
            cases.push(format!("order(\"{s}\", \"{part}\")"));
            cases.push(format!("joined(\"{s}\", \"{part}\")"));
        }
        for (a, b) in [(0, 1), (1, 3), (-2, 2), (2, 1), (0, 99), (5, 9)] {
            cases.push(format!("string.substring(\"{s}\", {a}, {b})"));
            cases.push(format!("slice(\"{s}\", {a}, {b})"));
        }
        for index in [-1, 0, 1, 2, 40] {
            cases.push(format!("text(string.char_at(\"{s}\", {index}))"));
            cases.push(format!("\"{s}\"[{index}]"));
        }
        cases.push(format!("string.repeat(\"{s}\", 3)"));
        cases.push(format!("string.join([\"{s}\", \"x\", \"{s}\"], \"{s}\")"));
    }
    for s in ["", "abC", "x1Z", "A-b"] {
        cases.push(format!("string.to_upper(\"{s}\")"));
        cases.push(format!("string.to_lower(\"{s}\")"));
    }
    for s in [
        "",
        " ",
        "0",
        "-0",
        "+7",
        "-",
        "+",
        " 42 ",
        "12a",
        "a12",
        "--1",
        "9223372036854775807",
        "9223372036854775808",
        "-9223372036854775808",
        "-9223372036854775809",
        "00012",
        "1 2",
        "99999999999999999999999x",
        "\u{661}",
    ] {
        cases.push(format!("parsed(\"{s}\")"));
    }
    for c in [
        "a",
        "Z",
        "0",
        " ",
        "\u{e9}",
        "\u{a0}",
        "\u{661}",
        "\u{1F600}",
        "_",
    ] {
        cases.push(format!("kinds('{c}')"));
        cases.push(format!("class('{c}')"));
    }
    for n in [
        -1, 65, 0xE9, 0xD7FF, 0xD800, 0xDFFF, 0xE000, 0x10FFFF, 0x110000,
    ] {
        cases.push(format!("code({n})"));
    }
    cases.push("char_range('a', 'z')".to_string());
    cases.push("char_range('z', 'a')".to_string());
    cases.push("char_range('\u{D7FF}', '\u{E000}')".to_string());
    cases.push("string.int_to_string(0 - 12)".to_string());
    cases.push("string.bool_to_string(true)".to_string());
    compare(helpers, &cases, 0);
}

#[test]
fn lists_and_maps_give_the_result_of_the_program() {
    let helpers = r#"
fn none() -> Vec[Int] { [] }
fn show(v: Vec[Int]) -> String { let mut out = ""; for x in v { out = f"{out}{x},"; } out }
fn num(v: Option[Int]) -> String { match v { Some(x) => f"{x}", None => "none" } }
fn taken(v: (Option[Int], Vec[Int])) -> String { let (a, b) = v; f"{num(a)}:{show(b)}" }
fn write(v: Vec[Int], i: Int, x: Int) -> String { let mut w = v; w[i] = x; f"{show(v)} {show(w)}" }
fn add_to(v: Vec[Int], i: Int, x: Int) -> String { let mut w = v; w[i] += x; show(w) }
fn read(v: Vec[Int], i: Int) -> String { f"{v[i]}" }
fn part(v: Vec[Int], a: Int, b: Int) -> String { show(v[a..b]) }
fn grid(i: Int, j: Int) -> String { let mut g = [[1, 2], [3, 4]]; let old = g; g[i][j] = 9; f"{show(g[0])}{show(g[1])}{show(old[0])}{show(old[1])}" }
struct Row { cells: Vec[Int], n: Int }
fn row(i: Int) -> String { let mut r = Row { cells: [1, 2, 3], n: 0 }; r.cells[i] = 7; r.n = r.cells.len(); f"{show(r.cells)}{r.n}" }
fn sorted(v: Vec[Int]) -> String { show(vec.sort(v, |a: Int, b: Int| -> Bool { a < b })) }
fn mapped(v: Vec[Int], k: Int) -> String { show(vec.map_vec(v, |x: Int| -> Int { x * k })) }
fn kept(v: Vec[Int]) -> String { show(vec.filter_vec(v, |x: Int| -> Bool { x % 2 == 1 })) }
fn folded(v: Vec[Int]) -> String { f"{vec.fold_vec(v, 0, |s: Int, x: Int| -> Int { s * 10 + x })}" }
fn found(v: Vec[Int]) -> String { f"{num(vec.find(v, |x: Int| -> Bool { x > 1 }))} {vec.any(v, |x: Int| -> Bool { x > 2 })} {vec.all(v, |x: Int| -> Bool { x > 0 })} {vec.count(v, |x: Int| -> Bool { x > 1 })}" }
fn twice(f: Fn(Int) -> Int, x: Int) -> Int { f(f(x)) }
fn captured(k: Int) -> String { let mut n = k; let g = |x: Int| -> Int { x + n }; n = 100; f"{twice(g, 1)} {n}" }
fn deep(v: Vec[Vec[Int]], w: Vec[Vec[Int]]) -> String { f"{v == w} {v != w}" }
fn changed_map() -> String { let mut m: Map[Int, Int] = map.new_map(); m = map.insert(m, 3, 30); m = map.insert(m, 1, 10); let n = map.size(m); m = map.insert(m, 3, 31); f"{n} {map.size(m)} {num(map.get(m, 3))} {num(map.get(m, 4))} {show(map.keys(m))} {show(map.values(m))}" }
fn removed_map() -> String { let mut m: Map[String, Int] = map.new_map(); m = map.insert(m, "b", 2); m = map.insert(m, "a", 1); m = map.insert(m, "c", 3); m = map.remove(m, "b"); m = map.remove(m, "x"); let mut out = ""; for e in map.entries(m) { out = f"{out}{e.key}={e.value};"; } f"{out}{map.contains_key(m, "a")}{map.contains_key(m, "b")}" }
fn filled(n: Int) -> Map[Int, Int] { let mut m: Map[Int, Int] = map.new_map(); for i in 0..n { m = map.insert(m, n - i, i); } m }
fn cleared_map() -> String { let full = filled(20); let keys = show(map.keys(full)); let n = map.clear(full); f"{keys}{map.size(n)}" }
fn updated_map(n: Int) -> String { let mut m: Map[Int, Vec[Int]] = map.new_map(); for i in 0..n { m = map.update(m, i % 3, [i], |v| vec.push(v, i * 10)); } let mut out = f"{map.size(m)}"; for e in map.entries(m) { out = f"{out} {e.key}={show(e.value)}"; } out }
fn panicking_update(n: Int) -> String { let mut m: Map[String, Int] = map.new_map(); m = map.update(m, "a", n, |v| 10 / v); f"{num(map.get(m, "a"))}" }
fn sets() -> String { let a = set.add(set.add(set.new_set(), 3), 1); let b = set.add(set.add(set.new_set(), 3), 5); f"{show(set.to_vec(set.union(a, b)))}{show(set.to_vec(set.intersection(a, b)))}{set.has(a, 1)}{set.set_size(b)}" }
fn missing(k: Int) -> String { let mut m: Map[Int, Int] = map.new_map(); m = map.insert(m, 1, 5); f"{m[k]}" }
fn ranges(a: Int, b: Int) -> String { let mut out = ""; for i in a..b { out = f"{out}{i},"; } for i in a..=b { out = f"{out}{i};"; } out }
fn bytes(a: UInt8, b: UInt8) -> String { let mut out = ""; for i in a..=b { out = f"{out}{i},"; } for i in a..b { out = f"{out}{i};"; } out }
fn pairs() -> String { let mut out = ""; for p in vec.enumerate([7, 8]) { out = f"{out}{p.index}:{p.value},"; } out }
fn zipped() -> String { let mut out = ""; for z in vec.zip([1, 2, 3], ["a", "b"]) { out = f"{out}{z.left}{z.right},"; } out }
"#;
    let mut cases = Vec::new();
    for v in ["none()", "[5]", "[3, 1, 2]", "[1, 1, 4, 2]"] {
        for index in [-1, 0, 1, 2, 3, 4, 9] {
            cases.push(format!("read({v}, {index})"));
            cases.push(format!("write({v}, {index}, 8)"));
            cases.push(format!("add_to({v}, {index}, 8)"));
            cases.push(format!("num(vec.get({v}, {index}))"));
            cases.push(format!("show(vec.set({v}, {index}, 8))"));
            cases.push(format!("show(vec.insert({v}, {index}, 8))"));
            cases.push(format!("show(vec.remove_at({v}, {index}))"));
            cases.push(format!("taken(vec.take_at({v}, {index}))"));
            cases.push(format!("taken(vec.swap_remove({v}, {index}))"));
            cases.push(format!("show(vec.slice({v}, {index}, 3))"));
            cases.push(format!("part({v}, {index}, 2)"));
        }
        for call in [
            "num(vec.first({v}))",
            "num(vec.last({v}))",
            "show(vec.push({v}, 9))",
            "show(vec.pop({v}))",
            "show(vec.reverse({v}))",
            "show(vec.append({v}, {v}))",
            "show(vec.clear({v}))",
            "show(vec.reserve({v}, 5))",
            "show(vec.shrink_to_fit({v}))",
            "f\"{vec.contains({v}, 1)} {num(vec.index_of({v}, 1))} {vec.is_empty({v})} {vec.vec_len({v})}\"",
            "sorted({v})",
            "mapped({v}, 3)",
            "kept({v})",
            "folded({v})",
            "found({v})",
        ] {
            cases.push(call.replace("{v}", v));
        }
    }
    for call in [
        "grid(0, 1)",
        "grid(1, 0)",
        "grid(2, 0)",
        "grid(0, 2)",
        "row(0)",
        "row(3)",
        "captured(5)",
        "deep([[1], [2, 3]], [[1], [2, 3]])",
        "deep([[1]], [[2]])",
        "deep([], [[]])",
        "changed_map()",
        "removed_map()",
        "cleared_map()",
        "updated_map(0)",
        "updated_map(7)",
        "panicking_update(5)",
        "panicking_update(0)",
        "sets()",
        "missing(1)",
        "missing(2)",
        "ranges(0, 3)",
        "ranges(3, 0)",
        "ranges(2, 2)",
        "bytes(253, 255)",
        "bytes(5, 3)",
        "pairs()",
        "zipped()",
        "ranges(9223372036854775806, 9223372036854775807)",
        "show(vec.range(2, 5))",
    ] {
        cases.push(call.to_string());
    }
    // `zipped`: `std.vec` and `std.iterator` both have a struct `ZipPair`, and the compiler
    // does not know here which one it is.
    compare(helpers, &cases, 1);
}

#[test]
fn contracts_and_control_flow_give_the_result_of_the_program() {
    let helpers = r#"
fn keep(n: Int) -> Int { let v = [n]; v[0] }
fn root(n: Int) -> Int requires n >= 0 { n * 2 }
fn small(n: Int) -> Int ensures result < 10 { n + 1 }
struct Span { low: Int, high: Int } invariant low <= high
impl Span { fn grow(&mut self, by: Int) -> () { self.high += by; } }
fn span(a: Int, b: Int) -> String { let s = Span { low: a, high: b }; f"{s.high - s.low}" }
fn grown(by: Int) -> String { let mut s = Span { low: 0, high: 3 }; s.grow(by); f"{s.high}" }
fn port(n: Int) -> String { f"{Port(n) + 1}" }
type Port = Int where 1 <= self && self <= 65535;
fn count(n: Int) -> String { let mut i = 0; while i < n invariant i < 5 { i += 1; } f"{i}" }
fn down(n: Int) -> Int decreases n { if n == 0 { 0 } else { down(n - 2) + 1 } }
enum Shape { Dot, Circle(Int), Pair(Int, Int) }
fn area(s: Shape) -> Int { match s { Dot => 0, Circle(r) if r > 5 => 1, Circle(r) => 3 * r, Pair(a, b) => a / b } }
fn early(n: Int) -> Int { let mut s = 0; for i in 0..n { if i == 2 { continue; } if i == 5 { return s; } s += i; } 100 + s }
fn labels(n: Int) -> Int { let mut c = 0; 'outer: for i in 0..n { for j in 0..n { if j > i { continue 'outer; } if i + j > 4 { break 'outer; } c += 1; } } c }
fn tried(a: Option[Int]) -> Option[Int] { let x = a?; Some(x + 1) }
fn num(v: Option[Int]) -> String { match v { Some(x) => f"{x}", None => "none" } }
fn fib(n: Int) -> Int { if n < 2 { n } else { fib(n - 1) + fib(n - 2) } }
fn lazy(a: Int, b: Int) -> Bool { b != 0 && a / b > 1 || b == 0 }
struct Point { x: Int, y: Int }
fn moved(p: Point) -> Point { Point { x: p.x + 1, y: p.y } }
fn same(a: Int, b: Int) -> String { f"{Point { x: a, y: b } == moved(Point { x: 0, y: 2 })}" }
trait Named[T] { fn name(self: T) -> String; }
impl Named[Point] { fn name(self: Point) -> String { "point" } }
fn call_name() -> String { let p = Point { x: 1, y: 2 }; p.name() }
fn id[T](x: T) -> T { x }
const FOUND: Int = 200;
const LOW: Int = 400;
const HIGH: Int = LOW + 99;
const STOP: String = "stop";
const FIRST: Char = 'a';
const LAST: Char = 'f';
struct Header { size: Int }
impl Header { const SIZE: Int = 12; const MOST: Int = 20; }
// A constant as a pattern: alone, in a range, of a type, and inside of a variant.
fn status(n: Int) -> String { match n { FOUND => "found", LOW..=HIGH => "error", HIGH.. => "high", _ => "other" } }
fn header(n: Int) -> String { match n { Header::SIZE => "size", Header::SIZE..Header::MOST => "more", _ => "other" } }
fn command(t: Option[String]) -> Int { match t { Some(STOP) => 1, Some(_) => 2, None => 3 } }
fn letter(c: Char) -> Bool { match c { FIRST..=LAST => true, _ => false } }
"#;
    let cases = [
        "f\"{root(keep(4))}\"",
        "f\"{root(keep(-1))}\"",
        "f\"{small(3)}\"",
        "f\"{small(keep(9))}\"",
        "span(1, 4)",
        "span(keep(4), 1)",
        "grown(2)",
        "grown(keep(-9))",
        "port(80)",
        "port(keep(65535))",
        "port(keep(0))",
        "count(3)",
        "count(keep(7))",
        "f\"{down(4)}\"",
        "f\"{down(keep(5))}\"",
        "f\"{area(Dot)}\"",
        "f\"{area(Circle(6))}\"",
        "f\"{area(Circle(2))}\"",
        "f\"{area(Pair(7, 2))}\"",
        "f\"{area(Pair(7, keep(0)))}\"",
        "f\"{early(4)}\"",
        "f\"{early(9)}\"",
        "f\"{labels(3)}\"",
        "f\"{labels(6)}\"",
        "num(tried(Some(4)))",
        "num(tried(None))",
        "f\"{fib(12)}\"",
        "f\"{lazy(6, 2)}\"",
        "f\"{lazy(6, 0)}\"",
        "f\"{lazy(1, 1)}\"",
        "same(1, 2)",
        "same(0, 2)",
        "call_name()",
        "f\"{id(5)}{id(\"x\")}{id('c')}\"",
        "status(200)",
        "status(399)",
        "status(400)",
        "status(499)",
        "status(500)",
        "header(11)",
        "header(12)",
        "header(19)",
        "header(20)",
        "f\"{command(Some(\"stop\"))}{command(Some(\"go\"))}{command(None)}\"",
        "f\"{letter('a')}{letter('f')}{letter('g')}\"",
    ];
    compare(helpers, &cases.map(String::from), 0);
}
