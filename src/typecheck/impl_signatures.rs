//! Whether the methods of an `impl` have the signatures that the trait declares.
//!
//! The types count, not their names: `Num` of `type Num = Int` is `Int`, and a type
//! parameter of a method goes by its place in the list.

use super::*;
use crate::fn_effects::map_effects;
use crate::projection;
use crate::resolver::method_name_key;

/// The words of the trait that mean something else in an `impl`, with that.
struct InImpl {
    names: BTreeSet<String>,
    types: BTreeMap<String, String>,
    /// The effect variables of the method, by their place in the list.
    effects: BTreeMap<String, String>,
}

impl InImpl {
    fn read(&self, ty: &str) -> String {
        let ty = substitute_type_vars(ty, &self.types, &self.names);
        map_effects(&ty, |effects| self.read_effects(&effects)).into_owned()
    }

    fn read_effects(&self, effects: &BTreeSet<String>) -> BTreeSet<String> {
        let read = |name: &String| self.effects.get(name).unwrap_or(name).clone();
        effects.iter().map(read).collect()
    }
}

/// The effect variables of a method of a trait with the ones that the method of an
/// `impl` has at their place.
fn effects_by_place(declared: &FunctionInfo, found: &ir::Function) -> BTreeMap<String, String> {
    let variables = declared.effect_variables.iter().cloned();
    variables
        .zip(found.effect_variables.iter().cloned())
        .collect()
}

impl Checker<'_> {
    /// Reports each written method of `def` with another signature than the trait
    /// declares (`E1108`).
    pub(super) fn check_impl_signatures(&mut self, def: &ir::ImplDef) {
        let Some(info) = self.resolution.traits.get(&def.trait_name).cloned() else {
            return;
        };
        let args: Vec<_> = def
            .trait_args
            .iter()
            .map(|ty| self.type_text(*ty))
            .collect();
        // Another number of them is `E1104`.
        if args.len() != info.generics.len().max(1) {
            return;
        }
        let own = args.first().map(|ty| ("Self".to_string(), ty.clone()));
        let of_trait = info.generics.iter().cloned().zip(args.iter().cloned());
        let of_trait: BTreeMap<_, _> = own.into_iter().chain(of_trait).collect();
        for method in &def.methods {
            let name = method_name_key(&method.name);
            let declared = (info.methods.get(name))
                .filter(|_| method.default_method != ir::DefaultMethod::Inherited);
            // One of the two as a constant and the other as a method is `E1345`.
            let declared = declared.filter(|it| it.is_const == method.is_const);
            let Some(declared) = declared else {
                continue;
            };
            if method.is_const {
                self.check_type_of_constant(&def.trait_name, declared, method, &of_trait);
                continue;
            }
            let same = "match the trait method's parameters, return type, and modifiers";
            let difference = (self.signature_difference(def, declared, method, &of_trait))
                .map(|reason| (reason, same.to_string()))
                .or_else(|| self.more_effects(&def.trait_name, declared, method));
            let Some((reason, help)) = difference else {
                continue;
            };
            let message = format!(
                "method '{}.{name}' does not match trait signature: {reason}",
                def.trait_name
            );
            let error = Diagnostic::error("E1108", message, self.file, method.span).with_help(help);
            self.diagnostics.push(error);
        }
    }

    /// Reports a constant of another type than the trait declares (`E1348`).
    fn check_type_of_constant(
        &mut self,
        trait_name: &str,
        declared: &FunctionInfo,
        found: &ir::Function,
        of_trait: &BTreeMap<String, String>,
    ) {
        let in_impl = InImpl {
            names: of_trait.keys().cloned().collect(),
            types: of_trait.clone(),
            effects: BTreeMap::new(),
        };
        let different = self.different_types(declared.ret_type, found.ret_type, &in_impl);
        if let Some((expected, ty)) = different {
            let name = method_name_key(&found.name);
            let message = format!(
                "constant '{name}' has the type '{ty}', and trait '{trait_name}' declares '{expected}'"
            );
            let help = format!("write `const {name}: {expected} = ..;`");
            self.diagnostics
                .push(Diagnostic::error("E1348", message, self.file, found.span).with_help(help));
        }
    }

    /// What is different in the method `found` of an `impl`. `of_trait` has the type
    /// arguments that the `impl` gives the trait.
    fn signature_difference(
        &self,
        def: &ir::ImplDef,
        declared: &FunctionInfo,
        found: &ir::Function,
        of_trait: &BTreeMap<String, String>,
    ) -> Option<String> {
        if declared.is_async != found.is_async {
            return Some("async modifier does not match".to_string());
        }
        if declared.is_unsafe != found.is_unsafe {
            return Some("unsafe modifier does not match".to_string());
        }
        let is_mutable = found.params.first().is_some_and(|it| it.mutable_receiver);
        if declared.mutable_receiver != is_mutable {
            let form = if is_mutable {
                "does not declare"
            } else {
                "declares"
            };
            return Some(format!("the trait {form} a `&mut self` receiver"));
        }
        let generics = ir::own_generics(&def.generics, found);
        if declared.generics.len() != generics.len() {
            return Some(format!(
                "expected {} generic parameter(s), found {}",
                declared.generics.len(),
                generics.len()
            ));
        }
        for (index, (name, generic)) in declared.generics.iter().zip(generics).enumerate() {
            let expected = declared.generic_bounds.get(name);
            let expected: BTreeSet<_> = expected.into_iter().flatten().collect();
            if expected != generic.bounds.iter().collect() {
                let expected: Vec<_> = expected.into_iter().cloned().collect();
                return Some(format!(
                    "generic parameter {} bounds differ: expected '{}', found '{}'",
                    index + 1,
                    expected.join(" + "),
                    generic.bounds.join(" + ")
                ));
            }
        }
        let own = declared.generics.iter().cloned();
        let own = own.zip(generics.iter().map(|it| it.name.clone()));
        let types: BTreeMap<_, _> = of_trait.clone().into_iter().chain(own).collect();
        let names = types.keys().cloned().collect();
        if declared.effect_variables.len() != found.effect_variables.len() {
            return Some(format!(
                "expected {} effect variable(s), found {}",
                declared.effect_variables.len(),
                found.effect_variables.len()
            ));
        }
        let in_impl = InImpl {
            names,
            types,
            effects: effects_by_place(declared, found),
        };
        let of_types = declared.item_bounds.iter();
        let of_types = self.bounds_of_types(of_types, |ty| in_impl.read(ty));
        let found_of_types = generics.iter().flat_map(|it| &it.items);
        let found_of_types = self.bounds_of_types(found_of_types, str::to_string);
        if of_types != found_of_types && !contains_unresolved_type(&of_types) {
            let shown = |bounds: String| match bounds.is_empty() {
                true => "none".to_string(),
                false => format!("'{bounds}'"),
            };
            let (expected, found) = (shown(of_types), shown(found_of_types));
            return Some(format!(
                "the bounds of associated types differ: expected {expected}, found {found}"
            ));
        }
        if declared.param_types.len() != found.params.len() {
            return Some(format!(
                "expected {} parameter(s), found {}",
                declared.param_types.len(),
                found.params.len()
            ));
        }
        for (index, (expected, param)) in declared.param_types.iter().zip(&found.params).enumerate()
        {
            if let Some((expected, found)) = self.different_types(*expected, param.ty, &in_impl) {
                return Some(format!(
                    "parameter {} type mismatch: expected '{expected}', found '{found}'",
                    index + 1
                ));
            }
        }
        if let Some((expected, found)) =
            self.different_types(declared.ret_type, found.ret_type, &in_impl)
        {
            return Some(format!(
                "return type mismatch: expected '{expected}', found '{found}'"
            ));
        }
        None
    }

    /// The effects of the method `found` of an `impl` that the trait does not
    /// declare, and what to do. A caller that knows only the trait expects those of
    /// the trait, so fewer are right.
    fn more_effects(
        &self,
        of_trait: &str,
        declared: &FunctionInfo,
        found: &ir::Function,
    ) -> Option<(String, String)> {
        let by_place = effects_by_place(declared, found);
        let allowed = declared.effects.iter();
        let allowed: BTreeSet<_> = allowed.map(|it| by_place.get(it).unwrap_or(it)).collect();
        let more: Vec<_> = (found.effects.iter())
            .filter(|it| !allowed.contains(it))
            .collect();
        if more.is_empty() {
            return None;
        }
        let more = self.effect_names(more);
        let reason = format!(
            "it has effects that the trait does not declare: {}",
            more.list_of_program()
        );
        let module = self.resolution.traits.get(of_trait).map(|it| &it.module);
        let help = match module.is_some_and(|module| is_std_module_name(module)) {
            true => format!(
                "the trait is one of `std`, so do without `{}` here",
                more.list()
            ),
            false => format!(
                "declare `{}` in the method of the trait too, or do without it here",
                more.list()
            ),
        };
        Some((reason, help))
    }

    /// What `items` say about associated types, in a fixed order. `read` gives a type its
    /// names in the `impl`.
    fn bounds_of_types<'i>(
        &self,
        items: impl Iterator<Item = &'i ItemBound<ir::TypeId>>,
        read: impl Fn(&str) -> String,
    ) -> String {
        let text = |ty: ir::TypeId| self.normalize_type(&read(&self.type_text(ty)));
        let mut all = BTreeSet::new();
        for item in items {
            let owner = text(item.owner);
            all.extend(item.bounds.iter().map(|bound| format!("{owner}: {bound}")));
            let equal = item.equal.iter();
            all.extend(equal.map(|it| format!("{} = {}", text(it.item), text(it.ty))));
        }
        all.into_iter().collect::<Vec<_>>().join(", ")
    }

    /// The types as the code writes them, when `found` is another type than
    /// `declared` in a trait.
    fn different_types(
        &self,
        declared: ir::TypeId,
        found: ir::TypeId,
        in_impl: &InImpl,
    ) -> Option<(String, String)> {
        let (declared, found) = (self.type_text(declared), self.type_text(found));
        let expected = self.normalize_type(&in_impl.read(&self.normalize_declared(&declared)));
        let shown = |declared: &str| match projection::has_projection(declared) {
            true => self.normalize_type(&in_impl.read(declared)),
            false => in_impl.read(declared),
        };
        // The error about an unknown type is there already.
        let is_open = |ty: &String| contains_unresolved_type(ty);
        let depends = projection::has_projection(&declared) || in_impl.types.values().any(is_open);
        let is_known = !depends || !is_open(&expected);
        (is_known && expected != self.normalize_type(&found)).then(|| (shown(&declared), found))
    }
}
