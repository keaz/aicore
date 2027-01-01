use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use crate::alias_scope::{AliasScope, ExpandedAliases};
use crate::ast;
use crate::fn_effects;
use crate::ir;
use crate::self_type::{self_in_type, with_self_paths, without_self};

mod default_methods;
mod method_names;
mod try_new;

pub(crate) use default_methods::rename_types_of_path;
pub(crate) use try_new::{is_generated_try_new, TRY_NEW};

/// Name prefix of the hidden `Int` bindings that hold place-assignment
/// indexes (`v[i] = x`). The prefix cannot be written in source.
pub const PLACE_INDEX_BINDING_PREFIX: &str = "$place_index";

/// Whether the builder adds `Name::default()` for the struct: every field has a
/// default value.
fn has_default_function(def: &ast::StructDef) -> bool {
    def.fields.iter().all(|field| field.default_value.is_some())
}

/// Whether the method of a trait has a default body or a contract. Then a loaded
/// program has a function for it (see [`default_methods`]).
fn has_function_of_trait(method: &ast::Function) -> bool {
    method.is_default || method.requires.is_some() || method.ensures.is_some()
}

fn has_functions_of_trait(item: &ast::Item) -> bool {
    matches!(item, ast::Item::Trait(def) if def.methods.iter().any(has_function_of_trait))
}

/// Adds the modules of the functions that [`build_loaded`] puts after the items of
/// the program, so that `item_modules` has the module of every item of the IR:
/// first the `default` and `try_new` functions of the structs, then the functions for
/// the default bodies and contracts of trait methods.
pub fn add_modules_of_default_functions(
    program: &ast::Program,
    item_modules: &mut Vec<Option<Vec<String>>>,
) {
    item_modules.resize(program.items.len(), None);
    for (index, item) in program.items.iter().enumerate() {
        let ast::Item::Struct(def) = item else {
            continue;
        };
        for _ in [has_default_function(def), try_new::has_try_new(def)]
            .iter()
            .filter(|it| **it)
        {
            item_modules.push(item_modules[index].clone());
        }
    }
    for (index, item) in program.items.iter().enumerate() {
        let ast::Item::Trait(def) = item else {
            continue;
        };
        for _ in def.methods.iter().filter(|it| has_function_of_trait(it)) {
            item_modules.push(item_modules[index].clone());
        }
    }
}

/// The IR of one file for the source tools. The aliases stay as they are written.
pub fn build(program: &ast::Program) -> ir::Program {
    build_items(program, None, None, false)
}

/// Like [`build`], with `Self`, `Float` and `UInt` as they are written too. The formatter
/// uses it.
pub fn build_as_written(program: &ast::Program) -> ir::Program {
    build_items(program, None, None, true)
}

/// The IR of a loaded program, for the checker and the code generator. An alias
/// is replaced by its target where its name could mean something else (see
/// [`AliasScope`]).
pub fn build_loaded(
    program: &ast::Program,
    item_modules: &[Option<Vec<String>>],
    module_imports: &BTreeMap<String, BTreeSet<String>>,
) -> ir::Program {
    let aliases = AliasScope::new(program, item_modules, module_imports);
    // Only method naming and trait defaults need a second module table. A
    // program of free functions can also skip collecting all their names.
    let needs_methods = program
        .items
        .iter()
        .any(|item| matches!(item, ast::Item::Impl(_)) || has_functions_of_trait(item));
    let modules = needs_methods.then(|| {
        let mut modules = item_modules.to_vec();
        add_modules_of_default_functions(program, &mut modules);
        modules
    });
    build_items(program, aliases, modules.as_deref(), false)
}

/// `modules` has the modules of all items of the IR. Without them a default body and a
/// contract stay in their trait. `is_as_written` is for [`build_as_written`].
fn build_items(
    program: &ast::Program,
    aliases: Option<AliasScope>,
    modules: Option<&[Option<Vec<String>>]>,
    is_as_written: bool,
) -> ir::Program {
    let mut builder = Builder {
        aliases,
        is_as_written,
        effect_variables: Vec::new(),
        next_symbol: 1,
        next_place_index: 0,
        next_node: 1,
        next_type: 1,
        symbols: Vec::new(),
        types: Vec::new(),
        type_map: BTreeMap::new(),
        trait_contracts: BTreeMap::new(),
    };

    let mut items = Vec::with_capacity(program.items.len());
    // They come last: the module of an item is found by its index.
    let mut default_functions = Vec::new();
    for (index, item) in program.items.iter().enumerate() {
        if let Some(aliases) = &mut builder.aliases {
            aliases.enter_item(index);
        }
        items.push(builder.lower_item(item));
        if let ast::Item::Struct(def) = item {
            let function = builder.lower_struct_default_fn(def);
            default_functions.extend(function.map(ir::Item::Function));
            let function = builder.lower_try_new(def);
            default_functions.extend(function.map(ir::Item::Function));
        }
    }
    items.extend(default_functions);
    if let Some(aliases) = &builder.aliases {
        aliases.hide_expanded(&mut items);
    }
    if let Some(modules) = modules {
        let taken = builder.separate_methods(&mut items, modules);
        builder.separate_default_bodies(program, &mut items, modules, taken);
    }

    ir::Program {
        schema_version: ir::CURRENT_IR_SCHEMA_VERSION,
        module: program.module.as_ref().map(|m| m.path.clone()),
        imports: program.imports.iter().map(|i| i.path.clone()).collect(),
        items,
        symbols: builder.symbols,
        types: builder.types,
        generic_instantiations: Vec::new(),
        expr_type_hints: Default::default(),
        integer_types: Default::default(),
        types_with_effects: Default::default(),
        call_type_args: Default::default(),
        value_symbols: Default::default(),
        constant_values: Default::default(),
        allowed_values: Default::default(),
        allowed_at: Default::default(),
        ownership: Default::default(),
        core_impls: Default::default(),
        trait_method_impls: Default::default(),
        dyn_supertraits: Default::default(),
        measured_calls: Default::default(),
        checked_proofs: None,
        proved_steps: Default::default(),
        projections: Default::default(),
        trait_contracts: builder.trait_contracts,
        inherited_contracts: Default::default(),
        dyn_calls: Default::default(),
        span: program.span,
    }
}

/// The path of the module of an item.
type Module = Option<Vec<String>>;

struct Builder {
    /// `None` when all types stay as they are written.
    aliases: Option<AliasScope>,
    /// See [`build_as_written`].
    is_as_written: bool,
    /// The effect variables in scope: the written name and the one in the IR.
    effect_variables: Vec<(String, String)>,
    next_symbol: u32,
    next_place_index: u32,
    next_node: u32,
    next_type: u32,
    symbols: Vec<ir::Symbol>,
    types: Vec<ir::TypeDef>,
    type_map: BTreeMap<String, ir::TypeId>,
    /// See `ir::Program::trait_contracts`.
    trait_contracts: BTreeMap<ir::SymbolId, ir::SymbolId>,
}

impl Builder {
    fn lower_item(&mut self, item: &ast::Item) -> ir::Item {
        self.effect_variables.clear();
        match item {
            ast::Item::Function(func) => ir::Item::Function(self.lower_function(func)),
            ast::Item::Struct(def) => ir::Item::Struct(self.lower_struct(def)),
            ast::Item::Enum(def) => ir::Item::Enum(self.lower_enum(def)),
            ast::Item::Trait(def) => ir::Item::Trait(self.lower_trait(def)),
            ast::Item::Impl(def) => ir::Item::Impl(self.lower_impl(def)),
            ast::Item::Effect(def) => ir::Item::Effect(ir::EffectDef {
                symbol: self.push_symbol(&def.name, ir::SymbolKind::Effect, def.span),
                name: def.name.clone(),
                visibility: def.visibility,
                span: def.span,
            }),
        }
    }

    fn lower_generics<'a>(
        &mut self,
        generics: impl IntoIterator<Item = &'a ast::GenericParam>,
    ) -> Vec<ir::GenericParam> {
        let lower = |param: &ast::GenericParam| ir::GenericParam {
            name: param.name.clone(),
            bounds: param.bounds.clone(),
            items: (param.items.iter())
                .map(|it| it.map(|ty| self.lower_type(ty)))
                .collect(),
        };
        generics.into_iter().map(lower).collect()
    }

    fn lower_associated_types(
        &mut self,
        types: &[ast::AssociatedType<ast::TypeExpr>],
    ) -> Vec<ast::AssociatedType<ir::TypeId>> {
        let lower = |def: &ast::AssociatedType<ast::TypeExpr>| ast::AssociatedType {
            name: def.name.clone(),
            attrs: def.attrs.clone(),
            bounds: def.bounds.clone(),
            ty: def.ty.as_ref().map(|ty| self.lower_type(ty)),
            name_span: def.name_span,
            span: def.span,
        };
        types.iter().map(lower).collect()
    }

    fn lower_function(&mut self, func: &ast::Function) -> ir::Function {
        let symbol = self.push_symbol(&func.name, ir::SymbolKind::Function, func.span);
        let effect_variables = self.enter_effect_variables(func, symbol);
        let params = func
            .params
            .iter()
            .map(|param| {
                let sym = self.push_symbol(&param.name, ir::SymbolKind::Parameter, param.span);
                ir::Param {
                    symbol: sym,
                    name: param.name.clone(),
                    attrs: param.attrs.clone(),
                    ty: self.lower_type(&param.ty),
                    mutable_receiver: param.mutable_receiver,
                    span: param.span,
                }
            })
            .collect();
        ir::Function {
            symbol,
            name: func.name.clone(),
            visibility: func.visibility,
            attrs: func.attrs.clone(),
            is_async: func.is_async,
            is_unsafe: func.is_unsafe,
            is_extern: func.is_extern,
            extern_abi: func.extern_abi.clone(),
            is_intrinsic: func.is_intrinsic,
            intrinsic_abi: func.intrinsic_abi.clone(),
            is_total: func.is_total,
            is_const: func.is_const,
            default_method: ir::DefaultMethod::None,
            generics: self.lower_generics(&func.generics),
            effect_variables,
            params,
            ret_type: self.lower_type(&func.ret_type),
            effects: self.lower_effects(&func.effects),
            capabilities: func.capabilities.clone(),
            requires: func.requires.as_ref().map(|e| self.lower_expr(e)),
            ensures: func.ensures.as_ref().map(|e| self.lower_expr(e)),
            requires_clause_count: func.requires_clause_count,
            ensures_clause_count: func.ensures_clause_count,
            body: self.lower_block(&func.body),
            span: func.span,
        }
    }

    fn lower_struct(&mut self, def: &ast::StructDef) -> ir::StructDef {
        let symbol = self.push_symbol(&def.name, ir::SymbolKind::Struct, def.span);
        let fields = def
            .fields
            .iter()
            .map(|field| {
                let sym = self.push_symbol(&field.name, ir::SymbolKind::Field, field.span);
                ir::Field {
                    symbol: sym,
                    name: field.name.clone(),
                    visibility: field.visibility,
                    attrs: field.attrs.clone(),
                    ty: self.lower_type(&field.ty),
                    default_value: field
                        .default_value
                        .as_ref()
                        .map(|expr| self.lower_expr(expr)),
                    span: field.span,
                }
            })
            .collect();
        ir::StructDef {
            symbol,
            name: def.name.clone(),
            shape: def.shape,
            visibility: def.visibility,
            attrs: def.attrs.clone(),
            generics: self.lower_generics(&def.generics),
            fields,
            invariant: def.invariant.as_ref().map(|e| self.lower_expr(e)),
            span: def.span,
        }
    }

    fn lower_struct_default_fn(&mut self, def: &ast::StructDef) -> Option<ir::Function> {
        if !has_default_function(def) {
            return None;
        }

        let name = format!("{}::default", def.name);
        let symbol = self.push_symbol(&name, ir::SymbolKind::Function, def.span);
        let ret_type = self.lower_type(&ast::TypeExpr {
            kind: ast::TypeKind::Named {
                name: def.name.clone(),
                args: def
                    .generics
                    .iter()
                    .map(|generic| ast::TypeExpr {
                        kind: ast::TypeKind::Named {
                            name: generic.name.clone(),
                            args: Vec::new(),
                        },
                        span: generic.span,
                    })
                    .collect(),
            },
            span: def.span,
        });

        let body = ir::Block {
            node: self.next_node_id(),
            stmts: Vec::new(),
            tail: Some(Box::new(ir::Expr {
                node: self.next_node_id(),
                kind: ir::ExprKind::StructInit {
                    name: def.name.clone(),
                    fields: Vec::new(),
                },
                span: def.span,
            })),
            span: def.span,
        };

        Some(ir::Function {
            symbol,
            name,
            visibility: def.visibility,
            attrs: Vec::new(),
            is_async: false,
            is_unsafe: false,
            is_extern: false,
            extern_abi: None,
            is_intrinsic: false,
            intrinsic_abi: None,
            is_total: false,
            is_const: false,
            default_method: ir::DefaultMethod::None,
            generics: self.lower_generics(&def.generics),
            effect_variables: Vec::new(),
            params: Vec::new(),
            ret_type,
            effects: Vec::new(),
            capabilities: Vec::new(),
            requires: None,
            ensures: None,
            requires_clause_count: 0,
            ensures_clause_count: 0,
            body,
            span: def.span,
        })
    }

    fn lower_enum(&mut self, def: &ast::EnumDef) -> ir::EnumDef {
        let symbol = self.push_symbol(&def.name, ir::SymbolKind::Enum, def.span);
        let variants = def
            .variants
            .iter()
            .map(|variant| {
                let sym = self.push_symbol(&variant.name, ir::SymbolKind::Variant, variant.span);
                ir::VariantDef {
                    symbol: sym,
                    name: variant.name.clone(),
                    attrs: variant.attrs.clone(),
                    payload: variant.payload.as_ref().map(|t| self.lower_type(t)),
                    span: variant.span,
                }
            })
            .collect();
        ir::EnumDef {
            symbol,
            name: def.name.clone(),
            visibility: def.visibility,
            attrs: def.attrs.clone(),
            generics: self.lower_generics(&def.generics),
            variants,
            span: def.span,
        }
    }

    fn lower_trait(&mut self, def: &ast::TraitDef) -> ir::TraitDef {
        let symbol = self.push_symbol(&def.name, ir::SymbolKind::Trait, def.span);
        ir::TraitDef {
            symbol,
            name: def.name.clone(),
            visibility: def.visibility,
            attrs: def.attrs.clone(),
            generics: self.lower_generics(&def.generics),
            types: self.lower_associated_types(&def.types),
            supertraits: (def.supertraits.iter())
                .map(|it| ast::Supertrait {
                    name: it.name.clone(),
                    args: it.args.iter().map(|arg| self.lower_type(arg)).collect(),
                    span: it.span,
                })
                .collect(),
            methods: def
                .methods
                .iter()
                .map(|method| self.lower_trait_method(method, &def.name))
                .collect(),
            span: def.span,
        }
    }

    fn lower_impl(&mut self, def: &ast::ImplDef) -> ir::ImplDef {
        let symbol = self.push_symbol(&def.trait_name, ir::SymbolKind::Impl, def.span);
        let generics = self.lower_generics(&def.generics);
        if def.is_inherent {
            let written = def.target.clone().unwrap_or(ast::TypeExpr {
                kind: ast::TypeKind::Named {
                    name: def.trait_name.clone(),
                    args: Vec::new(),
                },
                span: def.span,
            });
            let target = self.without_aliases(written);
            let target_name = match &target.kind {
                ast::TypeKind::Named { name, .. } => name.clone(),
                ast::TypeKind::DynTrait { trait_name } => format!("dyn {trait_name}"),
                ast::TypeKind::Unit => def.trait_name.clone(),
                ast::TypeKind::WithEffects { .. } | ast::TypeKind::Hole => "<?>".to_string(),
            };
            let methods = def
                .methods
                .iter()
                .map(|method| self.lower_impl_method(def, method, &target, &target_name))
                .collect();
            return ir::ImplDef {
                symbol,
                trait_name: target_name,
                generics,
                visibility: def.visibility,
                attrs: def.attrs.clone(),
                trait_args: Vec::new(),
                target: Some(self.lower_type(&target)),
                types: self.lower_associated_types(&def.types),
                methods,
                is_inherent: true,
                span: def.span,
            };
        }
        // Methods are found by the name of the type, so an `impl` for an alias
        // is one for the type behind it.
        let expanded_before =
            (self.aliases.as_mut()).map(|scope| scope.set_expanded(ExpandedAliases::All));
        let written = def.trait_args.first().cloned().unwrap_or(ast::TypeExpr {
            kind: ast::TypeKind::Named {
                name: def.trait_name.clone(),
                args: Vec::new(),
            },
            span: def.span,
        });
        let target = self.without_aliases(written);
        let target_name = match &target.kind {
            ast::TypeKind::Named { name, .. } => {
                ast::canonical_primitive_type_name(name).to_string()
            }
            ast::TypeKind::DynTrait { trait_name } => format!("dyn {trait_name}"),
            ast::TypeKind::Unit => "()".to_string(),
            ast::TypeKind::WithEffects { .. } | ast::TypeKind::Hole => "<?>".to_string(),
        };
        let lowered = ir::ImplDef {
            symbol,
            trait_name: def.trait_name.clone(),
            generics,
            visibility: def.visibility,
            attrs: def.attrs.clone(),
            trait_args: def
                .trait_args
                .iter()
                .map(|arg| self.lower_type(arg))
                .collect(),
            target: def.trait_args.first().map(|arg| self.lower_type(arg)),
            types: {
                let mut types = def.types.clone();
                if !self.is_as_written {
                    let values = types.iter_mut().filter_map(|it| it.ty.as_mut());
                    values.for_each(|ty| self_in_type(ty, &target));
                }
                self.lower_associated_types(&types)
            },
            methods: def
                .methods
                .iter()
                .map(|method| self.lower_impl_method(def, method, &target, &target_name))
                .collect(),
            is_inherent: false,
            span: def.span,
        };
        if let (Some(scope), Some(before)) = (&mut self.aliases, expanded_before) {
            scope.set_expanded(before);
        }
        lowered
    }

    /// `ty` with the types behind all aliases in it.
    fn without_aliases(&mut self, ty: ast::TypeExpr) -> ast::TypeExpr {
        let Some(scope) = &mut self.aliases else {
            return ty;
        };
        let before = scope.set_expanded(ExpandedAliases::All);
        let expanded = scope.expand(&ty);
        scope.set_expanded(before);
        expanded.unwrap_or(ty)
    }

    fn lower_trait_method(&mut self, method: &ast::Function, _trait_name: &str) -> ir::Function {
        let symbol = self.push_symbol(&method.name, ir::SymbolKind::Function, method.span);
        let effect_variables = self.enter_effect_variables(method, symbol);
        let params = method
            .params
            .iter()
            .map(|param| {
                let sym = self.push_symbol(&param.name, ir::SymbolKind::Parameter, param.span);
                ir::Param {
                    symbol: sym,
                    name: param.name.clone(),
                    attrs: param.attrs.clone(),
                    ty: self.lower_type(&param.ty),
                    mutable_receiver: param.mutable_receiver,
                    span: param.span,
                }
            })
            .collect();
        ir::Function {
            symbol,
            name: method.name.clone(),
            visibility: method.visibility,
            attrs: method.attrs.clone(),
            is_async: method.is_async,
            is_unsafe: method.is_unsafe,
            is_extern: false,
            extern_abi: None,
            is_intrinsic: false,
            intrinsic_abi: None,
            is_total: method.is_total,
            is_const: method.is_const,
            default_method: match method.is_default {
                true => ir::DefaultMethod::WithBody,
                false => ir::DefaultMethod::None,
            },
            generics: self.lower_generics(&method.generics),
            effect_variables,
            params,
            ret_type: self.lower_type(&method.ret_type),
            effects: self.lower_effects(&method.effects),
            capabilities: method.capabilities.clone(),
            requires: method.requires.as_ref().map(|e| self.lower_expr(e)),
            ensures: method.ensures.as_ref().map(|e| self.lower_expr(e)),
            requires_clause_count: method.requires_clause_count,
            ensures_clause_count: method.ensures_clause_count,
            body: self.lower_block(&method.body),
            span: method.span,
        }
    }

    /// A method of the `impl` `def`. It has the type parameters of the `impl` too,
    /// except for the formatter, which prints it as it is written.
    fn lower_impl_method(
        &mut self,
        def: &ast::ImplDef,
        method: &ast::Function,
        target: &ast::TypeExpr,
        target_name: &str,
    ) -> ir::Function {
        let expanded = (!self.is_as_written).then(|| without_self(method, target, target_name));
        let method = expanded.as_ref().unwrap_or(method);
        let lowered_name = format!("{target_name}::{}", method.name);
        let symbol = self.push_symbol(&lowered_name, ir::SymbolKind::Function, method.span);
        let effect_variables = self.enter_effect_variables(method, symbol);
        let params = method
            .params
            .iter()
            .map(|param| {
                let sym = self.push_symbol(&param.name, ir::SymbolKind::Parameter, param.span);
                ir::Param {
                    symbol: sym,
                    name: param.name.clone(),
                    attrs: param.attrs.clone(),
                    ty: self.lower_type(&param.ty),
                    mutable_receiver: param.mutable_receiver,
                    span: param.span,
                }
            })
            .collect();
        let mut func = ir::Function {
            symbol,
            name: lowered_name,
            visibility: method.visibility,
            attrs: method.attrs.clone(),
            is_async: method.is_async,
            is_unsafe: method.is_unsafe,
            is_extern: method.is_extern,
            extern_abi: method.extern_abi.clone(),
            is_intrinsic: method.is_intrinsic,
            intrinsic_abi: method.intrinsic_abi.clone(),
            is_total: method.is_total,
            is_const: method.is_const,
            default_method: ir::DefaultMethod::None,
            generics: match self.is_as_written {
                true => self.lower_generics(&method.generics),
                false => {
                    let all = def.generics.iter().chain(&method.generics);
                    self.lower_generics(all)
                }
            },
            effect_variables,
            params,
            ret_type: self.lower_type(&method.ret_type),
            effects: self.lower_effects(&method.effects),
            capabilities: method.capabilities.clone(),
            requires: method.requires.as_ref().map(|e| self.lower_expr(e)),
            ensures: method.ensures.as_ref().map(|e| self.lower_expr(e)),
            requires_clause_count: method.requires_clause_count,
            ensures_clause_count: method.ensures_clause_count,
            body: self.lower_block(&method.body),
            span: method.span,
        };
        if !self.is_as_written {
            let target = self.lower_type(target);
            with_self_paths(&mut func, &self.type_text(target));
        }
        func
    }

    fn lower_type(&mut self, ty: &ast::TypeExpr) -> ir::TypeId {
        let expanded = self.aliases.as_mut().and_then(|scope| scope.expand(ty));
        let ty = expanded.as_ref().unwrap_or(ty);
        let repr = type_repr_with(ty, &self.effect_variables, self.is_as_written);
        self.type_id(repr)
    }

    /// The effect variables of `func`, which are in scope from here to the end of
    /// it.
    fn enter_effect_variables(
        &mut self,
        func: &ast::Function,
        symbol: ir::SymbolId,
    ) -> Vec<String> {
        let written = func.effect_variables.iter().map(|it| it.name.clone());
        self.effect_variables = written
            .map(|name| (name.clone(), fn_effects::variable(&name, symbol.0)))
            .collect();
        let own = self.effect_variables.iter().map(|(_, own)| own.clone());
        own.collect()
    }

    fn lower_effects(&self, effects: &[String]) -> Vec<String> {
        let effects = effects.iter();
        effects
            .map(|name| lower_effect(name, &self.effect_variables))
            .collect()
    }

    fn type_id<'a>(&mut self, repr: impl Into<Cow<'a, str>>) -> ir::TypeId {
        let repr = repr.into();
        if let Some(id) = self.type_map.get(repr.as_ref()) {
            return *id;
        }
        let repr = repr.into_owned();
        let id = ir::TypeId(self.next_type);
        self.next_type += 1;
        self.type_map.insert(repr.clone(), id);
        self.types.push(ir::TypeDef { id, repr });
        id
    }

    fn lower_block(&mut self, block: &ast::Block) -> ir::Block {
        let node = self.next_node_id();
        let mut stmts = Vec::with_capacity(block.stmts.len());
        for stmt in &block.stmts {
            self.lower_stmt(stmt, &mut stmts);
        }
        ir::Block {
            node,
            stmts,
            tail: block.tail.as_ref().map(|e| Box::new(self.lower_expr(e))),
            span: block.span,
        }
    }

    /// Lowers `target.path = expr`. Each index expression is bound to a
    /// hidden `Int` local first, so it is evaluated once, left to right,
    /// before the right-hand side.
    fn lower_place_assign(
        &mut self,
        target: &str,
        path: &[ast::PlaceProjection],
        op: Option<ast::BinOp>,
        expr: &ast::Expr,
        span: crate::span::Span,
        out: &mut Vec<ir::Stmt>,
    ) {
        let mut lowered_path = Vec::with_capacity(path.len());
        for projection in path {
            match projection {
                ast::PlaceProjection::Field { name, span } => {
                    lowered_path.push(ir::PlaceProjection::Field {
                        name: name.clone(),
                        span: *span,
                    });
                }
                ast::PlaceProjection::Index { index, span } => {
                    let binding = format!("{PLACE_INDEX_BINDING_PREFIX}{}", self.next_place_index);
                    self.next_place_index += 1;
                    let symbol = self.push_symbol(&binding, ir::SymbolKind::Local, *span);
                    out.push(ir::Stmt::Let {
                        symbol,
                        name: binding.clone(),
                        mutable: false,
                        ty: None,
                        pattern: None,
                        expr: self.lower_expr(index),
                        span: *span,
                    });
                    lowered_path.push(ir::PlaceProjection::Index {
                        binding,
                        span: *span,
                    });
                }
            }
        }
        out.push(ir::Stmt::Assign {
            target: target.to_string(),
            path: lowered_path,
            op,
            expr: self.lower_expr(expr),
            span,
        });
    }

    /// Lowers one statement into `out`. A place assignment with an index
    /// emits the hidden index bindings before the assignment.
    fn lower_stmt(&mut self, stmt: &ast::Stmt, out: &mut Vec<ir::Stmt>) {
        let lowered = match stmt {
            ast::Stmt::Let {
                name,
                mutable,
                ty,
                pattern,
                expr,
                span,
            } => {
                let symbol = self.push_symbol(name, ir::SymbolKind::Local, *span);
                ir::Stmt::Let {
                    symbol,
                    name: name.clone(),
                    mutable: *mutable,
                    ty: ty.as_ref().map(|t| self.lower_type(t)),
                    pattern: pattern.as_ref().map(|it| Box::new(self.lower_pattern(it))),
                    expr: self.lower_expr(expr),
                    span: *span,
                }
            }
            ast::Stmt::Assign {
                target,
                path,
                op,
                expr,
                span,
            } => {
                self.lower_place_assign(target, path, *op, expr, *span, out);
                return;
            }
            ast::Stmt::Expr { expr, span } => ir::Stmt::Expr {
                expr: self.lower_expr(expr),
                span: *span,
            },
            ast::Stmt::Return { expr, span } => ir::Stmt::Return {
                expr: expr.as_ref().map(|e| self.lower_expr(e)),
                span: *span,
            },
            ast::Stmt::Assert {
                expr,
                message,
                span,
            } => ir::Stmt::Assert {
                expr: self.lower_expr(expr),
                message: message.clone(),
                span: *span,
            },
        };
        out.push(lowered);
    }

    fn lower_expr(&mut self, expr: &ast::Expr) -> ir::Expr {
        let kind = match &expr.kind {
            ast::ExprKind::Int(v, meta) => ir::ExprKind::Int(*v, meta.clone()),
            ast::ExprKind::Float(v, meta) => ir::ExprKind::Float(*v, meta.clone()),
            ast::ExprKind::Bool(v) => ir::ExprKind::Bool(*v),
            ast::ExprKind::Char(v) => ir::ExprKind::Char(*v),
            ast::ExprKind::String(v) => ir::ExprKind::String(v.clone()),
            ast::ExprKind::TemplateLiteral { template, args } => ir::ExprKind::TemplateLiteral {
                template: template.clone(),
                args: args.iter().map(|a| self.lower_expr(a)).collect(),
            },
            ast::ExprKind::Unit => ir::ExprKind::Unit,
            ast::ExprKind::Var(v) => ir::ExprKind::Var(v.clone()),
            ast::ExprKind::Call {
                callee,
                args,
                arg_names,
                type_args,
                is_path,
            } => ir::ExprKind::Call {
                callee: Box::new(self.lower_expr(callee)),
                args: args.iter().map(|a| self.lower_expr(a)).collect(),
                arg_names: arg_names.clone(),
                symbol: None,
                type_args: type_args.iter().map(|ty| self.lower_type(ty)).collect(),
                is_path: *is_path,
            },
            ast::ExprKind::Closure {
                params,
                ret_type,
                body,
            } => ir::ExprKind::Closure {
                params: params
                    .iter()
                    .map(|param| ir::ClosureParam {
                        name: param.name.clone(),
                        ty: param.ty.as_ref().map(|ty| self.lower_type(ty)),
                        span: param.span,
                    })
                    .collect(),
                // An omitted return type is a hole the checker fills in.
                ret_type: match ret_type {
                    Some(ty) => self.lower_type(ty),
                    None => self.lower_type(&ast::TypeExpr {
                        kind: ast::TypeKind::Hole,
                        span: expr.span,
                    }),
                },
                body: self.lower_block(body),
            },
            ast::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => ir::ExprKind::If {
                cond: Box::new(self.lower_expr(cond)),
                then_block: self.lower_block(then_block),
                else_block: self.lower_block(else_block),
            },
            ast::ExprKind::While { cond, body, label } => ir::ExprKind::While {
                label: label.clone(),
                cond: Box::new(self.lower_expr(cond)),
                body: self.lower_block(body),
            },
            ast::ExprKind::Loop { body, label } => ir::ExprKind::Loop {
                label: label.clone(),
                body: self.lower_block(body),
            },
            ast::ExprKind::Break { expr, label } => ir::ExprKind::Break {
                label: label.clone(),
                expr: expr.as_ref().map(|expr| Box::new(self.lower_expr(expr))),
            },
            ast::ExprKind::Continue { label } => ir::ExprKind::Continue {
                label: label.clone(),
            },
            ast::ExprKind::Return { expr } => ir::ExprKind::Return {
                expr: expr.as_ref().map(|expr| Box::new(self.lower_expr(expr))),
            },
            ast::ExprKind::Match { expr, arms } => ir::ExprKind::Match {
                expr: Box::new(self.lower_expr(expr)),
                arms: arms
                    .iter()
                    .map(|arm| ir::MatchArm {
                        pattern: self.lower_pattern(&arm.pattern),
                        guard: arm.guard.as_ref().map(|g| self.lower_expr(g)),
                        body: self.lower_expr(&arm.body),
                        span: arm.span,
                    })
                    .collect(),
            },
            ast::ExprKind::Binary { op, lhs, rhs } => ir::ExprKind::Binary {
                op: *op,
                lhs: Box::new(self.lower_expr(lhs)),
                rhs: Box::new(self.lower_expr(rhs)),
            },
            ast::ExprKind::Unary { op, expr } => ir::ExprKind::Unary {
                op: *op,
                expr: Box::new(self.lower_expr(expr)),
            },
            ast::ExprKind::Borrow { mutable, expr } => ir::ExprKind::Borrow {
                mutable: *mutable,
                expr: Box::new(self.lower_expr(expr)),
            },
            ast::ExprKind::Await { expr } => ir::ExprKind::Await {
                expr: Box::new(self.lower_expr(expr)),
            },
            ast::ExprKind::Try { expr } => ir::ExprKind::Try {
                expr: Box::new(self.lower_expr(expr)),
            },
            ast::ExprKind::UnsafeBlock { block } => ir::ExprKind::UnsafeBlock {
                block: self.lower_block(block),
            },
            ast::ExprKind::Block { block } => ir::ExprKind::Block {
                block: self.lower_block(block),
            },
            ast::ExprKind::StructInit { name, fields } => ir::ExprKind::StructInit {
                name: name.clone(),
                fields: fields
                    .iter()
                    .map(|(name, expr, span)| (name.clone(), self.lower_expr(expr), *span))
                    .collect(),
            },
            ast::ExprKind::FieldAccess { base, field } => ir::ExprKind::FieldAccess {
                base: Box::new(self.lower_expr(base)),
                field: field.clone(),
            },
        };

        ir::Expr {
            node: self.next_node_id(),
            kind,
            span: expr.span,
        }
    }

    fn lower_pattern(&mut self, pattern: &ast::Pattern) -> ir::Pattern {
        let kind = match &pattern.kind {
            ast::PatternKind::Wildcard => ir::PatternKind::Wildcard,
            ast::PatternKind::Var(v) => ir::PatternKind::Var(v.clone()),
            ast::PatternKind::Int(v, meta) => ir::PatternKind::Int(*v, meta.clone()),
            ast::PatternKind::Bool(v) => ir::PatternKind::Bool(*v),
            ast::PatternKind::Char(v) => ir::PatternKind::Char(*v),
            ast::PatternKind::String(v) => ir::PatternKind::String(v.clone()),
            ast::PatternKind::Unit => ir::PatternKind::Unit,
            ast::PatternKind::Float(v) => ir::PatternKind::Float(*v),
            ast::PatternKind::Range {
                start,
                end,
                inclusive,
            } => ir::PatternKind::Range {
                start: start.clone(),
                end: end.clone(),
                inclusive: *inclusive,
            },
            ast::PatternKind::Binding { name, pattern } => ir::PatternKind::Binding {
                name: name.clone(),
                pattern: Box::new(self.lower_pattern(pattern)),
            },
            ast::PatternKind::Or { patterns } => ir::PatternKind::Or {
                patterns: patterns.iter().map(|a| self.lower_pattern(a)).collect(),
            },
            ast::PatternKind::Variant { name, args } => ir::PatternKind::Variant {
                name: name.clone(),
                args: args.iter().map(|a| self.lower_pattern(a)).collect(),
            },
            ast::PatternKind::Struct {
                name,
                fields,
                has_rest,
            } => ir::PatternKind::Struct {
                name: name.clone(),
                fields: fields
                    .iter()
                    .map(|field| ir::StructPatternField {
                        name: field.name.clone(),
                        pattern: self.lower_pattern(&field.pattern),
                    })
                    .collect(),
                has_rest: *has_rest,
            },
        };
        ir::Pattern {
            node: self.next_node_id(),
            kind,
            span: pattern.span,
        }
    }

    fn push_symbol(
        &mut self,
        name: &str,
        kind: ir::SymbolKind,
        span: crate::span::Span,
    ) -> ir::SymbolId {
        let id = ir::SymbolId(self.next_symbol);
        self.next_symbol += 1;
        self.symbols.push(ir::Symbol {
            id,
            name: name.to_string(),
            kind,
            span,
        });
        id
    }

    fn next_node_id(&mut self) -> ir::NodeId {
        let id = ir::NodeId(self.next_node);
        self.next_node += 1;
        id
    }
}

/// The name of a type in the IR. `Float` is `Float64` from here on; only the
/// AST keeps how the program spells it.
pub(crate) fn type_repr(ty: &ast::TypeExpr) -> String {
    type_repr_with(ty, &[], false).into_owned()
}

/// [`type_repr`] in a function with these effect variables, see [`lower_effect`]. With
/// `is_as_written`, `Float` stays `Float`. Borrow simple names for the interner
/// lookup. Only a new entry needs to own the text.
fn type_repr_with<'a>(
    ty: &'a ast::TypeExpr,
    variables: &[(String, String)],
    is_as_written: bool,
) -> Cow<'a, str> {
    let type_repr = |ty: &'a ast::TypeExpr| type_repr_with(ty, variables, is_as_written);
    if let Some((owner, name)) = crate::ast::associated_type(ty) {
        return format!("{}::{name}", type_repr(owner)).into();
    }
    match &ty.kind {
        ast::TypeKind::Unit => Cow::Borrowed("()"),
        ast::TypeKind::Named { name, args } => {
            if args.is_empty() && is_as_written {
                Cow::Borrowed(name)
            } else if args.is_empty() {
                Cow::Borrowed(ast::canonical_primitive_type_name(name))
            } else {
                let args = args.iter().map(type_repr).collect::<Vec<_>>().join(", ");
                format!("{name}[{args}]").into()
            }
        }
        ast::TypeKind::WithEffects { result, effects } => {
            let effects = effects.iter();
            let effects: Vec<_> = effects
                .map(|it| lower_effect(&it.name, variables))
                .collect();
            fn_effects::result_with(&type_repr(result), &effects).into()
        }
        ast::TypeKind::DynTrait { trait_name } => format!("dyn {trait_name}").into(),
        ast::TypeKind::Hole => Cow::Borrowed("<?>"),
    }
}

/// The name of an effect in the IR. An effect variable hides an effect of the
/// program with its name.
fn lower_effect(name: &str, variables: &[(String, String)]) -> String {
    let variable = variables.iter().find(|(written, _)| written == name);
    variable.map_or_else(|| name.to_string(), |(_, own)| own.clone())
}

#[cfg(test)]
mod tests {
    use crate::parser::parse;

    use super::build;

    #[test]
    fn builds_ir_with_stable_ids() {
        let src = "fn main() -> Int { let x = 1; x }";
        let (program, diagnostics) = parse(src, "test.liy");
        assert!(diagnostics.is_empty());
        let ir = build(&program.expect("program"));
        assert!(!ir.symbols.is_empty());
        assert_eq!(ir.symbols[0].id.0, 1);
    }

    #[test]
    fn interns_types() {
        let src = "fn f(x: Int) -> Int { x }\nfn g(y: Int) -> Int { y }";
        let (program, diagnostics) = parse(src, "test.liy");
        assert!(diagnostics.is_empty());
        let ir = build(&program.expect("program"));
        let int_count = ir.types.iter().filter(|t| t.repr == "Int").count();
        assert_eq!(int_count, 1);
    }

    #[test]
    fn simple_type_lookups_borrow_names_in_both_spelling_modes() {
        let src = "fn f(x: UInt, y: Float, z: UInt) -> Float { y }";
        let (program, errors) = crate::parser::parse_as_written(src, "test.liy");
        assert!(errors.is_empty());
        let program = program.expect("program");
        let crate::ast::Item::Function(f) = &program.items[0] else {
            panic!("expected function")
        };
        for (written, names) in [(true, ["UInt", "Float"]), (false, ["USize", "Float64"])] {
            let ir = if written {
                super::build_as_written(&program)
            } else {
                build(&program)
            };
            for (param, name) in f.params.iter().zip(names) {
                let repr = super::type_repr_with(&param.ty, &[], written);
                assert!(matches!(repr, std::borrow::Cow::Borrowed(_)));
                assert_eq!(repr, name);
                assert_eq!(ir.types.iter().filter(|ty| ty.repr == name).count(), 1);
            }
        }
    }

    #[test]
    fn preserves_generic_metadata_in_ir() {
        let src = r#"
fn id[T](x: T) -> T { x }
struct Box[T] { value: T }
enum Pair[T, U] { Mk(Result[T, U]) }
"#;
        let (program, diagnostics) = parse(src, "test.liy");
        assert!(diagnostics.is_empty());
        let ir = build(&program.expect("program"));

        let mut saw_fn = false;
        let mut saw_struct = false;
        let mut saw_enum = false;
        for item in &ir.items {
            match item {
                crate::ir::Item::Function(f) if f.name == "id" => {
                    saw_fn = true;
                    assert_eq!(f.generics.len(), 1);
                    assert_eq!(f.generics[0].name, "T");
                }
                crate::ir::Item::Struct(s) if s.name == "Box" => {
                    saw_struct = true;
                    assert_eq!(s.generics.len(), 1);
                    assert_eq!(s.generics[0].name, "T");
                }
                crate::ir::Item::Enum(e) if e.name == "Pair" => {
                    saw_enum = true;
                    assert_eq!(e.generics.len(), 2);
                    assert_eq!(e.generics[0].name, "T");
                    assert_eq!(e.generics[1].name, "U");
                }
                _ => {}
            }
        }
        assert!(saw_fn && saw_struct && saw_enum);
    }

    #[test]
    fn lowers_struct_field_defaults_to_ir() {
        let src = r#"
struct Config {
    port: Int = 40 + 2,
    enabled: Bool = true,
}
"#;
        let (program, diagnostics) = parse(src, "test.liy");
        assert!(diagnostics.is_empty(), "parse diagnostics={diagnostics:#?}");
        let ir = build(&program.expect("program"));
        let strukt = ir
            .items
            .iter()
            .find_map(|item| match item {
                crate::ir::Item::Struct(s) if s.name == "Config" => Some(s),
                _ => None,
            })
            .expect("struct Config");
        assert!(matches!(
            strukt.fields[0]
                .default_value
                .as_ref()
                .map(|expr| &expr.kind),
            Some(crate::ir::ExprKind::Binary {
                op: crate::ast::BinOp::Add,
                ..
            })
        ));
        assert!(matches!(
            strukt.fields[1]
                .default_value
                .as_ref()
                .map(|expr| &expr.kind),
            Some(crate::ir::ExprKind::Bool(true))
        ));
        let synthesized_default = ir
            .items
            .iter()
            .find_map(|item| match item {
                crate::ir::Item::Function(f) if f.name == "Config::default" => Some(f),
                _ => None,
            })
            .expect("synthesized Config::default");
        assert!(synthesized_default.params.is_empty());
    }
}
