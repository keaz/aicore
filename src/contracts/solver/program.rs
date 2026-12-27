//! What the type checker found out about a program, for the walk and for runs.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Deref;
use std::rc::Rc;
use std::sync::Arc;

use super::floats::Float;
use crate::ast::{decode_internal_const, FloatLiteralWidth};
use crate::condition_ranges::{Allowed, Range};
use crate::const_eval::{literal_suffix_kind, ConstValue, IntKind};
use crate::contracts::calls::functions;
use crate::contracts::measures::Checks;
use crate::contracts::operations::proved_values;
use crate::core_traits::{built_in, CoreTrait};
use crate::ir;
use crate::ownership::{base_of, last_segment, type_args};
use crate::projection::is_projection;
use crate::typecheck::TypecheckOutput;

/// In how many types a search looks for one that the solver does not know.
const MAX_TYPES: usize = 64;

/// The types that the solver knows something about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Type {
    Int(IntKind),
    Bool,
    Unit,
    /// `!`: the program does not go on.
    Never,
    /// A struct, a tuple or an enum. [`TypedProgram::data`] knows its parts.
    Data(DataName),
    /// A type that the solver does not look into, with its name. The name is empty
    /// when the type checker does not know the type.
    Other(DataName),
}

impl Type {
    pub(crate) fn unknown() -> Self {
        Type::Other("".into())
    }
}

/// The full name of a type: `Option[Int]`.
pub(crate) type DataName = Arc<str>;

/// The types that the type parameters of a function stand for.
pub(crate) type TypeArgs = BTreeMap<String, String>;

/// The parts of a type.
pub(crate) enum Data<'p> {
    Struct {
        /// `None` for a tuple.
        def: Option<&'p ir::StructDef>,
        fields: Vec<(String, Type)>,
    },
    /// The variants, with the type of the value inside. A variant with more values
    /// has a tuple.
    Enum(Vec<(&'p str, Option<Type>)>),
}

pub(crate) struct TypedProgram<'p> {
    checked: &'p TypecheckOutput,
    plain_types: BTreeMap<ir::NodeId, &'static str>,
    types: BTreeMap<ir::TypeId, &'p str>,
    /// The other names of types, without those that also name a type parameter.
    aliases: BTreeMap<&'p str, (&'p [String], &'p str)>,
    /// The structs and enums whose names stand for one type.
    data: BTreeMap<&'p str, DataDef<'p>>,
    /// The types with a `drop` method, which runs at places that nobody sees.
    dropped: BTreeSet<&'p str>,
    /// The functions, and for a trait method with a contract the function that has it.
    functions: BTreeMap<ir::SymbolId, &'p ir::Function>,
    program: &'p ir::Program,
    /// The newtypes and refinement types, and the values that their conditions allow.
    one_value: BTreeMap<ir::SymbolId, Allowed>,
    /// The values of the constants whose names stand for one constant.
    constants: BTreeMap<&'p str, Constant<'p>>,
    /// The value of each path of a constant of a type (`Header::SIZE`).
    constant_values: &'p BTreeMap<ir::NodeId, ConstValue>,
    /// Which loop clauses and measures stay checks at run time.
    pub(super) checks: Checks,
    /// The expressions that make a value whose condition or invariant the program does
    /// not check, because it is always true.
    pub(super) proved_values: BTreeSet<ir::NodeId>,
}

/// The type arguments of a function that runs, with a number that no others have.
#[derive(Clone)]
pub(crate) struct NumberedArgs(Rc<(usize, TypeArgs)>);

impl Deref for NumberedArgs {
    type Target = TypeArgs;

    fn deref(&self) -> &TypeArgs {
        &self.0 .1
    }
}

/// The types that runs of a program asked for already. A run needs the type of an
/// expression each time that it comes there.
#[derive(Default)]
pub(crate) struct KnownTypes<'p> {
    args: RefCell<BTreeMap<TypeArgs, NumberedArgs>>,
    calls: RefCell<HashMap<(usize, ir::NodeId), Option<NumberedArgs>>>,
    types: RefCell<HashMap<(usize, ir::TypeId), Type>>,
    nodes: RefCell<HashMap<(usize, ir::NodeId), Type>>,
    data: RefCell<HashMap<DataName, Rc<Data<'p>>>>,
}

impl<'p> KnownTypes<'p> {
    pub(super) fn numbered(&self, args: &TypeArgs) -> NumberedArgs {
        let mut all = self.args.borrow_mut();
        if let Some(known) = all.get(args) {
            return known.clone();
        }
        let new = NumberedArgs(Rc::new((all.len(), args.clone())));
        all.insert(args.clone(), new.clone());
        new
    }

    /// [`TypedProgram::type_args`]. A call has always the same `callee`.
    pub(super) fn of_call(
        &self,
        program: &TypedProgram,
        node: ir::NodeId,
        callee: &ir::Function,
        args: &NumberedArgs,
    ) -> Option<NumberedArgs> {
        let mut calls = self.calls.borrow_mut();
        let known = calls.entry((args.0 .0, node));
        let new = || Some(self.numbered(&program.type_args(node, callee, args)?));
        known.or_insert_with(new).clone()
    }

    /// [`TypedProgram::data`].
    pub(super) fn data(&self, program: &TypedProgram<'p>, name: &DataName) -> Rc<Data<'p>> {
        if let Some(known) = self.data.borrow().get(name) {
            return known.clone();
        }
        let new = Rc::new(program.data(name));
        self.data.borrow_mut().insert(name.clone(), new.clone());
        new
    }

    /// [`TypedProgram::type_with_id`].
    pub(super) fn with_id(
        &self,
        program: &TypedProgram,
        id: ir::TypeId,
        args: &NumberedArgs,
    ) -> Type {
        let mut types = self.types.borrow_mut();
        let known = types.entry((args.0 .0, id));
        let new = || program.type_with_id(id, args);
        known.or_insert_with(new).clone()
    }

    /// [`TypedProgram::type_of`].
    pub(super) fn of_expr(
        &self,
        program: &TypedProgram,
        expr: &ir::Expr,
        args: &NumberedArgs,
    ) -> Type {
        let mut nodes = self.nodes.borrow_mut();
        let known = nodes.entry((args.0 .0, expr.node));
        let new = || program.type_of(expr, args);
        known.or_insert_with(new).clone()
    }
}

#[derive(Clone, Copy)]
enum DataDef<'p> {
    Struct(&'p ir::StructDef),
    Enum(&'p ir::EnumDef),
    BuiltIn(BuiltInVariants),
}

/// The variants of an enum, each with the number of the type argument that is
/// the type of its value.
type BuiltInVariants = &'static [(&'static str, Option<usize>)];

/// The enums that a program can use without an import of their modules.
const BUILT_IN_ENUMS: [(&str, BuiltInVariants); 2] = [
    ("Option", &[("None", None), ("Some", Some(0))]),
    ("Result", &[("Ok", Some(0)), ("Err", Some(1))]),
];

/// A constant: a function without parameters.
#[derive(Clone, Copy)]
pub(crate) struct Constant<'p> {
    pub(crate) value: &'p ir::Expr,
    pub(crate) ty: ir::TypeId,
}

impl<'p> TypedProgram<'p> {
    pub(crate) fn new(program: &'p ir::Program, checked: &'p TypecheckOutput) -> Self {
        let types = program.types.iter().map(|def| (def.id, def.repr.as_str()));
        let types = types.collect::<BTreeMap<_, _>>();
        let constants = functions(program).filter_map(|func| {
            let name = decode_internal_const(&func.name)?;
            let value = func.body.tail.as_deref()?;
            let ty = func.ret_type;
            Some((name, Constant { value, ty }))
        });
        let parameters = type_parameters(program);
        let aliases = checked.type_aliases.iter();
        let aliases = aliases
            .filter(|(name, _)| !parameters.contains(name.as_str()))
            .map(|(name, (params, target))| (name.as_str(), (params.as_slice(), target.as_str())));
        let data = program.items.iter().filter_map(|item| match item {
            ir::Item::Struct(def) => Some((def.name.as_str(), DataDef::Struct(def))),
            ir::Item::Enum(def) => Some((def.name.as_str(), DataDef::Enum(def))),
            _ => None,
        });
        let mut data = only_unique(data);
        data.retain(|name, _| !parameters.contains(name) && is_plain_data(name));
        for (name, variants) in BUILT_IN_ENUMS {
            let is_name = |item: &ir::Item| match item {
                ir::Item::Struct(def) => def.name == name,
                ir::Item::Enum(def) => def.name == name,
                _ => false,
            };
            if !parameters.contains(name) && !program.items.iter().any(is_name) {
                data.insert(name, DataDef::BuiltIn(variants));
            }
        }
        let dropped = program.items.iter().filter_map(|item| match item {
            ir::Item::Impl(def) if !def.is_inherent && last_segment(&def.trait_name) == "Drop" => {
                let target = def.target.or_else(|| def.trait_args.first().copied())?;
                Some(last_segment(base_of(types.get(&target)?)))
            }
            _ => None,
        });
        let mut by_symbol: BTreeMap<_, _> = functions(program).map(|it| (it.symbol, it)).collect();
        for (declared, contract) in &program.trait_contracts {
            let contract = by_symbol.get(contract).copied();
            by_symbol.extend(contract.map(|contract| (*declared, contract)));
        }
        for (method, inherited) in &program.inherited_contracts {
            let known = inherited.for_callers.as_deref();
            by_symbol.extend(known.map(|known| (*method, known)));
        }
        Self {
            checked,
            plain_types: checked.plain_expr_types.iter().copied().collect(),
            aliases: aliases.collect(),
            data,
            dropped: dropped.collect(),
            types,
            functions: by_symbol,
            program,
            one_value: Allowed::of_types(program),
            constants: only_unique(constants),
            constant_values: &program.constant_values,
            checks: Checks::of_program(program),
            proved_values: proved_values(program),
        }
    }

    /// The function that a call of `symbol` runs. For a method of a trait, where the type
    /// of a value decides, it is the function with the contract of the method, or `None`
    /// when it has no contract.
    pub(crate) fn function(&self, symbol: ir::SymbolId) -> Option<&'p ir::Function> {
        self.functions.get(&symbol).copied()
    }

    /// Whether `symbol` is a method of a trait with a contract.
    pub(super) fn is_trait_method(&self, symbol: ir::SymbolId) -> bool {
        self.program.trait_contracts.contains_key(&symbol)
    }

    /// The function or the trait method that the call `node` names.
    pub(super) fn callee(
        &self,
        node: ir::NodeId,
        symbol: Option<ir::SymbolId>,
    ) -> Option<ir::SymbolId> {
        symbol.or_else(|| self.program.dyn_calls.get(&node).copied())
    }

    /// Whether the `requires` clauses of `func` are those of its trait, and how many of
    /// its `ensures` clauses are.
    pub(super) fn clauses_of_trait(&self, func: &ir::Function) -> (bool, usize) {
        let inherited = self.program.inherited_contracts.get(&func.symbol);
        let inherited = inherited.filter(|_| func.default_method.is_none());
        inherited.map_or((false, 0), |it| (it.has_requires, it.ensures_count))
    }

    pub(crate) fn constant(&self, name: &str) -> Option<Constant<'p>> {
        self.constants.get(name).copied()
    }

    /// The value of the constant of a type that the expression `node` names.
    pub(crate) fn constant_of_type(&self, node: ir::NodeId) -> Option<&'p ConstValue> {
        self.constant_values.get(&node)
    }

    /// Whether the call `node` is one of a `&mut self` method.
    pub(crate) fn changes_receiver(&self, node: ir::NodeId) -> bool {
        self.checked.mutable_receiver_calls.contains_key(&node)
    }

    /// The type parameters of `callee` in the call `node`, which stands in a
    /// function with `args`. `None` when the type checker does not know them all.
    pub(crate) fn type_args(
        &self,
        node: ir::NodeId,
        callee: &ir::Function,
        args: &TypeArgs,
    ) -> Option<TypeArgs> {
        if callee.generics.is_empty() {
            return Some(TypeArgs::new());
        }
        let known = self.checked.call_type_args.get(&node)?;
        let is_same = known.callee == callee.symbol && known.types.len() == callee.generics.len();
        let types = known.types.iter().map(|ty| self.full_name(ty, args));
        let types = types.collect::<Vec<_>>();
        let is_known = is_same && types.iter().all(|ty| !ty.contains("<?>"));
        let names = callee.generics.iter().map(|param| param.name.clone());
        is_known.then(|| names.zip(types).collect())
    }

    pub(crate) fn type_of(&self, expr: &ir::Expr, args: &TypeArgs) -> Type {
        if let ir::ExprKind::Int(_, suffix) = &expr.kind {
            let hint = self.checked.expr_type_hints.get(&expr.node);
            return match (suffix, hint) {
                (Some(suffix), _) => Type::Int(literal_suffix_kind(suffix.kind)),
                (None, Some(hint)) => self.type_named(hint, args),
                (None, None) => Type::Int(IntKind::INT),
            };
        }
        let known = self.checked.expr_types.get(&expr.node);
        let known = known.filter(|ty| *ty != "<?>");
        let plain = || self.plain_types.get(&expr.node).copied();
        let name = known.map(String::as_str).or_else(plain);
        name.map_or(Type::unknown(), |name| self.type_named(name, args))
    }

    /// The width of the float `literal`.
    pub(super) fn float_width(&self, literal: &ir::Expr) -> Option<FloatLiteralWidth> {
        if let Some(suffix) = literal.float_literal_metadata() {
            return Some(suffix.kind.width);
        }
        match self.checked.expr_type_hints.get(&literal.node) {
            Some(hint) => Float::width_of(&self.full_name(hint, &TypeArgs::new())),
            None => Some(FloatLiteralWidth::W64),
        }
    }

    pub(crate) fn type_with_id(&self, id: ir::TypeId, args: &TypeArgs) -> Type {
        let name = self.types.get(&id);
        name.map_or(Type::unknown(), |name| self.type_named(name, args))
    }

    /// The name of the type `id`, as [`Self::full_name`] writes it.
    pub(crate) fn name_with_id(&self, id: ir::TypeId, args: &TypeArgs) -> String {
        let name = self.types.get(&id);
        name.map_or_else(String::new, |name| self.full_name(name, args))
    }

    /// The type of the name that a `let` binds.
    pub(crate) fn type_of_binding(&self, symbol: ir::SymbolId, args: &TypeArgs) -> Type {
        let name = self.checked.let_binding_types.get(&symbol);
        name.map_or(Type::unknown(), |name| self.type_named(name, args))
    }

    pub(crate) fn type_named(&self, name: &str, args: &TypeArgs) -> Type {
        self.type_with_name(&self.full_name(name, args))
    }

    /// The type with a name from [`Self::full_name`].
    fn type_with_name(&self, name: &str) -> Type {
        match name {
            "Bool" => return Type::Bool,
            "()" => return Type::Unit,
            "!" => return Type::Never,
            _ => {}
        }
        if let Some(kind) = IntKind::from_type_name(name) {
            return Type::Int(kind);
        }
        let base = base_of(name);
        let is_data = base == "Tuple" || self.data.contains_key(base);
        match is_data && !self.dropped.contains(base) {
            true => Type::Data(name.into()),
            false => Type::Other(name.into()),
        }
    }

    /// The name of a type without modules, aliases and type parameters. A `Ref`
    /// has the name of the type behind it: nothing can change the value as long as
    /// the reference is there.
    fn full_name(&self, name: &str, args: &TypeArgs) -> String {
        let name = name.trim();
        let base = base_of(name);
        // A function type or `dyn Trait`.
        if base != "()" && base.contains(['(', ' ']) {
            return name.to_string();
        }
        if let Some(ty) = args.get(base) {
            return ty.clone();
        }
        let base = last_segment(base);
        let parts = type_args(name).into_iter();
        let mut parts = parts.map(|part| self.full_name(&part, args));
        if base == "Ref" {
            return parts.next().unwrap_or_default();
        }
        // The type checker refuses circles.
        if let Some((params, target)) = self.aliases.get(base) {
            return self.full_name(target, &params.iter().cloned().zip(parts).collect());
        }
        let name = match parts.collect::<Vec<_>>().join(", ") {
            parts if parts.is_empty() => base.to_string(),
            parts => format!("{base}[{parts}]"),
        };
        if !is_projection(&name) {
            return name;
        }
        // An associated type. The `impl` writes its type with aliases too.
        match self.checked.projections.known(name.clone()) {
            known if known == name => name,
            known => self.full_name(&known, &TypeArgs::new()),
        }
    }

    /// The parts of the type `name`.
    pub(crate) fn data(&self, name: &str) -> Data<'p> {
        let args = type_args(name);
        let named = |generics: &[ir::GenericParam]| -> TypeArgs {
            let names = generics.iter().map(|param| param.name.clone());
            names.zip(args.iter().cloned()).collect()
        };
        match self.data.get(base_of(name)) {
            None => {
                let fields = args.iter().enumerate();
                let fields = fields.map(|(index, ty)| (index.to_string(), self.type_with_name(ty)));
                Data::Struct {
                    def: None,
                    fields: fields.collect(),
                }
            }
            Some(DataDef::Struct(def)) => {
                let args = named(&def.generics);
                let fields = def.fields.iter();
                let fields =
                    fields.map(|field| (field.name.clone(), self.type_with_id(field.ty, &args)));
                Data::Struct {
                    def: Some(def),
                    fields: fields.collect(),
                }
            }
            Some(DataDef::Enum(def)) => {
                let args = named(&def.generics);
                let variants = def.variants.iter().map(|variant| {
                    let payload = variant.payload.map(|ty| self.type_with_id(ty, &args));
                    (variant.name.as_str(), payload)
                });
                Data::Enum(variants.collect())
            }
            Some(DataDef::BuiltIn(variants)) => {
                let argument = |index: usize| match args.get(index) {
                    Some(ty) => self.type_with_name(ty),
                    None => Type::unknown(),
                };
                let variants = variants.iter();
                Data::Enum(
                    variants
                        .map(|(name, ty)| (*name, ty.map(argument)))
                        .collect(),
                )
            }
        }
    }

    /// The struct `ty` with its invariant.
    pub(crate) fn invariant(&self, ty: &str) -> Option<(&'p ir::StructDef, &'p ir::Expr)> {
        let Some(DataDef::Struct(def)) = self.data.get(base_of(ty)) else {
            return None;
        };
        Some((def, def.invariant.as_ref()?))
    }

    /// The integers that the condition of the type `def` allows.
    pub(super) fn allowed_integers(&self, def: &ir::StructDef) -> &[Range] {
        let allowed = self.one_value.get(&def.symbol);
        let allowed = allowed.filter(|allowed| allowed.is_integer());
        allowed.map_or(&[], |allowed| allowed.ranges.as_slice())
    }

    /// The newtypes and refinement types with their conditions.
    pub(crate) fn conditions(
        &self,
    ) -> impl Iterator<Item = (&'p ir::StructDef, &'p ir::Expr)> + '_ {
        self.data.values().filter_map(|def| match def {
            DataDef::Struct(def) if def.shape.is_one_value() => {
                Some((*def, def.invariant.as_ref()?))
            }
            _ => None,
        })
    }

    /// The type arguments of the struct `def` in its type `ty`.
    pub(crate) fn args_of(&self, def: &ir::StructDef, ty: &str) -> TypeArgs {
        let names = def.generics.iter().map(|param| param.name.clone());
        names.zip(type_args(ty)).collect()
    }

    /// The number of the variant `name` of the enum `ty`.
    pub(crate) fn variant(&self, ty: &str, name: &str) -> Option<usize> {
        let name = last_segment(name);
        match self.data.get(base_of(ty))? {
            DataDef::Struct(_) => None,
            DataDef::Enum(def) => def.variants.iter().position(|it| it.name == name),
            DataDef::BuiltIn(variants) => variants.iter().position(|(it, _)| *it == name),
        }
    }

    /// Whether `==` runs a method of the program for values of the type `ty`.
    pub(crate) fn has_own_equality(&self, ty: &str) -> bool {
        let found = self.checked.core_impls.find(CoreTrait::Eq, ty);
        found.is_some()
    }

    /// The first type in `ty` that the solver does not look into and that is `wanted`: `ty`
    /// itself, or the type of a part. A type with its own `==` decides alone what it compares.
    pub(super) fn opaque_type(&self, ty: &Type, wanted: &dyn Fn(&str) -> bool) -> Option<DataName> {
        let mut open = vec![ty.clone()];
        let mut seen = BTreeSet::new();
        while let Some(ty) = open.pop() {
            let name = match ty {
                Type::Other(name) if !name.is_empty() && wanted(&name) => return Some(name),
                Type::Data(name) if !self.has_own_equality(&name) => name,
                _ => continue,
            };
            // The parts of a generic type can be larger and larger types.
            if seen.len() == MAX_TYPES || !seen.insert(name.clone()) {
                continue;
            }
            let parts: Vec<_> = match self.data(&name) {
                Data::Struct { fields, .. } => fields.into_iter().map(|(_, ty)| ty).collect(),
                Data::Enum(variants) => variants.into_iter().filter_map(|(_, ty)| ty).collect(),
            };
            open.extend(parts.into_iter().rev());
        }
        None
    }

    /// Whether a value of the parameter type `id` can run a `drop` method.
    pub(crate) fn can_drop(&self, id: ir::TypeId) -> bool {
        let known = |id: ir::TypeId| {
            let name = self.types.get(&id)?;
            Some(self.full_name(name, &TypeArgs::new()))
        };
        let mut open = Vec::from_iter(known(id));
        let mut seen = BTreeSet::new();
        while let Some(ty) = open.pop().filter(|_| !self.dropped.is_empty()) {
            for name in ty.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
                // The type arguments of a struct can decide an associated type in it.
                if self.dropped.contains(name) || name == "dyn" || is_projection(name) {
                    return true;
                }
                if !seen.insert(name.to_string()) {
                    continue;
                }
                let parts: Vec<_> = match self.data.get(name) {
                    Some(DataDef::Struct(def)) => def.fields.iter().map(|it| it.ty).collect(),
                    Some(DataDef::Enum(def)) => {
                        def.variants.iter().filter_map(|it| it.payload).collect()
                    }
                    Some(DataDef::BuiltIn(_)) | None => Vec::new(),
                };
                open.extend(parts.into_iter().filter_map(known));
            }
        }
        false
    }
}

/// The entries whose name is there only once.
fn only_unique<'p, T>(entries: impl Iterator<Item = (&'p str, T)>) -> BTreeMap<&'p str, T> {
    let mut unique = BTreeMap::new();
    let mut ambiguous = BTreeSet::new();
    for (name, entry) in entries {
        if unique.insert(name, entry).is_some() {
            ambiguous.insert(name);
        }
    }
    unique.retain(|name, _| !ambiguous.contains(name));
    unique
}

/// Whether the declaration of the type `name` says all about its values. The
/// compiler knows more about a `Vec` or a file.
fn is_plain_data(name: &str) -> bool {
    matches!(name, "Option" | "Result") || built_in(CoreTrait::Eq, name).is_none()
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
