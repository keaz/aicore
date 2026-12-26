//! The help for a function, a type or a field that left `std` (`REMOVED_ITEMS`,
//! `REMOVED_FIELDS`).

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

    /// The error for a field in a literal of `ty` that the type does not have. `written` has
    /// the names of all fields in the literal.
    pub(super) fn unknown_literal_field(
        &self,
        info: &StructInfo,
        ty: &str,
        field: &str,
        written: &BTreeSet<&str>,
        span: crate::span::Span,
    ) -> Diagnostic {
        let ty = self.user_struct_name(ty);
        let message = format!("struct member '{ty}.{field}' does not exist");
        let error = Diagnostic::error("E1225", message, self.file, span);
        if let Some(help) = std_policy::removed_field(&info.module, &ty, field) {
            return error.with_help(help);
        }
        let names = info.fields.keys().map(String::as_str).filter(|name| {
            let visibility = info.field_visibility.get(*name);
            visibility.is_none_or(|it| self.field_is_accessible_from_current(&info.module, *it))
        });
        let names = names.collect::<Vec<_>>();
        let missing = names.iter().copied().filter(|name| !written.contains(name));
        if let Some(close) = crate::suggest::closest_name(field, missing) {
            let place = self.identifier_range_in(span, field, false);
            return Self::with_did_you_mean(error, field, &close, place);
        }
        match names.is_empty() {
            true => error,
            false => error.with_help(format!("'{ty}' has the fields `{}`", names.join("`, `"))),
        }
    }
}
