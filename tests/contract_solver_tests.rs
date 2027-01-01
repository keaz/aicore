//! Contracts with the solver: `liyana check --solver` (VERIFY-T3, #489).
//!
//! The tests that need `z3` are ignored; `make solver-check` runs them.

use std::path::Path;
use std::process::Command;

use liyana::contracts::check_with_solver;
use liyana::diagnostics::Severity;
use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

const FUNCTIONS: &str = r#"
import std.traits;
import std.io;
struct Acct { bal: Int }
impl Acct {
    fn look(&self, amt: Int) -> Int requires amt >= 0 { amt }
    fn add(&mut self, amt: Int) -> () requires amt >= 0 { self.bal = self.bal + amt; }
}
const LIMIT: Int = 100;
fn pos(x: Int) -> Int requires x >= 0 { x }
fn small(x: Int) -> Int requires x < LIMIT { x }
fn div(a: Int, b: Int) -> Int requires b != 0 { a / b }
fn second[T](first: T, n: Int) -> T requires n > 0 { first }
fn by_ref(r: Ref[Int]) -> Int requires *r > 0 { *r }
async fn later(x: Int) -> Int requires x >= 0 { x }
struct Pt { x: Int, y: Int8 }
struct Span { low: Int, high: Int } invariant low <= high
struct Room { span: Span, id: Int = 1 } invariant id != span.low
impl Span {
    fn grow(&mut self, by: Int) -> () requires by > 0 { self.high += by; }
    fn shift(&mut self, by: Int) -> () { self.low += by; }
    fn size(self) -> Int { self.high - self.low }
}
enum Shape { Dot, Circle(Int), Pair(Int, Int), Move { x: Int, to: Pt } }
struct Wrap[T] { value: T, n: Int }
struct Named { name: String, age: Int }
fn sum(n: Int) -> Int requires n < 1000 { let mut s = 0; for i in 0..n { s += i; } s }
fn top(n: Int) -> Int ensures result >= n { let mut s = n; for i in 0..3 { s += i; } s }
fn half(o: Option[Int]) -> Option[Int] { let v = o?; if v % 2 == 0 { Some(v / 2) } else { None } }
extern "C" fn labs(x: Int) -> Int effects { } requires x > -100 ensures result >= x && result >= 0;
"#;

/// `findings_on_this_stack` on the stack that `liyana` uses, because the thread of a
/// test has too little for deep conditions in a build without optimization.
fn findings(function: &str) -> Vec<String> {
    let function = function.to_string();
    let work = move || findings_on_this_stack(&function);
    run_on_compiler_stack("solver-findings", work).expect("a thread")
}

/// What the solver says about the clauses of `function` and about its calls, with
/// the code. The other functions of the program have the text above.
fn findings_on_this_stack(function: &str) -> Vec<String> {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("solver.liy");
    let source = format!("{FUNCTIONS}{function}\nfn main() -> Int {{ 0 }}\n");
    std::fs::write(&file, &source).expect("write source");
    let mut front = run_frontend(&file).expect("frontend");
    let errors = front.diagnostics.iter();
    let errors = errors.filter(|it| it.severity == Severity::Error);
    assert_eq!(errors.count(), 0, "{function}: {:#?}", front.diagnostics);
    check_with_solver(&mut front);
    let is_from_solver = |message: &str| message.contains("solver");
    let findings = front.diagnostics.iter().filter(|it| {
        assert!(!(it.code == "E4009"), "{}", it.message);
        let is_in_function = it.spans[0].start >= FUNCTIONS.len();
        is_in_function && (it.severity == Severity::Error || is_from_solver(&it.message))
    });
    let findings = findings.map(|it| format!("{} {}", it.code, it.message));
    findings.collect()
}

/// Checks that the solver proves all that `function` has to fulfill.
fn assert_proved(functions: &[&str]) {
    for function in functions {
        let findings = findings(function);
        assert!(!findings.is_empty(), "{function}");
        let is_proof = |it: &String| it.starts_with("E4005 ");
        assert!(findings.iter().all(is_proof), "{function}: {findings:#?}");
    }
}

/// Checks that the only answer of the solver about a function is this one.
fn assert_findings(cases: &[(&str, &str)]) {
    for (function, expected) in cases {
        let findings = findings(function);
        let findings = findings.iter().filter(|it| !it.starts_with("E4005 "));
        assert_eq!(findings.collect::<Vec<_>>(), [expected], "{function}");
    }
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn clauses_that_need_more_than_intervals_are_proved() {
    assert_proved(&[
        "fn f(x: Int) -> Int ensures result >= 0 { x * x }",
        "fn f(a: Int, b: Int) -> Int ensures result >= a && result >= b { if a > b { a } else { b } }",
        "fn f(x: Int) -> Int ensures result >= 0 { let y = if x < 0 { -x } else { x }; y }",
        "fn f(a: Int, b: Int) -> Bool ensures result == (b != 0 && a / b > 1) { b != 0 && a / b > 1 }",
        "fn f(a: Int) -> Int ensures result * 2 + a % 2 == a { a / 2 }",
        "fn f(a: Int) -> Int requires a < 0 && a > -1000 ensures result <= 0 && result * 7 > a - 7 { a / 7 }",
        "fn f(a: Int, b: Int) -> Int requires b > 0 requires a >= 0 ensures result < b { a % b }",
        // A name can have more than one value, and more than one place.
        "fn f(x: Int) -> Int ensures result == x { let y = x; let x = 5; if x > 6 { x } else { y } }",
        "fn f(n: Int) -> Int requires n > 1 { let mut k = n; k -= 1; k = k - 1; pos(k) }",
        "fn f(n: Int) -> Int ensures result > 0 { if n == 7 { return 1; } if n > 0 { return n; } 1 - n }",
        "fn f(n: Int) -> Int ensures result > 0 { match n { 0 => 1, 1..=9 => n, k if k > 9 => k, _ => 3 } }",
        "fn f(n: Int) -> Int requires n > 0 ensures result == n { let mut k = 0; loop { k += 1; if k == n { break k } } }",
        // The calls.
        "fn f(n: Int) -> Int requires n > 3 { pos(n - 3) }",
        "fn f(r: Ref[Int]) -> Int requires *r > 0 { pos(*r - 1) }",
        "fn f(n: Int) -> Int { pos(n * n) }",
        "fn f(n: Int) -> Int { if n < 0 { return 0; } pos(n) }",
        "fn f(n: Int) -> Int { if n != 0 && div(8, n) > 1 { 1 } else { 0 } }",
        "fn f(n: Int) -> Int requires n >= 0 { let mut s = 0; for i in 0..n { s += pos(i); } s }",
        "fn f(n: Int) -> Int requires n >= 0 { let mut s = 0; for i in 0..=n { s += pos(i) + div(s, i + 1); } s }",
        "fn f(n: Int) -> Int requires n >= 0 { let mut i = n; while i > 0 { let _ = pos(i - 1); i -= 1; } 0 }",
        "fn f(n: Int) -> Int requires n >= 0 ensures result >= 0 { if n == 0 { 0 } else { f(n - 1) + 1 } }",
        "fn f(n: Int) -> Int requires n < LIMIT { small(n) }",
        "fn f(n: Int) -> Int { second(n, n * n + 1) }",
        "async fn f(n: Int) -> Int effects { concurrency } capabilities { concurrency } { await later(n * n) }",
        // The program does not get to the call.
        "fn f(n: Int) -> Int { if n > 5 && n < n - 3 { pos(n - n - 1) } else { 0 } }",
        "fn f(n: Int) -> Int effects { panic } { if n < 0 { unreachable(\"no\"); } pos(n) }",
    ]);
}

/// `ensures` of a C function is a fact after the call, and `requires` has to be true before.
#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn the_clauses_of_a_c_function_count_at_the_call() {
    assert_proved(&[
        "fn f(x: Int) -> Int requires x > 0 ensures result >= x { unsafe { labs(x) } }",
        "fn f(x: Int) -> Int requires x > 0 { pos(unsafe { labs(x) }) }",
    ]);
    let broken = findings("fn f(x: Int) -> Int { unsafe { labs(x) } }");
    let [broken] = broken.as_slice() else {
        panic!("{broken:#?}");
    };
    assert!(
        broken.starts_with("E4007 'labs' requires `x > -100`"),
        "{broken}"
    );
}

/// Each clause is false for some float, because of NaN or because a sum is rounded.
#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn no_clause_with_floats_is_proved() {
    for function in [
        "fn f(x: Float) -> Float ensures result == result { x }",
        "fn f(x: Float) -> Int ensures result > 0 { if x >= 0.0 || x < 0.0 { 1 } else { 0 } }",
        "fn f(x: Float) -> Int requires !(x < 0.0) ensures result > 0 { if x >= 0.0 { 1 } else { 0 } }",
        "fn f(x: Float) -> Float ensures result > x { x + 1.0 }",
        "fn f(x: Float, y: Float) -> Float ensures result == x { x + y - y }",
        "fn f(x: Float32) -> Float32 requires x > 0.0 ensures result > 0.0 { x * x }",
        "fn f(n: Int) -> Int requires n > 0 ensures 1e16 + n.to_f64() > 1e16 { n }",
        "fn f(n: Int) -> Int ensures result > 0 { if 0.1 + 0.2 == 0.3 { 1 } else { 0 } }",
    ] {
        let findings = findings(function);
        assert!(!findings.is_empty(), "{function}");
        let is_open = |it: &String| it.starts_with("E4003 ");
        assert!(findings.iter().all(is_open), "{function}: {findings:#?}");
    }
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn contracts_of_trait_methods_are_known() {
    let source = "struct Dial { at: Int }
trait Turn[T] {
    fn turn(self: T, by: Int, to: Int) -> Int requires by > to requires to > 0 ensures result >= to;
    fn skip(self: T, by: Int) -> Int requires by > 0;
}
impl Turn[Dial] {
    fn turn(self: Dial, n: Int, m: Int) -> Int requires n > 1 { if m > 5 { n - 1 } else { m } }
    fn skip(self: Dial, by: Int) -> Int requires by * 3 != 22221 { by }
}
trait Spin { fn spin(self: Self, by: Int) -> Int requires by > 0 ensures result > by; }
impl Spin[Dial] {
    fn spin(self: Dial, by: Int) -> Int { if self.at > 0 && by < 100 { by + self.at } else { by + 1 } }
}
fn bound[T: Turn](it: T, n: Int) -> Int { it.skip(n) }
fn dynamic(it: dyn Spin, n: Int) -> Int { it.spin(n - 1) }
fn right(it: dyn Spin, n: Int) -> Int requires n > 3 { it.spin(n - 1) }";
    let mut found = findings(source);
    found.sort();
    assert_eq!(
        found,
        [
            "E4005 'Dial::spin' always fulfills `result > by`, which the trait method 'Spin::spin' ensures; the solver proved it, and the check at run time stays",
            "E4005 'Dial::turn' requires `n > 1`, which is true for everything that 'Turn::turn' allows; the solver proved it",
            "E4005 this call always fulfills `by > 0`, which 'Spin::spin' requires; the solver proved it, and the check at run time stays",
            "E4007 'Spin::spin' requires `by > 0`, but `by` is `-2` here for `n = -1`",
            "E4007 'Turn::skip' requires `by > 0`, but `by` is `-1` here for `n = -1`",
            "E4008 'Dial::turn' can return a value that breaks `result >= to`, which the trait method 'Turn::turn' ensures: `1` for `n = 2` and `m = 6`",
            "E4015 'Dial::skip' requires `(by * 3) != 22221`, but the trait method 'Turn::skip' allows `by = 7407`",
        ]
    );
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn the_limits_of_each_type_are_facts() {
    let types = [
        ("Int8", "i8", "127"),
        ("UInt8", "u8", "255"),
        ("Int16", "i16", "32767"),
        ("UInt16", "u16", "65535"),
        ("Int32", "i32", "2147483647"),
        ("UInt32", "u32", "4294967295"),
        ("Int64", "i64", "9223372036854775807"),
        ("UInt64", "u64", "18446744073709551615"),
        ("Int128", "i128", "170141183460469231731687303715884105727"),
        ("UInt128", "u128", "340282366920938463463374607431768211455"),
    ];
    for (name, suffix, max) in types {
        // Without a panic for a result that does not fit, both would be wrong.
        let wraps = format!("fn f(a: {name}, b: {name}) -> {name} requires b > 0{suffix} ensures result > a {{ a + b }}");
        assert_proved(&[&wraps]);
        let half = format!("fn f(a: {name}) -> {name} ensures a - result * 2{suffix} < 2{suffix} {{ a / 2{suffix} }}");
        assert_proved(&[&half]);
        let max = format!("fn f(a: {name}, b: {name}) -> {name} ensures result != {max}{suffix} {{ if a > b {{ a }} else {{ b }} }}");
        let [error] = findings(&max).try_into().expect("one finding");
        assert!(error.starts_with("E4008 "), "{error}");
    }
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn a_wrong_clause_has_an_example() {
    assert_findings(&[
        (
            "fn f(a: Int, b: Int) -> Int ensures result >= a { if a > b { b } else { b } }",
            "E4008 'f' can return a value that breaks `result >= a`: `0` for `a = 1` and `b = 0`",
        ),
        (
            "fn f(x: Int) -> Int ensures result * 2 <= x { x / 2 }",
            "E4008 'f' can return a value that breaks `(result * 2) <= x`: `0` for `x = -1`",
        ),
        (
            "fn f(x: Int) -> Int ensures result != 1000000 { x * 10 }",
            "E4008 'f' can return a value that breaks `result != 1000000`: `1000000` for `x = 100000`",
        ),
        // A value of the other type has no part in it.
        (
            "fn f(s: String, on: Bool) -> Bool ensures result { on }",
            "E4008 'f' can return a value that breaks `result`: `false` for `on = false`",
        ),
        (
            "fn f(n: Int) -> Int { pos(n - 3) }",
            "E4007 'pos' requires `x >= 0`, but `x` is `-4` here for `n = -1`",
        ),
        (
            "fn f(n: Int) -> Int { small(n + 1) }",
            "E4007 'small' requires `x < LIMIT`, but `x` is `100` here for `n = 99`",
        ),
        (
            "fn f(a: Acct, n: Int) -> Int { a.look(n) }",
            "E4007 'Acct::look' requires `amt >= 0`, but `amt` is `-1` here for `n = -1`",
        ),
        (
            "fn f(n: Int) -> Int { second(n, n) }",
            "E4007 'second' requires `n > 0`, but `n` is `-1` here for `n = -1`",
        ),
        (
            "async fn f(n: Int) -> Int effects { concurrency } capabilities { concurrency } { await later(n) }",
            "E4007 'later' requires `x >= 0`, but `x` is `-1` here for `n = -1`",
        ),
    ]);
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn clauses_about_structs_and_enums_are_proved() {
    assert_proved(&[
        "fn f(p: Pt) -> Pt ensures result.x == p.x && result.y > p.y { Pt { x: p.x, y: p.y + 1 } }",
        "fn f(x: Int) -> (Int, Bool) ensures result.0 > 0 || !result.1 { (x, x > 0) }",
        "fn f(p: Pt) -> Bool ensures result { let q = p; q == p }",
        "fn f(s: Shape) -> Int ensures result >= 0 { match s { Dot => 0, Circle(r) if r > 3 => r, Circle(_) => 4, Pair(a, b) => if a < b { 1 } else { 2 }, Move { x: 0..=5, .. } => 6, Move { x, to: Pt { x: w, .. } } => if x == w { 7 } else { 8 } } }",
        "fn f(o: Option[Int]) -> Int ensures result != 0 { match o { Some(0) | None => 1, Some(k) => k } }",
        "fn f(o: Option[Int]) -> Result[Int, Bool] ensures result != Ok(0) { match o { Some(k) if k != 0 => Ok(k), Some(_) => Err(true), None => Err(false) } }",
        "fn f(o: Option[Int]) -> Option[Int] ensures o != None || result == None { let v = o?; Some(v) }",
        "fn f(n: Int8) -> Wrap[Int8] ensures result.value == n { Wrap { value: n, n: 1 } }",
        // The changes of a part.
        "fn f(n: Int) -> Int ensures result == n + 1 { let mut p = Pt { x: 0, y: 1 }; p.x = n; p.x += 1; p.x }",
        "fn f(n: Int) -> Int ensures result == 0 { let mut p = Pt { x: 0, y: 1 }; let q = p; p.x = n; q.x }",
        // The invariants. The compiler proves the ones without a product itself.
        "fn f(n: Int) -> Span requires -9 < n && n < 9 { Span { low: 0 - n * n, high: n * n } }",
        "fn f(n: Int) -> Room requires -9 < n && n < 0 { let k = 0 - n * n; Room { span: Span { low: k, high: k } } }",
        "fn f(n: Int) -> Span requires n > 0 { let mut s = Span { low: 0, high: 1 }; s.high = n + 5; s.low = n; s }",
        // The body of a function, and its clauses.
        "fn f(n: Int) -> Int requires n > 0 { let mut s = Span { low: 0, high: 1 }; s.grow(n); pos(s.high - n - 1) }",
        "fn f(n: Int) -> Int requires n > 0 { let mut s = Span { low: 0, high: 1 }; Span::grow(s, n); pos(s.high - n - 1) }",
        "fn f(n: Int) -> Int { pos(top(n) - n) }",
        "fn f(n: Int) -> Int ensures result == n { match half(Some(n * 2)) { Some(k) => k, None => 0 } }",
        "fn f(o: Option[Int]) -> Int { pos(o.unwrap_or(3) * o.unwrap_or(3)) }",
    ]);
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn an_example_shows_the_parts_that_matter() {
    assert_findings(&[
        (
            "fn f(p: Pt) -> Int { pos(p.x) }",
            "E4007 'pos' requires `x >= 0`, but `x` is `-1` here for `p = Pt { x: -1, .. }`",
        ),
        (
            "fn f(o: Option[Int]) -> Int { pos(o.unwrap_or(0)) }",
            "E4007 'pos' requires `x >= 0`, but `x` is `-1` here for `o = Some(-1)`",
        ),
        (
            "fn f(s: Shape) -> Int ensures result != 7 { match s { Move { x, .. } => x, _ => 0 } }",
            "E4008 'f' can return a value that breaks `result != 7`: `7` for `s = Shape::Move { x: 7, .. }`",
        ),
        (
            "fn f(t: (Int, Bool)) -> Bool ensures result { t.1 }",
            "E4008 'f' can return a value that breaks `result`: `false` for `t = (_, false)`",
        ),
        (
            "fn f(x: Int) -> (Int, Int) ensures result.1 != 3 { (x, x) }",
            "E4008 'f' can return a value that breaks `result.1 != 3`: `result.1 = 3` for `x = 3`",
        ),
        (
            "fn f(n: Int) -> Span { Span { low: n, high: 5 } }",
            "E4008 'Span' has the invariant `low <= high`, but `low` is `6` and `high` is `5` here for `n = 6`",
        ),
        (
            "fn f(n: Int) -> Int { let mut s = Span { low: 0, high: 5 }; s.low = n; s.low }",
            "E4008 'Span' has the invariant `low <= high`, but `low` is `6` and `high` is `5` here for `n = 6`",
        ),
        (
            "struct Big(Int, Int) invariant self.0 < self.1; fn f(n: Int) -> Big { Big(n, 5) }",
            "E4008 'Big' has the invariant `self.0 < self.1`, but `self.0` is `5` and `self.1` is `5` here for `n = 5`",
        ),
        (
            "newtype Id = Int; const TOP: Id = Id(7); fn f(id: Id) -> Int requires id.0 >= 0 { let Id(n) = TOP; let Id(k) = id; pos(k + n - 8) }",
            "E4007 'pos' requires `x >= 0`, but `x` is `-1` here for `id = Id(0)`",
        ),
        // The method changes a part of the struct.
        (
            "fn f(n: Int) -> Int requires n < 6 { let mut r = Room { span: Span { low: 0, high: 5 }, id: 3 }; r.span.shift(n); 0 }",
            "E4008 'Room' has the invariant `id != span.low`, but `id` is `3` and `span.low` is `3` here for `n = 3`",
        ),
    ]);
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn an_unknown_value_leaves_the_check_and_is_named() {
    let call = "E4003 'pos' requires `x >= 0`, which stays a runtime check for this call; the solver does not know";
    let clause = "E4003 ensures contract for 'f' kept as residual runtime obligation;";
    let cases = [
        (
            "fn f(n: Int) -> Int requires n > 0 { let mut k = n; let r = &mut k; *r = -5; pos(k) }",
            format!("{call} the value of `k`"),
        ),
        (
            "fn f(r: RefMut[Int]) -> Int requires *r > 0 { pos(*r) }",
            format!("{call} the value of `*r`"),
        ),
        (
            "fn f(n: Int) -> Int requires n >= 0 { let mut i = n; while i > 0 { i -= 2; } pos(i) }",
            format!("{call} the value of `i`"),
        ),
        (
            "fn f(n: Int) -> Int effects { io } capabilities { io } { print_int(n); pos(n) }",
            format!("{call} what `print_int(n)` does"),
        ),
        (
            "fn f(a: Int) -> Int ensures result >= 0 { a & 7 }",
            format!("{clause} the solver does not know what `a & 7` does"),
        ),
        (
            "fn f(a: Int) -> Int ensures result + 1 > a { a }",
            format!("{clause} the solver found that the clause itself can panic"),
        ),
        (
            "fn f(n: Int) -> Int requires n < 9 { pos(sum(n)) }",
            format!("{call} what `sum(n)` does"),
        ),
        (
            "fn f(p: Named) -> Bool ensures result { p.name == \"a\" }",
            format!("{clause} the solver does not reason about `String` values"),
        ),
        // A panic can leave a struct whose invariant is false.
        (
            "fn f(s: Span) -> Int { pos(s.size()) }",
            "E4003 'pos' requires `x >= 0`, which stays a runtime check for this call; the solver does not rely on the invariant of an argument".to_string(),
        ),
    ];
    let cases = cases
        .each_ref()
        .map(|(function, text)| (*function, text.as_str()));
    assert_findings(&cases);
}

/// The reader knows what `x >= 1.0` does. The reason is the type of `x`.
#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn the_note_names_a_type_that_the_solver_does_not_know() {
    let clause = "E4003 ensures contract for 'f' kept as residual runtime obligation;";
    let cases = [
        ("fn f(x: Float64) -> Float64 requires x >= 1.0 ensures result >= 0.0 { x }", "Float64"),
        ("fn f(x: Float64) -> Float64 ensures result != -1.0 { x }", "Float64"),
        ("fn f(x: Float32) -> Bool ensures result { -x < x * x }", "Float32"),
        ("fn f(n: Int32) -> Bool ensures result { n as Float64 > 1.0 }", "Float64"),
        ("fn f(x: Float32) -> Int ensures result > 0 { match x { 1.5 => 1, _ => 0 } }", "Float32"),
        ("fn f(x: Option[Float64]) -> Int ensures result > 0 { match x { Some(1.0) => 0, _ => 1 } }", "Float64"),
        // A part of a value can have the type.
        ("struct Way { id: Int, length: Float64 } fn f(a: Way, b: Way) -> Bool ensures result { a == b }", "Float64"),
        ("fn f(c: Char) -> Bool ensures result { c == 'a' }", "Char"),
        ("fn f(c: Char) -> Int ensures result > 0 { match c { 'a'..='f' => 1, _ => 0 } }", "Char"),
        ("fn f(s: String) -> Int ensures result > 0 { match s { \"a\" => 1, _ => 0 } }", "String"),
        ("fn f(n: Int) -> String ensures result == \"1\" { f\"{n}\" }", "String"),
        ("fn f(v: Vec[Int], w: Vec[Int]) -> Bool ensures result { v == w }", "Vec[Int]"),
    ];
    for (function, ty) in cases {
        let found = findings(function);
        let found = found.iter().filter(|it| it.starts_with("E4003 "));
        let found: Vec<_> = found.collect();
        let expected = format!("{clause} the solver does not reason about `{ty}` values");
        assert_eq!(found, [&expected], "{function}");
    }
    // The reader does not see a float in the call. Other operations still name the code.
    assert_findings(&[
        (
            "fn big(x: Float64) -> Bool { x >= 1.0 } fn f(x: Float64) -> Bool ensures result { big(x) }",
            &format!("{clause} the solver does not know what `big(x)` does, because it does not reason about `Float64` values"),
        ),
        (
            "struct Way { length: Float64 } impl Eq[Way] { fn eq(self: Way, other: Way) -> Bool { true } } fn f(a: Way, b: Way) -> Bool ensures result { a == b }",
            &format!("{clause} the solver does not know what `a == b` does"),
        ),
    ]);
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn clauses_of_loops_and_measures_are_proved() {
    let small = "requires n >= 0 && n < 1000";
    let square = "while i < n invariant i >= 0 && i <= n && sum == i * i decreases n - i { sum += 2 * i + 1; i += 1; }";
    assert_proved(&[
        &format!("fn f(n: Int) -> Int {small} ensures result == n * n {{ let mut i = 0; let mut sum = 0; {square} sum }}"),
        // The invariant holds after a `continue` too, and a `break` leaves without it.
        &format!("fn f(n: Int) -> Int {small} {{ let mut i = 0; while i < n invariant i * i <= n * n {{ i += 1; if i % 3 == 0 {{ continue; }}; if i == 50 {{ i = n + 9; break; }}; }} i }}"),
        &format!("fn f(n: Int) -> Int {small} {{ let mut i = n; while i > 0 invariant i >= 0 && i <= n decreases i * i {{ i -= 1; }} i }}"),
        "fn f(n: Int, k: Int) -> Int requires n > 0 && n < 100 && k > 0 && k < 100 decreases n * k { if n == 1 { k } else { f(n - 1, k) } }",
    ]);
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn a_wrong_clause_of_a_loop_has_an_example() {
    assert_findings(&[
        (
            "fn f(n: Int) -> Int { let mut i = n; while i < 10 invariant i > 3 { i += 1; } i }",
            "E4012 the loop has the invariant `i > 3`, but `i` is `-1` here for `n = -1`",
        ),
        (
            "fn f(n: Int) -> Int requires n < 100 { let mut i = 0; while i < n invariant i < 7 { i += 1; } i }",
            "E4012 the loop has the invariant `i < 7`, but `i` is `7` here for `n = 7`",
        ),
        (
            "fn f(n: Int) -> Int decreases n { if n == 0 { 0 } else { f(n - 1) } }",
            "E4013 the measure `n` of 'f' must be smaller than that of 'f', and that must be 0 or more, but `n` is `-2` here for `n = -1`",
        ),
        // The solver does not know which values of `i` a run has.
        (
            "fn f(n: Int) -> Int { let mut i = n; while i != 10 decreases 10 - i { i += 1; } i }",
            "E4003 measure of a loop in 'f' kept as residual runtime obligation; the solver does not know the value of `i`",
        ),
    ]);
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn a_constant_of_a_type_has_its_value() {
    let table = "trait Table[Self] { const TOP: Int; fn id(self) -> Int; }
struct Row { n: Int }
impl Table[Row] { const TOP: Int = 8; fn id(self) -> Int { self.n } }
impl Row { const IS_OPEN: Bool = true; }
";
    let findings_with = |function: &str| findings(&format!("{table}{function}"));
    let clause = "'f' is proved by the solver; the check at run time stays";
    let proved = [
        "fn f(n: Int) -> Int requires n < Row::TOP ensures result < 2 * Row::TOP { n + n % Row::TOP }",
        "fn f(n: Int) -> Bool ensures result == (n > 8) { Row::IS_OPEN && n > Row::TOP }",
    ];
    for function in proved {
        let findings = findings_with(function);
        assert!(
            findings.iter().any(|it| it.contains(clause)),
            "{function}: {findings:#?}"
        );
    }
    assert_eq!(
        findings_with("fn f(n: Int) -> Int ensures result <= Row::TOP { n }"),
        ["E4008 'f' can return a value that breaks `result <= Row::TOP`: `9` for `n = 9`"]
    );
    // Only the run knows the type.
    let of_all =
        "fn f[T: Table](t: T, n: Int) -> Int requires n < T::TOP ensures result < T::TOP { n }";
    let findings = findings_with(of_all);
    assert!(
        findings.iter().all(|it| it.starts_with("E4003 ")),
        "{findings:#?}"
    );
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn an_associated_type_is_the_type_of_the_impl() {
    let source = "trait Source[Self] { type Item; fn get(self: Self) -> Self::Item; }
type Whole = Int;
struct N { n: Int }
struct Pair[T] { a: T, b: T }
struct Text { id: Int }
struct Log { id: Int }
impl Source[N] { type Item = Whole; fn get(self: N) -> Int { self.n } }
impl[T] Source[Pair[T]] { type Item = Option[T]; fn get(self: Pair[T]) -> Option[T] { Some(self.a) } }
impl Source[Text] { type Item = Log; fn get(self: Text) -> Log { Log { id: self.id } } }
struct Held[T: Source] { item: T::Item, n: Int }
fn first[T: Source](x: T) -> T::Item { x.get() }
";
    let findings_with = |function: &str| findings(&format!("{source}{function}"));
    let clause = "'f' is proved by the solver; the check at run time stays";
    let proved = [
        "fn f(n: Int) -> N::Item requires n % 2 == 0 ensures result % 2 == 0 { n }",
        "fn f(n: N::Item) -> Bool ensures result == (n > 3) { !(n <= 3) }",
        "fn f(p: Pair[Int]) -> Pair[Int]::Item ensures match result { Some(x) => x == p.a, None => false } { Some(p.a) }",
        "fn f(h: Held[N]) -> Int ensures result == h.item + h.n { h.n + h.item }",
    ];
    for function in proved {
        let findings = findings_with(function);
        assert!(
            findings.iter().any(|it| it.contains(clause)),
            "{function}: {findings:#?}"
        );
    }
    assert_eq!(
        findings_with("fn f(n: Int) -> N::Item ensures result <= 9 { n }"),
        ["E4008 'f' can return a value that breaks `result <= 9`: `10` for `n = 10`"]
    );
    // A bound does not say what the type is, and a `drop` method can run.
    let drops = "trait Drop[Self] { fn drop(&mut self) -> (); }
impl Drop[Log] { fn drop(&mut self) -> () { let _ = 1 / self.id; } }
";
    for function in [
        "fn f[T: Source](x: T, n: Int) -> T::Item requires n < 0 ensures n < 0 { x.get() }",
        "fn f(log: Text::Item, n: Int) -> Int ensures result <= 9 { n }",
        "fn f(held: Held[Text], n: Int) -> Int ensures result <= 9 { n }",
    ] {
        let findings = findings_with(&format!("{drops}{function}"));
        assert!(
            findings.iter().all(|it| !it.starts_with("E4008 ")),
            "{function}: {findings:#?}"
        );
    }
}

/// A walk that takes one side again for each outcome of the other side doubles its
/// work with each level, so this test would not end.
#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn deep_conditions_are_walked_once() {
    let levels = 1..60;
    let left = levels.clone().fold("(a > 0)".to_string(), |inner, level| {
        let op = if level % 2 == 0 { "&&" } else { "||" };
        format!("({inner} {op} b > {level})")
    });
    let right = levels.clone().fold("(a > 0)".to_string(), |inner, level| {
        format!("(b > {level} && !{inner})")
    });
    let blocks = levels.fold("(a > 0)".to_string(), |inner, level| {
        format!("(if {inner} {{ b > {level} }} else {{ b < {level} }})")
    });
    for condition in [left, right, blocks] {
        let function = format!(
            "fn f(a: Int, b: Int) -> Int requires a >= 0 {{ if {condition} {{ pos(a) }} else {{ 0 }} }}"
        );
        let findings = findings(&function);
        assert!(
            findings.iter().any(|it| it.starts_with("E4005 ")),
            "{findings:#?}"
        );
    }
}

/// A call in a closure may never run, so it is not an error.
#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn a_closure_has_no_error_for_its_calls() {
    let function = "fn f(n: Int) -> Int { let g = |k: Int| -> Int { pos(k) + pos(n) }; if n > 0 { g(n) } else { 0 } }";
    let findings = findings(function);
    assert_eq!(findings.len(), 2, "{findings:#?}");
    assert!(
        findings.iter().all(|it| it.starts_with("E4003 ")),
        "{findings:#?}"
    );
}

/// Says the right version when `liyana` asks for it, and else reads the question.
#[cfg(unix)]
const READ_QUESTION: &str = r#"if [ "$1" = --version ]; then echo "Z3 version 5.5.0 - 64 bit"; exit; fi
while read -r line; do :; done"#;

/// A program with an open `ensures` clause, in a folder of its own.
struct Program {
    dir: TempDir,
}

impl Program {
    fn new() -> Self {
        let dir = tempdir().expect("tempdir");
        std::fs::create_dir(dir.path().join("bin")).expect("bin");
        let program = Self { dir };
        // Only a run with a large argument breaks the clause: `liyana check` tries small ones.
        program.set_clause("result != 100003");
        program
    }

    fn set_clause(&self, clause: &str) {
        let source =
            format!("fn f(x: Int) -> Int ensures {clause} {{ x / 3 }}\nfn main() -> Int {{ 0 }}\n");
        std::fs::write(self.dir.path().join("main.liy"), source).expect("write source");
    }

    /// Runs `liyana check --solver` with a `PATH` that has only `z3` with this text, or
    /// nothing.
    fn check(&self, z3: Option<&str>) -> (String, Option<i32>) {
        let path = self.dir.path().join("bin");
        if let Some(text) = z3 {
            let program = path.join("z3");
            std::fs::write(&program, format!("#!/bin/sh\n{text}\n")).expect("write z3");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(&program, mode).expect("mode");
            }
        }
        let output = Command::new(support::liyana())
            .args(["check", "--solver", "main.liy"])
            .current_dir(self.dir.path())
            .env("PATH", &path)
            .output()
            .expect("run aic");
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        (stdout, output.status.code())
    }
}

#[cfg(unix)]
#[test]
fn a_missing_or_different_solver_is_an_error() {
    let broken = format!("{READ_QUESTION}\necho '(error \"no\")'");
    for (z3, expected) in [
        (None, "no program `z3` in `PATH`; it must be z3 5.5.0"),
        (
            Some("echo 'Z3 version 4.8.12 - 64 bit'"),
            "`z3` has the version 4.8.12; it must be 5.5.0",
        ),
        (
            Some(broken.as_str()),
            "`z3` gave no answer, but `(error \"no\")`",
        ),
    ] {
        let (stdout, code) = Program::new().check(z3);
        let expected =
            format!("error[E4009]: `liyana check --solver` cannot use the solver: {expected}");
        assert!(stdout.contains(&expected), "{stdout}");
        assert_eq!(code, Some(1), "{stdout}");
    }
}

/// An example from the solver that a run does not confirm is no error.
#[cfg(unix)]
#[test]
fn a_wrong_example_is_not_an_error() {
    let z3 = format!("{READ_QUESTION}\necho sat\necho '((v0 5))'");
    let (stdout, code) = Program::new().check(Some(&z3));
    assert!(
        stdout.contains("a run with `x = 5` did not confirm the solver"),
        "{stdout}"
    );
    assert_eq!(code, Some(0), "{stdout}");
}

/// In a project, `z3` answers each question once. A file with an answer is not
/// more than an answer of `z3`: a damaged one is asked again, and a run checks an
/// example from it.
#[cfg(unix)]
#[test]
fn a_project_keeps_the_answers() {
    let program = Program::new();
    let log = program.dir.path().join("log");
    let z3 = format!("{READ_QUESTION}\necho >> '{}'\necho unsat", log.display());
    let answers = program.dir.path().join(".liyana-cache/solver");
    let check = |expected: &str, questions: usize| {
        let (stdout, code) = program.check(Some(&z3));
        assert!(stdout.contains(expected), "{stdout}");
        assert_eq!(code, Some(0), "{stdout}");
        let asked = std::fs::read_to_string(&log).unwrap_or_default();
        assert_eq!(asked.lines().count(), questions, "{stdout}");
    };
    let damage_answers = || {
        let files = std::fs::read_dir(&answers).expect("answers");
        let files = files.map(|file| file.expect("file").path());
        let files = files.collect::<Vec<_>>();
        assert!(!files.is_empty());
        for file in files {
            std::fs::write(file, "uns").expect("write answer");
        }
    };
    let proof = "ensures contract for 'f' is proved by the solver";
    // A file outside of a project has no place for the answers.
    check(proof, 1);
    check(proof, 2);
    assert!(!program.dir.path().join(".liyana-cache").exists());
    let manifest = "[package]\nname = \"kept\"\nversion = \"0.1.0\"\nmain = \"main.liy\"\n";
    std::fs::write(program.dir.path().join("liyana.toml"), manifest).expect("write manifest");
    check(proof, 3);
    check(proof, 3);
    damage_answers();
    check(proof, 4);
    check(proof, 4);
    program.set_clause("result != 100004");
    check(proof, 5);
    program.set_clause("result != 100003");
    check(proof, 5);
    std::fs::remove_dir_all(&answers).expect("remove answers");
    let wrong = format!("{READ_QUESTION}\necho sat\necho '((v0 5))'");
    program.check(Some(&wrong));
    check("a run with `x = 5` did not confirm the solver", 5);
}

/// The examples say what `liyana check --solver` finds, and the kept answers give the
/// same output.
#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn the_examples_show_a_proof_and_a_counterexample() {
    for (name, code, errors, proofs) in [
        ("solver_proofs", 0, vec![], 6),
        (
            "solver_counterexamples",
            1,
            vec![
                "error[E4007]: 'average' requires `count > 0`, but `count` is `-1` here for `total = 0` and `people = -1`",
                "error[E4008]: 'left_after' can return a value that breaks `result != 0`: `0` for `weeks = 125`",
            ],
            2,
        ),
    ] {
        let example = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("examples/verify/{name}.liy"));
        let project = tempdir().expect("tempdir");
        std::fs::copy(example, project.path().join("main.liy")).expect("copy example");
        let manifest = "[package]\nname = \"kept\"\nversion = \"0.1.0\"\nmain = \"main.liy\"\n";
        std::fs::write(project.path().join("liyana.toml"), manifest).expect("write manifest");
        let check = || {
            let output = Command::new(support::liyana())
                .args(["check", "--solver", "main.liy"])
                .current_dir(project.path())
                .output()
                .expect("run aic");
            assert_eq!(output.status.code(), Some(code), "{name}");
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        let first = check();
        assert!(project.path().join(".liyana-cache/solver").exists(), "{name}");
        assert_eq!(check(), first, "{name}");
        let found = first.lines().filter(|it| it.starts_with("error["));
        assert_eq!(found.collect::<Vec<_>>(), errors, "{first}");
        let proved = first.lines().filter(|it| it.starts_with("note[E4005]"));
        assert_eq!(proved.count(), proofs, "{first}");
    }
}
