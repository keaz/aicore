//! The core traits (`crate::core_traits`) in the type checker: which types
//! have them, and what the operators, the interpolation and the methods need.

use super::refinements::CONDITION_WITHOUT_RANGES;
use super::*;
use crate::core_traits::{built_in, is_json_key, BuiltIn, CoreImpls, CoreTrait};

/// The intrinsics of `std.vec` that compare values of their type parameter `T`.
const EQ_INTRINSICS: [&str; 2] = ["aic_vec_contains_intrinsic", "aic_vec_index_of_intrinsic"];

/// What a use of a core trait runs or relies on.
#[derive(Debug, Default)]
pub(super) struct CoreNeeds {
    /// The methods of the program that run.
    pub(super) methods: BTreeSet<String>,
    /// The type parameters whose type decides.
    pub(super) params: BTreeSet<String>,
    /// Whether a type without type arguments that derives the trait has it. The check
    /// of its own declaration says whether the derive is right.
    pub(super) trusts_derives: bool,
    /// Only for JSON: a type of the program without the trait has the JSON form of its
    /// parts, as `json.encode` writes it.
    pub(super) by_form: bool,
    /// The type without the trait: the one in question or a part of it.
    pub(super) blocked_by: Option<String>,
}

/// The core traits that a function needs for its type parameters.
pub(super) type CoreParams = BTreeMap<String, BTreeSet<(CoreTrait, String)>>;

/// The name of a type for the table of implementations: without module paths,
/// and with one spelling for each number type.
pub(crate) fn impl_type_key(ty: &str) -> String {
    let ty = ty.trim();
    match extract_generic_args(ty) {
        Some(args) if parse_dyn_trait_name(ty).is_none() => {
            let args: Vec<_> = args.iter().map(|arg| impl_type_key(arg)).collect();
            let base = Checker::unqualified_name(base_type_name(ty));
            format!("{base}[{}]", args.join(", "))
        }
        _ => match canonical_builtin_type_name(Checker::unqualified_name(ty)) {
            "UInt" => "USize".to_string(),
            name => name.to_string(),
        },
    }
}

impl Checker<'_> {
    /// The core trait with this name, when `std` declares it. A program can have a
    /// trait `Eq` of its own.
    pub(super) fn core_trait_of(&self, trait_name: &str) -> Option<CoreTrait> {
        let name = Self::unqualified_name(trait_name);
        let info = self.resolution.traits.get(name)?;
        CoreTrait::from_name(name).filter(|core| info.module == core.module())
    }

    /// See `ir::Program::core_impls`. `methods` has the implementations of all traits.
    pub(super) fn collect_core_impls(&self, methods: &ir::TraitMethodImpls) -> CoreImpls {
        let mut impls = CoreImpls::new(self.derives.clone());
        for core in CoreTrait::ALL {
            if self.core_trait_of(core.name()) != Some(core) {
                continue;
            }
            let info = self.resolution.traits.get(core.name());
            let method = info.and_then(|info| info.methods.get(core.method()));
            if let Some(found) = method.and_then(|method| methods.get(&method.symbol)) {
                impls.insert(core, found.clone());
            }
        }
        impls
    }

    /// Why `ty` does not have the trait; `None` when it has it. A type parameter
    /// needs the bound.
    pub(super) fn core_trait_failure(&self, core: CoreTrait, ty: &str) -> Option<String> {
        let mut needs = CoreNeeds::default();
        let ty = self.normalize_type(ty);
        self.core_gap(core, &ty, &mut needs, &mut BTreeSet::new())
            .or_else(|| self.missing_bound(core, &needs))
    }

    /// Like [`core_trait_failure`](Self::core_trait_failure), but type parameters
    /// need no bound: the ones that decide go into `params`.
    pub(super) fn core_trait_gap(
        &self,
        core: CoreTrait,
        ty: &str,
        params: &mut BTreeSet<String>,
    ) -> Option<String> {
        let mut needs = CoreNeeds::default();
        let gap = self.core_gap(core, ty, &mut needs, &mut BTreeSet::new());
        params.extend(needs.params);
        gap
    }

    /// Why a type with a part of the type `ty` cannot derive the trait. A type
    /// parameter is no reason: its type decides at each use.
    pub(super) fn part_gap(&self, core: CoreTrait, ty: &str) -> Option<String> {
        let mut needs = CoreNeeds {
            trusts_derives: true,
            ..CoreNeeds::default()
        };
        self.core_gap(core, ty, &mut needs, &mut BTreeSet::new())
    }

    /// How to give a type of the program the trait.
    pub(super) fn suggestion(&self, core: CoreTrait, ty: &str) -> String {
        let written = self.suggested_impl(core, ty);
        if self.derive_refusal(core, ty).is_some() {
            return written;
        }
        let base = Self::unqualified_name(base_type_name(ty));
        format!(
            "write `#[derive({})]` before the declaration of '{base}', or {written}",
            core.name()
        )
    }

    /// The `impl` that gives a type of the program the trait.
    pub(super) fn suggested_impl(&self, core: CoreTrait, ty: &str) -> String {
        let module = core.module();
        let import = if self.module_is_imported_in_current_scope(module) {
            String::new()
        } else {
            format!("`import {module};` and ")
        };
        let body = core.signature(ty);
        format!(
            "add {import}`impl {}[{ty}] {{ {body} {{ .. }} }}`",
            core.name()
        )
    }

    fn missing_bound(&self, core: CoreTrait, needs: &CoreNeeds) -> Option<String> {
        let has_bound = |param: &&String| {
            let bounds = self.bounds_in_scope(param);
            bounds
                .iter()
                .any(|bound| self.core_trait_of(bound) == Some(core))
        };
        let param = needs.params.iter().find(|param| !has_bound(param))?;
        let bound = core.name();
        Some(match projection::is_projection(param) {
            true => format!("the type '{param}' needs the bound `where {param}: {bound}`"),
            false => format!("the type parameter '{param}' needs the bound `{param}: {bound}`"),
        })
    }

    /// Like [`core_trait_failure`](Self::core_trait_failure), but type
    /// parameters are only collected.
    pub(super) fn core_gap(
        &self,
        core: CoreTrait,
        ty: &str,
        needs: &mut CoreNeeds,
        visited: &mut BTreeSet<String>,
    ) -> Option<String> {
        let gap = self.core_gap_of(core, ty, needs, visited)?;
        needs.blocked_by.get_or_insert_with(|| ty.to_string());
        Some(gap)
    }

    fn core_gap_of(
        &self,
        core: CoreTrait,
        ty: &str,
        needs: &mut CoreNeeds,
        visited: &mut BTreeSet<String>,
    ) -> Option<String> {
        if matches!(ty, "<?>" | NEVER_TYPE) || !visited.insert(ty.to_string()) {
            return None;
        }
        if self.is_type_param(ty) {
            needs.params.insert(ty.to_string());
            return None;
        }
        let base = self.refined_base(ty);
        if let Some(base) = base.filter(|_| crate::derive::is_of_base(core)) {
            return self.core_gap(core, &base, needs, visited);
        }
        let what = match needs.by_form {
            true => "JSON form".to_string(),
            false => format!("`{}`", core.name()),
        };
        match self.written_core_gap(core, ty, needs, visited) {
            Some(Ok(())) => return None,
            Some(Err(reason)) => return Some(format!("'{ty}' has no {what}: {reason}")),
            None => {}
        }
        if core == CoreTrait::Arbitrary && self.refined_base(ty).is_some() {
            return (!self.has_known_ranges(ty)).then(|| {
                format!(
                    "'{ty}' has no {what}, because {CONDITION_WITHOUT_RANGES}: {}",
                    self.suggested_impl(core, ty)
                )
            });
        }
        let base = Self::unqualified_name(base_type_name(ty));
        let args = extract_generic_args(ty).unwrap_or_default();
        let structure = self.core_struct(ty);
        let choice = self.core_enum(ty);
        let module = (structure.map(|info| &info.module)).or(choice.map(|info| &info.module));
        let is_of_program = module.is_some_and(|module| !is_std_module_name(module));
        if core.is_json() {
            if let Some(why) = self.json_refusal(core, ty, &args, module, needs) {
                return Some(format!("'{ty}' has no {what}, because {why}"));
            }
        }
        let rule = built_in(core, if args.is_empty() { ty } else { base });
        match rule.filter(|_| !is_of_program) {
            Some(BuiltIn::Yes) => return None,
            Some(BuiltIn::ByParts) => {
                return args
                    .iter()
                    .find_map(|arg| self.core_gap(core, arg, needs, visited));
            }
            Some(BuiltIn::No) => {
                let why = match core {
                    CoreTrait::Ord if parse_float_kind(ty).is_some() => {
                        ", because NaN has no place in an order"
                    }
                    CoreTrait::Hash if parse_float_kind(ty).is_some() => {
                        ", because NaN is not equal to itself"
                    }
                    CoreTrait::Display
                        if self.core_trait_failure(CoreTrait::Debug, ty).is_none() =>
                    {
                        "; the method `debug` of the trait `Debug` returns a text"
                    }
                    CoreTrait::Arbitrary if matches!(base, "Bytes" | "Deque" | "Map" | "Set") => {
                        "; take a `Vec`, and make the value from it"
                    }
                    _ => "",
                };
                return Some(format!("'{ty}' has no {what}{why}"));
            }
            None => {}
        }
        let is_derived = self.is_derived(core, ty);
        let has_form = core.is_json() && (needs.by_form || !is_of_program);
        if core != CoreTrait::Eq && !is_derived && !has_form {
            return Some(if is_of_program {
                format!("'{ty}' has no {what}: {}", self.suggestion(core, ty))
            } else {
                format!("'{ty}' has no {what}")
            });
        }
        if is_derived && needs.trusts_derives && args.is_empty() {
            return None;
        }
        let parts: Vec<(String, String)> =
            match (structure, choice) {
                (Some(info), _) => {
                    // The number of a resource says nothing about its content.
                    if !is_of_program && info.fields.contains_key("handle") {
                        return Some(format!("'{ty}' has no {what}"));
                    }
                    let fields = info.fields.iter();
                    let fields = fields.map(|(field, ty)| (format!("field '{base}.{field}'"), *ty));
                    self.applied_parts(ty, &info.generics, fields)
                }
                (None, Some(info)) => {
                    let mut parts = Vec::new();
                    for (variant, payload) in &info.variants {
                        let Some(payload) = *payload else {
                            continue;
                        };
                        let shown = format!("variant '{base}::{variant}'");
                        let fields = self.fields_of_variant(base, variant, payload);
                        match fields {
                            Some(fields) => parts.extend(fields.iter().map(|(field, ty)| {
                                (format!("field '{field}' of the {shown}"), *ty)
                            })),
                            None => parts.push((shown, payload)),
                        }
                    }
                    self.applied_parts(ty, &info.generics, parts.into_iter())
                }
                (None, None) => return Some(format!("'{ty}' has no {what}")),
            };
        parts.into_iter().find_map(|(part, part_ty)| {
            let reason = self.core_gap(core, &part_ty, needs, visited)?;
            Some(format!("{part}: {reason}"))
        })
    }

    /// Why JSON cannot show a value of `ty`, whose declaration is in `module`, although
    /// its parts could be shown.
    fn json_refusal(
        &self,
        core: CoreTrait,
        ty: &str,
        args: &[String],
        module: Option<&String>,
        needs: &CoreNeeds,
    ) -> Option<String> {
        let base = Self::unqualified_name(base_type_name(ty));
        if module.is_some_and(|module| !is_std_module_name(module)) {
            if !needs.by_form || self.is_derived(core, ty) {
                return None;
            }
            // The two directions belong together.
            let other = core.other_json_direction()?;
            if self.written_impl_of(other, base).is_some() {
                return Some(format!(
                    "its `impl {}` says how JSON shows it, and there is no `impl {}`: {}",
                    other.name(),
                    core.name(),
                    self.suggested_impl(core, ty)
                ));
            }
            return self.hidden_from_json(core, ty);
        }
        let is_kept = |handle: &str| format!("it stands for {handle}, which no text can hold");
        match (base, args) {
            // A derive with a type parameter as key is good: its use is checked with the
            // type. In a function nothing would check the key again.
            ("Map", [key, _])
                if !is_json_key(key)
                    && !(needs.trusts_derives && self.is_type_param(key)) =>
            {
                Some(format!(
                    "the names in a JSON object are texts, and its keys are '{key}'; use `String` keys, or a `Vec` of tuples"
                ))
            }
            ("Set" | "Deque", [item]) => Some(format!(
                "JSON has no list of this kind; use a `Vec[{item}]`"
            )),
            ("ResponseBodyWriter", _) => Some(is_kept("an open response")),
            ("Fn", _) => Some("a function is code".to_string()),
            _ => None,
        }
    }

    /// The fields of a variant such as `Move { x: Int }`, which are in a struct of
    /// their own.
    pub(super) fn fields_of_variant(
        &self,
        enum_name: &str,
        variant: &str,
        payload: ir::TypeId,
    ) -> Option<&BTreeMap<String, ir::TypeId>> {
        let name = crate::ast::struct_variant_payload_name(enum_name, variant);
        let payload = base_type_name(self.types.get(&payload)?);
        if Self::unqualified_name(payload) != name {
            return None;
        }
        Some(&self.core_struct(&name)?.fields)
    }

    /// Whether an `impl` of the program gives `ty` the trait. `None` without one for
    /// the type, and an error when a bound of the `impl` does not hold.
    fn written_core_gap(
        &self,
        core: CoreTrait,
        ty: &str,
        needs: &mut CoreNeeds,
        visited: &BTreeSet<String>,
    ) -> Option<Result<(), String>> {
        let mut failure = None;
        for (item, types) in self.impls_for(core.name(), ty) {
            let ir::Item::Impl(def) = &self.program.items[item] else {
                continue;
            };
            let mut own = CoreNeeds {
                trusts_derives: needs.trusts_derives,
                ..CoreNeeds::default()
            };
            let mut visited = visited.clone();
            let bounds = (def.generics.iter().zip(&types))
                .flat_map(|(param, ty)| param.bounds.iter().map(move |bound| (bound, ty)));
            let gap = { bounds }.find_map(|(bound, ty)| {
                if self.core_trait_of(bound) == Some(core) {
                    return self.core_gap(core, ty, &mut own, &mut visited);
                }
                let is_missing = !self.type_satisfies_trait_bound(bound, ty);
                is_missing.then(|| format!("'{ty}' does not implement '{bound}'"))
            });
            if let Some(gap) = gap {
                failure.get_or_insert(gap);
                continue;
            }
            let method = (def.methods.iter()).find(|it| method_name_key(&it.name) == core.method());
            needs.methods.extend(method.map(|it| it.name.clone()));
            needs.methods.extend(own.methods);
            needs.params.extend(own.params);
            return Some(Ok(()));
        }
        failure.map(Err)
    }

    /// The types of the fields or payloads of a struct or enum.
    pub(super) fn member_types(&self, ty: &str) -> Vec<String> {
        let parts = match (self.core_struct(ty), self.core_enum(ty)) {
            (Some(info), _) => {
                let fields = info.fields.values().map(|ty| (String::new(), *ty));
                self.applied_parts(ty, &info.generics, fields)
            }
            (None, Some(info)) => {
                let payloads = info.variants.values().flatten();
                let payloads = payloads.map(|ty| (String::new(), *ty));
                self.applied_parts(ty, &info.generics, payloads)
            }
            (None, None) => Vec::new(),
        };
        parts.into_iter().map(|(_, ty)| ty).collect()
    }

    /// The parts of `ty` with its type arguments in place of the parameters.
    pub(super) fn applied_parts(
        &self,
        ty: &str,
        generics: &[String],
        parts: impl Iterator<Item = (String, ir::TypeId)>,
    ) -> Vec<(String, String)> {
        let bindings = bindings_from_applied_type(ty, generics).unwrap_or_default();
        let generics = generics.iter().cloned().collect();
        parts
            .filter_map(|(part, ty)| Some((part, self.types.get(&ty)?)))
            .map(|(part, ty)| {
                let ty = substitute_type_vars(ty, &bindings, &generics);
                (part, self.normalize_type(&ty))
            })
            .collect()
    }

    /// The declaration of a struct, also when the current module cannot name it.
    pub(super) fn core_struct(&self, ty: &str) -> Option<&StructInfo> {
        let short = Self::unqualified_name(base_type_name(ty));
        self.find_struct(ty)
            .or_else(|| self.resolution.structs.get(short))
    }

    pub(super) fn core_enum(&self, ty: &str) -> Option<&EnumInfo> {
        let short = Self::unqualified_name(base_type_name(ty));
        self.find_enum(ty)
            .or_else(|| self.resolution.enums.get(short))
    }

    /// Checks that the values of `ty` have the trait, for code that uses it at
    /// `span`, and returns the reason when they do not. `==` works for a type
    /// parameter without a bound: `check_generic_core_bindings` checks the types
    /// that take its place.
    pub(super) fn use_core_trait(
        &mut self,
        core: CoreTrait,
        ty: &str,
        contract_mode: bool,
        span: crate::span::Span,
    ) -> Option<String> {
        let mut needs = CoreNeeds::default();
        let ty = self.normalize_type(ty);
        let gap = self.core_gap(core, &ty, &mut needs, &mut BTreeSet::new());
        let gap = match core {
            CoreTrait::Eq => gap,
            _ => gap.or_else(|| self.missing_bound(core, &needs)),
        };
        if gap.is_some() {
            return gap;
        }
        if let Some(function) = self.current_function.clone() {
            let params = needs.params.into_iter().map(|param| (core, param));
            if params.len() > 0 {
                (self.core_params.entry(function).or_default()).extend(params);
            }
        }
        for method in &needs.methods {
            let module = self.core_method_module(method);
            let key = self.resolved_function_key(method, module.as_deref());
            if contract_mode {
                self.record_indirect_use(key, IndirectUseKind::Implicit);
                continue;
            }
            let sig = self.fn_sig_for_key(&key);
            let symbol = sig.and_then(|sig| sig.symbol);
            let effects = sig.map(|sig| sig.effects.clone());
            self.record_call_edge(&key, &effects.unwrap_or_default(), false, span);
            if let Some(symbol) = symbol {
                self.use_capabilities_of(symbol, span);
            }
            if self.total_active() {
                self.check_total_core_method(method, span);
            }
        }
        None
    }

    fn core_method_module(&self, method: &str) -> Option<String> {
        let symbol = self.functions.get(method)?.symbol?;
        self.function_module_by_symbol.get(&symbol).cloned()
    }

    fn check_total_core_method(&mut self, method: &str, span: crate::span::Span) {
        if let Some(sig) = self.functions.get(method).cloned() {
            self.check_total_target(&sig, method, span, None);
        }
    }

    /// `x.cmp(y)` where the type of `x` has the trait without a method of its
    /// own, or is a type parameter with the bound.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_core_method_call(
        &mut self,
        base: &ir::Expr,
        field: &str,
        args: &[ir::Expr],
        receiver_ty: &str,
        call_expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> Option<String> {
        let core = CoreTrait::from_method(field).filter(|core| core.has_receiver())?;
        if self.core_trait_of(core.name()) != Some(core)
            || !self.module_is_imported_in_current_scope(core.module())
            || contains_unresolved_type(receiver_ty)
            || self.is_type_param(receiver_ty)
            || self.core_trait_failure(core, receiver_ty).is_some()
        {
            return None;
        }
        let params = match core {
            CoreTrait::Eq | CoreTrait::Ord => 1,
            _ => 0,
        };
        let shown = format!("{}::{field}", core.name());
        if args.len() != params {
            self.diagnostics.push(Diagnostic::error(
                "E1213",
                format!("method '{shown}' expects {params} args, got {}", args.len()),
                self.file,
                call_expr.span,
            ));
        }
        for (index, arg) in args.iter().enumerate() {
            let found = self.check_expr_with_expected(
                arg,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                Some(receiver_ty),
            );
            if index < params && !self.argument_type_compatible(receiver_ty, &found, arg) {
                let message = format!(
                    "argument {} to '{shown}' expected '{receiver_ty}', found '{found}'",
                    index + 1
                );
                let diagnostic = Diagnostic::error("E1214", message, self.file, arg.span);
                self.push_type_mismatch(receiver_ty, &found, diagnostic);
            }
        }
        let _ = self.use_core_trait(core, receiver_ty, contract_mode, call_expr.span);
        self.accept_total_call(call_expr.node);
        self.rewrite_core_call(core, base, args, call_expr);
        Some(match core {
            CoreTrait::Eq => "Bool".to_string(),
            CoreTrait::Ord => "Ordering".to_string(),
            CoreTrait::Hash => "UInt64".to_string(),
            CoreTrait::Display | CoreTrait::Debug => "String".to_string(),
            CoreTrait::Clone | CoreTrait::Arbitrary => receiver_ty.to_string(),
            CoreTrait::Serialize => "Result[JsonValue, JsonError]".to_string(),
            CoreTrait::Deserialize => format!("Result[{receiver_ty}, JsonError]"),
        })
    }

    /// Makes `Order::from_json(value)` a call of the function of `std.json` that reads
    /// a `ty`, and `Order::arbitrary(gen)` one of `std.testing`. The value that a method
    /// belongs to is there only after the call.
    pub(super) fn rewrite_maker_call(
        &mut self,
        core: CoreTrait,
        ty: &str,
        argument: &ir::Expr,
        call_expr: &ir::Expr,
    ) {
        let Some(maker) = core.maker() else {
            return;
        };
        let key = (core.module().to_string(), maker.to_string());
        let Some(info) = self.resolution.module_function_infos.get(&key) else {
            return;
        };
        let symbol = info.symbol;
        let callee = ir::ExprKind::Var(maker.to_string());
        let kind = ir::ExprKind::Call {
            is_path: false,
            callee: Box::new(self.synthetic_expr(callee, call_expr.span)),
            args: vec![argument.clone()],
            arg_names: Vec::new(),
            symbol: None,
            type_args: Vec::new(),
        };
        let call = ir::Expr { kind, ..*call_expr };
        self.expr_rewrites.insert(call_expr.node, call);
        self.call_symbols.insert(call_expr.node, symbol);
        let types = vec![self.normalize_type(ty)];
        self.call_type_args
            .insert(call_expr.node, ir::CallTypeArgs::of(symbol, types));
    }

    /// Makes the call one of a builtin, which only reads its arguments. The code
    /// generator chooses the function when it knows the type.
    pub(super) fn rewrite_core_call(
        &mut self,
        core: CoreTrait,
        base: &ir::Expr,
        args: &[ir::Expr],
        call_expr: &ir::Expr,
    ) {
        let args = std::iter::once(base).chain(args).cloned().collect();
        let call = self.core_builtin_call(core, args, call_expr.node, call_expr.span);
        self.expr_rewrites.insert(call_expr.node, call);
    }

    /// Puts the text of an interpolated value in its place. The value can have a
    /// rewrite of its own, such as `v.len()`.
    pub(super) fn show_as_text(&mut self, value: &ir::Expr) {
        let shown = self.expr_rewrites.remove(&value.node);
        let args = vec![shown.unwrap_or_else(|| value.clone())];
        let node = self.synthetic_node();
        let call = self.core_builtin_call(CoreTrait::Display, args, node, value.span);
        self.expr_rewrites.insert(value.node, call);
    }

    fn core_builtin_call(
        &mut self,
        core: CoreTrait,
        args: Vec<ir::Expr>,
        node: ir::NodeId,
        span: crate::span::Span,
    ) -> ir::Expr {
        let callee = ir::ExprKind::Var(core.builtin().to_string());
        ir::Expr {
            node,
            kind: ir::ExprKind::Call {
                is_path: false,
                callee: Box::new(self.synthetic_expr(callee, span)),
                args,
                arg_names: Vec::new(),
                symbol: None,
                type_args: Vec::new(),
            },
            span,
        }
    }

    /// Completes the error for an unknown method that is one of a core trait: the
    /// type has no such trait, or the module is not imported.
    pub(super) fn core_method_help(
        &self,
        core: CoreTrait,
        receiver_ty: &str,
        error: &Diagnostic,
    ) -> Option<Diagnostic> {
        if !core.has_receiver() {
            return Some(error.clone().with_help(format!(
                "`{}` makes a value: call it with the type, `{}::{}(..)`",
                core.method(),
                base_type_name(receiver_ty),
                core.method()
            )));
        }
        let reason = self.core_trait_failure(core, receiver_ty);
        let is_imported = self.module_is_imported_in_current_scope(core.module());
        match reason {
            Some(reason) => Some(error.clone().with_help(reason)),
            None if !is_imported => {
                let error = error.clone().with_help(format!(
                    "`{}` is the method of the core trait `{}`",
                    core.method(),
                    core.name()
                ));
                Some(self.with_import_fix(error, core.module(), Confidence::Certain))
            }
            _ => None,
        }
    }

    /// The operands of a comparison have one type. It must have the trait.
    pub(super) fn check_core_operands(
        &mut self,
        core: CoreTrait,
        lhs: &str,
        rhs: &str,
        contract_mode: bool,
        span: crate::span::Span,
    ) {
        let ty = self.merge_compatible_types(lhs, rhs);
        let Some(reason) = self.use_core_trait(core, &ty, contract_mode, span) else {
            return;
        };
        let (code, operators) = match core {
            CoreTrait::Eq => ("E1291", "`==`/`!=` is"),
            _ => ("E1355", "`<`, `<=`, `>` and `>=` are"),
        };
        let message = format!("{operators} not supported for values of type '{ty}'");
        self.diagnostics
            .push(Diagnostic::error(code, message, self.file, span).with_help(reason));
    }

    /// Gives an operand such as `None` or `[]` the type of the other operand, for
    /// code generation.
    pub(super) fn record_operand_hints(&mut self, operands: [(&ir::Expr, &String); 2]) {
        let [(lhs, lhs_ty), (rhs, rhs_ty)] = operands;
        if !contains_unresolved_type(lhs_ty) && !contains_unresolved_type(rhs_ty) {
            return;
        }
        if !self.types_compatible(lhs_ty, rhs_ty) {
            return;
        }
        let ty = self.normalize_type(&self.merge_compatible_types(lhs_ty, rhs_ty));
        if contains_unresolved_type(&ty) {
            return;
        }
        for operand in [lhs, rhs] {
            self.expr_type_hints.insert(operand.node, ty.clone());
            self.close_open_calls(operand);
        }
    }

    pub(super) fn core_bound_failure(&self, bound: &str, ty: &str) -> Option<String> {
        self.core_trait_failure(self.core_trait_of(bound)?, ty)
    }

    /// `aic test` makes the arguments of a function with `#[property]` (`E1258`).
    pub(super) fn check_property_params(&mut self, func: &ir::Function) {
        if !func.attrs.iter().any(|attr| attr.name == "property") {
            return;
        }
        for param in &func.params {
            let has_error = self
                .diagnostics
                .iter()
                .filter(|diag| is_error(diag))
                .any(|diag| {
                    let place = diag.spans.first();
                    place.is_some_and(|it| it.file == self.file && it.start == param.span.start)
                });
            let Some(ty) = self.types.get(&param.ty).filter(|_| !has_error).cloned() else {
                continue;
            };
            let is_open = |param: &ir::GenericParam| crate::type_params::names(&ty, &param.name);
            let help = match func.generics.iter().any(is_open) {
                true => Some("`aic test` has no type for a type parameter; write one here".into()),
                false => self.core_trait_failure(CoreTrait::Arbitrary, &ty),
            };
            if let Some(help) = help {
                let message = format!("'{ty}' does not implement 'Arbitrary'");
                self.diagnostics.push(
                    Diagnostic::error("E1258", message, self.file, param.span).with_help(help),
                );
            }
        }
    }

    /// `==` works on a type parameter without a bound, so the types that take
    /// its place must have `Eq` (`E1291`). In a total function, the methods that
    /// run for them must be total. The requirement goes through generic callers.
    pub(super) fn check_generic_core_bindings(&mut self) {
        let mut required = std::mem::take(&mut self.core_params);
        for site in &self.generic_call_sites {
            let name = site.callee.rsplit(['.', ':']).next().unwrap_or_default();
            if EQ_INTRINSICS.contains(&name) {
                let params = required.entry(site.callee.clone()).or_default();
                params.insert((CoreTrait::Eq, "T".to_string()));
            }
        }
        if required.is_empty() {
            return;
        }
        let sites = std::mem::take(&mut self.generic_call_sites);
        let scope = std::mem::take(&mut self.type_params_in_scope);
        loop {
            let mut found = Vec::new();
            for site in &sites {
                let (Some(caller), Some(params)) = (&site.caller, required.get(&site.callee))
                else {
                    continue;
                };
                self.enter_scope_of(site);
                for (core, param) in params {
                    let mut needs = CoreNeeds::default();
                    if let Some(bound) = self.binding_at(site, param) {
                        self.core_gap(*core, &bound, &mut needs, &mut BTreeSet::new());
                    }
                    let new = needs.params.into_iter().map(|param| (*core, param));
                    let known = required.get(caller);
                    let new = new.filter(|it| known.is_none_or(|known| !known.contains(it)));
                    found.extend(new.map(|it| (caller.clone(), it)));
                }
            }
            if found.is_empty() {
                break;
            }
            for (caller, param) in found {
                required.entry(caller).or_default().insert(param);
            }
        }
        for site in &sites {
            self.enter_scope_of(site);
            for (core, param) in required.get(&site.callee).into_iter().flatten() {
                if let Some(bound) = self.binding_at(site, param) {
                    self.check_core_binding(site, *core, param, &bound);
                }
            }
        }
        self.type_params_in_scope = scope;
        self.type_param_bounds_in_scope = BTreeMap::new();
        self.generic_call_sites = sites;
        self.core_params = required;
    }

    /// The type parameters of the function with the call `site` come into scope.
    pub(super) fn enter_scope_of(&mut self, site: &GenericCallSite) {
        self.type_params_in_scope = site.caller_type_params.clone();
        self.type_param_bounds_in_scope = site.caller_bounds.clone();
        self.equal_types_in_scope = site.caller_equal_types.clone();
    }

    /// The call `site` runs the methods in `needs` for its type arguments.
    pub(super) fn record_core_methods(&mut self, site: &GenericCallSite, needs: &CoreNeeds) {
        for method in &needs.methods {
            let module = self.core_method_module(method);
            self.indirect_uses
                .extend(site.caller.clone().map(|caller| IndirectUse {
                    caller,
                    callee: self.resolved_function_key(method, module.as_deref()),
                    kind: IndirectUseKind::Implicit,
                }));
        }
    }

    fn check_core_binding(
        &mut self,
        site: &GenericCallSite,
        core: CoreTrait,
        param: &str,
        bound: &str,
    ) {
        let mut needs = CoreNeeds::default();
        let gap = self.core_gap(core, bound, &mut needs, &mut BTreeSet::new());
        self.record_core_methods(site, &needs);
        let callee = site.callee.rsplit("::").next().unwrap_or(&site.callee);
        let sig = self.fn_sig_for_key(&site.callee);
        // A missing trait of a bound is `E1258`. Only `==` works without a bound.
        let is_reported = core != CoreTrait::Eq
            || (self.traits_asked_at(site, param, bound).iter())
                .any(|it| self.core_trait_of(it) == Some(core));
        let is_total = |sig: Option<&FnSig>| {
            let facts = sig.and_then(|sig| self.total_fns.get(&sig.symbol?));
            facts.is_some_and(|facts| facts.is_total)
        };
        let diagnostic = match gap {
            Some(reason) if !is_reported => Diagnostic::error(
                "E1291",
                format!(
                    "`==`/`!=` is not supported for values of type '{bound}', which '{callee}' needs for type parameter '{param}'"
                ),
                &site.file,
                site.span,
            )
            .with_help(reason),
            None if is_total(sig) => {
                let mut methods = needs.methods.iter();
                let partial = methods.find(|method| !is_total(self.functions.get(*method)));
                let Some(method) = partial else {
                    return;
                };
                Diagnostic::error(
                    "E2013",
                    format!(
                        "total function '{callee}' calls '{method}' for '{param}' = '{bound}', and '{method}' is not `total`"
                    ),
                    &site.file,
                    site.span,
                )
                .with_help(format!(
                    "mark '{method}' `total` if it always returns, or call '{callee}' with another type"
                ))
            }
            _ => return,
        };
        self.diagnostics.push(diagnostic);
    }

    /// `E1356`: an `impl` of a core trait is for a struct or enum of the program.
    /// The built-in rules stand for all other types.
    pub(super) fn check_core_impl_target(&mut self, item: usize, def: &ir::ImplDef) {
        let Some(core) = self.core_trait_of(&def.trait_name) else {
            return;
        };
        let target = def.trait_args.first().and_then(|ty| self.types.get(ty));
        let Some(target) = target.map(|ty| self.normalize_type(ty)) else {
            return;
        };
        let module = (self.core_struct(&target).map(|info| &info.module))
            .or_else(|| self.core_enum(&target).map(|info| &info.module));
        let has_reference = contains_reference_type(&target);
        let refined = self
            .refined_base(&target)
            .filter(|_| crate::derive::is_of_base(core));
        let what = match module {
            _ if has_reference => "a type with a reference in it",
            _ if refined.is_some() => "a refinement type",
            Some(module) if !is_std_module_name(module) || self.module_matches_current(module) => {
                return;
            }
            Some(_) => "a type of the standard library",
            None => "not a struct or enum",
        };
        let name = core.name();
        // Without the `impl` in question.
        self.impl_table.set_hidden(item, true);
        let built_in = self.core_trait_failure(core, &target).is_none();
        self.impl_table.set_hidden(item, false);
        let help = if let Some(base) = refined {
            let has = match built_in {
                true => format!("'{target}' has `{name}` already, from its base '{base}'"),
                false => format!("a refinement type has the core traits of its base '{base}'"),
            };
            format!("{has}; `newtype {target} = {base} where ..` makes a type with `impl` blocks of its own for them")
        } else if built_in {
            format!("'{target}' has `{name}` already")
        } else {
            format!(
                "put the value into a struct of the program, `struct Wrapper {{ value: .. }}`, and implement `{name}` for the struct"
            )
        };
        let message = format!("`{name}` cannot be implemented for '{target}', which is {what}");
        self.diagnostics
            .push(Diagnostic::error("E1356", message, self.file, def.span).with_help(help));
    }
}
