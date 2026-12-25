use std::fs;
use std::path::Path;
use std::{collections::BTreeSet, path::PathBuf};

use aicore::codegen::emit_llvm;
use aicore::contracts::verify_static;
use aicore::diagnostics::Severity;
use aicore::formatter::format_program;
use aicore::ir_builder::build;
use aicore::parser::parse;
use aicore::project::init_project;
use aicore::resolver::resolve;
use aicore::toolchain::ENV_AIC_STD_ROOT;
use aicore::typecheck::check;
use aicore::{driver::has_errors, driver::run_frontend};
use tempfile::tempdir;

mod support;

fn lower(source: &str) -> aicore::ir::Program {
    let (program, diags) = parse(source, "unit.aic");
    assert!(diags.is_empty(), "parse diagnostics: {diags:#?}");
    build(&program.expect("program"))
}

fn symbol_ids(ir: &aicore::ir::Program) -> Vec<u32> {
    ir.symbols.iter().map(|s| s.id.0).collect()
}

fn type_ids(ir: &aicore::ir::Program) -> Vec<u32> {
    ir.types.iter().map(|t| t.id.0).collect()
}

fn protocol_replay_tests_enabled() -> bool {
    matches!(
        std::env::var("AIC_ENABLE_PROTOCOL_REPLAY"),
        Ok(value) if value == "1" || value.eq_ignore_ascii_case("true")
    )
}

fn assert_delegate_call(
    source: &str,
    file: &str,
    function_name: &str,
    delegate_name: &str,
    arity: usize,
) {
    let (program, diags) = parse(source, file);
    assert!(diags.is_empty(), "parse diagnostics: {diags:#?}");
    let program = program.expect("program");

    let function = program
        .items
        .iter()
        .find_map(|item| match item {
            aicore::ast::Item::Function(function) if function.name == function_name => {
                Some(function)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing function `{function_name}`"));

    assert!(
        function.body.stmts.is_empty(),
        "`{function_name}` should be a direct delegation wrapper"
    );
    let tail = function
        .body
        .tail
        .as_ref()
        .unwrap_or_else(|| panic!("`{function_name}` should have a tail expression"));
    // A wrapper that makes the owner of a handle matches on the delegated call.
    let tail = match &tail.kind {
        aicore::ast::ExprKind::Match { expr, .. } => expr,
        _ => tail,
    };

    match &tail.kind {
        aicore::ast::ExprKind::Call { callee, args, .. } => {
            match &callee.kind {
                aicore::ast::ExprKind::Var(name) => {
                    assert_eq!(
                        name, delegate_name,
                        "`{function_name}` should call `{delegate_name}`"
                    );
                }
                aicore::ast::ExprKind::FieldAccess { base, field } => match &base.kind {
                    aicore::ast::ExprKind::Var(module_name) => {
                        assert_eq!(
                            format!("{module_name}.{field}"),
                            delegate_name,
                            "`{function_name}` should call `{delegate_name}`"
                        );
                    }
                    _ => panic!(
                        "`{function_name}` delegate field access base must be a variable name"
                    ),
                },
                _ => panic!("`{function_name}` delegate callee must be a variable name"),
            }
            assert_eq!(
                args.len(),
                arity,
                "`{function_name}` should forward {arity} arguments"
            );
        }
        _ => panic!("`{function_name}` tail must be a call expression"),
    }
}

fn collect_ir_call_paths(expr: &aicore::ir::Expr, out: &mut Vec<String>) {
    match &expr.kind {
        aicore::ir::ExprKind::Call { callee, args, .. } => {
            let mut segments = Vec::new();
            let mut current = &callee.kind;
            loop {
                match current {
                    aicore::ir::ExprKind::Var(name) => {
                        segments.push(name.clone());
                        break;
                    }
                    aicore::ir::ExprKind::FieldAccess { base, field } => {
                        segments.push(field.clone());
                        current = &base.kind;
                    }
                    _ => break,
                }
            }
            if !segments.is_empty() {
                segments.reverse();
                out.push(segments.join("."));
            }
            collect_ir_call_paths(callee, out);
            for arg in args {
                collect_ir_call_paths(arg, out);
            }
        }
        aicore::ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                collect_ir_call_paths(arg, out);
            }
        }
        aicore::ir::ExprKind::Closure { body, .. }
        | aicore::ir::ExprKind::UnsafeBlock { block: body }
        | aicore::ir::ExprKind::Block { block: body } => {
            collect_ir_call_paths_in_block(body, out);
        }
        aicore::ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            collect_ir_call_paths(cond, out);
            collect_ir_call_paths_in_block(then_block, out);
            collect_ir_call_paths_in_block(else_block, out);
        }
        aicore::ir::ExprKind::While { cond, body, .. } => {
            collect_ir_call_paths(cond, out);
            collect_ir_call_paths_in_block(body, out);
        }
        aicore::ir::ExprKind::Loop { body, .. } => collect_ir_call_paths_in_block(body, out),
        aicore::ir::ExprKind::Break {
            expr: Some(inner), ..
        }
        | aicore::ir::ExprKind::Return { expr: Some(inner) }
        | aicore::ir::ExprKind::Borrow { expr: inner, .. }
        | aicore::ir::ExprKind::Await { expr: inner }
        | aicore::ir::ExprKind::Try { expr: inner }
        | aicore::ir::ExprKind::Unary { expr: inner, .. } => collect_ir_call_paths(inner, out),
        aicore::ir::ExprKind::Break { expr: None, .. }
        | aicore::ir::ExprKind::Return { expr: None }
        | aicore::ir::ExprKind::Continue { .. }
        | aicore::ir::ExprKind::Int(..)
        | aicore::ir::ExprKind::Float(..)
        | aicore::ir::ExprKind::Bool(_)
        | aicore::ir::ExprKind::Char(_)
        | aicore::ir::ExprKind::String(_)
        | aicore::ir::ExprKind::Unit
        | aicore::ir::ExprKind::Var(_) => {}
        aicore::ir::ExprKind::Match { expr, arms } => {
            collect_ir_call_paths(expr, out);
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    collect_ir_call_paths(guard, out);
                }
                collect_ir_call_paths(&arm.body, out);
            }
        }
        aicore::ir::ExprKind::Binary { lhs, rhs, .. } => {
            collect_ir_call_paths(lhs, out);
            collect_ir_call_paths(rhs, out);
        }
        aicore::ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                collect_ir_call_paths(value, out);
            }
        }
        aicore::ir::ExprKind::FieldAccess { base, .. } => collect_ir_call_paths(base, out),
    }
}

fn collect_ir_call_paths_and_symbols(
    expr: &aicore::ir::Expr,
    out: &mut Vec<(String, Option<aicore::ir::SymbolId>)>,
) {
    match &expr.kind {
        aicore::ir::ExprKind::Call {
            callee,
            args,
            symbol,
            ..
        } => {
            let mut segments = Vec::new();
            let mut current = &callee.kind;
            loop {
                match current {
                    aicore::ir::ExprKind::Var(name) => {
                        segments.push(name.clone());
                        break;
                    }
                    aicore::ir::ExprKind::FieldAccess { base, field } => {
                        segments.push(field.clone());
                        current = &base.kind;
                    }
                    _ => break,
                }
            }
            if !segments.is_empty() {
                segments.reverse();
                out.push((segments.join("."), *symbol));
            }
            collect_ir_call_paths_and_symbols(callee, out);
            for arg in args {
                collect_ir_call_paths_and_symbols(arg, out);
            }
        }
        aicore::ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                collect_ir_call_paths_and_symbols(arg, out);
            }
        }
        aicore::ir::ExprKind::Closure { body, .. }
        | aicore::ir::ExprKind::UnsafeBlock { block: body }
        | aicore::ir::ExprKind::Block { block: body } => {
            collect_ir_call_paths_and_symbols_in_block(body, out);
        }
        aicore::ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            collect_ir_call_paths_and_symbols(cond, out);
            collect_ir_call_paths_and_symbols_in_block(then_block, out);
            collect_ir_call_paths_and_symbols_in_block(else_block, out);
        }
        aicore::ir::ExprKind::While { cond, body, .. } => {
            collect_ir_call_paths_and_symbols(cond, out);
            collect_ir_call_paths_and_symbols_in_block(body, out);
        }
        aicore::ir::ExprKind::Loop { body, .. } => {
            collect_ir_call_paths_and_symbols_in_block(body, out)
        }
        aicore::ir::ExprKind::Break {
            expr: Some(inner), ..
        }
        | aicore::ir::ExprKind::Return { expr: Some(inner) }
        | aicore::ir::ExprKind::Borrow { expr: inner, .. }
        | aicore::ir::ExprKind::Await { expr: inner }
        | aicore::ir::ExprKind::Try { expr: inner }
        | aicore::ir::ExprKind::Unary { expr: inner, .. } => {
            collect_ir_call_paths_and_symbols(inner, out)
        }
        aicore::ir::ExprKind::Break { expr: None, .. }
        | aicore::ir::ExprKind::Return { expr: None }
        | aicore::ir::ExprKind::Continue { .. }
        | aicore::ir::ExprKind::Int(..)
        | aicore::ir::ExprKind::Float(..)
        | aicore::ir::ExprKind::Bool(_)
        | aicore::ir::ExprKind::Char(_)
        | aicore::ir::ExprKind::String(_)
        | aicore::ir::ExprKind::Unit
        | aicore::ir::ExprKind::Var(_) => {}
        aicore::ir::ExprKind::Match { expr, arms } => {
            collect_ir_call_paths_and_symbols(expr, out);
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    collect_ir_call_paths_and_symbols(guard, out);
                }
                collect_ir_call_paths_and_symbols(&arm.body, out);
            }
        }
        aicore::ir::ExprKind::Binary { lhs, rhs, .. } => {
            collect_ir_call_paths_and_symbols(lhs, out);
            collect_ir_call_paths_and_symbols(rhs, out);
        }
        aicore::ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                collect_ir_call_paths_and_symbols(value, out);
            }
        }
        aicore::ir::ExprKind::FieldAccess { base, .. } => {
            collect_ir_call_paths_and_symbols(base, out)
        }
    }
}

fn collect_ir_call_paths_in_block(block: &aicore::ir::Block, out: &mut Vec<String>) {
    for stmt in &block.stmts {
        match stmt {
            aicore::ir::Stmt::Let { expr, .. }
            | aicore::ir::Stmt::Assign { expr, .. }
            | aicore::ir::Stmt::Expr { expr, .. }
            | aicore::ir::Stmt::Assert { expr, .. } => collect_ir_call_paths(expr, out),
            aicore::ir::Stmt::Return {
                expr: Some(expr), ..
            } => collect_ir_call_paths(expr, out),
            aicore::ir::Stmt::Return { expr: None, .. } => {}
        }
    }
    if let Some(tail) = &block.tail {
        collect_ir_call_paths(tail, out);
    }
}

fn collect_ir_call_paths_and_symbols_in_block(
    block: &aicore::ir::Block,
    out: &mut Vec<(String, Option<aicore::ir::SymbolId>)>,
) {
    for stmt in &block.stmts {
        match stmt {
            aicore::ir::Stmt::Let { expr, .. }
            | aicore::ir::Stmt::Assign { expr, .. }
            | aicore::ir::Stmt::Expr { expr, .. }
            | aicore::ir::Stmt::Assert { expr, .. } => collect_ir_call_paths_and_symbols(expr, out),
            aicore::ir::Stmt::Return {
                expr: Some(expr), ..
            } => collect_ir_call_paths_and_symbols(expr, out),
            aicore::ir::Stmt::Return { expr: None, .. } => {}
        }
    }
    if let Some(tail) = &block.tail {
        collect_ir_call_paths_and_symbols(tail, out);
    }
}

fn assert_intrinsic_declaration(source: &str, file: &str, function_name: &str, arity: usize) {
    let (program, diags) = parse(source, file);
    assert!(diags.is_empty(), "parse diagnostics: {diags:#?}");
    let program = program.expect("program");

    let function = program
        .items
        .iter()
        .find_map(|item| match item {
            aicore::ast::Item::Function(function) if function.name == function_name => {
                Some(function)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing function `{function_name}`"));

    assert!(
        function.is_intrinsic,
        "`{function_name}` should be declared with `intrinsic fn`"
    );
    assert_eq!(
        function.params.len(),
        arity,
        "`{function_name}` should expose {arity} parameters"
    );
    assert!(
        function.body.stmts.is_empty() && function.body.tail.is_none(),
        "`{function_name}` intrinsic declaration must not include a body"
    );
}

#[test]
fn unit_parse_module_and_imports() {
    let src = "module a.b; import std.io; fn main() -> Int { 0 }";
    let (program, diags) = parse(src, "unit.aic");
    assert!(diags.is_empty());
    let program = program.expect("program");
    assert!(program.module.is_some());
    assert_eq!(program.imports.len(), 1);
}

#[test]
fn unit_parse_function_generics() {
    let src = "fn id[T](x: T) -> T { x }";
    let (program, diags) = parse(src, "unit.aic");
    assert!(diags.is_empty());
    let program = program.expect("program");
    match &program.items[0] {
        aicore::ast::Item::Function(f) => assert_eq!(f.generics.len(), 1),
        _ => panic!("expected fn"),
    }
}

#[test]
fn unit_intrinsic_declaration_typechecks_and_serializes_metadata() {
    let src = r#"
module std.intrinsic_test;

intrinsic fn aic_path_is_abs_intrinsic(path: String) -> Bool effects { fs };

fn main() -> Int { 0 }
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);

    let ir_json = serde_json::to_value(&ir).expect("serialize ir");
    let functions = ir_json["items"]
        .as_array()
        .expect("items array")
        .iter()
        .filter_map(|item| item.get("Function"))
        .collect::<Vec<_>>();
    let intrinsic = functions
        .iter()
        .find(|func| func["name"] == "aic_path_is_abs_intrinsic")
        .expect("intrinsic function in IR JSON");
    assert_eq!(intrinsic["is_intrinsic"], true);
    assert_eq!(intrinsic["intrinsic_abi"], "runtime");
}

#[test]
fn unit_intrinsic_declaration_with_body_reports_e1093() {
    let src = r#"intrinsic fn aic_bad_intrinsic() -> Int { 1 }"#;
    let (_program, diags) = parse(src, "unit.aic");
    assert!(diags.iter().any(|d| d.code == "E1093"), "diags={diags:#?}");
}
#[test]
fn unit_parse_struct_literal_expression() {
    let src = "struct S { x: Int } fn f() -> Int { let s = S { x: 1 }; s.x }";
    let (program, diags) = parse(src, "unit.aic");
    assert!(diags.is_empty(), "diags={diags:#?}");
    assert!(program.is_some());
}

#[test]
fn unit_tuple_types_destructure_and_match_typecheck() {
    let src = r#"
fn swap(a: Int, b: Int) -> (Int, Int) {
    (b, a)
}

fn tuple_first[T, U](pair: (T, U)) -> T {
    pair.0
}

fn main() -> Int {
    let pair = swap(2, 40);
    let (left, right) = pair;
    let matched = match pair {
        (40, value) => value,
        _ => 0,
    };
    tuple_first((left + matched, right))
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_struct_impl_methods_and_method_call_typecheck() {
    let src = r#"
struct User { age: Int }

impl User {
    fn new(age: Int) -> User {
        User { age: age }
    }

    fn age_plus(self) -> Int {
        self.age + 12
    }

    fn is_adult(self) -> Bool {
        self.age >= 18
    }
}

fn main() -> Int {
    let user = User::new(30);
    if user.is_adult() {
        user.age_plus()
    } else {
        0
    }
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_enum_impl_methods_and_chained_calls_typecheck() {
    let src = r#"
enum Wrap {
    Empty,
    Value(Int),
}

impl Wrap {
    fn unwrap_or(self: Wrap, fallback: Int) -> Int {
        match self {
            Value(value) => value,
            Empty => fallback,
        }
    }

    fn map(self: Wrap, mapper: Fn(Int) -> Int) -> Wrap {
        match self {
            Value(value) => Value(mapper(value)),
            Empty => Empty(),
        }
    }

    fn and_then(self: Wrap, mapper: Fn(Int) -> Wrap) -> Wrap {
        match self {
            Value(value) => mapper(value),
            Empty => Empty(),
        }
    }
}

fn add_one(x: Int) -> Int {
    x + 1
}

fn keep_even(x: Int) -> Wrap {
    if x % 2 == 0 { Value(x) } else { Empty() }
}

fn main() -> Int {
    let a = Value(41).map(add_one).and_then(keep_even).unwrap_or(0);
    let b = Empty().map(add_one).unwrap_or(7);
    a + b
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_resolver_duplicate_field() {
    let src = "struct S { x: Int, x: Int }";
    let ir = lower(src);
    let (_res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.iter().any(|d| d.code == "E1101"));
}

#[test]
fn unit_typecheck_unknown_symbol() {
    let src = "fn f() -> Int { missing }";
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1208"));
}

#[test]
fn unit_module_qualified_function_call_infers_return_type_for_let_binding() {
    let dir = tempdir().expect("tempdir");
    let source_path = dir.path().join("main.aic");
    fs::write(
        &source_path,
        r#"
import std.string;
import std.vec;

fn empty_len() -> Int {
    let values: Vec[String] = vec.new_vec();
    vec.vec_len(values)
}

fn f(text: String, offset: Int) -> Int {
    let text_len = string.len(text);
    if offset >= text_len {
        0
    } else {
        let ch = string.substring(text, offset, offset + 1);
        if ch == "f" { 1 } else { 2 }
    }
}
"#,
    )
    .expect("write source");

    let out = run_frontend(&source_path).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E1232" || d.code == "E1208"),
        "qualified std.string calls should not degrade to unknown types: {:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_exhaustive_option_match_with_vec_get_is_accepted() {
    let dir = tempdir().expect("tempdir");
    let source_path = dir.path().join("main.aic");
    fs::write(
        &source_path,
        r#"
import std.vec;

fn last_or_zero(values: Vec[Int]) -> Int {
    let count = vec.vec_len(values);
    if count == 0 {
        0
    } else {
        match vec.get(values, count - 1) {
            Some(value) => value,
            None => 0,
        }
    }
}
"#,
    )
    .expect("write source");

    let out = run_frontend(&source_path).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
    assert!(
        !out.diagnostics.iter().any(|d| d.code == "E1246"),
        "exhaustive Option matches must satisfy exhaustiveness: {:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_typecheck_rejects_implicit_int_float_coercion() {
    let src = "fn bad() -> Float { 1 + 2.0 }";
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        out.diagnostics.iter().any(|d| d.code == "E1230"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_typecheck_float_width_alias_and_literal_context_typecheck() {
    let src = r#"
fn take_f32(x: Float32) -> Float32 { x }
fn take_f64(x: Float64) -> Float64 { x }
fn take_float_alias(x: Float) -> Float64 { x }

fn main() -> Int {
    let from_ctx_f32: Float32 = 1.25;
    let from_ctx_f64: Float64 = 2.5;
    let alias: Float = 3.75;
    let _f32_direct: Float32 = take_f32(4.5);
    let _f32_roundtrip: Float32 = take_f32(from_ctx_f32);
    let _f64_roundtrip: Float64 = take_f64(alias);
    let _alias_roundtrip: Float = take_float_alias(from_ctx_f64);
    0
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_typecheck_rejects_mixed_float_width_ops_with_stable_diagnostics() {
    let src = r#"
fn sample(a: Float32, b: Float64) -> Int {
    let _arith = a + b;
    let _cmp = a < b;
    let _eq = a == b;
    0
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "E1230" && d.message.contains("matching float widths")),
        "diags={:#?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "E1232" && d.message.contains("floats require matching width")),
        "diags={:#?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "E1231" && d.message.contains("floats must match width")),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_typecheck_orders_strings_and_rejects_mixed_comparisons() {
    let ok = r#"
fn main() -> Bool {
    "alpha" < "beta" && "b" >= "a"
}
"#;
    let ir = lower(ok);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics.iter().any(|d| d.is_error()),
        "diags={:#?}",
        out.diagnostics
    );

    let src = r#"
fn main() -> Bool {
    "alpha" < 1
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        out.diagnostics.iter().any(|d| d.code == "E1232"
            && d.message
                .contains("must have the same type, found 'String' and 'Int'")),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_typecheck_rejects_float_width_assignment_and_call_mismatches() {
    let src = r#"
fn want_f32(x: Float32) -> Float32 { x }

fn main() -> Int {
    let default_float = 1.0;
    let wide: Float64 = default_float;
    let _bad_assign_from_wide: Float32 = wide;
    let _bad_assign_from_default: Float32 = default_float;
    let _bad_call = want_f32(wide);
    0
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    let e1204_count = out.diagnostics.iter().filter(|d| d.code == "E1204").count();
    assert!(e1204_count >= 2, "diags={:#?}", out.diagnostics);
    assert!(
        out.diagnostics.iter().any(|d| d.code == "E1214"
            && d.message.contains("Float32")
            && d.message.contains("Float64")),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_trait_bounded_generic_accepts_multiple_impl_types() {
    let src = r#"
trait Order[T];
impl Order[Int];
impl Order[Bool];

fn pick[T: Order](a: T, b: T) -> T {
    a
}

fn as_int(v: Bool) -> Int {
    match v {
        true => 1,
        false => 0,
    }
}

fn demo() -> Int {
    let x = pick(41, 42);
    let y = pick(true, false);
    x + as_int(y)
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics.iter().any(|d| d.code == "E1258"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_trait_bounded_generic_reports_missing_impl() {
    let src = r#"
trait Order[T];
impl Order[Int];

fn pick[T: Order](a: T, b: T) -> T {
    a
}

fn demo() -> Bool {
    pick(true, false)
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1258"));
}

#[test]
fn unit_trait_method_static_dispatch_generic_call_typechecks() {
    let src = r#"
trait Score[T] {
    fn score(self: T) -> Int;
}

struct Meter { value: Int }

impl Score[Meter] {
    fn score(self: Meter) -> Int {
        self.value + 1
    }
}

fn eval[T: Score](x: T) -> Int {
    x.score()
}

fn main() -> Int {
    eval(Meter { value: 41 })
}
"#;
    let (program, parse_diags) = parse(src, "unit.aic");
    assert!(
        parse_diags.is_empty(),
        "parse diagnostics: {parse_diags:#?}"
    );
    let ir = build(&program.expect("program"));
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_async_trait_method_static_dispatch_generic_call_typechecks() {
    let src = r#"
trait Fetch[T] {
    async fn get(self: T) -> Int;
}

struct Worker { base: Int }

impl Fetch[Worker] {
    async fn get(self: Worker) -> Int {
        self.base + 1
    }
}

async fn eval[T: Fetch](x: T) -> Int {
    await x.get()
}

async fn main() -> Int {
    await eval(Worker { base: 41 })
}
"#;
    let (program, parse_diags) = parse(src, "unit.aic");
    assert!(
        parse_diags.is_empty(),
        "parse diagnostics: {parse_diags:#?}"
    );
    let ir = build(&program.expect("program"));
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_async_dyn_trait_method_call_typechecks() {
    let src = r#"
trait Fetch {
    async fn get(self: Self) -> Int;
}

struct Worker { base: Int }

impl Fetch[Worker] {
    async fn get(self: Worker) -> Int {
        self.base + 1
    }
}

async fn score(x: dyn Fetch) -> Int {
    await x.get()
}

async fn main() -> Int {
    await score(Worker { base: 41 })
}
"#;
    let (program, parse_diags) = parse(src, "unit.aic");
    assert!(
        parse_diags.is_empty(),
        "parse diagnostics: {parse_diags:#?}"
    );
    let ir = build(&program.expect("program"));
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_dyn_trait_object_safety_rejects_trait_generics() {
    let src = r#"
trait Score[T] {
    fn score(self: T) -> Int;
}

struct Meter { value: Int }

impl Score[Meter] {
    fn score(self: Meter) -> Int {
        self.value
    }
}

fn main() -> Int {
    let _h: dyn Score = Meter { value: 1 };
    0
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        out.diagnostics.iter().any(|d| {
            d.code == "E1370"
                && d.message.contains("object-safe")
                && d.message.contains("trait generics")
        }),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_dyn_trait_object_safety_rejects_self_in_return_type() {
    let src = r#"
trait Cloneable {
    fn clone(self: Self) -> Self;
}

struct Item { value: Int }

impl Cloneable[Item] {
    fn clone(self: Item) -> Item {
        self
    }
}

fn main() -> Int {
    let _h: dyn Cloneable = Item { value: 1 };
    0
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        out.diagnostics.iter().any(|d| {
            d.code == "E1370"
                && d.message.contains("object-safe")
                && d.message.contains("return type")
        }),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_trait_method_impl_missing_required_method_reports_diagnostic() {
    let src = r#"
trait Score[T] {
    fn score(self: T) -> Int;
}

struct Meter { value: Int }

impl Score[Meter] {
}
"#;
    let (program, parse_diags) = parse(src, "unit.aic");
    assert!(
        parse_diags.is_empty(),
        "parse diagnostics: {parse_diags:#?}"
    );
    let ir = build(&program.expect("program"));
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    let mut all_diags = resolve_diags;
    all_diags.extend(out.diagnostics);
    assert!(
        all_diags.iter().any(|d| {
            d.message.contains("missing")
                && d.message.contains("method")
                && d.message.contains("score")
        }),
        "diags={all_diags:#?}"
    );
}

#[test]
fn unit_trait_method_impl_signature_mismatch_reports_diagnostic() {
    let src = r#"
trait Score[T] {
    fn score(self: T) -> Int;
}

struct Meter { value: Int }

impl Score[Meter] {
    fn score(self: Meter) -> Bool {
        true
    }
}
"#;
    let (program, parse_diags) = parse(src, "unit.aic");
    assert!(
        parse_diags.is_empty(),
        "parse diagnostics: {parse_diags:#?}"
    );
    let ir = build(&program.expect("program"));
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    let mut all_diags = resolve_diags;
    all_diags.extend(out.diagnostics);
    assert!(
        all_diags.iter().any(|d| {
            d.message.contains("score")
                && (d.message.contains("signature")
                    || d.message.contains("mismatch")
                    || d.message.contains("return"))
        }),
        "diags={all_diags:#?}"
    );
}

#[test]
fn unit_drop_trait_surface_with_self_receiver_typechecks() {
    let src = r#"
trait Drop[T] {
    fn drop(self) -> ();
}

struct Probe { id: Int }

impl Drop[Probe] {
    fn drop(self) -> () {
        let _id = self.id;
        ()
    }
}

fn main() -> Int {
    let probe = Probe { id: 41 };
    probe.id
}
"#;
    let (program, parse_diags) = parse(src, "unit.aic");
    assert!(
        parse_diags.is_empty(),
        "parse diagnostics: {parse_diags:#?}"
    );
    let ir = build(&program.expect("program"));
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_drop_trait_impl_missing_drop_reports_diagnostic() {
    let src = r#"
trait Drop[T] {
    fn drop(self) -> ();
}

struct Probe { id: Int }

impl Drop[Probe] {
}
"#;
    let (program, parse_diags) = parse(src, "unit.aic");
    assert!(
        parse_diags.is_empty(),
        "parse diagnostics: {parse_diags:#?}"
    );
    let ir = build(&program.expect("program"));
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    let mut all_diags = resolve_diags;
    all_diags.extend(out.diagnostics);
    assert!(
        all_diags
            .iter()
            .any(|d| d.message.contains("Drop") && d.message.contains("drop")),
        "diags={all_diags:#?}"
    );
}

#[test]
fn unit_drop_trait_impl_signature_mismatch_reports_diagnostic() {
    let src = r#"
trait Drop[T] {
    fn drop(self) -> ();
}

struct Probe { id: Int }

impl Drop[Probe] {
    fn drop(self, extra: Int) -> () {
        let _extra = extra;
        ()
    }
}
"#;
    let (program, parse_diags) = parse(src, "unit.aic");
    assert!(
        parse_diags.is_empty(),
        "parse diagnostics: {parse_diags:#?}"
    );
    let ir = build(&program.expect("program"));
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    let mut all_diags = resolve_diags;
    all_diags.extend(out.diagnostics);
    assert!(
        all_diags
            .iter()
            .any(|d| d.message.contains("Drop.drop") || d.message.contains("Drop")),
        "diags={all_diags:#?}"
    );
}

#[test]
fn unit_where_clause_multiple_bounds_are_enforced() {
    let src = r#"
trait A[T];
trait B[T];
impl A[Int];
impl B[Int];

fn accept[T](x: T) -> T where T: A + B {
    x
}

fn main() -> Int {
    accept(41)
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_where_clause_missing_bound_reports_e1258() {
    let src = r#"
trait A[T];
trait B[T];
impl A[Int];

fn accept[T](x: T) -> T where T: A + B {
    x
}

fn main() -> Int {
    accept(41)
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1258"));
}

#[test]
fn unit_async_call_requires_await_for_value_use() {
    let src = r#"
async fn ping() -> Int {
    41
}

async fn main() -> Int {
    await ping() + 1
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E1256" || d.code == "E1257"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_await_outside_async_function_is_rejected() {
    let src = r#"
async fn ping() -> Int { 1 }
fn bad() -> Int { await ping() }
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1256"));
}

#[test]
fn unit_await_non_async_value_is_rejected() {
    let src = r#"
async fn main() -> Int {
    await 1
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1257"));
}

#[test]
fn unit_await_net_async_submit_bridge_typechecks() {
    let src = r#"
enum NetError {
    NotFound,
    Timeout,
    Io,
}

struct AsyncIntOp {
    handle: Int,
}

fn async_accept_submit(listener: Int, timeout_ms: Int) -> Result[AsyncIntOp, NetError] {
    if timeout_ms > 0 {
        Ok(AsyncIntOp { handle: listener + timeout_ms })
    } else {
        Err(Timeout)
    }
}

async fn main() -> Int {
    let accepted = await async_accept_submit(0, 10);
    let a = match accepted {
        Ok(_) => 1,
        Err(_) => 1,
    };
    a
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E1256" || d.code == "E1257"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_await_tls_async_submit_bridge_typechecks() {
    let src = r#"
enum TlsError {
    Timeout,
    Io,
}

struct AsyncIntOp {
    handle: Int,
}

struct AsyncStringOp {
    handle: Int,
}

fn tls_async_send_submit(stream: Int, timeout_ms: Int) -> Result[AsyncIntOp, TlsError] {
    if timeout_ms > 0 {
        Ok(AsyncIntOp { handle: stream + timeout_ms })
    } else {
        Err(Timeout())
    }
}

fn tls_async_recv_submit(max_bytes: Int, timeout_ms: Int) -> Result[AsyncStringOp, TlsError] {
    if timeout_ms > 0 {
        Ok(AsyncStringOp { handle: max_bytes + timeout_ms })
    } else {
        Err(Timeout())
    }
}

async fn main() -> Int {
    let sent = await tls_async_send_submit(0, 10);
    let recv = await tls_async_recv_submit(8, 10);
    let a = match sent {
        Ok(_) => 1,
        Err(_) => 1,
    };
    let b = match recv {
        Ok(_) => 1,
        Err(_) => 1,
    };
    a + b
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E1256" || d.code == "E1257"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_await_fs_async_submit_bridge_typechecks() {
    let src = r#"
enum FsError {
    Timeout,
    Io,
}

struct AsyncFsBoolOp {
    handle: Int,
}

struct AsyncFsTextOp {
    handle: Int,
}

struct AsyncFsBytesOp {
    handle: Int,
}

fn async_write_text_submit(path: String, content: String) -> Result[AsyncFsBoolOp, FsError] {
    if path == content {
        Ok(AsyncFsBoolOp { handle: 1 })
    } else {
        Err(Timeout())
    }
}

fn async_read_text_submit(path: String) -> Result[AsyncFsTextOp, FsError] {
    if path != "" {
        Ok(AsyncFsTextOp { handle: 2 })
    } else {
        Err(Timeout())
    }
}

fn async_read_bytes_submit(path: String) -> Result[AsyncFsBytesOp, FsError] {
    if path != "" {
        Ok(AsyncFsBytesOp { handle: 3 })
    } else {
        Err(Timeout())
    }
}

async fn main() -> Int {
    let wrote = await async_write_text_submit("x", "x");
    let text = await async_read_text_submit("x");
    let bytes = await async_read_bytes_submit("x");
    let a = match wrote {
        Ok(_) => 1,
        Err(_) => 1,
    };
    let b = match text {
        Ok(_) => 1,
        Err(_) => 1,
    };
    let c = match bytes {
        Ok(_) => 1,
        Err(_) => 1,
    };
    a + b + c
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E1256" || d.code == "E1257"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_fn_type_and_closure_typecheck() {
    let src = r#"
fn apply(f: Fn(Int) -> Int, x: Int) -> Int {
    f(x)
}

fn main() -> Int {
    let inc = |x: Int| -> Int { x + 1 };
    apply(inc, 41)
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_closure_parameter_requires_explicit_type() {
    let src = r#"
fn apply(f: Fn(Int) -> Int, x: Int) -> Int {
    f(x)
}

fn main() -> Int {
    let inc = |x| -> Int { x + 1 };
    apply(inc, 41)
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        out.diagnostics.iter().any(|d| d.code == "E1280"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_closure_parameter_is_inferred_from_fn_context() {
    let src = r#"
fn apply(f: Fn(Int) -> Int, x: Int) -> Int {
    f(x)
}

fn main() -> Int {
    apply(|x| -> Int { x + 1 }, 41)
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_closure_parameter_is_inferred_from_struct_field_context() {
    let src = r#"
struct Mapper[T] { apply: T }

fn main() -> Int {
    let mapper: Mapper[Fn(Int) -> Int] = Mapper {
        apply: |x| -> Int { x + 1 }
    };
    let apply = mapper.apply;
    apply(41)
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_closure_parameter_requires_concrete_struct_field_context() {
    let src = r#"
struct Mapper[T] { apply: T }

fn main() -> Int {
    let _mapper = Mapper {
        apply: |x| -> Int { x + 1 }
    };
    0
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        out.diagnostics.iter().any(|d| d.code == "E1280"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_zero_arg_closure_typechecks() {
    let src = r#"
fn apply(f: Fn() -> Int) -> Int {
    f()
}

fn main() -> Int {
    let one = || -> Int { 1 };
    apply(one)
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_break_outside_loop_is_rejected() {
    let src = r#"
fn bad() -> Int {
    break 1
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1275"));
}

#[test]
fn unit_continue_outside_loop_is_rejected() {
    let src = r#"
fn bad() -> Int {
    continue
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1276"));
}

#[test]
fn unit_while_condition_must_be_bool() {
    let src = r#"
fn bad() -> Int {
    while 1 {
        ()
    };
    0
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1273"));
}

#[test]
fn unit_loop_break_type_mismatch_is_rejected() {
    let src = r#"
fn bad() -> Int {
    let _x = loop {
        if true {
            break 1
        } else {
            break false
        }
    };
    0
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1274"));
}

#[test]
fn unit_for_range_loop_infers_binding_type_and_allows_control_flow() {
    let src = r#"
fn sum(n: Int) -> Int {
    let mut total = 0;
    for i in 0..n {
        if i == 2 {
            continue;
        } else {
            ()
        };
        if i == 7 {
            break;
        } else {
            ()
        };
        total = total + i;
    };
    total
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_for_range_function_loop_infers_int_binding() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
import std.vec;

fn sum(n: Int) -> Int {
    let mut total = 0;
    for i in range(0, n) {
        total = total + i;
    };
    total
}
"#,
    )
    .expect("write source");
    let front = run_frontend(&path).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diags={:#?}",
        front.diagnostics
    );
}

#[test]
fn unit_template_literal_shows_scalars_and_rejects_other_values() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
import std.string;

fn sample(age: Int, ok: Bool) -> String {
    f"age={age} ok={ok}"
}
"#,
    )
    .expect("write source");
    let front = run_frontend(&path).expect("frontend");
    assert!(
        !has_errors(&front.diagnostics),
        "diags={:#?}",
        front.diagnostics
    );

    fs::write(
        &path,
        r#"
import std.string;

fn sample(pair: (Int, Int)) -> String {
    f"pair={pair}"
}
"#,
    )
    .expect("write source");
    let front = run_frontend(&path).expect("frontend");
    assert!(
        front
            .diagnostics
            .iter()
            .any(|d| d.code == "E1204" && d.message.contains("cannot show a value of type")),
        "diags={:#?}",
        front.diagnostics
    );
}
#[test]
fn unit_for_vec_loop_binding_type_is_checked() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
import std.vec;

fn bad(v: Vec[Int]) -> Int {
    for item in v {
        let item_bool: Bool = item;
    };
    0
}
"#,
    )
    .expect("write source");
    let front = run_frontend(&path).expect("frontend");
    assert!(
        front.diagnostics.iter().any(|d| d.code == "E1204"),
        "diags={:#?}",
        front.diagnostics
    );
}

#[test]
fn unit_extern_call_requires_explicit_unsafe_boundary() {
    let src = r#"
extern "C" fn c_abs(x: Int) -> Int effects { };

fn wrap(x: Int) -> Int {
    c_abs(x)
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    let Some(diag) = out.diagnostics.iter().find(|d| d.code == "E2122") else {
        panic!("expected E2122, got {:#?}", out.diagnostics);
    };
    assert!(
        diag.help.iter().any(|h| h.contains("unsafe { ... }")),
        "expected unsafe fix hint in E2122 help, got {diag:#?}"
    );
}

#[test]
fn unit_extern_call_inside_unsafe_block_is_allowed() {
    let src = r#"
extern "C" fn c_abs(x: Int) -> Int effects { };

fn wrap(x: Int) -> Int {
    unsafe { c_abs(x) }
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics.iter().any(|d| d.code == "E2122"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_extern_abi_mismatch_reports_e2120() {
    let src = r#"
extern "Rust" fn c_abs(x: Int) -> Int effects { };
fn wrap(x: Int) -> Int {
    unsafe { c_abs(x) }
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    let Some(diag) = out.diagnostics.iter().find(|d| d.code == "E2120") else {
        panic!("expected E2120, got {:#?}", out.diagnostics);
    };
    assert!(
        diag.help.iter().any(|h| h.contains("extern \"C\"")),
        "expected fix hint in E2120 help, got {diag:#?}"
    );
}

fn extern_effect_frontend_codes(source: &str) -> Vec<String> {
    let dir = tempdir().expect("tempdir");
    let source_path = dir.path().join("main.aic");
    fs::write(&source_path, source).expect("write source");
    let out = run_frontend(&source_path).expect("frontend");
    out.diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.code.clone())
        .collect()
}

#[test]
fn unit_extern_without_effects_clause_reports_e2010() {
    let codes = extern_effect_frontend_codes(
        r#"
extern "C" fn puts(s: String) -> Int32;

fn main() -> Int {
    0
}
"#,
    );
    assert_eq!(codes, vec!["E2010".to_string()], "codes={codes:?}");
}

#[test]
fn unit_pure_function_calling_effectful_extern_reports_e2001() {
    let codes = extern_effect_frontend_codes(
        r#"
extern "C" fn puts(s: String) -> Int32 effects { io };

fn greet() -> Int32 {
    unsafe { puts("hello") }
}

fn main() -> Int {
    0
}
"#,
    );
    assert!(codes.contains(&"E2001".to_string()), "codes={codes:?}");
}

#[test]
fn unit_effectful_extern_requires_matching_capability() {
    let codes = extern_effect_frontend_codes(
        r#"
extern "C" fn puts(s: String) -> Int32 effects { io };

fn greet() -> Int32 effects { io } {
    unsafe { puts("hello") }
}

fn main() -> Int {
    0
}
"#,
    );
    assert!(codes.contains(&"E2009".to_string()), "codes={codes:?}");
    assert!(!codes.contains(&"E2001".to_string()), "codes={codes:?}");
}

#[test]
fn unit_extern_effects_propagate_to_transitive_callers() {
    let codes = extern_effect_frontend_codes(
        r#"
extern "C" fn puts(s: String) -> Int32 effects { io };

fn greet() -> Int32 effects { io } capabilities { io } {
    unsafe { puts("hello") }
}

fn main() -> Int {
    let written = greet();
    if written >= 0i32 { 0 } else { 1 }
}
"#,
    );
    assert!(codes.contains(&"E2001".to_string()), "codes={codes:?}");
}

#[test]
fn unit_extern_effects_accepted_when_callers_declare_them() {
    let codes = extern_effect_frontend_codes(
        r#"
extern "C" fn puts(s: String) -> Int32 effects { io };
extern "C" fn abs(x: Int32) -> Int32 effects { };

fn greet() -> Int32 effects { io } capabilities { io } {
    unsafe { puts("hello") }
}

fn magnitude(x: Int32) -> Int32 {
    unsafe { abs(x) }
}

fn main() -> Int effects { io } capabilities { io } {
    let written = greet();
    let size = magnitude(-3i32);
    if written >= 0i32 && size == 3i32 { 0 } else { 1 }
}
"#,
    );
    assert!(codes.is_empty(), "codes={codes:?}");
}

#[test]
fn unit_extern_unknown_effect_reports_e2003() {
    let codes = extern_effect_frontend_codes(
        r#"
extern "C" fn puts(s: String) -> Int32 effects { console };

fn main() -> Int {
    0
}
"#,
    );
    assert!(codes.contains(&"E2003".to_string()), "codes={codes:?}");
}

#[test]
fn unit_effectful_extern_call_in_contract_reports_e2002() {
    let codes = extern_effect_frontend_codes(
        r#"
extern "C" fn rand() -> Int32 effects { rand };

fn pick(x: Int32) -> Int32 effects { rand } capabilities { rand } requires rand() >= 0i32 {
    x
}

fn main() -> Int {
    0
}
"#,
    );
    assert!(codes.contains(&"E2002".to_string()), "codes={codes:?}");
}

#[test]
fn unit_formatter_prints_extern_effects_clause() {
    let src = r#"extern "C" fn puts(s: String) -> Int32 effects { io };
extern "C" fn abs(x: Int32) -> Int32 effects { };
fn main() -> Int {
    0
}
"#;
    let (program, diags) = parse(src, "fmt.aic");
    assert!(diags.is_empty(), "diags={diags:#?}");
    let ir = build(&program.expect("program"));
    let formatted = format_program(&ir);
    assert!(
        formatted.contains("extern \"C\" fn puts(s: String) -> Int32 effects { io };"),
        "formatted={formatted}"
    );
    assert!(
        formatted.contains("extern \"C\" fn abs(x: Int32) -> Int32 effects { };"),
        "formatted={formatted}"
    );
    let (reparsed, rediags) = parse(&formatted, "fmt.aic");
    assert!(rediags.is_empty(), "rediags={rediags:#?}");
    assert!(reparsed.is_some());
}

#[test]
fn unit_extern_signature_accepts_string_view_parameter() {
    let src = r#"
extern "C" fn c_strlen_view(s: String) -> Int effects { };

fn wrap(s: String) -> Int {
    unsafe { c_strlen_view(s) }
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_extern_signature_accepts_string_view_return_type() {
    let src = r#"
extern "C" fn c_get_name() -> String effects { };

fn wrap() -> String {
    unsafe { c_get_name() }
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_extern_signature_rejects_non_c_abi_types() {
    let src = r#"
extern "C" fn c_take_bytes(s: Bytes) -> Int effects { };
fn wrap(s: Bytes) -> Int {
    unsafe { c_take_bytes(s) }
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2123"));
}

#[test]
fn unit_extern_string_view_signatures_scalarize_raw_llvm_decls() {
    let src = r#"
extern "C" fn c_strlen_view(s: String) -> Int effects { };

fn main() -> Int { 0 }
"#;
    let (program, diags) = parse(src, "extern_string_view.aic");
    assert!(diags.is_empty(), "parse diagnostics={diags:#?}");
    let ir = build(&program.expect("program"));
    let output = emit_llvm(&ir, "extern_string_view.aic").expect("llvm");
    assert!(output
        .llvm_ir
        .contains("declare i64 @c_strlen_view(i8*, i64, i64)"));
    assert!(output
        .llvm_ir
        .contains("define i64 @aic_c_strlen_view({ i8*, i64, i64 } %arg0)"));
}

#[test]
fn unit_unsafe_fn_call_requires_explicit_unsafe_boundary() {
    let src = r#"
unsafe fn unchecked_add_one(x: Int) -> Int {
    x + 1
}

fn wrap(x: Int) -> Int {
    unchecked_add_one(x)
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2122"));
}

#[test]
fn unit_unsafe_fn_call_inside_unsafe_block_is_allowed() {
    let src = r#"
unsafe fn unchecked_add_one(x: Int) -> Int {
    x + 1
}

fn wrap(x: Int) -> Int {
    unsafe { unchecked_add_one(x) }
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics.iter().any(|d| d.code == "E2122"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_result_propagation_accepts_matching_result_types() {
    let src = r#"
fn parse_num(x: Int) -> Result[Int, Int] {
    Ok(x)
}

fn bump(x: Int) -> Result[Int, Int] {
    let v = parse_num(x)?;
    if true { Ok(v + 1) } else { Err(0) }
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E1260" || d.code == "E1261" || d.code == "E1262"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_result_propagation_rejects_non_result_operand() {
    let src = r#"
fn bad() -> Result[Int, Int] {
    let x = 1?;
    Ok(x)
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1260"));
}

#[test]
fn unit_result_propagation_requires_result_return_type() {
    let src = r#"
fn parse_num(x: Int) -> Result[Int, Int] {
    Ok(x)
}

fn bad(x: Int) -> Int {
    parse_num(x)?
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1261"));
}

#[test]
fn unit_result_propagation_reports_error_type_mismatch() {
    let src = r#"
fn parse_num(x: Int) -> Result[Int, Bool] {
    if x > 0 { Ok(x) } else { Err(false) }
}

fn bad(x: Int) -> Result[Int, Int] {
    let v = parse_num(x)?;
    Ok(v)
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1262"));
}

#[test]
fn unit_mutable_assignment_succeeds_for_mut_binding() {
    let src = r#"
fn main() -> Int {
    let mut x = 1;
    x = x + 1;
    x
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E1266" || d.code == "E1269"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_assignment_to_immutable_binding_reports_e1266() {
    let src = r#"
fn main() -> Int {
    let x = 1;
    x = 2;
    x
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1266"));
}

#[test]
fn unit_paths_of_an_expression_become_a_dyn_value() {
    let findings = |body: &str| {
        let src = format!(
            "trait Show {{ fn show(self: Self) -> Int; }}\n\
             struct A {{ }}\nstruct B {{ }}\nstruct N {{ }}\n\
             impl Show[A] {{ fn show(self: A) -> Int {{ 1 }} }}\n\
             impl Show[B] {{ fn show(self: B) -> Int {{ 2 }} }}\n\
             fn f(c: Bool, d: dyn Show) -> Int {{ {body} 0 }}\n\
             fn main() -> Int {{ 0 }}\n"
        );
        let ir = lower(&src);
        let (res, _) = resolve(&ir, "unit.aic");
        let out = check(&ir, &res, "unit.aic");
        let errors = out.diagnostics.iter().filter(|d| d.is_error());
        errors
            .map(|d| (d.code.clone(), d.help.join(" ")))
            .collect::<Vec<_>>()
    };
    for body in [
        "let s: dyn Show = if c { A { } } else { B { } };",
        "let s: dyn Show = match c { true => A { }, false => B { } };",
        "let s: dyn Show = loop { if c { break A { }; }; break B { }; };",
        "let s: dyn Show = if c { A { } } else if d.show() > 1 { return 1; } else { d };",
        "let s = if c { B { } } else { d }; s.show();",
    ] {
        assert_eq!(findings(body), [], "{body}");
    }
    for (body, code, has_help) in [
        (
            "let s: dyn Show = if c { A { } } else { N { } };",
            "E1220",
            true,
        ),
        (
            "let s: dyn Show = match c { true => A { }, false => N { } };",
            "E1221",
            true,
        ),
        (
            "let s: dyn Show = loop { if c { break A { }; }; break N { }; };",
            "E1274",
            true,
        ),
        ("let s = if c { A { } } else { B { } };", "E1220", false),
        ("let s: dyn Show = if c { A { } };", "E1220", false),
    ] {
        let found = findings(body);
        let [(found_code, help)] = found.as_slice() else {
            panic!("{body}: {found:#?}");
        };
        assert_eq!(found_code, code, "{body}");
        assert_eq!(
            help.contains("'N' has no `impl Show[N]`"),
            has_help,
            "{body}: {help}"
        );
    }
}

#[test]
fn unit_contracts_that_change_a_value_report_e2002() {
    let codes = |method: &str, item: &str| {
        let src = format!(
            "struct C {{ n: Int }}\n\
             impl C {{\n\
                 fn grow(&mut self) -> Int {{ self.n += 7; self.n }}\n\
                 fn get(self) -> Int {{ self.n }}\n\
                 {method}\n\
             }}\n\
             fn grow(c: RefMut[C]) -> Int {{ c.n += 7; c.n }}\n\
             fn look(c: Ref[C]) -> Int {{ c.n }}\n\
             {item}\n\
             fn main() -> Int {{ 0 }}\n"
        );
        let ir = lower(&src);
        let (res, _) = resolve(&ir, "unit.aic");
        let out = check(&ir, &res, "unit.aic");
        let errors = out.diagnostics.iter().filter(|d| d.is_error());
        errors.map(|d| d.code.clone()).collect::<Vec<_>>()
    };
    let refused = [
        "fn f(c: RefMut[C]) -> Int requires grow(c) > 0 { 0 }",
        "fn f(c: RefMut[C]) -> Int ensures grow(c) > result { 0 }",
        "fn f(c: RefMut[C]) -> Int requires c.grow() > 0 { 0 }",
        "fn f(c: RefMut[C]) -> Int requires (|d: RefMut[C]| -> Int { grow(d) })(c) > 0 { 0 }",
        "fn f(c: RefMut[C]) -> Int requires (if true { c.n = 1; true } else { false }) { 0 }",
        "fn f(c: C) -> Int requires c.grow() > 0 { 0 }",
        "fn f(c: C) -> Int requires grow(&mut c) > 0 { 0 }",
        "fn f() -> C ensures result.grow() > 0 { C { n: 1 } }",
        "struct I { c: C } invariant c.grow() > 0",
        "struct J { n: Int } invariant (if true { n = 1; true } else { false })",
    ];
    for item in refused {
        assert_eq!(codes("", item), ["E2002"], "{item}");
    }
    for clause in ["requires self.grow() > 0", "ensures grow(&mut self) > 0"] {
        let method = format!("fn f(&mut self) -> Int {clause} {{ self.n }}");
        assert_eq!(codes(&method, ""), ["E2002"], "{clause}");
    }
    let allowed = [
        "fn f(c: RefMut[C]) -> Int requires c.n > 0 && (*c).n > 0 && c.get() > 0 { grow(c) }",
        "fn f(c: RefMut[C]) -> Int requires look(&*c) > 0 ensures c.n == result { grow(c) }",
        "fn f(n: RefMut[Int]) -> Int requires *n > 0 { *n = 0; *n }",
        "fn f(c: C) -> Int requires (if true { let mut c = c; c.grow() > 0 } else { false }) { 0 }",
        "fn f() -> C ensures look(&result) > 0 { C { n: 1 } }",
        "struct I { c: C } invariant c.get() > 0",
    ];
    for item in allowed {
        assert_eq!(codes("", item), [""; 0], "{item}");
    }
}

#[test]
fn unit_names_without_let_mut_report_e1266() {
    let codes = |body: &str| {
        let src = format!(
            "struct P {{ x: Int }}\nimpl P {{ fn bump(&mut self) -> () {{ self.x = 9; }} }}\n\
             fn main() -> Int {{\n    let p = Some(P {{ x: 1 }});\n    {body}\n    0\n}}\n"
        );
        let ir = lower(&src);
        let (res, _) = resolve(&ir, "unit.aic");
        let out = check(&ir, &res, "unit.aic");
        let found = out.diagnostics.iter().filter(|d| d.is_error());
        found
            .map(|d| (d.code.clone(), d.message.clone(), d.help.join(" ")))
            .collect::<Vec<_>>()
    };
    let refused = [
        ("match p { Some(q) => { q.x = 2; }, None => () };", "'q.x'"),
        ("match 1 { n if { n = 2; true } => (), _ => () };", "'n'"),
        ("match 1 { n @ 1 => { n = 2; }, _ => () };", "'n'"),
        ("if let Some(P { x }) = p { x = 2; };", "'x'"),
        ("while let Some(q) = p { q.bump(); break; };", "'q'"),
        ("for i in 0..3 { i = 2; };", "'i'"),
        ("let (a, (_, b)) = (1, (2, 3)); b = a;", "'b'"),
        ("let P { x } = P { x: 1 }; x = 2;", "'x'"),
        ("let f = |n: Int| -> () { n = 2; }; f(1);", "'n'"),
        (
            "let mut q = 1; q = 2; match p { Some(q) => { q.x = 2; }, None => () };",
            "'q.x'",
        ),
    ];
    for (body, place) in refused {
        let found = codes(body);
        let [(code, message, help)] = found.as_slice() else {
            panic!("{body}: {found:#?}");
        };
        assert_eq!(code, "E1266", "{body}");
        assert!(message.contains(place), "{body}: {message}");
        let name = place.trim_matches('\'').split('.').next().unwrap();
        assert!(
            help.contains(&format!("`let mut {name} = {name};`")),
            "{body}: {help}"
        );
    }
    let found = codes("match p { Some(q) => { let r = &mut q; r.x = 2; }, None => () };");
    assert!(found.iter().any(|(code, ..)| code == "E1267"), "{found:#?}");
    let allowed = [
        "match p { Some(q) => { let mut q = q; q.x = 2; q.bump(); }, None => () };",
        "let q = 1; for i in 0..3 { let mut q = i; q = q + 1; }; let _q = q;",
        "let mut Some((a, b)) = Some((1, 2)) else { return 1; }; a = b; b = a;",
        "let f = |r: RefMut[P]| -> () { r.x = 2; r.bump(); }; let mut q = P { x: 1 }; f(&mut q);",
        "let mut n = 1; match p { Some(q) => { n = q.x; }, None => () }; n = n + 1;",
    ];
    for body in allowed {
        assert_eq!(codes(body), [], "{body}");
    }
}

#[test]
fn unit_assignment_type_mismatch_reports_e1269() {
    let src = r#"
fn main() -> Int {
    let mut x = 1;
    x = true;
    x
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1269"));
}

#[test]
fn unit_conflicting_mutable_borrow_reports_e1263() {
    let src = r#"
fn main() -> Int {
    let mut x = 1;
    let a = &mut x;
    let b = &mut x;
    *a
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1263"));
}

#[test]
fn unit_shared_borrow_while_mutable_borrow_active_reports_e1264() {
    let src = r#"
fn main() -> Int {
    let mut x = 1;
    let m = &mut x;
    let s = &x;
    *m
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1264"));
}

#[test]
fn unit_assignment_while_borrowed_reports_e1265() {
    let src = r#"
fn main() -> Int {
    let mut x = 1;
    let r = &x;
    x = 2;
    *r
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1265"));
}

#[test]
fn unit_mutable_borrow_of_immutable_binding_reports_e1267() {
    let src = r#"
fn main() -> Int {
    let x = 1;
    let r = &mut x;
    x
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1267"));
}

#[test]
fn unit_borrow_target_must_be_local_variable_e1268() {
    let src = r#"
fn main() -> Int {
    let r = &(1 + 2);
    0
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1268"));
}

#[test]
fn unit_borrow_scope_does_not_leak_from_branch() {
    let src = r#"
fn main() -> Int {
    let mut x = 1;
    if true {
        let r = &x;
        0
    } else {
        0
    };
    x = 2;
    x
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics.iter().any(|d| d.code == "E1265"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_use_after_move_reports_e1277() {
    // Only the `FileHandle` of the std module is a handle.
    let src = r#"
module std.fs;
struct FileHandle { handle: Int }
struct Opened { file: FileHandle, value: Int }

fn main() -> Int {
    let b = Opened { file: FileHandle { handle: 0 }, value: 1 };
    let moved = b;
    b.value
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1277"));
}

#[test]
fn unit_use_after_move_across_if_join_reports_e1277() {
    // Only the `FileHandle` of the std module is a handle.
    let src = r#"
module std.fs;
struct FileHandle { handle: Int }
struct Opened { file: FileHandle, value: Int }

fn main() -> Int {
    let b = Opened { file: FileHandle { handle: 0 }, value: 1 };
    if true {
        let moved = b;
        moved.value
    } else {
        0
    };
    b.value
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1277"));
}

#[test]
fn unit_use_after_move_across_match_join_reports_e1277() {
    // Only the `FileHandle` of the std module is a handle.
    let src = r#"
module std.fs;
struct FileHandle { handle: Int }
struct Opened { file: FileHandle, value: Int }

fn main() -> Int {
    let b = Opened { file: FileHandle { handle: 0 }, value: 1 };
    match true {
        true => if true {
            let moved = b;
            moved.value
        } else {
            0
        },
        false => 0,
    };
    b.value
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1277"));
}

#[test]
fn unit_move_while_borrowed_reports_e1278() {
    // Only the `FileHandle` of the std module is a handle.
    let src = r#"
module std.fs;
struct FileHandle { handle: Int }
struct Opened { file: FileHandle, value: Int }

fn main() -> Int {
    let b = Opened { file: FileHandle { handle: 0 }, value: 1 };
    let keep = &b;
    let moved = b;
    keep.value
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1278"));
}

#[test]
fn unit_call_that_only_uses_a_handle_does_not_move_it() {
    // Only the `FileHandle` of the std module is a handle.
    let src = r#"
module std.fs;
struct FileHandle { handle: Int }
struct Opened { file: FileHandle, value: Int }

fn read_value(x: Opened) -> Int {
    x.value
}

fn main() -> Int {
    let b = Opened { file: FileHandle { handle: 0 }, value: 1 };
    let moved = read_value(b);
    b.value
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics.iter().any(|d| d.code == "E1277"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_call_that_only_uses_a_borrowed_handle_is_allowed() {
    // Only the `FileHandle` of the std module is a handle.
    let src = r#"
module std.fs;
struct FileHandle { handle: Int }
struct Opened { file: FileHandle, value: Int }

fn read_value(x: Opened) -> Int {
    x.value
}

fn main() -> Int {
    let b = Opened { file: FileHandle { handle: 0 }, value: 1 };
    let keep = &b;
    read_value(b)
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics.iter().any(|d| d.code == "E1278"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_reinitialize_after_by_value_call_is_allowed() {
    // Only the `FileHandle` of the std module is a handle.
    let src = r#"
module std.fs;
struct FileHandle { handle: Int }
struct Opened { file: FileHandle, value: Int }

fn read_value(x: Opened) -> Int {
    x.value
}

fn main() -> Int {
    let mut b = Opened { file: FileHandle { handle: 0 }, value: 1 };
    let first = read_value(b);
    b = Opened { file: FileHandle { handle: 0 }, value: first + 1 };
    b.value
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics.iter().any(|d| matches!(
            d.code.as_str(),
            "E1263" | "E1264" | "E1265" | "E1277" | "E1278"
        )),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_resource_protocol_handle_calls_do_not_count_as_moves() {
    let src = r#"
module std.tls;
struct TlsStream { handle: Int }
enum TlsError { Io }

fn tls_async_send_submit(stream: TlsStream, timeout_ms: Int) -> Result[Int, TlsError] effects { net } {
    Ok(stream.handle + timeout_ms)
}

fn tls_async_recv_submit(stream: TlsStream, timeout_ms: Int) -> Result[Int, TlsError] effects { net } {
    Ok(stream.handle + timeout_ms)
}

fn main() -> Int {
    let stream = TlsStream { handle: 1 };
    let _sent = tls_async_send_submit(stream, 10);
    let _recv = tls_async_recv_submit(stream, 20);
    stream.handle
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics.iter().any(|d| d.code == "E1277"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_field_borrow_conflict_reports_e1263() {
    let src = r#"
struct Pair { left: Int, right: Int }

fn main() -> Int {
    let mut pair = Pair { left: 1, right: 2 };
    let left_ref = &pair.left;
    let whole_mut = &mut pair;
    *left_ref
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1263"));
}

#[test]
fn unit_assignment_while_field_borrowed_reports_e1265() {
    let src = r#"
struct Pair { left: Int, right: Int }

fn main() -> Int {
    let mut pair = Pair { left: 1, right: 2 };
    let left_ref = &pair.left;
    pair = Pair { left: 3, right: 4 };
    *left_ref
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1265"));
}

#[test]
fn unit_reinitialize_after_move_is_allowed() {
    // Only the `FileHandle` of the std module is a handle.
    let src = r#"
module std.fs;
struct FileHandle { handle: Int }
struct Opened { file: FileHandle, value: Int }

fn main() -> Int {
    let mut b = Opened { file: FileHandle { handle: 0 }, value: 1 };
    let moved = b;
    let first = moved.value;
    b = Opened { file: FileHandle { handle: 0 }, value: first + 1 };
    b.value
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics.iter().any(|d| matches!(
            d.code.as_str(),
            "E1263" | "E1264" | "E1265" | "E1277" | "E1278"
        )),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_values_without_a_handle_are_never_moved() {
    let src = r#"
struct Plain { value: Int }

fn make() -> Plain {
    Plain { value: 1 }
}

fn main() -> Int {
    let mut h: Plain = make();
    let g = h;
    let keep = &g;
    let k = g;
    if true {
        let inner = h;
        inner.value
    } else {
        0
    };
    h.value = 2;
    h.value + g.value + k.value
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| matches!(d.code.as_str(), "E1277" | "E1278")),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_call_boundary_conflicting_borrows_report_e1263() {
    let src = r#"
fn takes_mut(x: RefMut[Int]) -> Int {
    0
}

fn main() -> Int {
    let mut x = 1;
    let keep = &x;
    takes_mut(&mut x) + *keep
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1263"));
}

#[test]
fn unit_typecheck_non_exhaustive_option_match() {
    let src = r#"
fn f(x: Option[Int]) -> Int {
    match x {
        Some(v) => v,
    }
}
"#;
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1247"));
}

#[test]
fn unit_contract_must_be_bool() {
    let src = "fn f() -> Int ensures 1 { 1 }";
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1201"));
}

/// The codes that the frontend reports for a program of one file.
fn frontend_codes(source: &str) -> Vec<String> {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, source).expect("write source");
    let front = run_frontend(&path).expect("frontend");
    front.diagnostics.into_iter().map(|it| it.code).collect()
}

#[test]
fn unit_effect_decl_unknown() {
    let codes = frontend_codes("fn f() -> () effects { weird } { () }");
    assert_eq!(codes, ["E2003"]);
}

#[test]
fn unit_effect_decl_duplicate() {
    let codes = frontend_codes("fn f() -> () effects { io, io } capabilities { io } { () }");
    assert_eq!(codes, ["E2004"]);
}

#[test]
fn unit_frontend_canonicalizes_effect_signature_order() {
    let dir = tempdir().expect("tempdir");
    let source_path = dir.path().join("main.aic");
    fs::write(
        &source_path,
        r#"
fn main() -> Int effects { time, io, fs } capabilities { time, io, fs } {
    0
}
"#,
    )
    .expect("write source");

    let out = run_frontend(&source_path).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
    let func = out
        .ir
        .items
        .iter()
        .find_map(|item| match item {
            aicore::ir::Item::Function(func) if func.name == "main" => Some(func),
            _ => None,
        })
        .expect("main function");
    assert_eq!(
        func.effects,
        vec!["fs".to_string(), "io".to_string(), "time".to_string()]
    );
}

#[test]
fn unit_frontend_reports_transitive_effect_path() {
    let dir = tempdir().expect("tempdir");
    let source_path = dir.path().join("main.aic");
    fs::write(
        &source_path,
        r#"
import std.io;

fn leaf() -> () effects { io } {
    print_int(1)
}

fn middle() -> () {
    leaf()
}

fn top() -> () {
    middle()
}
"#,
    )
    .expect("write source");

    let out = run_frontend(&source_path).expect("frontend");
    let diag = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E2005")
        .expect("missing E2005");
    assert!(diag.message.contains("top -> middle -> leaf"));
}

#[test]
fn unit_contract_static_false() {
    let src = "fn f() -> Int requires false { 1 }";
    let ir = lower(src);
    let diags = verify_static(&ir, "unit.aic");
    assert!(diags.iter().any(|d| d.code == "E4001"));
}

/// Repeated contract clauses (CORR-T14, #504): every clause is kept.
const REPEATED_CONTRACTS_SRC: &str = r#"fn f(x: Int, y: Int) -> Int requires x > 0 || y > 0 ensures result >= 0 requires x < 10 && y < 10 requires x != y ensures result < 20 {
    x + y
}

struct Counter {
    value: Int,
}

impl Counter {
    fn add(self, n: Int) -> Int requires n > 0 requires n < 10 ensures result > self.value ensures result < 1000 {
        self.value + n
    }
}

fn single(x: Int) -> Int requires x > 0 && x < 5 {
    x
}

fn none(x: Int) -> Int {
    x
}
"#;

fn ast_function<'a>(program: &'a aicore::ast::Program, name: &str) -> &'a aicore::ast::Function {
    program
        .items
        .iter()
        .find_map(|item| match item {
            aicore::ast::Item::Function(func) if func.name == name => Some(func),
            aicore::ast::Item::Impl(impl_def) => {
                impl_def.methods.iter().find(|method| method.name == name)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing function {name}"))
}

fn clause_texts<'a>(source: &'a str, clauses: &[&aicore::ast::Expr]) -> Vec<&'a str> {
    clauses
        .iter()
        .map(|clause| &source[clause.span.start..clause.span.end])
        .collect()
}

#[test]
fn unit_parse_keeps_every_repeated_contract_clause_in_source_order() {
    let (program, diags) = parse(REPEATED_CONTRACTS_SRC, "unit.aic");
    assert!(diags.is_empty(), "parse diagnostics: {diags:#?}");
    let program = program.expect("program");

    let f = ast_function(&program, "f");
    assert_eq!(f.requires_clause_count, 3);
    assert_eq!(f.ensures_clause_count, 2);
    assert_eq!(
        clause_texts(REPEATED_CONTRACTS_SRC, &f.requires_clauses()),
        vec!["x > 0 || y > 0", "x < 10 && y < 10", "x != y"]
    );
    assert_eq!(
        clause_texts(REPEATED_CONTRACTS_SRC, &f.ensures_clauses()),
        vec!["result >= 0", "result < 20"]
    );
    // The folded contract is one `&&` chain, so every consumer that reads
    // `requires` as a whole sees all three clauses.
    match &f.requires.as_ref().expect("requires").kind {
        aicore::ast::ExprKind::Binary {
            op: aicore::ast::BinOp::And,
            lhs,
            rhs,
        } => {
            assert_eq!(
                &REPEATED_CONTRACTS_SRC[rhs.span.start..rhs.span.end],
                "x != y"
            );
            assert!(matches!(
                lhs.kind,
                aicore::ast::ExprKind::Binary {
                    op: aicore::ast::BinOp::And,
                    ..
                }
            ));
        }
        other => panic!("expected folded `&&`, got {other:?}"),
    }

    let add = ast_function(&program, "add");
    assert_eq!(
        clause_texts(REPEATED_CONTRACTS_SRC, &add.requires_clauses()),
        vec!["n > 0", "n < 10"]
    );
    assert_eq!(
        clause_texts(REPEATED_CONTRACTS_SRC, &add.ensures_clauses()),
        vec!["result > self.value", "result < 1000"]
    );

    // One written clause stays whole, even when it is an `&&` itself.
    let single = ast_function(&program, "single");
    assert_eq!(single.requires_clause_count, 1);
    assert_eq!(
        clause_texts(REPEATED_CONTRACTS_SRC, &single.requires_clauses()),
        vec!["x > 0 && x < 5"]
    );
    assert!(single.ensures_clauses().is_empty());
    let none = ast_function(&program, "none");
    assert_eq!(none.requires_clause_count, 0);
    assert!(none.requires_clauses().is_empty());

    // A count larger than the chain (a tool replaced the contract) stops at
    // the chain's end instead of splitting inside a clause.
    let whole = single.requires.as_ref().expect("requires");
    assert_eq!(
        clause_texts(
            REPEATED_CONTRACTS_SRC,
            &aicore::ast::contract_clauses(whole, 7)
        ),
        vec!["x > 0", "x < 5"]
    );
}

#[test]
fn unit_typecheck_checks_every_repeated_contract_clause_is_bool() {
    let src =
        "fn f(x: Int) -> Int requires x + 1 requires x > 0 ensures 5 ensures result > 0 { x }";
    let ir = lower(src);
    let (res, _) = resolve(&ir, "unit.aic");
    let out = check(&ir, &res, "unit.aic");
    let errors = out
        .diagnostics
        .iter()
        .filter(|d| matches!(d.severity, Severity::Error))
        .map(|d| (d.code.as_str(), &src[d.spans[0].start..d.spans[0].end]))
        .collect::<Vec<_>>();
    assert_eq!(errors, vec![("E1200", "x + 1"), ("E1201", "5")]);
}

#[test]
fn unit_contract_static_checks_every_repeated_clause() {
    let src =
        "fn f(x: Int) -> Int requires false requires x > 0 ensures false ensures result > 0 { x }";
    let ir = lower(src);
    let diags = verify_static(&ir, "unit.aic");
    let found = diags
        .iter()
        .map(|d| (d.code.as_str(), &src[d.spans[0].start..d.spans[0].end]))
        .collect::<Vec<_>>();
    assert_eq!(
        found,
        vec![
            ("E4001", "false"),
            ("E4003", "x > 0"),
            ("E4002", "false"),
            ("E4003", "result > 0"),
        ]
    );
}

#[test]
fn unit_formatter_keeps_repeated_contract_clauses() {
    let formatted = format_program(&lower(REPEATED_CONTRACTS_SRC));
    assert!(
        formatted.contains(
            "fn f(x: Int, y: Int) -> Int requires x > 0 || y > 0 requires x < 10 && y < 10 requires x != y ensures result >= 0 ensures result < 20 {"
        ),
        "{formatted}"
    );
    assert!(
        formatted.contains(
            "fn add(self: Counter, n: Int) -> Int requires n > 0 requires n < 10 ensures result > self.value ensures result < 1000 {"
        ),
        "{formatted}"
    );
    assert!(
        formatted.contains("fn single(x: Int) -> Int requires x > 0 && x < 5 {"),
        "{formatted}"
    );
    // Round trip: formatting the formatted text changes nothing.
    assert_eq!(format_program(&lower(&formatted)), formatted);
}

#[test]
fn unit_symbols_quote_repeated_contract_clauses_as_one_expression() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(&path, REPEATED_CONTRACTS_SRC).expect("write source");
    let symbols = aicore::symbol_query::list_symbols(&path).expect("symbols");
    let contracts_of = |name: &str| {
        symbols
            .iter()
            .find(|symbol| symbol.name == name)
            .unwrap_or_else(|| panic!("missing symbol {name}"))
            .contracts
            .clone()
    };
    let f = contracts_of("f");
    assert_eq!(
        f.requires.as_deref(),
        Some("(x > 0 || y > 0) && (x < 10 && y < 10) && (x != y)")
    );
    assert_eq!(f.ensures.as_deref(), Some("(result >= 0) && (result < 20)"));
    assert_eq!(
        contracts_of("single").requires.as_deref(),
        Some("x > 0 && x < 5")
    );
}

#[test]
fn unit_formatter_is_stable() {
    let src = "fn f(x: Int) -> Int { x + 1 }";
    let ir = lower(src);
    let a = format_program(&ir);
    let b = format_program(&ir);
    assert_eq!(a, b);
}

#[test]
fn unit_formatter_preserves_named_call_arguments() {
    let src = r#"
fn connect(host: Int, port: Int, timeout_ms: Int, retry: Bool) -> Int {
    if retry { host + port + timeout_ms } else { 0 }
}

fn main() -> Int {
    connect(timeout_ms: 30, retry: true, host: 10, port: 2)
}
"#;
    let ir = lower(src);
    let formatted = format_program(&ir);
    assert!(
        formatted.contains("connect(timeout_ms: 30, retry: true, host: 10, port: 2)"),
        "formatted={formatted}"
    );
    let _ = lower(&formatted);
}

#[test]
fn unit_formatter_preserves_typed_integer_suffixes_and_ir_metadata() {
    let src = r#"
fn main() -> Int {
    let x: UInt8 = 255u8;
    match x {
        255u8 => 1,
        _ => 0,
    }
}
"#;
    let ir = lower(src);
    let main_fn = ir
        .items
        .iter()
        .find_map(|item| match item {
            aicore::ir::Item::Function(func) if func.name == "main" => Some(func),
            _ => None,
        })
        .expect("main function");
    let aicore::ir::Stmt::Let { expr, .. } = &main_fn.body.stmts[0] else {
        panic!("expected let statement");
    };
    let expr_meta = expr
        .int_literal_metadata()
        .expect("typed int metadata missing on expression");
    assert_eq!(expr_meta.suffix_text, "u8");

    let match_expr = main_fn.body.tail.as_ref().expect("tail match");
    let aicore::ir::ExprKind::Match { arms, .. } = &match_expr.kind else {
        panic!("expected match expression");
    };
    let pattern_meta = arms[0]
        .pattern
        .int_literal_metadata()
        .expect("typed int metadata missing on pattern");
    assert_eq!(pattern_meta.suffix_text, "u8");

    let formatted = format_program(&ir);
    assert!(
        formatted.contains("255u8"),
        "formatter must preserve typed integer suffixes\nformatted={formatted}"
    );
    let reparsed_ir = lower(&formatted);
    let reformatted = format_program(&reparsed_ir);
    assert_eq!(formatted, reformatted);
}

#[test]
fn unit_formatter_preserves_u128_suffix_metadata_and_text() {
    let src = r#"
fn main() -> Int {
    let x: UInt128 = 340282366920938463463374607431768211455u128;
    x == 0u128
}
"#;
    let ir = lower(src);
    let main_fn = ir
        .items
        .iter()
        .find_map(|item| match item {
            aicore::ir::Item::Function(func) if func.name == "main" => Some(func),
            _ => None,
        })
        .expect("main function");
    let aicore::ir::Stmt::Let { expr, .. } = &main_fn.body.stmts[0] else {
        panic!("expected let statement");
    };
    let expr_meta = expr
        .int_literal_metadata()
        .expect("typed int metadata missing on expression");
    assert_eq!(expr_meta.suffix_text, "u128");
    assert_eq!(
        expr_meta.raw_literal_text,
        "340282366920938463463374607431768211455"
    );
    assert_eq!(expr_meta.kind.width, aicore::ir::IntLiteralWidth::W128);

    let formatted = format_program(&ir);
    assert!(
        formatted.contains("340282366920938463463374607431768211455u128"),
        "formatted={formatted}"
    );
    assert!(
        formatted.contains("0u128"),
        "formatter must preserve u128 suffixes\nformatted={formatted}"
    );
}

#[test]
fn unit_typecheck_accepts_isize_usize_and_uint_alias_lossless_assignments() {
    let src = r#"
fn passthrough_uint(x: UInt) -> USize { x }

fn sample(signed: ISize, narrow: UInt32) -> Int {
    let _signed_copy: ISize = signed;
    let wide_unsigned: USize = narrow;
    let alias_unsigned: UInt = wide_unsigned;
    let _again: USize = passthrough_uint(alias_unsigned);
    0
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
}

#[test]
fn unit_typecheck_rejects_usize_int_sign_changes_and_operator_kind_mismatch() {
    let src = r#"
fn sample(a: USize, b: Int) -> Int {
    let _bad_to_int: Int = a;
    let _bad_to_usize: USize = b;
    let _bad_op = a + b;
    0
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        out.diagnostics.iter().any(|d| d.code == "E1204"),
        "diags={:#?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics.iter().any(|d| d.code == "E1230"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_codegen_lowers_isize_usize_and_uint_alias_to_i64_abi() {
    let src = r#"
fn keep_isize(x: ISize) -> ISize { x }
fn keep_usize(x: USize) -> USize { x }
fn keep_uint(x: UInt) -> UInt { x }

fn main() -> Int {
    let signed: ISize = -5;
    let unsigned: USize = 9u64;
    let alias_unsigned: UInt = unsigned;
    let _a = keep_isize(signed);
    let _b = keep_usize(unsigned);
    let _c = keep_uint(alias_unsigned);
    0
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(resolve_diags.is_empty(), "resolve={resolve_diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        out.diagnostics.is_empty(),
        "typecheck diags={:#?}",
        out.diagnostics
    );
    let llvm = emit_llvm(&ir, "unit.aic").expect("emit llvm");
    assert!(llvm.llvm_ir.contains("define i64 @aic_keep_isize(i64"));
    assert!(llvm.llvm_ir.contains("define i64 @aic_keep_usize(i64"));
    assert!(llvm.llvm_ir.contains("define i64 @aic_keep_uint(i64"));
}

#[test]
fn unit_ir_interns_single_int_type() {
    let src = "fn f(x: Int) -> Int { x } fn g(y: Int) -> Int { y }";
    let ir = lower(src);
    let count = ir.types.iter().filter(|t| t.repr == "Int").count();
    assert_eq!(count, 1);
}

#[test]
fn unit_syntax_showcase_parses_cleanly() {
    let path = Path::new("examples/e1/syntax_showcase.aic");
    let source = fs::read_to_string(path).expect("read syntax showcase");
    let (program, diags) = parse(&source, &path.to_string_lossy());
    assert!(diags.is_empty(), "diags={diags:#?}");
    assert!(program.is_some());
}

#[test]
fn unit_numeric_examples_parse_cleanly() {
    for path in [
        Path::new("examples/types/bigint_factorial.aic"),
        Path::new("examples/types/decimal_invoice_total.aic"),
    ] {
        let source = fs::read_to_string(path).expect("read numeric example");
        let (program, diags) = parse(&source, &path.to_string_lossy());
        assert!(diags.is_empty(), "path={} diags={diags:#?}", path.display());
        assert!(program.is_some(), "path={} should parse", path.display());
    }
}

#[test]
fn unit_undocumented_function_form_fails_with_stable_code() {
    // Return type arrow is mandatory in frozen grammar v1.
    let src = "fn missing_arrow() { 0 }";
    let (_program, diags) = parse(src, "unit.aic");
    assert!(diags.iter().any(|d| d.code == "E1006"), "diags={diags:#?}");
}

#[test]
fn unit_ir_ids_are_stable_after_format_roundtrip() {
    let src = r#"
fn pick(x: Int, y: Int) -> Int {
    let z = if x > y { x } else { y };
    z
}
"#;
    let ir1 = lower(src);
    let canonical = format_program(&ir1);
    let ir2 = lower(&canonical);

    assert_eq!(symbol_ids(&ir1), symbol_ids(&ir2));
    assert_eq!(type_ids(&ir1), type_ids(&ir2));
}

#[test]
fn unit_symbol_ids_are_dense_from_one() {
    let src = r#"
fn alpha(a: Int) -> Int { let x = a; x }
fn beta(b: Int) -> Int { let y = b; y }
"#;
    let ir = lower(src);
    let ids = symbol_ids(&ir);
    let expected: Vec<u32> = (1..=ids.len() as u32).collect();
    assert_eq!(ids, expected);
}

#[test]
fn unit_formatter_idempotent_for_syntax_showcase() {
    let path = Path::new("examples/e1/syntax_showcase.aic");
    let source = fs::read_to_string(path).expect("read showcase");
    let ir = lower(&source);
    let once = format_program(&ir);
    let ir2 = lower(&once);
    let twice = format_program(&ir2);
    assert_eq!(once, twice);
}

#[test]
fn unit_init_project_emits_canonical_source() {
    let dir = tempdir().expect("tempdir");
    init_project(dir.path()).expect("init project");
    assert!(
        !dir.path().join("std").exists(),
        "init should no longer copy std into each project"
    );
    let main = dir.path().join("src/main.aic");
    let source = fs::read_to_string(&main).expect("read main");
    let ir = lower(&source);
    let formatted = format_program(&ir);
    assert_eq!(source, formatted, "init project source must be canonical");
}

#[test]
fn unit_std_io_public_apis_delegate_to_runtime_intrinsics() {
    let io_source = fs::read_to_string("std/io.aic").expect("read std/io.aic");

    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "print_int",
        "aic_io_print_int_intrinsic",
        1,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "print_str",
        "aic_io_print_str_intrinsic",
        1,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "print_float",
        "aic_io_print_float_intrinsic",
        1,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "read_line",
        "aic_io_read_line_intrinsic",
        0,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "read_int",
        "aic_io_read_int_intrinsic",
        0,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "read_char",
        "aic_io_read_char_intrinsic",
        0,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "prompt",
        "aic_io_prompt_intrinsic",
        1,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "eprint_str",
        "aic_io_eprint_str_intrinsic",
        1,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "eprint_int",
        "aic_io_eprint_int_intrinsic",
        1,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "println_str",
        "aic_io_println_str_intrinsic",
        1,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "println_int",
        "aic_io_println_int_intrinsic",
        1,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "print_bool",
        "aic_io_print_bool_intrinsic",
        1,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "println_bool",
        "aic_io_println_bool_intrinsic",
        1,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "flush_stdout",
        "aic_io_flush_stdout_intrinsic",
        0,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "flush_stderr",
        "aic_io_flush_stderr_intrinsic",
        0,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "panic",
        "aic_io_panic_intrinsic",
        1,
    );
    assert_delegate_call(
        &io_source,
        "std/io.aic",
        "install_mock_reader",
        "aic_io_mock_reader_install_intrinsic",
        1,
    );
    assert!(
        io_source.contains("aic_io_mock_writer_take_stdout_intrinsic"),
        "std/io.aic must expose stdout mock capture intrinsic"
    );
    assert!(
        io_source.contains("aic_io_mock_writer_take_stderr_intrinsic"),
        "std/io.aic must expose stderr mock capture intrinsic"
    );
}

#[test]
fn unit_std_fs_public_apis_delegate_to_runtime_intrinsics() {
    let fs_source = fs::read_to_string("std/fs.aic").expect("read std/fs.aic");

    assert_delegate_call(
        &fs_source,
        "std/fs.aic",
        "exists",
        "aic_fs_exists_intrinsic",
        1,
    );
    assert_delegate_call(
        &fs_source,
        "std/fs.aic",
        "read_text",
        "aic_fs_read_text_intrinsic",
        1,
    );
    assert_delegate_call(
        &fs_source,
        "std/fs.aic",
        "write_text",
        "aic_fs_write_text_intrinsic",
        2,
    );
    assert_delegate_call(
        &fs_source,
        "std/fs.aic",
        "append_text",
        "aic_fs_append_text_intrinsic",
        2,
    );
    assert_delegate_call(&fs_source, "std/fs.aic", "copy", "aic_fs_copy_intrinsic", 2);
    assert_delegate_call(&fs_source, "std/fs.aic", "move", "aic_fs_move_intrinsic", 2);
    assert_delegate_call(
        &fs_source,
        "std/fs.aic",
        "delete",
        "aic_fs_delete_intrinsic",
        1,
    );
    assert_delegate_call(
        &fs_source,
        "std/fs.aic",
        "metadata",
        "aic_fs_metadata_intrinsic",
        1,
    );
    assert_delegate_call(
        &fs_source,
        "std/fs.aic",
        "walk_dir",
        "aic_fs_walk_dir_intrinsic",
        1,
    );
    assert_delegate_call(
        &fs_source,
        "std/fs.aic",
        "temp_file",
        "aic_fs_temp_file_intrinsic",
        1,
    );
    assert_delegate_call(
        &fs_source,
        "std/fs.aic",
        "temp_dir",
        "aic_fs_temp_dir_intrinsic",
        1,
    );
}

#[test]
fn unit_std_fs_task_async_helpers_are_declared() {
    let fs_source = fs::read_to_string("std/fs.aic").expect("read std/fs.aic");

    assert!(fs_source.contains("Timeout,"));
    assert!(fs_source.contains("Cancelled,"));
    assert!(fs_source.contains("struct AsyncFsBoolOp {"));
    assert!(fs_source.contains("struct AsyncFsTextOp {"));
    assert!(fs_source.contains("struct AsyncFsBytesOp {"));
    assert!(fs_source.contains("struct FsAsyncRuntimePressure {"));
    assert!(fs_source.contains("struct FsAsyncBoolSelection {"));
    assert!(fs_source.contains("struct FsAsyncTextSelection {"));
    assert!(fs_source.contains("struct FsAsyncBytesSelection {"));

    for surface in [
        "fn spawn_read_text(\n    path: String,\n) -> Result[Task[Result[String, FsError]], ConcurrencyError] effects { fs, concurrency }",
        "fn spawn_write_text(\n    path: String,\n    content: String,\n) -> Result[Task[Result[Bool, FsError]], ConcurrencyError] effects { fs, concurrency }",
        "fn spawn_append_text(\n    path: String,\n    content: String,\n) -> Result[Task[Result[Bool, FsError]], ConcurrencyError] effects { fs, concurrency }",
        "fn spawn_read_bytes(\n    path: String,\n) -> Result[Task[Result[Bytes, FsError]], ConcurrencyError] effects { fs, concurrency }",
        "fn spawn_write_bytes(\n    path: String,\n    content: Bytes,\n) -> Result[Task[Result[Bool, FsError]], ConcurrencyError] effects { fs, concurrency }",
        "fn spawn_append_bytes(\n    path: String,\n    content: Bytes,\n) -> Result[Task[Result[Bool, FsError]], ConcurrencyError] effects { fs, concurrency }",
        "fn async_read_text_submit(\n    path: String,\n) -> Result[AsyncFsTextOp, FsError] effects { fs, concurrency }",
        "fn async_write_text_submit(\n    path: String,\n    content: String,\n) -> Result[AsyncFsBoolOp, FsError] effects { fs, concurrency }",
        "fn async_append_text_submit(\n    path: String,\n    content: String,\n) -> Result[AsyncFsBoolOp, FsError] effects { fs, concurrency }",
        "fn async_read_bytes_submit(\n    path: String,\n) -> Result[AsyncFsBytesOp, FsError] effects { fs, concurrency }",
        "fn async_write_bytes_submit(\n    path: String,\n    content: Bytes,\n) -> Result[AsyncFsBoolOp, FsError] effects { fs, concurrency }",
        "fn async_append_bytes_submit(\n    path: String,\n    content: Bytes,\n) -> Result[AsyncFsBoolOp, FsError] effects { fs, concurrency }",
        "fn async_wait_bool(\n    op: AsyncFsBoolOp,\n    timeout_ms: Int,\n) -> Result[Bool, FsError] effects { concurrency, time }",
        "fn async_wait_text(\n    op: AsyncFsTextOp,\n    timeout_ms: Int,\n) -> Result[String, FsError] effects { concurrency, time }",
        "fn async_wait_bytes(\n    op: AsyncFsBytesOp,\n    timeout_ms: Int,\n) -> Result[Bytes, FsError] effects { concurrency, time }",
        "fn async_poll_bool(op: AsyncFsBoolOp) -> Result[Option[Bool], FsError] effects { concurrency }",
        "fn async_poll_text(op: AsyncFsTextOp) -> Result[Option[String], FsError] effects { concurrency }",
        "fn async_poll_bytes(op: AsyncFsBytesOp) -> Result[Option[Bytes], FsError] effects { concurrency }",
        "fn async_cancel_bool(op: AsyncFsBoolOp) -> Result[Bool, FsError] effects { concurrency }",
        "fn async_cancel_text(op: AsyncFsTextOp) -> Result[Bool, FsError] effects { concurrency }",
        "fn async_cancel_bytes(op: AsyncFsBytesOp) -> Result[Bool, FsError] effects { concurrency }",
        "fn async_wait_many_bool(",
        "fn async_wait_many_text(",
        "fn async_wait_many_bytes(",
        "fn async_shutdown() -> Result[Bool, FsError] effects { concurrency }",
        "fn async_runtime_pressure() -> Result[FsAsyncRuntimePressure, FsError] effects { concurrency }",
        "fn async_read_text(path: String, timeout_ms: Int) -> Result[String, FsError] effects { fs, concurrency, time }",
        "fn async_write_text(",
        "fn async_append_text(",
        "fn async_read_bytes(path: String, timeout_ms: Int) -> Result[Bytes, FsError] effects { fs, concurrency, time }",
        "fn async_write_bytes(",
        "fn async_append_bytes(",
    ] {
        assert!(
            fs_source.contains(surface),
            "std/fs.aic must expose task-backed async helper surface: {surface}"
        );
    }

    for lowering in [
        "concurrent.aic_conc_spawn_fn_named_intrinsic(\"fs.read_text\"",
        "concurrent.aic_conc_spawn_fn_named_intrinsic(\"fs.write_text\"",
        "concurrent.aic_conc_spawn_fn_named_intrinsic(\"fs.append_text\"",
        "concurrent.aic_conc_spawn_fn_named_intrinsic(\"fs.read_bytes\"",
        "concurrent.aic_conc_spawn_fn_named_intrinsic(\"fs.write_bytes\"",
        "concurrent.aic_conc_spawn_fn_named_intrinsic(\"fs.append_bytes\"",
        "match spawn_read_text(path) {",
        "match spawn_write_text(path, content) {",
        "match spawn_append_text(path, content) {",
        "match spawn_read_bytes(path) {",
        "match spawn_write_bytes(path, content) {",
        "match spawn_append_bytes(path, content) {",
        "match aic_fs_async_submit_allowed_intrinsic() {",
        "concurrent.poll_value_task(task)",
        "concurrent.cancel_value_task(fs_async_bool_task(op))",
        "concurrent.cancel_value_task(fs_async_text_task(op))",
        "concurrent.cancel_value_task(fs_async_bytes_task(op))",
        "aic_fs_async_shutdown_intrinsic()",
        "aic_fs_async_pressure_intrinsic()",
    ] {
        assert!(
            fs_source.contains(lowering),
            "std/fs.aic task-backed async helper must delegate through named concurrency spawn intrinsic: {lowering}"
        );
    }
}

#[test]
fn unit_std_env_public_apis_delegate_to_runtime_intrinsics() {
    let env_source = fs::read_to_string("std/env.aic").expect("read std/env.aic");

    assert_delegate_call(
        &env_source,
        "std/env.aic",
        "get",
        "aic_env_get_intrinsic",
        1,
    );
    assert_delegate_call(
        &env_source,
        "std/env.aic",
        "set",
        "aic_env_set_intrinsic",
        2,
    );
    assert_delegate_call(
        &env_source,
        "std/env.aic",
        "remove",
        "aic_env_remove_intrinsic",
        1,
    );
    assert_delegate_call(
        &env_source,
        "std/env.aic",
        "cwd",
        "aic_env_cwd_intrinsic",
        0,
    );
    assert_delegate_call(
        &env_source,
        "std/env.aic",
        "set_cwd",
        "aic_env_set_cwd_intrinsic",
        1,
    );
    assert!(
        env_source.contains("fn exit(code: Int32) -> () effects { env }"),
        "std/env.aic exit must expose bounded Int32 status codes"
    );
    assert!(
        env_source.contains("fn env_i32_to_int(value: Int32) -> Int"),
        "std/env.aic must expose Int32->Int exit bridge helper"
    );
    assert!(
        env_source.contains("    value as Int\n"),
        "std/env.aic must widen Int32 exit codes to Int with a lossless cast"
    );
}

#[test]
fn unit_std_map_public_apis_delegate_to_runtime_intrinsics() {
    let map_source = fs::read_to_string("std/map.aic").expect("read std/map.aic");

    assert_delegate_call(
        &map_source,
        "std/map.aic",
        "new_map",
        "aic_map_new_intrinsic",
        0,
    );
    assert_delegate_call(
        &map_source,
        "std/map.aic",
        "insert",
        "aic_map_insert_intrinsic",
        3,
    );
    assert_delegate_call(
        &map_source,
        "std/map.aic",
        "get",
        "aic_map_get_intrinsic",
        2,
    );
    assert_delegate_call(
        &map_source,
        "std/map.aic",
        "contains_key",
        "aic_map_contains_key_intrinsic",
        2,
    );
    assert_delegate_call(
        &map_source,
        "std/map.aic",
        "remove",
        "aic_map_remove_intrinsic",
        2,
    );
    assert_delegate_call(
        &map_source,
        "std/map.aic",
        "clear",
        "aic_map_clear_intrinsic",
        1,
    );
    assert_delegate_call(
        &map_source,
        "std/map.aic",
        "size",
        "aic_map_size_intrinsic",
        1,
    );
    assert_delegate_call(
        &map_source,
        "std/map.aic",
        "keys",
        "aic_map_keys_intrinsic",
        1,
    );
    assert_delegate_call(
        &map_source,
        "std/map.aic",
        "values",
        "aic_map_values_intrinsic",
        1,
    );
    assert_delegate_call(
        &map_source,
        "std/map.aic",
        "entries",
        "aic_map_entries_intrinsic",
        1,
    );
}

#[test]
fn unit_std_vec_public_apis_delegate_to_runtime_intrinsics() {
    let vec_source = fs::read_to_string("std/vec.aic").expect("read std/vec.aic");

    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "new_vec",
        "aic_vec_new_intrinsic",
        0,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "new_vec_with_capacity",
        "aic_vec_new_with_capacity_intrinsic",
        1,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "vec_of",
        "aic_vec_of_intrinsic",
        1,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "get",
        "aic_vec_get_intrinsic",
        2,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "first",
        "aic_vec_first_intrinsic",
        1,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "last",
        "aic_vec_last_intrinsic",
        1,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "push",
        "aic_vec_push_intrinsic",
        2,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "pop",
        "aic_vec_pop_intrinsic",
        1,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "set",
        "aic_vec_set_intrinsic",
        3,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "insert",
        "aic_vec_insert_intrinsic",
        3,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "remove_at",
        "aic_vec_remove_at_intrinsic",
        2,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "take_at",
        "aic_vec_take_intrinsic",
        2,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "swap_remove",
        "aic_vec_swap_remove_intrinsic",
        2,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "contains",
        "aic_vec_contains_intrinsic",
        2,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "index_of",
        "aic_vec_index_of_intrinsic",
        2,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "reverse",
        "aic_vec_reverse_intrinsic",
        1,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "slice",
        "aic_vec_slice_intrinsic",
        3,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "append",
        "aic_vec_append_intrinsic",
        2,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "clear",
        "aic_vec_clear_intrinsic",
        1,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "reserve",
        "aic_vec_reserve_intrinsic",
        2,
    );
    assert_delegate_call(
        &vec_source,
        "std/vec.aic",
        "shrink_to_fit",
        "aic_vec_shrink_to_fit_intrinsic",
        1,
    );
}

#[test]
fn unit_std_path_public_apis_delegate_to_runtime_intrinsics() {
    let path_source = fs::read_to_string("std/path.aic").expect("read std/path.aic");

    assert_delegate_call(
        &path_source,
        "std/path.aic",
        "join",
        "aic_path_join_intrinsic",
        2,
    );
    assert_delegate_call(
        &path_source,
        "std/path.aic",
        "basename",
        "aic_path_basename_intrinsic",
        1,
    );
    assert_delegate_call(
        &path_source,
        "std/path.aic",
        "dirname",
        "aic_path_dirname_intrinsic",
        1,
    );
    assert_delegate_call(
        &path_source,
        "std/path.aic",
        "extension",
        "aic_path_extension_intrinsic",
        1,
    );
    assert_delegate_call(
        &path_source,
        "std/path.aic",
        "is_abs",
        "aic_path_is_abs_intrinsic",
        1,
    );
}

#[test]
fn unit_std_proc_public_apis_delegate_to_runtime_intrinsics() {
    let proc_source = fs::read_to_string("std/proc.aic").expect("read std/proc.aic");

    assert!(
        proc_source.contains("struct ProcHandle {"),
        "std/proc.aic must expose the owner of a process"
    );
    assert!(
        proc_source.contains("type ProcExitStatus = Int32;"),
        "std/proc.aic must expose bounded process exit status type"
    );
    assert!(
        proc_source.contains("struct ProcResult {"),
        "std/proc.aic must expose bounded public process output model"
    );
    assert!(
        proc_source.contains("fn spawn(command: String) -> Result[ProcHandle, ProcError]"),
        "std/proc.aic spawn API must return the owner of the process"
    );
    assert!(
        proc_source.contains("fn wait(handle: ProcHandle) -> Result[ProcExitStatus, ProcError]"),
        "std/proc.aic wait API must return bounded Int32 exit statuses"
    );
    assert!(
        proc_source.contains("fn current_pid() -> Result[UInt32, ProcError] effects { proc }"),
        "std/proc.aic current_pid API must return a bounded process number"
    );
    assert!(
        proc_source.contains("fn proc_pid_from_int(value: Int) -> Result[UInt32, ProcError]"),
        "std/proc.aic must validate Int->UInt32 runtime boundary conversions"
    );
    assert!(
        proc_source.contains(
            "fn proc_exit_status_from_int(value: Int) -> Result[ProcExitStatus, ProcError]"
        ),
        "std/proc.aic must validate Int->Int32 runtime boundary conversions"
    );
    assert!(
        proc_source.contains("match value.checked_to_u32()"),
        "std/proc.aic must enforce UInt32 handle bounds"
    );
    assert!(
        proc_source.contains("match value.checked_to_i32()"),
        "std/proc.aic must enforce Int32 exit-status bounds (including the minimum)"
    );

    for (name, arity) in [
        ("aic_proc_spawn_intrinsic", 1usize),
        ("aic_proc_wait_intrinsic", 1usize),
        ("aic_proc_kill_intrinsic", 1usize),
        ("aic_proc_run_intrinsic", 1usize),
        ("aic_proc_pipe_intrinsic", 2usize),
        ("aic_proc_run_with_intrinsic", 2usize),
        ("aic_proc_is_running_intrinsic", 1usize),
        ("aic_proc_current_pid_intrinsic", 0usize),
        ("aic_proc_run_timeout_intrinsic", 2usize),
        ("aic_proc_pipe_chain_intrinsic", 1usize),
    ] {
        assert_intrinsic_declaration(&proc_source, "std/proc.aic", name, arity);
    }
}
#[test]
fn unit_std_net_public_apis_delegate_to_runtime_intrinsics() {
    let net_source = fs::read_to_string("std/net.aic").expect("read std/net.aic");

    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_listen",
        "aic_net_tcp_listen_intrinsic",
        1,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_local_addr",
        "socket.socket_addr",
        0,
    );
    assert_eq!(
        net_source
            .matches("        aic_net_tcp_local_addr_intrinsic(self.handle)\n")
            .count(),
        2,
        "listeners and streams must close and name their socket through the runtime"
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_accept",
        "aic_net_tcp_accept_intrinsic",
        2,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_connect",
        "aic_net_tcp_connect_intrinsic",
        2,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_send",
        "aic_net_tcp_send_intrinsic",
        2,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_close",
        "socket.close_socket",
        0,
    );
    assert_eq!(
        net_source
            .matches("        aic_net_tcp_close_intrinsic(self.handle)\n")
            .count(),
        2,
        "listeners and streams must close and name their socket through the runtime"
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_set_nodelay",
        "aic_net_tcp_set_nodelay_intrinsic",
        2,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_get_nodelay",
        "aic_net_tcp_get_nodelay_intrinsic",
        1,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_set_keepalive",
        "aic_net_tcp_set_keepalive_intrinsic",
        2,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_get_keepalive",
        "aic_net_tcp_get_keepalive_intrinsic",
        1,
    );
    assert!(
        net_source.contains(
            "fn tcp_set_keepalive_idle_secs_u32(stream: TcpStream, idle_secs: UInt32) -> Result[Bool, NetError] effects { net }"
        ),
        "std/net.aic must expose fixed-width keepalive idle setter wrapper"
    );
    assert!(
        net_source.contains("match net_u32_to_int(idle_secs)"),
        "std/net.aic fixed-width keepalive idle setter must validate UInt32->Int conversion"
    );
    assert!(
        net_source.contains(
            "fn tcp_get_keepalive_idle_secs_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }"
        ),
        "std/net.aic must expose fixed-width keepalive idle getter wrapper"
    );
    assert!(
        net_source.contains("Ok(idle_secs) => net_int_to_u32(idle_secs),"),
        "std/net.aic fixed-width keepalive idle getter must validate Int->UInt32 conversion"
    );
    assert!(
        net_source.contains(
            "fn tcp_set_keepalive_interval_secs_u32(\n    stream: TcpStream,\n    interval_secs: UInt32,\n) -> Result[Bool, NetError] effects { net }"
        ),
        "std/net.aic must expose fixed-width keepalive interval setter wrapper"
    );
    assert!(
        net_source.contains("match net_u32_to_int(interval_secs)"),
        "std/net.aic fixed-width keepalive interval setter must validate UInt32->Int conversion"
    );
    assert!(
        net_source.contains(
            "fn tcp_get_keepalive_interval_secs_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }"
        ),
        "std/net.aic must expose fixed-width keepalive interval getter wrapper"
    );
    assert!(
        net_source.contains("Ok(interval_secs) => net_int_to_u32(interval_secs),"),
        "std/net.aic fixed-width keepalive interval getter must validate Int->UInt32 conversion"
    );
    assert!(
        net_source.contains(
            "fn tcp_set_keepalive_count_u32(stream: TcpStream, probe_count: UInt32) -> Result[Bool, NetError] effects { net }"
        ),
        "std/net.aic must expose fixed-width keepalive probe-count setter wrapper"
    );
    assert!(
        net_source.contains("match net_u32_to_int(probe_count)"),
        "std/net.aic fixed-width keepalive probe-count setter must validate UInt32->Int conversion"
    );
    assert!(
        net_source.contains(
            "fn tcp_get_keepalive_count_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }"
        ),
        "std/net.aic must expose fixed-width keepalive probe-count getter wrapper"
    );
    assert!(
        net_source.contains("Ok(probe_count) => net_int_to_u32(probe_count),"),
        "std/net.aic fixed-width keepalive probe-count getter must validate Int->UInt32 conversion"
    );
    assert!(
        net_source.contains(
            "intrinsic fn aic_net_tcp_set_keepalive_idle_secs_intrinsic(handle: Int, idle_secs: Int) -> Result[Bool, NetError] effects { net };"
        ),
        "std/net.aic keepalive idle intrinsic must keep Int runtime boundary signature"
    );
    assert!(
        net_source.contains(
            "intrinsic fn aic_net_tcp_get_keepalive_idle_secs_intrinsic(handle: Int) -> Result[Int, NetError] effects { net };"
        ),
        "std/net.aic keepalive idle getter intrinsic must keep Int runtime boundary signature"
    );
    assert!(
        net_source.contains(
            "intrinsic fn aic_net_tcp_set_keepalive_interval_secs_intrinsic(handle: Int, interval_secs: Int) -> Result[Bool, NetError] effects { net };"
        ),
        "std/net.aic keepalive interval intrinsic must keep Int runtime boundary signature"
    );
    assert!(
        net_source.contains(
            "intrinsic fn aic_net_tcp_get_keepalive_interval_secs_intrinsic(handle: Int) -> Result[Int, NetError] effects { net };"
        ),
        "std/net.aic keepalive interval getter intrinsic must keep Int runtime boundary signature"
    );
    assert!(
        net_source.contains(
            "intrinsic fn aic_net_tcp_set_keepalive_count_intrinsic(handle: Int, probe_count: Int) -> Result[Bool, NetError] effects { net };"
        ),
        "std/net.aic keepalive count intrinsic must keep Int runtime boundary signature"
    );
    assert!(
        net_source.contains(
            "intrinsic fn aic_net_tcp_get_keepalive_count_intrinsic(handle: Int) -> Result[Int, NetError] effects { net };"
        ),
        "std/net.aic keepalive count getter intrinsic must keep Int runtime boundary signature"
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_set_send_buffer_size",
        "aic_net_tcp_set_send_buffer_size_intrinsic",
        2,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_get_send_buffer_size",
        "aic_net_tcp_get_send_buffer_size_intrinsic",
        1,
    );
    assert!(
        net_source.contains(
            "fn tcp_get_send_buffer_size_u32(stream: TcpStream) -> Result[ByteCountU32, NetError] effects { net }"
        ),
        "std/net.aic must expose fixed-width send-buffer getter wrapper"
    );
    assert!(
        net_source.contains("match tcp_get_send_buffer_size(stream) {"),
        "std/net.aic fixed-width send-buffer getter must delegate through Int getter for deterministic conversion"
    );
    assert!(
        net_source.contains(
            "intrinsic fn aic_net_tcp_get_send_buffer_size_intrinsic(handle: Int) -> Result[Int, NetError] effects { net };"
        ),
        "std/net.aic send-buffer getter intrinsic must keep Int runtime boundary signature"
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_set_recv_buffer_size",
        "aic_net_tcp_set_recv_buffer_size_intrinsic",
        2,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "tcp_get_recv_buffer_size",
        "aic_net_tcp_get_recv_buffer_size_intrinsic",
        1,
    );
    assert!(
        net_source.contains(
            "fn tcp_get_recv_buffer_size_u32(stream: TcpStream) -> Result[ByteCountU32, NetError] effects { net }"
        ),
        "std/net.aic must expose fixed-width recv-buffer getter wrapper"
    );
    assert!(
        net_source.contains("match tcp_get_recv_buffer_size(stream) {"),
        "std/net.aic fixed-width recv-buffer getter must delegate through Int getter for deterministic conversion"
    );
    assert!(
        net_source.contains(
            "intrinsic fn aic_net_tcp_get_recv_buffer_size_intrinsic(handle: Int) -> Result[Int, NetError] effects { net };"
        ),
        "std/net.aic recv-buffer getter intrinsic must keep Int runtime boundary signature"
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "udp_bind",
        "aic_net_udp_bind_intrinsic",
        1,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "udp_local_addr",
        "aic_net_udp_local_addr_intrinsic",
        1,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "udp_send_to",
        "aic_net_udp_send_to_intrinsic",
        3,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "udp_recv_from",
        "aic_net_udp_recv_from_intrinsic",
        3,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "udp_close",
        "aic_net_udp_close_intrinsic",
        1,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "dns_lookup",
        "aic_net_dns_lookup_intrinsic",
        1,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "dns_lookup_all",
        "aic_net_dns_lookup_all_intrinsic",
        1,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "dns_reverse",
        "aic_net_dns_reverse_intrinsic",
        1,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "async_accept_submit",
        "aic_net_async_accept_submit_intrinsic",
        2,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "async_tcp_send_submit",
        "aic_net_async_send_submit_intrinsic",
        2,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "async_tcp_recv_submit",
        "aic_net_async_recv_submit_intrinsic",
        3,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "async_wait_int",
        "aic_net_async_wait_int_intrinsic",
        2,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "async_cancel_int",
        "aic_net_async_cancel_int_intrinsic",
        1,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "async_cancel_string",
        "aic_net_async_cancel_string_intrinsic",
        1,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "async_shutdown",
        "aic_net_async_shutdown_intrinsic",
        0,
    );
    assert_delegate_call(
        &net_source,
        "std/net.aic",
        "async_runtime_pressure",
        "aic_net_async_pressure_intrinsic",
        0,
    );
    assert!(
        net_source.contains("fn tcp_recv_u32("),
        "std/net.aic must expose fixed-width tcp_recv wrapper"
    );
    assert!(
        net_source.contains("fn udp_recv_from_u32("),
        "std/net.aic must expose fixed-width udp_recv_from wrapper"
    );
    assert!(
        net_source.contains("fn async_runtime_pressure_u32() -> Result[AsyncRuntimePressureU32, NetError] effects { net, concurrency }"),
        "std/net.aic must expose fixed-width async pressure wrapper"
    );

    for (name, arity) in [
        ("aic_net_tcp_listen_intrinsic", 1usize),
        ("aic_net_tcp_local_addr_intrinsic", 1usize),
        ("aic_net_tcp_accept_intrinsic", 2usize),
        ("aic_net_tcp_connect_intrinsic", 2usize),
        ("aic_net_tcp_send_intrinsic", 2usize),
        ("aic_net_tcp_recv_intrinsic", 3usize),
        ("aic_net_tcp_close_intrinsic", 1usize),
        ("aic_net_tcp_set_nodelay_intrinsic", 2usize),
        ("aic_net_tcp_get_nodelay_intrinsic", 1usize),
        ("aic_net_tcp_set_keepalive_intrinsic", 2usize),
        ("aic_net_tcp_get_keepalive_intrinsic", 1usize),
        ("aic_net_tcp_set_send_buffer_size_intrinsic", 2usize),
        ("aic_net_tcp_get_send_buffer_size_intrinsic", 1usize),
        ("aic_net_tcp_set_recv_buffer_size_intrinsic", 2usize),
        ("aic_net_tcp_get_recv_buffer_size_intrinsic", 1usize),
        ("aic_net_udp_bind_intrinsic", 1usize),
        ("aic_net_udp_local_addr_intrinsic", 1usize),
        ("aic_net_udp_send_to_intrinsic", 3usize),
        ("aic_net_udp_recv_from_intrinsic", 3usize),
        ("aic_net_udp_close_intrinsic", 1usize),
        ("aic_net_dns_lookup_intrinsic", 1usize),
        ("aic_net_dns_lookup_all_intrinsic", 1usize),
        ("aic_net_dns_reverse_intrinsic", 1usize),
        ("aic_net_async_accept_submit_intrinsic", 2usize),
        ("aic_net_async_send_submit_intrinsic", 2usize),
        ("aic_net_async_recv_submit_intrinsic", 3usize),
        ("aic_net_async_wait_int_intrinsic", 2usize),
        ("aic_net_async_wait_string_intrinsic", 2usize),
        ("aic_net_async_cancel_int_intrinsic", 1usize),
        ("aic_net_async_cancel_string_intrinsic", 1usize),
        ("aic_net_async_shutdown_intrinsic", 0usize),
        ("aic_net_async_pressure_intrinsic", 0usize),
    ] {
        assert_intrinsic_declaration(&net_source, "std/net.aic", name, arity);
    }
}

#[test]
fn unit_std_net_typed_endpoint_port_wrappers_and_boundaries_are_declared() {
    let net_source = fs::read_to_string("std/net.aic").expect("read std/net.aic");

    assert!(
        net_source.contains("type NetPortU16 = UInt16;"),
        "std/net.aic must expose NetPortU16 alias for typed port domains"
    );

    for signature in [
        "fn tcp_listen_host_port(host: String, port: NetPortU16) -> Result[TcpListener, NetError] effects { net }",
        "fn tcp_connect_host_port(\n    host: String,\n    port: NetPortU16,\n    timeout_ms: Int,\n) -> Result[TcpStream, NetError] effects { net }",
        "fn udp_bind_host_port(host: String, port: NetPortU16) -> Result[UdpSocket, NetError] effects { net }",
        "fn tcp_local_endpoint[S: TcpSocket](socket: S) -> Result[(String, NetPortU16), NetError] effects { net }",
    ] {
        assert!(
            net_source.contains(signature),
            "std/net.aic must expose typed endpoint wrapper: {signature}"
        );
    }

    let parse_helper_declared = net_source.contains(
        "fn net_parse_host_port(endpoint: String) -> Result[(String, NetPortU16), NetError]",
    );
    assert!(
        parse_helper_declared,
        "std/net.aic must expose a public typed endpoint parse helper returning host + UInt16 port"
    );

    let format_helper_declared =
        net_source.contains("fn net_format_host_port(host: String, port: NetPortU16) -> String");
    assert!(
        format_helper_declared,
        "std/net.aic must expose a public typed endpoint format helper using UInt16 port domains"
    );

    let int_to_u16_boundary_declared = net_source
        .contains("fn net_int_to_u16(value: Int) -> Result[NetPortU16, NetError]")
        || net_source.contains("fn net_int_to_u16(value: Int) -> Result[UInt16, NetError]");
    assert!(
        int_to_u16_boundary_declared,
        "std/net.aic must expose Int->UInt16 conversion helper for compatibility boundaries"
    );

    let u16_to_int_boundary_declared = net_source
        .contains("fn net_u16_to_int(value: NetPortU16) -> Int")
        || net_source.contains("fn net_u16_to_int(value: UInt16) -> Int");
    assert!(
        u16_to_int_boundary_declared,
        "std/net.aic must expose UInt16->Int conversion helper for runtime compatibility boundaries"
    );

    assert!(
        net_source.contains("match value.checked_to_u16()"),
        "std/net.aic typed endpoint conversion boundary must reject negative and out-of-range Int values"
    );
    assert!(
        net_source.contains("Err(InvalidInput())"),
        "std/net.aic endpoint parse/format conversion boundaries must return explicit InvalidInput"
    );

    for legacy_signature in [
        "fn tcp_listen(addr: String) -> Result[TcpListener, NetError] effects { net }",
        "fn tcp_connect(addr: String, timeout_ms: Int) -> Result[TcpStream, NetError] effects { net }",
        "fn udp_bind(addr: String) -> Result[UdpSocket, NetError] effects { net }",
        "fn tcp_local_addr[S: TcpSocket](socket: S) -> Result[String, NetError] effects { net }",
    ] {
        assert!(
            net_source.contains(legacy_signature),
            "std/net.aic must preserve legacy string endpoint API: {legacy_signature}"
        );
    }

    for legacy_delegate in [
        "aic_net_tcp_listen_intrinsic(addr)",
        "aic_net_tcp_connect_intrinsic(addr, timeout_ms)",
        "aic_net_udp_bind_intrinsic(addr)",
        "aic_net_tcp_local_addr_intrinsic(self.handle)",
    ] {
        assert!(
            net_source.contains(legacy_delegate),
            "std/net.aic legacy string endpoint APIs must continue delegating to runtime intrinsics: {legacy_delegate}"
        );
    }

    for typed_delegate in [
        "let endpoint = net_format_host_port(host, port);",
        "tcp_listen(endpoint)",
        "tcp_connect(endpoint, timeout_ms)",
        "udp_bind(endpoint)",
        "Ok(endpoint) => net_parse_host_port(endpoint),",
    ] {
        assert!(
            net_source.contains(typed_delegate),
            "std/net.aic typed endpoint wrappers must delegate through explicit parse/format helpers: {typed_delegate}"
        );
    }
}

#[test]
fn unit_std_net_tcp_stream_adapter_delegates_to_tcp_byte_apis() {
    let net_source = fs::read_to_string("std/net.aic").expect("read std/net.aic");

    assert!(
        net_source.contains("struct TcpStream {"),
        "std/net.aic must expose TcpStream handle wrapper"
    );
    assert!(
        !net_source.contains("fn tcp_stream(handle: Int) -> TcpStream"),
        "std/net.aic must not make a connection out of a number"
    );
    assert!(
        net_source.contains("fn tcp_stream_send(stream: TcpStream, payload: Bytes) -> Result[Int, NetError] effects { net }"),
        "std/net.aic must expose tcp_stream_send adapter API"
    );
    assert!(
        net_source.contains("fn tcp_stream_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net }"),
        "std/net.aic must expose tcp_stream_recv adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_close(stream: TcpStream) -> Result[Bool, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_close adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_set_nodelay(stream: TcpStream, enabled: Bool) -> Result[Bool, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_set_nodelay adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_get_nodelay(stream: TcpStream) -> Result[Bool, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_get_nodelay adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_set_keepalive(stream: TcpStream, enabled: Bool) -> Result[Bool, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_set_keepalive adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_get_keepalive(stream: TcpStream) -> Result[Bool, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_get_keepalive adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_set_keepalive_idle_secs_u32(\n    stream: TcpStream,\n    idle_secs: UInt32,\n) -> Result[Bool, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_set_keepalive_idle_secs_u32 adapter API"
    );
    assert!(
        net_source.contains("fn tcp_stream_get_keepalive_idle_secs_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }"),
        "std/net.aic must expose tcp_stream_get_keepalive_idle_secs_u32 adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_set_keepalive_interval_secs_u32(\n    stream: TcpStream,\n    interval_secs: UInt32,\n) -> Result[Bool, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_set_keepalive_interval_secs_u32 adapter API"
    );
    assert!(
        net_source.contains("fn tcp_stream_get_keepalive_interval_secs_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }"),
        "std/net.aic must expose tcp_stream_get_keepalive_interval_secs_u32 adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_set_keepalive_count_u32(\n    stream: TcpStream,\n    probe_count: UInt32,\n) -> Result[Bool, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_set_keepalive_count_u32 adapter API"
    );
    assert!(
        net_source.contains("fn tcp_stream_get_keepalive_count_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }"),
        "std/net.aic must expose tcp_stream_get_keepalive_count_u32 adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_set_send_buffer_size(stream: TcpStream, size_bytes: Int) -> Result[Bool, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_set_send_buffer_size adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_get_send_buffer_size(stream: TcpStream) -> Result[Int, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_get_send_buffer_size adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_get_send_buffer_size_u32(stream: TcpStream) -> Result[ByteCountU32, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_get_send_buffer_size_u32 adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_set_recv_buffer_size(stream: TcpStream, size_bytes: Int) -> Result[Bool, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_set_recv_buffer_size adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_get_recv_buffer_size(stream: TcpStream) -> Result[Int, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_get_recv_buffer_size adapter API"
    );
    assert!(
        net_source.contains(
            "fn tcp_stream_get_recv_buffer_size_u32(stream: TcpStream) -> Result[ByteCountU32, NetError] effects { net }"
        ),
        "std/net.aic must expose tcp_stream_get_recv_buffer_size_u32 adapter API"
    );
    assert!(
        net_source.contains("tcp_send(stream, payload)"),
        "std/net.aic tcp_stream_send must delegate to tcp_send"
    );
    assert!(
        net_source.contains("tcp_recv(stream, max_bytes, timeout_ms)"),
        "std/net.aic tcp_stream_recv must delegate to tcp_recv"
    );
    assert!(
        net_source.contains("tcp_close(stream)"),
        "std/net.aic tcp_stream_close must delegate to tcp_close"
    );
    assert!(
        net_source.contains("tcp_set_nodelay(stream, enabled)"),
        "std/net.aic tcp_stream_set_nodelay must delegate to tcp_set_nodelay"
    );
    assert!(
        net_source.contains("tcp_get_nodelay(stream)"),
        "std/net.aic tcp_stream_get_nodelay must delegate to tcp_get_nodelay"
    );
    assert!(
        net_source.contains("tcp_set_keepalive(stream, enabled)"),
        "std/net.aic tcp_stream_set_keepalive must delegate to tcp_set_keepalive"
    );
    assert!(
        net_source.contains("tcp_get_keepalive(stream)"),
        "std/net.aic tcp_stream_get_keepalive must delegate to tcp_get_keepalive"
    );
    assert!(
        net_source.contains("tcp_set_keepalive_idle_secs_u32(stream, idle_secs)"),
        "std/net.aic tcp_stream_set_keepalive_idle_secs_u32 must delegate to tcp_set_keepalive_idle_secs_u32"
    );
    assert!(
        net_source.contains("tcp_get_keepalive_idle_secs_u32(stream)"),
        "std/net.aic tcp_stream_get_keepalive_idle_secs_u32 must delegate to tcp_get_keepalive_idle_secs_u32"
    );
    assert!(
        net_source.contains("tcp_set_keepalive_interval_secs_u32(stream, interval_secs)"),
        "std/net.aic tcp_stream_set_keepalive_interval_secs_u32 must delegate to tcp_set_keepalive_interval_secs_u32"
    );
    assert!(
        net_source.contains("tcp_get_keepalive_interval_secs_u32(stream)"),
        "std/net.aic tcp_stream_get_keepalive_interval_secs_u32 must delegate to tcp_get_keepalive_interval_secs_u32"
    );
    assert!(
        net_source.contains("tcp_set_keepalive_count_u32(stream, probe_count)"),
        "std/net.aic tcp_stream_set_keepalive_count_u32 must delegate to tcp_set_keepalive_count_u32"
    );
    assert!(
        net_source.contains("tcp_get_keepalive_count_u32(stream)"),
        "std/net.aic tcp_stream_get_keepalive_count_u32 must delegate to tcp_get_keepalive_count_u32"
    );
    assert!(
        net_source.contains("tcp_set_send_buffer_size(stream, size_bytes)"),
        "std/net.aic tcp_stream_set_send_buffer_size must delegate to tcp_set_send_buffer_size"
    );
    assert!(
        net_source.contains("tcp_get_send_buffer_size(stream)"),
        "std/net.aic tcp_stream_get_send_buffer_size must delegate to tcp_get_send_buffer_size"
    );
    assert!(
        net_source.contains("tcp_get_send_buffer_size_u32(stream)"),
        "std/net.aic tcp_stream_get_send_buffer_size_u32 must delegate to tcp_get_send_buffer_size_u32"
    );
    assert!(
        net_source.contains("tcp_set_recv_buffer_size(stream, size_bytes)"),
        "std/net.aic tcp_stream_set_recv_buffer_size must delegate to tcp_set_recv_buffer_size"
    );
    assert!(
        net_source.contains("tcp_get_recv_buffer_size(stream)"),
        "std/net.aic tcp_stream_get_recv_buffer_size must delegate to tcp_get_recv_buffer_size"
    );
    assert!(
        net_source.contains("tcp_get_recv_buffer_size_u32(stream)"),
        "std/net.aic tcp_stream_get_recv_buffer_size_u32 must delegate to tcp_get_recv_buffer_size_u32"
    );
}

#[test]
fn unit_std_net_tcp_stream_exact_and_framed_reads_are_deadline_based() {
    let source = fs::read_to_string("std/net.aic").expect("read std/net.aic");

    assert!(
        source.contains(
            "fn tcp_stream_recv_exact_deadline(stream: TcpStream, expected_bytes: Int, deadline_ms: Int) -> Result[Bytes, NetError] effects { net, time }"
        ),
        "std/net.aic must expose deadline-based exact stream reads"
    );
    assert!(
        source.contains(
            "fn tcp_stream_recv_exact(stream: TcpStream, expected_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, time }"
        ),
        "std/net.aic must expose timeout-based exact stream reads"
    );
    assert!(
        source.contains("own_deadline(timeout_ms)"),
        "std/net.aic timeout wrappers must build monotonic deadlines"
    );
    assert!(
        source.contains("own_time_left(deadline_ms)"),
        "std/net.aic deadline APIs must pass the remaining budget to the runtime"
    );
    assert!(
        source.contains("fn tcp_stream_frame_len_be(header: Bytes) -> Result[Int, NetError]"),
        "std/net.aic must expose shared 4-byte big-endian frame parser"
    );
    assert!(
        source.contains(
            "fn tcp_stream_frame_len_be_u32(header: Bytes) -> Result[FrameLengthU32, NetError]"
        ),
        "std/net.aic must expose fixed-width frame parser variant"
    );
    assert!(
        source.contains(
            "fn tcp_stream_recv_framed_deadline(stream: TcpStream, max_frame_bytes: Int, deadline_ms: Int) -> Result[Bytes, NetError] effects { net, time }"
        ),
        "std/net.aic must expose deadline-based framed reads"
    );
    assert!(
        source.contains(
            "fn tcp_stream_recv_framed(stream: TcpStream, max_frame_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, time }"
        ),
        "std/net.aic must expose timeout-based framed reads"
    );
    assert!(
        source.contains("fn tcp_stream_recv_exact_u32("),
        "std/net.aic must expose fixed-width exact stream-read wrapper"
    );
    assert!(
        source.contains("fn tcp_stream_recv_framed_u32("),
        "std/net.aic must expose fixed-width framed stream-read wrapper"
    );
    assert!(
        source.contains(
            "aic_net_tcp_recv_exact_intrinsic(stream.handle, expected_bytes, own_time_left(deadline_ms))"
        ),
        "an exact read must be one step of the runtime, so that a failed one loses no data"
    );
    assert!(
        source.contains(
            "aic_net_tcp_recv_frame_intrinsic(stream.handle, max_frame_bytes, own_time_left(deadline_ms))"
        ),
        "a framed read must be one step of the runtime, so that a failed one loses no header"
    );
    assert!(
        source.contains("tcp_stream_recv_exact_deadline(stream, payload_len, deadline_ms)"),
        "std/net.aic must read the data of a header with an exact read"
    );
}

#[test]
fn unit_std_url_public_apis_delegate_to_runtime_intrinsics() {
    let url_source = fs::read_to_string("std/url.aic").expect("read std/url.aic");

    assert!(
        url_source.contains("struct UrlView {"),
        "std/url.aic must expose bounded public URL model"
    );
    assert!(
        url_source.contains("port: Option[UInt16],"),
        "std/url.aic public URL model must use Option[UInt16] ports"
    );
    assert!(
        url_source.contains("fn parse(text: String) -> Result[UrlView, UrlError]"),
        "std/url.aic parse API must return bounded URL model"
    );
    assert!(
        url_source.contains("fn normalize(url: UrlView) -> Result[String, UrlError]"),
        "std/url.aic normalize API must accept bounded URL model"
    );
    assert!(
        url_source.contains("fn net_addr(url: UrlView) -> Result[String, UrlError]"),
        "std/url.aic net_addr API must accept bounded URL model"
    );
    assert!(
        url_source.contains("fn url_port_from_int(port: Int) -> Result[Option[UInt16], UrlError]"),
        "std/url.aic must validate runtime Int ports to bounded Option[UInt16]"
    );
    assert!(
        url_source.contains("fn url_port_to_int(port: Option[UInt16]) -> Int"),
        "std/url.aic must define explicit Option[UInt16] -> Int runtime bridge"
    );
    assert!(
        url_source.contains("if port < 0"),
        "std/url.aic must preserve no-port semantics without negative sentinel in public model"
    );
    assert!(
        url_source.contains("match port.checked_to_u16()"),
        "std/url.aic must enforce UInt16 port bounds"
    );
    assert!(
        url_source.contains("Ok(None)"),
        "std/url.aic must preserve no-port sentinel mapping at the runtime bridge"
    );
    assert!(
        url_source.contains("None => -1"),
        "std/url.aic must roundtrip no-port sentinel through the runtime bridge"
    );
    assert!(
        url_source.contains("Some(value) => url_u16_to_int(value)"),
        "std/url.aic must roundtrip explicit UInt16 ports through the runtime bridge"
    );
}

#[test]
fn unit_std_crypto_public_apis_delegate_to_runtime_intrinsics() {
    let source = fs::read_to_string("std/crypto.aic").expect("read std/crypto.aic");

    assert_delegate_call(
        &source,
        "std/crypto.aic",
        "md5",
        "aic_crypto_md5_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/crypto.aic",
        "md5_bytes",
        "aic_crypto_md5_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/crypto.aic",
        "sha256",
        "aic_crypto_sha256_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/crypto.aic",
        "hmac_sha256",
        "aic_crypto_hmac_sha256_intrinsic",
        2,
    );
    assert_delegate_call(
        &source,
        "std/crypto.aic",
        "hex_encode",
        "aic_crypto_hex_encode_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/crypto.aic",
        "base64_encode",
        "aic_crypto_base64_encode_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/crypto.aic",
        "secure_eq",
        "aic_crypto_secure_eq_intrinsic",
        2,
    );

    for (intrinsic, arity) in [
        ("aic_crypto_md5_intrinsic", 1usize),
        ("aic_crypto_sha256_intrinsic", 1usize),
        ("aic_crypto_sha256_raw_intrinsic", 1usize),
        ("aic_crypto_hmac_sha256_intrinsic", 2usize),
        ("aic_crypto_hmac_sha256_raw_intrinsic", 2usize),
        ("aic_crypto_pbkdf2_sha256_intrinsic", 4usize),
        ("aic_crypto_hex_encode_intrinsic", 1usize),
        ("aic_crypto_hex_decode_intrinsic", 1usize),
        ("aic_crypto_base64_encode_intrinsic", 1usize),
        ("aic_crypto_base64_decode_intrinsic", 1usize),
        ("aic_crypto_random_bytes_intrinsic", 1usize),
        ("aic_crypto_secure_eq_intrinsic", 2usize),
    ] {
        assert_intrinsic_declaration(&source, "std/crypto.aic", intrinsic, arity);
    }
}

#[test]
fn unit_std_crypto_bytes_apis_bridge_bytes_at_intrinsic_boundary() {
    let source = fs::read_to_string("std/crypto.aic").expect("read std/crypto.aic");

    assert!(
        source.contains("aic_crypto_sha256_raw_intrinsic(data)"),
        "std/crypto.aic sha256_raw must delegate to raw intrinsic"
    );
    assert!(
        source.contains("aic_crypto_hmac_sha256_raw_intrinsic(key.data, message.data)"),
        "std/crypto.aic hmac_sha256_raw must pass Bytes.data into intrinsic boundary"
    );
    assert!(
        source.contains(
            "aic_crypto_pbkdf2_sha256_intrinsic(password, salt.data, iterations, key_length)"
        ),
        "std/crypto.aic pbkdf2_sha256 must pass salt Bytes.data into intrinsic boundary"
    );
    assert!(
        source.contains("aic_crypto_hex_encode_intrinsic(data.data)"),
        "std/crypto.aic hex_encode must pass Bytes.data"
    );
    assert!(
        source.contains("aic_crypto_base64_encode_intrinsic(data.data)"),
        "std/crypto.aic base64_encode must pass Bytes.data"
    );
    assert!(
        source.contains("data: aic_crypto_random_bytes_intrinsic(count)"),
        "std/crypto.aic random_bytes must bridge runtime bytes into Bytes wrapper"
    );
    assert!(
        source.contains("fn random_bytes(count: Int) -> Bytes effects { rand }"),
        "std/crypto.aic random_bytes must require rand effect"
    );
    assert!(
        source.contains("aic_crypto_secure_eq_intrinsic(a.data, b.data)"),
        "std/crypto.aic secure_eq must compare raw byte payloads"
    );
    assert!(
        !source.contains("fn aic_crypto_md5_intrinsic(data: String) -> String {"),
        "std/crypto.aic intrinsic declarations must remain declaration-only"
    );
}

#[test]
fn unit_std_tls_public_apis_delegate_to_runtime_intrinsics() {
    let source = fs::read_to_string("std/tls.aic").expect("read std/tls.aic");

    assert!(
        source.contains("fn tls_connect(stream: TcpStream, hostname: String, config: TlsConfig)"),
        "std/tls.aic must expose hostname-aware tls_connect wrapper"
    );
    assert!(
        source.contains("fn tls_upgrade(stream: TcpStream, hostname: String, config: TlsConfig)"),
        "std/tls.aic must expose explicit tls_upgrade helper"
    );
    assert!(
        source.contains("fn tls_connect_with_config(stream: TcpStream, config: TlsConfig)"),
        "std/tls.aic must preserve direct config-based TLS wrap helper"
    );
    assert!(
        source.contains("let raw = aic_tls_connect_intrinsic("),
        "std/tls.aic connect helper must call the TLS connect intrinsic"
    );
    assert!(
        source.contains("let raw = aic_tls_connect_addr_intrinsic("),
        "std/tls.aic tls_connect_addr must call the TLS connect-addr intrinsic"
    );
    assert!(
        source.contains("let raw = aic_tls_accept_intrinsic("),
        "std/tls.aic tls_accept_timeout must call the TLS accept intrinsic"
    );
    assert_delegate_call(
        &source,
        "std/tls.aic",
        "tls_send",
        "aic_tls_send_intrinsic",
        2,
    );
    assert_delegate_call(
        &source,
        "std/tls.aic",
        "tls_send_bytes",
        "aic_tls_send_intrinsic",
        2,
    );
    assert_delegate_call(
        &source,
        "std/tls.aic",
        "tls_recv",
        "aic_tls_recv_intrinsic",
        3,
    );
    assert!(
        source.contains("let raw = aic_tls_recv_intrinsic(stream.handle, max_bytes, timeout_ms);"),
        "std/tls.aic tls_recv_bytes must call the TLS recv intrinsic"
    );
    assert_delegate_call(
        &source,
        "std/tls.aic",
        "tls_close",
        "aic_tls_close_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/tls.aic",
        "tls_peer_subject",
        "aic_tls_peer_subject_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/tls.aic",
        "tls_peer_issuer",
        "aic_tls_peer_issuer_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/tls.aic",
        "tls_peer_fingerprint_sha256",
        "aic_tls_peer_fingerprint_sha256_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/tls.aic",
        "tls_peer_san_entries",
        "aic_tls_peer_san_entries_intrinsic",
        1,
    );
    assert!(
        source.contains("let raw = aic_tls_version_intrinsic(stream.handle);"),
        "std/tls.aic tls_version must call the TLS version intrinsic"
    );
    assert!(
        source.contains("type TlsVersionCode = UInt8;"),
        "std/tls.aic must expose bounded TLS version code type alias"
    );
    assert!(
        source.contains("fn tls_version_to_code(version: TlsVersion) -> TlsVersionCode"),
        "std/tls.aic must expose enum-to-code TLS version helper"
    );
    assert!(
        source.contains(
            "fn tls_version_from_code(code: TlsVersionCode) -> Result[TlsVersion, TlsError]"
        ),
        "std/tls.aic must expose code-to-enum TLS version helper"
    );
    assert!(
        source.contains("fn tls_version_code(stream: TlsStream) -> Result[TlsVersionCode, TlsError] effects { net }"),
        "std/tls.aic must expose bounded TLS version code helper"
    );
    assert!(
        source.contains("match tls_version_code(stream) {"),
        "std/tls.aic tls_version must bridge through tls_version_code for compatibility-safe evolution"
    );
    assert!(
        source.contains("fn tls_peer_cn(stream: TlsStream) -> Result[String, TlsError]"),
        "std/tls.aic must expose tls_peer_cn helper"
    );
    assert_delegate_call(
        &source,
        "std/tls.aic",
        "tls_async_cancel_int",
        "aic_tls_async_cancel_int_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/tls.aic",
        "tls_async_cancel_string",
        "aic_tls_async_cancel_string_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/tls.aic",
        "tls_async_runtime_pressure",
        "aic_tls_async_pressure_intrinsic",
        0,
    );
    assert!(
        source.contains("fn tls_recv_u32("),
        "std/tls.aic must expose fixed-width recv wrapper"
    );
    assert!(
        source.contains("fn tls_async_runtime_pressure_u32() -> Result[AsyncRuntimePressureU32, TlsError] effects { net, concurrency }"),
        "std/tls.aic must expose fixed-width async pressure wrapper"
    );

    for (intrinsic, arity) in [
        ("aic_tls_connect_intrinsic", 10usize),
        ("aic_tls_connect_addr_intrinsic", 11usize),
        ("aic_tls_connect_timeout_intrinsic", 11usize),
        ("aic_tls_accept_intrinsic", 9usize),
        ("aic_tls_accept_stream_intrinsic", 9usize),
        ("aic_tls_send_intrinsic", 2usize),
        ("aic_tls_send_timeout_intrinsic", 3usize),
        ("aic_tls_recv_intrinsic", 3usize),
        ("aic_tls_async_send_submit_intrinsic", 3usize),
        ("aic_tls_async_recv_submit_intrinsic", 3usize),
        ("aic_tls_async_wait_int_intrinsic", 2usize),
        ("aic_tls_async_wait_string_intrinsic", 2usize),
        ("aic_tls_async_cancel_int_intrinsic", 1usize),
        ("aic_tls_async_cancel_string_intrinsic", 1usize),
        ("aic_tls_async_shutdown_intrinsic", 0usize),
        ("aic_tls_async_pressure_intrinsic", 0usize),
        ("aic_tls_close_intrinsic", 1usize),
        ("aic_tls_peer_subject_intrinsic", 1usize),
        ("aic_tls_peer_issuer_intrinsic", 1usize),
        ("aic_tls_peer_fingerprint_sha256_intrinsic", 1usize),
        ("aic_tls_peer_san_entries_intrinsic", 1usize),
        ("aic_tls_version_intrinsic", 1usize),
    ] {
        assert_intrinsic_declaration(&source, "std/tls.aic", intrinsic, arity);
    }
}

#[test]
fn unit_std_tls_bytes_apis_bridge_bytes_at_intrinsic_boundary() {
    let source = fs::read_to_string("std/tls.aic").expect("read std/tls.aic");

    assert!(
        source.contains("aic_tls_send_intrinsic(stream.handle, data.data)"),
        "std/tls.aic tls_send_bytes must pass Bytes.data into intrinsic boundary"
    );
    assert!(
        source.contains("let raw = aic_tls_recv_intrinsic(stream.handle, max_bytes, timeout_ms);"),
        "std/tls.aic tls_recv_bytes must bridge runtime String into Bytes wrapper"
    );
    assert!(
        source.contains("Ok(data) => Ok(Bytes { data: data })"),
        "std/tls.aic tls_recv_bytes must wrap String payload as Bytes"
    );
    assert!(
        source
            .contains("aic_tls_async_send_submit_intrinsic(stream.handle, data.data, timeout_ms)"),
        "std/tls.aic tls_async_send_submit must pass Bytes.data into intrinsic boundary"
    );
    assert!(
        source.contains("let raw = aic_tls_async_wait_string_intrinsic(op, timeout_ms);"),
        "std/tls.aic tls_async_wait_string must bridge runtime String into Bytes wrapper"
    );
    assert!(
        source.contains("aic_tls_async_cancel_int_intrinsic(op)"),
        "std/tls.aic tls_async_cancel_int must delegate to intrinsic"
    );
    assert!(
        source.contains("aic_tls_async_cancel_string_intrinsic(op)"),
        "std/tls.aic tls_async_cancel_string must delegate to intrinsic"
    );
    assert!(
        source.contains("aic_tls_async_shutdown_intrinsic()"),
        "std/tls.aic tls_async_shutdown must delegate to intrinsic"
    );
    assert!(
        source.contains("fn tls_async_runtime_pressure() -> Result[AsyncRuntimePressure, TlsError] effects { net, concurrency }"),
        "std/tls.aic must expose tls_async_runtime_pressure helper"
    );
    assert!(
        source.contains("aic_tls_async_pressure_intrinsic()"),
        "std/tls.aic tls_async_runtime_pressure must delegate to intrinsic"
    );
    assert!(
        source.contains("Ok(op) => tls_async_finish_int(op, timeout_ms)")
            && source.contains("match tls_async_wait_int(op, timeout_ms)")
            && source.contains("Timeout => match tls_async_cancel_int(op)"),
        "std/tls.aic tls_async_send must compose submit + wait_int, and cancel after a timeout"
    );
    assert!(
        source.contains("Ok(op) => tls_async_finish_string(op, timeout_ms)")
            && source.contains("match tls_async_wait_string(op, timeout_ms)")
            && source.contains("Timeout => match tls_async_cancel_string(op)"),
        "std/tls.aic tls_async_recv must compose submit + wait_string, and cancel after a timeout"
    );
    assert!(
        source.contains(
            "fn tls_async_poll_int(op: AsyncIntOp) -> Result[Option[Int], TlsError] effects { net, concurrency }"
        ),
        "std/tls.aic must expose tls_async_poll_int helper"
    );
    assert!(
        source.contains(
            "fn tls_async_wait_many_int(\n    ops: Vec[AsyncIntOp],\n    timeout_ms: Int,\n) -> Result[TlsAsyncIntSelection, TlsError] effects { net, concurrency, time }"
        ),
        "std/tls.aic must expose tls_async_wait_many_int selection helper"
    );
    assert!(
        source.contains("fn tls_async_wait_many_int_u32("),
        "std/tls.aic must expose fixed-width async wait-many int wrapper"
    );
    assert!(
        source.contains(
            "struct TlsAsyncIntSelectionU32 {\n    index: UInt32,\n    value: TlsByteCountU32,\n}"
        ),
        "std/tls.aic fixed-width int selection must keep both index and value in unsigned domains"
    );
    assert!(
        source.contains("Ok(index) => match tls_int_to_u32(selection.value) {"),
        "std/tls.aic fixed-width int selection wrapper must convert selected value into UInt32 domain"
    );
    assert!(
        source.contains(
            "fn tls_async_wait_many_string(\n    ops: Vec[AsyncStringOp],\n    timeout_ms: Int,\n) -> Result[TlsAsyncStringSelection, TlsError] effects { net, concurrency, time }"
        ),
        "std/tls.aic must expose tls_async_wait_many_string selection helper"
    );
    assert!(
        source.contains(
            "fn tls_async_wait_any_int(\n    op1: AsyncIntOp,\n    op2: AsyncIntOp,\n    timeout_ms: Int,\n) -> Result[TlsAsyncIntSelection, TlsError] effects { net, concurrency, time }"
        ),
        "std/tls.aic must expose tls_async_wait_any_int selection helper"
    );
    assert!(
        source.contains("fn tls_async_wait_any_int_u32("),
        "std/tls.aic must expose fixed-width async wait-any int wrapper"
    );
    assert!(
        source.contains(
            "fn tls_async_wait_any_string(\n    op1: AsyncStringOp,\n    op2: AsyncStringOp,\n    timeout_ms: Int,\n) -> Result[TlsAsyncStringSelection, TlsError] effects { net, concurrency, time }"
        ),
        "std/tls.aic must expose tls_async_wait_any_string selection helper"
    );
    assert!(
        source.contains("let ops = aic_vec_push_intrinsic(aic_vec_of_intrinsic(op1), op2);"),
        "std/tls.aic wait-any wrappers must construct op vectors via intrinsics"
    );
    assert!(
        source.contains("tls_async_wait_many_int(ops, timeout_ms)"),
        "std/tls.aic tls_async_wait_any_int must delegate to tls_async_wait_many_int wrapper"
    );
    assert!(
        source.contains("tls_async_wait_many_string(ops, timeout_ms)"),
        "std/tls.aic tls_async_wait_any_string must delegate to tls_async_wait_many_string wrapper"
    );
    assert!(
        source.contains("verify_server: true"),
        "std/tls.aic default_tls_config must verify server certificates by default"
    );
    assert!(
        source.contains("ca_cert_pem: None()"),
        "std/tls.aic default_tls_config must default to system CA bundle"
    );
    assert!(
        source.contains("fn unsafe_insecure_tls_config(server_name: Option[String]) -> TlsConfig"),
        "std/tls.aic must expose explicit unsafe override helper"
    );
    assert!(
        source.contains("Timeout,"),
        "std/tls.aic TlsError must expose Timeout variant for typed timeout handling"
    );
    assert!(
        source.contains("Cancelled,"),
        "std/tls.aic TlsError must expose Cancelled variant for async lifecycle classification"
    );
    assert!(
        source.contains("verify_server: false"),
        "std/tls.aic unsafe override helper must explicitly disable server verification"
    );
}

#[test]
fn unit_std_tls_byte_stream_adapter_bridges_tcp_and_tls_byte_paths() {
    let source = fs::read_to_string("std/tls.aic").expect("read std/tls.aic");

    assert!(
        source.contains("enum ByteStream {"),
        "std/tls.aic must define protocol-agnostic ByteStream"
    );
    assert!(
        source.contains("Tcp(TcpStream)"),
        "std/tls.aic ByteStream must include TCP variant"
    );
    assert!(
        source.contains("Tls(TlsStream)"),
        "std/tls.aic ByteStream must include TLS variant"
    );
    assert!(
        source.contains("enum ByteStreamError {"),
        "std/tls.aic must define ByteStreamError"
    );
    assert!(
        source.contains("Net(NetError)"),
        "std/tls.aic ByteStreamError must preserve NetError variants"
    );
    assert!(
        source.contains("Tls(TlsError)"),
        "std/tls.aic ByteStreamError must preserve TlsError variants"
    );
    assert!(
        source.contains(
            "fn byte_stream_from_tcp(stream: TcpStream) -> ByteStream {\n    Tcp(stream)\n}"
        ),
        "std/tls.aic must expose the TCP adapter constructor"
    );
    assert!(
        source.contains("fn byte_stream_from_tls(stream: TlsStream) -> ByteStream"),
        "std/tls.aic must expose TLS adapter constructor"
    );
    assert!(
        source.contains("fn byte_stream_send(stream: ByteStream, payload: Bytes) -> Result[Int, ByteStreamError] effects { net }"),
        "std/tls.aic must expose byte_stream_send"
    );
    assert!(
        source.contains("Tcp(tcp) => byte_stream_map_net(tcp_stream_send(tcp, payload))"),
        "std/tls.aic byte_stream_send must delegate TCP branch to tcp_stream_send"
    );
    assert!(
        source.contains("Tls(tls) => byte_stream_map_tls(tls_send_bytes(tls, payload))"),
        "std/tls.aic byte_stream_send must delegate TLS branch to tls_send_bytes"
    );
    assert!(
        source.contains(
            "Tcp(tcp) => byte_stream_map_net(tcp_stream_recv(tcp, max_bytes, timeout_ms))"
        ),
        "std/tls.aic byte_stream_recv must delegate TCP branch to tcp_stream_recv"
    );
    assert!(
        source.contains(
            "Tls(tls) => byte_stream_map_tls(tls_recv_bytes(tls, max_bytes, timeout_ms))"
        ),
        "std/tls.aic byte_stream_recv must delegate TLS branch to tls_recv_bytes"
    );
    assert!(
        source.contains("fn byte_stream_recv_u32("),
        "std/tls.aic must expose fixed-width byte_stream recv wrapper"
    );
    assert!(
        source.contains("Tcp(tcp) => byte_stream_map_net(tcp_stream_close(tcp))"),
        "std/tls.aic byte_stream_close must delegate TCP branch to tcp_stream_close"
    );
    assert!(
        source.contains("Tls(tls) => byte_stream_map_tls(tls_close(tls))"),
        "std/tls.aic byte_stream_close must delegate TLS branch to tls_close"
    );
}

#[test]
fn unit_std_tls_exact_and_framed_reads_have_deadline_and_byte_stream_adapters() {
    let source = fs::read_to_string("std/tls.aic").expect("read std/tls.aic");

    assert!(
        source.contains(
            "fn tls_recv_exact_deadline(stream: TlsStream, expected_bytes: Int, deadline_ms: Int) -> Result[Bytes, TlsError] effects { net, time }"
        ),
        "std/tls.aic must expose deadline-based exact TLS reads"
    );
    assert!(
        source.contains(
            "fn tls_recv_exact(stream: TlsStream, expected_bytes: Int, timeout_ms: Int) -> Result[Bytes, TlsError] effects { net, time }"
        ),
        "std/tls.aic must expose timeout-based exact TLS reads"
    );
    assert!(
        source.contains(
            "fn tls_recv_framed_deadline(stream: TlsStream, max_frame_bytes: Int, deadline_ms: Int) -> Result[Bytes, TlsError] effects { net, time }"
        ),
        "std/tls.aic must expose deadline-based framed TLS reads"
    );
    assert!(
        source.contains(
            "fn tls_recv_framed(stream: TlsStream, max_frame_bytes: Int, timeout_ms: Int) -> Result[Bytes, TlsError] effects { net, time }"
        ),
        "std/tls.aic must expose timeout-based framed TLS reads"
    );
    assert!(
        source.contains("fn tls_frame_len_be(header: Bytes) -> Result[Int, TlsError]"),
        "std/tls.aic must expose shared frame-header parser for TLS framed reads"
    );
    assert!(
        source.contains(
            "fn tls_frame_len_be_u32(header: Bytes) -> Result[TlsFrameLengthU32, TlsError]"
        ),
        "std/tls.aic must expose fixed-width frame-header parser wrapper"
    );
    assert!(
        source.contains(
            "aic_tls_recv_exact_intrinsic(stream.handle, expected_bytes, own_time_left(deadline_ms))"
        ),
        "an exact read must be one step of the runtime, so that a failed one loses no data"
    );
    assert!(
        source.contains(
            "aic_tls_recv_frame_intrinsic(stream.handle, max_frame_bytes, own_time_left(deadline_ms))"
        ),
        "a framed read must be one step of the runtime, so that a failed one loses no header"
    );
    assert!(
        source.contains("tls_recv_exact_deadline(stream, payload_len, deadline_ms)"),
        "std/tls.aic framed reads must consume exact payload lengths"
    );
    assert!(
        source.contains("fn tls_recv_framed_u32("),
        "std/tls.aic must expose fixed-width framed TLS read wrapper"
    );
    assert!(
        source.contains(
            "fn byte_stream_recv_exact_deadline(stream: ByteStream, expected_bytes: Int, deadline_ms: Int) -> Result[Bytes, ByteStreamError] effects { net, time }"
        ),
        "std/tls.aic must expose ByteStream deadline exact reads"
    );
    assert!(
        source.contains(
            "fn byte_stream_recv_framed_deadline(stream: ByteStream, max_frame_bytes: Int, deadline_ms: Int) -> Result[Bytes, ByteStreamError] effects { net, time }"
        ),
        "std/tls.aic must expose ByteStream deadline framed reads"
    );
    assert!(
        source.contains("fn byte_stream_recv_framed_u32("),
        "std/tls.aic must expose fixed-width ByteStream framed read wrapper"
    );
    assert!(
        source.contains("Tcp(tcp) => byte_stream_map_net(tcp_stream_recv_exact_deadline(tcp, expected_bytes, deadline_ms))"),
        "std/tls.aic ByteStream exact reads must delegate TCP branch to std.net exact reads"
    );
    assert!(
        source.contains("Tls(tls) => byte_stream_map_tls(tls_recv_exact_deadline(tls, expected_bytes, deadline_ms))"),
        "std/tls.aic ByteStream exact reads must delegate TLS branch to tls exact reads"
    );
    assert!(
        source.contains("Tcp(tcp) => byte_stream_map_net(tcp_stream_recv_framed_deadline(tcp, max_frame_bytes, deadline_ms))"),
        "std/tls.aic ByteStream framed reads must delegate TCP branch to std.net framed reads"
    );
    assert!(
        source.contains("Tls(tls) => byte_stream_map_tls(tls_recv_framed_deadline(tls, max_frame_bytes, deadline_ms))"),
        "std/tls.aic ByteStream framed reads must delegate TLS branch to tls framed reads"
    );
}

#[test]
fn unit_tls_policy_manifest_matches_runtime_defaults() {
    let manifest_text = fs::read_to_string("docs/security-ops/tls-policy.v1.json")
        .expect("read docs/security-ops/tls-policy.v1.json");
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest_text).expect("parse tls policy manifest json");

    assert_eq!(
        manifest.get("schema_version").and_then(|v| v.as_i64()),
        Some(1),
        "tls policy schema_version must be pinned to 1"
    );
    assert_eq!(
        manifest
            .get("defaults")
            .and_then(|v| v.get("verify_server"))
            .and_then(|v| v.as_bool()),
        Some(true),
        "tls policy default verify_server must stay secure-by-default"
    );
    assert_eq!(
        manifest
            .get("defaults")
            .and_then(|v| v.get("min_protocol"))
            .and_then(|v| v.as_str()),
        Some("TLS1.2"),
        "tls policy default minimum protocol must remain TLS1.2"
    );
    assert!(
        manifest_text.contains("\"AIC_TLS_POLICY_UNSAFE\""),
        "tls policy manifest must include unsafe override audit tag"
    );

    let runtime_dir = "src/codegen/runtime";
    let mut part_paths = fs::read_dir(runtime_dir)
        .expect("read src/codegen/runtime")
        .map(|entry| entry.expect("runtime dir entry").path())
        .collect::<Vec<_>>();
    part_paths.sort();
    let mut runtime_source = String::new();
    for part in part_paths {
        runtime_source.push_str(
            &fs::read_to_string(&part)
                .unwrap_or_else(|_| panic!("read runtime source part {}", part.display())),
        );
    }
    assert!(
        runtime_source.contains("AIC_TLS_POLICY_UNSAFE verify_server=false disables certificate and hostname validation"),
        "runtime must emit explicit audit warning when TLS verification is disabled"
    );
}

#[test]
fn unit_secure_error_contract_module_and_manifest_are_in_sync() {
    let source = fs::read_to_string("std/secure_errors.aic").expect("read std/secure_errors.aic");
    assert!(
        source.contains("struct SecureErrorInfo"),
        "std/secure_errors.aic must expose unified secure error info struct"
    );
    assert!(
        source.contains("fn buffer_error_info(err: BufferError) -> SecureErrorInfo"),
        "std/secure_errors.aic must map buffer errors"
    );
    assert!(
        source.contains("fn crypto_error_info(err: CryptoError) -> SecureErrorInfo"),
        "std/secure_errors.aic must map crypto errors"
    );
    assert!(
        source.contains("fn tls_error_info(err: TlsError) -> SecureErrorInfo"),
        "std/secure_errors.aic must map tls errors"
    );
    assert!(
        source.contains("fn pool_error_info(err: PoolErrorContract) -> SecureErrorInfo"),
        "std/secure_errors.aic must map pool contract errors"
    );
    assert!(
        source
            .contains("Timeout => secure_error_info(\"tls\", \"TLS_TIMEOUT\", \"timeout\", true)"),
        "std/secure_errors.aic must map TLS timeout to TLS_TIMEOUT contract code"
    );

    let manifest_text = fs::read_to_string("docs/errors/secure-networking-error-contract.v1.json")
        .expect("read docs/errors/secure-networking-error-contract.v1.json");
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest_text).expect("parse secure networking error contract json");
    assert_eq!(
        manifest.get("schema_version").and_then(|v| v.as_i64()),
        Some(1),
        "secure networking error contract schema_version must be pinned to 1"
    );
    assert_eq!(
        manifest
            .get("modules")
            .and_then(|v| v.get("tls"))
            .and_then(|v| v.get("TLS_PROTOCOL_ERROR"))
            .and_then(|v| v.get("category"))
            .and_then(|v| v.as_str()),
        Some("protocol"),
        "TLS_PROTOCOL_ERROR category must stay protocol"
    );
    assert_eq!(
        manifest
            .get("modules")
            .and_then(|v| v.get("tls"))
            .and_then(|v| v.get("TLS_TIMEOUT"))
            .and_then(|v| v.get("category"))
            .and_then(|v| v.as_str()),
        Some("timeout"),
        "TLS_TIMEOUT category must stay timeout"
    );
}

#[test]
fn unit_tls_timeout_is_typed_across_std_runtime_and_docs() {
    let tls_source = fs::read_to_string("std/tls.aic").expect("read std/tls.aic");
    assert!(
        tls_source.contains("Timeout,"),
        "std/tls.aic must expose Timeout in TlsError variants"
    );
    assert!(
        tls_source.contains("Cancelled,"),
        "std/tls.aic must expose Cancelled in TlsError variants"
    );

    let runtime_source =
        fs::read_to_string("src/codegen/runtime/part04.c").expect("read runtime part04");
    assert!(
        runtime_source.contains("if (net_error == 4) {\n        return 8;\n    }"),
        "runtime TLS net->TLS mapping must map NetError::Timeout to TlsError::Timeout"
    );
    assert!(
        !runtime_source.contains("has no Timeout variant"),
        "runtime must not carry stale comments that map TLS timeout to Io"
    );
    assert!(
        runtime_source.contains("if (net_error == 9) {\n        return 9;\n    }"),
        "runtime TLS net->TLS mapping must preserve typed cancelled status codes"
    );
    assert!(
        runtime_source.contains("aic_rt_net_async_finish_locked(op, 9,")
            && runtime_source.contains("op->err_code = 9;"),
        "runtime async cancel paths must surface typed cancelled status for both net and tls"
    );

    let io_api =
        fs::read_to_string("docs/io-api-reference.md").expect("read docs/io-api-reference.md");
    let tls_api = fs::read_to_string("docs/std-api/tls.md").expect("read docs/std-api/tls.md");
    let async_runtime =
        fs::read_to_string("docs/async-event-loop.md").expect("read docs/async-event-loop.md");
    assert!(
        io_api.contains("TlsError::Timeout"),
        "io-api-reference must document typed TLS timeout behavior"
    );
    assert!(
        io_api.contains("NetError::Cancelled") && io_api.contains("TlsError::Cancelled"),
        "io-api-reference must document typed async cancellation behavior for net and tls"
    );
    assert!(
        tls_api.contains("TlsError::Timeout"),
        "std TLS API docs must document typed TLS timeout behavior"
    );
    assert!(
        tls_api.contains("TlsError::Cancelled"),
        "std TLS API docs must document typed TLS cancellation behavior"
    );
    assert!(
        async_runtime.contains("TlsError::Timeout"),
        "async-event-loop docs must document typed TLS async wait timeout behavior"
    );
    assert!(
        async_runtime.contains("NetError::Cancelled")
            && async_runtime.contains("TlsError::Cancelled"),
        "async-event-loop docs must distinguish cancelled outcomes from peer-close outcomes"
    );
}

#[test]
fn unit_io_docs_bytes_first_signatures_match_std_net_contract() {
    let io_api =
        fs::read_to_string("docs/io-api-reference.md").expect("read docs/io-api-reference.md");
    let net_runtime = fs::read_to_string("docs/io-runtime/net-time-rand.md")
        .expect("read docs/io-runtime/net-time-rand.md");
    let async_runtime =
        fs::read_to_string("docs/async-event-loop.md").expect("read docs/async-event-loop.md");
    let lifecycle = fs::read_to_string("docs/io-runtime/lifecycle-playbook.md")
        .expect("read docs/io-runtime/lifecycle-playbook.md");

    for (name, doc) in [
        ("io-api-reference", &io_api),
        ("net-time-rand", &net_runtime),
    ] {
        assert!(
            doc.contains("payload: Bytes"),
            "{name} must document UdpPacket payload as Bytes"
        );
        assert!(
            doc.contains(
                "fn tcp_send(stream: TcpStream, payload: Bytes) -> Result[Int, NetError] effects { net }"
            ),
            "{name} must document bytes-first tcp_send signature"
        );
        assert!(
            doc.contains("fn tcp_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net }"),
            "{name} must document bytes-first tcp_recv signature"
        );
        assert!(
            doc.contains("fn udp_send_to(socket: UdpSocket, addr: String, payload: Bytes) -> Result[Int, NetError] effects { net }"),
            "{name} must document bytes-first udp_send_to signature"
        );
        assert!(
            doc.contains(
                "fn dns_lookup_all(host: String) -> Result[Vec[String], NetError] effects { net }"
            ),
            "{name} must document dns_lookup_all signature"
        );
        assert!(
            doc.contains("fn tcp_set_nodelay(stream: TcpStream, enabled: Bool) -> Result[Bool, NetError] effects { net }"),
            "{name} must document tcp_set_nodelay signature"
        );
        assert!(
            doc.contains("fn tcp_set_keepalive(stream: TcpStream, enabled: Bool) -> Result[Bool, NetError] effects { net }"),
            "{name} must document tcp_set_keepalive signature"
        );
        assert!(
            doc.contains("fn tcp_set_send_buffer_size(stream: TcpStream, size_bytes: Int) -> Result[Bool, NetError] effects { net }"),
            "{name} must document tcp_set_send_buffer_size signature"
        );
        assert!(
            doc.contains(
                "fn tcp_get_send_buffer_size(stream: TcpStream) -> Result[Int, NetError] effects { net }"
            ),
            "{name} must document tcp_get_send_buffer_size signature"
        );
        assert!(
            doc.contains("fn async_cancel_int(op: AsyncIntOp) -> Result[Bool, NetError] effects { net, concurrency }"),
            "{name} must document async_cancel_int signature"
        );
        assert!(
            doc.contains("fn async_poll_int(op: AsyncIntOp) -> Result[Option[Int], NetError] effects { net, concurrency }"),
            "{name} must document async_poll_int signature"
        );
        assert!(
            doc.contains("fn async_wait_any_int(op1: AsyncIntOp, op2: AsyncIntOp, timeout_ms: Int) -> Result[AsyncIntSelection, NetError] effects { net, concurrency, time }"),
            "{name} must document async_wait_any_int signature"
        );
        assert!(
            doc.contains("fn async_wait_many_int(ops: Vec[AsyncIntOp], timeout_ms: Int) -> Result[AsyncIntSelection, NetError] effects { net, concurrency, time }"),
            "{name} must document async_wait_many_int signature"
        );
        assert!(
            doc.contains("fn async_wait_many_string(ops: Vec[AsyncStringOp], timeout_ms: Int) -> Result[AsyncStringSelection, NetError] effects { net, concurrency, time }"),
            "{name} must document async_wait_many_string signature"
        );
        assert!(
            doc.contains("fn async_runtime_pressure() -> Result[AsyncRuntimePressure, NetError] effects { net, concurrency }"),
            "{name} must document async_runtime_pressure signature"
        );
        assert!(
            doc.contains(
                "fn tcp_stream_frame_len_be_u32(header: Bytes) -> Result[FrameLengthU32, NetError]"
            ),
            "{name} must document fixed-width frame parser wrapper"
        );
        assert!(
            doc.contains("fn async_runtime_pressure_u32() -> Result[AsyncRuntimePressureU32, NetError] effects { net, concurrency }"),
            "{name} must document fixed-width async pressure wrapper"
        );
        assert!(
            !doc.contains("fn tcp_send(stream: TcpStream, payload: String) -> Result[Int, NetError] effects { net }"),
            "{name} still documents stale string tcp_send signature"
        );
        assert!(
            !doc.contains("fn tcp_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[String, NetError] effects { net }"),
            "{name} still documents stale string tcp_recv signature"
        );
        assert!(
            !doc.contains("fn udp_send_to(socket: UdpSocket, addr: String, payload: String) -> Result[Int, NetError] effects { net }"),
            "{name} still documents stale string udp_send_to signature"
        );
    }

    assert!(
        async_runtime.contains("async_wait_string(op, timeout_ms) -> Result[Bytes, NetError]"),
        "async runtime docs must use bytes-first async_wait_string signature"
    );
    assert!(
        async_runtime.contains("async_cancel_int(op) -> Result[Bool, NetError]"),
        "async runtime docs must include async_cancel_int lifecycle helper"
    );
    assert!(
        async_runtime.contains("async_poll_int(op) -> Result[Option[Int], NetError]"),
        "async runtime docs must include async_poll_int lifecycle helper"
    );
    assert!(
        async_runtime.contains(
            "async_wait_any_int(op1, op2, timeout_ms) -> Result[AsyncIntSelection, NetError]"
        ),
        "async runtime docs must include async_wait_any_int helper"
    );
    assert!(
        async_runtime.contains(
            "async_wait_many_int(ops, timeout_ms) -> Result[AsyncIntSelection, NetError]"
        ),
        "async runtime docs must include async_wait_many_int helper"
    );
    assert!(
        async_runtime.contains(
            "async_wait_many_string(ops, timeout_ms) -> Result[AsyncStringSelection, NetError]"
        ),
        "async runtime docs must include async_wait_many_string helper"
    );
    assert!(
        async_runtime
            .contains("async_runtime_pressure() -> Result[AsyncRuntimePressure, NetError]"),
        "async runtime docs must include async_runtime_pressure helper"
    );
    assert!(
        !async_runtime.contains("async_wait_string(op, timeout_ms) -> Result[String, NetError]"),
        "async runtime docs still document stale string async_wait_string signature"
    );
    assert!(
        io_api.contains("fn tcp_set_keepalive_idle_secs_u32(stream: TcpStream, idle_secs: UInt32) -> Result[Bool, NetError] effects { net }"),
        "io-api-reference must document fixed-width keepalive idle setter"
    );
    assert!(
        io_api.contains("fn tcp_get_keepalive_idle_secs_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }"),
        "io-api-reference must document fixed-width keepalive idle getter"
    );
    assert!(
        io_api.contains("fn tcp_set_keepalive_interval_secs_u32(stream: TcpStream, interval_secs: UInt32) -> Result[Bool, NetError] effects { net }"),
        "io-api-reference must document fixed-width keepalive interval setter"
    );
    assert!(
        io_api.contains("fn tcp_get_keepalive_interval_secs_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }"),
        "io-api-reference must document fixed-width keepalive interval getter"
    );
    assert!(
        io_api.contains("fn tcp_set_keepalive_count_u32(stream: TcpStream, probe_count: UInt32) -> Result[Bool, NetError] effects { net }"),
        "io-api-reference must document fixed-width keepalive count setter"
    );
    assert!(
        io_api.contains("fn tcp_get_keepalive_count_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }"),
        "io-api-reference must document fixed-width keepalive count getter"
    );
    assert!(
        io_api.contains("fn tcp_get_send_buffer_size_u32(stream: TcpStream) -> Result[ByteCountU32, NetError] effects { net }"),
        "io-api-reference must document fixed-width send-buffer getter"
    );
    assert!(
        io_api.contains("fn tcp_get_recv_buffer_size_u32(stream: TcpStream) -> Result[ByteCountU32, NetError] effects { net }"),
        "io-api-reference must document fixed-width recv-buffer getter"
    );
    assert!(
        io_api.contains("fn tcp_stream_set_keepalive_idle_secs_u32(stream: TcpStream, idle_secs: UInt32) -> Result[Bool, NetError] effects { net }"),
        "io-api-reference must document fixed-width stream keepalive idle setter"
    );
    assert!(
        io_api.contains("fn tcp_stream_get_keepalive_idle_secs_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }"),
        "io-api-reference must document fixed-width stream keepalive idle getter"
    );
    assert!(
        io_api.contains("fn tcp_stream_set_keepalive_interval_secs_u32(stream: TcpStream, interval_secs: UInt32) -> Result[Bool, NetError] effects { net }"),
        "io-api-reference must document fixed-width stream keepalive interval setter"
    );
    assert!(
        io_api.contains("fn tcp_stream_get_keepalive_interval_secs_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }"),
        "io-api-reference must document fixed-width stream keepalive interval getter"
    );
    assert!(
        io_api.contains("fn tcp_stream_set_keepalive_count_u32(stream: TcpStream, probe_count: UInt32) -> Result[Bool, NetError] effects { net }"),
        "io-api-reference must document fixed-width stream keepalive count setter"
    );
    assert!(
        io_api.contains("fn tcp_stream_get_keepalive_count_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }"),
        "io-api-reference must document fixed-width stream keepalive count getter"
    );
    assert!(
        io_api.contains("fn tcp_stream_get_send_buffer_size_u32(stream: TcpStream) -> Result[ByteCountU32, NetError] effects { net }"),
        "io-api-reference must document fixed-width stream send-buffer getter"
    );
    assert!(
        io_api.contains("fn tcp_stream_get_recv_buffer_size_u32(stream: TcpStream) -> Result[ByteCountU32, NetError] effects { net }"),
        "io-api-reference must document fixed-width stream recv-buffer getter"
    );

    assert!(
        lifecycle.contains("Timeout => Bytes { data: \"\" }"),
        "lifecycle network timeout template must use Bytes fallback values"
    );
    assert!(
        io_api.contains("examples/io/async_lifecycle_controls.aic"),
        "io api reference must include async lifecycle controls example"
    );
    assert!(
        io_api.contains("docs/io-fixed-width-taxonomy-wave2.md"),
        "io api reference must link the fixed-width scalar taxonomy artifact"
    );
    assert!(
        async_runtime.contains("examples/io/async_lifecycle_controls.aic"),
        "async runtime docs must include async lifecycle controls example coverage"
    );
}

#[test]
fn unit_tls_docs_include_async_submit_wait_bytes_contract() {
    let io_api =
        fs::read_to_string("docs/io-api-reference.md").expect("read docs/io-api-reference.md");
    let tls_api = fs::read_to_string("docs/std-api/tls.md").expect("read docs/std-api/tls.md");
    let async_runtime =
        fs::read_to_string("docs/async-event-loop.md").expect("read docs/async-event-loop.md");

    for (name, doc) in [("io-api-reference", &io_api), ("std-api-tls", &tls_api)] {
        assert!(
            doc.contains("type TlsVersionCode = UInt8;"),
            "{name} must document bounded TLS version code alias"
        );
        assert!(
            doc.contains(
                "struct TlsAsyncIntSelectionU32 {\n    index: UInt32,\n    value: TlsByteCountU32,\n}"
            ),
            "{name} must document fixed-width TLS int selection with unsigned index and value"
        );
        assert!(
            doc.contains("fn tls_async_send_submit(stream: TlsStream, data: Bytes, timeout_ms: Int) -> Result[AsyncIntOp, TlsError] effects { net, concurrency }"),
            "{name} must document tls_async_send_submit bytes-first signature"
        );
        assert!(
            doc.contains("fn tls_async_recv_submit(stream: TlsStream, max_bytes: Int, timeout_ms: Int) -> Result[AsyncStringOp, TlsError] effects { net, concurrency }"),
            "{name} must document tls_async_recv_submit signature"
        );
        assert!(
            doc.contains("fn tls_async_wait_string(op: AsyncStringOp, timeout_ms: Int) -> Result[Bytes, TlsError] effects { net, concurrency }"),
            "{name} must document tls_async_wait_string bytes-first signature"
        );
        assert!(
            doc.contains(
                "fn tls_async_shutdown() -> Result[Bool, TlsError] effects { net, concurrency }"
            ),
            "{name} must document tls_async_shutdown signature"
        );
        assert!(
            doc.contains("fn tls_async_cancel_int(op: AsyncIntOp) -> Result[Bool, TlsError] effects { net, concurrency }"),
            "{name} must document tls_async_cancel_int signature"
        );
        assert!(
            doc.contains("fn tls_async_poll_int(op: AsyncIntOp) -> Result[Option[Int], TlsError] effects { net, concurrency }"),
            "{name} must document tls_async_poll_int signature"
        );
        assert!(
            doc.contains("fn tls_async_wait_any_int(op1: AsyncIntOp, op2: AsyncIntOp, timeout_ms: Int) -> Result[TlsAsyncIntSelection, TlsError] effects { net, concurrency, time }"),
            "{name} must document tls_async_wait_any_int signature"
        );
        assert!(
            doc.contains("fn tls_async_wait_many_int(ops: Vec[AsyncIntOp], timeout_ms: Int) -> Result[TlsAsyncIntSelection, TlsError] effects { net, concurrency, time }"),
            "{name} must document tls_async_wait_many_int signature"
        );
        assert!(
            doc.contains("fn tls_async_wait_many_string(ops: Vec[AsyncStringOp], timeout_ms: Int) -> Result[TlsAsyncStringSelection, TlsError] effects { net, concurrency, time }"),
            "{name} must document tls_async_wait_many_string signature"
        );
        assert!(
            doc.contains("fn tls_async_runtime_pressure() -> Result[AsyncRuntimePressure, TlsError] effects { net, concurrency }"),
            "{name} must document tls_async_runtime_pressure signature"
        );
        assert!(
            doc.contains(
                "fn tls_frame_len_be_u32(header: Bytes) -> Result[TlsFrameLengthU32, TlsError]"
            ),
            "{name} must document fixed-width tls frame parser wrapper"
        );
        assert!(
            doc.contains("fn tls_async_runtime_pressure_u32() -> Result[AsyncRuntimePressureU32, TlsError] effects { net, concurrency }"),
            "{name} must document fixed-width tls async pressure wrapper"
        );
        assert!(
            doc.contains("fn tls_version_to_code(version: TlsVersion) -> TlsVersionCode"),
            "{name} must document enum-to-code TLS version helper"
        );
        assert!(
            doc.contains(
                "fn tls_version_from_code(code: TlsVersionCode) -> Result[TlsVersion, TlsError]"
            ),
            "{name} must document code-to-enum TLS version helper"
        );
        assert!(
            doc.contains("fn tls_version_code(stream: TlsStream) -> Result[TlsVersionCode, TlsError] effects { net }"),
            "{name} must document bounded TLS version code helper"
        );
        assert!(
            !doc.contains("fn tls_async_wait_string(op: AsyncStringOp, timeout_ms: Int) -> Result[String, TlsError] effects { net, concurrency }"),
            "{name} still documents stale string tls_async_wait_string signature"
        );
    }

    assert!(
        async_runtime.contains(
            "tls_async_send_submit(stream, data, timeout_ms) -> Result[AsyncIntOp, TlsError]"
        ),
        "async runtime docs must include tls_async_send_submit"
    );
    assert!(
        async_runtime.contains("tls_async_wait_string(op, timeout_ms) -> Result[Bytes, TlsError]"),
        "async runtime docs must include bytes-first tls_async_wait_string"
    );
    assert!(
        async_runtime.contains("tls_async_cancel_int(op) -> Result[Bool, TlsError]"),
        "async runtime docs must include tls_async_cancel_int lifecycle helper"
    );
    assert!(
        async_runtime.contains("tls_async_poll_int(op) -> Result[Option[Int], TlsError]"),
        "async runtime docs must include tls_async_poll_int lifecycle helper"
    );
    assert!(
        async_runtime.contains("tls_async_wait_any_int(op1, op2, timeout_ms) -> Result[TlsAsyncIntSelection, TlsError]"),
        "async runtime docs must include tls_async_wait_any_int helper"
    );
    assert!(
        async_runtime.contains(
            "tls_async_wait_many_int(ops, timeout_ms) -> Result[TlsAsyncIntSelection, TlsError]"
        ),
        "async runtime docs must include tls_async_wait_many_int helper"
    );
    assert!(
        async_runtime.contains(
            "tls_async_wait_many_string(ops, timeout_ms) -> Result[TlsAsyncStringSelection, TlsError]"
        ),
        "async runtime docs must include tls_async_wait_many_string helper"
    );
    assert!(
        async_runtime
            .contains("tls_async_runtime_pressure() -> Result[AsyncRuntimePressure, TlsError]"),
        "async runtime docs must include tls_async_runtime_pressure helper"
    );
    assert!(
        io_api.contains("examples/io/tls_async_submit_wait.aic"),
        "io api reference must include the runnable tls async submit/wait example"
    );
    assert!(
        io_api.contains("docs/io-fixed-width-taxonomy-wave2.md"),
        "io api reference must link fixed-width scalar taxonomy artifact"
    );
    assert!(
        tls_api.contains("examples/io/tls_async_submit_wait.aic"),
        "std tls docs must include the runnable tls async submit/wait example"
    );
    assert!(
        tls_api.contains("docs/io-fixed-width-taxonomy-wave2.md"),
        "std tls docs must link fixed-width scalar taxonomy artifact"
    );
    assert!(
        async_runtime.contains("examples/io/tls_async_submit_wait.aic"),
        "async runtime docs must include tls async submit/wait example coverage"
    );
}

#[test]
fn unit_tls_async_pressure_docs_match_slot_backed_runtime_contract() {
    let readme = fs::read_to_string("README.md").expect("read README.md");
    let async_runtime =
        fs::read_to_string("docs/async-event-loop.md").expect("read docs/async-event-loop.md");
    let io_api =
        fs::read_to_string("docs/io-api-reference.md").expect("read docs/io-api-reference.md");
    let tls_api = fs::read_to_string("docs/std-api/tls.md").expect("read docs/std-api/tls.md");
    let rest_guide = fs::read_to_string("docs/ai-agent-rest-guide.md")
        .expect("read docs/ai-agent-rest-guide.md");
    let io_runtime =
        fs::read_to_string("docs/io-runtime/README.md").expect("read docs/io-runtime/README.md");

    assert!(
        readme.contains("| `std.tls` async submit/wait lifecycle | Supported |"),
        "README support matrix must mark TLS async lifecycle as supported"
    );
    assert!(
        async_runtime
            .contains("| `std.tls` async submit/wait/cancel/poll/wait-many/shutdown | Supported |"),
        "async runtime matrix must mark TLS async lifecycle as supported"
    );
    assert!(
        rest_guide.contains("| TLS async reactor APIs (`tls_async_*`) | Supported |"),
        "REST guide matrix must mark TLS async APIs as supported"
    );
    assert!(
        !async_runtime.contains(
            "`tls_async_runtime_pressure` currently reports `queue_depth = 0` and `queue_limit = 0`"
        ),
        "async-event-loop must not describe TLS pressure as fixed zero placeholders"
    );
    assert!(
        !io_api.contains("queue_depth` and `queue_limit` are `0` on current TLS backend"),
        "io-api-reference must not describe TLS pressure as fixed zero placeholders"
    );
    assert!(
        !tls_api.contains("`queue_depth`/`queue_limit` are `0` on current TLS backend"),
        "std TLS API docs must not describe TLS pressure as fixed zero placeholders"
    );
    assert!(
        !io_runtime.contains(
            "async TLS pressure reporting is still partial (`queue_depth = 0`, `queue_limit = 0`)"
        ),
        "io runtime README must not describe TLS pressure as fixed zero placeholders"
    );
    assert!(
        async_runtime.contains("occupied-slot pressure")
            && async_runtime.contains("queue_depth` mirrors occupied TLS async slots")
            && async_runtime.contains("queue_limit` mirrors the configured TLS async slot limit"),
        "async runtime docs must describe TLS pressure as slot-backed capacity"
    );
    assert!(
        io_api.contains("`queue_depth` mirrors occupied TLS async slots")
            && io_api.contains("`queue_limit` mirrors the configured TLS async slot limit"),
        "io api reference must describe TLS pressure as slot-backed capacity"
    );
    assert!(
        tls_api.contains("`queue_depth` mirrors occupied TLS async slots")
            && tls_api.contains("`queue_limit` mirrors the configured TLS async slot limit"),
        "std TLS API docs must describe TLS pressure as slot-backed capacity"
    );
}

#[test]
fn unit_windows_std_net_support_contract_is_consistent_across_docs() {
    let readme = fs::read_to_string("README.md").expect("read README.md");
    let io_api =
        fs::read_to_string("docs/io-api-reference.md").expect("read docs/io-api-reference.md");
    let io_runtime =
        fs::read_to_string("docs/io-runtime/README.md").expect("read docs/io-runtime/README.md");
    let net_runtime = fs::read_to_string("docs/io-runtime/net-time-rand.md")
        .expect("read docs/io-runtime/net-time-rand.md");
    let async_runtime =
        fs::read_to_string("docs/async-event-loop.md").expect("read docs/async-event-loop.md");
    let io_agent =
        fs::read_to_string("docs/io-agent-guide.md").expect("read docs/io-agent-guide.md");
    let rest_guide = fs::read_to_string("docs/ai-agent-rest-guide.md")
        .expect("read docs/ai-agent-rest-guide.md");
    let io_migration =
        fs::read_to_string("docs/io-migration.md").expect("read docs/io-migration.md");
    let boundary = fs::read_to_string("docs/prod-readiness/service-and-p2p-capability-boundary.md")
        .expect("read docs/prod-readiness/service-and-p2p-capability-boundary.md");
    let ci = fs::read_to_string(".github/workflows/ci.yml").expect("read .github/workflows/ci.yml");

    let blanket_claim = "returns `NetError::Io` for all `std.net` APIs";
    for (name, doc) in [
        ("README", &readme),
        ("io-api-reference", &io_api),
        ("io-runtime README", &io_runtime),
        ("net-time-rand", &net_runtime),
        ("async-event-loop", &async_runtime),
        ("io-agent-guide", &io_agent),
        ("ai-agent-rest-guide", &rest_guide),
        ("io-migration", &io_migration),
        ("service-and-p2p boundary", &boundary),
    ] {
        assert!(
            !doc.contains(blanket_claim),
            "{name} must not claim that all Windows std.net APIs collapse to NetError::Io"
        );
    }

    assert!(
        readme.contains("| Windows `std.net` substrate | Partial |")
            && readme.contains(
                "TCP loopback plus async accept/recv wait/cancel/shutdown client-transport paths"
            ),
        "README support matrix must summarize the current Windows std.net substrate contract"
    );
    assert!(
        io_api.contains("Windows `std.net` service-library contract:")
            && io_api.contains("TCP loopback (`tcp_listen`, `tcp_local_addr`, `tcp_connect`, `tcp_accept`, `tcp_send`, `tcp_recv`, `tcp_close`)")
            && io_api.contains("UDP/DNS/socket tuning/shutdown/peer-address helpers are implemented in the shared runtime backend, but are not yet covered by Windows CI smoke"),
        "io-api-reference must classify the Windows std.net substrate into supported and partial low-level capabilities"
    );
    assert!(
        io_runtime.contains("### Windows `std.net` Service-Library Contract")
            && io_runtime.contains("| TCP listen/connect/accept/send/recv/close | Supported |")
            && io_runtime.contains("| UDP bind/send/recv/close | Partial |")
            && io_runtime.contains("| DNS lookup/lookup_all/reverse | Partial |"),
        "io-runtime README must expose a Windows std.net contract matrix for service-library authors"
    );
    assert!(
        net_runtime.contains("Supported and Windows-smoke-backed: TCP loopback and async accept/recv wait/cancel/shutdown client-transport paths.")
            && net_runtime.contains("Partial on Windows: UDP/DNS/socket tuning/shutdown/peer-address helpers are implemented in the shared runtime backend, but are not yet covered by Windows CI smoke."),
        "net-time-rand docs must distinguish Windows-smoke-backed transport paths from partial low-level helpers"
    );
    assert!(
        async_runtime.contains("| Windows async runtime backend | Supported (client-runtime scope) |")
            && async_runtime.contains("TCP loopback plus async accept/recv wait/cancel/shutdown lifecycle")
            && async_runtime.contains("transport/runtime contract that service libraries build on"),
        "async runtime docs must scope Windows support to the low-level client/runtime transport subset"
    );
    assert!(
        io_agent.contains("smoke-backed `std.net` subset is TCP loopback plus async accept/recv wait/cancel/shutdown client-transport flows")
            && io_agent.contains("UDP, DNS, socket-tuning, peer-address, and shutdown-tuning helpers share the runtime backend but are not yet covered by Windows CI smoke"),
        "io-agent guide must tell library authors which Windows std.net paths are backed by coverage"
    );
    assert!(
        rest_guide.contains("TCP loopback plus async accept/recv wait/cancel/shutdown client-library transport flows")
            && rest_guide.contains("UDP/DNS/socket-tuning still lack Windows smoke coverage"),
        "REST guide must keep the Windows transport contract narrower than full REST-server coverage"
    );
    assert!(
        io_migration.contains("smoke-backed `std.net` subset")
            && io_migration.contains("keep typed fallback branches around UDP/DNS/socket-tuning paths"),
        "io migration guide must tell Windows-targeting libraries which std.net paths still need local validation"
    );
    assert!(
        boundary.contains("Issue `#393` resolves the documentation/support-contract side of this gap")
            && boundary.contains("supported and smoke-backed: TCP loopback plus async accept/recv wait/cancel/shutdown transport flows"),
        "production-readiness boundary doc must record the resolved Windows std.net support-contract gap"
    );
    assert!(
        ci.contains("cargo test --locked --test execution_tests exec_net_tcp_loopback_echo -- --exact")
            && ci.contains("cargo test --locked --test execution_tests exec_net_async_wait_negative_paths_are_stable -- --exact")
            && ci.contains("cargo test --locked --test e7_build_hermetic_tests build_windows_target_allows_net_effect_usage_without_e6007 -- --exact"),
        "Windows CI smoke must keep validating the supported std.net substrate"
    );
}

#[test]
fn unit_tls_async_support_contract_and_example_coverage_are_aligned() {
    let readme = fs::read_to_string("README.md").expect("read README.md");
    let async_runtime =
        fs::read_to_string("docs/async-event-loop.md").expect("read docs/async-event-loop.md");
    let io_runtime =
        fs::read_to_string("docs/io-runtime/README.md").expect("read docs/io-runtime/README.md");
    let io_agent =
        fs::read_to_string("docs/io-agent-guide.md").expect("read docs/io-agent-guide.md");
    let tls_api = fs::read_to_string("docs/std-api/tls.md").expect("read docs/std-api/tls.md");
    let example = fs::read_to_string("examples/io/tls_async_submit_wait.aic")
        .expect("read tls async example");
    let execution_tests =
        fs::read_to_string("tests/execution_tests.rs").expect("read tests/execution_tests.rs");
    let examples_ci =
        fs::read_to_string("scripts/ci/examples.sh").expect("read scripts/ci/examples.sh");
    let boundary = fs::read_to_string("docs/prod-readiness/service-and-p2p-capability-boundary.md")
        .expect("read docs/prod-readiness/service-and-p2p-capability-boundary.md");

    assert!(
        readme.contains(
            "builds compiled without TLS backend support return typed `TlsError::ProtocolError`"
        ),
        "README must document the explicit no-backend TLS fallback contract"
    );
    assert!(
        async_runtime.contains("OpenSSL-backed builds report slot-backed TLS async pressure")
            && async_runtime.contains("exec_tls_async_wait_selection_and_poll_paths_are_stable"),
        "async runtime docs must describe the supported TLS build constraint and lifecycle coverage"
    );
    assert!(
        !io_runtime.contains("std.tls` remains backend-dependent")
            && io_runtime.contains("`std.tls` is supported on builds that compile the OpenSSL-backed TLS runtime"),
        "io runtime README must replace the stale TLS backend-dependent caveat with an explicit support contract"
    );
    assert!(
        !io_agent.contains("async TLS APIs stay partial")
            && io_agent.contains("builds without TLS backend support return typed `TlsError::ProtocolError`"),
        "io agent guide must not describe TLS async support as partial once the support contract is explicit"
    );
    assert!(
        tls_api.contains("On builds without TLS backend support, async and sync `std.tls` APIs return `TlsError::ProtocolError`."),
        "std TLS API docs must document the typed no-backend fallback contract"
    );
    assert!(
        example.contains("tls_async_cancel_string(")
            && example.contains("tls_async_poll_string(")
            && example.contains("tls_async_wait_many_string(")
            && example.contains("tls_async_wait_any_int("),
        "TLS async example must exercise the lifecycle helper surface in CI"
    );
    assert!(
        execution_tests.contains("fn exec_tls_async_wait_selection_and_poll_paths_are_stable()"),
        "execution coverage must include the live TLS async poll/wait-any/wait-many lifecycle test"
    );
    assert!(
        examples_ci.contains("\"examples/io/tls_async_submit_wait.aic\"")
            && examples_ci
                .contains("expect_run_value \"examples/io/tls_async_submit_wait.aic\" \"42\""),
        "examples CI must keep the TLS async example in both check and run gates"
    );
    assert!(
        !boundary.contains("`#385` `[ASYNC-READY-T5] Complete TLS async runtime parity and production diagnostics`"),
        "production-readiness boundary doc must stop listing #385 as an open adjacent issue once implemented"
    );
}

#[test]
fn unit_concurrency_docs_include_fixed_width_capacity_and_index_wrappers() {
    let runtime_doc =
        fs::read_to_string("docs/io-concurrency-runtime.md").expect("read io concurrency runtime");
    let taxonomy = fs::read_to_string("docs/io-fixed-width-taxonomy-wave2.md")
        .expect("read fixed-width taxonomy wave-2 doc");

    assert!(
        runtime_doc.contains("type ConcurrencyHandleU32 = UInt32;"),
        "concurrency runtime docs must include fixed-width handle alias"
    );
    assert!(
        runtime_doc.contains("type ConcurrencyPayloadIdU32 = UInt32;"),
        "concurrency runtime docs must include fixed-width payload-id alias"
    );
    assert!(
        runtime_doc.contains("type ConcurrencyCountU32 = UInt32;"),
        "concurrency runtime docs must include fixed-width count alias"
    );
    assert!(
        runtime_doc.contains("enum GuardKind {"),
        "concurrency runtime docs must include typed guard-kind variants"
    );
    assert!(
        runtime_doc.contains("fn try_buffered_channel_u32[T](capacity: ConcurrencyCapacityU32) -> Result[(Sender[T], Receiver[T]), ConcurrencyError] effects { concurrency }"),
        "concurrency runtime docs must include fixed-width generic channel wrapper"
    );
    assert!(
        runtime_doc.contains("fn channel_int_u32(capacity: ConcurrencyCapacityU32) -> Result[IntChannel, ConcurrencyError] effects { concurrency }"),
        "concurrency runtime docs must include fixed-width int-channel wrapper"
    );
    assert!(
        runtime_doc.contains("fn select_any_u32[T](receivers: Vec[Receiver[T]], timeout_ms: Int) -> Result[(ConcurrencyIndexU32, T), ChannelError] effects { concurrency, env }"),
        "concurrency runtime docs must include fixed-width select-any wrapper"
    );
    assert!(
        runtime_doc.contains("fn arc_strong_count_u32[T](a: Arc[T])")
            && runtime_doc.contains("ConcurrencyCountU32"),
        "concurrency runtime docs must include typed arc_strong_count_u32 helper"
    );
    assert!(
        runtime_doc.contains("fn arc_strong_count[T](a: Arc[T]) -> Int effects { concurrency }"),
        "concurrency runtime docs must retain legacy Int arc_strong_count helper"
    );
    assert!(
        runtime_doc.contains("guard_kind: GuardKind"),
        "concurrency runtime docs must describe guard_kind using typed GuardKind"
    );
    assert!(
        runtime_doc.contains("docs/io-fixed-width-taxonomy-wave2.md"),
        "concurrency runtime docs must link taxonomy artifact"
    );
    assert!(
        taxonomy.contains("std.concurrent"),
        "taxonomy artifact must include std.concurrent mappings"
    );
    assert!(
        taxonomy.contains("std.concurrent.ConcurrencyHandleU32")
            && taxonomy.contains("std.concurrent.ConcurrencyPayloadIdU32")
            && taxonomy.contains("std.concurrent.ConcurrencyCountU32")
            && taxonomy.contains("std.concurrent.arc_strong_count_u32"),
        "taxonomy artifact must enumerate wave2 concurrency fixed-width choices"
    );
}

#[test]
fn unit_wave2a_size_integer_docs_and_ci_contracts_are_wired() {
    let spec_doc = fs::read_to_string("docs/spec.md").expect("read docs/spec.md");
    let type_doc = fs::read_to_string("docs/type-system.md").expect("read docs/type-system.md");
    let llvm_doc = fs::read_to_string("docs/llvm-backend.md").expect("read docs/llvm-backend.md");
    let migration_doc = fs::read_to_string("docs/fixed-width-primitives-migration.md")
        .expect("read docs/fixed-width-primitives-migration.md");
    let ci_script =
        fs::read_to_string("scripts/ci/examples.sh").expect("read scripts/ci/examples.sh");

    assert!(
        spec_doc.contains("`UInt` is an alias of `USize`")
            && spec_doc.contains("`ISize` and `USize` are pinned to 64-bit domains"),
        "spec must document wave2a size-family policy"
    );
    assert!(
        type_doc.contains("`UInt` aliases `USize`")
            && type_doc.contains("`UInt`/`USize` are treated as the same integer kind"),
        "type-system doc must document wave2a alias and operator policy"
    );
    assert!(
        llvm_doc.contains("`ISize` -> `i64`")
            && llvm_doc.contains("`USize` -> `i64`")
            && llvm_doc.contains("`UInt` -> `i64` (alias of `USize`)"),
        "llvm-backend doc must document wave2a lowering policy"
    );

    for rel in [
        "examples/core/isize_usize_uint.aic",
        "examples/core/isize_usize_conversions.aic",
    ] {
        assert!(
            migration_doc.contains(&format!("`{rel}`")),
            "migration guide must reference wave2a example contract path: {rel}"
        );
        assert!(
            ci_script.contains(&format!("\"{rel}\"")),
            "examples.sh must include wave2a candidate path: {rel}"
        );
    }

    assert!(
        ci_script.contains("wave2a_size_check_candidates")
            && ci_script.contains("wave2a_size_run_candidates")
            && ci_script.contains("wave2a_size_run_smoke")
            && ci_script.contains("for f in \"${wave2a_size_run_smoke[@]}\"; do"),
        "examples.sh must wire wave2a size integer smoke execution"
    );
}

#[test]
fn unit_extern_abi_docs_track_fixed_width_scalar_contract() {
    let types_doc =
        fs::read_to_string("docs/reference/types.md").expect("read docs/reference/types.md");
    let workflow_doc =
        fs::read_to_string("docs/package-workflow.md").expect("read docs/package-workflow.md");

    for (name, doc) in [
        ("docs/reference/types.md", &types_doc),
        ("docs/package-workflow.md", &workflow_doc),
    ] {
        assert!(
            doc.contains("`Int8`")
                && doc.contains("`UInt64`")
                && doc.contains("`Float`")
                && doc.contains("`Char`")
                && doc.contains("`String`")
                && doc.contains("`()`"),
            "{name} must document fixed-width extern scalar coverage"
        );
        assert!(
            !doc.contains("`Int`, `Bool`, and `()`"),
            "{name} still documents stale pre-fixed-width extern scalar coverage"
        );
    }
}

#[test]
fn unit_postgres_tls_scram_replay_contract_and_example_are_in_sync() {
    if !protocol_replay_tests_enabled() {
        return;
    }

    let source = fs::read_to_string("examples/io/postgres_tls_scram_reference.aic")
        .expect("read examples/io/postgres_tls_scram_reference.aic");
    let manifest_text = fs::read_to_string("docs/security-ops/postgres-tls-scram-replay.v1.json")
        .expect("read docs/security-ops/postgres-tls-scram-replay.v1.json");
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest_text).expect("parse postgres tls scram replay manifest");

    assert_eq!(
        manifest.get("schema_version").and_then(|v| v.as_i64()),
        Some(1),
        "postgres tls replay schema_version must be pinned to 1"
    );
    assert_eq!(
        manifest.get("deterministic").and_then(|v| v.as_bool()),
        Some(true),
        "postgres tls replay contract must stay deterministic"
    );
    assert_eq!(
        manifest.get("example").and_then(|v| v.as_str()),
        Some("examples/io/postgres_tls_scram_reference.aic"),
        "postgres tls replay contract must point at canonical example"
    );

    let scenarios = manifest
        .get("scenarios")
        .and_then(|v| v.as_array())
        .expect("scenarios array");
    assert_eq!(
        scenarios.len(),
        5,
        "postgres tls replay must define success + four negative scenarios"
    );

    let mut ids = BTreeSet::new();
    for scenario in scenarios {
        let id = scenario
            .get("id")
            .and_then(|v| v.as_str())
            .expect("scenario id");
        let expected_code = scenario
            .get("expected_code")
            .and_then(|v| v.as_str())
            .expect("expected_code");
        let expected_print_int = scenario
            .get("expected_print_int")
            .and_then(|v| v.as_i64())
            .expect("expected_print_int");
        ids.insert(id.to_string());
        assert!(
            source.contains(expected_code),
            "canonical replay example must encode typed failure `{expected_code}`"
        );
        assert!(
            expected_print_int > 0,
            "scenario `{id}` must define a non-zero deterministic score"
        );
    }

    assert!(
        ids.contains("success")
            && ids.contains("bad-cert")
            && ids.contains("auth-failure")
            && ids.contains("timeout")
            && ids.contains("pool-exhausted"),
        "replay contract must preserve required scenario ids"
    );
    assert!(
        source.contains("fn replay_suite_score() -> Int"),
        "canonical replay example must expose replay suite entrypoint"
    );
    assert!(
        source.contains("default_tls_config()")
            && source.contains("unsafe_insecure_tls_config(Some(\"db.internal\"))"),
        "canonical replay example must document both secure-default and unsafe-audit TLS paths"
    );
}

#[test]
fn unit_std_string_public_apis_delegate_to_runtime_intrinsics() {
    let string_source = fs::read_to_string("std/string.aic").expect("read std/string.aic");

    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "len",
        "aic_string_len_intrinsic",
        1,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "contains",
        "aic_string_contains_intrinsic",
        2,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "starts_with",
        "aic_string_starts_with_intrinsic",
        2,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "ends_with",
        "aic_string_ends_with_intrinsic",
        2,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "index_of",
        "aic_string_index_of_intrinsic",
        2,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "last_index_of",
        "aic_string_last_index_of_intrinsic",
        2,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "substring",
        "aic_string_substring_intrinsic",
        3,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "char_at",
        "aic_string_char_at_intrinsic",
        2,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "split",
        "aic_string_split_intrinsic",
        2,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "split_first",
        "aic_string_split_first_intrinsic",
        2,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "trim",
        "aic_string_trim_intrinsic",
        1,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "trim_start",
        "aic_string_trim_start_intrinsic",
        1,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "trim_end",
        "aic_string_trim_end_intrinsic",
        1,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "to_upper",
        "aic_string_to_upper_intrinsic",
        1,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "to_lower",
        "aic_string_to_lower_intrinsic",
        1,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "replace",
        "aic_string_replace_intrinsic",
        3,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "repeat",
        "aic_string_repeat_intrinsic",
        2,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "parse_int",
        "aic_string_parse_int_intrinsic",
        1,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "parse_float",
        "aic_string_parse_float_intrinsic",
        1,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "int_to_string",
        "aic_string_int_to_string_intrinsic",
        1,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "float_to_string",
        "aic_string_float_to_string_intrinsic",
        1,
    );
    for name in ["float_to_fixed", "float_to_precision"] {
        let intrinsic = format!("aic_string_{name}_intrinsic");
        assert_delegate_call(&string_source, "std/string.aic", name, &intrinsic, 2);
    }
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "bool_to_string",
        "aic_string_bool_to_string_intrinsic",
        1,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "is_valid_utf8",
        "aic_string_is_valid_utf8_intrinsic",
        1,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "is_ascii",
        "aic_string_is_ascii_intrinsic",
        1,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "bytes_to_string_lossy",
        "aic_string_bytes_to_string_lossy_intrinsic",
        1,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "join",
        "aic_string_join_intrinsic",
        2,
    );
    assert_delegate_call(
        &string_source,
        "std/string.aic",
        "format",
        "aic_string_format_intrinsic",
        2,
    );
}

#[test]
fn unit_std_numeric_public_apis_are_runtime_backed() {
    let source = fs::read_to_string("std/numeric.aic").expect("read std/numeric.aic");

    for type_name in ["struct BigInt", "struct BigUInt", "struct Decimal"] {
        assert!(
            source.contains(type_name),
            "std/numeric.aic must expose `{type_name}`"
        );
    }

    for intrinsic in [
        "aic_numeric_bigint_parse_intrinsic",
        "aic_numeric_bigint_add_intrinsic",
        "aic_numeric_bigint_sub_intrinsic",
        "aic_numeric_bigint_mul_intrinsic",
        "aic_numeric_bigint_div_intrinsic",
        "aic_numeric_biguint_parse_intrinsic",
        "aic_numeric_biguint_add_intrinsic",
        "aic_numeric_biguint_sub_intrinsic",
        "aic_numeric_biguint_mul_intrinsic",
        "aic_numeric_biguint_div_intrinsic",
        "aic_numeric_decimal_parse_intrinsic",
        "aic_numeric_decimal_add_intrinsic",
        "aic_numeric_decimal_sub_intrinsic",
        "aic_numeric_decimal_mul_intrinsic",
        "aic_numeric_decimal_div_intrinsic",
    ] {
        assert!(
            source.contains(&format!("fn {intrinsic}(")),
            "std/numeric.aic must declare `{intrinsic}`"
        );
    }

    for public_api in [
        "fn parse_big_int(text: String) -> Result[BigInt, String]",
        "fn big_int_add(lhs: BigInt, rhs: BigInt) -> Result[BigInt, String]",
        "fn big_int_sub(lhs: BigInt, rhs: BigInt) -> Result[BigInt, String]",
        "fn big_int_mul(lhs: BigInt, rhs: BigInt) -> Result[BigInt, String]",
        "fn big_int_div(lhs: BigInt, rhs: BigInt) -> Result[BigInt, String]",
        "fn parse_big_uint(text: String) -> Result[BigUInt, String]",
        "fn big_uint_add(lhs: BigUInt, rhs: BigUInt) -> Result[BigUInt, String]",
        "fn big_uint_sub(lhs: BigUInt, rhs: BigUInt) -> Result[BigUInt, String]",
        "fn big_uint_mul(lhs: BigUInt, rhs: BigUInt) -> Result[BigUInt, String]",
        "fn big_uint_div(lhs: BigUInt, rhs: BigUInt) -> Result[BigUInt, String]",
        "fn parse_decimal(text: String) -> Result[Decimal, String]",
        "fn decimal_add(lhs: Decimal, rhs: Decimal) -> Result[Decimal, String]",
        "fn decimal_sub(lhs: Decimal, rhs: Decimal) -> Result[Decimal, String]",
        "fn decimal_mul(lhs: Decimal, rhs: Decimal) -> Result[Decimal, String]",
        "fn decimal_div(lhs: Decimal, rhs: Decimal) -> Result[Decimal, String]",
    ] {
        assert!(
            source.contains(public_api),
            "std/numeric.aic missing public API `{public_api}`"
        );
    }

    for delegate_call in [
        "aic_numeric_bigint_parse_intrinsic(text)",
        "aic_numeric_bigint_add_intrinsic(lhs.value, rhs.value)",
        "aic_numeric_bigint_sub_intrinsic(lhs.value, rhs.value)",
        "aic_numeric_bigint_mul_intrinsic(lhs.value, rhs.value)",
        "aic_numeric_bigint_div_intrinsic(lhs.value, rhs.value)",
        "aic_numeric_biguint_parse_intrinsic(text)",
        "aic_numeric_biguint_add_intrinsic(lhs.value, rhs.value)",
        "aic_numeric_biguint_sub_intrinsic(lhs.value, rhs.value)",
        "aic_numeric_biguint_mul_intrinsic(lhs.value, rhs.value)",
        "aic_numeric_biguint_div_intrinsic(lhs.value, rhs.value)",
        "aic_numeric_decimal_parse_intrinsic(text)",
        "aic_numeric_decimal_add_intrinsic(lhs.value, rhs.value)",
        "aic_numeric_decimal_sub_intrinsic(lhs.value, rhs.value)",
        "aic_numeric_decimal_mul_intrinsic(lhs.value, rhs.value)",
        "aic_numeric_decimal_div_intrinsic(lhs.value, rhs.value)",
    ] {
        assert!(
            source.contains(delegate_call),
            "std/numeric.aic must delegate through `{delegate_call}`"
        );
    }
}

#[test]
fn unit_std_char_public_apis_delegate_to_runtime_intrinsics() {
    let char_source = fs::read_to_string("std/char.aic").expect("read std/char.aic");

    assert_delegate_call(
        &char_source,
        "std/char.aic",
        "is_digit",
        "aic_char_is_digit_intrinsic",
        1,
    );
    assert_delegate_call(
        &char_source,
        "std/char.aic",
        "is_alpha",
        "aic_char_is_alpha_intrinsic",
        1,
    );
    assert_delegate_call(
        &char_source,
        "std/char.aic",
        "is_whitespace",
        "aic_char_is_whitespace_intrinsic",
        1,
    );
    assert_delegate_call(
        &char_source,
        "std/char.aic",
        "char_to_int",
        "aic_char_to_int_intrinsic",
        1,
    );
    assert_delegate_call(
        &char_source,
        "std/char.aic",
        "int_to_char",
        "aic_char_int_to_char_intrinsic",
        1,
    );
    assert_delegate_call(
        &char_source,
        "std/char.aic",
        "chars",
        "aic_char_chars_intrinsic",
        1,
    );
    assert_delegate_call(
        &char_source,
        "std/char.aic",
        "from_chars",
        "aic_char_from_chars_intrinsic",
        1,
    );
}

#[test]
fn unit_std_math_public_apis_delegate_to_runtime_intrinsics() {
    let math_source = fs::read_to_string("std/math.aic").expect("read std/math.aic");

    assert_delegate_call(
        &math_source,
        "std/math.aic",
        "abs",
        "aic_math_abs_intrinsic",
        1,
    );
    assert_delegate_call(
        &math_source,
        "std/math.aic",
        "abs_float",
        "aic_math_abs_float_intrinsic",
        1,
    );
    assert_delegate_call(
        &math_source,
        "std/math.aic",
        "min",
        "aic_math_min_intrinsic",
        2,
    );
    assert_delegate_call(
        &math_source,
        "std/math.aic",
        "max",
        "aic_math_max_intrinsic",
        2,
    );
    assert_delegate_call(
        &math_source,
        "std/math.aic",
        "pow",
        "aic_math_pow_intrinsic",
        2,
    );
    assert_delegate_call(
        &math_source,
        "std/math.aic",
        "sqrt",
        "aic_math_sqrt_intrinsic",
        1,
    );
    assert_delegate_call(
        &math_source,
        "std/math.aic",
        "floor",
        "aic_math_floor_intrinsic",
        1,
    );
    assert_delegate_call(
        &math_source,
        "std/math.aic",
        "ceil",
        "aic_math_ceil_intrinsic",
        1,
    );
    assert_delegate_call(
        &math_source,
        "std/math.aic",
        "round",
        "aic_math_round_intrinsic",
        1,
    );
    assert_delegate_call(
        &math_source,
        "std/math.aic",
        "log",
        "aic_math_log_intrinsic",
        1,
    );
    assert_delegate_call(
        &math_source,
        "std/math.aic",
        "sin",
        "aic_math_sin_intrinsic",
        1,
    );
    assert_delegate_call(
        &math_source,
        "std/math.aic",
        "cos",
        "aic_math_cos_intrinsic",
        1,
    );
    let unary = [
        "tan",
        "asin",
        "acos",
        "atan",
        "sinh",
        "cosh",
        "tanh",
        "exp",
        "log10",
        "log2",
        "cbrt",
        "trunc",
        "floor_float",
        "ceil_float",
        "round_float",
    ];
    let binary = ["atan2", "hypot", "rem", "min_float", "max_float"];
    for (names, count) in [(&unary[..], 1), (&binary[..], 2)] {
        for name in names {
            let intrinsic = format!("aic_math_{name}_intrinsic");
            assert_delegate_call(&math_source, "std/math.aic", name, &intrinsic, count);
        }
    }
}

#[test]
fn unit_std_http_public_apis_delegate_to_runtime_intrinsics() {
    let http_source = fs::read_to_string("std/http.aic").expect("read std/http.aic");

    assert_delegate_call(
        &http_source,
        "std/http.aic",
        "parse_method",
        "aic_http_parse_method_intrinsic",
        1,
    );
    assert_delegate_call(
        &http_source,
        "std/http.aic",
        "method_name",
        "aic_http_method_name_intrinsic",
        1,
    );
    assert!(
        http_source.contains("fn status_reason(status: UInt16) -> Result[String, HttpError]"),
        "std/http.aic status_reason API must expose bounded UInt16 statuses"
    );
    assert_delegate_call(
        &http_source,
        "std/http.aic",
        "validate_header",
        "aic_http_validate_header_intrinsic",
        2,
    );
    assert_delegate_call(
        &http_source,
        "std/http.aic",
        "validate_target",
        "aic_http_validate_target_intrinsic",
        1,
    );
    assert_delegate_call(
        &http_source,
        "std/http.aic",
        "header",
        "aic_http_header_intrinsic",
        2,
    );
    assert_delegate_call(
        &http_source,
        "std/http.aic",
        "request",
        "aic_http_request_intrinsic",
        4,
    );
    assert!(
        http_source.contains(
            "fn response(status: UInt16, headers: Vec[HttpHeader], body: String) -> Result[HttpResponseView, HttpError]"
        ),
        "std/http.aic response API must expose bounded public response model"
    );
    assert!(
        http_source.contains("struct HttpResponseView {"),
        "std/http.aic must define bounded public response model"
    );
    assert!(
        http_source.contains("status: UInt16,"),
        "std/http.aic public response model must use UInt16 status codes"
    );
    assert!(
        http_source.contains("fn http_status_from_int(status: Int) -> Result[UInt16, HttpError]"),
        "std/http.aic must validate runtime Int status values"
    );
    assert!(
        http_source.contains("fn http_status_to_int(status: UInt16) -> Int"),
        "std/http.aic must expose UInt16->Int runtime status bridge"
    );
    assert!(
        http_source.contains("match status.checked_to_u16()"),
        "std/http.aic must enforce UInt16 status bounds"
    );
}

#[test]
fn unit_std_http_server_public_apis_delegate_to_runtime_intrinsics() {
    let source = fs::read_to_string("std/http_server.aic").expect("read std/http_server.aic");
    let async_doc =
        fs::read_to_string("docs/async-event-loop.md").expect("read docs/async-event-loop.md");
    let rest_doc = fs::read_to_string("docs/ai-agent-rest-guide.md")
        .expect("read docs/ai-agent-rest-guide.md");

    assert_delegate_call(
        &source,
        "std/http_server.aic",
        "listen",
        "aic_http_server_listen_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/http_server.aic",
        "accept",
        "aic_http_server_accept_intrinsic",
        2,
    );
    assert_delegate_call(
        &source,
        "std/http_server.aic",
        "read_request",
        "aic_http_server_read_request_intrinsic",
        3,
    );
    assert_delegate_call(
        &source,
        "std/http_server.aic",
        "write_response",
        "aic_http_server_write_response_intrinsic",
        2,
    );
    assert_delegate_call(&source, "std/http_server.aic", "close", "net.tcp_close", 1);
    assert!(
        source.contains("struct ResponseView {"),
        "std/http_server.aic must define bounded public response model"
    );
    assert!(
        source.contains("fn response(status: UInt16, headers: Map[String, String], body: String) -> ResponseView"),
        "std/http_server.aic response API must use bounded UInt16 statuses"
    );
    assert!(
        source.contains("fn text_response(status: UInt16, body: String) -> ResponseView"),
        "std/http_server.aic text_response API must use bounded UInt16 statuses"
    );
    assert!(
        source.contains("fn json_response(status: UInt16, body: String) -> ResponseView"),
        "std/http_server.aic json_response API must use bounded UInt16 statuses"
    );
    assert!(
        source.contains("fn error_response(status: UInt16, message: String) -> ResponseView"),
        "std/http_server.aic error_response API must use bounded UInt16 statuses"
    );
    assert!(
        source.contains("fn header(resp: ResponseView, name: String) -> Option[String]"),
        "std/http_server.aic header API must target bounded public responses"
    );
    assert!(
        source
            .contains("fn http_server_status_from_int(status: Int) -> Result[UInt16, ServerError]"),
        "std/http_server.aic must validate runtime Int status values"
    );
    assert!(
        source.contains("fn http_server_status_to_int(status: UInt16) -> Int"),
        "std/http_server.aic must expose UInt16->Int runtime status bridge"
    );
    assert!(
        source.contains("match status.checked_to_u16()"),
        "std/http_server.aic must enforce UInt16 status bounds"
    );
    assert_delegate_call(
        &source,
        "std/http_server.aic",
        "error_response",
        "text_response",
        2,
    );
    assert!(
        source.contains(
            "intrinsic fn aic_http_server_listen_intrinsic(addr: String) -> Result[Int, ServerError] effects { net };"
        ),
        "std/http_server.aic listen runtime binding must be declared as an intrinsic"
    );
    assert!(
        source.contains(
            "intrinsic fn aic_http_server_accept_intrinsic(listener: Int, timeout_ms: Int) -> Result[Int, ServerError] effects { net };"
        ),
        "std/http_server.aic accept runtime binding must be declared as an intrinsic"
    );
    assert!(
        source.contains(
            "intrinsic fn aic_http_server_read_request_intrinsic(conn: Int, max_bytes: Int, timeout_ms: Int) -> Result[Request, ServerError] effects { net };"
        ),
        "std/http_server.aic read_request runtime binding must be declared as an intrinsic"
    );
    assert!(
        source.contains(
            "intrinsic fn aic_http_server_wait_request_intrinsic(conn: Int, timeout_ms: Int) -> Result[Int, ServerError] effects { net };"
        ),
        "std/http_server.aic wait_request runtime binding must be declared as an intrinsic"
    );
    assert!(
        source.contains(
            "intrinsic fn aic_http_server_persistence_intrinsic(conn: Int) -> Result[Int, ServerError] effects { net };"
        ),
        "std/http_server.aic persistence runtime binding must be declared as an intrinsic"
    );
    assert!(
        source.contains(
            "intrinsic fn aic_http_server_async_read_request_intrinsic(conn: Int, max_bytes: Int, timeout_ms: Int) -> Result[Request, ServerError] effects { net };"
        ),
        "std/http_server.aic async_read_request runtime binding must be declared as an intrinsic"
    );
    assert!(
        source.contains(
            "intrinsic fn aic_http_server_write_response_intrinsic(conn: Int, response: Response) -> Result[Int, ServerError] effects { net };"
        ),
        "std/http_server.aic write_response runtime binding must be declared as an intrinsic"
    );
    assert!(
        source.contains(
            "intrinsic fn aic_http_server_async_write_response_intrinsic(conn: Int, response: Response) -> Result[Int, ServerError] effects { net };"
        ),
        "std/http_server.aic async_write_response runtime binding must be declared as an intrinsic"
    );
    assert!(
        source.contains(
            "fn async_accept_submit(listener: TcpListener, timeout_ms: Int) -> Result[AsyncAcceptOp, NetError] effects { net, concurrency } {\n    net.async_accept_submit(listener, timeout_ms)"
        ),
        "std/http_server.aic must expose async_accept_submit over the runtime-backed net async accept API"
    );
    assert!(
        source.contains(
            "fn async_accept_wait(op: AsyncAcceptOp, timeout_ms: Int) -> Result[TcpStream, NetError] effects { net, concurrency } {\n    net.async_wait_accept(op, timeout_ms)"
        ),
        "std/http_server.aic must expose async_accept_wait over the runtime-backed net async wait API"
    );
    assert!(
        source.contains(
            "fn async_accept(listener: TcpListener, timeout_ms: Int) -> Result[TcpStream, NetError] effects { net, concurrency }"
        ),
        "std/http_server.aic must expose async_accept convenience wrapper"
    );
    assert!(
        source.contains(
            "fn async_read_request(conn: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Request, ServerError] effects { net } {\n    aic_http_server_async_read_request_intrinsic(conn.handle, max_bytes, timeout_ms)"
        ),
        "std/http_server.aic must expose async_read_request over a dedicated native async runtime binding"
    );
    assert!(
        source.contains(
            "fn async_write_response(conn: TcpStream, response: ResponseView) -> Result[Int, ServerError] effects { net } {\n    aic_http_server_async_write_response_intrinsic(conn.handle, http_server_response_to_raw(response))"
        ),
        "std/http_server.aic must expose async_write_response over a dedicated native async runtime binding"
    );
    assert!(
        source.contains(
            "fn async_serve[effect E](\n    listener: TcpListener,\n    max_bytes: Int,\n    accept_timeout_ms: Int,\n    io_timeout_ms: Int,\n    handler: Fn(Request) -> ResponseView effects { panic, E },\n) -> Result[Int, ServerError] effects { net, concurrency, E } {\n    match net.async_accept(listener, accept_timeout_ms) {\n        Ok(conn) => async_serve_connection(conn, max_bytes, io_timeout_ms, handler),\n        Err(err) => Err(http_server_net_error_to_server_error(err)),\n    }"
        ),
        "std/http_server.aic must expose async_serve over the async accept path and map net failures into ServerError"
    );
    assert!(
        async_doc.contains("| Async HTTP-server API surface | Supported |")
            && async_doc.contains("request/response I/O now uses dedicated async runtime intrinsics"),
        "docs/async-event-loop.md must describe the async HTTP server surface as supported once request/response I/O is natively async"
    );
    assert!(
        rest_doc
            .contains("| Native async HTTP server APIs (`std.http_server.async_*`) | Supported |")
            && rest_doc
                .contains("request/response I/O now uses dedicated async runtime bindings"),
        "docs/ai-agent-rest-guide.md must mark native async HTTP server APIs as supported once request/response I/O is natively async"
    );
    assert!(
        rest_doc.contains("examples/io/http_server_async_api.aic"),
        "docs/ai-agent-rest-guide.md must reference the async HTTP server example"
    );
}

#[test]
fn unit_std_router_public_apis_delegate_to_runtime_intrinsics() {
    let source = fs::read_to_string("std/router.aic").expect("read std/router.aic");

    assert_delegate_call(
        &source,
        "std/router.aic",
        "new_router",
        "aic_router_new_intrinsic",
        0,
    );
    assert_delegate_call(
        &source,
        "std/router.aic",
        "add",
        "aic_router_add_intrinsic",
        4,
    );
    assert_delegate_call(
        &source,
        "std/router.aic",
        "match_route",
        "aic_router_match_intrinsic",
        3,
    );
}

#[test]
fn unit_std_time_public_apis_delegate_to_runtime_intrinsics() {
    let time_source = fs::read_to_string("std/time.aic").expect("read std/time.aic");

    assert_delegate_call(
        &time_source,
        "std/time.aic",
        "now_ms",
        "aic_time_now_ms_intrinsic",
        0,
    );
    assert_delegate_call(
        &time_source,
        "std/time.aic",
        "monotonic_ms",
        "aic_time_monotonic_ms_intrinsic",
        0,
    );
    assert_delegate_call(
        &time_source,
        "std/time.aic",
        "sleep_ms",
        "aic_time_sleep_ms_intrinsic",
        1,
    );
    assert_delegate_call(
        &time_source,
        "std/time.aic",
        "parse_rfc3339",
        "aic_time_parse_rfc3339_intrinsic",
        1,
    );
    assert_delegate_call(
        &time_source,
        "std/time.aic",
        "parse_iso8601",
        "aic_time_parse_iso8601_intrinsic",
        1,
    );
    assert_delegate_call(
        &time_source,
        "std/time.aic",
        "format_rfc3339",
        "aic_time_format_rfc3339_intrinsic",
        1,
    );
    assert_delegate_call(
        &time_source,
        "std/time.aic",
        "format_iso8601",
        "aic_time_format_iso8601_intrinsic",
        1,
    );
}

#[test]
fn unit_std_rand_public_apis_delegate_to_runtime_intrinsics() {
    let rand_source = fs::read_to_string("std/rand.aic").expect("read std/rand.aic");

    assert_delegate_call(
        &rand_source,
        "std/rand.aic",
        "seed",
        "aic_rand_seed_intrinsic",
        1,
    );
    assert_delegate_call(
        &rand_source,
        "std/rand.aic",
        "random_int",
        "aic_rand_int_intrinsic",
        0,
    );
    assert_delegate_call(
        &rand_source,
        "std/rand.aic",
        "random_range",
        "aic_rand_range_intrinsic",
        2,
    );
}

#[test]
fn unit_std_regex_public_apis_delegate_to_runtime_intrinsics() {
    let regex_source = fs::read_to_string("std/regex.aic").expect("read std/regex.aic");

    assert_delegate_call(
        &regex_source,
        "std/regex.aic",
        "compile_with_flags",
        "aic_regex_compile_intrinsic",
        2,
    );
    assert_delegate_call(
        &regex_source,
        "std/regex.aic",
        "is_match",
        "aic_regex_is_match_intrinsic",
        2,
    );
    assert_delegate_call(
        &regex_source,
        "std/regex.aic",
        "find",
        "aic_regex_find_intrinsic",
        2,
    );
    assert_delegate_call(
        &regex_source,
        "std/regex.aic",
        "captures",
        "aic_regex_captures_intrinsic",
        2,
    );
    assert_delegate_call(
        &regex_source,
        "std/regex.aic",
        "replace",
        "aic_regex_replace_intrinsic",
        3,
    );
}

#[test]
fn unit_std_json_public_apis_delegate_to_runtime_intrinsics() {
    let json_source = fs::read_to_string("std/json.aic").expect("read std/json.aic");

    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "parse",
        "aic_json_parse_intrinsic",
        1,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "stringify",
        "aic_json_stringify_intrinsic",
        1,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "encode_int",
        "aic_json_encode_int_intrinsic",
        1,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "encode_float",
        "aic_json_encode_float_intrinsic",
        1,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "encode_bool",
        "aic_json_encode_bool_intrinsic",
        1,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "encode_string",
        "aic_json_encode_string_intrinsic",
        1,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "encode_null",
        "aic_json_encode_null_intrinsic",
        0,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "decode_int",
        "aic_json_decode_int_intrinsic",
        1,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "decode_float",
        "aic_json_decode_float_intrinsic",
        1,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "decode_bool",
        "aic_json_decode_bool_intrinsic",
        1,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "decode_string",
        "aic_json_decode_string_intrinsic",
        1,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "object_empty",
        "aic_json_object_empty_intrinsic",
        0,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "object_set",
        "aic_json_object_set_intrinsic",
        3,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "object_get",
        "aic_json_object_get_intrinsic",
        2,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "object_keys",
        "aic_json_object_keys_intrinsic",
        1,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "kind",
        "aic_json_kind_intrinsic",
        1,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "encode",
        "aic_json_serde_encode_intrinsic",
        1,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "decode_with",
        "aic_json_serde_decode_intrinsic",
        2,
    );
    assert_delegate_call(
        &json_source,
        "std/json.aic",
        "schema",
        "aic_json_serde_schema_intrinsic",
        1,
    );
}

#[test]
fn unit_json_runtime_hardening_limits_and_typed_error_paths_are_wired() {
    let runtime_source =
        fs::read_to_string("src/codegen/runtime/part05.c").expect("read runtime part05");
    let json_source = fs::read_to_string("std/json.aic").expect("read std/json.aic");

    assert!(
        runtime_source.contains("AIC_RT_LIMIT_JSON_DEPTH"),
        "json runtime must expose configurable depth limit env"
    );
    assert!(
        runtime_source.contains("AIC_RT_LIMIT_JSON_BYTES"),
        "json runtime must expose configurable payload-size limit env"
    );
    assert!(
        runtime_source.contains("AIC_RT_JSON_ERR_INVALID_NUMBER")
            && runtime_source.contains("AIC_RT_JSON_ERR_INVALID_STRING"),
        "json runtime must preserve typed numeric/string parse error paths"
    );
    assert!(
        runtime_source.contains("aic_rt_json_parse_string_token_strict")
            && runtime_source.contains("aic_rt_string_utf8_is_valid"),
        "json runtime parse path must validate escapes and utf8 deterministically"
    );
    assert!(
        runtime_source.contains("aic_rt_json_record_error_location"),
        "json runtime must keep stable parse error location tracking in runtime state"
    );

    for variant in [
        "InvalidJson",
        "InvalidNumber",
        "InvalidString",
        "InvalidInput",
    ] {
        assert!(
            json_source.contains(variant),
            "std/json JsonError must retain variant {variant}"
        );
    }
}

#[test]
fn unit_std_config_load_json_has_success_and_error_paths() {
    let source = fs::read_to_string("std/config.aic").expect("read std/config.aic");

    assert!(source.contains(
        "fn load_json(path: String) -> Result[Map[String, String], ConfigError] effects { fs }"
    ));
    assert!(source.contains("match read_text(path)"));
    assert!(source.contains("match parse(text)"));
    assert!(source.contains("object_keys(parsed).map_err(map_json_error)?"));
    assert!(source.contains("object_values(parsed).map_err(map_json_error)?"));
    assert!(source.contains("decode_string(value).map_err(map_json_error)?"));
    assert!(source.contains("Err(err) => Err(map_fs_error(err))"));
    assert!(source.contains("Err(err) => Err(map_json_error(err))"));
}

#[test]
fn unit_std_config_env_prefix_and_missing_key_paths_present() {
    let source = fs::read_to_string("std/config.aic").expect("read std/config.aic");

    assert!(source
        .contains("fn load_env_prefix(prefix: String) -> Map[String, String] effects { env }"));
    assert!(source.contains("let vars = all_vars();"));
    assert!(source.contains("while index < vec.vec_len(vars) {"));
    assert!(source.contains("match vec.get(vars, index) {"));
    assert!(source.contains("string.starts_with(entry.key, prefix)"));
    assert!(source.contains("substring(entry.key, prefix_len, key_len)"));
    assert!(source.contains("config = map.insert(config, key, entry.value);"));

    assert!(source.contains(
        "fn get_or_default(config: Map[String, String], key: String, fallback: String) -> String"
    ));
    assert!(source.contains("match map.get(config, key) {"));
    assert!(source.contains("Some(value) => value"));
    assert!(source.contains("None => fallback"));

    assert!(source.contains(
        "fn require(config: Map[String, String], key: String) -> Result[String, ConfigError]"
    ));
    assert!(source.contains("Some(value) => Ok(value)"));
    assert!(source.contains("None => Err(MissingKey())"));
}

#[test]
fn unit_config_loading_example_uses_std_config_surface() {
    let source = fs::read_to_string("examples/io/config_loading.aic")
        .expect("read examples/io/config_loading.aic");

    assert!(source.contains("fn main() -> Int effects { io, fs } capabilities { io, fs }"));
    assert!(source.contains("match config.load_json(path) {"));
    assert!(source.contains("config.get_or_default(file_config, \"HOST\", \"\")"));
    assert!(source.contains("config.require(file_config, \"PORT\")"));
    assert!(source.contains("config.require(file_config, \"MISSING_REQUIRED\")"));
}

#[test]
fn unit_std_concurrency_public_apis_delegate_to_runtime_intrinsics() {
    let source = fs::read_to_string("std/concurrent.aic").expect("read std/concurrent.aic");

    assert!(source.contains("type ConcurrencyHandleU32 = UInt32;"));
    assert!(source.contains("type ConcurrencyPayloadIdU32 = UInt32;"));
    assert!(source.contains("type ConcurrencyCountU32 = UInt32;"));
    assert!(source.contains("enum GuardKind {"));
    assert!(source.contains("MutexGuardKind,"));
    assert!(source.contains("RwLockWriteGuardKind,"));
    assert!(source.contains("struct MutexGuard[T] {"));
    assert!(source.contains("guard_kind: GuardKind,"));
    assert!(!source.contains("guard_kind: Int,"));
    assert!(source.contains("enum SelectResult[A, B] {"));
    assert!(source.contains("First(A),"));
    assert!(source.contains("Second(B),"));
    assert!(source.contains("Timeout,"));
    assert!(source.contains("Closed,"));
    assert!(source.contains("fn select2[A, B](rx1: Receiver[A], rx2: Receiver[B], timeout_ms: Int) -> SelectResult[A, B]"));
    assert!(source.contains("fn select_any[T](receivers: Vec[Receiver[T]], timeout_ms: Int) -> Result[(Int, T), ChannelError] effects { concurrency, env }"));
    assert!(source.contains("fn select_any_u32[T]("));
    assert!(source.contains("struct IntChannelSelectionU32 {"));
    assert!(source.contains("struct IntTaskSelectionU32 {"));
    assert!(source.contains("turn = (turn + 1) % count"));
    assert!(source.contains("struct Scope {"));
    assert!(source.contains("struct Arc[T] {"));
    assert!(source.contains("struct AtomicInt {"));
    assert!(source.contains("struct AtomicBool {"));
    assert!(source.contains("struct ThreadLocal[T] {"));
    assert!(source.contains(
        "fn scoped[T, effect E](f: Fn(Scope) -> T effects { E }) -> T effects { concurrency, E }"
    ));
    assert!(source.contains(
        "fn scope_spawn[T, effect E](scope: Scope, f: Fn() -> T effects { panic, E }) -> Task[T] effects { concurrency, E }"
    ));
    assert!(source.contains("fn arc_new[T](value: T) -> Arc[T] effects { concurrency }"));
    assert!(source.contains("fn arc_clone[T](a: Arc[T]) -> Arc[T] effects { concurrency }"));
    assert!(source.contains(
        "fn arc_get[T](a: Arc[T]) -> Result[T, ConcurrencyError] effects { concurrency }"
    ));
    assert!(source.contains("fn arc_strong_count[T](a: Arc[T]) -> Int effects { concurrency }"));
    assert!(source.contains("fn arc_strong_count_u32[T](a: Arc[T]) -> Result[ConcurrencyCountU32, ConcurrencyError] effects { concurrency }"));
    assert!(source.contains("fn atomic_int(initial: Int) -> AtomicInt effects { concurrency }"));
    assert!(source.contains("fn atomic_load(a: AtomicInt) -> Int effects { concurrency }"));
    assert!(
        source.contains("fn atomic_store(a: AtomicInt, value: Int) -> () effects { concurrency }")
    );
    assert!(
        source.contains("fn atomic_add(a: AtomicInt, delta: Int) -> Int effects { concurrency }")
    );
    assert!(
        source.contains("fn atomic_sub(a: AtomicInt, delta: Int) -> Int effects { concurrency }")
    );
    assert!(source.contains(
        "fn atomic_cas(a: AtomicInt, expected: Int, desired: Int) -> Bool effects { concurrency }"
    ));
    assert!(source.contains("fn atomic_bool(initial: Bool) -> AtomicBool effects { concurrency }"));
    assert!(source.contains("fn atomic_load_bool(a: AtomicBool) -> Bool effects { concurrency }"));
    assert!(source.contains(
        "fn atomic_store_bool(a: AtomicBool, value: Bool) -> () effects { concurrency }"
    ));
    assert!(source.contains(
        "fn atomic_swap_bool(a: AtomicBool, desired: Bool) -> Bool effects { concurrency }"
    ));
    assert!(source
        .contains("fn thread_local[T, effect E](init: Fn() -> T effects { E }) -> ThreadLocal[T] effects { concurrency, E }"));
    assert!(source.contains("fn tl_get[T](tl: ThreadLocal[T]) -> T effects { concurrency }"));
    assert!(
        source.contains("fn tl_set[T](tl: ThreadLocal[T], value: T) -> () effects { concurrency }")
    );
    assert!(source.contains(
        "fn bytes_channel() -> (Sender[Bytes], Receiver[Bytes]) effects { concurrency }"
    ));
    assert!(source.contains(
        "fn buffered_bytes_channel(capacity: Int) -> (Sender[Bytes], Receiver[Bytes]) effects { concurrency }"
    ));
    assert!(source.contains("fn buffered_bytes_channel_u32(capacity: ConcurrencyCapacityU32) -> (Sender[Bytes], Receiver[Bytes]) effects { concurrency }"));
    assert!(source.contains(
        "fn send_bytes(tx: Sender[Bytes], value: Bytes) -> Result[Bool, ChannelError] effects { concurrency }"
    ));
    assert!(source.contains(
        "fn try_send_bytes(tx: Sender[Bytes], value: Bytes) -> Result[Bool, ChannelError] effects { concurrency }"
    ));
    assert!(source.contains(
        "fn recv_bytes(rx: Receiver[Bytes]) -> Result[Bytes, ChannelError] effects { concurrency }"
    ));
    assert!(source.contains(
        "fn try_recv_bytes(rx: Receiver[Bytes]) -> Result[Bytes, ChannelError] effects { concurrency }"
    ));
    assert!(source.contains("fn recv_bytes_timeout("));
    assert!(source.contains(
        "fn task_handle_u32[T](task: Task[T]) -> Result[ConcurrencyHandleU32, ConcurrencyError]"
    ));
    assert!(source.contains(
        "fn scope_handle_u32(scope: Scope) -> Result[ConcurrencyHandleU32, ConcurrencyError]"
    ));
    assert!(source.contains(
        "fn sender_handle_u32[T](tx: Sender[T]) -> Result[ConcurrencyHandleU32, ConcurrencyError]"
    ));
    assert!(source.contains(
        "fn receiver_handle_u32[T](rx: Receiver[T]) -> Result[ConcurrencyHandleU32, ConcurrencyError]"
    ));
    assert!(source.contains(
        "fn arc_handle_u32[T](a: Arc[T]) -> Result[ConcurrencyHandleU32, ConcurrencyError]"
    ));
    assert!(source.contains("pub(crate) fn store_payload_for_channel_u32[T]("));
    assert!(source
        .contains(") -> Result[ConcurrencyPayloadIdU32, ChannelError] effects { concurrency }"));
    assert!(source.contains("pub(crate) fn take_payload_string_u32("));
    assert!(source.contains("payload_id: ConcurrencyPayloadIdU32,"));
    assert!(source.contains("pub(crate) fn take_payload_for_channel_u32[T]("));
    assert!(source.contains(
        "pub(crate) fn store_payload_for_channel[T](value: T) -> Result[Int, ChannelError] effects { concurrency }"
    ));
    assert!(source.contains(
        "pub(crate) fn take_payload_string(payload_id: Int) -> Result[String, ChannelError] effects { concurrency }"
    ));
    assert!(source.contains("pub(crate) fn take_payload_for_channel[T]("));
    assert!(source.contains("fn guard_set[T](g: MutexGuard[T], value: T) -> MutexGuard[T]"));
    assert!(source.contains(
        "intrinsic fn aic_conc_payload_store_value_intrinsic[T](payload: T) -> Result[Int, ConcurrencyError] effects { concurrency };"
    ));
    assert!(source.contains(
        "intrinsic fn aic_conc_payload_take_value_intrinsic[T](payload_id: Int, marker: Option[T]) -> Result[T, ConcurrencyError] effects { concurrency };"
    ));
    assert!(source.contains(
        "intrinsic fn aic_conc_poll_value_intrinsic[T](task: Task[T]) -> Result[Option[T], ConcurrencyError] effects { concurrency };"
    ));
    assert!(source.contains(
        "intrinsic fn aic_conc_cancel_value_intrinsic[T](task: Task[T]) -> Result[Bool, ConcurrencyError] effects { concurrency };"
    ));
    assert!(source.contains("match store_payload_for_channel(value)"));
    assert!(source.contains("take_payload_for_channel(payload_id, rx)"));
    assert!(source.contains("    send(tx, value)\n"));
    assert!(source.contains("    try_send(tx, value)\n"));
    assert!(source.contains("Ok(payload) => Ok(Bytes { data: payload })"));

    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "spawn_task",
        "aic_conc_spawn_intrinsic",
        2,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "join_task",
        "aic_conc_join_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "timeout_task",
        "aic_conc_join_timeout_intrinsic",
        2,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "cancel_task",
        "aic_conc_cancel_intrinsic",
        1,
    );
    assert!(source.contains("fn poll_value_task[T](task: Task[T]) -> Result[Option[T], ConcurrencyError] effects { concurrency }"));
    assert!(source.contains("fn cancel_value_task[T](task: Task[T]) -> Result[Bool, ConcurrencyError] effects { concurrency }"));
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "poll_value_task",
        "aic_conc_poll_value_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "cancel_value_task",
        "aic_conc_cancel_value_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "spawn_group",
        "aic_conc_spawn_group_intrinsic",
        2,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "select_first",
        "aic_conc_select_first_intrinsic",
        2,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "channel_int",
        "aic_conc_channel_int_intrinsic",
        1,
    );
    assert!(source.contains("fn channel_int_u32(capacity: ConcurrencyCapacityU32) -> Result[IntChannel, ConcurrencyError] effects { concurrency }"));
    assert!(source.contains("fn buffered_channel_int_u32(capacity: ConcurrencyCapacityU32) -> Result[IntChannel, ConcurrencyError] effects { concurrency }"));
    assert!(source.contains("fn channel_int_buffered_u32(capacity: ConcurrencyCapacityU32) -> Result[IntChannel, ConcurrencyError] effects { concurrency }"));
    assert!(source.contains("fn select_recv_int_u32("));
    assert!(source.contains("fn select_first_u32("));
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "send_int",
        "aic_conc_send_int_intrinsic",
        3,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "recv_int",
        "aic_conc_recv_int_intrinsic",
        2,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "close_channel",
        "aic_conc_close_channel_intrinsic",
        1,
    );
    assert!(source.contains("aic_conc_atomic_int_intrinsic"));
    assert!(source.contains("aic_conc_atomic_load_intrinsic"));
    assert!(source.contains("aic_conc_atomic_store_intrinsic"));
    assert!(source.contains("aic_conc_atomic_add_intrinsic"));
    assert!(source.contains("aic_conc_atomic_sub_intrinsic"));
    assert!(source.contains("aic_conc_atomic_cas_intrinsic"));
    assert!(source.contains("aic_conc_atomic_bool_intrinsic"));
    assert!(source.contains("aic_conc_atomic_load_bool_intrinsic"));
    assert!(source.contains("aic_conc_atomic_store_bool_intrinsic"));
    assert!(source.contains("aic_conc_atomic_swap_bool_intrinsic"));
    assert!(source.contains("aic_conc_tl_new_intrinsic"));
    assert!(source.contains("aic_conc_tl_get_intrinsic"));
    assert!(source.contains("aic_conc_tl_set_intrinsic"));
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "mutex_int",
        "aic_conc_mutex_int_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "lock_int",
        "aic_conc_mutex_lock_intrinsic",
        2,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "unlock_int",
        "aic_conc_mutex_unlock_intrinsic",
        2,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "close_mutex",
        "aic_conc_mutex_close_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "scope_cancel",
        "aic_conc_scope_cancel_intrinsic",
        1,
    );
    assert_delegate_call(
        &source,
        "std/concurrent.aic",
        "scope_join_all",
        "aic_conc_scope_join_all_intrinsic",
        1,
    );

    for (name, arity) in [
        ("aic_conc_spawn_intrinsic", 2usize),
        ("aic_conc_join_intrinsic", 1usize),
        ("aic_conc_join_timeout_intrinsic", 2usize),
        ("aic_conc_cancel_intrinsic", 1usize),
        ("aic_conc_spawn_fn_intrinsic", 1usize),
        ("aic_conc_spawn_fn_named_intrinsic", 2usize),
        ("aic_conc_join_value_intrinsic", 1usize),
        ("aic_conc_scope_new_intrinsic", 0usize),
        ("aic_conc_scope_spawn_fn_intrinsic", 2usize),
        ("aic_conc_scope_join_all_intrinsic", 1usize),
        ("aic_conc_scope_cancel_intrinsic", 1usize),
        ("aic_conc_scope_close_intrinsic", 1usize),
        ("aic_conc_spawn_group_intrinsic", 2usize),
        ("aic_conc_select_first_intrinsic", 2usize),
        ("aic_conc_channel_int_intrinsic", 1usize),
        ("aic_conc_channel_int_buffered_intrinsic", 1usize),
        ("aic_conc_send_int_intrinsic", 3usize),
        ("aic_conc_try_send_int_intrinsic", 2usize),
        ("aic_conc_recv_int_intrinsic", 2usize),
        ("aic_conc_try_recv_int_intrinsic", 1usize),
        ("aic_conc_select_recv_int_intrinsic", 3usize),
        ("aic_conc_close_channel_intrinsic", 1usize),
        ("aic_conc_arc_new_intrinsic", 1usize),
        ("aic_conc_arc_clone_intrinsic", 1usize),
        ("aic_conc_arc_get_intrinsic", 1usize),
        ("aic_conc_arc_new_value_intrinsic", 1usize),
        ("aic_conc_arc_get_value_intrinsic", 2usize),
        ("aic_conc_arc_strong_count_intrinsic", 1usize),
        ("aic_conc_atomic_int_intrinsic", 1usize),
        ("aic_conc_atomic_load_intrinsic", 1usize),
        ("aic_conc_atomic_store_intrinsic", 2usize),
        ("aic_conc_atomic_add_intrinsic", 2usize),
        ("aic_conc_atomic_sub_intrinsic", 2usize),
        ("aic_conc_atomic_cas_intrinsic", 3usize),
        ("aic_conc_atomic_bool_intrinsic", 1usize),
        ("aic_conc_atomic_load_bool_intrinsic", 1usize),
        ("aic_conc_atomic_store_bool_intrinsic", 2usize),
        ("aic_conc_atomic_swap_bool_intrinsic", 2usize),
        ("aic_conc_tl_new_intrinsic", 1usize),
        ("aic_conc_tl_get_intrinsic", 1usize),
        ("aic_conc_tl_set_intrinsic", 2usize),
        ("aic_conc_mutex_int_intrinsic", 1usize),
        ("aic_conc_mutex_lock_intrinsic", 2usize),
        ("aic_conc_mutex_unlock_intrinsic", 2usize),
        ("aic_conc_mutex_close_intrinsic", 1usize),
        ("aic_conc_rwlock_int_intrinsic", 1usize),
        ("aic_conc_rwlock_read_intrinsic", 2usize),
        ("aic_conc_rwlock_write_lock_intrinsic", 2usize),
        ("aic_conc_rwlock_write_unlock_intrinsic", 2usize),
        ("aic_conc_rwlock_close_intrinsic", 1usize),
        ("aic_conc_payload_store_value_intrinsic", 1usize),
        ("aic_conc_payload_take_value_intrinsic", 2usize),
    ] {
        assert_intrinsic_declaration(&source, "std/concurrent.aic", name, arity);
    }
}
#[test]
fn unit_diagnostic_registry_covers_all_emitted_codes() {
    let mut files = Vec::new();
    collect_rs_files(Path::new("src"), &mut files);
    collect_rs_files(Path::new("tests"), &mut files);

    let mut seen = BTreeSet::new();
    for path in files {
        if path
            .file_name()
            .is_some_and(|name| name == "diagnostic_codes.rs")
        {
            continue;
        }
        let text = fs::read_to_string(&path).expect("read rust file");
        for code in extract_diag_codes(&text) {
            seen.insert(code);
        }
    }

    for code in &seen {
        assert!(
            aicore::diagnostic_codes::is_registered(code),
            "missing registry entry for {code}"
        );
    }
}

#[test]
fn unit_multi_file_package_loads_and_typechecks() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::create_dir_all(root.join("std")).expect("mkdir std");

    fs::write(
        root.join("aic.toml"),
        "[package]\nname = \"demo\"\nmain = \"src/main.aic\"\n",
    )
    .expect("write manifest");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import app.math;
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    print_int(add(1, 2));
    0
}
"#,
    )
    .expect("write main");

    fs::write(
        root.join("src/math.aic"),
        r#"module app.math;

pub fn add(x: Int, y: Int) -> Int {
    x + y
}
"#,
    )
    .expect("write math");

    fs::write(
        root.join("std/io.aic"),
        r#"module std.io;

fn print_int(x: Int) -> () effects { io } {
    ()
}
"#,
    )
    .expect("write io");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics: {:#?}",
        out.diagnostics
    );
    assert!(out.ir.items.len() >= 2);
}

#[test]
fn unit_multi_file_type_diagnostic_points_to_imported_module_file() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import app.lib;

fn main() -> Int {
    lib.bad()
}
"#,
    )
    .expect("write main");

    fs::write(
        root.join("src/lib.aic"),
        r#"module app.lib;

pub fn bad() -> Int {
    true
}
"#,
    )
    .expect("write lib");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    let diag = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E1202" && d.message.contains("function 'bad'"))
        .expect("missing return type mismatch diagnostic");
    let file = diag
        .spans
        .first()
        .map(|span| span.file.as_str())
        .expect("diagnostic span");
    assert!(
        file.ends_with("/src/lib.aic") || file.ends_with("\\src\\lib.aic"),
        "expected imported module path for diagnostic, got: {file}"
    );
}

#[test]
fn unit_multi_file_effect_diagnostic_points_to_imported_module_file() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::create_dir_all(root.join("std")).expect("mkdir std");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import app.lib;

fn main() -> Int {
    lib.a()
}
"#,
    )
    .expect("write main");

    fs::write(
        root.join("src/lib.aic"),
        r#"module app.lib;
import std.io;

pub fn c() -> Int effects { io } capabilities { io } {
    print_int(1);
    1
}

pub fn b() -> Int {
    c()
}

pub fn a() -> Int {
    b()
}
"#,
    )
    .expect("write lib");

    fs::write(
        root.join("std/io.aic"),
        r#"module std.io;

fn print_int(x: Int) -> () effects { io } capabilities { io } {
    ()
}
"#,
    )
    .expect("write std io");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    let diag = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E2005" && d.message.contains("function 'a'"))
        .expect("missing transitive effect diagnostic");
    let file = diag
        .spans
        .first()
        .map(|span| span.file.as_str())
        .expect("diagnostic span");
    assert!(
        file.ends_with("/src/lib.aic") || file.ends_with("\\src\\lib.aic"),
        "expected imported module path for diagnostic, got: {file}"
    );
}

#[test]
fn unit_multi_file_contract_diagnostic_points_to_imported_module_file() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import app.lib;

fn main() -> Int {
    lib.broken(1)
}
"#,
    )
    .expect("write main");

    fs::write(
        root.join("src/lib.aic"),
        r#"module app.lib;

pub fn broken(x: Int) -> Int ensures false {
    x
}
"#,
    )
    .expect("write lib");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    let diag = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E4002" && d.message.contains("broken"))
        .expect("missing ensures contract diagnostic");
    let file = diag
        .spans
        .first()
        .map(|span| span.file.as_str())
        .expect("diagnostic span");
    assert!(
        file.ends_with("/src/lib.aic") || file.ends_with("\\src\\lib.aic"),
        "expected imported module path for diagnostic, got: {file}"
    );
}

#[test]
fn unit_std_modules_can_be_resolved_from_global_std_root() {
    let dir = tempdir().expect("tempdir");
    let std_root = dir.path().join("global-std");
    let root = dir.path().join("project");
    fs::create_dir_all(std_root.join("std")).expect("mkdir global std");
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        std_root.join("std/io.aic"),
        r#"module std.io;

fn sentinel() -> Int {
    42
}
"#,
    )
    .expect("write io");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.io;

fn main() -> Int {
    sentinel()
}
"#,
    )
    .expect("write main");

    // Its own process, because a change of the variable here would reach the other tests.
    let output = std::process::Command::new(support::aic())
        .arg("check")
        .arg(root.join("src/main.aic"))
        .env(ENV_AIC_STD_ROOT, std_root.join("std"))
        .output()
        .expect("run aic check");
    assert!(
        output.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn unit_std_module_smoke_compiles_with_effects() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.io;
import std.fs;
import std.net;
import std.time;
import std.rand;
import std.env;
import std.path;
import std.map;
import std.set;
import std.proc;
import std.log;
import std.string;
import std.bytes;
import std.vec;
import std.deque;
import std.option;
import std.concurrent;
import std.http_server;
import std.router;
import std.numeric;

fn processes(first: ProcHandle, second: ProcHandle) -> () effects { proc } capabilities { proc } {
    let _wait = wait(first);
    let _kill = kill(second);
}

fn sockets(listener: TcpListener, stream: TcpStream, socket: UdpSocket) -> () effects { net } capabilities { net } {
    let _local = tcp_local_addr(stream);
    let _accept = tcp_accept(listener, 1);
    let _send = tcp_send(stream, bytes.from_string("ping"));
    let _recv = tcp_recv(stream, 16, 1);
    let _close = tcp_close(stream);
    let _udp_local = udp_local_addr(socket);
    let _udp_send = udp_send_to(socket, "127.0.0.1:9", bytes.from_string("ping"));
    let _udp_recv = udp_recv_from(socket, 16, 1);
    let _udp_close = udp_close(socket);
}

fn server(listener: TcpListener, stream: TcpStream) -> () effects { net, concurrency } capabilities { net, concurrency } {
    let _srv_accept = http_server.accept(listener, 1);
    let _srv_read = http_server.read_request(stream, 1024, 1);
    let _srv_write = http_server.write_response(stream, http_server.text_response(200, "ok"));
    let _srv_async_wait = match http_server.async_accept_submit(listener, 1) {
        Ok(op) => http_server.async_accept_wait(op, 1),
        Err(err) => Err(err),
    };
    let _srv_async_accept = http_server.async_accept(listener, 1);
    let _srv_async_read = http_server.async_read_request(stream, 1024, 1);
    let _srv_async_write = http_server.async_write_response(stream, http_server.text_response(204, ""));
    let _srv_async_serve = http_server.async_serve(listener, 1024, 1, 1, |req| -> ResponseView {
        http_server.text_response(200, req.path)
    });
    let _srv_close = http_server.close(stream);
}

fn tasks(first: Task[Int], second: Task[Int], third: Task[Int]) -> () effects { concurrency } capabilities { concurrency } {
    let _poll_value_task: Result[Option[Int], ConcurrencyError] = poll_value_task(first);
    let _timeout_task = timeout_task(first, 1);
    let _cancel_task = cancel_task(second);
    let _cancel_value_task = cancel_value_task::[Int](third);
    let _first = select_first(vec.vec_of(first), 1);
    let _join_task = join_task(first);
}

fn channels() -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let ch = channel_int(2)?;
    let _send = send_int(ch, 1, 1);
    let _recv = recv_int(ch, 1);
    let _close_chan = close_channel(ch);
    let m = mutex_int(0)?;
    let _lock = lock_int(m, 1);
    let _unlock = unlock_int(m, 1);
    let _close_mutex = close_mutex(m);
    Ok(1)
}

fn routes(r: Router) -> () {
    let _router_match = router.match_route(r, "GET", "/health");
    let _router_add = router.add(r, "GET", "/health", 1);
}

fn main() -> Int effects { io, fs, net, time, rand, env, proc, concurrency } capabilities { io, fs, net, time, rand, env, proc, concurrency } {
    let _exists = exists("foo.txt");
    let _read = read_text("foo.txt");
    let _write = write_text("foo.txt", "ok");
    let _append = append_text("foo.txt", "!");
    let _copy = copy("foo.txt", "bar.txt");
    let _move = move("bar.txt", "baz.txt");
    let _delete = delete("baz.txt");
    let _meta = metadata("foo.txt");
    let _walk = walk_dir(".");
    let _tmp_file = temp_file("unit_");
    let _tmp_dir = fs.temp_dir("unit_");
    let _env_get = env.get("HOME");
    let _env_set = env.set("AIC_UNIT_TMP", "1");
    let _env_rm = env.remove("AIC_UNIT_TMP");
    let _cwd = cwd();
    let _set_cwd = set_cwd(".");
    let _path_join = path.join("foo", "bar.txt");
    let _header_map: Map[String, String] = map.new_map();
    let _header_map = map.insert(_header_map, "accept", "application/json");
    let _header_value = map.get(_header_map, "accept");
    let _header_has = map.contains_key(_header_map, "accept");
    let _header_keys = map.keys(_header_map);
    let _header_values = map.values(_header_map);
    let _header_entries = map.entries(_header_map);
    let _header_size = map.size(_header_map);
    let _header_removed = map.remove(_header_map, "accept");
    let _set0: Set[String] = set.new_set();
    let _set1 = set.add(_set0, "accept");
    let _set2 = set.add(_set1, "x-id");
    let _set3 = set.discard(_set2, "accept");
    let _set_has = set.has(_set3, "x-id");
    let _set4: Set[String] = set.new_set();
    let _set4 = set.add(_set4, "trace-id");
    let _set_union = set.union(_set3, _set4);
    let _set_inter = set.intersection(_set_union, _set3);
    let _set_diff = set.difference(_set_union, _set3);
    let _set_vec = set.to_vec(_set_union);
    let _set_size = set.set_size(_set_union);
    let _int_set0: Set[Int] = set.new_set();
    let _int_set1 = set.add(_int_set0, 7);
    let _int_set2 = set.discard(_int_set1, 7);
    let _int_set_has = set.has(_int_set2, 7);
    let _bool_set0: Set[Bool] = set.new_set();
    let _bool_set1 = set.add(_bool_set0, true);
    let _bool_set2 = set.discard(_bool_set1, false);
    let _bool_set_has = set.has(_bool_set2, true);
    let _log_level = Info();
    log.set_level(_log_level);
    log.set_json_output(true);
    log.info("unit-smoke");
    let _base = basename(_path_join);
    let _dir = dirname(_path_join);
    let _ext = extension(_path_join);
    let _abs = is_abs(_path_join);
    let _spawn = proc.spawn("echo smoke");
    let _run = run("echo smoke");
    let _pipe = pipe("echo smoke", "cat");
    let _listen = tcp_listen("127.0.0.1:0");
    let _connect = tcp_connect("127.0.0.1:80", 1);
    let _udp = udp_bind("127.0.0.1:0");
    let _dns = dns_lookup("localhost");
    let _dns_all = dns_lookup_all("localhost");
    let _dns_rev = dns_reverse("127.0.0.1");
    let _srv_listen = http_server.listen("127.0.0.1:0");
    let _srv_resp = http_server.text_response(200, "ok");
    let _srv_json = http_server.json_response(200, "{\"ok\":true}");
    let _srv_err = http_server.error_response(500, "boom");
    let _srv_hdr = http_server.header(_srv_json, "content-type");
    let _router_new = router.new_router();
    let _ts = now_ms();
    let _mono = monotonic_ms();
    let _deadline = deadline_after_ms(5);
    let _remain = remaining_ms(_deadline);
    let _expired = timeout_expired(_deadline);
    sleep_until(_deadline);
    seed(123);
    let _r = random_int();
    let _rr = random_range(1, 5);
    let _rb = random_bool();
    let _spawn_task = spawn_task(21, 1);
    let _group = spawn_group(vec.vec_of(21), 1);
    let _gm = new_mutex(vec.vec_of(1));
    let _glock = lock(_gm);
    let _grw = new_rwlock(vec.vec_of(1));
    let _gread = read_lock(_grw);
    let _gwrite = write_lock(_grw);
    let _grw_close = close_rwlock(_grw);
    let _n = string.len("abc");
    let _contains = string.contains("abc", "b");
    let _starts = string.starts_with("abc", "a");
    let _ends = string.ends_with("abc", "c");
    let _index = string.index_of("abc", "b");
    let _last = last_index_of("abcb", "b");
    let _sub = substring("abc", 0, 2);
    let _char = char_at("abc", 1);
    let _parts = split("GET /api/users HTTP/1.1", " ");
    let _first = split_first("Content-Type: application/json", ":");
    let _trim = trim("  hi  ");
    let _trim_start = trim_start("  hi");
    let _trim_end = trim_end("hi  ");
    let _upper = to_upper("abc");
    let _lower = to_lower("ABC");
    let _replace = replace("a-b-c", "-", "/");
    let _repeat = repeat("ab", 2);
    let _parse = parse_int("42");
    let _int_s = int_to_string(42);
    let _bool_s = bool_to_string(true);
    let _bytes = string_to_bytes("hello");
    let _bytes_ok = bytes_to_string(_bytes);
    let _bytes_lossy = bytes_to_string_lossy(string_to_bytes("hello"));
    let _bytes_valid = string.is_valid_utf8(string_to_bytes("hello"));
    let _byte_len = byte_length("hello");
    let _ascii = is_ascii("hello");
    let _joined_parts = string.join(_parts, "|");
    let _big_int_parse = numeric.parse_big_int("123456789012345678901234567890");
    let _big_int_div = match numeric.big_int_div(numeric.big_int_from_int(84), numeric.big_int_from_int(2)) {
        Ok(v) => numeric.big_int_to_string(v),
        Err(err) => err,
    };
    let _big_uint_add = match numeric.parse_big_uint("11") {
        Ok(a) => match numeric.parse_big_uint("31") {
            Ok(b) => match numeric.big_uint_add(a, b) {
                Ok(v) => numeric.big_uint_to_string(v),
                Err(err) => err,
            },
            Err(err) => err,
        },
        Err(err) => err,
    };
    let _decimal_mul = match numeric.parse_decimal("1.25") {
        Ok(a) => match numeric.parse_decimal("2.0") {
            Ok(b) => match numeric.decimal_mul(a, b) {
                Ok(v) => numeric.decimal_to_string(v),
                Err(err) => err,
            },
            Err(err) => err,
        },
        Err(err) => err,
    };
    let _v0: Vec[Int] = vec.new_vec();
    let _v0_cap: Vec[Int] = vec.new_vec_with_capacity(4);
    let _v0_reserve = vec.reserve(_v0_cap, 2);
    let _v0_shrink = vec.shrink_to_fit(_v0_reserve);
    let _v1 = vec.push(_v0, 1);
    let _v2 = vec.insert(_v1, 0, 0);
    let _v3 = vec.set(_v2, 1, 2);
    let _v4 = vec.remove_at(_v3, 0);
    let _v5 = vec.pop(_v4);
    let _v6 = vec.reverse(_v5);
    let _v7 = vec.slice(_v6, 0, 1);
    let _v8 = vec.append(_v7, vec.vec_of(9));
    let _v9 = vec.clear(_v8);
    let _vg = vec.get(_v9, 0);
    let _vf = vec.first(_v9);
    let _vl = vec.last(_v9);
    let _vc = vec.contains(_v9, 0);
    let _vi = vec.index_of(_v9, 0);
    let _ve = vec.is_empty(_v9);
    let _v_sorted = vec.sort(_v9, |a: Int, b: Int| -> Bool { a < b });
    let _v_find = vec.find(_v_sorted, |x: Int| -> Bool { x == 9 });
    let _v_any = vec.any(_v_sorted, |x: Int| -> Bool { x >= 0 });
    let _v_all = vec.all(_v_sorted, |x: Int| -> Bool { x >= 0 });
    let _v_count = vec.count(_v_sorted, |x: Int| -> Bool { x == 9 });
    let _v_zip = vec.zip(_v_sorted, vec.vec_of("x"));
    let _v_enum = vec.enumerate(_v_sorted);
    let _dq0: Deque[Int] = new_deque();
    let _dq1 = push_back(_dq0, 10);
    let _dq2 = push_front(_dq1, 5);
    let (_dq_front, _dq3) = pop_front(_dq2);
    let (_dq_back, _dq4) = pop_back(_dq3);
    let _dq_len = deque_len(_dq4);
    let _q0: Queue[Int] = new_queue();
    let _q1 = enqueue(_q0, 7);
    let (_q_head, _q2) = dequeue(_q1);
    let _q_len = queue_len(_q2);
    print_int(1);
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_std_io_effect_is_enforced() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.io;

fn main() -> Int {
    read_line();
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2001"));
}

#[test]
fn unit_std_effects_are_enforced() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.fs;

fn main() -> Int {
    if exists("foo.txt") { 1 } else { 0 }
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2001"));
}

#[test]
fn unit_std_fs_read_effect_is_enforced() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.fs;

fn main() -> Int {
    read_text("foo.txt");
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2001"));
}

#[test]
fn unit_std_env_effect_is_enforced() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.env;

fn main() -> Int {
    get("HOME");
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2001"));
}

#[test]
fn unit_std_proc_effect_is_enforced() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.proc;

fn main() -> Int {
    run("echo hi");
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2001"));
}

#[test]
fn unit_std_time_effect_is_enforced() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.time;

fn main() -> Int {
    now_ms()
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2001"));
}

#[test]
fn unit_std_rand_effect_is_enforced() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.rand;

fn main() -> Int {
    random_int()
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2001"));
}

#[test]
fn unit_std_concurrency_effect_is_enforced() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.concurrent;

fn main() -> Int {
    let _task = spawn_task(1, 1);
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2001"));
}

#[test]
fn unit_std_concurrency_spawn_rejects_non_send_payload() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.concurrent;
import std.fs;

struct Payload {
    file: FileHandle,
}

fn run(file: FileHandle) -> Int effects { concurrency } capabilities { concurrency } {
    let _task: Task[Payload] = spawn(|| -> Payload { Payload { file: file } });
    0
}

fn main() -> Int {
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    let diag = out
        .diagnostics
        .iter()
        .find(|d| d.code == "E1258" && d.message.contains("Send"))
        .expect("missing Send-bound diagnostic");
    assert!(
        diag.help.iter().any(|hint| {
            hint.contains("Payload.file")
                || hint.contains("runtime handle")
                || hint.contains("not Send")
        }),
        "help={:?}, diag={diag:#?}",
        diag.help
    );
}

#[test]
fn unit_std_concurrency_send_rejects_non_send_payload() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.concurrent;
import std.fs;

fn run(file: FileHandle) -> Int effects { concurrency } capabilities { concurrency } {
    let pair: (Sender[FileHandle], Receiver[FileHandle]) = buffered_channel(1);
    let tx = pair.0;
    let _sent = send(tx, file);
    0
}

fn main() -> Int {
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "E1258" && d.message.contains("Send")),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_std_concurrency_arc_payload_is_send_safe_for_spawn() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.concurrent;
import std.fs;

struct Payload {
    file: FileHandle,
}

fn run(shared: Arc[Payload]) -> Int effects { concurrency } capabilities { concurrency } {
    let _task: Task[Arc[Payload]] = spawn(|| -> Arc[Payload] { shared });
    0
}

fn main() -> Int {
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E1258" && d.message.contains("Send")),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_std_concurrency_atomic_wrappers_are_send_safe_for_spawn() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.concurrent;

fn main() -> Int effects { concurrency } capabilities { concurrency } {
    let counter = atomic_int(0);
    let flag = atomic_bool(false);
    let _t1: Task[AtomicInt] = spawn(|| -> AtomicInt { counter });
    let _t2: Task[AtomicBool] = spawn(|| -> AtomicBool { flag });
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E1258" && d.message.contains("Send")),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_std_concurrency_thread_local_wrapper_is_send_safe_for_spawn() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.concurrent;

fn main() -> Int effects { concurrency } capabilities { concurrency } {
    let tl = thread_local(|| -> Int { 1 });
    let _task: Task[Int] = spawn(|| -> Int {
        tl_set(tl, 2);
        tl_get(tl)
    });
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !out.diagnostics
            .iter()
            .any(|d| d.code == "E1258" && d.message.contains("Send")),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_std_pool_public_apis_are_present() {
    let source = fs::read_to_string("std/pool.aic").expect("read std/pool.aic");
    assert!(source.contains("enum PoolError {"));
    assert!(source.contains("struct PoolConfig {"));
    assert!(source.contains("struct Pool[T] {"));
    assert!(source.contains("struct PooledConn[T] {"));
    assert!(source.contains("struct PoolStats {"));
    assert!(source.contains("fn new_pool[T, effect E]("));
    assert!(source.contains(
        "fn acquire[T](pool: Pool[T]) -> Result[PooledConn[T], PoolError] effects { concurrency }"
    ));
    assert!(source.contains("fn release[T](conn: PooledConn[T]) -> () effects { concurrency }"));
    assert!(source.contains("fn discard[T](conn: PooledConn[T]) -> () effects { concurrency }"));
    assert!(source.contains("fn pool_stats[T](pool: Pool[T]) -> PoolStats effects { concurrency }"));
    assert!(source.contains("fn close_pool[T](pool: Pool[T]) -> () effects { concurrency }"));
}

#[test]
fn unit_std_pool_module_typechecks_for_basic_usage() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.pool;

struct Conn {
    id: Int,
    healthy: Bool,
}

fn main() -> Int effects { concurrency } capabilities { concurrency } {
    let create_cb: Fn() -> Result[Conn, PoolError] =
        || -> Result[Conn, PoolError] { Ok(Conn { id: 1, healthy: true }) };
    let check_cb: Fn(Conn) -> Bool = |conn: Conn| -> Bool { conn.healthy };
    let destroy_cb: Fn(Conn) -> () = |conn: Conn| -> () { () };

    let pool_result: Result[Pool[Conn], PoolError] = new_pool(
        PoolConfig {
            min_size: 1,
            max_size: 2,
            acquire_timeout_ms: 10,
            idle_timeout_ms: 5,
            max_lifetime_ms: 20,
            health_check_ms: 5,
        },
        create_cb,
        check_cb,
        destroy_cb,
    );
    let pool: Pool[Conn] = match pool_result {
        Ok(p) => p,
        Err(_) => return 1,
    };

    let stats0 = pool_stats(pool);
    let maybe_id = match acquire(pool) {
        Ok(conn) => if true {
            let id = conn.value.id;
            release(conn);
            id
        } else {
            0
        },
        Err(_) => 0,
    };

    let stats1 = pool_stats(pool);
    close_pool(pool);
    if stats0.total >= 0 && stats1.idle >= 0 && maybe_id >= 0 {
        0
    } else {
        1
    }
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "unexpected diagnostics={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_std_env_cwd_requires_fs_effect() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.env;

fn main() -> Int effects { env } {
    cwd();
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2001"));
}

#[test]
fn unit_deprecated_std_api_emits_warning() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.time;

fn main() -> Int effects { time } capabilities { time } {
    now()
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "unexpected errors: {:#?}",
        out.diagnostics
    );
    assert!(out
        .diagnostics
        .iter()
        .any(|d| { d.code == "E6001" && matches!(d.severity, Severity::Warning) }));
}

#[test]
fn unit_deprecated_std_concurrency_apis_emit_migration_hints() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.concurrent;

fn main() -> Int effects { concurrency } capabilities { concurrency } {
    let Ok(ch) = channel_int(1) else { return 1; };
    let _sent = send_int(ch, 7, 1000);
    let _recv = recv_int(ch, 1000);
    let Ok(m) = mutex_int(1) else { return 1; };
    let v = lock_int(m, 1000);
    let _released = match v {
        Ok(value) => unlock_int(m, value + 1),
        Err(_) => unlock_int(m, 0),
    };
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "unexpected errors: {:#?}",
        out.diagnostics
    );

    let warnings = out
        .diagnostics
        .iter()
        .filter(|d| d.code == "E6001" && matches!(d.severity, Severity::Warning))
        .collect::<Vec<_>>();
    assert!(
        warnings.len() >= 6,
        "expected deprecation warnings for channel_int/send_int/recv_int/mutex_int/lock_int/unlock_int, got {warnings:#?}"
    );
    assert!(warnings.iter().any(|d| d
        .help
        .iter()
        .any(|h| h.contains("std.concurrent.try_channel[Int]"))));
    assert!(warnings.iter().any(|d| d
        .help
        .iter()
        .any(|h| h.contains("std.concurrent.send[Int]"))));
    assert!(warnings.iter().any(|d| d
        .help
        .iter()
        .any(|h| h.contains("std.concurrent.recv[Int]"))));
    assert!(warnings.iter().any(|d| d
        .help
        .iter()
        .any(|h| h.contains("std.concurrent.try_new_mutex[Int]"))));
    assert!(warnings.iter().any(|d| d
        .help
        .iter()
        .any(|h| h.contains("std.concurrent.lock[Int]"))));
    assert!(warnings.iter().any(|d| d
        .help
        .iter()
        .any(|h| h.contains("std.concurrent.unlock_guard[Int]"))));
}

#[test]
fn unit_fallible_concurrency_constructors_check_send_and_are_not_deprecated() {
    let dir = tempdir().expect("tempdir");
    let main = dir.path().join("main.aic");
    fs::write(
        &main,
        r#"module app.main;
import std.concurrent;
import std.pool;

fn work() -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let (tx, rx) = try_channel::[Int]()?;
    let shared = try_arc_new(3)?;
    let task = try_spawn(|| -> Int { 4 })?;
    let _sent = send(tx, join_value(task)?);
    let _closed = close_receiver(rx);
    arc_get(shared)
}

fn main() -> Int effects { concurrency } capabilities { concurrency } {
    match work() { Ok(n) => n, Err(_) => 0 }
}
"#,
    )
    .expect("write main");
    let out = run_frontend(&main).expect("frontend");
    assert!(!has_errors(&out.diagnostics), "{:#?}", out.diagnostics);
    // Also the modules of std use the constructors that return a `Result`.
    let deprecated: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.code == "E6001")
        .collect();
    assert!(deprecated.is_empty(), "{deprecated:#?}");

    // One old function of std calls another. Only the call in the program is
    // reported.
    fs::write(
        &main,
        "module app.main;\nimport std.concurrent;\n\nfn main() -> Int effects { concurrency } capabilities { concurrency } {\n    let _ends = bytes_channel();\n    0\n}\n",
    )
    .expect("write main");
    let out = run_frontend(&main).expect("frontend");
    let deprecated: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.code == "E6001")
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(
        deprecated,
        ["deprecated API 'std.concurrent.bytes_channel' is used"]
    );

    for call in [
        "try_spawn(|| -> Fn() -> Int { || -> Int { 1 } })",
        "try_spawn_named(\"task\", || -> Fn() -> Int { || -> Int { 1 } })",
        "try_scoped(|scope: Scope| -> Int { let _task = try_scope_spawn(scope, || -> Fn() -> Int { || -> Int { 1 } }); 0 })",
    ] {
        fs::write(
            &main,
            format!(
                "module app.main;\nimport std.concurrent;\n\nfn main() -> Int effects {{ concurrency }} capabilities {{ concurrency }} {{\n    let _task = {call};\n    0\n}}\n"
            ),
        )
        .expect("write main");
        let out = run_frontend(&main).expect("frontend");
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code == "E1258" && d.message.contains("Send")),
            "{call}: {:#?}",
            out.diagnostics
        );
    }
}

#[test]
fn unit_missing_module_reports_e2100() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        "module app.main;\nimport app.missing;\nfn main() -> Int { 0 }\n",
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2100"));
}

#[test]
fn unit_unimported_transitive_symbol_reports_e2102() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import app.math;

fn main() -> Int {
    hidden()
}
"#,
    )
    .expect("write main");

    fs::write(
        root.join("src/math.aic"),
        r#"module app.math;
import app.util;

fn add(x: Int, y: Int) -> Int {
    x + y
}
"#,
    )
    .expect("write math");

    fs::write(
        root.join("src/util.aic"),
        r#"module app.util;

fn hidden() -> Int {
    1
}
"#,
    )
    .expect("write util");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2102"));
}

/// Two-package fixture for `pub(crate)`: package `dep` declares
/// `pub(crate)` items in `dep.items` and uses all of them from its other
/// module `dep.api`; package `app` depends on `dep` by path. Returns the
/// entry file `app/src/main.aic`, whose body is `app_items`.
fn write_pub_crate_fixture(root: &Path, app_items: &str) -> PathBuf {
    fs::create_dir_all(root.join("dep/src")).expect("mkdir dep");
    fs::create_dir_all(root.join("app/src")).expect("mkdir app");
    fs::write(
        root.join("dep/aic.toml"),
        "[package]\nname = \"dep\"\nmain = \"src/api.aic\"\n",
    )
    .expect("write dep manifest");
    fs::write(
        root.join("dep/src/items.aic"),
        r#"module dep.items;

pub(crate) fn secret() -> Int { 7 }

pub struct Open {
    pub v: Int,
    pub(crate) w: Int,
}

pub(crate) struct Sealed {
    pub v: Int,
}

pub(crate) enum Mode {
    On,
    Off,
}

pub(crate) enum Wrap {
    Boxed(Int),
}

pub(crate) trait Tag[T] {
    fn tag(self: T) -> Int;
}

impl Open {
    pub(crate) fn peek(self) -> Int { self.v }
    pub fn show(self) -> Int { self.v }
}

impl Tag[Open] {
    fn tag(self: Open) -> Int { self.w }
}

pub fn make() -> Open { Open { v: 1, w: 2 } }
pub fn mode() -> Mode { On }
pub fn wrap() -> Wrap { Boxed(3) }
"#,
    )
    .expect("write dep items");
    fs::write(
        root.join("dep/src/api.aic"),
        r#"module dep.api;

import dep.items;

fn tagged[T: Tag](value: T) -> Int { value.tag() }

fn mode_value(mode: Mode) -> Int {
    match mode {
        On => 5,
        Off => 0,
    }
}

pub fn total() -> Int {
    let sealed: Sealed = Sealed { v: 4 };
    let wrapped = match Wrap::Boxed(6) {
        Boxed(n) => n,
    };
    items.secret() + secret() + sealed.v + items.make().peek()
        + Open::peek(items.make()) + items.make().w + items.make().tag()
        + tagged(items.make()) + mode_value(items.mode()) + mode_value(Mode::Off)
        + wrapped
}
"#,
    )
    .expect("write dep api");
    fs::write(
        root.join("app/aic.toml"),
        "[package]\nname = \"app\"\nmain = \"src/main.aic\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n",
    )
    .expect("write app manifest");
    let entry = root.join("app/src/main.aic");
    fs::write(
        &entry,
        format!("module app.main;\n\nimport dep.api;\nimport dep.items;\n\n{app_items}\n"),
    )
    .expect("write app main");
    entry
}

fn error_diagnostics(
    out: &aicore::driver::FrontendOutput,
) -> Vec<&aicore::diagnostics::Diagnostic> {
    out.diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

#[test]
fn unit_pub_crate_items_work_inside_their_package() {
    let dir = tempdir().expect("tempdir");
    let entry = write_pub_crate_fixture(
        dir.path(),
        "fn main() -> Int { api.total() + items.make().show() + items.make().v }",
    );
    let out = run_frontend(&entry).expect("frontend");
    assert!(
        error_diagnostics(&out).is_empty(),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_pub_crate_items_report_e2102_from_other_packages() {
    let cases = [
        ("qualified call", "fn main() -> Int { items.secret() }", "symbol 'dep.items.secret'"),
        ("unqualified call", "fn main() -> Int { secret() }", "symbol 'dep.items.secret'"),
        ("function value", "fn main() -> Int { let f = secret; 0 }", "symbol 'dep.items.secret'"),
        ("struct literal", "fn main() -> Int { let s = Sealed { v: 1 }; 0 }", "type 'dep.items.Sealed'"),
        ("struct type", "fn f(s: Sealed) -> Int { 0 }\nfn main() -> Int { 0 }", "type 'dep.items.Sealed'"),
        (
            "struct in a field type",
            "struct Holder { s: Option[Sealed] }\nfn main() -> Int { 0 }",
            "type 'dep.items.Sealed'",
        ),
        ("enum type", "fn f(m: Mode) -> Int { 0 }\nfn main() -> Int { 0 }", "type 'dep.items.Mode'"),
        ("unit variant", "fn main() -> Int { let m = On; 0 }", "enum 'dep.items.Mode'"),
        ("qualified variant", "fn main() -> Int { let m = Mode::Off; 0 }", "enum 'dep.items.Mode'"),
        ("payload variant", "fn main() -> Int { let w = Wrap::Boxed(1); 0 }", "enum 'dep.items.Wrap'"),
        (
            "variant pattern",
            "fn main() -> Int { match items.wrap() { Boxed(n) => n } }",
            "enum 'dep.items.Wrap'",
        ),
        ("trait bound", "fn f[T: Tag](x: T) -> Int { 0 }\nfn main() -> Int { 0 }", "trait 'dep.items.Tag'"),
        (
            "trait impl",
            "struct Mine { v: Int }\nimpl Tag[Mine] { fn tag(self: Mine) -> Int { self.v } }\nfn main() -> Int { 0 }",
            "trait 'dep.items.Tag'",
        ),
        ("dyn trait", "fn f(x: dyn Tag) -> Int { 0 }\nfn main() -> Int { 0 }", "trait 'dep.items.Tag'"),
        ("trait method call", "fn main() -> Int { items.make().tag() }", "trait 'dep.items.Tag'"),
        ("impl method call", "fn main() -> Int { items.make().peek() }", "symbol 'dep.items.Open::peek'"),
        (
            "impl method path",
            "fn main() -> Int { Open::peek(items.make()) }",
            "symbol 'dep.items.Open::peek'",
        ),
        ("field", "fn main() -> Int { items.make().w }", "field 'Open.w'"),
    ];
    for (label, app_items, item) in cases {
        let dir = tempdir().expect("tempdir");
        let entry = write_pub_crate_fixture(dir.path(), app_items);
        let out = run_frontend(&entry).expect("frontend");
        let errors = error_diagnostics(&out);
        assert!(
            !errors.is_empty() && errors.iter().all(|d| d.code == "E2102"),
            "{label}: expected only E2102, got {:#?}",
            out.diagnostics
        );
        let expected = format!(
            "{item} is `pub(crate)` in package 'dep' and not accessible from package 'app'"
        );
        assert!(
            errors.iter().any(|d| d.message == expected),
            "{label}: expected message {expected:?}, got {errors:#?}"
        );
    }
}

const PRIVATE_ITEMS: &str = r#"module app.items;

pub struct Open { pub v: Int }
struct Sealed { pub v: Int = 4 }
enum Mode { On, Off }
trait Tag[T] {
    fn tag(self: T) -> Int;
    fn next_tag(self: T) -> Int { self.tag() + 1 }
}
trait Seen { fn seen(self: Self) -> Int; }
pub trait Known[T] {
    fn known(self: T) -> Int;
    fn next_known(self: T) -> Int { self.known() + 1 }
}

impl Tag[Open] { fn tag(self: Open) -> Int { self.v } }
impl Seen[Open] { fn seen(self: Open) -> Int { self.v } }
impl Known[Sealed] { fn known(self: Sealed) -> Int { self.v } }
impl Open {
    fn peek(self) -> Int { self.v }
    fn build() -> Open { Open { v: 1 } }
    fn grow(&mut self) -> () { self.v = 9; }
    pub fn twice(self) -> Int { self.peek() + Open::build().v }
}
impl Sealed { pub fn open(self) -> Int { self.v } }

pub fn make() -> Open { Open { v: 1 } }
pub fn sealed() -> Sealed { Sealed { v: 7 } }
pub fn mode() -> Mode { On }
pub fn tagged[T: Tag](value: T) -> Int { value.tag() }
"#;

fn check_beside_private_items(app_items: &str) -> aicore::driver::FrontendOutput {
    let dir = tempdir().expect("tempdir");
    let entry = dir.path().join("main.aic");
    fs::write(dir.path().join("items.aic"), PRIVATE_ITEMS).expect("write items");
    let source = format!("module app.main;\n\nimport app.items;\n\n{app_items}\n");
    fs::write(&entry, source).expect("write main");
    run_frontend(&entry).expect("frontend")
}

#[test]
fn unit_private_items_report_e2102_from_other_modules() {
    let in_main = |statements: &str| format!("fn main() -> Int {{ {statements} 0 }}");
    let beside_main = |item: &str| format!("{item}\nfn main() -> Int {{ 0 }}");
    let cases = [
        (
            in_main("let n = make().peek();"),
            "symbol 'app.items.Open::peek'",
        ),
        (
            in_main("let n = Open::peek(make());"),
            "symbol 'app.items.Open::peek'",
        ),
        (
            in_main("let n = app.items.Open::build();"),
            "symbol 'app.items.Open::build'",
        ),
        (
            in_main("let f = Open::peek;"),
            "symbol 'app.items.Open::peek'",
        ),
        (
            in_main("let mut o = make(); o.grow();"),
            "symbol 'app.items.Open::grow'",
        ),
        (
            in_main("let n = Sealed::default();"),
            "symbol 'app.items.Sealed::default'",
        ),
        (in_main("let n = make().tag();"), "trait 'app.items.Tag'"),
        (
            in_main("let n = make().next_tag();"),
            "trait 'app.items.Tag'",
        ),
        (
            beside_main("fn f[T: Tag](x: T) -> Int { 0 }"),
            "trait 'app.items.Tag'",
        ),
        (
            beside_main("fn f[T: app.items.Tag](x: T) -> Int { 0 }"),
            "trait 'app.items.Tag'",
        ),
        (
            beside_main(
                "struct Mine { v: Int }\nimpl Tag[Mine] { fn tag(self: Mine) -> Int { 1 } }",
            ),
            "trait 'app.items.Tag'",
        ),
        (
            beside_main("fn f(x: dyn Seen) -> Int { 0 }"),
            "trait 'app.items.Seen'",
        ),
        (
            beside_main("fn f(s: Sealed) -> Int { 0 }"),
            "type 'app.items.Sealed'",
        ),
        (
            beside_main("fn f(s: app.items.Sealed) -> Int { 0 }"),
            "type 'app.items.Sealed'",
        ),
        (
            in_main("let s = Sealed { v: 1 };"),
            "type 'app.items.Sealed'",
        ),
        (in_main("let n = sealed().v;"), "type 'app.items.Sealed'"),
        (
            in_main("let mut s = sealed(); s.v = 2;"),
            "type 'app.items.Sealed'",
        ),
        (
            in_main("let n = match sealed() { Sealed { v } => v };"),
            "type 'app.items.Sealed'",
        ),
        (
            beside_main("fn f(m: Mode) -> Int { 0 }"),
            "type 'app.items.Mode'",
        ),
        (in_main("let m = Mode::On;"), "enum 'app.items.Mode'"),
        (
            in_main("let n = match mode() { On => 1, Off => 2 };"),
            "enum 'app.items.Mode'",
        ),
    ];
    for (source, item) in cases {
        let out = check_beside_private_items(&source);
        let errors = error_diagnostics(&out);
        let expected = format!("{item} is private and not accessible from this module");
        assert!(
            !errors.is_empty()
                && (errors.iter()).all(|d| d.code == "E2102" && d.message == expected),
            "{source}: expected only {expected:?}, got {errors:#?}"
        );
    }
}

#[test]
fn unit_private_items_do_not_stop_public_uses() {
    // A value of a private type can be kept and passed on, and its public
    // methods and the methods of a public trait work. A module can declare
    // items with the names of private ones.
    let out = check_beside_private_items(
        r#"struct Sealed { k: Int }
trait Tag[T] { fn tag(self: T) -> Int; }
impl Tag[Sealed] { fn tag(self: Sealed) -> Int { self.k } }
fn own[T: Tag](value: T) -> Int { value.tag() }

fn main() -> Int {
    let kept = sealed();
    kept.open() + sealed().known() + sealed().next_known() + make().twice() + make().v
        + tagged(make()) + own(Sealed { k: 6 }) + Sealed { k: 1 }.tag()
}"#,
    );
    let errors = error_diagnostics(&out);
    assert!(errors.is_empty(), "{errors:#?}");
}

#[test]
fn unit_pub_crate_boundary_keeps_same_named_items_of_the_using_package() {
    // `app` declares its own `Tag` trait and `Sealed` struct. They shadow
    // nothing in `dep` and stay usable.
    let dir = tempdir().expect("tempdir");
    let entry = write_pub_crate_fixture(
        dir.path(),
        r#"trait Tag[T] {
    fn tag(self: T) -> Int;
}

struct Sealed { v: Int }

impl Tag[Sealed] {
    fn tag(self: Sealed) -> Int { self.v }
}

fn tagged[T: Tag](value: T) -> Int { value.tag() }

fn main() -> Int { tagged(Sealed { v: 2 }) + api.total() }"#,
    );
    let out = run_frontend(&entry).expect("frontend");
    assert!(
        error_diagnostics(&out).is_empty(),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_pub_crate_without_manifest_spans_every_project_module() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("lib")).expect("mkdir lib");
    fs::write(
        root.join("main.aic"),
        "module app.main;\nimport app.lib.util;\nfn main() -> Int { let p: Pair = util.pair(); util.f() + p.a }\n",
    )
    .expect("write main");
    fs::write(
        root.join("lib/util.aic"),
        "module app.lib.util;\npub(crate) struct Pair { pub a: Int }\npub(crate) fn pair() -> Pair { Pair { a: 1 } }\npub(crate) fn f() -> Int { 2 }\n",
    )
    .expect("write util");
    let out = run_frontend(&root.join("main.aic")).expect("frontend");
    assert!(
        error_diagnostics(&out).is_empty(),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_root_entry_allows_imported_module_internal_dependencies() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"import app.api;

fn main() -> Int {
    api.handle()
}
"#,
    )
    .expect("write main");

    fs::write(
        root.join("src/api.aic"),
        r#"module app.api;
import app.util;

pub fn handle() -> Int {
    answer()
}
"#,
    )
    .expect("write api");

    fs::write(
        root.join("src/util.aic"),
        r#"module app.util;

pub fn answer() -> Int {
    42
}
"#,
    )
    .expect("write util");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_non_entry_module_keeps_its_own_std_imports() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import app.math;

fn main() -> Int {
    if math.render() == "v=42" {
        0
    } else {
        1
    }
}
"#,
    )
    .expect("write main");

    fs::write(
        root.join("src/math.aic"),
        r#"module app.math;
import std.string;
import std.vec;

pub fn render() -> String {
    string.format("v={0}", vec_of("42"))
}
"#,
    )
    .expect("write math");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_qualified_module_call_resolves() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import app.math;

fn main() -> Int {
    math.add(40, 2)
}
"#,
    )
    .expect("write main");

    fs::write(
        root.join("src/math.aic"),
        r#"module app.math;

pub fn add(x: Int, y: Int) -> Int {
    x + y
}
"#,
    )
    .expect("write math");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_ambiguous_imported_symbol_reports_e2104() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import app.math;
import app.more;

fn main() -> Int {
    add(1, 2)
}
"#,
    )
    .expect("write main");

    fs::write(
        root.join("src/math.aic"),
        r#"module app.math;

pub fn add(x: Int, y: Int) -> Int {
    x + y
}
"#,
    )
    .expect("write math");

    fs::write(
        root.join("src/more.aic"),
        r#"module app.more;

pub fn add(x: Int, y: Int) -> Int {
    x - y
}
"#,
    )
    .expect("write more");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2104"));
}

/// Writes `files` (paths relative to the project root) and runs the
/// frontend on `main.aic`.
fn frontend_for_modules(files: &[(&str, &str)]) -> aicore::driver::FrontendOutput {
    let dir = tempdir().expect("tempdir");
    for (path, text) in files {
        let file = dir.path().join(path);
        fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
        fs::write(&file, text).expect("write module");
    }
    run_frontend(&dir.path().join("main.aic")).expect("frontend")
}

const SHARED_TAIL_A_UTIL: &str =
    "module a.util;\n\npub fn one() -> Int {\n    1\n}\n\npub fn same() -> Int {\n    10\n}\n";
const SHARED_TAIL_B_UTIL: &str =
    "module b.util;\n\npub fn two() -> Int {\n    2\n}\n\npub fn same() -> Int {\n    30\n}\n";

#[test]
fn unit_imports_sharing_a_last_segment_resolve_by_full_path() {
    // Neither import is an error on its own, and full paths resolve in the
    // entry module and in an imported module that imports both.
    let mid = "module c.mid;\nimport a.util;\nimport b.util;\n\npub fn total() -> Int {\n    a.util.same() + b.util.same()\n}\n";
    let out = frontend_for_modules(&[
        (
            "main.aic",
            "import a.util;\nimport b.util;\nimport c.mid;\n\nfn main() -> Int {\n    a.util.one() + b.util.two() + mid.total()\n}\n",
        ),
        ("a/util.aic", SHARED_TAIL_A_UTIL),
        ("b/util.aic", SHARED_TAIL_B_UTIL),
        ("c/mid.aic", mid),
    ]);
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );

    // Unused imports that share a last segment are not an error either.
    let out = frontend_for_modules(&[
        (
            "main.aic",
            "import a.util;\nimport b.util;\n\nfn main() -> Int {\n    0\n}\n",
        ),
        ("a/util.aic", SHARED_TAIL_A_UTIL),
        ("b/util.aic", SHARED_TAIL_B_UTIL),
    ]);
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );

    // A one-segment qualifier that is itself an imported module's full
    // path names that module, not the other import ending in it.
    let out = frontend_for_modules(&[
        (
            "main.aic",
            "import util;\nimport a.util;\n\nfn main() -> Int {\n    util.same() + a.util.same()\n}\n",
        ),
        ("util.aic", "module util;\n\npub fn same() -> Int {\n    100\n}\n"),
        ("a/util.aic", SHARED_TAIL_A_UTIL),
    ]);
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_shared_import_alias_reports_e2104_where_used() {
    let check = |main: &str| {
        frontend_for_modules(&[
            ("main.aic", main),
            ("a/util.aic", SHARED_TAIL_A_UTIL),
            ("b/util.aic", SHARED_TAIL_B_UTIL),
        ])
        .diagnostics
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect::<Vec<_>>()
    };

    // Only `a.util` declares `one`: the help and the fix name it.
    let main = "import a.util;\nimport b.util;\n\nfn main() -> Int {\n    util.one()\n}\n";
    let diags = check(main);
    assert_eq!(diags.len(), 1, "diagnostics={diags:#?}");
    let diag = &diags[0];
    assert_eq!(diag.code, "E2104");
    assert_eq!(
        diag.message,
        "ambiguous module alias 'util': imports 'a.util' and 'b.util' both end in 'util'"
    );
    assert_eq!(
        diag.help,
        vec!["only 'a.util' declares 'one'; write `a.util.one(...)`".to_string()]
    );
    let alias_start = main.find("util.one").expect("call");
    assert_eq!(diag.spans[0].start, alias_start);
    assert_eq!(diag.suggested_fixes.len(), 1);
    let fix = &diag.suggested_fixes[0];
    assert_eq!(fix.replacement.as_deref(), Some("a.util"));
    assert_eq!(fix.start, Some(alias_start));
    assert_eq!(fix.end, Some(alias_start + "util".len()));

    // Both modules declare `same`: no fix, both full paths in the help.
    let diags = check("import a.util;\nimport b.util;\n\nfn main() -> Int {\n    util.same()\n}\n");
    assert_eq!(diags.len(), 1, "diagnostics={diags:#?}");
    assert_eq!(diags[0].code, "E2104");
    assert!(diags[0].suggested_fixes.is_empty());
    assert_eq!(
        diags[0].help,
        vec!["write the full module path instead of 'util': `a.util.same(...)` or `b.util.same(...)`"
            .to_string()]
    );

    // Neither declares the function.
    let diags =
        check("import a.util;\nimport b.util;\n\nfn main() -> Int {\n    util.three()\n}\n");
    assert_eq!(diags.len(), 1, "diagnostics={diags:#?}");
    assert_eq!(diags[0].code, "E2104");
    assert!(
        diags[0].help[0].contains("none of them declares 'three'"),
        "{diags:#?}"
    );

    // The alias used as a value is ambiguous too.
    let diags = check(
        "import a.util;\nimport b.util;\n\nfn main() -> Int {\n    let f = util.one;\n    0\n}\n",
    );
    assert_eq!(diags.len(), 1, "diagnostics={diags:#?}");
    assert_eq!(diags[0].code, "E2104");

    // A local named like the alias is not an alias use.
    let diags = check(
        "import a.util;\nimport b.util;\n\nfn main() -> Int {\n    let util = 3;\n    util + a.util.one()\n}\n",
    );
    assert!(diags.is_empty(), "diagnostics={diags:#?}");
}

#[test]
fn unit_shared_import_alias_is_reported_in_the_module_that_uses_it() {
    // `c.mid` imports both `util` modules and uses the short alias; the
    // entry module imports only `a.util`, so its `util` is not ambiguous.
    let three_way_c = "module c.util;\n\npub fn same() -> Int {\n    1000\n}\n";
    let mid = "module c.mid;\nimport a.util;\nimport b.util;\nimport c.util;\n\npub fn total() -> Int {\n    util.same()\n}\n";
    let out = frontend_for_modules(&[
        (
            "main.aic",
            "import a.util;\nimport c.mid;\n\nfn main() -> Int {\n    util.one() + mid.total()\n}\n",
        ),
        ("a/util.aic", SHARED_TAIL_A_UTIL),
        ("b/util.aic", SHARED_TAIL_B_UTIL),
        ("c/util.aic", three_way_c),
        ("c/mid.aic", mid),
    ]);
    let errors = out
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect::<Vec<_>>();
    assert_eq!(errors.len(), 1, "diagnostics={errors:#?}");
    assert_eq!(errors[0].code, "E2104");
    assert_eq!(
        errors[0].message,
        "ambiguous module alias 'util': imports 'a.util', 'b.util' and 'c.util' all end in 'util'"
    );
    assert!(errors[0].spans[0].file.ends_with("mid.aic"), "{errors:#?}");
}

#[test]
fn unit_pub_and_pub_crate_functions_are_cross_module_accessible() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import app.lib;

fn main() -> Int {
    lib.public_add(20, 22) + lib.crate_add(0, 0)
}
"#,
    )
    .expect("write main");

    fs::write(
        root.join("src/lib.aic"),
        r#"module app.lib;

pub fn public_add(x: Int, y: Int) -> Int {
    x + y
}

pub(crate) fn crate_add(x: Int, y: Int) -> Int {
    x + y
}

fn hidden_add(x: Int, y: Int) -> Int {
    x + y
}
"#,
    )
    .expect("write lib");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_private_function_access_reports_e2102() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import app.lib;

fn main() -> Int {
    lib.hidden_add(1, 2)
}
"#,
    )
    .expect("write main");

    fs::write(
        root.join("src/lib.aic"),
        r#"module app.lib;

fn hidden_add(x: Int, y: Int) -> Int {
    x + y
}
"#,
    )
    .expect("write lib");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2102"));
}

#[test]
fn unit_struct_field_visibility_blocks_private_field_access() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import app.model;

fn main() -> Int {
    let person = model.new_person(42);
    person.secret
}
"#,
    )
    .expect("write main");

    fs::write(
        root.join("src/model.aic"),
        r#"module app.model;

pub struct Person {
    pub age: Int,
    secret: Int,
}

pub fn new_person(age: Int) -> Person {
    Person { age: age, secret: 7 }
}
"#,
    )
    .expect("write model");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E2102"));
}

#[test]
fn unit_user_intrinsic_calls_are_rejected_even_when_qualified() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.string;

fn main() -> Int {
    let _raw = aic_string_len_intrinsic("abc");
    let _qualified = string.aic_string_len_intrinsic("abc");
    0
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    let intrinsic_errors = out
        .diagnostics
        .iter()
        .filter(|d| {
            d.code == "E2102" && d.message.contains("private runtime implementation detail")
        })
        .count();
    assert!(intrinsic_errors >= 2, "diagnostics={:#?}", out.diagnostics);
}

#[test]
fn unit_malformed_pub_visibility_reports_e1090() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
pub(package) fn main() -> Int {
    0
}
"#,
    )
    .expect("write source");
    let out = run_frontend(&path).expect("frontend");
    assert!(
        out.diagnostics.iter().any(|d| d.code == "E1090"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_visibility_modifier_on_type_alias_reports_e1091() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
pub type Count = Int;

fn main() -> Int {
    let value: Count = 1;
    value
}
"#,
    )
    .expect("write source");
    let out = run_frontend(&path).expect("frontend");
    assert!(
        out.diagnostics.iter().any(|d| d.code == "E1091"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_frontend_qualifies_ambiguous_std_calls_in_module_ir() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
import std.io;
import std.net;
import std.http_server;

fn main() -> Int effects { io } capabilities { io } {
    0
}
"#,
    )
    .expect("write source");

    let out = run_frontend(&path).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diags={:#?}",
        out.diagnostics
    );
    let async_runtime_modules = out
        .resolution
        .function_modules
        .get("async_runtime_pressure")
        .cloned()
        .unwrap_or_default();
    let recorded_targets = out
        .typecheck
        .call_target_modules
        .values()
        .map(|path| path.join("."))
        .collect::<Vec<_>>();

    let calls = out
        .ir
        .items
        .iter()
        .zip(out.item_modules.iter())
        .find_map(|(item, module)| match item {
            aicore::ir::Item::Function(func)
                if module.as_ref().map(|m| m.join(".")) == Some("std.net".to_string())
                    && func.name == "async_runtime_pressure_u32" =>
            {
                let mut calls = Vec::new();
                collect_ir_call_paths_in_block(&func.body, &mut calls);
                Some(calls)
            }
            _ => None,
        })
        .expect("std.net.async_runtime_pressure_u32 must be present");
    let call_symbols = out
        .ir
        .items
        .iter()
        .zip(out.item_modules.iter())
        .find_map(|(item, module)| match item {
            aicore::ir::Item::Function(func)
                if module.as_ref().map(|m| m.join(".")) == Some("std.net".to_string())
                    && func.name == "async_runtime_pressure_u32" =>
            {
                let mut calls = Vec::new();
                collect_ir_call_paths_and_symbols_in_block(&func.body, &mut calls);
                Some(calls)
            }
            _ => None,
        })
        .expect("std.net.async_runtime_pressure_u32 symbols must be present");
    let unresolved_async_runtime_calls = out
        .ir
        .items
        .iter()
        .zip(out.item_modules.iter())
        .filter_map(|(item, module)| match item {
            aicore::ir::Item::Function(func) => {
                let mut calls = Vec::new();
                collect_ir_call_paths_in_block(&func.body, &mut calls);
                let unresolved = calls
                    .into_iter()
                    .filter(|call| call == "async_runtime_pressure" || call == "async_shutdown")
                    .collect::<Vec<_>>();
                if unresolved.is_empty() {
                    None
                } else {
                    Some((
                        module
                            .as_ref()
                            .map(|m| m.join("."))
                            .unwrap_or_else(|| "<root>".to_string()),
                        func.name.clone(),
                        unresolved,
                    ))
                }
            }
            _ => None,
        })
        .collect::<Vec<_>>();

    assert!(
        calls.iter().any(|call| call == "std.net.async_runtime_pressure"),
        "std.net.async_runtime_pressure_u32 should call the qualified std.net helper\nmodules={async_runtime_modules:#?}\nrecorded_targets={recorded_targets:#?}\ncalls={calls:#?}"
    );
    assert!(
        call_symbols.iter().any(|(call, symbol)| {
            call == "std.net.async_runtime_pressure" && symbol.is_some()
        }),
        "qualified std.net helper calls should retain their resolved function symbol\ncall_symbols={call_symbols:#?}"
    );
    assert!(
        !calls.iter().any(|call| call == "std.fs.async_runtime_pressure"),
        "std.net.async_runtime_pressure_u32 must not be rebound to std.fs\nmodules={async_runtime_modules:#?}\nrecorded_targets={recorded_targets:#?}\ncalls={calls:#?}"
    );
    assert!(
        unresolved_async_runtime_calls.is_empty(),
        "all ambiguous async runtime control calls should be qualified\nleftovers={unresolved_async_runtime_calls:#?}"
    );
}

#[test]
fn unit_frontend_stamps_inferred_let_types_into_async_ir_only() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
async fn task() -> Int {
    let number = 41;
    let text = "ok";
    number
}

fn main() -> Int {
    let sync_value = 7;
    sync_value
}
"#,
    )
    .expect("write source");

    let out = run_frontend(&path).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diags={:#?}",
        out.diagnostics
    );

    let task_fn = out
        .ir
        .items
        .iter()
        .find_map(|item| match item {
            aicore::ir::Item::Function(func) if func.name == "task" => Some(func),
            _ => None,
        })
        .expect("expected task function item");
    let task_let_types = task_fn
        .body
        .stmts
        .iter()
        .filter_map(|stmt| match stmt {
            aicore::ir::Stmt::Let { ty: Some(ty), .. } => out
                .ir
                .types
                .iter()
                .find(|def| def.id == *ty)
                .map(|def| def.repr.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();

    assert_eq!(
        task_let_types,
        vec!["Int".to_string(), "String".to_string()]
    );

    let main_fn = out
        .ir
        .items
        .iter()
        .find_map(|item| match item {
            aicore::ir::Item::Function(func) if func.name == "main" => Some(func),
            _ => None,
        })
        .expect("expected main function item");
    assert!(
        matches!(
            main_fn.body.stmts.first(),
            Some(aicore::ir::Stmt::Let { ty: None, .. })
        ),
        "non-async let bindings should keep their inferred type off the IR surface\nir={:#?}",
        out.ir
    );
}

#[test]
fn unit_named_arguments_allow_reordered_calls() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
fn connect(host: Int, port: Int, timeout_ms: Int, retry: Bool) -> Int {
    if retry {
        host + port + timeout_ms
    } else {
        0
    }
}

fn main() -> Int {
    connect(timeout_ms: 30, retry: true, host: 10, port: 2)
}
"#,
    )
    .expect("write source");
    let out = run_frontend(&path).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_named_arguments_allow_positional_then_named() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
fn connect(host: Int, port: Int, timeout_ms: Int, retry: Bool) -> Int {
    if retry {
        host + port + timeout_ms
    } else {
        0
    }
}

fn main() -> Int {
    connect(10, port: 2, timeout_ms: 30, retry: true)
}
"#,
    )
    .expect("write source");
    let out = run_frontend(&path).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_named_arguments_unknown_name_reports_suggestion() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
fn connect(host: Int, port: Int, timeout_ms: Int, retry: Bool) -> Int {
    if retry {
        host + port + timeout_ms
    } else {
        0
    }
}

fn main() -> Int {
    connect(host: 10, porrt: 2, timeout_ms: 30, retry: true)
}
"#,
    )
    .expect("write source");
    let out = run_frontend(&path).expect("frontend");
    assert!(
        out.diagnostics
            .iter()
            .any(|d| d.code == "E1213" && d.message.contains("unknown named argument 'porrt'")),
        "diags={:#?}",
        out.diagnostics
    );
    assert!(
        out.diagnostics
            .iter()
            .any(|d| { d.help.iter().any(|h| h.contains("did you mean 'port'")) }),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_named_arguments_reject_positional_after_named() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
fn connect(host: Int, port: Int, timeout_ms: Int, retry: Bool) -> Int {
    if retry {
        host + port + timeout_ms
    } else {
        0
    }
}

fn main() -> Int {
    connect(host: 10, 2, timeout_ms: 30, retry: true)
}
"#,
    )
    .expect("write source");
    let out = run_frontend(&path).expect("frontend");
    assert!(
        out.diagnostics.iter().any(|d| d.code == "E1092"),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_namespace_type_value_shadowing_passes() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;

struct Token {
    x: Int,
}

fn Token(x: Int) -> Int {
    x
}

fn main() -> Int {
    let t = Token { x: 7 };
    Token(t.x)
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_namespace_type_collision_reports_e1100() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;

struct Token {
    x: Int,
}

enum Token {
    A,
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1100"));
}

#[test]
fn unit_parser_recovery_reports_multiple_errors() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");

    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;

fn main() -> Int {
    let x = ;
    let y = ;
    return
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    // The parser recovers after each bad `let`, so both are reported.
    assert!(
        out.diagnostics.iter().filter(|d| d.code == "E1041").count() >= 2,
        "expected multiple diagnostics, got {:#?}",
        out.diagnostics
    );
    // Semantic errors on the partial program would be cascades; only the
    // syntax errors are reported.
    assert!(
        out.diagnostics.iter().all(|d| d.code.as_str() < "E1100"),
        "{:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_generic_function_and_struct_inference_passes() {
    let src = r#"
struct Box[T] { value: T }

fn id[T](x: T) -> T { x }

fn unbox[T](b: Box[T]) -> T { b.value }

fn main() -> Int {
    let b = Box { value: id(41) };
    unbox(b) + 1
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        out.diagnostics.is_empty(),
        "type diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_generic_inference_refines_from_first_use() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
import std.vec;

fn main() -> Int {
    let values = vec.new_vec();
    let values_next = vec.push(values, 41);
    vec.vec_len(values_next)
}
"#,
    )
    .expect("write source");
    let out = run_frontend(&path).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_vec_capacity_apis_typecheck_and_infer() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
import std.vec;

fn main() -> Int {
    let mut values = vec.new_vec_with_capacity(2);
    values = vec.push(values, 1);
    values = vec.reserve(values, 4);
    values = vec.push(values, 2);
    values = vec.shrink_to_fit(values);
    vec.vec_len(values)
}
"#,
    )
    .expect("write source");
    let out = run_frontend(&path).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_assignment_uses_expected_type_for_vec_new_vec() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("main.aic");
    fs::write(
        &path,
        r#"
import std.vec;

fn main() -> Int {
    let mut values: Vec[Int] = vec.new_vec();
    values = vec.new_vec();
    vec.vec_len(values)
}
"#,
    )
    .expect("write source");
    let out = run_frontend(&path).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_generic_constraint_mismatch_reports_e1214() {
    let src = r#"
fn pair_first[T](x: T, y: T) -> T { x }

fn main() -> Int {
    pair_first(1, true)
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1214"));
}

#[test]
fn unit_wrong_generic_arity_reports_e1250() {
    let src = r#"
fn main() -> Int {
    let x: Option[Int, Int] = None;
    0
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1250"));
}

#[test]
fn unit_generic_instantiation_metadata_is_deduped_and_stable() {
    let src = r#"
fn map_option[T](x: Option[T]) -> Option[T] {
    match x {
        Some(v) => Some(v),
        None => None(),
    }
}

fn main() -> Int {
    let first = map_option(Some(41));
    let second = map_option(first);
    match second {
        Some(v) => v,
        None => 0,
    }
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");

    let out1 = check(&ir, &res, "unit.aic");
    assert!(
        out1.diagnostics.is_empty(),
        "type diags={:#?}",
        out1.diagnostics
    );
    let out2 = check(&ir, &res, "unit.aic");
    assert_eq!(
        out1.generic_instantiations, out2.generic_instantiations,
        "instantiation metadata must be deterministic"
    );

    let map_option_instantiations = out1
        .generic_instantiations
        .iter()
        .filter(|inst| {
            inst.kind == aicore::ir::GenericInstantiationKind::Function && inst.name == "map_option"
        })
        .collect::<Vec<_>>();
    assert_eq!(
        map_option_instantiations.len(),
        1,
        "expected deduplicated instantiation"
    );
    assert_eq!(
        map_option_instantiations[0].type_args,
        vec!["Int".to_string()]
    );
}

#[test]
fn unit_frontend_ir_contains_generic_instantiation_metadata() {
    let dir = tempdir().expect("tempdir");
    let source_path = dir.path().join("main.aic");
    fs::write(
        &source_path,
        r#"
fn id[T](x: T) -> T { x }

fn main() -> Int {
    id(41)
}
"#,
    )
    .expect("write source");

    let out = run_frontend(&source_path).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
    assert!(
        out.ir
            .generic_instantiations
            .iter()
            .any(|inst| inst.name == "id" && inst.type_args == vec!["Int".to_string()]),
        "expected concrete generic instantiation in IR"
    );
}

#[test]
fn unit_generic_instantiations_keep_same_named_functions_apart() {
    let dir = tempdir().expect("tempdir");
    let source_path = dir.path().join("main.aic");
    fs::write(
        &source_path,
        r#"
import std.vec;

fn first[T](v: Vec[T]) -> Int { 5 }

fn main() -> Int {
    let v: Vec[Int] = vec.new_vec();
    match vec.first(v) {
        Some(x) => x + first(v),
        None => first(v),
    }
}
"#,
    )
    .expect("write source");

    let out = run_frontend(&source_path).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
    let firsts = out
        .ir
        .generic_instantiations
        .iter()
        .filter(|inst| {
            inst.kind == aicore::ir::GenericInstantiationKind::Function
                && inst.name == "first"
                && inst.type_args == vec!["Int".to_string()]
        })
        .collect::<Vec<_>>();
    assert_eq!(firsts.len(), 2, "instantiations={firsts:#?}");
    assert_ne!(firsts[0].symbol, firsts[1].symbol);
    assert_ne!(firsts[0].mangled, firsts[1].mangled);
    for inst in &firsts {
        let symbol = inst.symbol.expect("function instantiation symbol");
        assert_eq!(inst.mangled, format!("fn_first_x23_{}_SInt", symbol.0));
    }
}

#[test]
fn unit_struct_literal_duplicate_field_reports_e1254() {
    let src = r#"
struct Pair {
    x: Int,
}

fn main() -> Int {
    let p = Pair { x: 1, x: 2 };
    p.x
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1254"));
}

#[test]
fn unit_variant_payload_mismatch_reports_e1216() {
    let src = r#"
enum Response {
    Success(Int),
}

fn main() -> Int {
    let resp = Success(true);
    0
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1216"));
}

#[test]
fn unit_variant_arity_mismatch_reports_e1215() {
    let src = r#"
enum Response {
    Success(Int),
}

fn main() -> Int {
    let resp = Success();
    0
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1215"));
}

#[test]
fn unit_field_access_unknown_member_reports_e1228() {
    let src = r#"
struct Pair {
    x: Int,
}

fn main() -> Int {
    let p = Pair { x: 1 };
    p.y
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1228"));
}

#[test]
fn unit_bool_match_non_exhaustive_reports_e1246() {
    let src = r#"
fn f(x: Bool) -> Int {
    match x {
        true => 1,
    }
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1246"));
}

#[test]
fn unit_result_match_non_exhaustive_reports_e1248() {
    let src = r#"
fn f(x: Result[Int, Int]) -> Int {
    match x {
        Ok(v) => v,
    }
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1248"));
}

#[test]
fn unit_unreachable_match_arm_reports_e1251() {
    let src = r#"
fn f(x: Bool) -> Int {
    match x {
        _ => 1,
        true => 2,
    }
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1251"));
}

#[test]
fn unit_duplicate_pattern_binding_reports_e1252() {
    let src = r#"
fn f(x: Option[Int]) -> Int {
    match x {
        Some(v, v) => v,
        None => 0,
    }
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1252"));
}

#[test]
fn unit_or_pattern_bool_match_is_exhaustive() {
    let src = r#"
fn f(x: Bool) -> Int {
    match x {
        true | false => 1,
    }
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !has_errors(&out.diagnostics),
        "unexpected diagnostics={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_guarded_arm_does_not_satisfy_exhaustiveness() {
    let src = r#"
fn f(x: Bool, allow: Bool) -> Int {
    match x {
        true if allow => 1,
        false => 0,
    }
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1246"));
}

#[test]
fn unit_match_guard_must_be_bool_reports_e1270() {
    let src = r#"
fn f(x: Bool) -> Int {
    match x {
        true if 1 => 1,
        false => 0,
    }
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1270"));
}

#[test]
fn unit_or_pattern_binding_set_mismatch_reports_e1271() {
    let src = r#"
fn f(x: Option[Int]) -> Int {
    match x {
        Some(v) | None => 1,
        _ => 0,
    }
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1271"));
}

#[test]
fn unit_or_pattern_binding_type_mismatch_reports_e1272() {
    let src = r#"
enum Mixed {
    A(Int),
    B(Bool),
}

fn f(x: Mixed) -> Int {
    match x {
        A(v) | B(v) => 1,
    }
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1272"));
}

#[test]
fn unit_or_pattern_redundant_arm_reports_e1251() {
    let src = r#"
fn f(x: Bool) -> Int {
    match x {
        true | false => 1,
        true => 2,
    }
}
"#;
    let ir = lower(src);
    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1251"));
}

#[test]
fn unit_parser_rejects_null_literal_with_e1051() {
    let src = "fn main() -> Int { null }";
    let (_program, diags) = parse(src, "unit.aic");
    assert!(diags.iter().any(|d| d.code == "E1051"));
}

#[test]
fn unit_typecheck_rejects_null_symbol_at_ir_boundary() {
    let mut ir = lower("fn main() -> Int { 0 }");
    let symbol = ir
        .symbols
        .iter_mut()
        .find(|s| matches!(s.kind, aicore::ir::SymbolKind::Function))
        .expect("function symbol");
    symbol.name = "null".to_string();

    let (res, diags) = resolve(&ir, "unit.aic");
    assert!(diags.is_empty(), "resolver diags={diags:#?}");
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1253"));
}

#[test]
fn unit_type_alias_and_const_usage_typechecks() {
    let src = r#"
type Count = Int;
type Score[T] = Result[T, Int];

const BASE: Count = 40;
const BONUS: Count = BASE + 2;

fn wrap(v: Count) -> Score[Count] {
    Ok(v)
}

fn main() -> Count {
    let value: Score[Count] = wrap(BONUS);
    match value {
        Ok(n) => n,
        Err(e) => e,
    }
}
"#;
    let (program, parse_diags) = parse(src, "unit.aic");
    assert!(parse_diags.is_empty(), "parse diags={parse_diags:#?}");
    let ir = build(&program.expect("program"));
    let formatted = format_program(&ir);
    assert!(formatted.contains("type Count = Int;"));
    assert!(formatted.contains("const BONUS: Count = BASE + 2;"));

    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(
        resolve_diags.is_empty(),
        "resolver diags={resolve_diags:#?}"
    );
    let out = check(&ir, &res, "unit.aic");
    assert!(
        !has_errors(&out.diagnostics),
        "typecheck diags={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_codegen_supports_type_alias_and_const_items() {
    let src = r#"
type Count = Int;
type Score[T] = Result[T, Int];

const BASE: Count = 40;
const STEP: Count = 1 + 1;
const READY: Bool = (STEP == 2) && true;
const BONUS: Count = BASE + STEP;
const FINAL: Count = -(-BONUS);

fn wrap(v: Count) -> Score[Count] {
    Ok(v)
}

fn main() -> Count {
    let score: Score[Count] = wrap(FINAL);
    if READY {
        match score {
            Ok(v) => v,
            Err(e) => e,
        }
    } else {
        0
    }
}
"#;
    let ir = lower(src);
    let llvm = emit_llvm(&ir, "unit.aic").expect("emit llvm");
    assert!(
        !llvm.llvm_ir.contains("__aic_type_alias__"),
        "internal type alias pseudo-items must not be emitted as runtime functions"
    );
    assert!(
        !llvm.llvm_ir.contains("__aic_const__"),
        "internal const pseudo-items must not be emitted as runtime functions"
    );
    assert!(llvm.llvm_ir.contains("define i64 @aic_main()"));
}

#[test]
fn unit_codegen_supports_string_equality_and_inequality() {
    let src = r#"
fn main() -> Int {
    let a = "é🙂";
    let b = "é🙂";
    let c = "é😎";
    if a == b && a != c {
        1
    } else {
        0
    }
}
"#;
    let ir = lower(src);
    let llvm = emit_llvm(&ir, "unit.aic").expect("emit llvm");
    assert!(
        llvm.llvm_ir.contains("call i64 @aic_rt_string_compare"),
        "string eq/ne codegen must lower through runtime string comparison helper"
    );
}

#[test]
fn unit_codegen_reports_unsupported_const_initializer_forms() {
    let src = r#"
const BAD: Int = if true { 1 } else { 2 };
fn main() -> Int { BAD }
"#;
    let ir = lower(src);
    let diags = match emit_llvm(&ir, "unit.aic") {
        Ok(_) => panic!("expected codegen failure"),
        Err(diags) => diags,
    };
    assert!(
        diags.iter().any(|d| {
            d.code == "E5023"
                && d.message
                    .contains("const 'BAD' initializer uses unsupported `if` expression")
        }),
        "diags={diags:#?}"
    );
}

#[test]
fn unit_codegen_reports_missing_runtime_lowering_for_intrinsic_declaration() {
    let src = r#"
module std.codegen_intrinsic_test;

intrinsic fn aic_missing_runtime_intrinsic(x: Int) -> Int;

fn main() -> Int {
    aic_missing_runtime_intrinsic(1)
}
"#;
    let ir = lower(src);
    let diags = match emit_llvm(&ir, "unit.aic") {
        Ok(_) => panic!("expected codegen failure"),
        Err(diags) => diags,
    };
    assert!(
        diags.iter().any(|d| {
            d.code == "E5020"
                && d.message.contains(
                    "missing runtime lowering for intrinsic 'aic_missing_runtime_intrinsic'",
                )
        }),
        "diags={diags:#?}"
    );
}

#[test]
fn unit_type_alias_name_is_preserved_in_return_diagnostic() {
    let src = r#"
type Meter = Int;
fn bad() -> Meter {
    true
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(
        resolve_diags.is_empty(),
        "resolver diags={resolve_diags:#?}"
    );
    let out = check(&ir, &res, "unit.aic");
    assert!(out
        .diagnostics
        .iter()
        .any(|d| d.code == "E1202" && d.message.contains("Meter")));
}

#[test]
fn unit_const_initializer_rejects_function_calls() {
    let src = r#"
fn value() -> Int { 1 }
const BAD: Int = value();
fn main() -> Int { BAD }
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(
        resolve_diags.is_empty(),
        "resolver diags={resolve_diags:#?}"
    );
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1287"));
}

#[test]
fn unit_generic_type_alias_arity_is_checked() {
    let src = r#"
type Wrap[T] = Option[T];
fn bad(x: Wrap[Int, Int]) -> Int {
    0
}
"#;
    let ir = lower(src);
    let (res, resolve_diags) = resolve(&ir, "unit.aic");
    assert!(
        resolve_diags.is_empty(),
        "resolver diags={resolve_diags:#?}"
    );
    let out = check(&ir, &res, "unit.aic");
    assert!(out.diagnostics.iter().any(|d| d.code == "E1250"));
}

#[test]
fn unit_error_context_chain_helpers_typecheck() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.io;
import std.fs;
import std.net;
import std.proc;
import std.env;

fn io_code(err: IoError) -> Int {
    match err {
        EndOfInput => 1,
        InvalidInput => 2,
        Io => 3,
    }
}

fn main() -> Int {
    let fs_chain_ctx = with_context(from_fs_error_with_context(NotFound(), "open config"), "bootstrap");
    let chain = error_chain(fs_chain_ctx);

    let score =
        io_code(io_error(from_fs_error_with_context(NotFound(), "open config"))) * 1000 +
        io_code(io_error(from_net_error_with_context(Timeout(), "dial upstream"))) * 100 +
        io_code(io_error(from_proc_error_with_context(InvalidInput(), "spawn child"))) * 10 +
        io_code(io_error(from_env_error_with_context(NotFound(), "load HOME")));

    if chain == "open config -> fs.NotFound -> io.EndOfInput -> bootstrap" {
        score
    } else {
        0
    }
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
}

#[test]
fn unit_io_error_mapping_without_context_remains_compatible() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("src")).expect("mkdir src");
    fs::write(
        root.join("src/main.aic"),
        r#"module app.main;
import std.io;
import std.fs;
import std.net;
import std.proc;
import std.env;

fn io_code(err: IoError) -> Int {
    match err {
        EndOfInput => 1,
        InvalidInput => 2,
        Io => 3,
    }
}

fn main() -> Int {
    io_code(from_fs_error(NotFound())) * 10000 +
    io_code(from_fs_error(InvalidInput())) * 1000 +
    io_code(from_net_error(Timeout())) * 100 +
    io_code(from_proc_error(InvalidInput())) * 10 +
    io_code(from_env_error(NotFound()))
}
"#,
    )
    .expect("write main");

    let out = run_frontend(&root.join("src/main.aic")).expect("frontend");
    assert!(
        !has_errors(&out.diagnostics),
        "diagnostics={:#?}",
        out.diagnostics
    );
}

fn collect_rs_files(root: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|x| x.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }
}

fn extract_diag_codes(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 5 <= bytes.len() {
        if bytes[i] == b'E'
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2].is_ascii_digit()
            && bytes[i + 3].is_ascii_digit()
            && bytes[i + 4].is_ascii_digit()
        {
            out.push(text[i..i + 5].to_string());
            i += 5;
            continue;
        }
        i += 1;
    }
    out
}

#[test]
fn unit_std_bytes_intrinsics_are_runtime_backed_and_public_apis_delegate() {
    let bytes_source = fs::read_to_string("std/bytes.aic").expect("read std/bytes.aic");

    assert_delegate_call(
        &bytes_source,
        "std/bytes.aic",
        "byte_len",
        "aic_bytes_len_intrinsic",
        1,
    );
    assert_delegate_call(
        &bytes_source,
        "std/bytes.aic",
        "to_string_lossy",
        "aic_bytes_to_string_lossy_intrinsic",
        1,
    );
    assert_delegate_call(
        &bytes_source,
        "std/bytes.aic",
        "is_valid_utf8",
        "aic_bytes_is_valid_utf8_intrinsic",
        1,
    );

    assert!(
        bytes_source.contains("aic_string_len_intrinsic(data)"),
        "std/bytes.aic must implement byte_len via string intrinsic"
    );
    assert!(
        bytes_source.contains("aic_string_format_intrinsic(\"{0}{1}\", pieces)"),
        "std/bytes.aic must implement concat via string intrinsic"
    );
    // Backend-lowered intrinsics are signature-only declarations; the code
    // generator provides their implementation (see `aic verify-intrinsics`).
    assert_intrinsic_declaration(
        &bytes_source,
        "std/bytes.aic",
        "aic_bytes_is_valid_utf8_intrinsic",
        1,
    );
    assert_intrinsic_declaration(
        &bytes_source,
        "std/bytes.aic",
        "aic_bytes_to_string_lossy_intrinsic",
        1,
    );
    assert!(
        bytes_source.contains(
            "intrinsic fn aic_bytes_byte_at_intrinsic(data: String, index: Int) -> UInt8;"
        ),
        "std/bytes.aic must declare byte_at runtime intrinsic binding"
    );
    assert!(
        bytes_source.contains(
            "intrinsic fn aic_bytes_from_byte_values_intrinsic(values: Vec[UInt8]) -> String;"
        ),
        "std/bytes.aic must declare from_byte_values runtime intrinsic binding"
    );
    assert!(
        bytes_source.contains(
            "intrinsic fn aic_string_byte_substring_intrinsic(data: String, start: Int, end: Int) -> String;"
        ),
        "std/bytes.aic must declare byte substring runtime intrinsic binding"
    );
    assert!(
        bytes_source.contains("aic_bytes_byte_at_intrinsic(data.data, index)"),
        "std/bytes.aic byte_at must bridge Bytes.data into runtime intrinsic"
    );
    assert!(
        bytes_source.contains("aic_string_byte_substring_intrinsic(data.data, start, end)"),
        "std/bytes.aic byte_slice must use byte substring intrinsic on byte indices"
    );
    assert!(
        bytes_source.contains("fn byte_substring(data: String, start: Int, end: Int) -> String"),
        "std/bytes.aic must expose a public byte substring helper for byte-indexed scanners"
    );
    assert!(
        bytes_source.contains("aic_bytes_from_byte_values_intrinsic(values)"),
        "std/bytes.aic from_byte_values must bridge Vec[UInt8] through runtime intrinsic"
    );
    assert!(
        bytes_source.contains("fn to_byte_values(data: Bytes) -> Vec[UInt8]"),
        "std/bytes.aic must expose byte-vector conversion helper"
    );
    assert!(
        bytes_source.contains("fn byte_at(data: Bytes, index: Int) -> Result[UInt8, BytesError]"),
        "std/bytes.aic byte_at API must expose UInt8 values"
    );
    assert!(
        bytes_source.contains("fn find_byte(data: Bytes, value: UInt8) -> Option[Int]"),
        "std/bytes.aic find_byte API must take UInt8 lookup values"
    );

    assert!(
        !bytes_source.contains("fn aic_bytes_len_intrinsic(data: String) -> Int {\n    0"),
        "std/bytes.aic len intrinsic must not be a constant stub"
    );
    assert!(
        !bytes_source.contains(
            "fn aic_bytes_concat_intrinsic(left: String, right: String) -> String {\n    \"\""
        ),
        "std/bytes.aic concat intrinsic must not be a constant stub"
    );
    assert!(
        !bytes_source
            .contains("fn aic_bytes_is_valid_utf8_intrinsic(data: String) -> Bool {\n    false"),
        "std/bytes.aic UTF-8 intrinsic must not be a constant stub"
    );
    assert!(
        !bytes_source
            .contains("fn aic_bytes_to_string_lossy_intrinsic(data: String) -> String {\n    \"\""),
        "std/bytes.aic lossy intrinsic must not be a constant stub"
    );
}

#[test]
fn unit_std_buffer_intrinsics_are_declared_and_public_apis_delegate() {
    let source = fs::read_to_string("std/buffer.aic").expect("read std/buffer.aic");

    for (wrapper, intrinsic, arity) in [
        ("new_buffer", "aic_buffer_new_intrinsic", 1usize),
        (
            "new_growable_buffer",
            "aic_buffer_new_growable_intrinsic",
            2usize,
        ),
        (
            "buffer_from_bytes",
            "aic_buffer_from_bytes_intrinsic",
            1usize,
        ),
        ("buffer_to_bytes", "aic_buffer_to_bytes_intrinsic", 1usize),
        ("buf_position", "aic_buffer_position_intrinsic", 1usize),
        ("buf_remaining", "aic_buffer_remaining_intrinsic", 1usize),
        ("buf_seek", "aic_buffer_seek_intrinsic", 2usize),
        ("buf_reset", "aic_buffer_reset_intrinsic", 1usize),
        ("buf_close", "aic_buffer_close_intrinsic", 1usize),
        ("buf_read_u8", "aic_buffer_read_u8_intrinsic", 1usize),
        (
            "buf_read_i16_be",
            "aic_buffer_read_i16_be_intrinsic",
            1usize,
        ),
        (
            "buf_read_u16_be",
            "aic_buffer_read_u16_be_intrinsic",
            1usize,
        ),
        (
            "buf_read_i32_be",
            "aic_buffer_read_i32_be_intrinsic",
            1usize,
        ),
        (
            "buf_read_u32_be",
            "aic_buffer_read_u32_be_intrinsic",
            1usize,
        ),
        (
            "buf_read_i64_be",
            "aic_buffer_read_i64_be_intrinsic",
            1usize,
        ),
        (
            "buf_read_u64_be",
            "aic_buffer_read_u64_be_intrinsic",
            1usize,
        ),
        (
            "buf_read_i16_le",
            "aic_buffer_read_i16_le_intrinsic",
            1usize,
        ),
        (
            "buf_read_u16_le",
            "aic_buffer_read_u16_le_intrinsic",
            1usize,
        ),
        (
            "buf_read_i32_le",
            "aic_buffer_read_i32_le_intrinsic",
            1usize,
        ),
        (
            "buf_read_u32_le",
            "aic_buffer_read_u32_le_intrinsic",
            1usize,
        ),
        (
            "buf_read_i64_le",
            "aic_buffer_read_i64_le_intrinsic",
            1usize,
        ),
        (
            "buf_read_u64_le",
            "aic_buffer_read_u64_le_intrinsic",
            1usize,
        ),
        ("buf_read_bytes", "aic_buffer_read_bytes_intrinsic", 2usize),
        (
            "buf_read_cstring",
            "aic_buffer_read_cstring_intrinsic",
            1usize,
        ),
        (
            "buf_read_length_prefixed",
            "aic_buffer_read_length_prefixed_intrinsic",
            1usize,
        ),
        ("buf_write_u8", "aic_buffer_write_u8_intrinsic", 2usize),
        (
            "buf_write_i16_be",
            "aic_buffer_write_i16_be_intrinsic",
            2usize,
        ),
        (
            "buf_write_u16_be",
            "aic_buffer_write_u16_be_intrinsic",
            2usize,
        ),
        (
            "buf_write_i32_be",
            "aic_buffer_write_i32_be_intrinsic",
            2usize,
        ),
        (
            "buf_write_u32_be",
            "aic_buffer_write_u32_be_intrinsic",
            2usize,
        ),
        (
            "buf_write_i64_be",
            "aic_buffer_write_i64_be_intrinsic",
            2usize,
        ),
        (
            "buf_write_u64_be",
            "aic_buffer_write_u64_be_intrinsic",
            2usize,
        ),
        (
            "buf_write_i16_le",
            "aic_buffer_write_i16_le_intrinsic",
            2usize,
        ),
        (
            "buf_write_u16_le",
            "aic_buffer_write_u16_le_intrinsic",
            2usize,
        ),
        (
            "buf_write_i32_le",
            "aic_buffer_write_i32_le_intrinsic",
            2usize,
        ),
        (
            "buf_write_u32_le",
            "aic_buffer_write_u32_le_intrinsic",
            2usize,
        ),
        (
            "buf_write_i64_le",
            "aic_buffer_write_i64_le_intrinsic",
            2usize,
        ),
        (
            "buf_write_u64_le",
            "aic_buffer_write_u64_le_intrinsic",
            2usize,
        ),
        (
            "buf_write_bytes",
            "aic_buffer_write_bytes_intrinsic",
            2usize,
        ),
        (
            "buf_write_cstring",
            "aic_buffer_write_cstring_intrinsic",
            2usize,
        ),
        (
            "buf_write_string_prefixed",
            "aic_buffer_write_string_prefixed_intrinsic",
            2usize,
        ),
        (
            "buf_patch_u16_be",
            "aic_buffer_patch_u16_be_intrinsic",
            3usize,
        ),
        (
            "buf_patch_u32_be",
            "aic_buffer_patch_u32_be_intrinsic",
            3usize,
        ),
        (
            "buf_patch_u64_be",
            "aic_buffer_patch_u64_be_intrinsic",
            3usize,
        ),
        (
            "buf_patch_u16_le",
            "aic_buffer_patch_u16_le_intrinsic",
            3usize,
        ),
        (
            "buf_patch_u32_le",
            "aic_buffer_patch_u32_le_intrinsic",
            3usize,
        ),
        (
            "buf_patch_u64_le",
            "aic_buffer_patch_u64_le_intrinsic",
            3usize,
        ),
    ] {
        assert_delegate_call(&source, "std/buffer.aic", wrapper, intrinsic, arity);
    }

    for (intrinsic, arity) in [
        ("aic_buffer_new_intrinsic", 1usize),
        ("aic_buffer_new_growable_intrinsic", 2usize),
        ("aic_buffer_from_bytes_intrinsic", 1usize),
        ("aic_buffer_to_bytes_intrinsic", 1usize),
        ("aic_buffer_position_intrinsic", 1usize),
        ("aic_buffer_remaining_intrinsic", 1usize),
        ("aic_buffer_seek_intrinsic", 2usize),
        ("aic_buffer_reset_intrinsic", 1usize),
        ("aic_buffer_close_intrinsic", 1usize),
        ("aic_buffer_read_u8_intrinsic", 1usize),
        ("aic_buffer_read_i16_be_intrinsic", 1usize),
        ("aic_buffer_read_u16_be_intrinsic", 1usize),
        ("aic_buffer_read_i32_be_intrinsic", 1usize),
        ("aic_buffer_read_u32_be_intrinsic", 1usize),
        ("aic_buffer_read_i64_be_intrinsic", 1usize),
        ("aic_buffer_read_u64_be_intrinsic", 1usize),
        ("aic_buffer_read_i16_le_intrinsic", 1usize),
        ("aic_buffer_read_u16_le_intrinsic", 1usize),
        ("aic_buffer_read_i32_le_intrinsic", 1usize),
        ("aic_buffer_read_u32_le_intrinsic", 1usize),
        ("aic_buffer_read_i64_le_intrinsic", 1usize),
        ("aic_buffer_read_u64_le_intrinsic", 1usize),
        ("aic_buffer_read_bytes_intrinsic", 2usize),
        ("aic_buffer_read_cstring_intrinsic", 1usize),
        ("aic_buffer_read_length_prefixed_intrinsic", 1usize),
        ("aic_buffer_write_u8_intrinsic", 2usize),
        ("aic_buffer_write_i16_be_intrinsic", 2usize),
        ("aic_buffer_write_u16_be_intrinsic", 2usize),
        ("aic_buffer_write_i32_be_intrinsic", 2usize),
        ("aic_buffer_write_u32_be_intrinsic", 2usize),
        ("aic_buffer_write_i64_be_intrinsic", 2usize),
        ("aic_buffer_write_u64_be_intrinsic", 2usize),
        ("aic_buffer_write_i16_le_intrinsic", 2usize),
        ("aic_buffer_write_u16_le_intrinsic", 2usize),
        ("aic_buffer_write_i32_le_intrinsic", 2usize),
        ("aic_buffer_write_u32_le_intrinsic", 2usize),
        ("aic_buffer_write_i64_le_intrinsic", 2usize),
        ("aic_buffer_write_u64_le_intrinsic", 2usize),
        ("aic_buffer_write_bytes_intrinsic", 2usize),
        ("aic_buffer_write_cstring_intrinsic", 2usize),
        ("aic_buffer_write_string_prefixed_intrinsic", 2usize),
        ("aic_buffer_patch_u16_be_intrinsic", 3usize),
        ("aic_buffer_patch_u32_be_intrinsic", 3usize),
        ("aic_buffer_patch_u64_be_intrinsic", 3usize),
        ("aic_buffer_patch_u16_le_intrinsic", 3usize),
        ("aic_buffer_patch_u32_le_intrinsic", 3usize),
        ("aic_buffer_patch_u64_le_intrinsic", 3usize),
    ] {
        assert_intrinsic_declaration(&source, "std/buffer.aic", intrinsic, arity);
    }

    assert!(
        source.contains(
            "fn buf_peek_u8(buf: ByteBuffer, position: Int) -> Result[UInt8, BufferError]"
        ),
        "std/buffer.aic must expose buf_peek_u8 random-access helper"
    );
    assert!(
        source.contains("fn buf_read_i16_be(buf: ByteBuffer) -> Result[Int16, BufferError]"),
        "std/buffer.aic must expose typed signed 16-bit read helper"
    );
    assert!(
        source.contains("fn buf_read_u32_le(buf: ByteBuffer) -> Result[UInt32, BufferError]"),
        "std/buffer.aic must expose typed unsigned 32-bit read helper"
    );
    assert!(
        source.contains(
            "fn buf_write_u64_be(buf: ByteBuffer, value: UInt64) -> Result[(), BufferError]"
        ),
        "std/buffer.aic must expose typed unsigned 64-bit write helper"
    );
    assert!(
        source.contains("fn buf_size(buf: ByteBuffer) -> Int"),
        "std/buffer.aic must expose buf_size helper"
    );
    assert!(
        source.contains("fn buf_slice(buf: ByteBuffer, start: Int, length: Int) -> Result[ByteBuffer, BufferError]"),
        "std/buffer.aic must expose buf_slice helper"
    );
    assert!(
        source.contains("fn buf_read_u16_be(buf: ByteBuffer) -> Result[UInt16, BufferError]"),
        "std/buffer.aic must expose unsigned read helpers"
    );
    assert!(
        source.contains(
            "fn buf_write_u32_le(buf: ByteBuffer, value: UInt32) -> Result[(), BufferError]"
        ),
        "std/buffer.aic must expose unsigned write helpers"
    );
    assert!(
        source.contains("fn buf_patch_u32_be(buf: ByteBuffer, offset: Int, value: UInt32) -> Result[(), BufferError]"),
        "std/buffer.aic must expose patch-at-offset helpers"
    );
    assert!(
        source.contains("let _restore = buf_seek(buf, current);"),
        "std/buffer.aic buf_peek_u8 must restore cursor position after peeking"
    );
    assert!(
        source.contains("let sliced = byte_slice(raw, start, end);"),
        "std/buffer.aic buf_slice must compose through std.bytes byte_slice"
    );
}

#[test]
fn unit_std_buffer_u32_wrapper_surface_and_conversion_boundaries_are_declared() {
    let source = fs::read_to_string("std/buffer.aic").expect("read std/buffer.aic");

    for signature in [
        "type BufferCapacityU32 = UInt32;",
        "type BufferOffsetU32 = UInt32;",
        "type BufferCountU32 = UInt32;",
        "fn new_buffer_u32(capacity: BufferCapacityU32) -> Result[ByteBuffer, BufferError]",
        "fn new_growable_buffer_u32(",
        "initial_capacity: BufferCapacityU32,",
        "max_capacity: BufferCapacityU32,",
        ") -> Result[ByteBuffer, BufferError] {",
        "fn buf_position_u32(buf: ByteBuffer) -> Result[BufferOffsetU32, BufferError]",
        "fn buf_remaining_u32(buf: ByteBuffer) -> Result[BufferCountU32, BufferError]",
        "fn buf_size_u32(buf: ByteBuffer) -> Result[BufferCountU32, BufferError]",
        "fn buf_seek_u32(buf: ByteBuffer, position: BufferOffsetU32) -> Result[(), BufferError]",
        "fn buf_read_bytes_u32(buf: ByteBuffer, count: BufferCountU32) -> Result[Bytes, BufferError]",
        "fn buf_slice_u32(",
        "start: BufferOffsetU32,",
        "length: BufferCountU32,",
    ] {
        assert!(
            source.contains(signature),
            "std/buffer.aic must expose u32 wrapper API surface: {signature}"
        );
    }

    for boundary_ref in [
        "fn buffer_u32_to_int(value: UInt32) -> Result[Int, BufferError]",
        "fn buffer_int_to_u32(value: Int) -> Result[UInt32, BufferError]",
        "match buffer_u32_to_int(",
        "Err(InvalidInput())",
    ] {
        assert!(
            source.contains(boundary_ref),
            "std/buffer.aic must include deterministic u32/int conversion-boundary reference: {boundary_ref}"
        );
    }

    for compatibility_surface in [
        "fn new_buffer(capacity: Int) -> ByteBuffer",
        "fn new_growable_buffer(initial_capacity: Int, max_capacity: Int) -> Result[ByteBuffer, BufferError]",
        "fn buf_position(buf: ByteBuffer) -> Int",
        "fn buf_size(buf: ByteBuffer) -> Int",
        "fn buf_seek(buf: ByteBuffer, position: Int) -> Result[(), BufferError]",
        "fn buf_read_bytes(buf: ByteBuffer, count: Int) -> Result[Bytes, BufferError]",
        "fn buf_slice(buf: ByteBuffer, start: Int, length: Int) -> Result[ByteBuffer, BufferError]",
    ] {
        assert!(
            source.contains(compatibility_surface),
            "std/buffer.aic must preserve legacy Int compatibility surface: {compatibility_surface}"
        );
    }
}

#[test]
fn unit_std_fs_bytes_apis_bridge_bytes_at_intrinsic_boundary() {
    let fs_source = fs::read_to_string("std/fs.aic").expect("read std/fs.aic");

    assert!(
        fs_source.contains("fn aic_fs_read_bytes_intrinsic(path: String) -> Result[String, FsError] effects { fs }"),
        "std/fs.aic read_bytes intrinsic must use runtime String payload"
    );
    assert!(
        fs_source.contains("fn aic_fs_write_bytes_intrinsic(path: String, content: String) -> Result[Bool, FsError] effects { fs }"),
        "std/fs.aic write_bytes intrinsic must use runtime String payload"
    );
    assert!(
        fs_source.contains("fn aic_fs_append_bytes_intrinsic(path: String, content: String) -> Result[Bool, FsError] effects { fs }"),
        "std/fs.aic append_bytes intrinsic must use runtime String payload"
    );
    assert!(
        fs_source.contains("Ok(data) => Ok(Bytes { data: data })"),
        "std/fs.aic read_bytes must wrap runtime String into Bytes"
    );
    assert!(
        fs_source.contains("aic_fs_write_bytes_intrinsic(path, content.data)"),
        "std/fs.aic write_bytes must pass Bytes.data into runtime intrinsic"
    );
    assert!(
        fs_source.contains("aic_fs_append_bytes_intrinsic(path, content.data)"),
        "std/fs.aic append_bytes must pass Bytes.data into runtime intrinsic"
    );
    assert_intrinsic_declaration(&fs_source, "std/fs.aic", "aic_fs_read_bytes_intrinsic", 1);
}

#[test]
fn unit_std_net_bytes_apis_bridge_bytes_at_intrinsic_boundary() {
    let net_source = fs::read_to_string("std/net.aic").expect("read std/net.aic");
    assert!(
        net_source.contains("Cancelled,"),
        "std/net.aic NetError must expose Cancelled variant for async lifecycle classification"
    );

    assert!(
        net_source.contains("fn aic_net_tcp_send_intrinsic(handle: Int, payload: String) -> Result[Int, NetError] effects { net }"),
        "std/net.aic tcp_send intrinsic must use runtime String payload"
    );
    assert!(
        net_source.contains("fn aic_net_tcp_recv_intrinsic(handle: Int, max_bytes: Int, timeout_ms: Int) -> Result[String, NetError] effects { net }"),
        "std/net.aic tcp_recv intrinsic must use runtime String payload"
    );
    assert!(
        net_source.contains("fn aic_net_udp_send_to_intrinsic(handle: Int, addr: String, payload: String) -> Result[Int, NetError] effects { net }"),
        "std/net.aic udp_send_to intrinsic must use runtime String payload"
    );
    assert!(
        net_source.contains("fn aic_net_async_send_submit_intrinsic(handle: Int, payload: String) -> Result[AsyncIntOp, NetError] effects { net, concurrency }"),
        "std/net.aic async send intrinsic must use runtime String payload"
    );
    assert!(
        net_source.contains("fn aic_net_async_wait_string_intrinsic(op: AsyncStringOp, timeout_ms: Int) -> Result[String, NetError] effects { net, concurrency }"),
        "std/net.aic async wait intrinsic must use runtime String payload"
    );
    assert!(
        net_source.contains("fn aic_net_async_cancel_int_intrinsic(op: AsyncIntOp) -> Result[Bool, NetError] effects { net, concurrency }"),
        "std/net.aic async cancel int intrinsic must expose typed bool status"
    );
    assert!(
        net_source.contains("fn aic_net_async_cancel_string_intrinsic(op: AsyncStringOp) -> Result[Bool, NetError] effects { net, concurrency }"),
        "std/net.aic async cancel string intrinsic must expose typed bool status"
    );
    assert!(
        net_source.contains("fn aic_net_async_pressure_intrinsic() -> Result[AsyncRuntimePressure, NetError] effects { net, concurrency }"),
        "std/net.aic async pressure intrinsic must expose typed runtime-pressure snapshots"
    );

    assert!(
        net_source.contains("aic_net_tcp_send_intrinsic(stream.handle, payload.data)"),
        "std/net.aic tcp_send must pass Bytes.data"
    );
    assert!(
        net_source.contains("aic_net_udp_send_to_intrinsic(socket.handle, addr, payload.data)"),
        "std/net.aic udp_send_to must pass Bytes.data"
    );
    assert!(
        net_source.contains("aic_net_async_send_submit_intrinsic(stream.handle, payload.data)"),
        "std/net.aic async_tcp_send_submit must pass Bytes.data"
    );
    assert!(
        net_source.contains(
            "let raw = aic_net_tcp_recv_intrinsic(stream.handle, max_bytes, timeout_ms);"
        ),
        "std/net.aic tcp_recv must bridge runtime String to Bytes"
    );
    assert!(
        net_source.contains("let raw = aic_net_async_wait_string_intrinsic(op, timeout_ms);"),
        "std/net.aic async_wait_string must bridge runtime String to Bytes"
    );
    assert!(
        net_source.contains("aic_net_async_cancel_int_intrinsic(op)"),
        "std/net.aic async_cancel_int must delegate to intrinsic"
    );
    assert!(
        net_source.contains("aic_net_async_cancel_string_intrinsic(op)"),
        "std/net.aic async_cancel_string must delegate to intrinsic"
    );
    assert!(
        net_source.contains("fn async_runtime_pressure() -> Result[AsyncRuntimePressure, NetError] effects { net, concurrency }"),
        "std/net.aic must expose async_runtime_pressure helper"
    );
    assert!(
        net_source.contains("aic_net_async_pressure_intrinsic()"),
        "std/net.aic async_runtime_pressure must delegate to intrinsic"
    );
    assert!(
        net_source.contains(
            "fn async_poll_int(op: AsyncIntOp) -> Result[Option[Int], NetError] effects { net, concurrency }"
        ),
        "std/net.aic must expose async_poll_int helper"
    );
    assert!(
        net_source.contains("Timeout => Ok(None()),"),
        "std/net.aic async poll helpers must map timeout to Option::None"
    );
    assert!(
        net_source.contains(
            "fn async_wait_many_int(\n    ops: Vec[AsyncIntOp],\n    timeout_ms: Int,\n) -> Result[AsyncIntSelection, NetError] effects { net, concurrency, time }"
        ),
        "std/net.aic must expose async_wait_many_int selection helper"
    );
    assert!(
        net_source.contains(
            "fn async_wait_many_string(\n    ops: Vec[AsyncStringOp],\n    timeout_ms: Int,\n) -> Result[AsyncStringSelection, NetError] effects { net, concurrency, time }"
        ),
        "std/net.aic must expose async_wait_many_string selection helper"
    );
    assert!(
        net_source.contains(
            "fn async_wait_any_int(\n    op1: AsyncIntOp,\n    op2: AsyncIntOp,\n    timeout_ms: Int,\n) -> Result[AsyncIntSelection, NetError] effects { net, concurrency, time }"
        ),
        "std/net.aic must expose async_wait_any_int selection helper"
    );
    assert!(
        net_source.contains(
            "fn async_wait_any_string(\n    op1: AsyncStringOp,\n    op2: AsyncStringOp,\n    timeout_ms: Int,\n) -> Result[AsyncStringSelection, NetError] effects { net, concurrency, time }"
        ),
        "std/net.aic must expose async_wait_any_string selection helper"
    );
    assert!(
        net_source.contains("let ops = aic_vec_push_intrinsic(aic_vec_of_intrinsic(op1), op2);"),
        "std/net.aic wait-any wrappers must construct op vectors via intrinsics"
    );
    assert!(
        net_source.contains("async_wait_many_int(ops, timeout_ms)"),
        "std/net.aic async_wait_any_int must delegate to async_wait_many_int wrapper"
    );
    assert!(
        net_source.contains("async_wait_many_string(ops, timeout_ms)"),
        "std/net.aic async_wait_any_string must delegate to async_wait_many_string wrapper"
    );
    assert!(
        !net_source.contains("fn aic_net_tcp_send_intrinsic(handle: Int, payload: String) -> Result[Int, NetError] effects { net } {"),
        "std/net.aic tcp_send intrinsic must remain declaration-only"
    );
    assert!(
        !net_source.contains("fn aic_net_async_wait_string_intrinsic(op: AsyncStringOp, timeout_ms: Int) -> Result[String, NetError] effects { net, concurrency } {"),
        "std/net.aic async wait intrinsic must remain declaration-only"
    );
}

#[test]
fn unit_runtime_handle_limits_are_env_configurable_and_documented() {
    let rt_part01 = fs::read_to_string("src/codegen/runtime/part01.c")
        .expect("read src/codegen/runtime/part01.c");
    let rt_part03 = fs::read_to_string("src/codegen/runtime/part03.c")
        .expect("read src/codegen/runtime/part03.c");
    let rt_part04 = fs::read_to_string("src/codegen/runtime/part04.c")
        .expect("read src/codegen/runtime/part04.c");

    {
        let key = "AIC_RT_LIMIT_FS_FILES";
        assert!(
            rt_part01.contains(key),
            "runtime fs layer must expose {key} env override"
        );
    }
    for key in [
        "AIC_RT_LIMIT_PROC_HANDLES",
        "AIC_RT_LIMIT_CONC_TASKS",
        "AIC_RT_LIMIT_CONC_CHANNELS",
        "AIC_RT_LIMIT_CONC_MUTEXES",
        "AIC_RT_LIMIT_CONC_ARCS",
    ] {
        assert!(
            rt_part03.contains(key),
            "runtime proc/concurrency layer must expose {key} env override"
        );
    }
    for key in [
        "AIC_RT_LIMIT_NET_HANDLES",
        "AIC_RT_LIMIT_NET_ASYNC_OPS",
        "AIC_RT_LIMIT_NET_ASYNC_QUEUE",
        "AIC_RT_LIMIT_NET_ASYNC_WORKERS",
        "AIC_RT_LIMIT_TLS_HANDLES",
        "AIC_RT_LIMIT_TLS_ASYNC_OPS",
    ] {
        assert!(
            rt_part04.contains(key),
            "runtime net/tls layer must expose {key} env override"
        );
    }

    let io_api_doc =
        fs::read_to_string("docs/io-api-reference.md").expect("read docs/io-api-reference.md");
    assert!(
        io_api_doc.contains("Runtime handle limits are configurable at process start"),
        "io api reference must document runtime handle-limit configuration"
    );
    assert!(
        io_api_doc.contains("Capacity planning baseline: set `AIC_RT_LIMIT_NET_ASYNC_OPS`"),
        "io api reference must include capacity planning guidance for async runtime limits"
    );
}

#[test]
fn unit_client_runtime_sustained_load_suite_is_wired_and_documented() {
    let exec_tests =
        fs::read_to_string("tests/execution_tests.rs").expect("read tests/execution_tests.rs");
    for test_name in [
        "fn exec_runtime_net_async_lifecycle_sustained_churn_is_leak_free()",
        "fn exec_runtime_net_async_multi_worker_service_load_is_stable()",
        "fn exec_runtime_tls_async_lifecycle_sustained_churn_is_leak_free()",
        "fn exec_runtime_pool_churn_sustained_cycles_are_leak_free()",
    ] {
        assert!(
            exec_tests.contains(test_name),
            "execution suite must include sustained-load regression coverage: {test_name}"
        );
    }

    let net_doc = fs::read_to_string("docs/io-runtime/net-time-rand.md")
        .expect("read docs/io-runtime/net-time-rand.md");
    assert!(
        net_doc.contains("Sustained-load lifecycle verification is CI-gated"),
        "net runtime docs must describe sustained-load lifecycle verification"
    );
    assert!(
        net_doc.contains("exec_runtime_net_async_lifecycle_sustained_churn_is_leak_free"),
        "net runtime docs must reference net sustained-load test"
    );
    assert!(
        net_doc.contains("exec_runtime_net_async_multi_worker_service_load_is_stable"),
        "net runtime docs must reference multi-worker async net sustained-load test"
    );
    assert!(
        net_doc.contains("exec_runtime_tls_async_lifecycle_sustained_churn_is_leak_free"),
        "net runtime docs must reference tls sustained-load test"
    );

    let pool_doc = fs::read_to_string("docs/io-runtime/connection-pool.md")
        .expect("read docs/io-runtime/connection-pool.md");
    assert!(
        pool_doc.contains("exec_runtime_pool_churn_sustained_cycles_are_leak_free"),
        "pool runtime docs must reference sustained churn regression test"
    );
}

#[test]
fn unit_map_set_key_support_is_documented_and_execution_covered() {
    let exec_tests =
        fs::read_to_string("tests/execution_tests.rs").expect("read tests/execution_tests.rs");
    for test_name in [
        "fn exec_map_int_string_key_ops_are_deterministic()",
        "fn exec_map_bool_int_key_ops_are_deterministic()",
        "fn exec_map_bytes_value_shape_is_supported()",
        "fn exec_set_int_ops_are_deterministic()",
        "fn exec_set_bool_ops_are_deterministic()",
        "fn exec_set_float_keys_report_explicit_unsupported_key_diagnostic()",
    ] {
        assert!(
            exec_tests.contains(test_name),
            "execution coverage must include map/set scalar-key support and unsupported-key diagnostics: {test_name}"
        );
    }

    let backend_tests = fs::read_to_string("tests/map_backend_expansion_tests.rs")
        .expect("read tests/map_backend_expansion_tests.rs");
    for test_name in [
        "fn map_u64_bool_backend_paths_work()",
        "fn map_bytes_string_backend_paths_work()",
        "fn map_string_bytes_backend_paths_work()",
    ] {
        assert!(
            backend_tests.contains(test_name),
            "backend coverage must include expanded map/set key and value support: {test_name}"
        );
    }

    let generic_tests =
        fs::read_to_string("tests/generic_map_tests.rs").expect("read tests/generic_map_tests.rs");
    for test_name in [
        "fn keys_and_values_of_any_data_type()",
        "fn the_order_is_the_same_in_each_run_and_for_each_hash()",
        "fn types_that_cannot_be_stored_have_a_diagnostic()",
    ] {
        assert!(
            generic_tests.contains(test_name),
            "map tests must cover keys and values of any data type: {test_name}"
        );
    }

    for path in [
        "docs/io-api-reference.md",
        "docs/reference/maps-and-sets.md",
    ] {
        let text = fs::read_to_string(path).expect("read the page about maps");
        assert!(
            text.contains("needs `Hash` and `Eq`") && text.contains("`E1361`"),
            "{path} must say which types can be keys"
        );
    }
}

fn json_value_text_for_matching(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => String::new(),
        serde_json::Value::Bool(value) => value.to_string(),
        serde_json::Value::Number(value) => value.to_string(),
        serde_json::Value::String(value) => value.to_ascii_lowercase(),
        serde_json::Value::Array(values) => values
            .iter()
            .map(json_value_text_for_matching)
            .collect::<Vec<_>>()
            .join(" "),
        serde_json::Value::Object(map) => {
            let mut text = String::new();
            for (key, value) in map {
                text.push_str(&key.to_ascii_lowercase());
                text.push(' ');
                text.push_str(&json_value_text_for_matching(value));
                text.push(' ');
            }
            text
        }
    }
}

fn json_has_object_with_terms(value: &serde_json::Value, required_terms: &[&str]) -> bool {
    match value {
        serde_json::Value::Object(map) => {
            let mut object_text = String::new();
            for (key, value) in map {
                object_text.push_str(&key.to_ascii_lowercase());
                object_text.push(' ');
                object_text.push_str(&json_value_text_for_matching(value));
                object_text.push(' ');
            }
            if required_terms
                .iter()
                .all(|term| object_text.contains(&term.to_ascii_lowercase()))
            {
                return true;
            }
            map.values()
                .any(|child| json_has_object_with_terms(child, required_terms))
        }
        serde_json::Value::Array(values) => values
            .iter()
            .any(|child| json_has_object_with_terms(child, required_terms)),
        _ => false,
    }
}

#[test]
fn unit_wave5a_numeric_api_adoption_markdown_has_required_policy_markers() {
    let markdown = fs::read_to_string("docs/numeric-api-adoption-wave5.md")
        .expect("read docs/numeric-api-adoption-wave5.md");

    for marker in [
        "# Wave 5A Numeric API Adoption Matrix (`#330`)",
        "Machine-readable matrix: `docs/numeric-api-adoption-wave5.json`",
        "Use `USize` for in-process count/length/capacity/index domains.",
        "frame lengths and protocol byte counts: `UInt32`",
        "network ports and compact protocol codes: `UInt16`",
        "`Float` is a compatibility alias of `Float64`.",
        "Mixed-width float operations are rejected by type policy",
        "### `std.buffer` Frame Length Domain",
        "### `std.net` Port Domain",
    ] {
        assert!(
            markdown.contains(marker),
            "docs/numeric-api-adoption-wave5.md missing required marker: {marker}"
        );
    }

    for issue in ["#331", "#332", "#333"] {
        assert!(
            markdown.contains(issue),
            "docs/numeric-api-adoption-wave5.md must reference follow-up issue {issue}"
        );
    }
}

#[test]
fn unit_wave5a_numeric_api_adoption_json_has_required_rows_and_follow_up_links() {
    let manifest_text = fs::read_to_string("docs/numeric-api-adoption-wave5.json")
        .expect("read docs/numeric-api-adoption-wave5.json");
    let manifest: serde_json::Value =
        serde_json::from_str(&manifest_text).expect("parse numeric api adoption wave5 json");

    for issue in ["#331", "#332", "#333"] {
        assert!(
            manifest_text.contains(issue),
            "docs/numeric-api-adoption-wave5.json must reference follow-up issue {issue}"
        );
    }

    assert!(
        json_has_object_with_terms(
            &manifest,
            &["std.buffer", "buffer.frame_length_count_domain"]
        ),
        "docs/numeric-api-adoption-wave5.json must include std.buffer frame-length decision rows"
    );
    assert!(
        json_has_object_with_terms(&manifest, &["std.net", "net.port_domain", "uint16"]),
        "docs/numeric-api-adoption-wave5.json must include std.net port-domain decision rows"
    );
}

#[test]
fn unit_wave5d_docs_examples_and_command_policy_markers_are_present() {
    let migration_doc = fs::read_to_string("docs/fixed-width-primitives-migration.md")
        .expect("read docs/fixed-width-primitives-migration.md");
    let adoption_doc = fs::read_to_string("docs/numeric-api-adoption-wave5.md")
        .expect("read docs/numeric-api-adoption-wave5.md");
    let contributing_doc =
        fs::read_to_string("docs/contributing.md").expect("read docs/contributing.md");
    let io_doc =
        fs::read_to_string("docs/io-api-reference.md").expect("read docs/io-api-reference.md");
    let implementation_doc = fs::read_to_string("docs/ai-agent-implementation.md")
        .expect("read docs/ai-agent-implementation.md");
    let examples_ci =
        fs::read_to_string("scripts/ci/examples.sh").expect("read scripts/ci/examples.sh");

    for marker in [
        "## Wave 5D command-style contract (`#333`)",
        "cargo test --locked --test <target>",
        "make test-command-style-guard",
        "examples/data/wave5_numeric_end_to_end.aic",
        "examples/data/wave5_migration_buffer_u32.aic",
    ] {
        assert!(
            migration_doc.contains(marker),
            "docs/fixed-width-primitives-migration.md missing Wave 5D marker: {marker}"
        );
    }

    for marker in [
        "#### Wave 5D Command-Style Policy (`#333`)",
        "cargo test --locked --test <target>",
        "make test-command-style-guard",
        "examples/data/wave5_numeric_end_to_end.aic",
        "examples/data/wave5_migration_buffer_u32.aic",
    ] {
        assert!(
            adoption_doc.contains(marker),
            "docs/numeric-api-adoption-wave5.md missing Wave 5D marker: {marker}"
        );
    }

    for marker in [
        "### Canonical Cargo Test Command Style (Wave 5D, `#333`)",
        "cargo test --locked --test <target> ...",
        "cargo test --locked --test <target> -- --exact <case_name>",
        "make test-command-style-guard",
        "examples/data/wave5_numeric_end_to_end.aic",
        "examples/data/wave5_migration_buffer_u32.aic",
    ] {
        assert!(
            contributing_doc.contains(marker),
            "docs/contributing.md missing Wave 5D marker: {marker}"
        );
    }

    assert!(
        io_doc.contains("## Wave 5D Migration Notes (`#333`)"),
        "docs/io-api-reference.md missing Wave 5D section marker"
    );
    assert!(
        implementation_doc.contains("## Wave 5D Migration Markers (`#333`)"),
        "docs/ai-agent-implementation.md missing Wave 5D section marker"
    );

    for marker in [
        "unit_wave5d_docs_examples_and_command_policy_markers_are_present",
        "wave5d_numeric_docs_examples_and_ci_policy_are_consistent",
    ] {
        assert!(
            io_doc.contains(marker),
            "docs/io-api-reference.md missing Wave 5D marker: {marker}"
        );
        assert!(
            implementation_doc.contains(marker),
            "docs/ai-agent-implementation.md missing Wave 5D marker: {marker}"
        );
    }

    for example in [
        "examples/data/wave5_numeric_end_to_end.aic",
        "examples/data/wave5_migration_buffer_u32.aic",
    ] {
        assert!(
            examples_ci.contains(&format!("\"{example}\"")),
            "scripts/ci/examples.sh must include Wave 5D example path: {example}"
        );
    }

    for run_marker in [
        "expect_run_value \"examples/data/wave5_numeric_end_to_end.aic\" \"42\"",
        "expect_run_value \"examples/data/wave5_migration_buffer_u32.aic\" \"42\"",
    ] {
        assert!(
            examples_ci.contains(run_marker),
            "scripts/ci/examples.sh must include deterministic Wave 5D run assertion: {run_marker}"
        );
    }
}
