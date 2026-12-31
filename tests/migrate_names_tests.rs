//! `liyana migrate` gives a project of an older version its present names (`MIG005`, #776).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

const MAIN: &str = "module app.main;\nfn main() -> Int {\n    0\n}\n";

struct Project {
    _folder: TempDir,
    root: PathBuf,
}

impl Project {
    /// A folder `app` with `files`.
    fn new(files: &[(&str, &str)]) -> Self {
        let folder = tempdir().expect("tempdir");
        let root = fs::canonicalize(folder.path()).expect("a folder");
        let project = Self {
            _folder: folder,
            root: root.join("app"),
        };
        for (name, text) in files {
            project.write(name, text);
        }
        project
    }

    /// A copy of the workspace of version 0.1.0. The lock file has the name of the folder.
    fn of_first_release() -> Self {
        fn copy(from: &Path, to: &Path) {
            fs::create_dir_all(to).expect("make a folder");
            for entry in fs::read_dir(from).expect("read a folder") {
                let path = entry.expect("an entry").path();
                let name = path.file_name().expect("a name");
                let is_cache = name.to_string_lossy().ends_with("-cache");
                if path.is_dir() && !is_cache {
                    copy(&path, &to.join(name));
                } else if path.is_file() {
                    fs::copy(&path, to.join(name)).expect("copy a file");
                }
            }
        }
        let mut project = Self::new(&[]);
        project.root.set_file_name("workspace-0.1");
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upgrade/workspace-0.1");
        copy(&from, &project.root);
        project
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().expect("a parent")).expect("make a folder");
        fs::write(path, text).expect("write a file");
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.root.join(name)).unwrap_or_else(|error| panic!("{name}: {error}"))
    }

    /// All files with their texts.
    fn files(&self) -> BTreeMap<String, String> {
        fn add(root: &Path, folder: &Path, files: &mut BTreeMap<String, String>) {
            for entry in fs::read_dir(folder).expect("read a folder") {
                let path = entry.expect("an entry").path();
                if path.is_dir() && !path.is_symlink() {
                    add(root, &path, files);
                } else {
                    let name = path.strip_prefix(root).expect("inside").to_string_lossy();
                    let text = fs::read(&path).unwrap_or_default();
                    files.insert(name.into(), String::from_utf8_lossy(&text).into());
                }
            }
        }
        let mut files = BTreeMap::new();
        add(&self.root, &self.root, &mut files);
        files
    }

    fn names(&self) -> Vec<String> {
        self.files().into_keys().collect()
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(support::liyana());
        let output = command.args(args).current_dir(&self.root).output();
        output.expect("run liyana")
    }

    /// The standard output of a command that has to succeed.
    fn output(&self, args: &[&str]) -> String {
        let output = self.run(args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{args:?}: {output:?}\n{stderr}");
        String::from_utf8(output.stdout).expect("text")
    }

    /// The report of `migrate --json` with the exit code `code`.
    fn migrate(&self, args: &[&str], code: i32) -> Value {
        let output = self.run(&[&["migrate", "--json"], args].concat());
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        serde_json::from_slice(&output.stdout).expect("a report")
    }

    /// The report of a migration that must not change a file, neither now nor in a dry run.
    fn refused(&self, args: &[&str]) -> Value {
        let before = self.files();
        let planned = self.migrate(&[&["--dry-run"], args].concat(), 1);
        let report = self.migrate(args, 1);
        assert_eq!(self.files(), before);
        assert_eq!(planned["conflicts"], report["conflicts"]);
        report
    }
}

fn pairs<'v>(report: &'v Value, list: &str, keys: [&str; 2]) -> Vec<[&'v str; 2]> {
    let items = report[list].as_array().expect("a list").iter();
    let items = items.map(|item| keys.map(|key| item[key].as_str().expect("a text")));
    items.collect()
}

fn moves(report: &Value) -> Vec<[&str; 2]> {
    pairs(report, "moves", ["from", "to"])
}

fn notes<'v>(report: &'v Value, list: &str) -> Vec<[&'v str; 2]> {
    pairs(report, list, ["path", "message"])
}

fn lines(notes: &[[&str; 2]]) -> String {
    notes.iter().map(|note| note.join(": ") + "\n").collect()
}

#[test]
fn a_workspace_of_the_first_release_moves_and_does_the_same() {
    let project = Project::of_first_release();
    let behavior = |project: &Project| {
        [
            project.output(&["check", "."]),
            project.output(&["run", "packages/app"]),
            project.output(&["run", "packages/cli"]),
            project
                .output(&["test", "packages/app"])
                .replace(".liy", ".aic"),
        ]
    };
    let before = behavior(&project);
    assert_eq!(before[1..3], ["39\n", "16\n"]);

    let files = project.files();
    let plan = project.migrate(&["--dry-run"], 0);
    assert_eq!(project.files(), files);
    assert_eq!(project.migrate(&["--dry-run"], 0), plan);
    assert_eq!(
        moves(&plan),
        [
            ["aic.lock", "liyana.lock"],
            ["aic.workspace.toml", "liyana.workspace.toml"],
            ["packages/app/aic.toml", "packages/app/liyana.toml"],
            [
                "packages/app/src/app/math.aic",
                "packages/app/src/app/math.liy"
            ],
            ["packages/app/src/main.aic", "packages/app/src/main.liy"],
            [
                "packages/app/tests/math_test.aic",
                "packages/app/tests/math_test.liy"
            ],
            ["packages/cli/aic.toml", "packages/cli/liyana.toml"],
            ["packages/cli/src/start.aic", "packages/cli/src/start.liy"],
            ["packages/shapes/aic.toml", "packages/shapes/liyana.toml"],
            [
                "packages/shapes/src/shapes/area.aic",
                "packages/shapes/src/shapes/area.liy"
            ],
            [
                "packages/shapes/src/shapes/sides.aic",
                "packages/shapes/src/shapes/sides.liy"
            ],
        ]
    );
    let empty = json!([]);
    for list in ["conflicts", "manual_steps", "left_alone", "warnings"] {
        assert_eq!(plan[list], empty, "{list}");
    }

    let mut report = project.migrate(&[], 0);
    report["dry_run"] = json!(true);
    assert_eq!(report, plan);
    let present = |name: &String| !name.starts_with('.') && name.contains("aic");
    assert_eq!(project.names().iter().find(|name| present(name)), None);
    assert_eq!(behavior(&project), before);

    // The lock file is the one that `liyana lock` writes for the new names.
    let lock = project.read("liyana.lock");
    project.output(&["lock", "."]);
    assert_eq!(project.read("liyana.lock"), lock);

    let files = project.files();
    let again = project.migrate(&[], 0);
    assert_eq!(
        (&again["moves"], &again["files_changed"]),
        (&empty, &json!(0))
    );
    assert_eq!(project.files(), files);
}

#[test]
fn the_texts_that_liyana_reads_keep_what_the_user_wrote() {
    let manifest = "# our app\n[package]\nname = \"app\" # the name\n\"aic\" = \">=0.1.0\"\nmain = \"src/start.aic\" # not src/main.aic\n\n[tool]\naic = 1\nmain = \"src/start.aic\"\n";
    let project = Project::new(&[
        ("aic.toml", manifest),
        ("src/start.aic", MAIN),
        ("golden/list.aic", MAIN),
        ("golden/list.aic.golden", "error at golden/list.aic:1\n"),
        (
            ".gitignore",
            "# ours\n.aic-cache/\n/.aic-sessions\n!.aic\n.aic\n.liyana\n*.log\n",
        ),
        (".aic-checkpoints/one.json", "{}"),
        (".aic-cache/old", "a cache is made again"),
        (
            ".github/workflows/ci.yml",
            "run: |\n  aic check src/start.aic\n  aic test golden/*.aic\n",
        ),
        ("Makefile", "all:\n\tcp aic.toml out\n"),
        ("notes.txt", "The program aic is old.\n"),
    ]);
    let report = project.migrate(&[], 0);
    let expected = manifest.replacen("\"aic\"", "\"liyana\"", 1).replacen(
        "\"src/start.aic\"",
        "\"src/start.liy\"",
        1,
    );
    assert_eq!(project.read("liyana.toml"), expected);
    assert_eq!(
        project.read(".gitignore"),
        "# ours\n.liyana-cache/\n/.liyana-sessions\n!.aic\n.aic\n.liyana\n*.log\n"
    );
    assert_eq!(
        project.names(),
        [
            ".aic-cache/old",
            ".github/workflows/ci.yml",
            ".gitignore",
            ".liyana-checkpoints/one.json",
            "Makefile",
            "golden/list.liy",
            "golden/list.liy.golden",
            "liyana.toml",
            "notes.txt",
            "src/start.liy",
        ]
    );
    assert_eq!(
        notes(&report, "manual_steps"),
        [
            [
                ".github/workflows/ci.yml",
                "the lines 2 and 3 have old names of files"
            ],
            ["Makefile", "line 2 has the old name of a file"],
            [
                "golden/list.aic.golden",
                "line 1 has the old name of a file"
            ],
        ]
    );
    project.output(&["check", "."]);
}

#[test]
fn a_file_or_a_folder_moves_with_the_manifest_around_it() {
    let files = [
        (
            "aic.toml",
            "[package]\nname = \"app\"\naic = \">=0.1.0\"\nmain = \"src/main.aic\"\n",
        ),
        ("src/main.aic", MAIN),
        ("src/app/part.aic", "module app.part;\n"),
    ];
    let project = Project::new(&files);
    let report = project.migrate(&["src/main.aic"], 0);
    assert_eq!(moves(&report), [["main.aic", "main.liy"]]);
    // The key `aic` has to stay: an older version reads this manifest as long as its name is old.
    let manifest = files[0].1.replace("src/main.aic", "src/main.liy");
    assert_eq!(project.read("aic.toml"), manifest);
    assert!(project.root.join("src/app/part.aic").is_file());
    project.output(&["check", "."]);

    let project = Project::new(&files);
    let report = project.migrate(&["src"], 0);
    let expected = [["app/part.aic", "app/part.liy"], ["main.aic", "main.liy"]];
    assert_eq!(moves(&report), expected);
    assert_eq!(project.read("aic.toml"), manifest);
    let report = project.migrate(&["."], 0);
    assert_eq!(moves(&report), [["aic.toml", "liyana.toml"]]);
    project.output(&["check", "."]);
}

#[test]
fn a_dependency_that_moves_gets_its_checksum_in_the_lock_file() {
    let project = Project::new(&[
        (
            "main/aic.toml",
            "[package]\nname = \"main\"\n[dependencies]\npart = { path = \"../part\" }\n",
        ),
        ("main/src/main.aic", MAIN),
        (
            "part/aic.toml",
            "[package]\nname = \"part\"\nmain = \"src/part.aic\"\n",
        ),
        (
            "part/src/part.aic",
            "module part;\npub fn one() -> Int { 1 }\n",
        ),
    ]);
    project.output(&["lock", "main"]);
    project.migrate(&[], 0);
    let name = ["main/liyana.lock", "main/aic.lock"]
        .into_iter()
        .find(|name| project.root.join(name).is_file())
        .expect("a lock file");
    let lock = project.read(name);
    project.output(&["check", "main"]);
    project.output(&["lock", "main"]);
    assert_eq!(project.read(name), lock);
}

#[test]
fn nothing_changes_when_a_present_name_is_taken() {
    let project = Project::new(&[
        (
            "aic.toml",
            "[package]\nname = \"app\"\nliyana = \"1\"\naic = \"1\"\n",
        ),
        ("liyana.toml", "[package]\nname = \"other\"\n"),
        ("src/main.aic", MAIN),
        ("src/main.liy", "// of the user\n"),
        ("src/other.aic", "module app.other;\n"),
    ]);
    let report = project.refused(&["."]);
    let conflicts = notes(&report, "conflicts");
    let paths: Vec<_> = conflicts.iter().map(|note| note[0]).collect();
    assert_eq!(paths, ["aic.toml", "aic.toml", "src/main.aic"]);
    let texts = lines(&conflicts);
    for part in [
        "`liyana.toml` is there already",
        "has the keys `liyana` and `aic`",
        "`src/main.liy` is there already",
    ] {
        assert!(texts.contains(part), "{part}\n{texts}");
    }
}

#[cfg(unix)]
#[test]
fn a_link_to_a_file_that_moves_is_a_conflict() {
    use std::os::unix::fs::symlink;

    let project = Project::new(&[("src/main.aic", MAIN)]);
    symlink("main.aic", project.root.join("src/start.aic")).expect("link");
    let report = project.refused(&["."]);
    let conflicts = notes(&report, "conflicts");
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    assert!(conflicts[0][1].contains("a link to `src/main.aic`"));
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_moved_stops_the_migration() {
    use std::os::unix::fs::PermissionsExt;

    let project = Project::new(&[
        ("aic.toml", "[package]\nname = \"app\"\naic = \">=0.1.0\"\n"),
        ("src/main.aic", MAIN),
        ("src/locked/part.aic", "module app.part;\n"),
    ]);
    let before = project.files();
    let locked = project.root.join("src/locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).expect("chmod");
    let output = project.run(&["migrate"]);
    let is_root = fs::write(locked.join("probe"), "").is_ok();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("chmod");
    if is_root {
        return;
    }
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no file is changed"), "{stderr}");
    assert_eq!(project.files(), before);
}

#[test]
fn an_interrupted_run_is_taken_back_first() {
    // The state after the first two of three steps.
    let journal = json!({
        "schema_version": 1,
        "steps": [
            { "write": { "path": "aic.toml", "before": "[package]\nname = \"app\"\naic = \">=0.1.0\"\n", "after": "[package]\nname = \"app\"\nliyana = \">=0.1.0\"\n" } },
            { "move": { "from": "aic.toml", "to": "liyana.toml" } },
            { "move": { "from": "src/main.aic", "to": "src/main.liy" } },
        ],
    });
    let project = Project::new(&[
        (
            "liyana.toml",
            "[package]\nname = \"app\"\nliyana = \">=0.1.0\"\n",
        ),
        ("src/main.aic", MAIN),
        (".liyana-migration", &journal.to_string()),
    ]);
    let before = project.files();
    let planned = project.migrate(&["--dry-run"], 1);
    assert_eq!(project.files(), before);
    let conflicts = lines(&notes(&planned, "conflicts"));
    assert!(
        conflicts.contains("an earlier run was interrupted"),
        "{conflicts}"
    );

    // Also from a folder below the one of the journal.
    let report = project.migrate(&["src"], 0);
    assert_eq!(moves(&report), [["main.aic", "main.liy"]]);
    assert_eq!(project.names(), ["aic.toml", "src/main.liy"]);
    assert_eq!(report["warnings"].as_array().map(Vec::len), Some(1));

    // The change of a user after the interruption is not lost.
    let project = Project::new(&[
        ("liyana.toml", "[package]\nname = \"changed\"\n"),
        ("src/main.aic", MAIN),
        (".liyana-migration", &journal.to_string()),
    ]);
    let output = project.run(&["migrate"]);
    assert_eq!(output.status.code(), Some(3), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("has another text now"), "{stderr}");
    assert!(project
        .files()
        .values()
        .any(|text| text.contains("\"changed\"")));
    assert!(project.root.join(".liyana-migration").is_file());
}

#[test]
fn what_belongs_to_somebody_else_stays() {
    let part = "[package]\nname = \"part\"\n";
    let project = Project::new(&[
        ("aic.toml", "[package]\nname = \"app\"\n"),
        ("src/main.aic", MAIN),
        ("vendor/part/.git/HEAD", "ref: refs/heads/main\n"),
        ("vendor/part/aic.toml", part),
        ("node_modules/part/src/part.aic", MAIN),
        ("target/part.aic", MAIN),
        ("../outside/aic.toml", part),
    ]);
    #[cfg(unix)]
    std::os::unix::fs::symlink("../outside", project.root.join("linked")).expect("link");
    let outside = project.root.join("../outside/aic.toml");
    let report = project.migrate(&[], 0);
    let expected = [
        ["aic.toml", "liyana.toml"],
        ["src/main.aic", "src/main.liy"],
    ];
    assert_eq!(moves(&report), expected);
    let mut left = vec![["vendor/part", "a repository of its own"]];
    if cfg!(unix) {
        left.insert(0, ["linked", "a link to a folder outside of the project"]);
    }
    assert_eq!(notes(&report, "left_alone"), left);
    assert_eq!(fs::read_to_string(outside).expect("the file outside"), part);
    for name in [
        "vendor/part/aic.toml",
        "node_modules/part/src/part.aic",
        "target/part.aic",
    ] {
        assert!(project.root.join(name).is_file(), "{name}");
    }
}

#[test]
fn keep_names_only_changes_texts() {
    let old = MAIN.replace("    0", "    let now = std.time.now();\n    0");
    let project = Project::new(&[
        ("aic.toml", "[package]\nname = \"app\"\naic = \">=0.1.0\"\n"),
        ("src/main.aic", &old),
    ]);
    let report = project.migrate(&["--keep-names"], 0);
    assert_eq!(report["moves"], json!([]));
    assert_eq!(project.names(), ["aic.toml", "src/main.aic"]);
    assert_eq!(
        project.read("src/main.aic"),
        old.replace("now()", "now_ms()")
    );
    assert!(project.read("aic.toml").contains("aic = "));

    let text = project.output(&["migrate", "--dry-run"]);
    let lines = [
        "migration: scanned=2 changed=1 edits=1 high-risk=0 moves=2 dry-run=true",
        "  aic.toml -> liyana.toml",
        "  src/main.aic -> src/main.liy",
    ];
    for line in lines {
        assert!(text.lines().any(|found| found == line), "{line}\n{text}");
    }
}

#[test]
fn a_package_from_a_registry_stays() {
    let part = "[package]\nname = \"part\"\nmain = \"src/part.aic\"\n";
    let manifest = "[package]\nname = \"app\"\n\n[dependencies]\npart = { path = \"deps/part\", resolved_version = \"1.0.0\", source_provenance = \"registry=/r;index=/r/part.json\" }\nown = { path = \"deps/own\" }\n";
    let project = Project::new(&[
        ("aic.toml", manifest),
        ("src/main.aic", MAIN),
        ("deps/part/aic.toml", part),
        ("deps/part/src/part.aic", "module part;\n"),
        ("deps/own/aic.toml", "[package]\nname = \"own\"\n"),
    ]);
    project.output(&["lock", "."]);
    let report = project.migrate(&[], 0);
    let left = [["deps/part", "a package from a registry"]];
    assert_eq!(notes(&report, "left_alone"), left);
    assert_eq!(project.read("deps/part/aic.toml"), part);
    assert!(project.root.join("deps/own/liyana.toml").is_file());

    // The lock file still has the checksum of both.
    let lock = project.read("liyana.lock");
    project.output(&["check", "."]);
    project.output(&["lock", "."]);
    assert_eq!(project.read("liyana.lock"), lock);
}

#[test]
fn a_checkpoint_is_the_way_back() {
    let project = Project::of_first_release();
    let files = project.files();
    project.output(&["checkpoint", "create"]);
    project.migrate(&[], 0);
    project.output(&["checkpoint", "restore", "ckpt-0001"]);
    let mut restored = project.files();
    restored.retain(|name, _| !name.starts_with(".liyana-"));
    assert_eq!(restored, files);
}
