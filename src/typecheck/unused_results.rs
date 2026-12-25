//! `E6008`: a statement throws away the result of a call that does nothing else.
//!
//! A value of `Vec`, `Deque` or `String` does not change: `vec.push(v, x)` returns
//! the new vector. `v.push(x);` as a statement therefore has no effect at all.
//!
//! The declaration of a function says that its calls do nothing else: it has no
//! effects, and no parameter lets it change or run something of the caller. That
//! would be a `RefMut`, a function value or a `dyn` value (their types do not say
//! what they do), or an object that changes in place, such as a `Map`. A function
//! can do nothing with a value of type `T`, so `vec.push` is fine for all vectors.

use super::*;
use crate::ownership::{COUNTED_TYPES, HANDLE_TYPES};
use crate::totality::{for_each_child, Child};

/// The functions that declare no effect and change no receiver in place.
pub(super) fn functions_without_effects(
    program: &ir::Program,
) -> BTreeMap<ir::SymbolId, &ir::Function> {
    let functions = program.items.iter().flat_map(|item| match item {
        ir::Item::Function(func) => std::slice::from_ref(func),
        ir::Item::Impl(def) => &def.methods,
        ir::Item::Struct(_) | ir::Item::Enum(_) | ir::Item::Trait(_) | ir::Item::Effect(_) => &[],
    });
    functions
        .filter(|func| func.effects.is_empty() && func.capabilities.is_empty())
        .filter(|func| !(func.is_async || func.is_extern || func.is_unsafe))
        .filter(|func| !func.params.iter().any(|param| param.mutable_receiver))
        .map(|func| (func.symbol, func))
        .collect()
}

impl Checker<'_> {
    /// Runs after the body has its types.
    pub(super) fn check_unused_results(&mut self, func: &ir::Function) {
        // An inherited default method is a copy of the one in its trait.
        if self.inherited_from.is_some() {
            return;
        }
        let mut found = Vec::new();
        self.unused_in_block(&func.body, false, &mut found);
        for call in found {
            self.report_unused_result(call);
        }
    }

    /// Collects the calls in `block` whose result nothing uses. `is_unused` says
    /// this of the value of the block.
    fn unused_in_block<'e>(
        &self,
        block: &'e ir::Block,
        is_unused: bool,
        found: &mut Vec<&'e ir::Expr>,
    ) {
        for stmt in &block.stmts {
            match stmt {
                ir::Stmt::Expr { expr, .. } => self.unused_in_expr(expr, true, found),
                ir::Stmt::Let { expr, .. }
                | ir::Stmt::Assign { expr, .. }
                | ir::Stmt::Assert { expr, .. } => self.unused_in_expr(expr, false, found),
                ir::Stmt::Return { expr, .. } => {
                    if let Some(expr) = expr {
                        self.unused_in_expr(expr, false, found);
                    }
                }
            }
        }
        if let Some(tail) = &block.tail {
            self.unused_in_expr(tail, is_unused, found);
        }
    }

    fn unused_in_expr<'e>(
        &self,
        expr: &'e ir::Expr,
        is_unused: bool,
        found: &mut Vec<&'e ir::Expr>,
    ) {
        match &expr.kind {
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.unused_in_expr(cond, false, found);
                self.unused_in_block(then_block, is_unused, found);
                self.unused_in_block(else_block, is_unused, found);
            }
            ir::ExprKind::Match { expr: value, arms } => {
                self.unused_in_expr(value, false, found);
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        self.unused_in_expr(guard, false, found);
                    }
                    self.unused_in_expr(&arm.body, is_unused, found);
                }
            }
            ir::ExprKind::Block { block } | ir::ExprKind::UnsafeBlock { block } => {
                self.unused_in_block(block, is_unused, found);
            }
            // A loop goes on with the next turn whatever its body gives.
            ir::ExprKind::While { cond, body, .. } => {
                self.unused_in_expr(cond, false, found);
                self.unused_in_block(body, true, found);
            }
            ir::ExprKind::Loop { body, .. } => self.unused_in_block(body, true, found),
            _ => {
                if is_unused && self.only_gives_a_result(expr) {
                    found.push(expr);
                }
                for_each_child(expr, &mut |child| match child {
                    Child::Expr(expr) => self.unused_in_expr(expr, false, found),
                    Child::Block(block) => self.unused_in_block(block, false, found),
                });
            }
        }
    }

    fn only_gives_a_result(&self, expr: &ir::Expr) -> bool {
        let ir::ExprKind::Call { callee, args, .. } = &expr.kind else {
            return false;
        };
        let symbol = self.call_symbols.get(&expr.node);
        let Some(func) = symbol.and_then(|symbol| self.functions_without_effects.get(symbol))
        else {
            return false;
        };
        let result = self.checked_type(expr);
        if result == "()" || self.is_never_type(&result) || contains_unresolved_type(&result) {
            return false;
        }
        let can_act = func.params.iter().any(|param| {
            let ty = self.types.get(&param.ty);
            ty.is_none_or(|ty| self.can_act(ty, func, &mut BTreeSet::new()))
        });
        if can_act {
            return false;
        }
        // The end of a value with one owner does something: it closes a handle, or
        // runs a `drop` method.
        let receiver = match &callee.kind {
            ir::ExprKind::FieldAccess { base, .. } => Some(base.as_ref()),
            _ => None,
        };
        let values = receiver.into_iter().chain(args);
        let is_new = |value: &&ir::Expr| {
            self.borrowed_path(value).is_none()
                && !matches!(value.kind, ir::ExprKind::Borrow { .. })
        };
        let ends = values.filter(is_new).chain([expr]);
        !ends
            .filter_map(|value| self.expr_types.get(&value.node))
            .any(|ty| self.has_one_owner(ty))
    }

    /// The type that the checker found, `<?>` if it found none.
    fn checked_type(&self, expr: &ir::Expr) -> String {
        if let Some(ty) = self.expr_types.get(&expr.node) {
            return ty.clone();
        }
        let mut plain = self.plain_expr_types.iter().rev();
        plain
            .find(|(node, _)| *node == expr.node)
            .map_or("<?>", |(_, name)| name)
            .to_string()
    }

    /// Whether `func` can change or run something of its caller with a value of
    /// the type `ty`. `seen` has the types that are open.
    fn can_act(&self, ty: &str, func: &ir::Function, seen: &mut BTreeSet<String>) -> bool {
        let ty = self.normalize_type(ty);
        if let Some(generic) = func.generics.iter().find(|generic| generic.name == ty) {
            // The methods of the core traits only read.
            let is_core = |name: &String| self.core_trait_of(name).is_some();
            return !generic.bounds.iter().all(is_core);
        }
        let base = Self::unqualified_name(base_type_name(&ty));
        if matches!(base, "RefMut" | "Fn")
            || HANDLE_TYPES.contains(&base)
            || COUNTED_TYPES.contains(&base)
            || parse_dyn_trait_name(&ty).is_some()
            // The function can end the value, as `commit` of a transaction does.
            || self.has_must_end_target(&ty)
        {
            return true;
        }
        if !seen.insert(ty.clone()) {
            return false;
        }
        let args = extract_generic_args(&ty).unwrap_or_default();
        let mut parts = args.into_iter().chain(self.member_types(&ty));
        parts.any(|part| self.can_act(&part, func, seen))
    }

    fn report_unused_result(&mut self, call: &ir::Expr) {
        let ir::ExprKind::Call { callee, args, .. } = &call.kind else {
            return;
        };
        let (name, receiver) = match &callee.kind {
            ir::ExprKind::Var(name) => (name, None),
            ir::ExprKind::FieldAccess { base, field } => (field, Some(base.as_ref())),
            _ => return,
        };
        let text = match (self.span_text(call.span), self.span_text(callee.span)) {
            (Some(text), _) if text.len() <= 60 && !text.contains('\n') => text.to_string(),
            (_, Some(callee)) => format!("{callee}(..)"),
            _ => format!("{name}(..)"),
        };
        // `v.push(x)` or `vec.push(v, x)`: the first value with a type.
        let receiver = receiver.filter(|base| self.checked_type(base) != "<?>");
        let result = self.checked_type(call);
        // A new number is not a changed one: `max(a, b)`.
        let has_parts = result == "String" || self.expr_types.contains_key(&call.node);
        let place = receiver
            .or(args.first())
            .filter(|value| has_parts && self.checked_type(value) == result)
            .filter(|value| self.borrowed_path(value).is_some())
            .and_then(|value| self.span_text(value.span));
        let help = match place {
            Some(place) => format!(
                "`{name}` does not change `{place}`, it returns the new value: write `{place} = {text};`"
            ),
            None => format!("use the result, or write `let _ = {text};` when it is not needed"),
        };
        self.diagnostics.push(
            Diagnostic::warning(
                "E6008",
                format!("the result of '{name}' is not used, and the call does nothing else"),
                self.file,
                call.span,
            )
            .with_help(help),
        );
    }
}
