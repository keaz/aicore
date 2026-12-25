//! `#[derive(..)]`: the traits that the declaration of a type asks for.
//!
//! A derived trait is a rule and not an `impl` block: a type has the trait when
//! all its fields and payloads have it, as a tuple does. The parser reads the
//! names, `typecheck/derives.rs` checks that the trait can be derived, and the
//! code generator makes the functions (`codegen/generator_traits.rs`).

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{
    struct_variant_payload_name, Attribute, AttributeArg, AttributeValueKind, StructShape,
};
use crate::core_traits::CoreTrait;
use crate::ir;
use crate::span::Span;

pub const DERIVE: &str = "derive";

/// The names that `#[derive(..)]` knows. They mean the traits of `std`, also when
/// the program has a trait with the name.
pub fn known_names() -> impl Iterator<Item = &'static str> {
    CoreTrait::ALL.into_iter().map(CoreTrait::name)
}

/// The names in the `#[derive(..)]` attributes, with their places.
pub fn names(attrs: &[Attribute]) -> impl Iterator<Item = (&str, Span)> {
    let derives = attrs.iter().filter(|attr| attr.name == DERIVE);
    derives
        .flat_map(|attr| &attr.args)
        .filter_map(|arg| match arg {
            AttributeArg::Positional(value) => match &value.kind {
                AttributeValueKind::Ident(name) => Some((name.as_str(), value.span)),
                _ => None,
            },
            AttributeArg::Named { .. } => None,
        })
}

/// The core traits in the `#[derive(..)]` attributes, with their places.
pub fn core_traits(attrs: &[Attribute]) -> impl Iterator<Item = (CoreTrait, Span)> + '_ {
    names(attrs).filter_map(|(name, span)| Some((CoreTrait::from_name(name)?, span)))
}

/// Whether a refinement type (`type Port = Int where ..`) has the trait when its base
/// has it. A value of the base can break the condition, so a function that makes values
/// from nothing is not one of the type.
pub fn is_of_base(core: CoreTrait) -> bool {
    core != CoreTrait::Arbitrary
}

/// The derived core traits of the structs and enums of a program. A refinement type
/// counts as one that derives the traits of its base; the type checker knows which of
/// them the base has.
#[derive(Debug, Clone, Default)]
pub struct Derives(BTreeMap<String, BTreeSet<CoreTrait>>);

impl Derives {
    pub fn of(program: &ir::Program) -> Self {
        let mut derives = BTreeMap::new();
        for item in &program.items {
            let (name, attrs) = match item {
                ir::Item::Struct(def) => (&def.name, &def.attrs),
                ir::Item::Enum(def) => (&def.name, &def.attrs),
                _ => continue,
            };
            let mut traits: BTreeSet<_> = core_traits(attrs).map(|(core, _)| core).collect();
            if matches!(item, ir::Item::Struct(def) if def.shape == StructShape::Refined) {
                traits.extend(CoreTrait::ALL.into_iter().filter(|core| is_of_base(*core)));
            }
            if traits.is_empty() {
                continue;
            }
            if let ir::Item::Enum(def) = item {
                // The fields of `Move { x: Int }` are in a struct of their own.
                let payloads = def
                    .variants
                    .iter()
                    .map(|variant| struct_variant_payload_name(name, &variant.name));
                derives.extend(payloads.map(|payload| (payload, traits.clone())));
            }
            derives.insert(name.clone(), traits);
        }
        Self(derives)
    }

    /// Whether the declaration of the type `base` asks for the trait. `base` has no
    /// module path and no type arguments.
    pub fn has(&self, core: CoreTrait, base: &str) -> bool {
        self.0
            .get(base)
            .is_some_and(|traits| traits.contains(&core))
    }
}
