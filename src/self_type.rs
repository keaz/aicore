//! `Self` in the methods of an `impl`: the type that the `impl` is for.
//!
//! The parser keeps the word, and the lowering to the IR replaces it, so no later
//! pass knows it. In a trait, `Self` is a type parameter and stays.

use crate::ast;
use crate::ir;
use crate::parser::STRUCT_LET_TMP_PREFIX;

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
    let of_impl = SelfType {
        target,
        target_name,
    };
    for param in &mut method.params {
        of_impl.ty(&mut param.ty);
    }
    of_impl.ty(&mut method.ret_type);
    of_impl.block(&mut method.body);
    for clause in method.requires.iter_mut().chain(&mut method.ensures) {
        of_impl.expr(clause);
    }
    method
}

/// Writes `Stack[T]::make` for each `Self::make` in `func`, a method of an `impl` for
/// `target`. A path of the program cannot have the type arguments, so the checker knows
/// that this one means the function for `Stack[T]` and no other.
pub fn with_self_paths(func: &mut ir::Function, target: &str) {
    let mut rename = |expr: &mut ir::Expr| {
        if let ir::ExprKind::Var(name) = &mut expr.kind {
            if let Some(member) = name.strip_prefix(SELF_PATH) {
                *name = format!("{target}::{member}");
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

    fn ty(&self, ty: &mut ast::TypeExpr) {
        if let ast::TypeKind::Named { name, args } = &mut ty.kind {
            if name == SELF_TYPE && args.is_empty() {
                ty.kind = self.target.kind.clone();
            } else {
                args.iter_mut().for_each(|arg| self.ty(arg));
            }
        }
    }

    /// `Self`, `Self::member`, or the name of the value of a `let Self { n } = ..`.
    fn name(&self, name: &mut String) {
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

    fn block(&self, block: &mut ast::Block) {
        for stmt in &mut block.stmts {
            match stmt {
                ast::Stmt::Let {
                    name,
                    ty,
                    pattern,
                    expr,
                    ..
                } => {
                    self.name(name);
                    ty.iter_mut().for_each(|ty| self.ty(ty));
                    pattern.iter_mut().for_each(|it| self.pattern(it));
                    self.expr(expr);
                }
                ast::Stmt::Assign { path, expr, .. } => {
                    for projection in path {
                        if let ast::PlaceProjection::Index { index, .. } = projection {
                            self.expr(index);
                        }
                    }
                    self.expr(expr);
                }
                ast::Stmt::Return { expr, .. } => {
                    expr.iter_mut().for_each(|expr| self.expr(expr));
                }
                ast::Stmt::Expr { expr, .. } | ast::Stmt::Assert { expr, .. } => self.expr(expr),
            }
        }
        if let Some(tail) = &mut block.tail {
            self.expr(tail);
        }
    }

    fn expr(&self, expr: &mut ast::Expr) {
        use ast::ExprKind::*;
        match &mut expr.kind {
            Int(..) | Float(..) | Bool(_) | Char(_) | String(_) | Unit | Continue { .. } => {}
            Var(name) => match name.strip_prefix(ast::CAST_BUILTIN_PREFIX) {
                Some(SELF_TYPE) => {
                    *name = format!("{}{}", ast::CAST_BUILTIN_PREFIX, self.target_name)
                }
                _ if name.starts_with(SELF_PATH) && self.has_type_args() => {}
                _ => self.name(name),
            },
            TemplateLiteral { args, .. } => args.iter_mut().for_each(|arg| self.expr(arg)),
            Call {
                callee,
                args,
                type_args,
                ..
            } => {
                self.expr(callee);
                type_args.iter_mut().for_each(|arg| self.ty(arg));
                args.iter_mut().for_each(|arg| self.expr(arg));
            }
            Closure {
                params,
                ret_type,
                body,
            } => {
                let types = params.iter_mut().flat_map(|param| &mut param.ty);
                types.chain(ret_type).for_each(|ty| self.ty(ty));
                self.block(body);
            }
            If {
                cond,
                then_block,
                else_block,
            } => {
                self.expr(cond);
                self.block(then_block);
                self.block(else_block);
            }
            While { cond, body, .. } => {
                self.expr(cond);
                self.block(body);
            }
            Loop { body, .. } => self.block(body),
            Break { expr, .. } | Return { expr } => {
                expr.iter_mut().for_each(|expr| self.expr(expr));
            }
            Match { expr, arms } => {
                self.expr(expr);
                for arm in arms {
                    self.pattern(&mut arm.pattern);
                    arm.guard.iter_mut().for_each(|guard| self.expr(guard));
                    self.expr(&mut arm.body);
                }
            }
            Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            Unary { expr, .. } | Borrow { expr, .. } | Await { expr } | Try { expr } => {
                self.expr(expr);
            }
            UnsafeBlock { block } | Block { block } => self.block(block),
            StructInit { name, fields } => {
                self.name(name);
                fields.iter_mut().for_each(|(_, value, _)| self.expr(value));
            }
            FieldAccess { base, .. } => self.expr(base),
        }
    }

    fn pattern(&self, pattern: &mut ast::Pattern) {
        use ast::PatternKind::*;
        match &mut pattern.kind {
            Wildcard
            | Var(_)
            | Int(..)
            | Bool(_)
            | Char(_)
            | String(_)
            | Unit
            | Float(_)
            | Range { .. } => {}
            Or { patterns } => patterns.iter_mut().for_each(|it| self.pattern(it)),
            Variant { name, args } => {
                self.name(name);
                args.iter_mut().for_each(|arg| self.pattern(arg));
            }
            Struct { name, fields, .. } => {
                self.name(name);
                for field in fields {
                    self.pattern(&mut field.pattern);
                }
            }
            Binding { pattern, .. } => self.pattern(pattern),
        }
    }
}
