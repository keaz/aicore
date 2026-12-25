//! `json.schema`: a JSON text that describes what `encode` writes for a type.

use super::generator_box::is_box_type;
use super::generator_derives::has_named_fields;
use super::generator_json_write::{is_json_value, json_field_order};
use super::generator_memory::is_vec_type;
use super::generator_traits::is_named;
use super::*;
use crate::core_traits::CoreTrait;

/// A type inside itself is a `ref` to the outer one.
fn schema_ref(name: &str) -> String {
    format!("{{\"kind\":\"ref\",\"name\":\"{name}\"}}")
}

impl Generator<'_> {
    /// `open` has the names of the types around `ty`.
    pub(super) fn json_schema_for_type(
        &mut self,
        ty: &LType,
        open: &mut Vec<String>,
    ) -> Option<String> {
        // The name as the program has it.
        let shown = render_type(ty);
        let name = json_escape_string(&crate::type_names::written(&shown));
        let is_written = [CoreTrait::Serialize, CoreTrait::Deserialize]
            .iter()
            .any(|core| self.core_impl(*core, ty).is_some());
        if is_written {
            return Some(format!("{{\"kind\":\"custom\",\"name\":\"{name}\"}}"));
        }
        let simple = |kind: &str| Some(format!("{{\"kind\":\"{kind}\"}}"));
        match ty {
            LType::Unit => simple("unit"),
            LType::Bool => simple("bool"),
            LType::Char => simple("char"),
            LType::String => simple("string"),
            LType::Float32 | LType::Float64 => simple("float"),
            _ if is_integral_type(ty) => simple("int"),
            _ if is_json_value(ty) => simple("any"),
            // In JSON a box is the value in it.
            LType::Struct(_) if is_box_type(ty) => {
                let contents = self.box_contents(ty)?;
                self.json_schema_for_type(&contents, open)
            }
            // So is a newtype. One that contains itself needs a name for the `ref`.
            _ if !open.contains(&shown) && self.newtype_contents(ty).is_some() => {
                let contents = self.newtype_contents(ty)?;
                open.push(shown);
                let schema = self.json_schema_for_type(&contents, open);
                open.pop();
                let schema = schema?;
                Some(match schema.contains(&schema_ref(&name)) {
                    true => {
                        format!("{{\"kind\":\"newtype\",\"name\":\"{name}\",\"type\":{schema}}}")
                    }
                    false => schema,
                })
            }
            LType::Struct(_) if is_vec_type(ty) || is_named(ty, "Map") => {
                let (kind, part) = match is_vec_type(ty) {
                    true => ("array", "items"),
                    false => ("map", "values"),
                };
                let item = self.json_parts_of(ty).pop()?;
                let item = self.json_schema_for_type(&item, open)?;
                Some(format!("{{\"kind\":\"{kind}\",\"{part}\":{item}}}"))
            }
            LType::Struct(_) | LType::Enum(_) if open.contains(&shown) => Some(schema_ref(&name)),
            LType::Struct(layout) => {
                open.push(shown);
                let schema = self.json_schema_for_struct(layout, &name, open);
                open.pop();
                schema
            }
            LType::Enum(layout) => {
                open.push(shown);
                let mut variants = Vec::new();
                for variant in &layout.variants {
                    let variant_name = json_escape_string(&variant.name);
                    let payload = match &variant.payload {
                        // The struct has no name in the source.
                        Some(LType::Struct(fields)) if has_named_fields(layout, variant) => {
                            let name = format!("{name}::{variant_name}");
                            self.json_schema_for_struct(fields, &name, open)?
                        }
                        Some(payload_ty) => self.json_schema_for_type(payload_ty, open)?,
                        None => "null".to_string(),
                    };
                    variants.push(format!(
                        "{{\"name\":\"{variant_name}\",\"payload\":{payload}}}"
                    ));
                }
                open.pop();
                Some(format!(
                    "{{\"kind\":\"enum\",\"name\":\"{name}\",\"tag_encoding\":\"name\",\"variants\":[{}]}}",
                    variants.join(",")
                ))
            }
            _ => {
                self.refuse_json(ty);
                None
            }
        }
    }
    fn json_schema_for_struct(
        &mut self,
        layout: &StructLayoutType,
        name: &str,
        open: &mut Vec<String>,
    ) -> Option<String> {
        let mut fields = Vec::new();
        for index in json_field_order(layout) {
            let field = &layout.fields[index];
            fields.push(format!(
                "{{\"name\":\"{}\",\"type\":{}}}",
                json_escape_string(&field.name),
                self.json_schema_for_type(&field.ty, open)?
            ));
        }
        Some(format!(
            "{{\"kind\":\"struct\",\"name\":\"{name}\",\"fields\":[{}]}}",
            fields.join(",")
        ))
    }
}
