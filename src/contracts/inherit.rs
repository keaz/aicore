//! The contracts of trait methods in the `impl` blocks.
//!
//! The clauses of a trait method are in a function in the module of the trait (see
//! `ir_builder::default_methods`), where the type checker checks them once. After it,
//! [`inherit`] copies them into the methods of each `impl`, with the parameters and the
//! types of the method:
//!
//! - `ensures`: the clauses of the trait come before those of the method. The method
//!   promises all of them.
//! - `requires`: a method without such a clause gets those of the trait. A method with
//!   its own clauses has only these, and each of them must be true whenever those of the
//!   trait are. `contracts::of_trait` checks that.
//!
//! So the later passes see one contract, which the method checks when it starts and when
//! it returns, whoever calls it. A copy has the types and functions that the type checker
//! found for the clause of the trait. A check of the copy could find others: a method
//! `len` of the type itself goes before the `len` of a trait that the clause means.
//!
//! A method that an `impl` leaves out runs the function with the default body, which has
//! the contract. Such a method gets no copy, but its callers see one.

use std::collections::{BTreeMap, BTreeSet};

use super::{clone_expr, head_of, names, old, IdAlloc, SourceFiles};
use crate::ast::BinOp;
use crate::const_eval::IntKind;
use crate::ir;
use crate::ir_builder::rename_types_of_path;
use crate::projection::with_names;
use crate::typecheck::TypecheckOutput;

/// The type of the receiver in a trait without type parameters.
const SELF_TYPE: &str = "Self";
/// The name of the returned value in an `ensures` clause.
const RESULT: &str = "result";

/// The functions with the contracts of the trait methods of a program.
pub(crate) struct TraitContracts<'p> {
    program: &'p ir::Program,
    /// As in the resolver, the first trait with a name is the one that counts.
    traits: BTreeMap<&'p str, &'p ir::TraitDef>,
    functions: BTreeMap<ir::SymbolId, &'p ir::Function>,
}

impl<'p> TraitContracts<'p> {
    pub(crate) fn of(program: &'p ir::Program) -> Self {
        let mut traits = BTreeMap::new();
        for item in &program.items {
            if let ir::Item::Trait(def) = item {
                traits.entry(def.name.as_str()).or_insert(def);
            }
        }
        let functions = program.items.iter().filter_map(|item| match item {
            ir::Item::Function(func) if func.default_method.is_function_of_trait() => {
                Some((func.symbol, func))
            }
            _ => None,
        });
        Self {
            program,
            traits,
            functions: functions.collect(),
        }
    }

    /// The method of the trait that `method` of the `impl` `def` implements.
    fn trait_method(
        &self,
        def: &ir::ImplDef,
        method: &ir::Function,
    ) -> Option<(&'p ir::TraitDef, &'p ir::Function)> {
        if def.is_inherent || method.is_const {
            return None;
        }
        let of_trait = self.traits.get(def.trait_name.as_str())?;
        let name = method.name.rsplit("::").next();
        let mut methods = of_trait.methods.iter();
        let declared = methods.find(|it| Some(it.name.as_str()) == name)?;
        (declared.params.len() == method.params.len()).then_some((of_trait, declared))
    }

    /// The function with the contract of the trait method that `method` implements.
    pub(crate) fn of_method(
        &self,
        def: &ir::ImplDef,
        method: &ir::Function,
    ) -> Option<&'p ir::Function> {
        let (_, declared) = self.trait_method(def, method)?;
        self.of_trait_method(declared.symbol)
    }

    pub(crate) fn of_trait_method(&self, declared: ir::SymbolId) -> Option<&'p ir::Function> {
        let contract = self.program.trait_contracts.get(&declared)?;
        self.functions.get(contract).copied()
    }

    /// The functions of [`Self::of_method`], by the methods of all `impl` blocks.
    pub(crate) fn of_methods(&self) -> BTreeMap<ir::SymbolId, &'p ir::Function> {
        let impls = self.program.items.iter().filter_map(|item| match item {
            ir::Item::Impl(def) => Some(def),
            _ => None,
        });
        let methods = impls.flat_map(|def| def.methods.iter().map(move |method| (def, method)));
        methods
            .filter_map(|(def, method)| Some((method.symbol, self.of_method(def, method)?)))
            .collect()
    }
}

/// The `requires` clauses of the trait method `contract` with the parameters of `method`,
/// for code that only looks at comparisons of parameters with numbers.
pub(crate) fn requires_for_ranges(
    contract: &ir::Function,
    method: &ir::Function,
) -> Option<ir::Expr> {
    let mut requires = contract.requires.clone()?;
    let params = contract.params.iter().zip(&method.params);
    let params: BTreeMap<_, _> = params.map(|(old, new)| (&old.name, &new.name)).collect();
    ir::visit_expr_mut(&mut requires, &mut |expr| {
        if let ir::ExprKind::Var(name) = &mut expr.kind {
            // Another name is a constant, also when the method has a parameter like it.
            if let Some(new) = params.get(name) {
                *name = new.to_string();
            } else if method.params.iter().any(|param| param.name == *name) {
                name.clear();
            }
        }
    });
    Some(requires)
}

/// A method of an `impl` whose trait method has a contract, or that has a `requires`
/// clause of its own.
struct Method {
    item: usize,
    index: usize,
    declared: ir::SymbolId,
    contract: Option<ir::Function>,
    /// The types behind the type parameters of `contract`.
    types: BTreeMap<String, String>,
    is_from_other_file: bool,
}

fn methods_with_contracts(files: SourceFiles) -> Vec<Method> {
    let program = files.program;
    let contracts = TraitContracts::of(program);
    let types = program.types.iter().map(|ty| (ty.id, ty.repr.as_str()));
    let types: BTreeMap<_, _> = types.collect();
    let mut found = Vec::new();
    for (item, def) in program.items.iter().enumerate() {
        let ir::Item::Impl(def) = def else {
            continue;
        };
        for (index, method) in def.methods.iter().enumerate() {
            let Some((of_trait, declared)) = contracts.trait_method(def, method) else {
                continue;
            };
            let contract = contracts.of_trait_method(declared.symbol);
            if contract.is_none() && method.requires.is_none() {
                continue;
            }
            let args = def.trait_args.iter().filter_map(|ty| types.get(ty));
            let args: Vec<_> = args.map(|ty| ty.to_string()).collect();
            let params = of_trait.generics.iter().map(|it| it.name.clone());
            let mut names: BTreeMap<_, _> = params.zip(args.iter().cloned()).collect();
            names.extend(args.first().map(|ty| (SELF_TYPE.to_string(), ty.clone())));
            let own = ir::own_generics(&def.generics, method);
            let own = declared.generics.iter().zip(own);
            names.extend(own.map(|(old, new)| (old.name.clone(), new.name.clone())));
            found.push(Method {
                item,
                index,
                declared: declared.symbol,
                is_from_other_file: contract
                    .is_some_and(|it| files.of_symbol(it.symbol) != files.of_item(item)),
                contract: contract.cloned(),
                types: names,
            });
        }
    }
    found
}

/// Gives each method of an `impl` the clauses that it takes from its trait. `program` has
/// passed the type checker without errors, and `checked` gets the facts about the copies.
pub(crate) fn inherit(
    program: &mut ir::Program,
    checked: &mut TypecheckOutput,
    file: &str,
    item_modules: &[Option<Vec<String>>],
    module_files: &BTreeMap<String, String>,
) {
    let methods = methods_with_contracts(SourceFiles {
        program,
        file,
        item_modules: Some(item_modules),
        module_files: Some(module_files),
    });
    if methods.is_empty() {
        return;
    }
    let mut copies = Copies::new(program, checked);
    for of_trait in methods {
        let Some(mut method) = copies.method(&of_trait) else {
            continue;
        };
        let inherited = copies.inherit(&mut method, &of_trait);
        let all = &mut copies.program.inherited_contracts;
        all.insert(method.symbol, inherited);
        if let ir::Item::Impl(def) = &mut copies.program.items[of_trait.item] {
            def.methods[of_trait.index] = method;
        }
    }
}

/// Moves the clauses that come from a trait in another file to the heads of their
/// methods. The code of a function only has places in one file.
pub(super) fn use_places_of_methods(program: &mut ir::Program) {
    let inherited = &program.inherited_contracts;
    for item in &mut program.items {
        let ir::Item::Impl(def) = item else {
            continue;
        };
        for method in &mut def.methods {
            let of_trait = inherited.get(&method.symbol);
            let Some(of_trait) = of_trait.filter(|it| it.is_from_other_file) else {
                continue;
            };
            let head = head_of(method);
            let mut place = |clause: &mut ir::Expr| {
                ir::visit_expr_mut(clause, &mut |expr| expr.span = head);
            };
            if of_trait.has_requires {
                method.requires.iter_mut().for_each(&mut place);
            }
            let own = method.ensures_clauses().len() - of_trait.ensures_count;
            // The clauses of the method are the last right sides.
            let mut clauses = method.ensures.as_mut();
            for _ in 0..own {
                clauses = clauses.and_then(|it| match &mut it.kind {
                    ir::ExprKind::Binary { lhs, .. } => Some(lhs.as_mut()),
                    _ => None,
                });
            }
            let clauses = clauses.filter(|_| of_trait.ensures_count > 0);
            clauses.into_iter().for_each(&mut place);
        }
    }
}

/// Copies of clauses, and what the type checker knows about each expression in them.
struct Copies<'p> {
    program: &'p mut ir::Program,
    checked: &'p mut TypecheckOutput,
    alloc: IdAlloc,
    types: BTreeMap<String, ir::TypeId>,
    plain_types: BTreeMap<ir::NodeId, &'static str>,
}

impl<'p> Copies<'p> {
    fn new(program: &'p mut ir::Program, checked: &'p mut TypecheckOutput) -> Self {
        let types = program.types.iter().map(|ty| (ty.repr.clone(), ty.id));
        Self {
            alloc: IdAlloc::from_program(program),
            types: types.collect(),
            plain_types: checked.plain_expr_types.iter().copied().collect(),
            program,
            checked,
        }
    }

    fn method(&self, of: &Method) -> Option<ir::Function> {
        match self.program.items.get(of.item)? {
            ir::Item::Impl(def) => def.methods.get(of.index).cloned(),
            _ => None,
        }
    }

    fn inherit(&mut self, method: &mut ir::Function, of_trait: &Method) -> ir::InheritedContract {
        let types = &of_trait.types;
        let contract = of_trait.contract.as_ref();
        let mut inherited = ir::InheritedContract {
            declared: of_trait.declared,
            is_from_other_file: of_trait.is_from_other_file,
            of: contract.map(|it| it.symbol),
            has_requires: false,
            ensures_count: 0,
            weaker: None,
            for_callers: None,
        };
        let requires = contract.and_then(|it| it.requires.as_ref());
        let ensures = contract.and_then(|it| it.ensures.as_ref());
        let (requires_count, ensures_count) = contract.map_or((0, 0), |it| {
            let ensures = it.ensures_clauses().len();
            (it.requires_clause_count, ensures as u32)
        });
        if let Some(contract) = contract {
            let clauses = requires.into_iter().map(|it| (it, false));
            let clauses = clauses.chain(ensures.into_iter().map(|it| (it, true)));
            for (clause, is_ensures) in clauses {
                let params = params_of(contract, method, is_ensures);
                rename_hidden_params(method, &names::rename_params(&mut clause.clone(), &params));
            }
        }
        let requires = requires.zip(contract).map(|(clause, contract)| {
            let params = params_of(contract, method, false);
            self.copy(clause, &params, types)
        });
        let ensures = ensures.zip(contract).map(|(clause, contract)| {
            let params = params_of(contract, method, true);
            self.copy(clause, &params, types)
        });

        if method.default_method == ir::DefaultMethod::Inherited {
            inherited.for_callers = Some(Box::new(ir::Function {
                requires,
                ensures,
                requires_clause_count: requires_count,
                ensures_clause_count: ensures_count,
                ..method.clone()
            }));
            return inherited;
        }
        if method.requires.is_some() {
            inherited.weaker = Some(Box::new(self.weaker(method, requires, requires_count)));
        } else if requires.is_some() {
            inherited.has_requires = true;
            method.requires = requires;
            method.requires_clause_count = requires_count;
        }
        if let Some(ensures) = ensures {
            inherited.ensures_count = ensures_count as usize;
            let own = method.ensures_clauses().into_iter().cloned();
            let own = own.collect::<Vec<_>>();
            method.ensures_clause_count = ensures_count + own.len() as u32;
            method.ensures = Some(own.into_iter().fold(ensures, |all, clause| {
                let span = clause.span;
                ir::Expr {
                    node: ir::NodeId(self.alloc.next_node()),
                    kind: ir::ExprKind::Binary {
                        op: BinOp::And,
                        lhs: Box::new(all),
                        rhs: Box::new(clause),
                    },
                    span,
                }
            }));
        }
        inherited
    }

    /// See `ir::InheritedContract::weaker`. `requires` are the clauses of the trait.
    fn weaker(
        &mut self,
        method: &ir::Function,
        requires: Option<ir::Expr>,
        requires_count: u32,
    ) -> ir::Function {
        let mut params = method.params.clone();
        params.iter_mut().for_each(|it| it.mutable_receiver = false);
        ir::Function {
            attrs: Vec::new(),
            is_async: false,
            is_total: false,
            params,
            ret_type: self.type_id("()"),
            requires,
            requires_clause_count: requires_count,
            ensures: method.requires.clone(),
            ensures_clause_count: method.requires_clause_count,
            body: ir::Block {
                node: ir::NodeId(self.alloc.next_node()),
                stmts: Vec::new(),
                tail: None,
                span: method.body.span,
            },
            ..method.clone()
        }
    }

    /// A copy of `clause` for a method with other parameters and types.
    fn copy(
        &mut self,
        clause: &ir::Expr,
        params: &[(String, String)],
        types: &BTreeMap<String, String>,
    ) -> ir::Expr {
        let mut copy = clone_expr(clause, &mut self.alloc);
        names::rename_params(&mut copy, params);
        ir::visit_expr_mut(&mut copy, &mut |expr| self.replace_types(expr, types));
        for (original, node) in std::mem::take(&mut self.alloc.copied_nodes) {
            self.copy_facts(original, node, types);
        }
        copy
    }

    /// Replaces the types that `expr` itself has.
    fn replace_types(&mut self, expr: &mut ir::Expr, types: &BTreeMap<String, String>) {
        let mut last_symbol = None;
        for block in ir::blocks_of_mut(expr) {
            for stmt in &mut block.stmts {
                let ir::Stmt::Let { symbol, ty, .. } = stmt else {
                    continue;
                };
                let copy = ir::SymbolId(self.alloc.next_symbol());
                if let Some(known) = self.checked.let_binding_types.get(symbol) {
                    let known = self.type_with(known, types);
                    self.checked.let_binding_types.insert(copy, known);
                }
                if let Some(def) = self.program.symbols.iter().find(|it| it.id == *symbol) {
                    let def = ir::Symbol {
                        id: copy,
                        ..def.clone()
                    };
                    self.program.symbols.push(def);
                }
                *symbol = copy;
                last_symbol = Some(copy);
                ty.iter_mut().for_each(|ty| self.replace_type(ty, types));
            }
        }
        if let Some(symbol) = last_symbol {
            old::rename_copy(expr, symbol);
        }
        match &mut expr.kind {
            ir::ExprKind::Call { type_args, .. } => {
                type_args
                    .iter_mut()
                    .for_each(|ty| self.replace_type(ty, types));
            }
            ir::ExprKind::Closure {
                params, ret_type, ..
            } => {
                let params = params.iter_mut().filter_map(|param| param.ty.as_mut());
                params.for_each(|ty| self.replace_type(ty, types));
                self.replace_type(ret_type, types);
            }
            ir::ExprKind::Var(name) => rename_types_of_path(name, types),
            _ => {}
        }
    }

    fn replace_type(&mut self, ty: &mut ir::TypeId, types: &BTreeMap<String, String>) {
        let found = self.program.types.iter().find(|it| it.id == *ty);
        if let Some(name) = found.map(|it| self.type_with(&it.repr, types)) {
            *ty = self.type_id(&name);
        }
    }

    fn type_with(&self, ty: &str, types: &BTreeMap<String, String>) -> String {
        self.checked.projections.known(with_names(ty, types))
    }

    fn type_id(&mut self, name: &str) -> ir::TypeId {
        if let Some(id) = self.types.get(name) {
            return *id;
        }
        let id = ir::TypeId(self.alloc.next_type());
        self.types.insert(name.to_string(), id);
        self.program.types.push(ir::TypeDef {
            id,
            repr: name.to_string(),
        });
        id
    }

    /// Notes for `node`, a copy of the expression `original`, what is known about that.
    fn copy_facts(
        &mut self,
        original: ir::NodeId,
        node: ir::NodeId,
        types: &BTreeMap<String, String>,
    ) {
        if let Some(ty) = self.checked.expr_types.get(&original) {
            let ty = self.type_with(ty, types);
            let integer = IntKind::from_type_name(&ty).map(|kind| (node, kind));
            self.program.integer_types.extend(integer);
            self.checked.expr_types.insert(node, ty);
        }
        if let Some(ty) = self.plain_types.get(&original) {
            let integer = IntKind::from_type_name(ty).map(|kind| (node, kind));
            self.program.integer_types.extend(integer);
            self.checked.plain_expr_types.push((node, *ty));
        }
        if let Some(hint) = self.checked.expr_type_hints.get(&original) {
            let hint = self.type_with(hint, types);
            self.program.expr_type_hints.insert(node, hint.clone());
            self.checked.expr_type_hints.insert(node, hint);
        }
        if let Some(symbol) = self.checked.value_symbols.get(&original).copied() {
            self.program.value_symbols.insert(node, symbol);
            self.checked.value_symbols.insert(node, symbol);
        }
        if let Some(symbol) = self.program.dyn_calls.get(&original).copied() {
            self.program.dyn_calls.insert(node, symbol);
        }
        if let Some(allowed) = self.program.allowed_at.get(&original).cloned() {
            self.program.allowed_at.insert(node, allowed);
        }
        if let Some(call) = self.checked.mutable_receiver_calls.get(&original).cloned() {
            self.checked.mutable_receiver_calls.insert(node, call);
        }
        if self.checked.vec_elements.contains(&original) {
            self.checked.vec_elements.insert(node);
        }
        let mut value = self.program.constant_values.get(&original).cloned();
        if let Some(mut type_args) = self.checked.call_type_args.get(&original).cloned() {
            let args = type_args.own.iter_mut().chain(&mut type_args.types);
            for ty in args.chain(&mut type_args.of_method) {
                *ty = self.checked.projections.known(with_names(ty, types));
            }
            value = value.or_else(|| self.constant_of_type(&type_args));
            self.program.call_type_args.insert(node, type_args.clone());
            self.checked.call_type_args.insert(node, type_args);
        }
        if let Some(value) = value {
            self.program.constant_values.insert(node, value);
        }
    }

    /// The value of the constant that `T::SIZE` names now that the type is known.
    fn constant_of_type(&self, of: &ir::CallTypeArgs) -> Option<crate::const_eval::ConstValue> {
        let impls = self.program.trait_method_impls.get(&of.callee)?;
        let args = of.own.iter().chain(&of.types).cloned().collect::<Vec<_>>();
        let (symbol, types) = impls.find_with_types(&args)?;
        let value = self.checked.item_constants.get(&symbol);
        value.filter(|_| types.is_empty()).cloned()
    }
}

/// The parameters of the trait method `contract` with the names that they have in
/// `method`. In an `ensures` clause, `result` is the returned value.
fn params_of(
    contract: &ir::Function,
    method: &ir::Function,
    is_ensures: bool,
) -> Vec<(String, String)> {
    let params = contract.params.iter().zip(&method.params);
    let params = params.map(|(old, new)| (old.name.clone(), new.name.clone()));
    params
        .filter(|(old, _)| !is_ensures || old != RESULT)
        .collect()
}

/// Gives the parameters of `method` that hide one of the names in `used` another name. A
/// clause of the trait means a constant or the returned value with such a name.
fn rename_hidden_params(method: &mut ir::Function, used: &BTreeSet<String>) {
    for index in 0..method.params.len() {
        let old = method.params[index].name.clone();
        if !used.contains(&old) {
            continue;
        }
        // Messages and documentation show the old name.
        let new = crate::type_names::generated_name(&old, 0);
        let names = [(old.clone(), new.clone())];
        names::rename_in_block(&mut method.body, &names);
        let ensures = method.ensures.iter_mut().filter(|_| old != RESULT);
        for clause in method.requires.iter_mut().chain(ensures) {
            names::rename_params(clause, &names);
        }
        method.params[index].name = new;
    }
}
