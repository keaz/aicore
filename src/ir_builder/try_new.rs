//! `Port::try_new`: the function that makes a value of a type with a condition, or gives
//! `None`.
//!
//! ```text
//! type Port = Int where 1 <= self;
//! // fn Port::try_new(value: Int) -> Option[Port] {
//! //     if 1 <= value { Some(Port(value)) } else { None }
//! // }
//! ```

use std::collections::BTreeSet;

use super::Builder;
use crate::ast;
use crate::ir;
use crate::span::Span;

/// The name of the function in its type.
pub(crate) const TRY_NEW: &str = "try_new";

/// Whether the builder adds `Name::try_new(value)` for the struct.
pub(super) fn has_try_new(def: &ast::StructDef) -> bool {
    def.shape.is_one_value() && def.invariant.is_some()
}

/// Whether `func` is the function that the builder added for a type of `program`.
pub(crate) fn is_generated_try_new(func: &ir::Function, program: &ir::Program) -> bool {
    let owner = func.name.strip_suffix(TRY_NEW);
    let Some(owner) = owner.and_then(|it| it.strip_suffix("::")) else {
        return false;
    };
    program.items.iter().any(|item| {
        matches!(item, ir::Item::Struct(def) if def.name == owner
            && def.span == func.span
            && def.shape.is_one_value()
            && def.invariant.is_some())
    })
}

impl Builder {
    pub(super) fn lower_try_new(&mut self, def: &ast::StructDef) -> Option<ir::Function> {
        let (condition, [field]) = (def.invariant.as_ref()?, def.fields.as_slice()) else {
            return None;
        };
        if !def.shape.is_one_value() {
            return None;
        }
        let span = def.span;
        let made = call(&def.name, variable("self", span), span);
        let made = call("Some", made, span);
        let block = |tail| ast::Block {
            stmts: Vec::new(),
            tail: Some(Box::new(tail)),
            span,
        };
        let choice = ast::ExprKind::If {
            cond: Box::new(condition.clone()),
            then_block: block(made),
            else_block: block(variable("None", span)),
        };
        let own_type = named(
            &def.name,
            def.generics
                .iter()
                .map(|it| named(&it.name, Vec::new(), it.span))
                .collect(),
            span,
        );
        let mut func = self.lower_function(&ast::Function {
            name: format!("{}::{TRY_NEW}", def.name),
            visibility: match field.visibility {
                ast::Visibility::Public => def.visibility,
                visibility => visibility,
            },
            attrs: Vec::new(),
            is_async: false,
            is_unsafe: false,
            is_extern: false,
            extern_abi: None,
            is_intrinsic: false,
            intrinsic_abi: None,
            is_total: never_panics(condition),
            is_default: false,
            is_const: false,
            generics: def.generics.clone(),
            effect_variables: Vec::new(),
            params: vec![ast::Param {
                name: "self".to_string(),
                attrs: Vec::new(),
                ty: field.ty.clone(),
                mutable_receiver: false,
                span: field.span,
            }],
            ret_type: named("Option", vec![own_type], span),
            effects: Vec::new(),
            capabilities: Vec::new(),
            requires: None,
            ensures: None,
            requires_clause_count: 0,
            ensures_clause_count: 0,
            body: block(ast::Expr { kind: choice, span }),
            span,
        });
        self.name_value(&mut func);
        Some(func)
    }

    /// Gives the parameter of `func` the name `value` in place of `self`, or a longer one
    /// when the condition has something with this name.
    fn name_value(&mut self, func: &mut ir::Function) {
        let ([param], Some(body)) = (func.params.as_mut_slice(), &mut func.body.tail) else {
            return;
        };
        let mut names = BTreeSet::new();
        ir::visit_expr_mut(body, &mut |expr| {
            if let ir::ExprKind::Var(name) = &expr.kind {
                names.insert(name.clone());
            }
        });
        let mut value = "value".to_string();
        while names.contains(&value) {
            value.push('_');
        }
        ir::visit_expr_mut(body, &mut |expr| {
            if matches!(&expr.kind, ir::ExprKind::Var(name) if name == "self") {
                expr.kind = ir::ExprKind::Var(value.clone());
            }
        });
        if let Some(symbol) = self.symbols.iter_mut().find(|it| it.id == param.symbol) {
            symbol.name.clone_from(&value);
        }
        param.name = value;
    }
}

/// Whether `condition` always gives an answer, as far as its text tells: it compares the
/// value and constants, and calculates only with operators that cannot fail. So a `total`
/// function can call `Port::try_new`.
fn never_panics(condition: &ast::Expr) -> bool {
    let is_float = |expr: &ast::Expr| matches!(expr.kind, ast::ExprKind::Float(..));
    match &condition.kind {
        ast::ExprKind::Int(..)
        | ast::ExprKind::Float(..)
        | ast::ExprKind::Bool(_)
        | ast::ExprKind::Char(_)
        | ast::ExprKind::String(_)
        | ast::ExprKind::Var(_)
        | ast::ExprKind::Call { is_path: true, .. } => true,
        ast::ExprKind::Unary { op, expr } => match op {
            ast::UnaryOp::Not => never_panics(expr),
            _ => matches!(expr.kind, ast::ExprKind::Int(..) | ast::ExprKind::Float(..)),
        },
        ast::ExprKind::Binary { op, lhs, rhs } => {
            let is_safe = match op {
                ast::BinOp::And | ast::BinOp::Or => true,
                op if op.is_comparison() => true,
                // Not 0, and not -1.
                ast::BinOp::Div | ast::BinOp::Mod if is_positive(rhs) => true,
                _ => is_float(lhs) || is_float(rhs),
            };
            is_safe && never_panics(lhs) && never_panics(rhs)
        }
        _ => false,
    }
}

fn is_positive(expr: &ast::Expr) -> bool {
    matches!(expr.kind, ast::ExprKind::Int(value, ..) if value > 0)
}

fn variable(name: &str, span: Span) -> ast::Expr {
    ast::Expr {
        kind: ast::ExprKind::Var(name.to_string()),
        span,
    }
}

fn call(name: &str, arg: ast::Expr, span: Span) -> ast::Expr {
    ast::Expr {
        kind: ast::ExprKind::Call {
            callee: Box::new(variable(name, span)),
            args: vec![arg],
            arg_names: Vec::new(),
            type_args: Vec::new(),
            is_path: false,
        },
        span,
    }
}

fn named(name: &str, args: Vec<ast::TypeExpr>, span: Span) -> ast::TypeExpr {
    ast::TypeExpr {
        kind: ast::TypeKind::Named {
            name: name.to_string(),
            args,
        },
        span,
    }
}
