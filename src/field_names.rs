//! `#[name("userId")]`: the name that a field has in written data.
//!
//! The program itself uses the name of the source. The code that the compiler makes for
//! `Serialize` and `Deserialize` uses this one, and so does `json.schema`.

use crate::ast::{Attribute, AttributeArg, AttributeValueKind};

pub const NAME: &str = "name";

/// The text in `#[name("..")]`, if the attribute has the right form.
pub fn renamed(attr: &Attribute) -> Option<&str> {
    let [AttributeArg::Positional(value)] = &attr.args[..] else {
        return None;
    };
    match &value.kind {
        AttributeValueKind::String(name) if !name.is_empty() => Some(name),
        _ => None,
    }
}

/// The name of a field in written data. `name` is the one in the source.
pub fn written<'a>(name: &'a str, attrs: &'a [Attribute]) -> &'a str {
    let mut found = attrs.iter().filter(|attr| attr.name == NAME);
    found.find_map(renamed).unwrap_or(name)
}
