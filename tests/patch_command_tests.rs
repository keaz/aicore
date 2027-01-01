//! `liyana patch` and the other commands of a project agree with each other (#632).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

struct Project(TempDir);

const MANIFEST: &str = "[package]\nname = \"demo\"\nmain = \"src/main.liy\"\n";
const STRICT: &str =
    "[package]\nname = \"demo\"\nmain = \"src/main.liy\"\n\n[checks]\npanic = \"deny\"\n";
const MAIN: &str = "module demo.main;\n\nfn main() -> Int {\n    0\n}\n";

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let project = Self(tempdir().expect("tempdir"));
        for (name, text) in files {
            project.write(name, text);
        }
        project
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.root().join(name);
        fs::create_dir_all(path.parent().expect("a folder")).expect("create folder");
        fs::write(path, text).expect("write file");
    }

    fn aic(&self, args: &[&str]) -> Output {
        let mut command = Command::new(support::liyana());
        command.args(args).current_dir(self.root());
        command.output().expect("run aic")
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.aic(args);
        serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)))
    }

    /// The document is not a file of the project.
    fn patch(&self, mode: &str, operations: &Value) -> Value {
        let folder = tempdir().expect("tempdir");
        let path = folder.path().join("patch.json");
        let document = json!({ "operations": operations });
        fs::write(&path, document.to_string()).expect("write patch");
        let path = path.to_string_lossy();
        self.json(&["patch", mode, &path, "--project", ".", "--json"])
    }

    fn files(&self) -> BTreeMap<PathBuf, String> {
        let mut found = BTreeMap::new();
        let mut folders = vec![self.root().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).expect("read folder") {
                let path = entry.expect("an entry").path();
                match path.is_dir() {
                    true => folders.push(path),
                    false => {
                        let text = fs::read_to_string(&path).expect("read file");
                        found.insert(path, text);
                    }
                }
            }
        }
        found
    }

    /// The code, the message and the place of each error of `liyana check .`.
    fn errors(&self) -> Vec<(String, String)> {
        let found = self.json(&["check", ".", "--json"]);
        let found = found.as_array().expect("an array").iter();
        let found = found.filter(|it| it["severity"] == "error");
        let found = found.map(|it| {
            let text = |value: &Value| value.as_str().expect("a text").to_string();
            let at = &it["spans"][0];
            let message = format!("{}: {}", text(&it["code"]), text(&it["message"]));
            let place = format!("{}:{}", at["start_line"], at["start_column"]);
            (message, place)
        });
        found.collect()
    }

    /// Both modes refuse the operations because of the errors that `liyana check` has for the
    /// same text, and change no file. Gives the codes and the message.
    fn assert_same_errors(&self, operations: Value) -> (Vec<String>, String) {
        let before = self.files();
        let mut message = String::new();
        for mode in ["--preview", "--apply"] {
            let response = self.patch(mode, &operations);
            assert_eq!(response["ok"], false, "{response:#}");
            let conflicts = response["conflicts"].as_array().expect("conflicts");
            assert_eq!(conflicts.len(), 1, "{response:#}");
            assert_eq!(conflicts[0]["kind"], "validate_semantics");
            message = conflicts[0]["message"].as_str().expect("text").to_string();
            assert_eq!(self.files(), before);
        }

        // The same text without the check of the patch.
        for operation in operations.as_array().expect("operations") {
            let file = operation["target_file"].as_str().expect("a file");
            let source = operation["source"].as_str().expect("a source");
            let old = fs::read_to_string(self.root().join(file)).expect("read file");
            self.write(file, &format!("{old}\n{source}\n"));
        }
        let errors = self.errors();
        assert!(!errors.is_empty(), "{message}");
        for (error, place) in &errors {
            assert!(message.contains(error.as_str()), "{error}\n{message}");
            assert!(
                message.contains(&format!(":{place})")),
                "{place}\n{message}"
            );
        }
        let codes = errors.iter().map(|(error, _)| error[..5].to_string());
        (codes.collect(), message)
    }
}

fn item(file: &str, source: &str) -> Value {
    json!({ "kind": "add_item", "target_file": file, "source": source })
}

#[test]
fn a_patch_has_the_errors_of_functions_that_fail_when_they_run() {
    let cases = [
        (
            "E4027",
            "fn half(k: Float64) -> Float64 requires k >= 0.0 ensures result >= 1.0 {\n    k\n}",
        ),
        (
            "E4026",
            "fn wrong() -> Int {\n    let zero = 0;\n    10 / zero\n}",
        ),
        (
            "E4028",
            "fn over(k: Int) -> Int {\n    let zero = k - k;\n    10 / zero\n}",
        ),
    ];
    for (code, source) in cases {
        let project = Project::new(&[("liyana.toml", MANIFEST), ("src/main.liy", MAIN)]);
        let (codes, _) = project.assert_same_errors(json!([item("src/main.liy", source)]));
        assert_eq!(codes, [code], "{source}");
    }
}

#[test]
fn a_patch_has_the_open_places_of_a_strict_package() {
    let sum = "fn sum(a: Int, b: Int) -> Int {\n    a + b\n}";
    let project = Project::new(&[("liyana.toml", STRICT), ("src/main.liy", MAIN)]);
    let (codes, _) = project.assert_same_errors(json!([item("src/main.liy", sum)]));
    assert_eq!(codes, ["E4021"]);

    let project = Project::new(&[("liyana.toml", MANIFEST), ("src/main.liy", MAIN)]);
    let response = project.patch("--apply", &json!([item("src/main.liy", sum)]));
    assert_eq!(response["ok"], true, "{response:#}");
    assert_eq!(project.errors(), []);
}

/// `liyana check .` checks each file under `src`, also when `main` does not use it.
#[test]
fn a_patch_has_the_errors_of_files_that_the_main_program_does_not_use() {
    let lib = "module demo.lib;\n\npub fn one() -> Int {\n    1\n}\n";
    let user = "module demo.user;\nimport demo.lib;\n\npub fn two() -> Int {\n    one() + 1\n}\n";
    let files = [
        ("liyana.toml", MANIFEST),
        ("src/main.liy", MAIN),
        ("src/lib.liy", lib),
        ("src/user.liy", user),
    ];
    let project = Project::new(&files);
    let change = |body: &str| {
        json!([{
            "kind": "replace_function_body",
            "target_file": "src/lib.liy",
            "target_function": "one",
            "new_body": body
        }])
    };
    assert_eq!(project.patch("--apply", &change("2"))["ok"], true);

    // The new function is right in its own file, and breaks the import of the other one.
    let other = "module demo.other;\nimport demo.lib;\n\npub fn two() -> Int {\n    2\n}\n";
    project.write("src/other.liy", other);
    project.write(
        "src/both.liy",
        "module demo.both;\nimport demo.lib;\nimport demo.other;\n\npub fn all() -> Int {\n    one() + two()\n}\n",
    );
    assert_eq!(project.errors(), []);
    let clash = item("src/lib.liy", "pub fn two() -> Int {\n    2\n}");
    let (_, message) = project.assert_same_errors(json!([clash]));
    assert!(message.contains("both.liy"), "{message}");
}

/// An old error in a file that the patch does not change stops no patch of another file.
#[test]
fn an_old_error_counts_only_in_the_programs_of_the_patch() {
    let broken = "module demo.old;\n\npub fn old() -> Int {\n    true\n}\n";
    let lib = "module demo.lib;\n\npub fn one() -> Int {\n    1\n}\n";
    let files = [
        ("liyana.toml", MANIFEST),
        ("src/main.liy", MAIN),
        ("src/lib.liy", lib),
        ("src/old.liy", broken),
    ];
    let project = Project::new(&files);
    let two = item("src/lib.liy", "pub fn two() -> Int {\n    2\n}");
    assert_eq!(project.patch("--apply", &json!([two]))["ok"], true);

    let three = item("src/old.liy", "pub fn three() -> Int {\n    3\n}");
    let response = project.patch("--apply", &json!([three]));
    let message = response["conflicts"][0]["message"].as_str().expect("text");
    assert!(message.contains("without the patch too"), "{message}");

    let wrong = item("src/lib.liy", "pub fn four() -> Int {\n    false\n}");
    let response = project.patch("--apply", &json!([wrong]));
    let message = response["conflicts"][0]["message"].as_str().expect("text");
    assert!(message.contains("lib.liy"), "{message}");
    assert!(!message.contains("without the patch too"), "{message}");
}

#[test]
fn a_patch_checks_the_members_of_a_workspace_and_a_library() {
    let manifest = |name: &str| format!("[package]\nname = \"{name}\"\nmain = \"src/main.liy\"\n");
    let app = "module app.main;\nimport app.lib;\n\nfn main() -> Int {\n    one()\n}\n";
    let lib = "module app.lib;\n\npub fn one() -> Int {\n    1\n}\n";
    let files = [
        (
            "liyana.workspace.toml",
            "[workspace]\nmembers = [\"app\"]\n",
        ),
        ("app/liyana.toml", &manifest("app")),
        ("app/src/main.liy", app),
        ("app/src/lib.liy", lib),
    ];
    let project = Project::new(&files);
    let source = "pub fn main() -> Int {\n    1\n}";
    let error = "fn half(k: Int) -> Int ensures result > k {\n    k\n}";
    let (codes, _) = project.assert_same_errors(json!([item("app/src/lib.liy", error)]));
    assert_eq!(codes, ["E4027"]);

    // A package without a main file.
    let library = Project::new(&[("liyana.toml", MANIFEST), ("src/lib.liy", lib)]);
    library.write("src/lib.liy", &lib.replace("app.lib", "demo.lib"));
    assert_eq!(library.errors(), []);
    let two = source.replace("main", "two");
    let response = library.patch("--apply", &json!([item("src/lib.liy", &two)]));
    assert_eq!(response["ok"], true, "{response:#}");
    let (codes, _) = library.assert_same_errors(json!([item("src/lib.liy", error)]));
    assert_eq!(codes, ["E4027"]);
}

const SPEC: &str = "spec fn half(x: Float64) -> Float64 {\n    ensures result >= 0.0\n}\n";
const HALF: &str = "module demo.main;\n\npub(crate) fn half(x: Float64) -> Float64 {\n    x * x\n}\n\nfn main() -> Int {\n    if half(2.0) > 1.0 {\n        0\n    } else {\n        1\n    }\n}\n";

const HALF_TEST: &str = "module demo.half_test;\nimport demo.main;\nimport std.testing;\n\n#[test]\nfn a_square() -> () effects { panic } {\n    assert(half(3.0) > 8.0)\n}\n";

fn git(folder: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    command.args(["-c", "user.name=test", "-c", "user.email=test@example.com"]);
    let output = command.args(args).current_dir(folder).output();
    let output = output.expect("run git");
    assert!(output.status.success(), "{output:?}");
}

/// Each command that reads all files of a project says the same with a spec file in it as
/// without one, in `specs` and below `src`.
#[test]
fn a_spec_file_changes_nothing_for_the_commands_of_a_project() {
    let commands: [&[&str]; 14] = [
        &["check", ".", "--json"],
        &["check", ".", "--warn-unused"],
        &["check", ".", "--trust"],
        &["coverage", "."],
        &["context", "--for", "function", "half", "--project", "."],
        &["query", "--kind", "function", "--project", ".", "--json"],
        &["symbols", "--project", ".", "--json"],
        &["impact", "half", "."],
        &["fmt", ".", "--check"],
        &["suggest-contracts", "."],
        &["diag", ".", "--json"],
        &["doc", ".", "--output", "target/docs"],
        &["test", "."],
        &["review", "--base", "HEAD", "--json"],
    ];
    let folder = |has_spec: bool| {
        let project = Project::new(&[
            ("liyana.toml", MANIFEST),
            ("src/main.liy", HALF),
            ("tests/half_test.liy", HALF_TEST),
            (".gitignore", "target\n.liyana*\n"),
        ]);
        // The review compares the same files in both, and one of them is a spec.
        if has_spec {
            project.write("specs/half.liy", SPEC);
            project.write("src/other_half.liy", SPEC);
        }
        git(project.root(), &["init", "-q"]);
        git(project.root(), &["add", "-A"]);
        git(project.root(), &["commit", "-q", "-m", "base"]);
        if has_spec {
            project.write("specs/half.liy", &SPEC.replace(">=", ">"));
        }
        project
    };
    let (plain, with_spec) = (folder(false), folder(true));
    for args in commands {
        let [expected, found] = [&plain, &with_spec].map(|project| {
            let output = project.aic(args);
            let root = project.root().canonicalize().expect("a folder");
            let texts = [&output.stdout, &output.stderr];
            let texts = texts.map(|text| {
                let text = String::from_utf8_lossy(text);
                text.replace(&*root.to_string_lossy(), "")
                    .replace(&*project.root().to_string_lossy(), "")
            });
            (output.status.code(), texts)
        });
        assert_eq!(expected.0, found.0, "{args:?}\n{}", found.1.concat());
        for text in &found.1 {
            assert!(!text.contains("E1003"), "{args:?}\n{text}");
        }
        // The review counts the files, names the changed spec, and has the commit.
        if args[0] == "review" {
            assert_eq!(expected.0, Some(0));
            assert!(found.1[0].contains("\"verdict\": \"pass\""), "{found:?}");
        } else {
            assert_eq!(expected.1, found.1, "{args:?}");
        }
    }
}

/// Such a file is neither a program nor a spec file, and the user has to know it.
#[test]
fn a_spec_next_to_code_stays_an_error_for_a_project() {
    let both = format!("module demo.other;\n\n{SPEC}\nfn other() -> Int {{\n    1\n}}\n");
    let files = [
        ("liyana.toml", MANIFEST),
        ("src/main.liy", HALF),
        ("src/other.liy", &*both),
    ];
    let project = Project::new(&files);
    let commands: [&[&str]; 5] = [
        &["check", "."],
        &["coverage", "."],
        &["query", "--kind", "function", "--project", "."],
        &["fmt", ".", "--check"],
        &["impact", "half", "."],
    ];
    for args in commands {
        let output = project.aic(args);
        let text = [output.stdout, output.stderr].concat();
        let text = String::from_utf8_lossy(&text);
        assert!(text.contains("other.liy"), "{args:?}\n{text}");
    }
}

fn create(file: &str, content: &str) -> Value {
    json!({ "kind": "create_file", "target_file": file, "content": content })
}

#[test]
fn a_patch_creates_a_spec_file_that_synthesize_reads() {
    let project = Project::new(&[("liyana.toml", MANIFEST), ("src/main.liy", HALF)]);
    // The type comes with the same document, after the spec.
    let older = "spec fn older(user: User) -> User {\n    requires user.age >= 0\n    ensures result.age > user.age\n}\n";
    let operations = json!([
        create("specs/half.liy", SPEC),
        create("specs/older.liy", older),
        item("src/main.liy", "struct User {\n    age: Int,\n}"),
    ]);
    let preview = project.patch("--preview", &operations);
    assert_eq!(preview["ok"], true, "{preview:#}");
    assert!(!project.root().join("specs").exists());
    let applied = project.patch("--apply", &operations);
    assert_eq!(applied["ok"], true, "{applied:#}");
    let text = fs::read_to_string(project.root().join("specs/half.liy"));
    assert_eq!(text.expect("a spec"), SPEC);
    assert!(project.errors().is_empty());

    for (name, form) in [("half", "imports-project"), ("older", "self-contained")] {
        let args = ["synthesize", "--from", "spec", name, "--project", "."];
        let found = project.json(&[&args[..], &["--json"]].concat());
        assert_eq!(found["artifacts"][1]["form"], form, "{found:#}");
    }

    // With a spec file in the project, the next patch still finds its symbols.
    let body = json!([{
        "kind": "replace_function_body", "target_function": "half", "new_body": "x * x + 1.0"
    }]);
    let response = project.patch("--apply", &body);
    assert_eq!(response["ok"], true, "{response:#}");
}

#[test]
fn a_patch_with_a_spec_that_synthesize_refuses_names_the_place() {
    let cases = [
        // The parts of a declaration.
        (
            "spec fn f(x: Int) -> Int\n",
            "unterminated spec header",
            "1:1",
        ),
        (
            "spec fn f(x: Int) -> Int {\n    ensures result > 0\n",
            "unterminated spec body",
            "1:26",
        ),
        (
            "spec fn f(x: Int) -> Int {\n    promises result > 0\n}\n",
            "unsupported spec clause",
            "2:5",
        ),
        (
            "spec fn f(x: Int) -> Int {\n    ensures result >\n}\n",
            "E10",
            "2:",
        ),
        (
            "spec fn f(x: Int -> Int {\n}\n",
            "unterminated spec header",
            "1:1",
        ),
        // What the project says about it.
        (
            "// A comment.\nspec fn f(x: Absent) -> Int {\n}\n",
            "unknown type `Absent` in parameter `x`",
            "2:14",
        ),
        (
            "spec fn f() -> Int {\n}\nspec fn f() -> Int {\n}\n",
            "multiple `spec fn f` definitions found",
            "3:6",
        ),
        (SPEC, "multiple `spec fn half` definitions found", "1:6"),
    ];
    let project = Project::new(&[
        ("liyana.toml", MANIFEST),
        ("src/main.liy", HALF),
        ("specs/half.liy", SPEC),
    ]);
    let before = project.files();
    for (spec, text, place) in cases {
        for mode in ["--preview", "--apply"] {
            let operations = json!([
                item("src/main.liy", "fn one() -> Int {\n    1\n}"),
                create("specs/new.liy", spec),
            ]);
            let response = project.patch(mode, &operations);
            assert_eq!(response["ok"], false, "{spec}\n{response:#}");
            let conflict = &response["conflicts"][0];
            assert_eq!(conflict["operation_index"], 1, "{response:#}");
            let message = conflict["message"].as_str().expect("a text");
            assert!(message.contains(text), "{message}");
            assert!(message.contains(&format!("new.liy:{place}")), "{message}");
            assert_eq!(project.files(), before);
        }
    }

    let code = format!("{SPEC}\nfn one() -> Int {{\n    1\n}}\n");
    let response = project.patch("--apply", &json!([create("specs/new.liy", &code)]));
    let conflict = &response["conflicts"][0];
    assert_eq!(conflict["kind"], "validate", "{response:#}");
    let message = conflict["message"].as_str().expect("a text");
    assert!(message.starts_with("E1003"), "{message}");
    assert_eq!(project.files(), before);
}

/// The project of `examples/e7/patch_signatures` (#634).
#[test]
fn a_new_parameter_changes_all_callers_or_nothing() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/e7/patch_signatures");
    let project = Project::new(&[]);
    for name in [
        "liyana.toml",
        "src/main.liy",
        "src/demo/parity.liy",
        "tests/parity_test.liy",
    ] {
        let text = fs::read_to_string(folder.join(name)).expect("read example");
        project.write(name, &text);
    }
    let operations = |name: &str| {
        let text = fs::read_to_string(folder.join("patches").join(name)).expect("read patch");
        let document: Value = serde_json::from_str(&text).expect("a document");
        document["operations"].clone()
    };
    let before = project.files();
    let refused = |operations: &Value| {
        let response = project.patch("--apply", operations);
        assert_eq!(response["ok"], false, "{response:#}");
        assert_eq!(project.files(), before);
        let message = response["conflicts"][0]["message"].as_str();
        message.expect("text").to_string()
    };
    assert!(refused(&operations("used_item_patch.json")).contains("STEP"));
    let message = refused(&operations("forgotten_test_patch.json"));
    assert!(message.contains("tests/parity_test.liy:5:"), "{message}");

    // Without any one of its operations, the document changes nothing.
    let all = operations("add_parameter_patch.json");
    let all = all.as_array().expect("operations");
    for (left_out, operation) in all.iter().enumerate() {
        // These do not need each other.
        let is_free = operation["kind"] == "remove_item"
            || operation["symbol"] == "Counter"
            || operation["target_function"] == "main";
        if !is_free {
            let mut part = all.clone();
            part.remove(left_out);
            refused(&Value::from(part));
        }
    }
    let preview = project.patch("--preview", &Value::from(all.clone()));
    assert_eq!(preview["ok"], true, "{preview:#}");
    assert_eq!(project.files(), before);
    let response = project.patch("--apply", &Value::from(all.clone()));
    assert_eq!(response["ok"], true, "{response:#}");
    assert_eq!(response["previews"], preview["previews"]);
    assert!(project.aic(&["fmt", "--check", "."]).status.success());
    assert_eq!(project.errors(), []);
    let run = project.aic(&["run", "."]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "1\n0\n");
    assert!(project.aic(&["test", "."]).status.success());
}
