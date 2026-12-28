//! The limit for the size of a type.
//!
//! A program does not have to write a large type to have one. `[[[1]]]` has a level for
//! each bracket, and after `let b = (a, a); let c = (b, b); ..` each type is twice as long
//! as the one before. The checker compares types as text, and reads each part of it again,
//! so without a limit a short program can take hours.

use std::collections::BTreeSet;

use super::projection::has_projection;
use super::{ir, Checker, Diagnostic};
use crate::parser::MOST_TYPE_LEVELS;
use crate::span::Span;

/// The longest text of a type, in bytes.
const MOST_BYTES: usize = 64 * 1024;

/// The aliases that the checker replaces now, each in the target of the one before.
#[derive(Default)]
pub(super) struct OpenAliases {
    names: BTreeSet<String>,
    /// A target is too large. The checker stops then.
    pub is_too_large: bool,
}

impl OpenAliases {
    /// `false` when `name` is open already.
    pub fn insert(&mut self, name: String) -> bool {
        self.is_too_large |= self.names.len() >= MOST_TYPE_LEVELS;
        self.names.insert(name)
    }

    pub fn remove(&mut self, name: &str) {
        self.names.remove(name);
    }
}

/// Whether `ty` has more levels or more text than a type can have.
pub(super) fn is_too_large(ty: &str) -> bool {
    // Each level has two brackets.
    if ty.len() <= 2 * MOST_TYPE_LEVELS {
        return false;
    }
    let mut open = 0usize;
    let mut levels = 0usize;
    for letter in ty.bytes() {
        match letter {
            b'[' | b'(' => open += 1,
            b']' | b')' => open = open.saturating_sub(1),
            _ => {}
        }
        levels = levels.max(open);
    }
    levels > MOST_TYPE_LEVELS || ty.len() > MOST_BYTES
}

/// A load error normally hides the semantic diagnostics, except if the checker
/// stops at its type limit. A body that only uses scalar operations and closed
/// types cannot construct such a type. Keep the full check for aliases, compound
/// declarations and expressions that can grow a type, including tuples and calls.
pub(crate) fn may_exceed_type_limit(program: &ir::Program) -> bool {
    if program
        .types
        .iter()
        .any(|ty| is_too_large(&ty.repr) || has_projection(&ty.repr))
    {
        return true;
    }
    for item in &program.items {
        let ir::Item::Function(func) = item else {
            return true;
        };
        if !func.generics.is_empty() || super::decode_internal_type_alias(&func.name).is_some() {
            return true;
        }
        let mut grows = false;
        let mut visit = |expr: &ir::Expr| {
            grows |= matches!(
                expr.kind,
                ir::ExprKind::Call { .. }
                    | ir::ExprKind::Closure { .. }
                    | ir::ExprKind::Borrow { .. }
                    | ir::ExprKind::StructInit { .. }
            );
        };
        crate::ownership::visit_block(&func.body, &mut visit);
        for clause in func.requires.iter().chain(&func.ensures) {
            crate::ownership::visit_expr(clause, &mut visit);
        }
        if grows {
            return true;
        }
    }
    false
}

impl Checker<'_> {
    /// `ty`, or an unknown type when it is too large.
    pub(super) fn limited(&self, ty: String) -> String {
        if !is_too_large(&ty) {
            return ty;
        }
        self.has_too_large_type.set(true);
        "<?>".to_string()
    }

    /// `ty` without aliases, or an unknown type when that is too large.
    pub(super) fn expanded_type(&self, ty: &str) -> String {
        let mut open = OpenAliases::default();
        let expanded = self.expand_aliases(ty, &mut open);
        if open.is_too_large {
            self.has_too_large_type.set(true);
            return "<?>".to_string();
        }
        self.limited(expanded)
    }

    /// Whether the checker stops because a type in a declaration is too large. This is the
    /// first step: later the checker could not say where the type is.
    pub(super) fn stop_at_large_declaration(&mut self) -> bool {
        for (index, item) in self.program.items.iter().enumerate() {
            let functions = match item {
                ir::Item::Function(func) => std::slice::from_ref(func),
                ir::Item::Trait(def) => &def.methods,
                ir::Item::Impl(def) => &def.methods,
                _ => &[],
            };
            let params = functions.iter().flat_map(|func| &func.params);
            let results = functions.iter().map(|func| (func.ret_type, func.span));
            let mut types: Vec<_> = params.map(|it| (it.ty, it.span)).chain(results).collect();
            match item {
                ir::Item::Struct(def) => types.extend(def.fields.iter().map(|it| (it.ty, it.span))),
                ir::Item::Enum(def) => {
                    let payload = |it: &ir::VariantDef| Some((it.payload?, it.span));
                    types.extend(def.variants.iter().filter_map(payload));
                }
                ir::Item::Impl(def) => types.extend(def.target.map(|ty| (ty, def.span))),
                _ => {}
            }
            for (ty, span) in types {
                let Some(ty) = self.types.get(&ty).cloned() else {
                    continue;
                };
                if has_projection(&ty) {
                    // The checker finds out what it is in the steps after this one.
                    continue;
                }
                self.normalize_type(&ty);
                if self.has_too_large_type.get() {
                    self.activate_item_file(index);
                    return self.stop_at_too_large_type(span);
                }
            }
        }
        false
    }

    /// Whether the checker stops because a type at `span` is too large, or did so before.
    /// The types that contain this one are too large too, and each of them takes long, so
    /// `E1381` is the last error of the checker.
    pub(super) fn stop_at_too_large_type(&mut self, span: Span) -> bool {
        if self.has_too_large_type.get() && self.diagnostics_at_stop.is_none() {
            let message = format!(
                "a type here has more than {MOST_TYPE_LEVELS} levels, or more than {MOST_BYTES} bytes when it is written out"
            );
            let help = "a `struct` has a name of its own, whatever is in it: use one for a part of the type";
            let error = Diagnostic::error("E1381", message, self.file, span).with_help(help);
            self.diagnostics.push(error);
            self.diagnostics_at_stop = Some(self.diagnostics.len());
        }
        self.diagnostics_at_stop.is_some()
    }
}
