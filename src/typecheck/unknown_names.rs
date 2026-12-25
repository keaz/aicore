//! Calls of functions that the checker does not know.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::test_functions::ASSERTIONS;

impl Checker<'_> {
    /// Checks the arguments of a call whose function is not known, and gives the type of
    /// the call. The error about the function must not hide the ones of the arguments.
    pub(super) fn check_args_of_unknown(
        &mut self,
        args: &[ir::Expr],
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> String {
        let others = std::mem::take(&mut self.diagnostics);
        let open_calls = self.open_calls.clone();
        for arg in args {
            self.check_expr(arg, locals, allowed_effects, ctx, contract_mode);
        }
        let mut of_args = std::mem::replace(&mut self.diagnostics, others);
        // The parameters of the function can say the types that an argument leaves open.
        self.open_calls = open_calls;
        of_args.retain(|error| !error.message.starts_with("cannot infer"));
        self.diagnostics.append(&mut of_args);
        "<?>".to_string()
    }

    /// The help for the name of an assertion. Only the tests have it without the import.
    pub(super) fn with_testing_import(&self, error: Diagnostic, name: &str) -> Option<Diagnostic> {
        let is_missing = !self.module_is_imported_in_current_scope("std.testing");
        (is_missing && ASSERTIONS.iter().any(|it| it.0 == name))
            .then(|| self.with_import_fix(error, "std.testing"))
    }
}
