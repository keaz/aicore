//! `forall x in xs { cond }` and `exists x in xs { cond }`.
//!
//! The parser writes a block with an ordinary `for` loop for them:
//!
//! ```text
//! {
//!     let mut _$forall_0 = true;
//!     for x in xs { if cond {} else { _$forall_0 = false; break } };
//!     _$forall_0
//! }
//! ```
//!
//! So everything that knows a `for` loop can check and run them. This module finds
//! the parts again, for the code that writes, proves or explains them.

use crate::ast;
use crate::ir;

pub(crate) const FORALL: &str = "forall";
pub(crate) const EXISTS: &str = "exists";

/// The parts of a quantifier in one of the two trees.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Quantifier<'e, E> {
    /// `forall` or `exists`.
    pub(crate) word: &'static str,
    pub(crate) binding: &'e str,
    pub(crate) domain: Domain<'e, E>,
    pub(crate) condition: &'e E,
}

/// The values that a quantifier goes through.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Domain<'e, E> {
    Values(&'e E),
    Range {
        start: &'e E,
        end: &'e E,
        is_inclusive: bool,
    },
}

impl<E> Quantifier<'_, E> {
    pub(crate) fn is_forall(&self) -> bool {
        self.word == FORALL
    }

    /// The text of the quantifier. `write` gives the text of an expression.
    pub(crate) fn text(&self, write: impl Fn(&E) -> String) -> String {
        let domain = match self.domain {
            Domain::Values(values) => write(values),
            Domain::Range {
                start,
                end,
                is_inclusive,
            } => {
                let dots = if is_inclusive { "..=" } else { ".." };
                format!("{}{dots}{}", write(start), write(end))
            }
        };
        let (word, binding) = (self.word, self.binding);
        let condition = write(self.condition);
        format!("{word} {binding} in {domain} {{ {condition} }}")
    }
}

/// The hidden name of the result. No program can write it.
pub(crate) fn result_name(word: &str, id: usize) -> String {
    format!("_${word}_{id}")
}

/// The word of the quantifier with this hidden name.
fn word_of(name: &str) -> Option<&'static str> {
    let name = name.strip_prefix("_$")?;
    let words = [FORALL, EXISTS].into_iter();
    let mut words = words.filter(|word| {
        let rest = name.strip_prefix(word);
        rest.is_some_and(|rest| rest.starts_with('_'))
    });
    words.next()
}

macro_rules! quantifier_in {
    ($tree:ident, $function:ident) => {
        /// The quantifier that `expr` is.
        pub(crate) fn $function(expr: &$tree::Expr) -> Option<Quantifier<'_, $tree::Expr>> {
            use $tree::{ExprKind, PatternKind, Stmt};
            let ExprKind::Block { block } = &expr.kind else {
                return None;
            };
            let [Stmt::Let { name, .. }, Stmt::Expr { expr: each, .. }] = block.stmts.as_slice()
            else {
                return None;
            };
            let word = word_of(name)?;
            let ExprKind::If { then_block, .. } = &each.kind else {
                return None;
            };
            let ExprKind::Loop { body, .. } = &then_block.tail.as_deref()?.kind else {
                return None;
            };
            let Stmt::Let { expr: first, .. } = then_block.stmts.first()? else {
                return None;
            };
            let Stmt::Expr { expr: step, .. } = body.stmts.last()? else {
                return None;
            };
            let (binding, domain, round) = match &step.kind {
                // The loop over `a..b`.
                ExprKind::If {
                    then_block: round, ..
                } => {
                    let (Stmt::Let { name, .. }, Stmt::Let { expr: end, .. }) =
                        (round.stmts.first()?, then_block.stmts.get(1)?)
                    else {
                        return None;
                    };
                    let domain = Domain::Range {
                        start: first,
                        end,
                        is_inclusive: then_block.stmts.len() == 3,
                    };
                    (name.as_str(), domain, round)
                }
                // The loop over an iterator.
                ExprKind::Match { arms, .. } => {
                    let some = arms.first()?;
                    let PatternKind::Variant { args, .. } = &some.pattern.kind else {
                        return None;
                    };
                    let (PatternKind::Var(item), ExprKind::Call { args, .. }) =
                        (&args.first()?.kind, &first.kind)
                    else {
                        return None;
                    };
                    let ExprKind::If {
                        then_block: round, ..
                    } = &some.body.kind
                    else {
                        return None;
                    };
                    let binding = match item.starts_with("aic_for_item_") {
                        true => ast::DISCARD_BINDING,
                        false => item.as_str(),
                    };
                    (binding, Domain::Values(args.first()?), round)
                }
                _ => return None,
            };
            let Stmt::Expr { expr: check, .. } = round.stmts.last()? else {
                return None;
            };
            let ExprKind::If { cond, .. } = &check.kind else {
                return None;
            };
            Some(Quantifier {
                word,
                binding,
                domain,
                condition: cond,
            })
        }
    };
}

quantifier_in!(ast, written_quantifier);
quantifier_in!(ir, quantifier);
