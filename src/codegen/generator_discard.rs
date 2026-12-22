//! Cleanup of discarded values: `let _ = expr;` and `for _ in items`.
//!
//! `let _ = expr;` binds no name and moves no local. When the value needs
//! cleanup (its type has a `Drop` impl, or is a resource handle or a future),
//! there are two cases:
//!
//! - The value may still belong to a local that `expr` names: the local
//!   itself (`let _ = x;`), a part of it (`let _ = p.x;`), or the result of a
//!   call that received it (`let _ = map.insert(m, k, v);` returns `m`'s own
//!   handle). The local stays the owner, and its scope cleans it up.
//! - Otherwise the value is a temporary, which is cleaned up at the end of
//!   the statement.
//!
//! Which case holds can differ per branch (`let _ = if c { x } else { f() };`),
//! so each expression that can produce the value (a "leaf") decides on its
//! own. When the leaves disagree, a flag stored by the leaf that ran selects
//! the cleanup.

use super::*;

/// A local whose value an expression may return or contain.
#[derive(Debug, Clone)]
struct ValueSource {
    local: SourceLocal,
    /// Field path from the local, when the source is exactly that place.
    path: Vec<String>,
    /// The expression is the place itself, not a value computed from it.
    exact: bool,
    /// The local was captured by a closure, which copies it.
    captured: bool,
}

#[derive(Debug, Clone)]
enum SourceLocal {
    /// A local, parameter or pattern binding that exists before the
    /// discarded expression runs.
    Outer {
        ty: LType,
        symbol: Option<ir::SymbolId>,
    },
    /// A `let` inside the discarded expression.
    Inner(ir::SymbolId),
}

/// What a name bound inside the discarded expression stands for.
#[derive(Debug, Clone)]
enum InnerBinding {
    Let(ir::SymbolId),
    /// A pattern binding takes its value from the scrutinee's sources.
    Pattern(Vec<ValueSource>),
}

type InnerBindings = Vec<(String, InnerBinding)>;

/// An expression that can produce the discarded value.
#[derive(Debug, Clone, Default)]
struct DiscardLeaf {
    sources: Vec<ValueSource>,
    /// Locals passed to a future that the leaf awaits: the future's frame
    /// owns them and cleans them up.
    awaited: Vec<ValueSource>,
    /// A struct literal is always a new value.
    literal: bool,
}

/// The discarded expression code generation is working on.
#[derive(Debug, Clone, Default)]
pub(super) struct DiscardCtx {
    leaves: BTreeMap<ir::NodeId, DiscardLeaf>,
    /// The leaves and the `if`, `match` and block expressions around them.
    positions: BTreeSet<ir::NodeId>,
    /// `i1` slot, set when the leaf that ran left the value with a local.
    kept_slot: Option<String>,
    any_kept: bool,
    any_new: bool,
    /// Locals moved into a new value (`let _ = Holder { m: m };`).
    moved: BTreeSet<ir::SymbolId>,
}

impl DiscardCtx {
    /// Whether the value of `expr` is the discarded value.
    pub(super) fn is_value_position(&self, expr: &ir::Expr) -> bool {
        self.positions.contains(&expr.node)
    }
}

impl<'a> Generator<'a> {
    /// `let _ = expr;` with the annotated or inferred type `expected`.
    pub(super) fn gen_discard(
        &mut self,
        expected: Option<LType>,
        expr: &ir::Expr,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) {
        let mut plan = DiscardCtx::default();
        collect_leaves(expr, &fctx.vars, &mut Vec::new(), &mut plan);
        if plan.leaves.len() > 1 {
            plan.kept_slot = Some(self.alloc_entry_slot(&LType::Bool, fctx));
        }

        let enclosing = fctx.discard.replace(plan);
        let diagnostics_before = self.diagnostics.len();
        let value = self.gen_expr_with_expected(expr, expected.as_ref(), fctx);
        let plan = std::mem::replace(&mut fctx.discard, enclosing).unwrap_or_default();
        let Some(value) = value else {
            if !fctx.terminated && self.diagnostics.len() == diagnostics_before {
                self.report_unlowered_let_initializer(DISCARD_BINDING, span);
            }
            return;
        };
        if fctx.terminated {
            return;
        }
        for symbol in &plan.moved {
            self.mark_symbol_moved(*symbol, fctx);
        }
        let ty = expected.unwrap_or_else(|| value.ty.clone());
        let Some(value) = self.coerce_value_to_expected(value, &ty, span, fctx) else {
            return;
        };
        if value.ty != ty {
            self.diagnostics.push(Diagnostic::error(
                "E5007",
                format!(
                    "let codegen type mismatch for '_': expected '{}', found '{}'",
                    render_type(&ty),
                    render_type(&value.ty)
                ),
                self.file,
                span,
            ));
            return;
        }
        if !plan.any_new || !self.type_needs_explicit_drop(&value.ty) {
            return;
        }

        let kept_slot = plan.kept_slot.filter(|_| plan.any_kept);
        let Some(kept_slot) = kept_slot else {
            self.emit_value_drop(&value, fctx);
            return;
        };
        let kept = self.new_temp();
        let drop_label = self.new_label("discard_drop");
        let done_label = self.new_label("discard_done");
        fctx.lines
            .push(format!("  {kept} = load i1, i1* {kept_slot}"));
        fctx.lines.push(format!(
            "  br i1 {kept}, label %{done_label}, label %{drop_label}"
        ));
        fctx.lines.push(format!("{drop_label}:"));
        fctx.current_label = drop_label;
        self.emit_value_drop(&value, fctx);
        fctx.lines.push(format!("  br label %{done_label}"));
        fctx.lines.push(format!("{done_label}:"));
        fctx.current_label = done_label;
    }

    /// `$for_discard_item(item, iter)`: the item of `for _ in items`, cleaned
    /// up before the body runs unless the iterator state `iter` can still
    /// hold it (an iterator over a `Vec` hands out the vector's own items).
    /// Shared storage needs no such check: an iterator that keeps the item
    /// has a reference of its own.
    pub(super) fn gen_for_discard_item_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let [item, iter] = args else {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "`for _` item discard expects two arguments",
                self.file,
                span,
            ));
            return None;
        };
        let value = self.gen_expr(item, fctx)?;
        if self.type_needs_explicit_drop(&value.ty) {
            let iter = self.gen_expr(iter, fctx)?;
            if !self.type_can_hold(&iter.ty, &value.ty, true) {
                self.emit_value_drop(&value, fctx);
            }
        }
        self.release_for_item(item, fctx);
        Some(Value {
            ty: LType::Unit,
            repr: None,
        })
    }

    /// Empties the two places of a `for _` loop that own the current item: the
    /// hidden binding `aic_for_item_<id>` and the field `item` of the hidden
    /// step `aic_for_step_<id>` (see `desugar_for_iter` in the parser).
    fn release_for_item(&mut self, item: &ir::Expr, fctx: &mut FnCtx) {
        let ir::ExprKind::Var(item_name) = &item.kind else {
            return;
        };
        if let Some(local) = find_local(&fctx.vars, item_name) {
            self.release_place(&local.ptr, &local.ty, fctx);
        }
        let step_name = item_name.replace("aic_for_item_", "aic_for_step_");
        let Some(step) = find_local(&fctx.vars, &step_name) else {
            return;
        };
        let LType::Struct(layout) = &step.ty else {
            return;
        };
        let Some(index) = layout.fields.iter().position(|field| field.name == "item") else {
            return;
        };
        let field_ptr = self.new_temp();
        let step_ty = llvm_type(&step.ty);
        fctx.lines.push(format!(
            "  {field_ptr} = getelementptr inbounds {step_ty}, {step_ty}* {}, i32 0, i32 {index}",
            step.ptr
        ));
        self.release_place(&field_ptr, &layout.fields[index].ty, fctx);
    }

    /// Releases the value stored at `ptr` before its scope ends and leaves an
    /// empty value there.
    fn release_place(&mut self, ptr: &str, ty: &LType, fctx: &mut FnCtx) {
        if !self.type_has_shared(ty) {
            return;
        }
        let llvm_ty = llvm_type(ty);
        let held = self.new_temp();
        fctx.lines
            .push(format!("  {held} = load {llvm_ty}, {llvm_ty}* {ptr}"));
        fctx.lines.push(format!(
            "  store {llvm_ty} zeroinitializer, {llvm_ty}* {ptr}"
        ));
        self.emit_release(
            &Value {
                ty: ty.clone(),
                repr: Some(held),
            },
            fctx,
        );
    }

    /// Records what happened to the value of the leaf `node`, right after it
    /// was generated and while the scopes around it are still open.
    pub(super) fn settle_discard_leaf(
        &mut self,
        node: ir::NodeId,
        value: Option<&Value>,
        fctx: &mut FnCtx,
    ) {
        if fctx.terminated {
            return;
        }
        let (Some(value), Some(leaf)) = (
            value,
            fctx.discard
                .as_ref()
                .and_then(|plan| plan.leaves.get(&node).cloned()),
        ) else {
            return;
        };

        let mut moved = leaf
            .awaited
            .iter()
            .filter(|source| !source.captured)
            .filter_map(|source| source.symbol())
            .collect::<BTreeSet<_>>();
        if self.type_needs_explicit_drop(&value.ty) {
            let mut kept = false;
            let mut taken = BTreeSet::new();
            for source in &leaf.sources {
                let Some(source_ty) = source_type(source, fctx) else {
                    continue;
                };
                // What a closure or `dyn` value holds moved into it, and the
                // result of a call through it belongs to the caller, as in
                // `let x = g();`.
                let callable = matches!(source_ty, LType::Fn(_) | LType::DynTrait(_));
                if !leaf.literal && !callable && self.type_can_hold(&source_ty, &value.ty, true) {
                    kept = true;
                    break;
                }
                // A new value takes the locals it is built from, as in
                // `let h = Holder { m: m };`.
                if !source.captured
                    && self.type_needs_explicit_drop(&source_ty)
                    && (matches!(value.ty, LType::Async(_))
                        || self.type_can_hold(&value.ty, &source_ty, false))
                {
                    taken.extend(source.symbol());
                }
            }
            if !kept {
                moved.extend(taken);
            }
            if let Some(plan) = fctx.discard.as_mut() {
                plan.any_kept |= kept;
                plan.any_new |= !kept;
                if let Some(slot) = &plan.kept_slot {
                    fctx.lines
                        .push(format!("  store i1 {}, i1* {slot}", u8::from(kept)));
                }
            }
        }
        for symbol in &moved {
            self.mark_symbol_moved(*symbol, fctx);
        }
        if let Some(plan) = fctx.discard.as_mut() {
            plan.moved.extend(moved);
        }
    }

    /// Marks the locals the discarded value took as moved again: `if` and
    /// `match` restore the scopes of before their branches.
    pub(super) fn apply_discard_moves(&mut self, fctx: &mut FnCtx) {
        let moved = fctx
            .discard
            .as_ref()
            .map(|plan| plan.moved.clone())
            .unwrap_or_default();
        for symbol in moved {
            self.mark_symbol_moved(symbol, fctx);
        }
    }

    /// Cleans up a value that no local owns.
    fn emit_value_drop(&mut self, value: &Value, fctx: &mut FnCtx) {
        let ptr = self.alloc_entry_slot(&value.ty, fctx);
        fctx.lines.push(format!(
            "  store {} {}, {}* {}",
            llvm_slot_type(&value.ty),
            coerce_repr(value, &value.ty),
            llvm_slot_type(&value.ty),
            ptr
        ));
        let slot = DropSlot {
            ty: value.ty.clone(),
            ptr,
            skip_resource_cleanup: false,
        };
        self.emit_drop_action(&slot, fctx);
    }

    /// Whether a value of type `target` can take over a local of type `value`:
    /// it can hold it, or it is a future whose frame can.
    pub(super) fn type_can_take(&mut self, target: &LType, value: &LType) -> bool {
        render_type(target).contains("Async[") || self.type_can_hold(target, value, true)
    }

    /// Whether a value of type `container` can hold a value of type `value`:
    /// it is that type, or a field, enum payload or type argument (the
    /// elements of a `Vec`) can hold it. A closure or `dyn` value hides what
    /// it holds, so `hidden` is the answer for it.
    fn type_can_hold(&mut self, container: &LType, value: &LType, hidden: bool) -> bool {
        let target = render_type(value);
        let mut seen = BTreeSet::new();
        let mut pending = vec![container.clone()];
        while let Some(ty) = pending.pop() {
            let repr = render_type(&ty);
            if repr == target {
                return true;
            }
            if !seen.insert(repr.clone()) {
                continue;
            }
            match ty {
                LType::Fn(_) | LType::DynTrait(_) => {
                    if hidden {
                        return true;
                    }
                    continue;
                }
                LType::Struct(layout) => {
                    pending.extend(layout.fields.into_iter().map(|field| field.ty));
                }
                LType::Enum(layout) => {
                    pending.extend(
                        layout
                            .variants
                            .into_iter()
                            .filter_map(|variant| variant.payload),
                    );
                }
                _ => continue,
            }
            for arg in extract_generic_args(&repr).unwrap_or_default() {
                let diagnostics_before = self.diagnostics.len();
                match self.parse_type_repr(&arg, crate::span::Span::new(0, 0)) {
                    Some(arg) => pending.push(arg),
                    None => {
                        self.diagnostics.truncate(diagnostics_before);
                        if hidden {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

impl ValueSource {
    fn symbol(&self) -> Option<ir::SymbolId> {
        match &self.local {
            SourceLocal::Outer { symbol, .. } => *symbol,
            SourceLocal::Inner(symbol) => Some(*symbol),
        }
    }

    /// The source of a value computed from this place.
    fn derived(mut self) -> Self {
        self.exact = false;
        self
    }
}

/// The type of the place a source names. A path that cannot be followed
/// stops at the last known type, which holds the rest.
fn source_type(source: &ValueSource, fctx: &FnCtx) -> Option<LType> {
    let mut ty = match &source.local {
        SourceLocal::Outer { ty, .. } => ty.clone(),
        SourceLocal::Inner(symbol) => fctx
            .drop_scopes
            .iter()
            .rev()
            .find_map(|scope| scope.locals.get(symbol))?
            .ty
            .clone(),
    };
    for name in &source.path {
        let LType::Struct(layout) = &ty else {
            break;
        };
        let Some(field) = layout.fields.iter().find(|field| field.name == *name) else {
            break;
        };
        ty = field.ty.clone();
    }
    Some(ty)
}

/// Adds the leaves of `expr` to `plan`: the expressions whose value can be
/// the value of `expr`.
fn collect_leaves(
    expr: &ir::Expr,
    vars: &[BTreeMap<String, Local>],
    bindings: &mut InnerBindings,
    plan: &mut DiscardCtx,
) {
    plan.positions.insert(expr.node);
    match &expr.kind {
        ir::ExprKind::If {
            then_block,
            else_block,
            ..
        } => {
            collect_block_leaves(then_block, vars, bindings, plan);
            collect_block_leaves(else_block, vars, bindings, plan);
        }
        ir::ExprKind::Match {
            expr: scrutinee,
            arms,
        } => {
            for arm in arms {
                let depth = bindings.len();
                bind_pattern(scrutinee, &arm.pattern, vars, bindings);
                collect_leaves(&arm.body, vars, bindings, plan);
                bindings.truncate(depth);
            }
        }
        ir::ExprKind::Block { block } | ir::ExprKind::UnsafeBlock { block } => {
            collect_block_leaves(block, vars, bindings, plan);
        }
        ir::ExprKind::Loop { body, label } => {
            collect_break_leaves_in_block(body, label.as_deref(), false, vars, bindings, plan);
        }
        ir::ExprKind::Return { .. }
        | ir::ExprKind::Break { .. }
        | ir::ExprKind::Continue { .. }
        | ir::ExprKind::While { .. } => {}
        _ => {
            let mut leaf = DiscardLeaf {
                literal: matches!(expr.kind, ir::ExprKind::StructInit { .. }),
                ..DiscardLeaf::default()
            };
            leaf.sources = value_sources(expr, vars, bindings, &mut leaf.awaited);
            plan.leaves.insert(expr.node, leaf);
        }
    }
}

fn collect_block_leaves(
    block: &ir::Block,
    vars: &[BTreeMap<String, Local>],
    bindings: &mut InnerBindings,
    plan: &mut DiscardCtx,
) {
    let depth = bindings.len();
    for stmt in &block.stmts {
        bind_let(stmt, bindings);
    }
    if let Some(tail) = &block.tail {
        collect_leaves(tail, vars, bindings, plan);
    }
    bindings.truncate(depth);
}

fn bind_let(stmt: &ir::Stmt, bindings: &mut InnerBindings) {
    if let ir::Stmt::Let { symbol, name, .. } = stmt {
        bindings.push((name.clone(), InnerBinding::Let(*symbol)));
    }
}

fn bind_pattern(
    scrutinee: &ir::Expr,
    pattern: &ir::Pattern,
    vars: &[BTreeMap<String, Local>],
    bindings: &mut InnerBindings,
) {
    let mut names = BTreeSet::new();
    divisor_facts::collect_bound_names_in_pattern(pattern, &mut names);
    if names.is_empty() {
        return;
    }
    let sources = value_sources(scrutinee, vars, bindings, &mut Vec::new())
        .into_iter()
        .map(ValueSource::derived)
        .collect::<Vec<_>>();
    for name in names {
        bindings.push((name, InnerBinding::Pattern(sources.clone())));
    }
}

/// Adds the values of the `break`s that leave the loop `label` (or the
/// innermost loop, when not `nested` in another one).
fn collect_break_leaves_in_block(
    block: &ir::Block,
    label: Option<&str>,
    nested: bool,
    vars: &[BTreeMap<String, Local>],
    bindings: &mut InnerBindings,
    plan: &mut DiscardCtx,
) {
    let depth = bindings.len();
    for stmt in &block.stmts {
        match stmt {
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Assign { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. }
            | ir::Stmt::Return {
                expr: Some(expr), ..
            } => collect_break_leaves(expr, label, nested, vars, bindings, plan),
            ir::Stmt::Return { expr: None, .. } => {}
        }
        bind_let(stmt, bindings);
    }
    if let Some(tail) = &block.tail {
        collect_break_leaves(tail, label, nested, vars, bindings, plan);
    }
    bindings.truncate(depth);
}

fn collect_break_leaves(
    expr: &ir::Expr,
    label: Option<&str>,
    nested: bool,
    vars: &[BTreeMap<String, Local>],
    bindings: &mut InnerBindings,
    plan: &mut DiscardCtx,
) {
    match &expr.kind {
        ir::ExprKind::Break {
            expr: Some(value),
            label: target,
        } => {
            let leaves_loop = match target {
                Some(target) => Some(target.as_str()) == label,
                None => !nested,
            };
            if leaves_loop {
                collect_leaves(value, vars, bindings, plan);
            } else {
                collect_break_leaves(value, label, nested, vars, bindings, plan);
            }
        }
        ir::ExprKind::Return { expr: Some(inner) }
        | ir::ExprKind::Unary { expr: inner, .. }
        | ir::ExprKind::Borrow { expr: inner, .. }
        | ir::ExprKind::Await { expr: inner }
        | ir::ExprKind::Try { expr: inner }
        | ir::ExprKind::FieldAccess { base: inner, .. } => {
            collect_break_leaves(inner, label, nested, vars, bindings, plan);
        }
        ir::ExprKind::Call { callee, args, .. } => {
            collect_break_leaves(callee, label, nested, vars, bindings, plan);
            for arg in args {
                collect_break_leaves(arg, label, nested, vars, bindings, plan);
            }
        }
        ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                collect_break_leaves(arg, label, nested, vars, bindings, plan);
            }
        }
        ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                collect_break_leaves(value, label, nested, vars, bindings, plan);
            }
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            collect_break_leaves(lhs, label, nested, vars, bindings, plan);
            collect_break_leaves(rhs, label, nested, vars, bindings, plan);
        }
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            collect_break_leaves(cond, label, nested, vars, bindings, plan);
            collect_break_leaves_in_block(then_block, label, nested, vars, bindings, plan);
            collect_break_leaves_in_block(else_block, label, nested, vars, bindings, plan);
        }
        ir::ExprKind::Match {
            expr: scrutinee,
            arms,
        } => {
            collect_break_leaves(scrutinee, label, nested, vars, bindings, plan);
            for arm in arms {
                let depth = bindings.len();
                bind_pattern(scrutinee, &arm.pattern, vars, bindings);
                if let Some(guard) = &arm.guard {
                    collect_break_leaves(guard, label, nested, vars, bindings, plan);
                }
                collect_break_leaves(&arm.body, label, nested, vars, bindings, plan);
                bindings.truncate(depth);
            }
        }
        ir::ExprKind::While { cond, body, .. } => {
            collect_break_leaves(cond, label, true, vars, bindings, plan);
            collect_break_leaves_in_block(body, label, true, vars, bindings, plan);
        }
        ir::ExprKind::Loop { body, .. } => {
            collect_break_leaves_in_block(body, label, true, vars, bindings, plan);
        }
        ir::ExprKind::Block { block } | ir::ExprKind::UnsafeBlock { block } => {
            collect_break_leaves_in_block(block, label, nested, vars, bindings, plan);
        }
        ir::ExprKind::Break { expr: None, .. }
        | ir::ExprKind::Return { expr: None }
        | ir::ExprKind::Closure { .. }
        | ir::ExprKind::Int(..)
        | ir::ExprKind::Float(..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_)
        | ir::ExprKind::Continue { .. } => {}
    }
}

/// The locals whose value `expr` may return or contain. Locals passed to a
/// call that `expr` awaits are also added to `awaited`.
fn value_sources(
    expr: &ir::Expr,
    vars: &[BTreeMap<String, Local>],
    bindings: &mut InnerBindings,
    awaited: &mut Vec<ValueSource>,
) -> Vec<ValueSource> {
    let mut out = Vec::new();
    match &expr.kind {
        ir::ExprKind::Var(name) => return local_sources(name, vars, bindings),
        ir::ExprKind::FieldAccess { base, field } => {
            out = value_sources(base, vars, bindings, awaited);
            for source in out.iter_mut().filter(|source| source.exact) {
                source.path.push(field.clone());
            }
            return out;
        }
        ir::ExprKind::Call { callee, args, .. } => {
            out.extend(value_sources(callee, vars, bindings, awaited));
            for arg in args {
                out.extend(value_sources(arg, vars, bindings, awaited));
            }
        }
        ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                out.extend(value_sources(value, vars, bindings, awaited));
            }
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            out.extend(value_sources(lhs, vars, bindings, awaited));
            out.extend(value_sources(rhs, vars, bindings, awaited));
        }
        ir::ExprKind::Unary { expr: inner, .. }
        | ir::ExprKind::Borrow { expr: inner, .. }
        | ir::ExprKind::Try { expr: inner } => {
            out.extend(value_sources(inner, vars, bindings, awaited));
        }
        ir::ExprKind::Await { expr: inner } => {
            out.extend(value_sources(inner, vars, bindings, awaited));
            awaited.extend(out.iter().cloned());
        }
        ir::ExprKind::Closure { params, body, .. } => {
            let mut scopes = vec![params.iter().map(|param| param.name.clone()).collect()];
            let mut captures = BTreeSet::new();
            collect_closure_captures_block(body, &mut scopes, &mut captures, &BTreeSet::new());
            for name in captures {
                let name = name.strip_prefix(CALLEE_CAPTURE_MARK).unwrap_or(&name);
                out.extend(
                    local_sources(name, vars, bindings)
                        .into_iter()
                        .map(|mut source| {
                            source.captured = true;
                            source
                        }),
                );
            }
        }
        ir::ExprKind::If { .. }
        | ir::ExprKind::Match { .. }
        | ir::ExprKind::Block { .. }
        | ir::ExprKind::UnsafeBlock { .. }
        | ir::ExprKind::Loop { .. } => {
            let mut nested = DiscardCtx::default();
            collect_leaves(expr, vars, bindings, &mut nested);
            for leaf in nested.leaves.into_values() {
                out.extend(leaf.sources);
                awaited.extend(leaf.awaited);
            }
        }
        ir::ExprKind::TemplateLiteral { .. }
        | ir::ExprKind::While { .. }
        | ir::ExprKind::Break { .. }
        | ir::ExprKind::Return { .. }
        | ir::ExprKind::Continue { .. }
        | ir::ExprKind::Int(..)
        | ir::ExprKind::Float(..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit => {}
    }
    out.into_iter().map(ValueSource::derived).collect()
}

/// The sources of the name `name`: nothing for a function or a constant.
fn local_sources(
    name: &str,
    vars: &[BTreeMap<String, Local>],
    bindings: &InnerBindings,
) -> Vec<ValueSource> {
    let inner = bindings.iter().rev().find(|(bound, _)| bound == name);
    let local = match inner {
        Some((_, InnerBinding::Pattern(sources))) => return sources.clone(),
        Some((_, InnerBinding::Let(symbol))) => SourceLocal::Inner(*symbol),
        None => match find_local(vars, name) {
            Some(local) => SourceLocal::Outer {
                ty: local.ty,
                symbol: local.symbol,
            },
            None => return Vec::new(),
        },
    };
    vec![ValueSource {
        local,
        path: Vec::new(),
        exact: true,
        captured: false,
    }]
}
