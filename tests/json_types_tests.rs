//! The JSON form of each type, in both directions, and what `std.json` makes from a
//! text: no handles (`E1319`), no struct whose `invariant` is false, and no object with
//! a key that is there twice.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use liyana::ast::{Item, TypeKind, Visibility};
use liyana::ownership::{COUNTED_TYPES, HANDLE_TYPES};
use tempfile::tempdir;

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

/// The messages with `E1319` for `source`, which has no other error.
fn json_errors(source: &str) -> Vec<String> {
    json_errors_beside("", source)
}

/// Like [`json_errors`], for a `source` that can import the module `app.items`.
fn json_errors_beside(items: &str, source: &str) -> Vec<String> {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(dir.path().join("items.liy"), items).expect("write items");
    std::fs::write(&file, source).expect("write source");
    let front = run_on_compiler_stack("json types", move || run_frontend(&file));
    let found = front
        .expect("start the checker")
        .expect("run the checker")
        .diagnostics;
    let errors = found.into_iter().filter(|it| it.is_error());
    errors
        .map(|error| {
            assert_eq!(error.code, "E1319", "{error:?}\n{source}");
            error.message
        })
        .collect()
}

/// Runs `source`, also with a report of leaked memory.
fn assert_lines(source: &str, expected: &[&str]) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write source");
    let output = Command::new(support::liyana())
        .args(["run", "--check-leaks"])
        .arg(&file)
        .current_dir(dir.path())
        .env("LIYANA_LEAK_TRACE", "1")
        .env("LIYANA_BACKTRACE", "0")
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

/// The types of `std` whose number names something that the runtime or the
/// system keeps.
const HANDLES: &[&str] = &[
    "std.buffer.ByteBuffer",
    "std.concurrent.Arc",
    "std.concurrent.AtomicBool",
    "std.concurrent.AtomicInt",
    "std.concurrent.IntMutex",
    "std.concurrent.IntRwLock",
    "std.concurrent.Mutex",
    "std.concurrent.MutexGuard",
    "std.concurrent.Receiver",
    "std.concurrent.RwLock",
    "std.concurrent.Scope",
    "std.concurrent.Sender",
    "std.concurrent.Task",
    "std.concurrent.ThreadLocal",
    "std.fs.AsyncFsBoolOp",
    "std.fs.AsyncFsBytesOp",
    "std.fs.AsyncFsTextOp",
    "std.fs.Dir",
    "std.fs.FileHandle",
    "std.fs.ReadDir",
    "std.map.Map",
    "std.net.AsyncAcceptOp",
    "std.net.AsyncIntOp",
    "std.net.AsyncReadySet",
    "std.net.AsyncStringOp",
    "std.net.TcpListener",
    "std.net.TcpStream",
    "std.net.UdpSocket",
    "std.proc.ProcHandle",
    "std.secret.Secret",
    "std.tls.TlsServer",
    "std.tls.TlsStream",
];

/// The lists for which JSON has no form: a `Vec` has one.
const LISTS: &[&str] = &["std.deque.Deque", "std.set.Set"];

/// The types of `std` with a number that is only a number: a count, an index, a
/// limit, a time or a position.
const NUMBERS: &[&str] = &[
    "std.bytes.ByteView",
    "std.fs.FsAsyncBoolSelection",
    "std.fs.FsAsyncBytesSelection",
    "std.fs.FsAsyncRuntimePressure",
    "std.fs.FsAsyncTextSelection",
    "std.fs.FsMetadata",
    "std.io.TcpReader",
    "std.iterator.EnumerateState",
    "std.iterator.EnumeratedValue",
    "std.iterator.SkipState",
    "std.iterator.TakeState",
    "std.net.AsyncAcceptSelection",
    "std.net.AsyncIntSelection",
    "std.net.AsyncIntSelectionU32",
    "std.net.AsyncRuntimePressure",
    "std.net.AsyncRuntimePressureU32",
    "std.net.AsyncStringSelection",
    "std.net.AsyncStringSelectionU32",
    "std.net.UnixPeer",
    "std.panic.PanicInfo",
    "std.proc.ProcOutput",
    "std.proc.RunOptions",
    "std.regex.Regex",
    "std.regex.RegexMatch",
    "std.testing.Gen",
    "std.time.DateTime",
    "std.tls.TlsAsyncIntSelection",
    "std.tls.TlsAsyncIntSelectionU32",
    "std.tls.TlsAsyncStringSelection",
    "std.tls.TlsAsyncStringSelectionU32",
    "std.tls.TlsNamePart",
    "std.tls.TlsServerConfig",
    "std.vec.IndexedValue",
];

struct StdStruct {
    module: String,
    name: String,
    type_params: usize,
    has_number: bool,
}

/// The structs that the modules of `std` declare for programs. Without `Vec` and `Box`,
/// which the compiler knows by name.
fn std_structs() -> Vec<StdStruct> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
    let mut structs = Vec::new();
    for entry in std::fs::read_dir(root).expect("read std") {
        let path = entry.expect("entry of std").path();
        if !support::corpus::is_source(&path) {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("read a module of std");
        let (program, _) = support::library::parser::parse(&source, &path.to_string_lossy());
        let program = program.expect("parse a module of std");
        let module = program.module.expect("name of a module of std").path;
        for item in program.items {
            let Item::Struct(it) = item else { continue };
            if matches!(it.name.as_str(), "Vec" | "Box") || it.visibility == Visibility::Crate {
                continue;
            }
            let has_number = it.fields.iter().any(|field| match &field.ty.kind {
                TypeKind::Named { name, .. } => {
                    name.contains("Int") && !name.contains("Big") || name.ends_with("U32")
                }
                _ => false,
            });
            structs.push(StdStruct {
                module: module.join("."),
                name: it.name,
                type_params: it.generics.len(),
                has_number,
            });
        }
    }
    structs
}

/// A type of `std` with a number is in one of the two lists above. So whoever
/// adds a type decides whether it stands for a handle, and the checker has to
/// agree.
#[test]
fn every_handle_of_std_is_known_and_has_no_json_form() {
    let mut handles = BTreeSet::new();
    let mut undecided = Vec::new();
    for it in std_structs() {
        let full = format!("{}.{}", it.module, it.name);
        let is_handle = HANDLES.contains(&full.as_str());
        if it.has_number && !is_handle && !NUMBERS.contains(&full.as_str()) {
            undecided.push(full.clone());
        }
        let args = vec!["Int"; it.type_params].join(", ");
        let ty = match it.type_params {
            0 => it.name.clone(),
            _ => format!("{}[{args}]", it.name),
        };
        let module = &it.module;
        let source = format!(
            "import std.json;\nimport {module};\n\
             fn form(marker: Option[{ty}]) -> Result[String, JsonError] {{ schema(marker) }}\n\
             fn main() -> Int {{ 0 }}\n"
        );
        let errors = json_errors(&source);
        // A type that only contains a handle or a list says so. The keys of the map
        // are numbers here.
        if errors.iter().any(|it| !it.contains("which contains")) {
            handles.insert(full);
        }
    }
    assert_eq!(undecided, Vec::<String>::new(), "a handle or a number?");
    let without_form = HANDLES.iter().chain(LISTS);
    let expected: BTreeSet<_> = without_form.map(|it| it.to_string()).collect();
    assert_eq!(handles, expected);

    // `Async` is no struct, and a `Set` contains a `Map`.
    for name in HANDLE_TYPES.iter().chain(COUNTED_TYPES) {
        let is_listed = HANDLES
            .iter()
            .any(|it| it.rsplit('.').next() == Some(*name));
        assert!(is_listed || ["Async", "Set"].contains(name), "{name}");
    }
}

const PLACES: &str = r#"
import std.box;
import std.fs;
import std.json;
import std.map;

// JSON has a form for a map with `String` keys only.
type Ages = Map[Int, Int];
struct Conf { name: String, file: FileHandle }
struct Holder[T] { value: T }
enum Source { Empty, Open(FileHandle), Nested(Holder[Conf]) }

fn load[T](text: String, marker: Option[T]) -> Result[T, JsonError] {
    decode_with(parse(text)?, marker)
}

fn load_pair[A, B](text: String, marker: Option[(A, B)]) -> Bool {
    match load(text, marker) { Ok(_) => true, Err(_) => false }
}

impl[T] Holder[T] {
    fn text(self: Holder[T]) -> String {
        match encode(self.value) { Ok(value) => value.raw, Err(_) => "" }
    }
}
"#;

#[test]
fn a_handle_is_refused_at_each_place() {
    let bad = [
        ("Ages", "found 'Map[Int, Int]'"),
        ("Conf", "found 'Conf', which contains 'FileHandle'"),
        ("Holder[Ages]", "which contains 'Map[Int, Int]'"),
        ("Source", "found 'Source', which contains 'FileHandle'"),
        ("Holder[Option[Conf]]", "which contains 'FileHandle'"),
        ("Result[Int, Ages]", "which contains 'Map[Int, Int]'"),
        ("(Int, (Bool, Ages))", "which contains 'Map[Int, Int]'"),
        ("Box[Conf]", "which contains 'FileHandle'"),
    ];
    for (ty, expected) in bad {
        let source = format!(
            "{PLACES}\n\
             fn write(value: {ty}) -> Bool {{ match encode(value) {{ Ok(_) => true, Err(_) => false }} }}\n\
             fn read(marker: Option[{ty}]) -> Bool {{ match decode_with(object_empty(), marker) {{ Ok(_) => true, Err(_) => false }} }}\n\
             fn show(marker: Option[{ty}]) -> Bool {{ match schema(marker) {{ Ok(_) => true, Err(_) => false }} }}\n\
             fn main() -> Int {{ 0 }}\n"
        );
        let errors = json_errors(&source);
        assert_eq!(errors.len(), 3, "{ty}: {errors:#?}");
        for (error, function) in errors.iter().zip(["encode", "decode_with", "schema"]) {
            assert!(error.contains(&format!("'{function}' needs")), "{error}");
            assert!(error.contains(expected), "{ty}: {error}");
        }
    }
    // The type parameter gets the type later.
    for (call, expected) in [
        (
            "let marker: Option[Ages] = None(); let it = load(\"{}\", marker);",
            "'load' needs",
        ),
        (
            "let marker: Option[(Int, Conf)] = None(); let it = load_pair(\"{}\", marker);",
            "'load_pair' needs",
        ),
        (
            "let ages: Ages = map.new_map(); let it = (Holder { value: ages }).text();",
            "'text' needs",
        ),
    ] {
        let source = format!("{PLACES}\nfn main() -> Int {{ {call} 0 }}\n");
        let errors = json_errors(&source);
        assert_eq!(errors.len(), 1, "{call}: {errors:#?}");
        assert!(errors[0].contains(expected), "{errors:#?}");
    }
}

/// A field of a program's own struct is only a number, whatever its name is.
/// `encode` reads the fields of a value and `decode_with` makes one, so a module can only
/// do this with a type whose parts it sees, or whose module allows it with a trait.
#[test]
fn a_type_with_private_parts_needs_the_traits_in_other_modules() {
    let items = r#"module app.items;
import std.json;
pub struct Grant { root: String }
pub struct Seal { pub name: String, number: Int }
struct Hidden { pub name: String }
enum Secret { A, B(Int) }
pub struct Code(Int);
pub struct Open { pub name: String }
pub enum Choice { Small, Large { size: Int } }
#[derive(Serialize, Deserialize)]
pub struct Model { name: String }
#[derive(Serialize)]
pub struct Report { name: String }
pub fn grant() -> Grant { Grant { root: "data" } }
pub fn hidden() -> Hidden { Hidden { name: "h" } }
pub fn secret() -> Secret { B(1) }
pub fn read(text: String) -> Result[Grant, JsonError] { decode_with(parse(text)?, None()) }
pub fn load[T](text: String) -> Result[T, JsonError] { decode_with(parse(text)?, None()) }
"#;
    let errors = |code: &str| {
        let source = format!(
            "module app.main;
import app.items;
import std.json;
struct Own {{ name: String }}
struct Around {{ grant: Grant }}
fn read_as[T](text: String) -> Result[T, JsonError] {{ decode_with(parse(text)?, None()) }}
fn use_it(text: String) -> Int {{ let result = {code}; 0 }}
fn main() -> Int {{ 0 }}
"
        );
        json_errors_beside(items, &source).join("; ")
    };
    let refused = |function: &str, found: &str| {
        format!(
            "'{function}' needs a JSON-serializable type for type parameter 'T', found '{found}'"
        )
    };
    for (code, expected) in [
        ("read_as::[Grant](text)", refused("read_as", "Grant")),
        ("load::[Grant](text)", refused("load", "Grant")),
        ("read_as::[Seal](text)", refused("read_as", "Seal")),
        ("read_as::[Code](text)", refused("read_as", "Code")),
        ("read_as::[Report](text)", refused("read_as", "Report")),
        (
            "read_as::[Vec[Grant]](text)",
            refused("read_as", "Vec[Grant]") + ", which contains 'Grant'",
        ),
        (
            "read_as::[Around](text)",
            refused("read_as", "Around") + ", which contains 'Grant'",
        ),
        ("encode(grant())", refused("encode", "Grant")),
        ("encode(hidden())", refused("encode", "Hidden")),
        ("encode(secret())", refused("encode", "Secret")),
        ("schema(Some(grant()))", refused("schema", "Grant")),
        ("read(text)", String::new()),
        ("read_as::[Open](text)", String::new()),
        ("read_as::[Choice](text)", String::new()),
        ("read_as::[Model](text)", String::new()),
        ("read_as::[Own](text)", String::new()),
        ("load::[Own](text)", String::new()),
        ("load::[Model](text)", String::new()),
    ] {
        assert_eq!(errors(code), expected, "{code}");
    }
}

#[test]
fn a_struct_of_the_program_can_have_a_field_with_the_name_handle() {
    let source = r#"
import std.io;
import std.json;

struct Door { handle: Int }

fn main() -> Int effects { io } capabilities { io } {
    match encode(Door { handle: 3 }) { Ok(value) => println_str(value.raw), Err(_) => () };
    let marker: Option[Door] = None();
    match parse("{\"handle\": 9}") {
        Ok(value) => match decode_with(value, marker) {
            Ok(door) => println_int(door.handle),
            Err(_) => println_str("error"),
        },
        Err(_) => println_str("error"),
    };
    0
}
"#;
    assert_lines(source, &["{\"handle\":3}", "9"]);
}

/// Reads a text as a type and writes the value again.
const TURN: &str = r#"
import std.box;
import std.io;
import std.json;
import std.map;
import std.panic;
import std.string;
import std.vec;

fn at(name: String, path: String) -> String {
    if path == "" { name } else { f"{name} {path}" }
}

/// The name of the error with the path, if it has one.
fn name(error: JsonError) -> String {
    match error {
        InvalidJson => "InvalidJson",
        InvalidType(path) => at("InvalidType", path),
        MissingField(path) => at("MissingField", path),
        InvalidNumber(path) => at("InvalidNumber", path),
        InvalidString(path) => at("InvalidString", path),
        InvalidInput(path) => at("InvalidInput", path),
        Internal => "Internal",
        UnknownVariant(path, text) => if path == "" { text } else { f"{path}: {text}" },
    }
}

fn written(json: Result[JsonValue, JsonError]) -> String {
    match json { Ok(value) => value.raw, Err(error) => name(error) }
}

fn turn[T](text: String) -> String {
    let marker: Option[T] = None();
    match parse(text) {
        Ok(json) => match decode_with(json, marker) {
            Ok(value) => written(encode(value)),
            Err(error) => name(error),
        },
        Err(error) => f"no JSON: {name(error)}",
    }
}

struct Wide { a: Int128, b: UInt128, c: Int8, d: UInt64 }
struct Even { n: Int } invariant n % 2 == 0
struct Page[T] { items: Vec[T], more: Bool }
enum Shape { Dot, Circle(Int), Square { side: Int } }
enum Sign { Plus, Minus }
"#;

#[test]
fn each_type_has_one_form_in_both_directions() {
    // The type, the text that is read, and the text that is written or the error.
    let same = "";
    let cases = [
        ("Int8", "-128", same),
        ("Int8", "128", "InvalidType"),
        ("UInt8", "-1", "InvalidType"),
        ("UInt64", "18446744073709551615", same),
        ("UInt64", "18446744073709551616", "InvalidNumber"),
        ("Int", "-9223372036854775808", same),
        ("Int", "9223372036854775808", "InvalidNumber"),
        ("Int", "1.5", "InvalidNumber"),
        ("Int", r#""1""#, "InvalidType"),
        (
            "Wide",
            r#"{"a":-170141183460469231731687303715884105728,"b":340282366920938463463374607431768211455,"c":1,"d":2}"#,
            same,
        ),
        ("Float32", "1.5", same),
        ("Float32", "1e60", "InvalidNumber"),
        ("Float", "4.9406564584124654e-324", "5e-324"),
        ("Float", "1e999", "InvalidNumber"),
        ("Char", "8364", same),
        ("Char", "55296", "InvalidType"),
        ("()", "null", same),
        ("()", "0", "InvalidType"),
        ("Bool", " true ", "true"),
        ("String", r#""a\u00e9\n""#, r#""aé\n""#),
        ("(Int, String)", r#"{"1":"x","0":4}"#, r#"{"0":4,"1":"x"}"#),
        ("Vec[Vec[Int]]", "[[1, 2],[],[3]]", "[[1,2],[],[3]]"),
        ("Vec[String]", r#"["a","b",3]"#, "InvalidType [2]"),
        ("Vec[Int]", "{}", "InvalidType"),
        (
            "Map[String, Vec[String]]",
            r#"{"b":["1"],"a":[],"\u0062b":["x","y"]}"#,
            r#"{"a":[],"b":["1"],"bb":["x","y"]}"#,
        ),
        (
            "Map[String, Vec[String]]",
            r#"{"b":["1"],"a":[2]}"#,
            "InvalidType a[0]",
        ),
        ("Map[String, Int]", r#"{"b":1,"\u0062":2}"#, "InvalidInput"),
        ("Map[String, Int]", "[]", "InvalidType"),
        ("Map[String, Int]", "{}", same),
        ("Option[String]", r#"{"tag":"Some","value":"x"}"#, same),
        ("Option[String]", r#"{"tag":"None","value":null}"#, same),
        (
            "Option[String]",
            r#"{"tag":"None","value":3}"#,
            "InvalidType value",
        ),
        ("Option[String]", r#"{"tag":"None"}"#, "MissingField value"),
        ("Result[Int, String]", r#"{"tag":"Err","value":"no"}"#, same),
        ("Shape", r#"{"tag":"Square","value":{"side":2}}"#, same),
        // A variant has its name. A number, as older programs wrote it, can be read.
        (
            "Shape",
            r#"{"tag":1,"value":3}"#,
            r#"{"tag":"Circle","value":3}"#,
        ),
        ("Shape", r#"{"tag":3,"value":null}"#, "InvalidType tag"),
        ("Shape", r#"{"tag":-1,"value":null}"#, "InvalidType tag"),
        ("Shape", r#"{"tag":true,"value":null}"#, "InvalidType tag"),
        (
            "Shape",
            r#"{"tag":"Cirle","value":3}"#,
            "tag: unknown variant 'Cirle', expected one of 'Dot', 'Circle', 'Square'",
        ),
        (
            "Sign",
            r#"{"tag":"plus","value":null}"#,
            "tag: unknown variant 'plus', expected 'Plus' or 'Minus'",
        ),
        ("Even", r#"{"n":4,"more":[1]}"#, r#"{"n":4}"#),
        ("Even", r#"{"n":3}"#, "InvalidInput"),
        (
            "Page[Even]",
            r#"{"items":[{"n":2},{"n":0}],"more":false}"#,
            same,
        ),
        (
            "Page[Even]",
            r#"{"items":[{"n":2},{"n":1}],"more":false}"#,
            "InvalidInput items[1]",
        ),
        ("Box[Option[Box[Int]]]", r#"{"tag":"Some","value":5}"#, same),
        (
            "Vec[JsonValue]",
            r#"[1, "a", {"b":[2]}]"#,
            r#"[1,"a",{"b":[2]}]"#,
        ),
    ];
    let mut source =
        format!("{TURN}\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n");
    let mut expected = Vec::new();
    for (ty, text, result) in cases {
        let literal = text.replace('\\', "\\\\").replace('"', "\\\"");
        source.push_str(&format!("    println_str(turn::[{ty}](\"{literal}\"));\n"));
        expected.push(if result == same { text } else { result });
    }
    source.push_str("    0\n}\n");
    assert_lines(&source, &expected);
}

#[test]
fn a_deep_value_is_an_error_and_no_overflow() {
    let source = r#"
struct Tree { next: Option[Box[Tree]], kids: Vec[Tree] }

// An `impl` that calls itself without an end that is near.
struct Deep { n: Int }
impl Serialize[Deep] {
    fn to_json(self: Deep) -> Result[JsonValue, JsonError] {
        if self.n == 0 { Ok(encode_null()) } else { encode([Deep { n: self.n - 1 }]) }
    }
}
impl Deserialize[Deep] {
    fn from_json(value: JsonValue) -> Result[Deep, JsonError] {
        match array_items(value) {
            Ok(items) => match vec.get(items, 0) {
                Some(item) => Ok(Deep { n: Deep::from_json(item)?.n + 1 }),
                None => Err(MissingField("")),
            },
            Err(_) => Ok(Deep { n: 0 }),
        }
    }
}

fn tree(depth: Int, in_list: Bool) -> Tree {
    let mut made = Tree { next: None, kids: [] };
    let mut i = 1;
    while i < depth {
        made = if in_list { Tree { next: None, kids: [made] } } else { Tree { next: Some(box.new_box(made)), kids: [] } };
        i = i + 1;
    };
    made
}

fn both(value: Tree) -> String {
    let text = written(encode(value));
    if starts_with(text, "InvalidInput ") { "InvalidInput" } else { f"{turn::[Tree](text) == text}" }
}

fn nested(depth: Int) -> String {
    let mut text = "";
    let mut i = 0;
    while i < depth { text = f"[{text}"; i = i + 1; };
    while i > 0 { text = f"{text}]"; i = i - 1; };
    text
}

fn main() -> Int effects { io } capabilities { io } {
    for depth in [1, 60, 1000, 20000] {
        println_str(f"{depth} {both(tree(depth, false))} {both(tree(depth, true))}");
    };
    for depth in [1, 100, 100000] {
        match encode(Deep { n: depth }) {
            Ok(json) => match Deep::from_json(json) {
                Ok(back) => println_str(f"{depth} {back.n}"),
                Err(error) => println_str(name(error)),
            },
            Err(error) => println_str(f"{depth} {string.substring(name(error), 0, 20)}"),
        };
    };
    println_str(turn::[Vec[JsonValue]](nested(5000)));
    0
}
"#;
    assert_lines(
        &format!("{TURN}{source}"),
        &[
            "1 true true",
            "60 true true",
            "1000 InvalidInput InvalidInput",
            "20000 InvalidInput InvalidInput",
            "1 1",
            "100 100",
            "100000 InvalidInput [0][0][",
            "no JSON: InvalidInput",
        ],
    );
}

/// `drop` runs for a value that the program got, and never for a part of one that has
/// an error. A panic in an `impl` gives back all that was made.
#[test]
fn an_impl_of_the_program_gives_the_form() {
    let source = r#"
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }

struct Job { name: String }
impl Drop[Job] { fn drop(self: Job) -> () effects { io } capabilities { io } { println_str(f"end {self.name}") } }

struct Word { text: String }
impl Serialize[Word] {
    fn to_json(self: Word) -> Result[JsonValue, JsonError] {
        match self.text {
            "bad" => Err(UnknownVariant("", f"no {self.text}")),
            "panic" => Ok(encode_int([1][5])),
            "raw" => Ok(JsonValue { raw: "1,2", kind: NumberValue }),
            _ => Ok(encode_string(self.text)),
        }
    }
}
impl Deserialize[Word] {
    fn from_json(value: JsonValue) -> Result[Word, JsonError] {
        let text = decode_string(value)?;
        match text {
            "bad" => Err(UnknownVariant("", f"cannot read {text}")),
            "panic" => Ok(Word { text: ["a"][5] }),
            _ => Ok(Word { text: text }),
        }
    }
}

struct All { job: Job, jobs: Vec[Job], boxed: Option[Box[Job]], words: Vec[Word], named: Map[String, Word] }

fn all(words: String, named: String) -> () effects { io, panic } capabilities { io } {
    let text = f"{{\"boxed\":{{\"tag\":\"Some\",\"value\":{{\"name\":\"b\"}}}},\"job\":{{\"name\":\"a\"}},\"jobs\":[{{\"name\":\"c\"}},{{\"name\":\"d\"}}],\"named\":{{\"k\":\"v\",\"l\":\"{named}\"}},\"words\":[\"w\",\"{words}\"]}}";
    match panic.catch(|| turn::[All](text) == text) {
        Ok(is_same) => println_bool(is_same),
        Err(_) => println_str("panic"),
    };
    match panic.catch(|| turn::[All](text)) {
        Ok(found) => println_int(len(found)),
        Err(_) => println_str("panic"),
    }
}

fn main() -> Int effects { io, panic } capabilities { io } {
    all("x", "y");
    all("bad", "y");
    all("panic", "y");
    all("x", "bad");
    all("x", "panic");
    println_str(written(encode([Word { text: "x" }, Word { text: "bad" }])));
    println_str(written(encode(map.insert(map.new_map(), "k", Word { text: "bad" }))));
    println_str(written(encode([Word { text: "raw" }])));
    match panic.catch(|| written(encode([Word { text: "x" }, Word { text: "panic" }]))) {
        Ok(text) => println_str(text),
        Err(_) => println_str("panic"),
    };
    println_str(written(encode([1.5, 0.0 / 0.0])));
    0
}
"#;
    let ends = ["end a", "end c", "end d", "end b"];
    let mut expected = ends.to_vec();
    expected.push("true");
    expected.extend(ends);
    expected.extend([
        "143",
        "false",
        "25",
        "panic",
        "panic",
        "false",
        "24",
        "panic",
        "panic",
        "[1]: no bad",
        "k: no bad",
        "InvalidJson",
        "panic",
        "InvalidNumber [1]",
    ]);
    assert_lines(&format!("{TURN}{source}"), &expected);
}

/// The same form in each run, and the one that `encode` writes.
#[test]
fn the_schema_says_what_encode_writes() {
    let source = r#"
struct Node { kids: Vec[Node], names: Map[String, Shape], any: JsonValue, pair: (Int, Option[Bool]) }
struct Word { text: String }
impl Serialize[Word] { fn to_json(self: Word) -> Result[JsonValue, JsonError] { Ok(encode_string(self.text)) } }

fn form[T]() -> String {
    let marker: Option[T] = None();
    match schema(marker) { Ok(text) => text, Err(error) => name(error) }
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(form::[Node]());
    println_str(form::[Page[Word]]());
    let mut names: Map[String, Int] = map.new_map();
    for name in ["zeta", "alpha", "mid", "beta", "Zeta", "a\"b"] { names = map.insert(names, name, len(name)); };
    println_str(written(encode(names)));
    match array_of([encode_int(1), encode_string("x")]) {
        Ok(array) => println_int(match array_items(array) { Ok(items) => vec.vec_len(items), Err(_) => 0 }),
        Err(_) => (),
    };
    println_str(match array_items(encode_int(1)) { Ok(_) => "items", Err(error) => name(error) });
    println_str(written(array_of([JsonValue { raw: "{", kind: ObjectValue }])));
    0
}
"#;
    assert_lines(
        &format!("{TURN}{source}"),
        &[
            r#"{"kind":"struct","name":"Node","fields":[{"name":"any","type":{"kind":"any"}},{"name":"kids","type":{"kind":"array","items":{"kind":"ref","name":"Node"}}},{"name":"names","type":{"kind":"map","values":{"kind":"enum","name":"Shape","tag_encoding":"name","variants":[{"name":"Dot","payload":null},{"name":"Circle","payload":{"kind":"int"}},{"name":"Square","payload":{"kind":"struct","name":"Shape::Square","fields":[{"name":"side","type":{"kind":"int"}}]}}]}}},{"name":"pair","type":{"kind":"struct","name":"Tuple[Int, Option[Bool]]","fields":[{"name":"0","type":{"kind":"int"}},{"name":"1","type":{"kind":"enum","name":"Option[Bool]","tag_encoding":"name","variants":[{"name":"None","payload":null},{"name":"Some","payload":{"kind":"bool"}}]}}]}}]}"#,
            r#"{"kind":"struct","name":"Page[Word]","fields":[{"name":"items","type":{"kind":"array","items":{"kind":"custom","name":"Word"}}},{"name":"more","type":{"kind":"bool"}}]}"#,
            r#"{"Zeta":4,"a\"b":3,"alpha":5,"beta":4,"mid":3,"zeta":4}"#,
            "2",
            "InvalidType",
            "InvalidJson",
        ],
    );
}

const SHOW: &str = r#"
import std.box;
import std.io;
import std.json;
import std.string;
import std.vec;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

fn name(error: JsonError) -> String {
    match error {
        InvalidInput(_) => "InvalidInput",
        InvalidType(_) => "InvalidType",
        MissingField(_) => "MissingField",
        _ => "other",
    }
}

fn show[T](text: String, marker: Option[T]) -> () effects { io } capabilities { io } {
    match parse(text) {
        Ok(json) => match decode_with(json, marker) {
            Ok(value) => match encode(value) {
                Ok(back) => println_str(back.raw),
                Err(error) => println_str(name(error)),
            },
            Err(error) => println_str(name(error)),
        },
        Err(_) => println_str("no JSON"),
    }
}
"#;

#[test]
fn a_struct_from_a_text_keeps_its_invariant() {
    let source = r#"
struct Range { low: Int, high: Int } invariant low <= high
struct Named { name: String, range: Range } invariant len(name) > 0
struct Pair[T] { left: T, count: Int } invariant count > 0
// No field has the type T.
struct Tagged[T] { count: Int } invariant count > 0
// Always true, so nothing is left to check.
struct Proved { count: Int } invariant count == count
enum Shape { Dot, Span(Range), Many(Pair[String]) }

fn main() -> Int effects { io } capabilities { io } {
    let range: Option[Range] = None();
    show("{\"low\": 1, \"high\": 1}", range);
    show("{\"low\": 2, \"high\": 1}", range);
    // The invariant is only checked when all fields are there.
    show("{\"low\": 2}", range);
    show("{\"low\": 2, \"high\": \"1\"}", range);
    let named: Option[Named] = None();
    show("{\"name\": \"a\", \"range\": {\"low\": 1, \"high\": 2}}", named);
    show("{\"name\": \"\", \"range\": {\"low\": 1, \"high\": 2}}", named);
    show("{\"name\": \"a\", \"range\": {\"low\": 3, \"high\": 2}}", named);
    let pair: Option[Pair[String]] = None();
    show("{\"left\": \"x\", \"count\": 1}", pair);
    show("{\"left\": \"x\", \"count\": 0}", pair);
    let tagged: Option[Tagged[String]] = None();
    show("{\"count\": 1}", tagged);
    show("{\"count\": 0}", tagged);
    let proved: Option[Proved] = None();
    show("{\"count\": 0}", proved);
    let shape: Option[Shape] = None();
    show("{\"tag\": 1, \"value\": {\"low\": 1, \"high\": 2}}", shape);
    show("{\"tag\": 1, \"value\": {\"low\": 3, \"high\": 2}}", shape);
    show("{\"tag\": 2, \"value\": {\"left\": \"x\", \"count\": 0}}", shape);
    let maybe: Option[Option[Range]] = None();
    show("{\"tag\": 1, \"value\": {\"low\": 3, \"high\": 2}}", maybe);
    let tuple: Option[(Int, Range)] = None();
    show("{\"0\": 1, \"1\": {\"low\": 3, \"high\": 2}}", tuple);
    let boxed: Option[Box[Range]] = None();
    show("{\"low\": 1, \"high\": 2}", boxed);
    show("{\"low\": 3, \"high\": 2}", boxed);
    0
}
"#;
    assert_lines(
        &format!("{SHOW}{source}"),
        &[
            "{\"high\":1,\"low\":1}",
            "InvalidInput",
            "MissingField",
            "InvalidType",
            "{\"name\":\"a\",\"range\":{\"high\":2,\"low\":1}}",
            "InvalidInput",
            "InvalidInput",
            "{\"count\":1,\"left\":\"x\"}",
            "InvalidInput",
            "{\"count\":1}",
            "InvalidInput",
            "{\"count\":0}",
            "{\"tag\":\"Span\",\"value\":{\"high\":2,\"low\":1}}",
            "InvalidInput",
            "InvalidInput",
            "InvalidInput",
            "InvalidInput",
            "{\"high\":2,\"low\":1}",
            "InvalidInput",
        ],
    );
}

/// `drop` never runs for a value that the program did not receive, also not
/// for the parts of it.
#[test]
fn a_refused_struct_runs_no_drop() {
    let source = r#"
struct Part { name: String }
impl Drop[Part] {
    fn drop(self: Part) -> () effects { io } capabilities { io } { println_str(f"drop part {self.name}"); }
}
struct Whole { count: Int, part: Part } invariant count > 0
impl Drop[Whole] {
    fn drop(self: Whole) -> () effects { io } capabilities { io } { println_str(f"drop whole {self.count}"); }
}

fn main() -> Int effects { io } capabilities { io } {
    let whole: Option[Whole] = None();
    show("{\"count\": 1, \"part\": {\"name\": \"a\"}}", whole);
    show("{\"count\": 0, \"part\": {\"name\": \"b\"}}", whole);
    0
}
"#;
    assert_lines(
        &format!("{SHOW}{source}"),
        &[
            "{\"count\":1,\"part\":{\"name\":\"a\"}}",
            "drop whole 1",
            "drop part a",
            "InvalidInput",
        ],
    );
}

/// Check the indexed representation against the immutable operations after
/// every replacement, including the original object and saved results.
#[test]
fn indexed_json_has_the_same_values_and_bytes() {
    let source = r#"
import std.io;
import std.json;
import std.map;
import std.testing;
import std.vec;

fn check_reads(doc: JsonValue, fields: Map[String, JsonValue]) -> () effects { panic } {
    for key in ["", "a\0b", "a\0c", "x", "b", "é", "\n", "missing", "z\"\\"] {
        let Ok(found) = json.object_get(doc, key) else { panic("get") };
        match (found, map.get(fields, key)) {
            (Some(one), Some(two)) => {
                assert_eq(one.raw, two.raw);
                assert(one.kind == two.kind);
            },
            (None, None) => (),
            _ => panic("disagreement"),
        };
    }
}

fn retained_parts() -> (Vec[String], JsonValue) effects { panic } {
    let Ok(doc) = json.parse("{\"plain\": [1, 2], \"a\\u0000b\": true}") else { panic("document") };
    let Ok(names) = json.object_keys(doc) else { panic("keys") };
    let Ok(Some(item)) = json.object_get(doc, "plain") else { panic("item") };
    (names, item)
}

fn update(original: JsonValue) -> String effects { panic } {
    let marker: Option[Map[String, JsonValue]] = None;
    let Ok(index) = json.decode_with(original, marker) else { panic("map") };
    let mut fields = index;
    let mut doc = original;
    check_reads(doc, fields);
    let Ok(Some(saved)) = json.object_get(doc, "x") else { panic("initial") };
    let Some(old) = map.get(fields, "x") else { panic("saved field") };
    let Ok(names) = json.object_keys(doc) else { panic("names") };
    let Ok(values) = json.object_values(doc) else { panic("values") };
    let keys = ["x", "", "a\0b", "a\0c", "é", "\n", "z\"\\", "x"];
    let replacements = [
        json.encode_int(1), json.encode_bool(true), json.encode_string("b\0"),
        json.encode_null(), json.encode_string("é"), json.encode_string("\n"),
        json.encode_string("\"\\"), json.encode_int(42),
    ];
    for i in 0..keys.len {
        let Ok(changed) = json.object_set(doc, keys[i], replacements[i]) else { panic("update") };
        doc = changed;
        fields = map.insert(fields, keys[i], replacements[i]);
        let Ok(encoded) = json.encode(fields) else { panic("write") };
        assert_eq(encoded.raw, doc.raw);
        check_reads(doc, fields);
    };
    assert_eq(saved.raw, "[1, 2]");
    assert_eq(old.raw, saved.raw);
    assert(names == ["x", "b", "a\0b"]);
    assert_eq(values[0].raw, saved.raw);
    let Ok(Some(again)) = json.object_get(original, "x") else { panic("original") };
    assert_eq(again.raw, saved.raw);
    doc.raw
}

fn main() -> Int effects { io, panic } capabilities { io } {
    let Ok(doc) = json.parse(" { \"x\" : [1, 2], \"b\": null, \"a\\u0000b\": 0 } ") else { return 1 };
    let (retained, item) = retained_parts();
    println_str(update(doc));
    assert(retained == ["plain", "a\0b"]);
    assert_eq(item.raw, "[1, 2]");
    let marker: Option[Map[String, JsonValue]] = None;
    for text in [
        "{\"a\":1,\"\\u0061\":2,\"x\":0}",
        "{\"x\":0,\"a\":1,\"z\":2,\"\\u0061\":3}",
        "{\"x\":0,\"b\":0,\"a\\u0000b\":1,\"a\\u0000\\u0062\":2}",
        "{\"x\":0,\"é\":1,\"\\u00e9\":2}",
    ] {
        let Ok(dup) = json.parse(text) else { return 2 };
        let Err(InvalidInput(path)) = json.decode_with(dup, marker) else { return 3 };
        assert_eq(path, "");
        let Err(InvalidInput(_)) = json.object_get(dup, "x") else { return 4 };
        let Err(InvalidInput(_)) = json.object_set(dup, "a", json.encode_int(1)) else { return 5 };
    };
    let malformed = JsonValue { raw: "{\"x\":1,\n\"b\":}", kind: ObjectValue };
    let Err(InvalidJson) = json.object_get(malformed, "x") else { return 6 };
    let Err(InvalidJson) = json.object_set(malformed, "x", json.encode_int(2)) else { return 7 };
    let Err(InvalidJson) = json.decode_with(malformed, marker) else { return 8 };
    let Err(InvalidType(_)) = json.decode_with(json.encode_null(), marker) else { return 9 };
    let bad = JsonValue { raw: "\"\\q\"", kind: StringValue };
    let Err(InvalidString(_)) = json.object_set(doc, "bad", bad) else { return 10 };
    let mut map1: Map[String, JsonValue] = map.new_map();
    map1 = map.insert(map1, "bad key", bad);
    let Err(InvalidString(path)) = json.encode(map1) else { return 11 };
    assert_eq(path, "[\"bad key\"]");
    println_int(42);
    0
}
"#;
    assert_lines(
        source,
        &[
            r#"{"":true,"\n":"\n","a\u0000b":"b\u0000","a\u0000c":null,"b":null,"x":42,"z\"\\":"\"\\","é":"é"}"#,
            "42",
        ],
    );
}

/// JSON does not say which value of a repeated key counts.
#[test]
fn an_object_has_each_key_once() {
    let source = r#"
struct Point { x: Int, y: Int }

fn keys(text: String) -> () effects { io } capabilities { io } {
    match parse(text) {
        Ok(json) => match object_keys(json) {
            Ok(names) => {
                let all = join(names, " ");
                println_str(f"{vec.vec_len(names)}: {all}");
            },
            Err(error) => println_str(name(error)),
        },
        Err(_) => println_str("no JSON"),
    }
}

fn values(text: String) -> Result[String, JsonError] {
    let values = object_values(parse(text)?)?;
    let mut shown = "";
    let mut index = 0;
    while index < vec.vec_len(values) {
        match vec.get(values, index) {
            Some(value) => {
                shown = f"{shown}[{stringify(value)?}]";
            },
            None => (),
        };
        index = index + 1;
    };
    Ok(shown)
}

fn main() -> Int effects { io } capabilities { io } {
    // The order is the one of the text.
    keys("{\"port\": 80, \"\": 1, \"host\": {\"port\": 1}, \"\\u00e4\": 2}");
    keys("{}");
    keys("[1]");
    keys("{\"a\": 1, \"b\": 2, \"\\u0061\": 1}");
    // Keys can have a NUL character, and are different after it.
    keys("{\"a\\u0000b\": 1, \"a\\u0000c\": 2}");
    for text in ["{\"b\": {\"c\": [1, 2]} , \"a\": \"\\u0000\", \"d\": null}", "{}", "3", "{\"a\": 1, \"a\": 1}"] {
        match values(text) {
            Ok(shown) => println_str(shown),
            Err(error) => println_str(name(error)),
        };
    };
    let point: Option[Point] = None();
    show("{\"x\": 1, \"y\": 2, \"z\": 3}", point);
    show("{\"x\": 1, \"y\": 2, \"y\": 2}", point);
    show("{\"x\": 1, \"y\": 2, \"z\": {\"a\": 1, \"a\": 1}}", point);
    let object = object_empty();
    match object_set(object, "b", encode_int(1)) {
        Ok(one) => match object_set(one, "a", encode_int(2)) {
            Ok(two) => match object_set(two, "b", encode_int(3)) {
                Ok(three) => println_str(three.raw),
                Err(error) => println_str(name(error)),
            },
            Err(error) => println_str(name(error)),
        },
        Err(error) => println_str(name(error)),
    };
    0
}
"#;
    assert_lines(
        &format!("{SHOW}{source}"),
        &[
            "4: port  host ä",
            "0: ",
            "InvalidType",
            "InvalidInput",
            "2: a\0b a\0c",
            "[{\"c\": [1, 2]}][\"\\u0000\"][null]",
            "",
            "InvalidType",
            "InvalidInput",
            "{\"x\":1,\"y\":2}",
            "InvalidInput",
            "{\"x\":1,\"y\":2}",
            "{\"a\":2,\"b\":3}",
        ],
    );
}

/// A text is read in one pass first, and a type with an invariant only after a check of the
/// whole text. Both say the same for texts that have an error in any place: one letter is
/// missing, another one, or one too many, or the text ends there.
#[test]
fn one_pass_finds_the_same_values_and_errors() {
    let source = r#"
import std.io;
import std.json;
import std.map;
import std.string;
import std.vec;

#[derive(Serialize, Deserialize)]
struct Tag { name: String, weight: Float }
#[derive(Serialize, Deserialize)]
enum Shape { Dot, Circle(Float), Many(Vec[Shape]) }
#[derive(Serialize, Deserialize)]
struct OnePass {
    count: Int, small: UInt8, tags: Vec[Tag], shape: Shape, by_name: Map[String, Bool],
    note: Option[String], raw: JsonValue, letter: Char, nothing: ()
}
#[derive(Serialize, Deserialize)]
struct Checked {
    count: Int, small: UInt8, tags: Vec[Tag], shape: Shape, by_name: Map[String, Bool],
    note: Option[String], raw: JsonValue, letter: Char, nothing: ()
} invariant self.count != 123456789

fn said(error: JsonError) -> String {
    match error {
        InvalidJson => "json",
        Internal => "internal",
        InvalidType(path) => f"type {path}",
        MissingField(path) => f"missing {path}",
        InvalidNumber(path) => f"number {path}",
        InvalidString(path) => f"string {path}",
        InvalidInput(path) => f"input {path}",
        UnknownVariant(path, text) => f"variant {path} {text}",
    }
}

fn read[T: Serialize + Deserialize](text: String) -> String {
    match T::from_json(JsonValue { raw: text, kind: NullValue() }) {
        Ok(value) => match value.to_json() { Ok(json) => json.raw, Err(_) => "unwritten" },
        Err(error) => said(error),
    }
}

struct Seen { texts: Int, values: Int, different: Int }

fn compare(text: String, seen: Seen) -> Seen effects { io } capabilities { io } {
    let one = read::[OnePass](text);
    let is_same = one == read::[Checked](text);
    if !is_same { println_str(f"{text}: {one}"); };
    Seen {
        texts: seen.texts + 1,
        values: seen.values + (if string.starts_with(one, "{") { 1 } else { 0 }),
        different: seen.different + (if is_same { 0 } else { 1 }),
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let in_order = "{\"count\":-12,\"small\":7,\"tags\":[{\"name\":\"a\\n\",\"weight\":1.5e1},{\"name\":\"\",\"weight\":0}],\"shape\":{\"tag\":\"Many\",\"value\":[{\"tag\":\"Dot\",\"value\":null},{\"tag\":\"Circle\",\"value\":2}]},\"by_name\":{\"k\":true,\"l\":false},\"note\":{\"tag\":\"Some\",\"value\":\"text\"},\"raw\":[1,{\"a\":\"b\"}],\"letter\":65,\"nothing\":null}";
    let mixed = " { \"note\" : { \"value\" : null , \"tag\" : \"None\" } , \"x\" : [ { } ] , \"raw\" : 1 , \"by_name\" : { } , \"letter\" : 66 , \"shape\" : { \"tag\" : 0 , \"value\" : null } ,\n \"tags\" : [ ] , \"count\" : 3 , \"nothing\" : null , \"y\" : 0 , \"small\" : 0 } ";
    let marks = ["", "{", "}", "[", "]", "\"", ",", ":", "\\", "0", "9", "-", ".", "e", "k", "y", " ", "\n", "\u{1}"];
    let mut seen = Seen { texts: 0, values: 0, different: 0 };
    for text in [in_order, mixed] {
        let len = string.len(text);
        for at in 0..len {
            let before = string.substring(text, 0, at);
            let after = string.substring(text, at + 1, len);
            seen = compare(before, seen);
            for mark in marks {
                seen = compare(f"{before}{mark}{after}", seen);
                seen = compare(f"{before}{mark}{string.substring(text, at, len)}", seen);
            };
        };
    };
    // A name twice, more names without a field than the first pass keeps, and a value as deep as
    // the limit and one level deeper.
    seen = compare(string.replace(in_order, "\"small\"", "\"count\":1,\"small\""), seen);
    let names = "\"a\":0,\"b\":0,\"c\":0,\"d\":0,\"e\":0,\"f\":0,\"small\"";
    seen = compare(string.replace(in_order, "\"small\"", names), seen);
    for depth in [126, 127, 128, 129] {
        let deep = string.repeat("[", depth) + string.repeat("]", depth);
        seen = compare(string.replace(in_order, "[1,{\"a\":\"b\"}]", deep), seen);
    };
    println_str(f"{seen.texts} texts, {seen.values} values, {seen.different} different");
    0
}
"#;
    assert_lines(source, &["20091 texts, 2055 values, 0 different"]);
}
