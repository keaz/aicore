//! `--propagate-exit-code` of `liyana run` (#538), and the optimization level of `liyana run`
//! and `liyana test` (#543).

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use liyana::telemetry::read_events;
use serde_json::Value;
use tempfile::{tempdir, TempDir};

mod support;

struct Project(TempDir);

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let folder = tempdir().expect("tempdir");
        for (file, text) in files {
            fs::write(folder.path().join(file), text).expect("write file");
        }
        Self(folder)
    }

    fn path(&self, file: &str) -> PathBuf {
        self.0.path().join(file)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(support::liyana());
        command.args(args).current_dir(self.0.path());
        command.env("LIYANA_TELEMETRY_PATH", self.path("events.jsonl"));
        command
    }

    fn aic(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run aic")
    }

    /// The levels at which clang compiled something since the last call.
    fn levels(&self) -> Vec<String> {
        let file = self.path("events.jsonl");
        let events = read_events(&file).expect("read events");
        fs::remove_file(file).expect("remove events");
        let events = events.into_iter();
        let compiled = events.filter(|it| it.phase.as_deref() == Some("clang_compile"));
        let levels = compiled.map(|it| it.attrs["opt_level"].as_str().expect("level").into());
        levels.collect()
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Ends as its argument says.
const ENDS: &str = r#"import std.env;
import std.io;
import std.string;
import std.vec;
extern "C" fn abort() -> () effects { };
fn main() -> Int effects { env, io, panic } capabilities { env, io } {
    println_str("runs");
    match vec.get(env.args(), 1) {
        Some("panic") => panic("no"),
        Some("abort") => unsafe { abort() },
        Some("exit") => env.exit(5i32),
        Some("claims") => eprint_str("liyana run: signal 9 ended the program\n"),
        _ => (),
    };
    3
}
"#;

#[test]
fn a_run_can_end_with_the_exit_code_of_the_program() {
    let project = Project::new(&[
        ("ends.liy", ENDS),
        ("good.liy", "fn main() -> Int { 0 }\n"),
        ("large.liy", "fn main() -> Int { 255 }\n"),
    ]);
    // On Unix, `abort` ends the program with signal 6.
    let after_abort = if cfg!(unix) { 134 } else { 3 };
    let cases = [
        (&["good.liy"][..], 0),
        (&["large.liy"], 255),
        (&["ends.liy"], 3),
        (&["ends.liy", "--release"], 3),
        (&["ends.liy", "--profile"], 3),
        (&["ends.liy", "--check-leaks"], 3),
        (&["ends.liy", "--", "exit"], 5),
        (&["ends.liy", "--", "claims"], 3),
        (&["ends.liy", "--", "panic"], 1),
        (&["ends.liy", "--", "abort"], after_abort),
        (&["ends.liy", "--profile", "--", "abort"], after_abort),
    ];
    for (args, code) in cases {
        let output = project.aic(&[&["run"], args].concat());
        // Without the option, all failures of a program look the same.
        let expected = i32::from(code != 0);
        assert_eq!(output.status.code(), Some(expected), "{args:?}: {output:?}");
        let without = stderr(&output);
        let is_claim = args.contains(&"claims");
        assert_eq!(
            without.contains("liyana run:"),
            is_claim,
            "{args:?}: {without}"
        );

        let output = project.aic(&[&["run", "--propagate-exit-code"], args].concat());
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        let text = stderr(&output);
        assert!(!text.contains("is from `liyana`"), "{args:?}: {text}");
        if cfg!(unix) {
            let is_signal = text.contains("liyana run: signal 6 ended the program");
            assert_eq!(is_signal, args.contains(&"abort"), "{args:?}: {text}");
        }
    }
}

#[test]
fn a_failure_of_aic_does_not_look_like_an_exit_code_of_the_program() {
    let project = Project::new(&[
        ("typed.liy", "fn main() -> Int { \"text\" }\n"),
        (
            "linked.liy",
            "extern \"C\" fn not_in_any_library() -> Int effects { };\nfn main() -> Int { unsafe { not_in_any_library() } }\n",
        ),
        ("good.liy", "fn main() -> Int { 0 }\n"),
        ("policy.json", "no policy"),
    ]);
    let cases = [
        (&["typed.liy"][..], 1),
        (&["typed.liy", "--profile"], 1),
        (&["linked.liy"], 3),
        (&["missing.liy"], 1),
        (&["good.liy", "--profile", "--check-leaks"], 2),
        (&["good.liy", "--profile", "--system-allocator"], 2),
        (&["good.liy", "--sandbox-config", "policy.json"], 3),
        (&["good.liy", "--profile", "--profile-output", "."], 3),
    ];
    for (args, code) in cases {
        let line = format!("liyana run: exit code {code} is from `liyana`, not from the program\n");
        for (option, count) in [(&[][..], 0), (&["--propagate-exit-code"], 1)] {
            let output = project.aic(&[&["run"], option, args].concat());
            assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
            let text = stderr(&output);
            assert_eq!(text.matches(&line).count(), count, "{args:?}: {text}");
        }
    }
}

const TESTS: &str = "#[test] fn holds() { assert_eq(1, 1); }
#[property(iterations = 4)] fn never_holds(n: Int) { assert_eq(n, n + 1); }
";

#[test]
fn a_run_has_the_level_of_its_options() {
    let project = Project::new(&[("ends.liy", ENDS), ("good.liy", "fn main() -> Int { 0 }\n")]);
    let cases = [
        (&[][..], "O1"),
        (&["-O1"], "O1"),
        // A program of another level never stays for the next run.
        (&["-O0"], "O0"),
        (&["--release"], "O2"),
        (&["--release", "-O3"], "O3"),
        (&["--opt-level", "o1", "--release"], "O1"),
        (&["-O1", "--profile"], "O1"),
        (&["-O1", "--check-leaks"], "O1"),
        (&["--check-leaks"], "O0"),
        (&["--count-memory"], "O0"),
        (&["--profile"], "O1"),
        // It checks nothing, so the program has the code of a normal build.
        (&["--system-allocator"], "O1"),
        (&["--release", "--system-allocator"], "O2"),
    ];
    for (options, level) in cases {
        let output = project.aic(&[&["run", "ends.liy"], options].concat());
        assert_eq!(output.stdout, b"runs\n", "{options:?}: {output:?}");
        assert_eq!(project.levels(), [level], "{options:?}");
    }
    let build = |options: &[&str], parts: &str| {
        let mut command = project.command(&["build", "good.liy", "-o", "good"]);
        command.args(options).env("LIYANA_BUILD_PARTS", parts);
        let output = command.output().expect("run aic");
        assert!(output.status.success(), "{options:?}: {output:?}");
        project.levels()
    };
    assert_eq!(build(&[], "1"), ["O1"]);
    assert_eq!(build(&["--debug-info"], "1"), ["O0"]);
    // As a large program.
    assert_eq!(build(&[], "4"), ["O0"]);
    assert_eq!(build(&["-O1"], "4"), ["O1"]);
    for command in ["run", "test", "build"] {
        for level in ["-O4", "-O", "-Os", "--opt-level=fast"] {
            let output = project.aic(&[command, "good.liy", level]);
            assert_eq!(output.status.code(), Some(2), "{command} {level}");
        }
    }
}

#[test]
fn a_test_run_names_its_level_and_a_replay_keeps_it() {
    let project = Project::new(&[("tests.liy", TESTS)]);
    let test = |options: &[&str]| {
        let args = [&["test", "tests.liy", "--json", "--seed", "3"], options].concat();
        let output = project.aic(&args);
        assert_eq!(output.status.code(), Some(1), "{options:?}: {output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).expect("report");
        // One program for the tests, and one for the properties.
        let level = report["opt_level"].as_str().expect("level").to_string();
        let of_clang = if level == "debug" { "O1" } else { &level };
        assert_eq!(project.levels(), [of_clang; 2]);
        (level, report)
    };
    let (level, plain) = test(&[]);
    assert_eq!(level, "debug");
    let (level, optimized) = test(&["-O1"]);
    assert_eq!(level, "O1");
    assert_eq!(test(&["--release"]).0, "O2");
    // The values of the property are the same, and the replay is another one.
    assert_eq!(plain["cases"], optimized["cases"]);
    let id = |report: &Value| {
        report["replay"]["replay_id"]
            .as_str()
            .expect("id")
            .to_string()
    };
    assert_ne!(id(&plain), id(&optimized));

    let id = id(&optimized);
    let (level, again) = test(&["--replay", &id]);
    assert_eq!(level, "O1");
    assert_eq!(again["cases"], optimized["cases"]);
    assert_eq!(test(&["--replay", &id, "-O0"]).0, "O0");
    let of_plain = plain["replay"]["replay_id"].as_str().expect("id");
    assert_eq!(test(&["--replay", of_plain]).0, "debug");
    assert_eq!(test(&["--replay", &id, "--release"]).0, "O2");

    let results = fs::read_to_string(project.path(".liyana-cache/test/test_results.json"));
    let results: Value = serde_json::from_str(&results.expect("results")).expect("JSON");
    assert_eq!(results["opt_level"], "O2");

    let output = project.aic(&["test", "tests.liy", "-O1"]);
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let first = text.lines().next();
    assert_eq!(
        first,
        Some("liyana test: total=2 passed=1 failed=1 level=O1")
    );
}

/// A program that expects a value from a fixture has the level too.
#[test]
fn a_fixture_has_the_level_of_the_command() {
    let project = Project::new(&[]);
    fs::create_dir(project.path("run-pass")).expect("folder");
    let fixture = "// expect: 7\nimport std.io;\nfn main() -> Int effects { io } capabilities { io } { print_int(7); 0 }\n";
    fs::write(project.path("run-pass/seven.liy"), fixture).expect("fixture");
    let output = project.aic(&["test", ".", "--mode", "run-pass", "-O1"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(project.levels(), ["O1"]);
}
