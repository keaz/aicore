//! The layout of the text that a patch adds (#635).

use super::*;
use crate::formatter::format_source;

/// It has the layout of `liyana fmt`.
const TIDY: &str = r#"module demo.shapes;

import std.io;
import std.string;

/// The side.
const SIDE: Int = 3;

enum Shape {
    Dot,
    Line(Int),
    Box { wide: Int, high: Int },
}

struct Point {
    x: Int,
    y: Int,
}

trait Show[T] {
    fn show(self: T) -> Int;
}

impl Point {
    /// The sum.
    fn sum(self) -> Int {
        self.x + self.y
    }

    fn twice(self) -> Int {
        self.sum() * 2
    }
}

impl Show[Point] {
    fn show(self: Point) -> Int {
        self.x
    }
}

fn size(shape: Shape) -> Int {
    match shape {
        Dot => 0,
        Line(n) => n, // One side.
        Box { wide, high } => {
            // Both sides.
            wide * high
        },
    }
}

/// Not in use.
fn unused(a: Int, b: Int) -> Int requires a > 0 {
    a
}

fn main() -> Int effects { io } capabilities { io } {
    let p = Point {x: 1, y: SIDE};
    println_int(p.twice());
    0
}
"#;

/// Each kind of operation, with texts in another layout. The names say what is special.
fn operations() -> Vec<(&'static str, Value)> {
    let long = "first_number > 0 && second_number > 0 && first_number < second_number && second_number < 1000";
    let params = json!([
        { "name": "first_number", "ty": "Int" },
        { "name": "second_number", "ty": "Int" }
    ]);
    let function = json!({
        "name": "far",
        "visibility": "pub",
        "params": params,
        "return_type": "Int",
        "requires": long,
        "ensures": "result>=first_number",
        "body": "// Why.\nif first_number>1 { second_number } else { first_number } // Which."
    });
    let mut method = function.clone();
    let mut with_self = vec![json!({ "name": "self" })];
    with_self.extend(params.as_array().expect("a list").clone());
    method["params"] = Value::from(with_self);
    method["visibility"] = json!("priv");
    vec![
        (
            "create_file",
            json!({ "kind": "create_file", "target_file": "src/demo/other.liy", "content": "module demo.other;\n// Why.\nfn one()->Int{1}" }),
        ),
        (
            "add_import",
            json!({ "kind": "add_import", "module": "std.math" }),
        ),
        (
            "add_function at the end",
            json!({ "kind": "add_function", "function": function }),
        ),
        (
            "add_function",
            json!({ "kind": "add_function", "after_symbol": "SIDE", "function": function }),
        ),
        (
            "add_function as a method",
            json!({ "kind": "add_function", "after_symbol": "Point::sum", "function": method }),
        ),
        (
            "add_item",
            json!({ "kind": "add_item", "after_symbol": "Shape", "source": "// Two.\nconst A:Int=1; // One.\n/// The other.\nfn other() -> Shape { Shape::Box { wide:1,high:2 } }" }),
        ),
        (
            "add_item without a gap",
            json!({ "kind": "add_item", "source": "struct A { x:Int }\nenum B { C,D }\nfn d() -> B { D() }" }),
        ),
        (
            "add_item as a method",
            json!({ "kind": "add_item", "after_symbol": "Point::twice", "source": "/// Along x.\nfn moved(self,k:Int)->Int{ self.x+k }" }),
        ),
        (
            "add_doc_comment",
            json!({ "kind": "add_doc_comment", "symbol": "Point::twice", "text": "Two times.\n\nThe sum." }),
        ),
        (
            "add_doc_comment with replace",
            json!({ "kind": "add_doc_comment", "symbol": "SIDE", "text": "A side.", "replace": true }),
        ),
        (
            "add_doc_comment that removes",
            json!({ "kind": "add_doc_comment", "symbol": "Point::sum", "replace": true }),
        ),
        (
            "replace_function_body",
            json!({ "kind": "replace_function_body", "target_function": "unused", "new_body": "// First.\nlet c = a+b;\nif c>1 { c } else { a }" }),
        ),
        (
            "replace_function_body of a method",
            json!({ "kind": "replace_function_body", "target_function": "Point::twice", "new_body": "if self.x>1 { self.sum()*2 } else { 0 }" }),
        ),
        (
            "replace_signature",
            json!({ "kind": "replace_signature", "target_function": "unused", "params": [{ "name": "a", "ty": "Int" }, { "name": "other_number", "ty": "Option[ Int ]" }], "requires": "a>0", "ensures": "result>0" }),
        ),
        (
            "replace_signature that gets long",
            json!({ "kind": "replace_signature", "target_function": "unused", "params": [{ "name": "a", "ty": "Int" }, { "name": "the_other_number", "ty": "Int" }], "requires": "a > 0 && the_other_number > 0 && a < the_other_number && the_other_number < 1000" }),
        ),
        (
            "replace_item",
            json!({ "kind": "replace_item", "symbol": "Shape", "source": "enum Shape { Dot, Line(Int), Box { wide:Int,high:Int } // All.\n}" }),
        ),
        (
            "replace_item of a method",
            json!({ "kind": "replace_item", "symbol": "Point::sum", "source": "/// Both.\nfn sum(self) -> Int { self.y+self.x }" }),
        ),
        (
            "replace_item of a block",
            json!({ "kind": "replace_item", "symbol": "impl Show[Point]", "source": "impl Show[Point] { fn show(self:Point)->Int { self.y } }" }),
        ),
        (
            "remove_item",
            json!({ "kind": "remove_item", "symbol": "unused" }),
        ),
        (
            "remove_item of an import",
            json!({ "kind": "remove_item", "import": "std.string" }),
        ),
        (
            "add_match_arm",
            json!({ "kind": "add_match_arm", "target_function": "size", "match_index": 0, "arm_pattern": "Line(n) if n>9", "before_pattern": "Line(n)", "body": "{ let k=n*2; k }" }),
        ),
        (
            "add_match_arm after another",
            json!({ "kind": "add_match_arm", "target_function": "size", "match_index": 0, "arm_pattern": "Box { wide:1, high }", "after_pattern": "Line(n)", "body": "if high>1 { high } else { 1 }" }),
        ),
        (
            "modify_match_arm",
            json!({ "kind": "modify_match_arm", "target_function": "size", "match_index": 0, "arm_pattern": "Line(n)", "new_pattern": "Line( k )", "new_body": "if k>1 { k } else { 1 }" }),
        ),
        (
            "modify_match_arm in its body",
            json!({ "kind": "modify_match_arm", "target_function": "size", "match_index": 0, "arm_pattern": "Box { wide, high }", "new_body": "high*wide" }),
        ),
        (
            "add_field",
            json!({ "kind": "add_field", "target_struct": "Unit", "field": { "name": "z", "ty": "Option[ Int ]" } }),
        ),
    ]
}

/// The text of the operation's file after a preview and after the apply, which agree.
fn after(files: &[(&str, &str)], name: &str, operation: &Value) -> String {
    let project = Project::new(files);
    let file = operation["target_file"].as_str().unwrap_or(MAIN);
    let old = match project.path(file).exists() {
        true => project.text(file),
        false => String::new(),
    };
    let preview = project.patch(PatchMode::Preview, json!([operation]));
    assert!(preview.ok, "{name}: {:#?}", preview.conflicts);
    let mut shown = old;
    for edit in preview.previews.iter().rev() {
        assert_eq!(shown[edit.start..edit.end], edit.before, "{name}");
        shown.replace_range(edit.start..edit.end, &edit.after);
    }
    let response = project.patch(PatchMode::Apply, json!([operation]));
    assert!(response.ok, "{name}: {:#?}", response.conflicts);
    assert_eq!(project.text(file), shown, "{name}");
    shown
}

fn with_unit(source: &str) -> String {
    source.replace("trait Show", "struct Unit {\n    x: Int,\n}\n\ntrait Show")
}

#[test]
fn a_file_with_the_layout_keeps_it_after_each_operation() {
    let source = with_unit(TIDY);
    assert_eq!(format_source(&source, "").expect("format"), source);
    let kinds: BTreeSet<_> = (operations().iter())
        .map(|(_, it)| it["kind"].as_str().expect("a kind").to_string())
        .collect();
    // A new kind of operation needs a row above.
    assert_eq!(kinds.len(), 12, "{kinds:?}");
    for (name, operation) in operations() {
        let new = after(&[(MAIN, &source)], name, &operation);
        assert_eq!(format_source(&new, "").expect("format"), new, "{name}");
        assert_ne!(new, source, "{name}");
        // Each comment of the document is there.
        for comment in [
            "// Why.",
            "// Which.",
            "// One.",
            "// Two.",
            "// First.",
            "// All.",
        ] {
            if operation.to_string().contains(comment) {
                assert!(new.contains(comment), "{name}: {new}");
            }
        }
    }
}

/// The lines of a file with another layout stay, and the new ones have that of `liyana fmt`.
#[test]
fn a_file_with_another_layout_changes_only_in_the_lines_of_the_patch() {
    let source = with_unit(TIDY)
        .replace("const SIDE: Int = 3;", "const SIDE:Int=3;")
        .replace("    self.sum() * 2", "    self.sum()*2")
        .replace("    println_int(p.twice());", "  println_int( p.twice() );");
    let tidy = with_unit(TIDY);
    for (name, operation) in operations() {
        let new = after(&[(MAIN, &source)], name, &operation);
        let of_tidy = after(&[(MAIN, &tidy)], name, &operation);
        if operation["kind"] == "create_file" {
            assert_eq!(new, of_tidy);
            continue;
        }
        // The same patch gives the same new lines in both files.
        let lines = |new: &str, old: &str| -> Vec<String> {
            let mut old: Vec<_> = old.lines().collect();
            let mut added = Vec::new();
            for line in new.lines() {
                match old.iter().position(|it| *it == line) {
                    Some(at) => drop(old.remove(at)),
                    None => added.push(line.to_string()),
                }
            }
            added
        };
        assert_eq!(lines(&new, &source), lines(&of_tidy, &tidy), "{name}");
        let odd = [
            "const SIDE:Int=3;",
            "        self.sum()*2",
            "  println_int( p.twice() );",
        ];
        for line in odd {
            let is_replaced = name == "replace_function_body of a method";
            let is_there = new.lines().any(|it| it == line);
            assert!(is_there || is_replaced, "{name}: {line}");
        }
    }
}

#[test]
fn a_long_signature_and_nested_code_have_the_width_of_their_place() {
    let new = after(&[(MAIN, TIDY)], "far", &operations()[4].1);
    let method = "
    fn far(self, first_number: Int, second_number: Int) -> Int
        requires first_number > 0";
    assert!(new.contains(method), "{new}");
    assert!(new.lines().all(|line| line.len() <= 100), "{new}");

    // Seven levels around an arm in a file that does not have the layout.
    let source = "module demo.main;
fn deep(k: Option[Int]) -> Int {
    let mut n = 0;
    while n < 3 {
        while n < 2 {
            if n < 1 {
                n = match k {
                    None => 1,
                    Some(a) => { a }
                };
            }
            n = n+1;
        }
        n = n+1;
    }
    n
}
fn add_them_up(first: Int, second: Int, third: Int) -> Int {
    first
}
fn main() -> Int {
    0
}
";
    let operation = json!({ "kind": "modify_match_arm", "target_function": "deep", "match_index": 0, "arm_pattern": "None", "new_body": "add_them_up(1111111111, 2222222222, 333333333333333333)" });
    let new = after(&[(MAIN, source)], "deep", &operation);
    let arm = "
                    None => add_them_up(1111111111, 2222222222, 333333333333333333),
                    Some(a) => { a }";
    assert!(new.contains(arm), "{new}");
    let mut operation = operation;
    operation["new_body"] =
        json!("add_them_up(1111111111111, 2222222222222222, 333333333333333333)+n+n");
    let new = after(&[(MAIN, source)], "deep", &operation);
    assert!(new.lines().all(|line| line.len() <= 100), "{new}");
    assert!(new.contains("n = n+1;"), "{new}");
}

/// A header keeps another layout, and one with the layout keeps this.
#[test]
fn a_header_changes_as_it_was_written() {
    let source = "module demo.main;
trait Show[T] {
    fn show(self: T, first_number: Int) -> Int;
}
fn one( a:Int ) -> Int requires a>0 {
    a+1
}
pub fn two(a: Int) -> Int requires a > 0 {
    a+1
}
fn main() -> Int {
    0
}
";
    let long = "first_number > 0 && second_number > 0 && first_number < second_number";
    let change = |name: &str, parts: Value| {
        let mut operation = json!({ "kind": "replace_signature", "target_function": name });
        let fields = operation.as_object_mut().expect("an object");
        fields.extend(parts.as_object().expect("an object").clone());
        after(&[(MAIN, source)], name, &operation)
    };
    let params = json!([
        { "name": "first_number", "ty": "Int" },
        { "name": "second_number", "ty": "Int" }
    ]);
    let parts = json!({ "params": params, "requires": long, "ensures": "result > 0" });
    let new = change("Show::show", parts);
    let expected = format!(
        "    fn show(self: T, first_number: Int, second_number: Int) -> Int\n        requires {long}\n        ensures result > 0;\n"
    );
    let old = "    fn show(self: T, first_number: Int) -> Int;\n";
    assert_eq!(new, source.replace(old, &expected));

    let new = change("one", json!({ "requires": "a>1&&a<9" }));
    let line = "fn one( a:Int ) -> Int requires a > 1 && a < 9 {";
    assert_eq!(
        new,
        source.replace("fn one( a:Int ) -> Int requires a>0 {", line)
    );
    let new = change("two", json!({ "requires": "a>1&&a<9", "effects": ["io"] }));
    let line = "pub fn two(a: Int) -> Int effects { io } requires a > 1 && a < 9 {";
    let old = "pub fn two(a: Int) -> Int requires a > 0 {";
    assert_eq!(new, source.replace(old, line));
}

#[test]
fn texts_with_line_breaks_stay_as_they_are() {
    let source = "fn text() -> String { \"\"\"one\n  two\n      three\"\"\" }";
    for symbol in [None, Some("Point::sum")] {
        let operation = json!({ "kind": "add_item", "after_symbol": symbol, "source": source });
        for file in [TIDY.to_string(), TIDY.replace("Int = 3", "Int=3")] {
            let new = after(&[(MAIN, &file)], "text", &operation);
            assert!(new.contains("one\n  two\n      three\""), "{new}");
        }
    }
}

#[test]
fn operations_after_each_other_keep_the_order_and_the_layout() {
    let add = |name: &str, after: &str| {
        json!({
            "kind": "add_function",
            "after_symbol": after,
            "function": { "name": name, "return_type": "Int", "body": "if SIDE>1 { 1 } else { 2 }" }
        })
    };
    let project = Project::new(&[(MAIN, TIDY)]);
    let operations = json!([
        add("one", "SIDE"),
        add("two", "SIDE"),
        json!({ "kind": "remove_item", "symbol": "unused" }),
        add("three", "one"),
        add("four", "SIDE"),
    ]);
    let document = project.previewed(operations);
    assert!(project.guarded(&document).ok);
    let new = project.text(MAIN);
    assert_eq!(format_source(&new, "").expect("format"), new);
    let places = ["one", "three", "two", "four"].map(|it| new.find(&format!("fn {it}(")));
    assert!(places.is_sorted() && places[0].is_some(), "{new}");
}
