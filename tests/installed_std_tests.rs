//! The `std` of an installed compiler: a copy of `aic` outside of its build folder.
//! `src/toolchain.rs` has the tests for the order of the places.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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
        fs::copy(support::aic(), &aic).expect("copy aic");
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

fn warning(line: u64) -> Vec<(String, String, u64)> {
    vec![("E2127".to_string(), "warning".to_string(), line)]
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

/// Nothing replaces a `std` of another compiler but `aic setup`, and no compiler uses
/// one without a message.
#[test]
fn a_std_of_another_compiler_gives_a_warning() {
    let installed = Installed::new();
    let setup = installed.run(&["setup"]);
    assert_eq!(setup.status.code(), Some(0), "{setup:?}");
    // The older `std` has a module that this one does not have.
    let old = installed.std().join("old.aic");
    fs::write(&old, "module std.old;\npub fn answer() -> Int { 42 }\n").expect("write module");
    let source = "module app.main;\nimport std.old;\nfn main() -> Int { old.answer() }\n";
    installed.write("main.aic", source);
    assert_eq!(installed.check("main.aic", None), warning(2));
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
    assert_eq!(installed.check("main.aic", Some(other)), warning(2));
    installed.write("project/main.aic", source);
    installed.write("project/std/io.aic", OLD_IO);
    assert_eq!(installed.check("project/main.aic", None), warning(2));
    // A project can add a module.
    let source = "module app.main;\nimport std.extra;\nfn main() -> Int { extra.answer() }\n";
    installed.write("project/main.aic", source);
    let extra = OLD_IO.replace("std.io", "std.extra");
    installed.write("project/std/extra.aic", &extra);
    assert_eq!(installed.check("project/main.aic", None), []);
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
    assert_eq!(installed.check("main.aic", None), warning(1));
}
