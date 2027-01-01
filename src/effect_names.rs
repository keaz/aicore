//! How a module writes the effects of its functions, for help texts, fixes and
//! `liyana suggest-effects`: `db` when that is clear, the path `app.storage.db`
//! when it is not, and the imports that the names need.

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::Visibility;
use crate::effects::{order, KNOWN_EFFECTS};
use crate::ir;
use crate::type_names::written;
use crate::typecheck::ROOT_MODULE;

struct Declared {
    /// The name in the program.
    checked: String,
    module: String,
    visibility: Visibility,
}

/// The declared effects of a program by their written names.
#[derive(Default)]
pub(crate) struct EffectIndex {
    declared: BTreeMap<String, Vec<Declared>>,
}

/// Effects the way one module writes them.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct EffectNames {
    /// In the order of a clause.
    pub(crate) names: Vec<String>,
    /// The name for each effect of the program.
    pub(crate) written: BTreeMap<String, String>,
    /// The modules that the names need and the file does not import.
    pub(crate) imports: BTreeSet<String>,
}

impl EffectNames {
    pub(crate) fn list(&self) -> String {
        self.names.join(", ")
    }

    /// The names of the program, for a message.
    pub(crate) fn list_of_program(&self) -> String {
        let mut names: Vec<_> = self.written.keys().map(String::as_str).collect();
        names.sort_by(|a, b| order(a, b));
        names.join(", ")
    }

    /// ` and add `import app.storage;`` for the end of a help text.
    pub(crate) fn and_imports(&self) -> String {
        let imports = self.imports.iter();
        let imports: Vec<_> = imports.map(|it| format!("`import {it};`")).collect();
        match imports.is_empty() {
            true => String::new(),
            false => format!(" and add {}", imports.join(" ")),
        }
    }
}

impl EffectIndex {
    pub(crate) fn new(program: &ir::Program, item_modules: &[Option<Vec<String>>]) -> Self {
        let mut declared: BTreeMap<String, Vec<Declared>> = BTreeMap::new();
        for (index, item) in program.items.iter().enumerate() {
            let ir::Item::Effect(def) = item else {
                continue;
            };
            let module = item_modules.get(index).and_then(Option::as_ref);
            let module = module.or(program.module.as_ref());
            let name = written(&def.name).into_owned();
            declared.entry(name).or_default().push(Declared {
                checked: def.name.clone(),
                module: module.map_or_else(|| ROOT_MODULE.to_string(), |path| path.join(".")),
                visibility: def.visibility,
            });
        }
        Self { declared }
    }

    /// The effect that a person means with `name` in a type for a tool: `db`, or
    /// `storage.db` when several modules declare one. The checker knows it by the
    /// result.
    pub(crate) fn meant_by<'n>(&'n self, name: &'n str) -> Option<&'n str> {
        if KNOWN_EFFECTS.contains(&name) {
            return Some(name);
        }
        let (module, short) = match name.rsplit_once('.') {
            Some((module, short)) => (Some(module), short),
            None => (None, name),
        };
        let mut same_name = self.declared.get(short)?.iter();
        let found = same_name.find(|it| module.is_none_or(|module| it.module == module))?;
        Some(&found.checked)
    }

    /// The names of `effects` in a clause of `module`, which has `imports`.
    pub(crate) fn names_in<'e>(
        &self,
        effects: impl IntoIterator<Item = &'e String>,
        module: &str,
        imports: &BTreeSet<String>,
    ) -> EffectNames {
        let found: Vec<(&String, Option<&Declared>)> = effects
            .into_iter()
            .map(|effect| {
                let same_name = self.declared.get(written(effect).as_ref());
                let mut same_name = same_name.into_iter().flatten();
                (effect, same_name.find(|it| it.checked == *effect))
            })
            .collect();
        // A new import can make a short name unclear.
        let modules = found.iter().filter_map(|(_, declared)| *declared);
        let modules: BTreeSet<&String> = modules.map(|it| &it.module).collect();
        let is_near = |declared: &Declared| {
            declared.module == module
                || declared.visibility != Visibility::Private
                    && (imports.contains(&declared.module) || modules.contains(&declared.module))
        };
        let mut names = EffectNames::default();
        for (effect, declared) in found {
            let Some(declared) = declared else {
                names.written.insert(effect.clone(), effect.clone());
                continue;
            };
            let name = written(effect).into_owned();
            let is_own = declared.module == module;
            let same_name = self.declared.get(&name).into_iter().flatten();
            let is_clear = is_own || same_name.filter(|it| is_near(it)).count() < 2;
            let new = match is_clear {
                true => name,
                false => format!("{}.{name}", declared.module),
            };
            names.written.insert(effect.clone(), new);
            if !is_own && !imports.contains(&declared.module) {
                names.imports.insert(declared.module.clone());
            }
        }
        names.names = names.written.values().cloned().collect();
        names.names.sort_by(|a, b| order(a, b));
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::type_names::separate_name;

    fn index(effects: &[(&str, &str, Visibility)]) -> EffectIndex {
        let mut index = EffectIndex::default();
        for (module, name, visibility) in effects {
            let same = effects.iter().filter(|(_, other, _)| other == name);
            let declared = index.declared.entry(name.to_string()).or_default();
            declared.push(Declared {
                checked: match same.count() {
                    1 => name.to_string(),
                    _ => separate_name(name, module),
                },
                module: module.to_string(),
                visibility: *visibility,
            });
        }
        index
    }

    fn names(index: &EffectIndex, effects: &[&str], imports: &[&str]) -> (String, Vec<String>) {
        let effects: Vec<String> = effects.iter().map(|it| it.to_string()).collect();
        let imports = imports.iter().map(|it| it.to_string()).collect();
        let found = index.names_in(&effects, "app.main", &imports);
        (found.list(), found.imports.into_iter().collect())
    }

    #[test]
    fn a_name_has_a_path_only_when_it_needs_one() {
        use Visibility::{Private, Public};
        let one = index(&[
            ("app.storage", "db", Public),
            ("app.main", "audit", Private),
        ]);
        let add = |module: &str| vec![module.to_string()];
        assert_eq!(
            names(&one, &["io", "db", "audit"], &["app.storage"]),
            ("audit, db, io".to_string(), Vec::new())
        );
        assert_eq!(
            names(&one, &["db", "io"], &["std.io"]),
            ("db, io".to_string(), add("app.storage"))
        );

        let two = index(&[
            ("app.storage", "db", Public),
            ("app.billing", "db", Public),
            ("app.cache", "db", Private),
        ]);
        let storage = separate_name("db", "app.storage");
        let billing = separate_name("db", "app.billing");
        assert_eq!(
            names(&two, &[&storage], &["app.storage", "app.cache"]),
            ("db".to_string(), Vec::new())
        );
        assert_eq!(
            names(&two, &[&storage, &billing], &["app.storage"]),
            (
                "app.billing.db, app.storage.db".to_string(),
                add("app.billing")
            )
        );
        assert_eq!(
            names(&two, &[&storage], &["app.billing"]),
            ("app.storage.db".to_string(), add("app.storage"))
        );

        let own = index(&[("app.main", "db", Private), ("app.storage", "db", Public)]);
        let (mine, other) = (
            separate_name("db", "app.main"),
            separate_name("db", "app.storage"),
        );
        assert_eq!(
            names(&own, &[&mine, &other], &["app.storage"]),
            ("db, app.storage.db".to_string(), Vec::new())
        );
    }
}
