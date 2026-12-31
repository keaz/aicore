//! A search for sources skips the files and folders whose names begin with a point. macOS writes
//! such a file next to each file on a drive with exFAT and into a tar archive: `._main.liy` has
//! no text. A file or folder that the user names is used all the same.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use tempfile::{tempdir, TempDir};

mod support;

const PROJECT: [(&str, &str); 3] = [
    (
        "liyana.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    ),
    (
        "src/main.liy",
        "module demo.main;\n\n/// Adds one.\npub fn next(n: Int) -> Int {\n    n + 1\n}\n\nfn main() -> Int {\n    next(-1)\n}\n",
    ),
    (
        "tests/more_tests.liy",
        "module demo.more_tests;\n\nimport demo.main;\n\n#[test]\nfn adds() -> () {\n    assert_eq(main.next(1), 2);\n}\n",
    ),
];
/// No parser and no formatter accepts it, and its test fails.
const BROKEN: &str =
    "module demo.broken;\nfn broken( { }\n#[test]\nfn f() -> () { panic(\"x\") }\n";

fn write(folder: &Path, name: &str, text: &[u8]) {
    let file = folder.join(name);
    fs::create_dir_all(file.parent().expect("parent")).expect("folder");
    fs::write(file, text).expect("write");
}

fn project(has_hidden_files: bool) -> TempDir {
    let folder = tempdir().expect("tempdir");
    for (name, text) in PROJECT {
        write(folder.path(), name, text.as_bytes());
    }
    if has_hidden_files {
        for name in ["._aic.toml", "src/._main.liy", "tests/._more_tests.liy"] {
            write(folder.path(), name, b"\0\x05\x16\x07\0\xff\xfeMac OS X");
        }
        for name in ["src/.draft.liy", ".tools/src/broken.liy"] {
            write(folder.path(), name, BROKEN.as_bytes());
        }
    }
    folder
}

fn run(folder: &Path, args: &[&str]) -> Output {
    Command::new(support::liyana())
        .args(args)
        .current_dir(folder)
        .output()
        .expect("run aic")
}

/// The exit code and the text of `liyana <args>`, without the times and the path of the folder.
fn answer(folder: &Path, args: &[&str]) -> (Option<i32>, String) {
    let output = run(folder, args);
    let text = [output.stdout, output.stderr].concat();
    let root = fs::canonicalize(folder).expect("path");
    let text = String::from_utf8_lossy(&text)
        .replace(&*root.to_string_lossy(), "")
        .replace(&*folder.to_string_lossy(), "");
    let lines = text.lines().filter(|line| !line.contains("ms"));
    (output.status.code(), lines.collect::<Vec<_>>().join("\n"))
}

#[test]
fn a_search_for_sources_skips_hidden_files_and_folders() {
    let (clean, hidden) = (project(false), project(true));
    let commands: [&[&str]; 15] = [
        &["fmt", ".", "--check"],
        &["check", "."],
        &["check", ".", "--warn-unused"],
        &["test", "."],
        &["test", "src"],
        &["lock", "."],
        &["doc", "."],
        &["coverage", "."],
        &["migrate", ".", "--dry-run"],
        &["verify-intrinsics", "."],
        &["symbols", "--json"],
        &["query", "--json"],
        &["context", "--for", "function next"],
        &["checkpoint", "create"],
        &["build", "src/main.liy", "-o", "main"],
    ];
    for args in commands {
        let expected = answer(clean.path(), args);
        assert_eq!(expected.0, Some(0), "{args:?}: {expected:?}");
        assert_eq!(answer(hidden.path(), args), expected, "{args:?}");
    }
    let lock = |folder: &TempDir| fs::read(folder.path().join("liyana.lock")).expect("liyana.lock");
    assert_eq!(lock(&hidden), lock(&clean));
}

#[test]
fn a_hidden_file_that_the_user_names_is_used() {
    let folder = project(true);
    let right =
        "fn main() -> Int {\n    0\n}\n\n#[test]\nfn one() -> () {\n    assert_eq(1, 1);\n}\n";
    write(folder.path(), ".notes/try.liy", right.as_bytes());
    for (args, code) in [
        (&["fmt", ".notes/try.liy", "--check"][..], 0),
        (&["fmt", ".notes", "--check"], 0),
        (&["check", ".notes/try.liy"], 0),
        (&["run", ".notes/try.liy"], 0),
        (&["test", ".notes/try.liy"], 0),
        (&["fmt", "src/.draft.liy", "--check"], 1),
        (&["check", "src/.draft.liy"], 1),
        (&["fmt", ".tools", "--check"], 1),
        (&["test", ".tools"], 1),
    ] {
        let output = run(folder.path(), args);
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
    }
    let output = run(folder.path(), &["test", ".notes/try.liy"]);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("one"), "{text}");
}
