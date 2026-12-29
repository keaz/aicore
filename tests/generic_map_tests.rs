//! `Map` and `Set` with any key that has `Hash` and `Eq`, and any data as
//! values (TRAIT-T7, #483): the order of the entries, who owns them, and the
//! diagnostics of types that cannot be stored.
//!
//! The programs run under `aic run --check-leaks`, which reports a key or value
//! that is never released and stops at one that is released twice.

use std::process::{Command, Output};

use aicore::diagnostics::Severity;
use tempfile::tempdir;

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

const PRELUDE: &str = r#"
import std.box;
import std.concurrent;
import std.fs;
import std.io;
import std.map;
import std.set;
import std.string;
import std.traits;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }

// Few hashes for many keys, and no order.
struct Tile { x: Int, name: String }
impl Hash[Tile] { fn hash(self: Tile) -> UInt64 { (self.x % 3).hash() } }

// The order goes down.
struct Rank { level: Int }
impl Hash[Rank] { fn hash(self: Rank) -> UInt64 { self.level.hash() } }
impl Ord[Rank] { fn cmp(self: Rank, other: Rank) -> Ordering { other.level.cmp(self.level) } }

fn tile(x: Int) -> Tile { Tile { x: x, name: f"tile {x}" } }
"#;

fn run(source: &str) -> Output {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    std::fs::write(&file, format!("{PRELUDE}{source}")).expect("write source");
    Command::new(support::aic())
        .arg("run")
        .arg(&file)
        .arg("--check-leaks")
        .env("AIC_LEAK_TRACE", "1")
        .output()
        .expect("run aic")
}

fn assert_lines(source: &str, expected: &[&str]) {
    let output = run(source);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        expected,
        "stderr={stderr}"
    );
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

/// The errors of a program as `CODE message (help)`, without repeats.
fn errors(source: &str) -> Vec<String> {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    std::fs::write(&path, format!("{PRELUDE}{source}")).expect("write source");
    let front = run_on_compiler_stack("generic maps", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    let mut found = front
        .diagnostics
        .iter()
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|it| format!("{} {} ({})", it.code, it.message, it.help.join("; ")))
        .collect::<Vec<_>>();
    found.dedup();
    found
}

#[test]
fn keys_and_values_of_any_data_type() {
    assert_lines(
        r#"
enum Shape { Dot, Line(Int), Text(String) }
impl Hash[Shape] {
    fn hash(self: Shape) -> UInt64 {
        match self { Dot => 0u64, Line(n) => n.hash(), Text(t) => t.hash() }
    }
}

fn count[K](keys: Vec[K]) -> Map[K, Int] {
    let mut found: Map[K, Int] = map.new_map();
    for key in keys {
        let old = match map.get(found, key) { Some(n) => n, None => 0 };
        found = map.insert(found, key, old + 1);
    };
    found
}

fn main() -> Int effects { io } capabilities { io } {
    let mut tiles: Map[Tile, Vec[Int]] = map.new_map();
    for x in [4, 1, 7] { tiles = map.insert(tiles, tile(x), [x, x * x]); };
    println_str([map.get(tiles, tile(7)), map.get(tiles, tile(8))].debug());
    println_str([map.contains_key(tiles, tile(1)), map.contains_key(tiles, Tile { x: 1, name: "" })].debug());
    println_str(count(["b", "a", "b"]).debug());
    println_str(count([[2, 1], [], [2, 1]]).debug());
    println_str(count([Some(('x', -2i8)), None, Some(('x', -2i8))]).debug());
    println_str(count([(), ()]).debug());
    println_str(count([9223372036854775809u64, 1u64]).debug());
    let mut parts: Map[(Int, Bool), Option[Float64]] = map.new_map();
    parts = map.insert(parts, (1, true), Some(0.5));
    parts = map.insert(parts, (1, false), None);
    println_str(parts.debug());
    let mut shapes: Set[Shape] = set.new_set();
    for shape in [Shape::Text("t"), Shape::Dot, Shape::Line(0), Shape::Text("t")] {
        shapes = set.add(shapes, shape);
    };
    println_str([set.set_size(shapes), if set.has(shapes, Shape::Line(1)) { 1 } else { 0 }].debug());
    0
}
"#,
        &[
            "[Some([7, 49]), None]",
            "[true, false]",
            r#"{"a": 1, "b": 2}"#,
            "{[]: 1, [2, 1]: 2}",
            "{None: 1, Some(('x', -2)): 2}",
            "{(): 2}",
            "{1: 1, 9223372036854775809: 1}",
            "{(1, false): None, (1, true): Some(0.5)}",
            "[3, 0]",
        ],
    );
}

const ORDER: &str = r#"
fn show(tiles: Map[Tile, Int]) -> () effects { io } capabilities { io } {
    let mut line = "";
    for entry in map.entries(tiles) { line = f"{line}{entry.key.x}:{entry.value} "; };
    println_str(line);
}

fn main() -> Int effects { io } capabilities { io } {
    let mut tiles: Map[Tile, Int] = map.new_map();
    for x in [5, 2, 9, 0, 7] { tiles = map.insert(tiles, tile(x), x * 10); };
    show(tiles);
    tiles = map.insert(tiles, tile(2), 21);
    tiles = map.remove(tiles, tile(9));
    tiles = map.insert(tiles, tile(9), 91);
    show(tiles);

    let mut many: Map[Tile, Int] = map.new_map();
    let mut i = 0;
    while i < 500 { many = map.insert(many, tile(i * 7919 % 500), i); i = i + 1; };
    i = 0;
    while i < 500 { if i % 4 != 0 { many = map.remove(many, tile(i)); }; i = i + 1; };
    let mut last = -1;
    let mut in_order = true;
    for at in map.values(many) { if at <= last { in_order = false; }; last = at; };
    println_str([map.size(many), vec.vec_len(map.keys(many)), if in_order { 1 } else { 0 }].debug());

    let mut ranks: Set[Rank] = set.new_set();
    for level in [3, 11, 7, 3, 20] { ranks = set.add(ranks, Rank { level: level }); };
    println_str(vec.map_vec(set.to_vec(ranks), |rank: Rank| -> Int { rank.level }).debug());
    0
}
"#;

/// Ascending keys with `Ord`, the order of arrival without it.
#[test]
fn the_order_of_the_entries_is_the_documented_one() {
    assert_lines(
        ORDER,
        &[
            "5:50 2:20 9:90 0:0 7:70 ",
            "5:50 2:21 0:0 7:70 9:91 ",
            "[125, 125, 1]",
            "[20, 11, 7, 3]",
        ],
    );
}

#[test]
fn the_order_is_the_same_in_each_run_and_for_each_hash() {
    let first = run(ORDER).stdout;
    assert!(!first.is_empty());
    for _ in 0..2 {
        assert_eq!(run(ORDER).stdout, first);
    }
    let other_hash = PRELUDE.replace("(self.x % 3).hash()", "(self.x * 31, 7).hash()");
    assert_ne!(other_hash, PRELUDE);
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    std::fs::write(&file, format!("{other_hash}{ORDER}")).expect("write source");
    let output = Command::new(support::aic())
        .arg("run")
        .arg(&file)
        .output()
        .expect("run aic");
    assert_eq!(output.stdout, first);
}

/// A replaced, removed or cleared entry goes at once, and the rest with the
/// map. Closures and `dyn` values own more data, and a `Vec` of closures must
/// not become a part of itself.
#[test]
fn a_map_releases_its_keys_and_values_once() {
    assert_lines(
        r#"
trait Speak { fn speak(self: Self) -> String; }
struct Dog { name: String, tags: Vec[String] }
impl Speak[Dog] { fn speak(self: Dog) -> String { f"{self.name} {self.tags.debug()}" } }

fn main() -> Int effects { io } capabilities { io } {
    let mut jobs: Map[Tile, Fn(Int) -> Int] = map.new_map();
    let mut i = 0;
    while i < 60 {
        let name = f"job {i}";
        jobs = map.insert(jobs, tile(i % 12), |x: Int| -> Int { x + string.len(name) });
        if i % 5 == 0 { jobs = map.remove(jobs, tile(i % 12)); };
        i = i + 1;
    };
    match map.get(jobs, tile(9)) { Some(job) => print_int(job(100)), None => print_int(0) };
    jobs = map.clear(jobs);
    print_int(map.size(jobs));
    jobs = map.insert(jobs, tile(1), |x: Int| -> Int { x * 2 });
    match map.get(jobs, tile(1)) { Some(job) => print_int(job(4)), None => print_int(0) };
    map.close_map(jobs);

    let mut pets: Map[String, dyn Speak] = map.new_map();
    for name in ["rex", "max"] {
        pets = map.insert(pets, "dog", Dog { name: name, tags: [f"{name}!"] });
    };
    for pet in map.values(pets) { println_str(pet.speak()); };

    let mut groups: Map[String, Vec[Fn() -> Int]] = map.new_map();
    let mut group: Vec[Fn() -> Int] = [|| -> Int { 1 }];
    groups = map.insert(groups, "a", group);
    group = vec.push(group, || -> Int { vec.vec_len(group) + 10 });
    groups = map.insert(groups, "a", group);
    i = 0;
    while i < 20 {
        let old = match map.get(groups, "a") { Some(it) => it, None => [] };
        groups = map.insert(groups, "a", vec.push(old, || -> Int { vec.vec_len(old) }));
        i = i + 1;
    };
    let mut results: Vec[Int] = [];
    match map.get(groups, "a") {
        Some(it) => { for f in it { results = vec.push(results, f()); }; },
        None => (),
    };
    println_str([vec.vec_len(results), results[0], results[1], results[21]].debug());

    let text = f"key and value {i}";
    let mut same: Map[String, String] = map.new_map();
    same = map.insert(same, text, text);
    println_str(same.debug());
    0
}
"#,
        &[
            "106",
            "0",
            "8",
            r#"max ["max!"]"#,
            "[22, 1, 11, 21]",
            r#"{"key and value 20": "key and value 20"}"#,
        ],
    );
}

#[test]
fn maps_are_equal_when_they_have_the_same_entries() {
    assert_lines(
        r#"
fn of(xs: Vec[Int]) -> Map[Tile, Vec[Int]] {
    let mut tiles: Map[Tile, Vec[Int]] = map.new_map();
    for x in xs { tiles = map.insert(tiles, tile(x), [x]); };
    tiles
}

fn main() -> Int effects { io } capabilities { io } {
    println_str([
        of([1, 2, 3]) == of([3, 1, 2]),
        of([1, 2]) == of([1, 2, 3]),
        of([1, 2, 4]) == of([1, 2, 3]),
        of([1]) == map.insert(of([1]), tile(1), [1, 1]),
        of([]) == map.clear(of([1])),
    ].debug());
    let mut odd: Map[Int, Float64] = map.new_map();
    odd = map.insert(odd, 1, 0.0 / 0.0);
    println_str([odd == odd].debug());
    0
}
"#,
        &["[true, false, false, false, true]", "[false]"],
    );
}

/// The blocks of the entries have shared counts, because the map and the values
/// of several threads refer to them at the same time.
#[test]
fn threads_can_share_a_map_of_vectors() {
    assert_lines(
        r#"
fn work(owner: Arc[Map[Tile, Vec[String]]], base: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let mut seen = 0;
    let mut i = 0;
    while i < 1500 {
        match arc_get(owner) {
            Ok(tiles) => {
                map.insert(tiles, tile((base + i) % 30), [f"from {base}", f"{i}"]);
                match map.get(tiles, tile(i % 30)) {
                    Some(texts) => { seen = seen + vec.vec_len(vec.push(texts, "mine")); },
                    None => (),
                };
                if i % 7 == 0 { map.remove(tiles, tile(i % 30)); };
                if i % 400 == 0 { seen = seen + vec.vec_len(map.entries(tiles)); };
            },
            Err(_) => (),
        };
        i = i + 1;
    };
    if seen > 0 { 1 } else { 0 }
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let tiles: Map[Tile, Vec[String]] = map.new_map();
    let mine = ["a", "b"];
    map.insert(tiles, tile(1), mine);
    let owner: Arc[Map[Tile, Vec[String]]] = arc_new(tiles);
    let second = arc_clone(owner);
    let third = arc_clone(owner);
    let one = spawn(|| -> Int { work(second, 1) });
    let two = spawn(|| -> Int { work(third, 17) });
    let done = work(owner, 5);
    let first_done = match join_value(one) { Ok(n) => n, Err(_) => 0 };
    let second_done = match join_value(two) { Ok(n) => n, Err(_) => 0 };
    println_str([done + first_done + second_done, vec.vec_len(mine)].debug());
    0
}
"#,
        &["[3, 2]"],
    );
}

/// Entries can be longer than the stack is deep. That is true for a release, for
/// `==`, for a value that goes to a second thread, and for maps that hold each
/// other through closures.
#[test]
fn recursive_values_and_boxes_can_be_stored() {
    assert_lines(
        r#"
enum List { Nil, Cons(Int, Box[List]) }
struct Tree { name: String, kids: Vec[Tree] }
impl Hash[Tree] { fn hash(self: Tree) -> UInt64 { (self.name, self.kids).hash() } }

fn list(size: Int, last: Int) -> List {
    let mut result = Cons(last, box.new_box(Nil()));
    let mut i = 1;
    while i < size { result = Cons(i, box.new_box(result)); i = i + 1; };
    result
}

fn length(values: List) -> Int {
    let mut rest = values;
    let mut size = 0;
    let mut goes_on = true;
    while goes_on {
        match rest {
            Cons(_, next) => { size = size + 1; rest = *next; },
            Nil => { goes_on = false; },
        };
    };
    size
}

fn lists(last: Int) -> Map[Int, List] {
    let mut result: Map[Int, List] = map.new_map();
    result = map.insert(result, 1, list(100000, last));
    result
}

fn tree(name: String) -> Tree { Tree { name: name, kids: [Tree { name: "leaf", kids: [] }] } }

fn around(inner: Map[Int, Fn() -> Int]) -> Map[Int, Fn() -> Int] {
    let mut result: Map[Int, Fn() -> Int] = map.new_map();
    map.insert(result, 0, || -> Int { map.size(inner) })
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    println_str([lists(7) == lists(7), lists(7) == lists(8)].debug());

    let mut trees: Map[Tree, Box[Int]] = map.new_map();
    trees = map.insert(trees, tree("a"), box.new_box(1));
    trees = map.insert(trees, tree("b"), box.new_box(2));
    trees = map.insert(trees, tree("a"), box.new_box(3));
    println_str(map.values(trees).debug());
    let mut names: Set[Box[String]] = set.new_set();
    for name in ["z", "a", "z"] { names = set.add(names, box.new_box(name)); };
    println_str(set.to_vec(names).debug());

    let values = list(100000, 0);
    let mut twice = map.insert(lists(1), 2, values);
    twice = map.insert(twice, 3, values);
    let owner = arc_new(twice);
    let other = arc_clone(owner);
    let task = spawn(|| -> Int {
        match arc_get(other) {
            Ok(all) => match map.get(all, 3) { Some(found) => length(found), None => 0 },
            Err(_) => 0,
        }
    });
    print_int(match join_value(task) { Ok(size) => size, Err(_) => 0 });
    print_int(length(values));

    let mut chain: Map[Int, Fn() -> Int] = map.new_map();
    let mut i = 0;
    while i < 50000 { chain = around(chain); i = i + 1; };
    let first = arc_new(chain);
    let second = arc_clone(first);
    let sizes = spawn(|| -> Int {
        match arc_get(second) {
            Ok(outer) => match map.get(outer, 0) { Some(size) => size(), None => 0 },
            Err(_) => 0,
        }
    });
    print_int(match join_value(sizes) { Ok(size) => size, Err(_) => 0 });
    0
}
"#,
        &[
            "[true, false]",
            "[3, 2]",
            r#"["a", "z"]"#,
            "100000",
            "100000",
            "1",
        ],
    );
}

#[test]
fn types_that_cannot_be_stored_have_a_diagnostic() {
    let one_owner_help = "keep the values in a `Vec` and store the index of each value in the map";
    let cases: &[(&str, &[&str])] = &[
        (
            "fn f(m: Map[Float64, Int]) -> Int { 0 }",
            &["E1361 'Float64' cannot be a key of a `Map`", "NaN is not equal to itself"],
        ),
        (
            "struct Plain { x: Int }\nfn f(s: Set[Plain]) -> Int { 0 }",
            &["E1361 'Plain' cannot be a member of a `Set`", "impl Hash[Plain]"],
        ),
        (
            "fn f(m: Map[(Int, Vec[Float32]), Int]) -> Int { 0 }",
            &["E1361", "'Float32' has no `Hash`"],
        ),
        (
            "fn f(m: Map[Int, FileHandle]) -> Int { 0 }",
            &[
                "E1362 'FileHandle' cannot be a value of a `Map`, because it has one owner",
                one_owner_help,
            ],
        ),
        (
            "fn f(m: Map[Int, Map[Int, Int]]) -> Int { 0 }",
            &["E1362 'Map[Int, Int]' cannot be a value of a `Map`", one_owner_help],
        ),
        (
            "struct Lease { id: Int }\nimpl Drop[Lease] { fn drop(self: Lease) -> () effects { io } capabilities { io } { println_str(\"x\"); } }\nfn f(m: Map[Int, Vec[Lease]]) -> Int { 0 }",
            &["E1362", "because it holds 'Lease', which has one owner", one_owner_help],
        ),
        (
            "struct Node { file: FileHandle, next: Option[Box[Node]] }\nfn f(m: Map[Int, Box[Node]]) -> Int { 0 }",
            &["E1362", "because it holds 'FileHandle', which has one owner", one_owner_help],
        ),
        (
            "fn f(m: Map[Int, Ref[Int]]) -> Int { 0 }",
            &["E1362", "because it is a reference", "store the value"],
        ),
        (
            "fn once[Q](q: Q) -> Int {\n    let mut seen: Set[Q] = set.new_set();\n    seen = set.add(seen, q);\n    set.set_size(seen)\n}\nfn f() -> Int { once(1.5) }",
            &["E1361 'Float64' cannot be a key of a `Map` or a member of a `Set`", "type parameter 'Q'"],
        ),
    ];
    for (source, parts) in cases {
        let found = errors(&format!("{source}\nfn main() -> Int {{ 0 }}\n"));
        let [error] = &found[..] else {
            panic!("{source}\nexpected one error, found {found:#?}");
        };
        for part in *parts {
            assert!(error.contains(part), "{source}\nno '{part}' in: {error}");
        }
    }
}
