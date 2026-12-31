//! A map can own values with one owner, such as another map (#666).
//!
//! `m[key]` and `map.get(m, key)` give a name for the value in the map. The name ends when
//! the map changes, and a copy of the values is refused. The programs run with
//! AddressSanitizer and with the leak check.

use std::process::Command;

use liyana::diagnostics::Severity;
use tempfile::tempdir;

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

const PRELUDE: &str = r#"import std.concurrent;
import std.io;
import std.json;
import std.map;
import std.option;
import std.set;
import std.string;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Lease { id: Int }
impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } { println_str(f"end {self.id}"); }
}
#[must_end(commit)]
struct Txn { id: Int }
impl Txn { fn commit(self) -> Int { self.id } }
struct Table { name: String, rows: Map[String, Map[String, Int]] }

fn small(n: Int) -> Map[String, Int] {
    let m: Map[String, Int] = map.new_map();
    for k in 0..n { map.insert(m, f"a{k}", k); };
    m
}
fn nest(n: Int) -> Map[String, Map[String, Int]] {
    let m: Map[String, Map[String, Int]] = map.new_map();
    for k in 0..n { map.insert(m, f"k{k}", small(k + 1)); };
    m
}
fn leases(n: Int) -> Map[Int, Lease] effects { io } capabilities { io } {
    let m: Map[Int, Lease] = map.new_map();
    for k in 0..n { map.insert(m, k, Lease { id: k }); };
    m
}
fn both(m: Map[String, Int], n: Int) -> Int { map.size(m) + n }
fn named(m: Map[String, Map[String, Int]], key: String) -> Map[String, Int] { m[key] }
struct Tree { name: String, parts: Map[String, Tree] }
fn tree(name: String) -> Tree { Tree { name: name, parts: map.new_map() } }
fn grow(t: RefMut[Tree], path: Vec[String], at: Int) -> () {
    if at < path.len {
        t.parts = map.update(t.parts, path[at], tree(path[at]), |old: Tree| -> Tree {
            let mut part = old;
            grow(&mut part, path, at + 1);
            part
        });
    };
}
fn shown(t: Tree) -> String {
    let mut text = t.name;
    for k in map.keys(t.parts) { text = f"{text}({shown(t.parts[k])})"; };
    text
}
"#;

/// The output of `main` with this body, with both checks of the memory.
fn assert_prints(body: &str, expected: &str) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    let source = format!(
        "{PRELUDE}fn main() -> Int effects {{ io, concurrency }} \
         capabilities {{ io, concurrency }} {{\n{body}\n0\n}}\n"
    );
    std::fs::write(&file, source).expect("write program");
    for option in ["--asan", "--check-leaks"] {
        let output = Command::new(support::liyana())
            .args(["run", option])
            .arg(&file)
            .output()
            .expect("run aic");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{option}: {body}\n{stderr}");
        let printed = String::from_utf8_lossy(&output.stdout);
        let lines: Vec<&str> = printed.lines().collect();
        assert_eq!(lines.join(" "), expected, "{option}: {body}");
    }
}

/// The errors of a program, each with its code, its message and its help.
fn errors(source: &str) -> Vec<String> {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    std::fs::write(
        &path,
        format!("{PRELUDE}{source}\nfn main() -> Int {{ 0 }}\n"),
    )
    .expect("write source");
    let front = run_on_compiler_stack("maps in maps", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    front
        .diagnostics
        .iter()
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|it| format!("{} {} ({})", it.code, it.message, it.help.join("; ")))
        .collect()
}

/// Each function has one error, which starts with the text.
fn assert_errors(cases: &[(&str, &str)]) {
    for (source, expected) in cases {
        let found = errors(source);
        let [error] = &found[..] else {
            panic!("{source}\nexpected one error, found {found:#?}");
        };
        assert!(error.starts_with(expected), "{source}\n{error}");
    }
}

#[test]
fn a_change_through_a_name_stays_in_the_map() {
    assert_prints(
        r#"let all = nest(2);
let x = all["k0"];
map.insert(x, "new", 1);
map.insert(all["k0"], "other", 1);
println_int(map.size(x));
println_int(map.size(all["k0"]));
println_int(map.size(named(all, "k1")));
println_int(match map.get(all, "none") { Some(m) => map.size(m), None => 0 - 1 });"#,
        "3 3 2 -1",
    );
}

#[test]
fn update_changes_an_inner_map_and_makes_a_missing_one() {
    assert_prints(
        r#"let mut all = nest(2);
all = map.update(all, "k1", map.new_map(), |m: Map[String, Int]| -> Map[String, Int] { map.insert(m, "up", 1) });
all = map.update(all, "new", small(4), |m: Map[String, Int]| -> Map[String, Int] { map.insert(m, "up", 1) });
map.update(all, "k0", map.new_map(), |m: Map[String, Int]| -> Map[String, Int] { small(6) });
println_int(map.size(all["k1"]));
println_int(map.size(all["new"]));
println_int(map.size(all["k0"]));
println_int(map.size(all));"#,
        "3 5 6 3",
    );
}

#[test]
fn update_can_take_a_list_of_maps_out() {
    assert_prints(
        r#"let mut all: Map[String, Vec[Map[String, Int]]] = map.new_map();
all = map.insert(all, "a", [small(4)]);
let mut out: Vec[Map[String, Int]] = [];
let taken = &mut out;
all = map.update(all, "a", [], |list: Vec[Map[String, Int]]| -> Vec[Map[String, Int]] { *taken = list; [] });
println_int(all["a"].len);
println_int(map.size(out[0]));"#,
        "0 4",
    );
}

#[test]
fn each_value_ends_once_and_with_its_entry() {
    assert_prints(
        r#"let mut all = leases(3);
all = map.insert(all, 1, Lease { id: 10 });
println_str("put");
all = map.remove(all, 0);
println_str("removed");
all = map.update(all, 2, Lease { id: 20 }, |l: Lease| -> Lease { Lease { id: l.id + 5 } });
println_int(all[2].id);
map.clear(all);
println_str("cleared");
map.insert(all, 7, Lease { id: 7 });"#,
        "end 1 put end 0 removed end 20 end 2 7 end 10 end 7 cleared end 7",
    );
}

/// Each `arc_get` gives a map of its own, and both have the same values. So a removal from one
/// of them ends no value.
#[test]
fn a_name_from_a_map_of_an_arc_keeps_its_value() {
    assert_prints(
        r#"let shared = concurrent.arc_new(leases(2));
match concurrent.arc_get(shared) {
    Ok(m) => {
        let x = m[1];
        match concurrent.arc_get(shared) { Ok(again) => { map.remove(again, 1); }, Err(_) => () };
        println_int(x.id);
        println_int(map.size(m));
    },
    Err(_) => (),
};
println_str("done");"#,
        "1 2 done end 0 end 1",
    );
}

#[test]
fn a_map_owns_sets_boxed_and_optional_maps_and_maps_of_maps() {
    assert_prints(
        r#"let words: Map[Int, Set[String]] = map.new_map();
map.insert(words, 1, set.add(set.new_set(), "a"));
println_int(set.set_size(words[1]));
let maybe: Map[Int, Option[Map[String, Int]]] = map.new_map();
map.insert(maybe, 1, Some(small(3)));
map.insert(maybe, 2, None());
println_int(match maybe[1] { Some(m) => map.size(m), None => 0 });
println_int(match maybe[2] { Some(m) => map.size(m), None => 0 });
let deep: Map[Int, Map[String, Map[String, Int]]] = map.new_map();
map.insert(deep, 1, nest(3));
map.insert(deep[1]["k2"], "new", 1);
println_int(map.size(deep[1]["k2"]));
let lists: Map[Int, Vec[Map[String, Int]]] = map.new_map();
map.insert(lists, 1, [small(1), small(2)]);
println_int(map.size(lists[1][1]));"#,
        "1 3 0 4 2",
    );
}

/// A type can have a map with values of the same type. No program can put such a map into
/// itself, so each tree ends.
#[test]
fn a_type_can_have_a_map_of_its_own_type() {
    assert_prints(
        r#"let mut root = tree("r");
        for path in [["a", "b"], ["a", "c"], ["d", "e"]] { grow(&mut root, path, 0); };
        println_str(shown(root));
        map.remove(root.parts["a"].parts, "b");
        println_str(shown(root));
        let mut at = root.parts["a"];
        while map.contains_key(at.parts, "c") { at = at.parts["c"]; };
        println_str(at.name);
        println_str(shown(root));
        let mut deep = tree("end");
        for i in 0..20000 { let mut next = tree("n"); next.parts = map.insert(next.parts, "k", deep); deep = next; };
        println_int(map.size(deep.parts));"#,
        "r(a(b)(c))(d(e)) r(a(c))(d(e)) c r(a(c))(d(e)) 1",
    );
    assert_errors(&[
        (
            r#"fn f() -> () { let n = tree("r"); map.insert(n.parts, "self", n); }"#,
            "E1277 use of moved value 'n.parts'",
        ),
        (
            r#"fn f() -> () { let n = tree("r"); let m = n.parts; map.insert(m, "self", n); }"#,
            "E1277 use of moved value 'n'",
        ),
        (
            r#"fn f() -> () { let all = [tree("r")]; map.insert(all[0].parts, "self", all[0]); }"#,
            "E1327 cannot move this value: it belongs to 'all'",
        ),
        (
            r#"fn f() -> () { let mut n = tree("r"); n = n.parts["a"]; }"#,
            "E1327 cannot move this value: it belongs to 'n.parts'",
        ),
        (
            r#"fn f() -> () { let n = tree("r"); map.insert(n.parts, "b", n.parts["a"]); }"#,
            "E1327 cannot move this value: it belongs to 'n.parts'",
        ),
    ]);
}

#[test]
fn maps_in_maps_compare_and_go_through_json() {
    assert_prints(
        r#"let all = nest(2);
println_str(f"{all == nest(2)} {all == nest(3)}");
let marker: Option[Map[String, Map[String, Int]]] = None();
for text in ["{\"a\":{\"x\":1},\"b\":{\"x\":1,\"y\":2}}", "{\"a\":{\"x\":1},\"b\":{\"x\":\"bad\"}}"] {
    match json.parse(text) {
        Ok(value) => match json.decode_with(value, marker) {
            Ok(read) => println_int(map.size(read["b"])),
            Err(_) => println_str("refused"),
        },
        Err(_) => println_str("no JSON"),
    };
};"#,
        "true false 2 refused",
    );
}

#[test]
fn a_panic_in_the_function_of_update_ends_each_value_once() {
    assert_prints(
        r#"for n in [1, 5] {
    let task = concurrent.try_spawn(|| -> Int {
        let all = leases(2);
        map.update(all, 1, Lease { id: 3 }, |l: Lease| -> Lease { Lease { id: [10, 20][n] } });
        map.size(all)
    });
    match task {
        Ok(t) => match concurrent.join_value(t) { Ok(v) => println_int(v), Err(_) => println_str("panic") },
        Err(_) => println_str("no task"),
    };
};"#,
        "end 3 end 1 end 0 end 20 2 end 3 end 1 end 0 panic",
    );
}

/// The change can end the value that the name stands for. The result of the call is not
/// used, so no other rule sees it.
#[test]
fn a_name_ends_when_its_map_changes() {
    let name = "E1277 'x' is a value of a map in";
    assert_errors(&[
        (
            r#"fn f(all: RefMut[Map[String, Map[String, Int]]]) -> Int { let x = (*all)["k"]; map.remove(*all, "k"); map.size(x) }"#,
            name,
        ),
        (
            r#"fn f() -> Int { let all = nest(2); let x = all["k0"]; map.insert(all, "k0", small(1)); map.size(x) }"#,
            name,
        ),
        (
            r#"fn f() -> Int { let all = nest(2); let x = all["k0"]; map.clear(all); map.size(x) }"#,
            name,
        ),
        (
            r#"fn f() -> Int { let all = nest(2); let x = all["k0"]; map.update(all, "k0", small(1), |m: Map[String, Int]| -> Map[String, Int] { m }); map.size(x) }"#,
            name,
        ),
        (
            r#"fn f() -> Int { let all = nest(2); let x = all["k0"]; let _ = map.remove(all, "k0"); map.size(x) }"#,
            name,
        ),
        (
            r#"fn f() -> Int { let all = nest(2); let x = all["k0"]; match map.clear(all) { _ => map.size(x) } }"#,
            name,
        ),
        (
            r#"fn f() -> Int { let all = nest(2); both(all["k0"], map.size(map.clear(all))) }"#,
            "E1277 this value is a value of a map in",
        ),
        (
            r#"fn f() -> Int { let t = Table { name: "t", rows: nest(2) }; let x = t.rows["k0"]; map.clear(t.rows); map.size(x) }"#,
            name,
        ),
        (
            r#"fn f() -> Int { let all = nest(2); let x = all["k0"]; let r = &x; map.clear(all); map.size(*r) }"#,
            "E1277 'x' is a value of a map in",
        ),
        (
            r#"fn f() -> Int { let all = nest(2); let x = named(all, "k0"); map.clear(all); map.size(x) }"#,
            name,
        ),
        (
            r#"fn f() -> Int { let all = nest(2); let x = all["k0"]; let mut n = 0; for k in 0..2 { n = n + map.size(x); map.clear(all); }; n }"#,
            name,
        ),
    ]);
}

#[test]
fn the_message_names_the_map_and_the_change() {
    let found = errors(
        r#"fn f() -> Int { let all = nest(2); let x = all["k0"]; map.clear(all); map.size(x) }"#,
    );
    assert_eq!(
        found,
        ["E1277 'x' is a value of a map in 'all', which changed since the read (a change of the map can end its values: use the value before the change, or read it again after it)"]
    );
}

#[test]
fn copies_of_the_values_are_refused() {
    assert_errors(&[
        (
            "fn f(all: Map[String, Map[String, Int]]) -> Int { map.values(all).len }",
            "E1328 'values' copies values of its type parameter 'V'",
        ),
        (
            "fn f(all: Map[String, Map[String, Int]]) -> Int { map.entries(all).len }",
            "E1328 'entries' copies values of its type parameter 'V'",
        ),
        (
            "fn f(all: Map[String, Map[String, Int]]) -> Int { for e in all { () }; 0 }",
            "E1328 'for' copies values of its type parameter 'V'",
        ),
        (
            r#"fn f(all: Map[String, Map[String, Int]]) -> Int { let list = [all["k"]]; list.len }"#,
            "E1327 cannot move this value: it belongs to 'all'",
        ),
        (
            r#"fn f(all: Map[String, Map[String, Int]]) -> () { map.insert(all["k"], "x", 1); }"#,
            "E1378 'f' changes its parameter 'all'",
        ),
    ]);
}

#[test]
fn a_map_owns_no_references_and_no_values_that_must_be_ended() {
    assert_errors(&[
        (
            "fn f(m: Map[Int, Ref[Map[Int, Int]]]) -> Int { 0 }",
            "E1362 'Ref[Map[Int, Int]]' cannot be a value of a `Map`, because it is a reference",
        ),
        (
            "fn f(m: Map[Int, Txn]) -> Int { 0 }",
            "E1362 'Txn' cannot be a value of a `Map`, because it must be ended",
        ),
        (
            "fn f(m: Map[Int, Vec[Txn]]) -> Int { 0 }",
            "E1362 'Vec[Txn]' cannot be a value of a `Map`, because it holds 'Txn', which must be ended",
        ),
        (
            "fn f(m: Map[Map[Int, Int], Int]) -> Int { 0 }",
            "E1362 'Map[Int, Int]' cannot be a key of a `Map`, because it has one owner",
        ),
    ]);
}

/// Names for values that are data keep their value, as before.
#[test]
fn a_name_for_data_is_still_usable_after_a_change() {
    assert_prints(
        r#"let m: Map[String, Vec[Int]] = map.new_map();
map.insert(m, "a", [1, 2]);
let x = m["a"];
map.clear(m);
println_int(x.len);"#,
        "2",
    );
}
