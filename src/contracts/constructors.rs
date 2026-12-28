//! The checks of invariants where a program makes a value.
//!
//! Each literal of a struct with an invariant becomes a call of the function that checks
//! the invariant and builds the value. A constructor of a type with a condition is such a
//! literal too. This holds for the code of a function and for each clause that the program
//! checks: `requires Port(n) > 1024` makes a `Port`.

use std::collections::{BTreeMap, BTreeSet};

use super::{invariant_helper_name, IdAlloc, InvariantSpec};
use crate::ir;

/// The structs whose literals have a check.
pub(super) struct Constructors {
    /// The fields of each struct in the order of its declaration.
    fields: BTreeMap<String, Vec<String>>,
    /// The literals that need no check.
    proved: BTreeSet<ir::NodeId>,
}

impl Constructors {
    pub(super) fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    pub(super) fn of(
        specs: &BTreeMap<String, InvariantSpec>,
        proved: BTreeSet<ir::NodeId>,
    ) -> Self {
        let fields = specs.iter().map(|(name, spec)| {
            let fields = spec.fields.iter().map(|field| field.name.clone());
            (name.clone(), fields.collect())
        });
        Self {
            fields: fields.collect(),
            proved,
        }
    }

    /// Adds the checks to the literals in `block`.
    pub(super) fn check_in_block(&self, block: &mut ir::Block, alloc: &mut IdAlloc) {
        for stmt in &mut block.stmts {
            match stmt {
                ir::Stmt::Let { expr, .. }
                | ir::Stmt::Assign { expr, .. }
                | ir::Stmt::Expr { expr, .. }
                | ir::Stmt::Assert { expr, .. } => {
                    self.check_in(expr, alloc);
                }
                ir::Stmt::Return {
                    expr: Some(expr), ..
                } => self.check_in(expr, alloc),
                ir::Stmt::Return { expr: None, .. } => {}
            }
        }
        if let Some(tail) = &mut block.tail {
            self.check_in(tail, alloc);
        }
    }

    /// Adds the checks to `expr` and the literals in it.
    pub(super) fn check_in(&self, expr: &mut ir::Expr, alloc: &mut IdAlloc) {
        match &mut expr.kind {
            ir::ExprKind::Call { callee, args, .. } => {
                self.check_in(callee, alloc);
                for arg in args {
                    self.check_in(arg, alloc);
                }
            }
            ir::ExprKind::TemplateLiteral { args, .. } => {
                for arg in args {
                    self.check_in(arg, alloc);
                }
            }
            ir::ExprKind::Closure { body, .. } => {
                self.check_in_block(body, alloc);
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.check_in(cond, alloc);
                self.check_in_block(then_block, alloc);
                self.check_in_block(else_block, alloc);
            }
            ir::ExprKind::While { cond, body, .. } => {
                self.check_in(cond, alloc);
                self.check_in_block(body, alloc);
            }
            ir::ExprKind::Loop { body, .. } => {
                self.check_in_block(body, alloc);
            }
            ir::ExprKind::Break { expr, .. } | ir::ExprKind::Return { expr } => {
                if let Some(expr) = expr {
                    self.check_in(expr, alloc);
                }
            }
            ir::ExprKind::Continue { .. } => {}
            ir::ExprKind::Match { expr, arms } => {
                self.check_in(expr, alloc);
                for arm in arms {
                    for expr in arm.guard.iter_mut().chain([&mut arm.body]) {
                        self.check_in(expr, alloc);
                    }
                }
            }
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.check_in(lhs, alloc);
                self.check_in(rhs, alloc);
            }
            ir::ExprKind::Unary { expr, .. } => {
                self.check_in(expr, alloc);
            }
            ir::ExprKind::Borrow { expr, .. } => {
                self.check_in(expr, alloc);
            }
            ir::ExprKind::Await { expr } => {
                self.check_in(expr, alloc);
            }
            ir::ExprKind::Try { expr } => {
                self.check_in(expr, alloc);
            }
            ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
                self.check_in_block(block, alloc);
            }
            ir::ExprKind::StructInit { name, fields } => {
                for (_, value, _) in fields.iter_mut() {
                    self.check_in(value, alloc);
                }
                if self.proved.contains(&expr.node) {
                    return;
                }
                let Some(fields_in_order) = self.fields.get(name) else {
                    return;
                };
                let mut args = Vec::new();
                for field_name in fields_in_order {
                    let Some((_, value, _)) = fields.iter().find(|(name, _, _)| name == field_name)
                    else {
                        return;
                    };
                    args.push(value.clone());
                }
                let helper = invariant_helper_name(name);
                expr.kind = ir::ExprKind::Call {
                    is_path: false,
                    callee: Box::new(ir::Expr {
                        node: ir::NodeId(alloc.next_node()),
                        kind: ir::ExprKind::Var(helper),
                        span: expr.span,
                    }),
                    args,
                    arg_names: Vec::new(),
                    type_args: Vec::new(),
                    symbol: None,
                };
            }
            ir::ExprKind::FieldAccess { base, .. } => {
                self.check_in(base, alloc);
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
}
