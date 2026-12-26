//! Texts of structs and enums with `#[derive(Debug)]` or `#[derive(Display)]`.
//!
//! The other derived traits treat a struct like a tuple and an enum like an
//! `Option`, so `generator_traits.rs` has one function for all of them.

use super::generator_traits::without_module;
use super::*;
use crate::core_traits::CoreTrait;
use crate::type_names::written;

/// The name of a type as its declaration writes it.
fn declared_name(repr: &str) -> String {
    written(without_module(base_type_name(repr))).into_owned()
}

/// Whether the variant is one like `Play { card: Card }`. Its payload is a struct whose
/// name is not in the source.
pub(super) fn has_named_fields(layout: &EnumLayoutType, variant: &EnumVariantType) -> bool {
    let Some(LType::Struct(payload)) = &variant.payload else {
        return false;
    };
    let base = without_module(base_type_name(&layout.repr));
    let fields = crate::ast::struct_variant_payload_name(base, &variant.name);
    without_module(base_type_name(&payload.repr)) == fields
}

impl Generator<'_> {
    pub(super) fn is_derived(&self, core: CoreTrait, ty: &LType) -> bool {
        let repr = match ty {
            LType::Struct(layout) => &layout.repr,
            LType::Enum(layout) => &layout.repr,
            _ => return false,
        };
        let base = without_module(base_type_name(repr));
        self.program.core_impls.derives.has(core, base)
    }

    /// Adds `Point { x: 1, y: 2 }`, `Pair(1, 2)` or `Unit` to `%text`.
    pub(super) fn push_debug_struct(
        &mut self,
        layout: &Rc<StructLayoutType>,
        value: &str,
        lines: &mut Vec<String>,
    ) {
        let name = declared_name(&layout.repr);
        self.push_debug_fields(&name, layout, value, lines);
    }

    fn push_debug_fields(
        &mut self,
        name: &str,
        layout: &Rc<StructLayoutType>,
        value: &str,
        lines: &mut Vec<String>,
    ) {
        let ty = LType::Struct(layout.clone());
        // The fields of `struct Pair(Int, Int);` are `0` and `1`.
        let is_named = layout.fields.first().is_some_and(|it| it.name != "0");
        let (open, close) = if is_named { (" { ", " }") } else { ("(", ")") };
        for (index, field) in layout.fields.iter().enumerate() {
            let mut before = match index {
                0 => format!("{name}{open}"),
                _ => ", ".to_string(),
            };
            if is_named {
                before.push_str(&format!("{}: ", field.name));
            }
            self.push_text(&before, lines);
            let part = self.push_part(&ty, value, index, lines);
            self.push_debug(&field.ty, &part, lines);
        }
        let end = if layout.fields.is_empty() {
            name
        } else {
            close
        };
        self.push_text(end, lines);
    }

    /// Adds `Dot`, `Circle(3)`, `Line(1, 2)` or `Move { x: 1 }` to `%text`.
    pub(super) fn push_debug_enum(&mut self, layout: &Rc<EnumLayoutType>, lines: &mut Vec<String>) {
        let ty = LType::Enum(layout.clone());
        let base = base_type_name(&layout.repr);
        // `Line(A, B)` has a tuple as its payload. In the declaration it differs from
        // a `T` that stands for a tuple.
        let declared = self.visible_enum_template(base);
        let tuples: Vec<bool> = (declared.iter().flat_map(|it| &it.variants))
            .map(|(_, payload)| {
                (payload.as_deref()).is_some_and(|it| base_type_name(it) == "Tuple")
            })
            .collect();
        self.push_variants(layout, lines, |this, index, variant, lines| {
            let Some(payload_ty) = &variant.payload else {
                this.push_text(&variant.name, lines);
                return;
            };
            let part = this.push_part(&ty, "%v", index + 1, lines);
            match payload_ty {
                LType::Struct(payload) if has_named_fields(layout, variant) => {
                    this.push_debug_fields(&variant.name, payload, &part, lines);
                }
                _ if tuples.get(index) == Some(&true) => {
                    this.push_text(&variant.name, lines);
                    this.push_debug(payload_ty, &part, lines);
                }
                _ => {
                    this.push_text(&format!("{}(", variant.name), lines);
                    this.push_debug(payload_ty, &part, lines);
                    this.push_text(")", lines);
                }
            }
        });
    }

    /// Code for each variant of the enum `%v`.
    fn push_variants(
        &mut self,
        layout: &Rc<EnumLayoutType>,
        lines: &mut Vec<String>,
        push_variant: impl Fn(&mut Self, usize, &EnumVariantType, &mut Vec<String>),
    ) {
        let llvm_ty = llvm_type(&LType::Enum(layout.clone()));
        let variants = layout.variants.iter().enumerate();
        let all: Vec<_> = variants.map(|(index, _)| (index, LType::Unit)).collect();
        self.push_tag_switch(&llvm_ty, &all, lines);
        for (index, variant) in layout.variants.iter().enumerate() {
            lines.push(format!("variant_{index}:"));
            push_variant(self, index, variant, lines);
            lines.push("  br label %done".to_string());
        }
        lines.push("done:".to_string());
    }

    /// The derived `display()`: the text of the only field of a struct, or the name of
    /// the variant of an enum.
    pub(super) fn gen_derived_display(
        &mut self,
        value: &Value,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let repr = slot_repr(value, &value.ty);
        if let LType::Struct(layout) = &value.ty {
            let field = layout.fields.first()?.ty.clone();
            let part = self.push_part(&value.ty, &repr, 0, &mut fctx.lines);
            let part = Value {
                ty: field,
                repr: Some(part),
            };
            return self.gen_display_of(part, span, fctx);
        }
        let function = self.text_fn(CoreTrait::Display, &value.ty);
        Some(self.gen_text_call(&function, value, fctx))
    }

    /// The body of the function of [`gen_derived_display`](Self::gen_derived_display) for
    /// an enum.
    pub(super) fn push_variant_name(&mut self, ty: &LType, lines: &mut Vec<String>) {
        if let LType::Enum(layout) = ty {
            self.push_variants(layout, lines, |this, _, variant, lines| {
                this.push_text(&variant.name, lines);
            });
        }
    }
}
