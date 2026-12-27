//! Contract clauses as text, for messages.

use super::old::old_value;
use crate::ast::{
    UnaryOp, ARITH_BUILTIN_PREFIX, CAST_BUILTIN_PREFIX, CONVERT_BUILTIN_PREFIX, REFERENCE_FIELD,
};
use crate::const_eval::binary_op_symbol;
use crate::docgen::{choice, render_expr};
use crate::ir;
use crate::quantifiers::quantifier;
use crate::typecheck::numeric_method_suffix;

/// `text` about the clause of a type, as its declaration writes it: in the condition of a
/// type with one value, `self` is the value.
pub(crate) fn in_type(def: &ir::StructDef, text: String) -> String {
    match def.shape.is_one_value() {
        true => text.replace("self.0", "self"),
        false => text,
    }
}

/// `expr` as a program writes it: `x >= 0 && !on`.
pub(crate) fn expr(expr: &ir::Expr) -> String {
    if let Some(value) = ir::value_read_as_base(expr) {
        return self::expr(value);
    }
    if let Some((list, index)) = ir::element_read(expr) {
        return format!("{}[{}]", self::expr(list), self::expr(index));
    }
    let nested = |inner: &ir::Expr| match inner.kind {
        ir::ExprKind::Binary { .. } => format!("({})", self::expr(inner)),
        _ => self::expr(inner),
    };
    // `-` and `.` bind closer than `as`.
    let close = |inner: &ir::Expr| match is_cast(inner) {
        true => format!("({})", self::expr(inner)),
        false => nested(inner),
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
            format!("{op}{}", close(expr))
        }
        // The compiler wrote the `*` of `self.count` for a reference.
        ir::ExprKind::FieldAccess { base, field } => match &base.kind {
            ir::ExprKind::FieldAccess { base, field: step } if step == REFERENCE_FIELD => {
                format!("{}.{field}", close(base))
            }
            _ if crate::ast::is_dereference(field) => format!("*{}", close(base)),
            _ => format!("{}.{field}", close(base)),
        },
        ir::ExprKind::Call {
            callee,
            is_path: true,
            ..
        } => render_expr(callee),
        ir::ExprKind::Call { callee, args, .. } => {
            let mut name = render_expr(callee);
            if callee.node.is_synthetic() {
                // The program has `v.len()`, and a message names `vec.vec_len`.
                if let Some(short) = name.strip_prefix("std.") {
                    name = short.to_string();
                }
            }
            if let Some(text) = number_method(&name, args) {
                return text;
            }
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
                None => choice(expr, self::expr).unwrap_or_else(|| render_expr(expr)),
            },
        },
    }
}

fn is_cast(expr: &ir::Expr) -> bool {
    let ir::ExprKind::Call { callee, .. } = &expr.kind else {
        return false;
    };
    matches!(&callee.kind, ir::ExprKind::Var(name) if name.starts_with(CAST_BUILTIN_PREFIX))
}

/// `n as Int8`, `n.to_f64()` or `n.wrapping_add(1)`, for which the compiler has functions
/// with names of their own.
fn number_method(name: &str, args: &[ir::Expr]) -> Option<String> {
    let (value, args) = args.split_first()?;
    let value = match value.kind {
        ir::ExprKind::Binary { .. } | ir::ExprKind::Unary { .. } => format!("({})", expr(value)),
        _ if is_cast(value) => format!("({})", expr(value)),
        _ => expr(value),
    };
    if let Some(ty) = name.strip_prefix(CAST_BUILTIN_PREFIX) {
        return Some(format!("{value} as {ty}"));
    }
    let method = if let Some(conversion) = name.strip_prefix(CONVERT_BUILTIN_PREFIX) {
        let (mode, ty) = conversion.split_once(':')?;
        let suffix = numeric_method_suffix(ty)?;
        match mode {
            "round" => format!("to_{suffix}"),
            mode => format!("{mode}_to_{suffix}"),
        }
    } else {
        let method = name.strip_prefix(ARITH_BUILTIN_PREFIX)?;
        method.split_once(':')?.0.to_string()
    };
    let args = args.iter().map(expr).collect::<Vec<_>>();
    Some(format!("{value}.{method}({})", args.join(", ")))
}
