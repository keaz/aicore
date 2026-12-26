//! Counters that need more than 100 years to overflow.
//!
//! `let mut lines = 0;` and `lines += 1;` in a loop can overflow, so no proof exists. But a
//! name that starts with a constant and that each pass of a loop changes by 1 needs more
//! than 100 years for that, with one pass each nanosecond. There is no useful code to write
//! against it, so the compiler accepts it, with these words. It is no proof: the check stays
//! in the program.
//!
//! The rule does not hold for a field or for a value behind a reference, because the
//! compiler does not see all changes of them.

use std::collections::{BTreeMap, BTreeSet};

use super::places::names_of_pattern;
use super::rounds::{change_of_expr, whole_number, Scope};
use crate::ast::BinOp;
use crate::ir;
use crate::totality::{for_each_child, Child, Operation};

/// The largest start of a counter. From here to the end of the type are 2^62 steps, which
/// need 146 years with one step each nanosecond.
const FARTHEST_START: i128 = 1 << 62;

/// The operations of `func` that change a counter by 1.
pub(super) fn steps_of_counters(func: &ir::Function, scope: &Scope) -> BTreeSet<Operation> {
    let mut names = Names {
        scope,
        bound: BTreeMap::new(),
        counters: BTreeSet::new(),
        changes: BTreeMap::new(),
        others: BTreeSet::new(),
    };
    for param in &func.params {
        names.bind(&param.name);
    }
    names.block(&func.body);
    let counters = names.counters.iter().filter(|name| {
        let is_only = names.bound.get(*name) == Some(&1);
        is_only && !names.others.contains(*name)
    });
    let mut steps = BTreeSet::new();
    for name in counters {
        let Some(of_name) = names.changes.get(name) else {
            continue;
        };
        let mut passes = Passes {
            steps: of_name,
            is_slow: true,
        };
        passes.block(&func.body);
        if passes.is_slow {
            steps.extend(of_name.iter().copied());
        }
    }
    steps
}

/// How the function uses its names.
struct Names<'s, 'p> {
    scope: &'s Scope<'p>,
    /// How many names of the function are the same.
    bound: BTreeMap<String, usize>,
    /// The names that start with a constant.
    counters: BTreeSet<String>,
    /// The operations that change a name by 1.
    changes: BTreeMap<String, BTreeSet<Operation>>,
    /// The names that something else changes too.
    others: BTreeSet<String>,
}

impl Names<'_, '_> {
    fn bind(&mut self, name: &str) {
        *self.bound.entry(name.to_string()).or_default() += 1;
    }

    fn bind_pattern(&mut self, pattern: &ir::Pattern) {
        let mut names = Vec::new();
        names_of_pattern(pattern, &mut names);
        names.iter().for_each(|(name, _)| self.bind(name));
    }

    /// Whether a counter can start with `expr`.
    fn is_start(&self, expr: &ir::Expr) -> bool {
        let constant = || match &expr.kind {
            // A local can have the name of a constant.
            ir::ExprKind::Var(name) if self.bound.contains_key(name) => None,
            _ => self.scope.constant(expr),
        };
        let value = whole_number(expr).or_else(constant);
        value.is_some_and(|value| value.abs() <= FARTHEST_START)
    }

    fn block(&mut self, block: &ir::Block) {
        for stmt in &block.stmts {
            match stmt {
                ir::Stmt::Let {
                    name,
                    mutable,
                    pattern,
                    expr,
                    ..
                } => {
                    self.bind(name);
                    if let Some(pattern) = pattern {
                        self.bind_pattern(pattern);
                    }
                    if *mutable && self.is_start(expr) {
                        self.counters.insert(name.clone());
                    }
                    self.expr(expr);
                }
                ir::Stmt::Assign {
                    target,
                    path,
                    op,
                    expr,
                    ..
                } => {
                    self.assign(target, path, *op, expr);
                    self.expr(expr);
                }
                ir::Stmt::Expr { expr, .. } | ir::Stmt::Assert { expr, .. } => self.expr(expr),
                ir::Stmt::Return { expr, .. } => expr.iter().for_each(|expr| self.expr(expr)),
            }
        }
        block.tail.iter().for_each(|tail| self.expr(tail));
    }

    fn assign(
        &mut self,
        target: &str,
        path: &[ir::PlaceProjection],
        op: Option<BinOp>,
        expr: &ir::Expr,
    ) {
        let step = match (op, &expr.kind) {
            _ if !path.is_empty() => None,
            (Some(op), _) if whole_number(expr) == Some(1) => {
                Some((op, Operation::Change(expr.node)))
            }
            (None, ir::ExprKind::Binary { op, lhs, rhs }) => {
                let is_name =
                    |it: &ir::Expr| matches!(&it.kind, ir::ExprKind::Var(name) if name == target);
                let is_one = |it: &ir::Expr| whole_number(it) == Some(1);
                let is_step =
                    is_name(lhs) && is_one(rhs) || *op == BinOp::Add && is_one(lhs) && is_name(rhs);
                is_step.then_some((*op, Operation::Value(expr.node)))
            }
            _ => None,
        };
        let kind = self.scope.integer_type(expr);
        // An unsigned type ends at 0.
        let has_room = |op| {
            kind.is_some_and(|kind| {
                kind.bits >= 64 && (op == BinOp::Add || op == BinOp::Sub && kind.signed)
            })
        };
        match step {
            Some((op, operation)) if has_room(op) => {
                let steps = self.changes.entry(target.to_string()).or_default();
                steps.insert(operation);
            }
            None if path.is_empty() && op.is_none() && self.is_start(expr) => {}
            _ => {
                self.others.insert(target.to_string());
            }
        }
    }

    fn expr(&mut self, expr: &ir::Expr) {
        match &expr.kind {
            ir::ExprKind::Closure { params, .. } => {
                params.iter().for_each(|param| self.bind(&param.name));
            }
            ir::ExprKind::Match { arms, .. } => {
                arms.iter().for_each(|arm| self.bind_pattern(&arm.pattern));
            }
            ir::ExprKind::Call { .. } | ir::ExprKind::Borrow { mutable: true, .. } => {
                change_of_expr(expr, self.scope, &mut self.others);
            }
            _ => {}
        }
        for_each_child(expr, &mut |child| match child {
            Child::Expr(expr) => self.expr(expr),
            Child::Block(block) => self.block(block),
        });
    }
}

/// Looks for a loop that changes a counter two times in one pass. LLVM would make one larger
/// step of them.
struct Passes<'c> {
    steps: &'c BTreeSet<Operation>,
    is_slow: bool,
}

/// The most steps on a way through a part of the function.
#[derive(Clone, Copy)]
struct Steps {
    /// On a way that goes on after the part. `None` when there is none.
    after: Option<usize>,
    /// On a way that leaves the part with `break`, `continue` or `return`.
    away: usize,
}

impl Steps {
    const NONE: Steps = Steps {
        after: Some(0),
        away: 0,
    };

    fn then(self, next: Steps) -> Steps {
        match self.after {
            None => self,
            Some(steps) => Steps {
                after: next.after.map(|after| steps + after),
                away: self.away.max(steps + next.away),
            },
        }
    }

    fn or(self, other: Steps) -> Steps {
        Steps {
            after: self.after.max(other.after),
            away: self.away.max(other.away),
        }
    }
}

impl Passes<'_> {
    fn step(&self, operation: Operation) -> Steps {
        Steps {
            after: Some(usize::from(self.steps.contains(&operation))),
            away: 0,
        }
    }

    fn block(&mut self, block: &ir::Block) -> Steps {
        let mut steps = Steps::NONE;
        for stmt in &block.stmts {
            let next = match stmt {
                ir::Stmt::Let { expr, .. }
                | ir::Stmt::Expr { expr, .. }
                | ir::Stmt::Assert { expr, .. } => self.expr(expr),
                ir::Stmt::Assign { expr, .. } => {
                    let step = self.step(Operation::Change(expr.node));
                    self.expr(expr).then(step)
                }
                ir::Stmt::Return { expr, .. } => {
                    let value = expr.as_ref().map_or(Steps::NONE, |expr| self.expr(expr));
                    leaving(value)
                }
            };
            steps = steps.then(next);
        }
        match &block.tail {
            Some(tail) => steps.then(self.expr(tail)),
            None => steps,
        }
    }

    fn expr(&mut self, expr: &ir::Expr) -> Steps {
        match &expr.kind {
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                let cond = self.expr(cond);
                let blocks = self.block(then_block).or(self.block(else_block));
                cond.then(blocks)
            }
            ir::ExprKind::Match { expr, arms } => {
                let mut before = self.expr(expr);
                let mut ends = Steps {
                    after: None,
                    away: 0,
                };
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        before = before.then(self.expr(guard));
                    }
                    ends = ends.or(before.then(self.expr(&arm.body)));
                }
                ends
            }
            ir::ExprKind::While { cond, body, .. } => {
                let pass = self.expr(cond).then(self.block(body));
                self.pass(pass)
            }
            ir::ExprKind::Loop { body, .. } => {
                let pass = self.block(body);
                self.pass(pass)
            }
            ir::ExprKind::Closure { body, .. } => {
                // It runs somewhere else.
                self.block(body);
                Steps::NONE
            }
            ir::ExprKind::Break { expr, .. } | ir::ExprKind::Return { expr } => {
                let value = expr.as_ref().map_or(Steps::NONE, |expr| self.expr(expr));
                leaving(value)
            }
            ir::ExprKind::Continue { .. } => leaving(Steps::NONE),
            _ => {
                let mut steps = Steps::NONE;
                for_each_child(expr, &mut |child| {
                    let next = match child {
                        Child::Expr(expr) => self.expr(expr),
                        Child::Block(block) => self.block(block),
                    };
                    steps = steps.then(next);
                });
                steps.then(self.step(Operation::Value(expr.node)))
            }
        }
    }

    fn pass(&mut self, pass: Steps) -> Steps {
        self.is_slow &= pass.away.max(pass.after.unwrap_or(0)) <= 1;
        Steps::NONE
    }
}

fn leaving(value: Steps) -> Steps {
    Steps {
        after: None,
        away: value.away.max(value.after.unwrap_or(0)),
    }
}
