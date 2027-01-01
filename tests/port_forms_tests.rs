//! The text forms of the results between two parts of the compiler (#663). The table in
//! `docs/selfhost/port-interfaces.md` names each form with its command and its version.
//! `make port-equal-all` compares the forms for the whole corpus.

#![cfg(unix)]

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n";
const RIGHT: &str = "module app.main;
import app.util;
import std.io;
const LIMIT: Int = 3;
type Count = Int;
fn main() -> Int effects { io } capabilities { io } {
    println_str(f\"{util.twice(LIMIT)} cups\");
    0
}
";
const UTIL: &str = "module app.util;
// A cup.
pub struct Cup { size: Int }
trait Sized[T] { fn size(self: T) -> Int; fn is_large(self: T) -> Bool { self.size() > 9 } }
impl Sized[Cup] { fn size(self: Cup) -> Int { self.size } }
pub fn twice(n: Int) -> Int { n + n }
fn own() -> Int { 1 }
";

/// A package in a folder of its own.
struct Project(TempDir);

impl Project {
    fn new(main: &str) -> Self {
        let project = Self(tempdir().expect("a folder"));
        project.write("liyana.toml", MANIFEST);
        project.write("src/main.liy", main);
        project.write("src/util.liy", UTIL);
        project
    }

    fn write(&self, name: &str, text: &str) {
        let file = self.0.path().join(name);
        fs::create_dir_all(file.parent().expect("a folder")).expect("make a folder");
        fs::write(file, text).expect("write a file");
    }

    fn command(&self, arguments: &str) -> Command {
        let mut command = Command::new(support::liyana());
        command
            .args(arguments.split_whitespace())
            .current_dir(self.0.path())
            .env("LIYANA_STD_ROOT", Path::new(ROOT).join("std"));
        command
    }

    fn run(&self, arguments: &str) -> Output {
        self.command(arguments).output().expect("run aic")
    }

    /// The records of a form, and whether the compiler found an error.
    fn records(&self, form: &str, input: &str) -> (Vec<Value>, bool) {
        let output = self.run(&format!("{form} {input}"));
        assert!(output.stderr.is_empty(), "{output:?}");
        let text = String::from_utf8(output.stdout).expect("UTF-8");
        let records = text
            .lines()
            .map(|it| serde_json::from_str(it).expect("JSON"));
        let mut records: Vec<Value> = records.collect();
        let first = records.remove(0);
        assert_eq!(first, json!({"form": form, "version": version_of(form)}));
        (records, output.status.code() == Some(1))
    }
}

/// The cells of the table with the forms: result, command, version, milestone.
fn table() -> Vec<Vec<String>> {
    let file = Path::new(ROOT).join("docs/selfhost/port-interfaces.md");
    let text = fs::read_to_string(file).expect("read the document");
    let rows = text.lines().filter(|line| line.starts_with("| "));
    let cells = rows.map(|row| {
        let cells = row.trim_matches('|').split('|');
        cells.map(|it| it.trim().to_string()).collect::<Vec<_>>()
    });
    let is_form = |row: &Vec<String>| row.len() == 4 && row[1].starts_with("`liyana ");
    cells.filter(is_form).collect()
}

fn command_in(row: &[String]) -> &str {
    let command = row[1].trim_matches('`').strip_prefix("liyana ");
    command.expect("a command of liyana")
}

fn version_of(command: &str) -> Value {
    let row = table().into_iter().find(|row| command_in(row) == command);
    let row = row.unwrap_or_else(|| panic!("the table has no `liyana {command}`"));
    serde_json::from_str(&row[2]).unwrap_or(json!(row[2]))
}

fn of_kind<'a>(records: &'a [Value], kind: &'a str) -> Vec<&'a Value> {
    records.iter().filter_map(|it| it.get(kind)).collect()
}

fn names<'a>(records: &'a [Value], kind: &'a str) -> Vec<&'a str> {
    let found = of_kind(records, kind).into_iter();
    found
        .map(|it| it["name"].as_str().expect("a name"))
        .collect()
}

#[test]
fn tokens_have_the_comments_the_code_in_texts_and_the_errors() {
    let project = Project::new("fn a() { f\"{b(1u8)} c\" } // d\nfn b() { \"e\n");
    let (records, has_errors) = project.records("tokens", "src/main.liy");
    assert!(has_errors);
    assert_eq!(records[0], json!({"file": "src/main.liy"}));
    let kinds = |kind| {
        let found = of_kind(&records, kind).into_iter();
        found.map(|it| it["kind"].clone()).collect::<Vec<_>>()
    };
    let tokens = kinds("token");
    assert_eq!(tokens[..2], [json!("KwFn"), json!({"Ident": "a"})]);
    assert!(
        tokens.contains(&json!({"Template": "{b(1u8)} c"})),
        "{tokens:?}"
    );
    let number = json!({"Int": {
        "value": 1, "raw_value_span": {"start": 14, "end": 15}, "raw_text": "1", "suffix": "U8"
    }});
    let inside = [
        json!({"Ident": "b"}),
        json!("LParen"),
        number,
        json!("RParen"),
    ];
    assert_eq!(kinds("token_in_template"), inside);
    let comment = json!({"text": "// d", "span": {"start": 25, "end": 29}});
    assert_eq!(of_kind(&records, "comment"), [&comment]);
    // The errors as the lexer reports them, also when it reports one twice.
    let errors = of_kind(&records, "diagnostic");
    assert!(!errors.is_empty());
    for error in errors {
        assert_eq!(error["code"], "E0006");
        assert_eq!(error["spans"][0]["file"], "src/main.liy");
        assert_eq!(error["spans"][0]["start_line"], 2);
    }

    // A folder: each source below it.
    let (records, _) = project.records("tokens", ".");
    let files = [json!("src/main.liy"), json!("src/util.liy")];
    assert_eq!(of_kind(&records, "file"), files.iter().collect::<Vec<_>>());
}

#[test]
fn syntax_has_the_items_and_the_errors_of_the_parser_only() {
    // The type of `a` is wrong, and that is no error of the parser.
    let project = Project::new("import std.io;\nfn a() -> Bool { 1 }\nfn b( -> Int { 1 }\n");
    let (records, has_errors) = project.records("syntax", "src/main.liy");
    assert!(has_errors);
    let imports = of_kind(&records, "import");
    assert_eq!(imports[0]["path"], json!(["std", "io"]));
    let items = of_kind(&records, "item");
    assert_eq!(items[0]["Function"]["name"], "a");
    let errors = of_kind(&records, "diagnostic");
    assert!(!errors.is_empty());
    let places = errors.iter().map(|it| &it["spans"][0]["start_line"]);
    assert!(places.clone().all(|line| line == 3), "{errors:?}");

    let (records, has_errors) = project.records("syntax", "src/util.liy");
    assert!(!has_errors);
    assert_eq!(
        of_kind(&records, "module")[0]["path"],
        json!(["app", "util"])
    );
    assert_eq!(of_kind(&records, "item").len(), 5);
}

#[test]
fn names_have_the_modules_and_what_each_name_stands_for() {
    let project = Project::new(RIGHT);
    let (records, has_errors) = project.records("names", ".");
    assert!(!has_errors, "{records:?}");
    assert_eq!(of_kind(&records, "entry_module"), [&json!("app.main")]);
    let modules = of_kind(&records, "module");
    let module = |name: &str| {
        let found = modules.iter().find(|it| it["name"] == name);
        *found.unwrap_or_else(|| panic!("no module {name}"))
    };
    assert_eq!(module("app.main")["aliases"]["util"], "app.util");
    assert_eq!(module("app.util")["file"], "src/util.liy");
    assert_eq!(module("app.util")["package"], "app");
    assert_eq!(module("app.util")["exported_functions"], json!(["twice"]));
    assert_eq!(module("std.io")["file"], "std/io.liy");
    assert!(names(&records, "constant").contains(&"LIMIT"));
    assert!(names(&records, "alias").contains(&"Count"));
    let functions = of_kind(&records, "function");
    let twice = functions
        .iter()
        .find(|it| it["name"] == "twice")
        .expect("twice");
    assert_eq!(twice["parameters"], json!([["n", "Int"]]));
    let cup = of_kind(&records, "struct")
        .into_iter()
        .find(|it| it["name"] == "Cup");
    assert_eq!(cup.expect("the struct")["visibility"], "Public");
    let sized = of_kind(&records, "trait")
        .into_iter()
        .find(|it| it["name"] == "Sized");
    let methods = sized.expect("the trait")["methods"]
        .as_array()
        .expect("a list");
    let has_default = methods.iter().map(|it| (&it["name"], &it["has_default"]));
    let expected = [
        (&json!("is_large"), &json!(true)),
        (&json!("size"), &json!(false)),
    ];
    assert_eq!(has_default.collect::<Vec<_>>(), expected);
    // The compiler makes a function for the default body. It is no name of the source.
    let text = format!("{functions:?}");
    assert!(!text.contains("Sized::is_large"), "{text}");
    let visible = of_kind(&records, "visible_functions")[0];
    let visible = visible.as_array().expect("a list");
    assert!(visible.contains(&json!("twice")) && !visible.contains(&json!("own")));
}

#[test]
fn names_have_the_errors_of_names_and_not_those_of_types() {
    let project = Project::new(
        "module app.main;\nimport app.no;\nfn a() -> Bool { 1 }\nfn main() -> Int { 0 }\n",
    );
    let (records, has_errors) = project.records("names", ".");
    assert!(has_errors);
    let errors = of_kind(&records, "diagnostic");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["spans"][0]["file"], "src/main.liy");

    project.write(
        "src/main.liy",
        "module app.main;\nfn a() -> Bool { 1 }\nfn a() -> Int { 0 }\n",
    );
    let (records, has_errors) = project.records("names", ".");
    assert!(has_errors);
    let codes = of_kind(&records, "diagnostic")
        .into_iter()
        .map(|it| &it["code"]);
    assert_eq!(codes.collect::<Vec<_>>(), [&json!("E1100")]);
}

#[test]
fn a_build_writes_the_llvm_text_and_starts_no_program() {
    let project = Project::new(RIGHT);
    // Nothing is in the path, so `clang` cannot start.
    let nothing = tempdir().expect("a folder");
    let text_of = |options: &str| {
        let mut command = project.command(&format!("build . --emit-llvm {options}"));
        command
            .env("PATH", nothing.path())
            .env("LIYANA_CLANG", "/no/clang");
        let output = command.output().expect("run aic");
        assert!(output.status.success(), "{options}: {output:?}");
        String::from_utf8(output.stdout).expect("UTF-8")
    };
    let version = version_of("build --emit-llvm");
    for (options, level) in [
        ("", 1),
        ("-O0", 0),
        ("-O1", 1),
        ("-O2", 2),
        ("--release", 2),
        ("-O3", 3),
    ] {
        let text = text_of(options);
        let first =
            format!("; llvm text, version {version}, for clang -O{level}\n; file main.ll\n");
        assert!(text.starts_with(&first), "{options}: {}", &text[..200]);
        assert!(text.contains("define "), "{options}");
    }
    let mut files = fs::read_dir(project.0.path()).expect("a folder");
    let is_input = |name: &str| ["liyana.toml", "src"].contains(&name);
    assert!(files.all(|it| is_input(&it.expect("a file").file_name().to_string_lossy())));

    // `clang` takes the text as it is.
    let file = project.0.path().join("text.ll");
    fs::write(&file, text_of("-O0")).expect("write the text");
    let clang = Command::new("clang")
        .args(["-w", "-c", "-o", "/dev/null", "-x", "ir"])
        .arg(&file)
        .output()
        .expect("run clang");
    assert!(clang.status.success(), "{clang:?}");

    let wrong = Project::new("module app.main;\nfn main() -> Int { true }\n");
    let output = wrong.run("--relative-paths build . --emit-llvm");
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("  --> src/main.liy:2:"), "{text}");
    assert!(!text.contains("define "), "{text}");
}

#[test]
fn each_form_is_the_same_in_another_folder() {
    let wrong = RIGHT.replace("println_str(", "let a: Bool = 1;\n    println_str(");
    for main in [RIGHT, wrong.as_str()] {
        let (first, second) = (Project::new(main), Project::new(main));
        if main != RIGHT {
            // The message about it names the file, and not only the place of the error.
            for project in [&first, &second] {
                project.write("src/again.liy", "module app.util;\n");
            }
        }
        for row in table() {
            let command = format!("--relative-paths {} .", command_in(&row));
            let (one, two) = (first.run(&command), second.run(&command));
            assert!(!one.stdout.is_empty(), "{command}: {one:?}");
            let text = String::from_utf8_lossy(&one.stdout);
            let folder = first
                .0
                .path()
                .file_name()
                .expect("a name")
                .to_string_lossy();
            assert!(
                !text.contains(&*folder) && !text.contains(ROOT),
                "{command}"
            );
            assert!(one == two, "`liyana {command}` depends on its folder");
        }
    }
}

/// `scripts/port/equal.py` has the commands of the table, and the versions in the table are
/// those that the compiler writes.
#[test]
fn the_table_has_the_commands_of_the_comparison_and_the_versions_of_the_compiler() {
    let table = table();
    let commands: Vec<_> = table.iter().map(|row| command_in(row)).collect();
    let code = "import equal; print('\\n'.join(equal.COMMANDS))";
    let output = Command::new("python3")
        .args(["-B", "-c", code])
        .current_dir(Path::new(ROOT).join("scripts/port"))
        .output()
        .expect("run python3");
    let known = String::from_utf8(output.stdout).expect("UTF-8");
    assert_eq!(known.lines().collect::<Vec<_>>(), commands);

    let project = Project::new(RIGHT);
    for (command, key) in [
        ("ast --json", "version"),
        ("check --report-ownership=full --json", "schema_version"),
        ("check --show-checks=all --json", "schema_version"),
        ("check --trust --json", "schema_version"),
        ("ir --emit json", "schema_version"),
    ] {
        let output = project.run(&format!("{command} ."));
        let value: Value = serde_json::from_slice(&output.stdout).expect("JSON");
        let written = &value[key];
        let row = table.iter().find(|row| command_in(row) == command);
        let version = &row.expect("a row")[2];
        assert_eq!(
            written.as_str().unwrap_or(&written.to_string()),
            version,
            "{command}"
        );
    }
}

#[test]
fn the_help_shows_no_command_of_the_comparison() {
    let project = Project::new(RIGHT);
    let help = |arguments: &str| {
        let output = project.run(arguments);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("UTF-8")
    };
    let all = help("--help") + &help("build --help");
    for name in [
        "  tokens",
        "  syntax",
        "  names",
        "--emit-llvm",
        "--relative-paths",
    ] {
        assert!(!all.contains(name), "{name}: {all}");
    }
    for name in ["tokens", "syntax", "names"] {
        let text = help(&format!("{name} --help"));
        assert!(
            text.starts_with("Only for the comparison of two compilers"),
            "{text}"
        );
    }
    let missing = project.run("tokens nothing.liy");
    assert_eq!(missing.status.code(), Some(1));
    assert!(missing.stdout.is_empty(), "{missing:?}");
    assert!(String::from_utf8_lossy(&missing.stderr).contains("error[E2131]"));
}
