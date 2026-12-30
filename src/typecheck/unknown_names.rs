//! Reports of names that the checker does not know, and what the program can mean by them.
//!
//! `std` comes first: the function with this name, then the one that the name means in
//! another language (`crate::std_names`). After that come the names with similar letters.
//! A fix is `Certain` only when the call with the other name has no error of its own. A
//! similar spelling is always a `Guess`.

use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::ast::struct_variant_payload_name;
use crate::lexer::{Token, TokenKind};
use crate::span::Span;
use crate::std_names::{self, Answer, StdFunction};
use crate::std_policy;

/// The call of a function that is not known.
pub(super) struct UnknownCall<'c> {
    /// With the receiver of a method.
    pub(super) args: &'c [ir::Expr],
    pub(super) arg_names: &'c [Option<String>],
    pub(super) locals: &'c BTreeMap<String, String>,
    pub(super) allowed_effects: &'c BTreeSet<String>,
    pub(super) contract_mode: bool,
    /// The whole call.
    pub(super) span: Span,
}

impl UnknownCall<'_> {
    fn has_names(&self) -> bool {
        self.arg_names.iter().any(Option::is_some)
    }
}

/// The modules with the methods of a type.
pub(super) fn std_module_of_methods(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "Vec" => "std.vec",
        "Map" => "std.map",
        "Set" => "std.set",
        "String" => "std.string",
        "Bytes" => "std.bytes",
        "Deque" => "std.deque",
        _ => return None,
    })
}

/// `len` for `vec_len` of `std.vec`: the name as a method.
fn method_name(function: &StdFunction) -> &str {
    let alias = std_names::alias_of(function.module);
    let short = function.name.strip_prefix(alias);
    let short = short.and_then(|it| it.strip_prefix('_'));
    short.unwrap_or(&function.name)
}

fn shows(function: &StdFunction) -> String {
    format!("`{}` has `{}`", function.module, function.signature)
}

/// Where a function by its bare name is used.
#[derive(Clone, Copy)]
pub(super) enum FunctionUse<'a> {
    /// The arguments, and the place of the whole call.
    Call(&'a [ir::Expr], Span),
    /// The type that the place expects.
    Value {
        locals: &'a BTreeMap<String, String>,
        expected: Option<&'a str>,
    },
}

impl Checker<'_> {
    /// Notes the result type of the function that the call of an unknown one means, before
    /// `check_args_of_unknown` checks the arguments of this call. The correction must be a
    /// sure one: then the call has this type in the corrected program.
    pub(super) fn note_meant_result(&mut self, ty: &str) {
        let ty = self.normalize_type(ty);
        let is_simple = parse_integer_kind(&ty).is_some()
            || parse_float_kind(&ty).is_some()
            || matches!(ty.as_str(), "Bool" | "Char" | "String");
        // Another type can need an import of its own.
        self.meant_result = is_simple.then_some(ty);
    }

    fn note_meant_function(&mut self, (answer, takes): (Answer, bool)) {
        if answer.is_same && takes {
            self.note_meant_result(&answer.function.result);
        }
    }

    /// The same for a function of a module that is not imported.
    pub(super) fn note_function_without_import(&mut self, module: &str, name: &str) {
        let key = (module.to_string(), name.to_string());
        if let Some(sig) = self.module_functions.get(&key) {
            let ret = sig.ret.clone();
            self.note_meant_result(&ret);
        }
    }

    pub(super) fn report_function_out_of_reach(
        &mut self,
        name: &str,
        span: Span,
        used: FunctionUse<'_>,
    ) {
        // A constant cannot use a function at all, which `E1287` says.
        if !self.in_compile_time_expr {
            let error = self.function_out_of_reach(name, span, used);
            self.diagnostics.push(error);
        }
    }

    /// `E2102` for a function that the module being checked cannot use by its name
    /// alone: another module declares it, and this module does not import that one, or
    /// the function is not visible here.
    fn function_out_of_reach(
        &mut self,
        name: &str,
        span: Span,
        used: FunctionUse<'_>,
    ) -> Diagnostic {
        let modules = self.resolution.function_modules.get(name);
        let modules: Vec<String> = modules.into_iter().flatten().cloned().collect();
        let (mut usable, hidden): (Vec<_>, Vec<_>) = modules
            .into_iter()
            .partition(|module| self.can_use_function_of(module, name));
        // An import does not help when the module has it already.
        let imported = (hidden.iter()).find(|it| self.module_is_imported_in_current_scope(it));
        let hidden = imported.or(hidden.first().filter(|_| usable.is_empty()));
        if let Some(module) = hidden {
            let function = (module.clone(), name.to_string());
            let visibility = self.resolution.module_function_infos[&function].visibility;
            return self.inaccessible_function_diagnostic(module, name, visibility, span);
        }
        let mut error = Diagnostic::error(
            "E2102",
            format!("symbol '{name}' is not available without an explicit import"),
            self.file,
            span,
        );
        let mut is_certain = true;
        match used {
            // The import makes `range(0, n)` right, and no other call.
            FunctionUse::Call(args, _) if args.len() == 2 => {}
            FunctionUse::Call(args, place) => {
                error = match self.with_loop_range(error, name, args, place) {
                    Ok(error) => return error,
                    Err(error) => error,
                }
            }
            FunctionUse::Value { locals, expected } => {
                // A value is more often a variable than a function.
                let variables = locals.keys().map(String::as_str).collect::<BTreeSet<_>>();
                let close = crate::suggest::closest_name(name, variables);
                let takes_function = expected.is_some_and(|ty| parse_fn_type(ty).is_some());
                is_certain = takes_function && close.is_none();
                if let Some(close) = close {
                    let place = self.identifier_range_in(span, name, false);
                    error = Self::with_did_you_mean(error, name, &close, place);
                }
            }
        }
        usable.sort_by_key(|module| is_std_module_name(module));
        // Only one module defines it: importing that module is the fix. With
        // several, the choice is the author's.
        if let [module] = usable.as_slice() {
            if matches!(used, FunctionUse::Call(..)) {
                self.note_function_without_import(module, name);
            }
            return self.with_import_fix(error, module, Confidence::certain_if(is_certain));
        }
        let imports = usable.iter().take(3).map(|it| format!("`import {it};`"));
        let imports = imports.collect::<Vec<_>>().join(" or ");
        error.with_help(format!("add {imports}"))
    }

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
        let result = self.meant_result.take();
        let errors_aside = self.errors_aside;
        // A value in the arguments can have failed because of one of these.
        self.errors_aside = self.error_count();
        let others = std::mem::take(&mut self.diagnostics);
        let open_calls = self.open_calls.clone();
        for arg in args {
            self.check_expr(arg, locals, allowed_effects, ctx, contract_mode);
        }
        let mut of_args = std::mem::replace(&mut self.diagnostics, others);
        self.errors_aside = errors_aside;
        // The parameters of the function can say the types that an argument leaves open.
        self.open_calls = open_calls;
        of_args.retain(|error| !error.message.starts_with("cannot infer"));
        self.diagnostics.append(&mut of_args);
        result.unwrap_or_else(|| "<?>".to_string())
    }

    /// The errors of a check whose other results are not kept.
    pub(super) fn errors_of<T>(
        &mut self,
        check: impl FnOnce(&mut Self) -> T,
    ) -> (T, Vec<Diagnostic>) {
        let errors_before_trial = self.errors_before_trial;
        self.errors_before_trial += self.error_count();
        let known = std::mem::take(&mut self.diagnostics);
        // Only the errors of the check itself count.
        let errors_aside = std::mem::take(&mut self.errors_aside);
        let is_trial = std::mem::replace(&mut self.is_trial, true);
        let holes = self.typed_holes.len();
        let wrong = self.wrong_arguments.len();
        let open_calls = self.open_calls.clone();
        let value = check(self);
        self.open_calls = open_calls;
        self.typed_holes.truncate(holes);
        self.wrong_arguments.truncate(wrong);
        self.is_trial = is_trial;
        self.errors_aside = errors_aside;
        self.errors_before_trial = errors_before_trial;
        let mut errors = std::mem::replace(&mut self.diagnostics, known);
        errors.retain(Diagnostic::is_error);
        (value, errors)
    }

    /// Whether `expr` has no errors in the place of the call.
    fn is_right(&mut self, expr: &ir::Expr, call: &UnknownCall<'_>) -> bool {
        // A trial in a trial would check nested calls again for each level.
        if self.is_trial {
            return false;
        }
        self.trial(expr, call).1.is_empty()
    }

    /// The type of `expr` in the place of the call, and its errors.
    fn trial(&mut self, expr: &ir::Expr, call: &UnknownCall<'_>) -> (String, Vec<Diagnostic>) {
        let mut locals = call.locals.clone();
        self.errors_of(|checker| {
            checker.check_expr(
                expr,
                &mut locals,
                call.allowed_effects,
                &mut ExprContext::default(),
                call.contract_mode,
            )
        })
    }

    /// The type of an argument that has no errors.
    fn known_type(&mut self, arg: Option<&ir::Expr>, call: &UnknownCall<'_>) -> Option<String> {
        let arg = match &arg?.kind {
            ir::ExprKind::Unary {
                op: crate::ast::UnaryOp::Neg,
                expr,
            } => expr,
            _ => arg?,
        };
        let is_known = |ty: &String| !contains_unresolved_type(ty);
        let shallow = Self::shallow_expr_type(arg, call.locals);
        let shallow = shallow.map(|ty| self.normalize_type(&ty));
        let ty = match shallow.filter(is_known) {
            Some(ty) => ty,
            // A trial in a trial would check nested calls again for each level.
            None if self.is_trial => return None,
            None => {
                let (ty, errors) = self.trial(arg, call);
                Some(ty).filter(|ty| errors.is_empty() && is_known(ty))?
            }
        };
        // A function can have the result type `int`, which has an error of its own.
        let base = base_type_name(&ty);
        let (_, errors) = self.errors_of(|checker| checker.check_type_name_known(base, arg.span));
        errors.is_empty().then_some(ty)
    }

    /// Whether the function takes the arguments of the call.
    fn accepts(&mut self, function: &StdFunction, call: &UnknownCall<'_>) -> bool {
        if call.has_names() || function.params.len() != call.args.len() {
            return false;
        }
        let is_float = |ty: &str| matches!(ty, "Float" | "Float64");
        let fits = function.params.iter().zip(call.args).all(|(param, arg)| {
            let (param, _) = param.split_once('[').unwrap_or((param, ""));
            let Some(ty) = self.known_type(Some(arg), call) else {
                return true;
            };
            let ty = base_type_name(&ty);
            function.generics.iter().any(|it| it == param)
                || param == ty
                || is_float(param) && is_float(ty)
        });
        let alias = std_names::alias_of(function.module);
        let module = self.resolve_qualifier_module(&[alias.to_string()]);
        if !fits || module.as_deref() != Some(function.module) {
            return fits;
        }
        let args = call.args.to_vec();
        let expr = self.synthetic_module_call(function.module, &function.name, args, call.span);
        self.is_right(&expr, call)
    }

    /// The answers that take the arguments, the ones that do the same first. When there
    /// are none, all of them, and `false`.
    fn choose(&mut self, answers: Vec<Answer>, call: &UnknownCall<'_>) -> (Vec<Answer>, bool) {
        let takes = |it: &Answer| self.accepts(it.function, call);
        let fitting: Vec<Answer> = answers.iter().copied().filter(takes).collect();
        let same: Vec<Answer> = fitting.iter().copied().filter(|it| it.is_same).collect();
        match (same.is_empty(), fitting.is_empty()) {
            (false, _) => (same, true),
            (true, false) => (fitting, true),
            (true, true) => (answers, false),
        }
    }

    /// Adds what `std` has for a name: the import, the other name, or both.
    fn with_answer(
        &self,
        error: Diagnostic,
        written: &str,
        place: Option<Span>,
        new: &str,
        (answer, takes): (Answer, bool),
    ) -> Diagnostic {
        let function = answer.function;
        let confidence = match answer.is_same && takes {
            true => Confidence::Certain,
            false => Confidence::Guess,
        };
        let error = match new == written {
            true => error,
            false => {
                let place = place.map(|it| (it.start, it.end));
                Self::with_new_name(error, written, new, place, confidence)
            }
        };
        self.with_import_fix(error, function.module, confidence)
            .with_help(shows(function))
    }

    /// Adds the names of up to three functions with their modules.
    fn with_list(&self, error: Diagnostic, answers: &[Answer]) -> Diagnostic {
        answers.iter().take(3).fold(error, |error, answer| {
            let function = answer.function;
            let mut help = shows(function);
            if !self.module_is_imported_in_current_scope(function.module) {
                help.push_str(&format!("; add `import {};`", function.module));
            }
            error.with_help(help)
        })
    }

    /// The error with the answer of `std` for the call of `path`, or the error as it was.
    fn with_std_function(
        &mut self,
        error: Diagnostic,
        path: &str,
        place: Option<Span>,
        call: &UnknownCall<'_>,
    ) -> Result<Diagnostic, (Diagnostic, Vec<Answer>)> {
        let arg = self.known_type(call.args.first(), call);
        let arg = arg.as_deref();
        let (answers, is_qualified) = match path.rsplit_once("::") {
            // `HashMap::new()`
            Some((of, name)) => {
                let modules = std_names::modules_named(of);
                let modules = modules.iter().map(|it| Some(*it));
                let found = modules.map(|it| std_names::answers(it, name, arg));
                let found = found.reduce(|all, one| if all.is_empty() { one } else { all });
                (found.unwrap_or_default(), true)
            }
            None => (std_names::answers(None, path, arg), false),
        };
        let (chosen, takes) = self.choose(answers, call);
        let [answer] = chosen[..] else {
            return match takes {
                true => Ok(self.with_list(error, &chosen)),
                false => Err((error, chosen)),
            };
        };
        if !takes && answer.is_same {
            return Err((error, chosen));
        }
        let function = answer.function;
        // A name that several modules have needs its module.
        let is_unique = std_names::answers(None, &function.name, None).len() == 1;
        let new = match is_qualified || !is_unique && function.name != path {
            true => format!("{}.{}", std_names::alias_of(function.module), function.name),
            false => function.name.clone(),
        };
        self.note_meant_function((answer, takes));
        Ok(self.with_answer(error, path, place, &new, (answer, takes)))
    }

    /// Reports E1218 for an unknown call target.
    pub(super) fn report_unknown_callable(
        &mut self,
        rendered_path: &str,
        callee: &ir::Expr,
        call: &UnknownCall<'_>,
    ) {
        if let Some(local_ty) = call.locals.get(rendered_path) {
            // `x(2)` where `x` is a local that is not a function value.
            self.diagnostics.push(
                Diagnostic::error(
                    "E1218",
                    format!(
                        "cannot call '{}': it is a local binding of type '{}', not a function",
                        rendered_path, local_ty
                    ),
                    self.file,
                    callee.span,
                )
                .with_help("only functions and values of type `Fn(..) -> ..` can be called"),
            );
            self.explain_reference(&[local_ty]);
            return;
        }
        if self.report_crate_hidden_variant(rendered_path, true, callee.span)
            || self.is_misplaced_old(rendered_path, callee.span)
        {
            return;
        }
        let error = Diagnostic::error(
            "E1218",
            format!("unknown callable '{}'", rendered_path),
            self.file,
            callee.span,
        );
        if let Some(reason) = self.missing_core_member(rendered_path) {
            self.diagnostics.push(error.with_help(reason));
            return;
        }
        let Err(error) = self.report_removed_item(error, rendered_path) else {
            return;
        };
        let error = match self.with_loop_range(error, rendered_path, call.args, call.span) {
            Ok(error) => {
                self.diagnostics.push(error);
                return;
            }
            Err(error) => error,
        };
        let error = match self.with_literal(error, rendered_path, call) {
            Ok(error) => {
                self.diagnostics.push(error);
                return;
            }
            Err(error) => error,
        };
        let written = self
            .span_text(callee.span)
            .is_some_and(|text| text.replace("::", ".") == rendered_path.replace("::", "."));
        let place = written.then_some(callee.span);
        let (error, others) = match self.with_std_function(error, rendered_path, place, call) {
            Ok(error) => {
                self.diagnostics.push(error);
                return;
            }
            Err(it) => it,
        };
        let functions = call.locals.iter();
        let functions = functions.filter(|(_, ty)| parse_fn_type(ty).is_some());
        let functions = functions.map(|(name, _)| name.as_str());
        let candidates = self.visible_function_names().chain(functions);
        let candidates = candidates.collect::<BTreeSet<_>>();
        let is_path = rendered_path.contains('.');
        let close = crate::suggest::closest_name(rendered_path, candidates);
        let error = match close.filter(|_| !is_path) {
            Some(close) => {
                let place = place.map(|it| (it.start, it.end));
                Self::with_did_you_mean(error, rendered_path, &close, place)
            }
            None => self.with_list(error, &others),
        };
        self.diagnostics.push(error);
    }

    fn visible_function_names(&self) -> impl Iterator<Item = &str> {
        let own = (self.resolution.module_functions).get(&self.current_module_name());
        let imports = self.imports_for_current_module().iter();
        let imported = imports.filter_map(|it| self.resolution.module_exported_functions.get(it));
        let names = own.into_iter().chain(imported).flatten();
        names
            .map(String::as_str)
            .filter(|name| !name.starts_with("aic_") && !name.contains("::"))
    }

    /// The help for `P(a: 1)` and `P(1, 2)` with a struct `P { .. }`, or an alias of one,
    /// and for `not (a)`.
    fn with_literal(
        &mut self,
        error: Diagnostic,
        path: &str,
        call: &UnknownCall<'_>,
    ) -> Result<Diagnostic, Diagnostic> {
        if path == "not" {
            if let ([arg], false) = (call.args, call.has_names()) {
                return Ok(self.with_not(error, arg, call.span));
            }
        }
        let strukt = self.struct_meant_by(path, call.span);
        let alias = self.aliased_type(&strukt);
        let strukt = alias.map_or(strukt, |it| it.base().to_string());
        let is_literal = self
            .visible_struct_info(&strukt)
            .is_some_and(|it| it.shape == crate::ast::StructShape::Named);
        if !is_literal {
            return Err(error);
        }
        let error = error.with_help(format!(
            "a struct with named fields has no constructor: write `{path} {{ field: value }}`"
        ));
        Ok(match self.literal_fix(path, &strukt, call) {
            Some(fix) => error.with_fix(fix),
            None => error,
        })
    }

    /// `P { a: 1, b: 2 }` for `P(a: 1, b: 2)` and `P(1, 2)`.
    fn literal_fix(
        &mut self,
        path: &str,
        strukt: &str,
        call: &UnknownCall<'_>,
    ) -> Option<SuggestedFix> {
        let own_name = |it: &ir::StructDef| it.name == strukt || it.name == path;
        let fields = self.program.items.iter().find_map(|item| match item {
            ir::Item::Struct(def) if own_name(def) => Some(&def.fields),
            _ => None,
        })?;
        let names: Vec<String> = match call.has_names() {
            true => call.arg_names.iter().cloned().collect::<Option<_>>()?,
            false if fields.len() == call.args.len() => {
                fields.iter().map(|it| it.name.clone()).collect()
            }
            false => return None,
        };
        let texts = call.args.iter().map(|it| self.span_text(it.span));
        let texts = texts.collect::<Option<Vec<_>>>()?;
        let parts = names.iter().zip(&texts);
        let parts: Vec<String> = parts
            .map(|(name, text)| format!("{name}: {text}"))
            .collect();
        let replacement = format!("{path} {{ {} }}", parts.join(", "));
        let values = call.args.iter().cloned();
        let fields = names.into_iter().zip(values);
        let fields = fields.map(|(name, value)| {
            let span = value.span;
            (name, value, span)
        });
        let literal = ir::ExprKind::StructInit {
            name: strukt.to_string(),
            fields: fields.collect(),
        };
        let literal = self.synthetic_expr(literal, call.span);
        // Without the names, the order of the values is a guess.
        let is_certain = call.has_names() && self.is_right(&literal, call);
        Some(SuggestedFix {
            message: format!("write a literal of `{path}`"),
            replacement: Some(replacement),
            start: Some(call.span.start),
            end: Some(call.span.end),
            confidence: Confidence::certain_if(is_certain),
        })
    }

    /// Reports E1218 for `module.name(..)` with a module that has no such function.
    pub(super) fn report_unknown_function_of(
        &mut self,
        module: &str,
        name: &str,
        callee: &ir::Expr,
        rendered_path: &str,
        call: &UnknownCall<'_>,
    ) {
        let error = Diagnostic::error(
            "E1218",
            format!("unknown callable '{}'", rendered_path),
            self.file,
            callee.span,
        );
        let place = self.identifier_range_in(callee.span, name, true);
        let error = self.with_function_of(error, module, name, place, Some(call));
        self.diagnostics.push(error);
    }

    /// The help for a name that `module` does not have.
    pub(super) fn with_function_of(
        &mut self,
        error: Diagnostic,
        module: &str,
        name: &str,
        place: Option<(usize, usize)>,
        call: Option<&UnknownCall<'_>>,
    ) -> Diagnostic {
        let mut removed = std_policy::removed_items(name).filter(|(of, _)| *of == module);
        if let Some((_, help)) = removed.next() {
            return error.with_help(help);
        }
        let arg = call.and_then(|call| self.known_type(call.args.first(), call));
        let answers = std_names::answers(Some(module), name, arg.as_deref());
        let (chosen, takes) = match call {
            Some(call) => self.choose(answers, call),
            None => (answers, false),
        };
        if let Some(answer) = chosen.first() {
            let new = &answer.function.name;
            let place = place.map(|(start, end)| Span::new(start, end));
            self.note_meant_function((*answer, takes));
            return self.with_answer(error, name, place, new, (*answer, takes));
        }
        let names = self.resolution.module_functions.get(module);
        let names = names.into_iter().flatten().map(String::as_str);
        let names = names.filter(|name| !name.starts_with("aic_") && !name.contains("::"));
        let is_usable = |name: &&str| {
            std_policy::find_deprecated_api(module, name).is_none()
                && self
                    .resolution
                    .module_function_infos
                    .get(&(module.to_string(), name.to_string()))
                    .is_none_or(|it| self.function_is_accessible_from_current(module, it))
        };
        let names: Vec<&str> = names.filter(is_usable).collect();
        let elsewhere = std_names::answers(None, name, arg.as_deref());
        let near = std_names::nearest(name, names.iter().copied());
        let error = match crate::suggest::closest_name(name, names.iter().copied()) {
            Some(close) => Self::with_did_you_mean(error, name, &close, place),
            None if near.is_empty() && !elsewhere.is_empty() => {
                return self.with_list(error, &elsewhere);
            }
            None => error,
        };
        near.iter().fold(error, |error, name| {
            error.with_help(format!("`{module}` has `{}`", self.signature(module, name)))
        })
    }

    /// `name(a: Int) -> Int`
    fn signature(&self, module: &str, name: &str) -> String {
        if let Some(signature) = std_names::signature(module, name) {
            return signature.to_string();
        }
        let key = (module.to_string(), name.to_string());
        let Some(sig) = self.module_functions.get(&key) else {
            return name.to_string();
        };
        let params = sig.param_names.iter().zip(&sig.params);
        let params: Vec<String> = params.map(|(name, ty)| format!("{name}: {ty}")).collect();
        let generics = match sig.generic_params.is_empty() {
            true => String::new(),
            false => format!("[{}]", sig.generic_params.join(", ")),
        };
        format!("{name}{generics}({}) -> {}", params.join(", "), sig.ret)
    }

    /// Reports `math.sqrt(..)` without `import std.math;`, `Math.sqrt(..)`, and `E.A` for
    /// `E::A`. `call`: `base.member` is called. `false`: `base` is something else.
    pub(super) fn report_name_before_dot(
        &mut self,
        base: &ir::Expr,
        member: &str,
        locals: &BTreeMap<String, String>,
        call: Option<&UnknownCall<'_>>,
    ) -> bool {
        let ir::ExprKind::Var(name) = &base.kind else {
            return false;
        };
        if locals.contains_key(name)
            || self.const_types.contains_key(name)
            || self.resolve_qualifier_module(&[name.clone()]).is_some()
            || self.alias_is_ambiguous(name)
        {
            return false;
        }
        let path = format!("{name}.{member}");
        let end = self.end_of_member(base.span.end, member);
        let place = end.map(|end| Span::new(base.span.start, end));
        if let Some(info) = self.find_enum(name) {
            let is_variant = info.variants.contains_key(member);
            let error = Diagnostic::error(
                "E1208",
                format!("unknown symbol '{name}'"),
                self.file,
                base.span,
            );
            let error = error.with_help(format!(
                "'{name}' is an enum: a variant is `{name}::{member}`"
            ));
            let edit = place.map(|it| (it.start, it.end)).filter(|_| is_variant);
            let error = match edit {
                Some((start, end)) => error.with_fix(SuggestedFix {
                    message: format!("replace '{path}' with '{name}::{member}'"),
                    replacement: Some(format!("{name}::{member}")),
                    start: Some(start),
                    end: Some(end),
                    confidence: Confidence::Certain,
                }),
                None => error,
            };
            self.diagnostics.push(error);
            return true;
        }
        let arg = call.and_then(|call| self.known_type(call.args.first(), call));
        let modules = std_names::modules_named(name);
        let mut found = Vec::new();
        for module in &modules {
            found = std_names::answers(Some(module), member, arg.as_deref());
            if !found.is_empty() {
                break;
            }
        }
        let own_name = |module: &&str| std_names::alias_of(module) == name;
        let module = modules.iter().copied().find(own_name);
        let error = match module {
            Some(module) => {
                let message = format!("module '{module}' is not imported");
                Diagnostic::error("E2102", message, self.file, base.span)
            }
            None if found.is_empty() => return false,
            None => {
                let message = format!("unknown symbol '{name}'");
                Diagnostic::error("E1208", message, self.file, base.span)
            }
        };
        let (chosen, takes) = match call {
            Some(call) => self.choose(found, call),
            None => (found, false),
        };
        let error = match (chosen.first(), module) {
            (Some(answer), _) => {
                let function = answer.function;
                let new = format!("{}.{}", std_names::alias_of(function.module), function.name);
                self.note_meant_function((*answer, takes));
                self.with_answer(error, &path, place, &new, (*answer, takes))
            }
            // The import shows the functions that the module has.
            (None, Some(module)) => self.with_import_fix(error, module, Confidence::Certain),
            (None, None) => return false,
        };
        self.diagnostics.push(error);
        true
    }

    /// The end of `member` in `base.member`, when `base` ends at `end`.
    fn end_of_member(&self, end: usize, member: &str) -> Option<usize> {
        let rest = self.source.as_deref()?.get(end..)?;
        let after_dot = rest.trim_start().strip_prefix('.')?.trim_start();
        after_dot.strip_prefix(member)?;
        Some(end + rest.len() - after_dot.len() + member.len())
    }

    /// For a name that is a variant which needs a value and has none, such as `InvalidInput`
    /// after a new version of a package gave it one: how to write the variant.
    fn help_for_variant_with_value(&self, name: &str) -> Option<String> {
        let path = split_variant_path(name);
        let (owner, variant) = path.map_or((None, name), |(owner, variant)| (Some(owner), variant));
        let alias = owner.and_then(|owner| self.aliased_type(owner));
        let owner = alias.as_ref().map(|it| it.base()).or(owner);
        let is_meant = |of: &VariantMatch| {
            let name = Self::unqualified_name(&of.enum_name);
            owner.is_none_or(|owner| Self::unqualified_name(owner) == name)
        };
        let mut found = self.find_variants(variant);
        found.retain(is_meant);
        let [of] = &found[..] else {
            return None;
        };
        self.help_for_value_of(name, of)
    }

    /// How to write the variant `of` as a value. The program has it as `name`, such as
    /// `Shape::Circle`.
    pub(super) fn help_for_value_of(&self, name: &str, of: &VariantMatch) -> Option<String> {
        let variant = split_variant_path(name).map_or(name, |(_, variant)| variant);
        let (declared, value) = self.shown_payload(of.payload.as_deref()?, false);
        Some(format!(
            "the variant is declared as `{variant}{declared}` in the enum '{}': write \
             `{name}{value}` with a value for each `..`",
            Self::unqualified_name(&of.enum_name)
        ))
    }

    /// The parts of a payload as the declaration of the variant has them, and as a pattern
    /// or a value with an empty place for each.
    fn shown_payload(&self, payload: &str, is_pattern: bool) -> (String, String) {
        let place = if is_pattern { "_" } else { ".." };
        let base = base_type_name(payload);
        let args = extract_generic_args(payload).unwrap_or_default();
        if base == TUPLE_INTERNAL_NAME {
            let places = vec![place; args.len()].join(", ");
            return (format!("({})", args.join(", ")), format!("({places})"));
        }
        let fields = self.find_struct(payload).filter(|info| {
            let mut enums = self.resolution.module_enum_infos.iter();
            enums.any(|((module, owner), of)| {
                let mut variants = of.variants.keys();
                *module == info.module
                    && variants.any(|it| struct_variant_payload_name(owner, it) == base)
            })
        });
        let Some(fields) = fields else {
            return (format!("({payload})"), format!("({place})"));
        };
        let names: Vec<_> = fields.fields.keys().map(String::as_str).collect();
        let value = match is_pattern {
            true => " { .. }".to_string(),
            false => format!(" {{ {}: .. }}", names.join(": .., ")),
        };
        (format!(" {{ {} }}", names.join(", ")), value)
    }

    /// The help and the fix for the pattern `Circle` without the value of the variant.
    pub(super) fn with_payload_pattern(
        &self,
        error: Diagnostic,
        variant: &str,
        payload: &str,
        pattern: &ir::Pattern,
    ) -> Diagnostic {
        let (declared, value) = self.shown_payload(payload, true);
        let use_it = match value.contains('_') {
            true => ", or a name in the place of `_` to use the value",
            false => "",
        };
        let error = error.with_help(format!(
            "the variant is declared as `{variant}{declared}`: write `{variant}{value}`{use_it}"
        ));
        let span = pattern.span;
        let source = self.source.as_deref();
        let written = source.and_then(|source| source.get(span.start..span.end));
        if !written.is_some_and(|text| text.ends_with(variant)) {
            return error;
        }
        error.with_fix(SuggestedFix {
            message: format!("write `{variant}{value}`"),
            replacement: Some(value),
            start: Some(span.end),
            end: Some(span.end),
            confidence: Confidence::Certain,
        })
    }

    /// Reports E1208 for an unknown variable.
    pub(super) fn report_unknown_symbol(
        &mut self,
        name: &str,
        span: Span,
        locals: &BTreeMap<String, String>,
    ) {
        if self.report_crate_hidden_variant(name, true, span) {
            return;
        }
        let error = Diagnostic::error(
            "E1208",
            format!("unknown symbol '{}'", name),
            self.file,
            span,
        );
        if let Some(help) = self.help_for_variant_with_value(name) {
            self.diagnostics.push(error.with_help(help));
            return;
        }
        let place = self.identifier_range_in(span, name, false);
        let mut values = std_names::VALUES.iter();
        if let Some((_, new, is_same)) = values.find(|(it, ..)| *it == name) {
            let exists = *new != "self" || locals.contains_key("self");
            if exists {
                let confidence = Confidence::certain_if(*is_same);
                let error = Self::with_new_name(error, name, new, place, confidence);
                self.diagnostics.push(error);
                return;
            }
        }
        let Err(error) = self.report_removed_item(error, name) else {
            return;
        };
        // A value is more often a variable than a function.
        let variables = locals.keys().chain(self.const_types.keys());
        let variables = variables.map(String::as_str).collect::<BTreeSet<_>>();
        if let Some(close) = crate::suggest::closest_name(name, variables) {
            let error = Self::with_did_you_mean(error, name, &close, place);
            self.diagnostics.push(error);
            return;
        }
        let functions = std_names::answers(None, name, None);
        let functions: Vec<Answer> = functions
            .into_iter()
            .filter(|it| it.function.name == name)
            .collect();
        if let [answer] = functions[..] {
            let error = self.with_answer(error, name, None, name, (answer, true));
            self.diagnostics.push(error);
            return;
        }
        let known = self.visible_function_names().collect::<BTreeSet<_>>();
        let error = match crate::suggest::closest_name(name, known) {
            Some(close) => Self::with_did_you_mean(error, name, &close, place),
            None => self.with_list(error, &functions),
        };
        self.diagnostics.push(error);
    }

    /// Reports E1228 for an unknown method. The first argument of `call` is the receiver.
    pub(super) fn report_unknown_method(
        &mut self,
        base: &ir::Expr,
        field: &str,
        receiver_ty: &str,
        call: &UnknownCall<'_>,
    ) {
        // The receiver's own error was already reported.
        if receiver_ty == "<?>" && self.error_count() > 0 {
            return;
        }
        let receiver_base = match projection::is_projection(receiver_ty) {
            true => receiver_ty.to_string(),
            false => base_type_name(receiver_ty).to_string(),
        };
        let mut error = Diagnostic::error(
            "E1228",
            format!(
                "unknown method '{}.{}' for receiver type '{}'",
                receiver_base, field, receiver_ty
            ),
            self.file,
            call.span,
        );
        let region = Span::new(base.span.end, call.span.end);
        let place = self.identifier_range_in(region, field, false);
        let mut methods = std_names::METHODS.iter();
        let help = methods.find(|(ty, names, _)| *ty == receiver_base && names.contains(&field));
        if let Some((.., help)) = help {
            self.diagnostics.push(error.with_help(*help));
            return;
        }
        let takes_receiver = |answer: &Answer| {
            let first = answer.function.params.first();
            let first = first.map(|it| base_type_name(it));
            let is_float = |ty: &str| matches!(ty, "Float" | "Float64");
            first.is_some_and(|it| it == receiver_base || is_float(it) && is_float(&receiver_base))
        };
        // A method of the type.
        let module = std_module_of_methods(&receiver_base);
        if let Some(module) = module {
            let mut found = std_names::answers(Some(module), field, Some(&receiver_base));
            found.retain(takes_receiver);
            let (chosen, takes) = self.choose(found, call);
            if let Some(answer) = chosen.first() {
                let new = method_name(answer.function);
                let place = place.map(|(start, end)| Span::new(start, end));
                self.note_meant_function((*answer, takes));
                let error = self.with_answer(error, field, place, new, (*answer, takes));
                self.diagnostics.push(error);
                return;
            }
        }
        // A function that takes the receiver.
        let mut found = std_names::answers(None, field, Some(&receiver_base));
        found.retain(|it| takes_receiver(it) && Some(it.function.module) != module);
        let (chosen, takes) = self.choose(found, call);
        if let [answer] = chosen[..] {
            let function = answer.function;
            error = error.with_help(format!(
                "'{}' has no method '{}'; call `{}(..)` instead",
                receiver_base, field, function.name
            ));
            let confidence = Confidence::certain_if(answer.is_same && takes);
            if let Some(replacement) = self.call_text(&function.name, call.args) {
                error = error.with_fix(SuggestedFix {
                    message: format!("replace the method call with `{replacement}`"),
                    replacement: Some(replacement),
                    start: Some(call.span.start),
                    end: Some(call.span.end),
                    confidence,
                });
            }
            let error = self.with_import_fix(error, function.module, confidence);
            self.diagnostics.push(error.with_help(shows(function)));
            return;
        }
        if let Some(core) = CoreTrait::from_method(field) {
            if let Some(error) = self.core_method_help(core, receiver_ty, &error) {
                self.diagnostics.push(error);
                return;
            }
        }
        let error = self.with_near_method(error, field, receiver_ty, &receiver_base, place);
        self.diagnostics.push(error);
    }

    fn with_near_method(
        &self,
        error: Diagnostic,
        field: &str,
        receiver_ty: &str,
        receiver_base: &str,
        place: Option<(usize, usize)>,
    ) -> Diagnostic {
        let prefix = format!("{receiver_base}::");
        let own = self.functions.keys();
        let own = own.filter_map(|key| key.strip_prefix(prefix.as_str()));
        let module = std_module_of_methods(receiver_base);
        let functions = module.and_then(std_names::functions_of).unwrap_or_default();
        let functions = functions.iter().filter(|it| {
            let first = it.params.first();
            first.is_some_and(|it| base_type_name(it) == receiver_base)
        });
        let of_std: Vec<&StdFunction> = functions.collect();
        let of_std_names = of_std.iter().map(|it| method_name(it));
        let names = own.chain(of_std_names).collect::<BTreeSet<_>>();
        let mut error = error;
        let close = crate::suggest::closest_name(field, names.iter().copied());
        if let Some(close) = &close {
            error = Self::with_did_you_mean(error, field, close, place);
        }
        let near = std_names::nearest(field, names.iter().copied());
        let near = near.iter().filter_map(|name| {
            let mut of_std = of_std.iter();
            of_std.find(|it| method_name(it) == *name)
        });
        let near: Vec<String> = near.map(|it| shows(it)).collect();
        if close.is_none() && near.is_empty() {
            let help = "define an inherent method or add a trait bound that declares this method";
            let bound = self.bound_with_member(receiver_ty, field);
            return error.with_help(bound.unwrap_or_else(|| help.to_string()));
        }
        near.into_iter().fold(error, Diagnostic::with_help)
    }

    /// `name(a, b)`
    fn call_text(&self, name: &str, args: &[ir::Expr]) -> Option<String> {
        let args = args.iter().map(|it| self.span_text(it.span));
        let args = args.collect::<Option<Vec<_>>>()?;
        Some(format!("{name}({})", args.join(", ")))
    }

    /// The help for `len(v)` with a `Vec`, which is `v.len()`, and for `v.append(1)`, which
    /// is `v.push(1)`. `index`: the argument with the wrong type `found`.
    pub(super) fn with_other_function(
        &mut self,
        error: Diagnostic,
        path: &str,
        index: usize,
        (expected, found): (&str, &str),
        call: &UnknownCall<'_>,
    ) -> Diagnostic {
        let name = path.rsplit('.').next().unwrap_or(path);
        let found = self.normalize_type(found);
        if path == "vec.append" && index == 1 {
            let expected = self.normalize_type(expected);
            let element = extract_generic_args(&expected).and_then(|it| it.into_iter().next());
            if element.as_deref() != Some(found.as_str()) {
                return error;
            }
            // In `v.append(1)` the name comes after the first argument.
            let end = match call.span.start < call.args[0].span.start {
                true => call.args[0].span.start,
                false => call.args[1].span.start,
            };
            let place = self.identifier_range_in(Span::new(call.span.start, end), name, true);
            let help = "`append` joins two vectors; `push` adds one element";
            return Self::with_new_name(error, name, "push", place, Confidence::Certain)
                .with_help(help);
        }
        let receiver = base_type_name(&found).to_string();
        let Some(module) = std_module_of_methods(&receiver).filter(|_| index == 0) else {
            return error;
        };
        let is_std = self.functions_of_std_have(name);
        let mut answers = std_names::answers(Some(module), name, None);
        answers.retain(|it| it.is_same);
        let (Some(answer), true) = (answers.first(), is_std) else {
            return error;
        };
        let function = answer.function;
        let method = method_name(function);
        let error = error.with_help(format!(
            "'{receiver}' has a method for this: `.{method}(..)`"
        ));
        let Some((base, rest)) = call.args.split_first() else {
            return error;
        };
        let texts = rest.iter().map(|it| self.span_text(it.span));
        let texts = texts.collect::<Option<Vec<_>>>();
        let base_text = self.span_text(base.span).filter(|_| is_one_part(base));
        let (Some(base_text), Some(texts)) = (base_text, texts) else {
            return error;
        };
        let replacement = format!("{base_text}.{method}({})", texts.join(", "));
        let confidence = Confidence::certain_if(self.accepts(function, call));
        let error = error.with_fix(SuggestedFix {
            message: format!("replace the call with `{replacement}`"),
            replacement: Some(replacement),
            start: Some(call.span.start),
            end: Some(call.span.end),
            confidence,
        });
        self.with_import_fix(error, function.module, confidence)
    }

    /// Whether `std` has a function with this name, and the program has none.
    fn functions_of_std_have(&self, name: &str) -> bool {
        let mut functions = self.module_functions.keys();
        let in_program = functions.any(|(module, it)| it == name && !is_std_module_name(module));
        !in_program && !std_names::answers(None, name, None).is_empty()
    }

    /// The help for `v.length`, which is `v.len()`.
    pub(super) fn with_method_for_field(
        &self,
        error: Diagnostic,
        ty: &str,
        field: &str,
        span: Span,
    ) -> Diagnostic {
        let receiver = base_type_name(ty);
        let Some(module) = std_module_of_methods(receiver) else {
            return error;
        };
        let answers = std_names::answers(Some(module), field, None);
        let takes_receiver = |it: &&Answer| {
            let params = &it.function.params;
            params
                .first()
                .is_some_and(|it| base_type_name(it) == receiver)
        };
        let Some(answer) = answers.iter().find(takes_receiver) else {
            return error;
        };
        let function = answer.function;
        let new = format!("{}()", method_name(function));
        let is_whole = function.params.len() == 1;
        let place = self
            .identifier_range_in(span, field, true)
            .filter(|_| is_whole);
        let confidence = Confidence::certain_if(answer.is_same);
        let error = Self::with_new_name(error, field, &new, place, confidence)
            .with_help(format!("'{receiver}' has no fields; `{new}` is a method"));
        self.with_import_fix(error, function.module, confidence)
    }

    /// The answer for `range(n)` of Python: `0..n`.
    pub(super) fn with_loop_range(
        &self,
        error: Diagnostic,
        path: &str,
        args: &[ir::Expr],
        span: Span,
    ) -> Result<Diagnostic, Diagnostic> {
        if !matches!(path, "range" | "vec.range" | "std.vec.range") {
            return Err(error);
        }
        let text = |arg: &ir::Expr| {
            let text = self.span_text(arg.span)?;
            let is_plain = is_one_part(arg) || number_types::is_in_parentheses(text);
            Some(match is_plain {
                true => text.to_string(),
                false => format!("({text})"),
            })
        };
        let range = match args {
            [end] => text(end).map(|end| format!("0..{end}")),
            [start, end] => text(start).zip(text(end)).map(|(start, end)| format!("{start}..{end}")),
            [_, _, _] => {
                return Ok(error.with_help(
                    "a loop with other steps is a `while`: `let mut i = 0; while i < n { ..; i += 2; }`",
                ))
            }
            _ => None,
        };
        let Some(range) = range else {
            return Err(error);
        };
        let source = self.source.as_deref().unwrap_or_default();
        let before = source.get(..span.start).unwrap_or_default();
        Ok(error
            .with_help(format!("a loop over numbers is `for i in {range}`"))
            .with_fix(SuggestedFix {
                message: format!("write the range `{range}`"),
                replacement: Some(range),
                start: Some(span.start),
                end: Some(span.end),
                // Another place can need a `Vec`.
                confidence: Confidence::certain_if(before.trim_end().ends_with(" in")),
            }))
    }

    /// The answer for `not (a)` of Python, which reads as a call: `!(a)`.
    fn with_not(&self, error: Diagnostic, arg: &ir::Expr, span: Span) -> Diagnostic {
        let error = error.with_help("`not` is not an operator: write `!`");
        let source = self.source.as_deref().unwrap_or_default();
        let Some(word) = source.get(span.start..arg.span.start) else {
            return error;
        };
        let open = word.find('(').unwrap_or(word.len());
        // `not (a) == b` of Python is `!(a == b)`.
        let after = source.get(span.end..).unwrap_or_default().trim_start();
        let ends = ["{", "}", ")", "]", ",", ";", "&&", "||"];
        let is_whole = ends.iter().any(|it| after.starts_with(it));
        error.with_fix(SuggestedFix {
            message: "write `!`".to_string(),
            replacement: Some("!".to_string()),
            start: Some(span.start),
            end: Some(span.start + open),
            confidence: Confidence::certain_if(is_whole),
        })
    }

    /// Adds the type `new` to the error about the type `wrong` in the text at `span`. A
    /// type of another language has a fix for each place, and the import that it needs.
    pub(super) fn with_other_type(
        &self,
        error: Diagnostic,
        wrong: &str,
        new: &str,
        span: Span,
    ) -> Diagnostic {
        let is_same = std_names::type_named(wrong) == Some(new);
        let confidence = Confidence::certain_if(is_same);
        let text = self.span_text(span).unwrap_or_default();
        let (tokens, _) = crate::lexer::lex(text, "");
        // The span of a function or an `impl` is all of it, and values can have the name too.
        let is_open = |token: &&Token| token.kind != TokenKind::LBrace;
        let header: Vec<&Token> = tokens.iter().take_while(is_open).collect();
        let is_alias = header.iter().any(|it| it.kind == TokenKind::KwType);
        let is_type = |at: usize| {
            use TokenKind::{Arrow, Colon, Comma, Eq, LBracket, LParen};
            let before = at.checked_sub(1).map(|at| &header[at].kind);
            let is_after = matches!(
                before,
                None | Some(Arrow | Colon | Comma | LBracket | LParen)
            );
            (is_after || (is_alias && before == Some(&Eq)))
                && header.get(at + 1).is_none_or(|it| it.kind != Colon)
        };
        let is_wrong = |at: &usize| {
            matches!(&header[*at].kind, TokenKind::Ident(name) if name == wrong) && is_type(*at)
        };
        let places = (0..header.len()).filter(is_wrong).map(|at| header[at]);
        let mut error = error.with_help(format!("did you mean '{new}'?"));
        for token in places {
            error = error.with_fix(SuggestedFix {
                message: format!("replace '{wrong}' with '{new}'"),
                replacement: Some(new.to_string()),
                start: Some(span.start + token.span.start),
                end: Some(span.start + token.span.end),
                confidence,
            });
        }
        let has_fix = !error.suggested_fixes.is_empty();
        match std_module_for_type(new).filter(|_| is_same && has_fix) {
            Some(module) => self.with_import_fix(error, module, confidence),
            None => error,
        }
    }

    /// Adds another name for the text at `place`.
    pub(super) fn with_new_name(
        error: Diagnostic,
        wrong: &str,
        new: &str,
        place: Option<(usize, usize)>,
        confidence: Confidence,
    ) -> Diagnostic {
        let error = error.with_help(format!("did you mean '{new}'?"));
        match place {
            Some((start, end)) => error.with_fix(SuggestedFix {
                message: format!("replace '{wrong}' with '{new}'"),
                replacement: Some(new.to_string()),
                start: Some(start),
                end: Some(end),
                confidence,
            }),
            None => error,
        }
    }

    /// Adds a name with a similar spelling.
    pub(super) fn with_did_you_mean(
        error: Diagnostic,
        wrong: &str,
        close: &str,
        place: Option<(usize, usize)>,
    ) -> Diagnostic {
        Self::with_new_name(error, wrong, close, place, Confidence::Guess)
    }
}

/// Whether `.name(..)` after the text of the expression belongs to all of it.
pub(super) fn is_one_part(expr: &ir::Expr) -> bool {
    matches!(
        expr.kind,
        ir::ExprKind::Int(..)
            | ir::ExprKind::Float(..)
            | ir::ExprKind::Var(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Call { .. }
            | ir::ExprKind::Try { .. }
            | ir::ExprKind::FieldAccess { .. }
    )
}
