//! The parts of a struct literal or of a variant give each other their types.
//!
//! In `Node { kids: [], item: 1.5 }` the list gets its type from `item`, and in
//! `Both(3, n)` the literal gets the type of `n`. The order in which the parts are
//! written does not matter.

use super::fn_effects::Holders;
use super::*;

/// A field of a struct literal, or a part of the payload of a variant.
pub(super) struct GenericPart<'e> {
    pub(super) value: &'e ir::Expr,
    /// The declared type, with the type parameters of the struct or enum.
    pub(super) declared: String,
}

#[derive(Clone, Default)]
pub(super) struct CheckedPart {
    pub(super) ty: String,
    /// Whether the value fits the declared type and the other parts.
    pub(super) fits: bool,
    /// Whether an error in the value was reported.
    pub(super) has_failed: bool,
}

impl Checker<'_> {
    /// Checks `parts` and adds the types that they give to `generics` to
    /// `bindings`. A part whose type stays open (`[]`, `None()`) is checked again
    /// when the others have said it. A struct literal leaves the report of an open
    /// type to its parts; a variant reports it itself (`is_variant`). The result has the
    /// parts that decide the effects of `generics` too.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_generic_parts<'e>(
        &mut self,
        parts: &'e [GenericPart<'e>],
        is_variant: bool,
        generics: &BTreeSet<String>,
        bindings: &mut BTreeMap<String, String>,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> (Vec<CheckedPart>, Holders<'e>) {
        let written = bindings.clone();
        let mut checked = vec![CheckedPart::default(); parts.len()];
        let mut findings = vec![(0..0, 0); parts.len()];
        let order = number_literals::argument_order(parts.iter().map(|part| part.value));
        // The second round goes backwards, so the ranges of `findings` stay right.
        let again = order.iter().rev().map(|index| (*index, true));
        let rounds = order.iter().map(|index| (*index, false)).chain(again);
        for (index, is_again) in rounds {
            let part = &parts[index];
            let hint = substitute_type_vars(&part.declared, bindings, generics);
            let hint = self.normalize_type(&hint);
            let is_open = contains_unresolved_type(&hint);
            if is_again {
                if is_open || !contains_unresolved_type(&checked[index].ty) {
                    continue;
                }
                let (reported, failed) = findings[index].clone();
                self.diagnostics.drain(reported);
                self.failed_values -= failed;
            }
            let (start, failed) = (self.diagnostics.len(), self.failed_values);
            let ty = self.check_expr_with_expected(
                part.value,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                Some(hint.as_str()).filter(|_| !is_open || !is_variant),
            );
            findings[index] = (start..self.diagnostics.len(), self.failed_values - failed);
            let found = self.normalize_type(&ty);
            // Code generation knows the types of the fields of a struct.
            if is_variant || !generics.is_empty() {
                self.record_part_type(part.value, &found, &hint);
            }
            let declared = self.normalize_declared(&part.declared);
            checked[index] = CheckedPart {
                fits: infer_generic_bindings(&declared, &found, generics, bindings),
                has_failed: self.failed_values > failed,
                ty,
            };
        }
        let values = parts.iter().zip(&checked);
        let values = values.map(|(part, it)| (part.value, part.declared.as_str(), it.ty.clone()));
        let holders = self.keep_inner_effects(values, &written, bindings);
        (checked, holders)
    }

    /// The type of a part in the payload of its variant: the declared one when the
    /// value `found` widens to it, becomes a trait object, or is a function with fewer
    /// effects, as an argument does.
    pub(super) fn type_in_payload(
        &mut self,
        part: &GenericPart,
        found: String,
        generics: &BTreeSet<String>,
        bindings: &BTreeMap<String, String>,
    ) -> String {
        let declared = substitute_type_vars(&part.declared, bindings, generics);
        let declared = self.normalize_type(&declared);
        if self.takes_type_of_place(&declared, &found) {
            return declared;
        }
        let kind_of = |ty: &str| parse_integer_kind(&self.normalize_type(ty));
        match (kind_of(&declared), kind_of(&found)) {
            (Some(to), Some(from)) if to != from && integer_conversion_is_lossless(to, from) => {
                self.cast_to_integer(part.value, &declared);
                declared
            }
            _ => found,
        }
    }
}
