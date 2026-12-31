//! `effect db;`: which declaration a name in `effects { .. }` stands for, who can
//! name it, and what the tools do with it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use liyana::diagnostics::Diagnostic;
use liyana::driver::FrontendOptions;
use liyana::unused_analysis::analyze_unused_warnings;
use serde_json::Value;
use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::{run_frontend, run_frontend_with_options, run_on_compiler_stack};
use support::library::formatter::format_source;

/// A project with the modules `files`, such as `("app.storage", source)`. The
/// entry is the module `app.main`. The `module` lines are added.
fn project(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"app\"\nmain = \"src/app/main.liy\"\n";
    write(&dir.path().join("liyana.toml"), manifest);
    for (module, source) in files {
        let file = format!("src/{}.liy", module.replace('.', "/"));
        write(
            &dir.path().join(file),
            &format!("module {module};\n{source}"),
        );
    }
    let entry = dir.path().join("src/app/main.liy");
    (dir, entry)
}

fn write(file: &Path, text: &str) {
    std::fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
    std::fs::write(file, text).expect("write file");
}

fn check(entry: PathBuf) -> Vec<Diagnostic> {
    let front = run_on_compiler_stack("user effects", move || run_frontend(&entry));
    let front = front.expect("start the checker").expect("run the checker");
    front.diagnostics
}

fn diagnostics(files: &[(&str, &str)]) -> Vec<Diagnostic> {
    let (_dir, entry) = project(files);
    check(entry)
}

/// The codes and messages for a program of one file.
fn messages(source: &str) -> Vec<String> {
    let found = diagnostics(&[("app.main", source)]).into_iter();
    found
        .map(|it| format!("{} {}", it.code, it.message))
        .collect()
}

fn aic(args: &[&str]) -> Output {
    let mut command = Command::new(support::liyana());
    command.args(args).output().expect("run aic")
}

fn json(args: &[&str]) -> Value {
    let output = aic(args);
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        let stderr = String::from_utf8_lossy(&output.stderr);
        panic!("{args:?}: {error}; stderr={stderr}")
    })
}

const STORAGE: (&str, &str) = (
    "app.storage",
    "\n/// Reads or changes the order database.\npub effect db;\n\
     pub fn orders() -> Int effects { db } capabilities { db } { 40 }\n",
);

const BILLING: (&str, &str) = (
    "app.billing",
    "\n/// The invoices.\npub effect db;\n\
     pub fn invoices() -> Int effects { db } capabilities { db } { 2 }\n",
);

#[test]
fn a_program_declares_an_effect_and_a_caller_names_it() {
    let main = "import app.storage;\n\
                fn total() -> Int effects { db } capabilities { db } { orders() }\n\
                fn main() -> Int effects { db } capabilities { db } { total() }\n";
    assert_eq!(diagnostics(&[STORAGE, ("app.main", main)]), []);

    // Without the effect it is an error like for one of the language, and the
    // own name does not include another one.
    let source = "effect db;\neffect cache;\n\
                  fn read() -> Int effects { db } capabilities { db } { 1 }\n\
                  fn quiet() -> Int { read() }\n\
                  fn other() -> Int effects { cache } capabilities { cache } { read() }\n\
                  fn powerless() -> Int effects { db } { read() }\n\
                  fn main() -> Int { 0 }\n";
    let found = messages(source);
    let has = |text: &str| assert!(found.iter().any(|it| it == text), "{text}: {found:#?}");
    has("E2001 function 'quiet' uses undeclared effects: db");
    has("E2001 function 'other' uses undeclared effects: db");
    has("E2009 function 'powerless' requires capability 'db' via call path app.main::powerless -> app.main::read");
}

#[test]
fn a_declaration_has_a_name_and_nothing_else() {
    let rest = "\nstruct effect { effect: Int }\nfn main() -> Int { 0 }\n";
    for (line, message) in [
        (
            "effect db = net;",
            "the effect `db` cannot include other effects",
        ),
        (
            "effect db: net;",
            "the effect `db` cannot include other effects",
        ),
        ("effect db { read; }", "the effect `db` cannot have a body"),
        (
            "effect db[T];",
            "the effect `db` cannot have type parameters",
        ),
        (
            "effect db, cache;",
            "expected ';': a declaration has one effect",
        ),
        (
            "effect app.db;",
            "expected ';': an effect is declared with its name only",
        ),
        ("effect;", "expected a name after `effect`"),
        ("pub effect db", "expected ';' after `effect db`"),
    ] {
        let found = messages(&format!("{line}{rest}"));
        assert_eq!(found, [format!("E2021 {message}")], "{line}");
    }

    let (_dir, entry) = project(&[("app.main", "effect db\nfn main() -> Int { 0 }\n")]);
    let file = entry.to_string_lossy();
    aic(&["diag", "apply-fixes", &file, "--json"]);
    let text = std::fs::read_to_string(&entry).expect("read");
    assert_eq!(
        text,
        "module app.main;\neffect db;\nfn main() -> Int { 0 }\n"
    );
}

#[test]
fn the_formatter_sorts_effects_by_name_and_then_by_module() {
    let source = "module app.main;\n\n/// The database.\npub(crate)   effect db ;\n\n\
                  effect cache;\n\n\
                  fn f() -> Int effects { storage.db, io, app.billing.db } capabilities { io, cache } {\n    0\n}\n";
    let printed = format_source(source, "main.liy").expect("format");
    assert_eq!(
        printed,
        "module app.main;\n\n/// The database.\npub(crate) effect db;\n\neffect cache;\n\n\
         fn f() -> Int effects { app.billing.db, storage.db, io } capabilities { cache, io } {\n    0\n}\n"
    );
    assert_eq!(
        format_source(&printed, "main.liy").expect("format"),
        printed
    );
}

#[test]
fn equal_names_in_two_modules_are_two_effects() {
    let main = "import app.storage;\nimport app.billing;\n\
                fn total() -> Int effects { app.storage.db, billing.db }\n\
                \x20   capabilities { storage.db, billing.db } { orders() + invoices() }\n\
                fn main() -> Int { 0 }\n";
    assert_eq!(diagnostics(&[STORAGE, BILLING, ("app.main", main)]), []);

    let main = "import app.storage;\nimport app.billing;\n\
                fn total() -> Int effects { storage.db } capabilities { storage.db } { invoices() }\n\
                fn main() -> Int { 0 }\n";
    let found = diagnostics(&[STORAGE, BILLING, ("app.main", main)]);
    let messages: Vec<_> = found.iter().map(|it| it.message.as_str()).collect();
    assert!(
        messages.contains(&"function 'total' uses undeclared effects: app.billing.db"),
        "{found:#?}"
    );
    assert!(
        messages.contains(&"calling 'invoices' requires undeclared effects: app.billing.db"),
        "{found:#?}"
    );
    // The clause of the fix has both names, and each has its module.
    let clauses: Vec<_> = (found.iter())
        .flat_map(|it| &it.suggested_fixes)
        .filter_map(|it| it.replacement.as_deref())
        .collect();
    assert!(
        clauses.contains(&"effects { app.billing.db, app.storage.db }"),
        "{clauses:?}"
    );

    // The short name could be both.
    let main = "import app.storage;\nimport app.billing;\n\
                fn total() -> Int effects { db } { 1 }\nfn main() -> Int { 0 }\n";
    let found = diagnostics(&[STORAGE, BILLING, ("app.main", main)]);
    assert!(found.iter().any(|it| it.code == "E2104"), "{found:#?}");

    // The own declaration goes before an imported one.
    let main = "import app.storage;\neffect db;\n\
                fn own() -> Int effects { db } capabilities { db } { orders() }\n\
                fn main() -> Int { 0 }\n";
    let found = diagnostics(&[STORAGE, ("app.main", main)]);
    let text = "function 'own' uses undeclared effects: app.storage.db";
    assert!(found.iter().any(|it| it.message == text), "{found:#?}");
}

#[test]
fn declarations_have_names_of_their_own() {
    assert_eq!(
        messages("effect net;\neffect panic;\nfn main() -> Int { 0 }\n"),
        [
            "E2022 'net' is an effect of the language, so a program cannot declare it",
            "E2022 'panic' is an effect of the language, so a program cannot declare it",
        ]
    );
    let twice = "effect db;\neffect db;\n\
                 fn main() -> Int effects { db } capabilities { db } { 0 }\n";
    let found = messages(twice);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with("E1100 "), "{found:?}");
    // An effect, a function, a variable and a field do not get in each other's way.
    let shared = "effect db;\nstruct S { db: Int }\nfn effect(n: Int) -> Int { n }\n\
                  fn db(db: S) -> Int effects { db } capabilities { db } { effect(db.db) }\n\
                  fn main() -> Int { 0 }\n";
    assert_eq!(messages(shared), Vec::<String>::new());
}

/// The names in methods and in methods of traits were not checked at all.
#[test]
fn every_function_has_its_names_checked() {
    let source = "trait Store[T] { fn save(self: T) -> Int effects { weird }; }\n\
                  struct S { n: Int }\n\
                  impl Store[S] { fn save(self: S) -> Int effects { io, io } { self.n } }\n\
                  impl S { fn read(self) -> Int capabilities { nope } { self.n } }\n\
                  fn main() -> Int { 0 }\n";
    let found = messages(source);
    for text in [
        "E2003 unknown effect 'weird'",
        "E2004 duplicate effect 'io' in signature",
        "E2007 unknown capability 'nope'",
    ] {
        assert!(found.iter().any(|it| it == text), "{text}: {found:#?}");
    }
}

#[test]
fn whoever_can_call_a_function_can_name_its_effects() {
    let source = "effect cache;\npub(crate) effect log;\npub effect db;\n\
                  pub fn one() -> Int effects { cache } capabilities { cache } { 1 }\n\
                  pub fn two() -> Int effects { log } capabilities { log } { 1 }\n\
                  pub(crate) fn three() -> Int effects { cache, log } capabilities { cache, log } { 1 }\n\
                  fn four() -> Int effects { cache, db, log } capabilities { cache, db, log } { 1 }\n\
                  pub fn five() -> Int effects { db } capabilities { db } { 1 }\n\
                  pub struct S { n: Int }\n\
                  impl S {\n\
                  \x20   pub fn six(self) -> Int effects { cache } { self.n }\n\
                  \x20   fn seven(self) -> Int effects { cache } { self.n }\n\
                  }\n\
                  pub trait Store[T] { fn eight(self: T) -> Int effects { cache }; }\n\
                  trait Hidden[T] { fn nine(self: T) -> Int effects { cache }; }\n\
                  pub extern \"C\" fn ten(n: Int) -> Int effects { cache };\n\
                  fn main() -> Int { 0 }\n";
    let found = diagnostics(&[("app.main", source)]);
    let found: Vec<_> = found.iter().filter(|it| it.code == "E2023").collect();
    let functions: Vec<_> = (found.iter())
        .map(|it| it.message.split('\'').nth(1).unwrap_or_default())
        .collect();
    assert_eq!(
        functions,
        ["one", "two", "three", "S.six", "Store.eight", "ten"]
    );
    assert_eq!(
        found[0].message,
        "'one' is `pub`, but its effect 'cache' is private, so a caller in another module cannot declare that effect"
    );
    assert_eq!(found[0].help, ["write `pub effect cache;`"]);
    // The fix changes the declaration.
    let fix = &found[2].suggested_fixes[0];
    assert_eq!(fix.replacement.as_deref(), Some("pub(crate) "));
    let line = "module app.main;\n".len();
    assert_eq!((fix.start, fix.end), (Some(line), Some(line)));
}

#[test]
fn an_effect_needs_the_import_of_its_module() {
    let hidden = ("app.hidden", "effect cache;\n");
    let main = "fn one() -> Int effects { db } capabilities { db } { 1 }\n\
                fn main() -> Int { 0 }\n";
    // Another module imports `app.storage`, so it is a part of the program.
    let user = ("app.user", "import app.storage;\nimport app.hidden;\n");
    let source = format!("import app.user;\n{main}");
    let found = diagnostics(&[STORAGE, hidden, user, ("app.main", &source)]);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].code, "E2102");
    assert_eq!(
        found[0].message,
        "effect 'db' belongs to the module 'app.storage', which this module does not import"
    );
    let fix = &found[0].suggested_fixes[0];
    assert_eq!(fix.replacement.as_deref(), Some("import app.storage;\n"));

    // A private effect is not for other modules.
    let source = "import app.hidden;\n\
                  fn one() -> Int effects { cache } capabilities { cache } { 1 }\n\
                  fn main() -> Int { 0 }\n";
    let found = diagnostics(&[hidden, ("app.main", source)]);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].code, "E2102");
    assert_eq!(
        found[0].message,
        "effect 'app.hidden.cache' is private and not accessible from this module"
    );
}

/// `liyana diag apply-fixes` writes the effect of a function two calls away, and the
/// import that its name needs.
#[test]
fn fixes_write_the_effect_and_its_import() {
    let service = (
        "app.service",
        "import app.storage;\n\
         pub fn report() -> Int effects { db } capabilities { db } { orders() }\n",
    );
    let main = "import app.service;\nimport std.io;\n\n\
                fn middle() -> Int { report() }\n\n\
                fn main() -> Int effects { io } capabilities { io } {\n    print_int(middle() + 2);\n    0\n}\n";
    let (_dir, entry) = project(&[STORAGE, service, ("app.main", main)]);
    let file = entry.to_string_lossy();
    let mut rounds = 0;
    while !aic(&["check", &file]).status.success() {
        rounds += 1;
        let text = std::fs::read_to_string(&entry).expect("read");
        assert!(rounds < 4, "{text}");
        aic(&["diag", "apply-fixes", &file, "--json"]);
    }
    let text = std::fs::read_to_string(&entry).expect("read");
    assert_eq!(
        text,
        "module app.main;\nimport app.service;\nimport std.io;\nimport app.storage;\n\n\
         fn middle() -> Int effects { db } capabilities { db } { report() }\n\n\
         fn main() -> Int effects { db, io } capabilities { db, io } {\n    print_int(middle() + 2);\n    0\n}\n"
    );
    let run = aic(&["run", &file]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "42\n");
}

/// `app` depends on `a`, and `a` on `b`. A function of `a` has an effect of `b`,
/// so `app` has to name an effect of a package that is not in its manifest.
#[test]
fn a_program_can_name_the_effect_of_an_indirect_dependency() {
    let dir = tempdir().expect("tempdir");
    let package = |name: &str, dependency: &str, source: &str| {
        let folder = dir.path().join(name);
        let manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n\n[dependencies]\n{dependency}"
        );
        write(&folder.join("liyana.toml"), &manifest);
        write(&folder.join("src/main.liy"), source);
        folder.join("src/main.liy")
    };
    package(
        "b",
        "",
        "module b.storage;\npub effect db;\npub(crate) effect cache;\n\
         pub fn save(n: Int) -> Int effects { db } capabilities { db } { n }\n",
    );
    package(
        "a",
        "b = { path = \"../b\" }\n",
        "module a.service;\nimport b.storage;\n\
         pub fn run(n: Int) -> Int effects { db } capabilities { db } { save(n) }\n",
    );
    let app = |source: &str| check(package("app", "a = { path = \"../a\" }\n", source));

    // The error says which import is missing, and with it the program is right.
    let without = "module app.main;\nimport a.service;\nfn main() -> Int { run(0) }\n";
    let found = app(without);
    let missing = (found.iter()).find(|it| it.code == "E2001" && !it.suggested_fixes.is_empty());
    let missing = missing.unwrap_or_else(|| panic!("{found:#?}"));
    assert_eq!(
        missing.help,
        ["declare `effects { db }` on the function and add `import b.storage;`"]
    );
    let fixes: Vec<_> = (missing.suggested_fixes.iter())
        .filter_map(|it| it.replacement.as_deref())
        .collect();
    assert_eq!(fixes, [" effects { db }", "import b.storage;\n"]);

    for clause in ["db", "storage.db", "b.storage.db"] {
        let source = format!(
            "module app.main;\nimport a.service;\nimport b.storage;\n\
             fn main() -> Int effects {{ {clause} }} capabilities {{ {clause} }} {{ run(0) }}\n"
        );
        assert_eq!(app(&source), [], "{clause}");
    }

    let crate_only = "module app.main;\nimport a.service;\nimport b.storage;\n\
                      fn main() -> Int effects { cache } capabilities { cache } { 0 }\n";
    let found = app(crate_only);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(
        found[0].message,
        "effect 'b.storage.cache' is `pub(crate)` in package 'b' and not accessible from package 'app'"
    );
}

#[test]
fn unused_effects_and_imports_that_only_an_effect_needs() {
    let warnings = |main: &str| {
        let (_dir, entry) = project(&[STORAGE, ("app.main", main)]);
        let source = std::fs::read_to_string(&entry).expect("read");
        let found = run_on_compiler_stack("unused effects", move || {
            let options = FrontendOptions::default();
            let front = run_frontend_with_options(&entry, options).expect("frontend");
            assert_eq!(front.diagnostics, []);
            analyze_unused_warnings(&front, options, &source)
        });
        let found = found.expect("start the checker").into_iter();
        let found = found.map(|it| format!("{} {}", it.code, it.message));
        found.collect::<Vec<_>>()
    };
    let main = "import app.storage;\neffect cache;\npub effect log;\n\
                fn total() -> Int effects { db } capabilities { db } { 1 }\n\
                fn main() -> Int effects { db } capabilities { db } { total() }\n";
    assert_eq!(
        warnings(main),
        [
            "E6005 function 'app.storage.orders' is unreachable from entrypoint",
            "E2024 no function has the effect 'cache'",
            "E2024 no function has the effect 'log'",
        ]
    );
}

#[test]
fn tools_show_what_a_declared_effect_means() {
    let main = "import app.storage;\n\
                fn total() -> Int effects { db } capabilities { db } { orders() }\n\
                fn main() -> Int effects { db } capabilities { db } { total() - 40 }\n";
    let (dir, entry) = project(&[STORAGE, ("app.main", main)]);
    let root = dir.path().to_string_lossy();

    let found = json(&["query", "--project", &root, "--kind", "effect", "--json"]);
    let symbol = &found["symbols"][0];
    assert_eq!(symbol["name"], "db");
    assert_eq!(symbol["module"], "app.storage");
    assert_eq!(symbol["signature"], "effect db;");
    let found = json(&["query", "--project", &root, "--effects", "db", "--json"]);
    let names: Vec<_> = (found["symbols"].as_array().expect("symbols").iter())
        .filter_map(|it| it["name"].as_str())
        .collect();
    assert_eq!(names, ["main", "orders", "total"]);

    let context = json(&[
        "context",
        "--project",
        &root,
        "--for",
        "function total",
        "--json",
    ]);
    let effect = (context["dependencies"].as_array().expect("dependencies"))
        .iter()
        .find(|it| it["relation"] == "effect");
    let effect = effect.unwrap_or_else(|| panic!("{context:#}"));
    assert_eq!(effect["name"], "db");
    assert_eq!(effect["module"], "app.storage");
    assert_eq!(effect["doc"], "Reads or changes the order database.");

    let out = dir.path().join("docs-out");
    let out = out.to_string_lossy();
    let doc = aic(&["doc", &entry.to_string_lossy(), "--output", &out]);
    let stderr = String::from_utf8_lossy(&doc.stderr);
    assert!(doc.status.success(), "{stderr}");
    let text = std::fs::read_to_string(dir.path().join("docs-out/index.md")).expect("index.md");
    let line = "- Effect [db](#item-effect-db): Reads or changes the order database.";
    assert!(text.contains(line), "{text}");
    assert!(text.contains("### effect db"), "{text}");
}

#[test]
fn a_test_can_have_a_declared_effect() {
    let (dir, _) = project(&[(
        "app.main",
        "effect db;\n\nfn read() -> Int effects { db } capabilities { db } { 42 }\n\n\
         #[test]\nfn test_read() -> () effects { db } capabilities { db } {\n    assert_eq(read(), 42);\n}\n\n\
         #[property(iterations = 3)]\nfn prop_read(n: UInt8) -> () effects { db } capabilities { db } {\n    assert_eq(read() + (n as Int), n as Int + 42);\n}\n",
    )]);
    let output = aic(&["test", &dir.path().to_string_lossy(), "--json"]);
    let text = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}\n{stderr}");
    assert!(
        text.contains("test_read") && text.contains("prop_read"),
        "{text}"
    );
}
