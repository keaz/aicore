//! `Iterator` and `Iterable` of `std.iterator`: bounds with `I: Iterator`, `for` loops
//! over a type parameter, and the form that the traits had before associated types.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use liyana::diagnostics::Diagnostic;
use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

/// A project with the modules `files`, such as `("a.one", source)`. The entry is
/// the module `main`. The `module` lines are added.
fn project(files: &[(&str, &str)]) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let manifest = "[package]\nname = \"loops\"\nmain = \"src/main.liy\"\n";
    std::fs::write(dir.path().join("liyana.toml"), manifest).expect("write liyana.toml");
    let source_dir = dir.path().join("src");
    for (module, source) in files {
        let file = source_dir.join(format!("{}.liy", module.replace('.', "/")));
        std::fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
        let name = match *module {
            "main" => "loops.main",
            module => module,
        };
        std::fs::write(file, format!("module {name};\n{source}")).expect("write source");
    }
    let entry = source_dir.join("main.liy");
    (dir, entry)
}

fn aic(args: &[&str], path: &Path) -> Output {
    Command::new(support::liyana())
        .args(args)
        .arg(path)
        .env("LIYANA_LEAK_TRACE", "1")
        .output()
        .expect("run aic")
}

fn assert_lines_of(files: &[(&str, &str)], expected: &[&str]) {
    let (_dir, entry) = project(files);
    let output = aic(&["run", "--check-leaks"], &entry);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, expected, "stderr={stderr}");
    assert_eq!(output.status.code(), Some(0), "stderr={stderr}");
}

fn assert_lines(source: &str, expected: &[&str]) {
    assert_lines_of(&[("main", source)], expected);
}

fn diagnostics_of(files: &[(&str, &str)]) -> Vec<Diagnostic> {
    let (_dir, entry) = project(files);
    let front = run_on_compiler_stack("loops", move || run_frontend(&entry));
    let front = front.expect("start the checker").expect("run the checker");
    front.diagnostics
}

/// Checks that `source` has exactly these errors. Each has a code, the text of the
/// source from its first span on, and a part of its message or its help. They are in
/// the order of the source, and then of their codes.
fn assert_errors(source: &str, expected: &[(&str, &str, &str)]) {
    let text = format!("module loops.main;\n{source}");
    let diagnostics = diagnostics_of(&[("main", source)]);
    let mut found: Vec<_> = diagnostics
        .iter()
        .map(|diagnostic| {
            let span = diagnostic.spans.first().expect("a span");
            let help = diagnostic.help.join(" | ");
            let shown = format!("{} | {help}", diagnostic.message);
            (diagnostic.code.as_str(), &text[span.start..], shown)
        })
        .collect();
    found.sort_by_key(|(code, at, _)| (at.as_ptr(), *code));
    let matches = found.len() == expected.len()
        && (found.iter().zip(expected)).all(|((code, at, shown), (want, start, part))| {
            code == want && at.starts_with(start) && shown.contains(part)
        });
    assert!(matches, "found={found:#?}\nexpected={expected:#?}");
}

const IMPORTS: &str = "
import std.io;
import std.iterator;
import std.map;
import std.option;
import std.range;
import std.set;
import std.string;
import std.traits;
import std.vec;
";

/// Counts from `at` to `end`.
const COUNTER: &str = "
struct Counter { at: Int, end: Int }
impl Iterator[Counter] {
    type Item = Int;
    fn next(self: Counter) -> IterStep[Int, Counter] {
        if self.at < self.end {
            IterStep { item: Some(self.at), iter: Counter { at: self.at + 1, end: self.end } }
        } else {
            IterStep { item: None(), iter: self }
        }
    }
}
";

#[test]
fn a_generic_function_loops_over_each_iterator() {
    let source = r##"
struct Team { names: Vec[String] }
impl Iterable[Team] {
    type Item = String;
    type State = Vec[String];
    fn iter(self: Team) -> LazyIter[String, Vec[String]] { self.names.iter() }
}

fn sum[I: Iterator[Item = Int]](it: I) -> Int { let mut n = 0; for x in it { n += x; }; n }
fn count[C: Iterable](c: C) -> Int { let mut n = 0; for _ in c { n += 1; }; n }
fn line[C: Iterable](c: C) -> String where C::Item: Display {
    let mut text = "";
    for x in c { text = f"{text}<{x}>"; };
    text
}
fn list[I: Iterator](it: I) -> Vec[I::Item] {
    let mut all: Vec[I::Item] = [];
    for x in it { all = vec.push(all, x); };
    all
}
fn first[I: Iterator](it: I) -> Option[I::Item] { it.next().item }
fn last[I: Iterator](it: I) -> Option[I::Item] {
    let mut now = it;
    let mut found: Option[I::Item] = None();
    loop {
        let step = now.next();
        match step.item {
            Some(x) => { found = Some(x); now = step.iter; },
            None => { break; },
        }
    };
    found
}
fn doubled[C: Iterable[Item = Int]](c: C) -> Vec[Int] {
    c.iter().map(|x: Int| -> Int { x * 2 }).collect()
}
fn find[I: Iterator](it: I, fits: Fn(I::Item) -> Bool) -> Option[I::Item] {
    for x in it { if fits(x) { return Some(x); }; };
    None()
}
fn largest[I: Iterator](it: I) -> Option[I::Item] where I::Item: Ord {
    let mut best: Option[I::Item] = None();
    for x in it {
        best = match best { Some(b) if x < b => Some(b), _ => Some(x) };
    };
    best
}

fn main() -> Int effects { io, env } capabilities { io, env } {
    println_int(sum(Counter { at: 0, end: 5 }));
    println_int(sum([1, 2, 3]));
    println_int(sum(1..4));
    println_int(sum([1, 2, 3].iter().map(|x| x + 1).filter(|x| x > 2)));
    let team = Team { names: ["bo", "al"] };
    println_int(count(team));
    println_str(line(team));
    println_str(line([1, 2]));
    println_int(list(Counter { at: 2, end: 5 }).len);
    println_str(first(team.names).unwrap_or("none"));
    println_int(last(Counter { at: 2, end: 5 }).unwrap_or(0));
    println_int(sum(doubled([4, 5])));
    println_int(find(3..9, |x| x > 4).unwrap_or(0));
    println_str(largest(team.names).unwrap_or("none"));
    println_str(largest([""].iter().filter(|text| text.len() > 0)).unwrap_or("none"));
    let mut ages: Map[String, Int] = map.new_map();
    ages = map.insert(ages, "bo", 7);
    for entry in list(ages) { println_str(f"{entry.key} {entry.value}"); };
    let mut ids: Set[Int] = set.new_set();
    ids = set.add(ids, 6);
    println_int(sum(ids));
    0
}
"##;
    let expected = [
        "10", "6", "6", "7", "2", "<bo><al>", "<1><2>", "3", "bo", "4", "18", "5", "bo", "none",
        "bo 7", "6",
    ];
    assert_lines(&format!("{IMPORTS}{COUNTER}{source}"), &expected);
}

#[test]
fn a_loop_over_a_map_can_change_the_map() {
    let source = r#"
fn renew(ages: RefMut[Map[String, Int]]) -> () effects { io } capabilities { io } {
    for entry in *ages {
        println_str(f"{entry.key} {entry.value} of {map.size(*ages)}");
        *ages = map.insert(*ages, f"new {entry.key}", 0);
        *ages = map.remove(*ages, "cy");
    }
}
fn main() -> Int effects { io } capabilities { io } {
    let mut ages: Map[String, Int] = map.new_map();
    for name in ["cy", "al", "bo"] { ages = map.insert(ages, name, name.len()); }
    let before = ages.iter();
    renew(&mut ages);
    println_int(map.size(ages));
    println_int(before.collect().len);
    let mut ids: Set[Int] = set.new_set();
    for id in [3, 1, 2] { ids = set.add(ids, id); }
    for id in ids {
        println_int(id);
        ids = set.discard(ids, 3);
        ids = set.add(ids, id + 10);
        if id == 2 { break; }
    }
    println_int(set.set_size(ids));
    0
}
"#;
    let expected = [
        "al 2 of 3",
        "bo 2 of 3",
        "cy 2 of 4",
        "5",
        "3",
        "1",
        "2",
        "4",
    ];
    assert_lines(&format!("{IMPORTS}{source}"), &expected);
}

#[test]
fn a_generic_loop_ends_each_owner_once() {
    let source = r#"
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Conn { id: Int }
impl Drop[Conn] {
    fn drop(self: Conn) -> () effects { io } capabilities { io } { println_str(f"drop {self.id}") }
}

// The items have owners.
struct Conns { at: Int, end: Int }
impl Iterator[Conns] {
    type Item = Conn;
    fn next(self: Conns) -> IterStep[Conn, Conns] {
        if self.at < self.end {
            let item = Some(Conn { id: self.at });
            IterStep { item: item, iter: Conns { at: self.at + 1, end: self.end } }
        } else {
            IterStep { item: None(), iter: self }
        }
    }
}

// The iterator itself has one.
struct Held { conn: Conn, left: Int }
impl Iterator[Held] {
    type Item = Int;
    fn next(self: Held) -> IterStep[Int, Held] {
        if self.left > 0 {
            IterStep { item: Some(self.left), iter: Held { conn: self.conn, left: self.left - 1 } }
        } else {
            IterStep { item: None(), iter: self }
        }
    }
}

fn count[I: Iterator](it: I) -> Int { let mut n = 0; for _ in it { n += 1; }; n }
fn walk[I: Iterator](it: I) -> Int { let mut n = 0; for x in it { n += 1; let y = x; }; n }
fn at[I: Iterator](it: I, place: Int) -> Option[I::Item] {
    let mut n = 0;
    for x in it { if n == place { return Some(x); }; n += 1; };
    None()
}
fn some[I: Iterator](it: I, most: Int) -> Vec[I::Item] {
    let mut all: Vec[I::Item] = [];
    for x in it { if all.len == most { break; }; all = vec.push(all, x); };
    all
}
fn without_first[I: Iterator](it: I) -> I { it.next().iter }

fn main() -> Int effects { io } capabilities { io } {
    println_int(count(Conns { at: 0, end: 2 }));
    println_int(walk(Conns { at: 10, end: 12 }));
    let found = at(Conns { at: 20, end: 24 }, 1);
    println_str("found");
    let part = some(Conns { at: 30, end: 34 }, 2);
    println_int(part.len);
    println_int(count(Held { conn: Conn { id: 40 }, left: 3 }));
    println_int(walk(without_first(Held { conn: Conn { id: 50 }, left: 3 })));
    0
}
"#;
    let expected = [
        "drop 0", "drop 1", "2", "drop 10", "drop 11", "2", "drop 20", "found", "drop 32", "2",
        "drop 40", "3", "drop 50", "2", "drop 30", "drop 31", "drop 21",
    ];
    assert_lines(&format!("{IMPORTS}{source}"), &expected);
}

#[test]
fn a_loop_chooses_the_trait_of_std() {
    let source = r##"
// Traits of the program with the same method names.
trait HasIter[T] { fn iter(self: T) -> Int; }
trait Named[T] { fn next(self: T) -> String; }
impl HasIter[Counter] { fn iter(self: Counter) -> Int { 7 } }
impl Named[Counter] { fn next(self: Counter) -> String { "named" } }
fn all[T: Named + HasIter + Iterator](t: T) -> Int {
    let mut n = t.iter();
    for _ in t { n += 1; };
    n
}

// A type with both traits, and a function with both bounds.
struct Both { v: Vec[Int] }
impl Iterable[Both] {
    type Item = Int;
    type State = Vec[Int];
    fn iter(self: Both) -> LazyIter[Int, Vec[Int]] { self.v.iter() }
}
impl Iterator[Both] {
    type Item = String;
    fn next(self: Both) -> IterStep[String, Both] { IterStep { item: None(), iter: self } }
}
fn by_iter[T: Iterator + Iterable](t: T) -> Int { let mut n = 0; for _ in t { n += 1; }; n }
fn by_next[T: Iterator](t: T) -> Int { let mut n = 0; for _ in t { n += 1; }; n }

// Loops in default methods, over `Self` and over an associated type.
trait Bag[B] {
    type Items: Iterator;
    fn items(self: B) -> Self::Items;
    fn total(self: B) -> Int { let mut n = 0; for _ in self.items() { n += 1; }; n }
}
struct Sack { v: Vec[String] }
impl Bag[Sack] { type Items = Vec[String]; fn items(self: Sack) -> Vec[String] { self.v } }
fn joined[B: Bag](b: B) -> String where B::Items: Iterator[Item = String] {
    let mut text = "";
    for x in b.items() { text = f"{text}{x}"; };
    text
}
trait Sums[I: Iterator[Item = Int]] {
    fn sum(self: I) -> Int { let mut n = 0; for x in self { n += x; }; n }
}
impl Sums[Counter] {}
impl Sums[Vec[Int]] {}

// An iterator for each type with a bound.
trait Steps[T] { fn left(self: T) -> Int; fn less(self: T) -> T; }
struct Down { n: Int }
impl Steps[Down] {
    fn left(self: Down) -> Int { self.n }
    fn less(self: Down) -> Down { Down { n: self.n - 2 } }
}
impl[T: Steps] Iterator[T] {
    type Item = Int;
    fn next(self: T) -> IterStep[Int, T] {
        if self.left() > 0 {
            IterStep { item: Some(self.left()), iter: self.less() }
        } else {
            IterStep { item: None(), iter: self }
        }
    }
}
fn steps[T: Steps](t: T) -> Int { let mut n = 0; for x in t { n += x; }; n }

// An iterator that holds another one.
struct Peeked[I: Iterator] { it: I, held: Option[I::Item] }
impl[I: Iterator] Iterator[Peeked[I]] {
    type Item = I::Item;
    fn next(self: Peeked[I]) -> IterStep[I::Item, Peeked[I]] {
        IterStep { item: self.held, iter: peeked(self.it) }
    }
}
fn peeked[I: Iterator](it: I) -> Peeked[I] {
    let step = it.next();
    Peeked { it: step.iter, held: step.item }
}

fn main() -> Int effects { io } capabilities { io } {
    println_int(all(Counter { at: 0, end: 3 }));
    println_int(by_iter(Both { v: [1, 2] }) * 10 + by_next(Both { v: [1, 2] }));
    let sack = Sack { v: ["a", "b"] };
    println_str(f"{sack.total()} {joined(sack)}");
    println_int(Counter { at: 1, end: 4 }.sum() + [4, 5].sum());
    let mut total = 0;
    for x in (Down { n: 6 }) { total += x; };
    println_str(f"{total} {steps(Down { n: 4 })} {by_next(Down { n: 4 })}");
    for x in peeked([5, 6]) { println_int(x); };
    for x in peeked(peeked(Counter { at: 1, end: 3 })) { println_int(x); };
    0
}
"##;
    let expected = ["10", "20", "2 ab", "15", "12 6 2", "5", "6", "1", "2"];
    assert_lines(&format!("{IMPORTS}{COUNTER}{source}"), &expected);
}

#[test]
fn a_loop_over_a_type_parameter_needs_a_bound() {
    let source = r#"
trait Holder[S] { type Item; fn get(self: S) -> Self::Item; }
struct Plain { n: Int }
fn none[T](t: T) -> () { for x in t { }; }
fn of_item[S: Holder](s: S) -> () { for x in s.get() { }; }
fn adds[I: Iterator](it: I) -> Int { let mut n = 0; for x in it { n += x; }; n }
fn sum[I: Iterator[Item = Int]](it: I) -> Int { 0 }
fn main() -> Int {
    let a = sum(Plain { n: 1 });
    let b = sum(["a"]);
    let c = sum(1u8..3u8);
    for x in (Plain { n: 1 }) { };
    0
}
"#;
    assert_errors(
        &format!("{IMPORTS}{source}"),
        &[
            (
                "E1228",
                "for x in t",
                "add the bound to 'T' (`T: Iterator`)",
            ),
            (
                "E1228",
                "for x in s.get()",
                "missing 'S::Item.iter()' or 'S::Item.next()' | add `where S::Item: Iterator`",
            ),
            ("E1230", "n += x", "found 'Int' and 'I::Item'"),
            (
                "E1258",
                "sum(Plain",
                "type 'Plain' does not satisfy trait bound 'I: Iterator'",
            ),
            ("E1348", "sum([\"a\"])", "String"),
            (
                "E1258",
                "sum(1u8",
                "type 'Range[UInt8]' does not satisfy trait bound",
            ),
            ("E1228", "for x in (Plain", "`impl Iterator[Plain] { .. }`"),
        ],
    );
}

/// The blocks that the examples and the tests had before the traits had associated
/// types, and other ways to write one. The second text is what the fix makes of the
/// first one.
const FORMER_BLOCKS: &[(&str, &str)] = &[
    (
        r#"
impl Iterator[Counter, Int] {
    fn next[T, U](self: Counter) -> IterStep[Int, Counter] {
"#,
        r#"
impl Iterator[Counter] {
    type Item = Int;

    fn next(self: Counter) -> IterStep[Int, Counter] {
"#,
    ),
    (
        r#"
// A stack.
impl[T] Iterator[Stack[T], T] { // from the end
    // The last one.
    fn next[A, B] (self: Stack[T]) -> IterStep[T, Stack[T]] {
"#,
        r#"
// A stack.
impl[T] Iterator[Stack[T]] { type Item = T; // from the end
    // The last one.
    fn next (self: Stack[T]) -> IterStep[T, Stack[T]] {
"#,
    ),
    (
        r#"
impl[K, V] Iterable[Pairs[K, V], MapEntry[K, V], Vec[MapEntry[K, V]]] {
    fn iter[Unused, Other](self: Pairs[K, V]) -> LazyIter[MapEntry[K, V], Vec[MapEntry[K, V]]] {
"#,
        r#"
impl[K, V] Iterable[Pairs[K, V]] {
    type Item = MapEntry[K, V];
    type State = Vec[MapEntry[K, V]];

    fn iter(self: Pairs[K, V]) -> LazyIter[MapEntry[K, V], Vec[MapEntry[K, V]]] {
"#,
    ),
    (
        "impl Iterator[Once, (Int, Vec[String])] { fn next[A, B](self: Once)",
        "impl Iterator[Once] { type Item = (Int, Vec[String]); fn next(self: Once)",
    ),
];

const FORMER_PROGRAM: &str = r#"
struct Counter { at: Int, end: Int }

impl Iterator[Counter, Int] {
    fn next[T, U](self: Counter) -> IterStep[Int, Counter] {
        if self.at < self.end {
            IterStep { item: Some(self.at), iter: Counter { at: self.at + 1, end: self.end } }
        } else {
            IterStep { item: None(), iter: self }
        }
    }
}

struct Stack[T] { items: Vec[T] }

// A stack.
impl[T] Iterator[Stack[T], T] { // from the end
    // The last one.
    fn next[A, B] (self: Stack[T]) -> IterStep[T, Stack[T]] {
        let step = self.items.next();
        IterStep { item: step.item, iter: Stack { items: step.iter } }
    }
}

struct Pairs[K, V] { m: Map[K, V] }

impl[K, V] Iterable[Pairs[K, V], MapEntry[K, V], Vec[MapEntry[K, V]]] {
    fn iter[Unused, Other](self: Pairs[K, V]) -> LazyIter[MapEntry[K, V], Vec[MapEntry[K, V]]] {
        self.m.iter()
    }
}

struct Once { is_new: Bool }
impl Iterator[Once, (Int, Vec[String])] { fn next[A, B](self: Once) -> IterStep[(Int, Vec[String]), Once] { if self.is_new { IterStep { item: Some((4, ["x", "y"])), iter: Once { is_new: false } } } else { IterStep { item: None(), iter: self } } } }

fn main() -> Int effects { io } capabilities { io } {
    for x in (Counter { at: 1, end: 3 }) { println_int(x); };
    for x in (Stack { items: ["a", "b"] }) { println_str(x); };
    let mut m: Map[String, Int] = map.new_map();
    m = map.insert(m, "k", 7);
    for x in (Pairs { m: m }) { println_str(f"{x.key} {x.value}"); };
    for x in (Once { is_new: true }) { println_int(x.0 + x.1.len); };
    0
}
"#;

#[test]
fn a_loop_over_items_of_an_unknown_type_is_one_error() {
    assert_errors(
        "import std.vec;\nfn main() -> Int { for x in [] { let y = 1; }; 0 }\n",
        &[(
            "E1204",
            "[] {",
            "the items of this `for` loop | bind the value with its type before the loop: `let items: Vec[Int] = ..;`",
        )],
    );
    // The loop is the only error, also when a later use says what the type is.
    for rest in ["", "v = vec.push(v, 1);"] {
        assert_errors(
            &format!("import std.vec;\nfn main() -> Int {{ let mut v = vec.new_vec(); for x in v {{ let y = 1; }}; {rest} 0 }}\n"),
            &[(
                "E1204",
                "v {",
                "the items of 'v' | write the type at the binding: `let v: Vec[Int] = ..;`",
            )],
        );
    }
    // An earlier error is the reason.
    assert_errors(
        r#"import std.iterator;
struct Bag[T] { items: Vec[T] }
impl[T] Iterable[Bag[T], T, Vec[T]] { fn iter[A, B, C](self: Bag[T]) -> LazyIter[T, Vec[T]] { self.items.iter() } }
fn main() -> Int { let b = Bag { items: [1, 2] }; for x in b { let y = x; }; 0 }
"#,
        &[
            (
                "E1345",
                "Iterable[Bag[T]",
                "write `impl[T] Iterable[Bag[T]] {",
            ),
            ("E1304", "[1, 2]", "add `import std.vec;`"),
        ],
    );
}

#[test]
fn apply_fixes_gives_a_former_impl_the_new_form() {
    let source = format!("{IMPORTS}{FORMER_PROGRAM}");
    // One error for each block, and no other one, because the bodies are right.
    assert_errors(
        &source,
        &[
            (
                "E1345",
                "Iterator[Counter, Int]",
                "`Iterator` takes only the type of the iterator: the `impl` says with `type Item = Int;` what the other type is | write `impl Iterator[Counter] { type Item = Int; fn next(self: Counter) -> .. }`",
            ),
            ("E1345", "Iterator[Stack[T], T]", "write `impl[T] Iterator[Stack[T]] { type Item = T;"),
            (
                "E1345",
                "Iterable[Pairs[K, V]",
                "`Iterable` takes only the type of the collection: the `impl` says with `type Item = MapEntry[K, V];` and `type State = Vec[MapEntry[K, V]];` what the other types are",
            ),
            ("E1345", "Iterator[Once", "`next` has no type parameters"),
        ],
    );

    let (_dir, entry) = project(&[("main", &source)]);
    let output = aic(&["diag", "apply-fixes"], &entry);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let fixed = std::fs::read_to_string(&entry).expect("read the program");
    let mut expected = format!("module loops.main;\n{source}");
    for (before, after) in FORMER_BLOCKS {
        assert!(expected.contains(before), "{before}");
        expected = expected.replace(before, after);
    }
    assert_eq!(fixed, expected);
    let output = aic(&["run", "--check-leaks"], &entry);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "1\n2\na\nb\nk 7\n6\n", "{output:?}");
}

#[test]
fn a_former_impl_can_be_in_part_new_or_wrong() {
    let source = r#"
struct A { n: Int }
struct B { n: Int }
struct C[T] { n: Vec[T] }
struct D { n: Int }
impl Iterator[A, Int] { type Item = Int; fn next(self: A) -> IterStep[Int, A] { IterStep { item: None(), iter: self } } }
impl Iterator[C[T], T] { fn next[T, U](self: C[T]) -> IterStep[T, C[T]] { IterStep { item: None(), iter: self } } }
impl Iterator[D, Int] { fn next[X, Y](self: D) -> IterStep[String, D] { IterStep { item: None(), iter: self } } }
trait Ints[S]: Iterator[S, Int] { fn sum(self: S) -> Int; }
fn main() -> Int { 0 }
"#;
    let source = format!("{IMPORTS}{source}");
    assert_errors(
        &source,
        &[
            ("E1345", "Iterator[A, Int]", "write `impl Iterator[A] {"),
            (
                "E1345",
                "Iterator[C[T], T]",
                "write `impl[T] Iterator[C[T]] {",
            ),
            ("E1345", "Iterator[D, Int]", "write `impl Iterator[D] {"),
            (
                "E1108",
                "fn next[X, Y](self: D)",
                "expected 'IterStep[Int, D]', found 'IterStep[String, D]'",
            ),
            (
                "E1350",
                "Iterator[S, Int]",
                "`trait Ints[S: Iterator[Item = ..]]`",
            ),
        ],
    );
    let (_dir, entry) = project(&[("main", &source)]);
    aic(&["diag", "apply-fixes"], &entry);
    let fixed = std::fs::read_to_string(&entry).expect("read the program");
    for block in [
        "impl Iterator[A] { type Item = Int; fn next(self: A) ->",
        "impl[T] Iterator[C[T]] { type Item = T; fn next(self: C[T]) ->",
        "impl Iterator[D] { type Item = Int; fn next(self: D) ->",
    ] {
        assert!(fixed.contains(block), "{block}\n{fixed}");
    }
}

#[test]
fn a_former_impl_in_another_module_gets_its_fix_there() {
    let files = [
        (
            "a.steps",
            "import std.iterator;\npub struct Tick { pub n: Int }\nimpl Iterator[Tick, Int] {\n    fn next[A, B](self: Tick) -> IterStep[Int, Tick] { IterStep { item: None(), iter: self } }\n}\n",
        ),
        (
            "own.page",
            "pub trait Iterator[S, I] { fn next[A, B](self: S) -> I; }\npub struct Book { pub n: Int }\nimpl Iterator[Book, Int] { fn next[A, B](self: Book) -> Int { self.n } }\n",
        ),
        (
            "main",
            "import a.steps;\nimport own.page;\nfn main() -> Int { for x in (Tick { n: 1 }) { }; Book { n: 0 }.next() }\n",
        ),
    ];
    let found = diagnostics_of(&files);
    let [error] = &found[..] else {
        panic!("{found:#?}");
    };
    assert_eq!(error.code, "E1345");
    let span = error.spans.first().expect("a span");
    assert!(span.file.ends_with("a/steps.liy"), "{error:#?}");
}
