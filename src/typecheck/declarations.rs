//! The struct and enum declarations of a program, for the checks on recursive types.

use std::collections::{BTreeMap, HashMap};
use std::ops::Deref;

use super::{TypeDeclaration, TypeKey};

pub(super) struct Declarations {
    of_module: BTreeMap<TypeKey, TypeDeclaration>,
    /// The first module with a type of each name.
    by_name: HashMap<String, TypeKey>,
}

impl From<BTreeMap<TypeKey, TypeDeclaration>> for Declarations {
    fn from(of_module: BTreeMap<TypeKey, TypeDeclaration>) -> Self {
        let mut by_name = HashMap::new();
        for key in of_module.keys() {
            by_name.entry(key.1.clone()).or_insert_with(|| key.clone());
        }
        Self { of_module, by_name }
    }
}

impl Deref for Declarations {
    type Target = BTreeMap<TypeKey, TypeDeclaration>;

    fn deref(&self) -> &Self::Target {
        &self.of_module
    }
}

impl Declarations {
    /// The type `name` of any module.
    pub fn named(&self, name: &str) -> Option<&TypeKey> {
        self.by_name.get(name)
    }
}

/// Leaves out the declarations that do not lead back to a declaration before them: in most
/// programs that is each of them, and a search from each one takes long.
pub(super) fn keep_circles(edges: &mut BTreeMap<&TypeKey, Vec<(TypeKey, &str, &str)>>) {
    let mut open_parts: BTreeMap<TypeKey, usize> = BTreeMap::new();
    let mut users: BTreeMap<TypeKey, Vec<TypeKey>> = BTreeMap::new();
    let mut ends = Vec::new();
    for (key, parts) in edges.iter() {
        open_parts.insert((*key).clone(), parts.len());
        for (part, ..) in parts {
            users.entry(part.clone()).or_default().push((*key).clone());
            if !edges.contains_key(part) {
                ends.push(part.clone());
            }
        }
    }
    ends.sort();
    ends.dedup();
    while let Some(end) = ends.pop() {
        for user in users.remove(&end).unwrap_or_default() {
            let open = open_parts.entry(user.clone()).or_default();
            *open = open.saturating_sub(1);
            if *open == 0 {
                edges.remove(&user);
                ends.push(user);
            }
        }
    }
}
