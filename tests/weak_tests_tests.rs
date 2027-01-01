//! Contracts and tests that say nothing (#551): `E4018` for a clause that no value breaks,
//! `E4019` for a test that checks nothing, and `E4020` for an assertion that is always true.
//! And a test that returns an `Err` fails.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use liyana::diagnostics::Severity;
use serde_json::Value;
use tempfile::tempdir;

mod support;

use support::library::driver::run_frontend;

const PROGRAM: &str = include_str!("../examples/verify/says_nothing.liy");

/// The warnings of `liyana check`, as `E4019 test_empty`: the code, and the text at the place.
fn warnings(source: &str) -> Vec<String> {
    let folder = tempdir().expect("tempdir");
    let file = folder.path().join("main.liy");
    let source = match source.contains("fn main()") {
        true => source.to_string(),
        false => format!("{source}\nfn main() -> Int {{ 0 }}\n"),
    };
    fs::write(&file, &source).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    let of_severity = |severity| {
        let all = front.diagnostics.iter();
        all.filter(|it| it.severity == severity).collect::<Vec<_>>()
    };
    let errors = of_severity(Severity::Error);
    assert!(errors.is_empty(), "{source}\n{errors:#?}");
    let found = of_severity(Severity::Warning).into_iter();
    let texts = found.map(|it| {
        let place = &it.spans[0];
        format!("{} {}", it.code, &source[place.start..place.end])
    });
    texts.collect()
}

/// The names of the tests without a check in `functions`, which can use `HELPERS`.
fn empty_tests(functions: &str) -> Vec<String> {
    let mut found = warnings(&format!("{HELPERS}{functions}"));
    assert_eq!(found.remove(0), OF_HELPERS);
    let names = found.iter().map(|warning| {
        let head = warning
            .strip_prefix("E4019 ")
            .unwrap_or_else(|| panic!("{found:#?}"));
        let name = head.split_once("fn ").expect("a function").1;
        name.split('(').next().expect("a name").to_string()
    });
    names.collect()
}

const HELPERS: &str = r#"import std.testing;
import std.io;
import std.env;
import std.vec;
extern "C" fn abs(n: Int32) -> Int32 effects { };
type Port = Int where self >= 1 && self <= 65535;
struct Range { low: Int, high: Int } invariant low <= high
struct Pair { left: Int, right: Int }
enum Fault { Broken }
trait Step[T] { fn step(self: T, by: Int) -> Int ensures result != 13; }
struct Dial { at: Int }
impl Step[Dial] { fn step(self: Dial, by: Int) -> Int { self.at + by } }
fn half(n: Int) -> Int ensures result >= 0 || result < 0 { n / 2 }
fn next(n: Int) -> Int requires n >= 0 && n < 100 ensures result >= 1 { n + 1 }
fn twice(n: Int) -> Int { n * 2 }
fn through(n: Int) -> Int { twice(next(n)) }
fn run(f: Fn(Int) -> Int, n: Int) -> Int { f(n) }
fn is_small(n: Int) -> () effects { panic } { assert(n < 10); }
"#;

/// The warning about `HELPERS`.
const OF_HELPERS: &str = "E4018 result >= 0 || result < 0";

fn aic(args: &[&str], folder: &Path) -> Output {
    let mut command = Command::new(support::liyana());
    let output = command.args(args).current_dir(folder).output();
    output.expect("run aic")
}

/// The result of `liyana test` for `source`: whether it succeeds, and its report.
fn report(source: &str, options: &[&str]) -> (bool, Value) {
    let folder = tempdir().expect("tempdir");
    fs::write(folder.path().join("main.liy"), source).expect("write source");
    let args = [&["test", "main.liy", "--json"], options].concat();
    let output = aic(&args, folder.path());
    let report = serde_json::from_slice(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let report = report.unwrap_or_else(|error| panic!("{error}: {stderr}"));
    (output.status.success(), report)
}

/// `E4019 13:1` for each warning of a report.
fn places(report: &Value) -> Vec<String> {
    let warnings = report["warnings"].as_array().expect("warnings");
    let place = |it: &Value| {
        let span = &it["spans"][0];
        assert_eq!(it["severity"], "warning");
        assert!(
            span["file"].as_str().expect("file").ends_with("main.liy"),
            "{span}"
        );
        let code = it["code"].as_str().expect("code");
        format!("{code} {}:{}", span["start_line"], span["start_column"])
    };
    warnings.iter().map(place).collect()
}

#[test]
fn a_program_that_checks_nothing_has_a_warning_for_each_part() {
    let expected = [
        "E4018 result >= 0 || result < 0",
        "E4020 assert(true)",
        "E4020 assert_eq(x, x)",
        "E4019 fn test_empty() -> () ",
    ];
    assert_eq!(warnings(PROGRAM), expected);
}

#[test]
fn a_test_that_can_fail_has_no_warning() {
    let checks = r#"
#[test] fn asserts() -> () effects { panic } { assert_eq(twice(2), 4); }
#[test] fn uses_a_helper() -> () effects { panic } { is_small(twice(2)); }
#[test] fn panics() -> () effects { panic } { if twice(2) != 4 { panic("no"); }; }
#[test] fn fails_a_match() -> () effects { panic } {
    match vec.get([1], 0) { Some(_) => (), None => fail("empty") }
}
#[test] fn calls_a_contract() -> () { let _ = next(4); }
#[test] fn reaches_a_contract() -> () { let _ = through(4); }
#[test] fn has_a_contract() -> Int ensures result == 8 { twice(4) }
#[test] fn uses_the_contract_of_a_trait() -> () { let _ = Dial { at: 1 }.step(2); }
#[test] fn makes_a_range() -> () { let _ = Range { low: 1, high: twice(4) }; }
#[test] fn makes_a_port() -> () { let _ = Port(twice(4)); }
#[test] fn passes_a_function_on() -> () { let _ = twice(run(next, 2)); }
#[test] fn has_a_closure() -> () { let _ = run(|n: Int| -> Int { next(n) }, 2); }
#[test] fn returns_a_result() -> Result[(), Fault] {
    if twice(2) == 4 { Ok(()) } else { Err(Broken()) }
}
#[test] fn calls_c() -> () { let _ = unsafe { abs(-3i32) }; }
#[test] fn ends_the_program() -> () effects { env } capabilities { env } {
    if twice(2) != 4 { env.exit(1i32); };
}
#[test] #[should_panic] fn overflows() -> () { let _ = twice(9223372036854775807); }
#[should_panic] #[test] fn has_nothing_to_do() -> () { }
#[property] fn prop_asserts(n: Int) -> () effects { panic } { assert(half(n) <= n || n < 0); }
#[property] fn prop_never_panics(n: Int32) -> () { let _ = twice(n as Int); }
#[property] fn prop_never_overflows(a: Int32, b: Int32) -> () { let _ = a as Int + b as Int; }
"#;
    assert_eq!(empty_tests(checks), Vec::<String>::new());
}

#[test]
fn a_test_that_cannot_fail_has_a_warning() {
    let checks = r#"
#[test] fn is_empty() -> () { }
#[test] fn only_calls() -> () { let _ = twice(4); }
#[test] fn calls_a_contract_without_a_meaning() -> () { let _ = half(4); }
#[test] fn only_prints() -> () effects { io } capabilities { io } { println_int(twice(4)); }
#[test] fn returns_a_bool() -> Bool { twice(4) == 9 }
#[test] fn makes_a_pair() -> () { let _ = Pair { left: 1, right: twice(4) }; }
#[property] fn prop_is_empty(n: Int) -> () { let _ = n; }
#[property] fn prop_without_values() -> () { let _ = twice(4); }
fn is_no_test() -> () { }
"#;
    let expected = [
        "is_empty",
        "only_calls",
        "calls_a_contract_without_a_meaning",
        "only_prints",
        "returns_a_bool",
        "makes_a_pair",
        "prop_is_empty",
        "prop_without_values",
    ];
    assert_eq!(empty_tests(checks), expected);
}

/// The assertions of a test with `lines` that are always true.
fn empty_assertions(lines: &str) -> Vec<String> {
    let source = format!(
        "import std.io;
import std.testing;
import std.traits;
struct Point {{ x: Int, name: String, weight: Float }}
struct Even {{ n: Int }}
impl Eq[Even] {{ fn eq(self: Even, other: Even) -> Bool {{ self.n % 2 == other.n % 2 }} }}
type Port = Int where self >= 1 && self <= 65535;
fn twice(n: Int) -> Int {{ n * 2 }}
fn wrong_way() -> () effects {{ panic }} {{ fail(\"wrong way\") }}
const LIMIT: Int = 4;
#[test]
fn checks() -> () effects {{ panic }} {{
    let x = twice(4);
    let on = x > 3;
    let small = 7u8;
    let weight = 1.5;
    let text = \"a\";
    let point = Point {{ x: 1, name: \"a\", weight: 1.5 }};
    let even = Even {{ n: 2 }};
    let port = Port(80);
    {lines}
}}
"
    );
    let found = warnings(&source).into_iter();
    let found = found.map(|it| it.strip_prefix("E4020 ").expect("E4020").to_string());
    found.collect()
}

#[test]
fn an_assertion_that_no_value_breaks_has_a_warning() {
    let always = [
        "assert(true)",
        "assert_msg(1 < 2, \"a\")",
        "assert_eq(1 + 1, 2)",
        "assert_eq_msg(\"a\", \"a\", \"b\")",
        "assert_ne(1, 2)",
        "assert_ne_msg('a', 'b', \"c\")",
        "assert(x == x)",
        "assert_eq(x, x)",
        "assert_eq(on, on)",
        "assert_eq(text, text)",
        "assert_eq(point.x, point.x)",
        "assert_eq(point.name, point.name)",
        "assert(small >= 0)",
        "assert(on || !on)",
        "assert(x > 3 || x <= 3)",
        "assert(port >= 1)",
        // Another place of the program can hide the name.
        "if on { let x = small; assert(x <= 255) }",
    ];
    for assertion in always {
        let found = empty_assertions(&format!("{assertion};"));
        let expected = assertion.rsplit_once("; ").map_or(assertion, |(_, it)| it);
        assert_eq!(found, [expected.trim_end_matches(" }")], "{assertion}");
    }
}

#[test]
fn an_assertion_that_some_value_breaks_has_no_warning() {
    let useful = [
        // The first ones always fail. This is no reason for a warning: a run shows it.
        "assert(false)",
        "assert_eq(1, 2)",
        "assert_ne(x, x)",
        "assert_eq(x, 8)",
        "assert_eq(twice(4), twice(4))",
        "assert_eq(LIMIT, 4)",
        // NaN is not equal to itself, and an own `eq` can do what it wants.
        "assert(weight == weight)",
        "assert_eq(point.weight, point.weight)",
        "assert(even == even)",
        // They can panic.
        "assert(x + 1 > x)",
        "assert_eq(100 / x, 100 / x)",
        "assert(small <= 200)",
        "assert(port >= 2)",
        "match Some(3000) { Some(small) => assert(small <= 255), None => () }",
        "let _ = |small: Int| -> () { assert(small <= 255) }",
    ];
    for assertion in useful {
        let found = empty_assertions(&format!("{assertion};"));
        assert_eq!(found, Vec::<String>::new(), "{assertion}");
    }
}

/// `assert(true)` says that this arm is the right one, when the test fails in another one.
#[test]
fn an_assertion_in_an_arm_can_say_that_the_arm_is_right() {
    let useful = [
        "match Some(x) { Some(_) => assert(true), None => assert(false) }",
        "match Some(x) { Some(_) => assert(true), None => assert_eq(x, 3) }",
        "match Some(x) { Some(_) => assert(true), None => fail(\"none\") }",
        "match Some(x) { Some(_) => assert(true), None => panic(\"none\") }",
        "match Some(x) { Some(_) => assert(true), None => unreachable(\"none\") }",
        "match Some(x) { Some(_) => assert(true), None => wrong_way() }",
        "match Some(x) { None => { wrong_way(); }, Some(_) => { let y = 1; assert(true); } }",
        "match Some(x) { Some(_) => if on { assert(true) } else { () }, None => assert(false) }",
        "if on { assert(true) } else { assert(false) }",
        "if on { assert(true) } else if x > 2 { assert(true) } else { assert(false) }",
    ];
    for assertion in useful {
        let found = empty_assertions(&format!("{assertion};"));
        assert_eq!(found, Vec::<String>::new(), "{assertion}");
    }
    // No other arm or branch of the same expression can fail.
    let once = [
        "match Some(x) { Some(_) => assert(true), None => () }",
        "match Some(x) { Some(_) => assert(true), None => { let _ = twice(x); } }",
        "match Some(x) { Some(_) => { assert(true); wrong_way() }, None => () }",
        "if on { assert(true) }",
        "if on { assert(true) } else { let _ = twice(x); }",
        "if wrong_way() == () { assert(true) }",
        "assert(true); if on { assert(false) }",
        "if on { assert(false) } else { () }; assert(true)",
    ];
    let once = once.map(|lines| (lines, 1));
    let in_each_arm = "match Some(x) { Some(_) => assert(true), None => assert(true) }";
    for (lines, count) in once.into_iter().chain([(in_each_arm, 2)]) {
        let found = empty_assertions(&format!("{lines};"));
        assert_eq!(found, vec!["assert(true)"; count], "{lines}");
    }
}

/// `liyana test` gives a file without `std.testing` its own assertions. Another function with
/// such a name is one when it can panic.
#[test]
fn an_own_function_can_be_an_assertion() {
    let source = |effects: &str, body: &str| {
        format!(
            "import std.io;
fn assert(is_right: Bool) -> () {effects} {{ {body} }}
fn checks() -> () {effects} {{ assert(true) }}"
        )
    };
    let panics = source("effects { panic }", "if !is_right { panic(\"no\"); }");
    assert_eq!(warnings(&panics), ["E4020 assert(true)"]);
    let does_nothing = source("", "let _ = is_right;");
    assert_eq!(warnings(&does_nothing), Vec::<String>::new());
}

/// The tests of a file without `std.testing` have the plain assertions.
#[test]
fn a_plain_assertion_is_one_too() {
    let source = "fn twice(n: Int) -> Int { n * 2 }
#[test] fn is_constant() { assert(true); }
#[test] fn is_right() { assert_eq(twice(1), 2); }
#[test] fn is_empty() { let _ = twice(1); }
#[test] fn uses_its_own() { let assert = |n: Int| -> Int { n }; let _ = assert(1); }";
    let expected = [
        "E4020 assert(true)",
        "E4019 fn is_empty() ",
        "E4019 fn uses_its_own() ",
    ];
    assert_eq!(warnings(source), expected);
}

#[test]
fn an_impl_can_say_that_it_requires_nothing() {
    let source = |of_trait: &str| {
        format!(
            "trait Tank[T] {{ fn fill(self: T, n: Int) -> Int {of_trait}; }}
struct Small {{ n: Int }}
impl Tank[Small] {{ fn fill(self: Small, n: Int) -> Int requires true {{ n }} }}"
        )
    };
    assert_eq!(warnings(&source("requires n > 0")), Vec::<String>::new());
    assert_eq!(warnings(&source("")), ["E4018 true"]);
    // The clause of a trait is reported there, and not at each `impl`.
    let of_trait = warnings(&source("ensures result > 0 || result <= 0"));
    assert_eq!(of_trait, ["E4018 result > 0 || result <= 0", "E4018 true"]);
}

/// `requires` is about the value before the call, and `ensures` about the one after it.
#[test]
fn a_clause_about_a_changed_value_says_something() {
    let source = "struct Account { balance: Int }
impl Account {
    fn pay(&mut self, n: Int) -> () requires self.balance > 0 ensures self.balance > 0 {
        self.balance -= n;
    }
}
fn take(account: RefMut[Account]) -> () requires account.balance > 0 ensures account.balance > 0 {
    account.balance -= 1;
}
fn keep(n: Int) -> Int requires n > 3 ensures n > 2 { n }";
    assert_eq!(warnings(source), ["E4018 n > 2"]);
}

/// The clause is about each type, so one `impl` where it is always true is no reason.
#[test]
fn a_clause_of_a_trait_can_say_nothing_about_one_impl() {
    let source = "trait Size[T] { fn size(self: T) -> Int ensures result >= 0; }
struct Cup { n: UInt8 }
impl Size[Cup] { fn size(self: Cup) -> Int { self.n as Int } }";
    assert_eq!(warnings(source), Vec::<String>::new());
}

#[test]
fn aic_test_reports_the_warnings_with_the_places_in_the_file() {
    let (is_right, report) = report(PROGRAM, &[]);
    assert!(is_right, "a warning is no failure: {report:#}");
    assert_eq!(
        (&report["total"], &report["passed"]),
        (&3.into(), &3.into())
    );
    let line_of = |text: &str| {
        let mut lines = PROGRAM.lines();
        1 + lines.position(|line| line.contains(text)).expect(text)
    };
    let expected = [
        format!("E4018 {}:32", line_of("ensures")),
        format!("E4020 {}:5", line_of("assert(true)")),
        format!("E4020 {}:5", line_of("assert_eq(x, x)")),
        format!("E4019 {}:1", line_of("fn test_empty")),
    ];
    assert_eq!(places(&report), expected);
}

/// The attributes and properties of a file are two programs with the same functions.
#[test]
fn aic_test_reports_a_warning_once() {
    let source = "fn half(n: Int) -> Int ensures true { n / 2 }
#[test] fn test_half() -> () { assert_eq(half(4), 2); }
#[test] fn test_nothing() -> () { let _ = half(4); }
#[property(iterations = 2)] fn prop_half(n: Int) -> () { assert(half(n) == n / 2); }
#[property(iterations = 2)] fn prop_nothing(n: Int) -> () { assert(true); }
";
    let (_, all) = report(source, &[]);
    assert_eq!(places(&all), ["E4018 1:32", "E4019 3:9", "E4020 5:61"]);
    let (_, one) = report(source, &["--filter", "test_half"]);
    assert_eq!(places(&one), ["E4018 1:32"]);
}

/// `liyana test .` gives relative paths to the test files, and the compiler whole ones. Two
/// files of tests use the same module.
#[test]
fn the_warnings_of_a_project_name_its_files() {
    let folder = tempdir().expect("tempdir");
    let write = |path: &str, text: &str| {
        let path = folder.path().join(path);
        fs::create_dir_all(path.parent().expect("folder")).expect("make a folder");
        fs::write(path, text).expect("write a file");
    };
    write(
        "liyana.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    );
    write("src/main.liy", "module app.main;\nfn main() -> Int { 0 }\n");
    write(
        "src/half.liy",
        "module app.half;\npub fn half(n: Int) -> Int ensures true { n / 2 }\n",
    );
    let test = "import app.half;\n#[test] fn test_half() -> () { assert_eq(half.half(4), 2); }\n";
    write("tests/one.liy", test);
    let empty = format!("{test}#[test] fn test_nothing() -> () {{ assert(true); }}\n");
    write("tests/two.liy", &empty);
    let whole = folder.path().to_string_lossy().into_owned();
    for project in [".", whole.as_str()] {
        let output = aic(&["test", project, "--json"], folder.path());
        let report: Value = serde_json::from_slice(&output.stdout).expect("report");
        assert_eq!(report["passed"], 3, "{report:#}");
        let warnings = report["warnings"].as_array().expect("warnings");
        let place = |it: &Value| {
            let file = it["spans"][0]["file"].as_str().expect("file");
            let name = Path::new(file).file_name().expect("name");
            let line = &it["spans"][0]["start_line"];
            format!("{} {}:{line}", it["code"].as_str().unwrap(), name.display())
        };
        let mut places = warnings.iter().map(place).collect::<Vec<_>>();
        places.sort();
        assert_eq!(places, ["E4018 half.liy:2", "E4020 two.liy:3"], "{project}");
    }
}

#[test]
fn the_text_of_aic_test_shows_the_warnings() {
    let folder = tempdir().expect("tempdir");
    let source = "#[test] fn test_nothing() -> () { }\n";
    fs::write(folder.path().join("main.liy"), source).expect("write source");
    let output = aic(&["test", "main.liy"], folder.path());
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("warning[E4019]"), "{text}");
    assert!(text.contains("main.liy:1:9"), "{text}");
}

#[test]
fn a_test_that_returns_an_error_fails() {
    let source = r#"import std.string;
struct Secret { n: Int }
#[derive(Debug)] enum Fault { Missing(Int) }
type Outcome = Result[Int, Fault];
#[test] fn test_text() -> Result[Int, String] { Err("no number") }
#[test] fn test_fault() -> Result[(), Fault] { Err(Missing(3)) }
#[test] fn test_alias() -> Outcome { Err(Missing(4)) }
#[test] fn test_secret() -> Result[(), Secret] { Err(Secret { n: 1 }) }
#[test] fn test_right() -> Result[Int, Fault] { Ok(3) }
#[test] #[should_panic] fn test_no_panic() -> Result[Int, Fault] { Err(Missing(5)) }
#[property(iterations = 3)] fn prop_error(n: Int) -> Result[(), String] { Err("never") }
#[property(iterations = 3)] fn prop_right(n: Int) -> Outcome { Ok(n) }
"#;
    let (is_right, report) = report(source, &[]);
    assert!(!is_right);
    let cases = report["cases"].as_array().expect("cases").iter();
    let outcomes = cases.map(|case| {
        let name = case["file"].as_str().expect("file").rsplit("::").next();
        let message = case["assertion"]["message"].as_str().unwrap_or_default();
        let passed = case["passed"].as_bool().expect("passed");
        (name.expect("name"), passed, message)
    });
    let mut outcomes = outcomes.collect::<Vec<_>>();
    outcomes.sort();
    let expected = [
        ("prop_error", false, r#"the test returned Err("never")"#),
        ("prop_right", true, ""),
        ("test_alias", false, "the test returned Err(Missing(4))"),
        ("test_fault", false, "the test returned Err(Missing(3))"),
        ("test_no_panic", false, ""),
        ("test_right", true, ""),
        ("test_secret", false, "the test returned Err(<Secret>)"),
        ("test_text", false, r#"the test returned Err("no number")"#),
    ];
    assert_eq!(outcomes, expected, "{report:#}");
    assert_eq!(places(&report), Vec::<String>::new());
}
