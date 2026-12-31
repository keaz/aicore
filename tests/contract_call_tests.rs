//! Calls that always break a `requires` clause (`E4006`, VERIFY-T3, #489).

use liyana::diagnostics::Severity;
use tempfile::tempdir;

mod support;

use support::library::driver::run_frontend;

const FUNCTIONS: &str = r#"
struct Acct { bal: Int }
impl Acct {
    fn withdraw(self, amt: Int) -> Int requires amt <= self.bal { self.bal - amt }
    fn look(&self, amt: Int) -> Int requires amt <= self.bal { self.bal - amt }
    fn add(&mut self, amt: Int) -> () requires self.bal >= amt { self.bal = self.bal + amt; }
}
const LIMIT: Int = 100;
fn pos(x: Int) -> Int requires x >= 0 { x }
fn small(x: Int) -> Int requires x < LIMIT { x }
fn div(a: Int, b: Int) -> Int requires b != 0 { a / b }
fn between(x: Int, low: Int, high: Int) -> Int requires low <= high requires x >= low && x <= high { x }
fn byte(x: UInt8) -> UInt8 requires x < 200u8 { x }
fn only(on: Bool) -> Int requires on { 1 }
fn second[T](first: T, n: Int) -> T requires n > 0 { first }
fn by_ref(r: Ref[Int]) -> Int requires *r > 0 { *r }
async fn later(x: Int) -> Int requires x >= 0 { x }
fn any() -> Int { 3 }
"#;

/// The errors of a function `f` with this text and the functions above: the code
/// and the message.
fn errors(function: &str) -> Vec<String> {
    let source = format!("{FUNCTIONS}{function}\nfn main() -> Int {{ 0 }}\n");
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("calls.aic");
    std::fs::write(&file, &source).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    let errors = front.diagnostics.iter();
    let errors = errors.filter(|it| it.severity == Severity::Error);
    errors
        .map(|it| format!("{} {}", it.code, it.message))
        .collect()
}

fn assert_errors(cases: &[(&str, &str)]) {
    for (function, message) in cases {
        assert_eq!(errors(function), [format!("E4006 {message}")], "{function}");
    }
}

/// Checks that none of `functions` has an error. They have different names.
fn assert_no_errors(functions: &[&str]) {
    let none: [String; 0] = [];
    assert_eq!(errors(&functions.join("\n")), none);
}

#[test]
fn a_call_that_always_breaks_a_clause_is_an_error() {
    assert_errors(&[
        (
            "fn f() -> Int { pos(-1) }",
            "'pos' requires `x >= 0`, but `x` is `-1` here",
        ),
        (
            "fn f() -> Int { div(10, 0) }",
            "'div' requires `b != 0`, but `b` is `0` here",
        ),
        (
            "fn f(n: Int) -> Int { if n < 0 { pos(n) } else { 0 } }",
            "'pos' requires `x >= 0`, but `x` is at most `-1`, for example `-1` here",
        ),
        (
            "fn f(n: UInt8) -> Int { pos((n as Int) - 300) }",
            "'pos' requires `x >= 0`, but `x` is from `-300` to `-45`, for example `-45` here",
        ),
        (
            "fn f() -> Int { let n = 5 - 6; let m = n * 2; pos(m) }",
            "'pos' requires `x >= 0`, but `x` is `-2` here",
        ),
        (
            "fn f() -> Int { small(LIMIT) }",
            "'small' requires `x < LIMIT`, but `x` is `100` and `LIMIT` is `100` here",
        ),
        (
            "fn f() -> UInt8 { byte(255) }",
            "'byte' requires `x < 200`, but `x` is `255` here",
        ),
        (
            "fn f() -> Int { only(false) }",
            "'only' requires `on`, but `on` is `false` here",
        ),
        (
            "fn f() -> String { second(\"a\", 0) }",
            "'second' requires `n > 0`, but `n` is `0` here",
        ),
    ]);
}

#[test]
fn the_message_names_the_part_that_is_false() {
    assert_errors(&[
        (
            "fn f(x: Int) -> Int { between(x, 5, 1) }",
            "'between' requires `low <= high`, but `low` is `5` and `high` is `1` here",
        ),
        (
            "fn f() -> Int { between(9, 1, 5) }",
            "'between' requires `x <= high`, but `x` is `9` and `high` is `5` here",
        ),
        (
            "fn f() -> Int { between(high: 5, low: 1, x: 0) }",
            "'between' requires `x >= low`, but `x` is `0` and `low` is `1` here",
        ),
    ]);
}

#[test]
fn methods_and_references_are_calls_too() {
    let breaks = "'Acct::withdraw' requires `amt <= self.bal`, but `amt` is `30` and `self.bal` is `10` here";
    assert_errors(&[
        ("fn f() -> Int { let a = Acct { bal: 10 }; a.withdraw(30) }", breaks),
        ("fn f() -> Int { Acct { bal: 10 }.withdraw(30) }", breaks),
        (
            "fn f() -> Int { let a = Acct { bal: 10 }; a.look(30) }",
            "'Acct::look' requires `amt <= self.bal`, but `amt` is `30` and `self.bal` is `10` here",
        ),
        (
            "fn f(a: Acct) -> Int { if a.bal < 5 { a.withdraw(5) } else { 0 } }",
            "'Acct::withdraw' requires `amt <= self.bal`, but `amt` is `5` and `self.bal` is at most `4`, for example `0` here",
        ),
        (
            "fn f() -> Int { let n = 0; by_ref(&n) }",
            "'by_ref' requires `*r > 0`, but `*r` is `0` here",
        ),
    ]);
}

#[test]
fn a_call_is_found_at_each_place_of_a_program() {
    let breaks = "'pos' requires `x >= 0`, but `x` is `-1` here";
    for function in [
        "fn f() -> Int { let g = || -> Int { pos(-1) }; g() }",
        "fn f() -> Int { for i in 0..3 { let _ = pos(-1); } 0 }",
        "fn f(on: Bool) -> Int { while on { let _ = pos(-1); } 0 }",
        "fn f(o: Option[Int]) -> Int { match o { Some(n) if pos(-1) > n => 1, _ => 2 } }",
        "fn f(o: Option[Int]) -> Int { match o { Some(n) => pos(-1), None => 2 } }",
        "fn f() -> Int { 1 + pos(pos(-1)) }",
        "fn f() -> Acct { Acct { bal: pos(-1) } }",
        "fn f() -> Int { return pos(-1); }",
        "fn f(on: Bool) -> Bool { on && pos(-1) > 0 }",
        "fn f(n: Int) -> Int requires n > pos(-1) { n }",
        "fn f(n: Int) -> Int ensures result > pos(-1) { n }",
        "struct S { v: Int } invariant v > pos(-1)",
        "impl Acct { fn f(self) -> Int { pos(-1) } }",
        "fn f[T](x: T) -> Int { pos(-1) }",
        "fn f() -> Int { let mut n = pos(-1); n = 3; n }",
    ] {
        assert_errors(&[(function, breaks)]);
    }
}

#[test]
fn a_condition_on_the_way_counts() {
    let at_most = |limit: i32| {
        format!("E4006 'pos' requires `x >= 0`, but `x` is at most `{limit}`, for example `{limit}` here")
    };
    for (function, limit) in [
        ("fn f(n: Int) -> Int { if n >= 0 { return n; } pos(n) }", -1),
        ("fn f(n: Int) -> Int { if n < 0 && any() > 2 { pos(n) } else { 0 } }", -1),
        ("fn f(n: Int) -> Bool { n < -3 && pos(n) > 0 }", -4),
        ("fn f(n: Int) -> Bool { n > -3 || pos(n) > 0 }", -3),
        ("fn f(n: Int) -> Int { match n { ..=-5 => pos(n), _ => 0 } }", -5),
        ("fn f(n: Int) -> Int { match n { m @ ..=-5 => pos(m), _ => 0 } }", -5),
        ("fn f(n: Int, m: Int) -> Int { if m < 0 && n < m { pos(n + 0) } else { 0 } }", -2),
        ("fn f(n: Int) -> Int requires n < 0 { pos(n) }", -1),
        ("fn f(n: Int, on: Bool) -> Int { if n >= 0 { if on { return 1; } else { return 2; } } pos(n) }", -1),
    ] {
        assert_eq!(errors(function), [at_most(limit)], "{function}");
    }
    assert_errors(&[(
        "fn f(n: Int) -> Int { match n { -9..-6 | -3 => pos(n), _ => 0 } }",
        "'pos' requires `x >= 0`, but `x` is from `-9` to `-3`, for example `-3` here",
    )]);
}

const TABLES: &str = r#"
trait Table[Self] {
    const LIMIT: Int;
    fn id(self) -> Int;
    fn check(self) -> Int { pos(Self::LIMIT) }
}
struct Users { n: Int }
struct Rows { n: Int }
struct Both[A, B] { first: A, second: B }
impl Table[Users] { const LIMIT: Int = -3; fn id(self) -> Int { self.n } }
impl Table[Rows] { const LIMIT: Int = 9; fn id(self) -> Int { self.n } }
impl[A: Table, B: Table] Table[Both[A, B]] {
    const LIMIT: Int = A::LIMIT + B::LIMIT;
    fn id(self) -> Int { 0 }
}
impl Users { const IS_OPEN: Bool = false; }
const TOP: Int = Rows::LIMIT + 1;
type Mixed = Both[Users, Rows];
type Low = Both[Users, Users];
fn row(n: Int) -> Int requires n <= Rows::LIMIT { n }
fn below_top(n: Int) -> Int requires n < TOP { n }
fn of_table[T: Table](t: T, n: Int) -> Int requires n <= T::LIMIT { n }
"#;

#[test]
fn a_constant_of_a_type_has_its_value() {
    let errors_with = |function: &str| errors(&format!("{TABLES}{function}"));
    let cases = [
        (
            "fn f() -> Int { row(10) }",
            "E4006 'row' requires `n <= Rows::LIMIT`, but `n` is `10` and `Rows::LIMIT` is `9` here",
        ),
        (
            "fn f() -> Int { pos(Users::LIMIT) }",
            "E4006 'pos' requires `x >= 0`, but `x` is `-3` here",
        ),
        (
            "fn f() -> Int { pos(Low::LIMIT) }",
            "E4006 'pos' requires `x >= 0`, but `x` is `-6` here",
        ),
        (
            "fn f() -> Int { below_top(10) }",
            "E4006 'below_top' requires `n < TOP`, but `n` is `10` and `TOP` is `10` here",
        ),
        (
            "fn f() -> Int { only(Users::IS_OPEN) }",
            "E4006 'only' requires `on`, but `on` is `false` here",
        ),
    ];
    for (function, message) in cases {
        assert_eq!(errors_with(function), [message], "{function}");
    }
    // `Users::check` and `of_table(Users { .. }, 5)` panic, but one text of the
    // program stands for all types there.
    let fine = [
        "fn f() -> Int { row(Rows::LIMIT) + pos(Mixed::LIMIT) + below_top(9) }",
        "fn f() -> Int { if Users::IS_OPEN { pos(-1) } else { 0 } }",
        "fn f() -> Int { of_table(Users { n: 1 }, 5) + Users { n: 1 }.check() }",
        "fn f[T: Table](t: T) -> Int { pos(T::LIMIT) }",
    ];
    for function in fine {
        assert_eq!(errors_with(function), [""; 0], "{function}");
    }
}

#[test]
fn a_call_that_can_be_right_is_no_error() {
    assert_no_errors(&[
        "fn a(n: Int) -> Int { pos(n) }",
        "fn b(n: Int) -> Int { if n < 5 { pos(n) } else { 0 } }",
        // Nothing gets to the call.
        "fn c(n: Int) -> Int { if n > 5 { if n < 3 { pos(-1) } else { n } } else { n } }",
        "fn d(n: Int) -> Int { if n < 0 { return 0; } pos(n) }",
        "fn e() -> Int { if false { pos(-1) } else { 0 } }",
        "fn f() -> Int { return 1; pos(-1) }",
        "fn g() -> Int effects { diverge } { loop { let _ = any(); } pos(-1) }",
        "fn h(n: UInt8) -> Int { match n { 0 => 1, _ => div(10, n as Int) } }",
        "fn i(on: Bool) -> Int { match on { true => only(on), false => 0 } }",
        "fn x(on: Bool) -> Int { match on { false => 0, _ => only(on) } }",
        // The value can change after the condition.
        "fn j() -> Int { let mut n = -1; n = any(); pos(n) }",
        "fn k() -> Int { let mut n = -1; if n < 0 { n = 5; pos(n) } else { 0 } }",
        "fn l() -> Int { let mut n = -1; let g = &mut n; *g = 4; pos(n) }",
        "fn m(r: RefMut[Int]) -> Int { if *r < 0 { *r = 4; pos(*r) } else { 0 } }",
        "fn n() -> Int { let mut a = Acct { bal: 1 }; a.bal = 50; a.withdraw(30) }",
        "fn o() -> Int { let mut a = Acct { bal: 20 }; a.add(20); a.withdraw(30) }",
        "fn p(a: RefMut[Acct]) -> Int { if a.bal < 5 { a.bal = 9; a.withdraw(5) } else { 0 } }",
        // Another name with the same text.
        "fn q(n: Int) -> Int { if n < 0 { let n = 5; pos(n) } else { 0 } }",
        "fn r(n: Int) -> Int { let m = -1; let m = 7; pos(m) }",
        "fn s(n: Int) -> Int { if n < 0 { let g = |n: Int| -> Int { pos(n) }; g(3) } else { 0 } }",
        "fn t(n: Int, o: Option[Int]) -> Int { if n < 0 { match o { Some(n) => pos(n), None => 0 } } else { 0 } }",
        "fn u() -> Int { let n = -1; { let n = 4; pos(n) } }",
        "fn v(LIMIT: Int) -> Int { small(LIMIT) }",
        // The program panics before the call.
        "fn w(n: UInt8) -> UInt8 { if n > 5u8 { byte(n - n) } else { byte(n) } }",
        // A function value has no clause that the compiler sees.
        "fn y() -> Int { let g = pos; g(-1) }",
        "fn z(n: Int) -> Int { for i in 0..n { let _ = pos(i); } 0 }",
    ]);
}

#[test]
fn an_async_function_runs_when_something_waits_for_it() {
    assert_errors(&[(
        "async fn f() -> Int { await later(-1) }",
        "'later' requires `x >= 0`, but `x` is `-1` here",
    )]);
    assert_no_errors(&["fn f() -> Int { let unused = later(-1); 3 }"]);
}

#[test]
fn a_function_that_should_panic_can_break_contracts() {
    assert_no_errors(&["#[test]\n#[should_panic]\nfn f() -> () { let _ = pos(-1); }"]);
    assert_errors(&[(
        "#[test]\nfn f() -> () { let _ = pos(-1); }",
        "'pos' requires `x >= 0`, but `x` is `-1` here",
    )]);
}
