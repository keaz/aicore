//! The types of number literals.
//!
//! A literal without a suffix has no type of its own. It takes the type that the
//! context expects, and next to a value that has a type (`3 < n`, `0..n`,
//! `same(3, n)`, the branches of an `if`) it takes the type of that value. So
//! the checker looks at the other value first. Code generation gets the type of
//! each literal from here and does not choose one itself.

use super::*;

/// The start of the hidden names that `for x in a..b` counts with.
const RANGE_START_PREFIX: &str = "aic_for_range_cur_";
const RANGE_END_PREFIX: &str = "aic_for_range_end_";

impl Checker<'_> {
    /// Tells code generation the type of a literal, unless it is the one that a
    /// literal has without a context.
    pub(super) fn record_literal_type(&mut self, literal: &ir::Expr, ty: &str) {
        if matches!(ty, "Int" | "Float64") {
            self.expr_type_hints.remove(&literal.node);
        } else {
            self.expr_type_hints.insert(literal.node, ty.to_string());
        }
    }

    /// `ty`, when it can say the type of a literal next to a value of this type.
    pub(super) fn literal_context(&self, ty: &str) -> Option<String> {
        let ty = self.normalize_type(&self.base_or_self(ty));
        let is_number = parse_integer_kind(&ty).is_some() || parse_float_kind(&ty).is_some();
        // `Some(3) == o` and `[(1, 2.5), pair]`
        let has_parts = ty.contains('[') && !contains_unresolved_type(&ty);
        (is_number || has_parts).then_some(ty)
    }

    /// Whether the expected type of an expression says the types of its literals.
    pub(super) fn has_literal_context(&self, expected_ty: Option<&str>) -> bool {
        expected_ty.is_some_and(|expected| self.literal_context(expected).is_some())
    }

    /// The type that `expr` gives to the literals next to it. The caller checks
    /// `expr` again, so this reports nothing.
    pub(super) fn context_from(
        &mut self,
        expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> Option<String> {
        let start = self.findings_so_far();
        let ty = self.check_expr(expr, locals, allowed_effects, ctx, contract_mode);
        self.diagnostics.truncate(start.0);
        self.typed_holes.truncate(start.1);
        self.failed_values = start.2;
        self.literal_context(&ty)
    }

    /// The type of the list `[args]`, when the context or an element after a
    /// literal says it: `let v: Vec[Int16] = [1, 2];` and `[1, n]`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn list_type(
        &mut self,
        args: &[ir::Expr],
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> Option<String> {
        let expected = expected_ty.map(|expected| self.normalize_type(expected));
        if let Some(expected) = expected {
            if base_type_name(&expected) == "Vec" && !contains_unresolved_type(&expected) {
                return Some(expected);
            }
        }
        // A number is no value of a refinement type: `[port, 3]` has the type of the values
        // inside, like `[3, port]`.
        let can_widen =
            self.refinements.are_used && args.iter().any(|arg| arg.has_untyped_number());
        if !args.first()?.has_untyped_number() && !can_widen {
            return None;
        }
        let typed = args.iter().find(|arg| !arg.has_untyped_number())?;
        let item = self.context_from(typed, locals, allowed_effects, ctx, contract_mode)?;
        Some(format!("Vec[{item}]"))
    }

    /// The type that the other bound gives to a literal in `for x in a..b`. The
    /// parser makes two `let` statements of the bounds; `next` is the statement
    /// after the one for `name`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn range_bound_context(
        &mut self,
        name: &str,
        bound: &ir::Expr,
        next: Option<&ir::Stmt>,
        scope: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> Option<String> {
        if !name.starts_with("aic_for_range_") || !bound.has_untyped_number() {
            return None;
        }
        if let Some(id) = name.strip_prefix(RANGE_END_PREFIX) {
            let start_ty = scope.get(&format!("{RANGE_START_PREFIX}{id}"))?;
            return self.literal_context(start_ty);
        }
        match next {
            Some(ir::Stmt::Let { expr: end, .. })
                if name.starts_with(RANGE_START_PREFIX) && !end.has_untyped_number() =>
            {
                self.context_from(end, scope, allowed_effects, ctx, contract_mode)
            }
            _ => None,
        }
    }

    /// Adds what the expected type of a call says about the type parameters of its
    /// literals: `let x: UInt8 = max(3, 4);`.
    pub(super) fn infer_literals_from_result(
        &self,
        sig: &FnSig,
        expected_ty: Option<&str>,
        generics: &BTreeSet<String>,
        bindings: &mut BTreeMap<String, String>,
    ) {
        let mut from_result = bindings.clone();
        self.infer_from_expected_result(sig, expected_ty, generics, &mut from_result);
        for (generic, ty) in from_result {
            if self.literal_context(&ty).is_some() {
                bindings.entry(generic).or_insert(ty);
            }
        }
    }

    /// Adds what the expected type of a call says about its type parameters.
    pub(super) fn infer_from_expected_result(
        &self,
        sig: &FnSig,
        expected_ty: Option<&str>,
        generics: &BTreeSet<String>,
        bindings: &mut BTreeMap<String, String>,
    ) {
        let Some(expected) = expected_ty else {
            return;
        };
        let expected = self.normalize_type(expected);
        let expected = if sig.is_async && base_type_name(&expected) == "Async" {
            extract_generic_args(&expected)
                .and_then(|args| args.into_iter().next())
                .unwrap_or(expected)
        } else {
            expected
        };
        if !contains_unresolved_type(&expected) {
            let ret = self.normalize_declared(&sig.ret);
            infer_generic_bindings(&ret, &self.normalize_type(&expected), generics, bindings);
            self.infer_from_items(&sig.item_bounds, generics, bindings);
        }
    }
}

/// The order in which the arguments of a generic call are checked. A number
/// literal comes after the arguments that can say its type (`same(3, n)`), but
/// before a closure that gets the types of its parameters from the literal.
pub(super) fn argument_order<'e>(args: impl IntoIterator<Item = &'e ir::Expr>) -> Vec<usize> {
    let mut order = Vec::new();
    let mut literals = Vec::new();
    for (index, arg) in args.into_iter().enumerate() {
        if arg.has_untyped_number() {
            literals.push(index);
            continue;
        }
        if let ir::ExprKind::Closure { params, .. } = &arg.kind {
            if params.iter().any(|param| param.ty.is_none()) {
                order.append(&mut literals);
            }
        }
        order.push(index);
    }
    order.append(&mut literals);
    order
}
