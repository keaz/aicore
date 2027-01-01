//! One name for each type of a loaded program (`src/type_names.rs`): types,
//! traits and constants with equal names in several modules, and types with the
//! name of one that the compiler knows.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;

use liyana::ast;
use liyana::diagnostics::Severity;
use liyana::package_loader::{PackageLoadResult, ON_DISK};
use liyana::type_names::{self, separate, Modules};

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};
use support::library::package_loader::load_entry;

const MARKS: [char; 3] = ['\u{01C0}', '\u{01C1}', '\u{01C2}'];

fn repo_file(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

/// A project with these files under `src/`.
fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"names\"\nmain = \"src/main.liy\"\n";
    fs::write(dir.path().join("liyana.toml"), manifest).expect("write manifest");
    for (file, source) in files {
        let path = dir.path().join("src").join(file);
        fs::create_dir_all(path.parent().expect("folder")).expect("create folder");
        fs::write(path, source).expect("write source");
    }
    dir
}

/// The errors of a program, as `CODE message`.
fn errors(files: &[(&str, &str)]) -> Vec<String> {
    let dir = project(files);
    let main = dir.path().join("src/main.liy");
    let front = run_on_compiler_stack("type-names", move || run_frontend(&main))
        .expect("compiler thread")
        .expect("frontend");
    (front.diagnostics.iter())
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|diagnostic| format!("{} {}", diagnostic.code, diagnostic.message))
        .collect()
}

fn aic(args: &[&str], dir: &Path) -> Output {
    Command::new(support::liyana())
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run aic")
}

fn succeeded(output: Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stdout}\n{stderr}");
    stdout
}

/// What the program prints. No value is released twice or never.
fn printed(files: &[(&str, &str)]) -> Vec<String> {
    let dir = project(files);
    let output = aic(&["run", "src/main.liy", "--check-leaks"], dir.path());
    succeeded(output).lines().map(str::to_string).collect()
}

/// The words of `template` between `<` and `>` replaced by the values.
fn filled(template: &str, values: &[(&str, &str)]) -> String {
    values
        .iter()
        .fold(template.to_string(), |text, (name, value)| {
            text.replace(&format!("<{name}>"), value)
        })
}

/// Every kind of declaration that two modules can both have. The fields have
/// other types and another size in each module, so a value that is used as the
/// type of the other module gives a wrong number or a crash.
const LIBRARY: &str = r#"module <m>.util;
import std.io;
import std.map;
import std.option;
import std.string;
import std.vec;

pub struct Id { pub n: <t>, pub w: Int }
pub struct Limits { pub low: Int = <k>, pub high: Int = 2 }
pub struct Meters(<t>);
pub struct Origin;
pub struct Pair[A] { pub first: A, pub second: <t> }
pub struct Even { pub v: Int } invariant v % 2 == <rest>
pub enum Shape { Dot, Circle(<t>), Line(Int, Int), Move { x: Int, y: <t> } }
pub enum Tree[T] { Leaf, Node(T, Vec[Tree[T]]) }
type Text = <t>;
const BASE: Text = <v>;
const FACTOR: Int = <k>;

trait Show[T] { fn show(self: Self) -> <t>; }
impl Show[Id] { fn show(self: Id) -> <t> { self.n } }
impl Id {
    pub fn make(n: <t>) -> Id { Id { n: n, w: FACTOR } }
    pub fn twice(self) -> Int { self.w * 2 }
    pub fn grow(&mut self) -> () { self.w = self.w + FACTOR; }
}

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
pub struct Owned { pub tag: String }
impl Drop[Owned] {
    fn drop(self: Owned) -> () effects { io } capabilities { io } {
        println_str(f"<m> drops {self.tag}");
    }
}

pub fn id_of(n: <t>) -> Id { Id::make(n) }
pub fn grown() -> Int { let mut id = id_of(BASE); id.grow(); id.twice() }
pub fn shown() -> <t> { id_of(BASE).show() }
pub fn pair(first: Int) -> Pair[Int] { Pair { first: first, second: BASE } }
pub fn first(pair: Pair[Int]) -> Int { pair.first + FACTOR }
pub fn shape(kind: Int) -> Shape {
    if kind == 0 { Dot } else if kind == 1 { Circle(BASE) } else if kind == 2 { Line(3, FACTOR) }
    else { Move { x: FACTOR, y: BASE } }
}
pub fn area(shape: Shape) -> Int {
    match shape {
        Dot => 0,
        Circle(_) => FACTOR,
        Shape::Line(a, b) => a * b,
        Move { x, .. } => x + 100,
    }
}
pub fn tree(depth: Int) -> Tree[Id] {
    if depth == 0 { Leaf } else { Node(id_of(BASE), [tree(depth - 1), Tree::Leaf]) }
}
pub fn weight(tree: Tree[Id]) -> Int {
    match tree {
        Leaf => 0,
        Node(id, kids) => id.w + vec.fold_vec(kids, 0, |sum: Int, kid: Tree[Id]| -> Int { sum + weight(kid) }),
    }
}
pub fn meters() -> Meters { Meters(BASE) }
pub fn length(meters: Meters) -> Int { match meters { Meters(n) => <length> } }
pub fn origin() -> Origin { Origin }
pub fn is_origin(origin: Origin) -> Bool { match origin { Origin => true } }
pub fn parts(id: Id) -> Int { let Id { w, .. } = id; w + 1 }
pub fn limits() -> Int { let limits = Limits::default(); limits.low + limits.high }
pub fn even(v: Int) -> Even { Even { v: v } }
pub fn lookup() -> Int {
    let ids: Map[String, Id] = map.insert(map.new_map(), "k", Id { n: BASE, w: 9 });
    match map.get(ids, "k") { Some(Id { w, .. }) => w * FACTOR, None => 0 }
}
pub fn owned(tag: String) -> Owned { Owned { tag: tag } }
"#;

const LIBRARY_MAIN: &str = r#"
    println_int(<m>.util.grown());
    println_<print>(<m>.util.shown());
    println_int(<m>.util.first(<m>.util.pair(10)));
    println_int(<m>.util.area(<m>.util.shape(0)) + <m>.util.area(<m>.util.shape(1)));
    println_int(<m>.util.area(<m>.util.shape(2)) + <m>.util.area(<m>.util.shape(3)));
    println_int(<m>.util.weight(<m>.util.tree(3)));
    println_int(<m>.util.length(<m>.util.meters()));
    println_int(if <m>.util.is_origin(<m>.util.origin()) { 1 } else { 0 });
    println_int(<m>.util.parts(<m>.util.id_of(<v>)));
    println_int(<m>.util.limits());
    println_int(<m>.util.even(<even>).v);
    println_int(<m>.util.lookup());
    let <m>_owned = <m>.util.owned("<m>");
    println_str(<m>_owned.tag);
"#;

const A: &[(&str, &str)] = &[
    ("m", "a"),
    ("t", "Int"),
    ("k", "3"),
    ("rest", "0"),
    ("v", "7"),
    ("length", "n"),
    ("print", "int"),
    ("even", "4"),
];
const B: &[(&str, &str)] = &[
    ("m", "b"),
    ("t", "String"),
    ("k", "5"),
    ("rest", "1"),
    ("v", "\"bee\""),
    ("length", "string.len(n)"),
    ("print", "str"),
    ("even", "5"),
];
const PRINTED_A: &[&str] = &[
    "12", "7", "13", "3", "112", "9", "7", "1", "4", "5", "4", "27", "a",
];
const PRINTED_B: &[&str] = &[
    "20", "bee", "15", "5", "120", "15", "3", "1", "6", "7", "5", "45", "b",
];

fn library_files(modules: &[&[(&str, &str)]]) -> Vec<(String, String)> {
    let mut files = Vec::new();
    let mut imports = String::new();
    let mut body = String::new();
    for values in modules {
        let module = values[0].1;
        imports += &format!("import {module}.util;\n");
        body += &filled(LIBRARY_MAIN, values);
        files.push((format!("{module}/util.liy"), filled(LIBRARY, values)));
    }
    let main = format!(
        "module app.main;\nimport std.io;\n{imports}\
         fn main() -> Int effects {{ io }} capabilities {{ io }} {{{body}    0\n}}\n"
    );
    files.push(("main.liy".to_string(), main));
    files
}

fn as_files(files: &[(String, String)]) -> Vec<(&str, &str)> {
    let files = files.iter();
    files
        .map(|(file, source)| (file.as_str(), source.as_str()))
        .collect()
}

#[test]
fn two_modules_can_declare_the_same_names() {
    let both = printed(&as_files(&library_files(&[A, B])));
    let expected = [PRINTED_A, PRINTED_B, &["b drops b", "a drops a"]].concat();
    assert_eq!(both, expected);
    // Each module on its own does the same.
    let a = printed(&as_files(&library_files(&[A])));
    assert_eq!(a, [PRINTED_A, &["a drops a"]].concat());
    let b = printed(&as_files(&library_files(&[B])));
    assert_eq!(b, [PRINTED_B, &["b drops b"]].concat());
}

/// The names come from the compiler, so the test covers a new type as soon as
/// the compiler knows its name.
#[test]
fn a_program_can_declare_a_type_with_any_name_that_the_compiler_knows() {
    let prelude: BTreeSet<_> = type_names::prelude_types().collect();
    let names: Vec<_> = type_names::known_types().collect();
    assert!(names.contains(&"FileHandle") && names.contains(&"Vec") && names.len() > 60);
    let program = |names: &[&str], tag: &str, value: &str, show: &str| {
        let mut items = String::new();
        let mut body = String::new();
        for (index, name) in names.iter().enumerate() {
            // One field called `handle`, like the types of `std`, and a number
            // that needs all bits.
            items += &format!(
                "struct {name} {{ handle: Int, tag: {tag} }}\n\
                 fn make{index}(n: Int) -> {name} {{ {name} {{ handle: 0 - 4611686018427387904 - n, tag: {value} }} }}\n\
                 fn both{index}(a: {name}, b: {name}) -> Int {{ let c = b; (a.handle - c.handle) + (c.handle % 1000) }}\n"
            );
            body += &format!(
                "    let v{index} = make{index}(1);\n    let w{index} = v{index};\n    \
                 println_int(both{index}(v{index}, w{index}) + both{index}(w{index}, make{index}(3)));\n    \
                 {show}(v{index}.tag);\n"
            );
        }
        format!(
            "module app.main;\nimport std.io;\n{items}\
             fn main() -> Int effects {{ io }} capabilities {{ io }} {{\n{body}    0\n}}\n"
        )
    };
    let expected = |names: &[&str], tag: &str| -> Vec<String> {
        let lines = |_: &&str| ["-1810".to_string(), tag.to_string()];
        names.iter().flat_map(lines).collect()
    };
    let others: Vec<_> = (names.iter().copied())
        .filter(|name| !prelude.contains(name))
        .collect();
    let source = program(&others, "String", "\"tag\"", "println_str");
    let found = printed(&[("main.liy", &source)]);
    assert_eq!(found, expected(&others, "tag"));
    // A program can hide the types that need no import too.
    let prelude: Vec<_> = prelude.into_iter().collect();
    let source = program(&prelude, "Int", "8", "println_int");
    let found = printed(&[("main.liy", &source)]);
    assert_eq!(found, expected(&prelude, "8"));
}

/// `std.io` moves the file out of its own `Reader`, which only a type without a
/// `drop` method allows. The `Reader` of the program has one.
#[test]
fn a_drop_method_belongs_to_the_type_of_its_module() {
    let main = r#"module app.main;
import std.io;
import app.other;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Reader { name: String }
impl Drop[Reader] {
    fn drop(self: Reader) -> () effects { io } capabilities { io } {
        println_str(f"close {self.name}");
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let reader = Reader { name: "mine" };
    let other = app.other.reader("other");
    println_str(app.other.name_of(other));
    println_str(reader.name);
    0
}
"#;
    let other = r#"module app.other;

struct Reader { name: String }
pub fn reader(name: String) -> Reader { Reader { name: name } }
pub fn name_of(reader: Reader) -> String { match reader { Reader { name } => name } }
"#;
    let found = printed(&[("main.liy", main), ("other.liy", other)]);
    assert_eq!(found, ["other", "mine", "close mine"]);
}

fn declared_types(program: &ast::Program) -> impl Iterator<Item = &str> {
    program.items.iter().filter_map(|item| match item {
        ast::Item::Struct(def) => Some(def.name.as_str()),
        ast::Item::Enum(def) => Some(def.name.as_str()),
        _ => None,
    })
}

fn files_in(dir: &Path, files: &mut Vec<PathBuf>, is_wanted: fn(&Path) -> bool) {
    for entry in fs::read_dir(dir).expect("read folder") {
        let entry = entry.expect("entry");
        // Tests that run at the same time change caches such as `.liyana-cache`.
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            files_in(&path, files, is_wanted);
        } else if is_wanted(&path) {
            files.push(path);
        }
    }
    files.sort();
}

/// A type of `std` that the compiler starts to find by its name has to be in the
/// lists of `src/type_names.rs`. Otherwise a type of a program with that name is
/// taken for it.
#[test]
fn the_lists_have_every_type_of_std_that_the_compiler_names() {
    let mut files = Vec::new();
    files_in(&repo_file("std"), &mut files, support::corpus::is_source);
    assert!(files.len() > 30);
    let mut of_std = BTreeSet::new();
    for file in files {
        let source = fs::read_to_string(&file).expect("read std");
        let (program, _) = support::library::parser::parse(&source, "std");
        let program = program.expect("std parses");
        of_std.extend(declared_types(&program).map(str::to_string));
    }
    let known: BTreeSet<_> = type_names::known_types().collect();
    let mut files = Vec::new();
    for part in ["codegen", "ownership", "typecheck"] {
        files_in(&repo_file("src").join(part), &mut files, |file| {
            file.extension().is_some_and(|ending| ending == "rs")
        });
    }
    for part in [
        "contracts",
        "effects",
        "last_use",
        "ownership",
        "resolver",
        "typecheck",
    ] {
        files.push(repo_file("src").join(format!("{part}.rs")));
    }
    let mut missing = BTreeSet::new();
    for file in files.iter().filter(|file| !file.ends_with("tests.rs")) {
        let source = fs::read_to_string(file).expect("read source");
        let source = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("text");
        for name in of_std.iter().filter(|name| !known.contains(name.as_str())) {
            let forms = [
                format!("\"{name}\""),
                format!("\"{name}["),
                format!("[{name}]\""),
            ];
            if forms.iter().any(|form| source.contains(form)) {
                missing.insert(format!("{name} in {}", file.display()));
            }
        }
    }
    assert!(missing.is_empty(), "add to KNOWN_TYPES: {missing:#?}");
}

fn separated(load: &PackageLoadResult, file: &str) -> Option<ast::Program> {
    let modules = Modules {
        of_items: &load.item_modules,
        imports: &load.module_imports,
        packages: &load.module_packages,
        files: &load.module_files,
        entry_file: file,
    };
    separate(load.program.as_ref()?, &modules, &ON_DISK).program
}

/// Without equal names the compiler gets the program as it was, so the
/// generated code is the same.
#[test]
fn a_program_without_equal_names_stays_as_it_is() {
    let mut files = Vec::new();
    files_in(
        &repo_file("examples"),
        &mut files,
        support::corpus::is_source,
    );
    assert!(files.len() > 200);
    let mut changed = BTreeSet::new();
    for file in &files {
        let entry = file.clone();
        let load = run_on_compiler_stack("load", move || load_entry(&entry));
        let load = load.expect("compiler thread").expect("load example");
        if separated(&load, &file.to_string_lossy()).is_some() {
            let name = file.strip_prefix(repo_file("examples")).expect("example");
            let name = name.to_string_lossy().replace('\\', "/");
            let project = WITH_EQUAL_NAMES.iter().find(|it| name.starts_with(**it));
            changed.insert(project.map_or(name, |project| project.to_string()));
        }
    }
    assert_eq!(
        changed,
        BTreeSet::from(WITH_EQUAL_NAMES.map(str::to_string))
    );
}

/// These examples and projects declare a `Task`, `Box`, `Response` or `Secret`, or have two
/// modules with the same names. `user_effects` has effects that do not exist, and
/// the compiler leaves them out after the error, as the effect variable in the
/// `capabilities` of `effect_polymorphism_invalid` and `change` in `changed_maps_invalid`. `math_functions` names a constant by
/// its path, `math.PI`.
const WITH_EQUAL_NAMES: [&str; 11] = [
    "core/changed_maps_invalid.liy",
    "core/derive_invalid.liy",
    "core/effect_polymorphism_invalid.liy",
    "core/element_references.liy",
    "core/equal_type_names/",
    "core/generic_argument_inference.liy",
    "core/user_effects/main_invalid.liy",
    "data/math_functions.liy",
    "e3/generic_id.liy",
    "e3/result_payloads.liy",
    "e7/task_cli_tooling/",
];

const UTIL: &str = r#"module <m>.util;
import std.io;
pub struct Id { pub n: Int, pub <field>: Int }
pub struct Meters(pub Int);
pub struct Origin;
pub struct Box { pub v: Int }
pub struct Move { pub q: Int }
pub enum Shape { Dot, Circle(Int), Jump { x: Int } }
pub trait Show[T] { fn show(self: Self) -> Int; }
const LIMIT: Int = <k>;
type Num = <num>;
struct Hidden { h: Int }
pub fn id() -> Id { Id { n: <k>, <field>: 1 } }
pub fn meters() -> Meters { Meters(<k>) }
pub fn shape() -> Shape { Jump { x: <k> } }
pub fn hidden() -> Hidden { Hidden { h: <k> } }
pub fn boxed() -> Box { Box { v: <k> } }
pub fn moved() -> Move { Move { q: <k> } }
"#;

/// The files of a program with the modules `a.util` and `b.util`, which declare
/// the same names.
fn with_utils(main: &str) -> Vec<(String, String)> {
    let a = [("m", "a"), ("field", "a"), ("k", "3"), ("num", "Int")];
    let b = [("m", "b"), ("field", "b"), ("k", "5"), ("num", "String")];
    let main = match main.contains("import ") {
        true => format!("module app.main;\nimport std.io;\n{main}"),
        false => {
            format!("module app.main;\nimport std.io;\nimport a.util;\nimport b.util;\n{main}")
        }
    };
    vec![
        ("a/util.liy".to_string(), filled(UTIL, &a)),
        ("b/util.liy".to_string(), filled(UTIL, &b)),
        ("main.liy".to_string(), main),
    ]
}

/// A name that two imports declare is an error where it is written, and only
/// there.
#[test]
fn a_name_of_two_imports_is_ambiguous_where_it_is_written() {
    let ambiguous = |kind: &str, name: &str| {
        format!("E2104 {kind} name '{name}' is ambiguous: module 'a.util' and module 'b.util' declare it")
    };
    let cases = [
        ("let x: Id = a.util.id();", "", "type", "Id"),
        ("let x = Id { n: 1, a: 1 };", "", "type", "Id"),
        ("let Id { n, .. } = a.util.id();", "", "type", "Id"),
        ("let f = |x: Id| -> Int { x.n };", "", "type", "Id"),
        ("", "fn f(x: Id) -> Int { x.n }", "type", "Id"),
        ("", "fn f() -> Id { a.util.id() }", "type", "Id"),
        ("", "fn f(g: Fn(Id) -> Int) -> Int { 0 }", "type", "Id"),
        ("", "struct K { x: Option[Id] }", "type", "Id"),
        ("", "enum K { X(Id), Y }", "type", "Id"),
        ("", "impl Id { fn z(self) -> Int { 1 } }", "type", "Id"),
        ("let m = Meters(3);", "", "type", "Meters"),
        (
            "match a.util.meters() { Meters(n) => n };",
            "",
            "type",
            "Meters",
        ),
        ("let o = Origin;", "", "type", "Origin"),
        ("let m: Num = 3;", "", "type", "Num"),
        ("let s = Shape::Circle(3);", "", "type", "Shape"),
        ("let s = Shape::Jump { x: 3 };", "", "type", "Shape"),
        ("let n = LIMIT;", "", "constant", "LIMIT"),
        (
            "",
            "fn f[T: Show](x: T) -> Int { x.show() }",
            "trait",
            "Show",
        ),
        (
            "",
            "struct Z { z: Int }\nimpl Show[Z] { fn show(self: Z) -> Int { self.z } }",
            "trait",
            "Show",
        ),
    ];
    thread::scope(|scope| {
        for (body, items, kind, name) in cases {
            scope.spawn(support::corpus::in_new_thread(move || {
                let main = format!("{items}\nfn main() -> Int {{ {body} 0 }}\n");
                let found = errors(&as_files(&with_utils(&main)));
                assert_eq!(found, [ambiguous(kind, name)], "{body}{items}");
            }));
        }
    });
    let main =
        "import a.util;\nimport std.box;\nfn main() -> Int { let b: Box = a.util.boxed(); b.v }\n";
    let found = errors(&as_files(&with_utils(main)));
    let expected =
        "E2104 type name 'Box' is ambiguous: module 'a.util' and module 'std.box' declare it";
    assert_eq!(found, [expected]);
}

#[test]
fn an_equal_name_has_one_meaning_everywhere_else() {
    let main = |items: &str, body: &str| {
        format!(
            "{items}\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n{body}\n    0\n}}\n"
        )
    };
    let cases = [
        // Values whose type nobody writes.
        (
            main(
                "",
                "let x = a.util.id(); let y = b.util.id(); println_int(x.n * 10 + y.n + y.b);
                 let h = a.util.hidden(); let g = b.util.hidden(); let v = Some(b.util.boxed());
                 println_int(match v { Some(b) => b.v, None => 0 });",
            ),
            vec!["36", "5"],
        ),
        // The variants of the matched enum.
        (
            main(
                "fn f(s: Int) -> Int { match b.util.shape() { Dot => 0, Circle(n) => n, Jump { x } => x + s } }",
                "println_int(f(1)); println_int(match a.util.shape() { Jump { x } => x, _ => 0 });",
            ),
            vec!["6", "3"],
        ),
        // The own module goes before the imports, and a type parameter before
        // both. A variable goes before a constant.
        (
            main(
                "struct Id { q: Int }\nstruct Meters(String);\nconst LIMIT: Int = 9;
                 fn same[Id](x: Id) -> Id { x }\nfn q(x: Id) -> Int { x.q }",
                "println_int(q(Id { q: 7 }) + same(1));
                 match Meters(\"m\") { Meters(t) => println_str(t) };
                 println_int(LIMIT); let LIMIT = 8; println_int(LIMIT);
                 let f = |LIMIT: Int| -> Int { LIMIT + 1 }; println_int(f(1));",
            ),
            vec!["8", "m", "9", "8", "2"],
        ),
        // A variant with the name of a struct.
        (
            main(
                "enum E { Move { x: Int }, Stop }\nfn f() -> E { E::Move { x: 4 } }",
                "println_int(match f() { Move { x } => x, Stop => 0 }); println_int(a.util.moved().q);",
            ),
            vec!["4", "3"],
        ),
        // Only one of the modules is imported.
        (
            format!(
                "import b.util;\n{}",
                main(
                    "fn f(x: Id) -> Int { x.b + LIMIT }",
                    "println_int(f(Id { n: 1, b: 20 })); let Move { q } = Move { q: 6 }; println_int(q);
                     let n: Num = \"num\"; println_str(n); println_int(Box { v: 2 }.v);",
                )
            ),
            vec!["25", "6", "num", "2"],
        ),
    ];
    thread::scope(|scope| {
        for (main, expected) in cases {
            scope.spawn(support::corpus::in_new_thread(move || {
                assert_eq!(printed(&as_files(&with_utils(&main))), expected)
            }));
        }
    });
}

#[test]
fn messages_name_the_module_of_an_equal_name() {
    let of_main = |source: &str| errors(&as_files(&with_utils(source)));
    assert_eq!(
        of_main("fn f() -> Int { let mut x = a.util.id(); x = b.util.id(); x.n }\nfn main() -> Int { f() }\n"),
        ["E1269 assignment to 'x' expects 'a.util.Id', found 'b.util.Id'"]
    );
    // The own type of a file without a module, next to the one of `std`.
    let main = "import std.box;\nstruct Box { v: Int }\nfn f(b: Box) -> Int { b.v }\n\
                fn main() -> Int { f(box.new_box(3)) }\n";
    assert_eq!(
        errors(&[("main.liy", main)]),
        ["E1214 argument 1 to 'f' expected '<root>.Box', found 'Box[Int]'"]
    );
    // A name of its own that no reader has to see.
    let main = "struct Task { v: Int }\nfn f(t: Task) -> Int { t.v }\nfn main() -> Int { f(3) }\n";
    assert_eq!(
        errors(&[("main.liy", main)]),
        ["E1214 argument 1 to 'f' expected 'Task', found 'Int'"]
    );
    let main = "struct Tuple { v: Int }\nfn main() -> Int { 0 }\n";
    let expected = "E1100 'Tuple' is a type of the language, so a program cannot declare it";
    assert_eq!(errors(&[("main.liy", main)]), [expected]);
}

/// The compiler gives two types with one name the letters of `MARKS`. No tool
/// shows them.
#[test]
fn no_tool_shows_the_names_that_only_the_compiler_has() {
    let dir = project(&as_files(&library_files(&[A, B])));
    let main = "src/main.liy";
    let run = |args: &[&str]| {
        let output = succeeded(aic(args, dir.path()));
        let marked = output.lines().find(|line| line.contains(MARKS));
        assert_eq!(marked, None, "{args:?}");
        output
    };
    let ir = run(&["ir", main, "--emit", "text"]);
    assert!(ir.contains("struct a.util.Id {") && ir.contains("struct b.util.Id {"));
    run(&["ir", main, "--emit", "json"]);
    run(&["ast", main, "--json"]);
    run(&["check", main, "--sarif"]);
    run(&["check", main, "--report-shares"]);
    // These show the parameter modes too.
    let function = ["context", "--for", "function", "a.util.grown"];
    run(&[&function[..], &["--project", ".", "--json"]].concat());
    run(&["symbols", "--project", ".", "--json"]);
    let suggested = run(&["suggest-contracts", main, "--json"]);
    assert!(suggested.contains("\"function\": \"Id::twice\""));
    // Equal methods of two modules stay two functions.
    let a = run(&["impact", "a.util.Id::grow", main]);
    let b = run(&["impact", "b.util.Id::grow", main]);
    assert!(
        a.contains("\"a.util.grown\"") && !a.contains("b.util"),
        "{a}"
    );
    assert!(
        b.contains("\"b.util.grown\"") && !b.contains("a.util"),
        "{b}"
    );
    let covered = run(&["coverage", "."]);
    assert_eq!(covered.matches("\"name\": \"Id::twice\"").count(), 2);
    let valid = run(&["validate-type", "Vec[Id]", "--project", "."]);
    assert!(
        valid.contains("\"canonical\": \"Vec[a.util.Id]\""),
        "{valid}"
    );
    let args = ["validate-call", "b.util.first", "--arg", "Pair[Int]"];
    let call = run(&args);
    assert!(
        call.contains("fn b.util.first(pair: b.util.Pair[Int]) -> Int"),
        "{call}"
    );

    run(&["doc", main, "--output", "docs"]);
    let docs = fs::read_to_string(dir.path().join("docs/index.md")).expect("read docs");
    assert!(!docs.contains(MARKS));
    for (module, link) in [("a", "#type-a-util-id"), ("b", "#type-b-util-id")] {
        let (_, section) = docs
            .split_once(&format!("## {module}.util\n"))
            .expect("module");
        assert!(section.contains(&format!("- Returns: [Id]({link})")));
        assert!(docs.contains(&format!("<a id=\"{}\"></a>", &link[1..])));
    }
    // The finished program has no such name either, also in its messages, and
    // neither has a library with its exported names.
    run(&["build", main, "-o", "names"]);
    run(&["build", main, "--artifact", "lib", "-o", "names.a"]);
    for file in ["names", "names.a"] {
        let bytes = fs::read(dir.path().join(file)).expect("read artifact");
        assert!(!has_name_of_the_compiler(&bytes), "{file}");
    }
    assert!(has_name_of_the_compiler(
        "Id\u{01C0}util\u{01C2}".as_bytes()
    ));
}

/// Whether a name such as `Id\u{01C0}a\u{01C1}util\u{01C2}` is in `bytes`. One mark alone
/// is no name: its two bytes can be a number of the symbol table.
fn has_name_of_the_compiler(bytes: &[u8]) -> bool {
    let marks = MARKS.map(|mark| mark.to_string().into_bytes());
    let is_word = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    bytes.windows(2).enumerate().any(|(at, pair)| {
        let rest = &bytes[at + 2..];
        let word = rest.iter().take_while(|byte| is_word(byte)).count();
        pair == marks[0] && marks[1..].iter().any(|mark| rest[word..].starts_with(mark))
    })
}

#[test]
fn a_source_cannot_write_a_name_of_the_compiler() {
    let name = "Id\u{01C0}a\u{01C1}util\u{01C2}";
    let main = format!("struct {name} {{ n: Int }}\nfn main() -> Int {{ 0 }}\n");
    let found = errors(&[("main.liy", &main)]);
    assert!(
        found.iter().any(|error| error.starts_with("E0")),
        "{found:?}"
    );
    // In a text the letters stay as they are: they belong to languages too.
    let text = "\u{01C0}Xam, \u{01C2}Khomani and \u{01C1}Ani";
    let main = format!(
        "import std.io;\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{ println_str(\"{text}\"); 0 }}\n"
    );
    assert_eq!(printed(&[("main.liy", &main)]), [text]);
    assert_eq!(type_names::shown(text), text);
    assert_eq!(type_names::shown(name), "a.util.Id");
    assert_eq!(type_names::written(name), "Id");
}

/// The module tells two types apart, because a program has every module path
/// once, also when it has more than one package.
#[test]
fn two_packages_cannot_have_a_module_of_the_same_name() {
    let dir = project(&[(
        "main.liy",
        "module app.main;\nimport one.main;\nimport two.main;\n\
         fn main() -> Int { one.main.get() + two.main.get() }\n",
    )]);
    let manifest = "[package]\nname = \"names\"\nmain = \"src/main.liy\"\n\n[dependencies]\n\
                    one = { path = \"deps/one\" }\ntwo = { path = \"deps/two\" }\n";
    fs::write(dir.path().join("liyana.toml"), manifest).expect("write manifest");
    for name in ["one", "two"] {
        let package = dir.path().join("deps").join(name);
        fs::create_dir_all(package.join("src/shared")).expect("create folder");
        let manifest = format!("[package]\nname = \"{name}\"\nmain = \"src/main.liy\"\n");
        fs::write(package.join("liyana.toml"), manifest).expect("write manifest");
        let main = format!(
            "module {name}.main;\nimport shared.util;\npub fn get() -> Int {{ shared.util.make().{name} }}\n"
        );
        fs::write(package.join("src/main.liy"), main).expect("write source");
        let util = format!(
            "module shared.util;\npub struct Id {{ pub {name}: Int }}\npub fn make() -> Id {{ Id {{ {name}: 1 }} }}\n"
        );
        fs::write(package.join("src/shared/util.liy"), util).expect("write source");
    }
    let main = dir.path().join("src/main.liy");
    let front = run_on_compiler_stack("packages", move || run_frontend(&main));
    let front = front.expect("compiler thread").expect("frontend");
    let codes: Vec<_> = (front.diagnostics.iter().filter(|it| it.is_error()))
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert_eq!(codes, ["E2105"]);
}

const PATHS_UTIL: &str = r#"module <m>.util;
import std.io;
pub struct Id { pub n: Int, pub <f>: Int }
pub struct Pair[T] { pub l: T, pub r: T }
pub struct Meters(pub Int);
pub struct Origin;
pub enum Shape { Dot, Circle(Int), Jump { x: Int } }
pub trait Show[T] { fn show(self: Self) -> Int; }
pub trait Talk { fn talk(self: Self) -> Int; }
const LIMIT: Int = <k>;
type Num = <num>;
struct Hidden { h: Int }
impl Id { pub fn make(n: Int) -> Id { Id { n: n, <f>: <k> } }
  pub fn total(self) -> Int { self.n + self.<f> }
  pub fn pick[T](self, x: T) -> T { x } }
pub fn show_id(x: Id) -> Int { x.n * 100 + x.<f> }
"#;

const PATHS_ONLY: &str = r#"module a.only;
pub struct Lone { pub v: Int }
pub struct One(pub Int);
pub struct Zero;
pub enum Dir { Up, Down(Int) }
const ONLY: Int = 11;
pub struct Hold { pub v: Int }
impl Hold { pub fn make() -> Hold { Hold { v: 1 } } }
"#;

const PATHS_MAIN: &str = r#"module app.main;
import std.io;
import std.vec;
import std.box;
import std.string;
import a.util;
import b.util;
import a.only;

struct Both { x: a.util.Id, y: Option[b.util.Id] }
enum Any { A(a.util.Id), B(b.util.Id) }
struct Z { z: Int }
impl a.util.Show[Z] { fn show(self: Z) -> Int { self.z } }
impl a.util.Talk[Z] { fn talk(self: Z) -> Int { self.z } }
trait Lone[T] { fn lone(self: Self) -> Int; }
type Ids = Vec[a.util.Id];

fn f(x: a.util.Id, g: Fn(b.util.Id) -> Int) -> b.util.Id { b.util.Id { n: x.n + g(b.util.Id::make(4)), b: 1 } }
fn s[T: a.util.Show](x: T) -> Int { x.show() }
fn w[T](x: T) -> Int where T: a.util.Show { x.show() }
fn d(x: dyn a.util.Talk) -> Int { x.talk() }
fn gen[Lone2](x: Lone2, l: a.only.Lone) -> Int { l.v }
fn hide[Lone](x: Lone, l: only.Lone) -> Int { l.v }
fn boxed(b: box.Box[a.util.Id], v: std.vec.Vec[Int]) -> Int { vec.vec_len(v) + (*b).n }
fn sh(s: a.util.Shape) -> Int {
    match s { a.util.Shape::Dot => 0, a.util.Shape::Circle(n) => n, a.util.Shape::Jump { x } => x * 2 }
}

fn main() -> Int effects { io } capabilities { io } {
    let p: a.util.Id = a.util.Id { n: 1, a: 2 };
    let q = f(p, |y: b.util.Id| -> Int { b.util.show_id(y) });
    println_int(p.total() * 1000 + q.total());
    let both = Both { x: p, y: Some(q) };
    let Both { x, y } = both;
    let a.util.Id { n, .. } = x;
    println_int(n + match y { Some(b.util.Id { n: k, b: j }) => k + j, None => 0 });
    println_int(a.util.LIMIT * 10 + b.util.LIMIT);
    let m = a.util.Meters(7);
    let o = b.util.Origin;
    println_int(match m { a.util.Meters(k) => k } + match o { b.util.Origin => 1 });
    println_int(sh(a.util.Shape::Circle(5)) + sh(a.util.Shape::Dot) + sh(a.util.Shape::Jump { x: 4 }));
    println_int(s(Z { z: 1 }) + w(Z { z: 2 }) + d(Z { z: 3 }));
    println_int(gen(1, a.only.Lone { v: 8 }) + hide(true, only.Lone { v: 9 }));
    let num: a.util.Num = 6;
    let txt: b.util.Num = "txt";
    println_int(num); println_str(txt);
    let v: Vec[a.util.Id] = [a.util.Id::make(2), p];
    let ids: Ids = v;
    println_int(boxed(box.new_box(p), [1, 2, 3]) + vec.vec_len(ids) + p.pick::[Int](4));
    println_int(only.ONLY + a.only.ONLY);
    let ONLY = 1;
    println_int(a.only.ONLY + ONLY);
    let u = a.only.One(3);
    let z = a.only.Zero;
    println_int(match u { a.only.One(k) => k } + match z { a.only.Zero => 5 });
    println_int(match a.only.Dir::Down(6) { a.only.Dir::Up => 0, Down(k) => k });
    println_int(only.Hold::make().v + vec.vec_len(vec.new_vec::[a.util.Id]()));
    if p.n == a.util.LIMIT { println_int(1); } else { println_int(2); }
    if let a.util.Id { n: 1, a: r } = p { println_int(r); }
    println_int(a.util.Pair { l: 1, r: 2 }.r);
    0
}
"#;

fn with_paths(main: &str) -> Vec<(String, String)> {
    let a = [("m", "a"), ("f", "a"), ("k", "3"), ("num", "Int")];
    let b = [("m", "b"), ("f", "b"), ("k", "5"), ("num", "String")];
    vec![
        ("a/util.liy".to_string(), filled(PATHS_UTIL, &a)),
        ("b/util.liy".to_string(), filled(PATHS_UTIL, &b)),
        ("a/only.liy".to_string(), PATHS_ONLY.to_string()),
        ("main.liy".to_string(), main.to_string()),
    ]
}

/// A path names a type, a trait or a constant of one module in every place
/// where a name can be written.
#[test]
fn a_path_names_the_declaration_of_one_module() {
    let expected = [
        "3407", "408", "35", "8", "13", "6", "17", "6", "txt", "10", "22", "12", "8", "6", "1",
        "2", "2", "2",
    ];
    assert_eq!(printed(&as_files(&with_paths(PATHS_MAIN))), expected);
    // The formatter keeps the paths.
    let dir = project(&as_files(&with_paths(PATHS_MAIN)));
    succeeded(aic(&["fmt", "src/main.liy"], dir.path()));
    succeeded(aic(&["fmt", "src/main.liy", "--check"], dir.path()));
    let formatted = fs::read_to_string(dir.path().join("src/main.liy")).expect("read source");
    assert_eq!(printed(&as_files(&with_paths(&formatted))), expected);
}

#[test]
fn a_path_that_names_nothing_is_an_error() {
    let imports =
        "module app.main;\nimport std.vec;\nimport a.util;\nimport b.util;\nimport a.only;\n";
    let alias =
        "E2104 ambiguous module alias 'util': imports 'a.util' and 'b.util' both end in 'util'";
    let cases = [
        (
            "fn f(x: a.util.Nope) -> Int { 1 }",
            "E1228 module 'a.util' has no type 'Nope'",
        ),
        (
            "fn f(x: a.nope.Id) -> Int { 1 }",
            "E2102 module qualifier 'a.nope' is not imported",
        ),
        ("fn f(x: util.Id) -> Int { 1 }", alias),
        ("fn f(x: util.Nope) -> Int { 1 }", alias),
        ("fn f() -> Int { util.LIMIT }", alias),
        (
            "fn f(x: a.util.Hidden) -> Int { 1 }",
            "E2102 type 'a.util.Hidden' is private and not accessible from this module",
        ),
        (
            "fn f() -> Int { a.util.Nope { h: 1 }; 1 }",
            "E1224 module 'a.util' has no type 'Nope'",
        ),
        (
            "fn f() -> Int { a.nope.Id { h: 1 }; 1 }",
            "E2102 module qualifier 'a.nope' is not imported",
        ),
        (
            "fn f() -> Int { a.util.Nope::make(1); 1 }",
            "E1218 unknown callable 'a.util.Nope::make'",
        ),
        (
            "fn f() -> Int { a.util.Meters(1, 2); 1 }",
            "E1213 tuple struct 'a.util.Meters' takes 1 field(s), got 2",
        ),
        (
            "fn f() -> Int { match a.util.Meters(1) { b.util.Meters(n) => 1 } }",
            "E1245 struct pattern 'b.util.Meters' does not match scrutinee type 'a.util.Meters'",
        ),
        (
            "fn f() -> Int { let x: a.util.Id = b.util.Id::make(1); 1 }",
            "E1204 let binding 'x' expected type 'a.util.Id', found 'b.util.Id'",
        ),
        (
            "fn f[T: a.util.Nope](x: T) -> Int { 1 }",
            "E1259 unknown trait bound 'a.util.Nope' on generic parameter 'T'",
        ),
        ("fn f(x: a.) -> Int { 1 }", "E1027 expected path segment"),
        (
            "fn f[Vec](x: vec.Vec[Int], y: Vec) -> Int { 1 }",
            "E2104 type name 'Vec' is ambiguous: module 'std.vec' and a type parameter declare it",
        ),
    ];
    thread::scope(|scope| {
        for (item, expected) in cases {
            scope.spawn(support::corpus::in_new_thread(move || {
                let main = format!("{imports}{item}\nfn main() -> Int {{ 0 }}\n");
                let found = errors(&as_files(&with_paths(&main)));
                assert!(
                    found.iter().any(|error| error == expected),
                    "{item}: {found:?}"
                );
            }));
        }
    });
}

#[test]
fn a_cast_names_the_type_of_its_module() {
    let kinds = "module kinds;\ntype Count = Int;\n\
                 pub fn wide(n: Int8) -> Count { n as Count }\n";
    let main = "module app.main;\nimport kinds;\nimport std.io;\n\
                type Count = Float;\n\
                fn main() -> Int effects { io } capabilities { io } {\n\
                \x20   let n: Int8 = 3;\n\
                \x20   let own: Float = 0.5 + (n as Count);\n\
                \x20   let other: Int = (n as kinds.Count) + kinds.wide(n);\n\
                \x20   println_str(f\"{own} {other}\");\n\
                \x20   0\n\
                }\n";
    assert_eq!(
        printed(&[("kinds.liy", kinds), ("main.liy", main)]),
        ["3.5 6"]
    );
    let main = "module app.main;\nimport kinds;\nfn main() -> Int { true as kinds.Count }\n";
    let errors = errors(&[("kinds.liy", kinds), ("main.liy", main)]);
    assert_eq!(
        errors,
        ["E1305 `as` converts between numeric types only, found 'Bool' as 'kinds.Count'"]
    );
}

/// A name of up to four capitals looked like a type parameter: the bounds of a
/// struct with such a name were not checked, and a closure got no type from it.
#[test]
fn a_type_with_a_short_name_in_capitals_is_no_type_parameter() {
    for name in ["P", "URL", "Point"] {
        let codes = |main: &str| {
            let source = format!(
                "import std.concurrent;\n\
                 struct {name} {{ run: Fn(Int) -> Int }}\n\
                 fn need[T: Send](x: T) -> Int {{ 1 }}\n\
                 fn read(f: Fn({name}) -> Int) -> Int {{ f({name} {{ run: |n: Int| n }}) }}\n\
                 fn same[P](x: P) -> P {{ let f: Fn(P) -> P = |y| y; f(x) }}\n\
                 fn main() -> Int {{ {main} }}\n"
            );
            let errors = errors(&[("main.liy", &source)]);
            errors
                .iter()
                .map(|error| error[..5].to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            codes("read(|p| { let run = p.run; run(1) })"),
            [""; 0],
            "{name}"
        );
        assert_eq!(codes("same(4)"), [""; 0], "{name}");
        let need = codes(&format!("need({name} {{ run: |n: Int| n }})"));
        assert_eq!(need, ["E1258"], "{name}");
    }
}
