//! What an agent reads and sends stays the same for a project with the names from before
//! Liyana and with the present ones, and a path from before is never used by mistake.
//! `docs/compatibility-migration-policy.md` has the names that stay.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use jsonschema::JSONSchema;
use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

const MAIN: &str = "module shop.main;\nimport std.io;\nimport shop.math;\n\
                    fn main() -> Int effects { io } capabilities { io } {\n    \
                    print_int(math.twice(21));\n    0\n}\n";
const MATH: &str = "module shop.math;\n/// Two times the number.\n\
                    pub fn twice(x: Int) -> Int requires x >= 0 && x < 1000 ensures result >= x {\n    \
                    x + x\n}\n\
                    pub fn four_times(x: Int) -> Int requires x >= 0 && x < 100 {\n    \
                    twice(twice(x))\n}\n";
const MATH_TEST: &str = "module shop.math_test;\nimport shop.math;\n\
                         #[test]\nfn it_doubles() -> () {\n    assert_eq(math.twice(2), 4);\n}\n";
const FILES: [(&str, &str); 3] = [
    ("src/main", MAIN),
    ("src/math", MATH),
    ("tests/math_test", MATH_TEST),
];

struct Project {
    folder: TempDir,
    ending: &'static str,
}

impl Project {
    fn new(ending: &'static str) -> Self {
        let folder = tempdir().expect("tempdir");
        let project = Self { folder, ending };
        let manifest = match ending {
            "liy" => "liyana.toml",
            _ => "aic.toml",
        };
        project.write(manifest, "[package]\nname = \"shop\"\n");
        for (stem, text) in FILES {
            project.write(&project.file(stem), text);
        }
        project
    }

    fn file(&self, stem: &str) -> String {
        format!("{stem}.{}", self.ending)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let file = self.path(name);
        fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        fs::write(file, text).expect("write");
    }

    /// The files get the present names, as somebody does it by hand.
    fn rename(&mut self) {
        for (stem, _) in FILES {
            let new = self.path(&format!("{stem}.liy"));
            fs::rename(self.path(&self.file(stem)), new).expect("rename");
        }
        fs::rename(self.path("aic.toml"), self.path("liyana.toml")).expect("rename");
        self.ending = "liy";
    }

    fn run(&self, arguments: &[&str]) -> Output {
        let mut command = Command::new(support::liyana());
        let command = command.args(arguments).current_dir(self.folder.path());
        command.output().expect("run liyana")
    }

    fn json(&self, arguments: &[&str]) -> Value {
        let output = self.run(arguments);
        let found = serde_json::from_slice(&output.stdout);
        found.unwrap_or_else(|error| panic!("{arguments:?}: {error}: {output:?}"))
    }

    /// The answer without the folder of the project, and with the names from before.
    fn answer(&self, arguments: &[&str]) -> String {
        let answer = serde_json::to_string_pretty(&self.json(arguments)).expect("JSON");
        let folder = self.folder.path().canonicalize().expect("a folder");
        let mut text = answer;
        for folder in [folder.as_path(), self.folder.path()] {
            text = text.replace(&*folder.to_string_lossy(), "PROJECT");
        }
        text.replace(".liy", ".aic")
            .replace("liyana.toml", "aic.toml")
    }

    /// All files with their texts, without the folders of the tool.
    fn files(&self) -> BTreeMap<PathBuf, String> {
        let mut files = BTreeMap::new();
        let mut folders = vec![self.folder.path().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).expect("a folder") {
                let path = entry.expect("an entry").path();
                let name = path.file_name().expect("a name").to_string_lossy();
                if name.starts_with('.') {
                    continue;
                }
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let text = fs::read_to_string(&path).expect("a text");
                    files.insert(path, text);
                }
            }
        }
        files
    }
}

fn assert_valid(schema: &str, answer: &Value) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("docs")
        .join(schema);
    let schema = fs::read_to_string(&file).expect("a schema");
    let schema = serde_json::from_str(&schema).expect("JSON");
    let schema = JSONSchema::compile(&schema).expect("a schema");
    let errors: Vec<_> = match schema.validate(answer) {
        Ok(()) => return,
        Err(errors) => errors.map(|it| it.to_string()).collect(),
    };
    panic!("{}: {errors:#?}\n{answer:#}", file.display());
}

/// Each answer has the same codes, places, names and versions, and fits to its schema.
#[test]
fn an_answer_changes_only_in_the_names_of_files() {
    let of_agent = |name: &str| format!("agent-tooling/schemas/{name}.schema.json");
    let commands: &[(&str, &[&str])] = &[
        ("diagnostics", &["check", ".", "--json"]),
        ("check-response", &["check", ".", "--show-panics", "--json"]),
        (
            "ownership-report",
            &["check", ".", "--report-ownership", "--json"],
        ),
        ("checks-report", &["check", ".", "--show-checks", "--json"]),
        ("trust-report", &["check", ".", "--trust", "--json"]),
        ("ast-response", &["ast", ".", "--json"]),
        ("symbols-response", &["symbols", "--project", ".", "--json"]),
        (
            "query-response",
            &[
                "query",
                "--project",
                ".",
                "--kind",
                "function",
                "--name",
                "*t*",
                "--json",
            ],
        ),
        (
            "context-response",
            &[
                "context",
                "--project",
                ".",
                "--for",
                "function",
                "twice",
                "--json",
            ],
        ),
        (
            "context-response-1.1",
            &[
                "context",
                "--project",
                ".",
                "--for",
                "function",
                "twice",
                "--protocol",
                "1.1",
                "--json",
            ],
        ),
        (
            "testgen-response",
            &[
                "testgen",
                "--strategy",
                "boundary",
                "--for",
                "function",
                "twice",
                "--project",
                ".",
                "--json",
            ],
        ),
        (
            "suggest-response",
            &["suggest", "--partial", "twi", "--project", "."],
        ),
        (
            "validate-call-response",
            &[
                "validate-call",
                "shop.math.twice",
                "--arg",
                "Int",
                "--project",
                ".",
            ],
        ),
    ];
    let old = Project::new("aic");
    let new = Project::new("liy");
    let compare = |schema: &str, arguments: &[&str]| {
        let schema = match schema {
            "diagnostics" => "diagnostics.schema.json".to_string(),
            _ => of_agent(schema),
        };
        assert_valid(&schema, &old.json(arguments));
        assert_valid(&schema, &new.json(arguments));
        let (old, new) = (old.answer(arguments), new.answer(arguments));
        // Digests are of the paths too, and each run has its own time.
        let lines = |text: &str| -> Vec<String> {
            let differs = [
                "digest",
                "cursor",
                "\"fingerprint\"",
                "\"revision\"",
                "\"duration_ms\"",
            ];
            let lines = text
                .lines()
                .filter(|it| !differs.iter().any(|word| it.contains(word)));
            lines.map(str::to_string).collect()
        };
        assert_eq!(lines(&old), lines(&new), "{arguments:?}");
    };
    for (schema, arguments) in commands {
        compare(schema, arguments);
    }

    // Errors, warnings, their help and their fixes.
    let wrong = MAIN
        .replace("print_int(", "print_int(math.half(1) + ")
        .replace("    0\n", "    let unused = 1;\n    true\n");
    for project in [&old, &new] {
        project.write(&project.file("src/main"), &wrong);
        project.write(
            &project.file("src/math"),
            &MATH.replace("x + x", "x + \"a\""),
        );
    }
    let found = new.json(&["check", ".", "--json", "--warn-unused"]);
    let codes = found.as_array().expect("a list").iter();
    let codes: Vec<_> = codes
        .map(|it| it["code"].as_str().expect("a code"))
        .collect();
    assert!(codes.len() > 1, "{found:#}");
    compare("diagnostics", &["check", ".", "--json", "--warn-unused"]);
    let main = |project: &Project| project.file("src/main");
    for project in [&old, &new] {
        project.write(&main(project), &wrong.replace("unused = 1;", "unused = 1"));
    }
    let fixes = |project: &Project| {
        let answer = project.json(&["diag", "apply-fixes", &main(project), "--dry-run", "--json"]);
        assert_valid(&of_agent("fix-response"), &answer);
        project.answer(&["diag", "apply-fixes", &main(project), "--dry-run", "--json"])
    };
    assert_eq!(fixes(&old), fixes(&new));
}

#[test]
fn a_patch_with_a_path_from_before_changes_nothing() {
    let mut project = Project::new("aic");
    let patch = |file: &str, operation: Value| {
        let mut operation = operation;
        operation["target_file"] = json!(file);
        let patch = json!({ "operations": [operation] });
        for schema in ["patch-request", "patch-request-1.1"] {
            assert_valid(
                &format!("agent-tooling/schemas/{schema}.schema.json"),
                &patch,
            );
        }
        patch
    };
    let body = json!({
        "kind": "replace_function_body", "target_function": "twice", "new_body": "x * 2"
    });
    let new_file = json!({ "kind": "create_file", "content": "module shop.math;\n" });

    // The preview is from before the files got their new names.
    let mut old = patch("src/math.aic", body.clone());
    project.write("old.json", &old.to_string());
    let preview = [
        "patch",
        "--preview",
        "old.json",
        "--protocol",
        "1.1",
        "--json",
    ];
    let answer = project.json(&preview);
    assert_eq!(answer["ok"], true, "{answer:#}");
    old["receipt"] = answer["receipt"].clone();
    assert!(old["receipt"].is_object(), "{answer:#}");
    project.write("old.json", &old.to_string());
    project.rename();

    let apply = |name: &str| {
        let answer = project.json(&["patch", "--apply", name, "--protocol", "1.1", "--json"]);
        assert_valid(
            "agent-tooling/schemas/patch-response-1.1.schema.json",
            &answer,
        );
        answer
    };
    let before = project.files();
    let answer = apply("old.json");
    assert_eq!(answer["ok"], false, "{answer:#}");
    project.write("old.json", &patch("src/math.aic", body.clone()).to_string());
    let answer = project.json(&["patch", "--apply", "old.json", "--json"]);
    let message = answer["conflicts"][0]["message"]
        .as_str()
        .expect("a message");
    assert!(message.contains("target file does not exist"), "{message}");
    assert!(message.ends_with("`src/math.liy` is there"), "{message}");

    project.write("new.json", &patch("src/math.aic", new_file).to_string());
    let answer = project.json(&["patch", "--apply", "new.json", "--json"]);
    let message = answer["conflicts"][0]["message"]
        .as_str()
        .expect("a message");
    assert!(message.contains("`src/math.liy` is there"), "{message}");
    for (path, text) in &before {
        if path.extension().is_some_and(|it| it != "json") {
            assert_eq!(&fs::read_to_string(path).expect("a text"), text);
        }
    }
    assert!(!project.path("src/math.aic").exists());

    // The present path works, from the preview to the test.
    let mut good = patch("src/math.liy", body);
    project.write("good.json", &good.to_string());
    let preview = [
        "patch",
        "--preview",
        "good.json",
        "--protocol",
        "1.1",
        "--json",
    ];
    good["receipt"] = project.json(&preview)["receipt"].clone();
    project.write("good.json", &good.to_string());
    let answer = apply("good.json");
    assert_eq!(answer["ok"], true, "{answer:#}");
    let text = fs::read_to_string(project.path("src/math.liy")).expect("a text");
    assert!(text.contains("    x * 2\n"), "{text}");
    assert_eq!(project.json(&["test", ".", "--json"])["passed"], 1);

    // The text of the file is another one now, so the same preview is out of date.
    let answer = apply("good.json");
    assert_eq!(answer["ok"], false, "{answer:#}");
}

/// The way back from a migration: no file is there with both names.
#[test]
fn a_checkpoint_from_before_takes_the_files_back() {
    let mut project = Project::new("aic");
    let old = project.files();
    let create = project.run(&["checkpoint", "create", "--project", "."]);
    assert!(create.status.success(), "{create:?}");
    project.rename();
    project.write("src/math.liy", &MATH.replace("x + x", "2 * x"));
    project.write("src/new.liy", "module shop.new;\n");
    let restore = ["checkpoint", "restore", "ckpt-0001", "--project", "."];

    // Nothing says which one of the two is right.
    project.write("src/main.aic", MAIN);
    let with_both = project.files();
    let output = project.run(&restore);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{errors}");
    assert!(
        errors.contains("`src/main.aic`") && errors.contains("Delete `src/main.liy`"),
        "{errors}"
    );
    assert_eq!(project.files(), with_both);
    fs::remove_file(project.path("src/main.aic")).expect("remove");

    let answer = project.json(&[&restore[..], &["--json"]].concat());
    let names = json!([
        "liyana.toml",
        "src/main.liy",
        "src/math.liy",
        "tests/math_test.liy"
    ]);
    assert_eq!(answer["replaced_paths"], names, "{answer:#}");
    let new = project.path("src/new.liy");
    assert!(new.is_file());
    fs::remove_file(new).expect("remove");
    assert_eq!(project.files(), old);
}

#[test]
fn a_replay_from_before_does_not_pass_without_a_test() {
    let mut project = Project::new("aic");
    project.write(
        "tests/math_test.aic",
        &MATH_TEST.replace("(2), 4", "(2), 5"),
    );
    let id = |arguments: &[&str]| {
        let report = project.json(arguments);
        assert_eq!(report["failed"], 1, "{report:#}");
        let id = report["replay"]["replay_id"].as_str().expect("an id");
        id.to_string()
    };
    let of_file = id(&["test", "tests/math_test.aic", "--json"]);
    let of_filter = id(&["test", ".", "--filter", "math_test.aic", "--json"]);
    let of_folder = id(&["test", ".", "--json"]);
    project.rename();
    let replay = |id: &str| {
        let output = project.run(&["test", "--replay", id]);
        let all = [&output.stdout[..], &output.stderr[..]].concat();
        assert!(!output.status.success(), "{output:?}");
        String::from_utf8(all).expect("UTF-8")
    };
    let text = replay(&of_file);
    assert!(
        text.contains("E2131") && text.contains("math_test.liy` is there"),
        "{text}"
    );
    let text = replay(&of_filter);
    assert!(text.contains("the replay finds no test"), "{text}");
    // The folder is still there, and the test has its new name in the result.
    let text = replay(&of_folder);
    assert!(text.contains("tests/math_test.liy::it_doubles"), "{text}");
}

/// The seed of a property has the path of its file, and the file is still the same one.
#[test]
fn a_property_gets_the_same_values_after_the_rename() {
    let mut project = Project::new("aic");
    let property = "module shop.math_test;\n\
                    #[property(iterations = 20)]\nfn it_is_small(x: Int) -> () {\n    \
                    assert(x < 50);\n}\n";
    project.write("tests/math_test.aic", property);
    let details = |project: &Project| {
        let report = project.json(&["test", ".", "--seed", "7", "--json"]);
        assert_eq!(report["failed"], 1, "{report:#}");
        let cases = report["cases"].as_array().expect("cases");
        let failed = cases.iter().find(|case| case["passed"] == false);
        let details = failed.expect("a failure")["details"].as_str();
        details.expect("a text").replace(".liy", ".aic")
    };
    let before = details(&project);
    assert!(before.contains("counterexample="), "{before}");
    project.rename();
    assert_eq!(details(&project), before);
}

/// Two agents work on the project. The locks have paths, and a session is of the project.
#[test]
fn the_lock_of_a_session_holds_after_the_rename() {
    let mut project = Project::new("aic");
    let session = |project: &Project, arguments: &[&str]| {
        let mut all = vec!["session"];
        all.extend(arguments);
        all.extend(["--project", ".", "--json"]);
        let answer = project.json(&all);
        assert_valid(
            "agent-tooling/schemas/session-response.schema.json",
            &answer,
        );
        answer
    };
    for id in ["sess-0001", "sess-0002"] {
        assert_eq!(session(&project, &["create"])["session"]["id"], id);
    }
    let lock = |project: &Project, action: &str, id: &str| {
        session(project, &["lock", action, id, "--for", "function", "twice"])
    };
    let first = lock(&project, "acquire", "sess-0001");
    assert_eq!(first["target"]["file"], "src/math.aic", "{first:#}");
    project.rename();
    let second = lock(&project, "acquire", "sess-0002");
    assert_eq!(second["denied_by"], "sess-0001", "{second:#}");
    assert_eq!(second["target"]["file"], "src/math.liy", "{second:#}");
    let released = lock(&project, "release", "sess-0001");
    assert_eq!(released["ok"], true, "{released:#}");
    assert_eq!(lock(&project, "acquire", "sess-0002")["ok"], true);
    assert!(project.path(".liyana-sessions/state.json").is_file());
}

/// A program with C code, the standard library and the runtime, with the names of each version.
#[cfg(unix)]
#[test]
fn a_native_program_links_and_runs_with_both_names() {
    let main = "module shop.main;\nimport std.io;\nimport std.map;\nimport std.vec;\n\
                extern \"C\" fn shop_add(left: Int, right: Int) -> Int effects { };\n\
                fn main() -> Int effects { io } capabilities { io } {\n    \
                let mut prices: Map[String, Int] = map.new_map();\n    \
                prices = map.insert(prices, \"tea\", unsafe { shop_add(3, 4) });\n    \
                for name in [\"tea\", \"milk\"] {\n        \
                match map.get(prices, name) {\n            \
                Some(price) => println_int(price),\n            \
                None => println_str(name),\n        };\n    };\n    \
                let far = [1, 2];\n    far[prices.size() + 4]\n}\n";
    let symbols = |ending: &'static str| {
        let project = Project::new(ending);
        project.write(&project.file("src/main"), main);
        project.write(
            "native/add.c",
            "long shop_add(long a, long b) { return a + b; }\n",
        );
        let object = project.path("native/add.o");
        let mut clang = Command::new("clang");
        let clang = clang.arg("-c").arg(project.path("native/add.c"));
        let status = clang.arg("-o").arg(&object).status().expect("run clang");
        assert!(status.success());
        let manifest = "[package]\nname = \"shop\"\n\n[native]\nobjects = [\"native/add.o\"]\n";
        let name = if ending == "liy" {
            "liyana.toml"
        } else {
            "aic.toml"
        };
        project.write(name, manifest);

        let build = project.run(&["build", ".", "-o", "program"]);
        assert!(build.status.success(), "{build:?}");
        let program = Command::new(project.path("program")).output().expect("run");
        assert_eq!(String::from_utf8_lossy(&program.stdout), "7\nmilk\n");
        let errors = String::from_utf8_lossy(&program.stderr);
        let line = format!("Liyana panic at src/main.{ending}:16:");
        assert!(errors.starts_with(&line), "{errors}");

        let symbols = Command::new("nm").arg(project.path("program")).output();
        let symbols = String::from_utf8(symbols.expect("run nm").stdout).expect("UTF-8");
        let names = symbols
            .lines()
            .filter_map(|line| line.split_whitespace().last());
        let mut names: Vec<_> = names.map(str::to_string).collect();
        names.sort();
        names
    };
    let new = symbols("liy");
    assert_eq!(new, symbols("aic"));
    let has = |part: &str| new.iter().any(|name| name.contains(part));
    assert!(has("aic_rt_") && has("shop_add"), "{new:#?}");
    assert!(!has("liyana_rt_"), "{new:#?}");
}
