//! The conditions of `forall` and `exists` (`E4014`).

use super::*;
use crate::quantifiers::quantifier;
use crate::span::Span;
use crate::totality::{for_each_child, Child};

impl Checker<'_> {
    /// Notes the condition when `expr` is a quantifier, and reports what leaves it: the
    /// condition only tells whether it is true for one value.
    pub(super) fn enter_quantifier(&mut self, expr: &ir::Expr) {
        let Some(quantifier) = quantifier(expr) else {
            return;
        };
        let condition = quantifier.condition;
        self.quantifier_conditions
            .insert(condition.node, quantifier.word);
        let mut exits = Vec::new();
        find_exits(Child::Expr(condition), false, &mut exits);
        for (what, span) in exits {
            let word = quantifier.word;
            let message = format!("{what} cannot leave the condition of `{word}`");
            let help = "write a condition that is true or false, or use a `for` loop";
            let diagnostic = Diagnostic::error("E4014", message, self.file, span);
            self.diagnostics.push(diagnostic.with_help(help));
        }
    }

    /// Reports a condition of an `if` that has the type `ty` in place of `Bool`.
    pub(super) fn report_condition(&mut self, cond: &ir::Expr, ty: &str) {
        let diagnostic = match self.quantifier_conditions.get(&cond.node) {
            Some(word) => {
                let message = format!("the condition of `{word}` must have type Bool");
                Diagnostic::error("E4014", message, self.file, cond.span)
                    .with_help(format!("found `{ty}`"))
            }
            None => Diagnostic::error("E1219", "if condition must be Bool", self.file, cond.span),
        };
        self.diagnostics.push(diagnostic);
    }
}

/// The places in `part` that leave it. `break` and `continue` of a loop in it stay in it.
fn find_exits(part: Child<'_>, is_in_loop: bool, exits: &mut Vec<(&'static str, Span)>) {
    let expr = match part {
        Child::Expr(expr) => expr,
        Child::Block(block) => {
            for stmt in &block.stmts {
                match stmt {
                    ir::Stmt::Let { expr, .. }
                    | ir::Stmt::Assign { expr, .. }
                    | ir::Stmt::Expr { expr, .. }
                    | ir::Stmt::Assert { expr, .. } => {
                        find_exits(Child::Expr(expr), is_in_loop, exits);
                    }
                    ir::Stmt::Return { span, .. } => exits.push(("`return`", *span)),
                }
            }
            if let Some(tail) = &block.tail {
                find_exits(Child::Expr(tail), is_in_loop, exits);
            }
            return;
        }
    };
    let is_in_loop = match &expr.kind {
        // It has its own `return`, and no `break` leaves it.
        ir::ExprKind::Closure { .. } => return,
        ir::ExprKind::Return { .. } => {
            exits.push(("`return`", expr.span));
            is_in_loop
        }
        ir::ExprKind::Try { .. } => {
            exits.push(("`?`", expr.span));
            is_in_loop
        }
        ir::ExprKind::Break { .. } if !is_in_loop => {
            exits.push(("`break`", expr.span));
            is_in_loop
        }
        ir::ExprKind::Continue { .. } if !is_in_loop => {
            exits.push(("`continue`", expr.span));
            is_in_loop
        }
        ir::ExprKind::Loop { .. } | ir::ExprKind::While { .. } => true,
        _ => is_in_loop,
    };
    for_each_child(expr, &mut |child| find_exits(child, is_in_loop, exits));
}
