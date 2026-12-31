//! Tests that need no `z3`: the text of the questions, the answers, and the runs
//! that confirm an example.

use super::evaluate::{first_broken, Value};
use super::program::{Type, TypeArgs, TypedProgram};
use super::terms::{Answer, Domain, Term, Terms, Unknown};
use super::walk::questions;
use super::{Place, Site};
use crate::ast::{BinOp, IntPatternValue as ExactInt};
use crate::const_eval::IntKind;
use crate::contracts::rounds::Question;
use crate::diagnostics::Severity;
use crate::driver::{run_frontend, FrontendOutput};
use crate::ir;

fn int(value: i128) -> Term {
    Term::Int(ExactInt::from(value))
}

fn compile(source: &str) -> FrontendOutput {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("test.liy");
    let source = format!("{source}\nfn main() -> Int {{ 0 }}\n");
    std::fs::write(&file, source).expect("write source");
    let front = run_frontend(&file).expect("frontend");
    // The runs also break clauses that the interval verifier refuses.
    let errors = front.diagnostics.iter();
    let errors = errors.filter(|it| it.severity == Severity::Error && it.code != "E4002");
    let errors = errors.map(|it| &it.message).collect::<Vec<_>>();
    assert!(errors.is_empty(), "{errors:#?}");
    front
}

fn function<'p>(program: &'p ir::Program, name: &str) -> &'p ir::Function {
    let mut functions = crate::contracts::calls::functions(program);
    functions.find(|func| func.name == name).expect("function")
}

/// The questions about each clause that the function `f` has to fulfill.
fn texts(source: &str) -> Vec<String> {
    let front = compile(source);
    let program = TypedProgram::new(&front.ir, &front.typecheck);
    let questions = questions(&program, &|_, _| false, function(&front.ir, "f"));
    let obligations = questions.obligations.iter();
    let texts = obligations.map(|it| questions.terms.query(&[it.is_open], None).text);
    let settings = "(set-option :rlimit 2000000)
(set-option :smt.random_seed 0)
(set-option :sat.random_seed 0)
";
    let texts = texts.map(|text| text.strip_prefix(settings).expect("settings").to_string());
    texts.collect()
}

#[test]
fn a_question_has_the_limits_of_each_type_and_of_each_operation() {
    let source = "fn f(a: UInt8, b: UInt8) -> UInt8 ensures result >= a { a + b }";
    let expected = "\
(declare-const v0 Int)
(assert (<= 0 v0 255))
(declare-const v1 Int)
(assert (<= 0 v1 255))
(define-fun v2 () Int (+ v0 v1))
(define-fun v3 () Bool (<= 0 v2))
(define-fun v4 () Bool (<= v2 255))
(define-fun v5 () Bool (and v3 v4))
(define-fun v6 () Bool (>= v2 v0))
(define-fun v7 () Bool (and v5 v6))
(define-fun v8 () Bool (not v7))
(define-fun v9 () Bool (and v5 v8))
(assert v9)
(check-sat)
(get-value (v0 v1))
";
    assert_eq!(texts(source), [expected]);
}

#[test]
fn an_enum_is_a_number_and_its_payloads() {
    let source = "enum E { A, B(Int8), C } fn f(e: E) -> Int8 ensures result != 1 { match e { B(x) => x, _ => 0 } }";
    let expected = "\
(declare-const v0 Int)
(assert (<= 0 v0 2))
(declare-const v1 Int)
(assert (<= (- 128) v1 127))
(define-fun v2 () Bool (= v0 1))
";
    let texts = texts(source);
    assert_eq!(texts.len(), 1);
    assert!(texts[0].starts_with(expected), "{}", texts[0]);
}

#[test]
fn a_division_rounds_to_zero_and_a_rest_has_the_sign_of_the_left_side() {
    for (op, name) in [(BinOp::Div, "div"), (BinOp::Mod, "mod")] {
        let mut terms = Terms::default();
        let a = terms.free(Domain::Int(IntKind::INT), None);
        let result = terms.arithmetic(op, a, int(7));
        let fact = terms.equal(result, int(-1));
        let text = terms.query(&[fact], None).text;
        let expected = format!(
            "(define-fun v1 () Bool (>= v0 0))
(define-fun v2 () Int ({name} v0 7))
(define-fun v3 () Int (- 0 v0))
(define-fun v4 () Int ({name} v3 7))
(define-fun v5 () Int (- 0 v4))
(define-fun v6 () Int (ite v1 v2 v5))
(define-fun v7 () Bool (= v6 (- 1)))
"
        );
        assert!(text.contains(&expected), "{text}");
    }
    let mut terms = Terms::default();
    for (a, b, quotient, rest) in [
        (7, 2, 3, 1),
        (-7, 2, -3, -1),
        (7, -2, -3, 1),
        (-7, -2, 3, -1),
    ] {
        assert_eq!(terms.arithmetic(BinOp::Div, int(a), int(b)), int(quotient));
        assert_eq!(terms.arithmetic(BinOp::Mod, int(a), int(b)), int(rest));
    }
    let rest = terms.arithmetic(BinOp::Mod, int(i128::MIN), int(-1));
    assert_eq!(rest, int(0));
}

#[test]
fn a_question_for_an_example_limits_each_integer() {
    let mut terms = Terms::default();
    let a = terms.free(Domain::Int(IntKind::INT), None);
    let on = terms.free(Domain::Bool, None);
    let is_small = terms.compare(BinOp::Lt, a, int(-3));
    let text = terms.query(&[is_small, on], Some(10)).text;
    for line in [
        "(assert (<= (- 9223372036854775808) v0 9223372036854775807))",
        "(assert (<= (- 10) v0 10))",
        "(declare-const v1 Bool)",
        "(define-fun v2 () Bool (< v0 (- 3)))",
        "(assert v2)\n(assert v1)\n(check-sat)\n(get-value (v0 v1))",
    ] {
        assert!(text.contains(line), "{line} in\n{text}");
    }
}

#[test]
fn a_condition_that_is_never_true_needs_no_solver() {
    let mut terms = Terms::default();
    let on = terms.free(Domain::Bool, None);
    let off = terms.not(on);
    assert_eq!(terms.not(off), on);
    assert_eq!(terms.or(on, off), Term::Bool(true));
    let a = terms.free(Domain::Bool, None);
    let (then, other) = (terms.and(a, on), terms.and(a, off));
    // Both ways of an `if` lead to the place after it.
    assert_eq!(terms.or(then, other), a);
    assert_eq!(terms.and(a, Term::Bool(false)), Term::Bool(false));
    assert_eq!(terms.compare(BinOp::Le, int(3), int(2)), Term::Bool(false));
    assert_eq!(terms.compare(BinOp::Le, a, a), Term::Bool(true));
}

#[test]
fn an_example_does_not_depend_on_unknown_values() {
    let mut terms = Terms::default();
    let a = terms.free(Domain::Bool, None);
    let why = "the solver does not know the value of `x`".to_string();
    let x = terms.free(Domain::Bool, Some(Unknown { why }));
    assert_eq!(terms.is_known(a), Term::Bool(true));
    assert_eq!(terms.is_known(x), Term::Bool(false));
    let unknowns = |terms: &Terms, term| terms.unknowns_in(term).count();
    assert_eq!((unknowns(&terms, a), unknowns(&terms, x)), (0, 1));
    // `a && x` is known to be false without `a`, and `a || x` to be true with it.
    let both = terms.and(a, x);
    let not_a = terms.not(a);
    assert_eq!(terms.is_known(both), not_a);
    let one = terms.or(a, x);
    assert_eq!(terms.is_known(one), a);
    // `if a { a } else { x }` needs `x` only without `a`.
    let chosen = terms.choose(a, Term::Bool(true), x);
    assert_eq!(terms.is_known(chosen), a);
}

#[test]
fn answers_are_read_and_other_texts_are_not() {
    let mut terms = Terms::default();
    let a = terms.free(Domain::Int(IntKind::INT), None);
    let on = terms.free(Domain::Bool, None);
    let is_small = terms.compare(BinOp::Lt, a, int(-3));
    let query = terms.query(&[is_small, on], None);
    let output = "sat\n((v0 (- 170141183460469231731687303715884105728))\n (v1 true))\n";
    let Some(Answer::Example(example)) = query.read_answer(output) else {
        panic!("an example");
    };
    assert_eq!(
        example.into_values().collect::<Vec<_>>(),
        [int(i128::MIN), Term::Bool(true)]
    );
    let after = "(error \"line 9 column 10: model is not available\")\n";
    let unsat = query.read_answer(&format!("unsat\n{after}"));
    assert_eq!(unsat, Some(Answer::Never));
    let unknown = query.read_answer(&format!("unknown\n{after}"));
    assert_eq!(unknown, Some(Answer::Unknown));
    for output in [
        "",
        "timeout",
        "(error \"line 1 column 1: unknown command\")\nsat\n",
        "sat\n((v0 5))\n",
        "sat\n((v0 5)\n (v1 maybe))\n",
        "sat\n((v0 (/ 1 2))\n (v1 true))\n",
        "sat\n((v0 5)\n (v1 true) (v2 6))\n",
    ] {
        assert_eq!(query.read_answer(output), None, "{output}");
    }
    let fact = terms.query(&[Term::Bool(true)], None);
    assert_eq!(
        fact.read_answer("sat"),
        Some(Answer::Example(Default::default()))
    );
}

/// The first clause that `f` breaks with the arguments `args`, with the values in the
/// clause: "`ensures` with `result = 1`" or "`requires` of a call with `x = 1`".
fn run(source: &str, args: &[i128]) -> Option<String> {
    let front = compile(source);
    let program = TypedProgram::new(&front.ir, &front.typecheck);
    let func = function(&front.ir, "f");
    let args = func.params.iter().zip(args).map(|(param, arg)| {
        let value = ExactInt::from(*arg);
        match program.type_with_id(param.ty, &TypeArgs::new()) {
            Type::Int(kind) => Value::Int { value, kind },
            Type::Bool => Value::Bool(*arg != 0),
            _ => Value::Any,
        }
    });
    let broken = first_broken(&program, func, args.collect())?;
    let place = match broken.site {
        Site::Return => "ensures",
        Site::Write(_) => "write",
        Site::Node(_) => "node",
        Site::Clause(Question::Start(_)) => "loop start",
        Site::Clause(Question::Again(_)) => "loop again",
        Site::Clause(Question::Bounded(_)) => "measure below 0",
        Site::Clause(Question::Smaller(_)) => "measure not smaller",
        Site::Clause(_) => "call",
    };
    let mut values = Vec::new();
    crate::contracts::calls::each_place(broken.clause, &mut |place| {
        if let Some(value) = broken.value_of(place).and_then(|value| value.text()) {
            values.push(format!(
                " {} = {value}",
                crate::contracts::text::expr(place)
            ));
        }
    });
    Some(format!("{place}{}", values.concat()))
}

#[test]
fn a_run_breaks_the_clauses_of_loops_and_measures() {
    let step = "fn step(n: Int) -> Int { if n == 5 { n } else { n - 1 } }";
    for (function, arg, expected) in [
        ("fn f(n: Int) -> Int { let mut i = n; while i < 9 invariant i > 3 { i += 1; } i }", 3, Some("loop start i = 3")),
        ("fn f(n: Int) -> Int { let mut i = n; while i < 9 invariant i > 3 { i += 1; } i }", 4, None),
        // The loop looks at it after `continue`, and not after `break`.
        ("fn f(n: Int) -> Int { let mut i = 0; while i < 9 invariant i != 4 { i += 1; if i == n { continue; }; if i == 4 { break; }; } i }", 4, Some("loop again i = 4")),
        ("fn f(n: Int) -> Int { let mut i = 0; while i < 9 invariant i != 4 { i += 1; if i == n { continue; }; if i == 4 { break; }; } i }", 3, None),
        ("fn f(n: Int) -> Int { let mut i = n; while i != 0 decreases i { i = step(i); } i }", 4, None),
        ("fn f(n: Int) -> Int { let mut i = n; while i != 0 decreases i { i = step(i); } i }", -1, Some("measure below 0 i = -1")),
        ("fn f(n: Int) -> Int { let mut i = n; while i != 0 decreases i { i = step(i); } i }", 7, Some("measure not smaller i = 5")),
        ("fn f(n: Int) -> Int decreases n { if n == 0 { 0 } else { f(step(n)) } }", 4, None),
        ("fn f(n: Int) -> Int decreases n { if n == 0 { 0 } else { f(step(n)) } }", 5, Some("call n = 5")),
        // The call inside of the call breaks it, which is a finding about that one.
        ("fn f(n: Int) -> Int decreases n { if n == 0 { 0 } else { f(step(n)) } }", 6, None),
        ("fn f(n: Int) -> Int decreases n { if n == 0 { 0 } else { f(step(n)) } }", -1, Some("call n = -2")),
        // Nobody knows whether the program works a clause out that panics.
        ("fn f(n: Int) -> Int { let mut i = 0; while i < 9 invariant 9 / n > 0 || i >= 0 { i += 1; } i }", 0, None),
    ] {
        let source = format!("{step} {function}");
        assert_eq!(run(&source, &[arg]).as_deref(), expected, "{function} {arg}");
    }
}

#[test]
fn a_run_does_what_the_program_does() {
    let pos = "fn pos(x: Int) -> Int requires x >= 0 { x }";
    for (source, args, expected) in [
        ("fn f(x: Int) -> Int ensures result > 0 { x }", vec![3], None),
        ("fn f(x: Int) -> Int ensures result > 0 { x }", vec![0], Some("ensures result = 0")),
        // The function does not run.
        ("fn f(x: Int) -> Int requires x > 0 ensures result > 0 { 0 }", vec![0], None),
        // It panics before the clause.
        ("fn f(x: Int) -> Int ensures result < 0 { 10 / x }", vec![0], None),
        ("fn f(x: Int8) -> Int8 ensures result < 0i8 { x + 1i8 }", vec![127], None),
        ("fn f(x: Int8) -> Int8 ensures result < 0i8 { -x }", vec![-128], None),
        ("fn f(x: Int) -> Int ensures result + 1 < 0 { x }", vec![i64::MAX.into()], None),
        ("fn f(x: Int) -> Int ensures result > 0 { x / 2 }", vec![-7], Some("ensures result = -3")),
        ("fn f(x: Int) -> Int ensures result > 0 { x % 2 }", vec![-7], Some("ensures result = -1")),
        (
            "fn f(x: Int) -> Int ensures result > 0 { if x > 5 { return 0; } x }",
            vec![6],
            Some("ensures result = 0"),
        ),
        // The parameter, and not the other `x`.
        ("fn f(x: Int) -> Int ensures result > x { let x = x - 1; x }", vec![5], Some("ensures result = 4 x = 5")),
        (
            "fn f(n: Int) -> Int ensures result != 10 { let mut s = 0; for i in 0..n { s += i; } s }",
            vec![5],
            Some("ensures result = 10"),
        ),
        (
            "fn f(n: Int) -> Int ensures result != 4 { let mut k = n; loop { k += 1; if k % 4 == 0 { break k } } }",
            vec![1],
            Some("ensures result = 4"),
        ),
        (
            "fn f(n: Int) -> Int ensures result > 0 { match n { 0 | 1 => 1, 2..=5 => -n, k if k > 7 => 0, k => k } }",
            vec![4],
            Some("ensures result = -4"),
        ),
        // The run has an end.
        ("fn f(n: Int) -> Int ensures result > 0 { let mut k = n; while k > 0 { k = k / 1; } k }", vec![1], None),
        // The right side of `&&` does not run.
        ("fn f(b: Int) -> Bool ensures result { b != 0 && 10 / b > 1 }", vec![0], Some("ensures result = false")),
    ] {
        assert_eq!(run(source, &args).as_deref(), expected, "{source}");
    }
    let types = "
        struct In { n: Int } invariant n >= 0
        struct Out { inside: In, id: Int8 = 1 } invariant inside.n != 5
        enum Shape { Dot, Pair(Int, Int), Move { x: Int } }
        impl In { fn add(&mut self, k: Int) -> Int { self.n += k; self.n } }";
    for (source, args, expected) in [
        // The part and the struct, and not the copy.
        ("fn f(x: Int) -> Int ensures result != 9 { let mut a = In { n: 1 }; let b = a; a.n = x; a.n + b.n }", 8, Some("ensures result = 9")),
        ("fn f(x: Int) -> In ensures result.n != 8 { In { n: x } }", 8, Some("ensures result.n = 8")),
        ("fn f(x: Int) -> In ensures true { In { n: x } }", -1, Some("node n = -1")),
        ("fn f(x: Int) -> In ensures true { let mut a = In { n: 1 }; a.n = x; a }", -1, Some("write n = -1")),
        // The inner struct comes first.
        ("fn f(x: Int) -> Out ensures true { let mut a = Out { inside: In { n: 1 } }; a.inside.n = x; a }", -1, Some("write n = -1")),
        ("fn f(x: Int) -> Out ensures true { let mut a = Out { inside: In { n: 1 } }; a.inside.n = x; a }", 5, Some("write inside.n = 5")),
        ("fn f(x: Int) -> Out ensures true { let mut a = Out { inside: In { n: 1 } }; a.inside.add(x); a }", 4, Some("write inside.n = 5")),
        // The method breaks its own contract.
        ("fn f(x: Int) -> Out ensures true { let mut a = Out { inside: In { n: 1 } }; a.inside.add(x); a }", -4, None),
        ("fn f(x: Int) -> Int8 ensures result != 1 { Out { inside: In { n: x } }.id }", 2, Some("ensures result = 1")),
        ("fn f(x: Int) -> Bool ensures result { Shape::Pair(x, 1) != Shape::Pair(2, 1) }", 2, Some("ensures result = false")),
        ("fn f(x: Int) -> Bool ensures result { Shape::Move { x: x } == Shape::Dot }", 2, Some("ensures result = false")),
        ("fn f(x: Int) -> Int ensures result != 6 { match Shape::Pair(x, 4) { Dot => 0, Pair(1, _) => 1, Pair(a, b) => a + b, Move { x } => x } }", 2, Some("ensures result = 6")),
        ("fn f(x: Int) -> Option[Int] ensures result != None { let a = (if x > 0 { Some(x) } else { None })?; Some(a) }", 0, Some("ensures result = None")),
        ("fn f(x: Int) -> Result[Int, Int] ensures result != Err(3) { let a = (if x > 3 { Ok(x) } else { Err(x) })?; Ok(a) }", 3, Some("ensures result = Err(3)")),
        ("fn f(x: Int) -> (Int, Bool) ensures result.0 > 0 { let (a, b) = (x, true); (a, b) }", 0, Some("ensures result.0 = 0")),
    ] {
        let source = format!("{types} {source}");
        assert_eq!(run(&source, &[args]).as_deref(), expected, "{source}");
    }
    for (body, args, expected) in [
        ("pos(n - 3)", vec![1], Some("node x = -2")),
        ("pos(n - 3)", vec![3], None),
        ("if n < 0 { return 0; } pos(n)", vec![-1], None),
        // The other call breaks its own contract.
        ("g(n)", vec![-1], None),
        (
            "let a: Int = pos(n); pos(a - 2)",
            vec![1],
            Some("node x = -1"),
        ),
    ] {
        let source =
            format!("{pos} fn g(x: Int) -> Int {{ pos(x) }} fn f(n: Int) -> Int {{ {body} }}");
        assert_eq!(run(&source, &args).as_deref(), expected, "{source}");
    }
}

#[test]
fn each_open_clause_and_call_is_one_question() {
    let source = "
        fn pos(x: Int) -> Int requires x >= 0 requires x < 100 { x }
        fn f(n: Int) -> Int requires pos(n) > 1 ensures result > 0 ensures result > pos(n) {
            let mut sum = 0;
            for i in 0..n { sum += pos(i); }
            if sum > 9 { return sum; }
            pos(n)
        }";
    let front = compile(source);
    let program = TypedProgram::new(&front.ir, &front.typecheck);
    let func = function(&front.ir, "f");
    let count = |is_proved: bool| {
        let questions = questions(&program, &|_, _| is_proved, func);
        let is_return = |place| matches!(place, Place::Return);
        let obligations = questions.obligations.iter();
        let (returns, calls): (Vec<_>, Vec<_>) = obligations.partition(|it| is_return(it.place));
        (returns.len(), calls.len())
    };
    // `pos` has two clauses and four calls; both ways out of `f` share a question.
    assert_eq!(count(false), (2, 8));
    assert_eq!(count(true), (0, 0));
}
