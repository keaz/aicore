//! What a `for` loop calls to step through a value. The value can have a type parameter
//! or an associated type as its type, such as `it` in
//! `fn sum[I: Iterator[Item = Int]](it: I) -> Int`.

use super::trait_methods::ITERATOR_MODULE;
use super::*;

/// What a `for` loop calls first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LoopStart {
    /// The method `iter`, which returns the iterator.
    Iter,
    /// Nothing: the value is the iterator.
    Value,
}

impl Checker<'_> {
    /// How a loop over a value of the type `ty` starts. `name` is the type without its
    /// type arguments. A method `iter` of another trait does not count when the type has
    /// the `next` of an iterator.
    pub(super) fn loop_start(&self, ty: &str, name: &str) -> Option<LoopStart> {
        let is_param = self.is_type_param(ty);
        if is_param {
            if let Some(start) = self.loop_start_of_param(ty) {
                return Some(start);
            }
        }
        let [iter, next] = ["iter", "next"].map(|method| format!("{name}::{method}"));
        let has = |method: &String| {
            (!is_param && self.functions.contains_key(method))
                || self.has_iteration_for_all(ty, method)
        };
        if has(&iter) && (self.has_loop_method(&iter) || !self.has_loop_method(&next)) {
            return Some(LoopStart::Iter);
        }
        has(&next).then_some(LoopStart::Value)
    }

    /// Whether an `impl` for all types with a bound, such as `impl[T: Steps] Iterator[T]`,
    /// gives `ty` the method.
    fn has_iteration_for_all(&self, ty: &str, method: &str) -> bool {
        let choice = self.choose_method(method, Some(ty), true);
        let choice = choice.filter(|choice| !choice.is_last);
        choice.is_some_and(|choice| choice.function.is_ok())
    }

    /// How a loop over a value of the type parameter `ty` starts, by the bounds of
    /// `ty`. As for other types, the traits of `std.iterator` go before a trait that
    /// only has a method with the name.
    fn loop_start_of_param(&self, ty: &str) -> Option<LoopStart> {
        let iter = self.find_trait_bound_methods(ty, "iter");
        let next = self.find_trait_bound_methods(ty, "next");
        let is_known =
            |methods: &[TraitBoundMethod]| methods.iter().any(|it| self.is_iteration(it));
        if is_known(&iter) || (!iter.is_empty() && !is_known(&next)) {
            return Some(LoopStart::Iter);
        }
        (!next.is_empty()).then_some(LoopStart::Value)
    }

    /// When several bounds of the type parameter `ty` have the method `name`, the call
    /// `node` of a loop means the one of `std.iterator`.
    pub(super) fn choose_iteration(&mut self, ty: &str, name: &str, node: ir::NodeId) {
        let methods = self.find_trait_bound_methods(ty, name);
        if let Some(method) = methods.into_iter().find(|it| self.is_iteration(it)) {
            self.chosen_bounds.insert(node, method);
        }
    }

    fn is_iteration(&self, method: &TraitBoundMethod) -> bool {
        let info = self.resolution.traits.get(&method.of.name);
        info.is_some_and(|info| info.module == ITERATOR_MODULE)
    }

    /// Whether the binding `pending` with the open type `ty` belongs to a loop: it is a
    /// hidden one, or a loop over it told already that the type is not known. Reports
    /// the loop once, with the words of the program. After an earlier error the type can
    /// be open because of it, so there is no second error.
    pub(super) fn is_of_open_loop(
        &mut self,
        pending: &PendingLet<'_>,
        ty: &str,
        scope: &BTreeMap<String, String>,
    ) -> bool {
        if self.open_loop_values.remove(&pending.name) {
            return true;
        }
        let is_open = |name: &String| {
            scope
                .get(name)
                .is_some_and(|ty| contains_unresolved_type(ty))
        };
        let is_iter = pending.name.starts_with(FOR_ITER_BINDING_PREFIX);
        if let Some(id) = pending.name.strip_prefix(FOR_STEP_BINDING_PREFIX) {
            if is_open(&format!("{FOR_ITER_BINDING_PREFIX}{id}")) {
                return true;
            }
        } else if !is_iter {
            return false;
        }
        if self.error_count() > 0 {
            return true;
        }
        // `LazyIter[T, Vec[T]]` steps through a `Vec[T]`, and so does its `IterStep`.
        let is_of_std = matches!(base_type_name(ty), "LazyIter" | "IterStep");
        let args = extract_generic_args(ty).filter(|_| is_of_std);
        let collection = args.and_then(|args| args.into_iter().nth(1));
        let example = collection.as_deref().unwrap_or(ty).replace("<?>", "Int");
        let value = match &pending.expr.kind {
            ir::ExprKind::Call { args, .. } if is_iter => args.first(),
            _ => None,
        };
        let name = value.and_then(|value| match &value.kind {
            ir::ExprKind::Var(name) => Some(name).filter(|name| is_open(name)),
            _ => None,
        });
        let (items, help) = match name {
            Some(name) => {
                self.open_loop_values.insert(name.clone());
                (
                    format!("of '{name}'"),
                    format!("write the type at the binding: `let {name}: {example} = ..;`"),
                )
            }
            None => (
                "of this `for` loop".to_string(),
                format!(
                    "bind the value with its type before the loop: `let items: {example} = ..;`"
                ),
            ),
        };
        let message = format!("cannot infer the type of the items {items}");
        let span = value.map_or(pending.span, |value| value.span);
        self.diagnostics
            .push(Diagnostic::error("E1204", message, self.file, span).with_help(help));
        true
    }
}
