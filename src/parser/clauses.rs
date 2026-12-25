//! Clauses of functions and loops, and the expressions that only they have.

use super::*;
use crate::ast::OLD_VALUE_PREFIX;
use crate::quantifiers::{result_name, EXISTS, FORALL};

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

    /// The word when a quantifier starts here. `forall` and `exists` are words of the
    /// language only before `x in`, so they stay usable as names.
    pub(super) fn at_quantifier(&self) -> Option<&'static str> {
        let TokenKind::Ident(name) = &self.current().kind else {
            return None;
        };
        let word = [FORALL, EXISTS].into_iter().find(|word| word == name)?;
        let binding = self.peek(1).map(|token| &token.kind);
        let has_binding = matches!(binding, Some(TokenKind::Ident(_) | TokenKind::Underscore));
        let next = self.peek(2).map(|token| &token.kind);
        (has_binding && matches!(next, Some(TokenKind::KwIn))).then_some(word)
    }

    /// Parses `forall x in xs { cond }` and `exists x in xs { cond }` (see
    /// [`crate::quantifiers`]).
    pub(super) fn parse_quantifier(&mut self, word: &str) -> Option<Expr> {
        let start = self.current_span().start;
        self.bump(); // forall
        let binding = match &self.current().kind {
            TokenKind::Ident(name) => name.clone(),
            _ => DISCARD_BINDING.to_string(),
        };
        self.bump();
        self.bump(); // in
        let values = self.parse_expr_without_struct_literals()?;
        let condition = self.parse_block()?;
        let span = Span::new(start, condition.span.end);
        let condition = match condition {
            Block {
                stmts,
                tail: Some(tail),
                ..
            } if stmts.is_empty() && !matches!(tail.kind, ExprKind::Block { .. }) => *tail,
            block => Expr {
                span: block.span,
                kind: ExprKind::Block { block },
            },
        };
        let is_forall = word == FORALL;
        let result = result_name(word, self.next_for_id());
        let block = |stmts| Block {
            stmts,
            tail: None,
            span,
        };
        let found = block(vec![
            Stmt::Assign {
                target: result.clone(),
                path: Vec::new(),
                op: None,
                expr: self.make_bool_expr(!is_forall, span),
                span,
            },
            Stmt::Expr {
                expr: Expr {
                    kind: ExprKind::Break {
                        expr: None,
                        label: None,
                    },
                    span,
                },
                span,
            },
        ]);
        let (then_block, else_block) = match is_forall {
            true => (block(Vec::new()), found),
            false => (found, block(Vec::new())),
        };
        let check = Expr {
            kind: ExprKind::If {
                cond: Box::new(condition),
                then_block,
                else_block,
            },
            span,
        };
        let body = block(vec![Stmt::Expr { expr: check, span }]);
        let each = match split_range_call(values) {
            Ok((from, to, is_inclusive)) => {
                self.desugar_for_range(binding, from, to, is_inclusive, body, start)
            }
            Err(values) => self.desugar_for_iter(binding, values, body, start),
        };
        let stmts = vec![
            Stmt::Let {
                name: result.clone(),
                mutable: true,
                ty: None,
                pattern: None,
                expr: self.make_bool_expr(is_forall, span),
                span,
            },
            Stmt::Expr { expr: each, span },
        ];
        Some(Expr {
            kind: ExprKind::Block {
                block: Block {
                    stmts,
                    tail: Some(Box::new(Expr::var(result, span))),
                    span,
                },
            },
            span,
        })
    }
}
