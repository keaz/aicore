//! Which function a call runs when several modules have one with its name.
//!
//! The checker decides it, and code generation does not search by name. Each
//! module can have its own `odd`.

use std::path::PathBuf;
use std::process::Command;

use tempfile::{tempdir, TempDir};

/// A project with the modules `files`, such as `("a.one", source)`. The entry is
/// the module `main`. The `module` lines are added.
fn project(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"equal_names\"\nmain = \"src/main.aic\"\n";
    std::fs::write(dir.path().join("aic.toml"), manifest).expect("write aic.toml");
    let source_dir = dir.path().join("src");
    for (module, source) in files {
        let file = source_dir.join(format!("{}.aic", module.replace('.', "/")));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
        let name = match *module {
            "main" => "equal_names.main",
            module => module,
        };
        std::fs::write(file, format!("module {name};\n{source}")).expect("write source");
    }
    let entry = source_dir.join("main.aic");
    (dir, entry)
}

fn assert_lines(files: &[(&str, &str)], expected: &[&str]) {
    let (_dir, entry) = project(files);
    let output = Command::new(env!("CARGO_BIN_EXE_aic"))
        .args(["run", "--check-leaks"])
        .arg(&entry)
        .env("AIC_LEAK_TRACE", "1")
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

#[test]
fn a_recursive_tail_call_stays_in_its_module() {
    // The jump to a function that calls the caller back went to the first
    // function with the name.
    assert_lines(
        &[
            (
                "a.two",
                "pub fn odd(n: Int) -> Int { 77 }\npub fn last(n: Int) -> Int { odd(n) }\n",
            ),
            (
                "b.one",
                r#"
pub fn even(n: Int) -> Int { if n == 0 { 1 } else { odd(n - 1) } }
pub fn odd(n: Int) -> Int { if n == 0 { 0 } else { even(n - 1) } }
"#,
            ),
            (
                "main",
                r#"
import a.two;
import b.one;
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    println_str(f"{b.one.even(1000000)} {b.one.odd(3)} {a.two.last(1)}");
    0
}
"#,
            ),
        ],
        &["1 1 77"],
    );
}
