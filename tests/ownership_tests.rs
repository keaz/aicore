//! Ownership of resource handles in the checker (MEM-T3, #471): every way a
//! handle can move, with its diagnostic, and proof that shared values are
//! never reported. The same for values with a `drop` method (MEM-T8). And ownership of data (MEM-T7): what each function borrows
//! and takes, and where a value gets a second owner.

use std::fs;
use std::thread;

use aicore::diagnostics::Severity;
use aicore::ir;
use aicore::ownership::ParamMode;

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

const PRELUDE: &str = r#"
import std.box;
import std.bytes;
import std.concurrent;
import std.map;
import std.set;
import std.string;
import std.vec;

trait Drop[T] { fn drop(self: T) -> (); }
fn open() -> Map[String, Int] { map.new_map() }
fn size_of(m: Map[String, Int]) -> Int { map.size(m) }
fn finish(m: Map[String, Int]) -> Int { map.close_map(m); 1 }
fn flag() -> Bool { true }
struct Holder { m: Map[String, Int], n: Int }
struct Two { a: Map[String, Int], b: Map[String, Int] }
fn close_holder(h: Holder) -> Int { map.close_map(h.m); h.n }
"#;

/// The errors of a program after `PRELUDE`, as `CODE message`.
fn errors(source: &str) -> Vec<String> {
    program_errors(&format!("{PRELUDE}{source}"))
}

fn program_errors(source: &str) -> Vec<String> {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, source).expect("write source");
    let front = run_on_compiler_stack("ownership", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    front
        .diagnostics
        .iter()
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|diagnostic| {
            // After the move come the places in the called functions;
            // `a_lost_value_shows_where_the_called_function_keeps_it` tests
            // them.
            let moved = diagnostic.spans.iter().position(|span| {
                span.label
                    .as_ref()
                    .is_some_and(|label| label.starts_with("value moved here"))
            });
            let own = moved.map_or(diagnostic.spans.len(), |at| at + 1);
            let notes: Vec<_> = diagnostic.spans[..own]
                .iter()
                .filter_map(|span| {
                    Some(format!(
                        "{}: {}",
                        source.get(span.start..span.end)?,
                        span.label.as_ref()?
                    ))
                })
                .collect();
            format!(
                "{} {} [{}]",
                diagnostic.code,
                diagnostic.message,
                notes.join("; ")
            )
        })
        .collect()
}

fn check_all(cases: &[(&str, &str, &[&str])]) {
    check_with(errors, cases);
}

/// Like `check_all` for programs that bring their own imports.
fn check_programs(cases: &[(&str, &str, &[&str])]) {
    check_with(program_errors, cases);
}

fn check_with(errors: fn(&str) -> Vec<String>, cases: &[(&str, &str, &[&str])]) {
    let found: Vec<Vec<String>> = thread::scope(|scope| {
        let runs: Vec<_> = cases
            .iter()
            .map(|(_, source, _)| scope.spawn(support::corpus::in_new_thread(|| errors(source))))
            .collect();
        runs.into_iter()
            .map(|run| run.join().expect("check a program"))
            .collect()
    });
    let mut wrong = Vec::new();
    for ((name, _, expected), found) in cases.iter().zip(found) {
        let matches = found.len() == expected.len()
            && expected
                .iter()
                .all(|text| found.iter().any(|error| error.starts_with(text)));
        if !matches {
            wrong.push(format!("{name}: expected {expected:#?}, found {found:#?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

#[test]
fn a_handle_moves_once_on_every_path() {
    check_all(&[
        (
            "in a struct with the name of a primitive type",
            "struct Float32 { m: Map[String, Int] }\nfn main() -> Int { let a = Float32 { m: open() }; let b = a; size_of(a.m) + size_of(b.m) }",
            &[
                "E1100 'Float32' is a type of the language, so a program cannot declare it []",
                "E1277 use of moved value 'a.m' [a: value moved here]",
            ],
        ),
        (
            "let",
            "fn main() -> Int { let a = open(); let b = a; size_of(a) + size_of(b) }",
            &["E1277 use of moved value 'a' [a: value moved here]"],
        ),
        (
            "assignment",
            "fn main() -> Int { let a = open(); let mut b = open(); b = a; size_of(a) + size_of(b) }",
            &["E1277 use of moved value 'a' [a: value moved here]"],
        ),
        (
            "assignment gives the binding a new value",
            "fn main() -> Int { let mut a = open(); let b = a; a = open(); size_of(a) + size_of(b) }",
            &[],
        ),
        (
            "closing call",
            "fn main() -> Int { let a = open(); map.close_map(a); size_of(a) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'close_map']"],
        ),
        (
            "call that closes in its body",
            "fn main() -> Int { let a = open(); finish(a) + size_of(a) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'finish']"],
        ),
        (
            "call that only uses",
            "fn main() -> Int { let a = open(); size_of(a) + map.size(a) + size_of(a) }",
            &[],
        ),
        (
            "two arguments of one call",
            "fn both(a: Map[String, Int], b: Map[String, Int]) -> Int { map.close_map(a); map.size(b) }\nfn main() -> Int { let a = open(); both(a, a) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'both']"],
        ),
        (
            "earlier argument is used after a later one moved it",
            "fn both(a: Map[String, Int], b: Map[String, Int]) -> Int { map.close_map(b); map.size(a) }\nfn main() -> Int { let a = open(); both(a, a) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'both']"],
        ),
        (
            "result that is the argument",
            "fn main() -> Int { let a = open(); let b = map.insert(a, \"k\", 1); size_of(a) + size_of(b) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'insert']"],
        ),
        (
            "result that is the argument, not kept",
            "fn main() -> Int { let a = open(); map.insert(a, \"k\", 1); size_of(a) }",
            &[],
        ),
        (
            "return",
            "fn pass(m: Map[String, Int]) -> Map[String, Int] { m }\nfn main() -> Int { let a = open(); let b = pass(a); size_of(a) + size_of(b) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'pass']"],
        ),
        (
            "struct field",
            "fn main() -> Int { let a = open(); let h = Holder { m: a, n: 1 }; size_of(a) + h.n }",
            &["E1277 use of moved value 'a' [a: value moved here]"],
        ),
        (
            "enum payload",
            "fn main() -> Int { let a = open(); let o = Some(a); let n = size_of(a); match o { Some(m) => size_of(m) + n, None => n } }",
            &["E1277 use of moved value 'a' [a: value moved here]"],
        ),
        (
            "tuple",
            "fn main() -> Int { let a = open(); let t = (a, 1); size_of(a) + t.1 }",
            &["E1277 use of moved value 'a' [a: value moved here]"],
        ),
        (
            "container",
            "fn main() -> Int { let a = open(); let mut v: Vec[Map[String, Int]] = vec.new_vec(); v = vec.push(v, a); size_of(a) + vec.vec_len(v) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'push']"],
        ),
        (
            "list literal",
            "fn main() -> Int { let a = open(); let v = [a]; size_of(a) + vec.vec_len(v) }",
            &["E1277 use of moved value 'a'"],
        ),
        (
            "closure capture",
            "fn main() -> Int { let a = open(); let f = || -> Int { size_of(a) }; f() + size_of(a) }",
            &["E1277 use of moved value 'a' [|| -> Int { size_of(a) }: value moved here, into the closure]"],
        ),
        (
            "function value",
            "fn main() -> Int { let a = open(); let f: Fn(Map[String, Int]) -> Int = size_of; f(a) + size_of(a) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'f']"],
        ),
        (
            "async call",
            "async fn later(m: Map[String, Int]) -> Int { map.size(m) }\nasync fn main() -> Int { let a = open(); let n = await later(a); n + size_of(a) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'later']"],
        ),
        (
            "future awaited twice",
            "async fn one() -> Int { 1 }\nasync fn main() -> Int { let f = one(); let n = await f; n + (await f) }",
            &["E1277 use of moved value 'f' [f: value moved here, into 'await']"],
        ),
        (
            "for loop only reads the map",
            "fn main() -> Int { let a = open(); let mut n = 0; for e in a { n += e.value; }; n + size_of(a) }",
            &[],
        ),
        (
            "for loop uses the vector of maps up",
            "fn main() -> Int { let a = [open()]; let mut n = 0; for m in a { n += size_of(m); }; n + a.len() }",
            &["E1277 use of moved value 'a' [a: value moved here, into the `for` loop]"],
        ),
    ]);
}

#[test]
fn moves_follow_control_flow() {
    check_all(&[
        (
            "one branch",
            "fn main() -> Int { let a = open(); let n = if flag() { finish(a) } else { 0 }; n + size_of(a) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'finish']"],
        ),
        (
            "both branches",
            "fn main() -> Int { let a = open(); if flag() { finish(a) } else { finish(a) } }",
            &[],
        ),
        (
            "right side of a logical operator",
            "fn main() -> Int { let a = open(); let done = flag() && finish(a) == 1; size_of(a) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'finish']"],
        ),
        (
            "right side of each operator",
            "fn main() -> Int { let a = open(); let b = open(); let done = flag() && finish(a) == 1 || finish(b) == 1; 0 }",
            &[],
        ),
        (
            "a new value on the right side only",
            "fn main() -> Int { let mut a = open(); finish(a); flag() && { a = open(); true }; size_of(a) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'finish']"],
        ),
        (
            "branch that returns",
            "fn main() -> Int { let a = open(); if flag() { return finish(a); }; size_of(a) }",
            &[],
        ),
        (
            "branch value",
            "fn main() -> Int { let a = open(); let b = open(); let c = if flag() { a } else { b }; size_of(a) + size_of(c) }",
            &["E1277 use of moved value 'a' [a: value moved here]"],
        ),
        (
            "branch value that nothing keeps",
            "fn main() -> Int { let a = open(); if flag() { a } else { a }; size_of(a) }",
            &[],
        ),
        (
            "argument replaced by a later one",
            "fn both(m: Map[String, Int], n: Int) -> Int { map.size(m) + n }\nfn main() -> Int { let mut a = open(); both(a, { a = open(); 1 }) + both({ a = open(); a }, 1) }",
            &["E1277 use of moved value 'a': a later argument of the call replaces it [a = open();: 'a' gives up the value here]"],
        ),
        (
            "shared argument replaced by a later one",
            "fn both[T](x: T, n: Int) -> Int { n }\nfn twice[T](x: T, y: T) -> Int { let mut a = x; both(a, { a = y; 1 }) }\nfn main() -> Int { let mut s = \"a\"; both(s, { s = \"b\"; 1 }) + twice(s, \"c\") }",
            &[],
        ),
        (
            "match arm",
            "fn main() -> Int { let a = open(); let n = match Some(1) { Some(_) => finish(a), None => 0 }; n + size_of(a) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'finish']"],
        ),
        (
            "pattern binding moves what it names",
            "fn main() -> Int { let o = Some(open()); let n = match o { Some(m) => finish(m), None => 0 }; match o { Some(m) => size_of(m) + n, None => n } }",
            &["E1277 use of moved value 'o' [m: value moved here, into 'finish']"],
        ),
        (
            "tuple pattern",
            "fn main() -> Int { let t = (open(), 1); let n = match t { (m, k) => finish(m) + k }; match t { (m, k) => size_of(m) + n + k } }",
            &["E1277 use of moved value 't': 't.0' was moved out of it [m: value moved here, into 'finish']"],
        ),
        (
            "payload with two fields",
            "enum Slot { Two(Int, Map[String, Int]), Empty }\nfn main() -> Int { let s = Two(1, open()); let n = match s { Two(k, m) => finish(m) + k, Empty => 0 }; match s { Two(k, m) => size_of(m) + n + k, Empty => n } }",
            &["E1277 use of moved value 's': 's.1' was moved out of it [m: value moved here, into 'finish']"],
        ),
        (
            "struct pattern",
            "fn main() -> Int { let h = Holder { m: open(), n: 1 }; let k = match h { Holder { m, n } => finish(m) + n }; k + size_of(h.m) }",
            &["E1277 use of moved value 'h.m' [m: value moved here, into 'finish']"],
        ),
        (
            "destructuring `let`",
            "fn main() -> Int { let t = (open(), open()); let (a, b) = t; finish(a) + size_of(b) + size_of(t.1) }",
            &["E1277 use of moved value 't.1'"],
        ),
        (
            "pattern binding that only looks",
            "fn main() -> Int { let o = Some(open()); let n = match o { Some(m) => size_of(m), None => 0 }; match o { Some(m) => size_of(m) + n, None => n } }",
            &[],
        ),
        (
            "question mark",
            "fn take(r: Result[Map[String, Int], Int]) -> Result[Int, Int] { let m = r?; let n = size_of(m); let k = r?; Ok(n + size_of(k)) }\nfn main() -> Int { match take(Ok(open())) { Ok(n) => n, Err(_) => 0 } }",
            &["E1277 use of moved value 'r'"],
        ),
        (
            "loop",
            "fn main() -> Int { let a = open(); let mut n = 0; while n < 3 { n += finish(a); }; n }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'finish', in the previous iteration of the loop]"],
        ),
        (
            "loop that leaves after the move",
            "fn main() -> Int { let a = open(); let mut n = 0; loop { n += 1; if n > 3 { finish(a); break; }; }; n }",
            &[],
        ),
        (
            "use after a loop that can break with the move",
            "fn main() -> Int { let a = open(); let mut n = 0; loop { n += 1; if n > 3 { finish(a); break; }; if n > 9 { break; }; }; n + size_of(a) }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'finish']"],
        ),
        (
            "continue carries the move to the next round",
            "fn main() -> Int { let a = open(); let mut n = 0; while n < 3 { n += 1; if n == 2 { finish(a); continue; }; n += size_of(a); }; n }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'finish', in the previous iteration of the loop]"; 2],
        ),
        (
            "labeled break",
            "fn main() -> Int { let a = open(); let mut n = 0; 'outer: while n < 3 { n += 1; while true { finish(a); break 'outer; }; }; n }",
            &[],
        ),
        (
            "loop that refills the binding",
            "fn main() -> Int { let mut a = open(); let mut n = 0; while n < 3 { n += finish(a); a = open(); }; n + size_of(a) }",
            &[],
        ),
        (
            "short circuit",
            "fn main() -> Int { let a = open(); let b = flag() && finish(a) == 1; if b { size_of(a) } else { 0 } }",
            &["E1277 use of moved value 'a' [a: value moved here, into 'finish']"],
        ),
    ]);
}

#[test]
fn parts_move_on_their_own() {
    check_all(&[
        (
            "moved field, other field",
            "fn main() -> Int { let t = Two { a: open(), b: open() }; let a = t.a; size_of(a) + size_of(t.b) }",
            &[],
        ),
        (
            "moved field, whole value",
            "fn main() -> Int { let t = Two { a: open(), b: open() }; let a = t.a; let u = t; size_of(a) + size_of(u.b) }",
            &["E1277 use of moved value 't': 't.a' was moved out of it [t.a: value moved here]"],
        ),
        (
            "moved field, refilled",
            "fn main() -> Int { let mut t = Two { a: open(), b: open() }; let a = t.a; t.a = open(); let u = t; size_of(a) + size_of(u.a) }",
            &[],
        ),
        (
            "moved whole, then a field",
            "fn main() -> Int { let h = Holder { m: open(), n: 1 }; let g = h; h.n + g.n }",
            &["E1277 use of moved value 'h.n' [h: value moved here]"],
        ),
        (
            "call that does not read the moved field",
            "fn count(h: Holder) -> Int { h.n }\nfn main() -> Int { let h = Holder { m: open(), n: 1 }; let m = h.m; count(h) + size_of(m) }",
            &[],
        ),
        (
            "call that reads the moved field",
            "fn main() -> Int { let h = Holder { m: open(), n: 1 }; let m = h.m; close_holder(h) + size_of(m) }",
            &["E1277 use of moved value 'h': 'h.m' was moved out of it [h.m: value moved here]"],
        ),
        (
            "part of a recursive type",
            "struct Node { next: Option[Node], m: Map[String, Int] }\nfn last(n: Node) -> Node { match n.next { Some(k) => last(k), None => n } }\nfn main() -> Int { let n = Node { next: None, m: open() }; size_of(last(n).m) }",
            &["E1294 recursive type 'Node' has no finite size: it contains itself via Node.next: Option[Node]"],
        ),
        (
            "field out of a type with drop",
            "struct Guard { m: Map[String, Int] }\nimpl Drop[Guard] { fn drop(self: Guard) -> () { () } }\nfn main() -> Int { let g = Guard { m: open() }; let m = g.m; size_of(m) }",
            &["E1327 cannot move 'g.m' out of 'g': type 'Guard' has a `drop` method, which needs the whole value"],
        ),
        (
            "field inside drop",
            "struct Guard { m: Map[String, Int] }\nimpl Drop[Guard] { fn drop(self: Guard) -> () { map.close_map(self.m); } }\nfn main() -> Int { let g = Guard { m: open() }; size_of(g.m) }",
            &[],
        ),
        (
            "field out of `&mut self`",
            "impl Holder { fn steal(&mut self) -> Map[String, Int] { self.m } fn swap(&mut self) -> Map[String, Int] { let old = self.m; self.m = open(); old } }\nfn main() -> Int { let mut h = Holder { m: open(), n: 1 }; size_of(h.swap()) + size_of(h.steal()) }",
            &["E1327 cannot move 'self.m' out of `&mut self`: the caller keeps the value"],
        ),
        (
            "element of a vector",
            "fn main() -> Int { let v = [open()]; match vec.get(v, 0) { Some(m) => finish(m), None => 0 } }",
            &["E1327 cannot move 'm': it belongs to 'v', which keeps it"],
        ),
        (
            "element of a vector, only used",
            "fn main() -> Int { let v = [open()]; match vec.get(v, 0) { Some(m) => size_of(m), None => 0 } }",
            &[],
        ),
        (
            "element used after the vector moved",
            "fn main() -> Int { let v = [open()]; let first = vec.get(v, 0); let w = v; let n = vec.vec_len(w); match first { Some(m) => size_of(m) + n, None => n } }",
            &["E1277 use of moved value 'first': its owner 'v' no longer holds it"],
        ),
        (
            "capture moved out of a closure",
            "fn main() -> Int { let a = open(); let f = || -> Int { finish(a) }; f() + f() }",
            &["E1327 cannot move 'a': it belongs to the closure, which keeps it"],
        ),
        (
            "result that is a captured value",
            "fn main() -> Int { let a = open(); let f = || -> Int { let b = map.insert(a, \"k\", 1); size_of(b) }; f() + f() }",
            &[],
        ),
        (
            "result that is an element, updated in place",
            "fn main() -> Int { let v = [open()]; match vec.get(v, 0) { Some(m) => { let n = map.insert(m, \"k\", 1); size_of(n) + size_of(m) }, None => 0 } }",
            &[],
        ),
        (
            "result that is an element, kept",
            "fn main() -> Int { let v = [open()]; let w = match vec.get(v, 0) { Some(m) => map.insert(m, \"k\", 1), None => open() }; let u = v; size_of(w) + vec.vec_len(u) }",
            &["E1277 use of moved value 'w': its owner 'v' no longer holds it"],
        ),
        (
            "value inside an Arc",
            "struct Job { n: Int }\nimpl Drop[Job] { fn drop(self: Job) -> () { () } }\nfn end(l: Arc[Job]) -> Bool effects { concurrency } { match arc_get(l) { Ok(own) => { let all = [own]; vec.vec_len(all) == 1 }, Err(_) => false } }\nfn main() -> Int { 0 }",
            &["E1327 cannot move 'own': it belongs to the shared value, which keeps it"],
        ),
        (
            "value with one owner in a map inside an Arc",
            "struct Job { n: Int }\nimpl Drop[Job] { fn drop(self: Job) -> () { () } }\nfn end(l: Arc[Map[Int, Job]]) -> () effects { concurrency } { match arc_get(l) { Ok(all) => map.close_map(all), Err(_) => () } }\nfn main() -> Int { 0 }",
            &["E1327 cannot move 'all': it belongs to the shared value, which keeps it"],
        ),
        (
            "map inside an Arc, which gives each reader one of its own",
            "fn main() -> Int effects { concurrency } capabilities { concurrency } { let shared = arc_new(open()); match arc_get(shared) { Ok(m) => finish(m), Err(_) => 0 } }",
            &[],
        ),
        (
            "borrowed value",
            "fn main() -> Int { let a = open(); let r = &a; let b = a; size_of(b) + size_of(*r) }",
            &["E1278 cannot move 'a' while it is borrowed as 'a' [&a: active borrow starts here; *r: the reference is used here]"],
        ),
    ]);
}

/// A variable or a field cannot get a value that its old value keeps: the old value ends,
/// and the new one would end with it. A variable that is only a name can go on to the next
/// part, because nothing ends then. A vector counts its owners, so it can stay.
#[test]
fn a_variable_cannot_get_a_part_that_its_old_value_keeps() {
    let types = r#"
struct Tree { own: Map[String, Int], parts: Vec[Tree] }
struct End { id: Int, parts: Vec[End] }
impl Drop[End] { fn drop(self: End) -> () { } }
fn tree(parts: Vec[Tree]) -> Tree { Tree { own: open(), parts: parts } }
"#;
    let kept = "E1327 cannot move this value: it belongs to 'r.parts', which keeps it";
    let of_y = "E1327 cannot move this value: it belongs to 'y.parts', which keeps it";
    let of_field = "E1327 cannot move this value: it belongs to 'r.0.parts', which keeps it";
    let refused = [
        ("fn f(q: Tree) -> () { let mut r = tree([q]); r = r.parts[0]; }", kept),
        ("fn f(q: Tree) -> () { let mut r = tree([q]); let a = r.parts[0]; r = a; }", kept),
        ("fn f(q: Tree) -> () { let mut r = tree([q]); r = if flag() { r.parts[0] } else { tree([]) }; }", kept),
        ("fn f(q: Tree) -> () { let mut r = tree([q]); r = match vec.get(r.parts, 0) { Some(x) => x, None => tree([]) }; }", kept),
        ("fn f(q: Tree) -> () { let mut r = tree([q]); r = Tree { own: r.parts[0].own, parts: [] }; }", kept),
        ("fn f(q: Tree) -> () { let mut r = (tree([q]), 1); r = (r.0.parts[0], 2); }", of_field),
        ("fn f(q: Tree) -> () { let mut r = (tree([q]), 1); r.0 = r.0.parts[0]; }", of_field),
        ("fn f(q: End) -> () { let mut r = End { id: 1, parts: [q] }; r = r.parts[0]; }", kept),
        ("impl Tree { fn down(&mut self) -> () { self = self.parts[0]; } }", "E1327 cannot move this value: it belongs to 'self.parts', which keeps it"),
        // The function owns the value on one path, or takes the parameter over.
        ("fn f(x: Tree) -> () { let mut y = if flag() { x } else { tree([tree([])]) }; y = y.parts[0]; }", of_y),
        ("fn f(x: Tree) -> () { let mut y = x; if flag() { y = tree([tree([])]); }; y = y.parts[0]; }", of_y),
        ("fn f(x: Tree) -> () { let mut y = x; y.own = open(); y = y.parts[0]; }", of_y),
    ];
    let accepted = [
        "fn f(x: Tree) -> Int { let mut y = x; while y.parts.len > 0 { y = y.parts[0]; }; map.size(y.own) }",
        "fn f(x: Tree) -> Int { let mut y = if flag() { x } else { return 0; }; y = y.parts[0]; map.size(y.own) }",
        "fn f(q: Tree) -> Int { let r = tree([q]); let mut y = r.parts[0]; while y.parts.len > 0 { y = y.parts[0]; }; map.size(y.own) }",
        "fn f(q: Tree) -> Int { let r = tree([q]); let mut y = tree([]); y = r.parts[0]; map.size(y.own) }",
        "fn f(q: Tree) -> Int { let mut r = tree([q]); r.parts = r.parts[0].parts; r.parts.len }",
        "fn f(q: Tree) -> Int { let mut r = tree([q]); r.own = r.parts[0].own; map.size(r.own) }",
        "fn f(q: Tree) -> Int { let mut r = tree([q]); r = match vec.take_at(r.parts, 0) { (Some(x), _) => x, (None, _) => tree([]) }; map.size(r.own) }",
        "fn f(q: Tree) -> Int { let mut r = tree([]); for i in 0..3 { r = tree([r]); }; map.size(r.own) }",
        "fn f() -> Int { let mut r = (open(), open()); r = (r.1, r.0); map.size(r.0) }",
    ];
    for (source, error) in refused {
        let found = errors(&format!("{types}{source}"));
        assert_eq!(found.len(), 1, "{source}: {found:#?}");
        assert!(found[0].starts_with(error), "{source}: {found:#?}");
    }
    for source in accepted {
        assert_eq!(errors(&format!("{types}{source}")), [""; 0], "{source}");
    }
}

/// `p` is a name for a vector of `v` on one path, and owns a new vector on the other one. An
/// element of the new vector ends with `p`.
#[test]
fn an_element_of_a_vector_with_an_owner_on_one_path_ends_with_it() {
    const KEPT: &str =
        "E1327 cannot move this value: on one path only 'p' has it, and 'p' keeps it";
    check_all(&[
        (
            "the element outlives the vector",
            "fn f(c: Bool) -> Int { let v = [[open()]]; let o = { let p = if c { v[0] } else { [open()] }; p[0] }; map.size(o) }",
            &[&format!("{KEPT} [[open()]: on this path, 'p' owns the value]")],
        ),
        (
            "the place of the new vector",
            "fn f(c: Bool) -> Int { let v = [[open()]]; let o = { let mut p = v[0]; if c { p = [open()]; }; p[0] }; map.size(o) }",
            &[KEPT],
        ),
        (
            "a `match`",
            "fn f(c: Option[Int]) -> Int { let v = [[open()]]; let o = { let p = match c { Some(at) => v[at], None => [open()] }; p[0] }; map.size(o) }",
            &[KEPT],
        ),
        (
            "through a function",
            "fn head(v: Vec[Map[String, Int]]) -> Map[String, Int] { v[0] } fn f(c: Bool) -> Int { let v = [[open()]]; let o = { let p = if c { v[0] } else { [open()] }; head(p) }; map.size(o) }",
            &[KEPT],
        ),
        (
            "the result of the function",
            "fn f(v: Vec[Vec[Map[String, Int]]], c: Bool) -> Map[String, Int] { let p = if c { v[0] } else { [open()] }; p[0] }",
            &[KEPT],
        ),
        (
            "a type with `drop`",
            "struct Lease { id: Int } impl Drop[Lease] { fn drop(self) -> () { () } } fn f(c: Bool) -> Int { let v = [[Lease { id: 1 }]]; let o = { let p = if c { v[0] } else { [Lease { id: 2 }] }; p[0] }; o.id }",
            &[KEPT],
        ),
        (
            "the vector gets a new value",
            "fn f(c: Bool) -> Int { let v = [[open()]]; let mut p = if c { v[0] } else { [open()] }; let o = p[0]; p = [open()]; map.size(o) }",
            &["E1277 "],
        ),
        (
            "the element is used while the vector is there",
            "fn f(c: Bool) -> Int { let v = [[open()]]; let p = if c { v[0] } else { [open()] }; let o = p[0]; map.size(o) }",
            &[],
        ),
        (
            "a variable with the new vector moves into `p`",
            "fn f(c: Bool) -> Int { let v = [[open()]]; let new = [open()]; let o = { let p = if c { v[0] } else { new }; p[0] }; map.size(o) }",
            &[KEPT],
        ),
        (
            "the variable is in an outer scope",
            "fn f(c: Bool) -> Int { let v = [[open()]]; let p = if c { v[0] } else { [open()] }; let o = { let n = 0; p[n] }; map.size(o) }",
            &[],
        ),
        (
            "the function returns the vector",
            "fn pick(v: Vec[Vec[Map[String, Int]]], c: Bool) -> Vec[Map[String, Int]] { let p = if c { v[0] } else { [open()] }; p } fn f(c: Bool) -> Int { let v = [[open()]]; let p = pick(v, c); map.size(p[0]) }",
            &[],
        ),
        (
            "both paths name a kept vector",
            "fn f(c: Bool) -> Int { let v = [[open()], [open()]]; let o = { let p = if c { v[0] } else { v[1] }; p[0] }; map.size(o) }",
            &[],
        ),
        (
            "the vector has another vector again",
            "fn f(c: Bool) -> Int { let v = [[open()]]; let o = { let mut p = if c { v[0] } else { [open()] }; p = v[0]; p[0] }; map.size(o) }",
            &[],
        ),
        (
            "data has no such rule",
            r#"struct Row { name: String, cells: Vec[Int] }
fn text(c: Bool) -> Int { let v = [["a"]]; let o = { let p = if c { v[0] } else { ["b"] }; p[0] }; o.len() }
fn list(c: Bool) -> Int { let v = [[[1]]]; let o = { let p = if c { v[0] } else { [[2, 3]] }; p[0] }; o.len }
fn row(c: Bool) -> Int { let v = [[Row { name: "a", cells: [1] }]]; let o = { let p = if c { v[0] } else { [Row { name: "b", cells: [1, 2] }] }; p[0] }; o.cells.len }"#,
            &[],
        ),
    ]);
}

/// `r` refers to `x`, and `x` is a name for an element of `v`. When `v` lets the element go,
/// `x` cannot be used any more, and neither can `r`.
#[test]
fn a_reference_to_a_name_ends_with_the_owner_of_the_value() {
    const GONE: &str = "E1277 use of moved value 'x': its owner 'v' no longer holds it";
    check_all(&[
        (
            "an element gets a new value",
            "fn f() -> Int { let mut v = [open(), open()]; let x = v[0]; let r = &x; v[0] = open(); map.size(*r) }",
            &[GONE],
        ),
        (
            "the vector gets a new value",
            "fn f() -> Int { let mut v = [open()]; let x = v[0]; let r = &x; v = [open()]; map.size(*r) }",
            &[GONE],
        ),
        (
            "a function gets a second owner of the vector",
            "fn all(v: Vec[Map[String, Int]]) -> Int { let mut w = v; w = []; w.len } fn f() -> Int { let v = [open()]; let x = v[0]; let r = &x; let n = all(v); map.size(*r) + n }",
            &[],
        ),
        (
            "on one path",
            "fn f(c: Bool) -> Int { let mut v = [open()]; let x = v[0]; let r = &x; if c { v[0] = open(); }; map.size(*r) }",
            &[GONE],
        ),
        (
            "the reference goes into a call",
            "fn size(r: Ref[Map[String, Int]]) -> Int { map.size(*r) } fn f() -> Int { let mut v = [open()]; let x = v[0]; let r = &x; v[0] = open(); size(r) }",
            &[GONE],
        ),
        (
            "a second reference",
            "fn f() -> Int { let mut v = [open()]; let x = v[0]; let r = &x; let q = r; v[0] = open(); map.size(*q) }",
            &[GONE],
        ),
        (
            "a closure with the reference",
            "fn f() -> Int { let mut v = [open()]; let x = v[0]; let r = &x; let g = || -> Int { map.size(*r) }; v[0] = open(); g() }",
            &["E1277 "],
        ),
        (
            "in the next turn of a loop",
            "fn f() -> Int { let mut v = [open()]; let x = v[0]; let r = &x; let mut n = 0; while n < 2 { n += 1 + map.size(*r); v[0] = open(); }; n }",
            &["E1277 "],
        ),
        (
            "the last use is before the change",
            "fn f() -> Int { let mut v = [open()]; let x = v[0]; let r = &x; let n = map.size(*r); v[0] = open(); n }",
            &[],
        ),
        (
            "a reference to another name",
            "fn f() -> Int { let mut v = [open()]; let w = [open()]; let x = v[0]; let y = w[0]; let r = &y; v[0] = open(); map.size(*r) }",
            &[],
        ),
        (
            "the name gets a new value first",
            "fn f() -> Int { let mut v = [open()]; let mut x = v[0]; v[0] = open(); x = open(); let r = &x; map.size(*r) }",
            &[],
        ),
        (
            "data has its own storage",
            r#"fn f() -> Int { let mut v = ["a", "b"]; let x = v[0]; let r = &x; v[0] = "ccc"; (*r).len() }"#,
            &[],
        ),
    ]);
}

#[test]
fn generic_functions_state_what_they_copy() {
    check_all(&[
        (
            "copies its parameter",
            "fn twice[T](x: T) -> Vec[T] { [x, x] }\nfn main() -> Int { vec.vec_len(twice(1)) + vec.vec_len(twice(open())) }",
            &["E1328 'twice' copies values of its type parameter 'T', but a value of type 'Map[String, Int]' has a single owner [x: a value of type 'T' is copied here]"],
        ),
        (
            "through another generic function",
            "fn twice[T](x: T) -> Vec[T] { [x, x] }\nfn four[T](x: T) -> Vec[T] { twice(x) }\nfn main() -> Int { vec.vec_len(four(\"a\")) + vec.vec_len(four(open())) }",
            &["E1328 'four' copies values of its type parameter 'T'"],
        ),
        (
            "moves its parameter",
            "fn wrap[T](x: T) -> Option[T] { Some(x) }\nfn main() -> Int { let a = open(); match wrap(a) { Some(m) => size_of(m), None => 0 } }",
            &[],
        ),
    ]);
}

#[test]
fn a_value_with_a_drop_method_has_one_owner() {
    const LEASE: &str = "struct Lease { id: Int }\nimpl Drop[Lease] { fn drop(self: Lease) -> () { () } }\nstruct Desk { leases: Vec[Lease], n: Int }\nstruct Named[T] { value: T }\nimpl Drop[Named[Int]] { fn drop(self: Named[Int]) -> () { () } }\nfn lease() -> Lease { Lease { id: 1 } }\nfn keep(l: Lease) -> Vec[Lease] { [l] }\nfn check(l: Lease) -> Result[Lease, String] { if l.id > 0 { Ok(l) } else { Err(\"no\") } }\nfn hold(l: Lease) -> Desk { Desk { leases: [l], n: 1 } }\n";
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "used after a move",
            "fn main() -> Int { let a = lease(); let b = a; a.id + b.id }",
            &["E1277 use of moved value 'a.id' [a.id: 'Lease' has a `drop` method, so a value of it has one owner; a: value moved here]"],
        ),
        (
            "in a part of the value",
            "fn main() -> Int { let a = hold(lease()); let b = a; a.n + b.n }",
            &["E1277 use of moved value 'a.n' [a.n: 'Desk' has one owner: its part 'leases' has elements of type 'Lease', which has a `drop` method; a: value moved here]"],
        ),
        (
            "moved while borrowed",
            "fn main() -> Int { let a = lease(); let r = &a; let b = a; b.id + r.id }",
            &["E1278 cannot move 'a' while it is borrowed as 'a' [a: 'Lease' has a `drop` method, so a value of it has one owner; &a: active borrow starts here; r.id: the reference is used here]"],
        ),
        (
            "kept from a vector",
            "fn main() -> Int { let v = [lease()]; match vec.get(v, 0) { Some(l) => vec.vec_len(keep(l)), None => 0 } }",
            &["E1327 cannot move 'l': it belongs to 'v', which keeps it [l: 'Lease' has a `drop` method, so a value of it has one owner]"],
        ),
        (
            "copied by a generic function",
            "fn twice[T](x: T) -> Vec[T] { [x, x] }\nfn main() -> Int { vec.vec_len(twice(lease())) }",
            &["E1328 'twice' copies values of its type parameter 'T', but a value of type 'Lease' has a single owner [twice(lease()): 'Lease' has a `drop` method, so a value of it has one owner; x: a value of type 'T' is copied here]"],
        ),
        (
            "only used, and moved once",
            "fn id(l: Lease) -> Int { l.id }\nfn main() -> Int { let a = lease(); let n = id(a) + id(a); let b = a; let v = keep(b); n + vec.vec_len(v) }",
            &[],
        ),
        (
            "moved into a result and out of it",
            "fn run() -> Result[Int, String] { let a = lease(); let b = check(a)?; Ok(b.id) }\nfn main() -> Int { let c = lease(); let d = match check(c) { Ok(l) => keep(l), Err(_) => [] }; match run() { Ok(n) => n + vec.vec_len(d), Err(_) => 0 } }",
            &[],
        ),
        (
            "an instance of a generic type with a drop method, and one without",
            "fn main() -> Int { let a = Named { value: true }; let b = a; let c = a; let n = Named { value: 1 }; let m = n; let k = n; if b.value && c.value { m.value + k.value } else { 0 } }",
            &["E1277 use of moved value 'n' [n: 'Named[Int]' has a `drop` method, so a value of it has one owner; n: value moved here]"],
        ),
    ];
    let sources: Vec<String> = cases
        .iter()
        .map(|(_, source, _)| format!("{LEASE}{source}"))
        .collect();
    let cases: Vec<_> = cases
        .iter()
        .zip(&sources)
        .map(|((name, _, expected), source)| (*name, source.as_str(), *expected))
        .collect();
    check_all(&cases);
}

/// A method with `&mut self` can be called while a part of the value is moved
/// out, when it does not read that part before it gives it a new value.
#[test]
fn a_method_that_changes_its_receiver_needs_the_parts_that_it_reads() {
    let methods = r#"
trait Look[T] { fn look(&mut self) -> Int; }
impl Look[Holder] { fn look(&mut self) -> Int { self.n } }
impl Holder {
    fn size(&mut self) -> Int { self.n = 0; map.size(self.m) }
    fn swap(&mut self) -> Int { let old = [self.m]; self.m = open(); old.len }
    fn deep(&mut self) -> Int { self.size() + 1 }
    fn maybe(&mut self) -> Int { if flag() { self.m = open(); }; map.size(self.m) }
    fn looped(&mut self) -> Int { while flag() { self.m = open(); }; map.size(self.m) }
    fn count(&mut self) -> Int { self.n = self.n + 1; self.n }
    fn reset(&mut self) -> Int { self.m = open(); map.size(self.m) + self.n }
    fn either(&mut self) -> Int { if flag() { self.m = open(); } else { self.m = open(); }; self.shown() }
    fn shown(self) -> Int { map.size(self.m) }
"#;
    let moved = |name: &str| {
        format!("E1277 use of moved value '{name}': '{name}.m' was moved out of it [{name}.m: ")
    };
    let calls = [
        ("size", false),
        ("swap", false),
        ("deep", false),
        ("maybe", false),
        ("looped", false),
        ("count", true),
        ("reset", true),
        ("either", true),
        ("look", true),
    ];
    for (method, is_valid) in calls {
        let programs = [
            (
                "self",
                format!("{methods}\n    fn go(&mut self) -> Int {{ let kept = [self.m]; let k = self.{method}(); self.m = open(); k + kept.len }}\n}}"),
            ),
            (
                "h",
                format!("{methods}\n}}\nfn go() -> Int {{ let mut h = Holder {{ m: open(), n: 1 }}; let kept = [h.m]; h.{method}() + kept.len }}"),
            ),
        ];
        for (name, source) in programs {
            let found = errors(&source);
            match is_valid {
                true => assert!(found.is_empty(), "{name}.{method}: {found:#?}"),
                false => assert!(
                    found.len() == 1 && found[0].starts_with(&moved(name)),
                    "{name}.{method}: {found:#?}"
                ),
            }
        }
    }
}

#[test]
fn a_guard_cannot_change_a_matched_value_with_one_owner() {
    const LEASE: &str = "struct Lease { name: String }\nimpl Drop[Lease] { fn drop(self: Lease) -> () { () } }\nstruct Room { lease: Lease, note: String, n: Int }\nimpl Room { fn rename(&mut self, s: String) -> Bool { self.note = s; true } }\nfn lease(n: Int) -> Lease { Lease { name: f\"l{n}\" } }\nfn room(n: Int) -> Room { Room { lease: lease(n), note: f\"n{n}\", n: n } }\n";
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "the whole value",
            "fn main() -> Int { let mut o = Some(lease(1)); match o { Some(x) if { o = Some(lease(2)); false } => 1, Some(y) => string.len(y.name), None => 0 } }",
            &["E1265 the guard changes 'o' while the `match` looks at it"],
        ),
        (
            "a part that is shared data",
            "fn main() -> Int { let mut r = room(1); match r { Room { note: a, .. } if { r.note = \"new\"; true } => string.len(a), _ => 0 } }",
            &["E1265 the guard changes 'r.note' while the `match` looks at 'r'"],
        ),
        (
            "through a method",
            "fn main() -> Int { let mut r = room(1); match r { x if r.rename(\"new\") => string.len(x.note), _ => 0 } }",
            &["E1265 the guard changes 'r' while the `match` looks at it"],
        ),
        (
            "through the name of an outer arm",
            "fn main() -> Int { let mut o = Some(lease(1)); match o { Some(x) => match x { y if { o = None(); true } => 1, _ => 2 }, None => 0 } }",
            &["E1265 the guard changes 'o' while the `match` looks at 'x'"],
        ),
        (
            "a part next to the matched one, a number, and another value",
            "fn main() -> Int { let mut r = room(1); let mut o = Some(lease(2)); let a = match r.lease { x if { r.note = \"new\"; r.n = 2; o = None(); true } => string.len(x.name), _ => 0 }; let b = match r { x if { r.n = 3; true } => string.len(x.note), _ => 0 }; a + b }",
            &[],
        ),
        (
            "in the arm, and a value that is shared",
            "fn main() -> Int { let mut r = room(1); let mut s = Some(\"a\"); let a = match r { Room { note: a, .. } if r.n == 1 => { r.note = \"new\"; string.len(a) }, _ => 0 }; match s { Some(x) if { s = None(); true } => string.len(x) + a, _ => 0 } }",
            &[],
        ),
    ];
    let sources: Vec<String> = cases
        .iter()
        .map(|(_, source, _)| format!("{LEASE}{source}"))
        .collect();
    let cases: Vec<_> = cases
        .iter()
        .zip(&sources)
        .map(|((name, _, expected), source)| (*name, source.as_str(), *expected))
        .collect();
    check_all(&cases);
}

/// A change of a part checks the invariants around it, which read what they
/// name.
#[test]
fn an_invariant_that_is_checked_again_reads_its_fields() {
    let program = |body: &str| {
        format!(
            "struct Part {{ n: Int }}\nimpl Part {{ fn put(&mut self, n: Int) -> () {{ self.n = n; }} }}\nstruct Whole {{ read: Map[String, Int], other: Map[String, Int], part: Part, l: Int }} invariant map.size(self.read) >= 0\nstruct Outer {{ whole: Whole }}\nfn whole() -> Whole {{ Whole {{ read: open(), other: open(), part: Part {{ n: 1 }}, l: 1 }} }}\nfn main() -> Int {{ let mut w = whole(); {body} }}"
        )
    };
    const GONE: &str = "E1277 use of moved value 'w': 'w.read' was moved out of it";
    check_all(&[
        (
            "assignment",
            &program("let m = w.read; w.l = 2; size_of(m)"),
            &[GONE],
        ),
        (
            "`&mut self` method",
            &program("let m = w.read; w.part.put(2); size_of(m)"),
            &[GONE],
        ),
        (
            "method in the form with the type",
            &program("let m = w.read; Part::put(w.part, 2); size_of(m)"),
            &[GONE],
        ),
        (
            "a struct in a struct",
            &program(
                "let mut o = Outer { whole: w }; let m = o.whole.read; o.whole.part.put(2); size_of(m)",
            ),
            &["E1277 use of moved value 'o.whole': 'o.whole.read' was moved out of it"],
        ),
        (
            "the field that it reads gets a new value first",
            &program("let m = w.read; w.read = open(); w.part.put(2); w.l = 2; size_of(m)"),
            &[],
        ),
        (
            "a field that it does not read",
            &program("let m = w.other; w.part.put(2); w.l = 2; size_of(m)"),
            &[],
        ),
    ]);
}

#[test]
fn a_name_in_a_match_is_lost_when_its_owner_changes() {
    const LOST: &str = "E1277 use of moved value 'm': its owner '";
    let owner = |place: &str| format!("{LOST}{place}' no longer holds it");
    let h = &owner("h");
    let slot = &owner("h.slot");
    let v = &owner("v");
    let slots = "struct Slots { slot: Option[Map[String, Int]], n: Int }\nimpl Slots { fn clear(&mut self) -> () { self.slot = None(); } }\nfn wipe(s: RefMut[Option[Map[String, Int]]]) -> () { *s = None(); }\nfn new_slots() -> Slots { Slots { slot: Some(open()), n: 1 } }\n";
    let matched = |change: &str| {
        format!("{slots}fn main() -> Int {{ let mut h = new_slots(); match h.slot {{ Some(m) => {{ {change} size_of(m) }}, None => 0 }} }}")
    };
    let in_vector = |change: &str| {
        format!("fn main() -> Int {{ let mut v = [open(), open()]; match vec.get(v, 0) {{ Some(m) => {{ {change} size_of(m) }}, None => 0 }} }}")
    };
    check_all(&[
        ("assignment", &matched("h.slot = None();"), &[slot]),
        ("`&mut self` method", &matched("h.clear();"), &[h]),
        ("`&mut` argument", &matched("wipe(&mut h.slot);"), &[slot]),
        (
            "argument that is a `RefMut`",
            &matched("let r = &mut h.slot; wipe(r);"),
            &[slot],
        ),
        (
            "closure with a `RefMut`",
            &matched("let r = &mut h.slot; let f = || -> () { *r = None(); }; f();"),
            &[slot],
        ),
        ("another field", &matched("h.n = 2;"), &[]),
        ("element", &in_vector("v[0] = open();"), &[v]),
        ("only reads", &in_vector("let n = vec.vec_len(v);"), &[]),
    ]);
}

#[test]
fn only_the_owner_runs_drop() {
    const LEASE: &str = "struct Lease { id: Int }\nimpl Drop[Lease] { fn drop(self: Lease) -> () { () } }\nstruct Desk { lease: Lease }\nfn lease() -> Lease { Lease { id: 1 } }\n";
    let called =
        "E1374 the `drop` method of 'Lease' cannot be called: the owner of the value runs it";
    let as_value = "E1374 the `drop` method of 'Lease' cannot be used as a function value: the owner of the value runs it";
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "a local, a field, an element and a temporary",
            "fn main() -> Int { let a = lease(); a.drop(); let d = Desk { lease: lease() }; d.lease.drop(); let v = [lease()]; v[0].drop(); lease().drop(); 0 }",
            &[called, called, called, called],
        ),
        (
            "a part of `self`, in a method and in `drop`",
            "impl Desk { fn end(self: Desk) -> () { self.lease.drop() } }\nimpl Drop[Desk] { fn drop(self: Desk) -> () { self.lease.drop() } }\nfn main() -> Int { 0 }",
            &[called, called],
        ),
        (
            "by path, and in a closure",
            "fn main() -> Int { let a = lease(); let f = || -> () { a.drop() }; f(); Lease::drop(lease()); 0 }",
            &[called, called],
        ),
        (
            "as a function value",
            "fn run(f: Fn(Lease) -> (), l: Lease) -> () { f(l) }\nfn main() -> Int { let f = Lease::drop; f(lease()); run(Lease::drop, lease()); 0 }",
            &[as_value, as_value],
        ),
        (
            "a type parameter with the bound",
            "trait Named[T] { fn name(self: T) -> Int; }\nfn end[T: Named + Drop](x: T) -> () { x.drop() }\nfn stop[T](x: T) -> () where T: Drop { x.drop() }\nfn main() -> Int { 0 }",
            &[
                "E1374 the `drop` method of 'T' cannot be called",
                "E1374 the `drop` method of 'T' cannot be called",
            ],
        ),
        (
            "ordinary methods with this name",
            "trait Bin[T] { fn drop(self: T, n: Int) -> Int; }\ntrait Slot { fn drop(self: Self) -> Int; }\nstruct Tap { n: Int }\nimpl Tap { fn drop(self: Tap) -> Int { self.n } }\nstruct Can { n: Int }\nimpl Bin[Can] { fn drop(self: Can, n: Int) -> Int { self.n + n } }\nstruct Cup { n: Int }\nimpl Slot[Cup] { fn drop(self: Cup) -> Int { self.n } }\nfn put[T: Bin](x: T) -> Int { x.drop(1) }\nfn take(x: dyn Slot) -> Int { x.drop() }\nfn main() -> Int { let t = Tap { n: 1 }; let f = Tap::drop; t.drop() + Tap::drop(t) + f(t) + put(Can { n: 2 }) + take(Cup { n: 3 }) }",
            &[],
        ),
    ];
    let sources: Vec<String> = cases
        .iter()
        .map(|(_, source, _)| format!("{LEASE}{source}"))
        .collect();
    let cases: Vec<_> = cases
        .iter()
        .zip(&sources)
        .map(|((name, _, expected), source)| (*name, source.as_str(), *expected))
        .collect();
    check_all(&cases);

    // A `dyn` value needs a trait without type parameters.
    let found = labels_of(&[(
        "src/main.aic",
        "module app.main;\ntrait Drop { fn drop(self: Self) -> (); }\nfn end(x: dyn Drop) -> () { x.drop() }\nfn main() -> Int { 0 }\n",
    )]);
    assert_eq!(found, vec![vec!["E1374".to_string()]]);
}

/// A type whose `drop` reads a part that programs change.
const LEASE: &str = "struct Lease { id: Int, uses: Int }
impl Drop[Lease] { fn drop(self: Lease) -> () { () } }
impl Lease { fn count(&mut self) -> () { self.uses += 1; } fn more(self: Lease) -> Lease { let mut mine = self; mine.uses += 1; mine } }
struct Desk { lease: Lease, note: Int }
struct Log { file: FileHandle, lines: Int }
fn lease() -> Lease { Lease { id: 1, uses: 0 } }
fn change(l: Lease) -> () { let mut mine = l; mine.uses += 1; }
fn next(l: Lease) -> Lease { let mut mine = l; mine.uses += 1; mine }
fn bump(l: RefMut[Lease]) -> () { l.uses += 1; }
";

fn check_leases(cases: &[(&str, &str, &[&str])]) {
    let sources: Vec<String> = cases
        .iter()
        .map(|(_, source, _)| format!("import std.fs;\n{PRELUDE}{LEASE}{source}"))
        .collect();
    let cases: Vec<_> = cases
        .iter()
        .zip(&sources)
        .map(|((name, _, expected), source)| (*name, source.as_str(), *expected))
        .collect();
    check_programs(&cases);
}

/// The caller would keep the value without the change, so it cannot use it any more.
#[test]
fn a_function_takes_a_parameter_over_that_it_changes() {
    let moved = "E1277 use of moved value 'l.uses'";
    check_leases(&[
        (
            "a changed value, and one that is only read",
            "fn read(l: Lease) -> Int { let mine = l; mine.uses }\nfn main() -> Int { let l = lease(); let n = read(l); change(l); n + l.uses }",
            &[moved],
        ),
        (
            "by a method, a reference and a part",
            "fn a(l: Lease) -> () { let mut mine = l; mine.count(); }\nfn b(l: Lease) -> () { let mut mine = l; bump(&mut mine); }\nfn c(d: Desk) -> () { let mut mine = d.lease; mine.uses = 3; }\nfn main() -> Int { let l = lease(); a(l); let k = lease(); b(k); let d = Desk { lease: lease(), note: 1 }; c(d); l.uses + k.uses + d.note }",
            &[moved, "E1277 use of moved value 'k.uses'", "E1277 use of moved value 'd.note'"],
        ),
        (
            "by another function",
            "fn outer(l: Lease) -> () { change(l); }\nfn main() -> Int { let l = lease(); outer(l); l.uses }",
            &[moved],
        ),
        (
            "through a type parameter",
            "trait Counted[T] { fn count(&mut self) -> (); }\nimpl Counted[Desk] { fn count(&mut self) -> () { self.note += 1; } }\nfn twice[T: Counted](x: T) -> () { let mut mine = x; mine.count(); }\nfn main() -> Int { let d = Desk { lease: lease(), note: 1 }; twice(d); d.note }",
            &["E1277 use of moved value 'd.note'"],
        ),
        (
            "a result that nobody keeps has the changed value",
            "fn main() -> Int { let l = lease(); next(l); l.uses }",
            &[moved],
        ),
        (
            "an element cannot go into such a call",
            "fn main() -> Int { let v = [lease()]; change(v[0]); next(v[0]).uses }",
            &[
                "E1327 cannot move this value: it belongs to 'v', which keeps it",
                "E1327 cannot move this value: it belongs to 'v', which keeps it",
            ],
        ),
        (
            "what the caller sees, or does not have to see",
            "fn note(d: Desk) -> Int { let mut n = d.note; n += 1; n }\nfn fresh(l: Lease) -> Int { let mut mine = l; mine = lease(); mine.uses += 1; mine.uses }\nfn wrap(l: Lease) -> Int { let mut d = Desk { lease: l, note: 0 }; d.note += 1; d.note }\nfn main() -> Int { let mut l = lease(); l.count(); bump(&mut l); l = next(l); let n = fresh(l) + l.uses; let d = Desk { lease: lease(), note: 1 }; n + note(d) + d.note }",
            &[],
        ),
        (
            "a handle has its changes in the runtime",
            "fn put(m: Map[String, Int]) -> Int { let mine = m; map.size(mine) }\nfn lines(f: FileHandle) -> Int effects { fs } capabilities { fs } { let mut log = Log { file: f, lines: 0 }; log.lines += 1; log.lines }\nfn main() -> Int { let m = open(); put(m) + map.size(m) }",
            &[],
        ),
        (
            "`drop` can change its own value",
            "struct Tap { n: Int }\nimpl Drop[Tap] { fn drop(self: Tap) -> () { let mut mine = self; mine.n += 1; } }\nfn main() -> Int { let t = Tap { n: 1 }; t.n }",
            &[],
        ),
    ]);
}

#[test]
fn a_name_for_a_value_that_something_keeps_cannot_change_it() {
    let of_vec = "E1327 cannot change 'k': its value belongs to 'v', which keeps it";
    check_leases(&[
        (
            "an element, in each way",
            "fn main() -> Int { let v = [lease()]; let mut k = v[0]; k.uses = 4; k.count(); bump(&mut k); 0 }",
            &[of_vec, of_vec, of_vec],
        ),
        (
            "an element of a parameter, and the result of `vec.get`",
            "fn a(v: Vec[Lease]) -> () { let mut k = v[0]; k.uses = 4; }\nfn main() -> Int { let v = [lease()]; a(v); match vec.get(v, 0) { Some(x) => { let mut k = x; k.uses += 1; }, None => () }; 0 }",
            &[of_vec, of_vec],
        ),
        (
            "a shared value",
            "fn a(shared: Arc[Lease]) -> () effects { concurrency } capabilities { concurrency } { match arc_get(shared) { Ok(l) => { let mut k = l; k.uses = 4; }, Err(_) => () } }\nfn main() -> Int { 0 }",
            &["E1327 cannot change 'k': its value belongs to the shared value, which keeps it"],
        ),
        (
            "in a closure, and behind a reference",
            "fn a(r: RefMut[Lease]) -> () { let mut k = *r; k.uses = 4; }\nfn main() -> Int { let v = [lease()]; let f = || -> () { let mut k = v[0]; k.uses = 3; }; f(); 0 }",
            &[
                "E1327 cannot change 'k': its value belongs to '*r', which keeps it",
                "E1327 cannot change 'k': its value belongs to the closure, which keeps it",
            ],
        ),
        (
            "in its place, or with a new value in the name",
            "fn main() -> Int { let mut v = [lease()]; v[0].uses = 4; v[0].count(); bump(&mut v[0]); let mut k = v[0]; k = lease(); k.uses = 2; k.uses + v[0].uses }",
            &[],
        ),
        (
            "a copy of data is a value of its own",
            "struct Point { x: Int }\nfn main() -> Int { let v = [Point { x: 1 }]; let mut k = v[0]; k.x = 4; k.x + v[0].x }",
            &[],
        ),
    ]);
}

/// The box of a `dyn` value keeps the value in it, and every call works with this value.
#[test]
fn a_method_cannot_change_the_value_in_a_dyn_value() {
    const ACT: &str = "trait Act { fn act(self: Self) -> Int; }\nimpl Act[Lease] { fn act(self: Lease) -> Int { let mut mine = self; mine.uses += 1; mine.uses } }\nimpl Act[Desk] { fn act(self: Desk) -> Int { self.note } }\nstruct Point { x: Int }\nimpl Act[Point] { fn act(self: Point) -> Int { let mut mine = self; mine.x += 1; mine.x } }\n";
    let boxed = "E1327 cannot put a 'Lease' into a 'dyn Act': 'act' changes the value, and the `dyn` value keeps the old one";
    let sources = [
        format!("{ACT}fn run(a: dyn Act) -> Int {{ a.act() }}\nfn make() -> dyn Act {{ lease() }}\nfn main() -> Int {{ let d: dyn Act = lease(); run(lease()) + d.act() + make().act() }}"),
        format!("{ACT}fn main() -> Int {{ let mut v: Vec[dyn Act] = []; v = vec.push(v, lease()); v[0].act() }}"),
        format!("{ACT}fn main() -> Int {{ let d: dyn Act = Desk {{ lease: lease(), note: 1 }}; let p: dyn Act = Point {{ x: 1 }}; lease().act() + d.act() + p.act() }}"),
        "trait Own { fn own(self: Self) -> Lease; }\nimpl Own[Lease] { fn own(self: Lease) -> Lease { self } }\nfn main() -> Int { let d: dyn Own = lease(); let mut k = d.own(); k.uses = 2; d.own().uses }".to_string(),
    ];
    check_leases(&[
        (
            "a variable, an argument and a result",
            &sources[0],
            &[boxed, boxed, boxed],
        ),
        ("a generic call", &sources[1], &[boxed]),
        (
            "with its own type, and values that do not change or are data",
            &sources[2],
            &[],
        ),
        (
            "the result of a method that returns `self`",
            &sources[3],
            &["E1327 cannot change 'k': its value belongs to the `dyn` value, which keeps it"],
        ),
    ]);
}

#[test]
fn the_help_for_a_changed_parameter_names_the_reference() {
    let cases = [
        (
            "change(l)",
            "write `l: RefMut[Lease]` in 'change', change 'l' itself, and pass `&mut l`",
        ),
        ("l.more()", "let 'more' take `&mut self`"),
    ];
    for (call, expected) in cases {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("main.aic");
        let source =
            format!("{PRELUDE}{LEASE}fn main() -> Int {{ let l = lease(); {call}; l.uses }}");
        fs::write(
            &path,
            source.replacen("import std.box;", "import std.box;\nimport std.fs;", 1),
        )
        .expect("write source");
        let front = run_on_compiler_stack("ownership", move || run_frontend(&path))
            .expect("compiler thread")
            .expect("frontend");
        let found = front.diagnostics.iter().find(|found| found.code == "E1277");
        let found = found.unwrap_or_else(|| panic!("no E1277 for {call}"));
        assert!(
            found.help.iter().any(|help| help.contains(expected)),
            "{:?} for {call}",
            found.help
        );
        assert!(
            found.spans.iter().any(|span| span
                .label
                .as_deref()
                .is_some_and(|label| label.contains("so it takes the value over"))),
            "{:?} for {call}",
            found.spans
        );
    }
}

#[test]
fn the_help_for_an_element_names_the_functions_that_take_it() {
    let cases = [
        ("let v = [open()]; let m = v[0]; finish(m)", true),
        (
            "let v = [open()]; match vec.get(v, 0) { Some(m) => finish(m), None => 0 }",
            true,
        ),
        (
            "let m = open(); let f = || -> Int { finish(m) }; f()",
            false,
        ),
    ];
    for (body, takes_element) in cases {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("main.aic");
        fs::write(&path, format!("{PRELUDE}fn main() -> Int {{ {body} }}")).expect("write source");
        let front = run_on_compiler_stack("ownership", || run_frontend(&path))
            .expect("compiler thread")
            .expect("frontend");
        let found = front.diagnostics.iter().find(|found| found.code == "E1327");
        let help = &found.unwrap_or_else(|| panic!("no E1327 for {body}")).help;
        assert_eq!(
            help.iter().any(|help| help.contains("`vec.take_at`")),
            takes_element,
            "{help:?} for {body}"
        );
        assert_eq!(
            help.iter()
                .any(|help| help.contains("`concurrent.try_spawn_with(m, |m| ..)`")),
            body.contains("||"),
            "{help:?} for {body}"
        );
    }
}

/// The help of `E1277` offers to change the called function only when that is a
/// way: not for a function of `std`, and not for one that returns the value.
#[test]
fn the_help_for_a_moved_value_names_the_called_function_only_when_it_can_change() {
    let cases = [
        ("finish(m)", true),
        ("map.close_map(m)", false),
        ("{ let n = same(m); map.size(n) }", false),
    ];
    for (call, can_change) in cases {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("main.aic");
        let source = format!(
            "{PRELUDE}fn same(m: Map[String, Int]) -> Map[String, Int] {{ m }}\nfn main() -> Int {{ let m = open(); {call}; map.size(m) }}"
        );
        fs::write(&path, source).expect("write source");
        let front = run_on_compiler_stack("ownership", || run_frontend(&path))
            .expect("compiler thread")
            .expect("frontend");
        let found = front.diagnostics.iter().find(|found| found.code == "E1277");
        let help = &found.unwrap_or_else(|| panic!("no E1277 for {call}")).help;
        assert_eq!(
            help.iter()
                .any(|help| help.contains("remove what keeps it there")),
            can_change,
            "{help:?} for {call}"
        );
    }
}

/// The help of `E1277` for a connection names the recipe for several users, also when the
/// connection is in a value of the program.
#[test]
fn the_help_for_a_moved_connection_names_the_recipe() {
    let recipe = "docs/agent-recipes/memory-ownership.md#share-one-connection";
    let cases = [
        (
            "s: TcpStream",
            "let a = s; let b = s;",
            Some("Mutex[TcpStream]"),
        ),
        (
            "c: Client",
            "let a = c; let b = c;",
            Some("Mutex[TcpStream]"),
        ),
        (
            "s: UdpSocket",
            "let a = keep(s); let b = keep(s);",
            Some("Mutex[UdpSocket]"),
        ),
        ("p: ProcHandle", "let a = p; let b = p;", None),
    ];
    for (param, body, lock) in cases {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("main.aic");
        let source = format!(
            "import std.net;\nimport std.proc;\nstruct Client {{ conn: TcpStream }}\nfn keep(s: UdpSocket) -> Option[UdpSocket] {{ Some(s) }}\nfn f({param}) -> Int {{ {body} 0 }}\nfn main() -> Int {{ 0 }}"
        );
        fs::write(&path, source).expect("write source");
        let front = run_on_compiler_stack("ownership", || run_frontend(&path))
            .expect("compiler thread")
            .expect("frontend");
        let found = front.diagnostics.iter().find(|found| found.code == "E1277");
        let help = &found.unwrap_or_else(|| panic!("no E1277 for {body}")).help;
        let names = |text: &str| help.iter().any(|help| help.contains(text));
        assert_eq!(names(recipe), lock.is_some(), "{help:?} for {param}");
        assert!(lock.is_none_or(names), "{help:?} for {param}");
    }
}

#[test]
fn drop_is_only_for_types_that_run_it() {
    // `drop` never ran for the first group. For the second it would change a
    // type that `std` uses too.
    let refused = [
        "Int",
        "String",
        "Vec[Int]",
        "(Int, Bool)",
        "Fn(Int) -> Int",
        "dyn Sized",
        "Async[Int]",
        "Option[Int]",
        "Result[Int, String]",
        "Set[Int]",
        "Bytes",
        "Box[Int]",
    ];
    let accepted = [
        "Lease",
        "Named[Int]",
        "Choice",
        "Short",
        "Named[Number]",
        "Map[String, Int]",
        "Arc[Int]",
    ];
    let source = |ty: &str| {
        format!(
            "trait Sized {{ fn size(self: Self) -> Int; }}\nstruct Lease {{ id: Int }}\nstruct Named[T] {{ value: T }}\nenum Choice {{ Yes, No }}\ntype Short = Lease;\ntype Number = Int;\nimpl Drop[{ty}] {{ fn drop(self: {ty}) -> () {{ () }} }}\nfn main() -> Int {{ 0 }}"
        )
    };
    let cases: Vec<(&str, String, &[&str])> = refused
        .iter()
        .map(|ty| (*ty, source(ty), ["E1375"].as_slice()))
        .chain(accepted.iter().map(|ty| (*ty, source(ty), [].as_slice())))
        .collect();
    let cases: Vec<_> = cases
        .iter()
        .map(|(ty, source, expected)| (*ty, source.as_str(), *expected))
        .collect();
    check_all(&cases);
    check_all(&[(
        "two impls for one type",
        "struct Lease { id: Int }\ntype Short = Lease;\nimpl Drop[Lease] { fn drop(self: Lease) -> () { () } }\nimpl Drop[Short] { fn drop(self: Short) -> () { () } }\nfn main() -> Int { 0 }",
        &["E1105"],
    )]);
}

#[test]
fn a_box_has_as_many_owners_as_its_value() {
    const TAG: &str = "struct Tag { id: Int }\nimpl Drop[Tag] { fn drop(self: Tag) -> () { () } }\nstruct Desk { tag: Tag, n: Int }\nstruct Room { desk: Box[Desk], n: Int }\nenum List { Nil, Cons(Tag, Box[List]) }\nenum Data { End, Item(String, Box[Data]) }\n";
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "contents that moved",
            "fn f(a: Box[Tag]) -> Int { let t = *a; (*a).id + t.id }\nfn main() -> Int { f(box.new_box(Tag { id: 1 })) }",
            &["E1277 use of moved value '(*a).id' [(*a).id: 'Tag' has a `drop` method, so a value of it has one owner; *a: value moved here]"],
        ),
        (
            "a box that moved",
            "fn f(a: Box[Tag]) -> Int { let b = a; (*a).id + (*b).id }\nfn main() -> Int { f(box.new_box(Tag { id: 1 })) }",
            &["E1277 use of moved value '(*a).id' [(*a).id: 'Box[Tag]' has one owner: its contents have type 'Tag', which has a `drop` method; a: value moved here]"],
        ),
        (
            "a part behind a field",
            "fn f(r: Room) -> Int { let q = r; r.n + q.n }\nfn main() -> Int { 0 }",
            &["E1277 use of moved value 'r.n' [r.n: 'Room' has one owner: its part '(*desk).tag' has type 'Tag', which has a `drop` method; r: value moved here]"],
        ),
        (
            "the rest of a list",
            "fn rest(l: List) -> List { match l { Cons(_, tail) => *tail, Nil => Nil() } }\nfn both(l: List) -> Int { match l { Cons(t, Cons(u, tail)) => { let kept = *tail; t.id + u.id }, _ => 0 } }\nfn main() -> Int { both(rest(Nil())) }",
            &[],
        ),
        (
            "data has any number of owners",
            "fn twice(d: Data) -> Data { Item(\"a\", box.new_box(Item(\"b\", box.new_box(d)))) }\nfn main() -> Int { let a = box.new_box(End()); let b = a; let mut c = *a; c = twice(*b); let d = twice(c); match c { Item(s, _) => len(s), End => 0 } }",
            &[],
        ),
    ];
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, source, expected)| (*name, format!("{TAG}{source}"), *expected))
        .collect();
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, source, expected)| (*name, source.as_str(), *expected))
        .collect();
    check_all(&cases);
}

/// `Sender`, `Receiver` and `Task` do not move, but the calls that end them use up the
/// variable that they get (VERIFY-T10, #495).
#[test]
fn a_call_that_ends_a_shared_value_uses_its_variable_up() {
    const PRELUDE: &str = r#"
import std.concurrent;
import std.vec;
struct Worker { name: String, tx: Sender[Int], task: Task[Int] }
impl Worker {
    fn stop(self) -> () effects { concurrency } capabilities { concurrency } { let _ = close_sender(self.tx); let _ = join(self.task); }
    fn renew(&mut self, tx: Sender[Int]) -> () effects { concurrency } capabilities { concurrency } { let _ = close_sender(self.tx); self.tx = tx; }
    fn end(&mut self) -> () effects { concurrency } capabilities { concurrency } { let _ = close_sender(self.tx); }
}
fn done(tx: Sender[Int]) -> () effects { concurrency } capabilities { concurrency } { let _ = close_sender(tx); }
fn give(tx: Sender[Int]) -> () effects { concurrency } capabilities { concurrency } { let _ = send(tx, 1); }
fn give_all(w: Worker) -> () effects { concurrency } capabilities { concurrency } { give(w.tx); }
fn name_of(w: Worker) -> String { w.name }
fn flag() -> Bool { true }
"#;
    fn check(cases: &[(&str, &str, &str, &[&str])]) {
        let programs: Vec<(&str, String, &[&str])> = cases
            .iter()
            .map(|(name, params, body, expected)| {
                let program = format!(
                    "{PRELUDE}fn f({params}) -> () effects {{ concurrency }} capabilities {{ concurrency }} {{ {body} }}\nfn main() -> Int {{ 0 }}\n"
                );
                (*name, program, *expected)
            })
            .collect();
        let cases: Vec<_> = programs
            .iter()
            .map(|(name, program, expected)| (*name, program.as_str(), *expected))
            .collect();
        check_programs(&cases);
    }
    let (tx, rx, task, worker) = (
        "tx: Sender[Int]",
        "rx: Receiver[Int]",
        "t: Task[Int]",
        "w: Worker",
    );
    check(&[
        (
            "use after close",
            tx,
            "let _ = close_sender(tx); let _ = send(tx, 1);",
            &["E1277 use of moved value 'tx' [tx: value moved here, into 'close_sender']"],
        ),
        (
            "receiver",
            rx,
            "let _ = close_receiver(rx); let _ = recv(rx);",
            &["E1277 use of moved value 'rx' [rx: value moved here, into 'close_receiver']"],
        ),
        (
            "two joins in the heads of two matches",
            task,
            "match join(t) { Ok(_) => (), Err(_) => (), }; match join_value(t) { Ok(_) => (), Err(_) => (), }",
            &["E1277 use of moved value 't' [t: value moved here, into 'join']"],
        ),
        (
            "join after cancel",
            task,
            "let _ = cancel_task(t); let _ = join_task(t);",
            &["E1277 use of moved value 't' [t: value moved here, into 'cancel_task']"],
        ),
        (
            "helper",
            tx,
            "done(tx); give(tx);",
            &["E1277 use of moved value 'tx' [tx: value moved here, into 'done']"],
        ),
        (
            "one branch",
            tx,
            "if flag() { done(tx); }; give(tx);",
            &["E1277 use of moved value 'tx' [tx: value moved here, into 'done']"],
        ),
        (
            "loop",
            tx,
            "for i in 0..3 { done(tx); };",
            &["E1277 use of moved value 'tx' [tx: value moved here, into 'done', in the previous iteration of the loop]"],
        ),
        (
            "closure",
            tx,
            "done(tx); let g = || -> () { give(tx); }; g();",
            &["E1277 use of moved value 'tx' [tx: value moved here, into 'done']"],
        ),
        (
            "part of a struct",
            worker,
            "done(w.tx); give_all(w);",
            &["E1277 use of moved value 'w': 'w.tx' was moved out of it [w.tx: value moved here, into 'done']"],
        ),
        (
            "method that ends two parts",
            worker,
            "w.stop(); let _ = join(w.task);",
            &["E1277 use of moved value 'w.task' [w: value moved here, into 'stop']"],
        ),
        (
            "method that changes its receiver",
            worker,
            "let mut v = w; v.end(); give(v.tx);",
            &["E1277 use of moved value 'v.tx' [v: value moved here, into 'end']"],
        ),
    ]);
    check(&[
        ("a copy stays valid", tx, "let copy = tx; done(tx); give(copy);", &[]),
        (
            "a name in a pattern is a copy",
            "p: (Sender[Int], Int)",
            "match p { (tx, _) => { done(tx); }, }; give(p.0);",
            &[],
        ),
        (
            "a new value",
            "tx: Sender[Int], next: Sender[Int]",
            "let mut s = tx; done(s); s = next; give(s);",
            &[],
        ),
        ("only one of two branches runs", tx, "if flag() { done(tx); } else { give(tx); };", &[]),
        ("the branch returns", tx, "if flag() { done(tx); return (); }; give(tx);", &[]),
        (
            "the other parts of a struct",
            worker,
            "w.stop(); let a = name_of(w); let b = w.name; let c = w;",
            &[],
        ),
        (
            "a method that puts a new value in",
            "w: Worker, next: Sender[Int]",
            "let mut v = w; v.renew(next); give_all(v);",
            &[],
        ),
        (
            "elements of a vector",
            "tasks: Vec[Task[Int]]",
            "for i in 0..tasks.len() { let _ = join(tasks[i]); }; for t in tasks { let _ = join(t); };",
            &[],
        ),
        (
            "waiting again after a timeout",
            task,
            "let _ = timeout_task(t, 1); let _ = timeout_task(t, 1); let _ = cancel_value_task(t); let _ = join(t);",
            &[],
        ),
        ("a closure that ends its copy", rx, "let g = || -> () { let _ = close_receiver(rx); }; g();", &[]),
    ]);
}

#[test]
fn shared_values_are_never_reported() {
    check_all(&[
        (
            "struct from a call",
            "struct H { v: Int }\nfn make() -> H { H { v: 1 } }\nfn main() -> Int { let h: H = make(); let g = h; let k = h; g.v + k.v + h.v }",
            &[],
        ),
        (
            "string, vector, enum, tuple and closure",
            "enum E { A(String), B }\nfn main() -> Int { let s = \"x\"; let t = s; let v = [s, t]; let w = v; let e = A(s); let f = e; let p = (v, e); let q = p; let c = || -> Int { vec.vec_len(v) }; let d = c; c() + d() + vec.vec_len(w) + vec.vec_len(q.0) + (match f { A(_) => 1, B => 0 }) + (match e { A(_) => 1, B => 0 }) }",
            &[],
        ),
        (
            "shared field next to a handle",
            "struct Named { name: String, m: Map[String, Int] }\nfn main() -> Int { let n = Named { name: \"a\", m: open() }; let a = n.name; let b = n.name; len(a) + len(b) + size_of(n.m) }",
            &[],
        ),
        (
            "loops and branches",
            "struct H { v: Int }\nfn eat(h: H) -> Int { h.v }\nfn main() -> Int { let h = H { v: 1 }; let mut n = 0; while n < 3 { let k = h; n += eat(k) + eat(h); }; if flag() { let j = h; n += j.v; }; n + h.v }",
            &[],
        ),
        (
            "borrowed shared value is copied",
            "struct H { v: Int }\nfn main() -> Int { let h = H { v: 1 }; let r = &h; let k = h; k.v + h.v }",
            &[],
        ),
    ]);
}

/// What the analysis finds in a program: for each of its functions `name:
/// modes`, and for each kept value `function: value by keeper: result`, where
/// the result is `takes`, or the reason of a share and the later use.
fn data_facts(source: &str) -> Vec<String> {
    let source = format!("{DATA_PRELUDE}{source}");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, &source).expect("write source");
    let mut front = run_on_compiler_stack("ownership", || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    let errors: Vec<_> = front
        .diagnostics
        .iter()
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|diagnostic| &diagnostic.message)
        .collect();
    assert!(errors.is_empty(), "{errors:#?} in {source}");
    front.share_report();

    let data = &front.ir.ownership.data;
    let mut facts = Vec::new();
    let functions = front.ir.items.iter().flat_map(|item| match item {
        ir::Item::Function(func) => std::slice::from_ref(func),
        ir::Item::Impl(def) => &def.methods,
        _ => &[],
    });
    for func in functions {
        // The functions of `std` are in the program too.
        let short = func.name.rsplit("::").next().unwrap_or(&func.name);
        if !source.contains(&format!("fn {short}")) {
            continue;
        }
        if let Some(modes) = data.params.get(&func.symbol) {
            let modes = modes.iter().map(|mode| match mode {
                ParamMode::Use => "borrow",
                ParamMode::Take => "take",
                ParamMode::Count => "count",
            });
            facts.push(format!(
                "{}: {}",
                func.name,
                modes.collect::<Vec<_>>().join(" ")
            ));
        }
    }
    for kept in data.kept.iter().filter(|kept| kept.module.is_none()) {
        let (kind, name) = kept.keeper.parts();
        let keeper = name.unwrap_or(kind);
        let result = match kept.share {
            None => "takes".to_string(),
            Some(share) => match share.later_use {
                Some(later) => format!(
                    "{} {}",
                    share.reason.name(),
                    &source[later.start..later.end]
                ),
                None => share.reason.name().to_string(),
            },
        };
        let in_loop = if kept.in_loop { " in a loop" } else { "" };
        facts.push(format!(
            "{}: {} by {keeper}: {result}{in_loop}",
            kept.function, kept.value
        ));
    }
    facts
}

const DATA_PRELUDE: &str = r#"
import std.box;
import std.string;
import std.vec;

struct User { name: String, tags: Vec[String] }
fn flag() -> Bool { true }
"#;

/// Checks that the analysis finds each of the facts, and no fact with a text
/// that is listed after `!`.
fn check_facts(cases: &[(&str, &str, &[&str])]) {
    let found: Vec<Vec<String>> = thread::scope(|scope| {
        let runs: Vec<_> = cases
            .iter()
            .map(|(_, source, _)| {
                scope.spawn(support::corpus::in_new_thread(|| data_facts(source)))
            })
            .collect();
        runs.into_iter()
            .map(|run| run.join().expect("analyze a program"))
            .collect()
    });
    let mut wrong = Vec::new();
    for ((name, _, expected), found) in cases.iter().zip(found) {
        for fact in *expected {
            let holds = match fact.strip_prefix('!') {
                Some(absent) => !found.iter().any(|found| found.contains(absent)),
                None => found.iter().any(|found| found == fact),
            };
            if !holds {
                wrong.push(format!("{name}: `{fact}` does not hold in {found:#?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

#[test]
fn a_parameter_is_borrowed_unless_the_body_keeps_it() {
    check_facts(&[
        (
            "reads only",
            "fn f(u: User) -> Int { len(u.name) + vec.vec_len(u.tags) }\nfn main() -> Int { f(User { name: \"a\", tags: [] }) }",
            &["f: borrow", "!f: 'u"],
        ),
        (
            "returned, stored and passed on",
            "fn id(s: String) -> String { s }\nfn store(s: String, t: String) -> User { User { name: s, tags: [t] } }\nfn pass(s: String) -> String { id(s) }\nfn main() -> Int { len(id(\"a\")) + len(pass(\"b\")) + len(store(\"c\", \"d\").name) }",
            &["id: take", "store: take take", "pass: take", "id: 's' by result: takes", "pass: 's' by id: takes"],
        ),
        (
            "one part is kept",
            "fn name(u: User) -> String { u.name }\nfn main() -> Int { len(name(User { name: \"a\", tags: [] })) }",
            &["name: take", "name: 'u.name' by result: takes"],
        ),
        (
            "only one path keeps it",
            "fn pick(a: String, b: String, c: String) -> String { if flag() { a } else { if len(c) > 0 { b } else { \"\" } } }\nfn main() -> Int { len(pick(\"a\", \"b\", \"c\")) }",
            &["pick: take take borrow"],
        ),
        (
            "plain data has no owner",
            "struct P { x: Int, y: Int }\nfn sum(p: P, n: Int) -> P { P { x: p.x + n, y: p.y } }\nfn main() -> Int { let p = P { x: 1, y: 2 }; let a = sum(p, 1); let b = sum(p, 2); a.x + b.y }",
            &["sum: borrow borrow", "!main: '"],
        ),
        (
            "a method that updates its receiver",
            "impl User { fn add(&mut self, tag: String) -> () { self.tags = vec.push(self.tags, tag); } }\nfn main() -> Int { let mut u = User { name: \"a\", tags: [] }; u.add(\"b\"); vec.vec_len(u.tags) }",
            &["User::add: borrow take", "User::add: 'self.tags' by vec.push: takes", "User::add: 'tag' by vec.push: takes"],
        ),
    ]);
}

#[test]
fn a_value_that_leaves_its_loops_is_kept_once() {
    const FIRST: &str = "fn f(all: Vec[String]) -> String { let mut out = \"\"; ";
    const LAST: &str = " out }\nfn main() -> Int { len(f([\"a\"])) }";
    let source = |body: &str| format!("{FIRST}{body}{LAST}");
    let bodies = [
        "for item in all { if len(item) > 0 { return item; }; };",
        "for item in all { out = item; break; };",
        "while flag() { for item in all { out = item; break; }; };",
        "'rows: while flag() { for item in all { out = item; break 'rows; }; };",
        "'rows: while flag() { for item in all { out = item; continue 'rows; }; return out; };",
        "while flag() { let one = all[0]; if len(one) > 0 { return one; }; out = one; };",
        "loop { out = all[0]; if flag() { break; }; };",
    ];
    let sources = bodies.map(source);
    let once: &[&str] = &["f: 'item' by out: element"];
    let on_every_turn: &[&str] = &["f: 'item' by out: element in a loop"];
    check_facts(&[
        ("return", &sources[0], &["f: 'item' by result: element"]),
        ("break", &sources[1], once),
        ("break out of the inner loop", &sources[2], on_every_turn),
        ("break out of both loops", &sources[3], once),
        (
            "the next turn of the outer loop",
            &sources[4],
            on_every_turn,
        ),
        (
            "one of two paths leaves",
            &sources[5],
            &[
                "f: 'one' by result: element",
                "f: 'one' by out: element in a loop",
            ],
        ),
        (
            "a loop that can end",
            &sources[6],
            &["f: an element of 'all' by out: element in a loop"],
        ),
    ]);
}

#[test]
fn the_last_use_takes_and_an_earlier_one_shares() {
    check_facts(&[
        (
            "second push",
            "fn main() -> Int { let base = [1]; let a = vec.push(base, 2); let b = vec.push(base, 3); vec.vec_len(a) + vec.vec_len(b) }",
            &["main: 'base' by vec.push: read_again base", "main: 'base' by vec.push: takes"],
        ),
        (
            "on every turn of a loop",
            "fn main() -> Int { let base = [1]; let mut n = 0; while n < 3 { let a = vec.push(base, n); n += vec.vec_len(a); }; n }",
            &["main: 'base' by vec.push: read_again base in a loop"],
        ),
        (
            "assigned again",
            "fn main() -> Int { let mut v: Vec[Int] = []; while vec.vec_len(v) < 3 { v = vec.push(v, 1); }; vec.vec_len(v) }",
            &["main: 'v' by vec.push: takes in a loop"],
        ),
        (
            "read on one path only",
            "fn main() -> Int { let s = [1]; let t = vec.push(s, 2); if flag() { vec.vec_len(s) } else { vec.vec_len(t) } }",
            &["main: 's' by vec.push: read_again s"],
        ),
        (
            "different paths",
            "fn main() -> Int { let s = [1]; let t = if flag() { vec.push(s, 2) } else { vec.push(s, 3) }; vec.vec_len(t) }",
            &["main: 's' by vec.push: takes", "!read_again"],
        ),
        (
            "a closure waits for the end of the scope",
            "fn main() -> Int { let f = |n: Int| -> Int { n }; let all = vec.push([], f); vec.vec_len(all) }",
            &["main: 'f' by vec.push: scope_end"],
        ),
        (
            "parts are separate",
            "fn main() -> Int { let u = User { name: \"a\", tags: [\"b\"] }; let v = vec.push(u.tags, \"c\"); len(u.name) + vec.vec_len(v) }",
            &["main: 'u.tags' by vec.push: takes"],
        ),
        (
            "borrowed by the same call",
            "fn both(a: Vec[Int], b: Vec[Int]) -> Vec[Int] { vec.push(a, vec.vec_len(b)) }\nfn main() -> Int { let v = [1]; vec.vec_len(both(v, v)) }",
            &["both: take borrow", "main: 'v' by both: read_again v"],
        ),
        (
            "a call in a later argument comes before the take",
            "fn main() -> Int { let v = [1]; vec.vec_len(vec.push(v, vec.vec_len(v))) }",
            &["main: 'v' by vec.push: takes"],
        ),
    ]);
}

#[test]
fn a_statement_that_fills_a_place_again_takes_its_old_value() {
    const PARTS: &str = "struct Row { cells: Vec[Int], name: String }\nstruct Grid { rows: Vec[Row], lines: Vec[Vec[Int]] }\nfn next(v: Vec[Int]) -> Vec[Int] { let mut w = v; w[0] = 1; w }\nfn two(v: Vec[Int], n: Int) -> Vec[Int] { vec.push(v, n) }\nfn try_next(v: Vec[Int]) -> Result[Vec[Int], Int] { Ok(v) }\nfn main() -> Int { 0 }\n";
    const NO_SHARE: [&str; 3] = ["!: element", "!: caller", "!: read_again"];
    let [element, caller, again] = NO_SHARE;
    let takes: &[&str] = &[
        "f: an element of 'v' by next: takes",
        element,
        caller,
        again,
    ];
    let stays: &[&str] = &["f: an element of 'v' by next: element"];
    let cases: &[(&str, &str, &[&str])] = &[
        ("an element", "fn f(all: Vec[Vec[Int]], i: Int) -> Vec[Vec[Int]] { let mut v = all; v[i] = next(v[i]); v }", takes),
        ("the last element", "fn f(all: Vec[Vec[Int]]) -> Vec[Vec[Int]] { let mut v = all; v[v.len() - 1] = next(v[v.len() - 1]); v[v.len - 1] = next(v[v.len - 1]); v }", takes),
        ("an element of an element", "fn f(all: Vec[Vec[Vec[Int]]], i: Int) -> Vec[Vec[Vec[Int]]] { let mut v = all; v[i][i + 1] = next(v[i][i + 1]); v }", takes),
        ("a part of an element", "impl Grid { fn f(&mut self, i: Int) -> () { self.rows[i].cells = next(self.rows[i].cells); self.lines[0] = next(self.lines[0]); } }", &["Grid::f: an element of 'self.rows' by next: takes", "Grid::f: an element of 'self.lines' by next: takes", element, caller, again]),
        ("behind a reference", "fn f(v: RefMut[Vec[Int]], g: RefMut[Grid], i: Int) -> () { *v = next(*v); g.rows[i].cells = next(g.rows[i].cells); g.rows = { let mut r = g.rows; r[0].name = \"a\"; r }; }", &["f: '*v' by next: takes", "f: an element of 'g.rows' by next: takes", "f: 'g.rows' by r: takes", element, caller, again]),
        ("in a block and on one path", "fn f(all: Vec[Vec[Int]], i: Int) -> Vec[Vec[Int]] { let mut v = all; v[i] = { let n = v[i][0]; if n > 1 { next(v[i]) } else { v[i] } }; v }", takes),
        ("read by an earlier operand", "fn f(all: Vec[Vec[Int]], i: Int) -> Vec[Vec[Int]] { let mut v = all; v[i] = two(v[i], v[0][1] + v[i].len); v }", &["f: an element of 'v' by two: takes", element, caller, again]),
        ("a type parameter", "fn f[T](v: RefMut[Vec[T]], i: Int, g: Fn(T) -> T) -> () { v[i] = g(v[i]); }", &["f: an element of '*v' by g: takes", element, caller, again]),
        ("read again later in the statement", "fn f(all: Vec[Vec[Int]], i: Int) -> Vec[Vec[Int]] { let mut v = all; v[i] = { let w = next(v[i]); two(w, v[0][0]) }; v }", stays),
        ("another index", "fn f(all: Vec[Vec[Int]], i: Int, k: Int) -> Vec[Vec[Int]] { let mut v = all; v[i] = next(v[k]); v }", stays),
        ("an index that changes", "fn f(all: Vec[Vec[Int]]) -> Vec[Vec[Int]] { let mut v = all; let mut i = 0; v[i] = { i = 1; next(v[i]) }; v }", stays),
        ("a loop in the statement", "fn f(all: Vec[Vec[Int]], i: Int) -> Vec[Vec[Int]] { let mut v = all; v[i] = { let mut w: Vec[Int] = []; for k in 0..2 { w = next(v[i]); }; w }; v }", &["f: an element of 'v' by next: element in a loop"]),
        ("`return` before the new value", "fn f(v: RefMut[Vec[Vec[Int]]], c: Bool) -> () { v[0] = { let w = next(v[0]); if c { return (); }; w }; }", &["f: an element of '*v' by next: caller"]),
        ("`?` before the new value", "fn f(v: RefMut[Vec[Int]]) -> Result[Int, Int] { *v = try_next(*v)?; Ok(1) }", &["f: '*v' by try_next: caller"]),
        ("a reference that changes its place", "fn f(a: RefMut[Vec[Int]], b: RefMut[Vec[Int]]) -> () { let mut r = a; *r = { let w = next(*r); r = b; w }; }", &["f: '*r' by next: caller"]),
    ];
    let cases = cases.iter();
    let cases = cases.map(|(name, source, facts)| (*name, format!("{PARTS}{source}"), *facts));
    let cases: Vec<_> = cases.collect();
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, source, facts)| (*name, source.as_str(), *facts))
        .collect();
    check_facts(&cases);
}

#[test]
fn a_box_is_borrowed_and_taken_like_other_data() {
    const TREE: &str = "enum Tree { Leaf, Node(Box[Tree], Int, Box[Tree]) }\n";
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "a sum reads only",
            "fn sum(t: Tree) -> Int { match t { Leaf => 0, Node(l, v, r) => sum(*l) + v + sum(*r) } }\nfn main() -> Int { sum(Leaf()) }",
            &["sum: borrow", "!sum: '"],
        ),
        (
            "contents that are kept",
            "fn open(b: Box[Tree]) -> Tree { *b }\nfn main() -> Int { match open(box.new_box(Leaf())) { Leaf => 1, _ => 0 } }",
            &["open: take", "open: '*b' by result: takes"],
        ),
        (
            "one box in two places",
            "fn twice(b: Box[Tree]) -> Tree { Node(b, 1, b) }\nfn main() -> Int { match twice(box.new_box(Leaf())) { Leaf => 1, _ => 0 } }",
            &["twice: take"],
        ),
    ];
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, source, expected)| (*name, format!("{TREE}{source}"), *expected))
        .collect();
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, source, expected)| (*name, source.as_str(), *expected))
        .collect();
    check_facts(&cases);
}

#[test]
fn an_alias_borrows_until_its_source_changes() {
    check_facts(&[
        (
            "let, pattern and loop item",
            "fn main() -> Int { let u = User { name: \"a\", tags: [\"b\"] }; let n = u.name; let o = Some(u.tags); let c = match o { Some(t) => vec.vec_len(t), None => 0 }; let mut sum = c + len(n); for t in u.tags { sum += len(t); }; sum }",
            &["!'u.name'", "!for_loop", "main: 'u.tags' by Some: read_again u.tags"],
        ),
        (
            "source changes",
            "fn main() -> Int { let mut v = [1]; let old = v; v = [2]; vec.vec_len(old) + vec.vec_len(v) }",
            &["main: 'v' by old: takes"],
        ),
        (
            "source changes and is read before",
            "fn main() -> Int { let mut v = [1]; let old = v; v = vec.push(v, 2); vec.vec_len(old) + vec.vec_len(v) }",
            &["main: 'v' by old: read_again v"],
        ),
        (
            "an element that is kept",
            "fn main() -> Int { let v = [\"a\"]; let u = match vec.get(v, 0) { Some(s) => User { name: s, tags: [] }, None => User { name: \"\", tags: [] } }; len(u.name) }",
            &["main: 's' by User.name: element"],
        ),
        (
            "a part of a value with drop",
            "trait Drop[T] { fn drop(self: T) -> (); }\nstruct D { s: String }\nimpl Drop[D] { fn drop(self: D) -> () { () } }\nfn main() -> Int { let d = D { s: \"a\" }; let u = User { name: d.s, tags: [] }; len(u.name) }",
            &["main: 'd.s' by User.name: drop"],
        ),
    ]);
}

#[test]
fn functions_that_call_each_other_are_solved_together() {
    check_facts(&[
        (
            "borrow everywhere",
            "fn even(v: Vec[Int], n: Int) -> Bool { if n == 0 { vec.vec_len(v) > 0 } else { odd(v, n - 1) } }\nfn odd(v: Vec[Int], n: Int) -> Bool { if n == 0 { false } else { even(v, n - 1) } }\nfn main() -> Int { if even([1], 2) { 0 } else { 1 } }",
            &["even: borrow borrow", "odd: borrow borrow"],
        ),
        (
            "one of them keeps it",
            "fn ping(v: Vec[Int], n: Int) -> Vec[Int] { if n == 0 { vec.push(v, 1) } else { pong(v, n - 1) } }\nfn pong(v: Vec[Int], n: Int) -> Vec[Int] { if n == 0 { [] } else { ping(v, n - 1) } }\nfn main() -> Int { vec.vec_len(ping([], 2)) }",
            &["ping: take borrow", "pong: take borrow"],
        ),
        (
            "a tail call hands over what the function owns",
            "fn walk(v: Vec[Int], n: Int) -> Int { if n == 0 { vec.vec_len(v) } else { let next = vec.push([n], n); walk(next, n - 1) } }\nfn main() -> Int { walk([], 3) }",
            &["walk: take borrow"],
        ),
    ]);
}

#[test]
fn calls_that_nobody_can_look_into_take_their_arguments() {
    check_facts(&[
        (
            "closure value",
            "fn call(f: Fn(Vec[Int]) -> Int, v: Vec[Int]) -> Int { f(v) + vec.vec_len(v) }\nfn main() -> Int { call(|v: Vec[Int]| -> Int { vec.vec_len(v) }, [1]) }",
            &["call: borrow borrow", "!by f"],
        ),
        (
            "closure value whose result can hold the argument",
            "fn call(f: Fn(Vec[Int]) -> Option[Vec[Int]], v: Vec[Int]) -> Int { let _ = f(v); vec.vec_len(v) }\nfn main() -> Int { call(|v: Vec[Int]| -> Option[Vec[Int]] { Some(v) }, [1]) }",
            &["call: borrow take", "call: 'v' by f: read_again v"],
        ),
        (
            "closure value for a value with a closure in it",
            "fn call(f: Fn(Vec[Fn() -> Int]) -> Int, v: Vec[Fn() -> Int]) -> Int { f(v) }\nfn main() -> Int { call(|v: Vec[Fn() -> Int]| -> Int { vec.vec_len(v) }, [|| -> Int { 1 }]) }",
            &["call: borrow take"],
        ),
        (
            "closure value in a generic function",
            "fn call[T](f: Fn(T) -> Bool, v: T) -> Bool { f(v) }\nfn main() -> Int { if call(|v: String| -> Bool { len(v) == 1 }, \"a\") { 1 } else { 0 } }",
            &["call: borrow borrow"],
        ),
        (
            "the same with an instance for a value with a closure in it",
            "fn call[T](f: Fn(T) -> Bool, v: T) -> Bool { f(v) }\nfn main() -> Int { let g = || -> Int { 1 }; if call(|v: String| -> Bool { len(v) == 1 }, \"a\") && call(|v: Fn() -> Int| -> Bool { v() == 1 }, g) { 1 } else { 0 } }",
            &["call: borrow take"],
        ),
        (
            "async function",
            "async fn f(s: String) -> Int { len(s) }\nfn main() -> Int { 0 }",
            &["f: take"],
        ),
        (
            "extern function",
            "extern \"C\" fn text_len(s: String) -> Int effects { };\nfn f(s: String) -> Int { unsafe { text_len(s) } }\nfn main() -> Int { f(\"a\") }",
            &["f: borrow", "text_len: borrow"],
        ),
        (
            "trait objects join the implementations",
            "trait Sink { fn put(self: Self, s: String) -> Int; }\nstruct A { n: Int }\nstruct B { n: Int }\nimpl Sink[A] { fn put(self: A, s: String) -> Int { self.n + len(s) } }\nimpl Sink[B] { fn put(self: B, s: String) -> Int { vec.vec_len([s]) } }\nfn send(d: dyn Sink, s: String) -> Int { d.put(s) }\nfn main() -> Int { let a: dyn Sink = A { n: 1 }; let b: dyn Sink = B { n: 2 }; send(a, \"x\") + send(b, \"y\") }",
            &["send: borrow take"],
        ),
    ]);
}

#[test]
fn a_closure_owns_what_outlives_the_scope() {
    check_facts(&[
        (
            "called in its own scope",
            "fn main() -> Int { let v = [1]; let f = || -> Int { vec.vec_len(v) }; f() + vec.vec_len(v) }",
            &["!by closure"],
        ),
        (
            "returned",
            "fn make(v: Vec[Int]) -> Fn() -> Int { || -> Int { vec.vec_len(v) } }\nfn main() -> Int { let f = make([1]); f() }",
            &["make: take", "make: 'v' by closure: takes"],
        ),
        (
            "keeps a captured value on every call",
            "fn make(v: Vec[Int]) -> Fn() -> Vec[Int] { || -> Vec[Int] { vec.push(v, 1) } }\nfn main() -> Int { let f = make([1]); vec.vec_len(f()) + vec.vec_len(f()) }",
            &["make: 'v' by vec.push: closure"],
        ),
    ]);
}

#[test]
fn generic_functions_and_contracts_count_their_reads() {
    check_facts(&[
        (
            "a value of a type parameter is data",
            "fn wrap[T](x: T) -> Option[T] { Some(x) }\nfn count[T](v: Vec[T]) -> Int { vec.vec_len(v) }\nfn twice[T](x: T) -> Vec[T] { [x, x] }\nfn main() -> Int { count(twice(\"a\")) + (match wrap(1) { Some(n) => n, None => 0 }) }",
            &["wrap: take", "count: borrow", "twice: take", "twice: 'x' by list: takes", "twice: 'x' by list: read_again x"],
        ),
        (
            "ensures reads the parameter after the body",
            "fn grow(v: Vec[Int]) -> Vec[Int] ensures vec.vec_len(result) > vec.vec_len(v) { vec.push(v, 1) }\nfn main() -> Int { vec.vec_len(grow([1])) }",
            &["grow: take", "grow: 'v' by vec.push: read_again v"],
        ),
        (
            "requires reads it before",
            "fn grow(v: Vec[Int]) -> Vec[Int] requires vec.vec_len(v) > 0 { vec.push(v, 1) }\nfn main() -> Int { vec.vec_len(grow([1])) }",
            &["grow: 'v' by vec.push: takes"],
        ),
    ]);
}

/// Writes a program of several files and returns, for each error, its code
/// and what every label after the first span says: `file: source text: label`.
fn labels_of(files: &[(&str, &str)]) -> Vec<Vec<String>> {
    let dir = tempfile::tempdir().expect("tempdir");
    for (name, source) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(&path, source).expect("write source");
    }
    let main = dir.path().join(files[0].0);
    let front = run_on_compiler_stack("ownership", move || run_frontend(&main))
        .expect("compiler thread")
        .expect("frontend");
    front
        .diagnostics
        .iter()
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|diagnostic| {
            let mut found = vec![diagnostic.code.clone()];
            for span in &diagnostic.spans {
                let Some(label) = &span.label else { continue };
                let text = fs::read_to_string(&span.file).expect("file of the span");
                let name = std::path::Path::new(&span.file)
                    .file_name()
                    .expect("file name")
                    .to_string_lossy()
                    .into_owned();
                found.push(format!("{name}: {}: {label}", &text[span.start..span.end]));
            }
            found
        })
        .collect()
}

#[test]
fn a_lost_value_in_an_f_string_shows_its_place() {
    let source = format!(
        "{PRELUDE}fn main() -> String {{ let a = open(); let n = finish(a); f\"{{n}} {{ map.size(a) }}\" }}"
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, &source).expect("write source");
    let front = run_on_compiler_stack("ownership", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    let lost = front
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "E1277")
        .expect("E1277");
    let start = source.rfind("a) }").expect("the last use");
    assert_eq!(
        (lost.spans[0].start, lost.spans[0].end),
        (start, start + 1),
        "{lost:#?}"
    );
}

#[test]
fn a_lost_value_shows_where_the_called_function_keeps_it() {
    const STORE: &str = r#"module app.store;
import std.map;

// The text before a function moves its positions away from those in `main`.
pub struct Cache { entries: Map[String, Int] }
pub fn keep(m: Map[String, Int]) -> Cache { Cache { entries: m } }
pub fn finish(m: Map[String, Int]) -> Int { map.close_map(m); 1 }
pub fn first[T](x: T, y: Int) -> T { x }
pub fn ping(m: Map[String, Int], n: Int) -> Int { if n > 0 { pong(m, n - 1) } else { 0 } }
fn pong(m: Map[String, Int], n: Int) -> Int { if n > 0 { ping(m, n - 1) } else { finish(m) } }
trait Ending[T] { fn end_it(self: T) -> Int; }
impl Ending[Map[Int, Int]] { fn end_it(self: Map[Int, Int]) -> Int { map.close_map(self); 1 } }
impl Ending[Map[String, Int]] { fn end_it(self: Map[String, Int]) -> Int { map.close_map(self); 2 } }
pub fn end_all[T: Ending](x: T) -> Int { x.end_it() }
"#;
    let close =
        "map.aic: m: 'close_map' passes 'm' to 'aic_map_close_intrinsic' here, which takes it over";
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "in the called function itself, in the same file",
            "fn count(m: Map[String, Int]) -> Int { let f = || -> Int { map.size(m) }; f() }\nfn main() -> Int { let a = open(); let n = count(a); n + map.size(a) }",
            &[
                "main.aic: a: value moved here, into 'count'",
                "main.aic: || -> Int { map.size(m) }: 'count' moves 'm' into a closure here",
            ],
        ),
        (
            "in another module",
            "fn main() -> Int { let a = open(); let k = store.keep(a); map.size(a) }",
            &[
                "main.aic: a: value moved here, into 'keep'",
                "store.aic: Cache { entries: m }: 'keep' returns 'm' here",
            ],
        ),
        (
            "through a second function",
            "fn end(m: Map[String, Int]) -> Int { store.finish(m) }\nfn main() -> Int { let a = open(); let n = end(a); n + map.size(a) }",
            &[
                "main.aic: a: value moved here, into 'end'",
                "main.aic: m: 'end' passes 'm' to 'finish' here, and the last function of these calls, 'close_map', takes it over",
                close,
            ],
        ),
        (
            "in a generic function",
            "fn main() -> Int { let a = open(); let k = store.first(a, 1); map.size(a) + map.size(k) }",
            &[
                "main.aic: a: value moved here, into 'first'",
                "store.aic: x: 'first' returns 'x' here",
            ],
        ),
        (
            "in functions that call each other",
            "fn main() -> Int { let a = open(); let n = store.ping(a, 3); n + map.size(a) }",
            &[
                "main.aic: a: value moved here, into 'ping'",
                "store.aic: m: 'ping' passes 'm' to 'pong' here, and the last function of these calls, 'close_map', takes it over",
                close,
            ],
        ),
        (
            "into a method of a trait, which has several implementations",
            "fn main() -> Int { let a = open(); let n = store.end_all(a); n + map.size(a) }",
            &[
                "main.aic: a: value moved here, into 'end_all'",
                "store.aic: x: 'end_all' passes 'x' to 'end_it' here, which takes it over",
            ],
        ),
        (
            "into a list literal, which names no function",
            "fn main() -> Int { let a = open(); let v = [open(), a]; map.size(a) }",
            &["main.aic: a: value moved here, into the list"],
        ),
        (
            "through a function that puts it into a list",
            "fn keep(m: Map[String, Int]) -> Int { let v = [m]; 1 }\nfn main() -> Int { let a = open(); let n = keep(a); n + map.size(a) }",
            &[
                "main.aic: a: value moved here, into 'keep'",
                "main.aic: m: 'keep' puts 'm' into a list here",
            ],
        ),
        (
            "a runtime function has no such place",
            "fn main() -> Int { let a = open(); let f = |m: Map[String, Int]| -> Int { map.size(m) }; let n = f(a); n + map.size(a) }",
            &["main.aic: a: value moved here, into 'f'"],
        ),
    ];
    for (name, body, expected) in cases {
        let main = format!(
            "module app.main;\nimport std.map;\nimport std.vec;\nimport app.store;\nfn open() -> Map[String, Int] {{ map.new_map() }}\n{body}\n"
        );
        let found = labels_of(&[
            ("src/main.aic", main.as_str()),
            ("src/app/store.aic", STORE),
        ]);
        let mut wanted = vec!["E1277".to_string()];
        wanted.extend(expected.iter().map(|label| label.to_string()));
        assert_eq!(found, vec![wanted], "{name}");
    }
}

#[test]
fn no_share_refuses_every_second_owner() {
    const USER: &str = "struct User { name: String, label: String }\nfn both(name: String) -> User { User { name: name, label: name } }\n";
    let cases: &[(&str, &str, &[&[&str]])] = &[
        (
            "a function that needs none",
            "#[no_share]\nfn make(name: String) -> User { User { name: name, label: \"x\" } }\nfn main() -> Int { len(make(\"a\").name) }",
            &[],
        ),
        (
            "a kept value that is read again",
            "#[no_share]\nfn make(name: String) -> User { User { name: name, label: name } }\nfn main() -> Int { len(make(\"a\").name) }",
            &[&[
                "E1372",
                "main.aic: name: the field 'User.name' keeps it",
                "main.aic: name: it is read again here",
            ]],
        ),
        (
            "a called function is not a part of the check",
            "#[no_share]\nfn make(name: String) -> User { both(name) }\nfn main() -> Int { len(make(\"a\").name) }",
            &[],
        ),
        (
            "without the attribute",
            "fn main() -> Int { len(both(\"a\").name) }",
            &[],
        ),
        (
            "something that is not a function",
            "#[no_share]\nstruct Other { n: Int }\nfn main() -> Int { 0 }",
            &[&["E1373"]],
        ),
        (
            "constants of a trait and of its implementation",
            "trait Packet[T] { #[no_share] const SIZE: Int; }\nimpl Packet[User] { #[no_share] const SIZE: Int = 1; }\nfn main() -> Int { 0 }",
            &[&["E1373"], &["E1373"]],
        ),
    ];
    for (name, body, expected) in cases {
        let main = format!("import std.string;\n{USER}{body}\n");
        assert_eq!(
            labels_of(&[("main.aic", main.as_str())]),
            expected
                .iter()
                .map(|error| error.iter().map(|text| text.to_string()).collect())
                .collect::<Vec<Vec<String>>>(),
            "{name}"
        );
    }
}

#[test]
fn a_lock_guard_gives_its_lock_back_once() {
    // The ways to change the value of a lock.
    for body in [
        "guard.value = map.insert(guard.value, \"a\", 1); unlock_guard(guard); 0",
        "let next = map.insert(guard.value, \"a\", 1); unlock_guard(guard_set(guard, next)); 0",
        "let n = map.size(guard.value); unlock_guard(guard); n",
        "if flag() { unlock_guard(guard); } else { unlock_guard(guard); } 0",
    ] {
        let source = guarded("Map[String, Int]", body);
        assert_eq!(errors(&source), Vec::<String>::new(), "{body}");
    }

    // A guard of plain values has one owner too.
    for (body, moved) in [
        ("unlock_guard(guard); unlock_guard(guard); 0", "guard"),
        ("unlock_guard(guard); guard.value", "guard.value"),
        ("let other = guard; unlock_guard(guard); 0", "guard"),
        (
            "let next = guard_set(guard, 1); unlock_guard(guard); 0",
            "guard",
        ),
        (
            "if flag() { unlock_guard(guard); } unlock_guard(guard); 0",
            "guard",
        ),
        (
            "let mut i = 0; while i < 2 { unlock_guard(guard); i = i + 1; } 0",
            "guard",
        ),
    ] {
        let found = errors(&guarded("Int", body));
        assert_eq!(found.len(), 1, "{body}: {found:#?}");
        let message = format!("E1277 use of moved value '{moved}'");
        assert!(found[0].starts_with(&message), "{body}: {found:#?}");
    }
}

fn guarded(ty: &str, body: &str) -> String {
    format!(
        "fn f(start: MutexGuard[{ty}]) -> Int effects {{ concurrency, env }} capabilities {{ concurrency, env }} {{
            let mut guard = start;
            {body}
        }}
        fn main() -> Int {{ 0 }}"
    )
}

#[test]
fn a_type_of_the_program_with_the_name_of_the_lock_right_is_plain() {
    let source = r#"
module app.main;
enum GuardKind { Dog, Fence }
fn keep(kind: GuardKind) -> GuardKind { kind }
fn main() -> Int {
    let kind = Dog();
    let copy = keep(kind);
    match kind { Dog => match copy { Dog => 0, Fence => 1 }, Fence => 2 }
}
"#;
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, source).expect("write source");
    let front = run_on_compiler_stack("ownership", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    assert!(front.diagnostics.is_empty(), "{:#?}", front.diagnostics);
}

#[test]
fn sockets_and_processes_have_one_owner() {
    const NET: &str = r#"
import std.concurrent;
import std.net;
import std.proc;
import std.tls;
import std.vec;
fn talk(s: TcpStream) -> Int effects { net } capabilities { net } { match tcp_local_addr(s) { Ok(_) => 1, Err(_) => 0 } }
fn heard(u: UdpSocket) -> Int effects { net } capabilities { net } { match udp_local_addr(u) { Ok(_) => 1, Err(_) => 0 } }
"#;
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "a new name after a move",
            "fn f(l: TcpListener) -> Int effects { net } capabilities { net } { let other = l; match tcp_local_addr(l) { Ok(_) => 1, Err(_) => { let _ = tcp_local_addr(other); 2 } } }\nfn main() -> Int { 0 }",
            &["E1277 use of moved value 'l' [l: value moved here]"],
        ),
        (
            "a close takes, everything else uses",
            "fn f(s: TcpStream, u: UdpSocket) -> Int effects { net } capabilities { net } { let _ = tcp_set_nodelay(s, true); let _ = tcp_shutdown(s); let _ = tcp_local_addr(s); let _ = udp_local_addr(u); let n = talk(s) + talk(s); let _ = tcp_close(s); let _ = udp_close(u); n + talk(s) + heard(u) }\nfn main() -> Int { 0 }",
            &[
                "E1277 use of moved value 's' [s: value moved here, into 'tcp_close']",
                "E1277 use of moved value 'u' [u: value moved here, into 'udp_close']",
            ],
        ),
        (
            "a TLS connection owns its TCP stream",
            "fn f(s: TcpStream) -> Int effects { net } capabilities { net } { match tls_connect(s, \"a\", default_tls_config()) { Ok(_) => 0, Err(_) => talk(s) } }\nfn main() -> Int { 0 }",
            &["E1277 use of moved value 's' [s: value moved here, into 'tls_connect']"],
        ),
        (
            "a process after `wait`",
            "fn f(p: ProcHandle) -> Int effects { proc } capabilities { proc } { let _ = is_running(p); let _ = proc.wait(p); let _ = is_running(p); 0 }\nfn main() -> Int { 0 }",
            &["E1277 use of moved value 'p' [p: value moved here, into 'wait']"],
        ),
        (
            "a task owns the stream, and an `Arc` lets both sides use the listener",
            "fn port(l: Arc[TcpListener]) -> Int effects { net, concurrency } capabilities { net, concurrency } { match arc_get(l) { Ok(own) => { let _ = tcp_local_addr(own); 1 }, Err(_) => 0 } }\nfn f(s: TcpStream, l: TcpListener) -> Result[Int, ConcurrencyError] effects { net, concurrency } capabilities { net, concurrency } { let shared = try_arc_new(l)?; let mine = try_arc_clone(shared)?; let a = try_spawn(|| -> Int { port(mine) }); let b = try_spawn(|| -> Int { talk(s) }); Ok(port(shared) + talk(s)) }\nfn main() -> Int { 0 }",
            &["E1277 use of moved value 's' [|| -> Int { talk(s) }: value moved here, into the closure]"],
        ),
        (
            "a vector gives its streams to a loop",
            "fn f(streams: Vec[TcpStream]) -> Int effects { net } capabilities { net } { for s in streams { let _ = tcp_close(s); }; streams.len }\nfn main() -> Int { 0 }",
            &["E1277 use of moved value 'streams"],
        ),
    ];
    let sources: Vec<String> = (cases.iter())
        .map(|(_, source, _)| format!("{NET}{source}"))
        .collect();
    let cases: Vec<_> = (cases.iter().zip(&sources))
        .map(|((name, _, expected), source)| (*name, source.as_str(), *expected))
        .collect();
    check_programs(&cases);

    // Types of the program with these names hold only data.
    let own = r#"
import std.net;
import std.vec;
struct TcpStream { name: String, parts: Vec[Int] }
struct UdpSocket { names: Vec[String] }
fn count(s: TcpStream, u: UdpSocket) -> Int { s.parts.len + u.names.len }
fn main() -> Int {
    let s = TcpStream { name: "a", parts: [1] };
    let u = UdpSocket { names: ["x"] };
    let t = s;
    let v = u;
    count(s, u) + count(t, v)
}
"#;
    check_programs(&[("types of the program", own, &[])]);
}

#[test]
fn channels_locks_and_tasks_have_many_owners() {
    // The last one closes the object, so a copy is never an error. A type of the
    // program with the same name follows its parts.
    let shared = r#"
fn keep(tx: Sender[Holder], rx: Receiver[Holder], m: Mutex[Holder], rw: RwLock[Holder]) -> Int {
    let all = vec.vec_of((tx, rx, m, rw));
    let again = vec.push(all, (tx, rx, m, rw));
    again.len + all.len
}
fn keep_more(task: Task[Holder], n: AtomicInt, b: AtomicBool, tl: ThreadLocal[Holder]) -> Int {
    let all = vec.vec_of((task, n, b, tl));
    let again = vec.push(all, (task, n, b, tl));
    again.len + all.len
}
fn main() -> Int { 0 }
"#;
    assert_eq!(errors(shared), Vec::<String>::new());
    let source = r#"
module app.main;
import std.map;
struct Sender[T] { value: T }
fn close(tx: Sender[Map[Int, Int]]) -> Int { map.close_map(tx.value); 1 }
fn main() -> Int {
    let mine: Sender[Map[Int, Int]] = Sender { value: map.new_map() };
    close(mine) + map.size(mine.value)
}
"#;
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, source).expect("write source");
    let front = run_on_compiler_stack("ownership", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    let codes: Vec<&str> = front.diagnostics.iter().map(|d| d.code.as_str()).collect();
    assert_eq!(codes, ["E1277"], "{:#?}", front.diagnostics);
}

/// Each level of nested loops was twice the work before, so 30 of them did not end. A name
/// of an outer loop that gets a value in the innermost one is the hardest case: the inner
/// loops start with another state in each round of the outer ones.
#[test]
fn nested_loops_do_not_double_the_work() {
    let nested = |level: &dyn Fn(usize) -> (String, String), inside: &str| {
        (0..30).fold(inside.to_string(), |inner, depth| {
            let (before, after) = level(depth);
            format!("for i{depth} in 0..2 {{ {before} {inner} {after} }};")
        })
    };
    let one_map = nested(
        &|_| Default::default(),
        "s = s + 1; map.insert(m, \"a\", s);",
    );
    let start = "let m = open(); let mut s = 0;";
    let program = format!("fn main() -> Int {{ {start} {one_map} size_of(m) + s }}");
    assert_eq!(errors(&program), [""; 0]);

    let own_map = |depth| {
        let own = format!("let mut m{depth} = open();");
        (own, format!("if s > 2 {{ m{} = m{depth}; }};", depth + 1))
    };
    let own_maps = nested(&own_map, "s = s + 1;");
    let program = format!(
        "fn main() -> Int {{ let mut m30 = open(); let mut s = 0; {own_maps} size_of(m30) }}"
    );
    assert_eq!(errors(&program), [""; 0]);

    let filled: String = (0..30).map(|it| format!("m{it} = open();")).collect();
    let program = format!(
        "fn main() -> Int {{ let mut m30 = open(); {} size_of(m30) }}",
        nested(&own_map, &filled).replace("s > 2", "flag()")
    );
    assert_eq!(errors(&program), [""; 0]);

    let moved = nested(&|_| Default::default(), "s = s + finish(m);");
    let found = errors(&format!("fn main() -> Int {{ {start} {moved} s }}"));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(found[0].starts_with("E1277 "), "{found:#?}");
}
