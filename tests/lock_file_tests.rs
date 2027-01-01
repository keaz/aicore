//! The lock file of a project that uses packages around its own folder. It goes into the
//! repository, so it has to be right in each place where somebody puts these folders.
#![cfg(unix)]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};
use support::liyana;
use tempfile::TempDir;

/// The project `work/app` uses `lib` next to it, and `lib` uses `shared/base`.
struct Place(TempDir);

impl Place {
    fn new() -> Self {
        let place = Self(tempfile::tempdir().expect("make a folder"));
        place.write(
            "work/app/liyana.toml",
            "[package]\nname = \"app\"\n\n[dependencies]\nlib = { path = \"../lib\" }\n",
        );
        place.write("work/app/src/main.liy", PROGRAM);
        place.write(
            "work/lib/liyana.toml",
            "[package]\nname = \"lib\"\n\n[dependencies]\nbase = { path = \"../shared/base\" }\n",
        );
        place.write(
            "work/lib/src/main.liy",
            "module lib.main;\nimport base.main;\n\npub fn value() -> Int {\n    base.main.value() + 1\n}\n",
        );
        place.write(
            "work/shared/base/liyana.toml",
            "[package]\nname = \"base\"\n",
        );
        place.write("work/shared/base/src/main.liy", &base(6));
        place
    }

    fn path(&self, name: &str) -> PathBuf {
        let folder = fs::canonicalize(self.0.path()).expect("find the folder");
        folder.join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let file = self.path(name);
        fs::create_dir_all(file.parent().expect("a folder")).expect("make a folder");
        fs::write(file, text).expect("write a file");
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).expect("read a file")
    }

    /// The folder `work` in another place, as after a clone, and nothing in the first one.
    fn move_work(&self) {
        let new = self.path("another/place/of");
        fs::create_dir_all(&new).expect("make a folder");
        fs::rename(self.path("work"), new.join("work")).expect("move the folder");
    }

    fn run(&self, folder: &str, arguments: &[&str]) -> Output {
        let mut command = Command::new(liyana());
        command.args(arguments).current_dir(self.path(folder));
        command.output().expect("start liyana")
    }

    /// The output of a command that has to work.
    fn ok(&self, folder: &str, arguments: &[&str]) -> String {
        let output = self.run(folder, arguments);
        let [out, err] = [&output.stdout, &output.stderr].map(|it| String::from_utf8_lossy(it));
        assert!(
            output.status.success(),
            "{arguments:?} in {folder}: {out}{err}"
        );
        out.into_owned()
    }

    /// `liyana check` says that the lock file is out of date.
    fn has_drift(&self, folder: &str) {
        let output = self.run(folder, &["check", ".", "--json"]);
        assert_eq!(output.status.code(), Some(1), "{folder}: {output:?}");
        let found: Value = serde_json::from_slice(&output.stdout).expect("diagnostics");
        let mut found = found.as_array().expect("a list").iter();
        assert!(found.any(|it| it["code"] == "E2106"), "{output:?}");
    }

    /// Each command that reads the lock file works in `folder`, and none of them writes it.
    fn works(&self, folder: &str, lock: &str) {
        let before = self.read(lock);
        self.ok(folder, &["check", "."]);
        self.ok(folder, &["check", ".", "--offline"]);
        self.ok(folder, &["build", ".", "-o", "program"]);
        let program = self.path(folder).join("program");
        let output = Command::new(&program).output().expect("start the program");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n", "{folder}");
        fs::remove_file(program).expect("remove the program");
        assert_eq!(self.read(lock), before, "{folder}");
    }

    /// Writes `lock` as the versions before did: with the full path of each folder around its
    /// own one.
    fn write_full_paths(&self, lock: &str) {
        let folder = self.path(lock);
        let folder = folder.parent().expect("a folder");
        let mut found: Value = serde_json::from_str(&self.read(lock)).expect("a lock file");
        let full = |value: &mut Value| {
            let path = value.as_str().expect("a path");
            if path.starts_with("..") {
                let path = fs::canonicalize(folder.join(path)).expect("find the package");
                *value = json!(path);
            }
        };
        let list = |value: &mut Value| value.as_array_mut().map(std::mem::take).unwrap_or_default();

        let mut dependencies = list(&mut found["dependencies"]);
        for dependency in &mut dependencies {
            full(&mut dependency["path"]);
        }
        if found["workspace"].is_object() {
            dependencies.sort_by_key(|it| it["path"].as_str().map(str::to_string));
            let mut members = list(&mut found["workspace"]["members"]);
            for member in &mut members {
                full(&mut member["path"]);
                let mut paths = list(&mut member["dependency_paths"]);
                paths.iter_mut().for_each(full);
                paths.sort_by_key(|it| it.as_str().map(str::to_string));
                member["dependency_paths"] = Value::Array(paths);
            }
            found["workspace"]["members"] = Value::Array(members);
        }
        found["dependencies"] = Value::Array(dependencies);
        let text = serde_json::to_string_pretty(&found).expect("a text");
        self.write(lock, &format!("{text}\n"));
    }
}

const PROGRAM: &str = "module app.main;\nimport std.io;\nimport lib.main;\n\nfn main() -> Int effects { io } capabilities { io } {\n    print_int(lib.main.value());\n    0\n}\n";

fn base(value: u32) -> String {
    format!("module base.main;\n\npub fn value() -> Int {{\n    {value}\n}}\n")
}

/// The values of `key` for the packages in a lock file.
fn paths(lock: &str) -> Vec<String> {
    let lock: Value = serde_json::from_str(lock).expect("a lock file");
    let dependencies = lock["dependencies"].as_array().expect("a list").iter();
    let paths = dependencies.map(|it| it["path"].as_str().expect("a path").to_string());
    paths.collect()
}

fn has_full_path(text: &str, place: &Path) -> bool {
    text.contains(&*place.to_string_lossy())
}

#[test]
fn a_project_with_a_package_next_to_it_works_in_another_place() {
    let place = Place::new();
    place.ok("work/app", &["lock", "."]);
    let lock = place.read("work/app/liyana.lock");
    assert_eq!(paths(&lock), ["../shared/base", "../lib"], "{lock}");
    place.works("work/app", "work/app/liyana.lock");

    place.move_work();
    let app = "another/place/of/work/app";
    place.works(app, &format!("{app}/liyana.lock"));
    // The same folders give the same file.
    place.ok(app, &["lock", "."]);
    assert_eq!(place.read(&format!("{app}/liyana.lock")), lock);

    // The lock file counts in the new place too: a changed package is an error.
    place.write("another/place/of/work/shared/base/src/main.liy", &base(7));
    place.has_drift(app);
    place.ok(app, &["lock", "."]);
    place.ok(app, &["check", "."]);
}

#[test]
fn a_lock_file_with_full_paths_works_at_its_place() {
    let place = Place::new();
    let lock = "work/app/liyana.lock";
    place.ok("work/app", &["lock", "."]);
    let new = place.read(lock);
    place.write_full_paths(lock);
    let old = place.read(lock);
    assert!(has_full_path(&old, &place.path("work/lib")), "{old}");
    place.works("work/app", lock);

    place.write("work/shared/base/src/main.liy", &base(7));
    place.has_drift("work/app");
    place.write("work/shared/base/src/main.liy", &base(6));

    // `liyana lock` writes the new form. Without it the old file is wrong in another place.
    place.ok("work/app", &["lock", "."]);
    assert_eq!(place.read(lock), new);
    place.write(lock, &old);
    place.move_work();
    place.has_drift("another/place/of/work/app");
}

#[test]
fn a_workspace_with_packages_around_it_works_in_another_place() {
    let place = Place::new();
    place.write(
        "work/all/liyana.workspace.toml",
        "[workspace]\nmembers = [\"app\", \"near\", \"../tool\"]\n",
    );
    place.write(
        "work/all/app/liyana.toml",
        "[package]\nname = \"app\"\n\n[dependencies]\nlib = { path = \"../../lib\" }\nnear = { path = \"../near\" }\n",
    );
    place.write("work/all/app/src/main.liy", PROGRAM);
    for (folder, name) in [("work/all/near", "near"), ("work/tool", "tool")] {
        place.write(
            &format!("{folder}/liyana.toml"),
            &format!("[package]\nname = \"{name}\"\n"),
        );
        let source = format!("module {name}.main;\n\npub fn one() -> Int {{\n    1\n}}\n");
        place.write(&format!("{folder}/src/main.liy"), &source);
    }

    place.ok("work/all", &["lock", "."]);
    let lock = "work/all/liyana.lock";
    let new = place.read(lock);
    assert_eq!(paths(&new), ["../lib", "../shared/base", "near"], "{new}");
    assert!(new.contains("\"path\": \"../tool\""), "{new}");
    assert!(!has_full_path(&new, &place.path("")), "{new}");
    place.works("work/all/app", lock);

    // The order of the packages depends on their paths.
    place.write_full_paths(lock);
    let old = place.read(lock);
    assert!(has_full_path(&old, &place.path("work/tool")), "{old}");
    place.works("work/all/app", lock);
    place.ok("work/all", &["lock", "."]);
    assert_eq!(place.read(lock), new);

    place.move_work();
    let all = "another/place/of/work/all";
    place.works(&format!("{all}/app"), &format!("{all}/liyana.lock"));
}
