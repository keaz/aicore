//! The `std` of an installed compiler: a copy of `aic` outside of its build folder.
//! `src/toolchain.rs` has the tests for the order of the places.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use aicore::std_policy::{Successor, REMOVED_ITEMS, REMOVED_MODULES};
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
        support::copy_compiler(support::aic().as_ref(), &aic);
        Self { folder, aic }
    }

    fn run_with(&self, args: &[&str], std_root: Option<&Path>) -> Output {
        let mut command = Command::new(&self.aic);
        command
            .args(args)
            .current_dir(self.folder.path())
            .env("AIC_HOME", self.folder.path().join("home"))
            .env_remove("AIC_STD_ROOT");
        if let Some(root) = std_root {
            command.env("AIC_STD_ROOT", root);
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
    installed.write("main.aic", source);
    // A command that needs no `std` writes none.
    installed.run(&["fmt", "--check", "main.aic"]);
    assert!(!installed.std().exists());
    assert_eq!(installed.check("main.aic", None), []);

    // It has all files, and nobody changes one by accident.
    for file in fs::read_dir("std").expect("std") {
        let file = file.expect("file");
        let own = installed.std().join(file.file_name());
        let same = fs::read(&own).expect("read") == fs::read(file.path()).expect("read");
        assert!(same, "{}", own.display());
        let permissions = fs::metadata(&own).expect("file").permissions();
        assert!(permissions.readonly(), "{}", own.display());
    }

    // The source folder of the compiler is a `std` of its own for the files in it.
    let of_source = Path::new(env!("CARGO_MANIFEST_DIR")).join("std/map.aic");
    assert_eq!(installed.check(&of_source.to_string_lossy(), None), []);
}

/// Nothing replaces a `std` of another compiler but `aic setup`. No compiler takes one by
/// itself, and none uses one that somebody named without a warning.
#[test]
fn a_std_of_another_compiler_gets_a_message() {
    let installed = Installed::new();
    let setup = installed.run(&["setup"]);
    assert_eq!(setup.status.code(), Some(0), "{setup:?}");
    // The older `std` has a module that this one does not have.
    let old = installed.std().join("old.aic");
    fs::write(&old, "module std.old;\npub fn answer() -> Int { 42 }\n").expect("write module");
    let source = "module app.main;\nimport std.old;\nfn main() -> Int { old.answer() }\n";
    installed.write("main.aic", source);
    assert_eq!(installed.check("main.aic", None), found("error", 2));
    let run = installed.run(&["run", "main.aic"]);
    assert_eq!(run.status.code(), Some(1), "{run:?}");
    let text = String::from_utf8_lossy(&run.stdout) + String::from_utf8_lossy(&run.stderr);
    let std = installed.std();
    let std = std.parent().expect("folder").to_string_lossy();
    for part in [
        &*std,
        "it is version ",
        "was built with version ",
        "run `aic setup`",
    ] {
        assert!(text.contains(part), "{part} is not in {text}");
    }
    assert!(old.exists());

    // `aic setup` makes it right, and it does not touch other folders.
    let setup = installed.run(&["setup"]);
    assert_eq!(setup.status.code(), Some(0), "{setup:?}");
    assert!(!old.exists());
    let error = vec![("E2100".to_string(), "error".to_string(), 2)];
    assert_eq!(installed.check("main.aic", None), error);
    let folder = installed.folder.path().to_string_lossy().to_string();
    let setup = installed.run(&["setup", "--std-root", &folder]);
    assert_eq!(setup.status.code(), Some(3), "{setup:?}");
    let message = String::from_utf8_lossy(&setup.stderr);
    assert!(message.contains("it has other files"), "{message}");
    assert!(installed.folder.path().join("main.aic").exists());

    // The same holds for `AIC_STD_ROOT` and for the `std/` of a project.
    let source = "module app.main;\nimport std.io;\nfn main() -> Int { io.answer() }\n";
    installed.write("main.aic", source);
    let other = installed.write("other/io.aic", OLD_IO);
    let other = other.parent().expect("folder");
    assert_eq!(
        installed.check("main.aic", Some(other)),
        found("warning", 2)
    );
    installed.write("project/main.aic", source);
    installed.write("project/std/io.aic", OLD_IO);
    assert_eq!(
        installed.check("project/main.aic", None),
        found("warning", 2)
    );
    // A project can add a module.
    let source = "module app.main;\nimport std.extra;\nfn main() -> Int { extra.answer() }\n";
    installed.write("project/main.aic", source);
    let extra = OLD_IO.replace("std.io", "std.extra");
    installed.write("project/std/extra.aic", &extra);
    assert_eq!(installed.check("project/main.aic", None), []);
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
        installed.write("main.aic", &text);
        let output = installed.run(&["check", "main.aic", "--json"]);
        serde_json::from_slice(&output.stdout).expect("diagnostics")
    };
    for (module, successor) in REMOVED_MODULES {
        let file = module.replace('.', "/") + ".aic";
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
        assert!(!source.exists(), "{module} is in `std`");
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

    // A project can have a module with the old name.
    let own = "module std.pool;\npub fn start() -> Int { 42 }\n";
    installed.write("std/pool.aic", own);
    assert_eq!(check("std.pool"), [] as [Value; 0]);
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
    installed.write("main.aic", &lines.join("\n"));
    let output = Command::new(support::aic())
        .args(["check", "main.aic", "--json", "--max-errors", "1000"])
        .current_dir(installed.folder.path())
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
    installed.write("own.aic", own);
    let output = Command::new(support::aic())
        .args(["run", "own.aic", "--propagate-exit-code"])
        .current_dir(installed.folder.path())
        .env_remove("AIC_STD_ROOT")
        .output()
        .expect("run aic");
    assert_eq!(output.status.code(), Some(6), "{output:?}");
}

/// A compiler that runs from its build folder does not depend on the home folder.
#[test]
fn a_compiler_in_its_build_folder_uses_the_std_of_its_source() {
    let installed = Installed::new();
    installed.write("main.aic", "import std.io;\nfn main() -> Int { 0 }\n");
    let old = installed.std().join("io.aic");
    fs::create_dir_all(installed.std()).expect("make std");
    fs::write(&old, OLD_IO).expect("write io");
    for home in [installed.folder.path().join("home"), "none".into()] {
        let check = Command::new(support::aic())
            .args(["check", "main.aic", "--json"])
            .current_dir(installed.folder.path())
            .env("AIC_HOME", &home)
            .env_remove("AIC_STD_ROOT")
            .output()
            .expect("run aic");
        assert_eq!(String::from_utf8_lossy(&check.stdout).trim(), "[]");
    }
    assert!(!installed.folder.path().join("none").exists());
    assert_eq!(installed.check("main.aic", None), found("error", 1));
}
