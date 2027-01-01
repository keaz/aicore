//! `[checks] panic = "deny"` and `"warn"` in `liyana.toml`, and `#[may_panic(..)]`.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

const NO_SETTING: &str = "[package]\nname = \"shop\"\nmain = \"src/main.liy\"\n";
const DENY: &str =
    "[package]\nname = \"shop\"\nmain = \"src/main.liy\"\n\n[checks]\npanic = \"deny\"\n";
const WARN: &str =
    "[package]\nname = \"shop\"\nmain = \"src/main.liy\"\n\n[checks]\npanic = \"warn\"\n";

/// The kind of the place, the function with it, and the condition that is missing. The
/// function has no other open place.
const OPEN: [(&str, &str, &str); 7] = [
    (
        "overflow",
        "fn f(a: Int) -> Int { a + 1 }",
        "a + 1 <= 9223372036854775807",
    ),
    ("index", "fn f(v: Vec[Int]) -> Int { v[0] }", "0 < v.len()"),
    ("division", "fn f(a: Int) -> Int { 7 / a }", "a != 0"),
    ("shift", "fn f(a: Int) -> Int { 1 << a }", "a < 64"),
    ("requires", "fn f(a: Int) -> Int { half(a) }", "n >= 0"),
    (
        "ensures",
        // `liyana check` runs a function without effects, and would find the broken clause.
        "fn f(a: Int) -> Int effects { io } capabilities { io } ensures result > 0 \
         { print_int(a); a }",
        "result > 0",
    ),
    ("invariant", "fn f(a: Int) -> Port { Port(a) }", "self > 0"),
];

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("make the folder");
    fs::write(path, text).expect("write the file");
}

/// A package with `code`, a function `half` with a clause, and a type `Port` with a condition.
fn package(manifest: &str, code: &str) -> TempDir {
    let folder = tempdir().expect("a folder");
    write(folder.path(), "liyana.toml", manifest);
    let text = format!(
        "import std.io;\nimport std.vec;\n\ntype Port = Int where self > 0;\n\n\
         unsafe fn half(n: Int) -> Int requires n >= 0 {{ n / 2 }}\n\n{code}\n"
    );
    write(folder.path(), "src/main.liy", &text);
    folder
}

fn aic(folder: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(support::liyana());
    command.args(args).current_dir(folder);
    command.output().expect("run aic")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The diagnostics about panics of `liyana check` for the package, and whether it passes.
fn found(folder: &Path) -> (Vec<Value>, bool) {
    let out = aic(folder, &["check", ".", "--json"]);
    let all: Vec<Value> = serde_json::from_slice(&out.stdout).expect("JSON");
    let is_about_panics = |it: &Value| {
        let code = it["code"].as_str().expect("a code");
        ["E4021", "E4022", "E4023", "E4024"].contains(&code)
    };
    let errors: Vec<_> = all.iter().filter(|it| it["severity"] == "error").collect();
    assert!(errors.iter().all(|it| is_about_panics(it)), "{errors:#?}");
    assert_eq!(errors.is_empty(), out.status.success());
    let passes = errors.is_empty();
    (all.into_iter().filter(is_about_panics).collect(), passes)
}

fn codes(found: &[Value]) -> Vec<&str> {
    let codes = found.iter().map(|it| it["code"].as_str().expect("a code"));
    codes.collect()
}

fn show_checks(folder: &Path) -> (Value, bool) {
    let out = aic(folder, &["check", ".", "--show-checks", "--json"]);
    let report = serde_json::from_slice(&out.stdout).expect("JSON");
    (report, out.status.success())
}

/// `half` is an `unsafe fn`, so its caller needs `unsafe`.
fn with_main(function: &str) -> String {
    let function = function.replace("half(a)", "unsafe { half(a) }");
    format!("{function}\n\nfn main() -> Int {{ 0 }}")
}

#[test]
fn each_kind_of_open_place_is_an_error() {
    for (kind, function, missing) in OPEN {
        let folder = package(DENY, &with_main(function));
        let (found, passes) = found(folder.path());
        assert!(!passes, "{kind}");
        let [error] = &found[..] else {
            panic!("{kind}: {found:#?}");
        };
        assert_eq!(error["code"], "E4021", "{kind}");
        let label = error["spans"][0]["label"].as_str().expect("a label");
        assert!(label.contains(missing), "{kind}: {label}");
        let help = error["help"].to_string();
        assert!(help.contains("the compiler knows"), "{kind}: {help}");
        assert!(help.contains(&format!("may_panic({kind}, ")), "{help}");
        assert!(!help.contains("wrapping_"), "{help}");

        // The same source has no message without the key.
        write(folder.path(), "liyana.toml", NO_SETTING);
        let (found, passes) = self::found(folder.path());
        assert!(passes && found.is_empty(), "{kind}: {found:#?}");
    }
}

#[test]
fn an_accepted_place_has_a_reason_and_a_place() {
    for (kind, function, _) in OPEN {
        let accepted = format!("#[may_panic({kind}, reason = \"never\")]\n{function}");
        let folder = package(DENY, &with_main(&accepted));
        let (found, passes) = found(folder.path());
        assert!(passes && found.is_empty(), "{kind}: {found:#?}");
        let (report, ok) = show_checks(folder.path());
        assert!(ok);
        let program = &report["programs"][0];
        assert_eq!(program["counts"][kind]["accepted"], 1, "{program:#}");
        let place = &program["functions"][0]["places"][0];
        assert_eq!(place["answer"], "accepted");
        assert_eq!(place["reason"], "never");
    }
    // The attribute is for one kind, and only for places without a proof.
    let two = "#[may_panic(index, reason = \"never\")]\nfn f(a: Int) -> Int { a + 1 }";
    let (found, passes) = found(package(DENY, &with_main(two)).path());
    assert!(!passes);
    assert_eq!(codes(&found), ["E4023", "E4021"]);
    assert_eq!(found[0]["severity"], "warning");
    let proved = "#[may_panic(index, reason = \"never\")]\nfn f() -> Int { [1][0] }";
    let (found, passes) = self::found(package(DENY, &with_main(proved)).path());
    assert!(passes);
    assert_eq!(codes(&found), ["E4023"]);
}

#[test]
fn a_wrong_attribute_is_an_error_also_without_the_key() {
    let of_function = [
        "may_panic",
        "may_panic(overflow)",
        "may_panic(overflow, reason = \" \")",
        "may_panic(overflow, why = \"small\")",
        "may_panic(reason = \"small\")",
        "may_panic(overflo, reason = \"small\")",
        "may_panic(panic, reason = \"small\")",
        "may_panic(overflow, index, reason = \"small\")",
    ];
    let cases = of_function.map(|it| format!("#[{it}] fn f(a: Int) -> Int {{ a + 1 }}"));
    let twice = "#[may_panic(index, reason = \"a\")] #[may_panic(index, reason = \"b\")] \
                 fn f(v: Vec[Int]) -> Int { v[0] }";
    let of_struct = "#[may_panic(index, reason = \"a\")] struct Empty {}";
    let of_trait = "trait T[A] { #[may_panic(index, reason = \"a\")] fn f(self: Self) -> Int; }";
    let others = [twice, of_struct, of_trait].map(str::to_string);
    for code in cases.into_iter().chain(others) {
        let folder = package(NO_SETTING, &with_main(&code));
        let (found, passes) = found(folder.path());
        assert!(!passes, "{code}");
        assert_eq!(codes(&found), ["E4022"], "{code}");
    }
}

#[test]
fn warn_gives_the_places_and_their_number() {
    let code = "fn f(a: Int, v: Vec[Int]) -> Int { v[a] + a }";
    let folder = package(WARN, &with_main(code));
    let (found, passes) = found(folder.path());
    assert!(passes);
    assert_eq!(codes(&found), ["E4024", "E4021", "E4021"]);
    assert!(found.iter().all(|it| it["severity"] == "warning"));
    assert_eq!(
        found[0]["message"],
        "`src/main.liy` and its modules have 2 places that can stop the program: 1 overflow, \
         1 index"
    );
}

#[test]
fn a_panic_a_counter_and_a_test_are_allowed() {
    let code = "fn f(a: Int) -> Int effects { panic } {\n    let mut found = 0;\n    \
                while a > 3 invariant true { found += 1; if found > 9 { panic(\"large\"); }; };\n    \
                found\n}\n\n#[test]\nfn t(){ let v = [1]; if v[f(1)] != 1 { panic(\"wrong\"); }; }\n\n\
                extern \"C\" fn abs(n: Int32) -> Int32 effects {} ensures result >= 0i32;\n\n\
                fn small(a: Int) -> () effects { panic } { assert(a < 9); }\n\n\
                fn both(a: Int) -> () effects { panic } { small(a); f(a); }\n\n\
                fn main() -> Int { 0 }";
    let folder = package(DENY, code);
    let file = folder.path().join("src/main.liy");
    let text = fs::read_to_string(&file).expect("read the program");
    fs::write(&file, format!("import std.testing;\n{text}")).expect("write the program");
    // A helper function in a test file can stop, as each test can.
    let test = "import std.testing;\n\nfn add(a: Int, b: Int) -> Int { a + b }\n\n#[test]\n\
                fn t() { assert_eq(add(1, 2), 3); }\n";
    write(folder.path(), "tests/add_test.liy", test);
    let (found, passes) = found(folder.path());
    assert!(passes && found.is_empty(), "{found:#?}");
    let out = aic(folder.path(), &["check", "tests/add_test.liy"]);
    assert!(out.status.success(), "{}", stdout(&out));
    let (report, _) = show_checks(folder.path());
    // `assert` has the effect `panic`. The place of a function of the package is in it.
    assert_eq!(report["programs"][0]["counts"]["panic"]["open"], 2);
}

const CURSOR: &str =
    "struct Cursor { items: Vec[Int], at: Int } invariant 0 <= at && at < items.len()\n\n\
                      pub fn current(cursor: Cursor) -> Int { cursor.items[cursor.at] }";

/// The proof counts on the invariant of a struct from other code. Only a program knows that no
/// other code breaks it.
#[test]
fn a_proof_with_an_invariant_is_only_for_a_program() {
    let folder = package(DENY, CURSOR);
    let (found, passes) = found(folder.path());
    assert!(!passes);
    assert_eq!(codes(&found), ["E4021"]);
    assert_eq!(
        found[0]["spans"][0]["label"],
        "proved only while the invariant of `Cursor` is true"
    );
    let help = found[0]["help"].to_string();
    assert!(
        help.contains("compare the values in this function"),
        "{help}"
    );

    let folder = package(DENY, &with_main(CURSOR));
    let (found, passes) = self::found(folder.path());
    assert!(passes && found.is_empty(), "{found:#?}");
    let out = aic(folder.path(), &["check", ".", "--show-checks"]);
    let line =
        "a proof with an invariant is only for this program, and not for others that use shop";
    assert!(stdout(&out).contains(line), "{}", stdout(&out));
    let built = aic(folder.path(), &["build", "src/main.liy", "-o", "shop"]);
    assert!(built.status.success(), "{}", stdout(&built));
    let args = ["build", "src/main.liy", "--artifact", "lib", "-o", "shop.a"];
    let built = aic(folder.path(), &args);
    assert!(!built.status.success());
    assert!(
        stdout(&built).contains("error[E4021]"),
        "{}",
        stdout(&built)
    );
}

/// The setting is about the code of the package itself.
#[test]
fn a_dependency_keeps_its_own_setting() {
    let open = "fn half(n: Int) -> Int { n * 2 }";
    for (own, other) in [("deny", None), ("", Some("deny"))] {
        let folder = tempdir().expect("a folder");
        let root = folder.path();
        let checks = |panic: &str| match panic {
            "" => String::new(),
            panic => format!("[checks]\npanic = \"{panic}\"\n"),
        };
        let app = format!(
            "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n\n[dependencies]\n\
             prices = {{ path = \"../prices\" }}\n\n{}",
            checks(own)
        );
        write(root, "app/liyana.toml", &app);
        let main = "module app.main;\nimport prices.main;\n\nfn main() -> Int { main.half(4) }\n";
        write(root, "app/src/main.liy", main);
        let prices = format!(
            "[package]\nname = \"prices\"\nmain = \"src/main.liy\"\n\n{}",
            checks(other.unwrap_or(""))
        );
        write(root, "prices/liyana.toml", &prices);
        write(
            root,
            "prices/src/main.liy",
            &format!("module prices.main;\n\npub {open}\n"),
        );

        let (found, passes) = found(&root.join("app"));
        assert!(passes && found.is_empty(), "{found:#?}");
        let (report, ok) = show_checks(&root.join("app"));
        assert!(ok);
        let setting = &report["programs"][0]["setting"];
        let (_, passes) = self::found(&root.join("prices"));
        assert_eq!(passes, other.is_none());
        match own {
            "" => assert_eq!(*setting, Value::Null),
            _ => assert_eq!(
                *setting,
                json!({
                    "panic": "deny",
                    "is_program": true,
                    "refused": 0,
                    "dependencies_that_can_stop": ["prices"],
                    "dependencies_with_lost_proofs": [],
                })
            ),
        }
    }
}

/// `--show-checks` helps to close the places, so it gives the list and not the errors.
#[test]
fn the_list_has_the_refused_places() {
    let folder = package(DENY, &with_main("fn f(a: Int) -> Int { a + 1 }"));
    let (report, ok) = show_checks(folder.path());
    assert!(!ok);
    assert_eq!(report["ok"], false);
    let diagnostics = report["diagnostics"].as_array().expect("diagnostics");
    assert!(diagnostics.iter().all(|it| it["code"] != "E4021"));
    assert_eq!(report["programs"][0]["setting"]["refused"], 1);
    let out = aic(folder.path(), &["check", ".", "--show-checks"]);
    let line = "shop has `panic = \"deny\"`, which does not allow 1 place\n";
    assert!(stdout(&out).contains(line), "{}", stdout(&out));
}

#[test]
fn a_build_and_a_run_refuse_an_open_place() {
    let folder = package(DENY, &with_main("fn f(a: Int) -> Int { a + 1 }"));
    for args in [
        &["build", "src/main.liy", "-o", "shop"][..],
        &["run", "src/main.liy"],
    ] {
        let out = aic(folder.path(), args);
        assert!(!out.status.success(), "{args:?}");
        assert!(stdout(&out).contains("error[E4021]"), "{}", stdout(&out));
    }
    assert!(!folder.path().join("shop").exists());
}

/// The computer of a user can have `z3` or not.
#[test]
fn the_answers_need_no_solver() {
    let code =
        "fn f(a: Int, v: Vec[Int]) -> Int { if a > 0 && a < v.len() { v[a] / a } else { v[0] } }";
    let folder = package(DENY, &with_main(code));
    let with = aic(folder.path(), &["check", ".", "--json"]);
    let without = Command::new(support::liyana())
        .args(["check", ".", "--json"])
        .current_dir(folder.path())
        .env("PATH", folder.path())
        .output()
        .expect("run aic");
    assert!(stdout(&with).contains("E4021"));
    assert_eq!(stdout(&with), stdout(&without));
}

#[test]
fn a_wrong_value_of_the_key_is_an_error() {
    let manifest = DENY.replace("\"deny\"", "\"forbid\"");
    let folder = package(&manifest, &with_main("fn f() -> Int { 1 }"));
    let out = aic(folder.path(), &["check", "."]);
    assert!(!out.status.success());
    let text = stdout(&out);
    assert!(
        text.contains("error[E2128]") && text.contains("`forbid` is no value of `panic`"),
        "{text}"
    );
}

#[test]
fn the_semantic_diff_shows_a_new_accepted_place() {
    let folder = tempdir().expect("a folder");
    let function = "fn f(a: Int) -> Int { a + 1 }\n";
    let accepted = format!("#[may_panic(overflow, reason = \"a page is small\")]\n{function}");
    write(folder.path(), "old.liy", function);
    write(folder.path(), "new.liy", &accepted);
    let args = [
        "diff",
        "--semantic",
        "old.liy",
        "new.liy",
        "--fail-on-breaking",
    ];
    let out = aic(folder.path(), &args);
    assert!(out.status.success());
    let report: Value = serde_json::from_slice(&out.stdout).expect("JSON");
    let change = &report["changes"][0];
    assert_eq!(change["kind"], "accepted_places_changed");
    assert_eq!(change["breaking"], false);
    assert_eq!(
        change["detail"]["added"],
        json!(["overflow: a page is small"])
    );
}

/// The package `cursors` is strict and has a `main` function, so its own check counts on the
/// invariant of `Cursor`. A program that uses it can break the invariant.
#[test]
fn a_program_that_breaks_an_invariant_loses_the_proofs_of_a_dependency() {
    let folder = tempdir().expect("a folder");
    let root = folder.path();
    let strict = "main = \"src/main.liy\"\n\n[checks]\npanic = \"deny\"\n";
    let cursors = format!("[package]\nname = \"cursors\"\n{strict}");
    write(root, "cursors/liyana.toml", &cursors);
    let cursor = CURSOR.replace("{ items:", "{ pub items:");
    let cursor = cursor.replace(", at:", ", pub at:");
    write(
        root,
        "cursors/src/cursor.liy",
        &format!("module cursors.cursor;\nimport std.vec;\n\npub {cursor}\n"),
    );
    let main =
        "module cursors.main;\nimport cursors.cursor;\nimport std.vec;\n\nfn main() -> Int {\n    \
                cursor.current(cursor.Cursor { items: [7], at: 0 })\n}\n";
    write(root, "cursors/src/main.liy", main);
    let (own, passes) = found(&root.join("cursors"));
    assert!(passes && own.is_empty(), "{own:#?}");

    let app = format!(
        "[package]\nname = \"app\"\n{strict}\n[dependencies]\n\
         cursors = {{ path = \"../cursors\" }}\n"
    );
    write(root, "app/liyana.toml", &app);
    let call = "fn first() -> Int { cursor.current(cursor.Cursor { items: [7], at: 0 }) }\n";
    let drops = "trait Drop[T] { fn drop(self: T) -> (); }\n\
                 struct Reader { cursor: cursor.Cursor }\n\
                 impl Drop[Reader] { fn drop(self: Reader) -> () { () } }\n";
    let opens = "fn open(lock: Mutex[Int]) -> () effects { concurrency } \
                 { let _ = concurrent.clear_panic(lock); }\n";
    let main = "fn main() -> Int { first() }\n";
    for (code, lost) in [
        (format!("{call}{main}"), false),
        (format!("{call}{drops}{main}"), true),
        (format!("{call}{opens}{main}"), true),
        // Nobody knows the programs that use a package without `main`.
        (format!("pub {call}"), true),
    ] {
        let text = format!("module app.main;\nimport cursors.cursor;\nimport std.concurrent;\nimport std.vec;\n{code}");
        write(root, "app/src/main.liy", &text);
        let (found, passes) = found(&root.join("app"));
        assert!(passes, "{code}: {found:#?}");
        let (report, ok) = show_checks(&root.join("app"));
        assert!(ok, "{code}");
        let setting = &report["programs"][0]["setting"];
        let expected = if lost { json!(["cursors"]) } else { json!([]) };
        assert_eq!(setting["dependencies_with_lost_proofs"], expected, "{code}");
        assert_eq!(setting["dependencies_that_can_stop"], json!([]), "{code}");
    }
    let out = aic(&root.join("app"), &["check", ".", "--show-checks"]);
    let line = "packages with a proof that a program with this package can break: cursors";
    assert!(stdout(&out).contains(line), "{}", stdout(&out));
}
