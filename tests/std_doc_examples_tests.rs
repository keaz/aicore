//! Runs the examples in the comments of the finished modules of `std` (#534).
//!
//! An example is the `aic` block under `## Example`. It is a list of statements, and it can
//! begin with `import` lines. The module of the example, `std.io` and `std.testing` are
//! imported already. The rules for authors are in `docs/std-api/index.md` ("Comments in std").
//!
//! The second half tests the gate `scripts/ci/std_doc_coverage.py`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};

mod support;

/// Every effect, so that each example can do what it wants to.
const EFFECTS: &str = "concurrency, env, fs, io, net, proc, rand, time";

fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

struct Example {
    /// The declaration that the comment belongs to, such as `fn abs`.
    item: String,
    imports: Vec<String>,
    body: Vec<String>,
}

struct ModuleDocs {
    examples: Vec<Example>,
    /// Functions without an example. A runtime part (`intrinsic fn`) needs none.
    without_example: Vec<String>,
}

fn declared_item(line: &str) -> Option<String> {
    let mut words = line.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '.');
    let kind = words.next()?;
    matches!(kind, "module" | "struct" | "enum" | "trait" | "fn")
        .then(|| format!("{kind} {}", words.next().unwrap_or_default()))
}

fn example_in(comment: &[&str]) -> Option<(Vec<String>, Vec<String>)> {
    let start = comment.iter().position(|line| *line == "## Example")?;
    let code = comment[start + 1..]
        .iter()
        .skip_while(|line| **line != "```aic")
        .skip(1)
        .take_while(|line| **line != "```");
    let (imports, body) = code
        .map(|line| (*line).to_string())
        .partition(|line| line.starts_with("import "));
    Some((imports, body))
}

fn read_docs(source: &str) -> ModuleDocs {
    let mut docs = ModuleDocs {
        examples: Vec::new(),
        without_example: Vec::new(),
    };
    let mut comment = Vec::new();
    for line in source.lines() {
        if let Some(text) = line.strip_prefix("///") {
            comment.push(text.strip_prefix(' ').unwrap_or(text));
            continue;
        }
        if let Some(item) = declared_item(line) {
            match example_in(&comment) {
                Some((imports, body)) if !body.is_empty() => docs.examples.push(Example {
                    item,
                    imports,
                    body,
                }),
                _ if item.starts_with("fn ") => docs.without_example.push(item),
                _ => {}
            }
        }
        comment.clear();
    }
    docs
}

/// One program for the examples with the same imports. Each example says when it begins and
/// when it ends, so an example that fails, or that returns early, has a name.
fn program(module: &str, imports: &[String], examples: &[&Example]) -> String {
    let mut all_imports = vec![
        format!("import std.{module};"),
        "import std.io;".to_string(),
        "import std.testing;".to_string(),
    ];
    all_imports.extend_from_slice(imports);
    all_imports.sort();
    all_imports.dedup();
    let mut source = format!("{}\n", all_imports.join("\n"));
    let mut calls = String::new();
    for (number, example) in examples.iter().enumerate() {
        let item = &example.item;
        write!(
            source,
            "\nfn example_{number}() -> () effects {{ {EFFECTS}, panic }} capabilities {{ {EFFECTS} }} {{\n    \
             io.println_str(\"begin {item}\");\n"
        )
        .expect("write to a string");
        for line in &example.body {
            writeln!(source, "    {line}").expect("write to a string");
        }
        writeln!(source, "    io.println_str(\"end {item}\");\n}}").expect("write to a string");
        writeln!(calls, "    example_{number}();").expect("write to a string");
    }
    write!(
        source,
        "\nfn main() -> Int effects {{ {EFFECTS}, panic }} capabilities {{ {EFFECTS} }} {{\n{calls}    0\n}}\n"
    )
    .expect("write to a string");
    source
}

fn run_examples(module: &str) {
    let path = repo_root().join(format!("std/{module}.aic"));
    let docs = read_docs(&fs::read_to_string(&path).expect("read the module"));
    assert!(
        docs.without_example.is_empty(),
        "std/{module}.aic: no `## Example` for {:?}",
        docs.without_example
    );
    let mut groups: BTreeMap<&[String], Vec<&Example>> = BTreeMap::new();
    for example in &docs.examples {
        groups.entry(&example.imports).or_default().push(example);
    }
    for (imports, examples) in groups {
        let source = program(module, imports, &examples);
        let dir = tempfile::tempdir().expect("make a folder");
        fs::write(dir.path().join("main.aic"), &source).expect("write the program");
        let output = Command::new(support::aic())
            .args(["run", "main.aic"])
            .current_dir(dir.path())
            .stdin(Stdio::null())
            .output()
            .expect("run the examples");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stdout.contains("begin "),
            "std/{module}.aic: the examples with the imports {imports:?} do not compile\n{stderr}\n{source}"
        );
        for example in &examples {
            assert!(
                stdout.contains(&format!("end {}\n", example.item)),
                "std/{module}.aic: the example of `{}` fails\n{stdout}{stderr}\n{}",
                example.item,
                example.body.join("\n")
            );
        }
        assert!(output.status.success(), "std/{module}.aic: {stderr}");
    }
}

#[test]
fn examples_of_std_env_run() {
    run_examples("env");
}

#[test]
fn examples_of_std_io_run() {
    run_examples("io");
}

#[test]
fn examples_of_std_math_run() {
    run_examples("math");
}

#[test]
fn examples_of_std_string_run() {
    run_examples("string");
}

#[test]
fn a_function_without_an_example_is_found() {
    let docs = read_docs(
        "/// Text.\n///\n/// ## Example\n/// ```aic\n/// import std.vec;\n///\n/// assert(true);\n/// ```\n\
         fn one() -> Int { 1 }\n\n/// Text.\nfn two() -> Int { 2 }\n\n/// Text.\nintrinsic fn three() -> Int;\n",
    );
    assert_eq!(docs.without_example, ["fn two"]);
    assert_eq!(docs.examples.len(), 1);
    assert_eq!(docs.examples[0].item, "fn one");
    assert_eq!(docs.examples[0].imports, ["import std.vec;"]);
    assert_eq!(docs.examples[0].body, ["", "assert(true);"]);
}

const GOOD: &str =
    "/// Numbers.\nmodule std.good;\n\n/// The number one.\nfn one() -> Int {\n    1\n}\n";
const PLACEHOLDER: &str = "/// `two` in `std.good`.\n///\n/// ## Example\n/// ```aic\n\
     /// // Import `std.good` and call `two` with module-specific arguments.\n/// ```\n\
     fn two() -> Int {\n    2\n}\n";

fn gate(std_dir: &Path, counts: &str, options: &[&str]) -> Output {
    let counts_file = std_dir.join("counts.json");
    fs::write(&counts_file, counts).expect("write the counts");
    Command::new("python3")
        .arg(repo_root().join("scripts/ci/std_doc_coverage.py"))
        .arg("--std-dir")
        .arg(std_dir)
        .arg("--counts")
        .arg(&counts_file)
        .args(options)
        .output()
        .expect("run the gate")
}

fn gate_result(source: &str, counts: &str) -> (bool, String) {
    let dir = tempfile::tempdir().expect("make a folder");
    fs::write(dir.path().join("good.aic"), source).expect("write the module");
    let output = gate(dir.path(), counts, &["--check"]);
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn the_gate_refuses_placeholder_text_in_a_finished_module() {
    let (ok, errors) = gate_result(GOOD, "{}");
    assert!(ok, "{errors}");

    let (ok, errors) = gate_result(&format!("{GOOD}\n{PLACEHOLDER}"), "{}");
    assert!(!ok);
    assert!(errors.contains("good.aic:9: placeholder text"), "{errors}");
    assert!(errors.contains("good.aic:13: placeholder text"), "{errors}");

    let (ok, errors) = gate_result(&GOOD.replace("/// The number one.\n", ""), "{}");
    assert!(!ok);
    assert!(errors.contains("missing fn doc for `one`"), "{errors}");
}

#[test]
fn the_gate_lets_the_count_of_placeholders_only_get_smaller() {
    let source = format!("{GOOD}\n{PLACEHOLDER}");
    let (ok, errors) = gate_result(&source, r#"{"good": 2}"#);
    assert!(ok, "{errors}");

    let (ok, errors) = gate_result(&source, r#"{"good": 1}"#);
    assert!(!ok);
    assert!(errors.contains("2 lines with placeholder text"), "{errors}");

    let (ok, errors) = gate_result(&source, r#"{"good": 3}"#);
    assert!(!ok);
    assert!(errors.contains("--update"), "{errors}");

    let (ok, errors) = gate_result(GOOD, r#"{"gone": 3}"#);
    assert!(!ok);
    assert!(errors.contains("gone"), "{errors}");
}

#[test]
fn the_update_of_the_gate_writes_only_smaller_counts() {
    let dir = tempfile::tempdir().expect("make a folder");
    fs::write(
        dir.path().join("good.aic"),
        format!("{GOOD}\n{PLACEHOLDER}"),
    )
    .expect("write");
    let counts = || fs::read_to_string(dir.path().join("counts.json")).expect("read the counts");

    assert!(gate(dir.path(), r#"{"good": 5}"#, &["--update"])
        .status
        .success());
    assert_eq!(counts(), "{\n  \"good\": 2\n}\n");

    assert!(!gate(dir.path(), r#"{"good": 1}"#, &["--update"])
        .status
        .success());
    assert_eq!(counts(), r#"{"good": 1}"#);

    fs::write(dir.path().join("good.aic"), GOOD).expect("write");
    assert!(gate(dir.path(), r#"{"good": 2}"#, &["--update"])
        .status
        .success());
    assert_eq!(counts(), "{}\n");
}
