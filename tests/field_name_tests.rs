//! `#[name("userId")]`: the name of a field in written data (#570). The names in an error
//! of `std.json` and the help for a variant that has a value are here, too.

use std::process::{Command, Output};

use liyana::diagnostics::Diagnostic;
use tempfile::tempdir;

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

/// Runs `liyana` with `args` and a file that has `source`. Returns the file as it is then, too.
fn aic(args: &[&str], source: &str) -> (Output, String) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write source");
    let mut command = Command::new(support::liyana());
    let output = command.args(args).arg(&file).output().expect("run aic");
    let source = std::fs::read_to_string(&file).expect("read source");
    (output, source)
}

fn assert_lines(source: &str, expected: &[&str]) {
    let (output, _) = aic(&["run", "--check-leaks"], source);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

/// The findings of `source`: the code, the text of the source at the place, the message,
/// and the help.
fn findings(source: &str) -> Vec<(String, String, String, String)> {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write source");
    let front = run_on_compiler_stack("field names", move || run_frontend(&file));
    let front = front.expect("start the checker").expect("run the checker");
    let shown = |diagnostic: &Diagnostic| {
        let span = diagnostic.spans.first().expect("a span");
        (
            diagnostic.code.clone(),
            source[span.start..span.end].to_string(),
            diagnostic.message.clone(),
            diagnostic.help.join(" | "),
        )
    };
    front.diagnostics.iter().map(shown).collect()
}

const PAGE: &str = r#"
import std.io;
import std.json;
import std.map;
import std.string;
import std.traits;
import std.vec;

#[derive(Debug, Serialize, Deserialize)]
struct Note { title: String, #[name("wordCount")] words: Int32 }

#[derive(Debug, Serialize, Deserialize)]
enum Shape { Dot, Circle(Int), Box { #[name("theWidth")] w: Int } }

#[derive(Debug, Serialize, Deserialize)]
struct Range { low: Int, high: Int } invariant low <= high

#[derive(Debug)]
struct Celsius { degrees: Float }
impl Serialize[Celsius] {
    fn to_json(self: Celsius) -> Result[JsonValue, JsonError] {
        if self.degrees < -300.0 { Err(InvalidInput("")) } else { Ok(encode_float(self.degrees)) }
    }
}
impl Deserialize[Celsius] {
    fn from_json(value: JsonValue) -> Result[Celsius, JsonError] {
        let degrees = decode_float(value)?;
        if degrees < -300.0 { Err(InvalidInput("degrees")) } else { Ok(Celsius { degrees: degrees }) }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Page {
    #[name("allNotes")]
    notes: Vec[Note],
    shapes: Vec[Shape],
    scores: Map[String, Range],
    #[name("tem-p")]
    temps: Vec[Celsius],
    pair: (Int, Vec[Bool]),
}

fn why(error: JsonError) -> String {
    match error {
        InvalidJson => "no JSON",
        InvalidType(path) => f"type {path}",
        MissingField(path) => f"missing {path}",
        InvalidNumber(path) => f"number {path}",
        InvalidString(path) => f"string {path}",
        InvalidInput(path) => f"input {path}",
        Internal => "internal",
        UnknownVariant(path, text) => f"{path}: {text}",
    }
}

fn load(text: String) -> Result[Page, JsonError] { Page::from_json(parse(text)?) }

fn turn(notes: String, shapes: String, scores: String, temps: String, pair: String) -> () effects { io } capabilities { io } {
    match load(f"{{\"allNotes\":[{notes}],\"shapes\":[{shapes}],\"scores\":{{{scores}}},\"tem-p\":[{temps}],\"pair\":{pair}}}") {
        Ok(page) => match page.to_json() {
            Ok(json) => println_str(json.raw),
            Err(error) => println_str(why(error)),
        },
        Err(error) => println_str(why(error)),
    }
}
"#;

#[test]
fn a_field_has_its_other_name_in_both_directions() {
    let source = r#"
#[derive(Debug, Serialize, Deserialize)]
struct Names {
    #[name("z")] a: Int,
    b: Int,
    // The names of two fields can change places.
    #[name("d")] c: Int,
    #[name("c")] d: Int,
    #[name("first \"name\" é")] e: Int,
}

#[derive(Serialize, Deserialize)]
struct Pair[T] { #[name("leftOne")] left: T, right: T }

fn main() -> Int effects { io } capabilities { io } {
    turn("{\"title\":\"a\",\"wordCount\":3}", "{\"tag\":\"Box\",\"value\":{\"theWidth\":4}}", "", "1.5", "{\"0\":1,\"1\":[]}");
    let names = Names { a: 1, b: 2, c: 3, d: 4, e: 5 };
    println_str(names.debug());
    match names.to_json() {
        Ok(json) => {
            println_str(json.raw);
            match Names::from_json(json) { Ok(back) => println_str(back.debug()), Err(error) => println_str(why(error)) };
        },
        Err(error) => println_str(why(error)),
    };
    match encode(Pair { left: "l", right: "r" }) { Ok(json) => println_str(json.raw), Err(error) => println_str(why(error)) };
    let marker: Option[Pair[Bool]] = None();
    match schema(marker) { Ok(text) => println_str(text), Err(error) => println_str(why(error)) };
    // The name of the source is no name in the text.
    match parse("{\"left\":true,\"right\":true}") {
        Ok(json) => match decode_with(json, marker) { Ok(_) => println_str("read"), Err(error) => println_str(why(error)) },
        Err(error) => println_str(why(error)),
    };
    0
}
"#;
    assert_lines(
        &format!("{PAGE}{source}"),
        &[
            r#"{"allNotes":[{"title":"a","wordCount":3}],"pair":{"0":1,"1":[]},"scores":{},"shapes":[{"tag":"Box","value":{"theWidth":4}}],"tem-p":[1.5]}"#,
            "Names { a: 1, b: 2, c: 3, d: 4, e: 5 }",
            r#"{"b":2,"c":4,"d":3,"first \"name\" é":5,"z":1}"#,
            "Names { a: 1, b: 2, c: 3, d: 4, e: 5 }",
            r#"{"leftOne":"l","right":"r"}"#,
            r#"{"kind":"struct","name":"Pair[Bool]","fields":[{"name":"leftOne","type":{"kind":"bool"}},{"name":"right","type":{"kind":"bool"}}]}"#,
            "missing leftOne",
        ],
    );
}

/// A missing field, a wrong type and a wrong number, each in a list and in a struct, and
/// the other errors. Each one has the names of the text, and never a value of it.
#[test]
fn an_error_says_where_it_is() {
    let source = r#"
fn main() -> Int effects { io } capabilities { io } {
    let note = "{\"title\":\"a\",\"wordCount\":3}";
    let pair = "{\"0\":1,\"1\":[true]}";
    turn(f"{note},{{\"title\":\"b\"}}", "", "", "", pair);
    turn(f"{note},{{\"title\":5,\"wordCount\":1}}", "", "", "", pair);
    turn(f"{note},{note},{{\"title\":\"x\",\"wordCount\":1.5}}", "", "", "", pair);
    turn(f"{note},7", "", "", "", pair);
    turn("", "", "", "", "{\"1\":[true]}");
    turn("", "", "", "", "{\"0\":\"secret\",\"1\":[true]}");
    turn("", "", "", "", "{\"0\":99999999999999999999,\"1\":[true]}");
    turn("", "", "", "", "{\"0\":1,\"1\":[true,false,1]}");
    turn("", "{\"tag\":\"Dto\",\"value\":null}", "", "", pair);
    turn("", "{\"tag\":\"Box\",\"value\":{\"w\":4}}", "", "", pair);
    turn("", "{\"tag\":\"Dot\",\"value\":3}", "", "", pair);
    turn("", "{\"value\":3}", "", "", pair);
    turn("", "", "\"ok\":{\"low\":1,\"high\":2},\"no\":{\"low\":3,\"high\":2}", "", pair);
    // An `impl` of the program names the part that it knows, or no part.
    turn("", "", "", "1.0,-301.0", pair);
    turn("", "", "", "1.0,\"x\"", pair);
    match load("7") { Ok(_) => println_str("read"), Err(error) => println_str(why(error)) };
    match load("{\"allNotes\"") { Ok(_) => println_str("read"), Err(error) => println_str(why(error)) };
    match decode_int(encode_null()) { Ok(_) => println_str("read"), Err(error) => println_str(why(error)) };
    // Also when a value has no form as JSON.
    let cold = Page { notes: [], shapes: [], scores: map.new_map(), temps: [Celsius { degrees: 0.0 }, Celsius { degrees: -400.0 }], pair: (1, []) };
    match cold.to_json() { Ok(_) => println_str("written"), Err(error) => println_str(why(error)) };
    let empty = string.substring("k", 0, 0);
    match encode(map.insert(map.new_map(), empty, 0.0 / 0.0)) { Ok(_) => println_str("written"), Err(error) => println_str(why(error)) };
    match encode(map.insert(map.new_map(), "k", (1, 0.0 / 0.0))) { Ok(_) => println_str("written"), Err(error) => println_str(why(error)) };
    0
}
"#;
    assert_lines(
        &format!("{PAGE}{source}"),
        &[
            "missing allNotes[1].wordCount",
            "type allNotes[1].title",
            "number allNotes[2].wordCount",
            "type allNotes[1]",
            "missing pair.0",
            "type pair.0",
            "number pair.0",
            "type pair.1[2]",
            "shapes[0].tag: unknown variant 'Dto', expected one of 'Dot', 'Circle', 'Box'",
            "missing shapes[0].value.theWidth",
            "type shapes[0].value",
            "missing shapes[0].tag",
            "input scores.no",
            r#"input ["tem-p"][1].degrees"#,
            r#"type ["tem-p"][1]"#,
            "type ",
            "no JSON",
            "type ",
            r#"input ["tem-p"][1]"#,
            "number [\"\"]",
            "number k.1",
        ],
    );
}

/// The key of a map comes from outside, so it cannot fill a log or change a terminal.
#[test]
fn a_key_is_short_and_safe_in_a_path() {
    let source = r#"
struct Deep { following: Vec[Deep], n: Int }

fn show(text: String) -> () effects { io } capabilities { io } {
    let marker: Option[Map[String, Int]] = None();
    match parse(text) {
        Ok(json) => match decode_with(json, marker) { Ok(_) => println_str("read"), Err(error) => println_str(why(error)) },
        Err(error) => println_str(why(error)),
    }
}

fn main() -> Int effects { io } capabilities { io } {
    for key in ["a_1", "", "a.b", "a \\\"b\\\\", "\\n\\u001b[31m", "\\u007f\\u0085\\u202e\\u2066\\u2028", "é😀"] {
        show(f"{{\"{key}\":null}}");
    };
    let mut long = "";
    for _ in 0..21 { long = f"{long}key"; };
    show(f"{{\"{long}x\":null}}");
    show(f"{{\"{long}é\":null}}");
    let mut inner = "1";
    for _ in 0..60 { inner = f"{{\"n\":1,\"following\":[{inner}]}}"; };
    let marker: Option[Deep] = None();
    match parse(inner) {
        Ok(json) => match decode_with(json, marker) {
            Err(InvalidType(path)) => println_str(f"{len(path)} {ends_with(path, "...")}"),
            _ => println_str("other"),
        },
        Err(error) => println_str(why(error)),
    };
    0
}
"#;
    let key = "key".repeat(21);
    assert_lines(
        &format!("{PAGE}{source}"),
        &[
            "type a_1",
            r#"type [""]"#,
            r#"type ["a.b"]"#,
            r#"type ["a \"b\\"]"#,
            r#"type ["\u000a\u001b[31m"]"#,
            r#"type ["\u007f\u0085\u202e\u2066\u2028"]"#,
            r#"type ["é😀"]"#,
            &format!("type {key}x"),
            &format!("type [\"{key}...\"]"),
            "515 true",
        ],
    );
}

#[test]
fn a_wrong_name_is_an_error() {
    let cases = [
        // Two fields with one name.
        (
            "struct A { #[name(\"b\")] a: Int, b: Int }",
            vec![(
                "E1395",
                "#[name(\"b\")]",
                "the fields 'a' and 'b' both have the name \"b\" in written data",
            )],
        ),
        (
            "struct A { b: Int, #[name(\"b\")] a: Int }",
            vec![(
                "E1395",
                "#[name(\"b\")]",
                "the fields 'b' and 'a' both have",
            )],
        ),
        (
            "enum A { B { #[name(\"x\")] a: Int, #[name(\"x\")] b: Int } }",
            vec![(
                "E1395",
                "#[name(\"x\")]",
                "the fields 'a' and 'b' both have the name \"x\"",
            )],
        ),
        // The form of the attribute.
        (
            "struct A { #[name] a: Int }",
            vec![("E1396", "#[name]", "takes one text")],
        ),
        (
            "struct A { #[name(\"\")] a: Int }",
            vec![("E1396", "#[name(\"\")]", "takes one text")],
        ),
        (
            "struct A { #[name(b)] a: Int }",
            vec![("E1396", "#[name(b)]", "takes one text")],
        ),
        (
            "struct A { #[name(3)] a: Int }",
            vec![("E1396", "#[name(3)]", "takes one text")],
        ),
        (
            "struct A { #[name(\"b\", \"c\")] a: Int }",
            vec![("E1396", "#[name(\"b\", \"c\")]", "takes one text")],
        ),
        (
            "struct A { #[name(\"b\")] #[name(\"c\")] a: Int }",
            vec![("E1396", "#[name(\"c\")]", "is there twice")],
        ),
        // Only a field with a name can have another one.
        (
            "#[name(\"b\")] struct A { a: Int }",
            vec![("E1376", "#[name(\"b\")]", "not supported on a struct")],
        ),
        (
            "enum A { #[name(\"b\")] B, C }",
            vec![(
                "E1376",
                "#[name(\"b\")]",
                "not supported on an enum variant",
            )],
        ),
        (
            "struct A(#[name(\"b\")] Int);",
            vec![("E1376", "#[name(\"b\")]", "a field without a name")],
        ),
        (
            "#[name(\"b\")] fn f() -> Int { 1 }",
            vec![("E1376", "#[name(\"b\")]", "not supported on a function")],
        ),
    ];
    for (item, expected) in cases {
        let source = format!("{item}\nfn main() -> Int {{ 0 }}\n");
        let found = findings(&source);
        let matches = found.len() == expected.len()
            && found.iter().zip(&expected).all(|(found, want)| {
                found.0 == want.0 && found.1 == want.1 && found.2.contains(want.2)
            });
        assert!(matches, "{item}: found={found:#?}");
        assert!(found.iter().all(|found| !found.3.is_empty()), "{found:#?}");
    }
}

/// `liyana fmt` keeps the attribute, and its form does not change a second time.
#[test]
fn the_formatter_keeps_the_name() {
    let source = "struct A { #[name(\"x\")] a: Int, b: Int }\n\
                  enum B { C { #[name(\"y\")] a: Int, b: Int }, D }\n\
                  fn main() -> Int { 0 }\n";
    let (output, once) = aic(&["fmt"], source);
    assert!(output.status.success(), "{output:?}");
    assert!(once.contains("    #[name(\"x\")]\n    a: Int,\n"), "{once}");
    assert!(
        once.contains("C { #[name(\"y\")] a: Int, b: Int }"),
        "{once}"
    );
    let (_, twice) = aic(&["fmt"], &once);
    assert_eq!(once, twice);
}

/// A program for an older version, whose variant had no value, gets the new form.
#[test]
fn a_variant_that_has_a_value_now_says_how_to_write_it() {
    let source = r#"import std.json;
enum Shape { Circle(Int), Pair(Int, String), Rect { w: Int, h: Int }, Dot }
fn area(shape: Shape) -> Int {
    match shape { Circle => 1, Pair => 2, Rect => 3, Dot => 4 }
}
fn why(error: JsonError) -> Int {
    match error { MissingField => 1, JsonError::InvalidInput => 2, UnknownVariant => 3, _ => 4 }
}
fn a() -> JsonError { InvalidInput }
fn b() -> JsonError { InvalidInput() }
fn c() -> JsonError { UnknownVariant("x") }
fn d() -> Shape { Shape::Rect }
fn main() -> Int { 0 }
"#;
    let expected = [
        (
            "E1242",
            "Circle",
            "declared as `Circle(Int)`: write `Circle(_)`, or a name",
        ),
        (
            "E1242",
            "Pair",
            "declared as `Pair(Int, String)`: write `Pair(_, _)`",
        ),
        ("E1242", "Rect", "write `Rect { .. }`"),
        (
            "E1242",
            "MissingField",
            "declared as `MissingField(String)`: write `MissingField(_)`",
        ),
        (
            "E1242",
            "JsonError::InvalidInput",
            "write `InvalidInput(_)`",
        ),
        ("E1242", "UnknownVariant", "write `UnknownVariant(_, _)`"),
        (
            "E1208",
            "InvalidInput",
            "declared as `InvalidInput(String)` in the enum 'JsonError': write `InvalidInput(..)`",
        ),
        ("E1215", "InvalidInput()", "write `InvalidInput(..)`"),
        (
            "E1215",
            "UnknownVariant(\"x\")",
            "write `UnknownVariant(.., ..)`",
        ),
        (
            "E1208",
            "Shape::Rect",
            "write `Shape::Rect { h: .., w: .. }`",
        ),
    ];
    let mut found = findings(source);
    found.retain(|finding| finding.0 != "E1221");
    for (code, at, help) in expected {
        let finding = found
            .iter()
            .find(|it| it.0 == code && it.1 == at && it.3.contains(help));
        assert!(finding.is_some(), "{code} {at} {help}: found={found:#?}");
    }
    assert_eq!(found.len(), expected.len(), "found={found:#?}");
}

/// The fix for a pattern is safe, because a pattern with `_` means what the old one did.
#[test]
fn the_fix_for_a_pattern_makes_it_compile() {
    let source = "import std.json;\n\
                  fn why(error: JsonError) -> Int {\n    \
                  match error { MissingField => 1, JsonError::InvalidInput => 2, UnknownVariant => 3, _ => 4 }\n}\n\
                  fn main() -> Int { why(MissingField(\"a\")) - 1 }\n";
    let (output, fixed) = aic(&["diag", "apply-fixes"], source);
    assert!(output.status.success(), "{output:?}");
    let arms = "MissingField(_) => 1, JsonError::InvalidInput(_) => 2, UnknownVariant(_, _) => 3";
    assert!(fixed.contains(arms), "{fixed}");
    let (output, _) = aic(&["check"], &fixed);
    assert!(output.status.success(), "{output:?}");
}
