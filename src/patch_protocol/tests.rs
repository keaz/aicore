use std::fs;
use std::path::PathBuf;

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

use super::write::{with_fault, Fault};
use super::*;

mod items;
mod layout;

struct Project(TempDir);

const MAIN: &str = "src/main.liy";

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let project = Self(tempdir().expect("tempdir"));
        for (name, text) in files {
            let path = project.path(name);
            fs::create_dir_all(path.parent().expect("a folder")).expect("mkdir");
            fs::write(path, text).expect("write source");
        }
        project
    }

    fn path(&self, name: &str) -> PathBuf {
        machine_paths::canonical_machine_path_buf(&self.0.path().join(name))
    }

    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).expect("read source")
    }

    fn patch(&self, mode: PatchMode, operations: Value) -> PatchResponse {
        let document = json!({ "operations": operations });
        let document = serde_json::from_value(document).expect("a patch document");
        apply_patch_document(self.0.path(), &document, mode, false).expect("a response")
    }

    /// The operations with the receipt of a preview.
    fn previewed(&self, operations: Value) -> PatchDocument {
        let document = json!({ "operations": operations });
        let mut document = serde_json::from_value(document).expect("a patch document");
        let preview = apply_patch_document(self.0.path(), &document, PatchMode::Preview, true);
        let preview = preview.expect("a response");
        assert!(preview.ok, "conflicts: {:#?}", preview.conflicts);
        assert_eq!(preview.protocol_version, "1.1");
        document.receipt = preview.receipt;
        document
    }

    fn guarded(&self, document: &PatchDocument) -> PatchResponse {
        let response = apply_patch_document(self.0.path(), document, PatchMode::Apply, true);
        response.expect("a response")
    }

    /// Refuses to apply the document because of its receipt, and changes nothing.
    fn stale(&self, document: &PatchDocument) -> StalePreview {
        let before = self.state();
        let mut response = self.guarded(document);
        assert_eq!(self.state(), before);
        assert!(!response.ok && response.files_changed.is_empty());
        assert_eq!(response.conflicts.len(), 1, "{:#?}", response.conflicts);
        let conflict = response.conflicts.remove(0);
        assert_eq!(conflict.kind, "receipt");
        assert!(conflict.message.contains("make a new preview"));
        let stale = conflict.stale.expect("a reason");
        assert_eq!(conflict.file, stale.paths.first().cloned());
        stale
    }

    /// Every file and folder with the text of the files.
    fn state(&self) -> BTreeMap<PathBuf, Option<String>> {
        let mut state = BTreeMap::new();
        let mut folders = vec![self.0.path().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).expect("read folder") {
                let path = entry.expect("an entry").path();
                if path.is_dir() {
                    folders.push(path.clone());
                }
                let text = fs::read_to_string(&path).ok();
                state.insert(path, text);
            }
        }
        state
    }

    /// Refuses the patch in both modes, changes nothing, and gives the one conflict.
    fn conflict(&self, operations: Value) -> PatchConflict {
        let before = self.state();
        self.patch(PatchMode::Preview, operations.clone());
        let mut response = self.patch(PatchMode::Apply, operations);
        assert!(!response.ok);
        assert!(response.files_changed.is_empty());
        assert_eq!(self.state(), before);
        assert_eq!(response.conflicts.len(), 1, "{:#?}", response.conflicts);
        response.conflicts.remove(0)
    }
}

/// `source` after the operations.
fn patched(source: &str, operations: Value) -> String {
    let project = Project::new(&[(MAIN, source)]);
    let response = project.patch(PatchMode::Apply, operations);
    assert!(response.ok, "conflicts: {:#?}", response.conflicts);
    project.text(MAIN)
}

fn refused(source: &str, operations: Value) -> (usize, String, String) {
    let conflict = Project::new(&[(MAIN, source)]).conflict(operations);
    (conflict.operation_index, conflict.kind, conflict.message)
}

fn function(name: &str, after: Value) -> Value {
    json!({
        "kind": "add_function",
        "after_symbol": after,
        "function": { "name": name, "return_type": "Int", "body": "1" }
    })
}

const RESULT: &str = "module demo.patch;
struct Config {
    port: Int
}
fn handle_result(x: Result[Int, Int]) -> Int {
    match x {
        Ok(v) => v,
        Err(e) => e,
    }
}
fn main() -> Int {
    handle_result(Ok(1))
}
";

#[test]
fn patch_document_preview_and_apply_modify_source() {
    let project = Project::new(&[(MAIN, RESULT)]);
    let operations = json!([
        {
            "kind": "add_field",
            "target_file": MAIN,
            "target_struct": "Config",
            "field": { "name": "timeout", "ty": "Int" }
        },
        {
            "kind": "modify_match_arm",
            "target_function": "handle_result",
            "match_index": 0,
            "arm_pattern": "Err(e)",
            "new_body": "0 - e"
        },
        {
            "kind": "add_function",
            "after_symbol": "handle_result",
            "function": {
                "name": "validate_port",
                "visibility": "pub",
                "params": [{ "name": "c", "ty": "Config" }],
                "return_type": "Bool",
                "body": "c.port >= 0"
            }
        }
    ]);

    let preview = project.patch(PatchMode::Preview, operations.clone());
    assert!(preview.ok, "conflicts: {:#?}", preview.conflicts);
    assert_eq!(preview.mode, "preview");
    let file = machine_paths::canonical_machine_path(&project.path(MAIN));
    assert_eq!(preview.files_changed, [file.as_str()]);
    assert!(preview.applied_edits.iter().all(|edit| edit.file == file));
    assert!(format_patch_response_text(&preview).contains("patch preview"));
    assert_eq!(project.text(MAIN), RESULT);

    let apply = project.patch(PatchMode::Apply, operations);
    assert!(apply.ok, "conflicts: {:#?}", apply.conflicts);
    assert_eq!(apply.applied_edits, preview.applied_edits);
    let expected = RESULT
        .replace("port: Int\n", "port: Int,\n    timeout: Int,\n")
        .replace("Err(e) => e", "Err(e) => 0 - e")
        .replace(
            "}\nfn main",
            "}\n\npub fn validate_port(c: Config) -> Bool {\n    c.port >= 0\n}\nfn main",
        );
    assert_eq!(project.text(MAIN), expected);
}

#[test]
fn patch_document_rejects_unknown_fields_and_values() {
    let read = |function: Value| {
        let operation = json!({ "kind": "add_function", "function": function });
        serde_json::from_value::<PatchDocument>(json!({ "operations": [operation] }))
            .map_err(|error| error.to_string())
    };
    let error = read(json!({ "name": "f", "return_type": "Int", "body": "0", "unexpected": 1 }));
    assert!(error.expect_err("an unknown field").contains("unexpected"));
    let error =
        read(json!({ "name": "f", "return_type": "Int", "body": "0", "visibility": "public" }));
    assert!(error.expect_err("an unknown value").contains("pub(crate)"));
}

/// The acceptance of issue 531: a function in a new file, its import, and an arm that
/// calls it.
#[test]
fn one_document_adds_a_function_in_a_new_file_its_import_and_an_arm() {
    let main = "module demo.main;

fn key(k: Int) -> Int {
    match k {
        1 => 10,
        _ => 0,
    }
}

fn main() -> Int {
    key(1)
}
";
    let project = Project::new(&[(MAIN, main)]);
    let operations = |body: &str| {
        json!([
            {
                "kind": "create_file",
                "target_file": "src/demo/keys.liy",
                "content": "module demo.keys;\n"
            },
            {
                "kind": "add_function",
                "target_file": "src/demo/keys.liy",
                "function": {
                    "name": "divide",
                    "visibility": "pub",
                    "params": [{ "name": "k", "ty": "Int" }],
                    "return_type": "Int",
                    "body": body
                }
            },
            { "kind": "add_import", "module": "demo.keys" },
            {
                "kind": "add_match_arm",
                "target_function": "key",
                "match_index": 0,
                "arm_pattern": "2",
                "body": "divide(k)"
            }
        ])
    };

    let conflict = project.conflict(operations("true"));
    assert_eq!(conflict.kind, "validate_semantics");
    // The program uses the new file only after the import.
    assert_eq!(conflict.operation_index, 1);

    let response = project.patch(PatchMode::Apply, operations("100 / k"));
    assert!(response.ok, "conflicts: {:#?}", response.conflicts);
    assert_eq!(response.files_changed.len(), 2);
    assert_eq!(
        project.text("src/demo/keys.liy"),
        "module demo.keys;\n\npub fn divide(k: Int) -> Int {\n    100 / k\n}\n"
    );
    let expected = main
        .replace("demo.main;\n", "demo.main;\n\nimport demo.keys;\n")
        .replace("1 => 10,\n", "1 => 10,\n        2 => divide(k),\n");
    assert_eq!(project.text(MAIN), expected);
    // Nothing else is left in the folders.
    assert_eq!(project.state().len(), 4);
}

#[test]
fn operations_with_one_anchor_keep_the_order_of_the_document() {
    let source = "fn main() -> Int {\n    0\n} // the end\n\nfn last() -> Int {\n    0\n}\n\n\n";
    let text = patched(
        source,
        json!([
            function("first", json!("main")),
            function("first_a", json!("first")),
            function("second", json!("main")),
            function("first_b", json!("first")),
            function("end_a", Value::Null),
            function("third", json!("main")),
            function("end_b", Value::Null),
        ]),
    );
    let names: Vec<_> = text
        .lines()
        .filter_map(|line| line.strip_prefix("fn "))
        .filter_map(|line| line.split('(').next())
        .collect();
    let expected = [
        "main", "first", "first_a", "first_b", "second", "third", "last", "end_a", "end_b",
    ];
    assert_eq!(names, expected);
    assert!(text.contains("} // the end\n\nfn first() -> Int {\n    1\n}\n\nfn first_a()"));
    assert!(text.ends_with("fn end_b() -> Int {\n    1\n}\n"));
    assert!(!text.contains("\n\n\n"));
}

#[test]
fn items_go_after_every_kind_of_item() {
    let source = "const A: Int = 1; // one\ntype Id = Int;\nfn main() -> Int {\n    A\n}\n";
    let text = patched(
        source,
        json!([
            { "kind": "add_item", "after_symbol": "A", "source": "const B: Int = 2; // two\n" },
            { "kind": "add_item", "after_symbol": "Id", "source": "enum Key {\n    Digit { d: Int },\n    Clear,\n}" },
            function("f", json!("B")),
        ]),
    );
    let expected = "const A: Int = 1; // one

const B: Int = 2; // two

fn f() -> Int {
    1
}
type Id = Int;

enum Key {
    Digit { d: Int },
    Clear,
}
fn main() -> Int {
    A
}
";
    assert_eq!(text, expected);

    let refusal = |source_of_item: &str| {
        refused(
            source,
            json!([{ "kind": "add_item", "source": source_of_item }]),
        )
    };
    let (_, kind, message) = refusal("const A: Int = 2;");
    assert_eq!(kind, "plan");
    assert!(message.starts_with("`A` already exists"), "{message}");
    assert!(refusal("import std.io;").2.contains("no `import`"));
    assert!(refusal("// only a comment").2.contains("has no item"));
    assert!(refusal("struct {").2.contains("has errors"));
    let (_, _, message) = refused(source, json!([function("f", json!("missing"))]));
    assert!(message.contains("`missing`"), "{message}");
}

#[test]
fn an_import_goes_after_the_others_and_is_added_once() {
    let import = json!({ "kind": "add_import", "module": "std.vec" });
    let rest = "fn main() -> Int {\n    0\n}\n";
    for (before, after) in [
        ("", "import std.vec;\n\n"),
        ("module a.b;\n", "module a.b;\n\nimport std.vec;\n\n"),
        (
            "module a.b;\n\nimport std.io; // out\n\n",
            "module a.b;\n\nimport std.io; // out\nimport std.vec;\n\n",
        ),
        (
            "import std.vec;\nimport std.io;\n",
            "import std.vec;\nimport std.io;\n",
        ),
    ] {
        let text = patched(&format!("{before}{rest}"), json!([import, import]));
        assert_eq!(text, format!("{after}{rest}"));
    }
    for module in ["", "std.", "std.io; import std.vec", "std io"] {
        let operation = json!([{ "kind": "add_import", "module": module }]);
        let (_, kind, message) = refused(rest, operation);
        assert_eq!(kind, "plan");
        assert!(message.contains("not the path of a module"), "{message}");
    }
}

#[test]
fn a_comment_goes_above_the_whole_item() {
    let source = "module a.b;\n#[deprecated]\npub fn old() -> Int {\n    0\n}\nfn main() -> Int {\n    0\n}\n";
    let comment = |symbol: &str| json!({ "kind": "add_doc_comment", "symbol": symbol, "text": "One.\n\nTwo." });
    let plain = source.replace("#[deprecated]\n", "");
    let text = patched(&plain, json!([comment("old")]));
    let expected = "module a.b;\n/// One.\n///\n/// Two.\npub fn old()";
    assert!(text.starts_with(expected), "{text}");
    let (index, kind, message) = refused(&text, json!([comment("main"), comment("old")]));
    assert_eq!((index, kind.as_str()), (1, "plan"));
    assert!(message.contains("already"), "{message}");
}

#[test]
fn a_new_body_replaces_the_whole_block() {
    let source = "trait Named {\n    fn name(self) -> String;\n}\nfn main() -> Int {\n    let x = 1;\n    x\n}\n";
    let body = |target: &str, body: &str| json!({ "kind": "replace_function_body", "target_function": target, "new_body": body });
    let text = patched(
        source,
        json!([body(
            "main",
            "let text = r\"a\n  b\";\n\nif text == \"\" {\n    1\n} else {\n    0\n}\n"
        )]),
    );
    // The second line of the string keeps its spaces.
    let expected = "fn main() -> Int {
    let text = r\"a
  b\";

    if text == \"\" {
        1
    } else {
        0
    }
}
";
    assert!(text.ends_with(expected), "{text}");
    let (_, _, message) = refused(source, json!([body("name", "\"\"")]));
    assert!(message.contains("has no body"), "{message}");
    let (_, _, message) = refused(source, json!([body("missing", "1")]));
    assert!(message.contains("missing"), "{message}");

    // The new body would drop the change of the arm.
    let (index, kind, _) = refused(
        RESULT,
        json!([
            {
                "kind": "modify_match_arm",
                "target_function": "handle_result",
                "match_index": 0,
                "arm_pattern": "Err(e)",
                "new_body": "0"
            },
            body("handle_result", "1")
        ]),
    );
    assert_eq!((index, kind.as_str()), (1, "overlap"));
}

fn arm(pattern: &str, after: Value) -> Value {
    json!({
        "kind": "add_match_arm",
        "target_function": "f",
        "match_index": 0,
        "arm_pattern": pattern,
        "body": "9",
        "after_pattern": after
    })
}

fn with_match(arms: &str) -> String {
    format!(
        "fn f(x: Int) -> Int {{\n    match x {{{arms}}}\n}}\nfn main() -> Int {{\n    f(1)\n}}\n"
    )
}

#[test]
fn an_arm_goes_before_the_one_that_takes_the_rest() {
    let end = "\n    ";
    for (arms, operations, expected) in [
        (
            " 1 => 1, _ => 0 ",
            json!([arm("2", Value::Null), arm("3", Value::Null)]),
            " 1 => 1, 2 => 9, 3 => 9, _ => 0 ".to_string(),
        ),
        (
            " n => n ",
            json!([arm("2", Value::Null)]),
            " 2 => 9, n => n ".to_string(),
        ),
        (
            &format!("\n        1 => 1,\n        n if n > 1 => {{\n            2\n        }}\n        _ => 0{end}"),
                        json!([
                arm("2", json!("1")),
                arm("5", json!("2")),
                arm("3", json!("n")),
                arm("4", json!("1")),
                arm("6", json!("2"))
            ]),
            format!("\n        1 => 1,\n        2 => 9,\n        5 => 9,\n        6 => 9,\n        4 => 9,\n        n if n > 1 => {{\n            2\n        }},\n        3 => 9,\n        _ => 0{end}"),
        ),
    ] {
        let text = patched(&with_match(arms), operations);
        assert_eq!(text, with_match(&expected));
    }
}

#[test]
fn an_arm_goes_after_the_last_one() {
    let source = |arms: &str| {
        format!("fn f(x: Bool) -> Int {{\n    match x {{\n        true => 1{arms}\n    }}\n}}\nfn main() -> Int {{\n    f(true)\n}}\n")
    };
    let mut first = arm("false if x", Value::Null);
    first["before_pattern"] = json!("true");
    let text = patched(&source(",\n        false => 2"), json!([first]));
    let expected =
        source(",\n        false => 2").replace("true =>", "false if x => 9,\n        true =>");
    assert_eq!(text, expected);
    first["after_pattern"] = json!("true");
    assert!(refused(&source(""), json!([first]))
        .2
        .contains("or `before_pattern`"));

    for (before, after) in [
        ("", ",\n        false => 9,"),
        (",", ",\n        false => 9,"),
        (" // yes", ", // yes\n        false => 9,"),
        (", // yes", ", // yes\n        false => 9,"),
    ] {
        // Without the new arm the program has an error.
        let text = patched(&source(before), json!([arm("false", Value::Null)]));
        assert_eq!(text, source(after));
    }
}

#[test]
fn an_arm_that_cannot_be_found_or_added_is_a_conflict() {
    let source = with_match(" 1 => 1, n if n > 5 => 5, n if n > 3 => 3, n => n ");
    let modify = |pattern: &str, new_pattern: Value, new_body: Value| {
        json!([{
            "kind": "modify_match_arm",
            "target_function": "f",
            "match_index": 0,
            "arm_pattern": pattern,
            "new_pattern": new_pattern,
            "new_body": new_body
        }])
    };
    let null = Value::Null;
    for (operations, part) in [
        (json!([arm("1", null.clone())]), "has an arm `1` already"),
        (
            json!([arm("7", json!("6"))]),
            "available arms: 1, n if n > 5, n if n > 3, n",
        ),
        (
            modify("1", null.clone(), null.clone()),
            "requires `new_pattern` or",
        ),
        (
            modify("1", json!(" "), null.clone()),
            "non-empty `new_pattern`",
        ),
        (modify("1", json!("n if n > 3"), null.clone()), "already"),
        (modify("8", null.clone(), json!("1")), "was not found"),
    ] {
        let (_, kind, message) = refused(&source, operations);
        assert_eq!(kind, "plan");
        assert!(message.contains(part), "{message}");
    }

    let source = with_match(" 1 => 1, n if n > 5 => 5, _ => 0 ");
    let (_, _, message) = refused(&source, modify("n", json!("m"), null.clone()));
    assert!(message.contains("has the guard `if n > 5`"), "{message}");
    let text = patched(
        &source,
        modify("n if n > 5", json!("m if m > 6"), json!("m")),
    );
    assert_eq!(text, with_match(" 1 => 1, m if m > 6 => m, _ => 0 "));
    // The name of the pattern is enough for a new body.
    let text = patched(&source, modify("n", null, json!("6")));
    assert_eq!(text, with_match(" 1 => 1, n if n > 5 => 6, _ => 0 "));

    let mut far = arm("7", Value::Null);
    far["match_index"] = json!(1);
    assert!(refused(&source, json!([far])).2.contains("out of range"));
}

#[test]
fn patch_conflict_is_reported_for_missing_struct() {
    let operation = json!([{
        "kind": "add_field",
        "target_file": MAIN,
        "target_struct": "Missing",
        "field": { "name": "timeout", "ty": "Int" }
    }]);
    assert_eq!(refused(RESULT, operation).1, "plan");
}

/// The program has errors after the first operation, and none after the last one.
#[test]
fn only_the_end_of_the_document_has_to_pass_the_type_check() {
    let source = "struct P {\n    x: Int\n}\nfn main() -> Int {\n    P { x: 1 }.x\n}\n";
    let field = json!({
        "kind": "add_field",
        "target_struct": "P",
        "field": { "name": "y", "ty": "Int" }
    });
    let body = json!({
        "kind": "replace_function_body",
        "target_function": "main",
        "new_body": "P { x: 1, y: 2 }.y"
    });
    let text = patched(source, json!([field, body]));
    assert!(text.contains("P {x: 1, y: 2}.y"));

    // The conflict names the operation that brought the error.
    let other = function("other", json!("main"));
    let (index, kind, message) = refused(source, json!([other, field, function("f", json!("P"))]));
    assert_eq!((index, kind.as_str()), (1, "validate_semantics"));
    assert!(!message.contains("without the patch"), "{message}");
}

#[test]
fn patch_semantic_validation_rejects_invalid_function_body() {
    let mut broken = function("broken", json!("main"));
    broken["function"]["body"] = json!("true");
    let (index, kind, message) = refused(RESULT, json!([broken]));
    assert_eq!((index, kind.as_str()), (0, "validate_semantics"));
    assert!(message.contains("semantic validation failed"), "{message}");

    let source = RESULT.replace("Ok(1)", "Ok(true)");
    let (_, _, message) = refused(&source, json!([function("f", json!("main"))]));
    assert!(message.contains("without the patch too"), "{message}");
}

#[test]
fn a_file_that_the_program_does_not_use_is_checked_too() {
    let main = "module app.main;\nimport util.main;\nfn main() -> Int {\n    twice(1)\n}\n";
    let manifest = |name: &str, rest: &str| {
        format!("[package]\nname = \"{name}\"\nmain = \"src/main.liy\"\n{rest}")
    };
    let project = Project::new(&[
        (
            "app/liyana.toml",
            &manifest("app", "\n[dependencies]\nutil = { path = \"../util\" }\n"),
        ),
        ("app/src/main.liy", main),
        (
            "app/src/lib.liy",
            "module app.lib;\nfn one() -> Int {\n    1\n}\n",
        ),
        ("util/liyana.toml", &manifest("util", "")),
        (
            "util/src/main.liy",
            "module util.main;\npub fn twice(x: Int) -> Int {\n    x + x\n}\n",
        ),
    ]);
    let patch = |body: &str| {
        let operation = json!({
            "kind": "replace_function_body",
            "target_function": "one",
            "new_body": body
        });
        let document = json!({ "operations": [operation] });
        let document = serde_json::from_value(document).expect("a patch document");
        apply_patch_document(&project.path("app"), &document, PatchMode::Apply, false)
            .expect("a response")
    };
    let response = patch("missing()");
    assert_eq!(response.conflicts[0].kind, "validate_semantics");
    assert!(response.conflicts[0].message.contains("lib.liy"));
    // The dependency is outside of the project.
    let response = patch("2");
    assert!(response.ok, "conflicts: {:#?}", response.conflicts);
}

#[test]
fn patch_overlapping_match_arm_operations_are_rejected() {
    let modify = |body: &str| {
        json!({
            "kind": "modify_match_arm",
            "target_function": "handle_result",
            "match_index": 0,
            "arm_pattern": "Err(e)",
            "new_body": body
        })
    };
    let (index, kind, _) = refused(RESULT, json!([modify("0 - e"), modify("e + 1")]));
    assert_eq!((index, kind.as_str()), (1, "overlap"));
}

#[test]
fn a_new_file_must_be_free_and_in_the_project() {
    let project = Project::new(&[(MAIN, RESULT)]);
    let create = |file: &str| json!({ "kind": "create_file", "target_file": file, "content": "" });
    for (file, part) in [
        (MAIN, "exists already"),
        ("src/notes.txt", "ends in `.liy`, or in `.aic`"),
        ("../other.liy", "not in the project"),
        ("src/new/../../../other.liy", "not in the project"),
        ("src/main.liy/x.liy", "is a file"),
    ] {
        let conflict = project.conflict(json!([create(file)]));
        assert_eq!(conflict.kind, "resolve_target");
        assert!(conflict.message.contains(part), "{}", conflict.message);
    }
    let conflict = project.conflict(json!([create("src/a.liy"), create("src/a.liy")]));
    assert_eq!(conflict.operation_index, 1);
    let bad = json!([{ "kind": "create_file", "target_file": "src/a.liy", "content": "fn" }]);
    assert_eq!(project.conflict(bad).kind, "validate");
}

/// Two old files and a new one in a new folder.
fn write_operations() -> Value {
    json!([
        {
            "kind": "create_file",
            "target_file": "new/folder/file.liy",
            "content": "fn three() -> Int {\n    3\n}\n"
        },
        {
            "kind": "replace_function_body",
            "target_file": "a/one.liy",
            "target_function": "one",
            "new_body": "11"
        },
        {
            "kind": "replace_function_body",
            "target_file": "z/two.liy",
            "target_function": "two",
            "new_body": "22"
        }
    ])
}

fn write_project() -> Project {
    Project::new(&[
        ("a/one.liy", "fn one() -> Int {\n    1\n}\n"),
        ("z/two.liy", "fn two() -> Int {\n    2\n}\n"),
    ])
}

#[test]
fn a_failed_write_leaves_every_file_as_it_was() {
    let project = write_project();
    let before = project.state();
    let last = project.path("z/two.liy");
    for (fault, kind) in [
        (Fault::Stage(last), "write_prepare"),
        (Fault::Replace(0), "commit"),
        (Fault::Replace(1), "commit"),
        (Fault::Replace(2), "commit"),
    ] {
        let response = with_fault(fault, || {
            project.patch(PatchMode::Apply, write_operations())
        });
        assert!(!response.ok && response.files_changed.is_empty());
        assert_eq!(response.conflicts.len(), 1);
        assert_eq!(response.conflicts[0].kind, kind);
        assert_eq!(project.state(), before);
    }
    let response = project.patch(PatchMode::Apply, write_operations());
    assert!(response.ok, "conflicts: {:#?}", response.conflicts);
    assert!(project.text("z/two.liy").contains("22"));
    // Three files and four folders, and no temporary file.
    assert_eq!(project.state().len(), 7);
}

#[test]
fn a_file_that_changes_in_the_meantime_stops_the_patch() {
    for file in ["a/one.liy", "new/folder/file.liy"] {
        let project = write_project();
        let path = project.path(file);
        let other = "fn other() -> Int {\n    0\n}\n";
        let write = move || fs::write(&path, other).expect("write in the meantime");
        let response = with_fault(Fault::Meanwhile(Box::new(write)), || {
            project.patch(PatchMode::Apply, write_operations())
        });
        assert!(!response.ok);
        assert_eq!(response.conflicts[0].kind, "precondition");
        assert_eq!(project.text(file), other);
        assert!(!project.text("z/two.liy").contains("22"));
    }
}

#[cfg(unix)]
#[test]
fn a_patched_file_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt;
    let project = Project::new(&[(MAIN, RESULT)]);
    let path = project.path(MAIN);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).expect("set the mode");
    let response = project.patch(PatchMode::Apply, json!([function("f", json!("main"))]));
    assert!(response.ok, "conflicts: {:#?}", response.conflicts);
    let mode = fs::metadata(&path).expect("metadata").permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
}

const APP: &str = "module app.main;
import app.lib;
fn main() -> Int {
    one()
}
";

/// A program of two files, and a file that no program uses.
fn app() -> Project {
    Project::new(&[
        (MAIN, APP),
        (
            "src/app/lib.liy",
            "module app.lib;\npub fn one() -> Int {\n    1\n}\n",
        ),
        (
            "notes/other.liy",
            "module app.other;\nfn other() -> Int {\n    0\n}\n",
        ),
    ])
}

/// Changes the main file and creates one.
fn app_operations() -> Value {
    json!([
        {
            "kind": "replace_function_body",
            "target_file": MAIN,
            "target_function": "main",
            "new_body": "one() + 1"
        },
        {
            "kind": "create_file",
            "target_file": "src/app/new.liy",
            "content": "module app.new;\nfn new() -> Int {\n    0\n}\n"
        }
    ])
}

#[test]
fn a_fresh_receipt_allows_the_apply() {
    let project = app();
    let document = project.previewed(app_operations());
    let receipt = document.receipt.as_ref().expect("a receipt");
    let file = |name: &str| display_path(&project.path(name));
    for name in [MAIN, "src/app/lib.liy"] {
        assert!(receipt.files[&file(name)].is_some(), "{name}");
    }
    let packages = ["liyana.toml", "liyana.lock", "aic.toml", "aic.lock"];
    for name in packages.into_iter().chain(["src/app/new.liy"]) {
        assert_eq!(receipt.files[&file(name)], None, "{name}");
    }
    assert!(!receipt.files.contains_key(&file("notes/other.liy")));

    // Files that the patch does not depend on.
    fs::write(project.path("notes/other.liy"), "fn").expect("write");
    fs::write(project.path("notes/more.liy"), "module app.more;\n").expect("write");
    fs::write(project.path("README.md"), "text").expect("write");
    let response = project.guarded(&document);
    assert!(response.ok, "conflicts: {:#?}", response.conflicts);
    assert_eq!(response.protocol_version, "1.1");
    assert_eq!(response.receipt, None);
    assert_eq!(response.files_changed.len(), 2);
    assert!(project.text(MAIN).contains("one() + 1"));

    // The project is the one after the patch now.
    let stale = project.guarded(&document).conflicts;
    let reasons: Vec<_> = stale.iter().filter_map(|it| it.stale.as_ref()).collect();
    assert_eq!(reasons[0].reason, StaleReason::FilesChanged);
    assert_eq!(reasons[1].reason, StaleReason::FilesAdded);
}

#[test]
fn a_changed_project_refuses_the_receipt() {
    type Change = fn(&Project);
    let cases: [(Change, StaleReason, &str); 6] = [
        (
            |it| fs::write(it.path(MAIN), APP.replace("one()", "one() + 11")).expect("write"),
            StaleReason::FilesChanged,
            MAIN,
        ),
        (
            |it| {
                let text = it.text("src/app/lib.liy").replace('1', "2");
                fs::write(it.path("src/app/lib.liy"), text).expect("write");
            },
            StaleReason::FilesChanged,
            "src/app/lib.liy",
        ),
        (
            |it| fs::write(it.path("src/app/new.liy"), "module app.new;\n").expect("write"),
            StaleReason::FilesAdded,
            "src/app/new.liy",
        ),
        (
            |it| fs::remove_file(it.path("src/app/lib.liy")).expect("remove"),
            StaleReason::FilesRemoved,
            "src/app/lib.liy",
        ),
        (
            |it| fs::remove_file(it.path(MAIN)).expect("remove"),
            StaleReason::FilesRemoved,
            MAIN,
        ),
        (
            |it| {
                let manifest = "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n";
                fs::write(it.path("liyana.toml"), manifest).expect("write");
            },
            StaleReason::FilesAdded,
            "liyana.toml",
        ),
    ];
    for (change, reason, path) in cases {
        let project = app();
        let document = project.previewed(app_operations());
        change(&project);
        let stale = project.stale(&document);
        assert_eq!(stale.reason, reason, "{path}");
        assert_eq!(stale.paths, [display_path(&project.path(path))]);
    }
}

#[test]
fn an_operation_that_searches_its_symbol_depends_on_all_sources() {
    let operations = json!([{ "kind": "add_doc_comment", "symbol": "one", "text": "One." }]);
    let document = |project: &Project| project.previewed(operations.clone());

    let project = app();
    let previewed = document(&project);
    fs::write(project.path("notes/other.liy"), "fn").expect("write");
    let stale = project.stale(&previewed);
    assert_eq!(stale.reason, StaleReason::FilesChanged);
    assert_eq!(
        stale.paths,
        [display_path(&project.path("notes/other.liy"))]
    );

    // A second function with the name would make the operation ambiguous.
    let project = app();
    let previewed = document(&project);
    let second = "module app.second;\nfn one() -> Int {\n    0\n}\n";
    fs::write(project.path("notes/second.liy"), second).expect("write");
    let stale = project.stale(&previewed);
    assert_eq!(stale.reason, StaleReason::FilesAdded);
    assert_eq!(
        stale.paths,
        [display_path(&project.path("notes/second.liy"))]
    );
}

#[test]
fn a_receipt_belongs_to_its_operations_project_and_compiler() {
    let project = app();
    let document = project.previewed(app_operations());
    let with = |change: &dyn Fn(&mut PatchDocument)| {
        let mut document = document.clone();
        change(&mut document);
        document
    };
    let receipt = |change: fn(&mut PatchReceipt)| {
        with(&|document| change(document.receipt.as_mut().expect("a receipt")))
    };
    for (document, reason) in [
        (with(&|it| it.receipt = None), StaleReason::Missing),
        (
            with(&|it| it.operations.reverse()),
            StaleReason::OtherOperations,
        ),
        (
            with(&|it| drop(it.operations.pop())),
            StaleReason::OtherOperations,
        ),
        (
            receipt(|it| it.compiler = "0.0.1".to_string()),
            StaleReason::OtherCompiler,
        ),
        (
            receipt(|it| it.protocol_version = "1.9".to_string()),
            StaleReason::OtherCompiler,
        ),
        (
            receipt(|it| it.edits.insert(0, '0')),
            StaleReason::OtherEdits,
        ),
        // The file of the type check is not in the receipt.
        (
            receipt(|it| it.files.retain(|path, _| !path.ends_with("lib.liy"))),
            StaleReason::FilesAdded,
        ),
    ] {
        assert_eq!(project.stale(&document).reason, reason);
    }
    let copy = app();
    assert_eq!(copy.stale(&document).reason, StaleReason::OtherProject);
    assert!(project.guarded(&document).ok);
}

#[test]
fn a_receipt_is_checked_without_the_version_too() {
    let project = app();
    let document = project.previewed(app_operations());
    let path = project.path("patch.json");
    let run = |text: &str| {
        fs::write(&path, text).expect("write the document");
        run_patch(project.0.path(), &path, PatchMode::Apply, false).expect("a response")
    };
    fs::write(project.path(MAIN), APP.replace("one()", "2")).expect("write");
    let text = serde_json::to_string(&document).expect("a document");
    let response = run(&text);
    assert_eq!(response.protocol_version, "1.1");
    assert_eq!(response.conflicts[0].kind, "receipt");

    let response = run(&text.replace("\"compiler\"", "\"compilers\""));
    assert_eq!(response.protocol_version, "1.1");
    let stale = response.conflicts[0].stale.as_ref().expect("a reason");
    assert_eq!(stale.reason, StaleReason::Malformed);
    assert!(response.conflicts[0].message.contains("compilers"));

    // An error in an operation is no error of the receipt.
    let response = run(&text.replace("\"new_body\"", "\"body\""));
    assert_eq!(response.protocol_version, "1.0");
    assert_eq!(response.conflicts[0].kind, "document");
    assert!(response.conflicts[0]
        .message
        .contains("unknown field `body`"));

    // A new preview of the same document does not look at the old receipt.
    let preview = run_patch(project.0.path(), &path, PatchMode::Preview, false);
    assert!(!preview.expect("a response").ok);
    fs::write(&path, &text).expect("write the document");
    let preview = run_patch(project.0.path(), &path, PatchMode::Preview, false);
    let preview = preview.expect("a response");
    assert!(preview.ok && preview.receipt.is_some());
    assert_ne!(preview.receipt, document.receipt);
}

#[test]
fn a_dependency_that_changes_during_the_apply_stops_it() {
    let project = app();
    let document = project.previewed(app_operations());
    let path = project.path("src/app/lib.liy");
    let newer = "module app.lib;\npub fn one() -> Int {\n    3\n}\n";
    let write = move || fs::write(&path, newer).expect("write in the meantime");
    let response = with_fault(Fault::Meanwhile(Box::new(write)), || {
        project.guarded(&document)
    });
    let stale = response.conflicts[0].stale.as_ref().expect("a reason");
    assert_eq!(stale.reason, StaleReason::FilesChanged);
    assert_eq!(project.text("src/app/lib.liy"), newer);
    assert_eq!(project.text(MAIN), APP);
    // The three sources in four folders, without a new or a temporary file.
    assert_eq!(project.state().len(), 6);
}

#[test]
fn a_file_that_changes_at_the_last_moment_keeps_its_new_text() {
    let project = write_project();
    let path = project.path("z/two.liy");
    let newer = "fn two() -> Int {\n    222\n}\n";
    let write = move || fs::write(&path, newer).expect("write in the meantime");
    // The two files before this one have their new text already.
    let response = with_fault(Fault::AtTheLastMoment(2, Box::new(write)), || {
        project.patch(PatchMode::Apply, write_operations())
    });
    assert_eq!(response.conflicts[0].kind, "commit");
    assert!(response.conflicts[0]
        .message
        .contains("changed a moment ago"));
    assert_eq!(project.text("z/two.liy"), newer);
    assert!(!project.text("a/one.liy").contains("11"));
    assert_eq!(project.state().len(), 4);
}
