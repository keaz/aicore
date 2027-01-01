//! The effects of `drop` methods: a function needs the effects of every written `drop`
//! that runs in it when it does not panic. A function value and a `dyn` value show in
//! their types what they let go.

use std::path::{Path, PathBuf};
use std::process::Command;

use liyana::diagnostics::Diagnostic;
use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

const PRELUDE: &str = "import std.box;
import std.concurrent;
import std.io;
import std.vec;
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Lease { id: Int }
impl Drop[Lease] { fn drop(self: Lease) -> () effects { io } capabilities { io } { print_int(self.id) } }
struct Quiet { id: Int }
impl Drop[Quiet] { fn drop(self: Quiet) -> () { () } }
struct Pair { a: Lease, b: Lease }
struct Slot[T] { item: Option[T], count: Int }
enum Spot { Taken(Lease), Free }
fn make(id: Int) -> Lease { Lease { id: id } }
fn desk(l: Lease) -> Int { l.id }
fn pass(l: Lease) -> Lease { l }
fn pick(l: Lease, m: Lease) -> (Lease, Lease) { (l, m) }
fn swallow[T](x: T) -> Int { let kept = [x]; 1 }
fn look[T](x: T) -> Int { let same = x; 1 }
fn keep[T](x: T) -> T { x }
fn main() -> Int { 0 }
";

fn write_program(source: &str) -> (TempDir, PathBuf) {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.liy");
    std::fs::write(&file, source).expect("write program");
    (dir, file)
}

fn errors(source: &str) -> Vec<Diagnostic> {
    let (_dir, file) = write_program(source);
    let front = run_on_compiler_stack("drop effects", move || run_frontend(&file));
    let front = front.expect("start the checker").expect("run the checker");
    let mut found = front.diagnostics;
    found.retain(Diagnostic::is_error);
    found
}

/// Each line that starts with `fn` is a function after [`PRELUDE`]. The comment says
/// what lets a value go in it, in the words of `E2001`. A function without one needs no
/// effects.
fn assert_places(functions: &str) {
    let found = errors(&format!("{PRELUDE}{functions}\n"));
    let mut wrong = Vec::new();
    for error in &found {
        if !["E2001", "E2009"].contains(&error.code.as_str()) {
            wrong.push(format!("{} {}", error.code, error.message));
        }
    }
    for line in functions
        .lines()
        .map(str::trim)
        .filter(|it| it.starts_with("fn "))
    {
        let (code, expected) = line.split_once("// ").unwrap_or((line, ""));
        let name = code
            .split("fn ")
            .nth(1)
            .and_then(|it| it.split(['(', '[']).next());
        let name = name.expect("a function");
        let place = format!(
            " in '{name}', and the `drop` method of 'Lease' requires undeclared effects: io"
        );
        let mut places: Vec<_> = found
            .iter()
            .filter_map(|error| error.message.strip_suffix(&place))
            .collect();
        places.sort_unstable();
        let needs_clause = found
            .iter()
            .any(|error| error.message == format!("function '{name}' uses undeclared effects: io"));
        if places.join("; ") != expected || needs_clause == expected.is_empty() {
            wrong.push(format!("{code}: {places:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_owner_of_a_value_needs_the_effects_of_its_drop() {
    assert_places(
        "fn reads(l: Lease) -> Int { l.id + desk(l) }
        fn returns() -> Lease { let g = make(1); g }
        fn returns_new() -> Lease { Lease { id: 1 } }
        fn hands_over() -> Lease { pass(make(1)) }
        fn quiet() -> Int { let q = Quiet { id: 1 }; q.id }
        fn local() -> Int { let g = make(1); g.id } // 'g' goes away
        fn two() -> Int { let g = make(1); let h = make(2); g.id + h.id } // 'g' goes away; 'h' goes away
        fn second_name(l: Lease) -> Int { let g = l; g.id }
        fn takes(l: Lease) -> Int { let v = [l]; v.len() } // 'v' goes away
        fn some_of(l: Lease) -> Int { let o = Some(l); 1 }
        fn argument() -> Int { desk(make(1)) } // a value that nothing keeps goes away
        fn field_of_new() -> Int { make(1).id } // a value that nothing keeps goes away
        fn statement() -> () { make(1); } // a value that nothing keeps goes away
        fn discarded() -> () { let _ = make(1); } // a value that nothing keeps goes away
        fn inner() -> Int { let n = { let g = make(1); g.id }; n } // 'g' goes away
        fn replaced() -> Lease { let mut g = make(1); g = make(2); g } // the old value of 'g' goes away
        fn refilled(l: Lease) -> (Lease, Lease) { let mut g = l; let old = g; g = make(2); (old, g) }",
    );
}

/// A variable that owns a value on one path only has nothing to let go on the other one.
#[test]
fn a_value_that_one_path_makes_and_gives_away_is_gone() {
    assert_places(
        "fn made_and_given(l: Lease, c: Bool) -> Vec[Lease] { let mut g = l; let mut v: Vec[Lease] = []; if c { g = make(2); v = vec.push(v, g); }; v }
        fn made(l: Lease, c: Bool) -> Int { let mut g = l; if c { g = make(2); }; 1 } // 'g' goes away
        fn given(c: Bool) -> Vec[Lease] { let mut g = make(1); let mut v: Vec[Lease] = []; if c { v = vec.push(v, g); }; v } // 'g' goes away
        fn each_turn(l: Lease, n: Int) -> Vec[Lease] { let mut g = l; let mut v: Vec[Lease] = []; for i in 0..n { for k in 0..2 { print(k); }; g = make(i); v = vec.push(v, g); }; v }
        fn some_turns(l: Lease, n: Int) -> Vec[Lease] { let mut g = l; let mut v: Vec[Lease] = []; for i in 0..n { g = make(i); if i > 1 { v = vec.push(v, g); }; }; v } // 'g' goes away; the old value of 'g' goes away
        fn print(n: Int) -> () { () }",
    );
}

/// Each level was twice the work before, so 30 of them did not end.
#[test]
fn nested_loops_do_not_double_the_work() {
    let filled: String = (0..30)
        .map(|it| format!("d{it} = Some(make({it}));"))
        .collect();
    let loops = (0..30).fold(filled, |inner, depth| {
        format!("for i{depth} in 0..2 {{ let mut d{depth}: Option[Lease] = None(); {inner} }};")
    });
    let found = errors(&format!("{PRELUDE}fn deep() -> Int {{ {loops} 1 }}\n"));
    let of_variable = |error: &&Diagnostic| error.message.starts_with("'d");
    assert_eq!(found.iter().filter(of_variable).count(), 30, "{found:#?}");
}

#[test]
fn parts_of_a_value_count() {
    assert_places(
        "fn struct_with() -> Int { let p = Pair { a: make(1), b: make(2) }; p.a.id } // 'p' goes away
        fn first(p: Pair) -> Lease { p.a }
        fn first_of_new() -> Lease { let p = Pair { a: make(1), b: make(2) }; p.a } // the rest of 'p' goes away
        fn first_of_call() -> Lease { first(Pair { a: make(1), b: make(2) }) } // a value that nothing keeps goes away
        fn part_of_parameter(l: Lease) -> Int { let p = Pair { a: l, b: make(2) }; p.a.id } // the rest of 'p' goes away
        fn element(v: Vec[Lease]) -> Int { v[0].id }
        fn both(p: Pair) -> (Lease, Lease) { (p.a, p.b) }
        fn swapped(p: Pair) -> Pair { let Pair { a, b } = p; Pair { a: b, b: a } }
        fn half(p: Pair) -> Lease { let (a, b) = both(p); a } // 'b' goes away
        fn options() -> Int { let o = Some(make(1)); 1 } // 'o' goes away
        fn empty() -> Int { let o: Option[Lease] = None; 1 }
        fn vectors() -> Int { let v = [make(1), make(2)]; v.len() } // 'v' goes away
        fn boxes() -> Int { let b = box.new_box(make(1)); 1 } // 'b' goes away
        fn field_replaced(p: Pair) -> Pair { let mut q = p; q.a = make(3); q } // the old value of 'q.a' goes away
        fn field_refilled(p: Pair) -> (Lease, Pair) { let mut q = p; let a = q.a; q.a = make(3); (a, q) }",
    );
}

#[test]
fn every_path_counts() {
    assert_places(
        "fn on_one_path(l: Lease, keep: Bool) -> Option[Lease] { if keep { Some(l) } else { None } } // 'l' goes away
        fn on_both_paths(l: Lease, first: Bool) -> Lease { if first { l } else { pass(l) } }
        fn early(b: Bool) -> Option[Lease] { let g = make(1); if b { return None; }; Some(g) } // 'g' goes away
        fn with_error(r: Result[Int, Int]) -> Result[Lease, Int] { let g = make(1); let n = r?; Ok(g) } // 'g' goes away
        fn before_the_error(r: Result[Int, Int]) -> Result[Lease, Int] { let n = r?; let g = make(n); Ok(g) }
        fn matched(o: Option[Lease]) -> Lease { match o { Some(l) => l, None => make(0) } }
        fn unmatched(o: Option[Lease]) -> Int { match o { Some(l) => l.id, None => 0 } }
        fn payload(s: Spot) -> Option[Lease] { match s { Taken(l) => Some(l), Free => None } }
        fn turns(n: Int) -> Int { let mut i = 0; while i < n { let g = make(i); i = i + g.id; }; i } // 'g' goes away
        fn first_turn() -> Lease { loop { let g = make(1); break g; } }
        fn stops(n: Int) -> Int { for i in 0..n { let g = make(i); if g.id > 2 { break; }; }; n } // 'g' goes away
        fn all_items(v: Vec[Lease]) -> Vec[Lease] { let mut out = vec.new_vec(); for l in v { out = vec.push(out, l); }; out }
        fn read_items(v: Vec[Lease]) -> Int { let mut n = 0; for l in v { n = n + l.id; }; n } // the items of the loop go away",
    );
}

#[test]
fn an_early_exit_ends_the_finished_operands() {
    assert_places(
        "struct Num { l: Lease, n: Int }
        fn num(ok: Bool) -> Result[Int, String] { if ok { Ok(1) } else { Err(\"no\") } }
        fn build(l: Lease, n: Int) -> Num { Num { l: l, n: n } }
        fn field() -> Result[Num, String] { Ok(Num { l: make(1), n: num(true)? }) } // a value goes away when an operand after it leaves early
        fn argument() -> Result[Num, String] { Ok(build(make(1), num(true)?)) } // a value goes away when an operand after it leaves early
        fn parameter(l: Lease) -> Result[Num, String] { Ok(build(l, num(true)?)) } // a value goes away when an operand after it leaves early
        fn element() -> Result[Vec[Lease], String] { Ok([make(1), make(num(true)?)]) } // a value goes away when an operand after it leaves early
        fn tuple() -> Result[(Lease, Int), String] { Ok((make(1), num(true)?)) } // a value goes away when an operand after it leaves early
        fn value(f: Fn(Lease, Int) -> Num) -> Result[Num, String] { Ok(f(make(1), num(true)?)) } // a value goes away when an operand after it leaves early
        fn stops() -> Int { loop { let n = build(make(1), { break; }); let _ = pass(n.l); }; 1 } // a value goes away when an operand after it leaves early
        fn exit_first() -> Result[Num, String] { Ok(Num { n: num(true)?, l: make(1) }) }
        fn exit_before() -> Result[Num, String] { let n = num(true)?; Ok(build(make(1), n)) }
        fn no_exit(b: Bool) -> Num { build(make(1), if b { 1 } else { 2 }) }",
    );
}

#[test]
fn a_call_with_a_type_argument_needs_the_effects_of_what_it_lets_go() {
    assert_places(
        "fn generic[T](x: T) -> Int { swallow(x) }
        fn with_int() -> Int { swallow(1) + generic(2) }
        fn looks_only(l: Lease) -> Int { look(l) }
        fn with_lease(l: Lease) -> Int { swallow(l) } // 'swallow' lets a value go
        fn through_two(l: Lease) -> Int { generic(l) } // 'generic' lets a value go
        fn inside(l: Lease) -> Int { swallow(Some(l)) } // 'swallow' lets a value go
        fn kept(l: Lease) -> Lease { keep(l) }
        fn cleared(v: Vec[Lease]) -> Vec[Lease] { vec.clear(v) } // 'clear' lets a value go
        fn pushed(v: Vec[Lease]) -> Vec[Lease] { vec.push(v, make(1)) }
        fn taken(v: Vec[Lease]) -> (Option[Lease], Vec[Lease]) { vec.take_at(v, 0) }",
    );
}

#[test]
fn an_associated_type_stands_for_what_the_impl_says() {
    assert_places(
        "trait Source[S] { type Item; fn item(self: S) -> Self::Item; }
        struct Desk { id: Int }
        impl Source[Desk] { type Item = Lease; fn item(self: Desk) -> Lease { make(self.id) } }
        struct Counter { id: Int }
        impl Source[Counter] { type Item = Int; fn item(self: Counter) -> Int { self.id } }
        fn skip_one[S: Source](s: S) -> Int { let x = s.item(); 1 }
        fn next_one[S: Source](s: S) -> S::Item { s.item() }
        fn skip_int(c: Counter) -> Int { skip_one(c) }
        fn skip_lease(d: Desk) -> Int { skip_one(d) } // 'skip_one' lets a value go
        fn next_lease(d: Desk) -> Lease { next_one(d) }",
    );
}

#[test]
fn a_method_of_a_trait_counts_for_all_its_impls() {
    assert_places(
        "struct A { n: Int }
        struct B { n: Int }
        trait Bite { fn eat(self: Self, l: Lease, into: Vec[Lease]) -> Vec[Lease]; }
        impl Bite[A] { fn eat(self: A, l: Lease, into: Vec[Lease]) -> Vec[Lease] { vec.push(into, l) } }
        impl Bite[B] { fn eat(self: B, l: Lease, into: Vec[Lease]) -> Vec[Lease] { into } }
        trait Chew[T] { fn chew(self: T, l: Lease) -> Vec[Lease]; }
        impl Chew[A] { fn chew(self: A, l: Lease) -> Vec[Lease] { [l] } }
        impl Chew[B] { fn chew(self: B, l: Lease) -> Vec[Lease] { [] } }
        trait Swap[T] { fn swap(self: T, l: Lease) -> Lease; }
        impl Swap[A] { fn swap(self: A, l: Lease) -> Lease { l } }
        trait Peek[T] { fn peek(self: T, l: Lease) -> Int; }
        impl Peek[A] { fn peek(self: A, l: Lease) -> Int { l.id } }
        impl Peek[B] { fn peek(self: B, l: Lease) -> Int { self.n } }
        fn through_dyn(d: dyn Bite, l: Lease) -> Vec[Lease] { d.eat(l, vec.new_vec()) } // 'eat' lets a value go
        fn through_bound[T: Chew](t: T, l: Lease) -> Vec[Lease] { t.chew(l) } // 'chew' lets a value go
        fn known(a: A, l: Lease) -> Vec[Lease] { a.eat(l, vec.new_vec()) }
        fn swaps[T: Swap](t: T, l: Lease) -> Lease { t.swap(l) }
        fn peeks[T: Peek](t: T, l: Lease) -> Int { t.peek(l) }",
    );
}

#[test]
fn a_method_with_a_contract_gives_its_result_to_the_caller() {
    assert_places(
        "trait Shelf {
            fn lend(self: Self) -> Lease ensures result.id > 0;
            fn swap(self: Self, l: Lease) -> Lease requires l.id > 0 ensures result.id > 0;
        }
        struct One { n: Int }
        impl Shelf[One] { fn lend(self: One) -> Lease { make(self.n) } fn swap(self: One, l: Lease) -> Lease { l } }
        struct Two { l: Lease }
        impl Shelf[Two] {
            fn lend(self: Two) -> Lease ensures result.id > 1 { make(self.l.id + 1) }
            fn swap(self: Two, l: Lease) -> Lease { make(l.id + 1) }
        }
        fn reads(d: dyn Shelf) -> Int { d.lend().id } // a value that nothing keeps goes away
        fn gets(d: dyn Shelf) -> Lease { d.lend() }
        fn swaps(d: dyn Shelf, l: Lease) -> Lease { d.swap(l) } // a value that nothing keeps goes away",
    );
}

/// `impl Drop[Keep[Int]]` says nothing about a `Keep[T]`, so the caller decides.
#[test]
fn a_drop_for_one_type_of_a_generic_struct_counts_where_the_type_is_known() {
    let source = "struct Keep[T] { v: T, n: Int }
        impl Drop[Keep[Int]] { fn drop(self: Keep[Int]) -> () effects { io } capabilities { io } { print_int(self.v) } }
        fn apart[T](k: Keep[T]) -> Int { let Keep { v, n } = k; n }
        fn held[T](k: Keep[T]) -> Int { let all = [k]; all.len() }
        fn text() -> Int { held(Keep { v: 1.5, n: 1 }) + apart(Keep { v: true, n: 1 }) }";
    let found = errors(&format!("{PRELUDE}{source}\n"));
    assert!(found.is_empty(), "{found:#?}");
    assert_error(
        &format!("{source} fn number() -> Int {{ held(Keep {{ v: 1, n: 1 }}) }}"),
        "E2001",
        "'held' lets a value go in 'number', and the `drop` method of 'Keep[Int]' requires",
        "add `effects { io }`",
    );
    // The struct of a `let` with a pattern has no name in the program.
    assert_error(
        &format!("{source} fn apart_int(id: Int) -> Int {{ let Keep {{ v, n }} = Keep {{ v: id, n: 1 }}; n }}"),
        "E2001",
        "a value that nothing keeps goes away in 'apart_int'",
        "add `effects { io }`",
    );
}

#[test]
fn an_iterator_without_items_lets_nothing_go() {
    assert_places(
        "fn gather[I: Iterator](it: I) -> Vec[I::Item] { let mut out: Vec[I::Item] = vec.new_vec(); for x in it { out = vec.push(out, x); }; out }
        fn count[I: Iterator](it: I) -> Int { let mut n = 0; for x in it { n = n + 1; }; n }
        fn collected() -> Vec[Lease] { gather([make(1), make(2)].iter()) }
        fn counted() -> Int { count([make(1), make(2)].iter()) } // 'count' lets a value go
        fn numbers() -> Int { count([1, 2].iter()) }
        fn some_of() -> Vec[Lease] { gather([make(1), make(2)].iter().take(1)) } // 'gather' lets a value go",
    );
}

/// The errors of the program as `code message`, with the help that has `help`.
fn assert_error(source: &str, code: &str, message: &str, help: &str) {
    let found = errors(&format!("{PRELUDE}{source}\n"));
    let is_it = |it: &&Diagnostic| {
        it.code == code
            && it.message.contains(message)
            && it.help.iter().any(|line| line.contains(help))
    };
    assert!(found.iter().any(|it| is_it(&it)), "{source}: {found:#?}");
}

#[test]
fn a_closure_shows_what_it_lets_go() {
    let call = "fn call(f: Fn() -> Int) -> Int { f() }";
    assert_error(
        &format!("{call} fn run(l: Lease) -> Int {{ call(|| l.id) }}"),
        "E2016",
        "io",
        "the closure owns 'l', and the `drop` method of 'Lease' has the effects io",
    );
    assert_error(
        &format!("{call} fn run() -> Int {{ call(|| {{ let g = make(1); g.id }}) }}"),
        "E2016",
        "io",
        "in the closure 'g' goes away, and the `drop` method of 'Lease' has the effects io",
    );
    let allowed =
        "fn call(f: Fn() -> Int effects { io }) -> Int effects { io } capabilities { io } { f() }
        fn run(l: Lease) -> Int effects { io } capabilities { io } { call(|| l.id) }
        fn quiet(q: Quiet) -> Int { let f = || q.id; f() }
        fn gives(id: Int) -> Lease { let f = || make(id); f() }";
    let found = errors(&format!("{PRELUDE}{allowed}\n"));
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_function_value_owns_its_arguments() {
    let call = "fn call(f: Fn(Lease) -> Int, l: Lease) -> Int { f(l) }";
    assert_error(
        &format!("{call} fn run(l: Lease) -> Int {{ call(desk, l) }}"),
        "E2016",
        "found 'Fn(Lease) -> Int effects { io }'",
        "as a value, 'desk' owns its arguments, and the `drop` method of 'Lease' has the effects io",
    );
    let allowed = "fn call(f: Fn(Lease) -> Int effects { io }, l: Lease) -> Int effects { io } capabilities { io } { f(l) }
        fn run(l: Lease) -> Int effects { io } capabilities { io } { call(desk, l) }
        fn change(f: Fn(Lease) -> Lease, l: Lease) -> Lease { f(l) }
        fn gives_back(l: Lease) -> Lease { change(pass, l) }";
    let found = errors(&format!("{PRELUDE}{allowed}\n"));
    assert!(found.is_empty(), "{found:#?}");
}

/// Each line has the clause of a contract. The comment says what lets a value go in it,
/// in the words of `E2002`.
#[test]
fn a_contract_runs_no_drop_with_effects() {
    let prelude = format!(
        "{PRELUDE}trait Make[T] {{ fn build() -> T; }}
        impl Make[Lease] {{ fn build() -> Lease {{ make(9) }} }}
        fn count[T](items: Vec[T]) -> Int {{ items.len() }}
        fn all(p: Fn(Int) -> Bool) -> Bool {{ p(1) }}
        fn built[T: Make](x: Int) -> Int requires count([T::build()]) > 0 {{ x }}
        fn behind[T: Make](x: Int) -> Int {{ built::[T](x) }}
        struct Shelf[T: Make] {{ n: Int, items: Vec[T] }} invariant count([T::build()]) > n
        fn shelf[T: Make]() -> Shelf[T] {{ Shelf {{ n: 0, items: [] }} }}
        "
    );
    let cases = "fn f(n: Int) -> Int requires make(n).id > 0 { n } // a value that nothing keeps goes away
        fn f(n: Int) -> Int ensures desk(make(result)) > 0 { n } // a value that nothing keeps goes away
        fn f(n: Int) -> Int ensures result >= old(make(n).id) { n } // a value that nothing keeps goes away
        fn f(n: Int) -> Int requires ({ let g = make(n); g.id > 0 }) { n } // 'g' goes away
        fn f(n: Int) -> Int requires forall i in 0..n { make(i).id >= 0 } { n } // a value that nothing keeps goes away
        fn f(l: Lease) -> Int requires count([l, make(1)]) > 0 { l.id } // a value that nothing keeps goes away
        fn f(n: Int) -> Int effects { io } capabilities { io } requires make(n).id > 0 { n } // a value that nothing keeps goes away
        struct Seat { n: Int } invariant make(n).id > 0 // a value that nothing keeps goes away
        type Seat = Int where make(self).id > 0; // a value that nothing keeps goes away
        newtype Seat = Int where Lease { id: self }.id > 0; // a value that nothing keeps goes away
        type Seat = Int where Quiet { id: self }.id > 0;
        fn f(n: Int) -> () { let mut i = 0; while i < n invariant make(i).id >= 0 { i += 1; } } // a value that nothing keeps goes away
        fn f(n: Int) -> () { let mut i = 0; while i < n decreases make(n).id - i { i += 1; } } // a value that nothing keeps goes away
        fn f(n: Int) -> Int decreases make(n).id { if n <= 0 { 0 } else { f(n - 1) } } // a value that nothing keeps goes away
        trait Rule { fn go(self: Self, n: Int) -> Int requires make(n).id > 0; } impl Rule[Quiet] { fn go(self: Quiet, n: Int) -> Int { n } } // a value that nothing keeps goes away
        fn f() -> Int { built::[Lease](1) } // 'built' runs a contract that lets a value go
        fn f() -> Int { behind::[Lease](1) } // 'behind' runs a contract that lets a value go
        fn f() -> Shelf[Lease] { shelf() } // 'shelf' runs a contract that lets a value go
        fn f() -> Shelf[Lease] { Shelf { n: 0, items: [] } } // 'Shelf' runs a contract that lets a value go
        fn f(n: Int) -> Int requires Quiet { id: n }.id > 0 { n }
        fn f(l: Lease) -> Int requires desk(l) > 0 && count([l]) > 0 && Some(l).is_some() { l.id }
        fn f(n: Int) -> Lease ensures result.id == n && count([result]) > 0 { make(n) }
        fn f(l: Lease) -> Int requires all(|x: Int| -> Bool { l.id > x }) { l.id }
        fn f(l: Lease) -> Int { let mut i = 0; while i < l.id invariant l.id > 0 decreases l.id - i { i += 1; }; i }
        struct Seat { l: Lease } invariant l.id > 0 && count([l]) > 0";
    let mut wrong = Vec::new();
    for case in cases.lines() {
        let (code, expected) = case.trim().split_once("// ").unwrap_or((case, ""));
        let expected = match expected {
            "" => String::new(),
            place => format!(
                "E2002 contracts must be pure: {place}, and the `drop` method of 'Lease' has the effects io"
            ),
        };
        let found = errors(&format!("{prelude}{code}\n"));
        let found = found.iter().map(|it| format!("{} {}", it.code, it.message));
        let found = found.collect::<Vec<_>>().join("; ");
        if found != expected {
            wrong.push(format!("{code}: {found}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_error(
        "fn f(n: Int) -> Int requires (|| -> Bool { make(n).id > 0 })() { n }",
        "E2002",
        "contracts must be pure; effectful call found",
        "in the closure a value that nothing keeps goes away, and the `drop` method of 'Lease' has the effects io",
    );
}

/// The effects of `drop` need a second check of a function with such a place, and of all
/// functions when there is another error. It proves the operations like the first one.
#[test]
fn a_missing_effect_changes_nothing_for_a_total_function() {
    let total = |body: &str| {
        format!(
            "{PRELUDE}total fn up_to(n: Int) -> Int requires n >= 0 {{
                {body}
                let mut i = 0;
                while i < n decreases n - i {{ i += 1; }};
                i
            }}
            fn quiet() -> Int {{ let g = make(1); g.id }}\n"
        )
    };
    let missing = ["E2001", "E2001", "E2009"];
    for (source, more) in [
        (total(""), vec![]),
        (total("let g = Lease { id: n };"), missing.to_vec()),
        (total("") + "fn wrong() -> Int { true }\n", vec!["E1202"]),
    ] {
        let found = errors(&source);
        let mut codes: Vec<_> = found.iter().map(|error| error.code.as_str()).collect();
        codes.sort_unstable();
        let mut expected = [missing.to_vec(), more].concat();
        expected.sort_unstable();
        assert_eq!(codes, expected, "{found:#?}");
    }
}

#[test]
fn an_inherited_method_names_the_trait() {
    let source = "trait Count[T] { fn count(self: T) -> Int { let v = [self]; vec.vec_len(v) } }
        impl Count[Lease] { }";
    assert_error(
        source,
        "E2001",
        "the default body of 'Count::count' lets a value go in 'Lease::count'",
        "add `effects { io }` on 'count' in the trait 'Count'",
    );
    // The function has one error for the effect and one for the capability.
    let found = errors(&format!("{PRELUDE}{source}\n"));
    let codes: Vec<_> = found.iter().map(|it| it.code.as_str()).collect();
    assert_eq!(codes, ["E2001", "E2009"], "{found:#?}");
    assert!(found[0].suggested_fixes.is_empty(), "{found:#?}");
    let fixes = found[1].suggested_fixes.iter();
    let fixes: Vec<_> = fixes.map(|it| it.replacement.as_deref()).collect();
    assert_eq!(fixes, [Some(" capabilities { io }")]);
    let expected = "the default body of 'Count::count' lets a value go in 'Lease::count', and the `drop` method of 'Lease' requires capability 'io'";
    assert_eq!(found[1].message, expected);
    let expected = "declare `capabilities { io }` on 'Count::count'";
    assert_eq!(found[1].help[0], expected);
}

#[test]
fn a_dyn_value_needs_a_method_with_the_effects() {
    let impls = "impl Named[Lease] { fn number(self: Lease) -> Int { self.id } }
        impl Named[Quiet] { fn number(self: Quiet) -> Int { self.id } }
        fn quiet(q: Quiet) -> dyn Named { q }
        fn hide(l: Lease) -> dyn Named { l }
        struct Wrapper[T] { item: T }
        impl[T] Named[Wrapper[T]] { fn number(self: Wrapper[T]) -> Int { 1 } }
        fn wrap[T](x: T) -> dyn Named { Wrapper { item: x } }
        fn through(l: Lease) -> dyn Named { wrap(l) }";
    let hides = format!("trait Named {{ fn number(self: Self) -> Int; }} {impls}");
    let found = errors(&format!("{PRELUDE}{hides}\n"));
    let codes: Vec<_> = found.iter().map(|it| it.code.as_str()).collect();
    assert_eq!(codes, ["E2018", "E2018"], "{found:#?}");
    assert_error(
        &hides,
        "E2018",
        "a 'dyn Named' value would hide the effects of the `drop` method of 'Lease': io",
        "declare `effects { io }` on a method of 'Named'",
    );
    for shows in [
        "trait Named { fn number(self: Self) -> Int effects { io }; }",
        "trait Loud { fn say(self: Self) -> Int effects { io }; }
        impl Loud[Lease] { fn say(self: Lease) -> Int { 1 } }
        impl Loud[Quiet] { fn say(self: Quiet) -> Int { 1 } }
        impl[T] Loud[Wrapper[T]] { fn say(self: Wrapper[T]) -> Int { 1 } }
        trait Named: Loud { fn number(self: Self) -> Int; }",
    ] {
        let found = errors(&format!("{PRELUDE}{shows} {impls}\n"));
        assert!(found.is_empty(), "{shows}: {found:#?}");
    }
}

#[test]
fn a_total_function_runs_no_drop_that_can_panic() {
    let prelude = "struct Bomb { id: Int }
        trait End[T] { fn end(self: T) -> (); }
        impl Drop[Bomb] { fn drop(self: Bomb) -> () effects { panic } { if self.id > 1 { panic(\"late\") } else { () } } }";
    assert_error(
        &format!("{prelude} total fn f() -> Int {{ let b = Bomb {{ id: 1 }}; b.id }}"),
        "E2012",
        "total function 'f' runs the `drop` method of 'Bomb', which may panic",
        "remove `total`",
    );
}

/// The end of a value runs `drop` of the trait `Drop`, in one form only.
#[test]
fn another_form_of_drop_is_reported() {
    let lease = "struct Lease { id: Int }\nfn main() -> Int { let l = Lease { id: 1 }; l.id }";
    let in_trait = |method: &str| format!("trait Drop[T] {{ {method} }}\n{lease}\n");
    let own = |of_impl: &str, method: &str| format!("{of_impl} {{ {method} }}\n{lease}\n");
    let not_run = "the end of a value does not run this method `drop`: it is not in an";
    for (source, is_error, message) in [
        (
            in_trait("fn close(self: T) -> ();"),
            true,
            "the trait `Drop` has no method `drop`",
        ),
        (
            in_trait("async fn drop(self: T) -> ();"),
            true,
            "is `async`",
        ),
        (
            in_trait("fn drop[U](self: T) -> ();"),
            true,
            "has type parameters of its own",
        ),
        (
            in_trait("fn drop(self: T, why: Int) -> ();"),
            true,
            "does not take the value alone",
        ),
        (
            in_trait("fn drop(n: Int) -> ();"),
            true,
            "does not take the value alone",
        ),
        (
            in_trait("fn drop() -> ();"),
            true,
            "does not take the value alone",
        ),
        (
            in_trait("fn drop(self: T) -> Int;"),
            true,
            "returns a value",
        ),
        (
            own("impl Lease", "fn drop(self) -> () { () }"),
            false,
            &format!("{not_run} `impl Drop[Lease]`"),
        ),
        (
            own(
                "struct Box2[T] { t: T }\nimpl[T] Box2[T]",
                "fn drop(self: Box2[T]) -> () { () }",
            ),
            false,
            &format!("{not_run} `impl[T] Drop[Box2[T]]`"),
        ),
        (in_trait("fn drop(self: T) -> ();"), false, ""),
        (in_trait("fn drop(self) -> ();"), false, ""),
        (in_trait("fn drop(&mut self) -> ();"), false, ""),
        (
            in_trait("fn drop(self: T) -> (); fn more(self: T) -> Int;"),
            false,
            "",
        ),
        (
            format!("trait Drop {{ fn drop(self: Self) -> (); }}\n{lease}\n"),
            false,
            "",
        ),
        (own("impl Lease", "fn drop(self) -> Int { 1 }"), false, ""),
        (
            own("impl Lease", "fn drop(self, n: Int) -> () { () }"),
            false,
            "",
        ),
        (
            own(
                "trait Bin[T] { fn drop(self: T) -> (); }\nimpl Bin[Lease]",
                "fn drop(self: Lease) -> () { () }",
            ),
            false,
            "",
        ),
    ] {
        let (_dir, file) = write_program(&source);
        let front = run_on_compiler_stack("form of drop", move || run_frontend(&file));
        let mut found = front
            .expect("start the checker")
            .expect("run the checker")
            .diagnostics;
        found.retain(|it| it.code == "E1342" || it.is_error());
        if message.is_empty() {
            assert!(found.is_empty(), "{source}: {found:#?}");
            continue;
        }
        assert_eq!(found.len(), 1, "{source}: {found:#?}");
        assert_eq!(
            (&*found[0].code, found[0].is_error()),
            ("E1342", is_error),
            "{source}"
        );
        assert!(found[0].message.contains(message), "{source}: {found:#?}");
        assert!(found[0].help[0].contains("Drop["), "{source}: {found:#?}");
    }
}

/// The end of a value counts like a call of its `drop` method.
#[test]
fn a_circle_through_a_drop_method_is_found() {
    let prelude = "import std.vec;
        trait Drop[T] { fn drop(self: T) -> (); }
        struct P { k: Int }
        struct Holder { p: P, n: Int }
        trait Shown { fn text(self: Self) -> Int; }
        impl Shown[P] { fn text(self: P) -> Int { self.k } }
        total fn show(d: dyn Shown) -> Int { 1 }
        total fn swallow[T](x: T) -> Int { 1 }
        fn main() -> Int { go(3) - 3 }";
    let back = "impl Drop[P] { total fn drop(self: P) -> () { let _ = go(self.k); } }";
    let plain_back = "impl Drop[P] { fn drop(self: P) -> () { let _ = go(self.k); } }";
    let quiet = "impl Drop[P] { total fn drop(self: P) -> () { () } }";
    let plain_quiet = "impl Drop[P] { fn drop(self: P) -> () { () } }";
    let again = "impl Drop[P] { total fn drop(self: P) -> () { let _ = P { k: self.k }; } }";
    let in_go = "(go -> P::drop -> go)";
    let cases = [
        (back, "total fn go(n: Int) -> Int { let p = P { k: n }; n }", "E2014", in_go),
        (plain_back, "total fn go(n: Int) -> Int { let p = P { k: n }; n }", "E2014", in_go),
        (back, "total fn go(n: Int) -> Int { P { k: n }.k }", "E2014", in_go),
        (back, "total fn go(n: Int) -> Int { let h = Holder { p: P { k: n }, n: n }; h.n }", "E2014", in_go),
        (back, "total fn go(n: Int) -> Int { Some(P { k: n }).is_some(); n }", "E2014", in_go),
        (back, "total fn go(n: Int) -> Int { let d: dyn Shown = P { k: n }; n }", "E2014", in_go),
        (back, "total fn go(n: Int) -> Int { show(P { k: n }) }", "E2014", in_go),
        (back, "total fn make(n: Int) -> dyn Shown { P { k: n } }
            total fn go(n: Int) -> Int { let d = make(n); n }", "E2014", in_go),
        (back, "total fn go(n: Int) -> Int { swallow(P { k: n }) }", "E2014", in_go),
        (back, "total fn go(n: Int) -> Int { let p = P { k: n }; let f = |x: Int| -> Int { p.k }; n }", "E2014", in_go),
        (back, "total fn make(n: Int) -> Fn(Int) -> Int { let p = P { k: n }; |x: Int| -> Int { p.k } }
            total fn go(n: Int) -> Int { let f = make(n); n }", "E2014", in_go),
        (back, "total fn help(n: Int) -> Int { let p = P { k: n }; n }
            total fn go(n: Int) -> Int { help(n) }", "E2014", "(help -> P::drop -> go -> help)"),
        // A measure is not compared there.
        (back, "total fn go(n: Int) -> Int decreases n { let p = P { k: n }; if n <= 0 { 0 } else { go(n - 1) } }", "E2014", in_go),
        (plain_back, "fn go(n: Int) -> Int decreases n { let p = P { k: n }; if n <= 0 { 0 } else { go(n - 1) } }", "E4011", in_go),
        (plain_back, "fn go(n: Int) -> Int decreases n { let v = [P { k: n }]; if n <= 0 { 0 } else { go(n - 1) } }", "E4011", in_go),
        (plain_back, "fn help(n: Int) -> Int { let p = P { k: n }; n }
            fn go(n: Int) -> Int decreases n { if n <= 0 { help(1) } else { go(n - 1) } }", "E4011", "(go -> help -> P::drop -> go)"),
        // `go` is not on the circle, but it does not end either.
        (again, "total fn go(n: Int) -> Int { let p = P { k: n }; n }", "E2014", "(P::drop -> P::drop)"),
        (plain_quiet, "total fn go(n: Int) -> Int { let p = P { k: n }; n }", "E2013", "'p' goes away, and the `drop` method of 'P' is not `total`"),
        // Nothing leads back, or the value goes away somewhere else.
        (quiet, "total fn go(n: Int) -> Int { let p = P { k: n }; p.k }", "", ""),
        (plain_quiet, "total fn make(n: Int) -> P { P { k: n } }
            total fn read(p: P) -> Int { p.k }
            total fn go(n: Int) -> Int { n }", "", ""),
        (plain_quiet, "fn go(n: Int) -> Int decreases n { let p = P { k: n }; if n <= 0 { 0 } else { go(n - 1) } }", "", ""),
        (plain_back, "fn go(n: Int) -> Int { if n <= 0 { return 0; }; let p = P { k: n - 1 }; n }
            fn count(n: Int) -> Int decreases n { if n <= 0 { go(2) } else { count(n - 1) } }", "", ""),
    ];
    for (method, functions, code, message) in cases {
        let found = errors(&format!("{prelude}\n{method}\n{functions}\n"));
        match code {
            "" => assert!(found.is_empty(), "{functions}: {found:#?}"),
            code => {
                assert_eq!(found.len(), 1, "{functions}: {found:#?}");
                let (error, help) = (&found[0], &found[0].help);
                assert_eq!(error.code, code, "{functions}: {error:#?}");
                assert!(error.message.contains(message), "{functions}: {error:#?}");
                assert!(help.iter().any(|it| it.contains("drop")), "{help:?}");
            }
        }
    }
}

#[test]
fn the_clause_of_the_impl_counts() {
    // `Quiet::drop` has no effects, although the trait allows `io`.
    let source = "fn end(q: Quiet) -> Int { let v = [q]; v.len() }";
    let found = errors(&format!("{PRELUDE}{source}\n"));
    assert!(found.is_empty(), "{found:#?}");
}

/// Runs the program with `liyana run` and returns what it prints.
fn run(source: &str) -> String {
    let (dir, file) = write_program(source);
    let output = Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .current_dir(dir.path())
        .env(
            "LIYANA_STD_ROOT",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("std"),
        )
        .output()
        .expect("run aic");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// What the check says fits with what the program does: a function without a clause ends
/// no lease between the lines `<` and `>`, and one with a clause does.
#[test]
fn a_function_without_the_effect_runs_no_drop() {
    let prelude = PRELUDE.replace("fn main() -> Int { 0 }", "");
    let source = format!(
        "{prelude}
        fn first(p: Pair) -> Lease {{ p.a }}
        fn second_name(l: Lease) -> Int {{ let g = l; g.id }}
        fn some_of(l: Lease) -> Int {{ let o = Some(l); 1 }}
        fn element(v: Vec[Lease]) -> Int {{ v[0].id }}
        fn all_items(v: Vec[Lease]) -> Vec[Lease] {{ let mut out = vec.new_vec(); for l in v {{ out = vec.push(out, l); }}; out }}
        fn takes(l: Lease) -> Int effects {{ io }} capabilities {{ io }} {{ let v = [l]; v.len() }}
        fn half(p: Pair) -> Lease effects {{ io }} capabilities {{ io }} {{ let (a, b) = (p.a, p.b); a }}
        fn read_items(v: Vec[Lease]) -> Int effects {{ io }} capabilities {{ io }} {{ let mut n = 0; for l in v {{ n = n + l.id; }}; n }}
        fn on_one_path(l: Lease, keep: Bool) -> Option[Lease] effects {{ io }} capabilities {{ io }} {{ if keep {{ Some(l) }} else {{ None }} }}
        fn main() -> Int effects {{ io }} capabilities {{ io }} {{
            let pair = Pair {{ a: make(1), b: make(2) }};
            let one = make(3);
            let two = [make(4), make(5)];
            let three = [make(6), make(7)];
            print_str(\"<\");
            let a = first(pair);
            let b = second_name(one) + some_of(one) + element(two);
            let c = all_items(two);
            print_str(\"> takes<\");
            let d = takes(make(8));
            print_str(\"> half<\");
            let e = half(Pair {{ a: make(10), b: make(9) }});
            print_str(\"> read_items<\");
            let f = read_items(three);
            print_str(\"> on_one_path<\");
            let g = on_one_path(make(8), false);
            println_str(\">\");
            0
        }}\n"
    );
    let printed = run(&source).replace('\n', "");
    let expected = "<> takes<8> half<9> read_items<67> on_one_path<8>";
    assert!(printed.starts_with(expected), "{printed}");
}

/// On one path the result of `one_of` is a new value, and on the other one it stays in the
/// vector. The new one goes away in the caller.
#[test]
fn a_result_that_is_new_on_one_path_goes_away_in_the_caller() {
    assert_places(
        "fn one_of(v: Vec[Lease], old: Bool) -> Lease { if old { return v[0]; }; make(1) }
        fn direct(v: Vec[Lease]) -> Int { let l = one_of(v, false); l.id } // 'l' goes away
        fn passed(v: Vec[Lease]) -> Int { let l = pass(one_of(v, false)); l.id } // 'l' goes away
        fn old(v: Vec[Lease]) -> Lease { v[0] }
        fn only_old(v: Vec[Lease]) -> Int { let l = pass(old(v)); l.id }",
    );
}
