//! What the condition of a type proves, next to what the program does (#494). See
//! `tests/contract_condition_proof_tests.rs` for the same with random functions.

use super::*;

const TYPES: &str = "import std.io;
type Port = Int where 1 <= self && self <= 65535;
type Low = Int where self >= 1;
type High = Int where self >= 10;
type NonZero = Int where self != 0;
type Even = Int where self % 2 == 0;
newtype Percent = pub Int where 0 <= self && self <= 100;
struct Config { port: Port, other: Int }
struct Range { lo: Int, hi: Int } invariant lo <= hi
";

/// The codes and messages of `functions` after `TYPES`, with the text of their places.
fn messages_of(functions: &str, args: &[&str]) -> Vec<(String, String, String)> {
    let source = format!("{TYPES}{functions}fn main() -> Int {{ 0 }}\n");
    let (_dir, entry) = project(&[("main", &source)]);
    let output = Command::new(support::liyana())
        .args(["check", "--json"])
        .args(args)
        .arg(entry)
        .output()
        .expect("run liyana check");
    let messages: serde_json::Value = serde_json::from_slice(&output.stdout).expect("json");
    let messages = messages.as_array().expect("a list").iter();
    let text = format!("module main;\n{source}");
    let found = messages.map(|it| {
        let place = |end: &str| it["spans"][0][end].as_u64().expect("a place") as usize;
        let string = |key: &str| it[key].as_str().expect("a text").to_string();
        let at = text[place("start")..place("end")].to_string();
        (string("code"), string("message"), at)
    });
    found.collect()
}

/// A changed local, a value of `unwrap_or`, a field, a loop variable and two types on two
/// paths: each of these functions makes a value that a careless proof would let through.
/// The check stays, so the function is not total, and the wrong value panics.
#[test]
fn a_value_that_can_be_wrong_keeps_its_check() {
    // The function, a call that panics, and a call with its result.
    let cases = [
        ("(p: Port) -> Int { let mut q = p; if q > 1 { q = Port(1); Port(q - 1) } else { q } }", "Port(5)", Some(("Port(1)", "1"))),
        ("(o: Option[Port]) -> Int { let q = o.unwrap_or(Port(1)); Port(q - 1) }", "None", Some(("Some(Port(4))", "3"))),
        ("(c: Config) -> Int { let mut d = c; if d.port > 1 { d.port = Port(1); Port(d.port - 1) } else { d.port } }", "Config { port: Port(5), other: 1 }", None),
        ("(c: Config) -> Int { Port(c.other) }", "Config { port: Port(5), other: 0 }", Some(("Config { port: Port(5), other: 3 }", "3"))),
        ("(n: Int) -> Int { let mut p = Port(3); for i in 0..n { if p > 1 { p = Port(p - 1); } else { p = Port(p - 1); }; }; p }", "3", Some(("2", "1"))),
        ("(p: Port) -> Int { let mut q: Port = p; while q > 0 decreases q { q = Port(q - 1); }; q }", "Port(3)", None),
        ("(c: Bool, a: Low, b: High) -> Int { let n: Int = if c { a } else { b }; High(n) }", "true, Low(1), High(10)", Some(("false, Low(1), High(10)", "10"))),
        ("(p: Port) -> Int { match p { 1 => Port(p - 1), _ => p } }", "Port(1)", Some(("Port(2)", "2"))),
        ("(p: Percent) -> Int { match p { Percent(n) => Percent(99 - n).0 } }", "Percent(100)", Some(("Percent(99)", "0"))),
        ("(p: Port) -> Int { let q = p; let n = q - 1; if q > 1 { Port(n - 1) } else { q } }", "Port(2)", Some(("Port(3)", "1"))),
        ("(p: Port) -> Int { let mut q = p; if q > 1 { let _ = one(&mut q); Port(q - 1) } else { q } }", "Port(9)", Some(("Port(1)", "1"))),
        ("(r: Range) -> Int { let s = Range { lo: r.hi, hi: r.lo }; s.lo }", "Range { lo: 1, hi: 2 }", Some(("Range { lo: 2, hi: 2 }", "2"))),
    ];
    let mut source = format!("import std.option;\nimport std.panic;\n{TYPES}{HELPERS}");
    let mut calls = String::new();
    let mut expected = Vec::new();
    for (index, (function, wrong, right)) in cases.iter().enumerate() {
        let name = format!("f{index}");
        let total = format!("total fn {name}{function}\n");
        let messages = messages_of(&format!("{HELPERS}{total}"), &[]);
        let is_open = |(code, message, _): &(String, String, String)| {
            code == "E2015" && message.contains("has to fulfill")
        };
        assert!(messages.iter().any(is_open), "{total}{messages:#?}");

        source += &format!("fn {name}{function}\n");
        let mut call = |args: &str, result: &str| {
            calls += &format!(
                "    println_str(match panic.catch(|| -> Int {{ {name}({args}) }}) {{ \
                 Ok(n) => f\"{index}: {{n}}\", Err(info) => f\"{index}: {{info.message}}\" }});\n"
            );
            expected.push(format!("{index}: {result}"));
        };
        call(wrong, "contract_violation");
        if let Some((args, result)) = right {
            call(args, result);
        }
    }
    source += &format!(
        "fn main() -> Int effects {{ io, panic }} capabilities {{ io }} {{\n{calls}    0\n}}\n"
    );
    let (_dir, entry) = project(&[("main", &source)]);
    let output = run(&entry);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines = stdout.lines().map(|line| line.split('{').next().unwrap());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(lines.collect::<Vec<_>>(), expected, "{stderr}");
}

const HELPERS: &str = "fn first() -> Port { Port(1) }
fn one(p: RefMut[Port]) -> Int { *p = first(); 1 }
";

#[test]
fn what_a_condition_proves_needs_no_check() {
    // Each of these functions makes only right values, so it can be total.
    let functions = "
total fn below(p: Port) -> Port { if p > 1 { Port(p - 1) } else { p } }
total fn above(p: Port) -> Int { p + 1 }
total fn share(p: Port) -> Int { 100 / p }
total fn share_of(d: NonZero) -> Int { if d > 0 { 100 / d } else { 0 } }
total fn half(p: Percent) -> Percent { Percent(p.0 / 2) }
total fn rest(p: Percent) -> Percent { match p { Percent(n) => Percent(100 - n) } }
total fn small(n: Int) -> Port requires 1 <= n && n <= 100 { Port(n) }
total fn at_least(p: Port) -> Int requires 1 <= p ensures result >= 1 { p }
total fn calls(p: Port) -> Int { at_least(p) }
total fn sorted(p: Port, q: Port) -> Range { if p <= q { Range { lo: p, hi: q } } else { Range { lo: q, hi: p } } }
total fn field(c: Config) -> Port { if c.port > 1 { Port(c.port - 1) } else { c.port } }
total fn behind(p: Port) -> Port { let r = &p; if *r > 1 { Port(*r - 1) } else { *r } }
total fn down(n: Int) -> Port { let mut p = Port(3); for i in 0..n { if p > 1 { p = Port(p - 1); }; }; p }
total fn number(n: Int) -> Option[Even] { if n % 2 == 0 { Some(Even(n)) } else { None } }
total fn tried(n: Int) -> Option[Even] { Even::try_new(n) }
total fn arm(p: Port) -> Port { match p { 1 => p, _ => Port(p - 1) } }
";
    let messages = messages_of(functions, &[]);
    let errors = messages.iter().filter(|(code, ..)| code.starts_with("E2"));
    assert_eq!(errors.collect::<Vec<_>>(), Vec::<&_>::new());

    let main = "fn main() -> Int effects { io } capabilities { io } {
    println_str(f\"{below(Port(2))} {below(Port(1))} {above(Port(65535))} {share(Port(7))}\");
    println_str(f\"{share_of(NonZero(-1))} {half(Percent(99)).0} {rest(Percent(100)).0}\");
    println_str(f\"{small(100)} {calls(Port(1))} {sorted(Port(5), Port(4)).lo}\");
    println_str(f\"{field(Config { port: Port(4), other: 9 })} {behind(Port(4))} {down(7)}\");
    println_str(f\"{number(3).is_none()} {tried(4).is_some()} {arm(Port(2))}\");
    0
}
";
    assert_lines(
        &format!("import std.option;\n{TYPES}{functions}{main}"),
        &["1 1 65536 14", "0 49 0", "100 1 4", "3 3 1", "true true 1"],
    );
}

#[test]
fn a_clause_counts_on_the_condition_of_the_type() {
    let functions = "
fn a(p: Port) -> Int requires p > 0 && p * p >= 1 { p }
fn b(p: Port, q: Port) -> Int requires p + q >= 2 { p }
fn c(d: NonZero) -> Int requires d != 0 { d }
fn d(c: Ref[Config]) -> Int requires c.port >= 1 { 1 }
fn e(n: Int) -> Port ensures result >= 1 { Port(n) }
fn f(p: Port) -> Int ensures result != 0 { p }
fn g(p: Port) -> Int requires p >= 2 { p }
fn h(d: NonZero) -> Int requires d != 1 { d }
fn i(p: Port) -> Int ensures result > 0 { p - 1 }
fn j(p: Port) -> Int requires p > 65535 { p }
fn k(d: NonZero) -> Int requires d == 0 { d }
fn l(c: Config) -> Int requires c.other >= 1 { 1 }
";
    let messages = messages_of(functions, &[]);
    let of = |clause: &str| {
        let mut found = messages.iter().filter(|(_, _, at)| at == clause);
        let code = found.next().map(|(code, ..)| code.as_str());
        assert!(found.next().is_none(), "{clause}: {messages:#?}");
        code
    };
    for (clause, code) in [
        ("p > 0 && p * p >= 1", "E4018"),
        ("p + q >= 2", "E4018"),
        ("d != 0", "E4018"),
        ("c.port >= 1", "E4018"),
        ("result >= 1", "E4018"),
        ("result != 0", "E4005"),
        ("p >= 2", "E4003"),
        ("d != 1", "E4003"),
        ("result > 0", "E4003"),
        ("p > 65535", "E4001"),
        ("d == 0", "E4001"),
        ("c.other >= 1", "E4003"),
    ] {
        assert_eq!(of(clause), Some(code), "{clause}: {messages:#?}");
    }
}

/// The function that `Even::try_new` calls has the condition, and must end.
#[test]
fn a_total_function_can_ask_only_simple_conditions() {
    assert_errors(
        "
type Calc = Int where self + 1 > 5;
type Called = Int where fine(self);
type Half = Float where self < 1.0 && self != 0.5;
type Name = String where self != \"\";
fn fine(n: Int) -> Bool { n > 3 }
total fn a(n: Int) -> Option[Calc] { Calc::try_new(n) }
total fn b(n: Int) -> Option[Called] { Called::try_new(n) }
total fn c(n: Float) -> Option[Half] { Half::try_new(n) }
total fn d(n: String) -> Option[Name] { Name::try_new(n) }
total fn e(n: Int) -> Called { Called(n) }
fn main() -> Int { 0 }
",
        &[
            (
                "E2013",
                "Calc::try_new",
                "the condition of 'Calc' can panic",
            ),
            ("E2013", "Called::try_new", "it calls a function"),
            ("E2015", "Called(n)", "or call `Called::try_new`"),
        ],
    );
}

/// Before, a value inside of a clause had no check.
#[test]
fn a_value_in_a_clause_is_checked() {
    let cases = [
        (
            "fn f(n: Int) -> Int requires Port(n) >= 0 { n }",
            "f(0)",
            "Port",
        ),
        (
            "fn f(n: Int) -> Int ensures Port(result) >= 0 { n }",
            "f(0)",
            "Port",
        ),
        (
            "fn f(n: Int) -> Int ensures old(Port(n)) >= 0 { n }",
            "f(0)",
            "Port",
        ),
        (
            "fn f(n: Int) -> Int requires Range { lo: n, hi: 3 }.hi == 3 { n }",
            "f(10)",
            "Range",
        ),
        (
            "struct S { n: Int } invariant Port(n) >= 0
fn f(n: Int) -> Int { S { n: n }.n }",
            "f(0)",
            "Port",
        ),
        (
            "type Big = Int where Port(self) > 0;
fn f(n: Int) -> Int { Big(n) }",
            "f(0)",
            "Port",
        ),
    ];
    for (function, call, owner) in cases {
        let source = format!(
            "{TYPES}{function}\nfn hide(n: Int) -> Int {{ n }}
fn main() -> Int effects {{ io }} capabilities {{ io }} {{ println_int({}); 0 }}\n",
            call.replace('(', "(hide(").replace(')', "))")
        );
        let (_dir, entry) = project(&[("main", &source)]);
        let output = run(&entry);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = format!("contract_violation{{kind:invariant,owner:{owner}}}");
        assert!(stderr.contains(&message), "{function}\n{stderr}");
        assert_eq!(output.stdout, b"", "{function}");
    }
}

#[test]
fn types_with_one_name_keep_their_own_facts() {
    let ports = "type Port = Int where 1 <= self;
pub fn make(n: Int) -> Port { Port(n) }
pub fn share(p: Port) -> Int { 100 / p }
";
    let zeros = "type Port = Int where self >= 0;
pub fn make(n: Int) -> Port { Port(n) }
pub fn share(p: Port) -> Int { 100 / p }
";
    let main = "import std.io;
import std.panic;
import ports;
import zeros;
fn main() -> Int effects { io, panic } capabilities { io } {
    println_int(ports.share(ports.make(4)));
    println_int(panic.catch(|| -> Int { zeros.share(zeros.make(0)) }).unwrap_or(-1));
    0
}
";
    let files = [("ports", ports), ("zeros", zeros), ("main", main)];
    assert_lines_of(&files, &["25", "-1"]);
}

#[test]
#[ignore = "needs z3; `make solver-check` runs it"]
fn the_solver_counts_on_conditions_and_not_on_invariants() {
    let functions = "
fn even(x: Int) -> Int requires x % 2 == 0 && x * 1 == x { x }
fn pos(x: Int) -> Int requires x >= 1 && x * 1 == x { x }
fn a(p: Even) -> Int { even(p) }
fn b(c: Config) -> Int { pos(c.port) }
fn c(o: Option[Port]) -> Int { match o { Some(p) => pos(p), None => 0 } }
fn d(p: Percent) -> Percent { Percent(p.0 * p.0 / 100) }
fn e(p: Port) -> Int { pos(p - 1) }
fn f(c: Config) -> Int { pos(c.other) }
fn g(r: Range) -> Int { pos(r.hi - r.lo + 1) }
fn h(p: Port) -> Port { if p > 1 { Port(p - 1) } else { p } }
";
    let messages = messages_of(functions, &["--solver"]);
    let of = |place: &str| {
        let found = messages.iter().find(|(_, _, at)| at == place);
        found.map(|(code, message, _)| (code.as_str(), message.as_str()))
    };
    for (place, code, part) in [
        ("even(p)", "E4005", "always fulfills"),
        ("pos(c.port)", "E4005", "always fulfills"),
        ("pos(p)", "E4005", "always fulfills"),
        ("Percent(p.0 * p.0 / 100)", "E4005", "the solver proved it"),
        ("pos(p - 1)", "E4007", "for `p = Port(1)`"),
        ("pos(c.other)", "E4007", "port: Port(1)"),
        (
            "pos(r.hi - r.lo + 1)",
            "E4003",
            "does not rely on the invariant of an argument",
        ),
    ] {
        let found = of(place).unwrap_or_else(|| panic!("{place}: {messages:#?}"));
        assert!(
            found.0 == code && found.1.contains(part),
            "{place}: {found:?}"
        );
    }
    // This check is gone, so there is nothing to say about it.
    assert_eq!(of("Port(p - 1)"), None);
}

/// A name inside of `Port(n)` in a pattern has a value that the condition allows. In an
/// `|`, the other pattern can be the one that fits.
#[test]
fn a_pattern_counts_on_the_condition_of_its_type() {
    let types = "newtype Above = Int where self > 0;
newtype Below = Int where self < 9;
enum Way { A(Above), B(Below) }
total fn half(n: Int) -> Int requires n > 0 { n / 2 }
";
    let of = |body: &str| {
        let mut messages = messages_of(&format!("{types}{body}\n"), &[]);
        messages.retain(|(code, ..)| code.starts_with("E2") || code.starts_with("E1"));
        messages
    };
    let good = of(
        "total fn f(p: Option[Above]) -> Int { match p { Some(Above(n)) => half(n), None => 0 } }",
    );
    assert!(good.is_empty(), "{good:#?}");
    let wrong =
        of("total fn f(w: Way) -> Int { match w { A(Above(n)) | B(Below(n)) => half(n) } }");
    assert_eq!(wrong.len(), 1, "{wrong:#?}");
    assert!(wrong[0].1.contains("requires `n > 0`"), "{wrong:#?}");
}
