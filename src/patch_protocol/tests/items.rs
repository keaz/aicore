//! The operations that change, replace or remove what is there (#634).

use super::*;

const SHAPES: &str = "module demo.shapes;
import std.io;
import std.string;

/// The side.
const SIDE: Int = 3;

struct Point {
    x: Int,
    y: Int,
}

trait Show[T] {
    fn show(self: T) -> Int;
}

// About the block.
impl Point {
    /// The sum.
    #[no_alloc]
    pub fn sum(self) -> Int {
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

/// Not in use.
fn unused(a: Int, b: Int) -> Int effects { io } requires a > 0 ensures result >= a {
    a
}

fn main() -> Int effects { io } capabilities { io } {
    let p = Point { x: 1, y: SIDE };
    println_int(p.twice());
    0
}
";

fn remove(symbol: &str) -> Value {
    json!({ "kind": "remove_item", "symbol": symbol })
}

fn replace(symbol: &str, source: &str) -> Value {
    json!({ "kind": "replace_item", "symbol": symbol, "source": source })
}

/// `replace_signature` of `unused` with the fields of `parts`.
fn signature(parts: Value) -> Value {
    signature_of("unused", parts)
}

fn signature_of(function: &str, parts: Value) -> Value {
    let mut operation = json!({ "kind": "replace_signature", "target_function": function });
    let fields = operation.as_object_mut().expect("an object");
    fields.extend(parts.as_object().expect("an object").clone());
    operation
}

fn assert_changes(operations: Value, old: &str, new: &str) {
    assert_eq!(SHAPES.matches(old).count(), 1, "{old}");
    assert_eq!(patched(SHAPES, operations), SHAPES.replace(old, new));
}

const HEAD: &str =
    "fn unused(a: Int, b: Int) -> Int effects { io } requires a > 0 ensures result >= a {";

#[test]
fn each_part_of_a_signature_changes_alone() {
    let cases = [
        (
            json!({ "params": [{ "name": "a", "ty": "Int" }] }),
            "fn unused(a: Int) -> Int effects { io } requires a > 0 ensures result >= a {",
        ),
        (
            json!({ "return_type": "Int32", "ensures": "", "params": [{ "name": "a", "ty": "Int32" }], "requires": "" }),
            "fn unused(a: Int32) -> Int32 effects { io } {",
        ),
        (
            json!({ "effects": [] }),
            "fn unused(a: Int, b: Int) -> Int requires a > 0 ensures result >= a {",
        ),
        (
            json!({ "effects": ["io", "fs"], "capabilities": ["io", "fs"] }),
            "fn unused(a: Int, b: Int) -> Int\n    effects { fs, io }\n    capabilities { fs, io }\n    requires a > 0\n    ensures result >= a\n{",
        ),
        (
            json!({ "requires": "a > 0 && b > 0" }),
            "fn unused(a: Int, b: Int) -> Int effects { io } requires a > 0 && b > 0 ensures result >= a {",
        ),
        (
            json!({ "ensures": null, "requires": " " }),
            "fn unused(a: Int, b: Int) -> Int effects { io } ensures result >= a {",
        ),
    ];
    for (parts, new) in cases {
        assert_changes(json!([signature(parts)]), HEAD, new);
    }
}

#[test]
fn repeated_clauses_and_clauses_on_lines_of_their_own() {
    let source = "module demo.main;
fn half(
    // The number.
    a: Int, b: Int
) -> Int
    requires a > 0
    requires b > 0
    ensures result <= a || a < 0
    decreases a
{
    a / 2
}
fn main() -> Int effects { io } {
    half(4, 1)
}
";
    let operation = |parts| json!([signature_of("half", parts)]);
    let new = patched(source, operation(json!({ "requires": "a > b && b > 0" })));
    let old = "    requires a > 0\n    requires b > 0\n";
    assert_eq!(
        new,
        source.replace(old, "    requires a > b && b > 0\n"),
        "{new}"
    );
    let new = patched(source, operation(json!({ "effects": ["io"] })));
    let clause = ") -> Int\n    effects { io }\n    requires a > 0";
    assert!(new.contains(clause), "{new}");
    // The clause for the recursion is not a part of the operation, and stays.
    let new = patched(source, operation(json!({ "requires": "", "ensures": "" })));
    assert!(new.contains(") -> Int\n    decreases a\n{"), "{new}");
    // A list that is the same has no edit, and its comment stays.
    let same = json!([{ "name": "a", "ty": "Int" }, { "name": "b", "ty": "Int" }]);
    let new = patched(
        source,
        operation(json!({ "params": same, "requires": "b > 0" })),
    );
    assert!(new.contains("// The number."), "{new}");
}

#[test]
fn a_method_keeps_its_receiver_and_a_parameter_its_text() {
    let source = "module demo.main;
struct Acc {
    n: Int,
}
impl Acc {
    fn add(&mut self, k: Int) -> () {
        self.n = self.n + k;
    }
}
fn main() -> Int {
    let mut a = Acc { n: 1 };
    a.add(2);
    a.n - 3
}
";
    let params = json!([{ "name": "k", "ty": "Int" }, { "name": "more", "ty": "Int" }]);
    let operations = json!([
        signature_of("Acc::add", json!({ "params": params })),
        { "kind": "replace_function_body", "target_function": "Acc::add", "new_body": "self.n = self.n + k + more;" },
        { "kind": "replace_function_body", "target_function": "main", "new_body": "let mut a = Acc { n: 1 };\na.add(2, 0);\na.n - 3" }
    ]);
    let new = patched(source, operations);
    assert!(
        new.contains("fn add(&mut self, k: Int, more: Int) -> () {"),
        "{new}"
    );

    let params = json!([{ "name": "self" }, { "name": "k", "ty": "Int" }]);
    let (_, kind, message) = refused(
        source,
        json!([signature_of("add", json!({ "params": params }))]),
    );
    assert_eq!(kind, "plan");
    assert!(message.contains("the receiver of a method stays"));
}

#[test]
fn a_signature_that_cannot_change_is_a_conflict() {
    let cases = [
        (json!({}), "requires `params`, `return_type`"),
        (json!({ "return_type": " " }), "non-empty `return_type`"),
        (json!({ "params": [{ "name": "a" }] }), "`a` needs a `ty`"),
        (
            json!({ "params": [{ "name": " ", "ty": "Int" }] }),
            "needs a `name`",
        ),
    ];
    for (parts, expected) in cases {
        let (_, kind, message) = refused(SHAPES, json!([signature(parts)]));
        assert_eq!(kind, "plan");
        assert!(message.contains(expected), "{message}");
    }
}

#[test]
fn a_removed_item_takes_its_attributes_and_its_comment_with_it() {
    let removed = [
        (
            "unused",
            "\n/// Not in use.\nfn unused(a: Int, b: Int) -> Int effects { io } requires a > 0 ensures result >= a {\n    a\n}\n",
        ),
        // An ordinary comment can be about more than one item.
        (
            "impl Show[Point]",
            "\nimpl Show[Point] {\n    fn show(self: Point) -> Int {\n        self.x\n    }\n}\n",
        ),
    ];
    for (symbol, old) in removed {
        assert_changes(json!([remove(symbol)]), old, "");
    }
    // Without a use of the method. The first member of a block has no gap before it.
    let body = json!({ "kind": "replace_function_body", "target_function": "Point::twice", "new_body": "self.x * 2" });
    let new = patched(SHAPES, json!([body, remove("Point::sum")]));
    assert!(
        new.contains("impl Point {\n    fn twice(self) -> Int {\n        self.x * 2\n"),
        "{new}"
    );
    let import = json!({ "kind": "remove_item", "import": "std.string" });
    assert_changes(json!([import]), "import std.string;\n", "");
}

#[test]
fn a_removal_that_leaves_a_use_behind_names_it() {
    let uses = [
        ("SIDE", "SIDE"),
        ("Point::sum", "sum"),
        ("impl Point", "twice"),
    ];
    for (symbol, name) in uses {
        let (index, kind, message) = refused(SHAPES, json!([remove(symbol)]));
        assert_eq!((index, kind.as_str()), (0, "validate_semantics"));
        assert!(message.contains(name), "{symbol}: {message}");
        assert!(message.contains("src/main.liy:"), "{symbol}: {message}");
    }
    let import = json!({ "kind": "remove_item", "import": "std.io" });
    let (_, kind, message) = refused(SHAPES, json!([import]));
    assert_eq!(kind, "validate_semantics");
    assert!(message.contains("println_int"), "{message}");
}

#[test]
fn a_target_that_is_not_there_is_a_conflict() {
    let cases = [
        (remove("nothing"), "`nothing`"),
        (remove("Point::nothing"), "`Point::nothing`"),
        (remove("impl Show[Int]"), "`impl Show[Int]`"),
        (
            json!({ "kind": "remove_item", "import": "std.fs" }),
            "has no `import std.fs;`",
        ),
        (json!({ "kind": "remove_item" }), "`symbol` or `import`"),
        (
            json!({ "kind": "remove_item", "symbol": "SIDE", "import": "std.io" }),
            "not both",
        ),
    ];
    for (operation, expected) in cases {
        let (_, _, message) = refused(SHAPES, json!([operation]));
        assert!(message.contains(expected), "{message}");
    }
    // The name of a method alone does not say which block it is in.
    let mut operation = remove("twice");
    operation["target_file"] = json!(MAIN);
    let (_, _, message) = refused(SHAPES, json!([operation]));
    assert!(message.contains("`impl Point::twice`"), "{message}");
}

#[test]
fn an_item_gets_a_new_text() {
    assert_changes(
        json!([replace("SIDE", "const SIDE: Int = 4;")]),
        "SIDE: Int = 3",
        "SIDE: Int = 4",
    );
    // A new comment takes the place of the old one.
    assert_changes(
        json!([replace(
            "SIDE",
            "/// Longer.\n/// Much.\nconst SIDE: Int = 4;"
        )]),
        "/// The side.\nconst SIDE: Int = 3;",
        "/// Longer.\n/// Much.\nconst SIDE: Int = 4;",
    );
    assert_changes(
        json!([replace(
            "Point::twice",
            "fn twice(self) -> Int {\n    self.x * 2\n}"
        )]),
        "self.sum() * 2",
        "self.x * 2",
    );
    assert_changes(
        json!([replace(
            "impl Show[ Point ]",
            "impl Show[Point] {\n    fn show(self: Point) -> Int {\n        self.y\n    }\n}"
        )]),
        "        self.x\n",
        "        self.y\n",
    );
}

#[test]
fn an_enum_gets_a_variant_together_with_the_arms_for_it() {
    let source = "module demo.main;
enum Color {
    Red,
    Green,
}
fn code(c: Color) -> Int {
    match c {
        Red => 0,
        Green => 1,
    }
}
fn main() -> Int {
    code(Red())
}
";
    let variant = replace("Color", "enum Color {\n    Red,\n    Green,\n    Blue,\n}");
    let (_, kind, message) = refused(source, json!([variant]));
    assert_eq!(kind, "validate_semantics");
    assert!(message.contains("Blue"), "{message}");
    let arm = json!({ "kind": "add_match_arm", "target_function": "code", "match_index": 0, "arm_pattern": "Blue", "body": "2" });
    let new = patched(source, json!([variant, arm]));
    assert!(new.contains("    Green,\n    Blue,\n}"), "{new}");
    assert!(new.contains("Blue => 2,"), "{new}");
}

#[test]
fn the_new_text_of_an_item_must_fit_it() {
    let cases = [
        ("SIDE", "const EDGE: Int = 4;"),
        ("SIDE", "const SIDE: Int = 4;\nconst EDGE: Int = 5;"),
        ("Point::sum", "fn other(self) -> Int {\n    1\n}"),
        ("impl Point", "struct Point {\n    x: Int,\n}"),
        ("Point", "impl Point {\n    fn sum(self) -> Int { 1 }\n}"),
    ];
    for (symbol, source) in cases {
        let (_, kind, message) = refused(SHAPES, json!([replace(symbol, source)]));
        assert_eq!(kind, "plan");
        assert!(message.contains("the same name as"), "{message}");
    }
    let broken = [("SIDE", "const SIDE: Int = ;"), ("Point::sum", "fn sum(")];
    for (symbol, source) in broken {
        let (_, _, message) = refused(SHAPES, json!([replace(symbol, source)]));
        assert!(message.contains("`source` of replace_item has errors"));
    }
}

#[test]
fn a_comment_is_replaced_only_when_the_document_asks() {
    let comment = |replace: bool, text: &str| json!([{ "kind": "add_doc_comment", "symbol": "SIDE", "text": text, "replace": replace }]);
    let (_, _, message) = refused(SHAPES, comment(false, "New."));
    assert!(message.contains("already"), "{message}");
    assert_changes(
        comment(true, "New.\nMore."),
        "/// The side.",
        "/// New.\n/// More.",
    );
    assert_changes(comment(true, ""), "/// The side.\n", "");
    let (_, _, message) = refused(SHAPES, comment(false, ""));
    assert!(message.contains("non-empty `text`"));
    let absent = json!([{ "kind": "add_doc_comment", "symbol": "Point::twice", "text": "", "replace": true }]);
    assert!(refused(SHAPES, absent).2.contains("has no `///` comment"));
    // With `replace`, an item without a comment gets one.
    let twice = json!([{ "kind": "add_doc_comment", "symbol": "Point::twice", "text": "Two.", "replace": true }]);
    assert_changes(
        twice,
        "    fn twice(self)",
        "    /// Two.\n    fn twice(self)",
    );
    let sum = json!([{ "kind": "add_doc_comment", "symbol": "Point::sum", "text": "x and y.", "replace": true }]);
    assert_changes(sum, "    /// The sum.\n", "    /// x and y.\n");
}

#[test]
fn methods_go_into_the_block_after_the_named_one() {
    let operations = json!([
        {
            "kind": "add_function",
            "after_symbol": "Point::sum",
            "function": {
                "name": "product",
                "params": [{ "name": "self" }],
                "return_type": "Int",
                "body": "self.x * self.y"
            }
        },
        {
            "kind": "add_item",
            "after_symbol": "Point::sum",
            "source": "/// Along x.\nfn moved(self, k: Int) -> Int {\n    self.x + k\n}"
        }
    ]);
    let new = "        self.x + self.y
    }

    fn product(self) -> Int {
        self.x * self.y
    }

    /// Along x.
    fn moved(self, k: Int) -> Int {
        self.x + k
    }
";
    assert_changes(operations, "        self.x + self.y\n    }\n", new);

    let twice = json!([{
        "kind": "add_function",
        "after_symbol": "Point::sum",
        "function": { "name": "twice", "params": [{ "name": "self" }], "return_type": "Int", "body": "1" }
    }]);
    let (_, kind, message) = refused(SHAPES, twice);
    assert_eq!(kind, "plan");
    assert!(
        message.contains("`impl Point::twice` already exists"),
        "{message}"
    );
    // Only members go into a block.
    let item = json!([{ "kind": "add_item", "after_symbol": "Point::sum", "source": "struct A {\n    x: Int,\n}" }]);
    assert_eq!(refused(SHAPES, item).1, "plan");
}

#[test]
fn a_name_that_two_blocks_have_needs_the_head_of_the_block() {
    let source = "module demo.main;
trait Show[T] {
    fn show(self: T) -> Int;
}
impl Show[Int] {
    fn show(self: Int) -> Int {
        self
    }
}
impl Show[Bool] {
    fn show(self: Bool) -> Int {
        1
    }
}
fn main() -> Int {
    0
}
";
    let body = |name: &str| json!([{ "kind": "replace_function_body", "target_file": MAIN, "target_function": name, "new_body": "7" }]);
    let (_, _, message) = refused(source, body("show"));
    assert!(message.contains("impl Show[Point]::show"), "{message}");
    // `Show::show` is the one of the trait, which has no body.
    let (_, kind, message) = refused(source, body("Show::show"));
    assert_eq!(kind, "plan");
    assert!(message.contains("has no body"), "{message}");
    for name in ["impl Show[Bool]::show", "Bool::show"] {
        let new = patched(source, body(name));
        assert_eq!(new, source.replace("        1\n", "        7\n"), "{name}");
    }
    // Without the trait, both blocks have the name.
    let user = source.replacen("trait Show[T] {\n    fn show(self: T) -> Int;\n}\n", "", 1);
    let mut operation = remove("Show::show");
    operation["target_file"] = json!(MAIN);
    let (_, _, message) = refused(&user, json!([operation]));
    assert!(message.contains("more than one declaration"), "{message}");
}

#[test]
fn later_operations_see_what_earlier_ones_did() {
    // An item moves, and a later operation changes it at its new place.
    let source = "/// Not in use.\nfn unused(a: Int) -> Int {\n    a\n}";
    let operations = json!([
        remove("unused"),
        { "kind": "add_item", "after_symbol": "SIDE", "source": source },
        { "kind": "replace_function_body", "target_function": "unused", "new_body": "a + 1" }
    ]);
    let new = patched(SHAPES, operations);
    assert!(
        new.contains("const SIDE: Int = 3;\n\n/// Not in use.\nfn unused(a: Int) -> Int {\n    a + 1\n}\n\nstruct Point"),
        "{new}"
    );
    assert_eq!(new.matches("unused").count(), 1);

    // Two items after one anchor, of which the first goes away again, is an overlap.
    let cases = [
        json!([signature(json!({ "effects": [] })), remove("unused")]),
        json!([
            { "kind": "replace_function_body", "target_function": "Point::sum", "new_body": "1" },
            remove("impl Point")
        ]),
        json!([
            replace("SIDE", "const SIDE: Int = 4;"),
            replace("SIDE", "const SIDE: Int = 5;")
        ]),
        json!([function("later", json!("SIDE")), remove("later")]),
        json!([
            signature(json!({ "effects": [] })),
            signature(json!({ "requires": "" }))
        ]),
    ];
    for operations in cases {
        let (index, kind, _) = refused(SHAPES, operations);
        assert_eq!((index, kind.as_str()), (1, "overlap"));
    }
}

#[test]
fn new_items_keep_their_place_when_the_one_before_them_goes() {
    let operations = json!([
        function("one", json!("unused")),
        remove("unused"),
        function("two", json!("one"))
    ]);
    let new = patched(SHAPES, operations);
    let one = new.find("fn one()").expect("one");
    let two = new.find("fn two()").expect("two");
    let main = new.find("fn main()").expect("main");
    assert!(one < two && two < main, "{new}");
    assert!(!new.contains("unused") && !new.contains("\n\n\n"), "{new}");
}

/// The first acceptance criterion: no order of the changes is correct in between.
#[test]
fn one_document_changes_functions_that_call_each_other_and_all_callers() {
    let even = "module demo.even;

/// Whether `n` is even.
pub fn is_even(n: Int) -> Bool requires n >= 0 {
    if n == 0 { true } else { is_odd(n - 1) }
}

fn is_odd(n: Int) -> Bool requires n >= 0 {
    if n == 0 { false } else { is_even(n - 1) }
}

fn old_name() -> Int {
    1
}
";
    let main = "module demo.main;
import demo.even;

fn main() -> Int {
    if is_even(4) { 0 } else { 1 }
}
";
    let project = Project::new(&[("src/demo/even.liy", even), (MAIN, main)]);
    let params = json!([{ "name": "n", "ty": "Int" }, { "name": "step", "ty": "Int" }]);
    let contract = "n >= 0 && step == 1";
    let parts = json!({ "params": params, "requires": contract });
    let body = |name: &str, body: &str| json!({ "kind": "replace_function_body", "target_function": name, "new_body": body });
    let all = [
        signature_of("is_even", parts.clone()),
        signature_of("is_odd", parts),
        body(
            "is_even",
            "if n == 0 { true } else { is_odd(n - step, step) }",
        ),
        body(
            "is_odd",
            "if n == 0 { false } else { is_even(n - step, step) }",
        ),
        body("main", "if is_even(4, 1) { 0 } else { 1 }"),
        remove("old_name"),
    ];
    // Without the change of the caller, nothing changes.
    let without = json!([all[0], all[1], all[2], all[3], all[5]]);
    assert_eq!(project.conflict(without).kind, "validate_semantics");

    let document = project.previewed(json!(all));
    assert_eq!(project.text("src/demo/even.liy"), even);
    let response = project.guarded(&document);
    assert!(response.ok, "{:#?}", response.conflicts);
    let new = project.text("src/demo/even.liy");
    assert!(
        new.contains("pub fn is_even(n: Int, step: Int) -> Bool requires n >= 0 && step == 1 {"),
        "{new}"
    );
    assert!(new.contains("/// Whether `n` is even."));
    assert!(!new.contains("old_name"));
    assert!(project.text(MAIN).contains("is_even(4, 1)"));
}

#[test]
fn a_test_that_uses_the_old_form_refuses_the_patch() {
    let library =
        "module demo.main;\npub fn one(a: Int) -> Int {\n    a\n}\npub fn main() -> Int {\n    0\n}\n";
    let test = "import demo.main;\n#[test]\nfn it_is_one() -> () {\n    assert_eq(one(1), 1);\n}\n";
    let broken =
        "import demo.main;\n// About one.\n#[test]\nfn it_is_two() -> () {\n    assert_eq(2, two());\n}\n";
    let manifest = "[package]\nname = \"demo\"\nmain = \"src/main.liy\"\n";
    let project = Project::new(&[
        ("liyana.toml", manifest),
        (MAIN, library),
        ("tests/one_test.liy", test),
        // It has an error already, so it says nothing about the patch.
        ("tests/broken_test.liy", broken),
        // An error is what this one is for.
        ("tests/compile-fail/one.liy", test),
    ]);
    let params = json!([{ "name": "a", "ty": "Int" }, { "name": "b", "ty": "Int" }]);
    let change = signature_of("one", json!({ "params": params }));
    let conflict = project.conflict(json!([change]));
    assert_eq!(conflict.kind, "validate_semantics");
    assert!(
        conflict.message.contains("tests/one_test.liy"),
        "{}",
        conflict.message
    );

    let fixed = json!({ "kind": "replace_function_body", "target_file": "tests/one_test.liy", "target_function": "it_is_one", "new_body": "assert_eq(one(1, 2), 1);" });
    let response = project.patch(PatchMode::Apply, json!([change, fixed]));
    assert!(response.ok, "{:#?}", response.conflicts);
}

/// A receipt has the files that only a check outside of `src` reads.
#[test]
fn a_receipt_has_the_tests_that_the_patch_looked_at() {
    let library =
        "module demo.main;\npub fn one(a: Int) -> Int {\n    a\n}\npub fn main() -> Int {\n    0\n}\n";
    let test = "import demo.main;\n#[test]\nfn it_is_one() -> () {\n    assert_eq(one(1), 1);\n}\n";
    let project = Project::new(&[
        (
            "liyana.toml",
            "[package]\nname = \"demo\"\nmain = \"src/main.liy\"\n",
        ),
        (MAIN, library),
        ("tests/one_test.liy", test),
    ]);
    let clause = signature_of("one", json!({ "requires": "a > 0" }));
    let document = project.previewed(json!([clause]));
    fs::write(
        project.path("tests/one_test.liy"),
        test.replace("1), 1", "0), 0"),
    )
    .expect("write in the meantime");
    let stale = project.stale(&document);
    assert_eq!(stale.reason, StaleReason::FilesChanged);
}

#[test]
fn a_removal_leaves_one_gap_at_most() {
    let removed = |source: &str, symbol: &str| patched(source, json!([remove(symbol)]));
    let main = "fn main() -> Int {\n    0\n}\n";
    let one = "const A: Int = 1; // The first.\n";
    let two = "const B: Int = 2;\n";
    // The first item of a file, the last one, and one between items without a gap.
    assert_eq!(removed(&format!("{one}\n{main}"), "A"), main);
    assert_eq!(removed(&format!("{main}\n\n{two}"), "B"), main);
    assert_eq!(
        removed(&format!("{two}{one}{main}"), "A"),
        format!("{two}{main}")
    );
    // The larger gap goes away, so a group of items stays together.
    let head = "module demo.main;\n\n";
    assert_eq!(
        removed(&format!("{head}{one}{two}\n{main}"), "A"),
        format!("{head}{two}\n{main}")
    );
    // Other items on the same line stay.
    let line = "const A: Int = 1; const B: Int = 2; const C: Int = 3;\n";
    assert_eq!(
        removed(&format!("{line}{main}"), "B"),
        format!("const A: Int = 1; const C: Int = 3;\n{main}")
    );
    // The last member of a block.
    let block = "struct P {\n    x: Int,\n}\n\nimpl P {\n    fn a(self) -> Int {\n        1\n    }\n\n    fn b(self) -> Int {\n        2\n    }\n}\n\n";
    let last = "\n    fn b(self) -> Int {\n        2\n    }\n";
    assert_eq!(
        removed(&format!("{block}{main}"), "P::b"),
        format!("{}{main}", block.replace(last, ""))
    );
}

#[test]
fn a_member_of_a_trait_and_a_generic_function_change_their_signature() {
    let source = "module demo.main;
trait Scale[T] {
    fn scale(self: T, k: Int) -> Int;
}
struct P {
    x: Int,
}
impl Scale[P] {
    fn scale(self: P, k: Int) -> Int {
        self.x * k
    }
}
fn first[T](a: T, b: T,) -> T where T: Scale {
    a
}
fn main() -> Int {
    let one = first(P { x: 1 }, P { x: 2 });
    one.x - 1
}
";
    let params = json!([{ "name": "k", "ty": "Int" }, { "name": "more", "ty": "Int" }]);
    let part = |name| {
        let mut operation = signature_of(name, json!({ "params": params }));
        operation["target_file"] = json!(MAIN);
        operation
    };
    // The trait alone does not fit its blocks any more.
    let (_, kind, message) = refused(source, json!([part("Scale::scale")]));
    assert_eq!(kind, "validate_semantics");
    assert!(message.contains("scale"), "{message}");
    let operations = json!([part("Scale::scale"), part("P::scale")]);
    let new = patched(source, operations);
    let expected = source.replace(", k: Int)", ", k: Int, more: Int)");
    assert_eq!(new, expected);
    let same = json!([{ "name": "a", "ty": "T" }, { "name": "b", "ty": "T" }]);
    let parts = json!({ "params": same, "requires": "true" });
    let new = patched(source, json!([signature_of("first", parts)]));
    let expected = "fn first[T](a: T, b: T,) -> T where T: Scale requires true {";
    assert!(new.contains(expected), "{new}");
}

#[test]
fn a_generic_block_has_the_names_without_its_parameters() {
    let source = "module demo.main;
trait Size[T] {
    fn size(self: T) -> Int;
}
struct Stack[T] {
    top: Option[T],
}
impl[T] Stack[T] {
    fn depth(self) -> Int {
        1
    }
}
impl[T] Size[Stack[T]] {
    fn size(self: Stack[T]) -> Int {
        2
    }
}
fn main() -> Int {
    0
}
";
    let body = |name: &str| json!([{ "kind": "replace_function_body", "target_function": name, "new_body": "7" }]);
    for (name, old) in [
        ("Stack::depth", "        1\n"),
        ("impl[T] Stack[T]::depth", "        1\n"),
        ("Stack::size", "        2\n"),
        ("impl[T] Size[ Stack[T] ]::size", "        2\n"),
    ] {
        let new = patched(source, body(name));
        assert_eq!(new, source.replace(old, "        7\n"), "{name}");
    }
}

/// One document with each kind of operation on something that is there.
#[test]
fn a_receipt_works_with_every_operation() {
    let project = Project::new(&[(MAIN, SHAPES)]);
    let operations = json!([
        signature(json!({ "effects": [], "return_type": "Int" })),
        replace("SIDE", "const SIDE: Int = 4;"),
        replace("impl Show[Point]", "impl Show[Point] {\n    fn show(self: Point) -> Int {\n        self.y\n    }\n}"),
        { "kind": "add_doc_comment", "symbol": "Point::sum", "text": "x and y.", "replace": true },
        { "kind": "add_function", "after_symbol": "Point::sum", "function": { "name": "one", "params": [{ "name": "self" }], "return_type": "Int", "body": "1" } },
        { "kind": "remove_item", "import": "std.string" },
        replace("Point::twice", "fn twice(self) -> Int {\n    self.sum() + self.one()\n}")
    ]);
    let document = project.previewed(operations.clone());
    let response = project.guarded(&document);
    assert!(response.ok, "{:#?}", response.conflicts);
    assert!(project.text(MAIN).contains("self.sum() + self.one()"));

    // The same operations in another order are another document.
    let project = Project::new(&[(MAIN, SHAPES)]);
    let mut document = project.previewed(operations);
    document.operations.swap(0, 1);
    assert_eq!(
        project.stale(&document).reason,
        StaleReason::OtherOperations
    );
    // An error in the last operation stops all of them.
    let unknown = json!([replace("SIDE", "const SIDE: Int = 4;"), remove("nothing")]);
    assert_eq!(project.conflict(unknown).operation_index, 1);
}
