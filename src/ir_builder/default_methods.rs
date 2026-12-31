//! Default bodies and contracts of trait methods.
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
//!
//! The contract of a method goes to the same function, so it is checked once too, with
//! the names that the module of the trait sees. A method without a default body gets a
//! function only for its contract. After the type checker, `contracts::inherit` copies
//! the clauses into the methods of each `impl`.

use std::collections::BTreeMap;

use super::method_names::TakenNames;
use super::{Builder, Module};
use crate::ast;
use crate::ir;
use crate::projection::with_names;
use crate::span::Span;
use crate::type_names::generated_name;
use crate::type_params;

/// The type parameter of the function with a default body when the trait has none.
const SELF_TYPE: &str = "Self";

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

impl Builder {
    /// Moves the default bodies of the traits in `items` to functions at the end of
    /// `items`, in the order of the program, and adds the methods that an `impl`
    /// leaves out. `modules` has the modules of the new functions too, and `taken`
    /// the names of the written ones.
    pub(super) fn separate_default_bodies(
        &mut self,
        program: &ast::Program,
        items: &mut Vec<ir::Item>,
        modules: &[Module],
        mut taken: TakenNames,
    ) {
        if !program.items.iter().any(super::has_functions_of_trait) {
            return;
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
                let method = &def.methods[index];
                let has_body = method.default_method == ir::DefaultMethod::WithBody;
                let has_contract = method.requires.is_some() || method.ensures.is_some();
                if !has_body && !has_contract {
                    continue;
                }
                let name = taken.generate(module, &def.name, &def.methods[index].name);
                let (body, own_generics) = self.function_of_default_body(def, index, name, &types);
                let declared = def.methods[index].clone();
                if has_contract {
                    self.trait_contracts.insert(declared.symbol, body.symbol);
                }
                // A second method with the name is an error at the trait only.
                if has_body
                    && !def.methods[..index]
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
                    let name = taken.take_method(
                        module,
                        &def.trait_name,
                        &def.generics,
                        owner,
                        &method.declared.name,
                    );
                    let inherited = self.inherited_method(def, head, defaults, method, name);
                    def.methods.push(inherited);
                }
            }
        }
        items.extend(bodies);
    }

    /// The function with the default body and the contract of a method of `def`, and the
    /// type parameters that it has from the method. The method keeps an empty body and
    /// no contract.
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
        let kind = match method.default_method {
            ir::DefaultMethod::WithBody => {
                method.default_method = ir::DefaultMethod::Declared;
                ir::DefaultMethod::Body
            }
            _ => ir::DefaultMethod::Contract,
        };
        let mut func = ir::Function {
            symbol: self.push_symbol(&name, ir::SymbolKind::Function, method.span),
            name,
            // The module of an `impl` calls it.
            visibility: ast::Visibility::Public,
            default_method: kind,
            requires: method.requires.take(),
            ensures: method.ensures.take(),
            requires_clause_count: std::mem::take(&mut method.requires_clause_count),
            ensures_clause_count: std::mem::take(&mut method.ensures_clause_count),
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
                items: Vec::new(),
            }),
            Some(first) => {
                let names = BTreeMap::from([(SELF_TYPE.to_string(), first.name.clone())]);
                self.rename_types(&mut func, &names);
                self.rename_item_bounds(&mut own_generics, &names);
                self.rename_item_bounds(&mut func.generics, &names);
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
        let mut generics = generics_of_inherited(def, method, &mut names);
        self.rename_item_bounds(&mut generics[def.generics.len()..], &names);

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
            .map(|own| self.type_id(names.get(own).unwrap_or(own).as_str()))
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
            is_path: declared.is_const,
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

    /// Replaces the names of types in the signature, the contract and the body of `func`.
    fn rename_types(&mut self, func: &mut ir::Function, names: &BTreeMap<String, String>) {
        for param in &mut func.params {
            param.ty = self.type_with_names(param.ty, names);
        }
        func.ret_type = self.type_with_names(func.ret_type, names);
        self.rename_types_of_lets(&mut func.body, names);
        ir::visit_block_mut(&mut func.body, &mut |expr| {
            self.rename_types_of_expr(expr, names)
        });
        for clause in func.requires.iter_mut().chain(&mut func.ensures) {
            ir::visit_expr_mut(clause, &mut |expr| self.rename_types_of_expr(expr, names));
        }
    }

    /// Replaces the names of types that `expr` itself has.
    fn rename_types_of_expr(&mut self, expr: &mut ir::Expr, names: &BTreeMap<String, String>) {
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
            ir::ExprKind::Var(name) => rename_types_of_path(name, names),
            _ => {}
        }
    }

    fn rename_item_bounds(
        &mut self,
        generics: &mut [ir::GenericParam],
        names: &BTreeMap<String, String>,
    ) {
        for bound in generics.iter_mut().flat_map(|it| &mut it.items) {
            for ty in bound.types_mut() {
                *ty = self.type_with_names(*ty, names);
            }
        }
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

    pub(super) fn type_text(&self, ty: ir::TypeId) -> String {
        let index = self.types.partition_point(|it| it.id < ty);
        self.types[index].repr.clone()
    }
}

/// Replaces the names of types in the name of a value: `Self::SIZE`, `Self::zero` and
/// `Self::Item::zero`.
pub(crate) fn rename_types_of_path(name: &mut String, names: &BTreeMap<String, String>) {
    if let Some((owner, member)) = name.split_once("::") {
        *name = format!("{}::{member}", with_names(owner, names));
    }
    for prefix in [ast::CAST_BUILTIN_PREFIX, ast::CONVERT_BUILTIN_PREFIX] {
        if let Some(ty) = name.strip_prefix(prefix) {
            *name = format!("{prefix}{}", with_names(ty, names));
            break;
        }
    }
}

/// The type parameters of the method that `def` inherits, with the names that its
/// signature uses in `names`: those of the `impl`, and then as many as the trait
/// declares for the method.
fn generics_of_inherited(
    def: &ir::ImplDef,
    method: &DefaultBody,
    names: &mut BTreeMap<String, String>,
) -> Vec<ir::GenericParam> {
    let mut generics = def.generics.clone();
    for generic in &method.declared.generics {
        let is_free = def.generics.iter().all(|it| it.name != generic.name);
        let name = match is_free {
            true => generic.name.clone(),
            false => generated_name(&generic.name, 1),
        };
        let (mut bounds, mut items) = (Vec::new(), Vec::new());
        if method.own_generics.contains(&generic.name) {
            names.insert(generic.name.clone(), name.clone());
            bounds.clone_from(&generic.bounds);
            items.clone_from(&generic.items);
        }
        generics.push(ir::GenericParam {
            name,
            bounds,
            items,
        });
    }
    generics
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
    fn a_trait_alone_still_gets_its_generated_function() {
        let source = "trait Shape[T] { fn area(self: T) -> Int { 42 } }";
        let (program, diagnostics) = parse(source, "test.liy");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let modules = vec![Some(vec!["shapes".to_string()])];
        let loaded = build_loaded(&program, &modules, &Default::default());
        assert_eq!(
            functions(&loaded),
            named(&[
                ("area", DefaultMethod::Declared),
                ("Shape::area", DefaultMethod::Body),
            ])
        );
    }

    #[test]
    fn a_default_body_is_one_function_and_a_method_of_each_impl_without_it() {
        let (program, diagnostics) = parse(SOURCE, "test.liy");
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
