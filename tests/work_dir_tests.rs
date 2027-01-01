//! A command removes its temporary folders, however it ends.
//!
//! Every test gives `liyana` a temporary folder of its own and looks what is left.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::{tempdir, TempDir};

mod support;

const GOOD: &str = "import std.io;

fn main() -> Int effects { io } capabilities { io } {
    print_int(42);
    0
}
";
const WRONG_TYPE: &str = "fn main() -> Int { \"text\" }\n";
const PANICS: &str = "fn main() -> Int effects { panic } {
    panic(\"on purpose\");
    0
}
";

/// The linker finds no function with this name.
const DOES_NOT_LINK: &str = "extern \"C\" fn no_library_has_this() -> Int effects { };

fn main() -> Int {
    unsafe { no_library_has_this() }
}
";

struct Project {
    root: TempDir,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let root = tempdir().expect("project");
        fs::create_dir(root.path().join("tmp")).expect("temporary folder");
        for (name, text) in files {
            let file = root.path().join(name);
            fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
            fs::write(file, text).expect("write file");
        }
        Self { root }
    }

    fn command<S: AsRef<OsStr>>(&self, args: &[S]) -> Command {
        let mut command = Command::new(support::liyana());
        command
            .args(args)
            .current_dir(self.root.path())
            .env("TMPDIR", self.root.path().join("tmp"))
            .env("TMP", self.root.path().join("tmp"));
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run aic")
    }

    /// The folders of `liyana` that are left. Other programs, such as `xcrun`,
    /// keep files of their own there.
    fn left(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        collect(&self.root.path().join("tmp"), &mut found);
        collect(&self.root.path().join(".liyana-cache"), &mut found);
        found
    }

    fn assert_ends(&self, args: &[&str], code: i32) {
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:#?}");
        assert_eq!(self.left(), Vec::<PathBuf>::new(), "after {args:?}");
    }
}

/// Finds the folders with a number at the end, which only one command uses.
fn collect(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).into_iter().flatten() {
        let path = entry.expect("entry").path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with("liyana-") && name.ends_with(|last: char| last.is_ascii_digit()) {
            found.push(path);
        } else if path.is_dir() {
            collect(&path, found);
        }
    }
}

#[test]
fn run_and_build_remove_their_folders() {
    let project = Project::new(&[
        ("good.liy", GOOD),
        ("wrong.liy", WRONG_TYPE),
        ("panics.liy", PANICS),
        ("does_not_link.liy", DOES_NOT_LINK),
    ]);
    project.assert_ends(&["run", "good.liy"], 0);
    project.assert_ends(&["run", "good.liy", "--check-leaks"], 0);
    project.assert_ends(&["run", "good.liy", "--profile"], 0);
    project.assert_ends(&["run", "wrong.liy"], 1);
    project.assert_ends(&["run", "wrong.liy", "--profile"], 1);
    project.assert_ends(&["run", "panics.liy"], 1);
    for artifact in ["exe", "obj", "lib"] {
        let output = format!("out/{artifact}");
        project.assert_ends(
            &["build", "good.liy", "--artifact", artifact, "-o", &output],
            0,
        );
    }
    project.assert_ends(&["build", "good.liy", "--debug-info", "-o", "out/debug"], 0);
    project.assert_ends(&["build", "wrong.liy", "-o", "out/wrong"], 1);
    project.assert_ends(&["build", "does_not_link.liy", "-o", "out/program"], 3);
    fs::create_dir_all(project.root.path().join("out/folder")).expect("folder");
    project.assert_ends(&["build", "good.liy", "-o", "out/folder"], 1);
}

#[test]
fn tests_remove_their_folders() {
    let tests = "import std.io;

#[test]
fn passes() -> () { assert_eq(1, 1); }

#[test]
fn fails() -> () { assert_eq(1, 2); }

#[property(iterations = 2)]
fn holds(n: Int) -> () { assert_eq(n, n); }

#[property(iterations = 2)]
fn never_holds(n: Int) -> () { assert_eq(n, n + 1); }
";
    let not_typed = "#[test]\nfn wrong() -> () { let n: Int = \"text\"; }\n";
    let harness = [
        ("cases/run-pass/good.liy", "// expect: 42\n"),
        ("cases/run-pass/other.liy", "// expect: 41\n"),
    ]
    .map(|(name, expected)| (name, format!("{expected}{GOOD}")));
    let mut files = vec![("cases/suite.liy", tests), ("cases/wrong.liy", not_typed)];
    files.extend(harness.iter().map(|(name, text)| (*name, text.as_str())));

    let project = Project::new(&files);
    project.assert_ends(&["test", "cases"], 1);
    // In a package the folders are in its cache.
    files.push((
        "liyana.toml",
        "[package]\nname = \"demo\"\nmain = \"src/main.liy\"\n",
    ));
    files.push(("src/main.liy", GOOD));
    let package = Project::new(&files);
    package.assert_ends(&["test", "cases"], 1);
    assert!(package.root.path().join(".liyana-cache/harness").is_dir());
}

#[test]
fn a_test_folder_stays_on_request() {
    let project = Project::new(&[(
        "cases/suite.liy",
        "#[test]\nfn passes() -> () { assert_eq(1, 1); }\n",
    )]);
    let output = project
        .command(&["test", "cases"])
        .env("LIYANA_TEST_KEEP_HARNESS", "1")
        .output()
        .expect("run aic");
    assert_eq!(output.status.code(), Some(0), "{output:#?}");
    let left = project.left();
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].join("test_case.liy").is_file());
}

#[cfg(unix)]
fn wait_until(case: &str, done: impl Fn() -> bool) {
    use std::time::{Duration, Instant};

    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(60), "{case}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Ctrl-C and a time limit reach `liyana` and the programs that it started, but
/// not the shell that removes the folder. Nobody can catch `KILL`.
#[cfg(unix)]
#[test]
fn an_interrupted_command_removes_its_folders() {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::CommandExt;

    let project = Project::new(&[
        (
            "waits.liy",
            "import std.fs;
import std.time;

fn main() -> Int effects { fs, time } capabilities { fs, time } {
    let _ = write_text(\"started\", \"\");
    sleep_ms(120000);
    0
}
",
        ),
        (
            "slow-clang",
            "#!/bin/sh
case \"$*\" in
  *main.ll*) : > started; exec sleep 120 ;;
  *) exec clang \"$@\" ;;
esac
",
        ),
    ]);
    let slow_clang = project.root.path().join("slow-clang");
    fs::set_permissions(&slow_clang, fs::Permissions::from_mode(0o755)).expect("permissions");

    for (signal, target, during_build) in [
        ("INT", "group", false),
        ("TERM", "aic", false),
        ("KILL", "group", false),
        ("INT", "group", true),
        ("KILL", "group", true),
    ] {
        let case = format!("{signal} to {target}, during build: {during_build}");
        let mut command = project.command(&["run", "waits.liy"]);
        if during_build {
            command.env("LIYANA_CLANG", &slow_clang);
        }
        let mut run = command.process_group(0).spawn().expect("run aic");
        // The program, or the compiler in its place, writes this file.
        let marker = project.root.path().join("started");
        wait_until(&case, || marker.exists());
        fs::remove_file(&marker).expect("remove marker");
        assert_eq!(project.left().len(), 1, "{case}");

        let id = match target {
            "group" => format!("-{}", run.id()),
            _ => run.id().to_string(),
        };
        let killed = Command::new("kill")
            .args(["-s", signal, "--", &id])
            .status()
            .expect("run kill");
        assert!(killed.success(), "{case}");
        run.wait().expect("wait for aic");

        wait_until(&case, || project.left().is_empty());
    }
}

/// The program started before the shell that stops it, and `liyana test` had no such shell.
#[cfg(unix)]
#[test]
fn a_program_ends_with_a_killed_command() {
    let project = Project::new(&[
        (
            "waits.liy",
            "import std.time;

fn main() -> Int effects { time } capabilities { time } {
    sleep_ms(120000);
    0
}
",
        ),
        (
            "tests/waits.liy",
            "import std.time;

#[test]
fn waits() -> () effects { time } capabilities { time } { sleep_ms(120000); }
",
        ),
    ]);
    let folder = project.root.path().to_string_lossy().into_owned();
    let is_running = || {
        let output = Command::new("ps").args(["-axo", "args="]).output();
        let output = output.expect("run ps");
        let commands = String::from_utf8_lossy(&output.stdout);
        // The arguments of `liyana` and of the compiler do not start with the folder.
        let mut commands = commands
            .lines()
            .map(|line| line.trim_start_matches("/private"));
        commands.any(|command| command.starts_with(folder.trim_start_matches("/private")))
    };
    for args in [["run", "waits.liy"], ["test", "tests"]] {
        for signal in ["KILL", "TERM"] {
            let case = format!("{signal} to {args:?}");
            let mut aic = project.command(&args).spawn().expect("run aic");
            wait_until(&case, is_running);
            let killed = Command::new("kill")
                .args(["-s", signal, &aic.id().to_string()])
                .status()
                .expect("run kill");
            assert!(killed.success(), "{case}");
            aic.wait().expect("wait for aic");
            wait_until(&case, || !is_running());
        }
    }
}
