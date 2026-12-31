//! Sources with the ending `.liy`, those with the old ending `.aic`, and folders with both.
//! `docs/compatibility-migration-policy.md` has the rules.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::{tempdir, TempDir};

mod support;

type Files<'f> = &'f [(&'f str, &'f str)];

const APP: &str = "[package]\nname = \"app\"\n";
const MAIN: &str = "module app.main;\nimport std.io;\nimport app.math;\n\
                    fn main() -> Int effects { io } capabilities { io } {\n    \
                    print_int(math.twice(21));\n    0\n}\n";
const MATH: &str = "module app.math;\npub fn twice(x: Int) -> Int { x + x }\n";
/// The same module with another meaning: an old copy that somebody forgot.
const OLD_MATH: &str = "module app.math;\npub fn twice(x: Int) -> Int { x }\n";

fn project(files: Files) -> TempDir {
    let folder = tempdir().expect("tempdir");
    for (name, text) in files {
        let file = folder.path().join(name);
        fs::create_dir_all(file.parent().expect("parent")).expect("folder");
        fs::write(file, text).expect("write");
    }
    folder
}

fn liyana(folder: &Path, arguments: &[&str]) -> Output {
    let mut command = Command::new(support::liyana());
    let command = command.args(arguments).current_dir(folder);
    command.output().expect("run liyana")
}

fn text(output: &Output) -> String {
    let all = [&output.stdout[..], &output.stderr[..]].concat();
    String::from_utf8_lossy(&all).into_owned()
}

/// The diagnostics of `liyana check --json`.
fn diagnostics(folder: &Path, input: &str) -> Vec<Value> {
    let output = liyana(folder, &["check", input, "--json"]);
    let found = serde_json::from_slice(&output.stdout);
    found.unwrap_or_else(|_| panic!("{}", text(&output)))
}

/// The message, the help and the file of the only diagnostic, which is `code`.
fn only(folder: &Path, input: &str, code: &str) -> (String, String, String) {
    let found = diagnostics(folder, input);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0]["code"], code, "{found:#?}");
    let text = |value: &Value| value.as_str().expect("a text").to_string();
    let help = found[0]["help"].as_array().expect("help").iter();
    let help: Vec<_> = help.map(text).collect();
    (
        text(&found[0]["message"]),
        help.join("\n"),
        text(&found[0]["spans"][0]["file"]),
    )
}

#[test]
fn each_layout_finds_the_file_of_a_module() {
    let start = format!("{APP}main = \"src/start.liy\"\n");
    let layouts: &[(&str, &str, Files)] = &[
        (
            "a file",
            "main.liy",
            &[("main.liy", MAIN), ("app/math.liy", MATH)],
        ),
        (
            "a folder without a manifest",
            ".",
            &[("src/main.liy", MAIN), ("src/app/math.liy", MATH)],
        ),
        (
            "a package",
            ".",
            &[
                ("aic.toml", APP),
                ("src/main.liy", MAIN),
                ("src/app/math.liy", MATH),
            ],
        ),
        (
            "a module next to `src`",
            ".",
            &[
                ("aic.toml", APP),
                ("src/main.liy", MAIN),
                ("app/math.liy", MATH),
            ],
        ),
        (
            "a module in a file with another name",
            ".",
            &[
                ("aic.toml", APP),
                ("src/main.liy", MAIN),
                ("src/parts/sums.liy", MATH),
            ],
        ),
        (
            "a main file with a name of its own",
            ".",
            &[
                ("aic.toml", &start),
                ("src/start.liy", MAIN),
                ("src/app/math.liy", MATH),
            ],
        ),
        (
            "a new main file and an old module",
            ".",
            &[
                ("aic.toml", APP),
                ("src/main.liy", MAIN),
                ("src/app/math.aic", MATH),
            ],
        ),
        (
            "an old main file and a new module",
            ".",
            &[
                ("aic.toml", APP),
                ("src/main.aic", MAIN),
                ("src/app/math.liy", MATH),
            ],
        ),
        (
            "only old files",
            ".",
            &[
                ("aic.toml", APP),
                ("src/main.aic", MAIN),
                ("src/app/math.aic", MATH),
            ],
        ),
    ];
    for (layout, input, files) in layouts {
        let folder = project(files);
        let folder = folder.path();
        assert_eq!(diagnostics(folder, input), [0; 0], "{layout}");
        let run = liyana(folder, &["run", input]);
        assert_eq!(text(&run), "42\n", "{layout}");
        let build = liyana(folder, &["build", input, "--output", "program"]);
        assert!(build.status.success(), "{layout}: {}", text(&build));
        let program = Command::new(folder.join("program")).output();
        assert_eq!(text(&program.expect("run the program")), "42\n", "{layout}");
    }
}

/// `liyana build` and others use the main file of the working folder.
#[test]
fn a_command_without_a_path_finds_the_main_file() {
    for ending in ["liy", "aic"] {
        let main = format!("src/main.{ending}");
        let folder = project(&[("aic.toml", APP), (&main, "fn main() -> Int {\n    0\n}\n")]);
        for arguments in [
            &["check"][..],
            &["ast", "--json"],
            &["build", "--output", "program"],
            &["fmt", "--check"],
            &["run"],
        ] {
            let output = liyana(folder.path(), arguments);
            assert!(
                output.status.success(),
                "{main} {arguments:?}: {}",
                text(&output)
            );
        }
    }
    let empty = project(&[]);
    let output = text(&liyana(empty.path(), &["build"]));
    assert!(
        output.contains("no file or folder `src/main.liy`"),
        "{output}"
    );
}

#[test]
fn packages_and_workspaces_can_have_different_endings() {
    let app = "[package]\nname = \"app\"\n\n[dependencies]\nshop = { path = \"../shop\" }\n";
    let main = MAIN.replace("app.math", "shop.math");
    let math = MATH.replace("app.math", "shop.math");
    for (of_app, of_shop) in [("liy", "liy"), ("liy", "aic"), ("aic", "liy")] {
        let folder = project(&[
            (
                "aic.workspace.toml",
                "[workspace]\nmembers = [\"app\", \"shop\"]\n",
            ),
            ("app/aic.toml", app),
            (&format!("app/src/main.{of_app}"), &main),
            ("shop/aic.toml", "[package]\nname = \"shop\"\n"),
            (&format!("shop/src/main.{of_shop}"), "module shop.main;\n"),
            (&format!("shop/src/shop/math.{of_shop}"), &math),
        ]);
        let folder = folder.path();
        for arguments in [
            &["lock"][..],
            &["check"],
            &["build", "."],
            &["check", "app", "--offline"],
        ] {
            let output = liyana(folder, arguments);
            assert!(output.status.success(), "{arguments:?}: {}", text(&output));
        }
        assert_eq!(text(&liyana(folder, &["run", "app"])), "42\n");
        let lock = fs::read_to_string(folder.join("aic.lock")).expect("read the lock file");
        assert!(lock.contains(&format!("\"src/main.{of_app}\"")), "{lock}");
        assert!(lock.contains(&format!("\"src/main.{of_shop}\"")), "{lock}");

        // The lock file has a checksum over the sources of both kinds.
        let changed = folder.join(format!("shop/src/shop/math.{of_shop}"));
        fs::write(changed, math.replace("x + x", "x * 2")).expect("change the package");
        let output = liyana(folder, &["check", "app"]);
        assert_eq!(output.status.code(), Some(1), "{}", text(&output));
        assert!(text(&output).contains("E2107"), "{}", text(&output));
    }
}

#[test]
fn a_file_with_both_endings_is_one_error_with_both_paths() {
    let cases: &[(Files, &str, &str)] = &[
        (
            &[
                ("aic.toml", APP),
                ("src/main.liy", MAIN),
                ("src/main.aic", MAIN),
                ("src/app/math.liy", MATH),
            ],
            "src/main.liy",
            "src/main.aic",
        ),
        (
            &[
                ("aic.toml", APP),
                ("src/main.liy", MAIN),
                ("src/app/math.liy", MATH),
                ("src/app/math.aic", OLD_MATH),
            ],
            "src/app/math.liy",
            "src/app/math.aic",
        ),
        // The search through the whole project finds these.
        (
            &[
                ("aic.toml", APP),
                ("src/main.aic", MAIN),
                ("src/parts/sums.liy", MATH),
                ("src/parts/sums.aic", OLD_MATH),
            ],
            "src/parts/sums.liy",
            "src/parts/sums.aic",
        ),
        // Two modules in them do not help: nobody sees which file is meant.
        (
            &[
                ("aic.toml", APP),
                ("src/main.liy", MAIN),
                ("src/app/math.liy", MATH),
                ("src/app/math.aic", "module app.sums;\n"),
            ],
            "src/app/math.liy",
            "src/app/math.aic",
        ),
    ];
    for (files, new, old) in cases {
        let folder = project(files);
        let folder = folder.path();
        let (message, help, file) = only(folder, ".", "E2105");
        assert!(message.contains(&format!("{new}`")), "{message}");
        assert!(message.contains(&format!("{old}`")), "{message}");
        assert!(
            help.contains("delete the one that is out of date"),
            "{help}"
        );
        assert!(file.ends_with(old), "{file}");
        for command in ["build", "run"] {
            let output = liyana(folder, &[command, "."]);
            assert_eq!(output.status.code(), Some(1), "{command} {new}");
            assert!(text(&output).contains("E2105"), "{}", text(&output));
        }

        fs::remove_file(folder.join(old)).expect("delete the old file");
        assert_eq!(text(&liyana(folder, &["run", "."])), "42\n");
    }
}

#[test]
fn one_module_with_two_endings_in_two_folders_is_an_error() {
    let folder = project(&[
        ("aic.toml", APP),
        ("src/main.liy", MAIN),
        ("app/math.aic", OLD_MATH),
        ("src/app/math.liy", MATH),
    ]);
    let (message, help, file) = only(folder.path(), "src/main.liy", "E2105");
    assert_eq!(message, "duplicate module declaration 'app.math'");
    assert!(file.ends_with("src/app/math.liy"), "{file}");
    assert!(help.contains("app/math.aic; delete the file"), "{help}");
}

/// A link gives one file both names, for example while other tools still want the old one.
#[cfg(unix)]
#[test]
fn a_link_to_the_same_file_is_no_second_file() {
    let folder = project(&[
        ("aic.toml", APP),
        ("src/main.liy", MAIN),
        ("src/app/math.liy", MATH),
    ]);
    let link = folder.path().join("src/app/math.aic");
    std::os::unix::fs::symlink("math.liy", link).expect("link");
    assert_eq!(diagnostics(folder.path(), "src/main.liy"), [0; 0]);
    assert_eq!(text(&liyana(folder.path(), &["run", "."])), "42\n");
}

#[test]
fn a_missing_file_names_the_one_with_the_other_ending() {
    let old = format!("{APP}main = \"src/main.aic\"\n");
    let folder = project(&[
        ("aic.toml", &old),
        ("src/main.liy", MAIN),
        ("src/app/math.liy", MATH),
    ]);
    let (message, help, file) = only(folder.path(), ".", "E2131");
    assert_eq!(message, "the package has no file `src/main.aic`");
    assert_eq!(
        help,
        "`src/main.liy` is there: write `main = \"src/main.liy\"` in `[package]`"
    );
    assert!(file.ends_with("aic.toml"), "{file}");

    let (message, help, _) = only(folder.path(), "src/main.aic", "E2131");
    assert_eq!(message, "there is no file or folder `src/main.aic`");
    assert_eq!(help, "`src/main.liy` is there: name this file");
}

/// Files that a search leaves out declare the module, and so does no other one.
#[test]
fn a_search_leaves_out_what_is_no_source_of_the_project() {
    let folder = project(&[
        ("aic.toml", APP),
        ("src/main.liy", MAIN),
        ("src/app/._math.liy", MATH),
        ("src/app/math.liy.bak", MATH),
        ("src/app/math.LIY.txt", MATH),
        ("src/app/math.liyana", MATH),
        ("src/.old/math.liy", MATH),
        ("target/math.liy", MATH),
        ("node_modules/math/math.liy", MATH),
    ]);
    let (message, _, file) = only(folder.path(), ".", "E2100");
    assert_eq!(message, "cannot resolve import 'app.math'");
    assert!(file.ends_with("src/main.liy"), "{file}");
}

/// A package without a main file: each of its sources is checked, with both endings.
#[test]
fn a_library_has_each_source_checked() {
    let folder = project(&[
        ("aic.toml", APP),
        ("src/app/math.liy", MATH),
        (
            "src/app/wrong.liy",
            "module app.wrong;\npub fn a() -> Int { \"1\" }\n",
        ),
        (
            "src/app/old.aic",
            "module app.old;\npub fn a() -> Int { \"1\" }\n",
        ),
    ]);
    let found = diagnostics(folder.path(), ".");
    let files = found.iter().map(|it| it["spans"][0]["file"].as_str());
    let mut names: Vec<_> = files
        .map(|file| file.expect("a file").rsplit('/').next().expect("a name"))
        .collect();
    names.dedup();
    assert_eq!(names, ["old.aic", "wrong.liy"], "{found:#?}");
}
