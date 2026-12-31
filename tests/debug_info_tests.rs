//! `liyana build --debug-info`: what a debugger finds in a finished program.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::Path;
use std::process::Command;

use tempfile::tempdir;

mod support;

const SHAPES: &str = r#"module app.shapes;

import std.vec;

// These lines give the code of this file other line numbers than the same
// offsets have in the main file.

pub trait Shape[T] {
    fn area(self: T) -> Int;
}

pub struct Square { pub side: Int }

pub struct Row { pub items: Vec[Square] }

impl Shape[Square] {
    fn area(self: Square) -> Int {
        self.side * self.side // row
    }
}

impl Shape[Row] {
    fn area(self: Row) -> Int {
        let mut sum = 0; // row
        for s in self.items { // row
            sum = sum + s.area(); // row
        };
        sum // row
    }
}

pub fn apply[T](value: T, f: Fn(T) -> Int) -> Int {
    f(value) // row
}
"#;

const MAIN: &str = r#"module app.main;

import app.shapes;
import std.io;
import std.time;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }

struct Noisy { id: Int }

impl Drop[Noisy] {
    fn drop(self: Noisy) -> () effects { io } capabilities { io } {
        println_int(self.id); // row
    }
}

async fn later(n: Int) -> Int {
    let one = n + 1; // row
    let two = await more(one); // row
    one + two // row
}

async fn more(n: Int) -> Int {
    n * 2 // row
}

fn down(n: Int, sum: Int) -> Int {
    if n == 0 { // row
        sum // row
    } else {
        down(n - 1, sum + n) // row
    }
}

fn element(list: Vec[Int], at: Int) -> Int effects { io } capabilities { io } {
    let guard = Noisy { id: 77 }; // row
    let found = list[at]; // row, panic
    println_int(guard.id + found); // row
    found // row
} // row

async fn main() -> Int effects { io } capabilities { io } {
    let row = Row { items: [Square { side: 2 }, Square { side: 3 }] }; // row
    println_int(row.area()); // row
    let add = 10; // row
    let result = apply(4, |n: Int| -> Int { // row
        let twice = n * 2; // row
        twice + add // row
    });
    println_int(result); // row
    println_int(down(1000, 0)); // row
    println_int(await later(3)); // row
    println_int(time.days_in_year(2024)); // row
    println_int(element([1, 2], 1)); // row
    println_int(element([1, 2], 5)); // row
    0
} // row
"#;

fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    assert!(
        output.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Some(String::from_utf8_lossy(&output.stdout).to_string())
}

/// The lines of source files that have code in `program`. A tool of LLVM or of
/// binutils reads them, whichever the system has.
fn rows(program: &str) -> BTreeSet<(String, usize)> {
    let symbols = format!("{program}.dSYM");
    if Path::new(&symbols).exists() {
        return rows_of_llvm(&run("dwarfdump", &["--debug-line", &symbols]).expect("dwarfdump"));
    }
    if let Some(text) = run("llvm-dwarfdump", &["--debug-line", program]) {
        return rows_of_llvm(&text);
    }
    let text = run("objdump", &["--dwarf=decodedline", program]).expect("objdump");
    let row = |line: &str| {
        let mut parts = line.split_whitespace();
        Some((parts.next()?.to_string(), parts.next()?.parse().ok()?))
    };
    text.lines().filter_map(row).collect()
}

fn rows_of_llvm(text: &str) -> BTreeSet<(String, usize)> {
    let mut rows = BTreeSet::new();
    let mut files: HashMap<String, String> = HashMap::new();
    let mut index = String::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with("debug_line[") {
            files.clear();
        } else if let Some(rest) = line.strip_prefix("file_names[") {
            index = rest.trim_end_matches("]:").trim().to_string();
        } else if let Some(name) = line.strip_prefix("name: ") {
            files.insert(index.clone(), name.trim_matches('"').to_string());
        } else if line.starts_with("0x") {
            // Address, line, column, file.
            let parts: Vec<&str> = line.split_whitespace().collect();
            let file = files.get(parts[3]).expect("file of a row");
            rows.insert((file.clone(), parts[1].parse().expect("line")));
        }
    }
    rows
}

fn marked(file: &str, source: &str, mark: &str) -> BTreeSet<(String, usize)> {
    let lines = source.lines().enumerate();
    lines
        .filter(|(_, line)| line.contains(mark))
        .map(|(index, _)| (file.to_string(), index + 1))
        .collect()
}

#[test]
fn a_finished_program_knows_the_lines_of_all_its_files() {
    let folder = tempdir().expect("folder");
    let root = folder.path();
    fs::create_dir_all(root.join("src/app")).expect("create folders");
    fs::write(
        root.join("liyana.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write manifest");
    fs::write(root.join("src/app/shapes.liy"), SHAPES).expect("write module");
    fs::write(root.join("src/main.liy"), MAIN).expect("write main");
    let build = |name: &str, options: &[&str]| {
        let program = root.join(name).to_str().expect("path").to_string();
        let mut args = vec!["build", root.to_str().expect("path"), "--debug-info", "-o"];
        args.push(&program);
        args.extend(options);
        run(support::liyana(), &args).expect("aic");
        program
    };

    let program = build("plain", &[]);
    let found = rows(&program);
    let mut expected = marked("main.liy", MAIN, "// row");
    expected.extend(marked("shapes.liy", SHAPES, "// row"));
    let missing: Vec<_> = expected.difference(&found).collect();
    assert!(missing.is_empty(), "no code for {missing:?}");
    for (file, source) in [("main.liy", MAIN), ("shapes.liy", SHAPES)] {
        let last = source.lines().count();
        let wrong = found
            .iter()
            .find(|(name, line)| name == file && *line > last);
        assert_eq!(wrong, None, "{file} has {last} lines");
    }
    // A function of `std` has the lines of its own file.
    assert!(
        found.iter().any(|(name, _)| name == "time.liy"),
        "{found:?}"
    );

    // A large program is built in parts, and each part has its own debug information.
    let args = ["build", root.to_str().expect("path"), "--debug-info", "-o"];
    let in_parts = root.join("in_parts").to_str().expect("path").to_string();
    let output = Command::new(support::liyana())
        .args(args)
        .arg(&in_parts)
        .env("LIYANA_BUILD_PARTS", "16")
        .output()
        .expect("run aic");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(rows(&in_parts), found);

    // Optimized code keeps the information.
    let optimized = rows(&build("optimized", &["--release"]));
    assert!(optimized.iter().any(|(name, _)| name == "main.liy"));
    assert!(optimized.iter().any(|(name, _)| name == "shapes.liy"));

    // Debuggers compare the identity of the program and of its symbols.
    if cfg!(target_os = "macos") {
        let uuid = |path: &str| {
            let text = run("dwarfdump", &["--uuid", path]).expect("dwarfdump");
            text.split_whitespace().nth(1).map(str::to_string)
        };
        assert_eq!(uuid(&program), uuid(&format!("{program}.dSYM")));
    }

    // The message of a panic has the line too, for a package that was named by its
    // folder.
    let output = Command::new(&program).output().expect("run the program");
    let message = String::from_utf8_lossy(&output.stderr);
    let (_, line) = marked("main.liy", MAIN, "panic")
        .pop_first()
        .expect("panic");
    let place = format!("Liyana panic at src/main.liy:{line}:17: index_out_of_bounds");
    assert!(message.contains(&place), "{message}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        stdout.split_whitespace().collect::<Vec<_>>(),
        ["13", "18", "500500", "12", "366", "79", "77", "2", "77"]
    );
}

/// The `.dSYM` of an older build stays next to the program. With the UUID of the new
/// program, a debugger showed the lines of the old source for the new code.
#[cfg(target_os = "macos")]
#[test]
fn old_symbols_do_not_belong_to_a_new_program() {
    let dir = tempdir().expect("tempdir");
    let program = dir.path().join("program");
    let program = program.to_str().expect("path");
    let build = |source: &str, options: &[&str]| {
        fs::write(dir.path().join("main.liy"), source).expect("write source");
        let output = Command::new(support::liyana())
            .args(["build", "main.liy", "-o", program])
            .args(options)
            .current_dir(dir.path())
            .output()
            .expect("run aic");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        let symbols = format!("{program}.dSYM");
        let uuid = |path: &str| {
            let text = run("dwarfdump", &["--uuid", path]).expect("dwarfdump");
            text.split_whitespace().nth(1).expect("a UUID").to_string()
        };
        (uuid(program), uuid(&symbols))
    };
    let (of_program, of_symbols) = build("fn main() -> Int { 1 }", &["--debug-info"]);
    assert_eq!(of_program, of_symbols);
    let (of_program, of_symbols) = build("fn main() -> Int { 2 }", &[]);
    assert_ne!(of_program, of_symbols);
}
