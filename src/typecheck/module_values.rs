//! A function as a value by its module: `let add = a.util.add;`.
//!
//! `type_names` replaces the paths of constants and of unit structs before the
//! checker runs. Functions keep the path, because their own name does not say the
//! module.

use super::*;

impl Checker<'_> {
    /// The type of `base.field` when `base` is the path of a module, or when it can
    /// only be meant as one; an error is reported then. `None` for the field of a
    /// value.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn type_of_module_member(
        &mut self,
        expr: &ir::Expr,
        base: &ir::Expr,
        field: &str,
        locals: &BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> Option<String> {
        let path = self.extract_callee_path(base)?;
        if locals.contains_key(&path[0]) || self.const_types.contains_key(&path[0]) {
            return None;
        }
        let written = format!("{}.{field}", path.join("."));
        let Some(module) = self.resolve_qualifier_module(&path) else {
            self.report_missing_module(&path, &written, base, expr)?;
            return Some("<?>".to_string());
        };
        let key = (module, field.to_string());
        if !self.resolution.module_function_infos.contains_key(&key) {
            self.report_unknown_module_member(&key.0, field, &written, expr);
            return Some("<?>".to_string());
        }
        self.modules_of_values.insert(expr.node, key.0);
        let mut function = expr.clone();
        function.kind = ir::ExprKind::Var(key.1);
        let ty = self.check_expr(
            &function,
            &mut BTreeMap::new(),
            allowed_effects,
            ctx,
            contract_mode,
        );
        // No local name can hide the whole path. `value_symbols` has the function.
        function.kind = ir::ExprKind::Var(written);
        self.expr_rewrites.insert(expr.node, function);
        Some(ty)
    }

    /// Reports that `path` is no module, when nothing else can be meant by it.
    fn report_missing_module(
        &mut self,
        path: &[String],
        written: &str,
        base: &ir::Expr,
        expr: &ir::Expr,
    ) -> Option<()> {
        // `a.util.one.name` has the value `a.util.one` in it.
        let is_module = |path: &[String]| self.resolve_qualifier_module(path).is_some();
        if (1..path.len()).any(|end| is_module(&path[..end])) {
            return None;
        }
        let imports = self.imports_for_current_module();
        let diagnostic = if imports.contains(written) {
            let message = format!("'{written}' is a module, not a value");
            Diagnostic::error("E1208", message, self.file, expr.span)
                .with_help("name a function or a constant of the module")
        } else if (imports.iter()).any(|import| import.split('.').next() == Some(&path[0])) {
            let message = format!("module qualifier '{}' is not imported", path.join("."));
            Diagnostic::error("E2102", message, self.file, base.span)
                .with_help("add an explicit import for that module")
        } else {
            return None;
        };
        self.diagnostics.push(diagnostic);
        Some(())
    }

    fn report_unknown_module_member(
        &mut self,
        module: &str,
        field: &str,
        written: &str,
        expr: &ir::Expr,
    ) {
        let message = format!("unknown symbol '{written}'");
        let mut diagnostic = Diagnostic::error("E1208", message, self.file, expr.span);
        let names = self.resolution.module_functions.get(module);
        let names = names.into_iter().flatten().map(String::as_str);
        let names = names.filter(|name| !name.starts_with("aic_") && !name.contains("::"));
        if let Some(suggested) = crate::suggest::closest_name(field, names.collect::<Vec<_>>()) {
            let range = self.identifier_range_in(expr.span, field, true);
            diagnostic = Self::with_did_you_mean(diagnostic, field, &suggested, range);
        }
        self.diagnostics.push(diagnostic);
    }
}
