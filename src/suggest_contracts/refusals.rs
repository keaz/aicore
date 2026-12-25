//! What a function refuses: the conditions for which it always panics, or returns `Err`
//! or `None`.
//!
//! The walk goes from the start of the body along the code that runs in each call. It
//! goes into a branch only when the other branches fail, and it ends where the function
//! can return a value. So a call for which a found condition is false never gives a
//! result, and a `requires` clause with the condition refuses no good argument.

use std::collections::{BTreeMap, BTreeSet};

use super::{returned_by_expr, Returned};
use crate::ast::{BinOp, UnaryOp};
use crate::driver::FrontendOutput;
use crate::ir::{self, Block, Expr, ExprKind, Function, Stmt};
use crate::ownership::visit_expr;

/// How a function gives no result. The later ones say less about a wrong argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Failure {
    Assert,
    Panic,
    Err,
    None,
}

impl Failure {
    pub(super) fn confidence(self) -> f64 {
        match self {
            Failure::Assert => 0.95,
            Failure::Panic => 0.85,
            // Such a function can report bad input itself.
            Failure::Err | Failure::None => 0.45,
        }
    }

    pub(super) fn reason(self) -> &'static str {
        match self {
            Failure::Assert => "function asserts this condition",
            Failure::Panic => "function panics when this is false",
            Failure::Err => "function returns `Err` when this is false",
            Failure::None => "function returns `None` when this is false",
        }
    }
}

/// A condition that holds in each call with a result.
pub(super) struct Needed {
    pub(super) condition: Expr,
    pub(super) failure: Failure,
}

/// What the type checker knows about the expressions of a function, by their places in
/// the source. The analysis has a program of its own, as it is written.
#[derive(Default)]
struct Checked {
    /// Whether the values of an expression have an order without gaps: `a <= b` is
    /// `!(a > b)`. A `Float` can be NaN.
    has_order: BTreeMap<(usize, usize), bool>,
    /// The calls of functions with the effect `panic`, and those of `unreachable`.
    panics: BTreeSet<(usize, usize)>,
}

/// What the program knows about its functions.
pub(super) struct Callees<'a> {
    front: &'a FrontendOutput,
    /// The functions with the effect `panic`.
    can_panic: BTreeSet<ir::SymbolId>,
    plain_types: BTreeMap<ir::NodeId, &'static str>,
}

fn place(expr: &Expr) -> (usize, usize) {
    (expr.span.start, expr.span.end)
}

impl<'a> Callees<'a> {
    pub(super) fn new(front: &'a FrontendOutput) -> Self {
        let functions = front.ir.items.iter().flat_map(|item| match item {
            ir::Item::Function(function) => std::slice::from_ref(function),
            ir::Item::Impl(def) => &def.methods,
            _ => &[],
        });
        let can_panic = functions.filter(|it| it.effects.iter().any(|effect| effect == "panic"));
        Self {
            front,
            can_panic: can_panic.map(|it| it.symbol).collect(),
            plain_types: front.typecheck.plain_expr_types.iter().copied().collect(),
        }
    }

    fn checked(&self, function: &Function) -> Checked {
        let mut checked = Checked::default();
        let mut visit = |expr: &Expr| {
            let is_integer = self.front.ir.integer_types.contains_key(&expr.node);
            let plain = self.plain_types.get(&expr.node);
            let has_order = is_integer || matches!(plain, Some(&"Char" | &"String"));
            let known = checked.has_order.entry(place(expr));
            *known.or_insert(true) &= has_order;
            if let ExprKind::Call { symbol, .. } = &expr.kind {
                let is_never = self.front.typecheck.expr_types.get(&expr.node);
                let is_never = is_never.is_some_and(|ty| ty == "!");
                if is_never || symbol.is_some_and(|symbol| self.can_panic.contains(&symbol)) {
                    checked.panics.insert(place(expr));
                }
            }
        };
        visit_block(&function.body, &mut visit);
        checked
    }
}

fn visit_block(block: &Block, visit: &mut dyn FnMut(&Expr)) {
    for stmt in &block.stmts {
        match stmt {
            Stmt::Let { expr, .. }
            | Stmt::Assign { expr, .. }
            | Stmt::Expr { expr, .. }
            | Stmt::Assert { expr, .. } => visit_expr(expr, visit),
            Stmt::Return { expr, .. } => expr.iter().for_each(|expr| visit_expr(expr, visit)),
        }
    }
    block.tail.iter().for_each(|tail| visit_expr(tail, visit));
}

/// The conditions that `function` needs. `written` is the function as in the source, and
/// `checked` the one of the compiler. `references` are the parameters that a call can
/// change for the caller.
pub(super) fn needed(
    callees: &Callees,
    checked: &Function,
    written: &Function,
    references: &BTreeSet<&str>,
) -> Vec<Needed> {
    let types = &callees.front.ir.types;
    let result = types.iter().find(|ty| ty.id == checked.ret_type);
    let result = result.map_or("", |ty| ty.repr.as_str());
    let mut walk = Walk {
        checked: callees.checked(checked),
        returns_err: result.starts_with("Result["),
        returns_none: result.starts_with("Option["),
        references,
        is_changed: false,
        needed: Vec::new(),
    };
    walk.block(&written.body, true);
    walk.needed
}

struct Walk<'a> {
    checked: Checked,
    returns_err: bool,
    returns_none: bool,
    references: &'a BTreeSet<&'a str>,
    /// The code so far can have changed what is behind one of `references`.
    is_changed: bool,
    needed: Vec<Needed>,
}

impl Walk<'_> {
    /// `is_result` says whether the value of the block is the one of the function. Gives
    /// false when the function can end before the end of the block.
    fn block(&mut self, block: &Block, is_result: bool) -> bool {
        for stmt in &block.stmts {
            let goes_on = match stmt {
                Stmt::Let { expr, .. } => {
                    let goes_on = self.expr(expr, false);
                    // The new name can be another one for the same value.
                    self.is_changed |= self.names_reference(expr);
                    goes_on
                }
                Stmt::Assign { expr, .. } | Stmt::Expr { expr, .. } => {
                    let goes_on = self.expr(expr, false);
                    self.is_changed |= self.changes_reference(expr);
                    goes_on
                }
                Stmt::Return { expr, .. } => {
                    if let Some(expr) = expr {
                        self.expr(expr, true);
                    }
                    false
                }
                Stmt::Assert { expr, .. } => {
                    self.need(expr.clone(), Failure::Assert);
                    true
                }
            };
            if !goes_on {
                return false;
            }
        }
        block.tail.iter().all(|tail| self.expr(tail, is_result))
    }

    fn expr(&mut self, expr: &Expr, is_result: bool) -> bool {
        match &expr.kind {
            ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                if self.can_return(cond) {
                    return false;
                }
                let is_changed = self.is_changed || self.changes_reference(cond);
                let then_fails = self.block_fails(then_block, is_result);
                let else_fails = self.block_fails(else_block, is_result);
                match (then_fails, else_fails) {
                    (Some(failure), None) => {
                        let condition = self.opposite(cond);
                        self.need(condition, failure);
                        self.is_changed = is_changed;
                        self.block(else_block, is_result)
                    }
                    (None, Some(failure)) => {
                        self.need((**cond).clone(), failure);
                        self.is_changed = is_changed;
                        self.block(then_block, is_result)
                    }
                    // The function always fails here, so no argument is a good one.
                    (Some(_), Some(_)) => false,
                    (None, None) => !self.can_return(expr),
                }
            }
            ExprKind::Block { block } | ExprKind::UnsafeBlock { block } => {
                self.block(block, is_result)
            }
            ExprKind::Return { expr } => {
                if let Some(expr) = expr {
                    self.expr(expr, true);
                }
                false
            }
            ExprKind::Call { args, .. } if self.is_call_of(expr, &["assert", "assert_msg"]) => {
                let is_plain = !self.can_return(expr);
                if let (Some(condition), true) = (args.first(), is_plain) {
                    self.need(condition.clone(), Failure::Assert);
                }
                is_plain
            }
            _ => !self.can_return(expr),
        }
    }

    fn need(&mut self, condition: Expr, failure: Failure) {
        if self.is_changed && self.names_reference(&condition) {
            return;
        }
        self.needed.push(Needed { condition, failure });
    }

    fn names_reference(&self, expr: &Expr) -> bool {
        let mut found = false;
        visit_expr(expr, &mut |expr| {
            found |= matches!(&expr.kind, ExprKind::Var(name) if self.references.contains(name.as_str()));
        });
        found
    }

    /// Whether `expr` can change what is behind one of `references`: it has a call or a
    /// `&mut` with it. The analysis leaves out each name that the function assigns.
    fn changes_reference(&self, expr: &Expr) -> bool {
        let mut found = false;
        visit_expr(expr, &mut |expr| {
            let is_use = matches!(
                expr.kind,
                ExprKind::Call { .. } | ExprKind::Borrow { mutable: true, .. }
            );
            found |= is_use && self.names_reference(expr);
        });
        found
    }

    /// Whether `expr` can end the function with a result.
    fn can_return(&self, expr: &Expr) -> bool {
        let mut returned = Vec::new();
        returned_by_expr(expr, &mut returned);
        returned.into_iter().any(|returned| match returned {
            Returned::Expr(expr) => self.fails(expr, true).is_none(),
            Returned::Unit => true,
            Returned::Error => false,
        })
    }

    fn block_fails(&self, block: &Block, is_result: bool) -> Option<Failure> {
        for stmt in &block.stmts {
            let expr = match stmt {
                Stmt::Return { expr, .. } => return self.fails(expr.as_ref()?, true),
                Stmt::Let { expr, .. } | Stmt::Assign { expr, .. } | Stmt::Expr { expr, .. } => {
                    expr
                }
                Stmt::Assert { .. } => continue,
            };
            if let Some(failure) = self.fails(expr, false) {
                return Some(failure);
            }
            if self.can_return(expr) {
                return None;
            }
        }
        self.fails(block.tail.as_ref()?, is_result)
    }

    /// How the function ends without a result each time that `expr` runs.
    fn fails(&self, expr: &Expr, is_result: bool) -> Option<Failure> {
        match &expr.kind {
            ExprKind::Return { expr } => self.fails(expr.as_ref()?, true),
            ExprKind::Block { block } | ExprKind::UnsafeBlock { block } => {
                self.block_fails(block, is_result)
            }
            ExprKind::If {
                cond,
                then_block,
                else_block,
            } if !self.can_return(cond) => {
                let first = self.block_fails(then_block, is_result)?;
                Some(first.max(self.block_fails(else_block, is_result)?))
            }
            ExprKind::Match { expr, arms } if !self.can_return(expr) => {
                let guards = arms.iter().filter_map(|arm| arm.guard.as_ref());
                if guards.into_iter().any(|guard| self.can_return(guard)) {
                    return None;
                }
                let failures = arms.iter().map(|arm| self.fails(&arm.body, is_result));
                let failures = failures.collect::<Option<Vec<_>>>()?;
                failures.into_iter().max()
            }
            ExprKind::Var(name) if name == "None" => {
                (is_result && self.returns_none).then_some(Failure::None)
            }
            ExprKind::Call { callee, args, .. } => {
                if args.iter().any(|arg| self.can_return(arg)) {
                    return None;
                }
                if self.is_call_of(expr, &["panic", "unreachable"]) {
                    return Some(Failure::Panic);
                }
                let is_err = matches!(&callee.kind, ExprKind::Var(name) if name == "Err");
                (is_err && is_result && self.returns_err).then_some(Failure::Err)
            }
            _ => None,
        }
    }

    /// Whether `expr` calls a function that can panic and has one of the names.
    fn is_call_of(&self, expr: &Expr, names: &[&str]) -> bool {
        let ExprKind::Call { callee, .. } = &expr.kind else {
            return false;
        };
        let name = match &callee.kind {
            ExprKind::Var(name) => name.rsplit("::").next().unwrap_or(name),
            ExprKind::FieldAccess { field, .. } => field,
            _ => return false,
        };
        names.contains(&name) && self.checked.panics.contains(&place(expr))
    }

    /// The condition that is true when `expr` is false, without a `!` where possible.
    fn opposite(&self, expr: &Expr) -> Expr {
        let with = |kind| Expr {
            kind,
            ..expr.clone()
        };
        let not = || {
            with(ExprKind::Unary {
                op: UnaryOp::Not,
                expr: Box::new(expr.clone()),
            })
        };
        let ExprKind::Binary { op, lhs, rhs } = &expr.kind else {
            return match &expr.kind {
                ExprKind::Unary {
                    op: UnaryOp::Not,
                    expr,
                } => (**expr).clone(),
                _ => not(),
            };
        };
        let has_order = |expr: &Expr| self.checked.has_order.get(&place(expr)) == Some(&true);
        let has_order = has_order(lhs) || has_order(rhs);
        let parts = |op, lhs: Expr, rhs: Expr| {
            with(ExprKind::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            })
        };
        let op = match op {
            BinOp::And => return parts(BinOp::Or, self.opposite(lhs), self.opposite(rhs)),
            BinOp::Or => return parts(BinOp::And, self.opposite(lhs), self.opposite(rhs)),
            BinOp::Eq => BinOp::Ne,
            BinOp::Ne => BinOp::Eq,
            BinOp::Lt if has_order => BinOp::Ge,
            BinOp::Le if has_order => BinOp::Gt,
            BinOp::Gt if has_order => BinOp::Le,
            BinOp::Ge if has_order => BinOp::Lt,
            _ => return not(),
        };
        parts(op, (**lhs).clone(), (**rhs).clone())
    }
}
