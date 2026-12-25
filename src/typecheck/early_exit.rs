//! The early exit of `?`, when it is more than a return of the same error.
//!
//! - The function returns another error type. An `impl IntoError[ParseError,
//!   AppError]` (`std.traits`) says how the error converts, so `x?` means
//!   `match x { Ok(v) => v, Err(e) => return Err(e.into_error()) }`. Without such an
//!   `impl` the two types are `E1262`.
//! - The function has `ensures`, which `contracts.rs` checks at each `return`.
//!
//! The checker makes the `match` (`TypecheckOutput::expr_rewrites`), and each later
//! pass treats the early exit like one that the program writes.

use super::*;
use crate::core_traits::MODULE;

const TRAIT: &str = "IntoError";
const METHOD: &str = "into_error";

/// The names in the code that the checker makes. No program can write them.
const OPERAND: &str = "$try_operand";
const VALUE: &str = "$try_value";
const ERROR: &str = "$try_error";

/// What converts an error.
pub(super) enum ErrorConversion {
    /// The method of an `impl`: its module and the name of the function.
    Method(String, String),
    /// The method that a bound of a type parameter promises.
    Bound(TraitBoundMethod),
}

/// The expression `operand?` in a function or closure that returns `function_ret`.
pub(super) struct TryExpr<'a> {
    pub(super) expr: &'a ir::Expr,
    pub(super) operand: &'a ir::Expr,
    pub(super) operand_ty: &'a str,
    pub(super) function_ret: &'a str,
}

impl Checker<'_> {
    /// Checks `?` on an error of the type `from` in a function with the error type
    /// `to`: the error converts, or the two types are an error of the program.
    pub(super) fn check_error_conversion(
        &mut self,
        tried: &TryExpr,
        (from, to): (&str, &str),
        locals: &BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) {
        let Some(conversion) = self.error_conversion(from, to) else {
            self.report_error_mismatch(tried.expr.span, from, to);
            return;
        };
        let span = tried.expr.span;
        let error = self.synthetic_expr(ir::ExprKind::Var(ERROR.to_string()), span);
        let node = self.synthetic_node();
        let (callee, args) = match conversion {
            ErrorConversion::Method(module, function) => {
                self.check_total_conversion(tried.expr, Some((&module, &function)));
                let method = (module, function.clone());
                self.chosen_methods.insert(node, method);
                (ir::ExprKind::Var(function), vec![error])
            }
            ErrorConversion::Bound(method) => {
                self.check_total_conversion(tried.expr, None);
                self.chosen_bounds.insert(node, method);
                let method = ir::ExprKind::FieldAccess {
                    base: Box::new(error),
                    field: METHOD.to_string(),
                };
                (method, Vec::new())
            }
        };
        let converted = ir::Expr {
            node,
            ..self.synthetic_call(callee, args, span)
        };
        self.write_exit(
            tried,
            Some(converted),
            locals,
            allowed_effects,
            ctx,
            contract_mode,
        );
    }

    /// Writes the exit of a `?` that returns its error, or `None`, as it is.
    pub(super) fn write_plain_exit(
        &mut self,
        tried: &TryExpr,
        locals: &BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) {
        let is_result = base_type_name(&self.normalize_type(tried.operand_ty)) == "Result";
        let error = ir::ExprKind::Var(ERROR.to_string());
        let error = is_result.then(|| self.synthetic_expr(error, tried.expr.span));
        self.write_exit(tried, error, locals, allowed_effects, ctx, contract_mode);
    }

    /// Checks the code that `tried` stands for, in which the function returns the
    /// `error`, or `None` for an `Option`. The expression turns into this code.
    fn write_exit(
        &mut self,
        tried: &TryExpr,
        error: Option<ir::Expr>,
        locals: &BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) {
        let mut code = self.explicit_exit(tried.expr, error);
        // The operand is checked already, so a name stands for it.
        let mut operand_ty = self.normalize_type(tried.operand_ty);
        let is_open = contains_unresolved_type(&operand_ty);
        if is_open {
            // `Err(low)?` says nothing about the value, and there is none then.
            operand_ty = operand_ty.replace("<?>", "()");
        }
        if is_open || self.expr_type_hints.contains_key(&tried.operand.node) {
            let hint = operand_ty.clone();
            self.expr_type_hints.insert(tried.operand.node, hint);
        }
        let mut names = locals.clone();
        names.insert(OPERAND.to_string(), operand_ty);
        let outer = ctx.fn_ret.replace(tried.function_ret.to_string());
        self.check_expr(&code, &mut names, allowed_effects, ctx, contract_mode);
        ctx.fn_ret = outer;

        if let ir::ExprKind::Match { expr, .. } = &mut code.kind {
            **expr = tried.operand.clone();
        }
        self.expr_rewrites.insert(tried.expr.node, code);
    }

    /// Whether the trait is the one of `std.traits`. A program can have an
    /// `IntoError` of its own, which `?` does not use.
    fn is_error_trait(&self, name: &str) -> bool {
        let name = Self::unqualified_name(name);
        let info = self.resolution.traits.get(name);
        name == TRAIT && info.is_some_and(|info| info.module == MODULE)
    }

    /// What makes a `to` from an error of the type `from`. A type with a part that
    /// is not known yet has no conversion.
    fn error_conversion(&self, from: &str, to: &str) -> Option<ErrorConversion> {
        let args = [from, to].map(|ty| self.normalize_type(ty));
        if !self.is_error_trait(TRAIT) || args.iter().any(|ty| contains_unresolved_type(ty)) {
            return None;
        }
        let Some(item) = self.impl_for(TRAIT, &args) else {
            let method = self.promised_method(TRAIT, &args, METHOD)?;
            return Some(ErrorConversion::Bound(method));
        };
        let ir::Item::Impl(def) = &self.program.items[item] else {
            return None;
        };
        let mut methods = def.methods.iter();
        let method = methods.find(|method| method_name_key(&method.name) == METHOD)?;
        let module = self.module_name_for_item(item);
        Some(ErrorConversion::Method(module, method.name.clone()))
    }

    /// `match operand { Ok(v) => v, Err(e) => return Err(error) }` in the place of
    /// `expr`, or `match operand { Some(v) => v, None => return None }`.
    fn explicit_exit(&mut self, expr: &ir::Expr, error: Option<ir::Expr>) -> ir::Expr {
        let span = expr.span;
        let operand = self.synthetic_expr(ir::ExprKind::Var(OPERAND.to_string()), span);
        let value = self.synthetic_expr(ir::ExprKind::Var(VALUE.to_string()), span);
        let variants = match error {
            Some(_) => [("Ok", Some(VALUE)), ("Err", Some(ERROR))],
            None => [("Some", Some(VALUE)), ("None", None)],
        };
        let returned = match error {
            Some(error) => {
                let err = ir::ExprKind::Var("Result::Err".to_string());
                self.synthetic_call(err, vec![error], span)
            }
            None => self.synthetic_expr(ir::ExprKind::Var("Option::None".to_string()), span),
        };
        let exit = ir::ExprKind::Return {
            expr: Some(Box::new(returned)),
        };
        let bodies = [value, self.synthetic_expr(exit, span)];
        let arms = (variants.into_iter().zip(bodies))
            .map(|((variant, name), body)| {
                let binding = name.map(|name| ir::PatternKind::Var(name.to_string()));
                let args = binding.map(|kind| self.synthetic_pattern(kind, span));
                let kind = ir::PatternKind::Variant {
                    name: variant.to_string(),
                    args: args.into_iter().collect(),
                };
                ir::MatchArm {
                    pattern: self.synthetic_pattern(kind, span),
                    guard: None,
                    body,
                    span,
                }
            })
            .collect();
        ir::Expr {
            node: expr.node,
            kind: ir::ExprKind::Match {
                expr: Box::new(operand),
                arms,
            },
            span,
        }
    }

    fn synthetic_pattern(&mut self, kind: ir::PatternKind, span: crate::span::Span) -> ir::Pattern {
        ir::Pattern {
            node: self.synthetic_node(),
            kind,
            span,
        }
    }

    fn synthetic_call(
        &mut self,
        callee: ir::ExprKind,
        args: Vec<ir::Expr>,
        span: crate::span::Span,
    ) -> ir::Expr {
        let call = ir::ExprKind::Call {
            callee: Box::new(self.synthetic_expr(callee, span)),
            args,
            arg_names: Vec::new(),
            type_args: Vec::new(),
            symbol: None,
            is_path: false,
        };
        self.synthetic_expr(call, span)
    }

    /// In a total function, the method of the `impl` has to be total. A bound does
    /// not say which method runs.
    fn check_total_conversion(&mut self, expr: &ir::Expr, method: Option<(&str, &str)>) {
        if !self.total_active() {
            return;
        }
        let key = method.map(|(module, function)| (module.to_string(), function.to_string()));
        let sig = key.and_then(|key| self.module_functions.get(&key).cloned());
        let is_new =
            (self.total.as_mut()).is_some_and(|total| total.classified_calls.insert(expr.node));
        match sig {
            _ if !is_new => {}
            Some(sig) => self.check_total_target(&sig, METHOD, expr.span, None),
            None => self.report_total_noncallee(expr.span, METHOD),
        }
    }

    /// `E1262`: the function returns another error type, and nothing converts.
    fn report_error_mismatch(&mut self, span: crate::span::Span, from: &str, to: &str) {
        let message =
            format!("`?` error type mismatch: expression has '{from}', function expects '{to}'");
        let error = Diagnostic::error("E1262", message, self.file, span);
        let error = match (parse_integer_kind(to), parse_integer_kind(from)) {
            (Some(to_kind), Some(from_kind)) => error.with_help(format!(
                "`?` returns the error value unchanged and does not {} it; convert it first: `.map_err(|e: {from}| -> {to} {{ e as {to} }})?`",
                if integer_conversion_is_lossless(to_kind, from_kind) {
                    "widen"
                } else {
                    "convert"
                }
            )),
            _ => error.with_help(self.conversion_help(from, to)),
        };
        self.diagnostics.push(error);
    }

    fn conversion_help(&self, from: &str, to: &str) -> String {
        let here = "convert the error with `map_err` before `?`";
        let args = [from, to].map(|ty| self.normalize_type(ty));
        if args.iter().any(|ty| contains_unresolved_type(ty)) {
            return format!("align the error types of both `Result`s, or {here}");
        }
        if self.type_params_in_scope.contains(&args[0]) {
            return format!(
                "a bound can promise the conversion: `trait Converts[E]: {TRAIT}[E, {to}];` and `{from}: Converts`; or {here}"
            );
        }
        if self.type_params_in_scope.contains(&args[1]) {
            return format!(
                "no `impl` converts to every type '{to}'; take a function `Fn({from}) -> {to}` as a parameter, and {here}"
            );
        }
        if !args.iter().any(|ty| self.is_type_of_program(ty)) {
            return format!("nothing converts '{from}' to '{to}' by itself; {here}");
        }
        let reverse = [args[1].clone(), args[0].clone()];
        let has_reverse = self.is_error_trait(TRAIT) && self.impl_for(TRAIT, &reverse).is_some();
        let known = match has_reverse {
            true => format!("`impl {TRAIT}[{to}, {from}]` converts the other way; "),
            false => String::new(),
        };
        let is_used = |param: &&String| {
            let param = BTreeSet::from([(*param).clone()]);
            args.iter().any(|ty| self.type_mentions_generic(ty, &param))
        };
        let params: Vec<_> = self.type_params_in_scope.iter().filter(is_used).collect();
        let params = match params.is_empty() {
            true => String::new(),
            false => format!(
                "[{}]",
                params.into_iter().cloned().collect::<Vec<_>>().join(", ")
            ),
        };
        format!(
            "{known}add `impl{params} {TRAIT}[{from}, {to}] {{ fn {METHOD}(self: {from}) -> {to} {{ .. }} }}` (the trait is in `{MODULE}`), or {here}"
        )
    }

    /// Whether `ty` is a struct or enum that the program or one of its packages
    /// declares. What is inside of a type of the language does not count.
    fn is_type_of_program(&self, ty: &str) -> bool {
        if self.type_params_in_scope.contains(ty) {
            return false;
        }
        let module = (self.core_struct(ty).map(|info| &info.module))
            .or_else(|| self.core_enum(ty).map(|info| &info.module));
        module.is_some_and(|module| !is_std_module_name(module))
    }

    /// `E1365`: an `impl IntoError` between two types that are not of the program.
    /// It would change `?` in modules that know nothing about it.
    pub(super) fn check_error_impl_types(&mut self, def: &ir::ImplDef) {
        if !self.is_error_trait(&def.trait_name) {
            return;
        }
        let types = def.trait_args.iter().filter_map(|ty| self.types.get(ty));
        let types: Vec<_> = types.cloned().collect();
        let [from, to] = &types[..] else {
            return;
        };
        let params = generic_names(&def.generics);
        let is_own = |ty: &String| {
            let ty = self.normalize_type(ty);
            !params.contains(&ty) && self.is_type_of_program(&ty)
        };
        if is_own(from) || is_own(to) {
            return;
        }
        let message = format!(
            "`{TRAIT}` cannot be implemented from '{from}' to '{to}': neither is a struct or enum of the program"
        );
        let error = Diagnostic::error("E1365", message, self.file, def.span).with_help(
            "`?` would convert these errors in every module; convert them with `map_err` before `?`, or return an error type of the program",
        );
        self.diagnostics.push(error);
    }
}
