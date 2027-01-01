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
        project.write("std/trial.liy", TRIAL);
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
        let mut command = Command::new(support::liyana());
        command
            .args(args)
            .current_dir(self.folder.path())
            .env("LIYANA_STD_ROOT", self.path("std"));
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
    project.write("std/trial.liy", &changed);
    project.stdout(&check);

    // It becomes stable.
    let stable = TRIAL.replace("#[unstable]\npub fn guess", "pub fn guess");
    project.write("std/trial.liy", &stable);
    project.stdout(&check);

    let marked = TRIAL.replace("pub fn start", "#[unstable]\npub fn start");
    project.write("std/trial.liy", &marked);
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
    project.write("main.liy", USER);
    project.stdout(&["doc", "main.liy", "--output", "docs"]);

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

/// The answer of `liyana lsp` for the text under the position in `main.liy`.
fn hover(project: &Project, line: usize, character: usize) -> String {
    let uri = |path: &Path| format!("file://{}", path.display());
    let file = project.path("main.liy");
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
        .expect("start liyana lsp");
    let mut input = server.stdin.take().expect("stdin");
    for message in messages {
        let body = message.to_string();
        write!(input, "Content-Length: {}\r\n\r\n{body}", body.len()).expect("send");
    }
    drop(input);
    let output = server.wait_with_output().expect("liyana lsp");
    String::from_utf8(output.stdout).expect("UTF-8")
}

#[test]
fn the_editor_shows_the_mark_at_a_use() {
    let project = Project::new();
    project.write("main.liy", USER);
    let answer = hover(&project, 5, 12);
    assert!(
        answer.contains("#[unstable] fn guess(n: Int) -> Int"),
        "{answer}"
    );
}

/// Each way to name an unstable part, and names that only look like one.
const USES: &str = r#"module app.main;

import std.trial;

struct Own { steps: Int }

impl Own {
    fn turns(self) -> Int { 1 }
}

impl trial.Named[Own] {
    fn id(self) -> Int { 1 }
    fn alias(self) -> Int { 5 }
}

fn mood() -> Int {
    let good = Good;
    match good { Good => 1, Mood::Bad => trial.MOST }
}

fn limit() -> Steps {
    let guess = 3;
    let own = Own { steps: guess };
    own.turns() + own.id()
}

fn main() -> Int {
    let way = trial.Way { steps: trial.start() };
    let _ = f"{trial.guess(1)}";
    let plan = trial.Plan { steps: 0 };
    way.turns() + way.length() + plan.length() + LEAST - LEAST + rank(1)
}

fn rank(n: Int) -> Int {
    match n { MOST => 1, 0..trial.MOST => 2, _ => 3 }
}
"#;

const ALL: &str = r#""std.trial.guess", "std.trial.Plan", "std.trial.Way.turns", "std.trial.Mood",
    "std.trial.Named.alias", "std.trial.MOST", "std.trial.Steps""#;

/// The code, the file, the line and the message of each error and warning of `liyana check`,
/// without the warning that this `std` is not the one of the compiler.
fn check(project: &Project, input: &str) -> Vec<String> {
    let output = project.run(&["check", input, "--json"]);
    let found: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {output:#?}"));
    let found = found.as_array().expect("a list");
    let has_error = found.iter().any(|it| it["severity"] == "error");
    assert_eq!(output.status.success(), !has_error, "{found:?}");
    let found = found.iter().filter(|it| it["code"] != "E2127");
    found
        .map(|it| {
            let span = &it["spans"][0];
            let file = Path::new(span["file"].as_str().expect("file"));
            let file = file.file_name().expect("name").to_string_lossy();
            let text = |key: &str| it[key].as_str().expect("text").to_string();
            let line = &span["start_line"];
            format!("{} {file}:{line} {}", text("code"), text("message"))
        })
        .collect()
}

fn uses_of(found: &[String]) -> Vec<(&str, &str)> {
    let part = |it: &'_ String| -> Option<(usize, usize, usize, usize)> {
        let line = it.find(':')? + 1;
        let name = it.find('`')? + 1;
        Some((
            line,
            line + it[line..].find(' ')?,
            name,
            name + it[name..].find('`')?,
        ))
    };
    let found = found.iter().filter(|it| it.starts_with("E6010"));
    found
        .map(|it| {
            let (line, line_end, name, name_end) = part(it).expect("an error with a name");
            (&it[line..line_end], &it[name..name_end])
        })
        .collect()
}

#[test]
fn a_package_names_the_unstable_parts_that_it_uses() {
    let project = Project::new();
    project.write("src/main.liy", USES);
    let manifest = |lines: &str| {
        let text = format!("[package]\nname = \"app\"\n{lines}");
        project.write("liyana.toml", &text);
    };

    // Before version 1.0 of `liyana`, the rule holds for a package with the key `language`.
    manifest("");
    assert_eq!(check(&project, "."), [""; 0]);
    manifest("language = 1\n");
    let found = check(&project, ".");
    assert_eq!(
        uses_of(&found),
        [
            ("13", "std.trial.Named.alias"),
            ("17", "std.trial.Mood"),
            ("18", "std.trial.Mood"),
            ("18", "std.trial.Mood"),
            ("18", "std.trial.Mood"),
            ("18", "std.trial.MOST"),
            ("21", "std.trial.Steps"),
            ("29", "std.trial.guess"),
            ("30", "std.trial.Plan"),
            ("31", "std.trial.Way.turns"),
            ("31", "std.trial.Plan"),
            ("35", "std.trial.MOST"),
            ("35", "std.trial.MOST"),
        ],
        "{found:#?}"
    );
    assert_eq!(
        found[0],
        "E6010 main.liy:13 `std.trial.Named.alias` is unstable: it can change or go away in \
         each version"
    );

    // The help has the whole line, with the names that are there.
    manifest("language = 1\nunstable = [\"std.trial.Mood\"]\n");
    let output = project.run(&["check", "."]);
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    let line = "`unstable = [\"std.trial.Mood\", \"std.trial.guess\"]` in `[package]`";
    assert!(text.contains(line), "{text}");
    // `liyana build` and `liyana run` refuse the program too.
    assert_eq!(project.run(&["run", "."]).status.code(), Some(1));

    manifest(&format!("language = 1\nunstable = [\n    {ALL},\n]\n"));
    assert_eq!(check(&project, "."), [""; 0]);
    manifest("language = 1\nunstable = [\"std.trial\"]\n");
    assert_eq!(check(&project, "."), [""; 0]);
}

#[test]
fn a_name_that_is_not_unstable_does_nothing() {
    let project = Project::new();
    let main = "module app.main;\n\nfn main() -> Int { 0 }\n";
    project.write("src/main.liy", main);
    let lines = "language = 1\nunstable = [\n  \"std.trial.guess\",\n  \"std.trial.start\",\n  \
                 \"std.trial.gues\",\n  \"std.old\",\n  \"app.main\",\n  \"std.trial\",\n]\n";
    project.write(
        "liyana.toml",
        &format!("[package]\nname = \"app\"\n{lines}"),
    );
    let expected = |import: &str| {
        project.write(
            "src/main.liy",
            &main.replace("\nfn", &format!("{import}\nfn")),
        );
        check(&project, ".")
    };
    let names = [
        "6 `std.trial.start`",
        "7 `std.trial.gues`",
        "8 `std.old`",
        "9 `app.main`",
    ];
    let names = names.map(|name| {
        format!("E2137 liyana.toml:{name} is no unstable part of `std`: this name does nothing")
    });
    // It does not matter whether the program loads the module.
    assert_eq!(expected(""), names);
    assert_eq!(expected("import std.trial;\n"), names);
}

#[test]
fn each_package_has_a_list_of_its_own() {
    let project = Project::new();
    let manifest = |package: &str, lines: &str| {
        let file = format!("{package}/liyana.toml");
        project.write(&file, &format!("[package]\nname = \"{package}\"\n{lines}"));
    };
    let source = |package: &str, file: &str, import: &str, function: &str| {
        let module = format!("module {package}.{file};\nimport std.trial;\n{import}");
        let file = format!("{package}/src/{file}.liy");
        project.write(&file, &format!("{module}{function}"));
    };
    source(
        "tools",
        "twice",
        "",
        "pub fn twice(n: Int) -> Int { trial.guess(n) * 2 }\n",
    );
    source(
        "app",
        "main",
        "import tools.twice;\n",
        "fn main() -> Int { twice.twice(1) - trial.guess(3) }\n",
    );
    let uses_tools = "\n[dependencies]\ntools = \"../tools\"\n";
    let allows = "language = 1\nunstable = [\"std.trial.guess\"]\n";

    manifest("tools", allows);
    manifest("app", &format!("{allows}{uses_tools}"));
    assert_eq!(check(&project, "app"), [""; 0]);
    // The list of the package does not count for its user, and not the other way.
    manifest("app", &format!("language = 1\n{uses_tools}"));
    let found = check(&project, "app");
    assert_eq!((found.len(), &found[0][..16]), (1, "E6010 main.liy:4"));
    manifest("app", &format!("{allows}{uses_tools}"));
    manifest("tools", "language = 1\n");
    let found = check(&project, "app");
    assert_eq!((found.len(), &found[0][..17]), (1, "E6010 twice.liy:3"));

    // A package in the language of a newer `liyana` is one clear error.
    manifest("tools", "language = 2\n");
    let found = check(&project, "app");
    let version = env!("CARGO_PKG_VERSION");
    let expected = format!(
        "E2135 liyana.toml:3 the package `tools` is written in language 2, and this `liyana` {version} \
         knows only the languages up to 1"
    );
    assert_eq!(found, [expected]);
}
