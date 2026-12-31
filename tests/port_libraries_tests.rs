//! The libraries of the new compiler give the same bytes as the Rust compiler (`#667`, `#669`).
//!
//! `tests/port/libraries` is a program with these libraries. The tests send it values, trees and
//! diagnostics, and compare its answer with `serde_json` and `diagnostics_pretty`.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use liyana::ast::{Block, Expr, ExprKind, MatchArm, Pattern, PatternKind, Program, Stmt, UnaryOp};
use liyana::diagnostic_catalog::parse_catalog;
use liyana::diagnostics::{
    attach_line_columns, Confidence, Diagnostic, DiagnosticSpan, Severity, TriedCall, TriedValue,
};
use liyana::driver::diagnostics_pretty;
use liyana::json_text::to_indented;
use liyana::span::Span;
use serde_json::{json, Map, Number, Value};
use tempfile::{tempdir, TempDir};

#[path = "port/random_tree.rs"]
mod random_tree;
mod support;

use random_tree::Random;
use support::library::driver::{run_frontend, run_on_compiler_stack};

fn repository() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Builds a package of the repository.
fn build(package: &str) -> (TempDir, PathBuf) {
    let folder = tempdir().expect("tempdir");
    let program = folder.path().join("program");
    let done = Command::new(support::liyana())
        .current_dir(repository())
        .args(["build", package, "-o"])
        .arg(&program)
        .output()
        .expect("run aic");
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(done.status.success(), "{package} does not build:\n{said}");
    (folder, program)
}

/// What the program with the libraries answers.
fn answer(arguments: &[&str], input: &str) -> String {
    static PROGRAM: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    let (_, program) = PROGRAM
        .get_or_init(|| support::corpus::for_all_tests("answer", || build("tests/port/libraries")));
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the program");
    let mut stdin = child.stdin.take().expect("stdin");
    let input = input.to_string();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let done = child.wait_with_output().expect("the answer");
    writer.join().expect("thread").expect("write the input");
    let problem = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{problem}");
    String::from_utf8(done.stdout).expect("UTF-8")
}

/// The same numbers in each run.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }

    fn text(&mut self) -> String {
        let characters = [
            "a", " ", "\"", "\\", "/", "\u{0}", "\u{7}", "\u{8}", "\t", "\n", "\u{b}", "\u{c}",
            "\r", "\u{1f}", "\u{7f}", "\u{80}", "é", "\u{2028}", "漢", "😀", "\\u0041", "{x}",
        ];
        let length = self.below(12);
        (0..length)
            .map(|_| characters[self.below(characters.len())])
            .collect()
    }

    fn value(&mut self, levels: usize) -> Value {
        let kinds = if levels == 0 { 6 } else { 8 };
        match self.below(kinds) {
            0 => Value::Null,
            1 => json!(self.below(2) == 0),
            2 => json!(self.next() as i64),
            3 => json!(self.next()),
            // Each group of bits is a number, but some are infinite or no number.
            4 => json!(f64::from_bits(self.next())),
            5 => json!(self.text()),
            6 => (0..self.below(5)).map(|_| self.value(levels - 1)).collect(),
            _ => {
                let fields = (0..self.below(5)).map(|_| (self.text(), self.value(levels - 1)));
                Value::Object(fields.collect::<Map<_, _>>())
            }
        }
    }
}

fn values() -> Vec<Value> {
    let mut values = vec![json!([]), json!({}), json!([[], {}, [{}]]), json!("")];
    // Each character with an escape alone, and those next to them.
    values.extend((0..=0x80).map(|code| json!(char::from(code as u8).to_string())));
    values.push(json!([
        i64::MIN,
        i64::MAX,
        u64::MAX,
        0,
        -1,
        i32::MIN,
        u32::MAX
    ]));
    values.push(json!([
        0.0,
        -0.0,
        f64::MAX,
        f64::MIN,
        f64::MIN_POSITIVE,
        5e-324,
        f64::EPSILON
    ]));
    // Where the form of a number changes.
    for exponent in -12..=24 {
        for digits in ["1", "-1", "1.5", "9.999999999999999", "-1.2345678901234567"] {
            let number: f64 = format!("{digits}e{exponent}").parse().expect("a number");
            values.push(json!(number));
        }
    }
    for depth in [99, 100, 101, 120] {
        values.push((0..depth).fold(json!(1), |inner, _| json!([inner])));
        values.push((0..depth).fold(json!("x"), |inner, _| json!({ "in": inner, "n": [] })));
    }
    let mut numbers = Numbers(667);
    values.extend((0..400).map(|_| numbers.value(4)));
    values
}

fn step(name: &str, argument: impl ToString) -> Value {
    json!({ "name": name, "argument": argument.to_string() })
}

/// The calls that write the value.
fn add_steps(value: &Value, steps: &mut Vec<Value>) {
    match value {
        Value::Null => steps.push(step("null", "")),
        Value::Bool(value) => steps.push(step("bool", value)),
        Value::Number(value) => steps.push(number_step(value)),
        Value::String(value) => steps.push(step("string", value)),
        Value::Array(values) => {
            steps.push(step("begin_array", ""));
            values.iter().for_each(|value| add_steps(value, steps));
            steps.push(step("end_array", ""));
        }
        Value::Object(fields) => {
            steps.push(step("begin_object", ""));
            for (name, value) in fields {
                steps.push(step("key", name));
                add_steps(value, steps);
            }
            steps.push(step("end_object", ""));
        }
    }
}

fn number_step(value: &Number) -> Value {
    match (value.as_i64(), value.as_u64()) {
        (Some(value), _) => step("int", value),
        (None, Some(value)) => step("uint", value),
        (None, None) => step("float", format!("{:e}", value.as_f64().expect("a float"))),
    }
}

#[test]
fn json_has_the_bytes_of_serde_json() {
    let values = values();
    assert!(values.len() >= 500, "{}", values.len());
    let lines = values.iter().map(|value| {
        let mut steps = Vec::new();
        add_steps(value, &mut steps);
        Value::Array(steps).to_string() + "\n"
    });
    let input: String = lines.collect();
    let forms: [(&str, fn(&Value) -> serde_json::Result<String>); 3] = [
        ("short", serde_json::to_string),
        ("long", serde_json::to_string_pretty),
        ("limited", to_indented),
    ];
    for (form, write) in forms {
        let answer = answer(&["values", form], &input);
        let expected = values.iter().map(|value| write(value).expect("JSON"));
        assert_answers(&answer, expected);
    }
}

/// The program answered these texts, one after the other.
fn assert_answers(answer: &str, expected: impl Iterator<Item = String>) {
    let mut rest = answer;
    for expected in expected.map(|text| text + "\n") {
        let shown = &rest[..rest.floor_char_boundary(expected.len())];
        assert_eq!(shown, expected);
        rest = &rest[expected.len()..];
    }
    assert_eq!(rest, "");
}

/// #744. The ten most frequent node types in the port corpus (#669).
/// The code generator also tests these debug sizes against LLVM field offsets.
#[test]
fn common_nodes_fit_within_twice_the_rust_size() {
    use liyana::ast::{BinOp, Item, TypeExpr, TypeKind, Visibility};
    use liyana::codegen::{emit_llvm_with_resolution_and_options, CodegenOptions, FunctionSet};
    use std::mem::size_of;

    let llvm = run_on_compiler_stack("node sizes", || {
        let path = repository().join("tests/port/libraries/src/main.liy");
        let front = run_frontend(&path).expect("load the port libraries");
        let options = CodegenOptions {
            debug_info: true,
            debug_variables: true,
            functions: FunctionSet::All,
            ..Default::default()
        };
        emit_llvm_with_resolution_and_options(
            &front.lowered(),
            Some(&front.resolution),
            &path.to_string_lossy(),
            options,
        )
        .expect("emit node types")
        .llvm_ir
    })
    .expect("compiler thread");
    for (name, rust) in [
        ("Span", size_of::<Span>()),
        ("ExprKind", size_of::<ExprKind>()),
        ("Expr", size_of::<Expr>()),
        ("TypeKind", size_of::<TypeKind>()),
        ("TypeExpr", size_of::<TypeExpr>()),
        ("Block", size_of::<Block>()),
        ("Stmt", size_of::<Stmt>()),
        ("Visibility", size_of::<Visibility>()),
        ("BinOp", size_of::<BinOp>()),
        ("Item", size_of::<Item>()),
    ] {
        let key = format!("DW_TAG_structure_type, name: \"{name}\", size: ");
        let (_, rest) = llvm
            .split_once(&key)
            .unwrap_or_else(|| panic!("missing {name}"));
        let (bits, _) = rest.split_once(',').expect("size in bits");
        let bytes = bits.parse::<usize>().expect("size") / 8;
        assert!(
            bytes > 0 && bytes <= 2 * rust,
            "{name}: {bytes} bytes, Rust {rust}"
        );
    }
}

/// `serde` gives the names of the fields and the variants, so each new one is in the trees.
#[test]
fn each_node_has_the_json_of_the_reference() {
    let mut random = Random::new(669);
    let (trees, lines): (Vec<Program>, Vec<String>) = (0..1000).map(|_| random.value()).unzip();

    let variants: Vec<_> = (random.variants.iter())
        .flat_map(|(node, counts)| counts.iter().map(move |it| (node, it)))
        .collect();
    assert!(variants.len() >= 100, "{}", variants.len());
    for (node, (variant, count)) in variants {
        assert!(
            *count >= 5,
            "{node}::{variant} is only {count} times in the trees"
        );
    }
    for (place, contents) in &random.contents {
        assert_eq!(contents.len(), 2, "{place} has always {contents:?}");
    }

    let answer = answer(&["trees"], &(lines.join("\n") + "\n"));
    let expected = trees.iter().map(serde_json::to_string_pretty);
    assert_answers(&answer, expected.map(|text| text.expect("JSON")));
}

fn expr(kind: ExprKind) -> Expr {
    let span = Span::new(1, 2);
    Expr { kind, span }
}

fn block(stmts: Vec<Stmt>, tail: Option<Expr>) -> Block {
    Block {
        stmts,
        tail: tail.map(Box::new),
        span: Span::new(3, 4),
    }
}

/// The tree that `write_deep_tree` in `tests/port/libraries` makes.
fn deep_tree(shape: &str, levels: usize) -> Expr {
    let unit = || Box::new(expr(ExprKind::Unit));
    (0..levels).fold(*unit(), |tree, level| {
        let kind = if shape == "else if" { 5 } else { level % 6 };
        expr(match kind {
            0 => ExprKind::Unary {
                op: UnaryOp::Neg,
                expr: Box::new(tree),
            },
            1 => ExprKind::Block {
                block: block(vec![], Some(tree)),
            },
            2 => ExprKind::Match {
                expr: unit(),
                arms: vec![MatchArm {
                    pattern: Pattern {
                        kind: PatternKind::Wildcard,
                        span: Span::new(5, 6),
                    },
                    guard: None,
                    body: tree,
                    span: Span::new(7, 8),
                }],
            },
            3 => ExprKind::StructInit {
                name: "S".to_string(),
                fields: vec![("x".to_string(), tree, Span::new(9, 9))],
            },
            4 => {
                let expr = Some(tree);
                let span = Span::new(0, 1);
                ExprKind::UnsafeBlock {
                    block: block(vec![Stmt::Return { expr, span }], None),
                }
            }
            _ => ExprKind::If {
                cond: unit(),
                then_block: block(vec![], None),
                else_block: block(vec![], Some(tree)),
            },
        })
    })
}

/// The parser refuses a program with more levels (`MOST_LEVELS` in `src/parser/levels.rs`).
#[test]
fn the_deepest_tree_has_the_json_of_the_reference() {
    for shape in ["mixed", "else if"] {
        let expected = run_on_compiler_stack("deep tree", || {
            serde_json::to_string(&deep_tree(shape, 2000)).expect("JSON")
        });
        let answer = answer(&["deep", shape, "2000"], "");
        assert!(answer == expected.expect("a thread") + "\n", "{shape}");
    }
}

/// A value of the type `Option` as `std.json` reads it.
fn option(value: Option<Value>) -> Value {
    match value {
        Some(value) => json!({ "tag": "Some", "value": value }),
        None => variant("None"),
    }
}

fn variant(name: &str) -> Value {
    json!({ "tag": name, "value": null })
}

/// The diagnostic as `std.json` reads it into the type of the new compiler, without positions.
fn sent(diagnostic: &Diagnostic) -> Value {
    let severity = match diagnostic.severity {
        Severity::Error => "Error",
        Severity::Warning => "Warning",
        Severity::Note => "Note",
    };
    let spans = diagnostic.spans.iter().map(|span| {
        json!({
            "file": span.file, "start": span.start, "end": span.end,
            "label": option(span.label.as_ref().map(|it| json!(it))),
            "start_position": option(None), "end_position": option(None),
        })
    });
    let fixes = diagnostic.suggested_fixes.iter().map(|fix| {
        let confidence = match fix.confidence {
            Confidence::Certain => "Certain",
            Confidence::Guess => "Guess",
        };
        json!({
            "message": fix.message,
            "replacement": option(fix.replacement.as_ref().map(|it| json!(it))),
            "start": option(fix.start.map(|it| json!(it))),
            "end": option(fix.end.map(|it| json!(it))),
            "confidence": variant(confidence),
        })
    });
    let tried_call = diagnostic.tried_call.as_ref().map(|call| {
        json!({
            "function": call.function, "arguments": call.arguments,
            "result": option(call.result.as_ref().map(|it| json!(it))),
            "reason": option(call.reason.as_ref().map(|it| json!(it))),
        })
    });
    json!({
        "code": diagnostic.code, "severity": variant(severity), "message": diagnostic.message,
        "spans": spans.collect::<Vec<_>>(), "help": diagnostic.help,
        "suggested_fixes": fixes.collect::<Vec<_>>(),
        "reasoning": option(diagnostic.reasoning.as_ref().map(|it| json!(it))),
        "tried_call": option(tried_call),
    })
}

/// The diagnostics of the reference for the programs of `docs/errors/catalog.md`.
fn diagnostics_of_the_catalog(folder: &Path) -> Vec<Diagnostic> {
    let catalog = fs::read_to_string(repository().join("docs/errors/catalog.md")).expect("catalog");
    let (rows, _) = parse_catalog(&catalog);
    let mut diagnostics = Vec::new();
    for row in rows.iter().filter(|row| row.mode == "check") {
        let file = folder.join(format!("{}.liy", row.code));
        fs::write(&file, row.trigger_program().expect("a program")).expect("write");
        diagnostics.extend(run_frontend(&file).expect("a result").diagnostics);
    }
    diagnostics
}

#[test]
fn diagnostics_have_the_bytes_of_the_reference() {
    let folder = tempdir().expect("tempdir");
    let mut diagnostics = diagnostics_of_the_catalog(folder.path());
    assert!(diagnostics.len() >= 50, "{}", diagnostics.len());

    // More than one line, characters with more than one byte, and spans that end behind the source,
    // before their start or in a character.
    let source = folder.path().join("lines.liy");
    fs::write(&source, "fn é() {}\r\nlet 漢 = \"😀\";\n\nend").expect("write");
    let missing = folder.path().join("missing.liy");
    let spans = [
        (0, 0),
        (3, 5),
        (4, 10),
        (12, 11),
        (17, 90),
        (24, 27),
        (30, 35),
        (90, 95),
    ];
    let mut lines = diagnostics[0].clone();
    lines.severity = Severity::Note;
    lines.tried_call = Some(Box::new(TriedCall {
        function: "half".to_string(),
        arguments: vec![TriedValue {
            name: "text".to_string(),
            value: "\"é\\n\"".to_string(),
        }],
        result: Some("3".to_string()),
        reason: None,
    }));
    lines.spans = [&source, &missing]
        .into_iter()
        .flat_map(|file| {
            spans.map(|(start, end)| DiagnosticSpan {
                file: file.to_string_lossy().into_owned(),
                start,
                end,
                label: (start % 2 == 0).then(|| format!("\"label\" {start}")),
                ..DiagnosticSpan::default()
            })
        })
        .collect();
    diagnostics.push(lines);
    for diagnostic in &mut diagnostics {
        for span in &mut diagnostic.spans {
            span.start_line = None;
            span.start_column = None;
            span.end_line = None;
            span.end_column = None;
        }
    }

    let parts = |has: fn(&Diagnostic) -> bool| diagnostics.iter().filter(|it| has(it)).count();
    assert!(parts(|it| it.reasoning.is_some()) > 0);
    assert!(parts(|it| !it.suggested_fixes.is_empty()) > 0);
    assert!(parts(|it| it.spans.iter().any(|span| span.label.is_some())) > 0);

    let input = Value::from_iter(diagnostics.iter().map(sent)).to_string() + "\n";
    let answer = answer(&["diagnostics"], &input);
    let text = diagnostics_pretty(&diagnostics);
    attach_line_columns(&mut diagnostics);
    let json = serde_json::to_string_pretty(&diagnostics).expect("JSON");
    let (answered_json, answered_text) = answer.split_at(json.len().min(answer.len()));
    assert_eq!(answered_json, json);
    assert_eq!(answered_text, format!("\n{text}"));
}

#[test]
fn liyanac_has_a_version_and_refuses_each_other_command() {
    let (_folder, liyanac) = build("compiler/liyanac/tools/liyanac");
    let run = |arguments: &[&str]| {
        let done = Command::new(&liyanac)
            .args(arguments)
            .output()
            .expect("liyanac");
        let text = |bytes| String::from_utf8(bytes).expect("UTF-8");
        (done.status.code(), text(done.stdout), text(done.stderr))
    };
    let version = format!("liyanac {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(run(&["--version"]), (Some(0), version, String::new()));
    let refused = "error[E5200]: `liyanac` does not have this command\n      \
                   help: it has only `tokens`, `syntax` and `--version` until the commands of `liyana` are ported to it\n";
    for arguments in [
        &[][..],
        &["check", "main.liy"],
        &["--version", "--json"],
        &["tokens", "a", "b"],
        &["syntax", "a", "b"],
    ] {
        assert_eq!(
            run(arguments),
            (Some(2), String::new(), refused.to_string())
        );
    }
}

/// Without a path, both compilers read the program of the package in the current folder.
#[test]
fn both_compilers_find_the_same_program_without_a_path() {
    let (_folder, liyanac) = build("compiler/liyanac/tools/liyanac");
    let project = tempdir().expect("a folder");
    fs::create_dir(project.path().join("src")).expect("make src");
    let tokens = |compiler: &Path| {
        let mut command = Command::new(compiler);
        let done = command.arg("tokens").current_dir(project.path()).output();
        let done = done.expect("run a compiler");
        (
            done.status.code(),
            String::from_utf8(done.stdout).expect("UTF-8"),
        )
    };
    let write = |name: &str, text: &str| {
        fs::write(project.path().join(name), text).expect("write a source");
    };
    for (name, text) in [
        ("src/main.aic", "fn former() -> Int { 0 }"),
        ("src/main.liy", "fn present() -> Int { 0 }"),
    ] {
        write(name, text);
        let expected = tokens(support::liyana().as_ref());
        assert_eq!(expected.0, Some(0), "{expected:?}");
        assert!(expected.1.contains(&text[3..9]), "{expected:?}");
        assert_eq!(tokens(&liyanac), expected, "{name}");
    }
}
