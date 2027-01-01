//! The tools that search for sources or write them: each one finds `.liy` and `.aic` files.
//! `docs/compatibility-migration-policy.md` has the rules.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

const WORKSPACE: &str = "[workspace]\nmembers = [\"app\", \"shop\"]\n";
const APP: &str = "[package]\nname = \"app\"\n\n[dependencies]\nshop = { path = \"../shop\" }\n";
const SHOP: &str = "[package]\nname = \"shop\"\n";
/// Not in the form of `liyana fmt`, as each file here.
const MAIN: &str = "module app.main;\nimport app.text;\nimport shop.math;\n\
                    /// Starts the program.\nfn main() -> Int { math.twice(text.one()) }\n";
const TEXT: &str = "module app.text;\n/// The first number.\npub fn one() -> Int { 1 }\n";
const TEXT_TEST: &str = "module app.text_test;\nimport app.text;\n#[test]\n\
                         fn it_is_one() -> () { assert_eq(text.one(), 1); }\n";
const SEVEN: &str = "// expect: 7\nimport std.io;\n\
                     fn main() -> Int effects { io } capabilities { io } { print_int(7); 0 }\n";
const MATH: &str = "module shop.math;\n/// Two times the number.\n\
                    pub fn twice(x: Int) -> Int requires x >= 0 && x < 1000 { x + x }\n\
                    pub fn half(x: Int) -> Int { x / 2 }\n";
const MATH_TEST: &str = "module shop.math_test;\nimport shop.math;\n#[test]\n\
                         fn it_doubles() -> () { assert_eq(math.twice(2), 4); }\n";

/// The sources of the workspace without their endings.
const SOURCES: [(&str, &str); 7] = [
    ("app/src/main", MAIN),
    ("app/src/text", TEXT),
    ("app/tests/run-pass/seven", SEVEN),
    ("app/tests/text_test", TEXT_TEST),
    (
        "shop/src/main",
        "module shop.main;\nfn main() -> Int { 0 }\n",
    ),
    ("shop/src/math", MATH),
    ("shop/tests/math_test", MATH_TEST),
];

struct Workspace {
    folder: TempDir,
    /// The paths of the sources, in the order of [`SOURCES`].
    sources: Vec<String>,
}

impl Workspace {
    /// Each file in `old` ends in `.aic`, and the others in `.liy`.
    fn new(old: &[&str]) -> Self {
        let folder = tempdir().expect("tempdir");
        let named = |(stem, _): &(&str, &str)| match old.contains(stem) {
            true => format!("{stem}.aic"),
            false => format!("{stem}.liy"),
        };
        let sources = SOURCES.iter().map(named).collect::<Vec<_>>();
        let workspace = Self { folder, sources };
        workspace.write("liyana.workspace.toml", WORKSPACE);
        workspace.write("app/liyana.toml", APP);
        workspace.write("shop/liyana.toml", SHOP);
        for (name, (_, text)) in workspace.sources.iter().zip(SOURCES) {
            workspace.write(name, text);
        }
        workspace
    }

    fn path(&self) -> &Path {
        self.folder.path()
    }

    fn write(&self, name: &str, text: &str) {
        let file = self.path().join(name);
        fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        fs::write(file, text).expect("write");
    }

    /// The path of the source `stem`, with its ending.
    fn file(&self, stem: &str) -> &str {
        let place = SOURCES.iter().position(|(name, _)| *name == stem);
        &self.sources[place.expect("a source of the workspace")]
    }

    fn run(&self, arguments: &[&str]) -> Output {
        let mut command = Command::new(support::liyana());
        let command = command.args(arguments).current_dir(self.path());
        command.output().expect("run liyana")
    }

    /// What the command prints. It has to end without an error.
    fn text(&self, arguments: &[&str]) -> String {
        let output = self.run(arguments);
        let all = [&output.stdout[..], &output.stderr[..]].concat();
        let text = String::from_utf8(all).expect("UTF-8");
        assert!(output.status.success(), "{arguments:?}: {text}");
        text
    }

    fn json(&self, arguments: &[&str]) -> Value {
        let output = self.run(arguments);
        let found = serde_json::from_slice(&output.stdout);
        found.unwrap_or_else(|error| panic!("{arguments:?}: {error}: {output:?}"))
    }
}

/// The values of `key` in the list, as texts.
fn texts<'v>(list: &'v Value, key: &str) -> Vec<&'v str> {
    let list = list.as_array().expect("a list").iter();
    list.map(|it| it[key].as_str().expect("a text")).collect()
}

/// A workspace with each ending, and one with both.
fn workspaces() -> [Workspace; 3] {
    let all = SOURCES.map(|(stem, _)| stem);
    let mixed = ["app/src/text", "app/tests/text_test", "shop/src/main"];
    [
        Workspace::new(&[]),
        Workspace::new(&all),
        Workspace::new(&mixed),
    ]
}

#[test]
fn the_formatter_changes_each_source_once() {
    for workspace in workspaces() {
        let output = workspace.run(&["fmt", "--check", "."]);
        let errors = String::from_utf8(output.stderr).expect("UTF-8");
        let files = workspace.sources.iter();
        let expected = files.map(|file| format!("format check failed: ./{file}\n"));
        assert_eq!(errors, expected.collect::<String>());

        // One file, and then the others.
        let main = workspace.file("app/src/main");
        assert_eq!(workspace.text(&["fmt", main]), "");
        let output = workspace.run(&["fmt", "--check", "app/src"]);
        let errors = String::from_utf8(output.stderr).expect("UTF-8");
        let text = workspace.file("app/src/text");
        assert_eq!(errors, format!("format check failed: {text}\n"));
        assert_eq!(workspace.text(&["fmt", "."]), "");
        assert_eq!(workspace.text(&["fmt", "--check", "."]), "");
    }
}

#[test]
fn each_test_runs_once() {
    for workspace in workspaces() {
        let fixture = workspace.file("app/tests/run-pass/seven");
        let text = workspace.file("app/tests/text_test");
        let math = workspace.file("shop/tests/math_test");
        let test = |input: &str| {
            let report = workspace.json(&["test", input, "--json"]);
            assert_eq!(report["failed"], 0, "{report:#}");
            assert_eq!(report["total"], report["passed"], "{report:#}");
            let files = texts(&report["cases"], "file").into_iter();
            let mut files = files
                .map(|it| it.trim_start_matches("./").to_string())
                .collect::<Vec<_>>();
            files.sort();
            files
        };
        let text_case = format!("{text}::it_is_one");
        let math_case = format!("{math}::it_doubles");
        assert_eq!(test("."), [fixture, &text_case, &math_case]);
        assert_eq!(test("app"), [fixture, &text_case]);
        assert_eq!(test(math), [math_case]);
        assert_eq!(test(fixture), [fixture]);
    }
}

/// Two files with one name and different endings: one of them is out of date. No command uses
/// both, or leaves one out without a message.
#[test]
fn a_test_with_both_endings_does_not_run() {
    let workspace = Workspace::new(&[]);
    workspace.write("app/tests/text_test.aic", TEXT_TEST);
    workspace.write("app/tests/run-pass/seven.aic", SEVEN);
    let output = workspace.run(&["test", "app", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).expect("a report");
    assert_eq!(report["passed"], 0, "{report:#}");
    assert_eq!(report["failed"], 4, "{report:#}");
    for details in texts(&report["cases"], "details") {
        assert!(details.contains("one file with two endings"), "{details}");
    }
}

#[test]
fn coverage_counts_each_source_once() {
    for workspace in workspaces() {
        let sources = [
            "app/src/main",
            "app/src/text",
            "shop/src/main",
            "shop/src/math",
        ];
        let sources = sources.map(|stem| workspace.file(stem));
        let report = workspace.json(&["coverage", "."]);
        assert_eq!(texts(&report["files"], "path"), sources, "{report:#}");
        assert_eq!(report["tests"]["passed"], 3, "{report:#}");
        assert_eq!(report["summary"]["functions_total"], 5, "{report:#}");
        assert_eq!(report["summary"]["functions_covered"], 2, "{report:#}");

        let math = workspace.file("shop/src/math");
        let report = workspace.json(&["coverage", math]);
        assert_eq!(texts(&report["files"], "path"), [math], "{report:#}");
        assert_eq!(report["tests"]["passed"], 1, "{report:#}");
        assert_eq!(report["summary"]["coverage_pct"], 50.0, "{report:#}");
    }
    let output = Workspace::new(&[]).run(&["coverage", "app/liyana.toml"]);
    let errors = String::from_utf8(output.stderr).expect("UTF-8");
    assert!(
        errors.contains("no source file, which ends in `.liy`"),
        "{errors}"
    );
}

#[test]
fn the_documentation_has_the_place_of_each_function() {
    for workspace in workspaces() {
        let main = workspace.file("app/src/main");
        workspace.text(&["doc", main, "--output", "pages", "--format", "json"]);
        let pages = fs::read_to_string(workspace.path().join("pages/api.json"));
        let pages: Value = serde_json::from_str(&pages.expect("api.json")).expect("JSON");
        let modules = pages["modules"].as_array().expect("modules").iter();
        let items = modules.flat_map(|module| module["items"].as_array().expect("items"));
        let mut found = items
            .filter_map(|item| {
                let path = item["source_path"].as_str()?;
                let name = item["name"].as_str()?;
                path.starts_with("app/").then_some((name, path))
            })
            .collect::<Vec<_>>();
        found.sort();
        let text = workspace.file("app/src/text");
        assert_eq!(found, [("main", main), ("one", text)], "{pages:#}");
    }
}

#[test]
fn a_migration_reads_each_source() {
    for workspace in workspaces() {
        for name in &workspace.sources {
            workspace.write(name, "fn f() -> Int { let x = null; 0 }\n");
        }
        let report = workspace.json(&["migrate", ".", "--dry-run", "--json"]);
        let found = texts(&report["files"], "path");
        assert_eq!(found, workspace.sources, "{report:#}");
        let math = workspace.file("shop/src/math");
        let report = workspace.json(&["migrate", math, "--dry-run", "--json"]);
        assert_eq!(report["files"].as_array().expect("files").len(), 1);
    }
}

#[test]
fn a_semantic_diff_compares_files_with_different_endings() {
    let workspace = Workspace::new(&[]);
    workspace.write("old.aic", MATH);
    workspace.write("new.liy", MATH);
    let same = workspace.json(&["diff", "--semantic", "old.aic", "new.liy"]);
    assert_eq!(same["changes"], json!([]), "{same:#}");
    workspace.write(
        "new.liy",
        &MATH.replace("half(x: Int)", "half(y: Int, x: Int)"),
    );
    let other = workspace.json(&["diff", "--semantic", "old.aic", "new.liy"]);
    assert_eq!(texts(&other["changes"], "function"), ["half"], "{other:#}");
}

/// A new file has the ending of the file that it is for.
#[test]
fn generated_tests_run_with_the_others() {
    for workspace in workspaces() {
        let math = Path::new(workspace.file("shop/src/math"));
        let ending = math.extension().and_then(|it| it.to_str()).expect("ending");
        let generate = [
            "testgen",
            "--strategy",
            "boundary",
            "--for",
            "fn",
            "twice",
            "--project",
            "shop",
            "--emit-dir",
            "tests/generated",
            "--json",
        ];
        let file = format!("tests/generated/boundary_twice.{ending}");
        let report = workspace.json(&generate);
        let artifacts = &report["artifacts"];
        assert_eq!(texts(artifacts, "path_hint"), [&file], "{report:#}");
        assert_eq!(texts(artifacts, "written_path"), [&file], "{report:#}");
        let test = |input: &str| {
            let report = workspace.json(&["test", input, "--json"]);
            assert_eq!(report["failed"], 0, "{report:#}");
            report["total"].as_u64().expect("a number")
        };
        let of_file = test(&format!("shop/{file}"));
        assert!(of_file > 0);
        assert_eq!(test("shop"), of_file + 1);

        // A second run writes the same file, and none next to one with the other ending.
        workspace.json(&generate);
        assert_eq!(test("shop"), of_file + 1);
        let other = if ending == "liy" { "aic" } else { "liy" };
        let folder = workspace.path().join("shop/tests/generated");
        let moved = folder.join(format!("boundary_twice.{other}"));
        fs::rename(workspace.path().join("shop").join(&file), &moved).expect("rename");
        let output = workspace.run(&generate);
        assert_eq!(output.status.success(), false, "{output:?}");
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(
            errors.contains("both would have the same tests"),
            "{errors}"
        );
        assert_eq!(fs::read_dir(&folder).expect("folder").count(), 1);
        assert_eq!(test("shop"), of_file + 1);
    }
}

#[test]
fn a_spec_has_one_of_the_two_endings() {
    for ending in ["liy", "aic"] {
        let workspace = Workspace::new(&[]);
        workspace.write(
            &format!("shop/specs/clamp.{ending}"),
            "spec fn clamp(x: Int) -> Int {\n    requires x >= 0\n    ensures result >= 0\n}\n",
        );
        let arguments = [
            "synthesize",
            "--from",
            "spec",
            "clamp",
            "--project",
            "shop",
            "--json",
        ];
        let report = workspace.json(&arguments);
        let expected = [
            format!("src/generated/clamp.{ending}"),
            format!("tests/generated/clamp_spec_tests.{ending}"),
        ];
        assert_eq!(
            texts(&report["artifacts"], "path_hint"),
            expected,
            "{report:#}"
        );
        // The formatter leaves out a spec.
        assert_eq!(workspace.text(&["fmt", "shop/src"]), "");
        workspace.text(&["fmt", "shop"]);
    }
}

struct Daemon(Child, BufReader<std::process::ChildStdout>);

impl Daemon {
    fn new(folder: &Path) -> Self {
        let mut command = Command::new(support::liyana());
        let command = command.arg("daemon").current_dir(folder);
        let command = command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().expect("start the daemon");
        let output = BufReader::new(child.stdout.take().expect("stdout"));
        Self(child, output)
    }

    fn ask(&mut self, method: &str, input: &str) -> Value {
        self.ask_with(method, json!({ "input": input }))
    }

    fn ask_with(&mut self, method: &str, params: Value) -> Value {
        let message = json!({
            "jsonrpc": "2.0", "id": 1, "method": method, "params": params
        });
        let input = self.0.stdin.as_mut().expect("stdin");
        writeln!(input, "{message}").expect("write");
        let mut line = String::new();
        self.1.read_line(&mut line).expect("read");
        let answer: Value = serde_json::from_str(&line).expect("JSON");
        assert!(answer["error"].is_null(), "{answer:#}");
        answer["result"].clone()
    }

    /// The codes and the files of the diagnostics. The answer must be a new one, and the
    /// second one must come from the cache when there is no error.
    fn check(&mut self, input: &str) -> Vec<(String, String)> {
        let result = self.ask("check", input);
        assert_eq!(result["cache_hit"], false, "{result:#}");
        let again = self.ask("check", input);
        assert_eq!(again["diagnostics"], result["diagnostics"], "{again:#}");
        let found = result["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .iter();
        let errors = found.filter(|it| it["severity"] == "error");
        errors
            .map(|it| {
                let file = it["spans"][0]["file"].as_str().unwrap_or_default();
                let name = file.rsplit('/').next().unwrap_or_default();
                (
                    it["code"].as_str().expect("code").to_string(),
                    name.to_string(),
                )
            })
            .collect()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_daemon_sees_a_file_with_a_new_name() {
    let workspace = Workspace::new(&["app/src/main", "app/src/text"]);
    let at = |name: &str| workspace.path().join(name);
    let no_errors: [(String, String); 0] = [];
    let mut daemon = Daemon::new(workspace.path());
    assert_eq!(daemon.check("app"), no_errors);
    assert_eq!(daemon.ask("check", "app")["cache_hit"], true);

    // The same text with another name: the next answer has the new path.
    fs::rename(at("app/src/text.aic"), at("app/src/text.liy")).expect("rename");
    assert_eq!(daemon.check("app"), no_errors);
    workspace.write("app/src/text.liy", &TEXT.replace("{ 1 }", "{ true }"));
    let wrong = daemon.check("app");
    assert!(!wrong.is_empty());
    assert!(
        wrong.iter().all(|(_, file)| file == "text.liy"),
        "{wrong:?}"
    );
    workspace.write("app/src/text.liy", TEXT);
    // The daemon can have this answer from before.
    assert_eq!(daemon.ask("check", "app")["has_errors"], false);

    // The file of the program too.
    fs::rename(at("app/src/main.aic"), at("app/src/main.liy")).expect("rename");
    assert_eq!(daemon.check("app"), no_errors);
    workspace.write(
        "app/src/main.liy",
        &MAIN.replace("text.one()", "text.two()"),
    );
    let wrong = daemon.check("app");
    assert!(
        wrong.iter().any(|(_, file)| file == "main.liy"),
        "{wrong:?}"
    );
    workspace.write("app/src/main.liy", MAIN);
    assert_eq!(daemon.ask("check", "app")["has_errors"], false);

    // A module in another folder, then in both, and then in none.
    fs::create_dir(at("app/src/app")).expect("folder");
    fs::rename(at("app/src/text.liy"), at("app/src/app/text.liy")).expect("move");
    assert_eq!(daemon.check("app"), no_errors);
    workspace.write("app/src/app/text.aic", TEXT);
    let both = daemon.check("app");
    assert_eq!(both, [("E2105".to_string(), "text.aic".to_string())]);
    fs::remove_file(at("app/src/app/text.aic")).expect("remove");
    assert_eq!(daemon.ask("check", "app")["has_errors"], false);
    fs::remove_file(at("app/src/app/text.liy")).expect("remove");
    let missing = daemon.check("app");
    assert!(
        missing.iter().any(|(code, _)| code == "E2100"),
        "{missing:?}"
    );

    // A build of the program has the present text.
    workspace.write("app/src/text.liy", &TEXT.replace("{ 1 }", "{ 4 }"));
    let params = json!({ "input": "app", "output": "program" });
    let build = daemon.ask_with("build", params);
    assert_eq!(build["has_errors"], false, "{build:#}");
    let status = Command::new(at("program")).status();
    assert_eq!(status.expect("run the program").code(), Some(8));
}
