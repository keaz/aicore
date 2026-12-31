use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde_json::{json, Value};
use tempfile::tempdir;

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
            ("parameter_mode_changed", "size", false),
            ("share_added", "sum_and_raise", false),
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

/// The changes between two versions of the module `demo.main`.
fn changes_between(old: &str, new: &str) -> Vec<Value> {
    let dir = tempdir().expect("tempdir");
    let [old, new] = [("old.aic", old), ("new.aic", new)].map(|(name, body)| {
        let file = dir.path().join(name);
        let source = format!(
            "module demo.main;\nimport std.concurrent;\nimport std.io;\nimport std.map;\nimport std.vec;\n{body}"
        );
        fs::write(&file, source).expect("write a version");
        file.to_string_lossy().to_string()
    });
    let output = run_aic(&["diff", "--semantic", &old, &new]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).expect("parse JSON");
    report["changes"].as_array().expect("changes").clone()
}

#[test]
fn a_parameter_that_is_taken_now_is_a_change() {
    let changes = changes_between(
        "pub fn size(v: Vec[Int]) -> Int { v.len() }",
        "pub fn size(v: Vec[Int]) -> Int { let w = vec.push(v, 1); w.len() }",
    );
    assert_eq!(
        Value::from(changes),
        json!([{
            "kind": "parameter_mode_changed",
            "module": "demo.main",
            "function": "size",
            "breaking": false,
            "old": { "name": "v", "mode": "borrows", "value": "data" },
            "new": { "name": "v", "mode": "takes", "value": "data" },
        }])
    );

    // The caller loses a value with one owner, so a use of it after the call is an error
    // now. This has every kind of parameter, and a method.
    let types = "struct Keep { stock: Map[String, Int] }\nstruct Shop { n: Int }\n";
    let old = format!(
        "{types}fn ends(m: Map[String, Int]) -> Int {{ map.size(m) }}
fn returns(m: Map[String, Int]) -> Map[String, Int] {{ map.new_map() }}
fn any[T](v: T) -> Int {{ 1 }}
fn closes(tx: Sender[Int]) -> Int effects {{ concurrency }} capabilities {{ concurrency }} {{ 1 }}
impl Shop {{ fn keep(self, m: Map[String, Int]) -> Int {{ map.size(m) }} }}
"
    );
    let new = format!(
        "{types}fn ends(m: Map[String, Int]) -> Int {{ map.close_map(m); 1 }}
fn returns(m: Map[String, Int]) -> Map[String, Int] {{ m }}
fn any[T](v: T) -> Int {{ let w = [v]; w.len() }}
fn closes(tx: Sender[Int]) -> Int effects {{ concurrency }} capabilities {{ concurrency }} {{ let _ = close_sender(tx); 1 }}
impl Shop {{ fn keep(self, m: Map[String, Int]) -> Int {{ map.close_map(m); 1 }} }}
"
    );
    let changes = changes_between(&old, &new);
    let found: Vec<_> = (changes.iter())
        .map(|change| {
            assert_eq!(change["kind"], "parameter_mode_changed", "{change:#}");
            assert_eq!(change["old"]["mode"], "borrows", "{change:#}");
            assert_eq!(change["breaking"], true, "{change:#}");
            let new = &change["new"];
            let text = |value: &Value| value.as_str().expect("text").to_string();
            let flag = |name: &str| new[name] == true;
            (
                text(&change["function"]),
                text(&new["value"]),
                flag("only_if_result_kept"),
                flag("uses_up"),
            )
        })
        .collect();
    let found: Vec<_> = (found.iter())
        .map(|(function, value, kept, up)| (function.as_str(), value.as_str(), *kept, *up))
        .collect();
    assert_eq!(
        found,
        [
            ("Shop::keep", "unique", false, false),
            ("any", "generic", false, false),
            ("closes", "data", false, true),
            ("ends", "unique", false, false),
            ("returns", "unique", true, false),
        ]
    );
    // The other way around, no caller loses more than before.
    assert_eq!(changes_between(&new, &old), Vec::<Value>::new());
}

#[test]
fn a_parameter_with_one_owner_now_is_a_breaking_change() {
    let body = "fn keep(b: Bag) -> Int { let all = vec.push([b], b); all.len() }";
    let body = body.replace("vec.push([b], b)", "[b]");
    let changes = changes_between(
        &format!("pub struct Bag {{ a: Vec[Int] }}\n{body}"),
        &format!("pub struct Bag {{ a: Vec[Int], m: Map[String, Int] }}\n{body}"),
    );
    let kinds: Vec<_> = changes.iter().map(|it| it["kind"].clone()).collect();
    assert_eq!(
        kinds,
        ["field_added", "parameter_mode_changed"],
        "{changes:#?}"
    );
    assert_eq!(changes[1]["breaking"], true);
    assert_eq!(changes[1]["old"]["value"], "data");
    assert_eq!(changes[1]["new"]["value"], "unique");

    // With another type, `params_changed` says all.
    let changes = changes_between(
        "fn f(v: Vec[Int]) -> Int { v.len() }",
        "fn f(v: Map[String, Int]) -> Int { map.close_map(v); 1 }",
    );
    assert_eq!(changes.len(), 1, "{changes:#?}");
    assert_eq!(changes[0]["kind"], "params_changed");
}

/// A loop over a vector that `update` changes, with `turn` as the body of the loop.
fn loop_with(turn: &str) -> String {
    format!(
        "fn update(v: Vec[Int], i: Int) -> Vec[Int] {{ let mut w = v; w[i] = w[i] + 1; w }}
fn total(numbers: Vec[Int]) -> Int {{
    let mut v = numbers;
    let mut seen = 0;
    for i in 0..numbers.len() {{
        {turn}
    }}
    seen
}}
"
    )
}

#[test]
fn a_share_that_is_new_in_a_function_is_a_change() {
    let fast =
        loop_with("let before = v[i]; let next = update(v, i); seen = seen + before; v = next;");
    let slow = loop_with("let next = update(v, i); seen = seen + v[i]; v = next;");
    assert_eq!(
        Value::from(changes_between(&fast, &slow)),
        json!([{
            "kind": "share_added",
            "module": "demo.main",
            "function": "total",
            "breaking": false,
            "new": {
                "value": "'v'",
                "type": "Vec[Int]",
                "kept_by": { "kind": "call", "name": "update" },
                "reason": "read_again",
                "in_loop": true,
                "at": { "line": 11, "column": 27 },
                "later_use": { "line": 11, "column": 48 },
            },
        }])
    );
    assert_eq!(changes_between(&slow, &fast), Vec::<Value>::new());

    // The same share costs more in a loop, and less outside of it.
    let outside = "fn f(v: Vec[Int]) -> Int { let a = vec.push(v, 1); for i in 0..3 { let _ = i; }; a.len() + v.len() }";
    let inside = "fn f(v: Vec[Int]) -> Int { let mut n = 0; for i in 0..3 { let a = vec.push(v, 1); n = n + a.len() + v.len(); }; n }";
    let changes = changes_between(outside, inside);
    assert_eq!(changes.len(), 1, "{changes:#?}");
    assert_eq!(changes[0]["new"]["in_loop"], true);
    assert_eq!(changes_between(inside, outside), Vec::<Value>::new());

    // Each one more counts, also in a closure and in a method.
    let twice = "struct S { n: Int }
impl S { fn g(self, v: Vec[Int]) -> Int { let a = vec.push(v, 1); let b = vec.push(v, 1); a.len() + b.len() + v.len() } }
fn f(v: Vec[Int]) -> Int { let h = |n: Int| -> Int { let a = vec.push(v, n); a.len() + v.len() }; h(1) }";
    let once = twice
        .replace("let b = vec.push(v, 1)", "let b = [1]")
        .replace("let a = vec.push(v, n)", "let a = [n]");
    let changes = changes_between(&once, twice);
    let functions: Vec<_> = changes.iter().map(|it| it["function"].clone()).collect();
    assert_eq!(functions, ["S::g", "f"], "{changes:#?}");
}

#[test]
fn comments_names_and_layout_are_no_change_of_the_ownership() {
    let turn = "let next = update(v, i); seen = seen + v[i]; v = next;";
    let old = loop_with(turn);
    let commented = old
        .replace("fn total", "// Adds the numbers.\n\nfn   total")
        .replace(
            "let next",
            "// The vector is read again.\n\n        let  next",
        );
    assert_eq!(changes_between(&old, &commented), Vec::<Value>::new());
    // Another name of a local, and another order of the functions.
    let renamed = loop_with(
        &turn
            .replace("next", "changed")
            .replace("seen + v[i]", "v[i] + seen"),
    )
    .replace("let mut v = numbers", "let mut w = numbers")
    .replace("update(v, i)", "update(w, i)")
    .replace("v[i] + seen", "w[i] + seen")
    .replace("v = changed", "w = changed");
    let (update, total) = renamed.split_at(renamed.find("fn total").expect("total"));
    let renamed = format!("{total}{update}");
    assert_eq!(changes_between(&old, &renamed), Vec::<Value>::new());
}

#[test]
fn a_version_with_errors_has_no_changes_of_the_ownership() {
    // The other changes are there: they need no types.
    let changes = changes_between(
        "fn size(v: Vec[Int]) -> Int { v.len() }",
        "fn size(v: Vec[Int]) -> Int effects { io } { let w = vec.push(v, 1); w.len() + \"a\" }",
    );
    let kinds: Vec<_> = changes.iter().map(|it| it["kind"].clone()).collect();
    assert_eq!(kinds, ["effects_changed"], "{changes:#?}");
}
