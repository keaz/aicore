//! Each map_next or set_next snapshots the remaining collection. A loop that
//! only accumulates integers can take one snapshot and still remove each item
//! at the same point. This is advice for the full ownership report.

use std::collections::HashMap;

use super::{DrainEntry, FrontendOutput, Range};
use crate::ast::{BinOp, LET_ELSE_BINDING};
use crate::const_eval::IntKind;
use crate::cost::places::Lines;
use crate::ir::{Block, Expr, ExprKind, Function, PatternKind, Stmt, SymbolId};
use crate::totality::{for_each_child, Child};

/// Resolve the calls by symbol. A function of the program can have the same name.
pub(super) struct Finder<'a> {
    front: &'a FrontendOutput,
    calls: HashMap<SymbolId, (&'a str, &'a str)>,
}

impl<'a> Finder<'a> {
    pub fn new(front: &'a FrontendOutput) -> Self {
        let mut calls = HashMap::new();
        for (item, path) in front.ir.items.iter().zip(&front.item_modules) {
            let Some([root, module]) = path.as_deref() else {
                continue;
            };
            if root == "std" && matches!(module.as_str(), "map" | "set" | "iterator") {
                for function in item.functions() {
                    calls.insert(function.symbol, (module.as_str(), function.name.as_str()));
                }
            }
        }
        Self { front, calls }
    }

    pub fn of(&self, function: &Function, lines: &Lines) -> Vec<DrainEntry> {
        // Qualified calls in the replacement must still name the standard library.
        if function.params.iter().any(|it| it.name == "std") {
            return Vec::new();
        }
        let statements = &function.body.stmts;
        statements
            .iter()
            .enumerate()
            .filter_map(|(index, statement)| {
                let Stmt::Expr { expr, .. } = statement else {
                    return None;
                };
                self.drain(expr, &statements[..index], lines)
            })
            .collect()
    }

    fn call<'e>(&self, expr: &'e Expr) -> Option<((&'a str, &'a str), &'e [Expr])> {
        let ExprKind::Call {
            symbol: Some(symbol),
            args,
            arg_names,
            ..
        } = &expr.kind
        else {
            return None;
        };
        if arg_names.iter().any(Option::is_some) {
            return None;
        }
        Some((*self.calls.get(symbol)?, args))
    }

    fn drain(&self, expr: &Expr, before: &[Stmt], lines: &Lines) -> Option<DrainEntry> {
        let ExprKind::Loop { body, label: None } = &expr.kind else {
            return None;
        };
        let [Stmt::Let {
            name: step,
            expr: call,
            mutable: false,
            pattern: None,
            ..
        }, Stmt::Assign {
            target: collection,
            path,
            op: None,
            expr: rest,
            ..
        }, Stmt::Let {
            name: item,
            expr: guard,
            mutable: false,
            pattern: None,
            span,
            ..
        }, updates @ ..] = body.stmts.as_slice()
        else {
            return None;
        };
        let (("iterator", next), [value]) = self.call(call)? else {
            return None;
        };
        let ty = self.front.typecheck.expr_types.get(&value.node)?.as_str();
        let (module, new, insert, snapshot, remove, key) = match (next, ty) {
            ("map_next", "Map[Int, Int]") => (
                "map",
                "new_map",
                "insert",
                "entries",
                "remove",
                format!("{item}.key"),
            ),
            ("set_next", "Set[Int]") => (
                "set",
                "new_set",
                "add",
                "to_vec",
                "discard",
                item.to_string(),
            ),
            _ => return None,
        };
        if !var(value, collection)
            || !path.is_empty()
            || !field(rest, step, "iter")
            || !stop_on_none(guard, step, item)
            || item == collection
            || item == "std"
            || body.tail.is_some()
            || !updates.iter().all(|s| self.accumulates(s, before, item))
        {
            return None;
        }
        // Require a local owner made here. Before the loop it may be filled,
        // but it must never escape to another binding, a closure or a call.
        let init = before
            .iter()
            .rposition(|s| matches!(s, Stmt::Let {name,..} if name == collection))?;
        let Stmt::Let {
            mutable: true,
            pattern: None,
            expr: initial,
            ..
        } = &before[init]
        else {
            return None;
        };
        if !matches!(self.call(initial), Some((name, [])) if name == (module, new))
            || before.iter().any(
                |s| matches!(s, Stmt::Let {name,pattern,..} if name == "std" || pattern.is_some()),
            )
            || !before[init + 1..]
                .iter()
                .all(|s| self.fill(s, collection, (module, insert)))
        {
            return None;
        }

        // Keep the body, including comments and indentation. If the steps
        // that would go away have comments, leave those to a person too.
        let text = lines.text();
        let header = text.get(expr.span.start..span.end)?;
        if !header.starts_with("loop") || header.contains("//") || header.contains("/*") {
            return None;
        }
        let (line, column) = lines.position(expr.span.start);
        let (end_line, end_column) = lines.position(expr.span.end);
        let at_line = text[..expr.span.start].rsplit('\n').next()?;
        let indent = &at_line[..at_line.len() - at_line.trim_start().len()];
        let newline = if header.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let suffix = text.get(span.end..expr.span.end)?;
        let suggestion = format!(
            "for {item} in std.{module}.{snapshot}({collection}) {{{newline}\
             {indent}    {collection} = std.{module}.{remove}({collection}, {key});{suffix}"
        );
        Some(DrainEntry {
            collection: collection.clone(),
            next: next.to_string(),
            span: Range {
                line,
                column,
                end_line,
                end_column,
            },
            suggestion,
        })
    }

    /// Only a direct insertion can use the collection while it is being filled.
    fn fill(&self, stmt: &Stmt, owner: &str, insert: (&str, &str)) -> bool {
        let expr = match stmt {
            Stmt::Assign {
                target,
                path,
                op: None,
                expr,
                ..
            } if target == owner && path.is_empty() => {
                return matches!(self.call(expr), Some((name, [first, rest @ ..])) if name == insert
                    && var(first, owner) && rest.iter().all(|it| self.fill_expression(it, owner, insert)));
            }
            Stmt::Assign {
                target, path, expr, ..
            } if target != owner && path.is_empty() => expr,
            Stmt::Let {
                name,
                pattern: None,
                expr,
                ..
            } if name != owner => expr,
            Stmt::Expr { expr, .. } => expr,
            _ => return false,
        };
        self.fill_expression(expr, owner, insert)
    }

    fn fill_expression(&self, expr: &Expr, owner: &str, insert: (&str, &str)) -> bool {
        if var(expr, owner) || matches!(expr.kind, ExprKind::Closure { .. }) {
            return false;
        }
        let mut safe = true;
        for_each_child(expr, &mut |child| {
            safe &= match child {
                Child::Expr(e) => self.fill_expression(e, owner, insert),
                Child::Block(b) => {
                    b.stmts.iter().all(|s| self.fill(s, owner, insert))
                        && b.tail
                            .as_deref()
                            .is_none_or(|e| self.fill_expression(e, owner, insert))
                }
            };
        });
        safe
    }

    /// No calls, reads of the collection, changes of control flow or values
    /// with a destructor. The target is an ordinary local integer.
    fn accumulates(&self, stmt: &Stmt, before: &[Stmt], item: &str) -> bool {
        let Stmt::Assign {
            target,
            path,
            op: None | Some(BinOp::Add),
            expr,
            ..
        } = stmt
        else {
            return false;
        };
        if !path.is_empty() || !scalar(expr, item, target) {
            return false;
        }
        let local = before
            .iter()
            .rev()
            .find(|s| matches!(s, Stmt::Let {name,..} if name == target));
        matches!(local, Some(Stmt::Let {mutable:true, pattern:None, expr: init,..})
            if self.front.ir.integer_types.get(&init.node) == Some(&IntKind::INT))
    }
}

fn var(expr: &Expr, name: &str) -> bool {
    matches!(&expr.kind, ExprKind::Var(it) if it == name)
}

fn field(expr: &Expr, name: &str, member: &str) -> bool {
    matches!(&expr.kind, ExprKind::FieldAccess {base,field} if field == member && var(base,name))
}

fn scalar(expr: &Expr, item: &str, target: &str) -> bool {
    match &expr.kind {
        ExprKind::Int(..) => true,
        ExprKind::Binary {
            op: BinOp::Add | BinOp::Sub | BinOp::Mul,
            lhs,
            rhs,
        } => scalar(lhs, item, target) && scalar(rhs, item, target),
        _ => {
            var(expr, target)
                || var(expr, item)
                || field(expr, item, "key")
                || field(expr, item, "value")
        }
    }
}

/// The exact lowering of let Some(item) = step.item else { break; }.
fn stop_on_none(expr: &Expr, step: &str, item: &str) -> bool {
    let ExprKind::Match { expr, arms } = &expr.kind else {
        return false;
    };
    let [some, other] = arms.as_slice() else {
        return false;
    };
    let PatternKind::Variant { name, args } = &some.pattern.kind else {
        return false;
    };
    let ExprKind::Block {
        block: Block { stmts, tail, .. },
    } = &other.body.kind
    else {
        return false;
    };
    let exit = match (stmts.as_slice(), tail.as_deref()) {
        ([Stmt::Expr { expr, .. }], None) | ([], Some(expr)) => expr,
        _ => return false,
    };
    field(expr, step, "item")
        && name == "Some"
        && some.guard.is_none()
        && other.guard.is_none()
        && matches!(args.as_slice(), [arg] if matches!(&arg.kind,PatternKind::Var(n) if n == item))
        && var(&some.body, item)
        && matches!(&other.pattern.kind, PatternKind::Var(n) if n == LET_ELSE_BINDING)
        && matches!(
            exit.kind,
            ExprKind::Break {
                expr: None,
                label: None
            }
        )
}
