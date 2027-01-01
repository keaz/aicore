//! `liyana check` runs functions without effects and reports those that fail (#586).

use std::process::Command;

use serde_json::Value;
use tempfile::tempdir;

mod support;

/// The code and the output of `liyana` with `args` and the file `main.liy` with `source`.
fn aic(args: &[&str], source: &str) -> (Option<i32>, String) {
    let dir = tempdir().expect("tempdir");
    std::fs::write(dir.path().join("main.liy"), source).expect("write source");
    let output = Command::new(support::liyana())
        .args(args)
        .arg("main.liy")
        .current_dir(dir.path())
        .output()
        .expect("run aic");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let error = String::from_utf8_lossy(&output.stderr).into_owned();
    (output.status.code(), text + &error)
}

/// The errors of `liyana check --json`: code, message, the text at the first place, and the
/// arguments.
fn errors(source: &str) -> Vec<(String, String, String, String)> {
    let (_, text) = aic(&["check", "--json"], source);
    let found: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    let found = found.as_array().expect("an array").iter();
    let found = found.filter(|it| it["severity"] == "error");
    let found = found.map(|it| {
        let at = &it["spans"][0];
        let place = at["start"].as_u64().unwrap() as usize..at["end"].as_u64().unwrap() as usize;
        let args = it["tried_call"]["arguments"].as_array();
        let args = args.into_iter().flatten().map(|arg| {
            format!(
                "{}={}",
                arg["name"].as_str().unwrap(),
                arg["value"].as_str().unwrap()
            )
        });
        (
            it["code"].as_str().unwrap().to_string(),
            it["message"].as_str().unwrap().to_string(),
            source[place].to_string(),
            args.collect::<Vec<_>>().join(", "),
        )
    });
    found.collect()
}

fn assert_error(source: &str, code: &str, message: &str, place: &str, args: &str) {
    let expected = (code.into(), message.into(), place.into(), args.into());
    assert_eq!(errors(source), [expected], "{source}");
}

const REVERSED: &str = "import std.vec;
fn reversed(v: Vec[Int]) -> Vec[Int] ensures result.len() == v.len() {
    let mut out: Vec[Int] = [];
    let mut i = v.len() - 1;
    while i > 0 {
        out = vec.push(out, v[i]);
        i = i - 1;
    };
    out
}
fn main() -> Int { 0 }
";

/// The programs of the study that always stop, and the two of the issue.
#[test]
fn a_program_that_always_fails_has_an_error_with_the_place_and_the_arguments() {
    let index = |list: &str, index: &str| {
        format!("import std.vec;\nfn main() -> Int {{ let v = {list}; v[{index}] }}\n")
    };
    assert_error(
        &index("[1, 2, 3]", "5"),
        "E4026",
        "'main' always stops the program: the index is 5 and the `Vec` has 3 elements",
        "v[5]",
        "",
    );
    assert_error(
        &index("[1, 2]", "5"),
        "E4026",
        "'main' always stops the program: the index is 5 and the `Vec` has 2 elements",
        "v[5]",
        "",
    );
    assert_error(
        &index("[1, 2]", "-1"),
        "E4026",
        "'main' always stops the program: the index is -1 and the `Vec` has 2 elements",
        "v[-1]",
        "",
    );
    assert_error(
        "fn main() -> Int { let z = 0; 10 / z }\n",
        "E4026",
        "'main' always stops the program: it divides by zero",
        "10 / z",
        "",
    );
    assert_error(
        "fn avg(total: Int, count: Int) -> Int { total / count }\nfn main() -> Int { avg(1, 0) }\n",
        "E4026",
        "'main' always stops the program: it divides by zero",
        "total / count",
        "",
    );
    assert_error(
        "fn dec(n: Int) -> Int ensures result > n { n - 1 }\nfn main() -> Int { dec(1) }\n",
        "E4027",
        "'dec' breaks its own `ensures result > n` for `n = 0`: it returns `-1`",
        "n - 1",
        "n=0",
    );
    assert_error(
        "import std.vec;\nfn sum(v: Vec[Int]) -> Int { let mut s = 0; for i in 0..=v.len() { s += v[i]; } s }\nfn main() -> Int { sum([1, 2]) }\n",
        "E4028",
        "'sum' stops the program for each argument that `liyana check` tried, such as `v = []`: the index is 0 and the `Vec` is empty",
        "v[i]",
        "v=[]",
    );
    assert_error(
        "import std.vec;\nfn last(v: Vec[Int]) -> Int { v[v.len()] }\nfn main() -> Int { last([1, 2]) }\n",
        "E4028",
        "'last' stops the program for each argument that `liyana check` tried, such as `v = []`: the index is 0 and the `Vec` is empty",
        "v[v.len()]",
        "v=[]",
    );
    assert_error(
        REVERSED,
        "E4027",
        "'reversed' breaks its own `ensures vec.vec_len(result) == vec.vec_len(v)` for `v = [1]`: it returns `[]`",
        "out",
        "v=[1]",
    );
    // The type checker has this one already.
    let found = errors("fn main() -> Int { 9223372036854775807 + 1 }\n");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, "E1320");
}

/// The error is in the package, and a second place shows where the program stops.
#[test]
fn the_error_is_in_the_code_of_the_package() {
    let source = "import std.string;\nimport std.vec;\nfn line() -> String { let v = [-2]; let m = v[0] + 1; string.repeat(\"-\", m) }\nfn main() -> Int { string.len(line()) }\n";
    assert_error(
        source,
        "E4026",
        "'line' always stops the program: 'repeat' requires `count >= 0`, which is false here",
        "string.repeat(\"-\", m)",
        "",
    );
}

/// Correct code, and code that nobody can judge from a few calls.
#[test]
fn code_that_can_be_right_has_no_error() {
    for function in [
        // Some calls stop.
        "fn f(a: Int, b: Int) -> Int { a / b }",
        "fn f(n: Int) -> Int { n * n }",
        "fn f(v: Vec[Int], i: Int) -> Int { v[i] }",
        // Only a long list is right.
        "fn f(v: Vec[Int]) -> Int { v[7] }",
        "fn f(v: Vec[Int]) -> Int { v[3 * 4] }",
        "fn f(v: Vec[Int]) -> Int requires v.len() > 90 { v[90 * 90] }",
        "fn f(v: Vec[Int]) -> Int requires v.len() == 100 { v[99] / v[98] }",
        // Only one text is right.
        "fn f(s: String) -> String requires string.contains(s, \"=\") { string.split(string.split(s, \"=\")[1], \",\")[1] }",
        "fn f(s: String) -> Int { 1 / string.len(string.trim(s)) - 1 / string.len(s) }",
        "fn f(v: Vec[Vec[Int]]) -> Int requires v.len() == 2 { v[1][4] }",
        // The number is in another function.
        "fn limit() -> Int { 500 } fn f(n: Int) -> Int { 1 / (n / limit()) }",
        // Nothing fits `requires`.
        "fn f(n: Int) -> Int requires n * n == 1522756 { n / 0 }",
        // No end, or a late one.
        "fn f(n: Int) -> Int { f(n) }",
        "fn f() -> Int { let mut i = 0; while i < 10 { i = (i + 1) % 7; } i }",
        "fn f() -> Int { let mut i = 0; while i < 1000000 { i += 1; } 1 / (i - 1000000) }",
        "fn f() -> Int { let mut s = \"ab\"; for i in 0..100 { s = s + s; } string.len(s) }",
        "fn f() -> Int { let mut v = [[1]]; for i in 0..60 { v = vec.append(v, v); } v.len() }",
        // The result depends on the computer.
        "fn f() -> Int { 1 / math.floor(math.sin(0.5)) }",
        // Not run.
        "fn f() -> Int effects { panic } { panic(\"no\"); 1 }",
        "fn f[T](x: T) -> Int { let v = [1]; v[1] }",
        "#[test] fn f() -> () { let v = [1]; let x = v[1]; }",
    ] {
        let source = format!(
            "import std.string;\nimport std.vec;\nimport std.math;\nimport std.io;\n{function}\nfn main() -> Int {{ 0 }}\n"
        );
        assert_eq!(errors(&source), [], "{function}");
    }
}

/// Only the innermost function has the error.
#[test]
fn one_mistake_has_one_error() {
    let source = "import std.vec;\nfn a() -> Int { let v = [1]; v[1] }\nfn b() -> Int { a() }\nfn main() -> Int { b() }\n";
    let found = errors(source);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(found[0].1.starts_with("'a' always stops"), "{found:#?}");
}

#[test]
fn a_build_and_a_run_do_not_try_functions() {
    let source = "fn dec(n: Int) -> Int ensures result > n { n - 1 }\nfn main() -> Int { 0 }\n";
    let (code, text) = aic(&["run"], source);
    assert_eq!(code, Some(0), "{text}");
    let (code, text) = aic(&["diag"], source);
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("E4027"), "{text}");
}

#[test]
fn the_list_says_what_was_tried_and_what_was_not() {
    let source = "import std.io;
fn average(total: Int, count: Int) -> Int { total / count }
fn flip(b: Bool) -> Bool { !b }
fn endless(n: Int) -> Int { endless(n) }
fn first[T](a: T) -> T { a }
fn main() -> Int effects { io } capabilities { io } { print_int(average(4, 2)); 0 }
";
    let (code, text) = aic(&["check", "--show-panics"], source);
    assert_eq!(code, Some(0), "{text}");
    for part in [
        "panics: 2 functions ran, 3 did not",
        "main.liy:2: 'average' stops in",
        "calls, for `total = 0` and `count = 0`: it divides by zero",
        "main.liy:3: 'flip' stops in none of 2 calls",
        "main.liy:4: 'endless' did not run: the calls need too many steps",
        "main.liy:5: 'first' did not run: it has type parameters",
        "main.liy:6: 'main' did not run: it has effects: `io`",
        "can still stop for other arguments",
    ] {
        assert!(text.contains(part), "{part}\n{text}");
    }
    let (code, text) = aic(&["check", "--show-panics", "--json"], source);
    assert_eq!(code, Some(0), "{text}");
    let found: Value = serde_json::from_str(&text).expect("JSON");
    let average = &found["panics"][0];
    assert_eq!(average["result"], "can_stop");
    assert_eq!(average["line"], 2);
    assert_eq!(average["example"]["arguments"][1]["name"], "count");
    assert_eq!(average["example"]["reason"], "it divides by zero");
    let (code, text) = aic(&["check", "--show-panics", "--sarif"], source);
    assert_eq!(code, Some(2), "{text}");
    let (code, text) = aic(&["check", "--show-panics"], "fn main() -> Int { x }\n");
    assert_eq!(code, Some(1));
    assert!(text.contains("panics: not computed"), "{text}");
}

/// The same check has the same output each time.
#[test]
fn two_checks_have_the_same_output() {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, REVERSED).expect("write source");
    let run = || {
        let mut check = Command::new(support::liyana());
        check.args(["check", "--show-panics"]).arg(&file);
        check.output().expect("run aic")
    };
    let first = run();
    assert_eq!(first, run());
    assert_eq!(first.status.code(), Some(1));
}

/// Two modules can have a type with the same name. The compiler has names of its own for
/// them, and nobody sees these.
#[test]
fn a_type_has_the_name_that_a_reader_knows() {
    let project = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/core/equal_type_names"
    );
    let output = Command::new(support::liyana())
        .args(["check", "--show-panics", "--json", project])
        .output()
        .expect("aic");
    let text = String::from_utf8(output.stdout).expect("UTF-8");
    let found: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    let panics = found["panics"].as_array().expect("an array");
    let pay = panics.iter().find(|it| it["function"] == "pay");
    let item = &pay.expect("pay")["example"]["arguments"][0]["value"];
    let item = item.as_str().expect("a text");
    assert!(item.starts_with("shop.order.Item {"), "{item}");
    let names = panics.iter().map(|it| it["function"].as_str().unwrap());
    assert!(names.clone().any(|it| it == "post.parcel.Item::is_large"));
    assert!(!text.contains('\u{1c0}'), "{text}");
}

/// The method of a trait without a default body has no code that can run.
#[test]
fn a_declared_method_is_not_in_the_list() {
    let source = "trait Limit[T] { fn most(n: Int) -> Int; }
struct Item { n: Int }
impl Limit[Item] { fn most(n: Int) -> Int { n } }
fn main() -> Int { Item::most(1) }
";
    let (code, text) = aic(&["check", "--show-panics"], source);
    assert_eq!(code, Some(0), "{text}");
    assert!(
        text.contains("panics: 2 functions ran, 0 did not"),
        "{text}"
    );
    assert!(!text.contains("'most'"), "{text}");
}
