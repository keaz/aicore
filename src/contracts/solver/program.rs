//! What the type checker found out about a program, for the walk and for runs.

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::decode_internal_const;
use crate::const_eval::{literal_suffix_kind, IntKind};
use crate::contracts::calls::functions;
use crate::ir;
use crate::typecheck::TypecheckOutput;

/// The types that the solver knows something about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Type {
    Int(IntKind),
    Bool,
    Unit,
    /// `!`: the program does not go on.
    Never,
    Other,
}

pub(super) struct TypedProgram<'p> {
    checked: &'p TypecheckOutput,
    plain_types: BTreeMap<ir::NodeId, &'static str>,
    types: BTreeMap<ir::TypeId, &'p str>,
    /// The other names of types, without those that also name a type parameter.
    aliases: BTreeMap<&'p str, &'p str>,
    functions: BTreeMap<ir::SymbolId, &'p ir::Function>,
    /// The values of the constants whose names stand for one constant.
    constants: BTreeMap<&'p str, Constant<'p>>,
}

/// A constant: a function without parameters.
#[derive(Clone, Copy)]
pub(super) struct Constant<'p> {
    pub(super) value: &'p ir::Expr,
    pub(super) ty: ir::TypeId,
}

impl<'p> TypedProgram<'p> {
    pub(super) fn new(program: &'p ir::Program, checked: &'p TypecheckOutput) -> Self {
        let mut constants = BTreeMap::new();
        let mut ambiguous = BTreeSet::new();
        for func in functions(program) {
            let Some(name) = decode_internal_const(&func.name) else {
                continue;
            };
            let value = func.body.tail.as_deref();
            let ty = func.ret_type;
            let constant = value.map(|value| Constant { value, ty });
            if constant.is_none_or(|it| constants.insert(name, it).is_some()) {
                ambiguous.insert(name);
            }
        }
        constants.retain(|name, _| !ambiguous.contains(name));
        let parameters = type_parameters(program);
        let aliases = checked.type_aliases.iter();
        let aliases = aliases
            .filter(|(name, (params, _))| params.is_empty() && !parameters.contains(name.as_str()))
            .map(|(name, (_, target))| (name.as_str(), target.as_str()));
        let types = program.types.iter();
        Self {
            checked,
            plain_types: checked.plain_expr_types.iter().copied().collect(),
            types: types.map(|def| (def.id, def.repr.as_str())).collect(),
            aliases: aliases.collect(),
            functions: functions(program).map(|it| (it.symbol, it)).collect(),
            constants,
        }
    }

    /// The function that a call of `symbol` runs. `None` for a method of a trait,
    /// where the type of a value decides.
    pub(super) fn function(&self, symbol: ir::SymbolId) -> Option<&'p ir::Function> {
        self.functions.get(&symbol).copied()
    }

    pub(super) fn constant(&self, name: &str) -> Option<Constant<'p>> {
        self.constants.get(name).copied()
    }

    /// Whether the call `node` is one of a `&mut self` method.
    pub(super) fn changes_receiver(&self, node: ir::NodeId) -> bool {
        self.checked.mutable_receiver_calls.contains_key(&node)
    }

    pub(super) fn type_of(&self, expr: &ir::Expr) -> Type {
        if let ir::ExprKind::Int(_, suffix) = &expr.kind {
            let hint = self.checked.expr_type_hints.get(&expr.node);
            return match (suffix, hint) {
                (Some(suffix), _) => Type::Int(literal_suffix_kind(suffix.kind)),
                (None, Some(hint)) => self.type_named(hint),
                (None, None) => Type::Int(IntKind::INT),
            };
        }
        let known = self.checked.expr_types.get(&expr.node);
        let known = known.filter(|ty| !ty.contains("<?>"));
        let plain = || self.plain_types.get(&expr.node).copied();
        let name = known.map(String::as_str).or_else(plain);
        name.map_or(Type::Other, |name| self.type_named(name))
    }

    pub(super) fn type_with_id(&self, id: ir::TypeId) -> Type {
        let name = self.types.get(&id);
        name.map_or(Type::Other, |name| self.type_named(name))
    }

    /// The type of the name that a `let` binds.
    pub(super) fn type_of_binding(&self, symbol: ir::SymbolId) -> Type {
        let name = self.checked.let_binding_types.get(&symbol);
        name.map_or(Type::Other, |name| self.type_named(name))
    }

    fn type_named(&self, name: &str) -> Type {
        let mut name = name;
        // The type checker refuses circles.
        while let Some(target) = self.aliases.get(name) {
            name = target;
        }
        match name {
            "Bool" => Type::Bool,
            "()" => Type::Unit,
            "!" => Type::Never,
            _ => IntKind::from_type_name(name).map_or(Type::Other, Type::Int),
        }
    }
}

/// The names of all type parameters of a program.
fn type_parameters(program: &ir::Program) -> BTreeSet<&str> {
    let of_items = program.items.iter().filter_map(|item| match item {
        ir::Item::Struct(def) => Some(&def.generics),
        ir::Item::Enum(def) => Some(&def.generics),
        _ => None,
    });
    let of_functions = functions(program).map(|func| &func.generics);
    let generics = of_items.chain(of_functions).flatten();
    generics.map(|param| param.name.as_str()).collect()
}
