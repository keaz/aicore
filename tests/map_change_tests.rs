//! A function that changes a `Map` or `Set` of its caller takes a `RefMut` or returns the
//! value (`E1378`), a closure that changes what it captured has the effect `change`, and a
//! contract changes nothing (`E2002`). See `src/ownership/changes.rs`.

use std::path::{Path, PathBuf};
use std::process::Command;

use liyana::diagnostics::Diagnostic;
use serde_json::Value;
use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

const PRELUDE: &str = "import std.concurrent;
import std.io;
import std.map;
import std.option;
import std.set;
import std.vec;
type Stock = Map[String, Int];
struct Shop { stock: Map[String, Int], seen: Set[Int], n: Int }
struct Outer { shop: Shop, n: Int }
struct Job { run: Fn() -> Int }
fn new_stock() -> Map[String, Int] { map.new_map() }
fn copy(m: Map[String, Int]) -> Map[String, Int] {
    let c = new_stock();
    for entry in map.entries(m) { map.insert(c, entry.key, entry.value); }
    c
}
fn pick(a: Map[String, Int], b: Map[String, Int], c: Bool) -> Map[String, Int] { if c { a } else { b } }
fn grow(m: Map[String, Int]) -> Map[String, Int] { map.insert(m, \"b\", 1) }
fn lent(m: RefMut[Map[String, Int]]) -> () { map.insert(*m, \"a\", 1); }
fn pure_twice(f: Fn() -> Int) -> Int { f() + f() }
fn change_twice(f: Fn() -> Int effects { change }) -> Int { f() + f() }
fn any_twice[effect E](f: Fn() -> Int effects { E }) -> Int effects { E } { f() + f() }
fn main() -> Int { 0 }
";

fn write_program(source: &str) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write program");
    (dir, file)
}

fn diagnostics(source: &str) -> Vec<Diagnostic> {
    let (_dir, file) = write_program(source);
    let front = run_on_compiler_stack("map changes", move || run_frontend(&file));
    let front = front.expect("start the checker").expect("run the checker");
    front
        .diagnostics
        .into_iter()
        .filter(Diagnostic::is_error)
        .collect()
}

/// Each line is a program of its own, with the codes of its errors before the `:`.
fn assert_codes(lines: &str) {
    for line in lines.lines().map(str::trim).filter(|it| !it.is_empty()) {
        let (codes, code) = line.split_once(": ").expect("codes before the program");
        let found = diagnostics(&format!("{PRELUDE}{code}\n"));
        let mut found_codes: Vec<_> = found.iter().map(|it| it.code.as_str()).collect();
        found_codes.sort_unstable();
        let expected: Vec<_> = codes.split(' ').filter(|it| *it != "ok").collect();
        assert_eq!(found_codes, expected, "{code}: {found:#?}");
    }
}

fn aic(args: &[&str], dir: &Path) -> (Option<i32>, String, String) {
    let mut command = Command::new(support::liyana());
    let output = command
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run aic");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (
        output.status.code(),
        text(&output.stdout),
        text(&output.stderr),
    )
}

/// The program of the issue: a question that inserts, asked in a contract.
const QUESTION: &str = r#"import std.io;
import std.map;

fn has_stock(stock: Map[String, Int], name: String) -> Bool {
    map.insert(stock, name, 0);
    true
}

fn count(stock: Map[String, Int], name: String) -> Int
    requires has_stock(stock, name)
{
    map.size(stock)
}

fn main() -> Int effects { io } capabilities { io } {
    let stock: Map[String, Int] = map.new_map();
    print_int(count(stock, "pear"));
    0
}
"#;

#[test]
fn the_question_that_inserts_is_an_error_at_both_places() {
    let found = diagnostics(QUESTION);
    let at = |line: &str, text: &str| {
        let line = QUESTION.find(line).expect("line");
        line + QUESTION[line..].find(text).expect("text")
    };
    let places: Vec<_> = (found.iter())
        .map(|it| (it.code.as_str(), it.spans[0].start))
        .collect();
    assert_eq!(
        places,
        [
            ("E1378", at("    map.insert(", "stock")),
            ("E2002", at("    requires has_stock(", "stock, name)")),
        ]
    );
    assert_eq!(
        found[0].message,
        "'has_stock' changes its parameter 'stock', and its signature does not say so"
    );
    assert_eq!(
        found[0].help,
        [
            "when the caller should see the change, write `stock: RefMut[Map[String, Int]]` and call `has_stock(&mut stock, ..)`",
            "or return the changed value: `-> (Map[String, Int], Bool)`",
        ]
    );

    // `check` and `build` say the same.
    let (dir, _) = write_program(QUESTION);
    for args in [
        &["check", "main.liy"][..],
        &["build", "main.liy", "-o", "out"][..],
    ] {
        let (code, stdout, stderr) = aic(args, dir.path());
        assert_eq!(code, Some(1), "{args:?}: {stdout}{stderr}");
        let text = format!("{stdout}{stderr}");
        assert!(text.contains("E1378") && text.contains("E2002"), "{text}");
    }
}

#[test]
fn a_hidden_change_is_an_error_on_every_way_to_the_map() {
    assert_codes(
        r#"E1378: impl Shop { fn sell(&self) -> () { map.insert(self.stock, "a", 1); } }
        E1378: impl Shop { fn sell(self) -> () { map.clear(self.stock); } }
        E1378: fn f(shop: Shop) -> () { map.insert(shop.stock, "a", 1); }
        E1378: fn f(o: Outer) -> () { map.insert(o.shop.stock, "a", 1); }
        E1378: fn f(shop: Shop) -> () { set.add(shop.seen, 1); }
        E1378: fn f(s: Set[Int]) -> () { set.discard(s, 1); }
        E1378: fn f(stock: Stock) -> () { map.remove(stock, "a"); }
        E1378: fn f(all: Vec[Map[String, Int]]) -> () { map.insert(all[0], "a", 1); }
        E1378: fn f(all: Vec[Map[String, Int]]) -> () { match vec.get(all, 0) { Some(m) => { map.insert(m, "a", 1); }, None => {} }; }
        E1378: fn f(p: (Map[String, Int], Int)) -> () { map.insert(p.0, "a", 1); }
        E1378: fn f(p: Option[Map[String, Int]]) -> () { match p { Some(m) => { map.insert(m, "a", 1); }, None => {} }; }
        E1378: fn f(m: Map[String, Int]) -> () { let n = m; map.insert(n, "a", 1); }
        E1378: fn f(m: Ref[Map[String, Int]]) -> () { map.insert(*m, "a", 1); }
        E1378: fn f(m: Map[String, Int]) -> () { let r = &m; map.insert(*r, "a", 1); }
        E1378: fn f(m: Map[String, Int]) -> () { grow(m); }
        E1378 E1378: fn f(m: Map[String, Int]) -> () { map.clear(m); } fn g(m: Map[String, Int]) -> () { f(m); }
        E1378: fn f(m: Map[String, Int], c: Bool) -> Int { if c { map.insert(m, "a", 1); }; 1 }
        E1378: fn f(m: Map[String, Int]) -> () { let mut i = 0; while i < 3 { map.insert(m, "a", i); i += 1; } }
        E1277 E1378: fn f(m: Map[String, Int]) -> () { let mut n = new_stock(); let mut i = 0; while i < 3 { map.insert(n, "a", i); n = m; i += 1; } }
        E1378: fn f(shop: Shop) -> Set[Int] { map.insert(shop.stock, "a", 1); shop.seen }
        E1378 E1378: fn f(a: Map[String, Int], b: Map[String, Int]) -> () { map.insert(pick(a, b, true), "a", 1); }
        E1378: fn f(m: Map[String, Int]) -> () { let mut n = m; lent(&mut n); }
        E1378: fn f(m: Ref[Map[String, Int]]) -> Int { let g = || -> Int { map.insert(*m, "a", 1); 1 }; g() }
        E1378: fn f() -> Int { let m = new_stock(); let g = |r: Ref[Map[String, Int]]| -> Int { map.insert(*r, "a", 1); 1 }; g(&m) }
        E1378: trait Fill[T] { fn fill(self: T) -> (); } impl Fill[Shop] { fn fill(self: Shop) -> () { map.clear(self.stock); } }
        E1378: fn f[T](m: Map[T, Int]) -> () { map.clear(m); }"#,
    );
}

/// Each level gives `g` something new, so each loop needs a second round.
#[test]
fn many_loops_in_loops_end_soon() {
    let loops = (0..60).fold("g();".to_string(), |inner, _| {
        format!("let mut g: Fn() -> Int = zero; for i in 0..2 {{ {inner} g = f; }}")
    });
    assert_codes(&format!(
        "ok: fn zero() -> Int {{ 0 }} fn run(f: Fn() -> Int) -> () {{ {loops} }}"
    ));
}

#[test]
fn a_shown_change_and_a_change_of_an_own_map_are_fine() {
    assert_codes(
        r#"ok: fn f(m: RefMut[Map[String, Int]]) -> () { lent(m); lent(m); map.clear(*m); }
        ok: fn f(shop: RefMut[Shop]) -> () { map.insert(shop.stock, "a", 1); set.add(shop.seen, 1); }
        ok: impl Shop { fn sell(&mut self) -> () { map.insert(self.stock, "a", 1); } }
        ok: fn f(m: Map[String, Int]) -> Map[String, Int] { map.insert(m, "a", 1); m }
        ok: fn f(shop: Shop) -> Shop { map.insert(shop.stock, "a", 1); Shop { stock: shop.stock, seen: shop.seen, n: 1 } }
        ok: fn f(m: Map[String, Int]) -> (Map[String, Int], Int) { map.insert(m, "a", 1); (m, 1) }
        ok: fn f(m: Map[String, Int]) -> Option[Map[String, Int]] { map.insert(m, "a", 1); Some(m) }
        ok: fn f(m: Map[String, Int], n: Int) -> Result[Int, Map[String, Int]] { map.insert(m, "a", 1); if n > 0 { Ok(n) } else { Err(m) } }
        ok: fn f(m: Map[String, Int]) -> Int { map.insert(m, "a", 1); let n = map.size(m); map.close_map(m); n }
        ok: fn f(names: Vec[String]) -> Int { let m = new_stock(); for name in names { map.insert(m, name, 1); } map.size(m) }
        ok: fn f(n: Int) -> Int { let mut s: Set[Int] = set.new_set(); s = set.add(s, n); set.set_size(s) }
        ok: fn f() -> Int { let shop = Shop { stock: new_stock(), seen: set.new_set(), n: 1 }; map.insert(shop.stock, "a", 1); map.size(shop.stock) }
        ok: fn f(m: Map[String, Int]) -> Int { let c = copy(m); map.insert(c, "x", 1); map.size(c) }
        ok: fn f(m: Map[String, Int], c: Bool) -> Int { let own = if c { copy(m) } else { new_stock() }; map.insert(own, "x", 1); map.size(own) }
        ok: fn f(m: Map[String, Int]) -> Int { let mut n = m; let before = map.size(n); n = new_stock(); map.insert(n, "x", 1); before + map.size(n) }
        ok: fn f(m: Map[String, Int]) -> Int { let mut n = m; let mut sum = 0; for i in 0..3 { sum += map.size(n); n = new_stock(); map.insert(n, "x", i); } sum }
        ok: fn f(o: Outer) -> Int { let mut p = o; p.shop.stock = new_stock(); map.insert(p.shop.stock, "x", 1); map.size(p.shop.stock) }
        ok: fn f(m: Map[String, Int]) -> Int { let before = map.size(m); let m = new_stock(); map.insert(m, "x", 1); before + map.size(m) }
        ok: fn f(shop: Shop) -> Int { let other = Shop { stock: new_stock(), seen: shop.seen, n: 1 }; map.insert(other.stock, "a", 1); 1 }
        ok: fn f(m: Map[String, Int], n: Map[String, Int]) -> Map[String, Int] { for e in map.entries(m) { map.insert(n, e.key, e.value); } n }
        ok: fn f(m: Map[String, Vec[Int]]) -> Int { let own: Map[String, Vec[Int]] = map.new_map(); match map.get(m, "a") { Some(v) => { map.insert(own, "b", v); }, None => {} }; map.size(own) }
        ok: fn f(m: Mutex[Map[String, Int]]) -> () effects { concurrency } capabilities { concurrency } { match lock(m) { Ok(g) => { map.insert(g.value, "a", 1); }, Err(_) => {} }; }
        ok: fn f(all: Vec[Map[String, Int]]) -> () { for m in all.iter() { map.insert(m, "a", 1); } }
        ok: fn f(shop: Shop) -> Int { let mut own = shop; own.n = 5; own.n }
        ok: fn f(v: Vec[Int]) -> Int { let mut own = v; own = vec.push(own, 1); vec.vec_len(own) }"#,
    );
}

#[test]
fn a_closure_that_changes_what_it_captured_has_the_effect_change() {
    let counter = r#"fn counter() -> (Fn() -> Int effects { change }) { let m = new_stock(); || -> Int { map.insert(m, f"{map.size(m)}", 1); map.size(m) } }"#;
    let lines = r#"E2016: fn f() -> Int { let m = new_stock(); let g = || -> Int { map.insert(m, "a", 1); 1 }; pure_twice(g) }
        E2016: fn f() -> Int { let m = new_stock(); pure_twice(|| -> Int { map.insert(m, "a", 1); 1 }) }
        E2016: fn f() -> Int { let m = new_stock(); let job = Job { run: || -> Int { map.insert(m, "a", 1); 1 } }; 1 }
        E2016: fn f() -> Int { let mut n = 0; let r = &mut n; let g = || -> Int { *r = *r + 1; *r }; pure_twice(g) }
        E2016: COUNTER fn f() -> Int { let c = counter(); pure_twice(|| -> Int { c() + 1 }) }
        E2016: COUNTER fn f() -> Int { let c = counter(); pure_twice(|| -> Int { change_twice(c) }) }
        E1379: fn f() -> Int effects { change } { 1 }
        E2002: fn f(g: Fn() -> Int effects { change }) -> Int requires g() > 0 { 1 }
        ok: fn f() -> Int { let m = new_stock(); change_twice(|| -> Int { map.insert(m, "a", 1); 1 }) }
        ok: fn f() -> Int { let m = new_stock(); any_twice(|| -> Int { map.insert(m, "a", 1); 1 }) }
        ok: COUNTER fn f() -> Int { let c = counter(); c() + c() }
        ok: fn f() -> Int { let m = new_stock(); let g = || -> Int { map.size(m) }; pure_twice(g) }
        ok: fn f() -> Int { pure_twice(|| -> Int { let m = new_stock(); map.insert(m, "a", 1); map.size(m) }) }
        ok: fn f(v: Vec[Int]) -> Vec[Int] { let seen: Set[Int] = set.new_set(); vec.filter_vec(v, |x: Int| -> Bool { let is_new = !set.has(seen, x); set.add(seen, x); is_new }) }
        ok: fn f() -> Int { let g = |m: Map[String, Int]| -> Int { map.insert(m, "a", 1); map.size(m) }; g(new_stock()) }"#;
    assert_codes(&lines.replace("COUNTER", counter));
}

#[test]
fn a_clause_that_changes_a_value_from_outside_is_an_error() {
    assert_codes(
        r#"E2002: struct Full { m: Map[String, Int], n: Int } invariant map.size(map.insert(m, "a", 1)) > 0
        E2002: fn f(m: Map[String, Int]) -> Int requires map.size(map.insert(m, "a", 1)) > 0 { 1 }
        E2002: fn f(m: Map[String, Int]) -> Map[String, Int] ensures map.size(map.insert(result, "a", 1)) > 0 { m }
        E2002: fn f(m: Map[String, Int]) -> Int requires map.size(grow(m)) > 0 { 1 }
        E2002: fn f(n: Int) -> Int { let m = new_stock(); let mut i = 0; while i < n invariant map.size(map.insert(m, "a", 1)) >= 0 { i += 1; } i }
        ok: fn own(n: Int) -> Bool { let m = new_stock(); map.insert(m, "a", n); map.size(m) == 1 } fn f(n: Int) -> Int requires own(n) { n }
        ok: fn f(m: Map[String, Int]) -> Int requires map.size(m) > 0 { map.size(m) }"#,
    );
}

#[test]
fn a_change_through_other_functions_shows_where_it_is_made() {
    let found = diagnostics(&format!(
        "{PRELUDE}fn first(m: Map[String, Int]) -> () {{ map.clear(m); }}\nfn second(m: Map[String, Int]) -> () {{ first(m); }}\n"
    ));
    let labels = |found: &Diagnostic| -> Vec<String> {
        (found.spans.iter())
            .filter_map(|span| span.label.clone())
            .collect()
    };
    assert_eq!(labels(&found[0]), ["'clear' changes the map here"]);
    assert_eq!(
        labels(&found[1]),
        [
            "'first' changes the map here",
            "'first' changes 'm' here, with 'clear'"
        ]
    );
}

#[test]
fn the_caller_sees_the_change_through_a_ref_mut() {
    let (dir, _) = write_program(
        r#"import std.io;
import std.map;

fn has_stock(stock: RefMut[Map[String, Int]], name: String) -> Bool {
    map.insert(*stock, name, 0);
    true
}

fn with(stock: Map[String, Int], name: String) -> Map[String, Int] {
    map.insert(stock, name, 1)
}

fn main() -> Int effects { io } capabilities { io } {
    let mut stock: Map[String, Int] = map.new_map();
    has_stock(&mut stock, "pear");
    println_int(map.size(stock));
    stock = with(stock, "fig");
    println_int(map.size(stock));
    0
}
"#,
    );
    let (code, stdout, stderr) = aic(&["run", "--check-leaks", "main.liy"], dir.path());
    assert_eq!((code, stdout.as_str()), (Some(0), "1\n2\n"), "{stderr}");
}

const LIBRARY: &str = r#"module shop.stock;
import std.map;

pub struct Shop { pub stock: Map[String, Int] }

impl Shop {
    pub fn sell(&self, name: String) -> Int {
        map.insert(self.stock, name, 1);
        fill(self.stock, name);
        map.size(self.stock)
    }
}

pub fn fill(stock: Map[String, Int], name: String) -> () {
    map.insert(stock, f"{name}2", 1);
}

pub fn count(stock: Ref[Map[String, Int]]) -> Int {
    map.insert(*stock, "counted", 0);
    map.size(*stock)
}

pub fn drain(stock: Map[String, Int]) -> () { map.clear(stock); }

pub fn keep(stock: Map[String, Int]) -> Map[String, Int] {
    fill(stock, "kept");
    stock
}
"#;

const PROGRAM: &str = r#"module shop.main;
import std.io;
import std.map;
import shop.stock;

fn main() -> Int effects { io } capabilities { io } {
    let shop = stock.Shop { stock: map.new_map() };
    println_int(shop.sell("fig"));
    stock.fill(shop.stock, "pear");
    let kept = stock.keep(map.new_map());
    println_int(stock.count(&kept) + map.size(shop.stock));
    stock.drain(map.new_map());
    0
}
"#;

fn write_project() -> TempDir {
    let dir = tempdir().expect("tempdir");
    std::fs::create_dir(dir.path().join("src")).expect("create src");
    let write = |name: &str, text: &str| {
        std::fs::write(dir.path().join(name), text).expect("write file");
    };
    write(
        "liyana.toml",
        "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    );
    write("src/stock.liy", LIBRARY);
    write("src/main.liy", PROGRAM);
    dir
}

#[test]
fn migrate_lends_the_maps_and_reports_what_it_cannot_lend() {
    let dir = write_project();
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).expect("read file");

    // The fixes are only a guess about what the program means.
    let (_, fixes, _) = aic(
        &["diag", "apply-fixes", "src/main.liy", "--json"],
        dir.path(),
    );
    let fixes: Value = serde_json::from_str(&fixes).expect("JSON");
    assert_eq!(fixes["applied_count"], 0, "{fixes:#}");
    assert_eq!(fixes["skipped"][0]["reason"], "unsafe-fix", "{fixes:#}");
    assert_eq!(read("src/stock.liy"), LIBRARY);

    let (code, stdout, stderr) = aic(
        &["migrate", ".", "--keep-names", "--dry-run", "--json"],
        dir.path(),
    );
    assert_eq!(code, Some(0), "{stderr}");
    let report: Value = serde_json::from_str(&stdout).expect("JSON");
    assert_eq!(report["files_changed"], 2, "{report:#}");
    assert_eq!(read("src/stock.liy"), LIBRARY);

    let (code, stdout, stderr) = aic(&["migrate", ".", "--keep-names", "--json"], dir.path());
    assert_eq!(code, Some(0), "{stderr}");
    let report: Value = serde_json::from_str(&stdout).expect("JSON");
    let files = report["files"].as_array().expect("files");
    let edits = files
        .iter()
        .flat_map(|file| file["edits"].as_array().expect("edits"));
    assert!(edits.clone().count() > 0);
    assert!(edits.clone().all(|edit| edit["rule"] == "MIG004"));
    let warnings: Vec<_> = (report["warnings"].as_array().expect("warnings").iter())
        .map(|it| it.as_str().expect("text"))
        .collect();
    assert_eq!(
        warnings,
        ["src/stock.liy:23: 'drain' changes its parameter 'stock', and its signature does not say so (E1378). No edit, because the argument has no name, so there is no place to lend (src/main.liy:12)"]
    );
    let library = LIBRARY
        .replace("sell(&self", "sell(&mut self")
        .replace("fill(self.stock", "fill(&mut self.stock")
        .replace(
            "fn fill(stock: Map[String, Int]",
            "fn fill(stock: RefMut[Map[String, Int]]",
        )
        .replace("map.insert(stock,", "map.insert(*stock,")
        .replace("stock: Ref[Map", "stock: RefMut[Map")
        .replace(
            "    fill(stock, \"kept\")",
            "    let mut stock = stock;\n    fill(&mut stock, \"kept\")",
        );
    assert_eq!(read("src/stock.liy"), library);
    let program = PROGRAM
        .replace("let shop", "let mut shop")
        .replace("fill(shop.stock", "fill(&mut shop.stock")
        .replace("let kept", "let mut kept")
        .replace("&kept", "&mut kept");
    assert_eq!(read("src/main.liy"), program);

    // The rest is for a person: `drain` can take the map over.
    let by_hand = library.replace(
        "{ map.clear(stock); }",
        "{ map.close_map(map.clear(stock)); }",
    );
    std::fs::write(dir.path().join("src/stock.liy"), by_hand).expect("write file");
    let (code, stdout, stderr) = aic(&["run", "--check-leaks", "src/main.liy"], dir.path());
    assert_eq!((code, stdout.as_str()), (Some(0), "2\n5\n"), "{stderr}");
    let (_, again, _) = aic(&["migrate", ".", "--keep-names"], dir.path());
    assert!(again.contains("changed=0 edits=0"), "{again}");
}

#[test]
fn migrate_edits_each_use_of_the_parameter() {
    let before = r#"import std.io;
import std.map;
import std.option;

struct Shop { stock: Map[String, Int], n: Int }

trait Store[T] {
    fn put(self: T, name: String) -> ();
    fn twice(self: T) -> () { self.put("x"); self.put("y"); }
}

impl Store[Shop] {
    fn put(self: Shop, name: String) -> () { map.insert(self.stock, name, self.n); }
}

fn fill[T: Store](store: T) -> () { store.twice(); }

fn read(m: Map[String, Int]) -> Int requires map.size(m) >= 0 {
    m.insert("k", 5);
    let text = f"{map.size(m)} of {m.size()}";
    println_text(text) + m["k"]
}

fn println_text(text: String) -> Int { if text == "" { 0 } else { 1 } }

fn first(o: Option[Map[String, Int]]) -> Option[Int] {
    let m = o?;
    map.insert(m, "s", 1);
    Some(map.size(m))
}

fn wrap(stock: Map[String, Int]) -> Int {
    map.insert(stock, "w", 1);
    let s = Shop { stock: stock, n: 1 };
    map.size(s.stock)
}

fn by_pattern(o: Option[Map[String, Int]]) -> Int {
    match o { Some(m) => { helper(m); 1 }, None => 0 }
}

fn helper(m: Map[String, Int]) -> () { map.insert(m, "h", 1); }

fn main() -> Int effects { io } capabilities { io } {
    let s = Shop { stock: map.new_map(), n: 1 };
    fill(s);
    let m: Map[String, Int] = map.new_map();
    println_int(map.size(s.stock) + read(m) + wrap(m));
    let o = Some(m);
    match first(o) { Some(n) => println_int(n), None => () };
    0
}
"#;
    let (dir, file) = write_program(before);
    let (code, stdout, stderr) = aic(
        &["migrate", "main.liy", "--keep-names", "--json"],
        dir.path(),
    );
    assert_eq!(code, Some(0), "{stderr}");
    let report: Value = serde_json::from_str(&stdout).expect("JSON");
    let warnings = report["warnings"].as_array().expect("warnings");
    assert_eq!(warnings.len(), 1, "{warnings:#?}");
    let warning = warnings[0].as_str().expect("text");
    assert!(
        warning.contains("'m' is the name of a pattern"),
        "{warning}"
    );
    let expected = before
        .replace("(self: T", "(&mut self")
        .replace("(self: Shop", "(&mut self")
        .replace("(store: T)", "(store: RefMut[T])")
        .replace(
            "fn read(m: Map[String, Int])",
            "fn read(m: RefMut[Map[String, Int]])",
        )
        .replace("map.size(m) >= 0", "map.size(*m) >= 0")
        .replace("{map.size(m)}", "{map.size(*m)}")
        .replace(
            "(o: Option[Map[String, Int]])",
            "(o: RefMut[Option[Map[String, Int]]])",
        )
        .replace("let m = o?", "let m = (*o)?")
        .replace(
            "wrap(stock: Map[String, Int])",
            "wrap(stock: RefMut[Map[String, Int]])",
        )
        .replace("map.insert(stock,", "map.insert(*stock,")
        .replace("Shop { stock: stock, n", "Shop { stock: *stock, n")
        .replace("match o {", "match *o {")
        .replace(
            "let s = Shop { stock: map.new_map()",
            "let mut s = Shop { stock: map.new_map()",
        )
        .replace("fill(s)", "fill(&mut s)")
        .replace("let m: Map", "let mut m: Map")
        .replace("read(m) + wrap(m)", "read(&mut m) + wrap(&mut m)")
        .replace("let o = Some", "let mut o = Some")
        .replace("first(o)", "first(&mut o)");
    let after = std::fs::read_to_string(&file).expect("read file");
    assert_eq!(after, expected);
}

#[test]
fn the_tools_show_that_a_function_changes_a_parameter() {
    let dir = tempdir().expect("tempdir");
    std::fs::create_dir(dir.path().join("src")).expect("create src");
    let program = |body: &str| {
        format!(
            "module demo.main;\nimport std.map;\nstruct Shop {{ stock: Map[String, Int] }}\nimpl Shop {{ fn sell(&mut self) -> () {{ map.insert(self.stock, \"a\", 1); }} }}\nfn fill(stock: RefMut[Map[String, Int]]) -> () {{ map.insert(*stock, \"a\", 1); }}\nfn with(stock: Map[String, Int]) -> Map[String, Int] {{ {body} }}\nfn count(stock: Map[String, Int]) -> Int {{ map.size(stock) }}\nfn main() -> Int {{ 0 }}\n"
        )
    };
    let write = |name: &str, text: &str| {
        std::fs::write(dir.path().join(name), text).expect("write file");
    };
    write(
        "liyana.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    );
    write("src/main.liy", &program("map.insert(stock, \"b\", 1)"));
    // Outside of the project, which can have the module only once.
    let (_old, old) = write_program(&program("stock"));
    let old = old.to_str().expect("a path of text");

    let (_, text, _) = aic(&["context", "--for", "function", "fill"], dir.path());
    assert!(
        text.contains("  stock changes: the caller sees the change\n"),
        "{text}"
    );
    let (_, symbols, _) = aic(&["symbols", "--json"], dir.path());
    let symbols: Value = serde_json::from_str(&symbols).expect("JSON");
    let changes = |name: &str| {
        let symbols = symbols["symbols"].as_array().expect("symbols");
        let mut found = symbols.iter().filter(|it| it["name"] == name);
        let found = found.find(|it| it["kind"] != "module").expect("symbol");
        found["parameters"][0]["changes"].clone()
    };
    assert_eq!(changes("fill"), true);
    assert_eq!(changes("with"), true);
    assert_eq!(changes("sell"), true);
    assert_eq!(changes("count"), Value::Null);

    // The signature of `with` stays, but its callers see something new.
    let (_, diff, _) = aic(&["diff", "--semantic", old, "src/main.liy"], dir.path());
    let diff: Value = serde_json::from_str(&diff).expect("JSON");
    let found = diff["changes"].as_array().expect("changes");
    assert_eq!(found.len(), 1, "{diff:#}");
    assert_eq!(found[0]["kind"], "changes_changed");
    assert_eq!(found[0]["function"], "with");
    assert_eq!(found[0]["breaking"], true);
    assert_eq!(found[0]["detail"]["added"], serde_json::json!(["stock"]));
}
