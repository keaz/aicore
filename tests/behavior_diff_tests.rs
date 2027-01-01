//! `liyana diff --behavior` calls two versions of a function with the same arguments (#587).
//!
//! The tests that need `z3` are ignored; `make solver-check` runs them.

use std::path::Path;
use std::process::Command;

use jsonschema::JSONSchema;
use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

const SCHEMA: &str = include_str!("../docs/agent-tooling/schemas/behavior-diff.schema.json");

struct Versions {
    dir: TempDir,
    has_solver: bool,
}

impl Versions {
    fn new(old: &str, new: &str) -> Self {
        let dir = tempdir().expect("tempdir");
        for (version, source) in [("old", old), ("new", new)] {
            let main = if source.contains("fn main(") {
                ""
            } else {
                "\nfn main() -> Int { 0 }\n"
            };
            let file = dir.path().join(format!("{version}.liy"));
            std::fs::write(file, format!("{source}{main}")).expect("write source");
        }
        std::fs::create_dir(dir.path().join("empty")).expect("make folder");
        Self {
            dir,
            has_solver: false,
        }
    }

    fn with_solver(mut self) -> Self {
        self.has_solver = true;
        self
    }

    /// The code, the output and the errors of `liyana diff --behavior`.
    fn run(&self, options: &[&str]) -> (Option<i32>, String, String) {
        let mut command = Command::new(support::liyana());
        command
            .args(["diff", "--behavior", "old.liy", "new.liy"])
            .args(options)
            .current_dir(self.dir.path());
        if !self.has_solver {
            command.env("PATH", self.dir.path().join("empty"));
        }
        let output = command.output().expect("run aic");
        let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
        (
            output.status.code(),
            text(output.stdout),
            text(output.stderr),
        )
    }

    fn report(&self, options: &[&str]) -> Value {
        let (_, text, error) = self.run(&[&["--json"], options].concat());
        let report = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}{error}"));
        let schema: Value = serde_json::from_str(SCHEMA).expect("schema");
        let schema = JSONSchema::compile(&schema).expect("a schema");
        if let Err(errors) = schema.validate(&report) {
            let errors = errors.map(|error| format!("{}: {error}", error.instance_path));
            let errors = errors.collect::<Vec<_>>();
            panic!("not as the schema says: {errors:#?}\n{text}");
        }
        report
    }

    /// The entries without their places.
    fn functions(&self) -> Vec<Value> {
        let mut report = self.report(&[]);
        assert_eq!(report["ok"], true, "{report:#}");
        let functions = report["functions"].as_array_mut().expect("functions");
        let functions = functions.iter_mut().map(|entry| {
            let entry = entry.as_object_mut().expect("an object");
            entry.remove("file");
            entry.remove("line");
            Value::Object(entry.clone())
        });
        functions.collect()
    }

    /// The result of the only entry.
    fn result(&self) -> String {
        let functions = self.functions();
        let [only] = functions.as_slice() else {
            panic!("{functions:#?}");
        };
        only["result"].as_str().expect("a result").to_string()
    }
}

fn result(old: &str, new: &str) -> String {
    Versions::new(old, new).result()
}

#[test]
fn a_difference_has_the_shortest_arguments_and_both_results() {
    let old = "fn fee(n: Int) -> Int { if n > 10 { n * 2 } else { 0 } }";
    let versions = Versions::new(old, &old.replace("n >", "n >="));
    let functions = versions.functions();
    assert_eq!(
        functions,
        [json!({
            "function": "fee",
            "changed": "fee",
            "result": "different",
            "calls": functions[0]["calls"],
            "different_calls": 1,
            "example": {
                "arguments": [{"name": "n", "value": "10"}],
                "old": {"returns": "0"},
                "new": {"returns": "20"},
                "found_by": "runs",
            },
        })]
    );
    let (code, text, _) = versions.run(&[]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("    for `n = 10`\n      old returns `0`\n      new returns `20`\n"),
        "{text}"
    );
    let (code, ..) = versions.run(&["--fail-on-difference"]);
    assert_eq!(code, Some(1));
}

/// A stop of the program is a result.
#[test]
fn a_panic_is_a_result() {
    let old = "fn half(n: Int) -> Int { 100 / n }";
    let new = "fn half(n: Int) -> Int { if n == 0 { 0 } else { 100 / n } }";
    let functions = Versions::new(old, new).functions();
    assert_eq!(
        functions[0]["example"],
        json!({
            "arguments": [{"name": "n", "value": "0"}],
            "old": {"stops": "it divides by zero"},
            "new": {"returns": "0"},
            "found_by": "runs",
        })
    );
    let moved = "fn half(n: Int) -> Int { let all = 100; let part = all / n; part }";
    assert_eq!(result(old, moved), "no_difference");
    let other = "import std.vec; fn half(n: Int) -> Int { if n == 0 { [1][5] } else { 100 / n } }";
    let functions = Versions::new(old, other).functions();
    assert_eq!(functions[0]["result"], "no_difference");
    assert_eq!(
        functions[0]["other_stop"],
        json!({
            "arguments": [{"name": "n", "value": "0"}],
            "old": {"stops": "it divides by zero"},
            "new": {"stops": "the index is 5 and the `Vec` has 1 element"},
        })
    );
    let (code, text, _) = Versions::new(old, other).run(&["--fail-on-difference"]);
    assert_eq!(code, Some(0), "{text}");
    let line =
        "    both stop for different reasons for `n = 0`\n      old stops: it divides by zero\n";
    assert!(text.contains(line), "{text}");
    let sum = "fn twice(n: Int) -> Int { n + n }";
    let product = "fn twice(n: Int) -> Int { n * 2 }";
    assert_eq!(result(sum, product), "no_difference");
}

#[test]
fn results_of_many_types_are_compared() {
    for (old, new) in [
        (
            "fn f(n: Int) -> String { if n == 7 { \"a\" } else { \"b\" } }",
            "fn f(n: Int) -> String { if n == 8 { \"a\" } else { \"b\" } }",
        ),
        (
            "enum Size { Small, Large(Int) }
             fn f(n: Int) -> Size { if n < 5 { Size::Small } else { Size::Large(n) } }",
            "enum Size { Small, Large(Int) }
             fn f(n: Int) -> Size { if n < 5 { Size::Small } else { Size::Large(n + 1) } }",
        ),
        (
            "import std.vec; fn f(v: Vec[Int]) -> Vec[Int] { v }",
            "import std.vec; fn f(v: Vec[Int]) -> Vec[Int] { vec.reverse(v) }",
        ),
        (
            "struct P { x: Int, y: Int } fn f(p: P) -> P { P { x: p.x, y: p.y } }",
            "struct P { x: Int, y: Int } fn f(p: P) -> P { P { x: p.y, y: p.x } }",
        ),
        (
            "fn f(x: Float) -> Float { x + 1.0 }",
            "fn f(x: Float) -> Float { x - 1.0 }",
        ),
        (
            "fn f(x: Option[Int]) -> Int { match x { Some(n) => n, None => 0 } }",
            "fn f(x: Option[Int]) -> Int { match x { Some(n) => n, None => 1 } }",
        ),
    ] {
        assert_eq!(result(old, new), "different", "{new}");
    }
}

/// All parts of two results count, also what the `Eq` of the program does not look at.
#[test]
fn equal_results_are_equal_in_all_parts() {
    let flag = "import std.traits;
struct Flag { v: Int }
impl Eq[Flag] { fn eq(self: Flag, other: Flag) -> Bool { true } }
";
    let old = format!("{flag}fn f(a: Int) -> Flag {{ Flag {{ v: a }} }}");
    assert_eq!(
        result(&old, &old.replace("v: a }", "v: 0 - a }")),
        "different"
    );
    // `-0.0 + 0.0` is `0.0`, and NaN is not equal to itself.
    let float = |code: &str| format!("fn f(a: Float, b: Float) -> Float {{ {code} }}");
    assert_eq!(result(&float("a + 0.0"), &float("a")), "different");
    assert_eq!(result(&float("a + b"), &float("b + a")), "no_difference");
    assert_eq!(
        result(&float("a - a"), &float("a * 0.0 - a * 0.0")),
        "no_difference"
    );
    let is_same = |code: &str| format!("fn f(a: Float) -> Bool {{ {code} }}");
    assert_eq!(result(&is_same("a == a"), &is_same("true")), "different");
}

#[test]
fn comments_local_names_and_formatting_are_no_change() {
    let old = "import std.string;
import std.vec;
struct Item { count: Int }
fn total(items: Vec[Item], limit: Int) -> Int requires limit >= 0 ensures result >= 0 {
    let mut sum = 0;
    for item in items {
        let part = match item.count { 0 => 1, n if n < 0 => 0 - n, k => k };
        if part < limit { sum += part; };
    };
    let add = |a: Int| -> Int { a + sum };
    let (first, second) = (add(0), f\"{sum}\");
    if len(second) > 100 { 0 } else { first }
}
fn name(limit: Int) -> String { f\"{limit}\" }
";
    let new = "// The sum of all small items.
import std.string;
import std.vec;

struct Item { count: Int }

fn total(all: Vec[Item], most: Int) -> Int
requires most >= 0
ensures result >= 0 {
    let mut out = 0; // starts with nothing
    for it in all {
        let own = match it.count {
            0 => 1,
            low if low < 0 => 0 - low,
            other => other,
        };
        if own < most {
            out += own;
        };
    };
    let plus = |n: Int| -> Int { n + out };
    let (a, b) = (plus(0), f\"{out}\");
    if len(b) > 100 { 0 } else { a }
}
fn name(most: Int) -> String { f\"{most}\" }
";
    let report = Versions::new(old, new).report(&[]);
    assert_eq!(report["ok"], true, "{report:#}");
    assert_eq!(report["functions"], json!([]), "{report:#}");
    assert_eq!(report["summary"]["unchanged"], 3);
}

/// Two versions that write a field with another name do not write the same data.
#[test]
fn the_name_of_a_field_in_written_data_is_a_change() {
    let old = "import std.json;
#[derive(Serialize)]
struct User { #[name(\"userId\")] id: Int }
#[derive(Serialize)]
enum Shape { Dot, Square { #[name(\"length\")] side: Int } }
fn user(it: User) -> String { match encode(it) { Ok(t) => t.raw, Err(_) => \"\" } }
fn shape(it: Shape) -> String { match encode(it) { Ok(t) => t.raw, Err(_) => \"\" } }
";
    let new = old.replace("userId", "user_id").replace("length", "size");
    let functions = Versions::new(old, &new).functions();
    let names = functions.iter().map(|it| it["function"].as_str().unwrap());
    assert_eq!(names.collect::<Vec<_>>(), ["user", "shape"]);
}

/// The names of a pattern with `|` can change their places.
#[test]
fn a_pattern_with_two_parts_says_which_name_is_which() {
    let old = "enum E { A(Int, Int), B(Int, Int) }
fn f(e: E) -> Int { match e { E::A(x, y) | E::B(x, y) => x * 10 + y } }";
    let new = old.replace("E::B(x, y)", "E::B(y, x)");
    assert_eq!(result(old, &new), "different");
    let renamed = old
        .replace("(x, y)", "(b, a)")
        .replace("x * 10 + y", "b * 10 + a");
    let report = Versions::new(old, &renamed).report(&[]);
    assert_eq!(report["functions"], json!([]), "{report:#}");
}

/// A function whose own code is the same can do something else.
#[test]
fn a_change_reaches_the_functions_that_use_it() {
    let old = "const LIMIT: Int = 3;
trait Rank[T] { fn rank(self: T) -> Int; }
struct Item { n: Int }
impl Rank[Item] { fn rank(self: Item) -> Int { self.n } }
fn low(n: Int) -> Bool { n < LIMIT }
fn by_constant(n: Int) -> Int { if low(n) { 0 } else { 1 } }
fn by_method(item: Item) -> Int { item.rank() }
fn rank_of[T: Rank](value: T) -> Int { value.rank() }
fn by_generic(item: Item) -> Int { rank_of(item) }
fn apart(n: Int) -> Int { n }
";
    let new = old
        .replace("LIMIT: Int = 3", "LIMIT: Int = 4")
        .replace("{ self.n }", "{ self.n + 1 }");
    let functions = Versions::new(old, &new).functions();
    let entries = functions.iter().map(|it| {
        let text = |name: &str| it[name].as_str().unwrap();
        (text("function"), text("changed"), text("result"))
    });
    assert_eq!(
        entries.collect::<Vec<_>>(),
        [
            ("Item::rank", "Item::rank", "different"),
            ("low", "LIMIT", "different"),
            ("by_constant", "LIMIT", "different"),
            ("by_method", "Item::rank", "different"),
            ("rank_of", "Item::rank", "not_compared"),
            ("by_generic", "Item::rank", "not_compared"),
        ]
    );
}

/// A method of a trait without a default body has no code to compare. A default body does.
#[test]
fn the_methods_of_a_trait_are_no_functions() {
    let old = "trait Size[T] {
    fn most(n: Int) -> Int;
    fn twice(self: T) -> Int { 2 }
}
struct Item { n: Int }
impl Size[Item] { fn most(n: Int) -> Int { n } }
fn use_both(item: Item) -> Int { Item::most(3) + item.twice() }
";
    let new = old
        .replace("{ 2 }", "{ 3 }")
        .replace("{ n } }", "{ n + 1 } }");
    let functions = Versions::new(old, &new).functions();
    let entries = functions.iter().map(|it| {
        let reason = it["reason"].as_str().unwrap_or_default();
        (
            it["function"].as_str().unwrap(),
            it["result"].as_str().unwrap(),
            reason,
        )
    });
    assert_eq!(
        entries.collect::<Vec<_>>(),
        [
            ("Size::twice", "not_compared", "it has type parameters"),
            ("Item::most", "different", ""),
            ("use_both", "different", ""),
        ]
    );
}

/// Arguments that only one version accepts say something about the contract, and nothing
/// about the result.
#[test]
fn a_change_of_requires_is_a_change_of_the_contract() {
    let old = "fn part(n: Int) -> Int requires n > 2 { 100 / n }";
    let versions = Versions::new(old, &old.replace("n > 2", "n > 0"));
    let functions = versions.functions();
    assert_eq!(functions[0]["result"], "no_difference");
    let changes = functions[0]["contract_changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1, "{functions:#?}");
    assert_eq!(changes[0]["version"], "new");
    assert_eq!(
        changes[0]["arguments"],
        json!([{"name": "n", "value": "1"}])
    );
    let (code, text, _) = versions.run(&["--fail-on-difference"]);
    assert_eq!(code, Some(0), "{text}");
    let note =
        "a change of the contract does not count for `--fail-on-difference`; use `liyana diff \
         --semantic --fail-on-breaking`";
    assert!(text.contains(note), "{text}");
    assert!(
        versions.report(&[])["notes"]
            .as_array()
            .unwrap()
            .contains(&json!(note)),
        "{text}"
    );
}

#[test]
fn a_function_that_is_not_compared_has_the_reason() {
    let old = "import std.io;
struct Size { n: Int }
fn says(n: Int) -> () effects { io } capabilities { io } { print_int(n) }
fn same[T](x: T) -> T { x }
fn wide(n: Int) -> Int { n }
fn sized(s: Size) -> Int { s.n }
fn gone(n: Int) -> Int { n }
fn slow(n: Int) -> Int { let mut i = 0; while i < 100000 { i += 1; }; i + n }
fn never(n: Int) -> Int requires n > 5 { n }
";
    let new = "import std.io;
struct Size { n: Int, m: Int }
fn says(n: Int) -> () effects { io } capabilities { io } { print_int(n + 1) }
fn same[T](x: T) -> T { let y = x; y }
fn wide(n: Int32) -> Int { 1 }
fn sized(s: Size) -> Int { s.n + s.m }
fn fresh(n: Int) -> Int { n }
fn slow(n: Int) -> Int { let mut i = 0; while i < 100000 { i += 1; }; n + i }
fn never(n: Int) -> Int requires n < 5 { n }
";
    let versions = Versions::new(old, new);
    let reasons = versions.functions();
    let reasons = reasons.iter().filter(|it| it["function"] != "main");
    let reasons = reasons.map(|it| {
        assert_eq!(it["result"], "not_compared", "{it:#}");
        (
            it["function"].as_str().unwrap(),
            it["reason"].as_str().unwrap(),
        )
    });
    let mut reasons = reasons.collect::<Vec<_>>();
    reasons.sort_unstable();
    assert_eq!(
        reasons,
        [
            ("fresh", "only the new version has it"),
            ("gone", "only the old version has it"),
            ("never", "no tried arguments are accepted by both versions"),
            ("same", "it has type parameters"),
            ("says", "it has effects: `io`"),
            ("sized", "the type `Size` in its signature has other parts"),
            ("slow", "the calls need more than 20000 steps"),
            ("wide", "its signature is another one"),
        ]
    );
    let (_, text, _) = versions.run(&[]);
    let line = "new.liy:3: 'says' was not compared: it has effects: `io`";
    assert!(text.contains(line), "{text}");
}

#[test]
fn more_steps_can_be_allowed() {
    let old = "fn slow(n: Int) -> Int { let mut i = 0; while i < 10000 { i += 1; }; i + n }";
    let versions = Versions::new(old, &old.replace("i + n", "i - n"));
    let report = versions.report(&[]);
    assert_eq!(report["max_steps"], 20_000);
    assert_eq!(report["functions"][0]["result"], "not_compared");
    let report = versions.report(&["--max-steps", "1000000"]);
    assert_eq!(report["functions"][0]["result"], "different");
    let (code, _, error) = versions.run(&["--max-steps", "0"]);
    assert_eq!(code, Some(2), "{error}");
}

/// A loop without an end is no result, but the report shows where only one version ended.
#[test]
fn a_loop_that_ends_in_one_version_is_shown() {
    let old = "fn count(n: Int) -> Int { let mut i = 0; while i < n { i += 1; }; i }";
    let versions = Versions::new(old, &old.replace("i += 1", "i -= 1"));
    let functions = versions.functions();
    assert_eq!(functions[0]["result"], "no_difference");
    assert_eq!(
        functions[0]["ended_once"],
        json!({"version": "old", "arguments": [{"name": "n", "value": "1"}]})
    );
}

/// Without the solver, nothing is "equal", and the report says that it did not run.
#[test]
fn without_a_solver_nothing_is_equal() {
    let old = "fn twice(n: Int) -> Int { n * 2 }";
    let versions = Versions::new(old, "fn twice(n: Int) -> Int { 2 * n }");
    let report = versions.report(&[]);
    assert_eq!(report["functions"][0]["result"], "no_difference");
    let reason = "no program `z3` in `PATH`; it must be z3 5.5.0";
    assert_eq!(
        report["solver"],
        json!({"name": "z3", "ran": false, "reason": reason})
    );
    let (code, text, _) = versions.run(&["--fail-on-difference"]);
    assert_eq!(code, Some(0));
    assert!(!text.contains("equal"), "{text}");
    assert!(
        text.contains("gave no difference, which is no proof"),
        "{text}"
    );
    assert!(text.contains(reason), "{text}");
}

#[test]
fn a_version_with_errors_is_not_compared() {
    let versions = Versions::new("fn f() -> Int { 1 }", "fn f() -> Int { true }");
    let (code, text, error) = versions.run(&[]);
    assert_eq!((code, text.as_str()), (Some(1), ""));
    assert!(error.contains("error[E1202]"), "{error}");
    assert!(
        error.contains("diff: the new version has errors"),
        "{error}"
    );
    let report = versions.report(&[]);
    assert_eq!(report["ok"], false);
    assert_eq!(
        (&report["summary"], &report["functions"]),
        (&json!(null), &json!(null))
    );
    assert_eq!(report["error"]["message"], "the new version has errors");
    assert_eq!(report["error"]["diagnostics"][0]["code"], "E1202");
}

/// The files and modules of a project, with the entry module in two folders.
#[test]
fn projects_are_compared_with_their_modules() {
    let dir = tempdir().expect("tempdir");
    let project = |name: &str, body: &str| {
        let root = dir.path().join(name);
        let write = |file: &str, text: &str| {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).expect("make folder");
            std::fs::write(file, text).expect("write");
        };
        write(
            "liyana.toml",
            "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
        );
        write(
            "src/main.liy",
            "module shop.main;\nimport shop.price;\n\
             fn both(n: Int) -> Int { price.of(n) + 1 }\nfn main() -> Int { both(1) }\n",
        );
        let price = format!("module shop.price;\npub fn of(n: Int) -> Int {{ {body} }}\n");
        write("src/price.liy", &price);
        root
    };
    let (old, new) = (project("old", "n * 3"), project("new", "n * 4"));
    let output = Command::new(support::liyana())
        .args(["diff", "--behavior", "--json"])
        .args([&old, &new])
        .output()
        .expect("run aic");
    let report: Value = serde_json::from_slice(&output.stdout).expect("JSON");
    let functions = report["functions"].as_array().expect("functions").iter();
    let functions = functions.map(|it| {
        let file = Path::new(it["file"].as_str().unwrap());
        let file = file.file_name().unwrap().to_str().unwrap();
        (
            file,
            it["function"].as_str().unwrap(),
            it["result"].as_str().unwrap(),
        )
    });
    assert_eq!(
        functions.collect::<Vec<_>>(),
        [
            ("main.liy", "both", "different"),
            ("main.liy", "main", "different"),
            ("price.liy", "of", "different"),
        ]
    );
}

fn proved(old: &str, new: &str) -> Value {
    let functions = Versions::new(old, new).with_solver().functions();
    assert_eq!(functions.len(), 1, "{functions:#?}");
    functions[0].clone()
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn the_solver_proves_that_two_versions_are_equal() {
    for (old, new) in [
        (
            "fn f(n: Int) -> Int { n * 2 }",
            "fn f(n: Int) -> Int { n + n }",
        ),
        (
            "fn f(n: Int) -> Int { if n > 10 { 10 } else { n } }",
            "fn f(n: Int) -> Int { if n >= 10 { 10 } else { n } }",
        ),
        (
            "fn f(a: Int, b: Int) -> Int requires b > 0 { a / b }",
            "fn f(a: Int, b: Int) -> Int requires b >= 0 { let part = a / b; part }",
        ),
        (
            "fn f(x: Option[Int]) -> Option[Int] { x }",
            "fn f(x: Option[Int]) -> Option[Int] { match x { Some(n) => Some(n), None => None } }",
        ),
    ] {
        let entry = proved(old, new);
        assert_eq!(entry["result"], "equal", "{entry:#}");
        assert_eq!(
            entry["proof"],
            json!({
                "by": "z3",
                "proves": ["same_result_when_both_return", "both_return_or_both_stop"],
            })
        );
    }
    let versions = Versions::new(
        "fn f(n: Int) -> Int { n * 2 }",
        "fn f(n: Int) -> Int { 2 * n }",
    );
    let (_, text, _) = versions.with_solver().run(&[]);
    assert!(text.contains("'f' is equal (proved by z3)"), "{text}");
    assert!(text.contains("solver: z3 ran"), "{text}");
}

/// The solver must not say "equal" when only one version stops, and when it does not know
/// a part.
#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn the_solver_proves_nothing_that_is_not_true() {
    // Only an argument that no run tries stops one of the versions.
    let old =
        "fn f(n: Int) -> Int { if n > 700 && n < 777 && n * n == 552049 { 1 / 0 } else { 5 } }";
    let entry = proved(old, "fn f(n: Int) -> Int { 5 }");
    assert_eq!(entry["result"], "different", "{entry:#}");
    assert_eq!(entry["example"]["found_by"], "z3", "{entry:#}");
    assert_eq!(entry["example"]["arguments"][0]["value"], "743");
    // The difference is there on each computer, but not everywhere found.
    let versions = Versions::new(old, "fn f(n: Int) -> Int { 5 }").with_solver();
    let (code, text, _) = versions.run(&["--fail-on-difference"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("because it is not found without `z3`"),
        "{text}"
    );

    // One operation can stop, and the other one cannot, or they round in two ways.
    for (old, new) in [
        ("(a + b) - b", "a"),
        ("a / 2", "a >> 1"),
        ("a % 4", "a & 3"),
        ("let _x = a * 2; b", "b"),
        ("let _x = [1, 2, 3][a & 3]; b", "b"),
        ("let mut x = a; bump(&mut x); x", "a"),
        ("let mut x = a; while x == 918273645 { x = a; }; b", "b"),
        ("first(a)", "0"),
    ] {
        let program = |code: &str| {
            format!(
                "import std.vec;
fn bump(x: RefMut[Int]) -> () {{ *x = *x + 1; }}
fn first(n: Int) -> Int {{ if n > 0 {{ return 5 }} else {{ 0 }} }}
fn f(a: Int, b: Int) -> Int {{ {code} }}
"
            )
        };
        let entry = proved(&program(old), &program(new));
        assert_ne!(entry["result"], "equal", "{old}: {entry:#}");
    }

    // The walk knows nothing about a loop and about texts.
    for (old, new) in [
        (
            "fn f(n: Int) -> Int { let mut i = 0; while i < 3 { i += 1; }; i + n }",
            "fn f(n: Int) -> Int { let mut i = 0; while i < 3 { i += 1; }; n + i }",
        ),
        (
            "fn f(s: String) -> String { s }",
            "fn f(s: String) -> String { let t = s; t }",
        ),
        (
            "struct F { x: Float } fn f(p: F) -> F { p }",
            "struct F { x: Float } fn f(p: F) -> F { F { x: p.x } }",
        ),
    ] {
        let entry = proved(old, new);
        assert_eq!(entry["result"], "no_difference", "{entry:#}");
    }
}

/// Each old version stops for a few arguments that no run tries, at a place that the walk
/// of the solver does not follow in detail. So none of them is "equal" to the new version.
#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn a_stop_at_an_unknown_place_prevents_the_proof() {
    let part = "1 / (n % 100000 - 3959 * 2 - 1)";
    let bodies = [
        format!("for x in [1, 2] {{ let y = {part}; }};"),
        format!("let mut i = 0; while i < 3 {{ i += 1; let y = {part}; }};"),
        "let y = looped(n);".to_string(),
        "let y = again(n);".to_string(),
        "let y = any_type(true, n);".to_string(),
        "let g = |k: Int| -> Int { 1 / (k % 100000 - 3959 * 2 - 1) }; let y = g(n);".to_string(),
        format!("let y = [1].map_vec(|x: Int| -> Int {{ {part} }});"),
        format!("let y = f\"{{{part}}}\";"),
        format!("let y = [{part}];"),
        "let y = part_of(n);".to_string(),
        "while n % 100000 == 3959 * 2 + 1 { };".to_string(),
    ];
    let helpers = format!(
        "import std.string;
import std.vec;
fn looped(n: Int) -> Int {{ let mut i = 0; while i < 3 {{ i += 1; }}; i / (n % 100000 - 3959 * 2 - 1) }}
fn again(n: Int) -> Int {{ if n <= 0 {{ 0 }} else {{ {part} + again(0) }} }}
fn any_type[T](x: T, n: Int) -> Int {{ {part} }}
fn part_of(n: Int) -> Int requires n % 100000 != 3959 * 2 + 1 {{ n }}
"
    );
    let program = |body: &dyn Fn(&str) -> String| {
        let functions = bodies.iter().enumerate();
        let functions = functions.map(|(index, text)| {
            let body = body(text);
            format!("fn f{index}(n: Int) -> Int {{ {body} 5 }}\n")
        });
        helpers.clone() + &functions.collect::<String>()
    };
    let old = program(&|text| text.to_string());
    let new = program(&|_| String::new());
    let functions = Versions::new(&old, &new).with_solver().functions();
    assert_eq!(functions.len(), bodies.len());
    for (entry, body) in functions.iter().zip(&bodies) {
        assert_ne!(entry["result"], "equal", "{body}: {entry:#}");
    }
}
