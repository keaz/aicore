//! The names of the methods of `impl` blocks.
//!
//! A method is a function with the name `Type::method`. A module can have several
//! methods with one such name: two traits with a method `label`, one trait with
//! other type arguments (`Convert[Mile, Int]` and `Convert[Mile, String]`), and one
//! trait for `Vec[Int]` and `Vec[String]`. One of them gets the name, and the others
//! get a generated one, which a reader sees as the same name.

use std::collections::{BTreeMap, BTreeSet};

use super::{Builder, Module};
use crate::ir;
use crate::type_names::generated_name;

/// The names of the functions and methods of each module.
pub(super) struct TakenNames(BTreeSet<(Module, String)>);

impl TakenNames {
    /// A generated name for the function `method` of the type or trait `owner`.
    pub(super) fn generate(&mut self, module: &Module, owner: &str, method: &str) -> String {
        let mut number = 1;
        loop {
            let name = format!("{}::{method}", generated_name(owner, number));
            if self.0.insert((module.clone(), name.clone())) {
                return name;
            }
            number += 1;
        }
    }

    /// `owner::method`, or a generated name when the module has a function with
    /// that one.
    pub(super) fn take(&mut self, module: &Module, owner: &str, method: &str) -> String {
        let name = format!("{owner}::{method}");
        match self.0.insert((module.clone(), name.clone())) {
            true => name,
            false => self.generate(module, owner, method),
        }
    }
}

impl Builder {
    /// Gives each method of a trait in `items` a name of its own. An inherent method
    /// keeps its name, and two of them with one name stay an error (`E1100`).
    /// `modules` has the modules of the items.
    pub(super) fn separate_methods(
        &mut self,
        items: &mut [ir::Item],
        modules: &[Module],
    ) -> TakenNames {
        let mut taken = TakenNames(BTreeSet::new());
        for (item, module) in items.iter().zip(modules) {
            let functions = match item {
                ir::Item::Function(func) => std::slice::from_ref(func),
                ir::Item::Impl(def) if def.is_inherent => &def.methods,
                _ => &[],
            };
            let names = functions.iter().map(|it| (module.clone(), it.name.clone()));
            taken.0.extend(names);
        }
        for (item, module) in items.iter_mut().zip(modules) {
            let ir::Item::Impl(def) = item else {
                continue;
            };
            if def.is_inherent {
                continue;
            }
            // A second method with the name in one `impl` is an error (`E1108`).
            let mut own: BTreeMap<String, String> = BTreeMap::new();
            for method in &mut def.methods {
                let Some((owner, name)) = method.name.rsplit_once("::") else {
                    continue;
                };
                let new = match own.get(name) {
                    Some(new) => new.clone(),
                    None => taken.take(module, owner, name),
                };
                own.insert(name.to_string(), new.clone());
                if new != method.name {
                    let index = self.symbols.partition_point(|it| it.id < method.symbol);
                    self.symbols[index].name.clone_from(&new);
                    method.name = new;
                }
            }
        }
        taken
    }
}
