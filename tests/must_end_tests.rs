//! `#[must_end(commit, rollback)]` (#495): a value that the program has to end. Each
//! way to lose one is an error (`E2025`), a place where nobody can check the end is one
//! too (`E2026`), and so is a wrong list (`E2027`). A program that ends its values is
//! never reported.

use std::fs;

use aicore::diagnostics::{Diagnostic, Severity};
use aicore::driver::{run_frontend, run_on_compiler_stack};

const PRELUDE: &str = r#"
import std.box;
import std.concurrent;
import std.deque;
import std.io;
import std.iterator;
import std.map;
import std.option;
import std.result;
import std.string;
import std.vec;

#[must_end(commit, rollback)]
struct Txn { id: Int }
impl Txn {
    fn commit(self) -> Int { self.id }
    fn rollback(self) -> () { () }
    fn read(self) -> Int { self.id }
    fn set(&mut self, id: Int) -> () { self.id = id; }
}
struct Order { payment: Txn, note: String }
struct Pair { left: Txn, right: Txn }
enum Slot { Free, Used(Txn), Two(Txn, Txn) }

fn begin(id: Int) -> Result[Txn, String] {
    if id > 0 { Ok(Txn { id: id }) } else { Err("no id") }
}
fn maybe(id: Int) -> Option[Txn] { if id > 0 { Some(Txn { id: id }) } else { None } }
fn number(id: Int) -> Result[Int, String] { if id > 0 { Ok(id) } else { Err("no id") } }
fn both(a: Txn, b: Txn) -> Int { a.commit() + b.commit() }
fn end_all(items: Vec[Txn]) -> Int {
    let mut n = 0;
    for t in items { n = n + t.commit(); };
    n
}
"#;

/// The errors of a program after `PRELUDE`, each with its code in the first span.
fn errors(source: &str) -> (String, Vec<Diagnostic>) {
    let source = format!("{PRELUDE}{source}\nfn main() -> Int {{ 0 }}\n");
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, &source).expect("write source");
    let front = run_on_compiler_stack("must_end", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    let is_error = |found: &Diagnostic| matches!(found.severity, Severity::Error);
    let found = front.diagnostics.into_iter().filter(is_error).collect();
    (source, found)
}

/// Each error as `CODE message @ code: label`.
fn shown(source: &str) -> Vec<String> {
    let (source, found) = errors(source);
    let lines = found.iter().map(|error| {
        let first = error.spans.first().expect("an error has a place");
        let code = source.get(first.start..first.end).unwrap_or("?");
        let label = first.label.as_deref().unwrap_or("");
        format!("{} {} @ {code}: {label}", error.code, error.message)
    });
    lines.collect()
}

/// Each case: a name, a program, and for each error a text that it contains.
fn check(cases: &[(&str, &str, &[&str])]) {
    let mut wrong = Vec::new();
    for (name, source, expected) in cases {
        let found = shown(source);
        let fits = found.len() == expected.len()
            && (found.iter().zip(expected.iter())).all(|(found, text)| found.contains(text));
        if !fits {
            wrong.push(format!("{name}: expected {expected:#?}, found {found:#?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

#[test]
fn a_value_that_is_ended_on_every_path_is_fine() {
    check(&[
        (
            "each way to end one",
            r#"
fn commits(id: Int) -> Int { let t = Txn { id: id }; t.commit() }
fn branches(id: Int, ok: Bool) -> Int {
    let t = Txn { id: id };
    if ok { t.commit() } else { t.rollback(); 0 }
}
fn early(id: Int) -> Int {
    let t = Txn { id: id };
    if id > 3 { t.rollback(); return 1; } else { () };
    t.commit()
}
fn at_once(id: Int) -> Int { Txn { id: id }.commit() }
fn changed(id: Int) -> Int { let mut t = Txn { id: id }; t.set(4); t.id = 5; t.commit() }
fn stops(id: Int) -> Int effects { panic } {
    let t = Txn { id: id };
    if id > 3 { panic("too much"); } else { () };
    t.commit()
}
"#,
            &[],
        ),
        (
            "another function ends it",
            r#"
fn same(t: Txn) -> Txn { t }
fn kept[T](value: T) -> T { value }
fn gives() -> Int { let t = same(kept(Txn { id: 1 })); both(t, Txn { id: 2 }) }
fn even(t: Txn, n: Int) -> Int { if n == 0 { t.commit() } else { odd(t, n - 1) } }
fn odd(t: Txn, n: Int) -> Int { if n == 0 { t.rollback(); 0 } else { even(t, n - 1) } }
fn begins() -> Int { even(Txn { id: 3 }, 4) }
"#,
            &[],
        ),
        (
            "a function that only reads leaves the duty to its caller",
            r#"
fn looks(t: Txn) -> Int { t.read() + t.id }
fn refers(t: Ref[Txn]) -> Int { t.id }
fn uses() -> Int { let t = Txn { id: 1 }; let n = looks(t) + refers(&t); t.rollback(); n }
"#,
            &[],
        ),
        (
            "`?` with nothing else to end",
            r#"
fn tries(id: Int) -> Result[Int, String] {
    let n = number(id)?;
    let t = begin(n)?;
    let done = t.commit();
    let m = number(done)?;
    Ok(m)
}
fn arms(id: Int) -> Result[Pair, String] {
    let left = begin(id)?;
    let right = match begin(id + 1) {
        Ok(value) => value,
        Err(error) => { left.rollback(); return Err(error); }
    };
    Ok(Pair { left: left, right: right })
}
"#,
            &[],
        ),
        (
            "inside other values",
            r#"
fn field(o: Order) -> Int { o.payment.commit() }
fn apart(o: Order) -> Int { let Order { payment, note } = o; payment.commit() }
fn option(o: Option[Txn]) -> Int { match o { Some(t) => t.commit(), None => 0 } }
fn if_let(o: Option[Txn]) -> Int { if let Some(t) = o { t.commit() } else { 0 } }
fn let_else(id: Int) -> Int { let Ok(t) = begin(id) else { return 1; }; t.commit() }
fn result(r: Result[Txn, Txn]) -> Int { match r { Ok(t) | Err(t) => t.commit() } }
fn slot(s: Slot) -> Int { match s { Free => 0, Used(t) => t.commit(), Two(a, b) => both(a, b) } }
fn guard(o: Option[Txn], c: Bool) -> Int {
    match o { Some(t) if c => t.commit(), Some(t) => { t.rollback(); 2 }, None => 0 }
}
fn boxed() -> Int { let b = box.new_box(Txn { id: 1 }); let t = *b; t.commit() }
fn tuple() -> Int { let (a, n) = (Txn { id: 1 }, 5); a.commit() + n }
fn empty() -> Int { let none: Option[Txn] = None; let items: Vec[Txn] = vec.new_vec(); 1 }
"#,
            &[],
        ),
        (
            "loops",
            r#"
fn all(orders: Vec[Order]) -> Int {
    let mut n = 0;
    for o in orders { n = n + o.payment.commit(); };
    n
}
fn groups(groups: Vec[Vec[Txn]]) -> Int {
    let mut n = 0;
    for group in groups { for t in group { n = n + t.commit(); }; };
    n
}
fn queue(items: Deque[Txn]) -> Int {
    let (first, rest) = deque.pop_front(items);
    let mut n = match first { Some(t) => t.commit(), None => 0 };
    for t in rest { n = n + t.commit(); };
    n
}
fn made(n: Int) -> Vec[Txn] {
    let mut items: Vec[Txn] = vec.new_vec();
    let mut i = 0;
    while i < n { items = vec.push(items, Txn { id: i }); i = i + 1; };
    items
}
fn some_of_them(items: Vec[Txn]) -> Int {
    let mut rest = items;
    let mut n = 0;
    loop {
        let (first, next) = vec.take_at(rest, 0);
        rest = next;
        match first { Some(t) => { n = n + t.commit(); }, None => { break; } };
        if n > 9 { break; } else { () };
    };
    n + end_all(rest)
}
fn again() -> Int {
    let mut t = Txn { id: 1 };
    let mut n = 0;
    while n < 3 { t.rollback(); t = Txn { id: n }; n = n + 1; };
    t.commit()
}
fn slots() -> Int {
    let mut slot: Option[Txn] = None;
    let mut n = 0;
    while n < 3 {
        match slot { Some(t) => t.rollback(), None => () };
        slot = maybe(n);
        n = n + 1;
    };
    match slot { Some(t) => t.commit(), None => 0 }
}
"#,
            &[],
        ),
        (
            "functions of `std` that keep every value",
            r#"
fn reverses(items: Vec[Txn]) -> Int { end_all(vec.reverse(items)) }
fn joins(a: Vec[Txn], b: Vec[Txn]) -> Int { end_all(vec.append(a, b)) }
fn swaps(items: Vec[Txn]) -> Int {
    let (first, rest) = vec.swap_remove(items, 0);
    end_all(rest) + match first { Some(t) => t.commit(), None => 0 }
}
fn measures(items: Vec[Txn]) -> Int { let n = vec.vec_len(items); n + end_all(items) }
fn maps(value: Option[Txn]) -> Option[Int] { value.map(|t: Txn| t.commit()) }
fn chains(value: Result[Txn, String]) -> Result[Int, String] {
    value.and_then(|t: Txn| Ok(t.commit()))
}
"#,
            &[],
        ),
        (
            "closures and futures",
            r#"
fn makes() -> Int { let make = |id: Int| Txn { id: id }; let t = make(3); t.commit() }
fn takes() -> Int { let end = |t: Txn| t.commit(); end(Txn { id: 1 }) }
fn run(f: Fn(Txn) -> Int) -> Int { f(Txn { id: 1 }) }
fn passes() -> Int { run(|t: Txn| t.commit()) }
async fn later(t: Txn) -> Int { t.commit() }
async fn begun() -> Txn { Txn { id: 1 } }
async fn waits() -> Int { let t = await begun(); await later(t) }
"#,
            &[],
        ),
    ]);
}

#[test]
fn every_way_to_lose_a_value_is_an_error() {
    check(&[
        (
            "the end of a scope, a branch, and a way out",
            r#"
fn forgets(id: Int) -> Int { let t = Txn { id: id }; t.read() }
fn half(id: Int, ok: Bool) -> () { let t = Txn { id: id }; if ok { t.rollback(); } else { () }; }
fn returns(id: Int) -> Int { let t = Txn { id: id }; if id > 3 { return 1; } else { () }; t.commit() }
fn tries(id: Int) -> Result[Int, String] { let t = begin(id)?; let n = number(3)?; Ok(t.commit() + n) }
fn hides() -> () { let t = Txn { id: 1 }; let t = Txn { id: 2 }; t.rollback(); }
"#,
            &[
                "E2025 't' is lost here: a 'Txn' must be ended with `commit` or `rollback` @ }: 't' goes out of scope here",
                "'t' goes out of scope here",
                "@ return 1;: this `return` leaves 'returns'",
                "@ number(3)?: this `?` leaves 'tries' when there is an error",
                "'t' goes out of scope here",
            ],
        ),
        (
            "loops",
            r#"
fn breaks() -> () { loop { let t = Txn { id: 1 }; break; }; }
fn outer() -> () { 'a: loop { let t = Txn { id: 1 }; loop { break 'a; }; }; }
fn continues() -> () {
    let mut n = 0;
    while n < 3 { n = n + 1; let t = Txn { id: n }; if n == 2 { continue; } else { () }; t.rollback(); };
}
fn rest_break(items: Vec[Txn]) -> () { for t in items { t.rollback(); break; }; }
fn rest_return(items: Vec[Txn]) -> Int { for t in items { return t.commit(); }; 0 }
fn unnamed(items: Vec[Txn]) -> Int { for _ in items { () }; 0 }
fn item(items: Vec[Txn]) -> Int { let mut n = 0; for t in items { n = n + t.read(); }; n }
fn first_two(items: Vec[Txn]) -> () { for t in items.iter().take(2) { t.rollback(); }; }
"#,
            &[
                "'t' is lost here: a 'Txn' must be ended with `commit` or `rollback` @ break: this `break` leaves the scope of 't'",
                "@ break 'a: this `break` leaves the scope of 't'",
                "@ continue: this `continue` leaves the scope of 't'",
                "the items that the loop has not reached are lost here: each 'Txn' must be ended with `commit` or `rollback` @ break: this `break` leaves the loop",
                "@ return t.commit();: this `return` leaves the loop",
                "the item of this round is lost here",
                "'t' goes out of scope here",
                ": the loop drops its iterator after the last item",
            ],
        ),
        (
            "a new value in the place of an old one",
            r#"
fn variable() -> () { let mut t = Txn { id: 1 }; t = Txn { id: 2 }; t.rollback(); }
fn field(o: Order) -> Order { let mut p = o; p.payment = Txn { id: 2 }; p }
fn element(items: Vec[Txn]) -> Vec[Txn] { let mut v = items; v[0] = Txn { id: 1 }; v }
fn target(t: RefMut[Txn]) -> () { *t = Txn { id: 4 }; }
struct Session { current: Option[Txn] }
impl Session { fn start(&mut self, t: Txn) -> () { self.current = Some(t); } }
"#,
            &[
                "the old value of 't' is lost here: a 'Txn' must be ended with `commit` or `rollback`",
                "the old value of 'p.payment' is lost here",
                "the old value of 'v[index]' is lost here",
                "the old value of '*t' is lost here",
                "the old value of 'self.current' is lost here: it can hold a 'Txn', which must be ended with",
            ],
        ),
        (
            "inside other values",
            r#"
fn vector(id: Int) -> () { let items = [Txn { id: id }]; }
fn field(p: Pair) -> Int { p.left.commit() }
fn option(id: Int) -> () { let t = maybe(id); }
fn payload(s: Slot) -> Int { match s { Used(t) => t.commit(), _ => 0 } }
fn second(s: Slot) -> Int { match s { Free => 0, Used(t) => t.commit(), Two(a, b) => a.commit() } }
fn boxed() -> () { let b = box.new_box(Txn { id: 1 }); }
fn pattern() -> Int { let (_, n) = (Txn { id: 1 }, 5); n }
"#,
            &[
                "'items' is lost here: it can hold a 'Txn', which must be ended with `commit` or `rollback`",
                "'p.right' is lost here: a 'Txn' must be ended with",
                "'t' is lost here: it can hold a 'Txn'",
                "'s' is lost here: it can hold a 'Txn'",
                "'s' is lost here: it can hold a 'Txn'",
                "'*b' is lost here",
                "a part of this value is lost",
            ],
        ),
        (
            "a function returns one part of a new value",
            r#"
fn left_of(p: Pair) -> Txn { p.left }
fn first(p: (Txn, Txn)) -> Txn { p.0 }
fn named() -> Int { let t = left_of(Pair { left: Txn { id: 1 }, right: Txn { id: 2 } }); t.commit() }
fn at_once() -> Int { first((Txn { id: 1 }, Txn { id: 2 })).commit() }
fn kept() -> Int { let p = Pair { left: Txn { id: 1 }, right: Txn { id: 2 } }; left_of(p).commit() + p.right.commit() }
"#,
            &["a part of this value is lost", "a part of this value is lost"],
        ),
        (
            "an arm without a name for the value",
            r#"
fn two(a: Int, b: Int) -> Int {
    match (begin(a), begin(b)) {
        (Ok(x), Ok(y)) => both(x, y),
        _ => 0
    }
}
fn all(a: Int, b: Int) -> Int {
    match (begin(a), begin(b)) {
        (Ok(x), Ok(y)) => both(x, y),
        (Ok(x), Err(_)) => x.commit(),
        (Err(_), Ok(y)) => y.commit(),
        (Err(_), Err(_)) => 0
    }
}
fn only(a: Int) -> Int { match begin(a) { Ok(_) => 1, Err(_) => 0 } }
"#,
            &[
                "this arm loses a value: it can hold a 'Txn', which must be ended with `commit` or `rollback` @ 0: the pattern gives the value no name",
                "this arm loses a value: a 'Txn' must be ended with `commit` or `rollback` @ 1:",
            ],
        ),
        (
            "nothing takes the value",
            r#"
fn statement() -> () { Txn { id: 1 }; }
fn ignored() -> () { let _ = begin(1); }
fn receiver() -> Int { Txn { id: 1 }.read() }
fn from_loop() -> () { loop { break Txn { id: 1 }; }; }
"#,
            &[
                "this value is lost: a 'Txn' must be ended with",
                "this value is lost: it can hold a 'Txn', which must be ended with",
                "this value is lost: a 'Txn'",
                "this value is lost: a 'Txn'",
            ],
        ),
        (
            "a later operand leaves the function",
            r#"
fn variable(id: Int) -> Result[Int, String] { let first = begin(id)?; Ok(both(first, begin(2)?)) }
fn call(id: Int) -> Result[Int, String] { Ok(both(begin(id)?, begin(2)?)) }
fn literal(id: Int) -> Result[Pair, String] { Ok(Pair { left: begin(id)?, right: begin(2)? }) }
"#,
            &[
                "'first' is lost here: a 'Txn' must be ended with `commit` or `rollback` @ begin(2)?: this `?` leaves 'variable'",
                "the value of `begin(id)?` is lost here",
                "the value of `begin(id)?` is lost here",
            ],
        ),
        (
            "the parameters of functions and closures",
            r#"
fn one_path(t: Txn, ok: Bool) -> Int { if ok { t.commit() } else { 0 } }
fn even(t: Txn, n: Int) -> Int { if n == 0 { t.commit() } else { odd(t, n - 1) } }
fn odd(t: Txn, n: Int) -> Int { if n == 0 { 0 } else { even(t, n - 1) } }
fn closure() -> Int { let f = |t: Txn| t.id; f(Txn { id: 1 }) }
"#,
            &[
                "@ }: 't' goes out of scope here",
                "@ }: 't' goes out of scope here",
                "E2025 't' is lost here",
            ],
        ),
    ]);
}

/// A call through a trait gives an argument away when one implementation takes it over.
/// So each of them has to, and the one that does not has the error, not its callers.
#[test]
fn every_implementation_of_a_method_ends_what_one_of_them_ends() {
    let source = r#"
struct A { n: Int }
struct B { n: Int }
trait Sink { fn put(self, t: Txn) -> Int; }
impl Sink[A] { fn put(self, t: Txn) -> Int { t.commit() } }
impl Sink[B] { fn put(self, t: Txn) -> Int { t.id } }
fn boxed(s: dyn Sink) -> Int { s.put(Txn { id: 1 }) }
fn direct(id: Int) -> Int { A { n: 1 }.put(Txn { id: id }) + B { n: 1 }.put(Txn { id: id }) }

trait Eat[T] { fn eat(self: T, t: Txn) -> Int { t.id } }
impl Eat[A] { fn eat(self: A, t: Txn) -> Int { t.commit() } }
impl Eat[B] {}
fn bound[T: Eat](s: T) -> Int { s.eat(Txn { id: 1 }) }

trait Stop[T] { fn stop(self: T, t: Txn) -> Int effects { panic }; }
impl Stop[A] { fn stop(self: A, t: Txn) -> Int effects { panic } { t.commit() } }
impl Stop[B] { fn stop(self: B, t: Txn) -> Int effects { panic } { panic("no") } }
fn stops(b: B) -> Int effects { panic } { b.stop(Txn { id: 1 }) }

trait Look[T] { fn look(self: T, t: Txn) -> Int; }
impl Look[A] { fn look(self: A, t: Txn) -> Int { t.id } }
impl Look[B] { fn look(self: B, t: Txn) -> Int { t.id + 1 } }
fn reads[T: Look](s: T) -> Int { let t = Txn { id: 1 }; s.look(t) + t.commit() }
fn forgets[T: Look](s: T) -> Int { s.look(Txn { id: 1 }) }
"#;
    let (_, found) = errors(source);
    let shown: Vec<_> = found.iter().map(|error| error.message.as_str()).collect();
    assert_eq!(found.len(), 3, "{shown:#?}");
    let notes: Vec<_> = found
        .iter()
        .filter_map(|error| error.spans.get(1))
        .filter_map(|span| span.label.as_deref())
        .collect();
    assert_eq!(
        notes,
        [
            "'B::put' has to end 't': 'A::put' takes it over, so a call through the trait gives it away",
            "'B::eat' has to end 't': 'A::eat' takes it over, so a call through the trait gives it away",
        ]
    );
    assert!(shown[2].starts_with("this value is lost"), "{shown:#?}");
}

/// The help is code with the names of the program.
#[test]
fn the_help_shows_the_code_that_ends_the_value() {
    let cases = [
        (
            r#"
fn pay(t: Txn, amount: Int) -> Result[Txn, String] { if amount > 0 { Ok(t) } else { t.rollback(); Err("no") } }
fn f(id: Int) -> Result[Int, String] {
    let t = begin(id)?;
    let n = number(id - 1)?;
    Ok(t.commit() + n)
}"#,
            "end 't' on this path too: `match number(id - 1) { Ok(value) => value, Err(error) => { t.rollback(); return Err(error); } }`",
        ),
        (
            "fn f(id: Int) -> Option[Int] { let t = maybe(id)?; let u = maybe(2)?; Some(both(t, u)) }",
            "end 't' on this path too: `match maybe(2) { Some(value) => value, None => { t.rollback(); return None; } }`",
        ),
        (
            "fn f() -> () { loop { let t = Txn { id: 1 }; break; }; }",
            "call `t.commit()` or `t.rollback()` before the `break`",
        ),
        (
            "fn f() -> () { let mut t = Txn { id: 1 }; t = Txn { id: 2 }; t.rollback(); }",
            "end the old value before the assignment: write `t.rollback();`",
        ),
        (
            "fn f(id: Int) -> () { let items = [Txn { id: id }]; }",
            "write `for value in items { value.rollback(); }` before, or give 'items' to a function that ends it",
        ),
        (
            "fn f(id: Int) -> () { let t = maybe(id); }",
            "write `match t { Some(value) => value.rollback(), None => () };` before, or give 't' to a function that ends it",
        ),
        (
            "fn f(o: Order, p: Order) -> () { let q = if o.payment.id > 1 { o } else { o }; }",
            "call `q.payment.commit()` or `q.payment.rollback()` before, or give 'q.payment' to a function that ends it",
        ),
        (
            "fn f(items: Vec[Txn]) -> () { for t in items { t.rollback(); break; }; }",
            "take the items with `vec.take_at`, which returns the rest of them, or end every item before you leave: without `break` in the loop",
        ),
        (
            r#"
#[must_end(close)]
struct Conn { n: Int }
impl Conn { async fn close(self) -> Int { self.n } }
async fn f() -> Int { let c = Conn { n: 1 }; c.n }"#,
            "call `await c.close()` before, or give 'c' to a function that ends it",
        ),
    ];
    for (source, help) in cases {
        let (_, found) = errors(source);
        let help_of = |error: &Diagnostic| error.help.join("\n");
        assert_eq!(
            found.iter().map(help_of).collect::<Vec<_>>(),
            [help],
            "{source}"
        );
    }
}

/// The state `Conn[Closed]` has no method that ends it, so only an open one is a duty.
#[test]
fn a_state_without_a_listed_method_has_no_duty() {
    const CONN: &str = r#"
struct Closed {}
struct Open {}
#[must_end(open, close)]
struct Conn[S] { name: String, state: S }
impl Conn[Closed] { fn open(self) -> Conn[Open] { Conn { name: self.name, state: Open {} } } }
impl Conn[Open] {
    fn send(self, text: String) -> Int { string.len(text) }
    fn close(self) -> String { self.name }
}
struct Gone {}
fn connect() -> Conn[Closed] { Conn { name: "db", state: Closed {} } }
"#;
    let case = |body: &str| shown(&format!("{CONN}{body}"));
    let good =
        "fn f() -> Int { let c = connect().open(); let n = c.send(\"a\"); let _ = c.close(); n }";
    assert_eq!(case(good), Vec::<String>::new());
    let gone = "fn f() -> () { let c = Conn { name: \"x\", state: Gone {} }; }";
    assert_eq!(case(gone), Vec::<String>::new());

    let leak = case("fn f() -> Int { let c = connect().open(); c.send(\"a\") }");
    assert_eq!(leak.len(), 1, "{leak:#?}");
    assert!(leak[0].contains("'c' is lost here: a 'Conn[Open]' must be ended with `close`"));

    let after = "fn f() -> Int { let c = connect().open(); let _ = c.close(); c.send(\"a\") }";
    let (_, found) = errors(&format!("{CONN}{after}"));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].code, "E1277");
    let labels = found[0]
        .spans
        .iter()
        .filter_map(|span| span.label.as_deref());
    assert!(labels.eq([
        "'Conn[Open]' must be ended, so a value of it has one owner",
        "value moved here, into 'close'",
        "'Conn::close' ends 'self'",
    ]));
    let help = "'close' ends 'c': use the value before the call, use what the call returns, or assign a new value to 'c' first";
    assert_eq!(found[0].help, [help]);
}

#[test]
fn a_listed_method_ends_the_values_in_the_fields() {
    check(&[
        (
            "each listed method",
            r#"
#[must_end(finish, stop)]
struct Session { inner: Txn, on: Bool }
impl Session {
    fn finish(self) -> Int { self.inner.commit() }
    fn stop(self) -> Int { if self.on { return 0; } else { () }; self.inner.commit() }
}
#[must_end(release)]
struct Held[T] { value: T }
impl[T] Held[T] { fn release(self) -> T { self.value } }
fn good() -> Int { let h = Held { value: Txn { id: 1 } }; let t = h.release(); t.commit() }
fn bad() -> Int { let h = Held { value: Txn { id: 1 } }; let t = h.release(); t.id }
"#,
            &[
                "'self.inner' is lost here: a 'Txn' must be ended with `commit` or `rollback` @ return 0;: this `return` leaves 'Session::stop'",
                "'t' is lost here",
            ],
        ),
        (
            "only a listed method takes the value apart",
            r#"
#[must_end(finish)]
struct Session { inner: Txn }
impl Session { fn finish(self) -> Int { self.inner.commit() } }
fn field(s: Session) -> Int { s.inner.commit() }
fn pattern(s: Session) -> Int { let Session { inner } = s; inner.commit() }
"#,
            &[
                "E1327 cannot move 's.inner' out of 's': type 'Session' must be ended with `finish`, which needs the whole value",
                "E1327 cannot take a value of type 'Session' apart: it must be ended with `finish`, which needs the whole value",
            ],
        ),
        (
            "a `drop` method ends what is in the value",
            r#"
trait Drop[T] { fn drop(self: T) -> (); }
struct Guard { t: Txn }
impl Drop[Guard] { fn drop(self: Guard) -> () { self.t.rollback() } }
fn uses() -> Int { let g = Guard { t: Txn { id: 1 } }; g.t.read() }
struct Bad { t: Txn }
impl Drop[Bad] { fn drop(self: Bad) -> () { () } }
"#,
            &["'self.t' is lost here"],
        ),
    ]);
}

#[test]
fn a_place_where_nobody_can_check_the_end_is_an_error() {
    check(&[
        (
            "closures and function values",
            r#"
fn captures(id: Int) -> Int { let t = Txn { id: id }; let f = || t.commit(); f() }
fn look(t: Txn) -> Int { t.id }
fn value() -> Int { let f = look; f(Txn { id: 1 }) }
"#,
            &[
                "E2026 nobody can check that the closure ends 't': a 'Txn' must be ended with",
                "E2026 'look' does not end its argument 't', and a call through a function value gives the argument away: a 'Txn' must be ended with `commit` or `rollback` @ look:",
            ],
        ),
        (
            "functions as values in a function without such a value of its own",
            r#"
struct Way { end: Fn(Txn) -> Int }
fn look(t: Txn) -> Int { t.id }
fn ends(t: Txn) -> Int { t.commit() }
fn apply(end: Fn(Txn) -> Int, id: Int) -> Int { end(Txn { id: id }) }
fn argument(id: Int) -> Int { apply(look, id) + apply(ends, id) + apply(Txn::commit, id) }
fn method(id: Int) -> Int { apply(Txn::read, id) }
fn returned() -> Fn(Txn) -> Int { look }
fn branch(id: Int, all: Bool) -> Int { apply(if all { ends } else { look }, id) }
fn stored() -> Way { Way { end: look } }
fn prints(t: Txn) -> Int effects { io } capabilities { io } { println_int(t.id); t.id }
fn show(end: Fn(Txn) -> Int effects { io }) -> Int { 1 }
fn effectful() -> Int { show(prints) }
fn left(p: Pair) -> Txn { p.left }
fn part() -> Fn(Pair) -> Txn { left }
fn whole(p: Pair) -> Pair { p }
fn all() -> Fn(Pair) -> Pair { whole }
fn closure(id: Int) -> Int { apply(|t: Txn| -> Int { let n = look(t); n + t.commit() }, id) }
"#,
            &[
                "'look' does not end its argument 't'",
                "'Txn::read' does not end its argument 'self'",
                "'look' does not end its argument 't'",
                "'look' does not end its argument 't'",
                "'look' does not end its argument 't'",
                "'prints' does not end its argument 't'",
                "'left' does not end its argument 'p', and a call through a function value gives the argument away: it can hold a 'Txn'",
            ],
        ),
        (
            "`dyn` values",
            r#"
trait Look { fn look(self) -> Int; }
impl Look[Txn] { fn look(self) -> Int { self.id } }
fn made() -> Int { let d: dyn Look = Txn { id: 1 }; d.look() }
fn takes(d: dyn Look) -> Int { d.look() }
fn passes() -> Int { takes(Txn { id: 1 }) }
fn pushes(all: Vec[dyn Look]) -> Vec[dyn Look] { vec.push(all, Txn { id: 1 }) }
"#,
            &["E2026 nobody can check that a 'dyn Look' ends the value in it: a 'Txn'"; 3],
        ),
        (
            "tasks, channels and locks",
            r#"
fn sends() -> () effects { concurrency } capabilities { concurrency } {
    let made: Result[(Sender[Txn], Receiver[Txn]), ConcurrencyError] = try_buffered_channel(1);
}
fn spawns() -> Int effects { concurrency } capabilities { concurrency } {
    match try_spawn(|| Txn { id: 1 }) { Ok(_) => 1, Err(_) => 0 }
}
fn locks() -> Int effects { concurrency } capabilities { concurrency } {
    match try_new_mutex(Txn { id: 1 }) { Ok(_) => 1, Err(_) => 0 }
}
"#,
            &[
                "E2026 nobody can check the end of a value in 'Sender[Txn]'",
                "E2026 nobody can check the end of a value in 'Task[Txn]'",
                "E2026 nobody can check the end of a value in 'Mutex[Txn]'",
            ],
        ),
        (
            "a future that nobody has to await",
            r#"
async fn later(t: Txn) -> Int { t.commit() }
async fn waits() -> Int { let f = later(Txn { id: 1 }); await f }
"#,
            &["E2026 the future of 'later' can go away before it ends its value: await the call at once"],
        ),
        (
            "generic functions that drop a value",
            r#"
fn swallow[T](value: T) -> Int { let mine = value; 1 }
fn outer[T](value: T) -> Int { swallow(value) }
fn uses() -> Int { outer(Txn { id: 1 }) + outer(4) }
fn pops(items: Vec[Txn]) -> Vec[Txn] { vec.pop(items) }
fn default(value: Option[Txn]) -> Txn { value.unwrap_or(Txn { id: 1 }) }
"#,
            &[
                "E2026 'outer' does not end every value of its type parameter 'T': a 'Txn' must be ended with",
                "E2026 'pop' does not end every value of its type parameter 'T'",
                "E2026 'unwrap_or' does not end every value of its type parameter 'T'",
            ],
        ),
        (
            "maps, and functions that copy",
            r#"
fn in_a_map(values: Map[String, Txn]) -> Int { 0 }
fn sorted(items: Vec[Txn]) -> Bool { vec.any(items, |t: Txn| t.commit() > 1) }
"#,
            &[
                "E1362 'Txn' cannot be a value of a `Map`, because it has one owner",
                "E1328 'any' copies values of its type parameter 'T', but a value of type 'Txn' has a single owner",
            ],
        ),
    ]);
}

#[test]
fn the_list_names_methods_that_end_a_value() {
    check(&[
        (
            "wrong lists",
            r#"
#[must_end]
struct A { id: Int }
#[must_end(1)]
struct B { id: Int }
#[must_end(close, close)]
struct C { id: Int }
impl C { fn close(self) -> () { () } }
#[must_end(close)]
#[must_end(stop)]
struct D { id: Int }
#[must_end(close)]
fn e() -> Int { 1 }
"#,
            &[
                "E2027 `#[must_end(..)]` names no method",
                "E2027 `#[must_end(..)]` takes names of methods",
                "E2027 `close` is in the list twice",
                "E2027 `#[must_end(..)]` is there twice",
                "E2027 `#[must_end(..)]` is not supported on a function",
            ],
        ),
        (
            "wrong methods",
            r#"
trait Drop[T] { fn drop(self: T) -> (); }
#[must_end(close)]
struct A { id: Int }
impl A { fn close(self) -> () { () } }
impl Drop[A] { fn drop(self: A) -> () { () } }
#[must_end(clos)]
struct B { id: Int }
impl B { fn close(self) -> () { () } }
#[must_end(set, make)]
struct C { id: Int }
impl C { fn set(&mut self) -> () { self.id = 1; } fn make() -> Int { 1 } }
"#,
            &[
                "E2027 'A' has a `drop` method, so it cannot have `#[must_end(..)]`",
                "E2027 'B' has no method 'clos' that could end it @ clos:",
                "E2027 'set' cannot end a 'C': it takes `&mut self`, so its caller keeps the value @ set:",
                "E2027 'make' cannot end a 'C': it has no `self` @ make:",
            ],
        ),
    ]);
}

/// A copy would be a second value to end, and nobody would end what `Deserialize` or
/// `Arbitrary` make.
#[test]
fn a_type_with_the_attribute_derives_no_second_value() {
    check(&[(
        "derives",
        r#"
#[must_end(close)]
#[derive(Eq, Debug)]
struct A { id: Int }
impl A { fn close(self) -> () { () } }
#[must_end(close)]
#[derive(Clone, Deserialize, Arbitrary)]
struct B { id: Int }
impl B { fn close(self) -> () { () } }
#[derive(Clone)]
struct Outer { inner: A }
"#,
        &[
            "E1360 cannot derive `Clone` for 'B': it has `#[must_end(..)]`, and a copy would be a second value to end",
            "E1360 cannot derive `Deserialize` for 'B'",
            "E1360 cannot derive `Arbitrary` for 'B'",
            "E1359 cannot derive `Clone` for 'Outer': the field 'inner' has no `Clone`",
        ],
    )]);
}

/// `commit` does something: it ends the value.
#[test]
fn a_statement_that_ends_a_value_is_no_unused_result() {
    let source = format!(
        "{PRELUDE}
fn f(t: Txn) -> () {{ t.commit(); }}
fn g(t: Txn) -> () {{ both(t, Txn {{ id: 1 }}); }}
fn main() -> Int {{ 0 }}
"
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, source).expect("write source");
    let front = run_on_compiler_stack("must_end", move || run_frontend(&path))
        .expect("compiler thread")
        .expect("frontend");
    let found = front.diagnostics.iter().map(|found| &found.message);
    assert_eq!(found.collect::<Vec<_>>(), Vec::<&String>::new());
}
