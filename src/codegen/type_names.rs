//! Names for long LLVM types.
//!
//! A type of the language can have hundreds of fields in its parts, and the text of a
//! function names it in most lines. In full it would be most of the text of a program.
//!
//! The name is a checksum of the type, so equal types have one name, in each program and in
//! each build. A short type stays as it is.

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;

use sha2::{Digest, Sha256};

pub(super) const PREFIX: &str = "%type.";
/// No type with less text gets a name.
const LONGEST_TEXT: usize = 64;

thread_local! {
    /// The types with a name in the program that this thread translates.
    static NAMED: RefCell<BTreeMap<String, Rc<str>>> = const { RefCell::new(BTreeMap::new()) };
}

/// The LLVM type of a layout, made at its first use. It follows from the other parts of the
/// layout, so it does not count when two layouts are compared. A copy that gets another
/// part needs a new one.
#[derive(Clone, Default)]
pub(super) struct TypeText(OnceCell<Rc<str>>);

impl TypeText {
    pub(super) fn get_or_make(&self, make: impl FnOnce() -> String) -> String {
        self.0.get_or_init(|| make().into()).to_string()
    }
}

impl PartialEq for TypeText {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for TypeText {}

/// The same for each value: the generator finds its helper functions by the text of a type.
impl fmt::Debug for TypeText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("_")
    }
}

pub(super) fn name_for(text: String) -> String {
    if text.len() <= LONGEST_TEXT {
        return text;
    }
    name(&text, &text)
}

/// The name of an enum with the fields of `text`. All enums have one, because the memory
/// does not have these fields but those of `in_memory`.
pub(super) fn name_of_enum(text: &str, in_memory: &str) -> String {
    name(text, &format!("enum {text} {in_memory}"))
}

fn name(text: &str, content: &str) -> String {
    let checksum = format!("{:x}", Sha256::digest(content));
    let name = format!("{PREFIX}{}", &checksum[..16]);
    NAMED.with_borrow_mut(|named| {
        let known = named.entry(name.clone()).or_insert_with(|| text.into());
        assert_eq!(**known, *text, "two types have the name {name}");
    });
    name
}

/// The type with this name in full. Its parts can have names too.
pub(super) fn text_of(name: &str) -> Option<Rc<str>> {
    if !has_name(name) {
        return None;
    }
    NAMED.with_borrow(|named| named.get(name).cloned())
}

/// Gives the type `name` the fields of `text`.
pub(super) fn set_text(name: &str, text: &str) {
    NAMED.with_borrow_mut(|named| named.insert(name.to_string(), text.into()));
}

/// Whether `ty` is a type with a name or a pointer to one.
pub(super) fn has_name(ty: &str) -> bool {
    ty.starts_with(PREFIX)
}

/// Forgets the types of the program before.
pub(super) fn start() {
    NAMED.take();
}

/// The definitions of all types with a name.
pub(super) fn definitions() -> String {
    NAMED.with_borrow(|named| {
        let lines = named
            .iter()
            .map(|(name, text)| format!("{name} = type {text}\n"));
        lines.collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_type_has_the_same_name_each_time() {
        let long = format!("{{ {} }}", ["i64"; 30].join(", "));
        start();
        let name = name_for(long.clone());
        assert_eq!(name.len(), PREFIX.len() + 16);
        assert_eq!(name_for(long.clone()), name);
        assert_ne!(name_for(long.replacen("i64", "i32", 1)), name);
        assert_eq!(text_of(&name).as_deref(), Some(long.as_str()));
        assert!(definitions().contains(&format!("{name} = type {long}\n")));
        start();
        assert_eq!(text_of(&name), None);
        assert_eq!(name_for(long), name);
    }

    #[test]
    fn a_text_that_exists_does_not_change_the_type() {
        let [new, used] = [TypeText::default(), TypeText::default()];
        used.get_or_make(|| "i64".to_string());
        assert_eq!(new, used);
        assert_eq!(format!("{new:?}"), format!("{used:?}"));
    }

    #[test]
    fn a_short_type_stays() {
        start();
        assert_eq!(
            name_for("{ i8*, i64, i64 }".to_string()),
            "{ i8*, i64, i64 }"
        );
        assert_eq!(definitions(), "");
    }
}
