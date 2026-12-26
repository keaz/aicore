//! The check that `aic build` makes before it uses the self-host compiler.
//!
//! The reports of `make selfhost-bootstrap` and `make selfhost-release-provenance` have to
//! say that the compiler passed all its gates. `docs/selfhost/supported-operation-runbook.md`
//! describes the modes.

use std::fs;
use std::path::Path;

use serde_json::Value;

const BOOTSTRAP_FORMAT: &str = "aicore-selfhost-bootstrap-v1";
const PROVENANCE_FORMAT: &str = "aicore-selfhost-release-provenance-v1";

/// The name of a mode without its other spellings.
pub fn normalize_selfhost_mode(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "reference" | "rust" | "rust-reference" => Some("reference"),
        "experimental" | "experiment" => Some("experimental"),
        "selfhost" | "self-host" | "supported" => Some("supported"),
        "default" => Some("default"),
        "fallback" | "rust-fallback" => Some("fallback"),
        _ => None,
    }
}

/// Why `aic build` must not use the self-host compiler. The list is empty when it can.
pub fn selfhost_evidence_problems(bootstrap: &Path, provenance: &Path) -> Vec<String> {
    let reports = [
        read_report(bootstrap, BOOTSTRAP_FORMAT),
        read_report(provenance, PROVENANCE_FORMAT),
    ];
    let [bootstrap, provenance] = match reports {
        [Ok(bootstrap), Ok(provenance)] => [bootstrap, provenance],
        reports => return reports.into_iter().filter_map(Result::err).collect(),
    };

    let is_true = |report: &Value, path: &str| report.pointer(path) == Some(&Value::Bool(true));
    let has_text = |path: &str| provenance.pointer(path).is_some_and(Value::is_string);
    let has_overrides = |report: &Value, path: &str| {
        report
            .pointer(path)
            .and_then(Value::as_object)
            .is_some_and(|overrides| !overrides.is_empty())
    };
    [
        (
            is_true(&bootstrap, "/ready") && bootstrap["status"] == "supported-ready",
            "the bootstrap report is not `supported-ready`",
        ),
        (
            is_true(&bootstrap, "/reproducibility/matches"),
            "stage 1 and stage 2 are not the same compiler",
        ),
        (
            is_true(&provenance, "/validation/parity_ok"),
            "the parity gate did not pass",
        ),
        (
            is_true(&provenance, "/validation/stage_matrix_ok"),
            "the gate for packages and workspaces did not pass",
        ),
        (
            is_true(&bootstrap, "/performance/ok")
                && is_true(&provenance, "/validation/performance_ok"),
            "the performance gate did not pass",
        ),
        (
            !has_overrides(&bootstrap, "/performance/budget_source/overrides")
                && !has_overrides(&provenance, "/validation/budget_overrides"),
            "the performance gate ran with other budgets than the checked-in ones",
        ),
        (
            has_text("/canonical_artifact/path") && has_text("/canonical_artifact/sha256"),
            "the provenance names no compiler",
        ),
        (
            provenance.pointer("/source/worktree_dirty") == Some(&Value::Bool(false)),
            "the compiler comes from a checkout with changes that are in no commit",
        ),
    ]
    .into_iter()
    .filter(|(passed, _)| !passed)
    .map(|(_, problem)| problem.to_string())
    .collect()
}

fn read_report(path: &Path, format: &str) -> Result<Value, String> {
    let text = fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let report = serde_json::from_str::<Value>(&text)
        .map_err(|error| format!("{} is no JSON: {error}", path.display()))?;
    if report["format"] == format {
        Ok(report)
    } else {
        Err(format!(
            "{} does not have the format `{format}`",
            path.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::{json, Value};
    use tempfile::tempdir;

    use super::selfhost_evidence_problems;

    fn problems(change: impl FnOnce(&mut Value, &mut Value)) -> Vec<String> {
        let mut bootstrap = json!({
            "format": super::BOOTSTRAP_FORMAT,
            "status": "supported-ready",
            "ready": true,
            "reproducibility": { "matches": true },
            "performance": { "ok": true, "budget_source": { "overrides": {} } },
        });
        let mut provenance = json!({
            "format": super::PROVENANCE_FORMAT,
            "validation": {
                "budget_overrides": {},
                "parity_ok": true,
                "performance_ok": true,
                "stage_matrix_ok": true,
            },
            "canonical_artifact": { "path": "compiler", "sha256": "sha256:00" },
            "source": { "worktree_dirty": false },
        });
        change(&mut bootstrap, &mut provenance);
        let dir = tempdir().expect("tempdir");
        let paths = [dir.path().join("report"), dir.path().join("provenance")];
        for (path, report) in paths.iter().zip([bootstrap, provenance]) {
            if !report.is_null() {
                fs::write(path, report.to_string()).expect("write report");
            }
        }
        selfhost_evidence_problems(&paths[0], &paths[1])
    }

    #[test]
    fn each_gate_of_the_selfhost_compiler_has_to_pass() {
        assert_eq!(problems(|_, _| {}), [""; 0]);
        for (path, value, problem) in [
            ("/status", json!("experimental"), "`supported-ready`"),
            ("/ready", json!(false), "`supported-ready`"),
            ("/reproducibility/matches", json!(false), "stage 2"),
            ("/performance/ok", json!(false), "performance gate"),
            (
                "/performance/budget_source/overrides",
                json!({ "max_total_ms": 1 }),
                "other budgets",
            ),
        ] {
            let found = problems(|bootstrap, _| *bootstrap.pointer_mut(path).unwrap() = value);
            assert!(
                found.len() == 1 && found[0].contains(problem),
                "{path}: {found:?}"
            );
        }
        for (path, value, problem) in [
            ("/validation/parity_ok", json!(false), "parity"),
            ("/validation/stage_matrix_ok", json!(null), "workspaces"),
            ("/validation/performance_ok", json!(false), "performance"),
            (
                "/validation/budget_overrides",
                json!({ "max_total_ms": 1 }),
                "other budgets",
            ),
            ("/canonical_artifact/sha256", json!(null), "no compiler"),
            ("/source/worktree_dirty", json!(true), "in no commit"),
            ("/source/worktree_dirty", json!(null), "in no commit"),
        ] {
            let found = problems(|_, provenance| *provenance.pointer_mut(path).unwrap() = value);
            assert!(
                found.len() == 1 && found[0].contains(problem),
                "{path}: {found:?}"
            );
        }
    }

    #[test]
    fn both_reports_of_the_selfhost_compiler_have_to_be_there() {
        let found = problems(|bootstrap, provenance| {
            *bootstrap = Value::Null;
            provenance["format"] = json!("other");
        });
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].starts_with("cannot read "), "{found:?}");
        assert!(found[1].contains("does not have the format"), "{found:?}");
    }
}
