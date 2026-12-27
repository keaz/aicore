//! `aic patch` and the other commands of a project agree with each other (#632).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

struct Project(TempDir);

const MANIFEST: &str = "[package]\nname = \"demo\"\nmain = \"src/main.aic\"\n";
const STRICT: &str =
    "[package]\nname = \"demo\"\nmain = \"src/main.aic\"\n\n[checks]\npanic = \"deny\"\n";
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
        let mut command = Command::new(support::aic());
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

    /// The code, the message and the place of each error of `aic check .`.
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

    /// Both modes refuse the operations because of the errors that `aic check` has for the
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
        let project = Project::new(&[("aic.toml", MANIFEST), ("src/main.aic", MAIN)]);
        let (codes, _) = project.assert_same_errors(json!([item("src/main.aic", source)]));
        assert_eq!(codes, [code], "{source}");
    }
}

#[test]
fn a_patch_has_the_open_places_of_a_strict_package() {
    let sum = "fn sum(a: Int, b: Int) -> Int {\n    a + b\n}";
    let project = Project::new(&[("aic.toml", STRICT), ("src/main.aic", MAIN)]);
    let (codes, _) = project.assert_same_errors(json!([item("src/main.aic", sum)]));
    assert_eq!(codes, ["E4021"]);

    let project = Project::new(&[("aic.toml", MANIFEST), ("src/main.aic", MAIN)]);
    let response = project.patch("--apply", &json!([item("src/main.aic", sum)]));
    assert_eq!(response["ok"], true, "{response:#}");
    assert_eq!(project.errors(), []);
}

/// `aic check .` checks each file under `src`, also when `main` does not use it.
#[test]
fn a_patch_has_the_errors_of_files_that_the_main_program_does_not_use() {
    let lib = "module demo.lib;\n\npub fn one() -> Int {\n    1\n}\n";
    let user = "module demo.user;\nimport demo.lib;\n\npub fn two() -> Int {\n    one() + 1\n}\n";
    let files = [
        ("aic.toml", MANIFEST),
        ("src/main.aic", MAIN),
        ("src/lib.aic", lib),
        ("src/user.aic", user),
    ];
    let project = Project::new(&files);
    let change = |body: &str| {
        json!([{
            "kind": "replace_function_body",
            "target_file": "src/lib.aic",
            "target_function": "one",
            "new_body": body
        }])
    };
    assert_eq!(project.patch("--apply", &change("2"))["ok"], true);

    // The new function is right in its own file, and breaks the import of the other one.
    let other = "module demo.other;\nimport demo.lib;\n\npub fn two() -> Int {\n    2\n}\n";
    project.write("src/other.aic", other);
    project.write(
        "src/both.aic",
        "module demo.both;\nimport demo.lib;\nimport demo.other;\n\npub fn all() -> Int {\n    one() + two()\n}\n",
    );
    assert_eq!(project.errors(), []);
    let clash = item("src/lib.aic", "pub fn two() -> Int {\n    2\n}");
    let (_, message) = project.assert_same_errors(json!([clash]));
    assert!(message.contains("both.aic"), "{message}");
}

/// An old error in a file that the patch does not change stops no patch of another file.
#[test]
fn an_old_error_counts_only_in_the_programs_of_the_patch() {
    let broken = "module demo.old;\n\npub fn old() -> Int {\n    true\n}\n";
    let lib = "module demo.lib;\n\npub fn one() -> Int {\n    1\n}\n";
    let files = [
        ("aic.toml", MANIFEST),
        ("src/main.aic", MAIN),
        ("src/lib.aic", lib),
        ("src/old.aic", broken),
    ];
    let project = Project::new(&files);
    let two = item("src/lib.aic", "pub fn two() -> Int {\n    2\n}");
    assert_eq!(project.patch("--apply", &json!([two]))["ok"], true);

    let three = item("src/old.aic", "pub fn three() -> Int {\n    3\n}");
    let response = project.patch("--apply", &json!([three]));
    let message = response["conflicts"][0]["message"].as_str().expect("text");
    assert!(message.contains("without the patch too"), "{message}");

    let wrong = item("src/lib.aic", "pub fn four() -> Int {\n    false\n}");
    let response = project.patch("--apply", &json!([wrong]));
    let message = response["conflicts"][0]["message"].as_str().expect("text");
    assert!(message.contains("lib.aic"), "{message}");
    assert!(!message.contains("without the patch too"), "{message}");
}

#[test]
fn a_patch_checks_the_members_of_a_workspace_and_a_library() {
    let manifest = |name: &str| format!("[package]\nname = \"{name}\"\nmain = \"src/main.aic\"\n");
    let app = "module app.main;\nimport app.lib;\n\nfn main() -> Int {\n    one()\n}\n";
    let lib = "module app.lib;\n\npub fn one() -> Int {\n    1\n}\n";
    let files = [
        ("aic.workspace.toml", "[workspace]\nmembers = [\"app\"]\n"),
        ("app/aic.toml", &manifest("app")),
        ("app/src/main.aic", app),
        ("app/src/lib.aic", lib),
    ];
    let project = Project::new(&files);
    let source = "pub fn main() -> Int {\n    1\n}";
    let error = "fn half(k: Int) -> Int ensures result > k {\n    k\n}";
    let (codes, _) = project.assert_same_errors(json!([item("app/src/lib.aic", error)]));
    assert_eq!(codes, ["E4027"]);

    // A package without a main file.
    let library = Project::new(&[("aic.toml", MANIFEST), ("src/lib.aic", lib)]);
    library.write("src/lib.aic", &lib.replace("app.lib", "demo.lib"));
    assert_eq!(library.errors(), []);
    let two = source.replace("main", "two");
    let response = library.patch("--apply", &json!([item("src/lib.aic", &two)]));
    assert_eq!(response["ok"], true, "{response:#}");
    let (codes, _) = library.assert_same_errors(json!([item("src/lib.aic", error)]));
    assert_eq!(codes, ["E4027"]);
}
