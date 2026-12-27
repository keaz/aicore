//! `aic check --report-ownership`: what the functions of a package cost, for tools.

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
    Command::new(support::aic())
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
/// `std`. `AIC_BLESS=1` writes the expected file.
fn compare(name: &str, mut report: Value) {
    report["compiler_version"] = json!("<version>");
    for program in report["programs"].as_array_mut().into_iter().flatten() {
        assert_eq!(program["digest"].as_str().map(str::len), Some(64));
        program["digest"] = json!("<hash>");
    }
    let text = serde_json::to_string_pretty(&report).expect("JSON") + "\n";
    let path = Path::new("tests/golden/ownership").join(format!("{name}.json"));
    if std::env::var_os("AIC_BLESS").is_some() {
        write(Path::new("."), path.to_str().expect("UTF-8"), &text);
    }
    let expected = fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(expected, text, "{}", path.display());
}

const MANIFEST: &str = "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nmain = \"src/main.aic\"\n";

/// A package with the given files.
fn package(files: &[(&str, &str)]) -> TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    write(folder.path(), "aic.toml", MANIFEST);
    for (file, text) in files {
        write(folder.path(), file, text);
    }
    folder
}

const SHOP: &[(&str, &str)] = &[
    (
        "src/main.aic",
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
        "src/orders.aic",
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
        "libs/prices/aic.toml",
        "[package]\nname = \"prices\"\nversion = \"0.1.0\"\nmain = \"src/table.aic\"\n",
    ),
    (
        "libs/prices/src/table.aic",
        "module prices.table;\n\nimport std.string;\n\npub fn price_of(name: String) -> Int { name.len() }\n",
    ),
];

fn shop() -> TempDir {
    let shop = package(SHOP);
    let manifest = format!("{MANIFEST}\n[dependencies]\nprices = {{ path = \"libs/prices\" }}\n");
    write(shop.path(), "aic.toml", &manifest);
    shop
}

#[test]
fn a_function_without_costs_says_so() {
    let package = package(&[(
        "src/main.aic",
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
            "key": "shop.main::double", "file": "src/main.aic", "line": 3,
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
    assert_eq!(report["programs"][0]["input"], "src/main.aic");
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
    assert_eq!(steps[1]["at"]["file"], "src/orders.aic");
}

#[test]
fn a_function_of_another_package_is_there_on_request() {
    let shop = shop();
    let of = |name: &str| report(shop.path(), &["--report-ownership", "--function", name]).0;
    let price = of("prices.table::price_of");
    let function = function(&price, "prices.table::price_of");
    assert_eq!(function["file"], "libs/prices/src/table.aic");
    let both = of("shop.orders::first");
    assert_eq!(
        keys(&both),
        ["shop.orders::first[Int]", "shop.orders::first[String]"]
    );
    let one = of("shop.orders::first[Int]");
    assert_eq!(keys(&one), ["shop.orders::first[Int]"]);
    let of_std = of("std.vec::vec_len[String]");
    assert_eq!(functions(&of_std)[0]["file"], "std/vec.aic");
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
    write(shop.path(), "src/orders.aic", &moved);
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
        "src/main.aic",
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
        "src/main.aic",
        "module shop.main;\n\nfn main() -> Int { \"no number\" }\n",
    )]);
    let (report, code) = report(package.path(), &["--report-ownership"]);
    assert_eq!(code, Some(1));
    assert_eq!(report["ok"], false);
    assert_eq!(report["complete"], false);
    assert_eq!(report["programs"], Value::Null);
    let first = &report["diagnostics"][0];
    assert_eq!(first["severity"], "error");
    assert_eq!(first["spans"][0]["file"], "src/main.aic");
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
        "src/main.aic",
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
        "src/main.aic",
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
