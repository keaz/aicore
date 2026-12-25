//! Which types `std.json` can write and read.
//!
//! `encode`, `decode_with` and `schema` need no trait. A type with an `impl Serialize`
//! or an `impl Deserialize` has the form that the `impl` says, and every other type
//! has the form of its parts. Some types have none (`E1319`): function values, `dyn`
//! trait objects, `Async` values, a `Map` whose keys are no texts, and the types of
//! `std` that stand for something outside of the value, such as `FileHandle`. Their
//! only content is a number of the runtime. Another program cannot use it, and a
//! number from a text would become a second owner of what it names.
//!
//! The rules are those of the traits (`Checker::core_gap`), without the need for a
//! derive. One module cannot read or make the private parts of a type of another one,
//! and JSON is no way around that: such a type needs the derive or the `impl`, with
//! which its module allows it.

use super::core_traits::CoreNeeds;
use super::*;

/// The intrinsics of `std.json` with a type parameter `T`, and what they do with it.
const JSON_INTRINSICS: [(&str, JsonUse); 3] = [
    ("aic_json_serde_encode_intrinsic", JsonUse::Write),
    ("aic_json_serde_decode_intrinsic", JsonUse::Read),
    ("aic_json_serde_schema_intrinsic", JsonUse::Describe),
];

/// What a function does with the JSON form of a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum JsonUse {
    Write,
    Read,
    /// `schema` shows a form that `encode` writes or `decode_with` reads.
    Describe,
}

fn short_name(callee: &str) -> &str {
    callee.rsplit(['.', ':']).next().unwrap_or(callee)
}

impl Checker<'_> {
    /// Follows each generic call chain from the intrinsics of `std.json` to the
    /// call that fixes the type, and reports a type that has no JSON form (`E1319`).
    pub(super) fn check_generic_json_bindings(&mut self) {
        let mut required: BTreeMap<String, BTreeSet<(JsonUse, String)>> = BTreeMap::new();
        for site in &self.generic_call_sites {
            let name = short_name(&site.callee);
            if let Some((_, json_use)) = JSON_INTRINSICS.iter().find(|(it, _)| *it == name) {
                let params = required.entry(site.callee.clone()).or_default();
                params.insert((*json_use, "T".to_string()));
            }
        }
        if required.is_empty() {
            return;
        }
        let sites = std::mem::take(&mut self.generic_call_sites);
        let scope = std::mem::take(&mut self.type_params_in_scope);
        let bounds = std::mem::take(&mut self.type_param_bounds_in_scope);
        let equal = std::mem::take(&mut self.equal_types_in_scope);
        let module = self.current_module.take();
        loop {
            let mut found = Vec::new();
            for site in &sites {
                let (Some(caller), Some(params)) = (&site.caller, required.get(&site.callee))
                else {
                    continue;
                };
                self.enter_scope_of(site);
                self.current_module = Some(site.module.clone());
                for (json_use, param) in params {
                    let Some(bound) = self.binding_at(site, param) else {
                        continue;
                    };
                    let (_, needs) = self.json_gap(*json_use, &bound);
                    let new = needs.params.into_iter().map(|param| (*json_use, param));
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
            self.current_module = Some(site.module.clone());
            for (json_use, param) in required.get(&site.callee).into_iter().flatten() {
                if let Some(bound) = self.binding_at(site, param) {
                    self.check_json_binding(site, *json_use, param, &bound);
                }
            }
        }
        self.type_params_in_scope = scope;
        self.type_param_bounds_in_scope = bounds;
        self.equal_types_in_scope = equal;
        self.current_module = module;
        self.generic_call_sites = sites;
    }

    /// Why JSON has no form for `ty`, and what the form needs.
    fn json_gap(&self, json_use: JsonUse, ty: &str) -> (Option<String>, CoreNeeds) {
        let ty = self.normalize_type(ty);
        let gap = |core| {
            let mut needs = CoreNeeds {
                by_form: true,
                ..CoreNeeds::default()
            };
            let gap = self.core_gap(core, &ty, &mut needs, &mut BTreeSet::new());
            (gap, needs)
        };
        match json_use {
            JsonUse::Read => gap(CoreTrait::Deserialize),
            JsonUse::Write => gap(CoreTrait::Serialize),
            JsonUse::Describe => {
                let written = gap(CoreTrait::Serialize);
                if written.0.is_none() {
                    return written;
                }
                let read = gap(CoreTrait::Deserialize);
                if read.0.is_none() {
                    read
                } else {
                    written
                }
            }
        }
    }

    /// Why the current module cannot read or make a value of `ty` by its parts: the
    /// type or one of its fields is private in another module.
    pub(super) fn hidden_from_json(&self, core: CoreTrait, ty: &str) -> Option<String> {
        let is_hidden = |module: &str, visibility| {
            let is_visible = self.field_is_accessible_from_current(module, visibility);
            (!is_visible).then(|| match visibility {
                Visibility::Crate => format!("`pub(crate)` in the module '{module}'"),
                _ => format!("private in the module '{module}'"),
            })
        };
        let of_enum = self
            .core_enum(ty)
            .map(|info| (&info.module, info.visibility));
        let structure = self.core_struct(ty);
        let of_struct = structure.map(|info| (&info.module, info.visibility));
        let (module, visibility) = of_struct.or(of_enum)?;
        let what = is_hidden(module, visibility).map(|how| format!("the type is {how}"));
        let what = what.or_else(|| {
            let mut fields = structure?.field_visibility.iter();
            fields.find_map(|(field, visibility)| {
                Some(format!(
                    "its field '{field}' is {}",
                    is_hidden(module, *visibility)?
                ))
            })
        })?;
        Some(format!(
            "{what}, and it has no `{}`: {}",
            core.name(),
            self.suggestion(core, ty)
        ))
    }

    fn check_json_binding(
        &mut self,
        site: &GenericCallSite,
        json_use: JsonUse,
        param: &str,
        bound: &str,
    ) {
        let base = self.normalize_type(bound);
        if matches!(base_type_name(&base), "Ref" | "RefMut") {
            // `E1332` reports a reference as a type argument.
            return;
        }
        let (gap, needs) = self.json_gap(json_use, bound);
        let Some(reason) = gap else {
            // `schema` runs no method.
            if json_use != JsonUse::Describe {
                self.record_core_methods(site, &needs);
            }
            return;
        };
        let detail = match needs.blocked_by {
            Some(part) if part != self.normalize_type(bound) => {
                format!(", which contains '{part}'")
            }
            _ => String::new(),
        };
        let message = format!(
            "'{}' needs a JSON-serializable type for type parameter '{param}', found '{bound}'{detail}",
            short_name(&site.callee),
        );
        self.diagnostics
            .push(Diagnostic::error("E1319", message, &site.file, site.span).with_help(reason));
    }
}
