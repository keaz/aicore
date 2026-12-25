//! Operators of other languages that this language reads in another way: `a ** b` is
//! `a * (*b)`, `x?.name` returns from the function, and `0 < a < 3` compares a `Bool`.

use super::*;
use crate::ast::BinOp;

impl Checker<'_> {
    /// Adds the help for `a ** b` and `x?.name` to the errors of `expr`, which came after
    /// the first `known` diagnostics.
    pub(super) fn help_with_foreign_operator(&mut self, expr: &ir::Expr, known: usize) {
        let is_try = matches!(expr.kind, ir::ExprKind::Try { .. });
        let is_dereference = matches!(&expr.kind, ir::ExprKind::FieldAccess { field, .. }
            if is_dereference(field));
        if !(is_try || is_dereference) || self.diagnostics.len() <= known {
            return;
        }
        let Some(source) = self.source.as_deref() else {
            return;
        };
        let span = expr.span;
        let (codes, help): (&[&str], _) = if is_try {
            let after = source.get(span.end..).unwrap_or_default();
            if !after.starts_with('.') {
                return;
            }
            let help = "`x?.name` returns from the function when `x` has no value; `x.map(|it: T| it.name)` keeps an `Option`";
            (&["E1260", "E1261"], help)
        } else {
            let before = source.get(..span.start).unwrap_or_default();
            if !before.ends_with('*') {
                return;
            }
            let help = "`**` is no operator: `math.pow(a, b)` of `std.math` is the power of two `Float` values, and `a * a` the square";
            (&["E1338"], help)
        };
        let mut errors = self.diagnostics[known..].iter_mut();
        let is_here = |it: &&mut Diagnostic| {
            let place = it.spans.first();
            codes.contains(&&*it.code)
                && place.is_some_and(|at| (at.start, at.end) == (span.start, span.end))
        };
        if let Some(error) = errors.find(is_here) {
            // `remove the *` would be the wrong answer.
            error.help.retain(|_| is_try);
            error.help.push(help.to_string());
        }
    }

    /// The error about `0 < a < 3` with the fix `0 < a && a < 3`.
    pub(super) fn with_chained_comparison(
        &mut self,
        error: Diagnostic,
        operands: &number_types::Operands<'_>,
    ) -> Result<Diagnostic, Diagnostic> {
        let Some(lhs) = operands.lhs.filter(|_| operands.op.is_comparison()) else {
            return Err(error);
        };
        let middle = match &lhs.kind {
            ir::ExprKind::Binary { op, rhs, .. } if BinOp::is_comparison(*op) => rhs,
            _ => return Err(error),
        };
        let source = self.source.as_deref().unwrap_or_default();
        // `(a < b) == c` is no chain.
        let is_chain = !source
            .get(lhs.span.start..)
            .unwrap_or_default()
            .starts_with('(')
            || lhs.span.start == first_span(lhs).start;
        let Some(text) = self.span_text(middle.span).filter(|_| is_chain) else {
            return Err(error);
        };
        let text = format!(" && {text}");
        // Another value than a name or a number would be computed twice.
        let is_simple = matches!(
            middle.kind,
            ir::ExprKind::Var(_) | ir::ExprKind::Int(..) | ir::ExprKind::Float(..)
        );
        let second = ir::ExprKind::Binary {
            op: operands.op,
            lhs: middle.clone(),
            rhs: Box::new(operands.rhs.clone()),
        };
        let second = self.synthetic_expr(second, operands.rhs.span);
        let is_right = is_simple && !self.is_trial && {
            let mut locals = operands.locals.cloned().unwrap_or_default();
            let (_, errors) = self.errors_of(|checker| {
                let effects = BTreeSet::new();
                let mut ctx = ExprContext::default();
                checker.check_expr(&second, &mut locals, &effects, &mut ctx, false)
            });
            errors.is_empty()
        };
        Ok(error
            .with_help("a comparison has two sides: write `a < b && b < c`")
            .with_fix(SuggestedFix {
                message: "write two comparisons".to_string(),
                replacement: Some(text),
                start: Some(lhs.span.end),
                end: Some(lhs.span.end),
                confidence: Confidence::certain_if(is_right),
            }))
    }
}

/// The place of the first operand.
fn first_span(expr: &ir::Expr) -> crate::span::Span {
    match &expr.kind {
        ir::ExprKind::Binary { lhs, .. } => first_span(lhs),
        _ => expr.span,
    }
}

#[cfg(test)]
mod tests {
    use super::super::fix_tests::{diagnostics_for, fix_and_recheck};

    #[test]
    fn a_chain_of_comparisons_becomes_two() {
        for (chain, fixed) in [
            ("0 < a < 3", "0 < a && a < 3"),
            ("0 <= a != b", "0 <= a && a != b"),
            ("a > b >= 1", "a > b && b >= 1"),
        ] {
            let source = format!("fn f(a: Int, b: Int) -> Bool {{ {chain} }}\n");
            let text = fix_and_recheck(&source);
            assert!(text.contains(fixed), "{text}");
        }
    }

    #[test]
    fn operators_of_other_languages_have_a_help() {
        for (body, help) in [
            ("let n = 2 ** 3; n", "`math.pow(a, b)`"),
            ("let p = Some((1, 2)); p?.0", "`x.map(|it: T| it.name)`"),
        ] {
            let found = diagnostics_for(&format!("fn f() -> Int {{ {body} }}\n"));
            let helps: Vec<_> = found.iter().flat_map(|it| &it.help).collect();
            assert!(helps.iter().any(|it| it.contains(help)), "{found:#?}");
            assert!(
                !helps.iter().any(|it| it.contains("remove the `*`")),
                "{found:#?}"
            );
        }
    }
}
