//! References (`Ref[T]` and `RefMut[T]`) in the type checker.
//!
//! A reference is a parameter or a local (ADR 0002, "References"). `E1332`
//! reports a type that puts one anywhere else: into a field, a payload, a
//! tuple, a type argument or a result. The ownership pass finds the ways out
//! that a type does not show: a closure that is kept, and an `await`.
//!
//! A field access, a method call, an index, a `for` loop and a `match` read
//! the value behind a reference without a `*`. The checker records these
//! expressions (`Checker::dereferences`) and the driver writes the
//! dereference into the program, so the passes after it see only explicit ones
//! (`REFERENCE_FIELD`).

use super::*;
use crate::ast::REFERENCE_FIELD;

/// The function that a call instantiated with a reference as type argument.
#[derive(Debug, Clone)]
pub(super) struct ReferenceArgument {
    function: String,
    argument: String,
}

/// Whether `ty` is a `Ref` or a `RefMut`.
pub(super) fn is_reference_type(ty: &str) -> bool {
    // Nearly every type of a program ends here.
    ty.starts_with("Ref") && matches!(base_type_name(ty), "Ref" | "RefMut")
}

/// `ty` with the values in the place of the references. With `keep_outer`, a
/// type that is a reference stays one.
fn value_type(ty: &str, keep_outer: bool) -> String {
    let Some(args) = extract_generic_args(ty) else {
        return ty.to_string();
    };
    if parse_dyn_trait_name(ty).is_some() {
        return ty.to_string();
    }
    if is_reference_type(ty) && !keep_outer {
        return args
            .first()
            .map(|arg| value_type(arg, false))
            .unwrap_or_default();
    }
    if let Some((params, ret)) = parse_fn_type(ty) {
        let params: Vec<_> = params.iter().map(|param| value_type(param, true)).collect();
        return render_fn_type(&params, &value_type(&ret, false), &effects_of(ty));
    }
    let args: Vec<_> = args.iter().map(|arg| value_type(arg, false)).collect();
    format!("{}[{}]", base_type_name(ty), args.join(", "))
}

/// The innermost type in `ty` that keeps a reference it cannot keep. A
/// reference that is `ty` itself is fine.
fn type_around_reference(ty: &str) -> Option<String> {
    if !ty.contains("Ref") {
        return None;
    }
    if parse_dyn_trait_name(ty).is_some() {
        return None;
    }
    if let Some((params, ret)) = parse_fn_type(ty) {
        let mut parts = params.iter().chain([&ret]);
        return parts
            .find_map(|part| type_around_reference(part))
            .or_else(|| is_reference_type(&ret).then(|| ty.to_string()));
    }
    let args = extract_generic_args(ty)?;
    args.iter()
        .find_map(|arg| type_around_reference(arg))
        .or_else(|| {
            args.iter()
                .any(|arg| is_reference_type(arg))
                .then(|| ty.to_string())
        })
}

impl Checker<'_> {
    /// The type of the value behind a reference of type `ty`. `None` for any
    /// other type.
    pub(super) fn reference_target(&self, ty: &str) -> Option<String> {
        let ty = self.normalize_type(ty);
        if !is_reference_type(&ty) {
            return None;
        }
        extract_generic_args(&ty)?.into_iter().next()
    }

    /// Checks `expr`, whose value is used through a reference as well: returns
    /// the type of the value behind it.
    pub(super) fn check_through_reference(
        &mut self,
        expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) -> String {
        self.use_shown_name(expr, locals);
        let ty = self.check_expr(expr, locals, allowed_effects, ctx, contract_mode);
        let Some(target) = self.reference_target(&ty) else {
            return ty;
        };
        if !self.dereferences.contains_key(&expr.node) {
            let node = self.synthetic_node();
            self.dereferences.insert(expr.node, node);
            self.expr_types.insert(node, target.clone());
        }
        target
    }

    /// The type of `expr`, which is `ty` or a reference to a value that the
    /// code around it uses directly.
    pub(super) fn dereferenced_type(&self, expr: &ir::Expr, ty: String) -> String {
        if !self.dereferences.contains_key(&expr.node) {
            return ty;
        }
        self.reference_target(&ty).unwrap_or(ty)
    }

    /// `*base` for a reference: the type of the value behind it.
    pub(super) fn check_dereference(
        &mut self,
        expr: &ir::Expr,
        base: &ir::Expr,
        base_ty: &str,
    ) -> Option<String> {
        let target = self.reference_target(base_ty)?;
        let mut read = expr.clone();
        read.kind = ir::ExprKind::FieldAccess {
            base: Box::new(base.clone()),
            field: REFERENCE_FIELD.to_string(),
        };
        self.expr_rewrites.insert(expr.node, read);
        Some(target)
    }

    /// Adds to the last error, which is about the types `found`, how to read the
    /// value behind a reference.
    pub(super) fn explain_reference(&mut self, found: &[&str]) {
        if found.iter().any(|ty| self.reference_target(ty).is_some()) {
            self.help_last_error("`*` reads the value behind a reference: `*name`");
        }
    }

    /// Adds to the last error, a value of type `found` where the program needs
    /// `expected`, how to get from a value to a reference and back.
    pub(super) fn explain_reference_mismatch(&mut self, expected: &str, found: &str) {
        let wants_change = base_type_name(&self.normalize_type(expected)) == "RefMut";
        let help = match (
            self.reference_target(expected),
            self.reference_target(found),
        ) {
            (Some(wanted), Some(target)) if wanted == target && !wants_change => {
                "`&*name` is a `Ref` to the value behind a `RefMut`"
            }
            (Some(wanted), None) if self.types_compatible(&wanted, found) => match wants_change {
                true => "lend the place of the value: `&mut name`",
                false => "lend the place of the value: `&name`",
            },
            (None, Some(target))
                if base_type_name(&self.normalize_type(found)) == "RefMut"
                    && self.types_compatible(expected, &target) =>
            {
                self.explain_reference(&[found]);
                "a function that changes the value of its caller has a parameter of the type `RefMut[T]`"
            }
            (_, Some(_)) => return self.explain_reference(&[found]),
            _ => return,
        };
        self.help_last_error(help);
    }

    pub(super) fn help_last_error(&mut self, help: &str) {
        if let Some(diag) = self.diagnostics.last_mut() {
            diag.help.push(help.to_string());
        }
    }

    /// `E1298`: an assignment through a `Ref`.
    pub(super) fn refuse_write_through(&mut self, place: &str, ty: &str, span: crate::span::Span) {
        self.diagnostics.push(
            Diagnostic::error(
                "E1298",
                format!("cannot assign through '{place}' of reference type '{ty}'"),
                self.file,
                span,
            )
            .with_help("a `Ref` only reads the value: take a `RefMut` of it to change it"),
        );
    }

    // ---- E1332 ----

    /// Reports a reference inside the written type `ty`. The type itself can be
    /// one.
    pub(super) fn refuse_reference_inside(&mut self, ty: &str, span: crate::span::Span) {
        let ty = self.normalize_type(ty);
        if let Some(around) = type_around_reference(&ty) {
            let fix = self.reference_type_fix(span);
            self.report_stored_reference(&around, span, fix);
        }
    }

    /// Reports the reference `ty` at a place of a declaration where there can
    /// be none: `what` cannot happen to it, and `instead` is the way to write
    /// the type of the value.
    fn refuse_reference(
        &mut self,
        ty: &str,
        span: crate::span::Span,
        what: impl FnOnce() -> String,
        instead: impl FnOnce(&str) -> String,
    ) {
        let ty = self.normalize_type(ty);
        if is_reference_type(&ty) {
            let help = instead(&value_type(&ty, false));
            let fix = self.reference_type_fix(span);
            self.report_reference(&what(), help, span, fix);
        }
    }

    pub(super) fn refuse_reference_field(&mut self, name: &str, ty: &str, span: crate::span::Span) {
        let what = || format!("a reference cannot be stored in field '{name}'");
        self.refuse_reference(ty, span, what, |value| {
            format!("store the value: '{name}: {value}'")
        });
    }

    pub(super) fn refuse_reference_payload(
        &mut self,
        variant: &str,
        ty: &str,
        span: crate::span::Span,
    ) {
        let what = || format!("a reference cannot be stored in variant '{variant}'");
        self.refuse_reference(ty, span, what, |value| {
            format!("store the value: '{variant}({value})'")
        });
    }

    pub(super) fn refuse_reference_result(
        &mut self,
        function: &str,
        ty: &str,
        span: crate::span::Span,
    ) {
        if self.reference_target(ty).is_none() {
            return;
        }
        let what = || format!("a reference cannot be returned from '{function}'");
        let span = self.result_type_span(span).unwrap_or(span);
        self.refuse_reference(ty, span, what, |value| {
            format!("return the value: '-> {value}'")
        });
    }

    pub(super) fn refuse_reference_constant(
        &mut self,
        name: &str,
        ty: &str,
        span: crate::span::Span,
    ) {
        let what = || format!("constant '{name}' cannot be a reference");
        self.refuse_reference(ty, span, what, |value| {
            format!("use the value: '{name}: {value}'")
        });
    }

    pub(super) fn refuse_async_reference(
        &mut self,
        function: &str,
        name: &str,
        ty: &str,
        span: crate::span::Span,
    ) {
        let what = || {
            format!(
                "parameter '{name}' of async function '{function}' cannot be a reference: the call returns before the function has run"
            )
        };
        self.refuse_reference(ty, span, what, |value| {
            format!("take the value: '{name}: {value}'")
        });
    }

    pub(super) fn refuse_reference_argument(&mut self, ty: &str, span: crate::span::Span) {
        let shown = self.normalize_type(ty);
        let what = || format!("a reference cannot be a type argument: '{shown}'");
        self.refuse_reference(ty, span, what, |value| {
            format!("use the type of the value: '{value}'")
        });
    }

    /// Remembers that the call that is checked now has a reference as type
    /// argument.
    pub(super) fn note_reference_argument(&mut self, function: &str, type_args: &[String]) {
        if self.reference_argument.is_some() {
            return;
        }
        let mut args = type_args.iter().map(|arg| self.normalize_type(arg));
        if let Some(argument) = args.find(|arg| contains_reference_type(arg)) {
            self.reference_argument = Some(ReferenceArgument {
                function: Self::unqualified_name(function).to_string(),
                argument,
            });
        }
    }

    /// Reports an expression that puts a reference into a value or gives it to
    /// a type parameter. A value that has one already is reported where it was
    /// made.
    pub(super) fn check_reference_use(&mut self, expr: &ir::Expr, ty: &str) {
        let argument = self.reference_argument.take();
        let has_operands = matches!(
            expr.kind,
            ir::ExprKind::Call { .. } | ir::ExprKind::StructInit { .. }
        );
        if !has_operands && !matches!(expr.kind, ir::ExprKind::Closure { .. }) {
            return;
        }
        let around = type_around_reference(&self.normalize_type(ty));
        if around.is_none() && argument.is_none() {
            return;
        }
        let operands: Vec<&ir::Expr> = match &expr.kind {
            ir::ExprKind::Call { callee, args, .. } => {
                let receiver = match &callee.kind {
                    ir::ExprKind::FieldAccess { base, .. } => Some(&**base),
                    _ => None,
                };
                receiver.into_iter().chain(args).collect()
            }
            ir::ExprKind::StructInit { fields, .. } => {
                fields.iter().map(|(_, value, _)| value).collect()
            }
            _ => Vec::new(),
        };
        let known = |operand: &&ir::Expr| {
            let ty = self.expr_types.get(&operand.node);
            ty.is_some_and(|ty| type_around_reference(&self.normalize_type(ty)).is_some())
        };
        if operands.iter().any(known) {
            return;
        }
        let fix = self.borrowed_operand_fix(&operands);
        if let Some(around) = around {
            self.report_stored_reference(&around, expr.span, fix);
        } else if let Some(ReferenceArgument { function, argument }) = argument {
            let what =
                format!("a reference cannot be the type argument '{argument}' of '{function}'");
            let value = value_type(&argument, false);
            self.report_reference(
                &what,
                format!("pass the value of type '{value}'"),
                expr.span,
                fix,
            );
        }
    }

    fn report_stored_reference(
        &mut self,
        around: &str,
        span: crate::span::Span,
        fix: Option<SuggestedFix>,
    ) {
        let value = value_type(around, true);
        let (what, help) = if parse_fn_type(around).is_some() {
            (
                format!("a reference cannot be returned from a function of type '{around}'"),
                format!("return the value: '{value}'"),
            )
        } else if is_reference_type(around) {
            (
                format!("a reference cannot refer to another reference: '{around}'"),
                format!("refer to the value: '{value}'"),
            )
        } else {
            (
                format!("a reference cannot be stored in '{around}'"),
                format!("store the value: '{value}'"),
            )
        };
        self.report_reference(&what, help, span, fix);
    }

    /// Adds an `E1332`, unless there is one for a part of `span` already.
    fn report_reference(
        &mut self,
        what: &str,
        help: String,
        span: crate::span::Span,
        fix: Option<SuggestedFix>,
    ) {
        let is_known = self.diagnostics.iter().any(|known| {
            known.code == "E1332"
                && known.spans.first().is_some_and(|at| {
                    at.file == self.file && at.start >= span.start && at.end <= span.end
                })
        });
        if is_known {
            return;
        }
        let mut diag = Diagnostic::error("E1332", what, self.file, span).with_help(help);
        if let Some(fix) = fix {
            diag = diag.with_fix(fix);
        }
        self.diagnostics.push(diag);
    }

    /// Replaces the first `Ref[T]` in the source text of `span` with `T`.
    fn reference_type_fix(&self, span: crate::span::Span) -> Option<SuggestedFix> {
        let text = self.span_text(span)?;
        let (start, name) = ["RefMut[", "Ref["]
            .into_iter()
            .filter_map(|name| text.find(name).map(|start| (start, name)))
            .min()?;
        let inner = start + name.len();
        let mut depth = 1usize;
        let end = text[inner..].char_indices().find_map(|(offset, ch)| {
            match ch {
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
            (depth == 0).then_some(inner + offset)
        })?;
        let value = text[inner..end].trim();
        Some(SuggestedFix {
            message: format!("use the value type '{value}'"),
            replacement: Some(value.to_string()),
            start: Some(span.start + start),
            end: Some(span.start + end + 1),
            confidence: Confidence::Certain,
        })
    }

    /// Removes the `&` of the only operand that has one.
    fn borrowed_operand_fix(&self, operands: &[&ir::Expr]) -> Option<SuggestedFix> {
        let mut borrows = operands.iter().filter_map(|operand| match &operand.kind {
            ir::ExprKind::Borrow { expr, .. } => Some((operand.span, expr.span)),
            _ => None,
        });
        let (Some((whole, value)), None) = (borrows.next(), borrows.next()) else {
            return None;
        };
        Some(SuggestedFix {
            message: "use the value itself".to_string(),
            replacement: Some(self.span_text(value)?.to_string()),
            start: Some(whole.start),
            end: Some(whole.end),
            confidence: Confidence::Certain,
        })
    }

    /// The source range of the result type in the head of the function at
    /// `span`.
    fn result_type_span(&self, span: crate::span::Span) -> Option<crate::span::Span> {
        let text = self.span_text(span)?;
        let mut depth = 0i32;
        let mut after_params = None;
        for (offset, ch) in text.char_indices() {
            match ch {
                '(' | '[' => depth += 1,
                ')' | ']' => {
                    depth -= 1;
                    if depth == 0 && ch == ')' {
                        after_params = Some(offset + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        let start = after_params? + text[after_params?..].find("->")?;
        let rest = &text[start..];
        let end = rest.find(['{', ';', '\n']).unwrap_or(rest.len());
        let shown = rest[..end].trim_end();
        Some(crate::span::Span::new(
            span.start + start,
            span.start + start + shown.len(),
        ))
    }
}
