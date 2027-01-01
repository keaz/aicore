//! `#[no_alloc]`, `#[no_copy]`, `#[no_rc]` and `#[no_panic]`: promises about a function and
//! everything that it calls, see `docs/adr/0004-cost-model.md`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use liyana::codegen::{
    emit_llvm_with_resolution_and_options, ArtifactKind, CodegenOptions, LinkOptions,
};
use liyana::cost::Settings;
use liyana::diagnostics::{Diagnostic, Severity};
use liyana::docgen::{generate_docs, DocFormat};
use liyana::driver::FrontendOptions;
use liyana::formatter::format_program;
use liyana::symbol_query::QueryFilters;
use tempfile::TempDir;

mod support;

use support::library::driver::{
    run_frontend, run_frontend_with_sources, run_frontend_without_tests,
};
use support::library::semantic_diff::diff_files;
use support::library::symbol_query::query_symbols;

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
        self.folder.path().join("main.liy")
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
            "main.liy" => String::new(),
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
    // A note about a `requires` clause that is a check at run time is no answer.
    let found = check(text)
        .into_iter()
        .filter(|it| it.severity != Severity::Note);
    found.map(|it| shown(&it)).collect()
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
    found_after(DECLARATIONS, attribute, function)
}

/// The same, after other declarations with 11 lines.
fn found_after(declarations: &str, attribute: &str, function: &str) -> Vec<String> {
    let text = format!("{declarations}#[{attribute}]\n{function}\nfn main() -> Int {{ 0 }}\n");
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

/// The runtime checks the mark of a list only with `--check-leaks`. Without it, a loop that writes
/// or pushes calls nothing that the compiler does not know.
#[test]
fn a_loop_that_changes_a_list_has_no_unknown_work() {
    let text = r#"import std.vec;
#[no_copy]
fn writes(list: Vec[Int], n: Int) -> Int { let mut v = list; for i in 0..n { v[0] = i; }; v.len }
#[no_copy]
fn pushes(list: Vec[Int], n: Int) -> Int { let mut v = list; for i in 0..n { v = v.push(i); }; v.len }
fn main() -> Int { writes([1], 2) + pushes([1], 2) }
"#;
    let found = found(text);
    for line in ["E1383 3:", "E1383 5:"] {
        assert!(found.iter().any(|it| it.starts_with(line)), "{found:#?}");
    }
    assert!(found.iter().all(|it| it.starts_with("E1383")), "{found:#?}");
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
    let run = Command::new(support::liyana())
        .args(["build", "--artifact", "lib", "-o"])
        .args([&output, &program.file()])
        .output()
        .expect("run aic");
    let shown = String::from_utf8_lossy(&run.stderr) + String::from_utf8_lossy(&run.stdout);
    assert!(!run.status.success() && shown.contains("E1382"), "{shown}");
    assert!(!output.exists());
}

/// How often each phase ran in a command on a program with one function.
fn phases_of(command: &[&str], attribute: &str) -> BTreeMap<String, usize> {
    let program = Program::new(&format!("{attribute}fn main() -> Int {{ 0 }}\n"));
    let events = program.folder.path().join("events.jsonl");
    let run = Command::new(support::liyana())
        .args(command)
        .arg(program.file())
        .current_dir(program.folder.path())
        .env("LIYANA_TELEMETRY_PATH", &events)
        .output()
        .expect("run aic");
    assert!(run.status.success(), "{run:?}");
    let mut phases = BTreeMap::new();
    for line in fs::read_to_string(events).expect("the events").lines() {
        let event: serde_json::Value = serde_json::from_str(line).expect("an event");
        if event["kind"] == "phase" && event["command"] != "frontend" {
            let [command, phase] = ["command", "phase"].map(|key| event[key].as_str().unwrap());
            *phases.entry(format!("{command}.{phase}")).or_default() += 1;
        }
    }
    phases
}

/// A program without a promise pays nothing: no code is made for the check. With a promise,
/// the analysis runs once, also when a report asks for the same costs.
#[test]
fn each_part_of_the_analysis_runs_once() {
    assert_eq!(phases_of(&["check"], ""), BTreeMap::new());
    let costs = [
        "lowering.contracts",
        "lowering.call_plan",
        "codegen.llvm_emit",
        "cost.read_code",
        "cost.summaries",
    ];
    let once = |phases: &[&str]| -> BTreeMap<String, usize> {
        phases.iter().map(|phase| (phase.to_string(), 1)).collect()
    };
    assert_eq!(phases_of(&["check"], "#[no_alloc]\n"), once(&costs));
    let report = ["ownership.analyze_data", "cost.report", "cost.json"];
    let all = once(&[&costs[..], &report].concat());
    for form in ["--report-ownership", "--report-ownership=full"] {
        for attribute in ["", "#[no_alloc]\n"] {
            assert_eq!(phases_of(&["check", "--json", form], attribute), all);
        }
    }
}

/// Only a build needs to know which overflow checks have a proof. To find that out takes
/// longer than all the rest of a report.
#[test]
fn only_a_build_looks_for_proved_steps() {
    let phase = "lowering.proved_steps";
    assert_eq!(phases_of(&["build"], "")[phase], 1);
    assert_eq!(phases_of(&["build"], "#[no_alloc]\n")[phase], 1);
    for command in ["--report-ownership=full", "--trust"] {
        assert!(!phases_of(&["check", command], "").contains_key(phase));
    }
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
    let read: liyana::ir::Program = serde_json::from_str(&json).expect("read the IR");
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

#[test]
fn a_function_without_a_panic_keeps_its_promise() {
    let text = r#"import std.box;
import std.map;
import std.panic;
import std.string;
import std.vec;

type Percent = Int where 0 <= self && self <= 100;
struct Range { low: Int, high: Int } invariant low <= high
enum Tree { Leaf, Node(Box[Tree]) }

#[no_panic]
fn sum(points: Vec[Int]) -> Int {
    let mut sum = 0;
    for i in 0..points.len() { sum = sum.wrapping_add(points[i]); };
    sum
}

// A caller has to prove the clause, so it is no way to a panic of this function.
#[no_panic]
fn part(n: Int) -> Int requires n > 0 { 10 / n }

#[no_panic]
fn guarded(n: Int) -> Int { if n > 0 { part(n) } else { 0 } }

#[no_panic]
fn text(n: Int, words: Vec[String]) -> String { f"{n}: {string.join(words, ", ")}".trim() }

#[no_panic]
fn grow(words: Vec[String], stock: Map[String, Int]) -> Int {
    vec.push(words, "end").len() - map.size(stock) / 2
}

#[no_panic]
fn half(p: Percent) -> Int { p / 2 }

// The whole program is known, and nothing in it leaves a false invariant.
#[no_panic]
fn width(r: Range) -> Int { if r.low < 0 { 0 } else { r.high - r.low } }

#[no_panic]
fn is_leaf(tree: Tree) -> Bool { match tree { Leaf => true, Node(_) => false } }

fn divide(a: Int, b: Int) -> Int { a / b }

#[no_panic]
fn caught(n: Int) -> Int {
    match panic.catch(|| -> Int { divide(1, n) }) { Ok(value) => value, Err(_) => 0 }
}

#[no_panic]
fn main() -> Int {
    let sizes = [sum([1]), guarded(3), text(1, ["a"]).len(), grow([], map.new_map())];
    let others = [half(Percent(3)), width(Range { low: 1, high: 2 }), caught(0)];
    if is_leaf(Leaf()) && sizes.len() == others.len() { 0 } else { 1 }
}
"#;
    assert_eq!(found(text), Vec::<String>::new());
}

/// The declarations of the cases below, 11 lines. The function of a case is in line 13.
const DECLARATIONS_FOR_PANICS: &str = r#"import std.vec; import std.string; import std.map;
import std.box; import std.io; import std.panic;
fn half(n: Int) -> Int { 100 / n }
fn twice(n: Int) -> Int { half(n) }
fn needs(n: Int) -> Int requires n > 0 { n }
trait Drop[T] { fn drop(self: T) -> (); }
struct Loud { id: Int }
impl Drop[Loud] { fn drop(self: Loud) -> () { let n = half(self.id); () } }
struct Range { low: Int, high: Int } invariant low <= high
fn apply(change: Fn(Int) -> Int, n: Int) -> Int { change(n) }
#[may_panic(division, reason = "a test")] fn accepted(n: Int) -> Int { 1 / n }
"#;

#[test]
fn each_place_that_can_panic_breaks_the_promise() {
    let clause = "can break a `requires` clause, and this stops the program";
    let unproved = |column: usize| {
        format!(
            "E1390 13:{column} this runs a function with a `requires` clause, and nothing proves \
             the clause here"
        )
    };
    let cases = [
        (
            "fn f(a: Int, b: Int) -> Int { a + b }",
            vec!["E1390 13:31 `a + b` can overflow, and this stops the program".to_string()],
        ),
        (
            "fn f(v: Vec[Int], i: Int) -> Int { v[i] }",
            vec![
                "E1390 13:36 the index in `v[i]` can be outside, and this stops the program"
                    .to_string(),
            ],
        ),
        // The way goes through the functions in between.
        (
            "fn f(n: Int) -> Int { twice(n) }",
            vec![
                "E1390 13:23 this can run `twice` | 4:27 this can run `half` | \
                 3:26 `100 / n` can divide by 0, and this stops the program"
                    .to_string(),
            ],
        ),
        (
            "fn f(n: Int) -> Int { needs(n) }",
            vec![format!("E1390 13:23 the call `needs(n)` {clause}")],
        ),
        // The own `ensures` clause is a check of this function.
        (
            "fn f(n: Int) -> Int ensures result > 0 { n }",
            vec![
                "E1390 13:29 the clause `ensures result > 0` can be false, and this stops the \
                 program"
                    .to_string(),
            ],
        ),
        (
            "fn f(n: Int) -> Range { Range { low: n, high: 0 } }",
            vec![
                "E1390 13:25 `Range { low: n, high: 0 }` can break a condition, and this stops \
                 the program"
                    .to_string(),
            ],
        ),
        (
            "fn f(n: Int) -> Int effects { panic } { panic(\"no\") }",
            vec!["E1390 13:47 `\"no\"` stops the program".to_string()],
        ),
        (
            "fn f(n: Int) -> Int { let loud = Loud { id: n }; loud.id }",
            vec![
                "E1390 13:58 a value goes away here, and that runs `Loud::drop` | \
                 8:55 this can run `half` | \
                 3:26 `100 / n` can divide by 0, and this stops the program"
                    .to_string(),
            ],
        ),
        // A closure counts where it is called.
        (
            "fn f(n: Int) -> Int { apply(|x: Int| -> Int { half(x) }, n) }",
            vec![
                "E1390 13:23 this can run a closure | 13:47 this can run `half` | \
                 3:26 `100 / n` can divide by 0, and this stops the program"
                    .to_string(),
            ],
        ),
        (
            "fn f(n: Int) -> Fn(Int) -> Int { |x: Int| -> Int { half(x) } }",
            vec![],
        ),
        // Nobody checks the clause before the call of such a value.
        (
            "fn f(n: Int) -> Int { apply(needs, n) }",
            vec![
                "E1390 13:23 this runs a function with a `requires` clause, and nothing proves \
                 the clause here"
                    .to_string(),
            ],
        ),
        (
            "fn f(n: Int) -> Int { let change = needs; change(n) }",
            vec![unproved(43)],
        ),
        (
            "fn f(v: Vec[Int]) -> Vec[Int] { vec.map_vec(v, needs) }",
            vec![unproved(33)],
        ),
        (
            "fn f(n: Int) -> Int { let all = [needs]; let change = all[0]; change(n) }",
            vec![unproved(63)],
        ),
        (
            "fn f(n: Int) -> Int { let change = |x: Int| -> Int { needs(x) }; change(n) }",
            vec![format!(
                "E1390 13:66 this can run a closure | 13:54 the call `needs(x)` {clause}"
            )],
        ),
        // A closure can prove the clause.
        (
            "fn f(n: Int) -> Int {\n\
             let change = |x: Int| -> Int { if x > 0 { needs(x) } else { 0 } }; change(n) }",
            vec![],
        ),
        // Without a call there is no check.
        ("fn f() -> Fn(Int) -> Int { needs }", vec![]),
        // `#[may_panic(..)]` accepts a place. It does not say that the place never panics.
        (
            "fn f(n: Int) -> Int { accepted(n) }",
            vec!["E1390 13:23 this can run `accepted` | \
                 11:72 `1 / n` can divide by 0, and this stops the program"
                .to_string()],
        ),
    ];
    for (function, expected) in cases {
        let found = found_after(DECLARATIONS_FOR_PANICS, "no_panic", function);
        assert_eq!(found, expected, "{function}");
    }
}

/// Without these rules each function with a `Box` or a struct with an invariant would break
/// its promise, or a panic that is over could break one that the compiler accepted.
#[test]
fn a_program_that_can_see_what_a_panic_left_proves_less() {
    let text = |rest: &str| {
        format!(
            "import std.box; import std.concurrent;\n\
             trait Drop[T] {{ fn drop(self: T) -> (); }}\n\
             struct Range {{ low: Int, high: Int }} invariant 0 <= low && low <= high\n\
             #[no_panic]\n\
             fn width(r: Range) -> Int {{ r.high - r.low }}\n\
             #[no_panic]\n\
             fn inside(b: Box[Int]) -> Int {{ *b }}\n\
             {rest}\n"
        )
    };
    let main = "fn main() -> Int { width(Range { low: 0, high: inside(box.new_box(1)) }) }";
    let empty = "E1390 7:33 an earlier panic can leave this `Box`, closure or `dyn` value empty, \
                 and this stops the program | 6:1 this is the promise";
    let overflow = "E1390 5:29 `r.high - r.low` can overflow, and this stops the program | \
                    4:1 this is the promise";
    assert_eq!(found(&text(main)), Vec::<String>::new());

    // The values in a `drop` method can be those that a panic left.
    let boxes = "struct Loud { inner: Box[Int] }\n\
                 impl Drop[Loud] { fn drop(self: Loud) -> () { let n = inside(self.inner); () } }";
    assert_eq!(found(&text(&format!("{boxes}\n{main}"))), [empty]);
    let ranges = "struct Loud { inner: Range }\n\
                  impl Drop[Loud] { fn drop(self: Loud) -> () { let n = width(self.inner); () } }";
    assert_eq!(found(&text(&format!("{ranges}\n{main}"))), [overflow]);

    // A program that uses this package can have such a method.
    let without_main = Program::new(&text(""));
    let mut found = without_main.check();
    found.retain(|it| it.severity == Severity::Error);
    assert_eq!(found.iter().map(shown).collect::<Vec<_>>(), [overflow]);
    assert!(
        found[0].help[0].starts_with("the proof counts on the invariant of `Range`"),
        "{found:#?}"
    );
}

/// A package that is checked alone has only its own code. When this code can see an empty value,
/// it counts. Other code is left to the program that uses the package.
#[test]
fn an_empty_value_counts_in_a_package_that_shows_it_itself() {
    let text = "import std.box; import std.concurrent;\n\
                trait Drop[T] { fn drop(self: T) -> (); }\n\
                #[no_panic]\n\
                fn inside(b: Box[Int]) -> Int { *b }\n";
    let empty = "E1390 4:33 an earlier panic can leave this `Box`, closure or `dyn` value empty, \
                 and this stops the program | 3:1 this is the promise";
    assert_eq!(found(text), Vec::<String>::new());
    for own in [
        "struct Loud { inner: Box[Int] }\n\
         impl Drop[Loud] { fn drop(self: Loud) -> () { let n = inside(self.inner); () } }\n",
        "fn again(m: Mutex[Box[Int]]) -> Bool effects { concurrency } {\n\
         concurrent.clear_panic(m).is_ok()\n}\n",
        "fn again(m: RwLock[Box[Int]]) -> Bool effects { concurrency } {\n\
         concurrent.clear_rwlock_panic(m).is_ok()\n}\n",
    ] {
        assert_eq!(found(&format!("{text}{own}")), [empty], "{own}");
    }
}

/// Each function that waits for a task returns an error for a panic in it. A function that
/// `std` runs in the task of the caller is no task.
#[test]
fn a_panic_in_a_task_does_not_reach_the_caller() {
    let program = |attribute: &str, body: &str| {
        format!(
            "import std.concurrent; import std.vec;\n\
             fn bad(n: Int) -> Int {{ 1 / n }}\n\
             {attribute}\n\
             fn f(n: Int) -> Bool effects {{ concurrency }} capabilities {{ concurrency }} {{\n\
             {body}\n\
             }}\n\
             fn main() -> Int effects {{ concurrency }} capabilities {{ concurrency }} {{\n\
             if f(0) {{ 1 }} else {{ 0 }}\n\
             }}\n"
        )
    };
    let start = "let Ok(t) = concurrent.try_spawn(|| -> Int { bad(n) }) else { return false; };";
    let scoped = |rest: &str| {
        format!(
            "concurrent.try_scoped(|s: Scope| -> Bool {{\n\
             let Ok(t) = concurrent.try_scope_spawn(s, || -> Int {{ bad(n) }}) else {{ return false; }};\n\
             {rest} }}).unwrap_or(false)"
        )
    };
    let of_tasks = [
        format!("{start} concurrent.join(t).is_ok()"),
        format!("{start} concurrent.join_value(t).is_ok()"),
        format!("{start} concurrent.join_task(t).is_ok()"),
        format!("{start} concurrent.timeout_task(t, 10_000).is_ok()"),
        format!(
            "{start} let copy = t; let _ = concurrent.poll_value_task(t);\n\
             concurrent.join(copy).is_ok()"
        ),
        format!(
            "{start} let copy = t; let _ = concurrent.cancel_task(t);\n\
             concurrent.join(copy).is_ok()"
        ),
        format!(
            "{start} let copy = t; let _ = concurrent.cancel_value_task(t);\n\
             concurrent.join(copy).is_ok()"
        ),
        "let Ok(t) = concurrent.try_spawn_named(\"name\", || -> Int { bad(n) }) else {\n\
         return false; };\n\
         concurrent.join(t).is_ok()"
            .to_string(),
        scoped("concurrent.join(t).is_ok()"),
        scoped("concurrent.scope_join_all(s).is_ok()"),
        scoped("let _ = concurrent.scope_cancel(s); false"),
        // The end of the scope waits for the task.
        scoped("false"),
    ];
    for body in of_tasks {
        assert_eq!(
            found(&program("#[no_panic]", &body)),
            Vec::<String>::new(),
            "{body}"
        );
        // The run shows the same: the panic of the task does not end the program.
        let program = Program::new(&program("", &body));
        let output = program.folder.path().join("run");
        let build = Command::new(support::liyana())
            .arg("build")
            .arg(program.file())
            .arg("-o")
            .arg(&output)
            .output()
            .expect("run aic");
        assert!(build.status.success(), "{body}: {build:?}");
        let run = Command::new(&output).output().expect("run the program");
        assert_eq!(run.status.code(), Some(0), "{body}: {run:?}");
    }
    for body in [
        "concurrent.try_scoped(|_s: Scope| -> Bool { bad(n) > 0 }).unwrap_or(false)",
        "let Ok(local) = concurrent.try_thread_local(|| -> Int { bad(n) }) else {\n\
         return false; };\n\
         concurrent.tl_get(local) > 0",
    ] {
        let found = found(&program("#[no_panic]", body));
        assert!(
            found
                .iter()
                .any(|it| it.contains("2:25 `1 / n` can divide by 0")),
            "{body}: {found:#?}"
        );
    }
}

/// Nothing changes without the attribute, and with it only the answer of the check.
#[test]
fn the_attribute_changes_no_code() {
    let text = |attribute: &str| {
        format!(
            "import std.box; import std.vec;\n\
             fn needs(n: Int) -> Int requires n > 0 {{ 10 / n }}\n\
             {attribute}\n\
             fn f(v: Vec[Int], b: Box[Int]) -> Int {{\n\
             if v.len() > 1 {{ needs(3).wrapping_add(v[1] / 2) }} else {{ *b }}\n\
             }}\n\
             fn main() -> Int {{ f([1, 2], box.new_box(1)) }}\n"
        )
    };
    let code = |attribute: &str, debug_info: bool| {
        let program = Program::new(&text(attribute));
        let front = run_frontend(&program.file()).expect("check");
        assert_eq!(
            front.diagnostics.iter().filter(|it| it.is_error()).count(),
            0
        );
        let options = CodegenOptions {
            debug_info,
            ..CodegenOptions::default()
        };
        let output = emit_llvm_with_resolution_and_options(
            &front.lowered(),
            Some(&front.resolution),
            "main.liy",
            options,
        );
        let folder = program.folder.path().canonicalize().expect("the folder");
        let code = output.expect("the code").llvm_ir;
        code.replace(&*folder.to_string_lossy(), "")
    };
    for debug_info in [false, true] {
        let with = code("#[no_panic]", debug_info);
        assert_eq!(code("", debug_info), with);
        assert!(!with.contains("aic_proved_call") && !with.contains("aic_rt_checked_panic"));
    }
}

/// A second panic during the first one ends the program, so `panic.catch` does not help.
#[test]
fn a_panic_in_a_drop_method_counts_behind_panic_catch() {
    let text = |drop: &str| {
        format!(
            "import std.io; import std.panic;\n\
             trait Drop[T] {{ fn drop(self: T) -> (); }}\n\
             struct Loud {{ id: Int }}\n\
             impl Drop[Loud] {{ fn drop(self: Loud) -> () {{ {drop} }} }}\n\
             fn work(n: Int) -> Int {{ let loud = Loud {{ id: n }}; 10 / n }}\n\
             #[no_panic]\n\
             fn f(n: Int) -> Int {{\n\
             match panic.catch(|| -> Int {{ work(n) }}) {{ Ok(n) => n, Err(_) => 0 }}\n\
             }}\n\
             fn main() -> Int {{ f(1) }}\n"
        )
    };
    assert_eq!(found(&text("()")), Vec::<String>::new());
    let found = check(&text("let n = 1 / self.id; ()"));
    let found: Vec<_> = found.iter().filter(|it| it.code == "E1390").collect();
    assert_eq!(found.len(), 1, "{found:#?}");
    let help = found[0].help.last().expect("a help");
    assert!(help.starts_with("`Loud::drop` can panic."), "{help}");
}

#[test]
fn a_panic_that_the_compiler_does_not_know_is_not_proven() {
    let text = "import std.fs; extern \"C\" fn checksum(value: Int) -> Int effects { };\n\
                fn inner(value: Int) -> Int { unsafe { checksum(value) } }\n\
                #[no_panic]\n\
                fn of_c(value: Int) -> Int { inner(value) }\n\
                #[no_panic]\n\
                fn each(change: Fn(Int) -> Int, n: Int) -> Int { change(n) }\n";
    let of_c = "E1385 4:30 this can run `inner` | 2:40 this calls the C function `checksum` | \
                3:1 this is the promise";
    let without_main = found(text);
    assert_eq!(without_main.len(), 2, "{without_main:#?}");
    assert_eq!(without_main[0], of_c);
    assert!(without_main[1].starts_with("E1385 6:50 "));
    // A function value is known in a whole program. Reading a file cannot panic.
    let main = "#[no_panic]\n\
                fn read(path: String) -> Bool effects { fs } capabilities { fs } {\n\
                match fs.read_text(path) { Ok(_) => true, Err(_) => false }\n\
                }\n\
                fn main() -> Int { each(|n: Int| -> Int { n / 2 }, of_c(1)) }\n";
    assert_eq!(found(&format!("{text}{main}")), [of_c]);
}

/// A caller proves the clause, also through a trait, a `dyn` value and a recursive call.
#[test]
fn a_call_has_to_prove_the_clause_of_the_called_function() {
    let text = "import std.io;\n\
                trait Shape { fn part(self: Self, by: Int) -> Int requires by > 0; }\n\
                struct Bar { size: Int }\n\
                impl Shape[Bar] { fn part(self: Bar, by: Int) -> Int { self.size / by } }\n\
                #[no_panic]\n\
                fn half(s: dyn Shape) -> Int { s.part(2) }\n\
                #[no_panic]\n\
                fn part(s: dyn Shape, n: Int) -> Int { s.part(n) }\n\
                #[no_panic]\n\
                fn ends(n: Int) -> Int requires n >= 0 { if n == 0 { 0 } else { ends(n - 1) } }\n\
                #[no_panic]\n\
                fn goes_on(n: Int) -> Int requires n >= 0 { goes_on(n - 1) }\n\
                async fn later(n: Int) -> Int requires n > 0 { 100 / n }\n\
                #[no_panic]\n\
                async fn waits() -> Int { await later(3) }\n\
                async fn main() -> Int { half(Bar { size: 2 }) + part(Bar { size: 2 }, 1) + await waits() }\n";
    let clause = "can break a `requires` clause, and this stops the program";
    assert_eq!(
        found(text),
        [
            format!("E1390 8:40 the call `s.part(n)` {clause} | 7:1 this is the promise"),
            format!("E1390 12:45 the call `goes_on(n - 1)` {clause} | 11:1 this is the promise"),
            "E1390 15:27 this can run `later` | 13:40 the `requires` clause of an `async fn` is a \
             check when the call runs, and no call has a proof for it | 14:1 this is the promise"
                .to_string(),
        ]
    );
}

#[test]
fn an_async_fn_can_promise_not_to_panic() {
    let text = "import std.io;\n\
                async fn half(n: Int) -> Int { 100 / n }\n\
                #[no_panic]\n\
                async fn good(n: Int) -> Int { n / 2 }\n\
                #[no_panic]\n\
                async fn bad(n: Int) -> Int { await half(n) }\n\
                async fn main() -> Int { await good(1) + await bad(1) }\n";
    let found = found(text);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(
        found[0].ends_with(
            "2:32 `100 / n` can divide by 0, and this stops the program | 5:1 this is the promise"
        ),
        "{found:#?}"
    );
}

#[test]
fn each_instance_of_a_generic_function_promises_not_to_panic() {
    let text = r#"trait Size[T] { fn size(self: T) -> Int; }
struct Small { n: Int }
struct Large { n: Int }
impl Size[Small] { fn size(self: Small) -> Int { 1 } }
impl Size[Large] { fn size(self: Large) -> Int { 100 / self.n } }
#[no_panic]
fn size_of[T: Size](value: T) -> Int { value.size() }
#[no_panic]
fn nobody_calls[T](value: T) -> Int { 1 }
"#;
    let warning = "E1385 8:1 ";
    let small = found(&format!(
        "{text}fn main() -> Int {{ size_of(Small {{ n: 1 }}) }}"
    ));
    assert_eq!(small, [warning]);
    let found = check(&format!(
        "{text}fn main() -> Int {{ size_of(Small {{ n: 1 }}) + size_of(Large {{ n: 1 }}) }}"
    ));
    assert_eq!(
        found[0].message,
        "`size_of` is marked `#[no_panic]`, and it can panic when `T` is `Large`"
    );
    assert_eq!(
        found.iter().map(shown).collect::<Vec<_>>(),
        [
            "E1390 7:40 this can run `Large::size` | 5:50 `100 / self.n` can divide by 0, and \
             this stops the program | 6:1 this is the promise",
            warning
        ]
    );
}

#[test]
fn a_method_promises_not_to_panic_for_its_own_body() {
    let text = r#"import std.vec; trait Size[T] {
    #[no_panic]
    fn size(self: T) -> Int { let v = [1]; v[v.len()] }
}
trait Shape { fn area(self: Self) -> Int; }
struct A { n: Int }
struct B { n: Int }
impl Size[A] { }
impl Size[B] { fn size(self: B) -> Int { 1 / self.n } }
impl A {
    #[no_panic]
    fn part(self: A) -> Int { 1 / self.n }
}
impl Shape[A] { fn area(self: A) -> Int { 1 } }
impl Shape[B] { fn area(self: B) -> Int { 1 % self.n } }
#[no_panic]
fn area_of(shape: dyn Shape) -> Int { shape.area() }
fn main() -> Int { A { n: 1 }.size() + B { n: 1 }.size() + area_of(A { n: 1 }) + area_of(B { n: 1 }) }
"#;
    let found = found(text);
    let starts = found
        .iter()
        .map(|text| text.split(" | ").next().unwrap_or_default());
    assert_eq!(
        starts.collect::<Vec<_>>(),
        [
            "E1390 3:44 the index in `v[v.len()]` can be outside, and this stops the program",
            "E1390 12:31 `1 / self.n` can divide by 0, and this stops the program",
            "E1390 17:39 this can run `B::area`",
        ]
    );
}

/// The others are in `the_attribute_stands_once_before_a_body`. The table of the promises
/// makes no difference between them.
#[test]
fn the_tools_know_no_panic() {
    let old = Program::new(
        "/// Halves.\n#[no_panic]\n#[no_alloc]\npub fn half(a: Int) -> Int {\n    a / 2\n}\n",
    );
    let front = run_frontend(&old.file()).expect("check");
    assert_eq!(front.diagnostics, Vec::<Diagnostic>::new());
    let formatted = format_program(&front.ir);
    assert!(
        formatted.contains("#[no_panic]\n#[no_alloc]\npub fn half("),
        "{formatted}"
    );
    let new =
        Program::new("/// Halves.\n#[no_alloc]\npub fn half(a: Int) -> Int {\n    a / 2\n}\n");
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

    let twice = check("#[no_panic(1)]\nfn main() -> Int { 0 }\n");
    assert_eq!(twice[0].message, "`#[no_panic]` takes no arguments");
}
