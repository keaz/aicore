//! The help for a function or a type that left a module of `std` (`REMOVED_ITEMS`).

use super::*;
use crate::std_policy;

impl Checker<'_> {
    /// What a program uses in place of `name`: `spawn_task` with an `import std.concurrent;`,
    /// or `concurrent.spawn_task`.
    pub(super) fn help_for_removed_item(&self, name: &str) -> Option<&'static str> {
        let Some((qualifier, name)) = name.rsplit_once('.') else {
            return std_policy::removed_items(name)
                .find(|(module, _)| self.module_is_imported_in_current_scope(module))
                .map(|(_, help)| help);
        };
        let parts: Vec<_> = qualifier.split('.').map(str::to_string).collect();
        let module = self.resolve_qualifier_module(&parts)?;
        std_policy::removed_items(name)
            .find(|(of, _)| *of == module)
            .map(|(_, help)| help)
    }

    /// Reports `error` with that help. Gives it back when `name` never was in `std`.
    pub(super) fn report_removed_item(
        &mut self,
        error: Diagnostic,
        name: &str,
    ) -> Result<(), Diagnostic> {
        match self.help_for_removed_item(name) {
            Some(help) => {
                self.diagnostics.push(error.with_help(help));
                Ok(())
            }
            None => Err(error),
        }
    }
}
