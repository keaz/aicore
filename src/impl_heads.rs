//! What the head of an `impl` names: a trait or a type.
//!
//! `impl[T] Show[Stack[T]] { .. }` and `impl[T] Stack[T] { .. }` have one form, and
//! only the name of the head tells them apart. A module cannot have a trait and a
//! type with one name, so its own declaration decides first. Then the modules that
//! it imports decide, and then all others. Where a trait and a type are equally
//! near, the head is the trait, and a path (`shapes.Stack[T]`) says it otherwise.

use std::collections::BTreeSet;

use crate::ast::{self, decode_internal_type_alias};
use crate::type_names::{Modules, Names};

/// Whether the name of the head can be one of a type. An `impl` without a block says
/// that a type has a trait.
fn can_be_inherent(def: &ast::ImplDef) -> bool {
    !def.is_inherent && def.has_block && !def.trait_args.is_empty()
}

/// Makes `def` the inherent `impl` of the type that its head names.
fn make_inherent(def: &mut ast::ImplDef) {
    let args = std::mem::take(&mut def.trait_args);
    def.target = Some(ast::TypeExpr {
        kind: ast::TypeKind::Named {
            name: def.trait_name.clone(),
            args,
        },
        span: def.head,
    });
    def.is_inherent = true;
}

/// The name of the type that `item` declares.
fn declared_type(item: &ast::Item) -> Option<&str> {
    match item {
        ast::Item::Struct(def) => Some(&def.name),
        ast::Item::Enum(def) => Some(&def.name),
        ast::Item::Function(func) => decode_internal_type_alias(&func.name),
        ast::Item::Trait(_) | ast::Item::Impl(_) | ast::Item::Effect(_) => None,
    }
}

/// Decides for the items of one file, as far as its own types tell.
pub(crate) fn decide_in_file(items: &mut [ast::Item]) {
    let is_open = |item: &ast::Item| matches!(item, ast::Item::Impl(def) if can_be_inherent(def));
    if !items.iter().any(is_open) {
        return;
    }
    let types: BTreeSet<String> = (items.iter())
        .filter_map(declared_type)
        .map(str::to_string)
        .collect();
    for item in items.iter_mut().filter(|item| is_open(item)) {
        if let ast::Item::Impl(def) = item {
            if types.contains(&def.trait_name) {
                make_inherent(def);
            }
        }
    }
}

/// Decides for the items of a loaded program, where the types of all modules are
/// known.
pub(crate) fn decide(program: &mut ast::Program, modules: &Modules) {
    let types: BTreeSet<&str> = program.items.iter().filter_map(declared_type).collect();
    let is_open = |item: &ast::Item| {
        let ast::Item::Impl(def) = item else {
            return false;
        };
        let name = def.trait_name.rsplit('.').next().unwrap_or_default();
        can_be_inherent(def) && (types.contains(name) || crate::type_names::is_prelude_type(name))
    };
    let open: Vec<usize> = (program.items.iter().enumerate())
        .filter(|(_, item)| is_open(item))
        .map(|(index, _)| index)
        .collect();
    if open.is_empty() {
        return;
    }
    let mut names = Names::collect(program, modules);
    let mut inherent = Vec::new();
    for index in open {
        let module = names.module_of(index);
        names.enter(module);
        if let ast::Item::Impl(def) = &program.items[index] {
            if names.is_type_head(&def.trait_name) {
                inherent.push(index);
            }
        }
    }
    for index in inherent {
        if let ast::Item::Impl(def) = &mut program.items[index] {
            make_inherent(def);
        }
    }
}
