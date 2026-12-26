//! Associated types in the checker: what `T::Item` is where the code uses it.
//!
//! The text `IteratorǃItem[Counter]` (see [`crate::projection`]) becomes `Int` as soon
//! as an `impl` says so. That happens in [`Checker::normalize_type`], so two types are
//! equal when their normal forms are. For a type parameter `T` with the bound
//! `Iterator` the text stays, and it is then a type like a type parameter: it equals
//! only itself, and its bounds say what it can do. They are the ones in the trait
//! (`type Item: Show;`) and those of the `where` clause.
//!
//! A bound `I: Iterator[Item = Int]` says what the type is. For a call, the type of the
//! argument decides `I`, and that decides the type parameters in `Item = U`.

use super::impl_match::Holds;
use super::supertraits::TraitRef;
use super::*;
use crate::ast::ItemBound;
use crate::projection::{self, Projections, TypeOfImpl, MAX_STEPS, MAX_TEXT};

impl Checker<'_> {
    /// The associated types of all `impl` blocks.
    pub(super) fn collect_projections(&self) -> Projections {
        let mut found = Projections::default();
        let types = self.program.items.iter().filter_map(|item| match item {
            ir::Item::Struct(def) => Some(&def.name),
            ir::Item::Enum(def) => Some(&def.name),
            _ => None,
        });
        types.for_each(|name| found.declare(name));
        for (item, def) in self.program.items.iter().enumerate() {
            let ir::Item::Impl(def) = def else {
                continue;
            };
            if def.types.is_empty() || def.is_inherent {
                continue;
            }
            let head = def.trait_args.iter().filter_map(|ty| self.types.get(ty));
            let head: Vec<_> = head
                .map(|ty| core_traits::impl_type_key(&self.normalize_type(ty)))
                .collect();
            let others = self.impl_table.of_trait(&def.trait_name);
            let others = others.map(|other| other.item);
            let gives_way_to: Vec<_> = others
                .filter(|other| self.impl_table.is_out(item, *other))
                .collect();
            for ty in &def.types {
                let text = ty.ty.as_ref().and_then(|ty| self.types.get(ty));
                let Some(text) = text else {
                    continue;
                };
                let ty_of_impl = TypeOfImpl {
                    head: head.clone(),
                    params: generic_names(&def.generics),
                    ty: text.clone(),
                    item,
                    gives_way_to: gives_way_to.clone(),
                };
                found.insert(
                    Self::unqualified_name(&def.trait_name),
                    &ty.name,
                    ty_of_impl,
                );
            }
        }
        found
    }

    /// Reports each associated type of an `impl` that needs itself (`E1347`). Nothing
    /// says what it is.
    pub(super) fn report_endless_types(&mut self) {
        let mut endless = Vec::new();
        for (index, item) in self.program.items.iter().enumerate() {
            let ir::Item::Impl(def) = item else {
                continue;
            };
            for ty in &def.types {
                let text = ty.ty.map(|ty| self.type_text(ty)).unwrap_or_default();
                if projection::has_projection(&text) {
                    self.enter_type_params(&def.generics);
                    self.normalize_type(&text);
                }
                if self.endless_type.take().is_some() {
                    endless.push((index, ty.name.clone(), ty.span));
                }
            }
        }
        self.enter_type_params(&[]);
        for (index, name, span) in &endless {
            self.activate_item_file(*index);
            let message = format!("the type '{name}' needs itself, so nothing says what it is");
            let help = "write a type that does not lead back to this one";
            self.diagnostics
                .push(Diagnostic::error("E1347", message, self.file, *span).with_help(help));
        }
        self.has_endless_types = !endless.is_empty();
    }

    /// Writes the types of declarations with what the `impl` blocks say about them, so
    /// that `Counter::Item` is `Int` everywhere. A type whose `impl` has a bound on a
    /// type parameter stays, because the bounds are known only where it is used.
    pub(super) fn resolve_declared_types(&mut self) {
        let mut params = BTreeSet::new();
        for item in &self.program.items {
            let generics = match item {
                ir::Item::Struct(def) => &def.generics[..],
                ir::Item::Enum(def) => &def.generics,
                ir::Item::Trait(def) => &def.generics,
                ir::Item::Impl(def) => &def.generics,
                ir::Item::Function(_) | ir::Item::Effect(_) => &[],
            };
            let of_functions = item.functions().iter().flat_map(|func| &func.generics);
            let generics = generics.iter().chain(of_functions);
            params.extend(generics.map(|it| it.name.clone()));
        }
        params.retain(|name| !self.projections.is_declared(name));
        params.insert("Self".to_string());
        self.type_params_in_scope = params;
        let resolved = |ty: &String| {
            let new = self.normalize_type(ty);
            (new != *ty && !contains_unresolved_type(&new)).then_some(new)
        };
        let is_open = |ty: &&String| projection::has_projection(ty);
        let new: BTreeMap<String, String> = (self.types.values().filter(is_open))
            .filter_map(|ty| Some((ty.clone(), resolved(ty)?)))
            .collect();
        self.type_params_in_scope = BTreeSet::new();
        let change = |ty: &mut String| {
            if let Some(new) = new.get(ty) {
                ty.clone_from(new);
            }
        };
        self.types.values_mut().for_each(change);
        let of_modules = self.module_functions.values_mut();
        for sig in self.functions.values_mut().chain(of_modules) {
            sig.params.iter_mut().chain([&mut sig.ret]).for_each(change);
        }
        let aliases = self.type_aliases.values_mut();
        aliases.for_each(|alias| change(&mut alias.target));
        self.normalized_types.borrow_mut().clear();
        let open = self
            .types
            .iter()
            .filter(|(_, ty)| self.has_impl_by_bounds(ty));
        self.open_types = open.map(|(id, _)| *id).collect();
    }

    /// Whether an `impl` can be the one for an associated type in `ty`, a type outside
    /// of its declaration, when a type parameter has the right bounds.
    fn has_impl_by_bounds(&self, ty: &str) -> bool {
        if !projection::has_projection(ty) {
            return false;
        }
        let of_this = projection::parts_of(ty).is_some_and(|(of, _, args)| {
            let is_param = |own: &String| {
                let is_plain = !own.contains('[');
                is_plain && !self.projections.is_declared(own) || projection::is_projection(own)
            };
            let mut heads = self.impl_table.of_trait(of);
            !args.first().is_some_and(is_param) || heads.any(|head| head.is_blanket())
        });
        let args = extract_generic_args(ty).unwrap_or_default();
        of_this || args.iter().any(|arg| self.has_impl_by_bounds(arg))
    }

    /// Writes the types of the program with what the bounds in scope say.
    fn resolve_types_in_scope(&mut self) {
        if self.type_params_in_scope.is_empty() || self.open_types.is_empty() {
            return;
        }
        // The types can be those of another declaration with the same names.
        let equal = std::mem::take(&mut self.equal_types_in_scope);
        for id in &self.open_types {
            let ty = self.type_text(*id);
            let new = self.normalize_type(&ty);
            if new != ty && !contains_unresolved_type(&new) {
                self.types_out_of_scope.push((*id, ty));
                self.types.insert(*id, new);
            }
        }
        self.equal_types_in_scope = equal;
    }

    /// The type of the associated type `name` for the normalized type arguments `args`
    /// of its trait. It stays as it is when only a bound gives it.
    pub(super) fn associated_type(&self, name: &str, args: Vec<String>) -> String {
        const UNKNOWN: &str = "<?>";
        let ty = format!("{name}[{}]", args.join(", "));
        let Some((trait_name, _)) = projection::parts_of_name(name) else {
            return ty;
        };
        if args.first().is_none_or(|own| own == UNKNOWN) {
            return UNKNOWN.to_string();
        }
        let next = match self.equal_types_in_scope.get(&ty) {
            Some(known) => known.clone(),
            None => {
                let of = TraitRef {
                    name: trait_name.to_string(),
                    args,
                };
                if self.is_given_by_bounds(&of) || !self.has_trait(&of.name, &of.args) {
                    return ty;
                }
                let is_open = of.args.iter().any(|arg| contains_unresolved_type(arg));
                // What is still open can decide between the `impl` blocks.
                if is_open && self.count_impls(&of.name, &of.args) != 1 {
                    return UNKNOWN.to_string();
                }
                match self.projections.find(name, &of.args) {
                    Some(found) => found,
                    // `E1345` reports an `impl` that does not say it.
                    None => return UNKNOWN.to_string(),
                }
            }
        };
        let steps = self.projection_steps.get();
        if steps >= MAX_STEPS || next.len() > MAX_TEXT {
            self.endless_type.borrow_mut().get_or_insert(ty);
            return UNKNOWN.to_string();
        }
        self.projection_steps.set(steps + 1);
        let found = self.expanded_type(&next);
        self.projection_steps.set(steps);
        found
    }

    /// Reports a type of the item with the span `span` that has no end (`E1347`).
    pub(super) fn report_endless_use(&mut self, span: crate::span::Span) {
        self.stop_at_too_large_type(span);
        let Some(ty) = self.endless_type.take().filter(|_| !self.has_endless_types) else {
            return;
        };
        let message = format!("the type '{ty}' needs itself, so nothing says what it is");
        let help = "look at the bounds and at the `impl` blocks that lead back to it";
        self.diagnostics
            .push(Diagnostic::error("E1347", message, self.file, span).with_help(help));
    }

    /// Whether `ty`, a normalized type, stands for any type here: a type parameter in
    /// scope or an associated type of one.
    pub(super) fn is_type_param(&self, ty: &str) -> bool {
        self.type_params_in_scope.contains(ty) || projection::is_projection(ty)
    }

    /// The traits that the type parameter or associated type `ty` has by its bounds.
    pub(super) fn bounds_in_scope(&self, ty: &str) -> Cow<'_, [String]> {
        let known = self.type_param_bounds_in_scope.get(ty);
        let known = known.map(Vec::as_slice).unwrap_or_default();
        let declared = self.declared_bounds(ty);
        if declared.is_empty() {
            return Cow::Borrowed(known);
        }
        let mut all = known.to_vec();
        all.extend(declared.into_iter().filter(|it| !known.contains(it)));
        Cow::Owned(all)
    }

    /// The traits that the declaration of the associated type `ty` asks for. A type
    /// parameter has none.
    fn declared_bounds(&self, ty: &str) -> Vec<String> {
        let parts = projection::parts_of(ty);
        let declared = parts.and_then(|(of, item, _)| {
            let info = self.resolution.traits.get(of)?;
            info.types.get(item)
        });
        declared.map_or_else(Vec::new, |bounds| self.with_supertraits(bounds))
    }

    /// The traits that the function called at `site` asks of `ty`, the type that its
    /// type parameter or associated type `param` is there. The check of the bounds
    /// reports a missing one (`E1258`).
    pub(super) fn traits_asked_at(
        &self,
        site: &GenericCallSite,
        param: &str,
        ty: &str,
    ) -> Vec<String> {
        let sig = self.fn_sig_for_key(&site.callee);
        let mut asked = self.traits_of_param(sig, param);
        asked.extend(self.declared_bounds(param));
        let ty = self.normalize_type(ty);
        // `where S::Item: Eq` can be about `param` under another name.
        for item in sig.into_iter().flat_map(|sig| &sig.item_bounds) {
            let owner = self.binding_at(site, &item.owner);
            if owner.is_some_and(|owner| self.normalize_type(&owner) == ty) {
                asked.extend(self.with_supertraits(&item.bounds));
            }
        }
        asked
    }

    /// Brings what `generics` and the traits in their bounds say about associated types
    /// into scope. The type parameters and their bounds are there already.
    pub(super) fn enter_item_bounds<'g>(
        &mut self,
        generics: impl Iterator<Item = &'g ir::GenericParam>,
    ) {
        self.types
            .extend(std::mem::take(&mut self.types_out_of_scope));
        self.equal_types_in_scope.clear();
        let items = generics.flat_map(|it| &it.items);
        let items: Vec<_> = items.map(|it| it.map(|ty| self.type_text(*ty))).collect();
        self.add_item_bounds(&items);
        // `T: Ints` with `trait Ints[S: Source[Item = Int]]` says that `T::Item` is `Int`.
        let implied = self.type_param_bounds_in_scope.iter();
        let implied = implied.flat_map(|(param, bounds)| {
            let mut of_traits = Vec::new();
            for bound in bounds {
                let info = self.resolution.traits.get(bound);
                let Some(info) = info.filter(|it| !it.item_bounds.is_empty()) else {
                    continue;
                };
                let own = info.own_type().to_string();
                let names = BTreeMap::from([(own.clone(), param.clone())]);
                let names_of_trait = BTreeSet::from([own]);
                let of_param = |ty: &ir::TypeId| {
                    substitute_type_vars(&self.type_text(*ty), &names, &names_of_trait)
                };
                of_traits.extend(info.item_bounds.iter().map(|it| it.map(of_param)));
            }
            of_traits
        });
        let implied: Vec<_> = implied.collect();
        self.add_item_bounds(&implied);
        self.resolve_types_in_scope();
    }

    fn add_item_bounds(&mut self, items: &[ItemBound<String>]) {
        for equal in items.iter().flat_map(|it| &it.equal) {
            let item = self.normalize_type(&equal.item);
            let ty = self.normalize_type(&equal.ty);
            // A type that an `impl` says needs no bound.
            if item == ty || contains_unresolved_type(&ty) {
                continue;
            }
            if projection::is_projection(&item) {
                self.equal_types_in_scope.insert(item, ty);
            } else if projection::is_projection(&ty) {
                self.equal_types_in_scope.insert(ty, item);
            }
        }
        for item in items.iter().filter(|it| !it.bounds.is_empty()) {
            let owner = self.normalize_type(&item.owner);
            if self.is_type_param(&owner) {
                let bounds = self.with_supertraits(&item.bounds);
                let known = self.type_param_bounds_in_scope.entry(owner).or_default();
                known.extend(bounds);
            }
        }
    }

    /// What the bounds of `func` say about associated types.
    pub(super) fn item_bounds_of(&self, func: &FunctionInfo) -> Vec<ItemBound<String>> {
        let items = func.item_bounds.iter();
        items.map(|it| it.map(|ty| self.type_text(*ty))).collect()
    }

    pub(super) fn type_text(&self, ty: ir::TypeId) -> String {
        let ty = self.types.get(&ty).cloned();
        ty.unwrap_or_else(|| "<?>".to_string())
    }

    /// The type `ty` of another declaration with `types` in place of its type parameters
    /// `params`.
    pub(super) fn applied_type(
        &self,
        ty: &str,
        types: &BTreeMap<String, String>,
        params: &BTreeSet<String>,
    ) -> String {
        let ty = substitute_type_vars(ty, types, params);
        match projection::has_projection(&ty) {
            true => self.normalize_type(&ty),
            false => ty,
        }
    }

    /// The normal form of a type in the signature of another declaration. The bounds in
    /// scope are for other type parameters.
    pub(super) fn normalize_declared(&self, ty: &str) -> String {
        match projection::has_projection(ty) {
            true => ty.to_string(),
            false => self.normalize_type(ty),
        }
    }

    /// Finds type parameters of a call by `I: Iterator[Item = U]`: when `I` is known,
    /// `U` is too.
    pub(super) fn infer_from_items(
        &self,
        items: &[ItemBound<String>],
        params: &BTreeSet<String>,
        bindings: &mut BTreeMap<String, String>,
    ) {
        let equal: Vec<_> = items.iter().flat_map(|it| &it.equal).collect();
        // One of them can be what the next one needs.
        for _ in 0..equal.len() {
            for it in &equal {
                let item = self.applied_type(&it.item, bindings, params);
                if !contains_unresolved_type(&item) {
                    let ty = self.normalize_declared(&it.ty);
                    infer_generic_bindings(&ty, &item, params, bindings);
                }
            }
        }
    }

    /// Reports what `items` ask of the types in `bindings` and what they do not have:
    /// a bound (`E1258`), or an associated type that is another one (`E1348`).
    pub(super) fn check_item_bounds(
        &mut self,
        items: &[ItemBound<String>],
        bindings: &BTreeMap<String, String>,
        span: crate::span::Span,
    ) {
        let params: BTreeSet<_> = bindings.keys().cloned().collect();
        for item in items {
            let owner = self.applied_type(&item.owner, bindings, &params);
            let has_owner =
                projection::parts_of(&owner).is_none_or(|(of, _, args)| self.has_trait(of, &args));
            if !item.bounds.is_empty() && has_owner {
                let shown = item.owner.clone();
                let bounds = BTreeMap::from([(shown.clone(), item.bounds.clone())]);
                self.check_generic_bounds(&bounds, &BTreeMap::from([(shown, owner)]), span);
            }
            for equal in &item.equal {
                let found = self.applied_type(&equal.item, bindings, &params);
                let ty = self.normalize_type(&self.applied_type(&equal.ty, bindings, &params));
                self.check_equal_type(&item.owner, equal, &found, &ty, span);
            }
        }
    }

    /// The same for the type arguments `args` of the struct or enum `base`.
    pub(super) fn check_item_bounds_of_type(
        &mut self,
        base: &str,
        args: &[String],
        span: crate::span::Span,
    ) {
        let short = Self::unqualified_name(base);
        let of_struct = self.visible_struct_info(base);
        let of_struct = of_struct.or_else(|| self.visible_struct_info(short));
        let of_enum = self.visible_enum_info(base);
        let of_enum = of_enum.or_else(|| self.visible_enum_info(short));
        let declared = (of_struct.map(|it| (&it.generics, &it.item_bounds)))
            .or_else(|| of_enum.map(|it| (&it.generics, &it.item_bounds)));
        let Some((generics, items)) = declared.filter(|(_, items)| !items.is_empty()) else {
            return;
        };
        let bindings = generics.iter().cloned().zip(args.iter().cloned()).collect();
        let items = item_bounds_text(items, &self.types);
        self.check_item_bounds(&items, &bindings, span);
    }

    /// Reports `found`, the associated type that `equal` asks to be `ty`.
    fn check_equal_type(
        &mut self,
        owner: &str,
        equal: &crate::ast::EqualType<String>,
        found: &str,
        ty: &str,
        span: crate::span::Span,
    ) {
        let is_open = |ty: &str| contains_unresolved_type(ty);
        if found == ty || is_open(found) || is_open(ty) {
            return;
        }
        let name = &equal.name;
        let bound = format!("{}[{name} = {ty}]", equal.bound);
        let of = projection::parts_of(found);
        let (message, help) = match &of {
            Some((of, _, args)) => {
                // `E1258` reports a type without the trait.
                if !self.has_trait(of, args) {
                    return;
                }
                let own = &args[0];
                (
                    format!("nothing says that '{found}' is '{ty}', as the bound '{owner}: {bound}' needs it"),
                    format!("add it to the bound of '{own}': `{own}: {bound}`"),
                )
            }
            None => (
                format!(
                    "the bound '{owner}: {bound}' needs `{name} = {ty}`, found `{name} = {found}`"
                ),
                format!("use a type whose `{name}` is '{ty}'"),
            ),
        };
        self.diagnostics
            .push(Diagnostic::error("E1348", message, self.file, span).with_help(help));
    }

    /// Checks what the declaration of `generics` says about associated types. They are in
    /// scope.
    pub(super) fn check_declared_item_bounds(&mut self, generics: &[ir::GenericParam]) {
        for item in generics.iter().flat_map(|it| &it.items) {
            let owner = self.type_text(item.owner);
            if !item.bounds.is_empty() {
                self.check_written_type(&owner, item.span);
                self.check_bounds_exist(&owner, &item.bounds, item.span);
            }
            for equal in &item.equal {
                let before = self.error_count();
                let ty = self.type_text(equal.ty);
                self.check_written_type(&ty, equal.span);
                self.refuse_reference_argument(&ty, equal.span);
                let item = projection::parts_of(&self.type_text(equal.item))
                    .map(|(of, item, _)| (of.to_string(), item.to_string()));
                if let Some((of, item)) = item.filter(|_| self.error_count() == before) {
                    self.check_bounds_of_item(&of, &item, &ty, equal.span);
                }
            }
        }
    }

    /// Reports a bound in the trait `of` on its type `item` that `ty` does not satisfy
    /// (`E1258`).
    fn check_bounds_of_item(&mut self, of: &str, item: &str, ty: &str, span: crate::span::Span) {
        let info = self.resolution.traits.get(of);
        let bounds = info.and_then(|info| info.types.get(item)).cloned();
        let bounds = BTreeMap::from([(item.to_string(), bounds.unwrap_or_default())]);
        let ty = BTreeMap::from([(item.to_string(), self.normalize_type(ty))]);
        self.check_generic_bounds(&bounds, &ty, span);
    }

    /// Checks the bounds of the associated types that a trait declares.
    pub(super) fn check_types_of_trait(&mut self, def: &ir::TraitDef) {
        for ty in &def.types {
            self.check_bounds_exist(&ty.name, &ty.bounds, ty.span);
        }
    }

    /// `E1370` for a trait with an associated type as a `dyn` type: the value does not
    /// say what the type is.
    pub(super) fn refuse_dyn_with_types(&mut self, name: &str, span: crate::span::Span) -> bool {
        let own = TraitRef {
            name: name.to_string(),
            args: vec!["Self".to_string()],
        };
        let all = std::iter::once(own.clone()).chain(self.supertraits_of(&own));
        let with_type = all.into_iter().find_map(|of| {
            let info = self.resolution.traits.get(&of.name)?;
            Some((of.name, info.types.keys().next()?.clone()))
        });
        let Some((of, item)) = with_type else {
            return false;
        };
        let message = format!(
            "trait '{of}.{item}' is not object-safe: a trait with an associated type cannot be `dyn`"
        );
        let help = "use a type parameter with the trait as its bound";
        self.diagnostics
            .push(Diagnostic::error("E1370", message, self.file, span).with_help(help));
        true
    }

    /// Checks the associated types of an `impl`, whose type parameters are in scope.
    pub(super) fn check_types_of_impl(&mut self, def: &ir::ImplDef) {
        for ty in &def.types {
            let Some(text) = ty.ty.map(|ty| self.type_text(ty)) else {
                continue;
            };
            let before = self.error_count();
            self.check_written_type(&text, ty.span);
            self.refuse_reference_argument(&text, ty.span);
            if self.error_count() == before {
                self.check_bounds_of_item(&def.trait_name, &ty.name, &text, ty.span);
            }
        }
    }

    /// Reports the associated type `ty` when no `impl` and no bound gives its owner the
    /// trait (`E1258`).
    pub(super) fn check_associated_type(&mut self, ty: &str, span: crate::span::Span) {
        let Some((of, _, args)) = projection::parts_of(ty) else {
            return;
        };
        let of = TraitRef {
            name: of.to_string(),
            args: args.iter().map(|arg| self.normalize_type(arg)).collect(),
        };
        // The declaration of the trait itself, also with several type parameters.
        let is_own = match self.program.items.get(self.current_item_index) {
            Some(ir::Item::Trait(def)) => {
                let generics = def.generics.iter().map(|it| &it.name);
                def.name == of.name && (def.generics.is_empty() || generics.eq(&of.args))
            }
            _ => false,
        };
        let is_open = of.args.iter().any(|arg| contains_unresolved_type(arg));
        if is_own || is_open || self.is_implemented(&of) {
            return;
        }
        let own = &of.args[0];
        let help = match self.missing_trait_help(&of.name, own) {
            Some(reason) => reason,
            None if of.args.len() == 1 && self.is_type_param(own) => {
                self.bound_to_add(own, &of.name)
            }
            None if of.args.len() == 1 => self.how_to_satisfy(&of.name, own),
            None => format!("add {}", self.impl_to_write(&of.name, &of.args)),
        };
        let message = format!("'{own}' does not implement '{}'", of.shown());
        self.diagnostics
            .push(Diagnostic::error("E1258", message, self.file, span).with_help(help));
    }

    /// How the declaration in scope gives the type parameter or associated type `ty` the
    /// trait `bound`.
    pub(super) fn bound_to_add(&self, ty: &str, bound: &str) -> String {
        match projection::is_projection(ty) {
            true => format!("add `where {ty}: {bound}`"),
            false => format!("add the bound to '{ty}' (`{ty}: {bound}`)"),
        }
    }

    /// What the type parameter or associated type `param` of the function that `site`
    /// calls is there.
    pub(super) fn binding_at(&self, site: &GenericCallSite, param: &str) -> Option<String> {
        if !projection::is_projection(param) {
            return site.bindings.get(param).cloned();
        }
        let params = site.bindings.keys().cloned().collect();
        Some(self.applied_type(param, &site.bindings, &params))
    }

    /// The bounds of an `impl` about associated types, where `types` are its type
    /// parameters. An unknown part of a type does not count against it.
    pub(super) fn item_bounds_hold(
        &self,
        items: &[ItemBound<String>],
        types: &BTreeMap<String, String>,
        missing: &mut Option<(String, String)>,
    ) -> Holds {
        let params = types.keys().cloned().collect();
        let mut holds = Holds::Yes;
        for item in items {
            let owner = self.applied_type(&item.owner, types, &params);
            for bound in &item.bounds {
                let of_bound = self.holds_for_text(bound, &owner);
                if of_bound == Holds::No {
                    missing.get_or_insert_with(|| (owner.clone(), bound.clone()));
                }
                holds = holds.min(of_bound);
            }
            for equal in &item.equal {
                let found = self.applied_type(&equal.item, types, &params);
                let ty = self.normalize_type(&self.applied_type(&equal.ty, types, &params));
                let is_open = contains_unresolved_type(&found) || contains_unresolved_type(&ty);
                let is_equal = match found == ty {
                    true => Holds::Yes,
                    false if is_open => Holds::Maybe,
                    false => Holds::No,
                };
                if is_equal == Holds::No {
                    let bound = format!("{}[{} = {ty}]", equal.bound, equal.name);
                    missing.get_or_insert_with(|| (owner.clone(), bound));
                }
                holds = holds.min(is_equal);
            }
        }
        holds
    }
}
