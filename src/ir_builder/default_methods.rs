//! Default bodies of trait methods.
//!
//! In a loaded program each default body becomes a function in the module of the
//! trait. The function is generic over the type parameters of the trait, and the
//! trait is a bound of the first one. So the body is checked once, and it can call
//! the other methods of the trait on `self`:
//!
//! ```text
//! trait Shape[T] { fn twice(self: T) -> Int { self.area() * 2 } .. }
//! // fn Shape::twice[T: Shape](self: T) -> Int { self.area() * 2 }
//! ```
//!
//! Each `impl` that leaves the method out gets a method that calls the function
//! with the types of the `impl`:
//!
//! ```text
//! impl Shape[Circle] { .. }
//! // fn Circle::twice(self: Circle) -> Int { Shape::twice::[Circle](self) }
//! ```
//!
//! The later passes treat both like all other functions. [`ir::DefaultMethod`]
//! marks them, for the checks and the tools that only want what is written.

use std::collections::{BTreeMap, BTreeSet};

use super::Builder;
use crate::ast;
use crate::ir;
use crate::span::Span;
use crate::type_names::generated_name;
use crate::type_params;

/// The type parameter of the function with a default body when the trait has none.
const SELF_TYPE: &str = "Self";

type Module = Option<Vec<String>>;

/// A trait with a default body or more.
struct Defaults {
    /// The names of the type parameters of the trait.
    generics: Vec<String>,
    visibility: ast::Visibility,
    methods: Vec<DefaultBody>,
}

/// A trait method with a default body.
struct DefaultBody {
    /// As the trait declares it. The body is empty.
    declared: ir::Function,
    /// The function that has the body.
    function: String,
    /// The type parameters of the method that the function has too. The others
    /// have no use in it; they are there for the type of an `impl`.
    own_generics: Vec<String>,
}

/// The names of the functions and methods of each module.
struct TakenNames(BTreeSet<(Module, String)>);

impl TakenNames {
    /// A generated name for the function `method` of the type or trait `owner`.
    fn generate(&mut self, module: &Module, owner: &str, method: &str) -> String {
        let mut number = 1;
        loop {
            let name = format!("{}::{method}", generated_name(owner, number));
            if self.0.insert((module.clone(), name.clone())) {
                return name;
            }
            number += 1;
        }
    }

    /// `owner::method`, or a generated name when the module has a function with
    /// that one. Another trait can have a method with the same name.
    fn take(&mut self, module: &Module, owner: &str, method: &str) -> String {
        let name = format!("{owner}::{method}");
        match self.0.insert((module.clone(), name.clone())) {
            true => name,
            false => self.generate(module, owner, method),
        }
    }
}

impl Builder {
    /// Moves the default bodies of the traits in `items` to functions at the end of
    /// `items`, in the order of the program, and adds the methods that an `impl`
    /// leaves out. `modules` has the modules of the new functions too.
    pub(super) fn separate_default_bodies(
        &mut self,
        program: &ast::Program,
        items: &mut Vec<ir::Item>,
        modules: &[Module],
    ) {
        if !program.items.iter().any(super::has_default_methods) {
            return;
        }
        let mut taken = TakenNames(BTreeSet::new());
        for (item, module) in items.iter().zip(modules) {
            let functions = match item {
                ir::Item::Function(func) => std::slice::from_ref(func),
                ir::Item::Impl(def) => &def.methods,
                _ => &[],
            };
            let names = functions.iter().map(|it| (module.clone(), it.name.clone()));
            taken.0.extend(names);
        }
        let types = self.types.iter().map(|ty| (ty.id, ty.repr.clone()));
        let types: BTreeMap<_, _> = types.collect();

        // As in the resolver, the first trait with a name is the one that counts.
        let mut traits: BTreeMap<String, Defaults> = BTreeMap::new();
        let mut bodies = Vec::new();
        for (item, module) in items.iter_mut().zip(modules) {
            let ir::Item::Trait(def) = item else {
                continue;
            };
            let mut defaults = Defaults {
                generics: def.generics.iter().map(|it| it.name.clone()).collect(),
                visibility: def.visibility,
                methods: Vec::new(),
            };
            for index in 0..def.methods.len() {
                if def.methods[index].default_method != ir::DefaultMethod::WithBody {
                    continue;
                }
                let name = taken.generate(module, &def.name, &def.methods[index].name);
                let (body, own_generics) = self.function_of_default_body(def, index, name, &types);
                let declared = def.methods[index].clone();
                // A second method with the name is an error at the trait only.
                if !def.methods[..index]
                    .iter()
                    .any(|it| it.name == declared.name)
                {
                    defaults.methods.push(DefaultBody {
                        declared,
                        function: body.name.clone(),
                        own_generics,
                    });
                }
                bodies.push(ir::Item::Function(body));
            }
            traits.entry(def.name.clone()).or_insert(defaults);
        }

        let written = program.items.iter().zip(items.iter_mut()).zip(modules);
        for ((source, item), module) in written {
            let (ast::Item::Impl(source), ir::Item::Impl(def)) = (source, item) else {
                continue;
            };
            let Some(defaults) = traits.get(&def.trait_name) else {
                continue;
            };
            let has_types = def.trait_args.len() == defaults.generics.len().max(1);
            if def.is_inherent || !has_types {
                continue;
            }
            let end = source
                .trait_args
                .last()
                .map_or(def.span.end, |ty| ty.span.end);
            let head = Span::new(def.span.start, end);
            for method in &defaults.methods {
                let is_written = |it: &ir::Function| {
                    let name = it.name.rsplit("::").next();
                    it.default_method.is_none() && name == Some(&method.declared.name)
                };
                if !def.methods.iter().any(is_written) {
                    let target = self.type_text(def.trait_args[0]);
                    let owner = target.split('[').next().unwrap_or(&target);
                    let name = taken.take(module, owner, &method.declared.name);
                    let inherited = self.inherited_method(def, head, defaults, method, name);
                    def.methods.push(inherited);
                }
            }
        }
        items.extend(bodies);
    }

    /// The function with the default body of a method of `def`, and the type
    /// parameters that it has from the method. The method keeps an empty body.
    fn function_of_default_body(
        &mut self,
        def: &mut ir::TraitDef,
        index: usize,
        name: String,
        types: &BTreeMap<ir::TypeId, String>,
    ) -> (ir::Function, Vec<String>) {
        let method = &mut def.methods[index];
        let empty = ir::Block {
            node: self.next_node_id(),
            stmts: Vec::new(),
            tail: None,
            span: method.body.span,
        };
        let body = std::mem::replace(&mut method.body, empty);
        method.default_method = ir::DefaultMethod::Declared;
        let mut func = ir::Function {
            symbol: self.push_symbol(&name, ir::SymbolKind::Function, method.span),
            name,
            // The module of an `impl` calls it.
            visibility: ast::Visibility::Public,
            default_method: ir::DefaultMethod::Body,
            body,
            ..method.clone()
        };
        let mut own_generics = std::mem::take(&mut func.generics);
        own_generics.retain(|own| {
            type_params::is_named(&func, &own.name, types)
                && def.generics.iter().all(|it| it.name != own.name)
        });
        func.generics = def.generics.clone();
        match func.generics.first() {
            None => func.generics.push(ir::GenericParam {
                name: SELF_TYPE.to_string(),
                bounds: Vec::new(),
            }),
            Some(first) => {
                let names = BTreeMap::from([(SELF_TYPE.to_string(), first.name.clone())]);
                self.rename_types(&mut func, &names);
            }
        }
        let bounds = &mut func.generics[0].bounds;
        bounds.retain(|bound| *bound != def.name);
        bounds.push(def.name.clone());
        let own_names = own_generics.iter().map(|it| it.name.clone()).collect();
        func.generics.extend(own_generics);
        (func, own_names)
    }

    /// The method of the `impl` `def` that calls the function with the default body
    /// of `method`. Its name is `name`.
    fn inherited_method(
        &mut self,
        def: &ir::ImplDef,
        head: Span,
        defaults: &Defaults,
        method: &DefaultBody,
        name: String,
    ) -> ir::Function {
        let args: Vec<String> = def
            .trait_args
            .iter()
            .map(|ty| self.type_text(*ty))
            .collect();
        let mut names = BTreeMap::from([(SELF_TYPE.to_string(), args[0].clone())]);
        names.extend(defaults.generics.iter().cloned().zip(args.iter().cloned()));
        let generics = generics_of_inherited(def, &args, method, &mut names);

        let declared = &method.declared;
        let symbol = self.push_symbol(&name, ir::SymbolKind::Function, head);
        let params: Vec<_> = (declared.params.iter())
            .map(|param| ir::Param {
                symbol: self.push_symbol(&param.name, ir::SymbolKind::Parameter, head),
                name: param.name.clone(),
                attrs: Vec::new(),
                ty: self.type_with_names(param.ty, &names),
                mutable_receiver: param.mutable_receiver,
                span: head,
            })
            .collect();
        let ret_type = self.type_with_names(declared.ret_type, &names);
        let own_types = method.own_generics.iter();
        let own_types: Vec<_> = own_types
            .map(|own| self.type_id(names.get(own).unwrap_or(own).clone()))
            .collect();

        let mut value = |kind| ir::Expr {
            node: self.next_node_id(),
            kind,
            span: head,
        };
        let callee = value(ir::ExprKind::Var(method.function.clone()));
        let values = params.iter().map(|it| ir::ExprKind::Var(it.name.clone()));
        let values = values.map(&mut value).collect();
        let mut call = value(ir::ExprKind::Call {
            callee: Box::new(callee),
            args: values,
            arg_names: Vec::new(),
            symbol: None,
            type_args: def.trait_args.iter().copied().chain(own_types).collect(),
        });
        if declared.is_async {
            call = value(ir::ExprKind::Await {
                expr: Box::new(call),
            });
        }
        ir::Function {
            symbol,
            name,
            // A method of a trait is as visible as the trait.
            visibility: match declared.visibility {
                ast::Visibility::Private => defaults.visibility,
                visibility => visibility,
            },
            attrs: Vec::new(),
            default_method: ir::DefaultMethod::Inherited,
            generics,
            params,
            ret_type,
            body: ir::Block {
                node: self.next_node_id(),
                stmts: Vec::new(),
                tail: Some(Box::new(call)),
                span: head,
            },
            span: head,
            ..declared.clone()
        }
    }

    /// Replaces the names of types in the signature and in the body of `func`.
    fn rename_types(&mut self, func: &mut ir::Function, names: &BTreeMap<String, String>) {
        for param in &mut func.params {
            param.ty = self.type_with_names(param.ty, names);
        }
        func.ret_type = self.type_with_names(func.ret_type, names);
        self.rename_types_of_lets(&mut func.body, names);
        ir::visit_block_mut(&mut func.body, &mut |expr| {
            for block in ir::blocks_of_mut(expr) {
                self.rename_types_of_lets(block, names);
            }
            match &mut expr.kind {
                ir::ExprKind::Call { type_args, .. } => {
                    for ty in type_args {
                        *ty = self.type_with_names(*ty, names);
                    }
                }
                ir::ExprKind::Closure {
                    params, ret_type, ..
                } => {
                    for ty in params.iter_mut().filter_map(|param| param.ty.as_mut()) {
                        *ty = self.type_with_names(*ty, names);
                    }
                    *ret_type = self.type_with_names(*ret_type, names);
                }
                ir::ExprKind::Var(name) => {
                    for prefix in [ast::CAST_BUILTIN_PREFIX, ast::CONVERT_BUILTIN_PREFIX] {
                        if let Some(ty) = name.strip_prefix(prefix) {
                            *name = format!("{prefix}{}", with_names(ty, names));
                            break;
                        }
                    }
                }
                _ => {}
            }
        });
    }

    fn rename_types_of_lets(&mut self, block: &mut ir::Block, names: &BTreeMap<String, String>) {
        for stmt in &mut block.stmts {
            if let ir::Stmt::Let { ty: Some(ty), .. } = stmt {
                *ty = self.type_with_names(*ty, names);
            }
        }
    }

    fn type_with_names(&mut self, ty: ir::TypeId, names: &BTreeMap<String, String>) -> ir::TypeId {
        let text = self.type_text(ty);
        self.type_id(with_names(&text, names))
    }

    fn type_text(&self, ty: ir::TypeId) -> String {
        let index = self.types.partition_point(|it| it.id < ty);
        self.types[index].repr.clone()
    }
}

/// The type parameters of the method that `def` inherits, with the names that its
/// signature uses in `names`.
///
/// An `impl` for a type such as `Pair[A]` has its type parameters on its methods,
/// so a trait method can have parameters that only stand for them. Those of the
/// `impl` take their places, and the method has the number of type parameters that
/// a written one has.
fn generics_of_inherited(
    def: &ir::ImplDef,
    args: &[String],
    method: &DefaultBody,
    names: &mut BTreeMap<String, String>,
) -> Vec<ir::GenericParam> {
    let mut of_impl: Vec<ir::GenericParam> = Vec::new();
    let written = def.methods.iter().filter(|it| it.default_method.is_none());
    for generic in written.flat_map(|it| &it.generics) {
        if !args.iter().any(|ty| type_params::names(ty, &generic.name)) {
            continue;
        }
        match of_impl.iter_mut().find(|it| it.name == generic.name) {
            // The body can call each written method, so it needs what they need.
            Some(known) => {
                let new = generic
                    .bounds
                    .iter()
                    .filter(|it| !known.bounds.contains(it));
                let new: Vec<_> = new.cloned().collect();
                known.bounds.extend(new);
            }
            None => of_impl.push(generic.clone()),
        }
    }
    let taken: BTreeSet<String> = of_impl.iter().map(|it| it.name.clone()).collect();
    let mut of_impl = of_impl.into_iter();
    let mut generics = Vec::new();
    for generic in &method.declared.generics {
        let is_used = method.own_generics.contains(&generic.name);
        if let Some(of_impl) = (!is_used).then(|| of_impl.next()).flatten() {
            generics.push(of_impl);
            continue;
        }
        let is_free = !taken.contains(&generic.name)
            && !args.iter().any(|ty| type_params::names(ty, &generic.name));
        let name = match is_free {
            true => generic.name.clone(),
            false => generated_name(&generic.name, 1),
        };
        if is_used {
            names.insert(generic.name.clone(), name.clone());
        }
        let bounds = match is_used {
            true => generic.bounds.clone(),
            false => Vec::new(),
        };
        generics.push(ir::GenericParam { name, bounds });
    }
    generics.splice(0..0, of_impl);
    generics
}

/// The type `text` with the names in it replaced. The name after `dyn` is a trait.
fn with_names(text: &str, names: &BTreeMap<String, String>) -> String {
    let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(is_part) {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let (word, after) = rest.split_at(rest.find(|c| !is_part(c)).unwrap_or(rest.len()));
        let is_trait = out.ends_with("dyn ");
        let new = names.get(word).filter(|_| !is_trait);
        out.push_str(new.map_or(word, String::as_str));
        rest = after;
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::super::{build, build_loaded};
    use crate::ir::{DefaultMethod, Function, Item, Program};
    use crate::parser::parse;
    use crate::type_names::written;

    const SOURCE: &str = "trait Shape[T] { fn area(self: T) -> Int; \
                          fn twice(self: T) -> Int { self.area() * 2 } }\n\
                          struct Tile { side: Int }\n\
                          impl Shape[Tile] { fn area(self: Tile) -> Int { self.side } }\n\
                          impl Shape[Int] { fn area(self: Int) -> Int { self } \
                          fn twice(self: Int) -> Int { 0 } }\n";

    /// The names of the functions, with their part in a default body.
    fn functions(program: &Program) -> Vec<(String, DefaultMethod)> {
        let functions = program.items.iter().flat_map(|item| match item {
            Item::Function(func) => std::slice::from_ref(func),
            Item::Impl(def) => &def.methods,
            Item::Trait(def) => &def.methods,
            _ => &[],
        });
        let shown = |func: &Function| (written(&func.name).into_owned(), func.default_method);
        functions.map(shown).collect()
    }

    fn named(names: &[(&str, DefaultMethod)]) -> Vec<(String, DefaultMethod)> {
        let owned = names.iter().map(|(name, role)| (name.to_string(), *role));
        owned.collect()
    }

    #[test]
    fn a_default_body_is_one_function_and_a_method_of_each_impl_without_it() {
        let (program, diagnostics) = parse(SOURCE, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");

        use DefaultMethod::{Body, Declared, Inherited, None, WithBody};
        assert_eq!(
            functions(&build(&program)),
            named(&[
                ("area", None),
                ("twice", WithBody),
                ("Tile::area", None),
                ("Int::area", None),
                ("Int::twice", None),
            ])
        );
        let modules = vec![Option::None; program.items.len()];
        let loaded = build_loaded(&program, &modules, &Default::default());
        assert_eq!(
            functions(&loaded),
            named(&[
                ("area", None),
                ("twice", Declared),
                ("Tile::area", None),
                ("Tile::twice", Inherited),
                ("Int::area", None),
                ("Int::twice", None),
                ("Shape::twice", Body),
            ])
        );
    }
}
