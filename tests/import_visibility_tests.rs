//! A function by its bare name comes from the module that writes it, or from an
//! import of that module (#762). `docs/reference/modules.md` has the rule.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use liyana::diagnostics::{Confidence, Diagnostic, Severity};
use tempfile::TempDir;

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

const NEEDS_IMPORT: &str = "symbol 'price' is not available without an explicit import";
const PRICES: &str = "module a.p;\n\npub fn price() -> Int { 1 }\n\nfn secret() -> Int { 3 }\n";
const OTHER_PRICES: &str = "module a.q;\n\npub fn price() -> Int { 2 }\n";

/// A project with these files under `src/`.
fn project(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"shop\"\nmain = \"src/main.liy\"\n";
    write(dir.path(), "liyana.toml", manifest);
    for (file, source) in files {
        write(dir.path(), &format!("src/{file}"), source);
    }
    dir
}

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("folder")).expect("create folder");
    fs::write(path, text).expect("write file");
}

fn diagnostics(root: &Path, entry: &str) -> Vec<Diagnostic> {
    let entry = root.join(entry);
    let front = run_on_compiler_stack("imports", move || run_frontend(&entry));
    let front = front.expect("compiler thread").expect("frontend");
    let errors = front.diagnostics.into_iter();
    errors
        .filter(|it| matches!(it.severity, Severity::Error))
        .collect()
}

/// The errors of a program, as `FILE CODE message`.
fn errors(files: &[(&str, &str)]) -> Vec<String> {
    let dir = project(files);
    let shown = diagnostics(dir.path(), "src/main.liy")
        .into_iter()
        .map(|it| {
            let file = Path::new(&it.spans[0].file).file_name().expect("file");
            format!("{} {} {}", file.to_string_lossy(), it.code, it.message)
        });
    shown.collect()
}

fn aic(root: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(support::liyana());
    command.args(args).current_dir(root);
    command.output().expect("run aic")
}

fn printed(root: &Path) -> String {
    let output = aic(root, &["run", "src/main.liy"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Each way to write the name of a function, with `NAME` for the name.
const FORMS: &[&str] = &[
    "pub fn use_it() -> Int { NAME() }",
    "pub fn use_it() -> Int { run(NAME) }\nfn run(f: Fn() -> Int) -> Int { f() }",
    "pub struct Item { count: Int } invariant count < NAME()\npub fn use_it() -> Int { 0 }",
    "pub fn use_it() -> Int requires NAME() > 0 { 0 }",
    "pub fn use_it() -> Int { let f = |x: Int| -> Int { x + NAME() }; f(1) }",
    "pub struct Item { count: Int }\nimpl Item { fn all(self) -> Int { self.count * NAME() } }\npub fn use_it() -> Int { 0 }",
    "trait Sum[T] { fn sum(self: T) -> Int { NAME() } }\npub fn use_it() -> Int { 0 }",
];

#[test]
fn each_form_needs_the_import_in_each_module() {
    let hidden = "symbol 'a.p.secret' is private and not accessible from this module";
    for form in FORMS {
        for (name, message) in [("price", NEEDS_IMPORT), ("secret", hidden)] {
            let form = form.replace("NAME", name);
            // `a.r` imports `a.p`, so the program has the function.
            let user = "module a.r;\nimport a.p;\npub fn other() -> Int { price() }\n";
            let main = format!("import a.r;\n{form}\nfn main() -> Int {{ use_it() + other() }}\n");
            let in_main = errors(&[("main.liy", &main), ("a/p.liy", PRICES), ("a/r.liy", user)]);
            assert_eq!(in_main, [format!("main.liy E2102 {message}")], "{main}");

            let shop = format!("module a.shop;\n{form}\n");
            // The import in `main` does not count for the other module.
            let main = "import a.p;\nimport a.shop;\nfn main() -> Int { use_it() + price() }\n";
            let files = [
                ("main.liy", main),
                ("a/p.liy", PRICES),
                ("a/shop.liy", &shop),
            ];
            assert_eq!(
                errors(&files),
                [format!("shop.liy E2102 {message}")],
                "{shop}"
            );

            let shop = format!("module a.shop;\nimport a.p;\n{form}\n");
            let files = [
                ("main.liy", main),
                ("a/p.liy", PRICES),
                ("a/shop.liy", &shop),
            ];
            let expected: &[String] = match name {
                "price" => &[],
                _ => &[format!("shop.liy E2102 {message}")],
            };
            assert_eq!(errors(&files), expected, "{shop}");
        }
    }
}

#[test]
fn an_import_in_main_does_not_change_another_module() {
    let main = |import: &str| {
        format!(
            "import std.io;\nimport {import};\nimport a.shop;\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{ print_int(total()); 0 }}\n"
        )
    };
    let shop = "module a.shop;\npub fn total() -> Int { price() * 10 }\n";
    for import in ["a.p", "a.q"] {
        let main = main(import);
        let files = [
            ("main.liy", main.as_str()),
            ("a/p.liy", PRICES),
            ("a/q.liy", OTHER_PRICES),
            ("a/shop.liy", shop),
        ];
        assert_eq!(errors(&files), [format!("shop.liy E2102 {NEEDS_IMPORT}")]);
        let dir = project(&files);
        // The program and the module alone are both refused.
        for entry in ["src/main.liy", "src/a/shop.liy"] {
            assert_eq!(aic(dir.path(), &["check", entry]).status.code(), Some(1));
        }
        let with_import = shop.replace(";\npub", ";\nimport a.p;\npub");
        write(dir.path(), "src/a/shop.liy", &with_import);
        assert_eq!(printed(dir.path()), "10");
        let alone = aic(dir.path(), &["check", "src/a/shop.liy"]);
        assert_eq!(alone.status.code(), Some(0));
    }
}

#[test]
fn the_fix_goes_into_the_module_that_needs_the_import() {
    let main = "import std.io;\nimport a.p;\nimport a.shop;\nfn main() -> Int effects { io } capabilities { io } { print_int(total()); 0 }\n";
    let shop = "// The shop.\nmodule a.shop;\n\nfn run(f: Fn() -> Int) -> Int { f() }\n\npub fn total() -> Int { price() * 10 + run(price) }\n";
    let dir = project(&[
        ("main.liy", main),
        ("a/p.liy", PRICES),
        ("a/shop.liy", shop),
    ]);
    let fixed = aic(dir.path(), &["diag", "apply-fixes", "src/main.liy"]);
    assert_eq!(fixed.status.code(), Some(0));
    let read = |file: &str| fs::read_to_string(dir.path().join(file)).expect("read");
    assert_eq!(read("src/main.liy"), main);
    let expected = shop.replace("a.shop;\n", "a.shop;\nimport a.p;\n");
    assert_eq!(read("src/a/shop.liy"), expected);
    assert_eq!(printed(dir.path()), "11");
}

/// A name that is no call can be a variable with a wrong spelling.
#[test]
fn a_value_gets_a_sure_fix_only_where_a_function_is_expected() {
    let run = "fn run(f: Fn() -> Int) -> Int { f() }";
    for (body, similar, is_certain) in [
        ("run(price)", false, true),
        ("let f = price; f()", false, false),
        ("let prices = 1; prices + price", true, false),
    ] {
        let shop = format!("module a.shop;\n{run}\npub fn total() -> Int {{ {body} }}\n");
        let main = "import a.p;\nimport a.shop;\nfn main() -> Int { total() }\n";
        let dir = project(&[
            ("main.liy", main),
            ("a/p.liy", PRICES),
            ("a/shop.liy", &shop),
        ]);
        let found = diagnostics(dir.path(), "src/main.liy");
        let error = found.iter().find(|it| it.message == NEEDS_IMPORT);
        let error = error.unwrap_or_else(|| panic!("{found:#?}"));
        let has_similar = error.help[0] == "did you mean 'prices'?";
        assert_eq!(has_similar, similar, "{error:#?}");
        let fix = error.suggested_fixes.last().expect("fix");
        assert_eq!(fix.replacement.as_deref(), Some("import a.p;\n"));
        assert_eq!(fix.confidence == Confidence::Certain, is_certain, "{body}");
    }
}

#[test]
fn several_modules_with_the_name_leave_the_choice_to_the_author() {
    let main = "import a.p;\nimport a.q;\nimport a.shop;\nfn main() -> Int { total() }\n";
    let shop = "module a.shop;\npub fn total() -> Int { price() }\n";
    let files = [
        ("main.liy", main),
        ("a/p.liy", PRICES),
        ("a/q.liy", OTHER_PRICES),
        ("a/shop.liy", shop),
    ];
    let dir = project(&files);
    let found = diagnostics(dir.path(), "src/main.liy");
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].code, "E2102");
    assert_eq!(found[0].help, ["add `import a.p;` or `import a.q;`"]);
    assert!(found[0].suggested_fixes.is_empty());

    // With both imports the name is ambiguous, and a private function does not count.
    for (other, expected) in [
        (OTHER_PRICES, vec!["E2104"]),
        ("module a.q;\nfn price() -> Int { 2 }\n", vec![]),
    ] {
        write(dir.path(), "src/a/q.liy", other);
        for used in ["price()", "run(price)"] {
            let shop = format!("module a.shop;\nimport a.p;\nimport a.q;\nfn run(f: Fn() -> Int) -> Int {{ f() }}\npub fn total() -> Int {{ {used} }}\n");
            write(dir.path(), "src/a/shop.liy", &shop);
            write(
                dir.path(),
                "src/main.liy",
                "import a.shop;\nfn main() -> Int { total() }\n",
            );
            let codes: Vec<_> = diagnostics(dir.path(), "src/main.liy")
                .into_iter()
                .map(|it| it.code)
                .collect();
            assert_eq!(codes, expected, "{shop}");
        }
    }
}

/// A constant cannot use a function, with an import or without it.
#[test]
fn a_constant_gets_only_its_own_error() {
    for item in [
        "const LIMIT: Int = price();",
        "pub struct Item { pub count: Int = price() }",
    ] {
        let shop = format!("module a.shop;\n{item}\npub fn total() -> Int {{ 0 }}\n");
        let main = "import a.p;\nimport a.shop;\nfn main() -> Int { total() }\n";
        let found = errors(&[
            ("main.liy", main),
            ("a/p.liy", PRICES),
            ("a/shop.liy", &shop),
        ]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with("shop.liy E1287 "), "{found:?}");
    }
}

/// A function does not hide a constructor in a module that cannot use the function.
#[test]
fn a_function_out_of_reach_hides_no_constructor() {
    let other = "module a.p;\npub fn Dot(x: Int) -> Int { x }\npub fn Empty() -> Int { 1 }\npub fn Mark(x: Int) -> Int { x }\n";
    let shop = "module a.shop;\nenum Shape { Dot(Int), Empty }\nstruct Mark(Int);\nfn size(shape: Shape) -> Int { match shape { Dot(n) => n, Empty => 1 } }\npub fn total() -> Int {\n    let mark = Mark(4);\n    let dot = Dot(3);\n    let empty = Empty;\n    size(dot) + size(empty) + mark.0\n}\n";
    let main = "import std.io;\nimport a.p;\nimport a.shop;\nfn main() -> Int effects { io } capabilities { io } { print_int(total()); 0 }\n";
    let dir = project(&[("main.liy", main), ("a/p.liy", other), ("a/shop.liy", shop)]);
    assert_eq!(printed(dir.path()), "8");
}

/// What the compiler writes or calls itself needs no import from the user, and code of
/// another module keeps the names of its own module.
#[test]
fn calls_that_nobody_writes_need_no_import() {
    let tools = r#"module a.tools;

import std.io;
import std.json;
import std.traits;

fn hidden(n: Int) -> Int { n + 1 }

pub fn is_small(n: Int) -> Bool { n < 100 }

pub trait Score[T] {
    fn points(self: T) -> Int;
    fn doubled(self: T) -> Int requires is_small(1) { hidden(self.points()) * 2 }
}

pub fn twice[T: Score](value: T) -> Int requires is_small(2) { hidden(value.doubled()) }

#[derive(Eq, Ord, Hash, Clone, Debug, Serialize)]
pub struct Point { pub x: Int, pub y: Int } invariant is_small(x)

impl Display[Point] { fn display(self: Point) -> String { f"<{hidden(self.x)}>" } }

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }

pub struct Note { pub text: String }

impl Drop[Note] {
    fn drop(self: Note) -> () effects { io } capabilities { io } { close(self.text) }
}

fn close(text: String) -> () effects { io } capabilities { io } { println_str(text) }

pub fn show(point: Point) -> String {
    match point.to_json() { Ok(value) => value.raw, Err(_) => "" }
}
"#;
    let work = r#"module a.work;

import a.tools;
import std.vec;

pub struct Player { points: Int }

impl Score[Player] { fn points(self: Player) -> Int { self.points } }

pub fn run() -> String effects { io } capabilities { io } {
    let note = Note { text: "end" };
    let start = Point { x: 1, y: 2 };
    let next = Point { x: 2, y: 3 };
    let mut total = 0;
    for n in [1, 2, 3] { total += n; }
    for n in 0..3 { total += n; }
    if next == start || next < start { total = 0; }
    total += twice(Player { points: 4 }) + Player { points: 1 }.doubled();
    f"{next} {total} {show(next)}"
}
"#;
    let main = "import a.work;\nimport std.io;\nfn main() -> Int effects { io } capabilities { io } { println_str(run()); 0 }\n";
    let dir = project(&[
        ("main.liy", main),
        ("a/tools.liy", tools),
        ("a/work.liy", work),
    ]);
    assert_eq!(printed(dir.path()), "end\n<3> 24 {\"x\":2,\"y\":3}");
}

/// The methods of an `impl` that the resolver refused are checked in their own module.
#[test]
fn a_wrong_impl_gets_no_error_about_imports() {
    let shop = "module a.shop;\nfn own() -> Int { 1 }\nstruct Item { count: Int }\nimpl Missing[Item] { fn all(self: Item) -> Int { own() } }\npub fn total() -> Int { own() }\n";
    let main = "import a.shop;\nfn main() -> Int { total() }\n";
    let found = errors(&[("main.liy", main), ("a/shop.liy", shop)]);
    assert_eq!(
        found,
        ["shop.liy E1103 'Missing' is neither a trait nor a type"]
    );
}

/// `pub(crate)` ends at the package, with the import and without it.
#[test]
fn a_function_of_another_package_needs_pub_and_the_import() {
    let dir = project(&[
        (
            "main.liy",
            "import shop;\nimport dep.main;\nfn main() -> Int { total() }\n",
        ),
        ("shop.liy", ""),
    ]);
    let manifest = "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n\n[dependencies]\ndep = { path = \"dep\" }\n";
    write(dir.path(), "liyana.toml", manifest);
    write(
        dir.path(),
        "dep/liyana.toml",
        "[package]\nname = \"dep\"\nmain = \"src/main.liy\"\n",
    );
    write(
        dir.path(),
        "dep/src/main.liy",
        "module dep.main;\npub fn open() -> Int { closed() }\npub(crate) fn closed() -> Int { 1 }\n",
    );
    let closed = "symbol 'dep.main.closed' is `pub(crate)` in package 'dep' and not accessible from package 'app'";
    let no_import = "symbol 'open' is not available without an explicit import";
    for (import, name, expected) in [
        ("", "open", Some(no_import)),
        ("", "closed", Some(closed)),
        ("import dep.main;\n", "open", None),
        ("import dep.main;\n", "closed", Some(closed)),
    ] {
        let shop = format!("module shop;\n{import}pub fn total() -> Int {{ {name}() }}\n");
        write(dir.path(), "src/shop.liy", &shop);
        let found = diagnostics(dir.path(), "src/main.liy");
        let messages: Vec<_> = found.iter().map(|it| it.message.as_str()).collect();
        assert_eq!(messages, Vec::from_iter(expected), "{shop}");
        assert!(found.iter().all(|it| it.code == "E2102"));
    }
}
