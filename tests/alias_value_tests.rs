//! A type alias makes values and patterns, as the type that it names does (defect 212).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::{tempdir, TempDir};

mod support;

/// A project with the modules `files`, such as `("ports", source)`. The entry is the
/// module `main`. The `module` lines are added.
fn project(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"aliases\"\nmain = \"src/main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), manifest).expect("write liyana.toml");
    let source_dir = dir.path().join("src");
    std::fs::create_dir_all(&source_dir).expect("create folder");
    for (module, source) in files {
        let file = source_dir.join(format!("{module}.liy"));
        std::fs::write(file, format!("module {module};\n{source}")).expect("write source");
    }
    let entry = source_dir.join("main.liy");
    (dir, entry)
}

fn aic(args: &[&str], entry: &Path) -> Output {
    let mut command = Command::new(support::liyana());
    command.args(args).arg(entry);
    command.env("LIYANA_LEAK_TRACE", "1");
    command.output().expect("run aic")
}

#[track_caller]
fn assert_lines_of(files: &[(&str, &str)], expected: &[&str]) {
    let (_dir, entry) = project(files);
    let output = aic(&["run", "--check-leaks"], &entry);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

/// Runs a program with the declarations `items` and the function body `body`.
#[track_caller]
fn assert_lines(items: &str, body: &str, expected: &[&str]) {
    assert_lines_of(&[("main", &program(items, body))], expected);
}

fn program(items: &str, body: &str) -> String {
    format!(
        "import std.io;\nimport std.vec;\n{items}\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n{body}\n    0\n}}\n"
    )
}

/// Checks that the module `main` has exactly these errors: the code, the text of the
/// source from the error on, the message, and a part of the help.
#[track_caller]
fn assert_errors_of(files: &[(&str, &str)], expected: &[(&str, &str, &str, &str)]) {
    let (_dir, entry) = project(files);
    let (_, source) = files
        .iter()
        .find(|(name, _)| *name == "main")
        .expect("main");
    let text = format!("module main;\n{source}");
    let output = aic(&["check", "--json"], &entry);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("json");
    let found = json.as_array().or_else(|| json["diagnostics"].as_array());
    let mut found: Vec<_> = (found.expect("diagnostics").iter())
        .filter(|it| it["severity"] == "error")
        .map(|it| {
            let start = it["spans"][0]["start"].as_u64().expect("a start") as usize;
            let help = it["help"].as_array().into_iter().flatten();
            let help: Vec<_> = help.filter_map(|it| it.as_str()).collect();
            let string = |name: &str| it[name].as_str().unwrap_or_default().to_string();
            (start, string("code"), string("message"), help.join(" | "))
        })
        .collect();
    found.sort();
    let fits = found.len() == expected.len()
        && (found.iter().zip(expected)).all(|((start, code, message, help), want)| {
            code == want.0
                && text[*start..].starts_with(want.1)
                && message == want.2
                && help.contains(want.3)
        });
    let found = found.iter().map(|it| (text[it.0..].lines().next(), it));
    let found: Vec<_> = found.collect();
    assert!(fits, "found={found:#?}\nexpected={expected:#?}");
}

#[track_caller]
fn assert_errors(items: &str, body: &str, expected: &[(&str, &str, &str, &str)]) {
    assert_errors_of(&[("main", &program(items, body))], expected);
}

const TYPES: &str = r#"
struct Port(Int);
struct Point { x: Int, y: Int = 4 }
impl Point {
    const SIZE: Int = 9;
    fn new(x: Int) -> Point { Point { x: x, y: 1 } }
    fn sum(self) -> Int { self.x + self.y }
}
enum Kind { One(Int), Two, Rec { a: Int } }
struct Unit;
type P2 = Port;
type P3 = P2;
type Spot = Point;
type Spot2 = Spot;
type Sort = Kind;
type Sort2 = Sort;
type U2 = Unit;
"#;

const GENERIC: &str = r#"
struct Both[A, B] { a: A, b: B }
impl[A, B] Both[A, B] {
    const N: Int = 5;
    fn of(a: A, b: B) -> Both[A, B] { Both { a: a, b: b } }
    fn with[C](a: A, b: B, c: C) -> (Both[A, B], C) { (Both { a: a, b: b }, c) }
}
struct Wrap[T](T);
enum Either[A, B] { Left(A), Right(B), Neither }
type Pair[T] = Both[T, T];
type IntPair = Both[Int, Int];
type Swap[A, B] = Both[B, A];
type Nested = Both[Option[Int], Vec[Int]];
type IW = Wrap[Int];
type GW[T] = Wrap[T];
type Twice[T] = Either[T, T];
type Same[T] = Twice[T];
type IntOr = Either[Int, String];
type OI = Option[Int];
type RI = Result[Int, String];
"#;

#[test]
fn an_alias_of_a_tuple_struct_makes_values_and_patterns() {
    let items = format!(
        "{TYPES}
const HTTP: P2 = P2(8);
const LAST: Int = P2::HIGH + 1;
impl Port {{ const LOW: Int = 7; const HIGH: Int = 9; }}
struct Server {{ port: P3 = P3(9) }}
fn number(port: Port) -> Int {{ match port {{ P2(1) => 100, P3(n) => n }} }}"
    );
    let body = r#"
    println_int(P2(80).0);
    println_int(P3(81).0);
    println_int(HTTP.0 + Server { }.port.0);
    let P2(n) = Port(3);
    println_int(n);
    println_str(match 9 { P2::LOW => "low", P2::LOW..=P3::HIGH => "in", _ => "out" });
    println_int(LAST);
    println_int(number(P2(1)) + number(Port(7)));
    if let Some(P2(n)) = Some(Port(4)) { println_int(n); };
    match Port(5) { p @ P2(1) => println_int(p.0), P2(1) | P2(2) => println_int(0), P2(n) => println_int(n) };
    let make = |n: Int| -> P2 { P2(n) };
    println_str(f"{make(6).0} {P2(7).0}");"#;
    let lines = ["80", "81", "17", "3", "in", "10", "107", "4", "5", "6 7"];
    assert_lines(&items, body, &lines);
}

#[test]
fn an_alias_of_a_struct_makes_values_and_patterns() {
    let body = r#"
    println_int(Spot { x: 3 }.sum());
    println_int(Spot2 { x: 3, y: 2 }.sum());
    let Spot { x, y } = Point { x: 1, y: 2 };
    println_int(x + y);
    match (Point { x: 1, y: 2 }) { Spot { x: 2, .. } => println_int(0), Spot2 { y, .. } => println_int(y) };
    println_int(Spot::new(3).sum() + Spot2::SIZE);
    println_int(Settings::default().size + Sizes::default().size);
    let u: Unit = U2;
    match u { U2 => println_str("unit") };"#;
    let items = format!(
        "{TYPES}
struct Conf {{ size: Int = 4 }}
struct Of[T] {{ size: Int = 5 }}
type Settings = Conf;
type Sizes = Of[Int];"
    );
    assert_lines(&items, body, &["7", "5", "3", "2", "13", "9", "unit"]);
}

#[test]
fn an_alias_of_an_enum_makes_values_and_patterns() {
    let items = format!(
        "{TYPES}
fn show(kind: Kind) -> Int {{
    match kind {{ Sort::One(1) | Sort::Two => 0, Sort2::One(n) => n, Sort::Rec {{ a }} => a * 2 }}
}}"
    );
    let body = r#"
    println_int(show(Sort::One(4)) + show(Sort2::One(1)));
    println_int(show(Sort::Two));
    println_int(show(Sort2::Rec { a: 4 }));
    if let Sort::Rec { a } = (Sort::Rec { a: 5 }) { println_int(a); };"#;
    assert_lines(&items, body, &["4", "0", "8", "5"]);
}

#[test]
fn an_alias_that_fixes_the_types_makes_values_and_patterns() {
    let body = r#"
    let pair = IntPair { a: 1, b: 2 };
    let IntPair { a, b } = pair;
    println_int(a + b);
    let nested = Nested { a: None(), b: [] };
    println_int(nested.a.unwrap_or(3) + nested.b.len());
    let small: UInt8 = 4;
    let IW(n) = IW(small);
    println_int(n);
    println_int(IntPair::of(5, 6).b + IntPair::N);
    match IntOr::Left(7) { IntOr::Left(n) => println_int(n), IntOr::Right(s) => println_str(s), IntOr::Neither => () };
    let none = IntOr::Neither;
    if let Either::Neither = none { println_str("neither"); };
    if let OI::Some(n) = OI::Some(8) { println_int(n); };
    let empty = OI::None;
    println_int(empty.unwrap_or(9));
    match RI::Err("bad") { RI::Ok(n) => println_int(n), RI::Err(text) => println_str(text) };"#;
    let lines = ["3", "3", "4", "11", "7", "neither", "8", "9", "bad"];
    assert_lines(GENERIC, body, &lines);
}

#[test]
fn an_alias_with_type_parameters_makes_values_and_patterns() {
    let body = r#"
    let pair = Pair { a: 1, b: 2 };
    let Pair { a, b } = pair;
    println_int(a + b);
    let words: Both[String, String] = Pair { a: "x", b: "y" };
    println_str(words.b);
    let open = Pair { a: Some(3), b: None() };
    println_int(open.b.unwrap_or(4));
    let swapped = Swap { a: 5, b: "five" };
    let right: Both[Int, String] = swapped;
    println_int(right.a);
    println_int(GW(6).0 + GW::[Int](7).0);
    println_int(Pair::of(8, 9).b);
    println_int(Pair::of(None(), Some(10)).a.unwrap_or(11));
    println_int(Pair::of::[Int](12, 13).a + Pair::N::[Int]);
    println_str(Pair::with(1, 2, "with").1);
    match Twice::Left(14) { Twice::Left(n) => println_int(n), Same::Right(n) => println_int(-n), Twice::Neither => () };
    let none: Either[Int, Int] = Same::Neither;
    if let Twice::Neither = none { println_str("neither"); };"#;
    let lines = [
        "3", "y", "4", "5", "13", "9", "11", "17", "with", "14", "neither",
    ];
    assert_lines(GENERIC, body, &lines);
}

const PORTS: &str = r#"
pub struct Port(pub Int);
pub struct Point { pub x: Int, y: Int }
impl Point { pub fn new(x: Int) -> Point { Point { x: x, y: 1 } } }
pub newtype Id = Int;
pub enum Kind { One(Int), Two }
type P2 = Port;
type Spot = Point;
type Key = Id;
type Sort = Kind;
"#;

#[test]
fn an_alias_of_another_module_makes_values() {
    let main = program(
        "import ports;\nimport other;\ntype P3 = P2;\ntype Mine = ports.Port;",
        r#"
    println_int(P2(1).0 + ports.P2(2).0 + P3(3).0 + Mine(4).0);
    if let Sort::One(n) = ports.Sort::One(5) { println_int(n); };
    let ports.Spot { x, .. } = Spot::new(6);
    println_int(x);
    println_int(other.make());"#,
    );
    // The same names mean other types here.
    let other = "struct P2 { n: Int }\nenum Sort { One(String) }\npub fn make() -> Int {\n    let p = P2 { n: 7 };\n    match Sort::One(\"x\") { Sort::One(_) => p.n }\n}\n";
    let files = [("main", &*main), ("ports", PORTS), ("other", other)];
    assert_lines_of(&files, &["10", "5", "6", "7"]);
}

#[test]
fn an_alias_with_one_name_in_two_modules_is_the_one_of_the_module() {
    let main = program(
        "import left;\nimport right;\ntype Name = Right;",
        "    println_int(left.make() + right.make());\n    println_str(Name(\"main\").0);\n    println_int(left.Name(3).0);",
    );
    let left = "pub struct Left(pub Int);\ntype Name = Left;\npub fn make() -> Int { Name(1).0 }\n";
    let right = "pub struct Right(pub String);\ntype Name = Right;\npub fn make() -> Int { match Name(\"ab\") { Name(text) => 2 } }\n";
    let files = [("main", &*main), ("left", left), ("right", right)];
    assert_lines_of(&files, &["3", "main", "3"]);
}

#[test]
fn another_meaning_of_the_name_stays() {
    let items = r#"
struct Port(Int);
struct Point { x: Int }
type Make = Port;
type T = Point;
type Red = Port;
type Count = Port;
type Pale = Point;
enum Tone { Pale { by: Int }, Full }
enum Color { Red, Blue(Int) }
trait Zero[T] { fn zero() -> T; }
impl Zero[Int] { fn zero() -> Int { 40 } }
fn zero_of[T: Zero](one: T) -> T { T::zero() }
fn Count(n: Int) -> Int { n + 1 }
fn is_red(color: Color) -> Bool { match color { Red => true, _ => false } }"#;
    let body = r#"
    let Make = |n: Int| -> Int { n * 2 };
    println_int(Make(4));
    println_int(zero_of(1) + T { x: 2 }.x);
    println_int(Count(5));
    println_bool(is_red(Red));
    let tone: Tone = Pale { by: 3 };
    match tone { Pale { by } => println_int(by), Full => () };"#;
    assert_lines(items, body, &["8", "42", "6", "true", "3"]);
}

#[test]
fn an_alias_of_a_refinement_type_checks_the_condition() {
    let items = "type Small = Int where self < 10;\ntype Tiny = Small;\nnewtype Even = Int where self % 2 == 0;\ntype Pairs = Even;\nnewtype Tag[T] = Int where self > 0;\ntype IntTag = Tag[Int];";
    let body = r#"
    println_int(Tiny(3) + Pairs(4).0);
    match Tiny::try_new(12) { Some(n) => println_int(n), None => println_str("none") };
    match Pairs::try_new(12) { Some(n) => println_int(n.0), None => println_str("none") };
    match IntTag::try_new(5) { Some(n) => println_int(n.0), None => println_str("none") };"#;
    assert_lines(items, body, &["7", "none", "12", "5"]);
    let body = "    let a = Tiny(12);\n    let b = Pairs(3);";
    let (_dir, entry) = project(&[("main", &program(items, body))]);
    let output = aic(&["check"], &entry);
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert_eq!(text.matches("error[E4006]").count(), 2, "{text}");
}

#[test]
fn errors_name_the_alias() {
    let body = r#"
    let a = P2(1, 2);
    let b = P2("x");
    let c = Spot { };
    let d = Spot { x: 1, z: 2 };
    let e = Spot { x: "x" };
    let f = Spot(1, 2);
    let g = Sort::Nope(4);
    let h = Sort::One("x");
    let i = Sort::Two(1);
    let j = Sort { a: 1 };
    let k = U2();"#;
    let expected = [
        (
            "E1213",
            "P2(1, 2)",
            "tuple struct 'P2' takes 1 field(s), got 2",
            "",
        ),
        (
            "E1226",
            "\"x\");",
            "field 'P2.0' expects 'Int', found 'String'",
            "",
        ),
        (
            "E1227",
            "Spot { }",
            "missing field 'Spot.x' in struct literal",
            "",
        ),
        (
            "E1225",
            "z: 2 }",
            "struct member 'Spot.z' does not exist",
            "",
        ),
        (
            "E1226",
            "\"x\" }",
            "field 'Spot.x' expects 'Int', found 'String'",
            "",
        ),
        (
            "E1218",
            "Spot(1, 2)",
            "unknown callable 'Spot'",
            "write `Spot { field: value }`",
        ),
        (
            "E1244",
            "Sort::Nope",
            "unknown variant 'Nope' for enum 'Sort'",
            "",
        ),
        (
            "E1216",
            "\"x\");",
            "variant 'Sort::One' payload type mismatch: expected 'Int', found 'String'",
            "",
        ),
        (
            "E1217",
            "Sort::Two(1)",
            "variant 'Sort::Two' takes no payload",
            "",
        ),
        ("E1224", "Sort {", "unknown struct 'Sort'", ""),
        (
            "E1213",
            "U2()",
            "unit struct 'U2' is a value: write `U2` without parentheses",
            "",
        ),
    ];
    assert_errors(TYPES, body, &expected);
}

#[test]
fn a_value_has_to_have_the_types_of_the_alias() {
    let body = r#"
    let a = IntPair { a: 1, b: "x" };
    let b = Pair { a: 1, b: "x" };
    let c = IW("x");
    let d = IntOr::Left("x");
    let e = OI::Some("x");
    let f = Pair::of(1, "x");
    let g: Both[String, Int] = IntPair { a: 1, b: 2 };"#;
    let expected = [
        (
            "E1226",
            "\"x\" };",
            "field 'IntPair.b' expects 'Int', found 'String'",
            "",
        ),
        (
            "E1226",
            "\"x\" };",
            "field 'Pair.b' expects 'Int', found 'String'",
            "",
        ),
        (
            "E1226",
            "\"x\");",
            "field 'IW.0' expects 'Int', found 'String'",
            "",
        ),
        (
            "E1216",
            "\"x\");",
            "variant 'IntOr::Left' payload type mismatch: expected 'Int', found 'String'",
            "",
        ),
        (
            "E1216",
            "\"x\");",
            "variant 'OI::Some' payload type mismatch: expected 'Int', found 'String'",
            "",
        ),
        (
            "E1214",
            "\"x\");",
            "argument 2 to 'Pair::of' expected 'Int', found 'String'",
            "",
        ),
        (
            "E1204",
            "let g",
            "let binding 'g' expected type 'Both[String, Int]', found 'Both[Int, Int]'",
            "",
        ),
    ];
    assert_errors(GENERIC, body, &expected);
}

#[test]
fn a_pattern_has_to_fit_the_alias() {
    let items = format!(
        "{TYPES}{GENERIC}
fn a(value: Both[Int, String]) -> Int {{ match value {{ Pair {{ a, .. }} => a }} }}
fn b(value: Wrap[String]) -> Int {{ match value {{ IW(n) => n }} }}
fn c(value: Kind) -> Int {{ match value {{ Sort::Two => 1 }} }}
fn d(value: Point) -> Int {{ match value {{ P2(n) => n }} }}
fn e(value: Point) -> Int {{ match value {{ Spot {{ z, .. }} => 1 }} }}
fn f(value: Option[String]) -> Int {{ match value {{ OI::Some(n) => n, _ => 0 }} }}"
    );
    let expected = [
        (
            "E1245",
            "Pair {",
            "struct pattern 'Pair' does not match scrutinee type 'Both[Int, String]'",
            "`Pair` stands for `Both[Int, Int]`",
        ),
        (
            "E1245",
            "IW(n)",
            "struct pattern 'IW' does not match scrutinee type 'Wrap[String]'",
            "`IW` stands for `Wrap[Int]`",
        ),
        (
            "E1249",
            "match value { Sort::Two",
            "non-exhaustive match: missing variants `One`, `Rec`",
            "",
        ),
        (
            "E1245",
            "P2(n)",
            "struct pattern 'P2' does not match scrutinee type 'Point'",
            "",
        ),
        (
            "E1245",
            "z,",
            "unknown field 'Spot.z' in struct pattern",
            "",
        ),
        (
            "E1245",
            "OI::Some(n)",
            "variant pattern 'OI::Some' not valid for type 'Option[String]'",
            "`OI` stands for `Option[Int]`",
        ),
    ];
    assert_errors(&items, "", &expected);
}

#[test]
fn an_alias_opens_no_private_field() {
    let main = program(
        "import ports;",
        "    let a = Spot { x: 1, y: 2 };\n    let b = Key(3);\n    let Spot { x, y } = Spot::new(3);",
    );
    let hidden =
        |name: &str| format!("field '{name}' is private and not accessible from this module");
    let (spot, key) = (hidden("Spot.y"), hidden("Key.0"));
    let expected = [
        ("E2102", "y: 2 }", &*spot, "mark 'Point.y' as `pub`"),
        ("E2102", "3)", &*key, "mark 'Id.0' as `pub`"),
        ("E2102", "y }", &*spot, "mark 'Point.y' as `pub`"),
    ];
    assert_errors_of(&[("main", &main), ("ports", PORTS)], &expected);

    let main = program(
        "import left;\nimport right;",
        "    let a = Mark::One(1);\n    let b = Spot { x: 1 };\n    let c = Name { x: 1 };",
    );
    let left = "enum Kind { One(Int) }\nstruct Point { x: Int }\ntype Mark = Kind;\ntype Spot = Point;\npub struct Left { pub x: Int }\ntype Name = Left;";
    let right = "pub struct Right { pub x: Int }\ntype Name = Right;";
    let expected = [
        (
            "E2102",
            "Mark::One",
            "enum 'left.Kind' is private and not accessible from this module",
            "",
        ),
        (
            "E2102",
            "Spot {",
            "type 'left.Point' is private and not accessible from this module",
            "",
        ),
        (
            "E2104",
            "Name {",
            "type name 'Name' is ambiguous: module 'left' and module 'right' declare it",
            "`left.Name` or `right.Name`",
        ),
    ];
    let files = [("main", &*main), ("left", left), ("right", right)];
    assert_errors_of(&files, &expected);
}

/// `liyana patch` finds an arm by the alias and checks the new one.
#[test]
fn a_patch_can_name_the_alias() {
    let items = "enum Kind { One(Int), Two }\ntype Sort = Kind;\nfn size(kind: Kind) -> Int {\n    match kind {\n        Sort::One(n) => n,\n        Sort::Two => 0,\n    }\n}";
    let (dir, entry) = project(&[(
        "main",
        &program(items, "    println_int(size(Sort::One(1)));"),
    )]);
    let patch = dir.path().join("patch.json");
    let operations = r#"{"operations": [{
        "kind": "add_match_arm", "target_function": "size", "match_index": 0,
        "before_pattern": "Sort::One(n)", "arm_pattern": "Sort::One(1)", "body": "7"
    }]}"#;
    std::fs::write(&patch, operations).expect("write");
    let output = Command::new(support::liyana())
        .args(["patch", "--apply", "--project"])
        .args([&entry, &patch])
        .output()
        .expect("liyana patch");
    assert!(output.status.success(), "{output:?}");
    let output = aic(&["run"], &entry);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n", "{output:?}");
}

#[test]
fn the_formatter_keeps_the_alias() {
    let body = "    let P2(n) = P2(80);\n    let Spot { x, y } = Spot { x: 1 };\n    if let Sort::One(m) = Sort::One(4) {\n        println_int(m + n + x + y);\n    };";
    let (_dir, entry) = project(&[("main", &program(TYPES, body))]);
    let output = aic(&["fmt"], &entry);
    assert!(output.status.success(), "{output:?}");
    let text = std::fs::read_to_string(&entry).expect("read");
    for part in [
        "let P2(n) = P2(80);",
        "let Spot { x, y } = Spot {x: 1};",
        "Sort::One(m) = Sort::One(4)",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
    let output = aic(&["run"], &entry);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "89\n",
        "{output:?}"
    );
}
