//! Repository hygiene gate.
//!
//! `make ci` and `make examples-run` must leave `git status` clean. These
//! tests pin the `.gitignore` rules for every artefact the toolchain and the
//! CI scripts write inside the checkout, check that source paths stay
//! visible to git, and reject tracked build or scratch files. The last tests
//! make sure that `make check` runs every file in `tests/`, and that these
//! files start a copy of the compiler.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Returns `false` when the crate is built outside a git checkout (for
/// example from a packaged source archive), where these checks do not apply.
fn in_git_checkout(root: &Path) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

fn is_ignored(root: &Path, path: &str) -> bool {
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["check-ignore", "--quiet", "--no-index", path])
        .status()
        .expect("run git check-ignore");
    match status.code() {
        Some(0) => true,
        Some(1) => false,
        other => panic!("git check-ignore failed for {path}: {other:?}"),
    }
}

/// A path on the computer of one person works for nobody else.
#[test]
fn no_document_has_a_path_of_a_local_computer() {
    let root = repo_root();
    if !in_git_checkout(&root) {
        return;
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["grep", "-n", "-I", "-E", "/Users/|/Volumes/|file:///home/"])
        .args(["--", "*.md", "*.yml", "*.json"])
        .output()
        .expect("run git grep");
    // 1 means that nothing was found.
    let found = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "{found}");
}

/// Paths written by `aic build`, `aic test`, `aic testgen`, the example and
/// self-host scripts, editors and the OS.
const ARTEFACT_PATHS: &[&str] = &[
    "build.json",
    "examples/e7/task_cli_tooling/build.json",
    ".aic/artifacts/exe/0123/a.out",
    "examples/e6/pkg_app/.aic-cache/util-72c0fbf599bea618/aic.toml",
    "examples/e7/task_cli_tooling/.aic-cache/state.json",
    "examples/test/.aic-replay/replay.json",
    "examples/test/test_results.json",
    "examples/e7/property_framework/test_results.json",
    "examples/io/ffi_string_view_demo/native/ffi_string_view.o",
    "examples/pkg/workspace_demo/target/workspace/app_pkg/libmain.a",
    "tests/generated/case_1.aic",
    ".ci-local-bin/python3",
    "scripts/selfhost/__pycache__/parity.cpython-312.pyc",
    "tools/vscode-aic/.vscode-test/vscode-darwin-arm64/README.md",
    "tools/vscode-aic/src/test/fixtures/workspace/.vscode/launch.json",
    ".DS_Store",
    "examples/agent/.DS_Store",
    ".vscode/settings.json",
    ".codex/hooks.json",
    "graphify-out/GRAPH_REPORT.md",
    ".codex_tmp_parser_main.aic",
];

/// Source paths that must stay visible to git even though they resemble
/// ignored artefacts.
const SOURCE_PATHS: &[&str] = &[
    "src/main.rs",
    "std/io.aic",
    "examples/e6/std_smoke.aic",
    "examples/e6/pkg_app/aic.lock",
    "examples/agent/protocol_build.json",
    "tests/golden_tests.rs",
    "tests/selfhost/parity_manifest.json",
    "tools/vscode-aic/package.json",
    "tools/vscode-aic/src/extension.ts",
    "docs/reference/types.md",
    "Cargo.lock",
];

#[test]
fn toolchain_and_ci_artefacts_are_ignored() {
    let root = repo_root();
    if !in_git_checkout(&root) {
        eprintln!("skipping: {} is not a git checkout", root.display());
        return;
    }
    let missing = ARTEFACT_PATHS
        .iter()
        .filter(|path| !is_ignored(&root, path))
        .collect::<Vec<_>>();
    assert!(
        missing.is_empty(),
        ".gitignore does not cover these artefact paths: {missing:?}"
    );
}

#[test]
fn source_paths_are_not_ignored() {
    let root = repo_root();
    if !in_git_checkout(&root) {
        eprintln!("skipping: {} is not a git checkout", root.display());
        return;
    }
    let hidden = SOURCE_PATHS
        .iter()
        .filter(|path| is_ignored(&root, path))
        .collect::<Vec<_>>();
    assert!(
        hidden.is_empty(),
        ".gitignore hides these source paths: {hidden:?}"
    );
}

fn is_tracked_artefact(path: &str) -> bool {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    let segments = path.split('/').collect::<Vec<_>>();
    let dirs = &segments[..segments.len().saturating_sub(1)];
    matches!(
        file_name,
        "build.json" | "test_results.json" | ".DS_Store" | "Cargo.lock_bk" | "="
    ) || path == "out.txt"
        || file_name.ends_with(".o")
        || file_name.starts_with(".codex_tmp_")
        || dirs.iter().any(|dir| {
            matches!(
                *dir,
                ".aic" | ".aic-cache" | ".aic-replay" | "target" | "__pycache__" | "graphify-out"
            )
        })
}

#[test]
fn no_build_or_scratch_files_are_tracked() {
    let root = repo_root();
    if !in_git_checkout(&root) {
        eprintln!("skipping: {} is not a git checkout", root.display());
        return;
    }
    let output = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["ls-files", "-z"])
        .output()
        .expect("run git ls-files");
    assert!(output.status.success(), "git ls-files failed");
    let listing = String::from_utf8(output.stdout).expect("utf-8 paths");
    let tracked = listing
        .split('\0')
        .filter(|path| !path.is_empty() && is_tracked_artefact(path))
        .collect::<Vec<_>>();
    assert!(
        tracked.is_empty(),
        "build or scratch files are tracked; remove them with `git rm --cached`: {tracked:?}"
    );
}

#[test]
fn artefact_classifier_matches_expected_paths() {
    for path in [
        "build.json",
        "examples/test/test_results.json",
        "examples/io/native/demo.o",
        "examples/e6/pkg_app/.aic-cache/util-1/aic.toml",
        "examples/test/.aic-replay/a.json",
        "examples/pkg/workspace_demo/target/workspace/app_pkg/libmain.a",
        ".aic/artifacts/exe/a.out",
        "scripts/selfhost/__pycache__/x.pyc",
        "compiler/.DS_Store",
        ".codex_tmp_driver_main.aic",
        "out.txt",
        "=",
        "Cargo.lock_bk",
    ] {
        assert!(is_tracked_artefact(path), "{path} should be an artefact");
    }
    for path in [
        "examples/agent/protocol_build.json",
        "examples/io/out.txt.md",
        "docs/out.txt",
        "src/codegen/runtime/io.c",
        "std/io.aic",
        "examples/e6/pkg_app/aic.lock",
        "tests/golden/aic_cache.aic",
    ] {
        assert!(!is_tracked_artefact(path), "{path} should be source");
    }
}

/// The test files that `make check` runs, found in the text of the Makefile.
fn test_files_of_check(makefile: &str) -> BTreeSet<String> {
    let makefile = makefile.replace("\\\n", " ");
    let variables = makefile
        .lines()
        .filter_map(|line| line.split_once(" := "))
        .collect::<BTreeMap<_, _>>();
    let mut targets: BTreeMap<&str, (Vec<&str>, Vec<&str>)> = BTreeMap::new();
    let mut current = "";
    for line in makefile.lines() {
        if let Some(command) = line.strip_prefix('\t') {
            targets.entry(current).or_default().1.push(command);
        } else if let Some((name, needs)) = line.split_once(':').filter(|_| !line.contains('=')) {
            current = name.trim();
            let entry = targets.entry(current).or_default();
            entry.0.extend(needs.split_whitespace());
        }
    }
    let mut files = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut open = vec!["check"];
    while let Some(target) = open.pop() {
        if !seen.insert(target) {
            continue;
        }
        let Some((needs, commands)) = targets.get(target) else {
            continue;
        };
        open.extend(needs);
        for command in commands {
            for name in command.split("--test ").skip(1) {
                let end = name.find(|c: char| c != '_' && !c.is_ascii_alphanumeric());
                files.insert(name[..end.unwrap_or(name.len())].to_string());
            }
            for list in command.split("$(addprefix --test ,$(").skip(1) {
                let name = list.split(')').next().unwrap_or_default();
                let files_of_list = variables.get(name).copied().unwrap_or_default();
                files.extend(files_of_list.split_whitespace().map(str::to_string));
            }
        }
    }
    // What precedes the comma of `$(addprefix --test ,...)`.
    files.remove("");
    files
}

#[test]
fn make_check_runs_every_test_file() {
    let root = repo_root();
    let makefile = std::fs::read_to_string(root.join("Makefile")).expect("read Makefile");
    let in_check = test_files_of_check(&makefile);
    let present = std::fs::read_dir(root.join("tests"))
        .expect("read tests/")
        .map(|entry| entry.expect("read an entry of tests/").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .map(|path| {
            path.file_stem()
                .expect("name")
                .to_string_lossy()
                .into_owned()
        })
        .collect::<BTreeSet<_>>();
    let not_run = present.difference(&in_check).collect::<Vec<_>>();
    assert!(
        not_run.is_empty(),
        "no target of `make check` runs these files in tests/; \
         add them to one, for example to STD_AND_CLI_TESTS in the Makefile: {not_run:?}"
    );
    let missing = in_check.difference(&present).collect::<Vec<_>>();
    assert!(
        missing.is_empty(),
        "the Makefile names test files that do not exist: {missing:?}"
    );
}

/// See `support::aic` in `tests/support/mod.rs`.
#[test]
fn tests_and_the_makefile_start_a_copy_of_the_compiler() {
    let root = repo_root();
    let of_cargo = ["CARGO_BIN_EXE", "_aic"].concat();
    let mut wrong = Vec::new();
    let mut folders = vec![root.join("tests")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("read a folder of tests") {
            let path = entry.expect("read an entry of tests/").path();
            if path.is_dir() {
                // `support` makes the copy.
                if !path.ends_with("tests/support") {
                    folders.push(path);
                }
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let text = std::fs::read_to_string(&path).expect("read a test file");
                if text.contains(&of_cargo) {
                    wrong.push(path);
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "with `make -j`, a `cargo` command can replace the compiler while a test starts it; \
         use `mod support;` and `support::aic()` in {wrong:?}"
    );
    let makefile = std::fs::read_to_string(root.join("Makefile")).expect("read Makefile");
    assert!(
        !makefile.contains("target/debug/aic "),
        "use $(COPY_AIC) and \"$$aic\" in the Makefile"
    );
}

#[test]
fn test_files_are_found_through_the_targets_of_check() {
    let makefile = "\
A_TESTS := \\
\tone_tests \\
\ttwo_tests

check: build test-a
build:
\t$(CARGO) build
test-a: test-b
\t$(CARGO) test $(addprefix --test ,$(A_TESTS))$(if $(N), -- --test-threads=\"$(N)\",)
test-b:
\t$(CARGO) test --locked --test three_tests$(if $(N), -- --test-threads=\"$(N)\",)
nightly:
\t$(CARGO) test --test four_tests
";
    let found = test_files_of_check(makefile);
    assert_eq!(
        found.iter().map(String::as_str).collect::<Vec<_>>(),
        ["one_tests", "three_tests", "two_tests"]
    );
}
