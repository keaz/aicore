//! Which method a call runs when several have its name.
//!
//! A method is a function with the name `Type::method`. Two traits can both have
//! a method `show`, and two modules can implement one trait for `Vec[Int]` and
//! for `Vec[String]`, so a program can have several functions with one such name.
//! The checker chooses one and records its symbol; the passes after it do not
//! search by name.
//!
//! A method that an `impl` inherits from the default body in the trait is a method
//! like the others here (`ir_builder::default_methods`).

use super::associated::ImplItem;
use super::impl_match::ImplHead;
use super::supertraits::TraitRef;
use super::*;
use crate::type_names::{without_generated, written};

/// The module of the traits that a `for` loop uses.
pub(super) const ITERATOR_MODULE: &str = "std.iterator";

/// A method of an `impl` block.
#[derive(Debug)]
pub(super) struct ImplMethod {
    /// The module of the `impl`.
    module: String,
    /// The name of the function. It is another one than `Type::method` when the
    /// module has several methods with that name (`ir_builder::method_names`).
    function: String,
    /// `None` for an inherent method.
    trait_name: Option<String>,
    /// The index of the `impl` in the program.
    item: usize,
}

/// The name in the table of methods for `method` of an `impl[T] Trait[T]`, which is
/// for types with all names.
fn name_of_blanket_method(method: &str) -> String {
    format!("::{method}")
}

/// The method that a call or a function value names.
#[derive(Debug)]
pub(super) struct MethodChoice {
    /// The module of its `impl` and the name of the function. Without a choice,
    /// what offers the method.
    pub(super) function: Result<(String, String), Vec<Offer>>,
    /// The current module sees no trait with the method, or no `impl` is for the
    /// type of the receiver. What else has the name goes first, such as a
    /// function of `std.vec`.
    pub(super) is_last: bool,
    /// The trait that has the method too, when the chosen one is an inherent method
    /// whose bounds the receiver does not satisfy.
    hides: Option<String>,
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
    fn of(method: &ImplMethod) -> Self {
        Self {
            function: Ok((method.module.clone(), method.function.clone())),
            is_last: false,
            hides: None,
        }
    }

    fn last(self) -> Self {
        Self {
            is_last: true,
            ..self
        }
    }
}

/// The methods of the `impl` blocks that implement one method of a trait.
#[derive(Debug, Clone, Default)]
pub struct MethodImpls {
    impls: BTreeMap<Vec<String>, ir::SymbolId>,
    /// Those of an `impl` with type parameters, such as `impl[A] Show[Pair[A]]`.
    generic: Vec<GenericImpl>,
}

#[derive(Debug, Clone)]
struct GenericImpl {
    types: Vec<String>,
    /// The type parameters of the `impl`, and all of the method in their order.
    params: BTreeSet<String>,
    generics: Vec<String>,
    method: ir::SymbolId,
    /// The `impl` in the program, and the others that are the right one where both
    /// fit, because a bound of this one never holds there.
    item: usize,
    gives_way_to: Vec<usize>,
}

impl MethodImpls {
    /// The method for the type arguments `types` of the trait, as [`impl_type_key`]
    /// writes them.
    pub fn find(&self, types: &[String]) -> Option<ir::SymbolId> {
        self.find_with_types(types).map(|(method, _)| method)
    }

    /// Like `find`, with the type arguments of the method. A type parameter that only
    /// the method itself has is `<?>`.
    pub fn find_with_types(&self, types: &[String]) -> Option<(ir::SymbolId, Vec<String>)> {
        if let Some(method) = self.impls.get(types) {
            return Some((*method, Vec::new()));
        }
        let fits = self.generic.iter().filter_map(|it| {
            let mut found = BTreeMap::new();
            let mut pairs = it.types.iter().zip(types);
            let is_for = it.types.len() == types.len()
                && pairs.all(|(pattern, ty)| matches_type(pattern, ty, &it.params, &mut found));
            is_for.then_some((it, found))
        });
        let fits: Vec<_> = fits.collect();
        let is_right = |it: &GenericImpl| {
            let mut others = fits.iter().map(|(other, _)| other.item);
            !others.any(|other| it.gives_way_to.contains(&other))
        };
        let (it, found) = fits.iter().find(|(it, _)| is_right(it))?;
        let unknown = || "<?>".to_string();
        let args = it.generics.iter();
        let args = args.map(|name| found.get(name).cloned().unwrap_or_else(unknown));
        Some((it.method, args.collect()))
    }

    /// The methods of all `impl` blocks.
    pub fn symbols(&self) -> impl Iterator<Item = ir::SymbolId> + '_ {
        let generic = self.generic.iter().map(|it| it.method);
        self.impls.values().copied().chain(generic)
    }
}

/// What the type parameters `generics` of an `impl` for `target` are when it is for
/// `ty`, which [`impl_type_key`] wrote. `None` when it is for another type.
pub(crate) fn types_of_impl(
    target: &str,
    generics: &[ir::GenericParam],
    ty: &str,
) -> Option<Vec<String>> {
    let mut found = BTreeMap::new();
    let params = generic_names(generics);
    matches_type(&impl_type_key(target), ty, &params, &mut found).then_some(())?;
    generics.iter().map(|it| found.remove(&it.name)).collect()
}

/// Whether `ty` is `pattern` with a type for each name in `params`.
pub(crate) fn matches_type(
    pattern: &str,
    ty: &str,
    params: &BTreeSet<String>,
    found: &mut BTreeMap<String, String>,
) -> bool {
    // A type parameter is no result with effects: `Fn() -> R` is a pure function.
    if params.contains(pattern) && crate::fn_effects::split_result(ty).1.is_empty() {
        let known = found.entry(pattern.to_string());
        return known.or_insert_with(|| ty.to_string()) == ty;
    }
    let (Some(patterns), Some(args)) = (extract_generic_args(pattern), extract_generic_args(ty))
    else {
        return pattern == ty;
    };
    base_type_name(pattern) == base_type_name(ty)
        && patterns.len() == args.len()
        && (patterns.iter().zip(&args))
            .all(|(pattern, ty)| matches_type(pattern, ty, params, found))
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
            let head = self.impl_table.head(index);
            let is_blanket = head.is_some_and(ImplHead::is_blanket);
            for method in &def.methods {
                let name = match is_blanket {
                    true => name_of_blanket_method(method_name_key(&method.name)),
                    false => without_generated(&method.name),
                };
                methods.entry(name).or_default().push(ImplMethod {
                    module: module.clone(),
                    function: method.name.clone(),
                    trait_name: (!def.is_inherent).then(|| def.trait_name.clone()),
                    item: index,
                });
            }
        }
        methods
    }

    /// The functions and constants `member` of the `impl` blocks whose heads are for
    /// the type `ty`.
    pub(super) fn impl_items_for(&self, ty: &str, member: &str) -> Vec<ImplItem> {
        let own = format!("{}::{member}", Self::unqualified_name(base_type_name(ty)));
        let names = [own, name_of_blanket_method(member)];
        let methods = names.iter().filter_map(|name| self.impl_methods.get(name));
        let fits = methods.flatten().filter_map(|method| {
            let head = self.impl_for_type(method.item, ty)?;
            let function = (method.module.clone(), method.function.clone());
            let name = method.trait_name.as_ref();
            Some(ImplItem {
                is_const: self.module_functions.get(&function)?.is_const,
                function,
                of_trait: name.map(|name| TraitRef {
                    name: Self::unqualified_name(name).to_string(),
                    args: head.types,
                }),
                params: head.params,
                holds: head.holds,
                is_seen: self.sees_method(method),
            })
        });
        fits.collect()
    }

    /// See `ir::Program::trait_method_impls`.
    pub(super) fn collect_trait_method_impls(&self) -> ir::TraitMethodImpls {
        let traits = self.resolution.traits.values();
        let methods = traits.flat_map(|info| info.methods.values());
        let mut impls: ir::TraitMethodImpls = methods
            .map(|method| (method.symbol, MethodImpls::default()))
            .collect();
        for (item, found) in self.program.items.iter().enumerate() {
            let ir::Item::Impl(def) = found else {
                continue;
            };
            let info = self.lookup_trait_info(&def.trait_name).map(|(_, it)| it);
            let Some(info) = info.filter(|_| !def.is_inherent) else {
                continue;
            };
            let types = def.trait_args.iter().filter_map(|ty| self.types.get(ty));
            let types: Vec<_> = types
                .map(|ty| impl_type_key(&crate::fn_effects::erase(&self.normalize_type(ty))))
                .collect();
            let others = self.impl_table.of_trait(&def.trait_name);
            let others = others.map(|other| other.item);
            let gives_way_to: Vec<_> = others
                .filter(|other| self.impl_table.is_out(item, *other))
                .collect();
            for method in &def.methods {
                let declared = info.methods.get(method_name_key(&method.name));
                let Some(found) = declared.and_then(|it| impls.get_mut(&it.symbol)) else {
                    continue;
                };
                if def.generics.is_empty() {
                    found.impls.insert(types.clone(), method.symbol);
                } else {
                    found.generic.push(GenericImpl {
                        types: types.clone(),
                        params: generic_names(&def.generics),
                        generics: method.generics.iter().map(|it| it.name.clone()).collect(),
                        method: method.symbol,
                        item,
                        gives_way_to: gives_way_to.clone(),
                    });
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
    ///
    /// A type has the method of an `impl` with type parameters when it satisfies
    /// their bounds. An inherent method that the bounds refuse still hides the ones
    /// of traits, so that a new bound never makes a call run another method. The call
    /// reports the bound.
    pub(super) fn choose_method(
        &self,
        name: &str,
        receiver: Option<&str>,
        in_loop: bool,
    ) -> Option<MethodChoice> {
        let is_param = receiver.is_some_and(|ty| self.is_type_param(ty));
        let method_name = method_name_key(name);
        if is_param {
            // The bounds of a type parameter go before the `impl` blocks for all types.
            let bounds = receiver.map(|ty| self.find_trait_bound_methods(ty, method_name));
            if bounds.is_some_and(|bounds| !bounds.is_empty()) {
                return None;
            }
        }
        let own = self.impl_methods.get(name).filter(|_| !is_param);
        // `Tag::describe` without a value does not say that it is one of all types.
        let blanket = receiver.map(|_| name_of_blanket_method(method_name));
        let blanket = blanket.and_then(|name| self.impl_methods.get(&name));
        let all: Vec<_> = own.into_iter().chain(blanket).flatten().collect();
        let takes = |method: &&&ImplMethod| receiver.is_none_or(|ty| self.method_takes(method, ty));
        let mut found: Vec<_> = all.iter().filter(takes).copied().collect();
        if found.is_empty() {
            // The call reports the type of the receiver.
            let seen = all.iter().find(|method| self.sees_method(method));
            return seen
                .or(all.first())
                .map(|method| MethodChoice::of(method).last());
        }
        let holds = |method: &ImplMethod| receiver.is_none_or(|ty| self.bounds_hold(method, ty));
        let inherent = found.iter().filter(|method| method.trait_name.is_none());
        let mut inherent: Vec<_> = inherent.copied().collect();
        if !inherent.is_empty() {
            if inherent.iter().any(|method| holds(method)) {
                inherent.retain(|method| holds(method));
                return Some(self.choose_inherent(&inherent));
            }
            let mut of_traits = found.iter().filter(|method| holds(method));
            let hides = of_traits.find_map(|method| method.trait_name.clone());
            return Some(MethodChoice {
                hides,
                ..self.choose_inherent(&inherent)
            });
        }
        if !found.iter().any(|method| holds(method)) {
            // The call reports the bound.
            let seen = found.iter().find(|method| self.sees_method(method));
            return seen
                .or(found.first())
                .map(|method| MethodChoice::of(method).last());
        }
        found.retain(|method| holds(method));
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
        let blanket = name_of_blanket_method(method_name_key(name));
        let methods = [name, &blanket].into_iter();
        let mut methods = methods.filter_map(|it| self.impl_methods.get(it)).flatten();
        methods.any(|method| method.trait_name.is_none() || self.is_for_loops(method))
    }

    /// As for functions with equal names, a method of the current module goes
    /// before those of other modules.
    fn choose_inherent(&self, methods: &[&ImplMethod]) -> MethodChoice {
        let is_seen = |method: &&&ImplMethod| {
            let key = (method.module.clone(), method.function.clone());
            let info = self.resolution.module_function_infos.get(&key);
            self.module_is_imported_in_current_scope(&key.0)
                && info.is_none_or(|info| self.function_is_accessible_from_current(&key.0, info))
        };
        let seen: Vec<_> = methods.iter().filter(is_seen).copied().collect();
        let methods = match seen.is_empty() {
            true => methods.to_vec(),
            false => seen,
        };
        let modules = methods.iter().map(|method| method.module.clone()).collect();
        let modules = self.prefer_local_callable_modules(modules);
        let methods = methods.iter().filter(|it| modules.contains(&it.module));
        let methods: Vec<_> = methods.collect();
        if let [method] = methods[..] {
            return MethodChoice::of(method);
        }
        MethodChoice {
            function: Err(methods.iter().map(|it| self.offer_of(it)).collect()),
            is_last: false,
            hides: None,
        }
    }

    /// The method when there is one. A method of a trait hides the one with its name
    /// in a supertrait of the trait.
    fn only_offer(&self, methods: &[&ImplMethod], other: Option<Offer>) -> MethodChoice {
        let traits: Vec<_> = methods
            .iter()
            .filter_map(|it| it.trait_name.clone())
            .collect();
        let is_hidden = |name: &str| traits.iter().any(|it| self.has_supertrait(it, name));
        let methods: Vec<_> = (methods.iter())
            .filter(|it| !it.trait_name.as_deref().is_some_and(is_hidden))
            .collect();
        let other = other.filter(|it| !matches!(it, Offer::Trait { name, .. } if is_hidden(name)));
        if let ([method], None) = (&methods[..], &other) {
            return MethodChoice::of(method);
        }
        let mut offers: Vec<_> = methods.iter().map(|method| self.offer_of(method)).collect();
        offers.extend(other);
        MethodChoice {
            function: Err(offers),
            is_last: false,
            hides: None,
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
        let core = CoreTrait::from_method(method).filter(|core| core.has_receiver())?;
        let is_written = impls.iter().any(|it| {
            let name = it.trait_name.as_deref();
            name.and_then(|name| self.core_trait_of(name)) == Some(core)
        });
        let is_offered = !is_written
            && self.core_trait_of(core.name()) == Some(core)
            && self.module_is_imported_in_current_scope(core.module())
            && !contains_unresolved_type(ty)
            && self.core_trait_failure(core, ty).is_none();
        is_offered.then(|| Offer::Trait {
            module: core.module().to_string(),
            name: core.name().to_string(),
            is_bound: true,
        })
    }

    /// Whether the bounds of the `impl` with the method hold for `receiver`.
    fn bounds_hold(&self, method: &ImplMethod, receiver: &str) -> bool {
        let missing = self.missing_bound_of_impl(method.item, receiver);
        !matches!(missing, Some(Some(_)))
    }

    /// Whether the method has a first parameter for `receiver`.
    fn method_takes(&self, method: &ImplMethod, receiver: &str) -> bool {
        let key = (method.module.clone(), method.function.clone());
        let Some(sig) = self.module_functions.get(&key) else {
            return true;
        };
        let Some(param) = sig.params.first() else {
            return true;
        };
        let param = self.normalize_declared(param);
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

    /// The paths that name one of the functions `name` (`Type::member`), and whether
    /// they are constants. `None` when a value can say which one it is, as the receiver
    /// of a method.
    fn forms_without_receiver(&self, name: &str) -> Option<(Vec<String>, bool)> {
        let member = method_name_key(name);
        let mut forms = Vec::new();
        let mut is_const = false;
        for method in self.impl_methods.get(name)? {
            let function = (method.module.clone(), method.function.clone());
            let sig = self.module_functions.get(&function)?;
            if sig.param_names.first().is_some_and(|it| it == "self") {
                return None;
            }
            is_const |= sig.is_const;
            if let ir::Item::Impl(def) = &self.program.items[method.item] {
                let args = def.trait_args.iter().filter_map(|ty| self.types.get(ty));
                let of = TraitRef {
                    name: def.trait_name.clone(),
                    args: args.cloned().collect(),
                };
                forms.extend((!def.is_inherent).then(|| of.form_of_member(member)));
            }
        }
        Some((forms, is_const))
    }

    /// `E2104` for a method that several `impl` blocks have.
    pub(super) fn report_ambiguous_method(
        &mut self,
        name: &str,
        offers: &[Offer],
        span: crate::span::Span,
    ) {
        let (ty, method) = name.rsplit_once("::").unwrap_or(("", name));
        if let Some((forms, is_const)) = self.forms_without_receiver(name) {
            let traits: BTreeSet<_> = offers
                .iter()
                .filter_map(|offer| match offer {
                    Offer::Trait { name, .. } => Some(name.clone()),
                    Offer::Inherent(_) => None,
                })
                .collect();
            let traits: Vec<_> = traits.into_iter().collect();
            self.report_two_traits(name, &traits, &forms, is_const, span);
            return;
        }
        let mut shown: Vec<_> = offers
            .iter()
            .map(|offer| match offer {
                Offer::Trait { module, name, .. } if module == ROOT_MODULE => {
                    format!("trait '{}'", written(name))
                }
                Offer::Trait { module, name, .. } => format!("trait '{module}.{}'", written(name)),
                Offer::Inherent(module) => format!("an `impl {ty}` in module '{module}'"),
            })
            .collect();
        shown.sort();
        let is_one_trait = offers.iter().all(|offer| offer == &offers[0]);
        let bound = offers.iter().find_map(|offer| match offer {
            Offer::Trait { name, is_bound, .. } => is_bound.then_some(name),
            Offer::Inherent(_) => None,
        });
        let is_one_type = is_one_trait && matches!(offers[0], Offer::Inherent(_));
        let reason = match (is_one_trait, bound) {
            _ if is_one_type => format!("several `impl` blocks of '{ty}' have it"),
            (true, Some(_)) => format!(
                "{} is implemented for several types with this name",
                shown[0]
            ),
            (true, None) => format!("{} is implemented with several type arguments", shown[0]),
            (false, _) => format!("it comes from {}", shown.join(" and ")),
        };
        let message = format!("ambiguous method '{method}' of '{ty}': {reason}");
        let help = match (is_one_trait, bound) {
            _ if is_one_type => format!(
                "call the method on a value, `value.{method}(..)`, or give the methods different names"
            ),
            (true, Some(_)) => format!(
                "call the method on the value, `value.{method}(..)`, and give the value a type that names all its type arguments"
            ),
            (true, None) => match offers.first() {
                Some(Offer::Trait { name, .. }) => format!(
                    "a supertrait says which type arguments of '{}' to use: with `trait Wanted[T]: {}[T, ..];` and an `impl Wanted[{ty}];`, call `value.{method}(..)` in a function such as `fn {method}_of[T: Wanted](value: T)`",
                    written(name),
                    written(name)
                ),
                _ => String::new(),
            },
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

    /// `E2104` for a method that several bounds of the type parameter `param`, or
    /// several supertraits of the `dyn` type `param`, declare.
    pub(super) fn report_ambiguous_bounds(
        &mut self,
        param: &str,
        method: &str,
        traits: &[TraitRef],
        span: crate::span::Span,
    ) {
        let shown: Vec<_> = (traits.iter())
            .map(|it| format!("'{}'", it.shown()))
            .collect();
        let first = traits[0].shown();
        let is_dyn = parse_dyn_trait_name(param).is_some();
        let message = format!(
            "ambiguous method '{method}' of '{param}': the {} {} declare it",
            if is_dyn { "supertraits" } else { "bounds" },
            shown.join(" and ")
        );
        let is_object = |it: &&TraitRef| {
            let info = self.resolution.traits.get(&it.name);
            info.is_some_and(|info| info.generics.is_empty())
        };
        let help = match traits[0].args.len() {
            _ if is_dyn => match traits.iter().find(is_object) {
                Some(object) => format!(
                    "convert the value to one of them first, such as `let value: dyn {} = ..;`, and call `value.{method}(..)`",
                    object.name
                ),
                None => format!(
                    "declare `{method}` in the trait itself, which hides the methods of its supertraits"
                ),
            },
            1 => format!(
                "pass the value to a function with one of the bounds, such as `fn {method}_of[T: {first}](value: T)`, and call `value.{method}(..)` there"
            ),
            // A bound has no place for the other type arguments.
            _ => format!(
                "pass the value to a function whose bound is a trait with only one of them, such as `trait Only[{param}]: {first};`, and call `value.{method}(..)` there"
            ),
        };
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
        (base, base_ty): (&ir::Expr, String),
        field: &str,
        args: &[ir::Expr],
        call_expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        let key = match choice.function {
            Ok(key) => key,
            Err(offers) => {
                self.report_ambiguous_method(&name, &offers, call_expr.span);
                return "<?>".to_string();
            }
        };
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
        self.chosen_methods
            .insert(call_expr.node, (module, name.clone()));
        let mut call_args = Vec::with_capacity(args.len() + 1);
        call_args.push(base.clone());
        call_args.extend(args.iter().cloned());
        let synthetic = ir::Expr {
            node: call_expr.node,
            kind: ir::ExprKind::Call {
                is_path: false,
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
        // The receiver has its type already. Each more check would double the time for a
        // chain of calls such as `x.a().b().c()`. A type that is open can get its rest from
        // the parameter.
        let is_known =
            !matches!(base.kind, ir::ExprKind::Var(_)) && !contains_unresolved_type(&base_ty);
        let receiver = is_known.then_some((base.node, base_ty));
        let outer = std::mem::replace(&mut self.receiver, receiver);
        let before = self.diagnostics.len();
        let ty = self.check_expr_with_expected(
            &synthetic,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
            expected_ty,
        );
        self.receiver = outer;
        if let Some(hidden) = choice.hides {
            let of_call = self.diagnostics[before..].iter_mut();
            let bounds = of_call.filter(|it| {
                it.code == "E1258" && it.spans.iter().any(|at| at.start == call_expr.span.start)
            });
            for error in bounds {
                let hidden = written(&hidden);
                error.help.push(format!(
                    "the trait '{hidden}' has a method '{field}' for this type too: to run it, call `value.{field}(..)` in a function such as `fn {field}_of[T: {hidden}](value: T)`"
                ));
            }
        }
        ty
    }

    /// The module and the name of the method that the call `node` of `name` runs.
    /// The inner value is an error when several could be meant, which is reported.
    pub(super) fn called_impl_method(
        &mut self,
        node: ir::NodeId,
        name: &str,
        span: crate::span::Span,
    ) -> Option<Result<(String, String), ()>> {
        if let Some(function) = self.chosen_methods.remove(&node) {
            return Some(Ok(function));
        }
        let choice = self.choose_method(name, None, false)?;
        Some(choice.function.map_err(|offers| {
            self.report_ambiguous_method(name, &offers, span);
        }))
    }

    /// Prepares the check of `func`: a method that an `impl` inherits calls the
    /// function with the default body, whose module the `impl` need not import.
    /// Returns the trait of such a method.
    pub(super) fn enter_inherited_method(&mut self, func: &ir::Function) -> Option<String> {
        if func.default_method != ir::DefaultMethod::Inherited {
            return None;
        }
        let mut call = func.body.tail.as_deref()?;
        if let ir::ExprKind::Await { expr } = &call.kind {
            call = expr;
        }
        let ir::ExprKind::Call { callee, .. } = &call.kind else {
            return None;
        };
        if let ir::ExprKind::Var(name) = &callee.kind {
            let modules = self.resolution.function_modules.get(name);
            if let Some(module) = modules.and_then(|modules| modules.first()) {
                let function = (module.clone(), name.clone());
                self.chosen_methods.insert(call.node, function);
            }
        }
        self.impl_method_traits.get(&func.symbol).cloned()
    }

    /// Reports `E1342` for a default body of `drop` in the trait `Drop`.
    pub(super) fn refuse_default_drop(&mut self, def: &ir::TraitDef, method: &ir::Function) {
        let is_default = method.default_method.is_of_trait();
        if !is_default || !is_drop_of_trait(&def.name, &method.name) {
            return;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E1342",
                "`drop` of the trait `Drop` cannot have a default body",
                self.file,
                method.body.span,
            )
            .with_help(
                "`drop` ends a value of one type, so each `impl Drop[Type]` writes what that type needs; put work that types share into a function and call it from each `drop`",
            )
            .with_fix(SuggestedFix {
                message: "end the method with `;`".to_string(),
                replacement: Some(";".to_string()),
                start: Some(method.body.span.start),
                end: Some(method.body.span.end), confidence: Confidence::Certain, }),
        );
    }

    /// Reports `E4017` for each `requires` clause of `drop` in the trait `Drop` and in its
    /// `impl` blocks.
    pub(super) fn refuse_requires_of_drop(&mut self, program: &ir::Program, item: &ir::Item) {
        let (name, methods) = match item {
            ir::Item::Trait(def) => (&def.name, &def.methods),
            ir::Item::Impl(def) if !def.is_inherent => (&def.trait_name, &def.methods),
            _ => return,
        };
        for method in methods {
            if !is_drop_of_trait(name, &method.name) {
                continue;
            }
            let contracts = crate::contracts::TraitContracts::of(program);
            let with_clauses = contracts.of_trait_method(method.symbol).unwrap_or(method);
            for clause in with_clauses.requires_clauses() {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E4017",
                        "`drop` of the trait `Drop` cannot have a `requires` clause",
                        self.file,
                        clause.span,
                    )
                    .with_help(
                        "the owner of a value runs `drop` when the value ends, so no caller can fulfill the clause; test the condition in the body of `drop`, or write it as an `invariant` of the struct",
                    ),
                );
            }
        }
    }
}
