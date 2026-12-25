//! `E6008`: a statement throws away the result of a call that does nothing else
//! (`src/typecheck/unused_results.rs`).

use std::fs;

use aicore::diagnostics::Severity;
use aicore::driver::{run_frontend, run_on_compiler_stack};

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

/// The help texts of the `E6008` warnings for a body of `main`.
fn warnings(body: &str) -> Vec<String> {
    let source = format!(
        "{DECLARATIONS}\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n\
         let mut v = [1, 2];\nlet mut c = Count {{ n: 1 }};\n\
         let m: Map[String, Int] = map.new_map();\n{body}\n0\n}}\n"
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let main = dir.path().join("main.aic");
    fs::write(&main, source).expect("write source");
    let front = run_on_compiler_stack("unused-results", move || run_frontend(&main))
        .expect("compiler thread")
        .expect("frontend");
    let (warnings, errors): (Vec<_>, Vec<_>) = (front.diagnostics.into_iter())
        .partition(|found| matches!(found.severity, Severity::Warning));
    assert!(errors.is_empty(), "{body}: {errors:#?}");
    assert!(warnings.iter().all(|found| found.code == "E6008"));
    warnings
        .into_iter()
        .map(|found| found.help.join(" "))
        .collect()
}

#[test]
fn a_result_that_nothing_uses_is_a_warning() {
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
        let found = warnings(body);
        assert_eq!(found.len(), 1, "{body}: {found:#?}");
        assert!(found[0].contains(code), "{body}: {found:#?}");
    }
}

#[test]
fn a_call_that_does_something_is_no_warning() {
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
        assert_eq!(warnings(body), Vec::<String>::new(), "{body}");
    }
}
