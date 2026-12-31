//! `liyana check --trust`: what a program believes without a proof.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use jsonschema::JSONSchema;
use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

const SCHEMA: &str = include_str!("../docs/agent-tooling/schemas/trust-report.schema.json");
const EXAMPLE: &str = "examples/verify/trust_report.liy";

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("make the folder");
    fs::write(path, text).expect("write the file");
}

fn check(folder: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(support::liyana());
    let command = command.arg("check").args(args).current_dir(folder);
    command.output().expect("run aic")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The only program in the report of `input`, which must be as the schema says.
fn trust(folder: &Path, input: &str) -> Value {
    let out = check(folder, &[input, "--trust", "--json"]);
    let text = stdout(&out);
    let mut report: Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{error}: {text}{}", String::from_utf8_lossy(&out.stderr)));
    assert_schema(&report);
    assert_eq!(out.status.code(), Some(0), "{text}");
    let programs = report["programs"].as_array_mut().expect("programs");
    assert_eq!(programs.len(), 1, "{text}");
    programs.remove(0)
}

fn assert_schema(report: &Value) {
    let schema: Value = serde_json::from_str(SCHEMA).expect("the schema is JSON");
    let schema = JSONSchema::compile(&schema).expect("a schema");
    if let Err(errors) = schema.validate(report) {
        let errors: Vec<String> = errors
            .map(|error| format!("{}: {error}", error.instance_path))
            .collect();
        panic!("not as the schema says: {errors:#?}\n{report:#}");
    };
}

fn trust_of(text: &str) -> Value {
    let folder = tempdir().expect("a folder");
    write(folder.path(), "main.liy", text);
    trust(folder.path(), "main.liy")
}

/// `call main.liy:7:3 in f` for each use of the C function or the `unsafe fn` `key`.
fn uses(trust: &Value, list: &str, key: &str) -> Vec<String> {
    let mut entries = trust[list].as_array().expect("a list").iter();
    let entry = entries.find(|it| it["key"] == key);
    let entry = entry.unwrap_or_else(|| panic!("no {key}: {trust:#}"));
    let text = |it: &Value| it.as_str().expect("a text").to_string();
    let uses = entry["uses"].as_array().expect("uses").iter();
    uses.map(|it| {
        let (kind, file, inside) = (text(&it["kind"]), text(&it["file"]), text(&it["in"]));
        format!("{kind} {file}:{}:{} in {inside}", it["line"], it["column"])
    })
    .collect()
}

/// `overflow open main.liy:3 in f` for each place of the list.
fn places(trust: &Value, list: &str) -> Vec<String> {
    let text = |it: &Value| it.as_str().expect("a text").to_string();
    let places = trust[list].as_array().expect("a list").iter();
    places
        .map(|it| {
            let (kind, answer) = (text(&it["kind"]), text(&it["answer"]));
            let (file, inside) = (text(&it["file"]), text(&it["in"]));
            format!("{kind} {answer} {file}:{} in {inside}", it["line"])
        })
        .collect()
}

/// The package `app`, which uses the package `prices`. A module of `prices` that nothing
/// imports has a C function, too.
fn two_packages(own: &str, setting_of_prices: &str) -> TempDir {
    let folder = tempdir().expect("a folder");
    let root = folder.path();
    write(
        root,
        "app/liyana.toml",
        "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n\n[dependencies]\n\
         prices = { path = \"../prices\" }\n",
    );
    write(root, "app/src/main.liy", own);
    write(
        root,
        "prices/liyana.toml",
        &format!("[package]\nname = \"prices\"\nmain = \"src/prices.liy\"\n\n{setting_of_prices}"),
    );
    write(
        root,
        "prices/src/prices.liy",
        "module prices;\n\
         extern \"C\" fn labs(value: Int) -> Int effects { };\n\
         pub fn size(value: Int) -> Int { unsafe { labs(value) } }\n\
         #[may_panic(overflow, reason = \"prices are small\")]\n\
         pub fn sum(a: Int, b: Int) -> Int { a + b }\n\
         pub fn half(a: Int, b: Int) -> Int { a / b }\n",
    );
    write(
        root,
        "prices/src/hidden.liy",
        "module prices.hidden;\n\
         extern \"C\" fn llabs(value: Int) -> Int effects { };\n",
    );
    let lock = Command::new(support::liyana())
        .args(["lock", "app"])
        .current_dir(root)
        .output();
    assert!(lock.expect("run aic").status.success());
    folder
}

const USES_PRICES: &str = "module app;\n\
    import prices;\n\
    fn main() -> Int { prices.sum(prices.size(1), prices.half(4, 2)) }\n";

#[test]
fn the_report_names_each_c_function_and_each_use() {
    let trust = trust_of(
        "extern \"C\" fn labs(value: Int) -> Int effects { }\n\
         requires value > 0 requires value < 100 ensures result >= 0;\n\
         extern \"C\" fn getpid() -> Int32 effects { io };\n\
         extern \"C\" fn llabs(value: Int) -> Int effects { };\n\
         trait Size[T] { fn size(self: T) -> Int { unsafe { labs(4) } } }\n\
         struct Box1 { n: Int }\n\
         impl Size[Box1] { }\n\
         unsafe fn both(n: Int) -> Int { labs(n) + llabs(n) }\n\
         fn direct(n: Int) -> Int { unsafe { labs(n) } }\n\
         fn in_closure() -> Fn(Int) -> Int { |n: Int| -> Int { unsafe { labs(n) } } }\n\
         fn as_value(n: Int) -> Int { let f = unsafe { labs }; f(n) }\n\
         fn local(labs: Fn(Int) -> Int) -> Int { labs(3) }\n\
         fn calls_both() -> Int { unsafe { both(2) } }\n\
         fn main() -> Int { direct(1) + calls_both() }\n",
    );
    let labs = uses(&trust, "c_functions", "labs");
    let expected = [
        "call main.liy:5:52 in Size::size",
        "call main.liy:8:33 in both",
        "call main.liy:9:37 in direct",
        "call main.liy:10:64 in in_closure",
        "value main.liy:11:47 in as_value",
    ];
    assert_eq!(labs, expected, "{trust:#}");
    assert_eq!(uses(&trust, "c_functions", "getpid"), Vec::<String>::new());
    let both = uses(&trust, "unsafe_functions", "both");
    assert_eq!(both, ["call main.liy:13:35 in calls_both"]);

    let labs = &trust["c_functions"][0];
    assert_eq!(labs["requires"], json!(["value > 0", "value < 100"]));
    assert_eq!(labs["ensures"], json!(["result >= 0"]));
    assert_eq!(labs["abi"], "C");
    let getpid = &trust["c_functions"][1];
    assert_eq!(getpid["effects"], json!(["io"]));
    assert_eq!(getpid["requires"], json!([]));

    let blocks = trust["unsafe_blocks"].as_array().expect("blocks").iter();
    let blocks = blocks.map(|it| format!("{} {} {}", it["line"], it["in"], it["uses"]));
    assert_eq!(
        blocks.collect::<Vec<_>>(),
        [
            r#"5 "Size::size" ["labs"]"#,
            r#"9 "direct" ["labs"]"#,
            r#"10 "in_closure" ["labs"]"#,
            r#"11 "as_value" ["labs"]"#,
            r#"13 "calls_both" ["both"]"#,
        ]
    );
}

/// `--show-checks` and `--trust` have the same answers for the package.
#[test]
fn the_places_are_those_of_the_other_report() {
    let folder = tempdir().expect("a folder");
    let text = "import std.vec;\n\
        struct Pair { low: Int, high: Int } invariant low <= high\n\
        #[may_panic(overflow, reason = \"small numbers\")]\n\
        fn sum(a: Int, b: Int) -> Int { a + b }\n\
        fn pick(v: Vec[Int], i: Int) -> Int { v[i] / i }\n\
        fn needs(n: Int) -> Int requires n > 0 { n }\n\
        fn calls(n: Int) -> Int { let f = needs; f(n) + needs(n) }\n\
        fn count(v: Vec[Int]) -> Int { let mut n = 0; for x in v { if x > 1 { n += 1; }; }; n }\n\
        fn room(p: Pair) -> Bool ensures result { p.low <= p.high }\n";
    write(
        folder.path(),
        "main.liy",
        &format!("{text}fn main() -> Int {{ 0 }}\n"),
    );
    write(folder.path(), "library.liy", text);
    for (file, has_main) in [("main.liy", true), ("library.liy", false)] {
        let out = check(folder.path(), &[file, "--show-checks=all", "--json"]);
        let list: Value = serde_json::from_str(&stdout(&out)).expect("JSON");
        let mut expected = Vec::new();
        for function in list["programs"][0]["functions"]
            .as_array()
            .expect("functions")
        {
            for place in function["places"].as_array().expect("places") {
                let answer = place["answer"].as_str().expect("an answer");
                let is_proof = match answer {
                    "proved" | "not_reached" => true,
                    // Only a program without other code can count on the invariant.
                    "proved_with_invariant" => has_main,
                    _ => false,
                };
                if !is_proof {
                    let mut place = place.clone();
                    place["package"] = json!("");
                    place["in"] = function["key"].clone();
                    place["file"] = function["file"].clone();
                    expected.push(place);
                }
            }
        }
        let trust = trust(folder.path(), file);
        assert_eq!(trust["is_program"], has_main);
        let mut found = Vec::new();
        for name in ["accepted", "open"] {
            found.extend(trust[name].as_array().expect("a list").iter().cloned());
        }
        let by_place = |it: &Value| (it["line"].as_u64(), it["column"].as_u64(), it.to_string());
        expected.sort_by_key(by_place);
        found.sort_by_key(by_place);
        assert_eq!(found, expected);
        let accepted = places(&trust, "accepted");
        assert_eq!(accepted, [format!("overflow accepted {file}:4 in sum")]);
        assert_eq!(trust["accepted"][0]["reason"], "small numbers");
        let answers: Vec<_> = expected.iter().map(|it| it["answer"].to_string()).collect();
        assert!(answers.contains(&"\"counter\"".to_string()), "{answers:?}");
        let with_invariant = answers.contains(&"\"proved_with_invariant\"".to_string());
        assert_eq!(with_invariant, !has_main, "{answers:?}");
        // The counts are those of the other report as well.
        assert_eq!(
            trust["packages"][0]["places"],
            list["programs"][0]["counts"]
        );
    }
}

#[test]
fn other_packages_are_in_the_report() {
    let folder = two_packages(USES_PRICES, "");
    let trust = trust(folder.path(), "app/src/main.liy");
    assert_eq!(
        uses(&trust, "c_functions", "prices::labs"),
        ["call prices:src/prices.liy:3:43 in prices::size"]
    );
    // Nothing imports the module `prices.hidden`, so the program does not have its code.
    assert_eq!(trust["c_functions"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        places(&trust, "accepted"),
        ["overflow accepted prices:src/prices.liy:5 in prices::sum"]
    );
    let open = places(&trust, "open");
    assert!(
        open.iter().all(|it| it.contains("prices:src/prices.liy:6")) && !open.is_empty(),
        "{open:?}"
    );
    assert!(trust["open"]
        .as_array()
        .expect("open")
        .iter()
        .all(|it| it["package"] == "prices"));

    // The text counts the places of another package, and says where the list is.
    let text = stdout(&check(folder.path(), &["app/src/main.liy", "--trust"]));
    assert!(
        text.contains("checks at run time without a proof: 0\n"),
        "{text}"
    );
    assert!(text.contains("`--json` lists each of them"), "{text}");
    assert!(!text.contains("`a / b`"), "{text}");
    assert!(text.contains("reason: prices are small"), "{text}");
}

#[test]
fn the_report_names_the_packages_that_are_not_strict() {
    for (setting, panic, line) in [
        (
            "",
            Value::Null,
            "packages without `panic = \"deny\"`: 1 (prices)",
        ),
        (
            "[checks]\npanic = \"warn\"\n",
            json!("warn"),
            "packages without `panic = \"deny\"`: 1 (prices)",
        ),
        (
            "[checks]\npanic = \"deny\"\n",
            json!("deny"),
            "packages without `panic = \"deny\"`: 0",
        ),
    ] {
        let folder = two_packages(USES_PRICES, setting);
        let trust = trust(folder.path(), "app/src/main.liy");
        let packages = trust["packages"].as_array().expect("packages").iter();
        let packages: Vec<_> = packages
            .map(|it| (it["name"].clone(), it["role"].clone(), it["panic"].clone()))
            .collect();
        let expected = [
            (json!("app"), json!("program"), Value::Null),
            (json!("prices"), json!("dependency"), panic),
            (json!("std"), json!("std"), Value::Null),
        ];
        assert_eq!(packages, expected);
        let text = stdout(&check(folder.path(), &["app/src/main.liy", "--trust"]));
        assert!(text.contains(line), "{text}");
    }
}

/// `std` has thousands of places. The report has only their numbers.
#[test]
fn std_is_only_counted() {
    let trust = trust_of(
        "import std.io;\nimport std.vec;\n\
         fn main() -> Int effects { io } capabilities { io } { print_int([1].len()); 0 }\n",
    );
    let std = trust["packages"].as_array().expect("packages").last();
    let std = std.expect("std");
    assert_eq!(std["name"], "std");
    assert!(
        std["places"]["overflow"]["proved"].as_u64() > Some(0),
        "{std:#}"
    );
    // All code of `std` is a part of the compiler or written in Liyana.
    for kind in ["c_functions", "unsafe_functions", "unsafe_blocks"] {
        assert_eq!(std[kind], 0, "{kind}");
    }
    assert_eq!(places(&trust, "open"), Vec::<String>::new());
}

#[test]
fn the_report_counts_the_functions_of_the_runtime_that_a_program_reaches() {
    let modules = |text: &str| trust_of(text)["intrinsics"]["modules"].clone();
    assert_eq!(modules("fn main() -> Int { 0 }\n"), json!({}));
    let text = "import std.io;\nimport std.string;\n\
        fn shout(s: String) -> () effects { io } capabilities { io } { print_str(to_upper(s)) }\n";
    let main = "fn main() -> Int effects { io } capabilities { io }";
    let used = modules(&format!("{text}{main} {{ shout(\"a\"); 0 }}\n"));
    assert!(used["std.io"].as_u64() >= Some(1), "{used}");
    assert!(used["std.string"].as_u64() >= Some(1), "{used}");
    // An import alone reaches nothing.
    assert_eq!(modules(&format!("{text}{main} {{ 0 }}\n")), json!({}));
    // Another program can call each function of a package without `main`. A generic one has no
    // code before.
    let library = trust_of(&format!(
        "{text}fn twice[T](value: T, next: Fn(T) -> T) -> T {{ next(next(value)) }}\n"
    ));
    assert_eq!(library["is_program"], false);
    assert_eq!(library["intrinsics"]["modules"], used);
    assert_eq!(library["intrinsics"]["not_counted"], json!(["twice"]));
}

#[test]
fn the_functions_for_tests_are_only_counted() {
    let trust = trust_of(
        "extern \"C\" fn labs(value: Int) -> Int effects { };\n\
         #[test]\nfn it_works() -> () { let n = unsafe { labs(1) }; () }\n\
         fn main() -> Int { 0 }\n",
    );
    assert_eq!(trust["tests_left_out"], 1);
    assert_eq!(uses(&trust, "c_functions", "labs"), Vec::<String>::new());
    assert_eq!(trust["unsafe_blocks"], json!([]));
}

/// No order, path or answer depends on the computer. `examples/agent/protocol_trust.json` is
/// the output for the example in this repository.
#[test]
fn the_report_is_the_same_in_each_folder() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = fs::read_to_string(root.join(EXAMPLE)).expect("the example");
    let folders = [tempdir().expect("a folder"), tempdir().expect("a folder")];
    let outputs = folders.each_ref().map(|folder| {
        write(folder.path(), "trust_report.liy", &text);
        [
            vec!["trust_report.liy", "--trust"],
            vec!["trust_report.liy", "--trust", "--json"],
        ]
        .map(|args| stdout(&check(folder.path(), &args)))
    });
    assert_eq!(outputs[0], outputs[1]);
    let stored = fs::read_to_string(root.join("examples/agent/protocol_trust.json"));
    let stored = stored.expect("the stored output");
    assert_eq!(
        outputs[0][1], stored,
        "write the new output to protocol_trust.json"
    );
    let folder = folders[0].path().to_string_lossy().into_owned();
    assert!(outputs[0].iter().all(|it| !it.contains(&folder)));

    // A program with a dependency has no path either, and a warning has the name of its file.
    let reports = [(); 2].map(|()| {
        let text = USES_PRICES.replace("{ prices", "{ let unused = 1; prices");
        let folder = two_packages(&text, "");
        let output = stdout(&check(folder.path(), &["app", "--trust", "--json"]));
        let name = folder.path().file_name().expect("a name").to_string_lossy();
        assert!(!output.contains(&*name), "{output}");
        output
    });
    assert_eq!(reports[0], reports[1]);
    assert!(reports[0].contains("E6006"), "{}", reports[0]);
}

#[test]
fn the_reference_shows_the_real_output() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = stdout(&check(root, &[EXAMPLE, "--trust"]));
    // The notes about the contracts come first.
    let report = &output[output.find("trust:").expect("the report")..];
    let page = fs::read_to_string(root.join("docs/reference/contracts.md")).expect("the page");
    let shown = format!("$ liyana check {EXAMPLE} --trust\n{report}```\n");
    assert!(page.contains(&shown), "the page does not have:\n{shown}");
}

#[test]
fn a_program_with_errors_has_no_report() {
    let folder = tempdir().expect("a folder");
    write(folder.path(), "main.liy", "fn main() -> Int { missing }\n");
    let out = check(folder.path(), &["main.liy", "--trust", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let report: Value = serde_json::from_str(&stdout(&out)).expect("JSON");
    assert_schema(&report);
    assert_eq!(report["ok"], false);
    assert_eq!(report["programs"], Value::Null);
    assert_eq!(report["diagnostics"][0]["spans"][0]["file"], "main.liy");
    let out = check(folder.path(), &["main.liy", "--trust"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stdout(&out).contains("trust: not computed"));
}

/// A strict package with an open place is an error of `liyana check`. This report only shows it.
#[test]
fn an_open_place_is_no_error() {
    let folder = tempdir().expect("a folder");
    let manifest =
        "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n\n[checks]\npanic = \"deny\"\n";
    write(folder.path(), "liyana.toml", manifest);
    write(
        folder.path(),
        "src/main.liy",
        "module app;\nfn sum(a: Int, b: Int) -> Int { a + b }\nfn main() -> Int { sum(1, 2) }\n",
    );
    assert_eq!(check(folder.path(), &["."]).status.code(), Some(1));
    let trust = trust(folder.path(), ".");
    assert_eq!(trust["packages"][0]["panic"], "deny");
    assert_eq!(
        places(&trust, "open"),
        ["overflow open src/main.liy:2 in app::sum"]
    );
}

#[test]
fn the_report_does_not_go_with_other_reports() {
    let folder = tempdir().expect("a folder");
    write(folder.path(), "main.liy", "fn main() -> Int { 0 }\n");
    for other in [
        "--sarif",
        "--show-holes",
        "--report-shares",
        "--show-panics",
        "--show-checks",
        "--report-ownership",
    ] {
        let out = check(folder.path(), &["main.liy", "--trust", other]);
        assert_eq!(out.status.code(), Some(2), "{other}");
    }
}
