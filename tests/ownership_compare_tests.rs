//! `liyana diff --ownership`: what got worse between two saved ownership reports.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use jsonschema::JSONSchema;
use serde_json::{json, Value};
use tempfile::TempDir;

mod support;

const SCHEMA: &str = include_str!("../docs/agent-tooling/schemas/ownership-diff.schema.json");

const FULL: &str = "--report-ownership=full";

const SHOP: &str = r#"module shop.main;

import std.string;
import std.vec;

struct Item {
    name: String,
    price: Int,
}

fn raise(prices: Vec[Int], at: Int) -> Vec[Int] {
    vec.set(prices, at, prices[at] + 1)
}

fn total(prices: Vec[Int]) -> Int {
    let mut now = prices;
    let mut sum = 0;
    for i in 0..now.len() {
        let before = now[i];
        now = raise(now, i);
        sum += before;
    }
    sum
}

fn label(item: Item) -> String {
    item.name
}

fn line(item: Item) -> String {
    label(item)
}

fn width(item: Item) -> Int {
    item.name.len()
}

fn first[T](items: Vec[T]) -> Option[T] {
    vec.get(items, 0)
}

fn names(items: Vec[Item]) -> Vec[String] {
    items.map_vec(|it| it.name)
}

fn main() -> Int {
    let item = Item { name: "tea", price: 3 };
    let text = line(item);
    let one = first([1, 2]).unwrap_or(0);
    total([1, 2, 3]) + text.len() + one + width(item) + names([item]).len()
}
"#;

/// `SHOP` with other text in some places.
fn shop(edits: &[(&str, &str)]) -> String {
    let mut text = SHOP.to_string();
    for (old, new) in edits {
        assert!(text.contains(old), "no {old:?}");
        text = text.replace(old, new);
    }
    text
}

fn aic(folder: &Path, args: &[&str]) -> Output {
    Command::new(support::liyana())
        .args(args)
        .current_dir(folder)
        .output()
        .expect("run aic")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Saves the reports of programs, and compares them.
struct Reports {
    folder: TempDir,
}

impl Reports {
    fn new() -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        Self { folder }
    }

    fn save(&self, name: &str, report: &str) -> String {
        let path = self.folder.path().join(name);
        fs::write(&path, report).expect("write the report");
        path.to_str().expect("UTF-8").to_string()
    }

    /// The path of the report for `program`, made with `args`.
    fn of(&self, name: &str, program: &str, args: &[&str]) -> String {
        let folder: PathBuf = self.folder.path().join(name);
        fs::create_dir_all(&folder).expect("make the folder");
        fs::write(folder.join("main.liy"), program).expect("write the program");
        let out = aic(&folder, &[&["check", "main.liy", "--json"], args].concat());
        self.save(&format!("{name}.json"), &text(&out.stdout))
    }

    /// The comparison, which must be as the schema says, and the exit code with
    /// `--fail-on-regression`.
    fn compare(&self, before: &str, after: &str) -> (Value, Option<i32>) {
        let args = ["diff", "--ownership", "--before", before, "--after", after];
        let plain = aic(self.folder.path(), &[&args[..], &["--json"]].concat());
        let out = text(&plain.stdout);
        let result: Value = serde_json::from_str(&out)
            .unwrap_or_else(|error| panic!("{error}: {out}{}", text(&plain.stderr)));
        let schema: Value = serde_json::from_str(SCHEMA).expect("the schema is JSON");
        let schema = JSONSchema::compile(&schema).expect("a schema");
        if let Err(errors) = schema.validate(&result) {
            let errors: Vec<String> = errors
                .map(|error| format!("{}: {error}", error.instance_path))
                .collect();
            panic!("not as the schema says: {errors:#?}\n{out}");
        }
        let expected = if result["ok"] == true { 0 } else { 2 };
        assert_eq!(plain.status.code(), Some(expected), "{out}");
        let gate = aic(
            self.folder.path(),
            &[&args[..], &["--fail-on-regression"]].concat(),
        );
        (result, gate.status.code())
    }

    fn compare_programs(&self, before: &str, after: &str) -> (Value, Option<i32>) {
        let before = self.of("before", before, &[FULL]);
        let after = self.of("after", after, &[FULL]);
        self.compare(&before, &after)
    }
}

fn compare(before: &str, after: &str) -> (Value, Option<i32>) {
    Reports::new().compare_programs(before, after)
}

fn entry<'v>(result: &'v Value, key: &str) -> &'v Value {
    let functions = result["functions"].as_array().expect("functions");
    let found = functions.iter().find(|it| it["key"] == key);
    found.unwrap_or_else(|| panic!("no `{key}` in {result:#}"))
}

/// The kinds of the changes, in their order.
fn kinds(entry: &Value) -> Vec<&str> {
    let changes = entry["changes"].as_array().into_iter().flatten();
    changes
        .map(|it| it["kind"].as_str().expect("a kind"))
        .collect()
}

fn summary(result: &Value) -> [u64; 7] {
    let names = [
        "worse", "review", "better", "added", "removed", "equal", "renamed",
    ];
    names.map(|name| result["summary"][name].as_u64().expect("a number"))
}

const AUDIT_AFTER: (&str, &str) = (
    "        let before = now[i];
        now = raise(now, i);
        sum += before;",
    "        let next = raise(now, i);
        sum += now[i];
        now = next;",
);

#[test]
fn a_read_after_the_change_has_its_keeper_and_its_place() {
    let (result, code) = compare(SHOP, &shop(&[AUDIT_AFTER]));
    assert_eq!(summary(&result), [1, 0, 0, 0, 0, 8, 0]);
    assert_eq!(code, Some(1));
    let total = entry(&result, "shop.main::total");
    assert_eq!(total["begins_in"], "shop.main::total");
    let change = &total["changes"][0];
    assert_eq!(change["kind"], "share_added");
    assert_eq!(
        change["new"],
        json!({
            "value": "'now'",
            "type": "Vec[Int]",
            "kept_by": {"kind": "call", "name": "raise"},
            "reason": "read_again",
            "in_loop": true,
            "at": {"line": 19, "column": 26},
            "later_use": {"line": 20, "column": 16},
            "site": "call:raise#1",
            "hints": ["move_later_use", "build_new"],
        })
    );
    assert_eq!(change["way"]["steps"][0]["site"], "call:raise#1");
    assert_eq!(change["way"]["steps"][0]["at"]["line"], 19);
    // The retain at the same place comes after its reason.
    assert_eq!(
        kinds(total),
        ["share_added", "operation_added", "place_changed"]
    );
}

#[test]
fn the_way_back_is_better() {
    let (result, code) = compare(&shop(&[AUDIT_AFTER]), SHOP);
    assert_eq!(summary(&result), [0, 0, 1, 0, 0, 8, 0]);
    assert_eq!(code, Some(0));
    let total = entry(&result, "shop.main::total");
    assert_eq!(total["verdict"], "better");
    assert!(kinds(total).contains(&"share_removed"), "{total:#}");
}

#[test]
fn comments_lines_and_names_of_variables_change_nothing() {
    let before = shop(&[AUDIT_AFTER]);
    let after = shop(&[
        AUDIT_AFTER,
        ("fn total", "// a comment\n\n\n// and more\nfn total"),
        ("now", "current"),
        ("sum", "amount"),
        ("fn width(item: Item)", "fn width(\n    item: Item,\n)"),
    ]);
    let (result, code) = compare(&before, &after);
    assert_eq!(summary(&result), [0, 0, 0, 0, 0, 9, 0], "{result:#}");
    assert_eq!(result["functions"], json!([]));
    assert_eq!(result["same_source"], false);
    assert_eq!(code, Some(0));
}

#[test]
fn a_change_is_told_where_it_begins() {
    let after = shop(&[(
        "    item.name\n}",
        "    string.join([item.name, \"!\"], \"\")\n}",
    )]);
    let (result, _) = compare(SHOP, &after);
    let functions = result["functions"].as_array().expect("functions");
    let keys: Vec<&str> = functions
        .iter()
        .filter_map(|it| it["key"].as_str())
        .collect();
    // The caller comes after the function that changed.
    assert_eq!(keys[..2], ["shop.main::label", "shop.main::line"]);
    let line = entry(&result, "shop.main::line");
    assert_eq!(line["verdict"], "worse");
    assert_eq!(line["begins_in"], "shop.main::label");
    let change = &line["changes"][0];
    assert_eq!(change["kind"], "operation_added");
    assert_eq!(
        (&change["old"], &change["new"]),
        (&json!("absent"), &json!("possible"))
    );
    let steps = change["way"]["steps"].as_array().expect("steps");
    let way: Vec<&Value> = steps.iter().map(|step| &step["function"]).collect();
    assert_eq!(way, ["shop.main::line", "shop.main::label"]);
}

#[test]
fn a_parameter_that_is_taken_now_explains_the_new_owner_in_the_caller() {
    let after = shop(&[(
        "    item.name.len()",
        "    let list = [item];\n    list.len()",
    )]);
    let (result, _) = compare(SHOP, &after);
    let width = entry(&result, "shop.main::width");
    let change = &width["changes"][0];
    assert_eq!(change["kind"], "parameter_mode_changed");
    assert_eq!(change["old"]["mode"], "borrows");
    assert_eq!(change["new"]["mode"], "takes");
    let main = entry(&result, "shop.main::main");
    assert_eq!(kinds(main)[0], "share_added");
    assert_eq!(main["begins_in"], "shop.main::width");
}

#[test]
fn a_function_with_another_name_or_module_stays_the_same() {
    let after = shop(&[
        ("label(", "caption("),
        ("raise(", "increase("),
        ("names(", "all_names("),
        ("fn width", "fn unused() -> Int { 1 }\n\nfn width"),
    ]);
    let (result, code) = compare(&shop(&[AUDIT_AFTER]), &{
        let edited = AUDIT_AFTER.1.replace("raise(", "increase(");
        after.replace(&AUDIT_AFTER.0.replace("raise(", "increase("), &edited)
    });
    assert_eq!(summary(&result), [0, 0, 0, 1, 0, 9, 4], "{result:#}");
    assert_eq!(code, Some(0));
    let caption = entry(&result, "shop.main::caption");
    assert_eq!(caption["before_key"], "shop.main::label");
    assert_eq!(caption["match"], "renamed");
    assert_eq!(caption["verdict"], "equal");
    let closure = entry(&result, "shop.main::all_names::closure#1");
    assert_eq!(closure["before_key"], "shop.main::names::closure#1");

    let moved = SHOP.replace("module shop.main;", "module shop.start;");
    let (result, code) = compare(SHOP, &moved);
    assert_eq!(summary(&result), [0, 0, 0, 0, 0, 9, 9], "{result:#}");
    assert_eq!(code, Some(0));
    assert_eq!(entry(&result, "shop.start::total")["match"], "moved");
}

#[test]
fn a_match_that_is_not_sure_is_for_a_person() {
    // Another name and another body: only the parameters are the same.
    let after = shop(&[
        ("width(", "size("),
        ("    item.name.len()", "    f\"{item.name}!\".len()"),
    ]);
    let (result, code) = compare(SHOP, &after);
    let size = entry(&result, "shop.main::size");
    assert_eq!(size["match"], "maybe_renamed");
    assert_eq!(size["before_key"], "shop.main::width");
    assert_eq!(size["verdict"], "review");
    assert_eq!(size["changes"][0]["verdict"], "worse");
    // For the caller, it is new code in any case.
    let main = entry(&result, "shop.main::main");
    assert_eq!(main["verdict"], "worse");
    assert_eq!(main["begins_in"], "shop.main::size");
    assert_eq!(code, Some(1));
}

#[test]
fn code_that_moves_to_a_new_function_costs_the_same() {
    let start = "    let mut now = prices;\n";
    let moved = format!("    count(prices)\n}}\n\nfn count(prices: Vec[Int]) -> Int {{\n{start}");
    let (result, code) = compare(SHOP, &shop(&[(start, &moved)]));
    assert_eq!(summary(&result), [0, 0, 0, 1, 0, 9, 0], "{result:#}");
    assert_eq!(code, Some(0));

    // With a second owner in the new function, its caller is worse.
    let after = shop(&[(start, &moved), AUDIT_AFTER]);
    let (result, code) = compare(SHOP, &after);
    assert_eq!(entry(&result, "shop.main::count")["verdict"], "added");
    let total = entry(&result, "shop.main::total");
    assert_eq!(total["verdict"], "worse");
    assert_eq!(total["changes"][0]["kind"], "share_added");
    assert_eq!(total["changes"][0]["in"], "shop.main::count");
    assert_eq!(total["begins_in"], "shop.main::count");
    assert_eq!(code, Some(1));
}

#[test]
fn a_loop_around_a_call_is_worse_for_its_place() {
    let after = shop(&[(
        "    label(item)",
        "    let mut text = \"\";\n    for i in 0..3 { text = f\"{i}\"; }\n    f\"{text}{label(item)}\"",
    )]);
    let before = shop(&[(
        "    label(item)",
        "    let text = f\"{1}\";\n    f\"{text}{label(item)}\"",
    )]);
    let (result, code) = compare(&before, &after);
    let line = entry(&result, "shop.main::line");
    assert_eq!(line["verdict"], "worse");
    let changes = line["changes"].as_array().expect("changes");
    let in_loop = |it: &&Value| it["new"]["in_loop"] == true;
    let change = changes.iter().find(in_loop).expect("a place in a loop");
    assert_eq!(change["verdict"], "worse");
    // The function could allocate before too, so this is about the place alone.
    assert!(!kinds(line).contains(&"operation_added"), "{line:#}");
    assert_eq!(code, Some(1));
}

#[test]
fn a_second_owner_that_a_loop_makes_now_is_new() {
    let once = "    let kept = raise(prices, 0);\n    prices[0] + kept[0]\n";
    let turns = "    let mut sum = 0;\n    for i in 0..3 {\n        \
                 let kept = raise(prices, 0);\n        sum += prices[0] + kept[0];\n    }\n    sum\n";
    let program = |body: &str| {
        let start = SHOP.find("    let mut now = prices;").expect("the body");
        let end = SHOP.find("    sum\n}").expect("the end") + "    sum\n".len();
        format!("{}{body}{}", &SHOP[..start], &SHOP[end..])
    };
    let (result, code) = compare(&program(once), &program(turns));
    let total = entry(&result, "shop.main::total");
    let change = &total["changes"][0];
    assert_eq!(change["kind"], "share_added", "{total:#}");
    assert_eq!(change["old"]["in_loop"], false);
    assert_eq!(change["new"]["in_loop"], true);
    assert!(!kinds(total).contains(&"share_removed"), "{total:#}");
    assert_eq!(code, Some(1));

    let (result, _) = compare(&program(turns), &program(once));
    let total = entry(&result, "shop.main::total");
    assert!(kinds(total).contains(&"share_left_loop"), "{total:#}");
    assert!(!kinds(total).contains(&"share_added"), "{total:#}");
}

#[test]
fn an_instance_with_other_types_is_another_function() {
    let other = (
        "first([1, 2]).unwrap_or(0)",
        "first([\"a\"]).unwrap_or(\"\").len()",
    );
    let (result, _) = compare(SHOP, &shop(&[other]));
    let new = entry(&result, "shop.main::first[String]");
    assert_eq!(new["verdict"], "added");
    assert!(new["answers"]["possible"].is_array());
    assert_eq!(
        entry(&result, "shop.main::first[Int]")["verdict"],
        "removed"
    );

    // Nobody knows the costs of a generic function that nothing uses.
    let unused = shop(&[("first([1, 2]).unwrap_or(0)", "1")]);
    let (result, code) = compare(SHOP, &unused);
    let first = entry(&result, "shop.main::first");
    assert_eq!(first["before_key"], "shop.main::first[Int]");
    assert_eq!(first["match"], "key");
    assert_eq!(kinds(first), ["answer_lost"]);
    assert_eq!(first["changes"][0]["reasons"][0]["reason"], "no_instance");
    assert_eq!(code, Some(1));

    // The first use is not worse for the function, but the caller does more.
    let (result, _) = compare(&unused, SHOP);
    let first = entry(&result, "shop.main::first[Int]");
    assert_eq!(first["verdict"], "added");
}

#[test]
fn an_answer_that_nobody_knows_any_more_is_worse() {
    let program = |body: &str| {
        format!(
            "module shop.main;\n\nextern \"C\" fn labs(x: Int) -> Int effects {{ }};\n\n\
             fn size(x: Int) -> Int {{ {body} }}\n\n\
             fn twice(x: Int) -> Int {{ size(x) * 2 }}\n\n\
             fn main() -> Int {{ twice(0) }}\n"
        )
    };
    let (known, unknown) = (program("x"), program("unsafe { labs(x) }"));
    let (result, code) = compare(&known, &unknown);
    assert_eq!(code, Some(1));
    assert_eq!(
        (&result["before"]["complete"], &result["after"]["complete"]),
        (&json!(true), &json!(false))
    );
    let size = entry(&result, "shop.main::size");
    let change = &size["changes"][0];
    assert_eq!(change["kind"], "answer_lost");
    assert_eq!(change["verdict"], "worse");
    assert_eq!(change["old"], "absent");
    assert_eq!(change["new"], "unknown");
    assert_eq!(change["reasons"][0]["reason"], "extern");
    assert_eq!(change["reasons"][0]["name"], "labs");
    assert_eq!(
        entry(&result, "shop.main::twice")["begins_in"],
        "shop.main::size"
    );

    let (result, code) = compare(&unknown, &known);
    assert_eq!(kinds(entry(&result, "shop.main::size")), ["answer_gained"]);
    assert_eq!(code, Some(0));
}

#[test]
fn work_in_another_thread_is_worse() {
    let program = |count: &str| {
        format!(
            "module shop.main;\n\nimport std.concurrent;\nimport std.vec;\n\n\
             fn count(items: Vec[Int]) -> Int effects {{ concurrency }} \
             capabilities {{ concurrency }} {{\n    {count}\n}}\n\n\
             fn main() -> Int effects {{ concurrency }} capabilities {{ concurrency }} \
             {{ count([1]) }}\n"
        )
    };
    let here = program("items.len()");
    let there = program(
        "let task = concurrent.spawn(|| -> Int { items.len() });\n    \
         join_value(task).unwrap_or(0)",
    );
    let (result, code) = compare(&here, &there);
    let count = entry(&result, "shop.main::count");
    let changes = count["changes"].as_array().expect("changes");
    let sends = |change: &Value| {
        let operations = change["operations"].as_array().into_iter().flatten();
        change["kind"] == "operation_added" && operations.into_iter().any(|it| it == "cross_thread")
    };
    assert!(changes.iter().any(sends), "{count:#}");
    assert_eq!(code, Some(1));
}

#[test]
fn a_new_closure_does_not_change_the_other_ones() {
    let after = shop(&[(
        "    items.map_vec(|it| it.name)",
        "    let few = |count: Int| -> Bool { count < 3 };\n    if few(1) { items.map_vec(|it| it.name) } else { [] }",
    )]);
    let (result, _) = compare(SHOP, &after);
    // The one that both versions have is `closure#2` now, and it is equal.
    assert_eq!(summary(&result), [0, 0, 0, 1, 0, 9, 0], "{result:#}");
    let first = entry(&result, "shop.main::names::closure#1");
    assert_eq!(first["verdict"], "added");
}

#[test]
fn the_short_form_has_the_answers_without_the_places() {
    let reports = Reports::new();
    let short = ["--report-ownership"];
    let before = reports.of("before", SHOP, &short);
    let after = reports.of("after", &shop(&[AUDIT_AFTER]), &short);
    let (result, code) = reports.compare(&before, &after);
    assert_eq!(result["form"], "short");
    assert_eq!(code, Some(1));
    let total = entry(&result, "shop.main::total");
    assert_eq!(kinds(total), ["operation_added", "share_count_changed"]);
    assert_eq!(total["begins_in"], Value::Null);
}

#[test]
fn reports_that_do_not_fit_are_an_error_and_never_clean() {
    let reports = Reports::new();
    let good = reports.of("good", SHOP, &[FULL]);
    let report: Value =
        serde_json::from_str(&fs::read_to_string(&good).expect("the report")).expect("JSON");
    let edited = |name: &str, edit: &dyn Fn(&mut Value)| {
        let mut report = report.clone();
        edit(&mut report);
        reports.save(name, &report.to_string())
    };
    let set = |name: &str, field: &'static str, value: &'static str| {
        edited(name, &|report| report[field] = json!(value))
    };
    let whole = fs::read_to_string(&good).expect("the report");
    let other = "module bank.main;\n\nfn main() -> Int { 0 }\n";
    let cases = [
        ("unreadable", "missing.json".to_string()),
        ("not_a_report", reports.save("text", "ownership: none")),
        (
            "not_a_report",
            reports.save("half", &whole[..whole.len() / 2]),
        ),
        ("not_a_report", set("phase", "phase", "check")),
        (
            "not_a_report",
            edited("partial", &|report| {
                let function = &mut report["programs"][0]["functions"][0];
                function
                    .as_object_mut()
                    .expect("a function")
                    .remove("sites");
            }),
        ),
        // In a report of version 1, two closures could be one function.
        ("version_not_supported", set("old", "schema_version", "1.1")),
        (
            "version_not_supported",
            set("version", "schema_version", "3.0"),
        ),
        (
            "failed_check",
            reports.of("failed", "fn main() -> Int { x }", &[FULL]),
        ),
        ("model_differs", set("model", "model_version", "9.0")),
        // Only a newer form can have another target.
        (
            "target_differs",
            edited("target", &|report| {
                report["schema_version"] = json!("2.9");
                report["target"] = json!("wasm32");
            }),
        ),
        (
            "profile_differs",
            reports.of("library", SHOP, &[FULL, "--profile", "library"]),
        ),
        (
            "form_differs",
            reports.of("short", SHOP, &["--report-ownership"]),
        ),
        (
            "function_differs",
            reports.of("one", SHOP, &[FULL, "--function", "total"]),
        ),
        (
            "scope_differs",
            edited("package", &|report| {
                let functions = json!([]);
                report["programs"][0]["functions"] = functions;
                report["programs"][0]["package"] = json!("bank");
            }),
        ),
        ("scope_differs", reports.of("other", other, &[FULL])),
    ];
    for (code, path) in cases {
        for (before, after) in [(&good, &path), (&path, &good)] {
            let (result, exit) = reports.compare(before, after);
            assert_eq!(result["error"]["code"], code, "{result:#}");
            assert_eq!(result["summary"], Value::Null, "{code}");
            assert_eq!(result["functions"], Value::Null, "{code}");
            assert_eq!(exit, Some(2), "{code}");
        }
    }
    // Without a module, each program has the function `main`.
    let plain = "fn main() -> Int { one() }\n\nfn one() -> Int { 1 }\n";
    let one = reports.of("plain", plain, &[FULL]);
    let two = fs::read_to_string(&one).expect("the report");
    let two = two.replace("\"one\"", "\"other\"");
    let (result, _) = reports.compare(&one, &reports.save("two", &two));
    assert_eq!(result["ok"], true, "{result:#}");
    let two = two.replace("main.liy", "other.liy");
    let (result, _) = reports.compare(&one, &reports.save("two", &two));
    assert_eq!(result["error"]["code"], "scope_differs", "{result:#}");
    // 2.0 reports predate the optional drain hints of 2.1.
    let previous = set("previous", "schema_version", "2.0");
    for (before, after) in [(&previous, &good), (&good, &previous)] {
        let (result, exit) = reports.compare(before, after);
        assert_eq!((&result["ok"], exit), (&json!(true), Some(0)));
        assert_eq!(result["same_source"], true);
    }
    // More fields, a newer second number and another compiler are fine.
    let newer = edited("newer", &|report| {
        report["compiler_version"] = json!("9.9.9");
        report["schema_version"] = json!("2.7");
        report["programs"][0]["functions"][0]["color"] = json!("red");
    });
    let (result, exit) = reports.compare(&good, &newer);
    assert_eq!((&result["ok"], exit), (&json!(true), Some(0)));
    assert_eq!(result["same_source"], true);
    assert_eq!(result["after"]["compiler_version"], "9.9.9");
}

/// `f` runs 1,000 times and `g` once, with `between` between the two closures.
fn two_closures(between: &str, f: &str, g: &str) -> String {
    format!(
        "import std.io;\nimport std.string;\n\n\
         fn main() -> Int effects {{ io }} capabilities {{ io }} {{\n    \
         let f = |x: Int| -> Int {{ {f} }};{between}let g = |x: Int| -> Int {{ {g} }};\n    \
         let mut n = 0;\n    for _ in 0..1000 {{ n += f(1); }}\n    \
         print_int(n + g(1));\n    0\n}}\n"
    )
}

#[test]
fn two_closures_on_one_line_are_two_functions() {
    let (cheap, costly) = ("x + 3", "f\"abc{x}\".len()");
    let layouts = [" ", "\n    ", "\n\n    // the other one\n    "];
    for between in layouts {
        let before = two_closures(between, cheap, costly);
        let after = two_closures(between, costly, cheap);
        let reports = Reports::new();
        let (result, code) = reports.compare_programs(&before, &after);
        assert_eq!(summary(&result), [1, 0, 1, 0, 0, 1, 0], "{result:#}");
        let worse = entry(&result, "main::closure#1");
        assert_eq!((&worse["verdict"], code), (&json!("worse"), Some(1)));
        assert_eq!(worse["match"], "key");
        assert_eq!(entry(&result, "main::closure#2")["verdict"], "better");
        let args = ["diff", "--ownership", "--fail-on-regression"];
        let files = ["--before", "before.json", "--after", "after.json"];
        let out = aic(reports.folder.path(), &[&args[..], &files].concat());
        assert_eq!(out.status.code(), Some(1));
        let shown = text(&out.stdout);
        let first = "main.liy:5: main::closure#1: worse\n  more: copy, allocate: ";
        assert!(shown.starts_with(first), "{shown}");
        assert!(shown.ends_with("ownership: 1 worse, 1 better, 1 equal\n"));

        // Another layout of the same program is no change.
        for other in layouts {
            let other = two_closures(other, cheap, costly);
            let (result, code) = compare(&before, &other);
            assert_eq!(summary(&result), [0, 0, 0, 0, 0, 3, 0], "{result:#}");
            assert_eq!((&result["functions"], code), (&json!([]), Some(0)));
        }
    }
}

#[test]
fn a_closure_in_another_one_and_in_an_instance_is_found() {
    let program = |inner: &str| {
        format!(
            "import std.string;\n\nfn twice[T](value: T) -> Int {{\n    \
             let outer = |x: Int| -> Int {{ let inner = |y: Int| -> Int {{ {inner} }}; inner(x) + 1 }};\n    \
             let _ = value;\n    outer(2)\n}}\n\n\
             fn main() -> Int {{ twice(1) + twice(\"a\") }}\n"
        )
    };
    let (result, code) = compare(&program("y"), &program("f\"{y}\".len()"));
    assert_eq!(code, Some(1));
    for types in ["Int", "String"] {
        let inner = entry(&result, &format!("twice::closure#2[{types}]"));
        assert_eq!(inner["begins_in"], inner["key"], "{result:#}");
        let outer = entry(&result, &format!("twice::closure#1[{types}]"));
        assert_eq!(outer["begins_in"], inner["key"], "{result:#}");
    }
}

#[test]
fn methods_with_equal_names_do_not_hide_each_other() {
    let program = |body: &str| {
        format!(
            "import std.string;\n\nstruct Item {{ size: Int }}\n\
             trait Left[T] {{ fn width(self: T) -> Int; }}\n\
             trait Right[T] {{ fn width(self: T) -> Int; }}\n\
             impl Left[Item] {{ fn width(self: Item) -> Int {{ self.size }} }}\n\
             impl Right[Item] {{ fn width(self: Item) -> Int {{ {body} }} }}\n\n\
             fn main() -> Int {{ 0 }}\n"
        )
    };
    let (result, code) = compare(&program("self.size"), &program("f\"{self.size}\".len()"));
    assert_eq!(summary(&result), [1, 0, 0, 0, 0, 2, 0], "{result:#}");
    let worse = entry(&result, "Right[Item]::width");
    assert_eq!((&worse["verdict"], code), (&json!("worse"), Some(1)));
}

#[test]
fn two_programs_can_each_have_a_main_without_a_module() {
    let reports = Reports::new();
    let folder = reports.folder.path();
    let package = |name: &str, body: &str| {
        let folder = folder.join(name);
        fs::create_dir_all(folder.join("src")).expect("make the folder");
        let write = |file: &str, text: &str| {
            fs::write(folder.join(file), text).expect("write the file");
        };
        write(
            "liyana.toml",
            "[package]\nname = \"two\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
        );
        write("src/main.liy", "fn main() -> Int { 0 }\n");
        write(
            "src/tool.liy",
            &format!("import std.string;\n\nfn main() -> Int {{ {body} }}\n"),
        );
        let out = aic(&folder, &["check", ".", FULL, "--json"]);
        reports.save(&format!("{name}.json"), &text(&out.stdout))
    };
    let before = package("before", "0");
    let after = package("after", "f\"{1}\".len() - 1");
    let (result, code) = reports.compare(&before, &after);
    assert_eq!(summary(&result), [1, 0, 0, 0, 0, 1, 0], "{result:#}");
    let worse = entry(&result, "main");
    assert_eq!((&worse["file"], code), (&json!("src/tool.liy"), Some(1)));
}

#[test]
fn the_text_has_one_reason_for_each_function() {
    let reports = Reports::new();
    let before = reports.of("before", SHOP, &[FULL]);
    let after = shop(&[(
        "    item.name\n}",
        "    string.join([item.name, \"!\"], \"\")\n}",
    )]);
    let after = reports.of("after", &after, &[FULL]);
    let args = [
        "diff",
        "--ownership",
        "--before",
        &before,
        "--after",
        &after,
    ];
    let out = aic(reports.folder.path(), &args);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        text(&out.stdout),
        "\
main.liy:26: shop.main::label: worse
  more: detach, copy, allocate, reallocate, retain, release: list#1 main.liy:27:17
  more: copy, allocate: call:string.join#1 main.liy:27:5
main.liy:30: shop.main::line: worse
  because of shop.main::label
  new: detach, copy, allocate, reallocate, retain: call:label#1 main.liy:31:5 > list#1 main.liy:27:17
ownership: 2 worse, 7 equal
"
    );
    let missing = [
        "diff",
        "--ownership",
        "--before",
        "no.json",
        "--after",
        &after,
    ];
    let out = aic(reports.folder.path(), &missing);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(text(&out.stdout), "");
    assert!(text(&out.stderr).starts_with("diff: cannot read no.json: "));
}

#[test]
fn the_two_ways_to_compare_do_not_mix() {
    let folder = tempfile::tempdir().expect("a folder");
    let cases: [&[&str]; 6] = [
        &[],
        &["--ownership"],
        &["--ownership", "--before", "a.json"],
        &["--ownership", "a.json", "b.json"],
        &["--semantic", "--before", "a.json", "--after", "b.json"],
        &["--semantic", "a.liy", "b.liy", "--fail-on-regression"],
    ];
    for args in cases {
        let out = aic(folder.path(), &[&["diff"], args].concat());
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

/// A change of a saved report, and the error for it.
struct Broken {
    name: &'static str,
    edit: fn(&mut Value),
    code: &'static str,
    field: Option<&'static str>,
    key: Option<&'static str>,
}

fn functions_of(report: &mut Value) -> &mut Vec<Value> {
    let functions = report["programs"][0]["functions"].as_array_mut();
    functions.expect("the functions")
}

fn take(value: &mut Value, field: &str) {
    let fields = value.as_object_mut().expect("an object");
    assert!(fields.remove(field).is_some(), "{field}");
}

/// `shop.main::label` is the second function in the report.
const BROKEN: &[Broken] = &[
    Broken {
        name: "no_diagnostics",
        edit: |it| take(it, "diagnostics"),
        code: "not_a_report",
        field: Some("diagnostics"),
        key: None,
    },
    Broken {
        name: "no_error",
        edit: |it| take(it, "error"),
        code: "not_a_report",
        field: Some("error"),
        key: None,
    },
    Broken {
        name: "no_function",
        edit: |it| take(it, "function"),
        code: "not_a_report",
        field: Some("function"),
        key: None,
    },
    Broken {
        name: "no_version",
        edit: |it| take(it, "schema_version"),
        code: "not_a_report",
        field: Some("schema_version"),
        key: None,
    },
    Broken {
        name: "function_is_a_number",
        edit: |it| it["function"] = json!(7),
        code: "not_a_report",
        field: Some("function"),
        key: None,
    },
    Broken {
        name: "other_form",
        edit: |it| it["form"] = json!("long"),
        code: "not_a_report",
        field: Some("form"),
        key: None,
    },
    Broken {
        name: "ok_with_an_error",
        edit: |it| it["error"] = json!({"code": "function_not_found", "message": "no"}),
        code: "not_a_report",
        field: Some("error"),
        key: None,
    },
    Broken {
        name: "ok_without_programs",
        edit: |it| it["programs"] = Value::Null,
        code: "not_a_report",
        field: Some("programs"),
        key: None,
    },
    Broken {
        name: "other_complete",
        edit: |it| it["complete"] = json!(false),
        code: "not_a_report",
        field: Some("complete"),
        key: None,
    },
    Broken {
        name: "no_line",
        edit: |it| take(&mut functions_of(it)[1], "line"),
        code: "not_a_report",
        field: Some("programs[0].functions[1].line"),
        key: Some("shop.main::label"),
    },
    Broken {
        name: "no_way",
        edit: |it| functions_of(it)[1]["witnesses"] = json!({}),
        code: "not_a_report",
        field: Some("programs[0].functions[1].witnesses"),
        key: Some("shop.main::label"),
    },
    Broken {
        name: "no_sites",
        edit: |it| take(&mut functions_of(it)[1], "sites"),
        code: "not_a_report",
        field: Some("programs[0].functions[1].sites"),
        key: Some("shop.main::label"),
    },
    Broken {
        name: "other_share_count",
        edit: |it| functions_of(it)[1]["share_count"] = json!(9),
        code: "not_a_report",
        field: Some("programs[0].functions[1].shares"),
        key: Some("shop.main::label"),
    },
    Broken {
        name: "site_twice",
        edit: |it| {
            let sites = functions_of(it)[1]["sites"].as_array_mut();
            let sites = sites.expect("the sites");
            sites.insert(1, sites[0].clone());
        },
        code: "not_a_report",
        field: Some("programs[0].functions[1].sites[1].key"),
        key: Some("shop.main::label"),
    },
    Broken {
        name: "function_twice",
        edit: |it| {
            let functions = functions_of(it);
            functions.insert(1, functions[0].clone());
        },
        code: "duplicate_function",
        field: Some("programs[0].functions[1]"),
        key: Some("shop.main::first[Int]"),
    },
    Broken {
        name: "function_in_two_programs",
        edit: |it| {
            let mut other = it["programs"][0].clone();
            other["input"] = json!("other.liy");
            let programs = it["programs"].as_array_mut();
            programs.expect("the programs").push(other);
        },
        code: "duplicate_function",
        field: Some("programs[1].functions[0]"),
        key: Some("shop.main::first[Int]"),
    },
];

#[test]
fn a_broken_report_is_an_error_with_its_place() {
    let reports = Reports::new();
    let good = reports.of("good", SHOP, &[FULL]);
    let whole = fs::read_to_string(&good).expect("the report");
    let report: Value = serde_json::from_str(&whole).expect("JSON");
    let refused = |path: &str, broken: &Broken| {
        let Broken { name, code, .. } = broken;
        for (side, before, after) in [("before", path, &*good), ("after", &*good, path)] {
            let (result, exit) = reports.compare(before, after);
            let error = &result["error"];
            assert_eq!((&error["code"], exit), (&json!(code), Some(2)), "{name}");
            assert_eq!(error["report"], side, "{name}");
            assert_eq!(error["file"], path, "{name}");
            assert_eq!(error["field"].as_str(), broken.field, "{name}: {error}");
            assert_eq!(error["key"].as_str(), broken.key, "{name}: {error}");
            let message = error["message"].as_str().expect("a message");
            for part in [Some(path), broken.key].into_iter().flatten() {
                assert!(message.contains(part), "{name}: {message}");
            }
        }
    };
    for broken in BROKEN {
        let mut edited = report.clone();
        (broken.edit)(&mut edited);
        refused(&reports.save(broken.name, &edited.to_string()), broken);
    }
    // The file ends too early, at each of these places.
    for part in [0, 1, 10, whole.len() / 3, whole.len() - 3] {
        let broken = Broken {
            name: "truncated",
            edit: |_| (),
            code: "not_a_report",
            field: None,
            key: None,
        };
        refused(&reports.save("truncated", &whole[..part]), &broken);
    }
}

#[test]
fn a_right_report_with_less_in_it_is_compared() {
    let reports = Reports::new();
    let good = reports.of("good", SHOP, &[FULL]);
    // A function that is new or gone is no error.
    let less = SHOP.replace("fn width(", "fn breadth(");
    let less = reports.of("less", &less.replace(" width(", " breadth("), &[FULL]);
    let (result, exit) = reports.compare(&good, &less);
    assert_eq!((&result["ok"], exit), (&json!(true), Some(0)), "{result:#}");
    // The short form, and a report about one function.
    for (name, args) in [
        ("short", &["--report-ownership"][..]),
        ("one", &[FULL, "--function", "total"]),
    ] {
        let path = reports.of(name, SHOP, args);
        let (result, exit) = reports.compare(&path, &path);
        assert_eq!((&result["ok"], exit), (&json!(true), Some(0)), "{result:#}");
    }
    // Nobody knows what the C function does.
    let unknown = "extern \"C\" fn labs(x: Int) -> Int effects { };\n\n\
                   fn main() -> Int { unsafe { labs(-1) } }\n";
    let unknown = reports.of("unknown", unknown, &[FULL]);
    let report: Value =
        serde_json::from_str(&fs::read_to_string(&unknown).expect("the report")).expect("JSON");
    assert_eq!(
        (&report["ok"], &report["complete"]),
        (&json!(true), &json!(false))
    );
    let (result, exit) = reports.compare(&unknown, &unknown);
    assert_eq!((&result["ok"], exit), (&json!(true), Some(0)), "{result:#}");
}
