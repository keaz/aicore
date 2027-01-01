use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use liyana::diagnostics::{Diagnostic, DiagnosticSpan, Severity};
use liyana::driver::sort_and_cap_diagnostics;
use liyana::telemetry::read_events;
use serde_json::{json, Value};
use tempfile::tempdir;

#[path = "support/example_checks.rs"]
mod example_checks;
mod support;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run_aic(args: &[&str]) -> std::process::Output {
    Command::new(support::liyana())
        .args(args)
        .current_dir(repo_root())
        .output()
        .expect("run aic")
}

fn canonical_slash(path: &std::path::Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .replace('\\', "/")
}

fn run_aic_in_dir(cwd: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(support::liyana())
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("run aic in dir")
}

fn run_aic_in_dir_with_env(
    cwd: &std::path::Path,
    args: &[&str],
    envs: &[(&str, &str)],
) -> std::process::Output {
    let mut command = Command::new(support::liyana());
    command.args(args).current_dir(cwd);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("run aic in dir with env")
}

fn run_aic_with_env(args: &[&str], envs: &[(&str, &str)]) -> std::process::Output {
    let mut command = Command::new(support::liyana());
    command.args(args).current_dir(repo_root());
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("run aic with env")
}

fn run_repl_session(args: &[&str], input: &str) -> std::process::Output {
    let mut child = Command::new(support::liyana())
        .args(args)
        .current_dir(repo_root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn repl");

    {
        let stdin = child.stdin.as_mut().expect("repl stdin");
        stdin.write_all(input.as_bytes()).expect("write repl input");
        stdin.flush().expect("flush repl input");
    }
    child.wait_with_output().expect("wait repl output")
}

fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) {
    fs::create_dir_all(dst).expect("mkdir dst");
    for entry in fs::read_dir(src).expect("read dir") {
        let entry = entry.expect("dir entry");
        let file_type = entry.file_type().expect("file type");
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy file");
        }
    }
}

fn copy_patch_protocol_fixture() -> tempfile::TempDir {
    let project = tempdir().expect("tempdir");
    copy_dir_recursive(
        &repo_root().join("examples/e7/patch_protocol"),
        project.path(),
    );
    project
}

fn copy_task_cli_tooling_fixture() -> tempfile::TempDir {
    let project = tempdir().expect("tempdir");
    copy_dir_recursive(
        &repo_root().join("examples/e7/task_cli_tooling"),
        project.path(),
    );
    let _ = fs::remove_dir_all(project.path().join(".liyana-cache"));
    project
}

fn normalize_help_snapshot(text: &str) -> String {
    text.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
}

fn extract_markdown_fenced_blocks_after(doc: &str, marker: &str, limit: usize) -> Vec<String> {
    let start = doc
        .find(marker)
        .unwrap_or_else(|| panic!("missing marker `{marker}` in doc"));
    let rest = &doc[start + marker.len()..];
    let mut blocks = Vec::new();
    let mut in_block = false;
    let mut current = Vec::new();

    for line in rest.lines() {
        if line.starts_with("## ") && !blocks.is_empty() && !in_block {
            break;
        }

        if line.starts_with("```") {
            if in_block {
                blocks.push(current.join("\n"));
                current.clear();
                in_block = false;
                if blocks.len() == limit {
                    break;
                }
            } else {
                in_block = true;
            }
            continue;
        }

        if in_block {
            current.push(line.to_string());
        }
    }

    blocks
}

fn write_many_check_diagnostics_fixture() -> (tempfile::TempDir, String) {
    let project = tempdir().expect("project");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    let source_path = project.path().join("src/main.liy");

    let mut program = String::from("module many.errors;\nfn main() -> Int {\n");
    for i in 0..25 {
        program.push_str(&format!("    let x{i} = not_defined_{i}();\n"));
    }
    program.push_str("    0\n}\n");
    fs::write(&source_path, program).expect("write many errors source");

    (project, source_path.to_string_lossy().to_string())
}

fn write_profile_demo_project(root: &std::path::Path) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module profile.demo;\n",
            "import std.io;\n",
            "fn main() -> Int effects { io } capabilities { io } {\n",
            "    print_int(7);\n",
            "    0\n",
            "}\n",
        ),
    )
    .expect("write profile demo source");
}

fn write_build_opt_project(root: &std::path::Path) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module build.opt;\n",
            "fn mix(x: Int, y: Int) -> Int {\n",
            "    x.wrapping_mul(31).wrapping_add(y) ^ y.wrapping_mul(17)\n",
            "}\n",
            "fn main() -> Int {\n",
            "    let mut i = 0;\n",
            "    let mut acc = 1;\n",
            "    while i < 50000 {\n",
            "        acc = mix(acc, i);\n",
            "        i = i + 1;\n",
            "    };\n",
            "    acc\n",
            "}\n",
        ),
    )
    .expect("write build opt source");
}

fn write_symbol_query_fixture(root: &std::path::Path) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("liyana.toml"),
        "[package]\nname = \"symbol_query_fixture\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write symbol query liyana.toml");
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module demo.search;\n",
            "struct User[T] {\n",
            "    name: String,\n",
            "    age: Int,\n",
            "    meta: T,\n",
            "} invariant age >= 0\n",
            "\n",
            "enum AppError {\n",
            "    NotFound,\n",
            "    InvalidInput(String),\n",
            "}\n",
            "\n",
            "fn validate_user[T](user: User[T]) -> Bool effects { io } capabilities { io } ",
            "requires user.age >= 0 ensures result == true {\n",
            "    true\n",
            "}\n",
            "\n",
            "fn helper() -> Int {\n",
            "    0\n",
            "}\n",
            "\n",
            "fn main() -> Int {\n",
            "    0\n",
            "}\n",
        ),
    )
    .expect("write symbol query fixture");
    fs::write(
        root.join("src/admin.liy"),
        concat!(
            "module demo.admin;\n",
            "struct Audit[T] {\n",
            "    item: T,\n",
            "}\n",
            "\n",
            "fn save_audit[T](audit: Audit[T]) -> Bool effects { fs } capabilities { fs } {\n",
            "    true\n",
            "}\n",
        ),
    )
    .expect("write symbol query admin fixture");
}

fn write_context_fixture(root: &std::path::Path) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("liyana.toml"),
        "[package]\nname = \"context_fixture\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write context fixture manifest");
    fs::write(
        root.join("src/models.liy"),
        concat!(
            "module demo.context.models;\n",
            "pub struct User {\n",
            "    pub age: Int,\n",
            "} invariant age >= 0\n",
        ),
    )
    .expect("write context models fixture");
    fs::write(
        root.join("src/validators.liy"),
        concat!(
            "module demo.context.validators;\n",
            "import demo.context.models;\n",
            "\n",
            "pub fn normalize_age(age: Int) -> Int requires age >= 0 ensures result >= 0 {\n",
            "    age\n",
            "}\n",
            "\n",
            "pub fn validate_user(user: User) -> Bool requires user.age >= 0 ensures result == true {\n",
            "    normalize_age(user.age) >= 0\n",
            "}\n",
        ),
    )
    .expect("write context validators fixture");
    fs::write(
        root.join("src/workflow.liy"),
        concat!(
            "module demo.context.workflow;\n",
            "import demo.context.models;\n",
            "import demo.context.validators;\n",
            "\n",
            "pub enum AppError {\n",
            "    InvalidInput,\n",
            "}\n",
            "\n",
            "pub fn process_user(user: User) -> Result[Int, AppError] requires user.age >= 0 ensures true {\n",
            "    if validate_user(user) {\n",
            "        Ok(1)\n",
            "    } else {\n",
            "        Err(InvalidInput())\n",
            "    }\n",
            "}\n",
        ),
    )
    .expect("write context workflow fixture");
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module demo.context.app;\n",
            "import demo.context.models;\n",
            "import demo.context.workflow;\n",
            "\n",
            "fn orchestrate() -> Int {\n",
            "    match process_user(User { age: 1 }) {\n",
            "        Ok(v) => v,\n",
            "        Err(_) => 0,\n",
            "    }\n",
            "}\n",
            "\n",
            "fn main() -> Int {\n",
            "    orchestrate()\n",
            "}\n",
        ),
    )
    .expect("write context main fixture");
    fs::write(
        root.join("src/tests_support.liy"),
        concat!(
            "module demo.context.tests;\n",
            "import demo.context.models;\n",
            "import demo.context.workflow;\n",
            "\n",
            "fn test_process_user_ok() -> Int {\n",
            "    match process_user(User { age: 1 }) {\n",
            "        Ok(v) => v,\n",
            "        Err(_) => 0,\n",
            "    }\n",
            "}\n",
        ),
    )
    .expect("write context tests fixture");
}

fn write_directory_template_literal_fixture(root: &std::path::Path) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("liyana.toml"),
        "[package]\nname = \"template_dir_fixture\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write template fixture manifest");
    fs::write(
        root.join("src/render.liy"),
        concat!(
            "module demo.template.render;\n",
            "import std.string;\n",
            "\n",
            "pub fn render_value(value: Int) -> String {\n",
            "    let value_text = int_to_string(value);\n",
            "    f\"value={value_text}\"\n",
            "}\n",
        ),
    )
    .expect("write template render source");
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module demo.template.main;\n",
            "import std.io;\n",
            "import demo.template.render;\n",
            "\n",
            "fn main() -> Int effects { io } capabilities { io } {\n",
            "    io.println_str(render_value(7));\n",
            "    0\n",
            "}\n",
        ),
    )
    .expect("write template main source");
}

fn write_synthesize_fixture(root: &std::path::Path) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::create_dir_all(root.join("specs")).expect("mkdir specs");
    fs::write(
        root.join("liyana.toml"),
        "[package]\nname = \"spec_first\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write synthesize liyana.toml");
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module demo.spec_first;\n",
            "struct User {\n",
            "    age: Int,\n",
            "    name: String,\n",
            "} invariant age >= 0\n",
            "\n",
            "enum ValidationError {\n",
            "    Internal,\n",
            "    EmptyName,\n",
            "}\n",
            "\n",
            "fn main() -> Int {\n",
            "    0\n",
            "}\n",
        ),
    )
    .expect("write synthesize source");
    fs::write(
        root.join("specs/validate_user.liy"),
        concat!(
            "spec fn validate_user(user: User) -> Result[Bool, ValidationError] {\n",
            "    requires user.age >= 0\n",
            "    ensures result == Ok(false)\n",
            "    effects { io }\n",
            "}\n",
        ),
    )
    .expect("write synthesize spec");
}

fn write_testgen_fixture(root: &std::path::Path) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("liyana.toml"),
        "[package]\nname = \"testgen_fixture\"\nversion = \"0.1.0\"\n",
    )
    .expect("write testgen liyana.toml");
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module demo.testgen;\n",
            "import std.io;\n\n",
            "pub struct User {\n",
            "    pub age: Int,\n",
            "} invariant age >= 0\n\n",
            "pub enum WorkflowState {\n",
            "    Idle,\n",
            "    Running(Int),\n",
            "    Failed,\n",
            "}\n\n",
            "pub fn normalize_age(age: Int) -> Int requires age >= 0 ensures result >= 0 {\n",
            "    age\n",
            "}\n\n",
            "pub(crate) fn emit_signal(x: Int) -> Int effects { io } capabilities { io } {\n",
            "    print_int(x);\n",
            "    x\n",
            "}\n",
        ),
    )
    .expect("write testgen source");
}

fn write_checkpoint_fixture(root: &std::path::Path) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("liyana.toml"),
        "[package]\nname = \"checkpoint_fixture\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write checkpoint liyana.toml");
    fs::write(root.join("liyana.lock"), "{\n  \"schema_version\": 2\n}\n")
        .expect("write checkpoint liyana.lock");
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module demo.checkpoint;\n",
            "fn main() -> Int {\n",
            "    0\n",
            "}\n",
        ),
    )
    .expect("write checkpoint source");
}

fn write_session_fixture(root: &std::path::Path) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("liyana.toml"),
        "[package]\nname = \"session_fixture\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write session liyana.toml");
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module demo.session;\n",
            "struct Config {\n",
            "    port: Int\n",
            "}\n",
            "\n",
            "fn helper_status(x: Int) -> Int {\n",
            "    x\n",
            "}\n",
            "\n",
            "fn default_config() -> Config {\n",
            "    Config { port: 7 }\n",
            "}\n",
            "\n",
            "fn handle_result(x: Result[Int, Int]) -> Int {\n",
            "    match x {\n",
            "        Ok(v) => v,\n",
            "        Err(e) => helper_status(e),\n",
            "    }\n",
            "}\n",
            "\n",
            "fn main() -> Int {\n",
            "    let cfg = default_config();\n",
            "    handle_result(Ok(cfg.port))\n",
            "}\n",
        ),
    )
    .expect("write session source");
}

fn write_api_conformance_fixture(root: &std::path::Path) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("liyana.toml"),
        "[package]\nname = \"api_conformance\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write api conformance liyana.toml");
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module api_conformance.main;\n",
            "import api_conformance.math;\n",
            "import api_conformance.models;\n",
            "\n",
            "fn handle_result(user: User, amount: Int) -> Int {\n",
            "    math.add(40, amount)\n",
            "}\n",
        ),
    )
    .expect("write api conformance main");
    fs::write(
        root.join("src/math.liy"),
        concat!(
            "module api_conformance.math;\n",
            "\n",
            "pub fn add(x: Int, y: Int) -> Int {\n",
            "    x + y\n",
            "}\n",
        ),
    )
    .expect("write api conformance math");
    fs::write(
        root.join("src/models.liy"),
        concat!(
            "module api_conformance.models;\n",
            "\n",
            "pub struct User {\n",
            "    id: Int,\n",
            "}\n",
            "\n",
            "pub enum AppError {\n",
            "    NotFound,\n",
            "}\n",
        ),
    )
    .expect("write api conformance models");
}

fn read_clang_opt_level(telemetry_path: &std::path::Path) -> String {
    let events = read_events(telemetry_path).expect("read telemetry events");
    events
        .into_iter()
        .find_map(|event| {
            if event.kind == "phase"
                && event.command == "codegen"
                && event.phase.as_deref() == Some("clang_compile")
                && event.status.as_deref() == Some("ok")
            {
                event
                    .attrs
                    .get("opt_level")
                    .and_then(|value| value.as_str())
                    .map(ToString::to_string)
            } else {
                None
            }
        })
        .expect("clang compile telemetry event with opt_level")
}
fn write_leak_clean_project(root: &std::path::Path) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module leak.clean;\n",
            "import std.io;\n",
            "import std.map;\n",
            "import std.vec;\n",
            "struct Entry { name: String, tags: Vec[String] }\n",
            "fn entry(i: Int) -> Entry {\n",
            "    Entry { name: f\"entry {i}\", tags: [f\"tag {i}\"] }\n",
            "}\n",
            "fn main() -> Int effects { io } capabilities { io } {\n",
            "    let index: Map[String, Int] = map.new_map();\n",
            "    let mut entries: Vec[Entry] = vec.new_vec();\n",
            "    for i in 0..10 {\n",
            "        let item = entry(i);\n",
            "        let _ = map.insert(index, item.name, i);\n",
            "        entries = vec.push(entries, item);\n",
            "    }\n",
            "    let suffix = f\"of {entries.len}\";\n",
            "    let describe = |e: Entry| -> String { f\"{e.name} {e.tags[0]} {suffix}\" };\n",
            "    println_str(describe(entries[9]));\n",
            "    if map.size(index) == 10 { 0 } else { 1 }\n",
            "}\n",
        ),
    )
    .expect("write leak clean source");
}

fn write_leak_positive_project(root: &std::path::Path) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module leak.positive;\n",
            "import std.concurrent;\n",
            // A lock whose value has a copy of the lock is never closed, so the text in
            // the value stays too.
            "struct Node { name: String, link: Option[Mutex[Node]] }\n",
            "fn main() -> Int effects { concurrency } capabilities { concurrency } {\n",
            "    let node: Mutex[Node] = new_mutex(Node { name: \"loop\", link: None() });\n",
            "    match lock(node) {\n",
            "        Ok(guard) => unlock_guard(guard_set(guard, Node { name: f\"loop {1}\", link: Some(node) })),\n",
            "        Err(_) => (),\n",
            "    };\n",
            "    0\n",
            "}\n",
        ),
    )
    .expect("write leak-positive source");
}

fn write_bench_fixture(root: &std::path::Path) -> (PathBuf, String) {
    let dataset_rel = "benchdata";
    let dataset_dir = root.join(dataset_rel);
    fs::create_dir_all(&dataset_dir).expect("mkdir bench dataset");

    let mut source = String::from("module bench.demo;\n");
    for index in 0..220 {
        source.push_str(&format!("fn value_{index}() -> Int {{ {index} }}\n"));
    }
    source.push_str("fn main() -> Int {\n    value_219()\n}\n");
    fs::write(dataset_dir.join("main.liy"), source).expect("write bench source");

    let budget_path = root.join("budget.json");
    fs::write(
        &budget_path,
        format!(
            concat!(
                "{{\n",
                "  \"dataset\": \"{dataset_rel}\",\n",
                "  \"iterations\": 1,\n",
                "  \"parser_ms_max\": 10000.0,\n",
                "  \"typecheck_ms_max\": 10000.0,\n",
                "  \"codegen_ms_max\": 10000.0,\n",
                "  \"regression_tolerance_pct\": 10.0\n",
                "}}\n"
            ),
            dataset_rel = dataset_rel
        ),
    )
    .expect("write bench budget");

    (budget_path, dataset_rel.to_string())
}

fn make_diag(code: &str, message: &str, file: &str, start: usize, end: usize) -> Diagnostic {
    Diagnostic {
        code: code.to_string(),
        severity: Severity::Error,
        message: message.to_string(),
        spans: vec![DiagnosticSpan {
            file: file.to_string(),
            start,
            end,
            label: Some("label".to_string()),
            ..DiagnosticSpan::default()
        }],
        help: vec!["help".to_string()],
        suggested_fixes: vec![],
        reasoning: None,
        tried_call: None,
        clause: None,
    }
}

struct DaemonHarness {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl DaemonHarness {
    fn spawn(cwd: &std::path::Path) -> Self {
        Self::spawn_with_env(cwd, &[])
    }

    fn spawn_with_env(cwd: &std::path::Path, envs: &[(&str, &str)]) -> Self {
        let mut child = Command::new(support::liyana())
            .arg("daemon")
            .current_dir(cwd)
            .envs(envs.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn daemon");
        let stdin = child.stdin.take().expect("daemon stdin");
        let stdout = BufReader::new(child.stdout.take().expect("daemon stdout"));
        Self {
            child,
            stdin,
            stdout,
        }
    }

    fn request(&mut self, payload: &Value) -> Value {
        let encoded = serde_json::to_string(payload).expect("encode request");
        self.stdin
            .write_all(encoded.as_bytes())
            .expect("write request");
        self.stdin.write_all(b"\n").expect("newline");
        self.stdin.flush().expect("flush request");

        let mut line = String::new();
        let read = self
            .stdout
            .read_line(&mut line)
            .expect("read daemon response");
        assert!(read > 0, "daemon closed unexpectedly");
        serde_json::from_str(&line).expect("decode daemon response")
    }

    fn shutdown(&mut self) {
        let _ = self.request(&json!({
            "jsonrpc": "2.0",
            "id": 99_999,
            "method": "shutdown",
            "params": {}
        }));
        let status = self.child.wait().expect("wait daemon");
        assert!(status.success(), "daemon exited with non-zero status");
    }
}

#[test]
fn cli_help_snapshots_are_stable() {
    let main_help = run_aic(&["--help"]);
    assert!(main_help.status.success());
    let main_help_text = String::from_utf8_lossy(&main_help.stdout);
    assert!(main_help_text.contains("Usage: liyana <COMMAND>"));
    for command in [
        "init",
        "setup",
        "cache",
        "check",
        "ast",
        "impact",
        "suggest-effects",
        "validate-call",
        "validate-type",
        "suggest",
        "context",
        "query",
        "symbols",
        "scaffold",
        "synthesize",
        "testgen",
        "checkpoint",
        "session",
        "patch",
        "coverage",
        "metrics",
        "bench",
        "diag",
        "explain",
        "fmt",
        "ir",
        "migrate",
        "build",
        "verify-intrinsics",
        "lsp",
        "daemon",
        "repl",
        "test",
        "grammar",
        "contract",
        "diff",
        "review",
        "run",
    ] {
        assert!(
            main_help_text.contains(command),
            "missing `{command}` in help output:\n{main_help_text}"
        );
    }

    let check_help = run_aic(&["check", "--help"]);
    assert!(check_help.status.success());
    let check_help_text = String::from_utf8_lossy(&check_help.stdout);
    assert!(check_help_text.contains("Usage: liyana check [OPTIONS] [INPUT]"));
    for flag in [
        "--json",
        "--sarif",
        "--show-holes",
        "--report-shares",
        "--offline",
        "--warn-unused",
        "--max-errors <N>",
    ] {
        assert!(
            check_help_text.contains(flag),
            "missing `{flag}` in check help:\n{check_help_text}"
        );
    }
    assert!(
        check_help_text.contains("[default: 20]"),
        "missing default in check help:\n{check_help_text}"
    );

    let ast_help = run_aic(&["ast", "--help"]);
    assert!(ast_help.status.success());
    let ast_help_text = String::from_utf8_lossy(&ast_help.stdout);
    assert!(ast_help_text.contains("Usage: liyana ast"));
    for flag in ["--json", "--offline"] {
        assert!(
            ast_help_text.contains(flag),
            "missing `{flag}` in ast help:\n{ast_help_text}"
        );
    }

    let context_help = run_aic(&["context", "--help"]);
    assert!(context_help.status.success());
    let context_help_text = String::from_utf8_lossy(&context_help.stdout);
    for flag in [
        "--for <TARGET>...",
        "--depth <N>",
        "--limit <N>",
        "--cursor <CURSOR>",
        "--project <PROJECT>",
        "--protocol <VERSION>",
        "--json",
    ] {
        assert!(
            context_help_text.contains(flag),
            "missing `{flag}` in context help:\n{context_help_text}"
        );
    }

    let synthesize_help = run_aic(&["synthesize", "--help"]);
    assert!(synthesize_help.status.success());
    let synthesize_help_text = String::from_utf8_lossy(&synthesize_help.stdout);
    for flag in [
        "--from <FROM>",
        "--project <PROJECT>",
        "--emit-dir <EMIT_DIR>",
        "--json",
    ] {
        assert!(
            synthesize_help_text.contains(flag),
            "missing `{flag}` in synthesize help:\n{synthesize_help_text}"
        );
    }

    let testgen_help = run_aic(&["testgen", "--help"]);
    assert!(testgen_help.status.success());
    let testgen_help_text = String::from_utf8_lossy(&testgen_help.stdout);
    for flag in [
        "--strategy <STRATEGY>",
        "--for <TARGET>...",
        "--project <PROJECT>",
        "--emit-dir <DIR>",
        "--seed <N>",
        "--json",
    ] {
        assert!(
            testgen_help_text.contains(flag),
            "missing `{flag}` in testgen help:\n{testgen_help_text}"
        );
    }

    let checkpoint_help = run_aic(&["checkpoint", "--help"]);
    assert!(checkpoint_help.status.success());
    let checkpoint_help_text = String::from_utf8_lossy(&checkpoint_help.stdout);
    for token in ["create", "list", "restore", "diff", "--json"] {
        assert!(
            checkpoint_help_text.contains(token),
            "missing `{token}` in checkpoint help:\n{checkpoint_help_text}"
        );
    }

    let checkpoint_create_help = run_aic(&["checkpoint", "create", "--help"]);
    assert!(checkpoint_create_help.status.success());
    let checkpoint_create_help_text = String::from_utf8_lossy(&checkpoint_create_help.stdout);
    assert!(
        checkpoint_create_help_text.contains("--project <PROJECT>"),
        "missing `--project <PROJECT>` in checkpoint create help:\n{checkpoint_create_help_text}"
    );

    let checkpoint_diff_help = run_aic(&["checkpoint", "diff", "--help"]);
    assert!(checkpoint_diff_help.status.success());
    let checkpoint_diff_help_text = String::from_utf8_lossy(&checkpoint_diff_help.stdout);
    for token in ["--to <TO>", "--project <PROJECT>"] {
        assert!(
            checkpoint_diff_help_text.contains(token),
            "missing `{token}` in checkpoint diff help:\n{checkpoint_diff_help_text}"
        );
    }

    let session_help = run_aic(&["session", "--help"]);
    assert!(session_help.status.success());
    let session_help_text = String::from_utf8_lossy(&session_help.stdout);
    for token in ["create", "list", "lock", "conflicts", "merge", "--json"] {
        assert!(
            session_help_text.contains(token),
            "missing `{token}` in session help:\n{session_help_text}"
        );
    }

    let session_lock_acquire_help = run_aic(&["session", "lock", "acquire", "--help"]);
    assert!(session_lock_acquire_help.status.success());
    let session_lock_acquire_help_text = String::from_utf8_lossy(&session_lock_acquire_help.stdout);
    for token in [
        "--for <TARGET>...",
        "--lease-ms <N>",
        "--operation-id <OPERATION_ID>",
        "--project <PROJECT>",
        "--now-ms <N>",
    ] {
        assert!(
            session_lock_acquire_help_text.contains(token),
            "missing `{token}` in session lock acquire help:\n{session_lock_acquire_help_text}"
        );
    }

    let verify_intrinsics_help = run_aic(&["verify-intrinsics", "--help"]);
    assert!(verify_intrinsics_help.status.success());
    let verify_intrinsics_help_text = String::from_utf8_lossy(&verify_intrinsics_help.stdout);
    assert!(
        verify_intrinsics_help_text.contains("Usage: liyana verify-intrinsics [OPTIONS] [INPUT]"),
        "verify-intrinsics help mismatch:\n{verify_intrinsics_help_text}"
    );
    assert!(
        verify_intrinsics_help_text.contains("--json"),
        "verify-intrinsics help missing --json:\n{verify_intrinsics_help_text}"
    );

    let bench_help = run_aic(&["bench", "--help"]);
    assert!(bench_help.status.success());
    let bench_help_text = String::from_utf8_lossy(&bench_help.stdout);
    for flag in [
        "--budget <BUDGET>",
        "--output <OUTPUT>",
        "--compare <BASELINE_JSON>",
    ] {
        assert!(
            bench_help_text.contains(flag),
            "missing `{flag}` in bench help:\n{bench_help_text}"
        );
    }

    let build_help = run_aic(&["build", "--help"]);
    assert!(build_help.status.success());
    let build_help_text = String::from_utf8_lossy(&build_help.stdout);
    for flag in ["--release", "--opt-level <LEVEL>"] {
        assert!(
            build_help_text.contains(flag),
            "missing `{flag}` in build help:\n{build_help_text}"
        );
    }
    let run_help = run_aic(&["run", "--help"]);
    assert!(run_help.status.success());
    let run_help_text = String::from_utf8_lossy(&run_help.stdout);
    for flag in [
        "--profile",
        "--release",
        "--opt-level <LEVEL>",
        "--propagate-exit-code",
        "--profile-output <PROFILE_OUTPUT>",
        "--check-leaks",
        "--asan",
        "--tsan",
    ] {
        assert!(
            run_help_text.contains(flag),
            "missing `{flag}` in run help:\n{run_help_text}"
        );
    }
    // Only for the gates that compare a program with its reference build.
    assert!(!run_help_text.contains("--count-every-copy"));

    let check_help = run_aic(&["check", "--help"]);
    assert!(check_help.status.success());
    assert_eq!(
        normalize_help_snapshot(&String::from_utf8_lossy(&check_help.stdout)),
        normalize_help_snapshot(include_str!("golden/e7/help_check.txt"))
    );

    let test_help = run_aic(&["test", "--help"]);
    assert!(test_help.status.success());
    let test_help_text = String::from_utf8_lossy(&test_help.stdout);
    for flag in [
        "--mode <MODE>",
        "--filter <FILTER>",
        "--seed <N>",
        "--replay <ID_OR_ARTIFACT>",
        "--output-dir <DIR>",
        "--json",
        "--update-golden",
        "--check-golden",
        "--timeout",
        "--jobs <N>",
        "--release",
        "--opt-level <LEVEL>",
    ] {
        assert!(
            test_help_text.contains(flag),
            "missing `{flag}` in test help:\n{test_help_text}"
        );
    }
    assert_eq!(
        normalize_help_snapshot(&test_help_text),
        normalize_help_snapshot(include_str!("golden/e7/help_test.txt"))
    );
}

#[test]
fn query_and_symbols_commands_emit_deterministic_json_payloads() {
    let project = tempdir().expect("tempdir");
    write_symbol_query_fixture(project.path());

    let query = run_aic_in_dir(
        project.path(),
        &[
            "query",
            "--project",
            ".",
            "--kind",
            "function",
            "--name",
            "validate*",
            "--module",
            "demo.search",
            "--effects",
            "io",
            "--has-contract",
            "--generic-over",
            "T",
            "--json",
        ],
    );
    assert_eq!(query.status.code(), Some(0));
    let query_json: Value = serde_json::from_slice(&query.stdout).expect("query json");
    assert_eq!(query_json["schema_version"], "1.0");
    assert_eq!(query_json["command"], "query");
    assert_eq!(query_json["matched_symbols"], 1);
    assert_eq!(query_json["filters"]["module"], "demo.search");
    assert_eq!(query_json["filters"]["has_contract"], true);
    assert_eq!(query_json["symbols"][0]["name"], "validate_user");
    assert_eq!(query_json["symbols"][0]["kind"], "function");
    assert_eq!(query_json["symbols"][0]["effects"][0], "io");
    assert!(query_json["symbols"][0]["contracts"]["requires"].is_string());
    assert!(query_json["symbols"][0]["contracts"]["ensures"].is_string());

    let symbols = run_aic_in_dir(project.path(), &["symbols", "--project", ".", "--json"]);
    assert_eq!(symbols.status.code(), Some(0));
    let symbols_json: Value = serde_json::from_slice(&symbols.stdout).expect("symbols json");
    assert_eq!(symbols_json["schema_version"], "1.0");
    assert_eq!(symbols_json["command"], "symbols");
    assert_eq!(symbols_json["symbol_count"], 11);
    let entries = symbols_json["symbols"].as_array().expect("symbols array");
    assert!(entries
        .iter()
        .any(|entry| entry["name"] == "User" && entry["kind"] == "struct"));
    assert!(entries
        .iter()
        .any(|entry| entry["name"] == "validate_user" && entry["kind"] == "function"));
    assert!(entries
        .iter()
        .any(|entry| entry["name"] == "User" && entry["contracts"]["invariant"] == "age >= 0"));
    assert_eq!(symbols_json["files_scanned"], 2);
    assert_eq!(symbols_json["files_indexed"], 2);
    assert_eq!(symbols_json["files_skipped"], 0);
    assert_eq!(
        symbols_json["skipped_files"]
            .as_array()
            .expect("symbols skipped files")
            .len(),
        0
    );
}

#[test]
fn query_and_symbols_report_partial_index_metadata_when_parse_errors_exist() {
    let project = tempdir().expect("tempdir");
    write_symbol_query_fixture(project.path());
    fs::write(
        project.path().join("src/broken.liy"),
        "module demo.broken;\nfn broken( -> Int { 0 }\n",
    )
    .expect("write broken source");

    let query_first = run_aic_in_dir(project.path(), &["query", "--project", ".", "--json"]);
    let query_second = run_aic_in_dir(project.path(), &["query", "--project", ".", "--json"]);
    assert_eq!(query_first.status.code(), Some(0));
    assert_eq!(query_second.status.code(), Some(0));
    assert_eq!(
        query_first.stdout, query_second.stdout,
        "query --json output with partial index must be deterministic"
    );
    let query_json: Value = serde_json::from_slice(&query_first.stdout).expect("query json");
    assert_eq!(query_json["ok"], true);
    assert_eq!(query_json["files_scanned"], 3);
    assert_eq!(query_json["files_indexed"], 2);
    assert_eq!(query_json["files_skipped"], 1);
    let skipped = query_json["skipped_files"]
        .as_array()
        .expect("query skipped files");
    assert_eq!(skipped.len(), 1);
    assert!(
        skipped[0]["file"]
            .as_str()
            .is_some_and(|path| path.ends_with("src/broken.liy")),
        "expected broken file path in query skipped files: {query_json:#}"
    );
    assert!(skipped[0]["summary"].as_str().is_some());

    let symbols = run_aic_in_dir(project.path(), &["symbols", "--project", ".", "--json"]);
    assert_eq!(symbols.status.code(), Some(0));
    let symbols_json: Value = serde_json::from_slice(&symbols.stdout).expect("symbols json");
    assert_eq!(symbols_json["ok"], true);
    assert_eq!(symbols_json["files_scanned"], 3);
    assert_eq!(symbols_json["files_indexed"], 2);
    assert_eq!(symbols_json["files_skipped"], 1);
    let symbols_skipped = symbols_json["skipped_files"]
        .as_array()
        .expect("symbols skipped files");
    assert_eq!(symbols_skipped.len(), 1);
    assert!(
        symbols_skipped[0]["file"]
            .as_str()
            .is_some_and(|path| path.ends_with("src/broken.liy")),
        "expected broken file path in symbols skipped files: {symbols_json:#}"
    );

    let query_text = run_aic_in_dir(project.path(), &["query", "--project", "."]);
    assert_eq!(query_text.status.code(), Some(0));
    let query_text_stdout = String::from_utf8_lossy(&query_text.stdout);
    assert!(query_text_stdout.contains("index warnings:"));
    assert!(query_text_stdout.contains("broken.liy"));
}

#[test]
fn query_and_symbols_strict_index_fail_when_files_are_skipped() {
    let project = tempdir().expect("tempdir");
    write_symbol_query_fixture(project.path());
    fs::write(
        project.path().join("src/broken.liy"),
        "module demo.broken;\nfn broken( -> Int { 0 }\n",
    )
    .expect("write broken source");

    let query = run_aic_in_dir(
        project.path(),
        &["query", "--project", ".", "--strict-index", "--json"],
    );
    assert_eq!(query.status.code(), Some(1));
    let query_json: Value = serde_json::from_slice(&query.stdout).expect("query strict json");
    assert_eq!(query_json["ok"], false);
    assert_eq!(query_json["error"]["code"], "symbol_index_partial");
    assert_eq!(query_json["files_skipped"], 1);

    let symbols = run_aic_in_dir(
        project.path(),
        &["symbols", "--project", ".", "--strict-index", "--json"],
    );
    assert_eq!(symbols.status.code(), Some(1));
    let symbols_json: Value = serde_json::from_slice(&symbols.stdout).expect("symbols strict json");
    assert_eq!(symbols_json["ok"], false);
    assert_eq!(symbols_json["error"]["code"], "symbol_index_partial");
    assert_eq!(symbols_json["files_skipped"], 1);
}

#[test]
fn query_command_covers_each_filter_dimension() {
    let project = tempdir().expect("tempdir");
    write_symbol_query_fixture(project.path());

    let kind = run_aic_in_dir(
        project.path(),
        &["query", "--project", ".", "--kind", "struct", "--json"],
    );
    assert_eq!(kind.status.code(), Some(0));
    let kind_json: Value = serde_json::from_slice(&kind.stdout).expect("kind query json");
    assert_eq!(kind_json["matched_symbols"], 2);
    assert!(kind_json["symbols"]
        .as_array()
        .expect("kind query symbols")
        .iter()
        .all(|entry| entry["kind"] == "struct"));

    let name = run_aic_in_dir(
        project.path(),
        &["query", "--project", ".", "--name", "validate*", "--json"],
    );
    assert_eq!(name.status.code(), Some(0));
    let name_json: Value = serde_json::from_slice(&name.stdout).expect("name query json");
    assert_eq!(name_json["matched_symbols"], 1);
    assert_eq!(name_json["symbols"][0]["name"], "validate_user");

    let module = run_aic_in_dir(
        project.path(),
        &[
            "query",
            "--project",
            ".",
            "--module",
            "demo.admin",
            "--json",
        ],
    );
    assert_eq!(module.status.code(), Some(0));
    let module_json: Value = serde_json::from_slice(&module.stdout).expect("module query json");
    assert_eq!(module_json["matched_symbols"], 3);
    assert!(module_json["symbols"]
        .as_array()
        .expect("module query symbols")
        .iter()
        .all(|entry| entry["module"] == "demo.admin"));

    let effects = run_aic_in_dir(
        project.path(),
        &["query", "--project", ".", "--effects", "io", "--json"],
    );
    assert_eq!(effects.status.code(), Some(0));
    let effects_json: Value = serde_json::from_slice(&effects.stdout).expect("effects query json");
    assert_eq!(effects_json["matched_symbols"], 1);
    assert_eq!(effects_json["symbols"][0]["name"], "validate_user");

    let has_contract = run_aic_in_dir(
        project.path(),
        &["query", "--project", ".", "--has-contract", "--json"],
    );
    assert_eq!(has_contract.status.code(), Some(0));
    let has_contract_json: Value =
        serde_json::from_slice(&has_contract.stdout).expect("has-contract query json");
    assert_eq!(has_contract_json["matched_symbols"], 2);
    assert!(has_contract_json["symbols"]
        .as_array()
        .expect("contract query symbols")
        .iter()
        .any(|entry| entry["contracts"]["invariant"] == "age >= 0"));
    assert!(has_contract_json["symbols"]
        .as_array()
        .expect("contract query symbols")
        .iter()
        .any(|entry| entry["contracts"]["requires"] == "user.age >= 0"));

    let generic = run_aic_in_dir(
        project.path(),
        &["query", "--project", ".", "--generic-over", "T", "--json"],
    );
    assert_eq!(generic.status.code(), Some(0));
    let generic_json: Value = serde_json::from_slice(&generic.stdout).expect("generic query json");
    assert_eq!(generic_json["matched_symbols"], 4);
    assert!(generic_json["symbols"]
        .as_array()
        .expect("generic query symbols")
        .iter()
        .all(|entry| entry["generics"]
            .as_array()
            .expect("generics")
            .iter()
            .any(|value| value == "T")));
}

#[test]
fn query_command_rejects_invalid_filter_combinations_stably() {
    let project = tempdir().expect("tempdir");
    write_symbol_query_fixture(project.path());

    let text = run_aic_in_dir(
        project.path(),
        &[
            "query",
            "--project",
            ".",
            "--has-contract",
            "--has-requires",
        ],
    );
    assert_eq!(text.status.code(), Some(2));
    let text_stderr = String::from_utf8_lossy(&text.stderr);
    assert!(text_stderr.contains("query: unsupported filter combination"));
    assert!(text_stderr.contains("--has-contract cannot be combined"));

    let json = run_aic_in_dir(
        project.path(),
        &[
            "query",
            "--project",
            ".",
            "--kind",
            "function",
            "--has-invariant",
            "--json",
        ],
    );
    assert_eq!(json.status.code(), Some(2));
    let json_value: Value = serde_json::from_slice(&json.stdout).expect("invalid query json");
    assert_eq!(json_value["ok"], false);
    assert_eq!(
        json_value["error"]["code"],
        "unsupported_filter_combination"
    );
    assert!(json_value["error"]["details"]
        .as_array()
        .expect("error details")
        .iter()
        .any(|detail| detail == "--has-invariant is only supported with --kind struct"));
}

#[test]
fn query_and_symbols_help_include_stable_flags() {
    let query_help = run_aic(&["query", "--help"]);
    assert_eq!(query_help.status.code(), Some(0));
    let query_help_text = String::from_utf8_lossy(&query_help.stdout);
    for flag in [
        "--kind <KIND>",
        "--name <NAME>",
        "--module <MODULE>",
        "--effects <EFFECT>",
        "--has-contract",
        "--generic-over <TYPE_PARAM>",
        "--limit <N>",
        "--strict-index",
        "--json",
    ] {
        assert!(
            query_help_text.contains(flag),
            "missing `{flag}` in query help:\n{query_help_text}"
        );
    }

    let symbols_help = run_aic(&["symbols", "--help"]);
    assert_eq!(symbols_help.status.code(), Some(0));
    let symbols_help_text = String::from_utf8_lossy(&symbols_help.stdout);
    for flag in [
        "--project <PROJECT>",
        "--format <FORMAT>",
        "--strict-index",
        "--json",
    ] {
        assert!(
            symbols_help_text.contains(flag),
            "missing `{flag}` in symbols help:\n{symbols_help_text}"
        );
    }
}

#[test]
fn context_command_emits_ranked_context_window_payload() {
    let project = tempdir().expect("tempdir");
    write_context_fixture(project.path());

    let shallow = run_aic_in_dir(
        project.path(),
        &[
            "context",
            "--project",
            ".",
            "--for",
            "function",
            "process_user",
            "--depth",
            "1",
            "--json",
        ],
    );
    assert_eq!(
        shallow.status.code(),
        Some(0),
        "context stdout={}\nstderr={}",
        String::from_utf8_lossy(&shallow.stdout),
        String::from_utf8_lossy(&shallow.stderr)
    );
    let shallow_json: Value = serde_json::from_slice(&shallow.stdout).expect("context json");

    let first = run_aic_in_dir(
        project.path(),
        &[
            "context",
            "--project",
            ".",
            "--for",
            "function",
            "process_user",
            "--depth",
            "2",
            "--json",
        ],
    );
    assert_eq!(first.status.code(), Some(0));
    let first_json: Value = serde_json::from_slice(&first.stdout).expect("context json");
    assert_eq!(first_json["phase"], "context");
    assert_eq!(first_json["depth"], 2);
    assert_eq!(first_json["signature"], first_json["target"]["signature"]);
    assert_eq!(first_json["target"]["name"], "process_user");
    assert_eq!(first_json["target"]["kind"], "function");
    assert_eq!(first_json["target"]["module"], "demo.context.workflow");
    assert!(first_json["target"]["signature"]
        .as_str()
        .expect("target signature")
        .contains("fn process_user"));
    assert!(first_json["dependencies"]
        .as_array()
        .expect("dependencies")
        .iter()
        .any(|dependency| {
            dependency["name"] == "User"
                && dependency["kind"] == "struct"
                && dependency["relation"] == "signature_type"
        }));
    assert!(first_json["dependencies"]
        .as_array()
        .expect("dependencies")
        .iter()
        .any(|dependency| {
            dependency["name"] == "validate_user"
                && dependency["kind"] == "function"
                && dependency["relation"] == "call"
                && dependency["distance"] == 1
        }));
    assert!(first_json["dependencies"]
        .as_array()
        .expect("dependencies")
        .iter()
        .any(|dependency| {
            dependency["name"] == "normalize_age"
                && dependency["kind"] == "function"
                && dependency["relation"] == "call"
                && dependency["distance"] == 2
        }));
    assert!(first_json["callers"]
        .as_array()
        .expect("callers")
        .iter()
        .any(|caller| caller["name"] == "orchestrate" && caller["distance"] == 1));
    assert!(first_json["callers"]
        .as_array()
        .expect("callers")
        .iter()
        .any(|caller| caller["name"] == "test_process_user_ok" && caller["distance"] == 1));
    assert!(first_json["related_tests"]
        .as_array()
        .expect("related tests")
        .iter()
        .any(|name| name
            .as_str()
            .unwrap_or_default()
            .ends_with(".test_process_user_ok")));
    assert!(
        shallow_json["dependencies"]
            .as_array()
            .expect("shallow dependencies")
            .len()
            < first_json["dependencies"]
                .as_array()
                .expect("deep dependencies")
                .len(),
        "expected deeper traversal to expose additional dependencies"
    );

    let second = run_aic_in_dir(
        project.path(),
        &[
            "context",
            "--project",
            ".",
            "--for",
            "function",
            "process_user",
            "--depth",
            "2",
            "--json",
        ],
    );
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(
        first.stdout, second.stdout,
        "liyana context --json output must be deterministic"
    );
}

#[test]
fn context_command_applies_limit_and_reports_stable_invalid_targets() {
    let project = tempdir().expect("tempdir");
    write_context_fixture(project.path());

    let limited = run_aic_in_dir(
        project.path(),
        &[
            "context",
            "--project",
            ".",
            "--for",
            "function",
            "process_user",
            "--depth",
            "2",
            "--limit",
            "2",
            "--json",
        ],
    );
    assert_eq!(limited.status.code(), Some(0));
    let limited_json: Value = serde_json::from_slice(&limited.stdout).expect("limited context");
    assert_eq!(limited_json["limit"], 2);
    assert_eq!(
        limited_json["dependencies"].as_array().expect("deps").len(),
        2
    );
    assert_eq!(
        limited_json["callers"].as_array().expect("callers").len(),
        2
    );
    assert_eq!(
        limited_json["related_tests"]
            .as_array()
            .expect("tests")
            .len(),
        1
    );

    let invalid = run_aic_in_dir(
        project.path(),
        &[
            "context",
            "--project",
            ".",
            "--for",
            "function",
            "missing_target",
            "--depth",
            "2",
            "--json",
        ],
    );
    assert_eq!(invalid.status.code(), Some(1));
    assert!(invalid.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&invalid.stderr);
    assert!(
        stderr.contains("context: unknown context target `missing_target`"),
        "unexpected stderr: {stderr}"
    );
}

#[test]
fn context_command_gives_the_pages_of_a_section() {
    let project = tempdir().expect("tempdir");
    write_context_fixture(project.path());
    let context = |more: &[&str]| {
        let mut args = vec!["context", "--for", "process_user", "--depth", "2"];
        args.extend(more);
        run_aic_in_dir(project.path(), &args)
    };
    let json = |more: &[&str]| -> Value {
        let out = context(&[more, &["--json"]].concat());
        assert_eq!(out.status.code(), Some(0), "{more:?}");
        serde_json::from_slice(&out.stdout).expect("context json")
    };

    // A client that does not ask for the version sees no new field.
    let old = json(&["--limit", "1"]);
    assert_eq!(old["protocol_version"], "1.0");
    assert!(old.get("sections").is_none() && old.get("revision").is_none());

    let whole = json(&["--protocol", "1.1"]);
    let mut answer = json(&["--protocol", "1.1", "--limit", "1"]);
    assert_eq!(answer["protocol_version"], "1.1");
    assert_eq!(answer["sections"]["related_tests"]["complete"], true);
    let mut callers = Vec::new();
    let mut first_cursor = None;
    loop {
        callers.extend(answer["callers"].as_array().expect("callers").clone());
        let page = &answer["sections"]["callers"];
        assert_eq!(page["total"], 3);
        let Some(cursor) = page["next_cursor"].as_str().map(str::to_string) else {
            assert_eq!(page["complete"], true);
            break;
        };
        answer = json(&["--cursor", &cursor, "--limit", "1"]);
        assert_eq!(answer["protocol_version"], "1.1");
        assert!(answer.get("dependencies").is_none());
        first_cursor.get_or_insert(cursor);
    }
    assert_eq!(Value::from(callers), whole["callers"]);

    let text = |more: &[&str]| String::from_utf8_lossy(&context(more).stdout).into_owned();
    assert!(text(&["--limit", "1"]).contains("callers (1 to 1 of 3):"));
    assert!(text(&[]).contains("callers (3):"));
    let cursor = first_cursor.expect("a cursor");
    let rest = text(&["--cursor", &cursor]);
    assert!(rest.contains("callers (2 to 3 of 3):") && !rest.contains("dependencies"));

    for wrong in [
        ["--limit", "0"],
        ["--limit", "-1"],
        ["--cursor", "callers.1"],
    ] {
        assert_eq!(context(&wrong).status.code(), Some(2), "{wrong:?}");
    }
    let main = project.path().join("src/main.liy");
    let newer = fs::read_to_string(&main).expect("main") + "fn more() -> Int { orchestrate() }\n";
    fs::write(&main, newer).expect("a newer main");
    let stale = context(&["--cursor", &cursor, "--json"]);
    assert_eq!(stale.status.code(), Some(1));
    assert!(stale.stdout.is_empty());
    let error = String::from_utf8_lossy(&stale.stderr);
    assert!(
        error.contains("context: the cursor is out of date"),
        "{error}"
    );
}

#[test]
fn scaffold_command_generates_wave1_templates() {
    let strukt = run_aic(&[
        "scaffold",
        "struct",
        "User",
        "--field",
        "name:String",
        "--field",
        "age:Int",
        "--with-invariant",
        "age >= 0",
    ]);
    assert_eq!(strukt.status.code(), Some(0));
    let struct_text = String::from_utf8_lossy(&strukt.stdout);
    assert!(struct_text.contains("struct User {"));
    assert!(struct_text.contains("name: String"));
    assert!(struct_text.contains("invariant age >= 0"));

    let function = run_aic(&[
        "scaffold",
        "fn",
        "process_user",
        "--param",
        "u:User",
        "--return",
        "Result[Int, AppError]",
        "--effect",
        "io",
        "--requires",
        "u.age >= 0",
        "--ensures",
        "true",
        "--json",
    ]);
    assert_eq!(function.status.code(), Some(0));
    let function_json: Value = serde_json::from_slice(&function.stdout).expect("scaffold fn json");
    assert_eq!(function_json["kind"], "fn");
    assert_eq!(function_json["name"], "process_user");
    assert!(function_json["content"]
        .as_str()
        .expect("content")
        .contains("effects { io }"));

    let match_scaffold = run_aic(&[
        "scaffold",
        "match",
        "my_result",
        "--arm",
        "Ok(v)=>v",
        "--arm",
        "Err(e)=>0",
        "--exhaustive",
    ]);
    assert_eq!(match_scaffold.status.code(), Some(0));
    let match_text = String::from_utf8_lossy(&match_scaffold.stdout);
    assert!(match_text.contains("Ok(v) => v"));
    assert!(!match_text.contains("_ =>"));

    let test_scaffold = run_aic(&["scaffold", "test", "--for", "process_user"]);
    assert_eq!(test_scaffold.status.code(), Some(0));
    let test_text = String::from_utf8_lossy(&test_scaffold.stdout);
    assert!(test_text.contains("#[test]"));
    assert!(test_text.contains("compile-fail fixture template"));
    assert!(!test_text.contains("/* args */"));
}

#[test]
fn scaffold_outputs_are_compile_clean_for_happy_path_inputs() {
    let project = tempdir().expect("tempdir");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    fs::create_dir_all(project.path().join("tests")).expect("mkdir tests");
    fs::write(
        project.path().join("liyana.toml"),
        "[package]\nname = \"scaffold_happy_path\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write manifest");

    let strukt = run_aic(&[
        "scaffold",
        "struct",
        "User",
        "--field",
        "name:String",
        "--field",
        "age:Int",
        "--with-invariant",
        "age >= 0",
    ]);
    assert_eq!(strukt.status.code(), Some(0));
    let enum_out = run_aic(&[
        "scaffold",
        "enum",
        "AppError",
        "--variant",
        "NotFound",
        "--variant",
        "InvalidInput:String",
    ]);
    assert_eq!(enum_out.status.code(), Some(0));
    let function = run_aic(&[
        "scaffold",
        "fn",
        "process_user",
        "--param",
        "u:User",
        "--return",
        "Result[Int, AppError]",
        "--effect",
        "io",
        "--capability",
        "io",
        "--requires",
        "u.age >= 0",
        "--ensures",
        "true",
    ]);
    assert_eq!(function.status.code(), Some(0));
    let match_out = run_aic(&[
        "scaffold",
        "match",
        "maybe_user",
        "--arm",
        "Some(v)=>v.age",
        "--arm",
        "None=>0",
        "--exhaustive",
    ]);
    assert_eq!(match_out.status.code(), Some(0));
    let test_out = run_aic(&["scaffold", "test", "--for", "process_user"]);
    assert_eq!(test_out.status.code(), Some(0));

    let main_source = format!(
        "module scaffold.happy_path;\n\n{}\n\n{}\n\n{}\n\nfn render_age(maybe_user: Option[User]) -> Int {{\n    {}\n}}\n\nfn main() -> Int {{\n    let user = User {{name: \"Ada\", age: 42}};\n    render_age(Some(user))\n}}\n",
        String::from_utf8_lossy(&strukt.stdout).trim(),
        String::from_utf8_lossy(&enum_out.stdout).trim(),
        String::from_utf8_lossy(&function.stdout).trim(),
        String::from_utf8_lossy(&match_out.stdout)
            .lines()
            .map(|line| {
                if line.trim().is_empty() {
                    String::new()
                } else {
                    format!("    {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    );
    fs::write(project.path().join("src/main.liy"), main_source).expect("write source");
    fs::write(
        project.path().join("tests/generated_tests.liy"),
        String::from_utf8_lossy(&test_out.stdout).as_ref(),
    )
    .expect("write generated tests");

    let check = run_aic_in_dir(project.path(), &["check", "src/main.liy"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "check failed: {}",
        String::from_utf8_lossy(&check.stderr)
    );

    let harness = run_aic_in_dir(project.path(), &["test", ".", "--json"]);
    assert_eq!(
        harness.status.code(),
        Some(0),
        "liyana test failed: {}",
        String::from_utf8_lossy(&harness.stderr)
    );
    let harness_json: Value = serde_json::from_slice(&harness.stdout).expect("test json");
    assert_eq!(harness_json["failed"], 0);
    assert_eq!(harness_json["total"], 1);
}

#[test]
fn scaffold_command_rejects_invalid_specs_with_usage_errors() {
    let bad_field = run_aic(&["scaffold", "struct", "User", "--field", "name"]);
    assert_eq!(bad_field.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_field.stderr)
        .contains("scaffold: invalid spec `name`: expected name:type"));

    let bad_return = run_aic(&["scaffold", "fn", "build_user", "--return", "User"]);
    assert_eq!(bad_return.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_return.stderr).contains("unsupported return type `User`"));

    let missing_body = run_aic(&["scaffold", "match", "value", "--arm", "Some(v)"]);
    assert_eq!(missing_body.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing_body.stderr).contains("each --arm to include =>BODY"));

    let missing_fallback = run_aic(&["scaffold", "match", "value", "--arm", "Some(v)=>v"]);
    assert_eq!(missing_fallback.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&missing_fallback.stderr).contains("explicit _=>BODY fallback arm")
    );
}

#[test]
fn scaffold_help_and_docs_are_consistent() {
    let scaffold_help = run_aic(&["scaffold", "--help"]);
    assert_eq!(scaffold_help.status.code(), Some(0));
    let scaffold_help_text = String::from_utf8_lossy(&scaffold_help.stdout);
    for flag in ["struct", "enum", "fn", "match", "test", "--json"] {
        assert!(
            scaffold_help_text.contains(flag),
            "missing `{flag}` in scaffold help:\n{scaffold_help_text}"
        );
    }

    let fn_help = run_aic(&["scaffold", "fn", "--help"]);
    assert_eq!(fn_help.status.code(), Some(0));
    let fn_help_text = String::from_utf8_lossy(&fn_help.stdout);
    for flag in [
        "--param <NAME:TYPE>",
        "--return <TYPE>",
        "--effect <EFFECT>",
        "--capability <CAP>",
        "--requires <REQUIRES>",
        "--ensures <ENSURES>",
    ] {
        assert!(
            fn_help_text.contains(flag),
            "missing `{flag}` in scaffold fn help:\n{fn_help_text}"
        );
    }

    let match_help = run_aic(&["scaffold", "match", "--help"]);
    assert_eq!(match_help.status.code(), Some(0));
    let match_help_text = String::from_utf8_lossy(&match_help.stdout);
    for flag in ["--arm <PATTERN=>BODY>", "--exhaustive"] {
        assert!(
            match_help_text.contains(flag),
            "missing `{flag}` in scaffold match help:\n{match_help_text}"
        );
    }

    let scaffold_doc = fs::read_to_string(repo_root().join("docs/agent-tooling/scaffold-guide.md"))
        .expect("read scaffold guide");
    let readme = fs::read_to_string(repo_root().join("docs/agent-tooling/README.md"))
        .expect("read agent tooling readme");
    let cli_contract_doc =
        fs::read_to_string(repo_root().join("docs/cli-contract.md")).expect("read cli contract");
    let playbook =
        fs::read_to_string(repo_root().join("docs/agent-tooling/liyana-command-playbook.md"))
            .expect("read playbook");
    let ai_impl = fs::read_to_string(repo_root().join("docs/maintainer/implementation/tools.md"))
        .expect("read ai agent implementation");

    assert!(readme.contains("scaffold-guide.md"));
    assert!(cli_contract_doc.contains("Stable `scaffold` flags include"));
    assert!(playbook.contains("liyana scaffold struct|enum|fn|match|test"));
    assert!(ai_impl.contains("docs/agent-tooling/scaffold-guide.md"));

    let struct_blocks = extract_markdown_fenced_blocks_after(&scaffold_doc, "## Struct", 2);
    let struct_out = run_aic(&[
        "scaffold",
        "struct",
        "User",
        "--field",
        "name:String",
        "--field",
        "age:Int",
        "--with-invariant",
        "age >= 0",
    ]);
    assert_eq!(struct_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&struct_out.stdout).trim(),
        struct_blocks[1].trim()
    );

    let enum_blocks = extract_markdown_fenced_blocks_after(&scaffold_doc, "## Enum", 2);
    let enum_out = run_aic(&[
        "scaffold",
        "enum",
        "AppError",
        "--variant",
        "NotFound",
        "--variant",
        "InvalidInput:String",
    ]);
    assert_eq!(enum_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&enum_out.stdout).trim(),
        enum_blocks[1].trim()
    );

    let fn_blocks = extract_markdown_fenced_blocks_after(&scaffold_doc, "## Function", 2);
    let fn_out = run_aic(&[
        "scaffold",
        "fn",
        "process_user",
        "--param",
        "u:User",
        "--return",
        "Result[Int, AppError]",
        "--effect",
        "io",
        "--capability",
        "io",
        "--requires",
        "u.age >= 0",
        "--ensures",
        "true",
    ]);
    assert_eq!(fn_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&fn_out.stdout).trim(),
        fn_blocks[1].trim()
    );

    let match_blocks = extract_markdown_fenced_blocks_after(&scaffold_doc, "## Match", 2);
    let match_out = run_aic(&[
        "scaffold",
        "match",
        "maybe_user",
        "--arm",
        "Some(v)=>v.age",
        "--arm",
        "None=>0",
        "--exhaustive",
    ]);
    assert_eq!(match_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&match_out.stdout).trim(),
        match_blocks[1].trim()
    );

    let test_blocks = extract_markdown_fenced_blocks_after(&scaffold_doc, "## Test", 2);
    let test_out = run_aic(&["scaffold", "test", "--for", "process_user"]);
    assert_eq!(test_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&test_out.stdout).trim(),
        test_blocks[1].trim()
    );
}

#[test]
fn synthesize_command_emits_spec_first_artifacts_and_runnable_fixture() {
    let project = tempdir().expect("tempdir");
    write_synthesize_fixture(project.path());

    let first = run_aic_in_dir(
        project.path(),
        &[
            "synthesize",
            "--from",
            "spec",
            "validate_user",
            "--project",
            ".",
            "--json",
        ],
    );
    assert_eq!(
        first.status.code(),
        Some(0),
        "synthesize stdout={}\nstderr={}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );

    let synth_json: Value = serde_json::from_slice(&first.stdout).expect("synthesize json");
    assert_eq!(synth_json["phase"], "synthesize");
    assert_eq!(synth_json["source_kind"], "spec");
    assert_eq!(synth_json["target"], "validate_user");
    // The author of the spec decides about capabilities, so the tool adds none.
    assert!(!synth_json["notes"].to_string().contains("capabilit"));

    let second = run_aic_in_dir(
        project.path(),
        &[
            "synthesize",
            "--from",
            "spec",
            "validate_user",
            "--project",
            ".",
            "--json",
        ],
    );
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(
        first.stdout, second.stdout,
        "liyana synthesize --json output must be deterministic"
    );

    let artifacts = synth_json["artifacts"].as_array().expect("artifacts");
    let function = artifacts
        .iter()
        .find(|artifact| artifact["kind"] == "function")
        .expect("function artifact");
    assert_eq!(function["path_hint"], "src/generated/validate_user.liy");
    let function_content = function["content"].as_str().expect("function content");
    assert!(
        function_content.contains("fn validate_user(user: User) -> Result[Bool, ValidationError]")
    );
    assert!(function_content.contains("effects { io }"));
    assert!(!function_content.contains("capabilities"));
    assert!(function_content.contains("Ok(false)"));
    fs::create_dir_all(project.path().join("src/generated")).expect("mkdir generated src");
    fs::write(
        project.path().join("src/generated/validate_user.liy"),
        function_content,
    )
    .expect("write generated function");

    let fixture = artifacts
        .iter()
        .find(|artifact| artifact["kind"] == "attribute-test-fixture")
        .expect("fixture artifact");
    let fixture_content = fixture["content"].as_str().expect("fixture content");
    assert!(fixture_content.contains("#[test]"));
    assert!(fixture_content.contains("#[should_panic]"));
    assert!(fixture_content.contains("struct User {"));
    assert!(fixture_content.contains("enum ValidationError {"));

    fs::write(project.path().join("generated_tests.liy"), fixture_content)
        .expect("write generated fixture");
    fs::write(
        project.path().join("generated_preview.liy"),
        format!(
            concat!(
                "module demo.generated_preview;\n",
                "struct User {{\n",
                "    age: Int,\n",
                "    name: String,\n",
                "}} invariant age >= 0\n",
                "\n",
                "enum ValidationError {{\n",
                "    Internal,\n",
                "    EmptyName,\n",
                "}}\n",
                "\n",
                "{}\n",
                "\n",
                "fn main() -> Int {{\n",
                "    0\n",
                "}}\n"
            ),
            function_content
        ),
    )
    .expect("write generated preview");
    let check_output = run_aic_in_dir(
        project.path(),
        &["check", "generated_preview.liy", "--json"],
    );
    assert_eq!(
        check_output.status.code(),
        Some(0),
        "generated check stdout={}\nstderr={}",
        String::from_utf8_lossy(&check_output.stdout),
        String::from_utf8_lossy(&check_output.stderr)
    );
    let check_json: Value =
        serde_json::from_slice(&check_output.stdout).expect("generated check json");
    assert!(check_json
        .as_array()
        .expect("diagnostics array")
        .iter()
        .all(|diag| diag["severity"].as_str() != Some("error")));

    let fmt_output = run_aic_in_dir(
        project.path(),
        &["fmt", "src/generated/validate_user.liy", "--check"],
    );
    assert_eq!(
        fmt_output.status.code(),
        Some(0),
        "fmt --check failed for generated function\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&fmt_output.stdout),
        String::from_utf8_lossy(&fmt_output.stderr)
    );
    let test_output = run_aic_in_dir(
        project.path(),
        &["test", ".", "--filter", "validate_user", "--json"],
    );
    assert_eq!(
        test_output.status.code(),
        Some(0),
        "generated tests stdout={}\nstderr={}",
        String::from_utf8_lossy(&test_output.stdout),
        String::from_utf8_lossy(&test_output.stderr)
    );
    let test_json: Value =
        serde_json::from_slice(&test_output.stdout).expect("generated test json");
    assert_eq!(test_json["failed"], 0);
    assert_eq!(test_json["passed"], 2);
}

#[test]
fn synthesize_command_reports_source_mapped_failures() {
    let project = tempdir().expect("tempdir");
    write_synthesize_fixture(project.path());
    fs::write(
        project.path().join("specs/validate_user.liy"),
        concat!(
            "spec fn validate_user(user: User) -> Bool {\n",
            "    requires user.age >\n",
            "}\n",
        ),
    )
    .expect("write malformed synthesize spec");

    let parse_fail = run_aic_in_dir(
        project.path(),
        &[
            "synthesize",
            "--from",
            "spec",
            "validate_user",
            "--project",
            ".",
        ],
    );
    assert_eq!(parse_fail.status.code(), Some(1));
    let parse_stderr = String::from_utf8_lossy(&parse_fail.stderr);
    assert!(
        parse_stderr.contains("synthesize: failed to parse synthesized runtime function from spec"),
        "missing synthesize parse failure summary:\n{parse_stderr}"
    );
    assert!(
        parse_stderr.contains("specs/validate_user.liy:2:24"),
        "missing mapped parse span:\n{parse_stderr}"
    );
    assert!(
        parse_stderr.contains("remediation: insert an expression"),
        "missing parse remediation:\n{parse_stderr}"
    );

    fs::write(
        project.path().join("specs/validate_user.liy"),
        concat!(
            "spec fn validate_user(user: MissingUser) -> Bool {\n",
            "    ensures result == true\n",
            "}\n",
        ),
    )
    .expect("write unknown-type synthesize spec");

    let type_fail = run_aic_in_dir(
        project.path(),
        &[
            "synthesize",
            "--from",
            "spec",
            "validate_user",
            "--project",
            ".",
        ],
    );
    assert_eq!(type_fail.status.code(), Some(1));
    let type_stderr = String::from_utf8_lossy(&type_fail.stderr);
    assert!(
        type_stderr.contains("synthesize: invalid spec type"),
        "missing synthesize type failure summary:\n{type_stderr}"
    );
    assert!(
        type_stderr.contains("unknown type `MissingUser` in parameter `user`"),
        "missing unknown type detail:\n{type_stderr}"
    );
    assert!(
        type_stderr.contains("specs/validate_user.liy:1:29"),
        "missing mapped type span:\n{type_stderr}"
    );
    assert!(
        type_stderr.contains("remediation:"),
        "missing type remediation:\n{type_stderr}"
    );
}

#[test]
fn testgen_command_emits_deterministic_harness_artifacts_and_runs_them() {
    let project = tempdir().expect("tempdir");
    write_testgen_fixture(project.path());

    let boundary_args = [
        "testgen",
        "--strategy",
        "boundary",
        "--for",
        "function",
        "normalize_age",
        "--project",
        ".",
        "--emit-dir",
        ".",
        "--seed",
        "17",
        "--json",
    ];
    let boundary_first = run_aic_in_dir(project.path(), &boundary_args);
    assert_eq!(
        boundary_first.status.code(),
        Some(0),
        "boundary stdout={}\nstderr={}",
        String::from_utf8_lossy(&boundary_first.stdout),
        String::from_utf8_lossy(&boundary_first.stderr)
    );
    let boundary_json: Value =
        serde_json::from_slice(&boundary_first.stdout).expect("boundary json");
    assert_eq!(boundary_json["phase"], "testgen");
    assert_eq!(boundary_json["strategy"], "boundary");
    assert_eq!(boundary_json["target"]["name"], "normalize_age");
    assert!(boundary_json["artifacts"]
        .as_array()
        .expect("boundary artifacts")
        .iter()
        .any(|artifact| {
            artifact["kind"] == "attribute-test-fixture"
                && artifact["written_path"].as_str().is_some_and(|path| {
                    project.path().join(path).exists() || PathBuf::from(path).exists()
                })
        }));

    let boundary_second = run_aic_in_dir(project.path(), &boundary_args);
    assert_eq!(boundary_second.status.code(), Some(0));
    assert_eq!(
        boundary_first.stdout, boundary_second.stdout,
        "liyana testgen --json output must be deterministic for fixed seed"
    );

    for args in [
        vec![
            "testgen",
            "--strategy",
            "invariant-violation",
            "--for",
            "struct",
            "User",
            "--project",
            ".",
            "--emit-dir",
            ".",
            "--seed",
            "17",
            "--json",
        ],
        vec![
            "testgen",
            "--strategy",
            "exhaustive-match",
            "--for",
            "enum",
            "WorkflowState",
            "--project",
            ".",
            "--emit-dir",
            ".",
            "--seed",
            "17",
            "--json",
        ],
        vec![
            "testgen",
            "--strategy",
            "effect-coverage",
            "--for",
            "function",
            "emit_signal",
            "--project",
            ".",
            "--emit-dir",
            ".",
            "--seed",
            "17",
            "--json",
        ],
    ] {
        let output = run_aic_in_dir(project.path(), &args);
        assert_eq!(
            output.status.code(),
            Some(0),
            "testgen stdout={}\nstderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let payload: Value = serde_json::from_slice(&output.stdout).expect("testgen json");
        assert_eq!(payload["phase"], "testgen");
        assert!(!payload["artifacts"]
            .as_array()
            .expect("artifacts")
            .is_empty());
    }

    let run_output = run_aic_in_dir(project.path(), &["test", ".", "--json"]);
    assert_eq!(
        run_output.status.code(),
        Some(0),
        "generated tests stdout={}\nstderr={}",
        String::from_utf8_lossy(&run_output.stdout),
        String::from_utf8_lossy(&run_output.stderr)
    );
    let report: Value = serde_json::from_slice(&run_output.stdout).expect("test report");
    assert_eq!(report["failed"], 0);
    assert_eq!(report["by_category"]["run-pass"], 1);
    assert_eq!(report["by_category"]["compile-fail"], 1);
    assert_eq!(report["by_category"]["attribute-test"], 10);
}

#[test]
fn test_command_runs_the_tests_of_one_file() {
    let project = tempdir().expect("tempdir");
    let source = |name: &str, body: &str| {
        let text = format!("import std.testing;\n#[test]\nfn {name}() -> () {{\n    {body}\n}}\n");
        fs::write(project.path().join(format!("{name}.liy")), text).expect("write tests");
    };
    source("adds", "assert_eq(1 + 1, 2);");
    source("fails", "assert_eq(1 + 1, 3);");

    for (file, code, passed, failed) in [("adds.liy", 0, 1, 0), ("fails.liy", 1, 0, 1)] {
        let output = run_aic_in_dir(project.path(), &["test", file, "--json"]);
        assert_eq!(
            output.status.code(),
            Some(code),
            "{file} stdout={}\nstderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).expect("test report");
        assert_eq!(report["passed"], passed, "{report:#}");
        assert_eq!(report["failed"], failed, "{report:#}");
    }
}

#[test]
fn testgen_command_reports_actionable_strategy_target_failures() {
    let project = tempdir().expect("tempdir");
    write_testgen_fixture(project.path());

    let output = run_aic_in_dir(
        project.path(),
        &[
            "testgen",
            "--strategy",
            "boundary",
            "--for",
            "struct",
            "User",
            "--project",
            ".",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("strategy `boundary` requires a function target"),
        "expected actionable diagnostic, got stderr={stderr}"
    );
}

#[test]
fn task_cli_tooling_example_exercises_new_feature_workflow() {
    let project = copy_task_cli_tooling_fixture();

    let query = run_aic_in_dir(
        project.path(),
        &[
            "query",
            "--project",
            ".",
            "--kind",
            "function",
            "--name",
            "validate*",
            "--has-contract",
            "--json",
        ],
    );
    assert_eq!(query.status.code(), Some(0));
    let query_json: Value = serde_json::from_slice(&query.stdout).expect("query json");
    assert_eq!(query_json["command"], "query");
    assert_eq!(query_json["matched_symbols"], 1);
    assert_eq!(query_json["symbols"][0]["name"], "validate_task_index");

    let symbols = run_aic_in_dir(project.path(), &["symbols", "--project", ".", "--json"]);
    assert_eq!(symbols.status.code(), Some(0));
    let symbols_json: Value = serde_json::from_slice(&symbols.stdout).expect("symbols json");
    assert_eq!(symbols_json["command"], "symbols");
    assert!(symbols_json["symbol_count"].as_u64().unwrap_or(0) >= 5);
    assert!(symbols_json["symbols"]
        .as_array()
        .expect("symbols array")
        .iter()
        .any(|symbol| {
            symbol["name"] == "mark_done" && symbol["contracts"]["requires"] == "index >= 0"
        }));

    let context = run_aic_in_dir(
        project.path(),
        &[
            "context",
            "--project",
            ".",
            "--for",
            "function",
            "mark_done",
            "--depth",
            "2",
            "--limit",
            "5",
            "--json",
        ],
    );
    assert_eq!(context.status.code(), Some(0));
    let context_json: Value = serde_json::from_slice(&context.stdout).expect("context json");
    assert_eq!(context_json["phase"], "context");
    assert_eq!(context_json["target"]["name"], "mark_done");
    assert_eq!(context_json["contracts"]["requires"], "index >= 0");

    let synthesize = run_aic_in_dir(
        project.path(),
        &[
            "synthesize",
            "--from",
            "spec",
            "validate_task_index",
            "--project",
            ".",
            "--json",
        ],
    );
    assert_eq!(synthesize.status.code(), Some(0));
    let synth_json: Value = serde_json::from_slice(&synthesize.stdout).expect("synthesize json");
    assert_eq!(synth_json["phase"], "synthesize");
    assert_eq!(synth_json["target"], "validate_task_index");
    assert_eq!(
        synth_json["artifacts"]
            .as_array()
            .expect("synth artifacts")
            .len(),
        2
    );

    let testgen = run_aic_in_dir(
        project.path(),
        &[
            "testgen",
            "--strategy",
            "boundary",
            "--for",
            "function",
            "validate_task_index",
            "--project",
            ".",
            "--emit-dir",
            "tests/generated",
            "--json",
        ],
    );
    assert_eq!(
        testgen.status.code(),
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&testgen.stdout),
        String::from_utf8_lossy(&testgen.stderr)
    );
    let testgen_json: Value = serde_json::from_slice(&testgen.stdout).expect("testgen json");
    assert_eq!(testgen_json["phase"], "testgen");
    assert_eq!(
        testgen_json["artifacts"][0]["written_path"],
        "tests/generated/boundary_validate_task_index.liy"
    );
    assert!(project
        .path()
        .join("tests/generated/boundary_validate_task_index.liy")
        .exists());
    assert!(!project
        .path()
        .join("tests/generated/tests/generated/boundary_validate_task_index.liy")
        .exists());

    let patch_preview = run_aic_in_dir(
        project.path(),
        &[
            "patch",
            "--preview",
            "patches/add_storage_hint.json",
            "--project",
            ".",
            "--json",
        ],
    );
    assert_eq!(
        patch_preview.status.code(),
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&patch_preview.stdout),
        String::from_utf8_lossy(&patch_preview.stderr)
    );
    let patch_json: Value =
        serde_json::from_slice(&patch_preview.stdout).expect("patch preview json");
    assert_eq!(patch_json["phase"], "patch");
    assert_eq!(patch_json["ok"], true);
    assert_eq!(
        patch_json["previews"]
            .as_array()
            .expect("patch previews")
            .len(),
        1
    );

    let checkpoint = run_aic_in_dir(
        project.path(),
        &["checkpoint", "create", "--project", ".", "--json"],
    );
    assert_eq!(checkpoint.status.code(), Some(0));
    let checkpoint_json: Value =
        serde_json::from_slice(&checkpoint.stdout).expect("checkpoint json");
    assert_eq!(checkpoint_json["phase"], "checkpoint");
    assert_eq!(checkpoint_json["checkpoint"]["id"], "ckpt-0001");

    let storage_path = project.path().join("task_cli.db");
    let storage_owned = storage_path.to_string_lossy().to_string();
    let project_arg = project.path().to_string_lossy().to_string();
    let add = run_aic_with_env(
        &[
            "run",
            &project_arg,
            "--",
            "add",
            "write",
            "release",
            "notes",
        ],
        &[("LIYANA_TASK_CLI_FILE", &storage_owned)],
    );
    assert_eq!(add.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&add.stdout), "task added\n");

    let list = run_aic_with_env(
        &["run", &project_arg, "--", "list"],
        &[("LIYANA_TASK_CLI_FILE", &storage_owned)],
    );
    assert_eq!(list.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&list.stdout),
        "0. [ ] write release notes\n"
    );

    let done = run_aic_with_env(
        &["run", &project_arg, "--", "done", "0"],
        &[("LIYANA_TASK_CLI_FILE", &storage_owned)],
    );
    assert_eq!(done.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&done.stdout), "task completed\n");

    let stats = run_aic_with_env(
        &["run", &project_arg, "--", "stats"],
        &[("LIYANA_TASK_CLI_FILE", &storage_owned)],
    );
    assert_eq!(stats.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&stats.stdout),
        "total=1 open=0 done=1\n"
    );

    let tests = run_aic_in_dir(project.path(), &["test", ".", "--json"]);
    assert_eq!(
        tests.status.code(),
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&tests.stdout),
        String::from_utf8_lossy(&tests.stderr)
    );
    let tests_json: Value = serde_json::from_slice(&tests.stdout).expect("test json");
    assert_eq!(tests_json["failed"], 0);
    assert_eq!(tests_json["passed"], 6);
}

#[test]
fn checkpoint_command_round_trips_restore_and_emits_deterministic_diff() {
    let project = tempdir().expect("tempdir");
    write_checkpoint_fixture(project.path());

    let create_first = run_aic_in_dir(
        project.path(),
        &["checkpoint", "create", "--project", ".", "--json"],
    );
    assert_eq!(
        create_first.status.code(),
        Some(0),
        "checkpoint create stdout={}\nstderr={}",
        String::from_utf8_lossy(&create_first.stdout),
        String::from_utf8_lossy(&create_first.stderr)
    );
    let create_first_json: Value =
        serde_json::from_slice(&create_first.stdout).expect("checkpoint create json");
    assert_eq!(create_first_json["phase"], "checkpoint");
    assert_eq!(create_first_json["command"], "create");
    assert_eq!(create_first_json["checkpoint"]["id"], "ckpt-0001");

    fs::write(
        project.path().join("src/main.liy"),
        concat!(
            "module demo.checkpoint;\n",
            "fn helper() -> Int {\n",
            "    1\n",
            "}\n",
            "fn main() -> Int {\n",
            "    helper()\n",
            "}\n",
        ),
    )
    .expect("rewrite checkpoint source");
    fs::write(
        project.path().join("liyana.lock"),
        "{\n  \"schema_version\": 3\n}\n",
    )
    .expect("rewrite checkpoint lockfile");

    let create_second = run_aic_in_dir(
        project.path(),
        &["checkpoint", "create", "--project", ".", "--json"],
    );
    assert_eq!(create_second.status.code(), Some(0));
    let create_second_json: Value =
        serde_json::from_slice(&create_second.stdout).expect("checkpoint create second json");
    assert_eq!(create_second_json["checkpoint"]["id"], "ckpt-0002");

    let list_output = run_aic_in_dir(
        project.path(),
        &["checkpoint", "list", "--project", ".", "--json"],
    );
    assert_eq!(list_output.status.code(), Some(0));
    let list_json: Value = serde_json::from_slice(&list_output.stdout).expect("checkpoint list");
    let checkpoints = list_json["checkpoints"]
        .as_array()
        .expect("checkpoint array");
    assert_eq!(checkpoints.len(), 2);
    assert_eq!(checkpoints[0]["id"], "ckpt-0001");
    assert_eq!(checkpoints[1]["id"], "ckpt-0002");

    let diff_args = [
        "checkpoint",
        "diff",
        "ckpt-0001",
        "--to",
        "ckpt-0002",
        "--project",
        ".",
        "--json",
    ];
    let diff_first = run_aic_in_dir(project.path(), &diff_args);
    assert_eq!(
        diff_first.status.code(),
        Some(0),
        "checkpoint diff stdout={}\nstderr={}",
        String::from_utf8_lossy(&diff_first.stdout),
        String::from_utf8_lossy(&diff_first.stderr)
    );
    let diff_first_json: Value =
        serde_json::from_slice(&diff_first.stdout).expect("checkpoint diff json");
    assert_eq!(diff_first_json["command"], "diff");
    assert_eq!(diff_first_json["from"], "checkpoint:ckpt-0001");
    assert_eq!(diff_first_json["to"], "checkpoint:ckpt-0002");
    assert_eq!(diff_first_json["summary"]["modified"], 2);
    assert_eq!(diff_first_json["summary"]["semantic_non_breaking"], 1);
    assert!(diff_first_json["files"]
        .as_array()
        .expect("checkpoint diff files")
        .iter()
        .any(|file| {
            file["path"] == "src/main.liy"
                && file["status"] == "modified"
                && file["semantic"]["summary"]["non_breaking"] == 1
        }));

    let diff_second = run_aic_in_dir(project.path(), &diff_args);
    assert_eq!(diff_second.status.code(), Some(0));
    assert_eq!(
        diff_first.stdout, diff_second.stdout,
        "liyana checkpoint diff --json output must be deterministic"
    );

    let restore_output = run_aic_in_dir(
        project.path(),
        &[
            "checkpoint",
            "restore",
            "ckpt-0001",
            "--project",
            ".",
            "--json",
        ],
    );
    assert_eq!(
        restore_output.status.code(),
        Some(0),
        "checkpoint restore stdout={}\nstderr={}",
        String::from_utf8_lossy(&restore_output.stdout),
        String::from_utf8_lossy(&restore_output.stderr)
    );
    let restore_json: Value =
        serde_json::from_slice(&restore_output.stdout).expect("checkpoint restore json");
    assert_eq!(restore_json["command"], "restore");
    assert_eq!(restore_json["restored_files"], 3);
    assert_eq!(
        fs::read_to_string(project.path().join("src/main.liy")).expect("read restored source"),
        concat!(
            "module demo.checkpoint;\n",
            "fn main() -> Int {\n",
            "    0\n",
            "}\n",
        )
    );
    assert_eq!(
        fs::read_to_string(project.path().join("liyana.lock")).expect("read restored lock"),
        "{\n  \"schema_version\": 2\n}\n"
    );
}

#[test]
fn checkpoint_command_reports_corrupt_snapshot_without_partial_restore() {
    let project = tempdir().expect("tempdir");
    write_checkpoint_fixture(project.path());

    let create_output = run_aic_in_dir(
        project.path(),
        &["checkpoint", "create", "--project", ".", "--json"],
    );
    assert_eq!(create_output.status.code(), Some(0));

    fs::write(
        project
            .path()
            .join(".liyana-checkpoints/ckpt-0001/files/src/main.liy"),
        "module demo.checkpoint;\nfn main() -> Int {\n    999\n}\n",
    )
    .expect("tamper checkpoint snapshot");

    fs::write(
        project.path().join("src/main.liy"),
        concat!(
            "module demo.checkpoint;\n",
            "fn main() -> Int {\n",
            "    77\n",
            "}\n",
        ),
    )
    .expect("rewrite source before restore");

    let restore_output = run_aic_in_dir(
        project.path(),
        &[
            "checkpoint",
            "restore",
            "ckpt-0001",
            "--project",
            ".",
            "--json",
        ],
    );
    assert_eq!(restore_output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&restore_output.stderr);
    assert!(
        stderr.contains("snapshot hash mismatch for src/main.liy"),
        "expected hash mismatch diagnostic, got stderr={stderr}"
    );
    assert_eq!(
        fs::read_to_string(project.path().join("src/main.liy")).expect("read unchanged source"),
        concat!(
            "module demo.checkpoint;\n",
            "fn main() -> Int {\n",
            "    77\n",
            "}\n",
        )
    );
}

#[test]
fn session_command_manages_locks_and_reclaims_expired_leases() {
    let project = tempdir().expect("tempdir");
    write_session_fixture(project.path());

    let create_alpha = run_aic_in_dir(
        project.path(),
        &[
            "session",
            "create",
            "--project",
            ".",
            "--label",
            "alpha",
            "--now-ms",
            "100",
            "--json",
        ],
    );
    assert_eq!(create_alpha.status.code(), Some(0));
    let alpha_json: Value = serde_json::from_slice(&create_alpha.stdout).expect("alpha json");
    assert_eq!(alpha_json["command"], "create");
    assert_eq!(alpha_json["session"]["id"], "sess-0001");

    let create_beta = run_aic_in_dir(
        project.path(),
        &[
            "session",
            "create",
            "--project",
            ".",
            "--label",
            "beta",
            "--now-ms",
            "101",
            "--json",
        ],
    );
    assert_eq!(create_beta.status.code(), Some(0));
    let beta_json: Value = serde_json::from_slice(&create_beta.stdout).expect("beta json");
    assert_eq!(beta_json["session"]["id"], "sess-0002");

    let acquire_alpha = run_aic_in_dir(
        project.path(),
        &[
            "session",
            "lock",
            "acquire",
            "sess-0001",
            "--for",
            "function",
            "handle_result",
            "--lease-ms",
            "25",
            "--operation-id",
            "op-alpha",
            "--project",
            ".",
            "--now-ms",
            "1000",
            "--json",
        ],
    );
    assert_eq!(acquire_alpha.status.code(), Some(0));
    let acquire_alpha_json: Value =
        serde_json::from_slice(&acquire_alpha.stdout).expect("acquire alpha json");
    assert_eq!(acquire_alpha_json["ok"], true);
    assert_eq!(acquire_alpha_json["lock"]["session_id"], "sess-0001");

    let denied_beta = run_aic_in_dir(
        project.path(),
        &[
            "session",
            "lock",
            "acquire",
            "sess-0002",
            "--for",
            "function",
            "handle_result",
            "--lease-ms",
            "25",
            "--operation-id",
            "op-beta",
            "--project",
            ".",
            "--now-ms",
            "1010",
            "--json",
        ],
    );
    assert_eq!(denied_beta.status.code(), Some(1));
    let denied_beta_json: Value =
        serde_json::from_slice(&denied_beta.stdout).expect("denied beta json");
    assert_eq!(denied_beta_json["ok"], false);
    assert_eq!(denied_beta_json["denied_by"], "sess-0001");

    let reclaimed_beta = run_aic_in_dir(
        project.path(),
        &[
            "session",
            "lock",
            "acquire",
            "sess-0002",
            "--for",
            "function",
            "handle_result",
            "--lease-ms",
            "25",
            "--operation-id",
            "op-beta",
            "--project",
            ".",
            "--now-ms",
            "1030",
            "--json",
        ],
    );
    assert_eq!(reclaimed_beta.status.code(), Some(0));
    let reclaimed_beta_json: Value =
        serde_json::from_slice(&reclaimed_beta.stdout).expect("reclaimed beta json");
    assert_eq!(reclaimed_beta_json["ok"], true);
    assert_eq!(reclaimed_beta_json["reclaimed_from"], "sess-0001");
    assert_eq!(reclaimed_beta_json["lock"]["session_id"], "sess-0002");

    let release_alpha = run_aic_in_dir(
        project.path(),
        &[
            "session",
            "lock",
            "release",
            "sess-0001",
            "--for",
            "function",
            "handle_result",
            "--project",
            ".",
            "--now-ms",
            "1031",
            "--json",
        ],
    );
    assert_eq!(release_alpha.status.code(), Some(1));
    let release_alpha_json: Value =
        serde_json::from_slice(&release_alpha.stdout).expect("release alpha json");
    assert_eq!(release_alpha_json["ok"], false);
    assert_eq!(release_alpha_json["denied_by"], "sess-0002");

    let list_output = run_aic_in_dir(
        project.path(),
        &[
            "session",
            "list",
            "--project",
            ".",
            "--now-ms",
            "1031",
            "--json",
        ],
    );
    assert_eq!(list_output.status.code(), Some(0));
    let list_json: Value = serde_json::from_slice(&list_output.stdout).expect("session list");
    assert_eq!(list_json["sessions"].as_array().expect("sessions").len(), 2);
    assert_eq!(list_json["locks"].as_array().expect("locks").len(), 1);
    assert_eq!(list_json["locks"][0]["session_id"], "sess-0002");
}

#[test]
fn session_conflicts_and_merge_validation_emit_machine_readable_results() {
    let project = tempdir().expect("tempdir");
    write_session_fixture(project.path());

    for (label, now_ms) in [("alpha", "100"), ("beta", "101")] {
        let created = run_aic_in_dir(
            project.path(),
            &[
                "session",
                "create",
                "--project",
                ".",
                "--label",
                label,
                "--now-ms",
                now_ms,
                "--json",
            ],
        );
        assert_eq!(created.status.code(), Some(0));
    }

    let conflict_a = project.path().join("conflict_a.json");
    fs::write(
        &conflict_a,
        serde_json::to_string_pretty(&json!({
            "operations": [
                {
                    "kind": "modify_match_arm",
                    "target_file": "src/main.liy",
                    "target_function": "handle_result",
                    "match_index": 0,
                    "arm_pattern": "Err(e)",
                    "new_body": "helper_status(0 - e)"
                }
            ]
        }))
        .expect("encode conflict a"),
    )
    .expect("write conflict a");
    let conflict_b = project.path().join("conflict_b.json");
    fs::write(
        &conflict_b,
        serde_json::to_string_pretty(&json!({
            "operations": [
                {
                    "kind": "modify_match_arm",
                    "target_file": "src/main.liy",
                    "target_function": "handle_result",
                    "match_index": 0,
                    "arm_pattern": "Err(e)",
                    "new_body": "0"
                }
            ]
        }))
        .expect("encode conflict b"),
    )
    .expect("write conflict b");
    let conflict_plan = project.path().join("conflict_plan.json");
    fs::write(
        &conflict_plan,
        serde_json::to_string_pretty(&json!({
            "operations": [
                {
                    "session_id": "sess-0001",
                    "operation_id": "op-conflict-a",
                    "patch": "conflict_a.json"
                },
                {
                    "session_id": "sess-0002",
                    "operation_id": "op-conflict-b",
                    "patch": "conflict_b.json"
                }
            ]
        }))
        .expect("encode conflict plan"),
    )
    .expect("write conflict plan");

    let conflicts = run_aic_in_dir(
        project.path(),
        &[
            "session",
            "conflicts",
            conflict_plan.to_str().expect("conflict plan path"),
            "--project",
            ".",
            "--json",
        ],
    );
    assert_eq!(conflicts.status.code(), Some(1));
    let conflicts_json: Value = serde_json::from_slice(&conflicts.stdout).expect("conflicts json");
    assert_eq!(conflicts_json["phase"], "session");
    assert_eq!(conflicts_json["command"], "conflicts");
    assert_eq!(conflicts_json["ok"], false);
    assert!(conflicts_json["conflicts"]
        .as_array()
        .expect("conflicts array")
        .iter()
        .any(|entry| {
            entry["kind"] == "symbol_overlap"
                && entry["sessions"]
                    .as_array()
                    .expect("sessions")
                    .iter()
                    .any(|value| value == "sess-0001")
                && entry["sessions"]
                    .as_array()
                    .expect("sessions")
                    .iter()
                    .any(|value| value == "sess-0002")
                && entry["operation_ids"]
                    .as_array()
                    .expect("op ids")
                    .iter()
                    .any(|value| value == "op-conflict-a")
                && entry["operation_ids"]
                    .as_array()
                    .expect("op ids")
                    .iter()
                    .any(|value| value == "op-conflict-b")
        }));

    let acquire_handle = run_aic_in_dir(
        project.path(),
        &[
            "session",
            "lock",
            "acquire",
            "sess-0002",
            "--for",
            "function",
            "handle_result",
            "--operation-id",
            "op-valid-modify",
            "--project",
            ".",
            "--now-ms",
            "1000",
            "--json",
        ],
    );
    assert_eq!(acquire_handle.status.code(), Some(0));

    let valid_add = project.path().join("valid_add.json");
    fs::write(
        &valid_add,
        serde_json::to_string_pretty(&json!({
            "operations": [
                {
                    "kind": "add_function",
                    "target_file": "src/main.liy",
                    "after_symbol": "handle_result",
                    "function": {
                        "name": "abs_error",
                        "params": [ { "name": "x", "ty": "Int" } ],
                        "return_type": "Int",
                        "body": "if x < 0 { 0 - x } else { x }"
                    }
                }
            ]
        }))
        .expect("encode valid add"),
    )
    .expect("write valid add");
    let valid_modify = project.path().join("valid_modify.json");
    fs::write(
        &valid_modify,
        serde_json::to_string_pretty(&json!({
            "operations": [
                {
                    "kind": "modify_match_arm",
                    "target_file": "src/main.liy",
                    "target_function": "handle_result",
                    "match_index": 0,
                    "arm_pattern": "Err(e)",
                    "new_body": "abs_error(e)"
                }
            ]
        }))
        .expect("encode valid modify"),
    )
    .expect("write valid modify");
    let valid_plan = project.path().join("valid_plan.json");
    fs::write(
        &valid_plan,
        serde_json::to_string_pretty(&json!({
            "operations": [
                {
                    "session_id": "sess-0001",
                    "operation_id": "op-valid-add",
                    "patch": "valid_add.json"
                },
                {
                    "session_id": "sess-0002",
                    "operation_id": "op-valid-modify",
                    "patch": "valid_modify.json"
                }
            ]
        }))
        .expect("encode valid plan"),
    )
    .expect("write valid plan");

    let valid_merge = run_aic_in_dir(
        project.path(),
        &[
            "session",
            "merge",
            valid_plan.to_str().expect("valid plan path"),
            "--project",
            ".",
            "--now-ms",
            "1000",
            "--json",
        ],
    );
    assert_eq!(
        valid_merge.status.code(),
        Some(0),
        "valid merge stdout={}\nstderr={}",
        String::from_utf8_lossy(&valid_merge.stdout),
        String::from_utf8_lossy(&valid_merge.stderr)
    );
    let valid_merge_json: Value =
        serde_json::from_slice(&valid_merge.stdout).expect("valid merge json");
    assert_eq!(valid_merge_json["command"], "merge");
    assert_eq!(valid_merge_json["valid"], true);
    assert!(valid_merge_json["diagnostics"]
        .as_array()
        .expect("valid diagnostics")
        .is_empty());
    assert!(valid_merge_json["merged_files"]
        .as_array()
        .expect("merged files")
        .iter()
        .any(|entry| entry == "src/main.liy"));

    let acquire_config = run_aic_in_dir(
        project.path(),
        &[
            "session",
            "lock",
            "acquire",
            "sess-0001",
            "--for",
            "struct",
            "Config",
            "--operation-id",
            "op-invalid-field",
            "--project",
            ".",
            "--now-ms",
            "1100",
            "--json",
        ],
    );
    assert_eq!(acquire_config.status.code(), Some(0));
    let reacquire_handle = run_aic_in_dir(
        project.path(),
        &[
            "session",
            "lock",
            "acquire",
            "sess-0002",
            "--for",
            "function",
            "handle_result",
            "--operation-id",
            "op-invalid-modify",
            "--project",
            ".",
            "--now-ms",
            "1100",
            "--json",
        ],
    );
    assert_eq!(reacquire_handle.status.code(), Some(0));

    let invalid_add_field = project.path().join("invalid_add_field.json");
    fs::write(
        &invalid_add_field,
        serde_json::to_string_pretty(&json!({
            "operations": [
                {
                    "kind": "add_field",
                    "target_file": "src/main.liy",
                    "target_struct": "Config",
                    "field": { "name": "timeout", "ty": "Int" }
                }
            ]
        }))
        .expect("encode invalid field"),
    )
    .expect("write invalid field");
    let invalid_modify = project.path().join("invalid_modify.json");
    fs::write(
        &invalid_modify,
        serde_json::to_string_pretty(&json!({
            "operations": [
                {
                    "kind": "modify_match_arm",
                    "target_file": "src/main.liy",
                    "target_function": "handle_result",
                    "match_index": 0,
                    "arm_pattern": "Err(e)",
                    "new_body": "helper_status(0 - e)"
                }
            ]
        }))
        .expect("encode invalid modify"),
    )
    .expect("write invalid modify");
    let invalid_plan = project.path().join("invalid_plan.json");
    fs::write(
        &invalid_plan,
        serde_json::to_string_pretty(&json!({
            "operations": [
                {
                    "session_id": "sess-0001",
                    "operation_id": "op-invalid-field",
                    "patch": "invalid_add_field.json"
                },
                {
                    "session_id": "sess-0002",
                    "operation_id": "op-invalid-modify",
                    "patch": "invalid_modify.json"
                }
            ]
        }))
        .expect("encode invalid plan"),
    )
    .expect("write invalid plan");

    let invalid_merge = run_aic_in_dir(
        project.path(),
        &[
            "session",
            "merge",
            invalid_plan.to_str().expect("invalid plan path"),
            "--project",
            ".",
            "--now-ms",
            "1100",
            "--json",
        ],
    );
    assert_eq!(invalid_merge.status.code(), Some(1));
    let invalid_merge_json: Value =
        serde_json::from_slice(&invalid_merge.stdout).expect("invalid merge json");
    assert_eq!(invalid_merge_json["valid"], false);
    assert!(invalid_merge_json["conflicts"]
        .as_array()
        .expect("invalid conflicts")
        .iter()
        .any(|entry| entry["kind"] == "patch_conflict"));
    assert!(invalid_merge_json["diagnostics"]
        .as_array()
        .expect("invalid diagnostics")
        .is_empty());
}

#[test]
fn patch_command_preview_and_apply_support_structured_operations() {
    let project = tempdir().expect("tempdir");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    let source_path = project.path().join("src/main.liy");
    fs::write(
        &source_path,
        concat!(
            "module demo.patch;\n",
            "struct Config {\n",
            "    port: Int\n",
            "}\n",
            "fn handle_result(x: Result[Int, Int]) -> Int {\n",
            "    match x {\n",
            "        Ok(v) => v,\n",
            "        Err(e) => e,\n",
            "    }\n",
            "}\n",
            "fn main() -> Int {\n",
            "    handle_result(Ok(1))\n",
            "}\n",
        ),
    )
    .expect("write source");

    let patch_path = project.path().join("structured_patch.json");
    fs::write(
        &patch_path,
        serde_json::to_string_pretty(&json!({
            "operations": [
                {
                    "kind": "add_field",
                    "target_file": "src/main.liy",
                    "target_struct": "Config",
                    "field": { "name": "timeout", "ty": "Int" }
                },
                {
                    "kind": "modify_match_arm",
                    "target_file": "src/main.liy",
                    "target_function": "handle_result",
                    "match_index": 0,
                    "arm_pattern": "Err(e)",
                    "new_body": "0 - e"
                },
                {
                    "kind": "add_function",
                    "target_file": "src/main.liy",
                    "after_symbol": "handle_result",
                    "function": {
                        "name": "validate_port",
                        "params": [ { "name": "c", "ty": "Config" } ],
                        "return_type": "Bool",
                        "body": "c.port >= 0"
                    }
                }
            ]
        }))
        .expect("serialize patch document"),
    )
    .expect("write patch document");
    let patch_arg = patch_path.to_string_lossy().to_string();

    let preview = run_aic_in_dir(
        project.path(),
        &["patch", "--preview", &patch_arg, "--json"],
    );
    assert_eq!(preview.status.code(), Some(0));
    let preview_json: Value = serde_json::from_slice(&preview.stdout).expect("preview json");
    assert_eq!(preview_json["phase"], "patch");
    assert_eq!(preview_json["mode"], "preview");
    assert_eq!(preview_json["ok"], true);
    assert!(
        preview_json["applied_edits"]
            .as_array()
            .expect("applied edits")
            .len()
            >= 3
    );
    assert!(preview_json["previews"].as_array().expect("previews").len() >= 3);

    let after_preview = fs::read_to_string(&source_path).expect("read source after preview");
    assert!(after_preview.contains("Err(e) => e"));
    assert!(!after_preview.contains("validate_port"));

    let apply = run_aic_in_dir(project.path(), &["patch", "--apply", &patch_arg, "--json"]);
    assert_eq!(apply.status.code(), Some(0));
    let apply_json: Value = serde_json::from_slice(&apply.stdout).expect("apply json");
    assert_eq!(apply_json["mode"], "apply");
    assert_eq!(apply_json["ok"], true);

    let rewritten = fs::read_to_string(&source_path).expect("read rewritten source");
    assert!(rewritten.contains("timeout: Int"));
    assert!(rewritten.contains("Err(e) => 0 - e"));
    assert!(rewritten.contains("fn validate_port(c: Config) -> Bool"));

    let check = run_aic_in_dir(project.path(), &["check", "src/main.liy"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "check stdout={}\nstderr={}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn patch_command_reports_conflicts_without_writing_files() {
    let project = tempdir().expect("tempdir");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    let source_path = project.path().join("src/main.liy");
    fs::write(
        &source_path,
        "module demo.patch;\nfn main() -> Int {\n    0\n}\n",
    )
    .expect("write source");

    let patch_path = project.path().join("conflict_patch.json");
    fs::write(
        &patch_path,
        serde_json::to_string_pretty(&json!({
            "operations": [
                {
                    "kind": "add_field",
                    "target_file": "src/main.liy",
                    "target_struct": "Missing",
                    "field": { "name": "timeout", "ty": "Int" }
                }
            ]
        }))
        .expect("serialize patch document"),
    )
    .expect("write patch document");
    let patch_arg = patch_path.to_string_lossy().to_string();

    let apply = run_aic_in_dir(project.path(), &["patch", "--apply", &patch_arg, "--json"]);
    assert_eq!(apply.status.code(), Some(1));
    let apply_json: Value = serde_json::from_slice(&apply.stdout).expect("apply json");
    assert_eq!(apply_json["ok"], false);
    assert_eq!(
        apply_json["conflicts"].as_array().expect("conflicts").len(),
        1
    );

    let after = fs::read_to_string(&source_path).expect("read after failed apply");
    assert_eq!(after, "module demo.patch;\nfn main() -> Int {\n    0\n}\n");
}

#[test]
fn patch_command_example_fixture_preview_and_apply_are_deterministic() {
    let project = copy_patch_protocol_fixture();
    let source_path = project.path().join("src/main.liy");
    let patch_arg = "patches/valid_patch.json";
    let original = fs::read_to_string(&source_path).expect("read original source");

    let preview_one = run_aic_in_dir(
        project.path(),
        &["patch", "--preview", patch_arg, "--project", ".", "--json"],
    );
    let preview_two = run_aic_in_dir(
        project.path(),
        &["patch", "--preview", patch_arg, "--project", ".", "--json"],
    );
    assert_eq!(preview_one.status.code(), Some(0));
    assert_eq!(preview_two.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&preview_one.stdout),
        String::from_utf8_lossy(&preview_two.stdout),
        "preview output must be deterministic"
    );

    let preview_json: Value = serde_json::from_slice(&preview_one.stdout).expect("preview json");
    assert_eq!(preview_json["phase"], "patch");
    assert_eq!(preview_json["mode"], "preview");
    assert_eq!(preview_json["ok"], true);
    assert_eq!(
        preview_json["files_changed"]
            .as_array()
            .expect("files changed")
            .len(),
        1
    );
    assert!(
        preview_json["applied_edits"]
            .as_array()
            .expect("applied edits")
            .len()
            >= 3
    );
    let expected_main = canonical_slash(&source_path);
    assert!(preview_json["previews"]
        .as_array()
        .expect("previews")
        .iter()
        .all(|preview| preview["file"].as_str() == Some(expected_main.as_str())));
    assert_eq!(
        preview_json["files_changed"][0].as_str(),
        Some(expected_main.as_str())
    );

    let after_preview = fs::read_to_string(&source_path).expect("read source after preview");
    assert_eq!(after_preview, original, "preview must not mutate source");

    let apply = run_aic_in_dir(
        project.path(),
        &["patch", "--apply", patch_arg, "--project", ".", "--json"],
    );
    assert_eq!(apply.status.code(), Some(0));
    let apply_json: Value = serde_json::from_slice(&apply.stdout).expect("apply json");
    assert_eq!(apply_json["mode"], "apply");
    assert_eq!(apply_json["ok"], true);

    let rewritten = fs::read_to_string(&source_path).expect("read rewritten source");
    assert!(rewritten.contains("timeout: Int"));
    assert!(rewritten.contains("Err(e) => 0 - e"));
    assert!(rewritten.contains("fn validate_port(c: Config) -> Bool"));
    assert!(rewritten.contains("module demo.patch_protocol;"));
    assert!(rewritten.contains("import std.io;"));
    assert!(rewritten.contains("print_int(handle_result(Ok(42)));"));

    let check = run_aic_in_dir(project.path(), &["check", ".", "--json"]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "check stdout={}\nstderr={}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
}

/// The apply refuses the preview of an older text of one file, and changes neither this file
/// nor the other one of the patch.
#[test]
fn patch_command_refuses_the_receipt_of_an_old_preview() {
    let project = copy_patch_protocol_fixture();
    let root = project.path();
    let main = root.join("src/main.liy");
    let new_file = root.join("src/demo/limits.liy");
    let patch = |mode: &str, name: &str| {
        let args = ["patch", mode, name, "--protocol", "1.1", "--json"];
        let output = run_aic_in_dir(root, &args);
        let response: Value = serde_json::from_slice(&output.stdout).expect("patch json");
        assert_eq!(response["protocol_version"], "1.1");
        assert_eq!(output.status.success(), response["ok"] == true);
        response
    };
    let operations = fs::read_to_string(root.join("patches/new_file_patch.json"));
    let mut document: Value =
        serde_json::from_str(&operations.expect("read patch")).expect("a document");
    let mut write_with_new_receipt = || {
        let preview = patch("--preview", "patches/new_file_patch.json");
        document["receipt"] = preview["receipt"].clone();
        fs::write(root.join("guarded.json"), document.to_string()).expect("write patch");
    };

    let response = patch("--apply", "patches/new_file_patch.json");
    assert_eq!(response["conflicts"][0]["reason"], "missing");

    write_with_new_receipt();
    let newer = fs::read_to_string(&main).expect("read main");
    let newer = newer.replace("Err(e) => e", "Err(e) => e + 11");
    fs::write(&main, &newer).expect("write main");
    let response = patch("--apply", "guarded.json");
    let conflict = &response["conflicts"][0];
    assert_eq!(conflict["kind"], "receipt");
    assert_eq!(conflict["reason"], "files_changed");
    assert_eq!(conflict["paths"], json!([canonical_slash(&main)]));
    assert_eq!(conflict["recovery"], "preview_again");
    assert_eq!(fs::read_to_string(&main).expect("read main"), newer);
    assert!(!new_file.exists());

    write_with_new_receipt();
    assert_eq!(patch("--apply", "guarded.json")["ok"], true);
    assert!(new_file.exists());

    let output = run_aic_in_dir(
        root,
        &["patch", "--preview", "guarded.json", "--protocol", "2.0"],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("1.0, 1.1"));
}

#[test]
fn patch_command_adds_a_function_in_a_new_file_with_its_import_and_arm() {
    let project = copy_patch_protocol_fixture();
    let root = project.path();
    let patch = |mode: &str, name: &str| {
        let patch = format!("patches/{name}.json");
        let output = run_aic_in_dir(root, &["patch", mode, &patch, "--project", ".", "--json"]);
        let response: Value = serde_json::from_slice(&output.stdout).expect("patch json");
        (output.status.code(), response)
    };
    let before = files_below(root);

    let (code, response) = patch("--apply", "failing_new_file_patch");
    assert_eq!(code, Some(1));
    assert_eq!(response["conflicts"][0]["kind"], "validate_semantics");
    assert_eq!(response["conflicts"][0]["operation_index"], json!(1));
    assert_eq!(response["files_changed"], json!([]));
    assert_eq!(patch("--preview", "new_file_patch").0, Some(0));
    assert_eq!(files_below(root), before);

    let (code, response) = patch("--apply", "new_file_patch");
    assert_eq!(code, Some(0), "{response}");
    let new_file = root.join("src/demo/limits.liy");
    assert_eq!(
        response["files_changed"],
        json!([
            canonical_slash(&new_file),
            canonical_slash(&root.join("src/main.liy"))
        ])
    );
    let main = fs::read_to_string(root.join("src/main.liy")).expect("read main");
    let first = main.find("fn first()").expect("first");
    let second = main.find("fn second()").expect("second");
    assert!(first < second, "{main}");
    let check = run_aic_in_dir(root, &["check", "."]);
    assert_eq!(check.status.code(), Some(0));
}

#[test]
fn patch_command_invalid_semantic_fixture_is_rejected_without_writes() {
    let project = copy_patch_protocol_fixture();
    let source_path = project.path().join("src/main.liy");
    let original = fs::read_to_string(&source_path).expect("read original source");

    let apply = run_aic_in_dir(
        project.path(),
        &[
            "patch",
            "--apply",
            "patches/invalid_semantic_patch.json",
            "--project",
            ".",
            "--json",
        ],
    );
    assert_eq!(apply.status.code(), Some(1));
    let apply_json: Value = serde_json::from_slice(&apply.stdout).expect("apply json");
    assert_eq!(apply_json["ok"], false);
    assert_eq!(
        apply_json["conflicts"][0]["operation_index"],
        serde_json::json!(0)
    );
    assert_eq!(apply_json["conflicts"][0]["kind"], "validate_semantics");
    assert!(!apply_json["conflicts"][0]["message"]
        .as_str()
        .expect("conflict message")
        .is_empty());

    let after = fs::read_to_string(&source_path).expect("read source after failed apply");
    assert_eq!(after, original);
}

#[test]
fn patch_command_overlap_fixture_reports_operation_index_and_keeps_source_unchanged() {
    let project = copy_patch_protocol_fixture();
    let source_path = project.path().join("src/main.liy");
    let original = fs::read_to_string(&source_path).expect("read original source");

    let preview = run_aic_in_dir(
        project.path(),
        &[
            "patch",
            "--preview",
            "patches/overlap_patch.json",
            "--project",
            ".",
            "--json",
        ],
    );
    assert_eq!(preview.status.code(), Some(1));
    let preview_json: Value = serde_json::from_slice(&preview.stdout).expect("preview json");
    assert_eq!(preview_json["ok"], false);
    assert_eq!(
        preview_json["conflicts"][0]["operation_index"],
        serde_json::json!(1)
    );
    assert_eq!(preview_json["conflicts"][0]["kind"], "overlap");
    assert!(preview_json["conflicts"][0]["message"]
        .as_str()
        .expect("conflict message")
        .contains("operation overlaps semantic target"));

    let after = fs::read_to_string(&source_path).expect("read source after overlap preview");
    assert_eq!(after, original);
}

#[test]
fn repl_persists_state_and_supports_meta_commands() {
    let output = run_repl_session(
        &["repl"],
        "let mut x = 41\nx + 1\n:type x + 1\n:effects print_int\nx = 99\nx\n:quit\n",
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(
        output.stderr.is_empty(),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("liyana repl ready"));
    assert!(text.contains("x = 41 : Int"), "stdout:\n{text}");
    assert!(text.contains("42 : Int"), "stdout:\n{text}");
    assert!(text.contains("\nInt\n"), "stdout:\n{text}");
    assert!(text.contains("print_int effects { io }"), "stdout:\n{text}");
    assert!(text.contains("x = 99 : Int"), "stdout:\n{text}");
    assert!(text.contains("99 : Int"), "stdout:\n{text}");
    assert!(text.contains("bye"), "stdout:\n{text}");
}

#[test]
fn repl_handles_invalid_input_without_crashing() {
    let output = run_repl_session(&["repl"], "1 +\n:type\n:effects\n:unknown\n:quit\n");
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("error:"), "stdout:\n{text}");
    assert!(
        text.contains("missing expression; usage: :type <expr>"),
        "stdout:\n{text}"
    );
    assert!(
        text.contains("missing function name; usage: :effects <fn>"),
        "stdout:\n{text}"
    );
    assert!(
        text.contains("unknown command `:unknown`"),
        "stdout:\n{text}"
    );
    assert!(text.contains("bye"), "stdout:\n{text}");
}

#[test]
fn repl_non_json_history_and_line_editing_work() {
    let output = run_repl_session(
        &["repl"],
        "let x = 7\nx + 1\n!!\n!2\n4\u{8}\u{8}5\n:history\n:quit\n",
    );
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("x = 7 : Int"), "stdout:\n{text}");
    assert!(
        text.matches("8 : Int").count() >= 3,
        "expected history replay to re-run expression; stdout:\n{text}"
    );
    assert!(text.contains("5 : Int"), "stdout:\n{text}");
    assert!(text.contains("1: let x = 7"), "stdout:\n{text}");
    assert!(text.contains("2: x + 1"), "stdout:\n{text}");
    assert!(text.contains("5: 5"), "stdout:\n{text}");
    assert!(text.contains("bye"), "stdout:\n{text}");
}

#[test]
fn repl_json_mode_emits_structured_events() {
    let output = run_repl_session(
        &["repl", "--json"],
        "let n = 5\nn + 2\n:type n\n:effects print_int\nfoo + 1\n:quit\n",
    );
    assert_eq!(output.status.code(), Some(0));
    assert!(
        output.stderr.is_empty(),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(
        lines.len() >= 7,
        "expected structured json events for repl session; stdout:\n{stdout}"
    );

    let ready: Value = serde_json::from_str(lines[0]).expect("ready event json");
    assert_eq!(ready["event"], "ready");
    assert_eq!(ready["mode"], "json");

    let bind: Value = serde_json::from_str(lines[1]).expect("bind event json");
    assert_eq!(bind["event"], "result");
    assert_eq!(bind["binding"], "n");
    assert_eq!(bind["type"], "Int");
    assert_eq!(bind["value"], 5);

    let value: Value = serde_json::from_str(lines[2]).expect("value event json");
    assert_eq!(value["event"], "result");
    assert_eq!(value["type"], "Int");
    assert_eq!(value["value"], 7);

    let type_event: Value = serde_json::from_str(lines[3]).expect("type event json");
    assert_eq!(type_event["event"], "type");
    assert_eq!(type_event["type"], "Int");

    let effects_event: Value = serde_json::from_str(lines[4]).expect("effects event json");
    assert_eq!(effects_event["event"], "effects");
    assert_eq!(effects_event["function"], "print_int");
    assert_eq!(effects_event["effects"], json!(["io"]));

    let error_event: Value = serde_json::from_str(lines[5]).expect("error event json");
    assert_eq!(error_event["event"], "error");
    assert!(
        error_event["message"]
            .as_str()
            .expect("error message")
            .contains("unknown variable"),
        "error event: {error_event:#}"
    );

    let bye_event: Value = serde_json::from_str(lines[6]).expect("bye event json");
    assert_eq!(bye_event["event"], "bye");
}

#[test]
fn diagnostics_are_deduplicated_and_keep_deterministic_capped_prefix() {
    let a = make_diag("E1001", "alpha", "main.liy", 10, 12);
    let b = make_diag("E1001", "alpha", "main.liy", 10, 12);
    let c = make_diag("E1002", "beta", "main.liy", 10, 12);
    let d = make_diag("E2001", "gamma", "main.liy", 30, 33);
    let e = make_diag("E5001", "delta", "main.liy", 2, 3);

    let left = vec![a.clone(), c.clone(), d.clone(), b.clone(), e.clone()];
    let right = vec![d, b, e, c, a];

    let full_left = sort_and_cap_diagnostics(left.clone(), 64).shown;
    let full_right = sort_and_cap_diagnostics(right, 64).shown;
    assert_eq!(
        full_left, full_right,
        "deduplicated ordering should be deterministic across input permutations"
    );
    assert_eq!(
        full_left.len(),
        4,
        "expected one duplicate cascade diagnostic to be removed"
    );

    let capped = sort_and_cap_diagnostics(left, 2);
    assert_eq!(capped.total, 4);
    assert_eq!(
        capped.shown,
        full_left[..2].to_vec(),
        "expected --max-errors style capping to preserve deterministic sorted prefix"
    );
}

/// The list has at most 20 messages. An error is one of them, however many notes and errors
/// of callers come before it, and a line says how many messages there are.
#[test]
fn check_shows_the_cause_and_says_what_it_leaves_out() {
    let folder = tempdir().expect("tempdir");
    let mut source = "import std.io;\n".to_string();
    for n in 0..25 {
        source.push_str(&format!(
            "fn f{n}(x: Float) -> Float requires x > 0.0 {{ caller{n}(); x }}\nfn caller{n}() -> () {{ cause() }}\n"
        ));
    }
    source.push_str("fn cause() -> () { print_int(1) }\nfn main() -> Int { \"text\" }\n");
    fs::write(folder.path().join("main.liy"), source).expect("write the program");

    let output = run_aic_in_dir(folder.path(), &["check", "main.liy", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let shown: Value = serde_json::from_slice(&output.stdout).expect("diagnostics");
    let shown = shown.as_array().expect("a list");
    let codes: Vec<_> = shown.iter().filter_map(|it| it["code"].as_str()).collect();
    assert_eq!(codes.len(), 20, "{codes:?}");
    // The causes are at the end of the file, and stay at the end of the list.
    assert_eq!(codes[17..], ["E2001", "E2001", "E1202"], "{codes:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let all = stderr.trim().strip_prefix("check: 20 of ");
    let all = all.and_then(|rest| rest.split_once(" messages; `--max-errors "));
    let (total, rest) = all.unwrap_or_else(|| panic!("{stderr}"));
    assert_eq!(rest, format!("{total}` shows all"));

    let output = run_aic_in_dir(folder.path(), &["check", "main.liy", "--max-errors", total]);
    let text = String::from_utf8_lossy(&output.stdout);
    let count = text.lines().filter(|line| line.contains("]: ")).count();
    assert_eq!(count.to_string(), total, "{text}");
    assert!(output.stderr.is_empty(), "{output:?}");
}

/// A `spec fn` is input for `liyana synthesize`. One error says so, and the rest of the file
/// still counts.
#[test]
fn check_says_what_a_spec_is_for() {
    let folder = tempdir().expect("tempdir");
    let source = "spec fn half(x: Int) -> Int {
    requires x > 0
    ensures match result { 0 => x < 2, _ => { result < x } }
}
spec fn open(x: Int) -> Int {
fn never_reached() {}
";
    let specs = [
        (source, 2),
        (
            "fn main() -> Int { 0 }\nspec fn f() -> Int {\n}\nfn g() -> Int { 0 }\n",
            1,
        ),
        ("let spec = 1;\nspec fn", 2),
    ];
    for (source, count) in specs {
        fs::write(folder.path().join("m.liy"), source).expect("write the file");
        let output = run_aic_in_dir(folder.path(), &["check", "m.liy", "--json"]);
        assert_eq!(output.status.code(), Some(1));
        let found: Value = serde_json::from_slice(&output.stdout).expect("diagnostics");
        let found = found.as_array().expect("a list");
        assert_eq!(found.len(), count, "{found:#?}");
        let last = &found[count - 1];
        assert_eq!(last["code"], "E1003");
        let message = last["message"].as_str().expect("a message");
        assert!(message.ends_with("describes a function, and is no part of a program"));
        let help = last["help"][0].as_str().expect("a help");
        assert!(
            help.starts_with("`liyana synthesize --from spec "),
            "{help}"
        );
    }
}

#[test]
fn cli_exit_codes_are_deterministic() {
    let ok = run_aic(&["check", "examples/e7/cli_smoke.liy"]);
    assert_eq!(ok.status.code(), Some(0));

    let diag_fail = run_aic(&["check", "examples/e7/diag_errors.liy"]);
    assert_eq!(diag_fail.status.code(), Some(1));

    let usage_fail = run_aic(&["check", "examples/e7/diag_errors.liy", "--json", "--sarif"]);
    assert_eq!(usage_fail.status.code(), Some(2));
}

#[test]
fn verify_intrinsics_std_runtime_bindings_emit_stable_json() {
    let output = run_aic(&["verify-intrinsics", "std", "--json"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("verify-intrinsics json");
    assert_eq!(report["schema_version"], "1.0");
    assert_eq!(report["ok"], true);
    assert_eq!(report["issue_count"], 0);
    let files = fs::read_dir("std").expect("read std").filter(|entry| {
        let path = entry.as_ref().expect("an entry of std").path();
        support::corpus::is_source(&path)
    });
    assert_eq!(
        report["files_scanned"].as_u64(),
        Some(files.count() as u64),
        "report={report:#}"
    );
    assert!(
        report["intrinsic_declarations"].as_u64().unwrap_or(0) >= 120,
        "report={report:#}"
    );
    let covered = report["verified_bindings"].as_u64().unwrap_or(0)
        + report["builtin_lowerings"].as_u64().unwrap_or(0);
    assert_eq!(
        Some(covered),
        report["intrinsic_declarations"].as_u64(),
        "every std intrinsic needs a runtime binding or builtin lowering: report={report:#}"
    );
    assert!(
        report["builtin_lowerings"].as_u64().unwrap_or(0) >= 200,
        "report={report:#}"
    );
}

#[test]
fn verify_intrinsics_reports_mapping_and_signature_failures() {
    let fixture = tempdir().expect("fixture");
    let fixture_file = fixture.path().join("intrinsics_bad.liy");
    fs::write(
        &fixture_file,
        concat!(
            "module verify.bad;\n",
            "intrinsic fn aic_proc_spawn_intrinsic(command: Int) -> Result[Int, ProcError] effects { proc, env };\n",
            "intrinsic fn aic_missing_runtime_intrinsic() -> Result[Int, ProcError] effects { proc };\n",
        ),
    )
    .expect("write intrinsic fixture");

    let fixture_path = fixture.path().to_string_lossy().to_string();
    let output = run_aic(&["verify-intrinsics", fixture_path.as_str(), "--json"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("verify-intrinsics json");
    assert_eq!(report["schema_version"], "1.0");
    assert_eq!(report["ok"], false);
    assert_eq!(report["issue_count"], 2);

    let issues = report["issues"].as_array().expect("issues array");
    let mut kinds = issues
        .iter()
        .filter_map(|issue| issue["kind"].as_str())
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    kinds.sort();
    assert_eq!(kinds, vec!["missing_lowering", "signature_mismatch"]);

    let signature_issue = issues
        .iter()
        .find(|issue| issue["kind"] == "signature_mismatch")
        .expect("signature mismatch issue");
    assert_eq!(
        signature_issue["intrinsic"],
        Value::String("aic_proc_spawn_intrinsic".to_string())
    );
    assert_eq!(
        signature_issue["runtime_symbol"],
        Value::String("aic_rt_proc_spawn".to_string())
    );
}

#[test]
fn diagnostics_json_and_sarif_outputs_are_structured() {
    let json_out = run_aic(&["check", "examples/e7/diag_errors.liy", "--json"]);
    assert_eq!(json_out.status.code(), Some(1));
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&json_out.stdout).expect("diagnostics json");
    assert!(diagnostics.is_array());
    let first = diagnostics
        .as_array()
        .and_then(|v| v.first())
        .expect("at least one diagnostic");
    assert!(first.get("code").is_some());
    assert!(first.get("severity").is_some());
    assert!(first.get("spans").is_some());
    let reasoning = first["reasoning"].as_object().expect("check reasoning");
    assert_eq!(reasoning["schema_version"], "1.0");
    let hypotheses = reasoning["hypotheses"]
        .as_array()
        .expect("check hypotheses");
    assert!(
        hypotheses.windows(2).all(|window| {
            let left = window[0]["confidence"].as_u64().expect("left confidence");
            let right = window[1]["confidence"].as_u64().expect("right confidence");
            left >= right
        }),
        "hypotheses must be sorted by descending confidence: {hypotheses:#?}"
    );

    let diag_json_out = run_aic(&["diag", "examples/e7/diag_errors.liy", "--json"]);
    assert_eq!(diag_json_out.status.code(), Some(1));
    let diag_json: serde_json::Value =
        serde_json::from_slice(&diag_json_out.stdout).expect("diag diagnostics json");
    assert_eq!(
        diag_json[0]["reasoning"]["strategy"],
        diagnostics[0]["reasoning"]["strategy"]
    );
    assert_eq!(diag_json[0]["reasoning"]["schema_version"], "1.0");

    let sarif_out = run_aic(&["diag", "examples/e7/diag_errors.liy", "--sarif"]);
    assert_eq!(sarif_out.status.code(), Some(1));
    let sarif: serde_json::Value = serde_json::from_slice(&sarif_out.stdout).expect("sarif json");
    assert_eq!(sarif["version"], "2.1.0");
    assert!(sarif["runs"][0]["results"].is_array());
    assert!(sarif["runs"][0]["tool"]["driver"]["rules"].is_array());
    assert!(sarif["runs"][0]["results"][0]["ruleId"].is_string());
    assert!(sarif["runs"][0]["results"][0]["locations"].is_array());
}

#[test]
fn the_error_about_a_float_remainder_names_the_function() {
    let dir = tempdir().expect("tempdir");
    for (operands, has_help) in [("5.5 % 2.0", true), ("5 % 2.0", false), ("true % 2", false)] {
        let source = format!("fn main() -> Int {{ let rest = {operands}; 0 }}\n");
        let file = dir.path().join("main.liy");
        fs::write(&file, source).expect("write program");
        let output = run_aic(&["check", &file.to_string_lossy()]);
        let text = [output.stdout, output.stderr].concat();
        let text = String::from_utf8_lossy(&text);
        assert!(text.contains("E1230"), "{text}");
        assert_eq!(text.contains("`math.rem(a, b)`"), has_help, "{text}");
    }
}

#[test]
fn sarif_bitwise_bool_type_error_includes_logical_operator_hint() {
    let project = tempdir().expect("project");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    let source_path = project.path().join("src/main.liy");
    fs::write(
        &source_path,
        concat!(
            "module diag.bitwise;\n",
            "fn main() -> Int {\n",
            "    let bad = true & false;\n",
            "    if bad { 1 } else { 0 }\n",
            "}\n",
        ),
    )
    .expect("write source");

    let source = source_path.to_string_lossy().to_string();
    let sarif_out = run_aic(&["diag", &source, "--sarif"]);
    assert_eq!(
        sarif_out.status.code(),
        Some(1),
        "diag stdout={}\ndiag stderr={}",
        String::from_utf8_lossy(&sarif_out.stdout),
        String::from_utf8_lossy(&sarif_out.stderr)
    );
    let sarif: Value = serde_json::from_slice(&sarif_out.stdout).expect("sarif json");
    let results = sarif["runs"][0]["results"]
        .as_array()
        .expect("sarif results");
    let messages: Vec<&str> = results
        .iter()
        .filter_map(|entry| entry["message"]["text"].as_str())
        .collect();
    assert!(
        messages.iter().any(|text| {
            text.contains("operator '&'") && text.contains("requires integer operands")
        }),
        "missing bitwise type error in SARIF messages: {messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|text| text.contains("use '&&' or '||'")),
        "missing logical-op hint in SARIF messages: {messages:?}"
    );
}

#[test]
fn suggest_effects_reports_transitive_reasons_and_diag_apply_fixes_adds_effects() {
    let project = tempdir().expect("project");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    let source_path = project.path().join("src/main.liy");
    fs::write(
        &source_path,
        concat!(
            "module suggest.effect_inference;\n",
            "import std.io;\n",
            "fn leaf() -> () effects { io } capabilities { io } {\n",
            "    print_int(1)\n",
            "}\n",
            "fn middle() -> () {\n",
            "    leaf()\n",
            "}\n",
            "fn top() -> Int {\n",
            "    middle();\n",
            "    0\n",
            "}\n",
        ),
    )
    .expect("write source");
    let source_path_str = source_path.to_string_lossy().to_string();

    let suggest = run_aic(&["suggest-effects", &source_path_str]);
    assert_eq!(
        suggest.status.code(),
        Some(1),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&suggest.stdout),
        String::from_utf8_lossy(&suggest.stderr)
    );
    let suggest_json: Value = serde_json::from_slice(&suggest.stdout).expect("suggest json");
    let suggestions = suggest_json["suggestions"]
        .as_array()
        .expect("suggestions array");

    let middle = suggestions
        .iter()
        .find(|entry| entry["function"] == "middle")
        .expect("middle suggestion");
    assert_eq!(middle["current_effects"], json!([]));
    assert_eq!(middle["required_effects"], json!(["io"]));
    assert_eq!(middle["missing_effects"], json!(["io"]));
    assert_eq!(middle["current_capabilities"], json!([]));
    assert_eq!(middle["required_capabilities"], json!(["io"]));
    assert_eq!(middle["missing_capabilities"], json!(["io"]));
    assert_eq!(middle["reason"]["io"], "middle -> leaf");
    assert_eq!(middle["capability_reason"]["io"], "middle -> leaf");

    let top = suggestions
        .iter()
        .find(|entry| entry["function"] == "top")
        .expect("top suggestion");
    assert_eq!(top["current_effects"], json!([]));
    assert_eq!(top["required_effects"], json!(["io"]));
    assert_eq!(top["missing_effects"], json!(["io"]));
    assert_eq!(top["current_capabilities"], json!([]));
    assert_eq!(top["required_capabilities"], json!(["io"]));
    assert_eq!(top["missing_capabilities"], json!(["io"]));
    assert_eq!(top["reason"]["io"], "top -> middle -> leaf");
    assert_eq!(top["capability_reason"]["io"], "top -> middle -> leaf");

    let apply = run_aic(&["diag", "apply-fixes", &source_path_str, "--json"]);
    assert_eq!(
        apply.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&apply.stdout),
        String::from_utf8_lossy(&apply.stderr)
    );
    let apply_json: Value = serde_json::from_slice(&apply.stdout).expect("apply-fixes json");
    assert!(apply_json["conflicts"]
        .as_array()
        .expect("conflicts array")
        .is_empty());
    let applied_edits = apply_json["applied_edits"]
        .as_array()
        .expect("applied edits array");
    assert!(applied_edits.iter().any(|edit| {
        edit["message"]
            .as_str()
            .unwrap_or_default()
            .contains("function 'middle'")
    }));
    assert!(applied_edits.iter().any(|edit| {
        edit["message"]
            .as_str()
            .unwrap_or_default()
            .contains("function 'top'")
    }));

    let rewritten = fs::read_to_string(&source_path).expect("read rewritten");
    assert!(
        rewritten.contains("effects { io }"),
        "expected rewritten source to include io effect declarations: {rewritten}"
    );
    assert!(
        rewritten.contains("capabilities { io }"),
        "expected rewritten source to include io capability declarations: {rewritten}"
    );

    let suggest_after = run_aic(&["suggest-effects", &source_path_str]);
    assert_eq!(
        suggest_after.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&suggest_after.stdout),
        String::from_utf8_lossy(&suggest_after.stderr)
    );
    let suggest_after_json: Value =
        serde_json::from_slice(&suggest_after.stdout).expect("suggest-after json");
    let suggestions_after = suggest_after_json["suggestions"]
        .as_array()
        .expect("suggestions array");
    assert!(
        !suggestions_after
            .iter()
            .any(|entry| matches!(entry["function"].as_str(), Some("middle") | Some("top"))),
        "expected middle/top suggestions to be resolved, got: {suggest_after_json:#}"
    );
}

#[test]
fn check_show_holes_outputs_structured_hole_report() {
    let out = run_aic(&["check", "examples/e7/typed_holes.liy", "--show-holes"]);
    assert_eq!(out.status.code(), Some(0));
    let payload: serde_json::Value = serde_json::from_slice(&out.stdout).expect("holes json");
    let holes = payload["holes"].as_array().expect("holes array");
    assert!(!holes.is_empty(), "payload={payload:#}");
    assert!(holes.iter().all(|hole| hole["line"].is_number()));
    assert!(holes.iter().all(|hole| hole["inferred"].is_string()));
    assert!(holes.iter().all(|hole| hole["context"].is_string()));
    assert!(holes.iter().any(|hole| {
        hole["context"]
            .as_str()
            .unwrap_or_default()
            .contains("parameter")
    }));
    assert!(holes.iter().any(|hole| {
        hole["context"]
            .as_str()
            .unwrap_or_default()
            .contains("return type")
    }));
    assert!(holes.iter().any(|hole| {
        hole["context"]
            .as_str()
            .unwrap_or_default()
            .contains("let binding")
    }));
}

const SHARES_SOURCE: &str = r#"import std.vec;

fn main() -> Int {
    let base = [1, 2];
    let mut total = 0;
    let left = vec.push(base, 3);
    let right = vec.push(base, 4);
    for n in 0..2 {
        let more = vec.push(right, n);
        total += vec.vec_len(more);
    };
    total + vec.vec_len(left)
}
"#;

#[test]
fn check_report_shares_prints_every_second_owner() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.liy");
    fs::write(&path, SHARES_SOURCE).expect("write source");
    let input = path.to_string_lossy().to_string();

    let out = run_aic(&["check", &input, "--report-shares"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    let expected = [
        "check: ok",
        ":6:25: 'base' gets a second owner here: 'vec.push' keeps it, and it is read again at 7:26",
        "    type Vec[Int]",
        ":9:29: 'right' gets a second owner here: 'vec.push' keeps it, and it is read again at 9:29, on the next turn of the loop",
        "    type Vec[Int], on every turn of a loop",
        "shares: 2 places",
    ];
    assert_eq!(text.lines().count(), expected.len(), "{text}");
    for (line, expected) in text.lines().zip(expected) {
        assert!(line.ends_with(expected), "expected {expected:?} in {text}");
    }

    let out = run_aic(&["check", &input, "--report-shares", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let response: serde_json::Value = serde_json::from_slice(&out.stdout).expect("response");
    assert_eq!(response["phase"], "check");
    assert_eq!(response["ok"], true);
    assert_eq!(response["diagnostics"], serde_json::json!([]));
    let shares = response["shares"].as_array().expect("shares");
    assert_eq!(shares.len(), 2, "{response:#}");
    assert_eq!(shares[0]["function"], "main");
    assert_eq!(shares[0]["value"], "'base'");
    assert_eq!(shares[0]["type"], "Vec[Int]");
    assert_eq!(
        shares[0]["kept_by"],
        serde_json::json!({"kind": "call", "name": "vec.push"})
    );
    assert_eq!(shares[0]["reason"], "read_again");
    assert_eq!(shares[0]["span"]["start_line"], 6);
    assert_eq!(shares[0]["later_use"]["start_line"], 7);
    assert_eq!(shares[0]["in_loop"], false);
    assert_eq!(shares[1]["in_loop"], true);

    // Without the flag, nothing changes.
    let plain = run_aic(&["check", &input]);
    assert_eq!(String::from_utf8_lossy(&plain.stdout), "check: ok\n");
    let plain = run_aic(&["check", &input, "--json"]);
    assert_eq!(String::from_utf8_lossy(&plain.stdout).trim(), "[]");
}

#[test]
fn check_report_shares_shows_the_place_in_an_f_string() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.liy");
    let source = "import std.io;\nimport std.vec;\n\
                  fn change(v: Vec[Int]) -> Vec[Int] { let mut w = v; w[0] = 5; w }\n\
                  fn main() -> Int effects { io } capabilities { io } {\n\
                  \x20   let v = [1, 2];\n\
                  \x20   println_str(f\"a {change(v)[0]} b\");\n\
                  \x20   v[0]\n}\n";
    fs::write(&path, source).expect("write source");
    let out = run_aic(&["check", &path.to_string_lossy(), "--report-shares"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let place = "main.liy:6:29: 'v' gets a second owner here";
    assert!(stdout.contains(place), "{stdout}");
    assert!(stdout.contains("shares: 1 place"), "{stdout}");
}

#[test]
fn check_report_shares_keeps_diagnostics_and_exit_codes() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.liy");
    fs::write(&path, "fn main() -> Int { missing(1) }\n").expect("write source");
    let input = path.to_string_lossy().to_string();

    let plain = run_aic(&["check", &input]);
    let out = run_aic(&["check", &input, "--report-shares"]);
    assert_eq!(plain.status.code(), Some(1));
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!(
            "{}shares: not computed, because the program has errors\n",
            String::from_utf8_lossy(&plain.stdout)
        )
    );

    let plain = run_aic(&["check", &input, "--json"]);
    let out = run_aic(&["check", &input, "--report-shares", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let diagnostics: serde_json::Value = serde_json::from_slice(&plain.stdout).expect("array");
    let response: serde_json::Value = serde_json::from_slice(&out.stdout).expect("response");
    assert_eq!(response["diagnostics"], diagnostics);
    assert_eq!(response["ok"], false);
    assert_eq!(response["shares"], serde_json::Value::Null);

    for other in ["--sarif", "--show-holes"] {
        let out = run_aic(&["check", &input, "--report-shares", other]);
        assert_eq!(out.status.code(), Some(2), "{other}");
    }
}

/// A broken `liyana.toml` was plain text here, also with `--json`.
#[test]
fn a_report_in_json_has_the_errors_of_the_manifest() {
    let dir = tempdir().expect("tempdir");
    fs::write(dir.path().join("liyana.toml"), "[package]\nname = app\n").expect("write manifest");
    fs::create_dir(dir.path().join("src")).expect("src");
    fs::write(dir.path().join("src/main.liy"), "fn main() -> Int { 0 }\n").expect("write source");
    let input = dir.path().to_string_lossy().to_string();
    for option in ["--report-shares", "--show-panics"] {
        let out = run_aic(&["check", &input, option, "--json"]);
        assert_eq!(out.status.code(), Some(1), "{option}");
        let response: serde_json::Value = serde_json::from_slice(&out.stdout).expect("JSON");
        assert_eq!(response["diagnostics"][0]["code"], "E2128", "{response}");
        assert_eq!(response["ok"], false, "{response}");
    }
}

#[test]
fn check_warn_unused_emits_deterministic_agent_readable_warnings() {
    let first = run_aic(&[
        "check",
        "examples/e7/unused_warnings.liy",
        "--warn-unused",
        "--json",
    ]);
    assert_eq!(
        first.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&first.stdout).expect("diagnostics json");
    let items = diagnostics.as_array().expect("diagnostics array");
    assert!(
        items.iter().any(|diag| diag["code"] == "E6004"),
        "missing E6004: {diagnostics:#}"
    );
    assert!(
        items.iter().any(|diag| diag["code"] == "E6005"),
        "missing E6005: {diagnostics:#}"
    );
    assert!(
        items.iter().any(|diag| diag["code"] == "E6006"),
        "missing E6006: {diagnostics:#}"
    );
    assert!(
        items
            .iter()
            .all(|diag| diag["severity"].as_str() == Some("warning")),
        "expected only warning severities: {diagnostics:#}"
    );

    let import_diag = items
        .iter()
        .find(|diag| diag["code"] == "E6004")
        .expect("missing E6004 diagnostic");
    assert!(
        import_diag["suggested_fixes"]
            .as_array()
            .expect("E6004 fixes array")
            .iter()
            .any(|fix| fix["replacement"].as_str() == Some("")),
        "expected import removal fix: {import_diag:#}"
    );

    let variable_diag = items
        .iter()
        .find(|diag| diag["code"] == "E6006")
        .expect("missing E6006 diagnostic");
    assert!(
        variable_diag["suggested_fixes"]
            .as_array()
            .expect("E6006 fixes array")
            .iter()
            .any(|fix| fix["replacement"].as_str() == Some("_scratch")),
        "expected variable prefix fix: {variable_diag:#}"
    );

    let second = run_aic(&[
        "check",
        "examples/e7/unused_warnings.liy",
        "--warn-unused",
        "--json",
    ]);
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(
        first.stdout, second.stdout,
        "expected deterministic warning json output"
    );
}

/// The entry file of a project does not have to be `src/main.liy`.
#[test]
fn check_warn_unused_reads_the_main_file_of_the_project() {
    let project = tempdir().expect("project");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    let manifest = "[package]\nname = \"app\"\nmain = \"src/start.liy\"\n";
    fs::write(project.path().join("liyana.toml"), manifest).expect("write manifest");
    let source = "module app.start;\nimport std.io;\nfn main() -> Int { 0 }\n";
    fs::write(project.path().join("src/start.liy"), source).expect("write source");
    let path = project.path().to_string_lossy().to_string();
    let output = run_aic(&["check", &path, "--warn-unused", "--json"]);
    assert_eq!(output.status.code(), Some(0));
    let found: Value = serde_json::from_slice(&output.stdout).expect("diagnostics");
    let found = found.as_array().expect("array");
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0]["code"], "E6004");
    let span = &found[0]["spans"][0];
    assert_eq!(span["start_line"], 2);
    let file = span["file"].as_str().expect("file");
    assert!(file.ends_with("src/start.liy"), "{file}");
}

#[test]
fn check_without_warn_unused_reports_only_the_variables() {
    let out = run_aic(&["check", "examples/e7/unused_warnings.liy", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("diagnostics json");
    let items = diagnostics.as_array().expect("diagnostics array");
    let codes: Vec<_> = items.iter().map(|diag| &diag["code"]).collect();
    assert_eq!(codes, ["E6006"], "{diagnostics:#}");
}

#[test]
fn check_defaults_to_max_errors_20() {
    let (_project, source_path) = write_many_check_diagnostics_fixture();
    let out = run_aic(&["check", &source_path, "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("diagnostics json");
    let items = diagnostics.as_array().expect("diagnostics array");
    assert_eq!(
        items.len(),
        20,
        "expected diagnostics to be capped to 20 by default; diagnostics={diagnostics:#}"
    );
}

#[test]
fn check_honors_custom_max_errors_and_keeps_order() {
    let (_project, source_path) = write_many_check_diagnostics_fixture();
    let capped_out = run_aic(&["check", &source_path, "--json", "--max-errors", "7"]);
    assert_eq!(capped_out.status.code(), Some(1));
    let capped: serde_json::Value =
        serde_json::from_slice(&capped_out.stdout).expect("capped diagnostics json");
    let capped_items = capped.as_array().expect("capped diagnostics array");
    assert_eq!(capped_items.len(), 7);

    let full_out = run_aic(&["check", &source_path, "--json", "--max-errors", "200"]);
    assert_eq!(full_out.status.code(), Some(1));
    let full: serde_json::Value =
        serde_json::from_slice(&full_out.stdout).expect("full diagnostics json");
    let full_items = full.as_array().expect("full diagnostics array");
    assert!(
        full_items.len() > capped_items.len(),
        "expected uncapped result to contain more diagnostics; full={full:#}"
    );
    assert_eq!(
        capped_items.as_slice(),
        &full_items[..capped_items.len()],
        "expected capped diagnostics to preserve sorted prefix"
    );
}

/// `name:line` of the functions in a coverage report, by whether they ran.
fn coverage_functions(report: &Value, covered: bool) -> Vec<String> {
    let files = report["files"].as_array().expect("files").iter();
    let functions = files.flat_map(|file| file["functions"].as_array().expect("functions"));
    let functions = functions.filter(|function| function["covered"] == covered);
    functions
        .map(|function| {
            format!(
                "{}:{}",
                function["name"].as_str().unwrap(),
                function["line"]
            )
        })
        .collect()
}

#[test]
fn coverage_reports_the_functions_that_the_tests_call() {
    let project = tempdir().expect("project");
    let write = |path: &str, text: &str| {
        let path = project.path().join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write file");
    };
    write(
        "liyana.toml",
        "[package]\nname = \"shop\"\nmain = \"src/main.liy\"\n",
    );
    write(
        "src/main.liy",
        "module shop.main;\nimport shop.lib;\nfn main() -> Int { lib.count(1) }\n",
    );
    write(
        "src/lib.liy",
        "module shop.lib;
import std.io;
const LIMIT: Int = 18;
pub struct A { pub v: Int }
pub struct B { pub v: Int }
pub trait Show { fn show(self: Self) -> Int; }
impl Show[A] { fn show(self: A) -> Int { 1 } }
impl Show[B] { fn show(self: B) -> Int { 2 } }
pub fn show_any(x: dyn Show) -> Int { x.show() }
pub fn count(n: Int) -> Int { if n == 0 { 0 } else { count(n - 1) } }
pub fn pick[T](a: T, b: T) -> T { b }
pub fn never(n: Int) -> Int { only_from_never(n) }
fn only_from_never(n: Int) -> Int { n + LIMIT }
fn is_small(n: Int) -> Bool { n < LIMIT }
pub fn small(n: Int) -> Int requires is_small(n) { n }
pub fn fails() -> () effects { panic } { panic(\"no\") }
pub fn after_panic() -> Int { 1 }
pub fn half(n: Int) -> Int { n / 2 }
pub async fn later(n: Int) -> Int { n }
",
    );
    write(
        "tests/lib_test.liy",
        "module shop.lib_test;
import shop.lib;
fn helper() -> Int { lib.count(3) }
#[test]
fn test_values() -> () {
    assert_eq(helper(), 0);
    assert_eq(lib.show_any(A { v: 1 }), 1);
    assert_eq(lib.pick(1, 2), 2);
}
#[test]
#[should_panic]
fn test_panic() -> () {
    lib.fails();
    let _ = lib.after_panic();
}
#[test]
#[should_panic]
fn test_requires() -> () {
    let _ = lib.small(lib.count(0) + 20);
}
",
    );
    write(
        "tests/half_test.liy",
        "module shop.half_test;
import shop.lib;
#[property(iterations = 3)]
fn prop_half(n: Int) -> () { assert_eq(lib.half(8), 4); }
",
    );
    write(
        "tests/run-pass/later.liy",
        "// expect: 7
import std.io;
import shop.lib;
async fn main() -> Int effects { io } capabilities { io } { print_int(await lib.later(7)); 0 }
",
    );

    let root = project.path().to_string_lossy().to_string();
    let report_path = project.path().join("target/coverage/report.json");
    let report_arg = report_path.to_string_lossy().to_string();
    let first = run_aic(&["coverage", &root, "--report", &report_arg]);
    assert_eq!(first.status.code(), Some(0), "{first:?}");
    let report: Value = serde_json::from_slice(&first.stdout).expect("coverage json");
    let written = fs::read_to_string(&report_path).expect("read coverage report");
    let written: Value = serde_json::from_str(&written).expect("coverage report json");
    assert_eq!(report, written);

    assert_eq!(report["phase"], "coverage");
    assert_eq!(report["schema_version"], "2.0");
    assert_eq!(report["tests"]["total"], 5, "{report:#}");
    assert_eq!(report["tests"]["passed"], 5, "{report:#}");
    assert_eq!(
        coverage_functions(&report, true),
        [
            "A::show:7",
            "show_any:9",
            "count:10",
            "pick:11",
            "is_small:14",
            "small:15",
            "fails:16",
            "half:18",
            "later:19",
        ]
    );
    assert_eq!(
        coverage_functions(&report, false),
        [
            "B::show:8",
            "never:12",
            "only_from_never:13",
            "after_panic:17",
            "main:3",
        ]
    );
    let summary = &report["summary"];
    assert_eq!(summary["functions_covered"], 9);
    assert_eq!(summary["functions_total"], 14);
    assert_eq!(summary["coverage_pct"], 64.29);

    // One file of the package, with the tests of the whole package.
    let lib = project.path().join("src/lib.liy");
    let lib = lib.to_string_lossy().to_string();
    for (min, code) in [("69", 0), ("70", 1)] {
        let out = run_aic(&["coverage", &lib, "--check", "--min", min]);
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        let report: Value = serde_json::from_slice(&out.stdout).expect("coverage json");
        assert_eq!(report["summary"]["coverage_pct"], 69.23);
        assert_eq!(report["check"]["passed"], code == 0);
    }
}

#[test]
fn coverage_fails_when_a_test_fails_or_a_file_does_not_parse() {
    let project = tempdir().expect("project");
    let source = project.path().join("one.liy");
    let source_arg = source.to_string_lossy().to_string();
    // The folder of the file is no package, so only its own tests run.
    fs::write(project.path().join("other.liy"), "fn (").expect("write other source");
    let text = "fn used() -> Int { 1 }
fn unused() -> Int { 2 }
#[test]
fn test_wrong() -> () { assert_eq(used(), 2); }
";
    fs::write(&source, text).expect("write source");

    let out = run_aic(&["coverage", &source_arg]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).expect("coverage json");
    let failed = report["tests"]["failed"].as_array().expect("failed tests");
    let failed = failed.iter().map(|test| test.as_str().unwrap());
    let failed = failed.map(|test| test.rsplit('/').next().unwrap());
    assert_eq!(failed.collect::<Vec<_>>(), ["one.liy::test_wrong"]);
    assert_eq!(coverage_functions(&report, true), ["used:1"]);
    assert_eq!(coverage_functions(&report, false), ["unused:2"]);

    // Without a test nothing runs, also when the program has no errors.
    fs::write(&source, "fn main() -> Int { 0 }\n").expect("write source");
    let out = run_aic(&["coverage", &source_arg, "--check", "--min", "1"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).expect("coverage json");
    assert_eq!(report["summary"]["coverage_pct"], 0.0);

    for input in [project.path(), Path::new("missing.liy")] {
        let out = run_aic(&["coverage", &input.to_string_lossy()]);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        assert!(out.stdout.is_empty(), "{out:?}");
    }
}

#[test]
fn metrics_command_emits_deterministic_json_shape() {
    let project = tempdir().expect("project");
    let source = project.path().join("metrics_demo.liy");
    fs::write(
        &source,
        concat!(
            "module metrics.demo;\n",
            "fn beta(a: Int, b: Int) -> Int effects { io } capabilities { io } {\n",
            "    if a > 0 && b > 0 {\n",
            "        if a > b { a } else { b }\n",
            "    } else {\n",
            "        0\n",
            "    }\n",
            "}\n",
            "fn alpha(v: Int) -> Int {\n",
            "    if v > 0 { v } else { 0 }\n",
            "}\n",
        ),
    )
    .expect("write metrics source");
    let source_str = source.to_string_lossy().to_string();

    let first = run_aic(&["metrics", &source_str]);
    assert_eq!(
        first.status.code(),
        Some(0),
        "metrics stdout={}\nmetrics stderr={}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );

    let second = run_aic(&["metrics", &source_str]);
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(
        first.stdout, second.stdout,
        "metrics output should be deterministic"
    );

    let payload: serde_json::Value = serde_json::from_slice(&first.stdout).expect("metrics json");
    assert_eq!(payload["phase"], "metrics");
    assert_eq!(payload["schema_version"], "1.0");
    let functions = payload["functions"].as_array().expect("functions array");
    assert_eq!(functions.len(), 2);
    assert_eq!(functions[0]["name"], "alpha");
    assert_eq!(functions[1]["name"], "beta");
    for function in functions {
        assert!(function["cyclomatic_complexity"].is_u64());
        assert!(function["cognitive_complexity"].is_u64());
        assert!(function["lines"].is_u64());
        assert!(function["params"].is_u64());
        assert!(function["effects"].is_array());
        assert!(function["max_nesting_depth"].is_u64());
        assert!(function["rating"].is_string());
    }
}

#[test]
fn metrics_check_fails_when_cyclomatic_exceeds_cli_threshold() {
    let project = tempdir().expect("project");
    let source = project.path().join("metrics_gate.liy");
    fs::write(
        &source,
        concat!(
            "module metrics.gate;\n",
            "fn complex(v: Int) -> Int {\n",
            "    if v > 0 && v < 100 {\n",
            "        if v > 10 { v } else { 10 }\n",
            "    } else {\n",
            "        0\n",
            "    }\n",
            "}\n",
        ),
    )
    .expect("write metrics gate source");
    let source_str = source.to_string_lossy().to_string();

    let fail = run_aic(&["metrics", &source_str, "--check", "--max-cyclomatic", "2"]);
    assert_eq!(fail.status.code(), Some(1));
    let fail_json: serde_json::Value = serde_json::from_slice(&fail.stdout).expect("fail json");
    assert_eq!(fail_json["phase"], "metrics");
    assert_eq!(fail_json["check"]["passed"], false);
    assert!(fail_json["check"]["violations"]
        .as_array()
        .expect("violations")
        .iter()
        .any(|entry| {
            entry["function"] == "complex" && entry["metric"] == "cyclomatic_complexity"
        }));

    let pass = run_aic(&["metrics", &source_str, "--check", "--max-cyclomatic", "50"]);
    assert_eq!(pass.status.code(), Some(0));
    let pass_json: serde_json::Value = serde_json::from_slice(&pass.stdout).expect("pass json");
    assert_eq!(pass_json["check"]["passed"], true);
}

#[test]
fn metrics_check_uses_aic_toml_thresholds_and_cli_override() {
    let project = tempdir().expect("project");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    fs::write(
        project.path().join("liyana.toml"),
        concat!(
            "[package]\n",
            "name = \"metrics_demo\"\n",
            "main = \"src/main.liy\"\n\n",
            "[metrics]\n",
            "max_cyclomatic = 2\n",
        ),
    )
    .expect("write manifest");
    fs::write(
        project.path().join("src/main.liy"),
        concat!(
            "module metrics.cfg;\n",
            "fn main(v: Int) -> Int {\n",
            "    if v > 0 && v < 100 {\n",
            "        if v > 10 { v } else { 10 }\n",
            "    } else {\n",
            "        0\n",
            "    }\n",
            "}\n",
        ),
    )
    .expect("write source");

    let fail = run_aic_in_dir(project.path(), &["metrics", "src/main.liy", "--check"]);
    assert_eq!(fail.status.code(), Some(1));
    let fail_json: serde_json::Value = serde_json::from_slice(&fail.stdout).expect("fail json");
    assert_eq!(fail_json["check"]["thresholds"]["max_cyclomatic"], 2);
    assert_eq!(fail_json["check"]["passed"], false);

    let pass = run_aic_in_dir(
        project.path(),
        &[
            "metrics",
            "src/main.liy",
            "--check",
            "--max-cyclomatic",
            "20",
        ],
    );
    assert_eq!(pass.status.code(), Some(0));
    let pass_json: serde_json::Value = serde_json::from_slice(&pass.stdout).expect("pass json");
    assert_eq!(pass_json["check"]["thresholds"]["max_cyclomatic"], 20);
    assert_eq!(pass_json["check"]["passed"], true);
}

#[test]
fn bench_command_emits_json_and_writes_report_file() {
    let project = tempdir().expect("project");
    let (budget_path, dataset_rel) = write_bench_fixture(project.path());
    let output_path = project.path().join("target/bench/bench.json");

    let budget = budget_path.to_string_lossy().to_string();
    let output = output_path.to_string_lossy().to_string();
    let result = run_aic_in_dir(
        project.path(),
        &["bench", "--budget", &budget, "--output", &output],
    );
    assert_eq!(
        result.status.code(),
        Some(0),
        "bench stdout={}\nstderr={}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );

    let stdout_json: serde_json::Value =
        serde_json::from_slice(&result.stdout).expect("bench stdout json");
    let file_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&output_path).expect("read bench output file"))
            .expect("bench output file json");
    assert_eq!(stdout_json, file_json);
    assert_eq!(stdout_json["phase"], "bench");
    assert_eq!(stdout_json["schema_version"], "1.0");
    assert_eq!(stdout_json["ok"], true);
    assert_eq!(stdout_json["report"]["dataset"], dataset_rel);
    assert_eq!(stdout_json["output_path"], output);
    assert!(stdout_json["compare_path"].is_null());
    assert!(stdout_json["trend"].is_null());
    assert!(stdout_json["report"]["metrics"]["dataset_fingerprint"].is_string());
    assert!(stdout_json["report"]["violations"]
        .as_array()
        .expect("violations array")
        .is_empty());
}

#[test]
fn bench_compare_reports_regressions_and_fails() {
    let project = tempdir().expect("project");
    let (budget_path, dataset_rel) = write_bench_fixture(project.path());
    let baseline_path = project.path().join("compare-baseline.json");
    fs::write(
        &baseline_path,
        format!(
            concat!(
                "{{\n",
                "  \"dataset\": \"{}\",\n",
                "  \"parser_ms\": -1.0,\n",
                "  \"typecheck_ms\": -1.0,\n",
                "  \"codegen_ms\": -1.0\n",
                "}}\n"
            ),
            dataset_rel
        ),
    )
    .expect("write compare baseline");
    let output_path = project.path().join("target/bench/bench-compare.json");

    let budget = budget_path.to_string_lossy().to_string();
    let baseline = baseline_path.to_string_lossy().to_string();
    let output = output_path.to_string_lossy().to_string();
    let result = run_aic_in_dir(
        project.path(),
        &[
            "bench",
            "--budget",
            &budget,
            "--output",
            &output,
            "--compare",
            &baseline,
        ],
    );
    assert_eq!(
        result.status.code(),
        Some(1),
        "bench compare stdout={}\nstderr={}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );

    let output_json: serde_json::Value =
        serde_json::from_slice(&result.stdout).expect("bench compare json");
    assert_eq!(output_json["phase"], "bench");
    assert_eq!(output_json["ok"], false);
    assert_eq!(output_json["compare_path"], baseline);
    assert_eq!(output_json["report"]["baseline"]["dataset"], dataset_rel);
    assert_eq!(
        output_json["trend"]["parser"]["within_regression_limit"],
        false
    );
    assert!(output_json["report"]["violations"]
        .as_array()
        .expect("violations array")
        .iter()
        .any(|entry| {
            entry
                .as_str()
                .unwrap_or_default()
                .contains("regression exceeded")
        }));
}

#[test]
fn static_contract_verifier_emits_discharge_and_residual_notes() {
    let out = run_aic(&["check", "examples/verify/range_proofs.liy", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("diagnostics json");
    let items = diagnostics.as_array().expect("diagnostics array");
    assert!(
        items.iter().any(|diag| diag["code"] == "E4005"),
        "expected E4005 discharge note; diagnostics={diagnostics:#}"
    );
    assert!(
        items.iter().any(|diag| diag["code"] == "E4003"),
        "expected E4003 residual note; diagnostics={diagnostics:#}"
    );
}

#[test]
fn static_contract_verifier_output_is_deterministic() {
    let first = run_aic(&["check", "examples/verify/range_proofs.liy", "--json"]);
    let second = run_aic(&["check", "examples/verify/range_proofs.liy", "--json"]);
    assert_eq!(first.status.code(), Some(0));
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(
        first.stdout, second.stdout,
        "expected deterministic diagnostics output"
    );
}

#[test]
fn use_after_close_reports_e1277() {
    let out = run_aic(&[
        "check",
        "examples/verify/file_protocol_invalid.liy",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("diagnostics json");
    let items = diagnostics.as_array().expect("diagnostics array");
    assert!(
        items.iter().any(|diag| diag["code"] == "E1277"),
        "expected E1277; diagnostics={diagnostics:#}"
    );
}

#[test]
fn use_after_close_reports_e1277_for_fs_and_net_proc_examples() {
    for input in [
        "examples/verify/fs_protocol_invalid.liy",
        "examples/verify/net_proc_protocol_invalid.liy",
    ] {
        let out = run_aic(&["check", input, "--json"]);
        assert_eq!(out.status.code(), Some(1), "input={input}");
        let diagnostics: serde_json::Value =
            serde_json::from_slice(&out.stdout).expect("diagnostics json");
        let items = diagnostics.as_array().expect("diagnostics array");
        assert!(
            items.iter().any(|diag| diag["code"] == "E1277"),
            "expected E1277 for {input}; diagnostics={diagnostics:#}"
        );
    }

    let validate_call_help = run_aic(&["validate-call", "--help"]);
    assert!(validate_call_help.status.success());
    let validate_call_help_text = String::from_utf8_lossy(&validate_call_help.stdout);
    for flag in ["--arg <TYPE>", "--project <PROJECT>", "--offline"] {
        assert!(
            validate_call_help_text.contains(flag),
            "missing `{flag}` in validate-call help:\n{validate_call_help_text}"
        );
    }

    let validate_type_help = run_aic(&["validate-type", "--help"]);
    assert!(validate_type_help.status.success());
    let validate_type_help_text = String::from_utf8_lossy(&validate_type_help.stdout);
    for flag in ["--project <PROJECT>", "--offline"] {
        assert!(
            validate_type_help_text.contains(flag),
            "missing `{flag}` in validate-type help:\n{validate_type_help_text}"
        );
    }

    let suggest_help = run_aic(&["suggest", "--help"]);
    assert!(suggest_help.status.success());
    let suggest_help_text = String::from_utf8_lossy(&suggest_help.stdout);
    for flag in ["--partial <PARTIAL>", "--project <PROJECT>", "--limit <N>"] {
        assert!(
            suggest_help_text.contains(flag),
            "missing `{flag}` in suggest help:\n{suggest_help_text}"
        );
    }
}

#[test]
fn missing_capability_reports_e2009() {
    let out = run_aic(&[
        "check",
        "examples/verify/capability_missing_invalid.liy",
        "--json",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("diagnostics json");
    let items = diagnostics.as_array().expect("diagnostics array");
    assert!(
        items.iter().any(|diag| diag["code"] == "E2009"),
        "expected E2009 capability diagnostic; diagnostics={diagnostics:#}"
    );
}

#[test]
fn validate_call_and_type_commands_emit_machine_readable_fast_path_reports() {
    let project = tempdir().expect("tempdir");
    write_api_conformance_fixture(project.path());

    let validate_call = run_aic_in_dir(
        project.path(),
        &[
            "validate-call",
            "math.add",
            "--arg",
            "Int",
            "--arg",
            "Int",
            "--project",
            ".",
        ],
    );
    assert_eq!(validate_call.status.code(), Some(0));
    let validate_call_json: Value =
        serde_json::from_slice(&validate_call.stdout).expect("validate-call json");
    assert_eq!(validate_call_json["ok"], true);
    assert_eq!(validate_call_json["fast_path"], true);
    assert_eq!(
        validate_call_json["resolved"]["qualified_name"],
        "api_conformance.math.add"
    );
    assert_eq!(
        validate_call_json["resolved"]["signature"],
        "fn api_conformance.math.add(x: Int, y: Int) -> Int"
    );

    let validate_type = run_aic_in_dir(
        project.path(),
        &["validate-type", "Result[User, AppError]", "--project", "."],
    );
    assert_eq!(validate_type.status.code(), Some(0));
    let validate_type_json: Value =
        serde_json::from_slice(&validate_type.stdout).expect("validate-type json");
    assert_eq!(validate_type_json["ok"], true);
    assert_eq!(validate_type_json["canonical"], "Result[User, AppError]");
    assert_eq!(validate_type_json["kind"], "named");
    assert_eq!(
        validate_type_json["named_types"],
        json!(["AppError", "Result", "User"])
    );
}

#[test]
fn validate_call_failures_and_partial_suggest_are_deterministic() {
    let project = tempdir().expect("tempdir");
    write_api_conformance_fixture(project.path());

    let arity = run_aic_in_dir(
        project.path(),
        &[
            "validate-call",
            "math.add",
            "--arg",
            "Int",
            "--project",
            ".",
        ],
    );
    assert_eq!(arity.status.code(), Some(1));
    let arity_json: Value = serde_json::from_slice(&arity.stdout).expect("arity json");
    assert_eq!(arity_json["ok"], false);
    assert_eq!(arity_json["diagnostics"][0]["code"], "E1214");
    assert!(arity_json["diagnostics"][0]["message"]
        .as_str()
        .expect("arity message")
        .contains("expected 2 argument(s), found 1"));

    let mismatch = run_aic_in_dir(
        project.path(),
        &[
            "validate-call",
            "math.add",
            "--arg",
            "String",
            "--arg",
            "Int",
            "--project",
            ".",
        ],
    );
    assert_eq!(mismatch.status.code(), Some(1));
    let mismatch_json: Value = serde_json::from_slice(&mismatch.stdout).expect("mismatch json");
    assert_eq!(mismatch_json["diagnostics"][0]["code"], "E1214");
    assert!(mismatch_json["diagnostics"][0]["message"]
        .as_str()
        .expect("mismatch message")
        .contains("expected 'Int', found 'String'"));

    let unknown = run_aic_in_dir(
        project.path(),
        &[
            "validate-call",
            "math.adz",
            "--arg",
            "Int",
            "--arg",
            "Int",
            "--project",
            ".",
        ],
    );
    assert_eq!(unknown.status.code(), Some(1));
    let unknown_json: Value = serde_json::from_slice(&unknown.stdout).expect("unknown json");
    assert_eq!(unknown_json["diagnostics"][0]["code"], "E1218");
    assert_eq!(
        unknown_json["suggestions"][0]["qualified_name"],
        "api_conformance.math.add"
    );
    assert_eq!(unknown_json["suggestions"][0]["match_kind"], "fuzzy");

    let suggest = run_aic_in_dir(
        project.path(),
        &[
            "suggest",
            "--partial",
            "add",
            "--project",
            ".",
            "--limit",
            "5",
        ],
    );
    assert_eq!(suggest.status.code(), Some(0));
    let suggest_json: Value = serde_json::from_slice(&suggest.stdout).expect("suggest json");
    assert_eq!(suggest_json["candidate_count"], 1);
    assert_eq!(
        suggest_json["candidates"][0]["qualified_name"],
        "api_conformance.math.add"
    );
    assert_eq!(suggest_json["candidates"][0]["match_kind"], "exact");

    let validate_type = run_aic_in_dir(
        project.path(),
        &["validate-type", "Result[User AppError]", "--project", "."],
    );
    assert_eq!(validate_type.status.code(), Some(1));
    let validate_type_json: Value =
        serde_json::from_slice(&validate_type.stdout).expect("invalid validate-type json");
    let codes = validate_type_json["diagnostics"]
        .as_array()
        .expect("validate-type diagnostics")
        .iter()
        .filter_map(|diag| diag["code"].as_str())
        .collect::<Vec<_>>();
    assert!(codes.contains(&"E1028"));
}

#[test]
fn explain_and_contract_commands_work() {
    let explain_known = run_aic(&["explain", "E2001", "--json"]);
    assert_eq!(explain_known.status.code(), Some(0));
    let known: serde_json::Value =
        serde_json::from_slice(&explain_known.stdout).expect("explain json");
    assert_eq!(known["known"], true);
    assert_eq!(known["code"], "E2001");

    let unknown = format!("E{}{}{}{}", 9, 9, 9, 9);
    let explain_unknown = run_aic(&["explain", &unknown]);
    assert_eq!(explain_unknown.status.code(), Some(1));
    let text = String::from_utf8_lossy(&explain_unknown.stdout);
    assert!(text.contains("unknown diagnostic code"));

    let contract = run_aic(&["contract", "--json"]);
    assert_eq!(contract.status.code(), Some(0));
    let contract_json: serde_json::Value =
        serde_json::from_slice(&contract.stdout).expect("contract json");
    assert_eq!(contract_json["version"], "1.0");
    assert_eq!(contract_json["protocol"]["name"], "aic-compiler-json");
    assert_eq!(contract_json["protocol"]["selected_version"], "1.0");
    assert!(contract_json["commands"].is_array());
    assert!(contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .any(|c| c["name"] == "ast"));
    assert!(contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .any(|c| c["name"] == "lsp"));
    assert!(contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .any(|c| c["name"] == "coverage"));
    assert!(contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .any(|c| c["name"] == "metrics"));
    assert!(contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .any(|c| c["name"] == "bench"));
    assert!(contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .any(|c| c["name"] == "context"));
    assert!(contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .any(|c| c["name"] == "query"));
    assert!(contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .any(|c| c["name"] == "symbols"));
    assert!(contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .any(|c| c["name"] == "scaffold"));
    assert!(contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .any(|c| c["name"] == "synthesize"));
    assert!(contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .any(|c| c["name"] == "testgen"));
    assert!(contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .any(|c| c["name"] == "checkpoint"));
    assert!(contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .any(|c| c["name"] == "patch"));
    let bench_contract = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|c| c["name"] == "bench")
        .expect("bench command contract");
    assert!(bench_contract["stable_flags"]
        .as_array()
        .expect("bench stable flags")
        .iter()
        .any(|flag| flag == "--compare"));
    assert!(bench_contract["stable_flags"]
        .as_array()
        .expect("bench stable flags")
        .iter()
        .any(|flag| flag == "--output"));
    let run_contract = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|c| c["name"] == "run")
        .expect("run command contract");
    assert!(run_contract["stable_flags"]
        .as_array()
        .expect("run stable flags")
        .iter()
        .any(|flag| flag == "--profile"));
    assert!(run_contract["stable_flags"]
        .as_array()
        .expect("run stable flags")
        .iter()
        .any(|flag| flag == "--profile-output"));
    let debug_contract = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|c| c["name"] == "debug")
        .expect("debug command contract");
    assert!(debug_contract["stable_flags"]
        .as_array()
        .expect("debug stable flags")
        .iter()
        .any(|flag| flag == "subcommands:dap"));
    assert!(debug_contract["stable_flags"]
        .as_array()
        .expect("debug stable flags")
        .iter()
        .any(|flag| flag == "dap --adapter"));
    let patch_contract = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|c| c["name"] == "patch")
        .expect("patch command contract");
    let context_contract = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|c| c["name"] == "context")
        .expect("context command contract");
    assert!(context_contract["stable_flags"]
        .as_array()
        .expect("context stable flags")
        .iter()
        .any(|flag| flag == "--for"));
    assert!(context_contract["stable_flags"]
        .as_array()
        .expect("context stable flags")
        .iter()
        .any(|flag| flag == "--depth"));
    let synthesize_contract = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|c| c["name"] == "synthesize")
        .expect("synthesize command contract");
    assert!(synthesize_contract["stable_flags"]
        .as_array()
        .expect("synthesize stable flags")
        .iter()
        .any(|flag| flag == "--from"));
    assert!(synthesize_contract["stable_flags"]
        .as_array()
        .expect("synthesize stable flags")
        .iter()
        .any(|flag| flag == "--project"));
    let testgen_contract = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|c| c["name"] == "testgen")
        .expect("testgen command contract");
    let checkpoint_contract = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|c| c["name"] == "checkpoint")
        .expect("checkpoint command contract");
    assert!(testgen_contract["stable_flags"]
        .as_array()
        .expect("testgen stable flags")
        .iter()
        .any(|flag| flag == "--strategy"));
    assert!(testgen_contract["stable_flags"]
        .as_array()
        .expect("testgen stable flags")
        .iter()
        .any(|flag| flag == "--emit-dir"));
    assert!(checkpoint_contract["stable_flags"]
        .as_array()
        .expect("checkpoint stable flags")
        .iter()
        .any(|flag| flag == "subcommands:create,list,restore,diff"));
    assert!(checkpoint_contract["stable_flags"]
        .as_array()
        .expect("checkpoint stable flags")
        .iter()
        .any(|flag| flag == "diff --to"));
    assert!(patch_contract["stable_flags"]
        .as_array()
        .expect("patch stable flags")
        .iter()
        .any(|flag| flag == "--preview"));
    assert!(patch_contract["stable_flags"]
        .as_array()
        .expect("patch stable flags")
        .iter()
        .any(|flag| flag == "--apply"));
    for phase in ["parse", "ast", "check", "build", "fix", "testgen", "patch"] {
        assert!(contract_json["schemas"][phase]["path"].is_string());
        assert!(contract_json["examples"][phase].is_string());
    }
}

#[test]
fn debug_dap_reports_missing_backend_when_path_is_empty() {
    let output = Command::new(support::liyana())
        .args(["debug", "dap"])
        .current_dir(repo_root())
        .env("PATH", "")
        .env_remove("LIYANA_DEBUG_ADAPTER")
        .env_remove("AIC_DEBUG_ADAPTER")
        .output()
        .expect("run liyana debug dap with empty PATH");
    assert_eq!(
        output.status.code(),
        Some(3),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unable to locate a debug adapter backend"),
        "expected missing-backend guidance in stderr, got:\n{stderr}"
    );
}

#[test]
fn debug_dap_accepts_explicit_adapter_path() {
    let adapter = if PathBuf::from("/usr/bin/true").is_file() {
        PathBuf::from("/usr/bin/true")
    } else {
        PathBuf::from("/bin/true")
    };
    if !adapter.is_file() {
        return;
    }

    let adapter_arg = adapter.to_string_lossy().to_string();
    let output = run_aic(&["debug", "dap", "--adapter", &adapter_arg]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn ast_command_emits_deterministic_typed_json_shape() {
    let project = tempdir().expect("project");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    let source_path = project.path().join("src/main.liy");
    fs::write(
        &source_path,
        concat!(
            "module ast.demo;\n",
            "fn main() -> Int requires true ensures true {\n",
            "    0\n",
            "}\n",
        ),
    )
    .expect("write source");

    let source = source_path.to_string_lossy().to_string();
    let first = run_aic(&["ast", "--json", &source]);
    assert_eq!(
        first.status.code(),
        Some(0),
        "ast stdout={}\nast stderr={}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    let second = run_aic(&["ast", "--json", &source]);
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(
        first.stdout, second.stdout,
        "liyana ast --json output must be deterministic"
    );

    let payload: Value = serde_json::from_slice(&first.stdout).expect("ast json");
    assert_eq!(payload["version"], "1.0");
    assert_eq!(payload["module"], "ast.demo");
    assert!(payload["ast"].is_object());
    assert!(payload["ir"].is_object());
    assert!(payload["resolved_types"].is_array());
    assert!(payload["generic_instantiations"].is_array());
    assert!(payload["function_effects"].is_object());
    assert!(payload["contracts"].is_object());
    assert!(payload["import_graph"].is_object());
    let diagnostics = payload["diagnostics"]
        .as_array()
        .expect("diagnostics array");
    assert!(
        diagnostics
            .iter()
            .all(|diag| diag["severity"].as_str() != Some("error")),
        "expected no error diagnostics, got: {diagnostics:#?}"
    );

    let resolved_types = payload["resolved_types"]
        .as_array()
        .expect("resolved_types array");
    assert!(
        resolved_types
            .iter()
            .all(|entry| entry["id"].is_u64() && entry["repr"].is_string()),
        "resolved_types entries missing id/repr: {resolved_types:#?}"
    );

    let contract_functions = payload["contracts"]["functions"]
        .as_array()
        .expect("contracts.functions");
    assert_eq!(contract_functions.len(), 1);
    assert_eq!(contract_functions[0]["function"], "main");
    assert!(contract_functions[0]["requires"]["span"]["start"].is_u64());
    assert!(contract_functions[0]["ensures"]["span"]["end"].is_u64());

    let import_graph = &payload["import_graph"];
    assert_eq!(import_graph["entry_module"], "ast.demo");
    assert!(import_graph["imports"]
        .as_array()
        .expect("import list")
        .is_empty());
    assert!(import_graph["edges"]
        .as_array()
        .expect("import edges")
        .is_empty());
}

#[test]
fn ast_command_emits_bitwise_operator_nodes() {
    let project = tempdir().expect("project");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    let source_path = project.path().join("src/main.liy");
    fs::write(
        &source_path,
        concat!(
            "module ast.bitwise;\n",
            "fn main() -> Int {\n",
            "    let mixed = ((0xF0 & 0x0F) | (0xAA ^ 0x0F)) << 1;\n",
            "    let shifted = mixed >> 2;\n",
            "    let logical = shifted >>> 1;\n",
            "    let inverted = ~logical;\n",
            "    inverted\n",
            "}\n",
        ),
    )
    .expect("write source");

    let source = source_path.to_string_lossy().to_string();
    let ast_out = run_aic(&["ast", "--json", &source]);
    assert_eq!(
        ast_out.status.code(),
        Some(0),
        "ast stdout={}\nast stderr={}",
        String::from_utf8_lossy(&ast_out.stdout),
        String::from_utf8_lossy(&ast_out.stderr)
    );
    let payload: Value = serde_json::from_slice(&ast_out.stdout).expect("ast json");
    let ast_json = serde_json::to_string(&payload["ast"]).expect("ast payload string");
    for op in ["BitAnd", "BitOr", "BitXor", "Shl", "Shr", "Ushr", "BitNot"] {
        assert!(
            ast_json.contains(op),
            "expected operator {op} to appear in AST payload: {ast_json}"
        );
    }
}

#[test]
fn ast_schema_references_are_consistent_in_contract_and_docs() {
    let contract = run_aic(&["contract", "--json"]);
    assert_eq!(contract.status.code(), Some(0));
    let contract_json: Value = serde_json::from_slice(&contract.stdout).expect("contract json");

    let ast_schema_path = contract_json["schemas"]["ast"]["path"]
        .as_str()
        .expect("ast schema path");
    let ast_example_path = contract_json["examples"]["ast"]
        .as_str()
        .expect("ast example path");

    assert_eq!(
        ast_schema_path,
        "docs/agent-tooling/schemas/ast-response.schema.json"
    );
    assert_eq!(ast_example_path, "examples/agent/protocol_ast.md");
    assert!(
        repo_root().join(ast_schema_path).exists(),
        "missing schema file at {ast_schema_path}"
    );
    assert!(
        repo_root().join(ast_example_path).exists(),
        "missing example artifact at {ast_example_path}"
    );

    let ast_command = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|command| command["name"] == "ast")
        .expect("ast command contract");
    assert!(ast_command["stable_flags"]
        .as_array()
        .expect("ast stable flags")
        .iter()
        .any(|flag| flag == "--json"));

    let tooling_readme = fs::read_to_string(repo_root().join("docs/agent-tooling/README.md"))
        .expect("read agent tooling README");
    assert!(
        tooling_readme.contains(ast_schema_path),
        "agent tooling README missing schema reference"
    );

    let protocol_doc = fs::read_to_string(repo_root().join("docs/agent-tooling/protocol-v1.md"))
        .expect("read protocol doc");
    assert!(
        protocol_doc.contains(ast_schema_path),
        "protocol doc missing schema reference"
    );
    assert!(
        protocol_doc.contains(ast_example_path),
        "protocol doc missing example reference"
    );
}

#[test]
fn testgen_schema_references_are_consistent_in_contract_and_docs() {
    let contract = run_aic(&["contract", "--json"]);
    assert_eq!(contract.status.code(), Some(0));
    let contract_json: Value = serde_json::from_slice(&contract.stdout).expect("contract json");

    let schema_path = contract_json["schemas"]["testgen"]["path"]
        .as_str()
        .expect("testgen schema path");
    let example_path = contract_json["examples"]["testgen"]
        .as_str()
        .expect("testgen example path");

    assert_eq!(
        schema_path,
        "docs/agent-tooling/schemas/testgen-response.schema.json"
    );
    assert_eq!(example_path, "examples/agent/protocol_testgen.json");
    assert!(
        repo_root().join(schema_path).exists(),
        "missing schema file at {schema_path}"
    );
    assert!(
        repo_root().join(example_path).exists(),
        "missing example artifact at {example_path}"
    );

    let command = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|entry| entry["name"] == "testgen")
        .expect("testgen command contract");
    assert!(command["stable_flags"]
        .as_array()
        .expect("testgen stable flags")
        .iter()
        .any(|flag| flag == "--strategy"));
    assert!(command["stable_flags"]
        .as_array()
        .expect("testgen stable flags")
        .iter()
        .any(|flag| flag == "--emit-dir"));

    let tooling_readme = fs::read_to_string(repo_root().join("docs/agent-tooling/README.md"))
        .expect("read agent tooling README");
    assert!(
        tooling_readme.contains(schema_path),
        "agent tooling README missing schema reference"
    );
    assert!(
        tooling_readme.contains("liyana testgen --strategy"),
        "agent tooling README missing testgen command reference"
    );

    let protocol_doc = fs::read_to_string(repo_root().join("docs/agent-tooling/protocol-v1.md"))
        .expect("read protocol doc");
    assert!(
        protocol_doc.contains(schema_path),
        "protocol doc missing schema reference"
    );
    assert!(
        protocol_doc.contains(example_path),
        "protocol doc missing example reference"
    );
}

#[test]
fn context_schema_references_are_consistent_in_contract_and_docs() {
    let contract = run_aic(&["contract", "--json"]);
    assert_eq!(contract.status.code(), Some(0));
    let contract_json: Value = serde_json::from_slice(&contract.stdout).expect("contract json");

    let schema_path = contract_json["schemas"]["context"]["path"]
        .as_str()
        .expect("context schema path");
    let example_path = contract_json["examples"]["context"]
        .as_str()
        .expect("context example path");

    assert_eq!(
        schema_path,
        "docs/agent-tooling/schemas/context-response.schema.json"
    );
    assert_eq!(example_path, "examples/agent/protocol_context.json");
    assert!(
        repo_root().join(schema_path).exists(),
        "missing schema file at {schema_path}"
    );
    assert!(
        repo_root().join(example_path).exists(),
        "missing example artifact at {example_path}"
    );

    let command = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|entry| entry["name"] == "context")
        .expect("context command contract");
    assert!(command["stable_flags"]
        .as_array()
        .expect("context stable flags")
        .iter()
        .any(|flag| flag == "--limit"));

    let tooling_readme = fs::read_to_string(repo_root().join("docs/agent-tooling/README.md"))
        .expect("read agent tooling README");
    assert!(
        tooling_readme.contains(schema_path),
        "agent tooling README missing schema reference"
    );

    let protocol_doc = fs::read_to_string(repo_root().join("docs/agent-tooling/protocol-v1.md"))
        .expect("read protocol doc");
    assert!(
        protocol_doc.contains(schema_path),
        "protocol doc missing schema reference"
    );
    assert!(
        protocol_doc.contains(example_path),
        "protocol doc missing example reference"
    );
}

#[test]
fn grammar_command_help_and_outputs_are_contract_stable() {
    let grammar_help = run_aic(&["grammar", "--help"]);
    assert_eq!(grammar_help.status.code(), Some(0));
    let grammar_help_text = String::from_utf8_lossy(&grammar_help.stdout);
    for flag in ["--ebnf", "--json"] {
        assert!(
            grammar_help_text.contains(flag),
            "missing `{flag}` in grammar help:\n{grammar_help_text}"
        );
    }

    let no_format = run_aic(&["grammar"]);
    assert_eq!(no_format.status.code(), Some(2));

    let expected_grammar = include_str!("../docs/grammar.ebnf");
    let ebnf = run_aic(&["grammar", "--ebnf"]);
    assert_eq!(ebnf.status.code(), Some(0));
    let ebnf_text = String::from_utf8_lossy(&ebnf.stdout);
    assert_eq!(ebnf_text, expected_grammar);

    let grammar_json = run_aic(&["grammar", "--json"]);
    assert_eq!(grammar_json.status.code(), Some(0));
    let grammar_value: Value = serde_json::from_slice(&grammar_json.stdout).expect("grammar json");
    assert_eq!(grammar_value["version"], "mvp-grammar-v8");
    assert_eq!(grammar_value["format"], "ebnf");
    assert_eq!(grammar_value["source_path"], "docs/grammar.ebnf");
    assert_eq!(
        grammar_value["source_contract_path"],
        "docs/reference/syntax.md"
    );
    assert_eq!(grammar_value["grammar"], expected_grammar);

    let contract = run_aic(&["contract", "--json"]);
    assert_eq!(contract.status.code(), Some(0));
    let contract_json: Value = serde_json::from_slice(&contract.stdout).expect("contract json");
    let grammar_command = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|command| command["name"] == "grammar")
        .expect("grammar command contract");
    assert!(grammar_command["stable_flags"]
        .as_array()
        .expect("stable flags")
        .iter()
        .any(|flag| flag == "--ebnf"));
    assert!(grammar_command["stable_flags"]
        .as_array()
        .expect("stable flags")
        .iter()
        .any(|flag| flag == "--json"));
}

#[test]
fn diag_apply_fixes_dry_run_and_apply_are_deterministic() {
    let project = tempdir().expect("project");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    let source_path = project.path().join("src/main.liy");
    fs::write(
        &source_path,
        "module fixdemo.main;\nfn main() -> Int {\n    let x = 1\n    x\n}\n",
    )
    .expect("write source");

    let source_path_str = source_path.to_string_lossy().to_string();
    let original = fs::read_to_string(&source_path).expect("read original");

    let dry_run_1 = run_aic(&[
        "diag",
        "apply-fixes",
        &source_path_str,
        "--dry-run",
        "--json",
    ]);
    assert_eq!(
        dry_run_1.status.code(),
        Some(0),
        "dry-run-1 stdout={}\nstderr={}",
        String::from_utf8_lossy(&dry_run_1.stdout),
        String::from_utf8_lossy(&dry_run_1.stderr)
    );
    let dry_run_1_json: serde_json::Value =
        serde_json::from_slice(&dry_run_1.stdout).expect("dry run json");
    assert_eq!(dry_run_1_json["mode"], "dry-run");
    assert!(dry_run_1_json["conflicts"]
        .as_array()
        .expect("conflicts")
        .is_empty());
    assert!(!dry_run_1_json["applied_edits"]
        .as_array()
        .expect("applied edits")
        .is_empty());

    let dry_run_2 = run_aic(&[
        "diag",
        "apply-fixes",
        &source_path_str,
        "--dry-run",
        "--json",
    ]);
    assert_eq!(dry_run_2.status.code(), Some(0));
    let dry_run_2_json: serde_json::Value =
        serde_json::from_slice(&dry_run_2.stdout).expect("dry run json 2");
    assert_eq!(
        dry_run_1_json["applied_edits"],
        dry_run_2_json["applied_edits"]
    );

    let after_dry_run = fs::read_to_string(&source_path).expect("read after dry-run");
    assert_eq!(original, after_dry_run);

    let apply = run_aic(&["diag", "apply-fixes", &source_path_str, "--json"]);
    assert_eq!(
        apply.status.code(),
        Some(0),
        "apply stdout={}\nstderr={}",
        String::from_utf8_lossy(&apply.stdout),
        String::from_utf8_lossy(&apply.stderr)
    );
    let apply_json: serde_json::Value = serde_json::from_slice(&apply.stdout).expect("apply json");
    assert_eq!(apply_json["mode"], "apply");
    assert!(apply_json["conflicts"]
        .as_array()
        .expect("conflicts")
        .is_empty());

    let rewritten = fs::read_to_string(&source_path).expect("read rewritten");
    assert!(rewritten.contains("let x = 1;"));

    let check = run_aic(&["check", &source_path_str]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "check stdout={}\nstderr={}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn diag_apply_fixes_supports_warn_unused_edits() {
    let project = tempdir().expect("project");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    let source_path = project.path().join("src/main.liy");
    fs::write(
        &source_path,
        concat!(
            "module warnunused.demo;\n",
            "import std.io;\n",
            "fn helper() -> Int {\n",
            "    1\n",
            "}\n",
            "fn main() -> Int {\n",
            "    let scratch = helper();\n",
            "    0\n",
            "}\n",
        ),
    )
    .expect("write source");

    let source_path_str = source_path.to_string_lossy().to_string();
    let dry_run = run_aic(&[
        "diag",
        "apply-fixes",
        &source_path_str,
        "--warn-unused",
        "--dry-run",
        "--json",
    ]);
    assert_eq!(
        dry_run.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&dry_run.stdout),
        String::from_utf8_lossy(&dry_run.stderr)
    );
    let dry_run_json: serde_json::Value =
        serde_json::from_slice(&dry_run.stdout).expect("dry-run json");
    let edits = dry_run_json["applied_edits"]
        .as_array()
        .expect("applied edits array");
    assert!(
        edits.len() >= 2,
        "expected at least import+variable edits, got: {dry_run_json:#}"
    );

    let apply = run_aic(&[
        "diag",
        "apply-fixes",
        &source_path_str,
        "--warn-unused",
        "--json",
    ]);
    assert_eq!(
        apply.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&apply.stdout),
        String::from_utf8_lossy(&apply.stderr)
    );

    let rewritten = fs::read_to_string(&source_path).expect("read rewritten");
    assert!(
        !rewritten.contains("import std.io;"),
        "expected unused import to be removed: {rewritten}"
    );
    assert!(
        rewritten.contains("let _scratch = helper();"),
        "expected unused variable to be prefixed: {rewritten}"
    );
}

#[test]
fn check_reports_unsupported_trait_members_without_hanging() {
    let started = std::time::Instant::now();
    let output = run_aic(&[
        "check",
        "examples/core/trait_unsupported_members_invalid.liy",
        "--json",
    ]);
    let elapsed = started.elapsed();
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    // The original repro made the parser loop forever; recovery must finish
    // promptly. The bound is generous to tolerate slow CI process startup.
    assert!(
        elapsed < std::time::Duration::from_secs(10),
        "liyana check took {elapsed:?}"
    );
    let diags: Value = serde_json::from_slice(&output.stdout).expect("diagnostics json");
    let codes: Vec<&str> = diags
        .as_array()
        .expect("diagnostics array")
        .iter()
        .filter_map(|diag| diag["code"].as_str())
        .collect();
    assert_eq!(codes, vec!["E1084"], "diags={diags:#}");
}

#[test]
fn check_single_file_is_fast_regardless_of_path_form_and_cwd() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    // A large directory of unrelated, partly invalid files next to the entry.
    // Single-file checks must not parse them (this used to take 40-140 s and
    // failed on unrelated duplicate modules or unreadable directories).
    fs::create_dir_all(root.join("probes/nested")).expect("mkdir probes");
    for idx in 0..2000 {
        fs::write(
            root.join(format!("probes/nested/p{idx}.liy")),
            format!(
                "module probes.p{};\nfn f{idx}() -> Int {{ {idx} }}\n",
                idx % 7
            ),
        )
        .expect("write probe");
    }
    fs::write(root.join("probes/broken.liy"), "trait T { type X; fn f( ").expect("write broken");
    fs::create_dir_all(root.join("work")).expect("mkdir work");
    fs::write(root.join("work/one.liy"), "fn main() -> Int { 0 }\n").expect("write entry");
    fs::write(root.join("one.liy"), "fn main() -> Int { 0 }\n").expect("write root entry");

    let absolute = root.join("one.liy").to_string_lossy().to_string();
    let dotted = root.join("work/../one.liy").to_string_lossy().to_string();
    let cases: Vec<(std::path::PathBuf, String)> = vec![
        (root.to_path_buf(), "one.liy".to_string()),
        (root.join("work"), "../one.liy".to_string()),
        (root.join("work"), "one.liy".to_string()),
        (repo_root(), absolute.clone()),
        (std::path::PathBuf::from("/"), absolute),
        (repo_root(), dotted),
    ];
    for (cwd, file) in cases {
        // Best of three runs: parallel test load can delay process startup, but
        // the old directory walk was slow on every run.
        let mut elapsed = std::time::Duration::MAX;
        let mut output = None;
        for _ in 0..3 {
            let started = std::time::Instant::now();
            let run = run_aic_in_dir(&cwd, &["check", &file]);
            elapsed = elapsed.min(started.elapsed());
            output = Some(run);
            if elapsed < std::time::Duration::from_secs(1) {
                break;
            }
        }
        let output = output.expect("liyana check output");
        assert_eq!(
            output.status.code(),
            Some(0),
            "cwd={} file={file}\nstdout={}\nstderr={}",
            cwd.display(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            elapsed < std::time::Duration::from_secs(1),
            "liyana check took {elapsed:?} for cwd={} file={file}",
            cwd.display()
        );
    }
}

#[test]
fn check_reports_line_column_positions_once_per_diagnostic() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("positions.liy");
    fs::write(
        &file,
        "fn helper() -> Int {\n    missing_one\n}\n\nfn main() -> Int {\n    // é\n    missing_two\n}\n",
    )
    .expect("write source");
    let file_arg = file.to_string_lossy().to_string();

    let json_out = run_aic(&["check", &file_arg, "--json"]);
    assert_eq!(json_out.status.code(), Some(1));
    let diags: Value = serde_json::from_slice(&json_out.stdout).expect("diagnostics json");
    let diags = diags.as_array().expect("array");
    let positions: Vec<(u64, u64, u64, u64)> = diags
        .iter()
        .map(|diag| {
            let span = &diag["spans"][0];
            (
                span["start_line"].as_u64().expect("start_line"),
                span["start_column"].as_u64().expect("start_column"),
                span["end_line"].as_u64().expect("end_line"),
                span["end_column"].as_u64().expect("end_column"),
            )
        })
        .collect();
    assert_eq!(
        positions,
        vec![(2, 5, 2, 16), (7, 5, 7, 16)],
        "diags={diags:#?}"
    );

    let text_out = run_aic(&["check", &file_arg]);
    assert_eq!(text_out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&text_out.stdout).to_string();
    let headers = text
        .lines()
        .filter(|line| line.starts_with("error["))
        .count();
    assert_eq!(
        headers,
        diags.len(),
        "each diagnostic printed once:\n{text}"
    );
    let canonical = diags[0]["spans"][0]["file"].as_str().expect("span file");
    assert!(
        text.contains(&format!("  --> {canonical}:2:5\n")),
        "text={text}"
    );
    assert!(
        text.contains(&format!("  --> {canonical}:7:5\n")),
        "text={text}"
    );
}

#[test]
fn check_and_build_reject_unknown_type_names_before_codegen() {
    let check = run_aic(&["check", "examples/core/unknown_type_invalid.liy", "--json"]);
    assert_eq!(check.status.code(), Some(1));
    let diags: Value = serde_json::from_slice(&check.stdout).expect("diagnostics json");
    let unknown: Vec<&Value> = diags
        .as_array()
        .expect("array")
        .iter()
        .filter(|diag| diag["code"] == "E1228")
        .collect();
    assert_eq!(unknown.len(), 2, "param and return type: {diags:#}");
    for diag in &unknown {
        assert_eq!(diag["message"], "unknown type 'I32'");
        assert!(
            diag["help"]
                .as_array()
                .expect("help")
                .iter()
                .any(|help| help == "did you mean 'Int32'?"),
            "{diag:#}"
        );
    }

    let dir = tempdir().expect("tempdir");
    let out = dir.path().join("unknown_type_bin");
    let build = run_aic(&[
        "build",
        "examples/core/unknown_type_invalid.liy",
        "-o",
        &out.to_string_lossy(),
    ]);
    assert_ne!(build.status.code(), Some(0));
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(text.contains("E1228"), "build output: {text}");
    assert!(
        !text.contains("E5019"),
        "codegen must not be reached: {text}"
    );
    assert!(!out.exists());
}

#[test]
fn check_and_build_reject_std_types_without_their_module_before_codegen() {
    let check = run_aic(&[
        "check",
        "examples/core/std_type_without_import_invalid.liy",
        "--json",
    ]);
    assert_eq!(check.status.code(), Some(1));
    let diags: Value = serde_json::from_slice(&check.stdout).expect("diagnostics json");
    let missing: Vec<&Value> = diags
        .as_array()
        .expect("array")
        .iter()
        .filter(|diag| diag["code"] == "E1313")
        .collect();
    assert_eq!(missing.len(), 2, "param and return type: {diags:#}");
    for diag in &missing {
        assert_eq!(
            diag["message"],
            "type 'Vec' is defined in module 'std.vec', which is not imported"
        );
        assert!(
            diag["help"]
                .as_array()
                .expect("help")
                .iter()
                .any(|help| help == "add `import std.vec;` at the top of the file"),
            "{diag:#}"
        );
    }

    let dir = tempdir().expect("tempdir");
    let out = dir.path().join("std_type_without_import_bin");
    let build = run_aic(&[
        "build",
        "examples/core/std_type_without_import_invalid.liy",
        "-o",
        &out.to_string_lossy(),
    ]);
    assert_ne!(build.status.code(), Some(0));
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(text.contains("E1313"), "build output: {text}");
    assert!(
        !text.contains("E5019"),
        "codegen must not be reached: {text}"
    );
    assert!(!out.exists());
}

#[test]
fn std_types_build_when_their_module_is_loaded_directly_or_transitively() {
    let dir = tempdir().expect("tempdir");
    // `std.string` imports `std.vec`, so the Vec layout is loaded without a
    // direct `import std.vec;`.
    let cases = [
        ("direct.liy", "import std.vec;", "Vec[Int]"),
        ("transitive.liy", "import std.string;", "Vec[String]"),
        ("bytes.liy", "import std.bytes;", "Bytes"),
        ("map.liy", "import std.map;", "Map[String, Int]"),
        ("json.liy", "import std.json;", "JsonValue"),
    ];
    for (name, import, ty) in cases {
        let src = dir.path().join(name);
        fs::write(
            &src,
            format!("{import}\n\nfn keep(x: {ty}) -> {ty} {{\n    x\n}}\n\nfn main() -> Int {{\n    0\n}}\n"),
        )
        .expect("write source");
        let src_path = src.to_string_lossy().to_string();
        let check = run_aic(&["check", &src_path]);
        assert_eq!(
            check.status.code(),
            Some(0),
            "{name}: {}{}",
            String::from_utf8_lossy(&check.stdout),
            String::from_utf8_lossy(&check.stderr)
        );
        let out = dir.path().join(format!("{name}.bin"));
        let build = run_aic(&["build", &src_path, "-o", &out.to_string_lossy()]);
        assert_eq!(
            build.status.code(),
            Some(0),
            "{name}: {}{}",
            String::from_utf8_lossy(&build.stdout),
            String::from_utf8_lossy(&build.stderr)
        );
        assert!(out.exists(), "{name}: missing artifact");
    }
}

#[test]
fn check_rejects_closure_assignment_to_captured_variable() {
    let check = run_aic(&[
        "check",
        "examples/core/closure_capture_mutation_invalid.liy",
        "--json",
    ]);
    assert_eq!(check.status.code(), Some(1));
    let diags: Value = serde_json::from_slice(&check.stdout).expect("diagnostics json");
    let found: Vec<&Value> = diags
        .as_array()
        .expect("array")
        .iter()
        .filter(|diag| diag["code"] == "E1289")
        .collect();
    assert_eq!(found.len(), 1, "{diags:#}");
    assert_eq!(
        found[0]["message"],
        "closure cannot assign to captured variable 'n'"
    );
    assert!(found[0]["help"][0]
        .as_str()
        .expect("help")
        .contains("return the new value"));
}

#[test]
fn module_shadowing_order_local_then_user_then_std() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("liyana.toml"),
        "[package]\nname = \"proj\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write manifest");
    fs::write(
        root.join("src/util.liy"),
        "module app.util;\npub fn count(x: Int) -> Int { x + 100 }\npub fn size(x: Int) -> Int { x + 200 }\n",
    )
    .expect("write util");
    fs::write(
        root.join("src/other.liy"),
        "module app.other;\npub fn size(x: Int) -> Int { x + 300 }\n",
    )
    .expect("write other");

    // A user module beats std; the local definition beats both.
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module app.main;\n",
            "import std.io;\n",
            "import std.vec;\n",
            "import app.util;\n",
            "fn len(x: Int) -> Int { x + 1 }\n",
            "fn main() -> Int effects { io } capabilities { io } {\n",
            "    print_int(count(1));\n",
            "    print_int(len(1));\n",
            "    print_int(util.count(2));\n",
            "    0\n",
            "}\n",
        ),
    )
    .expect("write main");
    let run = run_aic_in_dir(root, &["run", "."]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "stderr={}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "101\n2\n102\n");

    // Two user modules with the same name are still ambiguous.
    fs::write(
        root.join("src/main.liy"),
        concat!(
            "module app.main;\n",
            "import app.util;\n",
            "import app.other;\n",
            "fn main() -> Int { size(1) }\n",
        ),
    )
    .expect("write ambiguous main");
    let check = run_aic_in_dir(root, &["check", ".", "--json"]);
    assert_eq!(check.status.code(), Some(1));
    let diags: Value = serde_json::from_slice(&check.stdout).expect("diagnostics json");
    assert!(
        diags
            .as_array()
            .expect("array")
            .iter()
            .any(|diag| diag["code"] == "E2104"),
        "{diags:#}"
    );
}

#[test]
fn test_harness_runs_categories_and_reports_json() {
    let all = run_aic(&["test", "examples/e7/harness", "--json"]);
    assert_eq!(all.status.code(), Some(0));
    let report: serde_json::Value = serde_json::from_slice(&all.stdout).expect("harness report");
    assert_eq!(report["total"], 3);
    assert_eq!(report["failed"], 0);

    let compile_fail_mode = run_aic(&[
        "test",
        "examples/e7/harness",
        "--mode",
        "compile-fail",
        "--json",
    ]);
    assert_eq!(compile_fail_mode.status.code(), Some(0));
    let report: serde_json::Value =
        serde_json::from_slice(&compile_fail_mode.stdout).expect("compile-fail report");
    assert_eq!(report["total"], 1);
    assert_eq!(report["failed"], 0);
}

#[test]
fn test_command_discovers_attribute_tests_and_supports_filter() {
    let dir = tempdir().expect("tempdir");
    let test_file = dir.path().join("tests.liy");
    fs::write(
        &test_file,
        r#"
#[test]
fn test_addition() -> () {
    assert_eq(1 + 1, 2);
    assert(true);
    assert_ne(1, 2);
}

#[test]
#[should_panic]
fn test_division_by_zero() -> () {
    assert_eq(1, 2);
}
"#,
    )
    .expect("write attribute tests");

    let root = dir.path().to_string_lossy().to_string();

    let all = run_aic(&["test", &root, "--json"]);
    assert_eq!(
        all.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&all.stdout),
        String::from_utf8_lossy(&all.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&all.stdout).expect("json report");
    assert_eq!(report["total"], 2, "report={report:#}");
    assert_eq!(report["failed"], 0, "report={report:#}");

    let report_file = dir.path().join(".liyana-cache/test/test_results.json");
    assert!(
        report_file.exists(),
        "missing report file: {}",
        report_file.display()
    );

    let filtered = run_aic(&["test", &root, "--filter", "addition", "--json"]);
    assert_eq!(
        filtered.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&filtered.stdout),
        String::from_utf8_lossy(&filtered.stderr)
    );
    let filtered_report: serde_json::Value =
        serde_json::from_slice(&filtered.stdout).expect("filtered json report");
    assert_eq!(filtered_report["total"], 1, "report={filtered_report:#}");
    assert_eq!(filtered_report["failed"], 0, "report={filtered_report:#}");
}

fn write_pkg_project(root: &std::path::Path, name: &str, version: &str, module: &str, body: &str) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("liyana.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\nmain = \"src/main.liy\"\n"),
    )
    .expect("write manifest");
    fs::write(
        root.join("src/main.liy"),
        format!("module {module}.main;\n{body}\n"),
    )
    .expect("write source");
}

fn write_consumer_project(root: &std::path::Path) {
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("liyana.toml"),
        "[package]\nname = \"consumer_app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write consumer manifest");
    fs::write(
        root.join("src/main.liy"),
        "module consumer_app.main;\nfn main() -> Int { 0 }\n",
    )
    .expect("write consumer source");
}

fn write_workspace_demo(root: &std::path::Path) {
    fs::create_dir_all(root.join("packages/util/src")).expect("mkdir util");
    fs::create_dir_all(root.join("packages/app/src")).expect("mkdir app");
    fs::write(
        root.join("liyana.workspace.toml"),
        "[workspace]\nmembers = [\"packages/app\", \"packages/util\"]\n",
    )
    .expect("write workspace manifest");

    fs::write(
        root.join("packages/util/liyana.toml"),
        "[package]\nname = \"util_pkg\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write util manifest");
    fs::write(
        root.join("packages/util/src/main.liy"),
        "module util_pkg.main;\npub fn value() -> Int { 42 }\n",
    )
    .expect("write util source");

    fs::write(
        root.join("packages/app/liyana.toml"),
        concat!(
            "[package]\n",
            "name = \"app_pkg\"\n",
            "version = \"0.1.0\"\n",
            "main = \"src/main.liy\"\n\n",
            "[dependencies]\n",
            "util_pkg = { path = \"../util\" }\n",
        ),
    )
    .expect("write app manifest");
    fs::write(
        root.join("packages/app/src/main.liy"),
        "module app_pkg.main;\nimport util_pkg.main;\nfn main() -> Int { util_pkg.main.value() }\n",
    )
    .expect("write app source");
}

fn write_incremental_daemon_demo(root: &std::path::Path) {
    fs::create_dir_all(root.join("dep/src")).expect("mkdir dep");
    fs::create_dir_all(root.join("app/src")).expect("mkdir app");

    fs::write(
        root.join("dep/liyana.toml"),
        "[package]\nname = \"inc_dep\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write dep manifest");
    fs::write(
        root.join("dep/src/main.liy"),
        "module inc_dep.main;\npub fn base() -> Int { 40 }\n",
    )
    .expect("write dep source");

    fs::write(
        root.join("app/liyana.toml"),
        concat!(
            "[package]\n",
            "name = \"inc_app\"\n",
            "version = \"0.1.0\"\n",
            "main = \"src/main.liy\"\n\n",
            "[dependencies]\n",
            "inc_dep = { path = \"../dep\" }\n",
        ),
    )
    .expect("write app manifest");
    fs::write(
        root.join("app/src/main.liy"),
        concat!(
            "module inc_app.main;\n",
            "import std.io;\n",
            "import inc_dep.main;\n",
            "fn main() -> Int effects { io } capabilities { io } {\n",
            "  print_int(inc_dep.main.base() + 2);\n",
            "  0\n",
            "}\n",
        ),
    )
    .expect("write app source");
}

#[test]
fn pkg_publish_search_install_roundtrip() {
    let registry = tempdir().expect("registry");
    let package = tempdir().expect("package");
    let consumer = tempdir().expect("consumer");

    write_pkg_project(
        package.path(),
        "http_client",
        "1.2.0",
        "http_client",
        "pub fn get() -> Int { 42 }",
    );

    let publish = run_aic(&[
        "pkg",
        "publish",
        package.path().to_str().expect("pkg path"),
        "--registry",
        registry.path().to_str().expect("registry path"),
    ]);
    assert_eq!(publish.status.code(), Some(0));

    let search = run_aic(&[
        "pkg",
        "search",
        "http",
        "--registry",
        registry.path().to_str().expect("registry path"),
        "--json",
    ]);
    assert_eq!(search.status.code(), Some(0));
    let search_json: serde_json::Value =
        serde_json::from_slice(&search.stdout).expect("search json");
    assert!(search_json.is_array());
    assert_eq!(search_json[0]["package"], "http_client");
    assert_eq!(search_json[0]["latest"], "1.2.0");

    fs::create_dir_all(consumer.path().join("src")).expect("mkdir consumer src");
    fs::write(
        consumer.path().join("liyana.toml"),
        "[package]\nname = \"consumer_app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write consumer manifest");
    fs::write(
        consumer.path().join("src/main.liy"),
        "module consumer_app.main;\nimport http_client.main;\nfn main() -> Int { http_client.main.get() }\n",
    )
    .expect("write consumer source");

    let install = run_aic(&[
        "pkg",
        "install",
        "http_client@^1.0.0",
        "--path",
        consumer.path().to_str().expect("consumer path"),
        "--registry",
        registry.path().to_str().expect("registry path"),
    ]);
    assert_eq!(install.status.code(), Some(0));

    assert!(consumer
        .path()
        .join("deps/http_client/liyana.toml")
        .exists());
    assert!(consumer.path().join("liyana.lock").exists());

    let check = run_aic(&["check", consumer.path().to_str().expect("consumer path")]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "check stdout={}\nstderr={}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
}

#[test]
fn build_links_native_c_library_from_manifest_native_section() {
    let project = tempdir().expect("project");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    fs::create_dir_all(project.path().join("native")).expect("mkdir native");

    fs::write(
        project.path().join("liyana.toml"),
        r#"[package]
name = "ffi_demo"
version = "0.1.0"
main = "src/main.liy"

[native]
libs = ["ffiadd"]
search_paths = ["native"]
"#,
    )
    .expect("write manifest");
    fs::write(
        project.path().join("src/main.liy"),
        r#"module ffi_demo.main;
import std.io;

extern "C" fn ffi_add42(x: Int) -> Int effects { };

fn add42(x: Int) -> Int {
    unsafe { ffi_add42(x) }
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(add42(0));
    0
}
"#,
    )
    .expect("write source");
    fs::write(
        project.path().join("native/add.c"),
        "#include <stdint.h>\nint64_t ffi_add42(int64_t x) { return x + 42; }\n",
    )
    .expect("write c source");

    let compile_obj = Command::new("clang")
        .args(["-O0", "-c", "native/add.c", "-o", "native/add.o"])
        .current_dir(project.path())
        .output()
        .expect("compile c object");
    assert!(
        compile_obj.status.success(),
        "clang stderr={}",
        String::from_utf8_lossy(&compile_obj.stderr)
    );
    let archive = Command::new("ar")
        .args(["rcs", "native/libffiadd.a", "native/add.o"])
        .current_dir(project.path())
        .output()
        .expect("archive static lib");
    assert!(
        archive.status.success(),
        "ar stderr={}",
        String::from_utf8_lossy(&archive.stderr)
    );

    let run = run_aic_in_dir(project.path(), &["run", "src/main.liy"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n");
}

fn extern_effect_error_codes(output: &std::process::Output) -> Vec<String> {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let mut codes = text
        .match_indices("error[")
        .filter_map(|(at, _)| text.get(at + 6..at + 11))
        .map(str::to_string)
        .collect::<Vec<_>>();
    codes.sort();
    codes.dedup();
    codes
}

#[test]
fn extern_effects_check_and_build_agree() {
    let project = tempdir().expect("project");
    let cases = [
        (
            "missing_clause.liy",
            "extern \"C\" fn puts(s: String) -> Int32;\nfn main() -> Int { 0 }\n",
            vec!["E2010"],
        ),
        (
            "pure_caller.liy",
            "extern \"C\" fn puts(s: String) -> Int32 effects { io };\nfn greet() -> Int32 { unsafe { puts(\"hi\") } }\nfn main() -> Int { 0 }\n",
            vec!["E2001", "E2009"],
        ),
        (
            "declared.liy",
            "extern \"C\" fn putchar(c: Int32) -> Int32 effects { io };\nfn main() -> Int effects { io } capabilities { io } {\n    let written = unsafe { putchar(10i32) };\n    if written == 10i32 { 0 } else { 1 }\n}\n",
            vec![],
        ),
    ];
    for (name, source, expected) in cases {
        let path = project.path().join(name);
        fs::write(&path, source).expect("write source");
        let path_str = path.to_string_lossy().to_string();
        let out_str = project
            .path()
            .join(format!("{name}.bin"))
            .to_string_lossy()
            .to_string();

        let check = run_aic(&["check", &path_str]);
        let build = run_aic(&["build", &path_str, "-o", &out_str]);
        let check_codes = extern_effect_error_codes(&check);
        let build_codes = extern_effect_error_codes(&build);
        assert_eq!(check_codes, expected, "check codes for {name}");
        assert_eq!(
            build_codes, check_codes,
            "build must agree with check for {name}"
        );
        assert_eq!(
            check.status.success(),
            expected.is_empty(),
            "check status for {name}: {}",
            String::from_utf8_lossy(&check.stderr)
        );
        assert_eq!(
            build.status.success(),
            expected.is_empty(),
            "build status for {name}: {}",
            String::from_utf8_lossy(&build.stderr)
        );
    }
}

#[test]
fn build_release_defaults_to_o2_and_allows_opt_level_override() {
    let project = tempdir().expect("project");
    write_build_opt_project(project.path());

    let release_output = project.path().join("release-default-bin");
    let release_output_str = release_output.to_string_lossy().to_string();
    let release_telemetry = project.path().join("telemetry-release.jsonl");
    let release_telemetry_str = release_telemetry.to_string_lossy().to_string();

    let release = run_aic_in_dir_with_env(
        project.path(),
        &[
            "build",
            "src/main.liy",
            "--release",
            "--output",
            &release_output_str,
        ],
        &[("LIYANA_TELEMETRY_PATH", &release_telemetry_str)],
    );
    assert_eq!(
        release.status.code(),
        Some(0),
        "release build stdout={}\nstderr={}",
        String::from_utf8_lossy(&release.stdout),
        String::from_utf8_lossy(&release.stderr)
    );
    assert_eq!(read_clang_opt_level(&release_telemetry), "O2");

    let override_output = project.path().join("release-override-bin");
    let override_output_str = override_output.to_string_lossy().to_string();
    let override_telemetry = project.path().join("telemetry-override.jsonl");
    let override_telemetry_str = override_telemetry.to_string_lossy().to_string();

    let overridden = run_aic_in_dir_with_env(
        project.path(),
        &[
            "build",
            "src/main.liy",
            "--release",
            "--opt-level",
            "O3",
            "--output",
            &override_output_str,
        ],
        &[("LIYANA_TELEMETRY_PATH", &override_telemetry_str)],
    );
    assert_eq!(
        overridden.status.code(),
        Some(0),
        "override build stdout={}\nstderr={}",
        String::from_utf8_lossy(&overridden.stdout),
        String::from_utf8_lossy(&overridden.stderr)
    );
    assert_eq!(read_clang_opt_level(&override_telemetry), "O3");
}

#[test]
fn build_short_o_flag_propagates_and_invalid_opt_level_is_rejected() {
    let project = tempdir().expect("project");
    write_build_opt_project(project.path());

    let output_path = project.path().join("short-o-bin");
    let output_path_str = output_path.to_string_lossy().to_string();
    let telemetry_path = project.path().join("telemetry-short-o.jsonl");
    let telemetry_path_str = telemetry_path.to_string_lossy().to_string();

    let short_o = run_aic_in_dir_with_env(
        project.path(),
        &["build", "src/main.liy", "-O1", "--output", &output_path_str],
        &[("LIYANA_TELEMETRY_PATH", &telemetry_path_str)],
    );
    assert_eq!(
        short_o.status.code(),
        Some(0),
        "short -O build stdout={}\nstderr={}",
        String::from_utf8_lossy(&short_o.stdout),
        String::from_utf8_lossy(&short_o.stderr)
    );
    assert_eq!(read_clang_opt_level(&telemetry_path), "O1");

    let invalid = run_aic_in_dir(
        project.path(),
        &["build", "src/main.liy", "--opt-level", "O9"],
    );
    assert_eq!(invalid.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&invalid.stderr);
    assert!(
        stderr.contains("invalid optimization level"),
        "stderr={stderr}"
    );
}

#[test]
fn run_profile_writes_profile_json_with_top_functions() {
    let project = tempdir().expect("project");
    write_profile_demo_project(project.path());

    let run = run_aic_in_dir(project.path(), &["run", "src/main.liy", "--profile"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "7\n");

    let profile_path = project.path().join("profile.json");
    assert!(profile_path.exists(), "expected profile.json to be written");
    let profile: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(profile_path).expect("read profile"))
            .expect("profile json");

    assert_eq!(profile["phase"], "profile");
    assert_eq!(profile["schema_version"], "1.0");
    let top = profile["top_functions"].as_array().expect("top functions");
    assert!(!top.is_empty(), "expected non-empty top_functions");
    assert!(
        top.iter().any(|entry| entry["function"] == "run.execute"),
        "top_functions={profile:#}"
    );
    for entry in top {
        assert!(entry["function"].is_string());
        assert!(entry["self_time_ms"].is_number());
        assert!(entry["total_time_ms"].is_number());
    }

    let mut previous = f64::INFINITY;
    for entry in top {
        let total = entry["total_time_ms"].as_f64().expect("total_time_ms");
        assert!(
            total <= previous + f64::EPSILON,
            "top_functions should be sorted by total_time_ms desc: {profile:#}"
        );
        previous = total;
    }
}

#[test]
fn run_profile_output_flag_writes_custom_profile_path() {
    let project = tempdir().expect("project");
    write_profile_demo_project(project.path());
    let custom = project.path().join("reports/custom-profile.json");
    let custom_str = custom.to_string_lossy().to_string();

    let run = run_aic_in_dir(
        project.path(),
        &[
            "run",
            "src/main.liy",
            "--profile",
            "--profile-output",
            &custom_str,
        ],
    );
    assert_eq!(run.status.code(), Some(0));
    assert!(custom.exists(), "expected custom profile output path");

    let profile: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(custom).expect("read profile"))
            .expect("profile json");
    assert_eq!(profile["phase"], "profile");
    assert!(profile["top_functions"].is_array());
}

#[test]
fn run_check_leaks_reports_clean_exit_without_leak_diagnostic() {
    let project = tempdir().expect("project");
    write_leak_clean_project(project.path());

    let run = run_aic_in_dir(project.path(), &["run", "src/main.liy", "--check-leaks"]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        !stderr.contains("memory_leak_detected"),
        "unexpected leak report for clean program: {stderr}"
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "entry 9 tag 9 of 10\n",
        "stderr={stderr}"
    );
}

#[test]
fn run_check_leaks_reports_detected_leaks_and_fails() {
    let project = tempdir().expect("project");
    write_leak_positive_project(project.path());

    let run = run_aic_in_dir(project.path(), &["run", "src/main.liy", "--check-leaks"]);
    assert_eq!(
        run.status.code(),
        Some(1),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stderr = String::from_utf8_lossy(&run.stderr);
    let leak_line = stderr
        .lines()
        .find(|line| line.contains("\"memory_leak_detected\""))
        .unwrap_or_else(|| panic!("missing leak report in stderr: {stderr}"));
    let payload: serde_json::Value = serde_json::from_str(leak_line).expect("leak json");
    assert_eq!(payload["code"], "memory_leak_detected");
    assert!(
        payload["count"].as_u64().unwrap_or(0) > 0,
        "expected positive leaked allocation count: {payload:#}"
    );
    assert!(
        payload["bytes"].as_u64().unwrap_or(0) > 0,
        "expected positive leaked bytes: {payload:#}"
    );
    assert!(payload["first_allocation"]["site"].is_string());
    assert!(payload["first_allocation"]["line"].is_number());
}

#[cfg(unix)]
#[test]
fn a_program_ends_with_the_aic_run_that_started_it() {
    use std::io::{BufRead, BufReader, Read};

    let project = tempdir().expect("project");
    let source = r#"module demo.wait;

import std.io;
import std.time;

fn main() -> Int effects { io, time } capabilities { io, time } {
    println_str("started");
    let _ = flush_stdout_stream();
    sleep_ms(120000);
    0
}
"#;
    fs::write(project.path().join("wait.liy"), source).expect("write source");
    let mut run = Command::new(support::liyana())
        .args(["run", "wait.liy"])
        .current_dir(project.path())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("run aic");
    let mut output = BufReader::new(run.stdout.take().expect("stdout"));
    let mut line = String::new();
    output.read_line(&mut line).expect("read output");
    assert_eq!(line, "started\n");

    // Nothing in `liyana` can react to this signal.
    run.kill().expect("stop aic");
    run.wait().expect("wait for aic");

    // The program has the other end of the pipe, so this waits for its end.
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = output.read_to_end(&mut Vec::new());
        let _ = sender.send(());
    });
    receiver
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the program still runs");
}

#[test]
fn run_refuses_two_sanitizers_at_once() {
    let run = run_aic(&["run", "main.liy", "--asan", "--tsan"]);
    assert_eq!(run.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("cannot be used with"), "{stderr}");
}

#[test]
fn an_executable_needs_a_main_in_its_entry_file() {
    let folder = tempdir().expect("tempdir");
    let write = |name: &str, text: &str| {
        fs::write(folder.path().join(name), text).expect("write source");
    };
    write("tool.liy", "module tool;\npub fn main() -> Int { 3 }\n");
    // The `main` of an import ran in place of the missing one.
    write(
        "app.liy",
        "module app;\nimport tool;\npub fn go() -> Int { tool.main() }\n",
    );

    for args in [
        &["build", "app.liy", "-o", "app"][..],
        &["run", "app.liy"],
        &["run", "--profile", "app.liy"],
    ] {
        let output = run_aic_in_dir(folder.path(), args);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(1), "{args:?} stdout={stdout}");
        assert!(stdout.contains("error[E5039]"), "{args:?} stdout={stdout}");
        assert!(stdout.contains("app.liy:1:1"), "{args:?} stdout={stdout}");
        assert!(
            stdout.contains("--artifact lib"),
            "{args:?} stdout={stdout}"
        );
    }
    for args in [
        &["check", "app.liy"][..],
        &["build", "app.liy", "--artifact", "obj", "-o", "app.o"],
        &["build", "app.liy", "--artifact", "lib", "-o", "libapp.a"],
        &["build", "tool.liy", "-o", "tool"],
    ] {
        let output = run_aic_in_dir(folder.path(), args);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.code(), Some(0), "{args:?} stdout={stdout}");
    }

    let mut daemon = DaemonHarness::spawn(folder.path());
    let answer = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "build",
        "params": { "input": "app.liy", "output": "app" }
    }));
    assert_eq!(answer["result"]["has_errors"], true, "{answer:#}");
    let codes = &answer["result"]["diagnostics"];
    assert_eq!(codes[0]["code"], "E5039", "{answer:#}");
    daemon.shutdown();
}

/// A folder with the package `app` of `liyana init`, and with its program as `main.liy`.
fn folder_above_a_package() -> tempfile::TempDir {
    let folder = tempdir().expect("tempdir");
    let init = run_aic_in_dir(folder.path(), &["init", "app"]);
    assert_eq!(init.status.code(), Some(0), "{init:?}");
    let main = folder.path().join("app/src/main.liy");
    fs::copy(main, folder.path().join("main.liy")).expect("copy main.liy");
    folder
}

#[test]
fn a_build_stops_before_clang_when_its_output_is_a_folder() {
    let folder = folder_above_a_package();
    let folders = ["main", "main.o", "libmain.a", "main.wasm", "out"];
    for name in folders {
        fs::create_dir(folder.path().join(name)).expect("create folder");
    }
    // A build that gets to `clang` fails with another error.
    let no_clang = [("LIYANA_CLANG", "no-clang-here")];
    let wasm = ["--target", "wasm32"];

    for (input, options, output, example) in [
        ("app", &[][..], "app", "app/main"),
        ("main.liy", &[], "main", "main/main"),
        (
            "main.liy",
            &["--artifact", "obj"],
            "main.o",
            "main.o/main.o",
        ),
        (
            "main.liy",
            &["--artifact", "lib"],
            "libmain.a",
            "libmain.a/libmain.a",
        ),
        ("main.liy", &wasm, "main.wasm", "main.wasm/main.wasm"),
        ("app", &["-o", "out"], "out", "out/main"),
        ("app", &["-o", "."], ".", "./main"),
        // There is no folder `new`, and the name still is the one of a folder.
        ("app", &["-o", "new/"], "new/", "new/main"),
    ] {
        let args = [&["build", input], options].concat();
        let build = run_aic_in_dir_with_env(folder.path(), &args, &no_clang);
        let stderr = String::from_utf8_lossy(&build.stderr).replace('\\', "/");
        assert_eq!(build.status.code(), Some(1), "{args:?} {stderr}");
        for part in [
            format!("error[E5042]: the output `{output}` is the name of a folder"),
            format!("`-o {example}`"),
        ] {
            assert!(stderr.contains(&part), "{args:?} {stderr}");
        }
    }
    for name in folders {
        let mut files = fs::read_dir(folder.path().join(name)).expect("read folder");
        assert!(files.next().is_none(), "a file in {name}");
    }

    let mut daemon = DaemonHarness::spawn_with_env(folder.path(), &no_clang);
    let answer = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "build",
        "params": { "input": "app" }
    }));
    assert_eq!(answer["result"]["has_errors"], true, "{answer:#}");
    let found = &answer["result"]["diagnostics"];
    assert_eq!(found[0]["code"], "E5042", "{answer:#}");
    daemon.shutdown();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_build_still_writes_to_each_output_that_is_no_folder() {
    let folder = folder_above_a_package();
    let elsewhere = folder.path().join("elsewhere");
    fs::create_dir_all(elsewhere.join("out")).expect("create folders");
    // `ar` replaces a link, also one to a folder. The linker of macOS does it too.
    for link in ["program", "liblink.a"] {
        std::os::unix::fs::symlink("out", elsewhere.join(link)).expect("create link");
    }

    let library = ["build", "../app", "--artifact", "lib", "-o", "liblink.a"];
    let mut builds = vec![
        (&["build", "../app"][..], "app"),
        (&["build", "../app", "-o", "../app/main"], "../app/main"),
        (&library, "liblink.a"),
    ];
    if cfg!(target_os = "macos") {
        builds.push((&["build", "../app", "-o", "program"], "program"));
    }
    for (args, output) in builds {
        let build = run_aic_in_dir(&elsewhere, args);
        assert_eq!(build.status.code(), Some(0), "{args:?} {build:?}");
        let stdout = String::from_utf8_lossy(&build.stdout);
        assert_eq!(stdout, format!("built {output}\n"), "{args:?}");
        let written = fs::symlink_metadata(elsewhere.join(output)).expect("output");
        assert!(written.is_file(), "{args:?}");
    }
    let mut files = fs::read_dir(elsewhere.join("out")).expect("read folder");
    assert!(files.next().is_none(), "a file behind a link");
}

/// Two programs with `std.tls`. Only one of them can make a connection.
fn write_programs_with_and_without_tls(folder: &std::path::Path) {
    let connect = "import std.io;\nimport std.net;\nimport std.testing;\nimport std.tls;\n\
         pub fn connects() -> Bool effects { net } capabilities { net } {\n\
         \x20   match tls_connect_addr(\"127.0.0.1:1\", default_tls_config(), 100) {\n\
         \x20       Ok(_) => true,\n        Err(_) => false,\n    }\n}\n";
    let main = "fn main() -> Int effects { io, net } capabilities { io, net } {\n\
                \x20   println_str(if connects() { \"connected\" } else { \"refused\" });\n    0\n}\n\
                #[test]\nfn test_connects() -> () effects { net } capabilities { net } {\n\
                \x20   assert_eq(connects(), false);\n}\n";
    fs::write(folder.join("tls.liy"), format!("{connect}{main}")).expect("write tls.liy");
    let main = "fn main() -> Int effects { io, net } capabilities { io, net } {\n\
                \x20   let none: Option[TlsStream] = None();\n    match none {\n\
                \x20       Some(stream) => match tls_version(stream) {\n\
                \x20           Ok(_) => println_str(\"a version\"),\n\
                \x20           Err(_) => println_str(\"an error\"),\n        },\n\
                \x20       None => println_str(\"no stream\"),\n    };\n    0\n}\n";
    let without = connect.replace("pub fn", "fn") + main;
    fs::write(folder.join("plain.liy"), without).expect("write plain.liy");
}

/// The shared libraries that the system loads for a program.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn shared_libraries(program: &std::path::Path) -> String {
    let (tool, option) = match cfg!(target_os = "macos") {
        true => ("otool", "-L"),
        false => ("readelf", "-d"),
    };
    let output = Command::new(tool).arg(option).arg(program).output();
    let output = output.expect("list the libraries of a program");
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn only_a_program_that_makes_tls_connections_loads_openssl() {
    let folder = tempdir().expect("tempdir");
    write_programs_with_and_without_tls(folder.path());
    let libraries = |source: &str, envs: &[(&str, &str)]| {
        let program = folder.path().join("program");
        let args = ["build", source, "-o", "program"];
        let output = run_aic_in_dir_with_env(folder.path(), &args, envs);
        assert_eq!(output.status.code(), Some(0), "{source}: {output:?}");
        let run = Command::new(&program).output().expect("run program");
        let text = String::from_utf8_lossy(&run.stdout).into_owned();
        (text, shared_libraries(&program))
    };
    let empty = folder.path().to_str().expect("folder");
    let no_openssl = [("PKG_CONFIG_LIBDIR", empty), ("PKG_CONFIG_PATH", "")];
    for envs in [&[][..], &no_openssl] {
        let (text, libraries) = libraries("plain.liy", envs);
        assert_eq!(text, "no stream\n");
        assert!(!libraries.contains("libssl"), "{libraries}");
        assert!(!libraries.contains("libcrypto"), "{libraries}");
    }
    let mut probe = Command::new("pkg-config");
    let found = probe.args(["--exists", "openssl"]).status();
    if found.is_ok_and(|status| status.success()) {
        let (text, libraries) = libraries("tls.liy", &[]);
        assert_eq!(text, "refused\n");
        assert!(libraries.contains("libssl"), "{libraries}");
        assert!(libraries.contains("libcrypto"), "{libraries}");
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_program_with_tls_does_not_build_without_openssl() {
    let folder = tempdir().expect("tempdir");
    write_programs_with_and_without_tls(folder.path());
    let empty = folder.path().to_str().expect("folder");
    let no_package = [("PKG_CONFIG_LIBDIR", empty), ("PKG_CONFIG_PATH", "")];
    let aic = |args: &[&str], envs: &[(&str, &str)]| {
        let output = run_aic_in_dir_with_env(folder.path(), args, envs);
        // `liyana test` has the error in its report, the others write it to stderr.
        let text = [output.stdout, output.stderr].concat();
        let text = String::from_utf8_lossy(&text).into_owned();
        (output.status.code(), text)
    };

    for args in [
        &["build", "tls.liy", "-o", "tls"][..],
        &["build", "tls.liy", "--artifact", "lib", "-o", "libtls.a"],
        &["run", "tls.liy"],
        &["run", "--profile", "tls.liy"],
        &["test", "tls.liy"],
    ] {
        let (code, text) = aic(args, &no_package);
        assert_eq!(code, Some(1), "{args:?} {text}");
        for part in [
            "error[E5040]: the program uses `tls_connect_addr`, which needs OpenSSL",
            "`pkg-config` finds no package `openssl`",
            "libssl-dev",
        ] {
            assert!(text.contains(part), "{args:?} {text}");
        }
    }
    assert!(!folder.path().join("tls").exists());
    // These need no runtime with TLS.
    for args in [
        &["check", "tls.liy"][..],
        &["build", "tls.liy", "--artifact", "obj", "-o", "tls.o"],
        &["build", "plain.liy", "--artifact", "obj", "-o", "plain.o"],
    ] {
        let (code, text) = aic(args, &no_package);
        assert_eq!(code, Some(0), "{args:?} {text}");
    }

    let mut daemon = DaemonHarness::spawn_with_env(folder.path(), &no_package);
    let answer = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "build",
        "params": { "input": "tls.liy", "output": "tls" }
    }));
    assert_eq!(answer["result"]["has_errors"], true, "{answer:#}");
    let found = &answer["result"]["diagnostics"];
    assert_eq!(found[0]["code"], "E5040", "{answer:#}");
    daemon.shutdown();

    // Without `pkg-config` too. The compiler gets the place of `clang`.
    let path = std::env::var_os("PATH").expect("PATH");
    let mut folders = std::env::split_paths(&path).map(|folder| folder.join("clang"));
    let clang = folders.find(|clang| clang.is_file()).expect("clang");
    let clang = clang.to_str().expect("path of clang");
    let (code, text) = aic(
        &["build", "tls.liy"],
        &[("PATH", empty), ("LIYANA_CLANG", clang)],
    );
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("`pkg-config` is not in `PATH`"), "{text}");
}

/// A library starts at the functions that C code can call.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_library_needs_openssl_only_for_an_exported_function_that_uses_it() {
    let folder = tempdir().expect("tempdir");
    let library = "module m;\nimport std.net;\nimport std.tls;\n\
                   pub fn twice(x: Int) -> Int { x * 2 }\n";
    fs::write(folder.path().join("m.liy"), library).expect("write m.liy");
    let empty = folder.path().to_str().expect("folder");
    let args = ["build", "m.liy", "--artifact", "lib", "-o", "libm.a"];
    let no_openssl = [("PKG_CONFIG_LIBDIR", empty), ("PKG_CONFIG_PATH", "")];
    let output = run_aic_in_dir_with_env(folder.path(), &args, &no_openssl);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}

#[test]
fn workspace_check_and_build_execute_in_deterministic_order() {
    let workspace = tempdir().expect("workspace");
    write_workspace_demo(workspace.path());

    let check = run_aic(&["check", workspace.path().to_str().expect("workspace path")]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "check stdout={}\nstderr={}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );

    let build = run_aic(&["build", workspace.path().to_str().expect("workspace path")]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "build stdout={}\nstderr={}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let stdout = String::from_utf8_lossy(&build.stdout);
    let util_pos = stdout
        .find("target/workspace/util_pkg/libmain.a")
        .expect("util build line");
    let app_pos = stdout
        .find("target/workspace/app_pkg/libmain.a")
        .expect("app build line");
    assert!(
        util_pos < app_pos,
        "workspace build order must be deterministic"
    );

    let root = fs::canonicalize(workspace.path()).expect("canonical workspace root");
    assert!(root.join("target/workspace/util_pkg/libmain.a").exists());
    assert!(root.join("target/workspace/app_pkg/libmain.a").exists());
}

#[test]
fn workspace_lockfile_is_shared_and_offline_check_works() {
    let workspace = tempdir().expect("workspace");
    write_workspace_demo(workspace.path());

    let lock = run_aic(&["lock", workspace.path().to_str().expect("workspace path")]);
    assert_eq!(
        lock.status.code(),
        Some(0),
        "lock stdout={}\nstderr={}",
        String::from_utf8_lossy(&lock.stdout),
        String::from_utf8_lossy(&lock.stderr)
    );

    assert!(workspace.path().join("liyana.lock").exists());
    assert!(!workspace.path().join("packages/app/liyana.lock").exists());

    let offline = run_aic(&[
        "check",
        workspace.path().to_str().expect("workspace path"),
        "--offline",
    ]);
    assert_eq!(
        offline.status.code(),
        Some(0),
        "offline stdout={}\nstderr={}",
        String::from_utf8_lossy(&offline.stdout),
        String::from_utf8_lossy(&offline.stderr)
    );
}

#[test]
fn workspace_cycle_is_reported_as_diagnostic() {
    let workspace = tempdir().expect("workspace");
    fs::create_dir_all(workspace.path().join("packages/a/src")).expect("mkdir a");
    fs::create_dir_all(workspace.path().join("packages/b/src")).expect("mkdir b");
    fs::write(
        workspace.path().join("liyana.workspace.toml"),
        "[workspace]\nmembers = [\"packages/a\", \"packages/b\"]\n",
    )
    .expect("write workspace manifest");
    fs::write(
        workspace.path().join("packages/a/liyana.toml"),
        concat!(
            "[package]\n",
            "name = \"a_pkg\"\n",
            "version = \"0.1.0\"\n",
            "main = \"src/main.liy\"\n\n",
            "[dependencies]\n",
            "b_pkg = { path = \"../b\" }\n",
        ),
    )
    .expect("write a manifest");
    fs::write(
        workspace.path().join("packages/a/src/main.liy"),
        "module a_pkg.main;\nfn main() -> Int { 0 }\n",
    )
    .expect("write a source");
    fs::write(
        workspace.path().join("packages/b/liyana.toml"),
        concat!(
            "[package]\n",
            "name = \"b_pkg\"\n",
            "version = \"0.1.0\"\n",
            "main = \"src/main.liy\"\n\n",
            "[dependencies]\n",
            "a_pkg = { path = \"../a\" }\n",
        ),
    )
    .expect("write b manifest");
    fs::write(
        workspace.path().join("packages/b/src/main.liy"),
        "module b_pkg.main;\nfn main() -> Int { 0 }\n",
    )
    .expect("write b source");

    let check = run_aic(&[
        "check",
        workspace.path().to_str().expect("workspace path"),
        "--json",
    ]);
    assert_eq!(check.status.code(), Some(1));
    let diagnostics: serde_json::Value = serde_json::from_slice(&check.stdout).expect("json diags");
    assert!(diagnostics.is_array());
    assert_eq!(diagnostics[0]["code"], "E2126");
}

#[test]
fn workspace_build_is_incremental_for_unchanged_members() {
    let workspace = tempdir().expect("workspace");
    write_workspace_demo(workspace.path());

    let first = run_aic(&["build", workspace.path().to_str().expect("workspace path")]);
    assert_eq!(first.status.code(), Some(0));

    let second = run_aic(&["build", workspace.path().to_str().expect("workspace path")]);
    assert_eq!(second.status.code(), Some(0));
    let second_stdout = String::from_utf8_lossy(&second.stdout);
    assert!(second_stdout.contains("up-to-date"));

    fs::write(
        workspace.path().join("packages/util/src/main.liy"),
        "module util_pkg.main;\npub fn value() -> Int { 7 }\n",
    )
    .expect("rewrite util source");

    let third = run_aic(&["build", workspace.path().to_str().expect("workspace path")]);
    assert_eq!(third.status.code(), Some(0));
    let third_stdout = String::from_utf8_lossy(&third.stdout);
    assert!(third_stdout.contains("target/workspace/util_pkg/libmain.a"));
    assert!(third_stdout.contains("target/workspace/app_pkg/libmain.a"));
    assert!(
        third_stdout.matches("built ").count() >= 2,
        "expected rebuild of changed package and dependents; stdout={third_stdout}"
    );
}

/// A library of the last build is only good for the same checks of memory and threads, and
/// when nobody has changed the file.
#[test]
fn workspace_build_does_not_keep_another_library() {
    let workspace = tempdir().expect("workspace");
    write_workspace_demo(workspace.path());
    let folder = workspace.path().to_str().expect("workspace path");
    let count_of = |word: &str, envs: &[(&str, &str)]| {
        let build = run_aic_with_env(&["build", folder], envs);
        assert_eq!(build.status.code(), Some(0), "{build:?}");
        String::from_utf8_lossy(&build.stdout).matches(word).count()
    };
    let members = count_of("built ", &[]);
    assert!(members >= 2);
    assert_eq!(count_of("up-to-date ", &[]), members);

    let with_check = [("LIYANA_CHECK_LEAKS", "1")];
    assert_eq!(count_of("built ", &with_check), members);
    assert_eq!(count_of("up-to-date ", &with_check), members);
    assert_eq!(count_of("built ", &[]), members);

    let library = workspace.path().join("target/workspace/util_pkg/libmain.a");
    fs::write(&library, "broken").expect("break the library");
    assert_eq!(count_of("built ", &[]), 1);
    let repaired = fs::read(&library).expect("read the library");
    assert!(repaired.starts_with(b"!<arch>"));
}

/// The manifest names the C code, and no `.aic` file changes with it.
#[test]
fn daemon_builds_again_when_the_c_code_of_a_program_changes() {
    let folder = tempdir().expect("tempdir");
    let write = |name: &str, text: &str| fs::write(folder.path().join(name), text).expect(name);
    write(
        "liyana.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"app.liy\"\n\n[native]\nobjects = [\"level.c\"]\n",
    );
    write(
        "app.liy",
        "extern \"C\" fn level() -> Int effects { };\nfn main() -> Int { unsafe { level() } }\n",
    );
    let mut daemon = DaemonHarness::spawn(folder.path());
    for (id, level, is_hit) in [(1, 3, false), (2, 3, true), (3, 4, false)] {
        write(
            "level.c",
            &format!("long level(void) {{ return {level}; }}\n"),
        );
        let answer = daemon.request(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "build",
            "params": { "input": "app.liy", "output": "app" }
        }));
        assert_eq!(answer["result"]["has_errors"], false, "{answer:#}");
        assert_eq!(answer["result"]["cache_hit"], is_hit, "{answer:#}");
        let run = Command::new(folder.path().join("app")).output();
        assert_eq!(run.expect("run the program").status.code(), Some(level));
    }
    daemon.shutdown();
}

#[test]
fn daemon_skips_caches_for_explicit_sources_outside_package_checksums() {
    let folder = tempdir().unwrap();
    let app = folder.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::create_dir_all(app.join("target")).unwrap();
    fs::write(
        app.join("liyana.toml"),
        "[package]\nname = \"app\"\nmain = \"../entry.liy\"\n",
    )
    .unwrap();
    let mut daemon = DaemonHarness::spawn(&app);
    let mut id = 0;
    for (file, input) in [
        ("src/.hidden.liy", "src/.hidden.liy"),
        ("target/entry.liy", "target/entry.liy"),
        ("src/program.other", "src/program.other"),
        ("../entry.liy", "."),
    ] {
        for (body, success) in [("14", true), ("missing", false), ("15", true)] {
            fs::write(app.join(file), format!("fn main() -> Int {{ {body} }}\n")).unwrap();
            id += 1;
            let answer = daemon.request(&json!({
                "jsonrpc": "2.0", "id": id, "method": "check", "params": {"input": input}
            }));
            let result = &answer["result"];
            let fresh = run_aic_in_dir(&app, &["check", input, "--json"]);
            let diagnostics: Value = serde_json::from_slice(&fresh.stdout).unwrap();
            assert_eq!(fresh.status.success(), success, "{fresh:?}");
            assert_eq!(result["ok"], success, "{answer:#}");
            assert_eq!(result["diagnostics"], diagnostics, "{answer:#}");
            assert_eq!(result["cache_hit"], false, "{answer:#}");
        }
        fs::remove_file(app.join(file)).unwrap();
    }
    let input = "src/.hidden.liy";
    for (body, code) in [("14", Some(14)), ("15", Some(15)), ("missing", None)] {
        fs::write(app.join(input), format!("fn main() -> Int {{ {body} }}\n")).unwrap();
        id += 1;
        let answer = daemon.request(&json!({
            "jsonrpc": "2.0", "id": id, "method": "build",
            "params": {"input": input, "output": "compiled"}
        }));
        let result = &answer["result"];
        assert_eq!(result["cache_hit"], false, "{answer:#}");
        assert_eq!(result["ok"], code.is_some(), "{answer:#}");
        if let Some(code) = code {
            let status = Command::new(app.join("compiled")).status().unwrap();
            assert_eq!(status.code(), Some(code));
        } else {
            assert!(result["output_sha256"].is_null());
        }
    }
    daemon.shutdown();
}

#[cfg(unix)]
#[test]
fn daemon_rechecks_a_link_when_the_new_file_has_the_same_text() {
    let folder = tempdir().unwrap();
    let app = folder.path().join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("liyana.toml"),
        "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n",
    )
    .unwrap();
    fs::write(
        app.join("src/main.liy"),
        "module app.main;\nimport app.lib;\nfn main() -> Int { lib.value() }\n",
    )
    .unwrap();
    let link = app.join("src/linked.liy");
    let mut daemon = DaemonHarness::spawn(&app);
    for (id, name) in ["one.liy", "two.liy"].iter().enumerate() {
        let source = folder.path().join(name);
        fs::write(
            &source,
            "module app.lib;\npub fn value() -> Int { missing }\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(source, &link).unwrap();
        let answer = daemon.request(&json!({
            "jsonrpc": "2.0", "id": id + 1, "method": "check", "params": {"input": "."}
        }));
        let fresh = run_aic_in_dir(&app, &["check", ".", "--json"]);
        let diagnostics: Value = serde_json::from_slice(&fresh.stdout).unwrap();
        assert!(!fresh.status.success());
        assert!(diagnostics.to_string().contains(name));
        assert_eq!(answer["result"]["diagnostics"], diagnostics, "{answer:#}");
        assert_eq!(answer["result"]["cache_hit"], false, "{answer:#}");
        fs::remove_file(&link).unwrap();
    }
    daemon.shutdown();
}

/// A project, a dependency and a private standard library in three separate directories.
struct StdDaemon {
    dir: tempfile::TempDir,
    daemon: DaemonHarness,
    id: u32,
}

impl StdDaemon {
    fn new() -> Self {
        let dir = tempdir().expect("test project");
        write_incremental_daemon_demo(dir.path());
        let app = dir.path().join("app");
        fs::write(
            app.join("src/main.liy"),
            "module inc_app.main;\nimport std.math;\nimport inc_dep.main;\nfn main() -> Int { math.abs(-3) + inc_dep.main.base() }\n",
        )
        .expect("write main");
        let lock = run_aic_in_dir(&app, &["lock"]);
        assert!(lock.status.success(), "{lock:?}");
        let root = dir.path().join("std");
        copy_dir_recursive(&repo_root().join("std"), &root);
        let daemon =
            DaemonHarness::spawn_with_env(&app, &[("LIYANA_STD_ROOT", root.to_str().unwrap())]);
        Self { dir, daemon, id: 0 }
    }

    fn request(&mut self, method: &str, offline: bool) -> Value {
        self.id += 1;
        let reply = self.daemon.request(&json!({
            "jsonrpc": "2.0", "id": self.id, "method": method,
            "params": {"input": "src/main.liy", "output": "warm", "offline": offline}
        }));
        assert!(reply.get("error").is_none(), "{reply:#}");
        reply["result"].clone()
    }

    fn fresh(&self, method: &str, offline: bool) -> std::process::Output {
        let root = self.dir.path().join("std");
        let mut args = vec![method, "src/main.liy"];
        if method == "check" {
            args.push("--json");
        } else {
            args.extend(["-o", "cold"]);
        }
        if offline {
            args.push("--offline");
        }
        run_aic_in_dir_with_env(
            &self.dir.path().join("app"),
            &args,
            &[("LIYANA_STD_ROOT", root.to_str().unwrap())],
        )
    }

    /// Check the full diagnostic, including the library version, file name and byte spans.
    fn compare(&mut self, hit: bool, offline: bool) -> Value {
        let warm = self.request("check", offline);
        let cold = self.fresh("check", offline);
        let expected: Value = serde_json::from_slice(&cold.stdout).expect("diagnostics");
        assert_eq!(
            warm["ok"],
            cold.status.success(),
            "{warm:#} vs {expected:#}"
        );
        assert_eq!(warm["diagnostics"], expected, "{warm:#}");
        assert_eq!(warm["cache_hit"], hit, "{warm:#}");
        warm
    }

    fn build(&mut self, expected: Option<i32>, hit: bool) -> Value {
        // Ask for the build first so that a check cannot hide a stale build.
        let warm = self.request("build", true);
        let cold = self.fresh("build", true);
        assert_eq!(cold.status.success(), expected.is_some(), "{cold:?}");
        assert_eq!(warm["ok"], cold.status.success(), "{warm:#}");
        assert_eq!(warm["cache_hit"], hit, "{warm:#}");
        let check = self.fresh("check", true);
        let diagnostics: Value = serde_json::from_slice(&check.stdout).expect("check");
        assert_eq!(warm["diagnostics"], diagnostics, "{warm:#}");
        if let Some(code) = expected {
            for program in ["cold", "warm"] {
                let run = Command::new(self.dir.path().join("app").join(program))
                    .output()
                    .expect("run the built program");
                assert_eq!(run.status.code(), Some(code), "{program} {warm:#}");
            }
            assert!(warm["output_sha256"].is_string());
        } else {
            assert!(warm["output_sha256"].is_null(), "{warm:#}");
        }
        warm
    }
}

#[test]
fn daemon_rechecks_an_external_std_after_a_syntax_error_and_recovery() {
    let mut test = StdDaemon::new();
    let math = test.dir.path().join("std/math.liy");
    let original = fs::read_to_string(&math).unwrap();
    let first = test.compare(false, false);
    assert_eq!(first["diagnostics"], json!([]));
    test.compare(true, false);
    fs::write(&math, format!("{original}\nfn unfinished(")).unwrap();
    let failed = test.compare(false, false);
    let codes: Vec<_> = failed["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| &d["code"])
        .collect();
    for code in ["E1022", "E2127"] {
        assert!(codes.iter().any(|found| **found == code), "{failed:#}");
    }
    assert_ne!(failed["fingerprint"], first["fingerprint"]);
    test.compare(true, false);
    test.compare(false, true);
    // A change to another module changes the version in E2127.
    fs::write(test.dir.path().join("std/extra.liy"), "module std.extra;\n").unwrap();
    let changed = test.compare(false, true);
    assert_ne!(changed["diagnostics"], failed["diagnostics"]);
    fs::remove_file(test.dir.path().join("std/extra.liy")).unwrap();
    fs::write(&math, original).unwrap();
    assert_eq!(
        test.compare(false, false)["fingerprint"],
        first["fingerprint"]
    );
    test.compare(true, false);
    test.daemon.shutdown();
}

#[test]
fn daemon_rebuilds_after_same_length_std_edits_fallback_and_restoration() {
    let mut test = StdDaemon::new();
    let math = test.dir.path().join("std/math.liy");
    let write = |n| {
        fs::write(
            &math,
            format!("module std.math;\nfn abs(x: Int) -> Int {{ x + {n} }}\n"),
        )
        .unwrap()
    };
    let first = test.build(Some(43), false);
    test.build(Some(43), true);
    write(8);
    let edited = test.build(Some(45), false);
    assert_ne!(first["output_sha256"], edited["output_sha256"]);
    write(9);
    test.build(Some(46), false);
    test.build(Some(46), true);
    fs::write(&math, "module std.math;\nfn unfinished(").unwrap();
    test.build(None, false);
    fs::remove_file(&math).unwrap();
    test.build(Some(43), false);
    write(8);
    test.build(Some(45), false);
    fs::write(
        test.dir.path().join("dep/src/main.liy"),
        "module inc_dep.main;\npub fn base() -> Int { 41 }\n",
    )
    .unwrap();
    // An offline build uses the locked copy until the new dependency is locked.
    test.build(Some(45), false);
    assert_eq!(test.compare(false, false)["ok"], false);
    let lock = run_aic_in_dir(&test.dir.path().join("app"), &["lock"]);
    assert!(lock.status.success(), "{lock:?}");
    test.build(Some(46), false);
    test.build(Some(46), true);
    test.daemon.shutdown();
}

#[test]
fn daemon_detects_new_and_removed_nested_std_modules() {
    let mut test = StdDaemon::new();
    let app = test.dir.path().join("app/src/main.liy");
    fs::write(
        app,
        "module inc_app.main;\nimport std.extra.value;\nfn main() -> Int { value.read() }\n",
    )
    .unwrap();
    let missing = test.compare(false, false);
    assert_eq!(missing["ok"], false);
    test.compare(true, false);
    let extra = test.dir.path().join("std/extra");
    fs::create_dir(&extra).unwrap();
    let file = extra.join("value.liy");
    fs::write(&file, "module std.extra.value;\nfn read() -> Int { 1 }\n").unwrap();
    assert_eq!(test.compare(false, false)["ok"], true);
    test.compare(true, false);
    fs::remove_file(&file).unwrap();
    assert_eq!(
        test.compare(false, false)["diagnostics"],
        missing["diagnostics"]
    );
    test.daemon.shutdown();
}

#[cfg(unix)]
#[test]
fn daemon_checks_the_selected_std_identity_and_trust_boundary() {
    use std::os::unix::fs::symlink;
    let mut test = StdDaemon::new();
    let root = test.dir.path().join("std");
    let other = test.dir.path().join("another");
    let original = test.compare(false, false);
    fs::rename(&root, &other).unwrap();
    symlink(&other, &root).unwrap();
    let linked = test.compare(false, false);
    assert_ne!(linked["fingerprint"], original["fingerprint"]);
    test.compare(true, false);
    let file = root.join("math.liy");
    let outside = test.dir.path().join("outside.liy");
    fs::rename(&file, &outside).unwrap();
    symlink(&outside, &file).unwrap();
    let untrusted = test.compare(false, false);
    assert!(untrusted["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["code"] == "E1314"));
    assert_eq!(untrusted["fingerprint"], "");
    test.compare(false, false);
    fs::remove_file(&file).unwrap();
    fs::rename(&outside, &file).unwrap();
    // Only the original, validated result may be reused.
    assert_eq!(test.compare(true, false)["ok"], true);
    test.daemon.shutdown();
}

#[test]
fn daemon_cache_invalidation_tracks_dependency_content_hashes() {
    let demo = tempdir().expect("demo");
    write_incremental_daemon_demo(demo.path());
    let app_entry = demo.path().join("app/src/main.liy");
    let dep_source = demo.path().join("dep/src/main.liy");
    let app_entry_str = app_entry.to_string_lossy().to_string();

    let mut daemon = DaemonHarness::spawn(&repo_root());
    let first = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "check",
        "params": { "input": app_entry_str }
    }));
    assert!(first.get("error").is_none(), "first={first:#}");
    assert_eq!(first["result"]["cache_hit"], false);
    assert_eq!(first["result"]["has_errors"], false);
    assert_eq!(first["result"]["diagnostics"], json!([]));
    let fingerprint_a = first["result"]["fingerprint"]
        .as_str()
        .expect("fingerprint a")
        .to_string();

    let second = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "check",
        "params": { "input": app_entry.to_string_lossy() }
    }));
    assert!(second.get("error").is_none(), "second={second:#}");
    assert_eq!(second["result"]["cache_hit"], true);
    assert_eq!(second["result"]["fingerprint"], fingerprint_a);

    fs::write(
        dep_source,
        "module inc_dep.main;\npub fn base() -> Int { 41 }\n",
    )
    .expect("rewrite dep source");

    let third = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "check",
        "params": { "input": app_entry.to_string_lossy() }
    }));
    assert!(third.get("error").is_none(), "third={third:#}");
    assert_eq!(third["result"]["cache_hit"], false);
    assert_eq!(third["result"]["has_errors"], false);
    assert_ne!(
        third["result"]["fingerprint"]
            .as_str()
            .expect("fingerprint b"),
        fingerprint_a
    );

    let stats = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "stats",
        "params": {}
    }));
    assert!(stats.get("error").is_none(), "stats={stats:#}");
    assert!(stats["result"]["frontend_cache_hits"].as_u64().unwrap_or(0) >= 1);
    assert!(
        stats["result"]["frontend_cache_misses"]
            .as_u64()
            .unwrap_or(0)
            >= 2
    );
    daemon.shutdown();
}

#[test]
fn daemon_warm_and_cold_builds_are_deterministic() {
    let demo = tempdir().expect("demo");
    write_incremental_daemon_demo(demo.path());
    let app_entry = demo.path().join("app/src/main.liy");
    let out_a = demo.path().join("app_bin_a");

    let mut daemon = DaemonHarness::spawn(&repo_root());
    let check = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "check",
        "params": { "input": app_entry.to_string_lossy() }
    }));
    assert!(check.get("error").is_none(), "check={check:#}");
    assert_eq!(check["result"]["cache_hit"], false);
    assert_eq!(check["result"]["has_errors"], false);

    let cold_build = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "build",
        "params": {
            "input": app_entry.to_string_lossy(),
            "output": out_a.to_string_lossy(),
            "artifact": "exe"
        }
    }));
    assert!(cold_build.get("error").is_none(), "cold={cold_build:#}");
    assert_eq!(cold_build["result"]["cache_hit"], false);
    assert_eq!(cold_build["result"]["frontend_cache_hit"], true);
    assert_eq!(cold_build["result"]["has_errors"], false);
    let cold_hash = cold_build["result"]["output_sha256"]
        .as_str()
        .expect("cold hash")
        .to_string();
    let cold_ms = cold_build["result"]["duration_ms"].as_u64().unwrap_or(0);

    let warm_build = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "build",
        "params": {
            "input": app_entry.to_string_lossy(),
            "output": out_a.to_string_lossy(),
            "artifact": "exe"
        }
    }));
    assert!(warm_build.get("error").is_none(), "warm={warm_build:#}");
    assert_eq!(warm_build["result"]["cache_hit"], true);
    assert_eq!(warm_build["result"]["output_sha256"], cold_hash);
    let warm_ms = warm_build["result"]["duration_ms"].as_u64().unwrap_or(0);
    assert!(
        warm_ms <= cold_ms.saturating_add(5),
        "expected warm build to be no slower than cold: warm={warm_ms} cold={cold_ms}"
    );

    fs::write(&out_a, "broken").expect("break the program");
    let repaired = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 13,
        "method": "build",
        "params": {
            "input": app_entry.to_string_lossy(),
            "output": out_a.to_string_lossy(),
            "artifact": "exe"
        }
    }));
    assert_eq!(repaired["result"]["cache_hit"], false, "{repaired:#}");
    assert_eq!(repaired["result"]["output_sha256"], cold_hash);
    daemon.shutdown();

    let mut second_daemon = DaemonHarness::spawn(&repo_root());
    let cold_again = second_daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 14,
        "method": "build",
        "params": {
            "input": app_entry.to_string_lossy(),
            "output": out_a.to_string_lossy(),
            "artifact": "exe"
        }
    }));
    assert!(
        cold_again.get("error").is_none(),
        "cold_again={cold_again:#}"
    );
    assert_eq!(cold_again["result"]["cache_hit"], false);
    assert_eq!(cold_again["result"]["output_sha256"], cold_hash);
    second_daemon.shutdown();
}

#[test]
fn daemon_session_methods_round_trip_locking_and_conflict_reports() {
    let project = tempdir().expect("tempdir");
    write_session_fixture(project.path());
    let project_path = project.path().to_string_lossy().to_string();

    let mut daemon = DaemonHarness::spawn(&repo_root());
    let created = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 20,
        "method": "session.create",
        "params": {
            "project": project_path,
            "label": "alpha",
            "now_ms": 100
        }
    }));
    assert!(created.get("error").is_none(), "created={created:#}");
    assert_eq!(created["result"]["session"]["id"], "sess-0001");

    let acquired = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 21,
        "method": "session.lock.acquire",
        "params": {
            "project": project.path().to_string_lossy(),
            "session_id": "sess-0001",
            "target": ["function", "handle_result"],
            "operation_id": "op-alpha",
            "lease_ms": 20,
            "now_ms": 1000
        }
    }));
    assert!(acquired.get("error").is_none(), "acquired={acquired:#}");
    assert_eq!(acquired["result"]["ok"], true);
    assert_eq!(acquired["result"]["lock"]["session_id"], "sess-0001");

    let listed = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 22,
        "method": "session.list",
        "params": {
            "project": project.path().to_string_lossy(),
            "now_ms": 1001
        }
    }));
    assert!(listed.get("error").is_none(), "listed={listed:#}");
    assert_eq!(
        listed["result"]["sessions"]
            .as_array()
            .expect("sessions")
            .len(),
        1
    );
    assert_eq!(
        listed["result"]["locks"].as_array().expect("locks").len(),
        1
    );

    let plan = project.path().join("daemon_conflict_plan.json");
    fs::write(
        project.path().join("daemon_conflict_patch.json"),
        serde_json::to_string_pretty(&json!({
            "operations": [
                {
                    "kind": "modify_match_arm",
                    "target_file": "src/main.liy",
                    "target_function": "handle_result",
                    "match_index": 0,
                    "arm_pattern": "Err(e)",
                    "new_body": "0"
                }
            ]
        }))
        .expect("encode daemon conflict patch"),
    )
    .expect("write daemon conflict patch");
    fs::write(
        &plan,
        serde_json::to_string_pretty(&json!({
            "operations": [
                {
                    "session_id": "sess-missing",
                    "operation_id": "op-daemon",
                    "patch": "daemon_conflict_patch.json"
                }
            ]
        }))
        .expect("encode daemon conflict plan"),
    )
    .expect("write daemon conflict plan");

    let conflicts = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 23,
        "method": "session.conflicts",
        "params": {
            "project": project.path().to_string_lossy(),
            "plan": plan.to_string_lossy()
        }
    }));
    assert!(conflicts.get("error").is_none(), "conflicts={conflicts:#}");
    assert_eq!(conflicts["result"]["ok"], false);
    assert!(conflicts["result"]["conflicts"]
        .as_array()
        .expect("daemon conflicts")
        .iter()
        .any(|entry| entry["kind"] == "unknown_session"));

    daemon.shutdown();
}

#[test]
fn daemon_error_taxonomy_is_machine_readable_and_stable() {
    let demo = tempdir().expect("demo");
    write_incremental_daemon_demo(demo.path());
    let project = tempdir().expect("session project");
    write_session_fixture(project.path());

    let app_entry = demo.path().join("app/src/main.liy");
    let missing_input = demo.path().join("app/src/does_not_exist.liy");

    let mut daemon = DaemonHarness::spawn(&repo_root());

    let unknown_method = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 30,
        "method": "unknown.method",
        "params": {}
    }));
    assert_eq!(unknown_method["error"]["code"], -32601);
    assert_eq!(unknown_method["error"]["data"]["kind"], "method_not_found");
    assert_eq!(unknown_method["error"]["data"]["retryable"], false);
    assert_eq!(unknown_method["error"]["data"]["param"], Value::Null);

    let malformed_params = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 31,
        "method": "check",
        "params": {}
    }));
    assert_eq!(malformed_params["error"]["code"], -32602);
    assert_eq!(malformed_params["error"]["data"]["kind"], "invalid_param");
    assert_eq!(malformed_params["error"]["data"]["param"], "input");
    assert_eq!(malformed_params["error"]["data"]["retryable"], false);

    let missing_file = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 32,
        "method": "check",
        "params": {
            "input": missing_input.to_string_lossy(),
            "offline": false
        }
    }));
    assert_eq!(missing_file["error"]["code"], -32602);
    assert_eq!(missing_file["error"]["data"]["kind"], "file_not_found");
    assert_eq!(missing_file["error"]["data"]["retryable"], false);

    let session_failure = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 33,
        "method": "session.lock.acquire",
        "params": {
            "project": project.path().to_string_lossy(),
            "session_id": "sess-9999",
            "target": ["function", "handle_result"],
            "lease_ms": 1000,
            "now_ms": 100
        }
    }));
    assert_eq!(session_failure["error"]["code"], -32602);
    assert_eq!(
        session_failure["error"]["data"]["kind"],
        "session_lock_conflict"
    );
    assert_eq!(session_failure["error"]["data"]["retryable"], true);

    let check_ok = daemon.request(&json!({
        "jsonrpc": "2.0",
        "id": 34,
        "method": "check",
        "params": {
            "input": app_entry.to_string_lossy()
        }
    }));
    assert!(check_ok.get("error").is_none(), "check_ok={check_ok:#}");

    daemon.shutdown();
}

#[test]
fn pkg_trust_policy_enforces_signatures_and_emits_audit_records() {
    let registry = tempdir().expect("registry");
    let package = tempdir().expect("package");
    let consumer_ok = tempdir().expect("consumer ok");
    let consumer_bad = tempdir().expect("consumer bad");

    write_pkg_project(
        package.path(),
        "signed_pkg",
        "1.0.0",
        "signed_pkg",
        "fn value() -> Int { 7 }",
    );

    let publish = run_aic_with_env(
        &[
            "pkg",
            "publish",
            package.path().to_str().expect("package"),
            "--registry",
            registry.path().to_str().expect("registry"),
        ],
        &[
            ("LIYANA_PKG_SIGNING_KEY", "pkg-secret"),
            ("LIYANA_PKG_SIGNING_KEY_ID", "corp"),
        ],
    );
    assert_eq!(
        publish.status.code(),
        Some(0),
        "publish stdout={}\nstderr={}",
        String::from_utf8_lossy(&publish.stdout),
        String::from_utf8_lossy(&publish.stderr)
    );

    for consumer in [consumer_ok.path(), consumer_bad.path()] {
        write_consumer_project(consumer);
        fs::write(
            consumer.join("liyana.registry.json"),
            format!(
                concat!(
                    "{{\n",
                    "  \"default\": \"local\",\n",
                    "  \"registries\": {{\n",
                    "    \"local\": {{\n",
                    "      \"path\": \"{}\",\n",
                    "      \"trust\": {{\n",
                    "        \"default\": \"allow\",\n",
                    "        \"require_signed\": true,\n",
                    "        \"trusted_keys\": {{ \"corp\": \"LIYANA_TRUSTED_CORP_KEY\" }}\n",
                    "      }}\n",
                    "    }}\n",
                    "  }}\n",
                    "}}\n"
                ),
                registry.path().display()
            ),
        )
        .expect("registry config");
    }

    let install_ok = run_aic_with_env(
        &[
            "pkg",
            "install",
            "signed_pkg@^1.0.0",
            "--path",
            consumer_ok.path().to_str().expect("consumer ok"),
            "--json",
        ],
        &[("LIYANA_TRUSTED_CORP_KEY", "pkg-secret")],
    );
    assert_eq!(
        install_ok.status.code(),
        Some(0),
        "install ok stdout={}\nstderr={}",
        String::from_utf8_lossy(&install_ok.stdout),
        String::from_utf8_lossy(&install_ok.stderr)
    );
    let ok_json: serde_json::Value = serde_json::from_slice(&install_ok.stdout).expect("ok json");
    assert_eq!(ok_json["installed"][0]["package"], "signed_pkg");
    assert_eq!(ok_json["audit"][0]["decision"], "allow");
    assert_eq!(ok_json["audit"][0]["signature_verified"], true);

    let install_bad = run_aic_with_env(
        &[
            "pkg",
            "install",
            "signed_pkg@^1.0.0",
            "--path",
            consumer_bad.path().to_str().expect("consumer bad"),
            "--json",
        ],
        &[("LIYANA_TRUSTED_CORP_KEY", "wrong-secret")],
    );
    assert_eq!(install_bad.status.code(), Some(1));
    let diags: serde_json::Value = serde_json::from_slice(&install_bad.stdout).expect("diag json");
    assert!(diags.is_array());
    assert_eq!(diags[0]["code"], "E2124");
}

#[test]
fn pkg_install_conflict_is_diagnostic_and_json_structured() {
    let registry = tempdir().expect("registry");
    let package_v1 = tempdir().expect("package v1");
    let package_v2 = tempdir().expect("package v2");
    let consumer = tempdir().expect("consumer");

    write_pkg_project(
        package_v1.path(),
        "netlib",
        "1.0.0",
        "netlib",
        "fn v() -> Int { 1 }",
    );
    write_pkg_project(
        package_v2.path(),
        "netlib",
        "2.0.0",
        "netlib",
        "fn v() -> Int { 2 }",
    );

    let publish_v1 = run_aic(&[
        "pkg",
        "publish",
        package_v1.path().to_str().expect("pkg v1"),
        "--registry",
        registry.path().to_str().expect("registry"),
    ]);
    assert_eq!(publish_v1.status.code(), Some(0));

    let publish_v2 = run_aic(&[
        "pkg",
        "publish",
        package_v2.path().to_str().expect("pkg v2"),
        "--registry",
        registry.path().to_str().expect("registry"),
    ]);
    assert_eq!(publish_v2.status.code(), Some(0));

    fs::create_dir_all(consumer.path().join("src")).expect("mkdir consumer src");
    fs::write(
        consumer.path().join("liyana.toml"),
        "[package]\nname = \"consumer_app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write consumer manifest");
    fs::write(
        consumer.path().join("src/main.liy"),
        "module consumer_app.main;\nfn main() -> Int { 0 }\n",
    )
    .expect("write consumer source");

    let install = run_aic(&[
        "pkg",
        "install",
        "netlib@^1.0.0",
        "netlib@^2.0.0",
        "--path",
        consumer.path().to_str().expect("consumer"),
        "--registry",
        registry.path().to_str().expect("registry"),
        "--json",
    ]);
    assert_eq!(install.status.code(), Some(1));
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&install.stdout).expect("diagnostics");
    assert!(diagnostics.is_array());
    assert_eq!(diagnostics[0]["code"], "E2114");
}

#[test]
fn pkg_install_lockfile_is_deterministic() {
    let registry = tempdir().expect("registry");
    let package_v1 = tempdir().expect("package v1");
    let package_v2 = tempdir().expect("package v2");
    let consumer = tempdir().expect("consumer");

    write_pkg_project(
        package_v1.path(),
        "utilpkg",
        "1.0.0",
        "utilpkg",
        "fn v() -> Int { 1 }",
    );
    write_pkg_project(
        package_v2.path(),
        "utilpkg",
        "1.1.0",
        "utilpkg",
        "fn v() -> Int { 2 }",
    );

    let publish_v1 = run_aic(&[
        "pkg",
        "publish",
        package_v1.path().to_str().expect("pkg v1"),
        "--registry",
        registry.path().to_str().expect("registry"),
    ]);
    assert_eq!(publish_v1.status.code(), Some(0));

    let publish_v2 = run_aic(&[
        "pkg",
        "publish",
        package_v2.path().to_str().expect("pkg v2"),
        "--registry",
        registry.path().to_str().expect("registry"),
    ]);
    assert_eq!(publish_v2.status.code(), Some(0));

    fs::create_dir_all(consumer.path().join("src")).expect("mkdir consumer src");
    fs::write(
        consumer.path().join("liyana.toml"),
        "[package]\nname = \"consumer_app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write consumer manifest");
    fs::write(
        consumer.path().join("src/main.liy"),
        "module consumer_app.main;\nfn main() -> Int { 0 }\n",
    )
    .expect("write consumer source");

    let install_1 = run_aic(&[
        "pkg",
        "install",
        "utilpkg@^1.0.0",
        "--path",
        consumer.path().to_str().expect("consumer"),
        "--registry",
        registry.path().to_str().expect("registry"),
    ]);
    assert_eq!(install_1.status.code(), Some(0));
    let first_lock = fs::read_to_string(consumer.path().join("liyana.lock")).expect("lock 1");
    let first_manifest =
        fs::read_to_string(consumer.path().join("liyana.toml")).expect("manifest 1");
    assert!(
        first_manifest.contains("resolved_version = \"1.1.0\""),
        "manifest missing resolved_version metadata: {first_manifest}"
    );
    // Both files go into the repository of the project, so the place of the registry on
    // this computer is in neither of them (defect 115).
    let place = registry.path().to_str().expect("registry");
    let name = registry.path().file_name().expect("name").to_string_lossy();
    assert!(
        first_manifest.contains(&format!("source_provenance = \"registry={name}\"")),
        "{first_manifest}"
    );
    assert!(!first_manifest.contains(place), "{first_manifest}");
    assert!(!first_lock.contains(place), "{first_lock}");
    let first_lock_json: serde_json::Value =
        serde_json::from_str(&first_lock).expect("parse lock 1 json");
    assert_eq!(first_lock_json["schema_version"], 2);
    let first_dep = first_lock_json["dependencies"]
        .as_array()
        .expect("dependencies array")
        .iter()
        .find(|dep| dep["name"] == "utilpkg")
        .expect("utilpkg lock dependency");
    assert_eq!(first_dep["resolved_version"], "1.1.0");
    assert_eq!(first_dep["source_provenance"], format!("registry={name}"));

    let install_2 = run_aic(&[
        "pkg",
        "install",
        "utilpkg@^1.0.0",
        "--path",
        consumer.path().to_str().expect("consumer"),
        "--registry",
        registry.path().to_str().expect("registry"),
    ]);
    assert_eq!(install_2.status.code(), Some(0));
    let second_lock = fs::read_to_string(consumer.path().join("liyana.lock")).expect("lock 2");

    assert_eq!(first_lock, second_lock);
}

#[test]
fn pkg_example_consumes_local_http_client_module() {
    let check = run_aic(&["check", "examples/pkg/consume_http_client.liy"]);
    assert_eq!(check.status.code(), Some(0));
}

#[test]
fn pkg_workspace_demo_example_checks_and_builds() {
    let workspace = tempdir().expect("workspace demo copy");
    copy_dir_recursive(
        &repo_root().join("examples/pkg/workspace_demo"),
        workspace.path(),
    );
    let _ = fs::remove_dir_all(workspace.path().join("target"));
    let workspace_path = workspace.path().to_str().expect("workspace path");

    let check = run_aic(&["check", workspace_path]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "check stdout={}\nstderr={}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );

    let build = run_aic(&["build", workspace_path]);
    assert_eq!(
        build.status.code(),
        Some(0),
        "build stdout={}\nstderr={}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
}

#[test]
fn pkg_private_registry_auth_and_scope_workflow() {
    let public_registry = tempdir().expect("public");
    let private_registry = tempdir().expect("private");
    let public_pkg = tempdir().expect("public package");
    let private_pkg = tempdir().expect("private package");
    let consumer = tempdir().expect("consumer");

    write_pkg_project(
        public_pkg.path(),
        "utilpkg",
        "1.0.0",
        "utilpkg",
        "fn v() -> Int { 1 }",
    );
    write_pkg_project(
        private_pkg.path(),
        "corp/http_client",
        "1.2.0",
        "corp_http_client",
        "fn v() -> Int { 2 }",
    );

    assert_eq!(
        run_aic(&[
            "pkg",
            "publish",
            public_pkg.path().to_str().expect("public pkg"),
            "--registry",
            public_registry.path().to_str().expect("public registry"),
        ])
        .status
        .code(),
        Some(0)
    );
    assert_eq!(
        run_aic(&[
            "pkg",
            "publish",
            private_pkg.path().to_str().expect("private pkg"),
            "--registry",
            private_registry.path().to_str().expect("private registry"),
        ])
        .status
        .code(),
        Some(0)
    );

    write_consumer_project(consumer.path());
    let token_file = consumer.path().join("private.token");
    fs::write(&token_file, "super-secret\n").expect("write token file");
    fs::write(
        consumer.path().join("liyana.registry.json"),
        format!(
            concat!(
                "{{\n",
                "  \"default\": \"public\",\n",
                "  \"registries\": {{\n",
                "    \"public\": {{ \"path\": \"{}\" }},\n",
                "    \"private\": {{\n",
                "      \"path\": \"{}\",\n",
                "      \"private\": true,\n",
                "      \"token_env\": \"LIYANA_PRIVATE_TOKEN\",\n",
                "      \"token_file\": \"{}\"\n",
                "    }}\n",
                "  }},\n",
                "  \"scopes\": {{ \"corp/\": \"private\" }}\n",
                "}}\n"
            ),
            public_registry.path().display(),
            private_registry.path().display(),
            token_file.display()
        ),
    )
    .expect("write registry config");

    let unauthorized = run_aic(&[
        "pkg",
        "install",
        "corp/http_client@^1.0.0",
        "--path",
        consumer.path().to_str().expect("consumer"),
        "--json",
    ]);
    assert_eq!(unauthorized.status.code(), Some(1));
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&unauthorized.stdout).expect("unauthorized diagnostics");
    assert_eq!(diagnostics[0]["code"], "E2117");

    let install = run_aic_with_env(
        &[
            "pkg",
            "install",
            "utilpkg@^1.0.0",
            "corp/http_client@^1.0.0",
            "--path",
            consumer.path().to_str().expect("consumer"),
            "--json",
        ],
        &[("LIYANA_PRIVATE_TOKEN", "super-secret")],
    );
    assert_eq!(install.status.code(), Some(0));
    assert!(consumer.path().join("deps/utilpkg/liyana.toml").exists());
    assert!(consumer
        .path()
        .join("deps/corp/http_client/liyana.toml")
        .exists());
    // The aliases of the configuration name the registries.
    let manifest = fs::read_to_string(consumer.path().join("liyana.toml")).expect("manifest");
    for line in [
        r#""corp/http_client" = { path = "deps/corp/http_client", resolved_version = "1.2.0", source_provenance = "registry=private" }"#,
        r#"utilpkg = { path = "deps/utilpkg", resolved_version = "1.0.0", source_provenance = "registry=public" }"#,
    ] {
        assert!(manifest.lines().any(|found| found == line), "{manifest}");
    }
    let check = run_aic(&["check", consumer.path().to_str().expect("consumer")]);
    assert_eq!(check.status.code(), Some(0), "{check:?}");
}

#[test]
fn an_address_is_no_registry() {
    // It was read as a folder, so `liyana pkg search` found no packages (defect 116).
    let project = tempdir().expect("project");
    write_consumer_project(project.path());
    let root = project.path().to_str().expect("path");
    let address = "https://user:secret@example.com/registry";
    let refused = |output: &std::process::Output, place: &str| {
        let diag = expect_package_diagnostic(output, "E2116");
        assert_eq!(
            diag["message"],
            format!("{place} has an address, and `liyana` supports only a folder as a registry")
        );
        assert!(!String::from_utf8_lossy(&output.stdout).contains("secret"));
    };

    let search = ["pkg", "search", "util", "--json"];
    let install = ["pkg", "install", "util", "--path", root, "--json"];
    let publish = ["pkg", "publish", root, "--json"];
    for command in [&search[..], &install, &publish] {
        let output = run_aic(&[command, &["--registry", address]].concat());
        refused(&output, "`--registry`");
        let output = run_aic_with_env(command, &[("LIYANA_PKG_REGISTRY", address)]);
        refused(&output, "`LIYANA_PKG_REGISTRY`");
    }
    for entry in [
        format!(r#"{{ "path": "{address}" }}"#),
        format!(r#"{{ "path": "registry", "mirrors": ["{address}"] }}"#),
    ] {
        let config = format!(r#"{{ "default": "main", "registries": {{ "main": {entry} }} }}"#);
        fs::write(project.path().join("liyana.registry.json"), config).expect("write config");
        refused(&run_aic(&install), "the registry `main`");
    }
}

#[test]
fn pkg_mirror_fallback_and_misconfigured_credentials_are_diagnostic() {
    let primary_registry = tempdir().expect("primary");
    let mirror_registry = tempdir().expect("mirror");
    let package = tempdir().expect("package");
    let consumer = tempdir().expect("consumer");

    write_pkg_project(
        package.path(),
        "mirror_only",
        "1.0.0",
        "mirror_only",
        "fn v() -> Int { 1 }",
    );
    assert_eq!(
        run_aic(&[
            "pkg",
            "publish",
            package.path().to_str().expect("package"),
            "--registry",
            mirror_registry.path().to_str().expect("mirror"),
        ])
        .status
        .code(),
        Some(0)
    );

    write_consumer_project(consumer.path());
    fs::write(
        consumer.path().join("liyana.registry.json"),
        format!(
            concat!(
                "{{\n",
                "  \"default\": \"corp\",\n",
                "  \"registries\": {{\n",
                "    \"corp\": {{\n",
                "      \"path\": \"{}\",\n",
                "      \"mirrors\": [\"{}\"]\n",
                "    }}\n",
                "  }}\n",
                "}}\n"
            ),
            primary_registry.path().display(),
            mirror_registry.path().display()
        ),
    )
    .expect("write mirror config");

    let install = run_aic(&[
        "pkg",
        "install",
        "mirror_only@^1.0.0",
        "--path",
        consumer.path().to_str().expect("consumer"),
    ]);
    assert_eq!(install.status.code(), Some(0));
    assert!(consumer
        .path()
        .join("deps/mirror_only/liyana.toml")
        .exists());

    fs::write(
        consumer.path().join("liyana.registry.json"),
        format!(
            concat!(
                "{{\n",
                "  \"default\": \"private\",\n",
                "  \"registries\": {{\n",
                "    \"private\": {{\n",
                "      \"path\": \"{}\",\n",
                "      \"private\": true,\n",
                "      \"token_file\": \"missing.token\"\n",
                "    }}\n",
                "  }}\n",
                "}}\n"
            ),
            mirror_registry.path().display()
        ),
    )
    .expect("write broken private config");

    let misconfigured = run_aic(&[
        "pkg",
        "install",
        "mirror_only@^1.0.0",
        "--path",
        consumer.path().to_str().expect("consumer"),
        "--token",
        "whatever",
        "--json",
    ]);
    assert_eq!(misconfigured.status.code(), Some(1));
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&misconfigured.stdout).expect("misconfigured diagnostics");
    assert_eq!(diagnostics[0]["code"], "E2118");
}

fn write_golden_harness_fixture(root: &std::path::Path, source: &str) -> (PathBuf, PathBuf) {
    let harness_root = root.join("harness");
    let golden_dir = harness_root.join("golden");
    fs::create_dir_all(&golden_dir).expect("mkdir golden dir");

    let case_path = golden_dir.join("snapshot_case.liy");
    fs::write(&case_path, source).expect("write golden case");

    let snapshot_path = golden_dir.join("snapshot_case.liy.golden");
    (harness_root, snapshot_path)
}

#[test]
fn test_harness_update_golden_writes_snapshot_file() {
    let project = tempdir().expect("project");
    let (harness_root, snapshot_path) =
        write_golden_harness_fixture(project.path(), "fn main() -> Int {\n    1\n}\n");
    assert!(
        !snapshot_path.exists(),
        "snapshot should not exist before update"
    );

    let harness_arg = harness_root.to_string_lossy().to_string();
    let result = run_aic(&["test", &harness_arg, "--mode", "golden", "--update-golden"]);

    assert_eq!(
        result.status.code(),
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(snapshot_path.exists(), "expected snapshot to be written");
    assert_eq!(
        fs::read_to_string(snapshot_path).expect("read snapshot"),
        "fn main() -> Int {\n    1\n}\n"
    );
}

#[test]
fn test_harness_check_golden_passes_for_matching_snapshot() {
    let project = tempdir().expect("project");
    let (harness_root, snapshot_path) =
        write_golden_harness_fixture(project.path(), "fn main() -> Int {\n    1\n}\n");
    fs::write(&snapshot_path, "fn main() -> Int {\n    1\n}\n").expect("write snapshot");

    let harness_arg = harness_root.to_string_lossy().to_string();
    let result = run_aic(&["test", &harness_arg, "--mode", "golden", "--check-golden"]);

    assert_eq!(
        result.status.code(),
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(stdout.contains("failed=0"), "stdout:\n{stdout}");
}

#[test]
fn test_harness_check_golden_reports_readable_diff_on_mismatch() {
    let project = tempdir().expect("project");
    let (harness_root, snapshot_path) =
        write_golden_harness_fixture(project.path(), "fn main() -> Int {\n    1\n}\n");
    fs::write(&snapshot_path, "fn main() -> Int {\n    2\n}\n").expect("write stale snapshot");

    let harness_arg = harness_root.to_string_lossy().to_string();
    let result = run_aic(&["test", &harness_arg, "--mode", "golden", "--check-golden"]);

    assert_eq!(result.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(
        stdout.contains("golden snapshot mismatch"),
        "expected mismatch label in output:\n{stdout}"
    );
    assert!(
        stdout.contains("--- expected") && stdout.contains("+++ actual"),
        "expected diff headers in output:\n{stdout}"
    );
    assert!(
        stdout.contains("@@ line"),
        "expected line-oriented diff hunk in output:\n{stdout}"
    );
}

#[test]
fn test_command_runs_property_tests_with_seed_and_reports_counterexample() {
    let dir = tempdir().expect("tempdir");
    let test_file = dir.path().join("properties.liy");
    fs::write(
        &test_file,
        r#"
#[property(iterations = 4)]
fn prop_generators_cover_all(
    i: Int,
    f: Float,
    b: Bool,
    s: String
) -> () {
    assert_eq(i, i);
    assert(b || !b);
}

#[property(iterations = 6)]
fn prop_fails(x: Int) -> () {
    assert_eq(x + 1, x);
}
"#,
    )
    .expect("write property tests");

    let root = dir.path().to_string_lossy().to_string();

    let all = run_aic(&["test", &root, "--seed", "123", "--json"]);
    assert_eq!(
        all.status.code(),
        Some(1),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&all.stdout),
        String::from_utf8_lossy(&all.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&all.stdout).expect("json report");
    assert_eq!(report["total"], 2, "report={report:#}");
    assert_eq!(report["failed"], 1, "report={report:#}");
    assert_eq!(
        report["by_category"]["property-test"], 2,
        "report={report:#}"
    );

    let cases = report["cases"].as_array().expect("cases array");
    let failed_case = cases
        .iter()
        .find(|entry| {
            entry["file"]
                .as_str()
                .map(|name| name.ends_with("::prop_fails"))
                .unwrap_or(false)
        })
        .expect("prop_fails case");
    assert_eq!(failed_case["passed"], false, "case={failed_case:#}");
    let details = failed_case["details"].as_str().expect("details string");
    assert!(details.contains("seed="), "details={details}");
    assert!(details.contains("counterexample="), "details={details}");
    assert!(details.contains("shrunk="), "details={details}");

    let report_file = dir.path().join(".liyana-cache/test/test_results.json");
    assert!(
        report_file.exists(),
        "missing report file: {}",
        report_file.display()
    );

    let filtered = run_aic(&[
        "test",
        &root,
        "--filter",
        "generators_cover_all",
        "--seed",
        "123",
        "--json",
    ]);
    assert_eq!(
        filtered.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&filtered.stdout),
        String::from_utf8_lossy(&filtered.stderr)
    );
    let filtered_report: serde_json::Value =
        serde_json::from_slice(&filtered.stdout).expect("filtered json report");
    assert_eq!(filtered_report["total"], 1, "report={filtered_report:#}");
    assert_eq!(filtered_report["failed"], 0, "report={filtered_report:#}");
}

#[test]
fn test_command_runs_mock_io_tests_with_deterministic_rand_and_time() {
    let dir = tempdir().expect("tempdir");
    let test_file = dir.path().join("mock_io.liy");
    fs::write(
        &test_file,
        r#"
import std.io;
import std.rand;
import std.time;
import std.vec;
import std.string;

#[test]
fn test_mock_reader_writer_and_no_real_io() -> () effects { io, rand, time } capabilities { io, rand, time } {
    let reader = mock_reader_from_lines(append(vec_of("hello"), vec_of("world")));
    let install_ok = match install_mock_reader(reader) {
        Ok(_) => true,
        Err(_) => false,
    };
    assert(install_ok);

    let first = match read_line() {
        Ok(value) => value,
        Err(_) => "",
    };
    let second = match read_line() {
        Ok(value) => value,
        Err(_) => "",
    };
    let eof_ok = match read_line() {
        Ok(_) => false,
        Err(err) => io_is_end_of_input(err),
    };

    assert(byte_length(first) == 5);
    assert(string.starts_with(first, "hello"));
    assert(byte_length(second) == 5);
    assert(string.starts_with(second, "world"));
    assert(eof_ok);

    print_str("A");
    println_int(7);

    let writer_for_write = mock_stdout_writer();
    let wrote_ok = match mock_write(writer_for_write, "B") {
        Ok(_) => true,
        Err(_) => false,
    };
    assert(wrote_ok);

    let writer_for_take = mock_stdout_writer();
    let captured = match mock_writer_take(writer_for_take) {
        Ok(value) => value,
        Err(_) => "",
    };
    let captured_len = byte_length(captured);
    assert(captured_len >= 3);
}

#[test]
fn test_rand_and_time_are_deterministic() -> () effects { io, rand, time } capabilities { io, rand, time } {
    seed(42);
    let first = random_int();
    seed(42);
    let second = random_int();

    assert_eq(first, second);
    assert_eq(now_ms(), 1767225600000);
}
"#,
    )
    .expect("write mock io tests");

    let root = dir.path().to_string_lossy().to_string();

    let first_run = run_aic(&["test", &root, "--seed", "123", "--json"]);
    assert_eq!(
        first_run.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&first_run.stdout),
        String::from_utf8_lossy(&first_run.stderr)
    );
    let first_report: serde_json::Value =
        serde_json::from_slice(&first_run.stdout).expect("first json report");
    assert_eq!(first_report["total"], 2, "report={first_report:#}");
    assert_eq!(first_report["failed"], 0, "report={first_report:#}");
    assert_eq!(
        first_report["by_category"]["attribute-test"], 2,
        "report={first_report:#}"
    );

    let second_run = run_aic(&["test", &root, "--seed", "123", "--json"]);
    assert_eq!(
        second_run.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&second_run.stdout),
        String::from_utf8_lossy(&second_run.stderr)
    );
    let second_report: serde_json::Value =
        serde_json::from_slice(&second_run.stdout).expect("second json report");

    assert_eq!(first_report, second_report, "reports must be deterministic");

    let report_file = dir.path().join(".liyana-cache/test/test_results.json");
    assert!(
        report_file.exists(),
        "missing report file: {}",
        report_file.display()
    );
}

#[test]
fn test_command_emits_replay_metadata_and_replays_failure() {
    let dir = tempdir().expect("tempdir");
    let test_file = dir.path().join("replay_failure.liy");
    fs::write(
        &test_file,
        r#"
#[property(iterations = 4)]
fn prop_replay_failure(x: Int) -> () {
    assert_eq(x + 1, x);
}
"#,
    )
    .expect("write replay fixture");

    let root = dir.path().to_string_lossy().to_string();
    let first = run_aic(&["test", &root, "--seed", "777", "--json"]);
    assert_eq!(
        first.status.code(),
        Some(1),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    let first_report: serde_json::Value = serde_json::from_slice(&first.stdout).expect("json");
    let replay = first_report["replay"].as_object().expect("replay object");
    let replay_id = replay["replay_id"].as_str().expect("replay id");
    let artifact_path = replay["artifact_path"].as_str().expect("artifact path");
    assert_eq!(replay["seed"], 777, "replay={replay:#?}");
    assert!(
        std::path::Path::new(artifact_path).exists(),
        "missing replay artifact: {artifact_path}"
    );

    let artifact_text = fs::read_to_string(artifact_path).expect("read replay artifact");
    let artifact_json: serde_json::Value = serde_json::from_str(&artifact_text).expect("json");
    assert_eq!(
        artifact_json["schema"].as_str(),
        Some("aic-test-replay-v2"),
        "artifact={artifact_json:#?}"
    );
    assert_eq!(artifact_json["seed"], 777, "artifact={artifact_json:#?}");

    let replay_run = run_aic(&["test", &root, "--replay", replay_id, "--json"]);
    assert_eq!(
        replay_run.status.code(),
        Some(1),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&replay_run.stdout),
        String::from_utf8_lossy(&replay_run.stderr)
    );
    let replay_report: serde_json::Value =
        serde_json::from_slice(&replay_run.stdout).expect("replay json");
    assert_eq!(replay_report["failed"], 1, "report={replay_report:#}");
    assert_eq!(
        replay_report["cases"][0]["file"], first_report["cases"][0]["file"],
        "replay report should target same failing case"
    );
}

/// The files that git shows in `dir`, without the ones of the last commit.
fn git_status(dir: &std::path::Path) -> String {
    run_git(dir, &["status", "--short", "--untracked-files=all"])
}

fn run_git(dir: &std::path::Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "user.name=test", "-c", "user.email=test@localhost"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).expect("utf-8")
}

#[test]
fn a_new_project_shows_only_files_of_its_author_in_git() {
    let dir = tempdir().expect("tempdir");
    let created = run_aic_in_dir(dir.path(), &["init", "my-calc"]);
    let text = String::from_utf8_lossy(&created.stdout).to_string();
    assert!(text.contains("the package is `my_calc`"), "{text}");
    let project = dir.path().join("my-calc");
    let files = files_below(&project);
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(names, [".gitignore", "liyana.toml", "src/main.liy"]);
    for (name, content) in &files {
        let text = String::from_utf8_lossy(content).to_lowercase();
        assert!(
            !text.contains("aic"),
            "{name} has a name from before: {text}"
        );
    }
    let manifest = fs::read_to_string(project.join("liyana.toml")).expect("read manifest");
    assert_eq!(
        manifest,
        "[package]\nname = \"my_calc\"\nmain = \"src/main.liy\"\n"
    );

    let run = |args: &[&str], code: i32| {
        let output = run_aic_in_dir(&project, args);
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    run(&["fmt", "--check", "src/main.liy"], 0);
    run_git(&project, &["init", "-q"]);
    run_git(&project, &["add", "-A"]);
    run_git(&project, &["commit", "-q", "-m", "init"]);

    run(&["check"], 0);
    run(&["test"], 0);
    assert_eq!(run(&["run"], 0), "10\n");
    run(&["build", "src/main.liy"], 0);
    // The build puts nothing into the current directory for an output somewhere else.
    let elsewhere = dir.path().join("out");
    fs::create_dir(&elsewhere).expect("mkdir out");
    fs::remove_file(project.join("main")).expect("remove the program");
    let program = elsewhere.join("app").to_string_lossy().to_string();
    run(&["build", "src/main.liy", "-o", &program], 0);
    assert!(!project.join("main").exists() && !project.join("build.json").exists());
    assert_eq!(git_status(&project), "");

    fs::write(
        project.join("tests/sum.liy"),
        "#[test]\nfn test_sum() -> () {\n    assert_eq(1 + 1, 3);\n}\n",
    )
    .expect("write a test");
    run(&["test", "tests/sum.liy"], 1);
    let all = run(&["test"], 1);
    assert_eq!(git_status(&project), "?? tests/sum.liy\n");

    // The id is enough from each directory of the project.
    let id = all.split("replay: id=").nth(1).expect("a replay id");
    let id = id.split_whitespace().next().expect("a replay id");
    let again = run_aic_in_dir(&project.join("src"), &["test", "..", "--replay", id]);
    let text = String::from_utf8_lossy(&again.stdout).to_string();
    assert!(text.contains("tests/sum.liy::test_sum"), "{text}");
}

#[test]
fn init_changes_nothing_in_a_folder_with_a_project() {
    let dir = tempdir().expect("tempdir");
    let other = ("README.md", "my notes\n");
    // A project from before the new names is one too.
    for (manifest, main) in [
        ("liyana.toml", "src/main.liy"),
        ("aic.toml", "src/main.aic"),
    ] {
        for (files, named) in [
            (
                vec![manifest, main],
                format!("has `{manifest}` and `{main}`;"),
            ),
            (vec![manifest], format!("has `{manifest}`;")),
            (vec![main], format!("has `{main}`;")),
        ] {
            let name = files.join("-").replace('/', "_");
            let project = dir.path().join(&name);
            fs::create_dir_all(project.join("src")).expect("mkdir");
            for file in files {
                let text = match file == manifest {
                    true => format!("[package]\nname = \"mine\"\nmain = \"{main}\"\n"),
                    false => "fn main() -> Int { 0 }\n".to_string(),
                };
                fs::write(project.join(file), text).expect("write a file");
            }
            fs::write(project.join(other.0), other.1).expect("write a file");
            let before = files_below(&project);
            let refused = run_aic_in_dir(dir.path(), &["init", &name]);
            assert_eq!(refused.status.code(), Some(1), "{name}: {refused:?}");
            let text = String::from_utf8_lossy(&refused.stderr).to_string();
            assert!(text.contains(&named), "{name}: {text}");
            assert!(refused.stdout.is_empty(), "{name}: {refused:?}");
            assert!(files_below(&project) == before, "{name}");
            assert!(!project.join("docs").exists(), "{name}");
        }
        // It works as it is.
        let project = dir.path().join(format!("{manifest}-src_{}", &main[4..]));
        let ran = run_aic_in_dir(&project, &["run"]);
        assert_eq!(ran.status.code(), Some(0), "{manifest}: {ran:?}");
    }

    // Other files are no problem, and all of them stay, also the rules for git.
    let folder = dir.path().join("notes");
    fs::create_dir_all(folder.join("src")).expect("mkdir");
    run_git(&folder, &["init", "-q"]);
    for (file, text) in [other, (".gitignore", "mine\n"), ("src/data.txt", "1\n")] {
        fs::write(folder.join(file), text).expect("write a file");
    }
    let before = files_below(&folder);
    let created = run_aic_in_dir(&folder, &["init", "."]);
    assert_eq!(created.status.code(), Some(0), "{created:?}");
    let mut after = files_below(&folder);
    assert!(after.remove("liyana.toml").is_some() && after.remove("src/main.liy").is_some());
    assert!(after == before);
}

#[cfg(unix)]
#[test]
fn init_does_not_write_through_a_link() {
    for manifest in ["liyana.toml", "aic.toml"] {
        let dir = tempdir().expect("tempdir");
        let project = dir.path().join("app");
        fs::create_dir(&project).expect("mkdir");
        std::os::unix::fs::symlink("../shared.toml", project.join(manifest)).expect("link");
        let refused = run_aic_in_dir(&project, &["init", "."]);
        assert_eq!(refused.status.code(), Some(1), "{refused:?}");
        assert!(!dir.path().join("shared.toml").exists() && !project.join("src").exists());
    }
}

/// Each file below `root` with its content.
fn files_below(root: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fn collect(
        root: &std::path::Path,
        dir: &std::path::Path,
        files: &mut std::collections::BTreeMap<String, Vec<u8>>,
    ) {
        for entry in fs::read_dir(dir).expect("read a folder") {
            let path = entry.expect("read an entry").path();
            if path.is_dir() {
                collect(root, &path, files);
            } else {
                let name = path.strip_prefix(root).expect("a path below the root");
                let content = fs::read(&path).expect("read a file");
                files.insert(name.to_string_lossy().replace('\\', "/"), content);
            }
        }
    }
    let mut files = std::collections::BTreeMap::new();
    collect(root, root, &mut files);
    files
}

#[test]
fn a_build_does_not_change_the_published_package() {
    let dir = tempdir().expect("tempdir");
    let util = dir.path().join("util");
    write_pkg_project(&util, "util", "1.0.0", "util", "fn main() -> Int { 0 }");
    let run = |args: &[&str]| {
        let output = run_aic_in_dir(dir.path(), args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
    };

    run(&["pkg", "publish", "util", "--registry", "before"]);
    // `.aic/` keeps a copy of each program, with its name. One looks like a source.
    run(&["build", "util/src/main.liy", "-o", "util/tool"]);
    run(&["build", "util/src/main.liy", "-o", "util/src/tool.liy"]);
    let object = ["--artifact", "obj", "-o", "util/main.o"];
    run(&[&["build", "util/src/main.liy"], &object[..]].concat());
    // One program is next to its copy, and of one only the copy is left.
    fs::remove_file(util.join("tool")).expect("remove a program");
    assert!(util.join(".liyana").exists() && util.join("src/tool.liy").exists());
    run(&["pkg", "publish", "util", "--registry", "after"]);

    // The index has the checksum, so it is the same too.
    let before = files_below(&dir.path().join("before"));
    let names: Vec<&String> = before.keys().collect();
    assert_eq!(
        names,
        [
            "index/util.json",
            "packages/util/1.0.0/liyana.toml",
            "packages/util/1.0.0/src/main.liy"
        ]
    );
    assert!(files_below(&dir.path().join("after")) == before);

    // A project that uses the folder has the same files in its cache.
    let app = dir.path().join("app");
    write_consumer_project(&app);
    let manifest = fs::read_to_string(app.join("liyana.toml")).expect("read manifest");
    let manifest = format!("{manifest}\n[dependencies]\nutil = {{ path = \"../util\" }}\n");
    fs::write(app.join("liyana.toml"), manifest).expect("write manifest");
    run(&["lock", "app"]);
    run(&["check", "app"]);
    let cache = files_below(&app.join(".liyana-cache"));
    let names: Vec<&str> = cache
        .keys()
        .filter_map(|name| Some(name.split_once('/')?.1))
        .collect();
    assert_eq!(names, ["liyana.toml", "src/main.liy"]);

    // A file with the name of a program and another content is no program of `liyana build`.
    fs::write(util.join("main.o"), "notes").expect("write a file");
    run(&["pkg", "publish", "util", "--registry", "notes"]);
    let notes = files_below(&dir.path().join("notes/packages/util/1.0.0"));
    assert_eq!(notes.get("main.o"), Some(&b"notes".to_vec()));
}

/// A program and its copy in `.aic/` can have the name of a source file.
#[test]
fn commands_leave_out_what_a_build_wrote() {
    let dir = tempdir().expect("tempdir");
    let app = dir.path().join("app");
    copy_dir_recursive(&repo_root().join("examples/e7/spec_first"), &app);
    // `liyana coverage` cannot read the files with specs.
    let specs = dir.path().join("specs");
    fs::rename(app.join("specs"), &specs).expect("move the specs");
    let test = "#[test]\nfn a_test() -> () {\n    assert(true);\n}\n";
    fs::create_dir_all(app.join("tests")).expect("mkdir");
    fs::write(app.join("tests/one.liy"), test).expect("write a test");
    let run = |args: &[&str]| {
        let output = run_aic_in_dir(&app, args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let checkpoint = || {
        let created = run(&["checkpoint", "create", "--project", ".", "--json"]);
        let created: Value = serde_json::from_str(&created).expect("checkpoint json");
        let entry = &created["checkpoint"];
        (entry["file_count"].clone(), entry["digest"].clone())
    };
    let reports = || {
        [
            run(&["test", "."]),
            run(&["coverage", "."]),
            run(&["symbols", "--project", ".", "--json"]),
            run(&["context", "--for", "function", "main", "--project", "."]),
        ]
    };
    let before = (reports(), checkpoint());

    run(&["build", "src/main.liy", "-o", "tool.liy"]);
    assert_eq!((reports(), checkpoint()), before);
    fs::remove_file(app.join("tool.liy")).expect("remove a program");
    assert_eq!((reports(), checkpoint()), before);

    fs::rename(&specs, app.join("specs")).expect("move the specs");
    run(&["synthesize", "--from", "spec", "validate_user"]);
}

#[test]
fn files_of_test_runs_have_no_path_of_the_machine_and_do_not_pile_up() {
    let dir = tempdir().expect("tempdir");
    let project = dir.path().join("app");
    let write = |path: &str, text: &str| {
        let path = project.join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    };
    write(
        "liyana.toml",
        "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n",
    );
    write(
        "tests/values.liy",
        "#[property(iterations = 3)]\nfn prop_values(x: Int, y: Int) -> () {\n    assert_eq(x, y + 1);\n}\n",
    );
    write("tests/golden/spaces.liy", "fn main() -> Int { 0 }\n");
    write("tests/golden/spaces.golden", "other\n");
    write("ci/replay/notes.json", "{}");
    for number in 0..30 {
        write(&format!("ci/replay/{number:016x}.json"), "{}");
    }

    let whole = project.to_string_lossy().to_string();
    let out = project.join("ci").to_string_lossy().to_string();
    let run = |cwd: &std::path::Path, args: &[&str]| {
        let output = run_aic_in_dir(cwd, args);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).to_string()
    };
    run(
        dir.path(),
        &["test", &whole, "--output-dir", &out, "--json"],
    );
    assert!(!project.join(".liyana-cache/test").exists());

    let results = fs::read_to_string(project.join("ci/test_results.json")).expect("results");
    let mut kept: Vec<String> = fs::read_dir(project.join("ci/replay"))
        .expect("read replays")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .to_string()
        })
        .collect();
    kept.sort();
    assert_eq!(kept.len(), 21, "20 replays and the notes: {kept:?}");
    assert!(kept.contains(&"notes.json".to_string()), "{kept:?}");

    let report: serde_json::Value = serde_json::from_str(&results).expect("json");
    assert_eq!(report["root"], ".", "{report:#}");
    let replay_path = report["replay"]["artifact_path"].as_str().expect("path");
    let replay = fs::read_to_string(project.join(replay_path)).expect("read the new replay");
    let machine = fs::canonicalize(dir.path()).expect("canonical");
    for text in [&results, &replay] {
        for path in [dir.path(), machine.as_path()] {
            assert!(!text.contains(&*path.to_string_lossy()), "{text}");
        }
    }

    // Each way to write the path gives the same values.
    let values = |text: &str| {
        let report: serde_json::Value = serde_json::from_str(text).expect("json");
        let cases = report["cases"].as_array().expect("cases");
        let case = cases
            .iter()
            .find(|case| case["category"] == "property-test");
        case.expect("property case")["details"].to_string()
    };
    let expected = values(&results);
    let id = report["replay"]["replay_id"].as_str().expect("id");
    for (cwd, args) in [
        ("app", vec!["test", "--json"]),
        ("app/tests", vec!["test", "..", "--json"]),
        ("app/tests", vec!["test", "values.liy", "--json"]),
        (
            "app",
            vec!["test", "--json", "--output-dir", "ci", "--replay", id],
        ),
        ("app", vec!["test", "--json", "--replay", replay_path]),
    ] {
        assert_eq!(
            values(&run(&dir.path().join(cwd), &args)),
            expected,
            "{args:?}"
        );
    }

    let old = replay.replace("aic-test-replay-v2", "aic-test-replay-v1");
    write("old.json", &old);
    let refused = run_aic_in_dir(&project, &["test", "--replay", "old.json"]);
    let error = String::from_utf8_lossy(&refused.stderr).to_string();
    assert!(error.contains("unsupported replay schema"), "{refused:?}");

    // The report of the tests is there, also when its file cannot be written.
    let blocked = run_aic_in_dir(&project, &["test", "--output-dir", "old.json"]);
    let text = String::from_utf8_lossy(&blocked.stdout).to_string();
    assert!(text.contains("prop_values"), "{blocked:?}");
    let error = String::from_utf8_lossy(&blocked.stderr).to_string();
    assert!(error.contains("cannot write the results"), "{blocked:?}");
}

#[test]
fn test_command_mock_isolation_blocks_real_fs_net_and_proc_side_effects() {
    let dir = tempdir().expect("tempdir");
    let test_file = dir.path().join("mock_isolation_violation.liy");
    fs::write(
        &test_file,
        r#"
import std.fs;
import std.net;
import std.proc;

#[test]
fn test_exists_does_not_see_the_real_disk() -> () effects { fs } capabilities { fs } {
    assert(exists("."));
}

#[test]
fn test_real_net_side_effect_is_blocked() -> () effects { io, net } capabilities { io, net } {
    let connected = match tcp_connect("127.0.0.1:1", 5) {
        Ok(_) => true,
        Err(_) => false,
    };
    assert(connected);
}

#[test]
fn test_real_proc_side_effect_is_blocked() -> () effects { io, env, proc } capabilities { io, env, proc } {
    let launched = match run("echo hi") {
        Ok(_) => true,
        Err(_) => false,
    };
    assert(launched);
}
"#,
    )
    .expect("write mock isolation fixture");

    let root = dir.path().to_string_lossy().to_string();
    let result = run_aic(&["test", &root, "--json"]);
    assert_eq!(
        result.status.code(),
        Some(1),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).expect("json report");
    assert_eq!(report["total"], 3, "report={report:#}");
    assert_eq!(report["failed"], 3, "report={report:#}");
    let cases = report["cases"].as_array().expect("cases array");
    let details = cases
        .iter()
        .map(|entry| entry["details"].as_str().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        details.contains("sandbox_policy_violation"),
        "expected structured isolation diagnostic in details:\n{details}"
    );
    assert!(
        details.contains("\"domain\":\"fs\""),
        "expected fs-domain isolation marker in details:\n{details}"
    );
    assert!(
        details.contains("\"domain\":\"net\""),
        "expected net-domain isolation marker in details:\n{details}"
    );
    assert!(
        details.contains("\"domain\":\"proc\""),
        "expected proc-domain isolation marker in details:\n{details}"
    );
}

#[test]
fn intrinsic_placeholder_guard_policy_passes_and_rejects_placeholder_intrinsics() {
    let root = repo_root();
    let script = root.join("scripts/ci/intrinsic_placeholder_guard.py");

    let ok = Command::new("python3")
        .arg(&script)
        .current_dir(&root)
        .output()
        .expect("run intrinsic placeholder guard");
    assert!(
        ok.status.success(),
        "expected guard success\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&ok.stdout),
        String::from_utf8_lossy(&ok.stderr)
    );

    let fixture = tempdir().expect("fixture");
    let bad_file = fixture.path().join("placeholder_intrinsic.liy");
    fs::write(
        &bad_file,
        concat!(
            "module guard.bad;\n",
            "fn aic_net_tcp_connect_intrinsic(addr: String, timeout_ms: Int) -> Result[Int, NetError] effects { net } {\n",
            "    0\n",
            "}\n",
        ),
    )
    .expect("write guard fixture");

    let bad_path = bad_file.to_string_lossy().to_string();
    let fail = Command::new("python3")
        .arg(&script)
        .arg("--path")
        .arg(&bad_path)
        .current_dir(&root)
        .output()
        .expect("run intrinsic placeholder guard failure case");
    assert_eq!(fail.status.code(), Some(1));
    let fail_stderr = String::from_utf8_lossy(&fail.stderr);
    assert!(
        fail_stderr.contains("AGX1P001"),
        "expected AGX1P001 in stderr:\n{}",
        fail_stderr
    );
    assert!(
        fail_stderr.contains("declaration-only"),
        "expected declaration-only guidance in stderr:\n{}",
        fail_stderr
    );
    assert!(
        fail_stderr.contains("remediation:"),
        "expected remediation guidance in stderr:\n{}",
        fail_stderr
    );

    let exempt = Command::new("python3")
        .arg(&script)
        .arg("--path")
        .arg(&bad_path)
        .arg("--exempt")
        .arg(&bad_path)
        .current_dir(&root)
        .output()
        .expect("run intrinsic placeholder guard exemption case");
    assert!(
        exempt.status.success(),
        "expected exemption success\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&exempt.stdout),
        String::from_utf8_lossy(&exempt.stderr)
    );
}

#[test]
fn intrinsic_declaration_examples_are_ci_wired_and_checkable() {
    let root = repo_root();
    let examples_ci = fs::read_to_string(root.join("scripts/ci/examples.sh"))
        .expect("read scripts/ci/examples.sh");

    for rel in [
        "examples/core/intrinsic_declaration_demo.liy",
        "examples/core/intrinsic_declaration_invalid_body.liy",
        "examples/verify/intrinsics/valid_bindings.liy",
        "examples/verify/intrinsics/invalid_bindings.liy",
    ] {
        assert!(root.join(rel).is_file(), "missing intrinsic example: {rel}");
        assert!(
            examples_ci.contains(&format!("\"{rel}\""))
                || !example_checks::checks_of_example(rel).is_empty(),
            "no gate checks the intrinsic example {rel}"
        );
    }

    let ok = run_aic(&["check", "examples/core/intrinsic_declaration_demo.liy"]);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&ok.stdout),
        String::from_utf8_lossy(&ok.stderr)
    );

    let bad = run_aic(&[
        "check",
        "examples/core/intrinsic_declaration_invalid_body.liy",
        "--json",
    ]);
    assert_eq!(bad.status.code(), Some(1));
    let diagnostics: Value = serde_json::from_slice(&bad.stdout).expect("diagnostics json");
    let has_e1093 = diagnostics.as_array().is_some_and(|items| {
        items
            .iter()
            .any(|item| item.get("code").and_then(Value::as_str) == Some("E1093"))
    });
    assert!(
        has_e1093,
        "expected E1093 from invalid intrinsic example\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&bad.stdout),
        String::from_utf8_lossy(&bad.stderr)
    );
}

#[test]
fn template_literal_example_supports_double_braces_and_is_ci_wired() {
    let root = repo_root();
    let rel = "examples/data/template_literals.liy";
    assert!(root.join(rel).is_file(), "missing template literal example");
    assert!(
        example_checks::checks_of_example(rel).contains(&"prints 42".to_string()),
        "scripts/ci/example-results.txt must run {rel}"
    );

    let check = run_aic(&["check", rel]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );

    let run = run_aic(&["run", rel]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n");
}

#[test]
fn template_literals_work_in_directory_mode_projects() {
    let project = tempdir().expect("project");
    write_directory_template_literal_fixture(project.path());

    let check = run_aic_in_dir(project.path(), &["check", "."]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let check_stderr = String::from_utf8_lossy(&check.stderr);
    assert!(
        !check_stderr.contains("E2102"),
        "directory-mode template literal check must not emit private intrinsic diagnostics:\n{check_stderr}"
    );

    let run = run_aic_in_dir(project.path(), &["run", "."]);
    assert_eq!(
        run.status.code(),
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "value=7\n");
}

#[test]
fn prod_t3_t7_t9_examples_are_ci_wired_and_run_with_expected_outputs() {
    let root = repo_root();

    for (rel, expected) in [
        ("examples/io/raii_file_cleanup.liy", "42\n"),
        ("examples/io/drop_trait_cleanup.liy", "42\n"),
        ("examples/core/tuple_types.liy", "42\n"),
        ("examples/core/borrow_checker_completeness.liy", "2\n"),
        ("examples/core/dyn_trait_objects.liy", "57\n"),
    ] {
        assert!(root.join(rel).is_file(), "missing example: {rel}");
        assert!(
            !example_checks::checks_of_example(rel).is_empty(),
            "no gate checks {rel}"
        );
        let run = run_aic(&["run", rel]);
        assert_eq!(
            run.status.code(),
            Some(0),
            "stdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&run.stdout), expected, "{rel}");
    }
}

#[test]
fn doc_command_supports_format_flags_and_doc_comment_metadata() {
    let project = tempdir().expect("project");
    let source = project.path().join("docs_demo.liy");
    fs::write(
        &source,
        r#"module docs.demo;

/// A typed metric value.
///
/// ## Example
/// ```aic
/// Metric { value: 1 }
/// ```
struct Metric {
    value: Int
}

/// Build a metric from an integer.
///
/// ## Example
/// ```aic
/// make_metric(1)
/// ```
fn make_metric(v: Int) -> Metric {
    Metric { value: v }
}

fn main() -> Int {
    0
}
"#,
    )
    .expect("write docs demo source");

    let source_arg = source.to_string_lossy().to_string();

    let json_out = project.path().join("target/docs-json");
    let json_out_arg = json_out.to_string_lossy().to_string();
    let json_run = run_aic_in_dir(
        project.path(),
        &[
            "doc",
            &source_arg,
            "--output",
            &json_out_arg,
            "--format",
            "json",
        ],
    );
    assert_eq!(
        json_run.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&json_run.stdout),
        String::from_utf8_lossy(&json_run.stderr)
    );
    let api_path = json_out.join("api.json");
    assert!(api_path.is_file(), "missing api.json output");
    let payload: Value =
        serde_json::from_str(&fs::read_to_string(&api_path).expect("read api json")).expect("json");
    let modules = payload["modules"].as_array().expect("modules array");
    let docs_demo = modules
        .iter()
        .find(|module| module["module"].as_str() == Some("docs.demo"))
        .expect("docs.demo module");
    let items = docs_demo["items"].as_array().expect("items array");
    let make_metric = items
        .iter()
        .find(|item| item["name"].as_str() == Some("make_metric"))
        .expect("make_metric item");
    assert_eq!(
        make_metric["summary"].as_str(),
        Some("Build a metric from an integer.")
    );
    assert_eq!(make_metric["return_type"].as_str(), Some("Metric"));
    assert_eq!(
        make_metric["return_type_link"].as_str(),
        Some("#type-metric")
    );
    assert!(
        make_metric["examples"]
            .as_array()
            .is_some_and(|examples| !examples.is_empty()),
        "expected extracted doc examples"
    );
    assert!(
        make_metric["source_path"]
            .as_str()
            .is_some_and(|path| path.ends_with("docs_demo.liy")),
        "expected source_path to reference docs_demo.liy"
    );
    assert!(
        make_metric["source_line"]
            .as_u64()
            .is_some_and(|line| line > 0),
        "expected positive source line for make_metric"
    );

    let md_out = project.path().join("target/docs-md");
    let md_out_arg = md_out.to_string_lossy().to_string();
    let md_run = run_aic_in_dir(
        project.path(),
        &[
            "doc",
            &source_arg,
            "--output",
            &md_out_arg,
            "--format",
            "markdown",
        ],
    );
    assert_eq!(
        md_run.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&md_run.stdout),
        String::from_utf8_lossy(&md_run.stderr)
    );
    let index_md = fs::read_to_string(md_out.join("index.md")).expect("read markdown docs");
    assert!(index_md.contains("- Returns: [Metric](#type-metric)"));

    let html_out = project.path().join("target/docs-html");
    let html_out_arg = html_out.to_string_lossy().to_string();
    let html_run = run_aic_in_dir(
        project.path(),
        &[
            "doc",
            &source_arg,
            "--output",
            &html_out_arg,
            "--format",
            "html",
        ],
    );
    assert_eq!(
        html_run.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&html_run.stdout),
        String::from_utf8_lossy(&html_run.stderr)
    );
    let index_html = fs::read_to_string(html_out.join("index.html")).expect("read html docs");
    assert!(index_html.contains("searchBox"));
    assert!(index_html.contains("type-metric"));

    let all_out = project.path().join("target/docs-all");
    let all_out_arg = all_out.to_string_lossy().to_string();
    let all_run = run_aic_in_dir(
        project.path(),
        &["doc", &source_arg, "--output", &all_out_arg],
    );
    assert_eq!(
        all_run.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&all_run.stdout),
        String::from_utf8_lossy(&all_run.stderr)
    );
    let all_stdout = String::from_utf8_lossy(&all_run.stdout);
    assert!(
        all_stdout
            .trim()
            .ends_with(&format!("{}/index.html", all_out_arg)),
        "expected default doc output to report index.html\nstdout={all_stdout}"
    );
    assert!(
        all_out.join("index.html").is_file(),
        "missing default html output"
    );
    assert!(
        all_out.join("index.md").is_file(),
        "missing default markdown output"
    );
    assert!(
        all_out.join("api.json").is_file(),
        "missing default json output"
    );
}

#[test]
fn doc_command_std_net_json_includes_all_declared_functions() {
    let root = repo_root();
    let source = root.join("std/net.liy");
    let project = tempdir().expect("project");
    let output_dir = project.path().join("target/std-net-docs");
    let output_arg = output_dir.to_string_lossy().to_string();
    let source_arg = source.to_string_lossy().to_string();

    let run = run_aic_in_dir(
        project.path(),
        &[
            "doc",
            &source_arg,
            "--output",
            &output_arg,
            "--format",
            "json",
        ],
    );
    assert_eq!(
        run.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );

    let source_text = fs::read_to_string(&source).expect("read std/net.liy");
    // Methods of traits and impls are indented.
    let mut declared_functions = source_text
        .lines()
        .filter_map(|line| {
            let rest = line
                .strip_prefix("fn ")
                .or_else(|| line.strip_prefix("pub(crate) fn "))
                .or_else(|| line.strip_prefix("intrinsic fn "))?;
            let (name, _) = rest.split_once(['(', '['])?;
            Some(name.trim().to_string())
        })
        .collect::<Vec<_>>();
    declared_functions.sort();
    declared_functions.dedup();

    let payload: Value = serde_json::from_str(
        &fs::read_to_string(output_dir.join("api.json")).expect("read api.json"),
    )
    .expect("parse api json");
    let modules = payload["modules"].as_array().expect("modules array");
    let std_net = modules
        .iter()
        .find(|module| module["module"].as_str() == Some("std.net"))
        .expect("std.net module in docs json");
    let mut documented_functions = std_net["items"]
        .as_array()
        .expect("items array")
        .iter()
        .filter(|item| item["kind"].as_str() == Some("fn"))
        .filter_map(|item| item["name"].as_str().map(ToString::to_string))
        .filter(|name| !name.starts_with("__aic_type_alias__"))
        .collect::<Vec<_>>();
    documented_functions.sort();
    documented_functions.dedup();

    assert_eq!(
        documented_functions, declared_functions,
        "std.net function coverage mismatch in liyana doc json"
    );
}

#[test]
fn checkpoint_docs_and_contract_references_are_consistent() {
    let contract = run_aic(&["contract", "--json"]);
    assert_eq!(contract.status.code(), Some(0));
    let contract_json: Value = serde_json::from_slice(&contract.stdout).expect("contract json");

    let checkpoint_command = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|entry| entry["name"] == "checkpoint")
        .expect("checkpoint command contract");
    assert!(checkpoint_command["stable_flags"]
        .as_array()
        .expect("checkpoint stable flags")
        .iter()
        .any(|flag| flag == "create --project"));
    assert!(checkpoint_command["stable_flags"]
        .as_array()
        .expect("checkpoint stable flags")
        .iter()
        .any(|flag| flag == "diff --to"));

    let cli_contract_doc =
        fs::read_to_string(repo_root().join("docs/cli-contract.md")).expect("read cli contract");
    assert!(
        cli_contract_doc.contains("liyana checkpoint"),
        "cli contract doc missing checkpoint command reference"
    );
    assert!(
        cli_contract_doc.contains("Stable `checkpoint` flags include"),
        "cli contract doc missing checkpoint flag section"
    );

    let tooling_readme = fs::read_to_string(repo_root().join("docs/agent-tooling/README.md"))
        .expect("read agent tooling README");
    assert!(
        tooling_readme.contains("liyana checkpoint diff"),
        "agent tooling README missing checkpoint command reference"
    );

    let playbook =
        fs::read_to_string(repo_root().join("docs/agent-tooling/liyana-command-playbook.md"))
            .expect("read command playbook");
    assert!(
        playbook.contains("liyana checkpoint"),
        "command playbook missing checkpoint command reference"
    );
}

#[test]
fn session_docs_and_contract_references_are_consistent() {
    let contract = run_aic(&["contract", "--json"]);
    assert_eq!(contract.status.code(), Some(0));
    let contract_json: Value = serde_json::from_slice(&contract.stdout).expect("contract json");

    let session_command = contract_json["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .find(|entry| entry["name"] == "session")
        .expect("session command contract");
    assert!(session_command["stable_flags"]
        .as_array()
        .expect("session stable flags")
        .iter()
        .any(|flag| flag == "lock acquire --lease-ms"));
    assert!(session_command["stable_flags"]
        .as_array()
        .expect("session stable flags")
        .iter()
        .any(|flag| flag == "merge --offline"));

    assert_eq!(
        contract_json["schemas"]["session"]["path"],
        "docs/agent-tooling/schemas/session-response.schema.json"
    );
    assert_eq!(
        contract_json["examples"]["session"],
        "examples/agent/protocol_session.json"
    );

    let cli_contract_doc =
        fs::read_to_string(repo_root().join("docs/cli-contract.md")).expect("read cli contract");
    assert!(
        cli_contract_doc.contains("liyana session"),
        "cli contract doc missing session command reference"
    );
    assert!(
        cli_contract_doc.contains("Stable `session` flags include"),
        "cli contract doc missing session flag section"
    );

    let tooling_readme = fs::read_to_string(repo_root().join("docs/agent-tooling/README.md"))
        .expect("read agent tooling README");
    assert!(
        tooling_readme.contains("liyana session merge"),
        "agent tooling README missing session merge reference"
    );

    let playbook =
        fs::read_to_string(repo_root().join("docs/agent-tooling/liyana-command-playbook.md"))
            .expect("read command playbook");
    assert!(
        playbook.contains("liyana session"),
        "command playbook missing session command reference"
    );

    let daemon_doc =
        fs::read_to_string(repo_root().join("docs/agent-tooling/incremental-daemon.md"))
            .expect("read incremental daemon doc");
    assert!(
        daemon_doc.contains("session.create"),
        "incremental daemon doc missing session.create reference"
    );
    assert!(
        daemon_doc.contains("error.data.kind"),
        "incremental daemon doc missing daemon error taxonomy contract"
    );
    assert!(
        daemon_doc.contains("session_lock_conflict"),
        "incremental daemon doc missing session_lock_conflict taxonomy entry"
    );
    assert!(
        daemon_doc.contains("session_lock_recovery.jsonl"),
        "incremental daemon doc missing stale-lock recovery example fixture"
    );
}

#[test]
fn validate_docs_and_contract_references_are_consistent() {
    let contract = run_aic(&["contract", "--json"]);
    assert_eq!(contract.status.code(), Some(0));
    let contract_json: Value = serde_json::from_slice(&contract.stdout).expect("contract json");

    for command_name in [
        "validate-call",
        "validate-type",
        "suggest",
        "query",
        "symbols",
    ] {
        let command = contract_json["commands"]
            .as_array()
            .expect("commands")
            .iter()
            .find(|entry| entry["name"] == command_name)
            .unwrap_or_else(|| panic!("missing {command_name} command contract"));
        let expected_modes = match command_name {
            "query" | "symbols" => json!(["text", "json"]),
            _ => json!(["json"]),
        };
        assert_eq!(command["output_modes"], expected_modes);
    }

    assert_eq!(
        contract_json["schemas"]["validate-call"]["path"],
        "docs/agent-tooling/schemas/validate-call-response.schema.json"
    );
    assert_eq!(
        contract_json["schemas"]["validate-type"]["path"],
        "docs/agent-tooling/schemas/validate-type-response.schema.json"
    );
    assert_eq!(
        contract_json["schemas"]["suggest"]["path"],
        "docs/agent-tooling/schemas/suggest-response.schema.json"
    );
    assert_eq!(
        contract_json["schemas"]["query"]["path"],
        "docs/agent-tooling/schemas/query-response.schema.json"
    );
    assert_eq!(
        contract_json["schemas"]["symbols"]["path"],
        "docs/agent-tooling/schemas/symbols-response.schema.json"
    );
    assert_eq!(
        contract_json["examples"]["validate-call"],
        "examples/agent/protocol_validate_call.json"
    );
    assert_eq!(
        contract_json["examples"]["validate-type"],
        "examples/agent/protocol_validate_type.json"
    );
    assert_eq!(
        contract_json["examples"]["suggest"],
        "examples/agent/protocol_suggest.json"
    );
    assert_eq!(
        contract_json["examples"]["query"],
        "examples/agent/protocol_query.json"
    );
    assert_eq!(
        contract_json["examples"]["symbols"],
        "examples/agent/protocol_symbols.json"
    );

    let cli_contract_doc =
        fs::read_to_string(repo_root().join("docs/cli-contract.md")).expect("read cli contract");
    assert!(
        cli_contract_doc.contains("liyana validate-call"),
        "cli contract doc missing validate-call reference"
    );
    assert!(
        cli_contract_doc.contains("liyana validate-type"),
        "cli contract doc missing validate-type reference"
    );
    assert!(
        cli_contract_doc.contains("liyana suggest --partial"),
        "cli contract doc missing suggest reference"
    );
    assert!(
        cli_contract_doc.contains("query-response.schema.json"),
        "cli contract doc missing query schema reference"
    );
    assert!(
        cli_contract_doc.contains("symbols-response.schema.json"),
        "cli contract doc missing symbols schema reference"
    );
    assert!(
        cli_contract_doc.contains("Stable `query` flags include"),
        "cli contract doc missing query flag section"
    );

    let tooling_readme = fs::read_to_string(repo_root().join("docs/agent-tooling/README.md"))
        .expect("read agent tooling README");
    assert!(
        tooling_readme.contains("validate-call-response.schema.json"),
        "agent tooling README missing validate-call schema"
    );
    assert!(
        tooling_readme.contains("liyana validate-call"),
        "agent tooling README missing validate-call command reference"
    );
    assert!(
        tooling_readme.contains("query-response.schema.json"),
        "agent tooling README missing query schema"
    );
    assert!(
        tooling_readme.contains("symbols-response.schema.json"),
        "agent tooling README missing symbols schema"
    );
    assert!(
        tooling_readme.contains("liyana query"),
        "agent tooling README missing query command reference"
    );
    assert!(
        tooling_readme.contains("liyana symbols"),
        "agent tooling README missing symbols command reference"
    );

    let playbook =
        fs::read_to_string(repo_root().join("docs/agent-tooling/liyana-command-playbook.md"))
            .expect("read command playbook");
    assert!(
        playbook.contains("liyana validate-call"),
        "command playbook missing validate-call reference"
    );
    assert!(
        playbook.contains("liyana suggest --partial"),
        "command playbook missing suggest partial reference"
    );
    assert!(
        playbook.contains("liyana query"),
        "command playbook missing query reference"
    );
    assert!(
        playbook.contains("liyana symbols"),
        "command playbook missing symbols reference"
    );
}

#[test]
fn language_feature_playbook_is_discoverable_and_grounded_in_reference_docs() {
    let root_readme = fs::read_to_string(repo_root().join("README.md")).expect("read README");
    let tooling_readme = fs::read_to_string(repo_root().join("docs/agent-tooling/README.md"))
        .expect("read agent tooling README");
    let playbook =
        fs::read_to_string(repo_root().join("docs/agent-tooling/language-feature-playbook.md"))
            .expect("read language feature playbook");

    assert!(
        root_readme.contains("docs/agent-tooling/language-feature-playbook.md"),
        "root README missing language feature playbook reference"
    );
    assert!(
        tooling_readme.contains("language-feature-playbook.md"),
        "agent tooling README missing language feature playbook reference"
    );

    for expected in [
        "## Core Features (Issue #322)",
        "## Advanced Features (Issue #323)",
        "[`syntax.md`](../reference/syntax.md)",
        "[`modules.md`](../reference/modules.md)",
        "[`pattern-matching.md`](../reference/pattern-matching.md)",
        "[`effects.md`](../reference/effects.md)",
        "[`docs/diagnostic-codes.md`](../diagnostic-codes.md)",
        "liyana fmt <file> --check",
        "liyana check <file> --json",
        "liyana ir <entry> --emit json",
        "liyana diff --semantic <old> <new> --fail-on-breaking",
    ] {
        assert!(
            playbook.contains(expected),
            "language feature playbook missing `{expected}`"
        );
    }
}

#[test]
fn command_deep_dive_guides_are_linked_and_cover_bootstrap_editor_and_diff_loops() {
    let tooling_readme = fs::read_to_string(repo_root().join("docs/agent-tooling/README.md"))
        .expect("read agent tooling README");
    let playbook =
        fs::read_to_string(repo_root().join("docs/agent-tooling/liyana-command-playbook.md"))
            .expect("read command playbook");
    let init_doc =
        fs::read_to_string(repo_root().join("docs/agent-tooling/commands/liyana-init.md"))
            .expect("read liyana init guide");
    let lsp_doc = fs::read_to_string(repo_root().join("docs/agent-tooling/commands/liyana-lsp.md"))
        .expect("read liyana lsp guide");
    let diff_doc =
        fs::read_to_string(repo_root().join("docs/agent-tooling/commands/liyana-diff.md"))
            .expect("read liyana diff guide");

    for path in [
        "commands/liyana-init.md",
        "commands/liyana-lsp.md",
        "commands/liyana-diff.md",
    ] {
        assert!(
            tooling_readme.contains(path),
            "agent tooling README missing `{path}`"
        );
    }

    for link in [
        "[`liyana init`](commands/liyana-init.md)",
        "[`liyana lsp`](commands/liyana-lsp.md)",
        "[`liyana diff --semantic`](commands/liyana-diff.md)",
    ] {
        assert!(
            playbook.contains(link),
            "command playbook missing deep-dive link `{link}`"
        );
    }

    for expected in [
        "[Agent-First Liyana Command Playbook](../liyana-command-playbook.md)",
        "`liyana init` never replaces a file.",
        "liyana check src/main.liy --json",
        "liyana run src/main.liy",
        "liyana lock .",
    ] {
        assert!(
            init_doc.contains(expected),
            "liyana init guide missing `{expected}`"
        );
    }

    for expected in [
        "[`examples/agent/lsp_workflow.json`](../../../examples/agent/lsp_workflow.json)",
        "JSON-RPC 2.0",
        "Minimal client launch config (stdio):",
        "## Deterministic agent loop handoff",
        "liyana check src/main.liy --json",
    ] {
        assert!(
            lsp_doc.contains(expected),
            "liyana lsp guide missing `{expected}`"
        );
    }

    for expected in [
        "[`src/semantic_diff.rs`](../../../src/semantic_diff.rs)",
        "--fail-on-breaking",
        "## Pre/post refactor snapshot workflow",
        "liyana diff --semantic before/main.liy src/main.liy --fail-on-breaking",
        "Semantic diff can fail before comparison if parsing/import resolution fails.",
    ] {
        assert!(
            diff_doc.contains(expected),
            "liyana diff guide missing `{expected}`"
        );
    }
}

#[test]
fn agent_doc_entry_points_use_resolved_relative_links() {
    let root_readme = fs::read_to_string(repo_root().join("README.md")).expect("read README");
    let tooling_readme = fs::read_to_string(repo_root().join("docs/agent-tooling/README.md"))
        .expect("read agent tooling README");

    for expected in [
        "[Agent tooling docs index](docs/agent-tooling/README.md)",
        "[Language feature playbook](docs/agent-tooling/language-feature-playbook.md)",
        "[CLI command playbook](docs/agent-tooling/liyana-command-playbook.md)",
        "[liyana init deep dive](docs/agent-tooling/commands/liyana-init.md)",
        "[liyana lsp deep dive](docs/agent-tooling/commands/liyana-lsp.md)",
        "[liyana diff --semantic deep dive](docs/agent-tooling/commands/liyana-diff.md)",
    ] {
        assert!(
            root_readme.contains(expected),
            "root README missing `{expected}`"
        );
    }

    for expected in [
        "agent-native, IR-first",
        "## Docs Validation Checklist",
        "[protocol-v1.md](protocol-v1.md)",
        "[language-feature-playbook.md](language-feature-playbook.md)",
        "[liyana-command-playbook.md](liyana-command-playbook.md)",
        "[commands/liyana-init.md](commands/liyana-init.md)",
        "[commands/liyana-lsp.md](commands/liyana-lsp.md)",
        "[commands/liyana-diff.md](commands/liyana-diff.md)",
    ] {
        assert!(
            tooling_readme.contains(expected),
            "agent tooling README missing `{expected}`"
        );
    }

    for path in [
        "docs/agent-tooling/README.md",
        "docs/agent-tooling/language-feature-playbook.md",
        "docs/agent-tooling/liyana-command-playbook.md",
        "docs/agent-tooling/commands/liyana-init.md",
        "docs/agent-tooling/commands/liyana-lsp.md",
        "docs/agent-tooling/commands/liyana-diff.md",
    ] {
        assert!(
            repo_root().join(path).exists(),
            "missing linked path `{path}`"
        );
    }
}

#[test]
fn repl_supports_compound_assignment() {
    let output = run_repl_session(&["repl"], "let mut x = 40\nx += 2\nx *= 3\nx %= 5\n:quit\n");
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("x = 42 : Int"), "stdout:\n{text}");
    assert!(text.contains("x = 126 : Int"), "stdout:\n{text}");
    assert!(text.contains("x = 1 : Int"), "stdout:\n{text}");
}

#[test]
fn repl_let_underscore_binds_nothing() {
    let output = run_repl_session(&["repl"], "let _ = 5\nlet _ = 6\n_\n:quit\n");
    assert_eq!(output.status.code(), Some(0));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("5 : Int"), "stdout:\n{text}");
    assert!(text.contains("6 : Int"), "stdout:\n{text}");
    assert!(!text.contains("_ = "), "stdout:\n{text}");
    let all = format!("{text}{}", String::from_utf8_lossy(&output.stderr));
    assert!(all.contains("E1041"), "output:\n{all}");
}

#[test]
fn did_you_mean_fixes_repair_misspelled_and_guessed_names() {
    let dir = tempdir().expect("tempdir");
    let source_path = dir.path().join("guesses.liy");
    fs::write(
        &source_path,
        concat!(
            "struct Person { name: String, age: Int }\n",
            "\n",
            "fn main() -> Int effects { io } capabilities { io } {\n",
            "    let p = Person { name: \"a\", age: 3 };\n",
            "    let countr = 1;\n",
            "    let x = p.agee;\n",
            "    let y = count;\n",
            "    let s = \"abc\".to_uppercase();\n",
            "    let t = x.to_string();\n",
            "    println(s);\n",
            "    println(t);\n",
            "    x + y + countr\n",
            "}\n",
        ),
    )
    .expect("write source");
    let path = source_path.to_string_lossy().to_string();

    let check = run_aic(&["check", &path, "--json"]);
    let diagnostics: Value = serde_json::from_slice(&check.stdout).expect("check json");
    let diagnostics = diagnostics.as_array().expect("diagnostics array");
    let help_for = |message: &str| -> Vec<String> {
        diagnostics
            .iter()
            .find(|diag| diag["message"] == message)
            .unwrap_or_else(|| panic!("missing '{message}' in {diagnostics:#?}"))["help"]
            .as_array()
            .expect("help")
            .iter()
            .map(|h| h.as_str().unwrap_or_default().to_string())
            .collect()
    };
    assert!(help_for("struct 'Person' has no field 'agee'").contains(&"did you mean 'age'?".into()));
    assert!(help_for("unknown symbol 'count'").contains(&"did you mean 'countr'?".into()));
    assert!(
        help_for("unknown method 'String.to_uppercase' for receiver type 'String'")
            .contains(&"did you mean 'to_upper'?".into())
    );
    assert!(help_for("unknown callable 'println'").contains(&"did you mean 'println_str'?".into()));
    // `let t = x.to_string()` depends on `x`, so it is reported after the
    // first round of fixes, not as a cascade of the field error.
    assert!(!diagnostics.iter().any(|diag| diag["code"] == "E1204"));

    let apply_fixes = || {
        for _ in 0..3 {
            let apply = run_aic(&["diag", "apply-fixes", &path, "--json"]);
            let json: Value = serde_json::from_slice(&apply.stdout).expect("apply-fixes json");
            assert!(
                json["conflicts"].as_array().expect("conflicts").is_empty(),
                "{json:#}"
            );
        }
        fs::read_to_string(&source_path).expect("read rewritten")
    };
    // A name with a similar spelling is a guess, which the author has to accept (#552).
    let rewritten = apply_fixes();
    assert!(rewritten.contains("let x = p.agee;"), "{rewritten}");
    assert!(rewritten.contains("let y = count;"), "{rewritten}");
    let accepted = rewritten.replace("p.agee", "p.age");
    let accepted = accepted.replace("= count;", "= countr;");
    fs::write(&source_path, accepted).expect("accept the guesses");
    let rewritten = apply_fixes();
    let check = run_aic(&["check", &path]);
    assert!(
        check.status.success(),
        "fixed source still fails:\n{rewritten}\n{}",
        String::from_utf8_lossy(&check.stdout)
    );
    for expected in [
        "import std.io;\n",
        "import std.string;\n",
        "let x = p.age;",
        "let y = countr;",
        "\"abc\".to_upper()",
        "int_to_string(x)",
        "println_str(s);",
    ] {
        assert!(
            rewritten.contains(expected),
            "missing {expected:?} in:\n{rewritten}"
        );
    }
}

#[test]
fn did_you_mean_fix_for_vec_new_imports_std_vec() {
    let dir = tempdir().expect("tempdir");
    let source_path = dir.path().join("vec_new.liy");
    fs::write(
        &source_path,
        "fn main() -> Int {\n    let v: Vec[Int] = Vec::new();\n    0\n}\n",
    )
    .expect("write source");
    let path = source_path.to_string_lossy().to_string();
    let apply = run_aic(&["diag", "apply-fixes", &path, "--json"]);
    let json: Value = serde_json::from_slice(&apply.stdout).expect("apply-fixes json");
    assert!(
        json["conflicts"].as_array().expect("conflicts").is_empty(),
        "{json:#}"
    );
    let rewritten = fs::read_to_string(&source_path).expect("read rewritten");
    assert!(rewritten.contains("vec.new_vec()"), "{rewritten}");
    assert!(rewritten.starts_with("import std.vec;\n"), "{rewritten}");
    let check = run_aic(&["check", &path]);
    assert!(
        check.status.success(),
        "{rewritten}\n{}",
        String::from_utf8_lossy(&check.stdout)
    );
}

/// DIAG-T2 (#465): one `apply-fixes` run repairs missing imports and
/// non-exhaustive matches, and reports what it applied and skipped.
#[test]
fn apply_fixes_repairs_missing_imports_and_matches_in_one_run() {
    let dir = tempdir().expect("tempdir");
    let source_path = dir.path().join("repair.liy");
    fs::write(
        &source_path,
        "module repair.main;\n\
         enum Color { Red, Green, Blue }\n\
         fn keep(items: Vec[Color]) -> Vec[Color] { items }\n\
         fn shade(c: Option[Color]) -> Int {\n    match c {\n        Some(Red) => 1,\n        None => 0,\n    }\n}\n\
         fn main() -> Int effects { io } capabilities { io } {\n    print_int(shade(Some(Red)));\n    0\n}\n",
    )
    .expect("write source");
    let path = source_path.to_string_lossy().to_string();

    let apply = run_aic(&["diag", "apply-fixes", &path, "--json"]);
    assert_eq!(
        apply.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&apply.stdout)
    );
    let json: Value = serde_json::from_slice(&apply.stdout).expect("apply-fixes json");
    assert_eq!(json["ok"], true, "{json:#}");
    assert!(json["conflicts"].as_array().expect("conflicts").is_empty());
    assert_eq!(json["skipped_count"], 0, "{json:#}");
    assert_eq!(
        json["applied_count"].as_u64(),
        Some(json["applied_edits"].as_array().expect("edits").len() as u64)
    );

    let rewritten = fs::read_to_string(&source_path).expect("read rewritten");
    for expected in [
        "module repair.main;\nimport std.io;\nimport std.vec;\n",
        "        None => 0,\n        Some(Blue) => unreachable(\"unhandled pattern: Some(Blue)\"),\n",
        "fn shade(c: Option[Color]) -> Int effects { panic } {",
        "fn main() -> Int effects { io, panic } capabilities { io } {",
    ] {
        assert!(rewritten.contains(expected), "missing {expected:?} in:\n{rewritten}");
    }
    let check = run_aic(&["check", &path]);
    assert!(
        check.status.success(),
        "fixed source still fails:\n{rewritten}\n{}",
        String::from_utf8_lossy(&check.stdout)
    );
}

#[test]
fn apply_fixes_reports_not_ok_when_nothing_applies() {
    let dir = tempdir().expect("tempdir");
    let source_path = dir.path().join("stuck.liy");
    let source = "fn main() -> Int {\n    let x: Int = \"text\";\n    x\n}\n";
    fs::write(&source_path, source).expect("write source");
    let path = source_path.to_string_lossy().to_string();

    let apply = run_aic(&["diag", "apply-fixes", &path, "--json"]);
    assert_eq!(apply.status.code(), Some(1));
    let json: Value = serde_json::from_slice(&apply.stdout).expect("apply-fixes json");
    assert_eq!(json["ok"], false, "{json:#}");
    assert_eq!(json["applied_count"], 0);
    assert!(json["skipped_count"].as_u64().unwrap_or(0) >= 1, "{json:#}");
    assert_eq!(json["skipped"][0]["reason"], "no-fix", "{json:#}");
    assert_eq!(fs::read_to_string(&source_path).expect("read"), source);

    let text = run_aic(&["diag", "apply-fixes", &path]);
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(stdout.contains("0 applied, "), "{stdout}");
    assert!(String::from_utf8_lossy(&text.stderr).contains("(no-fix)"));
}

fn expect_package_diagnostic(output: &std::process::Output, code: &str) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "expected diagnostic exit for {code}\nstdout={stdout}\nstderr={stderr}"
    );
    let diags: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
        panic!("expected JSON diagnostics for {code} ({err})\nstdout={stdout}\nstderr={stderr}")
    });
    diags
        .as_array()
        .expect("diagnostics array")
        .iter()
        .find(|diag| diag["code"] == code)
        .cloned()
        .unwrap_or_else(|| panic!("missing {code} in {diags:#}"))
}

/// `code line:column message` of each diagnostic that `liyana check` gives for a project
/// with this manifest.
fn check_manifest(manifest: &str) -> Vec<String> {
    let project = tempdir().expect("project");
    let file = project.path().join("liyana.toml");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    fs::write(&file, manifest).expect("write manifest");
    fs::write(
        project.path().join("src/main.liy"),
        "fn main() -> Int { 0 }\n",
    )
    .expect("write main");
    let root = project.path().to_str().expect("path");
    let output = run_aic(&["check", root, "--json"]);
    let diags: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|err| panic!("{manifest}: {err}: {output:?}"));
    let diags = diags.as_array().expect("diagnostics array");
    let has_error = diags.iter().any(|diag| diag["severity"] == "error");
    assert_eq!(
        output.status.code(),
        Some(i32::from(has_error)),
        "{manifest}"
    );
    diags
        .iter()
        .map(|diag| {
            let span = &diag["spans"][0];
            let shown = PathBuf::from(span["file"].as_str().expect("file"));
            assert_eq!(shown, fs::canonicalize(&file).expect("real path"));
            format!(
                "{} {}:{} {}",
                diag["code"].as_str().expect("code"),
                span["start_line"],
                span["start_column"],
                diag["message"].as_str().expect("message")
            )
        })
        .collect()
}

#[test]
fn a_manifest_key_or_section_that_aic_does_not_know_is_a_warning() {
    // `liyana check` said nothing about them (defect 114).
    let manifest = concat!(
        "[package] # the package\n",
        "name = \"app#1\" # `#` can be in a string\n",
        "\"version\" = \"0.1.0\"\n",
        "mian = \"src/main.liy\"\n",
        "[dependecies]\n",
        "util = \"deps/util\"\n",
        "[tool.other]\n",
        "list = [\n",
        "  \"a\",\n",
        "]\n",
        "[dependencies.net]\n",
        "[[bin]]\n",
        "[metrics]\n",
        "max_line = 3\n",
        "[native]\n",
        "search = [\"lib,1\", \"lib2\",]\n",
        "[dependencies]\n",
        "json = { path = \"deps/a,b\", optional = true }\n",
    );
    assert_eq!(
        check_manifest(manifest),
        [
            "E2129 4:1 unknown key `mian` in `[package]`: it does nothing",
            "E2129 5:2 unknown section `[dependecies]`: its lines do nothing",
            "E2129 7:2 unknown section `[tool.other]`: its lines do nothing",
            "E2129 11:2 unknown section `[dependencies.net]`: its lines do nothing",
            "E2129 12:2 unknown section `[[bin]]`: its lines do nothing",
            "E2129 14:1 unknown key `max_line` in `[metrics]`: it does nothing",
            "E2107 18:17 the folder `deps/a,b` of the dependency `json` does not exist",
            "E2129 18:29 unknown key `optional` in the dependency `json`: it does nothing",
        ]
    );
    assert_eq!(
        check_manifest("name = \"app\"\n"),
        ["E2129 1:1 the key `name` is in no section: it does nothing"]
    );

    // The other commands work, and `liyana lock` writes its file.
    let project = tempdir().expect("project");
    write_pkg_project(
        project.path(),
        "app",
        "0.1.0",
        "app",
        "fn main() -> Int { 0 }",
    );
    let file = project.path().join("liyana.toml");
    let text = fs::read_to_string(&file).expect("read manifest") + "\n[targets]\n";
    fs::write(&file, text).expect("write manifest");
    let root = project.path().to_str().expect("path");
    for command in ["check", "run", "lock"] {
        let output = run_aic(&[command, root]);
        assert_eq!(output.status.code(), Some(0), "{command}: {output:?}");
    }
    let output = run_aic(&["check", root]);
    let shown = String::from_utf8_lossy(&output.stdout);
    assert!(shown.contains("warning[E2129]"), "{shown}");
}

#[test]
fn a_manifest_line_that_aic_cannot_use_is_an_error() {
    // Each of them was an internal error, or `liyana` said nothing (defects 114, 116).
    for (manifest, expected) in [
        (
            "[package]\nname = app\n",
            "E2128 2:8 expected a string in quotes, found `app`",
        ),
        (
            "[package\n",
            "E2128 1:1 `[package` is no line of a manifest",
        ),
        (
            "[native]\nlibs = [\n  \"z\",\n",
            "E2128 2:8 expected a list of strings, found `[`",
        ),
        (
            "[metrics]\nmax_lines = \"3\"\n",
            "E2128 2:13 expected a number, found `\"3\"`",
        ),
        (
            "[dependencies]\nutil = { version = \"1.0.0\" }\n",
            "E2128 2:8 the dependency `util` has no `path` and no `git`",
        ),
        (
            "[dependencies]\nutil = { path }\n",
            "E2128 2:10 `path` is no field of a dependency",
        ),
        (
            "[dependencies]\nutil = { git = \"https://example.com/util\" }\n",
            "E2128 2:8 the dependency `util` does not say which version it needs",
        ),
        (
            "[dependencies]\nutil = { git = \"https://example.com/util\", branch = \"main\" }\n",
            "E2128 2:44 the dependency `util` names a branch, which moves",
        ),
        (
            "[dependencies]\nutil = { git = \"../util\", rev = \"a1b2c3d\" }\n",
            "E2128 2:33 `a1b2c3d` is no full commit, which has 40 digits",
        ),
        (
            "[dependencies]\nutil = { git = \"../util\", tag = \"v1\", path = \"util\" }\n",
            "E2128 2:39 the dependency `util` has a `path` and a `git`",
        ),
        (
            "[dependencies]\nutil = { url = \"https://example.com/util\", tag = \"v1\" }\n",
            "E2128 2:10 the dependency `util` has a `url`, and the key is `git`",
        ),
        (
            "[dependencies]\nutil = { path = \"https://example.com/util\" }\n",
            "E2128 2:17 the dependency `util` has an address in the place of a folder",
        ),
        (
            "[dependencies]\nutil = \"git@example.com:util\"\n",
            "E2128 2:8 the dependency `util` has an address in the place of a folder",
        ),
    ] {
        assert_eq!(check_manifest(manifest), [expected], "{manifest}");
    }

    let project = tempdir().expect("project");
    write_pkg_project(
        project.path(),
        "app",
        "0.1.0",
        "app",
        "fn main() -> Int { 0 }",
    );
    let file = project.path().join("liyana.toml");
    let text = fs::read_to_string(&file).expect("read manifest");
    let text = text + "\n[dependencies]\nutil = { git = \"https://example.com/util\" }\n";
    fs::write(&file, text).expect("write manifest");
    let root = project.path().to_str().expect("path");
    for command in ["check", "build", "run", "ir", "lock"] {
        let output = run_aic(&[command, root]);
        assert_eq!(output.status.code(), Some(1), "{command}: {output:?}");
        let shown =
            String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
        assert!(shown.contains("error[E2128]"), "{command}: {shown}");
        assert!(!shown.contains("internal error"), "{command}: {shown}");
    }
}

#[test]
fn a_lockfile_that_cannot_be_read_is_an_error_of_the_project() {
    let dir = tempdir().expect("dir");
    let (app, _) = write_dependency_pair(dir.path());
    add_util_dependency(&app);
    let root = app.to_str().expect("path");
    let lock = app.join("liyana.lock");
    let written = || {
        let output = run_aic(&["lock", root]);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        fs::read_to_string(&lock).expect("read lockfile")
    };
    let good = written();
    for (bad, message) in [
        (
            format!("<<<<<<< HEAD\n{good}"),
            "the lockfile cannot be read: ",
        ),
        (
            good.replace("\"schema_version\": 2", "\"schema_version\": 9"),
            "the lockfile has the schema version 9, ",
        ),
    ] {
        assert_ne!(bad, good);
        fs::write(&lock, bad).expect("write lockfile");
        let diag = expect_package_diagnostic(&run_aic(&["check", root, "--json"]), "E2106");
        let shown = diag["message"].as_str().expect("message");
        assert!(shown.starts_with(message), "{shown}");
        // The help says to run `liyana lock`, so this command has to work.
        assert_eq!(written(), good);
        let check = run_aic(&["check", root]);
        assert_eq!(check.status.code(), Some(0), "{check:?}");
    }
}

#[test]
fn a_build_prints_the_warnings_of_the_program() {
    let dir = tempdir().expect("dir");
    let body = "fn main() -> Int { let unused = 1; 0 }";
    write_pkg_project(dir.path(), "app", "0.1.0", "app", body);
    let file = dir.path().join("liyana.toml");
    let manifest = fs::read_to_string(&file).expect("read manifest") + "mian = \"x\"\n";
    fs::write(&file, manifest).expect("write manifest");

    for args in [["build", "src/main.liy"], ["build", "."]] {
        let output = run_aic_in_dir(dir.path(), &args);
        assert_eq!(output.status.code(), Some(0), "{output:?}");
        // The warnings do not get into the output that says what was built.
        let built = String::from_utf8_lossy(&output.stdout);
        assert!(built.starts_with("built ") && built.lines().count() == 1);
        let warnings = String::from_utf8_lossy(&output.stderr);
        let codes: Vec<_> = warnings
            .lines()
            .filter_map(|line| line.strip_prefix("warning["))
            .map(|line| &line[..5])
            .collect();
        assert_eq!(codes, ["E2129", "E6006"], "{warnings}");
    }
}

#[test]
fn a_path_that_is_not_there_is_an_error_with_its_name() {
    // `liyana test missing` ran 0 tests with success, and `liyana symbols --project missing`
    // had the symbols of the project around it.
    let dir = tempdir().expect("dir");
    write_pkg_project(dir.path(), "app", "0.1.0", "app", "fn main() -> Int { 0 }");
    for command in [
        "check",
        "build",
        "run",
        "ir",
        "doc",
        "impact main",
        "metrics",
        "migrate",
        "ir-migrate",
        "lock",
        "test",
        "verify-intrinsics",
        "suggest-contracts",
        "suggest-effects",
        "symbols --project",
        "query --project",
        "suggest --partial ma --project",
        "validate-type Int --project",
        "testgen --strategy boundary --for main --project",
    ] {
        let args: Vec<_> = command.split(' ').chain(["missing"]).collect();
        let output = run_aic_in_dir(dir.path(), &args);
        assert_eq!(output.status.code(), Some(1), "{command}: {output:?}");
        let text = [&output.stdout[..], &output.stderr[..]].concat();
        let text = String::from_utf8_lossy(&text);
        assert!(
            text.contains("error[E2131]: there is no file or folder `missing`\n"),
            "{command}: {text}"
        );
    }

    // A folder is there, but its program is not. With another file in `src` the package
    // would be a library.
    let message = |path: &str| {
        let output = run_aic_in_dir(dir.path(), &["check", path, "--json"]);
        let diagnostic = expect_package_diagnostic(&output, "E2131");
        diagnostic["message"].as_str().expect("message").to_string()
    };
    fs::rename(dir.path().join("src/main.liy"), dir.path().join("app.liy")).expect("rename main");
    assert_eq!(message("."), "the package has no file `src/main.liy`");
    for command in [
        "suggest-contracts",
        "suggest-effects",
        "context --for main --project",
    ] {
        let args: Vec<_> = command.split(' ').chain(["."]).collect();
        let output = run_aic_in_dir(dir.path(), &args);
        assert_eq!(output.status.code(), Some(1), "{command}: {output:?}");
        assert!(output.stdout.is_empty(), "{command}: {output:?}");
        let text = String::from_utf8_lossy(&output.stderr);
        assert!(
            text.contains("the package has no file `src/main.liy`"),
            "{command}: {text}"
        );
    }
    assert_eq!(
        message("src"),
        "there is no program in `src`: it has no `liyana.toml` and no `src/main.liy`"
    );
    let lock = run_aic_in_dir(tempdir().expect("empty").path(), &["lock"]);
    assert_eq!(lock.status.code(), Some(1), "{lock:?}");
    assert!(
        String::from_utf8_lossy(&lock.stderr).contains("error[E2131]: there is no `liyana.toml`")
    );
}

#[test]
fn a_dependency_without_a_folder_is_an_error_at_its_line() {
    // The program does not use the packages, so no `import` fails.
    assert_eq!(
        check_manifest(
            "[dependencies]\nutil = \"deps/nothing\"\nfile = { path = \"src/main.liy\" }\nold = { path = \"deps/old\", resolved_version = \"1.2.0\" }\n"
        ),
        [
            "E2107 2:8 the folder `deps/nothing` of the dependency `util` does not exist",
            "E2107 3:17 the dependency `file` has to be a folder, and `src/main.liy` is a file",
            "E2107 4:16 the folder `deps/old` of the dependency `old` does not exist",
        ]
    );

    let dir = tempdir().expect("dir");
    let (app, util) = write_dependency_pair(dir.path());
    let root = app.to_str().expect("path");
    let errors = |args: &[&str]| -> Vec<String> {
        let output = run_aic(args);
        let diagnostics: Vec<Value> = serde_json::from_slice(&output.stdout).expect("json");
        assert_eq!(output.status.code(), Some(!diagnostics.is_empty() as i32));
        let shown = diagnostics.iter().map(|it| {
            let file = it["spans"][0]["file"].as_str().expect("file");
            let file = Path::new(file).strip_prefix(fs::canonicalize(dir.path()).expect("path"));
            format!("{} {}", it["code"], file.expect("in dir").display()).replace('"', "")
        });
        shown.collect()
    };
    add_util_dependency(&app);
    let lock = run_aic(&["lock", root]);
    assert_eq!(lock.status.code(), Some(0), "{lock:?}");
    let written = fs::read_to_string(app.join("liyana.lock")).expect("read lockfile");

    // With a lockfile there is one error too, and `liyana lock` does not forget the package.
    let moved = dir.path().join("moved");
    fs::rename(&util, &moved).expect("move package");
    assert_eq!(
        errors(&["check", root, "--json"]),
        ["E2107 app/liyana.toml"]
    );
    let lock = run_aic(&["lock", root]);
    assert_eq!(lock.status.code(), Some(1), "{lock:?}");
    assert!(String::from_utf8_lossy(&lock.stderr).starts_with("error[E2107]"));
    assert_eq!(
        fs::read_to_string(app.join("liyana.lock")).expect("read lockfile"),
        written
    );
    // The cache has the package.
    assert_eq!(errors(&["check", root, "--json", "--offline"]), [""; 0]);
    fs::rename(&moved, &util).expect("move package back");
    assert_eq!(errors(&["check", root, "--json"]), [""; 0]);

    // A dependency of the dependency, and a member of a workspace that is not checked.
    let mut manifest = fs::read_to_string(util.join("liyana.toml")).expect("read manifest");
    manifest.push_str("\n[dependencies]\ndeep = \"../deep\"\n");
    fs::write(util.join("liyana.toml"), manifest).expect("write manifest");
    fs::remove_file(app.join("liyana.lock")).expect("remove lockfile");
    assert_eq!(
        errors(&["check", root, "--json"]),
        ["E2107 util/liyana.toml"]
    );
    write_pkg_project(
        &dir.path().join("other"),
        "other",
        "0.1.0",
        "other",
        "fn main() -> Int { 0 }",
    );
    let workspace = "[workspace]\nmembers = [\"app\", \"other\", \"util\"]\n";
    fs::write(dir.path().join("liyana.workspace.toml"), workspace).expect("write workspace");
    let other = dir.path().join("other");
    let other = other.to_str().expect("path");
    assert_eq!(errors(&["check", other, "--json"]), [""; 0]);
    assert_eq!(
        errors(&["check", root, "--json"]),
        ["E2107 util/liyana.toml"]
    );
}

#[test]
fn a_package_can_name_the_version_of_aic_that_it_needs() {
    for fitting in [">=0.1.0", "^0.1.0", "*", ">=0.1.0,<9.0.0"] {
        let manifest = format!("[package]\naic = \"{fitting}\"\n");
        assert_eq!(check_manifest(&manifest), [""; 0], "{fitting}");
    }
    assert_eq!(
        check_manifest("[package]\naic = \">=9.0\"\n"),
        ["E2128 2:7 invalid semantic version '9.0'"]
    );
    // It is the first error, because a newer `liyana` can know the other line.
    let version = env!("CARGO_PKG_VERSION");
    let message = |line: u32| {
        format!("E2130 {line}:7 this package needs `liyana` in version `>=9.0.0`, and this is `liyana` {version}")
    };
    assert_eq!(
        check_manifest("[package]\nname = app\naic = \">=9.0.0\"\n"),
        [message(3)]
    );

    // A dependency says it too, and a package of a registry and a member of a workspace.
    let dir = tempdir().expect("dir");
    let registry = tempdir().expect("registry");
    let (app, util) = write_dependency_pair(dir.path());
    let app_arg = app.to_str().expect("app path");
    let registry_arg = registry.path().to_str().expect("registry path");
    let publish = |json: &[&str]| {
        let util = util.to_str().expect("util path");
        run_aic(&[&["pkg", "publish", util, "--registry", registry_arg], json].concat())
    };
    let published = publish(&[]);
    assert_eq!(published.status.code(), Some(0), "{published:?}");

    let file = util.join("liyana.toml");
    let text = fs::read_to_string(&file).expect("read manifest");
    let newer = text.replacen("[package]\n", "[package]\naic = \">=9.0.0\"\n", 1);
    fs::write(&file, &newer).expect("write manifest");
    expect_package_diagnostic(&publish(&["--json"]), "E2130");

    let stored = registry.path().join("packages/util_pkg/0.1.0");
    let checksum =
        || liyana::package_workflow::compute_package_checksum_for_path(&stored).expect("checksum");
    let old = checksum();
    fs::write(stored.join("liyana.toml"), &newer).expect("write stored manifest");
    let index = registry.path().join("index/util_pkg.json");
    let entry = fs::read_to_string(&index).expect("read index");
    assert!(entry.contains(&old), "{entry}");
    fs::write(&index, entry.replace(&old, &checksum())).expect("write index");
    let manifest = fs::read_to_string(app.join("liyana.toml")).expect("read manifest");
    let install = run_aic(&[
        "pkg",
        "install",
        "util_pkg@^0.1.0",
        "--path",
        app_arg,
        "--registry",
        registry_arg,
        "--json",
    ]);
    expect_package_diagnostic(&install, "E2130");
    // Nothing is written.
    assert!(!app.join("deps").exists());
    let after = fs::read_to_string(app.join("liyana.toml")).expect("read manifest");
    assert_eq!(after, manifest);

    add_util_dependency(&app);
    let diag = expect_package_diagnostic(&run_aic(&["check", app_arg, "--json"]), "E2130");
    let shown = PathBuf::from(diag["spans"][0]["file"].as_str().expect("file"));
    assert_eq!(shown, fs::canonicalize(&file).expect("real path"));

    let workspace = "[workspace]\nmembers = [\"app\", \"util\"]\n";
    fs::write(dir.path().join("liyana.workspace.toml"), workspace).expect("write workspace");
    let root = dir.path().to_str().expect("path");
    expect_package_diagnostic(&run_aic(&["check", root, "--json"]), "E2130");
    let lock = run_aic(&["lock", root]);
    assert_eq!(lock.status.code(), Some(1), "{lock:?}");
}

fn write_dependency_pair(root: &std::path::Path) -> (PathBuf, PathBuf) {
    let app = root.join("app");
    let util = root.join("util");
    write_pkg_project(
        &util,
        "util_pkg",
        "0.1.0",
        "util_pkg",
        "pub fn value() -> Int { 42 }",
    );
    write_pkg_project(
        &app,
        "app_pkg",
        "0.1.0",
        "app_pkg",
        "fn main() -> Int { 0 }",
    );
    (app, util)
}

fn add_util_dependency(app: &std::path::Path) {
    let manifest = app.join("liyana.toml");
    let mut text = fs::read_to_string(&manifest).expect("read app manifest");
    text.push_str("\n[dependencies]\nutil_pkg = { path = \"../util\" }\n");
    fs::write(&manifest, text).expect("write app manifest");
}

#[test]
fn package_diagnostic_e2101_import_without_module_declaration() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src/app")).expect("mkdir src/app");
    fs::write(
        root.join("liyana.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write manifest");
    fs::write(
        root.join("src/main.liy"),
        "module app.main;\nimport app.util;\nfn main() -> Int { util.value() }\n",
    )
    .expect("write main");
    let util = root.join("src/app/util.liy");
    fs::write(&util, "pub fn value() -> Int { 0 }\n").expect("write util without module");
    let root_arg = root.to_str().expect("root path");

    let check = run_aic(&["check", root_arg, "--json"]);
    let diag = expect_package_diagnostic(&check, "E2101");
    assert_eq!(
        diag["message"],
        "non-entry module must declare `module ...;`"
    );
    let file = diag["spans"][0]["file"].as_str().expect("span file");
    assert!(file.ends_with("src/app/util.liy"), "{diag:#}");

    fs::write(&util, "module app.util;\npub fn value() -> Int { 0 }\n")
        .expect("write util with module");
    let fixed = run_aic(&["check", root_arg, "--json"]);
    assert_eq!(
        fixed.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&fixed.stdout),
        String::from_utf8_lossy(&fixed.stderr)
    );
}

#[test]
fn package_diagnostic_e2106_lockfile_drift_after_manifest_edit() {
    let dir = tempdir().expect("tempdir");
    let (app, _util) = write_dependency_pair(dir.path());
    let app_arg = app.to_str().expect("app path");

    let lock = run_aic(&["lock", app_arg]);
    assert_eq!(lock.status.code(), Some(0), "{lock:?}");
    assert!(app.join("liyana.lock").exists());

    // Editing the dependencies after `liyana lock` leaves liyana.lock stale.
    add_util_dependency(&app);
    let check = run_aic(&["check", app_arg, "--json"]);
    let diag = expect_package_diagnostic(&check, "E2106");
    assert_eq!(
        diag["message"],
        "lockfile drift detected between liyana.toml and liyana.lock"
    );
    let file = diag["spans"][0]["file"].as_str().expect("span file");
    assert!(file.ends_with("liyana.lock"), "{diag:#}");

    let text = run_aic(&["check", app_arg]);
    assert_eq!(text.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&text.stdout).contains("error[E2106]"),
        "stdout={}",
        String::from_utf8_lossy(&text.stdout)
    );

    let relock = run_aic(&["lock", app_arg]);
    assert_eq!(relock.status.code(), Some(0), "{relock:?}");
    let fixed = run_aic(&["check", app_arg, "--json"]);
    assert_eq!(
        fixed.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&fixed.stdout),
        String::from_utf8_lossy(&fixed.stderr)
    );
}

#[test]
fn package_diagnostic_e2108_offline_without_lockfile_or_cache() {
    let dir = tempdir().expect("tempdir");
    let (app, _util) = write_dependency_pair(dir.path());
    let app_arg = app.to_str().expect("app path");

    // No liyana.lock at all.
    let no_lock = run_aic(&["check", app_arg, "--offline", "--json"]);
    let diag = expect_package_diagnostic(&no_lock, "E2108");
    assert_eq!(
        diag["message"],
        "offline mode requires an existing liyana.lock lockfile"
    );

    // Locked dependency whose offline cache entry was removed.
    add_util_dependency(&app);
    let lock = run_aic(&["lock", app_arg]);
    assert_eq!(lock.status.code(), Some(0), "{lock:?}");
    let cache = app.join(".liyana-cache");
    assert!(
        cache.is_dir(),
        "liyana lock should populate {}",
        cache.display()
    );
    fs::remove_dir_all(&cache).expect("remove offline cache");
    let no_cache = run_aic(&["check", app_arg, "--offline", "--json"]);
    let diag = expect_package_diagnostic(&no_cache, "E2108");
    assert_eq!(
        diag["message"],
        "offline cache entry missing for dependency 'util_pkg'"
    );

    // Running `liyana lock` online repopulates the cache.
    let relock = run_aic(&["lock", app_arg]);
    assert_eq!(relock.status.code(), Some(0), "{relock:?}");
    let fixed = run_aic(&["check", app_arg, "--offline", "--json"]);
    assert_eq!(
        fixed.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&fixed.stdout),
        String::from_utf8_lossy(&fixed.stderr)
    );
}

#[test]
fn package_diagnostic_e2110_invalid_install_specs() {
    let registry = tempdir().expect("registry");
    let package = tempdir().expect("package");
    let consumer = tempdir().expect("consumer");
    write_consumer_project(consumer.path());
    let registry_arg = registry.path().to_str().expect("registry path");
    let consumer_arg = consumer.path().to_str().expect("consumer path");
    let manifest_before =
        fs::read_to_string(consumer.path().join("liyana.toml")).expect("read consumer manifest");

    for (spec, message) in [
        ("", "empty package spec"),
        ("@^1.0.0", "invalid package spec '@^1.0.0'"),
        (
            "spec_lib@not-a-version",
            "invalid semantic version 'not-a-version'",
        ),
    ] {
        let install = run_aic(&[
            "pkg",
            "install",
            spec,
            "--path",
            consumer_arg,
            "--registry",
            registry_arg,
            "--json",
        ]);
        let diag = expect_package_diagnostic(&install, "E2110");
        assert_eq!(diag["message"], message, "spec={spec:?}");
    }
    assert_eq!(
        fs::read_to_string(consumer.path().join("liyana.toml")).expect("read consumer manifest"),
        manifest_before
    );
    assert!(!consumer.path().join("liyana.lock").exists());

    // The CLI rejects a missing spec as a usage error, so the empty-spec-list
    // branch is only reachable through the library entry point.
    let no_spec = run_aic(&[
        "pkg",
        "install",
        "--path",
        consumer_arg,
        "--registry",
        registry_arg,
    ]);
    assert_eq!(no_spec.status.code(), Some(2));
    match liyana::package_registry::install(consumer.path(), &[], Some(registry.path())) {
        Ok(result) => panic!("install with no specs succeeded: {result:?}"),
        Err(diag) => {
            assert_eq!(diag.code, "E2110");
            assert_eq!(diag.message, "install requires at least one package spec");
        }
    }

    // A well-formed spec for a published package installs.
    write_pkg_project(
        package.path(),
        "spec_lib",
        "1.0.0",
        "spec_lib",
        "pub fn v() -> Int { 1 }",
    );
    let publish = run_aic(&[
        "pkg",
        "publish",
        package.path().to_str().expect("package path"),
        "--registry",
        registry_arg,
    ]);
    assert_eq!(publish.status.code(), Some(0), "{publish:?}");
    let install = run_aic(&[
        "pkg",
        "install",
        "spec_lib@^1.0.0",
        "--path",
        consumer_arg,
        "--registry",
        registry_arg,
    ]);
    assert_eq!(install.status.code(), Some(0), "{install:?}");
}

#[test]
fn package_diagnostic_e2111_registry_manifest_missing_or_malformed() {
    let registry = tempdir().expect("registry");
    let empty = tempdir().expect("empty project");
    let package = tempdir().expect("package");
    let registry_arg = registry.path().to_str().expect("registry path");
    let empty_arg = empty.path().to_str().expect("empty path");

    let install = run_aic(&[
        "pkg",
        "install",
        "manifest_lib@^1.0.0",
        "--path",
        empty_arg,
        "--registry",
        registry_arg,
        "--json",
    ]);
    let diag = expect_package_diagnostic(&install, "E2111");
    let message = diag["message"].as_str().expect("message");
    assert!(
        message.starts_with("missing manifest '") && message.ends_with("; cannot install package"),
        "{diag:#}"
    );

    let publish_missing = run_aic(&[
        "pkg",
        "publish",
        empty_arg,
        "--registry",
        registry_arg,
        "--json",
    ]);
    let diag = expect_package_diagnostic(&publish_missing, "E2111");
    assert!(
        diag["message"]
            .as_str()
            .expect("message")
            .starts_with("failed to read manifest '"),
        "{diag:#}"
    );

    write_pkg_project(
        package.path(),
        "manifest_lib",
        "1.0.0",
        "manifest_lib",
        "pub fn v() -> Int { 1 }",
    );
    let manifest = package.path().join("liyana.toml");
    fs::write(
        &manifest,
        "[package]\nname = manifest_lib\nversion = \"1.0.0\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write unquoted manifest");
    let package_arg = package.path().to_str().expect("package path");
    let publish_unquoted = run_aic(&[
        "pkg",
        "publish",
        package_arg,
        "--registry",
        registry_arg,
        "--json",
    ]);
    let diag = expect_package_diagnostic(&publish_unquoted, "E2128");
    assert_eq!(
        diag["message"], "expected a string in quotes, found `manifest_lib`",
        "{diag:#}"
    );
    assert_eq!(diag["spans"][0]["start"], 17, "{diag:#}");
    let text = run_aic(&["pkg", "publish", package_arg, "--registry", registry_arg]);
    assert_eq!(text.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&text.stdout).contains("error[E2128]"),
        "stdout={}",
        String::from_utf8_lossy(&text.stdout)
    );
    assert!(!registry.path().join("index/manifest_lib.json").exists());

    fs::write(
        &manifest,
        "[package]\nname = \"manifest_lib\"\nversion = \"1.0.0\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write quoted manifest");
    let fixed = run_aic(&["pkg", "publish", package_arg, "--registry", registry_arg]);
    assert_eq!(fixed.status.code(), Some(0), "{fixed:?}");
}

#[test]
fn package_diagnostic_e2113_publish_manifest_missing_name_or_bad_version() {
    let registry = tempdir().expect("registry");
    let package = tempdir().expect("package");
    write_pkg_project(
        package.path(),
        "semver_lib",
        "1.0.0",
        "semver_lib",
        "pub fn v() -> Int { 1 }",
    );
    let manifest = package.path().join("liyana.toml");
    let registry_arg = registry.path().to_str().expect("registry path");
    let package_arg = package.path().to_str().expect("package path");

    for (text, message) in [
        (
            "[package]\nversion = \"1.0.0\"\nmain = \"src/main.liy\"\n",
            "manifest is missing [package].name",
        ),
        (
            "[package]\nname = \"semver_lib\"\nmain = \"src/main.liy\"\n",
            "manifest is missing [package].version",
        ),
        (
            "[package]\nname = \"semver_lib\"\nversion = \"1.x\"\nmain = \"src/main.liy\"\n",
            "invalid semantic version '1.x'",
        ),
    ] {
        fs::write(&manifest, text).expect("write manifest");
        let publish = run_aic(&[
            "pkg",
            "publish",
            package_arg,
            "--registry",
            registry_arg,
            "--json",
        ]);
        let diag = expect_package_diagnostic(&publish, "E2113");
        assert_eq!(diag["message"], message, "manifest={text:?}");
    }
    assert!(!registry.path().join("index/semver_lib.json").exists());

    fs::write(
        &manifest,
        "[package]\nname = \"semver_lib\"\nversion = \"1.0.0\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write valid manifest");
    let fixed = run_aic(&[
        "pkg",
        "publish",
        package_arg,
        "--registry",
        registry_arg,
        "--json",
    ]);
    assert_eq!(fixed.status.code(), Some(0), "{fixed:?}");
    let published: Value = serde_json::from_slice(&fixed.stdout).expect("publish json");
    assert_eq!(published["package"], "semver_lib");
    assert_eq!(published["version"], "1.0.0");
}

#[test]
fn package_diagnostic_e2115_install_package_missing_from_registry() {
    let registry = tempdir().expect("registry");
    let package = tempdir().expect("package");
    let consumer = tempdir().expect("consumer");
    let second_consumer = tempdir().expect("second consumer");
    write_consumer_project(consumer.path());
    write_consumer_project(second_consumer.path());
    let registry_arg = registry.path().to_str().expect("registry path");
    let consumer_arg = consumer.path().to_str().expect("consumer path");

    let not_published = run_aic(&[
        "pkg",
        "install",
        "stored_lib@^1.0.0",
        "--path",
        consumer_arg,
        "--registry",
        registry_arg,
        "--json",
    ]);
    let diag = expect_package_diagnostic(&not_published, "E2115");
    assert!(
        diag["message"]
            .as_str()
            .expect("message")
            .starts_with("package 'stored_lib' not found in configured registry roots: ["),
        "{diag:#}"
    );

    // Publishing the package makes the same install succeed.
    write_pkg_project(
        package.path(),
        "stored_lib",
        "1.0.0",
        "stored_lib",
        "pub fn v() -> Int { 1 }",
    );
    let publish = run_aic(&[
        "pkg",
        "publish",
        package.path().to_str().expect("package path"),
        "--registry",
        registry_arg,
    ]);
    assert_eq!(publish.status.code(), Some(0), "{publish:?}");
    let install = run_aic(&[
        "pkg",
        "install",
        "stored_lib@^1.0.0",
        "--path",
        consumer_arg,
        "--registry",
        registry_arg,
    ]);
    assert_eq!(install.status.code(), Some(0), "{install:?}");

    // The index still lists the release, but its stored content is gone.
    let content = registry.path().join("packages/stored_lib/1.0.0");
    assert!(content.is_dir(), "missing {}", content.display());
    fs::remove_dir_all(&content).expect("remove stored package content");
    let missing_content = run_aic(&[
        "pkg",
        "install",
        "stored_lib@^1.0.0",
        "--path",
        second_consumer
            .path()
            .to_str()
            .expect("second consumer path"),
        "--registry",
        registry_arg,
        "--json",
    ]);
    let diag = expect_package_diagnostic(&missing_content, "E2115");
    assert_eq!(
        diag["message"],
        "registry package content missing for 'stored_lib@1.0.0' in configured roots"
    );
}

#[test]
fn package_diagnostic_e2125_invalid_workspace_manifest() {
    let workspace = tempdir().expect("workspace");
    let root = workspace.path();
    write_pkg_project(
        &root.join("packages/util"),
        "util_pkg",
        "0.1.0",
        "util_pkg",
        "pub fn value() -> Int { 42 }",
    );
    write_pkg_project(
        &root.join("packages/app"),
        "app_pkg",
        "0.1.0",
        "app_pkg",
        "fn main() -> Int { 0 }",
    );
    let workspace_manifest = root.join("liyana.workspace.toml");
    let root_arg = root.to_str().expect("workspace path");

    // A member directory without liyana.toml.
    fs::write(
        &workspace_manifest,
        "[workspace]\nmembers = [\"packages/app\", \"packages/missing\"]\n",
    )
    .expect("write workspace manifest");
    let check = run_aic(&["check", root_arg, "--json"]);
    let diag = expect_package_diagnostic(&check, "E2125");
    let message = diag["message"].as_str().expect("message");
    assert!(
        message.starts_with("workspace member '") && message.ends_with("' is missing liyana.toml"),
        "{diag:#}"
    );
    let file = diag["spans"][0]["file"].as_str().expect("span file");
    assert!(file.ends_with("liyana.workspace.toml"), "{diag:#}");

    // `liyana lock` reports the same failure as a diagnostic (exit 1), not as an
    // internal error.
    let lock = run_aic(&["lock", root_arg]);
    assert_eq!(lock.status.code(), Some(1), "{lock:?}");
    let lock_stderr = String::from_utf8_lossy(&lock.stderr);
    assert!(
        lock_stderr.contains("error[E2125]: workspace member '"),
        "stderr={lock_stderr}"
    );
    assert!(
        !lock_stderr.contains("internal error"),
        "stderr={lock_stderr}"
    );
    assert!(!root.join("liyana.lock").exists());

    // An empty member list.
    fs::write(&workspace_manifest, "[workspace]\nmembers = []\n")
        .expect("write empty workspace manifest");
    let empty = run_aic(&["check", root_arg, "--json"]);
    let diag = expect_package_diagnostic(&empty, "E2125");
    assert_eq!(
        diag["message"],
        "workspace manifest must list at least one member"
    );

    // A package inside the workspace that is not listed as a member.
    fs::write(
        &workspace_manifest,
        "[workspace]\nmembers = [\"packages/app\"]\n",
    )
    .expect("write single-member workspace manifest");
    let not_member = run_aic(&[
        "check",
        root.join("packages/util").to_str().expect("util path"),
        "--json",
    ]);
    let diag = expect_package_diagnostic(&not_member, "E2125");
    assert!(
        diag["message"]
            .as_str()
            .expect("message")
            .ends_with("' is not declared in workspace members"),
        "{diag:#}"
    );

    fs::write(
        &workspace_manifest,
        "[workspace]\nmembers = [\"packages/app\", \"packages/util\"]\n",
    )
    .expect("write valid workspace manifest");
    let fixed = run_aic(&["check", root_arg, "--json"]);
    assert_eq!(
        fixed.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&fixed.stdout),
        String::from_utf8_lossy(&fixed.stderr)
    );
    let relock = run_aic(&["lock", root_arg]);
    assert_eq!(relock.status.code(), Some(0), "{relock:?}");
    assert!(root.join("liyana.lock").exists());
}

/// A project whose `util.helper` module is in `lib/`, so an import of it
/// resolves only when the project root is found. It has one dependency.
fn write_relative_entry_project(root: &std::path::Path) {
    for dir in ["src/nested", "lib", "deps/base/src"] {
        fs::create_dir_all(root.join(dir)).expect("mkdir project");
    }
    for (path, text) in [
        (
            "liyana.toml",
            "[package]\nname = \"rel_entry\"\nmain = \"src/main.liy\"\n\n[dependencies]\nbase = { path = \"deps/base\" }\n",
        ),
        (
            "src/main.liy",
            "module app.main;\n\nimport base.main;\nimport std.io;\nimport util.helper;\n\nfn main() -> Int effects { io } capabilities { io } {\n    print_int(helper.twice(base.main.half()));\n    0\n}\n",
        ),
        (
            "src/nested/inner.liy",
            "module app.inner;\n\nimport util.helper;\n\nfn main() -> Int {\n    helper.twice(0)\n}\n",
        ),
        (
            "lib/broken.liy",
            "module app.broken;\n\nimport util.missing;\n\nfn main() -> Int {\n    0\n}\n",
        ),
        (
            "lib/helper.liy",
            "module util.helper;\n\npub fn twice(value: Int) -> Int {\n    value * 2\n}\n",
        ),
        (
            "deps/base/liyana.toml",
            "[package]\nname = \"base\"\nmain = \"src/main.liy\"\n",
        ),
        (
            "deps/base/src/main.liy",
            "module base.main;\n\npub fn half() -> Int {\n    21\n}\n",
        ),
    ] {
        fs::write(root.join(path), text).expect("write project file");
    }
}

/// Every way to name `app/src/main.liy` that has to give the same result, as
/// (working directory below the project's parent, path argument).
fn relative_entry_forms(app: &std::path::Path) -> Vec<(&'static str, String)> {
    let absolute = app.join("src/main.liy").to_string_lossy().to_string();
    [
        ("app", "src/main.liy"),
        ("app", "./src/main.liy"),
        ("app", "."),
        ("app", "lib/../src/main.liy"),
        ("app", absolute.as_str()),
        ("app/src", "main.liy"),
        ("app/src", "./main.liy"),
        ("app/src", ".."),
        ("app/src", "../src/main.liy"),
        ("app/lib", "../src/main.liy"),
        ("app/src/nested", "../main.liy"),
        ("app/src/nested", "../../src/main.liy"),
        ("", "app/src/main.liy"),
        ("", "app"),
    ]
    .into_iter()
    .map(|(cwd, path)| (cwd, path.to_string()))
    .collect()
}

#[test]
fn every_entry_path_form_finds_the_project_root() {
    let dir = tempdir().expect("tempdir");
    let app = dir.path().join("app");
    write_relative_entry_project(&app);

    let expect_ok = |cwd: &str, args: &[&str]| {
        let out = run_aic_in_dir(&dir.path().join(cwd), args);
        assert_eq!(out.status.code(), Some(0), "({cwd}) {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).to_string()
    };

    // Without a path the input is the folder.
    assert_eq!(expect_ok("app", &["check"]), "check: ok\n");
    for (cwd, path) in relative_entry_forms(&app) {
        assert_eq!(
            expect_ok(cwd, &["check", &path]),
            "check: ok\n",
            "({cwd}) {path}"
        );
        assert_eq!(expect_ok(cwd, &["check", &path, "--json"]).trim(), "[]");
    }
    expect_ok("app/src/nested", &["check", "inner.liy"]);

    // A lockfile that matches `liyana.toml` is no drift, from any directory, and
    // `liyana lock` finds the project from a subdirectory.
    expect_ok("app/src", &["lock"]);
    assert!(app.join("liyana.lock").exists());
    assert!(!app.join("src/liyana.lock").exists());
    for (cwd, path) in relative_entry_forms(&app) {
        expect_ok(cwd, &["check", &path]);
        expect_ok(cwd, &["check", &path, "--offline"]);
    }
}

#[test]
fn commands_with_an_entry_path_find_the_project_root_from_any_directory() {
    let dir = tempdir().expect("tempdir");
    let app = dir.path().join("app");
    write_relative_entry_project(&app);
    fs::write(
        app.join("src/helper_test.liy"),
        "module app.helper_test;\n\nimport util.helper;\n\n#[test]\nfn doubles() -> () {\n    assert_eq(helper.twice(4), 8);\n}\n",
    )
    .expect("write test source");
    let out_dir = dir.path().join("out");
    fs::create_dir_all(&out_dir).expect("mkdir out");
    let out_arg = |name: &str| out_dir.join(name).to_string_lossy().to_string();

    for (cwd, path) in [
        ("app", "src/main.liy"),
        ("app/src", "main.liy"),
        ("app/lib", "../src/main.liy"),
    ] {
        let cwd_path = dir.path().join(cwd);
        let ok = |args: &[&str]| {
            let out = run_aic_in_dir(&cwd_path, args);
            assert_eq!(out.status.code(), Some(0), "({cwd}) {args:?}: {out:?}");
            String::from_utf8_lossy(&out.stdout).to_string()
        };

        assert_eq!(ok(&["run", path]), "42\n");
        let (exe, manifest) = (out_arg("app.bin"), out_arg("build.json"));
        ok(&["build", path, "-o", &exe, "--manifest", &manifest]);
        let manifest: Value =
            serde_json::from_str(&fs::read_to_string(&manifest).expect("read build manifest"))
                .expect("build manifest json");
        assert_eq!(
            manifest["input_path"], "../app/src/main.liy",
            "({cwd}) {path}"
        );

        ok(&["ir", path]);
        ok(&["ast", "--json", path]);
        ok(&["diag", path]);
        ok(&["diag", "apply-fixes", "--dry-run", path]);
        ok(&["suggest-effects", path]);
        ok(&["suggest-contracts", "--json", path]);
        ok(&["impact", "main", path]);
        ok(&["metrics", path]);
        ok(&["fmt", "--check", path]);
        ok(&["doc", path, "-o", &out_arg("docs")]);

        let coverage: Value =
            serde_json::from_str(&ok(&["coverage", path])).expect("coverage json");
        // The test of the package runs, and it does not call `main`.
        assert_eq!(coverage["tests"]["passed"], 1, "{coverage:#}");
        assert_eq!(coverage["summary"]["coverage_pct"], 0.0, "{coverage:#}");
    }

    // Test runs compile a copy of each test file inside the project's cache.
    for (cwd, path) in [("app", "src"), ("app/src", "."), ("", "app")] {
        let out = run_aic_in_dir(&dir.path().join(cwd), &["test", path]);
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        assert_eq!(out.status.code(), Some(0), "({cwd}) {path}: {out:?}");
        assert!(stdout.contains("total=1 passed=1 failed=0"), "{stdout}");
    }

    // `--project` keeps its written form in the JSON output.
    for (cwd, project, root) in [
        ("app", ".", "."),
        ("app", "src/main.liy", "."),
        ("app/src", ".", ".."),
        ("app/src", "main.liy", ".."),
        ("", "app", "app"),
    ] {
        let out = run_aic_in_dir(
            &dir.path().join(cwd),
            &[
                "validate-call",
                "util.helper.twice",
                "--arg",
                "Int",
                "--project",
                project,
            ],
        );
        assert_eq!(out.status.code(), Some(0), "({cwd}) {project}: {out:?}");
        let response: Value = serde_json::from_slice(&out.stdout).expect("validate-call json");
        assert_eq!(response["project_root"], root, "({cwd}) {project}");
    }
}

#[test]
fn relative_entry_paths_keep_the_path_form_of_diagnostics() {
    let dir = tempdir().expect("tempdir");
    let app = dir.path().join("app");
    write_relative_entry_project(&app);
    let real = canonical_slash(&app);

    let files_of = |cwd: &str, args: &[&str], code: &str| -> Vec<String> {
        let out = run_aic_in_dir(&dir.path().join(cwd), args);
        assert_eq!(out.status.code(), Some(1), "({cwd}) {args:?}: {out:?}");
        let diagnostics: Vec<Value> =
            serde_json::from_slice(&out.stdout).expect("diagnostics json");
        diagnostics
            .iter()
            .filter(|diag| diag["code"] == code)
            .map(|diag| diag["spans"][0]["file"].as_str().expect("file").to_string())
            .collect()
    };

    // Source files are named by their real path, for every path form.
    let broken = format!("{real}/lib/broken.liy");
    for (cwd, path) in [
        ("app", "lib/broken.liy"),
        ("app", "./lib/broken.liy"),
        ("app/lib", "broken.liy"),
        ("app/src", "../lib/broken.liy"),
        ("", "app/lib/broken.liy"),
    ] {
        assert_eq!(
            files_of(cwd, &["check", path, "--json"], "E2100"),
            std::slice::from_ref(&broken),
            "({cwd}) {path}"
        );
    }

    // Lockfile diagnostics are relative for an entry path that is written from
    // the project root, and real paths otherwise.
    let lock = run_aic_in_dir(&app, &["lock"]);
    assert_eq!(lock.status.code(), Some(0), "{lock:?}");
    fs::write(
        app.join("deps/base/src/main.liy"),
        "module base.main;\n\npub fn half() -> Int {\n    22\n}\n",
    )
    .expect("change dependency");
    for (cwd, path, prefix) in [
        ("app", "src/main.liy", String::new()),
        ("app", "./src/main.liy", format!("{real}/")),
        ("app", ".", format!("{real}/")),
        ("app/src", "main.liy", format!("{real}/")),
        ("", "app/src/main.liy", format!("{real}/")),
    ] {
        let args = ["check", path, "--json"];
        assert_eq!(
            files_of(cwd, &args, "E2106"),
            [format!("{prefix}liyana.lock")]
        );
        assert_eq!(
            files_of(cwd, &args, "E2107"),
            [format!("{prefix}deps/base")]
        );
    }

    fs::write(app.join("liyana.toml"), "[package]\nname = rel_entry\n").expect("break manifest");
    for (cwd, path, shown) in [
        ("app", "src/main.liy", "liyana.toml".to_string()),
        ("app/src", "main.liy", format!("{real}/liyana.toml")),
    ] {
        assert_eq!(files_of(cwd, &["check", path, "--json"], "E2128"), [shown]);
    }
}

#[test]
fn entry_paths_outside_a_project_and_missing_entries_are_unchanged() {
    let dir = tempdir().expect("tempdir");
    let app = dir.path().join("app");
    write_relative_entry_project(&app);
    let loose = dir.path().join("loose");
    fs::create_dir_all(loose.join("sub")).expect("mkdir loose");
    fs::write(
        loose.join("tool.liy"),
        "import other.thing;\n\nfn main() -> Int {\n    other.thing.zero()\n}\n",
    )
    .expect("write loose entry");
    fs::write(
        loose.join("sub/part.liy"),
        "module other.thing;\n\npub fn zero() -> Int {\n    0\n}\n",
    )
    .expect("write loose module");

    // Without `liyana.toml` the root is the directory of the entry file. A path
    // that leaves a project with `..` does not belong to that project.
    for (cwd, path) in [
        ("loose", "tool.liy"),
        ("loose", "./tool.liy"),
        ("loose/sub", "../tool.liy"),
        ("", "loose/tool.liy"),
        ("app/src", "../../loose/tool.liy"),
        ("app", "src/../../loose/tool.liy"),
    ] {
        let out = run_aic_in_dir(&dir.path().join(cwd), &["check", path]);
        assert_eq!(out.status.code(), Some(0), "({cwd}) {path}: {out:?}");
    }

    for (cwd, path) in [
        ("app", "src/nope.liy"),
        ("app", "nope/nope.liy"),
        ("app/src", "nope.liy"),
        ("app/src", "../nope.liy"),
        ("loose", "nope.liy"),
        ("loose", "src/main.liy"),
    ] {
        let out = run_aic_in_dir(&dir.path().join(cwd), &["check", path]);
        assert_eq!(out.status.code(), Some(1), "({cwd}) {path}: {out:?}");
        let error = format!("error[E2131]: there is no file or folder `{path}`\n");
        assert!(
            String::from_utf8_lossy(&out.stdout).starts_with(&error),
            "({cwd}) {path}: {out:?}"
        );
    }
}

#[test]
fn workspace_members_are_found_from_a_subdirectory() {
    let dir = tempdir().expect("tempdir");
    // The workspace sits inside another project, which must not take its place.
    let outer = dir.path().join("app");
    write_relative_entry_project(&outer);
    let root = outer.join("ws");
    let member = root.join("packages/member");
    let library = root.join("packages/library");
    for package in [&member, &library] {
        fs::create_dir_all(package.join("src")).expect("mkdir member");
    }
    fs::write(
        root.join("liyana.workspace.toml"),
        "[workspace]\nmembers = [\"packages/member\", \"packages/library\"]\n",
    )
    .expect("write workspace");
    fs::write(
        member.join("liyana.toml"),
        "[package]\nname = \"member\"\nmain = \"src/main.liy\"\n\n[dependencies]\nlibrary = { path = \"../library\" }\n",
    )
    .expect("write member manifest");
    fs::write(
        library.join("liyana.toml"),
        "[package]\nname = \"library\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write library manifest");
    fs::write(
        library.join("src/main.liy"),
        "module library.main;\n\npub fn zero() -> Int {\n    0\n}\n",
    )
    .expect("write library source");
    fs::write(
        member.join("src/main.liy"),
        "module member.main;\n\nimport library.main;\n\nfn main() -> Int {\n    library.main.zero()\n}\n",
    )
    .expect("write member source");

    // `liyana lock` in the workspace root locks the workspace, and in a member's
    // subdirectory it writes the same workspace lockfile.
    for cwd in [root.clone(), member.join("src")] {
        let lock = run_aic_in_dir(&cwd, &["lock"]);
        assert_eq!(lock.status.code(), Some(0), "{lock:?}");
        assert!(root.join("liyana.lock").exists());
        assert!(!outer.join("liyana.lock").exists());
        assert!(!member.join("liyana.lock").exists());
        fs::remove_file(root.join("liyana.lock")).expect("remove lockfile");
    }

    let lock = run_aic_in_dir(&root, &["lock"]);
    assert_eq!(lock.status.code(), Some(0), "{lock:?}");
    fs::write(
        library.join("src/main.liy"),
        "module library.main;\n\npub fn zero() -> Int {\n    1 - 1\n}\n",
    )
    .expect("change library source");
    // The default entry path uses the workspace lockfile like the others.
    for (cwd, args) in [
        (member.clone(), vec!["check", "--json"]),
        (member.clone(), vec!["check", "./src/main.liy", "--json"]),
        (member.join("src"), vec!["check", "main.liy", "--json"]),
        (root.clone(), vec!["check", "packages/member", "--json"]),
    ] {
        let out = run_aic_in_dir(&cwd, &args);
        let drift = expect_package_diagnostic(&out, "E2106");
        assert_eq!(
            drift["spans"][0]["file"],
            format!("{}/liyana.lock", canonical_slash(&root)),
            "{args:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn symlinked_entry_paths_use_the_written_path_before_the_real_one() {
    use std::os::unix::fs::symlink;

    let dir = tempdir().expect("tempdir");
    let app = dir.path().join("app");
    write_relative_entry_project(&app);
    symlink(app.join("src"), dir.path().join("src_link")).expect("link src");
    symlink(app.join("src/main.liy"), dir.path().join("main_link.liy")).expect("link entry");

    // A second project gets its sources through a link to a shared directory.
    let linked = dir.path().join("linked");
    fs::create_dir_all(linked.join("lib")).expect("mkdir linked project");
    fs::create_dir_all(dir.path().join("shared")).expect("mkdir shared");
    fs::write(linked.join("liyana.toml"), "[package]\nname = \"linked\"\n")
        .expect("write manifest");
    fs::copy(app.join("lib/helper.liy"), linked.join("lib/helper.liy")).expect("copy helper");
    fs::copy(
        app.join("src/nested/inner.liy"),
        dir.path().join("shared/main.liy"),
    )
    .expect("copy entry");
    symlink(dir.path().join("shared"), linked.join("src")).expect("link shared sources");

    let absolute = |path: &str| dir.path().join(path).to_string_lossy().to_string();
    for (cwd, path) in [
        // Outside every project as written: the real path decides.
        ("", "src_link/main.liy".to_string()),
        ("", absolute("src_link/main.liy")),
        ("src_link", "main.liy".to_string()),
        ("", "main_link.liy".to_string()),
        // Inside a project as written: that project wins.
        ("linked", "src/main.liy".to_string()),
        ("linked", ".".to_string()),
        ("linked/lib", "../src/main.liy".to_string()),
        ("", absolute("linked/src/main.liy")),
    ] {
        let out = run_aic_in_dir(&dir.path().join(cwd), &["check", &path]);
        assert_eq!(out.status.code(), Some(0), "({cwd}) {path}: {out:?}");
    }
}

#[test]
fn daemon_tracks_project_files_for_a_relative_entry_path() {
    let dir = tempdir().expect("tempdir");
    let app = dir.path().join("app");
    write_relative_entry_project(&app);

    let mut daemon = DaemonHarness::spawn(&app.join("src"));
    let mut check = |id: u32| {
        daemon.request(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "check",
            "params": { "input": "main.liy" }
        }))["result"]
            .clone()
    };
    let first = check(1);
    assert_eq!(first["has_errors"], false, "{first:#}");
    assert_eq!(check(2)["cache_hit"], true);

    fs::write(app.join("lib/helper.liy"), "module util.helper;\n").expect("empty helper");
    let changed = check(3);
    assert_eq!(changed["cache_hit"], false, "{changed:#}");
    assert_eq!(changed["has_errors"], true, "{changed:#}");
    daemon.shutdown();
}

/// The parameter modes in a JSON record, as `name mode value`.
fn mode_list(record: &Value) -> Vec<String> {
    record["parameters"]
        .as_array()
        .unwrap_or_else(|| panic!("no parameter modes: {record:#}"))
        .iter()
        .map(|param| {
            let text = |key: &str| param[key].as_str().unwrap_or("?").to_string();
            format!("{} {} {}", text("name"), text("mode"), text("value"))
        })
        .collect()
}

#[test]
fn tools_show_which_parameters_a_function_takes() {
    let project = tempdir().expect("tempdir");
    fs::create_dir_all(project.path().join("src")).expect("mkdir src");
    fs::write(
        project.path().join("liyana.toml"),
        "[package]\nname = \"modes_fixture\"\nmain = \"src/main.liy\"\n",
    )
    .expect("write manifest");
    fs::write(
        project.path().join("src/main.liy"),
        r#"module demo.modes;
import std.map;
import std.string;

struct User { name: String }

fn finish(m: Map[String, Int], n: Int) -> Int { map.close_map(m); n }
fn count(m: Map[String, Int]) -> Int { map.size(m) }
fn make(name: String) -> User { User { name: name } }
fn main() -> Int {
    let m: Map[String, Int] = map.new_map();
    count(m) + finish(m, 0) + string.len(make("").name)
}
"#,
    )
    .expect("write source");
    let std_root = repo_root().join("std").to_string_lossy().to_string();
    let run = |args: &[&str]| {
        let output =
            run_aic_in_dir_with_env(project.path(), args, &[("LIYANA_STD_ROOT", &std_root)]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("utf-8")
    };
    let json = |args: &[&str]| -> Value { serde_json::from_str(&run(args)).expect("json") };

    let close = json(&["context", "--for", "function", "map.close_map", "--json"]);
    assert_eq!(close["target"]["module"], "std.map");
    assert_eq!(mode_list(&close["target"]), ["m takes unique"]);
    let size = json(&["context", "--for", "function", "map.size", "--json"]);
    assert_eq!(mode_list(&size["target"]), ["m borrows unique"]);
    let finish = ["context", "--project", "src/main.liy", "--for", "function"];
    let finish = run(&[&finish[..], &["finish"]].concat());
    assert!(finish.contains("[d1] demo.modes.main"), "{finish}");
    let text = run(&["context", "--for", "function", "map.close_map"]);
    assert!(
        text.contains("  m takes: the caller loses the value"),
        "{text}"
    );
    let sender = json(&["context", "--for", "function", "close_sender", "--json"]);
    assert_eq!(sender["target"]["parameters"][0]["uses_up"], true);
    let sender = run(&["context", "--for", "function", "close_sender"]);
    assert!(
        sender.contains("  tx uses up: the caller cannot use the value afterwards"),
        "{sender}"
    );
    let insert = json(&["context", "--for", "function", "map.insert", "--json"]);
    assert_eq!(insert["target"]["parameters"][0]["mode"], "takes");
    assert_eq!(
        insert["target"]["parameters"][0]["only_if_result_kept"],
        true
    );

    let expected = [
        ("finish", vec!["m takes unique"]),
        ("count", vec!["m borrows unique"]),
        ("make", vec!["name takes data"]),
        ("main", vec![]),
    ];
    run(&["doc", "src/main.liy", "--output", "docs"]);
    let api: Value = serde_json::from_str(
        &fs::read_to_string(project.path().join("docs/api.json")).expect("read api.json"),
    )
    .expect("api json");
    let symbols = json(&["symbols", "--json"]);
    let modules = api["modules"].as_array().expect("modules");
    let documented = modules
        .iter()
        .find(|module| module["module"] == "demo.modes")
        .expect("demo.modes")["items"]
        .as_array()
        .expect("items");
    for (name, modes) in expected {
        let query = json(&["query", "--kind", "function", "--name", name, "--json"]);
        assert_eq!(mode_list(&query["symbols"][0]), modes, "query {name}");
        let symbol = symbols["symbols"]
            .as_array()
            .expect("symbols")
            .iter()
            .find(|symbol| symbol["name"] == name)
            .expect("symbol");
        assert_eq!(mode_list(symbol), modes, "symbols {name}");
        let item = documented
            .iter()
            .find(|item| item["name"] == name)
            .expect("documented item");
        if modes.is_empty() {
            assert!(item["parameters"].is_null(), "doc {name}");
        } else {
            assert_eq!(mode_list(item), modes, "doc {name}");
        }
    }
    let markdown = fs::read_to_string(project.path().join("docs/index.md")).expect("index.md");
    assert!(
        markdown.contains("- Parameter `m` takes: the caller loses the value"),
        "{markdown}"
    );
}

#[test]
fn a_lost_value_names_the_file_of_the_called_function_in_text_and_json() {
    let project = tempdir().expect("tempdir");
    let source = project.path().join("main.liy");
    fs::write(
        &source,
        "import std.map;\nfn main() -> Int { let m: Map[String, Int] = map.new_map(); map.close_map(m); map.size(m) }\n",
    )
    .expect("write source");
    let source = source.to_string_lossy().to_string();
    let std_root = repo_root().join("std");
    let env = std_root.to_string_lossy().to_string();
    let env = [("LIYANA_STD_ROOT", env.as_str())];

    let json = run_aic_with_env(&["check", &source, "--json"], &env);
    assert_eq!(json.status.code(), Some(1));
    let found: Value = serde_json::from_slice(&json.stdout).expect("diagnostics");
    assert_eq!(found[0]["code"], "E1277");
    let span = &found[0]["spans"][2];
    assert_eq!(
        span["label"],
        "'close_map' passes 'm' to 'aic_map_close_intrinsic' here, which takes it over"
    );
    let file = span["file"].as_str().expect("file");
    assert_eq!(
        canonical_slash(std::path::Path::new(file)),
        canonical_slash(&std_root.join("map.liy"))
    );
    let map = fs::read_to_string(std_root.join("map.liy")).expect("map.liy");
    let start = span["start"].as_u64().expect("start") as usize;
    let end = span["end"].as_u64().expect("end") as usize;
    assert_eq!(&map[start..end], "m");
    let line = map[..start].lines().count();

    let text = run_aic_with_env(&["check", &source], &env);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&text.stdout),
        String::from_utf8_lossy(&text.stderr)
    );
    assert!(text.contains(&format!("map.liy:{line}:")), "{text}");
    assert!(text.contains("'close_map' passes 'm' to"), "{text}");
}

#[test]
fn std_compat_reports_what_programs_can_no_longer_use() {
    let dir = tempdir().expect("tempdir");
    let std_root = dir.path().join("std");
    fs::create_dir_all(&std_root).expect("mkdir std");
    let root = std_root.to_string_lossy().to_string();
    let run = |args: &[&str]| run_aic_with_env(args, &[("LIYANA_STD_ROOT", &root)]);
    let module = |modifier: &str| {
        let text = format!(
            "module std.lease;\n{modifier}struct Lease {{ {modifier}id: Int }}\nimpl Lease {{ {modifier}fn number(self) -> Int {{ self.id }} }}\n{modifier}fn lease() -> Lease {{ Lease {{ id: 1 }} }}\n"
        );
        fs::write(std_root.join("lease.liy"), text).expect("write std module");
    };
    let baseline = |name: &str| {
        let path = dir.path().join(name);
        fs::write(&path, run(&["std-compat"]).stdout).expect("write baseline");
        path.to_string_lossy().to_string()
    };
    let check = |baseline: &str| {
        let output = run(&["std-compat", "--check", "--baseline", baseline]);
        let mut text = String::from_utf8_lossy(&output.stdout).to_string();
        text += &String::from_utf8_lossy(&output.stderr);
        (output.status.code(), text)
    };

    module("");
    let open = baseline("open.json");
    module("pub ");
    assert_eq!(
        check(&open),
        (
            Some(0),
            "std compatibility check: ok (0 additions)\n".to_string()
        ),
        "an item of std without a modifier is public"
    );

    module("pub(crate) ");
    let closed = baseline("closed.json");
    let (code, text) = check(&open);
    assert_eq!(code, Some(1), "{text}");
    for of in [
        "visibility changed from `pub` to `pub(crate)`: std.lease lease() -> Lease",
        "visibility changed from `pub` to `pub(crate)`: std.lease Lease::number(self: ",
        "visibility changed from `pub` to `pub(crate)`: std.lease Lease { id: Int }",
        "visibility of 'id' changed from `pub` to `pub(crate)`: std.lease Lease { id: Int }",
    ] {
        assert!(text.contains(of), "{of}\n{text}");
    }

    module("");
    let (code, text) = check(&closed);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(text.matches("compatible: visibility").count(), 4, "{text}");
}

#[test]
fn std_compat_reports_a_parameter_that_is_taken_now() {
    let dir = tempdir().expect("tempdir");
    let std_root = dir.path().join("std");
    fs::create_dir_all(&std_root).expect("mkdir std");
    let module = |number: &str| {
        let text = format!(
            "module std.lease;\ntrait Drop[T] {{ fn drop(self: T) -> (); }}\nstruct Lease {{ id: Int }}\nimpl Drop[Lease] {{ fn drop(self: Lease) -> () {{ () }} }}\nfn number(lease: Lease) -> Int {{ {number} }}\n"
        );
        fs::write(std_root.join("lease.liy"), text).expect("write std module");
    };
    const READS: &str = "lease.id";
    const TAKES: &str = "let read = || -> Int { lease.id }; read()";
    let root = std_root.to_string_lossy().to_string();
    let run = |args: &[&str]| run_aic_with_env(args, &[("LIYANA_STD_ROOT", &root)]);
    let baseline = |name: &str| {
        let path = dir.path().join(name);
        fs::write(&path, run(&["std-compat"]).stdout).expect("write baseline");
        path.to_string_lossy().to_string()
    };
    let check = |baseline: &str| {
        let output = run(&["std-compat", "--check", "--baseline", baseline]);
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        (output.status.code(), text)
    };

    module(READS);
    let reads = baseline("reads.json");
    assert_eq!(check(&reads).0, Some(0));
    module(TAKES);
    let takes = baseline("takes.json");

    let (code, text) = check(&reads);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("E6002"), "{text}");
    assert!(
        text.contains("mode of 'lease' changed from \"borrows\" to \"takes\": std.lease number"),
        "{text}"
    );

    module(READS);
    let (code, text) = check(&takes);
    assert_eq!(
        code,
        Some(0),
        "a function may take less than before: {text}"
    );

    // A baseline of the first schema version has no modes.
    let mut old: Value =
        serde_json::from_str(&fs::read_to_string(&reads).expect("read baseline")).expect("json");
    assert_eq!(old["schema_version"], 6);
    old["schema_version"] = 1.into();
    for symbol in old["symbols"].as_array_mut().expect("symbols") {
        symbol.as_object_mut().expect("symbol").remove("modes");
    }
    fs::write(&reads, old.to_string()).expect("write old baseline");
    module(TAKES);
    let (code, text) = check(&reads);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("no parameter modes"), "{text}");
}

/// The compiler knew the attributes of a web framework before #553.
#[test]
fn the_compiler_has_no_web_framework() {
    let help = run_aic(&["--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert!(!String::from_utf8_lossy(&help.stdout).contains("web-gen"));
    let command = run_aic(&["web-gen", "src/main.liy"]);
    assert_eq!(command.status.code(), Some(2), "{command:?}");
    let error = String::from_utf8_lossy(&command.stderr);
    assert!(
        error.contains("unrecognized subcommand 'web-gen'"),
        "{error}"
    );

    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("plain.liy");
    let source = "module demo.plain;\n\nimport std.io;\n\n#[get(\"/hello\")]\nfn hello() -> Int { 1 }\n\nfn main() -> Int effects { io } capabilities { io } {\n    println_int(hello());\n    0\n}\n";
    fs::write(&path, source).expect("write source");
    for command in ["check", "build"] {
        let out = run_aic(&[command, &path.to_string_lossy()]);
        assert_eq!(out.status.code(), Some(1), "{command}: {out:?}");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            text.contains("error[E1376]: unknown attribute `#[get]`"),
            "{text}"
        );
        assert_eq!(text.matches("error[").count(), 1, "{command}: {text}");
    }
}
