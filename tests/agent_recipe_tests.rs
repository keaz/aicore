use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

mod support;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn recipe_docs() -> Vec<PathBuf> {
    vec![
        repo_root().join("docs/agent-recipes/feature-loop.md"),
        repo_root().join("docs/agent-recipes/bugfix-loop.md"),
        repo_root().join("docs/agent-recipes/refactor-loop.md"),
        repo_root().join("docs/agent-recipes/diagnostics-loop.md"),
    ]
}

fn rest_guide_doc() -> PathBuf {
    repo_root().join("docs/agent-recipes/rest-services.md")
}

fn tutorial_agent_steps_path() -> PathBuf {
    repo_root().join("docs/tutorial/agent-steps.json")
}

fn std_api_index_doc() -> PathBuf {
    repo_root().join("docs/std-api/index.md")
}

fn std_api_machine_readable_doc() -> PathBuf {
    repo_root().join("docs/std-api/machine-readable.md")
}

fn vscode_extension_manifest_path() -> PathBuf {
    repo_root().join("tools/vscode-aic/package.json")
}

fn vscode_snippets_path() -> PathBuf {
    repo_root().join("tools/vscode-aic/snippets/aic.json")
}

fn vscode_extension_source_path() -> PathBuf {
    repo_root().join("tools/vscode-aic/src/extension.ts")
}

fn vscode_syntax_grammar_path() -> PathBuf {
    repo_root().join("tools/vscode-aic/syntaxes/aic.tmLanguage.json")
}

fn vscode_extension_ci_workflow_path() -> PathBuf {
    repo_root().join(".github/workflows/ci.yml")
}

fn vscode_extension_test_runner_path() -> PathBuf {
    repo_root().join("tools/vscode-aic/src/test/runTest.ts")
}

fn vscode_extension_test_suite_path() -> PathBuf {
    repo_root().join("tools/vscode-aic/src/test/suite/extension.test.ts")
}

fn vscode_extension_mock_lsp_path() -> PathBuf {
    repo_root().join("tools/vscode-aic/src/test/fixtures/mockAicLsp.ts")
}

fn vscode_extension_readme_path() -> PathBuf {
    repo_root().join("tools/vscode-aic/README.md")
}

fn vscode_extension_changelog_path() -> PathBuf {
    repo_root().join("tools/vscode-aic/CHANGELOG.md")
}

fn vscode_extension_ignore_path() -> PathBuf {
    repo_root().join("tools/vscode-aic/.vscodeignore")
}

fn vscode_extension_icon_path() -> PathBuf {
    repo_root().join("tools/vscode-aic/assets/icon.png")
}

fn vscode_extension_publish_workflow_path() -> PathBuf {
    repo_root().join(".github/workflows/vscode-extension-publish.yml")
}

fn extract_docs_test_commands(doc: &str) -> Vec<(bool, String)> {
    let mut commands = Vec::new();
    let mut in_block = false;
    for raw in doc.lines() {
        let line = raw.trim();
        if line == "<!-- docs-test:start -->" {
            in_block = true;
            continue;
        }
        if line == "<!-- docs-test:end -->" {
            in_block = false;
            continue;
        }
        if !in_block || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("! ") {
            commands.push((true, rest.trim().to_string()));
        } else {
            commands.push((false, line.to_string()));
        }
    }
    commands
}

fn extract_tagged_lines(doc: &str, start_marker: &str, end_marker: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut in_block = false;
    for raw in doc.lines() {
        let line = raw.trim();
        if line == start_marker {
            in_block = true;
            continue;
        }
        if line == end_marker {
            in_block = false;
            continue;
        }
        if !in_block || line.is_empty() || line.starts_with('#') {
            continue;
        }
        lines.push(line.to_string());
    }
    lines
}

fn run_docs_test_command(doc_path: &Path, command: &str) -> std::process::Output {
    let root = repo_root();
    let mut parts = command.split_whitespace().collect::<Vec<_>>();
    assert!(!parts.is_empty(), "empty command in {}", doc_path.display());
    let binary = parts.remove(0);
    assert_eq!(
        binary,
        "aic",
        "docs-test command must start with `aic` in {}: {}",
        doc_path.display(),
        command
    );

    Command::new(support::aic())
        .args(parts)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute '{}': {err}", command))
}

fn run_docs_test_commands(doc_path: &Path, commands: &[(bool, String)]) {
    for (expect_failure, command) in commands {
        let output = run_docs_test_command(doc_path, command);
        let ok = output.status.success();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if *expect_failure {
            assert!(
                !ok,
                "expected docs-test command to fail in {}:\n  {}\nstdout:\n{}\nstderr:\n{}",
                doc_path.display(),
                command,
                stdout,
                stderr
            );
        } else {
            assert!(
                ok,
                "expected docs-test command to pass in {}:\n  {}\nstdout:\n{}\nstderr:\n{}",
                doc_path.display(),
                command,
                stdout,
                stderr
            );
        }
    }
}

fn read_png_dimensions(path: &Path) -> (u32, u32) {
    let bytes =
        fs::read(path).unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
    assert!(
        bytes.len() >= 24,
        "PNG file {} is too small to contain IHDR",
        path.display()
    );
    assert_eq!(
        &bytes[0..8],
        b"\x89PNG\r\n\x1a\n",
        "{} is not a PNG signature",
        path.display()
    );
    assert_eq!(
        &bytes[12..16],
        b"IHDR",
        "{} missing IHDR chunk",
        path.display()
    );
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (width, height)
}

const REQUIRED_TUTORIAL_CHAPTERS: &[(u32, &str, &str)] = &[
    (1, "01-hello-world", "docs/tutorial/01-hello-world.md"),
    (
        2,
        "02-types-and-variables",
        "docs/tutorial/02-types-and-variables.md",
    ),
    (3, "03-functions", "docs/tutorial/03-functions.md"),
    (4, "04-control-flow", "docs/tutorial/04-control-flow.md"),
    (
        5,
        "05-structs-and-enums",
        "docs/tutorial/05-structs-and-enums.md",
    ),
    (6, "06-generics", "docs/tutorial/06-generics.md"),
    (7, "07-error-handling", "docs/tutorial/07-error-handling.md"),
    (
        8,
        "08-effects-and-contracts",
        "docs/tutorial/08-effects-and-contracts.md",
    ),
    (
        9,
        "09-modules-and-packages",
        "docs/tutorial/09-modules-and-packages.md",
    ),
    (10, "10-io", "docs/tutorial/10-io.md"),
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TutorialAgentSteps {
    schema_version: u32,
    format: String,
    ordering: String,
    chapters: Vec<TutorialChapter>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TutorialChapter {
    chapter_number: u32,
    chapter_id: String,
    chapter_file: String,
    example_files: Vec<String>,
    steps: Vec<TutorialStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TutorialStep {
    step_id: String,
    action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    section: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expect_exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expect_stdout_contains: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    assertion: Option<String>,
}

fn output_dir_from_command(command: &str) -> Option<PathBuf> {
    let parts = command.split_whitespace().collect::<Vec<_>>();
    for (idx, token) in parts.iter().enumerate() {
        if *token == "--output" {
            return parts.get(idx + 1).map(PathBuf::from);
        }
        if let Some(value) = token.strip_prefix("--output=") {
            return Some(PathBuf::from(value));
        }
    }
    None
}

fn modules_from_api_json(path: &Path) -> Vec<String> {
    let raw = fs::read_to_string(path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
    let json: Value = serde_json::from_str(&raw)
        .unwrap_or_else(|err| panic!("failed to parse {} as JSON: {err}", path.display()));
    assert_eq!(
        json.get("schema_version").and_then(Value::as_u64),
        Some(1),
        "unexpected schema version in {}",
        path.display()
    );
    json.get("modules")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("missing modules array in {}", path.display()))
        .iter()
        .filter_map(|module| module.get("module").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

fn snippet_body_text(snippet: &Value) -> String {
    match snippet.get("body") {
        Some(Value::String(line)) => line.to_string(),
        Some(Value::Array(lines)) => lines
            .iter()
            .map(|line| {
                line.as_str()
                    .unwrap_or_else(|| panic!("snippet body line must be a string: {line:?}"))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => panic!("snippet body must be string or array of strings, got {other:?}"),
    }
}

fn assert_step_shape(step: &TutorialStep, chapter_file: &str) {
    match step.action.as_str() {
        "read_chapter" => {
            assert_eq!(
                step.target.as_deref(),
                Some(chapter_file),
                "read_chapter target must point to chapter file"
            );
            assert!(
                step.section
                    .as_deref()
                    .map(|value| !value.trim().is_empty())
                    .unwrap_or(false),
                "read_chapter section must be non-empty"
            );
            assert!(
                step.command.is_none(),
                "read_chapter must not include command"
            );
            assert!(
                step.expect_exit_code.is_none(),
                "read_chapter must not include expect_exit_code"
            );
            assert!(
                step.expect_stdout_contains.is_none(),
                "read_chapter must not include expect_stdout_contains"
            );
            assert!(
                step.assertion.is_none(),
                "read_chapter must not include assertion"
            );
        }
        "run_command" => {
            let command = step
                .command
                .as_deref()
                .unwrap_or_else(|| panic!("run_command missing command field"));
            assert!(
                command.starts_with("aic "),
                "run_command must invoke aic, got '{}'",
                command
            );
            assert!(
                step.expect_exit_code.is_some(),
                "run_command must include expect_exit_code"
            );
            assert!(step.target.is_none(), "run_command must not include target");
            assert!(
                step.section.is_none(),
                "run_command must not include section"
            );
            assert!(
                step.assertion.is_none(),
                "run_command must not include assertion"
            );
            if let Some(stdout) = &step.expect_stdout_contains {
                assert!(
                    !stdout.is_empty() && stdout.iter().all(|entry| !entry.trim().is_empty()),
                    "expect_stdout_contains must be non-empty when present"
                );
            }
        }
        "verify_concept" => {
            assert!(
                step.assertion
                    .as_deref()
                    .map(|value| !value.trim().is_empty())
                    .unwrap_or(false),
                "verify_concept must include non-empty assertion"
            );
            assert!(
                step.target.is_none(),
                "verify_concept must not include target"
            );
            assert!(
                step.section.is_none(),
                "verify_concept must not include section"
            );
            assert!(
                step.command.is_none(),
                "verify_concept must not include command"
            );
            assert!(
                step.expect_exit_code.is_none(),
                "verify_concept must not include expect_exit_code"
            );
            assert!(
                step.expect_stdout_contains.is_none(),
                "verify_concept must not include expect_stdout_contains"
            );
        }
        action => panic!("unsupported tutorial action '{}'", action),
    }
}

#[test]
fn recipe_docs_have_required_sections_and_protocol_refs() {
    for doc_path in recipe_docs() {
        let text = fs::read_to_string(&doc_path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", doc_path.display()));
        assert!(
            text.contains("## Protocol Example"),
            "missing protocol section in {}",
            doc_path.display()
        );
        assert!(
            text.contains("## Fallback Behavior"),
            "missing fallback section in {}",
            doc_path.display()
        );
        assert!(
            text.contains("examples/agent/protocol_") || text.contains("aic contract --json"),
            "missing protocol fixture references in {}",
            doc_path.display()
        );
        let commands = extract_docs_test_commands(&text);
        assert!(
            !commands.is_empty(),
            "missing docs-test command block in {}",
            doc_path.display()
        );
    }
}

#[test]
fn recipe_docs_tests_are_executable() {
    let root = repo_root();
    fs::create_dir_all(root.join("target/agent-recipes")).expect("mkdir target/agent-recipes");

    for doc_path in recipe_docs() {
        let text = fs::read_to_string(&doc_path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", doc_path.display()));
        for (expect_failure, command) in extract_docs_test_commands(&text) {
            run_docs_test_commands(&doc_path, &[(expect_failure, command)]);
        }
    }
}

#[test]
fn docs_recipe_directory_contains_expected_files() {
    let root = repo_root();
    for path in [
        "docs/agent-recipes/README.md",
        "docs/agent-recipes/feature-loop.md",
        "docs/agent-recipes/bugfix-loop.md",
        "docs/agent-recipes/refactor-loop.md",
        "docs/agent-recipes/diagnostics-loop.md",
    ] {
        assert!(
            Path::new(&root.join(path)).is_file(),
            "missing recipe doc {}",
            path
        );
    }
}

#[test]
fn rest_guide_has_required_sections_and_policy() {
    let doc_path = rest_guide_doc();
    let text = fs::read_to_string(&doc_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", doc_path.display()));
    for required in [
        "## 1. Non-Negotiable Delivery Rules",
        "## 2. Architecture Map",
        "## 3. Where To Change What",
        "## 4. Deterministic End-To-End Workflow",
        "## 5. Diagnostics Cookbook (REST-Focused)",
        "## 6. Runnable REST Example Set",
        "## 7. Agent Task Checklist (Issue Closure Gate)",
    ] {
        assert!(
            text.contains(required),
            "missing section '{}' in {}",
            required,
            doc_path.display()
        );
    }
    assert!(
        text.contains("Do not ship stubs/placeholders/dummy"),
        "missing no-stub policy in {}",
        doc_path.display()
    );
    assert!(
        text.contains("make ci"),
        "missing make ci verification gate in {}",
        doc_path.display()
    );
    assert!(
        text.contains("AGENTS.md"),
        "missing AGENTS.md alignment in {}",
        doc_path.display()
    );
}

#[test]
fn rest_guide_references_existing_paths_and_ci_examples() {
    let root = repo_root();
    let doc_path = rest_guide_doc();
    let text = fs::read_to_string(&doc_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", doc_path.display()));

    let paths = extract_tagged_lines(
        &text,
        "<!-- rest-guide:paths:start -->",
        "<!-- rest-guide:paths:end -->",
    );
    assert!(
        !paths.is_empty(),
        "missing path references in {}",
        doc_path.display()
    );
    for rel in paths {
        assert!(
            root.join(&rel).exists(),
            "guide path does not exist: {}",
            rel
        );
    }

    let examples = extract_tagged_lines(
        &text,
        "<!-- rest-guide:examples:start -->",
        "<!-- rest-guide:examples:end -->",
    );
    assert!(
        examples.len() >= 4,
        "expected at least 4 guide examples in {}",
        doc_path.display()
    );

    let ci_script = fs::read_to_string(root.join("scripts/ci/examples.sh"))
        .expect("read scripts/ci/examples.sh");
    let mut categories = Vec::new();
    for entry in examples {
        let mut parts = entry.split_whitespace();
        let category = parts.next().unwrap_or("");
        let path = parts.next().unwrap_or("");
        assert!(
            !category.is_empty() && !path.is_empty() && parts.next().is_none(),
            "invalid rest-guide example entry: '{}'",
            entry
        );
        categories.push(category.to_string());
        assert!(
            root.join(path).is_file(),
            "rest-guide example path does not exist: {}",
            path
        );
        assert!(
            ci_script.contains(&format!("\"{path}\"")),
            "example missing from examples.sh lists: {}",
            path
        );
        let run_wired = ci_script.contains(&format!("expect_run_value \"{path}\""))
            || ci_script.contains(&format!("expect_run_exit_code \"{path}\""))
            || ci_script.contains(&format!("{path}:"));
        assert!(
            run_wired,
            "example missing from runnable CI validations in examples.sh: {}",
            path
        );
    }

    for required_category in [
        "sockets_and_tasks",
        "messages_in_parts",
        "json_roundtrip",
        "error_paths",
    ] {
        assert!(
            categories.iter().any(|c| c == required_category),
            "missing rest-guide example category '{}'",
            required_category
        );
    }
}

#[test]
fn wave1_numeric_example_contracts_are_ci_wired() {
    let root = repo_root();
    let migration_doc = fs::read_to_string(root.join("docs/fixed-width-primitives-migration.md"))
        .expect("read docs/fixed-width-primitives-migration.md");
    let ci_script = fs::read_to_string(root.join("scripts/ci/examples.sh"))
        .expect("read scripts/ci/examples.sh");

    let expected_paths = [
        "examples/types/int128_counter.aic",
        "examples/types/u128_id_roundtrip.aic",
        "examples/types/bigint_factorial.aic",
        "examples/types/decimal_invoice_total.aic",
    ];

    for rel in expected_paths {
        assert!(
            root.join(rel).is_file(),
            "wave1 example file must exist: {rel}"
        );
        assert!(
            migration_doc.contains(&format!("`{rel}`")),
            "fixed-width migration guide must reference wave1 example contract path: {rel}"
        );
        assert!(
            ci_script.contains(&format!("\"{rel}\"")),
            "examples.sh must include wave1 numeric candidate path: {rel}"
        );
    }

    assert!(
        ci_script.contains("for f in \"${wave1_numeric_run_smoke[@]}\"; do"),
        "examples.sh must run wave1 numeric smoke examples in run mode when present"
    );
}

#[test]
fn wave2a_size_integer_example_contracts_are_ci_wired() {
    let root = repo_root();
    let migration_doc = fs::read_to_string(root.join("docs/fixed-width-primitives-migration.md"))
        .expect("read docs/fixed-width-primitives-migration.md");
    let ci_script = fs::read_to_string(root.join("scripts/ci/examples.sh"))
        .expect("read scripts/ci/examples.sh");

    let expected_paths = [
        "examples/types/uint_counter_policy.aic",
        "examples/types/usize_indexing.aic",
    ];

    for rel in expected_paths {
        assert!(
            root.join(rel).is_file(),
            "wave2a example file must exist: {rel}"
        );
        assert!(
            migration_doc.contains(&format!("`{rel}`")),
            "fixed-width migration guide must reference wave2a example contract path: {rel}"
        );
        assert!(
            ci_script.contains(&format!("\"{rel}\"")),
            "examples.sh must include wave2a size-integer candidate path: {rel}"
        );
    }

    assert!(
        ci_script.contains("for f in \"${wave2a_size_run_smoke[@]}\"; do"),
        "examples.sh must run wave2a size-integer smoke examples in run mode when present"
    );
}

#[test]
fn wave2b_float_example_contracts_are_ci_wired() {
    let root = repo_root();
    let types_doc = fs::read_to_string(root.join("docs/reference/types.md"))
        .expect("read docs/reference/types.md");
    let llvm_doc =
        fs::read_to_string(root.join("docs/llvm-backend.md")).expect("read docs/llvm-backend.md");
    let migration_doc = fs::read_to_string(root.join("docs/fixed-width-primitives-migration.md"))
        .expect("read docs/fixed-width-primitives-migration.md");
    let ci_script = fs::read_to_string(root.join("scripts/ci/examples.sh"))
        .expect("read scripts/ci/examples.sh");

    let expected_paths = [
        "examples/types/float32_float64_precision.aic",
        "examples/types/float_ffi_contract.aic",
    ];

    for rel in expected_paths {
        assert!(
            root.join(rel).is_file(),
            "wave2b example file must exist: {rel}"
        );
        assert!(
            migration_doc.contains(&format!("`{rel}`")),
            "fixed-width migration guide must reference wave2b example contract path: {rel}"
        );
        assert!(
            ci_script.contains(&format!("\"{rel}\"")),
            "examples.sh must include wave2b float candidate path: {rel}"
        );
    }

    assert!(
        ci_script.contains("for f in \"${wave2b_float_run_smoke[@]}\"; do"),
        "examples.sh must run wave2b float smoke examples in run mode when present"
    );

    for required in [
        "| `Float32` | floating point with 32 bits | `f32` |",
        "| `Float64` | floating point with 64 bits | `f64` |",
        "`Float` is an alias of `Float64`",
        "`Float32` with `Float64` is an error",
    ] {
        assert!(
            types_doc.contains(required),
            "docs/reference/types.md must document wave2b float policy marker: {required}"
        );
    }

    for required in [
        "`Float32` -> `float`",
        "`Float64` -> `double`",
        "`Float` -> `double` (alias of `Float64`)",
    ] {
        assert!(
            llvm_doc.contains(required),
            "docs/llvm-backend.md must document wave2b llvm marker: {required}"
        );
    }
}

#[test]
fn rest_guide_docs_test_commands_are_executable() {
    let doc_path = rest_guide_doc();
    let text = fs::read_to_string(&doc_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", doc_path.display()));
    let commands = extract_docs_test_commands(&text);
    assert!(
        !commands.is_empty(),
        "missing docs-test command block in {}",
        doc_path.display()
    );
    run_docs_test_commands(&doc_path, &commands);
}

#[test]
fn tutorial_chapters_and_agent_steps_contract_is_deterministic() {
    let root = repo_root();
    let tutorial_dir = root.join("docs/tutorial");
    let chapter_markdowns = fs::read_dir(&tutorial_dir)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", tutorial_dir.display()))
        .filter_map(|entry| entry.ok().map(|value| value.path()))
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("md"))
        .filter_map(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string)
        })
        .collect::<BTreeSet<_>>();

    for (_, _, chapter_path) in REQUIRED_TUTORIAL_CHAPTERS {
        let chapter_name = Path::new(chapter_path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_else(|| panic!("invalid chapter path '{}'", chapter_path));
        assert!(
            chapter_markdowns.contains(chapter_name),
            "missing required tutorial chapter '{}'",
            chapter_path
        );
    }

    let steps_path = tutorial_agent_steps_path();
    let raw = fs::read_to_string(&steps_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", steps_path.display()));
    assert!(
        raw.ends_with('\n'),
        "{} must end with a newline for deterministic formatting",
        steps_path.display()
    );
    assert!(
        !raw.contains('\t'),
        "{} must use spaces instead of tabs",
        steps_path.display()
    );

    let spec: TutorialAgentSteps = serde_json::from_str(&raw)
        .unwrap_or_else(|err| panic!("failed to parse {}: {err}", steps_path.display()));
    assert_eq!(spec.schema_version, 1, "unexpected tutorial schema version");
    assert_eq!(
        spec.format, "aicore-tutorial-agent-steps",
        "unexpected tutorial format name"
    );
    assert_eq!(
        spec.ordering, "chapter_number_ascending",
        "unexpected tutorial chapter ordering mode"
    );
    assert_eq!(
        spec.chapters.len(),
        REQUIRED_TUTORIAL_CHAPTERS.len(),
        "unexpected tutorial chapter count"
    );

    let expected_chapters = REQUIRED_TUTORIAL_CHAPTERS
        .iter()
        .map(|(num, chapter_id, chapter_file)| (*num, *chapter_id, *chapter_file))
        .collect::<Vec<_>>();
    let actual_chapters = spec
        .chapters
        .iter()
        .map(|chapter| {
            (
                chapter.chapter_number,
                chapter.chapter_id.as_str(),
                chapter.chapter_file.as_str(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        actual_chapters, expected_chapters,
        "tutorial chapter list does not match required chapter set"
    );

    for chapter in &spec.chapters {
        let chapter_path = root.join(&chapter.chapter_file);
        assert!(
            chapter_path.is_file(),
            "chapter file does not exist: {}",
            chapter.chapter_file
        );
        let chapter_stem = Path::new(&chapter.chapter_file)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_else(|| panic!("invalid chapter filename '{}'", chapter.chapter_file));
        assert_eq!(
            chapter.chapter_id, chapter_stem,
            "chapter_id and chapter filename must match"
        );

        assert!(
            !chapter.example_files.is_empty(),
            "chapter {} must include at least one example file",
            chapter.chapter_number
        );
        for example in &chapter.example_files {
            assert!(
                root.join(example).is_file(),
                "chapter {} example file missing: {}",
                chapter.chapter_number,
                example
            );
        }

        assert!(
            !chapter.steps.is_empty(),
            "chapter {} must contain at least one step",
            chapter.chapter_number
        );
        for (index, step) in chapter.steps.iter().enumerate() {
            let expected_step_id = format!("{:02}.{}", chapter.chapter_number, index + 1);
            assert_eq!(
                step.step_id, expected_step_id,
                "unexpected step_id ordering in chapter {}",
                chapter.chapter_number
            );
            assert_step_shape(step, &chapter.chapter_file);
        }
    }

    let canonical = format!(
        "{}\n",
        serde_json::to_string_pretty(&spec)
            .unwrap_or_else(|err| panic!("failed to serialize {}: {err}", steps_path.display()))
    );
    assert_eq!(
        raw,
        canonical,
        "{} must remain canonical pretty JSON to preserve deterministic diffs",
        steps_path.display()
    );
}

#[test]
fn std_api_docs_explain_human_and_machine_readable_outputs() {
    for doc_path in [std_api_index_doc(), std_api_machine_readable_doc()] {
        let text = fs::read_to_string(&doc_path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", doc_path.display()));
        assert!(
            text.contains("aic doc"),
            "{} must document the `aic doc` generation command",
            doc_path.display()
        );
        assert!(
            text.contains("index.html") && text.contains("index.md"),
            "{} must describe the human-readable HTML and Markdown output files",
            doc_path.display()
        );
        assert!(
            text.contains("api.json"),
            "{} must describe the machine-readable output file",
            doc_path.display()
        );
        assert!(
            text.contains("human-readable") && text.contains("machine-readable"),
            "{} must clearly distinguish human and machine outputs",
            doc_path.display()
        );
    }
}

#[test]
fn std_api_docs_test_commands_generate_expected_files_for_module_and_std_inputs() {
    let root = repo_root();
    let doc_path = std_api_index_doc();
    let text = fs::read_to_string(&doc_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", doc_path.display()));

    let commands = extract_tagged_lines(
        &text,
        "<!-- std-api:docgen:start -->",
        "<!-- std-api:docgen:end -->",
    );
    let expected_commands = vec![
        "aic doc examples/e4/verified_abs.aic --output target/docs-contract/module-docs"
            .to_string(),
        "aic doc std/fs.aic --output target/docs-contract/std-fs-docs".to_string(),
    ];
    assert_eq!(
        commands,
        expected_commands,
        "std API docgen command list changed unexpectedly in {}",
        doc_path.display()
    );

    let expected_files = extract_tagged_lines(
        &text,
        "<!-- std-api:docgen-files:start -->",
        "<!-- std-api:docgen-files:end -->",
    );
    assert_eq!(
        expected_files,
        vec![
            "index.html".to_string(),
            "index.md".to_string(),
            "api.json".to_string(),
        ],
        "std API docgen file contract changed unexpectedly in {}",
        doc_path.display()
    );

    for command in &commands {
        let output_dir = output_dir_from_command(command)
            .unwrap_or_else(|| panic!("missing --output in docs command '{}'", command));
        let output_root = root.join(&output_dir);
        if output_root.exists() {
            fs::remove_dir_all(&output_root).unwrap_or_else(|err| {
                panic!(
                    "failed to remove stale output {}: {err}",
                    output_root.display()
                )
            });
        }

        let output = run_docs_test_command(&doc_path, command);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "expected '{}' to pass\nstdout:\n{}\nstderr:\n{}",
            command,
            stdout,
            stderr
        );

        let expected_index = output_root.join("index.md");
        let expected_index_suffix = output_dir.join("index.html");
        assert!(
            stdout.trim().starts_with("generated ")
                && stdout
                    .trim()
                    .ends_with(&expected_index_suffix.display().to_string()),
            "unexpected command output for '{}': {}",
            command,
            stdout.trim()
        );

        for expected in &expected_files {
            let path = output_root.join(expected);
            assert!(
                path.is_file(),
                "missing generated {} for command '{}'",
                path.display(),
                command
            );
        }

        let expected_module = if command.contains("examples/e4/verified_abs.aic") {
            "examples.e4.verified_abs"
        } else if command.contains("std/fs.aic") {
            "std.fs"
        } else {
            panic!("unexpected docs command '{}'", command);
        };

        let index_text = fs::read_to_string(expected_index).unwrap_or_else(|err| {
            panic!("failed to read generated index for '{}': {err}", command)
        });
        assert!(
            index_text.contains(&format!("## {expected_module}")),
            "generated index for '{}' missing module '{}'",
            command,
            expected_module
        );

        let api_modules = modules_from_api_json(&output_root.join("api.json"));
        assert!(
            api_modules.iter().any(|module| module == expected_module),
            "generated api.json for '{}' missing module '{}'",
            command,
            expected_module
        );
    }
}

#[test]
fn vscode_snippets_manifest_registers_expected_aic_prefixes() {
    let manifest_path = vscode_extension_manifest_path();
    let manifest_raw = fs::read_to_string(&manifest_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", manifest_path.display()));
    let manifest: Value = serde_json::from_str(&manifest_raw)
        .unwrap_or_else(|err| panic!("failed to parse {} as JSON: {err}", manifest_path.display()));

    let snippet_entries = manifest
        .get("contributes")
        .and_then(|contributes| contributes.get("snippets"))
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!(
                "missing contributes.snippets array in {}",
                manifest_path.display()
            )
        });
    assert!(
        snippet_entries.iter().any(|entry| {
            entry.get("language").and_then(Value::as_str) == Some("aic")
                && entry.get("path").and_then(Value::as_str) == Some("./snippets/aic.json")
        }),
        "{} must register ./snippets/aic.json for language \"aic\"",
        manifest_path.display()
    );

    let snippets_path = vscode_snippets_path();
    let snippets_raw = fs::read_to_string(&snippets_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", snippets_path.display()));
    let snippets_json: Value = serde_json::from_str(&snippets_raw)
        .unwrap_or_else(|err| panic!("failed to parse {} as JSON: {err}", snippets_path.display()));
    let snippets = snippets_json
        .as_object()
        .unwrap_or_else(|| panic!("{} must be a JSON object", snippets_path.display()));

    let mut prefixes = BTreeSet::new();
    for (name, snippet) in snippets {
        let prefix = snippet
            .get("prefix")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("snippet '{}' is missing string prefix", name));
        let description = snippet
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("snippet '{}' is missing string description", name));
        assert!(
            !description.trim().is_empty(),
            "snippet '{}' description must not be empty",
            name
        );
        let body = snippet_body_text(snippet);
        assert!(
            !body.trim().is_empty(),
            "snippet '{}' body must not be empty",
            name
        );
        prefixes.insert(prefix.to_string());
    }

    for expected in [
        "fn", "afn", "struct", "enum", "trait", "impl", "match", "iflet", "test", "mod", "req",
        "ens", "eff",
    ] {
        assert!(
            prefixes.contains(expected),
            "missing snippet prefix '{}' in {}",
            expected,
            snippets_path.display()
        );
    }

    let fn_snippet = snippets
        .values()
        .find(|snippet| snippet.get("prefix").and_then(Value::as_str) == Some("fn"))
        .expect("fn snippet must exist");
    let fn_body = snippet_body_text(fn_snippet);
    assert!(
        fn_body.contains("${1:name}"),
        "fn snippet must expose tabstop for function name"
    );
    assert!(
        fn_body.contains("effects {"),
        "fn snippet must include effects declaration"
    );
}

#[test]
fn vscode_snippets_example_is_listed_in_ci_and_checks() {
    let root = repo_root();
    let example_rel = "examples/vscode/snippets_showcase.aic";
    let example_path = root.join(example_rel);
    assert!(
        example_path.is_file(),
        "snippets example missing: {}",
        example_path.display()
    );

    let examples_ci_path = root.join("scripts/ci/examples.sh");
    let examples_ci = fs::read_to_string(&examples_ci_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", examples_ci_path.display()));
    assert!(
        examples_ci.contains(example_rel),
        "{} must include {} in the CI example matrix",
        examples_ci_path.display(),
        example_rel
    );

    let output = Command::new(support::aic())
        .arg("check")
        .arg(example_rel)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute `aic check {example_rel}`: {err}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected `aic check {}` to pass\nstdout:\n{}\nstderr:\n{}",
        example_rel,
        stdout,
        stderr
    );
}

#[test]
fn vscode_status_bar_wires_lifecycle_and_diagnostics_state() {
    let source_path = vscode_extension_source_path();
    let source = fs::read_to_string(&source_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", source_path.display()));

    for marker in [
        "type LanguageServerStatus = 'starting' | 'running' | 'error' | 'stopped';",
        "setStatusBarState('starting'",
        "setStatusBarState('running'",
        "setStatusBarState('error'",
        "setStatusBarState('stopped'",
        "vscode.languages.onDidChangeDiagnostics",
        "aic.showLanguageServerOutput",
        "aic.restartLanguageServer",
        "spawnSync(command, ['--version']",
        "$(loading~spin) AICore",
        "$(check) AICore",
        "$(error) AICore",
        "$(warning) AICore:",
    ] {
        assert!(
            source.contains(marker),
            "{} is missing expected status bar marker: {}",
            source_path.display(),
            marker
        );
    }
}

#[test]
fn vscode_status_bar_example_is_listed_in_ci_and_checks() {
    let root = repo_root();
    let example_rel = "examples/vscode/status_bar_demo.aic";
    let example_path = root.join(example_rel);
    assert!(
        example_path.is_file(),
        "status bar example missing: {}",
        example_path.display()
    );

    let examples_ci_path = root.join("scripts/ci/examples.sh");
    let examples_ci = fs::read_to_string(&examples_ci_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", examples_ci_path.display()));
    assert!(
        examples_ci.contains(example_rel),
        "{} must include {} in the CI example matrix",
        examples_ci_path.display(),
        example_rel
    );

    let output = Command::new(support::aic())
        .arg("check")
        .arg(example_rel)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute `aic check {example_rel}`: {err}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected `aic check {}` to pass\nstdout:\n{}\nstderr:\n{}",
        example_rel,
        stdout,
        stderr
    );
}

#[test]
fn vscode_error_lens_configuration_and_rendering_contract() {
    let manifest_path = vscode_extension_manifest_path();
    let manifest_raw = fs::read_to_string(&manifest_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", manifest_path.display()));
    let manifest: Value = serde_json::from_str(&manifest_raw)
        .unwrap_or_else(|err| panic!("failed to parse {} as JSON: {err}", manifest_path.display()));
    let properties = manifest
        .get("contributes")
        .and_then(|c| c.get("configuration"))
        .and_then(|cfg| cfg.get("properties"))
        .and_then(Value::as_object)
        .unwrap_or_else(|| {
            panic!(
                "missing contributes.configuration.properties in {}",
                manifest_path.display()
            )
        });

    let enabled = properties.get("aic.errorLens.enabled").unwrap_or_else(|| {
        panic!(
            "missing aic.errorLens.enabled in {}",
            manifest_path.display()
        )
    });
    assert_eq!(enabled.get("type").and_then(Value::as_str), Some("boolean"));
    assert_eq!(enabled.get("default").and_then(Value::as_bool), Some(true));

    let first_per_line = properties
        .get("aic.errorLens.showOnlyFirstPerLine")
        .unwrap_or_else(|| {
            panic!(
                "missing aic.errorLens.showOnlyFirstPerLine in {}",
                manifest_path.display()
            )
        });
    assert_eq!(
        first_per_line.get("type").and_then(Value::as_str),
        Some("boolean")
    );
    assert_eq!(
        first_per_line.get("default").and_then(Value::as_bool),
        Some(true)
    );

    let source_path = vscode_extension_source_path();
    let source = fs::read_to_string(&source_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", source_path.display()));
    for marker in [
        "renderErrorLensForEditor",
        "renderErrorLensForActiveEditor",
        "aic.errorLens.enabled",
        "aic.errorLens.showOnlyFirstPerLine",
        "showOnlyFirstPerLine",
        "createTextEditorDecorationType",
        "truncateErrorLensMessage",
        "vscode.languages.onDidChangeDiagnostics",
    ] {
        assert!(
            source.contains(marker),
            "{} is missing expected error-lens marker: {}",
            source_path.display(),
            marker
        );
    }
}

#[test]
fn vscode_error_lens_example_is_listed_in_ci_check_fail_matrix() {
    let root = repo_root();
    let example_rel = "examples/vscode/error_lens_diagnostics.aic";
    let example_path = root.join(example_rel);
    assert!(
        example_path.is_file(),
        "error lens diagnostics example missing: {}",
        example_path.display()
    );

    let examples_ci_path = root.join("scripts/ci/examples.sh");
    let examples_ci = fs::read_to_string(&examples_ci_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", examples_ci_path.display()));
    assert!(
        examples_ci.contains(example_rel),
        "{} must include {} in the CI examples matrix",
        examples_ci_path.display(),
        example_rel
    );

    let output = Command::new(support::aic())
        .arg("check")
        .arg(example_rel)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute `aic check {example_rel}`: {err}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "expected `aic check {}` to fail\nstdout:\n{}\nstderr:\n{}",
        example_rel,
        stdout,
        stderr
    );

    let combined = format!("{}\n{}", stdout, stderr).to_lowercase();
    assert!(
        combined.contains("error"),
        "expected diagnostics output to include an error for {}\nstdout:\n{}\nstderr:\n{}",
        example_rel,
        stdout,
        stderr
    );
}

#[test]
fn vscode_semantic_highlighting_manifest_registers_scopes_and_modifier() {
    let manifest_path = vscode_extension_manifest_path();
    let manifest_raw = fs::read_to_string(&manifest_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", manifest_path.display()));
    let manifest: Value = serde_json::from_str(&manifest_raw)
        .unwrap_or_else(|err| panic!("failed to parse {} as JSON: {err}", manifest_path.display()));

    let semantic_modifiers = manifest
        .get("contributes")
        .and_then(|c| c.get("semanticTokenModifiers"))
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!(
                "missing contributes.semanticTokenModifiers in {}",
                manifest_path.display()
            )
        });
    assert!(
        semantic_modifiers
            .iter()
            .any(|entry| entry.get("id").and_then(Value::as_str) == Some("effectful")),
        "{} must register semantic token modifier `effectful`",
        manifest_path.display()
    );

    let semantic_scopes = manifest
        .get("contributes")
        .and_then(|c| c.get("semanticTokenScopes"))
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!(
                "missing contributes.semanticTokenScopes in {}",
                manifest_path.display()
            )
        });
    let aic_scopes = semantic_scopes
        .iter()
        .find(|entry| entry.get("language").and_then(Value::as_str) == Some("aic"))
        .unwrap_or_else(|| panic!("missing semanticTokenScopes entry for language `aic`"));

    let scopes = aic_scopes
        .get("scopes")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("semanticTokenScopes entry for `aic` is missing scopes object"));
    for selector in [
        "variable.mutable",
        "variable.readonly",
        "function.effectful",
        "function.deprecated",
        "typeParameter",
        "enumMember",
        "property",
    ] {
        assert!(
            scopes.contains_key(selector),
            "semantic token scopes must include selector `{}`",
            selector
        );
    }

    let syntax_path = vscode_syntax_grammar_path();
    let syntax_raw = fs::read_to_string(&syntax_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", syntax_path.display()));
    let syntax_json: Value = serde_json::from_str(&syntax_raw)
        .unwrap_or_else(|err| panic!("failed to parse {} as JSON: {err}", syntax_path.display()));
    assert_eq!(
        syntax_json.get("scopeName").and_then(Value::as_str),
        Some("source.aic"),
        "{} must declare scopeName source.aic",
        syntax_path.display()
    );
}

#[test]
fn vscode_semantic_highlighting_example_is_listed_in_ci_and_runs() {
    let root = repo_root();
    let example_rel = "examples/vscode/semantic_highlighting_showcase.aic";
    let example_path = root.join(example_rel);
    assert!(
        example_path.is_file(),
        "semantic highlighting example missing: {}",
        example_path.display()
    );

    let examples_ci_path = root.join("scripts/ci/examples.sh");
    let examples_ci = fs::read_to_string(&examples_ci_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", examples_ci_path.display()));
    assert!(
        examples_ci.contains(example_rel),
        "{} must include {} in the CI example matrix",
        examples_ci_path.display(),
        example_rel
    );

    let output = Command::new(support::aic())
        .arg("run")
        .arg(example_rel)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute `aic run {example_rel}`: {err}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected `aic run {}` to pass\nstdout:\n{}\nstderr:\n{}",
        example_rel,
        stdout,
        stderr
    );
    let last = stdout.lines().last().unwrap_or_default().trim();
    assert_eq!(
        last, "42",
        "expected `aic run {}` to print 42 as final line, got `{}`\nstdout:\n{}",
        example_rel, last, stdout
    );
}

#[test]
fn vscode_extension_test_suite_wires_manifest_ci_and_e2e_contracts() {
    let manifest_path = vscode_extension_manifest_path();
    let manifest_raw = fs::read_to_string(&manifest_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", manifest_path.display()));
    let manifest: Value = serde_json::from_str(&manifest_raw)
        .unwrap_or_else(|err| panic!("failed to parse {} as JSON: {err}", manifest_path.display()));

    let scripts = manifest
        .get("scripts")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("missing scripts object in {}", manifest_path.display()));
    let test_script = scripts
        .get("test")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("missing scripts.test in {}", manifest_path.display()));
    assert!(
        test_script.contains("runTest"),
        "scripts.test in {} must execute runTest harness, got: {}",
        manifest_path.display(),
        test_script
    );

    let dev_dependencies = manifest
        .get("devDependencies")
        .and_then(Value::as_object)
        .unwrap_or_else(|| {
            panic!(
                "missing devDependencies object in {}",
                manifest_path.display()
            )
        });
    for dep in ["@vscode/test-electron", "mocha", "@types/mocha"] {
        assert!(
            dev_dependencies.contains_key(dep),
            "{} must include dev dependency {}",
            manifest_path.display(),
            dep
        );
    }

    let ci_path = vscode_extension_ci_workflow_path();
    let ci_raw = fs::read_to_string(&ci_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", ci_path.display()));
    for marker in [
        "name: VS Code Extension Build",
        "name: Test extension",
        "working-directory: tools/vscode-aic",
        "xvfb-run -a npm test",
    ] {
        assert!(
            ci_raw.contains(marker),
            "{} is missing CI marker: {}",
            ci_path.display(),
            marker
        );
    }

    let runner_path = vscode_extension_test_runner_path();
    let runner_source = fs::read_to_string(&runner_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", runner_path.display()));
    for marker in [
        "runTests({",
        "extensionDevelopmentPath",
        "extensionTestsPath",
        "--disable-extensions",
        "src/test/fixtures/workspace",
    ] {
        assert!(
            runner_source.contains(marker),
            "{} is missing test runner marker: {}",
            runner_path.display(),
            marker
        );
    }

    let suite_path = vscode_extension_test_suite_path();
    let suite_source = fs::read_to_string(&suite_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", suite_path.display()));
    for marker in [
        "AICore VSCode Extension Integration",
        "vscode.executeCompletionItemProvider",
        "aic.restartLanguageServer",
        "diagnostics appear for invalid code",
        "TextMate grammar keeps keyword rules",
    ] {
        assert!(
            suite_source.contains(marker),
            "{} is missing integration test marker: {}",
            suite_path.display(),
            marker
        );
    }

    let mock_lsp_path = vscode_extension_mock_lsp_path();
    let mock_lsp_source = fs::read_to_string(&mock_lsp_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", mock_lsp_path.display()));
    for marker in [
        "textDocument/publishDiagnostics",
        "textDocument/completion",
        "mock parse error",
    ] {
        assert!(
            mock_lsp_source.contains(marker),
            "{} is missing mock LSP marker: {}",
            mock_lsp_path.display(),
            marker
        );
    }
}

#[test]
fn vscode_marketplace_metadata_docs_and_publish_workflow_are_wired() {
    let manifest_path = vscode_extension_manifest_path();
    let manifest_raw = fs::read_to_string(&manifest_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", manifest_path.display()));
    let manifest: Value = serde_json::from_str(&manifest_raw)
        .unwrap_or_else(|err| panic!("failed to parse {} as JSON: {err}", manifest_path.display()));

    assert_eq!(
        manifest.get("icon").and_then(Value::as_str),
        Some("assets/icon.png"),
        "{} must point to assets/icon.png",
        manifest_path.display()
    );
    assert_eq!(
        manifest
            .get("repository")
            .and_then(|value| value.get("url"))
            .and_then(Value::as_str),
        Some("https://github.com/keaz/aicore.git"),
        "{} must declare repository URL",
        manifest_path.display()
    );
    assert_eq!(
        manifest
            .get("bugs")
            .and_then(|value| value.get("url"))
            .and_then(Value::as_str),
        Some("https://github.com/keaz/aicore/issues"),
        "{} must declare bugs URL",
        manifest_path.display()
    );
    assert_eq!(
        manifest.get("homepage").and_then(Value::as_str),
        Some("https://github.com/keaz/aicore/tree/main/tools/vscode-aic"),
        "{} must declare homepage URL",
        manifest_path.display()
    );

    let keywords = manifest
        .get("keywords")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("missing keywords array in {}", manifest_path.display()))
        .iter()
        .filter_map(Value::as_str)
        .collect::<BTreeSet<_>>();
    for keyword in ["aicore", "ai", "programming-language", "lsp"] {
        assert!(
            keywords.contains(keyword),
            "{} must include keyword `{}`",
            manifest_path.display(),
            keyword
        );
    }

    assert_eq!(
        manifest
            .get("galleryBanner")
            .and_then(|value| value.get("color"))
            .and_then(Value::as_str),
        Some("#0A2342"),
        "{} must declare galleryBanner.color",
        manifest_path.display()
    );
    assert_eq!(
        manifest
            .get("galleryBanner")
            .and_then(|value| value.get("theme"))
            .and_then(Value::as_str),
        Some("dark"),
        "{} must declare galleryBanner.theme",
        manifest_path.display()
    );

    let ignore_path = vscode_extension_ignore_path();
    let ignore_raw = fs::read_to_string(&ignore_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", ignore_path.display()));
    let ignored: Vec<_> = ignore_raw.lines().map(str::trim).collect();
    for marker in ["src/", "dist/test/", "*.vsix"] {
        assert!(
            ignored.contains(&marker),
            "{} must exclude {}",
            ignore_path.display(),
            marker
        );
    }
    // The extension loads `vscode-languageclient` when it starts. Without it, the package
    // installs and then does nothing.
    let excludes_modules = |line: &&str| !line.starts_with('#') && line.contains("node_modules");
    assert_eq!(
        ignored.iter().copied().find(excludes_modules),
        None,
        "{} must keep the modules that the extension needs",
        ignore_path.display()
    );

    let changelog_path = vscode_extension_changelog_path();
    let changelog = fs::read_to_string(&changelog_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", changelog_path.display()));
    for marker in ["# Changelog", "## [0.1.2]", "## [0.1.1]", "## [0.1.0]"] {
        assert!(
            changelog.contains(marker),
            "{} missing changelog marker: {}",
            changelog_path.display(),
            marker
        );
    }

    let readme_path = vscode_extension_readme_path();
    let readme = fs::read_to_string(&readme_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", readme_path.display()));
    for marker in [
        "## Screenshots",
        "## Installation",
        "## Settings",
        "completion-auto-import.png",
        "diagnostics-status-bar.png",
        "semantic-inlay.png",
    ] {
        assert!(
            readme.contains(marker),
            "{} missing README marker: {}",
            readme_path.display(),
            marker
        );
    }

    let icon_path = vscode_extension_icon_path();
    assert!(icon_path.is_file(), "icon missing: {}", icon_path.display());
    let (width, height) = read_png_dimensions(&icon_path);
    assert_eq!(
        (width, height),
        (128, 128),
        "icon must be exactly 128x128 pixels"
    );

    for screenshot in [
        "tools/vscode-aic/assets/screenshots/completion-auto-import.png",
        "tools/vscode-aic/assets/screenshots/diagnostics-status-bar.png",
        "tools/vscode-aic/assets/screenshots/semantic-inlay.png",
    ] {
        let path = repo_root().join(screenshot);
        assert!(path.is_file(), "screenshot missing: {}", path.display());
    }

    let workflow_path = vscode_extension_publish_workflow_path();
    let workflow = fs::read_to_string(&workflow_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", workflow_path.display()));
    for marker in [
        "name: VS Code Extension Publish",
        "tags:",
        "- \"v*\"",
        "types: [published]",
        "working-directory: tools/vscode-aic",
        "xvfb-run -a npm test",
        "@vscode/vsce package",
        "@vscode/vsce publish",
        "VSCE_PAT",
    ] {
        assert!(
            workflow.contains(marker),
            "{} missing publish workflow marker: {}",
            workflow_path.display(),
            marker
        );
    }
}

#[test]
fn vscode_extension_test_suite_example_is_listed_in_ci_and_runs() {
    let root = repo_root();
    let example_rel = "examples/vscode/extension_test_suite_demo.aic";
    let example_path = root.join(example_rel);
    assert!(
        example_path.is_file(),
        "extension test suite example missing: {}",
        example_path.display()
    );

    let examples_ci_path = root.join("scripts/ci/examples.sh");
    let examples_ci = fs::read_to_string(&examples_ci_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", examples_ci_path.display()));
    assert!(
        examples_ci.contains(example_rel),
        "{} must include {} in the CI example matrix",
        examples_ci_path.display(),
        example_rel
    );

    let output = Command::new(support::aic())
        .arg("run")
        .arg(example_rel)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute `aic run {example_rel}`: {err}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected `aic run {}` to pass\nstdout:\n{}\nstderr:\n{}",
        example_rel,
        stdout,
        stderr
    );
    let last = stdout.lines().last().unwrap_or_default().trim();
    assert_eq!(
        last, "42",
        "expected `aic run {}` to print 42 as final line, got `{}`\nstdout:\n{}",
        example_rel, last, stdout
    );
}

#[test]
fn vscode_doc_hover_completion_example_is_listed_in_ci_and_runs() {
    let root = repo_root();
    let example_rel = "examples/vscode/doc_hover_completion_showcase.aic";
    let example_path = root.join(example_rel);
    assert!(
        example_path.is_file(),
        "doc hover/completion example missing: {}",
        example_path.display()
    );

    let examples_ci_path = root.join("scripts/ci/examples.sh");
    let examples_ci = fs::read_to_string(&examples_ci_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", examples_ci_path.display()));
    assert!(
        examples_ci.contains(example_rel),
        "{} must include {} in the CI example matrix",
        examples_ci_path.display(),
        example_rel
    );

    let output = Command::new(support::aic())
        .arg("run")
        .arg(example_rel)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute `aic run {example_rel}`: {err}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected `aic run {}` to pass\nstdout:\n{}\nstderr:\n{}",
        example_rel,
        stdout,
        stderr
    );
    let last = stdout.lines().last().unwrap_or_default().trim();
    assert_eq!(
        last, "42",
        "expected `aic run {}` to print 42 as final line, got `{}`\nstdout:\n{}",
        example_rel, last, stdout
    );
}

#[test]
fn vscode_debugger_launch_example_is_listed_in_ci_and_runs() {
    let root = repo_root();
    let example_rel = "examples/vscode/debugger_launch_demo.aic";
    let example_path = root.join(example_rel);
    assert!(
        example_path.is_file(),
        "debugger launch example missing: {}",
        example_path.display()
    );

    let examples_ci_path = root.join("scripts/ci/examples.sh");
    let examples_ci = fs::read_to_string(&examples_ci_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", examples_ci_path.display()));
    assert!(
        examples_ci.contains(example_rel),
        "{} must include {} in the CI example matrix",
        examples_ci_path.display(),
        example_rel
    );

    let output = Command::new(support::aic())
        .arg("run")
        .arg(example_rel)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute `aic run {example_rel}`: {err}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected `aic run {}` to pass\nstdout:\n{}\nstderr:\n{}",
        example_rel,
        stdout,
        stderr
    );
    let last = stdout.lines().last().unwrap_or_default().trim();
    assert_eq!(
        last, "42",
        "expected `aic run {}` to print 42 as final line, got `{}`\nstdout:\n{}",
        example_rel, last, stdout
    );
}

#[test]
fn vscode_call_hierarchy_workspace_example_is_listed_in_ci_and_runs() {
    let root = repo_root();
    let example_rel = "examples/vscode/call_hierarchy_showcase.aic";
    let example_path = root.join(example_rel);
    assert!(
        example_path.is_file(),
        "call hierarchy example missing: {}",
        example_path.display()
    );

    let examples_ci_path = root.join("scripts/ci/examples.sh");
    let examples_ci = fs::read_to_string(&examples_ci_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", examples_ci_path.display()));
    assert!(
        examples_ci.contains(example_rel),
        "{} must include {} in the CI example matrix",
        examples_ci_path.display(),
        example_rel
    );

    let output = Command::new(support::aic())
        .arg("run")
        .arg(example_rel)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute `aic run {example_rel}`: {err}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected `aic run {}` to pass\nstdout:\n{}\nstderr:\n{}",
        example_rel,
        stdout,
        stderr
    );
    let last = stdout.lines().last().unwrap_or_default().trim();
    assert_eq!(
        last, "42",
        "expected `aic run {}` to print 42 as final line, got `{}`\nstdout:\n{}",
        example_rel, last, stdout
    );
}

#[test]
fn vscode_marketplace_packaging_example_is_listed_in_ci_and_runs() {
    let root = repo_root();
    let example_rel = "examples/vscode/marketplace_packaging_demo.aic";
    let example_path = root.join(example_rel);
    assert!(
        example_path.is_file(),
        "marketplace packaging example missing: {}",
        example_path.display()
    );

    let examples_ci_path = root.join("scripts/ci/examples.sh");
    let examples_ci = fs::read_to_string(&examples_ci_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", examples_ci_path.display()));
    assert!(
        examples_ci.contains(example_rel),
        "{} must include {} in the CI example matrix",
        examples_ci_path.display(),
        example_rel
    );

    let output = Command::new(support::aic())
        .arg("run")
        .arg(example_rel)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute `aic run {example_rel}`: {err}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected `aic run {}` to pass\nstdout:\n{}\nstderr:\n{}",
        example_rel,
        stdout,
        stderr
    );
    let last = stdout.lines().last().unwrap_or_default().trim();
    assert_eq!(
        last, "42",
        "expected `aic run {}` to print 42 as final line, got `{}`\nstdout:\n{}",
        example_rel, last, stdout
    );
}

#[test]
fn vscode_folding_selection_example_is_listed_in_ci_and_runs() {
    let root = repo_root();
    let example_rel = "examples/vscode/folding_selection_showcase.aic";
    let example_path = root.join(example_rel);
    assert!(
        example_path.is_file(),
        "folding/selection example missing: {}",
        example_path.display()
    );

    let examples_ci_path = root.join("scripts/ci/examples.sh");
    let examples_ci = fs::read_to_string(&examples_ci_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", examples_ci_path.display()));
    assert!(
        examples_ci.contains(example_rel),
        "{} must include {} in the CI example matrix",
        examples_ci_path.display(),
        example_rel
    );

    let output = Command::new(support::aic())
        .arg("run")
        .arg(example_rel)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute `aic run {example_rel}`: {err}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected `aic run {}` to pass\nstdout:\n{}\nstderr:\n{}",
        example_rel,
        stdout,
        stderr
    );
    let last = stdout.lines().last().unwrap_or_default().trim();
    assert_eq!(
        last, "42",
        "expected `aic run {}` to print 42 as final line, got `{}`\nstdout:\n{}",
        example_rel, last, stdout
    );
}

#[test]
fn vscode_auto_import_workspace_example_is_listed_in_ci_and_runs() {
    let root = repo_root();
    let example_rel = "examples/vscode/auto_import_workspace";
    let example_path = root.join(example_rel);
    assert!(
        example_path.is_dir(),
        "auto-import workspace example missing: {}",
        example_path.display()
    );

    let examples_ci_path = root.join("scripts/ci/examples.sh");
    let examples_ci = fs::read_to_string(&examples_ci_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", examples_ci_path.display()));
    assert!(
        examples_ci.contains(example_rel),
        "{} must include {} in the CI example matrix",
        examples_ci_path.display(),
        example_rel
    );

    let output = Command::new(support::aic())
        .arg("run")
        .arg(example_rel)
        .current_dir(&root)
        .output()
        .unwrap_or_else(|err| panic!("failed to execute `aic run {example_rel}`: {err}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected `aic run {}` to pass\nstdout:\n{}\nstderr:\n{}",
        example_rel,
        stdout,
        stderr
    );
    let last = stdout.lines().last().unwrap_or_default().trim();
    assert_eq!(
        last, "42",
        "expected `aic run {}` to print 42 as final line, got `{}`\nstdout:\n{}",
        example_rel, last, stdout
    );
}

#[test]
fn intrinsics_runtime_bindings_doc_has_required_sections_and_examples() {
    let root = repo_root();
    let doc_path = root.join("docs/intrinsics-runtime-bindings.md");
    let text = fs::read_to_string(&doc_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", doc_path.display()));

    for marker in [
        "# Intrinsic Runtime Bindings Guide",
        "## Declaration Model",
        "## Runtime Linkage Expectations",
        "## Side-Effect Boundaries",
        "## Diagnostics and Guardrails",
        "## Executable Examples",
        "make intrinsic-placeholder-guard",
        "aic verify-intrinsics std --json",
        "examples/core/intrinsic_declaration_demo.aic",
        "examples/core/intrinsic_declaration_invalid_body.aic",
        "examples/verify/intrinsics/valid_bindings.aic",
        "examples/verify/intrinsics/invalid_bindings.aic",
    ] {
        assert!(
            text.contains(marker),
            "intrinsic runtime bindings doc missing marker '{}': {}",
            marker,
            doc_path.display()
        );
    }
}

#[test]
fn intrinsics_runtime_bindings_docs_test_commands_are_executable() {
    let doc_path = repo_root().join("docs/intrinsics-runtime-bindings.md");
    let text = fs::read_to_string(&doc_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", doc_path.display()));
    let commands = extract_docs_test_commands(&text);
    assert!(
        !commands.is_empty(),
        "missing docs-test command block in {}",
        doc_path.display()
    );
    run_docs_test_commands(&doc_path, &commands);
}

#[test]
fn capability_protocols_doc_has_required_sections_and_examples() {
    let root = repo_root();
    let doc_path = root.join("docs/agent-recipes/capabilities.md");
    let text = fs::read_to_string(&doc_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", doc_path.display()));

    for marker in [
        "# Capability-Safe Effects And Resource Protocols",
        "## Capability Tokens",
        "## Who needs the clause",
        "## Async, Higher-Order, And Modules",
        "## Old Programs",
        "## Resource Protocol Diagnostics",
        "## Executable Examples",
        "E1277",
        "E2009",
        "examples/verify/capability_protocol_ok.aic",
        "examples/verify/capability_missing_invalid.aic",
        "examples/verify/fs_protocol_ok.aic",
        "examples/verify/fs_protocol_invalid.aic",
        "examples/verify/net_proc_protocol_ok.aic",
        "examples/verify/net_proc_protocol_invalid.aic",
    ] {
        assert!(
            text.contains(marker),
            "capability protocols doc missing marker '{}': {}",
            marker,
            doc_path.display()
        );
    }
}

#[test]
fn capability_protocols_docs_test_commands_are_executable() {
    let doc_path = repo_root().join("docs/agent-recipes/capabilities.md");
    let text = fs::read_to_string(&doc_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", doc_path.display()));
    let commands = extract_docs_test_commands(&text);
    assert!(
        !commands.is_empty(),
        "missing docs-test command block in {}",
        doc_path.display()
    );
    run_docs_test_commands(&doc_path, &commands);
}

#[test]
fn wave5a_numeric_api_artifacts_are_cross_linked_and_issue_linked() {
    let root = repo_root();
    let markdown_path = root.join("docs/maintainer/numeric-api-adoption-wave5.md");
    let json_path = root.join("docs/maintainer/numeric-api-adoption-wave5.json");

    let markdown = fs::read_to_string(&markdown_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", markdown_path.display()));
    let json_text = fs::read_to_string(&json_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", json_path.display()));
    let json: Value = serde_json::from_str(&json_text)
        .unwrap_or_else(|err| panic!("failed to parse {}: {err}", json_path.display()));

    for marker in [
        "Human-readable matrix: `docs/maintainer/numeric-api-adoption-wave5.md`",
        "Machine-readable matrix: `docs/maintainer/numeric-api-adoption-wave5.json`",
        "### `#331` Counts/Lengths/Capacity/Index Rollout",
        "### `#332` Protocol Fields/Frame Lengths/Ports/Codes Rollout",
        "### `#333` Float Math/Serde/Format Rollout",
    ] {
        assert!(
            markdown.contains(marker),
            "{} missing required marker '{}'",
            markdown_path.display(),
            marker
        );
    }

    assert!(
        matches!(json, Value::Object(_) | Value::Array(_)),
        "{} must contain a top-level JSON object or array",
        json_path.display()
    );

    for issue in ["#331", "#332", "#333"] {
        assert!(
            markdown.contains(issue),
            "{} must reference follow-up issue {}",
            markdown_path.display(),
            issue
        );
        assert!(
            json_text.contains(issue),
            "{} must reference follow-up issue {}",
            json_path.display(),
            issue
        );
    }
}

#[test]
fn wave5d_numeric_docs_examples_and_ci_policy_are_consistent() {
    let root = repo_root();
    let fixed_width_path = root.join("docs/fixed-width-primitives-migration.md");
    let fixed_width_doc = fs::read_to_string(&fixed_width_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", fixed_width_path.display()));
    let adoption_path = root.join("docs/maintainer/numeric-api-adoption-wave5.md");
    let adoption_doc = fs::read_to_string(&adoption_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", adoption_path.display()));
    let io_doc_path = root.join("docs/io-api-reference.md");
    let io_doc = fs::read_to_string(&io_doc_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", io_doc_path.display()));
    let implementation_doc_path = root.join("docs/maintainer/ai-agent-implementation.md");
    let implementation_doc = fs::read_to_string(&implementation_doc_path).unwrap_or_else(|err| {
        panic!(
            "failed to read {}: {err}",
            implementation_doc_path.display()
        )
    });
    let contributing_path = root.join("docs/contributing.md");
    let contributing_doc = fs::read_to_string(&contributing_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", contributing_path.display()));

    for (doc, path) in [
        (&fixed_width_doc, &fixed_width_path),
        (&adoption_doc, &adoption_path),
        (&io_doc, &io_doc_path),
        (&implementation_doc, &implementation_doc_path),
        (&contributing_doc, &contributing_path),
    ] {
        for marker in [
            "Wave 5D",
            "#333",
            "examples/data/wave5_numeric_end_to_end.aic",
            "examples/data/wave5_migration_buffer_u32.aic",
        ] {
            assert!(
                doc.contains(marker),
                "{} missing Wave 5D marker '{}'",
                path.display(),
                marker
            );
        }
    }

    for marker in [
        "cargo test --locked --test <target> ...",
        "cargo test --locked --test <target> -- --exact <case_name>",
        "make test-command-style-guard",
    ] {
        assert!(
            contributing_doc.contains(marker),
            "{} missing Wave 5D command-style marker '{}'",
            contributing_path.display(),
            marker
        );
    }

    let examples_ci_path = root.join("scripts/ci/examples.sh");
    let examples_ci = fs::read_to_string(&examples_ci_path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", examples_ci_path.display()));
    for example_rel in [
        "examples/data/wave5_numeric_end_to_end.aic",
        "examples/data/wave5_migration_buffer_u32.aic",
    ] {
        assert!(
            root.join(example_rel).exists(),
            "wave5d agent example missing: {}",
            example_rel
        );
        assert!(
            examples_ci.contains(&format!("\"{example_rel}\"")),
            "{} must include Wave 5D example path '{}'",
            examples_ci_path.display(),
            example_rel
        );
    }
    for run_marker in [
        "expect_run_value \"examples/data/wave5_numeric_end_to_end.aic\" \"42\"",
        "expect_run_value \"examples/data/wave5_migration_buffer_u32.aic\" \"42\"",
    ] {
        assert!(
            examples_ci.contains(run_marker),
            "{} missing Wave 5D deterministic run assertion '{}'",
            examples_ci_path.display(),
            run_marker
        );
    }

    for example_rel in [
        "examples/data/wave5_numeric_end_to_end.aic",
        "examples/data/wave5_migration_buffer_u32.aic",
    ] {
        let check = Command::new(support::aic())
            .arg("check")
            .arg(example_rel)
            .current_dir(&root)
            .output()
            .unwrap_or_else(|err| panic!("failed to run `aic check {example_rel}`: {err}"));
        assert!(
            check.status.success(),
            "`aic check {example_rel}` failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&check.stdout),
            String::from_utf8_lossy(&check.stderr)
        );
    }
}
