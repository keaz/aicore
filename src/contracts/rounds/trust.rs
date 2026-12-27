//! The structs whose `invariant` is true wherever a function gets one.
//!
//! The program checks an invariant after each change, and a panic stops it when the
//! invariant is false. So other code never sees a broken struct, with two exceptions:
//!
//! - A `drop` method that the panic runs. It can also hand the struct to code that has
//!   nothing to do with it, for example with a channel. So the types decide, and not the
//!   calls: no `drop` method of the program may get a value with such a struct in it.
//! - The code that opens a lock again with `clear_panic` or `clear_rwlock_panic`.
//!
//! What the walk does not know counts as an exception. A package that is checked alone does
//! not see the programs that use it, so a proof that needs an invariant names it.

use std::collections::{BTreeMap, BTreeSet};

use super::types::{split, TUPLE};
use super::{each_expr, each_expr_of_block, Known, Scope, Walk, Way};
use crate::const_eval::IntKind;
use crate::ir;

/// Parts of the names of the functions of `std` that open a lock after a panic. They call the
/// intrinsic function, which has the first part in its name.
const OPENERS: [&str; 2] = ["clear_panic", "clear_rwlock_panic"];
/// The types with nothing in them, and those with only the values of their arguments.
const PLAIN: [&str; 8] = [
    "()", "Unit", "Bool", "Char", "Float", "Float32", "Float64", "String",
];
const HOLDERS: [&str; 7] = ["Vec", "Map", "Set", "Box", "Ref", "RefMut", TUPLE];
/// A type with more types in it than this counts as one that can hold each struct.
const MAX_TYPES: usize = 2_000;

/// The structs with an invariant that a walk about places can count on.
pub(super) fn trusted_structs<'p>(scope: &Scope<'p>) -> BTreeSet<&'p str> {
    if scope.with_invariant.is_empty() || opens_a_lock(scope.program) {
        return BTreeSet::new();
    }
    let Some(dropped) = types_in_drop_methods(scope) else {
        return BTreeSet::new();
    };
    // Two types with the same name are in two modules.
    let mut declared: BTreeMap<&str, usize> = BTreeMap::new();
    for item in &scope.program.items {
        let name = match item {
            ir::Item::Struct(def) => &def.name,
            ir::Item::Enum(def) => &def.name,
            _ => continue,
        };
        *declared.entry(name).or_default() += 1;
    }
    let names = scope.with_invariant.keys().copied();
    names
        .filter(|name| declared.get(name) == Some(&1) && !dropped.contains(*name))
        .collect()
}

/// Whether a panic that is over can leave a place without a value where the program can read
/// it: a `Box`, a closure or a `dyn` value in a `drop` method or behind a lock.
pub(crate) fn has_empty_places(program: &ir::Program) -> bool {
    // A type with a function or a `dyn` value in it is `None`.
    let dropped = || types_in_drop_methods(&Scope::of_program(program));
    opens_a_lock(program) || dropped().is_none_or(|names| names.contains("Box"))
}

/// Whether code of the program names a function that opens a lock after a panic.
fn opens_a_lock(program: &ir::Program) -> bool {
    let functions = program.items.iter().flat_map(|item| item.functions());
    // Who calls one of these functions is found by its name.
    let mut others = functions.filter(|func| !opens(&func.name));
    others.any(|func| {
        let mut found = false;
        each_expr_of_block(&func.body, &mut |expr| names_an_opener(expr, &mut found));
        found
    })
}

fn opens(name: &str) -> bool {
    OPENERS.iter().any(|opener| name.contains(opener))
}

fn names_an_opener(expr: &ir::Expr, found: &mut bool) {
    *found |= match &expr.kind {
        ir::ExprKind::Var(name) => opens(name),
        ir::ExprKind::FieldAccess { field, .. } => opens(field),
        _ => false,
    };
    each_expr(expr, &mut |expr| names_an_opener(expr, found));
}

/// The names of all types in the values that `drop` methods get, or `None` when such a
/// value can have any type in it.
fn types_in_drop_methods(scope: &Scope) -> Option<BTreeSet<String>> {
    let mut waiting = Vec::new();
    for item in &scope.program.items {
        let ir::Item::Impl(def) = item else {
            continue;
        };
        if !def.is_inherent && def.trait_name.rsplit('.').next() == Some("Drop") {
            waiting.push(scope.type_name(*def.trait_args.first()?)?.to_string());
        }
    }
    let mut seen = BTreeSet::new();
    let mut names = BTreeSet::new();
    while let Some(ty) = waiting.pop() {
        if !seen.insert(ty.clone()) {
            continue;
        }
        let (name, args) = split(&ty);
        let types = scope.names();
        if seen.len() > MAX_TYPES || types.is_parameter(name) {
            return None;
        }
        // A handle such as `Mutex[T]` has only a number in its fields.
        waiting.extend(args.iter().map(|it| it.to_string()));
        names.insert(name.to_string());
        if let Some(fields) = scope.fields_of(name) {
            for field in fields {
                waiting.push(scope.type_of_field(&ty, &field.name)?);
            }
        } else if let Some(variants) = types.variants_of(name) {
            for variant in variants.iter().filter(|it| it.payload.is_some()) {
                waiting.push(scope.type_in_variant(&ty, &variant.name)?);
            }
        } else {
            // A function, a `dyn` value and each type that is not known here.
            let is_known = IntKind::from_type_name(name).is_some()
                || PLAIN.contains(&name)
                || HOLDERS.contains(&name);
            is_known.then_some(())?;
        }
    }
    Some(names)
}

impl<'p> Scope<'p> {
    pub(in crate::contracts) fn trusted(&self) -> &BTreeSet<&'p str> {
        self.trusted.get_or_init(|| trusted_structs(self))
    }
}

impl Walk<'_, '_> {
    /// Counts on the invariant of `value`, which the function did not make itself, when the
    /// walk may do it. Otherwise it only notes that there is such a value.
    pub(super) fn rely_on_invariant(&mut self, way: &mut Way, value: &Known, ty: &str) {
        if self.talk.is_none() || self.scope.with_invariant.is_empty() {
            return;
        }
        let Some(&name) = self.scope.trusted().get(split(ty).0) else {
            return;
        };
        let Some(talk) = &mut self.talk else {
            return;
        };
        talk.met.insert(name.to_string());
        if talk.counts_on.contains(name) {
            self.keep_invariant(way, value);
        }
    }
}
