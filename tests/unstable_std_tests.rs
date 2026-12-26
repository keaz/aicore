//! `#[unstable]`: the parts of `std` that no promise covers.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

/// A module of `std` with stable and unstable parts.
const TRIAL: &str = r#"module std.trial;

/// Gives a number.
pub fn start() -> Int { 1 }

/// Gives a better number.
#[unstable]
pub fn guess(n: Int) -> Int { n + 1 }

#[unstable]
pub struct Plan { pub steps: Int }

impl Plan {
    pub fn length(self) -> Int { self.steps }
}

pub struct Way { pub steps: Int }

impl Way {
    #[unstable]
    pub fn turns(self) -> Int { self.steps }

    pub fn length(self) -> Int { self.steps }
}

#[unstable]
pub enum Mood { Good, Bad }

#[unstable]
pub trait Rated[T] {
    fn rate(self: T) -> Int;
}

pub trait Named[T] {
    fn id(self: T) -> Int;

    #[unstable]
    fn alias(self: T) -> Int { 0 }
}

impl Named[Way] {
    fn id(self) -> Int { self.steps }
}

#[unstable]
const MOST: Int = 3;

const LEAST: Int = 1;

#[unstable]
type Steps = Int;
"#;

struct Project {
    folder: TempDir,
}

impl Project {
    fn new() -> Self {
        let project = Project {
            folder: tempdir().expect("tempdir"),
        };
        project.write("std/trial.aic", TRIAL);
        project
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let file = self.path(name);
        std::fs::create_dir_all(file.parent().expect("folder")).expect("make folder");
        std::fs::write(file, text).expect("write file");
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(support::aic());
        command
            .args(args)
            .current_dir(self.folder.path())
            .env("AIC_STD_ROOT", self.path("std"));
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run aic")
    }

    /// The output of a command that must succeed.
    fn stdout(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:#?}");
        String::from_utf8(output.stdout).expect("UTF-8")
    }
}

fn first_word(signature: &str) -> &str {
    let end = signature.find(['(', ':', ' ']).unwrap_or(signature.len());
    match signature.split_once('(') {
        Some((name, _)) if name.contains("::") => name,
        _ => &signature[..end],
    }
}

#[test]
fn the_baseline_has_the_marks_of_types_and_their_methods() {
    let project = Project::new();
    let baseline = project.stdout(&["std-compat"]);
    let snapshot: Value = serde_json::from_str(&baseline).expect("JSON");
    let marked = |unstable: bool| -> Vec<String> {
        let symbols = snapshot["symbols"].as_array().expect("symbols").iter();
        let symbols = symbols.filter(|it| (it["unstable"] == json!(true)) == unstable);
        let mut names: Vec<_> = symbols
            .map(|it| {
                let signature = it["signature"].as_str().expect("signature");
                format!("{} {}", it["kind"].as_str().unwrap(), first_word(signature))
            })
            .collect();
        names.sort();
        names
    };
    assert_eq!(
        marked(true),
        [
            "const MOST",
            "enum Mood",
            "fn Named::alias",
            "fn Plan::length",
            "fn Rated::rate",
            "fn Way::turns",
            "fn guess",
            "impl Plan[];",
            "struct Plan",
            "trait Rated[T];",
            "type Steps",
        ]
    );
    assert_eq!(
        marked(false),
        [
            "const LEAST",
            "fn Named::id",
            "fn Way::length",
            "fn start",
            "impl Named[Way];",
            "impl Way[];",
            "struct Way",
            "trait Named[T];",
        ]
    );
}

#[test]
fn only_a_change_of_a_stable_part_is_breaking() {
    let project = Project::new();
    let baseline = project.stdout(&["std-compat"]);
    project.write("baseline.json", &baseline);
    let check = ["std-compat", "--check", "--baseline", "baseline.json"];

    // An unstable function gets another parameter, and an unstable type goes away.
    let changed = TRIAL
        .replace("guess(n: Int) -> Int { n + 1 }", "guess() -> Int { 1 }")
        .replace("#[unstable]\npub enum Mood { Good, Bad }\n", "");
    project.write("std/trial.aic", &changed);
    project.stdout(&check);

    // It becomes stable.
    let stable = TRIAL.replace("#[unstable]\npub fn guess", "pub fn guess");
    project.write("std/trial.aic", &stable);
    project.stdout(&check);

    let marked = TRIAL.replace("pub fn start", "#[unstable]\npub fn start");
    project.write("std/trial.aic", &marked);
    let output = project.run(&check);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    let expected = "  `#[unstable]` on a part that programs can use: std.trial start() -> Int\n";
    assert!(stderr.contains(expected), "{stderr}");
}

const USER: &str = "module app.main;

import std.trial;

fn main() -> Int {
    trial.guess(1) - 2
}
";

#[test]
fn the_documents_say_that_a_part_is_unstable() {
    let project = Project::new();
    project.write("main.aic", USER);
    project.stdout(&["doc", "main.aic", "--output", "docs"]);

    let read = |name: &str| std::fs::read_to_string(project.path(name)).expect(name);
    let api: Value = serde_json::from_str(&read("docs/api.json")).expect("JSON");
    let modules = api["modules"].as_array().expect("modules");
    let module = modules.iter().find(|it| it["module"] == "std.trial");
    let items = module.expect("std.trial")["items"]
        .as_array()
        .expect("items");
    let item = |name: &str| {
        let found = items.iter();
        let found = found
            .filter(|it| it["kind"] != "impl")
            .find(|it| it["name"] == name);
        found.unwrap_or_else(|| panic!("{name}: {items:#?}"))
    };
    for name in ["guess", "Plan", "Mood", "Rated"] {
        let signature = item(name)["signature"].as_str().expect("signature");
        assert!(signature.starts_with("#[unstable] "), "{signature}");
        assert_eq!(item(name)["unstable"], true, "{name}");
    }
    assert_eq!(item("start")["unstable"], Value::Null);

    let line = "It can change or go away in each version";
    assert!(read("docs/index.md").contains(&format!("- Unstable: {line}")));
    assert!(read("docs/index.html").contains(&format!("<strong>Unstable.</strong> {line}")));
}

/// The answer of `aic lsp` for the text under the position in `main.aic`.
fn hover(project: &Project, line: usize, character: usize) -> String {
    let uri = |path: &Path| format!("file://{}", path.display());
    let file = project.path("main.aic");
    let messages = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
               "params": {"rootUri": uri(project.folder.path()), "capabilities": {}}}),
        json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument":
               {"uri": uri(&file), "languageId": "aic", "version": 1, "text": USER}}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "textDocument/hover", "params":
               {"textDocument": {"uri": uri(&file)},
                "position": {"line": line, "character": character}}}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "shutdown"}),
        json!({"jsonrpc": "2.0", "method": "exit"}),
    ];
    let mut server = project
        .command(&["lsp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start aic lsp");
    let mut input = server.stdin.take().expect("stdin");
    for message in messages {
        let body = message.to_string();
        write!(input, "Content-Length: {}\r\n\r\n{body}", body.len()).expect("send");
    }
    drop(input);
    let output = server.wait_with_output().expect("aic lsp");
    String::from_utf8(output.stdout).expect("UTF-8")
}

#[test]
fn the_editor_shows_the_mark_at_a_use() {
    let project = Project::new();
    project.write("main.aic", USER);
    let answer = hover(&project, 5, 12);
    assert!(
        answer.contains("#[unstable] fn guess(n: Int) -> Int"),
        "{answer}"
    );
}
