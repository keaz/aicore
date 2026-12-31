//! `E6008`: a statement throws away the result of a call that does nothing else.
//! `E6009`: it throws away a `Result` (`src/typecheck/unused_results.rs`).

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

use std::fs;
use std::path::Path;
use std::process::Command;

use liyana::diag_fixes::{apply_text_edits, collect_safe_fix_plan};
use liyana::diagnostics::{Diagnostic, Severity};

const DECLARATIONS: &str = r#"
import std.deque;
import std.io;
import std.map;
import std.set;
import std.string;
import std.vec;

struct Count { n: Int }
impl Count {
    fn plus(self, more: Int) -> Count { Count { n: self.n + more } }
    fn bump(&mut self) -> Int { self.n = self.n + 1; self.n }
}
struct Page { hits: Map[String, Int], lines: Vec[Int] }
struct Lease { id: Int }
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } { println_int(self.id); }
}
trait Show { fn show(self: Self) -> String; }
impl Show[Count] { fn show(self: Count) -> String { "count" } }

fn next(x: Int) -> Int { x + 1 }
fn same[T](x: T) -> T { x }
fn checked(x: Int) -> Result[Int, String] { if x > 0 { Ok(x) } else { Err("low") } }
fn read(count: Ref[Count]) -> Int { count.n }
fn reset(count: RefMut[Count]) -> Int { count.n = 0; 0 }
fn visit(page: RefMut[Page]) -> Int { map.insert(page.hits, "a", 1); 1 }
fn apply[effect E](f: Fn(Int) -> Int effects { E }) -> Int effects { E } { f(1) }
fn text_of(value: dyn Show) -> String { value.show() }
fn lease(id: Int) -> Lease { Lease { id: id } }
fn nothing(x: Int) -> () { }
fn told(x: Int) -> Int effects { io } capabilities { io } { println_int(x); x }
"#;

/// A program with `body` in its `main`.
fn program(body: &str) -> String {
    format!(
        "{DECLARATIONS}\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n\
         let mut v = [1, 2];\nlet mut c = Count {{ n: 1 }};\n\
         let m: Map[String, Int] = map.new_map();\n{body}\n0\n}}\n"
    )
}

fn diagnostics(source: &str) -> Vec<Diagnostic> {
    let dir = tempfile::tempdir().expect("tempdir");
    let main = dir.path().join("main.liy");
    fs::write(&main, source).expect("write source");
    run_on_compiler_stack("unused-results", move || run_frontend(&main))
        .expect("compiler thread")
        .expect("frontend")
        .diagnostics
}

/// The help texts of the errors for a body of `main`, which are all `code`.
fn help(body: &str, code: &str) -> Vec<String> {
    let found = diagnostics(&program(body));
    let is_right = |found: &Diagnostic| found.code == code && found.severity == Severity::Error;
    assert!(found.iter().all(is_right), "{body}: {found:#?}");
    found
        .into_iter()
        .map(|found| found.help.join(" "))
        .collect()
}

/// The program after the fixes of `liyana diag apply-fixes`.
fn fixed(source: &str) -> String {
    let plan = collect_safe_fix_plan(&diagnostics(source));
    assert!(plan.conflicts.is_empty(), "{:#?}", plan.conflicts);
    apply_text_edits(source, &plan.applied_edits).expect("apply the fixes")
}

#[test]
fn a_result_that_nothing_uses_is_an_error() {
    for (body, code) in [
        ("vec.push(v, 3);", "`v = vec.push(v, 3);`"),
        ("v.push(3);", "`v = v.push(3);`"),
        ("vec.push(\n    v,\n    3,\n);", "`v = vec.push(..);`"),
        (
            "let q = deque.new_deque(); q.push_back(1);",
            "`q = q.push_back(1);`",
        ),
        (
            "let t = \"abc\"; t.replace(\"a\", \"b\");",
            "`t = t.replace(\"a\", \"b\");`",
        ),
        ("c.plus(2);", "`c = c.plus(2);`"),
        (
            "let p = Page { hits: m, lines: [1] }; p.lines.push(4);",
            "`p.lines = p.lines.push(4);`",
        ),
        (
            "let rows = [[1]]; rows[0].push(2);",
            "`rows[0] = rows[0].push(2);`",
        ),
        ("next(c.n);", "`let _ = next(c.n);`"),
        ("same::[Int](3);", "`let _ = same::[Int](3);`"),
        ("checked(3);", "`let _ = checked(3);`"),
        ("checked(3);", "`match checked(3) {"),
        ("read(&c);", "`let _ = read(&c);`"),
        ("next(told(3));", "`let _ = next(told(3));`"),
        (
            "let f = |x: Int| -> Int { next(x); x }; f(1);",
            "`let _ = next(x);`",
        ),
        ("for x in [1] { v.push(x) };", "`v = v.push(x);`"),
        ("while v.len() < 0 { v.push(1) };", "`v = v.push(1);`"),
        (
            "if v.len() > 1 { v.push(1) } else { v };",
            "`v = v.push(1);`",
        ),
        (
            "match v.len() { 0 => v.push(1), _ => v };",
            "`v = v.push(1);`",
        ),
        ("{ next(1) };", "`let _ = next(1);`"),
    ] {
        let found = help(body, "E6008");
        assert_eq!(found.len(), 1, "{body}: {found:#?}");
        assert!(found[0].contains(code), "{body}: {found:#?}");
    }
}

#[test]
fn a_call_that_does_something_is_no_error() {
    for body in [
        "v = v.push(3);",
        "let _ = v.push(3);",
        "let _x = v.push(3);",
        "let w = if v.len() > 1 { v.push(1) } else { v };",
        "let w = loop { break v.push(1); };",
        "told(1);",
        "nothing(1);",
        "c.bump();",
        "reset(&mut c);",
        "apply(|x: Int| told(x));",
        "let f = |x: Int| told(x); f(1);",
        "text_of(c);",
        "map.insert(m, \"a\", 1);",
        "m.insert(\"a\", 1);",
        "let s: Set[Int] = set.new_set(); set.add(s, 1);",
        "let mut page = Page { hits: m, lines: [1] }; visit(&mut page);",
        "lease(3);",
        "same(lease(3));",
    ] {
        assert_eq!(help(body, ""), Vec::<String>::new(), "{body}");
    }
}

/// What to write for the value of the caller, and which declaration has to change first.
#[test]
fn the_help_keeps_the_new_value_where_it_belongs() {
    for (function, texts) in [
        (
            "fn f(out: RefMut[Vec[Int]]) -> () { vec.push(*out, 1); }",
            vec!["write `*out = vec.push(*out, 1);`"],
        ),
        (
            "fn f(out: RefMut[Vec[Int]]) -> () { out.push(1); }",
            vec!["write `*out = out.push(1);`"],
        ),
        (
            "fn f(page: RefMut[Page]) -> () { page.lines.push(1); }",
            vec!["write `page.lines = page.lines.push(1);`"],
        ),
        (
            "impl Page { fn f(&mut self) -> () { self.lines.push(1); } }",
            vec!["write `self.lines = self.lines.push(1);`"],
        ),
        (
            "impl Page { fn f(self) -> () { self.lines.push(1); } }",
            vec!["write `self.lines = self.lines.push(1);`", "`&mut self`"],
        ),
        (
            "fn f(out: Ref[Vec[Int]]) -> () { out.push(1); }",
            vec!["declare `out` as a `RefMut`"],
        ),
        (
            "fn f(v: Vec[Int]) -> () { v.push(1); }",
            vec!["`v: RefMut[Vec[Int]]`", "`let mut v = v;`"],
        ),
        (
            "fn f() -> () { let v = [1]; v.push(1); }",
            vec!["write `v = v.push(1);`", "`let mut v`"],
        ),
        (
            "fn f() -> () { for v in [[1]] { v.push(1); } }",
            vec!["`let mut v = v;`"],
        ),
        (
            "fn f() -> Fn(Int) -> Int { let mut v = [1]; |x: Int| -> Int { v.push(x); x } }",
            vec!["return it from the closure"],
        ),
    ] {
        let found = diagnostics(&format!("{}{function}\n", program("")));
        assert_eq!(found.len(), 1, "{function}: {found:#?}");
        assert_eq!(found[0].code, "E6008", "{function}");
        let help = found[0].help.join(" ");
        for text in texts {
            assert!(help.contains(text), "{function}: {help}");
        }
    }
}

/// The fix writes the assignment only where the program accepts it.
#[test]
fn a_fix_keeps_the_new_value() {
    for (body, code) in [
        ("v.push(3);", "v = v.push(3);"),
        ("vec.push(v, 3);", "v = vec.push(v, 3);"),
        ("vec.push(\n    v,\n    3,\n);", "v = vec.push(\n"),
        ("for x in [1] { v.push(x) };", "{ v = v.push(x); }"),
        ("while v.len() < 0 { v.push(1) };", "{ v = v.push(1); }"),
        ("if v.len() > 1 { v.push(1) };", "{ v = v.push(1); }"),
        ("if v.len() > 1 { v.push(1); }", "{ v = v.push(1); }"),
        ("c.plus(2);", "c = c.plus(2);"),
        (
            "let mut p = Page { hits: m, lines: [1] }; p.lines.push(4);",
            "p.lines = p.lines.push(4);",
        ),
        (
            "let add = |out: RefMut[Vec[Int]]| -> () { out.push(1); }; add(&mut v);",
            "*out = out.push(1);",
        ),
    ] {
        let source = fixed(&program(body));
        assert!(source.contains(code), "{body}: {source}");
        assert_eq!(diagnostics(&source), Vec::new(), "{body}");
    }
    for body in [
        "let w = [1]; w.push(3);",
        "let mut rows = [[1]]; rows[v.len() - 2].push(2);",
        "if v.len() > 1 { v.push(1) } else { v };",
        "match v.len() { 0 => v.push(1), _ => v };",
        "let f = |x: Int| -> Int { v.push(x); x };",
        "next(c.n);",
        "checked(3);",
    ] {
        let source = program(body);
        assert_eq!(fixed(&source), source, "{body}");
    }
}

const RESULTS: &str = r#"
type Saved = Result[Int, String];
fn save(x: Int) -> Saved effects { io } capabilities { io } { println_int(x); Ok(x) }
fn write() -> Result[Bool, FsError] effects { fs } capabilities { fs } { fs.write_text("a", "b") }
trait Store { fn put(self: Self) -> Result[Int, String]; }
impl Store[Count] { fn put(self: Count) -> Result[Int, String] { Ok(self.n) } }
async fn load() -> Result[Int, String] { Ok(1) }
"#;

fn diagnostics_with_results(function: &str, body: &str) -> Vec<Diagnostic> {
    let main = "-> Int effects { fs, io } capabilities { fs, io }";
    let source = program(body).replace("-> Int effects { io } capabilities { io }", main);
    diagnostics(&format!("import std.fs;\n{source}{RESULTS}{function}"))
}

#[test]
fn a_lost_result_is_an_error() {
    for body in [
        "save(1);",
        "write();",
        "let r = save(1); r;",
        "{ save(1) };",
        "if c.n > 0 { save(1); };",
        "if c.n > 0 { save(1) } else { Ok(0) };",
        "match c.n { 0 => save(1), _ => Ok(0) };",
        "for x in [1] { save(x) };",
        "while c.n < 0 { save(1) };",
        "loop { break save(1); };",
        "let f = |x: Int| -> Int { save(x); x }; let _ = f(1);",
        "let f = |x: Int| -> Result[Int, String] { save(x) }; f(1);",
        "let s: dyn Store = c; s.put();",
        "load();",
    ] {
        let found = diagnostics_with_results("", body);
        assert!(!found.is_empty(), "{body}");
        assert!(
            found.iter().all(|it| it.code == "E6009"),
            "{body}: {found:#?}"
        );
        let help = found[0].help.join(" ");
        for text in ["?;` returns the error", "Err(err) => ..", "`let _ = "] {
            assert!(help.contains(text), "{body}: {help}");
        }
    }
    for body in [
        "let _ = save(1);",
        "let _saved = save(1);",
        "let r = save(1); let _ = r;",
        "let _ = write();",
        "let _ = load();",
        "match save(1) { Ok(_) => (), Err(_) => () };",
        "let n = if c.n > 0 { save(1) } else { Ok(0) }; let _ = n;",
    ] {
        assert_eq!(diagnostics_with_results("", body), Vec::new(), "{body}");
    }
}

/// The help knows whether the function can give the error on.
#[test]
fn the_help_for_a_lost_result_fits_the_function() {
    for (signature, call, text) in [
        (
            "fn f() -> Result[(), String]",
            "save(1)",
            "`save(1)?;` returns the error to the caller `",
        ),
        (
            "fn f() -> Result[(), Int]",
            "save(1)",
            "in a function that returns `Result[.., String]`",
        ),
        (
            "async fn f() -> Result[(), String]",
            "load()",
            "`(await load())?;` returns",
        ),
        (
            "async fn f() -> Result[(), String]",
            "await load()",
            "`(await load())?;` returns",
        ),
        (
            "async fn f() -> Result[(), String]",
            "load()",
            "`match await load() {",
        ),
    ] {
        let function =
            format!("{signature} effects {{ io }} capabilities {{ io }} {{ {call}; Ok(()) }}\n");
        let found = diagnostics_with_results(&function, "");
        assert_eq!(found.len(), 1, "{function}: {found:#?}");
        let help = found[0].help.join(" ");
        assert!(help.contains(text), "{function}: {help}");
    }
}

/// No call can fail there, so nothing speaks of a lost error.
#[test]
fn an_unused_constructor_has_a_help_of_its_own() {
    for (body, message, helps) in [
        (
            "match save(1) { Ok(_) => Ok(0), Err(_) => Err(\"low\") }; Ok(0)",
            "`Ok(0)` is not used",
            &["`return Ok(0);`", "`let result = match"][..],
        ),
        (
            "Ok(1); Ok(0)",
            "`Ok(1)` is not used",
            &["`return Ok(1);`", "remove it"],
        ),
        (
            "Err(\"low\"); Ok(0)",
            "`Err(\"low\")` is not used",
            &["`return Err(\"low\");`", "remove it"],
        ),
    ] {
        let function = format!(
            "fn f() -> Result[Int, String] effects {{ io }} capabilities {{ io }} {{ {body} }}\n"
        );
        let found = diagnostics_with_results(&function, "");
        assert_eq!(
            (found[0].code.as_str(), &*found[0].message),
            ("E6009", message)
        );
        let help = found[0].help.join(" ");
        for text in helps {
            assert!(help.contains(text), "{body}: {help}");
        }
        assert!(!help.contains("handles it here"), "{body}: {help}");
    }
}

/// `E2025` says how to end such a value, so there is no second error.
#[test]
fn a_value_that_must_be_ended_keeps_its_error() {
    let source = "#[must_end(end)]\nstruct Deal { id: Int }\n\
        impl Deal { fn end(self) -> () { } }\n\
        fn begin(id: Int) -> Result[Deal, String] { Ok(Deal { id: id }) }\n\
        fn main() -> Int { begin(1); 0 }\n";
    let found = diagnostics(source);
    let codes: Vec<_> = found.iter().map(|it| it.code.as_str()).collect();
    assert_eq!(codes, ["E2025"], "{found:#?}");
}

#[test]
fn apply_fixes_makes_the_program_right() {
    let dir = tempfile::tempdir().expect("tempdir");
    let example =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/core/unused_result_invalid.liy");
    let source = fs::read_to_string(example).expect("read the example");
    let main = dir.path().join("main.liy");
    let aic = |args: &[&str]| {
        let mut command = Command::new(support::liyana());
        let output = command
            .args(args)
            .arg(&main)
            .current_dir(dir.path())
            .output();
        let output = output.expect("run aic");
        let text = [output.stdout, output.stderr].concat();
        (
            output.status.code(),
            String::from_utf8(text).expect("a UTF-8 text"),
        )
    };
    fs::write(&main, &source).expect("write source");
    let (code, output) = aic(&["check"]);
    assert_eq!(code, Some(1), "{output}");
    assert_eq!(output.matches("error[").count(), 2, "{output}");
    let (code, output) = aic(&["diag", "apply-fixes"]);
    assert_eq!(code, Some(0), "{output}");
    let source = fs::read_to_string(&main).expect("read the program");
    let source = source.replace("    fs.write_text(", "    let _ = fs.write_text(");
    fs::write(&main, &source).expect("write source");
    let (code, output) = aic(&["run"]);
    assert_eq!((code, output.as_str()), (Some(0), "3\n"));
}
