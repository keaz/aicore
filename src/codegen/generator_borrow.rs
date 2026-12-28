//! Names and values that borrow (ADR 0002, rule 5).
//!
//! The ownership pass tells which bindings, branches, element reads and loops
//! can use a value at the place of its owner (`ir::Ownership::borrows`), and
//! `last_use.rs` confirms it for the program that this module gets. Here the
//! generated code checks the last condition: the owner is known, and lives at
//! least as long as the borrow. Without that, the value gets an owner of its
//! own, which is always right.
//!
//! A borrowed name has a slot that nobody releases. The slot holds the address
//! of the value when its last use can take the value from the owner, and a copy
//! of the value otherwise.

use super::generator_memory::{drop_flag_index, is_vec_type, ValuePlace, BOX_STEP};
use super::*;
use crate::ownership::{ElementRead, LoopMode, FOR_NEXT};

/// The type of a step of a loop that reads the elements of a `Vec` in place.
const VEC_LOOP_STEP: &str = "__VecLoopStep";

pub(super) fn is_vec_loop_step(ty: &LType) -> bool {
    matches!(ty, LType::Struct(layout) if layout.repr == VEC_LOOP_STEP)
}

/// A name that stands for a value that something else owns.
#[derive(Debug, Clone)]
pub(super) struct Alias {
    /// Where the value can be. A string literal has no owner.
    owners: Vec<ValuePlace>,
    /// The slot has the address of the value, and its last use can take it.
    pub(super) can_take: bool,
    /// `owners` are the places of the value itself, not of something around it.
    is_exact: bool,
}

impl Alias {
    /// For the slot of a reference to one of `owners`.
    pub(super) fn of_reference(owners: Vec<ValuePlace>) -> Self {
        Alias {
            owners,
            can_take: false,
            is_exact: true,
        }
    }

    pub(super) fn with_owners(mut self, more: Vec<ValuePlace>) -> Self {
        add_owners(&mut self.owners, more);
        self
    }

    /// Whether the value outlives the current call.
    pub(super) fn belong_to_caller(&self, mem: &generator_memory::MemCtx) -> bool {
        let mut owners = self.owners.iter();
        owners.all(|owner| mem.is_borrowed_slot(&owner.root.ptr))
    }
}

/// Adds the places that are not in `owners` yet. Two paths often have the same
/// owner, and in a chain of names the list would double with each name.
fn add_owners(owners: &mut Vec<ValuePlace>, more: Vec<ValuePlace>) {
    for place in more {
        let is_same =
            |known: &ValuePlace| known.root.ptr == place.root.ptr && known.path == place.path;
        if !owners.iter().any(is_same) {
            owners.push(place);
        }
    }
}

/// The value of an `if` or a `match`, which comes from one of several paths.
#[derive(Debug, Default)]
pub(super) struct BranchValue {
    /// The value can stay with its owner.
    borrows: bool,
    /// The function returns the value: each path can end in a tail call.
    pub(super) is_tail: bool,
    /// The owners on all paths so far.
    owners: Vec<ValuePlace>,
    /// Where a path without a known owner leaves its value.
    owned: Option<(String, LType)>,
    /// Marks the code before the paths.
    marker: String,
}

/// The reads of maps whose value the name of a `let` can stand for. When another thread
/// can reach the map, the value needs an owner that lives as long as the name.
#[derive(Debug, Clone, Default)]
pub(super) struct NamedReads {
    nodes: BTreeSet<ir::NodeId>,
    /// The scope of the name.
    scope: usize,
    /// The line where `start` goes: the places of the owners are empty from there on.
    marker: String,
    start: Vec<String>,
    owners: Vec<DropSlot>,
}

/// Adds the reads of maps that the value of `expr` can be a part of. Each of them runs at
/// most once for one value.
fn named_map_reads(
    expr: &ir::Expr,
    elements: &BTreeMap<ir::NodeId, ElementRead>,
    nodes: &mut BTreeSet<ir::NodeId>,
) {
    let mut look = |expr: &ir::Expr| named_map_reads(expr, elements, nodes);
    match &expr.kind {
        ir::ExprKind::Call { callee, args, .. } => match elements.get(&expr.node) {
            Some(ElementRead::MapGet) => {
                nodes.insert(expr.node);
            }
            Some(read) => {
                let count = if *read == ElementRead::Get { 2 } else { 1 };
                match &callee.kind {
                    ir::ExprKind::FieldAccess { base, .. } if args.len() < count => look(base),
                    _ => args.iter().take(1).for_each(look),
                }
            }
            None => {}
        },
        ir::ExprKind::FieldAccess { base: value, .. } | ir::ExprKind::Try { expr: value } => {
            look(value);
        }
        ir::ExprKind::Block { block } | ir::ExprKind::UnsafeBlock { block } => {
            block.tail.iter().for_each(|tail| look(tail));
        }
        ir::ExprKind::If {
            then_block,
            else_block,
            ..
        } => {
            let tails = [then_block, else_block].map(|block| &block.tail);
            tails.into_iter().flatten().for_each(|tail| look(tail));
        }
        ir::ExprKind::Match { expr, arms } => {
            look(expr);
            arms.iter().for_each(|arm| look(&arm.body));
        }
        _ => {}
    }
}

/// Replaces the line `marker` of a function by `start`.
fn replace_marker(marker: &str, start: Vec<String>, fctx: &mut FnCtx) {
    let index = fctx.lines.iter().rposition(|line| line == marker);
    if let Some(index) = index {
        fctx.lines.splice(index..=index, start);
    }
}

impl<'a> Generator<'a> {
    /// Whether values of `ty` can be borrowed: they have parts to count, but
    /// not a single owner.
    pub(super) fn type_is_counted_data(&mut self, ty: &LType) -> bool {
        self.type_has_shared(ty) && !self.type_is_unique(ty)
    }

    /// Whether a value of `ty` is borrowed where the analysis found that it can
    /// be. The build that counts every copy borrows only what holds a channel or
    /// a lock, see `Ownership::count_every_copy`.
    pub(super) fn borrows_value(&mut self, can_borrow: bool, ty: &LType) -> bool {
        can_borrow && (!self.program.ownership.counts_every_copy || self.type_is_counted(ty))
    }

    /// The places that own `value`, or `None` when they are not known. A
    /// temporary without storage has none.
    pub(super) fn owners_of(&self, value: &Value, fctx: &FnCtx) -> Option<Vec<ValuePlace>> {
        let repr = value.repr.as_ref()?;
        if fctx.mem.literals.contains(repr) {
            return Some(Vec::new());
        }
        if let Some(owners) = fctx.mem.borrowed.get(repr) {
            return Some(owners.clone());
        }
        let place = fctx.mem.places.get(repr)?;
        Some(Self::resolve_place(place, fctx))
    }

    /// Whether something else owns `value`.
    pub(super) fn has_owner(&self, value: &Value, fctx: &FnCtx) -> bool {
        let owners = self.owners_of(value, fctx);
        owners.is_some_and(|owners| !owners.is_empty())
    }

    pub(super) fn owners_of_place(&self, place: &ValuePlace, fctx: &FnCtx) -> Vec<ValuePlace> {
        Self::resolve_place(place, fctx)
    }

    /// The places that a place in a borrowed name stands for.
    fn resolve_place(place: &ValuePlace, fctx: &FnCtx) -> Vec<ValuePlace> {
        let Some(alias) = fctx.mem.aliases.get(&place.root.ptr) else {
            return vec![place.clone()];
        };
        let mut owners = alias.owners.clone();
        if alias.is_exact {
            for owner in &mut owners {
                owner.path.extend(&place.path);
            }
        }
        owners
    }

    /// Whether every one of `owners` lives until the scope `index` ends.
    fn outlive_scope(owners: &[ValuePlace], index: usize, fctx: &FnCtx) -> bool {
        owners.iter().all(|owner| {
            let ptr = &owner.root.ptr;
            if fctx.mem.destructured.contains(ptr) {
                // This one ends with its statement.
                return false;
            }
            fctx.mem.belongs_to_caller(ptr)
                || fctx.drop_scopes.iter().take(index + 1).any(|scope| {
                    let mut slots = scope.locals.values().chain(&scope.bindings);
                    let mut temps = scope.temps.iter();
                    slots.any(|slot| slot.ptr == *ptr)
                        || temps.any(|temp| temp.slot.as_ref().unwrap_or(&temp.repr) == ptr)
                })
        })
    }

    /// Whether something in `place` is in a `Box`.
    pub(super) fn is_boxed(place: &ValuePlace, fctx: &FnCtx) -> bool {
        let owners = Self::resolve_place(place, fctx);
        owners.iter().any(|owner| owner.path.contains(&BOX_STEP))
    }

    /// The place itself for a place in a borrowed name, or `None` when that
    /// name can stand for one of several.
    pub(super) fn exact_place(place: &ValuePlace, fctx: &FnCtx) -> Option<ValuePlace> {
        let alias = fctx.mem.aliases.get(&place.root.ptr);
        if alias.is_some_and(|alias| !alias.is_exact) {
            return None;
        }
        <[ValuePlace; 1]>::try_from(Self::resolve_place(place, fctx))
            .ok()
            .map(|[place]| place)
    }

    /// Whether the last use of the value in `place` can take it there: the
    /// function owns it, and no `drop` method reads a value around it.
    fn can_take_from(&mut self, place: &ValuePlace, fctx: &FnCtx) -> bool {
        let mut ty = place.root.ty.clone();
        for step in &place.path {
            if drop_flag_index(&ty).is_some() {
                return false;
            }
            let Some(part) = self.part_type(&ty, *step) else {
                return false;
            };
            ty = part;
        }
        Self::owns_slot(&place.root, fctx)
            || fctx.drop_scopes.iter().any(|scope| {
                let mut slots = scope.temps.iter().filter_map(|temp| temp.slot.as_ref());
                slots.any(|slot| *slot == place.root.ptr)
            })
    }

    /// Storage for a name that borrows a value of type `ty`.
    fn alloc_borrowed_slot(&mut self, ty: &LType, fctx: &mut FnCtx) -> String {
        let slot = self.alloc_binding_slot(ty, fctx);
        if let Some(ctx) = fctx.async_poll_ctx.as_mut() {
            ctx.borrowed_spills.insert(ctx.spill_types.len() - 1);
        }
        slot
    }

    pub(super) fn store_in_slot(&mut self, value: &Value, slot: &str, fctx: &mut FnCtx) {
        let llvm_ty = llvm_slot_type(&value.ty);
        fctx.lines.push(format!(
            "  store {llvm_ty} {}, {llvm_ty}* {slot}",
            slot_repr(value, &value.ty)
        ));
    }

    /// A name for `value` that borrows it until the scope `scope` ends. `None`
    /// when no owner is known that lives so long.
    pub(super) fn borrow_as_local(
        &mut self,
        value: &Value,
        scope: usize,
        fctx: &mut FnCtx,
    ) -> Option<Local> {
        let owners = self.owners_of(value, fctx)?;
        if !Self::outlive_scope(&owners, scope, fctx) {
            return None;
        }
        let place = value.repr.as_ref().and_then(|r| fctx.mem.places.get(r));
        let place = place.cloned();
        let can_take = place
            .as_ref()
            .is_some_and(|place| self.can_take_from(place, fctx));
        let is_exact = place.is_some_and(|place| {
            let around = fctx.mem.aliases.get(&place.root.ptr);
            around.is_none_or(|alias| alias.is_exact)
        });
        let slot = if can_take {
            let slot = self.alloc_address_slot(&value.ty, fctx);
            self.store_address(value.clone(), &slot, fctx);
            slot
        } else {
            let slot = self.alloc_borrowed_slot(&value.ty, fctx);
            self.store_in_slot(value, &slot, fctx);
            slot
        };
        let alias = Alias {
            owners,
            can_take,
            is_exact,
        };
        fctx.mem.add_alias(&slot, alias);
        Some(Local {
            ty: value.ty.clone(),
            ptr: slot,
            indirect: can_take,
        })
    }

    /// Another alternative of an or-pattern gives the name with the slot `slot`
    /// its value.
    pub(super) fn borrow_again(&mut self, value: &Value, slot: &str, fctx: &mut FnCtx) {
        let Some(mut alias) = fctx.mem.aliases.get(slot).cloned() else {
            return;
        };
        if alias.can_take {
            self.store_address(value.clone(), slot, fctx);
        } else {
            self.store_in_slot(value, slot, fctx);
        }
        let place = value.repr.as_ref().and_then(|r| fctx.mem.places.get(r));
        let place = place.cloned();
        alias.can_take &= place.is_some_and(|place| self.can_take_from(&place, fctx));
        let owners = self.owners_of(value, fctx).unwrap_or_default();
        add_owners(&mut alias.owners, owners);
        fctx.mem.add_alias(slot, alias);
    }

    /// The value for the name `node` in a pattern, which owns it: the part of
    /// the matched value itself when nothing reads that later.
    pub(super) fn own_part(&mut self, node: ir::NodeId, value: Value, fctx: &mut FnCtx) -> Value {
        let place = value.repr.as_ref().and_then(|r| fctx.mem.places.get(r));
        let place = place.cloned();
        let takes = self.last_uses.takes_part(node)
            && place.is_some_and(|place| self.can_take_from(&place, fctx));
        fctx.mem.set_last_use(&value, takes);
        self.own_value(value, fctx)
    }

    /// Declares the name `node` of a pattern, whose value is in `local` until
    /// the arm is chosen, as the owner of that value.
    pub(super) fn own_borrowed_name(
        &mut self,
        node: ir::NodeId,
        name: &str,
        local: &Local,
        fctx: &mut FnCtx,
    ) {
        let value = self.load_local(local, fctx);
        if let Some(repr) = &value.repr {
            fctx.mem.track_place(repr, local.clone(), Vec::new());
        }
        let value = self.own_part(node, value, fctx);
        let slot = self.alloc_binding_slot(&value.ty, fctx);
        self.store_in_slot(&value, &slot, fctx);
        self.bind_owned_slot(name, value.ty, slot, fctx);
        self.note_variable(name, None, fctx);
    }

    /// Puts `value` into the frame for a closure or a trait object that ends
    /// before the frame does. The header is that of a static block, so nobody counts
    /// or releases it.
    pub(super) fn emit_borrowed_box(&mut self, value: &Value, fctx: &mut FnCtx) -> String {
        let fields = [
            ("count", LType::Int),
            ("ops", LType::Int),
            ("value", value.ty.clone()),
        ];
        let block_ty = LType::from(StructLayoutType {
            llvm: Default::default(),
            drop_flag: false,
            repr: "__BorrowedBox".to_string(),
            fields: fields
                .map(|(name, ty)| StructFieldType {
                    name: name.to_string(),
                    ty,
                })
                .into(),
        });
        let block_llvm = llvm_type(&block_ty);
        let slot = self.alloc_borrowed_slot(&block_ty, fctx);
        let value_llvm = llvm_type(&value.ty);
        let [header, block, content, raw] = [(); 4].map(|()| self.new_temp());
        fctx.lines.extend([
            format!("  {header} = insertvalue {block_llvm} zeroinitializer, i64 -1, 0"),
            format!(
                "  {block} = insertvalue {block_llvm} {header}, {value_llvm} {}, 2",
                slot_repr(value, &value.ty)
            ),
            format!("  store {block_llvm} {block}, {block_llvm}* {slot}"),
            format!(
                "  {content} = getelementptr inbounds {block_llvm}, {block_llvm}* {slot}, i32 0, i32 2"
            ),
            format!("  {raw} = bitcast {value_llvm}* {content} to i8*"),
        ]);
        raw
    }

    /// Gives a temporary storage, so that its parts can be borrowed and taken.
    pub(super) fn store_temporary(&mut self, value: Value, fctx: &mut FnCtx) -> Value {
        if fctx.terminated
            || !self.type_is_counted_data(&value.ty)
            || self.owners_of(&value, fctx).is_some()
        {
            return value;
        }
        let Some(position) = generator_memory::innermost_temp(fctx, &value) else {
            return value;
        };
        let scope = fctx.drop_scopes.len() - 1;
        let mut value = value;
        let llvm_ty = llvm_type(&value.ty);
        let slot = match fctx.drop_scopes[scope].temps[position].slot.clone() {
            Some(slot) => slot,
            None => {
                let slot = self.alloc_binding_slot(&value.ty, fctx);
                self.store_in_slot(&value, &slot, fctx);
                slot
            }
        };
        if value
            .repr
            .as_ref()
            .is_some_and(|repr| !repr.starts_with('%'))
        {
            // A constant has no register to look its place up by.
            let repr = self.new_temp();
            fctx.lines
                .push(format!("  {repr} = load {llvm_ty}, {llvm_ty}* {slot}"));
            value.repr = Some(repr);
        }
        let temp = &mut fctx.drop_scopes[scope].temps[position];
        let place = temp.slot.replace(slot.clone());
        let place = place.unwrap_or(std::mem::take(&mut temp.repr));
        temp.repr = value.repr.clone().unwrap_or_default();
        let temp = temp.clone();
        self.note_disowned(&place, fctx);
        self.note_owned_temp(&temp, fctx);
        let root = Local {
            ty: value.ty.clone(),
            ptr: slot,
            indirect: false,
        };
        let repr = temp.repr.clone();
        fctx.mem.track_place(&repr, root, Vec::new());
        fctx.mem.set_last_use(&value, true);
        value
    }

    /// Ends the innermost scope, and keeps `value` with its owner if that lives
    /// longer. `is_owned` tells whether the value belongs to nobody yet.
    pub(super) fn close_scope_of_tail(
        &mut self,
        mut value: Option<Value>,
        is_owned: &mut bool,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let scope = fctx.drop_scopes.len().saturating_sub(1);
        if !*is_owned {
            let stays = value
                .as_ref()
                .is_some_and(|value| self.stays_with_owner(value, scope, fctx));
            if !stays {
                value = value.map(|value| self.own_value(value, fctx));
                *is_owned = true;
            }
        }
        if !fctx.terminated {
            let in_flight = value.as_ref().filter(|_| *is_owned);
            self.emit_drops_around(in_flight, scope, fctx);
        }
        fctx.drop_scopes.pop();
        value
    }

    /// Whether `value` has an owner outside of the scope `scope`.
    fn stays_with_owner(&mut self, value: &Value, scope: usize, fctx: &FnCtx) -> bool {
        !fctx.terminated
            && scope > 0
            && self.type_is_counted_data(&value.ty)
            && self
                .owners_of(value, fctx)
                .is_some_and(|owners| Self::outlive_scope(&owners, scope - 1, fctx))
    }

    /// Starts the paths of the `if` or `match` expression `node`.
    pub(super) fn open_branches(&mut self, node: ir::NodeId, fctx: &mut FnCtx) -> BranchValue {
        let borrows = self.last_uses.borrows().branches.contains(&node);
        let mut branches = BranchValue {
            borrows,
            is_tail: std::mem::take(&mut fctx.tail_return_mode),
            ..BranchValue::default()
        };
        if borrows {
            branches.marker = format!("  ; owner of {}", self.new_temp());
            fctx.lines.push(branches.marker.clone());
        }
        branches
    }

    /// Whether the value of each path belongs to nobody until the paths meet.
    /// Otherwise it stays with its owner, or is in `BranchValue::owned`.
    pub(super) fn branches_own(&mut self, branches: &BranchValue, ty: &LType) -> bool {
        !self.borrows_value(branches.borrows, ty) || !self.type_is_counted_data(ty)
    }

    /// The value of one path, at the end of the scope of that path.
    pub(super) fn branch_value(
        &mut self,
        value: Value,
        branches: &mut BranchValue,
        fctx: &mut FnCtx,
    ) -> Value {
        if matches!(value.ty, LType::Ref { .. }) {
            let owners = value.repr.as_ref().and_then(|r| fctx.mem.borrowed.get(r));
            add_owners(&mut branches.owners, owners.cloned().unwrap_or_default());
            return value;
        }
        if self.branches_own(branches, &value.ty) {
            return self.own_value(value, fctx);
        }
        let scope = fctx.drop_scopes.len().saturating_sub(1);
        if self.stays_with_owner(&value, scope, fctx) {
            let owners = self.owners_of(&value, fctx).unwrap_or_default();
            add_owners(&mut branches.owners, owners);
            return value;
        }
        let value = self.own_value(value, fctx);
        if !fctx.terminated {
            if branches.owned.is_none() {
                let slot = self.alloc_binding_slot(&value.ty, fctx);
                branches.owned = Some((slot, value.ty.clone()));
            }
            if let Some((slot, _)) = branches.owned.clone() {
                self.store_in_slot(&value, &slot, fctx);
            }
        }
        value
    }

    /// The value of the whole expression, where the paths meet.
    pub(super) fn close_branches(
        &mut self,
        value: Value,
        branches: BranchValue,
        fctx: &mut FnCtx,
    ) -> Value {
        if let (LType::Ref { .. }, Some(repr)) = (&value.ty, &value.repr) {
            fctx.mem.borrowed.insert(repr.clone(), branches.owners);
            return value;
        }
        if self.branches_own(&branches, &value.ty) {
            self.remove_marker(&branches, Vec::new(), fctx);
            return self.temp_value(value, fctx);
        }
        let mut owners = branches.owners.clone();
        let mut start = Vec::new();
        if let Some((slot, ty)) = &branches.owned {
            let llvm_ty = llvm_type(ty);
            start.push(format!(
                "  store {llvm_ty} zeroinitializer, {llvm_ty}* {slot}"
            ));
            start.extend(self.owned_binding_event(ty, slot, fctx));
        }
        self.remove_marker(&branches, start, fctx);
        if let Some((slot, ty)) = branches.owned {
            let root = Local {
                ty: ty.clone(),
                ptr: slot.clone(),
                indirect: false,
            };
            owners.push(ValuePlace::of_owner(root));
            fctx.drop_scopes
                .last_mut()
                .expect("a function has a drop scope")
                .temps
                .push(generator_memory::TempSlot {
                    ty,
                    repr: slot.clone(),
                    slot: Some(slot),
                });
        }
        if let Some(repr) = &value.repr {
            fctx.mem.borrowed.insert(repr.clone(), owners);
        }
        value
    }

    /// Replaces the line before the paths by `start`.
    pub(super) fn remove_marker(
        &mut self,
        branches: &BranchValue,
        start: Vec<String>,
        fctx: &mut FnCtx,
    ) {
        if !branches.marker.is_empty() {
            replace_marker(&branches.marker, start, fctx);
        }
    }

    /// A call that reads an element of a `Vec` and leaves it there. `None` when
    /// the call `node` is no such call.
    pub(super) fn gen_element_read(
        &mut self,
        node: ir::NodeId,
        callee: &ir::Expr,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        let read = *self.last_uses.borrows().elements.get(&node)?;
        let mut operands: Vec<&ir::Expr> = Vec::with_capacity(2);
        let count = match read {
            ElementRead::Get | ElementRead::MapGet => 2,
            ElementRead::First | ElementRead::Last => 1,
        };
        if args.len() < count {
            let ir::ExprKind::FieldAccess { base, .. } = &callee.kind else {
                return None;
            };
            operands.push(base);
        }
        operands.extend(args);
        let vec = operands.first()?;
        if read == ElementRead::MapGet {
            return Some(self.read_map_value(node, &operands, span, fctx));
        }
        Some(self.read_element(read, vec, operands.get(1).copied(), span, fctx))
    }

    fn read_element(
        &mut self,
        read: ElementRead,
        vec: &ir::Expr,
        index: Option<&ir::Expr>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let vec_span = vec.span;
        let vec = self.gen_expr(vec, fctx)?;
        let vec = self.store_temporary(vec, fctx);
        let index = match index {
            Some(index) => {
                let index = self.gen_expr(index, fctx)?;
                index.repr.unwrap_or_else(|| "0".to_string())
            }
            None => "0".to_string(),
        };
        let (elem_ty, elem_repr) = self.vec_element_info(&vec.ty, "get", vec_span)?;
        let option_ty = self.parse_type_repr(&format!("Option[{elem_repr}]"), span)?;
        let (ptr, len, cap) = self.vec_ptr_len_cap_i8(&vec, vec_span, fctx)?;
        let index = if read == ElementRead::Last {
            let last = self.new_temp();
            fctx.lines.push(format!("  {last} = sub i64 {len}, 1"));
            last
        } else {
            index
        };
        let elem_llvm = llvm_slot_type(&elem_ty);
        let slot = self.alloc_entry_slot(&elem_ty, fctx);
        let found = self.read_vec_element([&ptr, &len, &cap], &index, &elem_ty, &slot, fctx);
        let [has_value, element] = [(); 2].map(|()| self.new_temp());
        fctx.lines.extend([
            format!("  {has_value} = icmp ne i64 {found}, 0"),
            format!("  {element} = load {elem_llvm}, {elem_llvm}* {slot}"),
        ]);
        let element = Value {
            ty: elem_ty,
            repr: Some(element),
        };
        let owners = self.owners_of(&vec, fctx);
        self.element_option(&option_ty, element, &has_value, owners, span, fctx)
    }

    /// `map.get(m, key)`, whose value stays in the map.
    fn read_map_value(
        &mut self,
        node: ir::NodeId,
        operands: &[&ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let map = self.gen_expr(operands[0], fctx)?;
        let types = self.map_types(&map.ty, "get", operands[0].span)?;
        if self.type_is_unique(&types.value) {
            // The value is an alias, or a counted owner when another thread can reach the map.
            let key = operands[1];
            let option = self.gen_map_find(&map, operands[0].span, key, span, fctx)?;
            return Some(self.temp_value(option, fctx));
        }
        let found = self.gen_map_peek(node, &map, operands[0].span, operands[1], fctx)?;
        let option_ty = format!("Option[{}]", render_type(&found.value.ty));
        let option_ty = self.parse_type_repr(&option_ty, span)?;
        let owners = self.owners_of(&map, fctx).map(|mut owners| {
            owners.extend(found.keeper.clone());
            owners
        });
        self.element_option(
            &option_ty,
            found.value,
            &found.has_value,
            owners,
            span,
            fctx,
        )
    }

    /// The place that owns `value`, which the read `node` found in a map. It has the value
    /// until the end of the statement, or as long as the name of a `let` can stand for it.
    pub(super) fn keep_found_value(
        &mut self,
        node: ir::NodeId,
        value: &Value,
        fctx: &mut FnCtx,
    ) -> ValuePlace {
        let slot = self.alloc_binding_slot(&value.ty, fctx);
        self.store_in_slot(value, &slot, fctx);
        let owner = DropSlot {
            ty: value.ty.clone(),
            ptr: slot.clone(),
        };
        let scope = if fctx.mem.named_reads.nodes.contains(&node) {
            // The block can end before this code runs.
            let llvm_ty = llvm_type(&value.ty);
            let mut start = vec![format!(
                "  store {llvm_ty} zeroinitializer, {llvm_ty}* {slot}"
            )];
            start.extend(self.owned_binding_event(&value.ty, &slot, fctx));
            let reads = &mut fctx.mem.named_reads;
            reads.start.extend(start);
            reads.owners.push(owner.clone());
            reads.scope
        } else {
            self.note_owned_binding(&value.ty, &slot, fctx);
            fctx.drop_scopes.len() - 1
        };
        fctx.drop_scopes[scope].bindings.push(owner);
        ValuePlace::of_owner(Local {
            ty: value.ty.clone(),
            ptr: slot,
            indirect: false,
        })
    }

    /// Starts the `let` that gives `symbol` the value of `expr`. Returns the state of the
    /// `let` around it, for `close_named_reads`.
    pub(super) fn open_named_reads(
        &mut self,
        symbol: ir::SymbolId,
        expr: &ir::Expr,
        fctx: &mut FnCtx,
    ) -> NamedReads {
        let borrows = self.last_uses.borrows();
        let mut reads = NamedReads::default();
        if borrows.lets.contains(&symbol) {
            named_map_reads(expr, &borrows.elements, &mut reads.nodes);
        }
        if !reads.nodes.is_empty() {
            reads.scope = fctx.drop_scopes.len().saturating_sub(2);
            reads.marker = format!("  ; owners of {}", self.new_temp());
            fctx.lines.push(reads.marker.clone());
        }
        std::mem::replace(&mut fctx.mem.named_reads, reads)
    }

    /// The value of the `let` is ready.
    pub(super) fn close_named_reads(
        &mut self,
        symbol: ir::SymbolId,
        outer: NamedReads,
        fctx: &mut FnCtx,
    ) {
        let reads = std::mem::replace(&mut fctx.mem.named_reads, outer);
        if reads.nodes.is_empty() {
            return;
        }
        replace_marker(&reads.marker, reads.start, fctx);
        // The end of a branch forgets what the branch declared in the scopes around it.
        let scope = &mut fctx.drop_scopes[reads.scope];
        let is_owner = |slot: &DropSlot| reads.owners.iter().any(|owner| owner.ptr == slot.ptr);
        scope.bindings.retain(|slot| !is_owner(slot));
        match <[DropSlot; 1]>::try_from(reads.owners) {
            // The value ends in the order of the names.
            Ok([owner]) => {
                scope.locals.insert(symbol, owner);
            }
            Err(owners) => scope.bindings.extend(owners),
        }
    }

    /// `Some(element)` when `has_value` holds, else `None`. The element stays
    /// with `owners`; without them the result has a reference of its own.
    fn element_option(
        &mut self,
        option_ty: &LType,
        element: Value,
        has_value: &str,
        owners: Option<Vec<ValuePlace>>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let owners = owners.filter(|_| self.type_is_counted_data(&element.ty));
        let Some(owners) = owners else {
            let option = self.wrap_borrowed_option(option_ty, element, has_value, span, fctx)?;
            return Some(self.temp_value(option, fctx));
        };
        let option = self.wrap_uncounted_option(option_ty, element, has_value, span, fctx)?;
        if let Some(repr) = &option.repr {
            fctx.mem.borrowed.insert(repr.clone(), owners);
        }
        Some(option)
    }

    /// Lowers `let iterator = aic_for_into_iter(vec)`, the start of a `for`
    /// loop that reads the elements of a `Vec` in place. The iterator is a view
    /// of the elements that are left. `None` for other loops.
    pub(super) fn gen_vec_loop_start(
        &mut self,
        symbol: ir::SymbolId,
        name: &str,
        expr: &ir::Expr,
        fctx: &mut FnCtx,
    ) -> Option<Option<LetBinding>> {
        let mode = *self.last_uses.borrows().loops.get(&symbol)?;
        let ir::ExprKind::Call {
            args, symbol: iter, ..
        } = &expr.kind
        else {
            return None;
        };
        let [source] = args.as_slice() else {
            return None;
        };
        if mode == LoopMode::Parts {
            return self.gen_text_loop_start(symbol, name, source, fctx);
        }
        let drain = mode == LoopMode::HandOver;
        if drain && self.program.ownership.counts_every_copy {
            return None;
        }
        let vec = self.gen_expr(source, fctx)?;
        let element = if drain && is_vec_type(&vec.ty) {
            let (ty, _) = self.vec_element_info(&vec.ty, "for", source.span)?;
            Some(ty)
        } else {
            None
        };
        if !is_vec_type(&vec.ty)
            || element
                .as_ref()
                .is_some_and(|ty| self.release_order_is_visible(ty) != 0)
            || self.type_is_unique(&vec.ty)
            || !self.borrows_value(true, &vec.ty)
        {
            // Such as an instance of a generic function for values with one owner.
            let type_args = self.type_args_of_call(expr.node);
            self.call_type_args.push(type_args);
            let start = self.gen_other_loop_start((symbol, name), vec, *iter, source.span, fctx);
            self.call_type_args.pop();
            return Some(start);
        }
        let scope = fctx.drop_scopes.len().saturating_sub(2);
        let borrowed = self
            .owners_of(&vec, fctx)
            .filter(|owners| mode == LoopMode::Borrow && Self::outlive_scope(owners, scope, fctx));
        let mut owner = None;
        let mut value = vec;
        let owners = match borrowed {
            Some(owners) => owners,
            None => {
                value = self.own_value(value, fctx);
                let slot = self.alloc_binding_slot(&value.ty, fctx);
                self.store_in_slot(&value, &slot, fctx);
                owner = Some(DropSlot {
                    ty: value.ty.clone(),
                    ptr: slot.clone(),
                });
                vec![ValuePlace::of_owner(Local {
                    ty: value.ty.clone(),
                    ptr: slot,
                    indirect: false,
                })]
            }
        };
        let slot = self.alloc_borrowed_slot(&value.ty, fctx);
        self.store_in_slot(&value, &slot, fctx);
        // The owner stays at the original address for every exit, including
        // unwinding. Only this hidden view advances. No code can obtain a new
        // reference to the buffer through the view or through a moved item.
        if let Some(ty) = element.filter(|ty| self.type_has_shared(ty)) {
            let own = self.can_drain_vec(&value, &ty, source.span, fctx)?;
            fctx.mem.vec_drains.insert(slot.clone(), own);
        }
        let alias = Alias {
            owners,
            can_take: false,
            is_exact: false,
        };
        fctx.mem.add_alias(&slot, alias);
        fctx.mem.vec_views.insert(slot.clone());
        Some(Some(LetBinding {
            symbol,
            name: name.to_string(),
            local: Local {
                ty: value.ty,
                ptr: slot,
                indirect: false,
            },
            slot: owner,
        }))
    }

    fn gen_other_loop_start(
        &mut self,
        (symbol, name): (ir::SymbolId, &str),
        source: Value,
        iter: Option<ir::SymbolId>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<LetBinding> {
        let iterator = self.gen_iterator_of(source, iter, span, fctx)?;
        let iterator = self.own_value(iterator, fctx);
        let slot = self.let_slot(symbol, &iterator.ty, fctx);
        self.store_in_slot(&iterator, &slot, fctx);
        Some(LetBinding::new(symbol, name, iterator.ty, slot))
    }

    /// `aic_for_next_iter(iterator)` for a view of `gen_vec_loop_start`: the
    /// next element, borrowed or handed over. `None` for other iterators.
    pub(super) fn gen_vec_loop_step(
        &mut self,
        callee: &ir::Expr,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        let (ir::ExprKind::Var(callee), [iterator]) = (&callee.kind, args) else {
            return None;
        };
        let ir::ExprKind::Var(name) = &iterator.kind else {
            return None;
        };
        if callee != FOR_NEXT {
            return None;
        }
        let view = find_local(&fctx.vars, name)?;
        if !fctx.mem.vec_views.contains(&view.ptr) {
            return None;
        }
        if generator_text_loop::is_text_loop(&view.ty) {
            let part = self.next_text_part(&view, span, fctx);
            let step = part.map(|part| self.vec_loop_step(part, None, fctx));
            return Some(step.map(|step| self.temp_value(step, fctx)));
        }
        Some(self.step_vec_view(&view, span, fctx))
    }

    fn step_vec_view(
        &mut self,
        view: &Local,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let (elem_ty, elem_repr) = self.vec_element_info(&view.ty, "for", span)?;
        let option_ty = self.parse_type_repr(&format!("Option[{elem_repr}]"), span)?;
        let vec_llvm = llvm_type(&view.ty);
        let elem_llvm = llvm_slot_type(&elem_ty);
        let slot = self.alloc_entry_slot(&elem_ty, fctx);
        let [ptr_field, len_field, len, has_value] = [(); 4].map(|()| self.new_temp());
        let [address, first, item, next, next_address, next_len, element] =
            [(); 7].map(|()| self.new_temp());
        let item_label = self.new_label("for_item");
        let done_label = self.new_label("for_step");
        let view_ptr = &view.ptr;
        fctx.lines.extend([
            format!("  {ptr_field} = getelementptr inbounds {vec_llvm}, {vec_llvm}* {view_ptr}, i32 0, i32 0"),
            format!("  {len_field} = getelementptr inbounds {vec_llvm}, {vec_llvm}* {view_ptr}, i32 0, i32 1"),
            format!("  {len} = load i64, i64* {len_field}"),
            format!("  {has_value} = icmp sgt i64 {len}, 0"),
            format!("  br i1 {has_value}, label %{item_label}, label %{done_label}"),
            format!("{item_label}:"),
            format!("  {address} = load i64, i64* {ptr_field}"),
            format!("  {first} = inttoptr i64 {address} to {elem_llvm}*"),
        ]);
        let drain = fctx.mem.vec_drains.get(view_ptr).cloned();
        let item = if let Some(own) = &drain {
            // The slot is emptied before control reaches the loop body. On
            // a shared buffer take_if retains one reference and never writes.
            let taken = self.take_if(&first, &elem_ty, own, fctx);
            coerce_repr(&taken, &elem_ty)
        } else {
            fctx.lines
                .push(format!("  {item} = load {elem_llvm}, {elem_llvm}* {first}"));
            item
        };
        fctx.lines.extend([
            format!("  store {elem_llvm} {item}, {elem_llvm}* {slot}"),
            format!("  {next} = getelementptr {elem_llvm}, {elem_llvm}* {first}, i64 1"),
            format!("  {next_address} = ptrtoint {elem_llvm}* {next} to i64"),
            format!("  store i64 {next_address}, i64* {ptr_field}"),
            format!("  {next_len} = sub i64 {len}, 1"),
            format!("  store i64 {next_len}, i64* {len_field}"),
            format!("  br label %{done_label}"),
            format!("{done_label}:"),
            format!("  {element} = load {elem_llvm}, {elem_llvm}* {slot}"),
        ]);
        fctx.current_label = done_label;
        let element = Value {
            ty: elem_ty,
            repr: Some(element),
        };
        if drain.is_some() {
            let option = self.wrap_uncounted_option(&option_ty, element, &has_value, span, fctx)?;
            let step = self.vec_loop_step(option, None, fctx);
            return Some(self.temp_value(step, fctx));
        }
        let owners = fctx.mem.aliases.get(&view.ptr).map(|a| a.owners.clone());
        let option =
            self.element_option(&option_ty, element, &has_value, owners.clone(), span, fctx)?;
        let option = if fctx
            .mem
            .borrowed
            .contains_key(option.repr.as_deref().unwrap_or(""))
        {
            option
        } else {
            self.own_value(option, fctx)
        };
        Some(self.vec_loop_step(option, owners, fctx))
    }

    /// The step of a loop with the item `option`, which the step owns, or which stays
    /// with `owners`. Only the item: the view itself went on to the next element.
    fn vec_loop_step(
        &mut self,
        option: Value,
        owners: Option<Vec<ValuePlace>>,
        fctx: &mut FnCtx,
    ) -> Value {
        let step_ty = LType::from(StructLayoutType {
            llvm: Default::default(),
            drop_flag: false,
            repr: VEC_LOOP_STEP.to_string(),
            fields: vec![StructFieldType {
                name: "item".to_string(),
                ty: option.ty.clone(),
            }],
        });
        let step_llvm = llvm_type(&step_ty);
        let is_counted = self.type_is_counted_data(&option.ty);
        let step = self.new_temp();
        fctx.lines.push(format!(
            "  {step} = insertvalue {step_llvm} undef, {} {}, 0",
            llvm_type(&option.ty),
            coerce_repr(&option, &option.ty)
        ));
        if let Some(owners) = owners.filter(|_| is_counted) {
            fctx.mem.borrowed.insert(step.clone(), owners);
        }
        Value {
            ty: step_ty,
            repr: Some(step),
        }
    }
}
