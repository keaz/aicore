//! `#[derive(..)]` in the type checker: whether a trait can be derived for a type
//! (`E1360`), and whether all parts of the type have it (`E1359`).

use super::refinements::CONDITION_WITHOUT_RANGES;
use super::*;
use crate::span::Span;

/// More types than a program has in one value. Only a type that grows with each step has
/// so many.
const MAX_TYPES: usize = 10_000;

/// A field or payload in the declaration of a type.
struct Part {
    /// Such as "the field 'price'".
    label: String,
    ty: String,
    span: Span,
}

impl Checker<'_> {
    /// Whether the declaration of `ty` derives the trait.
    pub(super) fn is_derived(&self, core: CoreTrait, ty: &str) -> bool {
        let base = Self::unqualified_name(base_type_name(ty));
        self.derives.has(core, base)
    }

    pub(super) fn check_struct_derives(&mut self, def: &ir::StructDef) {
        if crate::derive::names(&def.attrs).next().is_some() {
            let parts = self.field_parts(def, "");
            self.check_derives(&def.name, &def.generics, &def.attrs, &parts);
        }
    }

    /// Checks the enum with the index `item` in the program.
    pub(super) fn check_enum_derives(&mut self, item: usize, def: &ir::EnumDef) {
        if crate::derive::names(&def.attrs).next().is_none() {
            return;
        }
        let mut parts = Vec::new();
        for variant in &def.variants {
            let Some(payload) = variant.payload.and_then(|ty| self.types.get(&ty)) else {
                continue;
            };
            let name = crate::ast::struct_variant_payload_name(&def.name, &variant.name);
            if Self::unqualified_name(base_type_name(payload)) == name {
                // The struct with the fields comes right after the enum.
                let fields = self.program.items[item..]
                    .iter()
                    .find_map(|item| match item {
                        ir::Item::Struct(fields) if fields.name == name => Some(fields),
                        _ => None,
                    });
                let of = format!(" of the variant '{}'", variant.name);
                parts.extend(fields.into_iter().flat_map(|it| self.field_parts(it, &of)));
                continue;
            }
            parts.push(Part {
                label: format!("the payload of the variant '{}'", variant.name),
                ty: self.normalize_type(payload),
                span: variant.span,
            });
        }
        self.check_derives(&def.name, &def.generics, &def.attrs, &parts);
    }

    /// The fields of a struct. `of` follows the name of each one.
    fn field_parts(&self, def: &ir::StructDef, of: &str) -> Vec<Part> {
        let fields = def.fields.iter().filter_map(|field| {
            Some(Part {
                label: format!("the field '{}'{of}", field.name),
                ty: self.normalize_type(self.types.get(&field.ty)?),
                span: field.span,
            })
        });
        fields.collect()
    }

    fn check_derives(
        &mut self,
        name: &str,
        generics: &[ir::GenericParam],
        attrs: &[crate::ast::Attribute],
        parts: &[Part],
    ) {
        let params: Vec<_> = generics.iter().map(|param| param.name.as_str()).collect();
        let ty = match params.is_empty() {
            true => name.to_string(),
            false => format!("{name}[{}]", params.join(", ")),
        };
        for (core, span) in crate::derive::core_traits(attrs) {
            let trait_name = core.name();
            if let Some(item) = self.written_impl_of(core, name) {
                self.report_derive_and_impl(core, &ty, span, item);
                continue;
            }
            if let Some((reason, help)) = self.derive_refusal(core, &ty) {
                let message = format!("cannot derive `{trait_name}` for '{ty}': {reason}");
                self.diagnostics
                    .push(Diagnostic::error("E1360", message, self.file, span).with_help(help));
                continue;
            }
            let gaps = parts.iter().filter_map(|part| {
                let gap = self.part_gap(core, &part.ty)?;
                Some((part, gap))
            });
            let gaps: Vec<_> = gaps.collect();
            let Some((first, reason)) = gaps.first() else {
                continue;
            };
            let others = match gaps.len() - 1 {
                0 => String::new(),
                1 => " and one other part".to_string(),
                count => format!(" and {count} other parts"),
            };
            let have = if gaps.len() == 1 { "has" } else { "have" };
            let message = format!(
                "cannot derive `{trait_name}` for '{ty}': {}{others} {have} no `{trait_name}`",
                first.label
            );
            let mut error = Diagnostic::error("E1359", message, self.file, span).with_help(reason);
            for (part, _) in &gaps {
                error.spans.push(DiagnosticSpan {
                    file: self.file.to_string(),
                    start: part.span.start,
                    end: part.span.end,
                    label: Some(format!("has no `{trait_name}`")),
                    ..DiagnosticSpan::default()
                });
            }
            self.diagnostics.push(error);
        }
    }

    fn report_derive_and_impl(&mut self, core: CoreTrait, ty: &str, span: Span, item: usize) {
        let Some(ir::Item::Impl(def)) = self.program.items.get(item) else {
            return;
        };
        let name = core.name();
        let message = format!("`{name}` is derived for '{ty}', which has an `impl {name}` too");
        let mut error = Diagnostic::error("E1351", message, self.file, span).with_help(format!(
            "remove `{name}` from `#[derive(..)]`, or remove the `impl`"
        ));
        error.spans.push(DiagnosticSpan {
            file: self.file_of_item(item),
            start: def.span.start,
            end: def.span.end,
            label: Some("the `impl`".to_string()),
            ..DiagnosticSpan::default()
        });
        self.diagnostics.push(error);
    }

    /// The first `impl` of the trait for the struct or enum `base`, with any type
    /// arguments.
    pub(super) fn written_impl_of(&self, core: CoreTrait, base: &str) -> Option<usize> {
        // A program can have a trait `Eq` of its own.
        if self.core_trait_of(core.name()) != Some(core) {
            return None;
        }
        let mut heads = self.impl_table.of_trait(core.name());
        heads.find(|head| head.is_for(base)).map(|head| head.item)
    }

    /// Why the trait cannot be derived for `ty`, whatever its parts have, with what
    /// to do instead.
    pub(super) fn derive_refusal(&self, core: CoreTrait, ty: &str) -> Option<(String, String)> {
        let base = Self::unqualified_name(base_type_name(ty));
        let written = || self.suggested_impl(core, ty);
        match core {
            CoreTrait::Eq | CoreTrait::Debug => None,
            CoreTrait::Ord | CoreTrait::Hash => {
                self.written_impl_of(CoreTrait::Eq, base)?;
                // `E1351` says which one of the two goes.
                if self.is_derived(CoreTrait::Eq, ty) {
                    return None;
                }
                let name = core.name();
                let agree = match core {
                    CoreTrait::Hash => "values that are equal need the same hash",
                    _ => "two values are equal when neither one is less",
                };
                Some((
                    format!("it has an `impl Eq`, and a derived `{name}` does not know its rule"),
                    format!("write both, because {agree}: {}", written()),
                ))
            }
            CoreTrait::Display => {
                let reason = if let Some(info) = self.core_struct(ty) {
                    match info.fields.len() {
                        1 => return None,
                        0 => "it has no field".to_string(),
                        count => format!("it has {count} fields, and not one"),
                    }
                } else {
                    let mut variants = self.core_enum(ty)?.variants.iter();
                    let (variant, _) = variants.find(|(_, payload)| payload.is_some())?;
                    format!("the variant '{variant}' has a payload")
                };
                Some((
                    reason,
                    format!(
                        "derive `Debug` for a text that shows all parts, or {}",
                        written()
                    ),
                ))
            }
            CoreTrait::Clone if self.is_marked_must_end(base) => Some((
                "it has `#[must_end(..)]`, and a copy would be a second value to end".to_string(),
                "remove `Clone`: a function takes the value over, or reads it where it is"
                    .to_string(),
            )),
            CoreTrait::Deserialize | CoreTrait::Arbitrary if self.is_marked_must_end(base) => {
                let why = match core {
                    CoreTrait::Arbitrary => "the test runner makes values and ends none",
                    _ => "an error in the JSON after the value would lose it",
                };
                Some((
                    format!("it has `#[must_end(..)]`, and {why}"),
                    format!(
                        "remove `{}`, and make the value from its data in a function of the program",
                        core.name()
                    ),
                ))
            }
            CoreTrait::Clone => {
                let mut dropped = self.drop_targets.iter();
                dropped
                    .find(|(target, _)| Self::unqualified_name(base_type_name(target)) == base)?;
                Some((
                    "it has a `drop` method, which would run for the value and for its copy"
                        .to_string(),
                    format!(
                        "give the copy what it needs for a `drop` of its own: {}",
                        written()
                    ),
                ))
            }
            CoreTrait::Serialize | CoreTrait::Deserialize => {
                let other = core.other_json_direction()?;
                self.written_impl_of(other, base)?;
                if self.is_derived(other, ty) {
                    return None;
                }
                let (name, other) = (core.name(), other.name());
                Some((
                    format!(
                        "it has an `impl {other}`, and a derived `{name}` does not know its form"
                    ),
                    format!(
                        "write both, because `from_json` reads what `to_json` writes: {}",
                        written()
                    ),
                ))
            }
            CoreTrait::Arbitrary => {
                let info = self.core_struct(ty);
                let info = info.filter(|it| it.invariant.is_some() && !self.has_known_ranges(ty));
                if let Some(info) = info {
                    let (reason, clause) = match info.shape.is_one_value() {
                        true => (CONDITION_WITHOUT_RANGES, "fulfill the condition"),
                        false => (
                            "it has an `invariant`, and a derived generator does not know it",
                            "keep the invariant",
                        ),
                    };
                    return Some((
                        reason.to_string(),
                        format!("make only values that {clause}: {}", written()),
                    ));
                }
                if self.can_be_made(ty) {
                    return None;
                }
                Some((
                    "each value of it needs another one first, so there is no first value"
                        .to_string(),
                    "give it a way to end: a variant without the type itself, or an `Option` or a `Vec` around it".to_string(),
                ))
            }
        }
    }

    /// Whether `arbitrary` can make a value of `ty` in a finite number of steps.
    fn can_be_made(&self, ty: &str) -> bool {
        let wanted = self.normalize_type(ty);
        let mut ways_of = BTreeMap::new();
        let mut left = vec![wanted.clone()];
        while let Some(ty) = left.pop() {
            if ways_of.len() > MAX_TYPES {
                // `E1337` says it.
                return true;
            }
            if !ways_of.contains_key(&ty) {
                let ways = self.ways_to_make(&ty);
                left.extend(ways.iter().flatten().cloned());
                ways_of.insert(ty, ways);
            }
        }
        let mut made = BTreeSet::new();
        loop {
            let is_new = |ty: &str, ways: &[Vec<String>], made: &BTreeSet<String>| {
                let is_made = |way: &Vec<String>| way.iter().all(|part| made.contains(part));
                !made.contains(ty) && ways.iter().any(is_made)
            };
            let new = ways_of.iter().filter(|(ty, ways)| is_new(ty, ways, &made));
            let new: Vec<_> = new.map(|(ty, _)| ty.clone()).collect();
            if new.is_empty() || made.contains(&wanted) {
                return made.contains(&wanted);
            }
            made.extend(new);
        }
    }

    /// The parts that each way to make a value of `ty` needs. A way without parts always
    /// works: a number, or a list without an item.
    fn ways_to_make(&self, ty: &str) -> Vec<Vec<String>> {
        let base = Self::unqualified_name(base_type_name(ty));
        let args = || extract_generic_args(ty).unwrap_or_default();
        if self.is_type_param(ty) || self.written_impl_of(CoreTrait::Arbitrary, base).is_some() {
            return vec![Vec::new()];
        }
        match base {
            "Box" | "Tuple" => return vec![args()],
            "Result" => return args().into_iter().map(|part| vec![part]).collect(),
            "Option" | "Vec" => return vec![Vec::new()],
            _ => {}
        }
        let of_parts = |generics: &[String], parts: Vec<ir::TypeId>| {
            let parts = parts.into_iter().map(|part| (String::new(), part));
            let parts = self.applied_parts(ty, generics, parts);
            parts.into_iter().map(|(_, part)| part).collect()
        };
        if let Some(info) = self.core_struct(ty) {
            return vec![of_parts(
                &info.generics,
                info.fields.values().copied().collect(),
            )];
        }
        let Some(info) = self.core_enum(ty) else {
            return vec![Vec::new()];
        };
        let ways = info.variants.iter().map(|(variant, payload)| {
            let Some(payload) = *payload else {
                return Vec::new();
            };
            let parts = match self.fields_of_variant(base, variant, payload) {
                Some(fields) => fields.values().copied().collect(),
                None => vec![payload],
            };
            of_parts(&info.generics, parts)
        });
        ways.collect()
    }
}
