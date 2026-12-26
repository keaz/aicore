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
fn release_manifest_generation_and_verification_are_deterministic() {
    let dir = tempdir().expect("tempdir");
    let out1 = dir.path().join("manifest-a.json");
    let out2 = dir.path().join("manifest-b.json");

    let root = repo_root();
    let root_str = root.to_string_lossy().to_string();
    let out1_str = out1.to_string_lossy().to_string();
    let out2_str = out2.to_string_lossy().to_string();

    let first = run_aic(&[
        "release",
        "manifest",
        "--root",
        &root_str,
        "--output",
        &out1_str,
        "--source-date-epoch",
        "1700000000",
    ]);
    assert_eq!(first.status.code(), Some(0));

    let second = run_aic(&[
        "release",
        "manifest",
        "--root",
        &root_str,
        "--output",
        &out2_str,
        "--source-date-epoch",
        "1700000000",
    ]);
    assert_eq!(second.status.code(), Some(0));

    let a = fs::read_to_string(&out1).expect("read manifest a");
    let b = fs::read_to_string(&out2).expect("read manifest b");
    assert_eq!(a, b);

    let verify = run_aic(&[
        "release",
        "verify-manifest",
        "--root",
        &root_str,
        "--manifest",
        &out1_str,
    ]);
    assert_eq!(verify.status.code(), Some(0));
}

#[test]
fn release_selfhost_mode_gate_accepts_supported_and_blocks_unapproved_default() {
    let dir = tempdir().expect("tempdir");
    let (bootstrap, provenance) = write_selfhost_mode_fixture(dir.path());
    let root = dir.path().to_string_lossy().to_string();
    let bootstrap_arg = bootstrap.to_string_lossy().to_string();
    let provenance_arg = provenance.to_string_lossy().to_string();

    let supported = run_aic(&[
        "release",
        "selfhost-mode",
        "--root",
        &root,
        "--mode",
        "supported",
        "--bootstrap-report",
        &bootstrap_arg,
        "--provenance",
        &provenance_arg,
        "--check",
        "--json",
    ]);
    assert_eq!(supported.status.code(), Some(0));
    let supported_json: serde_json::Value =
        serde_json::from_slice(&supported.stdout).expect("supported mode json");
    assert_eq!(supported_json["format"], "aicore-selfhost-compiler-mode-v1");
    assert_eq!(supported_json["requested_mode"], "supported");
    assert_eq!(supported_json["active_compiler"], "aic-selfhost");
    assert_eq!(supported_json["ok"], true);
    assert_eq!(supported_json["default_enabled"], false);

    let default_without_approval = run_aic(&[
        "release",
        "selfhost-mode",
        "--root",
        &root,
        "--mode",
        "default",
        "--bootstrap-report",
        &bootstrap_arg,
        "--provenance",
        &provenance_arg,
        "--check",
        "--json",
    ]);
    assert_eq!(default_without_approval.status.code(), Some(1));
    let default_json: serde_json::Value =
        serde_json::from_slice(&default_without_approval.stdout).expect("default mode json");
    assert_eq!(default_json["requested_mode"], "default");
    assert_eq!(default_json["ok"], false);
    assert!(default_json["problems"]
        .as_array()
        .expect("problems")
        .iter()
        .any(|problem| problem
            .as_str()
            .expect("problem text")
            .contains("explicit approval")));

    let default_with_approval = run_aic(&[
        "release",
        "selfhost-mode",
        "--root",
        &root,
        "--mode",
        "default",
        "--bootstrap-report",
        &bootstrap_arg,
        "--provenance",
        &provenance_arg,
        "--approve-default",
        "--check",
        "--json",
    ]);
    assert_eq!(default_with_approval.status.code(), Some(0));
    let approved_json: serde_json::Value =
        serde_json::from_slice(&default_with_approval.stdout).expect("approved mode json");
    assert_eq!(approved_json["ok"], true);
    assert_eq!(approved_json["default_enabled"], true);
    assert_eq!(
        approved_json["rust_reference_retirement"]["allowed_in_this_issue"],
        false
    );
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
    let help = run_aic(&["release", "--help"]);
    let help = String::from_utf8_lossy(&help.stdout).to_string();
    assert!(help.contains("It is not a compiler for programs"), "{help}");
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
fn release_sbom_command_writes_the_list_of_packages() {
    let dir = tempdir().expect("tempdir");
    let root = repo_root();

    let sbom = dir.path().join("sbom.json");

    let root_str = root.to_string_lossy().to_string();
    let sbom_str = sbom.to_string_lossy().to_string();

    let sbom_cmd = run_aic(&[
        "release",
        "sbom",
        "--root",
        &root_str,
        "--output",
        &sbom_str,
        "--source-date-epoch",
        "1700000000",
    ]);
    assert_eq!(sbom_cmd.status.code(), Some(0));

    let document: serde_json::Value =
        serde_json::from_slice(&fs::read(&sbom).expect("read sbom")).expect("sbom json");
    assert_eq!(document["format"], "aicore-sbom-v1");
}

/// A signature with a shared secret proves nothing to a user (#561).
#[test]
fn release_has_no_command_for_a_signature_with_a_shared_secret() {
    for command in ["provenance", "verify-provenance"] {
        let out = run_aic(&["release", command, "--help"]);
        assert_eq!(out.status.code(), Some(2), "{command}");
    }
}

#[test]
fn release_policy_and_security_audit_commands_work() {
    let policy = run_aic(&["release", "policy", "--check", "--json"]);
    assert_eq!(policy.status.code(), Some(0));
    let policy_json: serde_json::Value =
        serde_json::from_slice(&policy.stdout).expect("policy json");
    assert_eq!(policy_json["policy"]["version"], "1.0");
    assert!(policy_json["problems"].is_array());

    let lts = run_aic(&["release", "lts", "--check", "--json"]);
    assert_eq!(lts.status.code(), Some(0));
    let lts_json: serde_json::Value = serde_json::from_slice(&lts.stdout).expect("lts json");
    assert_eq!(lts_json["policy"]["version"], "2.0");
    assert!(lts_json["policy"]["branches"].is_array());
    assert!(lts_json["problems"].is_array());

    let security = run_aic(&["release", "security-audit", "--json"]);
    assert_eq!(security.status.code(), Some(0));
    let report: serde_json::Value =
        serde_json::from_slice(&security.stdout).expect("security json");
    assert_eq!(report["ok"], true);
    assert!(report["checks"].is_array());
}

#[test]
fn release_checksum_verification_command_detects_tampering() {
    let dir = tempdir().expect("tempdir");
    let artifact = dir.path().join("artifact.tar.gz");
    let checksum = dir.path().join("artifact.tar.gz.sha256");
    fs::write(&artifact, b"release-artifact").expect("write artifact");

    let digest = {
        let bytes = fs::read(&artifact).expect("read artifact");
        let mut hasher = sha2::Sha256::new();
        use sha2::Digest;
        hasher.update(&bytes);
        format!("{:x}", hasher.finalize())
    };
    fs::write(&checksum, format!("{digest}  artifact.tar.gz\n")).expect("write checksum");

    let artifact_str = artifact.to_string_lossy().to_string();
    let checksum_str = checksum.to_string_lossy().to_string();

    let verify_ok = run_aic(&[
        "release",
        "verify-checksum",
        "--artifact",
        &artifact_str,
        "--checksum",
        &checksum_str,
    ]);
    assert_eq!(verify_ok.status.code(), Some(0));

    fs::write(&artifact, b"tampered").expect("tamper");

    let verify_fail = run_aic(&[
        "release",
        "verify-checksum",
        "--artifact",
        &artifact_str,
        "--checksum",
        &checksum_str,
        "--json",
    ]);
    assert_eq!(verify_fail.status.code(), Some(1));
    let failures: serde_json::Value =
        serde_json::from_slice(&verify_fail.stdout).expect("parse checksum failure json");
    assert!(failures.is_array());
    assert!(!failures.as_array().expect("array").is_empty());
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
        "make selfhost-mode-check",
        "make selfhost-default-mode-check",
        "make selfhost-default-build-check",
        "release lts --check",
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

    for workflow in [
        ".github/workflows/ci.yml",
        ".github/workflows/release.yml",
        ".github/workflows/security.yml",
    ] {
        let raw = fs::read_to_string(repo_root().join(workflow)).expect("read workflow");
        assert!(
            raw.contains("release lts --check"),
            "workflow missing lts gate: {workflow}"
        );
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
        "make selfhost-mode-check",
        "make selfhost-default-mode-check",
        "make selfhost-default-build-check",
        "target/selfhost-bootstrap/report.json",
        "target/selfhost-release/**",
        "release policy --check",
        "release lts --check",
        "release security-audit --json",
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
        "release policy --check",
        "release lts --check",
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
    assert!(release_runbook.contains("release manifest"));
    assert!(release_runbook.contains("release security-audit --json"));

    let sandbox_runbook = fs::read_to_string(root.join("docs/security-ops/sandbox-operations.md"))
        .expect("read sandbox runbook");
    assert!(sandbox_runbook.contains("sandbox_policy_violation"));

    let incident = fs::read_to_string(root.join("docs/security-ops/incident-response.md"))
        .expect("read incident runbook");
    assert!(incident.contains("aic release lts --check"));
    assert!(incident.contains("Migration Rollback Trigger"));

    let lts = run_aic(&["release", "lts", "--check", "--json"]);
    assert_eq!(lts.status.code(), Some(0));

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
