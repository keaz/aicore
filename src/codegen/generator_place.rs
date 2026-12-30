//! Place assignment: `p.x = v`, `p.a.0 = v`, `v[i] = x`, `v[i].x = y` and
//! `self.n = v` in `&mut self` methods.
//!
//! An assignment walks the path by address and replaces the value it ends
//! at: a struct or tuple level is a field address, and a `Vec` level is the
//! address of the element in a buffer that belongs to this value alone
//! (`aic_rt_vec_element_mut` copies the buffer first when another value
//! shares it, which keeps `Vec` value semantics). A `Box` level (`*b = v`) is
//! the address of the value in a cell that belongs to this box alone, by the
//! same rule (`Generator::own_cell`). For a `&mut self` receiver the root is
//! the caller's storage, so the update is visible to the caller.
//!
//! Evaluation order: index expressions (already bound to hidden locals by
//! the IR builder), then the right-hand side, then the store. A changed
//! struct whose type declares an invariant is checked again through the
//! struct's invariant helper, which panics with the contract metadata.

use super::generator_memory::{handle_index, GlueKind, ValuePlace, BOX_STEP};
use super::generator_reference::{behind_reference, referenced_local};
use super::generator_shared_objects::{guard_value_type, GUARD_VALUE};
use super::*;
use crate::contracts::{INVARIANT_HELPER_PREFIX, INVARIANT_HOLDS_PREFIX};

/// The address that a `&mut self` method gets as its receiver.
pub(super) struct Receiver<'e> {
    /// The operand of the call.
    pub(super) ptr: String,
    /// The place of a receiver in a box or in a vector. Its address is computed
    /// right before the call, because the arguments can make a second owner of
    /// the box or of the vector.
    place: Option<&'e ir::Expr>,
    /// Whether the receiver can be a part of a heap block: it is in a box, or
    /// a reference leads to it.
    in_heap: bool,
    ty: LType,
}

/// Names and symbols of the functions and impl methods with a `&mut self`
/// receiver.
pub(super) fn collect_mutable_receiver_fns(
    program: &ir::Program,
) -> (BTreeSet<String>, BTreeSet<ir::SymbolId>) {
    let has_mutable_receiver =
        |func: &ir::Function| func.params.first().is_some_and(|p| p.mutable_receiver);
    let mut names = BTreeSet::new();
    let mut symbols = BTreeSet::new();
    let mut record = |func: &ir::Function| {
        if has_mutable_receiver(func) {
            names.insert(func.name.clone());
            symbols.insert(func.symbol);
        }
    };
    for item in &program.items {
        match item {
            ir::Item::Function(func) => record(func),
            ir::Item::Impl(impl_def) => impl_def.methods.iter().for_each(&mut record),
            _ => {}
        }
    }
    (names, symbols)
}

/// A place that a reference or a receiver can name.
pub(super) struct LentPlace {
    /// Who keeps the value: the place itself, or the vector around an element.
    pub(super) owner: ValuePlace,
    pub(super) ty: LType,
    /// Whether the owner can share the storage around the place: a box or the
    /// elements of a vector.
    pub(super) is_shared: bool,
}

const ASSIGN_OUT_OF_BOUNDS: &str =
    "index_out_of_bounds{op:assign,type:Vec}: Vec index is out of bounds in assignment";
/// What `v[i]` says as a value too.
pub(super) const INDEX_OUT_OF_BOUNDS: &str =
    "index_out_of_bounds{op:index}: index is out of bounds";

/// What an assignment does with the value in its place.
enum PlaceChange<'v> {
    /// The owned value takes the place of the old one.
    Replace(&'v Value),
    /// The bytes of this text go behind those of the text in the place.
    Append(&'v Value),
    /// The number in the place changes to `place op value`.
    Combine(&'v Value, Combination),
}

/// The operator of `place op= value` and what is known about it.
#[derive(Clone, Copy)]
struct Combination {
    op: BinOp,
    divisor: DivisorFact,
    fit: Fit,
}

impl<'a> Generator<'a> {
    /// Address of a place expression rooted in a local (`x`, `x.a.b`, `v[i].x`),
    /// with its type. For a change, the boxes and the vectors around the place
    /// get storage of their own first. `gen_place_indexes` has evaluated the
    /// indexes. Returns `None` for any other expression.
    pub(super) fn place_address(
        &mut self,
        expr: &ir::Expr,
        for_change: bool,
        fctx: &mut FnCtx,
    ) -> Option<(String, LType)> {
        if let Some((vec, index)) = ir::element_access(expr) {
            let (ptr, ty) = self.place_address(vec, for_change, fctx)?;
            let (element, _) = self.vec_element_info(&ty, "index", expr.span)?;
            let slot = fctx.mem.place_indexes.get(&index.node)?.clone();
            let index = self.new_temp();
            fctx.lines
                .push(format!("  {index} = load i64, i64* {slot}"));
            let address = match for_change {
                true => {
                    let vec_llvm = llvm_type(&ty);
                    let panic = INDEX_OUT_OF_BOUNDS;
                    self.vec_element_storage(
                        &ptr, &vec_llvm, &index, &element, panic, expr.span, fctx,
                    )
                }
                false => self.vec_element_address(&ptr, &ty, &index, &element, expr.span, fctx),
            };
            return Some((address, element));
        }
        match &expr.kind {
            ir::ExprKind::Var(name) => {
                let local = find_local(&fctx.vars, name)?;
                Some((self.local_ptr(&local, fctx), local.ty))
            }
            ir::ExprKind::FieldAccess { base, field } if field == REFERENCE_FIELD => {
                let local = referenced_local(base, fctx)?;
                Some((self.local_ptr(&local, fctx), local.ty))
            }
            ir::ExprKind::FieldAccess { base, field } if field == DEREF_FIELD => {
                let (ptr, ty) = self.place_address(base, for_change, fctx)?;
                let contents = self.box_contents(&ty)?;
                let cell = match for_change {
                    true => self.own_cell(&ptr, &ty, &contents, expr.span, fctx),
                    false => {
                        let (cell, raw) = self.cell_of(&ptr, &ty, &contents, fctx);
                        self.panic_if_empty(&raw, expr.span, fctx);
                        cell
                    }
                };
                Some((cell, contents))
            }
            ir::ExprKind::FieldAccess { base, field } => {
                let (base_ptr, base_ty) = self.place_address(base, for_change, fctx)?;
                let LType::Struct(layout) = &base_ty else {
                    return None;
                };
                let (index, field_layout) = layout
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, info)| info.name == *field)?;
                let ptr = self.new_temp();
                fctx.lines.push(format!(
                    "  {} = getelementptr inbounds {}, {}* {}, i32 0, i32 {}",
                    ptr,
                    llvm_type(&base_ty),
                    llvm_type(&base_ty),
                    base_ptr,
                    index
                ));
                Some((ptr, field_layout.ty.clone()))
            }
            _ => None,
        }
    }

    /// Evaluates the indexes in a place, from left to right. Returns `None` when
    /// the code after them cannot run.
    pub(super) fn gen_place_indexes(&mut self, place: &ir::Expr, fctx: &mut FnCtx) -> Option<()> {
        for index in ir::place_indexes(place) {
            let value = self.gen_expr(index, fctx)?;
            if fctx.terminated {
                return None;
            }
            // The address can come after an `await` in another argument.
            let slot = self.alloc_binding_slot(&value.ty, fctx);
            self.store_in_slot(&value, &slot, fctx);
            fctx.mem.place_indexes.insert(index.node, slot);
        }
        Some(())
    }

    /// The place `expr` for a reference or a receiver. `None` for an expression
    /// that is no place. Emits no code.
    pub(super) fn lent_place(&mut self, expr: &ir::Expr, fctx: &mut FnCtx) -> Option<LentPlace> {
        let Some(vec) = ir::vector_around(expr) else {
            let (owner, ty) = self.place_of(expr, fctx)?;
            let is_shared = owner.path.contains(&BOX_STEP);
            return Some(LentPlace {
                owner,
                ty,
                is_shared,
            });
        };
        let (owner, _) = self.place_of(vec, fctx)?;
        Some(LentPlace {
            owner,
            ty: self.place_type_without_codegen(expr, fctx)?,
            is_shared: true,
        })
    }

    /// Emits `base.method(args)` when `base` is a place and `method` takes
    /// `&mut self`: the method receives the place's address, so its updates
    /// land in the caller's binding. Returns `None` when this does not
    /// apply and the ordinary method call path should run. `symbol` is the
    /// checker's resolution of the method call.
    pub(super) fn gen_mutable_receiver_method_call(
        &mut self,
        base: &ir::Expr,
        args: &[ir::Expr],
        symbol: Option<ir::SymbolId>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        let ty = self.place_type_without_codegen(base, fctx)?;
        let (name, symbol) = self.mutable_receiver_method(&ty, symbol)?;
        let Some((receiver, value)) = self.receiver_place(base, fctx)? else {
            return Some(None);
        };
        let mut values = vec![value];
        if self
            .gen_args_after_receiver(&name, symbol, args, &mut values, fctx)
            .is_none()
        {
            return Some(None);
        }
        Some(self.call_on_place(&name, symbol, values, (base, receiver), span, fctx))
    }

    /// Calls a `&mut self` method on the receiver in `place`. The method can
    /// break the invariants of the structs around the receiver, which it does
    /// not know, so they are checked after it.
    fn call_on_place(
        &mut self,
        name: &str,
        symbol: Option<ir::SymbolId>,
        values: Vec<Value>,
        (place, receiver): (&ir::Expr, Receiver<'_>),
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let receiver = Some(receiver);
        // A scope owns the result, so a panic in a check releases it.
        let result =
            self.gen_named_function_call_with_receiver(name, symbol, values, receiver, span, fctx)?;
        for (around, _) in ir::fields_around(place) {
            let ty = self.place_type_without_codegen(around, fctx);
            if ty.is_some_and(|ty| {
                self.invariant_helper(INVARIANT_HELPER_PREFIX, &ty)
                    .is_some()
            }) {
                let (ptr, ty) = self.place_address(around, false, fctx)?;
                self.recheck_struct_invariant(&ptr, &ty, span, fctx)?;
            }
        }
        Some(result)
    }

    /// The receiver `expr` of a `&mut self` method and the value there, when
    /// it is a place. The inner `None` stands for code that cannot run.
    fn receiver_place<'e>(
        &mut self,
        expr: &'e ir::Expr,
        fctx: &mut FnCtx,
    ) -> Option<Option<(Receiver<'e>, Value)>> {
        let LentPlace {
            owner,
            ty,
            is_shared,
        } = self.lent_place(expr, fctx)?;
        if self.gen_place_indexes(expr, fctx).is_none() {
            return Some(None);
        }
        let (ptr, _) = self.place_address(expr, false, fctx)?;
        let llvm_ty = llvm_type(&ty);
        let loaded = self.new_temp();
        fctx.lines
            .push(format!("  {loaded} = load {llvm_ty}, {llvm_ty}* {ptr}"));
        let in_heap = is_shared || owner.root.indirect;
        if ir::vector_around(expr).is_some() {
            let owners = self.owners_of_place(&owner, fctx);
            fctx.mem.borrowed.insert(loaded.clone(), owners);
        } else {
            fctx.mem.track_place(&loaded, owner.root, owner.path);
        }
        let receiver = Receiver {
            ptr: if is_shared { self.new_temp() } else { ptr },
            place: is_shared.then_some(expr),
            in_heap,
            ty: ty.clone(),
        };
        let value = Value {
            ty,
            repr: Some(loaded),
        };
        Some(Some((receiver, value)))
    }

    /// Computes the address of a receiver in a box or in a vector. Nothing may
    /// copy that between this and the call, which gets the values `taken`.
    /// `hold_receiver` comes after the call.
    pub(super) fn finish_receiver(
        &mut self,
        receiver: &Receiver,
        taken: &[Value],
        fctx: &mut FnCtx,
    ) {
        let address = receiver.place.and_then(|place| {
            // An argument can have removed the element: this panics then.
            self.while_owned(taken, fctx, |generator, fctx| {
                generator.place_address(place, true, fctx)
            })
        });
        if let Some((address, ty)) = address {
            let llvm_ty = llvm_slot_type(&ty);
            fctx.lines.push(format!(
                "  {} = bitcast {llvm_ty}* {address} to {llvm_ty}*",
                receiver.ptr
            ));
        }
        if self.receiver_needs_hold(receiver) {
            // The method can panic after its change. A `drop` method can still
            // see the receiver then.
            let hold = self.memory_glue(GlueKind::Hold, &receiver.ty);
            let llvm_ty = llvm_type(&receiver.ty);
            fctx.lines
                .push(unwind::own_slot(&hold, &llvm_ty, &receiver.ptr));
        }
    }

    /// Whether a method can put a `Vec` into the receiver that a heap block then
    /// refers to, see `emit_hold`.
    fn receiver_needs_hold(&mut self, receiver: &Receiver) -> bool {
        receiver.in_heap && self.type_has_self_holder(&receiver.ty)
    }

    /// The call can have put a new `Vec` into a receiver in a heap block, see
    /// `emit_hold`.
    pub(super) fn hold_receiver(&mut self, receiver: &Option<Receiver>, fctx: &mut FnCtx) {
        let Some(receiver) = receiver else {
            return;
        };
        if self.receiver_needs_hold(receiver) {
            let value = self.new_temp();
            let llvm_ty = llvm_type(&receiver.ty);
            let ptr = &receiver.ptr;
            self.note_disowned(ptr, fctx);
            fctx.lines
                .push(format!("  {value} = load {llvm_ty}, {llvm_ty}* {ptr}"));
            let value = Value {
                ty: receiver.ty.clone(),
                repr: Some(value),
            };
            self.emit_hold(&value, fctx);
        }
    }

    /// Emits `Type::method(receiver, args)` for a `&mut self` method: the
    /// receiver's address is passed when it is a place, so the update lands
    /// in the caller's binding. Returns `None` for other functions.
    /// `symbol` is the checker's resolution of the call.
    pub(super) fn gen_mutable_receiver_function_call(
        &mut self,
        name: &str,
        symbol: Option<ir::SymbolId>,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        let symbol = self.callee_symbol(name, symbol);
        if !self.has_mutable_receiver(name, symbol) {
            return None;
        }
        let (receiver_arg, rest) = args.split_first()?;
        let mut values = Vec::with_capacity(args.len());
        let receiver = match self.receiver_place(receiver_arg, fctx) {
            Some(Some((receiver, value))) => {
                values.push(value);
                Some((receiver_arg, receiver))
            }
            Some(None) => return Some(None),
            None => {
                let Some(value) = self.gen_expr(receiver_arg, fctx) else {
                    return Some(None);
                };
                values.push(value);
                None
            }
        };
        if self
            .gen_args_after_receiver(name, symbol, rest, &mut values, fctx)
            .is_none()
        {
            return Some(None);
        }
        Some(match receiver {
            Some(receiver) => self.call_on_place(name, symbol, values, receiver, span, fctx),
            None => self.gen_named_function_call_with_values(name, symbol, values, span, fctx),
        })
    }

    /// The place `expr` and its type. The value stays there. `None` for an
    /// expression that is no place.
    pub(super) fn place_of(
        &mut self,
        expr: &ir::Expr,
        fctx: &mut FnCtx,
    ) -> Option<(ValuePlace, LType)> {
        let mut fields = Vec::new();
        let mut base = expr;
        while let ir::ExprKind::FieldAccess { base: inner, field } = &base.kind {
            fields.push(field);
            base = inner;
        }
        let ir::ExprKind::Var(name) = &base.kind else {
            return None;
        };
        let mut root = find_local(&fctx.vars, name)?;
        if fields.last().is_some_and(|field| *field == REFERENCE_FIELD) {
            fields.pop();
            root = behind_reference(&root)?;
            self.note_reference(&root.ptr, None, fctx);
        }
        let mut place = ValuePlace::of_owner(root);
        let mut ty = place.root.ty.clone();
        for field in fields.into_iter().rev() {
            let step = match &ty {
                _ if field == DEREF_FIELD => BOX_STEP,
                LType::Struct(layout) => {
                    let mut fields = layout.fields.iter();
                    fields.position(|info| info.name == *field)?
                }
                _ => return None,
            };
            place.path.push(step);
            ty = self.part_type(&ty, step)?;
        }
        Some((place, ty))
    }

    /// Type of a place expression rooted in a local, computed without
    /// emitting code.
    pub(super) fn place_type_without_codegen(
        &mut self,
        expr: &ir::Expr,
        fctx: &FnCtx,
    ) -> Option<LType> {
        match &expr.kind {
            ir::ExprKind::Var(name) => find_local(&fctx.vars, name).map(|local| local.ty),
            ir::ExprKind::FieldAccess { base, field } if field == REFERENCE_FIELD => {
                referenced_local(base, fctx).map(|local| local.ty)
            }
            ir::ExprKind::FieldAccess { base, field } if field == DEREF_FIELD => {
                let ty = self.place_type_without_codegen(base, fctx)?;
                self.box_contents(&ty)
            }
            ir::ExprKind::FieldAccess { base, field } => {
                let LType::Struct(layout) = self.place_type_without_codegen(base, fctx)? else {
                    return None;
                };
                layout
                    .fields
                    .iter()
                    .find(|info| info.name == *field)
                    .map(|info| info.ty.clone())
            }
            _ => {
                let (vec, _) = ir::element_access(expr)?;
                let ty = self.place_type_without_codegen(vec, fctx)?;
                let (element, _) = self.vec_element_info(&ty, "index", expr.span)?;
                Some(element)
            }
        }
    }

    /// The method that a call of `symbol` runs on a value of type `ty`, when it
    /// takes `&mut self`.
    fn mutable_receiver_method(
        &self,
        ty: &LType,
        symbol: Option<ir::SymbolId>,
    ) -> Option<(String, Option<ir::SymbolId>)> {
        let (name, symbol) = self.called_method(symbol, ty)?;
        self.has_mutable_receiver(&name, Some(symbol))
            .then_some((name, Some(symbol)))
    }

    pub(super) fn gen_place_assign(
        &mut self,
        target: &str,
        path: &[ir::PlaceProjection],
        op: Option<BinOp>,
        expr: &ir::Expr,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) {
        let Some(mut local) = find_local(&fctx.vars, target) else {
            self.diagnostics.push(Diagnostic::error(
                "E5001",
                format!("unknown local variable '{target}' during assignment codegen"),
                self.file,
                span,
            ));
            return;
        };
        let mut path = path;
        let mut is_variable = path.is_empty();
        let mut is_behind_reference = false;
        if let (Some(root), [_, rest @ ..]) = (behind_reference(&local), path) {
            local = root;
            path = rest;
            is_variable = false;
            is_behind_reference = true;
        }
        let Some(place_ty) = self.place_ltype(&local.ty, path, target) else {
            return;
        };
        let indexes = path.iter().filter_map(|step| match step {
            ir::PlaceProjection::Index { binding, .. } => Some(binding.clone()),
            ir::PlaceProjection::Field { .. } => None,
        });
        let outer = std::mem::replace(&mut fctx.mem.assigned_indexes, indexes.collect());
        let value = self.gen_expr_with_expected(expr, Some(&place_ty), fctx);
        fctx.mem.assigned_indexes = outer;
        let Some(value) = value else {
            return;
        };
        if fctx.terminated {
            return;
        }
        let value = match op {
            None => value,
            Some(op) => {
                // `place op= expr`: the right-hand side is evaluated first,
                // then the place is read and combined with it.
                let divisor = if matches!(op, BinOp::Div | BinOp::Mod) {
                    self.divisor_fact(expr, fctx)
                } else {
                    DivisorFact::Unknown
                };
                let lhs = if is_variable {
                    OverflowOperand::Local(target)
                } else {
                    OverflowOperand::Unknown
                };
                let fit = match place_ty == value.ty {
                    true => {
                        let operation = Operation::Change(expr.node);
                        self.fit_of(operation, op, (lhs, expr), &place_ty, fctx)
                    }
                    false => Fit::Unknown,
                };
                // `+=` is the only one for texts. The text grows where it is.
                let is_text = place_ty == LType::String && value.ty == LType::String;
                if self.changes_in_list(&local.ty, path, &place_ty) {
                    let ptr = self.local_ptr(&local, fctx);
                    let change = match is_text {
                        true => PlaceChange::Append(&value),
                        false => PlaceChange::Combine(&value, Combination { op, divisor, fit }),
                    };
                    self.change_at(&ptr, &local.ty, path, &change, span, fctx);
                    return;
                }
                let Some(current) = self.read_place(&local, path, fctx) else {
                    return;
                };
                if is_text {
                    let ptr = self.local_ptr(&local, fctx);
                    let change = PlaceChange::Append(&value);
                    self.change_at(&ptr, &local.ty, path, &change, span, fctx);
                    return;
                }
                let Some(combined) = self.gen_binary(op, current, value, divisor, fit, fctx, span)
                else {
                    return;
                };
                combined
            }
        };
        let Some(value) = self.coerce_value_to_expected(value, &place_ty, span, fctx) else {
            return;
        };
        if value.ty != place_ty {
            self.diagnostics.push(Diagnostic::error(
                "E5007",
                format!(
                    "assignment codegen type mismatch for '{}': expected '{}', found '{}'",
                    ir::render_place(target, path),
                    render_type(&place_ty),
                    render_type(&value.ty)
                ),
                self.file,
                span,
            ));
            return;
        }

        let value = self.own_value(value, fctx);
        if is_behind_reference {
            // The caller can have lent a part of a box.
            self.emit_hold(&value, fctx);
        }
        let ptr = self.local_ptr(&local, fctx);
        if let Some(repr) = &value.repr {
            // An index can be out of bounds.
            self.note_owned_value(&value.ty, repr, fctx);
        }
        let change = PlaceChange::Replace(&value);
        self.change_at(&ptr, &local.ty, path, &change, span, fctx);
        fctx.mem.empty_slots.remove(&local.ptr);
    }

    /// Whether `place op= value` can read the place at the address of the write, so that
    /// the program looks for an item of a list only once. The place is a number or a text
    /// in a list. What opens a box or changes a handle needs more than an address.
    fn changes_in_list(
        &mut self,
        root_ty: &LType,
        path: &[ir::PlaceProjection],
        place_ty: &LType,
    ) -> bool {
        use ir::PlaceProjection::{Field, Index};
        let is_plain =
            is_integral_type(place_ty) || is_float_type(place_ty) || *place_ty == LType::String;
        let in_list = path.iter().any(|step| matches!(step, Index { .. }));
        let opens_box = |step: &_| matches!(step, Field { name, .. } if name == DEREF_FIELD);
        if !is_plain || !in_list || path.iter().any(opens_box) {
            return false;
        }
        match path.split_last() {
            Some((Field { .. }, around)) => {
                let around = self.place_ltype(root_ty, around, "place");
                around.is_some_and(|ty| handle_index(&ty).is_none())
            }
            _ => true,
        }
    }

    /// Current value of the place `local.path`.
    pub(super) fn read_place(
        &mut self,
        local: &Local,
        path: &[ir::PlaceProjection],
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let ptr = self.local_ptr(local, fctx);
        let reg = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load {}, {}* {}",
            reg,
            llvm_type(&local.ty),
            llvm_type(&local.ty),
            ptr
        ));
        let mut current = Value {
            ty: local.ty.clone(),
            repr: Some(reg),
        };
        for projection in path {
            current = match projection {
                ir::PlaceProjection::Field { name, span } if name == DEREF_FIELD => {
                    self.open_box(&current, None, *span, fctx)?
                }
                ir::PlaceProjection::Field { name, span } => {
                    let (index, field_ty) = self.place_field(&current.ty, name, "place", *span)?;
                    let field = self.new_temp();
                    fctx.lines.push(format!(
                        "  {} = extractvalue {} {}, {}",
                        field,
                        llvm_type(&current.ty),
                        current
                            .repr
                            .clone()
                            .unwrap_or_else(|| default_value(&current.ty)),
                        index
                    ));
                    let field = if handle_index(&current.ty) == Some(index) {
                        self.emit_handle_id(&field, fctx)
                    } else {
                        field
                    };
                    Value {
                        ty: field_ty,
                        repr: Some(field),
                    }
                }
                ir::PlaceProjection::Index { binding, span } => {
                    let index = self.load_place_index(binding, *span, fctx)?;
                    let (elem_ty, _) =
                        self.vec_element_info(&current.ty, "index assignment", *span)?;
                    self.vec_element_or_panic(&current, &index, &elem_ty, *span, fctx)?
                }
            };
        }
        Some(current)
    }

    /// Loads the hidden `Int` binding that holds a place index.
    fn load_place_index(
        &mut self,
        binding: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<String> {
        let Some(index_local) = find_local(&fctx.vars, binding) else {
            self.diagnostics.push(Diagnostic::error(
                "E5001",
                "missing index binding during place assignment codegen",
                self.file,
                span,
            ));
            return None;
        };
        if index_local.ty != LType::Int {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "Vec index must be Int, found '{}'",
                    render_type(&index_local.ty)
                ),
                self.file,
                span,
            ));
            return None;
        }
        let index = self.new_temp();
        fctx.lines
            .push(format!("  {} = load i64, i64* {}", index, index_local.ptr));
        Some(index)
    }

    /// LLVM type of the place `target.path`, or `None` after reporting.
    fn place_ltype(
        &mut self,
        root_ty: &LType,
        path: &[ir::PlaceProjection],
        target: &str,
    ) -> Option<LType> {
        let mut current = root_ty.clone();
        for projection in path {
            current = match projection {
                ir::PlaceProjection::Field { name, span } => {
                    let (_, field_ty) = self.place_field(&current, name, target, *span)?;
                    field_ty
                }
                ir::PlaceProjection::Index { span, .. } => {
                    let (elem_ty, _) =
                        self.vec_element_info(&current, "index assignment", *span)?;
                    elem_ty
                }
            };
        }
        Some(current)
    }

    fn place_field(
        &mut self,
        ty: &LType,
        name: &str,
        target: &str,
        span: crate::span::Span,
    ) -> Option<(usize, LType)> {
        if name == DEREF_FIELD {
            if let Some(contents) = self.box_contents(ty) {
                return Some((BOX_STEP, contents));
            }
        }
        let LType::Struct(layout) = ty else {
            self.diagnostics.push(Diagnostic::error(
                "E5005",
                format!(
                    "cannot assign to field '{}' under '{}': '{}' is not a struct",
                    name,
                    target,
                    render_type(ty)
                ),
                self.file,
                span,
            ));
            return None;
        };
        let Some((index, field)) = layout
            .fields
            .iter()
            .enumerate()
            .find(|(_, field)| field.name == name)
        else {
            self.diagnostics.push(Diagnostic::error(
                "E5005",
                format!("struct '{}' has no field '{}'", layout.repr, name),
                self.file,
                span,
            ));
            return None;
        };
        Some((index, field.ty.clone()))
    }

    /// Changes the value at `path` inside the value of type `ty` at `ptr`.
    /// Returns `None` after reporting an error.
    fn change_at(
        &mut self,
        ptr: &str,
        ty: &LType,
        path: &[ir::PlaceProjection],
        change: &PlaceChange,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<()> {
        let Some((first, rest)) = path.split_first() else {
            match change {
                PlaceChange::Replace(value) => {
                    self.note_disowned_value(value, fctx);
                    self.emit_replace(ptr, value, ty, fctx);
                }
                PlaceChange::Append(text) => self.append_to_slot(ptr, text, fctx),
                PlaceChange::Combine(value, Combination { op, divisor, fit }) => {
                    let llvm_ty = llvm_type(ty);
                    let current = self.new_temp();
                    fctx.lines
                        .push(format!("  {current} = load {llvm_ty}, {llvm_ty}* {ptr}"));
                    let current = Value {
                        ty: ty.clone(),
                        repr: Some(current),
                    };
                    let value = (*value).clone();
                    let combined =
                        self.gen_binary(*op, current, value, *divisor, *fit, fctx, span)?;
                    let combined = self.coerce_value_to_expected(combined, ty, span, fctx)?;
                    let combined = coerce_repr(&combined, ty);
                    fctx.lines
                        .push(format!("  store {llvm_ty} {combined}, {llvm_ty}* {ptr}"));
                }
            }
            return Some(());
        };
        let (PlaceChange::Replace(value)
        | PlaceChange::Append(value)
        | PlaceChange::Combine(value, _)) = change;
        let llvm_ty = llvm_type(ty);
        match first {
            ir::PlaceProjection::Field {
                name,
                span: field_span,
            } => {
                let (index, field_ty) = self.place_field(ty, name, "place", *field_span)?;
                if index == BOX_STEP {
                    self.emit_hold(value, fctx);
                    let cell = self.own_cell(ptr, ty, &field_ty, *field_span, fctx);
                    return self.change_at(&cell, &field_ty, rest, change, span, fctx);
                }
                if rest.is_empty() && handle_index(ty) == Some(index) {
                    // The same as `x = X { handle: id }`: the old value goes, and
                    // the new one is only a second name for `id`.
                    let whole = self.new_temp();
                    fctx.lines.push(format!(
                        "  {whole} = insertvalue {llvm_ty} undef, i64 {}, {index}",
                        coerce_repr(value, &field_ty)
                    ));
                    let whole = Value {
                        ty: ty.clone(),
                        repr: Some(whole),
                    };
                    let whole = self.literal_handle(whole, fctx);
                    self.emit_replace(ptr, &whole, ty, fctx);
                    return Some(());
                }
                let field_ptr = self.new_temp();
                fctx.lines.push(format!(
                    "  {field_ptr} = getelementptr inbounds {llvm_ty}, {llvm_ty}* {ptr}, i32 0, i32 {index}"
                ));
                self.change_at(&field_ptr, &field_ty, rest, change, span, fctx)?;
                if index == GUARD_VALUE && guard_value_type(ty).is_some() {
                    if let Some(part) = self.part_of_guard(&field_ty, rest) {
                        self.note_guard_filled(ptr, ty, &part, fctx);
                    }
                }
                self.recheck_struct_invariant(ptr, ty, span, fctx)
            }
            ir::PlaceProjection::Index {
                binding,
                span: index_span,
            } => {
                let index = self.load_place_index(binding, *index_span, fctx)?;
                let (elem_ty, _) = self.vec_element_info(ty, "index assignment", *index_span)?;
                self.emit_hold(value, fctx);
                let panic = ASSIGN_OUT_OF_BOUNDS;
                let elem_ptr = self.vec_element_storage(
                    ptr,
                    &llvm_ty,
                    &index,
                    &elem_ty,
                    panic,
                    *index_span,
                    fctx,
                );
                self.change_at(&elem_ptr, &elem_ty, rest, change, span, fctx)
            }
        }
    }

    /// The steps of `path` in a value of type `ty`, as in a `ValuePlace`. `None` for a
    /// path through an index: nothing moves out of an element of a `Vec`.
    fn part_of_guard(&mut self, ty: &LType, path: &[ir::PlaceProjection]) -> Option<Vec<usize>> {
        let mut ty = ty.clone();
        let mut steps = Vec::with_capacity(path.len());
        for projection in path {
            let ir::PlaceProjection::Field { name, span } = projection else {
                return None;
            };
            let (step, part_ty) = self.place_field(&ty, name, "place", *span)?;
            steps.push(step);
            ty = part_ty;
        }
        Some(steps)
    }

    /// Address of `vec[index]` for a write, where `ptr` points to the `Vec`.
    /// The `Vec` gets a buffer of its own first when it shares one. Panics
    /// with `panic` when the index is out of bounds.
    #[allow(clippy::too_many_arguments)]
    fn vec_element_storage(
        &mut self,
        ptr: &str,
        vec_llvm: &str,
        index: &str,
        elem_ty: &LType,
        panic: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> String {
        let mut words = Vec::with_capacity(3);
        for field in 0..3 {
            let word = self.new_temp();
            fctx.lines.push(format!(
                "  {word} = getelementptr inbounds {vec_llvm}, {vec_llvm}* {ptr}, i32 0, i32 {field}"
            ));
            words.push(word);
        }
        let data = self.new_temp();
        fctx.lines
            .push(format!("  {data} = bitcast i64* {} to i8**", words[0]));
        let element = self.own_vec_element([&data, &words[1], &words[2]], index, elem_ty, fctx);
        let address = self.new_temp();
        fctx.lines.push(format!(
            "  {address} = ptrtoint {}* {element} to i64",
            llvm_slot_type(elem_ty)
        ));
        self.panic_unless_in_bounds(&address, panic, span, fctx);
        element
    }

    /// Address of `vec[index]` for a read, where `ptr` points to the `Vec`,
    /// which keeps its buffer. Panics when the index is out of bounds.
    fn vec_element_address(
        &mut self,
        ptr: &str,
        vec_ty: &LType,
        index: &str,
        elem_ty: &LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> String {
        let vec_llvm = llvm_type(vec_ty);
        let elem_llvm = llvm_slot_type(elem_ty);
        let [vec, start, len, in_bounds, status, first, element] =
            [(); 7].map(|()| self.new_temp());
        fctx.lines.extend([
            format!("  {vec} = load {vec_llvm}, {vec_llvm}* {ptr}"),
            format!("  {start} = extractvalue {vec_llvm} {vec}, 0"),
            format!("  {len} = extractvalue {vec_llvm} {vec}, 1"),
            format!("  {in_bounds} = icmp ult i64 {index}, {len}"),
            format!("  {status} = zext i1 {in_bounds} to i64"),
        ]);
        self.panic_unless_in_bounds(&status, INDEX_OUT_OF_BOUNDS, span, fctx);
        fctx.lines.extend([
            format!("  {first} = inttoptr i64 {start} to {elem_llvm}*"),
            format!(
                "  {element} = getelementptr inbounds {elem_llvm}, {elem_llvm}* {first}, i64 {index}"
            ),
        ]);
        element
    }

    /// Reads `vec[index]`, panicking when the index is out of bounds.
    fn vec_element_or_panic(
        &mut self,
        vec_value: &Value,
        index: &str,
        elem_ty: &LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let (ptr, len, cap) = self.vec_ptr_len_cap_i8(vec_value, span, fctx)?;
        let out_slot = self.alloc_entry_slot(elem_ty, fctx);
        let found = self.read_vec_element([&ptr, &len, &cap], index, elem_ty, &out_slot, fctx);
        self.panic_unless_in_bounds(&found, ASSIGN_OUT_OF_BOUNDS, span, fctx);
        let loaded = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load {}, {}* {}",
            loaded,
            llvm_slot_type(elem_ty),
            llvm_slot_type(elem_ty),
            out_slot
        ));
        Some(Value {
            ty: elem_ty.clone(),
            repr: Some(loaded),
        })
    }

    /// Branches to the panic `panic` when the runtime status `status` is 0.
    fn panic_unless_in_bounds(
        &mut self,
        status: &str,
        panic: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) {
        let ok = self.new_temp();
        fctx.lines.push(format!("  {ok} = icmp ne i64 {status}, 0"));
        let fail_label = self.new_label("place_index_oob");
        let ok_label = self.new_label("place_index_ok");
        fctx.lines.push(format!(
            "  br i1 {ok}, label %{ok_label}, label %{fail_label}"
        ));
        fctx.lines.push(format!("{fail_label}:"));
        self.emit_static_panic(panic, (span, CheckOf::Place(Check::Index)), fctx);
        fctx.lines.push(format!("{ok_label}:"));
        fctx.current_label = ok_label;
    }

    /// The function with `prefix` for the invariant of the struct `ty`, if it
    /// declares one that can fail.
    fn invariant_helper(&self, prefix: &str, ty: &LType) -> Option<String> {
        let LType::Struct(layout) = ty else {
            return None;
        };
        let helper = format!("{prefix}{}", base_type_name(&layout.repr));
        self.has_callable_name(&helper).then_some(helper)
    }

    /// The fields of the struct `value`, which keeps them.
    fn borrowed_fields(
        &mut self,
        layout: &Rc<StructLayoutType>,
        value: &str,
        fctx: &mut FnCtx,
    ) -> Vec<Value> {
        let llvm_ty = llvm_type(&LType::Struct(layout.clone()));
        let fields = layout.fields.iter().enumerate().map(|(index, field)| {
            let repr = (field.ty != LType::Unit).then(|| {
                let reg = self.new_temp();
                fctx.lines
                    .push(format!("  {reg} = extractvalue {llvm_ty} {value}, {index}"));
                reg
            });
            Value {
                ty: field.ty.clone(),
                repr,
            }
        });
        fields.collect()
    }

    /// Runs the invariant helper on the changed struct at `ptr` when its type
    /// declares an invariant.
    fn recheck_struct_invariant(
        &mut self,
        ptr: &str,
        ty: &LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<()> {
        let helper = self.invariant_helper(INVARIANT_HELPER_PREFIX, ty);
        let (LType::Struct(layout), Some(helper)) = (ty, helper) else {
            return Some(());
        };
        let llvm_ty = llvm_type(ty);
        let current = self.new_temp();
        fctx.lines
            .push(format!("  {current} = load {llvm_ty}, {llvm_ty}* {ptr}"));
        let fields = self.borrowed_fields(layout, &current, fctx);
        self.mark_proved_change(span, fctx);
        // The invariant helper is generated by contract lowering after the
        // checker ran, so no checker symbol exists for this call. It returns a
        // second value with the same fields, which only served the check.
        let checked = self.gen_named_function_call_with_values(&helper, None, fields, span, fctx);
        self.leave_proved_call();
        let checked = checked?;
        let checked = self.own_value(checked, fctx);
        self.release_without_drop(checked, fctx);
        Some(())
    }

    /// Whether `ty` is a struct with an invariant that can fail.
    pub(super) fn has_checked_invariant(&self, ty: &LType) -> bool {
        self.invariant_helper(INVARIANT_HOLDS_PREFIX, ty).is_some()
    }

    /// Whether the invariant of the struct `value` holds, as an `i1`. Its type
    /// is one with [`Self::has_checked_invariant`].
    pub(super) fn struct_invariant_holds(
        &mut self,
        value: &Value,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<String> {
        let helper = self.invariant_helper(INVARIANT_HOLDS_PREFIX, &value.ty)?;
        let LType::Struct(layout) = &value.ty else {
            return None;
        };
        let fields = self.borrowed_fields(layout, &coerce_repr(value, &value.ty), fctx);
        let holds = self.gen_named_function_call_with_values(&helper, None, fields, span, fctx)?;
        Some(coerce_repr(&holds, &LType::Bool))
    }
}
