//! What `std.json` makes from a text: no handles (`E1319`), no struct whose
//! `invariant` is false, and no object with a key that is there twice.
//! `std.config.load_json` reads its files this way.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use aicore::ast::{Item, TypeKind};
use aicore::driver::{run_frontend, run_on_compiler_stack};
use aicore::ownership::{COUNTED_TYPES, HANDLE_TYPES};
use tempfile::tempdir;

/// The messages with `E1319` for `source`, which has no other error.
fn json_errors(source: &str) -> Vec<String> {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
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
    let file = dir.path().join("main.aic");
    std::fs::write(&file, source).expect("write source");
    let output = Command::new(env!("CARGO_BIN_EXE_aic"))
        .args(["run", "--check-leaks"])
        .arg(&file)
        .current_dir(dir.path())
        .env("AIC_LEAK_TRACE", "1")
        .env("AIC_BACKTRACE", "0")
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
    "std.concurrent.IntChannel",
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
    "std.fs.FileHandle",
    "std.http_server.ResponseBodyWriter",
    "std.map.Map",
    "std.net.AsyncIntOp",
    "std.net.AsyncStringOp",
    "std.net.TcpListener",
    "std.net.TcpStream",
    "std.net.UdpSocket",
    "std.pool.Pool",
    "std.pool.PooledConn",
    "std.proc.ProcHandle",
    "std.router.Router",
    "std.tls.TlsStream",
];

/// The types of `std` with a number that is only a number: a count, an index, a
/// limit, a time or a position.
const NUMBERS: &[&str] = &[
    "std.concurrent.IntChannelSelection",
    "std.concurrent.IntChannelSelectionU32",
    "std.concurrent.IntTaskSelection",
    "std.concurrent.IntTaskSelectionU32",
    "std.fs.FsAsyncBoolSelection",
    "std.fs.FsAsyncBytesSelection",
    "std.fs.FsAsyncRuntimePressure",
    "std.fs.FsAsyncTextSelection",
    "std.fs.FsMetadata",
    "std.http.HttpResponse",
    "std.http.HttpResponseView",
    "std.http_server.RequestBodyReader",
    "std.http_server.RequestHead",
    "std.http_server.Response",
    "std.http_server.ResponseView",
    "std.io.TcpReader",
    "std.iterator.EnumerateState",
    "std.iterator.EnumeratedValue",
    "std.iterator.SkipState",
    "std.iterator.TakeState",
    "std.net.AsyncIntSelection",
    "std.net.AsyncIntSelectionU32",
    "std.net.AsyncRuntimePressure",
    "std.net.AsyncRuntimePressureU32",
    "std.net.AsyncStringSelection",
    "std.net.AsyncStringSelectionU32",
    "std.panic.PanicInfo",
    "std.pool.PoolConfig",
    "std.pool.PoolEntry",
    "std.pool.PoolLink",
    "std.pool.PoolState",
    "std.pool.PoolStats",
    "std.pool.ReleaseReq",
    "std.proc.ProcOutput",
    "std.proc.RunOptions",
    "std.regex.Regex",
    "std.regex.RegexMatch",
    "std.retry.RetryConfig",
    "std.retry.RetryResult",
    "std.router.RouteMatch",
    "std.time.DateTime",
    "std.tls.TlsAsyncIntSelection",
    "std.tls.TlsAsyncIntSelectionU32",
    "std.tls.TlsAsyncStringSelection",
    "std.tls.TlsAsyncStringSelectionU32",
    "std.url.Url",
    "std.vec.IndexedValue",
];

struct StdStruct {
    module: String,
    name: String,
    type_params: usize,
    has_number: bool,
}

/// The structs that the modules of `std` declare. Without `Vec` and `Box`,
/// which the compiler knows by name.
fn std_structs() -> Vec<StdStruct> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
    let mut structs = Vec::new();
    for entry in std::fs::read_dir(root).expect("read std") {
        let path = entry.expect("entry of std").path();
        if path.extension().is_none_or(|it| it != "aic") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("read a module of std");
        let (program, _) = aicore::parser::parse(&source, &path.to_string_lossy());
        let program = program.expect("parse a module of std");
        let module = program.module.expect("name of a module of std").path;
        for item in program.items {
            let Item::Struct(it) = item else { continue };
            if matches!(it.name.as_str(), "Vec" | "Box") {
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
        // A type that only contains a handle or a `Vec` says so.
        if errors.iter().any(|it| !it.contains("which contains")) {
            handles.insert(full);
        }
    }
    assert_eq!(undecided, Vec::<String>::new(), "a handle or a number?");
    let expected: BTreeSet<_> = HANDLES.iter().map(|it| it.to_string()).collect();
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

type Ages = Map[String, Int];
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
        ("Ages", "found 'Map[String, Int]'"),
        ("Conf", "found 'Conf', which contains 'FileHandle'"),
        ("Holder[Ages]", "which contains 'Map[String, Int]'"),
        ("Source", "found 'Source', which contains 'FileHandle'"),
        ("Holder[Option[Conf]]", "which contains 'FileHandle'"),
        ("Result[Int, Ages]", "which contains 'Map[String, Int]'"),
        ("(Int, (Bool, Ages))", "which contains 'Map[String, Int]'"),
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

const SHOW: &str = r#"
import std.box;
import std.io;
import std.json;
import std.string;
import std.vec;

trait Drop[T] {
    fn drop(self: T) -> () effects { io };
}

fn name(error: JsonError) -> String {
    match error {
        InvalidInput => "InvalidInput",
        InvalidType => "InvalidType",
        MissingField => "MissingField",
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
            "{\"tag\":1,\"value\":{\"high\":2,\"low\":1}}",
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
    fn drop(self: Part) -> () effects { io } { println_str(f"drop part {self.name}"); }
}
struct Whole { count: Int, part: Part } invariant count > 0
impl Drop[Whole] {
    fn drop(self: Whole) -> () effects { io } { println_str(f"drop whole {self.count}"); }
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

#[test]
fn load_json_reads_a_file_with_several_entries() {
    let source = r#"
import std.config;
import std.fs;
import std.io;
import std.map;

fn load(text: String) -> () effects { io, fs } capabilities { io, fs } {
    match fs.write_text("settings.json", text) {
        Ok(_) => (),
        Err(_) => println_str("no file"),
    };
    match config.load_json("settings.json") {
        Ok(settings) => {
            let host = config.get_or_default(settings, "host", "-");
            let port = config.get_or_default(settings, "port", "-");
            println_str(f"{map.size(settings)} {host} {port}");
        },
        Err(error) => println_str(match error {
            InvalidInput => "InvalidInput",
            InvalidValue => "InvalidValue",
            InvalidJson => "InvalidJson",
            _ => "other",
        }),
    }
}

fn main() -> Int effects { io, fs } capabilities { io, fs } {
    load("{\"host\": \"localhost\", \"port\": \"80\", \"name\": \"\"}");
    load("{}");
    // The text of a `Map` before: the number of one that is open.
    load("{\"handle\": 1}");
    load("{\"handle\": \"1\"}");
    load("[]");
    load("{\"host\": \"a\", \"host\": \"b\"}");
    load("{\"host\": ");
    match config.load_json("missing.json") {
        Err(FileNotFound) => println_str("FileNotFound"),
        _ => println_str("other"),
    };
    0
}
"#;
    assert_lines(
        source,
        &[
            "3 localhost 80",
            "0 - -",
            "InvalidValue",
            "1 - -",
            "InvalidValue",
            "InvalidInput",
            "InvalidJson",
            "FileNotFound",
        ],
    );
}
