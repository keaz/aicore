//! The trace of a panic in a program with `--debug-info` has a file and a line for each
//! call. Nothing that is wrong with the debug information changes the panic.

#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::{tempdir, TempDir};

mod support;

const STOCK: &str = r#"module shop.stock;

import std.vec;

pub fn pick(list: Vec[Int], at: Int) -> Int {
    list[at] // third
}
"#;

const MAIN: &str = r#"module shop.main;

import std.io;
import std.vec;
import shop.stock;

fn twice(list: Vec[Int], at: Int) -> Int {
    let one = stock.pick(list, at); // second
    one * 2
}

fn main() -> Int effects { io } capabilities { io } {
    let value = twice([1, 2, 3], 7); // first
    println_int(value);
    0
}
"#;

const MESSAGE: &str = "Liyana panic at src/shop/stock.liy:6:5: ";

struct Program {
    dir: TempDir,
    path: PathBuf,
}

fn build(options: &[&str]) -> Program {
    build_with(options, &[])
}

fn build_with(options: &[&str], environment: &[(&str, &str)]) -> Program {
    let dir = tempdir().expect("tempdir");
    let source = dir.path().join("src/shop");
    fs::create_dir_all(&source).expect("make folders");
    let manifest = "[package]\nname = \"shop\"\nmain = \"src/shop/main.liy\"\n";
    fs::write(dir.path().join("liyana.toml"), manifest).expect("write liyana.toml");
    fs::write(source.join("main.liy"), MAIN).expect("write main");
    fs::write(source.join("stock.liy"), STOCK).expect("write stock");
    let path = dir.path().join("program");
    let output = Command::new(support::liyana())
        .args(["build", "src/shop/main.liy", "-o", "program"])
        .args(options)
        .envs(environment.iter().copied())
        .current_dir(dir.path())
        .output()
        .expect("run aic");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    Program { dir, path }
}

/// The trace of `program`, which must end with the panic and its exit code.
fn trace(program: &Path) -> String {
    let output = Command::new(program)
        .env("LIYANA_BACKTRACE", "1")
        .output()
        .expect("run the program");
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(stderr.starts_with(MESSAGE), "{stderr}");
    assert!(stderr.contains("stack backtrace:\n  0: "), "{stderr}");
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    stderr
}

/// The files and lines in the trace.
fn places(trace: &str) -> Vec<String> {
    let lines = trace.lines();
    let places = lines.filter_map(|line| line.trim_start().strip_prefix("at "));
    let line_of = |place: &str| place.rsplit_once(':').expect("a column").0.to_string();
    places.map(line_of).collect()
}

const PLACES: [&str; 3] = [
    "src/shop/stock.liy:6",
    "src/shop/main.liy:8",
    "src/shop/main.liy:13",
];

#[test]
fn a_panic_in_the_third_function_shows_three_lines() {
    a_trace_has_three_lines(&build(&["--debug-info"]));
}

/// The three functions are in three objects, and each one has lines of its own.
#[test]
fn a_program_in_parts_shows_the_same_lines() {
    let in_parts = [("LIYANA_BUILD_PARTS", "32")];
    a_trace_has_three_lines(&build_with(&["--debug-info"], &in_parts));
}

fn a_trace_has_three_lines(program: &Program) {
    let trace = trace(&program.path);
    assert_eq!(places(&trace), PLACES, "{trace}");
    for name in ["pick", "twice", "aic_main"] {
        assert!(trace.contains(name), "{name}: {trace}");
    }
    // The folders of the computer that built the program are not in the places. A line of
    // Linux also has the path of the program that runs.
    let folder = program.dir.path().to_str().expect("path");
    let mut lines = trace.lines().map(str::trim_start);
    let in_place = lines.find(|line| line.starts_with("at ") && line.contains(folder));
    assert_eq!(in_place, None, "{trace}");
}

#[test]
fn another_working_folder_and_a_link_find_the_lines() {
    let program = build(&["--debug-info"]);
    let other = tempdir().expect("tempdir");
    let link = other.path().join("link");
    std::os::unix::fs::symlink(&program.path, &link).expect("link");
    let output = Command::new(&link)
        .current_dir(other.path())
        .env("LIYANA_BACKTRACE", "1")
        .output()
        .expect("run the program");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(places(&stderr), PLACES, "{stderr}");
}

/// The optimizer makes one function of the three, and its line is that of the panic.
#[test]
fn an_optimized_program_shows_right_lines() {
    let program = build(&["--debug-info", "--release"]);
    let trace = trace(&program.path);
    let found = places(&trace);
    assert_eq!(
        found.first().map(String::as_str),
        Some(PLACES[0]),
        "{trace}"
    );
    for place in &found {
        assert!(PLACES.contains(&place.as_str()), "{trace}");
    }
}

#[test]
fn without_debug_info_a_trace_has_no_lines() {
    let program = build(&[]);
    let trace = trace(&program.path);
    assert_eq!(places(&trace), Vec::<String>::new(), "{trace}");
    let bytes = fs::read(&program.path).expect("read the program");
    let has = |name: &[u8]| bytes.windows(name.len()).any(|part| part == name);
    assert!(!has(b"aic_rt_trace_files"));
}

/// The file with the lines: the program on Linux.
fn file_with_lines(program: &Path) -> PathBuf {
    if !cfg!(target_os = "macos") {
        return program.to_path_buf();
    }
    let folder = program.with_extension("dSYM");
    folder.join("Contents/Resources/DWARF/program")
}

/// Where `.debug_line` or `__debug_line` is, as LLVM and binutils say it.
fn line_table(file: &Path) -> std::ops::Range<usize> {
    let bytes = fs::read(file).expect("read the file");
    let number = |at: usize, size: usize| {
        let part = &bytes[at..at + size];
        let digits = part.iter().rev();
        digits.fold(0usize, |sum, byte| sum << 8 | usize::from(*byte))
    };
    if cfg!(target_os = "macos") {
        let name = b"__debug_line\0\0\0\0__DWARF";
        let at = bytes.windows(name.len()).position(|part| part == name);
        let at = at.expect("section") + 32;
        let (size, start) = (number(at + 8, 8), number(at + 16, 4));
        return start..start + size;
    }
    let (table, count, names) = (number(0x28, 8), number(0x3c, 2), number(0x3e, 2));
    let section = |index: usize| table + index * 64;
    let names = number(section(names) + 0x18, 8);
    let found = (0..count).find(|index| {
        let name = names + number(section(*index), 4);
        bytes[name..].starts_with(b".debug_line\0")
    });
    let at = section(found.expect("section"));
    let start = number(at + 0x18, 8);
    start..start + number(at + 0x20, 8)
}

/// A wrong table can give no line or a wrong one, but the panic stays the same.
#[test]
fn a_changed_line_table_never_changes_the_panic() {
    let program = build(&["--debug-info"]);
    let file = file_with_lines(&program.path);
    let table = line_table(&file);
    let good = fs::read(&file).expect("read the file");
    let changed = program.dir.path().join("changed");
    fs::copy(&file, &changed).expect("copy");
    let run_with = |bytes: &[u8]| {
        fs::write(&changed, bytes).expect("write");
        // A new file, because the system keeps what it knows about a signed one. This
        // process does not write it, see `copy_compiler`.
        fs::remove_file(&file).expect("remove");
        support::copy_compiler(&changed, &file);
        trace(&program.path)
    };

    for byte in [0, 1, 0x7f, 0x80, 0xff] {
        let mut bytes = good.clone();
        bytes[table.clone()].fill(byte);
        assert_eq!(places(&run_with(&bytes)), Vec::<String>::new(), "{byte}");
    }
    // The same changes in every run. Each one hits the header or the program.
    let mut random = 0x2545_f491_4f6c_dd1d_u64;
    for _ in 0..60 {
        let mut bytes = good.clone();
        for _ in 0..4 {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            let at = table.start + random as usize % table.len();
            bytes[at] = (random >> 32) as u8;
        }
        run_with(&bytes);
    }
    // One change at each byte of the first header.
    for at in table.clone().take(48) {
        let mut bytes = good.clone();
        bytes[at] ^= 0xff;
        run_with(&bytes);
    }
    assert_eq!(places(&run_with(&good)), PLACES);
}

/// On macOS the lines are in a file next to the program.
#[cfg(target_os = "macos")]
#[test]
fn a_missing_cut_or_foreign_symbol_file_gives_a_trace_without_lines() {
    let program = build(&["--debug-info"]);
    let file = file_with_lines(&program.path);
    let good = fs::read(&file).expect("read the symbols");
    let table = line_table(&file);

    for size in [0, 3, 31, 32, 100, 1000, table.start, table.end - 1] {
        fs::write(&file, &good[..size]).expect("cut");
        let trace = trace(&program.path);
        assert_eq!(places(&trace), Vec::<String>::new(), "{size}: {trace}");
        assert!(trace.contains("aic_main"), "{size}: {trace}");
    }

    // The symbols of another build have another UUID.
    let other = build(&["--debug-info", "--release"]);
    fs::copy(file_with_lines(&other.path), &file).expect("copy");
    assert_eq!(places(&trace(&program.path)), Vec::<String>::new());

    // A folder and a pipe in the place of the file.
    fs::remove_file(&file).expect("remove");
    fs::create_dir(&file).expect("make a folder");
    assert_eq!(places(&trace(&program.path)), Vec::<String>::new());
    fs::remove_dir(&file).expect("remove");
    let made = Command::new("mkfifo").arg(&file).status().expect("mkfifo");
    assert!(made.success());
    assert_eq!(places(&trace(&program.path)), Vec::<String>::new());

    fs::remove_dir_all(program.path.with_extension("dSYM")).expect("remove");
    assert_eq!(places(&trace(&program.path)), Vec::<String>::new());
}

/// A program can lose its debug information with `strip`.
#[cfg(target_os = "linux")]
#[test]
fn a_stripped_program_gives_a_trace_without_lines() {
    let program = build(&["--debug-info"]);
    let status = Command::new("strip").arg(&program.path).status();
    assert!(status.expect("strip").success());
    assert_eq!(places(&trace(&program.path)), Vec::<String>::new());
}
