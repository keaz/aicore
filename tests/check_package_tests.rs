//! `liyana check <folder>` checks each file under `src` of a package, also a file that the
//! main file does not import.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;
use tempfile::{tempdir, TempDir};

mod support;

const MANIFEST: &str = "[package]\nname = \"geo\"\n";
const MAIN: &str = "import geo.area;\nfn main() -> Int { area.area(1, 2) }\n";
const AREA: &str = "module geo.area;\npub fn area(w: Int, h: Int) -> Int { w * h }\n";
/// `E1214` for the second argument.
const BROKEN: &str =
    "module geo.sides;\nimport geo.area;\npub fn square(w: Int) -> Int { area.area(w, \"2\") }\n";

fn package(files: &[(&str, &str)]) -> TempDir {
    let folder = tempdir().expect("tempdir");
    for (name, text) in files {
        let file = folder.path().join(name);
        fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        fs::write(file, text).expect("write");
    }
    folder
}

/// The exit code of `liyana <args>` in `folder`, and `code file:line` for each diagnostic.
fn found(folder: &Path, args: &[&str]) -> (i32, Vec<String>) {
    let output = Command::new(support::liyana())
        .args(args)
        .arg("--json")
        .current_dir(folder)
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let diagnostics: Value = serde_json::from_str(&stdout).unwrap_or_else(|_| panic!("{stderr}"));
    (output.status.code().expect("code"), places(&diagnostics))
}

fn places(diagnostics: &Value) -> Vec<String> {
    let all = diagnostics.as_array().expect("diagnostics").iter();
    let places = all.map(|it| {
        let place = &it["spans"][0];
        let file = Path::new(place["file"].as_str().expect("file"));
        let name = file.file_name().expect("name").to_string_lossy();
        let code = it["code"].as_str().expect("code");
        format!("{code} {name}:{}", place["start_line"])
    });
    places.collect()
}

#[test]
fn a_folder_checks_the_files_that_main_does_not_import() {
    let folder = package(&[
        ("liyana.toml", MANIFEST),
        ("src/main.liy", MAIN),
        ("src/area.liy", AREA),
        ("src/shapes/sides.liy", BROKEN),
    ]);
    let error = (1, vec!["E1214 sides.liy:3".to_string()]);
    let fine = (0, Vec::new());
    let folder = folder.path();
    let whole = folder.to_str().expect("path");
    for args in [
        &["check"][..],
        &["check", "."],
        &["check", whole],
        &["diag"],
        &["diag", "."],
    ] {
        assert_eq!(found(folder, args), error, "{args:?}");
    }
    // A file is the program that it is, as in `liyana build`.
    assert_eq!(found(folder, &["check", "src/main.liy"]), fine);
    assert_eq!(found(folder, &["check", "src/shapes/sides.liy"]), error);
}

#[test]
fn a_library_needs_no_main() {
    let folder = package(&[
        ("liyana.toml", MANIFEST),
        ("src/area.liy", AREA),
        (
            "src/sides.liy",
            "module geo.sides;\nimport geo.area;\npub fn square(w: Int) -> Int { area.area(w, w) }\n",
        ),
    ]);
    assert_eq!(found(folder.path(), &["check", "."]), (0, Vec::new()));
    fs::write(folder.path().join("src/sides.liy"), BROKEN).expect("write");
    let error = (1, vec!["E1214 sides.liy:3".to_string()]);
    assert_eq!(found(folder.path(), &["check", "."]), error);
}

/// An error in a file that others import is there once, and each file has its own errors.
#[test]
fn each_error_is_there_once() {
    let folder = package(&[
        ("liyana.toml", MANIFEST),
        ("src/main.liy", "fn main() -> Int { \"0\" }\n"),
        ("src/a.liy", "module geo.a;\nimport geo.sides;\n"),
        ("src/area.liy", AREA),
        ("src/b.liy", "module geo.b;\nimport geo.sides;\n"),
        ("src/broken.liy", "module geo.broken;\nfn ( {\n"),
        ("src/sides.liy", BROKEN),
        // Two files that import each other.
        ("src/x.liy", "module geo.x;\nimport geo.y;\n"),
        ("src/y.liy", "module geo.y;\nimport geo.x;\n"),
    ]);
    let (code, mut found) = found(folder.path(), &["check", "."]);
    assert_eq!(code, 1);
    let all = found.len();
    found.sort();
    found.dedup();
    let of = |file: &str| {
        let codes = found.iter().filter_map(|it| it.split_once(' '));
        let codes = codes.filter(|(_, place)| place.starts_with(file));
        codes.map(|(code, _)| code).collect::<Vec<_>>()
    };
    assert_eq!(found.len(), all, "{found:?}");
    assert_eq!(of("sides.liy"), ["E1214"]);
    assert_eq!(of("main.liy").len(), 1, "{found:?}");
    assert!(!of("broken.liy").is_empty(), "{found:?}");
    assert_eq!(of("x.liy"), ["E2103"]);
}

/// Another package in a folder of this one has its own check, and only `src` has the code of
/// the package. Without `liyana.toml` there is no package.
#[test]
fn a_folder_checks_only_its_own_package() {
    let broken = "fn main() -> Int { \"0\" }\n";
    let folder = package(&[
        ("liyana.toml", MANIFEST),
        ("src/main.liy", MAIN),
        ("src/area.liy", AREA),
        (
            "src/vendor/other/liyana.toml",
            "[package]\nname = \"other\"\n",
        ),
        ("src/vendor/other/src/main.liy", broken),
        ("notes/idea.liy", broken),
    ]);
    assert_eq!(found(folder.path(), &["check", "."]), (0, Vec::new()));

    let folder = package(&[
        ("src/main.liy", "fn main() -> Int { 0 }\n"),
        ("src/shapes/sides.liy", BROKEN),
    ]);
    assert_eq!(found(folder.path(), &["check", "."]), (0, Vec::new()));
}

#[test]
fn a_workspace_checks_each_file_of_its_members() {
    let folder = package(&[
        (
            "liyana.workspace.toml",
            "[workspace]\nmembers = [\"geo\", \"tool\"]\n",
        ),
        ("geo/liyana.toml", MANIFEST),
        ("geo/src/area.liy", AREA),
        ("geo/src/sides.liy", BROKEN),
        ("tool/liyana.toml", "[package]\nname = \"tool\"\n"),
        ("tool/src/main.liy", "fn main() -> Int { 0 }\n"),
    ]);
    let error = (1, vec!["E1214 sides.liy:3".to_string()]);
    assert_eq!(found(folder.path(), &["check", "."]), error);
}

/// A main file with a name in `liyana.toml` must exist, and a package needs at least one file.
/// The error is the one of `liyana build`, and names the package.
#[test]
fn a_package_without_its_program_is_an_error() {
    let folder = package(&[
        (
            "liyana.toml",
            "[package]\nname = \"geo\"\nmain = \"src/app.liy\"\n",
        ),
        ("src/area.liy", AREA),
    ]);
    let error = (1, vec!["E2131 liyana.toml:1".to_string()]);
    assert_eq!(found(folder.path(), &["check", "."]), error);
    let folder = package(&[("liyana.toml", MANIFEST), ("notes/idea.liy", AREA)]);
    assert_eq!(found(folder.path(), &["check"]), error);
    let missing = found(folder.path(), &["check", "src"]);
    assert_eq!(missing, (1, vec!["E2131 src:null".to_string()]));
}

#[test]
fn the_daemon_checks_the_same_files() {
    let folder = package(&[
        ("liyana.toml", MANIFEST),
        ("src/main.liy", MAIN),
        ("src/area.liy", AREA),
        ("src/sides.liy", BROKEN),
    ]);
    let mut daemon = Command::new(support::liyana())
        .arg("daemon")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the daemon");
    let mut requests = daemon.stdin.take().expect("stdin");
    for id in 1..=2 {
        let params = serde_json::json!({ "input": folder.path() });
        let request =
            serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": "check", "params": params });
        writeln!(requests, "{request}").expect("send");
    }
    drop(requests);
    let output = daemon.wait_with_output().expect("wait");
    let text = String::from_utf8_lossy(&output.stdout);
    let results = text.lines().map(|line| {
        let response: Value = serde_json::from_str(line).expect("json");
        response["result"].clone()
    });
    let results = results.collect::<Vec<_>>();
    assert_eq!(results.len(), 2, "{text}");
    for (result, is_repeated) in results.iter().zip([false, true]) {
        assert_eq!(places(&result["diagnostics"]), ["E1214 sides.liy:3"]);
        assert_eq!(result["ok"], false);
        assert_eq!(result["cache_hit"], is_repeated);
    }
}
