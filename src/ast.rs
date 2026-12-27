use crate::span::Span;
use serde::{Deserialize, Serialize};

pub const INTERNAL_TYPE_ALIAS_PREFIX: &str = "__aic_type_alias__";
pub const INTERNAL_CONST_PREFIX: &str = "__aic_const__";

pub fn encode_internal_type_alias(name: &str) -> String {
    format!("{INTERNAL_TYPE_ALIAS_PREFIX}{name}")
}

pub fn decode_internal_type_alias(name: &str) -> Option<&str> {
    name.strip_prefix(INTERNAL_TYPE_ALIAS_PREFIX)
}

pub fn encode_internal_const(name: &str) -> String {
    format!("{INTERNAL_CONST_PREFIX}{name}")
}

pub fn decode_internal_const(name: &str) -> Option<&str> {
    name.strip_prefix(INTERNAL_CONST_PREFIX)
}

pub fn canonical_primitive_type_name(name: &str) -> &str {
    match name {
        "UInt" => "USize",
        "Float" => "Float64",
        _ => name,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Visibility {
    #[default]
    Private,
    Public,
    Crate,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Program {
    pub module: Option<ModuleDecl>,
    pub imports: Vec<ImportDecl>,
    pub items: Vec<Item>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleDecl {
    pub path: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportDecl {
    pub path: Vec<String>,
    pub span: Span,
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
    pub fn name(&self) -> &str {
        match self {
            Item::Function(f) => &f.name,
            Item::Struct(s) => &s.name,
            Item::Enum(e) => &e.name,
            Item::Trait(t) => &t.name,
            Item::Impl(i) => &i.trait_name,
            Item::Effect(e) => &e.name,
        }
    }

    pub fn span(&self) -> Span {
        match self {
            Item::Function(f) => f.span,
            Item::Struct(s) => s.span,
            Item::Enum(e) => e.span,
            Item::Trait(t) => t.span,
            Item::Impl(i) => i.span,
            Item::Effect(e) => e.span,
        }
    }

    /// The function, or the methods of a trait or an `impl`.
    pub fn functions(&self) -> &[Function] {
        match self {
            Item::Function(func) => std::slice::from_ref(func),
            Item::Trait(def) => &def.methods,
            Item::Impl(def) => &def.methods,
            Item::Struct(_) | Item::Enum(_) | Item::Effect(_) => &[],
        }
    }
}

/// `effect db;`: an effect of the program, besides the ones of the language.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EffectDef {
    pub name: String,
    #[serde(default)]
    pub visibility: Visibility,
    /// From `effect` to the `;`.
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenericParam {
    pub name: String,
    #[serde(default)]
    pub bounds: Vec<String>,
    /// What the bounds say about associated types.
    #[serde(default = "Vec::new", skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<ItemBound<TypeExpr>>,
    pub span: Span,
}

/// What a bound or a `where` clause says about associated types. `T` is a type of the
/// syntax tree or of the IR.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemBound<T> {
    /// `I` of `I: Iterator[Item = Int]`, or `I::Item` of `where I::Item: Show`.
    pub owner: T,
    /// The bounds of an associated type. Those of a type parameter are in its
    /// [`GenericParam`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bounds: Vec<String>,
    #[serde(default = "Vec::new", skip_serializing_if = "Vec::is_empty")]
    pub equal: Vec<EqualType<T>>,
    pub span: Span,
}

/// `Item = Int` of the bound `Iterator[Item = Int]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EqualType<T> {
    pub bound: String,
    pub name: String,
    /// The associated type with this name: `Iterator[I]::Item`.
    pub item: T,
    pub ty: T,
    pub span: Span,
}

impl<T> ItemBound<T> {
    /// The same bound with other types.
    pub fn map<U>(&self, mut change: impl FnMut(&T) -> U) -> ItemBound<U> {
        ItemBound {
            owner: change(&self.owner),
            bounds: self.bounds.clone(),
            equal: (self.equal.iter())
                .map(|it| EqualType {
                    bound: it.bound.clone(),
                    name: it.name.clone(),
                    item: change(&it.item),
                    ty: change(&it.ty),
                    span: it.span,
                })
                .collect(),
            span: self.span,
        }
    }

    pub fn types_mut(&mut self) -> impl Iterator<Item = &mut T> {
        let equal = self.equal.iter_mut();
        std::iter::once(&mut self.owner).chain(equal.flat_map(|it| [&mut it.item, &mut it.ty]))
    }
}

/// `Show + Iterator[Item = Int]`
fn bounds_text<T>(
    bounds: &[String],
    equal: &[&EqualType<T>],
    type_text: &dyn Fn(&T) -> String,
) -> String {
    let bound_text = |bound: &String| {
        let items = equal.iter().filter(|it| it.bound == *bound);
        let items = items.map(|it| format!("{} = {}", it.name, type_text(&it.ty)));
        let items: Vec<_> = items.collect();
        match items.is_empty() {
            true => bound.clone(),
            false => format!("{bound}[{}]", items.join(", ")),
        }
    };
    let bounds: Vec<_> = bounds.iter().map(bound_text).collect();
    bounds.join(" + ")
}

/// A type parameter as the program writes it: `I: Show + Iterator[Item = Int]`.
pub fn type_parameter_text<T>(
    name: &str,
    bounds: &[String],
    items: &[ItemBound<T>],
    type_text: &dyn Fn(&T) -> String,
) -> String {
    let own = items.iter().filter(|it| it.bounds.is_empty());
    let equal: Vec<_> = own.flat_map(|it| &it.equal).collect();
    match bounds.is_empty() {
        true => name.to_string(),
        false => format!("{name}: {}", bounds_text(bounds, &equal, type_text)),
    }
}

/// ` where I::Item: Show`, for the bounds of associated types. Without one, the text
/// is empty.
pub fn where_clause<'a, T: 'a>(
    items: impl Iterator<Item = &'a ItemBound<T>>,
    type_text: &dyn Fn(&T) -> String,
) -> String {
    let of_types = items.filter(|it| !it.bounds.is_empty());
    let predicates = of_types.map(|it| {
        let equal: Vec<_> = it.equal.iter().collect();
        let bounds = bounds_text(&it.bounds, &equal, type_text);
        format!("{}: {bounds}", type_text(&it.owner))
    });
    let predicates: Vec<_> = predicates.collect();
    match predicates.is_empty() {
        true => String::new(),
        false => format!(" where {}", predicates.join(", ")),
    }
}

/// `type Item: Show;` or `type Item = Int;`
pub fn associated_type_text<T>(
    def: &AssociatedType<T>,
    type_text: &dyn Fn(&T) -> String,
) -> String {
    let head = type_parameter_text(&def.name, &def.bounds, &[], type_text);
    match &def.ty {
        Some(ty) => format!("type {head} = {};", type_text(ty)),
        None => format!("type {head};"),
    }
}

/// The name of an effect in a type, or of an effect variable where a function
/// declares it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EffectName {
    pub name: String,
    pub span: Span,
}

/// `Fn(A, B) -> R effects { io }` for the type arguments of a function type. `text`
/// prints the types in it.
pub fn function_type_text(args: &[TypeExpr], text: impl Fn(&TypeExpr) -> String) -> String {
    let Some((last, params)) = args.split_last() else {
        return "Fn".to_string();
    };
    let (result, clause) = match &last.kind {
        TypeKind::WithEffects { result, effects } => {
            let names: Vec<&str> = effects.iter().map(|it| it.name.as_str()).collect();
            let clause = format!(" effects {{ {} }}", names.join(", "));
            (result.as_ref(), clause)
        }
        _ => (last, String::new()),
    };
    let params: Vec<_> = params.iter().map(&text).collect();
    let params = params.join(", ");
    format!("Fn({params}) -> {}{clause}", return_type_text(result, text))
}

/// A type after the `->` of a function. A clause after it belongs to that function,
/// so a function type with a clause of its own needs parentheses.
pub fn return_type_text(ty: &TypeExpr, text: impl Fn(&TypeExpr) -> String) -> String {
    let is_function = matches!(&ty.kind, TypeKind::Named { name, .. } if name == "Fn");
    let text = text(ty);
    match is_function && text.ends_with('}') {
        true => format!("({text})"),
        false => text,
    }
}

/// The type parameters of a function with its effect variables: `[T: Order, effect E]`.
/// `type_text` prints the types in the bounds.
pub fn function_generics_text(
    generics: &[GenericParam],
    effects: &[EffectName],
    type_text: &dyn Fn(&TypeExpr) -> String,
) -> String {
    let generics = generics
        .iter()
        .map(|it| type_parameter_text(&it.name, &it.bounds, &it.items, type_text));
    let effects = effects.iter().map(|it| format!("effect {}", it.name));
    let all: Vec<_> = generics.chain(effects).collect();
    match all.is_empty() {
        true => String::new(),
        false => format!("[{}]", all.join(", ")),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Function {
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
    /// A method of a trait with a body. An `impl` that leaves the method out
    /// uses that body.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_default: bool,
    /// `const NAME: Type` in a trait or an `impl`. The body has its value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_const: bool,
    pub generics: Vec<GenericParam>,
    /// `effect E` in the list of type parameters: a name for effects that each
    /// call chooses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effect_variables: Vec<EffectName>,
    pub params: Vec<Param>,
    pub ret_type: TypeExpr,
    /// The names as they are written: `db`, or a path such as `app.storage.db`.
    pub effects: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// The precondition. Repeated `requires` clauses are folded into one
    /// left-nested `&&` chain in source order, so every consumer checks all
    /// of them (CORR-T14, #504).
    pub requires: Option<Expr>,
    /// The postcondition, folded like `requires`.
    pub ensures: Option<Expr>,
    /// How many `requires` clauses the source wrote. Only the formatter and
    /// per-clause diagnostics use it, to split the folded chain again; see
    /// `ir::contract_clauses`.
    #[serde(default, skip_serializing_if = "is_single_contract_clause")]
    pub requires_clause_count: u32,
    /// How many `ensures` clauses the source wrote.
    #[serde(default, skip_serializing_if = "is_single_contract_clause")]
    pub ensures_clause_count: u32,
    pub body: Block,
    pub span: Span,
}

/// Serde helper: a clause count of 0 or 1 means the contract was not folded
/// from repeated clauses, which is the default and is left out of JSON.
pub fn is_single_contract_clause(count: &u32) -> bool {
    *count <= 1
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

/// Splits a folded contract back into its `count` written clauses, in source
/// order. Same rules as `ir::contract_clauses`.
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

/// Joins the source text of contract clauses into one expression with the
/// same meaning: one clause stays as written, several become
/// `(a) && (b)`. Tools that quote a contract from the source use it, because
/// the text between two clauses holds the `requires`/`ensures` keyword.
pub fn join_contract_clause_texts(texts: Vec<String>) -> Option<String> {
    match texts.len() {
        0 => None,
        1 => texts.into_iter().next(),
        _ => Some(
            texts
                .iter()
                .map(|text| format!("({text})"))
                .collect::<Vec<_>>()
                .join(" && "),
        ),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Param {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    pub ty: TypeExpr,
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
    pub ty: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructDef {
    pub name: String,
    /// `struct S { .. }`, `struct S(Int, Bool);`, `struct S;`, `newtype S = Int;` or
    /// `type S = Int where self > 0;`.
    #[serde(default, skip_serializing_if = "StructShape::is_named")]
    pub shape: StructShape,
    #[serde(default)]
    pub visibility: Visibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    pub generics: Vec<GenericParam>,
    pub fields: Vec<Field>,
    /// The `invariant`, or the condition after `where` of a type with one value.
    pub invariant: Option<Expr>,
    pub span: Span,
}

/// How a struct is declared. Tuple struct fields are named `0`, `1`, ...;
/// a unit struct has none, and a newtype or a refinement type has the one field `0`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StructShape {
    #[default]
    Named,
    Tuple,
    Unit,
    Newtype,
    /// `type Port = Int where 1 <= self;`: each value is also one of the base type.
    Refined,
}

impl StructShape {
    pub fn is_named(&self) -> bool {
        *self == StructShape::Named
    }

    /// Whether `Meters(5)` makes a value.
    pub fn has_constructor(&self) -> bool {
        matches!(self, StructShape::Tuple) || self.is_one_value()
    }

    /// The word that starts the declaration.
    pub fn keyword(&self) -> &'static str {
        match self {
            StructShape::Named | StructShape::Tuple | StructShape::Unit => "struct",
            StructShape::Newtype => "newtype",
            StructShape::Refined => "type",
        }
    }

    /// The word before the `invariant` of the declaration.
    pub fn condition_keyword(&self) -> &'static str {
        match self.is_one_value() {
            true => "where",
            false => "invariant",
        }
    }

    /// The `invariant` of the type `name` in a message.
    pub fn condition_of(&self, name: &str) -> String {
        match self.is_one_value() {
            true => format!("the condition of '{name}'"),
            false => format!("invariant for struct '{name}'"),
        }
    }

    /// Whether the type stands for one value of another type. `self` in its condition is
    /// that value.
    pub fn is_one_value(&self) -> bool {
        matches!(self, StructShape::Newtype | StructShape::Refined)
    }
}

/// The declaration of a struct in one line, for tools that show it: `struct P { x: Int }`,
/// `struct Pair[T](T, T)`, `struct Origin` or `newtype UserId = Int`. `fields` has the
/// name and the type of each field, and `bounds` is the `where` clause.
pub fn struct_text(
    shape: StructShape,
    name: &str,
    generics: &str,
    bounds: &str,
    fields: &[(String, String)],
) -> String {
    let types = fields.iter().map(|(_, ty)| ty.as_str());
    let types = types.collect::<Vec<_>>().join(", ");
    match shape {
        StructShape::Named => {
            let fields = fields.iter().map(|(name, ty)| format!("{name}: {ty}"));
            let fields = fields.collect::<Vec<_>>().join(", ");
            format!("struct {name}{generics}{bounds} {{ {fields} }}")
        }
        StructShape::Tuple => format!("struct {name}{generics}({types}){bounds}"),
        StructShape::Unit => format!("struct {name}{generics}{bounds}"),
        StructShape::Newtype => format!("newtype {name}{generics} = {types}"),
        StructShape::Refined => format!("type {name}{generics} = {types}"),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    #[serde(default)]
    pub visibility: Visibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    pub ty: TypeExpr,
    #[serde(default)]
    pub default_value: Option<Expr>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnumDef {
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
    pub name: String,
    #[serde(default)]
    pub visibility: Visibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    pub generics: Vec<GenericParam>,
    /// `trait Solid[T]: Shape + Named`: the traits that a type has to implement
    /// to implement this one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supertraits: Vec<Supertrait<TypeExpr>>,
    /// `type Item: Show;`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<AssociatedType<TypeExpr>>,
    #[serde(default)]
    pub methods: Vec<Function>,
    pub span: Span,
}

/// `type Item: Show;` of a trait, or `type Item = Int;` of an `impl`. `T` is a type of
/// the syntax tree or of the IR.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssociatedType<T> {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    /// Only in a trait.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bounds: Vec<String>,
    /// Only in an `impl`.
    #[serde(default = "Option::default", skip_serializing_if = "Option::is_none")]
    pub ty: Option<T>,
    pub name_span: Span,
    pub span: Span,
}

/// `T::Item` is the type with the name `::Item` and the argument `T`. The owner is
/// `Left[T]` in `Left[T]::Item`, which says the trait too.
pub const ASSOCIATED_TYPE_PREFIX: &str = "::";

/// The owner and the name of the associated type `T::Item`.
pub fn associated_type(ty: &TypeExpr) -> Option<(&TypeExpr, &str)> {
    let TypeKind::Named { name, args } = &ty.kind else {
        return None;
    };
    Some((args.first()?, name.strip_prefix(ASSOCIATED_TYPE_PREFIX)?))
}

/// A trait after the `:` of a trait declaration. `T` is a type of the syntax tree
/// or of the IR.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Supertrait<T> {
    pub name: String,
    /// `[T, Int]` of `trait Meters[T]: Convert[T, Int]`. Empty when only the name
    /// is written.
    #[serde(default = "Vec::new", skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<T>,
    pub span: Span,
}

/// The supertraits of a declaration as the program writes them, with the `:` in
/// front, and nothing when there are none.
pub fn supertrait_clause<T>(
    supertraits: &[Supertrait<T>],
    type_text: impl Fn(&T) -> String,
) -> String {
    let written: Vec<String> = (supertraits.iter())
        .map(|it| match &it.args[..] {
            [] => it.name.clone(),
            args => {
                let args: Vec<String> = args.iter().map(&type_text).collect();
                format!("{}[{}]", it.name, args.join(", "))
            }
        })
        .collect();
    match written.is_empty() {
        true => String::new(),
        false => format!(": {}", written.join(" + ")),
    }
}

/// An `impl` block. The name of its head decides what it is: `impl Show[Stack[Int]]`
/// implements a trait, and `impl Stack[Int]` has methods of the type itself. The
/// parser knows only the names of its file, so [`crate::impl_heads`] decides again
/// for a loaded program.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImplDef {
    /// The trait, or the type of an inherent `impl`.
    pub trait_name: String,
    /// `[T: Show]` of `impl[T: Show] Show[Stack[T]]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub generics: Vec<GenericParam>,
    #[serde(default)]
    pub visibility: Visibility,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    #[serde(default)]
    pub trait_args: Vec<TypeExpr>,
    #[serde(default)]
    pub target: Option<TypeExpr>,
    /// `type Item = Int;`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<AssociatedType<TypeExpr>>,
    #[serde(default)]
    pub methods: Vec<Function>,
    #[serde(default)]
    pub is_inherent: bool,
    /// The type or trait after `impl[..]`, for the tools that show positions.
    #[serde(skip)]
    pub head: Span,
    /// `false` for `impl Show[Stack[Int]];`, which only a trait can have.
    #[serde(skip)]
    pub has_block: bool,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VariantDef {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attrs: Vec<Attribute>,
    pub payload: Option<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attribute {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<AttributeArg>,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AttributeArg {
    Positional(AttributeValue),
    Named {
        name: String,
        value: AttributeValue,
        span: Span,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AttributeValue {
    pub kind: AttributeValueKind,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum AttributeValueKind {
    String(String),
    Int(i64),
    Bool(BoolLiteral),
    Ident(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoolLiteral {
    True,
    False,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TypeExpr {
    pub kind: TypeKind,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TypeKind {
    Unit,
    Named {
        name: String,
        args: Vec<TypeExpr>,
    },
    /// `Int effects { io }` in `Fn(Int) -> Int effects { io }`. Only the result of
    /// a `Fn` type can be this, and `effects` is not empty.
    WithEffects {
        result: Box<TypeExpr>,
        effects: Vec<EffectName>,
    },
    DynTrait {
        trait_name: String,
    },
    Hole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntLiteralSignedness {
    Signed,
    Unsigned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntLiteralWidth {
    W8,
    W16,
    W32,
    W64,
    W128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntLiteralSuffix {
    I8,
    I16,
    I32,
    I64,
    U8,
    U16,
    U32,
    U64,
}

impl IntLiteralSuffix {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
        }
    }

    pub fn kind(self) -> IntLiteralKind {
        match self {
            Self::I8 => IntLiteralKind {
                signedness: IntLiteralSignedness::Signed,
                width: IntLiteralWidth::W8,
            },
            Self::I16 => IntLiteralKind {
                signedness: IntLiteralSignedness::Signed,
                width: IntLiteralWidth::W16,
            },
            Self::I32 => IntLiteralKind {
                signedness: IntLiteralSignedness::Signed,
                width: IntLiteralWidth::W32,
            },
            Self::I64 => IntLiteralKind {
                signedness: IntLiteralSignedness::Signed,
                width: IntLiteralWidth::W64,
            },
            Self::U8 => IntLiteralKind {
                signedness: IntLiteralSignedness::Unsigned,
                width: IntLiteralWidth::W8,
            },
            Self::U16 => IntLiteralKind {
                signedness: IntLiteralSignedness::Unsigned,
                width: IntLiteralWidth::W16,
            },
            Self::U32 => IntLiteralKind {
                signedness: IntLiteralSignedness::Unsigned,
                width: IntLiteralWidth::W32,
            },
            Self::U64 => IntLiteralKind {
                signedness: IntLiteralSignedness::Unsigned,
                width: IntLiteralWidth::W64,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntLiteralKind {
    pub signedness: IntLiteralSignedness,
    pub width: IntLiteralWidth,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntLiteralMetadata {
    pub suffix: IntLiteralSuffix,
    pub suffix_text: String,
    pub kind: IntLiteralKind,
    pub raw_value_span: Span,
    pub raw_literal_text: String,
}

impl IntLiteralMetadata {
    pub fn new(
        suffix: IntLiteralSuffix,
        raw_value_span: Span,
        raw_literal_text: impl Into<String>,
    ) -> Self {
        Self {
            kind: suffix.kind(),
            suffix,
            suffix_text: suffix.as_str().to_string(),
            raw_value_span,
            raw_literal_text: raw_literal_text.into(),
        }
    }

    pub fn with_kind_and_suffix_text(
        suffix: IntLiteralSuffix,
        kind: IntLiteralKind,
        suffix_text: impl Into<String>,
        raw_value_span: Span,
        raw_literal_text: impl Into<String>,
    ) -> Self {
        Self {
            suffix,
            suffix_text: suffix_text.into(),
            kind,
            raw_value_span,
            raw_literal_text: raw_literal_text.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FloatLiteralWidth {
    W32,
    W64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FloatLiteralSuffix {
    F32,
    F64,
}

impl FloatLiteralSuffix {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }

    pub fn kind(self) -> FloatLiteralKind {
        match self {
            Self::F32 => FloatLiteralKind {
                width: FloatLiteralWidth::W32,
            },
            Self::F64 => FloatLiteralKind {
                width: FloatLiteralWidth::W64,
            },
        }
    }
}

/// The value of an integer literal pattern, of a range-pattern bound or of an
/// integer constant (`const_eval`): the exact magnitude and the sign. Every
/// value of every integer type fits, from `Int128`'s minimum to `UInt128`'s
/// maximum. `-0` is stored as `0`.
///
/// It serializes as a JSON number when it fits `i64` and as a decimal
/// string (`"18446744073709551615"`, `"-170141183460469231731687303715884105728"`)
/// otherwise, so JSON readers that hold numbers as `i64`/`u64` keep it exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IntPatternValue {
    negative: bool,
    magnitude: u128,
}

impl IntPatternValue {
    pub fn new(negative: bool, magnitude: u128) -> Self {
        Self {
            negative: negative && magnitude != 0,
            magnitude,
        }
    }

    pub fn from_i64(value: i64) -> Self {
        Self::new(value < 0, u128::from(value.unsigned_abs()))
    }

    pub fn is_negative(self) -> bool {
        self.negative
    }

    pub fn magnitude(self) -> u128 {
        self.magnitude
    }

    /// The value as an `i128`, when it fits: every value except the upper
    /// half of `UInt128` and magnitudes no integer type holds.
    pub fn to_i128(self) -> Option<i128> {
        if self.negative {
            0i128.checked_sub_unsigned(self.magnitude)
        } else {
            i128::try_from(self.magnitude).ok()
        }
    }

    /// The value's 128-bit two's-complement bits read as an `i128`: the
    /// value itself when it fits `i128`, while `UInt128`'s upper half
    /// wraps to negative numbers.
    pub fn to_i128_wrapping(self) -> i128 {
        let bits = self.magnitude as i128;
        if self.negative {
            bits.wrapping_neg()
        } else {
            bits
        }
    }
}

impl Ord for IntPatternValue {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self.negative, other.negative) {
            (false, false) => self.magnitude.cmp(&other.magnitude),
            (true, true) => other.magnitude.cmp(&self.magnitude),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
        }
    }
}

impl PartialOrd for IntPatternValue {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for IntPatternValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.negative {
            write!(f, "-{}", self.magnitude)
        } else {
            write!(f, "{}", self.magnitude)
        }
    }
}

impl std::str::FromStr for IntPatternValue {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (negative, digits) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        digits
            .parse::<u128>()
            .map(|magnitude| Self::new(negative, magnitude))
            .map_err(|_| format!("invalid integer pattern value '{text}'"))
    }
}

impl Serialize for IntPatternValue {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.to_i128().and_then(|value| i64::try_from(value).ok()) {
            Some(value) => serializer.serialize_i64(value),
            None => serializer.serialize_str(&self.to_string()),
        }
    }
}

impl<'de> Deserialize<'de> for IntPatternValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = IntPatternValue;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an integer or a decimal integer string")
            }

            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<Self::Value, E> {
                Ok(IntPatternValue::from_i64(value))
            }

            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Self::Value, E> {
                Ok(IntPatternValue::new(false, u128::from(value)))
            }

            fn visit_i128<E: serde::de::Error>(self, value: i128) -> Result<Self::Value, E> {
                Ok(IntPatternValue::new(value < 0, value.unsigned_abs()))
            }

            fn visit_u128<E: serde::de::Error>(self, value: u128) -> Result<Self::Value, E> {
                Ok(IntPatternValue::new(false, value))
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                value.parse().map_err(E::custom)
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// Serde for the magnitude of an integer literal expression (`u128`): a
/// JSON number when it fits `u64`, a decimal string otherwise.
pub mod int_literal_value_serde {
    pub fn serialize<S: serde::Serializer>(value: &u128, serializer: S) -> Result<S::Ok, S::Error> {
        match u64::try_from(*value) {
            Ok(value) => serializer.serialize_u64(value),
            Err(_) => serializer.serialize_str(&value.to_string()),
        }
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<u128, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = u128;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a non-negative integer or a decimal integer string")
            }

            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<u128, E> {
                u128::try_from(value)
                    .map_err(|_| E::custom(format!("integer literal value {value} is negative")))
            }

            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<u128, E> {
                Ok(u128::from(value))
            }

            fn visit_i128<E: serde::de::Error>(self, value: i128) -> Result<u128, E> {
                u128::try_from(value)
                    .map_err(|_| E::custom(format!("integer literal value {value} is negative")))
            }

            fn visit_u128<E: serde::de::Error>(self, value: u128) -> Result<u128, E> {
                Ok(value)
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<u128, E> {
                value
                    .parse()
                    .map_err(|_| E::custom(format!("invalid integer literal value '{value}'")))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FloatLiteralKind {
    pub width: FloatLiteralWidth,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FloatLiteralMetadata {
    pub suffix: FloatLiteralSuffix,
    pub suffix_text: String,
    pub kind: FloatLiteralKind,
    pub raw_value_span: Span,
    pub raw_literal_text: String,
}

impl FloatLiteralMetadata {
    pub fn new(
        suffix: FloatLiteralSuffix,
        raw_value_span: Span,
        raw_literal_text: impl Into<String>,
    ) -> Self {
        Self {
            kind: suffix.kind(),
            suffix,
            suffix_text: suffix.as_str().to_string(),
            raw_value_span,
            raw_literal_text: raw_literal_text.into(),
        }
    }

    pub fn with_kind_and_suffix_text(
        suffix: FloatLiteralSuffix,
        kind: FloatLiteralKind,
        suffix_text: impl Into<String>,
        raw_value_span: Span,
        raw_literal_text: impl Into<String>,
    ) -> Self {
        Self {
            suffix,
            suffix_text: suffix_text.into(),
            kind,
            raw_value_span,
            raw_literal_text: raw_literal_text.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

/// Prefix of the builtin callee of a cast: `x as UInt8` parses as
/// `$as:UInt8(x)`.
pub const CAST_BUILTIN_PREFIX: &str = "$as:";
/// Prefix of the builtin callee of a numeric conversion method
/// (`x.checked_to_u8()` is checked as `$convert:checked:UInt8(x)`).
pub const CONVERT_BUILTIN_PREFIX: &str = "$convert:";
/// Prefix of the builtin callee of an explicit integer arithmetic method
/// (`x.wrapping_add(y)` is checked as `$arith:wrapping_add:Int(x, y)`).
pub const ARITH_BUILTIN_PREFIX: &str = "$arith:";

/// Builtin callees of range expressions: `a..b` is `$range(a, b)`, `a..=b`
/// is `$range_inclusive(a, b)`, `a..` is `$range_from(a)`, `..b` is
/// `$range_to(b)`, `..=b` is `$range_to_inclusive(b)` and `..` is
/// `$range_full()`. The open forms are slice indexes only.
pub const RANGE_BUILTIN: &str = "$range";
pub const RANGE_INCLUSIVE_BUILTIN: &str = "$range_inclusive";
pub const RANGE_FROM_BUILTIN: &str = "$range_from";
pub const RANGE_TO_BUILTIN: &str = "$range_to";
pub const RANGE_TO_INCLUSIVE_BUILTIN: &str = "$range_to_inclusive";
pub const RANGE_FULL_BUILTIN: &str = "$range_full";

/// Builtin callee of the counter step of `for x in a..b` (and `a..=b`): the
/// parser's desugaring advances the hidden counter with
/// `cur = $for_range_step(cur)`. It is the next value of an integer or
/// `Char` (a `Char` skips the surrogate gap, `'\u{D7FF}'` to `'\u{E000}'`),
/// and runs only while `cur` is below the range's end, so it never passes the
/// type's maximum.
pub const FOR_RANGE_STEP_BUILTIN: &str = "$for_range_step";

/// The callee that gives a function with a `decreases` clause the measure that its
/// caller handed over, or -1. Only `contracts::measures` writes it, after the checks.
pub const OUTER_MEASURE_BUILTIN: &str = "$outer_measure";

/// Builtin callee of the discard in `for _ in items` over an iterator: the
/// parser's desugaring binds each item to a hidden name and calls
/// `$for_discard_item(item, iter)` before the body, with the iterator state
/// that `next` returned. It cleans up an item that needs it (a `Drop` impl or
/// a resource handle), unless the iterator may still hold the item.
pub const FOR_DISCARD_ITEM_BUILTIN: &str = "$for_discard_item";

/// The name `let _ = expr;` and `for _ in items` record for their binding.
/// It is a token of its own, never an identifier, so no expression can refer
/// to it.
pub const DISCARD_BINDING: &str = "_";

/// Builtin callee the checker wraps around a non-String interpolation
/// argument (`f"{n}"` with an `Int`): it renders the value as text.
pub const DISPLAY_BUILTIN: &str = "$display";

/// The literal texts of `template`, the template of a `TemplateLiteral`: the
/// text before each of its placeholders `{0}`, `{1}`, .. and the text after
/// the last one. A literal brace is doubled in a template, as in the source,
/// so `{{0}}` is the text `{0}` and not a placeholder.
pub fn template_texts(template: &str) -> Vec<String> {
    let mut texts = vec![String::new()];
    let mut rest = template;
    while let Some(ch) = rest.chars().next() {
        rest = &rest[ch.len_utf8()..];
        let is_brace = matches!(ch, '{' | '}');
        if is_brace && rest.starts_with(ch) {
            rest = &rest[1..];
        } else if ch == '{' {
            rest = rest.split_once('}').map_or("", |(_, after)| after);
            texts.push(String::new());
            continue;
        }
        if let Some(text) = texts.last_mut() {
            text.push(ch);
        }
    }
    texts
}

/// `text` with its braces doubled, for a template.
pub fn escape_template_text(text: &str) -> String {
    text.replace('{', "{{").replace('}', "}}")
}

/// Builtin callee that template lowering (`src/template_lowering.rs`) puts in
/// place of an interpolated template literal: `f"a {x} b {y}"` becomes
/// `$template_format("a {0} b {1}", x, y)`. Code generation formats it
/// directly, so it needs no std module (`std.string`, `std.vec`) to be loaded.
pub const TEMPLATE_FORMAT_BUILTIN: &str = "$template_format";

/// Builtin callee of an index expression: `base[index]` parses as
/// `$index(base, index)`.
pub const INDEX_BUILTIN: &str = "$index";
/// Builtin callee of a list literal: `[a, b]` parses as `$vec_literal(a, b)`.
pub const VEC_LITERAL_BUILTIN: &str = "$vec_literal";
/// Builtin the checker uses on the failing arm of a rewritten index
/// expression; it panics with `index_out_of_bounds`.
pub const INDEX_PANIC_BUILTIN: &str = "$index_panic";
/// The hidden name of the value in the other arm.
pub const INDEX_VALUE_BINDING: &str = "$index_value";

/// Name of the hidden payload struct of the struct-like variant
/// `Enum::Variant { .. }`.
pub fn struct_variant_payload_name(enum_name: &str, variant_name: &str) -> String {
    format!("{enum_name}__{variant_name}")
}

/// Hidden catch-all binding that marks the `else` arm of a desugared
/// `if let P = e { .. } else { .. }` (`match e { P => .., _$if_let_else => .. }`).
/// Names starting with `_$` cannot be written in source.
pub const IF_LET_ELSE_BINDING: &str = "_$if_let_else";
/// Hidden catch-all binding of the `break` arm in a desugared
/// `while let P = e { .. }` (`loop { match e { P => .., _$while_let_end => break } }`).
pub const WHILE_LET_END_BINDING: &str = "_$while_let_end";
/// Hidden catch-all binding of the diverging arm in a desugared
/// `let P = e else { .. };`.
pub const LET_ELSE_BINDING: &str = "_$let_else";
/// Prefix of the temporary that holds the bindings of a `let P = e;` or
/// `let P = e else { .. };` with more than one binding.
pub const LET_ELSE_TMP_PREFIX: &str = "_$let_else_value_";
/// Name in the matched value `{ let _$let_whole: T = e; _$let_whole }` of a
/// `let P: T = e;` that is a `match`. The block takes the whole value over, so the parts
/// that `P` leaves out end with the statement, as in each `let` that takes a value apart.
pub const LET_WHOLE_BINDING: &str = "_$let_whole";

/// Whether `expr` is the matched value `{ let _$let_whole = e; _$let_whole }`.
pub fn is_whole_value_of_let(expr: &crate::ir::Expr) -> bool {
    matches!(&expr.kind, crate::ir::ExprKind::Block { block }
        if matches!(block.stmts.as_slice(), [crate::ir::Stmt::Let { name, .. }]
            if name == LET_WHOLE_BINDING))
}

/// Whether a `match` is a desugared `let P = e;` without `else`: `match e { P => .. }`,
/// where `P` has to match each value (`E1110`). Its one arm has the place of the whole
/// statement. An arm that a program writes ends before its `match`.
pub fn is_let_match(whole: Span, arms: impl IntoIterator<Item = Span>) -> bool {
    arms.into_iter().eq([whole])
}

/// The pattern `P` of a desugared `let P = e;` or `let P = e else { .. };` with a
/// variant or a tuple struct in it, when `value` is the `match` for it.
pub fn let_match_pattern(value: &Expr) -> Option<&Pattern> {
    let ExprKind::Match { arms, .. } = &value.kind else {
        return None;
    };
    let has_else = arms
        .iter()
        .any(|arm| matches!(&arm.pattern.kind, PatternKind::Var(name) if name == LET_ELSE_BINDING));
    (has_else || is_let_match(value.span, arms.iter().map(|arm| arm.span)))
        .then(|| &arms[0].pattern)
}

/// Whether `value` reads a name of such a pattern: `let x = _$let_else_value_1.0;`.
pub fn is_part_of_let_match(value: &Expr) -> bool {
    matches!(&value.kind, ExprKind::FieldAccess { base, .. }
        if matches!(&base.kind, ExprKind::Var(name) if name.starts_with(LET_ELSE_TMP_PREFIX)))
}

/// Prefix of the name for `old(e)` in an `ensures` clause. The parser writes
/// `{ let _$old_12 = e; _$old_12 }` for it, so the clause has a value there for
/// everything that reads it; `contracts::old` knows when it is worked out.
pub const OLD_VALUE_PREFIX: &str = "_$old_";

/// `e` when `expr` is `old(e)`.
pub fn old_value(expr: &Expr) -> Option<&Expr> {
    let ExprKind::Block { block } = &expr.kind else {
        return None;
    };
    match block.stmts.first() {
        Some(Stmt::Let { name, expr, .. }) if name.starts_with(OLD_VALUE_PREFIX) => Some(expr),
        _ => None,
    }
}

/// The field of the value a `Box` holds: `*b` is the field access `b.*`, so
/// everything that follows field paths follows `*` as well.
pub const DEREF_FIELD: &str = "*";

/// The field of the value behind a reference. The driver writes it into the
/// program for each `*r` and for each automatic dereference (`r.x` is the
/// field `x` of it), from the types that the checker found.
pub const REFERENCE_FIELD: &str = "*&";

/// The step from a `Vec` to an element in the path of a place. It stands for
/// every element: the ownership pass does not know the numbers.
pub const ELEMENT_STEP: &str = "[]";

/// Whether `field` stands for `*`: the value in a `Box` or behind a reference.
pub fn is_dereference(field: &str) -> bool {
    field == DEREF_FIELD || field == REFERENCE_FIELD
}

/// The part of a place that is copied when any part of `path` changes: all that
/// the first `Box` on the way holds, or the first `Vec` when the path goes on to
/// an element. Several values can share the content of a box or the elements of
/// a vector, and a change first makes a copy of its own. Whatever still has an
/// address in there would then see the content of another value.
pub fn copied_storage(path: &[String]) -> Option<&[String]> {
    let is_shared = |step: &String| step == DEREF_FIELD || step == ELEMENT_STEP;
    let step = path.iter().position(is_shared)?;
    match path[step] == ELEMENT_STEP {
        true => Some(&path[..step]),
        false => Some(&path[..=step]),
    }
}

/// The only field that the declaration of `Box` in `std.box` has: the address
/// of the block with the value. It tells that `Box` from one of the program.
pub const BOX_CELL_FIELD: &str = "aic_box_cell";

/// The text of a field access. `base` is the text of the base expression;
/// `prefix` tells whether it starts with a prefix operator.
pub fn render_field_access(base: &str, prefix: bool, field: &str) -> String {
    if field == ELEMENT_STEP {
        return match prefix {
            true => format!("({base})[index]"),
            false => format!("{base}[index]"),
        };
    }
    match (is_dereference(field), prefix) {
        (true, _) => format!("*{base}"),
        (false, true) => format!("({base}).{field}"),
        (false, false) => format!("{base}.{field}"),
    }
}

/// The text of the place that `steps` leads to from `root`: `(*b).next` for
/// `b` and the steps `*` and `next`. A field of the value behind a reference
/// is written without `*`.
pub fn render_place<'a>(root: &str, steps: impl IntoIterator<Item = &'a String>) -> String {
    let mut prefix = false;
    let mut steps = steps.into_iter().peekable();
    let mut place = root.to_string();
    while let Some(step) = steps.next() {
        let is_automatic =
            step == REFERENCE_FIELD && steps.peek().is_some_and(|next| *next != DEREF_FIELD);
        if !is_automatic {
            place = render_field_access(&place, prefix, step);
            prefix = is_dereference(step);
        }
    }
    place
}

/// The index expressions of an assignment place, in source order.
pub fn place_index_exprs(path: &[PlaceProjection]) -> impl Iterator<Item = &Expr> {
    path.iter().filter_map(|projection| match projection {
        PlaceProjection::Index { index, .. } => Some(index),
        PlaceProjection::Field { .. } => None,
    })
}

/// One step from a binding to the place an assignment writes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PlaceProjection {
    /// A struct field, a tuple element when the name is a decimal index, or
    /// the value a `Box` holds (`DEREF_FIELD`).
    Field { name: String, span: Span },
    /// A `Vec` element.
    Index { index: Expr, span: Span },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Stmt {
    Let {
        name: String,
        #[serde(default)]
        mutable: bool,
        ty: Option<TypeExpr>,
        /// The pattern of a destructuring `let`, on the `let` of its first
        /// temporary. Only the checker reads it: each name that the pattern
        /// binds has a `let` of its own after this one.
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
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ExprKind {
    /// Integer literal: its exact magnitude as written (a `-` before it is
    /// a separate `Unary` negation) and, when the literal has a type suffix
    /// such as `65u8`, the suffix metadata.
    Int(
        #[serde(with = "int_literal_value_serde")] u128,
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
        /// Explicit generic arguments: `f::[Int](x)`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        type_args: Vec<TypeExpr>,
        /// `Stack::SIZE::[Int]`: without parentheses, because it names a constant.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        is_path: bool,
    },
    /// `|x: Int| -> Int { .. }`, `|x| { .. }` or `|x| x + 1`; without
    /// `-> T` the checker infers the return type from the body.
    Closure {
        params: Vec<ClosureParam>,
        ret_type: Option<TypeExpr>,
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
    /// `return` in expression position (match arms, branch tails). It never
    /// produces a value: control leaves the enclosing function.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Ushr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

impl BinOp {
    /// `==`, `!=`, `<`, `<=`, `>` and `>=`.
    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        )
    }

    /// `<<`, `>>` and `>>>`.
    pub fn is_shift(self) -> bool {
        matches!(self, BinOp::Shl | BinOp::Shr | BinOp::Ushr)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnaryOp {
    Neg,
    Not,
    BitNot,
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
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructPatternField {
    pub name: String,
    pub pattern: Pattern,
}

/// A bound of a range pattern.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RangeBound {
    Int(IntPatternValue),
    Char(char),
    /// The name or the path of a constant. The checker puts its value here.
    Const {
        name: String,
        span: Span,
    },
}

impl RangeBound {
    /// Source form: `-3`, `'a'`, `LIMIT`.
    pub fn render(&self) -> String {
        match self {
            RangeBound::Int(value) => value.to_string(),
            RangeBound::Char(value) => format!("{value:?}"),
            RangeBound::Const { name, .. } => name.clone(),
        }
    }
}

/// Source form of a range pattern: `1..=9`, `0..10`, `5..`, `..=-1`.
pub fn render_range_pattern(
    start: Option<&RangeBound>,
    end: Option<&RangeBound>,
    inclusive: bool,
) -> String {
    format!(
        "{}{}{}",
        start.map(RangeBound::render).unwrap_or_default(),
        if inclusive { "..=" } else { ".." },
        end.map(RangeBound::render).unwrap_or_default()
    )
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

impl Expr {
    pub fn var(name: impl Into<String>, span: Span) -> Self {
        Self {
            kind: ExprKind::Var(name.into()),
            span,
        }
    }

    pub fn bool(value: bool, span: Span) -> Self {
        Self {
            kind: ExprKind::Bool(value),
            span,
        }
    }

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
}

impl Pattern {
    pub fn int_literal_metadata(&self) -> Option<IntLiteralMetadata> {
        match &self.kind {
            PatternKind::Int(_, meta) => meta.as_deref().cloned(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_pattern_values_order_and_convert_exactly() {
        let u128_max = IntPatternValue::new(false, u128::MAX);
        let i128_min = IntPatternValue::new(true, 1u128 << 127);
        let i64_min = IntPatternValue::from_i64(i64::MIN);
        let u64_max = IntPatternValue::new(false, u128::from(u64::MAX));
        let mut values = vec![
            u128_max,
            IntPatternValue::from_i64(0),
            i64_min,
            u64_max,
            i128_min,
        ];
        values.sort();
        assert_eq!(
            values,
            vec![
                i128_min,
                i64_min,
                IntPatternValue::from_i64(0),
                u64_max,
                u128_max
            ]
        );
        assert_eq!(IntPatternValue::new(true, 0), IntPatternValue::from_i64(0));
        assert_eq!(i64_min.to_i128(), Some(i128::from(i64::MIN)));
        assert_eq!(i128_min.to_i128(), Some(i128::MIN));
        assert_eq!(u128_max.to_i128(), None);
        assert_eq!(u128_max.to_i128_wrapping(), -1);
        assert_eq!(IntPatternValue::new(true, u128::MAX).to_i128(), None);
        assert_eq!(i64_min.to_string(), "-9223372036854775808");
        assert_eq!(
            "-170141183460469231731687303715884105728".parse::<IntPatternValue>(),
            Ok(i128_min)
        );
        assert!("12x".parse::<IntPatternValue>().is_err());
    }

    #[test]
    fn literal_values_serialize_as_numbers_or_exact_strings() {
        // Values that fit a JSON reader's `i64`/`u64` stay numbers, so IR
        // from programs without wide literals is unchanged; wider values
        // are decimal strings and survive `serde_json::Value`.
        let patterns = vec![
            PatternKind::Int(IntPatternValue::from_i64(-7), None),
            PatternKind::Int(IntPatternValue::new(false, u128::from(u64::MAX)), None),
            PatternKind::Int(IntPatternValue::new(true, 1u128 << 127), None),
        ];
        let json = serde_json::to_string(&patterns).expect("serialize");
        assert_eq!(
            json,
            r#"[{"Int":[-7,null]},{"Int":["18446744073709551615",null]},{"Int":["-170141183460469231731687303715884105728",null]}]"#
        );
        let value = serde_json::to_value(&patterns).expect("to value");
        let back: Vec<PatternKind> = serde_json::from_value(value).expect("from value");
        for (before, after) in patterns.iter().zip(&back) {
            match (before, after) {
                (PatternKind::Int(a, _), PatternKind::Int(b, _)) => assert_eq!(a, b),
                other => panic!("unexpected {other:?}"),
            }
        }

        let exprs = vec![
            ExprKind::Int(7, None),
            ExprKind::Int(u128::from(u64::MAX), None),
            ExprKind::Int(u128::MAX, None),
        ];
        let json = serde_json::to_string(&exprs).expect("serialize");
        assert_eq!(
            json,
            r#"[{"Int":[7,null]},{"Int":[18446744073709551615,null]},{"Int":["340282366920938463463374607431768211455",null]}]"#
        );
        let value = serde_json::to_value(&exprs).expect("to value");
        let back: Vec<ExprKind> = serde_json::from_value(value).expect("from value");
        let values = back
            .iter()
            .map(|kind| match kind {
                ExprKind::Int(value, _) => *value,
                other => panic!("unexpected {other:?}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(values, vec![7, u128::from(u64::MAX), u128::MAX]);
        assert!(serde_json::from_str::<ExprKind>(r#"{"Int":[-1,null]}"#).is_err());
    }
}
