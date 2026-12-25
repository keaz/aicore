//! What a program cannot use of `std` (`E2102`): the number of a file, a socket or another
//! resource, the memory of a `Vec`, and the functions that make a value of a number. A
//! program that could set them would use, or close, what belongs to somebody else.

use super::*;
use crate::ownership::{names_with, visit_block};

/// The most functions that a help text lists.
const MAX_MAKERS: usize = 3;

/// What changes the length of a `Vec`, for the help texts.
const CHANGE_LENGTH: &str = "`vec.push`, `vec.pop` and `vec.clear` change the length of a `Vec`";

/// The help for a program that made a second name for a file or a connection, because
/// several values use it.
fn how_to_share(name: &str) -> Option<String> {
    let what = match name {
        "FileHandle" => "a file",
        "TcpStream" | "TlsStream" => "a connection",
        "UdpSocket" => "a socket",
        _ => return None,
    };
    Some(format!(
        "to share {what} between several values, keep it in a `Mutex[{name}]`: see docs/agent-recipes/memory-ownership.md#share-one-connection"
    ))
}

/// Whether a value of the type `base` can be in a value of type `ty` that a function
/// returns.
fn makes(ty: &str, base: &str) -> bool {
    let found = base_type_name(ty);
    let is_around = matches!(found, "Option" | "Result" | TUPLE_INTERNAL_NAME);
    let args = extract_generic_args(ty).unwrap_or_default();
    found == base || is_around && args.iter().any(|arg| makes(arg, base))
}

/// The last expression of an arm, also in a block.
fn result_of(body: &ir::Expr) -> &ir::Expr {
    match &body.kind {
        ir::ExprKind::Block { block } => block.tail.as_deref().map_or(body, result_of),
        _ => body,
    }
}

/// Whether the pattern is for the case without a value.
fn is_failure(pattern: &ir::Pattern) -> bool {
    match &pattern.kind {
        ir::PatternKind::Variant { name, .. } => {
            matches!(name.rsplit("::").next(), Some("Err" | "None"))
        }
        ir::PatternKind::Wildcard => true,
        _ => false,
    }
}

impl Checker<'_> {
    /// Reports the literal of a `std` type with a field that the current module cannot
    /// use, and returns its type.
    pub(super) fn refuse_std_literal(
        &mut self,
        name: &str,
        info: &StructInfo,
        literal: &ir::Expr,
        expected: Option<&str>,
    ) -> Option<String> {
        let is_hidden = |visibility: &Visibility| {
            !self.field_is_accessible_from_current(&info.module, *visibility)
        };
        let mut fields = info.field_visibility.iter();
        let (field, _) = fields
            .find(|(_, visibility)| is_std_module_name(&info.module) && is_hidden(visibility))?;
        let error = self.std_literal_diagnostic((&info.module, name), field, literal);
        self.diagnostics.push(error);
        let expected = expected.map(|ty| self.normalize_type(ty));
        if let Some(expected) = expected.filter(|ty| base_type_name(ty) == name) {
            return Some(expected);
        }
        let args = vec!["<?>"; info.generics.len()].join(", ");
        Some(match info.generics.is_empty() {
            true => name.to_string(),
            false => format!("{name}[{args}]"),
        })
    }

    /// `E2102` for a function or type that only the modules of `std` can use.
    pub(super) fn std_item_diagnostic(
        &self,
        kind: &str,
        item: &str,
        span: crate::span::Span,
    ) -> Diagnostic {
        let message = format!("{kind} '{item}' belongs to `std`, and a program cannot use it");
        Diagnostic::error("E2102", message, self.file, span).with_help(
            "`std` keeps it for its own modules: use the documented functions of the module",
        )
    }

    /// `E2102` for `value.field`, an assignment to it, or the field in a pattern.
    pub(super) fn std_field_diagnostic(
        &self,
        struct_name: &str,
        field: &str,
        span: crate::span::Span,
    ) -> Diagnostic {
        let owner = Self::unqualified_name(struct_name);
        let help = match (owner, field) {
            ("Vec", "cap") => "`vec.vec_cap(v)` gives the capacity",
            ("Vec", _) => "read and change the elements with `v[i]` and the functions of `std.vec`",
            ("Set", _) => "the functions of `std.set` read and change a set",
            _ => "pass the value itself: it is open as long as the program has it, and the `Result` of the call that makes it says whether that worked",
        };
        let message =
            format!("field '{owner}.{field}' belongs to `std`, and a program cannot use it");
        let error = Diagnostic::error("E2102", message, self.file, span).with_help(help);
        match how_to_share(owner) {
            Some(share) => error.with_help(share),
            None => error,
        }
    }

    /// `E2102` for a literal such as `FileHandle { handle: 0 }`, with the functions that
    /// return such a value. In the arm of a `match` for a failure the help names the way
    /// out, and in `main` the fix is that way out.
    fn std_literal_diagnostic(
        &self,
        (module, struct_name): (&str, &str),
        field: &str,
        literal: &ir::Expr,
    ) -> Diagnostic {
        let owner = Self::unqualified_name(struct_name);
        let message = format!(
            "a program cannot make a '{owner}' by hand: its field '{field}' belongs to `std`"
        );
        let mut error = Diagnostic::error("E2102", message, self.file, literal.span);
        if let Some(makers) = self.makers_of(module, struct_name) {
            error = error.with_help(makers);
        }
        if !self.is_result_of_failed_arm(literal) {
            return match how_to_share(owner) {
                Some(share) => error.with_help(share),
                None => error,
            };
        }
        let is_main = self.current_function == Some(self.current_function_key_for("main"))
            && self.current_function_ret_type.as_deref() == Some("Int")
            && self.closure_depth == 0;
        if !is_main {
            return error.with_help(
                "this arm has no value to go on with: return the error to the caller, or do the work in the arm that has the value",
            );
        }
        error
            .with_help("this arm has no value to go on with: leave `main` with `return 1`")
            .with_fix(SuggestedFix {
                message: format!("leave `main` instead of going on without a '{owner}'"),
                replacement: Some("return 1".to_string()),
                start: Some(literal.span.start),
                end: Some(literal.span.end),
            })
    }

    /// The functions of `module` that return a value of the type.
    fn makers_of(&self, module: &str, struct_name: &str) -> Option<String> {
        let short = module.rsplit('.').next().unwrap_or(module);
        if Self::unqualified_name(struct_name) == "Vec" {
            return Some("write the elements: `[1, 2]`, or `[]` for none".to_string());
        }
        let functions = self.module_functions.iter().filter(|(function, sig)| {
            let infos = &self.resolution.module_function_infos;
            let takes_one = sig.params.iter().any(|param| makes(param, struct_name));
            function.0 == module
                && !function.1.contains("::")
                && infos
                    .get(*function)
                    .is_some_and(|info| self.function_is_accessible_from_current(module, info))
                && !takes_one
                && makes(&self.normalize_type(&sig.ret), struct_name)
        });
        let mut names: Vec<_> = functions
            .map(|((_, name), _)| format!("{short}.{name}(..)"))
            .collect();
        names.sort_by_key(|name| (name.len(), name.clone()));
        names.truncate(MAX_MAKERS);
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        (!names.is_empty()).then(|| format!("{} returns one", names_with("or", &names)))
    }

    /// Whether `literal` is what an arm for `Err` or `None` gives in the function being
    /// checked.
    fn is_result_of_failed_arm(&self, literal: &ir::Expr) -> bool {
        let functions = self.program.items.iter().flat_map(|item| match item {
            ir::Item::Function(func) => std::slice::from_ref(func),
            ir::Item::Impl(def) => def.methods.as_slice(),
            _ => &[],
        });
        let mut found = false;
        for function in functions {
            visit_block(&function.body, &mut |expr| {
                if let ir::ExprKind::Match { arms, .. } = &expr.kind {
                    found |= arms.iter().any(|arm| {
                        is_failure(&arm.pattern) && result_of(&arm.body).node == literal.node
                    });
                }
            });
        }
        found
    }

    /// `E2102` for an assignment to `v.len`: a program can read the field, and a length
    /// that is not that of the memory would read what is behind it. Returns whether it
    /// reported.
    pub(super) fn refuse_length_change(
        &mut self,
        owner: &str,
        field: &str,
        place: &str,
        span: crate::span::Span,
    ) -> bool {
        let is_length = field == "len" && base_type_name(owner) == "Vec";
        if !is_length || is_std_module_name(&self.current_module_name()) {
            return false;
        }
        let message =
            format!("a program cannot change '{place}': the length of a `Vec` belongs to `std`");
        self.diagnostics
            .push(Diagnostic::error("E2102", message, self.file, span).with_help(CHANGE_LENGTH));
        true
    }

    /// [`Self::refuse_length_change`] for `&mut v.len` and for a `&mut self` method on it.
    pub(super) fn refuse_length_borrow(
        &mut self,
        borrowed: &ir::Expr,
        place: &str,
        span: crate::span::Span,
    ) -> bool {
        let ir::ExprKind::FieldAccess { base, field } = &borrowed.kind else {
            return false;
        };
        let owner = self.type_with_fields(base);
        self.refuse_length_change(&owner, field, place, span)
    }
}
