//! What `std.json` makes from a text: no object with a key that is there twice.
//! `std.config.load_json` reads its files this way.

use std::process::Command;

use tempfile::tempdir;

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

fn main() -> Int effects { io } capabilities { io } {
    // The order is the one of the text.
    keys("{\"port\": 80, \"\": 1, \"host\": {\"port\": 1}, \"\\u00e4\": 2}");
    keys("{}");
    keys("[1]");
    keys("{\"a\": 1, \"b\": 2, \"\\u0061\": 1}");
    // Keys can have a NUL character, and are different after it.
    keys("{\"a\\u0000b\": 1, \"a\\u0000c\": 2}");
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
