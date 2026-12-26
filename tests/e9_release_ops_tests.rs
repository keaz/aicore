use std::fs;
use std::path::PathBuf;
use std::process::Command;

use aicore::telemetry::read_events;
use tempfile::tempdir;

mod support;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn run_aic(args: &[&str]) -> std::process::Output {
    Command::new(support::aic())
        .args(args)
        .current_dir(repo_root())
        .output()
        .expect("run aic")
}

fn run_aic_in_dir(cwd: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(support::aic())
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("run aic in dir")
}

fn run_aic_with_env(args: &[&str], key: &str, value: &str) -> std::process::Output {
    Command::new(support::aic())
        .args(args)
        .current_dir(repo_root())
        .env(key, value)
        .output()
        .expect("run aic")
}

fn run_aic_with_envs(args: &[&str], envs: &[(&str, &str)]) -> std::process::Output {
    let mut command = Command::new(support::aic());
    command.args(args).current_dir(repo_root());
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("run aic")
}

fn first_sandbox_violation(stderr: &[u8]) -> serde_json::Value {
    let text = String::from_utf8_lossy(stderr);
    let line = text
        .lines()
        .find(|line| line.contains("\"sandbox_policy_violation\""))
        .unwrap_or_else(|| panic!("missing sandbox violation json in stderr: {text}"));
    serde_json::from_str::<serde_json::Value>(line).expect("parse sandbox violation json line")
}

fn write_selfhost_mode_fixture(root: &std::path::Path) -> (PathBuf, PathBuf) {
    let bootstrap = root.join("bootstrap.json");
    let provenance = root.join("provenance.json");
    fs::write(
        &bootstrap,
        serde_json::to_string_pretty(&serde_json::json!({
            "format": "aicore-selfhost-bootstrap-v1",
            "status": "supported-ready",
            "ready": true,
            "reproducibility": { "matches": true },
            "performance": {
                "ok": true,
                "budget_source": { "overrides": {} }
            }
        }))
        .expect("bootstrap json"),
    )
    .expect("write bootstrap fixture");
    fs::write(
        &provenance,
        serde_json::to_string_pretty(&serde_json::json!({
            "format": "aicore-selfhost-release-provenance-v1",
            "validation": {
                "bootstrap_ready": true,
                "bootstrap_status": "supported-ready",
                "budget_overrides": {},
                "parity_ok": true,
                "performance_ok": true,
                "stage_matrix_ok": true
            },
            "canonical_artifact": {
                "path": "target/selfhost-release/aicore-selfhost-compiler-test",
                "sha256": "sha256:0000000000000000000000000000000000000000000000000000000000000000"
            },
            "source": {
                "commit": "0123456789abcdef0123456789abcdef01234567",
                "worktree_dirty": false
            }
        }))
        .expect("provenance json"),
    )
    .expect("write provenance fixture");
    (bootstrap, provenance)
}

#[cfg(unix)]
fn write_fake_selfhost_compiler(root: &std::path::Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let compiler = root.join("fake-aic-selfhost");
    fs::write(
        &compiler,
        r#"#!/usr/bin/env sh
set -eu
out=""
while [ "$#" -gt 0 ]; do
  if [ "$1" = "-o" ]; then
    shift
    out="$1"
  fi
  shift || true
done
if [ -z "$out" ]; then
  echo "missing -o" >&2
  exit 64
fi
mkdir -p "$(dirname "$out")"
printf 'fake self-host compiler artifact\n' > "$out"
"#,
    )
    .expect("write fake compiler");
    let mut permissions = fs::metadata(&compiler)
        .expect("fake compiler metadata")
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&compiler, permissions).expect("chmod fake compiler");
    compiler
}

#[test]
fn build_compiler_mode_fallback_uses_rust_reference_path() {
    let dir = tempdir().expect("tempdir");
    let output = dir.path().join("fallback-hello");
    let manifest = dir.path().join("fallback-build.json");
    let output_arg = output.to_string_lossy().to_string();
    let manifest_arg = manifest.to_string_lossy().to_string();
    let result = run_aic_with_env(
        &[
            "build",
            "examples/e5/hello_int.aic",
            "-o",
            &output_arg,
            "--manifest",
            &manifest_arg,
        ],
        "AIC_COMPILER_MODE",
        "fallback",
    );
    assert_eq!(
        result.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(output.is_file(), "fallback build did not create artifact");
    assert!(
        manifest.is_file(),
        "fallback build manifest was not written"
    );
}

/// The self-host compiler is a demonstrator, and no choice for programs (#563).
#[cfg(unix)]
#[test]
fn build_refuses_the_selfhost_compiler_for_programs() {
    let dir = tempdir().expect("tempdir");
    let (bootstrap, provenance) = write_selfhost_mode_fixture(dir.path());
    let fake_compiler = write_fake_selfhost_compiler(dir.path());
    let output = dir.path().join("hello");
    let output_arg = output.to_string_lossy().to_string();
    let bootstrap_arg = bootstrap.to_string_lossy().to_string();
    let provenance_arg = provenance.to_string_lossy().to_string();
    let fake_arg = fake_compiler.to_string_lossy().to_string();
    let build = |input: &str, mode: &str| {
        run_aic_with_envs(
            &["build", input, "-o", &output_arg],
            &[
                ("AIC_COMPILER_MODE", mode),
                ("AIC_SELFHOST_COMPILER", &fake_arg),
                ("AIC_SELFHOST_BOOTSTRAP_REPORT", &bootstrap_arg),
                ("AIC_SELFHOST_PROVENANCE", &provenance_arg),
            ],
        )
    };

    let hello = "examples/e5/hello_int.aic";
    for mode in ["selfhost", "supported", "default"] {
        for input in [hello, "compiler/aic/../../examples/e5/hello_int.aic"] {
            let result = build(input, mode);
            let stderr = String::from_utf8_lossy(&result.stderr);
            assert_eq!(result.status.code(), Some(2), "{mode} {input}: {stderr}");
            assert!(
                stderr.contains("not a compiler for programs"),
                "{mode} {input}: {stderr}"
            );
            assert!(!output.exists(), "{mode} {input}");
        }
    }

    let compiler = build("compiler/aic/libs/lexer", "supported");
    let stderr = String::from_utf8_lossy(&compiler.stderr);
    assert_eq!(compiler.status.code(), Some(0), "{stderr}");
    fs::remove_file(&output).expect("remove artifact");

    let experimental = build(hello, "experimental");
    let stderr = String::from_utf8_lossy(&experimental.stderr);
    assert_eq!(experimental.status.code(), Some(0), "{stderr}");
    assert!(
        stderr.contains("its programs can give wrong results"),
        "{stderr}"
    );

    let help = run_aic(&["build", "--help"]);
    let help = String::from_utf8_lossy(&help.stdout).to_string();
    assert!(
        help.contains("Only for the maintainers of AICore"),
        "{help}"
    );
}

#[cfg(unix)]
#[test]
fn build_compiler_source_defaults_to_selfhost_when_default_evidence_exists() {
    let dir = tempdir().expect("tempdir");
    let (bootstrap, provenance) = write_selfhost_mode_fixture(dir.path());
    let fake_compiler = write_fake_selfhost_compiler(dir.path());
    let output = dir.path().join("default-aic-selfhost");
    let output_arg = output.to_string_lossy().to_string();
    let bootstrap_arg = bootstrap.to_string_lossy().to_string();
    let provenance_arg = provenance.to_string_lossy().to_string();
    let fake_arg = fake_compiler.to_string_lossy().to_string();

    let result = run_aic_with_envs(
        &[
            "build",
            "compiler/aic/tools/aic_selfhost",
            "-o",
            &output_arg,
        ],
        &[
            ("AIC_SELFHOST_COMPILER", &fake_arg),
            ("AIC_SELFHOST_BOOTSTRAP_REPORT", &bootstrap_arg),
            ("AIC_SELFHOST_PROVENANCE", &provenance_arg),
        ],
    );

    assert_eq!(
        result.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        fs::read_to_string(&output).expect("read default artifact"),
        "fake self-host compiler artifact\n"
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("with self-host compiler"));
}

#[cfg(unix)]
#[test]
fn build_compiler_source_default_blocks_missing_evidence_without_fallback() {
    let dir = tempdir().expect("tempdir");
    let fake_compiler = write_fake_selfhost_compiler(dir.path());
    let output = dir.path().join("default-aic-selfhost");
    let output_arg = output.to_string_lossy().to_string();
    let missing_bootstrap = dir.path().join("missing-bootstrap.json");
    let missing_provenance = dir.path().join("missing-provenance.json");
    let missing_bootstrap_arg = missing_bootstrap.to_string_lossy().to_string();
    let missing_provenance_arg = missing_provenance.to_string_lossy().to_string();
    let fake_arg = fake_compiler.to_string_lossy().to_string();

    let result = run_aic_with_envs(
        &[
            "build",
            "compiler/aic/tools/aic_selfhost",
            "-o",
            &output_arg,
        ],
        &[
            ("AIC_SELFHOST_COMPILER", &fake_arg),
            ("AIC_SELFHOST_BOOTSTRAP_REPORT", &missing_bootstrap_arg),
            ("AIC_SELFHOST_PROVENANCE", &missing_provenance_arg),
        ],
    );

    assert_eq!(result.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("self-host compiler mode check failed"));
    assert!(stderr.contains("make selfhost-bootstrap"));
    assert!(!output.exists(), "default build should not write artifact");
}

#[test]
fn release_workflow_declares_cross_platform_matrix_and_verification_steps() {
    let workflow = fs::read_to_string(repo_root().join(".github/workflows/release.yml"))
        .expect("read release workflow");
    for token in [
        "ubuntu-latest",
        "macos-latest",
        "windows-latest",
        "scripts/release/release_files.py pack",
        "actions/attest@",
        "scripts/release/check_download.sh release",
        "Release Self-Host Bootstrap",
        "make selfhost-bootstrap",
        "make selfhost-release-provenance",
        "make selfhost-default-build-check",
        "scripts/release/release_ops.py",
    ] {
        assert!(
            workflow.contains(token),
            "release workflow missing expected token: {token}"
        );
    }
}

#[test]
fn lts_policy_docs_and_workflow_gates_are_wired() {
    let matrix_path = repo_root().join("docs/release/compatibility-matrix.json");
    let matrix_raw = fs::read_to_string(&matrix_path).expect("read compatibility matrix");
    let matrix: serde_json::Value = serde_json::from_str(&matrix_raw).expect("matrix json");
    assert_eq!(matrix["schema_version"], 2);
    let names = matrix["branches"].as_array().expect("branches");
    let names: Vec<_> = names.iter().map(|branch| &branch["name"]).collect();
    assert_eq!(names, ["main"], "a branch in the matrix has to exist");

    let lts_doc = fs::read_to_string(repo_root().join("docs/release/lts-policy.md"))
        .expect("read lts policy doc");
    assert!(lts_doc.contains("## Supported Versions"));
    assert!(lts_doc.contains("## Corrections for Security Problems"));
    // The promises of the first policy, which nobody could keep.
    for file in [
        "docs/release/lts-policy.md",
        "docs/security-ops/incident-response.md",
        "SECURITY.md",
    ] {
        let raw = fs::read_to_string(repo_root().join(file)).expect("read support document");
        for promise in ["release/0.1", "18 months", "2 days"] {
            assert!(!raw.contains(promise), "{file} promises `{promise}`");
        }
    }
}

#[test]
fn ops_workflows_enforce_release_preflight_and_security_gates() {
    let release = fs::read_to_string(repo_root().join(".github/workflows/release.yml"))
        .expect("read release workflow");
    for token in [
        "release-preflight",
        "make ci",
        "release-packages",
        "./.github/workflows/packages.yml",
        "release-selfhost-bootstrap",
        "make selfhost-bootstrap",
        "make selfhost-release-provenance",
        "make selfhost-default-build-check",
        "target/selfhost-bootstrap/report.json",
        "target/selfhost-release/**",
        "release_ops.py policy",
        "make security-audit",
    ] {
        assert!(
            release.contains(token),
            "release workflow missing preflight token: {token}"
        );
    }

    let security = fs::read_to_string(repo_root().join(".github/workflows/security.yml"))
        .expect("read security workflow");
    for token in [
        "make security-audit",
        "release_ops.py policy",
        "make repro-check",
    ] {
        assert!(
            security.contains(token),
            "security workflow missing gate token: {token}"
        );
    }
}

#[test]
fn ops_agent_runbooks_cover_t1_to_t5_with_tabletop_commands() {
    let root = repo_root();
    let ops_readme =
        fs::read_to_string(root.join("docs/security-ops/README.md")).expect("read ops README");
    for token in ["OPS-T1", "OPS-T2", "OPS-T3", "OPS-T4", "OPS-T5"] {
        assert!(
            ops_readme.contains(token),
            "ops README missing token: {token}"
        );
    }
    for path in [
        "docs/security-ops/release-runbook.md",
        "docs/security-ops/sandbox-operations.md",
        "docs/security-ops/telemetry.md",
        "docs/security-ops/migration.md",
        "docs/security-ops/incident-response.md",
    ] {
        assert!(root.join(path).is_file(), "missing ops runbook: {path}");
    }

    let release_runbook = fs::read_to_string(root.join("docs/security-ops/release-runbook.md"))
        .expect("read release runbook");
    assert!(release_runbook.contains("release_ops.py manifest"));
    assert!(release_runbook.contains("make security-audit"));

    let sandbox_runbook = fs::read_to_string(root.join("docs/security-ops/sandbox-operations.md"))
        .expect("read sandbox runbook");
    assert!(sandbox_runbook.contains("sandbox_policy_violation"));

    let incident = fs::read_to_string(root.join("docs/security-ops/incident-response.md"))
        .expect("read incident runbook");
    assert!(incident.contains("release_ops.py policy"));
    assert!(incident.contains("Migration Rollback Trigger"));

    let migration = run_aic(&[
        "migrate",
        "examples/ops/migration_v1_to_v2",
        "--dry-run",
        "--json",
    ]);
    assert_eq!(migration.status.code(), Some(0));
    let migration_json: serde_json::Value =
        serde_json::from_slice(&migration.stdout).expect("migration json");
    assert_eq!(migration_json["dry_run"], true);
    assert!(migration_json["files_scanned"].as_u64().unwrap_or(0) >= 1);
}

#[test]
fn migrate_dry_run_report_is_deterministic() {
    let dir = tempdir().expect("tempdir");
    let project = dir.path().join("migration_project");
    fs::create_dir_all(project.join("src")).expect("mkdir src");

    fs::write(
        project.join("src/main.aic"),
        r#"module migration.demo;
import std.time;
import std.io;
import std.option;

fn main() -> Int effects { io, time } capabilities { io, time } {
    let stamp = std.time.now();
    let maybe: Option[Int] = null;
    let out = match maybe {
        None => stamp,
        Some(v) => v,
    };
    print_int(out);
    0
}
"#,
    )
    .expect("write source");

    fs::write(
        project.join("legacy_ir.json"),
        r#"{
  "module": null,
  "imports": [],
  "items": [],
  "symbols": [],
  "types": [],
  "span": { "start": 0, "end": 0 }
}"#,
    )
    .expect("write legacy ir");

    let first = run_aic_in_dir(&project, &["migrate", ".", "--dry-run", "--json"]);
    let second = run_aic_in_dir(&project, &["migrate", ".", "--dry-run", "--json"]);
    assert_eq!(first.status.code(), Some(0), "stderr={:?}", first.stderr);
    assert_eq!(second.status.code(), Some(0), "stderr={:?}", second.stderr);
    assert_eq!(
        first.stdout, second.stdout,
        "dry-run report must be deterministic"
    );

    let report: serde_json::Value = serde_json::from_slice(&first.stdout).expect("report json");
    assert_eq!(report["dry_run"], true);
    assert_eq!(report["files_changed"], 2);
    assert_eq!(report["high_risk_edits"], 1);
    assert!(report["edits_planned"].as_u64().unwrap_or(0) >= 3);

    let unchanged_source = fs::read_to_string(project.join("src/main.aic")).expect("read source");
    assert!(unchanged_source.contains("std.time.now()"));
    assert!(unchanged_source.contains("null"));
}

#[test]
fn migrate_apply_updates_files_and_writes_report() {
    let dir = tempdir().expect("tempdir");
    let project = dir.path().join("migration_project");
    fs::create_dir_all(project.join("src")).expect("mkdir src");

    fs::write(
        project.join("src/main.aic"),
        r#"module migration.demo;
import std.time;
import std.io;
import std.option;

fn main() -> Int effects { io, time } capabilities { io, time } {
    let stamp = std.time.now();
    let maybe: Option[Int] = null;
    let out = match maybe {
        None => stamp,
        Some(v) => v,
    };
    print_int(out);
    0
}
"#,
    )
    .expect("write source");

    fs::write(
        project.join("legacy_ir.json"),
        r#"{
  "module": null,
  "imports": [],
  "items": [],
  "symbols": [],
  "types": [],
  "span": { "start": 0, "end": 0 }
}"#,
    )
    .expect("write legacy ir");

    let report_path = project.join("migration-report.json");
    let report_arg = report_path.to_string_lossy().to_string();
    let migrated = run_aic_in_dir(&project, &["migrate", ".", "--report", &report_arg]);
    assert_eq!(
        migrated.status.code(),
        Some(0),
        "stderr={:?}",
        migrated.stderr
    );
    assert!(report_path.is_file(), "expected migration report file");

    let rewritten_source = fs::read_to_string(project.join("src/main.aic")).expect("read source");
    assert!(rewritten_source.contains("std.time.now_ms()"));
    assert!(rewritten_source.contains("None"));
    assert!(!rewritten_source.contains("null"));

    let migrated_ir: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(project.join("legacy_ir.json")).expect("ir"))
            .expect("migrated ir json");
    assert_eq!(migrated_ir["schema_version"], 1);

    let report: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&report_path).expect("report")).expect("json");
    assert_eq!(report["dry_run"], false);
    assert_eq!(report["files_changed"], 2);

    let checked = run_aic_in_dir(&project, &["check", "src/main.aic"]);
    assert_eq!(
        checked.status.code(),
        Some(0),
        "stderr={:?}",
        checked.stderr
    );
}

/// A checkpoint is the way back from a migration, so the migration must not change it.
#[test]
fn migrate_changes_no_file_that_aic_wrote() {
    let dir = tempdir().expect("tempdir");
    let project = dir.path().join("app");
    fs::create_dir_all(project.join("src")).expect("mkdir src");
    fs::write(project.join("aic.toml"), "[package]\nname = \"app\"\n").expect("write manifest");
    let old = "module app.main;\nfn maybe() -> Option[Int] {\n    null\n}\nfn main() -> Int {\n    0\n}\n";
    let new = old.replace("null", "None");
    let source = project.join("src/main.aic");
    fs::write(&source, &new).expect("write source");
    let run = |args: &[&str]| {
        let output = run_aic_in_dir(&project, args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        output.stdout
    };
    run(&["build", "src/main.aic", "-o", "tool.aic"]);
    fs::write(&source, old).expect("write source");
    run(&["checkpoint", "create"]);

    let report = run(&["migrate", ".", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&report).expect("report json");
    let files = report["files"].as_array().expect("files");
    let paths: Vec<_> = files.iter().map(|file| file["path"].clone()).collect();
    assert_eq!(paths, ["src/main.aic"]);
    assert_eq!(fs::read_to_string(&source).expect("read source"), new);

    run(&["checkpoint", "restore", "ckpt-0001"]);
    assert_eq!(fs::read_to_string(&source).expect("read source"), old);
}

#[test]
fn migrate_direct_ir_file_rejects_unsupported_schema_version() {
    let dir = tempdir().expect("tempdir");
    let ir_path = dir.path().join("legacy_ir.json");
    fs::write(
        &ir_path,
        r#"{
  "schema_version": 99,
  "module": null,
  "imports": [],
  "items": [],
  "symbols": [],
  "types": [],
  "span": { "start": 0, "end": 0 }
}"#,
    )
    .expect("write unsupported ir");

    let ir_arg = ir_path.to_string_lossy().to_string();
    let out = run_aic_in_dir(dir.path(), &["migrate", &ir_arg, "--dry-run", "--json"]);
    assert_eq!(out.status.code(), Some(3), "stdout={:?}", out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("unsupported IR schema_version"));
}

#[test]
fn run_custom_sandbox_policy_blocks_multiple_domains_with_machine_readable_errors() {
    let dir = tempdir().expect("tempdir");
    let policy_path = dir.path().join("ops-policy.json");
    fs::write(
        &policy_path,
        r#"{
  "profile": "ops-test",
  "permissions": { "fs": false, "net": false, "proc": false, "time": false }
}"#,
    )
    .expect("write policy");
    let policy_arg = policy_path.to_string_lossy().to_string();

    for (example, expected_domain, expected_operation) in [
        (
            "examples/ops/sandbox_profiles/fs_blocked_demo.aic",
            "fs",
            "read_text",
        ),
        (
            "examples/ops/sandbox_profiles/net_blocked_demo.aic",
            "net",
            "dns_lookup",
        ),
        (
            "examples/ops/sandbox_profiles/proc_blocked_demo.aic",
            "proc",
            "run",
        ),
        (
            "examples/ops/sandbox_profiles/time_blocked_demo.aic",
            "time",
            "parse_rfc3339",
        ),
    ] {
        let out = run_aic(&["run", example, "--sandbox-config", &policy_arg]);
        assert_eq!(out.status.code(), Some(0), "stderr={:?}", out.stderr);
        let violation = first_sandbox_violation(&out.stderr);
        assert_eq!(violation["code"], "sandbox_policy_violation");
        assert_eq!(violation["profile"], "ops-test");
        assert_eq!(violation["domain"], expected_domain);
        assert_eq!(violation["operation"], expected_operation);
    }
}

/// The runtime checks the permissions, and C code calls the system without it.
#[cfg(not(target_os = "windows"))]
#[test]
fn a_policy_that_denies_something_refuses_c_code() {
    let dir = tempdir().expect("tempdir");
    let write = |name: &str, text: &str| {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().expect("folder")).expect("make the folder");
        fs::write(path, text).expect("write the file");
    };
    let unlink = "extern \"C\" fn unlink(path: String) -> Int32 effects { };\n";
    let deletes = "unsafe { unlink(\"kept.txt\") } as Int";
    write(
        "own.aic",
        &format!("{unlink}fn main() -> Int {{ {deletes} }}\n"),
    );
    write("kept.txt", "");
    // The function is in a package that the program uses.
    write(
        "tool/aic.toml",
        "[package]\nname = \"tool\"\nversion = \"0.1.0\"\nmain = \"src/main.aic\"\n",
    );
    write(
        "tool/src/main.aic",
        &format!("module tool.main;\n{unlink}pub fn clean() -> Int {{ {deletes} }}\n"),
    );
    write(
        "app/aic.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.aic\"\n\n[dependencies]\ntool = { path = \"../tool\" }\n",
    );
    write(
        "app/src/main.aic",
        "module app.main;\nimport tool.main;\nfn main() -> Int { main.clean() }\n",
    );
    // An object file and a library can run code before `main` without a declaration.
    write(
        "linked/aic.toml",
        "[package]\nname = \"linked\"\nversion = \"0.1.0\"\nmain = \"src/main.aic\"\n\n[native]\nlibs = [\"c\"]\n",
    );
    write(
        "linked/src/main.aic",
        "module linked.main;\nfn main() -> Int { 0 }\n",
    );
    let policy = |fs: bool, time: bool| {
        format!(
            r#"{{"profile": "test", "permissions": {{"fs": {fs}, "net": true, "proc": true, "time": {time}}}}}"#
        )
    };
    write("closed.json", &policy(false, false));
    write("no-time.json", &policy(true, false));
    write("open.json", &policy(true, true));
    let run = |args: &[&str]| {
        Command::new(support::aic())
            .arg("run")
            .args(args)
            .current_dir(dir.path())
            .env("AIC_STD_ROOT", repo_root().join("std"))
            .output()
            .expect("run aic")
    };

    let function = "the C function `unlink`";
    let cases = [
        ("own.aic", "own.aic:1:1", function),
        ("app/src/main.aic", "tool/src/main.aic:2:1", function),
        (
            "linked/src/main.aic",
            "linked/aic.toml:1:1",
            "the C code that `[native]` links",
        ),
    ];
    for (program, place, what) in cases {
        for (name, denied) in [("closed.json", "`fs`, `time`"), ("no-time.json", "`time`")] {
            for profile in [&[][..], &["--profile"]] {
                let output = run(&[&[program, "--sandbox-config", name], profile].concat());
                assert_eq!(
                    output.status.code(),
                    Some(1),
                    "{program} {name}: {output:?}"
                );
                let text = String::from_utf8_lossy(&output.stdout);
                let message = format!(
                    "error[E5041]: the sandbox `test` denies {denied}, and it cannot stop {what}\n"
                );
                assert!(text.starts_with(&message), "{program} {name}: {text}");
                assert!(text.contains(place), "{program} {name}: {text}");
                assert_eq!(text.matches("error[").count(), 1, "{program}: {text}");
            }
        }
        assert!(dir.path().join("kept.txt").exists(), "{program}");
    }

    // A policy that denies nothing, and no policy, let the program run.
    for args in [
        &["own.aic"][..],
        &["own.aic", "--sandbox-config", "open.json"],
    ] {
        write("kept.txt", "");
        let output = run(args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert!(!dir.path().join("kept.txt").exists(), "{args:?}");
    }
    let output = run(&["linked/src/main.aic", "--sandbox-config", "open.json"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}

#[test]
fn telemetry_schema_contract_is_stable() {
    let schema_path = repo_root().join("docs/security-ops/telemetry.schema.json");
    let raw = fs::read_to_string(schema_path).expect("read telemetry schema");
    let schema: serde_json::Value = serde_json::from_str(&raw).expect("parse telemetry schema");

    assert_eq!(schema["properties"]["schema_version"]["const"], "1.0");
    let required = schema["required"].as_array().expect("required array");
    for field in [
        "schema_version",
        "event_index",
        "timestamp_ms",
        "trace_id",
        "command",
        "kind",
        "attrs",
    ] {
        assert!(
            required.contains(&serde_json::json!(field)),
            "schema required fields missing {field}"
        );
    }
}

#[test]
fn telemetry_trace_id_correlates_runtime_violation_and_event_log() {
    let dir = tempdir().expect("tempdir");
    let policy_path = dir.path().join("policy.json");
    let telemetry_path = dir.path().join("telemetry.jsonl");
    fs::write(
        &policy_path,
        r#"{
  "profile": "telemetry-test",
  "permissions": { "fs": false, "net": true, "proc": true, "time": true }
}"#,
    )
    .expect("write policy");

    let policy_arg = policy_path.to_string_lossy().to_string();
    let telemetry_arg = telemetry_path.to_string_lossy().to_string();
    let trace_id = "trace-ops-123";
    let out = run_aic_with_envs(
        &[
            "run",
            "examples/ops/sandbox_profiles/fs_blocked_demo.aic",
            "--sandbox-config",
            &policy_arg,
        ],
        &[
            ("AIC_TRACE_ID", trace_id),
            ("AIC_TELEMETRY_PATH", telemetry_arg.as_str()),
        ],
    );
    assert_eq!(out.status.code(), Some(0), "stderr={:?}", out.stderr);

    let violation = first_sandbox_violation(&out.stderr);
    assert_eq!(violation["trace_id"], trace_id);

    let events = read_events(&telemetry_path).expect("read telemetry events");
    assert!(!events.is_empty(), "telemetry should contain events");
    assert!(
        events.iter().all(|event| event.trace_id == trace_id),
        "all telemetry events should carry the provided trace id"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn run_supports_ci_sandbox_profile() {
    let out = run_aic(&["run", "examples/option_match.aic", "--sandbox", "ci"]);
    assert_eq!(out.status.code(), Some(0));
}

#[cfg(target_os = "linux")]
#[test]
fn strict_profile_selection_blocks_fs_while_none_allows_it() {
    let strict = run_aic(&[
        "run",
        "examples/ops/sandbox_profiles/fs_blocked_demo.aic",
        "--sandbox",
        "strict",
    ]);
    assert_eq!(strict.status.code(), Some(0), "stderr={:?}", strict.stderr);
    let violation = first_sandbox_violation(&strict.stderr);
    assert_eq!(violation["profile"], "strict");
    assert_eq!(violation["domain"], "fs");

    let none = run_aic(&[
        "run",
        "examples/ops/sandbox_profiles/fs_blocked_demo.aic",
        "--sandbox",
        "none",
    ]);
    assert_eq!(none.status.code(), Some(1), "stderr={:?}", none.stderr);
}

/// The release of `aic` itself is the work of scripts in this repository (#559).
#[test]
fn aic_has_no_command_for_its_own_release() {
    let out = run_aic(&["release", "manifest"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("unrecognized subcommand 'release'"),
        "{stderr}"
    );
    let help = run_aic(&["--help"]);
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(
        !help
            .lines()
            .any(|line| line.split_whitespace().next() == Some("release")),
        "{help}"
    );
}

/// Runs `scripts/release/release_ops.py` and gives its exit code and its output.
fn release_ops(args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new("python3")
        .arg("scripts/release/release_ops.py")
        .args(args)
        .current_dir(repo_root())
        .output()
        .expect("run release_ops.py");
    let text = [out.stdout, out.stderr].concat();
    (
        out.status.code(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

/// The check has to fail with exactly this problem.
fn assert_only_problem(args: &[&str], problem: &str) {
    let (code, text) = release_ops(args);
    assert_eq!(code, Some(1), "{text}");
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains(problem), "{text}");
}

fn copy_from_repo(root: &std::path::Path, name: &str) {
    let target = root.join(name);
    fs::create_dir_all(target.parent().expect("parent")).expect("mkdir");
    fs::copy(repo_root().join(name), target).unwrap_or_else(|error| panic!("{name}: {error}"));
}

/// Changes the text of a file, runs the check, and puts the old text back.
fn with_change(path: PathBuf, change: impl Fn(&str) -> String, check: impl Fn()) {
    let old = fs::read_to_string(&path).expect("read file");
    let new = change(&old);
    assert_ne!(old, new, "{}", path.display());
    fs::write(&path, new).expect("change file");
    check();
    fs::write(&path, old).expect("restore file");
}

#[test]
fn the_source_manifest_has_the_files_that_git_tracks() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path().join("sources");
    fs::create_dir_all(root.join("src")).expect("mkdir");
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&root)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .expect("run git");
        assert!(out.status.success(), "{out:?}");
    };
    fs::write(root.join("README.md"), "hello\n").expect("write");
    fs::write(root.join("src/main.aic"), "fn main() -> Int { 0 }\n").expect("write");
    git(&["init", "-q"]);
    git(&["add", "."]);
    fs::write(root.join("app.o"), "a file of a build").expect("write");

    let paths = ["first.json", "second.json"].map(|name| dir.path().join(name));
    let [first, second] = paths.each_ref().map(|path| path.to_str().expect("path"));
    let root_arg = root.to_str().expect("path");
    for path in [first, second] {
        let args = [
            "manifest",
            "--root",
            root_arg,
            "--output",
            path,
            "--source-date-epoch",
            "42",
        ];
        assert_eq!(release_ops(&args).0, Some(0));
    }
    let text = fs::read_to_string(first).expect("read manifest");
    assert_eq!(text, fs::read_to_string(second).expect("read manifest"));
    let manifest: serde_json::Value = serde_json::from_str(&text).expect("manifest json");
    assert_eq!(manifest["source_date_epoch"], 42);
    assert_eq!(manifest["file_count"], 2);
    assert_eq!(manifest["total_bytes"], 29);
    assert_eq!(manifest["files"][0]["path"], "README.md");
    assert_eq!(manifest["files"][1]["path"], "src/main.aic");

    let verify = ["verify-manifest", "--root", root_arg, "--manifest", first];
    assert_eq!(
        release_ops(&verify),
        (Some(0), "source manifest: ok\n".to_string())
    );
    with_change(
        root.join("README.md"),
        |_| "hallo\n".to_string(),
        || assert_only_problem(&verify, "changed file: README.md"),
    );
    with_change(
        paths[0].clone(),
        |text| text.replace("\"total_bytes\": 29", "\"total_bytes\": 30"),
        || assert_only_problem(&verify, "the totals of the manifest"),
    );
    with_change(
        paths[0].clone(),
        |text| text.replace("\"version\": 1", "\"version\": 2"),
        || assert_only_problem(&verify, "the manifest has version 2, not 1"),
    );
    git(&["add", "app.o"]);
    assert_only_problem(&verify, "unexpected file: app.o");
    git(&["rm", "-q", "--cached", "app.o"]);
    fs::remove_file(root.join("README.md")).expect("remove");
    assert_only_problem(&verify, "missing file: README.md");

    let (code, text) = release_ops(&[
        "manifest",
        "--root",
        dir.path().to_str().expect("path"),
        "--output",
        first,
    ]);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("is no git checkout"), "{text}");
}

#[test]
fn the_sbom_has_the_packages_of_the_lockfile() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("sbom.json");
    let (code, text) = release_ops(&["sbom", "--output", path.to_str().expect("path")]);
    assert_eq!(code, Some(0), "{text}");
    let sbom: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).expect("read sbom")).expect("sbom json");
    assert_eq!(sbom["format"], "aicore-sbom-v1");
    assert_eq!(sbom["root_package"]["name"], "aicore");
    assert_eq!(sbom["root_package"]["version"], env!("CARGO_PKG_VERSION"));

    let lock = fs::read_to_string(repo_root().join("Cargo.lock")).expect("read Cargo.lock");
    let packages = sbom["dependencies"].as_array().expect("packages");
    assert_eq!(packages.len(), lock.matches("[[package]]").count());
    let sha2 = packages
        .iter()
        .find(|package| package["name"] == "sha2")
        .expect("sha2");
    for field in ["version", "source", "checksum"] {
        let value = sha2[field].as_str().expect(field);
        assert!(lock.contains(&format!("{field} = \"{value}\"")), "{value}");
    }
}

#[test]
fn the_release_policy_ties_the_documents_and_workflows_together() {
    assert_eq!(
        release_ops(&["policy"]),
        (Some(0), "release policy: ok\n".to_string())
    );

    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    let check = ["policy", "--root", root.to_str().expect("path")];
    let (code, text) = release_ops(&check);
    assert_eq!(code, Some(1), "{text}");
    let missing: Vec<_> = text
        .lines()
        .map(|line| {
            line.strip_prefix("release policy: missing file: ")
                .expect(line)
        })
        .collect();
    assert!(missing.contains(&"LICENSE-MIT"), "{text}");
    for name in missing {
        copy_from_repo(root, name);
    }
    assert_eq!(release_ops(&check).0, Some(0));

    let table = root.join("docs/release/compatibility-matrix.json");
    let edit = |edit: fn(&mut serde_json::Value), problem: &str| {
        with_change(
            table.clone(),
            |text| {
                let mut table = serde_json::from_str(text).expect("table json");
                edit(&mut table);
                table.to_string()
            },
            || assert_only_problem(&check, problem),
        );
    };
    edit(
        |table| table["schema_version"] = 1.into(),
        "must have schema_version 2",
    );
    edit(
        |table| table["branches"] = serde_json::json!([]),
        "names no branch",
    );
    edit(
        |table| table["branches"][0]["name"] = "release/0.1".into(),
        "lts-policy.md does not name `release/0.1`",
    );
    edit(
        |table| table["branches"][0]["targets"] = serde_json::json!(["plan9-x64"]),
        "lts-policy.md does not name `plan9-x64`",
    );
    edit(
        |table| table["branches"][0]["targets"] = serde_json::json!([]),
        "branch `main` has no `targets`",
    );
    // A promise that nobody could keep.
    edit(
        |table| table["branches"][0]["security_sla_days"] = 2.into(),
        "branch `main` has the unknown promise `security_sla_days`",
    );
    with_change(
        table.clone(),
        |_| "{".to_string(),
        || assert_only_problem(&check, "is no JSON"),
    );

    let workflow = |name: &str| root.join(".github/workflows").join(name);
    for name in ["ci.yml", "release.yml", "security.yml"] {
        with_change(
            workflow(name),
            |text| text.replace("release_ops.py policy", "true"),
            || assert_only_problem(&check, &format!("{name} does not run")),
        );
    }
    with_change(
        workflow("security.yml"),
        |text| text.replace("cron:", "at:"),
        || assert_only_problem(&check, "security.yml has no schedule"),
    );
}

#[test]
fn the_security_audit_finds_each_weak_place() {
    assert_eq!(
        release_ops(&["security-audit"]),
        (Some(0), "security audit: ok\n".to_string())
    );

    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    for name in [
        "docs/security-threat-model.md",
        "src/lib.rs",
        "src/main.rs",
        ".github/workflows/ci.yml",
        ".github/workflows/release.yml",
    ] {
        copy_from_repo(root, name);
    }
    let check = ["security-audit", "--root", root.to_str().expect("path")];
    assert_eq!(release_ops(&check).0, Some(0));
    for (name, old, new, problem) in [
        (
            "docs/security-threat-model.md",
            "## Assets",
            "## Values",
            "has no section `## Assets`",
        ),
        (
            "src/lib.rs",
            "#![deny(unsafe_code)]",
            "// #![deny(unsafe_code)]",
            "src/lib.rs does not have the line",
        ),
        (
            "src/lib.rs",
            "\npub mod ",
            "\n#[allow(unsafe_code)]\npub mod ",
            "src/lib.rs allows `unsafe` code in a place",
        ),
        (
            "src/main.rs",
            "#![forbid(unsafe_code)]",
            "",
            "src/main.rs does not have the line",
        ),
        (
            ".github/workflows/ci.yml",
            "Swatinem/rust-cache@v2",
            "Swatinem/rust-cache@master",
            "ci.yml uses `Swatinem/rust-cache@master`",
        ),
        (
            ".github/workflows/release.yml",
            "concurrency:",
            "parallel:",
            "has no `concurrency:`",
        ),
    ] {
        // Only the first place, so there is one problem.
        with_change(
            root.join(name),
            |text| text.replacen(old, new, 1),
            || assert_only_problem(&check, problem),
        );
    }
    with_change(
        root.join(".github/workflows/ci.yml"),
        |text| format!("{text}\n      - uses: actions/checkout@main\n"),
        || assert_only_problem(&check, "ci.yml uses `actions/checkout@main`"),
    );
}
