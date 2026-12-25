//! What `aic diff --semantic` compares of structs, enums and type aliases.
//!
//! A type that is new or gone is one change, without its fields. A field that no other
//! module can use, in a type that other modules can name, never breaks a caller.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::{render_expr, render_generic_param, render_type, Declarations, SemanticChange};
use crate::ast::{self, StructShape, Visibility};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TypeItem {
    visibility: Visibility,
    generics: Vec<String>,
    body: Body,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Body {
    Alias(String),
    Struct {
        /// How the program makes a value.
        shape: &'static str,
        fields: Fields,
        invariant: Option<String>,
    },
    Enum(BTreeMap<String, Variant>),
}

type Fields = BTreeMap<String, Field>;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Variant {
    /// The type of the value, if there is one.
    Value(Option<String>),
    Fields(Fields),
}

impl Variant {
    fn payload(&self) -> Value {
        match self {
            Self::Value(ty) => json!({ "type": ty }),
            Self::Fields(fields) => json!({ "fields": field_payloads(fields) }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Field {
    visibility: Visibility,
    ty: String,
    default: Option<String>,
}

impl Field {
    fn payload(&self) -> Value {
        json!({
            "type": self.ty,
            "visibility": visibility_name(self.visibility),
            "default": self.default,
        })
    }
}

fn field_payloads(fields: &Fields) -> BTreeMap<&str, Value> {
    let payloads = fields.iter().map(|(it, of)| (it.as_str(), of.payload()));
    payloads.collect()
}

impl TypeItem {
    fn kind(&self) -> &'static str {
        match self.body {
            Body::Alias(_) => "alias",
            Body::Struct { .. } => "struct",
            Body::Enum(_) => "enum",
        }
    }

    fn payload(&self) -> Value {
        let mut payload = json!({
            "visibility": visibility_name(self.visibility),
            "generics": self.generics,
        });
        match &self.body {
            Body::Alias(ty) => payload["type"] = json!(ty),
            Body::Enum(variants) => {
                let variants = variants.iter().map(|(it, of)| (it, of.payload()));
                payload["variants"] = json!(variants.collect::<BTreeMap<_, _>>());
            }
            Body::Struct {
                shape,
                fields,
                invariant,
            } => {
                payload["shape"] = json!(shape);
                payload["fields"] = json!(field_payloads(fields));
                payload["invariant"] = json!(invariant);
            }
        }
        payload
    }
}

impl Declarations {
    pub(super) fn add_struct(&mut self, module: &str, def: &ast::StructDef) {
        let fields = def.fields.iter().map(|field| {
            let field_of = Field {
                visibility: field.visibility,
                ty: render_type(&field.ty),
                default: field.default_value.as_ref().map(render_expr),
            };
            (field.name.clone(), field_of)
        });
        let body = Body::Struct {
            shape: match def.shape {
                StructShape::Named => "named",
                StructShape::Tuple => "tuple",
                StructShape::Unit => "unit",
                StructShape::Newtype => "newtype",
                StructShape::Refined => "refinement",
            },
            fields: fields.collect(),
            invariant: def.invariant.as_ref().map(render_expr),
        };
        self.add_type(module, &def.name, def.visibility, &def.generics, body);
    }

    pub(super) fn add_enum(&mut self, module: &str, def: &ast::EnumDef) {
        let variants = def.variants.iter().map(|variant| {
            let payload = variant.payload.as_ref().map(render_type);
            (variant.name.clone(), Variant::Value(payload))
        });
        let body = Body::Enum(variants.collect());
        self.add_type(module, &def.name, def.visibility, &def.generics, body);
    }

    pub(super) fn add_alias(&mut self, module: &str, name: &str, alias: &ast::Function) {
        let body = Body::Alias(render_type(&alias.ret_type));
        self.add_type(module, name, alias.visibility, &alias.generics, body);
    }

    /// The parser puts the fields of `Circle { r: Int }` into a struct of their own. This
    /// gives them back to the variant.
    pub(super) fn join_struct_variants(&mut self) {
        let mut found = Vec::new();
        for ((module, name), item) in &self.types {
            let Body::Enum(variants) = &item.body else {
                continue;
            };
            for (variant, payload) in variants {
                let hidden = ast::struct_variant_payload_name(name, variant);
                let is_it = matches!(payload, Variant::Value(Some(ty))
                    if ty.split('[').next() == Some(&hidden));
                if is_it {
                    let key = (module.clone(), name.clone());
                    found.push((key, variant.clone(), (module.clone(), hidden)));
                }
            }
        }
        for (key, variant, hidden) in found {
            let Some(Body::Struct { mut fields, .. }) =
                self.types.remove(&hidden).map(|it| it.body)
            else {
                continue;
            };
            // They reach as far as the enum.
            for field in fields.values_mut() {
                field.visibility = Visibility::Public;
            }
            if let Some(Body::Enum(variants)) = self.types.get_mut(&key).map(|it| &mut it.body) {
                variants.insert(variant, Variant::Fields(fields));
            }
        }
    }

    fn add_type(
        &mut self,
        module: &str,
        name: &str,
        visibility: Visibility,
        generics: &[ast::GenericParam],
        body: Body,
    ) {
        let item = TypeItem {
            visibility,
            generics: generics.iter().map(render_generic_param).collect(),
            body,
        };
        let key = (module.to_string(), name.to_string());
        self.types.insert(key, item);
    }
}

fn visibility_name(visibility: Visibility) -> &'static str {
    match visibility {
        Visibility::Private => "private",
        Visibility::Crate => "pub(crate)",
        Visibility::Public => "pub",
    }
}

/// How far the name reaches: the module, the package, or everywhere.
fn reach(visibility: Visibility) -> u8 {
    match visibility {
        Visibility::Private => 0,
        Visibility::Crate => 1,
        Visibility::Public => 2,
    }
}

/// The changes of structs, enums and type aliases.
pub(super) fn type_changes(old: &Declarations, new: &Declarations) -> Vec<SemanticChange> {
    let keys: BTreeSet<_> = old.types.keys().chain(new.types.keys()).collect();
    let mut changes = Vec::new();
    for (module, name) in keys {
        let key = (module.clone(), name.clone());
        let mut found = Found {
            module,
            changes: &mut changes,
        };
        match (old.types.get(&key), new.types.get(&key)) {
            (Some(before), Some(after)) if before.kind() == after.kind() => {
                found.compare_types(name, before, after);
            }
            (before, after) => {
                if let Some(before) = before {
                    let kind = format!("{}_removed", before.kind());
                    found.push(&kind, name, true, Some(before.payload()), None);
                }
                if let Some(after) = after {
                    let kind = format!("{}_added", after.kind());
                    found.push(&kind, name, false, None, Some(after.payload()));
                }
            }
        }
    }
    changes
}

struct Found<'a> {
    module: &'a str,
    changes: &'a mut Vec<SemanticChange>,
}

impl Found<'_> {
    fn push(
        &mut self,
        kind: &str,
        item: &str,
        breaking: bool,
        old: Option<Value>,
        new: Option<Value>,
    ) {
        self.changes.push(SemanticChange {
            kind: kind.to_string(),
            module: self.module.to_string(),
            function: String::new(),
            effect: None,
            item: Some(item.to_string()),
            breaking,
            old,
            new,
            detail: None,
        });
    }

    fn compare(&mut self, kind: &str, item: &str, breaking: bool, old: Value, new: Value) {
        if old != new {
            self.push(kind, item, breaking, Some(old), Some(new));
        }
    }

    fn compare_visibility(&mut self, item: &str, old: Visibility, new: Visibility) {
        let (before, after) = (json!(visibility_name(old)), json!(visibility_name(new)));
        let is_less = reach(new) < reach(old);
        self.compare("visibility_changed", item, is_less, before, after);
    }

    fn compare_types(&mut self, name: &str, old: &TypeItem, new: &TypeItem) {
        self.compare_visibility(name, old.visibility, new.visibility);
        let (before, after) = (json!(old.generics), json!(new.generics));
        self.compare("generics_changed", name, true, before, after);
        match (&old.body, &new.body) {
            (Body::Alias(before), Body::Alias(after)) => {
                self.compare(
                    "alias_type_changed",
                    name,
                    true,
                    json!(before),
                    json!(after),
                );
            }
            (Body::Enum(before), Body::Enum(after)) => self.compare_variants(name, before, after),
            (
                Body::Struct {
                    shape: before,
                    fields: old_fields,
                    invariant: old_invariant,
                },
                Body::Struct {
                    shape: after,
                    fields: new_fields,
                    invariant: new_invariant,
                },
            ) => {
                self.compare("shape_changed", name, true, json!(before), json!(after));
                // The code that makes a value has to fulfill it, and the code that reads
                // one can count on it.
                let (before, after) = (json!(old_invariant), json!(new_invariant));
                self.compare("invariant_changed", name, true, before, after);
                let is_private = reach(old.visibility) == 0;
                self.compare_fields(name, is_private, old_fields, new_fields);
            }
            _ => {}
        }
    }

    /// `is_private` says that only the module itself uses the type, with all of its fields.
    fn compare_fields(&mut self, name: &str, is_private: bool, before: &Fields, after: &Fields) {
        let shows = |field: &Field| is_private || reach(field.visibility) > 0;
        // With a field that they cannot see, other modules neither make a value nor take
        // it apart without `..`.
        let is_open = before.values().all(shows);
        let names: BTreeSet<_> = before.keys().chain(after.keys()).collect();
        for field in names {
            let item = format!("{name}.{field}");
            match (before.get(field), after.get(field)) {
                (Some(was), Some(is)) => {
                    let shown = shows(was);
                    let (ty, new_ty) = (json!(was.ty), json!(is.ty));
                    self.compare("field_type_changed", &item, shown, ty, new_ty);
                    self.compare_visibility(&item, was.visibility, is.visibility);
                    // A literal can leave out a field with a default value.
                    let is_gone = was.default.is_some() && is.default.is_none();
                    let (default, new_default) = (json!(was.default), json!(is.default));
                    let breaking = is_gone && is_open;
                    self.compare(
                        "field_default_changed",
                        &item,
                        breaking,
                        default,
                        new_default,
                    );
                }
                (Some(was), None) => {
                    let shown = shows(was);
                    self.push("field_removed", &item, shown, Some(was.payload()), None);
                }
                (None, Some(is)) => {
                    self.push("field_added", &item, is_open, None, Some(is.payload()));
                }
                (None, None) => {}
            }
        }
    }

    fn compare_variants(
        &mut self,
        name: &str,
        old: &BTreeMap<String, Variant>,
        new: &BTreeMap<String, Variant>,
    ) {
        let names: BTreeSet<_> = old.keys().chain(new.keys()).collect();
        for variant in names {
            let item = format!("{name}::{variant}");
            match (old.get(variant), new.get(variant)) {
                (Some(Variant::Fields(before)), Some(Variant::Fields(after))) => {
                    self.compare_fields(&item, false, before, after);
                }
                (Some(was), Some(is)) => {
                    self.compare("variant_changed", &item, true, was.payload(), is.payload());
                }
                (Some(was), None) => {
                    self.push("variant_removed", &item, true, Some(was.payload()), None);
                }
                // A `match` without `_` does not know it.
                (None, Some(is)) => {
                    self.push("variant_added", &item, true, None, Some(is.payload()));
                }
                (None, None) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::members::tests::{assert_changes, diff};

    #[test]
    fn a_change_of_a_field_is_reported() {
        assert_changes(
            r#"
pub struct Account { pub id: Int, pub name: String, secret: Int, pub(crate) kind: Int, pub limit: Int = 3 }
pub struct Point { pub x: Int, pub y: Int, pub label: String = "p" }
struct Inner { left: Int }
pub struct Span(pub Int, pub Int);
pub struct Old { pub x: Int }
pub struct Tag[T] { pub value: T }
struct Same { a: Int, b: Vec[Int] }
"#,
            r#"
pub struct Account { pub id: String, name: String, secret: String, pub(crate) kind: Bool, pub limit: Int, more: Int }
pub struct Point { pub x: Int, pub y: Int, pub z: Int = 0, pub label: String }
struct Inner { left: Bool }
pub struct Span(pub Int, pub Float64);
pub struct New { pub x: Int }
pub struct Tag[T: Eq] { pub value: T }
struct Same { b: Vec[Int], a: Int }
"#,
            &[
                ("field_type_changed", "Account.id", true),
                ("field_type_changed", "Account.kind", true),
                // No other module makes an `Account`, because `secret` is private.
                ("field_default_changed", "Account.limit", false),
                ("field_added", "Account.more", false),
                ("visibility_changed", "Account.name", true),
                ("field_type_changed", "Account.secret", false),
                ("field_type_changed", "Inner.left", true),
                ("struct_added", "New", false),
                ("struct_removed", "Old", true),
                ("field_default_changed", "Point.label", true),
                // `let Point { x, y, label } = p` needs it.
                ("field_added", "Point.z", true),
                ("field_type_changed", "Span.1", true),
                ("generics_changed", "Tag", true),
            ],
        );
    }

    #[test]
    fn a_change_of_another_type_is_reported() {
        assert_changes(
            r#"
pub enum Shape { Dot, Circle(Int), Square { side: Int, name: String }, Line(Int), Bar { n: Int } }
pub newtype Meters = pub Int;
newtype Grams = Int;
type Port = Int where self > 0;
type Name = String;
type Pairs[T] = Vec[T];
pub struct Range { pub low: Int, pub high: Int } invariant low <= high
pub enum Gone { One }
pub struct Plain { pub n: Int }
pub enum Less { One }
"#,
            r#"
pub enum Shape { Dot, Circle(Float64), Square { side: Float64, color: Int }, Oval(Int), Bar(Int) }
pub newtype Meters = pub Float64;
struct Grams(Int);
type Port = Int where self > 1;
type Name = Int;
type Pairs[T] = Vec[T];
pub struct Range { pub low: Int, pub high: Int }
pub struct Gone { pub n: Int }
pub struct Plain { pub n: Int } invariant n > 0
enum Less { One }
"#,
            &[
                ("enum_removed", "Gone", true),
                ("struct_added", "Gone", false),
                ("shape_changed", "Grams", true),
                ("visibility_changed", "Less", true),
                ("field_type_changed", "Meters.0", true),
                ("alias_type_changed", "Name", true),
                ("invariant_changed", "Plain", true),
                ("invariant_changed", "Port", true),
                ("invariant_changed", "Range", true),
                ("variant_changed", "Shape::Bar", true),
                ("variant_changed", "Shape::Circle", true),
                ("variant_removed", "Shape::Line", true),
                ("variant_added", "Shape::Oval", true),
                ("field_added", "Shape::Square.color", true),
                ("field_removed", "Shape::Square.name", true),
                ("field_type_changed", "Shape::Square.side", true),
            ],
        );
    }

    #[test]
    fn a_change_of_a_type_has_the_text_of_the_program() {
        let report = diff(
            "pub struct P { pub n: Int }\npub enum E { A { x: Int } }\n",
            "pub struct P { pub n: Vec[String] }\npub enum E { A { x: Int }, B { y: Int } }\n",
        );
        let json = serde_json::to_value(&report).expect("json");
        assert_eq!(
            json["changes"],
            serde_json::json!([
                {
                    "kind": "variant_added",
                    "module": "demo.main",
                    "item": "E::B",
                    "breaking": true,
                    "new": { "fields": { "y": { "type": "Int", "visibility": "pub", "default": null } } },
                },
                {
                    "kind": "field_type_changed",
                    "module": "demo.main",
                    "item": "P.n",
                    "breaking": true,
                    "old": "Int",
                    "new": "Vec[String]",
                },
            ])
        );
    }
}
