//! The struct and enum declarations of a program, for the checks on recursive types.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Deref;

use super::{
    base_type_name, extract_generic_args, parse_dyn_trait_name, resolve_declaration,
    TypeDeclaration, TypeKey, TUPLE_INTERNAL_NAME,
};

#[cfg(test)]
mod tests;

/// A parameter of a declaration, by its position in the parameter list.
type Parameter<'a> = (&'a TypeKey, usize);
type Edges<'a> = BTreeMap<&'a TypeKey, Vec<(TypeKey, &'a str, &'a str)>>;

#[derive(Default)]
struct InlineContents<'a> {
    params: BTreeSet<Parameter<'a>>,
    /// In declaration, field or variant, then target order, regardless of discovery order.
    contained: BTreeSet<(&'a TypeKey, usize, &'a TypeKey)>,
    #[cfg(test)]
    visits: usize,
    #[cfg(test)]
    deferred: usize,
}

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

    /// The declarations a value contains without a heap block in between, with the
    /// field or variant that leads to each one. The order decides the path in E1294.
    pub(super) fn inline_edges(&self) -> Edges<'_> {
        let mut edges = Edges::new();
        for (owner, index, target) in self.inline_contents().contained {
            let (part, ty) = &self[owner].parts[index];
            edges
                .entry(owner)
                .or_default()
                .push((target.clone(), part, ty));
        }
        edges
    }

    /// Visit a type argument only once its parameter is known to be stored inline.
    /// For example, in `struct A[T] { b: B[C[T]] }`, wait for B's first parameter
    /// before visiting `C[T]`, then for C's first parameter before visiting `T`.
    /// Each occurrence can wait only once and each parameter wakes its users once.
    fn inline_contents(&self) -> InlineContents<'_> {
        let mut out = InlineContents::default();
        let mut waiting: BTreeMap<Parameter<'_>, Vec<_>> = BTreeMap::new();
        let mut ready = Vec::new();
        let mut parts = self.iter().flat_map(|(owner, declaration)| {
            declaration
                .parts
                .iter()
                .enumerate()
                .map(move |(index, (_, ty))| (owner, index, ty.clone()))
        });
        while let Some((owner, part, ty)) = ready.pop().or_else(|| parts.next()) {
            #[cfg(test)]
            {
                out.visits += 1;
            }
            if let Some(i) = self[owner].generics.iter().position(|param| *param == ty) {
                if out.params.insert((owner, i)) {
                    ready.extend(waiting.remove(&(owner, i)).unwrap_or_default());
                }
                continue;
            }
            let args = extract_generic_args(&ty).unwrap_or_default();
            match base_type_name(&ty) {
                TUPLE_INTERNAL_NAME | "Option" | "Result" | "Ref" | "RefMut" | "Async" => {
                    ready.extend(args.into_iter().map(|arg| (owner, part, arg)));
                    continue;
                }
                "Fn" => continue,
                _ => {}
            }
            if parse_dyn_trait_name(&ty).is_some() {
                continue;
            }
            let Some(target) = resolve_declaration(&owner.0, &ty, self) else {
                continue;
            };
            out.contained.insert((owner, part, target));
            for (i, arg) in args.into_iter().enumerate() {
                let use_of_arg = (owner, part, arg);
                if out.params.contains(&(target, i)) {
                    ready.push(use_of_arg);
                } else {
                    #[cfg(test)]
                    {
                        out.deferred += 1;
                    }
                    waiting.entry((target, i)).or_default().push(use_of_arg);
                }
            }
        }
        out
    }
}

/// Leaves out the declarations that do not lead back to a declaration before them: in most
/// programs that is each of them, and a search from each one takes long.
pub(super) fn keep_circles(edges: &mut Edges<'_>) {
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
