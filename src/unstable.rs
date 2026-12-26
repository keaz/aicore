//! `#[unstable]`: the parts of `std` that can change in each version of the compiler. The
//! promise about compatibility does not cover them (`docs/compatibility-migration-policy.md`).

use crate::ast::Attribute;

pub(crate) const UNSTABLE: &str = "unstable";

/// What the documents and the editor say about such a part.
pub(crate) const MEANING: &str =
    "It can change or go away in each version: the promise about compatibility does not cover it.";

/// Whether the attributes of a declaration say that it can change.
pub(crate) fn is_unstable(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| attr.name == UNSTABLE)
}

/// The mark as it is written before a signature: `#[unstable] `. Empty without it.
pub(crate) fn written_before_signature(attrs: &[Attribute]) -> String {
    match is_unstable(attrs) {
        true => format!("#[{UNSTABLE}] "),
        false => String::new(),
    }
}
