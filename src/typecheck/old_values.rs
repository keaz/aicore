//! `old(e)` in `ensures` clauses (`E4010`).

use super::*;
use crate::contracts::old::{misuses, old_values, visit, Misuse};
use crate::span::Span;

const OLD: &str = "old";

impl Checker<'_> {
    /// Reports each `old(e)` in `clause` without a value that the start of the function
    /// can keep. It runs after the check of the types.
    ///
    /// `names` has the parameters and `result`.
    pub(super) fn check_old_values(&mut self, clause: &ir::Expr, names: &BTreeMap<String, String>) {
        self.check_functions_named_old(clause, names);
        for (expr, misuse) in misuses(clause) {
            let (message, help) = match misuse {
                Misuse::LaterName { name, value } => {
                    let message = "has no value when the function starts, so `old` cannot use it";
                    let help = match name {
                        "result" => "write `result` outside of `old(..)`".to_string(),
                        _ => match self.with_name_outside(value, expr.span) {
                            Some(outside) => format!(
                                "take the old value of the whole and use `{name}` outside: `{outside}`"
                            ),
                            None => format!(
                                "take the old value that `{name}` comes from, as in \
                                 `old(items)[i]` or `match old(item) {{ .. }}`"
                            ),
                        },
                    };
                    (format!("`{name}` {message}"), help)
                }
                Misuse::Nested => (
                    "`old` stands inside of another `old`".to_string(),
                    "remove one of them".to_string(),
                ),
            };
            self.report_old(message, help, expr.span);
        }
        for old in old_values(clause) {
            let Some(ty) = self.expr_types.get(&old.value.node).cloned() else {
                continue;
            };
            if !self.has_one_owner(&ty) {
                continue;
            }
            let (message, help) = match references::is_reference_type(&ty) {
                true => (
                    format!("`old` cannot keep a '{ty}': what it refers to can change"),
                    "take the value: `old(*r)`, or a part of it: `old(r.count)`",
                ),
                false => (
                    format!("`old` cannot keep a '{ty}', because it has one owner"),
                    "take what the clause needs from it: `old(items.len())`",
                ),
            };
            self.report_old(message, help.to_string(), old.expr.span);
        }
    }

    /// What to write for `old(value)` when `value` is an element such as `xs[i].count`
    /// and the name at `index` has no value yet: `old(xs)[i].count`.
    fn with_name_outside(&self, value: &ir::Expr, index: Span) -> Option<String> {
        let text = self.span_text(value.span)?;
        let end = index.start.checked_sub(value.span.start + 1)?;
        let (items, rest) = text.split_at_checked(end)?;
        let is_place = |it: char| it.is_alphanumeric() || matches!(it, '_' | '.');
        if !rest.starts_with('[') || !items.chars().all(is_place) {
            return None;
        }
        let mut ty = None;
        visit(value, &mut |expr| {
            if expr.span.start == value.span.start && expr.span.end == value.span.start + end {
                ty = self.expr_types.get(&expr.node);
            }
        });
        let ty = ty?;
        let kept = match self.reference_target(ty) {
            Some(target) if !self.has_one_owner(&target) => format!("*{items}"),
            None if !self.has_one_owner(ty) => items.to_string(),
            _ => format!("{items}.clone()"),
        };
        Some(format!("old({kept}){rest}"))
    }

    /// In `ensures`, `old(e)` is never a call. Without an error, a program with a function
    /// of this name would have a clause that says something else than its text.
    fn check_functions_named_old(&mut self, clause: &ir::Expr, names: &BTreeMap<String, String>) {
        let is_value = (names.get(OLD)).is_some_and(|ty| base_type_name(ty) == "Fn");
        let modules = self.resolution.function_modules.get(OLD);
        let is_function = modules.is_some_and(|modules| {
            let mut modules = modules.iter();
            modules.any(|module| self.module_is_imported_in_current_scope(module))
        });
        let (other, help) = match (is_value, is_function) {
            (true, _) => ("parameter `old`", "give the parameter another name"),
            (_, true) => (
                "function `old` of this program",
                "give the function another name",
            ),
            _ => return,
        };
        for old in old_values(clause) {
            let message = format!(
                "`old` in an `ensures` clause is the value from before the call, and not the {other}"
            );
            self.report_old(message, help.to_string(), old.expr.span);
        }
    }

    /// `old(e)` outside of an `ensures` clause, when the program has no function with this
    /// name.
    pub(super) fn is_misplaced_old(&mut self, callee: &str, span: Span) -> bool {
        if callee != OLD {
            return false;
        }
        self.report_old(
            "`old` is only in an `ensures` clause".to_string(),
            "keep the value with `let before = ..;` before the change".to_string(),
            span,
        );
        true
    }

    fn report_old(&mut self, message: String, help: String, span: Span) {
        let diagnostic = Diagnostic::error("E4010", message, self.file, span);
        self.diagnostics.push(diagnostic.with_help(help));
    }
}
