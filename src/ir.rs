use crate::ast::{
    AssociatedType, Attribute, BinOp, ItemBound, RangeBound, StructShape, Supertrait, UnaryOp,
    Visibility,
};
use crate::span::Span;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const CURRENT_IR_SCHEMA_VERSION: u32 = 1;
pub use crate::ast::{
    FloatLiteralKind, FloatLiteralMetadata, FloatLiteralSuffix, FloatLiteralWidth, IntLiteralKind,
    IntLiteralMetadata, IntLiteralSignedness, IntLiteralSuffix, IntLiteralWidth, IntPatternValue,
};

pub fn canonical_primitive_type_name(name: &str) -> &str {
    crate::ast::canonical_primitive_type_name(name)
}

fn default_schema_version() -> u32 {
    CURRENT_IR_SCHEMA_VERSION
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SymbolId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TypeId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NodeId(pub u32);

impl NodeId {
    /// Ids at or above this value belong to nodes the type checker
    /// synthesizes (counting down from `u32::MAX`, e.g. for indexing and
    /// numeric conversion rewrites).
    pub const SYNTHETIC_FLOOR: u32 = 1 << 31;

    /// Whether the node belongs to code that the type checker made.
    pub fn is_synthetic(self) -> bool {
        self.0 >= Self::SYNTHETIC_FLOOR
    }

    /// The id for computing where a later pass may allocate fresh ids:
    /// synthetic ids count as 0, so fresh ids start above the parsed ones
    /// and never overflow.
    pub fn allocation_id(self) -> u32 {
        if self.is_synthetic() {
            0
        } else {
            self.0
        }
    }
}

/// The type arguments of one call of a generic function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallTypeArgs {
    pub callee: SymbolId,
    /// The type that has the trait, when `callee` is an item of a trait and no
    /// receiver says it: `T` in `T::zero()`.
    pub own: Option<String>,
    /// One type for each type parameter of the callee, in its order. Inside of
    /// a generic function they can name the type parameters of that function.
    /// For a method that a trait bound names, these are the type arguments of the
    /// trait without the first, which is the type of the receiver.
    pub types: Vec<String>,
    /// One type for each type parameter of a method that a trait bound names. Empty
    /// when the checker does not know them all.
    pub of_method: Vec<String>,
}

impl CallTypeArgs {
    pub fn of(callee: SymbolId, types: Vec<String>) -> Self {
        Self {
            callee,
            own: None,
            types,
            of_method: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Program {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub module: Option<Vec<String>>,
    pub imports: Vec<Vec<String>>,
    pub items: Vec<Item>,
    pub symbols: Vec<Symbol>,
    pub types: Vec<TypeDef>,
    #[serde(default)]
    pub generic_instantiations: Vec<GenericInstantiation>,
    pub span: Span,
    /// Types the checker inferred for expressions whose type the code
    /// generator cannot derive locally, such as a generic constructor nested
    /// in another generic call (`vec.push(vec.new_vec(), 5)`). Filled by the
    /// driver after type checking; not part of the serialized IR.
    #[serde(skip)]
    pub expr_type_hints: BTreeMap<NodeId, String>,
    /// The types with effects in a function type, as the program writes them. `types`
    /// leaves these effects out after the type check, because only the check and the
    /// tools need them. Not part of the serialized IR.
    #[serde(skip)]
    pub types_with_effects: BTreeMap<TypeId, String>,
    /// The type of each expression that is an integer. A value of a smaller type can be
    /// at a place for a larger one, so the parts of an expression do not tell its type.
    /// Filled by the driver after type checking; not part of the serialized IR.
    #[serde(skip)]
    pub integer_types: BTreeMap<NodeId, crate::const_eval::IntKind>,
    /// The type arguments that the checker chose for each call of a generic
    /// function, by the node of the call. The types of the arguments and of
    /// the result do not always name them (`none_of::[Int](3)`). Filled by the
    /// driver after type checking; not part of the serialized IR.
    #[serde(skip)]
    pub call_type_args: BTreeMap<NodeId, CallTypeArgs>,
    /// The function that the checker chose for each name of a function used as a
    /// value, by the node of the name. Filled by the driver after type checking;
    /// not part of the serialized IR.
    #[serde(skip)]
    pub value_symbols: BTreeMap<NodeId, SymbolId>,
    /// The value of each path of an associated constant (`Header::SIZE`) whose type
    /// is known. Filled by the driver after type checking; not part of the serialized
    /// IR.
    #[serde(skip)]
    pub constant_values: BTreeMap<NodeId, crate::const_eval::ConstValue>,
    /// The values that the condition of a newtype or a refinement type allows, by the
    /// type, when they are known ranges. Filled by the driver after type checking; not
    /// part of the serialized IR.
    #[serde(skip)]
    pub allowed_values: BTreeMap<SymbolId, Vec<crate::condition_ranges::Range>>,
    /// The values that an expression can give because it reads the value inside of a type
    /// of `allowed_values`. Filled by the driver after type checking; not part of the
    /// serialized IR.
    #[serde(skip)]
    pub allowed_at: BTreeMap<NodeId, std::sync::Arc<crate::condition_ranges::Allowed>>,
    /// What each function does with the resource handles it gets. Filled by
    /// the ownership analysis; not part of the serialized IR.
    #[serde(skip)]
    pub ownership: crate::ownership::Ownership,
    /// The methods of the program that implement core traits. Filled after type
    /// checking; not part of the serialized IR.
    #[serde(skip)]
    pub core_impls: crate::core_traits::CoreImpls,
    /// Filled by the driver after type checking; not part of the serialized IR.
    #[serde(skip)]
    pub trait_method_impls: TraitMethodImpls,
    /// All supertraits of each trait that `dyn` can have, the nearest first, with
    /// `Self` as the first type argument. Filled by the driver after type checking;
    /// not part of the serialized IR.
    #[serde(skip)]
    pub dyn_supertraits: BTreeMap<String, Vec<TraitRef>>,
    /// The associated types of the `impl` blocks. Filled by the driver after type
    /// checking; not part of the serialized IR.
    #[serde(skip)]
    pub projections: crate::projection::Projections,
    /// The calls that hand the measure of their function to the function that they
    /// call, by the node of the call, with the name of the measure. Filled when the
    /// contracts become checks at run time; not part of the serialized IR.
    #[serde(skip)]
    pub measured_calls: BTreeMap<NodeId, String>,
    /// The proofs that the program checks when it runs. Only for the tests of the compiler;
    /// not part of the serialized IR.
    #[serde(skip)]
    pub checked_proofs: Option<Box<crate::contracts::checked_proofs::CheckedProofs>>,
    /// The additions and subtractions without a check at run time. Filled for the code
    /// generator; not part of the serialized IR.
    #[serde(skip)]
    pub proved_steps: crate::contracts::proved_steps::ProvedSteps,
    /// The function with the contract of each trait method that has one (see
    /// `ir_builder::default_methods`). Not part of the serialized IR.
    #[serde(skip)]
    pub trait_contracts: BTreeMap<SymbolId, SymbolId>,
    /// What the methods of the `impl` blocks take from the contracts of their traits, by
    /// the method. Filled after type checking; not part of the serialized IR.
    #[serde(skip)]
    pub inherited_contracts: BTreeMap<SymbolId, InheritedContract>,
    /// The trait method that each call of a method of a `dyn` value names. Filled by the
    /// driver after type checking; not part of the serialized IR.
    #[serde(skip)]
    pub dyn_calls: BTreeMap<NodeId, SymbolId>,
}

/// What a method of an `impl` takes from the contract of the trait method.
#[derive(Debug, Clone)]
pub struct InheritedContract {
    /// The trait method.
    pub declared: SymbolId,
    /// The function with its contract, when it has one.
    pub of: Option<SymbolId>,
    /// The method has no `requires` clause of its own, so its clauses are those of the
    /// trait.
    pub has_requires: bool,
    /// How many `ensures` clauses of the trait come before those of the method.
    pub ensures_count: usize,
    /// The trait is in another file than the `impl`, so the clauses that the method has
    /// from it have places in that file.
    pub is_from_other_file: bool,
    /// When the method has its own `requires` clauses: a function that requires what the
    /// trait method does, does nothing, and ensures these clauses. Only the verifiers see
    /// it.
    pub weaker: Option<Box<Function>>,
    /// When the `impl` leaves the method out: the method as its callers see it, with the
    /// contract. The function with the default body checks that.
    pub for_callers: Option<Box<Function>>,
}

/// A trait with its type arguments, such as `Convert[Mile, Int]`. The first one is
/// the type that has the trait, also for a trait without type parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraitRef {
    pub name: String,
    pub args: Vec<String>,
}

/// The methods that implement each method of a trait. A call through a bound, or
/// one on `self` in a default body, names the method of the trait.
pub type TraitMethodImpls = BTreeMap<SymbolId, crate::typecheck::MethodImpls>;

pub fn migrate_json_to_current(input: &str) -> anyhow::Result<Program> {
    let mut value: Value = serde_json::from_str(input)?;
    migrate_value_to_current(&mut value)?;
    let program: Program = serde_json::from_value(value)?;
    if program.schema_version != CURRENT_IR_SCHEMA_VERSION {
        anyhow::bail!(
            "migrated schema_version {} does not match current {}",
            program.schema_version,
            CURRENT_IR_SCHEMA_VERSION
        );
    }
    Ok(program)
}

fn migrate_value_to_current(value: &mut Value) -> anyhow::Result<()> {
    let current = value
        .get("schema_version")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;

    match current {
        0 => {
            let Value::Object(map) = value else {
                anyhow::bail!("IR JSON root must be an object");
            };
            map.insert(
                "schema_version".to_string(),
                Value::from(CURRENT_IR_SCHEMA_VERSION),
            );
            Ok(())
        }
        v if v == CURRENT_IR_SCHEMA_VERSION => Ok(()),
        other => anyhow::bail!(
            "unsupported IR schema_version {other}; current schema_version is {CURRENT_IR_SCHEMA_VERSION}"
        ),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Symbol {
    pub id: SymbolId,
    pub name: String,
    pub kind: SymbolKind,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    Function,
    Struct,
    Enum,
    Trait,
    Impl,
    Effect,
    Variant,
    Field,
    Parameter,
    Local,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypeDef {
    pub id: TypeId,
    pub repr: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GenericInstantiationKind {
    Function,
    Struct,
    Enum,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GenericInstantiation {
    pub id: u32,
    pub kind: GenericInstantiationKind,
    pub name: String,
    pub symbol: Option<SymbolId>,
    pub type_args: Vec<String>,
    pub mangled: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Item {
    Function(Function),
    Struct(StructDef),
    Enum(EnumDef),
    Trait(TraitDef),
    Impl(ImplDef),
    Effect(EffectDef),
}

impl Item {
    /// The function, or the methods of a trait or an `impl`.
    pub fn functions(&self) -> &[Function] {
        match self {
            Item::Function(func) => std::slice::from_ref(func),
            Item::Trait(def) => &def.methods,
            Item::Impl(def) => &def.methods,
            Item::Struct(_) | Item::Enum(_) | Item::Effect(_) => &[],
        }
    }

    /// The function, or the methods of an `impl`. In a loaded program no method of a trait
    /// has code: a default body is in a function of its own (see [`DefaultMethod`]).
    pub(crate) fn functions_with_code(&self) -> &[Function] {
        match self {
            Item::Trait(_) => &[],
            _ => self.functions(),
        }
    }

    /// Like [`Item::functions`], to change them.
    pub fn functions_mut(&mut self) -> &mut [Function] {
        match self {
            Item::Function(func) => std::slice::from_mut(func),
            Item::Trait(def) => &mut def.methods,
            Item::Impl(def) => &mut def.methods,
            Item::Struct(_) | Item::Enum(_) | Item::Effect(_) => &mut [],
        }
    }
}

/// `effect db;`. In the IR of a loaded program, each effect has a name that no
/// other one has. See `type_names`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EffectDef {
    pub symbol: SymbolId,
    pub name: String,
    #[serde(default)]
    pub visibility: Visibility,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenericParam {
    pub name: String,
    #[serde(default)]
    pub bounds: Vec<String>,
    /// What the bounds say about associated types.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<ItemBound<TypeId>>,
}

/// What a function has to do with a default body of a trait method. See
/// `ir_builder::default_methods`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultMethod {
    #[default]
    None,
    /// The method of a trait, with its default body, in the IR of one file.
    WithBody,
    /// The method of a trait in the IR of a loaded program. The default body is in
    /// a function of its own.
    Declared,
    /// The function with the default body. It is generic over the type parameters
    /// of the trait, and the last bound of the first one is the trait.
    Body,
    /// The function with the contract of a trait method that has no default body. It is
    /// generic like that with a default body, and nothing calls it: its body is empty.
    Contract,
    /// The method of an `impl` that leaves it out. It calls the function with the
    /// default body.
    Inherited,
}

impl DefaultMethod {
    pub fn is_none(&self) -> bool {
        *self == Self::None
    }

    /// Whether the function has the default body or the contract of a trait method.
    pub fn is_function_of_trait(self) -> bool {
        matches!(self, Self::Body | Self::Contract)
    }

    /// Whether the function is a method of a trait that an `impl` can leave out.
    pub fn is_of_trait(self) -> bool {
        matches!(self, Self::WithBody | Self::Declared)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Function {
    pub symbol: SymbolId,
    pub name: String,
    #[serde(default)]
    pub visibility: Visibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    #[serde(default)]
    pub is_async: bool,
    #[serde(default)]
    pub is_unsafe: bool,
    #[serde(default)]
    pub is_extern: bool,
    #[serde(default)]
    pub extern_abi: Option<String>,
    #[serde(default)]
    pub is_intrinsic: bool,
    #[serde(default)]
    pub intrinsic_abi: Option<String>,
    /// `total fn`: the function must provably return a value for every
    /// input, without panicking or running forever (VERIFY-T2).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_total: bool,
    #[serde(default, skip_serializing_if = "DefaultMethod::is_none")]
    pub default_method: DefaultMethod,
    /// `const NAME: Type` in a trait or an `impl`. The body has its value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_const: bool,
    pub generics: Vec<GenericParam>,
    /// The effect variables. In a loaded program each has a name that no other
    /// function uses. See `fn_effects`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effect_variables: Vec<String>,
    pub params: Vec<Param>,
    pub ret_type: TypeId,
    pub effects: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// The precondition: all written `requires` clauses folded into one
    /// left-nested `&&` chain (see `ast::Function::requires`).
    pub requires: Option<Expr>,
    /// The postcondition, folded like `requires`.
    pub ensures: Option<Expr>,
    /// How many `requires` clauses the source wrote; see `contract_clauses`.
    #[serde(default, skip_serializing_if = "crate::ast::is_single_contract_clause")]
    pub requires_clause_count: u32,
    /// How many `ensures` clauses the source wrote; see `contract_clauses`.
    #[serde(default, skip_serializing_if = "crate::ast::is_single_contract_clause")]
    pub ensures_clause_count: u32,
    pub body: Block,
    pub span: Span,
}

impl Function {
    /// The written `requires` clauses, in source order.
    pub fn requires_clauses(&self) -> Vec<&Expr> {
        self.requires
            .as_ref()
            .map(|expr| contract_clauses(expr, self.requires_clause_count))
            .unwrap_or_default()
    }

    /// The written `ensures` clauses, in source order.
    pub fn ensures_clauses(&self) -> Vec<&Expr> {
        self.ensures
            .as_ref()
            .map(|expr| contract_clauses(expr, self.ensures_clause_count))
            .unwrap_or_default()
    }
}

impl Program {
    /// The clauses that `func` has in the source, without those from its trait (see
    /// [`InheritedContract`]).
    pub fn own_clauses<'f>(&self, func: &'f Function) -> impl Iterator<Item = &'f Expr> {
        let inherited = self.inherited_contracts.get(&func.symbol);
        let (requires, ensures) = inherited.map_or((false, 0), |it| {
            let is_written = func.default_method.is_none();
            (is_written && it.has_requires, it.ensures_count)
        });
        let requires = func.requires.iter().filter(move |_| !requires);
        requires.chain(func.ensures_clauses().into_iter().skip(ensures))
    }
}

/// Splits a contract that the parser folded from `count` written clauses
/// (`requires a requires b` is stored as `a && b`) back into those clauses,
/// in source order. A count of 0 or 1 gives the whole expression.
///
/// The parser folds to the left, so the last clause is the right operand of
/// the outermost `&&`. Splitting peels `count - 1` right operands. If a tool
/// replaced the contract with one that has fewer top-level `&&` nodes, the
/// split stops early. Splitting a top-level `&&` never changes the meaning,
/// so a stale count can only change how the clauses are printed.
pub fn contract_clauses(expr: &Expr, count: u32) -> Vec<&Expr> {
    let mut clauses = Vec::new();
    let mut rest = expr;
    let mut remaining = count;
    while remaining > 1 {
        let ExprKind::Binary {
            op: BinOp::And,
            lhs,
            rhs,
        } = &rest.kind
        else {
            break;
        };
        clauses.push(rhs.as_ref());
        rest = lhs.as_ref();
        remaining -= 1;
    }
    clauses.push(rest);
    clauses.reverse();
    clauses
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Param {
    pub symbol: SymbolId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    pub ty: TypeId,
    /// `true` for a `&mut self` receiver: the method updates the caller's
    /// value in place.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mutable_receiver: bool,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClosureParam {
    pub name: String,
    #[serde(default)]
    pub ty: Option<TypeId>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructDef {
    pub symbol: SymbolId,
    pub name: String,
    #[serde(default, skip_serializing_if = "StructShape::is_named")]
    pub shape: StructShape,
    #[serde(default)]
    pub visibility: Visibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    pub generics: Vec<GenericParam>,
    pub fields: Vec<Field>,
    pub invariant: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Field {
    pub symbol: SymbolId,
    pub name: String,
    #[serde(default)]
    pub visibility: Visibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    pub ty: TypeId,
    #[serde(default)]
    pub default_value: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnumDef {
    pub symbol: SymbolId,
    pub name: String,
    #[serde(default)]
    pub visibility: Visibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    pub generics: Vec<GenericParam>,
    pub variants: Vec<VariantDef>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TraitDef {
    pub symbol: SymbolId,
    pub name: String,
    #[serde(default)]
    pub visibility: Visibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    pub generics: Vec<GenericParam>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supertraits: Vec<Supertrait<TypeId>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<AssociatedType<TypeId>>,
    #[serde(default)]
    pub methods: Vec<Function>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImplDef {
    pub symbol: SymbolId,
    pub trait_name: String,
    /// The type parameters of the `impl` itself. Each method has them too, before
    /// its own, so a method is a generic function like others.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generics: Vec<GenericParam>,
    #[serde(default)]
    pub visibility: Visibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    #[serde(default)]
    pub trait_args: Vec<TypeId>,
    #[serde(default)]
    pub target: Option<TypeId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<AssociatedType<TypeId>>,
    #[serde(default)]
    pub methods: Vec<Function>,
    #[serde(default)]
    pub is_inherent: bool,
    pub span: Span,
}

/// The type parameters that `method` declares itself, without those of its `impl`,
/// which has the type parameters `of_impl`.
pub fn own_generics<'a>(of_impl: &[GenericParam], method: &'a Function) -> &'a [GenericParam] {
    let generics = &method.generics;
    let names = generics.iter().zip(of_impl);
    let has_them = generics.len() >= of_impl.len() && { names }.all(|(a, b)| a.name == b.name);
    match has_them {
        true => &generics[of_impl.len()..],
        // The program as it is written, for the formatter.
        false => generics,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VariantDef {
    pub symbol: SymbolId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    pub payload: Option<TypeId>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Block {
    pub node: NodeId,
    pub stmts: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

impl Block {
    pub fn lexical_drop_order(&self) -> Vec<SymbolId> {
        self.stmts
            .iter()
            .filter_map(|stmt| match stmt {
                Stmt::Let { symbol, .. } => Some(*symbol),
                _ => None,
            })
            .collect()
    }
}

/// The vector and the index when `expr` is `v[i]`. After the type checker only
/// the places of elements still have this form: the program borrows the element,
/// or calls a `&mut self` method on it. Other indexes read the element with a
/// call of `vec.get`.
pub fn element_access(expr: &Expr) -> Option<(&Expr, &Expr)> {
    let ExprKind::Call { callee, args, .. } = &expr.kind else {
        return None;
    };
    match (&callee.kind, args.as_slice()) {
        (ExprKind::Var(name), [vec, index]) if name == crate::ast::INDEX_BUILTIN => {
            Some((vec, index))
        }
        _ => None,
    }
}

/// The steps from `place` back to its variable: each expression on the way,
/// without the indexes.
pub fn place_steps(place: &Expr) -> impl Iterator<Item = &Expr> {
    std::iter::successors(Some(place), |step| match &step.kind {
        ExprKind::FieldAccess { base, .. } => Some(base),
        _ => element_access(step).map(|(vec, _)| vec),
    })
}

/// The vector and the index of a read element. The checker rewrites a `v[i]` that
/// is a value to `match vec.get(v, i) { Some(it) => it, None => panic }`. For the
/// index of a `Map`, the "vector" is the map.
pub fn element_read(expr: &Expr) -> Option<(&Expr, &Expr)> {
    let ExprKind::Match { expr: lookup, arms } = &expr.kind else {
        return element_access(expr);
    };
    let is_element = arms.first().is_some_and(
        |arm| matches!(&arm.body.kind, ExprKind::Var(name) if name == crate::ast::INDEX_VALUE_BINDING),
    );
    match &lookup.kind {
        ExprKind::Call { args, .. } if is_element => match args.as_slice() {
            [vec, index] => Some((vec, index)),
            _ => None,
        },
        _ => None,
    }
}

/// Like [`place_steps`], for a value that is read.
pub fn read_steps(read: &Expr) -> impl Iterator<Item = &Expr> {
    std::iter::successors(Some(read), |step| match &step.kind {
        ExprKind::FieldAccess { base, .. } => Some(base),
        _ => element_read(step).map(|(vec, _)| vec),
    })
}

/// The place that `read` reads, in the form that an assigned or lent place has.
pub fn place_of_read(read: &Expr) -> Expr {
    let kind = match (&read.kind, element_read(read)) {
        (ExprKind::FieldAccess { base, field }, _) => ExprKind::FieldAccess {
            base: Box::new(place_of_read(base)),
            field: field.clone(),
        },
        (_, Some((vec, index))) => ExprKind::Call {
            is_path: false,
            callee: Box::new(Expr {
                node: read.node,
                kind: ExprKind::Var(crate::ast::INDEX_BUILTIN.to_string()),
                span: read.span,
            }),
            args: vec![place_of_read(vec), index.clone()],
            arg_names: Vec::new(),
            type_args: Vec::new(),
            symbol: None,
        },
        (kind, None) => kind.clone(),
    };
    Expr {
        node: read.node,
        kind,
        span: read.span,
    }
}

/// Each value around `place` with its field on the way there, from the inside
/// out. A change of the place is a change of that field.
pub fn fields_around(place: &Expr) -> impl Iterator<Item = (&Expr, &str)> {
    place_steps(place).filter_map(|step| match &step.kind {
        ExprKind::FieldAccess { base, field } if !crate::ast::is_dereference(field) => {
            Some((base.as_ref(), field.as_str()))
        }
        _ => None,
    })
}

/// The indexes in a place, from left to right. The program evaluates them
/// before it borrows the place.
pub fn place_indexes(place: &Expr) -> Vec<&Expr> {
    let steps = place_steps(place).filter_map(element_access);
    let mut indexes: Vec<&Expr> = steps.map(|(_, index)| index).collect();
    indexes.reverse();
    indexes
}

/// The first vector on the way to `place` whose elements the place goes
/// through: `s.items` for `s.items[0].tags[1]`.
pub fn vector_around(place: &Expr) -> Option<&Expr> {
    let vectors = place_steps(place).filter_map(element_access);
    vectors.map(|(vec, _)| vec).last()
}

/// Whether `callee` in a call that the checker resolved to `symbol` is the name
/// of that function. A local with the same name has no part in the call. A call of
/// a function value has no symbol.
pub fn names_function(callee: &Expr, symbol: Option<SymbolId>) -> bool {
    symbol.is_some() && matches!(callee.kind, ExprKind::Var(_))
}

/// Renders an assignment place for diagnostics: `p.a.0`, `v[index].x`.
pub fn render_place(target: &str, path: &[PlaceProjection]) -> String {
    let mut out = target.to_string();
    let mut prefix = false;
    for projection in path {
        match projection {
            PlaceProjection::Field { name, .. } => {
                out = crate::ast::render_field_access(&out, prefix, name);
                prefix = crate::ast::is_dereference(name);
            }
            PlaceProjection::Index { .. } => {
                if prefix {
                    out = format!("({out})");
                    prefix = false;
                }
                out.push_str("[index]");
            }
        }
    }
    out
}

/// One step from a binding to the place an assignment writes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PlaceProjection {
    /// A struct field, a tuple element when the name is a decimal index, or
    /// the value a `Box` holds (`DEREF_FIELD`).
    Field { name: String, span: Span },
    /// A `Vec` element. The AST index expression is evaluated into the
    /// hidden `Int` binding `binding` (declared by a `Let` emitted just
    /// before the assignment), so the index is evaluated once, left to
    /// right, before the right-hand side.
    Index { binding: String, span: Span },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Stmt {
    Let {
        symbol: SymbolId,
        name: String,
        #[serde(default)]
        mutable: bool,
        ty: Option<TypeId>,
        /// The pattern of a destructuring `let`, see `ast::Stmt::Let`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<Box<Pattern>>,
        expr: Expr,
        span: Span,
    },
    /// `target = expr`, or a place assignment such as `target.a.0 = expr`
    /// or `target[i].b = expr` when `path` is not empty, or a compound
    /// assignment (`target.n += expr`) when `op` is set. `target` is the
    /// root binding.
    Assign {
        target: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        path: Vec<PlaceProjection>,
        /// The operator of a compound assignment (`place += expr`); `expr`
        /// is then the right-hand operand.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        op: Option<BinOp>,
        expr: Expr,
        span: Span,
    },
    Expr {
        expr: Expr,
        span: Span,
    },
    Return {
        expr: Option<Expr>,
        span: Span,
    },
    Assert {
        expr: Expr,
        message: String,
        span: Span,
    },
}

impl Stmt {
    pub fn span(&self) -> Span {
        match self {
            Stmt::Let { span, .. }
            | Stmt::Assign { span, .. }
            | Stmt::Expr { span, .. }
            | Stmt::Return { span, .. }
            | Stmt::Assert { span, .. } => *span,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Expr {
    pub node: NodeId,
    pub kind: ExprKind,
    pub span: Span,
}

impl Expr {
    pub fn int_literal_metadata(&self) -> Option<IntLiteralMetadata> {
        match &self.kind {
            ExprKind::Int(_, meta) => meta.as_deref().cloned(),
            _ => None,
        }
    }

    pub fn float_literal_metadata(&self) -> Option<FloatLiteralMetadata> {
        match &self.kind {
            ExprKind::Float(_, meta) => meta.as_deref().cloned(),
            _ => None,
        }
    }

    /// Whether the type of this value depends on a number literal without a
    /// suffix, which takes the type that its context gives: `3` in `3 < n`,
    /// `1 + 2` in `(1 + 2) * n`, and `Some(3)` in `Some(3) == o`.
    pub fn has_untyped_number(&self) -> bool {
        match &self.kind {
            ExprKind::Int(_, suffix) => suffix.is_none(),
            ExprKind::Float(_, suffix) => suffix.is_none(),
            ExprKind::Unary { op, expr } => *op != UnaryOp::Not && expr.has_untyped_number(),
            ExprKind::Binary { op, lhs, rhs } => {
                !op.is_comparison()
                    && !matches!(op, BinOp::And | BinOp::Or)
                    && lhs.has_untyped_number()
                    && rhs.has_untyped_number()
            }
            ExprKind::Call { callee, args, .. } => match &callee.kind {
                ExprKind::Var(name) if name == crate::ast::VEC_LITERAL_BUILTIN => {
                    !args.is_empty() && args.iter().all(Self::has_untyped_number)
                }
                ExprKind::Var(name) if matches!(name.as_str(), "Some" | "Ok" | "Err") => {
                    args.iter().any(Self::has_untyped_number)
                }
                _ => false,
            },
            ExprKind::StructInit { name, fields } if name == "Tuple" => fields
                .iter()
                .any(|(_, value, _)| value.has_untyped_number()),
            ExprKind::If {
                then_block,
                else_block,
                ..
            } => then_block.has_untyped_number() && else_block.has_untyped_number(),
            ExprKind::Match { arms, .. } => {
                !arms.is_empty() && arms.iter().all(|arm| arm.body.has_untyped_number())
            }
            ExprKind::Block { block } => block.has_untyped_number(),
            _ => false,
        }
    }
}

impl Block {
    /// [`Expr::has_untyped_number`] of the value of this block.
    pub fn has_untyped_number(&self) -> bool {
        (self.tail.as_ref()).is_some_and(|tail| tail.has_untyped_number())
    }
}

/// Whether `lhs` is a number literal that takes the type of `rhs` in
/// `lhs op rhs`, as in `3 < n`. The count of a shift does not say the type of the
/// value: `1 << n`.
pub fn left_takes_type_of_right(op: BinOp, lhs: &Expr, rhs: &Expr) -> bool {
    let is_logic = matches!(op, BinOp::And | BinOp::Or);
    !op.is_shift() && !is_logic && lhs.has_untyped_number() && !rhs.has_untyped_number()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ExprKind {
    /// Integer literal: its exact magnitude as written (a `-` before it is
    /// a separate `Unary` negation) and, when the literal has a type suffix
    /// such as `65u8`, the suffix metadata.
    Int(
        #[serde(with = "crate::ast::int_literal_value_serde")] u128,
        Option<Box<IntLiteralMetadata>>,
    ),
    /// Float literal; the metadata is present for `f32`/`f64` suffixes.
    Float(f64, Option<Box<FloatLiteralMetadata>>),
    Bool(bool),
    Char(char),
    String(String),
    TemplateLiteral {
        template: String,
        args: Vec<Expr>,
    },
    Unit,
    Var(String),
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        arg_names: Vec<Option<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        symbol: Option<SymbolId>,
        /// Explicit generic arguments: `f::[Int](x)`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        type_args: Vec<TypeId>,
        /// `Stack::SIZE::[Int]`: without parentheses, because it names a constant.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        is_path: bool,
    },
    Closure {
        params: Vec<ClosureParam>,
        ret_type: TypeId,
        body: Block,
    },
    If {
        cond: Box<Expr>,
        then_block: Block,
        else_block: Block,
    },
    /// `'label: while cond { .. }`; `label` is the name without the quote.
    While {
        cond: Box<Expr>,
        body: Block,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Loop {
        body: Block,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    /// `break 'label value`: without a label it leaves the innermost loop.
    Break {
        expr: Option<Box<Expr>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Continue {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Return {
        expr: Option<Box<Expr>>,
    },
    Match {
        expr: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Binary {
        op: BinOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Borrow {
        #[serde(default)]
        mutable: bool,
        expr: Box<Expr>,
    },
    Await {
        expr: Box<Expr>,
    },
    Try {
        expr: Box<Expr>,
    },
    UnsafeBlock {
        block: Block,
    },
    /// `{ stmts; tail }` used as an expression: a new scope whose value is
    /// the tail (or `()` without one).
    Block {
        block: Block,
    },
    StructInit {
        name: String,
        fields: Vec<(String, Expr, Span)>,
    },
    FieldAccess {
        base: Box<Expr>,
        field: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MatchArm {
    pub pattern: Pattern,
    #[serde(default)]
    pub guard: Option<Expr>,
    pub body: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pattern {
    pub node: NodeId,
    pub kind: PatternKind,
    pub span: Span,
}

impl Pattern {
    pub fn int_literal_metadata(&self) -> Option<IntLiteralMetadata> {
        match &self.kind {
            PatternKind::Int(_, meta) => meta.as_deref().cloned(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructPatternField {
    pub name: String,
    pub pattern: Pattern,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PatternKind {
    Wildcard,
    Var(String),
    /// Integer literal pattern; a `-` before the literal is part of the
    /// value (`-128i8`).
    Int(IntPatternValue, Option<Box<IntLiteralMetadata>>),
    Bool(bool),
    Char(char),
    String(String),
    Unit,
    Or {
        patterns: Vec<Pattern>,
    },
    Variant {
        name: String,
        args: Vec<Pattern>,
    },
    Struct {
        name: String,
        fields: Vec<StructPatternField>,
        has_rest: bool,
    },
    /// A float literal pattern (`1.5`, `-0.25`); it matches by `==`.
    Float(f64),
    /// `lo..=hi`, `lo..hi`, `lo..` or `..=hi` over integers or chars.
    Range {
        start: Option<RangeBound>,
        end: Option<RangeBound>,
        inclusive: bool,
    },
    /// `name @ pattern`: binds the whole value and matches `pattern`.
    Binding {
        name: String,
        pattern: Box<Pattern>,
    },
}

/// Calls `f` on every expression in `program` (function and method
/// bodies, contracts, struct defaults and invariants), parents before
/// children. `f` may replace an expression; the walk then descends into the
/// replacement.
/// Whether `block` returns from its function or closure: a `return`
/// statement or expression anywhere in it, except inside nested closures
/// (their `return` leaves the nested closure).
pub fn block_contains_return(block: &Block) -> bool {
    fn in_block(block: &Block) -> bool {
        block.stmts.iter().any(|stmt| match stmt {
            Stmt::Return { .. } => true,
            Stmt::Let { expr: value, .. }
            | Stmt::Assign { expr: value, .. }
            | Stmt::Expr { expr: value, .. }
            | Stmt::Assert { expr: value, .. } => in_expr(value),
        }) || block.tail.as_deref().is_some_and(in_expr)
    }
    fn in_expr(e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Return { .. } => true,
            ExprKind::Closure { .. } => false,
            ExprKind::Call { callee, args, .. } => in_expr(callee) || args.iter().any(in_expr),
            ExprKind::TemplateLiteral { args, .. } => args.iter().any(in_expr),
            ExprKind::Loop { body, .. }
            | ExprKind::UnsafeBlock { block: body }
            | ExprKind::Block { block: body } => in_block(body),
            ExprKind::If {
                cond,
                then_block,
                else_block,
            } => in_expr(cond) || in_block(then_block) || in_block(else_block),
            ExprKind::While { cond, body, .. } => in_expr(cond) || in_block(body),
            ExprKind::Break { expr: value, .. } => value.as_deref().is_some_and(in_expr),
            ExprKind::Match {
                expr: scrutinee,
                arms,
            } => {
                in_expr(scrutinee)
                    || arms
                        .iter()
                        .any(|arm| arm.guard.as_ref().is_some_and(in_expr) || in_expr(&arm.body))
            }
            ExprKind::Binary { lhs, rhs, .. } => in_expr(lhs) || in_expr(rhs),
            ExprKind::Unary { expr: inner, .. }
            | ExprKind::Borrow { expr: inner, .. }
            | ExprKind::Await { expr: inner }
            | ExprKind::Try { expr: inner }
            | ExprKind::FieldAccess { base: inner, .. } => in_expr(inner),
            ExprKind::StructInit { fields, .. } => {
                fields.iter().any(|(_, value, _)| in_expr(value))
            }
            ExprKind::Int(..)
            | ExprKind::Float(..)
            | ExprKind::Bool(_)
            | ExprKind::Char(_)
            | ExprKind::String(_)
            | ExprKind::Unit
            | ExprKind::Var(_)
            | ExprKind::Continue { .. } => false,
        }
    }
    in_block(block)
}

pub fn visit_exprs_mut(program: &mut Program, f: &mut dyn FnMut(&mut Expr)) {
    fn function(func: &mut Function, f: &mut dyn FnMut(&mut Expr)) {
        if let Some(req) = func.requires.as_mut() {
            visit_expr_mut(req, f);
        }
        if let Some(ens) = func.ensures.as_mut() {
            visit_expr_mut(ens, f);
        }
        visit_block_mut(&mut func.body, f);
    }
    for item in &mut program.items {
        match item {
            Item::Function(func) => function(func, f),
            Item::Struct(strukt) => {
                for field in &mut strukt.fields {
                    if let Some(default) = field.default_value.as_mut() {
                        visit_expr_mut(default, f);
                    }
                }
                if let Some(invariant) = strukt.invariant.as_mut() {
                    visit_expr_mut(invariant, f);
                }
            }
            Item::Enum(_) | Item::Effect(_) => {}
            Item::Trait(trait_def) => {
                for method in &mut trait_def.methods {
                    function(method, f);
                }
            }
            Item::Impl(impl_def) => {
                for method in &mut impl_def.methods {
                    function(method, f);
                }
            }
        }
    }
}

/// Calls `f` on the body of every function and method and on every block in
/// them, parents before children.
pub fn visit_blocks_mut(program: &mut Program, f: &mut dyn FnMut(&mut Block)) {
    for item in &mut program.items {
        match item {
            Item::Function(func) => f(&mut func.body),
            Item::Impl(def) => def.methods.iter_mut().for_each(|func| f(&mut func.body)),
            Item::Trait(def) => def.methods.iter_mut().for_each(|func| f(&mut func.body)),
            Item::Struct(_) | Item::Enum(_) | Item::Effect(_) => {}
        }
    }
    visit_exprs_mut(program, &mut |expr| {
        blocks_of_mut(expr).into_iter().for_each(&mut *f)
    });
}

/// The blocks that are parts of `expr` itself, not of an expression in it.
pub fn blocks_of_mut(expr: &mut Expr) -> Vec<&mut Block> {
    match &mut expr.kind {
        ExprKind::Closure { body, .. }
        | ExprKind::Loop { body, .. }
        | ExprKind::While { body, .. }
        | ExprKind::UnsafeBlock { block: body }
        | ExprKind::Block { block: body } => vec![body],
        ExprKind::If {
            then_block,
            else_block,
            ..
        } => vec![then_block, else_block],
        _ => Vec::new(),
    }
}

/// Like [`blocks_of_mut`].
pub fn blocks_of(expr: &Expr) -> Vec<&Block> {
    match &expr.kind {
        ExprKind::Closure { body, .. }
        | ExprKind::Loop { body, .. }
        | ExprKind::While { body, .. }
        | ExprKind::UnsafeBlock { block: body }
        | ExprKind::Block { block: body } => vec![body],
        ExprKind::If {
            then_block,
            else_block,
            ..
        } => vec![then_block, else_block],
        _ => Vec::new(),
    }
}

/// Calls `f` on the expressions of `block` and on all in them, parents before
/// children.
pub fn visit_block_mut(block: &mut Block, f: &mut dyn FnMut(&mut Expr)) {
    walk_block_mut::<false>(block, f);
}

/// As in [visit_block_mut], but visit each expression after its children.
/// A replacement made by the callback is never visited again.
pub(crate) fn visit_block_mut_postorder(block: &mut Block, f: &mut dyn FnMut(&mut Expr)) {
    walk_block_mut::<true>(block, f);
}

/// As in [visit_expr_mut], but visit each expression after its children.
pub(crate) fn visit_expr_mut_postorder(expr: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
    walk_expr_mut::<true>(expr, f);
}

fn walk_block_mut<const POSTORDER: bool>(block_ref: &mut Block, f: &mut dyn FnMut(&mut Expr)) {
    for stmt in &mut block_ref.stmts {
        match stmt {
            Stmt::Let { expr: value, .. }
            | Stmt::Assign { expr: value, .. }
            | Stmt::Expr { expr: value, .. }
            | Stmt::Assert { expr: value, .. } => walk_expr_mut::<POSTORDER>(value, f),
            Stmt::Return { expr: value, .. } => {
                if let Some(value) = value {
                    walk_expr_mut::<POSTORDER>(value, f);
                }
            }
        }
    }
    if let Some(tail) = block_ref.tail.as_mut() {
        walk_expr_mut::<POSTORDER>(tail, f);
    }
}

fn walk_expr_mut<const POSTORDER: bool>(e: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
    if !POSTORDER {
        f(e);
    }
    match &mut e.kind {
        ExprKind::Call { callee, args, .. } => {
            walk_expr_mut::<POSTORDER>(callee, f);
            for arg in args {
                walk_expr_mut::<POSTORDER>(arg, f);
            }
        }
        ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                walk_expr_mut::<POSTORDER>(arg, f);
            }
        }
        ExprKind::Closure { body, .. }
        | ExprKind::Loop { body, .. }
        | ExprKind::UnsafeBlock { block: body }
        | ExprKind::Block { block: body } => walk_block_mut::<POSTORDER>(body, f),
        ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            walk_expr_mut::<POSTORDER>(cond, f);
            walk_block_mut::<POSTORDER>(then_block, f);
            walk_block_mut::<POSTORDER>(else_block, f);
        }
        ExprKind::While { cond, body, .. } => {
            walk_expr_mut::<POSTORDER>(cond, f);
            walk_block_mut::<POSTORDER>(body, f);
        }
        ExprKind::Break { expr: value, .. } | ExprKind::Return { expr: value } => {
            if let Some(value) = value {
                walk_expr_mut::<POSTORDER>(value, f);
            }
        }
        ExprKind::Match {
            expr: scrutinee,
            arms,
        } => {
            walk_expr_mut::<POSTORDER>(scrutinee, f);
            for arm in arms {
                if let Some(guard) = arm.guard.as_mut() {
                    walk_expr_mut::<POSTORDER>(guard, f);
                }
                walk_expr_mut::<POSTORDER>(&mut arm.body, f);
            }
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            walk_expr_mut::<POSTORDER>(lhs, f);
            walk_expr_mut::<POSTORDER>(rhs, f);
        }
        ExprKind::Unary { expr: inner, .. }
        | ExprKind::Borrow { expr: inner, .. }
        | ExprKind::Await { expr: inner }
        | ExprKind::Try { expr: inner } => walk_expr_mut::<POSTORDER>(inner, f),
        ExprKind::FieldAccess { base, .. } => walk_expr_mut::<POSTORDER>(base, f),
        ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                walk_expr_mut::<POSTORDER>(value, f);
            }
        }
        ExprKind::Int(..)
        | ExprKind::Float(..)
        | ExprKind::Bool(_)
        | ExprKind::Char(_)
        | ExprKind::String(_)
        | ExprKind::Unit
        | ExprKind::Var(_)
        | ExprKind::Continue { .. } => {}
    }
    if POSTORDER {
        f(e);
    }
}

/// `port` when `expr` is the number inside of `port` that the compiler reads for `port + 1`.
/// A program writes the name of a field after the value, so only the compiler makes a
/// field access with the span of its base.
pub(crate) fn value_read_as_base(expr: &Expr) -> Option<&Expr> {
    match &expr.kind {
        ExprKind::FieldAccess { base, field } if field == "0" && base.span == expr.span => {
            Some(base)
        }
        _ => None,
    }
}

/// In a struct invariant, `self.field` names the field like the bare
/// field name does (the only way to name tuple struct fields: `self.0`).
/// In the condition of a newtype or a refinement type, `self` is the value.
pub fn resolve_invariant_self(
    invariant: &mut Expr,
    shape: crate::ast::StructShape,
    fields: &[String],
) {
    let is_self = |e: &Expr| matches!(&e.kind, ExprKind::Var(name) if name == "self");
    visit_expr_mut(invariant, &mut |e| match &e.kind {
        ExprKind::Var(_) if shape.is_one_value() && is_self(e) => {
            e.kind = ExprKind::Var("0".to_string());
        }
        ExprKind::FieldAccess { base, field }
            if !shape.is_one_value() && is_self(base) && fields.contains(field) =>
        {
            e.kind = ExprKind::Var(field.clone());
        }
        _ => {}
    });
}

/// Calls `f` on `e` and every expression inside it, parents before
/// children (the expression-level form of `visit_exprs_mut`).
pub fn visit_expr_mut(e: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
    walk_expr_mut::<false>(e, f);
}

#[cfg(test)]
mod tests {
    use super::{migrate_json_to_current, CURRENT_IR_SCHEMA_VERSION};

    #[test]
    fn migrate_legacy_v0_without_schema_version() {
        let legacy = r#"{
  "module": null,
  "imports": [],
  "items": [],
  "symbols": [],
  "types": [],
  "span": { "start": 0, "end": 0 }
}"#;
        let migrated = migrate_json_to_current(legacy).expect("migrate");
        assert_eq!(migrated.schema_version, CURRENT_IR_SCHEMA_VERSION);
    }

    #[test]
    fn reject_unknown_schema_version() {
        let unsupported = r#"{
  "schema_version": 99,
  "module": null,
  "imports": [],
  "items": [],
  "symbols": [],
  "types": [],
  "span": { "start": 0, "end": 0 }
}"#;
        let err = migrate_json_to_current(unsupported).expect_err("expected error");
        assert!(err.to_string().contains("unsupported IR schema_version"));
    }
}
