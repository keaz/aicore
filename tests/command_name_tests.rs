//! The command is `liyana`. Its old name `aic` gives the same answers and says the new name on
//! standard error (`docs/compatibility-migration-policy.md`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

mod support;

const NOTICE: &str = "note: `aic` is now `liyana`; the old name works until version 1.0\n";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run(program: impl AsRef<Path>, args: &[&str]) -> Output {
    Command::new(program.as_ref())
        .args(args)
        .current_dir(repo_root())
        .output()
        .expect("run the command")
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).expect("UTF-8")
}

/// The names of the commands in a help text.
fn commands_of(help: &str) -> Vec<String> {
    let list = help.split("Commands:\n").nth(1).unwrap_or_default();
    list.lines()
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.strip_prefix("  ").filter(|it| !it.starts_with(' ')))
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help")
        .map(str::to_string)
        .collect()
}

#[test]
fn each_help_text_has_the_name_of_the_command() {
    let mut open: Vec<Vec<String>> = vec![Vec::new()];
    let mut seen = 0;
    while let Some(path) = open.pop() {
        let mut args: Vec<&str> = path.iter().map(String::as_str).collect();
        let usage = format!(
            "Usage: {}",
            [&["liyana"], args.as_slice()].concat().join(" ")
        );
        args.push("--help");
        let output = run(support::liyana(), &args);
        let help = text(&output.stdout);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {help}");
        assert!(help.contains(&usage), "{args:?} without `{usage}`: {help}");
        for old in ["AICore", "aic ", "`aic`"] {
            assert!(!help.contains(old), "{args:?} has `{old}`: {help}");
        }
        for name in commands_of(help) {
            open.push([path.as_slice(), &[name]].concat());
        }
        seen += 1;
    }
    assert!(seen > 60, "the help texts of only {seen} commands");
}

#[test]
fn the_version_and_the_contract_name_the_command() {
    let version = run(support::liyana(), &["--version"]);
    let expected = format!("liyana {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(text(&version.stdout), expected);

    let contract = run(support::liyana(), &["contract", "--json"]);
    let contract: serde_json::Value = serde_json::from_slice(&contract.stdout).expect("JSON");
    assert_eq!(contract["command"]["name"], "liyana");
    assert_eq!(
        contract["command"]["former_names"],
        serde_json::json!(["aic"])
    );
    // A program that knows the old command reads these.
    assert_eq!(contract["version"], "1.0");
    assert_eq!(contract["protocol"]["name"], "aic-compiler-json");
}

#[test]
fn the_old_name_gives_the_same_answers_and_exit_codes() {
    let cases: [(&[&str], i32); 8] = [
        (&["--version"], 0),
        (&["contract", "--json"], 0),
        (&["check", "examples/e5/hello_int.liy", "--json"], 0),
        (&["run", "examples/e5/hello_int.liy"], 0),
        (
            &["check", "examples/e4/contracts_all_returns.liy", "--json"],
            1,
        ),
        (&["check", "examples/no_such_file.aic"], 1),
        (&["check", "--no-such-flag"], 2),
        (&["no-such-command"], 2),
    ];
    for (args, code) in cases {
        let new = run(support::liyana(), args);
        let old = run(support::old_name(), args);
        assert_eq!(
            new.status.code(),
            Some(code),
            "{args:?}: {}",
            text(&new.stderr)
        );
        assert_eq!(
            old.status.code(),
            Some(code),
            "{args:?}: {}",
            text(&old.stderr)
        );
        assert_eq!(text(&old.stdout), text(&new.stdout), "{args:?}");
        let expected = format!("{NOTICE}{}", text(&new.stderr));
        assert_eq!(text(&old.stderr), expected, "{args:?}");
    }
}

/// An older installation has only one program in its folder.
#[test]
fn the_old_name_alone_says_what_is_missing() {
    let folder = tempfile::tempdir().expect("tempdir");
    let alone = folder.path().join("aic");
    support::copy_compiler(Path::new(support::old_name()), &alone);
    let output = run(&alone, &["--version"]);
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(text(&output.stdout), "");
    let message = "aic: the program `liyana` is not in the folder of `aic`: install both again\n";
    assert_eq!(text(&output.stderr), format!("{NOTICE}{message}"));

    // A folder is no program.
    fs::create_dir(folder.path().join("liyana")).expect("create a folder");
    assert_eq!(run(&alone, &["--version"]).status.code(), Some(3));
}

#[cfg(unix)]
#[test]
fn a_link_to_the_old_name_finds_the_new_one() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let folder = tempfile::tempdir().expect("tempdir");
    let link = folder.path().join("aic");
    symlink(support::old_name(), &link).expect("make a link");
    let output = run(&link, &["--version"]);
    let expected = format!("liyana {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(text(&output.stdout), expected, "{}", text(&output.stderr));

    // A `liyana` next to the link is another installation.
    let broken = folder.path().join("liyana");
    fs::write(&broken, "no program").expect("write a file");
    fs::set_permissions(&broken, fs::Permissions::from_mode(0o644)).expect("set permissions");
    let output = run(&link, &["--version"]);
    assert_eq!(text(&output.stdout), expected, "{}", text(&output.stderr));

    // An error of its start is no success.
    fs::remove_file(&link).expect("remove the link");
    support::copy_compiler(Path::new(support::old_name()), &link);
    let output = run(&link, &["--version"]);
    assert_eq!(output.status.code(), Some(3));
    assert!(
        text(&output.stderr).contains("aic: cannot start `"),
        "{}",
        text(&output.stderr)
    );
}
