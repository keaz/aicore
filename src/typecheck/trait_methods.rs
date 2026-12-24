//! Which method a call runs when several have its name.
//!
//! A method is a function with the name `Type::method`. Two traits can both have
//! a method `show`, and two modules can implement one trait for `Vec[Int]` and
//! for `Vec[String]`, so a program can have several functions with one such name.
//! The checker chooses one and records its symbol; the passes after it do not
//! search by name.

use super::*;
use crate::core_traits;
use crate::type_names::written;

/// The module of the traits that a `for` loop uses.
const ITERATOR_MODULE: &str = "std.iterator";

/// A method of an `impl` block.
#[derive(Debug)]
pub(super) struct ImplMethod {
    /// The module of the `impl`. A module has one method with a name at most
    /// (`E1100`).
    module: String,
    /// `None` for an inherent method.
    trait_name: Option<String>,
}

/// The method that a call or a function value names.
#[derive(Debug)]
pub(super) struct MethodChoice {
    /// The module of its `impl`. Without a choice, what offers the method.
    pub(super) module: Result<String, Vec<Offer>>,
    /// The current module sees no trait with the method, or no `impl` is for the
    /// type of the receiver. What else has the name goes first, such as a
    /// function of `std.vec`.
    pub(super) is_last: bool,
}

/// A place that a method can come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Offer {
    Trait {
        module: String,
        name: String,
        /// Whether `T: Trait` can name it.
        is_bound: bool,
    },
    Inherent(String),
}

impl MethodChoice {
    fn of(module: &str) -> Self {
        Self {
            module: Ok(module.to_string()),
            is_last: false,
        }
    }

    fn last(self) -> Self {
        Self {
            is_last: true,
            ..self
        }
    }
}

impl Checker<'_> {
    /// The methods of all `impl` blocks by their name, `Type::method`.
    pub(super) fn collect_impl_methods(&self) -> BTreeMap<String, Vec<ImplMethod>> {
        let mut methods: BTreeMap<String, Vec<ImplMethod>> = BTreeMap::new();
        for (index, item) in self.program.items.iter().enumerate() {
            let ir::Item::Impl(def) = item else {
                continue;
            };
            let module = self.module_name_for_item(index);
            for method in &def.methods {
                methods
                    .entry(method.name.clone())
                    .or_default()
                    .push(ImplMethod {
                        module: module.clone(),
                        trait_name: (!def.is_inherent).then(|| def.trait_name.clone()),
                    });
            }
        }
        methods
    }

    /// See `ir::Program::trait_method_impls`.
    pub(super) fn collect_trait_method_impls(&self) -> ir::TraitMethodImpls {
        let traits = self.resolution.traits.values();
        let methods = traits.flat_map(|info| info.methods.values());
        let mut impls: ir::TraitMethodImpls = methods
            .map(|method| (method.symbol, BTreeMap::new()))
            .collect();
        for item in &self.program.items {
            let ir::Item::Impl(def) = item else {
                continue;
            };
            let Some((_, info)) = self.lookup_trait_info(&def.trait_name) else {
                continue;
            };
            // Only a trait with one type parameter can be a bound.
            let (false, [target]) = (def.is_inherent, &def.trait_args[..]) else {
                continue;
            };
            let Some(target) = self.types.get(target) else {
                continue;
            };
            let key = impl_type_key(&self.normalize_type(target));
            for method in &def.methods {
                let declared = info.methods.get(method_name_key(&method.name));
                if let Some(found) = declared.and_then(|it| impls.get_mut(&it.symbol)) {
                    found.insert(key.clone(), method.symbol);
                }
            }
        }
        impls
    }

    /// The method `name` (`Type::method`) for a receiver of the type `receiver`,
    /// or for one of any type when the code names the method by its path. `None`
    /// when no `impl` has it.
    ///
    /// An inherent method goes first. Then the traits that the current module
    /// sees decide. A `for` loop prefers the traits of `std.iterator`.
    pub(super) fn choose_method(
        &self,
        name: &str,
        receiver: Option<&str>,
        in_loop: bool,
    ) -> Option<MethodChoice> {
        let all = self.impl_methods.get(name)?;
        if receiver.is_some_and(|ty| self.type_params_in_scope.contains(ty)) {
            return None;
        }
        let takes = |method: &&ImplMethod| {
            receiver.is_none_or(|ty| self.method_takes(&method.module, name, ty))
        };
        let found: Vec<_> = all.iter().filter(takes).collect();
        if found.is_empty() {
            // The call reports the type of the receiver.
            let seen = all.iter().find(|method| self.sees_method(method));
            return seen
                .or(all.first())
                .map(|method| MethodChoice::of(&method.module).last());
        }
        let inherent = found.iter().filter(|method| method.trait_name.is_none());
        let inherent: Vec<_> = inherent.copied().collect();
        if !inherent.is_empty() {
            return Some(self.choose_inherent(name, &inherent));
        }
        if in_loop {
            let of_loops = found.iter().filter(|method| self.is_for_loops(method));
            let of_loops: Vec<_> = of_loops.copied().collect();
            if !of_loops.is_empty() {
                return Some(self.only_offer(&of_loops, None));
            }
        }
        let core = receiver.and_then(|ty| self.core_offer(method_name_key(name), ty, &found));
        let seen = found.iter().filter(|method| self.sees_method(method));
        let seen: Vec<_> = seen.copied().collect();
        Some(match seen.is_empty() {
            true => self.only_offer(&found, None).last(),
            false => self.only_offer(&seen, core),
        })
    }

    /// Whether a `for` loop calls the method `name` rather than using the value
    /// in another way.
    pub(super) fn has_loop_method(&self, name: &str) -> bool {
        let methods = self.impl_methods.get(name);
        methods.is_some_and(|methods| {
            let mut methods = methods.iter();
            methods.any(|method| method.trait_name.is_none() || self.is_for_loops(method))
        })
    }

    /// As for functions with equal names, a method of the current module goes
    /// before those of other modules.
    fn choose_inherent(&self, name: &str, methods: &[&ImplMethod]) -> MethodChoice {
        let is_seen = |module: &String| {
            let key = (module.clone(), name.to_string());
            let info = self.resolution.module_function_infos.get(&key);
            self.module_is_imported_in_current_scope(module)
                && info.is_none_or(|info| self.function_is_accessible_from_current(module, info))
        };
        let modules: Vec<_> = methods.iter().map(|method| method.module.clone()).collect();
        let seen: Vec<_> = modules.iter().filter(|it| is_seen(it)).cloned().collect();
        let modules = match seen.is_empty() {
            true => modules,
            false => seen,
        };
        let modules = self.prefer_local_callable_modules(modules);
        match modules.as_slice() {
            [module] => MethodChoice::of(module),
            _ => MethodChoice {
                module: Err(modules.into_iter().map(Offer::Inherent).collect()),
                is_last: false,
            },
        }
    }

    fn only_offer(&self, methods: &[&ImplMethod], other: Option<Offer>) -> MethodChoice {
        if let ([method], None) = (methods, &other) {
            return MethodChoice::of(&method.module);
        }
        let mut offers: Vec<_> = methods.iter().map(|method| self.offer_of(method)).collect();
        offers.extend(other);
        MethodChoice {
            module: Err(offers),
            is_last: false,
        }
    }

    fn offer_of(&self, method: &ImplMethod) -> Offer {
        let Some(name) = &method.trait_name else {
            return Offer::Inherent(method.module.clone());
        };
        let info = self.lookup_trait_info(name).map(|(_, info)| info);
        Offer::Trait {
            module: info
                .as_ref()
                .map_or(&method.module, |info| &info.module)
                .clone(),
            name: Self::unqualified_name(name).to_string(),
            is_bound: info.is_some_and(|info| info.generics.len() == 1),
        }
    }

    /// The core trait that gives `ty` the method `method` without an `impl`,
    /// such as `Eq` for a struct whose fields have `==`.
    fn core_offer(&self, method: &str, ty: &str, impls: &[&ImplMethod]) -> Option<Offer> {
        let core = CoreTrait::from_method(method)?;
        let is_written = impls.iter().any(|it| {
            let name = it.trait_name.as_deref();
            name.and_then(|name| self.core_trait_of(name)) == Some(core)
        });
        let is_offered = !is_written
            && self.core_trait_of(core.name()) == Some(core)
            && self.module_is_imported_in_current_scope(core_traits::MODULE)
            && !contains_unresolved_type(ty)
            && self.core_trait_failure(core, ty).is_none();
        is_offered.then(|| Offer::Trait {
            module: core_traits::MODULE.to_string(),
            name: core.name().to_string(),
            is_bound: true,
        })
    }

    /// Whether the method in `module` has a first parameter for `receiver`.
    fn method_takes(&self, module: &str, name: &str, receiver: &str) -> bool {
        let key = (module.to_string(), name.to_string());
        let Some(sig) = self.module_functions.get(&key) else {
            return true;
        };
        let Some(param) = sig.params.first() else {
            return true;
        };
        let param = self.normalize_type(param);
        let param = self.reference_target(&param).unwrap_or(param);
        let generics = sig.generic_params.iter().cloned().collect();
        infer_generic_bindings(&param, receiver, &generics, &mut BTreeMap::new())
    }

    /// Whether the current module can use the trait of the method: it declares
    /// the trait or the `impl`, or imports the module of a trait that is not
    /// private there.
    fn sees_method(&self, method: &ImplMethod) -> bool {
        if self.module_matches_current(&method.module) {
            return true;
        }
        let trait_info = method.trait_name.as_deref();
        let trait_info = trait_info.and_then(|name| self.lookup_trait_info(name));
        trait_info.is_some_and(|(_, info)| {
            self.module_matches_current(&info.module)
                || (self.module_is_imported_in_current_scope(&info.module)
                    && self.visibility_allows_cross_module_access(&info.module, info.visibility))
        })
    }

    fn is_for_loops(&self, method: &ImplMethod) -> bool {
        let trait_info = method.trait_name.as_deref();
        let trait_info = trait_info.and_then(|name| self.lookup_trait_info(name));
        trait_info.is_some_and(|(_, info)| info.module == ITERATOR_MODULE)
    }

    /// `E2104` for a method that several `impl` blocks have.
    pub(super) fn report_ambiguous_method(
        &mut self,
        name: &str,
        offers: &[Offer],
        span: crate::span::Span,
    ) {
        let (ty, method) = name.rsplit_once("::").unwrap_or(("", name));
        let mut shown: Vec<_> = offers
            .iter()
            .map(|offer| match offer {
                Offer::Trait { module, name, .. } => format!("trait '{module}.{}'", written(name)),
                Offer::Inherent(module) => format!("an `impl {ty}` in module '{module}'"),
            })
            .collect();
        shown.sort();
        let is_one_trait = offers.iter().all(|offer| offer == &offers[0]);
        let message = match is_one_trait {
            true => format!(
                "ambiguous method '{method}' of '{ty}': {} is implemented for several types with this name",
                shown[0]
            ),
            false => format!(
                "ambiguous method '{method}' of '{ty}': it comes from {}",
                shown.join(" and ")
            ),
        };
        let bound = offers.iter().find_map(|offer| match offer {
            Offer::Trait { name, is_bound, .. } => is_bound.then_some(name),
            Offer::Inherent(_) => None,
        });
        let help = match (is_one_trait, bound) {
            (true, _) => format!(
                "call the method on the value, `value.{method}(..)`, and give the value a type that names all its type arguments"
            ),
            (false, Some(bound)) => format!(
                "a bound says which trait to use: call `value.{method}(..)` in a function such as `fn {method}_of[T: {bound}](value: T)`; a module that imports only one of the traits needs no bound"
            ),
            (false, None) => {
                "call the method in a module that imports only one of them, or rename one of the methods"
                    .to_string()
            }
        };
        self.diagnostics
            .push(Diagnostic::error("E2104", message, self.file, span).with_help(help));
    }

    /// `E2104` for a method that several bounds of the type parameter `param`
    /// declare.
    pub(super) fn report_ambiguous_bounds(
        &mut self,
        param: &str,
        method: &str,
        traits: &[String],
        span: crate::span::Span,
    ) {
        let shown: Vec<_> = traits
            .iter()
            .map(|name| format!("'{}'", Self::unqualified_name(name)))
            .collect();
        let first = Self::unqualified_name(&traits[0]);
        let message = format!(
            "ambiguous method '{method}' of '{param}': the bounds {} declare it",
            shown.join(" and ")
        );
        let help = format!(
            "pass the value to a function with one of the bounds, such as `fn {method}_of[T: {first}](value: T)`, and call `value.{method}(..)` there"
        );
        self.diagnostics
            .push(Diagnostic::error("E2104", message, self.file, span).with_help(help));
    }

    /// `base.field(args)` as a call of the method `name` (`Type::field`), which
    /// `choice` describes.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_impl_method_call(
        &mut self,
        choice: MethodChoice,
        name: String,
        base: &ir::Expr,
        field: &str,
        args: &[ir::Expr],
        call_expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        let module = match choice.module {
            Ok(module) => module,
            Err(offers) => {
                self.report_ambiguous_method(&name, &offers, call_expr.span);
                return "<?>".to_string();
            }
        };
        let key = (module, name);
        if (self.module_functions.get(&key)).is_some_and(|sig| sig.mutable_receiver) {
            self.mutable_receiver_calls.insert(
                call_expr.node,
                MutableReceiverCall {
                    method: field.to_string(),
                    method_syntax: true,
                },
            );
        }
        let (module, name) = key;
        self.chosen_methods.insert(call_expr.node, module);
        let mut call_args = Vec::with_capacity(args.len() + 1);
        call_args.push(base.clone());
        call_args.extend(args.iter().cloned());
        let synthetic = ir::Expr {
            node: call_expr.node,
            kind: ir::ExprKind::Call {
                callee: Box::new(ir::Expr {
                    node: call_expr.node,
                    kind: ir::ExprKind::Var(name),
                    span: base.span,
                }),
                args: call_args,
                arg_names: Vec::new(),
                // `x.m::[A, B](..)` names all of `m`'s generic parameters.
                type_args: match &call_expr.kind {
                    ir::ExprKind::Call { type_args, .. } => type_args.clone(),
                    _ => Vec::new(),
                },
                symbol: None,
            },
            span: call_expr.span,
        };
        self.check_expr_with_expected(
            &synthetic,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
            expected_ty,
        )
    }

    /// The module of the method that the call `node` of `name` runs. The inner
    /// value is an error when several could be meant, which is reported.
    pub(super) fn module_of_called_method(
        &mut self,
        node: ir::NodeId,
        name: &str,
        span: crate::span::Span,
    ) -> Option<Result<String, ()>> {
        if let Some(module) = self.chosen_methods.remove(&node) {
            return Some(Ok(module));
        }
        let choice = self.choose_method(name, None, false)?;
        Some(choice.module.map_err(|offers| {
            self.report_ambiguous_method(name, &offers, span);
        }))
    }
}
