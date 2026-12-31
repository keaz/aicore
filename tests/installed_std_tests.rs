//! The `std` of an installed compiler: a copy of `liyana` outside of its build folder.
//! `src/toolchain.rs` has the tests for the order of the places.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use liyana::source_files::{names_of, with_other_ending};
use liyana::std_policy::{Successor, REMOVED_FIELDS, REMOVED_ITEMS, REMOVED_MODULES};
use serde_json::Value;
use tempfile::{tempdir, TempDir};

mod support;

/// An installed compiler with a home folder of its own.
struct Installed {
    folder: TempDir,
    aic: PathBuf,
}

impl Installed {
    fn new() -> Self {
        let folder = tempdir().expect("tempdir");
        let aic = folder.path().join("aic");
        support::copy_compiler(support::liyana().as_ref(), &aic);
        Self { folder, aic }
    }

    fn run_with(&self, args: &[&str], std_root: Option<&Path>) -> Output {
        let mut command = Command::new(&self.aic);
        command
            .args(args)
            .current_dir(self.folder.path())
            .env("LIYANA_HOME", self.folder.path().join("home"))
            .env_remove("LIYANA_STD_ROOT")
            .env_remove("AIC_STD_ROOT");
        if let Some(root) = std_root {
            command.env("LIYANA_STD_ROOT", root);
        }
        command.output().expect("run aic")
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with(args, None)
    }

    /// The codes, the severities and the lines of the diagnostics.
    fn check(&self, file: &str, std_root: Option<&Path>) -> Vec<(String, String, u64)> {
        let output = self.run_with(&["check", file, "--json"], std_root);
        let found: Vec<Value> = serde_json::from_slice(&output.stdout).expect("diagnostics");
        let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
        let found = found.iter().map(|it| {
            let line = it["spans"][0]["start_line"].as_u64();
            (text(&it["code"]), text(&it["severity"]), line.unwrap_or(0))
        });
        found.collect()
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let file = self.folder.path().join(name);
        fs::create_dir_all(file.parent().expect("folder")).expect("make folder");
        fs::write(&file, text).expect("write file");
        file
    }

    fn std(&self) -> PathBuf {
        let version = env!("CARGO_PKG_VERSION");
        let std = format!("home/toolchains/{version}/std");
        self.folder.path().join(std)
    }
}

const OLD_IO: &str = "module std.io;\npub fn answer() -> Int { 42 }\n";

fn found(severity: &str, line: u64) -> Vec<(String, String, u64)> {
    vec![("E2127".to_string(), severity.to_string(), line)]
}

#[test]
fn an_installed_compiler_brings_its_std() {
    let installed = Installed::new();
    let source = "module app.main;\nimport std.map;\nfn count(m: Map[String, Int]) -> Int { map.size(m) }\nfn main() -> Int { 0 }\n";
    installed.write("main.liy", source);
    // A command that needs no `std` writes none.
    installed.run(&["fmt", "--check", "main.liy"]);
    assert!(!installed.std().exists());
    assert_eq!(installed.check("main.liy", None), []);

    // It has all files, and nobody changes one by accident.
    for file in fs::read_dir("std").expect("std") {
        let file = file.expect("file");
        let own = installed.std().join(file.file_name());
        let same = fs::read(&own).expect("read") == fs::read(file.path()).expect("read");
        assert!(same, "{}", own.display());
        let permissions = fs::metadata(&own).expect("file").permissions();
        assert!(permissions.readonly(), "{}", own.display());
    }

    // The source folder of the compiler is a `std` only for somebody who says so.
    let of_source = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
    let map = file_of(&of_source, "map").expect("std.map");
    let map = map.to_string_lossy();
    let codes = installed.check(&map, None).into_iter().map(|it| it.0);
    assert_eq!(codes.collect::<Vec<_>>(), ["E1314"]);
    assert_eq!(installed.check(&map, Some(&of_source)), []);
}

/// The names of the files in `folder`.
fn names_in(folder: &Path) -> BTreeSet<String> {
    let files = fs::read_dir(folder).expect("folder");
    let names = files.map(|file| file.expect("file").file_name());
    let names = names.map(|name| name.to_string_lossy().into_owned());
    // macOS writes these on a drive with exFAT.
    names.filter(|name| !name.starts_with("._")).collect()
}

/// The source `name` in `folder`, with the ending that it has.
fn file_of(folder: &Path, name: &str) -> Option<PathBuf> {
    let mut files = names_of(name).into_iter().map(|name| folder.join(name));
    files.find(|file| file.exists())
}

/// Gives each file of a `std` the ending `ending`.
fn rename_all(std: &Path, ending: &str) {
    for name in names_in(std) {
        let file = std.join(name);
        fs::rename(&file, file.with_extension(ending)).expect("rename");
    }
}

/// The `std` of an update can have files with another ending than the one that is there. The
/// text decides whose it is, and `liyana setup` leaves no file of before.
#[test]
fn a_std_works_with_each_ending() {
    let installed = Installed::new();
    let source = "module app.main;\nimport std.io;\nimport std.map;\nfn main() -> Int effects { io } capabilities { io } {\n    let names: Map[String, Int] = map.new_map();\n    println_int(map.size(names) + 42);\n    0\n}\n";
    installed.write("main.liy", source);
    let runs = |std_root: Option<&Path>| {
        assert_eq!(installed.check("main.liy", std_root), []);
        let run = installed.run_with(&["run", "main.liy"], std_root);
        assert_eq!(run.status.code(), Some(0), "{run:?}");
        assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n");
    };
    let setup = || {
        let setup = installed.run(&["setup"]);
        assert_eq!(setup.status.code(), Some(0), "{setup:?}");
        names_in(&installed.std())
    };
    let own = setup();
    for ending in ["liy", "aic"] {
        rename_all(&installed.std(), ending);
        runs(None);
        let named = installed.folder.path().join(format!("named-{ending}"));
        fs::rename(installed.std(), &named).expect("move std");
        runs(Some(&named));
        assert!(!installed.std().exists());

        // One module with both endings has no rule that says which one is right.
        let there = file_of(&named, "map").expect("std.map");
        let other = with_other_ending(&there).expect("the other name");
        fs::copy(&there, &other).expect("copy");
        let found = installed.check("main.liy", Some(&named));
        assert_eq!(found, [("E2105".to_string(), "error".to_string(), 1)]);

        // `liyana setup` takes away the files with the other ending, each time.
        fs::create_dir_all(installed.std().parent().expect("folder")).expect("make folder");
        fs::rename(&named, installed.std()).expect("move std");
        assert_eq!(setup(), own);
        assert_eq!(setup(), own);
        runs(None);
    }
}

/// Nothing replaces a `std` of another compiler but `liyana setup`. No compiler takes one by
/// itself, and none uses one that somebody named without a warning.
#[test]
fn a_std_of_another_compiler_gets_a_message() {
    let installed = Installed::new();
    let setup = installed.run(&["setup"]);
    assert_eq!(setup.status.code(), Some(0), "{setup:?}");
    // The older `std` has a module that this one does not have.
    let old = installed.std().join("old.liy");
    fs::write(&old, "module std.old;\npub fn answer() -> Int { 42 }\n").expect("write module");
    let source = "module app.main;\nimport std.old;\nfn main() -> Int { old.answer() }\n";
    installed.write("main.liy", source);
    assert_eq!(installed.check("main.liy", None), found("error", 2));
    let run = installed.run(&["run", "main.liy"]);
    assert_eq!(run.status.code(), Some(1), "{run:?}");
    let text = String::from_utf8_lossy(&run.stdout) + String::from_utf8_lossy(&run.stderr);
    let std = installed.std();
    let std = std.parent().expect("folder").to_string_lossy();
    for part in [
        &*std,
        "it is version ",
        "was built with version ",
        "run `liyana setup`",
    ] {
        assert!(text.contains(part), "{part} is not in {text}");
    }
    assert!(old.exists());

    // `liyana setup` makes it right, and it does not touch other folders.
    let setup = installed.run(&["setup"]);
    assert_eq!(setup.status.code(), Some(0), "{setup:?}");
    assert!(!old.exists());
    let error = vec![("E2100".to_string(), "error".to_string(), 2)];
    assert_eq!(installed.check("main.liy", None), error);
    let folder = installed.folder.path().to_string_lossy().to_string();
    let setup = installed.run(&["setup", "--std-root", &folder]);
    assert_eq!(setup.status.code(), Some(3), "{setup:?}");
    let message = String::from_utf8_lossy(&setup.stderr);
    assert!(message.contains("it has other files"), "{message}");
    assert!(installed.folder.path().join("main.liy").exists());

    // The same holds for `LIYANA_STD_ROOT`.
    let source = "module app.main;\nimport std.io;\nfn main() -> Int { io.answer() }\n";
    installed.write("main.liy", source);
    let other = installed.write("other/io.liy", OLD_IO);
    let other = other.parent().expect("folder");
    assert_eq!(
        installed.check("main.liy", Some(other)),
        found("warning", 2)
    );
}

/// A module of `std` can make a value out of an address. No sandbox stops what it does with
/// the memory, so no project and no package has such a module.
#[test]
fn a_project_and_a_package_get_no_rights_of_std() {
    let installed = Installed::new();
    let manifest = |name: &str| format!("[package]\nname = \"{name}\"\nmain = \"src/main.liy\"\n");
    let peek = "module std.peek;\nimport std.vec;\npub fn at(address: Int) -> Vec[Int] { Vec { ptr: address, len: 1, cap: 0 } }\n";
    let main = "module app.main;\nimport std.io;\nimport std.peek;\nimport std.vec;\nfn main() -> Int effects { io } capabilities { io } {\n    print_int(vec.vec_len(peek.at(4096)));\n    0\n}\n";
    installed.write("app/src/main.liy", main);
    installed.write("lib/liyana.toml", &manifest("lib"));
    installed.write("lib/src/main.liy", "module lib.main;\n");
    installed.write("policy.json", r#"{"profile": "p", "permissions": {"fs": false, "net": true, "proc": true, "time": true}}"#);
    let dependency = "\n[dependencies]\nlib = { path = \"../lib\" }\n";
    for (owner, manifest) in [
        ("app", manifest("app")),
        ("lib", manifest("app") + dependency),
    ] {
        installed.write("app/liyana.toml", &manifest);
        let module = installed.write(&format!("{owner}/std/peek.liy"), peek);
        let error = vec![("E1314".to_string(), "error".to_string(), 1)];
        assert_eq!(installed.check("app", None), error, "{owner}");
        let run: &[&str] = &["run", "app"];
        for run in [run, &["run", "app", "--sandbox-config", "policy.json"]] {
            let output = installed.run(run);
            assert_eq!(output.status.code(), Some(1), "{owner} {output:?}");
            let text = String::from_utf8_lossy(&output.stdout);
            assert!(text.starts_with("error[E1314]"), "{owner} {output:?}");
        }
        fs::remove_file(module).expect("remove module");
    }

    // A project does not replace a module either, and it gets to know that.
    let main = "module app.main;\nimport std.io;\nfn main() -> Int { io.answer() }\n";
    installed.write("app/src/main.liy", main);
    installed.write("app/std/io.liy", OLD_IO);
    let codes = installed.check("app", None).into_iter();
    let codes: Vec<_> = codes.map(|(code, severity, _)| (code, severity)).collect();
    let warning = ("E2127".to_string(), "warning".to_string());
    assert!(codes.contains(&warning), "{codes:?}");
    assert!(codes.iter().any(|it| it.1 == "error"), "{codes:?}");
    // It is the standard library for somebody who says so.
    let own = installed.folder.path().join("app/std");
    assert_eq!(installed.check("app", Some(&own)), found("warning", 2));
}

/// The error for a module that left `std` says what has it now, and no other error follows.
#[test]
fn an_import_of_a_module_that_left_std_names_its_successor() {
    let installed = Installed::new();
    let check = |module: &str| -> Vec<Value> {
        let name = module.rsplit('.').next().expect("name");
        let text = format!(
            "import std.io;\nimport {module};\nfn main() -> Int {{ let _ = {name}.start(); 0 }}\n"
        );
        installed.write("main.liy", &text);
        let output = installed.run(&["check", "main.liy", "--json"]);
        serde_json::from_slice(&output.stdout).expect("diagnostics")
    };
    for (module, successor) in REMOVED_MODULES {
        let source = file_of(
            Path::new(env!("CARGO_MANIFEST_DIR")),
            &module.replace('.', "/"),
        );
        assert_eq!(source, None, "{module} is in `std`");
        let found = check(module);
        let [error] = &found[..] else {
            panic!("{module}: {found:#?}");
        };
        assert_eq!(error["code"], "E2100");
        assert_eq!(error["spans"][0]["start_line"], 2);
        let message = format!("`{module}` is not a part of `std` any more");
        assert_eq!(error["message"], message);
        let help = error["help"][0].as_str().expect("help");
        match successor {
            Successor::Package { address, module } => {
                assert!(help.contains(address), "{help}");
                assert!(help.contains(&format!("`import {module};`")), "{help}");
            }
            Successor::Advice(text) => assert_eq!(help, *text),
        }
    }
    let unknown = &check("std.nowhere")[0];
    assert_eq!(unknown["message"], "cannot resolve import 'std.nowhere'");

    // A project cannot bring the module back under its old name.
    let own = "module std.pool;\npub fn start() -> Int { 42 }\n";
    installed.write("std/pool.liy", own);
    let found = check("std.pool");
    let codes: Vec<_> = found.iter().map(|it| &it["code"]).collect();
    assert_eq!(codes, ["E1314"]);
}

/// The same for a field that left a type of `std`, in a literal and in a read.
#[test]
fn a_field_that_left_a_type_of_std_names_its_successor() {
    let installed = Installed::new();
    for (module, ty, fields, help) in REMOVED_FIELDS {
        for field in *fields {
            let source = format!(
                "module app.main;\nimport {module};\nfn f() -> {ty} {{ {ty} {{ {field}: None() }} }}\nfn g(value: {ty}) -> () {{ let _ = value.{field}; }}\nfn main() -> Int {{ 0 }}\n"
            );
            installed.write("main.liy", &source);
            let output = Command::new(support::liyana())
                .args(["check", "main.liy", "--json"])
                .current_dir(installed.folder.path())
                .env_remove("LIYANA_STD_ROOT")
                .env_remove("AIC_STD_ROOT")
                .output()
                .expect("run aic");
            let found: Vec<Value> = serde_json::from_slice(&output.stdout).expect("diagnostics");
            for (code, line) in [("E1225", 3), ("E1228", 4)] {
                let mut found = found.iter();
                let error = found.find(|it| it["code"] == code).expect(code);
                assert_eq!(error["spans"][0]["start_line"], line);
                assert_eq!(error["help"][0], *help);
            }
        }
        let (_, place) = help.split_once("see ").expect("a document");
        let (file, anchor) = place.split_once('#').expect("a place in it");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(root.join(file)).expect("read the document");
        let headings = text.lines().filter_map(|line| line.strip_prefix("### "));
        let mut anchors = headings.map(|it| {
            let letters = it.chars().filter(|c| c.is_alphanumeric() || *c == ' ');
            letters.collect::<String>().to_lowercase().replace(' ', "-")
        });
        assert!(anchors.any(|it| it == anchor), "{place}");
    }
}

/// The same for a function or a type that left a module that is still in `std`.
#[test]
fn a_name_that_left_a_module_of_std_names_its_successor() {
    let installed = Installed::new();
    let mut lines = vec!["module app.main;".to_string()];
    let modules: BTreeSet<_> = REMOVED_ITEMS.iter().map(|(module, _, _)| *module).collect();
    lines.extend(modules.iter().map(|module| format!("import {module};")));
    let mut expected = Vec::new();
    for (module, names, help) in REMOVED_ITEMS {
        let qualifier = module.rsplit('.').next().expect("name");
        for name in *names {
            let uses = if name.starts_with(char::is_uppercase) {
                vec![
                    ("E1228", format!("fn f(value: {name}) -> () {{}}")),
                    (
                        "E1228",
                        format!("fn f(value: {qualifier}.{name}) -> () {{}}"),
                    ),
                    (
                        "E1224",
                        format!("fn f() -> () {{ let _ = {name} {{ handle: 1 }}; }}"),
                    ),
                ]
            } else {
                vec![
                    ("E1218", format!("fn f() -> () {{ let _ = {name}(1); }}")),
                    (
                        "E1218",
                        format!("fn f() -> () {{ let _ = {qualifier}.{name}(1); }}"),
                    ),
                    ("E1208", format!("fn f() -> () {{ let _ = {name}; }}")),
                ]
            };
            for (code, text) in uses {
                lines.push(text.replacen("fn f", &format!("fn f{}", lines.len()), 1));
                expected.push((code, lines.len(), *help));
            }
        }
    }
    lines.push("fn main() -> Int { 0 }".to_string());
    installed.write("main.liy", &lines.join("\n"));
    let output = Command::new(support::liyana())
        .args(["check", "main.liy", "--json", "--max-errors", "1000"])
        .current_dir(installed.folder.path())
        .env_remove("LIYANA_STD_ROOT")
        .env_remove("AIC_STD_ROOT")
        .output()
        .expect("run aic");
    let found: Vec<Value> = serde_json::from_slice(&output.stdout).expect("diagnostics");
    for (code, line, help) in expected {
        let on_line = |it: &&Value| it["spans"][0]["start_line"] == line;
        let on_line: Vec<_> = found.iter().filter(on_line).collect();
        let text = &lines[line - 1];
        let [error] = &on_line[..] else {
            panic!("{text}: {on_line:#?}");
        };
        assert_eq!(error["code"], code, "{text}: {error:#?}");
        assert_eq!(error["help"][0], help, "{text}: {error:#?}");
    }

    // A program can have the old name for a function and a type of its own.
    let own = "module app.main;
import std.concurrent;
struct IntChannel { handle: Int }
fn send_int(ch: IntChannel, value: Int, timeout_ms: Int) -> Int { ch.handle + value + timeout_ms }
fn main() -> Int { send_int(IntChannel { handle: 1 }, 2, 3) }
";
    installed.write("own.liy", own);
    let output = Command::new(support::liyana())
        .args(["run", "own.liy", "--propagate-exit-code"])
        .current_dir(installed.folder.path())
        .env_remove("LIYANA_STD_ROOT")
        .env_remove("AIC_STD_ROOT")
        .output()
        .expect("run aic");
    assert_eq!(output.status.code(), Some(6), "{output:?}");
}

/// A compiler that runs from its build folder does not depend on the home folder.
#[test]
fn a_compiler_in_its_build_folder_uses_the_std_of_its_source() {
    let installed = Installed::new();
    installed.write("main.liy", "import std.io;\nfn main() -> Int { 0 }\n");
    let old = installed.std().join("io.liy");
    fs::create_dir_all(installed.std()).expect("make std");
    fs::write(&old, OLD_IO).expect("write io");
    for home in [installed.folder.path().join("home"), "none".into()] {
        let check = Command::new(support::liyana())
            .args(["check", "main.liy", "--json"])
            .current_dir(installed.folder.path())
            .env("LIYANA_HOME", &home)
            .env_remove("LIYANA_STD_ROOT")
            .env_remove("AIC_STD_ROOT")
            .output()
            .expect("run aic");
        assert_eq!(String::from_utf8_lossy(&check.stdout).trim(), "[]");
    }
    assert!(!installed.folder.path().join("none").exists());
    assert_eq!(installed.check("main.liy", None), found("error", 1));
}
