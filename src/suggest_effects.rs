use std::collections::BTreeMap;

use serde::Serialize;

use crate::ast::{decode_internal_const, decode_internal_type_alias};
use crate::driver::FrontendOutput;
use crate::effect_names::EffectIndex;
use crate::effects::{is_control_effect, order};
use crate::fn_effects::is_variable;
use crate::ir;
use crate::type_names::shown_string;
use crate::typecheck::ROOT_MODULE;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SuggestEffectsResponse {
    pub suggestions: Vec<FunctionEffectSuggestion>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FunctionEffectSuggestion {
    pub function: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    pub current_effects: Vec<String>,
    pub required_effects: Vec<String>,
    pub missing_effects: Vec<String>,
    pub current_capabilities: Vec<String>,
    pub required_capabilities: Vec<String>,
    pub missing_capabilities: Vec<String>,
    pub reason: BTreeMap<String, String>,
    pub capability_reason: BTreeMap<String, String>,
    /// The modules that the names above need and the file does not import.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing_imports: Vec<String>,
}

pub fn analyze(front: &FrontendOutput) -> SuggestEffectsResponse {
    let mut functions = collect_user_functions(front);
    functions.sort_by(|(left, left_module), (right, right_module)| {
        (&left.name, left_module).cmp(&(&right.name, right_module))
    });
    let mut module_by_symbol = BTreeMap::new();
    for ((module, _), info) in &front.resolution.module_function_infos {
        module_by_symbol
            .entry(info.symbol)
            .or_insert(module.clone());
    }

    let effect_index = EffectIndex::new(&front.ir, &front.item_modules);
    let mut suggestions = Vec::new();
    for (function, module) in functions {
        let function_key = module_by_symbol
            .get(&function.symbol)
            .map(|module| qualified_function_key(module, &function.name))
            .unwrap_or_else(|| function.name.clone());
        let current = function
            .effects
            .iter()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        let required = front
            .typecheck
            .function_effect_usage
            .get(&function_key)
            .or_else(|| {
                lookup_function_entry(&front.typecheck.function_effect_usage, &function.name)
            })
            .cloned()
            .unwrap_or_else(|| current.clone());
        let missing = required.difference(&current).cloned().collect::<Vec<_>>();
        let current_capabilities = function
            .capabilities
            .iter()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        // `panic` and `diverge` grant no authority: `capabilities { panic }` is `E2007`. An
        // effect variable is no capability either (`E2019`).
        let required_capabilities = (required.iter())
            .filter(|effect| !is_control_effect(effect) && !is_variable(effect))
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        let missing_capabilities = required_capabilities
            .difference(&current_capabilities)
            .cloned()
            .collect::<Vec<_>>();
        if missing.is_empty() && missing_capabilities.is_empty() {
            continue;
        }

        let own = module.as_deref().unwrap_or(ROOT_MODULE);
        let imports = front.resolution.module_imports.get(own);
        let all = (current.iter().chain(&required)).chain(&current_capabilities);
        let names = effect_index.names_in(all, own, imports.unwrap_or(&front.resolution.imports));
        let name_of = |effect: &String| shown_string(names.written[effect].clone());
        let written = |effects: Vec<String>| -> Vec<String> {
            let mut written: Vec<String> = effects.iter().map(name_of).collect();
            written.sort_by(|a, b| order(a, b));
            written
        };
        let reasons_for_function = front
            .typecheck
            .function_effect_reasons
            .get(&function_key)
            .or_else(|| {
                lookup_function_entry(&front.typecheck.function_effect_reasons, &function.name)
            });
        let reason = required
            .iter()
            .map(|effect| {
                let chain = reasons_for_function
                    .and_then(|by_effect| by_effect.get(effect))
                    .cloned()
                    .unwrap_or_else(|| vec![function.name.clone()]);
                (
                    name_of(effect),
                    chain
                        .into_iter()
                        .map(|node| display_function_name(&node))
                        .collect::<Vec<_>>()
                        .join(" -> "),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let capability_reason = required_capabilities
            .iter()
            .map(|capability| {
                let chain = reasons_for_function
                    .and_then(|by_effect| by_effect.get(capability))
                    .cloned()
                    .unwrap_or_else(|| vec![function.name.clone()]);
                (
                    name_of(capability),
                    chain
                        .into_iter()
                        .map(|node| display_function_name(&node))
                        .collect::<Vec<_>>()
                        .join(" -> "),
                )
            })
            .collect::<BTreeMap<_, _>>();

        suggestions.push(FunctionEffectSuggestion {
            function: function.name.clone(),
            module,
            current_effects: written(Vec::from_iter(current)),
            required_effects: written(Vec::from_iter(required)),
            missing_effects: written(missing),
            current_capabilities: written(Vec::from_iter(current_capabilities)),
            required_capabilities: written(Vec::from_iter(required_capabilities)),
            missing_capabilities: written(missing_capabilities),
            reason,
            capability_reason,
            missing_imports: names.imports.into_iter().collect(),
        });
    }

    SuggestEffectsResponse { suggestions }
}

fn lookup_function_entry<'a, T>(
    map: &'a BTreeMap<String, T>,
    function_name: &str,
) -> Option<&'a T> {
    if let Some(entry) = map.get(function_name) {
        return Some(entry);
    }

    let suffix = format!(".{function_name}");
    let mut matches = map
        .iter()
        .filter_map(|(key, value)| key.ends_with(&suffix).then_some(value));
    let first = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(first)
}

fn qualified_function_key(module: &str, name: &str) -> String {
    if module == "<root>" {
        name.to_string()
    } else {
        format!("{module}::{name}")
    }
}

/// The name of a function without its module. A `drop` method has the name of its type in
/// front, because no code names it: `Lease::drop`.
fn display_function_name(name: &str) -> String {
    let mut segments = name.rsplit("::");
    let function = segments.next().unwrap_or(name);
    match segments.next() {
        Some(ty) if function == "drop" && ty.starts_with(char::is_uppercase) => {
            format!("{ty}::drop")
        }
        _ => function.to_string(),
    }
}

fn collect_user_functions(front: &FrontendOutput) -> Vec<(&ir::Function, Option<String>)> {
    front
        .package_items()
        .filter_map(|(index, module)| {
            let ir::Item::Function(func) = &front.ir.items[index] else {
                return None;
            };
            if decode_internal_type_alias(&func.name).is_some()
                || decode_internal_const(&func.name).is_some()
            {
                return None;
            }
            Some((func, module))
        })
        .collect::<Vec<_>>()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use crate::driver::{run_frontend_with_options, FrontendOptions};
    use crate::suggest_effects::analyze;

    #[test]
    fn suggest_effects_reports_multi_level_transitive_paths() {
        let project = tempdir().expect("temp project");
        let source_path = project.path().join("main.aic");
        fs::write(
            &source_path,
            concat!(
                "module suggest.effect_inference;\n",
                "import std.io;\n",
                "fn leaf() -> () effects { io } {\n",
                "    print_int(1)\n",
                "}\n",
                "fn middle() -> () {\n",
                "    leaf()\n",
                "}\n",
                "fn top() -> Int {\n",
                "    middle();\n",
                "    0\n",
                "}\n",
            ),
        )
        .expect("write source");

        let front = run_frontend_with_options(&source_path, FrontendOptions { offline: false })
            .expect("frontend");
        let first = analyze(&front);
        let second = analyze(&front);
        assert_eq!(first, second, "suggestions must be deterministic");

        let middle = first
            .suggestions
            .iter()
            .find(|entry| entry.function == "middle")
            .expect("middle suggestion");
        assert_eq!(middle.current_effects, Vec::<String>::new());
        assert_eq!(middle.required_effects, vec!["io".to_string()]);
        assert_eq!(middle.missing_effects, vec!["io".to_string()]);
        assert_eq!(middle.current_capabilities, Vec::<String>::new());
        assert_eq!(middle.required_capabilities, vec!["io".to_string()]);
        assert_eq!(middle.missing_capabilities, vec!["io".to_string()]);
        assert_eq!(
            middle.reason.get("io").map(String::as_str),
            Some("middle -> leaf")
        );
        assert_eq!(
            middle.capability_reason.get("io").map(String::as_str),
            Some("middle -> leaf")
        );

        let top = first
            .suggestions
            .iter()
            .find(|entry| entry.function == "top")
            .expect("top suggestion");
        assert_eq!(top.current_effects, Vec::<String>::new());
        assert_eq!(top.required_effects, vec!["io".to_string()]);
        assert_eq!(top.missing_effects, vec!["io".to_string()]);
        assert_eq!(top.current_capabilities, Vec::<String>::new());
        assert_eq!(top.required_capabilities, vec!["io".to_string()]);
        assert_eq!(top.missing_capabilities, vec!["io".to_string()]);
        assert_eq!(
            top.reason.get("io").map(String::as_str),
            Some("top -> middle -> leaf")
        );
        assert_eq!(
            top.capability_reason.get("io").map(String::as_str),
            Some("top -> middle -> leaf")
        );
    }

    #[test]
    fn control_effects_are_never_suggested_as_capabilities() {
        let project = tempdir().expect("temp project");
        let source_path = project.path().join("main.aic");
        fs::write(
            &source_path,
            concat!(
                "module suggest.control_effects;\n",
                "import std.io;\n",
                "fn declared() -> Int effects { panic } { panic(\"no\") }\n",
                "fn fails() -> Int { print_int(1); panic(\"no\") }\n",
                "fn forever() -> () { loop { () } }\n",
            ),
        )
        .expect("write source");

        let front = run_frontend_with_options(&source_path, FrontendOptions { offline: false })
            .expect("frontend");
        let response = analyze(&front);
        let functions: Vec<_> = response.suggestions.iter().map(|it| &it.function).collect();
        assert_eq!(functions, ["fails", "forever"], "`declared` is complete");

        let fails = &response.suggestions[0];
        assert_eq!(fails.missing_effects, ["io", "panic"]);
        assert_eq!(fails.required_capabilities, ["io"]);
        assert_eq!(fails.missing_capabilities, ["io"]);
        assert_eq!(fails.capability_reason.keys().collect::<Vec<_>>(), ["io"]);

        let forever = &response.suggestions[1];
        assert_eq!(forever.missing_effects, ["diverge"]);
        assert!(forever.required_capabilities.is_empty());
        assert!(forever.missing_capabilities.is_empty());
        assert!(forever.capability_reason.is_empty());
    }
}
