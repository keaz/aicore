//! Contract clauses as text, for messages.

use super::old::old_value;
use crate::ast::{UnaryOp, REFERENCE_FIELD};
use crate::const_eval::binary_op_symbol;
use crate::docgen::render_expr;
use crate::ir;
use crate::quantifiers::quantifier;

/// `expr` as a program writes it: `x >= 0 && !on`.
pub(crate) fn expr(expr: &ir::Expr) -> String {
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
        // The field of a tuple struct in its invariant, see `ir::resolve_invariant_self`.
        ir::ExprKind::Var(name) if name.starts_with(|it: char| it.is_ascii_digit()) => {
            format!("self.{name}")
        }
        ir::ExprKind::Call {
            callee,
            is_path: true,
            ..
        } => render_expr(callee),
        ir::ExprKind::Call { callee, args, .. } => {
            let name = render_expr(callee);
            // The compiler makes a call of a variant without a value.
            let variant = name.rsplit("::").next().unwrap_or_default();
            if args.is_empty() && variant.starts_with(char::is_uppercase) {
                return name;
            }
            let args = args.iter().map(self::expr).collect::<Vec<_>>();
            format!("{name}({})", args.join(", "))
        }
        _ => match old_value(expr) {
            Some(old) => format!("old({})", self::expr(old.value)),
            None => match quantifier(expr) {
                Some(parts) => parts.text(self::expr),
                None => render_expr(expr),
            },
        },
    }
}
