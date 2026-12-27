//! The semantic difference of two whole projects, for `aic review`.
//!
//! `aic diff --semantic` starts at one file and follows its imports. A project can have
//! several programs and tests, and a module that no program imports any more is still there.
//! So here the caller gives all files, with the programs that it compiled already.

use std::collections::BTreeMap;
use std::path::Path;

use super::members::{self, Item};
use super::{compare, Declarations, FunctionKey, SemanticChange};
use crate::ast::{self, Visibility};
use crate::driver::FrontendOutput;

/// What the files of one version declare.
#[derive(Default)]
pub(crate) struct Project(Declarations);

/// The file of a function and its start there.
pub(crate) type Place = (String, usize);

impl Project {
    /// Adds what a compiled program says about ownership. The programs come before the files.
    pub(crate) fn add_program(&mut self, front: &mut FrontendOutput) {
        self.0.modes.add(front);
        self.0.add_shares(front);
    }

    pub(crate) fn add_file(&mut self, file: &Path, module: &str, program: ast::Program) {
        self.0.add_file(file, module, program);
    }

    /// The changes from `old` to `self`.
    pub(crate) fn changes_since(&mut self, old: &mut Self) -> Vec<SemanticChange> {
        old.0.join_struct_variants();
        self.0.join_struct_variants();
        compare(&old.0, &self.0).changes
    }

    /// Whether code outside of the package can see what `change` is about.
    pub(crate) fn has_public(&self, change: &SemanticChange) -> bool {
        let module = &change.module;
        if !change.function.is_empty() {
            let key = FunctionKey {
                module: module.clone(),
                function: change.function.clone(),
            };
            let function = self.0.functions.get(&key);
            return function.is_some_and(|it| match &it.place {
                members::Place::Own => it.visibility == Visibility::Public,
                members::Place::Trait(name, _) => self.has_public_trait(module, name),
                members::Place::Impl(_) => true,
            });
        }
        let Some(name) = &change.item else {
            return self
                .0
                .effects
                .contains_key(&(module.clone(), change.effect.clone().unwrap_or_default()));
        };
        // `Point.x`, `Shape::Dot` or `Point`.
        let owner = name.split(['.', ':']).next().unwrap_or(name);
        let ty = self.0.types.get(&(module.clone(), owner.to_string()));
        if let Some(ty) = ty {
            return ty.is_public();
        }
        let items = self.0.items.iter();
        let mut items = items.filter(|((of, _, item), _)| of == module && item == name);
        items.any(|(_, item)| match item {
            Item::Constant {
                visibility,
                place: members::Place::Own,
                ..
            }
            | Item::Trait { visibility, .. } => *visibility == Visibility::Public,
            _ => true,
        })
    }

    fn has_public_trait(&self, module: &str, name: &str) -> bool {
        let key = (
            module.to_string(),
            members::ItemKind::Trait,
            name.to_string(),
        );
        matches!(self.0.items.get(&key), Some(Item::Trait { visibility, .. })
            if *visibility == Visibility::Public)
    }

    /// Where the functions are, by the module and the name in a [`SemanticChange`].
    pub(crate) fn places(&self) -> BTreeMap<(String, String), Place> {
        let functions = self.0.functions.iter();
        let places = functions.map(|(key, function)| {
            let FunctionKey {
                module,
                function: name,
            } = key.clone();
            ((module, name), (function.file.clone(), function.start))
        });
        places.collect()
    }
}
