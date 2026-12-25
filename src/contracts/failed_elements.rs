//! The message of a failed clause names the element that fails:
//! `ensures failed in sorted for `i` = 3`.
//!
//! Where a wrong element of a quantifier makes the clause false, the check panics at this
//! element, which it still knows, and not after the loop. Where more decides, such as the
//! other side of a `==`, the check stays as it is.

use super::IdAlloc;
use crate::ast::{BinOp, UnaryOp, DISCARD_BINDING};
use crate::ir;
use crate::quantifiers::quantifier;
use crate::span::Span;
use crate::type_names::without_generated;

/// Lets each quantifier in `clause` that makes it false panic with `message` and its
/// element. `clause` is a copy for a check at run time.
pub(super) fn name_failed_elements(clause: &mut ir::Expr, message: &str, alloc: &mut IdAlloc) {
    let span = clause.span;
    let mut naming = Naming {
        message,
        span,
        alloc,
    };
    naming.visit(clause, false, &[]);
}

struct Naming<'a> {
    message: &'a str,
    span: Span,
    alloc: &'a mut IdAlloc,
}

impl Naming<'_> {
    /// The clause is false when `expr` runs and is `wrong`. `outer` has the names of the
    /// quantifiers around it.
    fn visit(&mut self, expr: &mut ir::Expr, wrong: bool, outer: &[String]) {
        if quantifier(expr).is_some() {
            self.visit_quantifier(expr, wrong, outer);
            return;
        }
        match &mut expr.kind {
            ir::ExprKind::Unary {
                op: UnaryOp::Not,
                expr,
            } => self.visit(expr, !wrong, outer),
            ir::ExprKind::Binary {
                op: op @ (BinOp::And | BinOp::Or),
                lhs,
                rhs,
            } => {
                // The left side decides alone when the right one does not run.
                if (*op == BinOp::Or) == wrong {
                    self.visit(lhs, wrong, outer);
                }
                self.visit(rhs, wrong, outer);
            }
            ir::ExprKind::Block { block } => self.visit_tail(block, wrong, outer),
            ir::ExprKind::If {
                then_block,
                else_block,
                ..
            } => {
                self.visit_tail(then_block, wrong, outer);
                self.visit_tail(else_block, wrong, outer);
            }
            ir::ExprKind::Match { arms, .. } => {
                for arm in arms {
                    self.visit(&mut arm.body, wrong, outer);
                }
            }
            _ => {}
        }
    }

    fn visit_tail(&mut self, block: &mut ir::Block, wrong: bool, outer: &[String]) {
        if let Some(tail) = &mut block.tail {
            self.visit(tail, wrong, outer);
        }
    }

    fn visit_quantifier(&mut self, expr: &mut ir::Expr, wrong: bool, outer: &[String]) {
        let Some(parts) = quantifier(expr) else {
            return;
        };
        // One element makes a `forall` false and an `exists` true.
        if parts.is_forall() == wrong {
            return;
        }
        let mut names = outer.to_vec();
        names.retain(|name| name != parts.binding);
        if parts.binding != DISCARD_BINDING {
            names.push(parts.binding.to_string());
        }
        let condition = parts.condition.node;
        ir::visit_expr_mut(expr, &mut |expr| {
            let ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } = &mut expr.kind
            else {
                return;
            };
            if cond.node != condition {
                return;
            }
            self.visit(cond, wrong, &names);
            if !names.is_empty() {
                let found = if wrong { then_block } else { else_block };
                let span = self.span;
                let expr = panic_with(self.message, span, &names, self.alloc);
                found.stmts = vec![ir::Stmt::Expr { expr, span }];
            }
        });
    }
}

/// `panic(f"{message} for `i` = {i}")`.
fn panic_with(message: &str, span: Span, names: &[String], alloc: &mut IdAlloc) -> ir::Expr {
    let mut template = message.replace('{', "{{").replace('}', "}}");
    let mut args = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let word = if index == 0 { " for" } else { "," };
        let written = without_generated(name);
        template.push_str(&format!("{word} `{written}` = {{{index}}}"));
        let value = new(ir::ExprKind::Var(name.clone()), span, alloc);
        args.push(call("aic_debug_text_intrinsic", value, alloc));
    }
    let text = new(
        ir::ExprKind::TemplateLiteral { template, args },
        span,
        alloc,
    );
    call("aic_io_panic_intrinsic", text, alloc)
}

fn call(name: &str, arg: ir::Expr, alloc: &mut IdAlloc) -> ir::Expr {
    let span = arg.span;
    let callee = Box::new(new(ir::ExprKind::Var(name.to_string()), span, alloc));
    let kind = ir::ExprKind::Call {
        callee,
        args: vec![arg],
        arg_names: Vec::new(),
        symbol: None,
        type_args: Vec::new(),
        is_path: false,
    };
    new(kind, span, alloc)
}

fn new(kind: ir::ExprKind, span: Span, alloc: &mut IdAlloc) -> ir::Expr {
    let node = ir::NodeId(alloc.next_node());
    ir::Expr { node, kind, span }
}
