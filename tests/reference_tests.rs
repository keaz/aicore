//! References (#472, ADR 0002): `&place` and `&mut place` are addresses, a
//! borrow ends at its last use, and no reference gets away from its place.
//!
//! The first tests check programs. The programs of the others run under
//! `aic run --check-leaks`, which finds a value that is released too early,
//! twice or never.

use std::fs;
use std::process::Command;
use std::thread;

use aicore::diagnostics::Severity;
use aicore::driver::{run_frontend, run_on_compiler_stack};

const PRELUDE: &str = r#"
import std.box;
import std.concurrent;
import std.fs;
import std.io;
import std.vec;

struct P { x: Int, y: Int }
struct N { name: String, p: P }
struct Opened { file: FileHandle, value: Int }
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
fn open() -> Opened { Opened { file: FileHandle { handle: 0 }, value: 1 } }
fn keep(o: Opened) -> Vec[Opened] { [o] }
fn call(f: Fn(Int) -> Int) -> Int { f(1) }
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
        let runs = cases
            .iter()
            .map(|(_, source, _)| scope.spawn(move || check(source)));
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
            "fn f(o: Opened) -> Int { read(&o.file.handle) }",
            "E1336 cannot take a reference to 'o.file.handle': the number also tells whether this 'FileHandle' owns its resource",
        ),
        (
            "the number of a lock",
            "fn f(m: RefMut[Mutex[Int]]) -> () { set(&mut m.handle, 2); }",
            "E1336 cannot take a reference to 'm.handle'",
        ),
        (
            "a method on the number of a handle",
            "trait Reset[T] { fn reset(&mut self) -> (); }\nimpl Reset[Int] { fn reset(&mut self) -> () { self = 0; } }\nfn f(o: RefMut[FileHandle]) -> () { o.handle.reset(); }",
            "E1336 cannot take a reference to 'o.handle'",
        ),
        (
            "the number of a handle that is read or written through the whole value",
            "fn f(o: Ref[FileHandle]) -> Int { let id = o.handle; read(&id) }\nfn g(o: RefMut[FileHandle]) -> () { o.handle = o.handle + 1; }",
            "",
        ),
        (
            "a whole struct with an invariant",
            "fn w(e: RefMut[Even]) -> () { e.n = 4; }\nfn main() -> Int { let mut o = Outer { even: Even { n: 2 } }; w(&mut o.even); let r = &o.even.n; *r }",
            "",
        ),
    ]);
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

fn run(source: &str, args: &[&str]) -> (Vec<String>, String) {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    fs::write(&file, source).expect("write source");
    let output = Command::new(env!("CARGO_BIN_EXE_aic"))
        .arg("run")
        .arg(&file)
        .arg("--check-leaks")
        .arg("--")
        .args(args)
        .env("AIC_LEAK_STATS", "1")
        .output()
        .expect("run aic");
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
fn twice(f: Fn(Int) -> ()) -> () { f(1); f(2); }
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

#[test]
fn the_owner_releases_what_a_reference_names() {
    assert_output(
        r#"
struct W { d: D, n: Int }
fn swap_in(w: RefMut[W], d: D) -> () { w.d = d; }
fn put(d: RefMut[D], v: D) -> () { *d = v; }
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
    while i < n { one(&mut v, i); i = i + 1; };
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
