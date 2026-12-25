//! `old(e)` in an `ensures` clause: the value of `e` when the function starts.
//!
//! The parser writes a block for it that names the value (see
//! [`crate::ast::OLD_VALUE_PREFIX`]). Whoever runs a clause works out its old
//! values first, before the body, and gives them these names. A clause of the
//! program has them in locals at the start of the function.

use std::collections::BTreeSet;

use super::names;
use crate::ast::OLD_VALUE_PREFIX;
use crate::ir;
use crate::totality::{for_each_child, Child};

/// `old(value)`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OldValue<'e> {
    /// The name that no program can write.
    pub(crate) name: &'e str,
    pub(crate) symbol: ir::SymbolId,
    pub(crate) value: &'e ir::Expr,
    /// The use of the name.
    pub(crate) named: &'e ir::Expr,
    pub(crate) expr: &'e ir::Expr,
}

/// The old value that `expr` is.
pub(crate) fn old_value(expr: &ir::Expr) -> Option<OldValue<'_>> {
    let ir::ExprKind::Block { block } = &expr.kind else {
        return None;
    };
    match (block.stmts.as_slice(), &block.tail) {
        (
            [ir::Stmt::Let {
                name,
                symbol,
                expr: value,
                ..
            }],
            Some(named),
        ) if name.starts_with(OLD_VALUE_PREFIX) => Some(OldValue {
            name,
            symbol: *symbol,
            value,
            named,
            expr,
        }),
        _ => None,
    }
}

/// `e` for `old(e)`, and `expr` itself for the rest. This is right where nothing
/// can change between the start of the function and the clause.
pub(super) fn without_old(expr: &ir::Expr) -> &ir::Expr {
    old_value(expr).map_or(expr, |old| old.value)
}

/// Calls `f` for `expr` and each expression in it, in the order of the source.
pub(crate) fn visit<'e>(expr: &'e ir::Expr, f: &mut dyn FnMut(&'e ir::Expr)) {
    f(expr);
    for_each_child(expr, &mut |child| match child {
        Child::Expr(expr) => visit(expr, f),
        Child::Block(block) => {
            for stmt in &block.stmts {
                match stmt {
                    ir::Stmt::Let { expr, .. }
                    | ir::Stmt::Assign { expr, .. }
                    | ir::Stmt::Expr { expr, .. }
                    | ir::Stmt::Assert { expr, .. } => visit(expr, f),
                    ir::Stmt::Return { expr, .. } => expr.iter().for_each(|expr| visit(expr, f)),
                }
            }
            block.tail.iter().for_each(|tail| visit(tail, f));
        }
    });
}

/// The old values of `clause`, in the order of the source.
pub(crate) fn old_values(clause: &ir::Expr) -> Vec<OldValue<'_>> {
    let mut found = Vec::new();
    visit(clause, &mut |expr| found.extend(old_value(expr)));
    found
}

/// Gives the old value that `expr` is a name that no other clause of a function has.
/// The names of the parser are only different in one file, and a method can have clauses
/// of a trait in another file. `symbol` is the one of the copy.
pub(super) fn rename_copy(expr: &mut ir::Expr, symbol: ir::SymbolId) {
    if old_value(expr).is_none() {
        return;
    }
    let new = format!("{OLD_VALUE_PREFIX}trait_{}", symbol.0);
    let ir::ExprKind::Block { block } = &mut expr.kind else {
        return;
    };
    for stmt in &mut block.stmts {
        if let ir::Stmt::Let { name, .. } = stmt {
            name.clone_from(&new);
        }
    }
    if let Some(ir::ExprKind::Var(name)) = block.tail.as_mut().map(|named| &mut named.kind) {
        *name = new;
    }
}

/// Leaves the names of the old values in `clause`, and gives the statements that
/// work the values out.
pub(super) fn take_old_values(clause: &mut ir::Expr) -> Vec<ir::Stmt> {
    let mut taken = Vec::new();
    ir::visit_expr_mut(clause, &mut |expr| {
        if old_value(expr).is_none() {
            return;
        }
        let name = std::mem::replace(&mut expr.kind, ir::ExprKind::Unit);
        if let ir::ExprKind::Block { mut block } = name {
            taken.append(&mut block.stmts);
            expr.kind = block.tail.map_or(ir::ExprKind::Unit, |named| named.kind);
        }
    });
    taken
}

/// What is wrong with an old value.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Misuse<'e> {
    /// It uses `name`, which gets its value later: `result`, or a name that the
    /// clause binds. `value` is all of the old value.
    LaterName { name: &'e str, value: &'e ir::Expr },
    /// It has another old value in it.
    Nested,
}

/// The uses of `old` in `clause` that have no meaning, with their places.
pub(crate) fn misuses(clause: &ir::Expr) -> Vec<(&ir::Expr, Misuse<'_>)> {
    let mut found = Vec::new();
    let bound = names::bound_in(clause, true);
    for old in old_values(clause) {
        let own = names::bound_in(old.value, false);
        let is_later = |expr: &&ir::Expr| bound.contains(&expr.node) && !own.contains(&expr.node);
        let mut uses = Vec::new();
        visit(old.value, &mut |expr| uses.push(expr));
        if let Some(nested) = uses.iter().find(|expr| old_value(expr).is_some()) {
            found.push((*nested, Misuse::Nested));
        }
        let later = uses.into_iter().filter(is_later);
        found.extend(later.filter_map(|expr| match &expr.kind {
            ir::ExprKind::Var(name) => {
                let value = old.value;
                Some((expr, Misuse::LaterName { name, value }))
            }
            _ => None,
        }));
    }
    // A nested old value counts for itself and for the one around it.
    let mut known = BTreeSet::new();
    found.retain(|(expr, _)| known.insert(expr.node));
    found
}
