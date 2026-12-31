//! Programs whose functions say in their names what the compiler proves: each place in a
//! function `yes_..` is proved, and one place in a function `no_..` is open.

use std::fs;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::{tempdir, TempDir};

use super::support;

pub fn program(text: &str) -> TempDir {
    let folder = tempdir().expect("a folder");
    fs::write(folder.path().join("main.liy"), text).expect("write the program");
    folder
}

pub fn aic(folder: &TempDir, args: &[&str], mode: Option<&str>) -> Output {
    let mut command = Command::new(support::liyana());
    command
        .args(args)
        .current_dir(folder.path())
        .env("LIYANA_BACKTRACE", "0")
        .env_remove("LIYANA_CHECK_PROOFS")
        .env_remove("AIC_CHECK_PROOFS");
    if let Some(mode) = mode {
        command.env("LIYANA_CHECK_PROOFS", mode);
    }
    command.output().expect("run liyana")
}

pub fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The functions of the program with their places.
pub fn functions(folder: &TempDir) -> Vec<(String, Vec<Value>)> {
    let args = ["check", "main.liy", "--show-checks=all", "--json"];
    let out = aic(folder, &args, None);
    let report: Value = serde_json::from_str(&stdout(&out)).expect("JSON");
    let functions = report["programs"][0]["functions"].as_array();
    let functions = functions.unwrap_or_else(|| panic!("no functions: {report}"));
    let functions = functions.iter().map(|function| {
        let name = function["key"].as_str().expect("a key").to_string();
        (name, function["places"].as_array().expect("places").clone())
    });
    functions.collect()
}

/// The names of the functions tell the answers.
#[allow(dead_code)] // Not each test file has such a program.
pub fn assert_answers(text: &str) {
    let mut seen = [0, 0];
    let mut wrong = Vec::new();
    for (name, places) in functions(&program(text)) {
        let answers = places.iter().map(|it| it["answer"].as_str());
        let answers = answers.collect::<Option<Vec<_>>>().expect("answers");
        let is_right = if name.starts_with("yes_") {
            seen[0] += 1;
            answers.iter().all(|answer| *answer == "proved")
        } else if name.starts_with("no_") {
            seen[1] += 1;
            answers.contains(&"open")
        } else {
            true
        };
        if !is_right {
            wrong.push(format!("{name}: {places:#?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let written = |start: &str| text.matches(&format!("\nfn {start}_")).count();
    assert_eq!(seen, [written("yes"), written("no")]);
}

/// The program prints the same when it checks each proof, and some of its functions panic.
/// Gives what it prints.
#[allow(dead_code)] // The same.
pub fn assert_right_in_a_run(text: &str) -> String {
    let folder = program(text);
    let [normal, checked] = [None, Some("1")].map(|mode| {
        let out = aic(&folder, &["run", "main.liy"], mode);
        let errors = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{mode:?}: {errors}");
        stdout(&out)
    });
    assert_eq!(normal, checked);
    assert!(!normal.contains(" 0 panics"), "{normal}");
    normal
}
