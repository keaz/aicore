//! Syntactic facts behind the `diverge` effect and `total` functions
//! (VERIFY-T2, #487).
//!
//! - [`loop_never_exits`]: a `loop` (or `while true`) that no `break`,
//!   `return` or `?` can leave. Such a loop either runs forever or stops the
//!   program, so its function has the `diverge` effect.
//! - [`range_for_loop`]: the loop the parser builds for `for i in a..b` and
//!   `for i in a..=b`. Its counter only grows toward a fixed end, so the loop
//!   terminates when the body leaves the hidden counter alone.
//! - [`recursive_edges`]: calls between `total` functions that close a cycle
//!   in the call graph. Without a termination measure (`decreases`, see
//!   `contracts::measures`) a total function may not recurse.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::ast::{BinOp, UnaryOp};
use crate::diagnostics::Diagnostic;
use crate::ir;

/// Name prefixes of the hidden bindings of a desugared range `for` loop
/// (see `Parser::desugar_for_range`).
pub(crate) const RANGE_CUR_PREFIX: &str = "aic_for_range_cur_";
const RANGE_END_PREFIX: &str = "aic_for_range_end_";
const RANGE_DONE_PREFIX: &str = "aic_for_range_done_";

/// Code that can panic: an operation on integers, or one with a check at run time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Operation {
    /// By the node of the expression.
    Value(ir::NodeId),
    /// `place op= value`, by the node of the value.
    Change(ir::NodeId),
    /// A call of a function that checks its `requires` clauses, by the node of the call.
    Checked(ir::NodeId),
}

/// An error about a total function that the types alone do not settle.
/// `contracts::operations` looks at it again.
#[derive(Debug, Clone)]
pub struct OpenCheck {
    pub function: ir::SymbolId,
    pub subject: OpenSubject,
    pub span: crate::span::Span,
    /// The message of the error about it.
    pub message: String,
}

/// What can panic in a total function.
#[derive(Debug, Clone)]
pub enum OpenSubject {
    Operation {
        operation: Operation,
        /// The type of the operands and of the result.
        kind: crate::const_eval::IntKind,
        /// Message and help when only the divisor is settled: `MIN / -1` stays.
        with_divisor: Option<(String, String)>,
    },
    /// The invariant or the condition of the value that this expression makes.
    Made(ir::NodeId),
    /// The `requires` clauses of `callee`, at the call `node` if the program has one.
    Requires {
        callee: ir::SymbolId,
        node: Option<ir::NodeId>,
    },
    /// The `ensures` clauses of the function itself.
    Ensures,
}

impl OpenCheck {
    pub fn is_about(&self, diagnostic: &Diagnostic) -> bool {
        let is_there = |span: &crate::diagnostics::DiagnosticSpan| {
            (span.start, span.end) == (self.span.start, self.span.end)
        };
        diagnostic.message == self.message && diagnostic.spans.first().is_some_and(is_there)
    }
}

/// Whether a loop with this body can never be left by `break`, `return` or
/// `?`. Breaks that target a loop nested inside the body do not count;
/// closures are skipped because their `return` leaves only the closure.
pub fn loop_never_exits(body: &ir::Block) -> bool {
    let mut scan = ExitScan {
        nested_loops: 0,
        nested_labels: Vec::new(),
    };
    !scan.block(body)
}

struct ExitScan {
    /// Loops between the scanned loop and the current expression.
    nested_loops: usize,
    /// Labels of those nested loops.
    nested_labels: Vec<String>,
}

impl ExitScan {
    fn block(&mut self, block: &ir::Block) -> bool {
        block.stmts.iter().any(|stmt| self.stmt(stmt))
            || block.tail.as_deref().is_some_and(|tail| self.expr(tail))
    }

    fn stmt(&mut self, stmt: &ir::Stmt) -> bool {
        match stmt {
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Assign { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => self.expr(expr),
            ir::Stmt::Return { .. } => true,
        }
    }

    fn nested_loop(&mut self, label: Option<&String>, body: &ir::Block) -> bool {
        self.nested_loops += 1;
        if let Some(label) = label {
            self.nested_labels.push(label.clone());
        }
        let exits = self.block(body);
        if label.is_some() {
            self.nested_labels.pop();
        }
        self.nested_loops -= 1;
        exits
    }

    fn expr(&mut self, expr: &ir::Expr) -> bool {
        match &expr.kind {
            ir::ExprKind::Return { .. } | ir::ExprKind::Try { .. } => true,
            ir::ExprKind::Break { expr: value, label } => {
                let leaves = match label {
                    None => self.nested_loops == 0,
                    Some(label) => !self.nested_labels.contains(label),
                };
                leaves || value.as_deref().is_some_and(|value| self.expr(value))
            }
            ir::ExprKind::While { cond, body, label } => {
                self.expr(cond) || self.nested_loop(label.as_ref(), body)
            }
            ir::ExprKind::Loop { body, label } => self.nested_loop(label.as_ref(), body),
            ir::ExprKind::Closure { .. } => false,
            _ => {
                let mut exits = false;
                for_each_child(expr, &mut |child| {
                    if exits {
                        return;
                    }
                    exits = match child {
                        Child::Expr(expr) => self.expr(expr),
                        Child::Block(block) => self.block(block),
                    };
                });
                exits
            }
        }
    }
}

/// A sub-expression or sub-block of an expression.
pub enum Child<'a> {
    Expr(&'a ir::Expr),
    Block(&'a ir::Block),
}

/// Calls `f` on every direct sub-expression and sub-block of `expr`, in
/// source order. Closure bodies are included.
pub fn for_each_child<'a>(expr: &'a ir::Expr, f: &mut dyn FnMut(Child<'a>)) {
    match &expr.kind {
        ir::ExprKind::Int(..)
        | ir::ExprKind::Float(..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_)
        | ir::ExprKind::Continue { .. } => {}
        ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                f(Child::Expr(arg));
            }
        }
        ir::ExprKind::Call { callee, args, .. } => {
            f(Child::Expr(callee));
            for arg in args {
                f(Child::Expr(arg));
            }
        }
        ir::ExprKind::Closure { body, .. } => f(Child::Block(body)),
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            f(Child::Expr(cond));
            f(Child::Block(then_block));
            f(Child::Block(else_block));
        }
        ir::ExprKind::While { cond, body, .. } => {
            f(Child::Expr(cond));
            f(Child::Block(body));
        }
        ir::ExprKind::Loop { body, .. } => f(Child::Block(body)),
        ir::ExprKind::Break { expr, .. } | ir::ExprKind::Return { expr } => {
            if let Some(expr) = expr {
                f(Child::Expr(expr));
            }
        }
        ir::ExprKind::Match { expr, arms } => {
            f(Child::Expr(expr));
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    f(Child::Expr(guard));
                }
                f(Child::Expr(&arm.body));
            }
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            f(Child::Expr(lhs));
            f(Child::Expr(rhs));
        }
        ir::ExprKind::Unary { expr, .. }
        | ir::ExprKind::Borrow { expr, .. }
        | ir::ExprKind::Await { expr }
        | ir::ExprKind::Try { expr } => f(Child::Expr(expr)),
        ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
            f(Child::Block(block))
        }
        ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                f(Child::Expr(value));
            }
        }
        ir::ExprKind::FieldAccess { base, .. } => f(Child::Expr(base)),
    }
}

/// The loop that `for i in a..b` / `for i in a..=b` desugars to:
///
/// ```text
/// loop { if cur < end { let i = cur; cur = $for_range_step(cur); body } else { break } }
/// loop { if !done && cur <= end {
///            let i = cur; if cur == end { done = true } else { cur = $for_range_step(cur) }; body
///        } else { break } }
/// ```
///
/// The step runs only while `cur < end`, so it never passes the counter
/// type's maximum.
pub struct RangeForLoop<'a> {
    /// The hidden name of the counter.
    pub counter: String,
    /// The hidden name of the value after `..` or `..=`.
    pub end: String,
    pub is_inclusive: bool,
    /// The body as the source has it.
    pub body: &'a [ir::Stmt],
    pub tail: Option<&'a ir::Expr>,
    /// `true` when the body never assigns the hidden counter, end or done
    /// binding, so the counter strictly grows toward the fixed end and the
    /// loop terminates.
    pub terminates: bool,
}

/// Recognizes the loop body of a desugared range `for` loop.
pub fn range_for_loop(body: &ir::Block) -> Option<RangeForLoop<'_>> {
    let ([ir::Stmt::Expr { expr: step, .. }], None) = (body.stmts.as_slice(), &body.tail) else {
        return None;
    };
    let ir::ExprKind::If {
        cond,
        then_block,
        else_block,
    } = &step.kind
    else {
        return None;
    };
    if !else_block.stmts.is_empty()
        || !matches!(
            else_block.tail.as_deref().map(|tail| &tail.kind),
            Some(ir::ExprKind::Break {
                expr: None,
                label: None
            })
        )
    {
        return None;
    }
    let (cur, end, done) = range_condition(cond)?;
    let [ir::Stmt::Let { expr: bound, .. }, advance, user_body @ ..] = then_block.stmts.as_slice()
    else {
        return None;
    };
    if !is_var(bound, &cur) {
        return None;
    }
    match (advance, &done) {
        (ir::Stmt::Assign { .. }, None) if counter_step(advance, &cur) => {}
        (ir::Stmt::Expr { expr, .. }, Some(done)) => {
            let ir::ExprKind::If {
                cond,
                then_block: at_end,
                else_block: step_block,
            } = &expr.kind
            else {
                return None;
            };
            let ir::ExprKind::Binary {
                op: BinOp::Eq,
                lhs,
                rhs,
            } = &cond.kind
            else {
                return None;
            };
            let sets_done = matches!(
                at_end.stmts.as_slice(),
                [ir::Stmt::Assign { target, path, op: None, expr, .. }]
                    if target == done && path.is_empty() && matches!(expr.kind, ir::ExprKind::Bool(true))
            );
            let [step] = step_block.stmts.as_slice() else {
                return None;
            };
            if !is_var(lhs, &cur) || !is_var(rhs, &end) || !sets_done || !counter_step(step, &cur) {
                return None;
            }
        }
        _ => return None,
    }
    let is_inclusive = done.is_some();
    let mut hidden = BTreeSet::from([cur.clone(), end.clone()]);
    hidden.extend(done);
    let tail_assigns = then_block
        .tail
        .as_deref()
        .is_some_and(|tail| expr_assigns_any(tail, &hidden));
    let terminates = !user_body.iter().any(|stmt| stmt_assigns_any(stmt, &hidden)) && !tail_assigns;
    Some(RangeForLoop {
        counter: cur,
        end,
        is_inclusive,
        body: user_body,
        tail: then_block.tail.as_deref(),
        terminates,
    })
}

/// `cur < end`, `cur <= end`, or `!done && cur <= end`, with the hidden
/// names of a range `for` loop.
fn range_condition(cond: &ir::Expr) -> Option<(String, String, Option<String>)> {
    let ir::ExprKind::Binary { op, lhs, rhs } = &cond.kind else {
        return None;
    };
    match op {
        BinOp::Lt => {
            let (cur, end) = (var_name(lhs)?, var_name(rhs)?);
            hidden_pair(cur, end).map(|(cur, end)| (cur, end, None))
        }
        BinOp::And => {
            let ir::ExprKind::Unary {
                op: UnaryOp::Not,
                expr: done,
            } = &lhs.kind
            else {
                return None;
            };
            let done = var_name(done)?;
            let ir::ExprKind::Binary {
                op: BinOp::Le,
                lhs: cur,
                rhs: end,
            } = &rhs.kind
            else {
                return None;
            };
            let (cur, end) = hidden_pair(var_name(cur)?, var_name(end)?)?;
            done.starts_with(RANGE_DONE_PREFIX)
                .then(|| (cur, end, Some(done.to_string())))
        }
        _ => None,
    }
}

fn hidden_pair(cur: &str, end: &str) -> Option<(String, String)> {
    (cur.starts_with(RANGE_CUR_PREFIX) && end.starts_with(RANGE_END_PREFIX))
        .then(|| (cur.to_string(), end.to_string()))
}

/// Whether `stmt` is the counter step `cur = $for_range_step(cur)`.
fn counter_step(stmt: &ir::Stmt, cur: &str) -> bool {
    let ir::Stmt::Assign {
        target,
        path,
        op: None,
        expr,
        ..
    } = stmt
    else {
        return false;
    };
    let ir::ExprKind::Call { callee, args, .. } = &expr.kind else {
        return false;
    };
    target == cur
        && path.is_empty()
        && is_var(callee, crate::ast::FOR_RANGE_STEP_BUILTIN)
        && matches!(args.as_slice(), [arg] if is_var(arg, cur))
}

fn var_name(expr: &ir::Expr) -> Option<&str> {
    match &expr.kind {
        ir::ExprKind::Var(name) => Some(name),
        _ => None,
    }
}

fn is_var(expr: &ir::Expr, name: &str) -> bool {
    var_name(expr) == Some(name)
}

fn stmt_assigns_any(stmt: &ir::Stmt, names: &BTreeSet<String>) -> bool {
    match stmt {
        ir::Stmt::Assign { target, expr, .. } => {
            names.contains(target) || expr_assigns_any(expr, names)
        }
        ir::Stmt::Let { expr, .. }
        | ir::Stmt::Expr { expr, .. }
        | ir::Stmt::Assert { expr, .. } => expr_assigns_any(expr, names),
        ir::Stmt::Return { expr, .. } => expr
            .as_ref()
            .is_some_and(|expr| expr_assigns_any(expr, names)),
    }
}

fn block_assigns_any(block: &ir::Block, names: &BTreeSet<String>) -> bool {
    block.stmts.iter().any(|stmt| stmt_assigns_any(stmt, names))
        || block
            .tail
            .as_deref()
            .is_some_and(|tail| expr_assigns_any(tail, names))
}

fn expr_assigns_any(expr: &ir::Expr, names: &BTreeSet<String>) -> bool {
    let mut found = false;
    for_each_child(expr, &mut |child| {
        if found {
            return;
        }
        found = match child {
            Child::Expr(expr) => expr_assigns_any(expr, names),
            Child::Block(block) => block_assigns_any(block, names),
        };
    });
    found
}

/// Whether a loop body is the one the parser builds for `for x in items`
/// over an iterator: it starts with `let step = aic_for_next_iter(iter);`.
pub fn is_iterator_for_loop(body: &ir::Block) -> bool {
    matches!(
        body.stmts.first(),
        Some(ir::Stmt::Let { expr, .. })
            if matches!(
                &expr.kind,
                ir::ExprKind::Call { callee, .. }
                    if matches!(&callee.kind, ir::ExprKind::Var(name) if name == "aic_for_next_iter")
            )
    )
}

/// A call from one `total` function to another.
#[derive(Debug, Clone)]
pub struct TotalCallEdge {
    pub caller: ir::SymbolId,
    pub callee: ir::SymbolId,
    pub callee_name: String,
    pub file: String,
    pub span: crate::span::Span,
}

/// A call that closes a cycle of `total` functions, with the cycle's
/// function names starting and ending at the caller.
pub struct RecursiveCall<'a> {
    pub edge: &'a TotalCallEdge,
    pub cycle: Vec<String>,
}

/// The first call in each `total` function that closes a cycle of calls
/// between total functions, in caller order.
pub fn recursive_edges<'a>(
    edges: &'a [TotalCallEdge],
    names: &BTreeMap<ir::SymbolId, String>,
) -> Vec<RecursiveCall<'a>> {
    let mut graph: BTreeMap<ir::SymbolId, Vec<&TotalCallEdge>> = BTreeMap::new();
    for edge in edges {
        graph.entry(edge.caller).or_default().push(edge);
    }
    let ways = graph.iter().map(|(caller, edges)| {
        let callees = edges.iter().map(|edge| edge.callee);
        (*caller, callees.collect())
    });
    let ways = ways.collect();
    let name_of = |symbol: ir::SymbolId| {
        names
            .get(&symbol)
            .cloned()
            .unwrap_or_else(|| format!("<symbol {}>", symbol.0))
    };
    let mut found = Vec::new();
    for (caller, caller_edges) in &graph {
        for edge in caller_edges {
            let Some(path) = shortest_path(&ways, edge.callee, *caller) else {
                continue;
            };
            let mut cycle = vec![name_of(*caller)];
            cycle.extend(path.into_iter().map(name_of));
            found.push(RecursiveCall { edge, cycle });
            break;
        }
    }
    found
}

/// The symbols on the shortest call path from `from` to `to`, both
/// included.
pub(crate) fn shortest_path(
    ways: &BTreeMap<ir::SymbolId, Vec<ir::SymbolId>>,
    from: ir::SymbolId,
    to: ir::SymbolId,
) -> Option<Vec<ir::SymbolId>> {
    let mut previous: BTreeMap<ir::SymbolId, ir::SymbolId> = BTreeMap::new();
    let mut seen = BTreeSet::from([from]);
    let mut queue = VecDeque::from([from]);
    while let Some(node) = queue.pop_front() {
        if node == to {
            let mut path = vec![node];
            let mut current = node;
            while let Some(prev) = previous.get(&current) {
                path.push(*prev);
                current = *prev;
            }
            path.reverse();
            return Some(path);
        }
        for next in ways.get(&node).into_iter().flatten() {
            if seen.insert(*next) {
                previous.insert(*next, node);
                queue.push_back(*next);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{loop_never_exits, range_for_loop, recursive_edges, TotalCallEdge};
    use crate::ir;
    use std::collections::BTreeMap;

    fn first_loop_body(src: &str) -> ir::Block {
        let (program, diagnostics) = crate::parser::parse(src, "test.liy");
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let ir = crate::ir_builder::build(&program.expect("program"));
        let ir::Item::Function(func) = &ir.items[0] else {
            panic!("expected a function");
        };
        let mut found = None;
        find_loop(&func.body, &mut found);
        found.expect("loop")
    }

    fn find_loop(block: &ir::Block, found: &mut Option<ir::Block>) {
        let exprs = block
            .stmts
            .iter()
            .filter_map(|stmt| match stmt {
                ir::Stmt::Expr { expr, .. } | ir::Stmt::Let { expr, .. } => Some(expr),
                _ => None,
            })
            .chain(block.tail.as_deref());
        for expr in exprs {
            find_loop_in_expr(expr, found);
        }
    }

    fn find_loop_in_expr(expr: &ir::Expr, found: &mut Option<ir::Block>) {
        if found.is_some() {
            return;
        }
        match &expr.kind {
            ir::ExprKind::Loop { body, .. } | ir::ExprKind::While { body, .. } => {
                *found = Some(body.clone());
            }
            _ => super::for_each_child(expr, &mut |child| match child {
                super::Child::Expr(expr) => find_loop_in_expr(expr, found),
                super::Child::Block(block) => find_loop(block, found),
            }),
        }
    }

    #[test]
    fn loops_without_break_return_or_try_never_exit() {
        let body = first_loop_body("fn f() -> Int { loop { () } }");
        assert!(loop_never_exits(&body));
        // A break of a nested loop does not leave the outer loop.
        let body = first_loop_body("fn f() -> Int { loop { loop { break; }; } }");
        assert!(loop_never_exits(&body));
        // A `return` inside a closure leaves only the closure.
        let body =
            first_loop_body("fn f() -> Int { loop { let g = |x: Int| -> Int { return x; }; } }");
        assert!(loop_never_exits(&body));
    }

    #[test]
    fn break_return_try_and_outer_labels_exit() {
        for src in [
            "fn f() -> Int { loop { break 1 } }",
            "fn f() -> Int { loop { return 1; } }",
            "fn f(x: Option[Int]) -> Option[Int] { loop { let y = x?; } }",
            "fn f() -> Int { 'outer: loop { loop { break 'outer 1; } } }",
            "fn f() -> Int { loop { if true { break 2 } else { () }; } }",
        ] {
            let body = first_loop_body(src);
            assert!(!loop_never_exits(&body), "{src}");
        }
    }

    #[test]
    fn range_for_loops_are_recognized() {
        let body = first_loop_body("fn f() -> Int { for i in 0..10 { () }; 0 }");
        let range = range_for_loop(&body).expect("exclusive range loop");
        assert!(range.terminates);
        let body = first_loop_body("fn f() -> Int { for i in 0..=10 { () }; 0 }");
        let range = range_for_loop(&body).expect("inclusive range loop");
        assert!(range.terminates);
        // Assigning the hidden counter breaks the termination argument.
        let body =
            first_loop_body("fn f() -> Int { for i in 0..10 { aic_for_range_cur_0 = 0; }; 0 }");
        let range = range_for_loop(&body).expect("range loop");
        assert!(!range.terminates);
        // Other loops are not range loops.
        let body =
            first_loop_body("fn f() -> Int { let mut i = 0; while i < 3 { i = i + 1; }; i }");
        assert!(range_for_loop(&body).is_none());
    }

    #[test]
    fn recursive_edges_find_direct_and_mutual_recursion() {
        let edge = |caller: u32, callee: u32| TotalCallEdge {
            caller: ir::SymbolId(caller),
            callee: ir::SymbolId(callee),
            callee_name: format!("f{callee}"),
            file: "test.liy".to_string(),
            span: crate::span::Span::new(0, 0),
        };
        let names = (1..=4)
            .map(|id| (ir::SymbolId(id), format!("f{id}")))
            .collect::<BTreeMap<_, _>>();
        // f1 -> f1; f2 -> f3 -> f2; f4 -> f1 (not on a cycle itself).
        let edges = vec![edge(1, 1), edge(2, 3), edge(3, 2), edge(4, 1)];
        let found = recursive_edges(&edges, &names);
        let cycles = found
            .iter()
            .map(|call| call.cycle.join(" -> "))
            .collect::<Vec<_>>();
        assert_eq!(cycles, vec!["f1 -> f1", "f2 -> f3 -> f2", "f3 -> f2 -> f3"]);
    }
}
