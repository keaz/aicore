//! Associated types: what `T::Item` in a program stands for.
//!
//! ```text
//! trait Iterator[State] { type Item; fn next(self: State) -> IterStep[Self::Item, State]; }
//! impl Iterator[Counter] { type Item = Int; .. }
//! fn first[I: Iterator](it: I) -> Option[I::Item] { .. }
//! ```
//!
//! This pass runs on the syntax tree of a loaded program, before the IR is built,
//! where the bounds in scope are known. It finds the trait that has the type and
//! writes its name in the IR for the path (see [`crate::projection`]). With the bound
//! `I: Iterator[Item = Int]` it writes `Int` for `I::Item`.
//!
//! The order of the places where it looks for `T::Item`:
//!
//! - `Left[T]::Item` says the trait itself.
//! - `Self::Item` in a trait or an `impl` of a trait means the type of this trait.
//! - The bounds of a type parameter or of an associated type come next, with their
//!   supertraits.
//! - For all other types, the traits with an `impl` for the type decide.
//!
//! No alias leads to an associated type afterwards: `ItemOf[Counter]` of
//! `type ItemOf[I: Iterator] = I::Item` is `Counter::Item`. And a type parameter that
//! shares its name with a type gets a name of its own, because the later passes find
//! the `impl` for `State::Item` by the text `State`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::ast::{self, associated_type, decode_internal_type_alias, TypeExpr, TypeKind};
use crate::ast_types::ChangeTypes;
use crate::diagnostics::{Confidence, Diagnostic, SuggestedFix};
use crate::ir_builder::type_repr;
use crate::package_loader::Sources;
use crate::projection::{self, MAX_STEPS};
use crate::span::Span;
use crate::suggest;
use crate::type_names::{generated_name, Modules};

mod former_iterators;

const SELF_TYPE: &str = "Self";

/// The trait behind each name of an associated type, by the item of the program, the
/// place of the path or of `Item = Int`, and the name.
pub type TraitsOfPaths = BTreeMap<(usize, usize, usize, String), String>;

/// The items of a program before [`resolve`] changed them.
#[derive(Default)]
pub struct Originals {
    items: Vec<(usize, ast::Item)>,
    paths: TraitsOfPaths,
}

impl Originals {
    /// Puts them back, for the tools that show the program as it is written.
    pub fn restore(self, program: &mut ast::Program) -> TraitsOfPaths {
        for (index, item) in self.items {
            program.items[index] = item;
        }
        self.paths
    }
}

/// Writes for each path to an associated type what it stands for.
pub fn resolve(
    program: &mut ast::Program,
    modules: &Modules,
    sources: &Sources,
) -> (Originals, Vec<Diagnostic>) {
    let (former, mut diagnostics) = former_iterators::update(program, modules, sources);
    let with_types = program.items.iter().filter_map(|item| match item {
        ast::Item::Trait(def) if !def.types.is_empty() => Some(def.name.clone()),
        _ => None,
    });
    let with_types: BTreeSet<String> = with_types.collect();
    let aliases = aliases_of_associated_types(program);
    let open: Vec<usize> = (program.items.iter_mut().enumerate())
        .filter_map(|(index, item)| {
            names_associated_type(item, &with_types, &aliases).then_some(index)
        })
        .collect();
    if open.is_empty() {
        return (Originals::default(), diagnostics);
    }
    let declared = Declared::collect(program, modules, aliases);
    let mut changed = Vec::new();
    let mut paths = BTreeMap::new();
    for index in open {
        let mut item = program.items[index].clone();
        let mut resolver = Resolver {
            declared: &declared,
            module: declared.module_of(index),
            scope: Scope::default(),
            steps: 0,
            diagnostics: Vec::new(),
            paths: Vec::new(),
        };
        resolver.item(&mut item);
        diagnostics.append(&mut resolver.diagnostics);
        let found = resolver.paths.into_iter();
        paths.extend(found.map(|(at, name, of)| ((index, at.start, at.end, name), of)));
        changed.push((index, item));
    }
    for (index, item) in &mut changed {
        std::mem::swap(&mut program.items[*index], item);
    }
    for (index, item) in former {
        // The `impl` of a trait with types is in the list.
        if let Some((_, changed)) = changed.iter_mut().find(|(at, _)| *at == index) {
            *changed = item;
        }
    }
    let originals = Originals {
        items: changed,
        paths,
    };
    (originals, diagnostics)
}

/// Removes what the checker says about a typed hole that is there because of an error in
/// `found`: `E6003`, and `E1296` for a type that nothing fixes.
pub fn drop_hole_diagnostics(found: &[Diagnostic], diagnostics: &mut Vec<Diagnostic>) {
    let has_error = |of_hole: &Diagnostic| {
        let Some(at) = of_hole.spans.first() else {
            return false;
        };
        let mut errors = found.iter().filter_map(|error| error.spans.first());
        errors.any(|it| it.file == at.file && at.start <= it.start && it.end <= at.end)
    };
    diagnostics.retain(|it| !matches!(it.code.as_str(), "E6003" | "E1296") || !has_error(it));
}

/// The aliases with an associated type in the type that they stand for.
fn aliases_of_associated_types(program: &mut ast::Program) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    loop {
        let before = found.len();
        for item in &mut program.items {
            let ast::Item::Function(func) = item else {
                continue;
            };
            let Some(name) = decode_internal_type_alias(&func.name).map(str::to_string) else {
                continue;
            };
            let mut search = Search {
                aliases: &found,
                is_found: false,
            };
            search.ty(&mut func.ret_type);
            if search.is_found {
                found.insert(name);
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// Whether the pass has something to do in `item`. `with_types` has the traits with
/// associated types.
fn names_associated_type(
    item: &mut ast::Item,
    with_types: &BTreeSet<String>,
    aliases: &BTreeSet<String>,
) -> bool {
    let has_types = match item {
        ast::Item::Trait(def) => !def.types.is_empty(),
        ast::Item::Impl(def) => !def.types.is_empty() || with_types.contains(&def.trait_name),
        _ => false,
    };
    let mut search = Search {
        aliases,
        is_found: false,
    };
    if !has_types {
        change_item(&mut search, item);
    }
    has_types || search.is_found
}

/// Looks for a path to an associated type and for an alias in `aliases`.
struct Search<'a> {
    aliases: &'a BTreeSet<String>,
    is_found: bool,
}

impl ChangeTypes for Search<'_> {
    fn ty(&mut self, ty: &mut TypeExpr) {
        inner_types_mut(ty).for_each(|ty| self.ty(ty));
        if let TypeKind::Named { name, .. } = &ty.kind {
            self.is_found |= self.aliases.contains(name);
        }
        self.is_found |= associated_type(ty).is_some();
    }

    fn name(&mut self, _name: &mut String, _span: Span) {}

    fn value(&mut self, name: &mut String, _span: Span) {
        self.is_found |= path_of_type(name).is_some();
    }
}

/// `T::Item` and `zero` of the path `T::Item::zero`.
fn path_of_type(name: &str) -> Option<(&str, &str)> {
    let (owner, member) = name.rsplit_once("::")?;
    owner.contains("::").then_some((owner, member))
}

/// Changes the types and the names in `item`, for a pass that has no scopes.
fn change_item(pass: &mut impl ChangeTypes, item: &mut ast::Item) {
    fn generics(pass: &mut impl ChangeTypes, generics: &mut [ast::GenericParam]) {
        for bound in generics.iter_mut().flat_map(|it| &mut it.items) {
            bound.types_mut().for_each(|ty| pass.ty(ty));
        }
    }
    fn function(pass: &mut impl ChangeTypes, func: &mut ast::Function) {
        generics(pass, &mut func.generics);
        pass.function(func);
    }
    match item {
        ast::Item::Function(func) => function(pass, func),
        ast::Item::Struct(def) => {
            generics(pass, &mut def.generics);
            struct_parts(pass, def);
        }
        ast::Item::Enum(def) => {
            generics(pass, &mut def.generics);
            enum_parts(pass, def);
        }
        ast::Item::Trait(def) => {
            generics(pass, &mut def.generics);
            supertraits(pass, def);
            def.methods.iter_mut().for_each(|it| function(pass, it));
        }
        ast::Item::Impl(def) => {
            generics(pass, &mut def.generics);
            let head = def.trait_args.iter_mut().chain(&mut def.target);
            head.for_each(|ty| pass.ty(ty));
            def.methods.iter_mut().for_each(|it| function(pass, it));
        }
        ast::Item::Effect(_) => {}
    }
}

fn struct_parts(pass: &mut impl ChangeTypes, def: &mut ast::StructDef) {
    for field in &mut def.fields {
        pass.ty(&mut field.ty);
        let values = field.default_value.iter_mut();
        values.for_each(|value| pass.expr(value));
    }
    def.invariant.iter_mut().for_each(|it| pass.expr(it));
}

fn enum_parts(pass: &mut impl ChangeTypes, def: &mut ast::EnumDef) {
    let payloads = def.variants.iter_mut().flat_map(|it| &mut it.payload);
    payloads.for_each(|ty| pass.ty(ty));
}

fn supertraits(pass: &mut impl ChangeTypes, def: &mut ast::TraitDef) {
    let args = def.supertraits.iter_mut().flat_map(|it| &mut it.args);
    args.for_each(|ty| pass.ty(ty));
}

/// A trait with its type arguments. The first one is the type that has the trait.
#[derive(Clone)]
struct TraitRef {
    name: String,
    args: Vec<TypeExpr>,
}

impl TraitRef {
    /// The same text means the same type arguments.
    fn text(&self) -> String {
        let args: Vec<_> = self.args.iter().map(type_repr).collect();
        format!("{}[{}]", self.name, args.join(", "))
    }
}

struct DeclaredTrait {
    module: Option<Vec<String>>,
    generics: Vec<String>,
    supertraits: Vec<TraitRef>,
    /// The bounds of each associated type.
    types: BTreeMap<String, Vec<String>>,
}

/// An `impl` of a trait.
struct DeclaredImpl {
    scope: Scope,
    of: TraitRef,
    types: Vec<(String, TypeExpr)>,
}

struct Alias {
    scope: Scope,
    target: TypeExpr,
}

/// What the program declares.
struct Declared<'a> {
    modules: &'a Modules<'a>,
    entry_module: Option<Vec<String>>,
    traits: BTreeMap<String, DeclaredTrait>,
    impls: BTreeMap<String, Vec<DeclaredImpl>>,
    aliases: BTreeMap<String, Alias>,
    /// The aliases with an associated type in their type.
    open_aliases: BTreeSet<String>,
    types: BTreeSet<String>,
}

impl<'a> Declared<'a> {
    fn collect(
        program: &ast::Program,
        modules: &'a Modules<'a>,
        open_aliases: BTreeSet<String>,
    ) -> Self {
        let mut declared = Declared {
            modules,
            entry_module: program.module.as_ref().map(|it| it.path.clone()),
            traits: BTreeMap::new(),
            impls: BTreeMap::new(),
            aliases: BTreeMap::new(),
            open_aliases,
            types: BTreeSet::new(),
        };
        for (index, item) in program.items.iter().enumerate() {
            match item {
                ast::Item::Struct(def) => {
                    declared.types.insert(def.name.clone());
                }
                ast::Item::Enum(def) => {
                    declared.types.insert(def.name.clone());
                }
                ast::Item::Function(func) => {
                    if let Some(name) = decode_internal_type_alias(&func.name) {
                        let mut scope = Scope::default();
                        scope.add_params(&func.generics);
                        let alias = Alias {
                            scope,
                            target: func.ret_type.clone(),
                        };
                        declared.types.insert(name.to_string());
                        declared.aliases.entry(name.to_string()).or_insert(alias);
                    }
                }
                ast::Item::Trait(def) => {
                    let module = declared.module_of(index);
                    let found = DeclaredTrait::new(def, module);
                    declared.traits.entry(def.name.clone()).or_insert(found);
                }
                ast::Item::Impl(def) if !def.is_inherent => {
                    let of = TraitRef {
                        name: def.trait_name.clone(),
                        args: def.trait_args.clone(),
                    };
                    let types = def.types.iter();
                    let types = types.filter_map(|it| Some((it.name.clone(), it.ty.clone()?)));
                    let found = DeclaredImpl {
                        scope: Scope::of_impl(def),
                        types: types.collect(),
                        of,
                    };
                    let impls = declared.impls.entry(def.trait_name.clone());
                    impls.or_default().push(found);
                }
                ast::Item::Impl(_) | ast::Item::Effect(_) => {}
            }
        }
        declared
    }

    fn module_of(&self, index: usize) -> Option<Vec<String>> {
        match self.modules.of_items.get(index) {
            Some(module) => module.clone(),
            None => self.entry_module.clone(),
        }
    }

    fn has_type(&self, name: &str) -> bool {
        self.types.contains(name) || crate::type_names::is_prelude_type(name)
    }

    /// Whether `module` is `of` or imports it.
    fn sees(&self, module: &Option<Vec<String>>, of: &Option<Vec<String>>) -> bool {
        let path = |module: &Option<Vec<String>>| match module {
            Some(path) => path.join("."),
            None => "<root>".to_string(),
        };
        let imports = self.modules.imports.get(&path(module));
        module == of || imports.is_some_and(|imports| imports.contains(&path(of)))
    }

    /// `of` with its supertraits, the nearest first.
    fn with_supertraits(&self, of: TraitRef) -> Vec<TraitRef> {
        let mut found = vec![of.clone()];
        let mut texts = BTreeSet::from([of.text()]);
        // The names on the way to a trait end the search in a cycle.
        let mut open = VecDeque::from([(of.clone(), vec![of.name])]);
        while let Some((next, way)) = open.pop_front() {
            let Some(def) = self.traits.get(&next.name) else {
                continue;
            };
            let names = def.names_for(&next.args);
            for supertrait in &def.supertraits {
                let args = supertrait.args.iter().map(|ty| with_types(ty, &names));
                let supertrait = TraitRef {
                    name: supertrait.name.clone(),
                    args: args.collect(),
                };
                if way.contains(&supertrait.name) || !texts.insert(supertrait.text()) {
                    continue;
                }
                let mut way = way.clone();
                way.push(supertrait.name.clone());
                found.push(supertrait.clone());
                open.push_back((supertrait, way));
            }
        }
        found
    }

    fn has_item(&self, of: &TraitRef, item: &str) -> bool {
        let def = self.traits.get(&of.name);
        def.is_some_and(|def| def.types.contains_key(item))
    }
}

impl DeclaredTrait {
    fn new(def: &ast::TraitDef, module: Option<Vec<String>>) -> Self {
        let generics = names(&def.generics);
        let own = named(generics.first().map_or(SELF_TYPE, String::as_str), def.span);
        let bounds = def.generics.first().into_iter().flat_map(|it| &it.bounds);
        let bounds = bounds.map(|bound| TraitRef {
            name: bound.clone(),
            args: vec![own.clone()],
        });
        let supertraits = def.supertraits.iter().map(|it| TraitRef {
            name: it.name.clone(),
            args: match it.args.is_empty() {
                true => vec![own.clone()],
                false => it.args.clone(),
            },
        });
        DeclaredTrait {
            module,
            supertraits: supertraits.chain(bounds).collect(),
            types: (def.types.iter())
                .map(|it| (it.name.clone(), it.bounds.clone()))
                .collect(),
            generics,
        }
    }

    /// What `Self` and the type parameters are for the type arguments `args`.
    fn names_for(&self, args: &[TypeExpr]) -> BTreeMap<String, TypeExpr> {
        let own = args.first().map(|ty| (SELF_TYPE.to_string(), ty.clone()));
        let generics = self.generics.iter().cloned().zip(args.iter().cloned());
        own.into_iter().chain(generics).collect()
    }
}

fn names(generics: &[ast::GenericParam]) -> Vec<String> {
    generics.iter().map(|it| it.name.clone()).collect()
}

fn named(name: &str, span: Span) -> TypeExpr {
    TypeExpr {
        kind: TypeKind::Named {
            name: name.to_string(),
            args: Vec::new(),
        },
        span,
    }
}

fn hole(span: Span) -> TypeExpr {
    TypeExpr {
        kind: TypeKind::Hole,
        span,
    }
}

/// The types that `ty` is made of: its type arguments, or the result of a function
/// type with effects.
fn inner_types(ty: &TypeExpr) -> &[TypeExpr] {
    match &ty.kind {
        TypeKind::Named { args, .. } => args,
        TypeKind::WithEffects { result, .. } => std::slice::from_ref(&**result),
        _ => &[],
    }
}

fn inner_types_mut(ty: &mut TypeExpr) -> std::slice::IterMut<'_, TypeExpr> {
    match &mut ty.kind {
        TypeKind::Named { args, .. } => args.iter_mut(),
        TypeKind::WithEffects { result, .. } => std::slice::from_mut(&mut **result).iter_mut(),
        _ => [].iter_mut(),
    }
}

/// `ty` with `change` of each type that it is made of.
fn with_inner_types(ty: &TypeExpr, mut change: impl FnMut(&TypeExpr) -> TypeExpr) -> TypeExpr {
    let mut new = ty.clone();
    inner_types_mut(&mut new).for_each(|ty| *ty = change(ty));
    new
}

/// `ty` with a type for each name in `names`.
fn with_types(ty: &TypeExpr, names: &BTreeMap<String, TypeExpr>) -> TypeExpr {
    if let TypeKind::Named { name, args } = &ty.kind {
        if let Some(found) = names.get(name).filter(|_| args.is_empty()) {
            return found.clone();
        }
    }
    with_inner_types(ty, |ty| with_types(ty, names))
}

fn names_of(effects: &[ast::EffectName]) -> BTreeSet<&str> {
    effects.iter().map(|it| it.name.as_str()).collect()
}

/// Whether `ty` is `pattern` with a type for each name in `params`.
fn matches(
    pattern: &TypeExpr,
    ty: &TypeExpr,
    params: &[String],
    found: &mut BTreeMap<String, TypeExpr>,
) -> bool {
    match (&pattern.kind, &ty.kind) {
        (TypeKind::Named { name, args }, _) if args.is_empty() && params.contains(name) => {
            let known = found.entry(name.clone()).or_insert_with(|| ty.clone());
            type_repr(known) == type_repr(ty)
        }
        (
            TypeKind::Named { name, args },
            TypeKind::Named {
                name: other,
                args: others,
            },
        ) => {
            name == other
                && args.len() == others.len()
                && (args.iter().zip(others)).all(|(a, b)| matches(a, b, params, found))
        }
        (
            TypeKind::WithEffects { result, effects },
            TypeKind::WithEffects {
                result: other,
                effects: others,
            },
        ) => names_of(effects) == names_of(others) && matches(result, other, params, found),
        _ => type_repr(pattern) == type_repr(ty),
    }
}

/// What a declaration says about the types in it.
#[derive(Clone, Default)]
struct Scope {
    /// The type parameters with their bounds.
    params: Vec<(String, Vec<String>)>,
    /// The bounds of the associated types, by the text of the type.
    bounds: Vec<(String, String)>,
    /// `Item = Int` of a bound, by the text of the associated type.
    equal: BTreeMap<String, TypeExpr>,
    /// The trait of the declaration or of the `impl`, for `Self::Item`.
    own: Option<TraitRef>,
    /// What `Self` is in an `impl`.
    self_type: Option<TypeExpr>,
    /// The new names of type parameters.
    renamed: BTreeMap<String, String>,
}

impl Scope {
    fn of_impl(def: &ast::ImplDef) -> Self {
        let mut scope = Scope::default();
        scope.add_params(&def.generics);
        if def.is_inherent {
            scope.self_type.clone_from(&def.target);
        } else {
            scope.self_type = def.trait_args.first().cloned();
            scope.own = Some(TraitRef {
                name: def.trait_name.clone(),
                args: def.trait_args.clone(),
            });
        }
        scope
    }

    fn add_params(&mut self, generics: &[ast::GenericParam]) {
        let params = generics.iter();
        let params = params.map(|it| (it.name.clone(), it.bounds.clone()));
        self.params.extend(params);
    }

    /// What the type parameters are for the type arguments `args`.
    fn names_for(&self, args: &[TypeExpr]) -> BTreeMap<String, TypeExpr> {
        let names = self.params.iter().map(|(name, _)| name.clone());
        names.zip(args.iter().cloned()).collect()
    }

    /// The bounds of the type parameter `name`. The nearest declaration counts.
    fn param(&self, name: &str) -> Option<&[String]> {
        let mut params = self.params.iter().rev();
        let (_, bounds) = params.find(|(param, _)| param == name)?;
        Some(bounds)
    }
}

/// What an associated type is in the place where it is written.
enum Found {
    Type(TypeExpr),
    None,
    Several(Vec<TraitRef>),
}

struct Resolver<'a> {
    declared: &'a Declared<'a>,
    module: Option<Vec<String>>,
    scope: Scope,
    /// How many `impl` blocks the search is in.
    steps: usize,
    diagnostics: Vec<Diagnostic>,
    /// The names of associated types with their traits.
    paths: Vec<(Span, String, String)>,
}

impl ChangeTypes for Resolver<'_> {
    fn ty(&mut self, ty: &mut TypeExpr) {
        let span = ty.span;
        let TypeKind::Named { name, args } = &mut ty.kind else {
            return inner_types_mut(ty).for_each(|ty| self.ty(ty));
        };
        let Some(item) = name.strip_prefix(ast::ASSOCIATED_TYPE_PREFIX) else {
            args.iter_mut().for_each(|arg| self.ty(arg));
            if args.is_empty() {
                if let Some(new) = self.scope.renamed.get(name) {
                    name.clone_from(new);
                    return;
                }
                self.report_bare_name(name, span);
            }
            if let Some(target) = self.target_of_alias(name, args) {
                *ty = self.with_span(self.known(target, true), span);
            }
            return;
        };
        let item = item.to_string();
        let Some(owner) = args.pop() else {
            return;
        };
        *ty = self.path(owner, &item, span, true);
    }

    fn name(&mut self, _name: &mut String, _span: Span) {}

    fn value(&mut self, name: &mut String, span: Span) {
        let Some((path, member)) = path_of_type(name) else {
            let path = name.split_once("::");
            let path = path.and_then(|(ty, rest)| Some((self.scope.renamed.get(ty)?, rest)));
            if let Some((ty, rest)) = path {
                *name = format!("{ty}::{rest}");
            }
            return;
        };
        let mut items = path.split("::");
        let first = named(items.next().unwrap_or_default(), span);
        let mut ty = items.fold(first, |owner, item| TypeExpr {
            kind: TypeKind::Named {
                name: format!("{}{item}", ast::ASSOCIATED_TYPE_PREFIX),
                args: vec![owner],
            },
            span,
        });
        let member = member.to_string();
        self.ty(&mut ty);
        *name = format!("{}::{member}", type_repr(&ty));
    }
}

impl Resolver<'_> {
    fn item(&mut self, item: &mut ast::Item) {
        match item {
            ast::Item::Function(func) => self.function_with_params(func),
            ast::Item::Struct(def) => {
                self.generics(&mut def.generics);
                struct_parts(self, def);
            }
            ast::Item::Enum(def) => {
                self.generics(&mut def.generics);
                enum_parts(self, def);
            }
            ast::Item::Trait(def) => {
                self.enter_params(&mut def.generics);
                let args = match &def.generics[..] {
                    [] => vec![named(SELF_TYPE, def.span)],
                    generics => generics.iter().map(|it| named(&it.name, it.span)).collect(),
                };
                self.scope.own = Some(TraitRef {
                    name: def.name.clone(),
                    args,
                });
                self.item_bounds(&mut def.generics);
                supertraits(self, def);
                self.check_types_of_trait(def);
                def.methods.iter_mut().for_each(|it| self.method(it));
            }
            ast::Item::Impl(def) => {
                self.refuse_types_in_head(def);
                self.enter_params(&mut def.generics);
                let head = def.trait_args.iter_mut().chain(&mut def.target);
                head.for_each(|ty| self.ty(ty));
                let of_impl = Scope::of_impl(def);
                self.scope.own = of_impl.own;
                self.scope.self_type = of_impl.self_type;
                self.item_bounds(&mut def.generics);
                self.check_types_of_impl(def);
                for ty in def.types.iter_mut().filter_map(|it| it.ty.as_mut()) {
                    self.ty(ty);
                }
                def.methods.iter_mut().for_each(|it| self.method(it));
            }
            ast::Item::Effect(_) => {}
        }
    }

    /// A function with type parameters of its own in a trait or an `impl`.
    fn method(&mut self, func: &mut ast::Function) {
        let scope = self.scope.clone();
        self.function_with_params(func);
        self.scope = scope;
    }

    fn function_with_params(&mut self, func: &mut ast::Function) {
        self.generics(&mut func.generics);
        self.function(func);
    }

    fn generics(&mut self, generics: &mut [ast::GenericParam]) {
        self.enter_params(generics);
        self.item_bounds(generics);
    }

    /// Brings `generics` into scope.
    fn enter_params(&mut self, generics: &mut [ast::GenericParam]) {
        for param in generics.iter_mut() {
            if self.declared.has_type(&param.name) {
                let number = self.scope.renamed.len() as u32;
                let new = generated_name(&param.name, number);
                let old = std::mem::replace(&mut param.name, new.clone());
                self.scope.renamed.insert(old, new);
            }
        }
        self.scope.add_params(generics);
    }

    fn item_bounds(&mut self, generics: &mut [ast::GenericParam]) {
        for bound in generics.iter_mut().flat_map(|it| &mut it.items) {
            self.item_bound(bound);
        }
    }

    fn item_bound(&mut self, bound: &mut ast::ItemBound<TypeExpr>) {
        if let Some((owner, item)) = associated_type(&bound.owner) {
            // The bounds are for the associated type, also when a bound says what it is.
            let (owner, item) = (owner.clone(), item.to_string());
            bound.owner = self.path(owner, &item, bound.owner.span, false);
        } else {
            self.ty(&mut bound.owner);
        }
        let text = type_repr(&bound.owner);
        let bounds = bound.bounds.iter().map(|it| (text.clone(), it.clone()));
        self.scope.bounds.extend(bounds);
        for equal in &mut bound.equal {
            let of = TraitRef {
                name: equal.bound.clone(),
                args: vec![bound.owner.clone()],
            };
            equal.item = self.found_or_error(&of, &equal.name, equal.span);
            self.ty(&mut equal.ty);
            if matches!(equal.item.kind, TypeKind::Hole) {
                continue;
            }
            let item = type_repr(&equal.item);
            // `A: Source[Item = B::Item], B: Source[Item = A::Item]` says it twice.
            if type_repr(&equal.ty) == item {
                continue;
            }
            if contains(&equal.ty, &item) {
                let shown = projection::shown(&item).into_owned();
                self.diagnostics.push(
                    self.error(
                        "E1347",
                        format!("the bound says that '{shown}' is a type with '{shown}' in it"),
                        equal.span,
                    )
                    .with_help("write a type that does not need itself"),
                );
                equal.ty = hole(equal.ty.span);
                continue;
            }
            let ty = equal.ty.clone();
            self.scope.equal.entry(item).or_insert(ty);
        }
    }

    /// The type `item` of the trait `of`, which a bound names.
    fn found_or_error(&mut self, of: &TraitRef, item: &str, span: Span) -> TypeExpr {
        if !self.declared.traits.contains_key(&of.name) {
            // The checker reports the trait.
            return hole(span);
        }
        match self.in_traits(vec![of.clone()], item) {
            Found::Type(ty) => {
                self.keep_trait(&ty, item, span);
                ty
            }
            Found::Several(traits) => self.report_several(&of.args[0], item, &traits, span),
            Found::None => self.report_not_in_trait(&of.name, item, span),
        }
    }

    /// Keeps the trait of the associated type `ty` for the name `item` at `span`.
    fn keep_trait(&mut self, ty: &TypeExpr, item: &str, span: Span) {
        if let TypeKind::Named { name, .. } = &ty.kind {
            if let Some((of, _)) = projection::parts_of_name(name) {
                self.paths.push((span, item.to_string(), of.to_string()));
            }
        }
    }

    /// The type that `owner::item` stands for. `is_known` puts the type of an equality
    /// in its place.
    fn path(&mut self, mut owner: TypeExpr, item: &str, span: Span, is_known: bool) -> TypeExpr {
        let found = match self.trait_of_path(&mut owner, item, span) {
            Some(Some(of)) => return self.known(self.with_span(of, span), is_known),
            Some(None) => return hole(span),
            None => {
                let is_unknown = matches!(&owner.kind, TypeKind::Named { name, .. }
                    if !(name == SELF_TYPE || name.starts_with(ast::ASSOCIATED_TYPE_PREFIX)
                        || self.scope.param(name).is_some()
                        || self.scope.renamed.contains_key(name)
                        || self.declared.has_type(name)));
                self.ty(&mut owner);
                if contains_hole(&owner) {
                    return hole(span);
                }
                if is_unknown {
                    // The checker reports the name.
                    return owner;
                }
                self.find(&owner, item)
            }
        };
        match found {
            Found::Type(ty) => {
                self.keep_trait(&ty, item, span);
                self.known(self.with_span(ty, span), is_known)
            }
            Found::None => self.report_unknown(&owner, item, span),
            Found::Several(traits) => self.report_several(&owner, item, &traits, span),
        }
    }

    fn with_span(&self, ty: TypeExpr, span: Span) -> TypeExpr {
        TypeExpr { span, ..ty }
    }

    /// The type that a bound in scope says for the associated type `ty`.
    fn known(&self, ty: TypeExpr, is_known: bool) -> TypeExpr {
        if !is_known || self.scope.equal.is_empty() {
            return ty;
        }
        self.with_equal(&ty, 0)
    }

    fn with_equal(&self, ty: &TypeExpr, steps: usize) -> TypeExpr {
        let new = with_inner_types(ty, |ty| self.with_equal(ty, steps));
        match self.scope.equal.get(&type_repr(&new)) {
            Some(known) if steps < MAX_STEPS => {
                self.with_span(self.with_equal(known, steps + 1), ty.span)
            }
            _ => new,
        }
    }

    /// The associated type of `Left[T]::Item`, where the owner is a trait. The outer
    /// `None` says that the owner is a type, and the inner one that it is an error.
    fn trait_of_path(
        &mut self,
        owner: &mut TypeExpr,
        item: &str,
        span: Span,
    ) -> Option<Option<TypeExpr>> {
        let TypeKind::Named { name, args } = &mut owner.kind else {
            return None;
        };
        let is_type = name == SELF_TYPE
            || self.scope.param(name).is_some()
            || self.scope.renamed.contains_key(name)
            || self.declared.has_type(name);
        let def = self.declared.traits.get(name).filter(|_| !is_type)?;
        args.iter_mut().for_each(|arg| self.ty(arg));
        let count = def.generics.len().max(1);
        if args.len() != count {
            let mut form = match &def.generics[..] {
                [] => vec!["T".to_string()],
                generics => generics.to_vec(),
            };
            form.iter_mut().zip(args.iter()).for_each(|(name, arg)| {
                *name = projection::shown(&type_repr(arg)).into_owned();
            });
            let arguments = match count {
                1 => "a type argument".to_string(),
                _ => format!("{count} type arguments"),
            };
            let message = format!("'{name}' is a trait and needs {arguments} here");
            let help = format!(
                "write `{}`, with the type that has the trait first",
                projection::full_form(name, item, &form)
            );
            let error = self.error("E1346", message, span).with_help(help);
            self.diagnostics.push(error);
            return Some(None);
        }
        if args.iter().any(contains_hole) {
            return Some(None);
        }
        let of = TraitRef {
            name: name.clone(),
            args: args.clone(),
        };
        let ty = self.found_or_error(&of, item, span);
        Some((!matches!(ty.kind, TypeKind::Hole)).then_some(ty))
    }

    /// The associated type `item` of the type `owner`.
    fn find(&mut self, owner: &TypeExpr, item: &str) -> Found {
        match self.in_traits(self.traits_in_scope(owner), item) {
            Found::None => {}
            found => return found,
        }
        let is_self = type_repr(owner) == SELF_TYPE;
        let owner = match self.scope.self_type.clone().filter(|_| is_self) {
            Some(ty) => ty,
            None => owner.clone(),
        };
        self.in_impls(&owner, item)
    }

    /// The traits that the scope gives the type `owner`.
    fn traits_in_scope(&self, owner: &TypeExpr) -> Vec<TraitRef> {
        let text = type_repr(owner);
        let bound = |name: &String| TraitRef {
            name: name.clone(),
            args: vec![owner.clone()],
        };
        let of_items = self.scope.bounds.iter().filter(|(ty, _)| *ty == text);
        let mut traits: Vec<_> = of_items.map(|(_, name)| bound(name)).collect();
        let TypeKind::Named { name, args } = &owner.kind else {
            return traits;
        };
        if let Some((of, item)) = projection::parts_of_name(name) {
            let def = self.declared.traits.get(of);
            let bounds = def.and_then(|def| def.types.get(item));
            traits.extend(bounds.into_iter().flatten().map(bound));
        }
        if !args.is_empty() {
            return traits;
        }
        if let Some(own) = &self.scope.own {
            let is_first = self.scope.self_type.is_none()
                && matches!(own.args.first(), Some(first) if type_repr(first) == text);
            if text == SELF_TYPE || is_first {
                traits.push(own.clone());
                // A trait in its own scope has all of them.
                return traits;
            }
        }
        traits.extend(self.scope.param(name).into_iter().flatten().map(bound));
        traits
    }

    /// The associated type `item` of `traits` or of their supertraits.
    fn in_traits(&self, traits: Vec<TraitRef>, item: &str) -> Found {
        let mut found: Vec<TraitRef> = Vec::new();
        for of in traits {
            // An unknown trait or a wrong number of type arguments is another error.
            for of in self.declared.with_supertraits(of) {
                let is_new = found.iter().all(|it| it.text() != of.text());
                if self.declared.has_item(&of, item) && is_new {
                    found.push(of);
                }
            }
        }
        self.only(found, item)
    }

    fn only(&self, mut found: Vec<TraitRef>, item: &str) -> Found {
        if found.len() > 1 {
            return Found::Several(found);
        }
        match found.pop() {
            Some(of) => Found::Type(TypeExpr {
                span: of.args[0].span,
                kind: TypeKind::Named {
                    name: projection::name_of(&of.name, item),
                    args: of.args,
                },
            }),
            None => Found::None,
        }
    }

    /// The associated type `item` of the traits with an `impl` for `owner`.
    fn in_impls(&mut self, owner: &TypeExpr, item: &str) -> Found {
        let owner = self.without_aliases(owner);
        // `T::Iter::Item` where only the `impl` says what `Iter` is.
        let owner = match self.value_of(&owner) {
            Some(value) => self.without_aliases(&value),
            None => owner,
        };
        let mut found: Vec<TraitRef> = Vec::new();
        for (name, impls) in &self.declared.impls {
            if !(self.declared.traits.get(name)).is_some_and(|it| it.types.contains_key(item)) {
                continue;
            }
            for def in impls {
                let Some(names) = self.types_for(def, std::slice::from_ref(&owner)) else {
                    continue;
                };
                let args = def.of.args.iter().map(|ty| with_types(ty, &names));
                let of = TraitRef {
                    name: name.clone(),
                    args: args.collect(),
                };
                if found.iter().all(|it| it.text() != of.text()) {
                    found.push(of);
                }
            }
        }
        let is_seen = |of: &&TraitRef| {
            let module = self.declared.traits.get(&of.name).map(|it| &it.module);
            module.is_some_and(|module| self.declared.sees(&self.module, module))
        };
        let seen: Vec<_> = found.iter().filter(is_seen).cloned().collect();
        match seen.is_empty() {
            true => self.only(found, item),
            false => self.only(seen, item),
        }
    }

    /// The types of the type parameters of `def` when it is for `args`, the first type
    /// arguments of its trait.
    fn types_for(
        &self,
        def: &DeclaredImpl,
        args: &[TypeExpr],
    ) -> Option<BTreeMap<String, TypeExpr>> {
        let params: Vec<_> = (def.scope.params.iter())
            .map(|(name, _)| name.clone())
            .collect();
        let mut names = BTreeMap::new();
        let mut pairs = def.of.args.iter().zip(args);
        let is_for = def.of.args.len() >= args.len()
            && pairs.all(|(pattern, ty)| {
                let pattern = self.without_aliases(pattern);
                matches(&pattern, ty, &params, &mut names)
            });
        is_for.then_some(names)
    }

    /// What an `impl` says that the associated type `ty` is.
    fn value_of(&mut self, ty: &TypeExpr) -> Option<TypeExpr> {
        let TypeKind::Named { name, args } = &ty.kind else {
            return None;
        };
        let (of, item) = projection::parts_of_name(name)?;
        if self.steps >= MAX_STEPS {
            return None;
        }
        let declared = self.declared;
        let impls = declared.impls.get(of).into_iter().flatten();
        for def in impls {
            let value = def.types.iter().find(|(name, _)| name == item);
            let (Some((_, value)), Some(names)) = (value, self.types_for(def, args)) else {
                continue;
            };
            let mut of_impl = self.in_scope(&def.scope);
            let mut value = value.clone();
            of_impl.ty(&mut value);
            let value = with_types(&value, &names);
            return Some(of_impl.value_of(&value).unwrap_or(value));
        }
        None
    }

    /// For the types of another declaration, which reports the errors in them.
    fn in_scope(&self, scope: &Scope) -> Self {
        Resolver {
            declared: self.declared,
            module: self.module.clone(),
            scope: scope.clone(),
            steps: self.steps + 1,
            diagnostics: Vec::new(),
            paths: Vec::new(),
        }
    }

    /// The type of the alias `name` when it has an associated type in it.
    fn target_of_alias(&self, name: &str, args: &[TypeExpr]) -> Option<TypeExpr> {
        let is_param = args.is_empty() && self.scope.param(name).is_some();
        let is_open = !is_param && self.declared.open_aliases.contains(name);
        let alias = (self.declared.aliases.get(name)).filter(|_| is_open)?;
        // The checker reports another number of type arguments, and an alias that
        // needs itself.
        if alias.scope.params.len() != args.len() || self.steps >= MAX_STEPS {
            return None;
        }
        let mut target = alias.target.clone();
        self.in_scope(&alias.scope).ty(&mut target);
        Some(with_types(&target, &alias.scope.names_for(args)))
    }

    /// `ty` with the type behind each alias in it.
    fn without_aliases(&self, ty: &TypeExpr) -> TypeExpr {
        let TypeKind::Named { name, args } = &ty.kind else {
            return with_inner_types(ty, |ty| self.without_aliases(ty));
        };
        let args: Vec<_> = args.iter().map(|arg| self.without_aliases(arg)).collect();
        if let Some(target) = self.target_of_alias(name, &args) {
            return self.in_scope(&self.scope).without_aliases(&target);
        }
        let alias = self.declared.aliases.get(name);
        let is_right = |it: &&Alias| it.scope.params.len() == args.len() && self.steps < MAX_STEPS;
        if let Some(alias) = alias.filter(is_right) {
            let target = with_types(&alias.target, &alias.scope.names_for(&args));
            return self.in_scope(&self.scope).without_aliases(&target);
        }
        TypeExpr {
            kind: TypeKind::Named {
                name: ast::canonical_primitive_type_name(name).to_string(),
                args,
            },
            span: ty.span,
        }
    }

    fn error(&self, code: &str, message: String, span: Span) -> Diagnostic {
        Diagnostic::error(code, message, self.declared.file_of(&self.module), span)
    }

    /// Reports `Item` where `Self::Item` is meant.
    fn report_bare_name(&mut self, name: &str, span: Span) {
        let is_known = self.scope.param(name).is_some() || self.declared.has_type(name);
        let Some(own) = self.scope.own.clone().filter(|_| !is_known) else {
            return;
        };
        let mut traits = self.declared.with_supertraits(own).into_iter();
        if !traits.any(|of| self.declared.has_item(&of, name)) {
            return;
        }
        let error = self
            .error(
                "E1346",
                format!("'{name}' alone is no type: it is an associated type of the trait"),
                span,
            )
            .with_help(format!("write `{SELF_TYPE}::{name}`"))
            .with_fix(SuggestedFix {
                message: format!("write `{SELF_TYPE}::` in front"),
                replacement: Some(format!("{SELF_TYPE}::")),
                start: Some(span.start),
                end: Some(span.start),
                confidence: Confidence::Certain,
            });
        self.diagnostics.push(error);
    }

    fn report_unknown(&mut self, owner: &TypeExpr, item: &str, span: Span) -> TypeExpr {
        let shown = projection::shown(&type_repr(owner)).into_owned();
        let is_param = matches!(&owner.kind, TypeKind::Named { name, args }
            if args.is_empty() && (name == SELF_TYPE || self.scope.param(name).is_some()));
        let is_open = is_param || projection::is_projection(&type_repr(owner));
        // The types that the bounds of the owner offer.
        let traits = self.traits_in_scope(owner).into_iter();
        let traits = traits.flat_map(|of| self.declared.with_supertraits(of));
        let offered: BTreeSet<String> = (traits)
            .filter_map(|of| self.declared.traits.get(&of.name))
            .flat_map(|def| def.types.keys().cloned())
            .collect();
        let with_item = (self.declared.traits.iter()).filter(|(_, it)| it.types.contains_key(item));
        let (seen, others): (Vec<_>, Vec<_>) =
            with_item.partition(|(_, def)| self.declared.sees(&self.module, &def.module));
        let with_item = if seen.is_empty() { others } else { seen };
        let with_item: Vec<&String> = with_item.into_iter().map(|(name, _)| name).collect();
        let message = match is_open {
            true => format!("no bound of '{shown}' has a type '{item}'"),
            false => format!("no trait of '{shown}' has a type '{item}'"),
        };
        let close = suggest::closest_name(item, offered.iter().map(String::as_str));
        let help = match (close, &with_item[..]) {
            (Some(close), _) => format!("did you mean `{shown}::{close}`?"),
            (None, [of]) if is_open && shown != SELF_TYPE => {
                format!("add the bound `{shown}: {of}`, a trait with a type '{item}'")
            }
            (None, [of]) if !is_open => {
                format!("'{of}' has a type '{item}': add an `impl` of it for '{shown}'")
            }
            (None, [_, _, ..]) if offered.is_empty() && shown != SELF_TYPE => {
                let traits = with_item.iter().map(|it| format!("'{it}'"));
                let traits = traits.collect::<Vec<_>>().join(", ");
                let what = match is_open {
                    true => format!("add one of them as a bound of '{shown}'"),
                    false => format!("add an `impl` of one of them for '{shown}'"),
                };
                format!("these traits have a type '{item}': {traits}; {what}")
            }
            _ if offered.is_empty() => {
                format!("a trait declares it with `type {item};`, and each `impl` says what it is")
            }
            _ => {
                let offered: Vec<_> = offered.iter().map(|it| format!("'{it}'")).collect();
                format!("it has {}", offered.join(", "))
            }
        };
        let error = self.error("E1346", message, span).with_help(help);
        self.diagnostics.push(error);
        hole(span)
    }

    fn report_not_in_trait(&mut self, of: &str, item: &str, span: Span) -> TypeExpr {
        let types = self.declared.traits.get(of).map(|def| &def.types);
        let names: Vec<_> = types.into_iter().flat_map(|it| it.keys()).collect();
        let help = match suggest::closest_name(item, names.iter().map(|it| it.as_str())) {
            Some(close) => format!("did you mean '{close}'?"),
            None if names.is_empty() => format!("declare it in '{of}' with `type {item};`"),
            None => {
                let names: Vec<_> = names.iter().map(|it| format!("'{it}'")).collect();
                format!("'{of}' has {}", names.join(", "))
            }
        };
        let message = format!("trait '{of}' has no type '{item}'");
        let error = self.error("E1346", message, span).with_help(help);
        self.diagnostics.push(error);
        hole(span)
    }

    fn report_several(
        &mut self,
        owner: &TypeExpr,
        item: &str,
        traits: &[TraitRef],
        span: Span,
    ) -> TypeExpr {
        let owner = projection::shown(&type_repr(owner)).into_owned();
        let forms = traits.iter().map(|of| {
            let args = of.args.iter();
            let args = args.map(|ty| projection::shown(&type_repr(ty)).into_owned());
            let args: Vec<_> = args.collect();
            format!("`{}`", projection::full_form(&of.name, item, &args))
        });
        let forms: Vec<_> = forms.collect();
        let traits: Vec<_> = traits.iter().map(|of| format!("'{}'", of.name)).collect();
        let message = match traits.iter().all(|name| *name == traits[0]) {
            true => format!(
                "'{owner}' implements {} more than once, and each time with a type '{item}'",
                traits[0]
            ),
            false => format!(
                "'{owner}::{item}' can be the type of the trait {}",
                traits.join(" or of ")
            ),
        };
        let help = format!("write {}", forms.join(" or "));
        let error = self.error("E1347", message, span).with_help(help);
        self.diagnostics.push(error);
        hole(span)
    }

    /// Reports a type that a trait declares twice (`E1345`).
    fn check_types_of_trait(&mut self, def: &ast::TraitDef) {
        for (index, ty) in def.types.iter().enumerate() {
            if def.types[..index].iter().any(|it| it.name == ty.name) {
                let message = format!("trait '{}' declares the type '{}' twice", def.name, ty.name);
                self.report_repeated(message, ty.name_span);
            }
        }
    }

    fn report_repeated(&mut self, message: String, span: Span) {
        let error = self.error("E1345", message, span);
        self.diagnostics
            .push(error.with_help("remove one of the two"));
    }

    /// Reports the types that the `impl` leaves out, and those that its trait does not
    /// have (`E1345`).
    fn check_types_of_impl(&mut self, def: &ast::ImplDef) {
        if def.is_inherent {
            for ty in &def.types {
                let error = self.error(
                    "E1084",
                    "an `impl` without a trait cannot have a type".to_string(),
                    ty.span,
                );
                self.diagnostics.push(error.with_help(format!(
                    "write `type {} = ..;` outside of the `impl`",
                    ty.name
                )));
            }
            return;
        }
        // The checker reports an unknown trait.
        let Some(of) = self.declared.traits.get(&def.trait_name) else {
            return;
        };
        for (index, ty) in def.types.iter().enumerate() {
            let name = &ty.name;
            if def.types[..index].iter().any(|it| it.name == *name) {
                let message = format!("the `impl` has the type '{name}' twice");
                self.report_repeated(message, ty.name_span);
            } else if !of.types.contains_key(name) {
                let close = suggest::closest_name(name, of.types.keys().map(String::as_str));
                let help = match close {
                    Some(close) => format!("did you mean '{close}'?"),
                    None => format!("remove it, or declare it in the trait with `type {name};`"),
                };
                let message = format!("trait '{}' has no type '{name}'", def.trait_name);
                let error = self.error("E1345", message, ty.name_span).with_help(help);
                self.diagnostics.push(error);
            }
        }
        let missing = (of.types.keys()).filter(|name| def.types.iter().all(|it| it.name != **name));
        let missing: Vec<_> = missing.collect();
        if missing.is_empty() {
            return;
        }
        let types: Vec<_> = def.trait_args.iter().map(type_repr).collect();
        let names: Vec<_> = missing.iter().map(|name| format!("'{name}'")).collect();
        let lines: Vec<_> = (missing.iter())
            .map(|name| format!("`type {name} = ..;`"))
            .collect();
        let message = format!(
            "the `impl` of '{}[{}]' does not say what the type{} {} {}",
            def.trait_name,
            types.join(", "),
            if names.len() == 1 { "" } else { "s" },
            names.join(" and "),
            if names.len() == 1 { "is" } else { "are" },
        );
        let help = format!("add {} to the `impl`", lines.join(" and "));
        let error = self.error("E1345", message, def.head).with_help(help);
        self.diagnostics.push(error);
    }

    /// Reports an associated type in the head of an `impl` (`E1352`).
    fn refuse_types_in_head(&mut self, def: &mut ast::ImplDef) {
        for ty in def.trait_args.iter_mut().chain(&mut def.target) {
            let mut search = Search {
                aliases: &self.declared.open_aliases,
                is_found: false,
            };
            search.ty(ty);
            if search.is_found {
                let error = self
                    .error(
                        "E1352",
                        "the head of an `impl` cannot name an associated type".to_string(),
                        ty.span,
                    )
                    .with_help("write the type that it stands for");
                self.diagnostics.push(error);
                *ty = hole(ty.span);
            }
        }
    }
}

impl Declared<'_> {
    fn file_of(&self, module: &Option<Vec<String>>) -> &str {
        let file = module
            .as_ref()
            .and_then(|path| self.modules.files.get(&path.join(".")));
        file.map_or(self.modules.entry_file, String::as_str)
    }
}

fn contains(ty: &TypeExpr, text: &str) -> bool {
    type_repr(ty) == text || inner_types(ty).iter().any(|ty| contains(ty, text))
}

fn contains_hole(ty: &TypeExpr) -> bool {
    matches!(ty.kind, TypeKind::Hole) || inner_types(ty).iter().any(contains_hole)
}
