//! Runs the examples in the comments of the finished modules of `std` (#534).
//!
//! An example is the `aic` block under `## Example`. It is a list of statements, and it can
//! begin with `import` lines and with declarations, such as a `struct`. The module of the example, `std.io` and `std.testing` are
//! imported already. The rules for authors are in `docs/std-api/index.md` ("Comments in std").
//!
//! A module is finished when `scripts/ci/std_doc_placeholders.json` does not name it.
//!
//! The second half tests the gate `scripts/ci/std_doc_coverage.py`.

use std::collections::{BTreeMap, BTreeSet};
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
    /// The declaration that the comment belongs to, such as `fn abs` or `fn Option.map`.
    item: String,
    setting: Setting,
    body: Vec<String>,
}

/// What an example needs outside of its statements. The examples with the same setting are
/// one program.
#[derive(Default, PartialEq, Eq, PartialOrd, Ord)]
struct Setting {
    imports: Vec<String>,
    declarations: Vec<String>,
}

struct ModuleDocs {
    examples: Vec<Example>,
    /// Functions and methods without an example. A runtime part (`intrinsic fn`), a function that
    /// only `std` can call (`pub(crate) fn`) and the methods of a trait need none. An example of
    /// a method in the declaration of a trait runs all the same.
    without_example: Vec<String>,
}

fn declared_item(line: &str) -> Option<String> {
    let mut words = line
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '.')
        .skip_while(|word| matches!(*word, "total" | "async"));
    let kind = words.next()?;
    matches!(kind, "module" | "struct" | "enum" | "trait" | "fn")
        .then(|| format!("{kind} {}", words.next().unwrap_or_default()))
}

/// The type of `impl Option {`, whose methods need examples. `None` for the `impl` of a trait,
/// such as `impl Eq[Int] {`: its methods do what the trait says.
fn type_with_methods(line: &str, traits: &BTreeSet<String>) -> Option<String> {
    let rest = line.strip_prefix("impl")?;
    let rest = match rest.strip_prefix('[') {
        Some(generics) => generics.split_once("] ")?.1,
        None => rest.trim_start(),
    };
    let name: String = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    (!traits.contains(&name)).then_some(name)
}

fn traits_of_std() -> BTreeSet<String> {
    let files = fs::read_dir(repo_root().join("std")).expect("read std");
    files
        .map(|file| fs::read_to_string(file.expect("a file").path()).expect("read a module"))
        .flat_map(|source| {
            let names = source.lines().filter_map(declared_item);
            let names = names.filter_map(|item| item.strip_prefix("trait ").map(str::to_string));
            names.collect::<Vec<_>>()
        })
        .collect()
}

fn begins_declaration(line: &str) -> bool {
    let begins = [
        "#[",
        "struct ",
        "enum ",
        "trait ",
        "impl",
        "fn ",
        "async fn ",
    ];
    begins.iter().any(|word| line.starts_with(word))
}

fn example_in(comment: &[&str]) -> Option<(Setting, Vec<String>)> {
    let start = comment.iter().position(|line| *line == "## Example")?;
    let code = comment[start + 1..]
        .iter()
        .skip_while(|line| **line != "```aic")
        .skip(1)
        .take_while(|line| **line != "```");
    let mut setting = Setting::default();
    let mut body = Vec::new();
    let mut in_declaration = false;
    let mut open_braces = 0;
    for line in code {
        let owned = (*line).to_string();
        in_declaration |= begins_declaration(line);
        if in_declaration {
            open_braces += line.matches('{').count();
            open_braces -= line.matches('}').count();
            in_declaration = open_braces > 0 || !line.contains('}');
            setting.declarations.push(owned);
        } else if line.starts_with("import ") {
            setting.imports.push(owned);
        } else {
            body.push(owned);
        }
    }
    Some((setting, body))
}

fn read_docs(source: &str, traits: &BTreeSet<String>) -> ModuleDocs {
    let mut docs = ModuleDocs {
        examples: Vec::new(),
        without_example: Vec::new(),
    };
    let mut comment = Vec::new();
    let mut methods_of = None;
    let mut methods_of_trait = None;
    for line in source.lines() {
        if let Some(text) = line.trim_start().strip_prefix("///") {
            comment.push(text.strip_prefix(' ').unwrap_or(text));
            continue;
        }
        if line.starts_with("#[") {
            continue;
        }
        if !line.starts_with(' ') && !line.is_empty() {
            methods_of = type_with_methods(line, traits);
            methods_of_trait = declared_item(line)
                .and_then(|item| item.strip_prefix("trait ").map(str::to_string));
        }
        let item = match (line.strip_prefix("    "), &methods_of) {
            (None, _) => declared_item(line),
            (Some(method), Some(owner)) => declared_item(method)
                .and_then(|item| Some(format!("fn {owner}.{}", item.strip_prefix("fn ")?))),
            (Some(method), None) => methods_of_trait.as_ref().and_then(|owner| {
                let item = declared_item(method)?;
                Some(format!("method {owner}.{}", item.strip_prefix("fn ")?))
            }),
        };
        if let Some(item) = item {
            match example_in(&comment) {
                Some((setting, body)) if !body.is_empty() || !setting.declarations.is_empty() => docs.examples.push(Example {
                    item,
                    setting,
                    body,
                }),
                // Only the compiler and `std` can call a function with this name (`E2102`).
                _ if item.starts_with("fn aic_") => {}
                _ if item.starts_with("fn ") => docs.without_example.push(item),
                _ => {}
            }
        }
        comment.clear();
    }
    docs
}

/// One program for the examples with the same setting. Each example says when it begins and
/// when it ends, so an example that fails, or that returns early, has a name.
fn program(module: &str, setting: &Setting, examples: &[&Example]) -> String {
    let mut all_imports = vec![
        format!("import std.{module};"),
        "import std.io;".to_string(),
        "import std.testing;".to_string(),
    ];
    all_imports.extend_from_slice(&setting.imports);
    all_imports.sort();
    all_imports.dedup();
    let mut source = format!(
        "{}\n\n{}\n",
        all_imports.join("\n"),
        setting.declarations.join("\n")
    );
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

/// The name of a module that is a keyword of Rust, such as `r#box`, without the `r#`.
fn module_name(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

fn run_examples(module: &str) {
    let module = module_name(module);
    let path = repo_root().join(format!("std/{module}.aic"));
    let docs = read_docs(
        &fs::read_to_string(&path).expect("read the module"),
        &traits_of_std(),
    );
    assert!(
        docs.without_example.is_empty(),
        "std/{module}.aic: no `## Example` for {:?}",
        docs.without_example
    );
    let mut groups: BTreeMap<&Setting, Vec<&Example>> = BTreeMap::new();
    for example in &docs.examples {
        groups.entry(&example.setting).or_default().push(example);
    }
    for (setting, examples) in groups {
        let source = program(module, setting, &examples);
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
            "std/{module}.aic: the examples in this program do not compile\n{stderr}\n{source}"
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

/// A test for each finished module, and the list of them.
macro_rules! finished_modules {
    ($($module:ident)*) => {
        mod examples_run {
            $(
                #[test]
                fn $module() {
                    super::run_examples(stringify!($module));
                }
            )*
        }

        const FINISHED: &[&str] = &[$(stringify!($module)),*];
    };
}

finished_modules! {
    r#box
    buffer
    bytes
    char
    concurrent
    crypto
    deque
    env
    fs
    io
    iterator
    json
    map
    math
    net
    option
    panic
    path
    proc
    rand
    range
    regex
    result
    set
    signal
    string
    time
    tls
    vec
}

/// Modules with real comments, but not yet with an example for each function.
const EXAMPLES_MISSING: &[&str] = &["numeric", "testing", "traits"];

#[test]
fn each_module_has_its_examples_tested_or_is_recorded_as_not_finished() {
    let recorded = repo_root().join("scripts/ci/std_doc_placeholders.json");
    let recorded = fs::read_to_string(recorded).expect("read the counts");
    let recorded: BTreeMap<String, usize> = serde_json::from_str(&recorded).expect("JSON");
    let mut modules: Vec<String> = fs::read_dir(repo_root().join("std"))
        .expect("read std")
        .map(|file| file.expect("a file").path())
        .filter_map(|path| Some(path.file_stem()?.to_str()?.to_string()))
        .filter(|module| !recorded.contains_key(module))
        .filter(|module| !EXAMPLES_MISSING.contains(&module.as_str()))
        .collect();
    modules.sort();
    let finished: Vec<&str> = FINISHED.iter().map(|name| module_name(name)).collect();
    assert_eq!(modules, finished, "add the finished module to the list");
}

#[test]
fn a_function_without_an_example_is_found() {
    let docs = read_docs(
        "/// Text.\n///\n/// ## Example\n/// ```aic\n/// import std.vec;\n/// #[derive(Eq)]\n\
         /// struct Dot {\n///     x: Int,\n/// }\n///\n/// assert(true);\n/// ```\n\
         fn one() -> Int { 1 }\n\n/// Text.\nfn two() -> Int { 2 }\n\n/// Text.\nintrinsic fn three() -> Int;\n\n\
         /// Text.\npub(crate) fn four() -> Int { 4 }\n\n\
         impl[T] Cup[T] {\n    /// Text.\n    total fn five(self: Cup[T]) -> Int { 5 }\n}\n\n\
         impl Eq[Cup] {\n    /// Text.\n    fn equal(a: Cup, b: Cup) -> Bool { true }\n}\n",
        &BTreeSet::from(["Eq".to_string()]),
    );
    assert_eq!(docs.without_example, ["fn two", "fn Cup.five"]);
    assert_eq!(docs.examples.len(), 1);
    assert_eq!(docs.examples[0].item, "fn one");
    let setting = &docs.examples[0].setting;
    assert_eq!(setting.imports, ["import std.vec;"]);
    assert_eq!(
        setting.declarations,
        ["#[derive(Eq)]", "struct Dot {", "    x: Int,", "}"]
    );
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
