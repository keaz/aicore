use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};
use tempfile::tempdir;

mod support;

fn run_aic_in_dir(cwd: &Path, args: &[&str]) -> std::process::Output {
    Command::new(support::liyana())
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("run aic in dir")
}

/// Writes a package with the modules `src/<name>.aic` and the test file
/// `tests/shop_test.liy`.
fn package(modules: &[(&str, &str)], tests: &str) -> tempfile::TempDir {
    let project = tempdir().expect("project");
    let root = project.path();
    let main = modules[0].0;
    let manifest = format!("[package]\nname = \"shop\"\nmain = \"src/{main}.liy\"\n");
    fs::write(root.join("liyana.toml"), manifest).expect("write manifest");
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::create_dir_all(root.join("tests")).expect("mkdir tests");
    for (name, source) in modules {
        fs::write(root.join(format!("src/{name}.liy")), source).expect("write module");
    }
    fs::write(root.join("tests/shop_test.liy"), tests).expect("write tests");
    project
}

fn impact(project: &Path, function: &str) -> Value {
    let out = run_aic_in_dir(project, &["impact", function, "."]);
    assert!(
        out.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("impact json")
}

const MATH: &str = "module shop.math;
pub fn price(v: Int) -> Int { v }
pub fn tax(v: Int) -> Int { v / 5 }
pub fn valid(v: Int) -> Bool { v > 0 }
pub fn twice(v: Int) -> Int { v * 2 }
pub fn area(v: Int) -> Int { v }
pub fn unused(v: Int) -> Int { v }
";

const SHAPES: &str = "module shop.shapes;
import std.traits;
import shop.math;
pub trait Shape { fn size(self: Self) -> Int; }
pub trait Heavy[T] { fn weight(self: T) -> Int; }
trait Drop[T] { fn drop(self: T) -> (); }
pub struct Sq { pub s: Int }
impl Shape[Sq] { fn size(self: Sq) -> Int { area(self.s) } }
impl Heavy[Sq] { fn weight(self: Sq) -> Int { self.s } }
pub struct Money { pub c: Int } invariant valid(c)
impl Eq[Money] { fn eq(self: Money, other: Money) -> Bool { cents(self) == cents(other) } }
impl Money { pub fn add(self, more: Int) -> Money { Money { c: self.c + more } } }
fn cents(m: Money) -> Int { m.c }
pub struct Lease { pub id: Int }
impl Drop[Lease] { fn drop(self: Lease) -> () { let _ = lease_end(self.id); } }
fn lease_end(id: Int) -> Int { id }
pub fn area(v: Int) -> Int { v + 1 }
";

const MAIN: &str = "module shop.main;
import std.vec;
import shop.math;
import shop.shapes;
fn total(v: Int) -> Int { price(v) + tax(v) }
fn in_closure() -> Int { let f = |x: Int| -> Int { total(x) }; f(1) }
fn apply(f: Fn(Int) -> Int) -> Int { f(1) }
fn by_value() -> Int { apply(twice) }
fn guard(v: Int) -> Int requires tax(v) >= 0 { v }
fn draw(s: dyn Shape) -> Int { s.size() }
fn lift[T: Heavy](x: T) -> Int { x.weight() }
fn change(m: Money) -> Money { let mut n = m; n.c = 4; n }
fn listed(v: Vec[Money], m: Money) -> Bool { vec.contains(v, m) }
fn main() -> Int { in_closure() - in_closure() }
";

const TESTS: &str = "import shop.math;
import shop.shapes;

#[test]
fn prices() -> () {
    assert_eq(price(2), 2);
}

#[test]
#[should_panic]
fn money_is_positive() -> () {
    let _ = Money { c: 1 }.add(0 - 5);
}
";

fn shop() -> tempfile::TempDir {
    package(&[("main", MAIN), ("math", MATH), ("shapes", SHAPES)], TESTS)
}

#[test]
fn impact_finds_callers_in_every_module_and_in_test_files() {
    let project = shop();
    let price = impact(project.path(), "price");
    assert_eq!(
        price,
        json!({
            "function": "shop.math.price",
            "direct_callers": ["shop.main.total", "tests/shop_test.liy::prices"],
            "transitive_callers": ["shop.main.in_closure", "shop.main.main"],
            "affected_tests": ["tests/shop_test.liy::prices"],
            "affected_contracts": [],
            "callers_complete": true,
            "unknown_callers": [],
            "blast_radius": "medium",
        })
    );
    let input = project.path().join("src/math.liy");
    let from_module = run_aic_in_dir(
        project.path(),
        &["impact", "shop.math.price", &input.to_string_lossy()],
    );
    let from_module: Value = serde_json::from_slice(&from_module.stdout).expect("impact json");
    assert_eq!(from_module, price);

    let unused = impact(project.path(), "unused");
    assert_eq!(unused["direct_callers"], json!([]));
    assert_eq!(unused["callers_complete"], true);
    assert_eq!(unused["blast_radius"], "small");
}

#[test]
fn impact_without_a_module_line_lists_plain_names() {
    let project = tempdir().expect("project");
    let source = "fn adult(age: Int) -> Bool { age >= 18 }\nfn main() -> Int { if adult(20) { 0 } else { 1 } }\n";
    fs::write(project.path().join("main.liy"), source).expect("write main");
    let out = run_aic_in_dir(project.path(), &["impact", "adult", "main.liy"]);
    let report: Value = serde_json::from_slice(&out.stdout).expect("impact json");
    assert_eq!(report["function"], "adult");
    assert_eq!(report["direct_callers"], json!(["main"]));
    assert_eq!(report["blast_radius"], "large");
}

#[test]
fn impact_asks_for_the_module_of_a_shared_name() {
    let project = shop();
    let out = run_aic_in_dir(project.path(), &["impact", "area", "."]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("`area` is ambiguous; use one of: shop.math.area, shop.shapes.area"),
        "{stderr}"
    );
    assert_eq!(
        impact(project.path(), "shop.shapes.area")["direct_callers"],
        json!(["shop.shapes.Sq::size"])
    );
    assert_eq!(
        impact(project.path(), "shop.math.area")["direct_callers"],
        json!([])
    );
}

#[test]
fn impact_follows_methods_traits_contracts_and_invariants() {
    let project = shop();
    for (function, name, direct) in [
        (
            "add",
            "Money::add",
            vec!["tests/shop_test.liy::money_is_positive"],
        ),
        ("Sq::size", "Sq::size", vec!["shop.main.draw"]),
        ("Shape::size", "Shape::size", vec!["shop.main.draw"]),
        (
            "shop.shapes.Sq::weight",
            "Sq::weight",
            vec!["shop.main.lift"],
        ),
        ("cents", "cents", vec!["shop.shapes.Money::eq"]),
        ("Money::eq", "Money::eq", vec!["shop.main.listed"]),
        ("valid", "", vec!["shop.shapes.Money::invariant"]),
        ("tax", "", vec!["shop.main.guard", "shop.main.total"]),
    ] {
        let report = impact(project.path(), function);
        assert_eq!(report["direct_callers"], json!(direct), "{function}");
        assert_eq!(report["callers_complete"], true, "{function}");
        if !name.is_empty() {
            assert_eq!(report["function"], format!("shop.shapes.{name}"));
        }
    }

    let tax = impact(project.path(), "tax");
    assert_eq!(tax["affected_contracts"], json!(["shop.main.guard"]));
    let valid = impact(project.path(), "valid");
    assert_eq!(
        valid["affected_contracts"],
        json!(["shop.shapes.Money::invariant"])
    );
    assert_eq!(
        valid["transitive_callers"],
        json!([
            "shop.main.change",
            "shop.shapes.Money::add",
            "tests/shop_test.liy::money_is_positive"
        ])
    );
}

#[test]
fn impact_says_when_callers_are_unknown() {
    let project = shop();
    let twice = impact(project.path(), "twice");
    assert_eq!(twice["direct_callers"], json!(["shop.main.by_value"]));
    assert_eq!(twice["callers_complete"], false);
    assert_eq!(
        twice["unknown_callers"],
        json!(["`shop.math.twice` is used as a value in shop.main.by_value; calls of the value are not listed"])
    );

    let lease_end = impact(project.path(), "lease_end");
    assert_eq!(
        lease_end["direct_callers"],
        json!(["shop.shapes.Lease::drop"])
    );
    assert_eq!(lease_end["callers_complete"], false);

    // A test file that does not parse can hold a caller.
    fs::write(
        project.path().join("tests/broken.liy"),
        "import shop.math;\nfn b() -> Int { unused( }\n",
    )
    .expect("write broken file");
    let unused = impact(project.path(), "unused");
    assert_eq!(
        unused["unknown_callers"],
        json!(["`tests/broken.liy` has errors; its calls can be missing"])
    );
    assert_eq!(unused["blast_radius"], "unknown");

    // Other packages can call the public functions of a library.
    let library = package(&[("math", MATH)], "import shop.math;\n");
    let price = impact(library.path(), "price");
    assert_eq!(price["direct_callers"], json!([]));
    assert_eq!(price["callers_complete"], false);
    assert_eq!(price["blast_radius"], "unknown");
}
