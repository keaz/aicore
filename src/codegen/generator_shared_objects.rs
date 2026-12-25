//! The types of `std.concurrent` whose values share one object: channels, locks,
//! tasks, atomics and thread-locals. The `Pool` of `std.pool` and the async
//! operations of `std.fs`, `std.net` and `std.tls` belong to them too.
//!
//! A value of such a type is only the handle of an object in the runtime, which
//! counts the values that own it. Each copy adds one, and the last value to go
//! ends the object. A handle with the alias bit is not counted, like that of
//! every other resource type.
//!
//! A `MutexGuard` holds the value of a lock until it goes away. The runtime then
//! gives the value back to the lock and unlocks it. The right to do that is the
//! drop flag of the field `guard_kind`: `guard_set` moves it to the new guard.

use super::generator_memory::{
    drop_flag_index, llvm_size_of, GlueKind, ValuePlace, DROP_FLAG_TYPE,
};
use super::*;
use crate::ownership::COUNTED_TYPES;

/// The fields of `MutexGuard[T]`.
const GUARD_HANDLE: usize = 0;
const GUARD_KIND: usize = 1;
const GUARD_VALUE: usize = 2;

/// The drop flag of a guard whose value, or a part of it, moved away
/// (`AIC_RT_GUARD_EMPTY` in the runtime).
const GUARD_EMPTY: i64 = -1;

/// A type whose values are counted by the object that they share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CountedHandle {
    /// The runtime function that counts a copy.
    pub(super) retain_fn: &'static str,
    /// The one for a value that goes away.
    pub(super) end_fn: &'static str,
}

fn short_base_name(repr: &str) -> &str {
    let base = base_type_name(repr);
    base.rsplit('.').next().unwrap_or(base)
}

/// The runtime functions for `ty`, when it is one of [`COUNTED_TYPES`]. A struct
/// of the program can have the name of one. The handle is the only field.
pub(super) fn counted_handle(ty: &LType) -> Option<CountedHandle> {
    let LType::Struct(layout) = ty else {
        return None;
    };
    let [field] = layout.fields.as_slice() else {
        return None;
    };
    let name = short_base_name(&layout.repr);
    let is_handle = field.name == "handle" && field.ty == LType::Int && !layout.drop_flag;
    let is_generic = !name.starts_with("Async") && !name.starts_with("Atomic");
    if !is_handle || !COUNTED_TYPES.contains(&name) || layout.repr.ends_with(']') != is_generic {
        return None;
    }
    let (retain_fn, end_fn) = match name {
        "Sender" => ("aic_rt_conc_sender_retain", "aic_rt_conc_sender_end"),
        "Receiver" => ("aic_rt_conc_receiver_retain", "aic_rt_conc_receiver_end"),
        "Mutex" => ("aic_rt_conc_mutex_retain", "aic_rt_conc_mutex_end"),
        // The handle of a pool is that of the lock around its link.
        "RwLock" | "Pool" => ("aic_rt_conc_rwlock_retain", "aic_rt_conc_rwlock_end"),
        // An operation of `std.fs` is a task.
        "Task" | "AsyncFsBoolOp" | "AsyncFsBytesOp" | "AsyncFsTextOp" => {
            ("aic_rt_conc_task_retain", "aic_rt_conc_task_end")
        }
        "AsyncAcceptOp" | "AsyncIntOp" | "AsyncStringOp" => {
            ("aic_rt_async_op_retain", "aic_rt_async_op_end")
        }
        "AtomicInt" => (
            "aic_rt_conc_atomic_int_retain",
            "aic_rt_conc_atomic_int_end",
        ),
        "AtomicBool" => (
            "aic_rt_conc_atomic_bool_retain",
            "aic_rt_conc_atomic_bool_end",
        ),
        "ThreadLocal" => ("aic_rt_conc_tl_retain", "aic_rt_conc_tl_end"),
        _ => return None,
    };
    Some(CountedHandle { retain_fn, end_fn })
}

/// Whether `ty` is the enum `GuardKind` of std, which has the drop flag of a
/// guard.
pub(super) fn is_guard_kind(ty: &LType) -> bool {
    let LType::Enum(layout) = ty else {
        return false;
    };
    short_base_name(&layout.repr) == "GuardKind"
        && layout.variants.len() == 2
        && layout
            .variants
            .iter()
            .zip(["MutexGuardKind", "RwLockWriteGuardKind"])
            .all(|(variant, name)| variant.name == name && variant.payload.is_none())
}

/// The type of the value in `ty`, when that is the `MutexGuard` of std.
pub(super) fn guard_value_type(ty: &LType) -> Option<&LType> {
    let LType::Struct(layout) = ty else {
        return None;
    };
    let [handle, kind, value] = layout.fields.as_slice() else {
        return None;
    };
    let is_guard = short_base_name(&layout.repr) == "MutexGuard"
        && handle.ty == LType::Int
        && is_guard_kind(&kind.ty);
    is_guard.then_some(&value.ty)
}

/// Whether the end of a value of `ty` uses the whole value, so that nothing can
/// take a part of it before.
pub(super) fn ends_as_a_whole(ty: &LType) -> bool {
    drop_flag_index(ty).is_some() || guard_value_type(ty).is_some()
}

impl<'a> Generator<'a> {
    /// The end of the guard `%v`: gives its value back to the lock. The code
    /// after it is for a guard without the right to unlock.
    pub(super) fn push_guard_end(&mut self, ty: &LType, lines: &mut Vec<String>) {
        let LType::Struct(layout) = ty else {
            return;
        };
        self.declare_runtime("declare void @aic_rt_conc_guard_end(i64, i64, i64, i8*, i64, i8*)");
        let (kind_ty, value_ty) = (
            &layout.fields[GUARD_KIND].ty,
            &layout.fields[GUARD_VALUE].ty,
        );
        let flag_index = drop_flag_index(kind_ty).expect("a guard has a drop flag");
        let (llvm_ty, llvm_kind) = (llvm_type(ty), llvm_type(kind_ty));
        let llvm_value = llvm_slot_type(value_ty);
        let ops = if self.type_has_shared(value_ty) {
            self.box_ops_operand(value_ty)
        } else {
            "null".to_string()
        };
        let [kind, flag, is_none] = [(); 3].map(|()| self.new_temp());
        lines.extend([
            format!("  {kind} = extractvalue {llvm_ty} %v, {GUARD_KIND}"),
            format!("  {flag} = extractvalue {llvm_kind} {kind}, {flag_index}"),
            format!("  {is_none} = icmp eq {DROP_FLAG_TYPE} {flag}, 0"),
            format!("  br i1 {is_none}, label %copy, label %guard"),
            "guard:".to_string(),
        ]);
        self.push_deferral(ty, "%v", lines);
        let [handle, tag, lock, value, slot, raw] = [(); 6].map(|()| self.new_temp());
        lines.extend([
            format!("  {slot} = alloca {llvm_value}"),
            format!("  {handle} = extractvalue {llvm_ty} %v, {GUARD_HANDLE}"),
            format!("  {tag} = extractvalue {llvm_kind} {kind}, 0"),
            format!("  {lock} = zext i32 {tag} to i64"),
            format!("  {value} = extractvalue {llvm_ty} %v, {GUARD_VALUE}"),
            format!("  store {llvm_value} {value}, {llvm_value}* {slot}"),
            format!("  {raw} = bitcast {llvm_value}* {slot} to i8*"),
            format!(
                "  call void @aic_rt_conc_guard_end(i64 {handle}, i64 {lock}, i64 {flag}, i8* {raw}, i64 {}, i8* {ops})",
                llvm_size_of(&llvm_value)
            ),
            "  ret void".to_string(),
            "copy:".to_string(),
        ]);
        if self.type_has_shared(value_ty) {
            let part = self.new_temp();
            lines.push(format!(
                "  {part} = extractvalue {llvm_ty} %v, {GUARD_VALUE}"
            ));
            self.push_release(value_ty, &part, lines);
        }
    }

    /// `aic_conc_guard_end_intrinsic(guard)`: takes the guard and ends it.
    pub(super) fn gen_guard_end_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let [arg] = args else {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "aic_conc_guard_end_intrinsic expects one argument",
                self.file,
                span,
            ));
            return None;
        };
        let guard = self.gen_expr(arg, fctx)?;
        if guard_value_type(&guard.ty).is_none() {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "aic_conc_guard_end_intrinsic expects a guard, found '{}'",
                    render_type(&guard.ty)
                ),
                self.file,
                arg.span,
            ));
            return None;
        }
        let guard = self.own_value(guard, fctx);
        self.emit_release(&guard, fctx);
        Some(Value {
            ty: LType::Unit,
            repr: None,
        })
    }

    /// Something moved out of `place`. The guards that it is in have no value
    /// left for their lock.
    pub(super) fn note_guards_emptied(&mut self, place: &ValuePlace, fctx: &mut FnCtx) {
        let mut ty = place.root.ty.clone();
        for (depth, step) in place.path.iter().enumerate() {
            if *step == GUARD_VALUE && guard_value_type(&ty).is_some() {
                let mut guard = ValuePlace::of_owner(place.root.clone());
                guard.path = place.path[..depth].to_vec();
                let ptr = self.place_ptr(&guard, fctx);
                self.change_guard_flag(&ptr, &ty, "ne", 0, GUARD_EMPTY, fctx);
            }
            let Some(part) = self.part_type(&ty, *step) else {
                return;
            };
            ty = part;
        }
    }

    /// The guard of type `ty` at `ptr` got a new value.
    pub(super) fn note_guard_filled(&mut self, ptr: &str, ty: &LType, fctx: &mut FnCtx) {
        // Only a unique value moves out of a guard.
        let can_be_empty = guard_value_type(ty).cloned();
        if can_be_empty.is_some_and(|value| self.type_is_unique(&value)) {
            self.change_guard_flag(ptr, ty, "eq", GUARD_EMPTY, 1, fctx);
        }
    }

    /// The same for a guard that was just put together, perhaps with the right to
    /// unlock of an empty one.
    pub(super) fn filled_guard(&mut self, value: Value, fctx: &mut FnCtx) -> Value {
        if guard_value_type(&value.ty).is_none() {
            return value;
        }
        let slot = self.alloc_entry_slot(&value.ty, fctx);
        let llvm_ty = llvm_type(&value.ty);
        fctx.lines.push(format!(
            "  store {llvm_ty} {}, {llvm_ty}* {slot}",
            coerce_repr(&value, &value.ty)
        ));
        self.note_guard_filled(&slot, &value.ty, fctx);
        let filled = self.new_temp();
        fctx.lines
            .push(format!("  {filled} = load {llvm_ty}, {llvm_ty}* {slot}"));
        Value {
            ty: value.ty,
            repr: Some(filled),
        }
    }

    /// Sets the drop flag of the guard at `ptr` to `new` when `flag <cond> old`.
    fn change_guard_flag(
        &mut self,
        ptr: &str,
        ty: &LType,
        cond: &str,
        old: i64,
        new: i64,
        fctx: &mut FnCtx,
    ) {
        let LType::Struct(layout) = ty else {
            return;
        };
        let flag_index =
            drop_flag_index(&layout.fields[GUARD_KIND].ty).expect("a guard has a drop flag");
        let llvm_ty = llvm_type(ty);
        let [field, flag, changes, next] = [(); 4].map(|()| self.new_temp());
        fctx.lines.extend([
            format!(
                "  {field} = getelementptr inbounds {llvm_ty}, {llvm_ty}* {ptr}, i32 0, i32 {GUARD_KIND}, i32 {flag_index}"
            ),
            format!("  {flag} = load {DROP_FLAG_TYPE}, {DROP_FLAG_TYPE}* {field}"),
            format!("  {changes} = icmp {cond} {DROP_FLAG_TYPE} {flag}, {old}"),
            format!(
                "  {next} = select i1 {changes}, {DROP_FLAG_TYPE} {new}, {DROP_FLAG_TYPE} {flag}"
            ),
            format!("  store {DROP_FLAG_TYPE} {next}, {DROP_FLAG_TYPE}* {field}"),
        ]);
    }

    /// Counts a copy of the handle in `%v` or takes one away. An alias has no
    /// part in the count.
    pub(super) fn push_counted_handle(
        &mut self,
        kind: GlueKind,
        counted: CountedHandle,
        llvm_ty: &str,
        lines: &mut Vec<String>,
    ) {
        let handle = self.new_temp();
        lines.push(format!("  {handle} = extractvalue {llvm_ty} %v, 0"));
        let call = if kind == GlueKind::Release {
            self.declare_runtime("declare void @aic_rt_handle_release(i64, i64 (i64)*)");
            self.declare_runtime(&format!("declare i64 @{}(i64)", counted.end_fn));
            format!(
                "  call void @aic_rt_handle_release(i64 {handle}, i64 (i64)* @{})",
                counted.end_fn
            )
        } else {
            self.declare_runtime(&format!("declare void @{}(i64)", counted.retain_fn));
            format!("  call void @{}(i64 {handle})", counted.retain_fn)
        };
        self.push_if_owned(&handle, vec![call], lines);
    }
}
