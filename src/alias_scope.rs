//! Type aliases while the IR of a loaded program is built.
//!
//! The passes after the IR builder look up type names without their module. An
//! alias of the program can then hide a type parameter or a type of another
//! module: with `type A = S;` the parameter `A` of a function in `std` became
//! `S`. For such an alias, every use is replaced by its target here, where the
//! module and the type parameters in scope are known. Other aliases keep their
//! name, so messages and generated documentation can show it.

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{self, decode_internal_type_alias, encode_internal_type_alias};
use crate::ir;

const ROOT_MODULE: &str = "<root>";

/// The most parts of the types that take the place of the aliases in one type. A larger
/// type keeps the names of the rest: each of `type B = (A, A); type C = (B, B); ..` is twice
/// as large as the one before. The checker reports it (`E1381`).
const MOST_PARTS: usize = 20_000;

/// Which aliases [`AliasScope::expand`] replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpandedAliases {
    /// Those whose name means something else in another place.
    Ambiguous,
    All,
}

struct Alias {
    /// Its position among the aliases of the program.
    index: usize,
    module: String,
    generics: Vec<String>,
    target: ast::TypeExpr,
    is_ambiguous: bool,
}

pub struct AliasScope {
    aliases: BTreeMap<String, Vec<Alias>>,
    /// The module and the type parameters of each item.
    items: Vec<(String, BTreeSet<String>)>,
    declared_types: BTreeSet<(String, String)>,
    imports: BTreeMap<String, BTreeSet<String>>,
    current: usize,
    expanded: ExpandedAliases,
    /// The ambiguous aliases with a use that keeps the name, because it
    /// has the wrong number of arguments. The checker reports them.
    kept: BTreeSet<usize>,
    /// How many parts [`AliasScope::expand`] has made so far.
    parts: usize,
}

impl AliasScope {
    /// `None` for a program without aliases.
    pub fn new(
        program: &ast::Program,
        item_modules: &[Option<Vec<String>>],
        module_imports: &BTreeMap<String, BTreeSet<String>>,
    ) -> Option<Self> {
        let module_of = |index: usize| {
            let module = match item_modules.get(index) {
                Some(module) => module.as_ref(),
                None => program.module.as_ref().map(|module| &module.path),
            };
            module.map_or_else(|| ROOT_MODULE.to_string(), |path| path.join("."))
        };
        let mut aliases: BTreeMap<String, Vec<Alias>> = BTreeMap::new();
        let mut items = Vec::with_capacity(program.items.len());
        let mut declared_types = BTreeSet::new();
        let mut parameters = BTreeSet::new();
        let mut alias_count = 0;
        for (index, item) in program.items.iter().enumerate() {
            let module = module_of(index);
            let (name, generics) = match item {
                ast::Item::Function(func) => {
                    if let Some(name) = decode_internal_type_alias(&func.name) {
                        aliases.entry(name.to_string()).or_default().push(Alias {
                            index: alias_count,
                            module: module.clone(),
                            generics: names(&func.generics).collect(),
                            target: func.ret_type.clone(),
                            is_ambiguous: false,
                        });
                        alias_count += 1;
                    }
                    (None, names(&func.generics).collect())
                }
                ast::Item::Struct(def) => (Some(&def.name), names(&def.generics).collect()),
                ast::Item::Enum(def) => (Some(&def.name), names(&def.generics).collect()),
                ast::Item::Trait(def) => (
                    Some(&def.name),
                    (names(&def.generics))
                        .chain(def.methods.iter().flat_map(|it| names(&it.generics)))
                        .collect(),
                ),
                ast::Item::Impl(def) => (
                    None,
                    (def.methods.iter())
                        .flat_map(|method| names(&method.generics))
                        .chain(names(&def.generics))
                        .collect::<BTreeSet<_>>(),
                ),
                ast::Item::Effect(_) => (None, BTreeSet::new()),
            };
            if let Some(name) = name {
                declared_types.insert((module.clone(), name.clone()));
            }
            parameters.extend(generics.iter().cloned());
            items.push((module, generics));
        }
        if aliases.is_empty() {
            return None;
        }
        let type_names: BTreeSet<&String> = declared_types.iter().map(|(_, name)| name).collect();
        for (name, found) in &mut aliases {
            for alias in found.iter_mut() {
                // Two types with one name in one module are an error (`E1100`).
                let is_duplicate = declared_types.contains(&(alias.module.clone(), name.clone()));
                alias.is_ambiguous =
                    !is_duplicate && (parameters.contains(name) || type_names.contains(name));
            }
        }
        let mut scope = Self {
            aliases,
            items,
            declared_types,
            imports: module_imports.clone(),
            current: 0,
            expanded: ExpandedAliases::Ambiguous,
            kept: BTreeSet::new(),
            parts: 0,
        };
        scope.drop_cyclic();
        Some(scope)
    }

    /// An alias that reaches itself has no target; `E1318` reports it.
    fn drop_cyclic(&mut self) {
        let mut cyclic = BTreeSet::new();
        for name in self.aliases.keys() {
            let mut seen = BTreeSet::new();
            let mut open = vec![name.as_str()];
            while let Some(next) = open.pop() {
                for alias in self.aliases.get(next).into_iter().flatten() {
                    let mut used = BTreeSet::new();
                    type_names_in(&alias.target, &mut used);
                    for used in used {
                        if alias.generics.iter().any(|name| name == used) {
                            continue;
                        }
                        if used == name {
                            cyclic.insert(name.clone());
                        }
                        if seen.insert(used) {
                            open.push(used);
                        }
                    }
                }
            }
        }
        self.aliases.retain(|name, _| !cyclic.contains(name));
    }

    /// The items are lowered in the order of the program.
    pub fn enter_item(&mut self, index: usize) {
        self.current = index;
    }

    /// Sets what [`expand`](Self::expand) replaces and returns what it was.
    pub fn set_expanded(&mut self, expanded: ExpandedAliases) -> ExpandedAliases {
        std::mem::replace(&mut self.expanded, expanded)
    }

    /// `ty` in the current item with its aliases replaced; `None` when nothing
    /// changes.
    pub fn expand(&mut self, ty: &ast::TypeExpr) -> Option<ast::TypeExpr> {
        self.parts = 0;
        self.expand_part(ty)
    }

    fn expand_part(&mut self, ty: &ast::TypeExpr) -> Option<ast::TypeExpr> {
        if let ast::TypeKind::WithEffects { result, effects } = &ty.kind {
            let kind = ast::TypeKind::WithEffects {
                result: Box::new(self.expand_part(result)?),
                effects: effects.clone(),
            };
            return Some(ast::TypeExpr {
                kind,
                span: ty.span,
            });
        }
        let ast::TypeKind::Named { name, args } = &ty.kind else {
            return None;
        };
        let new_args: Vec<_> = args.iter().map(|arg| self.expand_part(arg)).collect();
        let is_changed = new_args.iter().any(Option::is_some);
        let args: Vec<_> = (args.iter().zip(new_args))
            .map(|(arg, new)| new.unwrap_or_else(|| arg.clone()))
            .collect();
        let is_too_large = self.parts > MOST_PARTS;
        if let Some(alias) = self.alias_for(name).filter(|_| !is_too_large) {
            let (index, module) = (alias.index, alias.module.clone());
            if alias.generics.len() == args.len() {
                let bindings: BTreeMap<_, _> = alias
                    .generics
                    .iter()
                    .map(String::as_str)
                    .zip(&args)
                    .collect();
                let target = substitute(&alias.target, &bindings, ty.span);
                self.parts += parts_of(&target);
                // The target can name an alias that its own module sees.
                return Some(self.expand_in(&module, &target).unwrap_or(target));
            }
            self.kept.insert(index);
        }
        is_changed.then(|| ast::TypeExpr {
            kind: ast::TypeKind::Named {
                name: name.clone(),
                args,
            },
            span: ty.span,
        })
    }

    fn expand_in(&mut self, module: &str, ty: &ast::TypeExpr) -> Option<ast::TypeExpr> {
        let current = self.current;
        let item = (module.to_string(), self.items[current].1.clone());
        let before = std::mem::replace(&mut self.items[current], item);
        let expanded = self.expand_part(ty);
        self.items[current] = before;
        expanded
    }

    /// The alias that `name` stands for in the current item.
    fn alias_for(&self, name: &str) -> Option<&Alias> {
        let found = self.aliases.get(name)?;
        let (module, generics) = &self.items[self.current];
        let is_type = (self.declared_types).contains(&(module.clone(), name.to_string()));
        if generics.contains(name) || is_type {
            return None;
        }
        let is_visible = |alias: &&Alias| {
            let imports = self.imports.get(module);
            imports.is_some_and(|imports| imports.contains(&alias.module))
        };
        let alias = (found.iter().find(|alias| &alias.module == module))
            .or_else(|| found.iter().find(is_visible))
            // The checker finds an alias of any module.
            .or_else(|| found.first().filter(|alias| !alias.is_ambiguous))?;
        (self.expanded == ExpandedAliases::All || alias.is_ambiguous).then_some(alias)
    }

    /// Gives the replaced ambiguous aliases a name that no type has. The checker
    /// still checks what they stand for.
    pub fn hide_expanded(&self, items: &mut [ir::Item]) {
        let hidden: BTreeSet<usize> = (self.aliases.values().flatten())
            .filter(|alias| alias.is_ambiguous && !self.kept.contains(&alias.index))
            .map(|alias| alias.index)
            .collect();
        let functions = items.iter_mut().filter_map(|item| match item {
            ir::Item::Function(func) => Some(func),
            _ => None,
        });
        let mut index = 0;
        for func in functions {
            let Some(name) = decode_internal_type_alias(&func.name) else {
                continue;
            };
            if hidden.contains(&index) {
                func.name = encode_internal_type_alias(&format!("${name}"));
            }
            index += 1;
        }
    }
}

fn names(generics: &[ast::GenericParam]) -> impl Iterator<Item = String> + '_ {
    generics.iter().map(|generic| generic.name.clone())
}

fn type_names_in<'a>(ty: &'a ast::TypeExpr, out: &mut BTreeSet<&'a str>) {
    if let ast::TypeKind::Named { name, args } = &ty.kind {
        out.insert(name);
        args.iter().for_each(|arg| type_names_in(arg, out));
    } else if let ast::TypeKind::WithEffects { result, .. } = &ty.kind {
        type_names_in(result, out);
    }
}

/// The number of types in `ty`, with itself.
fn parts_of(ty: &ast::TypeExpr) -> usize {
    1 + match &ty.kind {
        ast::TypeKind::Named { args, .. } => args.iter().map(parts_of).sum(),
        ast::TypeKind::WithEffects { result, .. } => parts_of(result),
        _ => 0,
    }
}

/// `ty` with the type parameters of an alias replaced.
fn substitute(
    ty: &ast::TypeExpr,
    bindings: &BTreeMap<&str, &ast::TypeExpr>,
    span: crate::span::Span,
) -> ast::TypeExpr {
    let kind = match &ty.kind {
        ast::TypeKind::Named { name, args } => {
            if let Some(bound) = bindings.get(name.as_str()).filter(|_| args.is_empty()) {
                return (*bound).clone();
            }
            ast::TypeKind::Named {
                name: name.clone(),
                args: (args.iter())
                    .map(|arg| substitute(arg, bindings, span))
                    .collect(),
            }
        }
        ast::TypeKind::WithEffects { result, effects } => ast::TypeKind::WithEffects {
            result: Box::new(substitute(result, bindings, span)),
            effects: effects.clone(),
        },
        other => other.clone(),
    };
    ast::TypeExpr { kind, span }
}
