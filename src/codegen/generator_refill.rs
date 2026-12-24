//! `v[i] = change(v[i]);` and `*r = change(*r);`: the old value moves into the
//! expression, and the statement gives the place a new one.
//!
//! The ownership pass finds these reads (`Borrows::refilled`, see
//! `src/ownership/data/refill.rs`). The value stays in its place until something
//! keeps it. Then [`Generator::take_refilled`] takes it from there and leaves
//! zero, so that `change` is the only owner and need not copy it.

use super::*;

/// The place of a value that the assignment around it fills again.
#[derive(Debug, Clone)]
pub(super) struct RefilledPlace {
    place: ir::Expr,
    /// See [`crate::ownership::Borrows::refilled`].
    after_operands: bool,
    /// The hidden locals with the indexes of the assigned place.
    indexes: Vec<String>,
}

impl RefilledPlace {
    pub(super) fn can_be_taken(&self, operands_are_evaluated: bool) -> bool {
        operands_are_evaluated || !self.after_operands
    }
}

impl<'a> Generator<'a> {
    /// Whether `expr` is the place that the statement around it fills, and its
    /// value can move out. Emits no code.
    pub(super) fn refilled_place(
        &mut self,
        expr: &ir::Expr,
        fctx: &FnCtx,
    ) -> Option<RefilledPlace> {
        let after_operands = *self.last_uses.borrows().refilled.get(&expr.node)?;
        let place = ir::place_of_read(expr);
        // In generic code, only the concrete type tells whether the value has one
        // owner. `ValuePlace::moved` is for those.
        let ty = self.place_type_without_codegen(&place, fctx)?;
        self.type_is_transferable(&ty, false)
            .then(|| RefilledPlace {
                place,
                after_operands,
                indexes: fctx.mem.assigned_indexes.clone(),
            })
    }

    /// The value in `refilled`. It stays there until [`Self::take_refilled`].
    pub(super) fn gen_refilled(
        &mut self,
        refilled: RefilledPlace,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let owner = self.lent_place(&refilled.place, fctx)?.owner;
        self.gen_place_indexes(&refilled.place, fctx)?;
        let (ptr, ty) = self.place_address(&refilled.place, false, fctx)?;
        let llvm_ty = llvm_type(&ty);
        let repr = self.new_temp();
        fctx.lines
            .push(format!("  {repr} = load {llvm_ty}, {llvm_ty}* {ptr}"));
        fctx.mem.refilled.insert(repr.clone(), refilled);
        let owners = self.owners_of_place(&owner, fctx);
        fctx.mem.borrowed.insert(repr.clone(), owners);
        Some(Value {
            ty,
            repr: Some(repr),
        })
    }

    /// Takes the value out of `refilled`. If the indexes lead to another element
    /// than the assigned one, that element keeps it, and the result is a second
    /// owner.
    pub(super) fn take_refilled(
        &mut self,
        refilled: &RefilledPlace,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let (ptr, ty) = self.place_address(&refilled.place, true, fctx)?;
        let mut is_same = "true".to_string();
        let indexes = ir::place_indexes(&refilled.place);
        for (index, assigned) in indexes.into_iter().zip(&refilled.indexes) {
            let read = fctx.mem.place_indexes.get(&index.node)?.clone();
            let assigned = find_local(&fctx.vars, assigned)?;
            let assigned = self.local_ptr(&assigned, fctx);
            let [left, right, equal, all] = [(); 4].map(|()| self.new_temp());
            fctx.lines.extend([
                format!("  {left} = load i64, i64* {read}"),
                format!("  {right} = load i64, i64* {assigned}"),
                format!("  {equal} = icmp eq i64 {left}, {right}"),
                format!("  {all} = and i1 {is_same}, {equal}"),
            ]);
            is_same = all;
        }
        Some(self.take_if(&ptr, &ty, &is_same, fctx))
    }
}
