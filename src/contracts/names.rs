//! Names in contract clauses. A clause names parameters, constants and functions
//! as the head of its function sees them. A check of an `ensures` clause runs
//! where the function returns, and there a local can hide such a name.

use std::collections::{BTreeMap, BTreeSet};

use crate::ir;
use crate::ownership::MovedParts;
use crate::type_names::generated_name;

/// Where an expression names a value that a call returns.
const RESULT: &str = "result";

/// Gives the locals of `body` that have a name of a clause another name.
/// `moves` has the names of the locals that move into each closure.
pub(super) fn free_names_of_clauses(
    body: &mut ir::Block,
    clauses: &[ir::Expr],
    moves: &mut BTreeMap<ir::NodeId, MovedParts>,
) {
    let mut names = BTreeSet::new();
    for clause in clauses {
        ir::visit_expr_mut(&mut clause.clone(), &mut |expr| {
            if let ir::ExprKind::Var(name) = &expr.kind {
                names.insert(name.clone());
            }
        });
    }
    let mut renaming = Renaming {
        locals: &names,
        scope: Vec::new(),
        moves: Some(moves),
        free: BTreeSet::new(),
    };
    renaming.block(body);
}

/// Calls the result of the function `name` in a clause.
pub(super) fn name_result(clause: &mut ir::Expr, name: &str) {
    let mut renaming = Renaming {
        locals: &BTreeSet::new(),
        scope: vec![(RESULT.to_string(), Some(name.to_string()))],
        moves: None,
        free: BTreeSet::new(),
    };
    renaming.expr(clause);
}

/// Gives the parameters that `clause` names the names of another function: `params` has
/// the old and the new name of each. A name that the clause binds itself changes when it
/// is one of the new names. Returns the other names that the clause uses.
pub(super) fn rename_params(
    clause: &mut ir::Expr,
    params: &[(String, String)],
) -> BTreeSet<String> {
    with_new_names(params, |renaming| renaming.expr(clause))
}

/// Does the same for the names that the body of a function uses.
pub(crate) fn rename_in_block(body: &mut ir::Block, params: &[(String, String)]) {
    with_new_names(params, |renaming| renaming.block(body));
}

/// The names that an item uses and does not bind itself, and the paths that start with
/// one, such as `util.half`. `scope` has the parameters or the fields.
pub(crate) fn free_paths<'i>(
    scope: impl Iterator<Item = &'i str>,
    exprs: impl Iterator<Item = &'i ir::Expr>,
    body: Option<&ir::Block>,
) -> BTreeSet<String> {
    let scope = scope.chain([RESULT]).map(|name| (name.to_string(), None));
    let mut renaming = Renaming {
        locals: &BTreeSet::new(),
        scope: scope.collect(),
        moves: None,
        free: BTreeSet::new(),
    };
    let mut exprs: Vec<_> = exprs.cloned().collect();
    let mut body = body.cloned();
    exprs.iter_mut().for_each(|expr| renaming.expr(expr));
    body.iter_mut().for_each(|body| renaming.block(body));
    let free = renaming.free;
    let mut paths = BTreeSet::new();
    let mut add = |expr: &mut ir::Expr| {
        let path = path_of(expr).filter(|path| free.contains(path[0]));
        paths.extend(path.map(|path| path.join(".")));
    };
    let exprs = exprs.iter_mut();
    exprs.for_each(|expr| ir::visit_expr_mut(expr, &mut add));
    let body = body.iter_mut();
    body.for_each(|body| ir::visit_block_mut(body, &mut add));
    paths
}

/// The parts of `util.half`.
fn path_of(expr: &ir::Expr) -> Option<Vec<&str>> {
    match &expr.kind {
        ir::ExprKind::Var(name) => Some(vec![name]),
        ir::ExprKind::FieldAccess { base, field } => {
            let mut path = path_of(base)?;
            path.push(field);
            Some(path)
        }
        _ => None,
    }
}

fn with_new_names(
    params: &[(String, String)],
    visit: impl FnOnce(&mut Renaming),
) -> BTreeSet<String> {
    let locals = params.iter().map(|(_, new)| new.clone()).collect();
    let scope = params.iter().cloned();
    let mut renaming = Renaming {
        locals: &locals,
        scope: scope.map(|(old, new)| (old, Some(new))).collect(),
        moves: None,
        free: BTreeSet::new(),
    };
    visit(&mut renaming);
    renaming.free
}

/// The uses of names in `clause` that the clause binds itself, and with
/// `has_result` those of the result.
pub(super) fn bound_in(clause: &ir::Expr, has_result: bool) -> BTreeSet<ir::NodeId> {
    let names_of = |clause: &mut ir::Expr| {
        let mut names = BTreeMap::new();
        ir::visit_expr_mut(clause, &mut |expr| {
            if let ir::ExprKind::Var(name) = &expr.kind {
                names.insert(expr.node, name.clone());
            }
        });
        names
    };
    let mut renamed = clause.clone();
    let before = names_of(&mut renamed);
    let result = has_result.then(|| (RESULT.to_string(), Some(format!("new {RESULT}"))));
    let mut renaming = Renaming {
        locals: &before.values().cloned().collect(),
        scope: result.into_iter().collect(),
        moves: None,
        free: BTreeSet::new(),
    };
    renaming.expr(&mut renamed);
    let after = names_of(&mut renamed);
    let changed = before
        .iter()
        .filter(|(node, name)| after.get(node) != Some(name));
    changed.map(|(node, _)| *node).collect()
}

struct Renaming<'n> {
    /// The locals that get a new name.
    locals: &'n BTreeSet<String>,
    /// The names in scope, the innermost last, each with its new name.
    scope: Vec<(String, Option<String>)>,
    moves: Option<&'n mut BTreeMap<ir::NodeId, MovedParts>>,
    /// The used names that nothing in scope has.
    free: BTreeSet<String>,
}

impl Renaming<'_> {
    fn used(&mut self, name: &mut String) {
        match self.scope.iter().rev().find(|(old, _)| old == name) {
            Some((_, new)) => *name = new.clone().unwrap_or_else(|| name.clone()),
            None => {
                self.free.insert(name.clone());
            }
        }
    }

    fn bound(&mut self, name: &mut String) {
        let new = self.locals.contains(name).then(|| generated_name(name, 1));
        let old = match &new {
            Some(new) => std::mem::replace(name, new.clone()),
            None => name.clone(),
        };
        self.scope.push((old, new));
    }

    fn scoped(&mut self, visit: impl FnOnce(&mut Self)) {
        let outside = self.scope.len();
        visit(self);
        self.scope.truncate(outside);
    }

    fn block(&mut self, block: &mut ir::Block) {
        self.scoped(|names| {
            for stmt in &mut block.stmts {
                match stmt {
                    ir::Stmt::Let { name, expr, .. } => {
                        names.expr(expr);
                        names.bound(name);
                    }
                    ir::Stmt::Assign { target, expr, .. } => {
                        names.used(target);
                        names.expr(expr);
                    }
                    ir::Stmt::Expr { expr, .. } | ir::Stmt::Assert { expr, .. } => names.expr(expr),
                    ir::Stmt::Return { expr, .. } => {
                        expr.iter_mut().for_each(|expr| names.expr(expr));
                    }
                }
            }
            if let Some(tail) = &mut block.tail {
                names.expr(tail);
            }
        });
    }

    fn pattern(&mut self, pattern: &mut ir::Pattern) {
        match &mut pattern.kind {
            ir::PatternKind::Var(name) => self.bound(name),
            ir::PatternKind::Binding { name, pattern } => {
                self.bound(name);
                self.pattern(pattern);
            }
            ir::PatternKind::Or { patterns } | ir::PatternKind::Variant { args: patterns, .. } => {
                patterns.iter_mut().for_each(|part| self.pattern(part));
            }
            ir::PatternKind::Struct { fields, .. } => {
                let fields = fields.iter_mut();
                fields.for_each(|field| self.pattern(&mut field.pattern));
            }
            ir::PatternKind::Wildcard
            | ir::PatternKind::Int(..)
            | ir::PatternKind::Bool(_)
            | ir::PatternKind::Char(_)
            | ir::PatternKind::String(_)
            | ir::PatternKind::Unit
            | ir::PatternKind::Float(_)
            | ir::PatternKind::Range { .. } => {}
        }
    }

    fn expr(&mut self, expr: &mut ir::Expr) {
        match &mut expr.kind {
            ir::ExprKind::Var(name) => self.used(name),
            ir::ExprKind::Closure { params, body, .. } => {
                self.captures(expr.node);
                self.scoped(|names| {
                    let params = params.iter_mut();
                    params.for_each(|param| names.bound(&mut param.name));
                    names.block(body);
                });
            }
            ir::ExprKind::Match { expr, arms } => {
                self.expr(expr);
                for arm in arms {
                    self.scoped(|names| {
                        names.pattern(&mut arm.pattern);
                        arm.guard.iter_mut().for_each(|guard| names.expr(guard));
                        names.expr(&mut arm.body);
                    });
                }
            }
            ir::ExprKind::Call {
                callee,
                args,
                symbol,
                ..
            } => {
                if !ir::names_function(callee, *symbol) {
                    self.expr(callee);
                }
                args.iter_mut().for_each(|arg| self.expr(arg));
            }
            ir::ExprKind::TemplateLiteral { args, .. } => {
                args.iter_mut().for_each(|arg| self.expr(arg));
            }
            ir::ExprKind::Loop { body, .. }
            | ir::ExprKind::UnsafeBlock { block: body }
            | ir::ExprKind::Block { block: body } => self.block(body),
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.expr(cond);
                self.block(then_block);
                self.block(else_block);
            }
            ir::ExprKind::While { cond, body, .. } => {
                self.expr(cond);
                self.block(body);
            }
            ir::ExprKind::Break { expr: value, .. } | ir::ExprKind::Return { expr: value } => {
                value.iter_mut().for_each(|value| self.expr(value));
            }
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ir::ExprKind::Unary { expr, .. }
            | ir::ExprKind::Borrow { expr, .. }
            | ir::ExprKind::Await { expr }
            | ir::ExprKind::Try { expr }
            | ir::ExprKind::FieldAccess { base: expr, .. } => self.expr(expr),
            ir::ExprKind::StructInit { fields, .. } => {
                let fields = fields.iter_mut();
                fields.for_each(|(_, value, _)| self.expr(value));
            }
            ir::ExprKind::Int(..)
            | ir::ExprKind::Float(..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit
            | ir::ExprKind::Continue { .. } => {}
        }
    }

    /// The names that move into the closure `node`.
    fn captures(&mut self, node: ir::NodeId) {
        let Some(moves) = self.moves.take() else {
            return;
        };
        if let Some(moved) = moves.get_mut(&node) {
            let paths = std::mem::take(moved).into_iter().map(|mut path| {
                path.iter_mut().take(1).for_each(|name| self.used(name));
                path
            });
            *moved = paths.collect();
        }
        self.moves = Some(moves);
    }
}
