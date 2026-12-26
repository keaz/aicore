//! `#[no_alloc]`, `#[no_copy]` and `#[no_rc]`: promises about a function and everything
//! that it calls, see `docs/adr/0004-cost-model.md`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use aicore::codegen::{ArtifactKind, LinkOptions};
use aicore::cost::Settings;
use aicore::diagnostics::{Diagnostic, Severity};
use aicore::docgen::{generate_docs, DocFormat};
use aicore::driver::{
    run_frontend, run_frontend_with_sources, run_frontend_without_tests, FrontendOptions,
};
use aicore::formatter::format_program;
use aicore::semantic_diff::diff_files;
use aicore::symbol_query::{query_symbols, QueryFilters};
use tempfile::TempDir;

mod support;

/// A file with a program, in a folder of its own.
struct Program {
    folder: TempDir,
}

impl Program {
    fn new(text: &str) -> Self {
        let program = Self {
            folder: tempfile::tempdir().expect("a folder"),
        };
        fs::write(program.file(), text).expect("write the program");
        program
    }

    fn file(&self) -> PathBuf {
        self.folder.path().join("main.aic")
    }

    fn check(&self) -> Vec<Diagnostic> {
        run_frontend(&self.file()).expect("check").diagnostics
    }
}

fn check(text: &str) -> Vec<Diagnostic> {
    Program::new(text).check()
}

/// `E1382 5:9 this can ask for memory | 2:1 this is the promise`, without the names of
/// functions of the runtime.
fn shown(diagnostic: &Diagnostic) -> String {
    let spans = diagnostic.spans.iter().map(|span| {
        let label = span.label.as_deref().unwrap_or_default();
        let label = label.split(" (`aic_rt_").next().unwrap_or_default();
        let (line, column) = (span.start_line.unwrap_or(0), span.start_column.unwrap_or(0));
        let file = Path::new(&span.file).file_name().expect("a file");
        let file = match file.to_string_lossy().as_ref() {
            "main.aic" => String::new(),
            _ => format!("{} ", file.to_string_lossy()),
        };
        match file.is_empty() {
            true => format!("{line}:{column} {label}"),
            // The lines of `std` change.
            false => format!("{file}{label}"),
        }
    });
    format!(
        "{} {}",
        diagnostic.code,
        spans.collect::<Vec<_>>().join(" | ")
    )
}

fn found(text: &str) -> Vec<String> {
    check(text).iter().map(shown).collect()
}

#[test]
fn a_function_without_a_request_for_memory_keeps_its_promise() {
    let text = r#"import std.io;
import std.map;
import std.string;
import std.vec;

struct Point { x: Int, y: Int }
struct Lease { id: Int }
trait Drop[T] { fn drop(self: T) -> (); }
impl Drop[Lease] { fn drop(self: Lease) -> () { () } }

#[no_alloc]
fn sum(points: Vec[Point], from: Int) -> Int {
    let mut sum = 0;
    for i in from..points.len() { sum += points[i].x * points[i].y; };
    sum
}

#[no_alloc]
fn text(word: String) -> Int { if word == "stop" { 0 } else { word.len() } }

#[no_alloc]
fn moves(name: String) -> (String, Int) { (name, 1) }

#[no_alloc]
fn drops(lease: Lease) -> Int { let own = lease; own.id }

#[no_alloc]
fn count(stock: Map[String, Int]) -> Int { map.size(stock) }

#[no_alloc]
fn checked(n: Int) -> Int effects { panic } { if n < 0 { panic("negative") } else { n } }

#[no_alloc]
fn main() -> Int { 0 }

#[test]
fn uses() -> () effects { panic } {
    let stock: Map[String, Int] = map.new_map();
    let total = sum([Point { x: 1, y: 2 }], 0) + text("a") + moves("b").1 + drops(Lease { id: 1 })
        + count(stock) + checked(1);
    ()
}
"#;
    assert_eq!(found(text), Vec::<String>::new());
}

/// The declarations of the cases below, 11 lines. The function of a case is in line 13.
const DECLARATIONS: &str = r#"import std.vec; import std.string;
import std.box; import std.io;
fn label(n: Int) -> Int { f"{n}".len() }
fn twice(n: Int) -> Int { 2 * label(n) }
enum Tree { Leaf, Node(Box[Tree]) }
fn above(tree: Tree) -> Tree { Node(box.new_box(tree)) }
trait Drop[T] { fn drop(self: T) -> (); }
struct Loud { id: Int }
impl Drop[Loud] { fn drop(self: Loud) -> () { let n = label(self.id); () } }
fn apply(change: Fn(Int) -> Int, n: Int) -> Int { change(n) }
async fn later(n: Int) -> Int { n }
"#;

/// What the check says about a function with `attribute`.
fn found_in(attribute: &str, function: &str) -> Vec<String> {
    let text = format!("{DECLARATIONS}#[{attribute}]\n{function}\nfn main() -> Int {{ 0 }}\n");
    let without_promise = |spans: String| match spans.strip_suffix(" | 12:1 this is the promise") {
        Some(steps) => steps.to_string(),
        None => panic!("the promise is last: {spans}"),
    };
    found(&text).into_iter().map(without_promise).collect()
}

#[test]
fn each_place_that_can_ask_for_memory_breaks_the_promise() {
    let list = "a value goes away here, and nobody knows how many values are inside of each \
                other: the list of those that wait can ask for memory";
    let grows = "this asks for memory when the value grows or has a second owner";
    let cases = [
        (
            "fn f(n: Int) -> Int { let v = [n]; let w = [n, n]; v.len() + w.len() }",
            vec![
                "E1382 13:31 this can ask for memory".to_string(),
                "E1382 13:44 this can ask for memory".to_string(),
            ],
        ),
        (
            "fn f(n: Int) -> Int { twice(n) }",
            vec![
                "E1382 13:23 this can run `twice` | 4:31 this can run `label` | \
                 3:30 this can ask for memory"
                    .to_string(),
            ],
        ),
        // The storage can be large enough, but nobody knows.
        (
            "fn f(v: RefMut[Vec[Int]]) -> () { *v = vec.push(*v, 1); }",
            vec![format!("E1382 13:40 {grows}")],
        ),
        // Two variables can have the same vector.
        (
            "fn f(v: RefMut[Vec[Int]]) -> () { (*v)[0] = 1; }",
            vec![format!("E1382 13:35 {grows}")],
        ),
        // The runtime keeps a list for a tree that goes away.
        (
            "fn f(t: RefMut[Tree]) -> () { *t = Leaf(); }",
            vec![format!("E1382 13:31 {list}")],
        ),
        (
            "fn f(n: Int) -> Int { let loud = Loud { id: n }; loud.id }",
            vec![
                "E1382 13:58 a value goes away here, and that runs `Loud::drop` | \
                 9:55 this can run `label` | 3:30 this can ask for memory"
                    .to_string(),
            ],
        ),
        // A closure that only lives during the call is on the stack.
        (
            "fn f(n: Int) -> Fn(Int) -> Int { |x: Int| -> Int { x + n } }",
            vec!["E1382 13:34 this can ask for memory".to_string()],
        ),
        (
            "fn f(n: Int) -> Int { apply(|x: Int| -> Int { x + label(n) }, n) }",
            vec![
                "E1382 13:23 this can run a closure | 13:51 this can run `label` | \
                 3:30 this can ask for memory"
                    .to_string(),
            ],
        ),
        (
            "fn f(n: Int) -> () { let waiting = later(n); () }",
            vec!["E1382 13:36 this can ask for memory".to_string()],
        ),
        // The text of a panic is made before the panic.
        (
            "fn f(n: Int) -> () effects { panic } { if n < 0 { panic(f\"{n}\"); }; () }",
            vec![
                format!("E1382 13:57 {grows}"),
                "E1382 13:60 this can ask for memory".to_string(),
            ],
        ),
    ];
    for (function, expected) in cases {
        assert_eq!(found_in("no_alloc", function), expected, "{function}");
    }
}

#[test]
fn a_copy_breaks_no_copy_and_a_new_value_does_not() {
    let changes = "this copies the value when it has a second owner";
    let cases = [
        ("fn f(t: Tree) -> Tree { Node(box.new_box(t)) }", vec![]),
        ("fn f(s: String) -> (String, String) { (s, s) }", vec![]),
        (
            "fn f(l: RefMut[Loud], id: Int) -> () { l.id = id; }",
            vec![],
        ),
        ("async fn f(n: Int) -> Int { n }", vec![]),
        (
            "fn f(s: String) -> String { string.substring(s, 0, 1) }",
            vec!["E1383 13:29 this makes a copy".to_string()],
        ),
        (
            "fn f(v: RefMut[Vec[Int]]) -> () { (*v)[0] = 1; }",
            vec![format!("E1383 13:35 {changes}")],
        ),
        (
            "fn f(b: RefMut[Box[Int]]) -> () { **b = 1; }",
            vec![format!("E1383 13:35 {changes}")],
        ),
        // The compiler does not prove that the new vector has one owner.
        (
            "fn f(n: Int) -> Vec[Int] { vec.push([n], n) }",
            vec![format!("E1383 13:28 {changes}")],
        ),
        (
            "fn f(n: Int) -> Int { 1 + label(n) }",
            vec!["E1383 13:27 this can run `label` | 3:30 this makes a copy".to_string()],
        ),
    ];
    for (function, expected) in cases {
        assert_eq!(found_in("no_copy", function), expected, "{function}");
    }
}

#[test]
fn a_new_or_a_lost_owner_breaks_no_rc() {
    let cases = [
        ("fn f(s: String) -> (String, Int) { (s, s.len()) }", vec![]),
        // The function owns both texts, and one of them ends here.
        (
            "fn f(s: String, t: String) -> String { if s < t { s } else { t } }",
            vec!["E1384 13:66 a value loses an owner here"],
        ),
        (
            "fn f(s: String) -> (String, String) { (s, s) }",
            vec!["E1384 13:39 this can give a value one more owner"],
        ),
        // Nothing in the source shows this one.
        (
            "fn f(n: Int) -> Int { let one = [n]; one.len() }",
            vec!["E1384 13:48 a value loses an owner here"],
        ),
        (
            "fn f(s: RefMut[String]) -> () { *s = \"\"; }",
            vec!["E1384 13:33 a value loses an owner here"],
        ),
        (
            "async fn f(n: Int) -> Int { n }",
            vec!["E1384 13:1 each call of an `async fn` makes a frame, which goes away at the end"],
        ),
    ];
    for (function, expected) in cases {
        assert_eq!(found_in("no_rc", function), expected, "{function}");
    }
}

/// Each promise is checked alone, and one that holds is no excuse for another one.
#[test]
fn a_function_can_have_several_promises() {
    let text = |body: &str| {
        format!(
            "import std.string;\nextern \"C\" fn hash(value: Int) -> Int effects {{ }};\n\
             #[no_alloc]\n#[no_copy]\n#[no_rc]\n{body}\nfn main() -> Int {{ 0 }}\n"
        )
    };
    let reader = text("fn f(s: String, n: Int) -> Int { s.len() + n }");
    assert_eq!(found(&reader), Vec::<String>::new());
    let second = text("fn f(s: String) -> (String, String) { (s, s) }");
    assert_eq!(
        found(&second),
        ["E1384 6:39 this can give a value one more owner | 5:1 this is the promise"]
    );
    let unknown = text("fn f(n: Int) -> Int { unsafe { hash(n) } }");
    let promise = |line: u32| {
        format!("E1385 6:32 this calls the C function `hash` | {line}:1 this is the promise")
    };
    assert_eq!(found(&unknown), [promise(3), promise(4), promise(5)]);
}

#[test]
fn an_async_fn_cannot_promise_that_its_calls_ask_for_no_memory() {
    let text = "#[no_alloc]\nasync fn later(n: Int) -> Int { n }\nasync fn main() -> Int { 0 }\n";
    let found = check(text);
    assert_eq!(
        found.iter().map(shown).collect::<Vec<_>>(),
        [
            "E1382 2:1 each call of an `async fn` asks for memory for its frame | \
          1:1 this is the promise"
        ]
    );
    assert_eq!(found[0].severity, Severity::Error);
}

#[test]
fn work_that_the_compiler_does_not_know_is_not_proven() {
    let text = r#"import std.fs;
extern "C" fn checksum(value: Int) -> Int effects { };
fn inner(value: Int) -> Int { unsafe { checksum(value) } }
#[no_alloc]
fn of_c(value: Int) -> Int { inner(value) }
#[no_alloc]
fn of_the_system(path: String) -> Bool effects { fs } capabilities { fs } { fs.exists(path) }
fn main() -> Int { 0 }
"#;
    let found = found(text);
    let unknown: Vec<_> = found.iter().filter(|it| it.starts_with("E1385")).collect();
    assert_eq!(
        unknown[0],
        "E1385 5:30 this can run `inner` | 3:40 this calls the C function `checksum` | \
         4:1 this is the promise"
    );
    assert!(
        unknown[1].contains("of the system or of a C library"),
        "{found:#?}"
    );
}

/// Nobody in the package calls `each`, but a function value is no argument of a program
/// that the compiler can see completely.
#[test]
fn a_function_value_from_unknown_code_is_not_proven() {
    let text = "import std.string;\n\
                #[no_alloc]\n\
                fn each(change: Fn(Int) -> Int, n: Int) -> Int { change(n) }\n";
    let main = "fn main() -> Int { each(|n: Int| -> Int { n + 1 }, 1) }\n";
    let without_main = found(text);
    assert_eq!(without_main.len(), 1, "{without_main:#?}");
    assert!(
        without_main[0].starts_with("E1385 3:50 "),
        "{without_main:#?}"
    );
    assert_eq!(found(&format!("{text}{main}")), Vec::<String>::new());
    // The function does not ask for memory. One of its callers does.
    let main = "fn main() -> Int { each(|n: Int| -> Int { f\"{n}\".len() }, 1) }\n";
    assert_eq!(
        found(&format!("{text}{main}")),
        [
            "E1382 3:50 this can run a closure | 4:46 this can ask for memory | \
          2:1 this is the promise"
        ]
    );
}

#[test]
fn each_instance_of_a_generic_function_keeps_the_promise() {
    let text = r#"import std.string; trait Size[T] { fn size(self: T) -> Int; }
struct Small { n: Int }
struct Large { n: Int }
impl Size[Small] { fn size(self: Small) -> Int { self.n } }
impl Size[Large] { fn size(self: Large) -> Int { f"{self.n}".len() } }
#[no_alloc]
fn double[T: Size](value: T) -> Int { 2 * value.size() }
#[no_alloc]
fn nobody_calls[T](value: T) -> Int { 1 }
"#;
    let check = |main: &str| check(&format!("{text}{main}"));
    let warning = |found: &Diagnostic| {
        assert_eq!(shown(found), "E1385 8:1 ");
        assert_eq!(found.severity, Severity::Warning);
    };
    let found = check("fn main() -> Int { double(Small { n: 1 }) }");
    assert_eq!(found.len(), 1, "{found:#?}");
    warning(&found[0]);

    let found = check("fn main() -> Int { double(Small { n: 1 }) + double(Large { n: 1 }) }");
    assert_eq!(found.len(), 2, "{found:#?}");
    assert_eq!(
        found[0].message,
        "`double` is marked `#[no_alloc]`, and it can allocate memory when `T` is `Large`"
    );
    assert_eq!(
        shown(&found[0]),
        "E1382 7:43 this can run `Large::size` | 5:53 this can ask for memory | \
         6:1 this is the promise"
    );
    warning(&found[1]);

    // A build does not have the code of the tests, so it says nothing about this.
    let program = Program::new(&format!("{text}fn main() -> Int {{ 0 }}\n"));
    let front = run_frontend_without_tests(&program.file(), FrontendOptions::default());
    assert_eq!(front.expect("check").diagnostics, Vec::<Diagnostic>::new());
}

#[test]
fn a_method_promises_for_its_own_body() {
    let text = r#"import std.string; trait Size[T] {
    #[no_alloc]
    fn size(self: T) -> Int { f"{1}".len() }
    fn plain(self: T) -> Int;
}
trait Shape { fn area(self: Self) -> Int; }
struct A { n: Int }
struct B { n: Int }
impl Size[A] { fn plain(self: A) -> Int { 1 } }
impl Size[B] {
    fn size(self: B) -> Int { f"{self.n}".len() }
    #[no_alloc]
    fn plain(self: B) -> Int { self.n }
}
impl A {
    #[no_alloc]
    fn text(self: A) -> String { f"{self.n}" }
}
impl Shape[A] { fn area(self: A) -> Int { 1 } }
impl Shape[B] { fn area(self: B) -> Int { f"{self.n}".len() } }
#[no_alloc]
fn area_of(shape: dyn Shape) -> Int { shape.area() }
fn main() -> Int { A { n: 1 }.size() + B { n: 1 }.size() + area_of(A { n: 1 }) + area_of(B { n: 1 }) }
"#;
    let found = found(text);
    let starts = found.iter().map(|text| {
        let (start, _) = text.split_once(" | ").expect("two spans");
        start.to_string()
    });
    assert_eq!(
        starts.collect::<Vec<_>>(),
        [
            "E1382 3:31 this asks for memory when the value grows or has a second owner",
            "E1382 3:34 this can ask for memory",
            "E1382 17:34 this asks for memory when the value grows or has a second owner",
            "E1382 17:37 this can ask for memory",
            "E1382 22:39 this can run `B::area`",
        ],
        "{found:#?}"
    );
}

#[test]
fn the_attribute_stands_once_before_a_body() {
    let cases = [
        (
            "#[no_alloc] struct P { x: Int }",
            "`#[no_alloc]` is not supported on a struct",
            None,
        ),
        (
            "struct P { #[no_alloc] x: Int }",
            "`#[no_alloc]` is not supported on a struct field",
            None,
        ),
        (
            "#[no_alloc] extern \"C\" fn c(x: Int) -> Int effects { };",
            "`#[no_alloc]` is not supported on an `extern` function",
            None,
        ),
        (
            "trait T1[T] { #[no_alloc] fn m(self: T) -> Int; }",
            "`#[no_alloc]` is not supported on a trait method signature",
            None,
        ),
        (
            "#[no_alloc(\"always\")] fn f() -> Int { 1 }",
            "`#[no_alloc]` takes no arguments",
            Some("#[no_alloc] fn f() -> Int { 1 }"),
        ),
        (
            "#[no_alloc] #[no_alloc] fn f() -> Int { 1 }",
            "`#[no_alloc]` is there twice",
            Some("#[no_alloc]  fn f() -> Int { 1 }"),
        ),
    ];
    for (item, message, fixed) in cases {
        let text = format!("{item}\nfn main() -> Int {{ 0 }}\n");
        let found = check(&text);
        assert_eq!(found.len(), 1, "{item}: {found:#?}");
        assert_eq!(
            (found[0].code.as_str(), found[0].message.as_str()),
            ("E1386", message)
        );
        let Some(fixed) = fixed else {
            assert!(!found[0].help.is_empty(), "{item}");
            continue;
        };
        let [fix] = &found[0].suggested_fixes[..] else {
            panic!("one fix: {found:#?}");
        };
        let (start, end) = (fix.start.expect("a start"), fix.end.expect("an end"));
        let mut text = text;
        text.replace_range(start..end, fix.replacement.as_deref().expect("a text"));
        assert_eq!(text.lines().next(), Some(fixed));
        assert_eq!(check(&text), Vec::<Diagnostic>::new());
    }
}

/// In a library, a function owns its parameters and gives them back.
#[test]
fn a_build_of_a_library_judges_the_function_again() {
    let program = Program::new(
        "import std.box;\n\
         enum Tree { Leaf, Node(Box[Tree]) }\n\
         #[no_alloc]\n\
         pub fn is_leaf(tree: Tree) -> Bool { match tree { Leaf => true, Node(_) => false } }\n\
         fn main() -> Int { if is_leaf(Leaf()) { 0 } else { 1 } }\n",
    );
    assert_eq!(program.check(), Vec::<Diagnostic>::new());

    let front = run_frontend_without_tests(&program.file(), FrontendOptions::default());
    let front = front.expect("check");
    let link = LinkOptions::default();
    for artifact in [ArtifactKind::Exe, ArtifactKind::Obj, ArtifactKind::Lib] {
        let build = Settings {
            artifact,
            ..Settings::of_program(&link)
        };
        let found = front.build_diagnostics(&build);
        let codes: Vec<_> = found.iter().map(|found| found.code.as_str()).collect();
        match artifact {
            ArtifactKind::Exe => assert_eq!(codes, [""; 0]),
            _ => assert_eq!(codes, ["E1382", "E1385"], "{found:#?}"),
        }
    }
    // The command ends in the same way.
    let output = program.folder.path().join("libtree.a");
    let run = Command::new(support::aic())
        .args(["build", "--artifact", "lib", "-o"])
        .args([&output, &program.file()])
        .output()
        .expect("run aic");
    let shown = String::from_utf8_lossy(&run.stderr) + String::from_utf8_lossy(&run.stdout);
    assert!(!run.status.success() && shown.contains("E1382"), "{shown}");
    assert!(!output.exists());
}

/// A program without a promise pays nothing: no code is made for the check.
#[test]
fn only_a_program_with_a_promise_is_analyzed() {
    let phases = |attribute: &str| {
        let program = Program::new(&format!("{attribute}fn main() -> Int {{ 0 }}\n"));
        let events = program.folder.path().join("events.jsonl");
        let run = Command::new(support::aic())
            .arg("check")
            .arg(program.file())
            .env("AIC_TELEMETRY_PATH", &events)
            .output()
            .expect("run aic");
        assert!(run.status.success(), "{run:?}");
        fs::read_to_string(events).expect("read the events")
    };
    assert!(!phases("").contains("llvm_emit"));
    assert!(phases("#[no_alloc]\n").contains("llvm_emit"));
}

/// The lines are those of the text in the editor, not of the file.
#[test]
fn text_that_is_not_saved_has_the_right_lines() {
    let program = Program::new("fn main() -> Int { 0 }\n");
    let text =
        "import std.string;\n\n\n#[no_alloc]\nfn f(n: Int) -> Int { f\"{n}\".len() }\nfn main() -> Int { 0 }\n";
    let file = fs::canonicalize(program.file()).expect("the path");
    let sources = BTreeMap::from([(file.clone(), text.to_string())]);
    let front = run_frontend_with_sources(&file, FrontendOptions::default(), &sources);
    let found = front.expect("check").diagnostics;
    assert_eq!(
        found.iter().map(shown).collect::<Vec<_>>(),
        [
            "E1382 5:23 this asks for memory when the value grows or has a second owner | 4:1 this is the promise",
            "E1382 5:26 this can ask for memory | 4:1 this is the promise",
        ]
    );
}

#[test]
fn the_tools_show_the_promise() {
    let old =
        "/// Adds.\n#[no_alloc]\n#[no_rc]\npub fn add(a: Int, b: Int) -> Int {\n    a + b\n}\n";
    let old = Program::new(old);
    let front = run_frontend(&old.file()).expect("check");
    assert_eq!(front.diagnostics, Vec::<Diagnostic>::new());

    let formatted = format_program(&front.ir);
    assert!(
        formatted.contains("#[no_alloc]\n#[no_rc]\npub fn add("),
        "{formatted}"
    );
    let json = serde_json::to_string(&front.ir).expect("write the IR");
    let read: aicore::ir::Program = serde_json::from_str(&json).expect("read the IR");
    assert_eq!(format_program(&read), formatted);

    let folder = old.folder.path().join("docs");
    let docs = generate_docs(&front, &folder, &old.file(), DocFormat::Markdown);
    let docs = docs.expect("write the documents").primary_path;
    let docs = fs::read_to_string(docs).expect("read");
    assert!(docs.contains("#[no_alloc] #[no_rc] fn add("), "{docs}");

    let filters = QueryFilters::default();
    let symbols = query_symbols(&old.file(), filters).expect("find the symbols");
    let symbols = serde_json::to_string(&symbols).expect("write the symbols");
    assert!(
        symbols.contains("#[no_alloc] #[no_rc] fn add("),
        "{symbols}"
    );

    let new = Program::new("/// Adds.\npub fn add(a: Int, b: Int) -> Int {\n    a + b\n}\n");
    let kinds = |old: &Program, new: &Program| {
        let report = diff_files(&old.file(), &new.file()).expect("compare");
        let changes = report.changes.into_iter();
        changes
            .map(|change| (change.kind, change.breaking))
            .collect::<Vec<_>>()
    };
    let kind = "cost_contracts_changed".to_string();
    assert_eq!(kinds(&old, &new), [(kind.clone(), true)]);
    assert_eq!(kinds(&new, &old), [(kind, false)]);
}
