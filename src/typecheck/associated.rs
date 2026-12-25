//! Functions and constants that a path names by a type.
//!
//! `T::SIZE` and `T::zero()` name an item of a trait that a bound gives to the type
//! parameter `T`. The `impl` that has the item is known when code generation knows
//! `T`, so such a path stands for the item of the trait. Every other path stands for
//! the function of one `impl`: `Self::SIZE` in an `impl` for `Stack[T]`, which the IR
//! writes as `Stack[T]::SIZE`, `Circle::SIZE` when an `impl[T: Shape] Packet[T]` has
//! it, and `Packet::SIZE::[Header]`, the form that names the trait too.
//!
//! A constant is a function without parameters whose body is its value. The code
//! uses it without parentheses, and the checker makes a call of that.

use super::supertraits::TraitRef;
use super::*;
use crate::projection;
use crate::resolver::method_name_key;
use crate::type_names::written;

/// The function or the constant that a path names by a type.
#[derive(Debug, Clone)]
pub(super) struct TypeMember {
    pub(super) sig: FnSig,
    /// The module and the name of the function.
    pub(super) function: (String, String),
    /// What the path says about the type parameters of `sig`.
    pub(super) known: BTreeMap<String, String>,
    /// The trait with its type arguments when the function is an item of a trait.
    pub(super) of_trait: Option<TraitRef>,
    /// How many of the written type arguments belong to the path, such as the one in
    /// `Packet::SIZE::[Header]`.
    written: usize,
}

/// `Stack[T]` and `SIZE` for `Stack[T]::SIZE`, the path that the IR has for
/// `Self::SIZE` in an `impl` for a type with type arguments.
pub(super) fn split_type_path(path: &str) -> Option<(&str, &str)> {
    let found = path.rsplit_once("::")?;
    found.0.ends_with(']').then_some(found)
}

/// The path of a type (`Header::SIZE`) that `expr` is. A call without parentheses is
/// a path too.
pub(super) fn path_of_type(expr: &ir::Expr) -> Option<&str> {
    match &expr.kind {
        ir::ExprKind::Var(name) if name.contains("::") => Some(name),
        ir::ExprKind::Call {
            callee,
            is_path: true,
            ..
        } => path_of_type(callee),
        _ => None,
    }
}

/// The path as the program writes it for a type with any type arguments.
pub(super) fn without_type_args(path: &str) -> String {
    match split_type_path(path) {
        Some((ty, member)) => format!("{}::{member}", base_type_name(ty)),
        None => path.to_string(),
    }
}

/// The call `call` with a callee of the name `name`.
pub(super) fn call_with_callee(call: &ir::Expr, name: String) -> ir::Expr {
    let mut call = call.clone();
    if let ir::ExprKind::Call { callee, .. } = &mut call.kind {
        callee.kind = ir::ExprKind::Var(name);
    }
    call
}

impl Checker<'_> {
    /// The function that the path `path` of `callee` names by a type. `None` when it
    /// is a path of another kind, such as `Stack::new`, whose type arguments the rest
    /// of the call says. The inner value is an error when it is reported.
    pub(super) fn member_of_type(
        &mut self,
        call: &ir::Expr,
        callee: ir::NodeId,
        path: &str,
        span: crate::span::Span,
    ) -> Option<Result<TypeMember, ()>> {
        if self.chosen_methods.contains_key(&call.node) {
            return None;
        }
        let (owner, member) = path.rsplit_once("::")?;
        // `T::Item::zero()`: the associated type can be a known one.
        let of_type = projection::has_projection(owner).then(|| self.normalize_type(owner));
        let owner = of_type.as_deref().unwrap_or(owner);
        let found = if self.is_type_param(owner) {
            self.member_of_param(owner, member, span)
        } else if of_type.is_some() || split_type_path(path).is_some() {
            self.member_of_one_type(owner, member, span)
        } else if self.names_trait(owner) {
            self.member_of_trait(call, owner, member, span)
        } else if self.is_plain_type(owner) && self.choose_method(path, None, false).is_none() {
            self.member_of_one_type(owner, member, span)
                .or_else(|| self.member_by_rule(call, owner, member).map(Ok))
        } else {
            None
        };
        if let Some(Ok(found)) = found.as_ref().filter(|_| split_type_path(path).is_some()) {
            let name = found.function.1.clone();
            self.rename_path(callee, &name, span);
        }
        found
    }

    /// The path `node` gets a name that the later passes know.
    pub(super) fn rename_path(&mut self, node: ir::NodeId, name: &str, span: crate::span::Span) {
        let kind = ir::ExprKind::Var(name.to_string());
        self.expr_rewrites
            .insert(node, ir::Expr { node, kind, span });
    }

    /// The type and the usual name of the variant that `Tree[T]::Leaf` names.
    pub(super) fn variant_of_type_path(&self, path: &str) -> Option<(String, String)> {
        let (ty, member) = split_type_path(path)?;
        let owner = base_type_name(ty);
        let plain = format!("{owner}::{member}");
        let is_variant = builtin_variant_constructor(&plain).is_some()
            || (self.find_variants(member).iter())
                .any(|it| Self::unqualified_name(&it.enum_name) == Self::unqualified_name(owner));
        is_variant.then(|| (ty.to_string(), plain))
    }

    /// Whether `name` is a trait that the current module can name.
    fn names_trait(&self, name: &str) -> bool {
        let info = self.resolution.traits.get(name);
        info.is_some_and(|info| {
            self.module_matches_current(&info.module)
                || (self.module_is_imported_in_current_scope(&info.module)
                    && self.visibility_allows_cross_module_access(&info.module, info.visibility))
        })
    }

    /// `Packet::SIZE` for the path `lib.Packet::SIZE`, where `Packet` is a trait.
    pub(super) fn trait_item_of_module(&self, path: &[String]) -> Option<String> {
        let (path, module) = path.split_last()?;
        let (owner, member) = path.split_once("::")?;
        let module = self.resolve_qualifier_module(module)?;
        let mut traits = self.resolution.traits.iter();
        let found = traits.find(|(name, info)| info.module == module && written(name) == owner);
        found.map(|(name, _)| format!("{name}::{member}"))
    }

    /// Whether `name` is a type without type parameters, or an alias of a type.
    fn is_plain_type(&self, name: &str) -> bool {
        if self.type_aliases.contains_key(name) {
            return !contains_unresolved_type(&self.normalize_type(name));
        }
        is_non_generic_builtin_type(name) || self.generic_arity.get(name) == Some(&0)
    }

    /// `T::member` for the type parameter `param` of the current function.
    fn member_of_param(
        &mut self,
        param: &str,
        member: &str,
        span: crate::span::Span,
    ) -> Option<Result<TypeMember, ()>> {
        let mut found = self.find_trait_bound_methods(param, member);
        if found.len() > 1 {
            let forms: Vec<_> = (found.iter())
                .map(|it| it.of.form_of_member(member))
                .collect();
            let traits: Vec<_> = found.iter().map(|it| it.of.shown()).collect();
            let is_const = found.iter().any(|it| it.method.is_const);
            self.report_two_traits(
                &format!("{param}::{member}"),
                &traits,
                &forms,
                is_const,
                span,
            );
            return Some(Err(()));
        }
        if let Some(found) = found.pop() {
            return Some(Ok(self.trait_item(found, member)));
        }
        // `impl[T: Shape] Packet[T]` gives the constants of `Packet` to `T: Shape`.
        if let Some(found) = self.member_of_one_type(param, member, span) {
            return Some(found);
        }
        let message = format!("no bound of '{param}' has an item '{member}'");
        let help = self.help_for_unknown_member(param, member);
        self.diagnostics
            .push(Diagnostic::error("E1346", message, self.file, span).with_help(help));
        Some(Err(()))
    }

    /// The item `member` of a trait, with the type arguments of the trait.
    fn trait_item(&self, found: TraitBoundMethod, member: &str) -> TypeMember {
        let TraitBoundMethod {
            of,
            method,
            mut bindings,
            trait_generics,
        } = found;
        let own = of.args[0].clone();
        bindings.entry("Self".to_string()).or_insert(own);
        let type_of = |ty: &ir::TypeId| {
            let ty = self.types.get(ty).cloned();
            ty.unwrap_or_else(|| "<?>".to_string())
        };
        // The type parameters of the trait and `Self` go first; see `method_types`.
        let mut generic_params = trait_generics;
        generic_params.push("Self".to_string());
        generic_params.extend(method.generics.iter().cloned());
        let sig = FnSig {
            symbol: Some(method.symbol),
            is_async: method.is_async,
            is_unsafe: method.is_unsafe,
            is_extern: false,
            extern_abi: None,
            params: method.param_types.iter().map(type_of).collect(),
            param_names: method.param_names.clone(),
            mutable_receiver: method.mutable_receiver,
            is_const: method.is_const,
            ret: type_of(&method.ret_type),
            effects: method.effects.clone(),
            capabilities: method.capabilities.clone(),
            generic_params,
            generic_bounds: method.generic_bounds.clone(),
            item_bounds: self.item_bounds_of(&method),
        };
        let module = self.resolution.traits.get(&of.name);
        let module = module.map_or(ROOT_MODULE, |info| &info.module).to_string();
        TypeMember {
            sig,
            function: (module, format!("{}::{member}", of.name)),
            known: bindings,
            of_trait: Some(of),
            written: 0,
        }
    }

    /// `member` of the one type `ty`: of an `impl` for the type itself first, and then
    /// of a trait that the type has.
    fn member_of_one_type(
        &mut self,
        ty: &str,
        member: &str,
        span: crate::span::Span,
    ) -> Option<Result<TypeMember, ()>> {
        let ty = self.normalize_type(ty);
        let mut fits = self.impl_items_for(&ty, member);
        if fits.iter().any(|it| it.holds) {
            fits.retain(|it| it.holds);
        } else {
            // The call reports the bound.
            fits.truncate(1);
        }
        if fits.iter().any(|it| it.of_trait.is_none()) {
            fits.retain(|it| it.of_trait.is_none());
        } else if fits.iter().any(|it| it.is_seen) {
            fits.retain(|it| it.is_seen);
        }
        let traits: Vec<_> = fits.iter().filter_map(|it| it.of_trait.clone()).collect();
        let is_hidden = |of: &Option<TraitRef>| {
            let of = of.as_ref();
            of.is_some_and(|of| {
                traits
                    .iter()
                    .any(|it| self.has_supertrait(&it.name, &of.name))
            })
        };
        fits.retain(|it| !is_hidden(&it.of_trait));
        if fits.len() > 1 {
            let of_fits = |shown: fn(&TraitRef, &str) -> String| -> Vec<String> {
                let traits = fits.iter().filter_map(|it| it.of_trait.as_ref());
                traits.map(|of| shown(of, member)).collect()
            };
            let traits = of_fits(|of, _| of.shown());
            let forms = of_fits(TraitRef::form_of_member);
            let is_const = fits.iter().any(|it| it.is_const);
            let path = format!("{}::{member}", base_type_name(&ty));
            self.report_two_traits(&path, &traits, &forms, is_const, span);
            return Some(Err(()));
        }
        fits.pop().and_then(|it| self.item_of_impl(it)).map(Ok)
    }

    /// `member` of a core trait that `ty` has without an `impl`: by a derive, or by the
    /// rules for the types of `std` and of the language. Only for a call.
    fn member_by_rule(&self, call: &ir::Expr, ty: &str, member: &str) -> Option<TypeMember> {
        if !matches!(call.kind, ir::ExprKind::Call { is_path: false, .. }) {
            return None;
        }
        let core = CoreTrait::from_method(member)?;
        let ty = self.normalize_type(ty);
        if self.core_trait_of(core.name()) != Some(core)
            || !self.module_is_imported_in_current_scope(core.module())
            || contains_unresolved_type(&ty)
            || self.core_trait_failure(core, &ty).is_some()
        {
            return None;
        }
        let (name, info) = self.lookup_trait_info(core.name())?;
        let found = TraitBoundMethod {
            of: TraitRef {
                name,
                args: vec![ty.clone()],
            },
            method: info.methods.get(member)?.clone(),
            bindings: info.generics.iter().cloned().zip([ty]).collect(),
            trait_generics: info.generics,
        };
        Some(self.trait_item(found, member))
    }

    /// Why the type in `Point::from_json` does not have the function of the core trait.
    pub(super) fn missing_core_member(&self, path: &str) -> Option<String> {
        let (owner, member) = path.rsplit_once("::")?;
        let core = CoreTrait::from_method(member)?;
        if !self.is_plain_type(owner) || !self.module_is_imported_in_current_scope(core.module()) {
            return None;
        }
        self.core_trait_failure(core, owner)
    }

    /// `Trait::member::[Type]`, with the type arguments of the trait and then those of
    /// the function.
    fn member_of_trait(
        &mut self,
        call: &ir::Expr,
        name: &str,
        member: &str,
        span: crate::span::Span,
    ) -> Option<Result<TypeMember, ()>> {
        let info = self.resolution.traits.get(name)?.clone();
        let method = info.methods.get(member)?.clone();
        let type_args = match &call.kind {
            ir::ExprKind::Call { type_args, .. } => &type_args[..],
            _ => &[],
        };
        let count = info.generics.len().max(1);
        let args = type_args.iter().take(count);
        let args: Vec<_> = args
            .map(|ty| self.types.get(ty).cloned())
            .map(|ty| self.normalize_type(ty.as_deref().unwrap_or("<?>")))
            .collect();
        let of = TraitRef {
            name: name.to_string(),
            args,
        };
        if of.args.len() < count {
            let wanted = match &info.generics[..] {
                [] => "Type".to_string(),
                generics => generics.join(", "),
            };
            let call = if method.is_const { "" } else { "(..)" };
            let message =
                format!("'{name}::{member}' does not say which type has the trait '{name}'");
            let help = format!(
                "write its type arguments, `{name}::{member}::[{wanted}]{call}`, or name the type instead of the trait: `Type::{member}{call}`"
            );
            self.diagnostics
                .push(Diagnostic::error("E1312", message, self.file, span).with_help(help));
            return Some(Err(()));
        }
        if self.is_type_param(&of.args[0]) {
            let found = self.find_trait_bound_methods(&of.args[0], member);
            let found = found.into_iter().find(|it| it.of == of);
            if let Some(found) = found {
                let found = self.trait_item(found, member);
                return Some(Ok(TypeMember {
                    written: count,
                    ..found
                }));
            }
        }
        let fits = self.impl_items_for(&of.args[0], member).into_iter();
        let mut fits = fits.filter(|it| it.holds && it.of_trait.as_ref() == Some(&of));
        if let Some(found) = fits.next().and_then(|it| self.item_of_impl(it)) {
            return Some(Ok(TypeMember {
                written: count,
                ..found
            }));
        }
        if self.core_trait_of(name).is_some() {
            if let Some(found) = self.member_by_rule(call, &of.args[0], member) {
                return Some(Ok(TypeMember {
                    written: count,
                    ..found
                }));
            }
        }
        let is_param = self.is_type_param(&of.args[0]);
        let help = match self.missing_trait_help(name, &of.args[0]) {
            None if is_param && count == 1 => self.bound_to_add(&of.args[0], name),
            Some(reason) => reason,
            None if of.args.len() == 1 => self.how_to_satisfy(name, &of.args[0]),
            None => format!("add {}", self.impl_to_write(name, &of.args)),
        };
        let message = format!("'{}' does not implement '{}'", of.args[0], of.shown());
        self.diagnostics
            .push(Diagnostic::error("E1258", message, self.file, span).with_help(help));
        Some(Err(()))
    }

    /// The function of an `impl` block, with what its type parameters are.
    fn item_of_impl(&self, found: ImplItem) -> Option<TypeMember> {
        let sig = self.module_functions.get(&found.function)?.clone();
        Some(TypeMember {
            sig,
            function: found.function,
            known: found.params,
            of_trait: None,
            written: 0,
        })
    }

    /// `path` names an item of several `impl` blocks, which are for `traits` unless they
    /// are for the type itself. `forms` are the paths for one of them.
    pub(super) fn report_two_traits(
        &mut self,
        path: &str,
        traits: &[String],
        forms: &[String],
        is_const: bool,
        span: crate::span::Span,
    ) {
        let quoted = |names: &[String]| -> Vec<String> {
            names.iter().map(|it| format!("'{it}'")).collect()
        };
        let (code, call) = if is_const {
            ("E1347", "")
        } else {
            ("E2104", "(..)")
        };
        let owner = path.rsplit_once("::").map_or(path, |(owner, _)| owner);
        let member = method_name_key(path);
        let message = match traits {
            [] => format!("'{path}' is ambiguous: several `impl` blocks of '{owner}' have it"),
            [one] => format!(
                "'{path}' is ambiguous: several `impl` blocks of '{}' have it",
                one
            ),
            _ => format!(
                "'{path}' is ambiguous: {} have it",
                quoted(traits).join(" and ")
            ),
        };
        let forms: Vec<_> = (forms.iter()).map(|it| format!("`{it}{call}`")).collect();
        let help = match forms.is_empty() {
            true => format!(
                "give the type a name of its own, such as `type One = {owner}[..];`, and write `One::{member}{call}`"
            ),
            false => format!("name the trait: {}", forms.join(" or ")),
        };
        self.diagnostics
            .push(Diagnostic::error(code, message, self.file, span).with_help(help));
    }

    /// The bound to add to the type parameter or associated type `param`, when only one
    /// trait has `member`.
    pub(super) fn bound_with_member(&self, param: &str, member: &str) -> Option<String> {
        let mut with_member = self
            .resolution
            .traits
            .iter()
            .filter(|(_, info)| info.generics.len() == 1 && info.methods.contains_key(member));
        let (name, _) = with_member.next().filter(|_| self.is_type_param(param))?;
        (with_member.next().is_none()).then(|| self.bound_to_add(param, name))
    }

    /// What to do about `param::member` when no bound of `param` has `member`.
    fn help_for_unknown_member(&self, param: &str, member: &str) -> String {
        if let Some(help) = self.bound_with_member(param, member) {
            return help;
        }
        let bounds = self.bounds_in_scope(param);
        let known = bounds
            .iter()
            .filter_map(|name| self.lookup_trait_info(name));
        let known: BTreeSet<_> = known
            .flat_map(|(_, info)| info.methods.into_keys())
            .collect();
        match crate::suggest::closest_name(member, known.iter().map(String::as_str)) {
            Some(close) => format!("did you mean '{param}::{close}'?"),
            None => format!("add a bound to '{param}' whose trait declares '{member}'"),
        }
    }

    /// Checks `path` as the use of a constant, which becomes a call without arguments.
    pub(super) fn check_constant_path(
        &mut self,
        path: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        // A node of its own, because both can have a rewrite.
        let callee = self.synthetic_expr(path.kind.clone(), path.span);
        let call = ir::Expr {
            kind: ir::ExprKind::Call {
                callee: Box::new(callee),
                args: Vec::new(),
                arg_names: Vec::new(),
                symbol: None,
                type_args: Vec::new(),
                is_path: true,
            },
            ..*path
        };
        self.expr_rewrites.insert(path.node, call.clone());
        self.check_expr_with_expected(
            &call,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
            expected_ty,
        )
    }

    /// Reports a constant with parentheses and a function without them.
    pub(super) fn refuse_form_of_path(&mut self, call: &ir::Expr, sig: &FnSig, path: &str) -> bool {
        let is_path = matches!(call.kind, ir::ExprKind::Call { is_path: true, .. });
        if sig.is_const == is_path {
            if is_path {
                self.record_constant_use(call.node);
            }
            return false;
        }
        if is_path {
            self.report_missing_arguments(call.span);
            return true;
        }
        let error = Diagnostic::error(
            "E1218",
            format!("'{path}' is a constant, not a function"),
            self.file,
            call.span,
        );
        self.diagnostics
            .push(error.with_help("write it without parentheses"));
        true
    }

    /// `E1312` for `Stack::new::[Int]`.
    pub(super) fn report_missing_arguments(&mut self, span: crate::span::Span) {
        let message = "explicit type arguments `::[..]` must be followed by call arguments";
        self.diagnostics
            .push(Diagnostic::error("E1312", message, self.file, span));
    }

    /// What the path and the written type arguments of `call` say about the type
    /// parameters of `member`.
    pub(super) fn type_args_of_member(
        &mut self,
        call: &ir::Expr,
        member: &TypeMember,
        path: &str,
    ) -> BTreeMap<String, String> {
        let mut known = member.known.clone();
        let generics = member.sig.generic_params.iter();
        let own: Vec<_> = generics
            .filter(|it| !known.contains_key(*it))
            .cloned()
            .collect();
        let mut call = call.clone();
        if let ir::ExprKind::Call { type_args, .. } = &mut call.kind {
            type_args.drain(..member.written.min(type_args.len()));
        }
        known.extend(self.explicit_type_args(&call, &own, path));
        if let Some(of) = &member.of_trait {
            // As for a method that a value calls through a bound.
            let name = method_name_key(&member.function.1);
            let hidden = crate::type_params::hidden_in_trait_method(
                self.program,
                &of.name,
                name,
                &own,
                &self.types,
            );
            for generic in own.into_iter().filter(|it| !hidden.contains(it)) {
                let sig = &member.sig;
                let is_named = any_type_uses_generic_param(&sig.params, &generic)
                    || type_uses_generic_param(&sig.ret, &generic);
                if !is_named {
                    let ty = crate::type_params::PLACEHOLDER_TYPE.to_string();
                    known.entry(generic).or_insert(ty);
                }
            }
        }
        known
    }

    /// The type arguments that the code generator needs for a call of an item of the
    /// trait `of`, where `applied` has a type for each type parameter of `sig`.
    pub(super) fn trait_item_type_args(
        of: &TraitRef,
        sig: &FnSig,
        symbol: ir::SymbolId,
        applied: &[String],
    ) -> ir::CallTypeArgs {
        let of_trait = sig.generic_params.iter().position(|it| it == "Self");
        ir::CallTypeArgs {
            callee: symbol,
            own: Some(of.args[0].clone()),
            types: of.args[1..].to_vec(),
            // After the type parameters of the trait and `Self`.
            of_method: applied[of_trait.map_or(0, |index| index + 1)..].to_vec(),
        }
    }
}

/// An item of an `impl` block that is for one type.
#[derive(Debug, Clone)]
pub(super) struct ImplItem {
    /// The module and the name of the function.
    pub(super) function: (String, String),
    /// `None` for an `impl` of the type itself.
    pub(super) of_trait: Option<TraitRef>,
    /// What the type parameters of the `impl` are.
    pub(super) params: BTreeMap<String, String>,
    /// Whether the bounds of the `impl` hold.
    pub(super) holds: bool,
    /// Whether the current module can use the trait.
    pub(super) is_seen: bool,
    pub(super) is_const: bool,
}
