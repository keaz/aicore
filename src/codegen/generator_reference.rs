//! References: `&place`, `&mut place`, and the value behind one.
//!
//! A reference is the address of the place that it refers to, so a function
//! with a `RefMut` parameter changes the value of its caller. The ownership
//! pass has checked that the place outlives the reference (`E1332`, `E1334`).
//!
//! The value behind a reference is a place like any other one. Its root is the
//! slot of the reference, which holds the address (`Local::indirect`). Nothing
//! is released there, and a value is taken only when the same statement fills
//! the place again (ADR 0002, rule 10).

use super::generator_borrow::Alias;
use super::generator_memory::ValuePlace;
use super::generator_place::LentPlace;
use super::*;

/// The local that stands for the value behind the reference in `local`.
pub(super) fn behind_reference(local: &Local) -> Option<Local> {
    let LType::Ref { target, .. } = &local.ty else {
        return None;
    };
    Some(Local {
        ty: (**target).clone(),
        ptr: local.ptr.clone(),
        indirect: true,
    })
}

/// The value behind the reference `base`, when `base` is a variable.
pub(super) fn referenced_local(base: &ir::Expr, fctx: &FnCtx) -> Option<Local> {
    let ir::ExprKind::Var(name) = &base.kind else {
        return None;
    };
    behind_reference(&find_local(&fctx.vars, name)?)
}

/// The argument `&place` or `&mut place` for a place in a box or in a vector.
#[derive(Debug, Clone)]
pub(super) struct LateBorrow {
    place: ir::Expr,
    is_mutable: bool,
}

impl<'a> Generator<'a> {
    /// `&place` and `&mut place`. Whatever is shared around a place that the
    /// program can change gets storage of its own first.
    pub(super) fn gen_borrow(
        &mut self,
        place: &ir::Expr,
        is_mutable: bool,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let (ptr, target, owners) = match self.lent_place(place, fctx) {
            Some(lent) => {
                self.gen_place_indexes(place, fctx)?;
                let (ptr, ty) = self.place_address(place, is_mutable, fctx)?;
                (ptr, ty, self.owners_of_place(&lent.owner, fctx))
            }
            None => {
                // The name of a constant or of a function.
                let value = self.gen_expr(place, fctx)?;
                let slot = self.alloc_binding_slot(&value.ty, fctx);
                self.store_in_slot(&value, &slot, fctx);
                (slot, value.ty, Vec::new())
            }
        };
        fctx.mem.borrowed.insert(ptr.clone(), owners);
        Some(Value {
            ty: LType::Ref {
                is_mutable,
                target: Box::new(target),
            },
            repr: Some(ptr),
        })
    }

    /// The argument `arg` of a call. The address of a place in a box or in a
    /// vector comes later, from `finish_borrows`: another argument can still
    /// copy the box or the vector.
    pub(super) fn gen_argument(
        &mut self,
        arg: &ir::Expr,
        expected: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let ir::ExprKind::Borrow {
            mutable,
            expr: place,
        } = &arg.kind
        else {
            return self.gen_expr_with_expected(arg, expected, fctx);
        };
        let lent = self.lent_place(place, fctx);
        let Some(LentPlace { owner, ty, .. }) = lent.filter(|lent| lent.is_shared) else {
            return self.gen_borrow(place, *mutable, fctx);
        };
        if ir::vector_around(place).is_some() {
            self.gen_place_indexes(place, fctx)?;
            // A wrong index stops the program here, before the next argument.
            self.place_address(place, false, fctx)?;
        }
        let ptr = self.new_temp();
        let owners = self.owners_of_place(&owner, fctx);
        fctx.mem.borrowed.insert(ptr.clone(), owners);
        let late = LateBorrow {
            place: place.as_ref().clone(),
            is_mutable: *mutable,
        };
        fctx.mem.late_borrows.insert(ptr.clone(), late);
        Some(Value {
            ty: LType::Ref {
                is_mutable: *mutable,
                target: Box::new(ty),
            },
            repr: Some(ptr),
        })
    }

    /// Computes the addresses that `gen_argument` left out in `args`. Nothing
    /// may copy a box or a vector between this and the call. The places that the
    /// call can change come first, because that can copy a box which another
    /// argument reads.
    pub(super) fn finish_borrows(&mut self, args: &[Value], fctx: &mut FnCtx) {
        for is_mutable in [true, false] {
            for ptr in args.iter().filter_map(|arg| arg.repr.as_ref()) {
                let late = fctx.mem.late_borrows.get(ptr);
                let Some(late) = late.filter(|late| late.is_mutable == is_mutable).cloned() else {
                    continue;
                };
                fctx.mem.late_borrows.remove(ptr);
                let address = self.place_address(&late.place, is_mutable, fctx);
                if let Some((address, ty)) = address {
                    let llvm_ty = llvm_slot_type(&ty);
                    fctx.lines.push(format!(
                        "  {ptr} = bitcast {llvm_ty}* {address} to {llvm_ty}*"
                    ));
                }
            }
        }
    }

    /// The value behind the reference `base`. It stays where it is, unless the
    /// statement around the expression `node` fills the place again.
    pub(super) fn gen_dereference(
        &mut self,
        node: ir::NodeId,
        base: &ir::Expr,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let root = match referenced_local(base, fctx) {
            Some(root) => {
                self.note_reference(&root.ptr, None, fctx);
                root
            }
            None => {
                let reference = self.gen_expr(base, fctx)?;
                if fctx.terminated {
                    return None;
                }
                let slot = self.alloc_binding_slot(&reference.ty, fctx);
                self.store_in_slot(&reference, &slot, fctx);
                self.note_reference(&slot, Some(&reference), fctx);
                behind_reference(&Local {
                    ty: reference.ty,
                    ptr: slot,
                    indirect: false,
                })?
            }
        };
        if root.ty == LType::Unit {
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }
        let value = self.load_local(&root, fctx);
        if self.type_has_shared(&value.ty) {
            let repr = value.repr.as_deref().unwrap_or_default();
            let moved = self.moved_parts(node, &root, fctx);
            fctx.mem
                .track_place_with_moves(repr, root, Vec::new(), moved);
        }
        Some(value)
    }

    /// Records which places the reference in `slot` can refer to. Without a
    /// value that says so, it came from the caller: a parameter, or what a
    /// closure captured.
    pub(super) fn note_reference(&mut self, slot: &str, value: Option<&Value>, fctx: &mut FnCtx) {
        fctx.mem.reference_slots.insert(slot.to_string());
        let known = fctx.mem.aliases.get(slot);
        let Some(value) = value else {
            if known.is_none() {
                fctx.mem.belong_to_caller(slot);
            }
            return;
        };
        let owners = value.repr.as_ref().and_then(|r| fctx.mem.borrowed.get(r));
        let owners = owners.cloned().unwrap_or_else(|| {
            // Nothing that borrows from there can tell how long it lives.
            vec![ValuePlace::of_owner(Local {
                ty: value.ty.clone(),
                ptr: String::new(),
                indirect: true,
            })]
        });
        let alias = match known.cloned() {
            Some(alias) => alias.with_owners(owners),
            None => Alias::of_reference(owners),
        };
        fctx.mem.add_alias(slot, alias);
    }

    /// Whether the reference that `expr` gives refers to something that is
    /// still there when the current function ends.
    pub(super) fn reference_outlives_frame(expr: &ir::Expr, fctx: &FnCtx) -> bool {
        let mut place = match &expr.kind {
            ir::ExprKind::Borrow { expr, .. } => expr.as_ref(),
            _ => expr,
        };
        let mut is_behind = std::ptr::eq(place, expr);
        while let ir::ExprKind::FieldAccess { base, field } = &place.kind {
            is_behind |= field == REFERENCE_FIELD;
            place = base;
        }
        let ir::ExprKind::Var(name) = &place.kind else {
            return false;
        };
        is_behind
            && find_local(&fctx.vars, name).is_some_and(|local| {
                matches!(local.ty, LType::Ref { .. })
                    && (fctx.mem.is_borrowed_slot(&local.ptr)
                        || !fctx.mem.aliases.contains_key(&local.ptr))
            })
    }

    /// The checker refuses a reference as a type argument (`E1332`).
    pub(super) fn report_reference_in_json<T>(&mut self, span: crate::span::Span) -> Option<T> {
        self.diagnostics.push(Diagnostic::error(
            "E5036",
            "JSON of a reference is not supported",
            self.file,
            span,
        ));
        None
    }
}
