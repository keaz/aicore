//! Type parameters that the signature of a function does not name.
//!
//! In `fn none_of[T: Shape](n: Int) -> Int` neither an argument nor the result
//! says what `T` is, so only the call can: `none_of::[Circle](3)`.
//!
//! A parameter that nothing in the function names is a placeholder: every type
//! gives the same code, so a call does not have to choose. An `impl` of a trait
//! needs them, because its methods have as many type parameters as the ones of
//! the trait, also when it has no use for one.

use crate::ir;
use crate::ownership::{visit_block, visit_expr};
use crate::projection;
use std::collections::BTreeMap;

type Types = BTreeMap<ir::TypeId, String>;

/// The type of a placeholder.
pub(crate) const PLACEHOLDER_TYPE: &str = "Int";

/// Whether nothing in `func` depends on its type parameter `param`.
pub(crate) fn is_placeholder(func: &ir::Function, param: &str, types: &Types) -> bool {
    let has_bound =
        (func.generics.iter()).any(|generic| generic.name == param && !generic.bounds.is_empty());
    !has_bound && !signature_names(func, param, types) && !code_names(func, param, types)
}

/// Whether a value that `func` makes is the same for every type of its type
/// parameter `param`. `func` is the generated constructor of a struct with an
/// invariant: its result names all type parameters of the struct
/// (`Pos { n: 1 }.n` for `struct Pos[T] { n: Int } invariant n > 0`).
pub(crate) fn is_placeholder_of_constructor(
    func: &ir::Function,
    param: &str,
    types: &Types,
) -> bool {
    let in_params = (func.params.iter())
        .filter_map(|it| types.get(&it.ty))
        .any(|ty| names(ty, param));
    let has_bound = (func.generics.iter()).any(|it| it.name == param && !it.bounds.is_empty());
    !in_params && !has_bound && !code_names(func, param, types)
}

/// Whether the parameters or the result of `func` name its type parameter
/// `param`.
fn signature_names(func: &ir::Function, param: &str, types: &Types) -> bool {
    let signature = func.params.iter().map(|it| &it.ty).chain([&func.ret_type]);
    signature
        .filter_map(|ty| types.get(ty))
        .any(|ty| names(ty, param))
}

/// Whether the arguments or the result of a call of `func` say what its type parameter
/// `param` is.
fn signature_says(func: &ir::Function, param: &str, types: &Types) -> bool {
    let signature = func.params.iter().map(|it| &it.ty).chain([&func.ret_type]);
    signature
        .filter_map(|ty| types.get(ty))
        .any(|ty| names(&projection::without_items(ty), param))
}

/// Whether the contract or the body of `func` names its type parameter `param`.
fn code_names(func: &ir::Function, param: &str, types: &Types) -> bool {
    let has_name = |ty: &ir::TypeId| types.get(ty).is_none_or(|ty| names(ty, param));
    let block_has_name = |block: &ir::Block| {
        block
            .stmts
            .iter()
            .any(|stmt| matches!(stmt, ir::Stmt::Let { ty: Some(ty), .. } if has_name(ty)))
    };
    let mut found = block_has_name(&func.body);
    let mut visit = |expr: &ir::Expr| {
        found |= match &expr.kind {
            // `Self::size()` in an `impl` for `Stack[T]` says `Stack[T]::size` in any
            // case. The function that it runs has a place for `T` of its own.
            ir::ExprKind::Var(name) if name.contains("]::") => false,
            ir::ExprKind::Var(name) | ir::ExprKind::StructInit { name, .. } => names(name, param),
            ir::ExprKind::Call { type_args, .. } => type_args.iter().any(has_name),
            ir::ExprKind::Closure {
                params,
                ret_type,
                body,
            } => {
                params.iter().filter_map(|it| it.ty.as_ref()).any(has_name)
                    || has_name(ret_type)
                    || block_has_name(body)
            }
            ir::ExprKind::If {
                then_block,
                else_block,
                ..
            } => block_has_name(then_block) || block_has_name(else_block),
            ir::ExprKind::While { body: block, .. }
            | ir::ExprKind::Loop { body: block, .. }
            | ir::ExprKind::UnsafeBlock { block }
            | ir::ExprKind::Block { block } => block_has_name(block),
            _ => false,
        };
    };
    visit_block(&func.body, &mut visit);
    for clause in func.requires.iter().chain(&func.ensures) {
        visit_expr(clause, &mut visit);
    }
    found
}

/// Whether the signature, the contract or the body of `func` names its type
/// parameter `param`.
pub(crate) fn is_named(func: &ir::Function, param: &str, types: &Types) -> bool {
    signature_names(func, param, types) || code_names(func, param, types)
}

/// Whether the type or the path `text` has the name `param` in it.
pub(crate) fn names(text: &str, param: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|word| word == param)
}

/// The type parameters of the trait method `method` of `trait_name` that its
/// signature does not name, and for which an implementation in `program` or the
/// default body is not a placeholder. A call through a bound does not say what they
/// are.
pub(crate) fn hidden_in_trait_method(
    program: &ir::Program,
    trait_name: &str,
    method: &str,
    generics: &[String],
    types: &Types,
) -> Vec<String> {
    if generics.is_empty() {
        return Vec::new();
    }
    let mut hidden = vec![false; generics.len()];
    let is_method = |func: &ir::Function| func.name.rsplit("::").next() == Some(method);
    let is_trait = |name: &str| short_name(name) == short_name(trait_name);
    for item in &program.items {
        let def = match item {
            ir::Item::Impl(def) if is_trait(&def.trait_name) => def,
            ir::Item::Function(func)
                if func.default_method == ir::DefaultMethod::Body && is_method(func) =>
            {
                let bound = func.generics.first().and_then(|it| it.bounds.last());
                if bound.is_some_and(|bound| is_trait(bound)) {
                    // It has those type parameters of the method that it names.
                    for (hidden, generic) in hidden.iter_mut().zip(generics) {
                        *hidden |= func.generics.iter().any(|it| it.name == *generic)
                            && !signature_says(func, generic, types);
                    }
                }
                continue;
            }
            _ => continue,
        };
        for func in &def.methods {
            if !is_method(func) || func.default_method == ir::DefaultMethod::Inherited {
                continue;
            }
            for (hidden, generic) in hidden.iter_mut().zip(ir::own_generics(&def.generics, func)) {
                *hidden |= !signature_says(func, &generic.name, types)
                    && !is_placeholder(func, &generic.name, types);
            }
        }
    }
    let generics = generics.iter().zip(hidden);
    let hidden = generics.filter(|(_, hidden)| *hidden);
    hidden.map(|(generic, _)| generic.clone()).collect()
}

fn short_name(path: &str) -> &str {
    path.rsplit('.').next().unwrap_or(path)
}
