//! A walk through the syntax tree for the passes that change its types and names.

use crate::ast;
use crate::span::Span;

/// Changes types and names. The other methods go through the parts of the tree.
pub(crate) trait ChangeTypes {
    fn ty(&mut self, ty: &mut ast::TypeExpr);

    /// The name in a pattern or in `Stack { n: 1 }`, or the one that a `let` binds.
    fn name(&mut self, name: &mut String, span: Span);

    /// The name of a value or a function: `n`, `Stack::make`.
    fn value(&mut self, name: &mut String, span: Span);

    /// The types and names of `func`, except for its type parameters.
    fn function(&mut self, func: &mut ast::Function) {
        for param in &mut func.params {
            self.ty(&mut param.ty);
        }
        self.ty(&mut func.ret_type);
        self.block(&mut func.body);
        for clause in func.requires.iter_mut().chain(&mut func.ensures) {
            self.expr(clause);
        }
    }

    fn block(&mut self, block: &mut ast::Block) {
        for stmt in &mut block.stmts {
            match stmt {
                ast::Stmt::Let {
                    name,
                    ty,
                    pattern,
                    expr,
                    span,
                    ..
                } => {
                    self.name(name, *span);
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

    fn expr(&mut self, expr: &mut ast::Expr) {
        use ast::ExprKind::*;
        let span = expr.span;
        match &mut expr.kind {
            Int(..) | Float(..) | Bool(_) | Char(_) | String(_) | Unit | Continue { .. } => {}
            Var(name) => self.value(name, span),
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
                self.name(name, span);
                fields.iter_mut().for_each(|(_, value, _)| self.expr(value));
            }
            FieldAccess { base, .. } => self.expr(base),
        }
    }

    fn pattern(&mut self, pattern: &mut ast::Pattern) {
        use ast::PatternKind::*;
        let span = pattern.span;
        match &mut pattern.kind {
            Wildcard | Var(_) | Int(..) | Bool(_) | Char(_) | String(_) | Unit | Float(_) => {}
            Range { start, end, .. } => {
                for bound in start.iter_mut().chain(end) {
                    if let ast::RangeBound::Const { name, span } = bound {
                        self.name(name, *span);
                    }
                }
            }
            Or { patterns } => patterns.iter_mut().for_each(|it| self.pattern(it)),
            Variant { name, args } => {
                self.name(name, span);
                args.iter_mut().for_each(|arg| self.pattern(arg));
            }
            Struct { name, fields, .. } => {
                self.name(name, span);
                for field in fields {
                    self.pattern(&mut field.pattern);
                }
            }
            Binding { pattern, .. } => self.pattern(pattern),
        }
    }
}
