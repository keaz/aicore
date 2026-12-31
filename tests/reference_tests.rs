//! References (#472, ADR 0002): `&place` and `&mut place` are addresses, a
//! borrow ends at its last use, and no reference gets away from its place.
//!
//! The first tests check programs. The programs of the others run under
//! `liyana run --check-leaks`, which finds a value that is released too early,
//! twice or never.

use std::fs;
use std::process::{Command, Output};
use std::thread;

use liyana::diagnostics::Severity;

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

const PRELUDE: &str = r#"
import std.box;
import std.concurrent;
import std.fs;
import std.io;
import std.map;
import std.string;
import std.vec;

struct P { x: Int, y: Int }
struct N { name: String, p: P }
struct Opened { seen: Map[Int, Int], value: Int }
struct Even { n: Int } invariant n % 2 == 0
struct Outer { even: Even }
impl P {
    fn bump(&mut self) -> () { self.x = self.x + 1; }
    fn plus(&mut self, r: Ref[P]) -> () { self.x = self.x + r.x; }
}
fn read(r: Ref[Int]) -> Int { *r }
fn set(r: RefMut[Int], v: Int) -> () { *r = v; }
fn add(a: RefMut[Int], b: Ref[Int]) -> () { *a = *a + *b; }
fn swap[T](a: RefMut[T], b: RefMut[T]) -> () { let t = *a; *a = *b; *b = t; }
fn rename(n: RefMut[N], name: String) -> () { n.name = name; }
fn ann() -> N { N { name: "Ann", p: P { x: 1, y: 2 } } }
fn open() -> Opened { Opened { seen: map.new_map(), value: 1 } }
fn keep(o: Opened) -> Vec[Opened] { [o] }
fn call[effect E](f: Fn(Int) -> Int effects { E }) -> Int effects { E } { f(1) }
"#;

/// The errors of a program, as `CODE message`, with the labels of the places.
fn errors(source: &str) -> Vec<String> {
    let source = format!("{PRELUDE}{source}");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, &source).expect("write source");
    let front = run_on_compiler_stack("references", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    let errors = front.diagnostics.iter();
    errors
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|diagnostic| {
            let notes = diagnostic.spans.iter().filter_map(|span| {
                let text = source.get(span.start..span.end)?;
                Some(format!("{text}: {}", span.label.as_ref()?))
            });
            let notes = notes.collect::<Vec<_>>().join("; ");
            format!("{} {} [{notes}]", diagnostic.code, diagnostic.message)
        })
        .collect()
}

/// Each case is a name, the body of a program and the start of its only
/// error. A case without an error is a valid program.
fn check_all(cases: &[(&str, &str, &str)]) {
    let found: Vec<Vec<String>> = thread::scope(|scope| {
        let check = |source: &&str| {
            let main = match source.contains("fn main") {
                true => "",
                false => "\nfn main() -> Int { 0 }\n",
            };
            errors(&format!("{source}{main}"))
        };
        let runs = cases.iter().map(|(_, source, _)| {
            scope.spawn(support::corpus::in_new_thread(move || check(source)))
        });
        let runs: Vec<_> = runs.collect();
        runs.into_iter()
            .map(|run| run.join().expect("check a program"))
            .collect()
    });
    let mut wrong = Vec::new();
    for ((name, _, expected), found) in cases.iter().zip(found) {
        let matches = match &found[..] {
            [] => expected.is_empty(),
            [error] => !expected.is_empty() && error.starts_with(expected),
            _ => false,
        };
        if !matches {
            wrong.push(format!("{name}: expected {expected:?}, found {found:#?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

#[test]
fn a_borrow_ends_at_the_last_use_of_its_reference() {
    check_all(&[
        (
            "one after the other",
            "fn main() -> Int { let mut x = 1; let a = &mut x; *a = 2; let b = &mut x; *b = 3; x }",
            "",
        ),
        (
            "two at once",
            "fn main() -> Int { let mut x = 1; let a = &mut x; let b = &mut x; *a + *b }",
            "E1263 cannot take mutable borrow of 'x' because it is already borrowed [&mut x: new mutable borrow; &mut x: conflicting borrow of 'x' starts here; *a: the reference is used here]",
        ),
        (
            "assignment after the last use",
            "fn main() -> Int { let mut x = 1; let r = &x; let n = *r; x = 2; x + n }",
            "",
        ),
        (
            "assignment before a use",
            "fn main() -> Int { let mut x = 1; let r = &x; x = 2; *r }",
            "E1265 cannot assign to 'x' while it is actively borrowed",
        ),
        (
            "read before a use of a `RefMut`",
            "fn main() -> Int { let mut x = 1; let r = &mut x; let n = x; *r = 2; n }",
            "E1264 cannot use 'x' while a mutable borrow is active [x: 'x' is read here; &mut x: active mutable borrow of 'x' starts here; *r = 2;: the reference is used here]",
        ),
        (
            "shared borrow before a use of a `RefMut`",
            "fn main() -> Int { let mut x = 1; let r = &mut x; let n = &x; *r = 2; *n }",
            "E1264 cannot take immutable borrow of 'x' while a mutable borrow is active",
        ),
        (
            "use in the next round of a loop",
            "fn main() -> Int { let mut x = 1; let r = &x; let mut i = 0; let mut s = 0; while i < 3 { s = s + *r; x = i; i = i + 1; }; s }",
            "E1265 cannot assign to 'x' while it is actively borrowed [x = i;: assignment while borrowed; &x: active borrow of 'x' starts here; *r: the reference is used here, in the next iteration of the loop]",
        ),
        (
            "fields that do not overlap",
            "fn main() -> Int { let mut p = P { x: 1, y: 2 }; let a = &mut p.x; let b = &mut p.y; *a = 5; *b = 6; p.x + p.y }",
            "",
        ),
        (
            "a field and the whole value",
            "fn main() -> Int { let mut p = P { x: 1, y: 2 }; let a = &p.x; let b = &mut p; b.y = 2; *a }",
            "E1263 cannot take mutable borrow of 'p' because it is already borrowed",
        ),
        (
            "a change of another part of the same box",
            "fn main() -> Int { let mut b = box.new_box(P { x: 1, y: 2 }); let a = &(*b).x; (*b).y = 5; *a }",
            "E1265 cannot assign to '(*b).y' while it is actively borrowed [(*b).y = 5;: assignment while borrowed; &(*b).x: active borrow of '(*b).x' starts here; *a: the reference is used here]",
        ),
        (
            "a `RefMut` to another part of the same box",
            "fn main() -> Int { let mut b = box.new_box(P { x: 1, y: 2 }); let a = &(*b).x; let c = &mut (*b).y; *c = 5; *a }",
            "E1263 cannot take mutable borrow of '(*b).y' because it is already borrowed",
        ),
        (
            "parts of a box that do not overlap",
            "fn main() -> Int { let mut b = box.new_box(P { x: 1, y: 2 }); let a = &mut (*b).x; let c = &mut (*b).y; *a = 5; *c = 6; add(&mut (*b).x, &(*b).y); add(&mut (*b).y, &(*b).x); (*b).x }",
            "",
        ),
        (
            "a borrow of a part of a reference",
            "fn up(p: RefMut[P]) -> () { let a = &mut p.x; *a = *a + 1; p.y = 3; set(&mut p.x, 9); }\nfn main() -> Int { let mut p = P { x: 1, y: 2 }; let m = &mut p; up(m); up(m); up(&mut p); p.x }",
            "",
        ),
        (
            "a change behind a reference that is lent on",
            "fn up(p: RefMut[P]) -> () { let a = &mut p.x; p.x = 3; *a = 1; }",
            "E1265 cannot assign to 'p.x' while it is actively borrowed",
        ),
        (
            "a move before a use",
            "fn main() -> Int { let b = open(); let r = &b; let c = b; c.value + r.value }",
            "E1278 cannot move 'b' while it is borrowed as 'b'",
        ),
        (
            "a closure that captured the reference",
            "fn main() -> Int { let mut x = 1; let r = &x; let f = |n: Int| -> Int { n + *r }; x = 2; f(1) }",
            "E1265 cannot assign to 'x' while it is actively borrowed",
        ),
        (
            "the last call of such a closure",
            "fn main() -> Int { let mut x = 1; let r = &x; let f = |n: Int| -> Int { n + *r }; let y = f(1); x = 2; x + y }",
            "",
        ),
        (
            "the receiver of a method that changes it",
            "fn main() -> Int { let mut p = P { x: 1, y: 2 }; p.plus(&p); p.x }",
            "E1263 cannot take mutable borrow of 'p' because it is already borrowed",
        ),
        (
            "the end of a scope",
            "fn main() -> Int { let a = 1; let mut r = &a; if a > 0 { let b = 2; r = &b; } else { () }; *r }",
            "E1334 'b' goes out of scope while a reference to it is still in use",
        ),
        (
            "the value of a block",
            "fn main() -> Int { let r = { let b = 2; &b }; *r }",
            "E1334 'b' goes out of scope while a reference to it is still in use",
        ),
    ]);
}

/// Whether a closure changes the place behind a `RefMut` depends on its body.
#[test]
fn a_closure_lends_what_its_body_needs() {
    const READ: &str = "E1264 cannot use 'r.x' while a mutable borrow is active";
    // The body of a closure without parameters, and whether it changes `*r`.
    let bodies = [
        ("a read", "r.x", false),
        ("a read of the whole value", "sum(&*r)", false),
        ("a method that reads", "r.total()", false),
        ("a `Ref` from it", "{ let q = &r.y; *q }", false),
        (
            "a read in a closure",
            "{ let g = || r.x; g() + r.y }",
            false,
        ),
        (
            "a copy that changes",
            "{ let mut q = *r; q.x = 5; q.x }",
            false,
        ),
        ("an assignment", "{ r.x = 5; 1 }", true),
        ("a compound assignment", "{ r.y += 5; 1 }", true),
        ("a new value", "{ *r = P { x: 3, y: 4 }; 1 }", true),
        ("one path", "if c { r.x } else { r.x = 5; 1 }", true),
        (
            "after a `return`",
            "{ if c { return 1; }; r.x = 5; 1 }",
            true,
        ),
        ("a call", "{ set(&mut r.y, 5); 1 }", true),
        ("the reference itself", "{ reset(r); 1 }", true),
        ("another name", "{ let q = r; q.x = 5; 1 }", true),
        ("another reference", "{ let q = &mut r.x; *q = 5; 1 }", true),
        (
            "a method that changes",
            "{ let one = P { x: 1, y: 1 }; r.plus(&one); 1 }",
            true,
        ),
        (
            "a closure two deep",
            "{ let g = || { let h = || { r.x = 5; 1 }; h() }; g() }",
            true,
        ),
    ];
    let mut cases = Vec::new();
    for (name, body, changes) in bodies {
        let start = format!("impl P {{ fn total(self) -> Int {{ self.x + self.y }} }}\nfn sum(p: Ref[P]) -> Int {{ p.x + p.y }}\nfn reset(p: RefMut[P]) -> () {{ p.x = 0; }}\nfn f(c: Bool) -> Int {{ let mut p = P {{ x: 1, y: 2 }}; let r = &mut p; let g = || -> Int {{ {body} }};");
        // A read of the place between two calls.
        let read = format!("{start} g() + r.x + g() }}");
        cases.push((name, read, if changes { READ } else { "" }));
        // A change of it always ends the borrow.
        let change = format!("{start} r.y = 3; g() }}");
        cases.push((
            name,
            change,
            "E1265 cannot assign to 'r.y' while it is actively borrowed",
        ));
        let last = format!("{start} let n = g(); r.y = n; r.x }}");
        cases.push((name, last, ""));
    }
    let others = [
        ("two closures", "let g = || r.x; let h = || r.y; g() + h() + g()", ""),
        ("one of two changes", "let g = || r.x; let h = || { r.x = 5; 1 }; h() + g()", "E1263 "),
        ("the lender", "let g = || r.x; let n = p.x; n + g()", ""),
        ("the lender while a closure changes", "let g = || { r.x = 5; 1 }; let n = p.x; n + g()", "E1264 "),
        ("an argument next to the closure", "both(r, || r.x)", "E1264 cannot take immutable borrow of 'p'"),
        ("an argument that reads", "call(|n: Int| -> Int { r.x + n }) + r.x + p.x", ""),
        ("a value that moves", "let o = open(); let mut a = open(); let q = &mut a; let g = || q.value; let b = keep(a); g()", "E1278 "),
    ];
    for (name, body, expected) in others {
        let source = format!("fn both(a: RefMut[P], f: Fn() -> Int) -> Int {{ a.x = 9; f() }}\nfn f() -> Int {{ let mut p = P {{ x: 1, y: 2 }}; let r = &mut p; {body} }}");
        cases.push((name, source, expected));
    }
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, source, expected)| (*name, &source[..], *expected))
        .collect();
    check_all(&cases);
}

#[test]
fn no_reference_gets_away_from_its_place() {
    check_all(&[
        (
            "in a field",
            "struct S { target: Ref[Int] }",
            "E1332 a reference cannot be stored in field 'target'",
        ),
        (
            "returned",
            "fn same(r: Ref[Int]) -> Ref[Int] { r }",
            "E1332 a reference cannot be returned from 'same'",
        ),
        (
            "in a struct with a type parameter",
            "struct Named[T] { value: T }\nfn f(n: Named[Ref[Int]]) -> Int { 0 }",
            "E1332 a reference cannot be stored in 'Named[Ref[Int]]'",
        ),
        (
            "in a tuple",
            "fn main() -> Int { let x = 1; let t = (&x, 2); t.1 }",
            "E1332 ",
        ),
        (
            "in an enum",
            "fn main() -> Int { let x = 1; let t = Some(&x); 0 }",
            "E1332 ",
        ),
        (
            "in a vector",
            "fn main() -> Int { let x = 1; let v = [&x]; vec.vec_len(v) }",
            "E1332 ",
        ),
        (
            "as a type argument",
            "fn id[T](x: T) -> T { x }\nfn main() -> Int { let x = 1; let r = id(&x); 0 }",
            "E1332 ",
        ),
        (
            "in a closure that is returned",
            "fn make(r: Ref[Int]) -> Fn() -> Int { let f = || -> Int { *r }; let g = f; g }",
            "E1332 a closure that captured the reference 'r' cannot be returned",
        ),
        (
            "in a closure in a vector",
            "fn main() -> Int { let x = 1; let r = &x; let v = [|| -> Int { *r }]; vec.vec_len(v) }",
            "E1332 a closure that captured the reference 'r' cannot be put into a list",
        ),
        (
            "in a closure that the called function keeps",
            "struct H { f: Fn(Int) -> Int }\nfn hold(f: Fn(Int) -> Int) -> H { H { f: f } }\nfn main() -> Int { let x = 1; let r = &x; let h = hold(|n: Int| -> Int { n + *r }); 0 }",
            "E1332 a closure that captured the reference 'r' cannot be passed to 'hold', which keeps it",
        ),
        (
            "in a closure for another thread",
            "fn main() -> Int effects { concurrency } capabilities { concurrency } { let x = 1; let r = &x; let t = spawn(|| -> Int { *r }); 0 }",
            "E1332 a closure that captured the reference 'r' cannot be passed to 'std.concurrent.spawn', which keeps it",
        ),
        (
            "in a closure for a call",
            "fn main() -> Int { let x = 1; let r = &x; call(|n: Int| -> Int { n + *r }) }",
            "",
        ),
        (
            "a call of a closure whose argument reads what the closure changes",
            "fn main() -> Int { let mut v = [1]; let m = &mut v; let f = |w: Vec[Int]| -> Int { *m = vec.push(*m, 2); vec.vec_len(w) }; f(v) }",
            "E1264 cannot use 'v' while a mutable borrow is active",
        ),
        (
            "a call of a closure with a second `RefMut` to its place",
            "fn main() -> Int { let mut n = 1; let m = &mut n; let f = |w: RefMut[Int]| -> () { *w = 5; *m = *m + 1; }; f(&mut n); n }",
            "E1263 cannot take mutable borrow of 'n' because it is already borrowed",
        ),
        (
            "a call of a closure that only reads",
            "fn main() -> Int { let n = 1; let r = &n; let f = |k: Int| -> Int { k + *r }; f(n) + f(*r) }",
            "",
        ),
        (
            "over an `await`",
            "async fn g() -> Int { 1 }\nasync fn f() -> Int { let x = 1; let r = &x; let y = await g(); *r + y }",
            "E1332 a reference cannot be held across `await`",
        ),
        (
            "before and after an `await`",
            "async fn g() -> Int { 1 }\nasync fn f() -> Int { let x = 1; let r = &x; let z = *r; let y = await g(); let s = &x; *s + y + z }",
            "",
        ),
        (
            "into an async function",
            "async fn g(r: Ref[Int]) -> Int { *r }",
            "E1332 ",
        ),
    ]);
}

#[test]
fn a_reference_only_lends_the_value() {
    check_all(&[
        (
            "write through a `Ref`",
            "fn w(r: Ref[P]) -> () { r.x = 1; }",
            "E1298 cannot assign through 'r' of reference type 'Ref[P]'",
        ),
        (
            "`&mut` through a `Ref`",
            "fn w(r: Ref[P]) -> () { set(&mut r.x, 1); }",
            "E1267 cannot take mutable borrow through 'r', which is a `Ref`",
        ),
        (
            "a method that changes the value behind a `Ref`",
            "fn w(r: Ref[P]) -> () { r.bump(); }",
            "E1266 cannot call `&mut self` method 'bump' on 'r': 'r' is a `Ref`",
        ),
        (
            "every write through a `RefMut`",
            "fn w(r: RefMut[P], v: RefMut[Vec[Int]]) -> () { r.x = 1; (*r).y = 2; r.bump(); *v = [1, 2]; v[0] = 5; (*v)[1] = 7; set(&mut r.x, 3); }",
            "",
        ),
        (
            "a value for a reference",
            "fn main() -> Int { let x = 1; read(x) }",
            "E1214 argument 1 to 'read' expected 'Ref[Int]', found 'Int'",
        ),
        (
            "a reference for a value",
            "fn f(r: Ref[Int]) -> Int { r + 1 }",
            "E1230 ",
        ),
        (
            "`&` of a value without a place",
            "fn main() -> Int { let r = &(1 + 2); 0 }",
            "E1268 ",
        ),
        (
            "a handle that is only used",
            "fn value(r: Ref[Opened]) -> Int { r.value }\nfn main() -> Int { let b = open(); let r = &b; value(r) + value(&b) + b.value }",
            "",
        ),
        (
            "a field whose type is an alias",
            "type Link = Ref[Int];\ntype Far = Link;\nstruct Keeps { r: Far }\nfn main() -> Int { 0 }",
            "E1332 a reference cannot be stored in field 'r'",
        ),
        (
            "borrows whose types are aliases",
            "type Link = Ref[Int];\ntype Way[T] = RefMut[T];\nfn main() -> Int { let mut x = 1; let a: Way[Int] = &mut x; let b: Link = &x; *a = 2; *b }",
            "E1264 cannot take immutable borrow of 'x' while a mutable borrow is active",
        ),
        (
            "a handle that is kept",
            "fn take(o: RefMut[Opened]) -> Vec[Opened] { keep(*o) }",
            "E1327 cannot move '*o': it is behind a reference, and its owner keeps it",
        ),
        (
            "a value that is kept in the same statement",
            "fn take(o: RefMut[Opened], v: RefMut[Vec[Opened]]) -> () { *v = vec.push(*v, *o); }",
            "E1327 cannot move '*o': it is behind a reference, and its owner keeps it",
        ),
        (
            "a value that is gone",
            "fn clear(m: RefMut[Vec[Opened]]) -> () { *m = []; }\nfn f(m: RefMut[Vec[Opened]]) -> Int { match vec.get(*m, 0) { Some(o) => { clear(m); o.value }, None => 0 } }",
            "E1277 use of moved value 'o.value': its owner '*m' no longer holds it",
        ),
        (
            "a field that its struct checks",
            "fn main() -> Int { let mut e = Even { n: 2 }; set(&mut e.n, 3); e.n }",
            "E1335 cannot take mutable borrow of 'e.n': 'Even' has an invariant, and a change through the reference would not check it",
        ),
        (
            "such a field behind a reference",
            "fn f(e: RefMut[Even]) -> () { set(&mut e.n, 3); }",
            "E1335 cannot take mutable borrow of 'e.n'",
        ),
        (
            "a part of such a field",
            "fn f(o: RefMut[Outer]) -> () { set(&mut o.even.n, 3); }",
            "E1335 cannot take mutable borrow of 'o.even.n'",
        ),
        (
            "the number of a handle",
            "fn f(o: FileHandle) -> Int { read(&o.handle) }",
            "E2102 field 'FileHandle.handle' belongs to `std`, and a program cannot use it",
        ),
        (
            "the number of a lock",
            "fn f(m: RefMut[Mutex[Int]]) -> () { set(&mut m.handle, 2); }",
            "E2102 field 'Mutex.handle' belongs to `std`, and a program cannot use it",
        ),
        (
            "the length of a vector",
            "fn f(v: RefMut[Vec[Int]]) -> () { set(&mut v.len, 2); }",
            "E2102 a program cannot change 'v.len': the length of a `Vec` belongs to `std`",
        ),
        (
            "a method on the length of a vector",
            "trait Reset[T] { fn reset(&mut self) -> (); }\nimpl Reset[Int] { fn reset(&mut self) -> () { self = 0; } }\nfn f(v: RefMut[Vec[Int]]) -> () { v.len.reset(); }",
            "E2102 a program cannot change 'v.len': the length of a `Vec` belongs to `std`",
        ),
        (
            "the length of a vector that is only read",
            "fn f(v: Ref[Vec[Int]]) -> Int { let n = v.len; read(&n) + read(&v.len) }",
            "",
        ),
        (
            "a whole struct with an invariant",
            "fn w(e: RefMut[Even]) -> () { e.n = 4; }\nfn main() -> Int { let mut o = Outer { even: Even { n: 2 } }; w(&mut o.even); let r = &o.even.n; *r }",
            "",
        ),
    ]);
}

/// A parameter has no `let` that could become a `let mut`, so the help must not
/// say so. The texts were wrong until the test with AI agents (3.17).
#[test]
fn the_help_for_a_parameter_names_what_works() {
    let change = "to change the value of the caller, declare the parameter as `p: RefMut[P]` and pass `&mut` of a place; for a change that stays in this function, start it with `let mut p = p;`";
    let read = "`*` reads the value behind a reference: `*name`";
    let lend =
        "a function that changes the value of its caller has a parameter of the type `RefMut[T]`";
    let cases: &[(&str, &str, &[&str])] = &[
        ("fn f(p: P) -> () { p.x = 2; }", "E1266", &[change]),
        (
            "fn f(p: P) -> () { p = P { x: 1, y: 1 }; }",
            "E1266",
            &[change],
        ),
        ("fn f(p: P) -> () { p.bump(); }", "E1266", &[change]),
        ("fn f(p: P) -> () { set(&mut p.x, 2); }", "E1267", &[change]),
        (
            "fn f() -> () { let p = P { x: 1, y: 1 }; p.x = 2; }",
            "E1266",
            &["use `let mut` for bindings that are reassigned"],
        ),
        (
            "fn f() -> () { let p = P { x: 1, y: 1 }; set(&mut p.x, 2); }",
            "E1267",
            &["declare `p` as `let mut p`"],
        ),
        (
            "fn g(p: P) -> Int { p.x } fn f(p: RefMut[P]) -> Int { g(p) }",
            "E1214",
            &[read, lend],
        ),
        (
            "fn g(p: P) -> Int { p.x } fn f(p: Ref[P]) -> Int { g(p) }",
            "E1214",
            &[read],
        ),
        // Both ways of the help.
        (
            "fn f(p: RefMut[P]) -> () { p.x = 2; } fn g(p: P) -> P { let mut p = p; f(&mut p); p }",
            "",
            &[],
        ),
    ];
    for (source, code, help) in cases {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("main.aic");
        fs::write(
            &path,
            format!("{PRELUDE}{source}\nfn main() -> Int {{ 0 }}\n"),
        )
        .expect("write source");
        let front = run_on_compiler_stack("references", || run_frontend(&path))
            .expect("compiler thread")
            .expect("frontend");
        let errors = front.diagnostics.iter();
        let mut errors = errors.filter(|found| matches!(found.severity, Severity::Error));
        let found = errors.next();
        assert!(errors.next().is_none(), "more than one error for {source}");
        assert_eq!(found.map_or("", |found| &found.code), *code, "{source}");
        let found = found.map(|found| &found.help[..]).unwrap_or_default();
        assert_eq!(found, *help, "{source}");
    }
}

/// The place behind a reference is empty only inside of the statement that
/// gives it a new value.
#[test]
fn a_statement_can_use_up_the_value_that_it_replaces() {
    const LEAVES: &str = "E1327 cannot move '*r': it is behind a reference, and the code can leave the statement before '*r' has a new value [";
    const GONE: &str = "E1277 use of moved value '*r' [*r: value moved here";
    // A name, the code after `*r = `, and the error or the place where the code
    // leaves the statement.
    let statements = [
        ("a call", "next(*r)", ""),
        ("nested calls", "next(next(*r))", ""),
        ("one branch", "if c { next(*r) } else { open() }", ""),
        ("a name for it", "{ let old = *r; next(old) }", ""),
        (
            "a statement inside",
            "{ let old = *r; *r = open(); *r = next(*r); old }",
            "",
        ),
        (
            "a loop inside",
            "{ let old = *r; loop { if c { break; }; }; old }",
            "",
        ),
        (
            "a closure that returns",
            "{ let old = *r; let f = |n: Int| -> Int { if c { return n; }; 2 }; f(1); old }",
            "",
        ),
        (
            "the last value before a panic",
            "{ let old = *r; if c { panic(\"stop\") }; old }",
            "",
        ),
        (
            "`return`",
            "{ let old = *r; if c { return Ok(1); }; old }",
            "at return Ok(1);",
        ),
        ("`?`", "with(*r, fail()?)", "at fail()?"),
        (
            "`break`",
            "{ let old = *r; if c { break; }; old }",
            "at break",
        ),
        (
            "`continue`",
            "{ let old = *r; if c { continue; }; old }",
            "at continue",
        ),
        (
            "`break` of an outer loop",
            "{ let old = *r; loop { if c { break 'all; }; break; }; old }",
            "at break 'all",
        ),
        ("two uses", "first(*r, *r)", GONE),
        (
            "a read",
            "with(*r, r.value)",
            "E1277 use of moved value 'r.value' [*r: value moved here, into 'with'",
        ),
        ("a reference", "with(*r, size(&*r))", GONE),
        (
            "a move in a loop",
            "{ let mut old = open(); for i in 0..2 { old = *r; }; old }",
            GONE,
        ),
        (
            "the reference itself",
            "{ let old = *r; change(r); old }",
            GONE,
        ),
        (
            "a closure that reads",
            "{ let old = *r; let f = |n: Int| r.value + n; f(1); old }",
            GONE,
        ),
        (
            "a closure that changes",
            "{ let old = *r; let f = |n: Int| -> Int { change(r); n }; f(1); old }",
            GONE,
        ),
        (
            "the lender",
            "{ let old = *r; size(&a); old }",
            "E1264 cannot take immutable borrow of 'a' while a mutable borrow is active",
        ),
        (
            "a closure that moves it",
            "{ let f = || -> Opened { next(*r) }; f() }",
            "E1327 cannot move '*r': it is behind a reference, and its owner keeps it",
        ),
    ];
    let helpers = "fn next(o: Opened) -> Opened { o }\nfn with(o: Opened, n: Int) -> Opened { let mut p = o; p.value = n; p }\nfn first(a: Opened, b: Opened) -> Opened { let kept = [b]; a }\nfn size(o: Ref[Opened]) -> Int { o.value }\nfn change(o: RefMut[Opened]) -> () { *o = next(*o); }\nfn fail() -> Result[Int, Int] { Err(1) }\n";
    let programs = statements.map(|(name, value, error)| {
        let effects = if value.contains("panic") { "effects { panic } " } else { "" };
        let source = format!("{helpers}fn run(c: Bool) -> Result[Int, Int] {effects}{{ let mut a = open(); let r = &mut a; 'all: while c {{ *r = {value}; }}; Ok(a.value) }}");
        let error = match error.strip_prefix("at ") {
            Some(at) => format!("{LEAVES}{at}: the code can leave the statement here]"),
            None => error.to_string(),
        };
        (name, source, error)
    });
    let programs = programs.each_ref();
    check_all(&programs.map(|(name, source, error)| (*name, source.as_str(), error.as_str())));

    let parts = "struct Two { a: Opened, b: Opened, n: Int }\nstruct Closes { o: Opened }\ntrait Drop[T] { fn drop(self: T) -> (); }\nimpl Drop[Closes] { fn drop(self: Closes) -> () { () } }\nfn next(o: Opened) -> Opened { o }\nfn with(o: Opened, n: Int) -> Opened { let mut p = o; p.value = n; p }\nfn count(t: RefMut[Two]) -> Int { t.n }\n";
    let cases = [
        ("a field", "fn f(t: RefMut[Two]) -> () { t.a = next(t.a); t.b = with(t.b, t.a.value + t.n); }", ""),
        ("parts of the place", "fn f(t: RefMut[Two]) -> () { *t = Two { a: t.b, b: next(t.a), n: t.n + 1 }; }", ""),
        ("a payload", "fn f(o: RefMut[Option[Opened]]) -> () { *o = match *o { Some(x) => Some(next(x)), None => Some(open()) }; }", ""),
        ("items of a loop", "fn f(v: RefMut[Vec[Opened]]) -> () { *v = { let mut out: Vec[Opened] = []; for x in *v { out = vec.push(out, next(x)); }; out }; }", ""),
        ("the contents of a box", "fn f(b: RefMut[Box[Opened]]) -> () { **b = next(**b); *b = box.new_box(next(**b)); }", ""),
        ("another part", "fn f(t: RefMut[Two]) -> () { t.a = next(t.b); }", "E1327 cannot move 't.b': it is behind a reference, and its owner keeps it"),
        ("one part twice", "fn f(t: RefMut[Two]) -> () { *t = Two { a: t.a, b: t.a, n: 1 }; }", "E1277 use of moved value 't.a'"),
        ("a call with the rest", "fn f(t: RefMut[Two]) -> () { t.a = { let old = t.a; let n = count(t); with(old, n) }; }", "E1277 use of moved value '*t': 't.a' was moved out of it"),
        ("a part that stays empty", "fn f(t: RefMut[Two], c: Bool) -> () { *t = { let a = t.a; if c { return (); }; Two { a: a, b: open(), n: 1 } }; }", "E1327 cannot move 't.a': it is behind a reference, and the code can leave the statement before 't.a' has a new value"),
        ("a reference that changes its place too early", "fn f(a: RefMut[Two], b: RefMut[Two]) -> () { let mut t = a; t.a = { let x = next(t.a); t = b; x }; }", "E1327 cannot move 't.a': it is behind a reference, and 't' refers to another place before 't.a' has a new value"),
        ("a reference that changes its place in time", "fn f(a: RefMut[Two], b: RefMut[Two]) -> () { let mut t = a; t.a = { t = b; next(t.a) }; t = a; t.b = next(t.b); }", ""),
        ("another reference to the place", "fn f(a: RefMut[Two], b: RefMut[Two]) -> () { let mut t = b; a.a = { t = a; let x = next(a.a); t = b; x }; }", ""),
        ("a type parameter behind a reference that changes its place", "fn f[T](a: RefMut[T], b: RefMut[T]) -> () { let mut t = a; *t = { let x = *t; t = b; x }; }\nfn main() -> Int { let mut n = 1; let mut m = 2; f(&mut n, &mut m); n }", ""),
        ("a part that `drop` needs", "fn f(c: RefMut[Closes]) -> () { c.o = next(c.o); }", "E1327 cannot move 'c.o' out of '*c': type 'Closes' has a `drop` method, which needs the whole value"),
        ("an element", "fn f(v: RefMut[Vec[Opened]]) -> () { v[0] = next(v[0]); }", "E1327 "),
        ("a type parameter", "fn f[T](v: RefMut[Vec[T]], x: T) -> () { *v = vec.push(*v, x); }\nfn g(v: RefMut[Vec[Opened]]) -> () { f(v, open()); }", ""),
        ("a type parameter that stays empty", "fn f[T](p: RefMut[T], c: Bool) -> () { *p = { let old = *p; if c { return (); }; old }; }\nfn main() -> Int { let mut n = 1; f(&mut n, true); n }", ""),
        ("the same for a value with one owner", "fn f[T](p: RefMut[T], c: Bool) -> () { *p = { let old = *p; if c { return (); }; old }; }\nfn main() -> Int { let mut o = open(); f(&mut o, true); o.value }", "E1328 'f' copies values of its type parameter 'T'"),
    ];
    let programs = cases.map(|(name, source, error)| (name, format!("{parts}{source}"), error));
    let programs = programs.each_ref();
    check_all(&programs.map(|(name, source, error)| (*name, source.as_str(), *error)));
}

#[test]
fn an_argument_does_not_overlap_with_what_the_call_changes() {
    check_all(&[
        (
            "a `Ref` to the same place",
            "fn main() -> Int { let mut x = 1; add(&mut x, &x); x }",
            "E1264 cannot take immutable borrow of 'x' while a mutable borrow is active",
        ),
        (
            "a `RefMut` to the same place",
            "fn main() -> Int { let mut x = 1; swap(&mut x, &mut x); x }",
            "E1263 cannot take mutable borrow of 'x' because it is already borrowed",
        ),
        (
            "the same reference twice",
            "fn f(r: RefMut[Int]) -> () { swap(r, r); }",
            "E1263 ",
        ),
        (
            "places that do not overlap",
            "fn main() -> Int { let mut p = P { x: 1, y: 2 }; swap(&mut p.x, &mut p.y); p.x }",
            "",
        ),
        (
            "a part of the value",
            "fn main() -> Int { let mut n = ann(); rename(&mut n, n.name); 0 }",
            "E1333 argument 'n.name' overlaps with a `RefMut` argument of the same call [&mut n: the call can change 'n' through this reference]",
        ),
        (
            "a part of the value, in a branch",
            "fn f(c: Bool) -> () { let mut n = ann(); rename(&mut n, if c { n.name } else { \"b\" }); }",
            "E1333 argument 'n.name' overlaps",
        ),
        (
            "a part of the value behind the reference",
            "fn f(n: RefMut[N]) -> () { rename(n, n.name); }",
            "E1333 argument 'n.name' overlaps",
        ),
        (
            "a value of a type parameter",
            "fn put[T](r: RefMut[T], v: T) -> () { *r = v; }\nfn f[T](v: T) -> () { let mut x = v; put(&mut x, x); }",
            "E1333 argument 'x' overlaps",
        ),
        (
            "a copied number and a computed value",
            "fn grow(v: RefMut[Vec[Int]], n: Int) -> () { *v = vec.push(*v, n); }\nfn f(r: RefMut[Int]) -> () { set(r, *r + 1); set(r, read(&*r)); }\nfn main() -> Int { let mut x = 1; set(&mut x, x); let mut v = [1]; grow(&mut v, vec.vec_len(v)); let r = &mut x; set(r, *r); 0 }",
            "",
        ),
        (
            "an assignment in a later argument",
            "fn main() -> Int { let mut x = 1; set(&mut x, { x = 3; 1 }); x }",
            "E1265 cannot assign to 'x' while it is actively borrowed",
        ),
        (
            "a box that is copied after the borrow",
            "fn pair(r: RefMut[Int], b: Box[Int]) -> () { *r = 5; }\nfn id(b: Box[Int]) -> Box[Int] { b }\nfn main() -> Int { let mut b = box.new_box(1); let r = &mut *b; pair(r, id(b)); *b }",
            "E1264 cannot use 'b' while a mutable borrow is active",
        ),
    ]);
}

#[test]
fn an_element_of_a_vector_is_a_place() {
    check_all(&[
        (
            "elements, their parts and their methods",
            "fn main() -> Int { let mut v = [P { x: 1, y: 2 }, P { x: 3, y: 4 }]; swap(&mut v[0].x, &mut v[0].y); v[v[0].x - 2].bump(); set(&mut v[1].y, v[0].x); read(&v[1].x) }",
            "",
        ),
        (
            "an element behind a reference, also in a closure",
            "fn f(v: RefMut[Vec[Int]]) -> Int { set(&mut v[0], 5); call(|n: Int| -> Int { set(&mut v[0], n); n }) }\nfn g(v: Ref[Vec[Int]]) -> Int { read(&v[0]) }",
            "",
        ),
        (
            "a borrow that ended",
            "fn main() -> Int { let mut v = [1, 2]; let r = &mut v[0]; *r = 5; v[1] = 7; v = vec.push(v, 1); v[0] }",
            "",
        ),
        (
            "an element of a binding that is not `mut`",
            "fn main() -> Int { let v = [1]; set(&mut v[0], 5); 0 }",
            "E1267 cannot take mutable borrow of immutable binding 'v'",
        ),
        (
            "an element behind a `Ref`",
            "fn f(v: Ref[Vec[Int]]) -> () { set(&mut v[0], 5); }",
            "E1267 ",
        ),
        (
            "a method that changes an element of a binding that is not `mut`",
            "fn main() -> Int { let v = [P { x: 1, y: 2 }]; v[0].bump(); 0 }",
            "E1266 ",
        ),
        (
            "an element of a computed vector",
            "fn main() -> Int { read(&vec.push([1], 2)[0]) }",
            "E1268 borrow target must be a local variable, a field path or an element of a Vec",
        ),
        (
            "a character of a string",
            "fn main() -> Int { let s = \"abc\"; let r: Ref[String] = &s[0]; 0 }",
            "E1268 ",
        ),
        (
            "two elements of one vector",
            "fn main() -> Int { let mut v = [1, 2]; swap(&mut v[0], &mut v[1]); v[0] }",
            "E1263 cannot take mutable borrow of 'v[index]' because it is already borrowed",
        ),
        (
            "an element and its vector",
            "fn f(a: RefMut[Int], v: Ref[Vec[Int]]) -> () { *a = vec.vec_len(*v); }\nfn main() -> Int { let mut v = [1, 2]; f(&mut v[0], &v); v[0] }",
            "E1264 cannot take immutable borrow of 'v' while a mutable borrow is active",
        ),
        (
            "an assignment to another element",
            "fn main() -> Int { let mut v = [1, 2]; let r = &v[0]; v[1] = 7; *r }",
            "E1265 cannot assign to 'v[index]' while it is actively borrowed",
        ),
        (
            "an assignment to another field of an element",
            "fn main() -> Int { let mut v = [P { x: 1, y: 2 }]; let r = &mut v[0].x; v[0].y = 7; *r = 3; v[0].y }",
            "",
        ),
        (
            "another field of another element",
            "fn main() -> Int { let mut v = [P { x: 1, y: 2 }]; let r = &v[0].x; set(&mut v[0].y, 7); *r }",
            "E1263 ",
        ),
        (
            "a value with one owner in an element",
            "fn f(v: RefMut[Vec[Opened]]) -> () { let r = &mut v[0]; keep(*r); }",
            "E1327 cannot move 'v[index]': it is behind a reference, and its owner keeps it",
        ),
        (
            "a value with one owner in an element of a local vector",
            "fn main() -> Int { let mut v = [open()]; let r = &mut v[0]; let kept = keep(*r); vec.vec_len(kept) }",
            "E1327 cannot move '*r': it belongs to 'v', which keeps it",
        ),
        (
            "a method that changes an element while a name of it is used",
            "struct Bag { items: Vec[Opened] }\nimpl Bag { fn clear(&mut self) -> () { self.items = []; } }\nfn main() -> Int { let mut v = [Bag { items: [open()] }]; let first = v[0].items; v[0].clear(); vec.vec_len(first) }",
            "E1277 ",
        ),
        (
            "an element of a struct with an `invariant`",
            "struct Sized { v: Vec[Int], n: Int } invariant n > 0\nfn main() -> Int { let mut s = Sized { v: [1], n: 1 }; set(&mut s.v[0], 5); s.n }",
            "E1335 ",
        ),
        (
            "a change in a closure",
            "fn main() -> Int { let mut v = [P { x: 1, y: 2 }]; call(|n: Int| -> Int { v[0].bump(); n }) }",
            "E1289 ",
        ),
        (
            "a vector that ends before the reference",
            "fn main() -> Int { let r = { let v = [1]; &v[0] }; *r }",
            "E1334 ",
        ),
        (
            "a new reference in each turn of a loop that changes the vector",
            "fn main() -> Int { let mut v = [1]; for i in 0..3 { let r = &v[i]; v = vec.push(v, *r + 1); let q = &mut v[0]; *q = i; }; for x in v { let r = &mut v[0]; *r = x; }; v[0] }",
            "",
        ),
        (
            "a reference that is used after the vector grew in the loop",
            "fn main() -> Int { let mut v = [1]; let mut n = 0; for i in 0..3 { let r = &v[i]; v = vec.push(v, 1); n = n + *r; }; n }",
            "E1265 cannot assign to 'v' while it is actively borrowed",
        ),
        (
            "a reference that is used in the next turn, after the vector grew",
            "fn main() -> Int { let mut v = [1]; let r = &v[0]; let mut n = 0; for i in 0..3 { n = n + *r; v = vec.push(v, n); }; n }",
            "E1265 cannot assign to 'v' while it is actively borrowed",
        ),
        (
            "a vector with one owner that moves away from under the reference",
            "fn hold(v: Vec[Opened]) -> Vec[Vec[Opened]] { [v] }\nfn main() -> Int { let v = [open()]; let r = &v[0]; let w = hold(v); r.value }",
            "E1278 ",
        ),
        (
            "two elements of a vector in a box",
            "fn main() -> Int { let mut b = box.new_box([1, 2]); swap(&mut (*b)[0], &mut (*b)[1]); 0 }",
            "E1263 cannot take mutable borrow of '(*b)[index]' because it is already borrowed",
        ),
        (
            "an element in a box of a binding that is not `mut`",
            "fn main() -> Int { let b = box.new_box([1, 2]); set(&mut (*b)[0], 1); 0 }",
            "E1267 ",
        ),
        (
            "a new box while an element of the old one is lent",
            "fn main() -> Int { let mut b = box.new_box([1]); let r = &(*b)[0]; b = box.new_box([3]); *r }",
            "E1265 cannot assign to 'b' while it is actively borrowed",
        ),
        (
            "a value of a map in an element",
            "fn main() -> Int { let m: Map[String, Int] = map.new_map(); let v = [m]; read(&v[0][\"a\"]) }",
            "E1268 ",
        ),
        (
            "the number of a handle in an element",
            "fn f(v: Vec[FileHandle]) -> Int { read(&v[0].handle) }",
            "E2102 field 'FileHandle.handle' belongs to `std`",
        ),
        (
            "a part of an element with an `invariant`",
            "fn main() -> Int { let mut v = [Even { n: 2 }]; set(&mut v[0].n, 3); 0 }",
            "E1335 ",
        ),
    ]);
}

#[test]
fn an_item_of_a_loop_is_not_a_place_that_changes() {
    let body = |line: &str| {
        format!(
            "fn main() -> Int {{ let all = [P {{ x: 1, y: 2 }}]; for p in all {{ {line} }}; 0 }}"
        )
    };
    for (line, code) in [
        ("p.x = 2;", "E1266"),
        ("p.bump();", "E1266"),
        ("set(&mut p.x, 2);", "E1267"),
    ] {
        let found = errors(&body(line));
        assert!(
            matches!(found.as_slice(), [error] if error.starts_with(code)),
            "{line}: {found:#?}"
        );
    }
    assert!(errors(&body("let mut p = p; p.x = 2; p.bump(); set(&mut p.x, 2);")).is_empty());
}

fn aic_run(source: &str, args: &[&str]) -> Output {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    fs::write(&file, source).expect("write source");
    Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .arg("--check-leaks")
        .arg("--")
        .args(args)
        .env("LIYANA_LEAK_STATS", "1")
        .output()
        .expect("run aic")
}

fn run(source: &str, args: &[&str]) -> (Vec<String>, String) {
    let output = aic_run(source, args);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert_eq!(output.status.code(), Some(0), "{stdout}\n{stderr}");
    (stdout.lines().map(str::to_string).collect(), stderr)
}

const PROGRAM: &str = r#"
import std.box;
import std.io;
import std.map;
import std.string;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct D { id: Int }
impl Drop[D] {
    fn drop(self: D) -> () effects { io } capabilities { io } { println_str(f"drop {self.id}"); }
}
struct P { x: Int, y: Int }
struct User { name: String, tags: Vec[String], pos: P }
fn text(n: Int) -> String { f"text{n}" }
fn user(n: Int) -> User { User { name: text(n), tags: [text(n + 1), text(n + 2)], pos: P { x: n, y: n } } }
fn set(r: RefMut[Int], v: Int) -> () { *r = v; }
fn read(r: Ref[Int]) -> Int { *r }
fn say(s: String) -> () effects { io } capabilities { io } { println_str(s); }
"#;

fn assert_output(body: &str, expected: &[&str]) {
    let (lines, stderr) = run(&format!("{PROGRAM}{body}"), &[]);
    assert_eq!(lines, expected, "{stderr}");
}

#[test]
fn a_function_changes_the_value_of_its_caller_and_no_copy() {
    assert_output(
        r#"
struct Room { user: User, seat: Box[P] }
fn grow(v: RefMut[Vec[Int]]) -> () { *v = vec.push(*v, 2); *v = vec.push(*v, 3); v[0] = 9; }
fn label(v: RefMut[Vec[String]]) -> () { *v = vec.push(*v, text(7)); v[0] = text(9); }
fn rename(u: RefMut[User], n: String) -> () { u.name = n; }
fn replace(u: RefMut[User], v: User) -> () { *u = v; }
fn shift(p: RefMut[P]) -> () { p.x = p.x + 10; }
fn deep(r: RefMut[Room]) -> () { shift(&mut r.user.pos); (*r.seat).x = 4; rename(&mut r.user, "deep"); }
fn first(t: RefMut[(Int, String)]) -> () { t.0 = 4; }
fn take(o: RefMut[Option[String]]) -> Option[String] { let old = *o; *o = None(); old }
fn swap[T](a: RefMut[T], b: RefMut[T]) -> () { let t = *a; *a = *b; *b = t; }
fn numbers(a: RefMut[Float], b: RefMut[Bool], s: RefMut[String]) -> () { *a = 2.5; *b = true; *s = f"{*s}!"; }
impl P { fn bump(&mut self) -> () { self.x += 1; } fn sum(self: P) -> Int { self.x + self.y } }
fn bumped(p: RefMut[P]) -> Int { p.bump(); p.sum() }

fn main() -> Int effects { io } capabilities { io } {
    let mut v = [1];
    let old = v;
    grow(&mut v);
    say(f"{vec.vec_len(v)} {v[0]} {vec.vec_len(old)} {old[0]}");

    let mut w = [text(0)];
    let kept = w;
    let element = w[0];
    label(&mut w);
    say(f"{vec.vec_len(w)} {w[0]} {kept[0]} {element}");

    let mut u = user(1);
    let before = u;
    let name = u.name;
    rename(&mut u, "new");
    say(f"{u.name} {before.name} {name}");
    replace(&mut u, user(5));
    say(f"{u.name} {u.tags[0]} {before.name} {before.tags[0]}");

    let mut room = Room { user: u, seat: box.new_box(P { x: 1, y: 2 }) };
    let copy = room;
    deep(&mut room);
    say(f"{room.user.name} {room.user.pos.x} {(*room.seat).x}");
    say(f"{copy.user.name} {copy.user.pos.x} {(*copy.seat).x}");

    let mut t = (1, text(1));
    first(&mut t);
    say(f"{t.0} {t.1}");
    let mut o = Some(text(1));
    let taken = match take(&mut o) { Some(s) => s, None => "none" };
    let left = match o { Some(s) => s, None => "none" };
    say(f"{taken} {left}");

    let mut x = 1;
    let mut y = 2;
    swap(&mut x, &mut y);
    let mut a = text(1);
    let mut b = text(2);
    swap(&mut a, &mut b);
    say(f"{x} {y} {a} {b}");
    let mut f = 1.0;
    let mut c = false;
    numbers(&mut f, &mut c, &mut a);
    say(f"{f} {c} {a}");
    let mut p = P { x: 5, y: 5 };
    say(f"{bumped(&mut p)} {bumped(&mut p)} {p.x}");
    let r = &mut x;
    while *r < 10 { *r += 3; };
    say(f"{x}");
    0
}
"#,
        &[
            "3 9 1 1",
            "2 text9 text0 text0",
            "new text1 text1",
            "text5 text6 text1 text2",
            "deep 15 4",
            "text5 5 1",
            "4 text1",
            "text1 none",
            "2 1 text2 text1",
            "2.5 true text2!",
            "11 12 7",
            "11",
        ],
    );
}

#[test]
fn a_reference_names_its_place_in_every_expression() {
    assert_output(
        r#"
const ANSWER: Int = 42;
enum Shape { Dot, Line(P), Named(String) }
struct Link { value: Int, next: Option[Box[Link]] }
fn describe(s: Ref[Shape]) -> String {
    match s { Named(n) => n, Line(p) => f"{p.x + p.y}", Dot => "dot" }
}
fn pick(c: Bool) -> String { let a = user(1); let b = user(2); let r = if c { &a } else { &b }; r.name }
fn joined(v: Ref[Vec[String]]) -> String { let mut all = ""; for s in *v { all = f"{all}{s},"; }; all }
fn down(r: Ref[Int], n: Int) -> Int { if n == 0 { *r } else { let next = *r + n; down(&next, n - 1) } }
fn count(r: RefMut[Int], n: Int) -> Int { if n == 0 { *r } else { *r = *r + 1; count(r, n - 1) } }
fn twice[effect E](f: Fn(Int) -> () effects { E }) -> () effects { E } { f(1); f(2); }
fn length(l: Ref[Link]) -> Int { match l.next { Some(n) => 1 + length(&*n), None => 1 } }
fn chain(n: Int) -> Link { Link { value: n, next: if n == 0 { None() } else { Some(box.new_box(chain(n - 1))) } } }
fn unit(r: Ref[()]) -> Int { *r; 1 }
fn apply(f: Ref[Fn(Int) -> Int]) -> Int { let g = *f; g(2) + (*f)(2) }
fn found(u: Ref[User]) -> Result[String, Int] { Ok(u.name) }
fn asked(u: Ref[User]) -> Result[Int, Int] { let n = found(u)?; Ok(len(n)) }
async fn five() -> Int { 5 }
async fn later() -> String {
    let mut x = 1;
    let r = &mut x;
    *r = 0;
    let u = user(1);
    let n = await five();
    let q = &mut x;
    *q = n + 1;
    let s = &u;
    f"{x} {s.name}"
}

async fn main() -> Int effects { io } capabilities { io } {
    let shapes = (Named(text(4)), Line(P { x: 1, y: 2 }), Dot());
    say(f"{describe(&shapes.0)} {describe(&shapes.1)} {describe(&shapes.2)}");
    say(f"{pick(true)} {pick(false)}");
    let a = user(1);
    let b = user(2);
    let r = loop { break &a; };
    let mut q = r;
    let n = q.name;
    q = &b;
    say(f"{n} {q.name} {joined(&a.tags)}");
    let zero = 0;
    let mut total = 0;
    say(f"{down(&zero, 10)} {count(&mut total, 100000)} {total}");
    let m = &mut total;
    twice(|n: Int| -> () { *m = n; });
    let k = 10;
    let add = |n: Int| -> Int { n + k };
    say(f"{total} {apply(&add)}");
    let nothing = ();
    let links = chain(3);
    say(f"{read(&ANSWER)} {length(&links)} {unit(&nothing)}");
    let size = match asked(&a) { Ok(n) => n, Err(e) => e };
    say(f"{size} {await later()}");
    0
}
"#,
        &[
            "text4 3 dot",
            "text1 text2",
            "text1 text2 text2,text3,",
            "55 100000 100000",
            "2 24",
            "42 4 1",
            "5 6 text1",
        ],
    );
}

/// The last use of the lender hands its storage over while such a closure
/// still reads it.
#[test]
fn a_closure_that_only_reads_sees_the_value_of_its_place() {
    assert_output(
        r#"
fn counted() -> Int {
    let mut list = [1, 2];
    let r = &mut list;
    let count = || r.len;
    let moved = list;
    count() + moved[1]
}

fn main() -> Int effects { io } capabilities { io } {
    let mut u = user(1);
    let r = &mut u;
    let name = || r.name;
    let tags = || { let inner = || r.tags.len; inner() + r.pos.x };
    say(f"{name()} {r.pos.y} {tags()}");
    r.name = "new";
    r.tags = vec.push(r.tags, text(4));
    let again = || f"{r.name} {r.tags.len}";
    say(f"{again()} {r.name}");

    let mut words = [text(1), text(2)];
    let w = &mut words;
    let first = || w[0];
    let mut other = words;
    other = vec.push(other, text(3));
    other[0] = "x";
    say(f"{first()} {other[0]} {other.len} {counted()}");

    let mut m: Map[String, Int] = map.new_map();
    let q = &mut m;
    for i in 0..3 {
        let size = || map.size(*q);
        let n = size() + map.size(*q);
        *q = map.insert(*q, text(n), i);
    };
    say(f"{map.size(m)}");

    let mut d = D { id: 5 };
    let e = &mut d;
    let id = || e.id;
    say(f"{id() + e.id}");
    *e = D { id: 6 };
    0
}
"#,
        &[
            "text1 1 3",
            "new 3 new",
            "text1 x 3 4",
            "3",
            "10",
            "drop 5",
            "drop 6",
        ],
    );
}

#[test]
fn the_owner_releases_what_a_reference_names() {
    assert_output(
        r#"
struct W { d: D, n: Int }
fn swap_in(w: RefMut[W], d: D) -> () effects { io } capabilities { io } { w.d = d; }
fn put(d: RefMut[D], v: D) -> () effects { io } capabilities { io } { *d = v; }
fn id(d: Ref[D]) -> Int { d.id }
fn note(m: RefMut[Map[String, Int]], k: String, v: Int) -> () effects { io } capabilities { io } { map.insert(*m, k, v); }
fn reset(m: RefMut[Map[String, Int]]) -> () effects { io } capabilities { io } { *m = map.new_map(); }
fn early(u: RefMut[User], c: Bool) -> Int { let n = u.name; if c { return len(n); } else { () }; u.name = "x"; 4 }

fn main() -> Int effects { io } capabilities { io } {
    let mut w = W { d: D { id: 1 }, n: 0 };
    swap_in(&mut w, D { id: 2 });
    let mut d = D { id: 3 };
    put(&mut d, D { id: 4 });
    say(f"{id(&w.d)} {id(&d)}");
    let mut m: Map[String, Int] = map.new_map();
    note(&mut m, "a", 1);
    note(&mut m, "b", 5);
    let size = map.size(m);
    reset(&mut m);
    say(f"{size} {map.size(m)}");
    let mut u = user(1);
    say(f"{early(&mut u, true)} {u.name}");
    let v = user(2);
    let r = &v;
    let n = r.name;
    say(r.tags[0]);
    let moved = v;
    say(f"{n} {moved.name}");
    0
}
"#,
        &[
            "drop 1",
            "drop 3",
            "2 4",
            "2 0",
            "5 text1",
            "text3",
            "text2 text2",
            "drop 4",
            "drop 2",
        ],
    );
}

#[test]
fn a_replaced_value_moves_into_the_new_one_and_ends_once() {
    let body = r#"
struct Two { a: D, b: D, m: Map[String, Int], n: Int }
enum Chain { End, Link(D, Box[Chain]) }
fn up(d: D) -> D { let mut e = d; e.id = e.id + 1; e }
fn add(d: D, n: Int) -> D { let mut e = d; e.id = e.id + n; e }
fn put(m: RefMut[Map[String, Int]], k: String, v: Int) -> () { *m = map.insert(*m, k, v); }
fn append[T](v: RefMut[Vec[T]], x: T) -> () { *v = vec.push(*v, x); }
fn replace[T](r: RefMut[T], x: T) -> T { let mut old = x; *r = { let t = old; old = *r; t }; old }
fn turn(t: RefMut[Two]) -> () { t.m = map.insert(t.m, "n", t.n); *t = Two { a: up(t.b), b: t.a, m: t.m, n: t.n + 1 }; }
fn work(s: RefMut[Option[D]]) -> () effects { io } capabilities { io } { *s = match *s { Some(d) => if d.id > 21 { None() } else { Some(up(d)) }, None => Some(D { id: 30 }) }; }
fn cut(c: RefMut[Chain]) -> () effects { io } capabilities { io } { *c = match *c { End => End(), Link(_, rest) => *rest }; }
fn size(c: Ref[Chain]) -> Int { match *c { End => 0, Link(_, rest) => 1 + size(&*rest) } }
fn fail(n: Int) -> Int effects { panic } { if n > 0 { panic("stop") } else { n } }
fn later(d: RefMut[D], n: Int) -> () effects { panic } { *d = { let mut e = *d; e.id = e.id + fail(n); e }; }
fn inner(t: RefMut[Two], n: Int) -> () effects { panic } { *t = Two { a: t.b, b: add(t.a, fail(n)), m: t.m, n: 0 }; }
fn payload(s: RefMut[Option[D]], n: Int) -> () effects { panic } { *s = match *s { Some(d) => { let e = d; Some(add(e, fail(n))) }, None => None() }; }
fn two(n: Int) -> Two { let m: Map[String, Int] = map.new_map(); Two { a: D { id: n }, b: D { id: n + 1 }, m: m, n: 5 } }

fn values() -> () effects { io } capabilities { io } {
    let mut m: Map[String, Int] = map.new_map();
    put(&mut m, "a", 1); put(&mut m, "b", 2);
    let r = &mut m;
    for i in 0..3 { *r = map.insert(map.insert(*r, f"x{i}", i), f"y{i}", i); };
    say(f"{map.size(m)}");
    let mut t = two(10);
    turn(&mut t); turn(&mut t);
    say(f"{t.a.id} {t.b.id} {map.size(t.m)} {t.n}");
}
fn slots() -> () effects { io } capabilities { io } {
    let mut s = Some(D { id: 20 });
    work(&mut s); work(&mut s); work(&mut s);
    say("empty");
    work(&mut s);
    let old = replace(&mut s, None());
    say(match old { Some(d) => f"{d.id}", None => "none" });
    let mut n = 1;
    say(f"{replace(&mut n, 2)} {n}");
}
fn lists() -> () effects { io } capabilities { io } {
    let mut v = [D { id: 40 }];
    append(&mut v, D { id: 41 });
    let r = &mut v;
    *r = { let mut out: Vec[D] = []; for d in *r { out = vec.push(out, add(d, 10)); }; out };
    say(f"{v[0].id} {v[1].id}");
    let mut c = Link(D { id: 60 }, box.new_box(Link(D { id: 61 }, box.new_box(End()))));
    let q = &mut c;
    *q = Link(D { id: 62 }, box.new_box(*q));
    cut(&mut c); cut(&mut c);
    say(f"{size(&c)}");
    let mut b = box.new_box(D { id: 70 });
    let p = &mut b;
    **p = up(**p);
    *p = box.new_box(up(**p));
    say(f"{(*b).id}");
}
fn stopped(n: Int, kind: Int) -> Int effects { io, panic } capabilities { io } {
    let mut d = D { id: 80 };
    let mut t = two(81);
    let mut s = Some(D { id: 83 });
    if kind == 0 { later(&mut d, n); } else { if kind == 1 { inner(&mut t, n); } else { payload(&mut s, n); }; };
    say(f"{d.id} {t.b.id}");
    1
}
fn main() -> Int effects { io, panic } capabilities { io } {
    values(); slots(); lists();
    for kind in 0..3 {
        say(match panic.catch(|| stopped(1, kind)) { Ok(_) => "done", Err(e) => e.message });
    };
    stopped(0, 1);
    0
}
"#;
    let (lines, stderr) = run(&format!("import std.panic;{PROGRAM}{body}"), &[]);
    let expected = [
        "8",
        "11 12 1 7",
        "drop 11",
        "drop 12",
        "drop 22",
        "empty",
        "30",
        "1 2",
        "drop 30",
        "50 51",
        "drop 62",
        "drop 60",
        "1",
        "72",
        "drop 72",
        "drop 61",
        "drop 50",
        "drop 51",
        "drop 80",
        "drop 83",
        "drop 81",
        "drop 82",
        "stop",
        "drop 83",
        "drop 81",
        "drop 82",
        "drop 80",
        "stop",
        "drop 83",
        "drop 81",
        "drop 82",
        "drop 80",
        "stop",
        "80 81",
        "drop 83",
        "drop 82",
        "drop 81",
        "drop 80",
    ];
    assert_eq!(lines, expected, "{stderr}");
}

#[test]
fn a_vector_that_goes_through_a_reference_never_holds_itself() {
    // Appended in place, the new element would lead back to its own buffer.
    assert_output(
        r#"
struct Node { id: Int, up: Vec[Box[Hold]] }
struct Hold { nodes: Vec[Node] }
impl Hold { fn set(&mut self, v: Vec[Node]) -> () { self.nodes = v; } }
fn by_method(r: RefMut[Hold], v: Vec[Node]) -> () { r.set(v); }
fn by_field(r: RefMut[Hold], v: Vec[Node]) -> () { r.nodes = v; }
fn by_part(r: RefMut[Vec[Node]], v: Vec[Node]) -> () { *r = v; }
fn again(r: RefMut[Hold], v: Vec[Node]) -> () { by_part(&mut r.nodes, v); }

fn once(n: Int) -> Int {
    let mut v: Vec[Node] = vec.new_vec_with_capacity(8);
    v = vec.push(v, Node { id: n, up: [] });
    let mut b: Box[Hold] = box.new_box(Hold { nodes: [] });
    if n == 0 { by_method(&mut *b, v); } else { () };
    if n == 1 { by_field(&mut *b, v); } else { () };
    if n == 2 { again(&mut *b, v); } else { () };
    if n == 3 { let r = &mut *b; r.set(v); } else { () };
    if n == 4 { let r = &mut (*b).nodes; *r = v; } else { () };
    let w = vec.push(v, Node { id: n + 1, up: [b] });
    vec.vec_len(w) + vec.vec_len(v)
}

fn main() -> Int effects { io } capabilities { io } {
    let mut n = 0;
    while n < 5 { say(f"{once(n)}"); n = n + 1; }
    0
}
"#,
        &["3", "3", "3", "3", "3"],
    );
}

#[test]
fn a_box_gets_its_own_storage_when_the_call_starts() {
    // An argument after `&mut *b` can still copy the box.
    assert_output(
        r#"
struct H { b: Box[P], n: Int }
trait Setter { fn put(self: Self, r: RefMut[Int], b: Box[Int]) -> Box[Int]; }
impl Setter[P] { fn put(self: P, r: RefMut[Int], b: Box[Int]) -> Box[Int] { *r = self.x; b } }
impl P {
    fn by_value(self: P, r: RefMut[Int], b: Box[Int]) -> Box[Int] { *r = self.x; b }
    fn in_place(&mut self, r: RefMut[Int], b: Box[Int]) -> Box[Int] { *r = self.x; b }
}
fn id[T](b: Box[T]) -> Box[T] { b }
fn plain(r: RefMut[Int], b: Box[Int]) -> Box[Int] { *r = 5; b }
fn field(r: RefMut[Int], b: Box[P]) -> Box[P] { *r = 5; b }
fn generic[T](r: RefMut[T], v: T, b: Box[T]) -> Box[T] { *r = v; b }
fn both(a: RefMut[Int], b: RefMut[Int]) -> () { *a = 5; *b = 6; }
fn put(a: RefMut[Int], v: Int) -> Int { *a = v; v + 2 }
fn dynamic(s: dyn Setter) -> String { let mut b = box.new_box(1); let c = s.put(&mut *b, id(b)); f"{*b} {*c}" }

fn main() -> Int effects { io } capabilities { io } {
    let mut b = box.new_box(1);
    let c = plain(&mut *b, id(b));
    say(f"{*b} {*c}");
    let f = plain;
    b = box.new_box(1);
    let d = f(&mut *b, id(b));
    say(f"{*b} {*d}");
    b = box.new_box(1);
    let e = generic(&mut *b, 5, id(b));
    say(f"{*b} {*e}");
    let mut p = P { x: 5, y: 1 };
    b = box.new_box(1);
    let g = p.by_value(&mut *b, id(b));
    say(f"{*b} {*g}");
    b = box.new_box(1);
    let h = p.in_place(&mut *b, id(b));
    say(f"{*b} {*h}");
    say(dynamic(p));
    let mut i = H { b: box.new_box(P { x: 1, y: 2 }), n: 0 };
    let j = field(&mut (*i.b).x, id(i.b));
    say(f"{(*i.b).x} {(*j).x}");
    let mut k = c;
    let mut l = c;
    both(&mut *k, &mut *l);
    say(f"{*k} {*l} {*c}");
    put(&mut *k, put(&mut *l, 7));
    say(f"{*k} {*l} {*c}");
    0
}
"#,
        &[
            "5 1", "5 1", "5 1", "5 1", "5 1", "5 1", "5 1", "5 6 1", "9 7 1",
        ],
    );
}

#[test]
fn a_reference_keeps_its_place_until_the_call_starts() {
    // Each call is the last use of `b`, so it could give `b` to its parameter.
    assert_output(
        r#"
struct Bag { name: String, n: Int }
fn clear(all: Bag) -> Int { let mut b = all; b.name = "gone"; b.n = 9; b.n }
fn first(all: Bag, r: Ref[String]) -> String { let n = clear(all); f"{*r} {n}" }
fn second(r: Ref[String], all: Bag) -> String { let n = clear(all); f"{*r} {n}" }
fn both(all: Bag, r: Ref[String], other: Bag) -> String { let n = clear(all); f"{*r} {n} {other.name}" }
fn same(s: String, r: Ref[String]) -> String { let mut b = s; b = "gone"; f"{*r} {b}" }
fn boxed(all: Box[Bag], r: Ref[Bag]) -> String { let mut b = all; (*b).name = "gone"; f"{r.name} {(*b).name}" }
fn later(all: Bag, g: Fn(Int) -> String) -> String { let n = clear(all); f"{g(1)} {n}" }
impl Bag { fn with(self: Bag, r: Ref[String]) -> String { let n = clear(self); f"{*r} {n}" } }
fn bag(n: Int) -> Bag { Bag { name: text(n), n: n } }

fn main() -> Int effects { io } capabilities { io } {
    let b = bag(1); say(first(b, &b.name));
    let b = bag(2); say(second(&b.name, b));
    let b = bag(3); let r = &b.name; say(first(b, r));
    let b = bag(4); say(both(b, &b.name, b));
    let b = text(5); say(same(b, &b));
    let b = box.new_box(bag(6)); say(boxed(b, &*b));
    let b = bag(7); say(b.with(&b.name));
    let b = bag(8); say(later(b, |n: Int| -> String { b.name }));
    let b = bag(9); let r = &b.name; say(later(b, |n: Int| -> String { *r }));
    let f = |all: Bag, r: Ref[String]| -> String { let n = clear(all); f"{*r} {n}" };
    let b = bag(10); say(f(b, &b.name));
    0
}
"#,
        &[
            "text1 9",
            "text2 9",
            "text3 9",
            "text4 9 text4",
            "text5 gone",
            "text6 gone",
            "text7 9",
            "text8 9",
            "text9 9",
            "text10 9",
        ],
    );
}

#[test]
fn an_assignment_through_a_reference_works_inside_of_every_expression() {
    // The compiler replaces lists, indexes and methods of `std` by other code.
    assert_output(
        r#"
struct S { b: Box[P], n: Int }
fn list(s: RefMut[S]) -> Int { let v = [{ s.n = s.n + 1; s.n }, { (*s.b).x = 5; 2 }]; v[0] }
fn index(s: RefMut[S], v: Vec[Int]) -> Int { v[{ s.n = s.n + 1; 1 }] }
fn method(s: RefMut[S], v: Vec[Int]) -> Int { ({ s.n = s.n + 1; v }).len }
fn looped(s: RefMut[S]) -> Int { let mut t = 0; for i in [{ s.n = s.n + 1; s.n }, 1] { t = t + i; }; t }
fn whole(r: RefMut[Int]) -> Int { let v = [{ *r = *r + 1; *r }]; v[0] }

fn main() -> Int effects { io } capabilities { io } {
    let mut s = S { b: box.new_box(P { x: 1, y: 1 }), n: 1 };
    let v = [7, 8];
    say(f"{list(&mut s)} {index(&mut s, v)} {method(&mut s, v)} {looped(&mut s)} {whole(&mut s.n)}");
    say(f"{s.n} {(*s.b).x}");
    0
}
"#,
        &["2 8 2 6 6", "6 5"],
    );
}

#[test]
fn a_box_that_gets_its_own_storage_leaves_no_name_behind() {
    // `&mut (*b).other` can move the box away from a content that another
    // value shares. When that value is gone, nothing may still look there.
    assert_output(
        r#"
struct U { name: String, other: String }
struct S { b: Box[U], n: Int }
fn unit(k: Int) -> Box[U] { box.new_box(U { name: text(k), other: text(k + 1) }) }
fn size(r: Ref[String]) -> Int { len(*r) }
fn both(a: Ref[String], b: RefMut[String], z: RefMut[Box[U]]) -> String {
    *b = "both"; *z = unit(60); let extra = unit(70); f"{*a} {*b} {(**z).name} {(*extra).name}"
}
fn turned(b: RefMut[String], a: Ref[String], z: RefMut[Box[U]]) -> String {
    *b = "turned"; *z = unit(61); let extra = unit(71); f"{*a} {*b} {(**z).name} {(*extra).name}"
}
fn borrowed(s: RefMut[S]) -> String {
    let mut z = s.b;
    let w = s.b;
    let r = &mut (*s.b).name;
    let n = size(&*r);
    z = unit(80);
    let extra = unit(90);
    f"{n} {(*w).name} {(*z).name} {(*extra).name}"
}

fn main() -> Int effects { io } capabilities { io } {
    let mut b = unit(1);
    let mut y = b;
    let mut z = b;
    say(both(&(*b).name, &mut (*b).other, &mut y));
    say(turned(&mut (*b).other, &(*b).name, &mut z));
    let mut s = S { b: b, n: 0 };
    say(borrowed(&mut s));
    say(f"{(*b).name} {(*b).other} {(*s.b).name}");
    0
}
"#,
        &[
            "text1 both text60 text70",
            "text1 turned text61 text71",
            "5 text1 text80 text90",
            "text1 turned text1",
        ],
    );
}

#[test]
fn a_change_of_an_element_stays_in_its_vector() {
    assert_output(
        r#"
struct Row { items: Vec[D] }
struct Counter { n: Int }
trait Next[T] { fn next(&mut self) -> (); }
impl Next[Counter] { fn next(&mut self) -> () { self.n = self.n + 1; } }
impl Counter {
    fn give(&mut self, n: Int, all: Vec[Counter]) -> Vec[Counter] { self.n = n; all }
}
impl Row {
    fn first(&mut self, id: Int) -> () effects { io } capabilities { io } { self.items[0] = D { id: id }; }
}
fn id[T](v: Vec[T]) -> Vec[T] { v }
fn put[T](v: RefMut[Vec[T]], i: Int, x: T) -> () { let r = &mut v[i]; *r = x; }
fn give(r: RefMut[Int], all: Vec[Int]) -> Vec[Int] { *r = 5; all }
fn both(name: Ref[String], pos: RefMut[P], other: RefMut[Vec[User]]) -> String {
    pos.x = 9; other[0].name = "changed"; f"{*name} {pos.x}"
}
fn step[T: Next](v: RefMut[Vec[T]]) -> () { v[0].next(); }
fn at(n: Int) -> Int effects { io } capabilities { io } { println_str(f"at {n}"); n }
fn sum(r: RefMut[Int], a: Int, b: Int) -> () { *r = a + b; }
async fn five() -> Int { 5 }

async fn main() -> Int effects { io } capabilities { io } {
    let mut v = [1, 2, 3];
    let old = v;
    sum(&mut v[at(1)], at(2), at(3));
    let shared = give(&mut v[0], id(v));
    say(f"{v[0]} {v[1]} {shared[0]} {old[0]} {old[1]}");
    let mut counters = [Counter { n: 1 }, Counter { n: 2 }];
    let before = counters[1].give(7, id(counters));
    counters[at(1)].give(await five(), []);
    step(&mut counters);
    say(f"{counters[0].n} {counters[1].n} {before[0].n} {before[1].n}");

    let mut users = [user(1), user(5)];
    let name = users[0].name;
    let mut twin = users;
    say(both(&users[1].name, &mut users[0].pos, &mut twin));
    let r = &mut users[0];
    r.name = "new";
    r.tags[1] = "tag";
    put(&mut users[1].tags, 0, "put");
    say(f"{name} {users[0].name} {users[0].tags[1]} {users[1].tags[0]} {twin[0].name} {twin[0].tags[1]}");
    for u in users { users[1] = user(8); set(&mut users[0].pos.y, 4); say(u.name); };

    let mut boxes = [box.new_box(user(1)), box.new_box(user(2))];
    let kept = boxes;
    set(&mut (*boxes[0]).pos.x, 6);
    let mut b = box.new_box([user(3)]);
    let c = b;
    let tag = &mut (*b)[0].tags[0];
    *tag = "boxed";
    say(f"{(*boxes[0]).pos.x} {(*kept[0]).pos.x} {(*b)[0].tags[0]} {(*c)[0].tags[0]}");

    let mut rows = [Row { items: [D { id: 1 }] }, Row { items: [D { id: 2 }] }];
    rows[0].first(3);
    let d = &mut rows[1].items[0];
    *d = D { id: 4 };
    say(f"{rows[0].items[0].id} {rows[1].items[0].id}");
    0
}
"#,
        &[
            "at 1",
            "at 2",
            "at 3",
            "5 5 1 1 2",
            "at 1",
            "2 5 1 2",
            "text5 9",
            "text1 new tag put changed text3",
            "new",
            "text5",
            "6 1 boxed text4",
            "drop 1",
            "drop 2",
            "3 4",
            "drop 3",
            "drop 4",
        ],
    );
}

#[test]
fn elements_keep_their_values_while_their_vector_changes() {
    assert_output(
        r#"
fn size(all: Vec[String]) -> Int { let w = vec.push(all, "x"); vec.vec_len(w) }
fn last(all: Vec[String], r: Ref[String]) -> String { let n = size(all); f"{*r} {n}" }
fn cut(all: Vec[User], r: Ref[String]) -> String { let mut w = all; w[0] = user(7); f"{*r} {w[0].name}" }
fn grow(row: RefMut[Vec[Int]], n: Int) -> () { for i in 0..n { *row = vec.push(*row, i); }; }
// `u.tags` gets a buffer of its own when `r` is made. `tags` stays in the old
// one, which belongs to `*list` only.
fn split(u: RefMut[User], list: RefMut[Vec[String]]) -> () effects { io } capabilities { io } {
    let tags = u.tags;
    let r = &mut u.tags[0];
    say(*r);
    *list = [];
    say(tags[0]);
}

fn main() -> Int effects { io } capabilities { io } {
    let mut v = [text(1), text(2)];
    let start = v;
    for i in 0..3 {
        let r = &v[i];
        v = vec.push(v, *r);
        let q = &mut v[0];
        *q = f"{*q}{i}";
    };
    say(f"{vec.vec_len(v)} {v[0]} {v[2]} {v[4]} {start[0]} {vec.vec_len(start)}");
    let mut r = &v[0];
    for i in 1..3 { say(*r); r = &v[i]; };
    say(*r);
    v = vec.push(v, "end");
    for s in start { let r = &mut v[1]; *r = s; say(v[1]); };
    say(last(v, &v[1]));
    let users = [user(1), user(2)];
    say(cut(users, &users[0].tags[1]));

    let mut some = [Some(text(4)), None];
    match some[0] {
        Some(s) => { let r = &mut some[0]; *r = Some("new"); some = vec.push(some, None); say(s); },
        None => (),
    };
    say(match some[0] { Some(s) => s, None => "none" });

    let mut grid = [[1], [2]];
    let old = grid;
    grow(&mut grid[0], 2);
    grow(&mut grid[1], 3);
    let cell = &mut grid[grid[1][3] - 2][1];
    *cell = 9;
    say(f"{grid[0][1]} {vec.vec_len(grid[1])} {vec.vec_len(old[0])}");

    let mut list = [text(8)];
    let mut u = user(5);
    u.tags = list;
    split(&mut u, &mut list);
    0
}
"#,
        &[
            "5 text1012 text1 text1 text1 2",
            "text1012",
            "text2",
            "text1",
            "text1",
            "text2",
            "text2 7",
            "text3 text7",
            "text4",
            "new",
            "9 4 1",
            "text8",
            "text8",
        ],
    );
}

#[test]
fn elements_of_shared_boxes_and_elements_with_one_owner() {
    assert_output(
        r#"
struct Bag { items: Vec[User], n: Int }
struct Slot { d: Option[D], n: Int }
impl Slot {
    fn fill(&mut self, id: Int) -> () effects { io } capabilities { io } { self.d = Some(D { id: id }); self.n = id; }
}
fn clear(s: RefMut[Slot]) -> () effects { io } capabilities { io } { s.d = None(); s.n = 0; }
fn add(m: RefMut[Map[String, Int]], n: Int) -> () { map.insert(*m, f"k{n}", n); }
fn renew(m: RefMut[Map[String, Int]]) -> () { *m = map.new_map(); }

fn main() -> Int effects { io } capabilities { io } {
    let mut b = box.new_box(Bag { items: [user(1)], n: 1 });
    let mut c = b;
    let name = (*b).items[0].name;
    set(&mut (*b).items[0].pos.x, 4);
    say(f"{(*b).items[0].pos.x} {(*c).items[0].pos.x} {name}");
    c = b;
    let r = &mut (*b).items[0];
    let old = (*c).items[0].name;
    r.name = "new";
    say(f"{(*c).items[0].name} {(*b).items[0].name}");
    c = b;
    say(f"{old} {(*c).items[0].name}");
    let items = [box.new_box([user(3)])];
    let mut all = box.new_box(items);
    let q = &mut (*(*all)[0])[0].tags[0];
    *q = "deep";
    say(f"{(*(*all)[0])[0].tags[0]} {(*items[0])[0].tags[0]}");

    let one: Map[String, Int] = map.new_map();
    let two: Map[String, Int] = map.new_map();
    let mut maps = [one, two];
    add(&mut maps[0], 1);
    for i in 0..5 { add(&mut maps[1], i); };
    say(f"{map.size(maps[0])} {map.size(maps[1])}");
    renew(&mut maps[1]);
    add(&mut maps[1], 8);
    say(f"{map.size(maps[0])} {map.size(maps[1])}");

    let mut slots = [Slot { d: Some(D { id: 1 }), n: 1 }, Slot { d: Some(D { id: 2 }), n: 2 }];
    slots[0].fill(3);
    let s = &mut slots[0].d;
    *s = Some(D { id: 4 });
    clear(&mut slots[0]);
    say(f"{slots[0].n} {slots[1].n}");
    0
}
"#,
        &[
            "4 1 text1",
            "text1 new",
            "text1 new",
            "deep text4",
            "1 5",
            "1 1",
            "drop 1",
            "drop 3",
            "drop 4",
            "0 2",
            "drop 2",
        ],
    );
}

#[test]
fn a_reference_to_an_element_that_does_not_exist_stops_the_program() {
    // The index is checked before the next argument is evaluated.
    let source = r#"
fn show(r: RefMut[P], n: Int) -> () effects { io } capabilities { io } { print_int(r.x + n); }
fn told(n: Int) -> Int effects { io } capabilities { io } { print_int(n); n }
fn main() -> Int effects { io } capabilities { io } {
    let mut v = [P { x: 1, y: 2 }];
    show(&mut v[0], told(2));
    let mut n = v[0].x;
    if n == 2 { n = 0 - n; } else { () };
    LINE
    0
}
"#;
    let lines = [
        "let r = &v[n]; print_int(r.x);",
        "let r = &mut v[n]; r.x = 4;",
        "show(&mut v[0 - n], told(5));",
        "v[n].bump(told(5));",
    ];
    for line in lines {
        let bump = "impl P { fn bump(&mut self, n: Int) -> () { self.x = n; } }";
        let output = aic_run(
            &format!("{PROGRAM}{bump}{}", source.replace("LINE", line)),
            &[],
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_ne!(output.status.code(), Some(0), "{line}: {stderr}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "2\n3\n",
            "{line}: {stderr}"
        );
        assert!(
            stderr.contains("index_out_of_bounds{op:index}"),
            "{line}: {stderr}"
        );
    }
}

#[test]
fn a_vector_that_changes_through_a_reference_is_copied_once() {
    let source = r#"
import std.env;
import std.io;
import std.string;
import std.vec;
struct Bag { items: Vec[Int], n: Int }
impl Bag { fn add(&mut self, x: Int) -> () { self.items = vec.push(self.items, x); } }
fn fill(v: RefMut[Vec[Int]], n: Int) -> () { let mut i = 0; while i < n { v[i % 8] = i; i = i + 1; }; }
fn one(v: RefMut[Vec[Int]], i: Int) -> () { v[i % 8] = i; }
fn set(r: RefMut[Int], i: Int) -> () { *r = i; }
fn grow(b: RefMut[Bag], n: Int) -> () {
    let mut i = 0;
    while i < n { b.items = vec.push(b.items, i); b.add(i); b.n += 1; i = i + 1; };
}
fn main() -> Int effects { io, env } capabilities { io, env } {
    let text = match env.arg_at(1) { Some(v) => v, None => "" };
    let n = match string.parse_int(text) { Ok(n) => n, Err(_) => 0 };
    let mut v = [0, 0, 0, 0, 0, 0, 0, 0];
    let old = v;
    fill(&mut v, n);
    let mut i = 0;
    while i < n { one(&mut v, i); set(&mut v[i % 8], i); i = i + 1; };
    let mut b = Bag { items: [], n: 0 };
    grow(&mut b, n);
    print_int(v[7] + old[7] + vec.vec_len(b.items) + b.n);
    0
}
"#;
    let allocations = |n: &str| {
        let (lines, stderr) = run(source, &[n]);
        let line = stderr
            .lines()
            .find(|line| line.contains("\"memory_usage\""))
            .unwrap_or_else(|| panic!("missing memory_usage in {stderr}"));
        let usage: serde_json::Value = serde_json::from_str(line).expect("usage json");
        (lines, usage["allocations"].as_u64().expect("allocations"))
    };
    let (few_lines, few) = allocations("8");
    let (many_lines, many) = allocations("8000");
    assert_eq!(few_lines, ["31"]);
    assert_eq!(many_lines, ["31999"]);
    // Only the growth of the pushed vector is left: it doubles its room.
    assert!(many <= few + 12, "{few} and {many} allocations");
}

/// The caller reads an element for an argument, and a closure of the same call changes the
/// place of the element through a `RefMut`.
#[test]
fn an_element_stays_valid_when_a_closure_of_the_call_changes_its_place() {
    let source = r#"
import std.io;
import std.string;
import std.vec;

struct Item { name: String, list: Vec[Int] }

fn item(i: Int) -> Item { Item { name: f"the item {i} with a long name", list: [i, i + 1] } }
fn after[effect E](x: Item, f: Fn() -> Int effects { E }) -> String effects { E } { f(); f"{x.name} {x.list[0]}" }
fn text_after[effect E](x: String, f: Fn() -> Int effects { E }) -> String effects { E } { f(); f"{x}" }
fn first(x: Item, n: Int) -> String { f"{x.name} {x.list[0]}" }
fn replace(r: RefMut[Vec[Item]]) -> Int { (*r)[0] = item(7); 1 }

fn main() -> Int effects { io } capabilities { io } {
    let mut a = [item(1), item(2)];
    let r = &mut a;
    println_str(after((*r)[0], || -> Int { (*r)[0] = item(7); 1 }));
    println_str(after((*r)[1], || -> Int { *r = []; 1 }));
    let mut b = [item(1), item(2)];
    let s = &mut b;
    println_str(after((*s)[0], || -> Int { replace(s) }));
    println_str(text_after((*s)[1].name, || -> Int { (*s)[1] = item(8); 1 }));
    println_str(first((*s)[1], (|| -> Int { (*s)[1] = item(9); 1 })()));
    let list = vec.map_vec((*s)[0].list, |x: Int| -> Int { (*s)[0].list = [0]; x });
    println_str(f"{list[0]} {list[1]}");
    println_str(first((*s)[0], 1));
    0
}
"#;
    let (lines, _) = run(source, &[]);
    assert_eq!(
        lines,
        [
            "the item 1 with a long name 1",
            "the item 2 with a long name 2",
            "the item 1 with a long name 1",
            "the item 2 with a long name",
            "the item 8 with a long name 8",
            "7 8",
            "the item 7 with a long name 0",
        ]
    );
}
