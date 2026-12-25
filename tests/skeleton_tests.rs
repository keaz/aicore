//! `aic scaffold` and `aic synthesize` write programs that compile.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use tempfile::{tempdir, TempDir};

mod support;

fn run_aic(args: &[&str], dir: &Path) -> (bool, String, String) {
    let output = Command::new(support::aic())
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
        "aic.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.aic\"\n",
    );
    write("src/main.aic", source);
    write("specs/all.aic", specs);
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
        fs::write(dir.path().join(format!("case_{index}.aic")), fixture).expect("write");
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
    fs::write(dir.path().join("main.aic"), program).expect("write");
    let (is_ok, stdout, stderr) = run_aic(&["check", "main.aic"], dir.path());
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
    let responses = ["price_after", "validate_user"].map(|name| synthesize(&example, name));
    run_fixtures(&responses);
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
