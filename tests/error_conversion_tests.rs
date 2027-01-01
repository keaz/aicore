//! The early exit of `?`: `impl IntoError[E, Target]` of `std.traits` converts the
//! error, and `ensures` is checked for what the function returns.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use liyana::diagnostics::Diagnostic;
use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

/// A project with the modules `files`, such as `("app.load", source)`. The entry is
/// the module `main`. The `module` lines are added.
fn project(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"errors\"\nmain = \"src/main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), manifest).expect("write liyana.toml");
    let source_dir = dir.path().join("src");
    for (module, source) in files {
        let file = source_dir.join(format!("{}.liy", module.replace('.', "/")));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
        let name = match *module {
            "main" => "errors.main",
            module => module,
        };
        std::fs::write(file, format!("module {name};\n{source}")).expect("write source");
    }
    let entry = source_dir.join("main.liy");
    (dir, entry)
}

fn aic(args: &[&str], path: &Path) -> Output {
    Command::new(support::liyana())
        .args(args)
        .arg(path)
        .env("LIYANA_LEAK_TRACE", "1")
        .output()
        .expect("run aic")
}

fn assert_lines_of(files: &[(&str, &str)], expected: &[&str]) {
    let (_dir, entry) = project(files);
    let output = aic(&["run", "--check-leaks"], &entry);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

fn assert_lines(source: &str, expected: &[&str]) {
    assert_lines_of(&[("main", source)], expected);
}

fn diagnostics(source: &str) -> Vec<Diagnostic> {
    let (_dir, entry) = project(&[("main", source)]);
    let front = run_on_compiler_stack("errors", move || run_frontend(&entry));
    let front = front.expect("start the checker").expect("run the checker");
    let found = front.diagnostics;
    for diagnostic in &found {
        let text = format!("{diagnostic:?}");
        assert!(!text.contains("$try"), "a name that nobody wrote: {text}");
    }
    found
}

/// Checks that `source` has exactly these errors, in the order of the source: the
/// code, the text at the first span, and parts of the message and the help.
fn assert_errors(source: &str, expected: &[(&str, &str, &[&str])]) {
    let text = format!("module errors.main;\n{source}");
    let mut found = diagnostics(source);
    found.sort_by_key(|diagnostic| diagnostic.spans.first().map(|span| span.start));
    let matches = found.len() == expected.len()
        && (found.iter().zip(expected)).all(|(diagnostic, (code, at, parts))| {
            let span = diagnostic.spans.first().expect("a span");
            let said = format!("{}\n{}", diagnostic.message, diagnostic.help.join("\n"));
            diagnostic.code == *code
                && text[span.start..span.end].starts_with(at)
                && parts.iter().all(|part| said.contains(part))
        });
    assert!(matches, "found={found:#?}\nexpected={expected:#?}");
}

#[test]
fn an_error_converts_to_the_error_type_of_the_function() {
    assert_lines(
        r##"
import std.io;
import std.traits;
enum ParseError { Empty, TooLong(Int) }
struct NetError { code: Int, text: String }
enum AppError { Input(ParseError), Net(String), Other }
impl IntoError[ParseError, AppError] { fn into_error(self: ParseError) -> AppError { Input(self) } }
impl IntoError[NetError, AppError] {
    fn into_error(self: NetError) -> AppError { Net(f"{self.code}: {self.text}") }
}
// The same error can have a second target, and a type of the language can be a source.
impl IntoError[ParseError, String] {
    fn into_error(self: ParseError) -> String { match self { Empty => "empty", TooLong(n) => f"{n} is long" } }
}
impl IntoError[String, AppError] { fn into_error(self: String) -> AppError { Net(self) } }

fn parse(n: Int) -> Result[Int, ParseError] {
    if n < 0 { Err(Empty) } else { if n > 9 { Err(TooLong(n)) } else { Ok(n) } }
}
fn fetch(n: Int) -> Result[Int, NetError] {
    if n == 5 { Err(NetError { code: 7, text: "down" }) } else { Ok(n * 2) }
}
fn positive(n: Int) -> Result[(), ParseError] { if n > 0 { Ok(()) } else { Err(Empty) } }

fn load(n: Int) -> Result[Int, AppError] { let a = parse(n)?; let b = fetch(a)?; Ok(a + b) }
fn nested(n: Int) -> Result[Int, AppError] { Ok(fetch(parse(n)?)? + fetch(parse(n)?)?) }
fn statement(n: Int) -> Result[Int, AppError] { positive(n)?; Ok(n) }
fn named(text: String) -> Result[Int, AppError] { let r: Result[Int, String] = Err(text); Ok(r?) }
fn text(n: Int) -> Result[Int, String] { Ok(parse(n)? + 1) }

fn show(r: Result[Int, AppError]) -> String {
    match r {
        Ok(v) => f"ok {v}",
        Err(Input(Empty)) => "empty",
        Err(Input(TooLong(n))) => f"long {n}",
        Err(Net(t)) => f"net {t}",
        Err(Other) => "other",
    }
}
fn main() -> Int effects { io } capabilities { io } {
    let name = "name";
    println_str(f"{show(load(3))}, {show(load(-3))}, {show(load(12))}, {show(load(5))}");
    println_str(f"{show(nested(4))}, {show(nested(5))}, {show(nested(-1))}");
    println_str(f"{show(statement(0))}, {show(statement(2))}, {show(named(name))}");
    println_str(match text(11) { Ok(v) => f"ok {v}", Err(e) => e });
    0
}
"##,
        &[
            "ok 9, empty, long 12, net 7: down",
            "ok 16, net 7: down, empty",
            "empty, ok 2, net name",
            "11 is long",
        ],
    );
}

#[test]
fn the_impl_for_the_two_types_converts() {
    // `low.into_error()` runs the inherent method, and `?` does not.
    assert_lines(
        r##"
import std.io;
import std.traits;
struct Low { n: Int }
enum High { From(Int), Else }
enum Mid { Of(Int) }
impl Low { fn into_error(self: Low) -> Int { 999 } }
impl IntoError[Low, High] { fn into_error(self: Low) -> High { From(self.n) } }
impl IntoError[Low, Mid] { fn into_error(self: Low) -> Mid { Of(self.n + 1) } }
fn low(n: Int) -> Result[Int, Low] { Err(Low { n: n }) }
fn high(n: Int) -> Result[Int, High] { Ok(low(n)?) }
fn mid(n: Int) -> Result[Int, Mid] { Ok(low(n)?) }

// Another trait of the bound has a method with the same name.
trait Other[E] { fn into_error(self: E) -> Int; }
impl Other[Low] { fn into_error(self: Low) -> Int { 7 } }
trait IntoHigh[E]: IntoError[E, High] + IntoError[E, Mid] + Other[E] { }
impl IntoHigh[Low] { }
fn bound[E: IntoHigh](r: Result[Int, E]) -> Result[Int, High] { Ok(r?) }

// Every type with `Display` has a conversion.
enum App { Text(String) }
impl[E: Display] IntoError[E, App] { fn into_error(self: E) -> App { Text(self.display()) } }
fn app(r: Result[Int, Bool]) -> Result[Int, App] { Ok(r?) }
fn generic[E: Display](r: Result[Int, E]) -> Result[Int, App] { Ok(r?) }

// A generic error.
struct At[E] { error: E, line: Int }
impl[E] IntoError[E, At[E]] { fn into_error(self: E) -> At[E] { At { error: self, line: 3 } } }
fn at(r: Result[Int, String]) -> Result[Int, At[String]] { Ok(r?) }

fn main() -> Int effects { io } capabilities { io } {
    match high(4) { Err(From(n)) => println_int(n), _ => println_int(-1) };
    match mid(4) { Err(Of(n)) => println_int(n), _ => println_int(-1) };
    println_int(Low { n: 1 }.into_error());
    match bound(low(6)) { Err(From(n)) => println_int(n), _ => println_int(-1) };
    match app(Err(true)) { Err(Text(t)) => println_str(t), _ => println_int(-1) };
    match generic(Err(2.5)) { Err(Text(t)) => println_str(t), _ => println_int(-1) };
    match at(Err("x")) { Err(e) => println_str(f"{e.error} in line {e.line}"), _ => println_int(-1) };
    0
}
"##,
        &["4", "5", "999", "6", "true", "2.5", "x in line 3"],
    );
}

#[test]
fn a_conversion_works_across_modules_without_an_import() {
    let load = "pub struct LoadError { pub line: Int }\n\
        pub fn read(n: Int) -> Result[Int, LoadError] { if n < 0 { Err(LoadError { line: n }) } else { Ok(n) } }\n";
    let errors = "import std.traits;\nimport app.load;\n\
        pub struct AppError { pub why: String }\n\
        impl IntoError[LoadError, AppError] {\n\
            fn into_error(self: LoadError) -> AppError { AppError { why: f\"line {self.line}\" } }\n\
        }\n";
    let main = "import std.io;\nimport app.load;\nimport app.errors;\n\
        fn first(n: Int) -> Result[Int, AppError] { Ok(load.read(n)? + 1) }\n\
        fn show(r: Result[Int, AppError]) -> String { match r { Ok(v) => f\"{v}\", Err(e) => e.why } }\n\
        fn main() -> Int effects { io } capabilities { io } {\n\
            println_str(show(first(-4)));\n    println_str(show(first(4)));\n    0\n}\n";
    let files = [("app.load", load), ("app.errors", errors), ("main", main)];
    assert_lines_of(&files, &["line -4", "5"]);

    // The tools name the method that `?` runs.
    let (dir, entry) = project(&files);
    let method = Path::new("into_error");
    let output = Command::new(support::liyana())
        .arg("impact")
        .args([method, &entry])
        .output()
        .expect("run liyana impact");
    let impact: serde_json::Value = serde_json::from_slice(&output.stdout).expect("impact");
    assert_eq!(impact["function"], "app.errors.LoadError::into_error");
    assert_eq!(impact["direct_callers"][0], "errors.main.first");
    assert_eq!(impact["transitive_callers"][0], "errors.main.main");

    let options = [
        "context",
        "--json",
        "--for",
        "function",
        "first",
        "--project",
    ];
    let output = aic(&options, dir.path());
    let context: serde_json::Value = serde_json::from_slice(&output.stdout).expect("context");
    let uses = context["dependencies"].as_array().expect("dependencies");
    let names = |name: &str| uses.iter().any(|used| used["name"] == name);
    assert!(names("into_error") && names("read"), "{context:#}");

    let source = std::fs::read_to_string(&entry).expect("source");
    assert!(aic(&["fmt"], &entry).status.success());
    let formatted = std::fs::read_to_string(&entry).expect("formatted source");
    assert!(source.contains("read(n)?") && formatted.contains("read(n)?"));
    assert!(!formatted.contains("into_error"), "{formatted}");
}

/// The error of a `?` that converts leaves the function like the error of an
/// explicit `return`.
#[test]
fn an_early_exit_runs_drops_and_checks_ensures() {
    let program = |bad: &str| {
        format!(
            r##"
import std.io;
import std.traits;
trait Drop[T] {{ fn drop(self: T) -> () effects {{ io }} capabilities {{ io }}; }}
struct Handle {{ id: Int }}
impl Drop[Handle] {{
    fn drop(self: Handle) -> () effects {{ io }} capabilities {{ io }} {{ println_str(f"drop {{self.id}}") }}
}}
struct Lost {{ handle: Handle, why: String }}
struct Gone {{ handle: Handle }}
enum Up {{ Wrapped(Lost), Named(String) }}
impl IntoError[Lost, Up] {{ fn into_error(self: Lost) -> Up {{ Wrapped(self) }} }}
impl IntoError[Gone, Up] {{ fn into_error(self: Gone) -> Up {{ Named(f"gone {{self.handle.id}}") }} }}
fn lose(id: Int) -> Result[Handle, Lost] {{
    if id > 9 {{ Err(Lost {{ handle: Handle {{ id: id }}, why: "big" }}) }} else {{ Ok(Handle {{ id: id }}) }}
}}
fn go(id: Int) -> Result[Handle, Gone] {{
    if id > 9 {{ Err(Gone {{ handle: Handle {{ id: id }} }}) }} else {{ Ok(Handle {{ id: id }}) }}
}}
fn code(r: Ref[Result[Int, Up]]) -> Int {{
    match *r {{ Ok(n) => n, Err(Wrapped(lost)) => lost.handle.id, Err(Named(_)) => 0 }}
}}
fn both(a: Int, b: Int) -> Result[Int, Up] effects {{ io }} capabilities {{ io }} ensures code(&result) < 50 {{
    let first = lose(a)?;
    let second = go(b)?;
    println_str(f"have {{first.id}} and {{second.id}}");
    Ok(first.id + second.id)
}}
async fn later(a: Int) -> Result[Int, Up] effects {{ io }} capabilities {{ io }} ensures code(&result) < 50 {{
    let first = lose(a)?;
    Ok(first.id)
}}
fn show(r: Result[Int, Up]) -> () effects {{ io }} capabilities {{ io }} {{
    match r {{
        Ok(n) => println_str(f"ok {{n}}"),
        Err(Wrapped(lost)) => println_str(f"{{lost.why}} {{lost.handle.id}}"),
        Err(Named(name)) => println_str(name),
    }}
}}
async fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let inside = |id: Int| -> Result[Int, Up] {{ let handle = lose(id)?; Ok(handle.id) }};
    {bad}
    0
}}
"##
        )
    };
    let good = "show(both(1, 2)); show(both(11, 2)); show(both(3, 12)); show(await later(14)); show(inside(15)); show(inside(6));";
    assert_lines(
        &program(good),
        &[
            "have 1 and 2",
            "drop 2",
            "drop 1",
            "ok 3",
            "big 11",
            "drop 11",
            "drop 12",
            "drop 3",
            "gone 12",
            "big 14",
            "drop 14",
            "big 15",
            "drop 15",
            "drop 6",
            "ok 6",
        ],
    );
    for (bad, owner) in [
        ("show(both(60, 2));", "both"),
        ("show(await later(60));", "later"),
    ] {
        let (_dir, entry) = project(&[("main", &program(bad))]);
        let output = aic(&["run"], &entry);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let expected = format!("contract_violation{{kind:ensures,owner:{owner}}}");
        assert!(!output.status.success(), "stderr={stderr}");
        assert!(stderr.contains(&expected), "stderr={stderr}");
    }
}

/// A `?` whose types are not all known yet means the same with and without a
/// conversion, and an open error type becomes the one of the function.
#[test]
fn open_types_are_found_as_without_a_conversion() {
    let source = |error: &str| {
        format!(
            r##"
import std.io;
import std.traits;
import std.vec;
struct Low {{ n: Int }}
enum High {{ From(Int) }}
impl IntoError[Low, High] {{ fn into_error(self: Low) -> High {{ From(self.n) }} }}
fn wrap[T](x: Vec[T]) -> Result[Vec[T], Low] {{ Ok(x) }}
fn none[T](n: Int) -> Result[Option[T], Low] {{ if n > 0 {{ Ok(None) }} else {{ Err(Low {{ n: n }}) }} }}
fn grown() -> Result[Int, {error}] {{ let mut v = wrap(vec.new_vec())?; v = vec.push(v, 7); Ok(v[0]) }}
fn typed() -> Result[Int, {error}] {{ let v: Vec[String] = wrap(vec.new_vec())?; Ok(vec.vec_len(v)) }}
fn used() -> Result[Int, {error}] {{ let v = wrap(vec.new_vec())?; let w: Vec[String] = v; Ok(vec.vec_len(w)) }}
fn argument() -> Result[Int, {error}] {{ Ok(vec.vec_len(vec.push(wrap(vec.new_vec())?, "abc"))) }}
fn failed() -> Result[Int, {error}] {{ let o: Option[String] = none(0)?; Ok(1) }}
fn only_error() -> Result[Int, {error}] {{ Err(Low {{ n: 3 }})?; Ok(1) }}
fn open_error() -> Result[Int, {error}] {{ Ok(Ok(4)? + 1) }}
fn code(r: Result[Int, {error}]) -> Int {{ match r {{ Ok(n) => n, Err(_) => -1 }} }}
fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    println_str(f"{{code(grown())}} {{code(typed())}} {{code(used())}} {{code(argument())}}");
    println_str(f"{{code(failed())}} {{code(only_error())}} {{code(open_error())}}");
    0
}}
"##
        )
    };
    for error in ["Low", "High"] {
        assert_lines(&source(error), &["7 0 0 1", "-1 -1 5"]);
    }
}

#[test]
fn an_error_without_a_conversion_is_reported() {
    let types =
        "import std.traits;\nimport std.vec;\nstruct Low { n: Int }\nenum High { Else }\nenum Top { Of(High) }\n";
    let cases: [(&str, &str, &[&str]); 9] = [
        (
            "fn f(r: Result[Int, Low]) -> Result[Int, High] { Ok(r?) }",
            "r?",
            &[
                "`?` error type mismatch: expression has 'Low', function expects 'High'",
                "add `impl IntoError[Low, High] { fn into_error(self: Low) -> High { .. } }`",
                "`std.traits`",
                "`map_err`",
            ],
        ),
        (
            "impl IntoError[High, Low] { fn into_error(self: High) -> Low { Low { n: 1 } } }\n\
             fn f(r: Result[Int, Low]) -> Result[Int, High] { Ok(r?) }",
            "r?",
            &["`impl IntoError[High, Low]` converts the other way; add `impl IntoError[Low, High]"],
        ),
        // One step only.
        (
            "impl IntoError[Low, High] { fn into_error(self: Low) -> High { Else } }\n\
             impl IntoError[High, Top] { fn into_error(self: High) -> Top { Of(self) } }\n\
             fn f(r: Result[Int, Low]) -> Result[Int, Top] { Ok(r?) }",
            "r?",
            &["add `impl IntoError[Low, Top]"],
        ),
        (
            "fn f(r: Result[Int, Int]) -> Result[Int, String] { Ok(r?) }",
            "r?",
            &["nothing converts 'Int' to 'String' by itself; convert the error with `map_err`"],
        ),
        (
            "fn f(r: Result[Int, Int32]) -> Result[Int, Int] { Ok(r?) }",
            "r?",
            &["does not widen it", "`.map_err(|e: Int32| -> Int { e as Int })?`"],
        ),
        (
            "fn f[E](r: Result[Int, E]) -> Result[Int, High] { Ok(r?) }",
            "r?",
            &["`trait Converts[E]: IntoError[E, High];` and `E: Converts`"],
        ),
        (
            "fn f[E](r: Result[Int, Vec[E]]) -> Result[Int, High] { Ok(r?) }",
            "r?",
            &["add `impl[E] IntoError[Vec[E], High]"],
        ),
        (
            "fn f[E](r: Result[Int, Low]) -> Result[Int, E] { Ok(r?) }",
            "r?",
            &["no `impl` converts to every type 'E'; take a function `Fn(Low) -> E`"],
        ),
        // The program has a trait of its own with this name.
        (
            "trait Mine[E, T] { fn into_error(self: E) -> T; }\n\
             impl Mine[Low, High] { fn into_error(self: Low) -> High { Else } }\n\
             fn f(r: Result[Int, Low]) -> Result[Int, High] { Ok(r?) }",
            "r?",
            &["add `impl IntoError[Low, High]"],
        ),
    ];
    for (source, at, parts) in cases {
        let source = format!("{types}{source}\nfn main() -> Int {{ 0 }}\n");
        assert_errors(&source, &[("E1262", at, parts)]);
    }
    let own = "trait IntoError[E, T] { fn into_error(self: E) -> T; }\nstruct Low { n: Int }\n\
        impl IntoError[Low, Int] { fn into_error(self: Low) -> Int { self.n } }\n\
        impl IntoError[Int, String] { fn into_error(self: Int) -> String { \"x\" } }\n\
        fn f(r: Result[Int, Low]) -> Result[Int, Int] { Ok(r?) }\nfn main() -> Int { 0 }\n";
    assert_errors(own, &[("E1262", "r?", &["'Low'", "'Int'"])]);
}

#[test]
fn one_type_of_a_conversion_belongs_to_the_program() {
    let source = r##"
import std.traits;
import std.vec;
import std.io;
struct Low { n: Int }
type Alias = Low;
impl IntoError[Int, String] { fn into_error(self: Int) -> String { "x" } }
impl IntoError[Vec[Low], String] { fn into_error(self: Vec[Low]) -> String { "x" } }
impl IntoError[Bool, Option[Low]] { fn into_error(self: Bool) -> Option[Low] { None } }
impl[E: Display] IntoError[E, Float64] { fn into_error(self: E) -> Float64 { 0.0 } }
impl IntoError[Ordering, IoError] { fn into_error(self: Ordering) -> IoError { EndOfInput } }
impl IntoError[Alias, Bool] { fn into_error(self: Low) -> Bool { true } }
impl IntoError[Int, Low] { fn into_error(self: Int) -> Low { Low { n: self } } }
impl IntoError[Low, Low] { fn into_error(self: Low) -> Low { self } }
fn main() -> Int { 0 }
"##;
    let part = |from: &str, to: &str| {
        format!("`IntoError` cannot be implemented from '{from}' to '{to}': neither is a struct or enum of the program")
    };
    let expected = [
        ("impl IntoError[Int, S", part("Int", "String")),
        ("impl IntoError[Vec", part("Vec[Low]", "String")),
        ("impl IntoError[Bool", part("Bool", "Option[Low]")),
        ("impl[E: Display]", part("E", "Float64")),
        ("impl IntoError[Ord", part("Ordering", "IoError")),
    ];
    let parts: Vec<_> = expected.iter().map(|(_, part)| [part.as_str()]).collect();
    let expected: Vec<_> = (expected.iter().zip(&parts))
        .map(|((at, _), parts)| ("E1365", *at, &parts[..]))
        .collect();
    assert_errors(source, &expected);
}

#[test]
fn a_total_function_needs_a_total_conversion() {
    let source = r##"
import std.traits;
struct Low { n: Int }
enum High { From(Int) }
impl IntoError[Low, High] { fn into_error(self: Low) -> High { From(self.n) } }
impl IntoError[Low, Int] { total fn into_error(self: Low) -> Int { self.n } }
total fn partial(r: Result[Int, Low]) -> Result[Int, High] { Ok(r?) }
total fn whole(a: Result[Int, Low]) -> Result[Int, Int] { Ok(a?) }
trait IntoHigh[E]: IntoError[E, High] { }
total fn bound[E: IntoHigh](b: Result[Int, E]) -> Result[Int, High] { Ok(b?) }
fn main() -> Int { 0 }
"##;
    let said: &[&str] = &["calls 'into_error', which is not `total`"];
    assert_errors(source, &[("E2013", "r?", said), ("E2013", "b?", said)]);
}

#[test]
fn a_message_about_the_error_names_what_the_program_wrote() {
    let source = r##"
import std.traits;
trait Drop[T] { fn drop(self: T) -> (); }
struct Own { id: Int }
impl Drop[Own] { fn drop(self: Own) -> () { () } }
struct Bad { own: Own }
enum Up { Wrap(Bad) }
impl IntoError[Bad, Up] { fn into_error(self: Bad) -> Up { Wrap(self) } }
struct Hold { r: Result[Own, Bad] }
impl Drop[Hold] { fn drop(self: Hold) -> () { () } }
fn field(h: Hold) -> Result[Int, Up] { let v = h.r?; Ok(v.id) }
fn twice(r: Result[Own, Bad]) -> Result[Int, Up] { let v = r?; let w = r?; Ok(v.id + w.id) }
fn main() -> Int { 0 }
"##;
    assert_errors(
        source,
        &[
            ("E1327", "h.r?", &["cannot move 'h.r' out of 'h'"]),
            ("E1277", "r", &["use of moved value 'r'"]),
        ],
    );
    let effects = "import std.io;\nimport std.traits;\nstruct Low { n: Int }\nenum High { Else }\n\
        impl IntoError[Low, High] {\n    fn into_error(self: Low) -> High effects { io } capabilities { io } { print_int(1); Else }\n}\n\
        fn main() -> Int { 0 }\n";
    assert_errors(
        effects,
        &[(
            "E1108",
            "fn into_error",
            &["the trait does not declare: io"],
        )],
    );
}

/// Before, only the end of the body and each `return` checked `ensures`.
#[test]
fn an_early_exit_without_a_conversion_checks_ensures() {
    let program = |body: &str| {
        format!(
            r##"
import std.io;
import std.string;
trait Drop[T] {{ fn drop(self: T) -> () effects {{ io }} capabilities {{ io }}; }}
struct Own {{ id: Int }}
impl Drop[Own] {{
    fn drop(self: Own) -> () effects {{ io }} capabilities {{ io }} {{ println_str(f"drop {{self.id}}") }}
}}
// The variants of the program have the names of `Result` and `Option`.
enum Status {{ Ok, Err(Int), Some, None }}
type Loaded = Result[Int, String];
fn is_some(o: Option[Int]) -> Bool {{ match o {{ Some(_) => true, None => false }} }}
fn size(r: Ref[Loaded]) -> Int {{ match *r {{ Ok(n) => n, Err(s) => string.len(s) }} }}
fn some(x: Int) -> Option[Int] {{ if x > 0 {{ Some(x) }} else {{ None }} }}
fn load(x: Int) -> Loaded {{ if x > 0 {{ Ok(x) }} else {{ Err(if x == 0 {{ "" }} else {{ "low" }}) }} }}
fn own(x: Int) -> Result[Own, Own] {{ if x > 0 {{ Ok(Own {{ id: x }}) }} else {{ Err(Own {{ id: x }}) }} }}
fn option(x: Int) -> Option[Int] ensures is_some(result) || x < 0 {{ Some(some(x)? + 1) }}
fn alias(x: Int) -> Loaded ensures size(&result) > 2 {{ Ok(load(x)? + 5) }}
fn in_loop(x: Int) -> Loaded ensures size(&result) > 2 {{
    let mut n = 3;
    for i in 0..x {{ n = n + load(3 - i)?; }}
    Ok(n)
}}
// The closure has no `ensures`.
fn closure(x: Int) -> Loaded ensures size(&result) > 2 {{
    let half = |n: Int| -> Loaded {{ let n = load(n)?; Ok(n / 2) }};
    match half(x) {{ Ok(n) => Ok(n + 3), Err(_) => Ok(9) }}
}}
fn owned(x: Int) -> Result[Int, Own] effects {{ io }} capabilities {{ io }} ensures x != 0 {{
    let first = own(4)?;
    let kept = own(x);
    let second = kept?;
    let status: Status = Status::Err(3);
    match status {{ Err(n) => Ok(first.id + second.id + n), _ => Ok(0) }}
}}
fn text(r: Loaded) -> String {{ match r {{ Ok(n) => f"{{n}}", Err(s) => s }} }}
fn number(o: Option[Int]) -> Int {{ match o {{ Some(n) => n, None => -1 }} }}
fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    {body}
    0
}}
"##
        )
    };
    let good = r#"println_str(f"{number(option(4))} {number(option(-4))}");
    println_str(f"{text(alias(1))} {text(alias(-1))} {text(in_loop(2))} {text(closure(8))} {text(closure(0))}");
    match owned(5) { Ok(n) => println_int(n), Err(o) => println_int(o.id) };
    match owned(-5) { Ok(n) => println_int(n), Err(o) => println_int(o.id) };"#;
    let lines = [
        "5 -1",
        "6 low 8 7 9",
        "drop 5",
        "drop 4",
        "12",
        "drop 4",
        "-5",
        "drop -5",
    ];
    assert_lines(&program(good), &lines);
    for (owner, bad) in [
        ("option", "println_int(number(option(0)));"),
        ("alias", "println_str(text(alias(0)));"),
        ("in_loop", "println_str(text(in_loop(4)));"),
        ("owned", "match owned(0) { _ => () };"),
    ] {
        let (_dir, entry) = project(&[("main", &program(bad))]);
        let output = aic(&["run"], &entry);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let expected = format!("contract_violation{{kind:ensures,owner:{owner}}}");
        assert!(!output.status.success(), "stderr={stderr}");
        assert!(stderr.contains(&expected), "stderr={stderr}");
    }
}
