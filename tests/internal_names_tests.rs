//! The tools show the names of the source, not the ones that the compiler makes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

mod support;

/// The modules under `folder`, such as `std.vec`.
fn modules(folder: &Path, prefix: &str, found: &mut Vec<String>) {
    for entry in fs::read_dir(folder).expect("read std") {
        let path = entry.expect("entry").path();
        let stem = path.file_stem().expect("name").to_string_lossy();
        let name = format!("{prefix}.{stem}");
        if path.is_dir() {
            modules(&path, &name, found);
        } else if path.extension().is_some_and(|it| it == "aic") {
            found.push(name);
        }
    }
}

#[test]
fn the_tools_show_no_internal_names() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut found = Vec::new();
    modules(&root.join("std"), "std", &mut found);
    found.sort();
    let imports: Vec<_> = found.iter().map(|it| format!("import {it};\n")).collect();
    assert!(imports.len() > 30, "{imports:?}");

    let dir = tempfile::tempdir().expect("tempdir");
    fs::create_dir(dir.path().join("src")).expect("make src");
    let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).expect("write");
    write(
        "aic.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.aic\"\n",
    );
    let program = "effect db;
const LIMIT: Int = 3;
type Count = Int;
struct Stack[T] { items: Vec[T] }
fn work[T, effect E](f: Fn() -> T effects { E, db }) -> T effects { E, db } capabilities { db } { f() }
fn main() -> Int { LIMIT - 3 }
";
    let source = format!("module app.main;\n{}{program}", imports.concat());
    write("src/main.aic", &source);

    let run = |args: &[&str]| -> String {
        let output = Command::new(support::liyana())
            .args(args)
            .current_dir(dir.path())
            .env("LIYANA_STD_ROOT", root.join("std"))
            .output()
            .expect("run aic");
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        let (out, err) = (text(&output.stdout), text(&output.stderr));
        assert!(output.status.success(), "{args:?}: {out}{err}");
        out
    };
    let all = ["--limit", "10000"];
    let mut outputs = vec![
        run(&["symbols", "--project", ".", "--json"]),
        run(&["query", "--project", ".", "--json"]),
        run(&["context", "--for", "function work", "--json"]),
        run(&[
            "validate-call",
            "std.concurrent.spawn",
            "--arg",
            "Fn() -> Int",
        ]),
        run(&["std-compat"]),
        run(&[&["suggest", "--partial", "work"][..], &all].concat()),
        // Nearly each name has an `e`.
        run(&[&["suggest", "--partial", "e"][..], &all].concat()),
    ];
    assert!(outputs[5].contains("fn work[T, effect E](f: Fn() -> T effects { E, db })"));
    let spawn =
        "fn std.concurrent.spawn[T, effect E](f: Fn() -> T effects { E, panic }) -> Task[T]";
    assert!(outputs[6].contains(spawn), "{}", outputs[6]);
    run(&["doc", "src/main.aic", "--output", "docs"]);
    for name in ["index.md", "index.html", "api.json"] {
        outputs.push(fs::read_to_string(dir.path().join("docs").join(name)).expect("read doc"));
    }
    for output in outputs {
        let internal = output.lines().find(|line| {
            line.contains(['\u{01C0}', '\u{01C1}', '\u{01C2}']) || line.contains("__aic_")
        });
        assert_eq!(internal, None);
    }

    // Three edits make another word of one with four letters.
    let near = run(&["suggest", "--partial", "atan"]);
    assert!(!near.contains("spawn"), "{near}");
    assert!(run(&["suggest", "--partial", "wrok"]).contains("app.main.work"));
}
