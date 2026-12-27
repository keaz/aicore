//! Fixes for numbers of two types that do not go together.
//!
//! `a == b` with an `Int32` and an `Int` gets `(a as Int) == b`: a conversion only to a
//! type that holds each value. `take(n)` with `let n = 5;` and a parameter `UInt8` gets
//! `let n: UInt8 = 5;`, when nothing else uses `n` as an `Int`. So no fix can change a
//! value.

use super::*;
use crate::formatter::format_type_repr;
use crate::lexer::{lex, TokenKind};
use crate::span::Span;

/// `lhs op rhs`. The left one is the place of a compound assignment when it has no
/// expression.
pub(super) struct Operands<'e> {
    pub(super) op: BinOp,
    pub(super) lhs: Option<&'e ir::Expr>,
    pub(super) lhs_ty: &'e str,
    pub(super) rhs: &'e ir::Expr,
    pub(super) rhs_ty: &'e str,
    /// The type of the place for the result.
    pub(super) expected: Option<&'e str>,
    /// For the check of another way to write the operation.
    pub(super) locals: Option<&'e BTreeMap<String, String>>,
}

/// An argument with the wrong integer type, or with one in it: `Vec[Int]`.
#[derive(Debug, Clone)]
pub(super) struct WrongArgument {
    value: ir::Expr,
    expected: String,
}

impl Checker<'_> {
    /// Adds the conversion that helps to an error about the operands, which came after
    /// the first `known` diagnostics.
    pub(super) fn help_with_operands(&mut self, known: usize, operands: &Operands<'_>) {
        let is_new = self.diagnostics.len() > known;
        let is_about_types = |it: &Diagnostic| ["E1230", "E1231", "E1232"].contains(&&*it.code);
        let Some(error) = self.diagnostics.pop_if(|it| is_new && is_about_types(it)) else {
            return;
        };
        let error = self.with_operand_help(error, operands);
        self.diagnostics.push(error);
    }

    fn with_operand_help(&mut self, error: Diagnostic, operands: &Operands<'_>) -> Diagnostic {
        let error = match self.with_chained_comparison(error, operands) {
            Ok(error) => return error,
            Err(error) => error,
        };
        let lhs_ty = self.normalize_type(operands.lhs_ty);
        let rhs_ty = self.normalize_type(operands.rhs_ty);
        let (Some(lhs), Some(rhs)) = (numeric_kind(&lhs_ty), numeric_kind(&rhs_ty)) else {
            return error;
        };
        if lhs_ty == rhs_ty {
            // The operator does not take this type.
            return error;
        }
        let is_for_bits = matches!(operands.op, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor);
        // More bits on the left are another result of a shift.
        let is_shift = operands.op.is_shift();
        if (is_for_bits || is_shift) && (lhs.is_float() || rhs.is_float()) {
            return error;
        }
        let place = operands.expected.map(|ty| self.normalize_type(ty));
        let place = place.filter(|_| !operands.op.is_comparison());
        let place = place.as_deref().and_then(numeric_kind);
        let fits_place = |kind: NumericKind| place.is_none_or(|it| kind.converts_exactly_to(it));
        let left = operands
            .lhs
            .filter(|_| lhs.converts_exactly_to(rhs) && !is_shift && fits_place(rhs));
        let right = rhs.converts_exactly_to(lhs) && fits_place(lhs);
        // `Int` and `Int64` hold the same values: `Int` is the usual one.
        let wide = match left {
            Some(left) if !(right && lhs_ty == "Int") => Some((left, &lhs_ty, &rhs_ty)),
            _ if right => Some((operands.rhs, &rhs_ty, &lhs_ty)),
            _ => None,
        };
        if let Some((operand, narrow, wide)) = wide {
            let error = error.with_help(format!(
                "each '{narrow}' value fits into '{wide}': convert it with `as {wide}`"
            ));
            return match self.conversion_fix(operand, wide) {
                Some(fix) => error.with_fix(fix),
                None => error,
            };
        }
        let holds_both = |ty: &&&str| {
            numeric_kind(ty)
                .is_some_and(|it| lhs.converts_exactly_to(it) && rhs.converts_exactly_to(it))
        };
        let is_fixed = is_shift || place.is_some() || operands.lhs.is_none();
        let both = ["Int", "Int128", "Float64"].iter().find(holds_both);
        match both.filter(|_| !is_fixed) {
            Some(both) => error.with_help(format!(
                "'{both}' holds each value of both types: convert both operands with `as {both}`"
            )),
            None => match self.checked_conversion(&rhs_ty, &lhs_ty) {
                Some(method) => error.with_help(format!(
                    "not each '{rhs_ty}' value fits into '{lhs_ty}': `{method}` gives an `Option`"
                )),
                None => error,
            },
        }
    }

    /// The method that converts a value of the type `from` into the integer type `to`
    /// when it fits.
    fn checked_conversion(&self, from: &str, to: &str) -> Option<String> {
        numeric_kind(from)?;
        numeric_kind(to).filter(|kind| !kind.is_float())?;
        Some(format!(".checked_to_{}()", numeric_method_suffix(to)?))
    }

    /// The edit that writes `(operand as ty)`.
    fn conversion_fix(&self, operand: &ir::Expr, ty: &str) -> Option<SuggestedFix> {
        let span = operand.span;
        let text = self.span_text(span)?;
        let source = self.source.as_deref()?;
        // Two edits of the same text exclude each other.
        let is_inside = |fix: &SuggestedFix| {
            fix.start.is_some_and(|start| start >= span.start)
                && fix.end.is_some_and(|end| end <= span.end)
        };
        let in_file = |it: &&Diagnostic| it.spans.first().is_some_and(|it| it.file == self.file);
        let known = self.diagnostics.iter().filter(in_file);
        if known.flat_map(|it| &it.suggested_fixes).any(is_inside) {
            return None;
        }
        let is_one_part = matches!(
            operand.kind,
            ir::ExprKind::Int(..)
                | ir::ExprKind::Float(..)
                | ir::ExprKind::Var(_)
                | ir::ExprKind::Call { .. }
                | ir::ExprKind::Unary { .. }
                | ir::ExprKind::Try { .. }
                | ir::ExprKind::FieldAccess { .. }
        );
        let converted = match (is_one_part, is_in_parentheses(text)) {
            (true, true) => format!("{} as {ty}", &text[1..text.len() - 1]),
            (false, false) => format!("({text}) as {ty}"),
            _ => format!("{text} as {ty}"),
        };
        let has_parentheses = source[..span.start].trim_end().ends_with('(')
            && source[span.end..].trim_start().starts_with(')');
        Some(SuggestedFix {
            message: format!("convert the operand to '{ty}'"),
            replacement: Some(match has_parentheses {
                true => converted,
                false => format!("({converted})"),
            }),
            start: Some(span.start),
            end: Some(span.end),
            confidence: Confidence::Certain,
        })
    }

    /// The help for `Vec[found_arg]` where the type is `Vec[expected_arg]`.
    pub(super) fn help_with_elements(
        &self,
        (expected, found): (&str, &str),
        (expected_arg, found_arg): (&str, &str),
    ) -> String {
        let kinds = numeric_kind(found_arg).zip(numeric_kind(expected_arg));
        let widens = kinds.is_some_and(|(found, expected)| found.converts_exactly_to(expected));
        match self.checked_conversion(found_arg, expected_arg) {
            Some(method) if !widens => format!(
                "type arguments are invariant: '{found}' is not '{expected}', and not each '{found_arg}' value fits into '{expected_arg}'; use the same integer type in both, or build the value from converted elements (`x{method}` gives an `Option`)"
            ),
            _ => format!(
                "type arguments are invariant: a '{found_arg}' value widens to '{expected_arg}', but '{found}' is not '{expected}'; use the same integer type in both, or build the value from converted elements (`x as {expected_arg}`)"
            ),
        }
    }

    /// Notes that the argument `value` has the type `found` and not `expected`, for
    /// [`fix_types_of_locals`](Self::fix_types_of_locals).
    pub(super) fn note_wrong_argument(&mut self, value: &ir::Expr, expected: &str, found: &str) {
        let expected = self.normalize_type(expected);
        let found = self.normalize_type(found);
        let are_integers =
            parse_integer_kind(&expected).is_some() && parse_integer_kind(&found).is_some();
        let is_variable = matches!(value.kind, ir::ExprKind::Var(_));
        if is_variable
            && (are_integers || type_argument_width_mismatch(&expected, &found).is_some())
        {
            self.wrong_arguments.push(WrongArgument {
                value: value.clone(),
                expected,
            });
        }
    }

    /// Adds a fix to the errors about arguments that are a variable with literals as its
    /// value: the variable can have the type of the parameter when nothing else uses it.
    pub(super) fn fix_types_of_locals(&mut self) {
        let all = std::mem::take(&mut self.wrong_arguments);
        for wrong in &all {
            let Some(fix) = self.type_of_local_fix(wrong, &all) else {
                continue;
            };
            let is_error = |it: &&mut Diagnostic| {
                let place = it.spans.first();
                it.code == "E1214"
                    && place.is_some_and(|it| {
                        it.file == self.file
                            && (it.start, it.end) == (wrong.value.span.start, wrong.value.span.end)
                    })
            };
            if let Some(error) = self.diagnostics.iter_mut().rev().find(is_error) {
                error.suggested_fixes.push(fix);
            }
        }
    }

    fn type_of_local_fix(
        &mut self,
        wrong: &WrongArgument,
        all: &[WrongArgument],
    ) -> Option<SuggestedFix> {
        let ir::ExprKind::Var(name) = &wrong.value.kind else {
            return None;
        };
        let (func, stmt) = self.only_let_of(&wrong.value)?;
        let ir::Stmt::Let {
            mutable: false,
            expr,
            span,
            ..
        } = stmt
        else {
            return None;
        };
        if !is_literal(&expr) {
            return None;
        }
        // Each use must be a place for the new type.
        let mut uses = Vec::new();
        crate::ownership::visit_block(&func.body, &mut |used| {
            if matches!(&used.kind, ir::ExprKind::Var(it) if it == name) {
                uses.push(used.span);
            }
        });
        let places = all.iter().filter(|it| it.expected == wrong.expected);
        let is_place = |place: &Span| places.clone().any(|it| it.value.span == *place);
        if !uses.iter().all(is_place) || !self.literal_has_type(&expr, &wrong.expected) {
            return None;
        }
        let before_value = Span::new(span.start, expr.span.start);
        let place = type_place(self.span_text(before_value)?, name)?;
        let ty = format_type_repr(&wrong.expected);
        Some(SuggestedFix {
            message: format!("give '{name}' the type '{ty}'"),
            replacement: Some(match place.is_empty() {
                true => format!(": {ty}"),
                false => ty,
            }),
            start: Some(before_value.start + place.start),
            end: Some(before_value.start + place.end),
            confidence: Confidence::Certain,
        })
    }

    /// Whether the literal `value` can have the type `ty`.
    fn literal_has_type(&mut self, value: &ir::Expr, ty: &str) -> bool {
        let (found, errors) = self.errors_of(|checker| {
            checker.check_written_type(ty, value.span);
            checker.check_expr_with_expected(
                value,
                &mut BTreeMap::new(),
                &BTreeSet::new(),
                &mut ExprContext::default(),
                false,
                Some(ty),
            )
        });
        errors.is_empty() && types_match_exactly(ty, &self.normalize_type(&found))
    }
}

/// Whether `text` is one expression with parentheses around it.
pub(super) fn is_in_parentheses(text: &str) -> bool {
    let (tokens, _) = lex(text, "");
    let mut depth = 0;
    let closes = tokens.iter().position(|token| {
        match token.kind {
            TokenKind::LParen => depth += 1,
            TokenKind::RParen => depth -= 1,
            _ => {}
        }
        depth == 0
    });
    closes.is_some_and(|at| at > 0 && tokens[at].span.end == text.len())
}

/// A number, or a value that is made from literals only.
fn is_literal(value: &ir::Expr) -> bool {
    match &value.kind {
        ir::ExprKind::Int(_, suffix) => suffix.is_none(),
        ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit => true,
        ir::ExprKind::Unary {
            op: crate::ast::UnaryOp::Neg,
            expr,
        } => matches!(expr.kind, ir::ExprKind::Int(_, None)),
        ir::ExprKind::Call { args, .. } => args.iter().all(is_literal),
        ir::ExprKind::StructInit { fields, .. } => {
            fields.iter().all(|(_, value, _)| is_literal(value))
        }
        _ => false,
    }
}

/// Where the type is in `let name: Type = `, or the empty place for it in `let name = `.
fn type_place(text: &str, name: &str) -> Option<std::ops::Range<usize>> {
    let (tokens, _) = lexer::lex(text, "");
    let tokens: Vec<_> = tokens
        .iter()
        .take_while(|it| it.kind != TokenKind::Eof)
        .collect();
    let is_name = |token: &&lexer::Token| matches!(&token.kind, TokenKind::Ident(it) if it == name);
    let at = tokens.iter().position(is_name)?;
    match &tokens[at + 1..] {
        [equals] if equals.kind == TokenKind::Eq => {
            let end = tokens[at].span.end;
            Some(end..end)
        }
        [colon, ty @ .., equals]
            if colon.kind == TokenKind::Colon && equals.kind == TokenKind::Eq =>
        {
            Some(ty.first()?.span.start..ty.last()?.span.end)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::fix_tests::{diagnostics_for, error_codes, fix_and_recheck};
    use crate::diag_fixes::collect_safe_fix_plan;

    /// `main` with these statements after functions for each integer type.
    fn program(statements: &str) -> String {
        format!(
            "import std.vec;\n\
             fn small(n: UInt8) -> Int {{ n as Int }}\n\
             fn bytes(v: Vec[UInt8]) -> Int {{ v.len() }}\n\
             fn numbers(v: Vec[Int]) -> Int {{ v.len() }}\n\
             fn signed(v: Vec[Int32]) -> Int {{ v.len() }}\n\
             fn unsigned(v: Vec[UInt32]) -> Int {{ v.len() }}\n\
             fn some(v: Option[UInt8]) -> Int {{ 0 }}\n\
             fn a() -> Int32 {{ 5 }}\n\
             fn main() -> Int {{\n{statements}\n    0\n}}\n"
        )
    }

    fn helps(source: &str) -> String {
        let found = diagnostics_for(source);
        let helps = found.iter().flat_map(|it| it.help.iter().cloned());
        helps.collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn the_narrower_operand_is_converted() {
        for (statements, fixed) in [
            // The example of #545.
            (
                "let a: Int32 = 5; let b = 5; let c = a == b;",
                "(a as Int) == b",
            ),
            (
                "let a = 5; let b = 5i32; let c = a != b;",
                "a != (b as Int)",
            ),
            (
                "let a = 5u8; let b = 5i16; let c = a < b;",
                "(a as Int16) < b",
            ),
            ("let b = 5; let c = a() >= b;", "(a() as Int) >= b"),
            ("let a = 5i32; let b = 7; let c = a + b;", "(a as Int) + b"),
            (
                "let a = 5i32; let b = 7; let c = b - -a;",
                "b - (-a as Int)",
            ),
            (
                "let a = 5i32; let b = 7; let c = b * (a + a);",
                "b * ((a + a) as Int)",
            ),
            (
                "let a = 5i32; let b = 7; let c = b * (a);",
                "b * (a as Int)",
            ),
            ("let a = 5i32; let b = 7; let c = b % a;", "b % (a as Int)"),
            ("let a = 5u8; let b = 7; let c = b & a;", "b & (a as Int)"),
            ("let a = 5u8; let b = 7; let c = b << a;", "b << (a as Int)"),
            (
                "let a = 5i64; let b = 7; let c = b == a;",
                "b == (a as Int)",
            ),
            (
                "let a = 5i64; let b = 7; let c = a == b;",
                "(a as Int) == b",
            ),
            (
                "let a = 1.5f32; let b = 2.5; let c = a < b;",
                "(a as Float64) < b",
            ),
            (
                "let a = 5i32; let b = 2.5; let c = a * b;",
                "(a as Float64) * b",
            ),
            ("let a = 5i32; let mut b = 7; b += a;", "b += (a as Int);"),
            (
                "let a = 5i32; let b = 7; let c: Int = a + b;",
                "(a as Int) + b",
            ),
            (
                "let a = 5u8 as Int16; let b = 7; let c = a == b;",
                "(a as Int) == b",
            ),
            (
                "let a = 5u8; let b = 7; let c = (a as Int16) == b;",
                "(a as Int16 as Int) == b",
            ),
            (
                "let a = 5i32; let b = 7; let c = (if b > 1 { a } else { a }) == b;",
                "((if b > 1 { a } else { a }) as Int) == b",
            ),
        ] {
            let text = fix_and_recheck(&program(statements));
            assert!(text.contains(fixed), "{fixed}\n{text}");
        }
    }

    /// The fix has an error of its own, or changes the meaning.
    #[test]
    fn a_conversion_that_does_not_help_is_no_fix() {
        for (statements, help) in [
            (
                "let a = 5i32; let b = 5u32; let c = a == b;",
                "'Int' holds each value of both types: convert both operands with `as Int`",
            ),
            (
                "let a = 5; let b = 5u64; let c = a == b;",
                "with `as Int128`",
            ),
            (
                "let a = 5i32; let b = 7; let c: Int32 = a + b;",
                "`.checked_to_i32()` gives an `Option`",
            ),
            (
                "let mut a = 5i32; let b = 7; a += b;",
                "not each 'Int' value fits into 'Int32'",
            ),
            (
                "let a = 5u8; let b = 7; let c = a << b;",
                "`.checked_to_u8()`",
            ),
            ("let a = 5; let b = 7.5; let c = a < b;", ""),
        ] {
            let source = program(statements);
            let found = diagnostics_for(&source);
            assert!(!error_codes(&found).is_empty(), "{statements}");
            assert!(helps(&source).contains(help), "{statements}\n{found:#?}");
            let fixes = found.iter().flat_map(|it| &it.suggested_fixes);
            assert_eq!(fixes.count(), 0, "{found:#?}");
        }
    }

    #[test]
    fn two_operands_of_the_same_type_need_no_conversion() {
        let rem = "`math.rem(a, b)` of `std.math` is the remainder of two `Float` values";
        for (statements, help) in [
            ("let c = 5.5 % 2.0;", rem),
            ("let mut c = 5.5; c %= 2.0;", rem),
            ("let c = 5.5f32 % 2.0f32;", rem),
            ("let c = 5.5 & 2.0;", ""),
            ("let c = 5.5 | 2.0;", ""),
            ("let c = 5.5 ^ 2.0;", ""),
            ("let c = 5.5 << 2.0;", ""),
            ("let c = 5.5 >> 2.0;", ""),
            ("let c = 5.5 >>> 2.0;", ""),
            // `Float` is a name for `Float64`.
            (
                "let a: Float = 5.5; let b: Float64 = 2.0; let c = a % b;",
                rem,
            ),
            // The operator has no operands of the wider type.
            ("let c = 5u8 & 2.0;", ""),
            ("let c = 5.5 ^ 2.0f32;", ""),
        ] {
            let source = program(statements);
            let found = diagnostics_for(&source);
            assert_eq!(error_codes(&found), ["E1230"], "{statements}");
            assert_eq!(helps(&source), help, "{statements}");
            let fixes = found.iter().flat_map(|it| &it.suggested_fixes);
            assert_eq!(fixes.count(), 0, "{found:#?}");
        }
    }

    #[test]
    fn errors_in_an_operand_do_not_give_edits_of_the_same_text() {
        let source = program("let a = 5i32; let b = 7; let c = small_of(a == b) == b;")
            + "fn small_of(x: Bool) -> Int32 { 5 }\n";
        let found = diagnostics_for(&source);
        assert_eq!(error_codes(&found), ["E1231", "E1231"], "{found:#?}");
        let plan = collect_safe_fix_plan(&found);
        assert!(plan.conflicts.is_empty(), "{plan:#?}");
        assert_eq!(plan.applied_edits.len(), 1, "{plan:#?}");
    }

    #[test]
    fn the_help_says_whether_the_elements_fit() {
        for (statements, expected) in [
            (
                "let v: Vec[UInt8] = vec.new_vec(); let v = vec.push(v, 1); let _ = numbers(v);",
                "a 'UInt8' value widens to 'Int', but 'Vec[UInt8]' is not 'Vec[Int]'",
            ),
            (
                "let v = vec.push(vec.new_vec(), a() as Int); let _ = bytes(v);",
                "not each 'Int' value fits into 'UInt8'; use the same integer type in both, or build the value from converted elements (`x.checked_to_u8()` gives an `Option`)",
            ),
            (
                "let v = vec.push(vec.new_vec(), a()); let _ = unsigned(v);",
                "not each 'Int32' value fits into 'UInt32'",
            ),
            (
                "let v = vec.push(vec.new_vec(), 5u32); let _ = signed(v);",
                "`x.checked_to_i32()`",
            ),
        ] {
            let help = helps(&program(statements));
            assert!(help.contains(expected), "{statements}\n{help}");
            assert_eq!(help.contains("widens"), expected.contains("widens"), "{help}");
        }
    }

    #[test]
    fn a_local_with_a_literal_gets_the_type_of_its_only_uses() {
        for (statements, fixed) in [
            ("let n = 5; let _ = small(n);", "let n: UInt8 = 5;"),
            (
                "let n: Int = 5; let _ = small(n); let _ = small(n);",
                "let n: UInt8 = 5;",
            ),
            (
                "let v = [1, 255]; let _ = bytes(v);",
                "let v: Vec[UInt8] = [1, 255];",
            ),
            (
                "let v: Vec[Int] = [1, 2]; let _ = bytes(v);",
                "let v: Vec[UInt8] = [1, 2];",
            ),
            (
                "let v: Vec[Int] = vec.new_vec(); let _ = bytes(v);",
                "let v: Vec[UInt8] = vec.new_vec();",
            ),
            (
                "let v = [-1]; let _ = signed(v);",
                "let v: Vec[Int32] = [-1];",
            ),
            (
                "let o: Option[Int] = Some(3); let _ = some(o);",
                "let o: Option[UInt8] = Some(3);",
            ),
        ] {
            let text = fix_and_recheck(&program(statements));
            assert!(text.contains(fixed), "{fixed}\n{text}");
        }
        for statements in [
            // The value does not fit.
            "let n = 256; let _ = small(n);",
            "let v = [1, -1]; let _ = bytes(v);",
            // Something else needs the old type.
            "let n = 5; let _ = small(n); let m: Int = n + 1000;",
            "let v = [1]; let _ = bytes(v); let _ = numbers(v);",
            "let v = [1]; let _ = bytes(v); let _ = signed(v);",
            "let n = 5; let _ = small(n); let f = |x: Int| -> Int { x + n };",
            // Another value than a literal.
            "let k = 5; let n = k; let _ = small(n); let m = k + 1000;",
            "let n = 5i64; let _ = small(n);",
            "let n = ~5; let _ = small(n);",
            "let mut n = 5; let _ = small(n); n = 300;",
            // Two variables with one name.
            "let n = 5; let n = 6; let _ = small(n);",
        ] {
            let found = diagnostics_for(&program(statements));
            assert!(!error_codes(&found).is_empty(), "{statements}");
            let fixes = found.iter().flat_map(|it| &it.suggested_fixes);
            assert_eq!(fixes.count(), 0, "{statements}\n{found:#?}");
        }
    }
}
