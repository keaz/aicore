//! The arguments and the type parameters of a method that a trait bound offers.
//!
//! `fn choose[U](self: T, a: U, b: U) -> U` of a trait has a type parameter of its
//! own. In `p.choose(1, 2)` with `p: P` and `P: Pick`, the arguments and the type
//! that the code around the call expects say what `U` is, as for a call of a
//! generic function.

use super::fn_effects::Holders;
use super::*;

/// A call of a trait method through a bound, with the types as the trait writes
/// them.
#[derive(Clone, Copy)]
pub(super) struct BoundCall<'a> {
    /// `Trait::method`.
    pub(super) name: &'a str,
    pub(super) method: &'a FunctionInfo,
    pub(super) params: &'a [String],
    pub(super) ret: &'a str,
    /// The names in `params` and `ret` that stand for a type: the type parameters
    /// of the trait and of the method, and `Self`.
    pub(super) names: &'a BTreeSet<String>,
}

impl BoundCall<'_> {
    fn is_generic(&self) -> bool {
        !self.method.generics.is_empty()
    }
}

impl Checker<'_> {
    /// Checks the arguments of `call_expr` and gives their types, with the ones that
    /// decide the effects of type parameters. `bindings` has the
    /// type arguments of the trait and gets those of the method; `effects` learns what
    /// the arguments need.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_bound_call_args<'e>(
        &mut self,
        call: &BoundCall<'e>,
        bindings: &mut BTreeMap<String, String>,
        effects: &mut Option<EffectVariables>,
        args: &'e [ir::Expr],
        call_expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> (Vec<String>, Holders<'e>) {
        let written = bindings.clone();
        if let Some(expected) = expected_ty.filter(|_| call.is_generic()) {
            // An argument can have the type that implements the trait of a `dyn`.
            let expected = self.normalize_type(expected);
            let mut found = BTreeMap::new();
            if expected.contains("dyn ") {
                let ret = self.normalize_declared(call.ret);
                infer_generic_bindings(&ret, &expected, call.names, &mut found);
            }
            found.retain(|_, ty| ty.contains("dyn ") && !contains_unresolved_type(ty));
            for (name, ty) in found {
                bindings.entry(name).or_insert(ty);
            }
        }
        let mut items = self.item_bounds_of(call.method);
        let mut types = Vec::with_capacity(args.len());
        let mut findings = Vec::with_capacity(args.len());
        for (index, arg) in args.iter().enumerate() {
            let param = call.params.get(index + 1);
            let expected = param.map(|param| {
                let param = self.applied_type(param, bindings, call.names);
                match effects {
                    Some(effects) => effects.hint(&param),
                    None => param,
                }
            });
            let start = self.findings_so_far();
            let found = self.check_expr_with_expected(
                arg,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                expected.as_deref(),
            );
            findings.push((start, self.findings_so_far()));
            if let Some(param) = param.filter(|_| call.is_generic()) {
                self.infer_from_argument(param, &found, call, bindings);
            }
            if let (Some(param), Some(effects)) = (param, effects.as_mut()) {
                self.learn_effects(effects, param, &found, arg.span);
                self.learn_from_items(effects, &items, call.names, bindings, call_expr.span);
            }
            types.push(found);
        }
        if !call.is_generic() {
            return (types, Holders::new());
        }
        if let Some(expected) = expected_ty {
            let mut expected = self.normalize_type(expected);
            if call.method.is_async && base_type_name(&expected) == "Async" {
                let inner = extract_generic_args(&expected).and_then(|mut args| args.pop());
                expected = inner.unwrap_or(expected);
            }
            if !contains_unresolved_type(&expected) {
                let ret = self.normalize_declared(call.ret);
                infer_generic_bindings(&ret, &expected, call.names, bindings);
            }
        }
        // An argument such as `None()` gets its type from the others. In reverse
        // order, the ranges of the findings before it stay valid.
        for (index, arg) in args.iter().enumerate().rev() {
            let Some(param) = call.params.get(index + 1) else {
                continue;
            };
            let mut expected = self.applied_type(param, bindings, call.names);
            if !contains_unresolved_type(&types[index]) || contains_unresolved_type(&expected) {
                continue;
            }
            if let Some(effects) = effects.as_mut() {
                effects.forget(arg.span);
                expected = effects.fill(&expected);
            }
            let ((first, _, failed_before), (last, _, failed_after)) = findings[index];
            self.diagnostics.drain(first..last);
            self.failed_values -= failed_after - failed_before;
            let found = self.check_expr_with_expected(
                arg,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                Some(&expected),
            );
            self.infer_from_argument(param, &found, call, bindings);
            if let Some(effects) = effects.as_mut() {
                self.learn_effects(effects, param, &found, arg.span);
                self.learn_from_items(effects, &items, call.names, bindings, call_expr.span);
            }
            types[index] = found;
        }
        let values = args.iter().zip(call.params.iter().skip(1)).zip(&types);
        let values = values.map(|((arg, param), ty)| (arg, param.as_str(), ty.clone()));
        let holders = self.keep_inner_effects(values, &written, bindings);
        let params: Vec<_> = (0..args.len()).map(|index| Some(index + 1)).collect();
        self.record_generic_argument_hints(
            call.names,
            bindings,
            args,
            &types,
            &params,
            call.params,
        );
        self.check_generic_bounds(&call.method.generic_bounds, bindings, call_expr.span);
        if let Some(effects) = effects {
            effects.fill_items(&mut items);
        }
        if !effects
            .as_ref()
            .is_some_and(EffectVariables::has_contradiction)
        {
            self.check_item_bounds(&items, bindings, call_expr.span);
        }
        self.note_open_bound_call(call, bindings, args, &types, call_expr, locals);
        (types, holders)
    }

    fn infer_from_argument(
        &self,
        param: &str,
        found: &str,
        call: &BoundCall,
        bindings: &mut BTreeMap<String, String>,
    ) {
        let (param, found) = (self.normalize_declared(param), self.normalize_type(found));
        infer_generic_bindings(&param, &found, call.names, bindings);
        if !call.method.item_bounds.is_empty() {
            let items = self.item_bounds_of(call.method);
            self.infer_from_items(&items, call.names, bindings);
        }
    }

    /// Remembers a call that leaves a type parameter of the method open. The code
    /// after it can still fix it.
    fn note_open_bound_call(
        &mut self,
        call: &BoundCall,
        bindings: &BTreeMap<String, String>,
        args: &[ir::Expr],
        types: &[String],
        call_expr: &ir::Expr,
        locals: &BTreeMap<String, String>,
    ) {
        self.open_calls.remove(&call_expr.node);
        let is_named = |generic: &str| {
            any_type_uses_generic_param(call.params, generic)
                || type_uses_generic_param(call.ret, generic)
        };
        let is_open = |generic: &&String| {
            let known = bindings.get(*generic);
            is_named(generic) && known.is_none_or(|ty| contains_unresolved_type(ty))
        };
        let open: Vec<_> = (call.method.generics.iter().filter(is_open).cloned()).collect();
        // The argument is the cause when it is open or has an error itself.
        let has_open_argument = types.iter().any(|ty| contains_unresolved_type(ty))
            && (names_open_local(args, locals)
                || (args.iter()).any(|arg| self.has_open_call(arg) || self.has_error_in(arg)));
        if open.is_empty() || has_open_argument || args.len() + 1 != call.params.len() {
            return;
        }
        let open_call = OpenCall {
            code: "E1212",
            file: self.file.to_string(),
            span: call_expr.span,
            message: format!(
                "cannot infer generic parameters for '{}': {}",
                call.name,
                open.join(", ")
            ),
            help: "bind the argument or the result to a name with a type annotation".to_string(),
        };
        self.open_calls.insert(call_expr.node, open_call);
    }

    /// The type of the result of a call with the type arguments `bindings`.
    pub(super) fn bound_call_result(
        &mut self,
        call: &BoundCall,
        bindings: &BTreeMap<String, String>,
        call_expr: &ir::Expr,
        expected_ty: Option<&str>,
    ) -> String {
        let mut ret = self.applied_type(call.ret, bindings, call.names);
        if call.is_generic() {
            self.validate_collection_element_types(&ret, call_expr.span);
        }
        if call.method.is_async {
            ret = format!("Async[{ret}]");
        }
        if let Some(expected) = expected_ty.filter(|_| contains_unresolved_type(&ret)) {
            let expected = self.normalize_type(expected);
            if self.types_compatible(&ret, &expected) {
                ret = self.merge_compatible_types(&ret, &expected);
            }
        }
        ret
    }

    /// The type arguments of the method for the code generator, one for each of its
    /// type parameters. Without all of them, the types of the values decide there.
    pub(super) fn bound_call_type_args(
        &self,
        call: &BoundCall,
        bindings: &BTreeMap<String, String>,
    ) -> Vec<String> {
        let types = call.method.generics.iter().map(|generic| {
            let ty = self.normalize_type(bindings.get(generic)?);
            (!contains_unresolved_type(&ty)).then_some(ty)
        });
        types.collect::<Option<_>>().unwrap_or_default()
    }

    /// Reports each type argument in `bindings` that does not satisfy a bound of its
    /// type parameter (`E1258`).
    pub(super) fn check_generic_bounds(
        &mut self,
        generic_bounds: &BTreeMap<String, Vec<String>>,
        bindings: &BTreeMap<String, String>,
        span: crate::span::Span,
    ) {
        for (generic, bounds) in generic_bounds {
            let known = bindings.get(generic);
            let Some(ty) = known.filter(|ty| !contains_unresolved_type(ty)) else {
                continue;
            };
            for bound in bounds {
                let marker_failure = self.marker_trait_failure_reason(bound, ty);
                if self.type_satisfies_trait_bound(bound, ty) {
                    continue;
                }
                let help = if Self::is_auto_marker_trait(bound) {
                    let reason =
                        marker_failure.unwrap_or_else(|| format!("type '{ty}' is not {bound}"));
                    format!(
                        "{reason}; use a {bound}-safe type or move only {bound} values across concurrency boundaries"
                    )
                } else if let Some(reason) = self.core_bound_failure(bound, ty) {
                    reason
                } else if self.is_type_param(ty) {
                    self.bound_to_add(ty, bound)
                } else {
                    self.how_to_satisfy(bound, ty)
                };
                let message =
                    format!("type '{ty}' does not satisfy trait bound '{generic}: {bound}'");
                self.diagnostics
                    .push(Diagnostic::error("E1258", message, self.file, span).with_help(help));
            }
        }
    }
}
