//! The corpus of the port (#661): a test that compiles a new source makes
//! `make port-corpus-check` fail until the corpus is updated.
//!
//! The tests here work with a corpus that has only the files of the repository. The tests of
//! `scripts/port/corpus_tests.py` look at the parts of the tool.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use support::library::driver::{run_frontend, run_frontend_with_sources};
use tempfile::{tempdir, TempDir};

mod support;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

/// A source that only the test below compiles, so it is not in the corpus.
const NEW_SOURCE: &str = "fn main() -> Int { a_name_that_no_other_program_has }\n";

struct Project {
    folder: TempDir,
}

impl Project {
    fn new() -> Self {
        let folder = tempdir().expect("a folder");
        let project = Project { folder };
        let output = project.tool(&["update", "--from-records"]);
        assert!(output.status.success(), "{}", text(&output));
        project
    }

    fn records(&self) -> PathBuf {
        self.folder.path().join("records")
    }

    /// Runs one of the ignored tests below as `make` does.
    fn run_test(&self, name: &str) {
        let output = Command::new(std::env::current_exe().expect("this program"))
            .args(["--ignored", "--exact", name])
            .env(support::corpus::VARIABLE, self.records())
            .output()
            .expect("run a test");
        assert!(output.status.success(), "{}", text(&output));
        assert!(text(&output).contains("1 passed"), "{}", text(&output));
    }

    fn tool(&self, arguments: &[&str]) -> Output {
        Command::new("python3")
            .arg(Path::new(ROOT).join("scripts/port/corpus.py"))
            .arg("--corpus")
            .arg(self.folder.path().join("corpus"))
            .arg("--records")
            .arg(self.records())
            .args(arguments)
            .output()
            .expect("run corpus.py")
    }

    fn index(&self) -> serde_json::Value {
        let index = fs::read_to_string(self.folder.path().join("corpus/corpus.json"));
        serde_json::from_str(&index.expect("read the index")).expect("JSON")
    }

    /// The commands of the entries that the test `name` of this file uses.
    fn commands_of(&self, name: &str) -> Vec<(String, serde_json::Value)> {
        let index = self.index();
        let entries = index.as_object().expect("an object").iter();
        let used = entries.filter_map(|(_, entry)| {
            let commands = &entry["used"]["tests/port_corpus_tests.rs"][name];
            let kind = entry["kind"].as_str()?.to_string();
            (!commands.is_null()).then(|| (kind, commands.clone()))
        });
        used.collect()
    }
}

fn text(output: &Output) -> String {
    let texts = [&output.stdout, &output.stderr];
    texts.map(|text| String::from_utf8_lossy(text)).concat()
}

fn write(folder: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().expect("a folder")).expect("make a folder");
        fs::write(path, text).expect("write a file");
    }
}

#[test]
fn a_repository_in_a_temporary_folder_has_its_own_files() {
    let folder = tempdir().expect("a folder");
    let folder = fs::canonicalize(folder.path()).expect("the path without links");
    let repository = folder.join("repository");
    let caller = support::corpus::Caller {
        folder: folder.join("records"),
        program: folder.join("program"),
        file: String::new(),
        test: String::new(),
        temporary: vec![folder.clone(), repository.join("work")],
        repository,
    };
    for (path, expected) in [
        ("repository/std/new.aic", Some("std/new.aic")),
        ("repository/work/.tmpA/main.aic", None),
        ("repository/target/main.aic", None),
        (".tmpA/main.aic", None),
    ] {
        let found = caller.in_repository(&folder.join(path));
        assert_eq!(found.as_deref(), expected.map(Path::new), "{path}");
    }
}

#[test]
#[ignore = "another test starts it"]
fn compiles_a_new_source() {
    let folder = tempdir().expect("a folder");
    write(folder.path(), &[("wrong.aic", NEW_SOURCE)]);
    let found = run_frontend(&folder.path().join("wrong.aic")).expect("check");
    assert!(aicore::driver::has_errors(&found.diagnostics));
    let output = Command::new(support::aic())
        .args(["check", "wrong.aic", "--json"])
        .current_dir(folder.path())
        .output()
        .expect("run aic");
    assert_eq!(output.status.code(), Some(1));
}

#[test]
#[ignore = "another test starts it"]
fn compiles_packages() {
    let folder = tempdir().expect("a folder");
    let path = folder.path().display();
    let source = format!(
        "import tools.text;\nfn main() -> Int {{ let path = \"{path}/data\"; text.size(path) }}\n"
    );
    write(
        folder.path(),
        &[
            (
                "app/aic.toml",
                "[package]\nname = \"app\"\n\n[dependencies]\ntools = { path = \"../tools\" }\n",
            ),
            ("app/src/main.aic", &source),
            ("app/notes.txt", "no source\n"),
            ("tools/aic.toml", "[package]\nname = \"tools\"\n"),
            (
                "tools/src/text.aic",
                "module tools.text;\npub fn size(text: String) -> Int { 7 }\n",
            ),
        ],
    );
    let output = Command::new(support::aic())
        .arg("check")
        .current_dir(folder.path().join("app"))
        .output()
        .expect("run aic");
    assert!(output.status.success(), "{}", text(&output));
}

#[test]
#[ignore = "another test starts it"]
fn asks_a_daemon() {
    let folder = tempdir().expect("a folder");
    let source = "fn main() -> Int { a_name_that_only_the_daemon_gets }\n";
    write(folder.path(), &[("main.aic", source)]);
    let mut daemon = Command::new(support::aic())
        .arg("daemon")
        .current_dir(folder.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the daemon");
    let messages = concat!(
        r#"{"jsonrpc": "2.0", "id": 1, "method": "check", "params": {"input": "main.aic"}}"#,
        "\n",
        r#"{"jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": {}}"#,
        "\n"
    );
    let mut stdin = daemon.stdin.take().expect("stdin");
    std::io::Write::write_all(&mut stdin, messages.as_bytes()).expect("ask");
    let output = daemon.wait_with_output().expect("the end of the daemon");
    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("E1208"), "{}", text(&output));
}

#[test]
#[ignore = "another test starts it"]
fn has_files_that_only_an_editor_has() {
    let folder = tempdir().expect("a folder");
    let folder = folder
        .path()
        .canonicalize()
        .expect("the path of the folder");
    let main = "import app.more;\nimport std.only_here;\nfn main() -> Int { 0 }\n";
    write(
        &folder,
        &[
            ("aic.toml", "[package]\nname = \"app\"\n"),
            ("src/main.aic", main),
        ],
    );
    let std = Path::new(ROOT).canonicalize().expect("the repository");
    let texts = [
        (folder.join("src/more.aic"), "module app.more;\n"),
        (std.join("std/only_here.aic"), "module std.only_here;\n"),
    ];
    let texts = texts.map(|(path, text)| (path, text.to_string()));
    let main = folder.join("src/main.aic");
    let found = run_frontend_with_sources(&main, Default::default(), &texts.into());
    let found = found.expect("check").diagnostics;
    assert!(!aicore::driver::has_errors(&found), "{found:#?}");
}

#[test]
fn a_test_with_a_new_wrong_program_needs_an_update_of_the_corpus() {
    let project = Project::new();
    project.run_test("compiles_a_new_source");
    let output = project.tool(&["check"]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    for part in [
        "tests/port_corpus_tests.rs: these tests compile a source that is not in the corpus:",
        "    compiles_a_new_source\n",
        "    make port-corpus TEST=port_corpus_tests\n",
    ] {
        assert!(text(&output).contains(part), "{part}: {}", text(&output));
    }
    // A second look at the same records finds the same.
    assert_eq!(project.tool(&["check"]).status.code(), Some(1));

    let output = project.tool(&["update", "--from-records"]);
    assert!(output.status.success(), "{}", text(&output));
    let output = project.tool(&["check"]);
    assert!(output.status.success(), "{}", text(&output));
    let expected = serde_json::json!([
        {"call": "driver::run_frontend"},
        {"run": ["check", "{file}", "--json"]},
    ]);
    assert_eq!(
        project.commands_of("compiles_a_new_source"),
        [("file".to_string(), expected)]
    );

    // Nothing ran since the last check, so a green answer would say nothing.
    let output = project.tool(&["check"]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(text(&output).contains("there is nothing in"));
}

#[test]
fn an_entry_has_the_packages_and_no_path_of_this_computer() {
    let project = Project::new();
    project.run_test("compiles_packages");
    let output = project.tool(&["update", "--from-records"]);
    assert!(output.status.success(), "{}", text(&output));
    let expected = serde_json::json!([{"in": "app", "run": ["check"]}]);
    assert_eq!(
        project.commands_of("compiles_packages"),
        [("package".to_string(), expected)]
    );
    let files = project.folder.path().join("files");
    let output = project.tool(&["extract", files.to_str().expect("a UTF-8 path")]);
    assert!(output.status.success(), "{}", text(&output));
    let folders = fs::read_dir(&files).expect("the entries");
    let mut folders = folders.map(|it| it.expect("an entry").path());
    let of_test = folders.find(|it| {
        let main = fs::read_to_string(it.join("app/src/main.aic")).unwrap_or_default();
        main.contains("let path = \"/entry/data\"")
    });
    let of_test = of_test.expect("the entry of the test");
    assert!(of_test.join("app/aic.toml").exists());
    assert!(of_test.join("tools/aic.toml").exists());
    assert!(of_test.join("tools/src/text.aic").exists());
    assert!(!of_test.join("app/notes.txt").exists());
}

#[test]
fn files_that_only_an_editor_has_are_inputs() {
    let project = Project::new();
    project.run_test("has_files_that_only_an_editor_has");
    let output = project.tool(&["update", "--from-records"]);
    assert!(output.status.success(), "{}", text(&output));
    let call = "driver::run_frontend_with_sources";
    let mut found = project.commands_of("has_files_that_only_an_editor_has");
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        found,
        [
            (
                "file".to_string(),
                serde_json::json!([{"call": call, "of": "std/only_here.aic"}])
            ),
            (
                "package".to_string(),
                serde_json::json!([{"call": call, "of": "{entry}/src/main.aic"}])
            ),
        ]
    );
    let files = project.folder.path().join("files");
    let output = project.tool(&["extract", files.to_str().expect("a UTF-8 path")]);
    assert!(output.status.success(), "{}", text(&output));
    let folders = fs::read_dir(&files).expect("the entries");
    let mut folders = folders.map(|it| it.expect("an entry").path());
    let more = "module app.more;\n";
    assert!(
        folders.any(|it| fs::read(it.join("src/more.aic")).is_ok_and(|it| it == more.as_bytes()))
    );
}

#[test]
fn the_messages_for_a_daemon_have_sources_too() {
    let project = Project::new();
    project.run_test("asks_a_daemon");
    let output = project.tool(&["check"]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(text(&output).contains("    asks_a_daemon\n"));
}
