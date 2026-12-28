//! The key and value types of `Map` and `Set` in the type checker.
//!
//! A key needs `Hash` and `Eq` (`E1361`). A map copies its keys out, so none of them can
//! have one owner (`E1362`). It owns its values and gives names for them, so a value can
//! have one owner. It cannot be a reference, and not a value that must be ended, because
//! nobody can follow which entries are still there.

use super::*;
use crate::core_traits::CoreTrait;

/// Every map comes from this intrinsic of `std.map`, with the type parameters
/// `K` and `V`.
const NEW_MAP_INTRINSIC: &str = "aic_map_new_intrinsic";

const ANY_COLLECTION: &str = "Map or Set";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Element {
    Key,
    Value,
}

/// The type parameters of a function that become keys or values of a map.
type ElementParams = BTreeSet<(Element, String)>;

impl Checker<'_> {
    /// Checks the element types of every `Map` and `Set` in `ty`. Type
    /// parameters are checked where a call binds them
    /// (`check_generic_map_bindings`), unresolved types where they become known.
    pub(super) fn validate_collection_element_types(&mut self, ty: &str, span: crate::span::Span) {
        self.validate_collection_element_types_in(ty, span, &mut BTreeSet::new());
    }

    // `seen` stops the walk at a cyclic alias (`type A = Option[A]`), whose
    // normalized form contains the alias again; `E1318` reports the cycle.
    fn validate_collection_element_types_in(
        &mut self,
        ty: &str,
        span: crate::span::Span,
        seen: &mut BTreeSet<String>,
    ) {
        let ty = self.normalize_type(ty);
        if !seen.insert(ty.clone()) {
            return;
        }
        let base = base_type_name(&ty).to_string();
        if base == "Fn" {
            return;
        }
        let args = extract_generic_args(&ty).unwrap_or_default();
        let collection = Self::unqualified_name(&base);
        let elements: &[Element] = match collection {
            "Map" => &[Element::Key, Element::Value],
            "Set" => &[Element::Key],
            _ => &[],
        };
        for (element, arg) in elements.iter().zip(&args) {
            let failure =
                self.map_element_failure(*element, arg, collection, &[], &mut BTreeSet::new());
            self.diagnostics
                .extend(failure.map(|(code, message, help)| {
                    Diagnostic::error(code, message, self.file, span).with_help(help)
                }));
        }
        for arg in &args {
            self.validate_collection_element_types_in(arg, span, seen);
        }
    }

    /// Why `ty` cannot be a key or value: the code, the message and the help.
    /// `collection` is `ANY_COLLECTION` in a generic function, which can use a
    /// parameter for both. `bounds` are the core traits that another check
    /// covers. The type parameters that decide go into `params`.
    fn map_element_failure(
        &self,
        element: Element,
        ty: &str,
        collection: &str,
        bounds: &[CoreTrait],
        params: &mut BTreeSet<String>,
    ) -> Option<(&'static str, String, String)> {
        let ty = self.normalize_type(ty);
        if contains_unresolved_type(&ty) {
            return None;
        }
        let what = match (element, collection) {
            (Element::Key, "Set") => "a member of a `Set`".to_string(),
            (Element::Key, "Map") => "a key of a `Map`".to_string(),
            (Element::Key, _) => "a key of a `Map` or a member of a `Set`".to_string(),
            (Element::Value, _) => "a value of a `Map`".to_string(),
        };
        let refused = match element {
            Element::Key => self.single_owner_part(&ty, params, &mut BTreeSet::new()),
            Element::Value => self.refused_value_part(&ty, params, &mut BTreeSet::new()),
        };
        if let Some(part) = refused {
            let is_reference = matches!(base_type_name(&part), "Ref" | "RefMut");
            let reason = match (is_reference, part == ty) {
                (true, true) => "is a reference".to_string(),
                (true, false) => format!("holds the reference '{part}'"),
                (false, true) if element == Element::Value => "must be ended".to_string(),
                (false, true) => "has one owner".to_string(),
                (false, false) if element == Element::Value => {
                    format!("holds '{part}', which must be ended")
                }
                (false, false) => format!("holds '{part}', which has one owner"),
            };
            let help = match element {
                _ if is_reference => "store the value and not a reference to it",
                Element::Key => "use a number or a text that names the value",
                Element::Value => {
                    "keep the values in a `Vec` and store the index of each value in the map"
                }
            };
            let message = format!("'{ty}' cannot be {what}, because it {reason}");
            return Some(("E1362", message, help.to_string()));
        }
        if element == Element::Value {
            return None;
        }
        let reason = [CoreTrait::Hash, CoreTrait::Eq]
            .into_iter()
            .filter(|core| !bounds.contains(core))
            .find_map(|core| self.core_trait_gap(core, &ty, params))?;
        let message = format!("'{ty}' cannot be {what}, which needs `Hash` and `Eq`");
        Some(("E1361", message, reason))
    }

    /// Whether a value of type `ty` has one owner.
    pub(super) fn has_one_owner(&self, ty: &str) -> bool {
        let ty = self.normalize_type(ty);
        self.single_owner_part(&ty, &mut BTreeSet::new(), &mut BTreeSet::new())
            .is_some()
    }

    /// The first part of `ty` that has one owner (a handle, a future, a type with
    /// a `drop` method or with `#[must_end(..)]`), or that is a reference.
    fn single_owner_part(
        &self,
        ty: &str,
        params: &mut BTreeSet<String>,
        visited: &mut BTreeSet<String>,
    ) -> Option<String> {
        self.first_part(ty, params, visited, &|ty, base| {
            matches!(base, "Ref" | "RefMut")
                || crate::ownership::HANDLE_TYPES.contains(&base)
                || self.has_drop_target(&impl_type_key(ty))
                || self.has_must_end_target(&impl_type_key(ty))
        })
    }

    /// The first part of `ty` that a map cannot own as a value: a reference, or a type
    /// with `#[must_end(..)]`.
    fn refused_value_part(
        &self,
        ty: &str,
        params: &mut BTreeSet<String>,
        visited: &mut BTreeSet<String>,
    ) -> Option<String> {
        self.first_part(ty, params, visited, &|ty, base| {
            matches!(base, "Ref" | "RefMut") || self.has_must_end_target(&impl_type_key(ty))
        })
    }

    /// The first part of `ty` for which `is_wanted` holds, by the type and its short name.
    fn first_part(
        &self,
        ty: &str,
        params: &mut BTreeSet<String>,
        visited: &mut BTreeSet<String>,
        is_wanted: &dyn Fn(&str, &str) -> bool,
    ) -> Option<String> {
        if ty == NEVER_TYPE || !visited.insert(ty.to_string()) {
            return None;
        }
        if self.is_type_param(ty) {
            params.insert(ty.to_string());
            return None;
        }
        let base = Self::unqualified_name(base_type_name(ty));
        if base == "Fn" || parse_dyn_trait_name(ty).is_some() {
            return None;
        }
        if is_wanted(ty, base) {
            return Some(ty.to_string());
        }
        let args = extract_generic_args(ty).unwrap_or_default();
        let parts = if matches!(base, "Vec" | "Tuple" | "Option" | "Result") {
            args
        } else if let Some(contents) = self.box_contents(ty) {
            vec![contents]
        } else {
            self.member_types(ty)
        };
        parts
            .iter()
            .find_map(|part| self.first_part(part, params, visited, is_wanted))
    }

    /// The types with a `drop` method, each with the type parameters of its `impl`. An
    /// `impl Drop` that is refused with `E1375` gives its type none (see
    /// `check_drop_target`).
    pub(super) fn collect_drop_targets(&self) -> Vec<(String, Vec<ir::GenericParam>)> {
        let items = &self.program.items;
        let declared = items.iter().enumerate().filter_map(|(index, item)| {
            let name = match item {
                ir::Item::Struct(def) => &def.name,
                ir::Item::Enum(def) => &def.name,
                _ => return None,
            };
            let in_std = is_std_module_name(&self.module_name_for_item(index));
            (!in_std).then(|| Self::unqualified_name(name))
        });
        let declared = declared.collect::<BTreeSet<_>>();
        let targets = items.iter().filter_map(|item| match item {
            ir::Item::Impl(def) if !def.is_inherent => {
                let is_drop = Self::unqualified_name(&def.trait_name) == "Drop";
                let target = self
                    .types
                    .get(def.trait_args.first().filter(|_| is_drop)?)?;
                Some((self.normalize_type(target), def.generics.clone()))
            }
            _ => None,
        });
        targets
            .filter(|(target, _)| {
                let name = base_type_name(target);
                (declared.contains(Self::unqualified_name(name))
                    || crate::ownership::handle_can_have_drop(name))
                    && !contains_reference_type(target)
            })
            .collect()
    }

    /// Whether a type, as [`impl_type_key`] writes it, has a `drop` method.
    fn has_drop_target(&self, ty: &str) -> bool {
        let mut targets = self.drop_targets.iter();
        targets.any(|(target, generics)| types_of_impl(target, generics, ty).is_some())
    }

    /// Checks the types that calls bind to the type parameters that become keys
    /// or values. The requirement goes through generic callers.
    pub(super) fn check_generic_map_bindings(&mut self) {
        let mut required: BTreeMap<String, ElementParams> = BTreeMap::new();
        for site in &self.generic_call_sites {
            if site.callee.rsplit(['.', ':']).next() == Some(NEW_MAP_INTRINSIC) {
                let params = [(Element::Key, "K"), (Element::Value, "V")];
                let params = params.map(|(element, param)| (element, param.to_string()));
                required.insert(site.callee.clone(), params.into());
            }
        }
        if required.is_empty() {
            return;
        }
        let sites = std::mem::take(&mut self.generic_call_sites);
        let scope = std::mem::take(&mut self.type_params_in_scope);
        loop {
            let mut changed = false;
            for site in &sites {
                let (Some(caller), Some(params)) = (&site.caller, required.get(&site.callee))
                else {
                    continue;
                };
                self.enter_scope_of(site);
                let mut found = ElementParams::new();
                for (element, param) in params {
                    let mut reached = BTreeSet::new();
                    if let Some(bound) = self.binding_at(site, param) {
                        self.map_element_failure(
                            *element,
                            &bound,
                            ANY_COLLECTION,
                            &[],
                            &mut reached,
                        );
                    }
                    found.extend(reached.into_iter().map(|param| (*element, param)));
                }
                if !found.is_empty() {
                    let known = required.entry(caller.clone()).or_default();
                    let before = known.len();
                    known.extend(found);
                    changed |= known.len() > before;
                }
            }
            if !changed {
                break;
            }
        }
        for site in &sites {
            self.enter_scope_of(site);
            for (element, param) in required.get(&site.callee).into_iter().flatten() {
                if let Some(bound) = self.binding_at(site, param) {
                    self.check_map_binding(site, *element, param, &bound);
                }
            }
        }
        self.type_params_in_scope = scope;
        self.type_param_bounds_in_scope = BTreeMap::new();
        self.generic_call_sites = sites;
    }

    fn check_map_binding(
        &mut self,
        site: &GenericCallSite,
        element: Element,
        param: &str,
        bound: &str,
    ) {
        // A missing trait of a bound is `E1258`.
        let bounds = self.traits_asked_at(site, param, bound);
        let bounds: Vec<_> = (bounds.iter())
            .filter_map(|bound| self.core_trait_of(bound))
            .collect();
        let failure = self.map_element_failure(
            element,
            bound,
            ANY_COLLECTION,
            &bounds,
            &mut BTreeSet::new(),
        );
        let Some((code, message, help)) = failure else {
            return;
        };
        // The type of the result can have told the same.
        let is_known = self.diagnostics.iter().any(|known| {
            let at = known.spans.first();
            known.code == code
                && at.is_some_and(|at| {
                    at.file == site.file && (at.start, at.end) == (site.span.start, site.span.end)
                })
        });
        if is_known {
            return;
        }
        let callee = site.callee.rsplit("::").next().unwrap_or(&site.callee);
        let message = if callee.ends_with(NEW_MAP_INTRINSIC) {
            message
        } else {
            format!("{message} ('{callee}' uses its type parameter '{param}' for this)")
        };
        self.diagnostics
            .push(Diagnostic::error(code, message, &site.file, site.span).with_help(help));
    }
}
