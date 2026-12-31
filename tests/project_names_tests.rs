//! The files, folders and settings of a project with the names of Liyana and with the ones from
//! before. Each test has its own home folder, so no installed compiler takes part.
#![cfg(unix)]

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use support::liyana;
use tempfile::TempDir;

/// The names of the manifest, the workspace, the lock file and the settings of the registry.
const NEW: [&str; 4] = [
    "liyana.toml",
    "liyana.workspace.toml",
    "liyana.lock",
    "liyana.registry.json",
];
const OLD: [&str; 4] = [
    "aic.toml",
    "aic.workspace.toml",
    "aic.lock",
    "aic.registry.json",
];

/// A folder with projects and the home folder `home`.
struct Place(TempDir);

impl Place {
    fn new() -> Self {
        let place = Self(tempfile::tempdir().expect("make a folder"));
        fs::create_dir(place.path("home")).expect("make a home");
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

    fn command(&self, program: &Path, folder: &str, arguments: &[&str]) -> Command {
        let mut command = Command::new(program);
        command.args(arguments).current_dir(self.path(folder));
        command.env("HOME", self.path("home"));
        for name in ["HOME", "STD_ROOT", "PKG_REGISTRY", "PKG_REGISTRY_CONFIG"] {
            command.env_remove(format!("LIYANA_{name}"));
            command.env_remove(format!("AIC_{name}"));
        }
        command.env("GIT_CONFIG_GLOBAL", "/dev/null");
        command.env("GIT_CONFIG_NOSYSTEM", "1");
        command
    }

    /// The output of a command that has to work.
    fn ok(&self, folder: &str, arguments: &[&str]) -> String {
        ok(&mut self.command(liyana().as_ref(), folder, arguments))
    }

    /// The errors of a command in `folder`: the codes, the messages and the names of the files.
    fn errors(&self, folder: &str, arguments: &[&str]) -> Vec<(String, String, String)> {
        let mut command = self.command(liyana().as_ref(), folder, arguments);
        let output = command.output().expect("run liyana");
        assert_eq!(output.status.code(), Some(1), "{arguments:?}: {output:?}");
        let found: Value = serde_json::from_slice(&output.stdout).expect("diagnostics");
        let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
        let error = |it: &Value| {
            let file = text(&it["spans"][0]["file"]);
            let file = file.rsplit('/').next().unwrap_or_default().to_string();
            (text(&it["code"]), text(&it["message"]), file)
        };
        found
            .as_array()
            .expect("a list")
            .iter()
            .map(error)
            .collect()
    }

    /// The text of each file below `folder`.
    fn files(&self, folder: &str) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut open = vec![self.path(folder)];
        while let Some(folder) = open.pop() {
            for entry in fs::read_dir(folder).expect("read a folder") {
                let path = entry.expect("an entry").path();
                if path.is_dir() {
                    open.push(path);
                } else {
                    let text = fs::read(&path).expect("read a file");
                    files.insert(path, text);
                }
            }
        }
        files
    }

    /// A workspace with the package `util` and the program `app`, which prints `value`.
    fn workspace(&self, folder: &str, workspace: &str, manifests: [&str; 2], value: u32) {
        let write = |name: &str, text: &str| self.write(&format!("{folder}/{name}"), text);
        let [util, app] = manifests;
        write(workspace, "[workspace]\nmembers = [\"util\", \"app\"]\n");
        write(&format!("util/{util}"), "[package]\nname = \"util\"\n");
        let source = format!("module util.main;\npub fn value() -> Int {{\n    {value}\n}}\n");
        write("util/src/main.aic", &source);
        let dependency = "util = { path = \"../util\" }";
        let manifest = format!("[package]\nname = \"app\"\n\n[dependencies]\n{dependency}\n");
        write(&format!("app/{app}"), &manifest);
        write("app/src/main.aic", &program_with("util"));
    }

    fn git(&self, folder: &str, arguments: &[&str]) -> String {
        let mut command = self.command("git".as_ref(), folder, &[]);
        for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
            command.env_remove(name);
        }
        command.args([
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
        ]);
        ok(command.args(arguments)).trim().to_string()
    }
}

fn ok(command: &mut Command) -> String {
    let output = command.output().expect("start a program");
    assert!(output.status.success(), "{command:?}: {}", text(&output));
    String::from_utf8(output.stdout).expect("text")
}

fn text(output: &Output) -> String {
    let [out, err] = [&output.stdout, &output.stderr].map(|it| String::from_utf8_lossy(it));
    format!("{out}{err}")
}

/// A program that prints the value of `package`.
fn program_with(package: &str) -> String {
    format!(
        "module app.main;\nimport std.io;\nimport {package}.main;\n\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n    print_int({package}.main.value());\n    0\n}}\n"
    )
}

/// Each command finds the same workspace and the same lock file, from each folder. The new lock
/// file has the name that fits to the workspace, and one that is there keeps its name.
#[test]
fn a_workspace_works_with_each_name() {
    let place = Place::new();
    let cases = [
        ("new", NEW[1], [NEW[0], NEW[0]], NEW[2]),
        ("old", OLD[1], [OLD[0], OLD[0]], OLD[2]),
        ("old-members", NEW[1], [OLD[0], NEW[0]], NEW[2]),
        ("new-members", OLD[1], [NEW[0], OLD[0]], OLD[2]),
    ];
    for (folder, workspace, manifests, lock) in cases {
        place.workspace(folder, workspace, manifests, 7);
        let app = format!("{folder}/app");
        place.ok(&app, &["lock"]);
        let root = place.path(folder);
        let locks = [NEW[2], OLD[2]].map(|name| root.join(name).exists());
        assert_eq!(locks, [lock == NEW[2], lock == OLD[2]], "{folder}");
        assert!(!root.join("app").join(lock).exists(), "{folder}");

        assert_eq!(place.ok(&app, &["run"]), "7\n", "{folder}");
        assert_eq!(place.ok(folder, &["run", "app"]), "7\n", "{folder}");
        assert_eq!(place.ok(&app, &["run", "--offline"]), "7\n", "{folder}");
        place.ok(folder, &["check", "."]);
        assert!(root.join(".liyana-cache").is_dir(), "{folder}");
        assert!(!root.join(".aic-cache").exists(), "{folder}");

        // The lock file counts: a changed package is an error until `liyana lock`.
        place.write(
            &format!("{folder}/util/src/main.aic"),
            "module util.main;\npub fn value() -> Int {\n    8\n}\n",
        );
        let mut errors = place.errors(&app, &["check", "--json"]).into_iter();
        let drift = errors.find(|(code, _, _)| code == "E2106");
        let (_, message, file) = drift.expect("the error of the lock file");
        assert_eq!(file, lock, "{folder}");
        assert!(message.contains(lock), "{message}");
        place.ok(folder, &["lock"]);
        assert_eq!(place.ok(&app, &["run"]), "8\n", "{folder}");
    }

    // A lock file with the other name is the one of the workspace.
    fs::rename(place.path("old/aic.lock"), place.path("old/liyana.lock")).expect("rename");
    place.ok("old/app", &["lock"]);
    assert!(!place.path("old/aic.lock").exists());
    assert_eq!(place.ok("old/app", &["run", "--offline"]), "8\n");
}

/// Nothing is built with a file that can be the wrong one, and no command changes one of them.
#[test]
fn a_file_with_both_names_is_an_error() {
    let place = Place::new();
    for kind in 0..3 {
        let folder = format!("both-{kind}");
        place.workspace(&folder, NEW[1], [NEW[0], NEW[0]], 7);
        place.ok(&folder, &["lock"]);
        let of_file = ["app/", "", ""][kind];
        let (new, old) = (NEW[kind], OLD[kind]);
        let from = place.path(&format!("{folder}/{of_file}{new}"));
        fs::copy(&from, from.with_file_name(old)).expect("copy");
        let before = place.files(&folder);
        let app = format!("{folder}/app");
        let mut errors = place.errors(&app, &["check", "--json"]).into_iter();
        let both = errors.find(|(code, _, _)| code == "E2138");
        let (_, message, file) = both.expect("the error of the two names");
        assert_eq!(file, old, "{message}");
        assert!(message.contains(new), "{message}");
        for command in ["build", "run", "lock"] {
            let output = place.command(liyana().as_ref(), &app, &[command]).output();
            let output = output.expect("run liyana");
            assert_eq!(output.status.code(), Some(1), "{command}: {output:?}");
            assert!(text(&output).contains("E2138"), "{command}: {output:?}");
        }
        assert_eq!(place.files(&folder), before, "{new}");

        fs::remove_file(from.with_file_name(old)).expect("remove");
        assert_eq!(place.ok(&format!("{folder}/app"), &["run"]), "7\n");
    }

    let settings = "{\"registries\": {}}";
    for name in [NEW[3], OLD[3]] {
        place.write(&format!("registry/{name}"), settings);
    }
    let arguments = ["pkg", "search", "util", "--json"];
    let errors = place.errors("registry", &arguments);
    let errors: Vec<_> = errors
        .iter()
        .map(|(code, _, file)| (&**code, &**file))
        .collect();
    assert_eq!(errors, [("E2138", OLD[3])]);
}

/// A project that gets its new names is no old program: neither the lock file nor the cache of
/// builds brings the state of before back.
#[test]
fn a_renamed_project_is_built_again() {
    let place = Place::new();
    place.workspace("project", OLD[1], [OLD[0], OLD[0]], 7);
    place.ok("project", &["lock"]);
    let build = |folder: &str| {
        place.ok(folder, &["build", ".", "-o", "program"]);
        let program = place.path(folder).join("program");
        ok(&mut place.command(&program, folder, &[]))
    };
    assert_eq!(build("project/app"), "7\n");
    for (folder, kind) in [("", 1), ("", 2), ("util/", 0), ("app/", 0)] {
        let path = |name: &str| place.path(&format!("project/{folder}{name}"));
        fs::rename(path(OLD[kind]), path(NEW[kind])).expect("rename");
    }
    // The checksum of `util` is another one, because it has the names of the files.
    place.ok("project", &["lock"]);
    assert_eq!(build("project/app"), "7\n");
    // The new manifest names another main file.
    let manifest = place.path("project/app/liyana.toml");
    let text = fs::read_to_string(&manifest).expect("read");
    let text = text.replace(
        "name = \"app\"\n",
        "name = \"app\"\nmain = \"src/other.aic\"\n",
    );
    fs::write(manifest, text).expect("write");
    let other = program_with("util").replace("util.main.value()", "util.main.value() + 1");
    place.write("project/app/src/other.aic", &other);
    place.ok("project", &["lock"]);
    assert_eq!(build("project/app"), "8\n");
    assert!(!place.path("project/aic.lock").exists());
}

/// A package from git can have each name. One that only the folder `~/.aic` has is used from
/// there without the network, and that folder stays as it is.
#[test]
fn a_package_from_git_works_with_each_name() {
    let place = Place::new();
    for (name, manifest, of_app) in [("old", OLD[0], NEW[0]), ("new", NEW[0], OLD[0])] {
        let repository = format!("repository-{name}");
        let source = "module util.main;\npub fn value() -> Int {\n    5\n}\n";
        place.write(
            &format!("{repository}/{manifest}"),
            "[package]\nname = \"util\"\n",
        );
        place.write(&format!("{repository}/src/main.aic"), source);
        place.git(&repository, &["init", "--quiet"]);
        place.git(&repository, &["add", "--all"]);
        place.git(&repository, &["commit", "--quiet", "--message", "first"]);
        place.git(&repository, &["tag", "v1"]);

        let address = place.path(&repository);
        let dependency = format!("util = {{ git = \"{}\", tag = \"v1\" }}", address.display());
        let text = format!("[package]\nname = \"app\"\n\n[dependencies]\n{dependency}\n");
        place.write(&format!("{name}/{of_app}"), &text);
        place.write(&format!("{name}/src/main.aic"), &program_with("util"));
        let lock = of_app.replace(".toml", ".lock");

        // The compiler of before kept the package in `~/.aic`.
        let mut command = place.command(liyana().as_ref(), name, &["lock"]);
        ok(command.env("AIC_HOME", place.path("home/.aic")));
        assert!(place.path(name).join(lock).exists());
        fs::remove_dir_all(&address).expect("remove the repository");
        let before = place.files("home/.aic");
        assert!(!before.is_empty());
        assert_eq!(place.ok(name, &["run", "--offline"]), "5\n");
        assert_eq!(place.ok(name, &["run"]), "5\n");
        assert_eq!(place.files("home/.aic"), before);
        assert!(!place.path("home/.liyana/packages").exists());
        fs::remove_dir_all(place.path("home/.aic")).expect("remove the old home");
    }
}

/// The registry of the user in `~/.aic` still gives its packages. A new version goes to
/// `~/.liyana`, and no version gets published a second time.
#[test]
fn the_registry_from_before_gives_its_packages() {
    let place = Place::new();
    let package = |version: &str, value: u32| {
        let manifest = format!("[package]\nname = \"util\"\nversion = \"{version}\"\n");
        place.write("util/liyana.toml", &manifest);
        let source = format!("module util.main;\npub fn value() -> Int {{\n    {value}\n}}\n");
        place.write("util/src/main.aic", &source);
    };
    package("1.0.0", 1);
    let mut publish = place.command(liyana().as_ref(), "util", &["pkg", "publish", "."]);
    ok(publish.env("AIC_PKG_REGISTRY", place.path("home/.aic/registry")));
    let before = place.files("home/.aic");
    assert!(!before.is_empty());

    let errors = place.errors("util", &["pkg", "publish", ".", "--json"]);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].0, "E2112");
    let install = |folder: &str, value: &str| {
        place.write(
            &format!("{folder}/liyana.toml"),
            "[package]\nname = \"app\"\n",
        );
        place.write(&format!("{folder}/src/main.aic"), &program_with("util"));
        place.ok(folder, &["pkg", "install", "util@^1.0.0", "--path", "."]);
        assert!(place.path(folder).join("liyana.lock").exists());
        assert_eq!(place.ok(folder, &["run"]), value);
    };
    install("app", "1\n");
    package("1.1.0", 2);
    place.ok("util", &["pkg", "publish", "."]);
    install("newer", "2\n");
    assert!(place.path("home/.liyana/registry").is_dir());
    assert_eq!(place.files("home/.aic"), before);
}

/// `liyana setup` writes only below its own folder: the toolchains and the files of the user in
/// `~/.aic` stay.
#[test]
fn setup_leaves_the_folder_from_before() {
    let place = Place::new();
    let version = env!("CARGO_PKG_VERSION");
    let old = format!("home/.aic/toolchains/{version}/std/io.liy");
    place.write(&old, "module std.io;\n");
    place.write("home/.aic/notes.txt", "mine\n");
    let before = place.files("home/.aic");
    let compiler = place.path("liyana");
    support::copy_compiler(liyana().as_ref(), &compiler);
    place.write(
        "main.aic",
        &program_with("util").replace("import util.main;\n", ""),
    );
    let source = "import std.io;\nfn main() -> Int effects { io } capabilities { io } {\n    print_int(3);\n    0\n}\n";
    place.write("main.aic", source);

    let run = |arguments: &[&str], home: &[(&str, &str)]| {
        let mut command = place.command(&compiler, "", arguments);
        ok(command.envs(home.iter().map(|(name, folder)| (name, place.path(folder)))))
    };
    let std_of = |home: &str| place.path(&format!("{home}/toolchains/{version}/std"));
    run(&["setup"], &[]);
    assert_eq!(run(&["run", "main.aic"], &[]), "3\n");
    assert!(std_of("home/.liyana").is_dir());
    assert_eq!(place.files("home/.aic"), before);

    // A setting names the folder with each of its names, and the present one counts first.
    run(&["setup"], &[("AIC_HOME", "one")]);
    assert!(std_of("one").is_dir());
    run(&["setup"], &[("AIC_HOME", "two"), ("LIYANA_HOME", "three")]);
    assert!(std_of("three").is_dir());
    assert!(!place.path("two").exists());
    assert_eq!(place.files("home/.aic"), before);
}

/// A program reads its settings with both names, and `env.get` gives only what is there.
#[test]
fn a_setting_works_with_each_name() {
    let place = Place::new();
    let source = "import std.env;\nimport std.io;\nimport std.time;\nfn main() -> Int effects { env, io, time } capabilities { env, io, time } {\n    println_int(time.now_ms());\n    println_str(env.get(\"LIYANA_TEST_TIME_MS\").unwrap_or(\"none\"));\n    println_str(env.get(\"AIC_TEST_TIME_MS\").unwrap_or(\"none\"));\n    0\n}\n";
    place.write("main.aic", source);
    place.ok("", &["build", "main.aic", "-o", "program"]);
    let run = |settings: &[(&str, &str)]| {
        let mut command = place.command(&place.path("program"), "", &[]);
        ok(command.envs(settings.iter().copied()))
    };
    let (new, old) = ("LIYANA_TEST_TIME_MS", "AIC_TEST_TIME_MS");
    assert_eq!(run(&[(new, "11")]), "11\n11\nnone\n");
    assert_eq!(run(&[(old, "12")]), "12\nnone\n12\n");
    assert_eq!(run(&[(old, "12"), (new, "11")]), "11\n11\n12\n");
}

/// The compiler also reads the value of a setting with each name, and not only whether it is
/// there: `wrong` says that each place is proved.
#[test]
fn the_compiler_reads_the_value_of_a_setting_with_each_name() {
    let place = Place::new();
    let source = "import std.vec;\n\nfn at(values: Vec[Int], index: Int) -> Int {\n    values[index]\n}\nfn main() -> Int {\n    at([1], 3)\n}\n";
    place.write("main.aic", source);
    let error_of = |settings: &[(&str, &str)]| {
        let mut build = place.command(
            liyana().as_ref(),
            "",
            &["build", "main.aic", "-o", "program"],
        );
        ok(build.envs(settings.iter().copied()));
        let run = place.command(&place.path("program"), "", &[]).output();
        String::from_utf8_lossy(&run.expect("run the program").stderr).into_owned()
    };
    let (new, old) = ("LIYANA_CHECK_PROOFS", "AIC_CHECK_PROOFS");
    let message = "a proof is wrong";
    assert!(!error_of(&[(old, "1")]).contains(message));
    for settings in [vec![(new, "wrong")], vec![(old, "wrong")]] {
        let error = error_of(&settings);
        assert!(error.contains(message), "{settings:?}: {error}");
    }
    assert!(!error_of(&[(old, "wrong"), (new, "1")]).contains(message));
}

/// The checkpoints of before are the ones of the project until a folder has the new name.
#[test]
fn checkpoints_from_before_stay_in_use() {
    let place = Place::new();
    place.write("app/aic.toml", "[package]\nname = \"app\"\n");
    place.write("app/src/main.aic", "fn main() -> Int { 0 }\n");
    place.ok("app", &["checkpoint", "create"]);
    let (new, old) = (
        place.path("app/.liyana-checkpoints"),
        place.path("app/.aic-checkpoints"),
    );
    fs::rename(&new, &old).expect("rename");
    place.write("app/src/main.aic", "fn main() -> Int { 1 }\n");
    let create = place.ok("app", &["checkpoint", "create", "--json"]);
    assert!(create.contains("ckpt-"), "{create}");
    assert!(!new.exists());
    let count = fs::read_dir(&old).expect("read").flatten();
    let count = count.filter(|it| it.file_name().to_string_lossy().starts_with("ckpt-"));
    assert_eq!(count.count(), 2);
}
