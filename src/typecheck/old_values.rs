//! `old(e)` in `ensures` clauses (`E4010`).

use super::*;
use crate::contracts::old::{misuses, old_values, Misuse};

impl Checker<'_> {
    /// Reports each `old(e)` in `clause` without a value that the start of the function
    /// can keep. It runs after the check of the types.
    pub(super) fn check_old_values(&mut self, clause: &ir::Expr) {
        for (expr, misuse) in misuses(clause) {
            let (message, help) = match misuse {
                Misuse::LaterName(name) => (
                    format!("`{name}` has no value when the function starts, so `old` cannot use it"),
                    match name {
                        "result" => "write `result` outside of `old(..)`".to_string(),
                        _ => format!(
                            "take the old value of the whole and use `{name}` outside: `old(items)[{name}]`"
                        ),
                    },
                ),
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

    /// `old(e)` outside of an `ensures` clause, when the program has no function with this
    /// name.
    pub(super) fn is_misplaced_old(&mut self, callee: &str, span: crate::span::Span) -> bool {
        if callee != "old" {
            return false;
        }
        self.report_old(
            "`old` is only in an `ensures` clause".to_string(),
            "keep the value with `let before = ..;` before the change".to_string(),
            span,
        );
        true
    }

    fn report_old(&mut self, message: String, help: String, span: crate::span::Span) {
        let diagnostic = Diagnostic::error("E4010", message, self.file, span);
        self.diagnostics.push(diagnostic.with_help(help));
    }
}
