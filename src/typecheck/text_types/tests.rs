use super::*;
use crate::{driver::run_on_compiler_stack, ir_builder::build, parser::parse, resolver::resolve};

/// Compare against the complete checker, including diagnostics with all of their
/// spans, labels, fixes and the order in which they are reported.
fn compare(text: &str, unrelated: usize) -> (TypecheckOutput, usize, usize) {
    let mut src = String::new();
    for i in 0..unrelated {
        if i % 2 == 0 {
            src.push_str(&format!(
                "fn other{i}(n: Int) -> Int {{ let k = n + 1; k }}\n"
            ));
        } else {
            src.push_str(&format!("fn other{i}(n: Int) -> String {{ f\"{{n}}\" }}\n"));
        }
    }
    src.push_str(text);
    src.push_str("\nfn main() -> Int { 0 }\n");
    let file = "inference.aic";
    let (program, diagnostics) = parse(&src, file);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let ir = build(&program.expect("program"));
    let (resolution, _) = resolve(&ir, file);
    let checker = || Checker::new(&ir, &resolution, file, None, None, &ON_DISK);
    BODY_CHECKS.set(0);
    let before = check_all(checker(), checker);
    let old = BODY_CHECKS.replace(0);
    let after = check(checker);
    let new = BODY_CHECKS.replace(0);
    assert_eq!(after.diagnostics, before.diagnostics, "{text}");
    assert_eq!(after.is_stopped, before.is_stopped);
    assert_eq!(after.hole_types.fn_params, before.hole_types.fn_params);
    assert_eq!(after.hole_types.fn_returns, before.hole_types.fn_returns);
    assert_eq!(after.let_binding_types, before.let_binding_types);
    assert_eq!(
        after.let_types_from_later_use,
        before.let_types_from_later_use
    );
    assert_eq!(after.expr_type_hints, before.expr_type_hints);
    assert_eq!(after.call_symbols, before.call_symbols);
    assert_eq!(after.call_graph, before.call_graph);
    assert_eq!(after.function_effect_usage, before.function_effect_usage);
    assert_eq!(after.holes.len(), before.holes.len());
    for (actual, expected) in after.holes.iter().zip(&before.holes) {
        assert_eq!(actual.file, expected.file);
        assert_eq!(actual.span, expected.span);
        assert_eq!(actual.context, expected.context);
        assert_eq!(actual.inferred, expected.inferred);
    }
    (after, old, new)
}

#[test]
fn only_the_interpolated_parameter_and_its_callers_need_retries() {
    run_on_compiler_stack("text-inference-scaling", || {
        let next = r#"fn next(p: _) -> Int { let s = f"{p}"; p + 1 }"#;
        let caller = "fn run() -> Int { next(4) }";
        for unrelated in [0, 64, 256, 1000] {
            for dependent in [false, true] {
                let source = if dependent {
                    format!("{next}\n{caller}")
                } else {
                    next.to_string()
                };
                let (out, before, after) = compare(&source, unrelated);
                assert!(!out.diagnostics.iter().any(is_error));
                assert_eq!(out.holes[0].inferred, "Int");
                let affected = 1 + usize::from(dependent);
                let total = unrelated + affected + 1;
                eprintln!("unrelated={unrelated} affected={affected} checks={before} -> {after}");
                assert_eq!(before, 3 * total);
                assert_eq!(after, total + 2 * affected);
            }
        }
    })
    .expect("compiler stack");
}

#[test]
fn the_full_and_local_checks_agree_on_bindings_and_failures() {
    run_on_compiler_stack("text-inference", || {
        let cases = [
            r#"fn show(p: _) -> String { f"{p}" }"#,
            r#"fn show(p: _) -> String { f"{p}" } fn run() -> String { show(42) }"#,
            r#"fn run() -> String { show(42) } fn show(p: _) -> String { f"{p}" }"#,
            r#"fn next(p: _) -> Int { let t = || -> String { f"{p}" }; p + 1 }"#,
            r#"fn id[T](value: T) -> T { value }
               fn next(p: _) -> Int { let t = f"{p}"; id(p) + 1 }"#,
            r#"fn next[T](p: _, x: T) -> Int { let s = f"{p}"; p + 1 }
               fn run() -> Int { next(1, "a") }"#,
            r#"fn blank[T]() -> Option[T] { None }
               fn run() -> Int {
                   let x = blank();
                   if let Some(n) = x { let t = f"{n}"; };
                   let typed: Option[Int] = x;
                   4
               }"#,
            r#"fn show(p: _) -> String { f"{p}" }
               fn run() -> String { show(42) } fn bad() -> String { show("oops") }"#,
            r#"fn next(p: _) -> Int { let s = f"{p}"; next(p) }"#,
            r#"fn next(p: _) -> Int { let s = f"{p}"; other(p) }
               fn other(x: Int) -> Int { next(x) }"#,
            r#"fn next(p: _) -> Int { let t = f"{p}"; let i: Int = p; let s: String = p; i }"#,
            r#"fn next(p: _) -> Int { let t = f"{p}"; let z: Strnig = 3; no_such_name(p); false }"#,
        ];
        for source in cases {
            let (out, _, _) = compare(source, 4);
            if source == cases[0] {
                assert_eq!(out.holes[0].inferred, "String");
            }
        }
        for ordinary in [
            r#"fn next(p: Int) -> Int { let s = f"{p}"; p + 1 }"#,
            "fn next(p: _) -> Int { p + 1 }",
        ] {
            let (_, old, new) = compare(ordinary, 10);
            assert_eq!((old, new), (12, 12));
        }
    })
    .expect("compiler stack");
}
