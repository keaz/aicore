//! What the rename to Liyana (#768) must not break for a program of an older version.
//!
//! `tests/upgrade/workspace-0.1` is a project as `liyana` 0.1.0 reads it. Its files keep the old
//! names. `tests/upgrade/baseline.json` has the command line contract from before the rename
//! (`scripts/release/rename_baseline.py`). The names, and how long the old ones work, are in
//! `docs/compatibility-migration-policy.md`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use tempfile::{tempdir, TempDir};

mod support;

const WORKSPACE: &str = "workspace-0.1";

fn upgrade_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upgrade")
}

fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("make a folder");
    for entry in fs::read_dir(from).expect("read a folder") {
        let entry = entry.expect("an entry");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_folder(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy a file");
        }
    }
}

/// A copy of the old workspace. `aic.lock` has the name of the folder.
fn old_workspace() -> (TempDir, PathBuf) {
    let folder = tempdir().expect("tempdir");
    let workspace = folder.path().join(WORKSPACE);
    copy_folder(&upgrade_folder().join(WORKSPACE), &workspace);
    (folder, workspace)
}

/// The standard output of `liyana <args>` in `folder`. The command has to succeed.
fn output_of(folder: &Path, args: &[&str]) -> String {
    let output = Command::new(support::liyana())
        .args(args)
        .current_dir(folder)
        .output()
        .expect("run aic");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{args:?}\n{stdout}\n{stderr}");
    stdout
}

#[test]
fn a_workspace_of_the_first_release_works() {
    let (_folder, workspace) = old_workspace();
    assert_eq!(output_of(&workspace, &["check", "."]), "check: ok\n");
    output_of(&workspace, &["check", ".", "--offline"]);
    output_of(&workspace, &["build", "."]);
    // `app` has no `main` in its manifest, and `cli` names another file.
    assert_eq!(output_of(&workspace, &["run", "packages/app"]), "39\n");
    assert_eq!(output_of(&workspace, &["run", "packages/cli"]), "16\n");
    let tests = output_of(&workspace, &["test", "packages/app"]);
    assert!(tests.contains("total=1 passed=1 failed=0"), "{tests}");
}

#[test]
fn the_lock_file_of_the_first_release_stays_the_same() {
    let (_folder, workspace) = old_workspace();
    let before = fs::read_to_string(workspace.join("aic.lock")).expect("aic.lock");
    output_of(&workspace, &["lock", "."]);
    let after = fs::read_to_string(workspace.join("aic.lock")).expect("aic.lock");
    assert_eq!(after, before);
}

fn texts(list: &Value) -> BTreeSet<&str> {
    let list = list.as_array().expect("a list").iter();
    list.map(|it| it.as_str().expect("a text")).collect()
}

/// A command, a flag or a form of output can only come. One that goes needs another version
/// of the contract, and a line in `changes/`.
#[test]
fn the_contract_keeps_each_command_flag_and_exit_code() {
    let baseline = fs::read_to_string(upgrade_folder().join("baseline.json")).expect("baseline");
    let baseline: Value = serde_json::from_str(&baseline).expect("JSON");
    let old = &baseline["cli_contract"];
    let new = output_of(&upgrade_folder(), &["contract", "--json"]);
    let new: Value = serde_json::from_str(&new).expect("JSON");

    assert_eq!(new["protocol"]["name"], old["protocol"]["name"]);
    let versions = |it: &Value| -> BTreeSet<String> {
        let texts = texts(&it["protocol"]["supported_versions"]).into_iter();
        texts.map(str::to_string).collect()
    };
    assert!(versions(&new).is_superset(&versions(old)));
    for code in texts(&old["exit_codes"]) {
        assert!(new["exit_codes"][code].is_string(), "exit code {code}");
    }

    let commands = new["commands"].as_array().expect("commands");
    let old_commands = old["commands"].as_object().expect("commands");
    assert!(!old_commands.is_empty());
    for (name, old) in old_commands {
        let new = commands.iter().find(|it| it["name"] == name.as_str());
        let new = new.unwrap_or_else(|| panic!("the command `{name}` is gone"));
        for part in ["output_modes", "stable_flags"] {
            let (old, new) = (texts(&old[part]), texts(&new[part]));
            let gone: Vec<_> = old.difference(&new).collect();
            assert!(gone.is_empty(), "`{name}` has lost {gone:?} of {part}");
        }
    }
}
