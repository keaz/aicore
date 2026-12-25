//! Shared values that a call uses up (`E1277`).
//!
//! `Sender`, `Receiver` and `Task` count their copies, so a copy is no error and no
//! value moves. But `close_sender(tx)`, `close_receiver(rx)`, the joins and
//! `cancel_task(t)` are the last thing that a program does with a value. So the name
//! that such a call gets is gone, like the name of a value that moved. This holds
//! through functions, in branches and in loops.
//!
//! A copy that was made before has a name of its own and stays valid: other threads
//! have copies, too. The program gets `Closed` or `NotFound` for it.
//!
//! `cancel_value_task` uses nothing up: a join afterwards waits for the end of the task
//! and returns `Cancelled`. Neither do `timeout_task` and `async_wait_int`, which can
//! run again after `Timeout`.

use super::*;

/// The intrinsics of `std` that use up the shared value in their argument.
fn uses_argument_up(intrinsic: &str) -> bool {
    matches!(
        intrinsic,
        "aic_conc_cancel_intrinsic"
            | "aic_conc_close_channel_intrinsic"
            | "aic_conc_join_intrinsic"
            | "aic_conc_join_value_intrinsic"
    )
}

/// The value that an argument stands for: `close_channel(IntChannel { handle: tx.handle })`
/// is about `tx`.
fn owner_of_handle(argument: &ir::Expr) -> &ir::Expr {
    match &argument.kind {
        ir::ExprKind::StructInit { fields, .. } => match fields.as_slice() {
            [(_, value, _)] => handle_owner(value).unwrap_or(argument),
            _ => argument,
        },
        _ => argument,
    }
}

impl Analysis<'_> {
    /// Whether a value of type `ty` can have a part that a call uses up.
    pub(super) fn can_be_used_up(&self, ty: &str) -> bool {
        if let Some(known) = self.known_used_up.borrow().get(ty) {
            return *known;
        }
        let found = self.has_part_to_use_up(ty, &mut Vec::new());
        self.known_used_up
            .borrow_mut()
            .insert(ty.to_string(), found);
        found
    }

    fn has_part_to_use_up(&self, ty: &str, open: &mut Vec<String>) -> bool {
        let short = short_name(ty);
        if matches!(short, "Sender" | "Receiver" | "Task") {
            return true;
        }
        if open.iter().any(|seen| seen == ty) || open.len() > 24 {
            return false;
        }
        open.push(ty.to_string());
        let args = type_args(ty);
        let found = match short {
            "Vec" | "Tuple" | "Option" | "Result" => {
                args.iter().any(|arg| self.has_part_to_use_up(arg, open))
            }
            _ => {
                let parts = self.declared_parts(short, &args);
                parts.iter().any(|part| self.has_part_to_use_up(part, open))
            }
        };
        open.pop();
        found
    }
}

impl Walker<'_, '_> {
    /// After a call: the arguments that it used up are gone from their places.
    pub(super) fn use_up_arguments(&mut self, callee: &Callee, operands: &[&ir::Expr]) {
        if self.state.unreachable {
            return;
        }
        let mut used_up = callee.summary.uses_up.clone();
        if uses_argument_up(&callee.name) {
            used_up.entry(0).or_default().insert(Vec::new());
        }
        for (index, parts) in used_up {
            let Some(operand) = operands.get(index) else {
                continue;
            };
            let Some(argument) = self.place_of(owner_of_handle(operand)) else {
                continue;
            };
            let mut how = self.moved_into(callee, index, false);
            if let (MovedHow::Call(taker), true) = (&mut how, parts.len() > 1) {
                // The one place that is known can be about another part.
                taker.param = None;
            }
            for part in &parts {
                self.use_up(&argument.join(part), operand.span, &how);
            }
        }
    }

    fn use_up(&mut self, place: &Place, span: Span, how: &MovedHow) {
        let ty = self.place_type(place).unwrap_or_default();
        // A value with one owner moves instead.
        if self.holds(&ty).any() {
            return;
        }
        for alias in self.with_origins(place) {
            // Nobody knows which element of a `Vec` it is.
            if alias.vector_around().is_some() || alias.is_behind_reference() {
                continue;
            }
            let used = Moved {
                span,
                how: how.clone(),
                only_if: None,
            };
            self.state.used_up.entry(alias).or_insert(used);
        }
    }

    /// Reports a read of these parts of `place` when one of them was used up before.
    /// A value around it is still there: only this part of it is gone.
    pub(super) fn refuse_used_up(
        &mut self,
        place: &Place,
        alias: &Place,
        read: &[Place],
        span: Span,
    ) -> bool {
        let hit = self.state.used_up.iter().find(|(gone, _)| {
            alias.is_within(gone) || read.iter().any(|read| read.is_within(gone))
        });
        let Some((gone, why)) = hit.map(|(gone, why)| (gone.clone(), why.clone())) else {
            return false;
        };
        self.report_use_after_move(place, alias, &gone, &why, span);
        if self.report {
            for alias in self.with_origins(place) {
                self.state.used_up.retain(|gone, _| !gone.overlaps(&alias));
            }
        }
        true
    }

    /// The function returns: what it used up of its parameters is gone for the caller.
    pub(super) fn note_used_up_parameters(&mut self) {
        for (place, why) in self.state.used_up.clone() {
            let param = match self.roots[place.root].kind {
                RootKind::Param(param) => param,
                RootKind::MutableSelf => 0,
                _ => continue,
            };
            if place.path.len() > MAX_SUMMARY_PATH {
                continue;
            }
            self.summary
                .uses_up
                .entry(param)
                .or_default()
                .insert(place.path);
            self.keep_param(param, why.span, KeptHow::Moved(why.how));
        }
    }
}
