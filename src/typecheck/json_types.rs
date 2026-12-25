//! Which types `std.json` can write and read.
//!
//! `encode`, `decode_with` and `schema` follow the fields and payloads of a type.
//! Some types have no JSON form (`E1319`): function values, `dyn` trait objects,
//! `Async` values, `Vec` (a pointer to a buffer), and the types of `std` that stand
//! for something outside of the value, such as `Map` and `FileHandle`. Their only
//! content is a number of the runtime. Another program cannot use it, and a number
//! from a text would become a second owner of what it names.

use super::*;

const HELP: &str = "function values, dyn trait objects, Async values, vectors and the types of `std` that own a resource, such as `Map` and `FileHandle`, have no JSON form; serialize plain data instead";

/// Whether the values of a struct of `std` stand for something that the runtime or
/// the system keeps: the field has its number.
fn is_std_handle(name: &str, info: &StructInfo) -> bool {
    is_std_module_name(&info.module)
        && (info.fields.contains_key("handle") || name == "ResponseBodyWriter")
}

impl Checker<'_> {
    /// Follows each generic call chain from the intrinsics of `std.json` to the
    /// call that fixes the type, and reports a type that has no JSON form (`E1319`).
    pub(super) fn check_generic_json_bindings(&mut self) {
        const SERDE_INTRINSICS: [&str; 3] = [
            "aic_json_serde_encode_intrinsic",
            "aic_json_serde_decode_intrinsic",
            "aic_json_serde_schema_intrinsic",
        ];
        let short_name = |callee: &str| -> String {
            let name = callee.rsplit("::").next().unwrap_or(callee);
            name.rsplit('.').next().unwrap_or(callee).to_string()
        };
        let mut required: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for site in &self.generic_call_sites {
            if SERDE_INTRINSICS.contains(&short_name(&site.callee).as_str()) {
                required
                    .entry(site.callee.clone())
                    .or_default()
                    .insert("T".to_string());
            }
        }
        if required.is_empty() {
            return;
        }
        let sites = std::mem::take(&mut self.generic_call_sites);
        loop {
            let mut changed = false;
            for site in &sites {
                let Some(caller) = site.caller.as_ref() else {
                    continue;
                };
                let Some(callee_params) = required.get(&site.callee).cloned() else {
                    continue;
                };
                for param in callee_params {
                    let Some(bound) = site.bindings.get(&param) else {
                        continue;
                    };
                    let mut reached = BTreeSet::new();
                    self.json_blocking_component(
                        bound,
                        &site.caller_type_params,
                        &mut BTreeSet::new(),
                        &mut reached,
                    );
                    for type_param in reached {
                        if required
                            .entry(caller.clone())
                            .or_default()
                            .insert(type_param)
                        {
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for site in &sites {
            let Some(callee_params) = required.get(&site.callee) else {
                continue;
            };
            for param in callee_params {
                let Some(bound) = site.bindings.get(param) else {
                    continue;
                };
                let Some(component) = self.json_blocking_component(
                    bound,
                    &site.caller_type_params,
                    &mut BTreeSet::new(),
                    &mut BTreeSet::new(),
                ) else {
                    continue;
                };
                let callee = short_name(&site.callee);
                let detail = if component == *bound {
                    String::new()
                } else {
                    format!(", which contains '{component}'")
                };
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1319",
                        format!(
                            "'{}' needs a JSON-serializable type for type parameter '{}', found '{}'{}",
                            callee, param, bound, detail
                        ),
                        &site.file,
                        site.span,
                    )
                    .with_help(
                        HELP,
                    ),
                );
            }
        }
        self.generic_call_sites = sites;
    }

    /// The first part of `ty` without a JSON form: `ty` itself, a field, a payload,
    /// an element of a tuple or a borrowed value. The type parameters in
    /// `type_params` go into `reached` instead.
    fn json_blocking_component(
        &self,
        ty: &str,
        type_params: &BTreeSet<String>,
        seen: &mut BTreeSet<String>,
        reached: &mut BTreeSet<String>,
    ) -> Option<String> {
        let ty = self.normalize_type(ty);
        if type_params.contains(&ty) {
            reached.insert(ty);
            return None;
        }
        if !seen.insert(ty.clone()) {
            return None;
        }
        let base = base_type_name(&ty);
        let short = Self::unqualified_name(base);
        let (structure, choice) = match base.rsplit_once('.') {
            Some((module, name)) => {
                let key = (module.to_string(), name.to_string());
                (
                    self.resolution.module_struct_infos.get(&key),
                    self.resolution.module_enum_infos.get(&key),
                )
            }
            None => (
                self.resolution.structs.get(base),
                self.resolution.enums.get(base),
            ),
        };
        if matches!(base, "Fn" | "Async" | "Vec" | "std.vec.Vec")
            || parse_dyn_trait_name(base).is_some()
            || structure.is_some_and(|info| is_std_handle(short, info))
        {
            return Some(ty);
        }
        // In JSON a box is the value in it.
        let is_transparent =
            matches!(base, "Tuple" | "Ref" | "RefMut") || self.box_contents(&ty).is_some();
        let parts = if is_transparent {
            extract_generic_args(&ty).unwrap_or_default()
        } else {
            let (generics, parts): (&[String], Vec<_>) = match (structure, choice) {
                (Some(info), _) => (&info.generics, info.fields.values().collect()),
                (None, Some(info)) => (&info.generics, info.variants.values().flatten().collect()),
                (None, None) => return None,
            };
            let parts = parts.into_iter().map(|ty| (String::new(), *ty));
            let parts = self.applied_parts(&ty, generics, parts);
            parts.into_iter().map(|(_, ty)| ty).collect()
        };
        let mut first = None;
        for part in &parts {
            let found = self.json_blocking_component(part, type_params, seen, reached);
            first = first.or(found);
        }
        first
    }
}
