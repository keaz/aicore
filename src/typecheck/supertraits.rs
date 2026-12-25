//! Supertraits: `trait Solid[T]: Shape + Named`.
//!
//! A type can only implement `Solid` when it implements `Shape` and `Named`, so
//! everything with the bound `T: Solid` has their methods too. The bounds of the
//! first type parameter say the same: `trait Solid[T: Shape]`.
//!
//! A trait has its type arguments here, [`TraitRef`], because a supertrait can have
//! more of them than the type itself: `trait Meters[T]: Convert[T, Int]`.

use super::*;
use crate::projection;
use crate::type_names::{self, written};

const SELF_TYPE: &str = "Self";

pub(super) use crate::ir::TraitRef;

impl TraitRef {
    /// As the program writes the trait in a supertrait clause.
    pub(super) fn shown(&self) -> String {
        match &self.args[..] {
            [] | [_] => self.name.clone(),
            args => format!("{}[{}]", self.name, args.join(", ")),
        }
    }

    /// The path of its item `member` that says which type has the trait.
    pub(super) fn form_of_member(&self, member: &str) -> String {
        format!("{}::{member}::[{}]", self.name, self.args.join(", "))
    }
}

impl TraitInfo {
    /// The name of the type that has the trait, inside the declaration.
    pub(super) fn own_type(&self) -> &str {
        self.generics.first().map_or(SELF_TYPE, String::as_str)
    }
}

impl Checker<'_> {
    /// The trait `name` as the bound of `ty`. The types of its other type
    /// parameters are unknown.
    fn bound_ref(&self, name: &str, ty: &str) -> Option<TraitRef> {
        let (name, info) = self.lookup_trait_info(name)?;
        let others = info.generics.iter().skip(1).map(|_| "<?>".to_string());
        let args = std::iter::once(ty.to_string()).chain(others).collect();
        Some(TraitRef { name, args })
    }

    /// The traits that the declaration of `of` names as its supertraits. The ones
    /// that it names wrongly are left out; their errors are at the declaration.
    fn direct_supertraits(&self, of: &TraitRef) -> Vec<TraitRef> {
        let Some(info) = self.resolution.traits.get(&of.name) else {
            return Vec::new();
        };
        let Some(own) = of.args.first() else {
            return Vec::new();
        };
        let names = self.names_in_trait(of);
        let params: BTreeSet<_> = names.keys().cloned().collect();
        let mut found: Vec<TraitRef> = Vec::new();
        for supertrait in &info.supertraits {
            let Some(known) = self.resolution.traits.get(&supertrait.name) else {
                continue;
            };
            let args: Vec<_> = match &supertrait.args[..] {
                [] => vec![own.clone()],
                args => (args.iter())
                    .filter_map(|ty| self.types.get(ty))
                    .map(|ty| self.applied_type(&self.normalize_declared(ty), &names, &params))
                    .collect(),
            };
            let new = TraitRef {
                name: supertrait.name.clone(),
                args,
            };
            let is_right = new.args.len() == known.generics.len().max(1)
                && new.args.first() == Some(own)
                && !found.contains(&new);
            if is_right {
                found.push(new);
            }
        }
        found
    }

    /// The supertraits of `of`, also those that a supertrait has. Each one is there
    /// once, and the nearest are first.
    pub(super) fn supertraits_of(&self, of: &TraitRef) -> Vec<TraitRef> {
        let mut found: Vec<TraitRef> = Vec::new();
        // The names on the way to a trait end the search in a cycle, where the type
        // arguments could change without an end.
        let mut open = VecDeque::from([(of.clone(), vec![of.name.clone()])]);
        while let Some((next, way)) = open.pop_front() {
            for supertrait in self.direct_supertraits(&next) {
                if way.contains(&supertrait.name) || found.contains(&supertrait) {
                    continue;
                }
                let mut way = way.clone();
                way.push(supertrait.name.clone());
                found.push(supertrait.clone());
                open.push_back((supertrait, way));
            }
        }
        found
    }

    /// Whether each type with the trait `name` has the trait `supertrait` by the
    /// declaration of `name`.
    pub(super) fn has_supertrait(&self, name: &str, supertrait: &str) -> bool {
        let of = self.bound_ref(name, SELF_TYPE);
        of.is_some_and(|of| {
            let mut supertraits = self.supertraits_of(&of).into_iter();
            supertraits.any(|it| it.name == Self::unqualified_name(supertrait))
        })
    }

    /// `bounds` with the traits that they bring along and that a bound can name.
    pub(super) fn with_supertraits(&self, bounds: &[String]) -> Vec<String> {
        let mut all = bounds.to_vec();
        for bound in bounds {
            let of = self.bound_ref(bound, SELF_TYPE);
            for supertrait in of.iter().flat_map(|of| self.supertraits_of(of)) {
                if supertrait.args.len() == 1 && !all.contains(&supertrait.name) {
                    all.push(supertrait.name);
                }
            }
        }
        all
    }

    /// The traits that the type parameter `param` of `sig` has.
    pub(super) fn traits_of_param(&self, sig: Option<&FnSig>, param: &str) -> Vec<String> {
        let bounds = sig.and_then(|sig| sig.generic_bounds.get(param));
        bounds.map_or_else(Vec::new, |bounds| self.with_supertraits(bounds))
    }

    /// Finds `method_name` on the traits that bound the type parameter
    /// `receiver_ty` of the current function, and on their supertraits. A method
    /// hides the one with its name in a supertrait of its trait.
    pub(super) fn find_trait_bound_methods(
        &self,
        receiver_ty: &str,
        method_name: &str,
    ) -> Vec<TraitBoundMethod> {
        self.trait_methods_named(&self.bounds_of_param(receiver_ty), method_name)
    }

    /// The method `method_name` of the trait `name` with the type arguments `args`,
    /// when a bound of the type parameter `args[0]` promises this trait. A method of
    /// another trait does not hide it.
    pub(super) fn promised_method(
        &self,
        name: &str,
        args: &[String],
        method_name: &str,
    ) -> Option<TraitBoundMethod> {
        let wanted = TraitRef {
            name: name.to_string(),
            args: args.to_vec(),
        };
        let bounds = self.bounds_of_param(args.first()?);
        let is_promised = (bounds.iter()).any(|bound| self.supertraits_of(bound).contains(&wanted));
        self.trait_methods_named(is_promised.then_some(wanted).as_slice(), method_name)
            .pop()
    }

    /// The traits that bound the type parameter `receiver_ty` of the current
    /// function.
    fn bounds_of_param(&self, receiver_ty: &str) -> Vec<TraitRef> {
        // In a file with a `module` line the key is `module::name`, which
        // `self.functions` (bare names) does not hold.
        let current = self.current_function.as_ref();
        let current_sig = current.and_then(|current| self.fn_sig_for_key(current));
        let param = base_type_name(receiver_ty);
        // A method of an `impl` with an unknown name (`E1103`) has no signature.
        let bounds = match current_sig {
            Some(sig) if !projection::is_projection(receiver_ty) => {
                let bounds = sig.generic_bounds.get(param);
                Cow::Borrowed(bounds.map(Vec::as_slice).unwrap_or_default())
            }
            _ => self.bounds_in_scope(receiver_ty),
        };
        // Several type parameters are an error in a bound (`E1259`), but a default
        // body has all those of its trait.
        let is_default_body = (current.map(String::as_str)).is_some_and(type_names::is_generated);
        let mut traits: Vec<TraitRef> = Vec::new();
        for bound in bounds.iter() {
            let Some(mut bound) = self.bound_ref(bound, receiver_ty) else {
                continue;
            };
            if let Some(info) = self
                .resolution
                .traits
                .get(&bound.name)
                .filter(|_| is_default_body)
            {
                let others = info.generics.iter().skip(1).cloned();
                bound.args.splice(1.., others);
            }
            traits.push(bound);
        }
        traits
    }

    /// The methods `method_name` of `traits` and of their supertraits. A method hides
    /// the one with its name in a supertrait of its trait.
    pub(super) fn trait_methods_named(
        &self,
        traits: &[TraitRef],
        method_name: &str,
    ) -> Vec<TraitBoundMethod> {
        let mut declaring: Vec<TraitRef> = Vec::new();
        for of in traits {
            for found in self.supertraits_of(of).into_iter().chain([of.clone()]) {
                let info = self.resolution.traits.get(&found.name);
                let declares = info.is_some_and(|info| info.methods.contains_key(method_name));
                if declares && !declaring.contains(&found) {
                    declaring.push(found);
                }
            }
        }
        let hidden: Vec<_> = (declaring.iter())
            .flat_map(|it| self.supertraits_of(it))
            .collect();
        declaring.retain(|it| !hidden.contains(it));
        let as_method = |of: TraitRef| {
            let info = self.resolution.traits.get(&of.name)?;
            Some(TraitBoundMethod {
                method: info.methods.get(method_name)?.clone(),
                bindings: self.names_in_trait(&of),
                trait_generics: info.generics.clone(),
                of,
            })
        };
        declaring.into_iter().filter_map(as_method).collect()
    }

    /// What `Self` and the type parameters of the trait `of` stand for.
    fn names_in_trait(&self, of: &TraitRef) -> BTreeMap<String, String> {
        let generics = self
            .resolution
            .traits
            .get(&of.name)
            .map(|it| &it.generics[..]);
        let generics = generics.unwrap_or_default().iter().cloned();
        let own = of
            .args
            .first()
            .map(|ty| (SELF_TYPE.to_string(), ty.clone()));
        own.into_iter()
            .chain(generics.zip(of.args.iter().cloned()))
            .collect()
    }

    /// The type `ty` of a declaration with `names` in the place of its names.
    pub(super) fn type_with(&self, ty: &ir::TypeId, names: &BTreeMap<String, String>) -> String {
        let params = names.keys().cloned().collect();
        match self.types.get(ty) {
            Some(ty) => self.applied_type(ty, names, &params),
            None => "<?>".to_string(),
        }
    }

    /// The methods that a `dyn` value of the trait `name` needs, with what the names
    /// in their types stand for. `drop` runs without a call.
    pub(super) fn methods_of_dyn(
        &self,
        name: &str,
    ) -> Vec<(String, FunctionInfo, BTreeMap<String, String>)> {
        let own = TraitRef {
            name: name.to_string(),
            args: vec![SELF_TYPE.to_string()],
        };
        let supertraits = self.supertraits_of(&own);
        let mut methods = Vec::new();
        for of in std::iter::once(own).chain(supertraits) {
            let info = self.resolution.traits.get(&of.name);
            for (method, info) in info.into_iter().flat_map(|info| &info.methods) {
                if is_drop_of_trait(&of.name, method) {
                    continue;
                }
                let shown = match of.name == name {
                    true => format!("{name}.{method}"),
                    false => format!("{name}' with the supertrait method '{}.{method}", of.name),
                };
                methods.push((shown, info.clone(), self.names_in_trait(&of)));
            }
        }
        methods
    }

    /// See `ir::Program::dyn_supertraits`.
    pub(super) fn collect_dyn_supertraits(&self) -> BTreeMap<String, Vec<ir::TraitRef>> {
        let traits = self.resolution.traits.iter();
        let object_traits = traits.filter(|(_, info)| info.generics.is_empty());
        object_traits
            .map(|(name, _)| {
                let own = TraitRef {
                    name: name.clone(),
                    args: vec![SELF_TYPE.to_string()],
                };
                (name.clone(), self.supertraits_of(&own))
            })
            .filter(|(_, supertraits)| !supertraits.is_empty())
            .collect()
    }

    /// Checks the supertraits of a declaration.
    pub(super) fn check_supertraits(&mut self, def: &ir::TraitDef) {
        let Some(info) = self.resolution.traits.get(&def.name).cloned() else {
            return;
        };
        // A second trait with the name is `E1100`.
        if info.symbol != def.symbol {
            return;
        }
        self.enter_scope_of_trait(def, &[]);
        self.check_declared_item_bounds(&def.generics);
        let own = info.own_type();
        let bounds = def.generics.first().into_iter().flat_map(|it| &it.bounds);
        let mut known: Vec<TraitRef> = bounds
            .map(|bound| TraitRef {
                name: bound.clone(),
                args: vec![own.to_string()],
            })
            .collect();
        for supertrait in &def.supertraits {
            if let Some(found) = self.check_supertrait(&info, def, supertrait) {
                if known.contains(&found) {
                    let shown = found.shown();
                    let message = format!("'{}' names its supertrait '{shown}' twice", def.name);
                    self.diagnostics.push(
                        Diagnostic::error("E1350", message, self.file, supertrait.span)
                            .with_help(format!("remove one '{shown}'")),
                    );
                }
                known.push(found);
            }
        }
        self.report_supertrait_cycle(def);
    }

    /// The trait that `written` names, or `None` with an error.
    fn check_supertrait(
        &mut self,
        info: &TraitInfo,
        def: &ir::TraitDef,
        supertrait: &crate::ast::Supertrait<ir::TypeId>,
    ) -> Option<TraitRef> {
        let span = supertrait.span;
        let name = &supertrait.name;
        if self.report_crate_hidden_trait(name, span) {
            return None;
        }
        let Some((params, types)) = (self.resolution.traits.get(name)).map(|it| {
            (
                it.generics.clone(),
                it.types.keys().cloned().collect::<Vec<_>>(),
            )
        }) else {
            let message = format!("unknown supertrait '{name}' of trait '{}'", def.name);
            let traits: Vec<_> = self
                .resolution
                .traits
                .keys()
                .map(|it| written(it))
                .collect();
            let traits = traits.iter().map(|it| &**it);
            let close = crate::suggest::closest_name(Self::unqualified_name(name), traits);
            let help = match close {
                Some(close) => format!("did you mean '{close}'?"),
                None => "declare the trait, or import the module that has it".to_string(),
            };
            let error = Diagnostic::error("E1259", message, self.file, span).with_help(help);
            self.diagnostics.push(error);
            return None;
        };
        let own = info.own_type();
        let args: Vec<_> = (supertrait.args.iter())
            .map(|ty| {
                self.types
                    .get(ty)
                    .cloned()
                    .unwrap_or_else(|| "<?>".to_string())
            })
            .collect();
        let before = self.diagnostics.len();
        for ty in &args {
            self.check_written_type(ty, span);
            self.refuse_reference_argument(ty, span);
        }
        if self.diagnostics.len() > before {
            return None;
        }
        let expected = params.len().max(1);
        let example = || {
            let others = params.iter().skip(1).map(|it| format!(", {it}"));
            format!("{name}[{own}{}]", others.collect::<String>())
        };
        if args.len() != expected && !(args.is_empty() && expected == 1) {
            let message = format!(
                "supertrait '{name}' takes {expected} type argument{}, found {}",
                if expected == 1 { "" } else { "s" },
                args.len()
            );
            let help = match expected {
                1 if !types.is_empty() && args.len() > 1 => {
                    let types: Vec<_> = types.iter().map(|it| format!("{it} = ..")).collect();
                    let types = types.join(", ");
                    format!(
                        "write a bound that says what its types are: `trait {}[{own}: {name}[{types}]]`",
                        def.name
                    )
                }
                1 => format!("write `{name}`: '{own}' is its type argument"),
                _ => format!(
                    "write all type arguments, `{}`, with '{own}' first and a type for each other one",
                    example()
                ),
            };
            let error = Diagnostic::error("E1350", message, self.file, span).with_help(help);
            self.diagnostics.push(error);
            return None;
        }
        let mut args: Vec<_> = args.iter().map(|ty| self.normalize_type(ty)).collect();
        match args.first_mut() {
            None => args.push(own.to_string()),
            Some(first) if first == own || first == SELF_TYPE => *first = own.to_string(),
            Some(first) => {
                let message = format!(
                    "supertrait '{name}' is for '{first}', not for the type that implements '{}'",
                    def.name
                );
                let error = Diagnostic::error("E1350", message, self.file, span).with_help(
                    format!("the first type argument is '{own}' itself: `{}`", example()),
                );
                self.diagnostics.push(error);
                return None;
            }
        }
        Some(TraitRef {
            name: name.clone(),
            args,
        })
    }

    /// Reports a cycle of supertraits at the first trait of the program in it.
    fn report_supertrait_cycle(&mut self, def: &ir::TraitDef) {
        let Some(cycle) = self.supertrait_cycle(&def.name) else {
            return;
        };
        let symbol = |name: &String| self.resolution.traits.get(name).map(|it| it.symbol);
        if cycle.iter().filter_map(symbol).min() != Some(def.symbol) {
            return;
        }
        let next = cycle.get(1).unwrap_or(&def.name);
        let written_here = def.supertraits.iter().find(|it| it.name == *next);
        let span = written_here.map_or(def.span, |it| it.span);
        let shown: Vec<_> = (cycle.iter().chain([&def.name]))
            .map(|name| format!("'{name}'"))
            .collect();
        let message = match cycle.len() {
            1 => format!("trait {} is its own supertrait", shown[0]),
            _ => format!("the supertraits form a cycle: {}", shown.join(" needs ")),
        };
        let help = match cycle.len() {
            1 => format!("remove {} from its supertraits", shown[0]),
            _ => "remove one of them, or put the methods that both need into a third trait"
                .to_string(),
        };
        self.diagnostics
            .push(Diagnostic::error("E1350", message, self.file, span).with_help(help));
    }

    /// The traits on a shortest way from `name` to itself, without its end.
    fn supertrait_cycle(&self, name: &str) -> Option<Vec<String>> {
        let mut open = VecDeque::from([vec![name.to_string()]]);
        let mut seen = BTreeSet::new();
        while let Some(way) = open.pop_front() {
            let info = self.resolution.traits.get(way.last()?);
            for next in info.into_iter().flat_map(|it| &it.supertraits) {
                if next.name == name {
                    return Some(way);
                }
                if seen.insert(&next.name) {
                    let mut way = way.clone();
                    way.push(next.name.clone());
                    open.push_back(way);
                }
            }
        }
        None
    }

    /// Reports what the trait of `def` asks of its type arguments and what they do
    /// not have: `E1349` for a supertrait, `E1258` for a bound of another type
    /// parameter. The type parameters of `def` are in scope.
    pub(super) fn check_impl_supertraits(&mut self, def: &ir::ImplDef) {
        let Some(info) = self.resolution.traits.get(&def.trait_name).cloned() else {
            return;
        };
        let args: Vec<_> = (def.trait_args.iter())
            .filter_map(|ty| self.types.get(ty))
            .map(|ty| self.normalize_type(ty))
            .collect();
        // Another number of them is `E1104`.
        if args.len() != info.generics.len().max(1) {
            return;
        }
        let own = TraitRef {
            name: def.trait_name.clone(),
            args,
        };
        for supertrait in self.direct_supertraits(&own) {
            if !self.is_implemented(&supertrait) {
                self.report_missing_supertrait(&own, &supertrait, def.span);
            }
        }
        let others = info
            .generics
            .iter()
            .zip(&info.generic_bounds)
            .zip(&own.args);
        for ((param, bounds), ty) in others.skip(1) {
            for bound in bounds {
                let is_known = self.resolution.traits.contains_key(bound);
                if !is_known || self.type_satisfies_trait_bound(bound, ty) {
                    continue;
                }
                let message =
                    format!("type '{ty}' does not satisfy trait bound '{param}: {bound}'");
                let reason = self.missing_trait_help(bound, ty);
                let help = reason.unwrap_or_else(|| self.how_to_satisfy(bound, ty));
                let error = Diagnostic::error("E1258", message, self.file, def.span);
                self.diagnostics.push(error.with_help(help));
            }
        }
        if !info.item_bounds.is_empty() {
            let names = info.generics.iter().cloned();
            let bindings = names.zip(own.args.iter().cloned()).collect();
            let items = item_bounds_text(&info.item_bounds, &self.types);
            self.check_item_bounds(&items, &bindings, def.span);
        }
    }

    /// Why `ty` does not have a trait with rules of its own, such as `Eq` or `Send`.
    pub(super) fn missing_trait_help(&self, name: &str, ty: &str) -> Option<String> {
        (self.marker_trait_failure_reason(name, ty)).or_else(|| self.core_bound_failure(name, ty))
    }

    fn report_missing_supertrait(
        &mut self,
        own: &TraitRef,
        missing: &TraitRef,
        span: crate::span::Span,
    ) {
        let ty = &own.args[0];
        let message = format!(
            "'{ty}' does not implement '{}', a supertrait of '{}'",
            missing.shown(),
            own.name
        );
        let info = self.resolution.traits.get(&missing.name);
        let is_seen = info.is_none_or(|info| {
            self.module_matches_current(&info.module)
                || self.visibility_allows_cross_module_access(&info.module, info.visibility)
        });
        let help = match self.missing_trait_help(&missing.name, ty) {
            Some(reason) => reason,
            None if !is_seen => format!(
                "'{}' is private in module '{}', so only that module can implement '{}'",
                missing.name,
                info.map_or(ROOT_MODULE, |info| &info.module),
                own.name
            ),
            None => {
                let is_single = missing.args.len() == 1;
                let of_block = is_single.then(|| self.help_for_unmet_impl(&missing.name, ty));
                let own = || self.impl_to_write(&missing.name, &missing.args);
                of_block
                    .flatten()
                    .unwrap_or_else(|| format!("add {}", own()))
            }
        };
        self.diagnostics
            .push(Diagnostic::error("E1349", message, self.file, span).with_help(help));
    }

    /// Whether the first type argument of `wanted` has the trait: by an `impl`, also
    /// one for a type with type parameters, by the bounds of a type parameter in
    /// scope, or by the rules of a trait of `std`.
    pub(super) fn is_implemented(&self, wanted: &TraitRef) -> bool {
        self.has_trait(&wanted.name, &wanted.args) || self.is_given_by_bounds(wanted)
    }

    /// Whether the bounds in scope give the first type argument of `wanted` the trait.
    pub(super) fn is_given_by_bounds(&self, wanted: &TraitRef) -> bool {
        let ty = &wanted.args[0];
        self.is_type_param(ty)
            && (self.bounds_in_scope(ty).iter())
                .filter_map(|bound| self.bound_ref(bound, ty))
                .any(|bound| bound == *wanted || self.supertraits_of(&bound).contains(wanted))
    }
}
