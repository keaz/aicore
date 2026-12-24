//! The type of an `if`, `match` or `loop` whose paths give different types.
//!
//! An integer widens where a type is expected, and the end of a path is such a place:
//! in `if known { count } else { byte }` the `UInt8` becomes an `Int`. In the same
//! way a value becomes a `dyn Trait` value where one is expected.
//! `break None` in one path gets its type from `break Some(n)` in another.

use super::*;

impl Checker<'_> {
    /// The type of an expression whose `paths` give different types that turn into
    /// one: a `dyn` type, or an integer type. Code generation gives each path this
    /// type (`Generator::lower_expr_with_expected`).
    pub(super) fn converted_type_of_paths(
        &self,
        paths: &[&str],
        expected_ty: Option<&str>,
    ) -> Option<String> {
        self.dyn_type_of_paths(paths, expected_ty)
            .or_else(|| self.integer_type_of_paths(paths, expected_ty))
    }

    /// The `dyn` type that each of the `paths` turns into: the expected one, or the
    /// type of one of them. `None` when all paths have the same type, and when one
    /// has no value: `()` is also the type of a missing `else`.
    fn dyn_type_of_paths(&self, paths: &[&str], expected_ty: Option<&str>) -> Option<String> {
        if paths.windows(2).all(|pair| pair[0] == pair[1]) || paths.contains(&"()") {
            return None;
        }
        let holds_all = |ty: &&str| {
            parse_dyn_trait_name(&self.normalize_type(ty)).is_some()
                && paths.iter().all(|path| self.types_compatible(ty, path))
        };
        let candidates = expected_ty.into_iter().chain(paths.iter().copied());
        candidates.into_iter().find(holds_all).map(str::to_string)
    }

    /// Adds to the last error, which is about `paths` of different types, the path
    /// that does not turn into the expected `dyn` type.
    pub(super) fn explain_dyn_paths(&mut self, paths: &[&str], expected_ty: Option<&str>) {
        let Some(expected) = expected_ty.map(|ty| self.normalize_type(ty)) else {
            return;
        };
        let Some(name) = parse_dyn_trait_name(&expected) else {
            return;
        };
        let has_no_impl = |path: &&&str| **path != "()" && !self.types_compatible(&expected, path);
        if let Some(path) = paths.iter().find(has_no_impl) {
            let help =
                format!("'{expected}' is expected, and '{path}' has no `impl {name}[{path}]`");
            self.help_last_error(&help);
        }
    }

    /// The integer type that holds the values of all `paths`: the expected one, or
    /// the widest of them. `None` when a path has another type, or when no such
    /// type is among them (`Int8` and `UInt8`).
    fn integer_type_of_paths(&self, paths: &[&str], expected_ty: Option<&str>) -> Option<String> {
        let kind_of = |ty: &str| parse_integer_kind(&self.normalize_type(ty));
        let kinds: Vec<_> = paths.iter().copied().map(kind_of).collect::<Option<_>>()?;
        let holds_all = |ty: &&str| {
            kind_of(ty).is_some_and(|kind| {
                let mut kinds = kinds.iter();
                kinds.all(|path| integer_conversion_is_lossless(kind, *path))
            })
        };
        let candidates = expected_ty.into_iter().chain(paths.iter().copied());
        candidates.into_iter().find(holds_all).map(str::to_string)
    }

    /// The type of a loop that ends with `breaks`, the type and the place of each
    /// `break` of it.
    pub(super) fn type_of_breaks(
        &mut self,
        breaks: &[(String, crate::span::Span)],
        expected_ty: Option<&str>,
    ) -> Option<String> {
        let types: Vec<_> = breaks.iter().map(|(ty, _)| ty.as_str()).collect();
        if let Some(ty) = self.converted_type_of_paths(&types, expected_ty) {
            return Some(ty);
        }
        let (first, _) = breaks.first()?;
        let mut joined = first.clone();
        for (ty, span) in &breaks[1..] {
            if self.types_compatible(&joined, ty) {
                joined = self.merge_compatible_types(&joined, ty);
                continue;
            }
            self.diagnostics.push(
                Diagnostic::error(
                    "E1274",
                    format!("break type '{ty}' does not match loop break type '{first}'"),
                    self.file,
                    *span,
                )
                .with_help("ensure every `break` in the loop has the same type"),
            );
            self.explain_dyn_paths(&[ty], expected_ty);
        }
        Some(joined)
    }
}
