//! Names and forms of other languages (DIAG-T7, #552). For each one the compiler has to give
//! the right answer: a fix that makes the program valid, or a help with the form of Liyana.

mod support;

use support::library::driver::run_frontend;

use std::fs;
use std::path::Path;
use std::process::Command;

use liyana::diag_fixes::{apply_text_edits, collect_safe_fix_plan};
use liyana::diagnostics::{Confidence, Diagnostic};
use tempfile::{tempdir, TempDir};

use Answer::{Fix, Help};

/// What the first errors of a program have to say.
#[derive(Debug, Clone, Copy)]
enum Answer {
    /// `apply-fixes` writes this text, and the program has no error after that.
    Fix(&'static str),
    /// The message or a help has this text, and `apply-fixes` changes nothing.
    Help(&'static str),
}

const HEAD: &str = "import std.io;
import std.vec;
import std.map;
import std.string;
import std.fs;
import std.json;
import std.concurrent;

struct P { a: Int, b: Int }
enum E { A, B }
fn work() -> Int { 1 }
";

fn program(items: &str, body: &str) -> String {
    format!(
        "{HEAD}{items}
fn main() -> Int effects {{ io, fs, env, time, rand, concurrency, panic }} capabilities {{ io, fs, env, time, rand, concurrency }} {{
    let v = [1, 2];
    let m: Map[String, Int] = map.new_map();
    {body}
    0
}}
"
    )
}

/// The calls, each with the function that they mean.
#[rustfmt::skip]
const NAMES: &[(&str, Answer)] = &[
    // The calls of the issue.
    ("map.has(m, \"a\")", Fix("map.contains_key(m, \"a\")")),
    ("vec.len(v)", Fix("vec.vec_len(v)")),
    ("json.dumps(json.encode_int(1))", Fix("json.stringify(json.encode_int(1))")),
    ("string.length(\"a\")", Fix("string.len(\"a\")")),
    ("fs.read_file(\"a\")", Help("read_text(path: String) -> Result[String, FsError]")),
    ("min(3, 5)", Fix("import std.math;")),
    ("map.put(m, \"a\", 1)", Fix("map.insert(m, \"a\", 1)")),
    ("map.delete(m, \"a\")", Fix("map.remove(m, \"a\")")),
    ("string.upper(\"a\")", Fix("string.to_upper(\"a\")")),
    ("json.loads(\"{}\")", Fix("json.parse(\"{}\")")),
    ("fs.write_file(\"a\", \"b\")", Help("write_text(path: String, content: String)")),
    ("string.strip(\"a\")", Fix("string.trim(\"a\")")),
    ("len(v)", Fix("v.len()")),
    ("vec.size(v)", Fix("vec.vec_len(v)")),
    ("string.substr(\"a\", 0, 1)", Help("substring(")),
    ("io.println(\"a\")", Fix("io.println_str(\"a\")")),
    ("sqrt(2.0)", Fix("import std.math;")),
    ("abs(-1)", Fix("import std.math;")),
    ("sleep(1)", Help("sleep_ms(")),
    ("thread(work)", Help("try_spawn")),
    ("map.keys_of(m)", Fix("map.keys(m)")),
    ("string.concat_all([\"a\"])", Help("join(")),
    ("m.has(\"a\")", Fix("m.contains_key(\"a\")")),
    ("\"a\".strip()", Fix("\"a\".trim()")),
    ("v.length()", Fix("v.len()")),
    ("v.length", Fix("v.len()")),
    ("m.put(\"a\", 1)", Fix("m.insert(\"a\", 1)")),
    ("\"a\".toUpperCase()", Fix("\"a\".to_upper()")),
    ("int(\"3\")", Help("parse_int(")),
    ("str(3)", Fix("int_to_string(3)")),
    ("input()", Help("read_line(")),
    ("println(3)", Fix("println_int(3)")),
    ("Math.max(1, 2)", Fix("math.max(1, 2)")),
    ("time.now()", Help("now_ms(")),
    ("env.getenv(\"A\")", Fix("env.get(\"A\")")),
    ("Some(1).unwrap()", Help("unwrap_or(")),
    // Similar letters are only a guess.
    ("wrok()", Help("did you mean 'work'?")),
];

/// The forms in a function.
#[rustfmt::skip]
const STATEMENTS: &[(&str, Answer)] = &[
    ("for (i, x) in v { print_int(i + x); }", Help("enumerate()")),
    ("for (let mut i = 0; i < 3; i += 1) { print_int(i); }", Fix("for i in 0..3 {")),
    ("for (let i = 0; i < 3; i++) { print_int(i); }", Fix("for i in 0..3 {")),
    ("for (let x of v) { print_int(x); }", Fix("for x in v {")),
    ("foreach x in v { print_int(x); }", Fix("for x in v {")),
    ("for i in range(3) { print_int(i); }", Fix("for i in 0..3 {")),
    ("let mut i = 0; do { i += 1; } while (i < 3);", Fix("loop { i += 1; if !(i < 3) { break; } }")),
    ("let mut i = 0; i++;", Fix("i += 1;")),
    ("x := 3; print_int(x);", Fix("let x = 3;")),
    ("const x = 3; print_int(x);", Fix("let x = 3;")),
    ("var x = 3; x = 4; print_int(x);", Fix("let mut x = 3;")),
    ("int x = 3; print_int(x);", Fix("let x: Int = 3;")),
    ("let x: int = 3; print_int(x);", Fix("let x: Int = 3;")),
    ("let a, b = (1, 2); print_int(a + b);", Fix("let (a, b) = (1, 2);")),
    ("let n = 1; if n === 1 { print_int(n); }", Fix("n == 1")),
    ("let n = 1; if n !== 1 { print_int(n); }", Fix("n != 1")),
    ("let n = 1; if n <> 2 { print_int(n); }", Fix("n != 2")),
    ("if true and false { print_int(1); }", Fix("true && false")),
    ("if true or false { print_int(1); }", Fix("true || false")),
    ("if true and not (1 > 2) { print_int(1); }", Fix("if true && !(1 > 2) {")),
    ("if not (1 > 2) { print_int(1); }", Fix("if !(1 > 2) {")),
    ("if not true { print_int(1); }", Fix("if !true {")),
    ("let n = true ? 1 : 2; print_int(n);", Fix("if true { 1 } else { 2 }")),
    ("let n = 1 if true else 2; print_int(n);", Fix("if true { 1 } else { 2 }")),
    ("let n = 2 ** 3;", Help("math.pow(a, b)")),
    ("let n = 7 // 2;\n    print_int(n);", Help("write `/` for a division")),
    ("let n = Some(1) ?? 2; print_int(n);", Fix("Some(1).unwrap_or(2)")),
    ("let a = 1; if 0 < a < 3 { print_int(1); }", Fix("0 < a && a < 3")),
    ("let p = Some(P { a: 1, b: 2 }); let n = p?.a;", Help("x.map(")),
    ("let p = Some(1); if p is None { print_int(1); }", Fix("p.is_none()")),
    ("if 1 in v { print_int(1); }", Help("write `values.contains(value)`")),
    ("let p: Option[Int] = null;", Help("`None`")),
    ("let p: Option[Int] = nil;", Help("'None'")),
    ("let p = True; if p { print_int(1); }", Fix("let p = true;")),
    ("let s = 'abc'; print_str(s);", Fix("let s = \"abc\";")),
    ("let s = `abc ${1}`; print_str(s);", Fix("f\"abc {1}\"")),
    ("let s = \"a\" + 1;", Help("f\"{a}{b}\"")),
    ("let a = 1; let p = P { a, b: 2 }; print_int(p.a);", Fix("P { a: a, b: 2 }")),
    ("let p = new P(1, 2);", Help("P { ")),
    ("let p = P { a = 1, b = 2 }; print_int(p.a);", Fix("P { a: 1, b: 2 }")),
    ("switch (1) { case 1: print_int(1); break; default: print_int(2); }", Help("match")),
    ("let n = match 1 { 1 -> 2, _ -> 3 }; print_int(n);", Fix("1 => 2")),
    ("let n = match 1 { case 1 => 2, _ => 3 }; print_int(n);", Fix("match 1 { 1 => 2")),
    ("let n = match 1 { 1 => 2, else => 3 }; print_int(n);", Fix("_ => 3")),
    ("let mut x = 0; match 1 { 1 => x = 1, _ => () }; print_int(x);", Fix("1 => { x = 1; }")),
    ("try { print_int(1); } catch e { print_int(2); }", Help("Result")),
    ("throw \"x\";", Help("panic(\"text\")")),
    ("let g = (x: Int) => x + 1; print_int(g(1));", Fix("|x: Int| x + 1")),
    ("let g: Fn(Int) -> Int = lambda x: x + 1; print_int(g(1));", Help("|x: Int| x + 1")),
    ("let n = 1; let g: Fn(Int) -> Int = move |x| x + n; print_int(g(1));", Fix("= |x| x + n;")),
    ("let n = 1; let g = move || -> Int { n }; print_int(g());", Fix("= || -> Int { n };")),
    ("println!(\"x = {}\", v.len());", Fix("println_str(f\"x = {v.len()}\")")),
    ("let w = vec![1, 2]; print_int(w.len());", Fix("let w = [1, 2];")),
    ("let w: Vec[Int] = vec.new_vec::<Int>(); print_int(w.len());", Fix("vec.new_vec::[Int]()")),
    ("if false { print_int(1); } elif true { print_int(2); }", Fix("} else if true {")),
    ("if (true) print_int(1);", Fix("{ print_int(1); }")),
    ("let mut a = 1; if a = 2 { print_int(a); }", Help("write `==` to compare")),
    ("go work();", Help("spawn")),
    ("defer work();", Help("drop")),
    ("# comment\n    print_int(1);", Fix("// comment")),
];

/// The forms outside of a function.
#[rustfmt::skip]
const ITEMS: &[(&str, Answer)] = &[
    ("def g(x: Int) -> Int { x }", Fix("fn g(x: Int) -> Int")),
    ("async def g(x: Int) -> Int { x }", Fix("async fn g(x: Int)")),
    ("fn g(x: Int) { let y = x; }", Fix("fn g(x: Int) -> () {")),
    ("fn g(x, y) -> Int { x }", Help("`y: Int`")),
    ("function g(x: Int): Int { x }", Fix("fn g(x: Int)-> Int")),
    ("class C { a: Int }", Fix("struct C { a: Int }")),
    ("interface C { fn f(self) -> Int; }", Help("trait C[T]")),
    ("type C struct { a: Int }", Fix("struct C { a: Int }")),
    ("export fn g(x: Int) -> Int { x }", Fix("pub fn g")),
    ("static X: Int = 1;", Fix("const X: Int = 1;")),
    ("use std::math;", Fix("import std.math;")),
    ("from std import math;", Fix("import std.math;")),
    ("import std.math as m;", Help("an imported module has one name")),
    ("import std.math as math;", Fix("import std.math;")),
    ("import std.math.{abs, min};", Fix("import std.math;")),
    ("fn g() -> Int { 1 }\nimport std.math;", Fix("import std.math;\n\nstruct P")),
    ("fn g(x: &mut P) -> Int { x.a }", Fix("x: RefMut[P]")),
    ("fn g(x: &P) -> Int { x.a }", Fix("x: Ref[P]")),
    ("fn g<'a>(x: &'a P) -> Int { x.a }", Fix("fn g(x: Ref[P]) -> Int")),
    ("struct R<'a, T> { a: T }", Fix("struct R[T] {")),
    ("fn g(x: [Int]) -> Int { x.len() }", Fix("x: Vec[Int]")),
    ("fn g(x: Int[]) -> Int { x.len() }", Fix("x: Vec[Int]")),
    ("fn g(x: Int?) -> Int { 1 }", Fix("x: Option[Int]")),
    ("fn g(x: Int | String) -> Int { 1 }", Help("enum")),
    ("fn g(x: Vec<Int>) -> Int { x.len() }", Fix("x: Vec[Int]")),
    ("fn g(x: i32, s: str) -> f64 { 1.0 }", Fix("x: Int32, s: String) -> Float64")),
    ("fn g(x: HashSet[Int]) -> void { () }", Fix("x: Set[Int]) -> ()")),
    ("fn g(x: any) -> Int { 1 }", Help("type parameter")),
    ("fn g(x: Int = 3) -> Int { x }", Help("default value")),
];

/// The errors of a program.
fn errors(dir: &TempDir, source: &str) -> Vec<Diagnostic> {
    let path = dir.path().join("main.liy");
    fs::write(&path, source).expect("write the program");
    let out = run_frontend(&path).expect("run the frontend");
    let errors = out.diagnostics.into_iter().filter(Diagnostic::is_error);
    errors.collect()
}

fn shown(errors: &[Diagnostic]) -> String {
    let lines = errors.iter().map(|it| {
        let fixes: Vec<_> = it
            .suggested_fixes
            .iter()
            .map(|fix| (fix.replacement.as_deref(), fix.confidence))
            .collect();
        format!(
            "  {} {}\n    help {:?}\n    fixes {fixes:?}\n",
            it.code, it.message, it.help
        )
    });
    lines.collect()
}

/// What is wrong with the answer for a program.
fn problem(dir: &TempDir, source: &str, answer: Answer) -> Option<String> {
    let found = errors(dir, source);
    if found.is_empty() {
        return Some("the program has no error".to_string());
    }
    let plan = collect_safe_fix_plan(&found);
    if !plan.conflicts.is_empty() {
        return Some(format!("the fixes overlap\n{}", shown(&found)));
    }
    let fixed = apply_text_edits(source, &plan.applied_edits).expect("apply the fixes");
    match answer {
        Fix(text) if !fixed.contains(text) => {
            Some(format!("no `{text}`\n{}{fixed}", shown(&found)))
        }
        Fix(_) => {
            let left = errors(dir, &fixed);
            (!left.is_empty()).then(|| format!("errors after the fix\n{}{fixed}", shown(&left)))
        }
        Help(_) if fixed != source => Some(format!("a fix\n{}{fixed}", shown(&found))),
        Help(text) => {
            let texts = |it: &Diagnostic| [&it.help[..], &[it.message.clone()]].concat();
            let is_named = found.iter().flat_map(texts).any(|it| it.contains(text));
            (!is_named).then(|| format!("no help with `{text}`\n{}", shown(&found)))
        }
    }
}

fn check(rows: impl Iterator<Item = (&'static str, String, Answer)>) {
    let dir = tempdir().expect("tempdir");
    let problems: Vec<String> = rows
        .filter_map(|(form, source, answer)| {
            let problem = problem(&dir, &source, answer)?;
            Some(format!("{form}\n{problem}"))
        })
        .collect();
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn names_of_other_languages_have_the_function_of_std() {
    check(
        NAMES
            .iter()
            .map(|(call, answer)| (*call, program("", &format!("let _ = {call};")), *answer)),
    );
}

#[test]
fn forms_of_other_languages_have_the_form_of_aicore() {
    let statements = STATEMENTS.iter();
    check(statements.map(|(form, answer)| (*form, program("", form), *answer)));
    let items = ITEMS.iter();
    check(items.map(|(form, answer)| (*form, program(form, ""), *answer)));
}

/// The four wrong fixes of the issue: a call of `main`, a function that does something else,
/// an operator in two parts, and a statement cut into two.
#[test]
fn a_guess_is_never_applied() {
    let dir = tempdir().expect("tempdir");
    for (source, wrong) in [
        ("fn main() -> Int { min(3, 5) }\n", "main(3, 5)"),
        (
            "import std.fs;\nfn main() -> Int effects { fs } capabilities { fs } {\n    let r = fs.read_file(\"a\");\n    0\n}\n",
            "temp_file(",
        ),
        (
            "fn main() -> Int {\n    let n = 1;\n    if n === 1 { 1 } else { 0 }\n}\n",
            "==0=",
        ),
        (
            "struct P { a: Int }\nfn main() -> Int {\n    let a = 1;\n    let p = P { a };\n    p.a\n}\n",
            "P;",
        ),
    ] {
        let found = errors(&dir, source);
        let plan = collect_safe_fix_plan(&found);
        let fixed = apply_text_edits(source, &plan.applied_edits).expect("apply the fixes");
        assert!(!fixed.contains(wrong), "{fixed}");
        for fix in found.iter().flat_map(|it| &it.suggested_fixes) {
            let is_wrong = fix.replacement.as_deref().is_some_and(|it| it.contains(wrong));
            assert!(!is_wrong || fix.confidence == Confidence::Guess, "{fix:?}");
        }
    }
}

/// The program of the issue, with the command line.
#[test]
fn the_program_of_the_issue_gets_the_right_answers() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.liy");
    let source = "module app.main;
import std.io;
import std.fs;

fn main() -> Int effects { io, fs } capabilities { io, fs } {
    let n = min(3, 5);
    let text = fs.read_file(\"a.txt\");
    println_int(n);
    0
}
";
    fs::write(&path, source).expect("write the program");
    let text = run(&["check"], &path);
    for part in [
        "import std.math;",
        "`min(a: Int, b: Int)",
        "read_text(path: String)",
    ] {
        assert!(text.contains(part), "no '{part}' in:\n{text}");
    }
    let applied = run(&["diag", "apply-fixes"], &path);
    let fixed = fs::read_to_string(&path).expect("read the program");
    assert!(fixed.contains("let n = min(3, 5);"), "{applied}\n{fixed}");
    assert!(fixed.contains("import std.math;"), "{fixed}");
    assert!(fixed.contains("fs.read_file(\"a.txt\")"), "{fixed}");
    assert!(
        applied.contains("(guess)") || applied.contains("(no-fix)"),
        "{applied}"
    );
}

/// A program with an unknown function, and `println` of a value that comes from it.
fn printing(items: &str, value: &str, printed: &str) -> String {
    format!(
        "import std.io;
{items}
fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let n = 7;
    let big: Int64 = 7;
    let v = {value};
    println({printed});
    0
}}
"
    )
}

/// A sure correction of a call says what type its value has, so one run is enough for the
/// function and for `println`.
#[test]
fn a_sure_correction_gives_the_type_of_the_call() {
    let min = "min(n, 3)";
    let rows = [
        (min, "v", "println_int(v)"),
        (min, "v * 2", "println_int(v * 2)"),
        (min, "2 * v", "println_int(2 * v)"),
        (min, "-v", "println_int(-v)"),
        (min, "~v << 1", "println_int(~v << 1)"),
        (min, "v % 2 + n", "println_int(v % 2 + n)"),
        ("math.min(n, 3)", "v * 2", "println_int(v * 2)"),
        (min, "v > 2", "println_bool(v > 2)"),
        ("sqrt(2.0)", "v * 2.0 > 1.5", "println_bool(v * 2.0 > 1.5)"),
    ];
    let rows =
        rows.map(|(value, printed, fixed)| (printed, printing("", value, printed), Fix(fixed)));
    check(rows.into_iter());
}

/// The same for a function of a module that another file of the program imports.
#[test]
fn a_missing_import_gives_the_type_of_the_call() {
    let dir = tempdir().expect("tempdir");
    let helper = "module helper;
import std.math;
pub fn low(a: Int) -> Int { math.min(a, 1) }
";
    let other = "module other;
import helper;
pub fn two() -> Int { helper.low(2) }
";
    fs::write(dir.path().join("helper.liy"), helper).expect("write a module");
    fs::write(dir.path().join("other.liy"), other).expect("write a module");
    for (import, value) in [("helper", "min(7, 3)"), ("other", "low(7)")] {
        let source = printing(&format!("import {import};"), value, "v * 2");
        let source = format!("module main;\n{source}");
        let problem = problem(&dir, &source, Fix("println_int(v * 2)"));
        assert!(problem.is_none(), "{}", problem.unwrap_or_default());
    }
}

/// The function has no sure correction, so nobody knows the type of `v`. An operator needs
/// two operands of one type: `n` says it, and a literal does not.
#[test]
fn the_other_operand_gives_the_type_when_it_has_one() {
    let dir = tempdir().expect("tempdir");
    let has_sure_fix = |printed: &str, new: &str| {
        let found = errors(&dir, &printing("", "no_such_function(1)", printed));
        let operand = found.iter().any(|it| it.message.contains("<?>"));
        assert!(!operand, "{printed}\n{}", shown(&found));
        let codes: Vec<_> = found.iter().map(|it| it.code.as_str()).collect();
        assert_eq!(codes, ["E1218", "E1218"], "{printed}\n{}", shown(&found));
        let mut fixes = found[1].suggested_fixes.iter();
        fixes.any(|fix| {
            let is_new = fix.replacement.as_deref() == Some(new);
            is_new && fix.confidence == Confidence::Certain
        })
    };
    for (printed, new) in [
        ("v * n", "println_int"),
        ("n - v", "println_int"),
        ("v << n", "println_int"),
        ("n & v", "println_int"),
        ("v + \"a\" + v", "println_str"),
        ("v > 2", "println_bool"),
        ("!v", "println_bool"),
        ("v || n > 1", "println_bool"),
    ] {
        assert!(has_sure_fix(printed, new), "{printed}");
    }
    for printed in [
        "v",
        "-v",
        "~v",
        "v * 2",
        "2 * v",
        "v * 2.0",
        "v * (1 + 2)",
        "v * -2",
        "v % 2",
        "1 << v",
        "v ^ 1",
        "v * v",
        "v * big",
        "big - v",
    ] {
        for new in ["println_int", "println_str", "println_bool"] {
            assert!(!has_sure_fix(printed, new), "{printed}: {new}");
        }
    }
}

/// No operator gives a second error for a value that has one already, also in the arguments
/// of an unknown function.
#[test]
fn an_operator_with_a_failed_value_gives_no_second_error() {
    let dir = tempdir().expect("tempdir");
    let operators = "+ - * / % & | ^ << >> >>> == != < <= > >= && ||";
    for op in operators.split(' ') {
        let other = if matches!(op, "&&" | "||") {
            "yes"
        } else {
            "n"
        };
        for form in [
            format!("v {op} {other}"),
            format!("{other} {op} v"),
            format!("v {op} v"),
            format!("no_such_function(2) {op} {other}"),
        ] {
            for body in [format!("let _ = {form};"), format!("no_such_call({form});")] {
                refuse_second_errors(&dir, &body);
            }
        }
    }
    for form in ["-v", "~v", "!v", "-(v * 2)", "!(v > 1)", "f\"{v * n}\""] {
        refuse_second_errors(&dir, &format!("no_such_call({form});"));
    }
    for op in ["+", "-", "*", "/", "%", "&", "|", "^", "<<", ">>", ">>>"] {
        refuse_second_errors(&dir, &format!("let mut i = 1; i {op}= v;"));
        refuse_second_errors(&dir, &format!("let mut w = v; w {op}= 1;"));
        let in_argument = format!("no_such_call({{ let mut i = 1; i {op}= v; i }});");
        refuse_second_errors(&dir, &in_argument);
    }
}

fn refuse_second_errors(dir: &TempDir, body: &str) {
    let source = format!(
        "fn main() -> Int {{
    let n = 7;
    let yes = true;
    let v = no_such_function(1);
    {body}
    0
}}
"
    );
    let found = errors(dir, &source);
    let is_first = |it: &Diagnostic| it.message.starts_with("unknown callable 'no_such_");
    assert!(found.iter().all(is_first), "{body}\n{}", shown(&found));
}

/// The first run changes the syntax, and the second one the names.
#[test]
fn two_runs_make_the_example_right() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("fixable_foreign_syntax.liy");
    let example = "examples/agent/fixable_foreign_syntax.liy";
    fs::copy(example, &path).expect("copy the example");
    run(&["diag", "apply-fixes"], &path);
    let applied = run(&["diag", "apply-fixes"], &path);
    let fixed = fs::read_to_string(&path).expect("read the program");
    let printed = run(&["run"], &path);
    assert_eq!(printed, "plus 21\n42\n", "{applied}\n{fixed}");
}

fn run(args: &[&str], path: &Path) -> String {
    let mut command = Command::new(support::liyana());
    let out = command.args(args).arg(path).output().expect("run aic");
    let text = [out.stdout, out.stderr].concat();
    String::from_utf8_lossy(&text).into_owned()
}
