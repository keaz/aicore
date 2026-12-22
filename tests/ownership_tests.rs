//! Ownership of resource handles in the checker (MEM-T3, #471): every way a
//! handle can move, with its diagnostic, and proof that shared values are
//! never reported.

use std::fs;
use std::thread;

use aicore::diagnostics::Severity;
use aicore::driver::{run_frontend, run_on_compiler_stack};

const PRELUDE: &str = r#"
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

/// The errors of a program, as `CODE message`.
fn errors(source: &str) -> Vec<String> {
    let source = format!("{PRELUDE}{source}");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, &source).expect("write source");
    let front = run_on_compiler_stack("ownership", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    front
        .diagnostics
        .iter()
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|diagnostic| {
            let notes: Vec<_> = diagnostic
                .spans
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
    let found: Vec<Vec<String>> = thread::scope(|scope| {
        let runs: Vec<_> = cases
            .iter()
            .map(|(_, source, _)| scope.spawn(|| errors(source)))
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
            "for loop uses the map up",
            "fn main() -> Int { let a = open(); let mut n = 0; for e in a { n += e.value; }; n + size_of(a) }",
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
            &["E1294 recursive type 'Node' is not supported yet: it contains itself via Node.next: Option[Node]"],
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
            "fn main() -> Int effects { concurrency } capabilities { concurrency } { let shared = arc_new(open()); match arc_get(shared) { Ok(m) => finish(m), Err(_) => 0 } }",
            &["E1327 cannot move 'm': it belongs to the shared value, which keeps it"],
        ),
        (
            "borrowed value",
            "fn main() -> Int { let a = open(); let r = &a; let b = a; size_of(b) }",
            &["E1278 cannot move 'a' while it is borrowed as 'a' [&a: active borrow starts here]"],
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
fn shared_values_are_never_reported() {
    check_all(&[
        (
            "struct from a call",
            "struct H { v: Int }\nfn make() -> H { H { v: 1 } }\nfn main() -> Int { let h: H = make(); let g = h; let k = h; g.v + k.v + h.v }",
            &[],
        ),
        (
            "type with drop and no handle",
            "struct P { a: Int }\nimpl Drop[P] { fn drop(self: P) -> () { () } }\nfn main() -> Int { let mut p = P { a: 1 }; let q = p; p.a = 2; q.a + p.a }",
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
