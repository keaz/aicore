//! `liyana check` and `liyana test` have the same rules for a file with tests (#544).

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::tempdir;

mod support;

fn aic(folder: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(support::liyana());
    command.args(args).current_dir(folder);
    command.output().expect("run aic")
}

/// The errors of `liyana check`, with their codes.
fn check(folder: &Path, file: &str) -> (String, Vec<String>) {
    let output = aic(folder, &["check", file]);
    let text = String::from_utf8(output.stdout).expect("UTF-8");
    let codes = text.lines().filter_map(|line| line.strip_prefix("error["));
    let codes: Vec<_> = codes.map(|code| code[..5].to_string()).collect();
    assert_eq!(output.status.success(), codes.is_empty(), "{text}");
    (text, codes)
}

/// The cases of `liyana test`: whether each passed, and its details.
fn test(folder: &Path) -> Vec<(bool, String)> {
    let output = aic(folder, &["test", ".", "--json"]);
    let report: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        let errors = String::from_utf8_lossy(&output.stderr);
        panic!("{error}: {errors}")
    });
    let cases = report["cases"].as_array().expect("cases").iter();
    let cases = cases.map(|case| {
        let details = case["details"].as_str().expect("details");
        (case["passed"] == true, details.to_string())
    });
    cases.collect()
}

/// A file with tests, and the codes of its errors without and with
/// `import std.testing;`.
struct Case {
    source: &'static str,
    errors: &'static [&'static str],
    errors_with_import: &'static [&'static str],
}

const fn same(source: &'static str, errors: &'static [&'static str]) -> Case {
    Case {
        source,
        errors,
        errors_with_import: errors,
    }
}

const CASES: &[Case] = &[
    // The file of the issue.
    same(
        "#[test]\nfn t() -> () {\n    let a: Int32 = 5i32;\n    let b = 5;\n    assert(a == b);\n}\n",
        &["E1231"],
    ),
    same("#[test]\nfn t() -> () { assert(1 == 1); }\n", &[]),
    same("#[test]\nfn t() { assert_ne(1, 2); }\n", &[]),
    same("#[test]\nfn t() -> Int { assert_eq(1, 1); 0 }\n", &[]),
    same(
        "import std.io;\n#[test]\n#[should_panic]\nfn t() -> () { panic(\"x\"); }\n",
        &[],
    ),
    Case {
        source: "#[test]\n#[should_panic]\nfn t() -> () { panic(\"x\"); }\n",
        errors: &["E1300"],
        errors_with_import: &["E2102"],
    },
    same("#[property(iterations = 2)]\nfn p(a: Int) { assert_eq(a, a); }\n", &[]),
    same("#[property(iterations = 2)]\nfn p(a: Int) -> Bool { a == a }\n", &[]),
    // The effects of a test: it can print and panic, and needs a clause for the rest.
    same("import std.io;\n#[test]\nfn t() { println_str(\"x\"); assert(true); }\n", &[]),
    same("#[test]\nfn t() effects { fs } capabilities { fs } { assert(true); }\n", &[]),
    same(
        "import std.fs;\n#[test]\nfn t() { assert(!exists(\"no file\")); }\n",
        &["E2001", "E2001", "E2009"],
    ),
    // Only the tests have the assertions without the import.
    Case {
        source: "fn h(x: Int) -> () effects { panic } { assert(x == 1); }\n#[test]\nfn t() { h(1); assert(true); }\n",
        errors: &["E1218"],
        errors_with_import: &[],
    },
    // So has a test that another function calls.
    Case {
        source: "#[test]\nfn t() -> () effects { panic } { assert(true); }\nfn h() -> () effects { panic } { t(); }\n",
        errors: &["E1218"],
        errors_with_import: &[],
    },
    same("#[test]\nfn t() -> () effects { panic } { let n: Int = \"a\"; }\nfn h() -> () effects { panic } { t(); }\n", &["E1204"]),
    // The program that runs the tests has other imports, and another `main`.
    Case {
        source: "fn h() -> () effects { io } capabilities { io } { print_str(\"x\") }\nfn main() -> Int { 0 }\n#[test]\nfn t() { assert(main() == 0); }\n",
        errors: &["E1300"],
        errors_with_import: &["E2102"],
    },
    // An own function, or one of another module, has the name.
    same(
        "fn assert(x: Int) -> () { () }\n#[test]\nfn t() { assert(1); assert_eq(1, 1); }\n",
        &[],
    ),
    same("import checks;\n#[test]\nfn t() { assert_eq(1, 1, 1); }\n", &[]),
    // The other errors of a file.
    same("#[test]\nfn t() { assert_eq(1, \"x\"); }\n", &["E1214"]),
    Case {
        source: "#[test]\nfn t() { println_str(\"x\"); assert(true); }\n",
        errors: &["E1218"],
        errors_with_import: &["E2102"],
    },
    same("#[test]\nfn t() { asserts(1 + \"a\"); }\n", &["E1218", "E1230"]),
    same("#[test]\nfn t() { assert(true) \n", &["E1030"]),
    // `liyana test` could not call these.
    same("#[test]\nfn t(a: Int) { assert(a == a); }\n", &["E1376"]),
    same("#[test]\nfn t[T]() { assert(true); }\n", &["E1376"]),
    same("#[property]\nfn p[T](a: T) { assert(true); }\n", &["E1258"]),
    same(
        "struct Opaque { a: Int }\n#[property]\nfn p(a: Opaque) { assert(a.a == a.a); }\n",
        &["E1258"],
    ),
    // `std.testing` shows both values, so it needs types that it can show.
    Case {
        source: "struct P { a: Int }\n#[test]\nfn t() { assert_eq(P { a: 1 }, P { a: 1 }); }\n",
        errors: &[],
        errors_with_import: &["E1258"],
    },
];

#[test]
fn check_and_test_report_the_same_errors() {
    let mut wrong = Vec::new();
    for case in CASES {
        let imports = [
            ("", case.errors),
            ("import std.testing;\n", case.errors_with_import),
        ];
        for (import, expected) in imports {
            let folder = tempdir().expect("tempdir");
            let folder = folder.path();
            let source = format!("{import}{}", case.source);
            fs::write(folder.join("t.aic"), &source).expect("write the tests");
            let checks = "module checks;\npub fn assert_eq(a: Int, b: Int, c: Int) -> () { () }\n";
            fs::write(folder.join("checks.aic"), checks).expect("write the module");

            let (text, codes) = check(folder, "t.aic");
            if codes != expected {
                wrong.push(format!("{source}{text}"));
            }
            let cases = test(folder);
            let [(passed, details)] = &cases[..] else {
                panic!("{source}{cases:#?}");
            };
            // The commands can write the path of the file in two ways.
            let without_path = |line: &str| line[line.rfind('/').unwrap_or(0)..].to_string();
            let errors = text.lines().filter(|_| !passed);
            let mut errors = errors.map(|line| match line.contains("--> ") {
                true => without_path(line),
                false => line.trim().to_string(),
            });
            if *passed != codes.is_empty() || !errors.all(|error| details.contains(&error)) {
                wrong.push(format!("{source}{text}`liyana test`: {details}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// The fix is there also when the file has a test, which needs no import.
#[test]
fn a_function_that_is_no_test_gets_the_import() {
    let tests = ["", "#[test]\nfn t() { f(1); assert_ne(1, 2); }\n"];
    for test in tests {
        let folder = tempdir().expect("tempdir");
        let folder = folder.path();
        let source = format!(
            "module m;\n\nfn f(x: Int) -> () effects {{ panic }} {{\n    assert_eq(x, 1);\n    assert(x == 1);\n}}\n\n{test}\nfn main() -> Int effects {{ panic }} {{\n    f(1);\n    0\n}}\n"
        );
        fs::write(folder.join("m.aic"), source).expect("write the program");
        let (text, codes) = check(folder, "m.aic");
        assert_eq!(codes, ["E1218", "E1218"], "{text}");
        let help = "add `import std.testing;`";
        assert_eq!(text.matches(help).count(), 2, "{text}");
        let fixed = aic(folder, &["diag", "apply-fixes", "m.aic"]);
        assert!(fixed.status.success(), "{fixed:?}");
        let (text, codes) = check(folder, "m.aic");
        assert_eq!(codes, [""; 0], "{text}");
        let fixed = fs::read_to_string(folder.join("m.aic")).expect("read the program");
        assert_eq!(fixed.matches("import std.testing;").count(), 1, "{fixed}");
        assert!(test_cases_pass(folder, usize::from(!test.is_empty())));
    }
}

fn test_cases_pass(folder: &Path, count: usize) -> bool {
    let cases = test(folder);
    cases.len() == count && cases.iter().all(|(passed, _)| *passed)
}

/// An error in a test is the result of this test and of those that call it. Its place is
/// the one in the file, also behind a test that is left out.
#[test]
fn an_error_has_its_place_in_the_file() {
    let folder = tempdir().expect("tempdir");
    let folder = folder.path();
    let source = "module m;
import util;

#[test] fn a_syntax() { let äö = ; } #[test] fn b_type() { let n: Int = \"ü\"; }
#[test] fn c_calls() { b_type(); }
#[test] fn d_calls_c() { c_calls(); }
#[test] fn d_passes() { assert_eq(two(), 2); }
";
    fs::write(folder.join("m.aic"), source).expect("write the tests");
    // The tests of the module fail in its own file.
    let util = "module util;\npub fn two() -> Int { 2 }\n#[test] fn e_other() { assert(3); }\n";
    fs::write(folder.join("util.aic"), util).expect("write the module");
    let output = aic(folder, &["test", ".", "--json"]);
    let report: Value = serde_json::from_slice(&output.stdout).expect("a report");
    let cases = report["cases"].as_array().expect("cases").iter();
    let cases: Vec<_> = cases
        .map(|case| {
            let details = case["details"].as_str().expect("details");
            let places = details.lines().filter_map(|line| line.split_once("--> "));
            let places =
                places.map(|(_, place)| place[place.rfind('/').unwrap_or(0)..].to_string());
            let name = case["file"].as_str().expect("a file").rsplit("::").next();
            (
                name.expect("a name").to_string(),
                places.collect::<Vec<_>>(),
            )
        })
        .collect();
    let expected: [(&str, &[&str]); 6] = [
        ("a_syntax", &["/m.aic:4:29", "/m.aic:4:30", "/m.aic:4:32"]),
        ("b_type", &["/m.aic:4:60"]),
        ("c_calls", &["/m.aic:4:60"]),
        ("d_calls_c", &["/m.aic:4:60"]),
        ("d_passes", &[]),
        ("e_other", &["/util.aic:3:31"]),
    ];
    let expected = expected.map(|(name, places)| {
        (
            name.to_string(),
            places.iter().map(|it| it.to_string()).collect::<Vec<_>>(),
        )
    });
    assert_eq!(cases, expected, "{report:#}");
}

#[test]
fn one_run_of_the_fixes_makes_the_example_right() {
    let folder = tempdir().expect("tempdir");
    let folder = folder.path();
    let example = "examples/agent/fixable_test_helper.aic";
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join(example);
    fs::copy(example, folder.join("m.aic")).expect("copy the example");
    assert_eq!(check(folder, "m.aic").1, ["E1218"]);
    let fixed = aic(folder, &["diag", "apply-fixes", "m.aic"]);
    assert!(fixed.status.success(), "{fixed:?}");
    assert_eq!(check(folder, "m.aic").1, [""; 0]);
    assert!(test_cases_pass(folder, 1));
}
