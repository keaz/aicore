//! Repository hygiene gate.
//!
//! `make ci` and `make examples-run` must leave `git status` clean. These
//! tests pin the `.gitignore` rules for every artefact the toolchain and the
//! CI scripts write inside the checkout, check that source paths stay
//! visible to git, and reject tracked build or scratch files. Other tests
//! make sure that `make check` runs every file in `tests/`, that these
//! files start a copy of the compiler, and that the records of the port of
//! the compiler have the parts that other pages name.

use std::collections::BTreeSet;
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

/// Paths written by `liyana build`, `liyana test`, `liyana testgen`, the scripts,
/// editors and the OS.
const ARTEFACT_PATHS: &[&str] = &[
    "build.json",
    "examples/e7/task_cli_tooling/build.json",
    ".liyana/artifacts/exe/0123/a.out",
    ".aic/artifacts/exe/0123/a.out",
    "examples/e6/pkg_app/.liyana-cache/util-72c0fbf599bea618/liyana.toml",
    "examples/e6/pkg_app/.aic-cache/util-72c0fbf599bea618/aic.toml",
    "examples/e7/task_cli_tooling/.aic-cache/state.json",
    "examples/test/.aic-replay/replay.json",
    "examples/test/test_results.json",
    "examples/e7/property_framework/test_results.json",
    "examples/io/ffi_string_view_demo/native/ffi_string_view.o",
    "examples/pkg/workspace_demo/target/workspace/app_pkg/libmain.a",
    "tests/generated/case_1.liy",
    ".ci-local-bin/python3",
    "scripts/port/__pycache__/equal.cpython-312.pyc",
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
    "std/io.liy",
    "examples/e6/std_smoke.liy",
    "examples/e6/pkg_app/liyana.lock",
    "examples/agent/protocol_build.json",
    "tests/golden_tests.rs",
    "tests/port/corpus.json",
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
            matches!(*dir, "target" | "__pycache__" | "graphify-out")
                || liyana::project_files::is_of_tool(dir)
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
        "examples/e6/pkg_app/.liyana-cache/util-1/liyana.toml",
        "examples/e6/pkg_app/.aic-cache/util-1/aic.toml",
        "examples/test/.aic-replay/a.json",
        "examples/pkg/workspace_demo/target/workspace/app_pkg/libmain.a",
        ".aic/artifacts/exe/a.out",
        "scripts/port/__pycache__/x.pyc",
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
        "std/io.liy",
        "examples/e6/pkg_app/liyana.lock",
        "tests/golden/aic_cache.liy",
    ] {
        assert!(!is_tracked_artefact(path), "{path} should be source");
    }
}

/// The test files that `make check` runs, from the commands that `make` would start.
fn test_files_of_check(root: &Path) -> BTreeSet<String> {
    let output = Command::new("make")
        .args(["--dry-run", "check"])
        .current_dir(root)
        // `make` gives its own options to the tests that it starts.
        .env_remove("MAKEFLAGS")
        .env_remove("MFLAGS")
        .env_remove("MAKELEVEL")
        .output()
        .expect("run make --dry-run check");
    assert!(
        output.status.success(),
        "make --dry-run check: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .split("--test ")
        .skip(1)
        .map(|command| {
            command
                .chars()
                .take_while(|c| *c == '_' || c.is_ascii_alphanumeric())
                .collect()
        })
        .collect()
}

#[test]
fn make_check_runs_every_test_file() {
    let root = repo_root();
    let in_check = test_files_of_check(&root);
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
        "`make test-std-and-cli` runs the files in tests/ that no other target names. The Makefile \
         names these files, but only in targets outside of `make check`: {not_run:?}"
    );
    let missing = in_check.difference(&present).collect::<Vec<_>>();
    assert!(
        missing.is_empty(),
        "the Makefile names test files that do not exist: {missing:?}"
    );
}

/// See `support::liyana` in `tests/support/mod.rs`.
#[test]
fn tests_and_the_makefile_start_a_copy_of_the_compiler() {
    let root = repo_root();
    let of_cargo = ["CARGO_BIN_EXE", "_liyana"].concat();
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
         use `mod support;` and `support::liyana()` in {wrong:?}"
    );
    let makefile = std::fs::read_to_string(root.join("Makefile")).expect("read Makefile");
    assert!(
        !makefile.contains("target/debug/liyana "),
        "use $(COPY_LIYANA) and \"$$liyana\" in the Makefile"
    );
}

/// The functions and modules of the library that tests use and that get no source: they work
/// on a result, on a name or on numbers. The last ones get sources that the corpus of the
/// port does not have (`docs/selfhost/port-plan.md`).
const LIBRARY_WITHOUT_SOURCES: &[&str] = &[
    "ast",
    "ast::contract_clauses",
    "checks::program_checks",
    "codegen",
    "codegen::compile_with_clang",
    "codegen::compile_with_clang_artifact",
    "codegen::compile_with_clang_artifact_with_options",
    "codegen::emit_llvm",
    "codegen::emit_llvm_with_resolution_and_options",
    "conformance::load_catalog",
    "contracts::check_with_solver",
    "contracts::trial::check_by_running",
    "contracts::trial::run_without_arguments",
    "contracts::verify_static",
    "cost",
    "cost::analyze",
    "cost::calls::unknown_callbacks",
    "cost::runtime",
    "diag_fixes::apply_safe_fixes",
    "diag_fixes::apply_text_edits",
    "diag_fixes::collect_safe_fix_plan",
    "diagnostic_catalog::parse_catalog",
    "diagnostic_catalog::program_of",
    "diagnostic_catalog::split_cells",
    "diagnostic_codes::is_registered",
    "diagnostic_explain::explain",
    "diagnostics::attach_line_columns",
    "diagnostics::offset_to_line_col",
    "docgen::generate_docs",
    "driver::diagnostics_pretty",
    "driver::has_errors",
    "driver::sort_and_cap_diagnostics",
    "execution_matrix::load_definition",
    "formatter::format_program",
    "ir",
    "ir_builder::build",
    // One expression of an f-string, and the test has the whole program too.
    "json_text::to_indented",
    "lexer::lex_template_expression",
    "lexer::template_expressions",
    "metrics::apply_thresholds",
    "metrics::resolve_thresholds",
    "package_registry::install",
    "package_workflow::compute_package_checksum_for_path",
    "perf_gate::baseline_for_target",
    "perf_gate::build_trend_report",
    "perf_gate::host_target_label",
    "perf_gate::load_budget",
    "perf_gate::load_target_baselines",
    "perf_gate::write_report",
    "perf_gate::write_trend_report",
    "project::init_project",
    "project_files::is_of_tool",
    "resolver",
    "resolver::resolve",
    "source_files::names_of",
    "source_files::with_other_ending",
    "telemetry::read_events",
    "type_names",
    "type_names::separate",
    "typecheck::check",
    "unused_analysis::analyze_unused_warnings",
    "unused_analysis::unused_variables",
    // Random programs and changes of files by a generator: #693.
    "differential::run_randomized_roundtrip",
    "fuzzing::load_corpus",
    "fuzzing::release_gate_ok",
    "fuzzing::replay_regressions",
    "fuzzing::run_seeded_fuzz",
    "fuzzing::write_crash_repro_artifacts",
    "parser::parse_with_stats",
    // Reads files of the repository, which are in the corpus without a test.
    "perf_gate::run_perf_gate",
];

/// The paths of a `use` tree or of an expression, without `liyana::`.
fn paths_of_library(text: &str) -> BTreeSet<String> {
    fn expand(prefix: &str, tree: &str, paths: &mut BTreeSet<String>) {
        let Some(open) = tree.find('{') else {
            let name = tree.split(" as ").next().unwrap_or(tree).trim();
            let path = format!("{prefix}{name}");
            paths.insert(path.strip_suffix("::self").unwrap_or(&path).to_string());
            return;
        };
        let prefix = format!("{prefix}{}", tree[..open].trim());
        let inner = &tree[open + 1..tree.rfind('}').expect("the end of a `use` tree")];
        let mut depth = 0;
        let parts = inner.split(|c| {
            depth += i32::from(c == '{') - i32::from(c == '}');
            c == ',' && depth == 0
        });
        for part in parts.filter(|part| !part.trim().is_empty()) {
            expand(&prefix, part.trim(), paths);
        }
    }
    let mut paths = BTreeSet::new();
    for (at, name) in text.match_indices("liyana::") {
        let before = &text[..at];
        if before.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '"') {
            continue;
        }
        let rest = &text[at + name.len()..];
        let is_use = before.trim_end().ends_with("use");
        let end = match is_use {
            true => rest.find(';'),
            false => rest.find(|c: char| !c.is_alphanumeric() && c != '_' && c != ':'),
        };
        expand("", &rest[..end.unwrap_or(rest.len())], &mut paths);
    }
    // Types and constants begin with a capital letter.
    let of_function = |path: &String| {
        let mut parts = path.split("::");
        parts.all(|part| part.starts_with(|c: char| c.is_ascii_lowercase() || c == '*'))
    };
    paths.into_iter().filter(of_function).collect()
}

#[test]
fn tests_compile_with_the_functions_that_record_the_source() {
    let mut wrong = Vec::new();
    for entry in std::fs::read_dir(repo_root().join("tests")).expect("read tests/") {
        let path = entry.expect("read an entry of tests/").path();
        // This file has the paths only as texts.
        let is_test_file = path.extension().is_some_and(|extension| extension == "rs");
        if is_test_file && !path.ends_with("repo_hygiene_tests.rs") {
            let text = std::fs::read_to_string(&path).expect("read a test file");
            let paths = paths_of_library(&text);
            let unknown = paths
                .iter()
                .filter(|path| !LIBRARY_WITHOUT_SOURCES.contains(&path.as_str()));
            wrong.extend(unknown.map(|it| format!("{}: liyana::{it}", path.display())));
        }
    }
    assert!(
        wrong.is_empty(),
        "each source that a test compiles is an input of the port. Use the function of the same \
         name in `support::library` (tests/support/library.rs), or add it there. When it gets \
         no source, add it to `LIBRARY_WITHOUT_SOURCES`:\n{}",
        wrong.join("\n")
    );
}

/// Which test is the first one changes with each run, so the corpus would change too.
#[test]
fn work_for_all_tests_of_a_file_is_recorded_for_none_of_them() {
    let shared = ["Once", "Lock"].concat();
    let lazy = ["Lazy", "Lock"].concat();
    let mut wrong = Vec::new();
    for entry in
        std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")).expect("tests")
    {
        let path = entry.expect("a file").path();
        if path.extension().is_none_or(|it| it != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("read a test file");
        let is_shared = |line: &&str| {
            line.trim_start().starts_with("static ")
                && (line.contains(&shared) || line.contains(&lazy))
                // A lock does no work.
                && !line.contains("Mutex<()>")
        };
        let count = text.lines().filter(is_shared).count();
        if count > text.matches("corpus::for_all_tests(").count() {
            wrong.push(path.display().to_string());
        }
    }
    assert!(
        wrong.is_empty(),
        "a value that the first test makes for all tests of a file needs \
         `support::corpus::for_all_tests`:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn the_paths_of_the_library_are_found_in_each_form() {
    let source = "use liyana::driver::{\n    self, has_errors, FrontendOutput};\n\
                  use liyana::{ir, cost::{calls::unknown, Settings}, parser::parse as p};\n\
                  fn f() { liyana::lexer::lex(\"\", \"\"); liyana::ir::Program::new(); }\n\
                  use support::library::driver::build;\n";
    let expected = [
        "cost::calls::unknown",
        "driver",
        "driver::has_errors",
        "ir",
        "lexer::lex",
        "parser::parse",
    ];
    assert_eq!(
        paths_of_library(source).into_iter().collect::<Vec<_>>(),
        expected
    );
}

/// The rules for two compilers are in these records, and each issue and each agent needs them.
#[test]
fn the_records_of_the_port_have_the_parts_that_others_name() {
    let root = repo_root();
    let read = |page: &str| {
        std::fs::read_to_string(root.join(page)).unwrap_or_else(|error| panic!("{page}: {error}"))
    };
    let decision = "docs/selfhost/port-decision.md";
    let plan = "docs/selfhost/port-plan.md";
    for (page, parts) in [
        (
            decision,
            &[
                "Status: Accepted",
                "(port-plan.md)",
                "## Milestones",
                "## What Must Be Ready First",
                "## When The Port Stops",
                "## Changing The Decision",
            ][..],
        ),
        (
            plan,
            &[
                "Status: Accepted",
                "(port-decision.md)",
                "## Numbers Of The Gates",
                "## A Change That Touches Both Compilers",
            ],
        ),
        ("docs/selfhost/scope-decision.md", &["(port-decision.md)"]),
        (
            "docs/selfhost/README.md",
            &["(port-decision.md)", "(port-plan.md)"],
        ),
        ("AGENTS.md", &[plan]),
        // The error for a removed value of `--compiler-mode` names the record.
        ("src/main.rs", &[decision]),
        (".github/ISSUE_TEMPLATE/roadmap-task.md", &[plan]),
    ] {
        let text = read(page);
        for part in parts {
            assert!(text.contains(part), "{page} misses {part:?}");
        }
    }
}

/// The Rust compiler is the only one for programs until the port is done (`port-decision.md`).
#[test]
fn no_document_offers_the_compiler_in_aicore_for_programs() {
    let root = repo_root();
    if !in_git_checkout(&root) {
        return;
    }
    let listed = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["ls-files", "*.md", "Makefile", "src/*.rs", ".github/*"])
        .output()
        .expect("list files");
    assert!(listed.status.success());
    let files = String::from_utf8(listed.stdout).expect("utf-8 paths");
    assert!(files.lines().any(|file| file == "docs/selfhost/README.md"));
    let mut wrong = Vec::new();
    for file in files.lines() {
        let Ok(text) = std::fs::read_to_string(root.join(file)) else {
            continue;
        };
        for (index, line) in text.lines().enumerate() {
            let line = line
                .to_lowercase()
                .replace('`', "")
                .replace("self-hosted", "self-host")
                .replace("unsupported", "");
            for claim in [
                "supported self-host",
                "production self-host",
                "self-host compiler is supported",
                "self-host compiler as a supported",
                "supported compiler path",
                "release-grade self-host",
                "liyanac is supported",
                "liyanac builds every program",
            ] {
                if line.contains(claim) {
                    wrong.push(format!("{file}:{}: {claim}", index + 1));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
