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

    /// The name of the method `method` of an `impl` of a trait for the type `owner`.
    /// For `impl[T] Show[T]` the owner is a type parameter, which a type of the
    /// program can have the name of, so the trait stands in its place.
    pub(super) fn take_method(
        &mut self,
        module: &Module,
        trait_name: &str,
        generics: &[ir::GenericParam],
        owner: &str,
        method: &str,
    ) -> String {
        match generics.iter().any(|param| param.name == owner) {
            true => self.generate(module, trait_name, method),
            false => self.take(module, owner, method),
        }
    }
}

impl Builder {
    /// Gives each method of a trait in `items` a name of its own, and each inherent
    /// method of `impl Stack[Int]` with the name of one of `impl Stack[String]`. Two
    /// inherent methods with one name of `impl Stack` stay an error (`E1100`).
    /// `modules` has the modules of the items.
    pub(super) fn separate_methods(
        &mut self,
        items: &mut [ir::Item],
        modules: &[Module],
    ) -> TakenNames {
        let mut taken = TakenNames(BTreeSet::new());
        for (item, module) in items.iter().zip(modules) {
            if let ir::Item::Function(func) = item {
                taken.0.insert((module.clone(), func.name.clone()));
            }
        }
        // Which of the methods so far are for a type with type arguments.
        let mut inherent: BTreeMap<(&Module, String), bool> = BTreeMap::new();
        for (item, module) in items.iter_mut().zip(modules) {
            let ir::Item::Impl(def) = item else {
                continue;
            };
            if !def.is_inherent {
                continue;
            }
            let has_args = (def.target).is_some_and(|ty| self.type_text(ty).contains('['));
            let mut own = Vec::new();
            for method in &mut def.methods {
                let key = (module, method.name.clone());
                let is_other = (inherent.get(&key)).is_some_and(|other| has_args || *other);
                if let Some((owner, name)) = method.name.rsplit_once("::").filter(|_| is_other) {
                    let new = taken.generate(module, owner, name);
                    self.rename_method(method, new);
                } else {
                    taken.0.insert((module.clone(), method.name.clone()));
                }
                own.push(key);
            }
            for key in own {
                *inherent.entry(key).or_default() |= has_args;
            }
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
                    None => taken.take_method(module, &def.trait_name, &def.generics, owner, name),
                };
                own.insert(name.to_string(), new.clone());
                self.rename_method(method, new);
            }
        }
        taken
    }

    fn rename_method(&mut self, method: &mut ir::Function, new: String) {
        if new != method.name {
            let index = self.symbols.partition_point(|it| it.id < method.symbol);
            self.symbols[index].name.clone_from(&new);
            method.name = new;
        }
    }
}
