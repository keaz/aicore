//! The effects in help texts and fixes, with the names that the module of the
//! function can write.

use super::*;
use crate::effect_names::EffectNames;

impl Checker<'_> {
    /// `effects` in a clause of the current module.
    pub(super) fn effect_names<'e>(
        &self,
        effects: impl IntoIterator<Item = &'e String>,
    ) -> EffectNames {
        self.effect_names_in(effects, &self.current_module_name())
    }

    /// `effects` in a clause of the function `key`.
    pub(super) fn effect_names_of<'e>(
        &self,
        effects: impl IntoIterator<Item = &'e String>,
        key: &str,
    ) -> EffectNames {
        let symbol = self.fn_sig_for_key(key).and_then(|sig| sig.symbol);
        let module = symbol.and_then(|it| self.function_module_by_symbol.get(&it));
        match module {
            Some(module) => self.effect_names_in(effects, module),
            None => self.effect_names(effects),
        }
    }

    pub(super) fn effect_names_in<'e>(
        &self,
        effects: impl IntoIterator<Item = &'e String>,
        module: &str,
    ) -> EffectNames {
        let imports = self.resolution.module_imports.get(module);
        let imports = imports.unwrap_or(&self.resolution.imports);
        self.effect_index.names_in(effects, module, imports)
    }

    /// Gives the errors at the calls of a function the same fix for its clause as `fix`,
    /// which also counts the effects behind these calls. `liyana diag apply-fixes` takes no
    /// fix when two of them write different texts to one place.
    pub(super) fn widen_clause_fixes(&mut self, file: &str, fix: &SuggestedFix) {
        let errors = self.diagnostics.iter_mut();
        let errors = errors.filter(|it| it.code == "E2001" && it.spans[0].file == file);
        for old in errors.flat_map(|error| &mut error.suggested_fixes) {
            if (old.start, old.end) == (fix.start, fix.end) && old.message == fix.message {
                old.replacement.clone_from(&fix.replacement);
            }
        }
    }
}

/// Adds the fix of a clause and the imports of the names in it. `source` is the
/// file with the clause.
pub(super) fn with_clause_fix(
    diagnostic: Diagnostic,
    fix: Option<SuggestedFix>,
    names: &EffectNames,
    source: &str,
) -> Diagnostic {
    let Some(fix) = fix else {
        return diagnostic;
    };
    let imports = names.imports.iter();
    imports.fold(diagnostic.with_fix(fix), |diagnostic, module| {
        diagnostic.with_fix(crate::import_fix::import_fix(source, module))
    })
}
