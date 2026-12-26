//! A built program contains only the code that it needs (SPEED-T1).
//!
//! The tests look into the built files.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::fs;
use std::process::{Command, Output};

use tempfile::{tempdir, TempDir};

mod support;

struct Project {
    root: TempDir,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let root = tempdir().expect("project");
        for (name, text) in files {
            let file = root.path().join(name);
            fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
            fs::write(file, text).expect("write file");
        }
        Self { root }
    }

    fn aic(&self, args: &[&str]) -> Output {
        let mut command = Command::new(support::aic());
        let command = command.args(args).current_dir(self.root.path());
        command.output().expect("run aic")
    }

    /// Runs `aic` and gives what it writes to stdout.
    fn succeeds(&self, args: &[&str]) -> String {
        let output = self.aic(args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:#?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// The names in a built file, as `nm` shows them.
    fn symbols(&self, file: &str) -> String {
        let mut nm = Command::new("nm");
        let nm = nm.arg(file).current_dir(self.root.path());
        String::from_utf8_lossy(&nm.output().expect("run nm").stdout).into_owned()
    }

    fn size(&self, file: &str) -> u64 {
        let file = fs::metadata(self.root.path().join(file));
        file.expect("a built file").len()
    }
}

const ONLY_DATA_REFERS_TO_THEM: &str = r#"import std.box;
import std.io;
import std.vec;

trait Shape {
    fn area(self: Self) -> Int;
}
struct Square { side: Int }
struct Circle { radius: Int }
impl Shape[Square] {
    fn area(self: Square) -> Int { squared(self.side) }
}
impl Shape[Circle] {
    fn area(self: Circle) -> Int { 3 * squared(self.radius) }
}
fn squared(x: Int) -> Int { x * x }

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}
struct Door { id: Int }
impl Drop[Door] {
    fn drop(self: Door) -> () effects { io } capabilities { io } { closed(self.id); }
}
fn closed(id: Int) -> () effects { io } capabilities { io } { println_int(id); }

struct Lamp { id: Int }
impl Drop[Lamp] {
    fn drop(self: Lamp) -> () effects { io } capabilities { io } { println_int(self.id); }
}
fn no_lamp() -> () effects { io } capabilities { io } { let _lamp = Lamp { id: 0 }; }

enum List { End, More(Door, Box[List]) }

fn twice(x: Int) -> Int { x * 2 }
fn thrice(x: Int) -> Int { x * 3 }
fn above(x: Int) -> Int { x + 100 }
fn apply(change: Fn(Int) -> Int, x: Int) -> Int { change(x) }

fn main() -> Int effects { io } capabilities { io } {
    let shape: dyn Shape = Square { side: 3 };
    println_int(shape.area());
    println_int(apply(twice, 4));
    println_int(apply(|x: Int| -> Int { above(x) }, 5));
    let _list = More(Door { id: 7 }, box.new_box(End()));
    0
}
"#;

const PRINTS_ONE_NUMBER: &str = "import std.io;

fn main() -> Int effects { io } capabilities { io } {
    println_int(7);
    0
}
";

#[test]
fn a_program_that_prints_a_number_is_small() {
    let project = Project::new(&[("one.aic", PRINTS_ONE_NUMBER)]);
    for level in ["-O0", "-O2"] {
        project.succeeds(&["build", "one.aic", level, "-o", "one"]);
        let run = Command::new(project.root.path().join("one")).output();
        assert_eq!(run.expect("run the program").stdout, b"7\n");
        let size = project.size("one");
        assert!(size < 100_000, "{level}: {size} bytes");
        let symbols = project.symbols("one");
        assert!(symbols.contains("main"), "{symbols}");
        for part in ["_fs_", "_net_", "_proc_", "_tls_", "_http_", "_json_"] {
            let part = format!("aic_rt{part}");
            assert!(!symbols.contains(&part), "{level} {part}: {symbols}");
        }
    }
}

#[test]
fn two_builds_of_a_program_have_equal_bytes() {
    let project = Project::new(&[("data.aic", ONLY_DATA_REFERS_TO_THEM)]);
    for level in ["-O0", "-O2"] {
        // macOS signs a program with its name.
        let build = |folder: &str| {
            let output = project.root.path().join(folder).join("data");
            fs::create_dir_all(output.parent().expect("folder")).expect("create folder");
            let path = output.to_str().expect("path");
            project.succeeds(&["build", "data.aic", level, "-o", path]);
            fs::read(output).expect("read the program")
        };
        assert!(build("first") == build("second"), "{level}");
    }
}
