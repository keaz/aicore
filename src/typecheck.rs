use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use crate::ast::{
    decode_internal_const, decode_internal_type_alias, is_dereference, BinOp, Visibility,
    DEREF_FIELD, DISCARD_BINDING,
};
use crate::core_traits::{CoreImpls, CoreTrait};
use crate::diagnostics::{Diagnostic, DiagnosticSpan, SuggestedFix};
use crate::ir;
use crate::match_usefulness;
use crate::resolver::{EnumInfo, FunctionInfo, Resolution, StructInfo, TraitInfo};
use crate::std_policy::find_deprecated_api;

const TUPLE_INTERNAL_NAME: &str = "Tuple";

mod core_traits;
mod map_elements;
mod mutability;
mod references;
mod trait_methods;
pub(crate) use core_traits::impl_type_key;
pub use trait_methods::MethodImpls;
/// Type of expressions that never produce a value: `return`, `break`,
/// `continue`, `panic(...)`, and blocks that end in one of them. It is
/// compatible with every type, so a diverging branch never constrains the
/// type of the other branch.
const NEVER_TYPE: &str = "!";

/// Types of most expressions; no analysis after the type check needs them.
/// The name of a common type without parts; `None` for every other type.
fn plain_type_name(ty: &str) -> Option<&'static str> {
    ["Int", "Bool", "String", "()", "Char", "Float64"]
        .into_iter()
        .find(|name| *name == ty)
}

/// Builtin that panics with its message and never returns (`! effects { panic }`).
pub(crate) const UNREACHABLE_BUILTIN: &str = "unreachable";
/// Codes of non-exhaustive `match` diagnostics.
const MATCH_EXHAUSTIVENESS_CODES: &[&str] = &["E1246", "E1247", "E1248", "E1249", "E1290"];
const FIXED_WIDTH_INTEGER_PRIMITIVES: [&str; 13] = [
    "Int8", "Int16", "Int32", "Int64", "Int128", "UInt8", "UInt16", "UInt32", "UInt64", "UInt128",
    "ISize", "USize", "UInt",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IntegerKind {
    Int,
    ISize,
    USize,
    Fixed { signed: bool, bits: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FloatKind {
    F32,
    F64,
}

#[derive(Debug, Clone)]
struct PendingCompileTimeValue {
    item_index: usize,
    context: String,
    expr: ir::Expr,
    slot_ty: String,
}

#[derive(Debug, Default)]
struct CompileTimeEvals {
    consts: BTreeMap<String, PendingCompileTimeValue>,
    /// Constants whose declaration already has errors; references to them
    /// are not evaluated again.
    blocked_consts: BTreeSet<String>,
    field_defaults: Vec<PendingCompileTimeValue>,
    values: BTreeMap<String, Option<crate::const_eval::ConstValue>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IntegerLiteralValue {
    NonNegative(u128),
    NegativeMagnitude(u128),
}

#[derive(Debug, Clone, Default)]
pub struct TypecheckOutput {
    pub diagnostics: Vec<Diagnostic>,
    pub function_effect_usage: BTreeMap<String, BTreeSet<String>>,
    pub function_effect_reasons: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    pub generic_instantiations: Vec<ir::GenericInstantiation>,
    pub call_graph: BTreeMap<String, Vec<String>>,
    /// Uses of functions that `call_graph` leaves out, see [`IndirectUse`].
    pub indirect_uses: BTreeSet<IndirectUse>,
    pub holes: Vec<TypedHole>,
    pub let_binding_types: BTreeMap<ir::SymbolId, String>,
    /// Unannotated `let` bindings whose type only a later use fixed
    /// (`let v = vec.new_vec(); vec.push(v, 1)`). Their entry in
    /// `let_binding_types` is that type, and the driver writes it into the
    /// binding so code generation lowers the initializer as that type.
    pub let_types_from_later_use: BTreeSet<ir::SymbolId>,
    pub call_arg_orders: BTreeMap<ir::NodeId, Vec<usize>>,
    pub call_symbols: BTreeMap<ir::NodeId, ir::SymbolId>,
    /// See `ir::Program::value_symbols`.
    pub value_symbols: BTreeMap<ir::NodeId, ir::SymbolId>,
    pub call_target_modules: BTreeMap<ir::NodeId, Vec<String>>,
    /// Final types of call arguments whose generic instantiation was only
    /// fixed by the enclosing call (see `ir::Program::expr_type_hints`).
    pub expr_type_hints: BTreeMap<ir::NodeId, String>,
    /// See `ir::Program::call_type_args`.
    pub call_type_args: BTreeMap<ir::NodeId, ir::CallTypeArgs>,
    /// The methods that implement core traits.
    pub core_impls: CoreImpls,
    /// See `ir::Program::trait_method_impls`.
    pub trait_method_impls: ir::TraitMethodImpls,
    /// Inferred types of `_` holes in signatures and struct fields.
    pub hole_types: TypedHoleTypes,
    /// Variant expressions to canonicalize before codegen, by node: a bare
    /// or qualified unit variant value (`Red`, `Color::Red`, `None`) becomes
    /// a zero-argument constructor call with this callee name, and a
    /// qualified builtin constructor call (`Option::Some(x)`) is renamed.
    pub variant_callees: BTreeMap<ir::NodeId, String>,
    /// Struct-like variant constructions (`Shape::Move { x: 1, y: 2 }`), by
    /// node: they become `Shape::Move(Shape__Move { x: 1, y: 2 })`.
    pub variant_struct_inits: BTreeMap<ir::NodeId, VariantStructInit>,
    /// Struct-like variant patterns (`Move { x, .. }`), by pattern node,
    /// with their rewritten form `Move(Shape__Move { x, .. })`.
    pub pattern_rewrites: BTreeMap<ir::NodeId, ir::Pattern>,
    /// Expressions the checker type-checked in an equivalent std form, by
    /// node: index expressions (`v[i]`), list literals (`[a, b]`) and
    /// std method calls (`v.len()`). The driver substitutes them before
    /// codegen; their nodes are the ones the checker recorded.
    pub expr_rewrites: BTreeMap<ir::NodeId, ir::Expr>,
    /// The expressions whose value is a reference where the code around them
    /// uses the value behind it (`p.x`, `v.len()`), with the node of the
    /// dereference that the driver puts around each.
    pub dereferences: BTreeMap<ir::NodeId, ir::NodeId>,
    /// The nodes of the values that an assignment writes through a reference
    /// (`*r = v`, `r.x = v`).
    pub reference_assignments: BTreeSet<ir::NodeId>,
    /// The index expressions `v[i]` that read an element of a `Vec`.
    pub vec_elements: BTreeSet<ir::NodeId>,
    /// The calls of `&mut self` methods.
    pub mutable_receiver_calls: BTreeMap<ir::NodeId, MutableReceiverCall>,
    /// Parameter and return types of every closure, by closure node,
    /// including the ones inferred from context or from the body. The
    /// driver writes them into closures that omit them.
    pub closure_signatures: BTreeMap<ir::NodeId, ClosureSignature>,
    /// The type of every expression that is not a plain scalar or string, for
    /// the ownership analysis (`crate::ownership`).
    pub expr_types: BTreeMap<ir::NodeId, String>,
    /// The types that `expr_types` leaves out, in the order of checking. There
    /// are many of them, and only a share report needs them.
    pub plain_expr_types: Vec<(ir::NodeId, &'static str)>,
    /// Type aliases by name: their type parameters and their target.
    pub type_aliases: BTreeMap<String, (Vec<String>, String)>,
}

/// A use of a function that is not a plain call in the body of a function.
/// The names are written like the keys of `TypecheckOutput::call_graph`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct IndirectUse {
    /// The function with the use, or `Type::invariant`: the invariant of a
    /// struct is used by the functions that build or change such a struct.
    pub caller: String,
    pub callee: String,
    pub kind: IndirectUseKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum IndirectUseKind {
    /// The caller runs it without calling it in its body: a contract calls it,
    /// a struct with an invariant is written, or a generic function compares
    /// or shows values with it.
    Implicit,
    /// The name is used as a value, so that other code can call it.
    Value,
    /// A call through a bound or a `dyn` value. The callee is `Trait::method`.
    TraitMethod,
}

/// The checked types of a closure.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClosureSignature {
    pub params: Vec<String>,
    pub ret: String,
}

/// How to rewrite a struct-like variant construction.
#[derive(Debug, Clone)]
pub struct VariantStructInit {
    /// Constructor callee, `Enum::Variant`.
    pub callee: String,
    /// Hidden payload struct, `Enum__Variant`.
    pub payload_struct: String,
    /// Node of the payload struct literal.
    pub payload_node: ir::NodeId,
}

/// Types the checker inferred for `_` holes in function signatures and
/// struct fields. The driver writes them into the IR so code generation
/// sees concrete types. Holes that stay uninferable are E1296 errors.
#[derive(Debug, Clone, Default)]
pub struct TypedHoleTypes {
    pub fn_params: BTreeMap<(ir::SymbolId, usize), String>,
    pub fn_returns: BTreeMap<ir::SymbolId, String>,
    pub struct_fields: BTreeMap<(String, String), String>,
}

#[derive(Debug, Clone)]
pub struct TypedHole {
    pub file: String,
    pub span: crate::span::Span,
    pub inferred: String,
    pub context: String,
}

#[derive(Debug, Clone)]
struct GenericCallSite {
    caller: Option<String>,
    caller_type_params: BTreeSet<String>,
    callee: String,
    bindings: BTreeMap<String, String>,
    file: String,
    span: crate::span::Span,
}

/// A generic call whose type nothing fixed so far. See
/// [`Typechecker::report_open_calls`].
#[derive(Debug, Clone)]
struct OpenCall {
    code: &'static str,
    file: String,
    span: crate::span::Span,
    message: String,
    help: String,
}

#[derive(Debug, Clone)]
struct DeferredHole {
    file: String,
    span: crate::span::Span,
    context: String,
}

fn same_typed_hole(left: &TypedHole, right: &TypedHole) -> bool {
    left.file == right.file
        && left.span == right.span
        && left.context == right.context
        && left.inferred == right.inferred
}

/// An unannotated `let` whose initializer type still has holes
/// (`let v = vec.new_vec();`). A later use in its block, or in an `if`,
/// loop or `{ }` body inside it, can fix the type (`vec.push(v, 1)`). When
/// the binding's scope ends,
/// `finish_pending_let` checks the initializer again with that type, as if
/// it were the binding's annotation.
struct PendingLet<'b> {
    symbol: ir::SymbolId,
    name: String,
    span: crate::span::Span,
    expr: &'b ir::Expr,
    /// Names this `let` and the later `let`s of its block bind, with the
    /// binding each name had at this `let` (`None` when it had none). The
    /// initializer is checked again with these bindings.
    hidden: BTreeMap<String, Option<String>>,
    /// What the first check of the initializer reported. Checking it again
    /// with the fixed type replaces these; an initializer that reported an
    /// error is not checked again.
    init_diagnostics: Vec<Diagnostic>,
    init_holes: Vec<TypedHole>,
    /// Whether the initializer has a value whose own error is reported
    /// already. The type of this binding has a hole because of it.
    has_failed_value: bool,
}

impl PendingLet<'_> {
    /// Whether the first check of the initializer reported an error.
    fn initializer_failed(&self) -> bool {
        self.init_diagnostics.iter().any(is_error)
    }
}

fn is_error(diagnostic: &Diagnostic) -> bool {
    matches!(diagnostic.severity, crate::diagnostics::Severity::Error)
}

/// Checks one program on its own: its types, and the ownership of its
/// resource handles. The driver runs the two steps separately, because it
/// needs the program that the ownership analysis reads.
pub fn check(program: &ir::Program, resolution: &Resolution, file: &str) -> TypecheckOutput {
    let mut output = check_with_context(program, resolution, file, None, None);
    let mut checked = program.clone();
    crate::driver::apply_typecheck_output(&mut checked, &output);
    let found = crate::ownership::check(&mut checked, &output, file, None, None);
    output.diagnostics.extend(found);
    output
}

pub fn check_with_context(
    program: &ir::Program,
    resolution: &Resolution,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
) -> TypecheckOutput {
    let mut checker = Checker::new(program, resolution, file, item_modules, module_files);
    checker.run();
    checker.finish()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightParameter {
    pub name: String,
    pub ty: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightCallable {
    pub module: Option<String>,
    pub name: String,
    pub signature: String,
    pub parameters: Vec<PreflightParameter>,
    pub return_type: String,
    pub effects: Vec<String>,
    pub capabilities: Vec<String>,
    pub generics: Vec<String>,
    pub generic_bindings: BTreeMap<String, String>,
    pub is_async: bool,
    pub is_unsafe: bool,
    pub is_extern: bool,
    pub extern_abi: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightCallResult {
    pub callable: Option<PreflightCallable>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightTypeResult {
    pub normalized_type: Option<String>,
    /// The modules that can write the type.
    pub modules: Vec<String>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn validate_call_fast(
    program: &ir::Program,
    resolution: &Resolution,
    file: &str,
    target: &str,
    arg_types: &[String],
) -> PreflightCallResult {
    let mut checker = Checker::new(program, resolution, file, None, None);
    checker.preflight_validate_call(target, arg_types)
}

/// Checks `ty` as if each of `modules` wrote it. When none of them can, the
/// result is that of the module with the fewest errors, the first one on a tie.
pub fn validate_type_fast(
    program: &ir::Program,
    resolution: &Resolution,
    file: &str,
    item_modules: &[Option<Vec<String>>],
    modules: &[String],
    ty: &str,
) -> PreflightTypeResult {
    let mut checker = Checker::new(program, resolution, file, Some(item_modules), None);
    let mut best: Option<PreflightTypeResult> = None;
    for module in modules {
        checker.current_module = Some(module.clone());
        let mut result = checker.preflight_validate_type(ty);
        if result.normalized_type.is_some() {
            result.modules.push(module.clone());
        }
        match &mut best {
            Some(best) if best.normalized_type.is_some() => {
                // The same name can mean another type there.
                if best.normalized_type == result.normalized_type {
                    best.modules.extend(result.modules);
                }
            }
            Some(best) if best.diagnostics.len() <= result.diagnostics.len() => {}
            _ => best = Some(result),
        }
    }
    best.unwrap_or_else(|| checker.preflight_validate_type(ty))
}

/// A method found on a trait that bounds a type parameter of the current
/// function (`y.show()` for `fn s[X: Show](y: X)`).
#[derive(Debug, Clone)]
struct TraitBoundMethod {
    trait_name: String,
    method: FunctionInfo,
    /// `Self` and a one-parameter trait's own parameter, both bound to the
    /// receiver type whatever the trait and the function call their
    /// parameters.
    bindings: BTreeMap<String, String>,
    /// All of the trait's parameters, which the caller substitutes in the
    /// method's signature. A trait with another number of parameters cannot
    /// be a bound (`E1259`); its parameters stay unbound and read as holes,
    /// not as names.
    trait_generics: Vec<String>,
}

/// A call of a `&mut self` method.
#[derive(Debug, Clone)]
pub struct MutableReceiverCall {
    method: String,
    /// `value.method(...)`: the receiver is the callee's base. Otherwise
    /// (`Type::method(value, ...)`) it is the first argument.
    method_syntax: bool,
}

impl MutableReceiverCall {
    pub fn receiver<'e>(&self, callee: &'e ir::Expr, args: &'e [ir::Expr]) -> Option<&'e ir::Expr> {
        if self.method_syntax {
            match &callee.kind {
                ir::ExprKind::FieldAccess { base, .. } => Some(base),
                _ => None,
            }
        } else {
            args.first()
        }
    }
}

/// Name prefix of the hidden iterator binding of `for x in items` (see
/// `Parser::desugar_for_iter`).
const FOR_ITER_BINDING_PREFIX: &str = "aic_for_iter_";

/// How `for x in r` steps through a `Range` value `r`.
enum RangeIteration {
    /// `Range[Int]`, or an element type that is not known yet: std's
    /// `Iterator` impl for `Range[Int]` (`Range::next`).
    Std,
    /// Any other integer type, or `Char`: the compiler steps the range
    /// (`aic_for_next_iter` builds the `IterStep[E, Range[E]]`). Holds `E`.
    Native(String),
    /// An element type that cannot be counted (`Float`, `String`, ...).
    NotIterable(String),
}

/// The catch-all arm the parser adds when it desugars `if let`, `while let`
/// or `let ... else` into a `match`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DesugaredArm {
    IfLetElse,
    WhileLetEnd,
    LetElse,
}

fn desugared_arm_kind(pattern: &ir::Pattern) -> Option<DesugaredArm> {
    let ir::PatternKind::Var(name) = &pattern.kind else {
        return None;
    };
    match name.as_str() {
        crate::ast::IF_LET_ELSE_BINDING => Some(DesugaredArm::IfLetElse),
        crate::ast::WHILE_LET_END_BINDING => Some(DesugaredArm::WhileLetEnd),
        crate::ast::LET_ELSE_BINDING => Some(DesugaredArm::LetElse),
        _ => None,
    }
}

/// See [`Checker::separated_types`].
fn separated_types(resolution: &Resolution) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut out: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let structs = resolution.module_struct_infos.keys();
    for (module, name) in structs.chain(resolution.module_enum_infos.keys()) {
        if let std::borrow::Cow::Owned(written) = crate::type_names::written(name) {
            let modules = out.entry(written).or_default();
            modules.insert(module.clone(), name.clone());
        }
    }
    out
}

/// Splits `Enum::Variant` into its enum and variant names.
fn split_variant_path(name: &str) -> Option<(&str, &str)> {
    let (enum_name, variant) = name.rsplit_once("::")?;
    (!enum_name.is_empty() && !variant.is_empty()).then_some((enum_name, variant))
}

/// `Option::Some`, `Option::None`, `Result::Ok` and `Result::Err` name the
/// builtin constructors `Some`, `None`, `Ok` and `Err`.
fn builtin_variant_constructor(name: &str) -> Option<&'static str> {
    match name {
        "Option::Some" => Some("Some"),
        "Option::None" => Some("None"),
        "Result::Ok" => Some("Ok"),
        "Result::Err" => Some("Err"),
        _ => None,
    }
}

fn projection_span(projection: &ir::PlaceProjection) -> crate::span::Span {
    match projection {
        ir::PlaceProjection::Field { span, .. } | ir::PlaceProjection::Index { span, .. } => *span,
    }
}

#[derive(Debug, Clone)]
struct FnSig {
    symbol: Option<ir::SymbolId>,
    is_async: bool,
    is_unsafe: bool,
    is_extern: bool,
    extern_abi: Option<String>,
    params: Vec<String>,
    param_names: Vec<String>,
    /// The first parameter is a `&mut self` receiver.
    mutable_receiver: bool,
    ret: String,
    effects: BTreeSet<String>,
    capabilities: BTreeSet<String>,
    generic_params: Vec<String>,
    generic_bounds: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone)]
struct AliasDef {
    generics: Vec<String>,
    target: String,
}

struct Checker<'a> {
    program: &'a ir::Program,
    resolution: &'a Resolution,
    entry_file: &'a str,
    file: &'a str,
    item_modules: Option<&'a [Option<Vec<String>>]>,
    module_files: Option<&'a BTreeMap<String, String>>,
    source: Option<String>,
    source_cache: BTreeMap<String, Option<String>>,
    diagnostics: Vec<Diagnostic>,
    types: BTreeMap<ir::TypeId, String>,
    functions: BTreeMap<String, FnSig>,
    module_functions: BTreeMap<(String, String), FnSig>,
    function_module_by_symbol: BTreeMap<ir::SymbolId, String>,
    /// Trait implemented by each trait-impl method, by the method's symbol.
    /// Calling such a method uses its trait.
    impl_method_traits: BTreeMap<ir::SymbolId, String>,
    generic_arity: BTreeMap<String, usize>,
    effect_usage: BTreeMap<String, BTreeSet<String>>,
    effect_reasons: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    call_graph: BTreeMap<String, Vec<CallEdge>>,
    indirect_uses: BTreeSet<IndirectUse>,
    function_spans: BTreeMap<String, FunctionSpanInfo>,
    current_function: Option<String>,
    /// The struct invariant that is checked now, as `Type::invariant`.
    current_invariant: Option<String>,
    /// Spans of non-exhaustive `match` diagnostics in the current function
    /// whose fix inserts `unreachable(..)` arms.
    pending_match_arm_fixes: Vec<crate::span::Span>,
    /// Those arms panic. For each match in a function that does not declare
    /// `panic`: the function key, file and span of the match diagnostic.
    /// `add_match_arm_effect_fixes` declares `panic` on the function and its
    /// callers.
    match_arm_panic_sites: Vec<(String, String, crate::span::Span)>,
    current_module: Option<String>,
    current_function_is_async: bool,
    current_function_is_unsafe: bool,
    /// Generic parameters of the function being checked: inside its body
    /// they are fixed types, so a closure may take them from context.
    current_function_generics: BTreeSet<String>,
    /// The trait whose default body the checked method inherits.
    inherited_from: Option<String>,
    current_function_ret_type: Option<String>,
    unsafe_depth: usize,
    // Set while checking a const initializer or field default; their
    // overflow is reported by the const evaluator (E1317), not E1320.
    in_compile_time_expr: bool,
    instantiation_seen: BTreeMap<String, PendingInstantiation>,
    mangled_keys: BTreeMap<String, String>,
    enforce_import_visibility: bool,
    type_aliases: BTreeMap<String, AliasDef>,
    /// Answers of `normalize_type`, which only depend on the aliases.
    normalized_types: RefCell<HashMap<String, String>>,
    // Generic parameters of the declaration being checked (function, struct,
    // enum, trait, alias). Names in this set are valid type references.
    type_params_in_scope: BTreeSet<String>,
    // The trait bounds of each name in `type_params_in_scope` (inline and
    // `where` bounds). A type parameter satisfies a bound when its own
    // bounds include that trait (#515).
    type_param_bounds_in_scope: BTreeMap<String, Vec<String>>,
    // Whether any struct or enum declares a bound on a generic parameter;
    // when none does, written types need no bound walk.
    has_bounded_type_decls: bool,
    /// The structs and enums with a name of their own (`type_names`), by the
    /// name in the source and the module.
    separated_types: BTreeMap<String, BTreeMap<String, String>>,
    // Struct/enum declarations (module, name) that contain themselves, with
    // the containment path for the E1294 message.
    infinite_types: BTreeMap<TypeKey, InfiniteType>,
    const_types: BTreeMap<String, String>,
    // Compile-time values to evaluate after every item is checked, so that
    // `aic check` reports what code generation's const evaluator would reject.
    compile_time_evals: CompileTimeEvals,
    current_item_index: usize,
    typed_holes: Vec<TypedHole>,
    let_binding_types: BTreeMap<ir::SymbolId, String>,
    let_types_from_later_use: BTreeSet<ir::SymbolId>,
    expr_types: BTreeMap<ir::NodeId, String>,
    plain_expr_types: Vec<(ir::NodeId, &'static str)>,
    fn_param_holes: BTreeMap<(String, usize), DeferredHole>,
    fn_param_inferred: BTreeMap<(String, usize), String>,
    fn_return_holes: BTreeMap<String, DeferredHole>,
    fn_return_inferred: BTreeMap<String, String>,
    struct_field_holes: BTreeMap<(String, String), DeferredHole>,
    struct_field_inferred: BTreeMap<(String, String), String>,
    hole_function_symbols: BTreeMap<String, ir::SymbolId>,
    /// Calls of `&mut self` methods, by call node. The borrow pass requires
    /// their receiver to be a mutable place.
    mutable_receiver_calls: BTreeMap<ir::NodeId, MutableReceiverCall>,
    /// The arguments of `panic.catch`.
    catch_bodies: BTreeSet<ir::NodeId>,
    /// See `TypecheckOutput::variant_callees`.
    variant_callees: BTreeMap<ir::NodeId, String>,
    /// See `TypecheckOutput::variant_struct_inits`.
    variant_struct_inits: BTreeMap<ir::NodeId, VariantStructInit>,
    /// See `TypecheckOutput::pattern_rewrites`.
    pattern_rewrites: BTreeMap<ir::NodeId, ir::Pattern>,
    /// See `TypecheckOutput::expr_rewrites`.
    expr_rewrites: BTreeMap<ir::NodeId, ir::Expr>,
    /// See `TypecheckOutput::dereferences`.
    dereferences: BTreeMap<ir::NodeId, ir::NodeId>,
    /// See `TypecheckOutput::reference_assignments`.
    reference_assignments: BTreeSet<ir::NodeId>,
    /// See `TypecheckOutput::vec_elements`.
    vec_elements: BTreeSet<ir::NodeId>,
    /// See `Checker::note_reference_argument`.
    reference_argument: Option<references::ReferenceArgument>,
    /// See `TypecheckOutput::closure_signatures`.
    closure_signatures: BTreeMap<ir::NodeId, ClosureSignature>,
    /// Node ids for expressions and patterns the checker synthesizes,
    /// counting down from `u32::MAX` so they never meet parsed nodes.
    next_synthetic_node: u32,
    // The core traits that each generic function needs for its type
    // parameters, and the generic calls that bind them; `finish` checks every
    // concrete binding (E1291).
    core_params: core_traits::CoreParams,
    core_impls: CoreImpls,
    /// The types with an `impl Drop`, as `impl_type_key` writes them.
    drop_targets: BTreeSet<String>,
    generic_call_sites: Vec<GenericCallSite>,
    current_param_positions: BTreeMap<String, usize>,
    call_arg_orders: BTreeMap<ir::NodeId, Vec<usize>>,
    call_symbols: BTreeMap<ir::NodeId, ir::SymbolId>,
    value_symbols: BTreeMap<ir::NodeId, ir::SymbolId>,
    /// The methods of all `impl` blocks, by name.
    impl_methods: BTreeMap<String, Vec<trait_methods::ImplMethod>>,
    /// The module and the name of the method that a method call runs, until the
    /// call is checked as a call of a function.
    chosen_methods: BTreeMap<ir::NodeId, (String, String)>,
    call_target_modules: BTreeMap<ir::NodeId, Vec<String>>,
    expr_type_hints: BTreeMap<ir::NodeId, String>,
    call_type_args: BTreeMap<ir::NodeId, ir::CallTypeArgs>,
    /// How many checked expressions have the type `<?>` because of an error
    /// that is reported already. An error that such a value causes says
    /// nothing new. Compare the counts before and after the check of a part
    /// to know whether the part has such a value.
    failed_values: usize,
    /// The generic calls without a complete type, by node.
    open_calls: BTreeMap<ir::NodeId, OpenCall>,
    /// Totality facts of every function and method, by symbol.
    total_fns: BTreeMap<ir::SymbolId, TotalFnFacts>,
    /// Names of functions and methods by symbol, for recursion messages.
    function_names_by_symbol: BTreeMap<ir::SymbolId, String>,
    /// Structs whose `invariant` is checked at run time on construction.
    invariant_structs: BTreeSet<String>,
    /// Set while the body of a `total fn` is checked.
    total: Option<TotalContext>,
    /// Calls between total functions, for the recursion check.
    total_call_edges: Vec<crate::totality::TotalCallEdge>,
}

/// What the checker knows about a function for `total` checks.
#[derive(Debug, Clone, Copy)]
struct TotalFnFacts {
    is_total: bool,
    /// Its `requires` stays a run-time check (see
    /// `contracts::requires_checked_at_runtime`).
    runtime_requires: bool,
}

/// State while the body of a `total fn` is checked (VERIFY-T2).
struct TotalContext {
    name: String,
    symbol: ir::SymbolId,
    /// Parameter ranges and divisor facts implied by the `requires` clause.
    range_facts: BTreeMap<String, crate::codegen::overflow_facts::Range>,
    divisor_facts: BTreeMap<String, crate::codegen::divisor_facts::DivisorFact>,
    /// Call nodes already accepted or reported.
    classified_calls: BTreeSet<ir::NodeId>,
    /// Nesting depth of closure bodies. A total function cannot call a
    /// closure, so code inside one is not checked for totality.
    closure_depth: usize,
}

#[derive(Default)]
struct ExprContext {
    effects_used: BTreeSet<String>,
    loop_stack: Vec<LoopContext>,
    /// Return type of the innermost enclosing function or closure. `None` in
    /// contract and constant expressions, where `return` is not allowed.
    fn_ret: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct LoopContext {
    break_ty: Option<String>,
    /// `'label` of a labeled loop, without the quote.
    label: Option<String>,
}

#[derive(Debug, Clone)]
struct VariantMatch {
    enum_name: String,
    module: String,
    generic_params: Vec<String>,
    enum_symbol: ir::SymbolId,
    payload: Option<String>,
}

#[derive(Debug, Clone)]
struct PendingInstantiation {
    kind: ir::GenericInstantiationKind,
    name: String,
    symbol: Option<ir::SymbolId>,
    type_args: Vec<String>,
    mangled: String,
}

#[derive(Debug, Clone)]
struct CallEdge {
    callee: String,
    file: String,
    span: crate::span::Span,
}

#[derive(Debug, Clone)]
struct EffectPath {
    nodes: Vec<String>,
    file: String,
    span: crate::span::Span,
}

#[derive(Debug, Clone)]
struct FunctionSpanInfo {
    file: String,
    function_span: crate::span::Span,
    body_span: crate::span::Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ResourceKind {
    Task,
    Sender,
    Receiver,
    IntChannel,
    IntMutex,
    IntRwLock,
    FileHandle,
    TcpHandle,
    UdpHandle,
    TlsStream,
    ProcessHandle,
    AsyncIntOp,
    AsyncStringOp,
}

impl ResourceKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Task => "Task",
            Self::Sender => "Sender",
            Self::Receiver => "Receiver",
            Self::IntChannel => "IntChannel",
            Self::IntMutex => "IntMutex",
            Self::IntRwLock => "IntRwLock",
            Self::FileHandle => "FileHandle",
            Self::TcpHandle => "TcpStream",
            Self::UdpHandle => "UdpSocket",
            Self::TlsStream => "TlsStream",
            Self::ProcessHandle => "ProcHandle",
            Self::AsyncIntOp => "AsyncIntOp",
            Self::AsyncStringOp => "AsyncStringOp",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ResourceState {
    closed_at: crate::span::Span,
    closed_by: &'static str,
}

type ResourceStateMap = BTreeMap<(String, ResourceKind), ResourceState>;
type ResourceBindingTypeMap = BTreeMap<String, String>;

#[derive(Debug, Clone, Copy)]
struct ResourceProtocolOp {
    kind: ResourceKind,
    terminal: bool,
    api: &'static str,
    first_param_base_type: &'static str,
    required_effect: &'static str,
}

/// Signedness and width of an integer type for range patterns
/// (`Int`, `ISize` and `USize` are 64-bit).
fn integer_signedness_bits(kind: IntegerKind) -> (bool, u32) {
    match kind {
        IntegerKind::Int | IntegerKind::ISize => (true, 64),
        IntegerKind::USize => (false, 64),
        IntegerKind::Fixed { signed, bits } => (signed, u32::from(bits)),
    }
}

/// Order-preserving `i128` encoding of an integer value for range
/// patterns: values are themselves, except `UInt128`, whose upper half
/// does not fit and is shifted by `2^127`.
fn encode_pattern_int(kind: IntegerKind, value: i128) -> i128 {
    match integer_signedness_bits(kind) {
        (false, 128) => value.wrapping_add(i128::MIN),
        _ => value,
    }
}

fn decode_pattern_int(kind: IntegerKind, value: i128) -> String {
    match integer_signedness_bits(kind) {
        (false, 128) => (value.wrapping_sub(i128::MIN) as u128).to_string(),
        _ => value.to_string(),
    }
}

/// The module and the name of a struct or enum declaration.
type TypeKey = (String, String);

/// The module and the name of the heap-allocated single value type.
const BOX_MODULE: &str = "std.box";
pub(crate) const BOX_TYPE: &str = "Box";

/// The parts of a struct or enum declaration (see `type_declarations`).
struct TypeDeclaration {
    generics: Vec<String>,
    /// Field or variant names with the types as text.
    parts: Vec<(String, String)>,
    is_enum: bool,
}

/// A type without a finite size (E1294).
#[derive(Clone)]
struct InfiniteType {
    /// The parts that lead from the type back to itself.
    path: String,
    /// The declaration of the last part with a `Box` in it.
    fix: String,
}

/// What a value of some type contains without a heap block in between.
#[derive(Default)]
struct InlineContents {
    params: BTreeSet<usize>,
    declarations: BTreeSet<TypeKey>,
}

fn resolve_declaration<'a>(
    module: &str,
    ty: &str,
    declarations: &'a BTreeMap<TypeKey, TypeDeclaration>,
) -> Option<&'a TypeKey> {
    let base = base_type_name(ty);
    let find = |module: &str, name: &str| {
        declarations
            .get_key_value(&(module.to_string(), name.to_string()))
            .map(|(key, _)| key)
    };
    if let Some((module, name)) = base.rsplit_once('.') {
        return find(module, name);
    }
    find(module, base).or_else(|| declarations.keys().find(|(_, name)| name == base))
}

/// The type parameters of `owner` and the declarations that a value of type
/// `ty`, written in the declaration `owner`, contains without indirection.
fn inline_contents(
    module: &str,
    ty: &str,
    owner: &TypeDeclaration,
    declarations: &BTreeMap<TypeKey, TypeDeclaration>,
    inline_params: &BTreeMap<&TypeKey, BTreeSet<usize>>,
) -> InlineContents {
    let mut out = InlineContents::default();
    let mut stack = vec![ty.to_string()];
    while let Some(current) = stack.pop() {
        if let Some(param) = owner.generics.iter().position(|param| *param == current) {
            out.params.insert(param);
            continue;
        }
        let args = extract_generic_args(&current).unwrap_or_default();
        match base_type_name(&current) {
            TUPLE_INTERNAL_NAME | "Option" | "Result" | "Ref" | "RefMut" | "Async" => {
                stack.extend(args);
                continue;
            }
            "Fn" => continue,
            _ => {}
        }
        if parse_dyn_trait_name(&current).is_some() {
            continue;
        }
        let Some(key) = resolve_declaration(module, &current, declarations) else {
            continue;
        };
        out.declarations.insert(key.clone());
        let inline = inline_params.get(key);
        stack.extend(
            args.into_iter()
                .enumerate()
                .filter(|(index, _)| inline.is_some_and(|inline| inline.contains(index)))
                .map(|(_, arg)| arg),
        );
    }
    out
}

/// A field or variant with its type as a declaration writes it.
fn part_text(part: &str, ty: &str, is_enum: bool) -> String {
    let text = crate::formatter::format_type_repr(ty);
    if !is_enum {
        format!("{part}: {text}")
    } else if base_type_name(ty) == TUPLE_INTERNAL_NAME {
        format!("{part}{text}")
    } else {
        format!("{part}({text})")
    }
}

/// The enum and the variant whose `V { .. }` fields the struct `key` holds.
fn variant_of_payload<'a>(
    key: &TypeKey,
    declarations: &'a BTreeMap<TypeKey, TypeDeclaration>,
) -> Option<(&'a str, &'a str)> {
    declarations
        .iter()
        .filter(|((module, _), declaration)| *module == key.0 && declaration.is_enum)
        .flat_map(|((_, owner), declaration)| {
            declaration
                .parts
                .iter()
                .map(move |(variant, _)| (owner.as_str(), variant.as_str()))
        })
        .find(|(owner, variant)| crate::ast::struct_variant_payload_name(owner, variant) == key.1)
}

/// `ty` with a `Box` around the types whose name is `target`.
fn box_named_type(ty: &str, target: &str) -> String {
    let base = base_type_name(ty);
    if base.rsplit('.').next() == Some(target) {
        return format!("{BOX_TYPE}[{ty}]");
    }
    match extract_generic_args(ty) {
        Some(args) => {
            let args = args
                .iter()
                .map(|arg| box_named_type(arg, target))
                .collect::<Vec<_>>();
            format!("{base}[{}]", args.join(", "))
        }
        None => ty.to_string(),
    }
}

impl match_usefulness::PatternTypes for Checker<'_> {
    fn int_domain(&self, ty: &str) -> Option<Vec<(i128, i128)>> {
        let ty = self.without_boxes(ty);
        if ty == "Char" {
            return Some(vec![(0, 0xD7FF), (0xE000, 0x10FFFF)]);
        }
        let kind = parse_integer_kind(&ty)?;
        let (signed, bits) = integer_signedness_bits(kind);
        Some(vec![match (signed, bits) {
            (_, 128) => (i128::MIN, i128::MAX),
            (true, bits) => (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1),
            (false, bits) => (0, (1i128 << bits) - 1),
        }])
    }

    fn render_int(&self, ty: &str, value: i128) -> String {
        let ty = self.without_boxes(ty);
        if ty == "Char" {
            return u32::try_from(value)
                .ok()
                .and_then(char::from_u32)
                .map(|ch| format!("{ch:?}"))
                .unwrap_or_else(|| value.to_string());
        }
        match parse_integer_kind(&ty) {
            Some(kind) => decode_pattern_int(kind, value),
            None => value.to_string(),
        }
    }

    fn constructors(&self, ty: &str) -> Option<Vec<match_usefulness::Ctor>> {
        use match_usefulness::Ctor;
        let ty = self.without_boxes(ty);
        if ty == "Bool" {
            return Some(vec![Ctor::Bool(false), Ctor::Bool(true)]);
        }
        if ty == "()" {
            return Some(vec![Ctor::Unit]);
        }
        if ty.starts_with("Option[") {
            return Some(vec![
                Ctor::Variant("None".to_string()),
                Ctor::Variant("Some".to_string()),
            ]);
        }
        if ty.starts_with("Result[") {
            return Some(vec![
                Ctor::Variant("Err".to_string()),
                Ctor::Variant("Ok".to_string()),
            ]);
        }
        if base_type_name(&ty) == TUPLE_INTERNAL_NAME {
            let arity = extract_generic_args(&ty)
                .map(|args| args.len())
                .unwrap_or(0);
            return Some(vec![Ctor::Tuple(arity)]);
        }
        if let Some(enum_info) = self.find_enum(&ty) {
            return Some(
                enum_info
                    .variants
                    .keys()
                    .map(|name| Ctor::Variant(name.clone()))
                    .collect(),
            );
        }
        if self.find_struct(&ty).is_some() {
            return Some(vec![Ctor::Struct(base_type_name(&ty).to_string())]);
        }
        None
    }

    fn field_types(&self, ty: &str, ctor: &match_usefulness::Ctor) -> Vec<String> {
        use match_usefulness::Ctor;
        let ty = self.without_boxes(ty);
        let args = extract_generic_args(&ty).unwrap_or_default();
        let nth = |idx: usize| args.get(idx).cloned().unwrap_or_else(|| "<?>".to_string());
        match ctor {
            Ctor::Variant(name) if ty.starts_with("Option[") => {
                if name == "Some" {
                    vec![nth(0)]
                } else {
                    Vec::new()
                }
            }
            Ctor::Variant(name) if ty.starts_with("Result[") => match name.as_str() {
                "Ok" => vec![nth(0)],
                "Err" => vec![nth(1)],
                _ => Vec::new(),
            },
            Ctor::Variant(name) => {
                let Some(enum_info) = self.find_enum(&ty) else {
                    return Vec::new();
                };
                let Some(Some(payload)) = enum_info.variants.get(name) else {
                    return Vec::new();
                };
                let bindings =
                    bindings_from_applied_type(&ty, &enum_info.generics).unwrap_or_default();
                let generic_set = enum_info.generics.iter().cloned().collect::<BTreeSet<_>>();
                let raw = self
                    .types
                    .get(payload)
                    .cloned()
                    .unwrap_or_else(|| "<?>".to_string());
                vec![self.normalize_type(&substitute_type_vars(&raw, &bindings, &generic_set))]
            }
            Ctor::Tuple(_) => args,
            Ctor::Struct(_) => {
                let Some(struct_info) = self.find_struct(&ty) else {
                    return Vec::new();
                };
                let bindings =
                    bindings_from_applied_type(&ty, &struct_info.generics).unwrap_or_default();
                let generic_set = struct_info
                    .generics
                    .iter()
                    .cloned()
                    .collect::<BTreeSet<_>>();
                struct_info
                    .fields
                    .values()
                    .map(|field_ty| {
                        let raw = self
                            .types
                            .get(field_ty)
                            .cloned()
                            .unwrap_or_else(|| "<?>".to_string());
                        self.normalize_type(&substitute_type_vars(&raw, &bindings, &generic_set))
                    })
                    .collect()
            }
            Ctor::Bool(_) | Ctor::Unit | Ctor::Literal(_) | Ctor::Range(..) => Vec::new(),
        }
    }

    fn struct_field_names(&self, ty: &str) -> Vec<String> {
        self.find_struct(&self.without_boxes(ty))
            .map(|info| info.fields.keys().cloned().collect())
            .unwrap_or_default()
    }
}

impl<'a> Checker<'a> {
    fn new(
        program: &'a ir::Program,
        resolution: &'a Resolution,
        file: &'a str,
        item_modules: Option<&'a [Option<Vec<String>>]>,
        module_files: Option<&'a BTreeMap<String, String>>,
    ) -> Self {
        let mut types = BTreeMap::new();
        for ty in &program.types {
            types.insert(ty.id, ty.repr.clone());
        }

        let mut functions = BTreeMap::new();
        let mut module_functions = BTreeMap::new();
        let mut function_module_by_symbol = BTreeMap::new();
        let mut generic_arity = BTreeMap::new();
        generic_arity.insert("Option".to_string(), 1);
        generic_arity.insert("Result".to_string(), 2);
        generic_arity.insert("Async".to_string(), 1);
        generic_arity.insert("Ref".to_string(), 1);
        generic_arity.insert("RefMut".to_string(), 1);
        let mut type_aliases = BTreeMap::new();
        let mut const_types = BTreeMap::new();

        for item in &program.items {
            let ir::Item::Function(func) = item else {
                continue;
            };

            if let Some(alias_name) = decode_internal_type_alias(&func.name) {
                type_aliases
                    .entry(alias_name.to_string())
                    .or_insert_with(|| AliasDef {
                        generics: func.generics.iter().map(|g| g.name.clone()).collect(),
                        target: types
                            .get(&func.ret_type)
                            .cloned()
                            .unwrap_or_else(|| "<?>".to_string()),
                    });
                continue;
            }

            if let Some(const_name) = decode_internal_const(&func.name) {
                let declared_ty = types
                    .get(&func.ret_type)
                    .cloned()
                    .unwrap_or_else(|| "<?>".to_string());
                const_types
                    .entry(const_name.to_string())
                    .or_insert_with(|| declared_ty.clone());
            }
        }

        for (name, info) in &resolution.functions {
            let mut params = Vec::new();
            for ty in &info.param_types {
                params.push(types.get(ty).cloned().unwrap_or_else(|| "<?>".to_string()));
            }
            functions.insert(
                name.clone(),
                FnSig {
                    symbol: Some(info.symbol),
                    is_async: info.is_async,
                    is_unsafe: info.is_unsafe,
                    is_extern: info.is_extern,
                    extern_abi: info.extern_abi.clone(),
                    params,
                    param_names: info.param_names.clone(),
                    mutable_receiver: info.mutable_receiver,
                    ret: types
                        .get(&info.ret_type)
                        .cloned()
                        .unwrap_or_else(|| "<?>".to_string()),
                    effects: info.effects.clone(),
                    capabilities: info.capabilities.clone(),
                    generic_params: info.generics.clone(),
                    generic_bounds: info.generic_bounds.clone(),
                },
            );
        }

        for ((module, name), info) in &resolution.module_function_infos {
            function_module_by_symbol.insert(info.symbol, module.clone());
            let mut params = Vec::new();
            for ty in &info.param_types {
                params.push(types.get(ty).cloned().unwrap_or_else(|| "<?>".to_string()));
            }
            module_functions.insert(
                (module.clone(), name.clone()),
                FnSig {
                    symbol: Some(info.symbol),
                    is_async: info.is_async,
                    is_unsafe: info.is_unsafe,
                    is_extern: info.is_extern,
                    extern_abi: info.extern_abi.clone(),
                    params,
                    param_names: info.param_names.clone(),
                    mutable_receiver: info.mutable_receiver,
                    ret: types
                        .get(&info.ret_type)
                        .cloned()
                        .unwrap_or_else(|| "<?>".to_string()),
                    effects: info.effects.clone(),
                    capabilities: info.capabilities.clone(),
                    generic_params: info.generics.clone(),
                    generic_bounds: info.generic_bounds.clone(),
                },
            );
        }

        for (name, info) in &resolution.structs {
            generic_arity.insert(name.clone(), info.generics.len());
        }
        for (name, info) in &resolution.enums {
            generic_arity.insert(name.clone(), info.generics.len());
        }
        for (name, alias) in &type_aliases {
            generic_arity.insert(name.clone(), alias.generics.len());
        }

        // Minimal std signatures.
        functions.insert(
            "print_int".to_string(),
            FnSig {
                symbol: None,
                is_async: false,
                is_unsafe: false,
                is_extern: false,
                extern_abi: None,
                params: vec!["Int".to_string()],
                param_names: vec!["value".to_string()],
                mutable_receiver: false,
                ret: "()".to_string(),
                effects: BTreeSet::from(["io".to_string()]),
                capabilities: BTreeSet::from(["io".to_string()]),
                generic_params: Vec::new(),
                generic_bounds: BTreeMap::new(),
            },
        );
        functions.insert(
            "print_str".to_string(),
            FnSig {
                symbol: None,
                is_async: false,
                is_unsafe: false,
                is_extern: false,
                extern_abi: None,
                params: vec!["String".to_string()],
                param_names: vec!["value".to_string()],
                mutable_receiver: false,
                ret: "()".to_string(),
                effects: BTreeSet::from(["io".to_string()]),
                capabilities: BTreeSet::from(["io".to_string()]),
                generic_params: Vec::new(),
                generic_bounds: BTreeMap::new(),
            },
        );
        functions.insert(
            "print_float".to_string(),
            FnSig {
                symbol: None,
                is_async: false,
                is_unsafe: false,
                is_extern: false,
                extern_abi: None,
                params: vec!["Float64".to_string()],
                param_names: vec!["value".to_string()],
                mutable_receiver: false,
                ret: "()".to_string(),
                effects: BTreeSet::from(["io".to_string()]),
                capabilities: BTreeSet::from(["io".to_string()]),
                generic_params: Vec::new(),
                generic_bounds: BTreeMap::new(),
            },
        );
        functions.insert(
            "len".to_string(),
            FnSig {
                symbol: None,
                is_async: false,
                is_unsafe: false,
                is_extern: false,
                extern_abi: None,
                params: vec!["String".to_string()],
                param_names: vec!["value".to_string()],
                mutable_receiver: false,
                ret: "Int".to_string(),
                effects: BTreeSet::new(),
                capabilities: BTreeSet::new(),
                generic_params: Vec::new(),
                generic_bounds: BTreeMap::new(),
            },
        );
        functions.insert(
            "panic".to_string(),
            FnSig {
                symbol: None,
                is_async: false,
                is_unsafe: false,
                is_extern: false,
                extern_abi: None,
                params: vec!["String".to_string()],
                param_names: vec!["message".to_string()],
                mutable_receiver: false,
                ret: "()".to_string(),
                effects: BTreeSet::from(["panic".to_string()]),
                capabilities: BTreeSet::new(),
                generic_params: Vec::new(),
                generic_bounds: BTreeMap::new(),
            },
        );
        // `unreachable(msg)` needs no import: it panics with `msg` and never
        // returns, so it fits any expected type.
        functions.insert(
            UNREACHABLE_BUILTIN.to_string(),
            FnSig {
                symbol: None,
                is_async: false,
                is_unsafe: false,
                is_extern: false,
                extern_abi: None,
                params: vec!["String".to_string()],
                param_names: vec!["message".to_string()],
                mutable_receiver: false,
                ret: NEVER_TYPE.to_string(),
                effects: BTreeSet::from(["panic".to_string()]),
                capabilities: BTreeSet::new(),
                generic_params: Vec::new(),
                generic_bounds: BTreeMap::new(),
            },
        );
        let impl_method_traits = program
            .items
            .iter()
            .filter_map(|item| match item {
                ir::Item::Impl(impl_def) if !impl_def.is_inherent => Some(impl_def),
                _ => None,
            })
            .flat_map(|impl_def| {
                impl_def
                    .methods
                    .iter()
                    .map(|method| (method.symbol, impl_def.trait_name.clone()))
            })
            .collect();
        let entry_source = std::fs::read_to_string(file).ok();
        let mut source_cache = BTreeMap::new();
        source_cache.insert(file.to_string(), entry_source.clone());

        Self {
            program,
            resolution,
            entry_file: file,
            file,
            item_modules,
            module_files,
            source: entry_source,
            source_cache,
            diagnostics: Vec::new(),
            types,
            functions,
            module_functions,
            function_module_by_symbol,
            impl_method_traits,
            generic_arity,
            effect_usage: BTreeMap::new(),
            effect_reasons: BTreeMap::new(),
            call_graph: BTreeMap::new(),
            indirect_uses: BTreeSet::new(),
            let_binding_types: BTreeMap::new(),
            expr_types: BTreeMap::new(),
            plain_expr_types: Vec::new(),
            let_types_from_later_use: BTreeSet::new(),
            function_spans: BTreeMap::new(),
            current_function: None,
            current_invariant: None,
            pending_match_arm_fixes: Vec::new(),
            match_arm_panic_sites: Vec::new(),
            current_module: None,
            current_function_is_async: false,
            current_function_is_unsafe: false,
            current_function_generics: BTreeSet::new(),
            inherited_from: None,
            current_function_ret_type: None,
            unsafe_depth: 0,
            in_compile_time_expr: false,
            instantiation_seen: BTreeMap::new(),
            mangled_keys: BTreeMap::new(),
            enforce_import_visibility: false,
            type_aliases,
            normalized_types: RefCell::default(),
            type_params_in_scope: BTreeSet::new(),
            type_param_bounds_in_scope: BTreeMap::new(),
            has_bounded_type_decls: resolution
                .module_struct_infos
                .values()
                .flat_map(|info| info.generic_bounds.iter())
                .chain(
                    resolution
                        .module_enum_infos
                        .values()
                        .flat_map(|info| info.generic_bounds.iter()),
                )
                .any(|bounds| !bounds.is_empty()),
            infinite_types: BTreeMap::new(),
            separated_types: separated_types(resolution),
            const_types,
            compile_time_evals: CompileTimeEvals::default(),
            current_item_index: 0,
            typed_holes: Vec::new(),
            fn_param_holes: BTreeMap::new(),
            fn_param_inferred: BTreeMap::new(),
            fn_return_holes: BTreeMap::new(),
            fn_return_inferred: BTreeMap::new(),
            struct_field_holes: BTreeMap::new(),
            struct_field_inferred: BTreeMap::new(),
            hole_function_symbols: BTreeMap::new(),
            mutable_receiver_calls: BTreeMap::new(),
            catch_bodies: BTreeSet::new(),
            variant_callees: BTreeMap::new(),
            variant_struct_inits: BTreeMap::new(),
            pattern_rewrites: BTreeMap::new(),
            expr_rewrites: BTreeMap::new(),
            dereferences: BTreeMap::new(),
            reference_assignments: BTreeSet::new(),
            vec_elements: BTreeSet::new(),
            reference_argument: None,
            closure_signatures: BTreeMap::new(),
            next_synthetic_node: u32::MAX,
            core_params: BTreeMap::new(),
            core_impls: BTreeMap::new(),
            drop_targets: BTreeSet::new(),
            generic_call_sites: Vec::new(),
            current_param_positions: BTreeMap::new(),
            call_arg_orders: BTreeMap::new(),
            call_symbols: BTreeMap::new(),
            value_symbols: BTreeMap::new(),
            impl_methods: BTreeMap::new(),
            chosen_methods: BTreeMap::new(),
            call_target_modules: BTreeMap::new(),
            expr_type_hints: BTreeMap::new(),
            call_type_args: BTreeMap::new(),
            failed_values: 0,
            open_calls: BTreeMap::new(),
            total_fns: collect_total_fn_facts(program),
            function_names_by_symbol: collect_function_names(program),
            invariant_structs: program
                .items
                .iter()
                .filter_map(|item| match item {
                    ir::Item::Struct(strukt) if strukt.invariant.is_some() => {
                        Some(strukt.name.clone())
                    }
                    _ => None,
                })
                .collect(),
            total: None,
            total_call_edges: Vec::new(),
        }
    }

    fn run(&mut self) {
        self.check_no_null_boundary();
        let declarations = self.type_declarations();
        self.infinite_types = Self::find_infinite_types(&declarations);
        if self.report_growing_types(&declarations) {
            // Every later step follows the types that the program uses, and
            // these have no end.
            return;
        }
        self.core_impls = self.collect_core_impls();
        self.impl_methods = self.collect_impl_methods();
        self.drop_targets = self.collect_drop_targets();
        for (index, item) in self.program.items.iter().enumerate() {
            self.activate_item_file(index);
            self.current_item_index = index;
            // Type names in struct, enum, trait and impl declarations resolve
            // against the module that declares them.
            self.current_module = Some(self.module_name_for_item(index));
            match item {
                ir::Item::Function(func) => {
                    self.enter_type_params(&func.generics);
                    if decode_internal_type_alias(&func.name).is_some() {
                        self.check_type_alias_item(func);
                    } else if decode_internal_const(&func.name).is_some() {
                        self.check_const_item(func);
                    } else {
                        if func.name == "main" && self.should_enforce_import_visibility(func.symbol)
                        {
                            self.check_entry_main_signature(func);
                        }
                        self.check_function(func);
                    }
                }
                ir::Item::Struct(strukt) => {
                    self.enter_type_params(&strukt.generics);
                    self.check_generic_param_bounds(&strukt.generics, strukt.span);
                    self.report_recursive_type(&strukt.name, strukt.span);
                    self.check_struct_invariant(strukt);
                }
                ir::Item::Enum(enm) => {
                    self.enter_type_params(&enm.generics);
                    self.check_generic_param_bounds(&enm.generics, enm.span);
                    self.report_recursive_type(&enm.name, enm.span);
                    self.check_enum_definition(enm);
                }
                ir::Item::Trait(trait_def) => self.check_trait_signatures(trait_def),
                ir::Item::Impl(impl_def) => {
                    // Impl headers have no generic list of their own; their type
                    // variables are the ones the methods declare
                    // (`impl Iterator[Vec[T], T] { fn next[T](...) }`).
                    // A header type parameter carries the bounds the methods
                    // declare for it; each method's own signature is checked
                    // against its own bounds.
                    let mut header_scope = BTreeSet::from(["Self".to_string()]);
                    let mut header_bounds: BTreeMap<String, Vec<String>> = BTreeMap::new();
                    for method in &impl_def.methods {
                        header_scope.extend(generic_names(&method.generics));
                        for generic in &method.generics {
                            let bounds = header_bounds.entry(generic.name.clone()).or_default();
                            for bound in &generic.bounds {
                                if !bounds.contains(bound) {
                                    bounds.push(bound.clone());
                                }
                            }
                        }
                    }
                    self.type_params_in_scope = header_scope;
                    self.type_param_bounds_in_scope = header_bounds;
                    let before = self.diagnostics.len();
                    for ty in &impl_def.trait_args {
                        let ty = self
                            .types
                            .get(ty)
                            .cloned()
                            .unwrap_or_else(|| "<?>".to_string());
                        self.check_written_type(&ty, impl_def.span);
                        self.refuse_reference_argument(&ty, impl_def.span);
                    }
                    if impl_def.is_inherent {
                        // `impl Option { ... }` names a generic type without
                        // arguments, so only the name itself is checked.
                        if let Some(target) = impl_def.target.and_then(|ty| self.types.get(&ty)) {
                            let base = base_type_name(target).to_string();
                            if parse_dyn_trait_name(&base).is_none() {
                                self.check_type_name_known(&base, impl_def.span);
                            }
                        }
                    } else {
                        self.report_crate_hidden_trait(&impl_def.trait_name, impl_def.span);
                        if self.diagnostics.len() == before {
                            self.check_drop_target(impl_def);
                            self.check_core_impl_target(impl_def);
                        }
                    }
                    for method in &impl_def.methods {
                        self.enter_type_params(&method.generics);
                        self.check_function(method);
                    }
                }
            }
        }
        self.type_params_in_scope = BTreeSet::new();
        self.type_param_bounds_in_scope = BTreeMap::new();
        self.evaluate_compile_time_values();
        self.check_transitive_effects();
        self.check_capability_authority();
        self.check_total_recursion();
        self.add_match_arm_effect_fixes();
    }

    /// The struct and enum declarations with the types of their fields and
    /// payloads, for the checks on recursive types.
    fn type_declarations(&self) -> BTreeMap<TypeKey, TypeDeclaration> {
        let mut out = BTreeMap::new();
        for ((module, name), info) in &self.resolution.module_struct_infos {
            let parts = info
                .fields
                .iter()
                .map(|(field, ty)| (field.clone(), self.declared_type_text(*ty)))
                .collect();
            out.insert(
                (module.clone(), name.clone()),
                TypeDeclaration {
                    generics: info.generics.clone(),
                    parts,
                    is_enum: false,
                },
            );
        }
        for ((module, name), info) in &self.resolution.module_enum_infos {
            let parts = info
                .variants
                .iter()
                .filter_map(|(variant, payload)| {
                    let payload = payload.as_ref()?;
                    Some((variant.clone(), self.declared_type_text(*payload)))
                })
                .collect();
            out.insert(
                (module.clone(), name.clone()),
                TypeDeclaration {
                    generics: info.generics.clone(),
                    parts,
                    is_enum: true,
                },
            );
        }
        out
    }

    /// The type `ty` as text, with the type aliases in it replaced.
    fn declared_type_text(&self, ty: ir::TypeId) -> String {
        self.normalize_type(self.types.get(&ty).map_or("<?>", String::as_str))
    }

    /// Struct and enum declarations whose values have no finite size: they
    /// contain themselves, directly or through other declarations, tuples,
    /// `Option` and `Result`. A `Box`, a `Vec`, a function value or a `dyn`
    /// value keeps what it holds on the heap, so recursion through one of
    /// them is fine.
    fn find_infinite_types(
        declarations: &BTreeMap<TypeKey, TypeDeclaration>,
    ) -> BTreeMap<TypeKey, InfiniteType> {
        // The type parameters each declaration contains without indirection:
        // `Pair[A, B]` contains `A` and `B`, `Vec[T]` does not contain `T`.
        let mut inline_params: BTreeMap<&TypeKey, BTreeSet<usize>> = BTreeMap::new();
        loop {
            let mut changed = false;
            for (key, declaration) in declarations {
                for (_, ty) in &declaration.parts {
                    let found =
                        inline_contents(&key.0, ty, declaration, declarations, &inline_params);
                    let known = inline_params.entry(key).or_default();
                    for param in found.params {
                        changed |= known.insert(param);
                    }
                }
            }
            if !changed {
                break;
            }
        }
        let mut edges: BTreeMap<&TypeKey, Vec<(TypeKey, &str, &str)>> = BTreeMap::new();
        for (key, declaration) in declarations {
            for (part, ty) in &declaration.parts {
                let found = inline_contents(&key.0, ty, declaration, declarations, &inline_params);
                for next in found.declarations {
                    edges.entry(key).or_default().push((next, part, ty));
                }
            }
        }
        let mut infinite = BTreeMap::new();
        for start in edges.keys() {
            if variant_of_payload(start, declarations).is_some() {
                // The error for the enum covers its `V { .. }` payloads.
                continue;
            }
            // Depth-first search for a path from `start` back to itself.
            let mut stack: Vec<(TypeKey, Vec<String>)> = vec![((*start).clone(), Vec::new())];
            let mut visited = BTreeSet::new();
            while let Some((node, path)) = stack.pop() {
                for (next, part, ty) in edges.get(&node).into_iter().flatten() {
                    let mut next_path = path.clone();
                    if variant_of_payload(next, declarations).is_none() {
                        let name = variant_of_payload(&node, declarations)
                            .map_or(node.1.clone(), |(owner, variant)| {
                                format!("{owner}.{variant}")
                            });
                        let is_enum = declarations[&node].is_enum;
                        next_path.push(format!("{name}.{}", part_text(part, ty, is_enum)));
                    }
                    if next == *start {
                        infinite
                            .entry((*start).clone())
                            .or_insert_with(|| InfiniteType {
                                path: next_path.join(" -> "),
                                fix: part_text(
                                    part,
                                    &box_named_type(ty, &start.1),
                                    declarations[&node].is_enum,
                                ),
                            });
                        continue;
                    }
                    if visited.insert(next.clone()) {
                        stack.push((next.clone(), next_path));
                    }
                }
            }
        }
        infinite
    }

    /// Declarations that need an endless number of different types:
    /// `struct Nest[T] { next: Vec[Nest[Vec[T]]] }` needs `Nest[Int]`,
    /// `Nest[Vec[Int]]`, `Nest[Vec[Vec[Int]]]` and so on. The nodes of the
    /// graph are the type parameters of the declarations. Where the parts of
    /// `D[P]` name the type `E[.. P ..]`, an edge leads from `P` to that
    /// parameter of `E`; it grows when the argument is more than `P` itself.
    /// The set of types is endless exactly when a cycle has a growing edge.
    fn find_growing_types(
        declarations: &BTreeMap<TypeKey, TypeDeclaration>,
    ) -> BTreeMap<TypeKey, String> {
        type Node<'a> = (&'a TypeKey, usize);
        let mut edges: BTreeMap<Node, Vec<(Node, bool, String)>> = BTreeMap::new();
        for (key, declaration) in declarations {
            for (part, ty) in &declaration.parts {
                let mut stack = vec![ty.clone()];
                while let Some(current) = stack.pop() {
                    let args = extract_generic_args(&current).unwrap_or_default();
                    if let Some(target) = resolve_declaration(&key.0, &current, declarations) {
                        for (to, arg) in args.iter().enumerate() {
                            for (from, param) in declaration.generics.iter().enumerate() {
                                if type_uses_generic_param(arg, param) {
                                    edges.entry((key, from)).or_default().push((
                                        (target, to),
                                        arg != param,
                                        format!(
                                            "{}.{}",
                                            key.1,
                                            part_text(part, ty, declaration.is_enum)
                                        ),
                                    ));
                                }
                            }
                        }
                    }
                    stack.extend(args);
                }
            }
        }
        let mut growing = BTreeMap::new();
        for (from, targets) in &edges {
            for (to, grows, via) in targets {
                if !*grows || growing.contains_key(from.0) {
                    continue;
                }
                let mut stack = vec![*to];
                let mut visited = BTreeSet::from([*to]);
                while let Some(node) = stack.pop() {
                    if node == *from {
                        growing.insert(from.0.clone(), via.clone());
                        break;
                    }
                    for (next, _, _) in edges.get(&node).into_iter().flatten() {
                        if visited.insert(*next) {
                            stack.push(*next);
                        }
                    }
                }
            }
        }
        growing
    }

    /// The program entry `main` takes no parameters and returns an integer
    /// type, `Bool`, or `()` (wrapped in `Async[...]` for `async fn main`),
    /// which the native entry point turns into the process exit code.
    fn check_entry_main_signature(&mut self, func: &ir::Function) {
        let mut problems = Vec::new();
        if !func.generics.is_empty() {
            problems.push("it must not have type parameters".to_string());
        }
        if !func.params.is_empty() {
            problems.push(format!(
                "it must take no parameters, found {}",
                func.params.len()
            ));
        }
        let ret = self
            .types
            .get(&func.ret_type)
            .cloned()
            .unwrap_or_else(|| "<?>".to_string());
        let ret = self.normalize_type(&ret);
        if !contains_unresolved_type(&ret)
            && !(parse_integer_kind(&ret).is_some() || matches!(ret.as_str(), "Bool" | "()"))
        {
            problems.push(format!(
                "it must return an integer type, Bool, or (), found '{ret}'"
            ));
        }
        if problems.is_empty() {
            return;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E1295",
                format!(
                    "invalid signature for entry function 'main': {}",
                    problems.join("; ")
                ),
                self.file,
                func.span,
            )
            .with_help("declare `fn main() -> Int` and read arguments with std.env"),
        );
    }

    fn report_recursive_type(&mut self, name: &str, span: crate::span::Span) {
        let module = self
            .current_module
            .clone()
            .unwrap_or_else(|| "<root>".to_string());
        let key = (module, Self::unqualified_name(name).to_string());
        let Some(infinite) = self.infinite_types.get(&key).cloned() else {
            return;
        };
        self.diagnostics.push(
            Diagnostic::error(
                "E1294",
                format!(
                    "recursive type '{}' has no finite size: it contains itself via {}",
                    key.1, infinite.path
                ),
                self.file,
                span,
            )
            .with_help(format!(
                "keep the inner value on the heap with a `Box`: `{}` (add `import std.box;`)",
                infinite.fix
            )),
        );
    }

    /// Reports the declarations of `find_growing_types` (E1337).
    fn report_growing_types(&mut self, declarations: &BTreeMap<TypeKey, TypeDeclaration>) -> bool {
        let growing = Self::find_growing_types(declarations);
        if growing.is_empty() {
            return false;
        }
        for (index, item) in self.program.items.iter().enumerate() {
            let (name, span) = match item {
                ir::Item::Struct(def) => (&def.name, def.span),
                ir::Item::Enum(def) => (&def.name, def.span),
                _ => continue,
            };
            let key = (
                self.module_name_for_item(index),
                Self::unqualified_name(name).to_string(),
            );
            let Some(via) = growing.get(&key) else {
                continue;
            };
            self.activate_item_file(index);
            self.diagnostics.push(
                Diagnostic::error(
                    "E1337",
                    format!(
                        "type '{}' grows with every step through {via}, so it needs an endless number of types",
                        key.1
                    ),
                    self.file,
                    span,
                )
                .with_help(
                    "name the type with the same type parameters where it refers to itself, for example `Node[T]` inside `Node[T]`",
                ),
            );
        }
        true
    }

    /// The type `T` of the value that a `std.box` `Box[T]` holds. A struct of
    /// the same name in another module is no box.
    fn box_contents(&self, ty: &str) -> Option<String> {
        let normalized = self.normalize_type(ty);
        if Self::unqualified_name(base_type_name(&normalized)) != BOX_TYPE {
            return None;
        }
        if self.find_struct(&normalized)?.module != BOX_MODULE {
            return None;
        }
        extract_generic_args(&normalized)?.into_iter().next()
    }

    /// `ty`, or for a box the type of what is in it. A pattern that takes a
    /// value apart looks through boxes.
    fn without_boxes(&self, ty: &str) -> String {
        let mut ty = self.normalize_type(ty);
        while let Some(contents) = self.box_contents(&ty) {
            ty = self.normalize_type(&contents);
        }
        ty
    }

    /// The pattern for a box when `pattern` takes its contents apart, and the
    /// pattern and type for the contents. `_`, a name and `name @ ..` stand
    /// for the box itself.
    fn box_pattern(
        &mut self,
        pattern: &ir::Pattern,
        scrutinee_ty: &str,
    ) -> Option<(ir::Pattern, String)> {
        if matches!(
            pattern.kind,
            ir::PatternKind::Wildcard
                | ir::PatternKind::Var(_)
                | ir::PatternKind::Binding { .. }
                | ir::PatternKind::Or { .. }
        ) {
            return None;
        }
        let contents = self.box_contents(scrutinee_ty)?;
        self.next_synthetic_node -= 1;
        let inner = ir::Pattern {
            node: ir::NodeId(self.next_synthetic_node),
            kind: pattern.kind.clone(),
            span: pattern.span,
        };
        self.pattern_rewrites.insert(
            pattern.node,
            ir::Pattern {
                node: pattern.node,
                kind: ir::PatternKind::Struct {
                    name: BOX_TYPE.to_string(),
                    fields: vec![ir::StructPatternField {
                        name: DEREF_FIELD.to_string(),
                        pattern: inner.clone(),
                    }],
                    has_rest: false,
                },
                span: pattern.span,
            },
        );
        Some((inner, contents))
    }

    /// Trait method signatures are never type-checked as functions, so their
    /// parameter and return types are validated here.
    fn check_trait_signatures(&mut self, trait_def: &ir::TraitDef) {
        self.check_generic_param_bounds(&trait_def.generics, trait_def.span);
        for method in &trait_def.methods {
            self.check_generic_param_bounds(&method.generics, method.span);
            self.refuse_default_drop(trait_def, method);
            let mut scope = generic_names(&trait_def.generics);
            scope.extend(generic_names(&method.generics));
            scope.insert("Self".to_string());
            self.type_params_in_scope = scope;
            // `Self` and the trait's own parameter stand for the implementing
            // type, which satisfies the trait itself.
            let mut bounds = BTreeMap::new();
            for generic in trait_def.generics.iter().chain(&method.generics) {
                bounds.insert(generic.name.clone(), generic.bounds.clone());
            }
            if let Some(own) = trait_def.generics.first() {
                let own = bounds.entry(own.name.clone()).or_default();
                own.push(trait_def.name.clone());
            }
            bounds.insert("Self".to_string(), vec![trait_def.name.clone()]);
            self.type_param_bounds_in_scope = bounds;
            for param in &method.params {
                let ty = self
                    .types
                    .get(&param.ty)
                    .cloned()
                    .unwrap_or_else(|| "<?>".to_string());
                self.check_written_type(&ty, param.span);
            }
            let ret = self
                .types
                .get(&method.ret_type)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            self.check_written_type(&ret, method.span);
            self.refuse_reference_result(&method.name, &ret, method.span);
        }
    }

    /// The error for `a.util.Id` when that is no type: `type_names` replaces the
    /// paths that lead to one.
    fn unknown_in_module(
        &self,
        code: &'static str,
        path: &str,
        span: crate::span::Span,
    ) -> Diagnostic {
        let (module, name) = path.rsplit_once('.').unwrap_or(("", path));
        let parts: Vec<_> = module.split('.').map(str::to_string).collect();
        if let Some(module) = self.resolve_qualifier_module(&parts) {
            let message = format!("module '{module}' has no type '{name}'");
            return Diagnostic::error(code, message, self.file, span);
        }
        let modules = self.ambiguous_alias_modules(module);
        if !modules.is_empty() {
            return self.ambiguous_module_alias_diagnostic(module, &modules, None, span);
        }
        let message = format!("module qualifier '{module}' is not imported");
        Diagnostic::error("E2102", message, self.file, span)
            .with_help("add an explicit import for that module")
    }

    /// Reports E1228 when `base` names no builtin, struct, enum, trait, type
    /// alias, or generic parameter in scope, with a "did you mean" hint.
    fn check_type_name_known(&mut self, base: &str, span: crate::span::Span) {
        let base = canonical_builtin_type_name(base.trim());
        if self.check_std_module_type_loaded(base, span) {
            return;
        }
        if base.is_empty()
            || base == "_"
            || contains_unresolved_type(base)
            || preflight_builtin_type_known(base)
            || self.type_params_in_scope.contains(base)
            || base.starts_with('(')
            || base == NEVER_TYPE
        {
            return;
        }
        if base.contains('.') {
            let diagnostic = self.unknown_in_module("E1228", base, span);
            self.diagnostics.push(diagnostic);
            return;
        }
        let unqualified = Self::unqualified_name(base);
        let known = self.type_aliases.contains_key(base)
            || self.type_aliases.contains_key(unqualified)
            || self.visible_struct_info(base).is_some()
            || self.visible_struct_info(unqualified).is_some()
            || self.visible_enum_info(base).is_some()
            || self.visible_enum_info(unqualified).is_some()
            || self.resolution.traits.contains_key(base)
            || self.resolution.traits.contains_key(unqualified);
        if known || self.report_crate_hidden_type(base, span) {
            return;
        }
        let mut diag =
            Diagnostic::error("E1228", format!("unknown type '{}'", base), self.file, span);
        let written = &*crate::type_names::written(unqualified);
        match self.closest_type_name(written) {
            Some(suggested) if suggested == written => {
                let declared = || {
                    let structs = self.resolution.module_struct_infos.keys();
                    structs.chain(self.resolution.module_enum_infos.keys())
                };
                let is_wanted = |name: &str| crate::type_names::written(name) == written;
                let found = declared().find(|(_, name)| name == unqualified);
                if let Some((module, _)) =
                    found.or_else(|| declared().find(|(_, name)| is_wanted(name)))
                {
                    diag = diag.with_help(format!(
                        "'{written}' is a type of module '{module}'; import the module and declare the type `pub` there"
                    ));
                }
            }
            Some(suggested) => {
                diag = diag.with_help(format!("did you mean '{}'?", suggested));
            }
            None => {
                diag = diag.with_help(
                    "use a builtin type, a generic parameter, or an imported struct, enum, trait, or type alias",
                );
            }
        }
        self.diagnostics.push(diag);
    }

    /// `Vec`, `Map`, `Set`, `Deque`, `Bytes`, `ByteBuffer`, `JsonValue` and `Box` are
    /// known by name, but their layout comes from a std module that code
    /// generation needs loaded. Reports E1313 when `base` names one of them,
    /// the module is not loaded, and no struct, enum, alias, or generic
    /// parameter of that name is visible. Returns true when `base` is such a
    /// std type.
    fn check_std_module_type_loaded(&mut self, base: &str, span: crate::span::Span) -> bool {
        let Some(module) = std_module_for_type(base) else {
            return false;
        };
        if self.type_params_in_scope.contains(base)
            || self.type_aliases.contains_key(base)
            || self.visible_struct_info(base).is_some()
            || self.visible_enum_info(base).is_some()
        {
            return true;
        }
        let diagnostic = Diagnostic::error(
            "E1313",
            format!(
                "type '{}' is defined in module '{}', which is not imported",
                base, module
            ),
            self.file,
            span,
        )
        .with_help(format!("add `import {};` at the top of the file", module));
        let diagnostic = self.with_missing_import_fix(diagnostic, module);
        self.diagnostics.push(diagnostic);
        true
    }

    /// A generic function that calls itself with a type built from its own
    /// type parameters (`grow[T]` calling `grow(Some(x))`, so `T = Option[T]`)
    /// needs infinitely many instantiations (E1293).
    fn check_polymorphic_recursion(
        &mut self,
        callee: &str,
        callee_module: Option<&str>,
        bindings: &BTreeMap<String, String>,
        span: crate::span::Span,
    ) {
        if self.type_params_in_scope.is_empty() || bindings.is_empty() {
            return;
        }
        let Some(current) = self.current_function.as_deref() else {
            return;
        };
        let callee_key = self.resolved_function_key(callee, callee_module);
        let current_key = self.current_function_key_for(current);
        if callee_key != current_key && callee_key != current {
            return;
        }
        for (param, bound) in bindings {
            let bound_norm = self.normalize_type(bound);
            if self.type_params_in_scope.contains(&bound_norm) {
                continue;
            }
            let mentions_own_param = self
                .type_params_in_scope
                .iter()
                .any(|own| type_uses_generic_param(&bound_norm, own));
            if mentions_own_param {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1293",
                        format!(
                            "polymorphic recursion: '{}' calls itself with {} = '{}', which would need infinitely many instantiations",
                            current, param, bound_norm
                        ),
                        self.file,
                        span,
                    )
                    .with_help(
                        "call the function with the same type parameters, or move the changing type into a value (for example a Vec)",
                    ),
                );
                return;
            }
        }
    }

    /// `std.json` serialization (`encode`, `decode_with`, `schema` and the
    /// serde intrinsics behind them) has no JSON form for function values,
    /// `dyn` trait objects, `Async` values or `Vec` (a pointer to a buffer).
    /// Follows each generic call chain from those intrinsics to the call site
    /// that fixes the type, and reports a type that contains one of them in
    /// its layout (E1319).
    fn check_generic_json_bindings(&mut self) {
        const SERDE_INTRINSICS: [&str; 3] = [
            "aic_json_serde_encode_intrinsic",
            "aic_json_serde_decode_intrinsic",
            "aic_json_serde_schema_intrinsic",
        ];
        let short_name = |callee: &str| -> String {
            callee
                .rsplit("::")
                .next()
                .unwrap_or(callee)
                .rsplit('.')
                .next()
                .unwrap_or(callee)
                .to_string()
        };
        let mut required: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for site in &self.generic_call_sites {
            if SERDE_INTRINSICS.contains(&short_name(&site.callee).as_str()) {
                required
                    .entry(site.callee.clone())
                    .or_default()
                    .insert("T".to_string());
            }
        }
        if required.is_empty() {
            return;
        }
        let sites = std::mem::take(&mut self.generic_call_sites);
        loop {
            let mut changed = false;
            for site in &sites {
                let Some(caller) = site.caller.as_ref() else {
                    continue;
                };
                let Some(callee_params) = required.get(&site.callee).cloned() else {
                    continue;
                };
                for param in callee_params {
                    let Some(bound) = site.bindings.get(&param) else {
                        continue;
                    };
                    let mut reached = BTreeSet::new();
                    self.json_blocking_component(
                        bound,
                        &site.caller_type_params,
                        &mut BTreeSet::new(),
                        &mut reached,
                    );
                    for type_param in reached {
                        if required
                            .entry(caller.clone())
                            .or_default()
                            .insert(type_param)
                        {
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for site in &sites {
            let Some(callee_params) = required.get(&site.callee) else {
                continue;
            };
            for param in callee_params {
                let Some(bound) = site.bindings.get(param) else {
                    continue;
                };
                let Some(component) = self.json_blocking_component(
                    bound,
                    &site.caller_type_params,
                    &mut BTreeSet::new(),
                    &mut BTreeSet::new(),
                ) else {
                    continue;
                };
                let callee = short_name(&site.callee);
                let detail = if component == *bound {
                    String::new()
                } else {
                    format!(", which contains '{component}'")
                };
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1319",
                        format!(
                            "'{}' needs a JSON-serializable type for type parameter '{}', found '{}'{}",
                            callee, param, bound, detail
                        ),
                        &site.file,
                        site.span,
                    )
                    .with_help(
                        "function values, dyn trait objects, Async values and vectors cannot be encoded or decoded; serialize plain data instead",
                    ),
                );
            }
        }
        self.generic_call_sites = sites;
    }

    /// The first function, `dyn`, `Async` or `Vec` type in the JSON layout of `ty`
    /// (struct fields, enum payloads, tuple elements, borrowed values), the
    /// way code generation walks it. Type parameters in `type_params` are
    /// collected into `reached` instead.
    fn json_blocking_component(
        &self,
        ty: &str,
        type_params: &BTreeSet<String>,
        seen: &mut BTreeSet<String>,
        reached: &mut BTreeSet<String>,
    ) -> Option<String> {
        let ty = self.normalize_type(ty);
        if type_params.contains(&ty) {
            reached.insert(ty);
            return None;
        }
        if !seen.insert(ty.clone()) {
            return None;
        }
        let base = base_type_name(&ty).to_string();
        let args = extract_generic_args(&ty).unwrap_or_default();
        if base == "Fn"
            || base == "Async"
            || matches!(base.as_str(), "Vec" | "std.vec.Vec")
            || parse_dyn_trait_name(&base).is_some()
        {
            return Some(ty);
        }
        let mut first = None;
        let mut visit = |checker: &Self, member: &str, reached: &mut BTreeSet<String>| {
            if let Some(found) = checker.json_blocking_component(member, type_params, seen, reached)
            {
                first.get_or_insert(found);
            }
        };
        // In JSON a box is the value in it.
        let is_transparent =
            matches!(base.as_str(), "Tuple" | "Ref" | "RefMut") || self.box_contents(&ty).is_some();
        if is_transparent {
            for arg in &args {
                visit(self, arg, reached);
            }
            return first;
        }
        let (struct_info, enum_info) = match base.rsplit_once('.') {
            Some((module, short)) => {
                let key = (module.to_string(), short.to_string());
                (
                    self.resolution.module_struct_infos.get(&key),
                    self.resolution.module_enum_infos.get(&key),
                )
            }
            None => (
                self.resolution.structs.get(&base),
                self.resolution.enums.get(&base),
            ),
        };
        let member_types = if let Some(info) = struct_info {
            let bindings = info
                .generics
                .iter()
                .cloned()
                .zip(args.iter().cloned())
                .collect::<BTreeMap<_, _>>();
            let generic_set = info.generics.iter().cloned().collect::<BTreeSet<_>>();
            info.fields
                .values()
                .filter_map(|ty| self.types.get(ty))
                .map(|field| substitute_type_vars(field, &bindings, &generic_set))
                .collect::<Vec<_>>()
        } else if let Some(info) = enum_info {
            let bindings = info
                .generics
                .iter()
                .cloned()
                .zip(args.iter().cloned())
                .collect::<BTreeMap<_, _>>();
            let generic_set = info.generics.iter().cloned().collect::<BTreeSet<_>>();
            info.variants
                .values()
                .flatten()
                .filter_map(|ty| self.types.get(ty))
                .map(|payload| substitute_type_vars(payload, &bindings, &generic_set))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        for member in &member_types {
            visit(self, member, reached);
        }
        first
    }

    /// Byte range of `name` as a whole identifier inside `region` of the
    /// current file: the first occurrence, or the last one when `last`.
    fn identifier_range_in(
        &self,
        region: crate::span::Span,
        name: &str,
        last: bool,
    ) -> Option<(usize, usize)> {
        let source = self.source.as_deref()?;
        let text = source.get(region.start..region.end.min(source.len()))?;
        let is_ident = |ch: char| ch.is_alphanumeric() || ch == '_';
        let mut found = None;
        for (offset, _) in text.match_indices(name) {
            let before_ok = text[..offset]
                .chars()
                .next_back()
                .is_none_or(|ch| !is_ident(ch));
            let after_ok = text[offset + name.len()..]
                .chars()
                .next()
                .is_none_or(|ch| !is_ident(ch));
            if before_ok && after_ok {
                found = Some((region.start + offset, region.start + offset + name.len()));
                if !last {
                    break;
                }
            }
        }
        found
    }

    /// Source text of `span` in the current file.
    fn span_text(&self, span: crate::span::Span) -> Option<&str> {
        self.source.as_deref()?.get(span.start..span.end)
    }

    /// Adds "did you mean" help to `diag` and, when `range` locates the
    /// misspelled text in the current file, a fix that replaces it.
    fn with_did_you_mean(
        diag: Diagnostic,
        wrong: &str,
        suggested: &str,
        range: Option<(usize, usize)>,
    ) -> Diagnostic {
        let mut diag = diag.with_help(format!("did you mean '{}'?", suggested));
        if let Some((start, end)) = range {
            diag = diag.with_fix(SuggestedFix {
                message: format!("replace '{}' with '{}'", wrong, suggested),
                replacement: Some(suggested.to_string()),
                start: Some(start),
                end: Some(end),
            });
        }
        diag
    }

    /// Byte offset where a new `import` line goes in the current file:
    /// after the last `import` line, else after the `module` line, else at
    /// the start of the file.
    fn import_insertion_offset(&self) -> Option<usize> {
        let source = self.source.as_deref()?;
        let mut offset = 0usize;
        let mut after_module = None;
        let mut after_import = None;
        for line in source.split_inclusive('\n') {
            let trimmed = line.trim_start();
            if trimmed.starts_with("import ") {
                after_import = Some(offset + line.len());
            } else if trimmed.starts_with("module ") && after_import.is_none() {
                after_module = Some(offset + line.len());
            }
            offset += line.len();
        }
        Some(after_import.or(after_module).unwrap_or(0))
    }

    /// When `module` is not imported in the current scope, adds help and a
    /// fix that inserts `import <module>;`.
    fn with_import_fix(&self, diag: Diagnostic, module: &str) -> Diagnostic {
        if self.module_is_imported_in_current_scope(module) {
            return diag;
        }
        let diag = diag.with_help(format!("add `import {};`", module));
        match self.import_fix(module) {
            Some(fix) => diag.with_fix(fix),
            None => diag,
        }
    }

    /// A fix that inserts `import <module>;` after the file's last import
    /// (or its `module` line). `None` when the source is not available.
    fn import_fix(&self, module: &str) -> Option<SuggestedFix> {
        let offset = self.import_insertion_offset()?;
        let source = self.source.as_deref().unwrap_or("");
        // A file that does not end in a newline needs one before the import.
        let needs_newline = offset > 0 && !source[..offset].ends_with('\n');
        Some(SuggestedFix {
            message: format!("add `import {};`", module),
            replacement: Some(format!(
                "{}import {};\n",
                if needs_newline { "\n" } else { "" },
                module
            )),
            start: Some(offset),
            end: Some(offset),
        })
    }

    /// Adds the `import <module>;` fix to a diagnostic about a missing
    /// import. The diagnostic already carries its own help text.
    fn with_missing_import_fix(&self, diag: Diagnostic, module: &str) -> Diagnostic {
        match self.import_fix(module) {
            Some(fix) => diag.with_fix(fix),
            None => diag,
        }
    }

    /// Type of a call argument when it can be read without checking it: a
    /// literal or a local variable. Used to choose between `println_str`
    /// and `println_int` in suggestions.
    fn shallow_expr_type(expr: &ir::Expr, locals: &BTreeMap<String, String>) -> Option<String> {
        match &expr.kind {
            ir::ExprKind::Int(_, None) => Some("Int".to_string()),
            ir::ExprKind::Float(_, None) => Some("Float64".to_string()),
            ir::ExprKind::Bool(_) => Some("Bool".to_string()),
            ir::ExprKind::String(_) | ir::ExprKind::TemplateLiteral { .. } => {
                Some("String".to_string())
            }
            ir::ExprKind::Var(name) => locals.get(name).cloned(),
            _ => None,
        }
    }

    /// Reports E1218 for an unknown call target, with a std alias
    /// (`println` -> `println_str`) or the closest visible function name.
    fn report_unknown_callable(
        &mut self,
        rendered_path: &str,
        callee: &ir::Expr,
        args: &[ir::Expr],
        locals: &BTreeMap<String, String>,
    ) {
        if let Some(local_ty) = locals.get(rendered_path) {
            // `x(2)` where `x` is a local that is not a function value.
            self.diagnostics.push(
                Diagnostic::error(
                    "E1218",
                    format!(
                        "cannot call '{}': it is a local binding of type '{}', not a function",
                        rendered_path, local_ty
                    ),
                    self.file,
                    callee.span,
                )
                .with_help("only functions and values of type `Fn(..) -> ..` can be called"),
            );
            self.explain_reference(&[local_ty]);
            return;
        }
        if self.report_crate_hidden_variant(rendered_path, true, callee.span) {
            return;
        }
        let mut diag = Diagnostic::error(
            "E1218",
            format!("unknown callable '{}'", rendered_path),
            self.file,
            callee.span,
        );
        let written = self
            .span_text(callee.span)
            .map(|text| text.to_string())
            .filter(|text| text.replace("::", ".") == rendered_path.replace("::", "."));
        let callee_range = written
            .as_ref()
            .map(|_| (callee.span.start, callee.span.end));
        let arg_type = args
            .first()
            .and_then(|arg| Self::shallow_expr_type(arg, locals));
        let alias = written
            .as_deref()
            .and_then(|text| crate::suggest::std_callable_alias(text, arg_type.as_deref()))
            .or_else(|| crate::suggest::std_callable_alias(rendered_path, arg_type.as_deref()));
        if let Some(alias) = alias {
            diag = Self::with_did_you_mean(
                diag,
                written.as_deref().unwrap_or(rendered_path),
                alias.replacement,
                callee_range,
            );
            if let Some(module) = alias.module {
                diag = self.with_import_fix(diag, module);
            }
            self.diagnostics.push(diag);
            return;
        }
        if !rendered_path.contains('.') {
            let mut candidates = self
                .resolution
                .visible_functions
                .iter()
                .map(String::as_str)
                .filter(|name| !name.starts_with("aic_") && !name.contains("::"))
                .collect::<BTreeSet<_>>();
            for (name, ty) in locals {
                if parse_fn_type(ty).is_some() {
                    candidates.insert(name.as_str());
                }
            }
            if let Some(suggested) = crate::suggest::closest_name(rendered_path, candidates) {
                diag = Self::with_did_you_mean(diag, rendered_path, &suggested, callee_range);
            }
        }
        self.diagnostics.push(diag);
    }

    /// Reports E1208 for an unknown variable, suggesting the closest local,
    /// constant or visible function.
    fn report_unknown_symbol(
        &mut self,
        name: &str,
        span: crate::span::Span,
        locals: &BTreeMap<String, String>,
    ) {
        if self.report_crate_hidden_variant(name, true, span) {
            return;
        }
        let diag = Diagnostic::error(
            "E1208",
            format!("unknown symbol '{}'", name),
            self.file,
            span,
        );
        let candidates = locals
            .keys()
            .map(String::as_str)
            .chain(self.const_types.keys().map(String::as_str))
            .chain(
                self.resolution
                    .visible_functions
                    .iter()
                    .map(String::as_str)
                    .filter(|candidate| {
                        !candidate.starts_with("aic_") && !candidate.contains("::")
                    }),
            )
            .collect::<BTreeSet<_>>();
        let diag = match crate::suggest::closest_name(name, candidates) {
            Some(suggested) => {
                let range = self.identifier_range_in(span, name, false);
                Self::with_did_you_mean(diag, name, &suggested, range)
            }
            None => diag,
        };
        self.diagnostics.push(diag);
    }

    /// Reports E1228 for an unknown method, with a std alias
    /// (`to_uppercase` -> `to_upper`, `n.to_string()` ->
    /// `int_to_string(n)`) or the closest method of the receiver type.
    fn report_unknown_method(
        &mut self,
        base: &ir::Expr,
        field: &str,
        args: &[ir::Expr],
        receiver_ty: &str,
        call_expr: &ir::Expr,
    ) {
        // The receiver's own error was already reported.
        if receiver_ty == "<?>" && self.error_count() > 0 {
            return;
        }
        let receiver_base = base_type_name(receiver_ty).to_string();
        let mut diag = Diagnostic::error(
            "E1228",
            format!(
                "unknown method '{}.{}' for receiver type '{}'",
                receiver_base, field, receiver_ty
            ),
            self.file,
            call_expr.span,
        );
        let method_region = crate::span::Span::new(base.span.end, call_expr.span.end);
        let method_range = self.identifier_range_in(method_region, field, false);
        let std_module = match receiver_base.as_str() {
            "Vec" => Some("std.vec"),
            "Map" => Some("std.map"),
            "Set" => Some("std.set"),
            "String" => Some("std.string"),
            "Bytes" => Some("std.bytes"),
            "Deque" => Some("std.deque"),
            _ => None,
        };
        match crate::suggest::std_method_alias(&receiver_base, field) {
            Some(crate::suggest::StdMethodAlias::Method(replacement, module)) => {
                diag = Self::with_did_you_mean(diag, field, replacement, method_range);
                if let Some(module) = module.or(std_module) {
                    diag = self.with_import_fix(diag, module);
                }
                self.diagnostics.push(diag);
                return;
            }
            Some(crate::suggest::StdMethodAlias::Function(function, module)) => {
                diag = diag.with_help(format!(
                    "'{}' has no method '{}'; call `{}(..)` instead",
                    receiver_base, field, function
                ));
                if let (true, Some(receiver_text)) = (args.is_empty(), self.span_text(base.span)) {
                    let replacement = format!("{}({})", function, receiver_text);
                    diag = diag.with_fix(SuggestedFix {
                        message: format!("replace the method call with `{}`", replacement),
                        replacement: Some(replacement),
                        start: Some(call_expr.span.start),
                        end: Some(call_expr.span.end),
                    });
                }
                if let Some(module) = module {
                    diag = self.with_import_fix(diag, module);
                }
                self.diagnostics.push(diag);
                return;
            }
            Some(crate::suggest::StdMethodAlias::Help(help)) => {
                self.diagnostics.push(diag.with_help(help));
                return;
            }
            None => {}
        }
        if let Some(core) = CoreTrait::from_method(field) {
            if let Some(diag) = self.core_method_help(core, receiver_ty, &diag) {
                self.diagnostics.push(diag);
                return;
            }
        }
        let prefix = format!("{}::", receiver_base);
        let mut candidates = self
            .functions
            .keys()
            .filter_map(|key| key.strip_prefix(prefix.as_str()))
            .map(str::to_string)
            .collect::<BTreeSet<_>>();
        if let Some(module) = std_module {
            if self.module_is_imported_in_current_scope(module) {
                let alias = module.rsplit('.').next().unwrap_or(module);
                let module_prefix = format!("{alias}_");
                for ((fn_module, name), sig) in &self.module_functions {
                    if fn_module != module || name.starts_with("aic_") {
                        continue;
                    }
                    let takes_receiver = sig.params.first().is_some_and(|param| {
                        base_type_name(&self.normalize_type(param)) == receiver_base
                    });
                    if takes_receiver {
                        let method = name.strip_prefix(&module_prefix).unwrap_or(name);
                        candidates.insert(method.to_string());
                    }
                }
            }
        }
        match crate::suggest::closest_name(field, candidates.iter().map(String::as_str)) {
            Some(suggested) => {
                diag = Self::with_did_you_mean(diag, field, &suggested, method_range);
            }
            None => {
                diag = diag.with_help(
                    "define an inherent method or add a trait bound that declares this method",
                );
            }
        }
        self.diagnostics.push(diag);
    }

    fn closest_type_name(&self, name: &str) -> Option<String> {
        if let Some(mapped) = foreign_primitive_type_name(name) {
            return Some(mapped.to_string());
        }
        let mut candidates: BTreeSet<String> = BUILTIN_TYPE_NAMES
            .iter()
            .map(|name| name.to_string())
            .chain(
                FIXED_WIDTH_INTEGER_PRIMITIVES
                    .iter()
                    .map(|name| name.to_string()),
            )
            .chain(self.type_params_in_scope.iter().cloned())
            .collect();
        for key in self
            .resolution
            .structs
            .keys()
            .chain(self.resolution.enums.keys())
            .chain(self.resolution.traits.keys())
            .chain(self.type_aliases.keys())
        {
            let name = crate::type_names::written(Self::unqualified_name(key));
            candidates.insert(name.into_owned());
        }
        candidates.remove("()");
        let lowered = name.to_ascii_lowercase();
        if let Some(exact) = candidates
            .iter()
            .find(|candidate| candidate.to_ascii_lowercase() == lowered)
        {
            return Some(exact.clone());
        }
        let limit = match name.chars().count() {
            0..=4 => 1,
            5..=7 => 2,
            _ => 3,
        };
        candidates
            .into_iter()
            .map(|candidate| {
                let distance =
                    Self::levenshtein_distance(&lowered, &candidate.to_ascii_lowercase());
                (distance, candidate)
            })
            .filter(|(distance, _)| *distance <= limit)
            .min()
            .map(|(_, candidate)| candidate)
    }

    fn activate_item_file(&mut self, index: usize) {
        let module = self.module_name_for_item(index);
        self.activate_module_file(Some(module.as_str()));
    }

    fn activate_module_file(&mut self, module: Option<&str>) {
        let active_file = module
            .and_then(|module_name| {
                self.module_files
                    .and_then(|files| files.get(module_name).map(|path| path.as_str()))
            })
            .unwrap_or(self.entry_file);
        let active_file_owned = active_file.to_string();
        self.file = active_file;
        self.source = self.cached_source(&active_file_owned);
    }

    fn module_name_for_item(&self, index: usize) -> String {
        if let Some(module) = self
            .item_modules
            .and_then(|mods| mods.get(index))
            .and_then(|module| module.as_ref())
        {
            return module.join(".");
        }
        if let Some(module) = &self.program.module {
            return module.join(".");
        }
        "<root>".to_string()
    }

    fn cached_source(&mut self, file: &str) -> Option<String> {
        if let Some(source) = self.source_cache.get(file) {
            return source.clone();
        }
        let loaded = std::fs::read_to_string(file).ok();
        self.source_cache.insert(file.to_string(), loaded.clone());
        loaded
    }

    fn finish(mut self) -> TypecheckOutput {
        self.report_open_calls();
        self.flush_deferred_holes();
        self.check_generic_core_bindings();
        self.check_generic_map_bindings();
        self.check_generic_json_bindings();
        let trait_method_impls = self.collect_trait_method_impls();
        let generic_instantiations = self
            .instantiation_seen
            .into_values()
            .enumerate()
            .map(|(idx, pending)| ir::GenericInstantiation {
                id: (idx + 1) as u32,
                kind: pending.kind,
                name: pending.name,
                symbol: pending.symbol,
                type_args: pending.type_args,
                mangled: pending.mangled,
            })
            .collect::<Vec<_>>();
        let call_graph = self
            .call_graph
            .into_iter()
            .map(|(caller, edges)| {
                let mut callees = edges
                    .into_iter()
                    .map(|edge| edge.callee)
                    .collect::<Vec<_>>();
                callees.sort();
                callees.dedup();
                (caller, callees)
            })
            .collect::<BTreeMap<_, _>>();
        let resolved = |ty: &String| !contains_unresolved_type(ty);
        let hole_types = TypedHoleTypes {
            fn_params: self
                .fn_param_inferred
                .iter()
                .filter(|(_, ty)| resolved(ty))
                .filter_map(|((name, idx), ty)| {
                    let symbol = self.hole_function_symbols.get(name)?;
                    Some(((*symbol, *idx), ty.clone()))
                })
                .collect(),
            fn_returns: self
                .fn_return_inferred
                .iter()
                .filter(|(_, ty)| resolved(ty))
                .filter_map(|(name, ty)| {
                    let symbol = self.hole_function_symbols.get(name)?;
                    Some((*symbol, ty.clone()))
                })
                .collect(),
            struct_fields: self
                .struct_field_inferred
                .iter()
                .filter(|(_, ty)| resolved(ty))
                .map(|(key, ty)| (key.clone(), ty.clone()))
                .collect(),
        };
        TypecheckOutput {
            diagnostics: self.diagnostics,
            function_effect_usage: self.effect_usage,
            function_effect_reasons: self.effect_reasons,
            generic_instantiations,
            call_graph,
            indirect_uses: self.indirect_uses,
            holes: self.typed_holes,
            let_binding_types: self.let_binding_types,
            let_types_from_later_use: self.let_types_from_later_use,
            call_arg_orders: self.call_arg_orders,
            call_symbols: self.call_symbols,
            value_symbols: self.value_symbols,
            call_target_modules: self.call_target_modules,
            expr_type_hints: self.expr_type_hints,
            call_type_args: self.call_type_args,
            core_impls: self.core_impls,
            trait_method_impls,
            hole_types,
            variant_callees: self.variant_callees,
            variant_struct_inits: self.variant_struct_inits,
            pattern_rewrites: self.pattern_rewrites,
            expr_rewrites: self.expr_rewrites,
            dereferences: self.dereferences,
            reference_assignments: self.reference_assignments,
            vec_elements: self.vec_elements,
            mutable_receiver_calls: self.mutable_receiver_calls,
            closure_signatures: self.closure_signatures,
            expr_types: self.expr_types,
            plain_expr_types: self.plain_expr_types,
            type_aliases: self
                .type_aliases
                .into_iter()
                .map(|(name, alias)| (name, (alias.generics, alias.target)))
                .collect(),
        }
    }

    fn preflight_validate_call(
        &mut self,
        target: &str,
        arg_types: &[String],
    ) -> PreflightCallResult {
        let Some((module, name, sig)) = self.resolve_preflight_callable(target) else {
            return PreflightCallResult {
                callable: None,
                diagnostics: self.take_preflight_diagnostics(),
            };
        };
        let arg_types = (arg_types.iter())
            .map(|ty| self.type_written_for_tool(ty, module.as_deref()))
            .collect::<Vec<_>>();

        if arg_types.len() != sig.params.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1214",
                    format!(
                        "call to '{}' expected {} argument(s), found {}",
                        preflight_render_target(module.as_deref(), &name),
                        sig.params.len(),
                        arg_types.len()
                    ),
                    self.file,
                    crate::span::Span::new(0, 0),
                )
                .with_help(
                    "adjust the provided argument type list to match the callable signature",
                ),
            );
            return PreflightCallResult {
                callable: Some(preflight_callable_from_sig(
                    module,
                    name,
                    &sig,
                    sig.params.clone(),
                    sig.ret.clone(),
                    BTreeMap::new(),
                )),
                diagnostics: self.take_preflight_diagnostics(),
            };
        }

        let generic_set = sig.generic_params.iter().cloned().collect::<BTreeSet<_>>();
        let mut generic_bindings = BTreeMap::new();
        for (expected_raw, found_raw) in sig.params.iter().zip(arg_types.iter()) {
            let expected_norm = self.normalize_type(expected_raw);
            let found_norm = self.normalize_type(found_raw);
            let _ = infer_generic_bindings(
                &expected_norm,
                &found_norm,
                &generic_set,
                &mut generic_bindings,
            );
        }

        let unresolved = sig
            .generic_params
            .iter()
            .filter(|generic| {
                generic_bindings
                    .get(*generic)
                    .map(|bound| contains_unresolved_type(bound))
                    .unwrap_or(true)
            })
            .cloned()
            .collect::<Vec<_>>();
        if !unresolved.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1212",
                    format!(
                        "cannot infer generic parameters for '{}': {}",
                        preflight_render_target(module.as_deref(), &name),
                        unresolved.join(", ")
                    ),
                    self.file,
                    crate::span::Span::new(0, 0),
                )
                .with_help(
                    "provide concrete argument types that fully specialize the callable signature",
                ),
            );
        }

        for (generic_name, bounds) in &sig.generic_bounds {
            let Some(bound_ty) = generic_bindings.get(generic_name) else {
                continue;
            };
            if contains_unresolved_type(bound_ty) {
                continue;
            }
            for bound_trait in bounds {
                let marker_failure = self.marker_trait_failure_reason(bound_trait, bound_ty);
                let implemented = self.type_satisfies_trait_bound(bound_trait, bound_ty);
                if !implemented {
                    let mut diag = Diagnostic::error(
                        "E1258",
                        format!(
                            "type '{}' does not satisfy trait bound '{}: {}'",
                            bound_ty, generic_name, bound_trait
                        ),
                        self.file,
                        crate::span::Span::new(0, 0),
                    );
                    if Self::is_auto_marker_trait(bound_trait) {
                        let reason = marker_failure.unwrap_or_else(|| {
                            format!("type '{}' is not {}", bound_ty, bound_trait)
                        });
                        diag = diag.with_help(reason);
                    } else if let Some(reason) = self.core_bound_failure(bound_trait, bound_ty) {
                        diag = diag.with_help(reason);
                    } else {
                        diag =
                            diag.with_help(format!("use a type that implements '{}'", bound_trait));
                    }
                    self.diagnostics.push(diag);
                }
            }
        }

        let instantiated_params = sig
            .params
            .iter()
            .map(|param| substitute_type_vars(param, &generic_bindings, &generic_set))
            .collect::<Vec<_>>();
        for (index, (expected, found)) in
            instantiated_params.iter().zip(arg_types.iter()).enumerate()
        {
            if !self.types_compatible(expected, found) {
                self.diagnostics.push(Diagnostic::error(
                    "E1214",
                    format!(
                        "argument {} to '{}' expected '{}', found '{}'",
                        index + 1,
                        preflight_render_target(module.as_deref(), &name),
                        expected,
                        found
                    ),
                    self.file,
                    crate::span::Span::new(0, 0),
                ));
            }
        }

        let return_type = substitute_type_vars(&sig.ret, &generic_bindings, &generic_set);
        let callable = preflight_callable_from_sig(
            module,
            name,
            &sig,
            instantiated_params,
            return_type,
            generic_bindings,
        );

        PreflightCallResult {
            callable: Some(callable),
            diagnostics: self.take_preflight_diagnostics(),
        }
    }

    fn preflight_validate_type(&mut self, ty: &str) -> PreflightTypeResult {
        let ty = &self.type_written_for_tool(ty, None);
        self.validate_preflight_type_repr(ty, crate::span::Span::new(0, 0));
        let diagnostics = self.take_preflight_diagnostics();
        let normalized_type = if diagnostics.iter().any(Diagnostic::is_error) {
            None
        } else {
            Some(self.normalize_type(ty))
        };
        PreflightTypeResult {
            normalized_type,
            modules: Vec::new(),
            diagnostics,
        }
    }

    fn validate_preflight_type_repr(&mut self, ty: &str, span: crate::span::Span) {
        let trimmed = ty.trim();
        if trimmed.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "E1228",
                "type expression must not be empty",
                self.file,
                span,
            ));
            return;
        }

        if let Some(trait_name) = parse_dyn_trait_name(trimmed) {
            let _ = self.validate_dyn_trait_object_safety(&trait_name, span);
            return;
        }

        let errors_before = self.error_count();
        self.check_written_type(trimmed, span);
        if self.error_count() > errors_before {
            return;
        }

        let base = canonical_builtin_type_name(base_type_name(trimmed));
        let args = extract_generic_args(trimmed).unwrap_or_default();

        if base == "Fn" {
            for arg in args {
                self.validate_preflight_type_repr(&arg, span);
            }
            return;
        }

        if preflight_builtin_type_known(base) {
            for arg in args {
                self.validate_preflight_type_repr(&arg, span);
            }
            return;
        }

        let unqualified = Self::unqualified_name(base);
        let known_alias =
            self.type_aliases.contains_key(base) || self.type_aliases.contains_key(unqualified);
        let known_struct = self.visible_struct_info(base).is_some()
            || self.visible_struct_info(unqualified).is_some();
        let known_enum =
            self.visible_enum_info(base).is_some() || self.visible_enum_info(unqualified).is_some();
        let known_trait = self.resolution.traits.contains_key(base)
            || self.resolution.traits.contains_key(unqualified);

        if !(known_alias || known_struct || known_enum || known_trait) {
            if self.report_crate_hidden_type(base, span) {
                return;
            }
            self.diagnostics.push(
                Diagnostic::error("E1228", format!("unknown type '{}'", base), self.file, span)
                    .with_help(
                        "use a builtin type, imported type alias, struct, enum, or dyn trait",
                    ),
            );
            return;
        }

        for arg in args {
            self.validate_preflight_type_repr(&arg, span);
        }
    }

    fn resolve_preflight_callable(
        &mut self,
        target: &str,
    ) -> Option<(Option<String>, String, FnSig)> {
        let normalized = target.replace("::", ".");
        let path = normalized
            .split('.')
            .map(str::trim)
            .filter(|segment| !segment.is_empty())
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>();

        let Some(name) = path.last().cloned() else {
            self.diagnostics.push(Diagnostic::error(
                "E1218",
                "call target must not be empty",
                self.file,
                crate::span::Span::new(0, 0),
            ));
            return None;
        };

        if path.len() > 1 {
            let module = path[..path.len() - 1].join(".");
            let Some(sig) = self
                .module_functions
                .get(&(module.clone(), name.clone()))
                .cloned()
                .or_else(|| self.functions.get(&name).cloned())
            else {
                self.diagnostics.push(Diagnostic::error(
                    "E1218",
                    format!("unknown callable '{}'", normalized),
                    self.file,
                    crate::span::Span::new(0, 0),
                ));
                return None;
            };
            return Some((Some(module), name, sig));
        }

        let candidate_modules = self
            .resolution
            .function_modules
            .get(&name)
            .map(|modules| modules.iter().cloned().collect::<Vec<_>>())
            .unwrap_or_default();

        if candidate_modules.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "E1218",
                format!("unknown callable '{}'", name),
                self.file,
                crate::span::Span::new(0, 0),
            ));
            return None;
        }

        if candidate_modules.len() > 1 {
            let mut modules = candidate_modules;
            modules.sort();
            self.diagnostics.push(
                Diagnostic::error(
                    "E2104",
                    format!("ambiguous callable '{}' from multiple modules", name),
                    self.file,
                    crate::span::Span::new(0, 0),
                )
                .with_help(format!(
                    "qualify the target with one of: {}",
                    modules.join(", ")
                )),
            );
            return None;
        }

        let module = candidate_modules.into_iter().next();
        let sig = if let Some(module_name) = module.as_ref() {
            self.module_functions
                .get(&(module_name.clone(), name.clone()))
                .cloned()
                .or_else(|| self.functions.get(&name).cloned())
        } else {
            self.functions.get(&name).cloned()
        };

        let Some(sig) = sig else {
            self.diagnostics.push(Diagnostic::error(
                "E1218",
                format!("unknown callable '{}'", name),
                self.file,
                crate::span::Span::new(0, 0),
            ));
            return None;
        };

        Some((module, name, sig))
    }

    fn take_preflight_diagnostics(&mut self) -> Vec<Diagnostic> {
        let mut diagnostics = std::mem::take(&mut self.diagnostics);
        diagnostics.sort_by(|lhs, rhs| {
            let lhs_span = lhs.spans.first().map(|span| (span.start, span.end));
            let rhs_span = rhs.spans.first().map(|span| (span.start, span.end));
            lhs.code
                .cmp(&rhs.code)
                .then(lhs.message.cmp(&rhs.message))
                .then(lhs_span.cmp(&rhs_span))
        });
        diagnostics
    }

    fn check_type_alias_item(&mut self, func: &ir::Function) {
        let target = self
            .types
            .get(&func.ret_type)
            .cloned()
            .unwrap_or_else(|| "<?>".to_string());
        self.check_generic_param_bounds(&func.generics, func.span);
        self.check_written_type(&target, func.span);
        if let Some(alias_name) = decode_internal_type_alias(&func.name) {
            if let Some(cycle) = self.type_alias_cycle(alias_name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1318",
                        format!(
                            "type alias '{}' is cyclic: {}",
                            alias_name,
                            cycle.join(" -> ")
                        ),
                        self.file,
                        func.span,
                    )
                    .with_help("make one alias in the cycle name a concrete type"),
                );
            }
        }
    }

    /// The path `start -> ... -> start` when expanding alias `start` (its
    /// target and every type argument in it) reaches `start` again; code
    /// generation expands aliases eagerly and cannot lower such an alias.
    fn type_alias_cycle(&self, start: &str) -> Option<Vec<String>> {
        fn referenced_aliases(checker: &Checker, alias: &str) -> Vec<String> {
            let Some(def) = checker.type_aliases.get(alias) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for word in def
                .target
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .filter(|word| !word.is_empty())
            {
                if def.generics.iter().any(|generic| generic == word) {
                    continue;
                }
                if checker.type_aliases.contains_key(word) && !out.iter().any(|seen| seen == word) {
                    out.push(word.to_string());
                }
            }
            out
        }

        let mut path = vec![start.to_string()];
        let mut visited = BTreeSet::new();
        let mut stack = vec![referenced_aliases(self, start)];
        while let Some(frame) = stack.last_mut() {
            let Some(next) = frame.pop() else {
                stack.pop();
                path.pop();
                continue;
            };
            if next == start {
                path.push(next);
                return Some(path);
            }
            if !visited.insert(next.clone()) {
                continue;
            }
            let children = referenced_aliases(self, &next);
            path.push(next);
            stack.push(children);
        }
        None
    }

    fn check_const_item(&mut self, func: &ir::Function) {
        let Some(const_name) = decode_internal_const(&func.name) else {
            return;
        };
        let declared_ty = self
            .types
            .get(&func.ret_type)
            .cloned()
            .unwrap_or_else(|| "<?>".to_string());
        self.check_written_type(&declared_ty, func.span);
        self.refuse_reference_constant(const_name, &declared_ty, func.span);
        let Some(expr) = &func.body.tail else {
            self.diagnostics.push(Diagnostic::error(
                "E1288",
                format!(
                    "const '{}' is missing an initializer expression",
                    const_name
                ),
                self.file,
                func.span,
            ));
            return;
        };

        let errors_before = self.error_count();
        self.validate_const_initializer(const_name, expr);

        let mut locals = BTreeMap::new();
        let mut ctx = ExprContext::default();
        self.in_compile_time_expr = true;
        let expr_ty = self.check_expr_with_expected(
            expr,
            &mut locals,
            &BTreeSet::new(),
            &mut ctx,
            true,
            Some(&declared_ty),
        );
        self.in_compile_time_expr = false;
        if !self.types_compatible(&declared_ty, &expr_ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1288",
                    format!(
                        "const '{}' expects type '{}', found '{}'",
                        const_name, declared_ty, expr_ty
                    ),
                    self.file,
                    func.span,
                )
                .with_help("make the const initializer type match its annotation"),
            );
        }
        if self.error_count() == errors_before {
            self.compile_time_evals.consts.insert(
                const_name.to_string(),
                PendingCompileTimeValue {
                    item_index: self.current_item_index,
                    context: format!("const '{}'", const_name),
                    expr: (**expr).clone(),
                    slot_ty: declared_ty,
                },
            );
        } else {
            self.compile_time_evals
                .blocked_consts
                .insert(const_name.to_string());
        }
    }

    fn error_count(&self) -> usize {
        self.diagnostics.iter().filter(|d| is_error(d)).count()
    }

    /// Whether `ty` is the type of a value whose own error is reported already.
    fn has_failed(&self, ty: &str) -> bool {
        ty == "<?>" && self.error_count() > 0
    }

    /// Evaluates every const initializer and struct field default that type
    /// checked cleanly, with the evaluator code generation uses: reports
    /// const dependency cycles (`E1316`) and values that cannot be computed
    /// (`E1317`: division by zero, overflow of the declared integer type,
    /// out-of-range shifts).
    fn evaluate_compile_time_values(&mut self) {
        let names = self
            .compile_time_evals
            .consts
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for name in names {
            self.evaluate_checked_const(&name, &mut Vec::new());
        }
        let defaults = std::mem::take(&mut self.compile_time_evals.field_defaults);
        for pending in defaults {
            self.evaluate_pending_compile_time_value(&pending, &mut Vec::new());
        }
        self.activate_module_file(None);
    }

    fn evaluate_checked_const(
        &mut self,
        name: &str,
        stack: &mut Vec<String>,
    ) -> Option<crate::const_eval::ConstValue> {
        if let Some(value) = self.compile_time_evals.values.get(name) {
            return value.clone();
        }
        if self.compile_time_evals.blocked_consts.contains(name) {
            return None;
        }
        if let Some(position) = stack.iter().position(|entry| entry == name) {
            let cycle = stack[position..].to_vec();
            let pending = self.compile_time_evals.consts.get(name).cloned()?;
            self.activate_item_file(pending.item_index);
            let mut path = cycle.clone();
            path.push(name.to_string());
            self.diagnostics.push(
                Diagnostic::error(
                    "E1316",
                    format!("cyclic const dependency: {}", path.join(" -> ")),
                    self.file,
                    pending.expr.span,
                )
                .with_help("give one of these constants an initializer that does not refer back to the others"),
            );
            for member in cycle {
                self.compile_time_evals.values.insert(member, None);
            }
            return None;
        }
        let pending = self.compile_time_evals.consts.get(name).cloned()?;
        stack.push(name.to_string());
        let value = self.evaluate_pending_compile_time_value(&pending, stack);
        stack.pop();
        // A cycle member was already recorded as failed while unwinding.
        if let Some(recorded) = self.compile_time_evals.values.get(name) {
            return recorded.clone();
        }
        self.compile_time_evals
            .values
            .insert(name.to_string(), value.clone());
        value
    }

    fn evaluate_pending_compile_time_value(
        &mut self,
        pending: &PendingCompileTimeValue,
        stack: &mut Vec<String>,
    ) -> Option<crate::const_eval::ConstValue> {
        use crate::const_eval::{self, ConstLookup};
        let slot_kind = const_eval::NumKind::from_type_name(&self.normalize_type(&pending.slot_ty));
        let result = {
            let mut lookup = |name: &str| {
                if !self.compile_time_evals.consts.contains_key(name)
                    && !self.compile_time_evals.blocked_consts.contains(name)
                {
                    return ConstLookup::Unknown;
                }
                match self.evaluate_checked_const(name, stack) {
                    Some(value) => ConstLookup::Value(value),
                    None => ConstLookup::Failed,
                }
            };
            const_eval::eval_expr(&pending.expr, slot_kind, &mut lookup)
        }
        .and_then(|value| match value {
            Some(value) => const_eval::fit_to_slot(value, slot_kind, pending.expr.span).map(Some),
            None => Ok(None),
        });
        match result {
            Ok(value) => value,
            Err(err) => {
                self.activate_item_file(pending.item_index);
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1317",
                        format!(
                            "{} cannot be evaluated at compile time: it {}",
                            pending.context,
                            err.message()
                        ),
                        self.file,
                        err.span,
                    )
                    .with_help(
                        "change the initializer so its value is defined and fits the declared type",
                    ),
                );
                None
            }
        }
    }

    fn validate_const_initializer(&mut self, const_name: &str, expr: &ir::Expr) {
        let context = format!("const '{}' initializer", const_name);
        self.validate_compile_time_expr(&context, expr);
    }

    fn validate_compile_time_expr(&mut self, context: &str, expr: &ir::Expr) {
        match &expr.kind {
            ir::ExprKind::Int(_, ..)
            | ir::ExprKind::Float(_, ..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit => {}
            ir::ExprKind::Var(name) => {
                if !self.const_types.contains_key(name) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1287",
                            format!(
                                "{} can only reference other constants, found '{}'",
                                context, name
                            ),
                            self.file,
                            expr.span,
                        )
                        .with_help("reference a previously declared const symbol"),
                    );
                }
            }
            ir::ExprKind::Unary { op, expr: inner } => match op {
                crate::ast::UnaryOp::Neg
                | crate::ast::UnaryOp::Not
                | crate::ast::UnaryOp::BitNot => {
                    self.validate_compile_time_expr(context, inner);
                }
            },
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.validate_compile_time_expr(context, lhs);
                self.validate_compile_time_expr(context, rhs);
            }
            ir::ExprKind::Call { .. } => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1287",
                        format!("{} cannot call functions at compile time", context),
                        self.file,
                        expr.span,
                    )
                    .with_help("use literals, operators, and other constants only"),
                );
            }
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1287",
                        format!(
                            "{} only supports literals, unary/binary operators, and const references",
                            context
                        ),
                        self.file,
                        expr.span,
                    )
                    .with_help("move non-constant logic into a function and assign its result at runtime"),
                );
            }
        }
    }

    fn check_function(&mut self, func: &ir::Function) {
        // The signature of a generated function is the one in the trait, which
        // `check_trait_signatures` checks. The limits of `async` are for a body.
        let has_own_signature = func.default_method.is_none();
        let has_own_body = func.default_method != ir::DefaultMethod::Inherited;
        self.inherited_from = self.enter_inherited_method(func);
        if let Some(receiver) = func.params.first().filter(|p| p.mutable_receiver) {
            if func.is_async && has_own_body {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1299",
                        format!(
                            "async method '{}' cannot take a `&mut self` receiver",
                            func.name
                        ),
                        self.file,
                        receiver.span,
                    )
                    .with_help(
                        "the caller's value may change or go away while the future is pending; take `self` and return the updated value",
                    ),
                );
            }
        }
        let previous_enforce = self.enforce_import_visibility;
        let previous_function = self.current_function.clone();
        let previous_module = self.current_module.clone();
        let previous_async = self.current_function_is_async;
        let previous_unsafe = self.current_function_is_unsafe;
        let previous_generics = std::mem::replace(
            &mut self.current_function_generics,
            func.generics.iter().map(|g| g.name.clone()).collect(),
        );
        let previous_ret = self.current_function_ret_type.clone();
        let previous_unsafe_depth = self.unsafe_depth;
        let previous_match_arm_fixes = std::mem::take(&mut self.pending_match_arm_fixes);
        self.enforce_import_visibility = self.should_enforce_import_visibility(func.symbol);
        self.current_module = self
            .function_module_by_symbol
            .get(&func.symbol)
            .cloned()
            .or_else(|| self.resolution.entry_module.clone())
            .or_else(|| Some("<root>".to_string()));
        let active_module = self.current_module.clone();
        self.activate_module_file(active_module.as_deref());
        let current_function_key = self.current_function_key_for(&func.name);
        self.current_function = Some(current_function_key.clone());
        self.current_function_is_async = func.is_async;
        self.current_function_is_unsafe = func.is_unsafe;
        self.unsafe_depth = 0;
        self.call_graph
            .entry(current_function_key.clone())
            .or_default();
        self.function_spans.insert(
            current_function_key.clone(),
            FunctionSpanInfo {
                file: self.file.to_string(),
                function_span: func.span,
                body_span: func.body.span,
            },
        );
        self.current_param_positions.clear();

        let declared_effects: BTreeSet<String> = func.effects.iter().cloned().collect();
        let mut locals = BTreeMap::new();
        for (idx, param) in func.params.iter().enumerate() {
            let param_ty = self
                .types
                .get(&param.ty)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            if has_own_signature {
                self.check_written_type(&param_ty, param.span);
            }
            if func.is_async && has_own_body {
                self.refuse_async_reference(&func.name, &param.name, &param_ty, param.span);
            }
            if contains_unresolved_type(&param_ty) {
                self.hole_function_symbols
                    .insert(func.name.clone(), func.symbol);
                let key = (func.name.clone(), idx);
                self.fn_param_holes
                    .entry(key.clone())
                    .or_insert(DeferredHole {
                        file: self.file.to_string(),
                        span: param.span,
                        context: format!("parameter '{}' in function '{}'", param.name, func.name),
                    });
                self.fn_param_inferred
                    .entry(key)
                    .or_insert_with(|| param_ty.clone());
            }
            self.current_param_positions.insert(param.name.clone(), idx);
            locals.insert(param.name.clone(), param_ty);
        }

        let ret_type = self
            .types
            .get(&func.ret_type)
            .cloned()
            .unwrap_or_else(|| "<?>".to_string());
        if contains_unresolved_type(&ret_type) {
            self.hole_function_symbols
                .insert(func.name.clone(), func.symbol);
            self.fn_return_holes
                .entry(func.name.clone())
                .or_insert(DeferredHole {
                    file: self.file.to_string(),
                    span: func.span,
                    context: format!("return type in function '{}'", func.name),
                });
            self.fn_return_inferred
                .entry(func.name.clone())
                .or_insert_with(|| ret_type.clone());
        }
        self.current_function_ret_type = Some(ret_type.clone());
        if has_own_signature {
            self.check_written_type(&ret_type, func.span);
            self.refuse_reference_result(&func.name, &ret_type, func.span);
        }

        if func.is_extern {
            self.check_extern_function_signature(func, &ret_type, &locals);
            self.effect_usage
                .insert(current_function_key.clone(), BTreeSet::new());
            self.current_param_positions.clear();
            self.enforce_import_visibility = previous_enforce;
            self.current_function = previous_function;
            self.current_module = previous_module;
            self.current_function_is_async = previous_async;
            self.current_function_is_unsafe = previous_unsafe;
            self.current_function_generics = previous_generics.clone();
            self.current_function_ret_type = previous_ret;
            self.unsafe_depth = previous_unsafe_depth;
            return;
        }

        if func.is_intrinsic {
            self.check_intrinsic_function_signature(func);
            self.effect_usage
                .insert(current_function_key.clone(), BTreeSet::new());
            self.current_param_positions.clear();
            self.enforce_import_visibility = previous_enforce;
            self.current_function = previous_function;
            self.current_module = previous_module;
            self.current_function_is_async = previous_async;
            self.current_function_is_unsafe = previous_unsafe;
            self.current_function_generics = previous_generics.clone();
            self.current_function_ret_type = previous_ret;
            self.unsafe_depth = previous_unsafe_depth;
            return;
        }

        if has_own_signature {
            self.check_generic_param_bounds(&func.generics, func.span);
        }

        // Each written clause must be `Bool` on its own (#504); the folded
        // `&&` that joins repeated clauses is not checked as one operator.
        for requires in func.requires_clauses() {
            let mut contract_ctx = ExprContext::default();
            let ty = self.check_expr(
                requires,
                &mut locals.clone(),
                &declared_effects,
                &mut contract_ctx,
                true,
            );
            if self.normalize_type(&ty) != "Bool" {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1200",
                        "requires contract must have type Bool",
                        self.file,
                        requires.span,
                    )
                    .with_help(format!("found `{}`", ty)),
                );
            }
        }

        for ensures in func.ensures_clauses() {
            let mut contract_locals = locals.clone();
            contract_locals.insert("result".to_string(), ret_type.clone());
            let mut contract_ctx = ExprContext::default();
            let ty = self.check_expr(
                ensures,
                &mut contract_locals,
                &declared_effects,
                &mut contract_ctx,
                true,
            );
            if self.normalize_type(&ty) != "Bool" {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1201",
                        "ensures contract must have type Bool",
                        self.file,
                        ensures.span,
                    )
                    .with_help(format!("found `{}`", ty)),
                );
            }
        }

        let mut body_ctx = ExprContext {
            fn_ret: Some(ret_type.clone()),
            ..ExprContext::default()
        };
        let previous_total = self.total.take();
        if func.is_total {
            self.begin_total_function(func);
        }
        let body_ty = self.check_block(
            &func.body,
            &mut locals,
            &ret_type,
            &declared_effects,
            &mut body_ctx,
            false,
        );
        self.total = previous_total;
        let match_arm_fixes =
            std::mem::replace(&mut self.pending_match_arm_fixes, previous_match_arm_fixes);
        // Inserted `unreachable(..)` arms need the `panic` effect.
        let arms_need_panic = !match_arm_fixes.is_empty() && !declared_effects.contains("panic");
        if contains_unresolved_type(&ret_type) {
            self.observe_fn_return_hole(&func.name, &body_ty);
        }
        self.check_mutability(func);
        self.check_resource_protocols(func);

        if !self.types_compatible(&ret_type, &body_ty) {
            self.push_type_mismatch(
                &ret_type,
                &body_ty,
                Diagnostic::error(
                    "E1202",
                    format!(
                        "function '{}' returns '{}', but body has type '{}'",
                        func.name, ret_type, body_ty
                    ),
                    self.file,
                    func.body.span,
                )
                .with_help("make the block tail expression match the return type"),
            );
        }

        // A total function reports `panic` and `diverge` as E2012/E2014
        // instead: declaring them would not make it total.
        let undeclared = body_ctx
            .effects_used
            .difference(&declared_effects)
            .filter(|effect| !(func.is_total && crate::effects::is_control_effect(effect)))
            .cloned()
            .collect::<Vec<_>>();
        if !undeclared.is_empty() {
            let missing = undeclared;
            let mut required_effects = declared_effects.clone();
            required_effects.extend(body_ctx.effects_used.iter().cloned());

            let mut diagnostic = Diagnostic::error(
                "E2001",
                format!(
                    "function '{}' uses undeclared effects: {}",
                    func.name,
                    missing.join(", ")
                ),
                self.file,
                func.span,
            )
            .with_help(format!(
                "declare `effects {{ {} }}` on the function",
                missing.join(", ")
            ));

            if let Some(source) = self.source.as_deref() {
                if let Some(fix) = self.effect_declaration_fix(
                    &func.name,
                    source,
                    func.span,
                    func.body.span,
                    &required_effects,
                ) {
                    diagnostic = diagnostic.with_fix(fix);
                }
            }

            self.diagnostics.push(diagnostic);
        }

        if arms_need_panic {
            for span in match_arm_fixes {
                self.match_arm_panic_sites.push((
                    current_function_key.clone(),
                    self.file.to_string(),
                    span,
                ));
            }
        }

        self.effect_usage
            .insert(current_function_key.clone(), body_ctx.effects_used);

        let param_inferred = (0..func.params.len())
            .map(|idx| {
                self.fn_param_inferred
                    .get(&(func.name.clone(), idx))
                    .cloned()
            })
            .collect::<Vec<_>>();
        let return_inferred = self.fn_return_inferred.get(&func.name).cloned();
        if let Some(sig) = self.functions.get_mut(&func.name) {
            for (idx, inferred) in param_inferred.into_iter().enumerate() {
                if let Some(inferred) = inferred {
                    sig.params[idx] = merge_types(&sig.params[idx], &inferred);
                }
            }
            if let Some(inferred_ret) = return_inferred {
                sig.ret = merge_types(&sig.ret, &inferred_ret);
            }
        }

        self.current_param_positions.clear();
        self.enforce_import_visibility = previous_enforce;
        self.current_function = previous_function;
        self.current_module = previous_module;
        self.current_function_is_async = previous_async;
        self.current_function_is_unsafe = previous_unsafe;
        self.current_function_generics = previous_generics;
        self.current_function_ret_type = previous_ret;
        self.unsafe_depth = previous_unsafe_depth;
    }

    fn should_enforce_import_visibility(&self, function_symbol: ir::SymbolId) -> bool {
        let Some(function_module) = self.function_module_by_symbol.get(&function_symbol) else {
            return true;
        };
        match self.resolution.entry_module.as_deref() {
            Some(entry_module) => function_module == entry_module,
            None => function_module == "<root>",
        }
    }

    fn module_matches_current(&self, module: &str) -> bool {
        self.current_module.as_deref() == Some(module)
    }

    fn current_module_name(&self) -> String {
        self.current_module
            .clone()
            .or_else(|| self.resolution.entry_module.clone())
            .unwrap_or_else(|| ROOT_MODULE.to_string())
    }

    fn imports_for_current_module(&self) -> &BTreeSet<String> {
        let module = self.current_module_name();
        self.resolution
            .module_imports
            .get(&module)
            .unwrap_or(&self.resolution.imports)
    }

    fn module_aliases_for_current_module(&self) -> Option<&BTreeMap<String, String>> {
        let module = self.current_module_name();
        self.resolution.module_import_aliases.get(&module)
    }

    fn ambiguous_aliases_for_current_module(&self) -> Option<&BTreeSet<String>> {
        let module = self.current_module_name();
        self.resolution.module_ambiguous_import_aliases.get(&module)
    }

    /// Applies the shadowing order for an unqualified name visible from
    /// several modules: a definition in the current module wins, then a
    /// definition in a non-std (user or package) module, and only then std.
    /// More than one candidate at the winning level stays ambiguous.
    fn prefer_local_callable_modules(&self, candidates: Vec<String>) -> Vec<String> {
        if candidates.len() <= 1 {
            return candidates;
        }
        let local = candidates
            .iter()
            .filter(|module| self.module_matches_current(module))
            .cloned()
            .collect::<Vec<_>>();
        if !local.is_empty() {
            return local;
        }
        let user = candidates
            .iter()
            .filter(|module| !is_std_module_name(module))
            .cloned()
            .collect::<Vec<_>>();
        if !user.is_empty() {
            return user;
        }
        candidates
    }

    fn module_is_imported_in_current_scope(&self, module: &str) -> bool {
        self.module_matches_current(module) || self.imports_for_current_module().contains(module)
    }

    fn qualified_function_key(module: &str, name: &str) -> String {
        if module == "<root>" {
            name.to_string()
        } else {
            format!("{module}::{name}")
        }
    }

    fn current_function_key_for(&self, name: &str) -> String {
        let module = self.current_module.as_deref().unwrap_or("<root>");
        Self::qualified_function_key(module, name)
    }

    /// Looks up the signature for a call-graph key built by
    /// `qualified_function_key`: `module::name` for module functions, a bare
    /// name for root-module functions. `name` may itself contain `::` for
    /// methods (`Type::method`), so the module is split off at the first
    /// `::`, and a key that is not module-qualified is tried as a root-module
    /// function or method name. There is no fallback to an unrelated
    /// function that merely shares the final name segment.
    fn fn_sig_for_key(&self, key: &str) -> Option<&FnSig> {
        if let Some((module, name)) = key.split_once("::") {
            if let Some(sig) = self
                .module_functions
                .get(&(module.to_string(), name.to_string()))
            {
                return Some(sig);
            }
        }
        self.module_functions
            .get(&("<root>".to_string(), key.to_string()))
            .or_else(|| self.functions.get(key))
    }

    fn resolution_has_function_key(&self, key: &str) -> bool {
        if let Some((module, name)) = key.split_once("::") {
            if self
                .resolution
                .module_function_infos
                .contains_key(&(module.to_string(), name.to_string()))
            {
                return true;
            }
        }
        self.resolution
            .module_function_infos
            .contains_key(&("<root>".to_string(), key.to_string()))
            || self.resolution.functions.contains_key(key)
    }

    /// Package that declares `module`. `None` for std modules (exempt from
    /// package boundaries) and for programs not loaded as a package.
    fn package_of_module(&self, module: &str) -> Option<&str> {
        self.resolution
            .module_packages
            .get(module)
            .map(String::as_str)
    }

    fn current_package(&self) -> Option<&str> {
        let module = self.current_module_name();
        self.resolution
            .module_packages
            .get(&module)
            .map(String::as_str)
    }

    /// Whether `owner_module` belongs to the package of the module being
    /// checked. Without package information there is one package.
    fn module_in_current_package(&self, owner_module: &str) -> bool {
        match (self.package_of_module(owner_module), self.current_package()) {
            (Some(owner), Some(current)) => owner == current,
            _ => true,
        }
    }

    /// `pub` reaches every module, `pub(crate)` the modules of the declaring
    /// package, and a private item only its own module.
    fn visibility_allows_cross_module_access(
        &self,
        owner_module: &str,
        visibility: Visibility,
    ) -> bool {
        match visibility {
            Visibility::Public => true,
            Visibility::Crate => self.module_in_current_package(owner_module),
            Visibility::Private => false,
        }
    }

    /// A `pub(crate)` item of another package: it exists, but the package
    /// boundary hides it from the module being checked.
    fn crate_item_outside_package(&self, owner_module: &str, visibility: Visibility) -> bool {
        visibility == Visibility::Crate
            && !self.module_matches_current(owner_module)
            && !self.module_in_current_package(owner_module)
    }

    fn function_is_accessible_from_current(&self, module: &str, info: &FunctionInfo) -> bool {
        self.module_matches_current(module)
            || self.visibility_allows_cross_module_access(module, info.visibility)
    }

    fn field_is_accessible_from_current(&self, owner_module: &str, visibility: Visibility) -> bool {
        self.module_matches_current(owner_module)
            || self.visibility_allows_cross_module_access(owner_module, visibility)
    }

    /// E2102 for a `pub(crate)` item (`kind` is `symbol`, `type`, `trait`,
    /// `field` or `enum`) used from another package.
    fn crate_boundary_diagnostic(
        &self,
        kind: &str,
        owner_module: &str,
        item: &str,
        span: crate::span::Span,
    ) -> Diagnostic {
        let owner_package = self.package_of_module(owner_module).unwrap_or("<unknown>");
        let current_package = self.current_package().unwrap_or("<unknown>");
        Diagnostic::error(
            "E2102",
            format!(
                "{kind} '{item}' is `pub(crate)` in package '{owner_package}' and not accessible from package '{current_package}'"
            ),
            self.file,
            span,
        )
        .with_help(format!(
            "`pub(crate)` items are visible only inside their own package; mark '{item}' as `pub` to use it from package '{current_package}'"
        ))
    }

    /// E2102 for a function or method that is not accessible from the
    /// current module: private to another module, or `pub(crate)` in
    /// another package.
    fn inaccessible_function_diagnostic(
        &self,
        module: &str,
        name: &str,
        visibility: Visibility,
        span: crate::span::Span,
    ) -> Diagnostic {
        if self.crate_item_outside_package(module, visibility) {
            return self.crate_boundary_diagnostic(
                "symbol",
                module,
                &format!("{module}.{name}"),
                span,
            );
        }
        Diagnostic::error(
            "E2102",
            format!("symbol '{module}.{name}' is private and not accessible from this module"),
            self.file,
            span,
        )
        .with_help(format!(
            "mark '{module}.{name}' as `pub fn` or call it within module '{module}'."
        ))
    }

    /// E2102 for a struct field that is not accessible from the current
    /// module: private to another module, or `pub(crate)` in another package.
    fn inaccessible_field_diagnostic(
        &self,
        owner_module: &str,
        struct_name: &str,
        field: &str,
        visibility: Visibility,
        span: crate::span::Span,
    ) -> Diagnostic {
        if self.crate_item_outside_package(owner_module, visibility) {
            return self.crate_boundary_diagnostic(
                "field",
                owner_module,
                &format!("{struct_name}.{field}"),
                span,
            );
        }
        Diagnostic::error(
            "E2102",
            format!("field '{struct_name}.{field}' is private and not accessible from this module"),
            self.file,
            span,
        )
        .with_help(format!(
            "mark '{struct_name}.{field}' as `pub` or access it within module '{owner_module}'."
        ))
    }

    /// The `pub(crate)` struct or enum of another package that a type name
    /// would resolve to if the package boundary did not hide it. Used to
    /// report E2102 instead of "unknown type" for such names.
    fn crate_hidden_type(&self, name: &str) -> Option<(String, String)> {
        let base = base_type_name(name);
        let (qualifier, short) = match base.rsplit_once('.') {
            Some((module, short)) => (Some(module), short),
            None => (None, base),
        };
        let mut modules = match qualifier {
            Some(module) => vec![self
                .resolve_qualifier_module(
                    &module.split('.').map(str::to_string).collect::<Vec<_>>(),
                )
                .unwrap_or_else(|| module.to_string())],
            None => {
                let mut modules = vec![self.current_module_name()];
                modules.extend(self.imports_for_current_module().iter().cloned());
                modules
            }
        };
        modules.dedup();
        for module in modules {
            let separated = self.separated_types.get(short);
            let own = separated.and_then(|modules| modules.get(&module));
            let key = (
                module.clone(),
                own.map_or(short, String::as_str).to_string(),
            );
            let visibility = self
                .resolution
                .module_struct_infos
                .get(&key)
                .map(|info| info.visibility)
                .or_else(|| {
                    self.resolution
                        .module_enum_infos
                        .get(&key)
                        .map(|info| info.visibility)
                });
            if let Some(visibility) = visibility {
                if self.crate_item_outside_package(&module, visibility) {
                    return Some((module, short.to_string()));
                }
            }
        }
        None
    }

    /// Reports E2102 when `name` is a `pub(crate)` struct or enum of another
    /// package. Returns whether it reported.
    fn report_crate_hidden_type(&mut self, name: &str, span: crate::span::Span) -> bool {
        let Some((module, short)) = self.crate_hidden_type(name) else {
            return false;
        };
        let diagnostic =
            self.crate_boundary_diagnostic("type", &module, &format!("{module}.{short}"), span);
        self.diagnostics.push(diagnostic);
        true
    }

    /// Reports E2102 when every trait named `trait_name` is `pub(crate)` in
    /// another package. Traits resolve by name, so a trait of that name that
    /// the current module may use wins. Returns whether it reported.
    fn report_crate_hidden_trait(&mut self, trait_name: &str, span: crate::span::Span) -> bool {
        if self.current_package().is_none() {
            return false;
        }
        let short = Self::unqualified_name(trait_name);
        let mut hidden_module = None;
        for (index, item) in self.program.items.iter().enumerate() {
            let ir::Item::Trait(trait_def) = item else {
                continue;
            };
            if trait_def.name != short {
                continue;
            }
            let module = self.module_name_for_item(index);
            if !self.crate_item_outside_package(&module, trait_def.visibility) {
                return false;
            }
            hidden_module.get_or_insert(module);
        }
        let Some(module) = hidden_module else {
            return false;
        };
        let diagnostic =
            self.crate_boundary_diagnostic("trait", &module, &format!("{module}.{short}"), span);
        self.diagnostics.push(diagnostic);
        true
    }

    /// Reports E2102 when the enum variant `name` (`Variant` or
    /// `Enum::Variant`) exists only in `pub(crate)` enums of other packages.
    /// Expressions name variants of imported modules only; a pattern names a
    /// variant of the scrutinee's enum wherever it is declared
    /// (`imported_only` false). Returns whether it reported.
    fn report_crate_hidden_variant(
        &mut self,
        name: &str,
        imported_only: bool,
        span: crate::span::Span,
    ) -> bool {
        let (enum_filter, variant) = match split_variant_path(name) {
            Some((enum_name, variant)) => (Some(enum_name), variant),
            None => (None, name),
        };
        let mut imported = BTreeSet::from([self.current_module_name()]);
        imported.extend(self.imports_for_current_module().iter().cloned());
        let hidden = self
            .resolution
            .module_enum_infos
            .iter()
            .find(|((module, enum_name), info)| {
                (!imported_only || imported.contains(module))
                    && info.variants.contains_key(variant)
                    && enum_filter.is_none_or(|filter| {
                        Self::unqualified_name(filter) == Self::unqualified_name(enum_name)
                    })
                    && self.crate_item_outside_package(module, info.visibility)
            })
            .map(|((module, enum_name), _)| (module.clone(), enum_name.clone()));
        let Some((module, enum_name)) = hidden else {
            return false;
        };
        let diagnostic =
            self.crate_boundary_diagnostic("enum", &module, &format!("{module}.{enum_name}"), span);
        self.diagnostics.push(diagnostic);
        true
    }

    fn visible_struct_candidates(&self, name: &str) -> Vec<&StructInfo> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();

        if let Some((module, short)) = name.rsplit_once('.') {
            if let Some(info) = self
                .resolution
                .module_struct_infos
                .get(&(module.to_string(), short.to_string()))
            {
                if self.field_is_accessible_from_current(&info.module, info.visibility) {
                    out.push(info);
                }
            }
            return out;
        }

        let short = Self::unqualified_name(name);
        let current = self.current_module_name();
        if let Some(info) = self
            .resolution
            .module_struct_infos
            .get(&(current.clone(), short.to_string()))
        {
            if self.field_is_accessible_from_current(&info.module, info.visibility) {
                seen.insert(info.symbol);
                out.push(info);
            }
        }

        for module in self.imports_for_current_module() {
            if let Some(info) = self
                .resolution
                .module_struct_infos
                .get(&(module.clone(), short.to_string()))
            {
                if self.field_is_accessible_from_current(&info.module, info.visibility)
                    && seen.insert(info.symbol)
                {
                    out.push(info);
                }
            }
        }

        if out.is_empty() {
            if let Some(info) = self.resolution.structs.get(short) {
                if self.field_is_accessible_from_current(&info.module, info.visibility) {
                    out.push(info);
                }
            }
        }

        out
    }

    fn visible_enum_candidates(&self, name: &str) -> Vec<&EnumInfo> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();

        if let Some((module, short)) = name.rsplit_once('.') {
            if let Some(info) = self
                .resolution
                .module_enum_infos
                .get(&(module.to_string(), short.to_string()))
            {
                if self.field_is_accessible_from_current(&info.module, info.visibility) {
                    out.push(info);
                }
            }
            return out;
        }

        let short = Self::unqualified_name(name);
        let current = self.current_module_name();
        if let Some(info) = self
            .resolution
            .module_enum_infos
            .get(&(current.clone(), short.to_string()))
        {
            if self.field_is_accessible_from_current(&info.module, info.visibility) {
                seen.insert(info.symbol);
                out.push(info);
            }
        }

        for module in self.imports_for_current_module() {
            if let Some(info) = self
                .resolution
                .module_enum_infos
                .get(&(module.clone(), short.to_string()))
            {
                if self.field_is_accessible_from_current(&info.module, info.visibility)
                    && seen.insert(info.symbol)
                {
                    out.push(info);
                }
            }
        }

        if out.is_empty() {
            if let Some(info) = self.resolution.enums.get(short) {
                if self.field_is_accessible_from_current(&info.module, info.visibility) {
                    out.push(info);
                }
            }
        }

        out
    }

    fn visible_struct_info(&self, name: &str) -> Option<&StructInfo> {
        self.visible_struct_candidates(name).into_iter().next()
    }

    fn visible_enum_info(&self, name: &str) -> Option<&EnumInfo> {
        self.visible_enum_candidates(name).into_iter().next()
    }

    fn is_user_written_intrinsic_use(&self, name: &str, span: crate::span::Span) -> bool {
        if !name.starts_with("aic_") {
            return false;
        }
        if self
            .current_module
            .as_deref()
            .map(|module| module == "std" || module.starts_with("std."))
            .unwrap_or(false)
        {
            return false;
        }
        let Some(source) = self.source.as_ref() else {
            return true;
        };
        if span.end > source.len() || span.start >= span.end {
            return true;
        }
        source[span.start..span.end].contains(name)
    }

    fn is_compiler_internal_intrinsic_use(&self, name: &str, span: crate::span::Span) -> bool {
        name.starts_with("aic_") && !self.is_user_written_intrinsic_use(name, span)
    }

    fn has_named_call_args(arg_names: &[Option<String>]) -> bool {
        !arg_names.is_empty() && arg_names.iter().any(|name| name.is_some())
    }

    fn call_arg_name<'b>(arg_names: &'b [Option<String>], idx: usize) -> Option<&'b str> {
        if idx < arg_names.len() {
            return arg_names.get(idx).and_then(|name| name.as_deref());
        }
        None
    }

    fn levenshtein_distance(a: &str, b: &str) -> usize {
        let a_chars = a.chars().collect::<Vec<_>>();
        let b_chars = b.chars().collect::<Vec<_>>();
        let mut prev = (0..=b_chars.len()).collect::<Vec<_>>();
        let mut curr = vec![0usize; b_chars.len() + 1];

        for (i, ca) in a_chars.iter().enumerate() {
            curr[0] = i + 1;
            for (j, cb) in b_chars.iter().enumerate() {
                let cost = if ca == cb { 0 } else { 1 };
                curr[j + 1] = (curr[j] + 1).min(prev[j + 1] + 1).min(prev[j] + cost);
            }
            std::mem::swap(&mut prev, &mut curr);
        }
        prev[b_chars.len()]
    }

    fn closest_parameter_name<'b>(
        &self,
        candidate: &str,
        param_names: &'b [String],
    ) -> Option<&'b str> {
        param_names
            .iter()
            .map(|name| (name.as_str(), Self::levenshtein_distance(candidate, name)))
            .min_by_key(|(_, distance)| *distance)
            .and_then(|(name, distance)| if distance <= 3 { Some(name) } else { None })
    }

    fn build_call_arg_plan(
        &mut self,
        rendered_path: &str,
        param_names: &[String],
        args: &[ir::Expr],
        arg_names: &[Option<String>],
        span: crate::span::Span,
    ) -> (Vec<Option<usize>>, Vec<Option<usize>>) {
        let mut param_to_arg = vec![None; param_names.len()];
        let mut arg_to_param = vec![None; args.len()];

        if !Self::has_named_call_args(arg_names) {
            for idx in 0..args.len().min(param_names.len()) {
                param_to_arg[idx] = Some(idx);
                arg_to_param[idx] = Some(idx);
            }
            return (param_to_arg, arg_to_param);
        }

        let mut saw_named = false;
        for arg_idx in 0..args.len() {
            let named = Self::call_arg_name(arg_names, arg_idx);
            match named {
                Some(name) => {
                    saw_named = true;
                    let Some(param_idx) = param_names.iter().position(|param| param == name) else {
                        let mut diag = Diagnostic::error(
                            "E1213",
                            format!(
                                "unknown named argument '{}' in call to '{}'",
                                name, rendered_path
                            ),
                            self.file,
                            args[arg_idx].span,
                        )
                        .with_help(format!("valid parameter names: {}", param_names.join(", ")));
                        if let Some(suggested) = self.closest_parameter_name(name, param_names) {
                            diag = diag.with_help(format!("did you mean '{}' ?", suggested));
                        }
                        self.diagnostics.push(diag);
                        continue;
                    };

                    if let Some(previous_arg) = param_to_arg[param_idx] {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1213",
                                format!(
                                    "parameter '{}' is provided more than once in call to '{}'",
                                    name, rendered_path
                                ),
                                self.file,
                                args[arg_idx].span,
                            )
                            .with_help(format!(
                                "remove duplicate assignment for parameter '{}' (first provided at argument {})",
                                name,
                                previous_arg + 1
                            )),
                        );
                        continue;
                    }

                    param_to_arg[param_idx] = Some(arg_idx);
                    arg_to_param[arg_idx] = Some(param_idx);
                }
                None => {
                    if saw_named {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1092",
                                "positional arguments cannot follow named arguments",
                                self.file,
                                args[arg_idx].span,
                            )
                            .with_help("place positional arguments first, then named arguments"),
                        );
                        continue;
                    }
                    if arg_idx < param_names.len() {
                        param_to_arg[arg_idx] = Some(arg_idx);
                        arg_to_param[arg_idx] = Some(arg_idx);
                    }
                }
            }
        }

        for (param_idx, mapped) in param_to_arg.iter().enumerate() {
            if mapped.is_none() && args.len() <= param_names.len() {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1213",
                        format!(
                            "missing argument for parameter '{}' in call to '{}'",
                            param_names[param_idx], rendered_path
                        ),
                        self.file,
                        span,
                    )
                    .with_help(format!("provide a value for '{}'", param_names[param_idx])),
                );
            }
        }

        (param_to_arg, arg_to_param)
    }

    fn maybe_record_named_call_order(
        &mut self,
        node: ir::NodeId,
        args_len: usize,
        arg_names: &[Option<String>],
        param_to_arg: &[Option<usize>],
    ) {
        if !Self::has_named_call_args(arg_names) {
            return;
        }
        if args_len != param_to_arg.len() {
            return;
        }
        let mut order = Vec::with_capacity(param_to_arg.len());
        for mapped in param_to_arg {
            let Some(arg_idx) = mapped else {
                return;
            };
            order.push(*arg_idx);
        }
        self.call_arg_orders.insert(node, order);
    }

    fn check_extern_function_signature(
        &mut self,
        func: &ir::Function,
        ret_type: &str,
        locals: &BTreeMap<String, String>,
    ) {
        match func.extern_abi.as_deref() {
            Some("C") => {}
            Some(other) => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E2120",
                        format!(
                            "unsupported extern ABI '{}' on function '{}'",
                            other, func.name
                        ),
                        self.file,
                        func.span,
                    )
                    .with_help("use `extern \"C\" fn ...;` for currently supported native interop"),
                );
            }
            None => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E2120",
                        format!(
                            "extern function '{}' is missing an ABI declaration",
                            func.name
                        ),
                        self.file,
                        func.span,
                    )
                    .with_help("declare extern functions as `extern \"C\" fn ...;`"),
                );
            }
        }

        // `effects { ... }` is part of an extern signature (E2010 makes it
        // mandatory); everything else must stay on wrapper functions.
        if func.is_async
            || !func.generics.is_empty()
            || !func.capabilities.is_empty()
            || func.requires.is_some()
            || func.ensures.is_some()
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "E2121",
                    format!(
                        "extern function '{}' must be a plain signature without async/generics/capabilities/contracts",
                        func.name
                    ),
                    self.file,
                    func.span,
                )
                .with_help("declare the raw extern signature, then add a separate wrapper function"),
            );
        }

        for param in &func.params {
            let ty = locals
                .get(&param.name)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            if !is_c_abi_compatible_extern_param_type(&ty) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E2123",
                        format!(
                            "extern function '{}' parameter '{}' has unsupported C ABI type '{}'",
                            func.name, param.name, ty
                        ),
                        self.file,
                        param.span,
                )
                .with_help(
                        "supported extern C parameter types are fixed-width scalars, Bool, Float32/Float64/Float, Char, String, and ()",
                    ),
                );
            }
        }
        if !is_c_abi_compatible_extern_return_type(ret_type) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E2123",
                    format!(
                        "extern function '{}' return type '{}' is not C ABI-compatible",
                        func.name, ret_type
                    ),
                    self.file,
                    func.span,
                )
                .with_help(
                    "use a supported raw extern C return type such as fixed-width scalars, Bool, Float32/Float64/Float, Char, String, or ()",
                ),
            );
        }
    }

    fn check_intrinsic_function_signature(&mut self, func: &ir::Function) {
        match func.intrinsic_abi.as_deref() {
            Some("runtime") => self.check_intrinsic_lowering(func),
            Some(other) => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E2121",
                        format!(
                            "unsupported intrinsic ABI '{}' on function '{}'",
                            other, func.name
                        ),
                        self.file,
                        func.span,
                    )
                    .with_help("use `intrinsic fn ...;` declarations with the default runtime ABI"),
                );
            }
            None => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E2121",
                        format!(
                            "intrinsic function '{}' is missing runtime ABI metadata",
                            func.name
                        ),
                        self.file,
                        func.span,
                    )
                    .with_help("rebuild IR from source so intrinsic ABI metadata is encoded"),
                );
            }
        }

        if func.is_async
            || !func.capabilities.is_empty()
            || func.requires.is_some()
            || func.ensures.is_some()
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "E2121",
                    format!(
                        "intrinsic function '{}' must be a plain declaration without async/capabilities/contracts",
                        func.name
                    ),
                    self.file,
                    func.span,
                )
                .with_help(
                    "declare intrinsic bindings as `intrinsic fn name(...) -> Ret effects { ... };`",
                ),
            );
        }
    }

    /// Records the concrete type of each argument of a generic call that
    /// still had holes when it was checked (`mk(None)` once `T` is fixed by
    /// another argument or the expected result type), so code generation
    /// lowers the argument as the instance the checker chose. The same holds
    /// for a literal with the type that an earlier argument gave `T`
    /// (`pick(int32s, 7)`), and for a container whose type the parameter gives:
    /// `Some(square)` for an `Option[dyn Shape]`.
    fn record_generic_argument_hints(
        &mut self,
        generic_set: &BTreeSet<String>,
        generic_bindings: &BTreeMap<String, String>,
        args: &[ir::Expr],
        arg_types: &[String],
        arg_to_param: &[Option<usize>],
        params: &[String],
    ) {
        for (arg_idx, arg) in args.iter().enumerate() {
            let Some(arg_ty) = arg_types.get(arg_idx) else {
                continue;
            };
            let param = arg_to_param.get(arg_idx).copied().flatten();
            let refined = param
                .and_then(|idx| params.get(idx))
                .map(|param| substitute_type_vars(param, generic_bindings, generic_set))
                .filter(|refined| {
                    !contains_unresolved_type(refined)
                        && !self.type_mentions_generic(refined, generic_set)
                })
                .map(|refined| self.normalize_type(&refined));
            if contains_unresolved_type(arg_ty) {
                if let Some(refined) = refined {
                    self.expr_type_hints.insert(arg.node, refined);
                    self.close_open_calls(arg);
                }
                continue;
            }
            let is_container =
                |ty: &String| extract_generic_args(ty).is_some() && base_type_name(ty) != "Fn";
            if let Some(refined) = refined.filter(is_container) {
                self.expr_type_hints.insert(arg.node, refined);
            } else if arg_ty != "Int" && takes_type_of_context(arg) {
                let known = self.normalize_type(arg_ty);
                self.expr_type_hints.insert(arg.node, known);
            }
        }
    }

    /// Gives each argument of a call with explicit type arguments the type of
    /// its parameter. Code generation finds the instance by the types of the
    /// arguments: for `show::[Int](small)` with an `Int16` it would take
    /// `show[Int16]`.
    fn convert_to_explicit_type_args(
        &mut self,
        args: &[ir::Expr],
        arg_types: &[String],
        arg_to_param: &[Option<usize>],
        params: &[String],
    ) {
        for ((arg, arg_ty), param) in args.iter().zip(arg_types).zip(arg_to_param) {
            let Some(param) = param.and_then(|idx| params.get(idx)) else {
                continue;
            };
            let (param, arg_ty) = (self.normalize_type(param), self.normalize_type(arg_ty));
            if contains_unresolved_type(&param) || param.contains("dyn ") {
                continue;
            }
            let is_integer = |ty: &str| numeric_kind(ty).is_some_and(|kind| !kind.is_float());
            if arg_ty == param || !is_integer(&param) || !is_integer(&arg_ty) {
                self.expr_type_hints.insert(arg.node, param);
                continue;
            }
            // The argument can have a rewrite of its own, such as `v.len()`.
            let written = self.expr_rewrites.remove(&arg.node);
            let operand = written.unwrap_or_else(|| arg.clone());
            let callee = format!("{}{param}", crate::ast::CAST_BUILTIN_PREFIX);
            let callee = self.synthetic_expr(ir::ExprKind::Var(callee), arg.span);
            let cast = self.synthetic_expr(
                ir::ExprKind::Call {
                    callee: Box::new(callee),
                    args: vec![operand],
                    arg_names: Vec::new(),
                    type_args: Vec::new(),
                    symbol: None,
                },
                arg.span,
            );
            self.expr_rewrites.insert(arg.node, cast);
        }
    }

    fn type_mentions_generic(&self, ty: &str, generic_set: &BTreeSet<String>) -> bool {
        ty.split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|word| generic_set.contains(word))
    }

    /// An `intrinsic fn` must name an intrinsic code generation lowers: a
    /// runtime binding whose signature matches, or a builtin lowering.
    fn check_intrinsic_lowering(&mut self, func: &ir::Function) {
        let render = |checker: &Self, ty: &ir::TypeId| {
            checker
                .types
                .get(ty)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string())
        };
        if let Some(binding) = crate::codegen::intrinsic_binding_expectation(&func.name) {
            let params = func
                .params
                .iter()
                .map(|param| render(self, &param.ty))
                .collect::<Vec<_>>();
            let ret = render(self, &func.ret_type);
            let matches = binding.signatures.iter().any(|shape| {
                shape.params.len() == params.len()
                    && shape
                        .params
                        .iter()
                        .zip(params.iter())
                        .all(|(expected, actual)| expected == actual)
                    && shape.ret == ret
            });
            if !matches {
                let expected = binding
                    .signatures
                    .iter()
                    .map(|shape| format!("({}) -> {}", shape.params.join(", "), shape.ret))
                    .collect::<Vec<_>>()
                    .join(" or ");
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1315",
                        format!(
                            "intrinsic '{}' is declared as ({}) -> {}, but its runtime lowering expects {}",
                            func.name,
                            params.join(", "),
                            ret,
                            expected
                        ),
                        self.file,
                        func.span,
                    )
                    .with_help("declare the intrinsic with the signature its runtime lowering expects"),
                );
            }
            return;
        }
        if crate::codegen::builtin_intrinsic_lowering(&func.name) {
            return;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E1315",
                format!(
                    "intrinsic '{}' has no runtime lowering in the code generator",
                    func.name
                ),
                self.file,
                func.span,
            )
            .with_help(
                "declare only intrinsics the compiler implements (see `aic verify-intrinsics`), or write a plain function",
            ),
        );
    }

    fn record_call_edge(&mut self, callee: &str, span: crate::span::Span) {
        let Some(caller) = self.current_function.as_ref() else {
            return;
        };
        self.call_graph
            .entry(caller.clone())
            .or_default()
            .push(CallEdge {
                callee: callee.to_string(),
                file: self.file.to_string(),
                span,
            });
    }

    /// Records a use that `call_graph` leaves out, see [`IndirectUse`].
    fn record_indirect_use(&mut self, callee: String, kind: IndirectUseKind) {
        let caller = self.current_function.as_ref();
        if let Some(caller) = caller.or(self.current_invariant.as_ref()).cloned() {
            self.indirect_uses.insert(IndirectUse {
                caller,
                callee,
                kind,
            });
        }
    }

    /// Records that the current function writes a value of the type `name`, so
    /// that the invariant of the struct is checked.
    fn record_struct_write(&mut self, name: &str) {
        let base = Self::unqualified_name(base_type_name(name));
        if self.invariant_structs.contains(base) {
            let module = self.find_struct(name).map(|info| info.module.clone());
            let key = self.invariant_key(module.as_deref(), base);
            self.record_indirect_use(key, IndirectUseKind::Implicit);
        }
    }

    fn invariant_key(&self, module: Option<&str>, strukt: &str) -> String {
        let module = module
            .or(self.current_module.as_deref())
            .unwrap_or("<root>");
        Self::qualified_function_key(module, &format!("{strukt}::invariant"))
    }

    fn user_function_entries(&self) -> Vec<(String, String)> {
        self.program
            .items
            .iter()
            .filter_map(|item| match item {
                ir::Item::Function(func)
                    if decode_internal_type_alias(&func.name).is_none()
                        && decode_internal_const(&func.name).is_none() =>
                {
                    let module = self
                        .function_module_by_symbol
                        .get(&func.symbol)
                        .cloned()
                        .or_else(|| self.resolution.entry_module.clone())
                        .unwrap_or_else(|| "<root>".to_string());
                    Some((
                        func.name.clone(),
                        Self::qualified_function_key(&module, &func.name),
                    ))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    }

    fn resolved_function_key(&self, resolved_name: &str, resolved_module: Option<&str>) -> String {
        if let Some(module_name) = resolved_module {
            return Self::qualified_function_key(module_name, resolved_name);
        }

        if let Some(current_module) = self.current_module.as_ref() {
            if self
                .module_functions
                .contains_key(&(current_module.clone(), resolved_name.to_string()))
            {
                return Self::qualified_function_key(current_module, resolved_name);
            }
        }

        if let Some(modules) = self.resolution.function_modules.get(resolved_name) {
            if modules.len() == 1 {
                if let Some(module_name) = modules.iter().next() {
                    return Self::qualified_function_key(module_name, resolved_name);
                }
            }
        }

        resolved_name.to_string()
    }

    fn check_transitive_effects(&mut self) {
        let user_functions = self.user_function_entries();

        let mut memo = BTreeMap::new();
        for (_, function_key) in &user_functions {
            let mut visiting = BTreeSet::new();
            let closure = self.compute_effect_closure(function_key, &mut visiting, &mut memo);
            self.effect_usage.insert(function_key.clone(), closure);
        }

        for (function_name, function_key) in &user_functions {
            let declared = self
                .fn_sig_for_key(function_key)
                .map(|sig| sig.effects.clone())
                .unwrap_or_default();
            let closure = self
                .effect_usage
                .get(function_key)
                .cloned()
                .unwrap_or_default();
            let mut reasons = BTreeMap::new();
            for effect in &closure {
                let nodes = self
                    .find_effect_path(function_key, effect)
                    .map(|path| path.nodes)
                    .unwrap_or_else(|| vec![function_name.clone()]);
                reasons.insert(effect.clone(), nodes);
            }
            self.effect_reasons.insert(function_key.clone(), reasons);

            let is_total = self
                .fn_sig_for_key(function_key)
                .and_then(|sig| sig.symbol)
                .and_then(|symbol| self.total_fns.get(&symbol))
                .is_some_and(|facts| facts.is_total);
            let missing = closure
                .difference(&declared)
                .filter(|effect| !(is_total && crate::effects::is_control_effect(effect)))
                .cloned()
                .collect::<Vec<_>>();
            for effect in missing {
                let Some(path) = self.find_effect_path(function_key, &effect) else {
                    continue;
                };
                if path.nodes.len() < 3 {
                    continue;
                }
                let mut diagnostic = Diagnostic::error(
                    "E2005",
                    format!(
                        "function '{}' requires transitive effect '{}' via call path {}",
                        function_name,
                        effect,
                        path.nodes.join(" -> ")
                    ),
                    &path.file,
                    path.span,
                )
                .with_help(format!(
                    "declare `effects {{ {} }}` on '{}' or refactor the call chain",
                    effect, function_name
                ));
                if let Some(span_info) = self.function_spans.get(function_key).cloned() {
                    if let Some(source) = self.cached_source(&span_info.file) {
                        if let Some(fix) = self.effect_declaration_fix(
                            function_name,
                            &source,
                            span_info.function_span,
                            span_info.body_span,
                            &closure,
                        ) {
                            diagnostic = diagnostic.with_fix(fix);
                        }
                    }
                }
                self.diagnostics.push(diagnostic);
            }
        }
    }

    fn check_capability_authority(&mut self) {
        let user_functions = self.user_function_entries();
        // An intrinsic declaration has no body and cannot list capabilities
        // (E2121); its callers carry the authority.
        let intrinsic_names = self
            .program
            .items
            .iter()
            .filter_map(|item| match item {
                ir::Item::Function(func) if func.is_intrinsic => Some(func.name.clone()),
                _ => None,
            })
            .collect::<BTreeSet<_>>();

        for (function_name, function_key) in &user_functions {
            if self.is_std_function(function_key) || intrinsic_names.contains(function_name) {
                continue;
            }
            // An extern declaration cannot hold capabilities (E1066); its
            // declared effects are authorized at each caller instead.
            if self
                .fn_sig_for_key(function_key)
                .is_some_and(|sig| sig.is_extern)
            {
                continue;
            }
            let declared_capabilities = self
                .fn_sig_for_key(function_key)
                .map(|sig| sig.capabilities.clone())
                .unwrap_or_default();
            // `panic` and `diverge` grant no authority, so they need no
            // capability.
            let required_effects = self
                .effect_usage
                .get(function_key)
                .map(|effects| {
                    effects
                        .iter()
                        .filter(|effect| !crate::effects::is_control_effect(effect))
                        .cloned()
                        .collect::<BTreeSet<_>>()
                })
                .unwrap_or_default();
            let missing = required_effects
                .difference(&declared_capabilities)
                .cloned()
                .collect::<Vec<_>>();

            for capability in missing {
                let mut diagnostic = if let Some(path) =
                    self.find_effect_path(function_key, &capability)
                {
                    Diagnostic::error(
                        "E2009",
                        format!(
                            "function '{}' requires capability '{}' via call path {}",
                            function_name,
                            capability,
                            path.nodes.join(" -> ")
                        ),
                        &path.file,
                        path.span,
                    )
                    .with_help(format!(
                        "declare `capabilities {{ {} }}` on '{}' and thread authority through callers",
                        capability, function_name
                    ))
                } else {
                    let fallback = self.function_spans.get(function_key).cloned();
                    Diagnostic::error(
                        "E2009",
                        format!(
                            "function '{}' declares effect '{}' but is missing capability '{}'",
                            function_name, capability, capability
                        ),
                        fallback
                            .as_ref()
                            .map(|info| info.file.as_str())
                            .unwrap_or(self.file),
                        fallback
                            .as_ref()
                            .map(|info| info.function_span)
                            .unwrap_or(crate::span::Span::new(0, 0)),
                    )
                    .with_help(format!(
                        "declare `capabilities {{ {} }}` on '{}'",
                        capability, function_name
                    ))
                };

                if let Some(span_info) = self.function_spans.get(function_key).cloned() {
                    if let Some(source) = self.cached_source(&span_info.file) {
                        if let Some(fix) = self.capability_declaration_fix(
                            function_name,
                            &source,
                            span_info.function_span,
                            span_info.body_span,
                            &required_effects,
                        ) {
                            diagnostic = diagnostic.with_fix(fix);
                        }
                    }
                }

                self.diagnostics.push(diagnostic);
            }
        }
    }

    fn is_std_function(&self, function: &str) -> bool {
        if let Some((module, _)) = function.rsplit_once("::") {
            return module == "std" || module.starts_with("std.");
        }
        self.resolution
            .functions
            .get(function)
            .and_then(|info| self.function_module_by_symbol.get(&info.symbol))
            .is_some_and(|module| module == "std" || module.starts_with("std."))
    }

    fn compute_effect_closure(
        &self,
        function: &str,
        visiting: &mut BTreeSet<String>,
        memo: &mut BTreeMap<String, BTreeSet<String>>,
    ) -> BTreeSet<String> {
        if let Some(cached) = memo.get(function) {
            return cached.clone();
        }

        if !visiting.insert(function.to_string()) {
            return self
                .fn_sig_for_key(function)
                .map(|sig| sig.effects.clone())
                .unwrap_or_default();
        }

        let mut required = self
            .fn_sig_for_key(function)
            .map(|sig| sig.effects.clone())
            .unwrap_or_default();

        if let Some(edges) = self.call_graph.get(function) {
            for edge in edges {
                if let Some(sig) = self.fn_sig_for_key(&edge.callee) {
                    required.extend(sig.effects.iter().cloned());
                }
                if self.resolution_has_function_key(&edge.callee) {
                    required.extend(self.compute_effect_closure(&edge.callee, visiting, memo));
                }
            }
        }

        visiting.remove(function);
        memo.insert(function.to_string(), required.clone());
        required
    }

    fn find_effect_path(&self, start: &str, effect: &str) -> Option<EffectPath> {
        let mut queue = VecDeque::new();
        let mut visited = BTreeSet::new();
        visited.insert(start.to_string());
        queue.push_back((start.to_string(), vec![start.to_string()], None));

        while let Some((node, path, first_site)) = queue.pop_front() {
            let Some(edges) = self.call_graph.get(&node) else {
                continue;
            };
            for edge in edges {
                let mut next_path = path.clone();
                next_path.push(edge.callee.clone());
                let first_site = first_site
                    .clone()
                    .unwrap_or_else(|| (edge.file.clone(), edge.span));

                if self
                    .fn_sig_for_key(&edge.callee)
                    .map(|sig| sig.effects.contains(effect))
                    .unwrap_or(false)
                {
                    return Some(EffectPath {
                        nodes: next_path,
                        file: first_site.0,
                        span: first_site.1,
                    });
                }

                if !self.resolution_has_function_key(&edge.callee) {
                    continue;
                }
                if visited.insert(edge.callee.clone()) {
                    queue.push_back((edge.callee.clone(), next_path, Some(first_site)));
                }
            }
        }

        None
    }

    fn effect_declaration_fix(
        &self,
        function_name: &str,
        source: &str,
        function_span: crate::span::Span,
        body_span: crate::span::Span,
        required_effects: &BTreeSet<String>,
    ) -> Option<SuggestedFix> {
        if required_effects.is_empty()
            || function_span.start > function_span.end
            || body_span.start < function_span.start
            || body_span.start > source.len()
            || function_span.start > source.len()
            || function_span.end > source.len()
        {
            return None;
        }
        if !source.is_char_boundary(function_span.start)
            || !source.is_char_boundary(function_span.end)
            || !source.is_char_boundary(body_span.start)
        {
            return None;
        }

        let signature = &source[function_span.start..body_span.start];
        let effects = required_effects.iter().cloned().collect::<Vec<_>>();
        if effects.is_empty() {
            return None;
        }
        let effects_text = effects.join(", ");

        if let Some((clause_rel_start, clause_rel_end)) = Self::find_effect_clause(signature) {
            let start = function_span.start + clause_rel_start;
            let end = function_span.start + clause_rel_end;
            return Some(SuggestedFix {
                message: format!(
                    "update effect declaration on '{}' to include required effects",
                    function_name
                ),
                replacement: Some(format!("effects {{ {} }}", effects_text)),
                start: Some(start),
                end: Some(end),
            });
        }

        // `effects { .. }` comes before `capabilities`, `requires` and
        // `ensures`.
        let insertion_before = [
            Self::find_keyword(signature, "capabilities"),
            Self::find_keyword(signature, "requires"),
            Self::find_keyword(signature, "ensures"),
        ]
        .into_iter()
        .flatten()
        .min();
        let (insert_rel, replacement) = if let Some(rel) = insertion_before {
            (rel, format!("effects {{ {} }} ", effects_text))
        } else {
            // Insert after the return type, before the space that precedes
            // the body: `-> Int effects { io } {`.
            (
                Self::clause_insertion_offset(signature),
                format!(" effects {{ {} }}", effects_text),
            )
        };
        let insert = function_span.start + insert_rel;
        Some(SuggestedFix {
            message: format!(
                "add missing effects declaration to function '{}'",
                function_name
            ),
            replacement: Some(replacement),
            start: Some(insert),
            end: Some(insert),
        })
    }

    fn capability_declaration_fix(
        &self,
        function_name: &str,
        source: &str,
        function_span: crate::span::Span,
        body_span: crate::span::Span,
        required_capabilities: &BTreeSet<String>,
    ) -> Option<SuggestedFix> {
        if required_capabilities.is_empty()
            || function_span.start > function_span.end
            || body_span.start < function_span.start
            || body_span.start > source.len()
            || function_span.start > source.len()
            || function_span.end > source.len()
        {
            return None;
        }
        if !source.is_char_boundary(function_span.start)
            || !source.is_char_boundary(function_span.end)
            || !source.is_char_boundary(body_span.start)
        {
            return None;
        }

        let signature = &source[function_span.start..body_span.start];
        let mut capabilities = self
            .functions
            .get(function_name)
            .map(|sig| sig.capabilities.clone())
            .unwrap_or_default();
        capabilities.extend(required_capabilities.iter().cloned());
        let capabilities = capabilities.into_iter().collect::<Vec<_>>();
        if capabilities.is_empty() {
            return None;
        }
        let capabilities_text = capabilities.join(", ");

        if let Some((clause_rel_start, clause_rel_end)) = Self::find_capability_clause(signature) {
            let start = function_span.start + clause_rel_start;
            let end = function_span.start + clause_rel_end;
            return Some(SuggestedFix {
                message: format!(
                    "update capability declaration on '{}' to include required capabilities",
                    function_name
                ),
                replacement: Some(format!("capabilities {{ {} }}", capabilities_text)),
                start: Some(start),
                end: Some(end),
            });
        }

        if let Some((_, effects_clause_end)) = Self::find_effect_clause(signature) {
            let insert = function_span.start + effects_clause_end;
            return Some(SuggestedFix {
                message: format!(
                    "add missing capabilities declaration to function '{}'",
                    function_name
                ),
                replacement: Some(format!(" capabilities {{ {} }}", capabilities_text)),
                start: Some(insert),
                end: Some(insert),
            });
        }

        let insertion_before = [
            Self::find_keyword(signature, "requires"),
            Self::find_keyword(signature, "ensures"),
        ]
        .into_iter()
        .flatten()
        .min();
        let (insert_rel, replacement) = if let Some(rel) = insertion_before {
            (rel, format!("capabilities {{ {} }} ", capabilities_text))
        } else {
            (
                Self::clause_insertion_offset(signature),
                format!(" capabilities {{ {} }}", capabilities_text),
            )
        };
        let insert = function_span.start + insert_rel;
        Some(SuggestedFix {
            message: format!(
                "add missing capabilities declaration to function '{}'",
                function_name
            ),
            replacement: Some(replacement),
            start: Some(insert),
            end: Some(insert),
        })
    }

    fn find_effect_clause(signature: &str) -> Option<(usize, usize)> {
        let bytes = signature.as_bytes();
        let mut start = 0usize;

        while start < bytes.len() {
            let found = signature[start..].find("effects")?;
            let idx = start + found;
            let end_keyword = idx + "effects".len();
            let before_ok = idx == 0 || !is_ident_byte(bytes[idx - 1]);
            let after_ok = end_keyword >= bytes.len() || !is_ident_byte(bytes[end_keyword]);
            if !before_ok || !after_ok {
                start = idx + 1;
                continue;
            }

            let mut cursor = end_keyword;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor >= bytes.len() || bytes[cursor] != b'{' {
                start = idx + 1;
                continue;
            }
            let mut close = cursor + 1;
            while close < bytes.len() && bytes[close] != b'}' {
                close += 1;
            }
            if close >= bytes.len() {
                return None;
            }
            return Some((idx, close + 1));
        }
        None
    }

    fn find_capability_clause(signature: &str) -> Option<(usize, usize)> {
        let bytes = signature.as_bytes();
        let mut start = 0usize;

        while start < bytes.len() {
            let found = signature[start..].find("capabilities")?;
            let idx = start + found;
            let end_keyword = idx + "capabilities".len();
            let before_ok = idx == 0 || !is_ident_byte(bytes[idx - 1]);
            let after_ok = end_keyword >= bytes.len() || !is_ident_byte(bytes[end_keyword]);
            if !before_ok || !after_ok {
                start = idx + 1;
                continue;
            }

            let mut cursor = end_keyword;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor >= bytes.len() || bytes[cursor] != b'{' {
                start = idx + 1;
                continue;
            }
            let mut close = cursor + 1;
            while close < bytes.len() && bytes[close] != b'}' {
                close += 1;
            }
            if close >= bytes.len() {
                return None;
            }
            return Some((idx, close + 1));
        }
        None
    }

    /// Offset in `signature` (the text from `fn` to the body's `{`) where a
    /// trailing `effects`/`capabilities` clause goes: after the last
    /// non-space character, unless that line ends in a `//` comment, which
    /// would swallow the clause; then before the body.
    fn clause_insertion_offset(signature: &str) -> usize {
        let trimmed = signature.trim_end();
        let last_line = trimmed.rsplit('\n').next().unwrap_or(trimmed);
        if last_line.contains("//") {
            signature.len()
        } else {
            trimmed.len()
        }
    }

    fn find_keyword(signature: &str, keyword: &str) -> Option<usize> {
        let bytes = signature.as_bytes();
        let keyword_len = keyword.len();
        let mut start = 0usize;

        while start < bytes.len() {
            let found = signature[start..].find(keyword)?;
            let idx = start + found;
            let end = idx + keyword_len;
            let before_ok = idx == 0 || !is_ident_byte(bytes[idx - 1]);
            let after_ok = end >= bytes.len() || !is_ident_byte(bytes[end]);
            if before_ok && after_ok {
                return Some(idx);
            }
            start = idx + 1;
        }
        None
    }

    fn check_resource_protocols(&mut self, func: &ir::Function) {
        let mut state = ResourceStateMap::new();
        let mut binding_types = ResourceBindingTypeMap::new();
        for param in &func.params {
            let ty = self
                .types
                .get(&param.ty)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            binding_types.insert(param.name.clone(), self.normalize_type(&ty));
        }
        self.check_resource_protocol_block(&func.body, &mut state, &mut binding_types);
    }

    fn check_resource_protocol_block(
        &mut self,
        block: &ir::Block,
        state: &mut ResourceStateMap,
        binding_types: &mut ResourceBindingTypeMap,
    ) {
        for stmt in &block.stmts {
            match stmt {
                ir::Stmt::Let { name, ty, expr, .. } => {
                    self.check_resource_protocol_expr(expr, state, binding_types);
                    clear_resource_state_for_var(name, state);
                    if let Some(binding_ty) =
                        self.infer_resource_binding_type(expr, *ty, binding_types)
                    {
                        binding_types.insert(name.clone(), binding_ty);
                    } else {
                        binding_types.remove(name);
                    }
                }
                ir::Stmt::Assign {
                    target,
                    path,
                    op,
                    expr,
                    ..
                } => {
                    self.check_resource_protocol_expr(expr, state, binding_types);
                    if !path.is_empty() || op.is_some() {
                        // Updating part of a value keeps the binding's
                        // resource state.
                        continue;
                    }
                    clear_resource_state_for_var(target, state);
                    if let Some(binding_ty) =
                        self.infer_resource_binding_type(expr, None, binding_types)
                    {
                        binding_types.insert(target.clone(), binding_ty);
                    } else {
                        binding_types.remove(target);
                    }
                }
                ir::Stmt::Expr { expr, .. } => {
                    self.check_resource_protocol_expr(expr, state, binding_types)
                }
                ir::Stmt::Return {
                    expr: Some(expr), ..
                }
                | ir::Stmt::Assert { expr, .. } => {
                    self.check_resource_protocol_expr(expr, state, binding_types)
                }
                ir::Stmt::Return { expr: None, .. } => {}
            }
        }

        if let Some(tail) = &block.tail {
            self.check_resource_protocol_expr(tail, state, binding_types);
        }
    }

    fn check_resource_protocol_expr(
        &mut self,
        expr: &ir::Expr,
        state: &mut ResourceStateMap,
        binding_types: &mut ResourceBindingTypeMap,
    ) {
        self.check_resource_protocol_expr_mode(expr, state, binding_types, false);
    }

    fn check_resource_protocol_expr_mode(
        &mut self,
        expr: &ir::Expr,
        state: &mut ResourceStateMap,
        binding_types: &mut ResourceBindingTypeMap,
        allow_closed_use: bool,
    ) {
        match &expr.kind {
            ir::ExprKind::Call { callee, args, .. } => {
                self.check_resource_protocol_expr_mode(callee, state, binding_types, false);
                for arg in args {
                    self.check_resource_protocol_expr_mode(arg, state, binding_types, false);
                }
                self.check_resource_protocol_call(
                    callee,
                    args,
                    expr.span,
                    state,
                    binding_types,
                    allow_closed_use,
                );
            }
            ir::ExprKind::TemplateLiteral { args, .. } => {
                for arg in args {
                    self.check_resource_protocol_expr_mode(arg, state, binding_types, false);
                }
            }
            ir::ExprKind::Closure { body, .. } => {
                let mut closure_state = state.clone();
                let mut closure_binding_types = binding_types.clone();
                self.check_resource_protocol_block(
                    body,
                    &mut closure_state,
                    &mut closure_binding_types,
                );
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.check_resource_protocol_expr_mode(cond, state, binding_types, false);
                let mut then_state = state.clone();
                let mut then_binding_types = binding_types.clone();
                self.check_resource_protocol_block(
                    then_block,
                    &mut then_state,
                    &mut then_binding_types,
                );
                let mut else_state = state.clone();
                let mut else_binding_types = binding_types.clone();
                self.check_resource_protocol_block(
                    else_block,
                    &mut else_state,
                    &mut else_binding_types,
                );
            }
            ir::ExprKind::While { cond, body, .. } => {
                self.check_resource_protocol_expr_mode(cond, state, binding_types, false);
                let mut loop_state = state.clone();
                let mut loop_binding_types = binding_types.clone();
                self.check_resource_protocol_block(body, &mut loop_state, &mut loop_binding_types);
            }
            ir::ExprKind::Loop { body, .. } => {
                let mut loop_state = state.clone();
                let mut loop_binding_types = binding_types.clone();
                self.check_resource_protocol_block(body, &mut loop_state, &mut loop_binding_types);
            }
            ir::ExprKind::Break { expr, .. } | ir::ExprKind::Return { expr } => {
                if let Some(expr) = expr {
                    self.check_resource_protocol_expr_mode(expr, state, binding_types, false);
                }
            }
            ir::ExprKind::Continue { .. } => {}
            ir::ExprKind::Match {
                expr: scrutinee,
                arms,
            } => {
                // `match call(...) { ... }` explicitly handles `Result` branches, including
                // expected runtime closed/cancelled outcomes.
                self.check_resource_protocol_expr_mode(scrutinee, state, binding_types, true);
                for arm in arms {
                    let mut arm_state = state.clone();
                    let mut arm_binding_types = binding_types.clone();
                    if let Some(guard) = &arm.guard {
                        self.check_resource_protocol_expr_mode(
                            guard,
                            &mut arm_state,
                            &mut arm_binding_types,
                            false,
                        );
                    }
                    self.check_resource_protocol_expr_mode(
                        &arm.body,
                        &mut arm_state,
                        &mut arm_binding_types,
                        false,
                    );
                }
            }
            ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
                let mut block_state = state.clone();
                let mut block_binding_types = binding_types.clone();
                self.check_resource_protocol_block(
                    block,
                    &mut block_state,
                    &mut block_binding_types,
                );
            }
            // The right operand is like a branch of an `if`.
            ir::ExprKind::Binary {
                op: BinOp::And | BinOp::Or,
                lhs,
                rhs,
            } => {
                self.check_resource_protocol_expr_mode(lhs, state, binding_types, false);
                self.check_resource_protocol_expr_mode(
                    rhs,
                    &mut state.clone(),
                    &mut binding_types.clone(),
                    false,
                );
            }
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.check_resource_protocol_expr_mode(lhs, state, binding_types, false);
                self.check_resource_protocol_expr_mode(rhs, state, binding_types, false);
            }
            ir::ExprKind::Unary { expr, .. }
            | ir::ExprKind::Borrow { expr, .. }
            | ir::ExprKind::Await { expr }
            | ir::ExprKind::Try { expr } => {
                self.check_resource_protocol_expr_mode(expr, state, binding_types, false);
            }
            ir::ExprKind::StructInit { fields, .. } => {
                for (_, value, _) in fields {
                    self.check_resource_protocol_expr_mode(value, state, binding_types, false);
                }
            }
            ir::ExprKind::FieldAccess { base, .. } => {
                self.check_resource_protocol_expr_mode(base, state, binding_types, false);
            }
            ir::ExprKind::Int(_, ..)
            | ir::ExprKind::Float(_, ..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit
            | ir::ExprKind::Var(_) => {}
        }
    }

    fn check_resource_protocol_call(
        &mut self,
        callee: &ir::Expr,
        args: &[ir::Expr],
        span: crate::span::Span,
        state: &mut ResourceStateMap,
        binding_types: &ResourceBindingTypeMap,
        allow_closed_use: bool,
    ) {
        let Some(op) = self.resolve_resource_protocol_call(callee) else {
            return;
        };
        let Some(first_arg) = args.first() else {
            return;
        };
        let ir::ExprKind::Var(var_name) = &first_arg.kind else {
            return;
        };
        let key = (var_name.clone(), op.kind);
        let binding_label = self.resource_protocol_binding_label(var_name, op, binding_types);
        if let Some(previous) = state.get(&key).copied() {
            if !allow_closed_use {
                let mut diag = Diagnostic::error(
                    "E2006",
                    format!(
                        "resource protocol violation: '{}' called after terminal '{}' on closed {} '{}'",
                        op.api,
                        previous.closed_by,
                        binding_label,
                        var_name
                    ),
                    self.file,
                    span,
                )
                .with_help(format!(
                    "create a new {} before calling '{}' again",
                    binding_label,
                    op.api
                ));
                diag.spans.push(DiagnosticSpan {
                    file: self.file.to_string(),
                    start: previous.closed_at.start,
                    end: previous.closed_at.end,
                    label: Some("resource was closed here".to_string()),
                    ..DiagnosticSpan::default()
                });
                self.diagnostics.push(diag);
            }
            return;
        }
        if op.terminal {
            state.insert(
                key,
                ResourceState {
                    closed_at: span,
                    closed_by: op.api,
                },
            );
        }
    }

    fn resolve_resource_protocol_call(&self, callee: &ir::Expr) -> Option<ResourceProtocolOp> {
        let call_path = self.extract_callee_path(callee)?;
        let name = call_path.last()?;
        let op = resource_protocol_op(name)?;
        let sig = self.functions.get(name)?;
        let first_param = sig.params.first()?;
        let first_param_normalized = self.normalize_type(first_param);
        if base_type_name(&first_param_normalized) == op.first_param_base_type
            && sig.effects.contains(op.required_effect)
        {
            Some(op)
        } else {
            None
        }
    }

    fn infer_resource_binding_type(
        &self,
        expr: &ir::Expr,
        declared_ty: Option<ir::TypeId>,
        binding_types: &ResourceBindingTypeMap,
    ) -> Option<String> {
        if let Some(ty_id) = declared_ty {
            let ty = self.types.get(&ty_id)?.clone();
            return Some(self.normalize_type(&ty));
        }
        match &expr.kind {
            ir::ExprKind::Var(name) => binding_types.get(name).cloned(),
            ir::ExprKind::FieldAccess { base, field } => {
                let base_ty = self.infer_resource_binding_type(base, None, binding_types)?;
                let index = field.parse::<usize>().ok()?;
                let elem_ty = extract_tuple_field_type(&base_ty, index)?;
                Some(self.normalize_type(&elem_ty))
            }
            _ => None,
        }
    }

    fn resource_protocol_binding_label(
        &self,
        var_name: &str,
        op: ResourceProtocolOp,
        binding_types: &ResourceBindingTypeMap,
    ) -> String {
        let Some(binding_ty) = binding_types.get(var_name) else {
            return op.kind.as_str().to_string();
        };
        let normalized = self.normalize_type(binding_ty);
        if base_type_name(&normalized) == op.first_param_base_type {
            normalized
        } else {
            op.kind.as_str().to_string()
        }
    }

    fn check_struct_invariant(&mut self, strukt: &ir::StructDef) {
        for field in &strukt.fields {
            let ty = self
                .types
                .get(&field.ty)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            if contains_unresolved_type(&ty) {
                let key = (strukt.name.clone(), field.name.clone());
                self.struct_field_holes
                    .entry(key.clone())
                    .or_insert(DeferredHole {
                        file: self.file.to_string(),
                        span: field.span,
                        context: format!("struct field '{}.{}'", strukt.name, field.name),
                    });
                self.struct_field_inferred
                    .entry(key)
                    .or_insert_with(|| ty.clone());
            }
            self.check_written_type(&ty, field.span);
            self.refuse_reference_field(&field.name, &ty, field.span);

            if let Some(default_expr) = &field.default_value {
                let context = format!("default value for field '{}.{}'", strukt.name, field.name);
                let errors_before = self.error_count();
                self.validate_compile_time_expr(&context, default_expr);

                let mut locals = BTreeMap::new();
                let mut ctx = ExprContext::default();
                self.in_compile_time_expr = true;
                let default_ty = self.check_expr_with_expected(
                    default_expr,
                    &mut locals,
                    &BTreeSet::new(),
                    &mut ctx,
                    true,
                    Some(&ty),
                );
                self.in_compile_time_expr = false;
                if contains_unresolved_type(&ty) {
                    self.observe_struct_field_hole(&strukt.name, &field.name, &default_ty);
                }
                if !self.types_compatible(&ty, &default_ty) {
                    self.diagnostics.push(Diagnostic::error(
                        "E1226",
                        format!(
                            "default value for field '{}.{}' expects '{}', found '{}'",
                            strukt.name, field.name, ty, default_ty
                        ),
                        self.file,
                        default_expr.span,
                    ));
                }
                if self.error_count() == errors_before && !contains_unresolved_type(&ty) {
                    self.compile_time_evals
                        .field_defaults
                        .push(PendingCompileTimeValue {
                            item_index: self.current_item_index,
                            context,
                            expr: default_expr.clone(),
                            slot_ty: ty.clone(),
                        });
                }
            }
        }

        if let Some(inv) = &strukt.invariant {
            let field_names = strukt
                .fields
                .iter()
                .map(|f| f.name.clone())
                .collect::<Vec<_>>();
            let mut resolved = inv.clone();
            ir::resolve_invariant_self(&mut resolved, &field_names);
            let inv = &resolved;
            let mut locals = BTreeMap::new();
            for field in &strukt.fields {
                locals.insert(
                    field.name.clone(),
                    self.types
                        .get(&field.ty)
                        .cloned()
                        .unwrap_or_else(|| "<?>".to_string()),
                );
            }
            let mut ctx = ExprContext::default();
            self.current_invariant = Some(self.invariant_key(None, &strukt.name));
            let ty = self.check_expr(inv, &mut locals, &BTreeSet::new(), &mut ctx, true);
            self.current_invariant = None;
            if self.normalize_type(&ty) != "Bool" {
                self.diagnostics.push(Diagnostic::error(
                    "E1203",
                    format!("invariant for struct '{}' must be Bool", strukt.name),
                    self.file,
                    inv.span,
                ));
            }
        }
    }

    fn check_enum_definition(&mut self, enm: &ir::EnumDef) {
        for variant in &enm.variants {
            if let Some(payload) = variant.payload {
                let ty = self
                    .types
                    .get(&payload)
                    .cloned()
                    .unwrap_or_else(|| "<?>".to_string());
                self.check_written_type(&ty, variant.span);
                self.refuse_reference_payload(&variant.name, &ty, variant.span);
            }
        }
    }

    fn note_typed_hole(
        &mut self,
        file: &str,
        span: crate::span::Span,
        inferred: &str,
        context: &str,
    ) {
        let inferred = if inferred.is_empty() {
            "<?>".to_string()
        } else {
            inferred.to_string()
        };
        self.typed_holes.push(TypedHole {
            file: file.to_string(),
            span,
            inferred: inferred.clone(),
            context: context.to_string(),
        });
        if contains_unresolved_type(&inferred) {
            // Code generation needs a concrete type for every hole.
            self.diagnostics.push(
                Diagnostic::error(
                    "E1296",
                    format!("cannot infer the type of the typed hole in {context}"),
                    file,
                    span,
                )
                .with_help(
                    "replace `_` with a concrete type, or use the item so its type can be inferred",
                ),
            );
            return;
        }
        self.diagnostics.push(
            Diagnostic::warning(
                "E6003",
                format!("typed hole in {context} inferred as '{inferred}'"),
                file,
                span,
            )
            .with_help("replace `_` with the inferred type when ready"),
        );
    }

    fn observe_fn_param_hole(&mut self, function: &str, index: usize, observed: &str) {
        let key = (function.to_string(), index);
        let merged = self
            .fn_param_inferred
            .get(&key)
            .map(|prev| merge_types(prev, observed))
            .unwrap_or_else(|| observed.to_string());
        self.fn_param_inferred.insert(key, merged);
    }

    fn observe_fn_return_hole(&mut self, function: &str, observed: &str) {
        let key = function.to_string();
        let merged = self
            .fn_return_inferred
            .get(&key)
            .map(|prev| merge_types(prev, observed))
            .unwrap_or_else(|| observed.to_string());
        self.fn_return_inferred.insert(key, merged);
    }

    fn observe_struct_field_hole(&mut self, strukt: &str, field: &str, observed: &str) {
        let key = (strukt.to_string(), field.to_string());
        let merged = self
            .struct_field_inferred
            .get(&key)
            .map(|prev| merge_types(prev, observed))
            .unwrap_or_else(|| observed.to_string());
        self.struct_field_inferred.insert(key, merged);
    }

    fn flush_deferred_holes(&mut self) {
        let param_holes = self
            .fn_param_holes
            .iter()
            .map(|(key, hole)| (key.clone(), hole.clone()))
            .collect::<Vec<_>>();
        for (key, hole) in param_holes {
            let inferred = self
                .fn_param_inferred
                .get(&key)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            self.note_typed_hole(&hole.file, hole.span, &inferred, &hole.context);
        }

        let return_holes = self
            .fn_return_holes
            .iter()
            .map(|(name, hole)| (name.clone(), hole.clone()))
            .collect::<Vec<_>>();
        for (name, hole) in return_holes {
            let inferred = self
                .fn_return_inferred
                .get(&name)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            self.note_typed_hole(&hole.file, hole.span, &inferred, &hole.context);
        }

        let struct_field_holes = self
            .struct_field_holes
            .iter()
            .map(|(key, hole)| (key.clone(), hole.clone()))
            .collect::<Vec<_>>();
        for (key, hole) in struct_field_holes {
            let inferred = self
                .struct_field_inferred
                .get(&key)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            self.note_typed_hole(&hole.file, hole.span, &inferred, &hole.context);
        }
    }

    fn refine_variable_with_expected(
        &mut self,
        expr: &ir::Expr,
        expected_ty: &str,
        locals: &mut BTreeMap<String, String>,
    ) -> Option<String> {
        let ir::ExprKind::Var(name) = &expr.kind else {
            return None;
        };
        let local_ty = locals.get(name).cloned()?;
        let expected_norm = self.normalize_type(expected_ty);
        if !contains_unresolved_type(&local_ty)
            || contains_unresolved_type(&expected_norm)
            || contains_symbolic_generic_type(&expected_norm)
            || !self.types_compatible(&expected_norm, &local_ty)
        {
            return None;
        }
        let refined = self.merge_compatible_types(&local_ty, &expected_norm);
        if contains_unresolved_type(&refined) {
            return None;
        }
        locals.insert(name.clone(), refined.clone());
        if let Some(function_name) = self.current_function.clone() {
            if let Some(index) = self.current_param_positions.get(name).copied() {
                self.observe_fn_param_hole(&function_name, index, &refined);
            }
        }
        Some(refined)
    }

    fn check_block(
        &mut self,
        block: &ir::Block,
        locals: &mut BTreeMap<String, String>,
        ret_type: &str,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> String {
        let mut scope = locals.clone();
        let mut pending_lets: Vec<PendingLet<'_>> = Vec::new();
        let expected_ret_ty = self.normalize_type(ret_type);
        // `return` targets the enclosing function, not this block's expected type.
        let fn_ret_ty = ctx.fn_ret.clone().unwrap_or_else(|| ret_type.to_string());
        let expected_fn_ret_ty = self.normalize_type(&fn_ret_ty);
        let mut diverges = false;

        for stmt in &block.stmts {
            match stmt {
                ir::Stmt::Let {
                    symbol,
                    name,
                    ty,
                    expr,
                    span,
                    ..
                } => {
                    if let Some(ann) = ty {
                        let ann_ty = self
                            .types
                            .get(ann)
                            .cloned()
                            .unwrap_or_else(|| "<?>".to_string());
                        let expected_ann_ty = self.normalize_type(&ann_ty);
                        self.check_written_type(&ann_ty, *span);
                        let expr_ty = self.check_expr_with_expected(
                            expr,
                            &mut scope,
                            allowed_effects,
                            ctx,
                            contract_mode,
                            Some(&expected_ann_ty),
                        );
                        if !self.types_compatible(&ann_ty, &expr_ty) {
                            self.push_type_mismatch(
                                &ann_ty,
                                &expr_ty,
                                Diagnostic::error(
                                    "E1204",
                                    format!(
                                        "let binding '{}' expected type '{}', found '{}'",
                                        name, ann_ty, expr_ty
                                    ),
                                    self.file,
                                    *span,
                                )
                                .with_help("make the initializer type match the annotation"),
                            );
                        }
                        let binding_ty = if contains_unresolved_type(&ann_ty) {
                            let inferred_ty = self.merge_compatible_types(&ann_ty, &expr_ty);
                            self.note_typed_hole(
                                self.file,
                                *span,
                                &inferred_ty,
                                &format!("let binding '{}'", name),
                            );
                            inferred_ty
                        } else {
                            expected_ann_ty
                        };
                        self.let_binding_types.insert(*symbol, binding_ty.clone());
                        // `let _: T = expr;` binds no name.
                        if name != DISCARD_BINDING {
                            self.hide_name_from_pending_lets(
                                &mut pending_lets,
                                name,
                                &mut scope,
                                allowed_effects,
                                ctx,
                                contract_mode,
                            );
                            scope.insert(name.clone(), binding_ty);
                        }
                    } else {
                        let diagnostics_start = self.diagnostics.len();
                        let holes_start = self.typed_holes.len();
                        let failed_start = self.failed_values;
                        let mut expr_ty =
                            self.check_expr(expr, &mut scope, allowed_effects, ctx, contract_mode);
                        if self.is_never_type(&expr_ty) {
                            // `let x = return 1;` never binds; code after it is
                            // unreachable, so give the binding a concrete type.
                            diverges = true;
                            expr_ty = "()".to_string();
                        }
                        // A bare `<?>` comes from an error already reported
                        // (in this initializer or in a binding it uses);
                        // E1204 would only repeat it.
                        let init_failed = expr_ty == "<?>" && self.error_count() > 0;
                        let pending = contains_unresolved_type(&expr_ty) && !init_failed;
                        self.check_struct_let_pattern(name, &expr_ty, *span);
                        // `let _ = expr;` binds no name.
                        let mut hidden = BTreeMap::new();
                        if name != DISCARD_BINDING {
                            self.hide_name_from_pending_lets(
                                &mut pending_lets,
                                name,
                                &mut scope,
                                allowed_effects,
                                ctx,
                                contract_mode,
                            );
                            let previous = scope.insert(name.clone(), expr_ty.clone());
                            hidden.insert(name.clone(), previous);
                        }
                        self.let_binding_types.insert(*symbol, expr_ty);
                        if pending {
                            pending_lets.push(PendingLet {
                                symbol: *symbol,
                                name: name.clone(),
                                span: *span,
                                expr,
                                hidden,
                                init_diagnostics: self.diagnostics[diagnostics_start..].to_vec(),
                                init_holes: self.typed_holes[holes_start..].to_vec(),
                                has_failed_value: self.failed_values > failed_start,
                            });
                        }
                    }
                }
                ir::Stmt::Assign {
                    target,
                    path,
                    op,
                    expr,
                    span,
                } => {
                    let Some(root_ty) = scope.get(target).cloned() else {
                        self.report_unknown_symbol(target, *span, &scope);
                        continue;
                    };
                    let target_ty = if path.is_empty() {
                        Some(root_ty)
                    } else {
                        self.place_type(target, &root_ty, path, expr.node, &scope)
                    };
                    let Some(target_ty) = target_ty else {
                        // The place is invalid; still check the value.
                        self.check_expr(expr, &mut scope, allowed_effects, ctx, contract_mode);
                        self.close_open_calls(expr);
                        continue;
                    };
                    let mut expr_ty = self.check_expr_with_expected(
                        expr,
                        &mut scope,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        Some(&target_ty),
                    );
                    if !contract_mode {
                        self.check_total_assignment(
                            target, path, *op, expr, &target_ty, &scope, *span,
                        );
                    }
                    if let Some(op) = op {
                        // `place op= expr` stores `place op expr`.
                        expr_ty =
                            self.check_binary(*op, &target_ty, &expr_ty, contract_mode, *span);
                        if contains_unresolved_type(&expr_ty) {
                            continue;
                        }
                    }
                    if !self.types_compatible(&target_ty, &expr_ty)
                        && path.is_empty()
                        && target.starts_with(FOR_ITER_BINDING_PREFIX)
                    {
                        // `iter = step.iter` of a `for` loop over an
                        // iterator: name the iterator's types, not the
                        // hidden binding.
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1269",
                                format!(
                                    "the `next` of the `for` loop's iterator '{target_ty}' returns the iterator state '{expr_ty}'"
                                ),
                                self.file,
                                *span,
                            )
                            .with_help(format!(
                                "`next` must return `IterStep[Item, {target_ty}]`, with the iterator's own type as the new state"
                            )),
                        );
                    } else if !self.types_compatible(&target_ty, &expr_ty) {
                        self.push_type_mismatch(
                            &target_ty,
                            &expr_ty,
                            Diagnostic::error(
                                "E1269",
                                format!(
                                    "assignment to '{}' expects '{}', found '{}'",
                                    ir::render_place(target, path),
                                    target_ty,
                                    expr_ty
                                ),
                                self.file,
                                *span,
                            )
                            .with_help("ensure assignment value matches the binding type"),
                        );
                    }
                }
                ir::Stmt::Expr { expr, .. } => {
                    let ty = self.check_expr(expr, &mut scope, allowed_effects, ctx, contract_mode);
                    if self.is_never_type(&ty) {
                        diverges = true;
                    }
                }
                ir::Stmt::Return { expr, span } => {
                    self.check_return(
                        expr.as_ref(),
                        *span,
                        &mut scope,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        &fn_ret_ty,
                        &expected_fn_ret_ty,
                    );
                    diverges = true;
                }
                ir::Stmt::Assert { expr, span, .. } => {
                    if !contract_mode {
                        self.report_total_trap(
                            *span,
                            "an `assert` panics when its condition is false".to_string(),
                            "return an `Option` or `Result` for the failure case instead",
                        );
                    }
                    let ty = self.check_expr(expr, &mut scope, allowed_effects, ctx, contract_mode);
                    if self.normalize_type(&ty) != "Bool" {
                        self.diagnostics.push(Diagnostic::error(
                            "E1206",
                            "assert expression must be Bool",
                            self.file,
                            *span,
                        ));
                    }
                }
            }
        }

        let result_ty = if let Some(tail) = &block.tail {
            self.check_expr_with_expected(
                tail,
                &mut scope,
                allowed_effects,
                ctx,
                contract_mode,
                Some(&expected_ret_ty),
            )
        } else if diverges {
            NEVER_TYPE.to_string()
        } else {
            "()".to_string()
        };

        // Later bindings first: checking an initializer again can fix the
        // type of an earlier binding it uses (`let a = None; let b = a;`).
        while let Some(pending) = pending_lets.pop() {
            self.finish_pending_let(pending, &mut scope, allowed_effects, ctx, contract_mode);
        }

        // A use in a nested `if`, loop or `{ }` body also fixes the type of
        // a binding outside it (`while ... { v = vec.push(v, i); }`). Closure
        // bodies and `match` arms are checked with a copy of the bindings,
        // so their uses do not.
        let bound_here = block
            .stmts
            .iter()
            .filter_map(|stmt| match stmt {
                ir::Stmt::Let { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        let fixed_outer = scope
            .iter()
            .filter(|(name, ty)| {
                !bound_here.contains(name.as_str())
                    && !contains_unresolved_type(ty)
                    && locals.get(*name).is_some_and(|outer| {
                        contains_unresolved_type(outer) && self.types_compatible(ty, outer)
                    })
            })
            .map(|(name, ty)| (name.clone(), ty.clone()))
            .collect::<Vec<_>>();
        locals.extend(fixed_outer);

        result_ty
    }

    /// A `let` binding `name` ends the scope of a pending binding of the
    /// same name, so that binding's type is final. Other pending bindings
    /// remember what `name` meant at their own `let`.
    fn hide_name_from_pending_lets(
        &mut self,
        pending_lets: &mut Vec<PendingLet<'_>>,
        name: &str,
        scope: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) {
        if let Some(index) = pending_lets.iter().position(|pending| pending.name == name) {
            let pending = pending_lets.remove(index);
            self.finish_pending_let(pending, scope, allowed_effects, ctx, contract_mode);
        }
        for pending in pending_lets.iter_mut() {
            pending
                .hidden
                .entry(name.to_string())
                .or_insert_with(|| scope.get(name).cloned());
        }
    }

    /// Settles the type of an unannotated `let` whose initializer type had
    /// holes. If a later use fixed the type, the initializer is checked
    /// again with it as the expected type, exactly as an annotation would
    /// be, and the driver writes the type into the binding (#513). Code
    /// generation then lowers the initializer (`vec.new_vec()`, `None`, a
    /// generic call) as that type, and the checker records the generic
    /// instances it needs. A type that is still incomplete is E1204.
    fn finish_pending_let(
        &mut self,
        pending: PendingLet<'_>,
        scope: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) {
        if pending.name == DISCARD_BINDING {
            self.finish_pending_discard(pending, scope, allowed_effects, ctx, contract_mode);
            return;
        }
        let Some(final_ty) = scope.get(&pending.name).cloned() else {
            return;
        };
        if contains_unresolved_type(&final_ty) {
            if pending.has_failed_value {
                return;
            }
            self.diagnostics.push(
                Diagnostic::error(
                    "E1204",
                    format!(
                        "cannot infer concrete type for let binding '{}' (inferred '{}')",
                        pending.name, final_ty
                    ),
                    self.file,
                    pending.span,
                )
                .with_help("add an explicit type annotation on the binding"),
            );
            self.close_open_calls(pending.expr);
            return;
        }
        // An initializer that is wrong on its own keeps its error: a later
        // use does not stand in for a closure parameter's type (`E1280`)
        // or an inner binding's annotation (`E1204`).
        if pending.initializer_failed() {
            return;
        }
        let init_ty = self.check_pending_initializer(
            &pending,
            Some(&final_ty),
            scope,
            allowed_effects,
            ctx,
            contract_mode,
        );

        if !self.types_compatible(&final_ty, &init_ty) {
            self.push_type_mismatch(
                &final_ty,
                &init_ty,
                Diagnostic::error(
                    "E1204",
                    format!(
                        "let binding '{}' has type '{}' from a later use, but its initializer has type '{}'",
                        pending.name, final_ty, init_ty
                    ),
                    self.file,
                    pending.span,
                )
                .with_help("add a type annotation to the binding, or change the later use"),
            );
            return;
        }
        self.check_struct_let_pattern(&pending.name, &final_ty, pending.span);
        self.let_binding_types.insert(pending.symbol, final_ty);
        self.let_types_from_later_use.insert(pending.symbol);
    }

    /// Settles the type of `let _ = expr;` whose initializer type had holes.
    /// Nothing can use `_`, but a later use can fix a binding the
    /// initializer reads (`let a = None; let _ = a; take(a)`), so the
    /// initializer is checked again without an expected type.
    fn finish_pending_discard(
        &mut self,
        pending: PendingLet<'_>,
        scope: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) {
        if pending.initializer_failed() || pending.has_failed_value {
            return;
        }
        let ty = self.check_pending_initializer(
            &pending,
            None,
            scope,
            allowed_effects,
            ctx,
            contract_mode,
        );
        if contains_unresolved_type(&ty) {
            // `let _ = a;`: the binding `a` reports its own E1204.
            if matches!(&pending.expr.kind, ir::ExprKind::Var(name) if scope.contains_key(name)) {
                return;
            }
            self.diagnostics.push(
                Diagnostic::error(
                    "E1204",
                    format!(
                        "cannot infer concrete type for the value `let _` discards (inferred '{ty}')"
                    ),
                    self.file,
                    pending.span,
                )
                .with_help("add a type annotation: `let _: Type = ...;`"),
            );
            return;
        }
        self.let_binding_types.insert(pending.symbol, ty);
        self.let_types_from_later_use.insert(pending.symbol);
    }

    /// Checks a pending `let`'s initializer again with the types its later
    /// uses fixed, and returns its type.
    fn check_pending_initializer(
        &mut self,
        pending: &PendingLet<'_>,
        expected_ty: Option<&str>,
        scope: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> String {
        let mut init_scope = scope.clone();
        for (name, ty) in &pending.hidden {
            match ty {
                Some(ty) => init_scope.insert(name.clone(), ty.clone()),
                None => init_scope.remove(name),
            };
        }
        let init_ty = self.check_again(
            pending.expr,
            &pending.init_diagnostics,
            &pending.init_holes,
            expected_ty,
            &mut init_scope,
            allowed_effects,
            ctx,
            contract_mode,
        );

        // The initializer may have fixed the type of a binding it uses.
        for (name, ty) in init_scope {
            if pending.hidden.contains_key(&name) || contains_unresolved_type(&ty) {
                continue;
            }
            let Some(current) = scope.get(&name).cloned() else {
                continue;
            };
            if contains_unresolved_type(&current) && self.types_compatible(&ty, &current) {
                scope.insert(name, ty);
            }
        }

        init_ty
    }

    /// Checks `expr` a second time, now that its type is known. The second
    /// check replaces the warnings and typed holes the first one reported,
    /// and classifies the calls of a `total fn` again.
    #[allow(clippy::too_many_arguments)]
    fn check_again(
        &mut self,
        expr: &ir::Expr,
        diagnostics: &[Diagnostic],
        holes: &[TypedHole],
        expected_ty: Option<&str>,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> String {
        self.withdraw_findings(diagnostics, holes);
        let classified_calls = self
            .total
            .as_mut()
            .map(|total| std::mem::take(&mut total.classified_calls));
        let diagnostics_start = self.diagnostics.len();
        let holes_start = self.typed_holes.len();
        let ty = self.check_expr_with_expected(
            expr,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
            expected_ty,
        );
        if let (Some(total), Some(classified_calls)) = (self.total.as_mut(), classified_calls) {
            total.classified_calls.extend(classified_calls);
        }
        self.drop_repeated_findings(diagnostics_start, holes_start);
        ty
    }

    /// The number of diagnostics, typed holes and failed values so far.
    fn findings_so_far(&self) -> (usize, usize, usize) {
        let failed = self.failed_values;
        (self.diagnostics.len(), self.typed_holes.len(), failed)
    }

    /// The type of a matched value that is still open, with what its arms say:
    /// `None()` is an `Option[String]` in `match None() { Some(x) => len(x), .. }`.
    /// `scopes` has the types of the names after each arm, and `result_ty` is
    /// the type of the whole `match`, for an arm that gives a name unchanged.
    /// A part that no arm uses can have any type, unless a generic call makes
    /// the value. `Err` has an arm that uses a name whose type stays open, the
    /// name and its type.
    fn matched_type_from_arms(
        &mut self,
        scrutinee: &ir::Expr,
        open_ty: &str,
        arms: &[ir::MatchArm],
        scopes: &[BTreeMap<String, String>],
        result_ty: Option<&str>,
    ) -> Result<String, (usize, String, String)> {
        let mut holes = BTreeSet::new();
        let mut parts = open_ty.split("<?>");
        let mut holed_ty = parts.next().unwrap_or_default().to_string();
        for (index, part) in parts.enumerate() {
            let hole = format!("__Open{index}");
            holed_ty.push_str(&hole);
            holed_ty.push_str(part);
            holes.insert(hole);
        }

        let mut known = BTreeMap::new();
        let mut open = None;
        for (index, (arm, scope)) in arms.iter().zip(scopes).enumerate() {
            let mut names = BTreeMap::new();
            let findings = self.diagnostics.len();
            self.check_pattern(&arm.pattern, &holed_ty, &mut names, &mut BTreeSet::new());
            self.diagnostics.truncate(findings);
            names.retain(|_, ty| holes.iter().any(|hole| type_uses_generic_param(ty, hole)));

            let used = crate::ownership::free_variables_of_arm(arm);
            let mut result = &arm.body;
            while let ir::ExprKind::Block { block } = &result.kind {
                match (&block.tail, block.stmts.is_empty()) {
                    (Some(tail), true) => result = tail,
                    _ => break,
                }
            }
            for (name, ty) in names.iter().filter(|(name, _)| used.contains(*name)) {
                let is_result = matches!(&result.kind, ir::ExprKind::Var(it) if it == name);
                let from_use = scope.get(name).map(String::as_str);
                let found = [from_use, result_ty.filter(|_| is_result)]
                    .into_iter()
                    .flatten()
                    .find(|ty| !contains_unresolved_type(ty));
                let fits = found
                    .is_some_and(|found| infer_generic_bindings(ty, found, &holes, &mut known));
                if !fits && open.is_none() {
                    let ty = holes
                        .iter()
                        .fold(ty.clone(), |ty, hole| ty.replace(hole, "<?>"));
                    open = Some((index, name.clone(), ty));
                }
            }
        }
        if let Some(open) = open {
            return Err(open);
        }
        let any = match self.has_open_call(scrutinee) {
            true => "<?>",
            false => crate::type_params::PLACEHOLDER_TYPE,
        };
        Ok(holes.iter().fold(holed_ty, |ty, hole| {
            ty.replace(hole, known.get(hole).map_or(any, String::as_str))
        }))
    }

    /// Whether an error inside of `expr` is reported.
    fn has_error_in(&self, expr: &ir::Expr) -> bool {
        let errors = self.diagnostics.iter().filter(|diag| is_error(diag));
        errors.flat_map(|diag| &diag.spans).any(|label| {
            label.file == self.file && label.start >= expr.span.start && label.end <= expr.span.end
        })
    }

    /// Whether `expr` has a generic call whose type nothing fixed so far.
    fn has_open_call(&self, expr: &ir::Expr) -> bool {
        let mut found = false;
        crate::ownership::visit_expr(expr, &mut |expr| {
            found |= self.open_calls.contains_key(&expr.node);
        });
        found
    }

    /// Completes the type `ty` of a value that code generation lowers without
    /// an expected type: the operand of `?` or the value of a `match`. When
    /// the value alone does not say its whole type (`Result[Vec[<?>],
    /// String]`), `complete` adds what the code around it knows. The value is
    /// then checked again with that type, which code generation gets too.
    /// `start` is [`Self::findings_so_far`] from before the first check.
    #[allow(clippy::too_many_arguments)]
    fn complete_value_type(
        &mut self,
        expr: &ir::Expr,
        ty: String,
        start: (usize, usize, usize),
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        complete: impl FnOnce(&Self, &ExprContext, &str) -> Option<String>,
    ) -> String {
        let (diagnostics_start, holes_start, failed_start) = start;
        if !contains_unresolved_type(&ty) || self.failed_values > failed_start {
            return ty;
        }
        let completed = complete(self, ctx, &self.normalize_type(&ty))
            .filter(|completed| !contains_unresolved_type(completed));
        let Some(completed) = completed else {
            return ty;
        };
        let findings = (
            self.diagnostics[diagnostics_start..].to_vec(),
            self.typed_holes[holes_start..].to_vec(),
        );
        self.check_with_completed_type(
            expr,
            &completed,
            &findings,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
        )
    }

    /// Checks `expr` again as a value of the type `completed`, which code
    /// generation gets too. `findings` is what the first check reported.
    #[allow(clippy::too_many_arguments)]
    fn check_with_completed_type(
        &mut self,
        expr: &ir::Expr,
        completed: &str,
        findings: &(Vec<Diagnostic>, Vec<TypedHole>),
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> String {
        let failed_start = self.failed_values;
        let ty = self.check_again(
            expr,
            &findings.0,
            &findings.1,
            Some(completed),
            locals,
            allowed_effects,
            ctx,
            contract_mode,
        );
        // `Ok(4)` is a `Result[Int, <?>]` whatever type is expected.
        let is_open = contains_unresolved_type(&ty) && self.failed_values == failed_start;
        let ty = if is_open && self.types_compatible(completed, &ty) {
            self.merge_compatible_types(&ty, completed)
        } else {
            ty
        };
        if !contains_unresolved_type(&ty) {
            self.expr_type_hints
                .insert(expr.node, self.normalize_type(&ty));
        }
        ty
    }

    /// `open_ty` with the type argument `index` completed by `known`.
    fn complete_type_argument(&self, open_ty: &str, index: usize, known: &str) -> Option<String> {
        let mut args = extract_generic_args(open_ty)?;
        let arg = args.get_mut(index)?;
        let known = self.normalize_type(known);
        if !self.types_compatible(&known, arg) {
            return None;
        }
        *arg = self.merge_compatible_types(arg, &known);
        Some(format!("{}[{}]", base_type_name(open_ty), args.join(", ")))
    }

    /// The whole type of the operand of `?`: the expected type is the one of
    /// the value, and the enclosing function gives the error type.
    fn complete_tried_type(
        &self,
        open_ty: &str,
        expected_ty: Option<&str>,
        ctx: &ExprContext,
    ) -> Option<String> {
        let function_ret = ctx.fn_ret.as_ref();
        let function_ret = function_ret.or(self.current_function_ret_type.as_ref())?;
        let function_ret = self.normalize_type(function_ret);
        let base = base_type_name(open_ty);
        if !matches!(base, "Option" | "Result") || base != base_type_name(&function_ret) {
            return None;
        }
        let mut completed = open_ty.to_string();
        if let Some(expected) = expected_ty {
            completed = self.complete_type_argument(&completed, 0, expected)?;
        }
        if base == "Result" {
            let error = extract_generic_args(&function_ret)?.into_iter().nth(1)?;
            completed = self.complete_type_argument(&completed, 1, &error)?;
        }
        Some(completed)
    }

    /// The whole type of the value of a `match` with the type `expected_ty`:
    /// an arm that gives the payload unchanged (`Ok(ends) => ends`) says that
    /// the payload has that type.
    fn complete_matched_type(
        &self,
        open_ty: &str,
        expected_ty: Option<&str>,
        arms: &[ir::MatchArm],
    ) -> Option<String> {
        let expected = expected_ty?;
        let mut completed = open_ty.to_string();
        for arm in arms {
            let ir::PatternKind::Variant { name, args } = &arm.pattern.kind else {
                continue;
            };
            let index = match (base_type_name(open_ty), name.as_str()) {
                ("Option", "Some") | ("Result", "Ok") => 0,
                ("Result", "Err") => 1,
                _ => continue,
            };
            let mut body = &arm.body;
            while let ir::ExprKind::Block { block } = &body.kind {
                match (&block.tail, block.stmts.is_empty()) {
                    (Some(tail), true) => body = tail,
                    _ => break,
                }
            }
            let gives_payload = match (args.as_slice(), &body.kind) {
                ([payload], ir::ExprKind::Var(result)) => {
                    matches!(&payload.kind, ir::PatternKind::Var(name) if name == result)
                }
                _ => false,
            };
            if gives_payload {
                completed = self.complete_type_argument(&completed, index, expected)?;
            }
        }
        Some(completed)
    }

    /// Reports the generic calls whose type nothing fixed: neither the
    /// arguments, nor an annotation, nor a later use. Code generation could
    /// not choose an instance for them, or took one of another call. An error
    /// at the same place (`E1204` for the `let` around it) already says it.
    fn report_open_calls(&mut self) {
        for call in std::mem::take(&mut self.open_calls).into_values() {
            let is_reported = self.diagnostics.iter().filter(|d| is_error(d)).any(|diag| {
                diag.spans.iter().any(|label| {
                    label.file == call.file
                        && label.start <= call.span.start
                        && label.end >= call.span.end
                })
            });
            if !is_reported {
                self.diagnostics.push(
                    Diagnostic::error(call.code, call.message, &call.file, call.span)
                        .with_help(call.help),
                );
            }
        }
    }

    /// Removes one earlier report of each of these diagnostics and typed
    /// holes.
    fn withdraw_findings(&mut self, diagnostics: &[Diagnostic], holes: &[TypedHole]) {
        for diag in diagnostics {
            if let Some(index) = self.diagnostics.iter().rposition(|seen| seen == diag) {
                self.diagnostics.remove(index);
            }
        }
        for hole in holes {
            if let Some(index) = self
                .typed_holes
                .iter()
                .rposition(|seen| same_typed_hole(seen, hole))
            {
                self.typed_holes.remove(index);
            }
        }
    }

    /// Checking an expression again can repeat a report made elsewhere;
    /// drops the diagnostics and typed holes from `diagnostics_start` and
    /// `holes_start` on that repeat an earlier one.
    fn drop_repeated_findings(&mut self, diagnostics_start: usize, holes_start: usize) {
        let (before, after) = self.diagnostics.split_at(diagnostics_start);
        let fresh = after
            .iter()
            .filter(|diag| !before.contains(diag))
            .cloned()
            .collect::<Vec<_>>();
        self.diagnostics.truncate(diagnostics_start);
        self.diagnostics.extend(fresh);

        let (before, after) = self.typed_holes.split_at(holes_start);
        let fresh = after
            .iter()
            .filter(|hole| !before.iter().any(|seen| same_typed_hole(seen, hole)))
            .cloned()
            .collect::<Vec<_>>();
        self.typed_holes.truncate(holes_start);
        self.typed_holes.extend(fresh);
    }

    /// Closures capture outer bindings by value. Assigning to a captured
    /// binding, or borrowing it mutably, would only change the closure's copy,
    /// so both are rejected with E1289, or E1341 in the body of `panic.catch`.
    /// Nested closures are checked when they are reached, against their own
    /// parameters.
    fn check_closure_capture_mutation(
        &mut self,
        closure: ir::NodeId,
        params: &[ir::ClosureParam],
        body: &ir::Block,
        outer_locals: &BTreeMap<String, String>,
    ) {
        let mut scopes = vec![params
            .iter()
            .map(|param| param.name.clone())
            .collect::<BTreeSet<_>>()];
        let mut violations = Vec::new();
        collect_captured_mutations_in_block(
            body,
            outer_locals,
            &PlaceUses {
                calls: &self.mutable_receiver_calls,
                vec_elements: &self.vec_elements,
            },
            &mut scopes,
            &mut violations,
        );
        if self.catch_bodies.contains(&closure) {
            for violation in violations {
                let diagnostic = violation.refuse_in_catch(self.file);
                self.diagnostics.push(diagnostic);
            }
            return;
        }
        for violation in violations {
            let (message, help) = match violation.kind {
                CapturedMutationKind::Assign => (
                    format!(
                        "closure cannot assign to captured variable '{}'",
                        violation.name
                    ),
                    format!(
                        "closures capture variables by value, so the assignment would be lost; return the new value instead, for example `let next = |{0}: Int| -> Int {{ {0} + 1 }}; {0} = next({0});`",
                        violation.name
                    ),
                ),
                CapturedMutationKind::MutableBorrow => (
                    format!(
                        "closure cannot mutably borrow captured variable '{}'",
                        violation.name
                    ),
                    "closures capture variables by value, so changes through the borrow would be lost; pass the value as a closure parameter and return the updated value".to_string(),
                ),
                CapturedMutationKind::MutatingMethodCall(method) => (
                    format!(
                        "closure cannot call `&mut self` method '{}' on captured variable '{}'",
                        method, violation.name
                    ),
                    "closures capture variables by value, so the method's changes would be lost; pass the value as a closure parameter and return the updated value".to_string(),
                ),
            };
            self.diagnostics.push(
                Diagnostic::error("E1289", message, self.file, violation.span).with_help(help),
            );
        }
    }

    fn is_never_type(&self, ty: &str) -> bool {
        ty == NEVER_TYPE
    }

    /// Records the type of a part of a generic struct literal or a variant for
    /// code generation, which lowers each part on its own: `[]` or `None()`
    /// gets its type from the parts before it (`Node { item: 1.5, kids: [] }`).
    fn record_part_type(&mut self, part: &ir::Expr, ty: &str, expected_ty: &str) {
        if ty.contains('[') && parse_fn_type(ty).is_none() {
            self.record_branching_expr_type(part, ty, Some(expected_ty));
        }
    }

    /// Records the type of an `if` or `match` expression for code
    /// generation. Codegen lowers each branch on its own: without this
    /// type, a branch such as `None` or `Err(e)` that only gets its full
    /// type from a sibling branch (`Some(1)`, `Ok(f"{v}")`) lowers to an
    /// incomplete type, and the branches no longer agree. The merged
    /// branch type is used when it is complete, else a complete expected
    /// type the branches agree with. The type may name the enclosing
    /// function's type parameters; codegen substitutes them per instance.
    fn record_branching_expr_type(&mut self, expr: &ir::Expr, ty: &str, expected_ty: Option<&str>) {
        let usable = |ty: &str| {
            !ty.is_empty() && ty != "()" && ty != NEVER_TYPE && !contains_unresolved_type(ty)
        };
        let chosen = if usable(ty) {
            Some(ty.to_string())
        } else {
            expected_ty
                .filter(|expected| usable(expected) && self.types_compatible(expected, ty))
                .map(str::to_string)
        };
        let Some(chosen) = chosen else {
            return;
        };
        let normalized = self.normalize_type(&chosen);
        if usable(&normalized) {
            self.expr_type_hints.insert(expr.node, normalized);
            self.close_open_calls(expr);
        }
    }

    /// The calls that make the value of `expr` need no report: code generation
    /// knows the type of `expr`, or a reported error is why it has none.
    fn close_open_calls(&mut self, expr: &ir::Expr) {
        if self.open_calls.is_empty() {
            return;
        }
        match &expr.kind {
            ir::ExprKind::Call { args, .. } => {
                self.open_calls.remove(&expr.node);
                args.iter().for_each(|arg| self.close_open_calls(arg));
            }
            ir::ExprKind::StructInit { fields, .. } => {
                for (_, value, _) in fields {
                    self.close_open_calls(value);
                }
            }
            ir::ExprKind::Match { arms, .. } => {
                arms.iter().for_each(|arm| self.close_open_calls(&arm.body));
            }
            ir::ExprKind::If {
                then_block,
                else_block,
                ..
            } => {
                for tail in [&then_block.tail, &else_block.tail].into_iter().flatten() {
                    self.close_open_calls(tail);
                }
            }
            ir::ExprKind::Block { block } | ir::ExprKind::UnsafeBlock { block } => {
                if let Some(tail) = &block.tail {
                    self.close_open_calls(tail);
                }
            }
            _ => {}
        }
    }

    /// Checks `return [expr]` (statement or expression) against the return
    /// type of the enclosing function or closure.
    #[allow(clippy::too_many_arguments)]
    fn check_return(
        &mut self,
        expr: Option<&ir::Expr>,
        span: crate::span::Span,
        scope: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        fn_ret_ty: &str,
        expected_fn_ret_ty: &str,
    ) {
        if ctx.fn_ret.is_none() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1279",
                    "`return` is only allowed inside a function or closure body",
                    self.file,
                    span,
                )
                .with_help("contracts and constant initializers must be plain expressions"),
            );
        }
        let ty = if let Some(expr) = expr {
            self.check_expr_with_expected(
                expr,
                scope,
                allowed_effects,
                ctx,
                contract_mode,
                Some(expected_fn_ret_ty),
            )
        } else {
            "()".to_string()
        };
        if ctx.fn_ret.is_some() && !self.types_compatible(fn_ret_ty, &ty) {
            self.diagnostics.push(Diagnostic::error(
                "E1205",
                format!(
                    "return type '{}' does not match function return '{}'",
                    ty, fn_ret_ty
                ),
                self.file,
                span,
            ));
        }
    }

    fn check_expr(
        &mut self,
        expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> String {
        self.check_expr_with_expected(expr, locals, allowed_effects, ctx, contract_mode, None)
    }

    fn integer_expected_type_hint(&self, expected_ty: Option<&str>) -> Option<String> {
        let expected = expected_ty?;
        let normalized = self.normalize_type(expected);
        if parse_integer_kind(&normalized).is_some() {
            Some(normalized)
        } else {
            None
        }
    }

    fn float_expected_type_hint(&self, expected_ty: Option<&str>) -> Option<String> {
        let expected = expected_ty?;
        let normalized = self.normalize_type(expected);
        parse_float_kind(&normalized).map(|kind| float_kind_type_name(kind).to_string())
    }

    /// The exact value of an integer literal, `-literal` included. The
    /// literal holds its exact magnitude, so the value is exact on every
    /// width (`UInt64`'s maximum, `Int64`'s and `Int128`'s minimum).
    fn expr_int_literal_value(&self, expr: &ir::Expr) -> Option<IntegerLiteralValue> {
        match &expr.kind {
            ir::ExprKind::Int(value, ..) => Some(IntegerLiteralValue::NonNegative(*value)),
            ir::ExprKind::Unary {
                op: crate::ast::UnaryOp::Neg,
                expr: inner,
            } => match inner.kind {
                ir::ExprKind::Int(value, ..) => Some(IntegerLiteralValue::NegativeMagnitude(value)),
                _ => None,
            },
            _ => None,
        }
    }

    fn integer_literal_fits_expected_type(&self, expr: &ir::Expr, expected_ty: &str) -> bool {
        let Some(value) = self.expr_int_literal_value(expr) else {
            return false;
        };
        let expected_norm = self.normalize_type(expected_ty);
        let Some(kind) = parse_integer_kind(&expected_norm) else {
            return false;
        };
        integer_literal_fits_kind(value, kind)
    }

    fn argument_type_compatible(&self, expected: &str, found: &str, arg: &ir::Expr) -> bool {
        self.types_compatible(expected, found)
            || self.integer_literal_fits_expected_type(arg, expected)
    }

    fn validate_integer_literal_range(
        &mut self,
        value: IntegerLiteralValue,
        target_ty: &str,
        span: crate::span::Span,
        code: &str,
        subject: &str,
    ) -> bool {
        let Some(kind) = parse_integer_kind(target_ty) else {
            return true;
        };
        if integer_literal_fits_kind(value, kind) {
            return true;
        }
        let (min, max) = integer_kind_range_text(kind);
        let found = integer_literal_value_text(value);
        self.diagnostics.push(
            Diagnostic::error(
                code,
                format!(
                    "{subject} is out of range for type '{target_ty}' (expected {min}..={max}, found {found})"
                ),
                self.file,
                span,
            )
            .with_help("use a value within range or change the target integer type"),
        );
        false
    }

    fn check_int_literal_expr(
        &mut self,
        expr: &ir::Expr,
        value: u128,
        expected_ty: Option<&str>,
    ) -> String {
        self.check_integer_literal(expr, IntegerLiteralValue::NonNegative(value), expected_ty)
    }

    fn check_negated_int_literal_expr(
        &mut self,
        literal_expr: &ir::Expr,
        value: u128,
        expected_ty: Option<&str>,
    ) -> String {
        self.check_integer_literal(
            literal_expr,
            IntegerLiteralValue::NegativeMagnitude(value),
            expected_ty,
        )
    }

    /// Types an integer literal (`value` carries the sign of `-literal`)
    /// and reports `E1204` when the value is outside that type. A suffix
    /// fixes the type; an unsuffixed literal takes the expected integer type,
    /// or `Int` when none is expected.
    fn check_integer_literal(
        &mut self,
        literal_expr: &ir::Expr,
        value: IntegerLiteralValue,
        expected_ty: Option<&str>,
    ) -> String {
        let sign = match value {
            IntegerLiteralValue::NonNegative(_) => "",
            IntegerLiteralValue::NegativeMagnitude(_) => "-",
        };
        if let Some(meta) = literal_expr.int_literal_metadata() {
            let literal_ty = integer_kind_type_name(integer_kind_from_literal_kind(meta.kind));
            self.validate_integer_literal_range(
                value,
                literal_ty,
                literal_expr.span,
                "E1204",
                &format!(
                    "integer literal '{sign}{}' with suffix '{}'",
                    meta.raw_literal_text, meta.suffix_text
                ),
            );
            return literal_ty.to_string();
        }
        let literal_ty = self
            .integer_expected_type_hint(expected_ty)
            .unwrap_or_else(|| "Int".to_string());
        self.validate_integer_literal_range(
            value,
            &literal_ty,
            literal_expr.span,
            "E1204",
            &format!("integer literal '{}'", integer_literal_value_text(value)),
        );
        literal_ty
    }

    /// Types a float literal. A suffix fixes the type; a literal without one
    /// takes the expected float type, or `Float64` when none is expected.
    fn check_float_literal_expr(&self, expr: &ir::Expr, expected_ty: Option<&str>) -> String {
        if let Some(meta) = expr.float_literal_metadata() {
            return match meta.kind.width {
                crate::ast::FloatLiteralWidth::W32 => "Float32".to_string(),
                crate::ast::FloatLiteralWidth::W64 => "Float64".to_string(),
            };
        }
        self.float_expected_type_hint(expected_ty)
            .unwrap_or_else(|| "Float64".to_string())
    }

    fn check_expr_with_expected(
        &mut self,
        expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        let in_closure = matches!(expr.kind, ir::ExprKind::Closure { .. });
        if in_closure {
            if let Some(total) = self.total.as_mut() {
                total.closure_depth += 1;
            }
        }
        let diagnostics_start = self.diagnostics.len();
        let ty = self.check_expr_with_expected_inner(
            expr,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
            expected_ty,
        );
        if in_closure {
            if let Some(total) = self.total.as_mut() {
                total.closure_depth -= 1;
            }
        }
        if matches!(
            expr.kind,
            ir::ExprKind::If { .. } | ir::ExprKind::Match { .. }
        ) {
            self.record_branching_expr_type(expr, &ty, expected_ty);
        }
        if ty == "<?>" {
            // The error is in this expression, or in the binding that it names.
            let is_failed = match &expr.kind {
                ir::ExprKind::Var(_) => self.error_count() > 0,
                _ => self
                    .diagnostics
                    .iter()
                    .skip(diagnostics_start)
                    .any(is_error),
            };
            self.failed_values += usize::from(is_failed);
            if is_failed {
                // The error is the reason that `make()` in `unknown(make())`
                // has no type.
                self.close_open_calls(expr);
            }
        }
        self.check_reference_use(expr, &ty);
        match plain_type_name(&ty) {
            Some(name) => self.plain_expr_types.push((expr.node, name)),
            None => {
                self.expr_types.insert(expr.node, ty.clone());
            }
        }
        let ty = self.dereferenced_type(expr, ty);
        if let ir::ExprKind::StructInit { name, .. } = &expr.kind {
            self.record_struct_write(name);
        }
        if !contract_mode && self.total_active() {
            match &expr.kind {
                ir::ExprKind::Call { callee, .. } => self.classify_total_call(expr, callee, &ty),
                ir::ExprKind::StructInit { name, .. } => {
                    self.check_total_struct_init(name, expr.span)
                }
                _ => {}
            }
        }
        ty
    }

    fn check_expr_with_expected_inner(
        &mut self,
        expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        match &expr.kind {
            ir::ExprKind::Int(value, ..) => self.check_int_literal_expr(expr, *value, expected_ty),
            ir::ExprKind::Float(_, ..) => self.check_float_literal_expr(expr, expected_ty),
            ir::ExprKind::Bool(_) => "Bool".to_string(),
            ir::ExprKind::Char(_) => "Char".to_string(),
            ir::ExprKind::String(_) => "String".to_string(),
            ir::ExprKind::TemplateLiteral { args, .. } => {
                for (idx, arg) in args.iter().enumerate() {
                    let arg_ty = self.check_expr_with_expected(
                        arg,
                        locals,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        Some("String"),
                    );
                    // Integers, floats, Bool and Char are shown as text.
                    let arg_norm = self.normalize_type(&arg_ty);
                    if parse_integer_kind(&arg_norm).is_some()
                        || parse_float_kind(&arg_norm).is_some()
                        || matches!(arg_norm.as_str(), "Bool" | "Char")
                    {
                        self.show_as_text(arg);
                        continue;
                    }
                    if !self.types_compatible("String", &arg_ty) {
                        let reason = self.use_core_trait(
                            CoreTrait::Display,
                            &arg_ty,
                            contract_mode,
                            arg.span,
                        );
                        let Some(reason) = reason else {
                            self.show_as_text(arg);
                            continue;
                        };
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1204",
                                format!(
                                    "template interpolation {} cannot show a value of type '{}'",
                                    idx + 1,
                                    arg_ty
                                ),
                                self.file,
                                arg.span,
                            )
                            .with_help(format!(
                                "interpolation shows String, integer, float, Bool and Char values, and values of types with the trait `Display`; {reason}"
                            )),
                        );
                    }
                }
                "String".to_string()
            }
            ir::ExprKind::Unit => "()".to_string(),
            ir::ExprKind::Var(name) => {
                if let Some(local_ty) = locals.get(name).cloned() {
                    if let Some(expected) = expected_ty {
                        if let Some(refined) =
                            self.refine_variable_with_expected(expr, expected, locals)
                        {
                            return refined;
                        }
                    }
                    return local_ty;
                }
                if let Some(ty) = self.const_types.get(name) {
                    return ty.clone();
                }
                if self.is_user_written_intrinsic_use(name, expr.span) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E2102",
                            format!(
                                "intrinsic symbol '{}' is private runtime implementation detail",
                                name
                            ),
                            self.file,
                            expr.span,
                        )
                        .with_help(
                            "call the corresponding public std API instead of intrinsic symbols",
                        ),
                    );
                    return "<?>".to_string();
                }
                let internal_intrinsic_use =
                    self.is_compiler_internal_intrinsic_use(name, expr.span);
                let value_candidates = self
                    .resolution
                    .function_modules
                    .get(name)
                    .map(|modules| {
                        modules
                            .iter()
                            .filter(|module| self.module_is_imported_in_current_scope(module))
                            .cloned()
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                // A method goes by its trait, as in a call.
                let method = self.called_impl_method(expr.node, name, expr.span);
                let Ok(method) = method.transpose() else {
                    return "<?>".to_string();
                };
                let (method_module, name) = match method {
                    Some((module, name)) => (Some(module), &{ name }),
                    None => (None, name),
                };
                let value_candidates = match &method_module {
                    Some(chosen) => vec![chosen.clone()],
                    None => self.prefer_local_callable_modules(value_candidates),
                };
                if value_candidates.len() > 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E2104",
                            format!("ambiguous callable '{}' from multiple modules", name),
                            self.file,
                            expr.span,
                        )
                        .with_help("qualify the function or add a type annotation"),
                    );
                    return "<?>".to_string();
                }
                let value_module = value_candidates.into_iter().next();
                let value_sig = value_module
                    .as_ref()
                    .and_then(|module| {
                        self.module_functions
                            .get(&(module.clone(), name.clone()))
                            .cloned()
                    })
                    .or_else(|| self.functions.get(name).cloned());
                if let Some(sig) = value_sig {
                    if let Some(module_name) = value_module.as_ref() {
                        if let Some(info) = self
                            .resolution
                            .module_function_infos
                            .get(&(module_name.clone(), name.clone()))
                        {
                            if !internal_intrinsic_use
                                && method_module.is_none()
                                && !self.function_is_accessible_from_current(module_name, info)
                            {
                                let diagnostic = self.inaccessible_function_diagnostic(
                                    module_name,
                                    name,
                                    info.visibility,
                                    expr.span,
                                );
                                self.diagnostics.push(diagnostic);
                                return "<?>".to_string();
                            }
                        }
                    }

                    if self.is_drop_method(&sig, name) {
                        self.refuse_direct_drop(type_of_method(name), false, expr.span);
                        return render_fn_type(&sig.params, &sig.ret);
                    }
                    if sig.mutable_receiver {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1303",
                                format!(
                                    "`&mut self` method '{}' cannot be used as a function value",
                                    name
                                ),
                                self.file,
                                expr.span,
                            )
                            .with_help(
                                "call the method directly, or wrap the call in a closure that takes and returns the value",
                            ),
                        );
                        return "<?>".to_string();
                    }
                    if !sig.generic_params.is_empty() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1282",
                                format!(
                                    "generic function '{}' cannot be used as a value without specialization",
                                    name
                                ),
                                self.file,
                                expr.span,
                            )
                            .with_help("wrap it in a closure with concrete argument/return types"),
                        );
                        return "<?>".to_string();
                    }
                    if !sig.effects.is_empty() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1283",
                                format!(
                                    "effectful function '{}' cannot be used as a first-class value",
                                    name
                                ),
                                self.file,
                                expr.span,
                            )
                            .with_help(
                                "wrap the call in a pure closure or keep a direct call site with explicit effects",
                            ),
                        );
                        return "<?>".to_string();
                    }

                    let key = self.resolved_function_key(name, value_module.as_deref());
                    self.record_indirect_use(key, IndirectUseKind::Value);
                    self.value_symbols
                        .extend(sig.symbol.map(|symbol| (expr.node, symbol)));
                    let mut ret = sig.ret.clone();
                    if sig.is_async {
                        ret = format!("Async[{ret}]");
                    }
                    return render_fn_type(&sig.params, &ret);
                }
                let variant = self.unit_variant_callee(name).filter(|_| {
                    expected_ty.is_some_and(|ty| self.is_variant_of(name, ty))
                        || !self.own_struct_hides_variants(name)
                });
                if let Some(callee) = variant {
                    // A unit variant used as a value (`Red`, `Color::Red`,
                    // `None`) is a constructor call without arguments.
                    let call = ir::Expr {
                        node: expr.node,
                        kind: ir::ExprKind::Call {
                            callee: Box::new(ir::Expr {
                                node: expr.node,
                                kind: ir::ExprKind::Var(callee.clone()),
                                span: expr.span,
                            }),
                            args: Vec::new(),
                            arg_names: Vec::new(),
                            type_args: Vec::new(),
                            symbol: None,
                        },
                        span: expr.span,
                    };
                    self.variant_callees.insert(expr.node, callee);
                    return self.check_expr_with_expected(
                        &call,
                        locals,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        expected_ty,
                    );
                }
                // A unit struct used as a value (`Origin`) is its only value.
                let strukt = self.struct_meant_by(name, expr.span);
                if self
                    .visible_struct_info(&strukt)
                    .is_some_and(|info| info.shape == crate::ast::StructShape::Unit)
                {
                    let init = ir::Expr {
                        node: expr.node,
                        kind: ir::ExprKind::StructInit {
                            name: strukt,
                            fields: Vec::new(),
                        },
                        span: expr.span,
                    };
                    let ty = self.check_expr_with_expected(
                        &init,
                        locals,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        expected_ty,
                    );
                    self.expr_rewrites.insert(expr.node, init);
                    return ty;
                }
                self.report_unknown_symbol(name, expr.span, locals);
                "<?>".to_string()
            }
            ir::ExprKind::Call {
                callee,
                args,
                arg_names,
                ..
            } => {
                if let ir::ExprKind::Var(builtin) = &callee.kind {
                    match builtin.as_str() {
                        crate::ast::INDEX_BUILTIN => {
                            return self.check_index_expr(
                                expr,
                                args,
                                locals,
                                allowed_effects,
                                ctx,
                                contract_mode,
                                expected_ty,
                            );
                        }
                        crate::ast::VEC_LITERAL_BUILTIN => {
                            return self.check_vec_literal(
                                expr,
                                args,
                                locals,
                                allowed_effects,
                                ctx,
                                contract_mode,
                                expected_ty,
                            );
                        }
                        crate::ast::INDEX_PANIC_BUILTIN => return NEVER_TYPE.to_string(),
                        crate::ast::FOR_RANGE_STEP_BUILTIN => {
                            return self.check_for_range_step(
                                args,
                                locals,
                                allowed_effects,
                                ctx,
                                contract_mode,
                            );
                        }
                        crate::ast::FOR_DISCARD_ITEM_BUILTIN => {
                            for arg in args {
                                self.check_expr(arg, locals, allowed_effects, ctx, contract_mode);
                            }
                            return "()".to_string();
                        }
                        crate::ast::RANGE_BUILTIN | crate::ast::RANGE_INCLUSIVE_BUILTIN => {
                            return self.check_range_value(
                                expr,
                                args,
                                builtin == crate::ast::RANGE_INCLUSIVE_BUILTIN,
                                locals,
                                allowed_effects,
                                ctx,
                                contract_mode,
                            );
                        }
                        crate::ast::RANGE_FROM_BUILTIN
                        | crate::ast::RANGE_TO_BUILTIN
                        | crate::ast::RANGE_TO_INCLUSIVE_BUILTIN
                        | crate::ast::RANGE_FULL_BUILTIN => {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E1311",
                                    "a range without both bounds is only supported as a slice index (`v[2..]`)",
                                    self.file,
                                    expr.span,
                                )
                                .with_help("give the range a start and an end: `a..b` or `a..=b`"),
                            );
                            for arg in args {
                                self.check_expr(arg, locals, allowed_effects, ctx, contract_mode);
                            }
                            return "<?>".to_string();
                        }
                        name if name.starts_with(crate::ast::CAST_BUILTIN_PREFIX) => {
                            let target = &name[crate::ast::CAST_BUILTIN_PREFIX.len()..];
                            return self.check_cast(
                                expr,
                                args,
                                target,
                                locals,
                                allowed_effects,
                                ctx,
                                contract_mode,
                            );
                        }
                        _ => {}
                    }
                }
                if let ir::ExprKind::FieldAccess { base, field } = &callee.kind {
                    if !is_dereference(field) && !self.is_module_qualified_callee(callee, locals) {
                        return self.check_method_call(
                            base,
                            field,
                            args,
                            arg_names,
                            expr,
                            locals,
                            allowed_effects,
                            ctx,
                            contract_mode,
                            expected_ty,
                        );
                    }
                }

                let Some(call_path) = self.extract_callee_path(callee) else {
                    let callee_ty =
                        self.check_expr(callee, locals, allowed_effects, ctx, contract_mode);
                    return self.check_fn_value_call(
                        &callee_ty,
                        "<expr>",
                        args,
                        arg_names,
                        expr.span,
                        locals,
                        allowed_effects,
                        ctx,
                        contract_mode,
                    );
                };
                let Some(mut name) = call_path.last().cloned() else {
                    self.diagnostics.push(Diagnostic::error(
                        "E1209",
                        "callee path cannot be empty",
                        self.file,
                        callee.span,
                    ));
                    return "<?>".to_string();
                };
                let qualified = call_path.len() > 1;
                if !qualified {
                    if let Some(builtin) = builtin_variant_constructor(&name) {
                        // `Option::Some(x)` is `Some(x)`.
                        self.variant_callees.insert(expr.node, builtin.to_string());
                        name = builtin.to_string();
                    }
                }
                let rendered_path = call_path.join(".");

                if self.is_user_written_intrinsic_use(&name, callee.span) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E2102",
                            format!(
                                "intrinsic symbol '{}' is private runtime implementation detail",
                                name
                            ),
                            self.file,
                            callee.span,
                        )
                        .with_help(
                            "call the corresponding public std API instead of intrinsic symbols",
                        ),
                    );
                    return "<?>".to_string();
                }
                let internal_intrinsic_use =
                    self.is_compiler_internal_intrinsic_use(&name, callee.span);

                if !qualified {
                    if let Some(local_ty) = locals.get(&name).cloned() {
                        if parse_fn_type(&local_ty).is_some() {
                            return self.check_fn_value_call(
                                &local_ty,
                                &rendered_path,
                                args,
                                arg_names,
                                expr.span,
                                locals,
                                allowed_effects,
                                ctx,
                                contract_mode,
                            );
                        }
                    }
                }

                // The iterator protocol calls of a `for` loop: in a total
                // function E2014 reports the loop itself.
                if !qualified && matches!(name.as_str(), "aic_for_into_iter" | "aic_for_next_iter")
                {
                    self.accept_total_call(expr.node);
                }
                if !qualified && name == "aic_for_into_iter" {
                    return self.check_for_into_iter_call(
                        args,
                        arg_names,
                        expr,
                        locals,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        expected_ty,
                    );
                }
                if !qualified && name == "aic_for_next_iter" {
                    return self.check_for_next_iter_call(
                        args,
                        arg_names,
                        expr,
                        locals,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        expected_ty,
                    );
                }

                // Option / Result constructors.
                // `Some::[Int](x)`, `Ok::[Int, String](x)`, `Err::[Int, String](e)`.
                if !qualified
                    && matches!(name.as_str(), "Some" | "Ok" | "Err")
                    && matches!(&expr.kind, ir::ExprKind::Call { type_args, .. } if !type_args.is_empty())
                {
                    let generics = if name == "Some" {
                        vec!["T".to_string()]
                    } else {
                        vec!["T".to_string(), "E".to_string()]
                    };
                    let bindings = self.explicit_type_args(expr, &generics, &name);
                    if bindings.len() == generics.len() {
                        let full = if name == "Some" {
                            format!("Option[{}]", bindings["T"])
                        } else {
                            format!("Result[{}, {}]", bindings["T"], bindings["E"])
                        };
                        let payload = if name == "Err" {
                            &bindings["E"]
                        } else {
                            &bindings["T"]
                        };
                        let [arg] = args.as_slice() else {
                            self.diagnostics.push(Diagnostic::error(
                                "E1210",
                                format!("{name} constructor takes exactly one argument"),
                                self.file,
                                expr.span,
                            ));
                            return full;
                        };
                        let found = self.check_expr_with_expected(
                            arg,
                            locals,
                            allowed_effects,
                            ctx,
                            contract_mode,
                            Some(payload),
                        );
                        if !self.types_compatible(payload, &found) {
                            self.diagnostics.push(Diagnostic::error(
                                "E1214",
                                format!(
                                    "argument to '{name}' expected '{payload}', found '{found}'"
                                ),
                                self.file,
                                arg.span,
                            ));
                        }
                        self.expr_type_hints.insert(expr.node, full.clone());
                        return full;
                    }
                }
                if !qualified && name == "Some" {
                    if args.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "E1210",
                            "Some constructor takes exactly one argument",
                            self.file,
                            expr.span,
                        ));
                        return "<?>".to_string();
                    }
                    let expected_inner = expected_ty
                        .and_then(|expected| self.expected_builtin_payload(expected, "Option", 0));
                    let found = self.check_expr_with_expected(
                        &args[0],
                        locals,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        expected_inner.as_deref(),
                    );
                    let inner =
                        self.builtin_constructor_payload_type(expected_inner.as_deref(), &found);
                    if !contains_unresolved_type(&inner) {
                        self.record_instantiation(
                            ir::GenericInstantiationKind::Enum,
                            "Option",
                            None,
                            std::slice::from_ref(&inner),
                            expr.span,
                        );
                    }
                    return format!("Option[{}]", inner);
                }
                if !qualified && name == "None" {
                    if !args.is_empty() {
                        self.diagnostics.push(Diagnostic::error(
                            "E1211",
                            "None constructor takes no arguments",
                            self.file,
                            expr.span,
                        ));
                    }
                    return "Option[<?>]".to_string();
                }
                if !qualified && name == "Ok" {
                    if args.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "E1210",
                            "Ok constructor takes exactly one argument",
                            self.file,
                            expr.span,
                        ));
                        return "<?>".to_string();
                    }
                    let expected_ok = expected_ty
                        .and_then(|expected| self.expected_builtin_payload(expected, "Result", 0));
                    let found = self.check_expr_with_expected(
                        &args[0],
                        locals,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        expected_ok.as_deref(),
                    );
                    let inner =
                        self.builtin_constructor_payload_type(expected_ok.as_deref(), &found);
                    return format!("Result[{}, <?>]", inner);
                }
                if !qualified && name == "Err" {
                    if args.len() != 1 {
                        self.diagnostics.push(Diagnostic::error(
                            "E1210",
                            "Err constructor takes exactly one argument",
                            self.file,
                            expr.span,
                        ));
                        return "<?>".to_string();
                    }
                    let expected_err = expected_ty
                        .and_then(|expected| self.extract_result_error_expected(expected));
                    let found = self.check_expr_with_expected(
                        &args[0],
                        locals,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        expected_err.as_deref(),
                    );
                    let err =
                        self.builtin_constructor_payload_type(expected_err.as_deref(), &found);
                    return format!("Result[<?>, {}]", err);
                }

                if !qualified && !self.functions.contains_key(&name) {
                    if let Some(default_ty) =
                        self.check_struct_default_call(&name, args, expr.span, expected_ty)
                    {
                        return default_ty;
                    }
                }
                if !qualified
                    && !locals.contains_key(&name)
                    && !self.functions.contains_key(&name)
                    && !expected_ty.is_some_and(|ty| self.is_variant_of(&name, ty))
                    && !self.own_variant_hides_structs(&name)
                {
                    let strukt = self.struct_meant_by(&name, callee.span);
                    if let Some(shape) = self.visible_struct_info(&strukt).map(|info| info.shape) {
                        if shape != crate::ast::StructShape::Named {
                            return self.check_tuple_struct_ctor(
                                expr,
                                &strukt,
                                shape,
                                args,
                                locals,
                                allowed_effects,
                                ctx,
                                contract_mode,
                                expected_ty,
                            );
                        }
                    }
                }

                let mut resolved_module: Option<String> = None;
                // The function of a method (`P::show(p)`, `p.show()`).
                let method = match qualified {
                    true => None,
                    false => self.called_impl_method(expr.node, &name, callee.span),
                };
                let Ok(method) = method.transpose() else {
                    return "<?>".to_string();
                };
                let (method_module, name) = match method {
                    Some((module, name)) => (Some(module), name),
                    None => (None, name),
                };
                let resolved_name = if qualified {
                    let qualifier = &call_path[..call_path.len() - 1];
                    let Some(module) = self.resolve_qualifier_module(qualifier) else {
                        if let [alias] = qualifier {
                            let modules = self.ambiguous_alias_modules(alias);
                            if !modules.is_empty() {
                                let diagnostic = self.ambiguous_module_alias_diagnostic(
                                    alias,
                                    &modules,
                                    Some(&name),
                                    callee.span,
                                );
                                self.diagnostics.push(diagnostic);
                                return "<?>".to_string();
                            }
                        }
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E2102",
                                format!(
                                    "module qualifier '{}' is not imported",
                                    qualifier.join(".")
                                ),
                                self.file,
                                callee.span,
                            )
                            .with_help("add an explicit import for that module"),
                        );
                        return "<?>".to_string();
                    };

                    if !self.module_is_imported_in_current_scope(&module) {
                        let diagnostic = Diagnostic::error(
                            "E2102",
                            format!("module '{}' is not directly imported", module),
                            self.file,
                            callee.span,
                        )
                        .with_help(format!("add `import {};`", module));
                        let diagnostic = self.with_missing_import_fix(diagnostic, &module);
                        self.diagnostics.push(diagnostic);
                        return "<?>".to_string();
                    }

                    let has_symbol = self
                        .resolution
                        .module_functions
                        .get(&module)
                        .map(|s| s.contains(&name))
                        .unwrap_or(false);
                    if !has_symbol {
                        let mut diag = Diagnostic::error(
                            "E1218",
                            format!("unknown callable '{}'", rendered_path),
                            self.file,
                            callee.span,
                        );
                        let exported = self
                            .resolution
                            .module_functions
                            .get(&module)
                            .map(|names| {
                                names
                                    .iter()
                                    .map(String::as_str)
                                    .filter(|candidate| !candidate.starts_with("aic_"))
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        if let Some(suggested) = crate::suggest::closest_name(&name, exported) {
                            let range = self.identifier_range_in(callee.span, &name, true);
                            diag = Self::with_did_you_mean(diag, &name, &suggested, range);
                        }
                        self.diagnostics.push(diag);
                        return "<?>".to_string();
                    }

                    if let Some(info) = self
                        .resolution
                        .module_function_infos
                        .get(&(module.clone(), name.clone()))
                    {
                        if !internal_intrinsic_use
                            && !self.function_is_accessible_from_current(&module, info)
                        {
                            let diagnostic = self.inaccessible_function_diagnostic(
                                &module,
                                &name,
                                info.visibility,
                                callee.span,
                            );
                            self.diagnostics.push(diagnostic);
                            return "<?>".to_string();
                        }
                    }

                    resolved_module = Some(module.clone());
                    name.clone()
                } else {
                    if self.enforce_import_visibility
                        && !internal_intrinsic_use
                        && !name.contains("::")
                        && !self.resolution.visible_functions.contains(&name)
                    {
                        if let Some(modules) = self.resolution.function_modules.get(&name) {
                            let mut modules = modules.iter().cloned().collect::<Vec<_>>();
                            modules.sort();
                            if let Some((private_module, visibility)) =
                                modules.iter().find_map(|module| {
                                    self.resolution
                                        .module_function_infos
                                        .get(&(module.clone(), name.clone()))
                                        .filter(|info| {
                                            !self.function_is_accessible_from_current(module, info)
                                        })
                                        .map(|info| (module.clone(), info.visibility))
                                })
                            {
                                let diagnostic = self.inaccessible_function_diagnostic(
                                    &private_module,
                                    &name,
                                    visibility,
                                    callee.span,
                                );
                                self.diagnostics.push(diagnostic);
                                return "<?>".to_string();
                            }

                            let import_hint = modules
                                .first()
                                .cloned()
                                .unwrap_or_else(|| "module.path".to_string());
                            let mut diagnostic = Diagnostic::error(
                                "E2102",
                                format!(
                                    "symbol '{}' is not available without an explicit import",
                                    name
                                ),
                                self.file,
                                callee.span,
                            )
                            .with_help(format!("add `import {};`", import_hint));
                            // Only one module defines it: importing that
                            // module is the fix. With several, the choice
                            // is the author's.
                            if let [module] = modules.as_slice() {
                                diagnostic = self.with_missing_import_fix(diagnostic, module);
                            }
                            self.diagnostics.push(diagnostic);
                            return "<?>".to_string();
                        }
                    }

                    let visible_candidate_modules = self
                        .resolution
                        .function_modules
                        .get(&name)
                        .map(|modules| {
                            modules
                                .iter()
                                .filter(|module| {
                                    if !self.module_is_imported_in_current_scope(module) {
                                        return false;
                                    }
                                    self.resolution
                                        .module_function_infos
                                        .get(&((*module).clone(), name.clone()))
                                        .map(|info| {
                                            internal_intrinsic_use
                                                || self.function_is_accessible_from_current(
                                                    module, info,
                                                )
                                        })
                                        .unwrap_or(true)
                                })
                                .cloned()
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    let visible_candidate_modules = match &method_module {
                        Some(chosen) => visible_candidate_modules
                            .into_iter()
                            .filter(|module| module == chosen)
                            .collect(),
                        None => self.prefer_local_callable_modules(visible_candidate_modules),
                    };

                    if visible_candidate_modules.len() > 1 {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E2104",
                                format!("ambiguous callable '{}' from multiple modules", name),
                                self.file,
                                callee.span,
                            )
                            .with_help("qualify the call (for example `module.symbol(...)`)"),
                        );
                        return "<?>".to_string();
                    }

                    if visible_candidate_modules.len() == 1 {
                        resolved_module = visible_candidate_modules.into_iter().next();
                    }

                    name.clone()
                };

                if !qualified {
                    if let Some(module_name) = resolved_module.as_deref() {
                        let candidate_count = self
                            .resolution
                            .function_modules
                            .get(&name)
                            .map(|modules| modules.len())
                            .unwrap_or(0);
                        let is_module_function = self
                            .resolution
                            .module_function_infos
                            .contains_key(&(module_name.to_string(), resolved_name.clone()));
                        // Post-typecheck qualification is only safe for actual module functions.
                        // Enum constructors share call syntax, but their resolution is type-directed.
                        if module_name.starts_with("std.")
                            && candidate_count > 1
                            && is_module_function
                        {
                            let module_path = module_name
                                .split('.')
                                .map(ToOwned::to_owned)
                                .collect::<Vec<_>>();
                            self.call_target_modules.insert(expr.node, module_path);
                        }
                    }
                }

                let callee_module = method_module.or_else(|| resolved_module.clone());
                let sig = if let Some(module_name) = callee_module.as_ref() {
                    self.module_functions
                        .get(&(module_name.clone(), resolved_name.clone()))
                        .cloned()
                        .or_else(|| self.functions.get(&resolved_name).cloned())
                } else {
                    self.functions.get(&resolved_name).cloned()
                };

                if let Some(mut sig) = sig {
                    if let Some(module_name) = resolved_module.as_deref() {
                        if let Some(info) = self
                            .resolution
                            .module_function_infos
                            .get(&(module_name.to_string(), resolved_name.clone()))
                        {
                            if !internal_intrinsic_use
                                && !self.function_is_accessible_from_current(module_name, info)
                            {
                                let diagnostic = self.inaccessible_function_diagnostic(
                                    module_name,
                                    &resolved_name,
                                    info.visibility,
                                    callee.span,
                                );
                                self.diagnostics.push(diagnostic);
                                return "<?>".to_string();
                            }
                        }
                    } else if !internal_intrinsic_use {
                        // No visible module provides the name, so the call
                        // fell back to the program-wide signature. Methods
                        // (`value.m()`, `Type::m(value)`) always resolve this
                        // way. A `pub(crate)` target of another package is
                        // still out of reach.
                        let hidden_module = sig
                            .symbol
                            .and_then(|symbol| self.function_module_by_symbol.get(&symbol))
                            .cloned()
                            .filter(|module| {
                                self.resolution
                                    .module_function_infos
                                    .get(&(module.clone(), resolved_name.clone()))
                                    .is_some_and(|info| {
                                        self.crate_item_outside_package(module, info.visibility)
                                    })
                            });
                        if let Some(module) = hidden_module {
                            let diagnostic = self.inaccessible_function_diagnostic(
                                &module,
                                &resolved_name,
                                Visibility::Crate,
                                callee.span,
                            );
                            self.diagnostics.push(diagnostic);
                            return "<?>".to_string();
                        }
                    }
                    // A trait-impl method is part of its trait: a
                    // `pub(crate)` trait of another package hides it.
                    if !internal_intrinsic_use {
                        let impl_trait = sig
                            .symbol
                            .and_then(|symbol| self.impl_method_traits.get(&symbol))
                            .cloned();
                        if let Some(trait_name) = impl_trait {
                            if self.report_crate_hidden_trait(&trait_name, callee.span) {
                                return "<?>".to_string();
                            }
                        }
                    }
                    if self.is_drop_method(&sig, &resolved_name) {
                        for arg in args {
                            self.check_expr(arg, locals, allowed_effects, ctx, contract_mode);
                        }
                        self.refuse_direct_drop(type_of_method(&resolved_name), true, expr.span);
                        return "<?>".to_string();
                    }
                    if let Some(symbol) = sig.symbol {
                        self.call_symbols.insert(expr.node, symbol);
                    }
                    if sig.mutable_receiver {
                        // A method call reaches here through a synthetic call
                        // with the same node; keep its method-syntax entry.
                        self.mutable_receiver_calls
                            .entry(expr.node)
                            .or_insert_with(|| MutableReceiverCall {
                                method: resolved_name.clone(),
                                method_syntax: false,
                            });
                    }

                    for (idx, param_ty) in sig.params.iter_mut().enumerate() {
                        if contains_unresolved_type(param_ty) {
                            let key = (resolved_name.clone(), idx);
                            if let Some(inferred) = self.fn_param_inferred.get(&key) {
                                *param_ty = merge_types(param_ty, inferred);
                            }
                        }
                    }
                    if contains_unresolved_type(&sig.ret) {
                        if let Some(inferred_ret) = self.fn_return_inferred.get(&resolved_name) {
                            sig.ret = merge_types(&sig.ret, inferred_ret);
                        }
                    }

                    if resolved_name == "catch" && resolved_module.as_deref() == Some("std.panic") {
                        self.catch_bodies.extend(args.iter().map(|arg| arg.node));
                    }
                    if resolved_name == "panic" && resolved_module.as_deref() == Some("std.io") {
                        // `panic` aborts the program, so the call diverges.
                        sig.ret = NEVER_TYPE.to_string();
                    }
                    if let Some(module_name) = resolved_module.as_deref() {
                        // A module of std can build one old function on another.
                        // No program can change that.
                        let entry = find_deprecated_api(module_name, &resolved_name)
                            .filter(|_| !self.module_matches_current(module_name));
                        if let Some(entry) = entry {
                            self.diagnostics.push(
                                Diagnostic::warning(
                                    "E6001",
                                    format!(
                                        "deprecated API '{}.{}' is used",
                                        entry.module, entry.symbol
                                    ),
                                    self.file,
                                    expr.span,
                                )
                                .with_help(format!(
                                    "replace with '{}' (deprecated since {}, {})",
                                    entry.replacement, entry.since, entry.note
                                )),
                            );
                        }
                    }

                    let resolves_to_std = resolved_module
                        .as_deref()
                        .map(is_std_module_name)
                        .unwrap_or(true);
                    if resolves_to_std
                        && (resolved_name == "print_int"
                            || resolved_name == "print_str"
                            || resolved_name == "print_float"
                            || resolved_name == "panic")
                    {
                        if !self.imports_for_current_module().contains("std.io") {
                            let diagnostic = Diagnostic::error(
                                "E1300",
                                "std.io import required to call IO functions",
                                self.file,
                                expr.span,
                            )
                            .with_help("add `import std.io;`");
                            let diagnostic = self.with_missing_import_fix(diagnostic, "std.io");
                            self.diagnostics.push(diagnostic);
                        }
                    }
                    if resolved_name == "len"
                        && resolves_to_std
                        && !self.imports_for_current_module().contains("std.string")
                    {
                        let diagnostic = Diagnostic::error(
                            "E1301",
                            "std.string import required to call len",
                            self.file,
                            expr.span,
                        )
                        .with_help("add `import std.string;`");
                        let diagnostic = self.with_missing_import_fix(diagnostic, "std.string");
                        self.diagnostics.push(diagnostic);
                    }

                    if (sig.is_extern || sig.is_unsafe)
                        && !(self.current_function_is_unsafe || self.unsafe_depth > 0)
                    {
                        let target = if sig.is_extern {
                            let abi = sig.extern_abi.as_deref().unwrap_or("<?>");
                            format!("extern \"{}\" function '{}'", abi, rendered_path)
                        } else {
                            format!("unsafe function '{}'", rendered_path)
                        };
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E2122",
                                format!("call to {} requires an explicit unsafe boundary", target),
                                self.file,
                                expr.span,
                            )
                            .with_help(
                                "wrap this call in `unsafe { ... }` or use an `unsafe fn` wrapper",
                            ),
                        );
                    }

                    let (param_to_arg, arg_to_param) = self.build_call_arg_plan(
                        &rendered_path,
                        &sig.param_names,
                        args,
                        arg_names,
                        expr.span,
                    );
                    self.maybe_record_named_call_order(
                        expr.node,
                        args.len(),
                        arg_names,
                        &param_to_arg,
                    );

                    // Arguments are checked against the parameter types with
                    // the callee's generic parameters replaced by what is known
                    // so far (`<?>` otherwise), so a nested generic call or
                    // struct literal never binds its own generics to the
                    // callee's type-variable names. Arguments that still
                    // contain holes afterwards are checked again once the
                    // other arguments have fixed the bindings
                    // (`vec.push(vec.new_vec(), 5)`).
                    let generic_set = sig.generic_params.iter().cloned().collect::<BTreeSet<_>>();
                    let mut generic_bindings =
                        self.explicit_type_args(expr, &sig.generic_params, &rendered_path);
                    if let Some(expected) = expected_ty {
                        let from_result = self.dyn_bindings_from_result(&sig, expected);
                        for (generic, bound) in from_result {
                            generic_bindings.entry(generic).or_insert(bound);
                        }
                    }
                    let mut arg_types = vec!["<?>".to_string(); args.len()];
                    let mut arg_diag_ranges = vec![(0usize, 0usize); args.len()];
                    let mut arg_failed_values = vec![0usize; args.len()];
                    for (arg_idx, arg) in args.iter().enumerate() {
                        let param_idx = arg_to_param.get(arg_idx).copied().flatten();
                        let expected_hint =
                            param_idx.and_then(|idx| sig.params.get(idx)).map(|param| {
                                if generic_set.is_empty() {
                                    param.clone()
                                } else {
                                    substitute_type_vars(param, &generic_bindings, &generic_set)
                                }
                            });
                        let diag_start = self.diagnostics.len();
                        let failed_start = self.failed_values;
                        let arg_ty = self.check_expr_with_expected(
                            arg,
                            locals,
                            allowed_effects,
                            ctx,
                            contract_mode,
                            expected_hint.as_deref(),
                        );
                        arg_diag_ranges[arg_idx] = (diag_start, self.diagnostics.len());
                        arg_failed_values[arg_idx] = self.failed_values - failed_start;
                        if let Some(param) = param_idx.and_then(|idx| sig.params.get(idx)) {
                            if !generic_set.is_empty() {
                                let expected_norm = self.normalize_type(param);
                                let arg_norm = self.normalize_type(&arg_ty);
                                let _ = infer_generic_bindings(
                                    &expected_norm,
                                    &arg_norm,
                                    &generic_set,
                                    &mut generic_bindings,
                                );
                            }
                        }
                        arg_types[arg_idx] = arg_ty;
                    }
                    // The arguments come first: what they fix stays. The expected
                    // result then types the ones that say nothing themselves
                    // (`box.new_box(Nil())` for a `Box[List[Int]]`).
                    if !sig.generic_params.is_empty() {
                        if let Some(expected) = expected_ty {
                            let expected_norm = self.normalize_type(expected);
                            let expected_ret_hint =
                                if sig.is_async && base_type_name(&expected_norm) == "Async" {
                                    extract_generic_args(&expected_norm)
                                        .and_then(|args| args.into_iter().next())
                                        .unwrap_or_else(|| expected.to_string())
                                } else {
                                    expected.to_string()
                                };
                            if !contains_unresolved_type(&expected_ret_hint) {
                                let ret_norm = self.normalize_type(&sig.ret);
                                let expected_ret_norm = self.normalize_type(&expected_ret_hint);
                                infer_generic_bindings(
                                    &ret_norm,
                                    &expected_ret_norm,
                                    &generic_set,
                                    &mut generic_bindings,
                                );
                            }
                        }
                    }

                    if !generic_set.is_empty() {
                        // Re-check in reverse order so the recorded diagnostic
                        // ranges of earlier arguments stay valid.
                        for arg_idx in (0..args.len()).rev() {
                            if !contains_unresolved_type(&arg_types[arg_idx]) {
                                continue;
                            }
                            let Some(param) = arg_to_param
                                .get(arg_idx)
                                .copied()
                                .flatten()
                                .and_then(|idx| sig.params.get(idx))
                            else {
                                continue;
                            };
                            let refined =
                                substitute_type_vars(param, &generic_bindings, &generic_set);
                            if contains_unresolved_type(&refined) {
                                continue;
                            }
                            let (start, end) = arg_diag_ranges[arg_idx];
                            self.diagnostics.drain(start..end);
                            self.failed_values -= arg_failed_values[arg_idx];
                            let failed_start = self.failed_values;
                            let arg_ty = self.check_expr_with_expected(
                                &args[arg_idx],
                                locals,
                                allowed_effects,
                                ctx,
                                contract_mode,
                                Some(&refined),
                            );
                            arg_failed_values[arg_idx] = self.failed_values - failed_start;
                            let expected_norm = self.normalize_type(param);
                            let arg_norm = self.normalize_type(&arg_ty);
                            let _ = infer_generic_bindings(
                                &expected_norm,
                                &arg_norm,
                                &generic_set,
                                &mut generic_bindings,
                            );
                            if !contains_unresolved_type(&arg_norm) {
                                self.expr_type_hints.insert(args[arg_idx].node, arg_norm);
                            }
                            arg_types[arg_idx] = arg_ty;
                        }
                    }

                    // The parameters that got a value with a reported error.
                    // Their generic parameters are not known because of it.
                    let failed_params = arg_to_param
                        .iter()
                        .zip(&arg_failed_values)
                        .filter(|(_, failed)| **failed > 0)
                        .filter_map(|(param, _)| sig.params.get((*param)?).cloned())
                        .collect::<Vec<_>>();

                    if args.len() != sig.params.len() {
                        self.diagnostics.push(Diagnostic::error(
                            "E1213",
                            format!(
                                "function '{}' expects {} args, got {}",
                                rendered_path,
                                sig.params.len(),
                                args.len()
                            ),
                            self.file,
                            expr.span,
                        ));
                    }

                    if !sig.generic_params.is_empty() {
                        for generic in &sig.generic_params {
                            let is_known = generic_bindings.contains_key(generic);
                            if !is_known && self.is_placeholder(sig.symbol, generic) {
                                let ty = crate::type_params::PLACEHOLDER_TYPE;
                                generic_bindings.insert(generic.clone(), ty.to_string());
                            }
                        }
                        let unresolved = sig
                            .generic_params
                            .iter()
                            .filter(|g| !generic_bindings.contains_key(*g))
                            .filter(|g| !any_type_uses_generic_param(&failed_params, g))
                            .cloned()
                            .collect::<Vec<_>>();
                        // With a partially known expected type (a nested argument
                        // of another generic call) inference is deferred: the
                        // enclosing call re-checks this one with a refined type.
                        let expected_is_concrete = expected_ty
                            .map(|expected| !contains_unresolved_type(expected))
                            .unwrap_or(false);
                        // Only the call can name a type parameter that the
                        // signature does not have (`fn none_of[T: W](n: Int)`).
                        let is_only_written = |generic: &String| {
                            !any_type_uses_generic_param(&sig.params, generic)
                                && !type_uses_generic_param(&sig.ret, generic)
                        };
                        let has_type_args = matches!(&expr.kind, ir::ExprKind::Call { type_args, .. } if !type_args.is_empty());
                        if !has_type_args && unresolved.iter().any(is_only_written) {
                            let call = Self::call_with_type_arguments(
                                &rendered_path,
                                &sig.generic_params,
                                &generic_bindings,
                                args.is_empty(),
                            );
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E1212",
                                    format!(
                                        "cannot infer generic parameters for '{}': {}",
                                        rendered_path,
                                        unresolved.join(", ")
                                    ),
                                    self.file,
                                    expr.span,
                                )
                                .with_help(format!(
                                    "write the type arguments, for example `{call}`: the parameters and the result of '{rendered_path}' do not name them all"
                                )),
                            );
                        } else if !unresolved.is_empty() && expected_is_concrete {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E1212",
                                    format!(
                                        "cannot infer generic parameters for '{}': {}",
                                        rendered_path,
                                        unresolved.join(", ")
                                    ),
                                    self.file,
                                    expr.span,
                                )
                                .with_help(
                                    "provide argument values with concrete types or annotate intermediates",
                                ),
                            );
                        }
                    }

                    for (generic_name, bounds) in &sig.generic_bounds {
                        let Some(bound_ty) = generic_bindings.get(generic_name) else {
                            continue;
                        };
                        if contains_unresolved_type(bound_ty) {
                            continue;
                        }
                        for bound_trait in bounds {
                            // The type gets the trait by this `impl`.
                            if self.inherited_from.as_ref() == Some(bound_trait) {
                                continue;
                            }
                            let marker_failure =
                                self.marker_trait_failure_reason(bound_trait, bound_ty);
                            let implemented =
                                self.type_satisfies_trait_bound(bound_trait, bound_ty);
                            if !implemented {
                                let mut diag = Diagnostic::error(
                                    "E1258",
                                    format!(
                                        "type '{}' does not satisfy trait bound '{}: {}'",
                                        bound_ty, generic_name, bound_trait
                                    ),
                                    self.file,
                                    expr.span,
                                );
                                if Self::is_auto_marker_trait(bound_trait) {
                                    let reason = marker_failure.unwrap_or_else(|| {
                                        format!("type '{}' is not {}", bound_ty, bound_trait)
                                    });
                                    diag = diag.with_help(format!(
                                        "{}; use a {}-safe type or move only {} values across concurrency boundaries",
                                        reason, bound_trait, bound_trait
                                    ));
                                } else if let Some(reason) =
                                    self.core_bound_failure(bound_trait, bound_ty)
                                {
                                    diag = diag.with_help(reason);
                                } else if self.type_params_in_scope.contains(bound_ty) {
                                    diag = diag.with_help(format!(
                                        "add the bound to '{}' (`{}: {}`)",
                                        bound_ty, bound_ty, bound_trait
                                    ));
                                } else {
                                    diag = diag.with_help(format!(
                                        "add `impl {}[{}];` or use a type that implements '{}'",
                                        bound_trait, bound_ty, bound_trait
                                    ));
                                }
                                self.diagnostics.push(diag);
                            }
                        }
                    }
                    self.enforce_std_concurrency_send_bounds(
                        resolved_module.as_deref(),
                        &resolved_name,
                        &sig,
                        &generic_bindings,
                        expr.span,
                    );

                    let instantiated_params = sig
                        .params
                        .iter()
                        .map(|param| substitute_type_vars(param, &generic_bindings, &generic_set))
                        .collect::<Vec<_>>();

                    for (param_idx, maybe_arg_idx) in param_to_arg.iter().enumerate() {
                        let Some(arg_idx) = maybe_arg_idx else {
                            continue;
                        };
                        let Some(expected) = instantiated_params.get(param_idx) else {
                            continue;
                        };
                        let mut observed_ty = arg_types
                            .get(*arg_idx)
                            .cloned()
                            .unwrap_or_else(|| "<?>".to_string());
                        if let ir::ExprKind::Var(name) = &args[*arg_idx].kind {
                            if let Some(local_ty) = locals.get(name).cloned() {
                                let expected_norm = self.normalize_type(expected);
                                if contains_unresolved_type(&local_ty)
                                    && !contains_unresolved_type(&expected_norm)
                                    && !contains_symbolic_generic_type(&expected_norm)
                                    && self.types_compatible(&expected_norm, &local_ty)
                                {
                                    let refined =
                                        self.merge_compatible_types(&local_ty, &expected_norm);
                                    if !contains_unresolved_type(&refined) {
                                        locals.insert(name.clone(), refined.clone());
                                        observed_ty = refined;
                                    }
                                } else {
                                    observed_ty = self.dereferenced_type(&args[*arg_idx], local_ty);
                                }
                            }
                        }
                        if !self.argument_type_compatible(expected, &observed_ty, &args[*arg_idx]) {
                            self.push_type_mismatch(
                                expected,
                                &observed_ty,
                                Diagnostic::error(
                                    "E1214",
                                    format!(
                                        "argument {} to '{}' expected '{}', found '{}'",
                                        param_idx + 1,
                                        rendered_path,
                                        expected,
                                        observed_ty
                                    ),
                                    self.file,
                                    args[*arg_idx].span,
                                ),
                            );
                        }
                        if contains_unresolved_type(expected) {
                            self.observe_fn_param_hole(&resolved_name, param_idx, &observed_ty);
                        }
                    }

                    if !contract_mode {
                        self.check_total_callee(expr, &sig, &rendered_path);
                        if let (true, Some(receiver)) = (sig.mutable_receiver, args.first()) {
                            self.check_total_receiver(receiver, expr.span);
                        }
                    }
                    if !sig.effects.is_empty() {
                        if contract_mode {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E2002",
                                    "contracts must be pure; effectful call found",
                                    self.file,
                                    expr.span,
                                )
                                .with_help("remove IO/time/rand/net/fs calls from requires/ensures/invariant"),
                            );
                        }
                        for effect in &sig.effects {
                            ctx.effects_used.insert(effect.clone());
                        }
                        // In a total function E2012 reports `panic` and
                        // `diverge` callees instead.
                        let in_total = self.total_active();
                        let missing = sig
                            .effects
                            .difference(allowed_effects)
                            .filter(|effect| {
                                !(in_total && crate::effects::is_control_effect(effect))
                            })
                            .cloned()
                            .collect::<Vec<_>>();
                        if !missing.is_empty() {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E2001",
                                    format!(
                                        "calling '{}' requires undeclared effects: {}",
                                        rendered_path,
                                        missing.join(", ")
                                    ),
                                    self.file,
                                    expr.span,
                                )
                                .with_help(format!(
                                    "add `effects {{ {} }}` on the enclosing function",
                                    missing.join(", ")
                                )),
                            );
                        }
                    }

                    let callee_key =
                        self.resolved_function_key(&resolved_name, callee_module.as_deref());
                    if contract_mode {
                        self.record_indirect_use(callee_key, IndirectUseKind::Implicit);
                    } else {
                        self.record_call_edge(&callee_key, expr.span);
                    }

                    self.check_polymorphic_recursion(
                        &resolved_name,
                        callee_module.as_deref(),
                        &generic_bindings,
                        expr.span,
                    );
                    let mut ret_ty =
                        substitute_type_vars(&sig.ret, &generic_bindings, &generic_set);
                    self.validate_collection_element_types(&ret_ty, expr.span);
                    if sig.is_async {
                        ret_ty = format!("Async[{ret_ty}]");
                    }
                    if contains_unresolved_type(&ret_ty) {
                        if let Some(expected) = expected_ty {
                            let expected_norm = self.normalize_type(expected);
                            if self.types_compatible(&ret_ty, &expected_norm) {
                                let merged = self.merge_compatible_types(&ret_ty, &expected_norm);
                                self.observe_fn_return_hole(&resolved_name, &merged);
                                ret_ty = merged;
                                if !generic_set.is_empty() && !sig.is_async {
                                    let sig_ret = self.normalize_type(&sig.ret);
                                    let resolved_ret = self.normalize_type(&ret_ty);
                                    let _ = infer_generic_bindings(
                                        &sig_ret,
                                        &resolved_ret,
                                        &generic_set,
                                        &mut generic_bindings,
                                    );
                                }
                            }
                        }
                    }
                    if !generic_set.is_empty() {
                        self.record_generic_argument_hints(
                            &generic_set,
                            &generic_bindings,
                            args,
                            &arg_types,
                            &arg_to_param,
                            &sig.params,
                        );
                    }
                    if !generic_bindings.is_empty() {
                        let callee =
                            self.resolved_function_key(&resolved_name, callee_module.as_deref());
                        let bindings = generic_bindings
                            .iter()
                            .map(|(param, bound)| (param.clone(), self.normalize_type(bound)))
                            .collect();
                        self.generic_call_sites.push(GenericCallSite {
                            caller: self.current_function.clone(),
                            caller_type_params: self.type_params_in_scope.clone(),
                            callee,
                            bindings,
                            file: self.file.to_string(),
                            span: expr.span,
                        });
                    }
                    if contains_unresolved_type(&ret_ty) {
                        self.observe_fn_return_hole(&resolved_name, &ret_ty);
                    }
                    self.open_calls.remove(&expr.node);
                    self.call_type_args.remove(&expr.node);
                    // Code generation sees the explicitly chosen instance
                    // through the call's result type.
                    if matches!(&expr.kind, ir::ExprKind::Call { type_args, .. } if !type_args.is_empty())
                        && !contains_unresolved_type(&ret_ty)
                    {
                        self.expr_type_hints
                            .insert(expr.node, self.normalize_type(&ret_ty));
                    }
                    if matches!(&expr.kind, ir::ExprKind::Call { type_args, .. } if !type_args.is_empty())
                    {
                        self.convert_to_explicit_type_args(
                            args,
                            &arg_types,
                            &arg_to_param,
                            &instantiated_params,
                        );
                    }
                    let param_inferred = (0..sig.params.len())
                        .map(|idx| {
                            self.fn_param_inferred
                                .get(&(resolved_name.clone(), idx))
                                .cloned()
                        })
                        .collect::<Vec<_>>();
                    let return_inferred = self.fn_return_inferred.get(&resolved_name).cloned();
                    if let Some(sig_mut) = self.functions.get_mut(&resolved_name) {
                        for (idx, inferred) in param_inferred.into_iter().enumerate() {
                            if let Some(inferred) = inferred {
                                sig_mut.params[idx] = merge_types(&sig_mut.params[idx], &inferred);
                            }
                        }
                        if let Some(inferred_ret) = return_inferred {
                            sig_mut.ret = merge_types(&sig_mut.ret, &inferred_ret);
                        }
                    }
                    // An open argument is the cause when it is a call that is
                    // reported itself, or a binding: its `let` reports it, or a
                    // later use still fixes both types.
                    let has_open_argument = arg_types.iter().any(|ty| contains_unresolved_type(ty))
                        && (names_open_local(args, locals)
                            || args.iter().any(|arg| self.has_open_call(arg))
                            || args.iter().any(|arg| self.has_error_in(arg)));
                    if !sig.generic_params.is_empty() && contains_unresolved_type(&ret_ty) {
                        let has_own_cause = failed_params.is_empty()
                            || sig.generic_params.iter().any(|g| {
                                type_uses_generic_param(&sig.ret, g)
                                    && generic_bindings
                                        .get(g)
                                        .is_none_or(|bound| contains_unresolved_type(bound))
                                    && !any_type_uses_generic_param(&failed_params, g)
                            });
                        let message = format!(
                            "cannot fully resolve return type for generic call '{}': inferred '{}'",
                            rendered_path, ret_ty
                        );
                        if expected_ty.is_some() && has_own_cause {
                            self.diagnostics.push(
                                Diagnostic::error("E1212", message, self.file, expr.span)
                                    .with_help(
                                    "add explicit type annotations to constrain generic inference",
                                ),
                            );
                        } else if has_own_cause && !has_open_argument {
                            let open_call = OpenCall {
                                code: "E1212",
                                file: self.file.to_string(),
                                span: expr.span,
                                message,
                                help: self.type_arguments_help(
                                    &rendered_path,
                                    &sig.generic_params,
                                    &generic_bindings,
                                    args.is_empty(),
                                ),
                            };
                            self.open_calls.insert(expr.node, open_call);
                        }
                    } else if !has_open_argument {
                        // `has(None())`: the result does not name the type that
                        // is missing, so nothing after the call can fix it.
                        let open = sig
                            .generic_params
                            .iter()
                            .filter(|g| {
                                (generic_bindings.get(*g))
                                    .is_some_and(|ty| contains_unresolved_type(ty))
                                    && !any_type_uses_generic_param(&failed_params, g)
                            })
                            .cloned()
                            .collect::<Vec<_>>();
                        if !open.is_empty() {
                            let open_call = OpenCall {
                                code: "E1212",
                                file: self.file.to_string(),
                                span: expr.span,
                                message: format!(
                                    "cannot infer generic parameters for '{}': {}",
                                    rendered_path,
                                    open.join(", ")
                                ),
                                help: self.type_arguments_help(
                                    &rendered_path,
                                    &sig.generic_params,
                                    &generic_bindings,
                                    args.is_empty(),
                                ),
                            };
                            self.open_calls.insert(expr.node, open_call);
                        }
                    }
                    if !sig.generic_params.is_empty() {
                        let applied = sig
                            .generic_params
                            .iter()
                            .map(|g| {
                                generic_bindings
                                    .get(g)
                                    .cloned()
                                    .unwrap_or_else(|| "<?>".to_string())
                            })
                            .collect::<Vec<_>>();
                        if applied.iter().all(|arg| !contains_unresolved_type(arg)) {
                            // The resolved callee's own symbol: a bare-name
                            // lookup would pick std `first[T]` over a user
                            // `first[T]` that shadows it.
                            let symbol = sig.symbol.or_else(|| {
                                resolved_module
                                    .as_ref()
                                    .and_then(|module| {
                                        self.resolution
                                            .module_function_infos
                                            .get(&(module.clone(), resolved_name.clone()))
                                    })
                                    .or_else(|| self.resolution.functions.get(&resolved_name))
                                    .map(|f| f.symbol)
                            });
                            if let Some(callee) = symbol {
                                let types = applied.clone();
                                self.call_type_args
                                    .insert(expr.node, ir::CallTypeArgs { callee, types });
                            }
                            self.record_instantiation(
                                ir::GenericInstantiationKind::Function,
                                &resolved_name,
                                symbol,
                                &applied,
                                expr.span,
                            );
                        }
                    }
                    return ret_ty;
                }

                if !qualified {
                    let (enum_filter, variant_name) = match split_variant_path(&name) {
                        Some((enum_name, variant)) => (Some(enum_name), variant),
                        None => (None, name.as_str()),
                    };
                    let mut candidates = self.find_variants(variant_name);
                    if let Some(enum_name) = enum_filter {
                        candidates.retain(|c| {
                            Self::unqualified_name(&c.enum_name)
                                == Self::unqualified_name(enum_name)
                        });
                        if candidates.is_empty() && self.find_enum(enum_name).is_some() {
                            self.diagnostics.push(Diagnostic::error(
                                "E1244",
                                format!(
                                    "unknown variant '{}' for enum '{}'",
                                    variant_name, enum_name
                                ),
                                self.file,
                                callee.span,
                            ));
                            return "<?>".to_string();
                        }
                    }
                    if candidates.len() > 1 {
                        if let Some(expected_enum) = expected_ty
                            .and_then(|expected| self.extract_expected_enum_name(expected))
                        {
                            candidates.retain(|c| c.enum_name == expected_enum);
                        }
                    }
                    self.prefer_own_variants(&mut candidates);
                    if candidates.len() > 1 {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E2104",
                                format!(
                                    "ambiguous variant '{}' found in enums: {}",
                                    name,
                                    candidates
                                        .iter()
                                        .map(|c| c.enum_name.clone())
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                ),
                                self.file,
                                expr.span,
                            )
                            .with_help(
                                "use a typed context (annotation) to disambiguate the variant",
                            ),
                        );
                        return "<?>".to_string();
                    }

                    if let Some(candidate) = candidates.first() {
                        if enum_filter.is_none()
                            && self.other_enum_has_variant(&candidate.enum_name, variant_name)
                        {
                            // Code generation sees the enums of all modules.
                            let callee = format!("{}::{variant_name}", candidate.enum_name);
                            self.variant_callees.insert(expr.node, callee);
                        }
                        let generic_set = candidate
                            .generic_params
                            .iter()
                            .cloned()
                            .collect::<BTreeSet<_>>();
                        let mut generic_bindings =
                            self.explicit_type_args(expr, &candidate.generic_params, &name);
                        // Bindings fixed by the context (`let o: Option[Int]
                        // = Some(small)`): the payload is then a value of
                        // type `Int`, into which a narrower integer widens.
                        let contextual_bindings = self.enum_constructor_contextual_bindings(
                            &candidate.enum_name,
                            &candidate.generic_params,
                            &generic_set,
                            &generic_bindings,
                            expected_ty,
                        );

                        // The parts of the payload that got a value with a
                        // reported error, as `failed_params` of a call.
                        let mut failed_parts = Vec::new();
                        if let Some(payload_ty) = &candidate.payload {
                            let payload_norm = self.normalize_type(payload_ty);
                            let payload_hint = contextual_bindings
                                .as_ref()
                                .map(|bindings| {
                                    self.normalize_type(&substitute_type_vars(
                                        &payload_norm,
                                        bindings,
                                        &generic_set,
                                    ))
                                })
                                .filter(|hint| !contains_unresolved_type(hint));
                            // `V(a, b)` builds the tuple payload of a
                            // multi-field variant.
                            let tuple_arity = (base_type_name(&payload_norm)
                                == TUPLE_INTERNAL_NAME)
                                .then(|| {
                                    extract_generic_args(&payload_norm).map(|items| items.len())
                                })
                                .flatten();
                            let arg_ty = if args.len() == 1 {
                                let failed_start = self.failed_values;
                                let arg_ty = self.check_expr_with_expected(
                                    &args[0],
                                    locals,
                                    allowed_effects,
                                    ctx,
                                    contract_mode,
                                    payload_hint.as_deref(),
                                );
                                if self.failed_values > failed_start {
                                    failed_parts.push(payload_norm.clone());
                                }
                                let arg_norm = self.normalize_type(&arg_ty);
                                let hint = payload_hint.unwrap_or_else(|| {
                                    substitute_type_vars(
                                        &payload_norm,
                                        &generic_bindings,
                                        &generic_set,
                                    )
                                });
                                self.record_part_type(&args[0], &arg_norm, &hint);
                                let arg_is_tuple = base_type_name(&arg_norm) == TUPLE_INTERNAL_NAME;
                                match tuple_arity {
                                    Some(arity)
                                        if arity > 1
                                            && !arg_is_tuple
                                            && !contains_unresolved_type(&arg_ty) =>
                                    {
                                        self.diagnostics.push(Diagnostic::error(
                                            "E1215",
                                            format!(
                                                "variant '{}' expects {} payload argument(s), found 1",
                                                name, arity
                                            ),
                                            self.file,
                                            expr.span,
                                        ));
                                        None
                                    }
                                    _ => Some(arg_ty),
                                }
                            } else if args.len() > 1 && tuple_arity == Some(args.len()) {
                                let item_hints = payload_hint
                                    .as_deref()
                                    .and_then(extract_generic_args)
                                    .filter(|hints| hints.len() == args.len());
                                let item_types =
                                    extract_generic_args(&payload_norm).unwrap_or_default();
                                // Without a hint from the context, the earlier
                                // arguments type the later ones: `Nil()` in
                                // `Cons("a", box.new_box(Nil()))`.
                                let mut known = generic_bindings.clone();
                                let items = args
                                    .iter()
                                    .zip(&item_types)
                                    .enumerate()
                                    .map(|(idx, (arg, item_type))| {
                                        let hint = match &item_hints {
                                            Some(hints) => Some(hints[idx].clone()),
                                            None => Some(substitute_type_vars(
                                                item_type,
                                                &known,
                                                &generic_set,
                                            ))
                                            .filter(|hint| !contains_unresolved_type(hint)),
                                        };
                                        let failed_start = self.failed_values;
                                        let ty = self.check_expr_with_expected(
                                            arg,
                                            locals,
                                            allowed_effects,
                                            ctx,
                                            contract_mode,
                                            hint.as_deref(),
                                        );
                                        if self.failed_values > failed_start {
                                            failed_parts.push(item_type.clone());
                                        }
                                        let item_norm = self.normalize_type(&ty);
                                        self.record_part_type(
                                            arg,
                                            &item_norm,
                                            hint.as_deref().unwrap_or("<?>"),
                                        );
                                        infer_generic_bindings(
                                            item_type,
                                            &item_norm,
                                            &generic_set,
                                            &mut known,
                                        );
                                        ty
                                    })
                                    .collect::<Vec<_>>();
                                Some(format!("{}[{}]", TUPLE_INTERNAL_NAME, items.join(", ")))
                            } else {
                                let expected = tuple_arity.unwrap_or(1);
                                self.diagnostics.push(Diagnostic::error(
                                    "E1215",
                                    format!(
                                        "variant '{}' expects {} payload argument(s), found {}",
                                        name,
                                        expected,
                                        args.len()
                                    ),
                                    self.file,
                                    expr.span,
                                ));
                                None
                            };
                            if let Some(arg_ty) = arg_ty {
                                let arg_norm = self.normalize_type(&arg_ty);
                                // Try the context's bindings first; a payload
                                // that does not fit them keeps its own type,
                                // and the context reports the mismatch.
                                let mut inferred = false;
                                if let Some(mut bindings) = contextual_bindings.clone() {
                                    if infer_generic_bindings(
                                        &payload_norm,
                                        &arg_norm,
                                        &generic_set,
                                        &mut bindings,
                                    ) {
                                        generic_bindings = bindings;
                                        inferred = true;
                                    }
                                }
                                if !inferred {
                                    inferred = infer_generic_bindings(
                                        &payload_norm,
                                        &arg_norm,
                                        &generic_set,
                                        &mut generic_bindings,
                                    );
                                }
                                if !inferred {
                                    self.diagnostics.push(Diagnostic::error(
                                        "E1216",
                                        format!(
                                            "variant '{}' payload type mismatch: expected '{}', found '{}'",
                                            name, payload_ty, arg_ty
                                        ),
                                        self.file,
                                        args[0].span,
                                    ));
                                }
                            }
                        } else if !args.is_empty() {
                            self.diagnostics.push(Diagnostic::error(
                                "E1217",
                                format!("variant '{}' takes no payload", name),
                                self.file,
                                expr.span,
                            ));
                        }

                        if candidate.generic_params.is_empty() {
                            return candidate.enum_name.clone();
                        }

                        if let Some(expected) = expected_ty {
                            let expected_norm = self.normalize_type(expected);
                            if base_type_name(&expected_norm) == candidate.enum_name {
                                let enum_template = format!(
                                    "{}[{}]",
                                    candidate.enum_name,
                                    candidate.generic_params.join(", ")
                                );
                                let template_norm = self.normalize_type(&enum_template);
                                infer_generic_bindings(
                                    &template_norm,
                                    &expected_norm,
                                    &generic_set,
                                    &mut generic_bindings,
                                );
                            }
                        }

                        let applied = candidate
                            .generic_params
                            .iter()
                            .map(|g| {
                                generic_bindings
                                    .get(g)
                                    .cloned()
                                    .unwrap_or_else(|| "<?>".to_string())
                            })
                            .collect::<Vec<_>>();
                        if applied.iter().any(|ty| contains_unresolved_type(ty)) {
                            let has_own_cause = candidate.generic_params.iter().zip(&applied).any(
                                |(generic, ty)| {
                                    contains_unresolved_type(ty)
                                        && !any_type_uses_generic_param(&failed_parts, generic)
                                },
                            );
                            if has_own_cause {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E1212",
                                        format!(
                                            "cannot infer generic parameters for enum '{}'",
                                            candidate.enum_name
                                        ),
                                        self.file,
                                        expr.span,
                                    )
                                    .with_help("add a type annotation at the call site"),
                                );
                            }
                        } else {
                            self.record_instantiation(
                                ir::GenericInstantiationKind::Enum,
                                &candidate.enum_name,
                                Some(candidate.enum_symbol),
                                &applied,
                                expr.span,
                            );
                        }
                        let inferred_args = self.args_not_fixed_by_expected(
                            &candidate.enum_name,
                            &candidate.generic_params,
                            &applied,
                            expected_ty,
                        );
                        self.check_type_argument_bounds(
                            &candidate.enum_name,
                            &inferred_args,
                            expr.span,
                        );
                        return format!("{}[{}]", candidate.enum_name, applied.join(", "));
                    }
                }

                self.report_unknown_callable(&rendered_path, callee, args, locals);
                "<?>".to_string()
            }
            ir::ExprKind::Closure {
                params,
                ret_type,
                body,
            } => {
                let annotated_ret = self
                    .types
                    .get(ret_type)
                    .cloned()
                    .unwrap_or_else(|| "<?>".to_string());
                self.check_written_type(&annotated_ret, expr.span);
                // Without `-> T` the return type comes from the expected
                // `Fn` type when it is known, else from the body.
                let infer_ret = annotated_ret == "<?>";

                let expected_fn = expected_ty.and_then(parse_fn_type);
                let declared_ret = match &expected_fn {
                    Some((_, expected_ret)) if infer_ret && self.is_fixed_type(expected_ret) => {
                        self.normalize_type(expected_ret)
                    }
                    _ => annotated_ret.clone(),
                };
                if let Some((expected_params, _)) = &expected_fn {
                    if expected_params.len() != params.len() {
                        self.diagnostics.push(Diagnostic::error(
                            "E1284",
                            format!(
                                "closure expected {} parameter(s) from context, found {}",
                                expected_params.len(),
                                params.len()
                            ),
                            self.file,
                            expr.span,
                        ));
                    }
                }

                let mut closure_locals = locals.clone();
                let mut closure_param_tys = Vec::new();
                for (_idx, param) in params.iter().enumerate() {
                    let inferred_expected_param = expected_fn
                        .as_ref()
                        .and_then(|(params, _)| params.get(_idx))
                        .map(|expected| self.normalize_type(expected))
                        .filter(|expected| self.is_fixed_type(expected));
                    let param_ty = if let Some(ty) = param.ty {
                        self.types
                            .get(&ty)
                            .cloned()
                            .unwrap_or_else(|| "<?>".to_string())
                    } else if let Some(expected_param) = inferred_expected_param {
                        expected_param
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1280",
                                format!("cannot infer type for closure parameter '{}'", param.name),
                                self.file,
                                param.span,
                            )
                            .with_help(
                                "add an explicit closure parameter type or pass the closure where an expected Fn type is known",
                            ),
                        );
                        "<?>".to_string()
                    };
                    self.check_written_type(&param_ty, param.span);
                    closure_locals.insert(param.name.clone(), param_ty.clone());
                    closure_param_tys.push(param_ty);
                }

                // `return` in a closure leaves the closure, and `break`/`continue`
                // cannot target loops outside it.
                let outer_fn_ret = ctx.fn_ret.replace(declared_ret.clone());
                let outer_loops = std::mem::take(&mut ctx.loop_stack);
                let body_diags = self.diagnostics.len();
                let mut body_ty = self.check_block(
                    body,
                    &mut closure_locals.clone(),
                    &declared_ret,
                    allowed_effects,
                    ctx,
                    contract_mode,
                );
                let mut declared_ret = declared_ret;
                if declared_ret == "<?>" {
                    let inferred = if body_ty == NEVER_TYPE {
                        "()".to_string()
                    } else {
                        body_ty.clone()
                    };
                    if contains_unresolved_type(&inferred) {
                        if self.diagnostics.len() == body_diags {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E1280",
                                    "cannot infer the return type of this closure",
                                    self.file,
                                    expr.span,
                                )
                                .with_help("annotate it: `|x: Int| -> Int { ... }`"),
                            );
                        }
                    } else if ir::block_contains_return(body)
                        && self.diagnostics.len() == body_diags
                    {
                        // Check `return` values against the inferred type.
                        ctx.fn_ret = Some(inferred.clone());
                        body_ty = self.check_block(
                            body,
                            &mut closure_locals.clone(),
                            &inferred,
                            allowed_effects,
                            ctx,
                            contract_mode,
                        );
                    }
                    declared_ret = inferred;
                }
                ctx.fn_ret = outer_fn_ret;
                ctx.loop_stack = outer_loops;
                // Runs after the body is checked so `&mut self` method calls
                // in it are resolved.
                self.check_closure_capture_mutation(expr.node, params, body, locals);
                if !self.types_compatible(&declared_ret, &body_ty) {
                    self.push_type_mismatch(
                        &declared_ret,
                        &body_ty,
                        Diagnostic::error(
                            "E1281",
                            format!(
                                "closure body type '{}' does not match declared return '{}'",
                                body_ty, declared_ret
                            ),
                            self.file,
                            body.span,
                        ),
                    );
                }

                if let Some((expected_params, expected_ret)) = &expected_fn {
                    for (idx, (expected_param, actual_param)) in expected_params
                        .iter()
                        .zip(closure_param_tys.iter())
                        .enumerate()
                    {
                        if contains_unresolved_type(expected_param)
                            || contains_symbolic_generic_type(expected_param)
                        {
                            continue;
                        }
                        if !self.types_compatible(expected_param, actual_param) {
                            self.diagnostics.push(Diagnostic::error(
                                "E1285",
                                format!(
                                    "closure parameter {} expected '{}', found '{}'",
                                    idx + 1,
                                    expected_param,
                                    actual_param
                                ),
                                self.file,
                                expr.span,
                            ));
                        }
                    }
                    if !contains_unresolved_type(expected_ret)
                        && !contains_symbolic_generic_type(expected_ret)
                        && !self.types_compatible(expected_ret, &declared_ret)
                    {
                        self.diagnostics.push(Diagnostic::error(
                            "E1286",
                            format!(
                                "closure return '{}' does not match expected '{}'",
                                declared_ret, expected_ret
                            ),
                            self.file,
                            expr.span,
                        ));
                    }
                }

                self.closure_signatures.insert(
                    expr.node,
                    ClosureSignature {
                        params: closure_param_tys.clone(),
                        ret: declared_ret.clone(),
                    },
                );
                render_fn_type(&closure_param_tys, &declared_ret)
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                let cond_ty = self.check_expr(cond, locals, allowed_effects, ctx, contract_mode);
                if self.normalize_type(&cond_ty) != "Bool" && !self.has_failed(&cond_ty) {
                    self.diagnostics.push(Diagnostic::error(
                        "E1219",
                        "if condition must be Bool",
                        self.file,
                        cond.span,
                    ));
                }
                let branch_expected = expected_ty.unwrap_or("()");
                let then_ty = self.check_block(
                    then_block,
                    locals,
                    branch_expected,
                    allowed_effects,
                    ctx,
                    contract_mode,
                );
                let else_ty = self.check_block(
                    else_block,
                    locals,
                    branch_expected,
                    allowed_effects,
                    ctx,
                    contract_mode,
                );
                // The parser gives `if` without `else` an empty, zero-width
                // else block.
                let else_missing = else_block.stmts.is_empty()
                    && else_block.tail.is_none()
                    && else_block.span.start == else_block.span.end;
                if !self.is_never_type(&then_ty) && !self.types_compatible(&then_ty, &else_ty) {
                    let diagnostic = if else_missing {
                        Diagnostic::error(
                            "E1220",
                            format!(
                                "`if` without `else` has type '()', but its branch has type '{}'",
                                then_ty
                            ),
                            self.file,
                            expr.span,
                        )
                        .with_help(
                            "add an `else` branch, or end the branch with `;` to discard its value",
                        )
                    } else {
                        Diagnostic::error(
                            "E1220",
                            format!(
                                "if branches must have same type (then '{}', else '{}')",
                                then_ty, else_ty
                            ),
                            self.file,
                            expr.span,
                        )
                    };
                    self.diagnostics.push(diagnostic);
                    "<?>".to_string()
                } else {
                    self.merge_compatible_types(&then_ty, &else_ty)
                }
            }
            ir::ExprKind::While { cond, body, label } => {
                if !contract_mode {
                    self.report_total_nontermination(
                        expr.span,
                        "a `while` loop may run forever".to_string(),
                        "use `for i in a..b` (or `a..=b`), whose end is fixed when the loop starts",
                    );
                    if matches!(cond.kind, ir::ExprKind::Bool(true))
                        && crate::totality::loop_never_exits(body)
                    {
                        self.note_diverging_loop("while true", expr.span, allowed_effects, ctx);
                    }
                }
                let cond_ty = self.check_expr(cond, locals, allowed_effects, ctx, contract_mode);
                if self.normalize_type(&cond_ty) != "Bool" && !self.has_failed(&cond_ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1273",
                            format!("while condition must be Bool, found '{}'", cond_ty),
                            self.file,
                            cond.span,
                        )
                        .with_help("use a Bool expression as the while condition"),
                    );
                }
                self.check_new_loop_label(label.as_deref(), expr.span, ctx);
                ctx.loop_stack.push(LoopContext {
                    break_ty: Some("()".to_string()),
                    label: label.clone(),
                });
                let _ = self.check_block(body, locals, "()", allowed_effects, ctx, contract_mode);
                let loop_ctx = ctx.loop_stack.pop().unwrap_or_default();
                loop_ctx.break_ty.unwrap_or_else(|| "()".to_string())
            }
            ir::ExprKind::Loop { body, label } => {
                if !contract_mode {
                    self.check_total_loop(body, expr.span);
                    if crate::totality::loop_never_exits(body) {
                        self.note_diverging_loop("loop", expr.span, allowed_effects, ctx);
                    }
                }
                self.check_new_loop_label(label.as_deref(), expr.span, ctx);
                ctx.loop_stack.push(LoopContext {
                    break_ty: None,
                    label: label.clone(),
                });
                let _ = self.check_block(body, locals, "()", allowed_effects, ctx, contract_mode);
                let loop_ctx = ctx.loop_stack.pop().unwrap_or_default();
                // A `loop` without `break` only exits through `return` or a
                // panic, so it never produces a value.
                loop_ctx.break_ty.unwrap_or_else(|| NEVER_TYPE.to_string())
            }
            ir::ExprKind::Break {
                expr: break_expr,
                label,
            } => {
                if ctx.loop_stack.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1275",
                            "`break` may only be used inside a loop",
                            self.file,
                            expr.span,
                        )
                        .with_help("move `break` into a `while` or `loop` body"),
                    );
                    return "<?>".to_string();
                }

                let break_ty = if let Some(break_expr) = break_expr {
                    self.check_expr(break_expr, locals, allowed_effects, ctx, contract_mode)
                } else {
                    "()".to_string()
                };

                let Some(target) = self.loop_target(label.as_deref(), "break", expr.span, ctx)
                else {
                    return NEVER_TYPE.to_string();
                };
                let loop_ctx = &mut ctx.loop_stack[target];
                let break_ty = if break_ty == NEVER_TYPE {
                    "()".to_string()
                } else {
                    break_ty
                };
                match &loop_ctx.break_ty {
                    Some(expected) => {
                        if !self.types_compatible(expected, &break_ty) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E1274",
                                    format!(
                                        "break type '{}' does not match loop break type '{}'",
                                        break_ty, expected
                                    ),
                                    self.file,
                                    expr.span,
                                )
                                .with_help("ensure every `break` in the loop has the same type"),
                            );
                        }
                    }
                    None => {
                        loop_ctx.break_ty = Some(break_ty);
                    }
                }
                // `break` transfers control to the loop exit; the expression
                // itself never produces a value.
                NEVER_TYPE.to_string()
            }
            ir::ExprKind::Continue { label } => {
                if ctx.loop_stack.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1276",
                            "`continue` may only be used inside a loop",
                            self.file,
                            expr.span,
                        )
                        .with_help("move `continue` into a `while` or `loop` body"),
                    );
                    return "<?>".to_string();
                }
                let _ = self.loop_target(label.as_deref(), "continue", expr.span, ctx);
                NEVER_TYPE.to_string()
            }
            ir::ExprKind::Return { expr: value } => {
                let fn_ret_ty = ctx.fn_ret.clone().unwrap_or_else(|| "()".to_string());
                let expected_fn_ret_ty = self.normalize_type(&fn_ret_ty);
                self.check_return(
                    value.as_deref(),
                    expr.span,
                    locals,
                    allowed_effects,
                    ctx,
                    contract_mode,
                    &fn_ret_ty,
                    &expected_fn_ret_ty,
                );
                NEVER_TYPE.to_string()
            }
            ir::ExprKind::Match {
                expr: scrutinee,
                arms,
            } => {
                let start = self.findings_so_far();
                let scrutinee_ty = self.check_through_reference(
                    scrutinee,
                    locals,
                    allowed_effects,
                    ctx,
                    contract_mode,
                );
                let scrutinee_ty = self.complete_value_type(
                    scrutinee,
                    scrutinee_ty,
                    start,
                    locals,
                    allowed_effects,
                    ctx,
                    contract_mode,
                    |checker, _, open_ty| checker.complete_matched_type(open_ty, expected_ty, arms),
                );
                self.record_instantiation_from_applied_type(&scrutinee_ty, expr.span);
                let mut arm_types = Vec::new();
                let match_ty = self.normalize_type(&scrutinee_ty);
                let column = vec![match_ty.clone()];
                // The scrutinee failed to check and its error is reported:
                // its arms' patterns cannot be judged against it, so they
                // only bind their names (a `for` loop over a source that is
                // not iterable matches on `step.item`).
                let failed_scrutinee = match_ty == "<?>";
                self.open_calls.remove(&expr.node);
                let is_open_value = contains_unresolved_type(&match_ty)
                    && !failed_scrutinee
                    && self.failed_values == start.2
                    && !names_open_local(std::slice::from_ref(scrutinee), locals);
                let open_findings = is_open_value.then(|| {
                    let diagnostics = self.diagnostics[start.0..].to_vec();
                    (diagnostics, self.typed_holes[start.1..].to_vec())
                });
                let mut arm_scopes = Vec::new();
                // Unguarded arms seen so far, as rows of the usefulness matrix.
                let mut covered: Vec<Vec<match_usefulness::Pat>> = Vec::new();

                for arm in arms {
                    let arm_pat = self.pattern_to_usefulness(&arm.pattern, &match_ty);
                    let redundant = !failed_scrutinee
                        && !match_usefulness::is_useful(
                            &covered,
                            std::slice::from_ref(&arm_pat),
                            &column,
                            self,
                        );
                    if redundant {
                        // The catch-all arm of a desugared `if let`,
                        // `while let` or `let ... else` is unreachable when
                        // the pattern always matches.
                        let (message, help) = match desugared_arm_kind(&arm.pattern) {
                            Some(DesugaredArm::IfLetElse) => (
                                "`if let` pattern always matches",
                                "use `let` instead of `if let`",
                            ),
                            Some(DesugaredArm::WhileLetEnd) => (
                                "`while let` pattern always matches, so the loop never ends this way",
                                "use `loop` with a plain `let`",
                            ),
                            Some(DesugaredArm::LetElse) => (
                                "`let ... else` pattern always matches",
                                "remove the `else` block",
                            ),
                            None => (
                                "unreachable match arm",
                                "remove this arm or place it before earlier overlapping patterns",
                            ),
                        };
                        self.diagnostics.push(
                            Diagnostic::error("E1251", message, self.file, arm.span)
                                .with_help(help),
                        );
                    }
                    let mut arm_scope = locals.clone();
                    let mut bound_names = BTreeSet::new();
                    if failed_scrutinee {
                        let mut names = BTreeSet::new();
                        collect_pattern_bindings(&arm.pattern, &mut names);
                        for name in names {
                            arm_scope.insert(name, "<?>".to_string());
                        }
                    } else {
                        self.check_pattern(
                            &arm.pattern,
                            &scrutinee_ty,
                            &mut arm_scope,
                            &mut bound_names,
                        );
                    }
                    if let Some(guard) = &arm.guard {
                        let guard_ty = self.check_expr(
                            guard,
                            &mut arm_scope,
                            allowed_effects,
                            ctx,
                            contract_mode,
                        );
                        if self.normalize_type(&guard_ty) != "Bool" && !self.has_failed(&guard_ty) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E1270",
                                    format!("match guard must be Bool, found '{}'", guard_ty),
                                    self.file,
                                    guard.span,
                                )
                                .with_help("make the guard expression evaluate to Bool"),
                            );
                        }
                    } else {
                        covered.push(vec![arm_pat]);
                    }
                    let mut body_ty = self.check_expr_with_expected(
                        &arm.body,
                        &mut arm_scope,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        expected_ty,
                    );
                    arm_scopes.push(arm_scope);
                    if desugared_arm_kind(&arm.pattern) == Some(DesugaredArm::LetElse)
                        && !self.is_never_type(&body_ty)
                        && !contains_unresolved_type(&body_ty)
                    {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1302",
                                format!(
                                    "the `else` block of `let ... else` must diverge, but it has type '{}'",
                                    body_ty
                                ),
                                self.file,
                                arm.body.span,
                            )
                            .with_help("end the block with `return`, `break`, `continue` or `panic(...)`"),
                        );
                        body_ty = NEVER_TYPE.to_string();
                    }
                    arm_types.push(body_ty);
                }
                if let Some(findings) = open_findings {
                    let results = expected_ty.into_iter();
                    let results = results.chain(arm_types.iter().map(String::as_str));
                    let result_ty = results
                        .filter(|ty| !self.is_never_type(ty))
                        .find(|ty| !contains_unresolved_type(ty))
                        .map(str::to_string);
                    let completed = self.matched_type_from_arms(
                        scrutinee,
                        &match_ty,
                        arms,
                        &arm_scopes,
                        result_ty.as_deref(),
                    );
                    match completed {
                        Ok(completed) if !contains_unresolved_type(&completed) => {
                            self.check_with_completed_type(
                                scrutinee,
                                &completed,
                                &findings,
                                locals,
                                allowed_effects,
                                ctx,
                                contract_mode,
                            );
                        }
                        Err((arm, name, ty)) if !self.has_open_call(scrutinee) => {
                            let open = OpenCall {
                                code: "E1204",
                                file: self.file.to_string(),
                                span: arms[arm].pattern.span,
                                message: format!(
                                    "cannot infer concrete type for '{name}' (inferred '{ty}')"
                                ),
                                help: "bind the matched value with a type annotation before the `match`"
                                    .to_string(),
                            };
                            self.open_calls.insert(expr.node, open);
                        }
                        _ => {}
                    }
                }

                self.report_missing_match_patterns(
                    expr.span,
                    scrutinee.span,
                    arms,
                    &match_ty,
                    &covered,
                );

                // Arms that diverge (`return`, `break`, `panic(...)`) do not
                // constrain the match type.
                let all_arms_diverge =
                    !arm_types.is_empty() && arm_types.iter().all(|ty| self.is_never_type(ty));
                arm_types.retain(|ty| !self.is_never_type(ty));
                if all_arms_diverge {
                    NEVER_TYPE.to_string()
                } else if arm_types.is_empty() {
                    "()".to_string()
                } else {
                    let first = arm_types[0].clone();
                    for ty in arm_types.iter().skip(1) {
                        if !self.types_compatible(&first, ty) && !self.types_compatible(ty, &first)
                        {
                            let missing_if_let_else = arms.get(1).is_some_and(|arm| {
                                desugared_arm_kind(&arm.pattern) == Some(DesugaredArm::IfLetElse)
                                    && arm.body.span.start == arm.body.span.end
                            });
                            let diagnostic = if missing_if_let_else {
                                Diagnostic::error(
                                    "E1220",
                                    format!(
                                        "`if let` without `else` has type '()', but its branch has type '{}'",
                                        first
                                    ),
                                    self.file,
                                    expr.span,
                                )
                                .with_help("add an `else` branch, or end the branch with `;` to discard its value")
                            } else {
                                Diagnostic::error(
                                    "E1221",
                                    format!(
                                        "match arms must return same type (found '{}' and '{}')",
                                        first, ty
                                    ),
                                    self.file,
                                    expr.span,
                                )
                            };
                            self.diagnostics.push(diagnostic);
                            return "<?>".to_string();
                        }
                    }
                    arm_types
                        .into_iter()
                        .reduce(|a, b| self.merge_compatible_types(&a, &b))
                        .unwrap_or_else(|| "()".to_string())
                }
            }
            ir::ExprKind::Binary { op, lhs, rhs } => {
                let expected_numeric = self
                    .integer_expected_type_hint(expected_ty)
                    .or_else(|| self.float_expected_type_hint(expected_ty));
                let mut left_ty = self.check_expr_with_expected(
                    lhs,
                    locals,
                    allowed_effects,
                    ctx,
                    contract_mode,
                    expected_numeric.as_deref(),
                );
                let mut rhs_expected = expected_numeric;
                if rhs_expected.is_none()
                    && matches!(
                        op,
                        BinOp::Add
                            | BinOp::Sub
                            | BinOp::Mul
                            | BinOp::Div
                            | BinOp::Mod
                            | BinOp::BitAnd
                            | BinOp::BitOr
                            | BinOp::BitXor
                            | BinOp::Shl
                            | BinOp::Shr
                            | BinOp::Ushr
                            | BinOp::Eq
                            | BinOp::Ne
                            | BinOp::Lt
                            | BinOp::Le
                            | BinOp::Gt
                            | BinOp::Ge
                    )
                {
                    let left_norm = self.normalize_type(&left_ty);
                    if parse_integer_kind(&left_norm).is_some() {
                        rhs_expected = Some(left_norm);
                    } else if let Some(kind) = parse_float_kind(&left_norm) {
                        rhs_expected = Some(float_kind_type_name(kind).to_string());
                    } else if op.is_comparison() && left_norm.contains('[') {
                        // `x == None` and `v == []`
                        rhs_expected = Some(left_norm);
                    }
                }
                let mut right_ty = self.check_expr_with_expected(
                    rhs,
                    locals,
                    allowed_effects,
                    ctx,
                    contract_mode,
                    rhs_expected.as_deref(),
                );
                if contains_unresolved_type(&left_ty) && !contains_unresolved_type(&right_ty) {
                    if let Some(refined) =
                        self.refine_variable_with_expected(lhs, &right_ty, locals)
                    {
                        left_ty = refined;
                    }
                }
                if contains_unresolved_type(&right_ty) && !contains_unresolved_type(&left_ty) {
                    if let Some(refined) = self.refine_variable_with_expected(rhs, &left_ty, locals)
                    {
                        right_ty = refined;
                    }
                }
                if op.is_comparison() {
                    self.record_operand_hints([(lhs, &left_ty), (rhs, &right_ty)]);
                }
                let ty = self.check_binary(*op, &left_ty, &right_ty, contract_mode, expr.span);
                self.check_constant_arithmetic_overflow(expr, *op, lhs, rhs, &ty);
                if !contract_mode {
                    self.check_total_arithmetic(expr, *op, lhs, rhs, &ty, locals);
                }
                ty
            }
            ir::ExprKind::Unary { op, expr: inner } => {
                if matches!(op, crate::ast::UnaryOp::Neg) {
                    if let ir::ExprKind::Int(value, ..) = inner.kind {
                        return self.check_negated_int_literal_expr(inner, value, expected_ty);
                    }
                }
                // `-0.5` takes the expected float type, as `0.5` does.
                let operand_expected = match op {
                    crate::ast::UnaryOp::Neg => self.float_expected_type_hint(expected_ty),
                    _ => None,
                };
                let ty = self.check_expr_with_expected(
                    inner,
                    locals,
                    allowed_effects,
                    ctx,
                    contract_mode,
                    operand_expected.as_deref(),
                );
                let ty_norm = self.normalize_type(&ty);
                if self.has_failed(&ty_norm) {
                    return match op {
                        crate::ast::UnaryOp::Not => "Bool".to_string(),
                        _ => ty_norm,
                    };
                }
                match op {
                    crate::ast::UnaryOp::Neg => {
                        if let Some(kind) = parse_float_kind(&ty_norm) {
                            return float_kind_type_name(kind).to_string();
                        }
                        if let Some(kind) = parse_integer_kind(&ty_norm) {
                            if matches!(
                                kind,
                                IntegerKind::USize | IntegerKind::Fixed { signed: false, .. }
                            ) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E1222",
                                        format!(
                                            "unary '-' cannot be applied to unsigned integer type '{}'",
                                            ty
                                        ),
                                        self.file,
                                        inner.span,
                                    )
                                    .with_help("use a signed integer type for negation"),
                                );
                            } else if !contract_mode {
                                self.check_total_negation(expr, inner, &ty_norm, locals);
                            }
                            return ty_norm;
                        }
                        self.diagnostics.push(Diagnostic::error(
                            "E1222",
                            "unary '-' expects signed integer or Float32/Float64",
                            self.file,
                            inner.span,
                        ));
                        "<?>".to_string()
                    }
                    crate::ast::UnaryOp::Not => {
                        if ty_norm != "Bool" {
                            self.diagnostics.push(Diagnostic::error(
                                "E1223",
                                "unary '!' expects Bool",
                                self.file,
                                inner.span,
                            ));
                        }
                        "Bool".to_string()
                    }
                    crate::ast::UnaryOp::BitNot => {
                        if parse_integer_kind(&ty_norm).is_none() {
                            self.diagnostics.push(Diagnostic::error(
                                "E1222",
                                "unary '~' expects integer operand",
                                self.file,
                                inner.span,
                            ));
                            return "<?>".to_string();
                        }
                        ty_norm
                    }
                }
            }
            ir::ExprKind::Borrow {
                mutable,
                expr: inner,
            } => {
                let ty = self.check_expr(inner, locals, allowed_effects, ctx, contract_mode);
                if *mutable {
                    format!("RefMut[{}]", ty)
                } else {
                    format!("Ref[{}]", ty)
                }
            }
            ir::ExprKind::Await { expr: inner } => {
                let ty = self.check_expr(inner, locals, allowed_effects, ctx, contract_mode);
                let ty_norm = self.normalize_type(&ty);
                if !self.current_function_is_async {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1256",
                            "await can only be used inside async functions",
                            self.file,
                            expr.span,
                        )
                        .with_help("mark the enclosing function as `async fn`"),
                    );
                }

                if let Some(bridged_ty) = await_bridge_submit_type(&ty_norm) {
                    return bridged_ty;
                }

                if base_type_name(&ty_norm) != "Async" {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1257",
                            format!("await expects Async[T], found '{}'", ty),
                            self.file,
                            inner.span,
                        )
                        .with_help(
                            "await values returned from async functions or std.net/std.tls async submit calls",
                        ),
                    );
                    return "<?>".to_string();
                }

                let args = extract_generic_args(&ty_norm).unwrap_or_default();
                if args.len() != 1 {
                    self.diagnostics.push(Diagnostic::error(
                        "E1257",
                        format!("await expects Async[T], found '{}'", ty),
                        self.file,
                        inner.span,
                    ));
                    return "<?>".to_string();
                }
                args[0].clone()
            }
            ir::ExprKind::Try { expr: inner } => {
                let start = self.findings_so_far();
                let ty = self.check_expr(inner, locals, allowed_effects, ctx, contract_mode);
                let ty = self.complete_value_type(
                    inner,
                    ty,
                    start,
                    locals,
                    allowed_effects,
                    ctx,
                    contract_mode,
                    |checker, ctx, open_ty| checker.complete_tried_type(open_ty, expected_ty, ctx),
                );
                let ty_norm = self.normalize_type(&ty);
                if base_type_name(&ty_norm) == "Option" {
                    return self.check_option_try(&ty, &ty_norm, inner, expr, ctx);
                }
                if self.has_failed(&ty_norm) {
                    return ty_norm;
                }
                if base_type_name(&ty_norm) != "Result" {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1260",
                            format!("`?` expects Result[T, E] or Option[T], found '{}'", ty),
                            self.file,
                            inner.span,
                        )
                        .with_help("use `?` only on Result- or Option-returning expressions"),
                    );
                    return "<?>".to_string();
                }

                let args = extract_generic_args(&ty_norm).unwrap_or_default();
                if args.len() != 2 {
                    self.diagnostics.push(Diagnostic::error(
                        "E1260",
                        format!("`?` expects Result[T, E], found '{}'", ty),
                        self.file,
                        inner.span,
                    ));
                    return "<?>".to_string();
                }

                // `?` returns from the innermost function or closure.
                let Some(function_ret) = ctx
                    .fn_ret
                    .clone()
                    .or_else(|| self.current_function_ret_type.clone())
                else {
                    self.diagnostics.push(Diagnostic::error(
                        "E1261",
                        "`?` cannot be used outside of a function body",
                        self.file,
                        expr.span,
                    ));
                    return "<?>".to_string();
                };

                let function_ret_norm = self.normalize_type(&function_ret);
                if base_type_name(&function_ret_norm) != "Result" {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1261",
                            format!(
                                "`?` requires enclosing function return type Result[_, E], found '{}'",
                                function_ret
                            ),
                            self.file,
                            expr.span,
                        )
                        .with_help("change the function return type to Result[T, E] or handle Err explicitly"),
                    );
                    return "<?>".to_string();
                }

                let fn_args = extract_generic_args(&function_ret_norm).unwrap_or_default();
                if fn_args.len() != 2 {
                    self.diagnostics.push(Diagnostic::error(
                        "E1261",
                        format!(
                            "`?` requires enclosing function return type Result[_, E], found '{}'",
                            function_ret
                        ),
                        self.file,
                        expr.span,
                    ));
                    return "<?>".to_string();
                }

                let expr_err = &args[1];
                let fn_err = &fn_args[1];
                if !self.try_error_types_match(fn_err, expr_err) {
                    let help = match (parse_integer_kind(fn_err), parse_integer_kind(expr_err)) {
                        (Some(fn_kind), Some(expr_kind)) => format!(
                            "`?` returns the error value unchanged and does not {} it; convert it first: `.map_err(|e: {expr_err}| -> {fn_err} {{ e as {fn_err} }})?`",
                            if integer_conversion_is_lossless(fn_kind, expr_kind) {
                                "widen"
                            } else {
                                "convert"
                            }
                        ),
                        _ => "align Result error types explicitly; implicit error conversions are not allowed (convert the error with `map_err` before `?`)".to_string(),
                    };
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1262",
                            format!(
                                "`?` error type mismatch: expression has '{}', function expects '{}'",
                                expr_err, fn_err
                            ),
                            self.file,
                            expr.span,
                        )
                        .with_help(help),
                    );
                }

                args[0].clone()
            }
            ir::ExprKind::UnsafeBlock { block } => {
                let previous_depth = self.unsafe_depth;
                self.unsafe_depth += 1;
                let ty = self.check_block(block, locals, "()", allowed_effects, ctx, contract_mode);
                self.unsafe_depth = previous_depth;
                ty
            }
            ir::ExprKind::Block { block } => self.check_block(
                block,
                locals,
                expected_ty.unwrap_or("()"),
                allowed_effects,
                ctx,
                contract_mode,
            ),
            ir::ExprKind::StructInit { name, fields } => {
                if name != TUPLE_INTERNAL_NAME && self.find_struct(name).is_none() {
                    if let Some((callee, payload_struct)) =
                        self.struct_variant_for(name, expected_ty)
                    {
                        // `Enum::Variant { fields }` is
                        // `Enum::Variant(Enum__Variant { fields })`.
                        let payload_node = self.synthetic_node();
                        let call = ir::Expr {
                            node: expr.node,
                            kind: ir::ExprKind::Call {
                                callee: Box::new(ir::Expr {
                                    node: expr.node,
                                    kind: ir::ExprKind::Var(callee.clone()),
                                    span: expr.span,
                                }),
                                args: vec![ir::Expr {
                                    node: payload_node,
                                    kind: ir::ExprKind::StructInit {
                                        name: payload_struct.clone(),
                                        fields: fields.clone(),
                                    },
                                    span: expr.span,
                                }],
                                arg_names: Vec::new(),
                                type_args: Vec::new(),
                                symbol: None,
                            },
                            span: expr.span,
                        };
                        self.variant_struct_inits.insert(
                            expr.node,
                            VariantStructInit {
                                callee,
                                payload_struct,
                                payload_node,
                            },
                        );
                        return self.check_expr_with_expected(
                            &call,
                            locals,
                            allowed_effects,
                            ctx,
                            contract_mode,
                            expected_ty,
                        );
                    }
                }
                if name == TUPLE_INTERNAL_NAME {
                    let expected_tuple_items = expected_ty.and_then(|expected| {
                        let normalized = self.normalize_type(expected);
                        if base_type_name(&normalized) == TUPLE_INTERNAL_NAME {
                            extract_generic_args(&normalized)
                        } else {
                            None
                        }
                    });
                    let mut indexed: BTreeMap<usize, (String, crate::span::Span)> = BTreeMap::new();
                    for (field_name, value, span) in fields {
                        let Ok(index) = field_name.parse::<usize>() else {
                            self.diagnostics.push(Diagnostic::error(
                                "E1225",
                                format!(
                                    "tuple field '{}' is not a valid numeric index",
                                    field_name
                                ),
                                self.file,
                                *span,
                            ));
                            continue;
                        };
                        if indexed.contains_key(&index) {
                            self.diagnostics.push(Diagnostic::error(
                                "E1254",
                                format!("duplicate tuple element index '{}'", field_name),
                                self.file,
                                *span,
                            ));
                            continue;
                        }
                        let expected_item = expected_tuple_items
                            .as_ref()
                            .and_then(|items| items.get(index))
                            .map(String::as_str);
                        let value_ty = self.check_expr_with_expected(
                            value,
                            locals,
                            allowed_effects,
                            ctx,
                            contract_mode,
                            expected_item,
                        );
                        let value_ty = expected_item
                            .filter(|expected| self.becomes_trait_object(expected, &value_ty))
                            .map_or(value_ty.clone(), str::to_string);
                        indexed.insert(index, (value_ty, *span));
                    }

                    if indexed.is_empty() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1227",
                                "tuple literal must include at least one element",
                                self.file,
                                expr.span,
                            )
                            .with_help("write tuple literals as `(a, b, ...)`"),
                        );
                        return "Tuple[<?>]".to_string();
                    }

                    let max_index = indexed.keys().copied().max().unwrap_or(0);
                    let mut item_types = Vec::new();
                    for index in 0..=max_index {
                        if let Some((ty, _)) = indexed.remove(&index) {
                            item_types.push(ty);
                        } else {
                            self.diagnostics.push(Diagnostic::error(
                                "E1227",
                                format!("tuple literal is missing element index '{}'", index),
                                self.file,
                                expr.span,
                            ));
                            item_types.push("<?>".to_string());
                        }
                    }
                    return format!("{TUPLE_INTERNAL_NAME}[{}]", item_types.join(", "));
                }

                let Some(info) = self.visible_struct_info(name).cloned() else {
                    if name.contains('.') && !name.contains("::") {
                        let diagnostic = self.unknown_in_module("E1224", name, expr.span);
                        self.diagnostics.push(diagnostic);
                    } else if !self.report_crate_hidden_type(name, expr.span) {
                        self.diagnostics.push(Diagnostic::error(
                            "E1224",
                            format!("unknown struct '{}'", name),
                            self.file,
                            expr.span,
                        ));
                    }
                    return "<?>".to_string();
                };

                if !self.field_is_accessible_from_current(&info.module, info.visibility) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E2102",
                            format!(
                                "type '{}.{}' is private and not accessible from this module",
                                info.module, name
                            ),
                            self.file,
                            expr.span,
                        )
                        .with_help(format!(
                            "mark '{}.{}' as `pub struct` or construct it within module '{}'.",
                            info.module, name, info.module
                        )),
                    );
                    return "<?>".to_string();
                }

                let generic_set = info.generics.iter().cloned().collect::<BTreeSet<_>>();
                let mut generic_bindings = if let Some(expected) = expected_ty {
                    let expected_norm = self.normalize_type(expected);
                    if base_type_name(&expected_norm) == name {
                        bindings_from_applied_type(&expected_norm, &info.generics)
                            .unwrap_or_default()
                    } else {
                        BTreeMap::new()
                    }
                } else {
                    BTreeMap::new()
                };
                let mut seen_fields = BTreeSet::new();

                for (field_name, value, span) in fields {
                    if !seen_fields.insert(field_name.clone()) {
                        self.diagnostics.push(Diagnostic::error(
                            "E1254",
                            format!(
                                "duplicate field '{}.{}' in struct literal",
                                self.user_struct_name(name),
                                field_name
                            ),
                            self.file,
                            *span,
                        ));
                        continue;
                    }

                    let Some(expected) = info.fields.get(field_name) else {
                        self.diagnostics.push(Diagnostic::error(
                            "E1225",
                            format!(
                                "struct member '{}.{}' does not exist",
                                self.user_struct_name(name),
                                field_name
                            ),
                            self.file,
                            *span,
                        ));
                        continue;
                    };
                    if let Some(field_visibility) = info.field_visibility.get(field_name).copied() {
                        if !self.field_is_accessible_from_current(&info.module, field_visibility) {
                            let diagnostic = self.inaccessible_field_diagnostic(
                                &info.module,
                                name,
                                field_name,
                                field_visibility,
                                *span,
                            );
                            self.diagnostics.push(diagnostic);
                            continue;
                        }
                    }
                    let expected_ty = self
                        .types
                        .get(expected)
                        .cloned()
                        .unwrap_or_else(|| "<?>".to_string());
                    let contextual_expected_ty = self.normalize_type(&substitute_type_vars(
                        &expected_ty,
                        &generic_bindings,
                        &generic_set,
                    ));
                    let found_ty = self.check_expr_with_expected(
                        value,
                        locals,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        Some(&contextual_expected_ty),
                    );
                    if contains_unresolved_type(&expected_ty) {
                        self.observe_struct_field_hole(name, field_name, &found_ty);
                    }
                    let expected_norm = self.normalize_type(&expected_ty);
                    let found_norm = self.normalize_type(&found_ty);
                    if !generic_set.is_empty() {
                        self.record_part_type(value, &found_norm, &contextual_expected_ty);
                    }

                    let inferred = infer_generic_bindings(
                        &expected_norm,
                        &found_norm,
                        &generic_set,
                        &mut generic_bindings,
                    );
                    if !inferred {
                        self.push_type_mismatch(
                            &expected_norm,
                            &found_norm,
                            Diagnostic::error(
                                "E1226",
                                format!(
                                    "field '{}.{}' expects '{}', found '{}'",
                                    name, field_name, expected_ty, found_ty
                                ),
                                self.file,
                                value.span,
                            ),
                        );
                        continue;
                    }
                    let expected_inst =
                        substitute_type_vars(&expected_ty, &generic_bindings, &generic_set);

                    if !self.types_compatible(&expected_inst, &found_ty) {
                        self.push_type_mismatch(
                            &expected_inst,
                            &found_ty,
                            Diagnostic::error(
                                "E1226",
                                format!(
                                    "field '{}.{}' expects '{}', found '{}'",
                                    name, field_name, expected_inst, found_ty
                                ),
                                self.file,
                                value.span,
                            ),
                        );
                    }
                }

                for field in info.fields.keys() {
                    if !fields.iter().any(|(name, _, _)| name == field)
                        && !info.default_fields.contains(field)
                    {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1227",
                                format!(
                                    "missing field '{}.{}' in struct literal",
                                    self.user_struct_name(name),
                                    field
                                ),
                                self.file,
                                expr.span,
                            )
                            .with_help("provide values for all struct fields"),
                        );
                    }
                }

                if info.generics.is_empty() {
                    return name.clone();
                }

                let applied = info
                    .generics
                    .iter()
                    .map(|g| {
                        generic_bindings
                            .get(g)
                            .cloned()
                            .unwrap_or_else(|| "<?>".to_string())
                    })
                    .collect::<Vec<_>>();
                if applied.iter().all(|ty| !contains_unresolved_type(ty)) {
                    self.record_instantiation(
                        ir::GenericInstantiationKind::Struct,
                        name,
                        Some(info.symbol),
                        &applied,
                        expr.span,
                    );
                }
                let inferred_args =
                    self.args_not_fixed_by_expected(name, &info.generics, &applied, expected_ty);
                self.check_type_argument_bounds(name, &inferred_args, expr.span);
                format!("{}[{}]", name, applied.join(", "))
            }
            ir::ExprKind::FieldAccess { base, field } => {
                if let ir::ExprKind::Var(alias) = &base.kind {
                    if !locals.contains_key(alias) && !self.const_types.contains_key(alias) {
                        let modules = self.ambiguous_alias_modules(alias);
                        if !modules.is_empty() {
                            let diagnostic = self.ambiguous_module_alias_diagnostic(
                                alias, &modules, None, base.span,
                            );
                            self.diagnostics.push(diagnostic);
                            return "<?>".to_string();
                        }
                    }
                }
                if field == DEREF_FIELD {
                    let base_ty =
                        self.check_expr(base, locals, allowed_effects, ctx, contract_mode);
                    if let Some(target) = self.check_dereference(expr, base, &base_ty) {
                        return target;
                    }
                    return self.field_projection_type(&base_ty, field, expr.span);
                }
                let base_ty =
                    self.check_through_reference(base, locals, allowed_effects, ctx, contract_mode);
                self.field_projection_type(&base_ty, field, expr.span)
            }
        }
    }

    /// Type of the place `target.path`. Reports E1297 for an invalid
    /// projection and E1298 for a write through a `Ref`, and returns `None`
    /// after reporting. `value` is the node of the assigned value.
    fn place_type(
        &mut self,
        target: &str,
        root_ty: &str,
        path: &[ir::PlaceProjection],
        value: ir::NodeId,
        scope: &BTreeMap<String, String>,
    ) -> Option<String> {
        let mut current = root_ty.to_string();
        let mut rendered = target.to_string();
        for projection in path {
            let normalized = self.normalize_type(&current);
            let mut normalized = normalized;
            if let Some(value_ty) = self.reference_target(&normalized) {
                if base_type_name(&normalized) == "Ref" {
                    self.refuse_write_through(&rendered, &current, projection_span(projection));
                    return None;
                }
                self.reference_assignments.insert(value);
                normalized = self.normalize_type(&value_ty);
                current = value_ty;
                if matches!(projection, ir::PlaceProjection::Field { name, .. } if name == DEREF_FIELD)
                {
                    rendered = format!("*{rendered}");
                    continue;
                }
            }
            if self.has_failed(&normalized) {
                return None;
            }
            match projection {
                ir::PlaceProjection::Field { name, span } => {
                    if name != DEREF_FIELD
                        && base_type_name(&normalized) != TUPLE_INTERNAL_NAME
                        && self.find_struct(&current).is_none()
                    {
                        self.diagnostics.push(Diagnostic::error(
                            "E1297",
                            format!(
                                "cannot assign to field '{}' of '{}': type '{}' has no fields",
                                name, rendered, current
                            ),
                            self.file,
                            *span,
                        ));
                        return None;
                    }
                    let field_ty = self.field_projection_type(&current, name, *span);
                    if field_ty == "<?>" {
                        return None;
                    }
                    self.record_struct_write(&normalized);
                    let deref = rendered.starts_with('*');
                    rendered = crate::ast::render_field_access(&rendered, deref, name);
                    current = field_ty;
                }
                ir::PlaceProjection::Index { binding, span } => {
                    if base_type_name(&normalized) != "Vec" {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1297",
                                format!(
                                    "cannot assign to an element of '{}': type '{}' is not a Vec",
                                    rendered, current
                                ),
                                self.file,
                                *span,
                            )
                            .with_help(
                                "only `Vec` elements can be assigned with `place[index] = value`",
                            ),
                        );
                        return None;
                    }
                    let index_ty = scope
                        .get(binding)
                        .cloned()
                        .unwrap_or_else(|| "<?>".to_string());
                    if !contains_unresolved_type(&index_ty)
                        && self.normalize_type(&index_ty) != "Int"
                    {
                        self.diagnostics.push(Diagnostic::error(
                            "E1297",
                            format!("Vec index must be 'Int', found '{}'", index_ty),
                            self.file,
                            *span,
                        ));
                        return None;
                    }
                    let element = extract_generic_args(&normalized)
                        .and_then(|args| args.into_iter().next())?;
                    rendered = format!("{rendered}[index]");
                    current = element;
                }
            }
        }
        Some(current)
    }

    /// Type of `base.field` for a struct field or a tuple element (`.0`).
    /// Reports a diagnostic and returns `<?>` when the projection is invalid.
    fn field_projection_type(
        &mut self,
        base_ty: &str,
        field: &str,
        span: crate::span::Span,
    ) -> String {
        let base_ty_norm = self.normalize_type(base_ty);
        if field == DEREF_FIELD {
            if let Some(contents) = self.box_contents(&base_ty_norm) {
                return contents;
            }
            if !contains_unresolved_type(&base_ty_norm) || self.error_count() == 0 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1338",
                        format!("`*` reads the value in a `Box` or behind a reference, found '{base_ty}'"),
                        self.file,
                        span,
                    )
                    .with_help("remove the `*`: every other value is used directly"),
                );
            }
            return "<?>".to_string();
        }
        if base_type_name(&base_ty_norm) == TUPLE_INTERNAL_NAME {
            let Ok(index) = field.parse::<usize>() else {
                self.diagnostics.push(Diagnostic::error(
                    "E1228",
                    format!(
                        "tuple field access requires numeric index like `.0`, found '.{}'",
                        field
                    ),
                    self.file,
                    span,
                ));
                return "<?>".to_string();
            };
            let elements = extract_generic_args(&base_ty_norm).unwrap_or_default();
            if let Some(ty) = elements.get(index) {
                return ty.clone();
            }
            self.diagnostics.push(Diagnostic::error(
                "E1228",
                format!(
                    "tuple index .{} is out of range for type '{}' with {} elements",
                    index,
                    base_ty,
                    elements.len()
                ),
                self.file,
                span,
            ));
            return "<?>".to_string();
        }
        if let Some(info) = self.find_struct(base_ty) {
            let struct_name = base_type_name(&base_ty_norm).to_string();
            if let Some(field_ty_id) = info.fields.get(field) {
                if let Some(field_visibility) = info.field_visibility.get(field).copied() {
                    if !self.field_is_accessible_from_current(&info.module, field_visibility) {
                        let diagnostic = self.inaccessible_field_diagnostic(
                            &info.module,
                            &struct_name,
                            field,
                            field_visibility,
                            span,
                        );
                        self.diagnostics.push(diagnostic);
                        return "<?>".to_string();
                    }
                }
                let mut field_ty = self
                    .types
                    .get(field_ty_id)
                    .cloned()
                    .unwrap_or_else(|| "<?>".to_string());
                if contains_unresolved_type(&field_ty) {
                    if let Some(inferred) = self
                        .struct_field_inferred
                        .get(&(struct_name.clone(), field.to_string()))
                    {
                        field_ty = merge_types(&field_ty, inferred);
                    }
                }
                if info.generics.is_empty() {
                    return field_ty;
                }

                if let Some(bindings) = bindings_from_applied_type(&base_ty_norm, &info.generics) {
                    let generic_set = info.generics.iter().cloned().collect::<BTreeSet<_>>();
                    return substitute_type_vars(&field_ty, &bindings, &generic_set);
                }

                self.diagnostics.push(
                    Diagnostic::error(
                        "E1250",
                        format!(
                            "generic arity mismatch for struct type '{}': expected {} arguments",
                            base_type_name(base_ty),
                            info.generics.len()
                        ),
                        self.file,
                        span,
                    )
                    .with_help("provide the correct number of generic arguments"),
                );
                return "<?>".to_string();
            }
            let mut diag = Diagnostic::error(
                "E1228",
                format!(
                    "struct '{}' has no field '{}'",
                    self.user_struct_name(base_ty),
                    field
                ),
                self.file,
                span,
            );
            if self.box_contents(base_ty).is_some() {
                diag = diag.with_help(format!(
                    "a `Box` has no fields; `*` reads the value in it: `(*value).{field}`"
                ));
                self.diagnostics.push(diag);
                return "<?>".to_string();
            }
            if let Some(suggested) =
                crate::suggest::closest_name(field, info.fields.keys().map(String::as_str))
            {
                let range = self.identifier_range_in(span, field, true);
                diag = Self::with_did_you_mean(diag, field, &suggested, range);
            }
            self.diagnostics.push(diag);
            return "<?>".to_string();
        }
        // The base's own error was already reported.
        if base_ty == "<?>" && self.error_count() > 0 {
            return "<?>".to_string();
        }
        self.diagnostics.push(Diagnostic::error(
            "E1229",
            format!("field access requires struct type, found '{}'", base_ty),
            self.file,
            span,
        ));
        "<?>".to_string()
    }

    fn check_fn_value_call(
        &mut self,
        callee_ty: &str,
        rendered_callee: &str,
        args: &[ir::Expr],
        arg_names: &[Option<String>],
        span: crate::span::Span,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> String {
        let callee_ty_norm = self.normalize_type(callee_ty);
        let Some((param_tys, ret_ty)) = parse_fn_type(&callee_ty_norm) else {
            self.diagnostics.push(Diagnostic::error(
                "E1209",
                "callee must be a function value of type Fn(...) -> ...",
                self.file,
                span,
            ));
            return "<?>".to_string();
        };

        if Self::has_named_call_args(arg_names) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1213",
                    format!(
                        "named arguments are not supported for callable {} because parameter names are unavailable",
                        rendered_callee
                    ),
                    self.file,
                    span,
                )
                .with_help("call function values with positional arguments"),
            );
        }

        if args.len() != param_tys.len() {
            self.diagnostics.push(Diagnostic::error(
                "E1213",
                format!(
                    "callable '{}' expects {} args, got {}",
                    rendered_callee,
                    param_tys.len(),
                    args.len()
                ),
                self.file,
                span,
            ));
        }

        for (idx, arg) in args.iter().enumerate() {
            let expected = param_tys.get(idx).map(String::as_str);
            let found = self.check_expr_with_expected(
                arg,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                expected,
            );
            let Some(expected) = param_tys.get(idx) else {
                continue;
            };
            if !self.argument_type_compatible(expected, &found, arg) {
                self.push_type_mismatch(
                    expected,
                    &found,
                    Diagnostic::error(
                        "E1214",
                        format!(
                            "argument {} to '{}' expected '{}', found '{}'",
                            idx + 1,
                            rendered_callee,
                            expected,
                            found
                        ),
                        self.file,
                        arg.span,
                    ),
                );
            }
        }

        ret_ty
    }

    /// The module a call qualifier names: the import whose last segment is
    /// a one-segment qualifier (`util` for `import a.util;`), else the
    /// module whose full path is the qualifier (`a.util`, or `util` for
    /// `import util;`). A last segment that several imports share names
    /// none of them; only the full paths resolve, and
    /// `ambiguous_alias_modules` lists the candidates.
    fn resolve_qualifier_module(&self, qualifier: &[String]) -> Option<String> {
        if qualifier.is_empty() {
            return None;
        }

        if let [alias] = qualifier {
            if !self.alias_is_ambiguous(alias) {
                if let Some(module) = self
                    .module_aliases_for_current_module()
                    .and_then(|aliases| aliases.get(alias))
                    .or_else(|| self.resolution.import_aliases.get(alias))
                {
                    return Some(module.clone());
                }
            }
        }

        let full = qualifier.join(".");
        if self.module_is_imported_in_current_scope(&full) {
            return Some(full);
        }

        None
    }

    /// Whether two or more imports of the current module end in `alias`.
    fn alias_is_ambiguous(&self, alias: &str) -> bool {
        self.ambiguous_aliases_for_current_module()
            .map(|set| set.contains(alias))
            .unwrap_or_else(|| self.resolution.ambiguous_import_aliases.contains(alias))
    }

    /// The imports of the current module whose last segment is `alias`, in
    /// sorted order, when two or more share it; empty otherwise.
    fn ambiguous_alias_modules(&self, alias: &str) -> Vec<String> {
        if !self.alias_is_ambiguous(alias) {
            return Vec::new();
        }
        self.imports_for_current_module()
            .iter()
            .filter(|import| import.rsplit('.').next() == Some(alias))
            .cloned()
            .collect()
    }

    /// E2104 for a short module alias (`util`) that several imports of the
    /// current module end in (`a.util`, `b.util`). `member` is the function
    /// called through the alias. When exactly one of the modules declares
    /// it, the help names that module's full path and a fix writes it in.
    fn ambiguous_module_alias_diagnostic(
        &self,
        alias: &str,
        modules: &[String],
        member: Option<&str>,
        span: crate::span::Span,
    ) -> Diagnostic {
        let quoted = modules
            .iter()
            .map(|module| format!("'{module}'"))
            .collect::<Vec<_>>();
        let listed = match quoted.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {}", rest.join(", "), last),
            _ => quoted.join(""),
        };
        let quantifier = if modules.len() == 2 { "both" } else { "all" };
        let diag = Diagnostic::error(
            "E2104",
            format!(
                "ambiguous module alias '{alias}': imports {listed} {quantifier} end in '{alias}'"
            ),
            self.file,
            span,
        );
        let module_paths = modules
            .iter()
            .map(|module| format!("`{module}`"))
            .collect::<Vec<_>>()
            .join(" or ");
        let Some(member) = member else {
            return diag.with_help(format!(
                "write the full module path instead of '{alias}' ({module_paths})"
            ));
        };
        let declaring = modules
            .iter()
            .filter(|module| {
                self.resolution
                    .module_functions
                    .get(*module)
                    .is_some_and(|names| names.contains(member))
            })
            .collect::<Vec<_>>();
        match declaring.as_slice() {
            [] => diag.with_help(format!(
                "write the full module path instead of '{alias}' ({module_paths}); \
                 none of them declares '{member}'"
            )),
            [module] => {
                let diag = diag.with_help(format!(
                    "only '{module}' declares '{member}'; write `{module}.{member}(...)`"
                ));
                match self.identifier_range_in(span, alias, false) {
                    Some((start, end)) => diag.with_fix(SuggestedFix {
                        message: format!("replace '{alias}' with '{module}'"),
                        replacement: Some((*module).clone()),
                        start: Some(start),
                        end: Some(end),
                    }),
                    None => diag,
                }
            }
            _ => {
                let paths = declaring
                    .iter()
                    .map(|module| format!("`{module}.{member}(...)`"))
                    .collect::<Vec<_>>()
                    .join(" or ");
                diag.with_help(format!(
                    "write the full module path instead of '{alias}': {paths}"
                ))
            }
        }
    }

    fn is_module_qualified_callee(
        &self,
        callee: &ir::Expr,
        locals: &BTreeMap<String, String>,
    ) -> bool {
        let Some(path) = self.extract_callee_path(callee) else {
            return false;
        };
        if path.len() < 2 {
            return false;
        }
        let qualifier = &path[..path.len() - 1];
        if qualifier.len() == 1 && locals.contains_key(&qualifier[0]) {
            return false;
        }
        // A shared alias is still a module qualifier, so that the call
        // reports E2104 rather than a method call on an unknown local.
        self.resolve_qualifier_module(qualifier).is_some()
            || matches!(qualifier, [alias] if self.alias_is_ambiguous(alias))
    }

    #[allow(clippy::too_many_arguments)]
    fn check_method_call(
        &mut self,
        base: &ir::Expr,
        field: &str,
        args: &[ir::Expr],
        arg_names: &[Option<String>],
        call_expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        let base_ty =
            self.check_through_reference(base, locals, allowed_effects, ctx, contract_mode);
        let receiver_ty = self.normalize_type(&base_ty);

        if let Some(dyn_trait) = parse_dyn_trait_name(&receiver_ty) {
            return self.check_dyn_trait_method_call(
                &dyn_trait,
                field,
                args,
                arg_names,
                call_expr,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                expected_ty,
            );
        }
        let assoc_name = format!("{}::{}", base_type_name(&receiver_ty), field);

        if Self::has_named_call_args(arg_names) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1213",
                    format!(
                        "named arguments are not currently supported for method call {}.{}",
                        base_type_name(&receiver_ty),
                        field
                    ),
                    self.file,
                    call_expr.span,
                )
                .with_help("use positional arguments for method calls"),
            );
        }

        let (in_loop, has_type_args) = match &call_expr.kind {
            ir::ExprKind::Call {
                callee, type_args, ..
            } => (
                matches!(&callee.kind, ir::ExprKind::Var(name) if is_loop_helper(name)),
                !type_args.is_empty(),
            ),
            _ => (false, false),
        };
        let mut last_choice = self.choose_method(&assoc_name, Some(&receiver_ty), in_loop);
        // Only a method of an `impl` takes type arguments.
        let goes_first = |choice: &trait_methods::MethodChoice| !choice.is_last || has_type_args;
        if let Some(choice) = last_choice.take_if(|choice| goes_first(choice)) {
            return self.check_impl_method_call(
                choice,
                assoc_name,
                base,
                field,
                args,
                call_expr,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                expected_ty,
            );
        }

        if has_type_args {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1312",
                    format!(
                        "explicit type arguments are not supported on '{}.{}'",
                        base_type_name(&receiver_ty),
                        field
                    ),
                    self.file,
                    call_expr.span,
                )
                .with_help(
                    "type arguments apply to functions, inherent methods and enum variant constructors",
                ),
            );
        }
        let mut bounds = self.find_trait_bound_methods(&receiver_ty, field);
        if bounds.len() > 1 {
            let traits: Vec<_> = bounds.into_iter().map(|bound| bound.trait_name).collect();
            self.report_ambiguous_bounds(&receiver_ty, field, &traits, call_expr.span);
            return "<?>".to_string();
        }
        if let Some(TraitBoundMethod {
            trait_name,
            method: method_sig,
            bindings: mut type_bindings,
            trait_generics,
        }) = bounds.pop()
        {
            if is_drop_of_trait(&trait_name, field) {
                for arg in args {
                    self.check_expr(arg, locals, allowed_effects, ctx, contract_mode);
                }
                self.refuse_direct_drop(&receiver_ty, true, call_expr.span);
                return "<?>".to_string();
            }
            if self.core_trait_of(&trait_name).is_none() {
                // The type of an instance decides which `impl` runs.
                self.call_symbols.insert(call_expr.node, method_sig.symbol);
            }
            if method_sig.mutable_receiver {
                self.mutable_receiver_calls.insert(
                    call_expr.node,
                    MutableReceiverCall {
                        method: field.to_string(),
                        method_syntax: true,
                    },
                );
            }
            type_bindings
                .entry("Self".to_string())
                .or_insert_with(|| receiver_ty.clone());
            // The trait's own type parameters and `Self` are replaced too, so
            // `self: T` of `trait Show[T]` reads as the bounded parameter
            // whatever the function calls it (`fn s[X: Show](y: X)`).
            let mut generic_params = method_sig.generics.iter().cloned().collect::<BTreeSet<_>>();
            generic_params.extend(trait_generics);
            generic_params.insert("Self".to_string());
            let params = method_sig
                .param_types
                .iter()
                .map(|ty| {
                    let raw = self
                        .types
                        .get(ty)
                        .cloned()
                        .unwrap_or_else(|| "<?>".to_string());
                    substitute_type_vars(&raw, &type_bindings, &generic_params)
                })
                .collect::<Vec<_>>();

            let rendered = format!("{trait_name}::{}", field);
            self.record_indirect_use(rendered.clone(), IndirectUseKind::TraitMethod);
            if params.is_empty() {
                self.diagnostics.push(Diagnostic::error(
                    "E1213",
                    format!(
                        "method '{}' has invalid trait signature: receiver parameter missing",
                        rendered
                    ),
                    self.file,
                    call_expr.span,
                ));
                return "<?>".to_string();
            }
            if args.len() + 1 != params.len() {
                self.diagnostics.push(Diagnostic::error(
                    "E1213",
                    format!(
                        "method '{}' expects {} args, got {}",
                        rendered,
                        params.len() - 1,
                        args.len()
                    ),
                    self.file,
                    call_expr.span,
                ));
            }

            if !self.types_compatible(&params[0], &receiver_ty) {
                self.diagnostics.push(Diagnostic::error(
                    "E1214",
                    format!(
                        "receiver for '{}' expected '{}', found '{}'",
                        rendered, params[0], receiver_ty
                    ),
                    self.file,
                    base.span,
                ));
            }

            for (idx, arg) in args.iter().enumerate() {
                let expected = params.get(idx + 1).map(String::as_str);
                let found = self.check_expr_with_expected(
                    arg,
                    locals,
                    allowed_effects,
                    ctx,
                    contract_mode,
                    expected,
                );
                if let Some(expected) = expected {
                    if !self.argument_type_compatible(expected, &found, arg) {
                        self.push_type_mismatch(
                            expected,
                            &found,
                            Diagnostic::error(
                                "E1214",
                                format!(
                                    "argument {} to '{}' expected '{}', found '{}'",
                                    idx + 1,
                                    rendered,
                                    expected,
                                    found
                                ),
                                self.file,
                                arg.span,
                            ),
                        );
                    }
                }
            }

            if !method_sig.effects.is_empty() {
                if contract_mode {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E2002",
                            "contracts must be pure; effectful call found",
                            self.file,
                            call_expr.span,
                        )
                        .with_help(
                            "remove IO/time/rand/net/fs calls from requires/ensures/invariant",
                        ),
                    );
                }
                for effect in &method_sig.effects {
                    ctx.effects_used.insert(effect.clone());
                }
                if !method_sig.effects.is_subset(allowed_effects) {
                    let missing = method_sig
                        .effects
                        .difference(allowed_effects)
                        .cloned()
                        .collect::<Vec<_>>();
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E2001",
                            format!(
                                "calling '{}' requires undeclared effects: {}",
                                rendered,
                                missing.join(", ")
                            ),
                            self.file,
                            call_expr.span,
                        )
                        .with_help(format!(
                            "add `effects {{ {} }}` on the enclosing function",
                            missing.join(", ")
                        )),
                    );
                }
            }

            let hidden = crate::type_params::hidden_in_trait_method(
                self.program,
                &trait_name,
                field,
                &method_sig.generics,
                &self.types,
            );
            if !hidden.is_empty() {
                let hidden = hidden.join(", ");
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1212",
                        format!("cannot infer generic parameters for '{rendered}': {hidden}"),
                        self.file,
                        call_expr.span,
                    )
                    .with_help(format!(
                        "a call through a trait bound has no type arguments; name '{hidden}' in the type of a parameter or of the result"
                    )),
                );
            }

            if method_sig.is_unsafe && !(self.current_function_is_unsafe || self.unsafe_depth > 0) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E2122",
                        format!(
                            "call to unsafe method '{}' requires an explicit unsafe boundary",
                            rendered
                        ),
                        self.file,
                        call_expr.span,
                    )
                    .with_help("wrap this call in `unsafe { ... }` or use an `unsafe fn` wrapper"),
                );
            }

            let ret_raw = self
                .types
                .get(&method_sig.ret_type)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            let mut ret = substitute_type_vars(&ret_raw, &type_bindings, &generic_params);
            if method_sig.is_async {
                ret = format!("Async[{ret}]");
            }
            if let Some(core) = self.core_trait_of(&trait_name) {
                if self
                    .use_core_trait(core, &receiver_ty, contract_mode, call_expr.span)
                    .is_none()
                {
                    self.accept_total_call(call_expr.node);
                }
                self.rewrite_core_call(core, base, args, call_expr);
            }
            return ret;
        }

        if let Some(ty) = self.check_core_method_call(
            base,
            field,
            args,
            &receiver_ty,
            call_expr,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
        ) {
            return ty;
        }
        if let Some(ty) =
            self.check_numeric_conversion_method(base, field, args, &receiver_ty, call_expr)
        {
            self.accept_total_call(call_expr.node);
            return ty;
        }
        if let Some(ty) = self.check_integer_arithmetic_method(
            base,
            field,
            args,
            &receiver_ty,
            call_expr,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
        ) {
            self.accept_total_call(call_expr.node);
            return ty;
        }
        if let Some(ty) = self.check_std_method_call(
            base,
            field,
            args,
            &receiver_ty,
            call_expr,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
            expected_ty,
        ) {
            return ty;
        }
        if let Some(ty) = self.check_field_closure_call(
            base,
            field,
            args,
            &receiver_ty,
            call_expr,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
        ) {
            return ty;
        }
        if let Some(choice) = last_choice {
            return self.check_impl_method_call(
                choice,
                assoc_name,
                base,
                field,
                args,
                call_expr,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                expected_ty,
            );
        }
        self.report_unknown_method(base, field, args, &receiver_ty, call_expr);
        "<?>".to_string()
    }

    /// `s.f(x)` or `(s.f)(x)` where the struct has no method `f` but a
    /// field `f` holding a function: the field value is called. Recorded
    /// as a call of `{ s.f }` so code generation calls the value.
    #[allow(clippy::too_many_arguments)]
    fn check_field_closure_call(
        &mut self,
        base: &ir::Expr,
        field: &str,
        args: &[ir::Expr],
        receiver_ty: &str,
        call_expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> Option<String> {
        let info = self.find_struct(receiver_ty)?.clone();
        let raw_field_ty = self.types.get(info.fields.get(field)?)?.clone();
        let bindings = bindings_from_applied_type(receiver_ty, &info.generics).unwrap_or_default();
        let generic_set = info.generics.iter().cloned().collect::<BTreeSet<_>>();
        let field_ty = self.normalize_type(&substitute_type_vars(
            &raw_field_ty,
            &bindings,
            &generic_set,
        ));
        parse_fn_type(&field_ty)?;
        let span = call_expr.span;
        let access = self.synthetic_expr(
            ir::ExprKind::FieldAccess {
                base: Box::new(base.clone()),
                field: field.to_string(),
            },
            span,
        );
        let block_node = self.synthetic_node();
        let callee = self.synthetic_expr(
            ir::ExprKind::Block {
                block: ir::Block {
                    node: block_node,
                    stmts: Vec::new(),
                    tail: Some(Box::new(access)),
                    span,
                },
            },
            span,
        );
        let rewritten = ir::Expr {
            node: call_expr.node,
            kind: ir::ExprKind::Call {
                callee: Box::new(callee),
                args: args.to_vec(),
                arg_names: Vec::new(),
                type_args: Vec::new(),
                symbol: None,
            },
            span,
        };
        let ty = self.check_fn_value_call(
            &field_ty,
            field,
            args,
            &[],
            span,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
        );
        self.expr_rewrites.insert(call_expr.node, rewritten);
        Some(ty)
    }

    fn lookup_trait_info(&self, trait_name: &str) -> Option<(String, TraitInfo)> {
        if let Some(info) = self.resolution.traits.get(trait_name) {
            return Some((trait_name.to_string(), info.clone()));
        }
        let short = Self::unqualified_name(trait_name);
        if let Some(info) = self.resolution.traits.get(short) {
            return Some((short.to_string(), info.clone()));
        }
        if short != trait_name {
            let matches = self
                .resolution
                .traits
                .iter()
                .filter(|(name, _)| Self::unqualified_name(name) == short)
                .collect::<Vec<_>>();
            if matches.len() == 1 {
                let (name, info) = matches[0];
                return Some((name.clone(), info.clone()));
            }
        }
        None
    }

    fn validate_dyn_trait_object_safety(
        &mut self,
        trait_name: &str,
        span: crate::span::Span,
    ) -> bool {
        if self.report_crate_hidden_trait(trait_name, span) {
            return false;
        }
        let Some((resolved_trait_name, trait_info)) = self.lookup_trait_info(trait_name) else {
            let diag = Diagnostic::error(
                "E1228",
                format!("unknown trait '{}' in dyn type", trait_name),
                self.file,
                span,
            );
            let unqualified = Self::unqualified_name(trait_name);
            let diag = match crate::suggest::closest_name(
                unqualified,
                self.resolution
                    .traits
                    .keys()
                    .map(|name| Self::unqualified_name(name)),
            ) {
                Some(suggested) => {
                    let range = self.identifier_range_in(span, unqualified, true);
                    Self::with_did_you_mean(diag, unqualified, &suggested, range)
                }
                None => diag.with_help("declare the trait or import the correct module"),
            };
            self.diagnostics.push(diag);
            return false;
        };

        let mut ok = true;
        if !trait_info.generics.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1370",
                    format!(
                        "trait '{}' is not object-safe for dyn usage: trait generics are not supported",
                        resolved_trait_name
                    ),
                    self.file,
                    span,
                )
                .with_help("use a non-generic trait for dyn dispatch"),
            );
            ok = false;
        }

        for (method_name, method_sig) in &trait_info.methods {
            if !method_sig.generics.is_empty() {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1370",
                        format!(
                            "trait '{}.{}' is not object-safe: generic methods are not supported for dyn dispatch",
                            resolved_trait_name, method_name
                        ),
                        self.file,
                        span,
                    )
                    .with_help("remove method generics for dyn-compatible trait methods"),
                );
                ok = false;
            }
            if method_sig.mutable_receiver {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1370",
                        format!(
                            "trait '{}.{}' is not object-safe: `&mut self` methods are not supported for dyn dispatch",
                            resolved_trait_name, method_name
                        ),
                        self.file,
                        span,
                    )
                    .with_help(
                        "use a generic parameter bounded by the trait, or return the updated value from a `self` method",
                    ),
                );
                ok = false;
            }

            let param_types = method_sig
                .param_types
                .iter()
                .map(|ty| {
                    self.types
                        .get(ty)
                        .cloned()
                        .unwrap_or_else(|| "<?>".to_string())
                })
                .collect::<Vec<_>>();
            if param_types.is_empty() || self.normalize_type(&param_types[0]) != "Self" {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1370",
                        format!(
                            "trait '{}.{}' is not object-safe: first parameter must be receiver `Self`",
                            resolved_trait_name, method_name
                        ),
                        self.file,
                        span,
                    )
                    .with_help("use `fn method(self: Self, ...)` in dyn-compatible traits"),
                );
                ok = false;
            }

            for param_ty in param_types.iter().skip(1) {
                if type_uses_self(param_ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1370",
                            format!(
                                "trait '{}.{}' is not object-safe: `Self` may only appear in receiver position",
                                resolved_trait_name, method_name
                            ),
                            self.file,
                            span,
                        )
                        .with_help("remove `Self` from non-receiver parameters"),
                    );
                    ok = false;
                }
            }

            let ret_ty = self
                .types
                .get(&method_sig.ret_type)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            if type_uses_self(&ret_ty) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1370",
                        format!(
                            "trait '{}.{}' is not object-safe: `Self` may not appear in return type",
                            resolved_trait_name, method_name
                        ),
                        self.file,
                        span,
                    )
                    .with_help("return concrete or generic-independent types for dyn dispatch"),
                );
                ok = false;
            }
        }

        ok
    }

    #[allow(clippy::too_many_arguments)]
    fn check_dyn_trait_method_call(
        &mut self,
        trait_name: &str,
        field: &str,
        args: &[ir::Expr],
        arg_names: &[Option<String>],
        call_expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        _expected_ty: Option<&str>,
    ) -> String {
        if Self::has_named_call_args(arg_names) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1213",
                    format!(
                        "named arguments are not currently supported for method call dyn {}.{}",
                        trait_name, field
                    ),
                    self.file,
                    call_expr.span,
                )
                .with_help("use positional arguments for method calls"),
            );
        }

        let Some((resolved_trait_name, trait_info)) = self.lookup_trait_info(trait_name) else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1228",
                    format!(
                        "unknown dyn trait '{}' for receiver method '{}'",
                        trait_name, field
                    ),
                    self.file,
                    call_expr.span,
                )
                .with_help("declare the trait or import the correct module"),
            );
            return "<?>".to_string();
        };
        if !self.validate_dyn_trait_object_safety(&resolved_trait_name, call_expr.span) {
            return "<?>".to_string();
        }

        let method_name = method_name_key(field);
        let Some(method_sig) = trait_info.methods.get(method_name).cloned() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1228",
                    format!(
                        "unknown method 'dyn {}.{}'",
                        resolved_trait_name, method_name
                    ),
                    self.file,
                    call_expr.span,
                )
                .with_help("call a method declared on this trait"),
            );
            return "<?>".to_string();
        };
        if is_drop_of_trait(&resolved_trait_name, method_name) {
            for arg in args {
                self.check_expr(arg, locals, allowed_effects, ctx, contract_mode);
            }
            let receiver = format!("dyn {resolved_trait_name}");
            self.refuse_direct_drop(&receiver, true, call_expr.span);
            return "<?>".to_string();
        }
        self.record_indirect_use(
            format!("{resolved_trait_name}::{method_name}"),
            IndirectUseKind::TraitMethod,
        );

        let method_params = method_sig
            .param_types
            .iter()
            .map(|ty| {
                self.types
                    .get(ty)
                    .cloned()
                    .unwrap_or_else(|| "<?>".to_string())
            })
            .collect::<Vec<_>>();
        if method_params.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "E1213",
                format!(
                    "method 'dyn {}.{}' has invalid trait signature: receiver parameter missing",
                    resolved_trait_name, method_name
                ),
                self.file,
                call_expr.span,
            ));
            return "<?>".to_string();
        }

        if args.len() + 1 != method_params.len() {
            self.diagnostics.push(Diagnostic::error(
                "E1213",
                format!(
                    "method 'dyn {}.{}' expects {} args, got {}",
                    resolved_trait_name,
                    method_name,
                    method_params.len() - 1,
                    args.len()
                ),
                self.file,
                call_expr.span,
            ));
        }

        for (idx, arg) in args.iter().enumerate() {
            let expected = method_params.get(idx + 1).map(String::as_str);
            let found = self.check_expr_with_expected(
                arg,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                expected,
            );
            if let Some(expected) = expected {
                if !self.argument_type_compatible(expected, &found, arg) {
                    self.diagnostics.push(Diagnostic::error(
                        "E1214",
                        format!(
                            "argument {} to 'dyn {}.{}' expected '{}', found '{}'",
                            idx + 1,
                            resolved_trait_name,
                            method_name,
                            expected,
                            found
                        ),
                        self.file,
                        arg.span,
                    ));
                }
            }
        }

        if !method_sig.effects.is_empty() {
            if contract_mode {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E2002",
                        "contracts must be pure; effectful call found",
                        self.file,
                        call_expr.span,
                    )
                    .with_help("remove IO/time/rand/net/fs calls from requires/ensures/invariant"),
                );
            }
            for effect in &method_sig.effects {
                ctx.effects_used.insert(effect.clone());
            }
            if !method_sig.effects.is_subset(allowed_effects) {
                let missing = method_sig
                    .effects
                    .difference(allowed_effects)
                    .cloned()
                    .collect::<Vec<_>>();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E2001",
                        format!(
                            "calling 'dyn {}.{}' requires undeclared effects: {}",
                            resolved_trait_name,
                            method_name,
                            missing.join(", ")
                        ),
                        self.file,
                        call_expr.span,
                    )
                    .with_help(format!(
                        "add `effects {{ {} }}` on the enclosing function",
                        missing.join(", ")
                    )),
                );
            }
        }

        if method_sig.is_unsafe && !(self.current_function_is_unsafe || self.unsafe_depth > 0) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E2122",
                    format!(
                        "call to unsafe method 'dyn {}.{}' requires an explicit unsafe boundary",
                        resolved_trait_name, method_name
                    ),
                    self.file,
                    call_expr.span,
                )
                .with_help("wrap this call in `unsafe { ... }` or use an `unsafe fn` wrapper"),
            );
        }

        let ret_raw = self
            .types
            .get(&method_sig.ret_type)
            .cloned()
            .unwrap_or_else(|| "<?>".to_string());
        let mut bindings = BTreeMap::new();
        bindings.insert(
            "Self".to_string(),
            format!("dyn {}", resolved_trait_name.clone()),
        );
        let generic_params = method_sig.generics.iter().cloned().collect::<BTreeSet<_>>();
        let mut ret = substitute_type_vars(&ret_raw, &bindings, &generic_params);
        if method_sig.is_async {
            ret = format!("Async[{ret}]");
        }
        ret
    }

    #[allow(clippy::too_many_arguments)]
    fn check_for_into_iter_call(
        &mut self,
        args: &[ir::Expr],
        arg_names: &[Option<String>],
        call_expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        if Self::has_named_call_args(arg_names) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1213",
                    "named arguments are not supported for compiler-generated iterator helpers",
                    self.file,
                    call_expr.span,
                )
                .with_help("use positional arguments"),
            );
        }
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E1213",
                format!("'aic_for_into_iter' expects 1 arg, got {}", args.len()),
                self.file,
                call_expr.span,
            ));
            return "<?>".to_string();
        }

        let source = &args[0];
        let source_ty =
            self.check_through_reference(source, locals, allowed_effects, ctx, contract_mode);
        // The source failed to check; its error is reported.
        if source_ty == "<?>" {
            return source_ty;
        }
        let receiver_ty = self.normalize_type(&source_ty);
        let receiver_name = base_type_name(&receiver_ty).to_string();
        if receiver_name == "Range" {
            match self.range_iteration(&receiver_ty) {
                // The range, also behind `&r`, is its own iterator state;
                // `aic_for_next_iter` steps it (see
                // `check_for_next_iter_call`).
                RangeIteration::Native(_) => return receiver_ty,
                RangeIteration::Std if self.functions.contains_key("Range::next") => {
                    return receiver_ty;
                }
                RangeIteration::Std => {}
                RangeIteration::NotIterable(elem) => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1228",
                            format!(
                                "for-in source of type '{receiver_ty}' is not iterable: a range iterates integer or char values, found '{elem}'"
                            ),
                            self.file,
                            call_expr.span,
                        )
                        .with_help("build the range from integer or char bounds"),
                    );
                    return "<?>".to_string();
                }
            }
        }
        let iter_assoc = format!("{receiver_name}::iter");
        let next_assoc = format!("{receiver_name}::next");
        // A method `iter` of another trait does not count when the type has the
        // `next` of an iterator.
        if self.functions.contains_key(&iter_assoc)
            && (self.has_loop_method(&iter_assoc) || !self.has_loop_method(&next_assoc))
        {
            return self.check_method_call(
                source,
                "iter",
                &[],
                &[],
                call_expr,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                expected_ty,
            );
        }

        if self.functions.contains_key(&next_assoc) {
            return source_ty;
        }

        self.diagnostics.push(
            Diagnostic::error(
                "E1228",
                format!(
                    "for-in source of type '{}' is not iterable: missing '{}.iter()' or '{}.next()'",
                    receiver_ty, receiver_name, receiver_name
                ),
                self.file,
                call_expr.span,
            )
            .with_help("implement `iter` or `next` for this type"),
        );
        "<?>".to_string()
    }

    #[allow(clippy::too_many_arguments)]
    fn check_for_next_iter_call(
        &mut self,
        args: &[ir::Expr],
        arg_names: &[Option<String>],
        call_expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        if Self::has_named_call_args(arg_names) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1213",
                    "named arguments are not supported for compiler-generated iterator helpers",
                    self.file,
                    call_expr.span,
                )
                .with_help("use positional arguments"),
            );
        }
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E1213",
                format!("'aic_for_next_iter' expects 1 arg, got {}", args.len()),
                self.file,
                call_expr.span,
            ));
            return "<?>".to_string();
        }
        // A `Range` of a non-`Int` integer type or of `Char` is stepped by
        // the compiler; std's `Iterator` impl covers `Range[Int]` only.
        if let ir::ExprKind::Var(name) = &args[0].kind {
            let state_ty = locals
                .get(name)
                .map(|ty| self.normalize_type(ty))
                .filter(|ty| base_type_name(ty) == "Range");
            if let Some(state_ty) = state_ty {
                if let RangeIteration::Native(elem) = self.range_iteration(&state_ty) {
                    self.check_expr(&args[0], locals, allowed_effects, ctx, contract_mode);
                    let step_ty = format!("IterStep[{elem}, {state_ty}]");
                    self.record_instantiation_from_applied_type(&step_ty, call_expr.span);
                    return step_ty;
                }
            }
        }
        self.check_method_call(
            &args[0],
            "next",
            &[],
            &[],
            call_expr,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
            expected_ty,
        )
    }

    /// How a `for` loop steps through a value of the `Range` type `range_ty`.
    fn range_iteration(&self, range_ty: &str) -> RangeIteration {
        let elem = extract_generic_args(range_ty)
            .and_then(|args| args.first().cloned())
            .map(|elem| self.normalize_type(&elem))
            .unwrap_or_else(|| "<?>".to_string());
        if contains_unresolved_type(&elem) || elem == "Int" {
            RangeIteration::Std
        } else if parse_integer_kind(&elem).is_some() || elem == "Char" {
            RangeIteration::Native(elem)
        } else {
            RangeIteration::NotIterable(elem)
        }
    }

    /// `$for_range_step(cur)`: the counter step of `for x in a..b`. It is
    /// the next value of the counter, which must be an integer or a `Char`.
    fn check_for_range_step(
        &mut self,
        args: &[ir::Expr],
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> String {
        let [cur] = args else {
            return "<?>".to_string();
        };
        let cur_ty = self.check_expr(cur, locals, allowed_effects, ctx, contract_mode);
        if contains_unresolved_type(&cur_ty) {
            return "<?>".to_string();
        }
        let normalized = self.normalize_type(&cur_ty);
        if parse_integer_kind(&normalized).is_some() || normalized == "Char" {
            return cur_ty;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E1311",
                format!("range bounds must be integers or chars, found '{cur_ty}'"),
                self.file,
                cur.span,
            )
            .with_help("a `for` loop over a range counts integer or char values"),
        );
        "<?>".to_string()
    }

    fn check_struct_default_call(
        &mut self,
        callable_name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        expected_ty: Option<&str>,
    ) -> Option<String> {
        let (struct_name, method_name) = callable_name.rsplit_once("::")?;
        if method_name != "default" {
            return None;
        }

        let Some(info) = self.visible_struct_info(struct_name).cloned() else {
            return None;
        };

        if !args.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "E1213",
                format!(
                    "function '{}' expects 0 args, got {}",
                    callable_name,
                    args.len()
                ),
                self.file,
                span,
            ));
            return Some("<?>".to_string());
        }

        if info.default_fields.len() != info.fields.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1218",
                    format!(
                        "auto-generated '{}' is unavailable because not all fields have defaults",
                        callable_name
                    ),
                    self.file,
                    span,
                )
                .with_help("add default values for every struct field"),
            );
            return Some("<?>".to_string());
        }

        if info.generics.is_empty() {
            return Some(struct_name.to_string());
        }

        if let Some(expected) = expected_ty {
            let expected_norm = self.normalize_type(expected);
            if base_type_name(&expected_norm) == struct_name {
                let applied = extract_generic_args(&expected_norm).unwrap_or_default();
                if applied.len() == info.generics.len() {
                    if applied.iter().all(|ty| !contains_unresolved_type(ty)) {
                        self.record_instantiation(
                            ir::GenericInstantiationKind::Struct,
                            struct_name,
                            Some(info.symbol),
                            &applied,
                            span,
                        );
                    }
                    return Some(expected_norm);
                }
            }
        }

        self.diagnostics.push(
            Diagnostic::error(
                "E1212",
                format!(
                    "cannot infer generic parameters for auto-generated '{}'",
                    callable_name
                ),
                self.file,
                span,
            )
            .with_help("add a type annotation such as `let x: Struct[T] = Struct::default();`"),
        );

        Some(format!(
            "{}[{}]",
            struct_name,
            vec!["<?>"; info.generics.len()].join(", ")
        ))
    }

    /// Reports `E1375` for an `impl Drop` of a type that is neither a struct or
    /// enum of the program nor a handle. `drop` would never run for a `Vec`, a
    /// tuple or an `Int`. For a type that `std` declares it would run in every
    /// use, also inside `std`, whose functions expect values they can share;
    /// only the module of `std` that declares the type can implement it.
    fn check_drop_target(&mut self, impl_def: &ir::ImplDef) {
        let is_drop =
            !impl_def.is_inherent && Self::unqualified_name(&impl_def.trait_name) == "Drop";
        let written = impl_def.trait_args.first().filter(|_| is_drop);
        let Some(target) = written.and_then(|written| self.types.get(written)) else {
            return;
        };
        let target = self.normalize_type(target);
        let name = base_type_name(&target);
        let structs = self.visible_struct_candidates(name);
        let enums = self.visible_enum_candidates(name);
        let modules =
            (structs.iter().map(|info| &info.module)).chain(enums.iter().map(|info| &info.module));
        let is_declared_here = modules
            .clone()
            .any(|module| !is_std_module_name(module) || self.module_matches_current(module));
        if is_declared_here || crate::ownership::handle_can_have_drop(name) {
            return;
        }
        let what = if modules.count() > 0 {
            "a type of the standard library"
        } else {
            "not a struct or enum"
        };
        self.diagnostics.push(
            Diagnostic::error(
                "E1375",
                format!("`Drop` cannot be implemented for '{target}', which is {what}"),
                self.file,
                impl_def.span,
            )
            .with_help(
                "put the value into a struct of the program, `struct Owner { value: .. }`, and implement `Drop` for the struct",
            ),
        );
    }

    /// Whether `name` with the signature `sig` is the `drop` method of an
    /// `impl Drop[..]`. A method with this name in another trait or in an
    /// inherent `impl` is not.
    fn is_drop_method(&self, sig: &FnSig, name: &str) -> bool {
        sig.symbol
            .and_then(|symbol| self.impl_method_traits.get(&symbol))
            .is_some_and(|trait_name| is_drop_of_trait(trait_name, name))
    }

    /// Reports `E1374` for a written call of the `drop` method of `ty`, or a
    /// use of it as a function value. The owner of a value runs `drop`, so
    /// `drop` would run twice.
    fn refuse_direct_drop(&mut self, ty: &str, is_call: bool, span: crate::span::Span) {
        let message = if is_call {
            format!("the `drop` method of '{ty}' cannot be called: the owner of the value runs it")
        } else {
            format!(
                "the `drop` method of '{ty}' cannot be used as a function value: the owner of the value runs it"
            )
        };
        self.diagnostics.push(
            Diagnostic::error("E1374", message, self.file, span).with_help(
                "to end the value earlier, put its local into a block of its own, `{ let x = ..; .. }`; to do the work at a chosen point, move it into a method with another name, such as `close`, that the program and `drop` can both call",
            ),
        );
    }

    /// Finds `method_name` on the traits that bound the type parameter
    /// `receiver_ty` of the current function.
    fn find_trait_bound_methods(
        &self,
        receiver_ty: &str,
        method_name: &str,
    ) -> Vec<TraitBoundMethod> {
        let receiver_base = base_type_name(receiver_ty);
        // In a file with a `module` line the key is `module::name`, which
        // `self.functions` (bare names) does not hold.
        let current = self.current_function.as_ref();
        let current_sig = current.and_then(|current| self.fn_sig_for_key(current));
        let bounds = current_sig.and_then(|sig| sig.generic_bounds.get(receiver_base));
        let mut found: Vec<TraitBoundMethod> = Vec::new();
        for bound_trait in bounds.into_iter().flatten() {
            let Some((_, trait_info)) = self.lookup_trait_info(bound_trait) else {
                continue;
            };
            let Some(method) = trait_info.methods.get(method_name) else {
                continue;
            };
            if found.iter().any(|it| it.method.symbol == method.symbol) {
                continue;
            }
            let mut bindings = BTreeMap::new();
            bindings.insert("Self".to_string(), receiver_ty.to_string());
            if let Some((own, others)) = trait_info.generics.split_first() {
                bindings.insert(own.clone(), receiver_ty.to_string());
                // Such a bound is an error (`E1259`), but not in a default body,
                // which has the other type parameters of its trait.
                if self
                    .current_function
                    .as_deref()
                    .is_some_and(crate::type_names::is_generated)
                {
                    bindings.extend(others.iter().map(|it| (it.clone(), it.clone())));
                }
            }
            found.push(TraitBoundMethod {
                trait_name: bound_trait.clone(),
                method: method.clone(),
                bindings,
                trait_generics: trait_info.generics.clone(),
            });
        }
        found
    }

    fn extract_callee_path(&self, callee: &ir::Expr) -> Option<Vec<String>> {
        fn walk(expr: &ir::Expr, out: &mut Vec<String>) -> bool {
            match &expr.kind {
                ir::ExprKind::Var(name) => {
                    out.push(name.clone());
                    true
                }
                ir::ExprKind::FieldAccess { base, field } => {
                    if is_dereference(field) || !walk(base, out) {
                        return false;
                    }
                    out.push(field.clone());
                    true
                }
                _ => false,
            }
        }

        let mut out = Vec::new();
        if walk(callee, &mut out) {
            Some(out)
        } else {
            None
        }
    }

    /// Makes `generics` the type parameters in scope, with their bounds.
    fn enter_type_params(&mut self, generics: &[ir::GenericParam]) {
        self.type_params_in_scope = generic_names(generics);
        self.type_param_bounds_in_scope = generics
            .iter()
            .map(|generic| (generic.name.clone(), generic.bounds.clone()))
            .collect();
    }

    /// Every trait named in a bound on `generics` must exist (`E1259`) and
    /// take exactly one type parameter, the bounded type (`E1259`). Applies
    /// to functions, structs and enums alike.
    fn check_generic_param_bounds(
        &mut self,
        generics: &[ir::GenericParam],
        span: crate::span::Span,
    ) {
        for generic in generics {
            for bound in &generic.bounds {
                if self.report_crate_hidden_trait(bound, span) {
                    continue;
                }
                let Some(trait_info) = self.resolution.traits.get(bound) else {
                    self.diagnostics.push(Diagnostic::error(
                        "E1259",
                        format!(
                            "unknown trait bound '{}' on generic parameter '{}'",
                            bound, generic.name
                        ),
                        self.file,
                        span,
                    ));
                    continue;
                };
                if trait_info.generics.len() != 1 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1259",
                            format!(
                                "trait bound '{}' on '{}' expects trait arity 1 for `T: Trait` syntax",
                                bound, generic.name
                            ),
                            self.file,
                            span,
                        )
                        .with_help(format!(
                            "trait '{}' currently declares {} generic parameter(s)",
                            bound,
                            trait_info.generics.len()
                        )),
                    );
                }
            }
        }
    }

    /// A type written in a declaration or annotation: its generic arity
    /// (`E1250`) and, once that is right, the bounds of every struct or
    /// enum it applies (`E1258`).
    fn check_written_type(&mut self, ty: &str, span: crate::span::Span) {
        let errors_before = self.error_count();
        self.check_generic_arity(ty, span);
        if self.error_count() == errors_before {
            self.refuse_reference_inside(ty, span);
            self.check_type_bounds(ty, span);
        }
    }

    /// `E1258` for each struct or enum applied anywhere in `ty` (also
    /// through type aliases) whose type argument does not satisfy a bound
    /// declared on the matching parameter (`Holder[Bool]` for
    /// `struct Holder[T: Show]`).
    fn check_type_bounds(&mut self, ty: &str, span: crate::span::Span) {
        if !self.has_bounded_type_decls {
            return;
        }
        let mut stack = vec![self.normalize_type(ty)];
        while let Some(current) = stack.pop() {
            if parse_dyn_trait_name(&current).is_some() {
                continue;
            }
            let args = extract_generic_args(&current).unwrap_or_default();
            if !args.is_empty() {
                let base = base_type_name(&current).to_string();
                self.check_type_argument_bounds(&base, &args, span);
            }
            stack.extend(args);
        }
    }

    /// The generic parameters of struct or enum `base` with the bounds
    /// declared on them, and whether `base` is a struct. A generic parameter
    /// in scope shadows a type of the same name.
    fn declared_type_param_bounds(&self, base: &str) -> Option<(Vec<(String, Vec<String>)>, bool)> {
        if self.type_params_in_scope.contains(base) {
            return None;
        }
        let unqualified = Self::unqualified_name(base);
        let pairs = |generics: &[String], bounds: &[Vec<String>]| {
            generics
                .iter()
                .cloned()
                .zip(bounds.iter().cloned())
                .collect::<Vec<_>>()
        };
        if let Some(info) = self
            .visible_struct_info(base)
            .or_else(|| self.visible_struct_info(unqualified))
        {
            return Some((pairs(&info.generics, &info.generic_bounds), true));
        }
        self.visible_enum_info(base)
            .or_else(|| self.visible_enum_info(unqualified))
            .map(|info| (pairs(&info.generics, &info.generic_bounds), false))
    }

    /// `E1258` for each of `args` (the type arguments of struct or enum
    /// `base`, in parameter order) that does not satisfy the bounds declared
    /// on its parameter. Unresolved arguments and bounds that already failed
    /// at the declaration (`E1259`) are skipped.
    fn check_type_argument_bounds(&mut self, base: &str, args: &[String], span: crate::span::Span) {
        let Some((params, is_struct)) = self.declared_type_param_bounds(base) else {
            return;
        };
        if params.len() != args.len() {
            return;
        }
        let kind = if is_struct { "struct" } else { "enum" };
        let type_name = Self::unqualified_name(base).to_string();
        for ((param, bounds), arg) in params.iter().zip(args) {
            if contains_unresolved_type(arg) {
                continue;
            }
            for bound_trait in bounds {
                let usable = Self::is_auto_marker_trait(bound_trait)
                    || self
                        .lookup_trait_info(bound_trait)
                        .is_some_and(|(_, info)| info.generics.len() == 1);
                if !usable || self.type_satisfies_trait_bound(bound_trait, arg) {
                    continue;
                }
                let arg_norm = self.normalize_type(arg);
                let help = if self.type_params_in_scope.contains(&arg_norm) {
                    format!(
                        "{kind} '{type_name}' requires '{param}: {bound_trait}'; add the bound to '{arg_norm}' (`{arg_norm}: {bound_trait}`)"
                    )
                } else if let Some(reason) = self
                    .marker_trait_failure_reason(bound_trait, &arg_norm)
                    .or_else(|| self.core_bound_failure(bound_trait, &arg_norm))
                {
                    format!("{kind} '{type_name}' requires '{param}: {bound_trait}'; {reason}")
                } else {
                    format!(
                        "{kind} '{type_name}' requires '{param}: {bound_trait}'; add `impl {bound_trait}[{arg_norm}]` or use a type that implements '{bound_trait}'"
                    )
                };
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1258",
                        format!(
                            "type '{}' does not satisfy trait bound '{}: {}' of {} '{}'",
                            arg_norm, param, bound_trait, kind, type_name
                        ),
                        self.file,
                        span,
                    )
                    .with_help(help),
                );
            }
        }
    }

    /// The type arguments of a struct literal or enum constructor of `name`,
    /// with `<?>` for each argument the expected type already fixed to the
    /// same type. Such an argument comes from a type written elsewhere (an
    /// annotation, a signature, a field) or from an earlier value, whose
    /// bounds are checked there, so a literal reports only what it infers.
    fn args_not_fixed_by_expected(
        &self,
        name: &str,
        generics: &[String],
        applied: &[String],
        expected_ty: Option<&str>,
    ) -> Vec<String> {
        let fixed = expected_ty
            .map(|expected| self.normalize_type(expected))
            .filter(|expected| {
                Self::unqualified_name(base_type_name(expected)) == Self::unqualified_name(name)
            })
            .and_then(|expected| bindings_from_applied_type(&expected, generics))
            .unwrap_or_default();
        generics
            .iter()
            .zip(applied)
            .map(|(generic, arg)| {
                let same = fixed.get(generic).is_some_and(|fixed_arg| {
                    !contains_unresolved_type(fixed_arg)
                        && self.normalize_type(fixed_arg) == self.normalize_type(arg)
                });
                if same {
                    "<?>".to_string()
                } else {
                    arg.clone()
                }
            })
            .collect()
    }

    /// Whether `ty` satisfies the bound `bound_trait`: a type parameter in
    /// scope whose own bounds (inline or `where`) include the trait, or a
    /// type with an `impl`. `Send` and `Sync` follow the marker rules.
    fn type_satisfies_trait_bound(&self, bound_trait: &str, ty: &str) -> bool {
        if Self::is_auto_marker_trait(bound_trait) {
            return self.marker_trait_failure_reason(bound_trait, ty).is_none();
        }
        if let Some(core) = self.core_trait_of(bound_trait) {
            return self.core_trait_failure(core, ty).is_none();
        }
        let ty_norm = self.normalize_type(ty);
        let target = Self::unqualified_name(bound_trait);
        let bounded_param = self.type_params_in_scope.contains(&ty_norm)
            && self
                .type_param_bounds_in_scope
                .get(&ty_norm)
                .is_some_and(|bounds| {
                    bounds
                        .iter()
                        .any(|bound| Self::unqualified_name(bound) == target)
                });
        bounded_param || self.trait_is_implemented_for(bound_trait, &ty_norm)
    }

    fn check_generic_arity(&mut self, ty: &str, span: crate::span::Span) {
        if let Some(dyn_trait) = parse_dyn_trait_name(ty) {
            let _ = self.validate_dyn_trait_object_safety(&dyn_trait, span);
            return;
        }
        let base = base_type_name(ty).to_string();
        if base == "Fn" {
            let provided = extract_generic_args(ty).map(|a| a.len()).unwrap_or(0);
            if provided == 0 {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1250",
                        "generic arity mismatch for 'Fn': expected at least 1 type argument",
                        self.file,
                        span,
                    )
                    .with_help("use `Fn(...) -> Ret` with at least a return type"),
                );
            }
            if let Some(args) = extract_generic_args(ty) {
                for arg in args {
                    self.check_generic_arity(&arg, span);
                }
            }
            return;
        }
        self.check_type_name_known(&base, span);
        self.validate_collection_element_types(ty, span);
        // A generic parameter shadows every other type of its name inside
        // its item and takes no type arguments (`T[Int]`, `Self[Int]`).
        let expected = if self.type_params_in_scope.contains(&base) {
            Some(0)
        } else {
            self.visible_struct_info(&base)
                .map(|info| info.generics.len())
                .or_else(|| {
                    self.visible_enum_info(&base)
                        .map(|info| info.generics.len())
                })
                .or_else(|| self.generic_arity.get(&base).copied())
                .or_else(|| is_non_generic_builtin_type(&base).then_some(0))
        };
        if let Some(expected) = expected {
            let provided = extract_generic_args(ty).map(|a| a.len()).unwrap_or(0);
            if provided != expected {
                let help = if expected == 0 {
                    format!("'{base}' takes no type arguments; write `{base}`")
                } else {
                    "adjust the number of generic type arguments".to_string()
                };
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1250",
                        format!(
                            "generic arity mismatch for '{}': expected {}, found {}",
                            base, expected, provided
                        ),
                        self.file,
                        span,
                    )
                    .with_help(help),
                );
            }
        }

        if let Some(args) = extract_generic_args(ty) {
            for arg in args {
                self.check_generic_arity(&arg, span);
            }
        }
    }

    /// E1320: integer `+`, `-`, `*` or `/` whose operands are literals and
    /// whose exact result does not fit the result type (`200u8 + 100`). The
    /// operation would trap on every run. An operand that already overflows
    /// on its own is reported once, at that operand.
    fn check_constant_arithmetic_overflow(
        &mut self,
        expr: &ir::Expr,
        op: BinOp,
        lhs: &ir::Expr,
        rhs: &ir::Expr,
        result_ty: &str,
    ) {
        use crate::const_eval::{self, IntKind, LiteralArith};
        if self.in_compile_time_expr
            || !matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div)
            || !is_integer_literal_expr(lhs)
            || !is_integer_literal_expr(rhs)
        {
            return;
        }
        let result_norm = self.normalize_type(result_ty);
        let Some(kind) = IntKind::from_type_name(&result_norm) else {
            return;
        };
        if const_eval::literal_binary_overflow(op, lhs, rhs, kind) != LiteralArith::Overflows {
            return;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E1320",
                format!(
                    "integer '{}' on constant operands always overflows '{}' (range {})",
                    const_eval::binary_op_symbol(op),
                    result_norm,
                    kind.range_text()
                ),
                self.file,
                expr.span,
            )
            .with_help(
                "use a wider integer type, or `wrapping_*`, `checked_*` or `saturating_*` for the intended overflow behavior",
            ),
        );
    }

    fn check_binary(
        &mut self,
        op: BinOp,
        lhs: &str,
        rhs: &str,
        contract_mode: bool,
        span: crate::span::Span,
    ) -> String {
        let before = self.diagnostics.len();
        let ty = self.check_operand_types(op, lhs, rhs, contract_mode, span);
        if self.diagnostics.len() > before {
            self.explain_reference(&[lhs, rhs]);
        }
        ty
    }

    fn check_operand_types(
        &mut self,
        op: BinOp,
        lhs: &str,
        rhs: &str,
        contract_mode: bool,
        span: crate::span::Span,
    ) -> String {
        // An operand whose own error was already reported has type `<?>`;
        // a second error here would only repeat it.
        if (lhs == "<?>" || rhs == "<?>") && self.error_count() > 0 {
            return match op {
                BinOp::Eq
                | BinOp::Ne
                | BinOp::Lt
                | BinOp::Le
                | BinOp::Gt
                | BinOp::Ge
                | BinOp::And
                | BinOp::Or => "Bool".to_string(),
                _ => "<?>".to_string(),
            };
        }
        let lhs_norm = self.normalize_type(lhs);
        let rhs_norm = self.normalize_type(rhs);
        let lhs_int = parse_integer_kind(&lhs_norm);
        let rhs_int = parse_integer_kind(&rhs_norm);
        let lhs_float = parse_float_kind(&lhs_norm);
        let rhs_float = parse_float_kind(&rhs_norm);
        match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => {
                let symbol = match op {
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    BinOp::Div => "/",
                    _ => unreachable!(),
                };
                // `a + b` concatenates two strings.
                if op == BinOp::Add && lhs_norm == "String" && rhs_norm == "String" {
                    return "String".to_string();
                }
                if op == BinOp::Add
                    && (lhs_norm == "String" || rhs_norm == "String")
                    && !contains_unresolved_type(&lhs_norm)
                    && !contains_unresolved_type(&rhs_norm)
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1230",
                            format!(
                                "'+' concatenates two Strings, found '{}' and '{}'",
                                lhs, rhs
                            ),
                            self.file,
                            span,
                        )
                        .with_help(
                            "convert the other value first, or use interpolation: f\"{a}{b}\"",
                        ),
                    );
                    return "<?>".to_string();
                }
                if let (Some(lhs_float), Some(rhs_float)) = (lhs_float, rhs_float) {
                    if lhs_float == rhs_float {
                        float_kind_type_name(lhs_float).to_string()
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "E1230",
                            format!(
                                "arithmetic operator '{}' requires matching float widths, found '{}' and '{}'",
                                symbol, lhs, rhs
                            ),
                            self.file,
                            span,
                        ));
                        "<?>".to_string()
                    }
                } else if let (Some(lhs_int), Some(rhs_int)) = (lhs_int, rhs_int) {
                    if integer_kinds_match_exact(lhs_int, rhs_int) {
                        lhs_norm
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "E1230",
                            format!(
                                "arithmetic operator '{}' requires matching integer signedness/width, found '{}' and '{}'",
                                symbol, lhs, rhs
                            ),
                            self.file,
                            span,
                        ));
                        "<?>".to_string()
                    }
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "E1230",
                        format!(
                            "arithmetic operator '{}' requires matching integer or float operands, found '{}' and '{}'",
                            symbol, lhs, rhs
                        ),
                        self.file,
                        span,
                    ));
                    "<?>".to_string()
                }
            }
            BinOp::Mod => {
                if let (Some(lhs_int), Some(rhs_int)) = (lhs_int, rhs_int) {
                    if !integer_kinds_match_exact(lhs_int, rhs_int) {
                        self.diagnostics.push(Diagnostic::error(
                            "E1230",
                            format!(
                                "operator '%' requires matching integer signedness/width, found '{}' and '{}'",
                                lhs, rhs
                            ),
                            self.file,
                            span,
                        ));
                        return "<?>".to_string();
                    }
                    lhs_norm
                } else {
                    self.diagnostics.push(Diagnostic::error(
                        "E1230",
                        format!(
                            "operator '%' requires integer operands, found '{}' and '{}'",
                            lhs, rhs
                        ),
                        self.file,
                        span,
                    ));
                    "<?>".to_string()
                }
            }
            BinOp::BitAnd
            | BinOp::BitOr
            | BinOp::BitXor
            | BinOp::Shl
            | BinOp::Shr
            | BinOp::Ushr => {
                let symbol = match op {
                    BinOp::BitAnd => "&",
                    BinOp::BitOr => "|",
                    BinOp::BitXor => "^",
                    BinOp::Shl => "<<",
                    BinOp::Shr => ">>",
                    BinOp::Ushr => ">>>",
                    _ => unreachable!(),
                };
                if let (Some(lhs_int), Some(rhs_int)) = (lhs_int, rhs_int) {
                    if integer_kinds_match_exact(lhs_int, rhs_int) {
                        lhs_norm
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "E1230",
                            format!(
                                "bitwise/shift operator '{}' requires matching integer signedness/width, found '{}' and '{}'",
                                symbol, lhs, rhs
                            ),
                            self.file,
                            span,
                        ));
                        "<?>".to_string()
                    }
                } else {
                    let mut diag = Diagnostic::error(
                        "E1230",
                        format!(
                            "bitwise/shift operator '{}' requires integer operands, found '{}' and '{}'",
                            symbol, lhs, rhs
                        ),
                        self.file,
                        span,
                    );
                    if matches!(op, BinOp::BitAnd | BinOp::BitOr)
                        && lhs_norm == "Bool"
                        && rhs_norm == "Bool"
                    {
                        diag = diag.with_help("for logical operations on Bool, use '&&' or '||'");
                    }
                    self.diagnostics.push(diag);
                    "<?>".to_string()
                }
            }
            BinOp::Eq | BinOp::Ne => {
                if let (Some(lhs_int), Some(rhs_int)) = (lhs_int, rhs_int) {
                    if !integer_kinds_match_exact(lhs_int, rhs_int) {
                        self.diagnostics.push(Diagnostic::error(
                            "E1231",
                            format!(
                                "equality operands for fixed-width integers must match signedness/width, found '{}' and '{}'",
                                lhs, rhs
                            ),
                            self.file,
                            span,
                        ));
                    }
                } else if let (Some(lhs_float), Some(rhs_float)) = (lhs_float, rhs_float) {
                    if lhs_float != rhs_float {
                        self.diagnostics.push(Diagnostic::error(
                            "E1231",
                            format!(
                                "equality operands for floats must match width, found '{}' and '{}'",
                                lhs, rhs
                            ),
                            self.file,
                            span,
                        ));
                    }
                } else if !self.types_compatible(lhs, rhs) {
                    self.diagnostics.push(Diagnostic::error(
                        "E1231",
                        format!(
                            "equality operands must match, found '{}' and '{}'",
                            lhs, rhs
                        ),
                        self.file,
                        span,
                    ));
                } else {
                    self.check_core_operands(CoreTrait::Eq, lhs, rhs, contract_mode, span);
                }
                "Bool".to_string()
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                if let (Some(lhs_int), Some(rhs_int)) = (lhs_int, rhs_int) {
                    if !integer_kinds_match_exact(lhs_int, rhs_int) {
                        self.diagnostics.push(Diagnostic::error(
                            "E1232",
                            format!(
                                "comparison operators for fixed-width integers require matching signedness/width, found '{}' and '{}'",
                                lhs, rhs
                            ),
                            self.file,
                            span,
                        ));
                    }
                } else if let (Some(lhs_float), Some(rhs_float)) = (lhs_float, rhs_float) {
                    if lhs_float != rhs_float {
                        self.diagnostics.push(Diagnostic::error(
                            "E1232",
                            format!(
                                "comparison operators for floats require matching width, found '{}' and '{}'",
                                lhs, rhs
                            ),
                            self.file,
                            span,
                        ));
                    }
                } else if !self.types_compatible(lhs, rhs) {
                    self.diagnostics.push(Diagnostic::error(
                        "E1232",
                        format!(
                            "comparison operands must have the same type, found '{lhs}' and '{rhs}'"
                        ),
                        self.file,
                        span,
                    ));
                } else {
                    self.check_core_operands(CoreTrait::Ord, lhs, rhs, contract_mode, span);
                }
                "Bool".to_string()
            }
            BinOp::And | BinOp::Or => {
                // The right operand can leave instead: `ok || return None()`.
                if lhs_norm != "Bool" || !(rhs_norm == "Bool" || self.is_never_type(&rhs_norm)) {
                    self.diagnostics.push(Diagnostic::error(
                        "E1233",
                        "logical operators require Bool operands",
                        self.file,
                        span,
                    ));
                }
                "Bool".to_string()
            }
        }
    }

    /// Checks a variant's payload sub-patterns. Unfolded `V(a, b)` arguments
    /// (see `folded_payload_args`) already got an arity error, so they only
    /// bind their names.
    fn check_payload_args(
        &mut self,
        folded: Option<&[ir::Pattern]>,
        args: &[ir::Pattern],
        payload_ty: &str,
        locals: &mut BTreeMap<String, String>,
        bound_names: &mut BTreeSet<String>,
    ) {
        match folded {
            Some(inner) => {
                for arg in inner {
                    self.check_pattern(arg, "<?>", locals, bound_names);
                }
            }
            None => {
                for arg in args {
                    self.check_pattern(arg, payload_ty, locals, bound_names);
                }
            }
        }
    }

    fn check_pattern(
        &mut self,
        pattern: &ir::Pattern,
        scrutinee_ty: &str,
        locals: &mut BTreeMap<String, String>,
        bound_names: &mut BTreeSet<String>,
    ) {
        if let Some((inner, contents)) = self.box_pattern(pattern, scrutinee_ty) {
            return self.check_pattern(&inner, &contents, locals, bound_names);
        }
        let normalized_scrutinee_ty = self.normalize_type(scrutinee_ty);
        let payload_node = ir::NodeId(self.next_synthetic_node.wrapping_sub(1));
        if let Some(rewritten) =
            self.struct_variant_pattern(pattern, &normalized_scrutinee_ty, payload_node)
        {
            self.next_synthetic_node -= 1;
            self.pattern_rewrites
                .insert(pattern.node, rewritten.clone());
            return self.check_pattern(&rewritten, scrutinee_ty, locals, bound_names);
        }
        if let ir::PatternKind::Variant { name, .. } = &pattern.kind {
            if !self.is_variant_of(name, &normalized_scrutinee_ty) {
                self.struct_meant_by(name, pattern.span);
            }
        }
        match self.tuple_struct_pattern(pattern, &normalized_scrutinee_ty) {
            Some(Ok(rewritten)) => {
                self.pattern_rewrites
                    .insert(pattern.node, rewritten.clone());
                return self.check_pattern(&rewritten, scrutinee_ty, locals, bound_names);
            }
            Some(Err((expected, found))) => {
                self.diagnostics.push(Diagnostic::error(
                    "E1242",
                    format!("struct pattern takes {expected} field(s), found {found}"),
                    self.file,
                    pattern.span,
                ));
                return;
            }
            None => {}
        }
        match &pattern.kind {
            ir::PatternKind::Wildcard => {}
            ir::PatternKind::Var(name) => {
                if !bound_names.insert(name.clone()) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1252",
                            format!("duplicate binding '{}' in pattern", name),
                            self.file,
                            pattern.span,
                        )
                        .with_help("each variable name may be bound at most once per pattern"),
                    );
                }
                locals.insert(name.clone(), scrutinee_ty.to_string());
            }
            ir::PatternKind::Int(v, ..) => {
                if parse_integer_kind(&normalized_scrutinee_ty).is_none() {
                    self.diagnostics.push(Diagnostic::error(
                        "E1234",
                        format!(
                            "int pattern requires integer scrutinee, found '{}'",
                            scrutinee_ty
                        ),
                        self.file,
                        pattern.span,
                    ));
                    return;
                }

                let pattern_meta = pattern.int_literal_metadata();
                // A negative literal pattern (`-3`) keeps only its digits in
                // the metadata; its value carries the sign.
                let pattern_value = integer_pattern_literal_value(*v);
                if let Some(meta) = pattern_meta.as_ref() {
                    let suffix_ty =
                        integer_kind_type_name(integer_kind_from_literal_kind(meta.kind));
                    self.validate_integer_literal_range(
                        pattern_value,
                        suffix_ty,
                        pattern.span,
                        "E1234",
                        &format!(
                            "pattern integer literal '{}' with suffix '{}'",
                            meta.raw_literal_text, meta.suffix_text
                        ),
                    );
                }

                self.validate_integer_literal_range(
                    pattern_value,
                    &normalized_scrutinee_ty,
                    pattern.span,
                    "E1234",
                    &format!("pattern integer literal '{}'", v),
                );
            }
            ir::PatternKind::Float(_) => {
                if parse_float_kind(&normalized_scrutinee_ty).is_none() {
                    self.diagnostics.push(Diagnostic::error(
                        "E1245",
                        format!(
                            "float pattern requires Float32 or Float64 scrutinee, found '{}'",
                            scrutinee_ty
                        ),
                        self.file,
                        pattern.span,
                    ));
                }
            }
            ir::PatternKind::Range {
                start,
                end,
                inclusive,
            } => self.check_range_pattern(
                start.as_ref(),
                end.as_ref(),
                *inclusive,
                pattern.span,
                scrutinee_ty,
                &normalized_scrutinee_ty,
            ),
            ir::PatternKind::Binding {
                name,
                pattern: inner,
            } => {
                if !bound_names.insert(name.clone()) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1252",
                            format!("duplicate binding '{}' in pattern", name),
                            self.file,
                            pattern.span,
                        )
                        .with_help("each variable name may be bound at most once per pattern"),
                    );
                }
                locals.insert(name.clone(), scrutinee_ty.to_string());
                self.check_pattern(inner, scrutinee_ty, locals, bound_names);
            }
            ir::PatternKind::Bool(_v) => {
                if normalized_scrutinee_ty != "Bool" {
                    self.diagnostics.push(Diagnostic::error(
                        "E1235",
                        format!(
                            "bool pattern requires Bool scrutinee, found '{}'",
                            scrutinee_ty
                        ),
                        self.file,
                        pattern.span,
                    ));
                }
            }
            ir::PatternKind::Char(_v) => {
                if normalized_scrutinee_ty != "Char" {
                    self.diagnostics.push(Diagnostic::error(
                        "E1245",
                        format!(
                            "char pattern requires Char scrutinee, found '{}'",
                            scrutinee_ty
                        ),
                        self.file,
                        pattern.span,
                    ));
                }
            }
            ir::PatternKind::String(_v) => {
                if normalized_scrutinee_ty != "String" {
                    self.diagnostics.push(Diagnostic::error(
                        "E1245",
                        format!(
                            "string pattern requires String scrutinee, found '{}'",
                            scrutinee_ty
                        ),
                        self.file,
                        pattern.span,
                    ));
                }
            }
            ir::PatternKind::Unit => {
                if normalized_scrutinee_ty != "()" {
                    self.diagnostics.push(Diagnostic::error(
                        "E1236",
                        format!(
                            "unit pattern requires unit scrutinee, found '{}'",
                            scrutinee_ty
                        ),
                        self.file,
                        pattern.span,
                    ));
                }
            }
            ir::PatternKind::Or { patterns } => {
                if patterns.len() < 2 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1271",
                            "or-pattern requires at least two alternatives",
                            self.file,
                            pattern.span,
                        )
                        .with_help("use `p1 | p2` with two or more alternatives"),
                    );
                }

                let mut alternatives = Vec::new();
                for alt in patterns {
                    let mut alt_locals = locals.clone();
                    let mut alt_bound_names = BTreeSet::new();
                    self.check_pattern(alt, scrutinee_ty, &mut alt_locals, &mut alt_bound_names);
                    let mut bindings = BTreeMap::new();
                    for name in alt_bound_names {
                        if let Some(ty) = alt_locals.get(&name) {
                            bindings.insert(name, ty.clone());
                        }
                    }
                    alternatives.push(bindings);
                }

                let Some(first_bindings) = alternatives.first().cloned() else {
                    return;
                };
                let first_names = first_bindings.keys().cloned().collect::<BTreeSet<_>>();

                let mut consistent = true;
                for (idx, bindings) in alternatives.iter().enumerate().skip(1) {
                    let names = bindings.keys().cloned().collect::<BTreeSet<_>>();
                    if names != first_names {
                        let expected = if first_names.is_empty() {
                            "<none>".to_string()
                        } else {
                            first_names.iter().cloned().collect::<Vec<_>>().join(", ")
                        };
                        let found = if names.is_empty() {
                            "<none>".to_string()
                        } else {
                            names.iter().cloned().collect::<Vec<_>>().join(", ")
                        };
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1271",
                                format!(
                                    "or-pattern alternative {} binds [{}], expected [{}]",
                                    idx + 1,
                                    found,
                                    expected
                                ),
                                self.file,
                                pattern.span,
                            )
                            .with_help(
                                "all alternatives in an or-pattern must bind the same variable names",
                            ),
                        );
                        consistent = false;
                        continue;
                    }
                    for name in &first_names {
                        let a = first_bindings.get(name).expect("first binding present");
                        let b = bindings.get(name).expect("alternative binding present");
                        if !self.types_compatible(a, b) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E1272",
                                    format!(
                                        "or-pattern binding '{}' has incompatible types '{}' and '{}'",
                                        name, a, b
                                    ),
                                    self.file,
                                    pattern.span,
                                )
                                .with_help(
                                    "make every alternative bind this variable with the same type",
                                ),
                            );
                            consistent = false;
                        }
                    }
                }

                if consistent {
                    for (name, ty) in first_bindings {
                        if !bound_names.insert(name.clone()) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E1252",
                                    format!("duplicate binding '{}' in pattern", name),
                                    self.file,
                                    pattern.span,
                                )
                                .with_help(
                                    "each variable name may be bound at most once per pattern",
                                ),
                            );
                        }
                        locals.insert(name, ty);
                    }
                }
            }
            ir::PatternKind::Struct {
                name,
                fields,
                has_rest,
            } => {
                let Some(struct_info) = self.find_struct(&normalized_scrutinee_ty).cloned() else {
                    self.diagnostics.push(Diagnostic::error(
                        "E1245",
                        format!(
                            "struct pattern '{}' not valid for type '{}'",
                            name, scrutinee_ty
                        ),
                        self.file,
                        pattern.span,
                    ));
                    for field in fields {
                        self.check_pattern(&field.pattern, "<?>", locals, bound_names);
                    }
                    return;
                };

                let scrutinee_name = base_type_name(&normalized_scrutinee_ty);
                if name != scrutinee_name
                    && Self::unqualified_name(name) != Self::unqualified_name(scrutinee_name)
                {
                    self.diagnostics.push(Diagnostic::error(
                        "E1245",
                        format!(
                            "struct pattern '{}' does not match scrutinee type '{}'",
                            name, scrutinee_ty
                        ),
                        self.file,
                        pattern.span,
                    ));
                }

                let struct_bindings =
                    bindings_from_applied_type(&normalized_scrutinee_ty, &struct_info.generics);
                if struct_bindings.is_none() && !struct_info.generics.is_empty() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1250",
                            format!(
                                "generic arity mismatch for struct '{}': expected {} arguments",
                                base_type_name(scrutinee_ty),
                                struct_info.generics.len()
                            ),
                            self.file,
                            pattern.span,
                        )
                        .with_help("fix the generic arguments on the scrutinee type"),
                    );
                }
                let struct_bindings = struct_bindings.unwrap_or_default();
                let struct_generic_set = struct_info
                    .generics
                    .iter()
                    .cloned()
                    .collect::<BTreeSet<_>>();

                let mut seen_fields = BTreeSet::new();
                for field in fields {
                    if !seen_fields.insert(field.name.clone()) {
                        self.diagnostics.push(Diagnostic::error(
                            "E1245",
                            format!(
                                "duplicate field '{}' in struct pattern '{}'",
                                field.name, name
                            ),
                            self.file,
                            field.pattern.span,
                        ));
                        continue;
                    }

                    let Some(field_ty_id) = struct_info.fields.get(&field.name) else {
                        self.diagnostics.push(Diagnostic::error(
                            "E1245",
                            format!("unknown field '{}.{}' in struct pattern", name, field.name),
                            self.file,
                            field.pattern.span,
                        ));
                        self.check_pattern(&field.pattern, "<?>", locals, bound_names);
                        continue;
                    };

                    let field_visibility = struct_info
                        .field_visibility
                        .get(&field.name)
                        .copied()
                        .unwrap_or(Visibility::Public);
                    if !self.field_is_accessible_from_current(&struct_info.module, field_visibility)
                    {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1245",
                                format!(
                                    "field '{}.{}' is not visible in this module",
                                    name, field.name
                                ),
                                self.file,
                                field.pattern.span,
                            )
                            .with_help("destructure only fields visible from this module"),
                        );
                        continue;
                    }

                    let field_raw = self
                        .types
                        .get(field_ty_id)
                        .cloned()
                        .unwrap_or_else(|| "<?>".to_string());
                    let field_ty =
                        substitute_type_vars(&field_raw, &struct_bindings, &struct_generic_set);
                    self.check_pattern(&field.pattern, &field_ty, locals, bound_names);
                }

                if !*has_rest {
                    let missing = struct_info
                        .fields
                        .keys()
                        .filter(|field_name| !seen_fields.contains(*field_name))
                        .filter(|field_name| {
                            let visibility = struct_info
                                .field_visibility
                                .get(*field_name)
                                .copied()
                                .unwrap_or(Visibility::Public);
                            self.field_is_accessible_from_current(&struct_info.module, visibility)
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    if !missing.is_empty() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1245",
                                format!(
                                    "non-exhaustive struct pattern '{}'; missing fields: {}",
                                    name,
                                    missing.join(", ")
                                ),
                                self.file,
                                pattern.span,
                            )
                            .with_help("add missing fields or use `..` to ignore remaining fields"),
                        );
                    }
                }
            }
            ir::PatternKind::Variant { name, args } => {
                if name == TUPLE_INTERNAL_NAME {
                    if base_type_name(&normalized_scrutinee_ty) != TUPLE_INTERNAL_NAME {
                        self.diagnostics.push(Diagnostic::error(
                            "E1245",
                            format!(
                                "tuple pattern is not valid for scrutinee type '{}'",
                                scrutinee_ty
                            ),
                            self.file,
                            pattern.span,
                        ));
                        for arg in args {
                            self.check_pattern(arg, "<?>", locals, bound_names);
                        }
                        return;
                    }
                    let tuple_items =
                        extract_generic_args(&normalized_scrutinee_ty).unwrap_or_default();
                    if args.len() != tuple_items.len() {
                        self.diagnostics.push(Diagnostic::error(
                            "E1242",
                            format!(
                                "tuple pattern expects {} element(s), found {}",
                                tuple_items.len(),
                                args.len()
                            ),
                            self.file,
                            pattern.span,
                        ));
                    }
                    for (idx, arg) in args.iter().enumerate() {
                        let item_ty = tuple_items
                            .get(idx)
                            .cloned()
                            .unwrap_or_else(|| "<?>".to_string());
                        self.check_pattern(arg, &item_ty, locals, bound_names);
                    }
                    return;
                }

                // `Enum::Variant` must name the scrutinee's enum; the rest of
                // the check uses the variant name.
                let name = match split_variant_path(name) {
                    Some((enum_name, variant)) => {
                        let scrutinee_enum = base_type_name(&normalized_scrutinee_ty);
                        if Self::unqualified_name(enum_name)
                            != Self::unqualified_name(scrutinee_enum)
                        {
                            self.diagnostics.push(Diagnostic::error(
                                "E1245",
                                format!(
                                    "variant pattern '{}' not valid for type '{}'",
                                    name, scrutinee_ty
                                ),
                                self.file,
                                pattern.span,
                            ));
                            for arg in args {
                                self.check_pattern(arg, "<?>", locals, bound_names);
                            }
                            return;
                        }
                        variant.to_string()
                    }
                    None => name.clone(),
                };
                let name = &name;

                if normalized_scrutinee_ty.starts_with("Option[") {
                    match name.as_str() {
                        "None" => {
                            if !args.is_empty() {
                                self.diagnostics.push(Diagnostic::error(
                                    "E1237",
                                    "None pattern takes no payload",
                                    self.file,
                                    pattern.span,
                                ));
                                for arg in args {
                                    self.check_pattern(arg, "<?>", locals, bound_names);
                                }
                            }
                        }
                        "Some" => {
                            let inner = extract_generic_args(&normalized_scrutinee_ty)
                                .and_then(|mut v| {
                                    if v.len() == 1 {
                                        Some(v.remove(0))
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or_else(|| "<?>".to_string());
                            let folded = folded_payload_args(pattern, args, &inner);
                            let count = folded.map_or(args.len(), <[_]>::len);
                            if count != 1 {
                                self.diagnostics.push(Diagnostic::error(
                                    "E1238",
                                    format!(
                                        "Some pattern takes one payload pattern, found {count}"
                                    ),
                                    self.file,
                                    pattern.span,
                                ));
                            }
                            self.check_payload_args(folded, args, &inner, locals, bound_names);
                        }
                        _ => {
                            self.diagnostics.push(Diagnostic::error(
                                "E1239",
                                format!("unknown Option variant '{}'", name),
                                self.file,
                                pattern.span,
                            ));
                        }
                    }
                    return;
                }

                if normalized_scrutinee_ty.starts_with("Result[") {
                    match name.as_str() {
                        "Ok" | "Err" => {
                            let vars =
                                extract_generic_args(&normalized_scrutinee_ty).unwrap_or_default();
                            let payload_ty = if name == "Ok" {
                                vars.get(0).cloned().unwrap_or_else(|| "<?>".to_string())
                            } else {
                                vars.get(1).cloned().unwrap_or_else(|| "<?>".to_string())
                            };
                            let folded = folded_payload_args(pattern, args, &payload_ty);
                            let count = folded.map_or(args.len(), <[_]>::len);
                            if count != 1 {
                                self.diagnostics.push(Diagnostic::error(
                                    "E1240",
                                    format!(
                                        "{} pattern takes one payload pattern, found {}",
                                        name, count
                                    ),
                                    self.file,
                                    pattern.span,
                                ));
                            }
                            self.check_payload_args(folded, args, &payload_ty, locals, bound_names);
                        }
                        _ => {
                            self.diagnostics.push(Diagnostic::error(
                                "E1241",
                                format!("unknown Result variant '{}'", name),
                                self.file,
                                pattern.span,
                            ));
                        }
                    }
                    return;
                }

                if let Some(enum_info) = self.find_enum(&normalized_scrutinee_ty).cloned() {
                    let enum_bindings =
                        bindings_from_applied_type(&normalized_scrutinee_ty, &enum_info.generics);
                    if enum_bindings.is_none() && !enum_info.generics.is_empty() {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1250",
                                format!(
                                    "generic arity mismatch for enum '{}': expected {} arguments",
                                    base_type_name(scrutinee_ty),
                                    enum_info.generics.len()
                                ),
                                self.file,
                                pattern.span,
                            )
                            .with_help("fix the generic arguments on the scrutinee type"),
                        );
                    }
                    let enum_bindings = enum_bindings.unwrap_or_default();
                    let enum_generic_set =
                        enum_info.generics.iter().cloned().collect::<BTreeSet<_>>();

                    if let Some(payload_ty_id) = enum_info.variants.get(name) {
                        if let Some(payload_ty_id) = payload_ty_id {
                            let payload_raw = self
                                .types
                                .get(payload_ty_id)
                                .cloned()
                                .unwrap_or_else(|| "<?>".to_string());
                            let payload = substitute_type_vars(
                                &payload_raw,
                                &enum_bindings,
                                &enum_generic_set,
                            );
                            let folded = folded_payload_args(pattern, args, &payload);
                            let count = folded.map_or(args.len(), <[_]>::len);
                            if count != 1 {
                                self.diagnostics.push(Diagnostic::error(
                                    "E1242",
                                    format!(
                                        "variant '{}' takes one payload pattern, found {}",
                                        name, count
                                    ),
                                    self.file,
                                    pattern.span,
                                ));
                            }
                            self.check_payload_args(folded, args, &payload, locals, bound_names);
                        } else if !args.is_empty() {
                            self.diagnostics.push(Diagnostic::error(
                                "E1243",
                                format!("variant '{}' takes no payload", name),
                                self.file,
                                pattern.span,
                            ));
                            for arg in args {
                                self.check_pattern(arg, "<?>", locals, bound_names);
                            }
                        }
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "E1244",
                            format!("unknown variant '{}' for enum '{}'", name, scrutinee_ty),
                            self.file,
                            pattern.span,
                        ));
                    }
                    return;
                }

                let scrutinee_enum = base_type_name(&normalized_scrutinee_ty).to_string();
                if self.report_crate_hidden_variant(
                    &format!("{scrutinee_enum}::{name}"),
                    false,
                    pattern.span,
                ) {
                    for arg in args {
                        self.check_pattern(arg, "<?>", locals, bound_names);
                    }
                    return;
                }
                self.diagnostics.push(Diagnostic::error(
                    "E1245",
                    format!(
                        "variant pattern '{}' not valid for type '{}'",
                        name, scrutinee_ty
                    ),
                    self.file,
                    pattern.span,
                ));
            }
        }
    }

    /// Converts a checked pattern into the usefulness representation.
    /// Patterns that do not fit the scrutinee type (already reported by
    /// `check_pattern`) become wildcards so they add no spurious
    /// exhaustiveness or reachability diagnostics.
    fn pattern_to_usefulness(&self, pattern: &ir::Pattern, ty: &str) -> match_usefulness::Pat {
        use match_usefulness::{Ctor, Pat};
        let ty = self.without_boxes(ty);
        if let Some(rewritten) = self.struct_variant_pattern(pattern, &ty, pattern.node) {
            return self.pattern_to_usefulness(&rewritten, &ty);
        }
        if let Some(Ok(rewritten)) = self.tuple_struct_pattern(pattern, &ty) {
            return self.pattern_to_usefulness(&rewritten, &ty);
        }
        match &pattern.kind {
            ir::PatternKind::Wildcard | ir::PatternKind::Var(_) => Pat::Wild,
            ir::PatternKind::Binding { pattern, .. } => self.pattern_to_usefulness(pattern, &ty),
            ir::PatternKind::Int(value, ..) => match parse_integer_kind(&ty) {
                Some(kind) => {
                    let encoded = encode_pattern_int(kind, value.to_i128_wrapping());
                    Pat::Ctor(Ctor::Range(encoded, encoded), Vec::new())
                }
                None => Pat::Wild,
            },
            ir::PatternKind::Char(value) => {
                let code = i128::from(u32::from(*value));
                Pat::Ctor(Ctor::Range(code, code), Vec::new())
            }
            ir::PatternKind::Float(value) => {
                Pat::Ctor(Ctor::Literal(format!("{value:?}")), Vec::new())
            }
            ir::PatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                use crate::ast::RangeBound;
                let Some(domain) = match_usefulness::PatternTypes::int_domain(self, &ty) else {
                    return Pat::Wild;
                };
                let (Some(&(domain_lo, _)), Some(&(_, domain_hi))) =
                    (domain.first(), domain.last())
                else {
                    return Pat::Wild;
                };
                let kind = parse_integer_kind(&ty);
                let encode = |bound: &RangeBound| match (bound, kind) {
                    (RangeBound::Int(value), Some(kind)) => {
                        Some(encode_pattern_int(kind, value.to_i128_wrapping()))
                    }
                    (RangeBound::Char(value), None) => Some(i128::from(u32::from(*value))),
                    _ => None,
                };
                let lo = match start {
                    Some(bound) => encode(bound),
                    None => Some(domain_lo),
                };
                let hi = match end {
                    Some(bound) if *inclusive => encode(bound),
                    Some(bound) => encode(bound).and_then(|value| value.checked_sub(1)),
                    None => Some(domain_hi),
                };
                match (lo, hi) {
                    (Some(lo), Some(hi)) if lo <= hi => Pat::Ctor(Ctor::Range(lo, hi), Vec::new()),
                    // An empty range (E1309) matches no value and covers none.
                    (Some(_), Some(_)) => {
                        Pat::Ctor(Ctor::Literal("<empty range>".to_string()), Vec::new())
                    }
                    _ => Pat::Wild,
                }
            }
            ir::PatternKind::String(value) => {
                Pat::Ctor(Ctor::Literal(format!("{value:?}")), Vec::new())
            }
            ir::PatternKind::Bool(value) => Pat::Ctor(Ctor::Bool(*value), Vec::new()),
            ir::PatternKind::Unit => Pat::Ctor(Ctor::Unit, Vec::new()),
            ir::PatternKind::Or { patterns } => Pat::Or(
                patterns
                    .iter()
                    .map(|part| self.pattern_to_usefulness(part, &ty))
                    .collect(),
            ),
            ir::PatternKind::Variant { name, args } => {
                let ctor = if name == TUPLE_INTERNAL_NAME {
                    Ctor::Tuple(args.len())
                } else {
                    let short = split_variant_path(name).map_or(name.as_str(), |(_, v)| v);
                    Ctor::Variant(short.to_string())
                };
                let Some(all) = match_usefulness::PatternTypes::constructors(self, &ty) else {
                    return Pat::Wild;
                };
                if !all.contains(&ctor) {
                    return Pat::Wild;
                }
                let fields = match_usefulness::PatternTypes::field_types(self, &ty, &ctor);
                let sub = args
                    .iter()
                    .zip(fields.iter())
                    .map(|(arg, field_ty)| self.pattern_to_usefulness(arg, field_ty))
                    .collect();
                Pat::Ctor(ctor, sub)
            }
            ir::PatternKind::Struct { fields, .. } => {
                let Some(struct_info) = self.find_struct(&ty) else {
                    return Pat::Wild;
                };
                let ctor = Ctor::Struct(base_type_name(&ty).to_string());
                let field_types = match_usefulness::PatternTypes::field_types(self, &ty, &ctor);
                let sub = struct_info
                    .fields
                    .keys()
                    .zip(field_types.iter())
                    .map(|(field_name, field_ty)| {
                        fields
                            .iter()
                            .find(|field| &field.name == field_name)
                            .map(|field| self.pattern_to_usefulness(&field.pattern, field_ty))
                            .unwrap_or(Pat::Wild)
                    })
                    .collect();
                Pat::Ctor(ctor, sub)
            }
        }
    }

    /// Reports values that no unguarded arm matches, with witness patterns
    /// such as `Some(Blue)` or `(Red, false)`.
    fn report_missing_match_patterns(
        &mut self,
        span: crate::span::Span,
        scrutinee_span: crate::span::Span,
        arms: &[ir::MatchArm],
        ty: &str,
        covered: &[Vec<match_usefulness::Pat>],
    ) {
        let column = vec![ty.to_string()];
        let missing =
            match_usefulness::missing_rows(covered, &column, self, match_usefulness::MAX_WITNESSES);
        if missing.is_empty() {
            return;
        }
        let witnesses = missing
            .iter()
            .map(|row| match_usefulness::render(&row[0], ty, self))
            .collect::<Vec<_>>();
        // A missing value is a "bare variant" when it is a constructor whose
        // payload is unconstrained (`Blue`, `Some(_)`); those keep the
        // variant-oriented message.
        let bare_variants = missing
            .iter()
            .map(|row| match &row[0] {
                match_usefulness::Pat::Ctor(match_usefulness::Ctor::Variant(name), args)
                    if args.iter().all(|arg| *arg == match_usefulness::Pat::Wild) =>
                {
                    Some(name.clone())
                }
                _ => None,
            })
            .collect::<Option<Vec<_>>>();
        let (code, message, help) = if ty == "Bool" {
            (
                "E1246",
                format!(
                    "non-exhaustive bool match; missing: {}",
                    witnesses.join(", ")
                ),
                "add missing `true` or `false` arm, or `_` wildcard",
            )
        } else {
            let code = if ty.starts_with("Option[") {
                "E1247"
            } else if ty.starts_with("Result[") {
                "E1248"
            } else if self.find_enum(ty).is_some() {
                "E1249"
            } else {
                "E1290"
            };
            let message = match &bare_variants {
                Some(names) if code != "E1290" => Self::format_missing_variant_message(names),
                _ => Self::format_missing_patterns_message(&witnesses),
            };
            let help = if code == "E1290" {
                "add arms for the missing patterns, or a `_` wildcard arm"
            } else {
                "add missing variant arms or `_` wildcard"
            };
            (code, message, help)
        };
        let mut diagnostic = Diagnostic::error(code, message, self.file, span).with_help(help);
        let mut arm_patterns = missing
            .iter()
            .map(|row| match_usefulness::render_pattern(&row[0], ty, self))
            .collect::<Vec<_>>();
        // The smallest `Int` has no literal form; one `_` arm covers the rest.
        if arm_patterns
            .iter()
            .any(|pattern| pattern.contains(&i64::MIN.unsigned_abs().to_string()))
        {
            arm_patterns = vec!["_".to_string()];
        }
        if let Some(fix) = self.missing_match_arms_fix(span, scrutinee_span, arms, &arm_patterns) {
            diagnostic = diagnostic.with_fix(fix);
            self.pending_match_arm_fixes.push(span);
        }
        self.diagnostics.push(diagnostic);
    }

    fn format_missing_patterns_message(witnesses: &[String]) -> String {
        let rendered = witnesses
            .iter()
            .map(|witness| format!("`{witness}`"))
            .collect::<Vec<_>>()
            .join(", ");
        if witnesses.len() == 1 {
            format!("non-exhaustive match: missing pattern {rendered}")
        } else {
            format!("non-exhaustive match: missing patterns {rendered}")
        }
    }

    /// A fix that adds one `<witness> => unreachable("...")` arm per missing
    /// pattern before the closing brace of the `match` at `span`. The edit
    /// starts at the end of the last arm so that it can add the comma that
    /// arm lacks. `None` when the source text at `span` is not a `match`
    /// (a desugared `if let`, `while let` or `let ... else`), inside a
    /// `total` function (an arm that panics cannot make it total), or
    /// outside a function.
    fn missing_match_arms_fix(
        &self,
        span: crate::span::Span,
        scrutinee_span: crate::span::Span,
        arms: &[ir::MatchArm],
        witnesses: &[String],
    ) -> Option<SuggestedFix> {
        if witnesses.is_empty() || self.total.is_some() || self.current_function.is_none() {
            return None;
        }
        let source = self.source.as_deref()?;
        if span.start >= span.end
            || span.end > source.len()
            || !source.is_char_boundary(span.start)
            || !source.is_char_boundary(span.end)
        {
            return None;
        }
        let text = &source[span.start..span.end];
        if !text.starts_with("match") || !text.ends_with('}') {
            return None;
        }
        let close = span.end - 1;
        // End of the last arm, or just after the opening brace.
        let after_arms = match arms
            .iter()
            .map(|arm| arm.span.end.max(arm.body.span.end))
            .max()
        {
            Some(end) => end,
            None => {
                let from = scrutinee_span.end.clamp(span.start, close);
                from + source[from..close].find('{')? + 1
            }
        };
        if after_arms > close || !source.is_char_boundary(after_arms) {
            return None;
        }
        let tail = &source[after_arms..close];
        let needs_comma = !arms.is_empty() && !tail.trim_start().starts_with(',');
        let new_arms = witnesses
            .iter()
            .map(|witness| {
                let message = format!("unhandled pattern: {witness}")
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"");
                format!("{witness} => {UNREACHABLE_BUILTIN}(\"{message}\")")
            })
            .collect::<Vec<_>>();

        let close_line_start = source[..close].rfind('\n').map_or(0, |idx| idx + 1);
        let brace_on_own_line =
            close_line_start >= after_arms && source[close_line_start..close].trim().is_empty();
        let mut replacement = String::new();
        let end = if tail.contains('\n') && brace_on_own_line {
            // One arm per line, indented like the last arm.
            let indent = match arms.last() {
                Some(arm) => line_indent(source, arm.span.start),
                None => format!("{}    ", &source[close_line_start..close]),
            };
            if needs_comma {
                replacement.push(',');
            }
            replacement.push_str(&source[after_arms..close_line_start]);
            for arm in &new_arms {
                replacement.push_str(&indent);
                replacement.push_str(arm);
                replacement.push_str(",\n");
            }
            close_line_start
        } else {
            let kept = tail.trim_end();
            if kept.contains("//") {
                // A line comment would swallow the inserted arms.
                return None;
            }
            replacement.push_str(kept);
            if needs_comma {
                replacement.push(',');
            }
            replacement.push(' ');
            replacement.push_str(&new_arms.join(", "));
            replacement.push(' ');
            close
        };
        Some(SuggestedFix {
            message: if new_arms.len() == 1 {
                "add the missing match arm (it calls `unreachable`; replace the call with real handling)"
                    .to_string()
            } else {
                "add the missing match arms (they call `unreachable`; replace the calls with real handling)"
                    .to_string()
            },
            replacement: Some(replacement),
            start: Some(after_arms),
            end: Some(end),
        })
    }

    /// Inserted `unreachable(..)` arms need the `panic` effect, and so does
    /// every caller of their function. For each such function that does not
    /// declare `panic` (and is not `total`, where `panic` cannot help), adds
    /// a fix that declares it to the match diagnostics. The fix lists the
    /// declared effects, the effects the body needs (with its callees), and
    /// `panic`. Other effect-declaration fixes for the same function (E2001,
    /// E2005) become the same edit, so `apply-fixes` applies it once and the
    /// result checks in one run.
    fn add_match_arm_effect_fixes(&mut self) {
        let sites = std::mem::take(&mut self.match_arm_panic_sites);
        if sites.is_empty() {
            return;
        }
        let mut callers = BTreeMap::<String, BTreeSet<String>>::new();
        for (caller, edges) in &self.call_graph {
            for edge in edges {
                callers
                    .entry(edge.callee.clone())
                    .or_default()
                    .insert(caller.clone());
            }
        }
        let mut fixes_by_function = BTreeMap::<String, Option<(String, SuggestedFix)>>::new();
        let roots = sites
            .iter()
            .map(|(function, _, _)| function.clone())
            .collect::<BTreeSet<_>>();
        for root in roots {
            let mut needing = Vec::new();
            let mut visited = BTreeSet::new();
            let mut queue = std::collections::VecDeque::from([root.clone()]);
            while let Some(function) = queue.pop_front() {
                if !visited.insert(function.clone()) || self.is_std_function(&function) {
                    continue;
                }
                let Some(sig) = self.fn_sig_for_key(&function) else {
                    continue;
                };
                let is_total = sig
                    .symbol
                    .and_then(|symbol| self.total_fns.get(&symbol))
                    .is_some_and(|facts| facts.is_total);
                if sig.effects.contains("panic") || is_total {
                    continue;
                }
                needing.push(function.clone());
                if let Some(function_callers) = callers.get(&function) {
                    queue.extend(function_callers.iter().cloned());
                }
            }
            for function in needing {
                if !fixes_by_function.contains_key(&function) {
                    let fix = self.panic_effect_fix(&function);
                    fixes_by_function.insert(function.clone(), fix);
                }
                let Some((file, fix)) = fixes_by_function[&function].clone() else {
                    continue;
                };
                for (site_function, site_file, span) in &sites {
                    if site_function != &root {
                        continue;
                    }
                    for diagnostic in &mut self.diagnostics {
                        let is_site = diagnostic.spans.first().is_some_and(|primary| {
                            &primary.file == site_file
                                && primary.start == span.start
                                && primary.end == span.end
                        }) && MATCH_EXHAUSTIVENESS_CODES
                            .contains(&diagnostic.code.as_str());
                        if is_site && !diagnostic.suggested_fixes.contains(&fix) {
                            diagnostic.suggested_fixes.push(fix.clone());
                            diagnostic.refresh_reasoning();
                        }
                    }
                }
                // Make every other effect-declaration fix for this
                // function the same edit.
                for diagnostic in &mut self.diagnostics {
                    if diagnostic.spans.first().map(|span| &span.file) != Some(&file) {
                        continue;
                    }
                    for other in &mut diagnostic.suggested_fixes {
                        let declares_effects = other
                            .replacement
                            .as_deref()
                            .is_some_and(|text| text.trim_start().starts_with("effects {"));
                        if declares_effects && other.start == fix.start && other.end == fix.end {
                            *other = fix.clone();
                        }
                    }
                }
            }
        }
    }

    /// The fix that declares `panic` on the function `key`, with its file.
    fn panic_effect_fix(&mut self, key: &str) -> Option<(String, SuggestedFix)> {
        let span_info = self.function_spans.get(key)?.clone();
        let source = self.cached_source(&span_info.file)?;
        let name = key.rsplit_once("::").map_or(key, |(_, name)| name);
        let mut required = self
            .fn_sig_for_key(key)
            .map(|sig| sig.effects.clone())
            .unwrap_or_default();
        if let Some(used) = self.effect_usage.get(key) {
            required.extend(used.iter().cloned());
        }
        required.insert("panic".to_string());
        let fix = self.effect_declaration_fix(
            name,
            &source,
            span_info.function_span,
            span_info.body_span,
            &required,
        )?;
        Some((span_info.file.clone(), fix))
    }

    fn format_missing_variant_message(missing: &[String]) -> String {
        if missing.len() == 1 {
            return format!("non-exhaustive match: missing variant `{}`", missing[0]);
        }
        let rendered = missing
            .iter()
            .map(|variant| format!("`{variant}`"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("non-exhaustive match: missing variants {rendered}")
    }

    fn check_no_null_boundary(&mut self) {
        for symbol in &self.program.symbols {
            if symbol.name.eq_ignore_ascii_case("null") {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1253",
                        "null is not a valid language construct; use Option for absence",
                        self.file,
                        symbol.span,
                    )
                    .with_help("replace `null` with `None`/`Some(...)` modeling"),
                );
            }
        }
        for ty in &self.program.types {
            if contains_null_token(&ty.repr) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1253",
                        format!("type '{}' exposes forbidden null semantics", ty.repr),
                        self.file,
                        self.program.span,
                    )
                    .with_help("model absence with Option[T] only"),
                );
            }
        }
    }

    fn record_instantiation(
        &mut self,
        kind: ir::GenericInstantiationKind,
        name: &str,
        symbol: Option<ir::SymbolId>,
        type_args: &[String],
        span: crate::span::Span,
    ) {
        if type_args.is_empty() || type_args.iter().any(|arg| contains_unresolved_type(arg)) {
            return;
        }
        if kind == ir::GenericInstantiationKind::Function {
            self.note_reference_argument(name, type_args);
            // Such a call has an instance for each instance of the function
            // that it is in, which only code generation knows.
            let open = |arg: &String| self.type_mentions_generic(arg, &self.type_params_in_scope);
            if type_args.iter().any(open) {
                return;
            }
        }

        let kind_tag = instantiation_kind_tag(&kind);
        // Functions that share a bare name across modules (a user `first[T]`
        // and std `first[T]`) are distinct instantiations; codegen applies
        // the same rule (`generic_fn_instance_name`).
        let disambiguator = match symbol {
            Some(symbol)
                if kind == ir::GenericInstantiationKind::Function
                    && self
                        .resolution
                        .function_modules
                        .get(name)
                        .is_some_and(|modules| modules.len() > 1) =>
            {
                Some(symbol.0)
            }
            _ => None,
        };
        let key = match disambiguator {
            Some(id) => format!("{}::{}#{}[{}]", kind_tag, name, id, type_args.join(", ")),
            None => format!("{}::{}[{}]", kind_tag, name, type_args.join(", ")),
        };
        let mangled = crate::mangle::instantiation(kind_tag, name, disambiguator, type_args);

        if let Some(existing_key) = self.mangled_keys.get(&mangled) {
            if existing_key != &key {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1255",
                        format!(
                            "generic instantiation mangling collision: '{}' conflicts with '{}'",
                            key, existing_key
                        ),
                        self.file,
                        span,
                    )
                    .with_help("instantiation mangling is injective, so this is a compiler bug; please report it"),
                );
                return;
            }
        } else {
            self.mangled_keys.insert(mangled.clone(), key.clone());
        }

        self.instantiation_seen
            .entry(key)
            .or_insert_with(|| PendingInstantiation {
                kind,
                name: name.to_string(),
                symbol,
                type_args: type_args.to_vec(),
                mangled,
            });
    }

    fn record_instantiation_from_applied_type(&mut self, ty: &str, span: crate::span::Span) {
        let Some(args) = extract_generic_args(ty) else {
            return;
        };
        if args.is_empty() || args.iter().any(|arg| contains_unresolved_type(arg)) {
            return;
        }

        for arg in &args {
            self.record_instantiation_from_applied_type(arg, span);
        }

        let base = base_type_name(ty);
        if base == "Option" || base == "Result" {
            self.record_instantiation(ir::GenericInstantiationKind::Enum, base, None, &args, span);
            return;
        }
        if let Some(info) = self.visible_enum_info(base) {
            if info.generics.len() == args.len() {
                self.record_instantiation(
                    ir::GenericInstantiationKind::Enum,
                    base,
                    Some(info.symbol),
                    &args,
                    span,
                );
            }
            return;
        }
        if let Some(info) = self.visible_struct_info(base) {
            if info.generics.len() == args.len() {
                self.record_instantiation(
                    ir::GenericInstantiationKind::Struct,
                    base,
                    Some(info.symbol),
                    &args,
                    span,
                );
            }
        }
    }

    fn extract_result_error_expected(&self, expected: &str) -> Option<String> {
        self.expected_builtin_payload(expected, "Result", 1)
    }

    /// Type argument `index` of the `base` type (`Option` or `Result`) the
    /// context expects, also inside `Async` (an `async fn` result).
    fn expected_builtin_payload(&self, expected: &str, base: &str, index: usize) -> Option<String> {
        let expected_norm = self.normalize_type(expected);
        if base_type_name(&expected_norm) == base {
            return extract_generic_args(&expected_norm).and_then(|args| args.get(index).cloned());
        }
        if base_type_name(&expected_norm) == "Async" {
            let inner =
                extract_generic_args(&expected_norm).and_then(|args| args.into_iter().next())?;
            if base_type_name(&inner) == base {
                return extract_generic_args(&inner).and_then(|args| args.get(index).cloned());
            }
        }
        None
    }

    /// Whether a value of type `found` turns into the trait object `expected`.
    fn becomes_trait_object(&self, expected: &str, found: &str) -> bool {
        parse_dyn_trait_name(expected).is_some()
            && parse_dyn_trait_name(found).is_none()
            && self.types_compatible(expected, found)
    }

    /// The payload type a `Some`, `Ok` or `Err` value takes: the type the
    /// context expects when the payload is an integer that widens
    /// losslessly into it (`Some(small)` where `Option[Int]` is expected is
    /// an `Option[Int]`) or a value that becomes a trait object, the payload's
    /// own type otherwise.
    fn builtin_constructor_payload_type(&self, expected: Option<&str>, found: &str) -> String {
        if let Some(expected) = expected.filter(|expected| !contains_unresolved_type(expected)) {
            let expected_norm = self.normalize_type(expected);
            let found_norm = self.normalize_type(found);
            if let (Some(expected_kind), Some(found_kind)) = (
                parse_integer_kind(&expected_norm),
                parse_integer_kind(&found_norm),
            ) {
                if integer_conversion_is_lossless(expected_kind, found_kind) {
                    return expected_norm;
                }
            }
            if self.becomes_trait_object(&expected_norm, &found_norm) {
                return expected_norm;
            }
        }
        found.to_string()
    }

    /// The generic bindings an expected type fixes for a constructor of
    /// `enum_name` (`T = Int` for `Some(x)` where `Option[Int]` is
    /// expected), on top of `explicit`. `None` when there is no generic
    /// parameter, no expected type of this enum, or the expected type
    /// conflicts with `explicit`.
    fn enum_constructor_contextual_bindings(
        &self,
        enum_name: &str,
        generic_params: &[String],
        generic_set: &BTreeSet<String>,
        explicit: &BTreeMap<String, String>,
        expected_ty: Option<&str>,
    ) -> Option<BTreeMap<String, String>> {
        if generic_params.is_empty() {
            return None;
        }
        let expected_norm = self.normalize_type(expected_ty?);
        if base_type_name(&expected_norm) != enum_name {
            return None;
        }
        let template_norm =
            self.normalize_type(&format!("{}[{}]", enum_name, generic_params.join(", ")));
        let mut bindings = explicit.clone();
        if !infer_generic_bindings(&template_norm, &expected_norm, generic_set, &mut bindings) {
            return None;
        }
        Some(bindings)
    }

    fn extract_expected_enum_name(&self, expected: &str) -> Option<String> {
        let normalized = self.normalize_type(expected);
        let base = base_type_name(&normalized);
        if self.visible_enum_info(base).is_some() {
            return Some(Self::unqualified_name(base).to_string());
        }
        None
    }

    /// `expr?` on `Option[T]`: has type `T` and returns `None` from the
    /// enclosing function or closure, which must return `Option[_]`.
    fn check_option_try(
        &mut self,
        ty: &str,
        ty_norm: &str,
        inner: &ir::Expr,
        expr: &ir::Expr,
        ctx: &ExprContext,
    ) -> String {
        let args = extract_generic_args(ty_norm).unwrap_or_default();
        let [value_ty] = args.as_slice() else {
            self.diagnostics.push(Diagnostic::error(
                "E1260",
                format!("`?` expects Option[T], found '{}'", ty),
                self.file,
                inner.span,
            ));
            return "<?>".to_string();
        };
        let Some(function_ret) = ctx
            .fn_ret
            .clone()
            .or_else(|| self.current_function_ret_type.clone())
        else {
            self.diagnostics.push(Diagnostic::error(
                "E1261",
                "`?` cannot be used outside of a function body",
                self.file,
                expr.span,
            ));
            return "<?>".to_string();
        };
        let function_ret_norm = self.normalize_type(&function_ret);
        if base_type_name(&function_ret_norm) != "Option" {
            let help = if base_type_name(&function_ret_norm) == "Result" {
                "convert the Option first, for example `value.ok_or(err)?`"
            } else {
                "change the return type to Option[T] or handle None explicitly"
            };
            self.diagnostics.push(
                Diagnostic::error(
                    "E1261",
                    format!(
                        "`?` on Option requires enclosing function return type Option[_], found '{}'",
                        function_ret
                    ),
                    self.file,
                    expr.span,
                )
                .with_help(help),
            );
            return "<?>".to_string();
        }
        value_ty.clone()
    }

    /// `let Point { x, y } = value;` binds `value` to a temporary named
    /// after the struct (`__struct_let_0__Point`); the value must have that
    /// struct type.
    fn check_struct_let_pattern(&mut self, binding: &str, value_ty: &str, span: crate::span::Span) {
        let Some(rest) = binding.strip_prefix(crate::parser::STRUCT_LET_TMP_PREFIX) else {
            return;
        };
        let Some((_, struct_name)) = rest.split_once("__") else {
            return;
        };
        if contains_unresolved_type(value_ty) {
            return;
        }
        let normalized = self.normalize_type(value_ty);
        let actual = Self::unqualified_name(base_type_name(&normalized));
        if actual != Self::unqualified_name(struct_name) {
            self.diagnostics.push(Diagnostic::error(
                "E1245",
                format!(
                    "struct pattern '{}' not valid for type '{}'",
                    struct_name, value_ty
                ),
                self.file,
                span,
            ));
        }
    }

    /// Name of a struct for diagnostics: the payload struct of a
    /// struct-like variant (`Shape__Move`) is shown as `Shape::Move`.
    fn user_struct_name(&self, name: &str) -> String {
        let base = base_type_name(name);
        if let Some((enum_name, variant)) = base.rsplit_once("__") {
            let is_payload = self.find_enum(enum_name).is_some_and(|info| {
                info.variants.get(variant).is_some_and(|payload| {
                    payload
                        .and_then(|id| self.types.get(&id))
                        .is_some_and(|ty| base_type_name(ty) == base)
                })
            });
            if is_payload {
                return format!("{enum_name}::{variant}");
            }
        }
        name.to_string()
    }

    fn synthetic_expr(&mut self, kind: ir::ExprKind, span: crate::span::Span) -> ir::Expr {
        ir::Expr {
            node: self.synthetic_node(),
            kind,
            span,
        }
    }

    /// `alias.name(args)`: a call of the std module function `name`.
    fn synthetic_module_call(
        &mut self,
        alias: &str,
        name: &str,
        args: Vec<ir::Expr>,
        span: crate::span::Span,
    ) -> ir::Expr {
        let module = self.synthetic_expr(ir::ExprKind::Var(alias.to_string()), span);
        let callee = self.synthetic_expr(
            ir::ExprKind::FieldAccess {
                base: Box::new(module),
                field: name.to_string(),
            },
            span,
        );
        self.synthetic_expr(
            ir::ExprKind::Call {
                callee: Box::new(callee),
                args,
                arg_names: Vec::new(),
                type_args: Vec::new(),
                symbol: None,
            },
            span,
        )
    }

    /// Reports E1304 unless `module` is imported; `what` names the syntax.
    fn require_std_module_for(
        &mut self,
        module: &str,
        what: &str,
        span: crate::span::Span,
    ) -> bool {
        if self.module_is_imported_in_current_scope(module) {
            return true;
        }
        let diagnostic = Diagnostic::error(
            "E1304",
            format!("{what} requires `import {module};`"),
            self.file,
            span,
        )
        .with_help(format!("add `import {module};` at the top of the file"));
        let diagnostic = self.with_missing_import_fix(diagnostic, module);
        self.diagnostics.push(diagnostic);
        false
    }

    /// `base[index]`: indexes a `Vec`, `Map`, `String` (one character) or
    /// `Bytes` (one byte), panicking with `index_out_of_bounds` when the
    /// element does not exist. It is checked (and later lowered) as
    /// `match vec.get(base, index) { Some(v) => v, None => panic }` and the
    /// like; `get`-style functions return the `Option` instead.
    #[allow(clippy::too_many_arguments)]
    fn check_index_expr(
        &mut self,
        expr: &ir::Expr,
        args: &[ir::Expr],
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        let [base, index] = args else {
            return "<?>".to_string();
        };
        let before = self.diagnostics.len();
        let base_ty =
            self.check_through_reference(base, locals, allowed_effects, ctx, contract_mode);
        if self.diagnostics.len() > before || contains_unresolved_type(&base_ty) {
            self.check_expr(index, locals, allowed_effects, ctx, contract_mode);
            return "<?>".to_string();
        }
        let normalized = self.normalize_type(&base_ty);
        if matches!(base_type_name(&normalized), "Vec" | "String" | "Bytes") {
            if let Some(lookup) = self.slice_lookup(
                expr,
                base,
                index,
                &normalized,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
            ) {
                return match lookup {
                    Some(lookup) => self.finish_index_lookup(
                        expr,
                        lookup,
                        "Option",
                        locals,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        expected_ty,
                    ),
                    None => "<?>".to_string(),
                };
            }
        }
        let (module, function, result_kind, label) = match base_type_name(&normalized) {
            "Vec" => ("std.vec", "get", "Option", "a Vec"),
            "Map" => ("std.map", "get", "Option", "a Map"),
            "String" => ("std.string", "char_at", "Option", "a String"),
            "Bytes" => ("std.bytes", "byte_at", "Result", "Bytes"),
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1304",
                        format!("type '{}' cannot be indexed", base_ty),
                        self.file,
                        expr.span,
                    )
                    .with_help("indexing works on Vec, Map, String and Bytes values"),
                );
                self.check_expr(index, locals, allowed_effects, ctx, contract_mode);
                return "<?>".to_string();
            }
        };
        if !self.require_std_module_for(module, &format!("indexing {label}"), expr.span) {
            self.check_expr(index, locals, allowed_effects, ctx, contract_mode);
            return "<?>".to_string();
        }
        if module == "std.vec" {
            self.vec_elements.insert(expr.node);
        }
        let alias = module.rsplit('.').next().unwrap_or(module);
        let lookup = self.synthetic_module_call(
            alias,
            function,
            vec![base.clone(), index.clone()],
            expr.span,
        );
        self.finish_index_lookup(
            expr,
            lookup,
            result_kind,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
            expected_ty,
        )
    }

    /// `match lookup { Some(v) | Ok(v) => v, None | Err(_) => panic }`
    /// for an index or slice, checked and recorded as the rewrite of `expr`.
    #[allow(clippy::too_many_arguments)]
    fn finish_index_lookup(
        &mut self,
        expr: &ir::Expr,
        lookup: ir::Expr,
        result_kind: &str,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        let span = expr.span;
        let (found, missing) = if result_kind == "Option" {
            ("Some", "None")
        } else {
            ("Ok", "Err")
        };
        let value_name = crate::ast::INDEX_VALUE_BINDING.to_string();
        let found_pattern = ir::Pattern {
            node: self.synthetic_node(),
            kind: ir::PatternKind::Variant {
                name: found.to_string(),
                args: vec![ir::Pattern {
                    node: self.synthetic_node(),
                    kind: ir::PatternKind::Var(value_name.clone()),
                    span,
                }],
            },
            span,
        };
        let missing_pattern = ir::Pattern {
            node: self.synthetic_node(),
            kind: if result_kind == "Option" {
                ir::PatternKind::Variant {
                    name: missing.to_string(),
                    args: Vec::new(),
                }
            } else {
                ir::PatternKind::Variant {
                    name: missing.to_string(),
                    args: vec![ir::Pattern {
                        node: self.synthetic_node(),
                        kind: ir::PatternKind::Wildcard,
                        span,
                    }],
                }
            },
            span,
        };
        let value = self.synthetic_expr(ir::ExprKind::Var(value_name), span);
        let panic_callee = self.synthetic_expr(
            ir::ExprKind::Var(crate::ast::INDEX_PANIC_BUILTIN.to_string()),
            span,
        );
        let panic = self.synthetic_expr(
            ir::ExprKind::Call {
                callee: Box::new(panic_callee),
                args: Vec::new(),
                arg_names: Vec::new(),
                type_args: Vec::new(),
                symbol: None,
            },
            span,
        );
        let rewritten = ir::Expr {
            node: expr.node,
            kind: ir::ExprKind::Match {
                expr: Box::new(lookup),
                arms: vec![
                    ir::MatchArm {
                        pattern: found_pattern,
                        guard: None,
                        body: value,
                        span,
                    },
                    ir::MatchArm {
                        pattern: missing_pattern,
                        guard: None,
                        body: panic,
                        span,
                    },
                ],
            },
            span,
        };
        let ty = self.check_expr_with_expected(
            &rewritten,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
            expected_ty,
        );
        self.expr_rewrites.insert(expr.node, rewritten);
        ty
    }

    /// The `std.range` slice call for `base[range]` (`Vec`, `String`,
    /// `Bytes`): `None` when `index` is not a range; `Some(None)` after a
    /// reported error. Range syntax gives explicit bounds
    /// (`range.slice_vec(v, start, end, inclusive)`), a `Range` value uses
    /// `range.slice_vec_by(v, r)`.
    #[allow(clippy::too_many_arguments)]
    fn slice_lookup(
        &mut self,
        expr: &ir::Expr,
        base: &ir::Expr,
        index: &ir::Expr,
        base_ty: &str,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> Option<Option<ir::Expr>> {
        use crate::ast::{
            RANGE_BUILTIN, RANGE_FROM_BUILTIN, RANGE_FULL_BUILTIN, RANGE_INCLUSIVE_BUILTIN,
            RANGE_TO_BUILTIN, RANGE_TO_INCLUSIVE_BUILTIN,
        };
        let suffix = match base_type_name(base_ty) {
            "Vec" => "vec",
            "String" => "string",
            _ => "bytes",
        };
        let span = expr.span;
        let syntax = match &index.kind {
            ir::ExprKind::Call { callee, args, .. } => match &callee.kind {
                ir::ExprKind::Var(name) => match (name.as_str(), args.as_slice()) {
                    (RANGE_BUILTIN, [lo, hi]) => Some((Some(lo), Some(hi), false)),
                    (RANGE_INCLUSIVE_BUILTIN, [lo, hi]) => Some((Some(lo), Some(hi), true)),
                    (RANGE_FROM_BUILTIN, [lo]) => Some((Some(lo), None, false)),
                    (RANGE_TO_BUILTIN, [hi]) => Some((None, Some(hi), false)),
                    (RANGE_TO_INCLUSIVE_BUILTIN, [hi]) => Some((None, Some(hi), true)),
                    (RANGE_FULL_BUILTIN, []) => Some((None, None, false)),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        };
        let by_value = if syntax.is_none() {
            let before = self.diagnostics.len();
            let index_ty = self.check_expr(index, locals, allowed_effects, ctx, contract_mode);
            if self.diagnostics.len() > before {
                return Some(None);
            }
            if base_type_name(&self.normalize_type(&index_ty)) != "Range" {
                return None;
            }
            true
        } else {
            false
        };
        if !self.require_std_module_for("std.range", "slicing with a range", span) {
            if let Some((lo, hi, _)) = syntax {
                for bound in [lo, hi].into_iter().flatten() {
                    self.check_expr(bound, locals, allowed_effects, ctx, contract_mode);
                }
            }
            return Some(None);
        }
        if by_value {
            return Some(Some(self.synthetic_module_call(
                "range",
                &format!("slice_{suffix}_by"),
                vec![base.clone(), index.clone()],
                span,
            )));
        }
        let (lo, hi, inclusive) = syntax?;
        let start = match lo {
            Some(lo) => lo.clone(),
            None => self.synthetic_expr(ir::ExprKind::Int(0, None), span),
        };
        let end = match hi {
            Some(hi) => {
                let some = self.synthetic_expr(ir::ExprKind::Var("Some".to_string()), span);
                self.synthetic_expr(
                    ir::ExprKind::Call {
                        callee: Box::new(some),
                        args: vec![hi.clone()],
                        arg_names: Vec::new(),
                        type_args: Vec::new(),
                        symbol: None,
                    },
                    span,
                )
            }
            None => self.synthetic_expr(ir::ExprKind::Var("None".to_string()), span),
        };
        let inclusive = self.synthetic_expr(ir::ExprKind::Bool(inclusive), span);
        Some(Some(self.synthetic_module_call(
            "range",
            &format!("slice_{suffix}"),
            vec![base.clone(), start, end, inclusive],
            span,
        )))
    }

    /// `a..b` / `a..=b` as a value: `range.new_range(a, b, inclusive)`, a
    /// `Range[T]` of an integer or `Char` type.
    #[allow(clippy::too_many_arguments)]
    fn check_range_value(
        &mut self,
        expr: &ir::Expr,
        args: &[ir::Expr],
        inclusive: bool,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> String {
        let [lo, hi] = args else {
            return "<?>".to_string();
        };
        if !self.require_std_module_for("std.range", "a range value", expr.span) {
            self.check_expr(lo, locals, allowed_effects, ctx, contract_mode);
            self.check_expr(hi, locals, allowed_effects, ctx, contract_mode);
            return "<?>".to_string();
        }
        let before = self.diagnostics.len();
        let lo_ty = self.check_expr(lo, locals, allowed_effects, ctx, contract_mode);
        if self.diagnostics.len() > before {
            self.check_expr(hi, locals, allowed_effects, ctx, contract_mode);
            return "<?>".to_string();
        }
        if !contains_unresolved_type(&lo_ty) {
            let normalized = self.normalize_type(&lo_ty);
            if parse_integer_kind(&normalized).is_none() && normalized != "Char" {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1311",
                        format!("range bounds must be integers or chars, found '{lo_ty}'"),
                        self.file,
                        expr.span,
                    )
                    .with_help("ranges count integer or char values"),
                );
                return "<?>".to_string();
            }
        }
        let inclusive_flag = self.synthetic_expr(ir::ExprKind::Bool(inclusive), expr.span);
        let call = self.synthetic_module_call(
            "range",
            "new_range",
            vec![lo.clone(), hi.clone(), inclusive_flag],
            expr.span,
        );
        let rewritten = ir::Expr {
            node: expr.node,
            ..call
        };
        let ty = self.check_expr(&rewritten, locals, allowed_effects, ctx, contract_mode);
        self.expr_rewrites.insert(expr.node, rewritten);
        ty
    }

    /// `[a, b, c]`: a `Vec` built as `vec.push(vec.push(vec.vec_of(a), b), c)`;
    /// `[]` is `vec.new_vec()` and needs a known element type.
    #[allow(clippy::too_many_arguments)]
    fn check_vec_literal(
        &mut self,
        expr: &ir::Expr,
        args: &[ir::Expr],
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        if !self.require_std_module_for("std.vec", "a list literal", expr.span) {
            for arg in args {
                self.check_expr(arg, locals, allowed_effects, ctx, contract_mode);
            }
            return "<?>".to_string();
        }
        let span = expr.span;
        let mut built = match args.first() {
            None => self.synthetic_module_call("vec", "new_vec", Vec::new(), span),
            Some(first) => self.synthetic_module_call("vec", "vec_of", vec![first.clone()], span),
        };
        for arg in args.iter().skip(1) {
            built = self.synthetic_module_call("vec", "push", vec![built, arg.clone()], span);
        }
        built.node = expr.node;
        let ty = self.check_expr_with_expected(
            &built,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
            expected_ty,
        );
        self.expr_rewrites.insert(expr.node, built);
        ty
    }

    /// `value.method(args)` with no inherent or trait method: the std
    /// function `method` of the receiver type's module, with the receiver as
    /// its first argument (`v.len()` is `vec.len(v)`).
    #[allow(clippy::too_many_arguments)]
    fn check_std_method_call(
        &mut self,
        base: &ir::Expr,
        field: &str,
        args: &[ir::Expr],
        receiver_ty: &str,
        call_expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> Option<String> {
        let module = match base_type_name(receiver_ty) {
            "Vec" => "std.vec",
            "Map" => "std.map",
            "Set" => "std.set",
            "String" => "std.string",
            "Bytes" => "std.bytes",
            "Deque" => "std.deque",
            _ => return None,
        };
        if !self.module_is_imported_in_current_scope(module) {
            return None;
        }
        let alias = module.rsplit('.').next().unwrap_or(module);
        // `v.len()` also finds module-prefixed names such as `vec_len`.
        let prefixed = format!("{alias}_{field}");
        let function = [field, prefixed.as_str()]
            .into_iter()
            .find(|name| {
                self.module_functions
                    .contains_key(&(module.to_string(), name.to_string()))
            })?
            .to_string();
        let field = function.as_str();
        let mut call_args = Vec::with_capacity(args.len() + 1);
        call_args.push(base.clone());
        call_args.extend(args.iter().cloned());
        let mut rewritten = self.synthetic_module_call(alias, field, call_args, call_expr.span);
        rewritten.node = call_expr.node;
        let ty = self.check_expr_with_expected(
            &rewritten,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
            expected_ty,
        );
        self.expr_rewrites.insert(call_expr.node, rewritten);
        Some(ty)
    }

    /// `operand as Target`: a conversion between numeric types that keeps
    /// every value exactly (integer widening, integer to a float wide
    /// enough, `Float32` to `Float64`). Others need a conversion method.
    #[allow(clippy::too_many_arguments)]
    fn check_cast(
        &mut self,
        expr: &ir::Expr,
        args: &[ir::Expr],
        target: &str,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> String {
        let [operand] = args else {
            return "<?>".to_string();
        };
        let source = self.check_expr(operand, locals, allowed_effects, ctx, contract_mode);
        // The target is a written type: `x as Int[Bool]` is E1250 like the
        // same type in an annotation (#511). The parser puts the target's
        // span on the callee.
        if extract_generic_args(target).is_some() {
            let errors_before = self.error_count();
            let target_span = match &expr.kind {
                ir::ExprKind::Call { callee, .. } => callee.span,
                _ => expr.span,
            };
            self.check_written_type(target, target_span);
            if self.error_count() > errors_before {
                return "<?>".to_string();
            }
        }
        if contains_unresolved_type(&source) {
            return target.to_string();
        }
        let source_norm = self.normalize_type(&source);
        let target_norm = self.normalize_type(target);
        let (Some(from), Some(to)) = (numeric_kind(&source_norm), numeric_kind(&target_norm))
        else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1305",
                    format!(
                        "`as` converts between numeric types only, found '{}' as '{}'",
                        source, target
                    ),
                    self.file,
                    expr.span,
                )
                .with_help("use a conversion function for other types"),
            );
            return target.to_string();
        };
        if !from.converts_exactly_to(to) {
            let suffix = numeric_method_suffix(&target_norm).unwrap_or("int");
            let help = if to.is_float() {
                format!("use `.to_{suffix}()` to round to the nearest `{target}`")
            } else {
                format!(
                    "use `.checked_to_{suffix}()` (Option), `.saturating_to_{suffix}()` or `.wrapping_to_{suffix}()`"
                )
            };
            self.diagnostics.push(
                Diagnostic::error(
                    "E1305",
                    format!(
                        "cannot convert '{}' to '{}' with `as`: some values would change",
                        source, target
                    ),
                    self.file,
                    expr.span,
                )
                .with_help(help),
            );
        }
        target_norm
    }

    /// Numeric conversion methods: `x.checked_to_u8()` (`Option[UInt8]`),
    /// `x.saturating_to_i32()`, `x.wrapping_to_u16()`, `x.to_f64()`. They
    /// are recorded as `$convert:<mode>:<Target>(x)` for codegen.
    fn check_numeric_conversion_method(
        &mut self,
        base: &ir::Expr,
        field: &str,
        args: &[ir::Expr],
        receiver_ty: &str,
        call_expr: &ir::Expr,
    ) -> Option<String> {
        let from = numeric_kind(receiver_ty)?;
        let (mode, suffix) = if let Some(suffix) = field.strip_prefix("to_") {
            ("round", suffix)
        } else {
            let (mode, suffix) = field.split_once("_to_")?;
            (mode, suffix)
        };
        let target = numeric_type_for_suffix(suffix)?;
        let to = numeric_kind(target)?;
        if !matches!(mode, "round" | "checked" | "saturating" | "wrapping") {
            return None;
        }
        let problem = match mode {
            "round" if !to.is_float() => Some(
                "`to_<int>` does not exist; use `checked_to_`, `saturating_to_` or `wrapping_to_`",
            ),
            "checked" | "saturating" if to.is_float() => {
                Some("float targets use `to_f32()` / `to_f64()`")
            }
            "wrapping" if to.is_float() || from.is_float() => {
                Some("`wrapping_to_` converts between integer types")
            }
            _ => None,
        };
        if let Some(problem) = problem {
            self.diagnostics.push(Diagnostic::error(
                "E1305",
                format!(
                    "conversion method '{}' is not available on '{}': {}",
                    field, receiver_ty, problem
                ),
                self.file,
                call_expr.span,
            ));
            return Some("<?>".to_string());
        }
        if !args.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "E1213",
                format!("conversion method '{}' takes no arguments", field),
                self.file,
                call_expr.span,
            ));
            return Some("<?>".to_string());
        }
        let callee = self.synthetic_expr(
            ir::ExprKind::Var(format!(
                "{}{}:{}",
                crate::ast::CONVERT_BUILTIN_PREFIX,
                mode,
                target
            )),
            call_expr.span,
        );
        self.expr_rewrites.insert(
            call_expr.node,
            ir::Expr {
                node: call_expr.node,
                kind: ir::ExprKind::Call {
                    callee: Box::new(callee),
                    args: vec![base.clone()],
                    arg_names: Vec::new(),
                    type_args: Vec::new(),
                    symbol: None,
                },
                span: call_expr.span,
            },
        );
        Some(if mode == "checked" {
            format!("Option[{target}]")
        } else {
            target.to_string()
        })
    }

    /// Explicit integer arithmetic methods: `x.wrapping_add(y)`,
    /// `x.checked_mul(y)` (`Option[T]`), `x.saturating_sub(y)`,
    /// `x.wrapping_neg()`, ... The operand has the receiver's type. They are
    /// recorded as `$arith:<method>:<T>(x[, y])` for codegen. Misuse (a
    /// non-integer receiver, an operation the mode does not offer, an operand
    /// of another type) is E1321.
    #[allow(clippy::too_many_arguments)]
    fn check_integer_arithmetic_method(
        &mut self,
        base: &ir::Expr,
        field: &str,
        args: &[ir::Expr],
        receiver_ty: &str,
        call_expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> Option<String> {
        let (mode, op) = field.split_once('_')?;
        if !matches!(mode, "wrapping" | "checked" | "saturating")
            || !matches!(op, "add" | "sub" | "mul" | "div" | "rem" | "neg")
        {
            return None;
        }
        let receiver = self.normalize_type(receiver_ty);
        let kind = numeric_kind(&receiver)?;
        let signed = matches!(kind, NumericKind::Integer { signed: true, .. });
        // Errors still give the method's result type so they do not cascade.
        let result_ty = if mode == "checked" {
            format!("Option[{receiver}]")
        } else {
            receiver.clone()
        };
        let problem = if kind.is_float() {
            Some(format!(
                "'{field}' is an integer method; '{receiver_ty}' is a float type and its arithmetic does not overflow"
            ))
        } else {
            match (mode, op) {
                ("wrapping", "div" | "rem") | ("saturating", "div" | "rem") => Some(format!(
                    "'{mode}_{op}' does not exist; use 'checked_{op}' (Option) or the '{}' operator",
                    if op == "div" { "/" } else { "%" }
                )),
                ("saturating", "neg") if !signed => Some(format!(
                    "'saturating_neg' needs a signed type, found '{receiver_ty}'"
                )),
                _ => None,
            }
        };
        if let Some(problem) = problem {
            self.diagnostics.push(Diagnostic::error(
                "E1321",
                format!("invalid integer arithmetic method call: {problem}"),
                self.file,
                call_expr.span,
            ));
            return Some(result_ty);
        }
        let arity = if op == "neg" { 0 } else { 1 };
        if args.len() != arity {
            self.diagnostics.push(Diagnostic::error(
                "E1213",
                format!(
                    "integer arithmetic method '{field}' takes {arity} argument{}, found {}",
                    if arity == 1 { "" } else { "s" },
                    args.len()
                ),
                self.file,
                call_expr.span,
            ));
            return Some(result_ty);
        }
        if let Some(arg) = args.first() {
            let arg_ty = self.check_expr_with_expected(
                arg,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                Some(&receiver),
            );
            let arg_norm = self.normalize_type(&arg_ty);
            let same_kind = match (parse_integer_kind(&arg_norm), parse_integer_kind(&receiver)) {
                (Some(a), Some(b)) => integer_kinds_match_exact(a, b),
                _ => false,
            };
            if !contains_unresolved_type(&arg_norm) && !same_kind {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1321",
                        format!(
                            "invalid integer arithmetic method call: '{field}' on '{receiver_ty}' needs a '{receiver_ty}' operand, found '{arg_ty}'"
                        ),
                        self.file,
                        arg.span,
                    )
                    .with_help(format!(
                        "convert the operand to '{receiver}' first: `as {receiver}` widens losslessly, `.checked_to_{}()` narrows",
                        numeric_method_suffix(&receiver).unwrap_or("int")
                    )),
                );
                return Some(result_ty);
            }
        }
        let callee = self.synthetic_expr(
            ir::ExprKind::Var(format!(
                "{}{field}:{receiver}",
                crate::ast::ARITH_BUILTIN_PREFIX
            )),
            call_expr.span,
        );
        let mut call_args = vec![base.clone()];
        call_args.extend(args.iter().cloned());
        self.expr_rewrites.insert(
            call_expr.node,
            ir::Expr {
                node: call_expr.node,
                kind: ir::ExprKind::Call {
                    callee: Box::new(callee),
                    args: call_args,
                    arg_names: Vec::new(),
                    type_args: Vec::new(),
                    symbol: None,
                },
                span: call_expr.span,
            },
        );
        Some(result_ty)
    }

    /// `lo..=hi`, `lo..hi`, `lo..`, `..=hi`: integer bounds for an integer
    /// scrutinee (each within its range), char bounds for `Char`, and a
    /// range that contains at least one value (E1309).
    fn check_range_pattern(
        &mut self,
        start: Option<&crate::ast::RangeBound>,
        end: Option<&crate::ast::RangeBound>,
        inclusive: bool,
        span: crate::span::Span,
        scrutinee_ty: &str,
        normalized_scrutinee_ty: &str,
    ) {
        use crate::ast::RangeBound;
        let is_char = normalized_scrutinee_ty == "Char";
        let is_int = parse_integer_kind(normalized_scrutinee_ty).is_some();
        let mut ok = true;
        for bound in [start, end].into_iter().flatten() {
            match bound {
                RangeBound::Int(value) if is_int => {
                    ok &= self.validate_integer_literal_range(
                        integer_pattern_literal_value(*value),
                        normalized_scrutinee_ty,
                        span,
                        "E1234",
                        &format!("range pattern bound '{value}'"),
                    );
                }
                RangeBound::Char(_) if is_char => {}
                RangeBound::Int(_) => {
                    self.diagnostics.push(Diagnostic::error(
                        "E1234",
                        format!(
                            "integer range pattern requires integer scrutinee, found '{}'",
                            scrutinee_ty
                        ),
                        self.file,
                        span,
                    ));
                    return;
                }
                RangeBound::Char(_) => {
                    self.diagnostics.push(Diagnostic::error(
                        "E1245",
                        format!(
                            "char range pattern requires Char scrutinee, found '{}'",
                            scrutinee_ty
                        ),
                        self.file,
                        span,
                    ));
                    return;
                }
            }
        }
        let as_number = |bound: &RangeBound| match bound {
            RangeBound::Int(value) => *value,
            RangeBound::Char(value) => {
                crate::ast::IntPatternValue::new(false, u128::from(u32::from(*value)))
            }
        };
        if let (true, Some(lo), Some(hi)) = (ok, start, end) {
            let (lo, hi) = (as_number(lo), as_number(hi));
            let empty = if inclusive { lo > hi } else { lo >= hi };
            if empty {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1309",
                        format!(
                            "range pattern `{}` matches no value",
                            crate::ast::render_range_pattern(start, end, inclusive)
                        ),
                        self.file,
                        span,
                    )
                    .with_help("write the lower bound first; `a..b` excludes `b`"),
                );
            }
        }
    }

    /// A type with no holes whose type variables, if any, are generic
    /// parameters of the function being checked (fixed inside its body).
    fn is_fixed_type(&self, ty: &str) -> bool {
        fn symbolic_names_fixed(ty: &str, fixed: &BTreeSet<String>) -> bool {
            if is_symbolic_generic_name(ty) {
                return fixed.contains(ty);
            }
            extract_generic_args(ty)
                .map(|args| args.iter().all(|arg| symbolic_names_fixed(arg, fixed)))
                .unwrap_or(true)
        }
        !contains_unresolved_type(ty) && symbolic_names_fixed(ty, &self.current_function_generics)
    }

    fn is_placeholder(&self, callee: Option<ir::SymbolId>, param: &str) -> bool {
        let functions = self.program.items.iter().flat_map(|item| match item {
            ir::Item::Function(func) => std::slice::from_ref(func),
            ir::Item::Impl(def) => def.methods.as_slice(),
            _ => &[],
        });
        functions
            .filter(|func| Some(func.symbol) == callee)
            .any(|func| crate::type_params::is_placeholder(func, param, &self.types))
    }

    /// The help for a call of `callee` whose type arguments nothing fixes.
    fn type_arguments_help(
        &self,
        callee: &str,
        generics: &[String],
        known: &BTreeMap<String, String>,
        has_no_args: bool,
    ) -> String {
        let call = Self::call_with_type_arguments(callee, generics, known, has_no_args);
        format!(
            "write the type arguments, for example `{call}`, or bind the value with a type annotation"
        )
    }

    fn call_with_type_arguments(
        callee: &str,
        generics: &[String],
        known: &BTreeMap<String, String>,
        has_no_args: bool,
    ) -> String {
        let types = generics
            .iter()
            .map(|generic| match known.get(generic) {
                Some(ty) if !contains_unresolved_type(ty) => ty.as_str(),
                _ => "Int",
            })
            .collect::<Vec<_>>()
            .join(", ");
        let args = if has_no_args { "()" } else { "(..)" };
        // A method is called on a value: `.make::[Int](..)`.
        let callee = match callee.rsplit_once("::") {
            Some((_, method)) => format!(".{method}"),
            None => callee.to_string(),
        };
        format!("{callee}::[{types}]{args}")
    }

    /// Bindings from explicit type arguments (`f::[Int, Bool](..)`) for the
    /// callee's `generics`, in order. E1312 when the count does not match.
    fn explicit_type_args(
        &mut self,
        call: &ir::Expr,
        generics: &[String],
        callee: &str,
    ) -> BTreeMap<String, String> {
        let ir::ExprKind::Call { type_args, .. } = &call.kind else {
            return BTreeMap::new();
        };
        if type_args.is_empty() {
            return BTreeMap::new();
        }
        if type_args.len() != generics.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1312",
                    format!(
                        "'{}' takes {} type argument(s), found {}",
                        callee,
                        generics.len(),
                        type_args.len()
                    ),
                    self.file,
                    call.span,
                )
                .with_help(if generics.is_empty() {
                    "remove `::[..]`: this callee is not generic".to_string()
                } else {
                    format!(
                        "give one type per generic parameter: [{}]",
                        generics.join(", ")
                    )
                }),
            );
            return BTreeMap::new();
        }
        let mut bindings = BTreeMap::new();
        for (generic, id) in generics.iter().zip(type_args) {
            let ty = self
                .types
                .get(id)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            // The types in an inherited method are those of its `impl`.
            if self.inherited_from.is_none() {
                self.check_written_type(&ty, call.span);
                self.refuse_reference_argument(&ty, call.span);
            }
            bindings.insert(generic.clone(), self.normalize_type(&ty));
        }
        bindings
    }

    /// `Meters(5)` for `struct Meters(Int);` (fields `0`, `1`, ...), checked
    /// and recorded as the struct literal `Meters { 0: 5 }`. A unit struct
    /// is written without parentheses.
    #[allow(clippy::too_many_arguments)]
    fn check_tuple_struct_ctor(
        &mut self,
        expr: &ir::Expr,
        name: &str,
        shape: crate::ast::StructShape,
        args: &[ir::Expr],
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        let field_count = self
            .visible_struct_info(name)
            .map(|info| info.fields.len())
            .unwrap_or(0);
        if shape == crate::ast::StructShape::Unit || args.len() != field_count {
            self.diagnostics.push(Diagnostic::error(
                "E1213",
                if shape == crate::ast::StructShape::Unit {
                    format!("unit struct '{name}' is a value: write `{name}` without parentheses")
                } else {
                    format!(
                        "tuple struct '{}' takes {} field(s), got {}",
                        name,
                        field_count,
                        args.len()
                    )
                },
                self.file,
                expr.span,
            ));
            for arg in args {
                self.check_expr(arg, locals, allowed_effects, ctx, contract_mode);
            }
            return name.to_string();
        }
        let init = ir::Expr {
            node: expr.node,
            kind: ir::ExprKind::StructInit {
                name: name.to_string(),
                fields: args
                    .iter()
                    .enumerate()
                    .map(|(idx, arg)| (idx.to_string(), arg.clone(), arg.span))
                    .collect(),
            },
            span: expr.span,
        };
        let ty = self.check_expr_with_expected(
            &init,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
            expected_ty,
        );
        self.expr_rewrites.insert(expr.node, init);
        ty
    }

    /// `Meters(x)` / `Origin` patterns for tuple and unit structs, as the
    /// struct patterns `Meters { 0: x }` / `Origin {}`; `Err((expected,
    /// found))` for a wrong number of fields.
    fn tuple_struct_pattern(
        &self,
        pattern: &ir::Pattern,
        scrutinee_ty: &str,
    ) -> Option<Result<ir::Pattern, (usize, usize)>> {
        let ir::PatternKind::Variant { name, args } = &pattern.kind else {
            return None;
        };
        if name.contains("::") || self.is_variant_of(name, scrutinee_ty) {
            return None;
        }
        let is_struct = self
            .visible_struct_info(base_type_name(scrutinee_ty))
            .is_some();
        if !is_struct && self.unit_variant_callee(name).is_some() {
            return None;
        }
        let name = &self.struct_candidates(name)[0];
        let info = self.visible_struct_info(name)?;
        if info.shape == crate::ast::StructShape::Named {
            return None;
        }
        // The parser reads `Pair(a, b)` as `Pair((a, b))` (multi-field
        // variant syntax); a struct with several fields takes them apart.
        let args: &[ir::Pattern] = match args.as_slice() {
            [single] if info.fields.len() > 1 => match &single.kind {
                ir::PatternKind::Variant { name, args } if name == TUPLE_INTERNAL_NAME => args,
                _ => args,
            },
            _ => args,
        };
        if args.len() != info.fields.len() {
            return Some(Err((info.fields.len(), args.len())));
        }
        Some(Ok(ir::Pattern {
            node: pattern.node,
            kind: ir::PatternKind::Struct {
                name: name.clone(),
                fields: args
                    .iter()
                    .enumerate()
                    .map(|(idx, arg)| ir::StructPatternField {
                        name: idx.to_string(),
                        pattern: arg.clone(),
                    })
                    .collect(),
                has_rest: false,
            },
            span: pattern.span,
        }))
    }

    /// The struct that a constructor or a pattern without fields names, as in
    /// `Meters(5)` and `Origin`. The names of types are replaced before the
    /// checker runs (`type_names`), but such a name can also be one of a variant,
    /// a function or a variable. `E2104` when two imports declare it.
    fn struct_meant_by(&mut self, name: &str, span: crate::span::Span) -> String {
        let mut found = self.struct_candidates(name);
        if found.len() > 1 {
            let diagnostic = self.ambiguous_type(name, &found, span);
            self.diagnostics.push(diagnostic);
        }
        found.swap_remove(0)
    }

    fn struct_candidates(&self, name: &str) -> Vec<String> {
        self.type_candidates(name, |ty| self.visible_struct_info(ty).is_some())
    }

    fn ambiguous_type(&self, name: &str, found: &[String], span: crate::span::Span) -> Diagnostic {
        let module_of = |ty: &String| {
            let structure = self.visible_struct_info(ty).map(|info| &info.module);
            structure.or_else(|| self.visible_enum_info(ty).map(|info| &info.module))
        };
        let modules: Vec<_> = found.iter().filter_map(module_of).cloned().collect();
        crate::type_names::ambiguous_name("type", name, &modules, None, self.file, span)
    }

    /// The structs and enums called `name` that the current module sees, by the
    /// names that the checker knows them by; never empty.
    fn type_candidates(&self, name: &str, is_visible: impl Fn(&str) -> bool) -> Vec<String> {
        let as_written = || vec![name.to_string()];
        let Some(separated) = self.separated_types.get(name) else {
            return as_written();
        };
        let in_module = |module: &String| {
            let key = (module.clone(), name.to_string());
            let own = self.resolution.module_struct_infos.contains_key(&key)
                || self.resolution.module_enum_infos.contains_key(&key);
            let own = own.then(|| name.to_string());
            own.or_else(|| separated.get(module).cloned())
        };
        if let Some(own) = in_module(&self.current_module_name()) {
            return vec![own];
        }
        let mut found = Vec::new();
        for ty in (self.imports_for_current_module().iter()).filter_map(in_module) {
            if is_visible(&ty) && !found.contains(&ty) {
                found.push(ty);
            }
        }
        if found.is_empty() {
            // As for every type, the only one of that name is found without an
            // import.
            let is_shared = self.resolution.structs.contains_key(name)
                || self.resolution.enums.contains_key(name);
            return match separated.values().collect::<Vec<_>>()[..] {
                [only] if !is_shared => vec![only.clone()],
                _ => as_written(),
            };
        }
        found
    }

    /// The name that the checker knows `a.util.Id` by, when the current module can
    /// write that path.
    fn type_of_module(&self, path: &str) -> Option<String> {
        let (path, name) = path.rsplit_once('.')?;
        let parts: Vec<_> = path.split('.').map(str::to_string).collect();
        let own_module = (path == self.current_module_name()).then(|| path.to_string());
        let module = own_module.or_else(|| self.resolve_qualifier_module(&parts))?;
        let separated = self.separated_types.get(name);
        let own = separated.and_then(|modules| modules.get(&module));
        let key = (module, own.map_or(name, String::as_str).to_string());
        let is_type = self.resolution.module_struct_infos.contains_key(&key)
            || self.resolution.module_enum_infos.contains_key(&key);
        is_type.then_some(key.1)
    }

    /// `ty`, which a person wrote for a tool, with the names that the checker
    /// knows the types by. Of two types that the current module sees, the one of
    /// the module `preferred` is meant.
    fn type_written_for_tool(&mut self, ty: &str, preferred: Option<&str>) -> String {
        let mut out = String::new();
        let mut rest = ty;
        while let Some(start) = rest.find(|c: char| c.is_ascii_alphabetic() || c == '_') {
            let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.';
            let word = &rest[start..];
            let end = word.find(|c| !is_part(c)).unwrap_or(word.len());
            let word = &word[..end];
            if let Some(own) = self.type_of_module(word) {
                out.push_str(&rest[..start]);
                out.push_str(&own);
                rest = &rest[start + end..];
                continue;
            }
            let is_visible = |ty: &str| {
                self.visible_struct_info(ty).is_some() || self.visible_enum_info(ty).is_some()
            };
            let mut found = self.type_candidates(word, is_visible);
            let meant = preferred.and_then(|module| {
                let own = self.separated_types.get(word)?.get(module)?;
                found.iter().position(|ty| ty == own)
            });
            if found.len() > 1 && meant.is_none() {
                let span = crate::span::Span::new(0, 0);
                let diagnostic = self.ambiguous_type(word, &found, span);
                self.diagnostics.push(diagnostic);
            }
            out.push_str(&rest[..start]);
            out.push_str(&found.swap_remove(meant.unwrap_or(0)));
            rest = &rest[start + end..];
        }
        out.push_str(rest);
        out
    }

    /// The loop a `break`/`continue` leaves: the innermost one, or the
    /// enclosing loop with `label` (E1307 when there is none).
    fn loop_target(
        &mut self,
        label: Option<&str>,
        keyword: &str,
        span: crate::span::Span,
        ctx: &ExprContext,
    ) -> Option<usize> {
        let Some(label) = label else {
            return ctx.loop_stack.len().checked_sub(1);
        };
        let found = ctx
            .loop_stack
            .iter()
            .rposition(|frame| frame.label.as_deref() == Some(label));
        if found.is_none() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1307",
                    format!("`{keyword} '{label}` does not name an enclosing loop"),
                    self.file,
                    span,
                )
                .with_help("label a surrounding loop (`'outer: while ...`), or remove the label"),
            );
        }
        found
    }

    /// A loop label must differ from the labels of the loops around it.
    fn check_new_loop_label(
        &mut self,
        label: Option<&str>,
        span: crate::span::Span,
        ctx: &ExprContext,
    ) {
        let Some(label) = label else {
            return;
        };
        if ctx
            .loop_stack
            .iter()
            .any(|frame| frame.label.as_deref() == Some(label))
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1308",
                    format!("label '{label} is already used by an enclosing loop"),
                    self.file,
                    span,
                )
                .with_help("give the inner loop a different label"),
            );
        }
    }

    fn synthetic_node(&mut self) -> ir::NodeId {
        debug_assert!(self.next_synthetic_node > ir::NodeId::SYNTHETIC_FLOOR);
        self.next_synthetic_node -= 1;
        ir::NodeId(self.next_synthetic_node)
    }

    /// For a struct literal name that is not a struct: the struct-like
    /// variant it builds, as `(Enum::Variant, Enum__Variant)`.
    fn struct_variant_for(
        &self,
        name: &str,
        expected_ty: Option<&str>,
    ) -> Option<(String, String)> {
        let (enum_filter, variant) = match split_variant_path(name) {
            Some((enum_name, variant)) => (Some(enum_name), variant),
            None => (None, name),
        };
        let expected_enum =
            expected_ty.and_then(|expected| self.extract_expected_enum_name(expected));
        let mut matches = self
            .find_variants(variant)
            .into_iter()
            .filter(|candidate| {
                let enum_name = Self::unqualified_name(&candidate.enum_name);
                let qualifier_ok =
                    enum_filter.is_none_or(|filter| Self::unqualified_name(filter) == enum_name);
                let payload_ok = candidate.payload.as_deref().is_some_and(|payload| {
                    base_type_name(&self.normalize_type(payload))
                        == crate::ast::struct_variant_payload_name(enum_name, variant)
                });
                qualifier_ok && payload_ok
            })
            .collect::<Vec<_>>();
        if matches.len() > 1 {
            if let Some(expected) = &expected_enum {
                matches
                    .retain(|candidate| Self::unqualified_name(&candidate.enum_name) == expected);
            }
        }
        self.prefer_own_variants(&mut matches);
        let [candidate] = matches.as_slice() else {
            return None;
        };
        let enum_name = Self::unqualified_name(&candidate.enum_name);
        Some((
            format!("{enum_name}::{variant}"),
            crate::ast::struct_variant_payload_name(enum_name, variant),
        ))
    }

    /// `Variant { fields }` as a pattern for a value of enum type: the
    /// variant pattern `Variant(Enum__Variant { fields })`.
    fn struct_variant_pattern(
        &self,
        pattern: &ir::Pattern,
        scrutinee_norm: &str,
        payload_node: ir::NodeId,
    ) -> Option<ir::Pattern> {
        let ir::PatternKind::Struct {
            name,
            fields,
            has_rest,
        } = &pattern.kind
        else {
            return None;
        };
        let enum_info = self.find_enum(scrutinee_norm)?;
        let enum_name = Self::unqualified_name(base_type_name(scrutinee_norm)).to_string();
        let variant = match split_variant_path(name) {
            Some((qualifier, variant)) if Self::unqualified_name(qualifier) == enum_name => variant,
            Some(_) => return None,
            None => name.as_str(),
        };
        // A struct with the name of the variant can have a name of its own.
        let variant = &*crate::type_names::written(variant);
        let payload_struct = crate::ast::struct_variant_payload_name(&enum_name, variant);
        let payload = enum_info.variants.get(variant)?.as_ref()?;
        let payload_ty = self.types.get(payload)?;
        if base_type_name(payload_ty) != payload_struct {
            return None;
        }
        Some(ir::Pattern {
            node: pattern.node,
            kind: ir::PatternKind::Variant {
                name: format!("{enum_name}::{variant}"),
                args: vec![ir::Pattern {
                    node: payload_node,
                    kind: ir::PatternKind::Struct {
                        name: payload_struct,
                        fields: fields.clone(),
                        has_rest: *has_rest,
                    },
                    span: pattern.span,
                }],
            },
            span: pattern.span,
        })
    }

    /// The constructor name for `name` used as a value when it names a unit
    /// variant: `None`, `Option::None`, `Red` or `Color::Red`.
    fn unit_variant_callee(&self, name: &str) -> Option<String> {
        if let Some(builtin) = builtin_variant_constructor(name) {
            return (builtin == "None").then(|| builtin.to_string());
        }
        if name == "None" {
            return Some(name.to_string());
        }
        let (enum_filter, variant) = match split_variant_path(name) {
            Some((enum_name, variant)) => (Some(enum_name), variant),
            None => (None, name),
        };
        let is_unit = self.find_variants(variant).iter().any(|candidate| {
            candidate.payload.is_none()
                && enum_filter.is_none_or(|enum_name| {
                    Self::unqualified_name(&candidate.enum_name)
                        == Self::unqualified_name(enum_name)
                })
        });
        is_unit.then(|| name.to_string())
    }

    fn find_variants(&self, name: &str) -> Vec<VariantMatch> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for ((_, enum_name), info) in &self.resolution.module_enum_infos {
            if !self.field_is_accessible_from_current(&info.module, info.visibility) {
                continue;
            }
            if !seen.insert(info.symbol) {
                continue;
            }
            if let Some(payload) = info.variants.get(name) {
                let payload_ty = payload.and_then(|id| self.types.get(&id).cloned());
                out.push(VariantMatch {
                    enum_name: enum_name.clone(),
                    module: info.module.clone(),
                    generic_params: info.generics.clone(),
                    enum_symbol: info.symbol,
                    payload: payload_ty,
                });
            }
        }
        out
    }

    /// Among several enums with a variant of one name, those of the current
    /// module win.
    fn prefer_own_variants(&self, candidates: &mut Vec<VariantMatch>) {
        let module = self.current_module_name();
        let is_own = |candidate: &VariantMatch| candidate.module == module;
        if candidates.len() > 1 && candidates.iter().any(is_own) {
            candidates.retain(is_own);
        }
    }

    /// Whether `ty` is an enum with the variant `name`.
    fn is_variant_of(&self, name: &str, ty: &str) -> bool {
        let ty = self.normalize_type(ty);
        let owner = base_type_name(&ty);
        match self.visible_enum_info(owner) {
            Some(info) => info.variants.contains_key(name),
            None => {
                matches!(owner, "Option" | "Result")
                    && matches!(name, "None" | "Some" | "Ok" | "Err")
            }
        }
    }

    /// Whether the bare `name` means a tuple struct or a unit struct of the
    /// current module and not a variant of an enum of another one.
    fn own_struct_hides_variants(&self, name: &str) -> bool {
        self.has_own_struct(name) && !self.has_own_variant(name)
    }

    /// The same the other way round.
    fn own_variant_hides_structs(&self, name: &str) -> bool {
        self.has_own_variant(name) && !self.has_own_struct(name)
    }

    fn has_own_variant(&self, name: &str) -> bool {
        let module = self.current_module_name();
        (self.find_variants(name).iter()).any(|candidate| candidate.module == module)
    }

    fn has_own_struct(&self, name: &str) -> bool {
        let module = self.current_module_name();
        let found = self.struct_candidates(name);
        (found
            .iter()
            .filter_map(|name| self.visible_struct_info(name)))
        .any(|info| info.module == module && info.shape != crate::ast::StructShape::Named)
    }

    /// Whether an enum of any module, visible or not, has a variant `variant`
    /// as `enum_name` does.
    fn other_enum_has_variant(&self, enum_name: &str, variant: &str) -> bool {
        let enums = &self.resolution.module_enum_infos;
        (enums.iter())
            .any(|((_, name), info)| name != enum_name && info.variants.contains_key(variant))
    }

    fn find_enum(&self, ty: &str) -> Option<&EnumInfo> {
        let normalized = self.normalize_type(ty);
        let base = base_type_name(&normalized);
        self.visible_enum_info(base)
            .or_else(|| self.visible_enum_info(Self::unqualified_name(base)))
    }

    fn find_struct(&self, ty: &str) -> Option<&StructInfo> {
        let normalized = self.normalize_type(ty);
        let base = base_type_name(&normalized);
        self.visible_struct_info(base)
            .or_else(|| self.visible_struct_info(Self::unqualified_name(base)))
    }

    fn is_auto_marker_trait(bound_trait: &str) -> bool {
        matches!(Self::unqualified_name(bound_trait), "Send" | "Sync")
    }

    fn unqualified_name(name: &str) -> &str {
        name.rsplit('.').next().unwrap_or(name)
    }

    fn canonical_trait_impl_type(ty: &str) -> String {
        let trimmed = ty.trim();
        if let Some(trait_name) = parse_dyn_trait_name(trimmed) {
            return format!("dyn {}", Self::unqualified_name(&trait_name));
        }
        if let Some(args) = extract_generic_args(trimmed) {
            let base = Self::unqualified_name(base_type_name(trimmed));
            let canonical_args = args
                .iter()
                .map(|arg| Self::canonical_trait_impl_type(arg))
                .collect::<Vec<_>>();
            return format!("{base}[{}]", canonical_args.join(", "));
        }
        Self::unqualified_name(trimmed).to_string()
    }

    fn trait_is_implemented_for(&self, bound_trait: &str, bound_ty: &str) -> bool {
        let target_trait = Self::unqualified_name(bound_trait);
        let bound_ty_norm = self.normalize_type(bound_ty);
        let bound_ty_key = Self::canonical_trait_impl_type(&bound_ty_norm);
        self.resolution
            .trait_impls
            .iter()
            .any(|(trait_name, impls)| {
                if Self::unqualified_name(trait_name) != target_trait {
                    return false;
                }
                impls.iter().any(|implemented_ty| {
                    let implemented_norm = self.normalize_type(implemented_ty);
                    let implemented_key = Self::canonical_trait_impl_type(&implemented_norm);
                    implemented_key == bound_ty_key
                })
            })
    }

    fn enforce_std_concurrency_send_bounds(
        &mut self,
        resolved_module: Option<&str>,
        resolved_name: &str,
        sig: &FnSig,
        generic_bindings: &BTreeMap<String, String>,
        span: crate::span::Span,
    ) {
        if resolved_module != Some("std.concurrent") {
            return;
        }
        if !matches!(
            resolved_name,
            "send"
                | "try_send"
                | "spawn"
                | "try_spawn"
                | "spawn_named"
                | "try_spawn_named"
                | "scope_spawn"
                | "try_scope_spawn"
        ) {
            return;
        }

        let Some(generic_name) = sig.generic_params.first() else {
            return;
        };
        let Some(bound_ty) = generic_bindings.get(generic_name) else {
            return;
        };
        if contains_unresolved_type(bound_ty) || contains_symbolic_generic_type(bound_ty) {
            return;
        }
        if sig
            .generic_bounds
            .get(generic_name)
            .map(|bounds| {
                bounds.iter().any(|bound_trait| {
                    Self::is_auto_marker_trait(bound_trait)
                        && Self::unqualified_name(bound_trait) == "Send"
                })
            })
            .unwrap_or(false)
        {
            return;
        }

        let Some(reason) = self.marker_trait_failure_reason("Send", bound_ty) else {
            return;
        };
        self.diagnostics.push(
            Diagnostic::error(
                "E1258",
                format!(
                    "type '{}' does not satisfy trait bound '{}: Send'",
                    bound_ty, generic_name
                ),
                self.file,
                span,
            )
            .with_help(format!(
                "{}; use a Send-safe type or move only Send values across concurrency boundaries",
                reason
            )),
        );
    }

    fn marker_trait_failure_reason(&self, bound_trait: &str, ty: &str) -> Option<String> {
        if !Self::is_auto_marker_trait(bound_trait) {
            return None;
        }
        let mut visiting = BTreeSet::new();
        self.marker_trait_failure_reason_inner(bound_trait, ty, &mut visiting)
    }

    fn marker_trait_failure_reason_inner(
        &self,
        bound_trait: &str,
        ty: &str,
        visiting: &mut BTreeSet<String>,
    ) -> Option<String> {
        let normalized = self.normalize_type(ty);
        if contains_unresolved_type(&normalized) || contains_symbolic_generic_type(&normalized) {
            return None;
        }

        let visit_key = format!("{bound_trait}:{normalized}");
        if !visiting.insert(visit_key.clone()) {
            return None;
        }

        let outcome = (|| {
            let base = base_type_name(&normalized);
            let base_name = Self::unqualified_name(base);
            let marker_name = Self::unqualified_name(bound_trait);

            if matches!(
                base_name,
                "Int" | "Float32" | "Float64" | "Bool" | "Char" | "String" | "()"
            ) {
                return None;
            }

            if matches!(
                base_name,
                "Mutex"
                    | "RwLock"
                    | "Arc"
                    | "AtomicInt"
                    | "AtomicBool"
                    | "ThreadLocal"
                    | "Sender"
                    | "Receiver"
                    | "Task"
                    | "Scope"
                    | "IntChannel"
                    | "IntMutex"
                    | "IntRwLock"
            ) {
                // Synchronization primitives are explicitly thread-safe wrappers.
                return None;
            }

            if matches!(base_name, "Fn" | "Async") {
                return Some(format!("type '{}' is not {}", normalized, marker_name));
            }

            if matches!(
                base_name,
                "FileHandle"
                    | "TcpReader"
                    | "TcpListener"
                    | "TcpConnection"
                    | "ProcessHandle"
                    | "AsyncIntOp"
                    | "AsyncStringOp"
                    | "ByteBuffer"
            ) {
                return Some(format!(
                    "type '{}' is a runtime handle and is not {}",
                    normalized, marker_name
                ));
            }

            if let Some(args) = extract_generic_args(&normalized) {
                if !matches!(base_name, "Mutex" | "RwLock" | "Arc" | "ThreadLocal") {
                    for (idx, arg) in args.iter().enumerate() {
                        if let Some(reason) =
                            self.marker_trait_failure_reason_inner(bound_trait, arg, visiting)
                        {
                            return Some(format!(
                                "type argument {} ('{}') of '{}' is not {}: {}",
                                idx + 1,
                                arg,
                                normalized,
                                marker_name,
                                reason
                            ));
                        }
                    }
                }
            }

            if let Some(info) = self.find_struct(&normalized) {
                let bindings =
                    bindings_from_applied_type(&normalized, &info.generics).unwrap_or_default();
                let generic_set = info.generics.iter().cloned().collect::<BTreeSet<_>>();
                for (field_name, field_ty_id) in &info.fields {
                    let raw_field_ty = self
                        .types
                        .get(field_ty_id)
                        .cloned()
                        .unwrap_or_else(|| "<?>".to_string());
                    let field_ty = substitute_type_vars(&raw_field_ty, &bindings, &generic_set);
                    if let Some(reason) =
                        self.marker_trait_failure_reason_inner(bound_trait, &field_ty, visiting)
                    {
                        return Some(format!(
                            "field '{}.{}' has non-{} type '{}': {}",
                            base_name, field_name, marker_name, field_ty, reason
                        ));
                    }
                }
                return None;
            }

            if let Some(info) = self.find_enum(&normalized) {
                let bindings =
                    bindings_from_applied_type(&normalized, &info.generics).unwrap_or_default();
                let generic_set = info.generics.iter().cloned().collect::<BTreeSet<_>>();
                for (variant_name, payload_id) in &info.variants {
                    let Some(payload_id) = payload_id else {
                        continue;
                    };
                    let raw_payload_ty = self
                        .types
                        .get(payload_id)
                        .cloned()
                        .unwrap_or_else(|| "<?>".to_string());
                    let payload_ty = substitute_type_vars(&raw_payload_ty, &bindings, &generic_set);
                    if let Some(reason) =
                        self.marker_trait_failure_reason_inner(bound_trait, &payload_ty, visiting)
                    {
                        return Some(format!(
                            "variant '{}.{}' has non-{} payload type '{}': {}",
                            base_name, variant_name, marker_name, payload_ty, reason
                        ));
                    }
                }
                return None;
            }

            None
        })();

        visiting.remove(&visit_key);
        outcome
    }

    fn normalize_type(&self, ty: &str) -> String {
        if let Some(known) = self.normalized_types.borrow().get(ty) {
            return known.clone();
        }
        let normalized = self.expand_aliases(ty, &mut BTreeSet::new());
        let mut known = self.normalized_types.borrow_mut();
        known.insert(ty.to_string(), normalized.clone());
        normalized
    }

    fn expand_aliases(&self, ty: &str, visiting: &mut BTreeSet<String>) -> String {
        let base = base_type_name(ty);
        let canonical_base = canonical_builtin_type_name(base);
        let normalized_args = extract_generic_args(ty).map(|args| {
            args.iter()
                .map(|arg| self.expand_aliases(arg, visiting))
                .collect::<Vec<_>>()
        });

        let Some(alias) = self.type_aliases.get(base) else {
            return if let Some(args) = normalized_args {
                format!("{canonical_base}[{}]", args.join(", "))
            } else if canonical_base != base {
                canonical_base.to_string()
            } else {
                ty.to_string()
            };
        };

        if !visiting.insert(base.to_string()) {
            return ty.to_string();
        }

        let expanded = if alias.generics.is_empty() {
            self.expand_aliases(&alias.target, visiting)
        } else if let Some(args) = normalized_args {
            if args.len() != alias.generics.len() {
                format!("{base}[{}]", args.join(", "))
            } else {
                let mut bindings = BTreeMap::new();
                for (generic, arg) in alias.generics.iter().zip(args.iter()) {
                    bindings.insert(generic.clone(), arg.clone());
                }
                let generic_set = alias.generics.iter().cloned().collect::<BTreeSet<_>>();
                let substituted = substitute_type_vars(&alias.target, &bindings, &generic_set);
                self.expand_aliases(&substituted, visiting)
            }
        } else {
            ty.to_string()
        };

        visiting.remove(base);
        expanded
    }

    /// The type parameters of `sig` that the expected type of the call makes a
    /// trait object, or a type with one in it. The arguments cannot bind them:
    /// each can have its own type that implements the trait
    /// (`[Dog { .. }, Cat { .. }]` for a `Vec[dyn Speak]`).
    fn dyn_bindings_from_result(&self, sig: &FnSig, expected: &str) -> BTreeMap<String, String> {
        let mut bindings = BTreeMap::new();
        let expected = self.normalize_type(expected);
        if sig.generic_params.is_empty() || !expected.contains("dyn ") {
            return bindings;
        }
        let generics = sig.generic_params.iter().cloned().collect();
        let ret = self.normalize_type(&sig.ret);
        infer_generic_bindings(&ret, &expected, &generics, &mut bindings);
        bindings.retain(|_, bound| bound.contains("dyn ") && !contains_unresolved_type(bound));
        bindings
    }

    fn types_compatible(&self, expected: &str, found: &str) -> bool {
        let expected_norm = self.normalize_type(expected);
        let found_norm = self.normalize_type(found);
        self.types_compatible_with_dyn(&expected_norm, &found_norm)
    }

    fn types_compatible_with_dyn(&self, expected: &str, found: &str) -> bool {
        if found == NEVER_TYPE {
            return true;
        }
        // A hole (`<?>`) matches any type, also as a type argument
        // (`Result[Int, <?>]` from `Ok(1)`); the other arguments are still
        // compared below.
        if expected == found || expected == "<?>" || found == "<?>" {
            return true;
        }

        if let (Some(expected_kind), Some(found_kind)) =
            (parse_integer_kind(expected), parse_integer_kind(found))
        {
            return integer_conversion_is_lossless(expected_kind, found_kind);
        }
        if let (Some(expected_kind), Some(found_kind)) =
            (parse_float_kind(expected), parse_float_kind(found))
        {
            return expected_kind == found_kind;
        }

        if let Some(expected_dyn_trait) = parse_dyn_trait_name(expected) {
            if let Some(found_dyn_trait) = parse_dyn_trait_name(found) {
                let expected_name = Self::unqualified_name(&expected_dyn_trait);
                let found_name = Self::unqualified_name(&found_dyn_trait);
                return expected_name == found_name;
            }
            return self.trait_is_implemented_for(&expected_dyn_trait, found);
        }

        let expected_args = extract_generic_args(expected).unwrap_or_default();
        let found_args = extract_generic_args(found).unwrap_or_default();
        if expected_args.is_empty() || found_args.is_empty() {
            return false;
        }
        if base_type_name(expected) != base_type_name(found)
            || expected_args.len() != found_args.len()
        {
            return false;
        }
        expected_args
            .iter()
            .zip(found_args.iter())
            .all(|(exp, got)| self.type_argument_compatible(exp, got))
    }

    /// Compatibility of one type argument (`T` in `Vec[T]`, a tuple element,
    /// an `Fn` parameter or result). Type arguments are invariant in their
    /// integer width: lossless widening converts a value, so a `UInt8` value
    /// is accepted where `Int` is expected, but a `Vec[UInt8]` is not a
    /// `Vec[Int]` (code generation has no conversion for the container).
    /// The same holds for a trait object: a `Vec[Dog]` is not a
    /// `Vec[dyn Speak]`.
    fn type_argument_compatible(&self, expected: &str, found: &str) -> bool {
        if let (Some(expected_kind), Some(found_kind)) =
            (parse_integer_kind(expected), parse_integer_kind(found))
        {
            return integer_kinds_match_exact(expected_kind, found_kind);
        }
        if parse_dyn_trait_name(expected).is_some() && parse_dyn_trait_name(found).is_none() {
            return matches!(found, "<?>" | NEVER_TYPE);
        }
        self.types_compatible_with_dyn(expected, found)
    }

    /// Whether `?` can pass an operand's error type `found` to an enclosing
    /// function whose `Result` error type is `expected`. `?` returns the
    /// error value unchanged, so the two must be the same type after alias
    /// expansion: no integer widening (`Int8` for `Int`, `Int64` for `Int`),
    /// no `dyn` coercion (`Sq` for `dyn Shape`), at the top level or in any
    /// type argument. A hole (`<?>`) still matches. Error conversion is
    /// TRAIT-T9 (#485).
    fn try_error_types_match(&self, expected: &str, found: &str) -> bool {
        let expected_norm = self.normalize_type(expected);
        let found_norm = self.normalize_type(found);
        types_match_exactly(&expected_norm, &found_norm)
    }

    /// Pushes a type mismatch `diagnostic`. When `found` differs from
    /// `expected` only in the integer width of a type argument
    /// (`Vec[UInt8]` for `Vec[Int]`), a help line says that widening
    /// converts values, not type arguments. The same holds for a value that
    /// becomes a trait object: a conversion of its container would have to
    /// make a copy with a new box for each element.
    fn push_type_mismatch(&mut self, expected: &str, found: &str, diagnostic: Diagnostic) {
        let expected_norm = self.normalize_type(expected);
        let found_norm = self.normalize_type(found);
        let diagnostic = match type_argument_width_mismatch(&expected_norm, &found_norm) {
            Some((expected_arg, found_arg)) => diagnostic.with_help(format!(
                "type arguments are invariant: a '{found_arg}' value widens to '{expected_arg}', but '{found}' is not '{expected}'; use the same integer type in both, or build the value from converted elements (`x as {expected_arg}`)"
            )),
            None => match self.trait_object_argument_mismatch(&expected_norm, &found_norm) {
                Some((expected_arg, found_arg)) => {
                    let container = strip_reference_types(&expected_norm);
                    let container = crate::formatter::format_type_repr(container);
                    diagnostic.with_help(format!(
                        "a '{found_arg}' value becomes a '{expected_arg}', but a container that exists is not converted, because this would copy it; annotate the container with '{container}' where it is made, or build a new one from its elements"
                    ))
                }
                None => diagnostic,
            },
        };
        self.diagnostics.push(diagnostic);
        self.explain_reference_mismatch(expected, found);
    }

    /// The first pair of type arguments (expected, found) where `expected`
    /// has a trait object and `found` a type that implements the trait
    /// (`Vec[dyn Shape]` and `Vec[Square]`), when nothing else differs.
    fn trait_object_argument_mismatch(
        &self,
        expected: &str,
        found: &str,
    ) -> Option<(String, String)> {
        let expected_args = extract_generic_args(expected)?;
        let found_args = extract_generic_args(found)?;
        if base_type_name(expected) != base_type_name(found)
            || expected_args.len() != found_args.len()
        {
            return None;
        }
        let is_container = !matches!(base_type_name(expected), "Fn" | "Ref" | "RefMut");
        let mut first = None;
        for (expected_arg, found_arg) in expected_args.into_iter().zip(found_args) {
            let is_new_object = parse_dyn_trait_name(&expected_arg).is_some()
                && parse_dyn_trait_name(&found_arg).is_none();
            if self.types_compatible(&expected_arg, &found_arg) {
                if is_new_object && !is_container {
                    return None;
                }
                if is_new_object {
                    first.get_or_insert((expected_arg, found_arg));
                }
                continue;
            }
            first.get_or_insert(self.trait_object_argument_mismatch(&expected_arg, &found_arg)?);
        }
        first
    }

    fn merge_compatible_types(&self, left: &str, right: &str) -> String {
        if left == right {
            return left.to_string();
        }
        if left == NEVER_TYPE {
            return right.to_string();
        }
        if right == NEVER_TYPE {
            return left.to_string();
        }
        if !self.types_compatible(left, right) {
            return "<?>".to_string();
        }

        if !contains_unresolved_type(left) {
            return left.to_string();
        }
        if !contains_unresolved_type(right) {
            return right.to_string();
        }

        let left_norm = self.normalize_type(left);
        let right_norm = self.normalize_type(right);
        merge_types(&left_norm, &right_norm)
    }
}

fn type_compatible(expected: &str, found: &str) -> bool {
    if expected == found || expected == "<?>" || found == "<?>" {
        return true;
    }

    if let (Some(expected_kind), Some(found_kind)) =
        (parse_integer_kind(expected), parse_integer_kind(found))
    {
        return integer_conversion_is_lossless(expected_kind, found_kind);
    }
    if let (Some(expected_kind), Some(found_kind)) =
        (parse_float_kind(expected), parse_float_kind(found))
    {
        return expected_kind == found_kind;
    }

    if let Some(expected_dyn_trait) = parse_dyn_trait_name(expected) {
        if let Some(found_dyn_trait) = parse_dyn_trait_name(found) {
            let expected_name = expected_dyn_trait
                .rsplit('.')
                .next()
                .unwrap_or(&expected_dyn_trait);
            let found_name = found_dyn_trait
                .rsplit('.')
                .next()
                .unwrap_or(&found_dyn_trait);
            return expected_name == found_name;
        }
        // Generic inference uses this helper before full trait-impl checks.
        // Accept concrete candidates here and let semantic compatibility checks
        // validate actual trait implementation later.
        return true;
    }

    let expected_args = extract_generic_args(expected).unwrap_or_default();
    let found_args = extract_generic_args(found).unwrap_or_default();
    if expected_args.is_empty() || found_args.is_empty() {
        return false;
    }
    if base_type_name(expected) != base_type_name(found) || expected_args.len() != found_args.len()
    {
        return false;
    }
    expected_args
        .iter()
        .zip(found_args.iter())
        .all(|(exp, got)| type_argument_compatible(exp, got))
}

/// Whether two normalized types are the same type: equal, or equal up to
/// holes (`<?>`), the spelling of a numeric type (`Float` and `Float64`)
/// and the module qualification of a `dyn` trait, at every level of type
/// arguments. Unlike `type_compatible`, nothing widens or coerces.
fn types_match_exactly(expected: &str, found: &str) -> bool {
    if expected == found || expected == "<?>" || found == "<?>" {
        return true;
    }
    if let (Some(expected_kind), Some(found_kind)) =
        (parse_integer_kind(expected), parse_integer_kind(found))
    {
        return integer_kinds_match_exact(expected_kind, found_kind);
    }
    if let (Some(expected_kind), Some(found_kind)) =
        (parse_float_kind(expected), parse_float_kind(found))
    {
        return expected_kind == found_kind;
    }
    match (parse_dyn_trait_name(expected), parse_dyn_trait_name(found)) {
        (Some(expected_trait), Some(found_trait)) => {
            let unqualified = |name: &str| name.rsplit('.').next().unwrap_or(name).to_string();
            return unqualified(&expected_trait) == unqualified(&found_trait);
        }
        (None, None) => {}
        _ => return false,
    }
    let (Some(expected_args), Some(found_args)) =
        (extract_generic_args(expected), extract_generic_args(found))
    else {
        return false;
    };
    base_type_name(expected) == base_type_name(found)
        && expected_args.len() == found_args.len()
        && expected_args
            .iter()
            .zip(found_args.iter())
            .all(|(expected_arg, found_arg)| types_match_exactly(expected_arg, found_arg))
}

/// The first pair of integer type arguments (expected, found) when the two
/// types have the same shape and differ only in the integer width of type
/// arguments (`Vec[Int]` and `Vec[UInt8]`, `Option[Vec[Int8]]` and
/// `Option[Vec[Int16]]`). `None` for any other difference.
fn type_argument_width_mismatch(expected: &str, found: &str) -> Option<(String, String)> {
    let expected_args = extract_generic_args(expected)?;
    let found_args = extract_generic_args(found)?;
    if base_type_name(expected) != base_type_name(found) || expected_args.len() != found_args.len()
    {
        return None;
    }
    let mut first = None;
    for (expected_arg, found_arg) in expected_args.iter().zip(found_args.iter()) {
        if expected_arg == found_arg || expected_arg == "<?>" || found_arg == "<?>" {
            continue;
        }
        let pair = match (
            parse_integer_kind(expected_arg),
            parse_integer_kind(found_arg),
        ) {
            (Some(expected_kind), Some(found_kind)) => {
                if integer_kinds_match_exact(expected_kind, found_kind) {
                    continue;
                }
                (expected_arg.clone(), found_arg.clone())
            }
            _ => type_argument_width_mismatch(expected_arg, found_arg)?,
        };
        first.get_or_insert(pair);
    }
    first
}

/// The type behind the references of `ty`: `Vec[Int]` for `Ref[Vec[Int]]`.
fn strip_reference_types(ty: &str) -> &str {
    let mut ty = ty;
    while let Some(inner) = ["Ref[", "RefMut["]
        .iter()
        .find_map(|prefix| ty.strip_prefix(prefix)?.strip_suffix(']'))
    {
        ty = inner;
    }
    ty
}

/// `type_compatible` for a type argument: integer widths must match exactly
/// (see `Checker::type_argument_compatible`).
fn type_argument_compatible(expected: &str, found: &str) -> bool {
    if let (Some(expected_kind), Some(found_kind)) =
        (parse_integer_kind(expected), parse_integer_kind(found))
    {
        return integer_kinds_match_exact(expected_kind, found_kind);
    }
    type_compatible(expected, found)
}

fn parse_fn_type(ty: &str) -> Option<(Vec<String>, String)> {
    if base_type_name(ty) != "Fn" {
        return None;
    }
    let args = extract_generic_args(ty)?;
    if args.is_empty() {
        return None;
    }
    let mut params = args;
    let ret = params.pop()?;
    Some((params, ret))
}

fn render_fn_type(params: &[String], ret: &str) -> String {
    let mut args = params.to_vec();
    args.push(ret.to_string());
    format!("Fn[{}]", args.join(", "))
}

fn instantiation_kind_tag(kind: &ir::GenericInstantiationKind) -> &'static str {
    match kind {
        ir::GenericInstantiationKind::Function => "fn",
        ir::GenericInstantiationKind::Struct => "struct",
        ir::GenericInstantiationKind::Enum => "enum",
    }
}

fn contains_null_token(input: &str) -> bool {
    input
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|segment| segment.eq_ignore_ascii_case("null"))
}

fn resource_protocol_op(name: &str) -> Option<ResourceProtocolOp> {
    match name {
        "send_int" => Some(ResourceProtocolOp {
            kind: ResourceKind::IntChannel,
            terminal: false,
            api: "send_int",
            first_param_base_type: "IntChannel",
            required_effect: "concurrency",
        }),
        "recv_int" => Some(ResourceProtocolOp {
            kind: ResourceKind::IntChannel,
            terminal: false,
            api: "recv_int",
            first_param_base_type: "IntChannel",
            required_effect: "concurrency",
        }),
        "close_channel" => Some(ResourceProtocolOp {
            kind: ResourceKind::IntChannel,
            terminal: true,
            api: "close_channel",
            first_param_base_type: "IntChannel",
            required_effect: "concurrency",
        }),
        "send" => Some(ResourceProtocolOp {
            kind: ResourceKind::Sender,
            terminal: false,
            api: "send",
            first_param_base_type: "Sender",
            required_effect: "concurrency",
        }),
        "try_send" => Some(ResourceProtocolOp {
            kind: ResourceKind::Sender,
            terminal: false,
            api: "try_send",
            first_param_base_type: "Sender",
            required_effect: "concurrency",
        }),
        "close_sender" => Some(ResourceProtocolOp {
            kind: ResourceKind::Sender,
            terminal: true,
            api: "close_sender",
            first_param_base_type: "Sender",
            required_effect: "concurrency",
        }),
        "recv" => Some(ResourceProtocolOp {
            kind: ResourceKind::Receiver,
            terminal: false,
            api: "recv",
            first_param_base_type: "Receiver",
            required_effect: "concurrency",
        }),
        "try_recv" => Some(ResourceProtocolOp {
            kind: ResourceKind::Receiver,
            terminal: false,
            api: "try_recv",
            first_param_base_type: "Receiver",
            required_effect: "concurrency",
        }),
        "recv_timeout" => Some(ResourceProtocolOp {
            kind: ResourceKind::Receiver,
            terminal: false,
            api: "recv_timeout",
            first_param_base_type: "Receiver",
            required_effect: "concurrency",
        }),
        "close_receiver" => Some(ResourceProtocolOp {
            kind: ResourceKind::Receiver,
            terminal: true,
            api: "close_receiver",
            first_param_base_type: "Receiver",
            required_effect: "concurrency",
        }),
        "lock_int" => Some(ResourceProtocolOp {
            kind: ResourceKind::IntMutex,
            terminal: false,
            api: "lock_int",
            first_param_base_type: "IntMutex",
            required_effect: "concurrency",
        }),
        "unlock_int" => Some(ResourceProtocolOp {
            kind: ResourceKind::IntMutex,
            terminal: false,
            api: "unlock_int",
            first_param_base_type: "IntMutex",
            required_effect: "concurrency",
        }),
        "close_mutex" => Some(ResourceProtocolOp {
            kind: ResourceKind::IntMutex,
            terminal: true,
            api: "close_mutex",
            first_param_base_type: "IntMutex",
            required_effect: "concurrency",
        }),
        "read_lock_int" => Some(ResourceProtocolOp {
            kind: ResourceKind::IntRwLock,
            terminal: false,
            api: "read_lock_int",
            first_param_base_type: "IntRwLock",
            required_effect: "concurrency",
        }),
        "write_lock_int" => Some(ResourceProtocolOp {
            kind: ResourceKind::IntRwLock,
            terminal: false,
            api: "write_lock_int",
            first_param_base_type: "IntRwLock",
            required_effect: "concurrency",
        }),
        "write_unlock_int" => Some(ResourceProtocolOp {
            kind: ResourceKind::IntRwLock,
            terminal: false,
            api: "write_unlock_int",
            first_param_base_type: "IntRwLock",
            required_effect: "concurrency",
        }),
        "close_rwlock" => Some(ResourceProtocolOp {
            kind: ResourceKind::IntRwLock,
            terminal: true,
            api: "close_rwlock",
            first_param_base_type: "IntRwLock",
            required_effect: "concurrency",
        }),
        "join_task" => Some(ResourceProtocolOp {
            kind: ResourceKind::Task,
            terminal: true,
            api: "join_task",
            first_param_base_type: "Task",
            required_effect: "concurrency",
        }),
        "cancel_task" => Some(ResourceProtocolOp {
            kind: ResourceKind::Task,
            terminal: true,
            api: "cancel_task",
            first_param_base_type: "Task",
            required_effect: "concurrency",
        }),
        "file_read_line" => Some(ResourceProtocolOp {
            kind: ResourceKind::FileHandle,
            terminal: false,
            api: "file_read_line",
            first_param_base_type: "FileHandle",
            required_effect: "fs",
        }),
        "file_write_str" => Some(ResourceProtocolOp {
            kind: ResourceKind::FileHandle,
            terminal: false,
            api: "file_write_str",
            first_param_base_type: "FileHandle",
            required_effect: "fs",
        }),
        "file_close" => Some(ResourceProtocolOp {
            kind: ResourceKind::FileHandle,
            terminal: true,
            api: "file_close",
            first_param_base_type: "FileHandle",
            required_effect: "fs",
        }),
        "tcp_send" => Some(ResourceProtocolOp {
            kind: ResourceKind::TcpHandle,
            terminal: false,
            api: "tcp_send",
            first_param_base_type: "TcpStream",
            required_effect: "net",
        }),
        "tcp_recv" => Some(ResourceProtocolOp {
            kind: ResourceKind::TcpHandle,
            terminal: false,
            api: "tcp_recv",
            first_param_base_type: "TcpStream",
            required_effect: "net",
        }),
        "tcp_close" => Some(ResourceProtocolOp {
            kind: ResourceKind::TcpHandle,
            terminal: true,
            api: "tcp_close",
            // `tcp_close[S: TcpSocket](socket: S)` closes listeners and streams.
            first_param_base_type: "S",
            required_effect: "net",
        }),
        "tls_send" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_send",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_send_bytes" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_send_bytes",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_send_timeout" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_send_timeout",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_send_bytes_timeout" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_send_bytes_timeout",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_recv" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_recv",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_recv_u32" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_recv_u32",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_recv_bytes" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_recv_bytes",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_recv_bytes_u32" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_recv_bytes_u32",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_async_send_submit" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_async_send_submit",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_async_recv_submit" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_async_recv_submit",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_async_recv_submit_u32" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_async_recv_submit_u32",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_async_send" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_async_send",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_async_recv" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_async_recv",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_async_recv_u32" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_async_recv_u32",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_recv_exact_deadline" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_recv_exact_deadline",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_recv_exact_deadline_u32" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_recv_exact_deadline_u32",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_recv_exact" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_recv_exact",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_recv_exact_u32" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_recv_exact_u32",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_recv_framed_deadline" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_recv_framed_deadline",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_recv_framed_deadline_u32" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_recv_framed_deadline_u32",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_recv_framed" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_recv_framed",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_recv_framed_u32" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_recv_framed_u32",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_version_code" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_version_code",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_version" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_version",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_peer_subject" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_peer_subject",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_peer_issuer" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_peer_issuer",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_peer_fingerprint_sha256" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_peer_fingerprint_sha256",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_peer_san_entries" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_peer_san_entries",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_peer_cn" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: false,
            api: "tls_peer_cn",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "tls_close" => Some(ResourceProtocolOp {
            kind: ResourceKind::TlsStream,
            terminal: true,
            api: "tls_close",
            first_param_base_type: "TlsStream",
            required_effect: "net",
        }),
        "udp_send_to" => Some(ResourceProtocolOp {
            kind: ResourceKind::UdpHandle,
            terminal: false,
            api: "udp_send_to",
            first_param_base_type: "UdpSocket",
            required_effect: "net",
        }),
        "udp_recv_from" => Some(ResourceProtocolOp {
            kind: ResourceKind::UdpHandle,
            terminal: false,
            api: "udp_recv_from",
            first_param_base_type: "UdpSocket",
            required_effect: "net",
        }),
        "udp_close" => Some(ResourceProtocolOp {
            kind: ResourceKind::UdpHandle,
            terminal: true,
            api: "udp_close",
            first_param_base_type: "UdpSocket",
            required_effect: "net",
        }),
        "async_wait_int" => Some(ResourceProtocolOp {
            kind: ResourceKind::AsyncIntOp,
            terminal: true,
            api: "async_wait_int",
            first_param_base_type: "AsyncIntOp",
            required_effect: "net",
        }),
        "async_wait_string" => Some(ResourceProtocolOp {
            kind: ResourceKind::AsyncStringOp,
            terminal: true,
            api: "async_wait_string",
            first_param_base_type: "AsyncStringOp",
            required_effect: "net",
        }),
        "is_running" => Some(ResourceProtocolOp {
            kind: ResourceKind::ProcessHandle,
            terminal: false,
            api: "is_running",
            first_param_base_type: "ProcHandle",
            required_effect: "proc",
        }),
        "wait" => Some(ResourceProtocolOp {
            kind: ResourceKind::ProcessHandle,
            terminal: true,
            api: "wait",
            first_param_base_type: "ProcHandle",
            required_effect: "proc",
        }),
        "kill" => Some(ResourceProtocolOp {
            kind: ResourceKind::ProcessHandle,
            terminal: true,
            api: "kill",
            first_param_base_type: "ProcHandle",
            required_effect: "proc",
        }),
        _ => None,
    }
}

fn clear_resource_state_for_var(name: &str, state: &mut ResourceStateMap) {
    state.retain(|(var, _), _| var != name);
}

fn extract_tuple_field_type(ty: &str, index: usize) -> Option<String> {
    let trimmed = ty.trim();
    if !(trimmed.starts_with('(') && trimmed.ends_with(')')) {
        return None;
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    split_top_level(inner).get(index).cloned()
}

fn contains_unresolved_type(ty: &str) -> bool {
    ty.contains("<?>")
}

fn is_symbolic_generic_name(ty: &str) -> bool {
    if ty.len() > 4 || ty.contains('[') || ty.contains(']') || ty.contains(',') || ty.contains('.')
    {
        return false;
    }
    ty.chars().all(|ch| ch.is_ascii_uppercase())
}

fn contains_symbolic_generic_type(ty: &str) -> bool {
    if is_symbolic_generic_name(ty) {
        return true;
    }
    extract_generic_args(ty)
        .map(|args| args.iter().any(|arg| contains_symbolic_generic_type(arg)))
        .unwrap_or(false)
}

/// Binds the generic parameters in `expected` from the matching parts of
/// `found`. The first binding of a parameter wins: a later value of another
/// integer width is accepted only where it is a value (`x: T`) and widens
/// losslessly into the bound type, and never inside a type argument
/// (`v: Vec[T]`), because a container is not converted. Code generation
/// instantiates generic functions in the same order, so a call this accepts
/// builds with the same bindings.
fn infer_generic_bindings(
    expected: &str,
    found: &str,
    generic_params: &BTreeSet<String>,
    bindings: &mut BTreeMap<String, String>,
) -> bool {
    infer_generic_bindings_at(expected, found, generic_params, bindings, false)
}

fn infer_generic_bindings_at(
    expected: &str,
    found: &str,
    generic_params: &BTreeSet<String>,
    bindings: &mut BTreeMap<String, String>,
    in_type_argument: bool,
) -> bool {
    if generic_params.contains(expected) {
        if let Some(bound) = bindings.get(expected).cloned() {
            if let (Some(bound_kind), Some(found_kind)) =
                (parse_integer_kind(&bound), parse_integer_kind(found))
            {
                return integer_kinds_match_exact(bound_kind, found_kind)
                    || (!in_type_argument
                        && integer_conversion_is_lossless(bound_kind, found_kind));
            }
            if let Some(bound_dyn_trait) = parse_dyn_trait_name(&bound) {
                if let Some(found_dyn_trait) = parse_dyn_trait_name(found) {
                    let bound_name = bound_dyn_trait
                        .rsplit('.')
                        .next()
                        .unwrap_or(&bound_dyn_trait);
                    let found_name = found_dyn_trait
                        .rsplit('.')
                        .next()
                        .unwrap_or(&found_dyn_trait);
                    return bound_name == found_name;
                }
                return true;
            }
            if contains_unresolved_type(&bound) && !contains_unresolved_type(found) {
                bindings.insert(expected.to_string(), found.to_string());
                return true;
            }
            if contains_unresolved_type(found) && !contains_unresolved_type(&bound) {
                return true;
            }
            let compatible = if in_type_argument {
                type_argument_compatible(&bound, found)
            } else {
                type_compatible(&bound, found)
            };
            if compatible {
                bindings.insert(expected.to_string(), merge_types(&bound, found));
                return true;
            }
            return false;
        }
        bindings.insert(expected.to_string(), found.to_string());
        return true;
    }

    let expected_args = extract_generic_args(expected).unwrap_or_default();
    let found_args = extract_generic_args(found).unwrap_or_default();
    if expected_args.is_empty() || found_args.is_empty() {
        return if in_type_argument {
            type_argument_compatible(expected, found)
        } else {
            type_compatible(expected, found)
        };
    }

    if base_type_name(expected) != base_type_name(found) || expected_args.len() != found_args.len()
    {
        return false;
    }

    for (expected_arg, found_arg) in expected_args.iter().zip(found_args.iter()) {
        if !infer_generic_bindings_at(expected_arg, found_arg, generic_params, bindings, true) {
            return false;
        }
    }
    true
}

fn any_type_uses_generic_param(types: &[String], generic: &str) -> bool {
    types.iter().any(|ty| type_uses_generic_param(ty, generic))
}

fn type_uses_generic_param(ty: &str, generic: &str) -> bool {
    if ty == generic {
        return true;
    }
    extract_generic_args(ty)
        .map(|args| {
            args.iter()
                .any(|arg| type_uses_generic_param(arg.as_str(), generic))
        })
        .unwrap_or(false)
}

fn substitute_type_vars(
    ty: &str,
    bindings: &BTreeMap<String, String>,
    generic_params: &BTreeSet<String>,
) -> String {
    if generic_params.contains(ty) {
        return bindings
            .get(ty)
            .cloned()
            .unwrap_or_else(|| "<?>".to_string());
    }

    let Some(args) = extract_generic_args(ty) else {
        return ty.to_string();
    };

    let substituted = args
        .iter()
        .map(|arg| substitute_type_vars(arg, bindings, generic_params))
        .collect::<Vec<_>>();
    format!("{}[{}]", base_type_name(ty), substituted.join(", "))
}

fn bindings_from_applied_type(
    applied_ty: &str,
    generic_params: &[String],
) -> Option<BTreeMap<String, String>> {
    if generic_params.is_empty() {
        return Some(BTreeMap::new());
    }

    let args = extract_generic_args(applied_ty)?;
    if args.len() != generic_params.len() {
        return None;
    }

    let mut out = BTreeMap::new();
    for (param, arg) in generic_params.iter().zip(args.into_iter()) {
        out.insert(param.clone(), arg);
    }
    Some(out)
}

fn await_bridge_submit_type(ty: &str) -> Option<String> {
    if base_type_name(ty) != "Result" {
        return None;
    }
    let args = extract_generic_args(ty)?;
    if args.len() != 2 {
        return None;
    }
    let ok = args[0].trim();
    let err = args[1].trim();
    match (ok, err) {
        ("AsyncIntOp", "NetError") => Some("Result[Int, NetError]".to_string()),
        ("AsyncStringOp", "NetError") => Some("Result[Bytes, NetError]".to_string()),
        ("AsyncIntOp", "TlsError") => Some("Result[Int, TlsError]".to_string()),
        ("AsyncStringOp", "TlsError") => Some("Result[Bytes, TlsError]".to_string()),
        ("AsyncFsBoolOp", "FsError") => Some("Result[Bool, FsError]".to_string()),
        ("AsyncFsTextOp", "FsError") => Some("Result[String, FsError]".to_string()),
        ("AsyncFsBytesOp", "FsError") => Some("Result[Bytes, FsError]".to_string()),
        _ => None,
    }
}

fn merge_types(a: &str, b: &str) -> String {
    if a == b {
        return a.to_string();
    }
    if a == "<?>" {
        return b.to_string();
    }
    if b == "<?>" {
        return a.to_string();
    }

    if a.starts_with("Option[") && b.starts_with("Option[") {
        let args_a = extract_generic_args(a).unwrap_or_default();
        let args_b = extract_generic_args(b).unwrap_or_default();
        if args_a.len() == 1 && args_b.len() == 1 {
            return format!("Option[{}]", merge_types(&args_a[0], &args_b[0]));
        }
    }

    if a.starts_with("Result[") && b.starts_with("Result[") {
        let args_a = extract_generic_args(a).unwrap_or_default();
        let args_b = extract_generic_args(b).unwrap_or_default();
        if args_a.len() == 2 && args_b.len() == 2 {
            return format!(
                "Result[{}, {}]",
                merge_types(&args_a[0], &args_b[0]),
                merge_types(&args_a[1], &args_b[1])
            );
        }
    }

    if a.starts_with("Async[") && b.starts_with("Async[") {
        let args_a = extract_generic_args(a).unwrap_or_default();
        let args_b = extract_generic_args(b).unwrap_or_default();
        if args_a.len() == 1 && args_b.len() == 1 {
            return format!("Async[{}]", merge_types(&args_a[0], &args_b[0]));
        }
    }

    let args_a = extract_generic_args(a).unwrap_or_default();
    let args_b = extract_generic_args(b).unwrap_or_default();
    if !args_a.is_empty()
        && !args_b.is_empty()
        && base_type_name(a) == base_type_name(b)
        && args_a.len() == args_b.len()
    {
        let merged = args_a
            .iter()
            .zip(args_b.iter())
            .map(|(left, right)| merge_types(left, right))
            .collect::<Vec<_>>();
        return format!("{}[{}]", base_type_name(a), merged.join(", "));
    }

    "<?>".to_string()
}

/// An integer literal, or `+ - * /` and unary `-` over integer literals.
fn is_integer_literal_expr(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Int(..) => true,
        ir::ExprKind::Unary {
            op: crate::ast::UnaryOp::Neg,
            expr,
        } => is_integer_literal_expr(expr),
        ir::ExprKind::Binary { op, lhs, rhs } => {
            matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div)
                && is_integer_literal_expr(lhs)
                && is_integer_literal_expr(rhs)
        }
        _ => false,
    }
}

fn parse_integer_kind(ty: &str) -> Option<IntegerKind> {
    match base_type_name(ty) {
        "Int" => Some(IntegerKind::Int),
        "ISize" => Some(IntegerKind::ISize),
        "USize" | "UInt" => Some(IntegerKind::USize),
        "Int8" => Some(IntegerKind::Fixed {
            signed: true,
            bits: 8,
        }),
        "Int16" => Some(IntegerKind::Fixed {
            signed: true,
            bits: 16,
        }),
        "Int32" => Some(IntegerKind::Fixed {
            signed: true,
            bits: 32,
        }),
        "Int64" => Some(IntegerKind::Fixed {
            signed: true,
            bits: 64,
        }),
        "Int128" => Some(IntegerKind::Fixed {
            signed: true,
            bits: 128,
        }),
        "UInt8" => Some(IntegerKind::Fixed {
            signed: false,
            bits: 8,
        }),
        "UInt16" => Some(IntegerKind::Fixed {
            signed: false,
            bits: 16,
        }),
        "UInt32" => Some(IntegerKind::Fixed {
            signed: false,
            bits: 32,
        }),
        "UInt64" => Some(IntegerKind::Fixed {
            signed: false,
            bits: 64,
        }),
        "UInt128" => Some(IntegerKind::Fixed {
            signed: false,
            bits: 128,
        }),
        _ => None,
    }
}

fn integer_kind_from_literal_kind(kind: ir::IntLiteralKind) -> IntegerKind {
    match (kind.signedness, kind.width) {
        (ir::IntLiteralSignedness::Signed, ir::IntLiteralWidth::W8) => IntegerKind::Fixed {
            signed: true,
            bits: 8,
        },
        (ir::IntLiteralSignedness::Signed, ir::IntLiteralWidth::W16) => IntegerKind::Fixed {
            signed: true,
            bits: 16,
        },
        (ir::IntLiteralSignedness::Signed, ir::IntLiteralWidth::W32) => IntegerKind::Fixed {
            signed: true,
            bits: 32,
        },
        (ir::IntLiteralSignedness::Signed, ir::IntLiteralWidth::W64) => IntegerKind::Fixed {
            signed: true,
            bits: 64,
        },
        (ir::IntLiteralSignedness::Signed, ir::IntLiteralWidth::W128) => IntegerKind::Fixed {
            signed: true,
            bits: 128,
        },
        (ir::IntLiteralSignedness::Unsigned, ir::IntLiteralWidth::W8) => IntegerKind::Fixed {
            signed: false,
            bits: 8,
        },
        (ir::IntLiteralSignedness::Unsigned, ir::IntLiteralWidth::W16) => IntegerKind::Fixed {
            signed: false,
            bits: 16,
        },
        (ir::IntLiteralSignedness::Unsigned, ir::IntLiteralWidth::W32) => IntegerKind::Fixed {
            signed: false,
            bits: 32,
        },
        (ir::IntLiteralSignedness::Unsigned, ir::IntLiteralWidth::W64) => IntegerKind::Fixed {
            signed: false,
            bits: 64,
        },
        (ir::IntLiteralSignedness::Unsigned, ir::IntLiteralWidth::W128) => IntegerKind::Fixed {
            signed: false,
            bits: 128,
        },
    }
}

fn integer_kind_type_name(kind: IntegerKind) -> &'static str {
    match kind {
        IntegerKind::Int => "Int",
        IntegerKind::ISize => "ISize",
        IntegerKind::USize => "USize",
        IntegerKind::Fixed {
            signed: true,
            bits: 8,
        } => "Int8",
        IntegerKind::Fixed {
            signed: true,
            bits: 16,
        } => "Int16",
        IntegerKind::Fixed {
            signed: true,
            bits: 32,
        } => "Int32",
        IntegerKind::Fixed {
            signed: true,
            bits: 64,
        } => "Int64",
        IntegerKind::Fixed {
            signed: true,
            bits: 128,
        } => "Int128",
        IntegerKind::Fixed {
            signed: false,
            bits: 8,
        } => "UInt8",
        IntegerKind::Fixed {
            signed: false,
            bits: 16,
        } => "UInt16",
        IntegerKind::Fixed {
            signed: false,
            bits: 32,
        } => "UInt32",
        IntegerKind::Fixed {
            signed: false,
            bits: 64,
        } => "UInt64",
        IntegerKind::Fixed {
            signed: false,
            bits: 128,
        } => "UInt128",
        IntegerKind::Fixed { .. } => "<?>",
    }
}

fn integer_unsigned_max(bits: u8) -> u128 {
    if bits == 128 {
        u128::MAX
    } else {
        (1_u128 << bits) - 1
    }
}

fn integer_signed_max(bits: u8) -> u128 {
    (1_u128 << (bits - 1)) - 1
}

fn integer_signed_min_magnitude(bits: u8) -> u128 {
    1_u128 << (bits - 1)
}

fn integer_kind_range_text(kind: IntegerKind) -> (String, String) {
    match kind {
        IntegerKind::Int => (i64::MIN.to_string(), i64::MAX.to_string()),
        IntegerKind::ISize => (i64::MIN.to_string(), i64::MAX.to_string()),
        IntegerKind::USize => ("0".to_string(), u64::MAX.to_string()),
        IntegerKind::Fixed { signed: true, bits } => (
            format!("-{}", integer_signed_min_magnitude(bits)),
            integer_signed_max(bits).to_string(),
        ),
        IntegerKind::Fixed {
            signed: false,
            bits,
        } => ("0".to_string(), integer_unsigned_max(bits).to_string()),
    }
}

/// The value of an integer literal pattern or range-pattern bound.
fn integer_pattern_literal_value(value: crate::ast::IntPatternValue) -> IntegerLiteralValue {
    if value.is_negative() {
        IntegerLiteralValue::NegativeMagnitude(value.magnitude())
    } else {
        IntegerLiteralValue::NonNegative(value.magnitude())
    }
}

fn integer_literal_value_text(value: IntegerLiteralValue) -> String {
    match value {
        IntegerLiteralValue::NonNegative(v) => v.to_string(),
        IntegerLiteralValue::NegativeMagnitude(v) => format!("-{v}"),
    }
}

fn integer_literal_fits_kind(value: IntegerLiteralValue, kind: IntegerKind) -> bool {
    match kind {
        IntegerKind::Int => match value {
            IntegerLiteralValue::NonNegative(v) => v <= i64::MAX as u128,
            IntegerLiteralValue::NegativeMagnitude(v) => v <= (i64::MAX as u128) + 1,
        },
        IntegerKind::ISize => match value {
            IntegerLiteralValue::NonNegative(v) => v <= i64::MAX as u128,
            IntegerLiteralValue::NegativeMagnitude(v) => v <= (i64::MAX as u128) + 1,
        },
        IntegerKind::USize => match value {
            IntegerLiteralValue::NonNegative(v) => v <= u64::MAX as u128,
            IntegerLiteralValue::NegativeMagnitude(_) => false,
        },
        IntegerKind::Fixed { signed: true, bits } => match value {
            IntegerLiteralValue::NonNegative(v) => v <= integer_signed_max(bits),
            IntegerLiteralValue::NegativeMagnitude(v) => v <= integer_signed_min_magnitude(bits),
        },
        IntegerKind::Fixed {
            signed: false,
            bits,
        } => match value {
            IntegerLiteralValue::NonNegative(v) => v <= integer_unsigned_max(bits),
            IntegerLiteralValue::NegativeMagnitude(_) => false,
        },
    }
}

fn integer_kind_props(kind: IntegerKind) -> (bool, u8) {
    match kind {
        IntegerKind::Int => (true, 64),
        IntegerKind::ISize => (true, 64),
        IntegerKind::USize => (false, 64),
        IntegerKind::Fixed { signed, bits } => (signed, bits),
    }
}

fn integer_conversion_is_lossless(expected: IntegerKind, found: IntegerKind) -> bool {
    let (expected_signed, expected_bits) = integer_kind_props(expected);
    let (found_signed, found_bits) = integer_kind_props(found);

    match (expected_signed, found_signed) {
        (true, true) => found_bits <= expected_bits,
        (true, false) => expected_bits > found_bits,
        (false, false) => found_bits <= expected_bits,
        (false, true) => false,
    }
}

fn integer_kinds_match_exact(left: IntegerKind, right: IntegerKind) -> bool {
    left == right
}

/// A numeric type for conversions: integer width and signedness, or float
/// width (`Int`, `ISize` and `USize` are 64-bit).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NumericKind {
    Integer { signed: bool, bits: u32 },
    Float { bits: u32 },
}

impl NumericKind {
    fn is_float(self) -> bool {
        matches!(self, NumericKind::Float { .. })
    }

    /// Every value of `self` is exactly representable in `to`.
    fn converts_exactly_to(self, to: NumericKind) -> bool {
        match (self, to) {
            (
                NumericKind::Integer {
                    signed: s1,
                    bits: b1,
                },
                NumericKind::Integer {
                    signed: s2,
                    bits: b2,
                },
            ) => (s1 == s2 && b2 >= b1) || (!s1 && s2 && b2 > b1),
            // A float holds integers up to its mantissa width exactly.
            (NumericKind::Integer { bits, .. }, NumericKind::Float { bits: 32 }) => bits <= 16,
            (NumericKind::Integer { bits, .. }, NumericKind::Float { .. }) => bits <= 32,
            (NumericKind::Float { bits: b1 }, NumericKind::Float { bits: b2 }) => b2 >= b1,
            (NumericKind::Float { .. }, NumericKind::Integer { .. }) => false,
        }
    }
}

fn numeric_kind(ty: &str) -> Option<NumericKind> {
    if let Some(kind) = parse_integer_kind(ty) {
        return Some(match kind {
            IntegerKind::Int | IntegerKind::ISize => NumericKind::Integer {
                signed: true,
                bits: 64,
            },
            IntegerKind::USize => NumericKind::Integer {
                signed: false,
                bits: 64,
            },
            IntegerKind::Fixed { signed, bits } => NumericKind::Integer {
                signed,
                bits: u32::from(bits),
            },
        });
    }
    parse_float_kind(ty).map(|kind| NumericKind::Float {
        bits: if kind == FloatKind::F32 { 32 } else { 64 },
    })
}

/// Target type of a conversion method suffix (`u8` in `checked_to_u8`).
fn numeric_type_for_suffix(suffix: &str) -> Option<&'static str> {
    Some(match suffix {
        "int" => "Int",
        "isize" => "ISize",
        "usize" => "USize",
        "i8" => "Int8",
        "i16" => "Int16",
        "i32" => "Int32",
        "i64" => "Int64",
        "i128" => "Int128",
        "u8" => "UInt8",
        "u16" => "UInt16",
        "u32" => "UInt32",
        "u64" => "UInt64",
        "u128" => "UInt128",
        "f32" => "Float32",
        "f64" => "Float64",
        _ => return None,
    })
}

/// Conversion method suffix of a numeric type (`UInt8` → `u8`).
fn numeric_method_suffix(ty: &str) -> Option<&'static str> {
    Some(match base_type_name(ty) {
        "Int" => "int",
        "ISize" => "isize",
        "USize" | "UInt" => "usize",
        "Int8" => "i8",
        "Int16" => "i16",
        "Int32" => "i32",
        "Int64" => "i64",
        "Int128" => "i128",
        "UInt8" => "u8",
        "UInt16" => "u16",
        "UInt32" => "u32",
        "UInt64" => "u64",
        "UInt128" => "u128",
        "Float32" => "f32",
        "Float64" | "Float" => "f64",
        _ => return None,
    })
}

fn parse_float_kind(ty: &str) -> Option<FloatKind> {
    match base_type_name(ty) {
        "Float32" => Some(FloatKind::F32),
        "Float64" | "Float" => Some(FloatKind::F64),
        _ => None,
    }
}

fn float_kind_type_name(kind: FloatKind) -> &'static str {
    match kind {
        FloatKind::F32 => "Float32",
        FloatKind::F64 => "Float64",
    }
}

const BUILTIN_TYPE_NAMES: &[&str] = &[
    "()",
    "Bool",
    "String",
    "Char",
    "Bytes",
    "ByteBuffer",
    "JsonValue",
    "Option",
    "Result",
    "Async",
    "Ref",
    "RefMut",
    "Tuple",
    "Vec",
    "Map",
    "Set",
    "Deque",
    "Int",
    "Float",
    "Float32",
    "Float64",
    "ISize",
    "USize",
    "UInt",
];

/// Maps primitive type spellings from other languages to AICore names.
fn foreign_primitive_type_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "i8" => "Int8",
        "i16" => "Int16",
        "i32" | "I32" => "Int32",
        "i64" | "I64" => "Int64",
        "i128" | "I128" => "Int128",
        "u8" | "U8" => "UInt8",
        "u16" | "U16" => "UInt16",
        "u32" | "U32" => "UInt32",
        "u64" | "U64" => "UInt64",
        "u128" | "U128" => "UInt128",
        "isize" => "ISize",
        "usize" => "USize",
        "f32" | "F32" => "Float32",
        "f64" | "F64" | "double" => "Float64",
        "int" | "integer" | "Integer" => "Int",
        "float" => "Float",
        "bool" | "boolean" | "Boolean" => "Bool",
        "str" | "string" | "Str" => "String",
        "char" => "Char",
        "Unit" | "unit" | "void" | "Void" => "()",
        "List" | "Array" => "Vec",
        "HashMap" | "Dict" | "Dictionary" => "Map",
        "HashSet" => "Set",
        _ => return None,
    })
}

/// Whether an argument has a local whose type a later use can still fix.
fn names_open_local(args: &[ir::Expr], locals: &BTreeMap<String, String>) -> bool {
    let mut found = false;
    for arg in args {
        crate::ownership::visit_expr(arg, &mut |expr| {
            if let ir::ExprKind::Var(name) = &expr.kind {
                found |= (locals.get(name)).is_some_and(|ty| contains_unresolved_type(ty));
            }
        });
    }
    found
}

/// Whether the value of `expr` has a number literal without a type of its own:
/// `7`, `-7`, `7 + 1`, `Some(7)` or `(7, x)`.
fn takes_type_of_context(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Int(..) | ir::ExprKind::Float(..) => true,
        ir::ExprKind::Unary { expr, .. } => takes_type_of_context(expr),
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            takes_type_of_context(lhs) || takes_type_of_context(rhs)
        }
        ir::ExprKind::Call { args, .. } => args.iter().any(takes_type_of_context),
        ir::ExprKind::StructInit { fields, .. } => fields
            .iter()
            .any(|(_, value, _)| takes_type_of_context(value)),
        ir::ExprKind::Block { block } => {
            (block.tail.as_ref()).is_some_and(|tail| takes_type_of_context(tail))
        }
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CapturedMutationKind {
    Assign,
    MutableBorrow,
    /// A call of the named `&mut self` method on the captured variable.
    MutatingMethodCall(String),
}

impl CapturedMutation {
    /// The change is in a closure that is written as the argument of
    /// `panic.catch`.
    fn refuse_in_catch(&self, file: &str) -> Diagnostic {
        let name = &self.name;
        let what = match &self.kind {
            CapturedMutationKind::Assign => format!("assign to captured variable '{name}'"),
            CapturedMutationKind::MutableBorrow => {
                format!("mutably borrow captured variable '{name}'")
            }
            CapturedMutationKind::MutatingMethodCall(method) => {
                format!("call `&mut self` method '{method}' on captured variable '{name}'")
            }
        };
        let message = format!("the body of 'panic.catch' cannot {what}");
        Diagnostic::error("E1341", message, file, self.span).with_help(format!(
            "a panic could leave '{name}' half changed: change a variable of the body, return the new value, and assign it to '{name}' in the `Ok` case"
        ))
    }
}

/// What the checker knows about the places that a program changes.
struct PlaceUses<'a> {
    /// See `TypecheckOutput::mutable_receiver_calls`.
    calls: &'a BTreeMap<ir::NodeId, MutableReceiverCall>,
    /// See `TypecheckOutput::vec_elements`.
    vec_elements: &'a BTreeSet<ir::NodeId>,
}

impl PlaceUses<'_> {
    /// The binding at the root of a place expression (`a` in `a.b[0].c`).
    fn root_name<'e>(&self, expr: &'e ir::Expr) -> Option<&'e str> {
        match &expr.kind {
            ir::ExprKind::Var(name) => Some(name),
            ir::ExprKind::FieldAccess { base, .. } => self.root_name(base),
            _ if !self.vec_elements.contains(&expr.node) => None,
            _ => ir::element_access(expr).and_then(|(vec, _)| self.root_name(vec)),
        }
    }
}

#[derive(Debug, Clone)]
struct CapturedMutation {
    name: String,
    span: crate::span::Span,
    kind: CapturedMutationKind,
}

fn bound_in_scopes(scopes: &[BTreeSet<String>], name: &str) -> bool {
    scopes.iter().any(|scope| scope.contains(name))
}

/// Whether a change of the variable `name`, or of what it leads to when
/// `is_inside` is set, only reaches the copy that the closure captured. A
/// captured reference leads to the original.
fn changes_capture(
    name: &str,
    is_inside: bool,
    outer: &BTreeMap<String, String>,
    scopes: &[BTreeSet<String>],
) -> bool {
    !bound_in_scopes(scopes, name)
        && outer
            .get(name)
            .is_some_and(|ty| !(is_inside && references::is_reference_type(ty)))
}

fn collect_captured_mutations_in_block(
    block: &ir::Block,
    outer: &BTreeMap<String, String>,
    uses: &PlaceUses,
    scopes: &mut Vec<BTreeSet<String>>,
    out: &mut Vec<CapturedMutation>,
) {
    scopes.push(BTreeSet::new());
    for stmt in &block.stmts {
        match stmt {
            ir::Stmt::Let { name, expr, .. } => {
                collect_captured_mutations_in_expr(expr, outer, uses, scopes, out);
                scopes.last_mut().expect("block scope").insert(name.clone());
            }
            ir::Stmt::Assign {
                target,
                path,
                expr,
                span,
                ..
            } => {
                collect_captured_mutations_in_expr(expr, outer, uses, scopes, out);
                if changes_capture(target, !path.is_empty(), outer, scopes) {
                    out.push(CapturedMutation {
                        name: target.clone(),
                        span: *span,
                        kind: CapturedMutationKind::Assign,
                    });
                }
            }
            ir::Stmt::Expr { expr, .. } | ir::Stmt::Assert { expr, .. } => {
                collect_captured_mutations_in_expr(expr, outer, uses, scopes, out);
            }
            ir::Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    collect_captured_mutations_in_expr(expr, outer, uses, scopes, out);
                }
            }
        }
    }
    if let Some(tail) = &block.tail {
        collect_captured_mutations_in_expr(tail, outer, uses, scopes, out);
    }
    scopes.pop();
}

fn collect_captured_mutations_in_expr(
    expr: &ir::Expr,
    outer: &BTreeMap<String, String>,
    uses: &PlaceUses,
    scopes: &mut Vec<BTreeSet<String>>,
    out: &mut Vec<CapturedMutation>,
) {
    match &expr.kind {
        // A nested closure is checked on its own when the checker reaches it.
        ir::ExprKind::Closure { .. } => {}
        ir::ExprKind::Borrow {
            mutable: true,
            expr: inner,
        } => {
            if let Some(name) = uses.root_name(inner) {
                let is_inside = !matches!(inner.kind, ir::ExprKind::Var(_));
                if changes_capture(name, is_inside, outer, scopes) {
                    out.push(CapturedMutation {
                        name: name.to_string(),
                        span: expr.span,
                        kind: CapturedMutationKind::MutableBorrow,
                    });
                }
                for index in ir::place_indexes(inner) {
                    collect_captured_mutations_in_expr(index, outer, uses, scopes, out);
                }
            } else {
                collect_captured_mutations_in_expr(inner, outer, uses, scopes, out);
            }
        }
        ir::ExprKind::Match { expr, arms } => {
            collect_captured_mutations_in_expr(expr, outer, uses, scopes, out);
            for arm in arms {
                let mut bindings = BTreeSet::new();
                collect_pattern_bindings(&arm.pattern, &mut bindings);
                scopes.push(bindings);
                if let Some(guard) = &arm.guard {
                    collect_captured_mutations_in_expr(guard, outer, uses, scopes, out);
                }
                collect_captured_mutations_in_expr(&arm.body, outer, uses, scopes, out);
                scopes.pop();
            }
        }
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            collect_captured_mutations_in_expr(cond, outer, uses, scopes, out);
            collect_captured_mutations_in_block(then_block, outer, uses, scopes, out);
            collect_captured_mutations_in_block(else_block, outer, uses, scopes, out);
        }
        ir::ExprKind::While { cond, body, .. } => {
            collect_captured_mutations_in_expr(cond, outer, uses, scopes, out);
            collect_captured_mutations_in_block(body, outer, uses, scopes, out);
        }
        ir::ExprKind::Loop { body, .. }
        | ir::ExprKind::UnsafeBlock { block: body }
        | ir::ExprKind::Block { block: body } => {
            collect_captured_mutations_in_block(body, outer, uses, scopes, out);
        }
        ir::ExprKind::Break { expr, .. } | ir::ExprKind::Return { expr } => {
            if let Some(expr) = expr {
                collect_captured_mutations_in_expr(expr, outer, uses, scopes, out);
            }
        }
        ir::ExprKind::Call { callee, args, .. } => {
            if let Some(call) = uses.calls.get(&expr.node) {
                let receiver = call.receiver(callee, args);
                if let Some(root) = receiver.and_then(|place| uses.root_name(place)) {
                    if changes_capture(root, true, outer, scopes) {
                        out.push(CapturedMutation {
                            name: root.to_string(),
                            span: expr.span,
                            kind: CapturedMutationKind::MutatingMethodCall(call.method.clone()),
                        });
                    }
                }
            }
            collect_captured_mutations_in_expr(callee, outer, uses, scopes, out);
            for arg in args {
                collect_captured_mutations_in_expr(arg, outer, uses, scopes, out);
            }
        }
        ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                collect_captured_mutations_in_expr(arg, outer, uses, scopes, out);
            }
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            collect_captured_mutations_in_expr(lhs, outer, uses, scopes, out);
            collect_captured_mutations_in_expr(rhs, outer, uses, scopes, out);
        }
        ir::ExprKind::Unary { expr, .. }
        | ir::ExprKind::Borrow { expr, .. }
        | ir::ExprKind::Await { expr }
        | ir::ExprKind::Try { expr }
        | ir::ExprKind::FieldAccess { base: expr, .. } => {
            collect_captured_mutations_in_expr(expr, outer, uses, scopes, out)
        }
        ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                collect_captured_mutations_in_expr(value, outer, uses, scopes, out);
            }
        }
        ir::ExprKind::Int(_, ..)
        | ir::ExprKind::Float(_, ..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_)
        | ir::ExprKind::Continue { .. } => {}
    }
}

fn collect_pattern_bindings(pattern: &ir::Pattern, out: &mut BTreeSet<String>) {
    match &pattern.kind {
        ir::PatternKind::Var(name) => {
            out.insert(name.clone());
        }
        ir::PatternKind::Or { patterns } | ir::PatternKind::Variant { args: patterns, .. } => {
            for pattern in patterns {
                collect_pattern_bindings(pattern, out);
            }
        }
        ir::PatternKind::Struct { fields, .. } => {
            for field in fields {
                collect_pattern_bindings(&field.pattern, out);
            }
        }
        ir::PatternKind::Binding { name, pattern } => {
            out.insert(name.clone());
            collect_pattern_bindings(pattern, out);
        }
        ir::PatternKind::Wildcard
        | ir::PatternKind::Float(_)
        | ir::PatternKind::Range { .. }
        | ir::PatternKind::Int(_, ..)
        | ir::PatternKind::Bool(_)
        | ir::PatternKind::Char(_)
        | ir::PatternKind::String(_)
        | ir::PatternKind::Unit => {}
    }
}

/// The name of the entry module of a program without `module`.
pub(crate) const ROOT_MODULE: &str = "<root>";

fn is_std_module_name(module: &str) -> bool {
    module == "std" || module.starts_with("std.")
}

fn generic_names(generics: &[ir::GenericParam]) -> BTreeSet<String> {
    generics.iter().map(|param| param.name.clone()).collect()
}

fn canonical_builtin_type_name(base: &str) -> &str {
    match base {
        "Float" => "Float64",
        _ => base,
    }
}

/// The std module that defines a type the checker knows by name.
fn std_module_for_type(base: &str) -> Option<&'static str> {
    match base {
        "Vec" => Some("std.vec"),
        "Map" => Some("std.map"),
        "Set" => Some("std.set"),
        "Deque" => Some("std.deque"),
        "Bytes" => Some("std.bytes"),
        "ByteBuffer" => Some("std.buffer"),
        "JsonValue" => Some("std.json"),
        BOX_TYPE => Some(BOX_MODULE),
        _ => None,
    }
}

/// Builtin types that take no type arguments: the numeric primitives,
/// `Bool`, `Char` and `String`. `Int[Bool]` is E1250 (#511); before, the
/// checker accepted it and code generation failed with E5019.
fn is_non_generic_builtin_type(base: &str) -> bool {
    matches!(
        canonical_builtin_type_name(base),
        "Int" | "Float32" | "Float64" | "Bool" | "Char" | "String"
    ) || FIXED_WIDTH_INTEGER_PRIMITIVES.contains(&base)
}

fn preflight_builtin_type_known(base: &str) -> bool {
    matches!(
        base,
        "()" | "Bool"
            | "String"
            | "Char"
            | "Bytes"
            | "ByteBuffer"
            | "JsonValue"
            | "Option"
            | "Result"
            | "Async"
            | "Ref"
            | "RefMut"
            | "Tuple"
            | "Vec"
            | "Map"
            | "Set"
            | "Deque"
    ) || matches!(
        base,
        "Int" | "Float32" | "Float64" | "ISize" | "USize" | "UInt"
    ) || FIXED_WIDTH_INTEGER_PRIMITIVES
        .iter()
        .any(|primitive| primitive == &base)
}

fn preflight_callable_from_sig(
    module: Option<String>,
    name: String,
    sig: &FnSig,
    instantiated_params: Vec<String>,
    return_type: String,
    generic_bindings: BTreeMap<String, String>,
) -> PreflightCallable {
    let parameters = sig
        .param_names
        .iter()
        .cloned()
        .zip(instantiated_params)
        .map(|(name, ty)| PreflightParameter { name, ty })
        .collect::<Vec<_>>();
    let mut effects = sig.effects.iter().cloned().collect::<Vec<_>>();
    effects.sort();
    let mut capabilities = sig.capabilities.iter().cloned().collect::<Vec<_>>();
    capabilities.sort();

    PreflightCallable {
        signature: preflight_render_signature(
            module.as_deref(),
            &name,
            sig,
            &parameters,
            &return_type,
        ),
        module,
        name,
        parameters,
        return_type,
        effects,
        capabilities,
        generics: sig.generic_params.clone(),
        generic_bindings,
        is_async: sig.is_async,
        is_unsafe: sig.is_unsafe,
        is_extern: sig.is_extern,
        extern_abi: sig.extern_abi.clone(),
    }
}

fn preflight_render_signature(
    module: Option<&str>,
    name: &str,
    sig: &FnSig,
    parameters: &[PreflightParameter],
    return_type: &str,
) -> String {
    let mut prefix = String::new();
    if sig.is_extern {
        prefix.push_str("extern ");
        if let Some(abi) = &sig.extern_abi {
            prefix.push_str(abi);
            prefix.push(' ');
        }
    }
    if sig.is_unsafe {
        prefix.push_str("unsafe ");
    }
    if sig.is_async {
        prefix.push_str("async ");
    }

    let rendered_name = preflight_render_target(module, name);
    let generics = if sig.generic_params.is_empty() {
        String::new()
    } else {
        format!("[{}]", sig.generic_params.join(", "))
    };
    let params = parameters
        .iter()
        .map(|param| format!("{}: {}", param.name, param.ty))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{prefix}fn {rendered_name}{generics}({params}) -> {return_type}")
}

fn preflight_render_target(module: Option<&str>, name: &str) -> String {
    module
        .filter(|module| !module.is_empty() && *module != "<root>")
        .map(|module| format!("{module}.{name}"))
        .unwrap_or_else(|| name.to_string())
}

/// The sub-patterns of `V(a, b)` when the variant's payload is not a tuple.
/// The parser reads `V(a, b)` as `V((a, b))` with the same span as `V`, so
/// an explicit `V((a, b))` (a narrower inner span) is not unfolded.
fn folded_payload_args<'p>(
    pattern: &ir::Pattern,
    args: &'p [ir::Pattern],
    payload_ty: &str,
) -> Option<&'p [ir::Pattern]> {
    let [single] = args else {
        return None;
    };
    let ir::PatternKind::Variant { name, args: inner } = &single.kind else {
        return None;
    };
    if name != TUPLE_INTERNAL_NAME
        || single.span != pattern.span
        || payload_ty == "<?>"
        || base_type_name(payload_ty) == TUPLE_INTERNAL_NAME
    {
        return None;
    }
    Some(inner)
}

fn base_type_name(ty: &str) -> &str {
    ty.split('[').next().unwrap_or(ty)
}

fn method_name_key(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

/// Whether the type is a `Ref` or `RefMut`, or has one as a type argument.
fn contains_reference_type(ty: &str) -> bool {
    let is_inside = |args: Vec<String>| args.iter().any(|arg| contains_reference_type(arg));
    // Nearly every type of a program ends here.
    ty.contains("Ref")
        && (references::is_reference_type(ty) || extract_generic_args(ty).is_some_and(is_inside))
}

/// `Lease` of `Lease::drop`.
fn type_of_method(name: &str) -> &str {
    name.rsplit_once("::").map_or(name, |(ty, _)| ty)
}

/// Whether `name` is one of the calls that a `for` loop makes.
fn is_loop_helper(name: &str) -> bool {
    matches!(name, "aic_for_into_iter" | "aic_for_next_iter")
}

/// Whether the method is `drop` of the trait `Drop`, which the compiler calls.
fn is_drop_of_trait(trait_name: &str, method: &str) -> bool {
    Checker::unqualified_name(trait_name) == "Drop" && method_name_key(method) == "drop"
}

fn parse_dyn_trait_name(ty: &str) -> Option<String> {
    let trimmed = ty.trim();
    let rest = trimmed.strip_prefix("dyn ")?;
    let trait_name = rest.trim();
    if trait_name.is_empty() {
        None
    } else {
        Some(trait_name.to_string())
    }
}

fn type_uses_self(ty: &str) -> bool {
    if ty == "Self" {
        return true;
    }
    extract_generic_args(ty)
        .map(|args| args.iter().any(|arg| type_uses_self(arg)))
        .unwrap_or(false)
}

fn extract_generic_args(ty: &str) -> Option<Vec<String>> {
    let start = ty.find('[')?;
    let end = ty.rfind(']')?;
    if end <= start {
        return None;
    }
    let inner = &ty[start + 1..end];
    Some(split_top_level(inner))
}

fn is_c_abi_compatible_extern_param_type(ty: &str) -> bool {
    if canonical_builtin_type_name(base_type_name(ty)) == "String" {
        return extract_generic_args(ty).is_none() && !contains_unresolved_type(ty);
    }
    is_c_abi_compatible_extern_return_type(ty)
}

fn is_c_abi_compatible_extern_return_type(ty: &str) -> bool {
    if ty == "()" {
        return true;
    }
    if contains_unresolved_type(ty) {
        return false;
    }
    let base = canonical_builtin_type_name(base_type_name(ty));
    (matches!(
        base,
        "Int" | "Bool" | "Float32" | "Float64" | "Char" | "String"
    ) || FIXED_WIDTH_INTEGER_PRIMITIVES
        .iter()
        .any(|name| name == &base))
        && extract_generic_args(ty).is_none()
}

fn is_ident_byte(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphanumeric()
}

/// Checks for `total fn` bodies (VERIFY-T2, #487): a total function must
/// return for every input that satisfies its `requires`, without panicking
/// and without running forever.
///
/// - E2012: it declares `panic` or `diverge`, or calls a function that has
///   one of them.
/// - E2013: it calls something that is not known to be total (a function
///   without `total`, a closure, a trait method).
/// - E2014: it may run forever (`while`, `loop`, a `for` over an iterator,
///   recursion between total functions).
/// - E2015: an operation in it can trap at run time (unproven overflow,
///   division by zero, indexing, run-time contract checks).
impl Checker<'_> {
    /// Whether the code being checked is in the body of a total function
    /// (and not inside a closure there).
    fn total_active(&self) -> bool {
        self.total
            .as_ref()
            .is_some_and(|total| total.closure_depth == 0)
    }

    fn begin_total_function(&mut self, func: &ir::Function) {
        use crate::codegen::{divisor_facts, overflow_facts};
        let range_facts = func
            .requires
            .as_ref()
            .map(|requires| overflow_facts::range_facts_from_requires(func, requires))
            .unwrap_or_default();
        let divisor_facts = func
            .requires
            .as_ref()
            .map(|requires| divisor_facts::divisor_facts_from_requires(func, requires))
            .unwrap_or_default();
        self.total = Some(TotalContext {
            name: func.name.clone(),
            symbol: func.symbol,
            range_facts,
            divisor_facts,
            classified_calls: BTreeSet::new(),
            closure_depth: 0,
        });
        for effect in func
            .effects
            .iter()
            .filter(|effect| crate::effects::is_control_effect(effect))
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "E2012",
                    format!(
                        "total function '{}' declares effect '{}'",
                        func.name, effect
                    ),
                    self.file,
                    func.span,
                )
                .with_help(format!(
                    "a `total` function always returns; remove `{}` from `effects {{ ... }}`, or remove `total`",
                    effect
                )),
            );
        }
        if crate::contracts::ensures_checked_at_runtime(func, &self.types) {
            let span = func
                .ensures
                .as_ref()
                .map_or(func.span, |ensures| ensures.span);
            self.report_total_trap(
                span,
                "its `ensures` clause is checked at run time and panics when it does not hold"
                    .to_string(),
                "the compiler could not prove the postcondition; state it as a range the prover handles, or remove it until static verification (VERIFY-T3, #489) lands",
            );
        }
    }

    fn total_function_name(&self) -> String {
        self.total
            .as_ref()
            .map(|total| total.name.clone())
            .unwrap_or_default()
    }

    /// E2015 when the code is in a total function.
    fn report_total_trap(&mut self, span: crate::span::Span, message: String, help: &str) {
        if !self.total_active() {
            return;
        }
        let name = self.total_function_name();
        self.diagnostics.push(
            Diagnostic::error(
                "E2015",
                format!("total function '{}' may panic: {}", name, message),
                self.file,
                span,
            )
            .with_help(help.to_string()),
        );
    }

    /// E2014 when the code is in a total function.
    fn report_total_nontermination(
        &mut self,
        span: crate::span::Span,
        message: String,
        help: &str,
    ) {
        if !self.total_active() {
            return;
        }
        let name = self.total_function_name();
        self.diagnostics.push(
            Diagnostic::error(
                "E2014",
                format!("total function '{}' may not terminate: {}", name, message),
                self.file,
                span,
            )
            .with_help(format!(
                "{help}; recursion and other loops need a termination measure (`decreases`, VERIFY-T4, #490), so remove `total` until then"
            )),
        );
    }

    /// A `loop` or `while true` that never exits gives its function the
    /// `diverge` effect. In a total function E2014 reports the loop instead.
    fn note_diverging_loop(
        &mut self,
        kind: &str,
        span: crate::span::Span,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
    ) {
        if self.total_active() {
            return;
        }
        ctx.effects_used.insert("diverge".to_string());
        if allowed_effects.contains("diverge") {
            return;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E2001",
                format!(
                    "this `{}` never exits, so the function may never return: it requires undeclared effect diverge",
                    kind
                ),
                self.file,
                span,
            )
            .with_help(
                "add `effects { diverge }` on the enclosing function, or leave the loop with `break` or `return`",
            ),
        );
    }

    /// `loop` in a total function: only the loop of `for i in a..b` (or
    /// `a..=b`) whose body leaves the hidden counter alone terminates.
    fn check_total_loop(&mut self, body: &ir::Block, span: crate::span::Span) {
        if !self.total_active() {
            return;
        }
        match crate::totality::range_for_loop(body) {
            Some(range) if range.terminates => {}
            Some(_) => self.report_total_nontermination(
                span,
                "the body of this `for` loop assigns the loop's hidden counter".to_string(),
                "do not assign the compiler's `aic_for_range_*` bindings",
            ),
            None if crate::totality::is_iterator_for_loop(body) => self.report_total_nontermination(
                span,
                "a `for` loop over an iterator may run forever".to_string(),
                "iterate over a range (`for i in 0..v.len()`) instead; only range loops are known to end",
            ),
            None => self.report_total_nontermination(
                span,
                "a `loop` may run forever".to_string(),
                "use `for i in a..b` (or `a..=b`), whose end is fixed when the loop starts",
            ),
        }
    }

    /// Accepts a call node in a total function: its callee always returns.
    fn accept_total_call(&mut self, node: ir::NodeId) {
        if let Some(total) = self.total.as_mut() {
            total.classified_calls.insert(node);
        }
    }

    /// A call that resolved to a function signature.
    fn check_total_callee(&mut self, expr: &ir::Expr, sig: &FnSig, rendered: &str) {
        let Some(total) = self.total.as_mut() else {
            return;
        };
        // Calls the checker synthesizes (indexing, list literals) stand for
        // an operation that is classified at its own node.
        if total.closure_depth > 0
            || expr.node.0 >= ir::NodeId::SYNTHETIC_FLOOR
            || !total.classified_calls.insert(expr.node)
        {
            return;
        }
        self.check_total_target(sig, rendered, expr.span);
    }

    /// A function that a total function runs at `span`.
    fn check_total_target(&mut self, sig: &FnSig, rendered: &str, span: crate::span::Span) {
        let Some(total) = self.total.as_ref() else {
            return;
        };
        let caller = total.name.clone();
        let caller_symbol = total.symbol;
        if let Some(effect) = sig
            .effects
            .iter()
            .find(|effect| crate::effects::is_control_effect(effect))
        {
            let consequence = if effect == "panic" {
                "may panic"
            } else {
                "may never return"
            };
            self.diagnostics.push(
                Diagnostic::error(
                    "E2012",
                    format!(
                        "total function '{}' calls '{}', which {} (effect '{}')",
                        caller, rendered, consequence, effect
                    ),
                    self.file,
                    span,
                )
                .with_help(
                    "handle the failure case without panicking (`match`, `unwrap_or`, `checked_*`), or remove `total`",
                ),
            );
            return;
        }
        let facts = sig
            .symbol
            .and_then(|symbol| self.total_fns.get(&symbol).copied());
        match (facts, sig.symbol) {
            (Some(facts), Some(callee)) if facts.is_total => {
                self.total_call_edges.push(crate::totality::TotalCallEdge {
                    caller: caller_symbol,
                    callee,
                    callee_name: rendered.to_string(),
                    file: self.file.to_string(),
                    span,
                });
                if facts.runtime_requires {
                    self.report_total_trap(
                        span,
                        format!(
                            "'{}' checks its `requires` clause at run time and panics when the call does not satisfy it",
                            rendered
                        ),
                        "call-site verification of `requires` comes with VERIFY-T3 (#489); until then call a total function whose `requires` the compiler proves, or remove `total`",
                    );
                }
            }
            _ => self.report_total_noncallee(span, rendered),
        }
    }

    fn report_total_noncallee(&mut self, span: crate::span::Span, rendered: &str) {
        let caller = self.total_function_name();
        self.diagnostics.push(
            Diagnostic::error(
                "E2013",
                format!(
                    "total function '{}' calls '{}', which is not `total`",
                    caller, rendered
                ),
                self.file,
                span,
            )
            .with_help(format!(
                "a total function may only call `total` functions and enum variant or struct constructors; mark '{}' `total` if it always returns, or remove `total` from '{}'",
                rendered, caller
            )),
        );
    }

    /// Classifies a call node in a total function that no signature lookup
    /// accepted or reported: constructors and pure builtins are total,
    /// indexing can panic, anything else (closures, trait and `dyn` methods,
    /// closure fields) is not known to return.
    fn classify_total_call(&mut self, expr: &ir::Expr, callee: &ir::Expr, ty: &str) {
        let Some(total) = self.total.as_mut() else {
            return;
        };
        if total.closure_depth > 0
            || expr.node.0 >= ir::NodeId::SYNTHETIC_FLOOR
            || !total.classified_calls.insert(expr.node)
        {
            return;
        }
        // The call already failed to check; its error was reported.
        if ty == "<?>" {
            return;
        }
        if let ir::ExprKind::Var(name) = &callee.kind {
            if name == crate::ast::INDEX_BUILTIN || name == crate::ast::INDEX_PANIC_BUILTIN {
                self.report_total_trap(
                    expr.span,
                    "indexing panics when the index or key does not exist".to_string(),
                    "use `get` (Vec, Map), `char_at` (String) or `byte_at` (Bytes), which return an `Option`",
                );
                return;
            }
            // Casts, conversion and arithmetic methods, ranges, list
            // literals and interpolation never panic.
            if name.starts_with('$') {
                return;
            }
            // The helpers of a `for` loop over an iterator; E2014 reports
            // the loop itself.
            if name == "aic_for_into_iter" || name == "aic_for_next_iter" {
                return;
            }
        }
        let path = self.extract_callee_path(callee);
        if let Some(name) = path.as_ref().and_then(|path| path.last()) {
            if matches!(name.as_str(), "Some" | "None" | "Ok" | "Err")
                || !(self.find_variants(name).is_empty() || self.own_struct_hides_variants(name))
            {
                return;
            }
            let strukt = &self.struct_candidates(name)[0];
            if self.visible_struct_info(strukt).is_some() {
                self.check_total_struct_init(strukt, expr.span);
                return;
            }
        }
        let rendered = match (&path, &callee.kind) {
            (Some(path), _) => path.join("."),
            (None, ir::ExprKind::FieldAccess { field, .. }) => format!(".{field}"),
            _ => "a function value".to_string(),
        };
        self.report_total_noncallee(expr.span, &rendered);
    }

    /// Constructing a struct whose `invariant` is checked at run time.
    fn check_total_struct_init(&mut self, name: &str, span: crate::span::Span) {
        let base = name.rsplit("::").next().unwrap_or(name);
        if !self.invariant_structs.contains(base) {
            return;
        }
        self.report_total_trap(
            span,
            format!(
                "constructing '{}' checks its `invariant` at run time and panics when it does not hold",
                base
            ),
            "construct the value in a function that is not `total`, or remove the invariant",
        );
    }

    /// A `&mut self` call checks the invariants of the structs around its
    /// receiver again.
    fn check_total_receiver(&mut self, receiver: &ir::Expr, span: crate::span::Span) {
        if !self.total_active() {
            return;
        }
        let mut around = ir::fields_around(receiver).map(|(base, _)| self.type_with_fields(base));
        let checked = around.find(|ty| self.invariant_structs.contains(base_type_name(ty)));
        if let Some(ty) = checked {
            self.report_total_recheck(&ty, span);
        }
    }

    fn report_total_recheck(&mut self, ty: &str, span: crate::span::Span) {
        self.report_total_trap(
            span,
            format!(
                "changing a part of '{ty}' checks its `invariant` at run time and panics when it does not hold"
            ),
            "change the value in a function that is not `total`, or remove the invariant",
        );
    }

    /// The value range of an integer operand in a total function: literals,
    /// the declared type of locals, and `requires` facts of parameters.
    fn total_operand_range(
        &self,
        expr: &ir::Expr,
        ty_range: crate::codegen::overflow_facts::Range,
        locals: &BTreeMap<String, String>,
    ) -> crate::codegen::overflow_facts::Range {
        use crate::codegen::overflow_facts::{self, Range};
        let facts = self.total.as_ref().map(|total| &total.range_facts);
        let lookup = |name: &str| -> Option<Range> {
            let ty = locals.get(name)?;
            let kind = crate::const_eval::IntKind::from_type_name(&self.normalize_type(ty))?;
            let mut range = overflow_facts::type_range(kind.signed, u32::from(kind.bits))?;
            if let Some(fact) = facts.and_then(|facts| facts.get(name)) {
                range = Range::new(range.lo.max(fact.lo), range.hi.min(fact.hi));
            }
            Some(range)
        };
        overflow_facts::expr_range(expr, ty_range, &lookup)
    }

    /// Integer `+`, `-`, `*`, `/` and `%` in a total function must be proven
    /// not to trap.
    fn check_total_arithmetic(
        &mut self,
        expr: &ir::Expr,
        op: BinOp,
        lhs: &ir::Expr,
        rhs: &ir::Expr,
        result_ty: &str,
        locals: &BTreeMap<String, String>,
    ) {
        if !self.total_active() {
            return;
        }
        let result_norm = self.normalize_type(result_ty);
        let Some(kind) = crate::const_eval::IntKind::from_type_name(&result_norm) else {
            return;
        };
        match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul => {
                let proven =
                    crate::codegen::overflow_facts::type_range(kind.signed, u32::from(kind.bits))
                        .is_some_and(|ty_range| {
                            let lhs_range = self.total_operand_range(lhs, ty_range, locals);
                            let rhs_range = self.total_operand_range(rhs, ty_range, locals);
                            crate::codegen::overflow_facts::proves_binary(
                                op, lhs_range, rhs_range, ty_range,
                            )
                        });
                if !proven {
                    self.report_total_overflow(expr.span, op, "", &result_norm);
                }
            }
            BinOp::Div | BinOp::Mod => {
                self.check_total_division(expr.span, op, "", lhs, None, rhs, kind, locals)
            }
            _ => {}
        }
    }

    fn report_total_overflow(
        &mut self,
        span: crate::span::Span,
        op: BinOp,
        suffix: &str,
        ty: &str,
    ) {
        let method = match op {
            BinOp::Add => "add",
            BinOp::Sub => "sub",
            _ => "mul",
        };
        self.report_total_trap(
            span,
            format!(
                "integer `{}{}` can overflow '{}'",
                crate::const_eval::binary_op_symbol(op),
                suffix,
                ty
            ),
            &format!(
                "use `wrapping_{method}`, `checked_{method}` or `saturating_{method}`, or bound the operands with `requires` so the compiler proves the result fits"
            ),
        );
    }

    /// `/` and `%` trap on a zero divisor, and signed division traps on
    /// `MIN / -1`. `lhs_range` overrides the dividend's range (for `x /= y`).
    #[allow(clippy::too_many_arguments)]
    fn check_total_division(
        &mut self,
        span: crate::span::Span,
        op: BinOp,
        suffix: &str,
        lhs: &ir::Expr,
        lhs_range: Option<crate::codegen::overflow_facts::Range>,
        rhs: &ir::Expr,
        kind: crate::const_eval::IntKind,
        locals: &BTreeMap<String, String>,
    ) {
        let Some(total) = self.total.as_ref() else {
            return;
        };
        let fact = crate::codegen::divisor_facts::divisor_fact(rhs, &total.divisor_facts);
        let symbol = crate::const_eval::binary_op_symbol(op);
        let method = if op == BinOp::Div { "div" } else { "rem" };
        if !fact.excludes_zero() {
            self.report_total_trap(
                span,
                format!("integer `{symbol}{suffix}` panics when the divisor is zero"),
                &format!(
                    "use `checked_{method}`, or require a non-zero divisor (`requires b != 0`)"
                ),
            );
            return;
        }
        if !kind.signed || fact.excludes_minus_one() {
            return;
        }
        let dividend_can_be_min =
            crate::codegen::overflow_facts::type_range(true, u32::from(kind.bits)).is_none_or(
                |ty_range| {
                    let range = lhs_range
                        .unwrap_or_else(|| self.total_operand_range(lhs, ty_range, locals));
                    range.lo <= ty_range.lo
                },
            );
        if dividend_can_be_min {
            self.report_total_trap(
                span,
                format!(
                    "integer `{symbol}{suffix}` overflows when the minimum value is divided by -1"
                ),
                &format!(
                    "use `checked_{method}`, or require a positive divisor (`requires b > 0`)"
                ),
            );
        }
    }

    /// Unary `-` on a signed integer in a total function traps on the
    /// minimum value unless its range proves otherwise.
    fn check_total_negation(
        &mut self,
        expr: &ir::Expr,
        operand: &ir::Expr,
        ty: &str,
        locals: &BTreeMap<String, String>,
    ) {
        if !self.total_active() {
            return;
        }
        let Some(kind) = crate::const_eval::IntKind::from_type_name(ty) else {
            return;
        };
        let proven = crate::codegen::overflow_facts::type_range(kind.signed, u32::from(kind.bits))
            .is_some_and(|ty_range| {
                let range = self.total_operand_range(operand, ty_range, locals);
                crate::codegen::overflow_facts::proves_negation(range, ty_range)
            });
        if !proven {
            self.report_total_trap(
                expr.span,
                format!("integer negation can overflow '{}' (negating its minimum value)", ty),
                "use `wrapping_neg`, `checked_neg` or `saturating_neg`, or bound the operand with `requires`",
            );
        }
    }

    /// Assignments in a total function: an element write can be out of
    /// bounds, and a compound `op=` traps like its operator.
    #[allow(clippy::too_many_arguments)]
    fn check_total_assignment(
        &mut self,
        target: &str,
        path: &[ir::PlaceProjection],
        op: Option<BinOp>,
        value: &ir::Expr,
        target_ty: &str,
        locals: &BTreeMap<String, String>,
        span: crate::span::Span,
    ) {
        if !self.total_active() {
            return;
        }
        if path
            .iter()
            .any(|projection| matches!(projection, ir::PlaceProjection::Index { .. }))
        {
            self.report_total_trap(
                span,
                "an element assignment panics when the index does not exist".to_string(),
                "update the collection through a function that returns an `Option` or `Result`, or remove `total`",
            );
        }
        let mut ty = locals.get(target).cloned().unwrap_or_default();
        for projection in path {
            let around = self.normalize_type(&ty);
            let around = self.reference_target(&around).unwrap_or(around);
            ty = match projection {
                ir::PlaceProjection::Field { name, .. } if is_dereference(name) && ty != around => {
                    around
                }
                ir::PlaceProjection::Field { name, span: field } => {
                    if self.invariant_structs.contains(base_type_name(&around)) {
                        self.report_total_recheck(&around, span);
                        break;
                    }
                    self.field_projection_type(&around, name, *field)
                }
                ir::PlaceProjection::Index { .. } => {
                    let elements = extract_generic_args(&around);
                    elements.into_iter().flatten().next().unwrap_or_default()
                }
            };
        }
        let Some(op) = op else {
            return;
        };
        let target_norm = self.normalize_type(target_ty);
        let Some(kind) = crate::const_eval::IntKind::from_type_name(&target_norm) else {
            return;
        };
        let Some(ty_range) =
            crate::codegen::overflow_facts::type_range(kind.signed, u32::from(kind.bits))
        else {
            if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) {
                self.report_total_overflow(span, op, "=", &target_norm);
            } else if matches!(op, BinOp::Div | BinOp::Mod) {
                let place = ir::Expr {
                    node: ir::NodeId(0),
                    kind: ir::ExprKind::Unit,
                    span,
                };
                self.check_total_division(span, op, "=", &place, None, value, kind, locals);
            }
            return;
        };
        // The current value of the place: the target's declared type, or a
        // field's type. Assigned bindings carry no `requires` facts.
        let place_range = if path.is_empty() {
            let place = ir::Expr {
                node: ir::NodeId(0),
                kind: ir::ExprKind::Var(target.to_string()),
                span,
            };
            self.total_operand_range(&place, ty_range, locals)
        } else {
            ty_range
        };
        match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul => {
                let rhs_range = self.total_operand_range(value, ty_range, locals);
                if !crate::codegen::overflow_facts::proves_binary(
                    op,
                    place_range,
                    rhs_range,
                    ty_range,
                ) {
                    self.report_total_overflow(span, op, "=", &target_norm);
                }
            }
            BinOp::Div | BinOp::Mod => {
                let place = ir::Expr {
                    node: ir::NodeId(0),
                    kind: ir::ExprKind::Unit,
                    span,
                };
                self.check_total_division(
                    span,
                    op,
                    "=",
                    &place,
                    Some(place_range),
                    value,
                    kind,
                    locals,
                );
            }
            _ => {}
        }
    }

    /// E2014 for recursion between total functions.
    fn check_total_recursion(&mut self) {
        let edges = std::mem::take(&mut self.total_call_edges);
        let found = crate::totality::recursive_edges(&edges, &self.function_names_by_symbol);
        for call in found {
            let caller = call.cycle.first().cloned().unwrap_or_default();
            let description = if call.cycle.len() == 2 {
                format!("it calls itself ('{}')", call.edge.callee_name)
            } else {
                format!("it recurses through {}", call.cycle.join(" -> "))
            };
            self.diagnostics.push(
                Diagnostic::error(
                    "E2014",
                    format!(
                        "total function '{}' may not terminate: {} without a termination measure",
                        caller, description
                    ),
                    &call.edge.file,
                    call.edge.span,
                )
                .with_help(
                    "rewrite the recursion as a `for` loop over a range, or remove `total` until termination measures (`decreases`, VERIFY-T4, #490) exist",
                ),
            );
        }
    }
}

/// Totality facts of every function and impl method, by symbol.
fn collect_total_fn_facts(program: &ir::Program) -> BTreeMap<ir::SymbolId, TotalFnFacts> {
    let mut facts = BTreeMap::new();
    let mut add = |func: &ir::Function| {
        facts.insert(
            func.symbol,
            TotalFnFacts {
                is_total: func.is_total && !func.is_extern && !func.is_intrinsic && !func.is_async,
                runtime_requires: crate::contracts::requires_checked_at_runtime(
                    func,
                    &program.types,
                ),
            },
        );
    };
    for item in &program.items {
        match item {
            ir::Item::Function(func) => add(func),
            ir::Item::Impl(impl_def) => impl_def.methods.iter().for_each(&mut add),
            ir::Item::Struct(_) | ir::Item::Enum(_) | ir::Item::Trait(_) => {}
        }
    }
    facts
}

/// Names of every function and impl method, by symbol.
fn collect_function_names(program: &ir::Program) -> BTreeMap<ir::SymbolId, String> {
    let mut names = BTreeMap::new();
    for item in &program.items {
        match item {
            ir::Item::Function(func) => {
                names.insert(func.symbol, func.name.clone());
            }
            ir::Item::Impl(impl_def) => {
                for method in &impl_def.methods {
                    names.insert(method.symbol, method.name.clone());
                }
            }
            ir::Item::Struct(_) | ir::Item::Enum(_) | ir::Item::Trait(_) => {}
        }
    }
    names
}

/// Leading whitespace of the line that contains byte `offset`.
fn line_indent(source: &str, offset: usize) -> String {
    let line_start = source[..offset].rfind('\n').map_or(0, |idx| idx + 1);
    source[line_start..]
        .chars()
        .take_while(|ch| *ch == ' ' || *ch == '\t')
        .collect()
}

fn split_top_level(input: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0_i32;
    let mut current = String::new();
    for c in input.chars() {
        match c {
            '[' => {
                depth += 1;
                current.push(c);
            }
            ']' => {
                depth -= 1;
                current.push(c);
            }
            ',' if depth == 0 => {
                parts.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(c),
        }
    }
    if !current.trim().is_empty() {
        parts.push(current.trim().to_string());
    }
    parts
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use crate::diagnostics::Severity;
    use crate::{ir_builder::build, parser::parse, resolver::resolve};

    use super::{
        await_bridge_submit_type, check, extract_generic_args, merge_types, split_top_level,
    };

    fn error_codes(src: &str) -> Vec<String> {
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics: {d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics: {d2:#?}");
        check(&ir, &res, "test.aic")
            .diagnostics
            .into_iter()
            .filter(|d| matches!(d.severity, Severity::Error))
            .map(|d| d.code)
            .collect()
    }

    #[test]
    fn nested_return_is_checked_against_function_return_type() {
        let ok = r#"
fn f(x: Int) -> Int {
    while x > 0 {
        if x > 5 { return x; } else { () };
        return 0;
    };
    loop {
        match x {
            0 => return 1,
            _ => break,
        }
    };
    x
}
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));

        let wrong_stmt = r#"
fn f(x: Int) -> Int {
    if x > 0 { return true; } else { () };
    x
}
"#;
        assert_eq!(error_codes(wrong_stmt), vec!["E1205"]);

        let wrong_expr = r#"
fn f(x: Int) -> Int {
    match x {
        0 => return "zero",
        _ => x,
    }
}
"#;
        assert_eq!(error_codes(wrong_expr), vec!["E1205"]);
    }

    #[test]
    fn diverging_branches_unify_with_any_type() {
        let src = r#"
fn f(x: Int) -> Int {
    let a = if x > 0 { x } else { return 0 };
    let b = loop {
        if a > 10 { break a } else { continue }
    };
    let c = match b {
        1 => return 2,
        _ => b + 1,
    };
    let d: String = if c > 3 { "big" } else { return 4 };
    c
}
"#;
        assert!(error_codes(src).is_empty(), "{:?}", error_codes(src));
    }

    #[test]
    fn non_diverging_branches_still_must_agree() {
        let src = r#"
fn f(x: Int) -> Int {
    if x > 0 { 1 } else { "no" }
}
"#;
        assert!(error_codes(src).contains(&"E1220".to_string()));

        let arms = r#"
fn f(x: Int) -> Int {
    match x {
        0 => return 0,
        1 => 1,
        _ => "many",
    }
}
"#;
        assert!(error_codes(arms).contains(&"E1221".to_string()));
    }

    #[test]
    fn block_ending_in_return_diverges() {
        let src = r#"
fn f(x: Int) -> Int {
    if x > 0 {
        return 1;
    } else {
        return 2;
    }
}

fn g() -> Int {
    loop {
        return 3;
    }
}
"#;
        assert!(error_codes(src).is_empty(), "{:?}", error_codes(src));

        let missing = r#"
fn f(x: Int) -> Int {
    if x > 0 {
        return 1;
    } else {
        ()
    }
}
"#;
        assert!(!error_codes(missing).is_empty());
    }

    /// `bad` has no type, because its error is reported at the `let`.
    fn error_codes_after_a_failed_let(body: &str) -> Vec<String> {
        let codes = error_codes(&format!(
            "struct List[T] {{ first: Option[T] }}
struct User {{ name: String, tags: List[String] }}
enum Slot[T] {{ Empty, Filled(T) }}
enum Duo[A, B] {{ Neither, Both(A, Option[B]) }}
fn size[T](items: List[T]) -> Int {{ 0 }}
fn show(n: Int) -> Int {{ n }}
fn same[T](x: T) -> T {{ x }}
fn seconds[A, B](a: A, b: Option[B]) -> List[B] {{ List {{ first: b }} }}
fn make[T]() -> List[T] {{ List {{ first: None }} }}
fn main() -> Int {{
    let user = User {{ name: \"a\", tags: make() }};
    let mut bad = user.copy();
    {body}
    0
}}"
        ));
        assert_eq!(codes.first().map(String::as_str), Some("E1228"), "{body}");
        codes[1..].to_vec()
    }

    #[test]
    fn a_value_that_failed_causes_no_second_error() {
        for body in [
            "bad.tags = make();",
            "bad.new(make());",
            "bad.tags[0] = \"b\";",
            "bad[0] = \"b\";",
            "bad.count += 1;",
            "let n = show(size(bad));",
            "let n = show(size(bad.tags));",
            "let n = show(size(same(bad)));",
            "let o = Some(bad);",
            "let _ = Some(bad);",
            "let s = Filled(bad);",
            "let d = Both(bad, Some(1));",
            "let t = (bad, 1);",
            "let n = match Some(bad) { Some(u) => show(size(u.tags)), None => 0 };",
            "let n = -bad;",
            "let n = ~bad;",
            "let b = !bad;",
            "if bad { show(1); };",
            "while bad { show(1); };",
            "let n = match user { u if bad => 1, _ => 2 };",
        ] {
            assert_eq!(
                error_codes_after_a_failed_let(body),
                Vec::<String>::new(),
                "{body}"
            );
        }
        let codes = error_codes(
            "fn size[T](item: Option[T]) -> Int { 0 } fn main() -> Int { size(\"a\".copy()) }",
        );
        assert_eq!(codes, vec!["E1228".to_string()]);
    }

    #[test]
    fn errors_with_their_own_cause_stay_next_to_a_failed_value() {
        for (body, code) in [
            ("let mut n = 1; n.x = 1;", "E1297"),
            ("let n = show(size(make()));", "E1212"),
            ("let n = show(size(seconds(bad, None)));", "E1212"),
            ("let d = Both(bad, None);", "E1212"),
            ("let o = make();", "E1204"),
            ("let n = -\"a\";", "E1222"),
            ("if 1 { show(1); };", "E1219"),
        ] {
            assert_eq!(
                error_codes_after_a_failed_let(body),
                vec![code.to_string()],
                "{body}"
            );
        }
    }

    #[test]
    fn string_concatenation_ordering_and_interpolation_are_checked() {
        let ok = r#"
fn main() -> Int {
    let a = "x" + "y";
    let mut b = a;
    b += "z";
    let ordered = "a" < "b" && b >= a;
    let n = 3;
    let f = 1.5;
    let c = 'q';
    let i8v: Int8 = -1;
    let text = f"{a}{n}{f}{ordered}{c}{i8v}";
    0
}
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_messages(ok));
        let cases = [
            ("fn main() -> Int { let s = \"a\" + 1; 0 }", "E1230"),
            ("fn main() -> Int { let s = 1 + \"a\"; 0 }", "E1230"),
            ("fn main() -> Int { let s = \"a\" - \"b\"; 0 }", "E1230"),
            ("fn main() -> Int { let s = \"a\" < 'b'; 0 }", "E1232"),
            (
                "fn main() -> Int { let v = (1, 2); let s = f\"{v}\"; 0 }",
                "E1204",
            ),
        ];
        for (src, code) in cases {
            let codes = error_codes(src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {:?}",
                error_messages(src)
            );
        }
    }

    #[test]
    fn tuple_and_unit_structs_are_checked() {
        let ok = r#"
struct Meters(Int);
struct Pair[T](T, T);
struct Origin;
fn length(m: Meters) -> Int { m.0 }
fn sum(p: Pair[Int]) -> Int { match p { Pair(a, b) => a + b } }
fn at_origin(o: Origin) -> Bool { match o { Origin => true } }
fn main() -> Int {
    let m = Meters(5);
    let p: Pair[Int] = Pair(1, 2);
    let o = Origin;
    let inner = match m { Meters(v) => v };
    if at_origin(o) { length(m) + sum(p) + inner } else { 0 }
}
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_messages(ok));
        let cases = [
            (
                "struct Meters(Int); fn main() -> Int { let m = Meters(1, 2); 0 }",
                "E1213",
            ),
            (
                "struct Origin; fn main() -> Int { let o = Origin(); 0 }",
                "E1213",
            ),
            (
                "struct Meters(Int); fn main() -> Int { let m = Meters(true); 0 }",
                "E1226",
            ),
            (
                "struct Pair(Int, Int); fn f(p: Pair) -> Int { match p { Pair(a) => a } }",
                "E1242",
            ),
            (
                "struct Meters(Int); fn f(m: Meters) -> Int { m.1 }",
                "E1228",
            ),
            // Patterns over a tuple struct are checked for exhaustiveness.
            (
                "struct Flag(Bool); fn f(x: Flag) -> Int { match x { Flag(true) => 1 } }",
                "E1290",
            ),
        ];
        for (src, code) in cases {
            let src = if src.contains("fn main") {
                src.to_string()
            } else {
                format!("{src} fn main() -> Int {{ 0 }}")
            };
            let codes = error_codes(&src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {:?}",
                error_messages(&src)
            );
        }
    }

    #[test]
    fn explicit_type_arguments_bind_generics() {
        let ok = r#"
enum Slot[T] { Filled(T), Blank }
fn id[T](x: T) -> T { x }
fn pick[A, B](a: A, b: B) -> B { b }
fn fallback[T](x: Option[T]) -> Option[T] { x }
fn main() -> Int {
    let a: Int = id::[Int](1);
    let b: Bool = pick::[Int, Bool](1, true);
    let c = fallback::[Int](None);
    let d = Some::[Int](4);
    let e = Ok::[Int, Bool](5);
    let f = Err::[Int, Bool](false);
    let g = Filled::[Int](6);
    a
}
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_messages(ok));
        let cases = [
            (
                "fn id[T](x: T) -> T { x } fn main() -> Int { id::[Int, Bool](1) }",
                "E1312",
            ),
            (
                "fn g(x: Int) -> Int { x } fn main() -> Int { g::[Int](1) }",
                "E1312",
            ),
            (
                "fn main() -> Int { let o = Some::[Int, Bool](1); 0 }",
                "E1312",
            ),
            (
                "enum Slot[T] { Filled(T) } fn main() -> Int { let s = Filled::[Int, Int](1); 0 }",
                "E1312",
            ),
            // The chosen type wins over the argument.
            (
                "fn id[T](x: T) -> T { x } fn main() -> Int { let b = id::[Bool](1); 0 }",
                "E1214",
            ),
            ("fn main() -> Int { let o = Some::[Bool](1); 0 }", "E1214"),
            // Not supported on built-in conversion methods and other non-generic calls.
            (
                "fn main() -> Int { let x = 1; let y = x.to_f64::[Int](); 0 }",
                "E1312",
            ),
        ];
        for (src, code) in cases {
            let codes = error_codes(src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {:?}",
                error_messages(src)
            );
        }
    }

    #[test]
    fn closure_return_and_parameter_types_are_inferred() {
        let ok = r#"
struct Holder { f: Fn(Int) -> Int }
fn apply[T, U](x: T, f: Fn(T) -> U) -> U { f(x) }
fn pipe[T, U, V](g: Fn(U) -> V, f: Fn(T) -> U, x: T) -> V { g(f(x)) }
fn compose[A, B, C](f: Fn(A) -> B, g: Fn(B) -> C) -> Fn(A) -> C { |x| g(f(x)) }
fn adder(n: Int) -> Fn(Int) -> Int { |x| x + n }
fn main() -> Int {
    let a: Int = apply(1, |x| x + 1);
    let b: Bool = apply(1, |x| x > 0);
    let c: Int = pipe(|v| v * 2, |u| u + 1, 20);
    let d = |x: Int, y: Int| x * y;
    let e: Int = d(6, 7);
    let early = |n: Int| {
        if n > 10 {
            return n - 10;
        }
        n
    };
    let h = Holder { f: |v| v + 1 };
    let g: Int = h.f(1) + (h.f)(2) + compose(adder(1), |x| x * 2)(3) + adder(1)(2);
    a + c + e + early(12) + g
}
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_messages(ok));
        let cases = [
            // No context gives the parameter a type.
            ("fn main() -> Int { let f = |x| x; 0 }", "E1280"),
            // The inferred return type is checked against `return` values.
            (
                "fn main() -> Int { let f = |n: Int| { if n > 0 { return true; } n }; 0 }",
                "E1205",
            ),
            // An expected `Fn` type fixes the return type.
            (
                "fn main() -> Int { let f: Fn(Int) -> Int = |x| x > 0; 0 }",
                "E1281",
            ),
            // A field without a function type is not callable.
            (
                "struct S { n: Int } fn main() -> Int { let s = S { n: 1 }; s.n(1) }",
                "E1228",
            ),
        ];
        for (src, code) in cases {
            let codes = error_codes(src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {:?}",
                error_messages(src)
            );
        }
    }

    #[test]
    fn closure_return_uses_closure_return_type() {
        let ok = r#"
fn f(x: Int) -> String {
    let g = |v: Int| -> Int {
        if v > 0 { return v; } else { () };
        0
    };
    if g(x) > 0 { "pos" } else { "zero" }
}
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));

        let wrong = r#"
fn f(x: Int) -> String {
    let g = |v: Int| -> Int {
        return "text";
    };
    "done"
}
"#;
        assert!(error_codes(wrong).contains(&"E1205".to_string()));
    }

    #[test]
    fn break_inside_closure_cannot_target_outer_loop() {
        let src = r#"
fn f() -> Int {
    loop {
        let g = |v: Int| -> Int {
            break;
            v
        };
        return g(1);
    }
}
"#;
        assert!(error_codes(src).contains(&"E1275".to_string()));
    }

    fn error_messages(src: &str) -> Vec<String> {
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics: {d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, _) = resolve(&ir, "test.aic");
        check(&ir, &res, "test.aic")
            .diagnostics
            .into_iter()
            .filter(|d| matches!(d.severity, Severity::Error))
            .map(|d| format!("{}: {}", d.code, d.message))
            .collect()
    }

    #[test]
    fn range_patterns_are_checked_and_split_for_exhaustiveness() {
        let ok = r#"
fn byte(b: UInt8) -> Int { match b { 0..=127 => 1, 128..=255 => 2 } }
fn small(n: Int8) -> Int { match n { ..=-1 => 1, 0 => 2, 1.. => 3 } }
fn wide(n: Int) -> Int { match n { ..=-1 => 1, 0..10 | 10..=99 => 2, 100.. => 3 } }
fn letter(c: Char) -> Int { match c { '\0'..='\u{D7FF}' => 1, '\u{E000}'..='\u{10FFFF}' => 2 } }
fn top(n: UInt128) -> Int { match n { 0 => 1, 1.. => 2 } }
fn bound(o: Option[Int]) -> Int { match o { Some(x @ 1..=9) => x, Some(_) => 0, None => -1 } }
fn real(x: Float64) -> Int { match x { 0.0 => 0, -1.5 => 1, _ => 2 } }
fn main() -> Int { byte(1u8) + small(0i8) + wide(0) + letter('a') + bound(None) + real(0.0) }
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_messages(ok));

        let missing = error_messages("fn f(b: UInt8) -> Int { match b { 0..=100 => 1, 200..=250 => 2 } } fn main() -> Int { 0 }");
        assert!(
            missing
                .iter()
                .any(|m| m.contains("`101..=199`") && m.contains("`251..=255`")),
            "{missing:?}"
        );
        // Adjacent uncovered pieces are reported as one range.
        let merged = error_messages(
            "fn f(n: Int16) -> Int { match n { 0 => 1, 5 => 2 } } fn main() -> Int { 0 }",
        );
        assert!(
            merged.iter().any(|m| m.contains("`-32768..=-1`")
                && m.contains("`1..=4`")
                && m.contains("`6..=32767`")),
            "{merged:?}"
        );
        let chars = error_messages(
            "fn f(c: Char) -> Int { match c { 'a'..='z' => 1 } } fn main() -> Int { 0 }",
        );
        assert!(chars.iter().any(|m| m.contains("'{'..")), "{chars:?}");

        let cases = [
            // Covered by the ranges above it.
            (
                "fn f(n: Int8) -> Int { match n { 0..=10 => 1, 5 => 2, _ => 0 } }",
                "E1251",
            ),
            (
                "fn f(n: UInt8) -> Int { match n { 0..=255 => 1, _ => 0 } }",
                "E1251",
            ),
            // Empty ranges.
            (
                "fn f(n: Int) -> Int { match n { 5..=1 => 1, _ => 0 } }",
                "E1309",
            ),
            (
                "fn f(n: Int) -> Int { match n { 3..3 => 1, _ => 0 } }",
                "E1309",
            ),
            (
                "fn f(c: Char) -> Int { match c { 'z'..='a' => 1, _ => 0 } }",
                "E1309",
            ),
            // Bounds outside the scrutinee type, and mismatched kinds.
            (
                "fn f(n: UInt8) -> Int { match n { -1 => 1, _ => 0 } }",
                "E1234",
            ),
            (
                "fn f(n: UInt8) -> Int { match n { 0..=300 => 1, _ => 0 } }",
                "E1234",
            ),
            (
                "fn f(n: Int8) -> Int { match n { -129..=0 => 1, _ => 0 } }",
                "E1234",
            ),
            (
                "fn f(s: String) -> Int { match s { 1..=3 => 1, _ => 0 } }",
                "E1234",
            ),
            (
                "fn f(n: Int) -> Int { match n { 'a'..='z' => 1, _ => 0 } }",
                "E1245",
            ),
            (
                "fn f(n: Int) -> Int { match n { 1.5 => 1, _ => 0 } }",
                "E1245",
            ),
            // `@` names are bound once.
            (
                "fn f(o: (Int, Int)) -> Int { match o { x @ (x, _) => 1 } }",
                "E1252",
            ),
        ];
        for (src, code) in cases {
            let src = format!("{src} fn main() -> Int {{ 0 }}");
            let codes = error_codes(&src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {codes:?}"
            );
        }
        // An empty range matches nothing, so it does not hide the arms after it.
        let codes = error_codes(
            "fn f(n: Int) -> Int { match n { 5..=1 => 1, _ => 0 } } fn main() -> Int { 0 }",
        );
        assert_eq!(codes, vec!["E1309".to_string()]);
    }

    #[test]
    fn open_ranges_and_non_integer_ranges_are_rejected_as_values() {
        let codes = error_codes("fn main() -> Int { let r = 2..; 0 }");
        assert!(codes.contains(&"E1311".to_string()), "{codes:?}");
        // Range values and slices come from std.range.
        let codes = error_codes("fn main() -> Int { let r = 0..3; 0 }");
        assert!(codes.contains(&"E1304".to_string()), "{codes:?}");
    }

    fn error_diagnostics(src: &str) -> Vec<crate::diagnostics::Diagnostic> {
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics: {d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics: {d2:#?}");
        check(&ir, &res, "test.aic")
            .diagnostics
            .into_iter()
            .filter(|d| matches!(d.severity, Severity::Error))
            .collect()
    }

    #[test]
    fn for_loops_count_char_and_fixed_width_integer_ranges() {
        // #518: the counter steps with `$for_range_step`, typed by the
        // bounds, so `Char` counters no longer hit `Char + Int` (E1230).
        for src in [
            "fn main() -> Int { for c in 'a'..'c' { let x: Char = c; }; 0 }",
            "fn main() -> Int { for c in 'a'..='z' { () }; 0 }",
            "fn main() -> Int { for b in 0u8..=255u8 { let x: UInt8 = b; }; 0 }",
            "fn main() -> Int { for v in -3i64..=3i64 { () }; 0 }",
            "fn main() -> Int { let n: USize = 3; let z: USize = 0; for v in z..n { () }; 0 }",
        ] {
            assert!(error_codes(src).is_empty(), "{src}");
        }
        // Bounds that cannot be counted are E1311 at the range, as for a
        // range value.
        let src = "fn main() -> Int { for x in 1.0..3.0 { () }; 0 }";
        let found = error_diagnostics(src);
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].code, "E1311");
        assert!(found[0].message.contains("Float"), "{found:#?}");
        let bounds = src.find("1.0..3.0").expect("bounds");
        assert_eq!(found[0].spans[0].start, bounds, "{found:#?}");
        assert_eq!(
            error_codes("fn main() -> Int { for s in \"a\"..=\"c\" { () }; 0 }"),
            vec!["E1311".to_string()]
        );
    }

    /// Error diagnostics of `src` checked with std loaded, from a temporary
    /// file (the `for` loop helpers are checked against the source text).
    fn frontend_errors(src: &str) -> Vec<crate::diagnostics::Diagnostic> {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("main.aic");
        std::fs::write(&path, src).expect("write source");
        crate::driver::run_frontend(&path)
            .expect("frontend")
            .diagnostics
            .into_iter()
            .filter(|d| matches!(d.severity, Severity::Error))
            .collect()
    }

    #[test]
    fn range_values_of_char_and_fixed_width_integers_are_iterable() {
        for src in [
            "import std.range;\nfn main() -> Int { let r = 'a'..'c'; for c in r { let x: Char = c; }; 0 }",
            "import std.range;\nfn f(r: Range[UInt8]) -> Int { for b in r { let x: UInt8 = b; }; 0 }\nfn main() -> Int { f(1u8..=3u8) }",
            "import std.range;\nfn f(r: Range[Int128]) -> Range[Int128] { for v in r { let x: Int128 = v; }; r }\nfn main() -> Int { 0 }",
            "import std.range;\nfn main() -> Int { let r = 1..3; let mut n = 0; for v in r { n = n + v; }; n }",
        ] {
            let found = frontend_errors(src);
            assert!(found.is_empty(), "{src}\n{found:#?}");
        }
        // A range of values that cannot be counted is not iterable, and no
        // diagnostic names the hidden `aic_for_*` bindings.
        for src in [
            "import std.range;\nfn main() -> Int { let r = range.new_range(1.5, 2.5, false); for x in r { () }; 0 }",
            "import std.range;\nfn f[T](r: Range[T]) -> Int { for x in r { () }; 0 }\nfn main() -> Int { 0 }",
        ] {
            let found = frontend_errors(src);
            assert_eq!(
                found.first().map(|d| d.code.as_str()),
                Some("E1228"),
                "{found:#?}"
            );
            assert!(
                found.iter().all(|d| !d.message.contains("aic_for_")),
                "{found:#?}"
            );
        }
    }

    #[test]
    fn iterator_state_mismatch_names_the_iterator_types() {
        // `next` returns a state of another type: the loop's `iter =
        // step.iter` used to report E1269 on `aic_for_iter_0`.
        let src = "import std.iterator;\n\
             struct Counter { n: Int }\n\
             struct Other { m: Int }\n\
             impl Counter { fn next(self: Counter) -> IterStep[Int, Other] { IterStep { item: None, iter: Other { m: 0 } } } }\n\
             fn main() -> Int { let c = Counter { n: 0 }; for x in c { () }; 0 }";
        let found = frontend_errors(src);
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].code, "E1269");
        assert!(!found[0].message.contains("aic_for_"), "{found:#?}");
        assert!(
            found[0].message.contains("'Counter'") && found[0].message.contains("'Other'"),
            "{found:#?}"
        );
    }

    #[test]
    fn loop_labels_are_resolved_and_typed() {
        let ok = r#"
fn f() -> Int {
    let found = 'outer: loop {
        let mut i = 0;
        while i < 3 {
            i = i + 1;
            if i == 2 {
                break 'outer i;
            }
        }
        break 0;
    };
    'scan: for j in 0..4 {
        if j == 1 {
            continue 'scan;
        }
    }
    found
}
fn main() -> Int { f() }
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));
        let cases = [
            // No enclosing loop has the label.
            ("fn main() -> Int { loop { break 'nope; } 0 }", "E1307"),
            ("fn main() -> Int { 'a: loop { break; } while true { continue 'a; } 0 }", "E1307"),
            // A nested loop may not reuse an enclosing label.
            ("fn main() -> Int { 'a: loop { 'a: loop { break 'a; } } }", "E1308"),
            // `while` loops have type (); a labeled break cannot give them a value.
            ("fn main() -> Int { 'w: while true { loop { break 'w 5; } } 0 }", "E1274"),
            // `for` loops have type (), like `while`.
            ("fn main() -> Int { 'f: for i in 0..3 { break 'f i; } 0 }", "E1274"),
            // Every break of one loop agrees on its type, labeled or not.
            (
                "fn main() -> Int { let x = 'o: loop { loop { break 'o true; } break 'o 1; }; x }",
                "E1274",
            ),
            // A closure body cannot leave a loop outside it.
            (
                "fn main() -> Int { 'o: loop { let g = |v: Int| -> Int { break 'o; v }; return g(1); } }",
                "E1275",
            ),
        ];
        for (src, code) in cases {
            let codes = error_codes(src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {codes:?}"
            );
        }
    }

    #[test]
    fn return_in_contract_is_rejected() {
        let src = r#"
fn f(x: Int) -> Int requires x > 0 && match x { 0 => return false, _ => true } {
    x
}
"#;
        assert!(error_codes(src).contains(&"E1279".to_string()));
    }

    fn unknown_type_messages(src: &str) -> Vec<(String, Vec<String>)> {
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics: {d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, _d2) = resolve(&ir, "test.aic");
        check(&ir, &res, "test.aic")
            .diagnostics
            .into_iter()
            .filter(|d| d.code == "E1228")
            .map(|d| (d.message, d.help))
            .collect()
    }

    #[test]
    fn unknown_type_names_are_reported_with_suggestions() {
        let cases = [
            ("fn f(x: I32) -> Int { 0 }", "I32", Some("Int32")),
            ("fn f() -> Bogus { 0 }", "Bogus", None),
            ("struct S { field: Strng }", "Strng", Some("String")),
            (
                "fn f(x: Option[Integer]) -> Int { 0 }",
                "Integer",
                Some("Int"),
            ),
            (
                "fn f(x: Vec[Map[String, Boool]]) -> Int { 0 }",
                "Boool",
                Some("Bool"),
            ),
            ("type Alias = Result[Int, Eror];", "Eror", None),
            ("enum E { A(Flaot), B }", "Flaot", Some("Float")),
            ("fn f() -> Int { let x: u8 = 1; 0 }", "u8", Some("UInt8")),
            (
                "fn f() -> Int { let g = |v: Usr| -> Int { 0 }; 0 }\nstruct User { id: Int }",
                "Usr",
                Some("User"),
            ),
            (
                "trait Shape[T] { fn area(self: T) -> Flot64; }",
                "Flot64",
                Some("Float64"),
            ),
            (
                "fn f(x: Fn(Int) -> Strin) -> Int { 0 }",
                "Strin",
                Some("String"),
            ),
            ("fn f(x: (Int, Chr)) -> Int { 0 }", "Chr", Some("Char")),
        ];
        for (body, name, suggestion) in cases {
            let src = format!("{body}\nfn main() -> Int {{ 0 }}\n");
            let found = unknown_type_messages(&src);
            let expected = format!("unknown type '{name}'");
            let Some((_, help)) = found.iter().find(|(message, _)| *message == expected) else {
                panic!("missing {expected} in {found:#?} for {body}");
            };
            match suggestion {
                Some(suggested) => assert!(
                    help.iter()
                        .any(|h| h == &format!("did you mean '{suggested}'?")),
                    "{body}: help={help:?}"
                ),
                None => assert!(
                    !help.iter().any(|h| h.starts_with("did you mean")),
                    "{body}: unexpected suggestion {help:?}"
                ),
            }
        }
    }

    #[test]
    fn known_type_names_are_accepted() {
        let src = r#"
struct Wrapper[T] { inner: T }
enum Choice[L, R] { Left(L), Right(R) }
type Pair[A] = (A, A);
trait Shape[T] {
    fn area(self: T) -> Float;
    fn same(self: T, other: T) -> Bool;
}
struct Square { side: Float }
impl Shape[Square] {
    fn area(self: Square) -> Float { self.side * self.side }
    fn same(self: Square, other: Square) -> Bool { true }
}
impl Option {
    fn is_thing[T](self: Option[T]) -> Bool { true }
}
fn id[T](x: T) -> T { x }
fn uses(
    w: Wrapper[Int],
    c: Choice[String, Bool],
    p: Pair[Int],
    f: Fn(Int) -> Int,
    b: Bytes,
    v: Vec[Map[String, Int128]],
    s: Set[Char],
    t: (Int, String),
) -> UInt8 {
    let r: Result[Float64, String] = Ok(1.0);
    let g = |x: USize| -> ISize { 0 };
    0
}
fn main() -> Int { 0 }
"#;
        assert!(
            unknown_type_messages(src).is_empty(),
            "{:#?}",
            unknown_type_messages(src)
        );
    }

    #[test]
    fn generic_parameters_do_not_leak_between_declarations() {
        let src = r#"
fn id[T](x: T) -> T { x }
fn uses(x: T) -> Int { 0 }
fn main() -> Int { 0 }
"#;
        let found = unknown_type_messages(src);
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].0, "unknown type 'T'");
    }

    fn std_type_import_messages(src: &str) -> Vec<(String, Vec<String>)> {
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics: {d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, _d2) = resolve(&ir, "test.aic");
        check(&ir, &res, "test.aic")
            .diagnostics
            .into_iter()
            .filter(|d| d.code == "E1313")
            .map(|d| (d.message, d.help))
            .collect()
    }

    #[test]
    fn std_types_without_their_module_are_reported() {
        let cases = [
            ("fn f(x: Vec[Int]) -> Int { 0 }", "Vec", "std.vec"),
            ("fn f(x: Map[String, Int]) -> Int { 0 }", "Map", "std.map"),
            ("fn f(x: Set[Int]) -> Int { 0 }", "Set", "std.set"),
            ("fn f(x: Deque[Int]) -> Int { 0 }", "Deque", "std.deque"),
            ("fn f(x: Bytes) -> Int { 0 }", "Bytes", "std.bytes"),
            (
                "fn f(x: ByteBuffer) -> Int { 0 }",
                "ByteBuffer",
                "std.buffer",
            ),
            ("fn f(x: JsonValue) -> Int { 0 }", "JsonValue", "std.json"),
            ("fn f(x: Box[Int]) -> Int { 0 }", "Box", "std.box"),
            ("fn f() -> Option[Vec[Int]] { None }", "Vec", "std.vec"),
            ("struct S { items: Vec[String] }", "Vec", "std.vec"),
            ("enum E { A(Bytes), B }", "Bytes", "std.bytes"),
            ("type Names = Vec[String];", "Vec", "std.vec"),
            (
                "fn f() -> Int { let g = |v: Set[Int]| -> Int { 0 }; 0 }",
                "Set",
                "std.set",
            ),
            (
                "fn f(g: Fn(Int) -> Deque[Int]) -> Int { 0 }",
                "Deque",
                "std.deque",
            ),
            (
                "fn f(x: (Int, JsonValue)) -> Int { 0 }",
                "JsonValue",
                "std.json",
            ),
        ];
        for (body, name, module) in cases {
            let src = format!("{body}\nfn main() -> Int {{ 0 }}\n");
            let found = std_type_import_messages(&src);
            let expected =
                format!("type '{name}' is defined in module '{module}', which is not imported");
            let Some((_, help)) = found.iter().find(|(message, _)| *message == expected) else {
                panic!("missing {expected} in {found:#?} for {body}");
            };
            assert_eq!(
                help,
                &vec![format!("add `import {module};` at the top of the file")],
                "{body}"
            );
        }
    }

    #[test]
    fn std_type_names_bound_by_user_declarations_are_accepted() {
        let src = r#"
struct Vec[T] { first: T }
enum Map[K, V] { Empty, One((K, V)) }
type Bytes = String;
fn uses(v: Vec[Int], m: Map[Int, Bool], b: Bytes) -> Int { 0 }
fn generic[Set](x: Set) -> Set { x }
fn main() -> Int { 0 }
"#;
        let found = std_type_import_messages(src);
        assert!(found.is_empty(), "{found:#?}");
    }

    #[test]
    fn non_std_builtin_types_need_no_import() {
        let src = r#"
fn uses(
    a: Option[Int],
    b: Result[String, Bool],
    c: (Int, Char),
    d: Fn(Float64) -> UInt8,
) -> Int {
    0
}
fn main() -> Int { 0 }
"#;
        let found = std_type_import_messages(src);
        assert!(found.is_empty(), "{found:#?}");
    }

    fn e1289_messages(src: &str) -> Vec<String> {
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics: {d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, _d2) = resolve(&ir, "test.aic");
        check(&ir, &res, "test.aic")
            .diagnostics
            .into_iter()
            .filter(|d| d.code == "E1289")
            .map(|d| d.message)
            .collect()
    }

    #[test]
    fn closures_cannot_mutate_captured_bindings() {
        let cases = [
            (
                "fn f() -> Int { let mut n = 0; let inc = |d: Int| -> Int { n = n + d; n }; inc(1) }",
                vec!["closure cannot assign to captured variable 'n'"],
            ),
            (
                "fn bump(x: RefMut[Int]) -> Int { 0 }\nfn f() -> Int { let mut n = 0; let g = |d: Int| -> Int { bump(&mut n); d }; g(1) }",
                vec!["closure cannot mutably borrow captured variable 'n'"],
            ),
            (
                // Nested closures: the inner closure captures from the outer
                // function and from the outer closure.
                "fn f() -> Int { let mut n = 0; let outer = |a: Int| -> Int { let mut m = a; let inner = |b: Int| -> Int { n = b; m = b; b }; inner(a) }; outer(1) }",
                vec![
                    "closure cannot assign to captured variable 'n'",
                    "closure cannot assign to captured variable 'm'",
                ],
            ),
            (
                // A binding shadowed only inside an inner block is captured
                // again after the block ends.
                "fn f() -> Int { let mut n = 0; let g = |d: Int| -> Int { if d > 0 { let mut n = d; n = n + 1; } else { () }; n = d; d }; g(1) }",
                vec!["closure cannot assign to captured variable 'n'"],
            ),
        ];
        for (body, expected) in cases {
            let src = format!("{body}\nfn main() -> Int {{ 0 }}\n");
            assert_eq!(e1289_messages(&src), expected, "{body}");
        }
    }

    #[test]
    fn closures_may_mutate_their_own_bindings() {
        let src = r#"
fn f() -> Int {
    let n = 10;
    let g = |d: Int| -> Int {
        let mut acc = d;
        acc = acc + n;
        let mut n = 1;
        n = n + acc;
        let mut i = 0;
        while i < 3 {
            i = i + 1;
        };
        n + i
    };
    g(1)
}
fn main() -> Int { 0 }
"#;
        assert!(e1289_messages(src).is_empty(), "{:?}", e1289_messages(src));
    }

    #[test]
    fn closures_in_structs_and_returned_closures_are_checked() {
        let stored = r#"
struct Handler { run: Fn(Int) -> Int }
fn make() -> Handler {
    let mut total = 0;
    Handler { run: |x: Int| -> Int { total = total + x; total } }
}
fn main() -> Int { 0 }
"#;
        assert_eq!(
            e1289_messages(stored),
            vec!["closure cannot assign to captured variable 'total'"]
        );
        let returned = r#"
fn counter() -> Fn(Int) -> Int {
    let mut count = 0;
    |step: Int| -> Int { count = count + step; count }
}
fn main() -> Int { 0 }
"#;
        assert_eq!(
            e1289_messages(returned),
            vec!["closure cannot assign to captured variable 'count'"]
        );
    }

    #[test]
    fn method_effects_propagate_through_the_call_graph() {
        // The method key `Probe::read` used to be split into module `Probe`
        // and function `read`, so the method body was never followed.
        let src = r#"
import std.io;
struct Probe { n: Int }
impl Probe {
    fn read(self: Probe) -> Int effects { io } capabilities { io } {
        print_int(self.n);
        self.n
    }
}
fn caller(p: Probe) -> Int {
    p.read()
}
fn main() -> Int { 0 }
"#;
        let codes = error_codes(src);
        // The transitive capability check now follows the method body.
        assert!(codes.contains(&"E2009".to_string()), "{codes:?}");
    }

    const GENERIC_HELPERS: &str = r#"
struct Box[T] { value: T }
fn unbox[T](b: Box[T]) -> T { b.value }
fn empty_box[T]() -> Option[Box[T]] { None() }
fn fill[T](slot: Option[Box[T]], value: T) -> Box[T] { Box { value: value } }
fn rewrap[T](b: Box[T]) -> Box[Box[T]] { Box { value: b } }
"#;

    #[test]
    fn generic_struct_literal_argument_infers_from_fields() {
        let src =
            format!("{GENERIC_HELPERS}fn main() -> Int {{ unbox(Box {{ value: 41 }}) + 1 }}\n");
        assert!(error_codes(&src).is_empty(), "{:?}", error_codes(&src));
    }

    #[test]
    fn nested_generic_literals_and_calls_as_arguments_infer() {
        let src = format!(
            "{GENERIC_HELPERS}fn main() -> Int {{ unbox(unbox(rewrap(Box {{ value: 7 }}))) }}\n"
        );
        assert!(error_codes(&src).is_empty(), "{:?}", error_codes(&src));
    }

    #[test]
    fn generic_constructor_argument_is_inferred_from_sibling_arguments() {
        let src = format!("{GENERIC_HELPERS}fn main() -> Int {{ unbox(fill(empty_box(), 5)) }}\n");
        assert!(error_codes(&src).is_empty(), "{:?}", error_codes(&src));
    }

    #[test]
    fn deferred_inference_still_reports_real_mismatches() {
        let src = format!(
            "{GENERIC_HELPERS}fn main() -> Int {{ unbox(fill(Some(Box {{ value: \"s\" }}), 5)) }}\n"
        );
        assert!(
            error_codes(&src).contains(&"E1214".to_string()),
            "{:?}",
            error_codes(&src)
        );
    }

    #[test]
    fn uninferable_generic_constructor_is_still_rejected() {
        let src = format!("{GENERIC_HELPERS}fn main() -> Int {{ let b = empty_box(); 0 }}\n");
        assert!(
            error_codes(&src).contains(&"E1204".to_string()),
            "{:?}",
            error_codes(&src)
        );
    }

    fn match_diagnostics(src: &str) -> Vec<(String, String)> {
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics: {d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, _d2) = resolve(&ir, "test.aic");
        check(&ir, &res, "test.aic")
            .diagnostics
            .into_iter()
            .filter(|d| matches!(d.severity, Severity::Error))
            .map(|d| (d.code, d.message))
            .collect()
    }

    #[test]
    fn nested_variant_arms_are_reachable_and_missing_payloads_are_witnessed() {
        let src = r#"
enum Color { Red, Green, Blue }
fn f(c: Option[Color]) -> Int {
    match c {
        Some(Red) => 1,
        Some(Green) => 2,
        None => 0,
    }
}
"#;
        assert_eq!(
            match_diagnostics(src),
            vec![(
                "E1247".to_string(),
                "non-exhaustive match: missing pattern `Some(Blue)`".to_string()
            )]
        );
    }

    #[test]
    fn tuple_and_literal_matches_report_exact_witnesses() {
        let src = r#"
enum Color { Red, Green, Blue }
fn g(t: (Color, Bool)) -> Int {
    match t {
        (Red, true) => 1,
        (Green, _) => 2,
        (Blue, _) => 3,
    }
}
fn h(x: Option[Int]) -> Int {
    match x {
        Some(1) => 1,
        Some(_) => 2,
        None => 0,
    }
}
fn i(n: Int) -> Int {
    match n {
        1 => 1,
        2 => 2,
    }
}
fn j(s: String) -> Int {
    match s {
        "a" => 1,
        _ => 0,
    }
}
"#;
        assert_eq!(
            match_diagnostics(src),
            vec![
                (
                    "E1290".to_string(),
                    "non-exhaustive match: missing pattern `(Red, false)`".to_string()
                ),
                // Integer literals are value ranges: the gaps are reported.
                (
                    "E1290".to_string(),
                    "non-exhaustive match: missing patterns `-9223372036854775808..=0`, `3..=9223372036854775807`".to_string()
                ),
            ]
        );
    }

    #[test]
    fn unreachable_arms_are_found_through_nesting_and_or_patterns() {
        let src = r#"
enum Color { Red, Green, Blue }
fn f(c: Option[Color]) -> Int {
    match c {
        Some(Red | Green) => 1,
        Some(_) => 2,
        Some(Blue) => 3,
        None => 0,
        _ => 4,
    }
}
"#;
        let codes: Vec<String> = match_diagnostics(src)
            .into_iter()
            .map(|(code, _)| code)
            .collect();
        assert_eq!(codes, vec!["E1251", "E1251"]);
    }

    #[test]
    fn guarded_arms_do_not_count_toward_exhaustiveness() {
        let src = r#"
enum Color { Red, Green, Blue }
fn f(c: Color, flag: Bool) -> Int {
    match c {
        Red => 1,
        Green if flag => 2,
        Blue => 3,
    }
}
"#;
        assert_eq!(
            match_diagnostics(src),
            vec![(
                "E1249".to_string(),
                "non-exhaustive match: missing variant `Green`".to_string()
            )]
        );
    }

    #[test]
    fn struct_patterns_are_checked_field_by_field() {
        let src = r#"
enum Color { Red, Green, Blue }
struct Pixel { lit: Bool, color: Color }
fn f(p: Pixel) -> Int {
    match p {
        Pixel { lit: true, .. } => 1,
        Pixel { lit: false, color: Red } => 2,
    }
}
"#;
        let diagnostics = match_diagnostics(src);
        assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
        assert_eq!(diagnostics[0].0, "E1290");
        assert!(
            diagnostics[0]
                .1
                .contains("`Pixel { color: Blue, lit: false }`")
                && diagnostics[0]
                    .1
                    .contains("`Pixel { color: Green, lit: false }`"),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn bool_and_result_matches_keep_their_codes() {
        let src = r#"
fn b(x: Bool) -> Int {
    match x {
        true => 1,
    }
}
fn r(x: Result[Int, Bool]) -> Int {
    match x {
        Ok(_) => 1,
        Err(true) => 2,
    }
}
"#;
        assert_eq!(
            match_diagnostics(src),
            vec![
                (
                    "E1246".to_string(),
                    "non-exhaustive bool match; missing: false".to_string()
                ),
                (
                    "E1248".to_string(),
                    "non-exhaustive match: missing pattern `Err(false)`".to_string()
                ),
            ]
        );
    }

    #[test]
    fn option_match_exhaustive() {
        let src = r#"
fn f(x: Option[Int]) -> Int {
    match x {
        None => 0,
        Some(v) => v,
    }
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty());
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty());
        let out = check(&ir, &res, "test.aic");
        assert!(out.diagnostics.is_empty());
    }

    #[test]
    fn string_and_struct_patterns_typecheck() {
        let src = r#"
struct User {
    name: String,
    age: Int,
}

fn f(method: String, user: User) -> Int {
    let status = match method {
        "GET" => 1,
        "POST" => 2,
        _ => 0,
    };
    let age = match user {
        User { age: years, .. } => years,
    };
    status + age
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(
            !out.diagnostics
                .iter()
                .any(|d| matches!(d.severity, Severity::Error)),
            "typecheck diagnostics={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn detects_missing_effect() {
        let src = r#"
import std.io;
fn io_fn() -> () effects { io } {
    print_int(1)
}
fn pure_fn() -> () {
    io_fn()
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty());
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty());
        let out = check(&ir, &res, "test.aic");
        assert!(out.diagnostics.iter().any(|d| d.code == "E2001"));
    }

    #[test]
    fn reports_transitive_effect_path() {
        let src = r#"
import std.io;
fn leaf() -> () effects { io } {
    print_int(1)
}
fn middle() -> () {
    leaf()
}
fn top() -> () {
    middle()
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty());
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty());
        let out = check(&ir, &res, "test.aic");
        let diag = out
            .diagnostics
            .iter()
            .find(|d| d.code == "E2005")
            .expect("missing transitive effect diagnostic");
        assert!(
            diag.message.contains("top -> middle"),
            "message={}",
            diag.message
        );
        assert_eq!(
            out.function_effect_usage.get("top"),
            Some(&BTreeSet::from(["io".to_string()]))
        );
    }

    #[test]
    fn resource_protocol_accepts_valid_channel_sequence() {
        let src = r#"
enum ConcurrencyError { Closed }
struct IntChannel { handle: Int }
fn send_int(ch: IntChannel, value: Int, timeout_ms: Int) -> Result[Bool, ConcurrencyError] effects { concurrency } { Ok(true) }
fn recv_int(ch: IntChannel, timeout_ms: Int) -> Result[Int, ConcurrencyError] effects { concurrency } { Ok(0) }
fn close_channel(ch: IntChannel) -> Result[Bool, ConcurrencyError] effects { concurrency } { Ok(true) }

fn main() -> Int effects { concurrency } {
    let ch = IntChannel { handle: 1 };
    let _sent = send_int(ch, 1, 100);
    let _recv = recv_int(ch, 100);
    let _closed = close_channel(ch);
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={:#?}", d1);
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={:#?}", d2);
        let out = check(&ir, &res, "test.aic");
        assert!(
            !out.diagnostics.iter().any(|d| d.code == "E2006"),
            "diags={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn resource_protocol_reports_use_after_close() {
        let src = r#"
enum ConcurrencyError { Closed }
struct IntChannel { handle: Int }
fn send_int(ch: IntChannel, value: Int, timeout_ms: Int) -> Result[Bool, ConcurrencyError] effects { concurrency } { Ok(true) }
fn close_channel(ch: IntChannel) -> Result[Bool, ConcurrencyError] effects { concurrency } { Ok(true) }

fn main() -> Int effects { concurrency } {
    let ch = IntChannel { handle: 1 };
    let _closed = close_channel(ch);
    let _sent = send_int(ch, 7, 50);
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={:#?}", d1);
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={:#?}", d2);
        let out = check(&ir, &res, "test.aic");
        let diag = out
            .diagnostics
            .iter()
            .find(|d| d.code == "E2006")
            .expect("missing E2006 protocol diagnostic");
        assert!(
            diag.message.contains("send_int") && diag.message.contains("closed IntChannel"),
            "message={}",
            diag.message
        );
    }

    #[test]
    fn resource_protocol_accepts_valid_generic_channel_sequence() {
        let src = r#"
enum ChannelError { Closed }
enum ConcurrencyError { Closed }
struct Sender[T] { handle: Int }
struct Receiver[T] { handle: Int }
fn send[T](tx: Sender[T], value: T) -> Result[Bool, ChannelError] effects { concurrency } { Ok(true) }
fn recv[T](rx: Receiver[T]) -> Result[T, ChannelError] effects { concurrency } { Err(Closed()) }
fn close_sender[T](tx: Sender[T]) -> Result[Bool, ConcurrencyError] effects { concurrency } { Ok(true) }
fn close_receiver[T](rx: Receiver[T]) -> Result[Bool, ConcurrencyError] effects { concurrency } { Ok(true) }

fn main() -> Int effects { concurrency } {
    let tx: Sender[String] = Sender { handle: 1 };
    let rx: Receiver[String] = Receiver { handle: 2 };
    let _sent = send(tx, "hello");
    let _recv = recv(rx);
    let _close_tx = close_sender(tx);
    let _close_rx = close_receiver(rx);
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={:#?}", d1);
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={:#?}", d2);
        let out = check(&ir, &res, "test.aic");
        assert!(
            !out.diagnostics.iter().any(|d| d.code == "E2006"),
            "diags={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn resource_protocol_reports_generic_terminal_reuse_matrix() {
        let src = r#"
enum ChannelError { Closed, Timeout }
enum ConcurrencyError { Closed }
struct Sender[T] { handle: Int }
struct Receiver[T] { handle: Int }
fn send[T](tx: Sender[T], value: T) -> Result[Bool, ChannelError] effects { concurrency } { Ok(true) }
fn recv_timeout[T](rx: Receiver[T], timeout_ms: Int) -> Result[T, ChannelError] effects { concurrency } { Err(Timeout()) }
fn close_sender[T](tx: Sender[T]) -> Result[Bool, ConcurrencyError] effects { concurrency } { Ok(true) }
fn close_receiver[T](rx: Receiver[T]) -> Result[Bool, ConcurrencyError] effects { concurrency } { Ok(true) }

fn main() -> Int effects { concurrency } {
    let tx: Sender[String] = Sender { handle: 1 };
    let rx: Receiver[String] = Receiver { handle: 2 };
    let _close_tx = close_sender(tx);
    let _send_again = send(tx, "x");
    let _close_tx_again = close_sender(tx);
    let _close_rx = close_receiver(rx);
    let _recv_again = recv_timeout(rx, 10);
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={:#?}", d1);
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={:#?}", d2);
        let out = check(&ir, &res, "test.aic");
        let e2006 = out
            .diagnostics
            .iter()
            .filter(|d| d.code == "E2006")
            .collect::<Vec<_>>();
        assert_eq!(e2006.len(), 3, "diagnostics={:#?}", out.diagnostics);
        assert!(
            e2006.iter().any(|diag| {
                diag.message.contains("send")
                    && diag.message.contains("close_sender")
                    && diag.message.contains("Sender[String]")
            }),
            "diagnostics={:#?}",
            out.diagnostics
        );
        assert!(
            e2006.iter().any(|diag| {
                diag.message.contains("close_sender")
                    && diag.message.contains("Sender[String]")
                    && diag.message.contains("terminal 'close_sender'")
            }),
            "diagnostics={:#?}",
            out.diagnostics
        );
        assert!(
            e2006.iter().any(|diag| {
                diag.message.contains("recv_timeout")
                    && diag.message.contains("close_receiver")
                    && diag.message.contains("Receiver[String]")
            }),
            "diagnostics={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn resource_protocol_checker_avoids_branch_false_positive() {
        let src = r#"
enum ConcurrencyError { Closed }
struct IntChannel { handle: Int }
fn send_int(ch: IntChannel, value: Int, timeout_ms: Int) -> Result[Bool, ConcurrencyError] effects { concurrency } { Ok(true) }
fn close_channel(ch: IntChannel) -> Result[Bool, ConcurrencyError] effects { concurrency } { Ok(true) }

fn maybe_close(ch: IntChannel, flag: Bool) -> Int effects { concurrency } {
    if flag {
        let _closed = close_channel(ch);
    } else {
        ()
    };
    let _sent = send_int(ch, 1, 25);
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={:#?}", d1);
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={:#?}", d2);
        let out = check(&ir, &res, "test.aic");
        assert!(
            !out.diagnostics.iter().any(|d| d.code == "E2006"),
            "diags={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn reports_missing_capability_with_transitive_path_and_fix() {
        let src = r#"
import std.io;
fn leaf() -> () effects { io } capabilities { io } {
    print_int(1)
}
fn middle() -> () effects { io } {
    leaf()
}
fn top() -> () effects { io } {
    middle()
}
"#;
        let file = std::env::temp_dir().join(format!(
            "aic_capability_fix_{}_{}.aic",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time before unix epoch")
                .as_nanos()
        ));
        std::fs::write(&file, src).expect("write temp source");
        let file = file.to_string_lossy().to_string();

        let (program, d1) = parse(src, &file);
        assert!(d1.is_empty(), "parse diagnostics={:#?}", d1);
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, &file);
        assert!(d2.is_empty(), "resolve diagnostics={:#?}", d2);
        let out = check(&ir, &res, &file);
        let _ = std::fs::remove_file(&file);
        let diag = out
            .diagnostics
            .iter()
            .find(|d| d.code == "E2009" && d.message.contains("top"))
            .expect("missing E2009 capability diagnostic");
        assert!(
            diag.message.contains("top -> middle"),
            "message={}",
            diag.message
        );
        assert!(
            diag.suggested_fixes.iter().any(|fix| {
                fix.replacement
                    .as_deref()
                    .unwrap_or_default()
                    .contains("capabilities { io }")
            }),
            "fixes={:#?}",
            diag.suggested_fixes
        );
    }

    #[test]
    fn resource_protocol_accepts_valid_fs_sequence() {
        let src = r#"
enum FsError { Closed }
struct FileHandle { handle: Int }
fn file_read_line(file: FileHandle) -> Result[Int, FsError] effects { fs } capabilities { fs } { Ok(0) }
fn file_close(file: FileHandle) -> Result[Bool, FsError] effects { fs } capabilities { fs } { Ok(true) }

fn main() -> Int effects { fs } capabilities { fs } {
    let file = FileHandle { handle: 1 };
    let _line = file_read_line(file);
    let _closed = file_close(file);
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={:#?}", d1);
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={:#?}", d2);
        let out = check(&ir, &res, "test.aic");
        assert!(
            !out.diagnostics.iter().any(|d| d.code == "E2006"),
            "diags={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn resource_protocol_reports_fs_use_after_close() {
        let src = r#"
enum FsError { Closed }
struct FileHandle { handle: Int }
fn file_read_line(file: FileHandle) -> Result[Int, FsError] effects { fs } capabilities { fs } { Ok(0) }
fn file_close(file: FileHandle) -> Result[Bool, FsError] effects { fs } capabilities { fs } { Ok(true) }

fn main() -> Int effects { fs } capabilities { fs } {
    let file = FileHandle { handle: 1 };
    let _closed = file_close(file);
    let _line = file_read_line(file);
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={:#?}", d1);
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={:#?}", d2);
        let out = check(&ir, &res, "test.aic");
        let diag = out
            .diagnostics
            .iter()
            .find(|d| d.code == "E2006")
            .expect("missing E2006 protocol diagnostic");
        assert!(
            diag.message.contains("file_read_line") && diag.message.contains("closed FileHandle"),
            "message={}",
            diag.message
        );
    }

    #[test]
    fn resource_protocol_reports_net_and_proc_terminal_reuse() {
        let src = r#"
enum NetError { Closed }
enum TlsError { Closed }
enum ProcError { Done }
struct TcpStream { handle: Int }
struct TlsStream { handle: Int }
struct ProcHandle { handle: Int }
fn tcp_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Int, NetError] effects { net } capabilities { net } { Ok(0) }
fn tcp_close[S](socket: S) -> Result[Bool, NetError] effects { net } capabilities { net } { Ok(true) }
fn tls_send(stream: TlsStream, payload: String) -> Result[Int, TlsError] effects { net } capabilities { net } { Ok(0) }
fn tls_close(stream: TlsStream) -> Result[Bool, TlsError] effects { net } capabilities { net } { Ok(true) }
fn wait(handle: ProcHandle) -> Result[Int, ProcError] effects { proc } capabilities { proc } { Ok(0) }
fn is_running(handle: ProcHandle) -> Result[Bool, ProcError] effects { proc } capabilities { proc } { Ok(true) }

fn main() -> Int effects { net, proc } capabilities { net, proc } {
    let sock = TcpStream { handle: 7 };
    let _closed = tcp_close(sock);
    let _recv = tcp_recv(sock, 1, 1);
    let tls = TlsStream { handle: 5 };
    let _tls_closed = tls_close(tls);
    let _tls_send = tls_send(tls, "x");

    let child = ProcHandle { handle: 9 };
    let _waited = wait(child);
    let _alive = is_running(child);
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={:#?}", d1);
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={:#?}", d2);
        let out = check(&ir, &res, "test.aic");
        let e2006 = out
            .diagnostics
            .iter()
            .filter(|d| d.code == "E2006")
            .collect::<Vec<_>>();
        assert!(
            e2006.iter().any(|diag| diag.message.contains("tcp_recv")),
            "diagnostics={:#?}",
            out.diagnostics
        );
        assert!(
            e2006.iter().any(|diag| diag.message.contains("is_running")),
            "diagnostics={:#?}",
            out.diagnostics
        );
        assert!(
            e2006.iter().any(|diag| diag.message.contains("tls_send")),
            "diagnostics={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn parse_generic_args_nested() {
        let args = extract_generic_args("Result[Option[Int], Result[Int, Bool]]").unwrap();
        assert_eq!(args.len(), 2);
        assert_eq!(args[0], "Option[Int]");
    }

    #[test]
    fn await_bridge_submit_type_supports_net_tls_and_fs_results() {
        assert_eq!(
            await_bridge_submit_type("Result[AsyncIntOp, NetError]"),
            Some("Result[Int, NetError]".to_string())
        );
        assert_eq!(
            await_bridge_submit_type("Result[AsyncStringOp, NetError]"),
            Some("Result[Bytes, NetError]".to_string())
        );
        assert_eq!(
            await_bridge_submit_type("Result[AsyncIntOp, TlsError]"),
            Some("Result[Int, TlsError]".to_string())
        );
        assert_eq!(
            await_bridge_submit_type("Result[AsyncStringOp, TlsError]"),
            Some("Result[Bytes, TlsError]".to_string())
        );
        assert_eq!(
            await_bridge_submit_type("Result[AsyncFsBoolOp, FsError]"),
            Some("Result[Bool, FsError]".to_string())
        );
        assert_eq!(
            await_bridge_submit_type("Result[AsyncFsTextOp, FsError]"),
            Some("Result[String, FsError]".to_string())
        );
        assert_eq!(
            await_bridge_submit_type("Result[AsyncFsBytesOp, FsError]"),
            Some("Result[Bytes, FsError]".to_string())
        );
    }

    #[test]
    fn merge_option_types() {
        assert_eq!(merge_types("Option[Int]", "Option[<?>]"), "Option[Int]");
    }

    #[test]
    fn split_top_level_works() {
        let parts = split_top_level("Int, Option[Int], Result[Int, Bool]");
        assert_eq!(parts.len(), 3);
    }

    #[test]
    fn infers_annotation_free_let_binding() {
        let src = r#"
fn f() -> Int {
    let x = 41;
    x + 1
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty());
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty());
        let out = check(&ir, &res, "test.aic");
        assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
    }

    #[test]
    fn ambiguous_none_binding_requires_annotation() {
        let src = r#"
fn f() -> Int {
    let x = None;
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty());
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty());
        let out = check(&ir, &res, "test.aic");
        assert!(out
            .diagnostics
            .iter()
            .any(|d| { d.code == "E1204" && d.message.contains("cannot infer concrete type") }));
    }

    #[test]
    fn propagates_block_tail_type_in_let() {
        let src = r#"
fn f(flag: Bool) -> Int {
    let x = if flag { 1 } else { 2 };
    x
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty());
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty());
        let out = check(&ir, &res, "test.aic");
        assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
    }

    #[test]
    fn infers_multi_generic_enum_variant_from_expected_type() {
        let src = r#"
enum SelectResult[A, B] {
    First(A),
    Second(B),
    Timeout,
}

fn pick_first[A, B](value: A) -> SelectResult[A, B] {
    First(value)
}

fn pick_second[A, B](value: B) -> SelectResult[A, B] {
    Second(value)
}

fn pick_timeout[A, B]() -> SelectResult[A, B] {
    Timeout()
}

fn main() -> Int {
    let first: SelectResult[Int, String] = pick_first(7);
    let second: SelectResult[Int, String] = pick_second("quit");
    let timeout: SelectResult[Int, String] = pick_timeout();
    let first_ok = match first {
        First(v) => if v == 7 { 1 } else { 0 },
        Second(_) => 0,
        Timeout => 0,
    };
    let second_ok = match second {
        First(_) => 0,
        Second(v) => if v == "quit" { 1 } else { 0 },
        Timeout => 0,
    };
    let timeout_ok = match timeout {
        Timeout => 1,
        _ => 0,
    };
    if first_ok + second_ok + timeout_ok == 3 { 1 } else { 0 }
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(
            !out.diagnostics.iter().any(|diag| diag.code == "E1212"),
            "typecheck diagnostics={:#?}",
            out.diagnostics
        );
        assert!(
            !out.diagnostics.iter().any(|diag| diag.code == "E2104"),
            "typecheck diagnostics={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn propagates_expected_type_into_if_and_match_branches() {
        let src = r#"
enum SelectResult[A, B] {
    First(A),
    Second(B),
    Timeout,
}

fn from_if[A, B](ok: Bool, a: A, b: B) -> SelectResult[A, B] {
    if ok { First(a) } else { Second(b) }
}

fn from_match[A, B](code: Int, a: A, b: B) -> SelectResult[A, B] {
    match code {
        0 => First(a),
        1 => Second(b),
        _ => Timeout(),
    }
}

fn main() -> Int {
    let a = from_if(true, 7, "quit");
    let b = from_match(2, 7, "quit");
    let a_ok = match a {
        First(v) => if v == 7 { 1 } else { 0 },
        _ => 0,
    };
    let b_ok = match b {
        Timeout => 1,
        _ => 0,
    };
    if a_ok + b_ok == 2 { 1 } else { 0 }
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(
            !out.diagnostics.iter().any(|diag| diag.code == "E1212"),
            "typecheck diagnostics={:#?}",
            out.diagnostics
        );
        assert!(
            !out.diagnostics.iter().any(|diag| diag.code == "E2104"),
            "typecheck diagnostics={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn typed_holes_warn_and_infer_supported_positions() {
        let src = r#"
struct Counter {
    value: _,
}

fn plus_one(x: _) -> _ {
    let y: _ = x + 1;
    y
}

fn main() -> Int {
    let counter = Counter { value: 41 };
    let out: _ = plus_one(counter.value);
    out
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");

        assert!(
            !out.diagnostics
                .iter()
                .any(|diag| matches!(diag.severity, Severity::Error)),
            "unexpected errors: {:#?}",
            out.diagnostics
        );
        assert!(
            out.diagnostics
                .iter()
                .any(|diag| diag.code == "E6003" && matches!(diag.severity, Severity::Warning)),
            "expected typed-hole warning E6003, got: {:#?}",
            out.diagnostics
        );
        assert_eq!(out.holes.len(), 5, "holes={:#?}", out.holes);
        assert!(out
            .holes
            .iter()
            .any(|hole| hole.context == "struct field 'Counter.value'" && hole.inferred == "Int"));
        assert!(out.holes.iter().any(|hole| {
            hole.context == "parameter 'x' in function 'plus_one'" && hole.inferred == "Int"
        }));
        assert!(out
            .holes
            .iter()
            .any(|hole| hole.context == "return type in function 'plus_one'"
                && hole.inferred == "Int"));
        assert!(out
            .holes
            .iter()
            .any(|hole| hole.context == "let binding 'y'" && hole.inferred == "Int"));
        assert!(out
            .holes
            .iter()
            .any(|hole| hole.context == "let binding 'out'" && hole.inferred == "Int"));
    }

    #[test]
    fn struct_defaults_allow_omitted_fields_and_auto_default_call() {
        let src = r#"
struct Config {
    port: Int = 40 + 2,
    enabled: Bool = true,
}

fn main() -> Int {
    let c = Config { enabled: false };
    let d = Config::default();
    if c.port == 42 && d.enabled { 1 } else { 0 }
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(
            !out.diagnostics
                .iter()
                .any(|diag| matches!(diag.severity, Severity::Error)),
            "typecheck diagnostics={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn struct_literal_still_requires_non_default_fields() {
        let src = r#"
struct Config {
    port: Int = 1,
    retries: Int,
}

fn main() -> Int {
    let c = Config { };
    c.retries
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(out.diagnostics.iter().any(|diag| diag.code == "E1227"
            && diag.message.contains("missing field")
            && diag.message.contains("Config.retries")));
    }

    #[test]
    fn struct_default_call_requires_all_fields_to_have_defaults() {
        let src = r#"
struct Config {
    port: Int = 1,
    retries: Int,
}

fn main() -> Int {
    let c = Config::default();
    c.port
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(out.diagnostics.iter().any(|diag| {
            diag.code == "E1218"
                && diag.message.contains("auto-generated")
                && diag.message.contains("Config::default")
        }));
    }

    #[test]
    fn struct_default_expression_must_be_compile_time_evaluable() {
        let src = r#"
fn runtime() -> Int { 1 }

struct Bad {
    value: Int = runtime(),
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(out.diagnostics.iter().any(|diag| {
            diag.code == "E1287"
                && diag.message.contains("default value for field")
                && diag.message.contains("Bad.value")
                && diag.message.contains("cannot call functions")
        }));
    }

    #[test]
    fn struct_default_expression_type_must_match_field() {
        let src = r#"
struct Bad {
    value: Bool = 1,
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(out.diagnostics.iter().any(|diag| {
            diag.code == "E1226"
                && diag.message.contains("default value for field")
                && diag.message.contains("Bad.value")
                && diag.message.contains("expects")
                && diag.message.contains("Bool")
                && diag.message.contains("found")
                && diag.message.contains("Int")
        }));
    }

    #[test]
    fn bitwise_and_shift_int_operands_typecheck() {
        let src = r#"
fn main() -> Int {
    let a = 0xFF & 0x0F;
    let b = a | 0xF0;
    let c = b ^ 0xAA;
    let d = c << 2;
    let e = d >> 1;
    let f = e >>> 1;
    ~f
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(out.diagnostics.is_empty(), "diags={:#?}", out.diagnostics);
    }

    #[test]
    fn bitwise_bool_operands_report_helpful_diagnostic() {
        let src = r#"
fn sample(x: Bool, y: Bool) -> Int {
    let v = x & y;
    if v { 1 } else { 0 }
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        let diag = out
            .diagnostics
            .iter()
            .find(|d| d.code == "E1230" && d.message.contains("'&'"))
            .expect("missing bitwise type diagnostic");
        assert!(
            diag.help
                .iter()
                .any(|hint| hint.contains("&&") || hint.contains("||")),
            "help={:?}, diag={diag:#?}",
            diag.help
        );
    }

    #[test]
    fn spawn_requires_send_bound_for_payload_type() {
        let src = r#"
trait Send[T];

struct Task[T] {
    handle: Int,
}

struct FileHandle {
    handle: Int,
}

struct Payload {
    file: FileHandle,
}

fn spawn[T: Send](f: Fn() -> T) -> Task[T] {
    let _unused = f;
    Task { handle: 0 }
}

fn main() -> Int {
    let payload = Payload { file: FileHandle { handle: 7 } };
    let _task: Task[Payload] = spawn(|| -> Payload { payload });
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        let diag = out
            .diagnostics
            .iter()
            .find(|d| d.code == "E1258" && d.message.contains("Send"))
            .expect("missing Send-bound diagnostic");
        assert!(
            diag.help.iter().any(|hint| {
                hint.contains("Payload.file")
                    || hint.contains("runtime handle")
                    || hint.contains("not Send")
            }),
            "help={:?}, diag={diag:#?}",
            diag.help
        );
    }

    #[test]
    fn channel_send_requires_send_bound_for_payload_type() {
        let src = r#"
trait Send[T];

struct Sender[T] {
    handle: Int,
}

struct FileHandle {
    handle: Int,
}

fn send[T: Send](tx: Sender[T], value: T) -> Int {
    let _tx = tx;
    let _value = value;
    1
}

fn main() -> Int {
    let tx: Sender[FileHandle] = Sender { handle: 1 };
    let file = FileHandle { handle: 2 };
    let _sent = send(tx, file);
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code == "E1258" && d.message.contains("Send")),
            "diags={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn fixed_width_integer_ops_require_matching_signedness_and_width() {
        let src = r#"
fn sample(a: Int8, b: UInt16) -> Int {
    let _bad_add = a + b;
    let _bad_cmp = a < b;
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(
            out.diagnostics.iter().any(|d| {
                d.code == "E1230"
                    && d.message.contains("matching integer signedness/width")
                    && d.message.contains("Int8")
                    && d.message.contains("UInt16")
            }),
            "diags={:#?}",
            out.diagnostics
        );
        assert!(
            out.diagnostics.iter().any(|d| {
                d.code == "E1232"
                    && d.message.contains("fixed-width integers")
                    && d.message.contains("Int8")
                    && d.message.contains("UInt16")
            }),
            "diags={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn fixed_width_assignments_allow_only_lossless_conversions() {
        let src = r#"
fn sample(a: Int16, b: UInt16) -> Int {
    let _widen_ok: Int32 = a;
    let _bad_narrow: Int8 = a;
    let _bad_sign: UInt16 = a;
    let _bad_unsigned_to_signed: Int8 = b;
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        let mismatches = out.diagnostics.iter().filter(|d| d.code == "E1204").count();
        assert!(mismatches >= 3, "diags={:#?}", out.diagnostics);
    }

    #[test]
    fn fixed_width_integer_literals_narrow_and_report_range_errors() {
        let src = r#"
fn main() -> Int {
    let ok_u8: UInt8 = 255;
    let bad_u8: UInt8 = 256;
    let ok_i8: Int8 = -128;
    let bad_i8: Int8 = -129;
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code == "E1204" && d.message.contains("UInt8")),
            "diags={:#?}",
            out.diagnostics
        );
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code == "E1204" && d.message.contains("Int8")),
            "diags={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn fixed_width_integer_patterns_report_out_of_range_literals() {
        let src = r#"
fn sample(x: UInt8, y: Int8) -> Int {
    let a = match x {
        255u8 => 1,
        256 => 2,
        _ => 0,
    };
    let b = match y {
        127 => 1,
        128 => 2,
        _ => 0,
    };
    a + b
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code == "E1234" && d.message.contains("UInt8")),
            "diags={:#?}",
            out.diagnostics
        );
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code == "E1234" && d.message.contains("Int8")),
            "diags={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn fixed_width_128_literals_validate_boundaries_and_failures() {
        let src = r#"
fn main() -> Int {
    let ok_i128_min: Int128 = -170141183460469231731687303715884105728i128;
    let ok_u128_max: UInt128 = 340282366920938463463374607431768211455u128;
    let bad_i128: Int128 = 170141183460469231731687303715884105728i128;
    let bad_u128_neg: UInt128 = -1u128;
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code == "E1204" && d.message.contains("Int128")),
            "diags={:#?}",
            out.diagnostics
        );
        assert!(
            out.diagnostics
                .iter()
                .any(|d| d.code == "E1204" && d.message.contains("UInt128")),
            "diags={:#?}",
            out.diagnostics
        );
    }

    fn literal_check_diagnostics(src: &str) -> Vec<crate::diagnostics::Diagnostic> {
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        check(&ir, &res, "test.aic").diagnostics
    }

    #[test]
    fn literals_above_int64_max_fit_unsigned_64_bit_types_and_int64_minimum() {
        // #516: the full range of every 64-bit type, suffixed or not.
        let src = r#"
fn pick(x: UInt64) -> Int {
    match x {
        18446744073709551615 => 2,
        9223372036854775808..=18446744073709551614 => 1,
        _ => 0,
    }
}

fn low(x: Int) -> Int {
    match x {
        -9223372036854775808 => 1,
        _ => 0,
    }
}

fn wide() -> UInt64 {
    18446744073709551615
}

fn main() -> Int {
    let a: UInt64 = 18446744073709551615u64;
    let b: USize = 9223372036854775808;
    let c: UInt = 18446744073709551615;
    let d = -9223372036854775808i64;
    let e: Int = -9223372036854775808;
    let f: Int64 = -9223372036854775808;
    let g: UInt64 = 0xFFFF_FFFF_FFFF_FFFF;
    let h: Int128 = -170141183460469231731687303715884105728;
    let i: UInt128 = 340282366920938463463374607431768211455;
    let j = -9223372036854775808;
    let k = 9223372036854775807;
    pick(18446744073709551615) + low(-9223372036854775808)
}
"#;
        let diagnostics = literal_check_diagnostics(src);
        assert!(
            diagnostics
                .iter()
                .all(|d| !matches!(d.severity, crate::diagnostics::Severity::Error)),
            "diags={diagnostics:#?}"
        );
    }

    #[test]
    fn literals_outside_their_type_are_e1204_and_e1234() {
        for (src, needle) in [
            // No expected type: the literal is an `Int`.
            (
                "fn main() -> Int { let x = 9223372036854775808; 0 }",
                "'9223372036854775808' is out of range for type 'Int'",
            ),
            (
                "fn main() -> Int { let x = -9223372036854775809; 0 }",
                "'-9223372036854775809' is out of range for type 'Int'",
            ),
            (
                "fn main() -> Int { let x: UInt64 = 18446744073709551616; 0 }",
                "'18446744073709551616' is out of range for type 'UInt64'",
            ),
            (
                "fn main() -> Int { let x: USize = 18446744073709551616; 0 }",
                "out of range for type 'USize'",
            ),
            (
                "fn main() -> Int { let x = 18446744073709551616u64; 0 }",
                "'18446744073709551616' with suffix 'u64' is out of range for type 'UInt64'",
            ),
            (
                "fn main() -> Int { let x = 9223372036854775808i64; 0 }",
                "'9223372036854775808' with suffix 'i64' is out of range for type 'Int64'",
            ),
            (
                "fn main() -> Int { let x = -9223372036854775809i64; 0 }",
                "'-9223372036854775809' with suffix 'i64' is out of range for type 'Int64'",
            ),
            (
                "fn main() -> Int { let x: UInt64 = -1; 0 }",
                "'-1' is out of range for type 'UInt64'",
            ),
            (
                "fn take(x: Int) -> Int { x } fn main() -> Int { take(18446744073709551615) }",
                "'18446744073709551615' is out of range for type 'Int'",
            ),
        ] {
            let diagnostics = literal_check_diagnostics(src);
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.code == "E1204" && d.message.contains(needle)),
                "{src}\n{diagnostics:#?}"
            );
        }
        for (src, needle) in [
            (
                "fn f(x: UInt64) -> Int { match x { 18446744073709551616 => 1, _ => 0 } }",
                "'18446744073709551616' is out of range for type 'UInt64'",
            ),
            (
                "fn f(x: Int) -> Int { match x { -9223372036854775809 => 1, _ => 0 } }",
                "'-9223372036854775809' is out of range for type 'Int'",
            ),
            (
                "fn f(x: Int) -> Int { match x { 0..=9223372036854775808 => 1, _ => 0 } }",
                "range pattern bound '9223372036854775808' is out of range for type 'Int'",
            ),
            (
                "fn f(x: UInt128) -> Int { match x { -1 => 1, _ => 0 } }",
                "'-1' is out of range for type 'UInt128'",
            ),
        ] {
            let diagnostics = literal_check_diagnostics(src);
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.code == "E1234" && d.message.contains(needle)),
                "{src}\n{diagnostics:#?}"
            );
        }
    }

    #[test]
    fn range_patterns_above_int64_max_order_exactly() {
        // A bound order that only `u128` comparison gets right: before
        // #516 these bounds did not fit the pattern's `i64`.
        let diagnostics = literal_check_diagnostics(
            "fn f(x: UInt64) -> Int { match x { 18446744073709551615..=9223372036854775808 => 1, _ => 0 } }",
        );
        assert!(
            diagnostics.iter().any(|d| d.code == "E1309"),
            "{diagnostics:#?}"
        );
        let diagnostics = literal_check_diagnostics(
            "fn f(x: UInt128) -> Int { match x { 170141183460469231731687303715884105728..=340282366920938463463374607431768211455 => 1, _ => 0 } }",
        );
        assert!(
            diagnostics
                .iter()
                .all(|d| !matches!(d.severity, crate::diagnostics::Severity::Error)),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn fixed_width_128_assignments_enforce_signedness_and_lossless_rules() {
        let src = r#"
fn sample(a: Int64, b: UInt64, c: Int128, d: UInt128) -> Int {
    let _ok_signed_widen: Int128 = a;
    let _ok_unsigned_widen: UInt128 = b;
    let _bad_signed_to_unsigned: UInt128 = c;
    let _bad_unsigned_to_signed: Int128 = d;
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        let mismatches = out.diagnostics.iter().filter(|d| d.code == "E1204").count();
        assert!(mismatches >= 2, "diags={:#?}", out.diagnostics);
    }

    #[test]
    fn size_integer_assignments_enforce_lossless_policy_with_uint_alias() {
        let src = r#"
fn sample(a: Int, b: ISize, c: USize, d: UInt32, e: UInt) -> Int {
    let _ok_int_to_isize: ISize = a;
    let _ok_isize_to_int: Int = b;
    let _ok_u32_to_usize: USize = d;
    let _ok_usize_to_uint: UInt = c;
    let _ok_uint_to_usize: USize = e;
    let _bad_usize_to_int: Int = c;
    let _bad_int_to_usize: USize = a;
    let _bad_isize_to_usize: USize = b;
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        let mismatches = out.diagnostics.iter().filter(|d| d.code == "E1204").count();
        assert!(mismatches >= 3, "diags={:#?}", out.diagnostics);
    }

    #[test]
    fn size_integer_ops_require_exact_kind_except_uint_usize_alias_match() {
        let src = r#"
fn sample(a: ISize, b: Int, c: USize, d: UInt) -> Int {
    let _ok_alias_add = c + d;
    let _bad_arith = a + b;
    let _bad_cmp = c < b;
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(
            out.diagnostics.iter().any(|d| d.code == "E1230"
                && d.message.contains("ISize")
                && d.message.contains("Int")),
            "diags={:#?}",
            out.diagnostics
        );
        assert!(
            out.diagnostics.iter().any(|d| d.code == "E1232"
                && d.message.contains("USize")
                && d.message.contains("Int")),
            "diags={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn usize_and_uint_literals_follow_unsigned_range_rules() {
        let src = r#"
fn main() -> Int {
    let _ok_usize_from_u64: USize = 42u64;
    let _ok_uint_alias: UInt = 7;
    let _bad_negative_uint: UInt = -1;
    0
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics={d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics={d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(
            out.diagnostics.iter().any(|d| d.code == "E1204"
                && (d.message.contains("USize") || d.message.contains("UInt"))),
            "diags={:#?}",
            out.diagnostics
        );
    }

    #[test]
    fn equality_needs_eq_in_every_part() {
        let accepted = [
            "fn f() -> Bool { 1 == 2 || \"x\" != \"y\" || 'a' == 'b' || 1.5 == 2.5 }",
            "struct P { x: Int, y: Float } fn f(a: P, b: P) -> Bool { a == b }",
            "enum E { A(Int), B } fn f(a: Option[E], b: E) -> Bool { a == None || a == Some(b) }",
            "fn f(a: ((), Int), b: ((), Int)) -> Bool { a != b && a <= b }",
        ];
        for source in accepted {
            let codes = error_codes(&format!("{source} fn main() -> Int {{ 0 }}"));
            assert!(codes.is_empty(), "{source}: {codes:?}");
        }
        let refused = [
            (
                "struct P { f: Fn(Int) -> Int } fn f(a: P, b: P) -> Bool { a == b }",
                "E1291",
            ),
            (
                "enum E { A(Fn(Int) -> Int), B } fn f(a: E, b: E) -> Bool { a != b }",
                "E1291",
            ),
            (
                "trait S { fn s(self: Self) -> Int; } fn f(a: dyn S, b: dyn S) -> Bool { a == b }",
                "E1291",
            ),
            (
                "struct P { x: Int } fn f(a: P, b: P) -> Bool { a < b }",
                "E1355",
            ),
            (
                "fn f(a: (Float, Int), b: (Float, Int)) -> Bool { a > b }",
                "E1355",
            ),
            ("fn f[T](a: T, b: T) -> Bool { a >= b }", "E1355"),
        ];
        for (source, code) in refused {
            let codes = error_codes(&format!("{source} fn main() -> Int {{ 0 }}"));
            assert_eq!(codes, vec![code.to_string()], "{source}");
        }
    }

    #[test]
    fn generic_equality_is_checked_per_instantiation() {
        let src = r#"
struct Point { f: Fn(Int) -> Int }

fn same[T](a: T, b: T) -> Bool {
    a == b
}

fn wrap[U](a: U, b: U) -> Bool {
    same(a, b)
}

fn id(x: Int) -> Int { x }

fn main() -> Int {
    let ints = same(1, 1);
    let strings = wrap("a", "a");
    let points = wrap(Point { f: id }, Point { f: id });
    if ints || strings || points { 1 } else { 0 }
}
"#;
        // Only the `wrap(Point, Point)` call is rejected: `wrap` compares `U`
        // through `same`.
        assert_eq!(error_codes(src), vec!["E1291".to_string()]);
        let ok = src
            .replace(
                "    let points = wrap(Point { f: id }, Point { f: id });\n",
                "",
            )
            .replace(" || points", "");
        assert!(error_codes(&ok).is_empty(), "{:?}", error_codes(&ok));
    }

    #[test]
    fn entry_main_signature_is_validated() {
        for ok in [
            "fn main() -> Int { 0 }",
            "fn main() -> Bool { true }",
            "fn main() -> () { () }",
            "fn main() -> UInt8 { 0u8 }",
            "async fn main() -> Int { 0 }",
        ] {
            assert!(error_codes(ok).is_empty(), "{ok}: {:?}", error_codes(ok));
        }
        for bad in [
            "fn main(name: String) -> Int { 0 }",
            "fn main() -> String { \"x\" }",
            "fn main[T]() -> Int { 0 }",
        ] {
            assert_eq!(error_codes(bad), vec!["E1295".to_string()], "{bad}");
        }
        // Other functions named `main` in non-entry positions are not entry
        // points, but a single-file program's `main` always is.
        assert!(
            error_codes("fn helper(x: Int) -> String { \"x\" } fn main() -> Int { 0 }").is_empty()
        );
    }

    #[test]
    fn method_values_take_the_receiver_as_first_parameter() {
        let ok = r#"
struct C { n: Int }
trait Score[T] { fn score(self) -> Int; }
impl C {
    fn get(self) -> Int { self.n }
    fn scaled(&self, k: Int) -> Int { self.n * k }
}
impl Score[C] { fn score(self) -> Int { self.n * 10 } }
fn apply(f: Fn(C) -> Int, c: C) -> Int { f(c) }
fn main() -> Int {
    let g: Fn(C) -> Int = C::get;
    let s: Fn(C, Int) -> Int = C::scaled;
    apply(C::score, C { n: 1 }) + g(C { n: 2 }) + s(C { n: 3 }, 4)
}
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));

        // The receiver is the first parameter, so the types must line up.
        let wrong_arity =
            "struct C { n: Int } impl C { fn get(self) -> Int { self.n } } fn main() -> Int { let f: Fn() -> Int = C::get; 0 }";
        assert!(!error_codes(wrong_arity).is_empty());

        let mutable = "struct C { n: Int } impl C { fn bump(&mut self) -> Int { self.n = self.n + 1; self.n } }";
        let cases = [
            // Passed where an `Fn(C) -> Int` is expected.
            format!("{mutable} fn apply(f: Fn(C) -> Int, c: C) -> Int {{ f(c) }} fn main() -> Int {{ apply(C::bump, C {{ n: 0 }}) }}"),
            // Stored in a struct field.
            format!("{mutable} struct H {{ f: Fn(C) -> Int }} fn main() -> Int {{ let h = H {{ f: C::bump }}; 0 }}"),
            // A trait impl method with a `&mut self` receiver.
            "struct C { n: Int } trait T2[X] { fn go(&mut self) -> Int; } impl T2[C] { fn go(&mut self) -> Int { self.n } } fn main() -> Int { let f = C::go; 0 }".to_string(),
        ];
        for src in cases {
            let codes = error_codes(&src);
            assert!(
                codes.contains(&"E1303".to_string()),
                "{src}: expected E1303, got {codes:?}"
            );
        }

        // Direct calls of `&mut self` methods are unaffected.
        let direct = format!(
            "{mutable} fn main() -> Int {{ let mut c = C {{ n: 0 }}; c.bump(); C::bump(c) }}"
        );
        assert!(
            !error_codes(&direct).contains(&"E1303".to_string()),
            "{:?}",
            error_codes(&direct)
        );
    }

    #[test]
    fn place_assignment_targets_are_type_checked() {
        // The unit harness loads no std modules: declare `std.vec`'s `Vec`.
        let ok = r#"
struct Vec[T] { ptr: Int, len: Int, cap: Int }
struct Inner { b: Int }
struct Outer { a: Inner, pair: (Int, Bool) }
fn update(items: Vec[Outer]) -> Vec[Outer] {
    let mut v = items;
    v[0].a.b = 4;
    v
}
fn main() -> Int {
    let mut o = Outer { a: Inner { b: 1 }, pair: (2, false) };
    o.a.b = 3;
    o.pair.1 = true;
    0
}
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));

        let cases = [
            // Wrong value type for the place.
            ("struct P { x: Int } fn main() -> Int { let mut p = P { x: 1 }; p.x = true; 0 }", "E1269"),
            // Unknown field and out-of-range tuple element.
            ("struct P { x: Int } fn main() -> Int { let mut p = P { x: 1 }; p.y = 1; 0 }", "E1228"),
            ("fn main() -> Int { let mut t = (1, 2); t.2 = 1; 0 }", "E1228"),
            // Projecting a value without fields, or indexing a non-Vec.
            ("fn main() -> Int { let mut x = 1; x.y = 1; 0 }", "E1297"),
            ("struct P { x: Int } fn main() -> Int { let mut p = P { x: 1 }; p[0] = 1; 0 }", "E1297"),
            // Non-Int Vec index.
            ("fn set(items: Vec[Int]) -> Int { let mut v = items; v[true] = 1; 0 } fn main() -> Int { 0 }", "E1297"),
            // Immutable root.
            ("struct P { x: Int } fn main() -> Int { let p = P { x: 1 }; p.x = 2; 0 }", "E1266"),
            // A `Ref` only reads the value.
            ("struct P { x: Int } fn set(r: Ref[P]) -> Int { r.x = 5; 0 } fn main() -> Int { 0 }", "E1298"),
            // A borrowed root cannot be assigned through.
            ("struct P { x: Int } fn main() -> Int { let mut p = P { x: 1 }; let r = &p; p.x = 2; r.x }", "E1265"),
            // A moved root has no value to update.
            ("module std.fs; struct FileHandle { handle: Int } struct P { x: String, f: FileHandle } fn main() -> Int { let mut p = P { x: \"a\", f: FileHandle { handle: 0 } }; let q = p; p.x = \"b\"; 0 }", "E1277"),
            // Closures cannot update captured variables.
            ("struct P { x: Int } fn main() -> Int { let mut p = P { x: 1 }; let f = || -> Int { p.x = 2; 0 }; 0 }", "E1289"),
        ];
        for (src, code) in cases {
            let codes = error_codes(src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {codes:?}"
            );
        }
    }

    #[test]
    fn index_expressions_require_indexable_types_and_imports() {
        let cases = [
            ("fn main() -> Int { let x = 5; let y = x[0]; 0 }", "E1304"),
            // `Vec` operations come from std.vec.
            (
                "fn f(v: Vec[Int]) -> Int { v[0] } fn main() -> Int { 0 }",
                "E1304",
            ),
            ("fn main() -> Int { let v = [1, 2]; 0 }", "E1304"),
            // `Slice[T]` is not a type; use `Vec[T]`.
            (
                "fn f(s: Slice[Int]) -> Int { 0 } fn main() -> Int { 0 }",
                "E1228",
            ),
        ];
        for (src, code) in cases {
            let codes = error_codes(src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {codes:?}"
            );
        }
    }

    #[test]
    fn numeric_casts_and_conversion_methods_are_checked() {
        let ok = r#"
type Port = UInt16;
fn widen(a: Int8, b: UInt8, c: Int32, d: UInt32, p: Port, f: Float32) -> Float64 {
    let w1: Int16 = a as Int16;
    let w2: Int = c as Int;
    let w3: Int64 = d as Int64;
    let w4: UInt128 = d as UInt128;
    let w5: Int16 = b as Int16;
    let w6: Float32 = b as Float32;
    let w7: Int = p as Int;
    let n1: Option[UInt8] = c.checked_to_u8();
    let n2: Int8 = w2.saturating_to_i8();
    let n3: UInt16 = w4.wrapping_to_u16();
    let n4: Option[Int] = f.checked_to_int();
    let n5: UInt8 = f.saturating_to_u8();
    let n6: Float32 = w2.to_f32();
    let n7: Option[UInt8] = p.checked_to_u8();
    w1.to_f64() + (c as Float64) + (f as Float64) + d.to_f64()
}
fn main() -> Int { 0 }
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));
        let cases = [
            // Narrowing, sign changes and 64-bit integers to Float64 can change values.
            "fn f(x: Int) -> Int32 { x as Int32 }",
            "fn f(x: Int8) -> UInt8 { x as UInt8 }",
            "fn f(x: UInt64) -> Int { x as Int }",
            "fn f(x: Int64) -> Float64 { x as Float64 }",
            "fn f(x: Int32) -> Float32 { x as Float32 }",
            "fn f(x: Float64) -> Float32 { x as Float32 }",
            "fn f(x: Float64) -> Int { x as Int }",
            // `as` is for numeric types only.
            "fn f(x: Bool) -> Int { x as Int }",
            "fn f(x: Int) -> Bool { x as Bool }",
            "fn f(x: String) -> Int { x as Int }",
            // Methods that do not exist for these targets.
            "fn f(x: Int) -> Int { x.to_int() }",
            "fn f(x: Float64) -> Int { x.wrapping_to_int() }",
            "fn f(x: Int) -> Float64 { x.checked_to_f64() }",
            "fn f(x: Int) -> Float32 { x.saturating_to_f32() }",
        ];
        for case in cases {
            let src = format!("{case} fn main() -> Int {{ 0 }}");
            let codes = error_codes(&src);
            assert!(codes.contains(&"E1305".to_string()), "{case}: {codes:?}");
        }
        let codes =
            error_codes("fn f(x: Int) -> UInt8 { x.wrapping_to_u8(1) } fn main() -> Int { 0 }");
        assert!(codes.contains(&"E1213".to_string()), "{codes:?}");
        // Unknown suffixes are ordinary unknown methods.
        let codes =
            error_codes("fn f(x: Int) -> Int { x.saturating_to_bogus() } fn main() -> Int { 0 }");
        assert!(codes.contains(&"E1228".to_string()), "{codes:?}");
        // `checked_to_*` returns an Option.
        let codes =
            error_codes("fn f(x: Int) -> UInt8 { x.checked_to_u8() } fn main() -> Int { 0 }");
        assert!(
            !codes.is_empty(),
            "checked conversion must not type as UInt8"
        );
    }

    #[test]
    fn integer_arithmetic_methods_are_checked() {
        let ok = r#"
fn f(a: Int, b: UInt8, c: Int8, d: UInt128, e: USize) -> Int {
    let w1: Int = a.wrapping_add(1).wrapping_sub(a).wrapping_mul(3).wrapping_neg();
    let w2: UInt8 = b.wrapping_add(250).wrapping_neg();
    let c1: Option[Int] = a.checked_add(1);
    let c2: Option[UInt8] = b.checked_sub(b);
    let c3: Option[Int8] = c.checked_mul(c);
    let c4: Option[Int] = a.checked_div(0);
    let c5: Option[Int8] = c.checked_rem(-1);
    let c6: Option[UInt8] = b.checked_neg();
    let s1: Int8 = c.saturating_add(100).saturating_sub(c).saturating_mul(2).saturating_neg();
    let s2: UInt128 = d.saturating_mul(d);
    let s3: USize = e.saturating_sub(e);
    w1 + (w2 as Int) + (s1 as Int)
}
fn main() -> Int { 0 }
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));
        let cases = [
            (
                "fn f(x: Float64) -> Float64 { x.wrapping_add(1.0) }",
                "E1321",
            ),
            (
                "fn f(x: Float32) -> Float32 { x.saturating_neg() }",
                "E1321",
            ),
            ("fn f(x: Int) -> Int { x.wrapping_div(2) }", "E1321"),
            ("fn f(x: Int) -> Int { x.saturating_rem(2) }", "E1321"),
            ("fn f(x: UInt8) -> UInt8 { x.saturating_neg() }", "E1321"),
            (
                "fn f(x: UInt8, y: Int) -> UInt8 { x.wrapping_add(y) }",
                "E1321",
            ),
            (
                "fn f(x: Int, y: Int64) -> Int { x.saturating_mul(y) }",
                "E1321",
            ),
            ("fn f(x: Int) -> Int { x.wrapping_add(true) }", "E1321"),
            ("fn f(x: Int) -> Int { x.wrapping_add(1, 2) }", "E1213"),
            ("fn f(x: Int) -> Int { x.wrapping_neg(1) }", "E1213"),
            ("fn f(x: Int) -> Int { x.saturating_add() }", "E1213"),
            // `checked_*` returns an Option.
            ("fn f(x: Int) -> Int { x.checked_add(1) }", "E1202"),
            // Names outside the family are ordinary unknown methods.
            ("fn f(x: Int) -> Int { x.wrapping_pow(2) }", "E1228"),
        ];
        for (case, code) in cases {
            let src = format!("{case} fn main() -> Int {{ 0 }}");
            let codes = error_codes(&src);
            assert!(codes.contains(&code.to_string()), "{case}: {codes:?}");
            assert_eq!(codes.len(), 1, "{case} should not cascade: {codes:?}");
        }
    }

    #[test]
    fn constant_arithmetic_that_always_overflows_is_rejected() {
        let cases = [
            "fn f() -> UInt8 { 200 + 100 }",
            "fn f() -> UInt8 { 255u8 + 1 }",
            "fn f() -> UInt16 { 0u16 - 1 }",
            "fn f() -> Int8 { 64i8 * 2 }",
            "fn f() -> Int { 9223372036854775807 + 1 }",
            "fn f() -> Int { -9223372036854775807 - 2 }",
            "fn f() -> Int32 { 2147483647i32 * 2 }",
            "fn f() -> UInt64 { 0u64 - 1 }",
            "fn f() -> Int64 { (-9223372036854775807i64 - 1) / -1 }",
            "fn f() -> Int { (4611686018427387904 + 4611686018427387904) * 2 }",
        ];
        for case in cases {
            let src = format!("{case} fn main() -> Int {{ 0 }}");
            let codes = error_codes(&src);
            assert_eq!(codes, vec!["E1320".to_string()], "{case}");
        }
        let fits = [
            "fn f() -> UInt8 { 200 + 55 }",
            "fn f() -> Int8 { -64i8 * 2 }",
            "fn f() -> Int { 9223372036854775806 + 1 }",
            "fn f(x: UInt8) -> UInt8 { x + 255 }",
            // Constants are reported by the const evaluator (E1317) only.
            "const A: Int = 1; fn f() -> Int { A + 1 }",
        ];
        for case in fits {
            let src = format!("{case} fn main() -> Int {{ 0 }}");
            assert!(error_codes(&src).is_empty(), "{case}");
        }
        let codes = error_codes("const A: Int8 = 100 + 100; fn main() -> Int { 0 }");
        assert_eq!(codes, vec!["E1317".to_string()]);
    }

    #[test]
    fn constant_arithmetic_is_exact_at_the_128_and_64_bit_edges() {
        // Literals hold at most i64::MAX, so wide values are built from
        // products. UInt128 values above i128::MAX fit: its range is
        // 0..=2^128-1.
        let p96 = "(4294967296u128 * 4294967296u128 * 4294967296u128)";
        let u128_max = format!("({p96} * 4294967295u128 + ({p96} - 1))");
        let s96 = "(4294967296i128 * 4294967296i128 * 4294967296i128)";
        let i128_max = format!("({s96} * 2147483647i128 + ({s96} - 1))");
        let i128_min = "(-4294967296i128 * 4294967296i128 * 4294967296i128 * 2147483648i128)";
        let fits = [
            format!("fn f() -> UInt128 {{ {p96} * 4294967295u128 }}"),
            format!("fn f() -> UInt128 {{ {u128_max} }}"),
            format!("fn f() -> UInt128 {{ {u128_max} / 1 }}"),
            format!("fn f() -> UInt128 {{ {u128_max} - {p96} }}"),
            format!("fn f() -> Int128 {{ {i128_max} }}"),
            format!("fn f() -> Int128 {{ {i128_min} }}"),
            format!("fn f() -> Int128 {{ {i128_min} + 1 }}"),
            "fn f() -> UInt64 { 4294967295u64 * 4294967297u64 }".to_string(),
            "fn f() -> Int64 { -9223372036854775807i64 - 1 }".to_string(),
            "fn f() -> Int8 { -128i8 + 0 }".to_string(),
            "fn f() -> Int8 { -128i8 / 1 }".to_string(),
        ];
        for case in &fits {
            let src = format!("{case} fn main() -> Int {{ 0 }}");
            assert!(error_codes(&src).is_empty(), "{case}");
        }
        let overflows = [
            format!("fn f() -> UInt128 {{ {u128_max} + 1 }}"),
            format!("fn f() -> UInt128 {{ {p96} * 4294967296u128 }}"),
            "fn f() -> UInt128 { 0u128 - 1 }".to_string(),
            format!("fn f() -> Int128 {{ {i128_max} + 1 }}"),
            format!("fn f() -> Int128 {{ {i128_min} - 1 }}"),
            format!("fn f() -> Int128 {{ {i128_min} / -1 }}"),
            format!("fn f() -> Int128 {{ {s96} * 2147483648i128 }}"),
            "fn f() -> UInt64 { 4294967295u64 * 4294967297u64 + 1 }".to_string(),
            "fn f() -> UInt64 { 4294967296u64 * 4294967296u64 }".to_string(),
            "fn f() -> Int8 { -128i8 - 1 }".to_string(),
        ];
        for case in &overflows {
            let src = format!("{case} fn main() -> Int {{ 0 }}");
            assert_eq!(error_codes(&src), vec!["E1320".to_string()], "{case}");
        }
        let src =
            format!("fn f() -> UInt128 {{ {p96} * 4294967296u128 }} fn main() -> Int {{ 0 }}");
        let (program, _) = parse(&src, "test.aic");
        let ir = build(&program.expect("program"));
        let (res, _) = resolve(&ir, "test.aic");
        let message = check(&ir, &res, "test.aic")
            .diagnostics
            .iter()
            .find(|diag| diag.code == "E1320")
            .map(|diag| diag.message.clone())
            .expect("E1320");
        assert!(
            message.contains("range 0..=340282366920938463463374607431768211455"),
            "{message}"
        );
    }

    #[test]
    fn several_sub_patterns_for_a_single_payload_report_the_variant_arity_code() {
        let cases = [
            (
                "fn main() -> Int { match Some(1) { Some(x, y) => 0, _ => 1 } }",
                "E1238",
            ),
            (
                "fn f(r: Result[Int, Int]) -> Int { match r { Ok(x, y) => 0, _ => 1 } } fn main() -> Int { 0 }",
                "E1240",
            ),
            (
                "fn f(r: Result[Int, Int]) -> Int { match r { Err(x, y, z) => 0, _ => 1 } } fn main() -> Int { 0 }",
                "E1240",
            ),
            (
                "enum E { A(Int), B } fn f(e: E) -> Int { match e { A(x, y) => 0, _ => 1 } } fn main() -> Int { 0 }",
                "E1242",
            ),
            // An explicit tuple pattern against a non-tuple payload is a shape error.
            (
                "fn main() -> Int { match Some(1) { Some((x, y)) => 0, _ => 1 } }",
                "E1245",
            ),
        ];
        for (src, code) in cases {
            let codes = error_codes(src);
            assert!(
                codes.contains(&code.to_string()) && !codes.contains(&"E1245".to_string())
                    || code == "E1245" && codes == vec!["E1245".to_string()],
                "{src}: expected {code}, got {codes:?}"
            );
        }
        // A tuple payload still takes `V(a, b)`.
        for src in [
            "fn main() -> Int { match Some((1, 2)) { Some(x, y) => x + y, _ => 1 } }",
            "enum E { A(Int, Int), B } fn f(e: E) -> Int { match e { A(x, y) => x + y, B => 0 } } fn main() -> Int { 0 }",
        ] {
            assert!(error_codes(src).is_empty(), "{src}: {:?}", error_codes(src));
        }
    }

    #[test]
    fn multi_field_and_struct_like_variants_are_checked() {
        let ok = r#"
enum Shape { Rect(Int, Int), Move { x: Int, y: Int }, Empty }
fn f(s: Shape) -> Int {
    match s {
        Shape::Rect(w, h) => w * h,
        Move { x, y } => x + y,
        Empty => 0,
    }
}
fn main() -> Int {
    f(Shape::Rect(2, 3)) + f(Move { x: 1, y: 2 }) + f(Shape::Move { y: 4, x: 3 }) + f(Empty)
}
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));
        let shape = "enum Shape { Rect(Int, Int), Move { x: Int, y: Int }, Empty }";
        let cases = [
            // Wrong argument count for a multi-field variant.
            (format!("{shape} fn main() -> Int {{ let s = Shape::Rect(1); 0 }}"), "E1215"),
            (format!("{shape} fn main() -> Int {{ let s = Shape::Rect(1, 2, 3); 0 }}"), "E1215"),
            // Missing and unknown fields of a struct-like variant.
            (format!("{shape} fn main() -> Int {{ let s = Shape::Move {{ x: 1 }}; 0 }}"), "E1227"),
            (format!("{shape} fn main() -> Int {{ let s = Shape::Move {{ x: 1, y: 2, z: 3 }}; 0 }}"), "E1225"),
            // Exhaustiveness covers the new shapes.
            (format!("{shape} fn f(s: Shape) -> Int {{ match s {{ Move {{ x: 0, .. }} => 1, Shape::Rect(_, _) => 2, Empty => 3 }} }} fn main() -> Int {{ 0 }}"), "E1249"),
            // A struct pattern for another enum's variant.
            (format!("{shape} enum Other {{ Move {{ x: Int }} }} fn f(s: Shape) -> Int {{ match s {{ Other::Move {{ x }} => x, _ => 0 }} }} fn main() -> Int {{ 0 }}"), "E1245"),
        ];
        for (src, code) in cases {
            let codes = error_codes(&src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {codes:?}"
            );
        }
        // Diagnostics name the variant, not its payload struct.
        let (program, _) = parse(
            &format!("{shape} fn main() -> Int {{ let s = Shape::Move {{ x: 1 }}; 0 }}"),
            "test.aic",
        );
        let ir = build(&program.expect("program"));
        let (res, _) = resolve(&ir, "test.aic");
        let messages = check(&ir, &res, "test.aic")
            .diagnostics
            .into_iter()
            .map(|d| d.message)
            .collect::<Vec<_>>();
        assert!(
            messages.iter().any(|m| m.contains("'Shape::Move.y'")),
            "{messages:?}"
        );
    }

    #[test]
    fn question_mark_on_option_is_checked() {
        let ok = "fn f(a: Option[Int]) -> Option[Int] { let x = a?; Some(x + 1) } fn main() -> Int { 0 }";
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));
        let cases = [
            // `?` on Option needs an Option-returning function.
            ("fn f(a: Option[Int]) -> Result[Int, String] { let x = a?; Ok(x) } fn main() -> Int { 0 }", "E1261"),
            ("fn f(a: Option[Int]) -> Int { a? } fn main() -> Int { 0 }", "E1261"),
            // `?` on Result in an Option-returning function.
            ("fn f(a: Result[Int, String]) -> Option[Int] { let x = a?; Some(x) } fn main() -> Int { 0 }", "E1261"),
            // `?` on something else.
            ("fn f(a: Int) -> Option[Int] { let x = a?; Some(x) } fn main() -> Int { 0 }", "E1260"),
        ];
        for (src, code) in cases {
            let codes = error_codes(src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {codes:?}"
            );
        }
    }

    #[test]
    fn pattern_lets_are_checked() {
        let ok = r#"
struct P { x: Int, y: Int }
fn f(o: Option[Int], p: P) -> Int {
    let P { x, .. } = p;
    let Some(v) = o else { return x; };
    let mut total = 0;
    if let Some(w) = o { total = w; }
    let mut i = 0;
    while let Some(k) = o {
        if k > i { break; }
        i = i + 1;
    }
    v + total
}
fn main() -> Int { 0 }
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));
        let cases = [
            // The else block of `let ... else` must diverge.
            ("fn f(o: Option[Int]) -> Int { let Some(v) = o else { 0 }; v } fn main() -> Int { 0 }", "E1302"),
            // A struct pattern must match the value's type.
            ("struct P { x: Int } struct Q { x: Int } fn main() -> Int { let Q { x } = P { x: 1 }; x }", "E1245"),
            // `if let` that always matches.
            ("fn main() -> Int { if let n = 5 { n } else { 0 } }", "E1251"),
            // `if let` without `else` has type `()`.
            ("fn f(o: Option[Int]) -> Int { let r = if let Some(z) = o { z }; 0 } fn main() -> Int { 0 }", "E1220"),
            // Bindings from `if let` are scoped to the branch.
            ("fn f(o: Option[Int]) -> Int { if let Some(z) = o { z; } z } fn main() -> Int { 0 }", "E1208"),
        ];
        for (src, code) in cases {
            let codes = error_codes(src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {codes:?}"
            );
        }
    }

    #[test]
    fn bare_and_qualified_unit_variants_resolve() {
        let ok = r#"
enum Color { Red, Green, Blue(Int) }
enum Light { Red, Off }
fn pick(c: Color) -> Int {
    match c {
        Color::Red => 1,
        Green => 2,
        Color::Blue(n) => n,
    }
}
fn main() -> Int {
    let a: Color = Red;
    let b = Color::Green;
    let c = Color::Blue(3);
    let l = Light::Red;
    let n: Option[Int] = None;
    let m: Option[Int] = Option::None;
    let s = Option::Some(2);
    let r: Result[Int, Int] = Result::Ok(1);
    let legacy: Option[Int] = None();
    let Green = 5;
    pick(a) + pick(b) + pick(c) + Green
}
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));
        let cases = [
            // Ambiguous bare variant without a typed context.
            ("enum A { X } enum B { X } fn main() -> Int { let v = X; 0 }", "E2104"),
            // The qualifier must name an enum that has the variant.
            ("enum A { X } fn main() -> Int { let v = A::Y; 0 }", "E1208"),
            ("enum A { X(Int) } fn main() -> Int { let v = A::Y(1); 0 }", "E1244"),
            // A qualified pattern must name the scrutinee's enum.
            ("enum A { X } enum B { X } fn f(a: A) -> Int { match a { B::X => 1 } } fn main() -> Int { 0 }", "E1245"),
            // Payload variants are not values.
            ("enum A { X(Int) } fn main() -> Int { let v = A::X; 0 }", "E1208"),
        ];
        for (src, code) in cases {
            let codes = error_codes(src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {codes:?}"
            );
        }
    }

    #[test]
    fn block_expressions_and_if_without_else_are_typed() {
        let ok = r#"
fn main() -> Int {
    let x = { let a = 1; a + 1 };
    let mut y = 0;
    if x > 1 { y = x; }
    let z = match y { 2 => { let b = 20; b * 2 }, _ => 0 };
    let unit: () = { y = 1; };
    z + x
}
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));
        let cases = [
            // `if` without `else` has type `()`.
            ("fn main() -> Int { let v = if true { 1 }; 0 }", "E1220"),
            // A block's bindings end with the block.
            (
                "fn main() -> Int { let x = { let inner = 1; inner }; inner }",
                "E1208",
            ),
            // The block's value is its tail.
            ("fn main() -> Int { let s: String = { 1 }; 0 }", "E1204"),
        ];
        for (src, code) in cases {
            let codes = error_codes(src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {codes:?}"
            );
        }
    }

    #[test]
    fn compound_assignment_is_type_checked() {
        // The unit harness loads no std modules: declare `std.vec`'s `Vec`.
        let ok = r#"
struct Vec[T] { ptr: Int, len: Int, cap: Int }
struct P { x: Int, f: Float64, b: UInt8 }
fn bump(items: Vec[P]) -> Vec[P] {
    let mut v = items;
    v[0].x += 1;
    v[0].f *= 2.0;
    v
}
fn main() -> Int {
    let mut p = P { x: 1, f: 1.0, b: 1u8 };
    p.x -= 1;
    p.b += 2u8;
    let mut n = 3;
    n %= 2;
    n
}
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));
        let cases = [
            // Operands the binary operator rejects.
            ("fn main() -> Int { let mut s = \"a\"; s -= 1; 0 }", "E1230"),
            ("fn main() -> Int { let mut b = true; b += 1; 0 }", "E1230"),
            // The root must be mutable.
            ("fn main() -> Int { let n = 1; n += 1; n }", "E1266"),
            // ... and still hold a value.
            ("module std.fs; struct FileHandle { handle: Int } struct P { x: Int, f: FileHandle } fn main() -> Int { let mut p = P { x: 1, f: FileHandle { handle: 0 } }; let q = p; p.x += 1; 0 }", "E1277"),
        ];
        for (src, code) in cases {
            let codes = error_codes(src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {codes:?}"
            );
        }
    }

    #[test]
    fn mutable_self_receivers_are_checked() {
        let ok = r#"
struct C { n: Int }
impl C {
    fn bump(&mut self) -> Int { self.n = self.n + 1; self.n }
    fn twice(&mut self) -> Int { self.bump(); self.bump() }
}
fn make() -> C { C { n: 0 } }
fn main() -> Int {
    let mut c = C { n: 0 };
    c.bump();
    make().bump()
}
"#;
        assert!(error_codes(ok).is_empty(), "{:?}", error_codes(ok));

        let methods = "struct C { n: Int } impl C { fn bump(&mut self) -> Int { self.n = self.n + 1; self.n } fn peek(self) -> Int { self.n = 2; self.n } }";
        let cases = [
            // `self` is immutable outside `&mut self` methods.
            (format!("{methods} fn main() -> Int {{ 0 }}"), "E1266"),
            // The receiver of a `&mut self` call must be a mutable place.
            (format!("{methods} fn main() -> Int {{ let c = C {{ n: 0 }}; c.bump() }}"), "E1266"),
            // ... that is not borrowed during the call.
            (format!("{methods} fn main() -> Int {{ let mut c = C {{ n: 0 }}; let r = &c; c.bump() + r.n }}"), "E1263"),
            // A closure cannot update a captured receiver.
            (format!("{methods} fn main() -> Int {{ let mut c = C {{ n: 0 }}; let f = || -> Int {{ c.bump() }}; 0 }}"), "E1289"),
            // Async methods cannot take `&mut self`.
            ("struct C { n: Int } impl C { async fn later(&mut self) -> Int { 1 } } fn main() -> Int { 0 }".to_string(), "E1299"),
            // `&mut self` methods are not function values.
            (format!("{methods} fn main() -> Int {{ let f = C::bump; 0 }}"), "E1303"),
            // Traits with `&mut self` methods are not dyn-compatible.
            ("trait D { fn hit(&mut self) -> Int; } fn use_dyn(x: dyn D) -> Int { 0 } fn main() -> Int { 0 }".to_string(), "E1370"),
        ];
        for (src, code) in cases {
            let codes = error_codes(&src);
            assert!(
                codes.contains(&code.to_string()),
                "{src}: expected {code}, got {codes:?}"
            );
        }
    }

    #[test]
    fn trait_impl_receiver_mode_must_match() {
        let src = "struct C { n: Int } trait T2[X] { fn go(&mut self) -> Int; } impl T2[C] { fn go(self) -> Int { 1 } } fn main() -> Int { 0 }";
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "{d1:#?}");
        let ir = build(&program.expect("program"));
        let (_, diagnostics) = resolve(&ir, "test.aic");
        assert!(
            diagnostics.iter().any(|d| d.code == "E1108"
                && d.message
                    .contains("the trait declares a `&mut self` receiver")),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn uninferable_typed_holes_are_errors_and_resolved_holes_are_exported() {
        let unresolved = r#"
fn unused(x: _) -> Int { 0 }

fn main() -> Int { 0 }
"#;
        assert_eq!(error_codes(unresolved), vec!["E1296".to_string()]);

        let resolved = r#"
struct Counter { value: _ }

fn plus_one(x: _) -> _ { x + 1 }

fn main() -> Int {
    let c = Counter { value: 41 };
    plus_one(c.value)
}
"#;
        let (program, d1) = parse(resolved, "test.aic");
        assert!(d1.is_empty(), "{d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, _) = resolve(&ir, "test.aic");
        let out = check(&ir, &res, "test.aic");
        assert!(
            out.diagnostics
                .iter()
                .all(|d| !matches!(d.severity, Severity::Error)),
            "{:#?}",
            out.diagnostics
        );
        let holes = &out.hole_types;
        assert_eq!(holes.fn_params.values().collect::<Vec<_>>(), vec!["Int"]);
        assert_eq!(holes.fn_returns.values().collect::<Vec<_>>(), vec!["Int"]);
        assert_eq!(
            holes
                .struct_fields
                .get(&("Counter".to_string(), "value".to_string())),
            Some(&"Int".to_string())
        );
    }

    #[test]
    fn const_cycles_are_reported_once_per_cycle() {
        let msgs = error_messages(
            "const A: Int = B + 1;\nconst B: Int = C;\nconst C: Int = A;\nconst D: Int = A;\nfn main() -> Int { D }\n",
        );
        assert_eq!(
            msgs,
            vec!["E1316: cyclic const dependency: A -> B -> C -> A".to_string()]
        );
        let msgs = error_messages("const A: Int = A;\nfn main() -> Int { 0 }\n");
        assert_eq!(
            msgs,
            vec!["E1316: cyclic const dependency: A -> A".to_string()]
        );
        // A field default that refers into the cycle adds no second report.
        let codes = error_codes(
            "const A: Int = B;\nconst B: Int = A;\nstruct S { x: Int = A }\nfn main() -> Int { 0 }\n",
        );
        assert_eq!(codes, vec!["E1316".to_string()]);
    }

    #[test]
    fn const_evaluation_failures_are_reported() {
        let cases = [
            ("const A: Int = 1 / 0;", "divides by zero"),
            ("const Z: Int = 0;\nconst A: Int = 1 % Z;", "computes a modulo by zero"),
            ("const A: Int8 = 100 + 100;", "overflows 'Int8' (range -128..=127)"),
            ("const A: UInt8 = 3 - 4;", "overflows 'UInt8' (range 0..=255)"),
            (
                "const A: Int = 9223372036854775807 + 1;",
                "overflows 'Int' (range -9223372036854775808..=9223372036854775807)",
            ),
            ("const A: Int8 = -(-128i8);", "overflows 'Int8'"),
            ("const A: Int = 1 << 64;", "shifts a value of type 'Int' by 64 bits"),
            ("const A: Int32 = 1 << -1;", "shifts a value of type 'Int32' by -1 bits"),
            ("const A: Int8 = 2;\nconst B: Int8 = A * 100;", "overflows 'Int8'"),
            (
                "struct S { x: Int8 = 100 + 100 }",
                "default value for field 'S.x' cannot be evaluated at compile time: it overflows 'Int8'",
            ),
            ("struct S { x: Int = 1 / 0 }", "divides by zero"),
        ];
        for (decls, expected) in cases {
            let src = format!("{decls}\nfn main() -> Int {{ 0 }}\n");
            let msgs = error_messages(&src);
            assert_eq!(msgs.len(), 1, "{decls}: {msgs:#?}");
            assert!(
                msgs[0].starts_with("E1317: ") && msgs[0].contains(expected),
                "{decls}: {msgs:#?}"
            );
        }
    }

    #[test]
    fn const_values_in_range_of_sized_types_are_accepted() {
        let src = r#"
const A: Int8 = -128;
const B: Int8 = A + 127;
const C: UInt8 = 255;
const D: UInt64 = 9223372036854775807u64 * 2u64;
const E: UInt64 = D / 2u64;
const F: Int16 = 1 << 14;
const G: Int32 = -1 >> 1;
const H: UInt8 = ~0u8;
const S: String = "a" + "b";
const T: Bool = "a" < "b";
const U: Bool = S == "ab";
const MIN: Int = -9223372036854775807 - 1;
struct P { x: Int8 = 3, y: UInt16 = 65535, z: Bool = "q" != "r" }
fn main() -> Int { 0 }
"#;
        let msgs = error_messages(src);
        assert!(msgs.is_empty(), "{msgs:#?}");
    }

    #[test]
    fn const_with_type_errors_is_not_evaluated_again() {
        // E1288 for the mismatch. A const that refers to the broken one is
        // not evaluated, so neither reports an evaluator error.
        let codes =
            error_codes("const A: Int = \"x\";\nconst B: Int = A / 0;\nfn main() -> Int { 0 }\n");
        assert_eq!(codes, vec!["E1288".to_string()]);
        let codes =
            error_codes("const A: Int = \"x\";\nconst B: Int = A + 1;\nfn main() -> Int { 0 }\n");
        assert_eq!(codes, vec!["E1288".to_string()]);
    }

    #[test]
    fn cyclic_type_aliases_are_reported() {
        let msgs = error_messages(
            "type A = B;\ntype B = A;\nfn f(x: A) -> Int { 0 }\nfn main() -> Int { 0 }\n",
        );
        assert_eq!(
            msgs,
            vec![
                "E1318: type alias 'A' is cyclic: A -> B -> A".to_string(),
                "E1318: type alias 'B' is cyclic: B -> A -> B".to_string(),
            ]
        );
        let msgs = error_messages(
            "type A = Option[A];\nfn f(x: A) -> Int { 0 }\nfn main() -> Int { 0 }\n",
        );
        assert_eq!(
            msgs,
            vec!["E1318: type alias 'A' is cyclic: A -> A".to_string()]
        );
        let codes = error_codes("type A[T] = Option[A[T]];\nfn main() -> Int { 0 }\n");
        assert_eq!(codes, vec!["E1318".to_string()]);
        // A generic parameter named like an alias is not a reference to it.
        let codes = error_codes(
            "type T = Int;\ntype W[T] = Option[T];\ntype X = W[T];\nfn f(x: X) -> Int { 0 }\nfn main() -> Int { 0 }\n",
        );
        assert!(codes.is_empty(), "{codes:?}");
        // An alias that only reaches a cycle is not part of it.
        let msgs =
            error_messages("type A = B;\ntype B = C;\ntype C = B;\nfn main() -> Int { 0 }\n");
        assert!(msgs.iter().all(|m| !m.contains("'A'")), "{msgs:#?}");
        assert_eq!(msgs.len(), 2, "{msgs:#?}");
    }

    #[test]
    fn unary_minus_on_uint_alias_is_rejected() {
        let msgs = error_messages("fn main() -> Int { let x: UInt = 1; let y: UInt = -x; 0 }\n");
        assert_eq!(msgs.len(), 1, "{msgs:#?}");
        assert!(
            msgs[0].starts_with("E1222: unary '-' cannot be applied to unsigned"),
            "{msgs:#?}"
        );
        let codes = error_codes("fn main() -> Int { let x: USize = 1; let y = -x; 0 }\n");
        assert_eq!(codes, vec!["E1222".to_string()]);
    }

    #[test]
    fn intrinsic_declarations_need_a_backend_lowering() {
        let msgs = error_messages("intrinsic fn my_magic() -> Int;\nfn main() -> Int { 0 }\n");
        assert_eq!(
            msgs,
            vec![
                "E1315: intrinsic 'my_magic' has no runtime lowering in the code generator"
                    .to_string()
            ]
        );
        // A runtime binding with the expected signature, and a builtin lowering.
        let ok = r#"
intrinsic fn aic_path_is_abs_intrinsic(path: String) -> Bool effects { fs };
intrinsic fn aic_vec_push_intrinsic[T](v: Int, value: T) -> Int;
fn main() -> Int { 0 }
"#;
        let codes = error_codes(ok);
        assert!(!codes.contains(&"E1315".to_string()), "{codes:?}");
        // Intrinsic declarations carry no capabilities (E2121 forbids them).
        assert!(!codes.contains(&"E2009".to_string()), "{codes:?}");
    }

    #[test]
    fn intrinsic_signature_must_match_its_runtime_binding() {
        let binding = crate::codegen::intrinsic_binding_expectations()
            .iter()
            .find(|binding| {
                binding.signatures.len() == 1 && binding.signatures[0].params == ["String"]
            })
            .expect("a runtime binding that takes one String");
        let src = format!(
            "intrinsic fn {}(path: Int) -> {};\nfn main() -> Int {{ 0 }}\n",
            binding.intrinsic, binding.signatures[0].ret
        );
        let msgs = error_messages(&src);
        let e1315 = msgs
            .iter()
            .filter(|m| m.starts_with("E1315: "))
            .collect::<Vec<_>>();
        assert_eq!(e1315.len(), 1, "{msgs:#?}");
        assert!(
            e1315[0].contains("is declared as (Int)")
                && e1315[0].contains("but its runtime lowering expects (String)"),
            "{msgs:#?}"
        );
    }

    #[test]
    fn json_serde_type_arguments_must_be_serializable() {
        let prelude = r#"module std.jtest;
intrinsic fn aic_json_serde_encode_intrinsic[T](value: T) -> Int;
fn encode[T](value: T) -> Int { aic_json_serde_encode_intrinsic(value) }
fn wrap[U](value: U) -> Int { encode(value) }
struct Holder { f: Fn(Int) -> Int, n: Int }
struct Box1[A] { inner: A }
enum Either { L(Int), R(Fn() -> Int) }
"#;
        let bad = [
            ("encode(|x: Int| -> Int { x })", "found 'Fn[Int, Int]'"),
            (
                "encode(Holder { f: |x: Int| -> Int { x }, n: 1 })",
                "found 'Holder', which contains 'Fn[Int, Int]'",
            ),
            (
                "encode(Box1 { inner: |x: Int| -> Int { x } })",
                "which contains 'Fn[Int, Int]'",
            ),
            (
                "encode(Either::L(1))",
                "found 'Either', which contains 'Fn[Int]'",
            ),
            (
                "wrap(|x: Int| -> Int { x })",
                "'wrap' needs a JSON-serializable type for type parameter 'U'",
            ),
            ("encode((1, || -> Int { 1 }))", "which contains 'Fn[Int]'"),
        ];
        for (call, expected) in bad {
            let src = format!("{prelude}fn main() -> Int {{ {call} }}\n");
            let msgs = error_messages(&src);
            let e1319 = msgs
                .iter()
                .filter(|m| m.starts_with("E1319: "))
                .collect::<Vec<_>>();
            assert_eq!(e1319.len(), 1, "{call}: {msgs:#?}");
            assert!(e1319[0].contains(expected), "{call}: {msgs:#?}");
        }
        for call in [
            "encode(1)",
            "encode(Box1 { inner: 2 })",
            "wrap(\"s\")",
            "encode((1, true))",
        ] {
            let src = format!("{prelude}fn main() -> Int {{ {call} }}\n");
            let msgs = error_messages(&src);
            assert!(
                msgs.iter().all(|m| !m.starts_with("E1319")),
                "{call}: {msgs:#?}"
            );
        }
    }

    /// The checker records the full type of an `if` or `match` whose
    /// branches only agree once merged, so codegen can lower a branch such
    /// as `None` or `Err(e)` that has no type context of its own.
    #[test]
    fn branching_expression_types_are_recorded_for_codegen() {
        let src = r#"
fn f(r: Result[Int, String]) -> Result[String, String] {
    let x = match r { Err(e) => Err(e), Ok(v) => Ok(f"{v}") };
    x
}
fn g(c: Bool) -> Option[Int] {
    let y = if c { None } else { Some(1) };
    y
}
fn h[T](c: Bool, v: T) -> Option[T] {
    let y = if c { None } else { Some(v) };
    y
}
fn side(c: Bool) -> Int {
    let mut n = 0;
    if c { n = 1; } else { n = 2; };
    match c { true => (), false => () };
    n
}
"#;
        let (program, d1) = parse(src, "test.aic");
        assert!(d1.is_empty(), "parse diagnostics: {d1:#?}");
        let ir = build(&program.expect("program"));
        let (res, d2) = resolve(&ir, "test.aic");
        assert!(d2.is_empty(), "resolve diagnostics: {d2:#?}");
        let out = check(&ir, &res, "test.aic");
        assert!(
            !out.diagnostics
                .iter()
                .any(|d| matches!(d.severity, Severity::Error)),
            "{:#?}",
            out.diagnostics
        );
        let hinted: BTreeSet<&str> = out.expr_type_hints.values().map(String::as_str).collect();
        assert!(hinted.contains("Result[String, String]"), "{hinted:?}");
        assert!(hinted.contains("Option[Int]"), "{hinted:?}");
        assert!(hinted.contains("Option[T]"), "{hinted:?}");
        assert!(
            hinted
                .iter()
                .all(|ty| *ty != "()" && !ty.contains("<?>") && *ty != "!"),
            "unit, never and incomplete types must not be recorded: {hinted:?}"
        );
    }
}

#[cfg(test)]
mod total_function_tests {
    //! `panic` / `diverge` effects and `total fn` checks (VERIFY-T2, #487).

    use crate::diagnostics::{Diagnostic, Severity};
    use crate::{ir_builder::build, parser::parse, resolver::resolve};

    use super::check;

    fn errors(src: &str) -> Vec<Diagnostic> {
        let (program, parse_diags) = parse(src, "test.aic");
        assert!(
            parse_diags.is_empty(),
            "parse diagnostics: {parse_diags:#?}"
        );
        let ir = build(&program.expect("program"));
        let (resolution, resolve_diags) = resolve(&ir, "test.aic");
        assert!(
            resolve_diags.is_empty(),
            "resolve diagnostics: {resolve_diags:#?}"
        );
        check(&ir, &resolution, "test.aic")
            .diagnostics
            .into_iter()
            .filter(|d| matches!(d.severity, Severity::Error))
            .collect()
    }

    fn codes(src: &str) -> Vec<String> {
        errors(src).into_iter().map(|d| d.code).collect()
    }

    fn assert_clean(src: &str) {
        let found = errors(src);
        assert!(
            found.is_empty(),
            "expected no errors for:\n{src}\n{found:#?}"
        );
    }

    fn assert_codes(src: &str, expected: &[&str]) {
        assert_eq!(codes(src), expected, "{src}");
    }

    #[test]
    fn panic_effect_needs_no_capability() {
        assert_clean(
            "fn fail(x: Int) -> Int effects { panic } { x }\n\
             fn main() -> Int effects { panic } { fail(1) }",
        );
        // A caller without `panic` reports the missing effect, not a
        // missing capability.
        let found = codes(
            "fn fail(x: Int) -> Int effects { panic } { x }\n\
             fn main() -> Int { fail(1) }",
        );
        assert!(found.iter().all(|code| code == "E2001"), "{found:?}");
        assert!(!found.is_empty());
    }

    #[test]
    fn loop_that_never_exits_requires_diverge() {
        let found = errors("fn spin() -> Int { loop { () } }");
        assert!(found.iter().all(|d| d.code == "E2001"), "{found:#?}");
        assert!(
            found
                .iter()
                .any(|d| d.message.contains("this `loop` never exits")),
            "{found:#?}"
        );
        assert!(found
            .iter()
            .any(|d| d.message.contains("uses undeclared effects: diverge")));
        assert_clean("fn spin() -> Int effects { diverge } { loop { () } }");
        assert_codes(
            "fn spin() -> Int { while true { () }; 0 }",
            &["E2001", "E2001"],
        );
        // Loops that can be left need no effect.
        assert_clean(
            "fn f() -> Int { let mut i = 0; loop { i = i + 1; if i > 3 { break i } else { () } } }",
        );
        assert_clean("fn f() -> Int { loop { return 1; } }");
        // Callers inherit `diverge` like any other effect.
        assert_codes(
            "fn spin() -> Int effects { diverge } { loop { () } }\n\
             fn main() -> Int { spin() }",
            &["E2001", "E2001"],
        );
    }

    #[test]
    fn total_functions_that_always_return_are_accepted() {
        assert_clean(
            "total fn clamp(x: Int, lo: Int, hi: Int) -> Int {\n\
                 if x < lo { lo } else if x > hi { hi } else { x }\n\
             }\n\
             total fn sum_to(n: Int) -> Int requires n >= 0 && n <= 1000 {\n\
                 let mut total = 0;\n\
                 for i in 0..=n { total = total.saturating_add(i); };\n\
                 total.saturating_add(n * 2)\n\
             }\n\
             total fn widen(b: UInt8) -> Int { (b as Int) + 1 }\n\
             total fn halves(a: Int, b: Int) -> Int { a / 2 + b / 2 }\n\
             total fn safe_div(a: Int, b: Int) -> Int requires b > 0 { a / b }\n\
             total fn uses(x: Int) -> Int { clamp(x, 0, 10).wrapping_mul(3) }\n\
             fn main() -> Int { uses(sum_to(4)) }",
        );
    }

    #[test]
    fn range_for_loops_terminate_but_other_loops_do_not() {
        assert_clean("total fn f(n: Int) -> Int { let mut s = 0; for i in 0..10 { s = s.saturating_add(i); }; s }");
        // Char and fixed-width counters step with `$for_range_step` too.
        assert_clean(
            "total fn f() -> Int { for c in 'a'..='z' { () }; for b in 0u8..=255u8 { () }; 0 }",
        );
        assert_codes(
            "total fn f(n: Int) -> Int { let mut i = 0; while i < n { i = i.saturating_add(1); }; i }",
            &["E2014"],
        );
        assert_codes("total fn f() -> Int { loop { break 1 } }", &["E2014"]);
        assert_codes(
            "total fn f() -> Int { let mut s = 0; for i in 0..10 { aic_for_range_cur_0 = 0; }; s }",
            &["E2014"],
        );
    }

    #[test]
    fn total_function_recursion_needs_a_measure() {
        let found =
            errors("total fn f(n: Int) -> Int { if n <= 0 { 0 } else { f(n.saturating_sub(1)) } }");
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(found[0].code, "E2014");
        assert!(found[0].message.contains("calls itself"), "{found:#?}");

        let found = errors(
            "total fn ping(n: Int) -> Int { if n <= 0 { 0 } else { pong(n.saturating_sub(1)) } }\n\
             total fn pong(n: Int) -> Int { if n <= 0 { 1 } else { ping(n.saturating_sub(1)) } }",
        );
        assert_eq!(
            found.iter().map(|d| d.code.as_str()).collect::<Vec<_>>(),
            vec!["E2014", "E2014"]
        );
        assert!(
            found[0].message.contains("ping -> pong -> ping"),
            "{found:#?}"
        );
    }

    #[test]
    fn total_functions_reject_panicking_and_unknown_callees() {
        // A callee with `panic`: only E2012, not a missing-effect error.
        // A change of a part checks the invariants around it again.
        let part = "struct Part { n: Int }\n\
             impl Part { total fn put(&mut self, n: Int) -> () { self.n = n; } }\n\
             struct Whole { part: Part, l: Int } invariant part.n > 0\n";
        for body in [
            "let mut w = v; w.l = 1;",
            "let mut w = v; w.part.n = 1;",
            "let mut w = v; w.part.put(1);",
            "let mut w = v; Part::put(w.part, 1);",
        ] {
            assert_codes(
                &format!("{part}total fn f(v: Whole) -> () {{ {body} }}"),
                &["E2015"],
            );
        }
        assert_clean(&format!(
            "{part}total fn f(v: Whole) -> Int {{ let mut p = v.part; p.put(1); p.n = 2; p.n }}"
        ));
        assert_codes(
            "fn fail(x: Int) -> Int effects { panic } { x }\n\
             total fn f(x: Int) -> Int { fail(x) }",
            &["E2012"],
        );
        assert_codes("total fn f() -> Int effects { panic } { 0 }", &["E2012"]);
        assert_codes("total fn f() -> Int effects { diverge } { 0 }", &["E2012"]);
        assert_codes(
            "fn g(x: Int) -> Int { x }\n total fn f(x: Int) -> Int { g(x) }",
            &["E2013"],
        );
        assert_codes("total fn f(g: Fn(Int) -> Int) -> Int { g(1) }", &["E2013"]);
        // Constructors and closure definitions are fine; only calling a
        // closure is rejected.
        assert_clean(
            "enum Shape { Dot, Line(Int) }\n\
             struct P { x: Int }\n\
             total fn f(x: Int) -> Shape { let g = |y: Int| -> Int { y + 1 }; if x > 0 { Line(x) } else { Dot } }\n\
             total fn p(x: Int) -> P { P { x: x } }",
        );
    }

    #[test]
    fn total_functions_reject_operations_that_can_trap() {
        assert_codes("total fn f(a: Int, b: Int) -> Int { a + b }", &["E2015"]);
        assert_codes("total fn f(a: Int, b: Int) -> Int { a * b }", &["E2015"]);
        assert_codes("total fn f(a: Int) -> Int { -a }", &["E2015"]);
        assert_codes("total fn f(a: Int, b: Int) -> Int { a / b }", &["E2015"]);
        assert_codes("total fn f(a: Int, b: Int) -> Int { a % b }", &["E2015"]);
        // `b != 0` rules out zero but not `MIN / -1`.
        let found = errors("total fn f(a: Int, b: Int) -> Int requires b != 0 { a / b }");
        assert_eq!(found.len(), 1, "{found:#?}");
        assert!(found[0].message.contains("minimum value"), "{found:#?}");
        // Unsigned division only needs a non-zero divisor.
        assert_clean("total fn f(a: UInt, b: UInt) -> UInt requires b > 0 { a / b }");
        assert_codes(
            "total fn f(x: Int) -> Int { let mut y = x; y += 1; y }",
            &["E2015"],
        );
        // A mutable binding has its type's full range, so `y -= 1` is unproven
        // even after a bounded initializer.
        assert_codes(
            "total fn f(x: Int8) -> Int { let mut y = x as Int; y -= 1; y }",
            &["E2015"],
        );
        assert_codes(
            "total fn f(x: Int) -> Int ensures result > x { x.saturating_add(1) }",
            &["E2015"],
        );
        assert_codes(
            "struct Pos { v: Int } invariant v >= 0\n\
             total fn f(x: Int) -> Pos { Pos { v: x } }",
            &["E2015"],
        );
        assert_codes(
            "total fn g(x: Int) -> Int requires x > 3 { x }\n\
             total fn f(x: Int) -> Int { g(x) }",
            &["E2015"],
        );
        // Arithmetic in a closure body is not part of the total function.
        assert_clean("total fn f(x: Int) -> Int { let g = |y: Int| -> Int { y + 1 }; x }");
    }

    #[test]
    fn non_total_functions_keep_their_behavior() {
        assert_clean(
            "fn f(a: Int, b: Int) -> Int { let mut i = 0; while i < 3 { i = i + 1; }; a + b + i }\n\
             fn g(n: Int) -> Int { if n <= 0 { 0 } else { g(n - 1) } }",
        );
    }
}

/// Machine-applicable fixes for missing imports and non-exhaustive matches
/// (DIAG-T2, #465): applying them yields code that checks.
#[cfg(test)]
mod fix_tests {
    use crate::diag_fixes::{apply_text_edits, collect_safe_fix_plan};
    use crate::diagnostics::{Diagnostic, Severity};
    use crate::driver::run_frontend;

    /// Diagnostics for `src`, checked from a temporary file so that fixes
    /// can read the source text.
    fn diagnostics_for(src: &str) -> Vec<Diagnostic> {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("main.aic");
        std::fs::write(&path, src).expect("write source");
        let out = run_frontend(&path).expect("frontend");
        // Spans name the temporary file; the tests compare by offset.
        out.diagnostics
    }

    fn error_codes(diagnostics: &[Diagnostic]) -> Vec<String> {
        diagnostics
            .iter()
            .filter(|d| matches!(d.severity, Severity::Error))
            .map(|d| d.code.clone())
            .collect()
    }

    /// Applies every safe fix to `src` in one pass and checks the result.
    /// Returns the fixed source.
    fn fix_and_recheck(src: &str) -> String {
        let diagnostics = diagnostics_for(src);
        assert!(
            !error_codes(&diagnostics).is_empty(),
            "expected errors before fixing"
        );
        let plan = collect_safe_fix_plan(&diagnostics);
        assert!(plan.conflicts.is_empty(), "conflicts={:#?}", plan.conflicts);
        let fixed = apply_text_edits(src, &plan.applied_edits).expect("apply edits");
        let after = diagnostics_for(&fixed);
        assert!(
            error_codes(&after).is_empty(),
            "fixed source still has errors:\n{fixed}\n{after:#?}"
        );
        fixed
    }

    #[test]
    fn match_fix_adds_unreachable_arms_and_declares_panic_on_callers() {
        let src = r#"module app.main;
enum Color { Red, Green, Blue }
fn pick(r: Result[Int, Int]) -> Int {
    match r {
        Ok(v) => v
    }
}
fn shade(c: Option[Color]) -> Int effects { io } capabilities { io } {
    match c {
        Some(Red) => 1,
        None => 0,
    }
}
fn middle(r: Result[Int, Int]) -> Int {
    pick(r)
}
fn main() -> Int {
    middle(Ok(1))
}
"#;
        let fixed = fix_and_recheck(src);
        assert!(
            fixed.contains(
                "        Ok(v) => v,\n        Err(_) => unreachable(\"unhandled pattern: Err(_)\"),\n    }"
            ),
            "{fixed}"
        );
        assert!(
            fixed.contains("Some(Blue) => unreachable(\"unhandled pattern: Some(Blue)\"),"),
            "{fixed}"
        );
        assert!(
            fixed.contains("fn pick(r: Result[Int, Int]) -> Int effects { panic } {"),
            "{fixed}"
        );
        // The existing clause gains `panic`; callers up to `main` declare it.
        assert!(
            fixed.contains("effects { io, panic } capabilities { io }"),
            "{fixed}"
        );
        assert!(
            fixed.contains("fn middle(r: Result[Int, Int]) -> Int effects { panic } {"),
            "{fixed}"
        );
        assert!(
            fixed.contains("fn main() -> Int effects { panic } {"),
            "{fixed}"
        );
    }

    #[test]
    fn match_fix_keeps_one_line_matches_on_one_line_and_respects_comments() {
        let src = r#"module app.main;
fn one_line(b: Bool) -> Int effects { panic } { match b { true => 1 } }
fn commented(x: Int) -> Int effects { panic } {
    match x {
        0 => 1 // only zero so far
    }
}
fn main() -> Int effects { panic } { one_line(true) + commented(0) }
"#;
        let fixed = fix_and_recheck(src);
        assert!(
            fixed.contains(
                "match b { true => 1, false => unreachable(\"unhandled pattern: false\") }"
            ),
            "{fixed}"
        );
        assert!(
            fixed.contains("        0 => 1, // only zero so far\n        ..=-1 => unreachable("),
            "{fixed}"
        );
        assert!(
            fixed.contains("        1.. => unreachable(\"unhandled pattern: 1..\"),"),
            "{fixed}"
        );
    }

    #[test]
    fn match_fix_merges_with_the_effect_fix_for_other_undeclared_effects() {
        // `report` uses `io` without declaring it (E2001 with its own fix)
        // and has a non-exhaustive match: both fixes write one clause.
        let src = r#"module app.main;
import std.io;
fn report(x: Option[Int]) -> Int capabilities { io } {
    print_int(1);
    match x {
        Some(v) => v,
    }
}
fn main() -> Int effects { io } capabilities { io } {
    report(Some(2))
}
"#;
        let fixed = fix_and_recheck(src);
        assert!(
            fixed.contains("-> Int effects { io, panic } capabilities { io } {"),
            "{fixed}"
        );
        assert!(
            fixed.contains("fn main() -> Int effects { io, panic } capabilities { io } {"),
            "{fixed}"
        );
    }

    #[test]
    fn effect_fix_is_not_swallowed_by_a_comment_after_the_signature() {
        let src = "module app.main;\nfn f(x: Option[Int]) -> Int // pick one\n{\n    match x {\n        Some(v) => v,\n    }\n}\nfn main() -> Int effects { panic } { f(Some(1)) }\n";
        let fixed = fix_and_recheck(src);
        assert!(
            fixed.contains("-> Int // pick one\n effects { panic }{"),
            "{fixed}"
        );
    }

    #[test]
    fn match_fix_is_not_offered_in_total_functions() {
        let src = r#"module app.main;
enum Color { Red, Green }
total fn f(c: Color) -> Int {
    match c {
        Red => 1,
    }
}
fn main() -> Int { f(Red) }
"#;
        let diagnostics = diagnostics_for(src);
        let diag = diagnostics
            .iter()
            .find(|d| d.code == "E1249")
            .expect("E1249");
        assert!(
            diag.suggested_fixes.is_empty(),
            "{:#?}",
            diag.suggested_fixes
        );
    }

    #[test]
    fn missing_import_diagnostics_have_import_fixes() {
        let src = r#"module app.main;
fn keep(items: Vec[Int]) -> Vec[Int] { items }
fn first() -> Int {
    let v = [1, 2];
    v[0]
}
fn main() -> Int effects { io } capabilities { io } {
    print_int(len("abc") + first());
    0
}
"#;
        let diagnostics = diagnostics_for(src);
        for code in ["E1313", "E1304", "E1300", "E1301"] {
            let diag = diagnostics
                .iter()
                .find(|d| d.code == code)
                .unwrap_or_else(|| panic!("missing {code}: {diagnostics:#?}"));
            assert!(
                diag.suggested_fixes.iter().any(|fix| {
                    fix.start.is_some()
                        && fix
                            .replacement
                            .as_deref()
                            .is_some_and(|text| text.starts_with("import std."))
                }),
                "{code} has no import fix: {:#?}",
                diag.suggested_fixes
            );
        }
        let fixed = fix_and_recheck(src);
        assert!(
            fixed.starts_with(
                "module app.main;\nimport std.io;\nimport std.string;\nimport std.vec;\n"
            ),
            "{fixed}"
        );
    }

    #[test]
    fn unreachable_builtin_diverges_and_needs_the_panic_effect() {
        let ok = r#"module app.main;
fn half(x: Int) -> Int effects { panic } {
    if x % 2 == 0 { x / 2 } else { unreachable("odd input") }
}
fn main() -> Int effects { panic } { half(4) }
"#;
        assert!(error_codes(&diagnostics_for(ok)).is_empty());

        let undeclared = r#"module app.main;
fn half(x: Int) -> Int {
    if x % 2 == 0 { x / 2 } else { unreachable("odd input") }
}
fn main() -> Int { 0 }
"#;
        assert!(
            error_codes(&diagnostics_for(undeclared)).contains(&"E2001".to_string()),
            "{:#?}",
            diagnostics_for(undeclared)
        );

        let total = r#"module app.main;
total fn half(x: Int) -> Int {
    if x % 2 == 0 { x / 2 } else { unreachable("odd input") }
}
fn main() -> Int { 0 }
"#;
        assert!(
            error_codes(&diagnostics_for(total)).contains(&"E2012".to_string()),
            "{:#?}",
            diagnostics_for(total)
        );

        let wrong_arg = r#"module app.main;
fn f() -> Int effects { panic } { unreachable(1) }
fn main() -> Int { 0 }
"#;
        assert!(
            !error_codes(&diagnostics_for(wrong_arg)).is_empty(),
            "a non-String message must be rejected"
        );
    }
}

#[cfg(test)]
mod type_argument_width_tests {
    //! Type arguments are invariant in their integer width (PARITY-T7,
    //! #508): a narrower integer value widens where `Int` is expected, but a
    //! `Wrap[UInt8]` is not a `Wrap[Int]`, because code generation has no
    //! conversion for the container.

    use crate::diagnostics::{Diagnostic, Severity};
    use crate::{ir_builder::build, parser::parse, resolver::resolve};

    use super::check;

    const PRELUDE: &str = "struct Wrap[T] { value: T }\n\
         enum Slot[T] { Full(T), Empty }\n\
         struct Holder { inner: Wrap[Int] }\n";

    fn errors(body: &str) -> Vec<Diagnostic> {
        let src = format!("{PRELUDE}{body}");
        let (program, parse_diags) = parse(&src, "test.aic");
        assert!(
            parse_diags.is_empty(),
            "parse diagnostics: {parse_diags:#?}"
        );
        let ir = build(&program.expect("program"));
        let (resolution, resolve_diags) = resolve(&ir, "test.aic");
        assert!(
            resolve_diags.is_empty(),
            "resolve diagnostics: {resolve_diags:#?}"
        );
        check(&ir, &resolution, "test.aic")
            .diagnostics
            .into_iter()
            .filter(|d| matches!(d.severity, Severity::Error))
            .collect()
    }

    fn assert_codes(body: &str, expected: &[&str]) {
        let found = errors(body);
        let codes = found.iter().map(|d| d.code.as_str()).collect::<Vec<_>>();
        assert_eq!(codes, expected, "{body}\n{found:#?}");
    }

    fn assert_clean(body: &str) {
        let found = errors(body);
        assert!(
            found.is_empty(),
            "expected no errors for:\n{body}\n{found:#?}"
        );
    }

    #[test]
    fn let_annotation_rejects_narrower_type_argument() {
        assert_codes(
            "fn main() -> Int {\n    let a: Wrap[UInt8] = Wrap { value: 1u8 };\n    let b: Wrap[Int] = a;\n    0\n}\n",
            &["E1204"],
        );
        assert_codes(
            "fn main() -> Int {\n    let a: Option[UInt8] = Some(1u8);\n    let b: Option[Int] = a;\n    0\n}\n",
            &["E1204"],
        );
        // Same width, other name: `Int64` and `Int` lower to distinct types.
        assert_codes(
            "fn main() -> Int {\n    let a: Option[Int64] = Some(1i64);\n    let b: Option[Int] = a;\n    0\n}\n",
            &["E1204"],
        );
    }

    #[test]
    fn call_argument_rejects_narrower_type_argument() {
        assert_codes(
            "fn take(w: Wrap[Int]) -> Int { w.value }\nfn main() -> Int {\n    let a: Wrap[UInt8] = Wrap { value: 1u8 };\n    take(a)\n}\n",
            &["E1214"],
        );
        // Generic inference: `T` is bound to `Int` by the first argument.
        assert_codes(
            "fn both[T](a: Wrap[T], b: Wrap[T]) -> Int { 0 }\nfn main() -> Int {\n    let a: Wrap[Int] = Wrap { value: 1 };\n    let b: Wrap[UInt8] = Wrap { value: 1u8 };\n    both(a, b)\n}\n",
            &["E1214"],
        );
    }

    #[test]
    fn return_value_rejects_narrower_type_argument() {
        assert_codes(
            "fn conv(a: Wrap[UInt8]) -> Wrap[Int] { a }\nfn main() -> Int { 0 }\n",
            &["E1202"],
        );
        assert_codes(
            "fn conv(a: Result[Int, UInt8]) -> Result[Int, Int] { a }\nfn main() -> Int { 0 }\n",
            &["E1202"],
        );
    }

    #[test]
    fn struct_field_rejects_narrower_type_argument() {
        assert_codes(
            "fn main() -> Int {\n    let a: Wrap[UInt8] = Wrap { value: 1u8 };\n    let h = Holder { inner: a };\n    0\n}\n",
            &["E1226"],
        );
    }

    #[test]
    fn assignment_and_closure_return_reject_narrower_type_argument() {
        assert_codes(
            "fn main() -> Int {\n    let a: Wrap[UInt8] = Wrap { value: 1u8 };\n    let mut b: Wrap[Int] = Wrap { value: 0 };\n    b = a;\n    0\n}\n",
            &["E1269"],
        );
        assert_codes(
            "fn main() -> Int {\n    let a: Wrap[UInt8] = Wrap { value: 1u8 };\n    let f = || -> Wrap[Int] { a };\n    0\n}\n",
            &["E1281"],
        );
    }

    #[test]
    fn nested_tuple_and_function_type_arguments_are_invariant() {
        assert_codes(
            "fn take(o: Option[Wrap[Int]]) -> Int { 0 }\nfn main() -> Int {\n    let a: Option[Wrap[UInt8]] = None;\n    take(a)\n}\n",
            &["E1214"],
        );
        assert_codes(
            "fn take(t: (Int, Int)) -> Int { t.0 }\nfn main() -> Int {\n    let t: (UInt8, Int) = (1u8, 2);\n    take(t)\n}\n",
            &["E1214"],
        );
        assert_codes(
            "fn apply(f: Fn(Int) -> Int) -> Int { f(1) }\nfn main() -> Int {\n    let g = |x: UInt8| -> Int { x as Int };\n    apply(g)\n}\n",
            &["E1214"],
        );
        assert_codes(
            "fn take(s: Slot[Int]) -> Int { 0 }\nfn main() -> Int {\n    let s: Slot[UInt8] = Full(1u8);\n    take(s)\n}\n",
            &["E1214"],
        );
    }

    #[test]
    fn mismatch_help_names_the_invariant_type_argument() {
        let found = errors(
            "fn take(o: Option[Wrap[Int]]) -> Int { 0 }\nfn main() -> Int {\n    let a: Option[Wrap[UInt8]] = None;\n    take(a)\n}\n",
        );
        let help = found
            .iter()
            .flat_map(|d| d.help.iter())
            .find(|help| help.starts_with("type arguments are invariant"))
            .unwrap_or_else(|| panic!("no invariance help: {found:#?}"));
        assert!(help.contains("a 'UInt8' value widens to 'Int'"), "{help}");
        // A mismatch that is not about integer width gets no such help.
        let found = errors(
            "fn take(o: Option[Int]) -> Int { 0 }\nfn main() -> Int {\n    let a: Option[Bool] = None;\n    take(a)\n}\n",
        );
        assert!(
            found
                .iter()
                .flat_map(|d| d.help.iter())
                .all(|help| !help.starts_with("type arguments are invariant")),
            "{found:#?}"
        );
    }

    #[test]
    fn scalar_values_still_widen() {
        assert_clean(
            "fn take(x: Int) -> Int { x }\nfn get(a: UInt8) -> Int { a }\nfn main() -> Int {\n    let a: UInt8 = 7;\n    let b: Int = a;\n    let mut c: Int = 0;\n    c = a;\n    let h = Wrap { value: 1 };\n    let p: Wrap[Int] = Wrap { value: a };\n    take(a) + get(a) + b + c + h.value + p.value\n}\n",
        );
    }

    #[test]
    fn constructor_payloads_widen_into_the_expected_type_argument() {
        assert_clean(
            "fn get(a: UInt8) -> Option[Int] { Some(a) }\nfn res(a: UInt8, e: Int8) -> Result[Int, Int] { if a > 1u8 { Ok(a) } else { Err(e) } }\nfn main() -> Int {\n    let a: UInt8 = 7;\n    let o: Option[Int] = Some(a);\n    let s: Slot[Int] = Full(a);\n    let small: Option[UInt8] = Some(7);\n    0\n}\n",
        );
        // Without a context the payload keeps its own type.
        assert_codes(
            "fn take(o: Option[Int]) -> Int { 0 }\nfn main() -> Int {\n    let a: UInt8 = 7;\n    let o = Some(a);\n    take(o)\n}\n",
            &["E1214"],
        );
        // A payload that does not widen into the context is still rejected.
        assert_codes(
            "fn main() -> Int {\n    let a: Int = 7;\n    let o: Option[UInt8] = Some(a);\n    0\n}\n",
            &["E1204"],
        );
    }

    #[test]
    fn generic_value_parameters_widen_into_the_first_binding() {
        // `T` is bound by the first argument; a later narrower value widens.
        assert_clean(
            "fn pick[T](a: T, b: T) -> T { b }\nfn main() -> Int {\n    let a: Int = 1;\n    let b: UInt8 = 2;\n    pick(a, b)\n}\n",
        );
        // A wider value after a narrow binding does not fit.
        assert_codes(
            "fn pick[T](a: T, b: T) -> T { b }\nfn main() -> Int {\n    let a: UInt8 = 1;\n    let b: Int = 2;\n    pick(a, b) as Int\n}\n",
            &["E1214"],
        );
        // Equal kinds under two names (`UInt` is `USize`) are the same type.
        assert_clean(
            "fn take(w: Wrap[USize]) -> Int { 0 }\nfn main() -> Int {\n    let a: Wrap[UInt] = Wrap { value: 1 };\n    take(a)\n}\n",
        );
    }
}

#[cfg(test)]
mod non_generic_type_argument_tests {
    //! Type arguments on a type that takes none (PARITY-T10, #511):
    //! `Int[Bool]` passed `aic check` and failed `aic build` with E5019. It
    //! is now E1250 wherever a type is written.

    use crate::diagnostics::{Diagnostic, Severity};
    use crate::{ir_builder::build, parser::parse, resolver::resolve};

    use super::check;

    fn errors(src: &str) -> Vec<Diagnostic> {
        let (program, parse_diags) = parse(src, "test.aic");
        assert!(
            parse_diags.is_empty(),
            "parse diagnostics: {parse_diags:#?}"
        );
        let ir = build(&program.expect("program"));
        let (resolution, resolve_diags) = resolve(&ir, "test.aic");
        assert!(
            resolve_diags.is_empty(),
            "resolve diagnostics: {resolve_diags:#?}"
        );
        check(&ir, &resolution, "test.aic")
            .diagnostics
            .into_iter()
            .filter(|d| matches!(d.severity, Severity::Error))
            .collect()
    }

    fn codes(src: &str) -> Vec<String> {
        errors(src).into_iter().map(|d| d.code).collect()
    }

    fn assert_e1250_only(src: &str) {
        assert_eq!(codes(src), vec!["E1250"], "{src}\n{:#?}", errors(src));
    }

    const PRIMITIVES: [&str; 19] = [
        "Int", "Int8", "Int16", "Int32", "Int64", "Int128", "UInt8", "UInt16", "UInt32", "UInt64",
        "UInt128", "ISize", "USize", "UInt", "Float32", "Float64", "Float", "Bool", "Char",
    ];

    fn assert_e1250_twice(src: &str) {
        assert_eq!(
            codes(src),
            vec!["E1250", "E1250"],
            "{src}\n{:#?}",
            errors(src)
        );
    }

    #[test]
    fn every_primitive_rejects_type_arguments_in_parameters_and_returns() {
        for primitive in PRIMITIVES.iter().chain(["String"].iter()) {
            assert_e1250_only(&format!(
                "fn f(x: {primitive}[Bool]) -> Int {{ 0 }}\nfn main() -> Int {{ 0 }}\n"
            ));
            // The parameter and the return type are both reported; the body
            // has the declared type, so nothing else is.
            assert_e1250_twice(&format!(
                "fn f(x: {primitive}[Int]) -> {primitive}[Int] {{ x }}\nfn main() -> Int {{ 0 }}\n"
            ));
        }
    }

    #[test]
    fn every_primitive_rejects_type_arguments_in_fields_lets_and_aliases() {
        for primitive in PRIMITIVES.iter().chain(["String"].iter()) {
            assert_e1250_only(&format!(
                "struct S {{ v: {primitive}[Bool] }}\nfn main() -> Int {{ 0 }}\n"
            ));
            assert_e1250_only(&format!(
                "type A = {primitive}[Int];\nfn main() -> Int {{ 0 }}\n"
            ));
            assert_e1250_twice(&format!(
                "fn g(v: {primitive}[Bool]) -> Int {{\n    let x: {primitive}[Bool] = v;\n    0\n}}\nfn main() -> Int {{ 0 }}\n"
            ));
        }
    }

    #[test]
    fn the_issue_program_reports_e1250_at_the_parameter() {
        let src = "fn f(x: Int[Bool]) -> Int { x }\nfn main() -> Int { f(1) }\n";
        let found = errors(src);
        assert_eq!(found.len(), 1, "{found:#?}");
        let diag = &found[0];
        assert_eq!(diag.code, "E1250");
        assert_eq!(
            diag.message,
            "generic arity mismatch for 'Int': expected 0, found 1"
        );
        assert_eq!(
            diag.help,
            vec!["'Int' takes no type arguments; write `Int`".to_string()]
        );
        let span = diag.spans.first().expect("span");
        assert_eq!(&src[span.start..span.end], "x: Int[Bool]");
    }

    #[test]
    fn other_type_positions_report_e1250() {
        let cases = [
            // Nested in a generic, a tuple and an `Fn` type.
            "fn f(x: Option[Int[Bool]]) -> Int { 0 }\nfn main() -> Int { 0 }\n",
            "fn f(t: (Int, (Char, Float32[Int]))) -> Int { 0 }\nfn main() -> Int { 0 }\n",
            "fn f(g: Fn(Int[Bool]) -> Int) -> Int { 0 }\nfn main() -> Int { 0 }\n",
            "fn f(g: Fn(Int) -> (Int, Bool[Int])) -> Int { 0 }\nfn main() -> Int { 0 }\n",
            // Const, enum payload, trait and impl method signatures.
            "const C: Int[Bool] = 1;\nfn main() -> Int { 0 }\n",
            "enum E { A(Int[Bool]), B }\nfn main() -> Int { 0 }\n",
            "trait T { fn m(self: Self, x: Int[Bool]) -> Int; }\nfn main() -> Int { 0 }\n",
            "struct S { a: Int }\nimpl S { fn m(self: S, x: UInt8[Int]) -> Int { 0 } }\nfn main() -> Int { 0 }\n",
            // Closure parameter, `as` target and explicit call type argument.
            "fn main() -> Int {\n    let g = |x: Int[Bool]| -> Int { 0 };\n    0\n}\n",
            "fn main() -> Int {\n    let x = 1 as Int64[Bool];\n    0\n}\n",
            "fn id[T](x: T) -> T { x }\nfn main() -> Int { id::[Int[Bool]](1) }\n",
        ];
        for src in cases {
            assert_e1250_only(src);
        }
    }

    #[test]
    fn closure_return_and_extern_parameter_report_e1250_first() {
        // The declared type is also compared with the body or checked for
        // the C ABI; E1250 names the cause.
        let found =
            codes("fn main() -> Int {\n    let g = |x: Int| -> String[Int] { \"a\" };\n    0\n}\n");
        assert_eq!(
            found.first().map(String::as_str),
            Some("E1250"),
            "{found:?}"
        );
        let found = codes(
            "extern \"C\" fn abs(x: Int32[Bool]) -> Int32 effects { };\nfn main() -> Int { 0 }\n",
        );
        assert_eq!(
            found.first().map(String::as_str),
            Some("E1250"),
            "{found:?}"
        );
    }

    #[test]
    fn generic_parameters_take_no_type_arguments() {
        assert_e1250_only("fn f[T](x: T[Int]) -> Int { 0 }\nfn main() -> Int { 0 }\n");
        assert_e1250_only("struct W[T] { v: T[Int] }\nfn main() -> Int { 0 }\n");
        assert_e1250_only("enum E[T] { A(T[Bool]), B }\nfn main() -> Int { 0 }\n");
        assert_e1250_only("trait T { fn m(self: Self[Int]) -> Int; }\nfn main() -> Int { 0 }\n");
        let found = errors("fn f[T](x: T[Int]) -> Int { 0 }\nfn main() -> Int { 0 }\n");
        assert_eq!(
            found[0].message,
            "generic arity mismatch for 'T': expected 0, found 1"
        );
    }

    #[test]
    fn non_generic_structs_and_two_arguments_report_the_count() {
        let found = errors(
            "struct S { a: Int }\nfn f(x: S[Int], y: Int[Bool, Char]) -> Int { 0 }\nfn main() -> Int { 0 }\n",
        );
        let messages = found.iter().map(|d| d.message.as_str()).collect::<Vec<_>>();
        assert_eq!(
            messages,
            vec![
                "generic arity mismatch for 'S': expected 0, found 1",
                "generic arity mismatch for 'Int': expected 0, found 2",
            ],
            "{found:#?}"
        );
        assert_eq!(
            found[0].help,
            vec!["'S' takes no type arguments; write `S`".to_string()]
        );
    }

    #[test]
    fn generic_types_and_plain_primitives_still_check() {
        let src = "struct Wrap[T] { v: T }\n\
                   enum Slot[T] { Full(T), Empty }\n\
                   type Pair[A] = (A, Int);\n\
                   fn f[T](x: Wrap[T], y: Option[T], z: Fn(T) -> T) -> Int { 0 }\n\
                   fn main() -> Int {\n\
                       let w: Wrap[Int] = Wrap { v: 1 };\n\
                       let s: Slot[Float64] = Full(1.5);\n\
                       let p: Pair[Bool] = (true, 2);\n\
                       let r: Result[String, Char] = Ok(\"a\");\n\
                       let c = 3 as Int64;\n\
                       let u: UInt8 = 4;\n\
                       f(w, Some(4), |x: Int| -> Int { x })\n\
                   }\n";
        let found = errors(src);
        assert!(found.is_empty(), "{found:#?}");
    }
}

#[cfg(test)]
mod try_error_type_tests {
    //! `?` returns the operand's error value unchanged (PARITY-T11, #512),
    //! so the operand's error type must be the enclosing function's error
    //! type exactly. A `Result[Int, Int8]` operand in a function returning
    //! `Result[Int, Int]` passed `aic check` and failed `aic build` with
    //! E5022; it is now E1262.

    use crate::diagnostics::{Diagnostic, Severity};
    use crate::{ir_builder::build, parser::parse, resolver::resolve};

    use super::check;

    const PRELUDE: &str = "struct Wrap[T] { value: T }\n\
         enum Slot[T] { Full(T), Empty }\n\
         trait Shape { fn area(self) -> Int; }\n\
         struct Sq { s: Int }\n\
         impl Shape[Sq] { fn area(self: Sq) -> Int { self.s } }\n\
         type Code = Int;\n";

    fn errors(body: &str) -> Vec<Diagnostic> {
        let src = format!("{PRELUDE}{body}");
        let (program, parse_diags) = parse(&src, "test.aic");
        assert!(
            parse_diags.is_empty(),
            "parse diagnostics: {parse_diags:#?}"
        );
        let ir = build(&program.expect("program"));
        let (resolution, resolve_diags) = resolve(&ir, "test.aic");
        assert!(
            resolve_diags.is_empty(),
            "resolve diagnostics: {resolve_diags:#?}"
        );
        check(&ir, &resolution, "test.aic")
            .diagnostics
            .into_iter()
            .filter(|d| matches!(d.severity, Severity::Error))
            .collect()
    }

    fn assert_e1262_only(body: &str) {
        let found = errors(body);
        let codes = found.iter().map(|d| d.code.as_str()).collect::<Vec<_>>();
        assert_eq!(codes, vec!["E1262"], "{body}\n{found:#?}");
    }

    fn assert_clean(body: &str) {
        let found = errors(body);
        assert!(
            found.is_empty(),
            "expected no errors for:\n{body}\n{found:#?}"
        );
    }

    #[test]
    fn issue_program_fails_check() {
        assert_e1262_only(
            "fn a(r: Result[Int, Int8]) -> Result[Int, Int] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
        );
    }

    #[test]
    fn every_widening_or_narrowing_error_type_is_rejected() {
        for (found, expected) in [
            ("Int8", "Int"),
            ("UInt8", "Int"),
            ("Int16", "Int32"),
            ("UInt32", "UInt64"),
            ("Int32", "Int64"),
            ("Int64", "Int"),
            ("Int", "Int64"),
            ("Int", "Int8"),
            ("UInt8", "UInt16"),
            ("ISize", "Int"),
            ("Float32", "Float64"),
        ] {
            assert_e1262_only(&format!(
                "fn a(r: Result[Int, {found}]) -> Result[Int, {expected}] {{ let v = r?; Ok(v) }}\nfn main() -> Int {{ 0 }}\n"
            ));
        }
    }

    #[test]
    fn widening_inside_type_arguments_is_rejected() {
        assert_e1262_only(
            "fn a(r: Result[Int, Option[Int8]]) -> Result[Int, Option[Int]] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
        );
        assert_e1262_only(
            "fn a(r: Result[Int, Wrap[UInt8]]) -> Result[Int, Wrap[Int]] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
        );
        assert_e1262_only(
            "fn a(r: Result[Int, (Int8, Int)]) -> Result[Int, (Int, Int)] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
        );
    }

    #[test]
    fn widening_inside_generic_code_is_rejected() {
        // A generic function whose concrete error types differ.
        assert_e1262_only(
            "fn lift[T](r: Result[T, Int8]) -> Result[T, Int] { let v = r?; Ok(v) }\nfn main() -> Int { match lift(Ok(3)) { Ok(v) => v, Err(_) => 1 } }\n",
        );
        // An error type built from the generic parameter.
        assert_e1262_only(
            "fn lift[T](r: Result[Int, Slot[Int8]], t: T) -> Result[Int, Slot[Int]] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
        );
        // A method of a generic struct.
        assert_e1262_only(
            "impl Wrap {\n    fn take[T](self: Wrap[T], r: Result[T, UInt8]) -> Result[T, UInt16] { let v = r?; Ok(v) }\n}\nfn main() -> Int { 0 }\n",
        );
        // Two different type parameters.
        assert_e1262_only(
            "fn pass[A, B](r: Result[Int, A]) -> Result[Int, B] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
        );
    }

    #[test]
    fn widening_in_closures_is_rejected() {
        assert_e1262_only(
            "fn main() -> Int {\n    let f = |r: Result[Int, Int8]| -> Result[Int, Int] { let v = r?; Ok(v) };\n    0\n}\n",
        );
    }

    #[test]
    fn concrete_error_is_not_coerced_to_dyn() {
        assert_e1262_only(
            "fn a(r: Result[Int, Sq]) -> Result[Int, dyn Shape] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
        );
        assert_e1262_only(
            "fn a(r: Result[Int, Option[Sq]]) -> Result[Int, Option[dyn Shape]] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
        );
    }

    #[test]
    fn identical_error_types_are_accepted() {
        assert_clean(
            "fn a(r: Result[Int, Int8]) -> Result[Int, Int8] { let v = r?; Ok(v) }\n\
             fn b(r: Result[Int, Wrap[UInt8]]) -> Result[Int, Wrap[UInt8]] { let v = r?; Ok(v) }\n\
             fn c(r: Result[Int, dyn Shape]) -> Result[Int, dyn Shape] { let v = r?; Ok(v) }\n\
             fn d(r: Result[Int, Code]) -> Result[Int, Int] { let v = r?; Ok(v) }\n\
             fn e[E](r: Result[Int, E]) -> Result[Int, E] { let v = r?; Ok(v) }\n\
             fn f[T](r: Result[T, (Int8, String)]) -> Result[Int, (Int8, String)] { let v = r?; Ok(1) }\n\
             fn main() -> Int {\n    let g = |r: Result[Int, UInt8]| -> Result[Int, UInt8] { let v = r?; Ok(v) };\n    0\n}\n",
        );
    }

    #[test]
    fn explicit_conversions_are_accepted() {
        // A returned `Err(e)` payload still widens where its type is fixed
        // (PARITY-T7, #508). `map_err` needs `std.result`; the parity tests
        // cover it.
        assert_clean(
            "fn b(r: Result[Int, Int8]) -> Result[Int, Int] {\n    let v = match r { Ok(v) => v, Err(e) => return Err(e) };\n    Ok(v)\n}\n\
             fn main() -> Int { 0 }\n",
        );
    }

    #[test]
    fn integer_mismatch_help_suggests_map_err() {
        let found = errors(
            "fn a(r: Result[Int, Int8]) -> Result[Int, Int] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
        );
        let help = found
            .iter()
            .flat_map(|d| d.help.iter())
            .next()
            .unwrap_or_else(|| panic!("no help: {found:#?}"));
        assert!(
            help.contains("does not widen it")
                && help.contains("`.map_err(|e: Int8| -> Int { e as Int })?`"),
            "{help}"
        );
        // A narrowing pair says "convert", not "widen".
        let found = errors(
            "fn a(r: Result[Int, Int]) -> Result[Int, Int8] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
        );
        assert!(
            found
                .iter()
                .flat_map(|d| d.help.iter())
                .any(|help| help.contains("does not convert it")
                    && help.contains("`.map_err(|e: Int| -> Int8 { e as Int8 })?`")),
            "{found:#?}"
        );
        // Other mismatches keep the general help.
        let found = errors(
            "fn a(r: Result[Int, Bool]) -> Result[Int, Int] { let v = r?; Ok(v) }\nfn main() -> Int { 0 }\n",
        );
        assert!(
            found
                .iter()
                .flat_map(|d| d.help.iter())
                .all(|help| help.starts_with("align Result error types explicitly")),
            "{found:#?}"
        );
    }
}

#[cfg(test)]
mod let_later_use_tests {
    //! An unannotated `let` whose initializer type has holes
    //! (`let v = new_list();`) takes its type from a later use (PARITY-T12,
    //! #513). The checker used to accept the use and keep the incomplete
    //! type for the binding, so code generation could not lower the
    //! initializer (`E5012`, then `E5001`). It now checks the initializer
    //! again with the fixed type, records the generic instances that needs,
    //! and reports the binding for the driver to write into the IR.

    use crate::diagnostics::{Diagnostic, Severity};
    use crate::{ir_builder::build, parser::parse, resolver::resolve};

    use super::{check, TypecheckOutput};

    const PRELUDE: &str = "struct Stack[T] { top: Option[T], size: Int }\n\
         enum Tree[T] { Leaf, Node(T) }\n\
         fn empty[T]() -> Stack[T] { Stack { top: None, size: 0 } }\n\
         fn push[T](s: Stack[T], x: T) -> Stack[T] { Stack { top: Some(x), size: s.size + 1 } }\n\
         fn ints(s: Stack[Int]) -> Int { s.size }\n\
         fn strings(s: Stack[String]) -> Int { s.size }\n\
         fn take_text(o: Option[String]) -> Int { match o { Some(_) => 1, None => 0 } }\n";

    fn run(body: &str) -> TypecheckOutput {
        let src = format!("{PRELUDE}{body}");
        let (program, parse_diags) = parse(&src, "test.aic");
        assert!(
            parse_diags.is_empty(),
            "parse diagnostics: {parse_diags:#?}"
        );
        let ir = build(&program.expect("program"));
        let (resolution, resolve_diags) = resolve(&ir, "test.aic");
        assert!(
            resolve_diags.is_empty(),
            "resolve diagnostics: {resolve_diags:#?}"
        );
        check(&ir, &resolution, "test.aic")
    }

    fn errors(out: &TypecheckOutput) -> Vec<&Diagnostic> {
        out.diagnostics
            .iter()
            .filter(|d| matches!(d.severity, Severity::Error))
            .collect()
    }

    /// Types of the bindings a later use typed, sorted.
    fn later_use_types(out: &TypecheckOutput) -> Vec<String> {
        let mut types = out
            .let_types_from_later_use
            .iter()
            .map(|symbol| out.let_binding_types[symbol].clone())
            .collect::<Vec<_>>();
        types.sort();
        types
    }

    fn assert_typed(body: &str, expected: &[&str]) -> TypecheckOutput {
        let out = run(body);
        assert!(errors(&out).is_empty(), "{body}\n{:#?}", out.diagnostics);
        assert_eq!(later_use_types(&out), expected, "{body}");
        out
    }

    fn assert_codes(body: &str, expected: &[&str]) {
        let out = run(body);
        let codes = errors(&out)
            .iter()
            .map(|d| d.code.as_str())
            .collect::<Vec<_>>();
        assert_eq!(codes, expected, "{body}\n{:#?}", out.diagnostics);
    }

    #[test]
    fn a_later_use_types_the_binding_and_records_the_generic_instance() {
        let out = assert_typed(
            "fn main() -> Int {\n    let s = empty();\n    let t = push(s, 42);\n    ints(t)\n}\n",
            &["Stack[Int]"],
        );
        // Code generation instantiates `empty[Int]`; before, the only call
        // of `empty` had no concrete type argument and none was recorded.
        assert!(
            out.generic_instantiations
                .iter()
                .any(|inst| inst.name == "empty" && inst.type_args == ["Int"]),
            "{:#?}",
            out.generic_instantiations
        );
    }

    #[test]
    fn constructors_and_user_generics_take_the_type_of_a_later_use() {
        assert_typed(
            "fn main() -> Int {\n    let o = None;\n    take_text(o)\n}\n",
            &["Option[String]"],
        );
        assert_typed(
            "fn f(r: Result[Int, String]) -> Int { match r { Ok(v) => v, Err(_) => 0 } }\n\
             fn main() -> Int {\n    let r = Ok(4);\n    f(r)\n}\n",
            &["Result[Int, String]"],
        );
        // An annotated later binding and a function's tail are uses too.
        assert_typed(
            "fn main() -> Int {\n    let s = empty();\n    let u: Stack[String] = s;\n    strings(u)\n}\n",
            &["Stack[String]"],
        );
        assert_typed(
            "fn make() -> Stack[Bool] {\n    let s = empty();\n    s\n}\nfn main() -> Int { 0 }\n",
            &["Stack[Bool]"],
        );
    }

    #[test]
    fn a_use_in_a_nested_block_or_loop_types_an_outer_binding() {
        assert_typed(
            "fn main() -> Int {\n    let mut s = empty();\n    let mut i = 0;\n    while i < 3 {\n        s = push(s, i);\n        i = i + 1;\n    }\n    0\n}\n",
            &["Stack[Int]"],
        );
        assert_typed(
            "fn main() -> Int {\n    let s = empty();\n    if true { let n = strings(s); }\n    0\n}\n",
            &["Stack[String]"],
        );
        // Uses in both branches must agree.
        assert_codes(
            "fn main() -> Int {\n    let s = empty();\n    if true { let a = ints(s); } else { let b = strings(s); }\n    0\n}\n",
            &["E1214"],
        );
    }

    #[test]
    fn initializers_are_checked_again_with_the_fixed_type() {
        // `b`'s initializer is `a`, so checking it again types `a` as well.
        assert_typed(
            "fn main() -> Int {\n    let a = None;\n    let b = a;\n    take_text(b)\n}\n",
            &["Option[String]", "Option[String]"],
        );
        // Shadowing ends the first binding's scope only after its last use.
        assert_typed(
            "fn main() -> Int {\n    let s = empty();\n    let s = push(s, \"a\");\n    strings(s)\n}\n",
            &["Stack[String]"],
        );
    }

    #[test]
    fn checking_an_initializer_again_does_not_repeat_its_reports() {
        let out = assert_typed(
            "fn main() -> Int {\n    let s = { let k: _ = 3; push(empty(), k) };\n    let o = { let w: _ = true; None };\n    take_text(o) + ints(s)\n}\n",
            &["Option[String]"],
        );
        let hole_warnings = out.diagnostics.iter().filter(|d| d.code == "E6003").count();
        assert_eq!(hole_warnings, 2, "{:#?}", out.diagnostics);
        assert_eq!(out.holes.len(), 2, "{:#?}", out.holes);
    }

    #[test]
    fn bindings_no_later_use_types_are_still_e1204() {
        // No use at all.
        assert_codes(
            "fn main() -> Int {\n    let s = empty();\n    0\n}\n",
            &["E1204"],
        );
        // The binding is hidden by a new one before any use.
        assert_codes(
            "fn main() -> Int {\n    let s = empty();\n    let s = 5;\n    s\n}\n",
            &["E1204"],
        );
        // A closure body or `match` arm checks a copy of the bindings.
        assert_codes(
            "fn main() -> Int {\n    let s = empty();\n    let f = |x: Int| -> Int { ints(push(s, x)) };\n    f(1)\n}\n",
            &["E1204"],
        );
        assert_codes(
            "fn main() -> Int {\n    let s = empty();\n    match Some(1) { Some(v) => ints(push(s, v)), None => 0 }\n}\n",
            &["E1204"],
        );
        // An initializer that is wrong on its own keeps its error; it is not
        // checked again with the type of the later use.
        assert_codes(
            "fn main() -> Int {\n    let s = { let inner = empty(); inner };\n    ints(s)\n}\n",
            &["E1204"],
        );
        assert_codes(
            "fn apply(f: Fn(Int) -> Int, x: Int) -> Int { f(x) }\n\
             fn main() -> Int {\n    let inc = |x| -> Int { x + 1 };\n    apply(inc, 41)\n}\n",
            &["E1280"],
        );
        assert_codes(
            "fn depth(t: Tree[Bool]) -> Int { match t { Leaf => 0, Node(_) => 1 } }\n\
             fn main() -> Int {\n    let t = Leaf;\n    depth(t)\n}\n",
            &["E1212"],
        );
        // A generic parameter of the enclosing function does not fix it.
        assert_codes(
            "fn wrap[T](x: T) -> Stack[T] {\n    let s = empty();\n    push(s, x)\n}\nfn main() -> Int { 0 }\n",
            &["E1204"],
        );
    }

    #[test]
    fn conflicting_later_uses_are_reported_at_the_second_use() {
        assert_codes(
            "fn main() -> Int {\n    let s = empty();\n    ints(s) + strings(s)\n}\n",
            &["E1214"],
        );
    }
}

#[cfg(test)]
mod trait_bound_method_tests {
    //! A method of a bound trait is resolved with the trait's own type
    //! parameter (and `Self`) replaced by the bounded type parameter
    //! (TRAIT-T10, #514). Before, `self: T` of `trait Show[T]` stayed `T`,
    //! so `fn s[X: Show](y: X) -> Int { y.show() }` was `E1214`
    //! (`receiver for 'Show::show' expected 'T', found 'X'`) and worked only
    //! when the function's parameter was also called `T`.

    use crate::diagnostics::{Diagnostic, Severity};
    use crate::{ir_builder::build, parser::parse, resolver::resolve};

    use super::check;

    const PRELUDE: &str = "trait Show[T] { fn show(self: T) -> Int; }\n\
         trait Combine[T] {\n\
             fn combine(self: T, other: T) -> T;\n\
             fn wrap(self: T) -> Option[T];\n\
             fn apply[U](self: T, f: Fn(T) -> U) -> U;\n\
         }\n\
         trait Size[S] { fn size(self) -> Int; fn twice(self: Self) -> Self; }\n\
         struct Meter { value: Int }\n\
         impl Show[Int] { fn show(self: Int) -> Int { self } }\n\
         impl Show[Meter] { fn show(self: Meter) -> Int { self.value } }\n\
         impl Combine[Int] {\n\
             fn combine(self: Int, other: Int) -> Int { self + other }\n\
             fn wrap(self: Int) -> Option[Int] { Some(self) }\n\
             fn apply[U](self: Int, f: Fn(Int) -> U) -> U { f(self) }\n\
         }\n\
         impl Size[Int] { fn size(self) -> Int { self } fn twice(self: Int) -> Int { self * 2 } }\n";

    fn errors(body: &str) -> Vec<Diagnostic> {
        let src = format!("{PRELUDE}{body}");
        let (program, parse_diags) = parse(&src, "test.aic");
        assert!(
            parse_diags.is_empty(),
            "parse diagnostics: {parse_diags:#?}"
        );
        let ir = build(&program.expect("program"));
        let (resolution, resolve_diags) = resolve(&ir, "test.aic");
        assert!(
            resolve_diags.is_empty(),
            "resolve diagnostics: {resolve_diags:#?}"
        );
        check(&ir, &resolution, "test.aic")
            .diagnostics
            .into_iter()
            .filter(|d| matches!(d.severity, Severity::Error))
            .collect()
    }

    fn assert_ok(body: &str) {
        let found = errors(body);
        assert!(found.is_empty(), "{body}\n{found:#?}");
    }

    fn assert_codes(body: &str, expected: &[&str]) -> Vec<Diagnostic> {
        let found = errors(body);
        let codes = found.iter().map(|d| d.code.as_str()).collect::<Vec<_>>();
        assert_eq!(codes, expected, "{body}\n{found:#?}");
        found
    }

    #[test]
    fn bound_methods_resolve_whatever_the_parameter_is_called() {
        // The program from the issue, and the same with the trait's name.
        assert_ok("fn s[X: Show](y: X) -> Int { y.show() }\nfn main() -> Int { s(1) }\n");
        assert_ok("fn s[T: Show](y: T) -> Int { y.show() }\nfn main() -> Int { s(1) }\n");
        // A `where` clause, a bare `self` receiver and `Self` in a signature.
        assert_ok("fn w[Item](y: Item) -> Int where Item: Show { y.show() }\n");
        assert_ok("fn z[N: Size](n: N) -> N { let d: N = n.twice(); d }\nfn k[N: Size](n: N) -> Int { n.size() }\n");
    }

    #[test]
    fn several_bounds_and_parameters_resolve_separately() {
        // Two parameters bound by the same trait, and one with two bounds.
        assert_ok(
            "fn two[A: Show, B: Show](a: A, b: B) -> Int { a.show() + b.show() }\n\
             fn main() -> Int { two(1, Meter { value: 2 }) }\n",
        );
        assert_ok(
            "fn both[A: Combine + Size, B: Size](a: A, b: B) -> Int {\n\
                 let c: A = a.combine(a);\n\
                 c.size() + b.size()\n\
             }\n\
             fn main() -> Int { both(1, 2) }\n",
        );
        // `T` of the function is bound by `Size`; `Combine`'s own `T` stands
        // for `A`, not for the function's `T`.
        assert_ok(
            "fn collide[A: Combine, T: Size](a: A, t: T) -> A {\n\
                 let t2: T = t.twice();\n\
                 let n: Int = t2.size();\n\
                 a.combine(a)\n\
             }\n\
             fn main() -> Int { collide(1, 2) }\n",
        );
    }

    #[test]
    fn trait_parameter_in_parameters_and_returns_is_the_bounded_type() {
        assert_ok(
            "fn f[X: Combine](a: X, b: X) -> Option[X] {\n\
                 let c: X = a.combine(b);\n\
                 let n: Int = c.apply(|v: X| -> Int { 1 });\n\
                 let w: Option[X] = c.wrap();\n\
                 w\n\
             }\n",
        );
        // Inherent impl methods, including one on a generic struct whose
        // method parameter has another name than the struct's.
        assert_ok("struct Holder { base: Int }\n\
             impl Holder { fn total[Q: Show](self: Holder, q: Q) -> Int { self.base + q.show() } }\n\
             struct Wrap[E] { inner: E }\n\
             impl Wrap { fn shown[V: Show](self: Wrap[V]) -> Int { self.inner.show() } }\n\
             fn main() -> Int { Holder { base: 1 }.total(2) + Wrap { inner: Meter { value: 3 } }.shown() }\n");
    }

    #[test]
    fn substituted_signatures_still_reject_wrong_types() {
        let found = assert_codes(
            "fn bad[X: Combine](a: X) -> X { a.combine(1) }\n",
            &["E1214"],
        );
        assert!(
            found[0]
                .message
                .contains("argument 1 to 'Combine::combine' expected 'X', found 'Int'"),
            "{found:#?}"
        );
        // Two parameters bound by one trait are different types.
        let found = assert_codes(
            "fn mixed[A: Combine, B: Combine](a: A, b: B) -> A { a.combine(b) }\n",
            &["E1214"],
        );
        assert!(
            found[0].message.contains("expected 'A', found 'B'"),
            "{found:#?}"
        );
        let found = assert_codes(
            "fn ret[X: Combine](a: X) -> Int { a.combine(a) }\n",
            &["E1202"],
        );
        assert!(found[0].message.contains("body has type 'X'"), "{found:#?}");
        assert_codes(
            "fn ann[A: Combine, B: Combine](a: A) -> Int { let c: B = a.combine(a); 0 }\n",
            &["E1204"],
        );
    }

    #[test]
    fn methods_not_on_any_bound_are_still_rejected() {
        assert_codes("fn s[X: Show](y: X) -> Int { y.missing() }\n", &["E1228"]);
        // `size` is declared on `Size`, which does not bound `X`.
        assert_codes("fn s[X: Show](y: X) -> Int { y.size() }\n", &["E1228"]);
        assert_codes("fn s[X](y: X) -> Int { y.show() }\n", &["E1228"]);
    }

    #[test]
    fn a_trait_with_two_parameters_is_not_a_bound_and_adds_no_cascade() {
        // `E1259` rejects the bound; the method's unbound trait parameters
        // read as holes, so neither the receiver (`T`) nor the result
        // (`Output`) adds an `E1214` or `E1202`.
        assert_codes(
            "trait Area[T, Output] { fn area(self: T) -> Output; }\n\
             fn f[X: Area](x: X) -> Int { x.area() }\n",
            &["E1259"],
        );
    }
}

#[cfg(test)]
mod struct_enum_bound_tests {
    //! Bounds on struct and enum generic parameters are enforced (TRAIT-T11,
    //! #515): an unknown or ill-formed bound trait is `E1259` at the
    //! declaration, and every applied type (written in a signature, field,
    //! payload, annotation, alias, closure or `impl` header, or inferred by a
    //! struct literal, tuple-struct constructor or enum constructor) needs a
    //! type argument that satisfies the bound (`E1258`). Before, the bounds
    //! were parsed and ignored. A type parameter in scope satisfies a bound
    //! when its own bounds include the trait, for function and type bounds
    //! alike, so a bounded parameter can be passed on to a bounded function.

    use crate::diagnostics::{Diagnostic, Severity};
    use crate::{ir_builder::build, parser::parse, resolver::resolve};

    use super::check;

    const PRELUDE: &str = "trait Show[T] { fn show(self: T) -> Int; }\n\
         trait Size[T] { fn size(self: T) -> Int; }\n\
         struct Meter { value: Int }\n\
         impl Show[Int] { fn show(self: Int) -> Int { self } }\n\
         impl Show[Meter] { fn show(self: Meter) -> Int { self.value } }\n\
         impl Size[Int] { fn size(self: Int) -> Int { 8 } }\n\
         struct Holder[T: Show] { v: T }\n\
         struct Pair[T: Show](T, T);\n\
         enum Choice[T: Show] { One(T), Nothing }\n";

    fn errors(body: &str) -> Vec<Diagnostic> {
        let src = format!("{PRELUDE}{body}");
        let (program, parse_diags) = parse(&src, "test.aic");
        assert!(
            parse_diags.is_empty(),
            "parse diagnostics: {parse_diags:#?}"
        );
        let ir = build(&program.expect("program"));
        let (resolution, resolve_diags) = resolve(&ir, "test.aic");
        assert!(
            resolve_diags.is_empty(),
            "resolve diagnostics: {resolve_diags:#?}"
        );
        check(&ir, &resolution, "test.aic")
            .diagnostics
            .into_iter()
            .filter(|d| matches!(d.severity, Severity::Error))
            .collect()
    }

    fn assert_ok(body: &str) {
        let found = errors(body);
        assert!(found.is_empty(), "{body}\n{found:#?}");
    }

    fn assert_codes(body: &str, expected: &[&str]) -> Vec<Diagnostic> {
        let found = errors(body);
        let codes = found.iter().map(|d| d.code.as_str()).collect::<Vec<_>>();
        assert_eq!(codes, expected, "{body}\n{found:#?}");
        found
    }

    #[test]
    fn unknown_bound_traits_on_structs_and_enums_are_reported() {
        // The first two programs from the issue.
        let found = assert_codes(
            "struct S[T: Nope] { v: T }\nfn main() -> Int { let s = S { v: 1 }; s.v }\n",
            &["E1259"],
        );
        assert!(
            found[0]
                .message
                .contains("unknown trait bound 'Nope' on generic parameter 'T'"),
            "{found:#?}"
        );
        assert_codes(
            "enum E[T: Nope] { A(T), B }\nfn main() -> Int { 0 }\n",
            &["E1259"],
        );
        assert_codes(
            "struct P[T: Nope](T);\nfn main() -> Int { 0 }\n",
            &["E1259"],
        );
        // Every bound of a multi-bound parameter is checked.
        assert_codes("struct M[T: Show + Nope] { v: T }\n", &["E1259"]);
    }

    #[test]
    fn a_bound_trait_must_take_exactly_one_parameter() {
        // Uses of the type add no `E1258` for a bound that is already wrong.
        assert_codes(
            "trait Two[A, B] { fn two(self: A, b: B) -> Int; }\n\
             struct W[T: Two] { v: T }\n\
             fn main() -> Int { let w = W { v: 1 }; let x: W[Bool] = W { v: true }; 0 }\n",
            &["E1259"],
        );
        assert_codes(
            "trait Two[A, B] { fn two(self: A, b: B) -> Int; }\nenum F[T: Two] { A(T) }\n",
            &["E1259"],
        );
    }

    #[test]
    fn literals_and_constructors_check_the_inferred_type_arguments() {
        // The third program from the issue (`Shown` has no `impl` for `Int`).
        assert_codes(
            "trait Shown[T] { fn shown(self: T) -> Int; }\n\
             struct S[T: Shown] { v: T }\nfn main() -> Int { let s = S { v: 1 }; s.v }\n",
            &["E1258"],
        );
        let found = assert_codes(
            "fn main() -> Int { let s = Holder { v: true }; 0 }\n",
            &["E1258"],
        );
        assert!(
            found[0]
                .message
                .contains("type 'Bool' does not satisfy trait bound 'T: Show' of struct 'Holder'"),
            "{found:#?}"
        );
        assert!(
            found[0]
                .help
                .iter()
                .any(|help| help.contains("add `impl Show[Bool]`")),
            "{found:#?}"
        );
        // Tuple structs and enum constructors, with and without explicit
        // type arguments.
        assert_codes(
            "fn main() -> Int { let p = Pair(1.5, 2.5); 0 }\n",
            &["E1258"],
        );
        let found = assert_codes("fn main() -> Int { let c = One(\"x\"); 0 }\n", &["E1258"]);
        assert!(
            found[0]
                .message
                .contains("type 'String' does not satisfy trait bound 'T: Show' of enum 'Choice'"),
            "{found:#?}"
        );
        assert_codes(
            "fn main() -> Int { let c = Choice::One::[Bool](true); 0 }\n",
            &["E1258"],
        );
        // A nested literal reports its own arguments.
        assert_codes(
            "fn main() -> Int { let h = Holder { v: Holder { v: true } }; 0 }\n",
            &["E1258", "E1258"],
        );
    }

    #[test]
    fn written_types_check_their_type_arguments() {
        let cases = [
            // Parameter, return type, nested in `Option`, tuple and `Fn`.
            "fn f(h: Holder[Bool]) -> Int { 0 }\n",
            "fn f() -> Option[Holder[String]] { None }\n",
            "fn f(t: (Int, Choice[Bool])) -> Int { 0 }\n",
            "fn f(g: Fn(Holder[Bool]) -> Int) -> Int { 0 }\n",
            // Struct field and enum payload.
            "struct W { h: Holder[Bool] }\n",
            "enum E { A(Choice[String]) }\n",
            // Type alias, `let` and closure annotations.
            "type HB = Holder[Bool];\n",
            "fn main() -> Int { let c: Choice[Bool] = Nothing; 0 }\n",
            "fn main() -> Int { let f = |h: Holder[Bool]| -> Int { 0 }; 0 }\n",
            // An `impl` header.
            "impl Show[Holder[Bool]] { fn show(self: Holder[Bool]) -> Int { 0 } }\n",
        ];
        for body in cases {
            let found = errors(body);
            assert!(
                !found.is_empty() && found.iter().all(|d| d.code == "E1258"),
                "{body}\n{found:#?}"
            );
        }
        // A type alias is checked where it is applied, through the type it
        // expands to; its own bounds must name known traits.
        assert_codes(
            "type H[T: Show] = Holder[T];\nfn main() -> Int { let h: H[Bool] = Holder { v: true }; 0 }\n",
            &["E1258"],
        );
        assert_codes("type H[T] = Holder[T];\n", &["E1258"]);
        assert_codes("type H[T: Nope] = Option[T];\n", &["E1259"]);
    }

    #[test]
    fn an_annotated_literal_is_reported_once() {
        // The annotation reports `Bool`; the literal takes `Bool` from it.
        let found = assert_codes(
            "fn main() -> Int { let h: Holder[Bool] = Holder { v: false }; 0 }\n",
            &["E1258"],
        );
        assert_eq!(found.len(), 1);
        assert_codes("fn take(h: Holder[Bool]) -> Int { 0 }\nfn main() -> Int { take(Holder { v: true }) }\n", &["E1258"]);
        // A unit variant with an expected type.
        assert_codes("fn none() -> Choice[String] { Nothing }\n", &["E1258"]);
    }

    #[test]
    fn satisfied_bounds_check() {
        assert_ok(
            "struct Both[T: Show + Size] { v: T }\n\
             fn main() -> Int {\n\
                 let h = Holder { v: Meter { value: 3 } };\n\
                 let p = Pair(1, 2);\n\
                 let c: Choice[Int] = Nothing;\n\
                 let d = One(Meter { value: 4 });\n\
                 let e = Choice::One::[Int](5);\n\
                 let b = Both { v: 1 };\n\
                 let o: Option[Holder[Int]] = Some(Holder { v: 6 });\n\
                 h.v.value + p.0\n\
             }\n",
        );
    }

    #[test]
    fn type_parameters_satisfy_bounds_through_their_own_bounds() {
        // A struct's own bounded parameter in its fields, a function's
        // inline or `where` bound, an `impl` method's bound and a trait
        // method's own bounded parameter.
        assert_ok(
            "struct Outer[U: Show] { h: Holder[U], c: Choice[U] }\n\
             enum Tree[U: Show] { Leaf(Holder[U]), Empty }\n\
             fn wrap[U: Show](x: U) -> Holder[U] { Holder { v: x } }\n\
             fn wrap_where[U](x: U) -> Choice[U] where U: Show { One(x) }\n\
             fn shown[T: Show](h: Holder[T]) -> Int { h.v.show() }\n\
             impl Holder { fn twice[T: Show](self: Holder[T]) -> Int { self.v.show() * 2 } }\n\
             trait Wrap[T] { fn wrap_in[U: Show](self: T, u: U) -> Holder[U]; }\n\
             fn main() -> Int { shown(wrap(1)) + wrap(Meter { value: 2 }).twice() }\n",
        );
        // The trait's own parameter stands for the implementing type, which
        // satisfies that trait.
        assert_ok(
            "struct Shown2[T: Show2] { v: T }\n\
             trait Show2[T] { fn shown(self: T) -> Int; fn boxed(self: T) -> Shown2[T]; }\n",
        );
    }

    #[test]
    fn unbounded_type_parameters_do_not_satisfy_bounds() {
        let found = assert_codes(
            "fn wrap[U](x: U) -> Holder[U] { Holder { v: x } }\n",
            &["E1258"],
        );
        assert!(
            found[0]
                .message
                .contains("type 'U' does not satisfy trait bound 'T: Show' of struct 'Holder'"),
            "{found:#?}"
        );
        assert!(
            found[0].help.iter().any(|help| help.contains("`U: Show`")),
            "{found:#?}"
        );
        // A bound on another trait is not enough.
        assert_codes(
            "fn wrap[U: Size](x: U) -> Holder[U] { Holder { v: x } }\n",
            &["E1258"],
        );
        assert_codes("struct Outer[U] { h: Holder[U] }\n", &["E1258"]);
        assert_codes("enum Tree[U] { Leaf(Choice[U]) }\n", &["E1258"]);
        assert_codes(
            "impl Holder { fn get[T](self: Holder[T]) -> T { self.v } }\n",
            &["E1258"],
        );
        // In a trait signature, the trait's own parameter satisfies only
        // that trait.
        assert_codes(
            "trait Wrap[T] { fn wrap(self: T) -> Holder[T]; }\n",
            &["E1258"],
        );
    }

    #[test]
    fn bounded_type_parameters_pass_on_to_bounded_functions() {
        // The known gap from #514: `inner(y)` was `E1258` (`type 'T' does not
        // satisfy trait bound 'T: Show'`) because only `impl` blocks counted.
        assert_ok(
            "fn inner[T: Show](y: T) -> Int { y.show() }\n\
             fn outer[T: Show](y: T) -> Int { inner(y) }\n\
             fn renamed[X: Show + Size](y: X) -> Int { inner(y) + y.size() }\n\
             fn outer_where[Q](y: Q) -> Int where Q: Show { inner(y) }\n\
             impl Meter { fn relay[V: Show](self: Meter, v: V) -> Int { inner(v) } }\n\
             fn main() -> Int { outer(1) + renamed(2) + outer_where(Meter { value: 3 }) }\n",
        );
        let found = assert_codes(
            "fn inner[T: Show](y: T) -> Int { y.show() }\n\
             fn outer[T](y: T) -> Int { inner(y) }\n",
            &["E1258"],
        );
        assert!(
            found[0]
                .message
                .contains("type 'T' does not satisfy trait bound 'T: Show'"),
            "{found:#?}"
        );
        assert!(
            found[0].help.iter().any(|help| help.contains("`T: Show`")),
            "{found:#?}"
        );
        assert_codes(
            "fn inner[T: Show](y: T) -> Int { y.show() }\n\
             fn outer[T: Size](y: T) -> Int { inner(y) }\n",
            &["E1258"],
        );
    }

    #[test]
    fn unknown_type_arguments_add_no_bound_error() {
        assert_codes("fn f(h: Holder[Missing]) -> Int { 0 }\n", &["E1228"]);
        assert_codes("fn f(h: Holder[Int, Int]) -> Int { 0 }\n", &["E1250"]);
    }
}
