use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;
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

#[test]
fn semantic_diff_cli_emits_json_changes_and_summary() {
    let dir = tempdir().expect("tempdir");
    let old_file = dir.path().join("old.aic");
    let new_file = dir.path().join("new.aic");

    fs::write(
        &old_file,
        "module demo.main;\nfn value(x: Int) -> Int { x }\n",
    )
    .expect("write old file");
    fs::write(
        &new_file,
        "module demo.main;\nfn value(x: Int) -> Float { 1.0 }\n",
    )
    .expect("write new file");

    let old_path = old_file.to_string_lossy().to_string();
    let new_path = new_file.to_string_lossy().to_string();
    let output = run_aic(&["diff", "--semantic", &old_path, &new_path]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let payload: Value = serde_json::from_slice(&output.stdout).expect("parse JSON");
    let changes = payload["changes"].as_array().expect("changes array");
    assert!(!changes.is_empty(), "payload={payload:#}");
    assert!(changes
        .iter()
        .any(|change| change["kind"] == "return_changed"));
    assert!(payload["summary"]["breaking"].is_u64());
    assert!(payload["summary"]["non_breaking"].is_u64());
}

#[test]
fn semantic_diff_cli_compares_the_two_versions_of_the_example() {
    let output = run_aic(&[
        "diff",
        "--semantic",
        "examples/e7/semantic_diff_v1.aic",
        "examples/e7/semantic_diff_v2.aic",
    ]);
    assert_eq!(output.status.code(), Some(0));
    let payload: Value = serde_json::from_slice(&output.stdout).expect("parse JSON");
    let changes: Vec<_> = (payload["changes"].as_array().expect("changes array").iter())
        .map(|it| {
            let name = it.get("item").unwrap_or(&it["function"]);
            let text = |value: &Value| value.as_str().expect("text").to_string();
            (text(&it["kind"]), text(name), it["breaking"] == true)
        })
        .collect();
    let changes: Vec<_> = (changes.iter())
        .map(|(kind, name, breaking)| (kind.as_str(), name.as_str(), *breaking))
        .collect();
    assert_eq!(
        changes,
        [
            ("constant_value_changed", "LIMIT", false),
            ("type_added", "Shape::Unit", true),
            ("type_added", "Shape[Square]::Unit", false),
            ("variant_added", "Corner::Round", true),
            ("field_type_changed", "Label.size", true),
            ("invariant_changed", "Port", true),
            ("invariant_changed", "Share", false),
            ("function_added", "Shape::is_flat", false),
            ("params_changed", "Square::grow", true),
            ("generics_changed", "normalize", true),
            ("params_changed", "normalize", true),
            ("effects_changed", "normalize", true),
            ("capabilities_changed", "normalize", true),
            ("requires_changed", "normalize", true),
            ("function_added", "parse_number", false),
        ]
    );
}

#[test]
fn semantic_diff_cli_fail_on_breaking_returns_non_zero() {
    let dir = tempdir().expect("tempdir");
    let old_file = dir.path().join("old.aic");
    let new_file = dir.path().join("new.aic");

    fs::write(&old_file, "module demo.main;\nfn f(x: Int) -> Int { x }\n").expect("write old file");
    fs::write(
        &new_file,
        "module demo.main;\nfn f(x: Int) -> Float { 1.0 }\n",
    )
    .expect("write new file");

    let old_path = old_file.to_string_lossy().to_string();
    let new_path = new_file.to_string_lossy().to_string();
    let output = run_aic(&[
        "diff",
        "--semantic",
        &old_path,
        &new_path,
        "--fail-on-breaking",
    ]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let payload: Value = serde_json::from_slice(&output.stdout).expect("parse JSON");
    assert!(
        payload["summary"]["breaking"].as_u64().unwrap_or(0) > 0,
        "payload={payload:#}"
    );
}

#[test]
fn semantic_diff_cli_reports_cross_module_changes() {
    let dir = tempdir().expect("tempdir");
    let old_root = dir.path().join("old");
    let new_root = dir.path().join("new");
    fs::create_dir_all(old_root.join("demo")).expect("mkdir old demo");
    fs::create_dir_all(new_root.join("demo")).expect("mkdir new demo");

    fs::write(
        old_root.join("main.aic"),
        "module demo.main;\nimport demo.util;\nfn main() -> Int { 0 }\n",
    )
    .expect("write old main");
    fs::write(
        new_root.join("main.aic"),
        "module demo.main;\nimport demo.util;\nfn main() -> Int { 0 }\n",
    )
    .expect("write new main");

    fs::write(
        old_root.join("demo/util.aic"),
        "module demo.util;\nfn helper() -> Int effects { io } { 1 }\n",
    )
    .expect("write old util");
    fs::write(
        new_root.join("demo/util.aic"),
        "module demo.util;\nfn helper() -> Int effects { io, fs } { 1 }\n",
    )
    .expect("write new util");

    let old_main = old_root.join("main.aic").to_string_lossy().to_string();
    let new_main = new_root.join("main.aic").to_string_lossy().to_string();
    let output = run_aic(&["diff", "--semantic", &old_main, &new_main]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let payload: Value = serde_json::from_slice(&output.stdout).expect("parse JSON");
    let changes = payload["changes"].as_array().expect("changes array");
    assert!(changes.iter().any(|change| {
        change["module"] == "demo.util"
            && change["function"] == "helper"
            && change["kind"] == "effects_changed"
    }));
}

#[test]
fn a_function_method_or_trait_that_fewer_modules_can_use_is_breaking() {
    let dir = tempdir().expect("tempdir");
    let file = |name: &str, module: &str, modifier: &str| {
        let path = dir.path().join(name);
        let text = format!(
            "module {module};\n{modifier}fn area() -> Int {{ 1 }}\nstruct Circle {{ r: Int }}\nimpl Circle {{ {modifier}fn size(self) -> Int {{ self.r }} }}\n{modifier}trait Shape[T] {{ fn sides(self: T) -> Int; }}\n"
        );
        fs::write(&path, text).expect("write file");
        path.to_string_lossy().to_string()
    };
    let changes = |module: &str, old: &str, new: &str| -> Vec<(String, String, bool)> {
        let (old, new) = (file("old.aic", module, old), file("new.aic", module, new));
        let output = run_aic(&["diff", "--semantic", &old, &new]);
        let payload: Value = serde_json::from_slice(&output.stdout).expect("parse JSON");
        let changes = payload["changes"].as_array().expect("changes").iter();
        let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
        let changes = changes.map(|change| {
            assert_eq!(change["kind"], "visibility_changed", "{change:#}");
            let name = text(&change["function"]) + &text(&change["item"]);
            let step = format!("{} to {}", text(&change["old"]), text(&change["new"]));
            (name, step, change["breaking"] == true)
        });
        changes.collect()
    };
    let of_each = |step: &str, breaking: bool| {
        ["Shape", "Circle::size", "area"].map(|name| (name.to_string(), step.to_string(), breaking))
    };

    let found = changes("demo.main", "pub ", "pub(crate) ");
    assert_eq!(found, of_each("pub to pub(crate)", true));
    let found = changes("demo.main", "pub(crate) ", "");
    assert_eq!(found, of_each("pub(crate) to private", true));
    let found = changes("demo.main", "", "pub ");
    assert_eq!(found, of_each("private to pub", false));
    // The items of `std` without a modifier are public.
    assert_eq!(changes("std.main", "", "pub "), []);
}
