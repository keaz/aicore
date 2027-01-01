//! `liyana scaffold` and `liyana synthesize` write programs that compile.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use tempfile::{tempdir, TempDir};

mod support;

fn run_aic(args: &[&str], dir: &Path) -> (bool, String, String) {
    let output = Command::new(support::liyana())
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run aic");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let (stdout, stderr) = (text(&output.stdout), text(&output.stderr));
    (output.status.success(), stdout, stderr)
}

/// A project with one source file and one file of specs.
fn project(source: &str, specs: &str) -> TempDir {
    let dir = tempdir().expect("tempdir");
    let write = |name: &str, text: &str| {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().expect("folder")).expect("make folder");
        fs::write(path, text).expect("write");
    };
    write(
        "liyana.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    );
    write("src/main.liy", source);
    write("specs/all.liy", specs);
    dir
}

fn synthesize(dir: &Path, name: &str) -> Value {
    let args = ["synthesize", "--from", "spec", name, "--json"];
    let (is_ok, stdout, stderr) = run_aic(&args, dir);
    assert!(is_ok, "{name}: {stderr}");
    serde_json::from_str(&stdout).expect("json")
}

fn content<'v>(response: &'v Value, kind: &str) -> &'v str {
    let artifacts = response["artifacts"].as_array().expect("artifacts");
    let found = artifacts.iter().find(|it| it["kind"] == kind);
    found.expect("artifact")["content"]
        .as_str()
        .expect("content")
}

/// Runs the test file of each response in a folder of its own.
fn run_fixtures(responses: &[Value]) {
    let dir = tempdir().expect("tempdir");
    for (index, response) in responses.iter().enumerate() {
        let fixture = content(response, "attribute-test-fixture");
        fs::write(dir.path().join(format!("case_{index}.liy")), fixture).expect("write");
    }
    let (is_ok, stdout, stderr) = run_aic(&["test", ".", "--json"], dir.path());
    assert!(is_ok, "{stdout}\n{stderr}");
    let report: Value = serde_json::from_str(&stdout).expect("json");
    assert_eq!(report["failed"], 0, "{stdout}");
    assert!(report["passed"].as_u64() >= Some(responses.len() as u64));
}

/// The names of the primitive types in the reference, and `()`.
fn primitive_types() -> Vec<String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let text = fs::read_to_string(root.join("docs/reference/types.md")).expect("read");
    let start = "- Primitive built-in types include ";
    let line = text.lines().find_map(|line| line.strip_prefix(start));
    let list = line.expect("the list of types").split(". ").next();
    let names = list.expect("a sentence").split('`').skip(1).step_by(2);
    let names: Vec<String> = names.map(str::to_string).collect();
    assert!(names.len() >= 18 && names.contains(&"Float".to_string()));
    names
}

#[test]
fn skeletons_of_each_primitive_type_compile() {
    let types = primitive_types();
    let dir = tempdir().expect("tempdir");
    let mut program = String::from("fn main() -> Int { 0 }\n");
    let mut specs = String::new();
    for (index, ty) in types.iter().enumerate() {
        let args = ["scaffold", "fn", &format!("f{index}")];
        let param = format!("x:{ty}");
        let args = [&args[..], &["--param", &param, "--return", ty]].concat();
        let (is_ok, stdout, stderr) = run_aic(&args, dir.path());
        assert!(is_ok, "{ty}: {stderr}");
        program.push_str(&stdout);
        specs.push_str(&format!("spec fn s{index}(x: {ty}) -> {ty} {{\n}}\n"));
    }
    fs::write(dir.path().join("main.liy"), program).expect("write");
    let (is_ok, stdout, stderr) = run_aic(&["check", "main.liy"], dir.path());
    assert!(is_ok, "{stdout}\n{stderr}");

    let app = project("module app.main;\nfn main() -> Int { 0 }\n", &specs);
    let names = (0..types.len()).map(|index| format!("s{index}"));
    let responses: Vec<_> = names.map(|name| synthesize(app.path(), &name)).collect();
    run_fixtures(&responses);
}

#[test]
fn skeletons_know_the_types_of_the_project_and_of_std() {
    let source = "module app.main;
import std.box;
import std.bytes;
type UserId = Int;
newtype Meters = Int;
type Port = Int where 1 <= self;
struct Pair(Int, Float) invariant self.0 > 0;
struct Origin;
struct Server { port: Port, load: UInt8, tags: (Bool, Char), data: Bytes } invariant port >= 80
enum Tree { Node(Box[Tree]), Leaf(Pair) }
fn main() -> Int { 0 }
";
    let specs = "spec fn ids(id: UserId, far: Meters) -> UserId {
    requires id > 3 && far.0 > 5
}
spec fn places(pair: Pair, origin: Origin, port: Port) -> Port {
    requires pair.0 >= 7 && port > 1024
}
spec fn small(x: UInt8, y: Int8) -> UInt8 {
    requires x >= 0 && y <= 127 && x < 10
}
spec fn tree(server: Server, tree: Tree) -> Result[(Tree, Float32), ()] {
}
spec fn data(bytes: Bytes, all: Vec[Option[UserId]]) -> Map[String, Bytes] {
}
spec fn half(x: Float) -> Float {
    requires x > 0.5
    ensures result >= 0.0
}
";
    let app = project(source, specs);
    let names = ["ids", "places", "small", "tree", "data", "half"];
    let responses = names.map(|name| synthesize(app.path(), name));
    run_fixtures(&responses);
    let small = content(&responses[2], "attribute-test-fixture");
    // No `UInt8` is below 0 and no `Int8` is above 127, so one bound is left to break.
    assert_eq!(small.matches("#[should_panic]").count(), 1, "{small}");
    let function = content(&responses[4], "function");
    assert!(
        function.starts_with("import std.bytes;\nimport std.map;\nimport std.vec;\n"),
        "{function}"
    );
}

#[test]
fn the_specs_of_the_example_have_tests_that_run() {
    let example = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/e7/spec_first");
    let read = |name: &str| fs::read_to_string(example.join(name)).expect("read");
    let project = project(&read("src/main.liy"), &read("specs/price_after.liy"));
    let path = "specs/validate_user.liy";
    fs::write(project.path().join(path), read(path)).expect("write");
    let responses = ["price_after", "validate_user"].map(|name| emit(project.path(), name));
    let forms = responses.each_ref().map(form);
    assert_eq!(forms, ["imports-project", "self-contained"]);
    assert_eq!(failed_tests(project.path()), [""; 0]);
}

fn emit(dir: &Path, name: &str) -> Value {
    let args = [
        "synthesize",
        "--from",
        "spec",
        name,
        "--emit-dir",
        ".",
        "--json",
    ];
    let (is_ok, stdout, stderr) = run_aic(&args, dir);
    assert!(is_ok, "{name}: {stderr}");
    serde_json::from_str(&stdout).expect("json")
}

fn form(response: &Value) -> &str {
    let form = response["artifacts"][1]["form"].as_str();
    form.expect("the form of the tests")
}

/// Runs the tests of a project, and gives the names of those that fail.
fn failed_tests(dir: &Path) -> Vec<String> {
    let (_, stdout, stderr) = run_aic(&["test", ".", "--json"], dir);
    let report: Value = serde_json::from_str(&stdout).expect(&stderr);
    assert!(report["total"].as_u64() > Some(0), "{stdout}");
    let cases = report["cases"].as_array().expect("cases").iter();
    let failed = cases.filter(|it| it["passed"] != true);
    let names = failed.map(|it| it["file"].as_str().expect("file").rsplit("::").next());
    names.map(|it| it.expect("name").to_string()).collect()
}

const SHOP: &str = "module app.shop;
import std.map;
import std.string;
pub enum Mode { Fast, Slow }
pub struct User { pub age: Int, pub mode: Mode }
pub effect db;
pub fn is_even(x: Int) -> Bool { x % 2 == 0 }
pub fn half(x: Int) -> Int requires is_even(x) && x > 10 { x / 2 }
pub fn older(user: User) -> User requires user.mode == Slow { User { age: user.age + 1, mode: Fast } }
pub fn stored(names: Vec[String]) -> Int effects { db } capabilities { db } { 1 }
pub(crate) fn named(name: String) -> String requires string.len(name) > 0 { name }
fn hidden(x: Int) -> Int { x }
";

const SHOP_SPECS: &str = "spec fn half(x: Int) -> Int {
    requires is_even(x) && x > 10
    ensures result * 2 == x
}
spec fn older(user: User) -> User {
    requires user.mode == Slow
    ensures result.age == old(user.age) + 1 && result.mode == Fast
}
spec fn stored(names: Vec[String]) -> Int {
    ensures result >= 0
}
spec fn named(name: String) -> String {
    requires string.len(name) > 0
    ensures string.len(result) > 0
}
spec fn hidden(x: Int) -> Int {
    ensures result == x
}
spec fn missing(x: Int) -> Int {
    requires x > 4
    ensures result == x
}
";

#[test]
fn the_tests_of_a_spec_call_the_function_of_the_project() {
    let project = project("module app.main;\nfn main() -> Int { 0 }\n", SHOP_SPECS);
    let shop = project.path().join("src/shop.liy");
    fs::write(&shop, SHOP).expect("write");
    let names = ["half", "older", "stored", "named", "hidden", "missing"];
    // The second round has the files of the first one.
    for _ in 0..2 {
        let responses = names.map(|name| emit(project.path(), name));
        let forms = responses.each_ref().map(form);
        let (real, own) = ("imports-project", "self-contained");
        assert_eq!(forms, [real, real, real, real, own, own]);
        let notes = responses[4]["notes"].to_string();
        assert!(
            notes.contains("private") && notes.contains("Make it `pub(crate)`"),
            "{notes}"
        );
        assert_eq!(failed_tests(project.path()), [""; 0]);
        for name in names {
            let file = format!("tests/generated/{name}_spec_tests.liy");
            let (is_ok, stdout, stderr) = run_aic(&["check", &file, "--json"], project.path());
            assert!(is_ok && !stdout.contains("warning"), "{stdout}{stderr}");
        }
    }
    let written = |name: &str| project.path().join("src/generated").join(name).exists();
    assert!(written("missing.liy") && !written("half.liy"));

    // A function that breaks its contract has a test that fails.
    let wrong = [
        ("{ x / 2 }", "{ x / 2 + 1 }"),
        ("age: user.age + 1", "age: user.age"),
        ("{ 1 }", "{ -1 }"),
        (" requires string.len(name) > 0", ""),
    ];
    let wrong = wrong.iter().fold(SHOP.to_string(), |shop, (old, new)| {
        assert_eq!(shop.matches(old).count(), 1, "{old}");
        shop.replace(old, new)
    });
    fs::write(&shop, wrong).expect("write");
    let mut failed = failed_tests(project.path());
    failed.sort();
    assert_eq!(
        failed,
        [
            "test_half_happy_path",
            "test_named_requires_part_1",
            "test_older_happy_path",
            "test_stored_happy_path"
        ]
    );
}

#[test]
fn a_written_function_is_not_replaced() {
    let project = project("module app.main;\nfn main() -> Int { 0 }\n", SHOP_SPECS);
    emit(project.path(), "missing");
    let path = project.path().join("src/generated/missing.liy");
    let real =
        "module app.generated.missing;\npub fn missing(x: Int) -> Int requires x > 4 { x + 1 }\n";
    fs::write(&path, real).expect("write");
    let response = emit(project.path(), "missing");
    assert_eq!(fs::read_to_string(&path).expect("read"), real);
    let notes = response["notes"].to_string();
    assert!(
        notes.contains("did not write `src/generated/missing.liy`"),
        "{notes}"
    );
}

/// Functions whose contracts compare parameters with each other.
const PAIRS: &str = "module app.pairs;
pub struct Span { pub from: Int, pub to: Int }
type Percent = Int where 0 <= self && self <= 100;
pub fn is_even(x: Int) -> Bool { x % 2 == 0 }
pub fn ways(n: Int, k: Int) -> Int requires k >= 0 && k <= n { n - k }
pub fn share(all: Float64, part: Float64) -> Float64 requires part > 0.0 && part < all { all - part }
pub fn length(span: Span) -> Int requires span.from <= span.to { span.to - span.from }
pub fn pages(first: Int, last: Int, all: Int) -> Int requires first >= 1 && first <= last && last < all && all >= 5 { last - first }
pub fn seats(rows: Int, extra: Int, free: Int) -> Int requires 2 * rows + extra <= free && extra > 2 { free - extra }
pub fn rest(off: Percent, limit: Percent) -> Int requires off <= limit { limit - off }
pub fn evens(low: Int, high: Int) -> Int requires is_even(low) && low < high { high - low }
";

const PAIR_SPECS: &str = "spec fn ways(n: Int, k: Int) -> Int {
    requires k >= 0 && k <= n
    ensures result >= 0
}
spec fn share(all: Float64, part: Float64) -> Float64 {
    requires part > 0.0 && part < all
    ensures result > 0.0
}
spec fn length(span: Span) -> Int {
    requires span.from <= span.to
    ensures result >= 0
}
spec fn pages(first: Int, last: Int, all: Int) -> Int {
    requires first >= 1 && first <= last && last < all && all >= 5
    ensures result >= 0
}
spec fn seats(rows: Int, extra: Int, free: Int) -> Int {
    requires 2 * rows + extra <= free && extra > 2
}
spec fn rest(off: Percent, limit: Percent) -> Int {
    requires off <= limit
    ensures result >= 0
}
spec fn evens(low: Int, high: Int) -> Int {
    requires is_even(low) && low < high
    ensures result > 0
}
";

#[test]
fn a_comparison_of_two_parameters_has_tests_that_break_only_it() {
    let project = project("module app.main;\nfn main() -> Int { 0 }\n", PAIR_SPECS);
    let pairs = project.path().join("src/pairs.liy");
    fs::write(&pairs, PAIRS).expect("write");
    let names = ["ways", "share", "length", "pages", "seats", "rest", "evens"];
    let responses = names.map(|name| emit(project.path(), name));
    for (name, response) in names.iter().zip(&responses) {
        assert_eq!(form(response), "imports-project", "{response:#}");
        let note = format!("did not write `src/generated/{name}.liy`: src/pairs.liy has `{name}`");
        assert_eq!(response["notes"], serde_json::json!([note]));
    }
    let ways = content(&responses[0], "attribute-test-fixture");
    let broken = "fn test_ways_requires_k_le_n() -> () {\n    let n: Int = 0;\n    let k: Int = 1;";
    assert!(ways.contains(broken), "{ways}");
    // The first test is not at this boundary, so there is one more.
    let pages = content(&responses[3], "attribute-test-fixture");
    assert!(pages.contains("fn test_pages_at_last_lt_all()"), "{pages}");
    assert_eq!(failed_tests(project.path()), [""; 0]);

    // Each test breaks one part of a clause. So it is the only one that fails when the
    // function forgets this part.
    for (clause, without, test) in [
        ("k >= 0 && k <= n", "k >= 0", "test_ways_requires_k_le_n"),
        ("k >= 0 && k <= n", "k <= n", "test_ways_requires_k_ge"),
        (
            "part > 0.0 && part < all",
            "part > 0.0",
            "test_share_requires_part_lt_all",
        ),
        (
            "first >= 1 && first <= last &&",
            "first >= 1 &&",
            "test_pages_requires_first_le_last",
        ),
        (
            "first <= last && last < all",
            "first <= last",
            "test_pages_requires_last_lt_all",
        ),
        (
            " requires span.from <= span.to",
            "",
            "test_length_requires_span_from_le_span_to",
        ),
        (
            "2 * rows + extra <= free && ",
            "",
            "test_seats_requires_part_1",
        ),
        (
            " requires off <= limit",
            "",
            "test_rest_requires_off_le_limit",
        ),
        (
            "is_even(low) && low < high",
            "is_even(low)",
            "test_evens_requires_low_lt_high",
        ),
    ] {
        assert_eq!(PAIRS.matches(clause).count(), 1, "{clause}");
        fs::write(&pairs, PAIRS.replace(clause, without)).expect("write");
        assert_eq!(failed_tests(project.path()), [test], "without `{clause}`");
    }
}

#[test]
fn a_copy_of_the_function_has_the_same_tests_for_two_parameters() {
    let source = "module app.main;
struct Span { from: Int, to: Int }
type Percent = Int where 0 <= self && self <= 100;
fn main() -> Int { 0 }
";
    let project = project(source, PAIR_SPECS);
    let names = ["ways", "share", "length", "pages", "seats", "rest"];
    let responses = names.map(|name| synthesize(project.path(), name));
    for (response, count) in responses.iter().zip([2, 2, 1, 4, 2, 1]) {
        assert_eq!(form(response), "self-contained");
        assert_eq!(response["notes"], Value::Null);
        let tests = content(response, "attribute-test-fixture");
        assert_eq!(tests.matches("#[should_panic]").count(), count, "{tests}");
    }
    run_fixtures(&responses);
}

#[test]
fn a_clause_without_a_test_is_in_the_notes() {
    let source = "module app.main;
import std.string;
pub enum Mode { Fast, Slow }
pub fn cut(text: String, at: Int, step: UInt8) -> Int requires string.contains(text, \"-\") && at >= 0 && step >= 0 { at }
pub fn run(mode: Mode, n: Int, m: Int) -> Int requires mode == Fast && n * n >= 0 && n != m { n }
fn main() -> Int { 0 }
";
    let specs = "spec fn cut(text: String, at: Int, step: UInt8) -> Int {
    requires string.contains(text, \"-\") && at >= 0 && step >= 0
    ensures string.len(text) >= 0
}
spec fn run(mode: Mode, n: Int, m: Int) -> Int {
    requires mode == Fast && n * n >= 0 && n != m
    ensures result == n
}
spec fn alone(n: Int, m: Int) -> Int {
    requires m >= n && twice(n) <= m
    ensures twice(result) >= 0
}
";
    let project = project(source, specs);
    for (name, expected) in [
        // The search of `liyana testgen` finds a text without "-".
        ("cut", &["step >= 0"][..]),
        ("run", &["n * n >= 0"]),
        ("alone", &["twice(n) <= m", "twice(result) >= 0"]),
    ] {
        let response = synthesize(project.path(), name);
        let notes = response["notes"].as_array().expect("notes");
        let notes = notes.iter().map(|it| it.as_str().expect("text"));
        let of_clauses = notes.filter(|it| !it.starts_with("the tests call a copy"));
        let of_clauses: Vec<_> = of_clauses.collect();
        let (is_ok, text, stderr) =
            run_aic(&["synthesize", "--from", "spec", name], project.path());
        assert!(is_ok, "{stderr}");
        for clause in expected {
            let has_clause = |it: &&&str| it.contains(&format!("`{clause}`"));
            let found: Vec<_> = of_clauses.iter().filter(has_clause).collect();
            assert_eq!(found.len(), 1, "{clause}: {response:#}");
            assert!(text.contains(*found[0]), "{text}");
        }
        assert_eq!(of_clauses.len(), expected.len(), "{response:#}");
        run_fixtures_of(project.path(), &response);
    }
}

/// Runs the tests of `response` in the project.
fn run_fixtures_of(dir: &Path, response: &Value) {
    let path = dir.join("tests/generated/one.liy");
    fs::create_dir_all(path.parent().expect("folder")).expect("make folder");
    fs::write(&path, content(response, "attribute-test-fixture")).expect("write");
    assert_eq!(failed_tests(dir), [""; 0]);
    fs::remove_file(&path).expect("remove");
}

#[test]
fn a_type_without_a_value_has_a_clear_error() {
    let dir = tempdir().expect("tempdir");
    for (ty, expected) in [
        ("I32", "unsupported return type `I32`; write `Int32`"),
        ("User", "there are default values for the number types"),
        (
            "Fn(Int) -> Int",
            "there are default values for the number types",
        ),
        ("Vec[", "`Vec[`: it is not a type"),
    ] {
        let (is_ok, _, stderr) = run_aic(&["scaffold", "fn", "f", "--return", ty], dir.path());
        assert!(!is_ok && stderr.contains(expected), "{ty}: {stderr}");
    }
    let specs = "spec fn open(x: FileHandle) -> Int {\n}\nspec fn old(x: U8) -> Int {\n}\n";
    let app = project("module app.main;\nfn main() -> Int { 0 }\n", specs);
    for (name, expected) in [
        (
            "open",
            "type `FileHandle` is not supported in the parameter `x`",
        ),
        ("old", "Write `UInt8`."),
    ] {
        let args = ["synthesize", "--from", "spec", name];
        let (is_ok, _, stderr) = run_aic(&args, app.path());
        assert!(!is_ok && stderr.contains(expected), "{name}: {stderr}");
    }
}

/// A project whose specs use a function, an enum, a struct and a refinement type of it.
fn project_with_contracts() -> TempDir {
    let source = "module app.main;\nenum Mode { Fast, Slow }\nstruct User { age: Int, mode: Mode }\ntype Port = Int where 1 <= self;\nfn is_even(x: Int) -> Bool { x % 2 == 0 }\nfn main() -> Int { 0 }\n";
    let specs = "spec fn above(x: Int) -> Int {\n    ensures result > -5\n}\nspec fn at_least(x: Int) -> Int {\n    requires x > 3 && x != 4\n    ensures result >= x\n}\nspec fn twice(x: Int) -> (Int, Bool) {\n    requires x >= -2\n    ensures result == ((x + 1) * 2, !false)\n}\nspec fn older(user: User) -> User {\n    requires user.age >= -2\n    ensures result.age > user.age && result.age != -1 && result.mode == Fast\n}\nspec fn open(port: Port) -> Port {\n    ensures old(port) <= result && result >= 80\n}\nspec fn even(x: Int) -> Int {\n    requires is_even(x) && x > 10\n    ensures is_even(result) && (result == x || result == 0)\n}\nspec fn big(x: Int) -> Int {\n    ensures result * 2 > 10\n}\n";
    project(source, specs)
}

#[test]
fn the_function_keeps_its_contract_and_the_tests_what_they_can_check() {
    let project = project_with_contracts();
    let names = ["above", "at_least", "twice", "older", "open", "even", "big"];
    let responses = names.map(|name| synthesize(project.path(), name));
    let of = |name: &str| {
        let index = names.iter().position(|it| *it == name).expect("name");
        let text = |kind| content(&responses[index], kind).to_string();
        let notes = responses[index]["notes"].to_string();
        (text("function"), text("attribute-test-fixture"), notes)
    };
    for (name, clause, body) in [
        ("above", "ensures result > -5 {", "    -4\n}"),
        ("at_least", "ensures result >= x {", "    x\n}"),
        (
            "twice",
            "ensures result == ((x + 1) * 2, !false) {",
            "    ((x + 1) * 2, !false)\n}",
        ),
        (
            "open",
            "ensures old(port) <= result && result >= 80 {",
            "    Port(80)\n}",
        ),
    ] {
        let (function, tests, notes) = of(name);
        for text in [&function, &tests] {
            assert!(text.contains(clause) && text.contains(body), "{text}");
        }
        assert!(!notes.contains("left `"), "{notes}");
    }

    let (function, tests, notes) = of("even");
    // Each clause has its own line, because both do not fit on one.
    let clauses = "    requires is_even(x) && x > 10\n    ensures is_even(result) && (result";
    assert!(function.contains(clauses), "{function}");
    assert!(!tests.contains("is_even"), "{tests}");
    assert!(
        tests.contains("requires x > 10 ensures result == x"),
        "{tests}"
    );
    assert!(
        notes.contains("left `is_even(x)` out of the `requires` clause"),
        "{notes}"
    );
    assert!(
        notes.contains("left `is_even(result)` out of the `ensures` clause"),
        "{notes}"
    );

    let (function, tests, notes) = of("big");
    assert!(function.contains("ensures result * 2 > 10"), "{function}");
    assert!(!tests.contains("ensures"), "{tests}");
    assert!(
        notes.contains("the generated body `0` breaks it"),
        "{notes}"
    );

    run_fixtures(&responses);
}
