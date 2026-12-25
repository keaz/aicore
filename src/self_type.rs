//! `Self` in the methods of an `impl`: the type that the `impl` is for.
//!
//! The parser keeps the word, and the lowering to the IR replaces it, so no later
//! pass knows it. In a trait, `Self` is a type parameter and stays.

use std::collections::BTreeMap;

use crate::ast;
use crate::ast_types::ChangeTypes;
use crate::ir;
use crate::parser::STRUCT_LET_TMP_PREFIX;
use crate::projection;
use crate::span::Span;

const SELF_TYPE: &str = "Self";
const SELF_PATH: &str = "Self::";

/// `method` of an `impl` for `target`, with the type in place of `Self`.
/// `target_name` is the name of the type without type arguments, for
/// `Self::make(1)` and `Self { n: 1 }`. A path keeps `Self` when the type has type
/// arguments; see [`with_self_paths`].
pub fn without_self(
    method: &ast::Function,
    target: &ast::TypeExpr,
    target_name: &str,
) -> ast::Function {
    let mut method = method.clone();
    let mut of_impl = SelfType {
        target,
        target_name,
    };
    for bound in method.generics.iter_mut().flat_map(|it| &mut it.items) {
        bound.types_mut().for_each(|ty| of_impl.ty(ty));
    }
    of_impl.function(&mut method);
    method
}

/// Writes `target` for `Self` in `ty`, the type of an `impl` for `target`.
pub fn self_in_type(ty: &mut ast::TypeExpr, target: &ast::TypeExpr) {
    let mut of_impl = SelfType {
        target,
        target_name: "",
    };
    of_impl.ty(ty);
}

/// Writes `Stack[T]::make` for each `Self::make` in `func`, a method of an `impl` for
/// `target`. A path of the program cannot have the type arguments, so the checker knows
/// that this one means the function for `Stack[T]` and no other.
pub fn with_self_paths(func: &mut ir::Function, target: &str) {
    let mut rename = |expr: &mut ir::Expr| {
        if let ir::ExprKind::Var(name) = &mut expr.kind {
            if let Some(member) = name.strip_prefix(SELF_PATH) {
                *name = format!("{target}::{member}");
            } else if projection::has_projection(name) {
                let names = BTreeMap::from([(SELF_TYPE.to_string(), target.to_string())]);
                *name = projection::with_names(name, &names);
            }
        }
    };
    ir::visit_block_mut(&mut func.body, &mut rename);
    for clause in func.requires.iter_mut().chain(&mut func.ensures) {
        ir::visit_expr_mut(clause, &mut rename);
    }
}

struct SelfType<'a> {
    target: &'a ast::TypeExpr,
    target_name: &'a str,
}

impl SelfType<'_> {
    fn has_type_args(&self) -> bool {
        matches!(&self.target.kind, ast::TypeKind::Named { args, .. } if !args.is_empty())
    }
}

impl ChangeTypes for SelfType<'_> {
    fn ty(&mut self, ty: &mut ast::TypeExpr) {
        if let ast::TypeKind::Named { name, args } = &mut ty.kind {
            if name == SELF_TYPE && args.is_empty() {
                ty.kind = self.target.kind.clone();
            } else {
                args.iter_mut().for_each(|arg| self.ty(arg));
            }
        } else if let ast::TypeKind::WithEffects { result, .. } = &mut ty.kind {
            self.ty(result);
        }
    }

    /// `Self`, `Self::member`, or the name of the value of a `let Self { n } = ..`.
    fn name(&mut self, name: &mut String, _span: Span) {
        let of_let = name.strip_prefix(STRUCT_LET_TMP_PREFIX);
        let of_let = of_let.and_then(|rest| rest.split_once("__"));
        if let Some((id, SELF_TYPE)) = of_let {
            *name = format!("{STRUCT_LET_TMP_PREFIX}{id}__{}", self.target_name);
        } else if let Some(rest) = name.strip_prefix(SELF_TYPE) {
            if rest.is_empty() || rest.starts_with("::") {
                *name = format!("{}{rest}", self.target_name);
            }
        }
    }

    fn value(&mut self, name: &mut String, span: Span) {
        match name.strip_prefix(ast::CAST_BUILTIN_PREFIX) {
            Some(SELF_TYPE) => *name = format!("{}{}", ast::CAST_BUILTIN_PREFIX, self.target_name),
            _ if name.starts_with(SELF_PATH) && self.has_type_args() => {}
            _ => self.name(name, span),
        }
    }
}
