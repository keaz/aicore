//! The types of `invariant` and `decreases` clauses (`E4011`, `E4012`).

use super::*;
use crate::loop_clauses::condition;

impl Checker<'_> {
    /// Checks the condition of a `while` loop and its invariants, and gives the type of
    /// the condition.
    pub(super) fn check_loop_condition(
        &mut self,
        cond: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> String {
        let (invariants, written) = condition(cond);
        for invariant in &invariants {
            let ty = self.check_loop_clause(invariant, locals, allowed_effects);
            let ty = self.operand_type(invariant, ty);
            if self.normalize_type(&ty) != "Bool" && !self.has_failed(&ty) {
                let message = "the `invariant` of a loop must have type Bool";
                let span = invariant.span;
                let diagnostic = Diagnostic::error("E4012", message, self.file, span);
                let diagnostic = diagnostic.with_help(format!("found `{ty}`"));
                self.diagnostics.push(diagnostic);
            }
        }
        let ty = self.check_expr(written, locals, allowed_effects, ctx, contract_mode);
        let ty = self.operand_type(written, ty);
        if !invariants.is_empty() {
            self.expr_types.insert(cond.node, ty.clone());
        }
        ty
    }

    /// Checks `d` of `decreases d`. The measure is an `Int` or fits into one.
    pub(super) fn check_measure(
        &mut self,
        value: &ir::Expr,
        locals: &BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
    ) {
        let ty = self.check_loop_clause(value, locals, allowed_effects);
        let ty = self.widened_type(value, ty, Some("Int"));
        if self.types_compatible("Int", &ty) || self.has_failed(&ty) {
            return;
        }
        let message = "the measure after `decreases` must have type Int";
        let advice = match ty.starts_with("Tuple[") {
            true => "a measure is one Int; write one number for all of them, such as `a + b`",
            false => "write a whole number that gets smaller, such as `n - i` or `xs.len()`",
        };
        let help = format!("found `{ty}`; {advice}");
        let diagnostic = Diagnostic::error("E4011", message, self.file, value.span);
        self.diagnostics.push(diagnostic.with_help(help));
    }

    /// The type of an expression that only reads, like a `requires` clause.
    fn check_loop_clause(
        &mut self,
        clause: &ir::Expr,
        locals: &BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
    ) -> String {
        let errors = self.error_count();
        let mut ctx = ExprContext::default();
        let mut names = locals.clone();
        let ty = self.check_expr(clause, &mut names, allowed_effects, &mut ctx, true);
        self.check_contract_changes(clause, locals, errors);
        ty
    }
}
