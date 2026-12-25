//! Contract clauses as text, for messages.

use crate::ast::{UnaryOp, REFERENCE_FIELD};
use crate::const_eval::binary_op_symbol;
use crate::docgen::render_expr;
use crate::ir;

/// `expr` as a program writes it: `x >= 0 && !on`.
pub(super) fn expr(expr: &ir::Expr) -> String {
    let nested = |inner: &ir::Expr| match inner.kind {
        ir::ExprKind::Binary { .. } => format!("({})", self::expr(inner)),
        _ => self::expr(inner),
    };
    match &expr.kind {
        ir::ExprKind::Binary { op, lhs, rhs } => {
            format!("{} {} {}", nested(lhs), binary_op_symbol(*op), nested(rhs))
        }
        ir::ExprKind::Unary { op, expr } => {
            let op = match op {
                UnaryOp::Neg => "-",
                UnaryOp::Not => "!",
                UnaryOp::BitNot => "~",
            };
            format!("{op}{}", nested(expr))
        }
        // The compiler wrote the `*` of `self.count` for a reference.
        ir::ExprKind::FieldAccess { base, field } => match &base.kind {
            ir::ExprKind::FieldAccess { base, field: step } if step == REFERENCE_FIELD => {
                format!("{}.{field}", nested(base))
            }
            _ if crate::ast::is_dereference(field) => format!("*{}", nested(base)),
            _ => format!("{}.{field}", nested(base)),
        },
        _ => render_expr(expr),
    }
}
