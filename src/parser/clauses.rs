//! Clauses of functions and loops, and the expressions that only they have.

use super::*;
use crate::ast::OLD_VALUE_PREFIX;

impl Parser<'_> {
    /// The expression after `ensures`.
    pub(super) fn parse_ensures_clause(&mut self) -> Option<Expr> {
        self.in_ensures = true;
        let clause = self.parse_expr_before_block();
        self.in_ensures = false;
        clause
    }

    /// `old(e)` in an `ensures` clause is the value of `e` when the function starts.
    /// Every other `call` stays as it is.
    pub(super) fn call_or_old_value(&mut self, call: Expr) -> Expr {
        let span = call.span;
        let mut args = match call.kind {
            ExprKind::Call {
                callee,
                args,
                arg_names,
                type_args,
                is_path: false,
            } if self.in_ensures
                && matches!(&callee.kind, ExprKind::Var(name) if name == "old") =>
            {
                if args.len() == 1 && arg_names.is_empty() && type_args.is_empty() {
                    args
                } else {
                    let message = "`old` takes one value".to_string();
                    let diagnostic = Diagnostic::error("E4010", message, self.file, span);
                    let help = "write `old(e)` for the value of `e` when the function starts";
                    self.diagnostics.push(diagnostic.with_help(help));
                    vec![Expr {
                        kind: ExprKind::Unit,
                        span,
                    }]
                }
            }
            kind => return Expr { kind, span },
        };
        let name = format!("{OLD_VALUE_PREFIX}{}", self.next_for_id());
        let value = args.remove(0);
        Expr {
            kind: ExprKind::Block {
                block: Block {
                    stmts: vec![Stmt::Let {
                        name: name.clone(),
                        mutable: false,
                        ty: None,
                        pattern: None,
                        expr: value,
                        span,
                    }],
                    tail: Some(Box::new(Expr::var(name, span))),
                    span,
                },
            },
            span,
        }
    }
}
