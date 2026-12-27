//! The control effect `change`: a function value has it when a call changes what the
//! closure captured.
//!
//! Such a call changes a `Map` or `Set` that the closure owns, or something behind a
//! `RefMut`. Its type then says `Fn() -> Int effects { change }`, and a place for a
//! function without effects refuses it (`E2016`). The effect ends in a named function,
//! because the signature of one shows by its parameters what it changes (`E1378`).
//!
//! Only the ownership analysis can say which closures these are
//! ([`crate::ownership::changing_closures`]), and it needs a checked program. So a program
//! with such a closure is checked again with them. In that check, the call of a function
//! value with `change` can give one more closure the effect. The set only grows, so this
//! comes to an end.

use std::borrow::Cow;

use super::drop_effects::Surroundings;
use super::*;
use crate::effects::CHANGE;
use crate::ownership::{CapturedChange, ChangingClosures};

/// The changes that a check of the program knows.
#[derive(Default)]
pub(super) struct ChangesInCheck {
    pub(super) closures: ChangingClosures,
    /// The ones in the current function.
    in_function: Vec<CapturedChange>,
}

/// Whether a closure in `program` can have captured something that it changes.
pub fn can_have_changes(program: &ir::Program) -> bool {
    let functions = program.items.iter().flat_map(ir::Item::functions);
    let mut found = false;
    for func in functions {
        crate::ownership::visit_block(&func.body, &mut |expr| {
            if let ir::ExprKind::Closure { params, body, .. } = &expr.kind {
                found = found || crate::ownership::captures_a_variable(params, body);
            }
        });
    }
    found
}

/// Gives the closures that change what they captured the effect `change`. `output` is the
/// check of `program`, and `applied` is the program with it.
pub fn add_change_effects(
    output: &mut TypecheckOutput,
    program: &ir::Program,
    applied: &mut ir::Program,
    around: Surroundings<'_>,
) {
    loop {
        let mut closures = output.changing_closures.clone();
        for (closure, change) in crate::ownership::changing_closures(applied, output) {
            closures.entry(closure).or_insert(change);
        }
        if closures.len() == output.changing_closures.len() {
            return;
        }
        let mut checker = Checker::of(program, around);
        checker.changes.closures = closures;
        checker.text_types.known = output.types_of_uses.clone();
        checker.run();
        *output = checker.finish();
        applied.clone_from(program);
        crate::driver::apply_typecheck_output(applied, output);
    }
}

/// The effects that the code with a call has from it.
pub(super) fn without_change(effects: &Effects) -> Cow<'_, Effects> {
    if !effects.contains(CHANGE) {
        return Cow::Borrowed(effects);
    }
    let mut effects = effects.clone();
    effects.remove(CHANGE);
    Cow::Owned(effects)
}

impl Checker<'_> {
    pub(super) fn use_change_of_closure(&mut self, closure: ir::NodeId, effects: &mut Effects) {
        if let Some(change) = self.changes.closures.get(&closure) {
            effects.insert(CHANGE.to_string());
            if !self.changes.in_function.contains(change) {
                self.changes.in_function.push(change.clone());
            }
        }
    }

    pub(super) fn forget_changes_of_closures(&mut self) {
        self.changes.in_function.clear();
    }

    /// Says for a value of a function type which variable its calls change, when that is
    /// one of the effects `too_many`.
    pub(super) fn explain_change(&self, diagnostic: Diagnostic, too_many: &Effects) -> Diagnostic {
        if !too_many.contains(CHANGE) {
            return diagnostic;
        }
        let at = diagnostic.spans.first().map(|it| (it.start, it.end));
        let changes = &self.changes.in_function;
        let is_inside = |change: &&CapturedChange| {
            at.is_some_and(|(start, end)| start <= change.span.start && change.span.end <= end)
        };
        let mut inside = changes.iter().filter(is_inside);
        // The value can be a variable with the closure.
        let found = match (inside.next(), &changes[..]) {
            (Some(change), _) => Some(change),
            (None, [change]) => Some(change),
            (None, _) => None,
        };
        let Some(CapturedChange { name, .. }) = found else {
            return diagnostic
                .with_help("`change` means that each call can change what the closure captured");
        };
        let name = crate::type_names::shown(name);
        diagnostic.with_help(format!(
            "each call of the closure changes '{name}', which it captured: that is the effect `change`"
        ))
    }
}
