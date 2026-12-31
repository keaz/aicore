//! `liyana check --report-ownership`: what the functions of a package cost, for tools.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::slice;

use jsonschema::JSONSchema;
use serde_json::{json, Value};
use tempfile::TempDir;

mod support;

const SCHEMA: &str = include_str!("../docs/agent-tooling/schemas/ownership-report.schema.json");

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().expect("a folder")).expect("make the folder");
    fs::write(path, text).expect("write the file");
}

fn check(folder: &Path, args: &[&str]) -> Output {
    Command::new(support::liyana())
        .arg("check")
        .args(args)
        .current_dir(folder)
        .output()
        .expect("run aic")
}

/// The report for `args`, which must be as the schema says.
fn report(folder: &Path, args: &[&str]) -> (Value, Option<i32>) {
    let out = check(folder, &[args, &["--json"]].concat());
    let text = String::from_utf8_lossy(&out.stdout);
    let report: Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{error}: {text}{}", String::from_utf8_lossy(&out.stderr)));
    let schema: Value = serde_json::from_str(SCHEMA).expect("the schema is JSON");
    let schema = JSONSchema::compile(&schema).expect("a schema");
    if let Err(errors) = schema.validate(&report) {
        let errors: Vec<String> = errors
            .map(|error| format!("{}: {error}", error.instance_path))
            .collect();
        panic!("not as the schema says: {errors:#?}\n{text}");
    }
    (report, out.status.code())
}

fn functions(report: &Value) -> Vec<&Value> {
    let programs = report["programs"].as_array().expect("programs");
    let functions = programs.iter().map(|it| it["functions"].as_array());
    functions.flat_map(|it| it.expect("functions")).collect()
}

fn keys(report: &Value) -> Vec<&str> {
    let functions = functions(report).into_iter();
    functions
        .map(|it| it["key"].as_str().expect("a key"))
        .collect()
}

fn function<'r>(report: &'r Value, key: &str) -> &'r Value {
    let found = functions(report).into_iter().find(|it| it["key"] == key);
    found.unwrap_or_else(|| panic!("no `{key}` in {:?}", keys(report)))
}

/// The report without the version of the compiler and without the hash, which also covers
/// `std`. `LIYANA_BLESS=1` writes the expected file.
fn compare(name: &str, mut report: Value) {
    // Reports with no drain hints have the exact same fields as the 2.0 fixtures.
    assert_eq!(report["schema_version"], "2.1");
    report["schema_version"] = json!("2.0");
    report["compiler_version"] = json!("<version>");
    for program in report["programs"].as_array_mut().into_iter().flatten() {
        assert_eq!(program["digest"].as_str().map(str::len), Some(64));
        program["digest"] = json!("<hash>");
    }
    let text = serde_json::to_string_pretty(&report).expect("JSON") + "\n";
    let path = Path::new("tests/golden/ownership").join(format!("{name}.json"));
    if std::env::var_os("LIYANA_BLESS").is_some() {
        write(Path::new("."), path.to_str().expect("UTF-8"), &text);
    }
    let expected = fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(expected, text, "{}", path.display());
}

const MANIFEST: &str = "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n";

/// A package with the given files.
fn package(files: &[(&str, &str)]) -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    write(folder.path(), "liyana.toml", MANIFEST);
    for (file, text) in files {
        write(folder.path(), file, text);
    }
    folder
}

const SHOP: &[(&str, &str)] = &[
    (
        "src/main.liy",
        r#"module shop.main;
import shop.orders;
import prices.table;
import std.string;

fn main() -> Int {
    let order = orders.order("tea", 2);
    if orders.label(order).len() > 0 { table.price_of("tea") } else { 1 }
}
"#,
    ),
    (
        "src/orders.liy",
        r#"module shop.orders;
import std.vec;

pub struct Order { name: String, amount: Int }

impl Order {
    fn is_large(self) -> Bool { self.amount > 10 }
}

pub fn order(name: String, amount: Int) -> Order {
    Order { name: name, amount: amount }
}

pub fn label(order: Order) -> String {
    f"{order.name}: {order.amount}"
}

// `names` is read again, so the list needs a second owner.
pub fn with(names: Vec[String], name: String) -> Vec[String] {
    let longer = vec.push(names, name);
    if names.len() > 3 { names } else { longer }
}

pub fn first[T](items: Vec[T], other: T) -> T {
    for item in items {
        return item;
    };
    other
}

pub fn first_name(names: Vec[String]) -> String { first(names, "") }

pub fn first_number(numbers: Vec[Int]) -> Int { first(numbers, 0) }

fn inner[T](items: Vec[T]) -> T { items[0] }

fn outer[T](items: Vec[T]) -> T { inner(items) }

pub fn both() -> Int { outer([1, 2]) + outer([[1], [2]])[0] }

pub fn nobody_uses[T](item: T) -> T { item }
"#,
    ),
    (
        "libs/prices/liyana.toml",
        "[package]\nname = \"prices\"\nversion = \"0.1.0\"\nmain = \"src/table.liy\"\n",
    ),
    (
        "libs/prices/src/table.liy",
        "module prices.table;\n\nimport std.string;\n\npub fn price_of(name: String) -> Int { name.len() }\n",
    ),
];

fn shop() -> TempDir {
    let shop = package(SHOP);
    let manifest = format!("{MANIFEST}\n[dependencies]\nprices = {{ path = \"libs/prices\" }}\n");
    write(shop.path(), "liyana.toml", &manifest);
    shop
}

#[test]
fn a_function_without_costs_says_so() {
    let package = package(&[(
        "src/main.liy",
        "module shop.main;\n\nfn double(x: Int) -> Int { x * 2 }\n\nfn main() -> Int { double(0) }\n",
    )]);
    let (report, code) = report(package.path(), &["--report-ownership"]);
    assert_eq!(code, Some(0));
    assert_eq!(report["ok"], true);
    assert_eq!(report["complete"], true);
    assert_eq!(keys(&report), ["shop.main::double", "shop.main::main"]);
    assert_eq!(
        *function(&report, "shop.main::double"),
        json!({
            "key": "shop.main::double", "file": "src/main.liy", "line": 3,
            "possible": [], "unknown": [], "share_count": 0,
        })
    );
    compare("clean", report);
}

#[test]
fn a_function_has_the_costs_of_its_calls_and_each_instance_is_there() {
    let shop = shop();
    let (report, code) = report(shop.path(), &["--report-ownership"]);
    assert_eq!(code, Some(0));
    assert_eq!(report["programs"][0]["package"], "shop");
    assert_eq!(report["programs"][0]["input"], "src/main.liy");
    assert_eq!(
        keys(&report),
        [
            "shop.main::main",
            "shop.orders::Order::is_large",
            "shop.orders::both",
            "shop.orders::first[Int]",
            "shop.orders::first[String]",
            "shop.orders::first_name",
            "shop.orders::first_number",
            "shop.orders::inner[Int]",
            "shop.orders::inner[Vec[Int]]",
            "shop.orders::label",
            "shop.orders::nobody_uses",
            "shop.orders::order",
            "shop.orders::outer[Int]",
            "shop.orders::outer[Vec[Int]]",
            "shop.orders::with",
        ]
    );
    let possible = |key: &str| function(&report, key)["possible"].clone();
    assert_eq!(possible("shop.orders::Order::is_large"), json!([]));
    assert_eq!(possible("shop.orders::order"), json!([]));
    let allocates = |key: &str| {
        let possible = possible(key);
        possible
            .as_array()
            .expect("a list")
            .contains(&json!("allocate"))
    };
    assert!(allocates("shop.orders::label"));
    assert!(allocates("shop.main::main"));
    assert!(!allocates("shop.orders::order"));
    // Only another generic function uses this instance.
    assert_eq!(possible("shop.orders::inner[Int]"), json!([]));
    assert_ne!(possible("shop.orders::inner[Vec[Int]]"), json!([]));
    // Nobody can say what a generic function does without its types.
    let unused = function(&report, "shop.orders::nobody_uses");
    assert_eq!(unused["unknown"], json!(["no_instance"]));
    assert_eq!(report["complete"], false);
    compare("modules", report);
}

#[test]
fn one_function_has_its_places_and_the_ways_to_a_cost() {
    let shop = shop();
    let (report, code) = report(shop.path(), &["--report-ownership", "--function", "main"]);
    assert_eq!(code, Some(0));
    assert_eq!(report["form"], "full");
    assert_eq!(keys(&report), ["shop.main::main"]);
    let main = function(&report, "shop.main::main");
    let sites = main["sites"].as_array().expect("sites");
    // The longest expression that starts at the place: `orders.label(order).len() > 0`.
    let label = sites.iter().find(|it| it["key"] == "operator:gt#1");
    let label = label.unwrap_or_else(|| panic!("no call of `label` in {sites:#?}"));
    assert_eq!(label["calls"], json!(["shop.orders::label"]));
    assert_eq!(label["kind"], "call");
    assert_eq!(label["span"]["line"], 8);
    // The text is made in `label`, and nowhere else.
    let steps = main["witnesses"]["allocate"]["steps"]
        .as_array()
        .expect("steps");
    assert_eq!(steps[0]["function"], "shop.main::main");
    assert_eq!(steps[0]["site"], "operator:gt#1");
    assert_eq!(steps[1]["function"], "shop.orders::label");
    assert_eq!(steps[1]["at"]["file"], "src/orders.liy");
}

#[test]
fn a_function_of_another_package_is_there_on_request() {
    let shop = shop();
    let of = |name: &str| report(shop.path(), &["--report-ownership", "--function", name]).0;
    let price = of("prices.table::price_of");
    let function = function(&price, "prices.table::price_of");
    assert_eq!(function["file"], "libs/prices/src/table.liy");
    let both = of("shop.orders::first");
    assert_eq!(
        keys(&both),
        ["shop.orders::first[Int]", "shop.orders::first[String]"]
    );
    let one = of("shop.orders::first[Int]");
    assert_eq!(keys(&one), ["shop.orders::first[Int]"]);
    let of_std = of("std.vec::vec_len[String]");
    assert_eq!(functions(&of_std)[0]["file"], "std/vec.liy");
}

#[test]
fn a_second_owner_has_its_keeper_and_the_later_use() {
    let shop = shop();
    let (report, _) = report(
        shop.path(),
        &["--report-ownership", "--function", "shop.orders::with"],
    );
    let with = function(&report, "shop.orders::with");
    assert_eq!(with["share_count"], 1);
    let share = &with["shares"][0];
    assert_eq!(share["value"], "'names'");
    assert_eq!(share["kept_by"]["name"], "vec.push");
    assert_eq!(share["reason"], "read_again");
    assert_eq!(share["at"], json!({"line": 20, "column": 27}));
    assert_eq!(share["later_use"]["line"], 21);
    assert_eq!(share["hints"], json!(["move_later_use", "build_new"]));
    let site = with["sites"].as_array().expect("sites").iter();
    let site = site.clone().find(|it| it["key"] == share["site"]);
    assert_eq!(site.expect("the site of the share")["span"]["line"], 20);
}

#[test]
fn the_report_is_equal_in_another_folder() {
    let text = |folder: &Path| {
        let out = check(folder, &["--report-ownership=full", "--json"]);
        assert_eq!(out.status.code(), Some(0));
        String::from_utf8(out.stdout).expect("UTF-8")
    };
    let (one, two) = (shop(), shop());
    let first = text(one.path());
    assert_eq!(first, text(two.path()));
    let name = one.path().file_name().expect("a name").to_string_lossy();
    assert!(!first.contains(&*name), "{first}");
    // From outside, the names are the same.
    let from = one.path().parent().expect("a folder");
    let out = check(from, &[&name, "--report-ownership=full", "--json"]);
    assert_eq!(first, String::from_utf8_lossy(&out.stdout));
}

#[test]
fn a_place_keeps_its_name_when_lines_move() {
    let shop = shop();
    let args = ["--report-ownership=full"];
    let places = |report: &Value| -> Vec<Value> {
        let functions = functions(report).into_iter().map(|function| {
            let sites = function["sites"].as_array().expect("sites").iter();
            let sites: Vec<Value> = sites
                .map(|it| json!([it["key"], it["operations"], it["calls"], it["in_loop"]]))
                .collect();
            json!([function["key"], sites, function["possible"]])
        });
        functions.collect()
    };
    let (before, _) = report(shop.path(), &args);
    let (_, orders) = SHOP[1];
    let moved = orders.replace("pub fn", "// One more line.\n\npub fn");
    write(shop.path(), "src/orders.liy", &moved);
    let (after, _) = report(shop.path(), &args);
    assert_eq!(places(&before), places(&after));
    assert_ne!(
        before["programs"][0]["digest"],
        after["programs"][0]["digest"]
    );
}

/// The compiler makes `std.vec.push(items, 1)` out of `items.push(1)`.
#[test]
fn a_method_of_a_list_has_the_name_of_its_module() {
    let package = package(&[(
        "src/main.liy",
        "module shop.main;\n\nimport std.vec;\n\n\
         fn more(items: Vec[Int]) -> Vec[Int] { items.push(1) }\n\
         fn main() -> Int { more([]).len() }\n",
    )]);
    let (report, code) = report(
        package.path(),
        &["--report-ownership", "--function", "more"],
    );
    assert_eq!(code, Some(0));
    let more = function(&report, "shop.main::more");
    let sites = more["sites"].as_array().expect("sites").iter();
    let keys: Vec<_> = sites.map(|it| &it["key"]).collect();
    assert_eq!(keys, ["name:vec#1"]);
}

#[test]
fn a_program_with_errors_has_no_answers() {
    let package = package(&[(
        "src/main.liy",
        "module shop.main;\n\nfn main() -> Int { \"no number\" }\n",
    )]);
    let (report, code) = report(package.path(), &["--report-ownership"]);
    assert_eq!(code, Some(1));
    assert_eq!(report["ok"], false);
    assert_eq!(report["complete"], false);
    assert_eq!(report["programs"], Value::Null);
    let first = &report["diagnostics"][0];
    assert_eq!(first["severity"], "error");
    assert_eq!(first["spans"][0]["file"], "src/main.liy");
    let out = check(package.path(), &["--report-ownership"]);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("ownership: not computed, because the program has errors"));
    compare("invalid", report);
}

#[test]
fn an_unknown_function_is_an_error_with_a_similar_name() {
    let shop = shop();
    let (report, code) = report(shop.path(), &["--report-ownership", "--function", "lable"]);
    assert_eq!(code, Some(1));
    assert_eq!(report["ok"], false);
    assert_eq!(report["complete"], false);
    assert_eq!(report["error"]["code"], "function_not_found");
    assert_eq!(report["error"]["details"], json!(["label"]));
}

#[test]
fn code_that_the_compiler_does_not_know_has_a_reason() {
    let package = package(&[(
        "src/main.liy",
        r#"module shop.main;

extern "C" fn labs(x: Int) -> Int effects { };

fn size(x: Int) -> Int { unsafe { labs(x) } }

pub fn run(change: Fn(Int) -> Int) -> Int { change(1) }

fn main() -> Int { size(0) }
"#,
    )]);
    let args = ["--report-ownership=full", "--profile", "library"];
    let (report, code) = report(package.path(), &args);
    assert_eq!(code, Some(0));
    assert_eq!(report["profile"], "library");
    assert_eq!(report["complete"], false);
    let size = function(&report, "shop.main::size");
    assert_eq!(size["unknown"], json!(["extern"]));
    assert_eq!(size["reasons"][0]["name"], "labs");
    let run = function(&report, "shop.main::run");
    // The function owns `change`, so it also releases what `change` holds.
    assert_eq!(run["unknown"], json!(["function_value", "contents"]));
    compare("incomplete", report);
}

/// The compiler adds the function that checks an invariant and the one with the value of
/// a constant.
#[test]
fn an_invariant_has_its_own_costs_and_a_constant_has_none() {
    let package = package(&[(
        "src/main.liy",
        r#"module shop.main;

import std.string;

const GREETING: String = "good " + "day";

struct Label {
    text: String,
} invariant (text + "!").len() > 1

impl Label {
    const FIRST: String = "tea" + "s";

    fn change(&mut self, text: String) -> () { self.text = text; }
}

fn main() -> Int {
    let mut label = Label { text: GREETING };
    label.change(Label::FIRST);
    label.text.len()
}
"#,
    )]);
    let (report, code) = report(package.path(), &["--report-ownership=full"]);
    assert_eq!(code, Some(0));
    assert_eq!(report["complete"], true);
    let invariant = "shop.main::Label::invariant";
    let change = "shop.main::Label::change";
    assert_eq!(keys(&report), [change, invariant, "shop.main::main"]);
    let way = |of: &str| {
        let function = function(&report, of);
        let steps = function["witnesses"]["allocate"]["steps"].as_array();
        let steps = steps.expect("a way to the operation").iter();
        steps
            .map(|step| (step["function"].clone(), step["site"].clone()))
            .collect::<Vec<_>>()
    };
    let check = (json!(invariant), json!("operator:gt#1"));
    assert_eq!(way(invariant), slice::from_ref(&check));
    assert_eq!(
        way(change),
        [(json!(change), json!("assign:self#1")), check]
    );
}

#[test]
fn options_that_do_not_fit_are_refused() {
    let shop = shop();
    for args in [
        &["--function", "main"][..],
        &["--profile", "library"],
        &["--report-ownership", "--report-shares"],
        &["--report-ownership", "--sarif"],
        &["--report-ownership", "--show-holes"],
        &["--report-ownership=long"],
    ] {
        assert_eq!(check(shop.path(), args).status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn a_check_without_the_report_stays_as_it_was() {
    let shop = shop();
    let out = check(shop.path(), &["--json"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "[]");
    let out = check(shop.path(), &["--report-shares", "--json"]);
    let shares: Value = serde_json::from_slice(&out.stdout).expect("JSON");
    assert_eq!(shares["phase"], "check");
    assert!(shares.get("programs").is_none());
    assert_eq!(shares["shares"].as_array().map(Vec::len), Some(3));
}

#[test]
fn no_two_functions_have_the_same_key() {
    let folder = tempfile::tempdir().expect("a folder");
    let source = r#"module keys;
import std.string;
import std.vec;
trait Show[T] { fn text(self: T) -> String; fn twice(self: T) -> Int { let n = |x: Int| -> Int { x * 2 }; n(self.text().len()) } }
impl Show[Vec[Int]] { fn text(self: Vec[Int]) -> String { "a" } }
impl Show[Vec[String]] { fn text(self: Vec[String]) -> String { "b" } }
struct Stack[T] { items: Vec[T] }
impl[T] Stack[T] { fn size(self) -> Int { self.items.len() } }
impl Stack[Int] { fn total(self) -> Int { self.items.len() + 1 } }
impl Stack[String] { fn total(self) -> Int { self.items.len() + 2 } }
fn both[T](value: T) -> Int { let a = |x: Int| -> Int { let b = |y: Int| -> Int { y }; b(x) }; let c = |x: Int| -> Int { x }; let _ = value; a(1) + c(2) }
fn main() -> Int {
    let numbers: Vec[Int] = [1];
    let texts: Vec[String] = ["a"];
    let sizes = Stack { items: numbers }.size() + Stack { items: numbers }.total() + Stack { items: texts }.total();
    numbers.twice() + texts.twice() + sizes + both(1) + both("a")
}
"#;
    write(folder.path(), "keys.liy", source);
    let (first, code) = report(folder.path(), &["keys.liy", "--report-ownership=full"]);
    assert_eq!(code, Some(0), "{first:#}");
    let expected = [
        "Show::twice::closure#1[Vec[Int]]",
        "Show::twice::closure#1[Vec[String]]",
        "Show::twice[Vec[Int]]",
        "Show::twice[Vec[String]]",
        "Show[Vec[Int]]::text",
        "Show[Vec[Int]]::twice",
        "Show[Vec[String]]::text",
        "Show[Vec[String]]::twice",
        "Stack::size[Int]",
        "Stack[Int]::total",
        "Stack[String]::total",
        "both::closure#1[Int]",
        "both::closure#1[String]",
        "both::closure#2[Int]",
        "both::closure#2[String]",
        "both::closure#3[Int]",
        "both::closure#3[String]",
        "both[Int]",
        "both[String]",
        "main",
    ];
    assert_eq!(keys(&first), expected.map(|key| format!("keys::{key}")));

    // Line breaks change no key.
    let lines = source
        .replace("; ", ";\n    ")
        .replace("{ let", "{\n    let");
    write(folder.path(), "keys.liy", &lines);
    let (second, _) = report(folder.path(), &["keys.liy", "--report-ownership=full"]);
    assert_eq!(keys(&second), keys(&first));

    // A name gives all functions that have it, and a key one of them.
    for (name, count) in [("Stack::total", 2), ("keys::Stack[Int]::total", 1)] {
        let args = ["keys.liy", "--report-ownership", "--function", name];
        assert_eq!(keys(&report(folder.path(), &args).0).len(), count, "{name}");
    }
}

/// A loop that fills a list, and what the report says about it.
struct Filled {
    name: &'static str,
    parameters: &'static str,
    body: &'static str,
    count: &'static str,
    bound: Option<&'static str>,
    suggestion: Option<&'static str>,
    reasons: &'static [&'static str],
}

const fn filled(
    name: &'static str,
    parameters: &'static str,
    body: &'static str,
    count: &'static str,
    bound: Option<&'static str>,
) -> Filled {
    Filled {
        name,
        parameters,
        body,
        count,
        bound,
        suggestion: None,
        reasons: &[],
    }
}

impl Filled {
    const fn suggests(self, suggestion: &'static str) -> Self {
        Self {
            suggestion: Some(suggestion),
            ..self
        }
    }

    const fn because(self, reasons: &'static [&'static str]) -> Self {
        Self { reasons, ..self }
    }
}

/// Each function starts with an empty list `v` and returns it, unless the body says
/// something else.
const FILLED: &[Filled] = &[
    // The number is known.
    filled("open", "n: Int", "for i in 0..n { v = vec.push(v, i); }", "exact", Some("n"))
        .suggests("v = vec.reserve(v, n);"),
    filled("closed", "n: Int", "for i in 0..=n { v = v.push(i); }", "exact", Some("n + 1"))
        .suggests("v = v.reserve(n + 1);"),
    filled("from_one", "n: Int", "for i in 1..=n { v = vec.push(v, i); }", "exact", Some("n"))
        .suggests("v = vec.reserve(v, n);"),
    filled("from_below", "n: Int", "for i in -2..n { v = vec.push(v, i); }", "exact", Some("n + 2"))
        .suggests("v = vec.reserve(v, n + 2);"),
    filled("product", "n: Int, m: Int", "for i in 0..=(n + 1) * m { v = vec.push(v, i); }", "exact", Some("((n + 1) * m) + 1"))
        .suggests("v = vec.reserve(v, ((n + 1) * m) + 1);"),
    filled("in_parentheses", "n: Int, m: Int", "for i in 0..(n + 1) * (m + 1) { v = vec.push(v, i); }", "exact", Some("(n + 1) * (m + 1)"))
        .suggests("v = vec.reserve(v, (n + 1) * (m + 1));"),
    filled("two_lines", "n: Int, m: Int", "for i in 0..n\n        + m { v = vec.push(v, i); }", "exact", Some("n + m"))
        .suggests("v = vec.reserve(v, n + m);"),
    filled("field", "size: Size", "for i in 0..size.width { v = vec.push(v, i); }", "exact", Some("size.width"))
        .suggests("v = vec.reserve(v, size.width);"),
    filled("constant", "", "for i in 0..LIMIT { v = vec.push(v, i); }", "exact", Some("LIMIT"))
        .suggests("v = vec.reserve(v, LIMIT);"),
    filled("numbers", "", "for i in 10..110 { v = vec.push(v, i); }", "exact", Some("100"))
        .suggests("v = vec.reserve(v, 100);"),
    filled("length", "o: Vec[Int]", "for i in 0..o.len() { v = vec.push(v, o[i]); }", "exact", Some("o.len()"))
        .suggests("v = vec.reserve(v, o.len());"),
    // A length is not below 0, so this cannot overflow.
    filled("rest", "o: Vec[Int]", "for i in 1..o.len() { v = vec.push(v, o[i]); }", "exact", Some("o.len() - 1"))
        .suggests("v = vec.reserve(v, o.len() - 1);"),
    filled("reads", "n: Int", "for i in 0..n { v = vec.push(v, if v.len() > 1 { v[i - 1] } else { v.len }); }", "exact", Some("n"))
        .suggests("v = vec.reserve(v, n);"),
    filled("next_after", "n: Int", "for i in 0..n { v = vec.push(v, i); if i > 7 { continue; } }", "exact", Some("n"))
        .suggests("v = vec.reserve(v, n);"),
    filled("inner_exits", "n: Int", "'all: for i in 0..n { v = vec.push(v, i); while i > 7 { break; } for j in 0..i { if j > 3 { continue 'all; } } }", "exact", Some("n"))
        .suggests("v = vec.reserve(v, n);"),
    filled("own_return", "n: Int", "for i in 0..n { let f = |x: Int| -> Int { return x; }; v = vec.push(v, f(i)); }", "exact", Some("n"))
        .suggests("v = vec.reserve(v, n);"),
    // The statement has the form of the call, and not of the text around it.
    filled("outpush", "", "let mut outpush: Vec[Int] = vec.new_vec(); for i in 0..8 { outpush = outpush.push(i); }; v = outpush;", "exact", Some("8"))
        .suggests("outpush = outpush.reserve(8);"),
    filled("pushed", "", "let mut pushed: Vec[Int] = []; for i in 0..8 { pushed = vec.push(pushed, i); }; v = pushed;", "exact", Some("8"))
        .suggests("pushed = vec.reserve(pushed, 8);"),
    filled("named_vec", "", "let mut vec: Vec[Int] = []; for i in 0..8 { vec = vec.push(i); }; v = vec;", "exact", Some("8"))
        .suggests("vec = vec.reserve(8);"),
    filled("other_type_name", "", "let mut w: Numbers = []; for i in 0..8 { w = w.push(i); }; v = w;", "exact", Some("8"))
        .suggests("w = w.reserve(8);"),
    filled("whole_path", "n: Int", "for i in 0..n { v = std.vec.push(v, i); }", "exact", Some("n"))
        .suggests("v = std.vec.reserve(v, n);"),
    // The program has a function `reserve` of its own.
    filled("only_the_name", "n: Int", "for i in 0..n { v = push(v, i); }", "exact", Some("n"))
        .suggests("v = std.vec.reserve(v, n);"),
    filled("own_line", "n: Int", "for i in 0..n { v = v // push it\n        .push(i); }", "exact", Some("n"))
        .suggests("v = v.reserve(n);"),
    filled("comments", "n: Int, m: Int", "for i in 0..n /* all */ + // and more\n        m { v = vec.push(v, i); }", "exact", Some("n + m"))
        .suggests("v = vec.reserve(v, n + m);"),
    filled("two_constants", "", "for i in LOWEST..=LIMIT { v = vec.push(v, i); }", "exact", Some("LIMIT - LOWEST + 1"))
        .suggests("v = vec.reserve(v, LIMIT - LOWEST + 1);"),
    filled("less_a_constant", "", "for i in 1..DOUBLE { v = vec.push(v, i); }", "exact", Some("DOUBLE - 1"))
        .suggests("v = vec.reserve(v, DOUBLE - 1);"),
    filled("hidden_constant", "n: Int", "let FEW = n; for i in 0..FEW { v = vec.push(v, i); }", "exact", Some("FEW"))
        .suggests("v = vec.reserve(v, FEW);"),
    filled("no_std", "n: Int", "let std = n; for i in 0..std { v = push(v, i); }", "exact", Some("std"))
        .because(&["name_taken"]),
    // The room makes no difference.
    filled("few_of_a_constant", "", "for i in 0..FEW { v = vec.push(v, i); }", "exact", Some("FEW"))
        .because(&["few_elements"]),
    filled("few", "", "for i in 0..4 { v = vec.push(v, i); }", "exact", Some("4"))
        .because(&["few_elements"]),
    filled("empty", "", "for i in 3..3 { v = vec.push(v, i); }", "exact", Some("0"))
        .because(&["few_elements"]),
    filled("descending", "", "for i in 9..2 { v = vec.push(v, i); }", "exact", Some("0"))
        .because(&["few_elements"]),
    // The program has the statement already.
    filled("reserved", "n: Int", "v = vec.reserve(v, n); for i in 0..n { v = vec.push(v, i); }", "exact", Some("n"))
        .because(&["has_room"]),
    filled("with_capacity", "n: Int", "let mut w: Vec[Int] = vec.new_vec_with_capacity(9); for i in 0..n { w = vec.push(w, i); }; v = w;", "exact", Some("n"))
        .because(&["has_room"]),
    // The number can be too large for an `Int`, and the loop has no turn.
    filled("two_ends", "a: Int, b: Int", "for i in a..b { v = vec.push(v, i); }", "exact", Some("b - a"))
        .because(&["count_can_overflow"]),
    filled("both_ends", "a: Int, b: Int", "for i in a..=b { v = vec.push(v, i); }", "exact", Some("b - a + 1"))
        .because(&["count_can_overflow"]),
    filled("less_one", "n: Int", "for i in 1..n { v = vec.push(v, i); }", "exact", Some("n - 1"))
        .because(&["count_can_overflow"]),
    filled("from_the_lowest", "n: Int", "for i in -9223372036854775808..=n { v = vec.push(v, i); }", "exact", None)
        .because(&["count_can_overflow"]),
    // No `Vec` has room for so many elements, and the last three are no `Int`.
    filled("one_too_many", "", "for i in 0..1099511627776 { v = vec.push(v, i); }", "exact", Some("1099511627776"))
        .because(&["count_too_large"]),
    filled("largest_int", "", "for i in 0..LARGEST { v = vec.push(v, i); }", "exact", Some("LARGEST"))
        .because(&["count_too_large"]),
    filled("above_the_largest", "", "for i in 0..=9223372036854775807 { v = vec.push(v, i); }", "exact", None)
        .because(&["count_too_large"]),
    filled("above_a_constant", "", "for i in 0..=LARGEST { v = vec.push(v, i); }", "exact", None)
        .because(&["count_too_large"]),
    filled("each_int", "", "for i in -9223372036854775808..=9223372036854775807 { v = vec.push(v, i); }", "exact", None)
        .because(&["count_too_large"]),
    // The end of the range has no text for the place before the loop.
    filled("called", "n: Int", "for i in 0..twice(n) { v = vec.push(v, i); }", "exact", None)
        .because(&["bound_has_work"]),
    filled("small_constant", "", "for i in 0u8..SMALL { v = vec.push(v, i as Int); }", "exact", None)
        .because(&["bound_not_int"]),
    filled("small_type", "n: UInt8", "for i in 0..n { v = vec.push(v, i as Int); }", "exact", None)
        .because(&["bound_not_int"]),
    // The list is not a new one.
    filled("older", "o: Vec[Int], n: Int", "v = o; for i in 0..n { v = vec.push(v, i); }", "exact", Some("n"))
        .suggests("v = vec.reserve(v, n);")
        .because(&["used_before"]),
    filled("has_other_name", "n: Int", "let w = v; for i in 0..n { v = vec.push(v, i); }; v = vec.append(v, w);", "exact", Some("n"))
        .suggests("v = vec.reserve(v, n);")
        .because(&["used_before"]),
    filled("in_a_closure", "n: Int", "let f = || -> Int { v.len() }; for i in 0..n { v = vec.push(v, i); }; let _ = f();", "exact", Some("n"))
        .suggests("v = vec.reserve(v, n);")
        .because(&["used_before"]),
    filled("not_empty", "n: Int", "let mut w = [1, 2]; for i in 0..n { w = vec.push(w, i); }; v = w;", "exact", Some("n"))
        .suggests("w = vec.reserve(w, n);")
        .because(&["not_empty"]),
    filled("inner", "n: Int", "for i in 0..n { for j in 0..n { v = vec.push(v, i * j); } }", "exact", Some("n"))
        .because(&["inner_loop"]),
    // The loop can push fewer.
    filled("sometimes", "n: Int", "for i in 0..n { if i % 2 == 0 { v = vec.push(v, i); } }", "at_most", Some("n"))
        .because(&["conditional_push"]),
    filled("arm", "n: Int", "for i in 0..n { match i { 0 => (), _ => { v = vec.push(v, i); }, }; }", "at_most", Some("n"))
        .because(&["conditional_push"]),
    filled("breaks", "n: Int", "for i in 0..n { if i == 7 { break; } v = vec.push(v, i); }", "at_most", Some("n"))
        .because(&["early_exit"]),
    filled("breaks_after", "n: Int", "for i in 0..n { v = vec.push(v, i); if i == 7 { break; } }", "at_most", Some("n"))
        .because(&["early_exit"]),
    filled("next_before", "n: Int", "for i in 0..n { if i == 7 { continue; } v = vec.push(v, i); }", "at_most", Some("n"))
        .because(&["early_exit"]),
    filled("returns", "n: Int", "for i in 0..n { if i == 7 { return v; } v = vec.push(v, i); }", "at_most", Some("n"))
        .because(&["early_exit"]),
    // Nobody knows the number.
    filled("two_pushes", "n: Int", "for i in 0..n { v = vec.push(v, i); v = vec.push(v, i); }", "unknown", None)
        .because(&["several_pushes"]),
    filled("chain", "n: Int", "for i in 0..n { v = v.push(i).push(i); }", "unknown", None)
        .because(&["several_pushes"]),
    filled("push_in_both", "n: Int", "for i in 0..n { v = vec.push(v, i); for j in 0..i { v = vec.push(v, j); } }", "unknown", None)
        .because(&["several_pushes"]),
    filled("sees_capacity", "n: Int", "for i in 0..n { v = vec.push(v, vec.vec_cap(v)); }", "unknown", None)
        .because(&["list_used"]),
    filled("keeps", "n: Int", "let mut all: Vec[Vec[Int]] = []; for i in 0..n { v = vec.push(v, i); all = vec.push(all, v); }; let _ = all;", "unknown", None)
        .because(&["list_used"]),
    filled("cleared", "n: Int", "for i in 0..n { if i == 7 { v = []; } v = vec.push(v, i); }", "unknown", None)
        .because(&["list_used"]),
    filled("while_loop", "n: Int", "let mut i = 0; while i < n { v = vec.push(v, i); i += 1; }", "unknown", None)
        .because(&["not_a_range"]),
    filled("items", "o: Vec[Int]", "for x in o { v = vec.push(v, x); }", "unknown", None)
        .because(&["not_a_range"]),
    filled(
        "plain_loop",
        "n: Int",
        "let mut i = 0; loop { if i == n { break; } v = vec.push(v, i); i += 1; }",
        "unknown",
        None,
    )
    .because(&["not_a_range"]),
];

impl Filled {
    fn function(&self, body: &str) -> String {
        format!(
            "fn {}({}) -> Vec[Int] {{\n    let mut v: Vec[Int] = [];\n    {body}\n    v\n}}\n",
            self.name, self.parameters
        )
    }

    /// The function with the statement before its loop.
    fn advised(&self, suggestion: &str) -> String {
        let label = self.body.find("'all: ");
        let around = label.or_else(|| self.body.find("for "));
        let (before, after) = self.body.split_at(around.expect("a loop"));
        self.function(&format!("{before}{suggestion} {after}"))
    }

    /// A line of `main` that shows the elements for the number `n`. The capacity too when
    /// the list is a new one.
    fn shown(&self) -> String {
        let arguments = match self.parameters {
            "" => "",
            "n: Int" => "n",
            "n: Int, m: Int" => "n, 3",
            "size: Size" => "Size { width: n }",
            "o: Vec[Int]" => "some(n)",
            "o: Vec[Int], n: Int" => "some(3), n",
            other => panic!("no arguments for `{other}`"),
        };
        let name = self.name;
        let capacity = match self.reasons {
            [] => "vec.vec_cap(v)",
            _ => "0",
        };
        format!(
            "        let v = {name}({arguments});\n        \
             println_str(f\"{name} {{n}} {{v.len()}} {{sum(v)}} {{{capacity}}}\");\n"
        )
    }
}

fn output_of(folder: &Path, source: &str) -> String {
    write(folder, "lists.liy", source);
    let out = Command::new(support::liyana())
        .args(["run", "lists.liy"])
        .current_dir(folder)
        .output()
        .expect("run aic");
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}\n{source}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn a_loop_that_fills_a_list_has_its_number_or_the_reason() {
    let shown = FILLED.iter().filter(|it| it.suggestion.is_some());
    let shown: String = shown.map(Filled::shown).collect();
    let mut source = format!(
        "module lists;
import std.io;
import std.vec;
struct Size {{ width: Int }}
const LIMIT: Int = 100;
const DOUBLE: Int = LIMIT * 2;
const LOWEST: Int = -7;
const FEW: Int = 3;
const LARGEST: Int = 9223372036854775807;
const SMALL: UInt8 = 9;
type Numbers = Vec[Int];
fn reserve(v: Vec[Int], n: Int) -> Vec[Int] {{ vec.push(v, n) }}
fn twice(n: Int) -> Int {{ n * 2 }}
fn some(n: Int) -> Vec[Int] {{
    let mut v: Vec[Int] = [];
    while v.len() < n {{ v = vec.push(v, 7); }}
    v
}}
fn sum(v: Vec[Int]) -> Int {{
    let mut sum = 0;
    for i in 0..v.len() {{ sum += v[i] * (i + 1); }}
    sum
}}
fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    for n in [-9, -1, 0, 1, 4, 5, 8, 9, 100, 1025] {{
{shown}    }}
    0
}}
"
    );
    let mut lines = Vec::new();
    for it in FILLED {
        lines.push(source.lines().count() + 3);
        source += &it.function(it.body);
    }
    let folder = tempfile::tempdir().expect("a folder");
    write(folder.path(), "lists.liy", &source);
    let (full, code) = report(folder.path(), &["lists.liy", "--report-ownership=full"]);
    assert_eq!(code, Some(0), "{:#}", full["diagnostics"]);
    let mut advised = source.clone();
    for (it, line) in FILLED.iter().zip(lines) {
        let lists = &function(&full, &format!("lists::{}", it.name))["lists"];
        // `keeps` fills a second list.
        let list = lists.as_array().expect("lists").first();
        let list = list.unwrap_or_else(|| panic!("no list in `{}`", it.name));
        let expected = json!([it.count, it.bound, it.suggestion, it.reasons]);
        let found = json!([
            list["count"],
            list["bound"],
            list["suggestion"],
            list["reasons"]
        ]);
        assert_eq!(found, expected, "{}: {}", it.name, it.body);
        assert_eq!(list["type"], "Vec[Int]", "{}", it.name);
        assert_eq!(list["loop"]["line"], line, "{}", it.name);
        if let Some(suggestion) = it.suggestion {
            advised = advised.replace(&it.function(it.body), &it.advised(suggestion));
        }
    }
    // The statements change no element, no length and no capacity after the loop.
    let before = output_of(folder.path(), &source);
    assert_ne!(source, advised);
    assert_eq!(before, output_of(folder.path(), &advised));
    assert_eq!(
        before.lines().count(),
        10 * shown.matches("println_str").count()
    );
}

#[test]
fn a_method_reserve_of_the_program_is_not_the_one_to_call() {
    let folder = tempfile::tempdir().expect("a folder");
    let source = |statement: &str| {
        format!(
            "import std.io;\nimport std.vec;\n\n\
             trait Room[T] {{ fn reserve(self: T, more: Int) -> T; }}\n\
             impl Room[Vec[Int]] {{\n    \
             fn reserve(self: Vec[Int], more: Int) -> Vec[Int] {{ self.push(more) }}\n}}\n\n\
             fn main() -> Int effects {{ io }} capabilities {{ io }} {{\n    \
             let mut v: Vec[Int] = [];\n{statement}    \
             for i in 0..8 {{ v = v.push(i); }};\n    print_int(v.len());\n    0\n}}\n"
        )
    };
    write(folder.path(), "lists.liy", &source(""));
    let (full, _) = report(folder.path(), &["lists.liy", "--report-ownership=full"]);
    let list = &function(&full, "main")["lists"][0];
    assert_eq!(list["suggestion"], "v = std.vec.reserve(v, 8);");
    let advised = source("    v = std.vec.reserve(v, 8);\n");
    assert_eq!(output_of(folder.path(), &advised), "8\n");
    // The method adds an element.
    let wrong = source("    v = v.reserve(8);\n");
    assert_eq!(output_of(folder.path(), &wrong), "9\n");
}

#[test]
fn the_largest_advice_compiles() {
    let folder = tempfile::tempdir().expect("a folder");
    let source = |statement: &str| {
        format!(
            "import std.vec;\n\nfn main() -> Int {{\n    let mut v: Vec[Int] = [];\n    \
             {statement}\n    for i in 0..1099511627775 {{ v = v.push(i); }};\n    v.len()\n}}\n"
        )
    };
    write(folder.path(), "lists.liy", &source(""));
    let (full, _) = report(folder.path(), &["lists.liy", "--report-ownership=full"]);
    let list = &function(&full, "main")["lists"][0];
    let suggestion = "v = v.reserve(1099511627775);";
    assert_eq!(list["suggestion"], suggestion);
    assert_eq!(list["elements"], 1_099_511_627_775_u64);
    write(folder.path(), "lists.liy", &source(suggestion));
    assert_eq!(check(folder.path(), &["lists.liy"]).status.code(), Some(0));
}

#[test]
fn a_loop_in_a_closure_belongs_to_the_function_and_a_type_parameter_keeps_its_name() {
    let folder = tempfile::tempdir().expect("a folder");
    write(
        folder.path(),
        "lists.liy",
        r#"module lists;
import std.vec;

fn copies[T](item: T, n: Int) -> Vec[T] {
    let mut all: Vec[T] = [];
    for _ in 0..n { all = vec.push(all, item); }
    all
}

fn main() -> Int {
    let make = |m: Int| -> Int {
        let mut v: Vec[Int] = [];
        for i in 0..1000 { v = vec.push(v, i + m); }
        v.len()
    };
    make(1) + copies("a", 3).len() + copies(1, 3).len()
}
"#,
    );
    let (full, code) = report(folder.path(), &["lists.liy", "--report-ownership=full"]);
    assert_eq!(code, Some(0));
    let list = json!([{
        "list": "v",
        "type": "Vec[Int]",
        "loop": {"line": 13, "column": 9},
        "push": {"line": 13, "column": 32},
        "count": "exact",
        "bound": "1000",
        "elements": 1000,
        "suggestion": "v = vec.reserve(v, 1000);",
        "reasons": []
    }]);
    assert_eq!(function(&full, "lists::main")["lists"], list);
    assert_eq!(
        function(&full, "lists::main::closure#1")["lists"],
        json!([])
    );
    for instance in ["lists::copies[Int]", "lists::copies[String]"] {
        assert_eq!(
            function(&full, instance)["lists"][0]["type"],
            "Vec[T]",
            "{instance}"
        );
    }
    let text = check(folder.path(), &["lists.liy", "--report-ownership=full"]);
    let text = String::from_utf8_lossy(&text.stdout);
    let line =
        "  13:9 a loop fills 'v' with exactly 1000; before the loop: v = vec.reserve(v, 1000);\n";
    assert!(text.contains(line), "{text}");
    // The short form has no places.
    let (short, _) = report(folder.path(), &["lists.liy", "--report-ownership"]);
    assert_eq!(function(&short, "lists::main").get("lists"), None);
}

#[test]
fn a_drain_suggestion_runs_in_order_and_empties_the_collection() {
    let source = r#"module drains;

import std.io;
import std.iterator;
import std.map;
import std.set;
import std.vec;

fn maps(n: Int) -> Int {
    let mut items: Map[Int, Int] = map.new_map();
    for i in 0..n { items = map.insert(items, n-i, n-i); };
    let mut sum = 0;
    /* Σ */ loop {
        let step = iterator.map_next(items);
        items = step.iter;
        let Some(entry) = step.item else { break; };
        // Keep the order visible.
        sum = sum * 10 + entry.value;
    };
    if map.size(items) == 0 { sum } else { -1 }
}

fn sets(n: Int) -> Int {
    let mut items: Set[Int] = set.new_set();
    for i in 0..n { items = set.add(items, n-i); };
    let mut sum = 0;
    loop {
        let next = iterator.set_next(items);
        items = next.iter;
        let Some(value) = next.item else { break };
        sum = sum * 10;
        sum += value;
    };
    if set.set_size(items) == 0 { sum } else { -1 }
}

fn main() -> Int effects { io } capabilities { io } {
    for n in [0,1,7] { print_int(maps(n)); print_int(sets(n)); };
    0
}
"#;
    let folder = tempfile::tempdir().expect("a folder");
    let root = folder.path();
    write(root, "drains.liy", source);
    let args = &["drains.liy", "--report-ownership=full"];
    let (full, exit) = report(root, args);
    assert_eq!(exit, Some(0), "{:#}", full["diagnostics"]);
    assert_eq!(full["schema_version"], "2.1");
    let (short, _) = report(root, &["drains.liy", "--report-ownership"]);
    assert!(functions(&short).iter().all(|f| f.get("drains").is_none()));
    let offset = |line: &Value, column: &Value| {
        let mut lines = source.split_inclusive('\n');
        let start: usize = lines
            .by_ref()
            .take(line.as_u64().unwrap() as usize - 1)
            .map(str::len)
            .sum();
        let line = lines.next().expect("a line");
        start
            + line
                .chars()
                .take(column.as_u64().unwrap() as usize - 1)
                .map(char::len_utf8)
                .sum::<usize>()
    };
    let shown = check(root, args);
    let text = String::from_utf8(shown.stdout).expect("text");
    assert!(
        text.contains("repeated map_next") && text.contains("repeated set_next"),
        "{text}"
    );
    let mut advised = source.to_string();
    // Apply edits from the end of the file toward the start.
    for (name, next, operation) in [
        ("sets", "set_next", "items = std.set.discard(items, value);"),
        (
            "maps",
            "map_next",
            "items = std.map.remove(items, entry.key);",
        ),
    ] {
        let hints = &function(&full, &format!("drains::{name}"))["drains"];
        let [hint] = hints.as_array().expect("drains").as_slice() else {
            panic!("{hints}")
        };
        assert_eq!(hint["next"], next);
        assert_eq!(hint["collection"], "items");
        let span = &hint["span"];
        let start = offset(&span["line"], &span["column"]);
        let end = offset(&span["end_line"], &span["end_column"]);
        let original = &source[start..end];
        assert!(original.starts_with("loop {") && original.ends_with('}'));
        let replacement = hint["suggestion"].as_str().expect("the change");
        assert!(replacement.contains(operation), "{replacement}");
        advised.replace_range(start..end, replacement);
    }
    assert!(advised.contains("// Keep the order visible."));
    let run = |text: &str| {
        write(root, "drains.liy", text);
        let out = Command::new(support::liyana())
            .args(["run", "--check-leaks", "drains.liy"])
            .current_dir(root)
            .output()
            .expect("run");
        assert!(
            out.status.success(),
            "{}\n{text}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).expect("UTF-8")
    };
    assert_eq!(run(source), "0\n0\n1\n1\n1234567\n1234567\n");
    assert_eq!(run(&advised), "0\n0\n1\n1\n1234567\n1234567\n");
    let (fixed, exit) = report(root, args);
    assert_eq!(exit, Some(0));
    assert!(functions(&fixed).iter().all(|f| f.get("drains").is_none()));
}

#[test]
fn a_drain_that_needs_its_next_step_has_no_suggestion() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut source = String::from(
        r#"module unsafe_drains;
import std.iterator;
import std.map;
import std.set;
import std.vec;

fn single() -> Int {
    let mut values: Set[Int] = set.new_set();
    values = set.add(values, 1);
    let done = iterator.set_next(values);
    set.set_size(done.iter)
}

fn ordinary() -> Int {
    let mut values: Set[Int] = set.new_set();
    values = set.add(values, 2);
    values.iter().collect().len()
}

fn changes_set() -> Int {
    let mut items: Set[Int] = set.new_set();
    items = set.add(items, 1);
    let mut sum = 0;
    loop {
        let step = iterator.set_next(items);
        items = step.iter;
        let Some(item) = step.item else { break; };
        sum += item;
        items = set.discard(items, 2);
    };
    sum
}

fn main() -> Int { single() + ordinary() - 1 }
"#,
    );
    let template = r#"
fn EXAMPLE() -> Int {
    let mut items: Map[Int, Int] = map.new_map();
    items = map.insert(items, 1, 42);
    let mut sum = 0;
    loop {
        let step = iterator.map_next(items);
        items = step.iter;
        let Some(entry) = step.item else { break; };
        sum += entry.key;
    };
    sum
}
"#;
    for (name, original, changed) in [
        (
            "reads",
            "sum += entry.key;",
            "sum += map.size(items) + entry.key;",
        ),
        (
            "changes",
            "sum += entry.key;",
            "items = map.insert(items, 7, 70); sum += entry.key;",
        ),
        (
            "stops",
            "sum += entry.key;",
            "if entry.key == 1 { break; }; sum += entry.key;",
        ),
        ("returns", "sum += entry.key;", "return entry.key;"),
        ("exit_value", "else { break; }", "else { sum += 1; break; }"),
        (
            "alias",
            "let mut sum",
            "let saved = items; items = saved; let mut sum",
        ),
        ("release", "Map[Int, Int]", "Map[Int, String]"),
        ("shadow", "let mut sum", "let std = 0; let mut sum"),
        (
            "comment",
            "let step =",
            "// Why this step matters.\n        let step =",
        ),
    ] {
        let mut example = template.replace("EXAMPLE", name).replace(original, changed);
        if name == "release" {
            example = example.replace("1, 42", "1, \"hello\"");
        }
        source.push_str(&example);
    }
    write(folder.path(), "main.liy", &source);
    let (full, exit) = report(folder.path(), &["main.liy", "--report-ownership=full"]);
    assert_eq!(exit, Some(0), "{:#}", full["diagnostics"]);
    for entry in functions(&full) {
        assert!(entry.get("drains").is_none(), "{entry:#}");
    }
}
