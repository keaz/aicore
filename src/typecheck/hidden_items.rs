//! `E2102` for the use of an item that the current module cannot use: it is
//! private in another module, or `pub(crate)` in another package.

use super::*;

impl Checker<'_> {
    /// E2102 for an item (`kind` is `type`, `trait` or `enum`) that is not
    /// accessible from the current module.
    pub(super) fn hidden_item_diagnostic(
        &self,
        kind: &str,
        module: &str,
        name: &str,
        visibility: Visibility,
        span: crate::span::Span,
    ) -> Diagnostic {
        let item = format!("{module}.{}", crate::type_names::written(name));
        if self.crate_item_outside_package(module, visibility) {
            return self.crate_boundary_diagnostic(kind, module, &item, span);
        }
        let message = format!("{kind} '{item}' is private and not accessible from this module");
        Diagnostic::error("E2102", message, self.file, span).with_help(format!(
            "mark '{item}' as `pub` or use it within module '{module}'."
        ))
    }

    /// The module and the visibility of the type of a value when the current
    /// module cannot use that type. A public function can return such a value.
    pub(super) fn hidden_type_of_value(&self, ty: &str) -> Option<(String, Visibility)> {
        let normalized = self.normalize_type(ty);
        let base = base_type_name(&normalized);
        let of_struct = self.resolution.structs.get(base);
        let of_struct = of_struct.map(|info| (&info.module, info.visibility));
        let of_enum = self.resolution.enums.get(base);
        let of_enum = of_enum.map(|info| (&info.module, info.visibility));
        let (module, visibility) = of_struct.or(of_enum)?;
        let is_hidden = !self.field_is_accessible_from_current(module, visibility);
        is_hidden.then(|| (module.clone(), visibility))
    }

    /// Reports E2102 when the current module cannot use the type of a value.
    /// Returns whether it reported.
    pub(super) fn report_hidden_type_of_value(
        &mut self,
        ty: &str,
        span: crate::span::Span,
    ) -> bool {
        let Some((module, visibility)) = self.hidden_type_of_value(ty) else {
            return false;
        };
        let name = self.user_struct_name(ty);
        let diagnostic = self.hidden_item_diagnostic("type", &module, &name, visibility, span);
        self.diagnostics.push(diagnostic);
        true
    }

    /// Reports E2102 when the current module cannot use the method `name`
    /// (`Type::method`): it is private there, or its trait is. Returns whether
    /// it reported.
    pub(super) fn report_hidden_method(
        &mut self,
        symbol: Option<ir::SymbolId>,
        name: &str,
        span: crate::span::Span,
    ) -> bool {
        let Some(symbol) = symbol else {
            return false;
        };
        if let Some(trait_name) = self.impl_method_traits.get(&symbol).cloned() {
            return self.report_crate_hidden_trait(&trait_name, span);
        }
        let Some((module, visibility)) = self.hidden_method(symbol, name) else {
            return false;
        };
        let diagnostic = self.inaccessible_function_diagnostic(&module, name, visibility, span);
        self.diagnostics.push(diagnostic);
        true
    }

    /// The module and the visibility of an inherent method that this module cannot use.
    fn hidden_method(&self, symbol: ir::SymbolId, name: &str) -> Option<(String, Visibility)> {
        let module = self.function_module_by_symbol.get(&symbol)?;
        let key = (module.clone(), name.to_string());
        let info = self.resolution.module_function_infos.get(&key)?;
        let is_hidden =
            name.contains("::") && !self.function_is_accessible_from_current(module, info);
        is_hidden.then(|| (key.0, info.visibility))
    }

    /// Whether this module can call the inherent method `name` (`Type::method`).
    pub(super) fn can_call_method(&self, symbol: ir::SymbolId, name: &str) -> bool {
        self.hidden_method(symbol, name).is_none()
    }
}
