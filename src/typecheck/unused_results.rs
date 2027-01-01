//! A statement that throws a value away.
//!
//! `E6008`: the call does nothing else. A value of `Vec`, `Deque` or `String` does not
//! change: `vec.push(v, x)` returns the new vector, so `v.push(x);` has no effect at all.
//!
//! `E6009`: the value is a `Result`. The program goes on after a failure, and nobody
//! sees it. This counts for each expression, whatever its effects are.
//!
//! `let _ = ..` ignores a value on purpose. `E2027` reports a value that must be ended.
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

/// An expression whose value nothing uses.
pub(super) struct Unused<'e> {
    expr: &'e ir::Expr,
    /// `E6008`, and `E6009` otherwise.
    does_nothing: bool,
    /// Without its value, the code around it still has the right type.
    is_statement: bool,
    /// What the function or closure around it returns.
    returns: String,
}

/// The value that a call of `E6008` does not change, and how the program could.
#[derive(Debug, Clone)]
pub(super) struct UnchangedValue {
    /// The variable that has the value or a part of it.
    pub(super) root: String,
    pub(super) change: Change,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Change {
    Unknown,
    /// An assignment does it.
    Assign,
    /// Another declaration of the variable comes first.
    Declare(String),
    /// The code is in a closure, and the variable is not.
    Captured,
}

/// What happens to the value of an expression.
#[derive(Clone, Copy, PartialEq)]
enum Fate {
    Used,
    Unused,
    /// Nothing uses it, and `()` fits in its place.
    Statement,
}

/// Collects the expressions of a function whose value nothing uses.
struct Finder<'c, 'p, 'e> {
    checker: &'c Checker<'p>,
    returns: String,
    found: Vec<Unused<'e>>,
    // A later use of the local (including one in a nested block) observes
    // the change. Keep only changes still waiting for such a use.
    pending: BTreeMap<&'e str, Diagnostic>,
    warnings: Vec<Diagnostic>,
}

impl<'e> Finder<'_, '_, 'e> {
    fn visit_block(&mut self, block: &'e ir::Block, fate: Fate) {
        // Only infer origins for locals introduced here. In particular, a loop
        // may read a changed outer local on its next iteration.
        let mut origins = BTreeMap::new();
        for stmt in &block.stmts {
            match stmt {
                ir::Stmt::Expr { expr, .. } => {
                    self.visit_expr(expr, Fate::Statement);
                    if let Some(target) = self.checker.snapshot_change(expr) {
                        let root = self.checker.borrowed_path(target).map(|(root, _)| root);
                        let origin = root
                            .and_then(|name| origins.get(name).copied())
                            .or_else(|| self.checker.snapshot_origin(target));
                        if let Some(origin) = origin {
                            let warning = self.checker.lost_snapshot(expr, origin);
                            if let Some(name) = root {
                                self.pending.insert(name, warning);
                            } else {
                                self.warnings.push(warning);
                            }
                        }
                    }
                }
                ir::Stmt::Let { name, expr, .. } => {
                    self.visit_expr(expr, Fate::Used);
                    origins.remove(name.as_str());
                    if let Some(origin) = self.checker.snapshot_origin(expr) {
                        origins.insert(name.as_str(), origin);
                    }
                }
                ir::Stmt::Assign { target, expr, .. } => {
                    self.visit_expr(expr, Fate::Used);
                    origins.remove(target.as_str());
                    self.pending.remove(target.as_str());
                }
                ir::Stmt::Assert { expr, .. } => self.visit_expr(expr, Fate::Used),
                ir::Stmt::Return { expr, .. } => {
                    if let Some(expr) = expr {
                        self.visit_expr(expr, Fate::Used);
                    }
                }
            }
        }
        if let Some(tail) = &block.tail {
            self.visit_expr(tail, fate);
        }
        for name in origins.keys() {
            if let Some(warning) = self.pending.remove(name) {
                self.warnings.push(warning);
            }
        }
    }

    fn visit_expr(&mut self, expr: &'e ir::Expr, fate: Fate) {
        match &expr.kind {
            ir::ExprKind::Var(name) => {
                self.pending.remove(name.as_str());
                self.visit_value(expr, fate);
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.visit_expr(cond, Fate::Used);
                for (block, other) in [(then_block, else_block), (else_block, then_block)] {
                    let fate = match fate {
                        Fate::Statement if !self.gives_nothing(other) => Fate::Unused,
                        fate => fate,
                    };
                    self.visit_block(block, fate);
                }
            }
            ir::ExprKind::Match { expr: value, arms } => {
                self.visit_expr(value, Fate::Used);
                let fate = match fate {
                    Fate::Used => Fate::Used,
                    _ => Fate::Unused,
                };
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        self.visit_expr(guard, Fate::Used);
                    }
                    self.visit_expr(&arm.body, fate);
                }
            }
            ir::ExprKind::Block { block } | ir::ExprKind::UnsafeBlock { block } => {
                self.visit_block(block, fate);
            }
            // A loop goes on with the next turn whatever its body gives.
            ir::ExprKind::While { cond, body, .. } => {
                self.visit_expr(cond, Fate::Used);
                self.visit_block(body, Fate::Statement);
            }
            ir::ExprKind::Loop { body, .. } => {
                self.visit_value(expr, fate);
                self.visit_block(body, Fate::Statement);
            }
            ir::ExprKind::Closure { ret_type, body, .. } => {
                let ty = self.checker.types.get(ret_type);
                let ty = ty.map(|ty| self.checker.normalize_type(ty));
                let outer = std::mem::replace(&mut self.returns, ty.unwrap_or_default());
                self.visit_block(body, Fate::Used);
                self.returns = outer;
            }
            _ => {
                self.visit_value(expr, fate);
                for_each_child(expr, &mut |child| match child {
                    Child::Expr(expr) => self.visit_expr(expr, Fate::Used),
                    Child::Block(block) => self.visit_block(block, Fate::Used),
                });
            }
        }
    }

    fn gives_nothing(&self, block: &ir::Block) -> bool {
        let tail = block.tail.as_ref();
        tail.is_none_or(|tail| self.checker.checked_type(tail) == "()")
    }

    fn visit_value(&mut self, expr: &'e ir::Expr, fate: Fate) {
        if fate == Fate::Used {
            return;
        }
        let does_nothing = self.checker.only_gives_a_result(expr);
        if does_nothing || self.checker.loses_an_error(expr) {
            self.found.push(Unused {
                expr,
                does_nothing,
                is_statement: fate == Fate::Statement,
                returns: self.returns.clone(),
            });
        }
    }
}

impl Checker<'_> {
    /// The values of `func` that nothing uses. It runs after the body has its types and
    /// before the check of the changes, which says what [`UnchangedValue`] needs.
    pub(super) fn find_unused_results<'e>(&mut self, func: &'e ir::Function) -> Vec<Unused<'e>> {
        // An inherited default method is a copy of the one in its trait.
        if self.inherited_from.is_some() {
            return Vec::new();
        }
        let returns = self.types.get(&func.ret_type);
        let returns = returns.map(|ty| self.normalize_type(ty));
        let mut finder = Finder {
            checker: self,
            returns: returns.unwrap_or_default(),
            found: Vec::new(),
            pending: BTreeMap::new(),
            warnings: Vec::new(),
        };
        finder.visit_block(&func.body, Fate::Used);
        let found = finder.found;
        self.diagnostics.extend(finder.warnings);
        for unused in found.iter().filter(|unused| unused.does_nothing) {
            let value = self.unchanged_value(unused.expr);
            if let Some((root, _)) = value.and_then(|value| self.borrowed_path(value)) {
                let value = UnchangedValue {
                    root: root.to_string(),
                    change: Change::Unknown,
                };
                self.unchanged_values.insert(unused.expr.node, value);
            }
        }
        found
    }

    pub(super) fn report_unused_results(&mut self, found: Vec<Unused>) {
        for unused in found {
            let diagnostic = match unused.does_nothing {
                true => self.call_that_does_nothing(&unused),
                false => self.lost_error(&unused),
            };
            self.diagnostics.push(diagnostic);
        }
    }

    /// Whether the value of `expr` is a `Result`, also one that `await` gives.
    fn loses_an_error(&self, expr: &ir::Expr) -> bool {
        let ty = self.normalize_type(&self.checked_type(expr));
        let result = self.awaited_type(&ty).unwrap_or(ty);
        base_type_name(&result) == "Result" && !self.must_be_ended(&result, &mut BTreeSet::new())
    }

    fn awaited_type(&self, ty: &str) -> Option<String> {
        if base_type_name(ty) != "Async" {
            return None;
        }
        let args = extract_generic_args(ty)?;
        args.first().map(|ty| self.normalize_type(ty))
    }

    /// Whether a value of `ty` or a part of it has `#[must_end(..)]`.
    fn must_be_ended(&self, ty: &str, seen: &mut BTreeSet<String>) -> bool {
        let ty = self.normalize_type(ty);
        if self.has_must_end_target(&ty) {
            return true;
        }
        if !seen.insert(ty.clone()) {
            return false;
        }
        let args = extract_generic_args(&ty).unwrap_or_default();
        let mut parts = args.into_iter().chain(self.member_types(&ty));
        parts.any(|part| self.must_be_ended(&part, seen))
    }

    fn resolved_std_call(&self, expr: &ir::Expr) -> Option<(&str, &str)> {
        let symbol = self.call_symbols.get(&expr.node)?;
        Some((
            self.function_module_by_symbol.get(symbol)?,
            self.function_names_by_symbol.get(symbol)?,
        ))
    }

    // The compiler lowers a single-binding let-else to a match. Follow the
    // successful value, but never infer a snapshot from a user-defined getter.
    fn snapshot_origin(&self, expr: &ir::Expr) -> Option<&str> {
        let value = match &expr.kind {
            ir::ExprKind::Try { expr } => expr.as_ref(),
            ir::ExprKind::Match { expr, arms } if arms.iter().any(|arm| {
                matches!(&arm.pattern.kind, ir::PatternKind::Var(n) if n == crate::ast::LET_ELSE_BINDING)
            }) => expr.as_ref(),
            ir::ExprKind::FieldAccess { base, .. } => return self.snapshot_origin(base),
            ir::ExprKind::Call { .. } => expr,
            _ => return None,
        };
        match self.resolved_std_call(value)? {
            ("std.concurrent", name @ ("read_lock" | "arc_get" | "tl_get")) => Some(name),
            _ => None,
        }
    }

    fn snapshot_change<'e>(&self, expr: &'e ir::Expr) -> Option<&'e ir::Expr> {
        let ir::ExprKind::Call { callee, args, .. } = &expr.kind else {
            return None;
        };
        let ty = match self.resolved_std_call(expr)? {
            ("std.map", "insert" | "remove" | "clear" | "update") => "Map",
            ("std.set", "add" | "discard") => "Set",
            _ => return None,
        };
        if let ir::ExprKind::FieldAccess { base, .. } = &callee.kind {
            if base_type_name(&self.checked_type(base)) == ty {
                return Some(base);
            }
        }
        args.first()
    }

    fn lost_snapshot(&self, expr: &ir::Expr, origin: &str) -> Diagnostic {
        let help = match origin {
            "tl_get" => "save the changed value with `tl_set`",
            "read_lock" => "use `write_lock` to change the stored value",
            _ => "put the collection in a `Mutex` inside the `Arc` to share changes",
        };
        Diagnostic::warning(
            "E6011",
            format!("this change only affects the copy from `{origin}`, which is never read again"),
            self.file,
            expr.span,
        )
        .with_help(format!("use the changed copy, or {help}"))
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

    /// The value that `call` could seem to change: `v` in `v.push(x)` and
    /// `vec.push(v, x)`. The result has its type.
    fn unchanged_value<'e>(&self, call: &'e ir::Expr) -> Option<&'e ir::Expr> {
        let ir::ExprKind::Call { callee, args, .. } = &call.kind else {
            return None;
        };
        let receiver = match &callee.kind {
            ir::ExprKind::FieldAccess { base, .. } => Some(base.as_ref()),
            _ => None,
        };
        let receiver = receiver.filter(|base| self.checked_type(base) != "<?>");
        let result = self.checked_type(call);
        // A new number is not a changed one: `max(a, b)`.
        if result != "String" && !self.expr_types.contains_key(&call.node) {
            return None;
        }
        receiver.or(args.first()).filter(|value| {
            let ty = self.normalize_type(&self.checked_type(value));
            self.reference_target(&ty).unwrap_or(ty) == self.normalize_type(&result)
        })
    }

    /// The source of `expr` when it has up to `limit` bytes, or a short form of it.
    fn short_text(&self, expr: &ir::Expr, limit: usize) -> String {
        let text = |span| {
            let text = self.span_text(span)?;
            (text.len() <= limit && !text.contains('\n')).then_some(text)
        };
        let callee = match &expr.kind {
            ir::ExprKind::Call { callee, .. } => text(callee.span),
            _ => None,
        };
        match (text(expr.span), callee) {
            (Some(text), _) => text.to_string(),
            (None, Some(callee)) => format!("{callee}(..)"),
            (None, None) => "..".to_string(),
        }
    }

    fn call_that_does_nothing(&self, unused: &Unused) -> Diagnostic {
        let call = unused.expr;
        let text = self.short_text(call, 60);
        let name = called_name(call).unwrap_or(&text);
        let message = format!("the result of '{name}' is not used, and the call does nothing else");
        let error = Diagnostic::error("E6008", message, self.file, call.span);
        let value = self.unchanged_value(call);
        let known = self.unchanged_values.get(&call.node);
        let place = value.and_then(|value| self.place_behind(value));
        let (Some(place), Some(known)) = (place, known) else {
            return match base_type_name(&self.normalize_type(&self.checked_type(call))) {
                "Result" => self.with_ways_to_handle(error, unused),
                _ => error.with_help(format!(
                    "use the result, or write `let _ = {text};` when it is not needed"
                )),
            };
        };
        let returns = format!("`{name}` does not change `{place}`, it returns the new value");
        let write = format!("{returns}: write `{place} = {text};`");
        match &known.change {
            Change::Assign => {
                let fix = self.assignment(unused, value, &place);
                let error = error.with_help(write);
                fix.into_iter().fold(error, Diagnostic::with_fix)
            }
            Change::Declare(how) => error.with_help(write).with_help(how.clone()),
            Change::Captured => error.with_help(format!(
                "{returns}: return it from the closure, which cannot change '{}' outside of it",
                known.root
            )),
            Change::Unknown => error.with_help(returns),
        }
    }

    /// How to write the place of `value` in an assignment.
    fn place_behind(&self, value: &ir::Expr) -> Option<String> {
        self.borrowed_path(value)?;
        let text = self.span_text(value.span)?;
        let ty = self.normalize_type(&self.checked_type(value));
        Some(match self.reference_target(&ty) {
            Some(_) => format!("*{text}"),
            None => text.to_string(),
        })
    }

    /// The edit that keeps the new value in `place`. An index runs once more there, so
    /// only a variable and its fields get one.
    fn assignment(
        &self,
        unused: &Unused,
        value: Option<&ir::Expr>,
        place: &str,
    ) -> Option<SuggestedFix> {
        let span = unused.expr.span;
        if !unused.is_statement || !value.is_some_and(is_field_path) {
            return None;
        }
        let text = self.span_text(span)?;
        let after = self.source.as_deref()?.get(span.end..)?.trim_start();
        let (end, replacement) = match after.chars().next() {
            Some(';') => (span.start, format!("{place} = ")),
            // The last expression of a block.
            Some('}') => (span.end, format!("{place} = {text};")),
            _ => return None,
        };
        Some(SuggestedFix {
            message: format!("keep the new value in `{place}`"),
            replacement: Some(replacement),
            start: Some(span.start),
            end: Some(end),
            confidence: Confidence::Certain,
        })
    }

    fn lost_error(&self, unused: &Unused) -> Diagnostic {
        let expr = unused.expr;
        if matches!(called_name(expr), Some("Ok" | "Err")) {
            return self.unused_constructor(unused);
        }
        let of = called_name(expr).map_or(String::new(), |name| format!(" of '{name}'"));
        let message = format!("the `Result`{of} is not used, so an error is lost");
        let error = Diagnostic::error("E6009", message, self.file, expr.span);
        self.with_ways_to_handle(error, unused)
    }

    /// `Ok(..)` and `Err(..)` cannot fail: the value was meant for something.
    fn unused_constructor(&self, unused: &Unused) -> Diagnostic {
        let text = self.short_text(unused.expr, 30);
        let message = format!("`{text}` is not used");
        let error = Diagnostic::error("E6009", message, self.file, unused.expr.span);
        let error = match base_type_name(&unused.returns) == "Result" {
            true => error.with_help(format!("`return {text};` returns it to the caller")),
            false => error,
        };
        match unused.is_statement {
            true => error.with_help("remove it when nothing needs it"),
            false => error.with_help(
                "use the value of the whole expression, as in `let result = match .. { .. };`, or write `()` in each branch that has nothing to do",
            ),
        }
    }

    /// Says how to handle the `Result` that `unused` has.
    fn with_ways_to_handle(&self, diagnostic: Diagnostic, unused: &Unused) -> Diagnostic {
        let text = self.short_text(unused.expr, 30);
        let ty = self.normalize_type(&self.checked_type(unused.expr));
        let (value, ty) = match self.awaited_type(&ty) {
            Some(result) => (format!("await {text}"), result),
            None => (text.clone(), ty),
        };
        // `await f()?` applies the `?` first.
        let tried = match unused.expr.kind {
            ir::ExprKind::Call { .. } | ir::ExprKind::Var(_) if value == text => value.clone(),
            _ => format!("({value})"),
        };
        let error = |ty: &str| extract_generic_args(ty).and_then(|args| args.into_iter().nth(1));
        let error_ty = error(&ty).filter(|ty| !contains_unresolved_type(ty));
        let is_result = base_type_name(&unused.returns) == "Result";
        let place = match error_ty {
            Some(ty) if is_result && error(&unused.returns).as_ref() == Some(&ty) => String::new(),
            Some(ty) => format!(", in a function that returns `Result[.., {ty}]`"),
            None => ", in a function that returns a `Result`".to_string(),
        };
        diagnostic
            .with_help(format!(
                "`{tried}?;` returns the error to the caller{place}"
            ))
            .with_help(format!(
                "`match {value} {{ Ok(value) => .., Err(err) => .. }}` handles it here"
            ))
            .with_help(format!("`let _ = {text};` ignores it on purpose"))
    }
}

fn called_name(expr: &ir::Expr) -> Option<&str> {
    let ir::ExprKind::Call { callee, .. } = &expr.kind else {
        return None;
    };
    match &callee.kind {
        ir::ExprKind::Var(name) | ir::ExprKind::FieldAccess { field: name, .. } => Some(name),
        _ => None,
    }
}

/// Whether `expr` is a variable or a field of one, with any number of steps.
fn is_field_path(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Var(_) => true,
        ir::ExprKind::FieldAccess { base, .. } => is_field_path(base),
        _ => false,
    }
}
