//! The clauses of an `extern` function.
//!
//! C code checks no clause, so the program does it at the border: `requires` before the C
//! function runs, and `ensures` right after it. An `extern` function with a clause becomes a
//! function of the program with these checks, which calls the C function under a name of its
//! own. All calls reach the checks this way, also those through a function value.
//!
//! An `ensures` clause is a claim about code that the compiler does not see. The proofs of
//! the callers count on it, so its check stays in each build.

use super::{constructors::Constructors, failed_elements, names, old, text, IdAlloc};
use crate::ir;

/// Starts the name that a C function has behind its checks: the number of the function that
/// checks the clauses and the name in C follow.
const C_FUNCTION_PREFIX: &str = "__aic_c_";

/// The function with the checks and the name in C, for the `name` of a C function that has
/// clauses.
pub(crate) fn behind_checks(name: &str) -> Option<(ir::SymbolId, &str)> {
    let (symbol, name) = name.strip_prefix(C_FUNCTION_PREFIX)?.split_once('_')?;
    Some((ir::SymbolId(symbol.parse().ok()?), name))
}

/// Whether the program checks clauses of `func` around a call of C code.
pub(super) fn is_checked(func: &ir::Function) -> bool {
    func.is_extern && (func.requires.is_some() || func.ensures.is_some())
}

/// Makes `func` check its clauses, and returns the C function that it calls. `None` when it
/// is no `extern` function, or has no clause.
pub(super) fn lower(
    func: &mut ir::Function,
    constructors: &Constructors,
    alloc: &mut IdAlloc,
) -> Option<ir::Function> {
    if !is_checked(func) {
        return None;
    }
    let c_function = ir::Function {
        symbol: ir::SymbolId(alloc.next_symbol()),
        name: format!("{C_FUNCTION_PREFIX}{}_{}", func.symbol.0, func.name),
        requires: None,
        ensures: None,
        requires_clause_count: 0,
        ensures_clause_count: 0,
        ..func.clone()
    };
    func.is_extern = false;
    func.extern_abi = None;

    let span = func.span;
    let requires = func.requires_clauses().into_iter().cloned();
    let requires = requires.collect::<Vec<_>>();
    let ensures = func.ensures_clauses().into_iter().cloned();
    let mut ensures = ensures.collect::<Vec<_>>();
    let mut stmts = Vec::new();
    for clause in &requires {
        stmts.push(check(clause, "requires", None, func, constructors, alloc));
    }
    let texts = ensures.iter().map(text::expr).collect::<Vec<_>>();
    // After the `requires` clauses, which `old(a / b)` can count on.
    stmts.extend(ensures.iter_mut().flat_map(old::take_old_values));

    let result = ir::SymbolId(alloc.next_symbol());
    let result_name = format!("__aic_result_{}", result.0);
    stmts.push(ir::Stmt::Let {
        symbol: result,
        name: result_name.clone(),
        mutable: false,
        ty: Some(func.ret_type),
        pattern: None,
        expr: call(func, &c_function, alloc),
        span,
    });
    for (clause, text) in ensures.iter().zip(texts) {
        let result = Some((result_name.as_str(), text));
        stmts.push(check(clause, "ensures", result, func, constructors, alloc));
    }
    func.body.stmts = stmts;
    func.body.tail = Some(Box::new(ir::Expr {
        node: ir::NodeId(alloc.next_moved_node()),
        kind: ir::ExprKind::Var(result_name),
        span,
    }));
    Some(c_function)
}

/// The check of `clause`. `result` has the name of the result in the program, and the text of
/// the clause as the source has it.
fn check(
    clause: &ir::Expr,
    kind: &str,
    result: Option<(&str, String)>,
    func: &ir::Function,
    constructors: &Constructors,
    alloc: &mut IdAlloc,
) -> ir::Stmt {
    let mut copy = super::clone_expr(clause, alloc);
    let text = match result {
        Some((name, text)) => {
            names::name_result(&mut copy, name);
            text
        }
        None => text::expr(clause),
    };
    constructors.check_in(&mut copy, alloc);
    // The panic names the place of the call, so the text says which clause it is.
    let message = super::contract_message(kind, &func.name);
    let message = format!("{message}, a C function: `{text}` is false");
    failed_elements::name_failed_elements(&mut copy, &message, alloc);
    ir::Stmt::Assert {
        expr: copy,
        message,
        span: clause.span,
    }
}

/// The call of `c_function` with the parameters of `func`.
fn call(func: &ir::Function, c_function: &ir::Function, alloc: &mut IdAlloc) -> ir::Expr {
    let span = func.span;
    let mut name = |name: &str| ir::Expr {
        node: ir::NodeId(alloc.next_node()),
        kind: ir::ExprKind::Var(name.to_string()),
        span,
    };
    let callee = Box::new(name(&c_function.name));
    let args = func.params.iter().map(|param| name(&param.name));
    let args = args.collect();
    ir::Expr {
        node: ir::NodeId(alloc.next_node()),
        kind: ir::ExprKind::Call {
            is_path: false,
            callee,
            args,
            arg_names: Vec::new(),
            type_args: Vec::new(),
            symbol: Some(c_function.symbol),
        },
        span,
    }
}
