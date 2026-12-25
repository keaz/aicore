//! Clauses of functions and loops, and the expressions that only they have.

use super::*;
use crate::ast::OLD_VALUE_PREFIX;
use crate::loop_clauses::{measure_name, DECREASES};
use crate::quantifiers::{result_name, EXISTS, FORALL};

/// The clauses between the head of a loop and its body.
#[derive(Default)]
pub(super) struct LoopClauses {
    invariants: Vec<Expr>,
    measure: Option<Expr>,
}

impl LoopClauses {
    /// Puts the clauses where they run (see [`crate::loop_clauses`]).
    pub(super) fn add_to(self, cond: Expr, body: Block, parser: &mut Parser<'_>) -> (Expr, Block) {
        let body = parser.with_measure(self.measure, body);
        if self.invariants.is_empty() {
            return (cond, body);
        }
        let span = cond.span;
        let stmts = self.invariants.into_iter().map(|expr| Stmt::Assert {
            message: String::new(),
            span: expr.span,
            expr,
        });
        let block = Block {
            stmts: stmts.collect(),
            tail: Some(Box::new(cond)),
            span,
        };
        let kind = ExprKind::Block { block };
        (Expr { kind, span }, body)
    }
}

impl Parser<'_> {
    pub(super) fn at_decreases(&self) -> bool {
        self.at_kind(|kind| matches!(kind, TokenKind::Ident(name) if name == DECREASES))
    }

    /// Parses `decreases d` into `measure`. There is at most one.
    pub(super) fn parse_measure(&mut self, measure: &mut Option<Expr>) -> Option<()> {
        let word = self.current_span();
        self.bump(); // decreases
        let value = self.parse_expr_before_block()?;
        if measure.is_none() {
            *measure = Some(value);
            return Some(());
        }
        let span = Span::new(word.start, value.span.end);
        let message = "there is more than one `decreases` clause";
        let help = "write one number that gets smaller, such as `decreases n - i + m - j`";
        self.report_clause(message.to_string(), help, span);
        Some(())
    }

    /// The body of a loop or a function that works out `measure` at its start.
    pub(super) fn with_measure(&mut self, measure: Option<Expr>, mut body: Block) -> Block {
        if let Some(expr) = measure {
            let stmt = Stmt::Let {
                name: measure_name(self.next_for_id()),
                mutable: false,
                ty: Some(named_type("Int", expr.span)),
                pattern: None,
                span: expr.span,
                expr,
            };
            body.stmts.insert(0, stmt);
        }
        body
    }

    /// Parses `invariant i` and `decreases d` before the body of a loop.
    pub(super) fn parse_loop_clauses(&mut self) -> Option<LoopClauses> {
        let mut clauses = LoopClauses::default();
        loop {
            if self.at_kind(|kind| matches!(kind, TokenKind::KwInvariant)) {
                self.bump();
                clauses.invariants.push(self.parse_expr_before_block()?);
            } else if self.at_decreases() {
                self.parse_measure(&mut clauses.measure)?;
            } else {
                return Some(clauses);
            }
        }
    }

    /// Reports clauses before the body of a loop that has none: `kind` is `for`, `loop`
    /// or `while let`.
    pub(super) fn refuse_loop_clauses(&mut self, kind: &str) -> Option<()> {
        let start = self.current_span();
        let clauses = self.parse_loop_clauses()?;
        if clauses.invariants.is_empty() && clauses.measure.is_none() {
            return Some(());
        }
        let message = format!("`{kind}` has no `invariant` and no `decreases` clause");
        let help = match kind {
            "for" => "a `for` loop over a range always ends; for the clauses, write a `while` loop",
            _ => "write a `while` loop: `while cond invariant i decreases d { .. }`",
        };
        self.report_clause(message, help, start);
        Some(())
    }

    /// Reports `decreases` in the head of a function that `reason` leaves without one.
    pub(super) fn refuse_measure(&mut self, reason: &str, help: &str) -> Option<()> {
        if self.at_decreases() {
            let span = self.current_span();
            self.report_clause(reason.to_string(), help, span);
            self.parse_measure(&mut None)?;
        }
        Some(())
    }

    fn report_clause(&mut self, message: String, help: &str, span: Span) {
        let diagnostic = Diagnostic::error("E4011", message, self.file, span);
        self.diagnostics.push(diagnostic.with_help(help));
    }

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
