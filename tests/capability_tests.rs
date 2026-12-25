//! The `capabilities` clause (ADR 0003): who needs it, that nothing goes around it, that
//! the fixes write it, and which functions of `std` have it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use aicore::ast;
use aicore::diag_fixes::apply_safe_fixes;
use aicore::diagnostics::Diagnostic;
use aicore::driver::{run_frontend, run_on_compiler_stack, FrontendOptions};
use aicore::parser;
use aicore::unused_analysis::analyze_unused_warnings;
use tempfile::{tempdir, TempDir};

const PRELUDE: &str = "import std.fs;
import std.io;
import std.net;
import std.time;
import std.concurrent;
import std.vec;
import std.traits;
effect db;
struct Lease { id: Int }
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
impl Drop[Lease] { fn drop(self: Lease) -> () effects { io } capabilities { io } { print_int(self.id) } }
trait Source { fn next(self: Self) -> Bool effects { fs }; }
trait Wide { fn all(self: Self) -> Bool effects { fs } capabilities { fs }; }
trait SourceOf[T] { fn take(self: T) -> Bool effects { fs }; }
trait WideOf[T] { fn whole(self: T) -> Bool effects { fs } capabilities { fs }; }
struct Named { path: String }
fn has(path: String) -> Bool effects { fs } capabilities { fs } { fs.exists(path) }
fn call(f: Fn() -> Bool effects { fs }) -> Bool effects { fs } { f() }
fn ask(f: Fn(String) -> Bool effects { fs }) -> Bool effects { fs } { f(\"a\") }
extern \"C\" fn c_open(path: Int) -> Int32 effects { fs };
fn main() -> Int { 0 }
";

fn write_program(source: &str) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    std::fs::write(&file, source).expect("write program");
    (dir, file)
}

fn errors_of(file: &Path) -> Vec<Diagnostic> {
    let file = file.to_path_buf();
    let front = run_on_compiler_stack("capabilities", move || run_frontend(&file));
    let front = front.expect("start the checker").expect("run the checker");
    let mut found = front.diagnostics;
    found.retain(Diagnostic::is_error);
    found
}

fn unused_capabilities(file: &Path) -> Vec<Diagnostic> {
    let file = file.to_path_buf();
    let found = run_on_compiler_stack("unused", move || {
        let source = std::fs::read_to_string(&file).expect("read the program");
        let front = run_frontend(&file).expect("run the checker");
        analyze_unused_warnings(&front, FrontendOptions::default(), &source)
    });
    let mut found = found.expect("start the checker");
    found.retain(|it| it.code == "E2030");
    found
}

fn errors(source: &str) -> Vec<Diagnostic> {
    let (_dir, file) = write_program(&format!("{PRELUDE}{source}\n"));
    errors_of(&file)
}

/// Each line is `codes: program`, where `ok` stands for no error.
fn assert_codes(programs: &str) {
    let mut wrong = Vec::new();
    for line in programs.lines().map(str::trim) {
        let (expected, program) = line.split_once(": ").expect("codes");
        let found = errors(program);
        let codes: BTreeSet<_> = found.iter().map(|it| it.code.as_str()).collect();
        let codes = codes.into_iter().collect::<Vec<_>>().join(" ");
        if codes != expected.replace("ok", "") {
            let messages: Vec<_> = found.iter().map(|it| &it.message).collect();
            wrong.push(format!("{line}\n  {codes} {messages:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_clause_is_about_functions_that_have_it() {
    assert_codes(
        "E2009: fn f(p: String) -> Bool effects { fs } { fs.exists(p) }
        ok: fn f(p: String) -> Bool effects { fs } capabilities { fs } { fs.exists(p) }
        E2009: fn f(p: String) -> Bool effects { fs } { has(p) }
        ok: fn f(h: FileHandle) -> Bool effects { fs } { fs.file_read_line(h).is_ok() }
        ok: fn f(s: TcpStream) -> Bool effects { net } { net.tcp_stream_shutdown(s).is_ok() }
        ok: fn f(s: TcpStream) -> Bool effects { net, time } { net.tcp_stream_recv_exact(s, 4, 10).is_ok() }
        E2009: fn f(a: String) -> Bool effects { net } { net.tcp_connect(a, 10).is_ok() }
        ok: fn f() -> Int effects { fs } { 1 }
        ok: fn f() -> Int effects { fs } capabilities { fs } { 1 }
        E2009: fn f() -> () effects { io } { print_int(1) }
        E2009: fn f() -> () effects { io } { println_str(\"a\") }
        E2009: fn f() -> Bool effects { io } { io.write_stream(Writer::WriteStdout, \"a\").is_ok() }
        ok: fn f() -> Int effects { panic } { panic(\"no\") }
        E2009: fn f() -> Bool effects { fs } { unsafe { c_open(1) == 0i32 } }
        ok: fn f() -> Int effects { db } { 1 }
        ok: fn g() -> Int effects { db } { 1 } fn f() -> Int effects { db } { g() }
        E2009: fn g() -> Int effects { db } capabilities { db } { 1 } fn f() -> Int effects { db } { g() }
        ok: fn g() -> Int effects { db } capabilities { db } { 1 } fn f() -> Int effects { db } capabilities { db } { g() }
        E2001 E2009: fn f(p: String) -> Bool { fs.exists(p) }",
    );
}

/// Each line but the last ones tries to use the whole file system without the clause at
/// the function `f`, or at the method.
#[test]
fn nothing_goes_around_the_clause() {
    assert_codes(
        "E2009: impl Named { fn f(self) -> Bool effects { fs } { fs.exists(self.path) } }
        E2009: impl Named { fn new() -> Bool effects { fs } { fs.exists(\"a\") } }
        E2009: impl Source[Named] { fn next(self: Named) -> Bool effects { fs } { fs.exists(self.path) } }
        E1108: impl Source[Named] { fn next(self: Named) -> Bool effects { fs } capabilities { fs } { fs.exists(self.path) } }
        E2009: trait Other { fn next(self: Self) -> Bool effects { fs } { fs.exists(\"a\") } }
        ok: trait Other { fn next(self: Self) -> Bool effects { fs } capabilities { fs } { fs.exists(\"a\") } } impl Other[Int] { }
        E2009: trait Other { fn next(self: Self) -> Bool effects { fs } capabilities { fs } { fs.exists(\"a\") } } impl Other[Int] { } fn f() -> Bool effects { fs } { 1.next() }
        ok: impl Wide[Named] { fn all(self: Named) -> Bool effects { fs } capabilities { fs } { fs.exists(self.path) } }
        E2009: impl Wide[Named] { fn all(self: Named) -> Bool effects { fs } { fs.exists(self.path) } }
        ok: impl Wide[Named] { fn all(self: Named) -> Bool { true } } fn f(n: Named) -> Bool { n.all() }
        E2009: fn f[W: WideOf](w: W) -> Bool effects { fs } { w.whole() }
        E2009: fn f(w: dyn Wide) -> Bool effects { fs } { w.all() }
        ok: fn f[S: SourceOf](s: S) -> Bool effects { fs } { s.take() }
        ok: fn f(s: dyn Source) -> Bool effects { fs } { s.next() }
        E2009: fn f(p: String) -> (Fn() -> Bool effects { fs }) { || fs.exists(p) }
        ok: fn f(p: String) -> (Fn() -> Bool effects { fs }) capabilities { fs } { || fs.exists(p) }
        E2009: fn f(p: String) -> Bool effects { fs } { call(|| fs.exists(p)) }
        ok: fn f(g: Fn() -> Bool effects { fs }) -> Bool effects { fs } { g() && call(g) }
        E2009: fn f() -> (Fn(String) -> Bool effects { fs }) { has }
        E2009: fn f() -> (Fn(String) -> Bool effects { fs }) { fs.exists }
        E2009: fn f() -> Bool effects { fs } { ask(has) }
        E2009: struct Hook { run: Fn(String) -> Bool effects { fs } } fn f() -> Hook { Hook { run: has } }
        ok: struct Hook { run: Fn(String) -> Bool effects { fs } } fn f(h: Hook) -> Bool effects { fs } { (h.run)(\"a\") }
        E2009: async fn g() -> Bool effects { fs } { fs.exists(\"a\") }
        E2009: fn f[effect E](g: Fn() -> Bool effects { E }) -> Bool effects { E, fs } { g() && fs.exists(\"a\") }
        E1108: impl Display[Named] { fn display(self: Named) -> String capabilities { fs } { self.path } }",
    );
}

#[test]
fn the_end_of_a_value_is_a_use_of_its_drop() {
    assert_codes(
        "E2009: fn f() -> Int effects { io } { let l = Lease { id: 1 }; l.id }
        ok: fn f() -> Int effects { io } capabilities { io } { let l = Lease { id: 1 }; l.id }
        ok: fn f(l: Lease) -> Int { l.id }
        ok: fn f(l: Lease) -> Lease { l }
        E2009: fn f(l: Lease) -> Lease effects { io } { let mut m = Lease { id: 2 }; m = l; m }
        E2009: fn keep[T](x: T) -> Int { let all = [x]; all.len() } fn f(l: Lease) -> Int effects { io } { keep(l) }
        E2009: fn f(l: Lease) -> (Fn() -> Int effects { io }) { || l.id }
        E2009: fn id(l: Lease) -> Int { l.id } fn f() -> (Fn(Lease) -> Int effects { io }) { id }
        ok: fn id(l: Lease) -> Int { l.id } fn f() -> (Fn(Lease) -> Int effects { io }) capabilities { io } { id }
        E2009: struct Quiet { l: Lease } impl Drop[Quiet] { fn drop(self: Quiet) -> () effects { io } { print_int(1) } }",
    );
}

#[test]
fn the_message_shows_the_way_and_the_help_names_a_value() {
    let source = "fn middle(p: String) -> Bool effects { fs } { has(p) }
fn top(p: String) -> Bool effects { fs } { middle(p) }";
    let found = errors(source);
    let texts: Vec<_> = found
        .iter()
        .map(|it| (it.message.as_str(), it.help.join("; ")))
        .collect();
    let value = "or take a value that is open already, such as a `FileHandle` or a `Dir`: its functions need no capability";
    let expected = [
        (
            "function 'middle' requires capability 'fs' via call path middle -> has",
            format!("declare `capabilities {{ fs }}` on 'middle'; {value}"),
        ),
        (
            "function 'top' requires capability 'fs' via call path top -> middle -> has",
            format!("declare `capabilities {{ fs }}` on 'top'; {value}"),
        ),
    ];
    assert_eq!(texts, expected);
    let help = |source: &str, text: &str| {
        let found = errors(source);
        let all: Vec<_> = found.iter().flat_map(|it| &it.help).collect();
        assert!(all.iter().any(|it| it.contains(text)), "{source}: {all:?}");
    };
    help(
        "fn f(p: String) -> (Fn() -> Bool effects { fs }) { || has(p) }",
        "who writes the closure needs the capability, and who calls it does not",
    );
    help(
        "fn f() -> (Fn(String) -> Bool effects { fs }) { has }",
        "'has' is a value here: who makes the value needs the capability, and who calls it does not",
    );
    help(
        "fn f() -> Int effects { io } { let l = Lease { id: 1 }; l.id }",
        "'l' goes away, and the `drop` method of 'Lease' has the capability",
    );
    help(
        "impl Source[Named] { fn next(self: Named) -> Bool effects { fs } { has(self.path) } }",
        "declare `capabilities { fs }` on 'Named::next' and on 'Source::next'",
    );
    help(
        "impl Display[Named] { fn display(self: Named) -> String capabilities { fs } { self.path } }",
        "the trait is one of `std`, so do without `capabilities { fs }` here",
    );
}

/// The program after the fixes, which are applied until nothing changes.
fn fixed(source: &str) -> String {
    let (_dir, file) = write_program(source);
    for _ in 0..4 {
        let mut diagnostics = errors_of(&file);
        diagnostics.extend(unused_capabilities(&file));
        let result = apply_safe_fixes(&diagnostics, false).expect("apply the fixes");
        assert!(result.conflicts.is_empty(), "{:#?}", result.conflicts);
        if result.applied_edits.is_empty() {
            break;
        }
    }
    let left = errors_of(&file);
    assert!(left.is_empty(), "{left:#?}");
    let unused = unused_capabilities(&file);
    assert!(unused.is_empty(), "{unused:#?}");
    std::fs::read_to_string(&file).expect("read the program")
}

#[test]
fn the_fixes_write_the_clause_and_no_more() {
    let source = "import std.fs;
import std.io;

trait Source {
    fn next(self: Self) -> Bool effects { fs };
}

struct Named { path: String }

impl Source[Named] {
    fn next(self: Named) -> Bool effects { fs } {
        fs.exists(self.path)
    }
}

impl Source[Int] {
    fn next(self: Int) -> Bool effects { fs } capabilities { fs } {
        fs.exists(\"a\")
    }
}

fn read(p: String) -> Bool effects { fs } {
    fs.exists(p)
}

fn look(s: dyn Source, p: String) -> Bool effects { fs, io } capabilities { io } {
    print_int(1);
    s.next() || read(p)
}

fn line(file: FileHandle) -> Bool effects { fs } capabilities { fs } {
    fs.file_read_line(file).is_ok()
}

fn more(file: FileHandle) -> Bool effects { fs, io } capabilities { fs, io } {
    print_int(1);
    line(file)
}

fn main() -> Int { 0 }
";
    let expected = source
        .replace(
            "(self: Self) -> Bool effects { fs };",
            "(self: Self) -> Bool effects { fs } capabilities { fs };",
        )
        .replace(
            "(self: Named) -> Bool effects { fs } {",
            "(self: Named) -> Bool effects { fs } capabilities { fs } {",
        )
        .replace(
            "fn read(p: String) -> Bool effects { fs } {",
            "fn read(p: String) -> Bool effects { fs } capabilities { fs } {",
        )
        .replace(
            "effects { fs, io } capabilities { io } {",
            "effects { fs, io } capabilities { fs, io } {",
        )
        .replace(
            "line(file: FileHandle) -> Bool effects { fs } capabilities { fs } {",
            "line(file: FileHandle) -> Bool effects { fs } {",
        )
        .replace(
            "more(file: FileHandle) -> Bool effects { fs, io } capabilities { fs, io } {",
            "more(file: FileHandle) -> Bool effects { fs, io } capabilities { io } {",
        );
    assert_eq!(fixed(source), expected);
}

#[test]
fn a_clause_that_is_too_large_is_a_warning() {
    let check = |code: &str, expected: &[&str]| {
        let (_dir, file) = write_program(&format!("{PRELUDE}{code}\n"));
        let found = errors_of(&file);
        assert!(found.is_empty(), "{code}: {found:#?}");
        let found = unused_capabilities(&file);
        let found: Vec<_> = found.iter().map(|it| it.message.as_str()).collect();
        assert_eq!(found, expected, "{code}");
    };
    check(
        "fn f(h: FileHandle) -> Bool effects { fs } capabilities { fs } { fs.file_read_line(h).is_ok() }",
        &["function 'f' does not need the capability 'fs'"],
    );
    check(
        "impl Named { fn f(self) -> Int effects { fs, io } capabilities { fs, io } { 1 } }",
        &["function 'Named::f' does not need the capabilities 'fs', 'io'"],
    );
    // The author of a trait or of a declared effect decides.
    check(
        "fn f() -> Int effects { db } capabilities { db } { 1 }",
        &[],
    );
    check(
        "trait T { fn f(self: Self) -> Int effects { fs } capabilities { fs }; }",
        &[],
    );
    check(
        "fn f() -> Int effects { io } capabilities { io } { let l = Lease { id: 1 }; l.id }",
        &[],
    );
    check(
        "fn f(p: String) -> (Fn() -> Bool effects { fs }) capabilities { fs } { || has(p) }",
        &[],
    );
}

/// The functions of a module in `std` with effects.
fn functions_of(module: &Path) -> Vec<ast::Function> {
    let source = std::fs::read_to_string(module).expect("read std");
    let (program, _) = parser::parse(&source, &module.to_string_lossy());
    let items = program.expect("a module without syntax errors").items;
    let functions = items.into_iter().filter_map(|item| match item {
        ast::Item::Function(func) if !func.is_intrinsic => Some(func),
        _ => None,
    });
    functions
        .filter(|func| !effects_of(func).is_empty())
        .collect()
}

/// The effects without `panic`, `diverge` and variables.
fn effects_of(func: &ast::Function) -> Vec<&str> {
    let variables: Vec<_> = func.effect_variables.iter().map(|it| &it.name).collect();
    let effects = func.effects.iter().filter(|it| !variables.contains(it));
    let effects = effects.map(String::as_str);
    let effects = effects.filter(|it| !["panic", "diverge"].contains(it));
    effects.collect()
}

fn modules_of_std() -> BTreeMap<String, PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
    let files = std::fs::read_dir(root).expect("std");
    let files = files.map(|entry| entry.expect("entry").path());
    let named = files.map(|path| {
        let name = path.file_stem().expect("a name").to_string_lossy();
        (name.into_owned(), path.clone())
    });
    named.collect()
}

/// The checker cannot see what an intrinsic does, so in `std` the author writes the
/// clause. The file has the decision for each function: `-` when it works on a value that
/// the caller has, or reads the clock only for its own deadline. `AIC_BLESS=1` rewrites it.
#[test]
fn the_functions_of_std_have_the_clauses_of_the_list() {
    let mut found = String::new();
    for (module, path) in modules_of_std() {
        let mut clauses: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for func in functions_of(&path) {
            let clause = match func.capabilities.is_empty() {
                true => "-".to_string(),
                false => func.capabilities.join(", "),
            };
            clauses.entry(clause).or_default().insert(func.name);
        }
        for (clause, names) in clauses {
            found.push_str(&format!("std.{module} [{clause}]\n"));
            for name in names {
                found.push_str(&format!("  {name}\n"));
            }
        }
    }
    let list = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/std_capabilities.txt");
    if std::env::var_os("AIC_BLESS").is_some() {
        std::fs::write(&list, &found).expect("write the list");
    }
    let expected = std::fs::read_to_string(&list).expect("read the list");
    let lines = |text: &str| text.lines().map(str::to_string).collect::<BTreeSet<_>>();
    let new: Vec<_> = lines(&found)
        .difference(&lines(&expected))
        .cloned()
        .collect();
    assert_eq!(
        found, expected,
        "new lines: {new:?}. Decide who needs the clause, see docs/adr/0003-capabilities.md"
    );
}

/// A path, an address or a command can be any one, so it is no proof of a right.
#[test]
fn a_function_of_std_with_a_path_an_address_or_a_command_has_the_clause() {
    let names = [
        "path",
        "from_path",
        "to_path",
        "link_path",
        "target_path",
        "prefix",
        "addr",
        "host",
        "command",
        "left",
        "right",
        "stages",
        "key",
    ];
    let mut count = 0;
    for (module, path) in modules_of_std() {
        for func in functions_of(&path) {
            let effects = effects_of(&func);
            let of_system = ["env", "fs", "net", "proc"];
            let has_name = func
                .params
                .iter()
                .any(|it| names.contains(&it.name.as_str()));
            if !has_name || !effects.iter().any(|it| of_system.contains(it)) {
                continue;
            }
            count += 1;
            for effect in effects.iter().filter(|it| of_system.contains(it)) {
                let has_it = func.capabilities.iter().any(|it| it == effect);
                assert!(has_it, "{module}.{} needs `{effect}`", func.name);
            }
        }
    }
    assert!(count > 60, "{count}");
}

#[test]
fn the_helpers_of_std_without_a_clause_are_internal() {
    assert_codes(
        "E2102: fn f() -> Int effects { time } { time.own_deadline(0) }
        E2102: fn f() -> Int effects { time } { own_deadline(0) }
        E2102: fn f() -> () effects { concurrency } { concurrent.own_delay(1) }
        E2102: fn f() -> Int effects { time } { time.aic_time_monotonic_ms_intrinsic() }",
    );
}
