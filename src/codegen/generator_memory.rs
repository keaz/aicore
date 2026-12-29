//! Reference counting in generated code (ADR 0001, `docs/adr/0001-memory-model.md`).
//!
//! `String` data, `Vec` buffers, closure environments and `dyn` boxes are
//! counted heap blocks. A value of a type that holds one of them (see
//! [`Generator::type_has_shared`]) is *shared*: copying it adds a reference,
//! and every reference is released exactly once.
//!
//! The rules the lowering follows:
//!
//! - `gen_expr` returns a value that stays valid until the innermost
//!   [`DropScope`] ends. It is either borrowed from a place (a local, a field
//!   of a live value) or an owned temporary that the scope releases.
//! - Whatever keeps a value (a local, a field of a new struct, a call
//!   argument, a result) takes it with [`Generator::own_value`]: a temporary of
//!   the innermost scope is handed over, any other value gets a new reference.
//! - Code that runs conditionally opens its own scope with
//!   [`Generator::open_region`]; [`Generator::close_region`] turns its result
//!   into an owned value that belongs to no scope yet.
//! - A function owns its parameters and releases them when it exits. C
//!   functions and runtime builtins borrow their arguments.
//!
//! A resource handle (a `Map`, a future, ...) and a value of a type with a
//! `Drop` impl are not counted: they are *unique*. They have one owner, and
//! releasing the owner closes the handle or runs `drop`. The same rules apply,
//! with two changes:
//!
//! - A copy is an *alias*. Its handle carries [`HANDLE_ALIAS_BIT`] (a future
//!   has no drop function, a `Drop` value a drop flag of zero), and releasing
//!   it closes nothing and runs no `drop`. So both happen exactly once, whoever
//!   holds copies of the value.
//! - Keeping a value takes it out of the place it was read from, when the
//!   ownership pass recorded that it moves there (`ir::Program::ownership`):
//!   the place is zeroed, and releasing a zeroed value does nothing. Where the
//!   pass recorded no move, the keeper gets an alias. The generator knows the
//!   place of every unique value (see [`ValuePlace`]).
//!
//! The last use of a shared value takes it out of its place in the same way
//! (ADR 0001, rule 4): the keeper gets the reference of the local instead of a
//! new one. `last_use.rs` finds the last uses. A closure or `dyn` value that may
//! run a `drop` method when it is released is left out, because `drop` has to
//! run at the end of the local's scope. For a directly stored closure,
//! [`Generator::take_closures_if_safe`] checks the concrete capture layout
//! when [`Generator::type_is_transferable`] cannot prove its end is invisible.
//!
//! In an `async` function temporaries live in the frame, because a register
//! does not survive a suspension. A frame slot is zero unless it owns a value,
//! and releasing a zeroed value does nothing, so dropping a suspended frame
//! can release all of them.

use super::generator_borrow::Alias;
use super::generator_box::is_box_type;
use super::generator_reference::LateBorrow;
use super::generator_refill::RefilledPlace;
use super::generator_shared_objects::{
    counted_handle, ends_as_a_whole, guard_value_type, is_guard_kind,
};
use super::*;
use crate::last_use::LastUse;
use crate::ownership::{category_of_name, MovedParts, ValueCategory};

/// A block with this label runs only while the runtime puts off releases.
pub(crate) const PUT_OFF_LABEL: &str = "drop_later";

/// The step of a [`ValuePlace`] from a `Box` to the value in it.
pub(super) const BOX_STEP: usize = usize::MAX;

/// The parameter that points to the caller's value in a `&mut self` method.
const BY_REF_RECEIVER: &str = "%arg0";

/// `AicRtElemOps` and `AicRtBoxOps` in the runtime.
pub(super) const ELEM_OPS_TYPE: &str =
    "{ void (i8*)*, void (i8*)*, void (i8*, i8*)*, void (i8*, i64)*, void (i8*)*, i64, i64 }";
const BOX_OPS_TYPE: &str = "{ void (i8*)*, void (i8*, i8*)*, void (i8*, i64)*, i64, i64, i64 }";
/// The values of `parts` in both (`AIC_RT_PART_MAP` and `AIC_RT_PART_DROP_FLAG`).
const PART_MAP: i64 = 1;
const PART_DROP_FLAG: i64 = 2;
/// Field of `{ i8* fn, i8* env }` that points to the code of a closure.
pub(super) const FN_VALUE_CODE_INDEX: usize = 0;
/// Field of `{ i8* fn, i8* env }` that points to the closure environment.
const FN_VALUE_ENV_INDEX: usize = 1;
/// Field of `{ i8* data, i8* vtable }` that points to the boxed value.
const DYN_VALUE_DATA_INDEX: usize = 0;
/// Field of `{ i8* data, i8* vtable }` that points to the methods.
pub(super) const DYN_VALUE_METHODS_INDEX: usize = 1;
/// Field of `{ i8* frame, i8* poll, i8* drop }` with the function that drops
/// the frame of a future.
const ASYNC_VALUE_DROP_INDEX: usize = 2;

/// The number of low bits of a `Vec`'s `cap` word that hold the capacity
/// (`AIC_RT_VEC_CAP_BITS` in the runtime). The others count the elements of the
/// buffer before the first one of the value.
pub(super) const VEC_CAPACITY_BITS: u32 = 40;

/// The bits of a `Vec`'s `cap` word that hold the capacity
/// (`AIC_RT_VEC_CAP_MASK` in the runtime).
pub(super) const VEC_CAPACITY_MASK: i64 = (1 << VEC_CAPACITY_BITS) - 1;

/// The largest number of elements a `Vec` value can skip
/// (`AIC_RT_VEC_MAX_OFFSET` in the runtime).
pub(super) const VEC_MAX_OFFSET: i64 = (1 << 22) - 1;

/// The bit that marks a handle as a second reference to a resource that
/// something else owns. The runtime never gives out an id with this bit, and
/// generated code removes it before it passes an id on.
const HANDLE_ALIAS_BIT: i64 = 1 << 62;

/// The LLVM type of the hidden last field of a type with a `Drop` impl, the
/// *drop flag*. It is zero when the value does not have to run `drop`: it moved
/// away, it is an alias, or `drop` runs now. It is [`DROP_FLAG_SET`] in a new
/// value. A copy for another thread shares the duty with the original: both get
/// the same larger number from the runtime, and the last one to go runs `drop`.
pub(super) const DROP_FLAG_TYPE: &str = "i64";
pub(super) const DROP_FLAG_SET: i64 = 1;

/// An owned temporary of a [`DropScope`].
#[derive(Debug, Clone)]
pub(super) struct TempSlot {
    pub(super) ty: LType,
    pub(super) repr: String,
    /// Pointer to the storage of the value, which it needs in an `async`
    /// function (a frame slot) and when parts of it can move out.
    pub(super) slot: Option<String>,
}

/// Where a value was read from, and what moves out of there when something
/// keeps the value.
#[derive(Debug, Clone)]
pub(super) struct ValuePlace {
    pub(super) root: Local,
    /// LLVM field indices from the root to the value, and [`BOX_STEP`]s.
    pub(super) path: Vec<usize>,
    /// The parts of the value that move, for a unique value; the empty path is
    /// the whole value.
    moved: MovedParts,
    /// The parts that get a second owner instead, see [`Ownership::shares`].
    shared: MovedParts,
    /// Set when this is the last use of the value.
    last_use: Option<LastUse>,
    /// Whether the last use of a part of the value may take that part.
    can_transfer: bool,
}

/// What `parts` of a value are in its field `step`.
fn parts_behind(parts: &MovedParts, step: Option<&String>) -> MovedParts {
    let behind = parts.iter().filter_map(|path| match path.split_first() {
        None => Some(Vec::new()),
        Some((first, rest)) => (Some(first) == step).then(|| rest.to_vec()),
    });
    behind.collect()
}

impl MemCtx {
    /// Records that `repr` was read from the part `path` of `root`, from which
    /// nobody takes it.
    pub(super) fn track_place(&mut self, repr: &str, root: Local, path: Vec<usize>) {
        self.track_place_with_moves(repr, root, path, MovedParts::new());
    }

    /// Like `track_place`, for a value whose parts `moved` move out.
    pub(super) fn track_place_with_moves(
        &mut self,
        repr: &str,
        root: Local,
        path: Vec<usize>,
        moved: MovedParts,
    ) {
        let place = ValuePlace {
            root,
            path,
            moved,
            shared: MovedParts::new(),
            last_use: None,
            can_transfer: false,
        };
        self.places.insert(repr.to_string(), place);
    }

    /// Whether whoever keeps `value` takes it out of its place, which the
    /// function owns, or copies it.
    pub(super) fn set_last_use(&mut self, value: &Value, takes: bool) {
        let place = value.repr.as_ref().and_then(|r| self.places.get_mut(r));
        if let Some(place) = place {
            place.last_use = takes.then_some(LastUse {
                after_operands: false,
                of_for_loop: false,
            });
            place.can_transfer = takes && !ends_as_a_whole(&value.ty);
        }
    }

    pub(super) fn add_alias(&mut self, slot: &str, alias: Alias) {
        if alias.belong_to_caller(self) {
            self.borrowed_slots.insert(slot.to_string());
        }
        self.aliases.insert(slot.to_string(), alias);
    }

    /// Records that the value behind the reference in `slot` is the caller's.
    pub(super) fn belong_to_caller(&mut self, slot: &str) {
        self.borrowed_slots.insert(slot.to_string());
    }

    /// Whether `ptr` is the slot of a parameter that belongs to the caller, or
    /// of a name that stands for a part of one.
    pub(super) fn is_borrowed_slot(&self, ptr: &str) -> bool {
        self.borrowed_slots.contains(ptr)
    }

    /// Whether the value at `ptr` is alive during the whole call.
    pub(super) fn belongs_to_caller(&self, ptr: &str) -> bool {
        ptr == BY_REF_RECEIVER || self.borrowed_slots.contains(ptr)
    }
}

impl ValuePlace {
    /// The whole value of the owner `root`.
    pub(super) fn of_owner(root: Local) -> Self {
        ValuePlace {
            root,
            path: Vec::new(),
            moved: MovedParts::new(),
            shared: MovedParts::new(),
            last_use: None,
            can_transfer: false,
        }
    }

    /// Whether a change of one place can change the other. A binding that
    /// stands for a part of a matched value can be anywhere.
    fn overlaps(&self, other: &ValuePlace) -> bool {
        if self.root.ptr != other.root.ptr {
            return self.root.indirect || other.root.indirect;
        }
        self.path.starts_with(&other.path) || other.path.starts_with(&self.path)
    }
}

/// Memory-management state of the function being generated.
#[derive(Debug, Clone, Default)]
pub(super) struct MemCtx {
    /// An operand evaluated later can assign to a local, so a value read from
    /// a local now needs a reference of its own.
    pub(super) operand_hazard: bool,
    /// The places of values, by register.
    pub(super) places: BTreeMap<String, ValuePlace>,
    /// The reads of maps whose value the current `let` can name.
    pub(super) named_reads: generator_borrow::NamedReads,
    /// Pointers to the locals whose whole value certainly moved away here, so
    /// that no code is needed to release them.
    pub(super) empty_slots: BTreeSet<String>,
    /// What the function does with its parameters.
    pub(super) param_modes: Vec<ParamMode>,
    /// The slots of the parameters that belong to the caller, and those of
    /// the pattern bindings that stand for a part of one. Nothing is released
    /// or taken through them.
    borrowed_slots: BTreeSet<String>,
    /// The slots of the references, and those of the pattern bindings that
    /// stand for a part of what is behind one. The ownership pass lets a value
    /// move out of there only when the statement fills the place again.
    pub(super) reference_slots: BTreeSet<String>,
    /// The arguments `&place` and `&mut place` with a place in a box or in a
    /// vector, by the register that gets the address right before the call, see
    /// `gen_argument`.
    pub(super) late_borrows: BTreeMap<String, LateBorrow>,
    /// The arguments, by register, whose call has to keep the values that it can change,
    /// see `keep_lent_values`.
    pub(super) overlaps: BTreeSet<String>,
    /// The slots with the indexes in places, by the node of the index, see
    /// `gen_place_indexes`.
    pub(super) place_indexes: BTreeMap<ir::NodeId, String>,
    /// The hidden locals with the indexes of the place that the current
    /// assignment fills, from left to right.
    pub(super) assigned_indexes: Vec<String>,
    /// The values that are still in that place, by register.
    pub(super) refilled: BTreeMap<String, RefilledPlace>,
    /// The registers of string literals, function names, closures that borrow
    /// their captures and local trait objects that borrow their receiver.
    /// Nobody counts these values.
    pub(super) literals: BTreeSet<String>,
    /// The names that borrow, by slot.
    pub(super) aliases: BTreeMap<String, Alias>,
    /// The owners of the values that stayed with them, by register, for values
    /// without a place of their own.
    pub(super) borrowed: BTreeMap<String, Vec<ValuePlace>>,
    /// The slots of the iterators that go through a `Vec` in its place.
    pub(super) vec_views: BTreeSet<String>,
    /// For a consuming view, the result of checking its owner's buffer once.
    pub(super) vec_drains: BTreeMap<String, String>,
    /// The length of the list literal whose first element comes next.
    pub(super) list_len: Option<usize>,
    /// The slots of the hidden owners of the values of `let (a, b) = value;`.
    pub(super) destructured: BTreeSet<String>,
    /// The places on the stack for the texts of numbers in f-strings. An f-string takes
    /// the next free ones and gives them back when its text is complete, so all f-strings
    /// of a function share as many as one of them needs.
    pub(super) number_rooms: Vec<String>,
    /// How many of `number_rooms` have a text that is still needed.
    pub(super) used_number_rooms: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum GlueKind {
    Retain,
    Release,
    /// A copy that owns the handles together with the value.
    Share,
    /// [`Self::Share`] for a value that can be an alias. Its owner has to be there.
    Keep,
    /// Prepares a value in its place for another thread.
    HandOver,
    /// Marks the `Vec` buffers that a heap block is about to refer to.
    Hold,
}

/// What the last reference to a counted block releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockContents {
    /// Bytes, which need nothing.
    Bytes,
    /// Values, with nobody to tell when it happens.
    Unordered,
    /// Values with `drop` methods or resources. The runtime has to see every
    /// reference that goes, because it keeps the order.
    Ordered,
}

/// How a value leaves its thread, as the runtime numbers it (`AIC_RT_SEND` and
/// `AIC_RT_SHARE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HandOver {
    /// One other thread gets the value.
    Send = 0,
    /// Several threads read it.
    Share = 1,
}

impl GlueKind {
    fn name(self) -> &'static str {
        match self {
            GlueKind::Retain => "retain",
            GlueKind::Release => "release",
            GlueKind::Share => "share",
            GlueKind::Keep => "keep",
            GlueKind::HandOver => "hand_over",
            GlueKind::Hold => "hold",
        }
    }
}

/// The size of a slot of LLVM type `llvm_ty`, as a constant expression.
pub(super) fn llvm_size_of(llvm_ty: &str) -> String {
    format!("ptrtoint ({llvm_ty}* getelementptr ({llvm_ty}, {llvm_ty}* null, i64 1) to i64)")
}

/// What [`Generator::type_contains`] looks for in a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Content {
    /// A resource handle, a future or a value with a drop flag.
    Unique,
    /// One of these, or a closure or `dyn` value that may hold one.
    PossiblyUnique,
    /// A value that closes a channel or a lock when it is the last one.
    Counted,
    /// A drop flag.
    DropFlag,
    /// A map, or a closure or `dyn` value that may hold one.
    PossiblyMap,
}

impl Content {
    fn is_directly(self, ty: &LType) -> bool {
        let unique =
            leaf_category(ty) == Some(ValueCategory::Unique) || drop_flag_index(ty).is_some();
        match self {
            Content::Unique => unique,
            Content::PossiblyUnique => unique || matches!(ty, LType::Fn(_) | LType::DynTrait(_)),
            Content::Counted => counted_handle(ty).is_some(),
            Content::DropFlag => drop_flag_index(ty).is_some(),
            Content::PossiblyMap => {
                is_map_handle(ty) || matches!(ty, LType::Fn(_) | LType::DynTrait(_))
            }
        }
    }
}

/// The ownership category of a type whose parts do not decide it, by the same
/// table as the ownership analysis. `None` for all other types.
fn leaf_category(ty: &LType) -> Option<ValueCategory> {
    match ty {
        LType::Async(_) => category_of_name("Async"),
        LType::String => category_of_name("String"),
        LType::Fn(_) => category_of_name("Fn"),
        LType::DynTrait(_) => category_of_name("dyn"),
        LType::Struct(_) if counted_handle(ty).is_some() => Some(ValueCategory::Data),
        LType::Struct(layout) => {
            // A struct of the program can have the name of a std handle.
            handle_leaf(ty)?;
            let base = base_type_name(&layout.repr);
            category_of_name(base.rsplit('.').next().unwrap_or(base))
        }
        _ => None,
    }
}

/// The field with the counted block of a type that is a reference to a single
/// one.
fn block_index(ty: &LType) -> Option<usize> {
    match ty {
        LType::String => Some(0),
        LType::Fn(_) => Some(FN_VALUE_ENV_INDEX),
        LType::DynTrait(_) => Some(DYN_VALUE_DATA_INDEX),
        LType::Struct(_) if is_box_type(ty) => Some(0),
        _ => None,
    }
}

/// Whether `ty` is the std `Vec[T]`.
pub(super) fn is_vec_type(ty: &LType) -> bool {
    let LType::Struct(layout) = ty else {
        return false;
    };
    let base = base_type_name(&layout.repr);
    base.rsplit('.').next() == Some("Vec")
        && layout.fields.len() == 3
        && layout
            .fields
            .iter()
            .zip(["ptr", "len", "cap"])
            .all(|(field, name)| field.name == name && field.ty == LType::Int)
}

/// The field with the handle and the runtime function that closes it, when `ty`
/// is one of the std resource handles.
pub(super) fn handle_leaf(ty: &LType) -> Option<(usize, &'static str)> {
    let LType::Struct(layout) = ty else {
        return None;
    };
    let action = resource_drop_action_for_type(ty)?;
    // A struct of the program can have the name of a std handle.
    let [field] = layout.fields.as_slice() else {
        return None;
    };
    (field.name == "handle" && field.ty == LType::Int)
        .then(|| (0, resource_drop_runtime_fn(action)))
}

/// The field with a handle that can have the alias bit.
pub(super) fn handle_index(ty: &LType) -> Option<usize> {
    match handle_leaf(ty) {
        Some((index, _)) => Some(index),
        None => counted_handle(ty).map(|_| 0),
    }
}

/// Another thread can only get a map after a call of `aic_rt_map_expose`.
fn is_map_handle(ty: &LType) -> bool {
    handle_leaf(ty).is_some_and(|(_, close_fn)| close_fn == "aic_rt_map_close")
}

impl<'a> Generator<'a> {
    /// Whether a value of `ty` holds a drop flag, its own or that of a part it
    /// stores directly.
    pub(super) fn type_has_drop_flag(&self, ty: &LType) -> bool {
        match ty {
            LType::Struct(layout) => {
                layout.drop_flag
                    || layout
                        .fields
                        .iter()
                        .any(|field| self.type_has_drop_flag(&field.ty))
            }
            LType::Enum(layout) => {
                layout.drop_flag
                    || layout
                        .variants
                        .iter()
                        .filter_map(|variant| variant.payload.as_ref())
                        .any(|payload| self.type_has_drop_flag(payload))
            }
            _ => false,
        }
    }

    /// Whether copies of `ty` are tracked: the value holds a counted heap
    /// block, a resource handle or a drop flag, and has to be released.
    pub(super) fn type_has_shared(&self, ty: &LType) -> bool {
        if leaf_category(ty).is_some_and(|category| category != ValueCategory::Plain) {
            return true;
        }
        match ty {
            LType::Struct(layout) => {
                layout.drop_flag
                    || is_vec_type(ty)
                    || is_box_type(ty)
                    || layout
                        .fields
                        .iter()
                        .any(|field| self.type_has_shared(&field.ty))
            }
            LType::Enum(layout) => {
                layout.drop_flag
                    || layout
                        .variants
                        .iter()
                        .filter_map(|variant| variant.payload.as_ref())
                        .any(|payload| self.type_has_shared(payload))
            }
            _ => false,
        }
    }

    /// Whether a value of `ty` has a single owner (ADR 0002): it holds a
    /// resource handle, a future or a value of a type with a `Drop` impl.
    pub(super) fn type_is_unique(&mut self, ty: &LType) -> bool {
        self.type_contains(ty, Content::Unique, &mut BTreeSet::new())
    }

    /// Whether a value of `ty` has a type with a `Drop` impl or holds one, also
    /// in its boxes.
    pub(super) fn type_can_run_drop(&mut self, ty: &LType) -> bool {
        self.type_contains(ty, Content::DropFlag, &mut BTreeSet::new())
    }

    /// Whether the last use of a value of `ty` may hand it over: releasing it
    /// runs no `drop` method and closes no handle, so that nobody can tell when
    /// it is released. A closure or a `dyn` value can hold anything. One that a
    /// `for` loop steps through goes from one hidden local to the next, and is
    /// released when the loop ends either way.
    ///
    /// A sender, receiver or lock goes with the value too: a channel closes when
    /// the thread that got the last sender is done with it, and an element that
    /// leaves a `Vec` is not kept by the old `Vec`. The program can see that, so
    /// it is the same in the build that counts every copy.
    pub(super) fn type_is_transferable(&mut self, ty: &LType, of_for_loop: bool) -> bool {
        if self.program.ownership.counts_every_copy && !self.type_is_counted(ty) {
            return false;
        }
        let visible = if of_for_loop {
            Content::Unique
        } else {
            Content::PossiblyUnique
        };
        !self.type_contains(ty, visible, &mut BTreeSet::new())
    }

    /// A signature cannot prove when a closure may end. Look through
    /// directly stored records, stopping at anything whose active value or
    /// ownership would need a second traversal. Each path names an environment.
    fn closure_environments(
        &mut self,
        ty: &LType,
        place: &ValuePlace,
        fctx: &FnCtx,
    ) -> Option<Vec<Vec<usize>>> {
        if self.program.ownership.counts_every_copy
            || place.root.indirect
            || place.root.ptr == BY_REF_RECEIVER
            || place.path.contains(&BOX_STEP)
            || fctx.mem.aliases.contains_key(&place.root.ptr)
            || fctx.mem.borrowed_slots.contains(&place.root.ptr)
            || fctx.mem.reference_slots.contains(&place.root.ptr)
            || self.type_is_counted(ty)
        {
            return None;
        }
        let mut paths = Vec::new();
        self.collect_environments(ty, &mut Vec::new(), &mut paths)?;
        (!paths.is_empty()).then_some(paths)
    }

    fn collect_environments(
        &mut self,
        ty: &LType,
        path: &mut Vec<usize>,
        paths: &mut Vec<Vec<usize>>,
    ) -> Option<()> {
        match ty {
            LType::Fn(_) => {
                path.push(FN_VALUE_ENV_INDEX);
                paths.push(path.clone());
                path.pop();
            }
            LType::Ref { .. } | LType::DynTrait(_) => return None,
            LType::Struct(layout) if !is_box_type(ty) && !is_vec_type(ty) => {
                if layout.drop_flag || handle_leaf(ty).is_some() {
                    return None;
                }
                for (i, field) in layout.fields.iter().enumerate() {
                    path.push(i);
                    self.collect_environments(&field.ty, path, paths)?;
                    path.pop();
                }
            }
            // This also rejects any function hidden in a variant, Box or Vec.
            _ if self.type_may_be_unique(ty) => return None,
            _ => {}
        }
        Some(())
    }

    /// Load the slot once. The references that pass the check must be the
    /// references that leave it. No user code runs between the two steps.
    fn take_closures_if_safe(
        &mut self,
        place: &ValuePlace,
        ty: &LType,
        paths: Vec<Vec<usize>>,
        fctx: &mut FnCtx,
    ) -> Value {
        let ptr = self.place_ptr(place, fctx);
        let llvm_ty = llvm_type(ty);
        let key = format!("take closures {ty:?}");
        let take = if let Some(name) = self.memory_ops_globals.get(&key) {
            name.clone()
        } else {
            self.define_closure_can_end();
            let name = format!("aic_mem_closure_take_{}", self.memory_ops_globals.len());
            self.memory_ops_globals.insert(key, name.clone());
            // Keep small checks next to the caller's stores so LLVM can
            // remove redundant loads. Avoid expanding wide records at every use.
            let inline = if paths.len() <= 4 {
                "alwaysinline "
            } else {
                ""
            };
            let mut lines = vec![
                format!("define internal {llvm_ty} @{name}({llvm_ty}* %slot) {inline}{{"),
                "entry:".to_string(),
                format!("  %v = load {llvm_ty}, {llvm_ty}* %slot"),
            ];
            debug_assert!(!paths.is_empty());
            let mut can_take = "%safe0".to_string();
            for (i, path) in paths.into_iter().enumerate() {
                // Only the first use of this layout needs the LLVM indices.
                let path = path
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                lines.extend([
                    format!("  %env{i} = extractvalue {llvm_ty} %v, {path}"),
                    format!("  %safe{i} = call i1 @aic_mem_closure_can_end(i8* %env{i})"),
                ]);
                if i != 0 {
                    lines.push(format!("  %all{i} = and i1 {can_take}, %safe{i}"));
                    can_take = format!("%all{i}");
                }
            }
            self.finish_take(ty, &can_take, lines);
            name
        };
        let taken = self.new_temp();
        fctx.lines.push(format!(
            "  {taken} = call {llvm_ty} @{take}({llvm_ty}* {ptr})"
        ));
        Value {
            ty: ty.clone(),
            repr: Some(taken),
        }
    }

    fn define_closure_can_end(&mut self) {
        // The second word of a block header points to AicRtBoxOps. Its
        // immutable final field records release_order_is_visible for the
        // concrete captures. A borrowed block has a null operations pointer.
        if self.null_checked_fns.insert("aic_mem_closure_can_end") {
            self.deferred_fn_defs.push(vec![
                "define internal i1 @aic_mem_closure_can_end(i8* %env) {".into(),
                "entry:".into(),
                "  %empty = icmp eq i8* %env, null".into(),
                "  br i1 %empty, label %yes, label %block".into(),
                "yes:".into(),
                "  ret i1 true".into(),
                "block:".into(),
                "  %meta = getelementptr inbounds i8, i8* %env, i64 -8".into(),
                format!("  %ptr = bitcast i8* %meta to {BOX_OPS_TYPE}**"),
                format!("  %ops = load {BOX_OPS_TYPE}*, {BOX_OPS_TYPE}** %ptr"),
                format!("  %unknown = icmp eq {BOX_OPS_TYPE}* %ops, null"),
                "  br i1 %unknown, label %no, label %known".into(),
                "no:".into(),
                "  ret i1 false".into(),
                "known:".into(),
                format!("  %flag = getelementptr inbounds {BOX_OPS_TYPE}, {BOX_OPS_TYPE}* %ops, i32 0, i32 4"),
                "  %ordered = load i64, i64* %flag".into(),
                "  %safe = icmp eq i64 %ordered, 0".into(),
                "  ret i1 %safe".into(),
                "}".into(),
            ]);
        }
    }

    /// Whether `ty` or a type inside it is `content`. `seen` has the `Vec` and
    /// `Box` types of this search. The answer for one of them is kept, because
    /// finding the type in it means parsing the type's text.
    fn type_contains(&mut self, ty: &LType, content: Content, seen: &mut BTreeSet<String>) -> bool {
        if content.is_directly(ty) {
            return true;
        }
        match ty {
            LType::Struct(layout) if is_vec_type(ty) || is_box_type(ty) => {
                let module = self.current_type_module().map(str::to_string);
                let key = (content, module, layout.repr.clone());
                if let Some(known) = self.vec_contents.get(&key) {
                    return *known;
                }
                if !seen.insert(layout.repr.clone()) {
                    return false;
                }
                let outermost = seen.len() == 1;
                let found = self
                    .vec_element_type(&layout.repr, no_span())
                    .is_some_and(|elem| self.type_contains(&elem, content, seen));
                // Inside another one, the search may have skipped a type.
                if outermost {
                    self.vec_contents.insert(key, found);
                    seen.clear();
                }
                found
            }
            LType::Struct(layout) => layout
                .fields
                .iter()
                .any(|field| self.type_contains(&field.ty, content, seen)),
            LType::Enum(layout) => layout
                .variants
                .iter()
                .filter_map(|variant| variant.payload.as_ref())
                .any(|payload| self.type_contains(payload, content, seen)),
            _ => false,
        }
    }

    /// Whether a value of `ty` can hold a `Vec` with elements of type `elem`.
    /// A closure or a `dyn` value can hold anything. `seen` has the `Vec` and
    /// `Box` types of this search.
    fn can_hold_vec_of(&mut self, elem: &LType, ty: &LType, seen: &mut Vec<LType>) -> bool {
        match ty {
            LType::Fn(_) | LType::DynTrait(_) => true,
            LType::Struct(layout) if is_vec_type(ty) || is_box_type(ty) => {
                if seen.contains(ty) {
                    return false;
                }
                seen.push(ty.clone());
                let contents = self.vec_element_type(&layout.repr, no_span());
                contents.is_none_or(|contents| {
                    (is_vec_type(ty) && contents == *elem)
                        || self.can_hold_vec_of(elem, &contents, seen)
                })
            }
            LType::Struct(layout) => {
                let mut fields = layout.fields.iter();
                fields.any(|field| self.can_hold_vec_of(elem, &field.ty, seen))
            }
            LType::Enum(layout) => {
                let payloads = layout.variants.iter();
                let mut payloads = payloads.filter_map(|variant| variant.payload.as_ref());
                payloads.any(|payload| self.can_hold_vec_of(elem, payload, seen))
            }
            _ => false,
        }
    }

    /// Whether a copy of a value of `ty` differs from the value itself: it
    /// stores a handle or a drop flag directly, not only behind a counted block.
    fn type_has_alias(&mut self, ty: &LType) -> bool {
        match ty {
            LType::Async(_) => true,
            LType::Struct(_) if is_vec_type(ty) || is_box_type(ty) => false,
            LType::Struct(layout) => {
                handle_leaf(ty).is_some()
                    || layout.drop_flag
                    || layout
                        .fields
                        .iter()
                        .any(|field| self.type_has_alias(&field.ty))
            }
            LType::Enum(layout) => {
                layout.drop_flag
                    || layout
                        .variants
                        .iter()
                        .filter_map(|variant| variant.payload.as_ref())
                        .any(|payload| self.type_has_alias(payload))
            }
            _ => false,
        }
    }

    /// Gives the type a drop flag when it has a `Drop` impl, or stands for the
    /// right to unlock of a guard.
    pub(super) fn with_drop_flag(&mut self, mut ty: LType) -> LType {
        // The id of a handle already says whether a value owns it.
        let has_drop = self.has_drop_impl(&ty) || is_guard_kind(&ty);
        if !has_drop || handle_leaf(&ty).is_some() {
            return ty;
        }
        match &mut ty {
            LType::Struct(layout) => {
                let layout = Rc::make_mut(layout);
                layout.drop_flag = true;
                layout.llvm = Default::default();
            }
            LType::Enum(layout) => {
                let layout = Rc::make_mut(layout);
                layout.drop_flag = true;
                layout.llvm = Default::default();
            }
            _ => {}
        }
        ty
    }

    pub(super) fn vec_element_type(
        &mut self,
        vec_repr: &str,
        span: crate::span::Span,
    ) -> Option<LType> {
        let elem = extract_generic_args(vec_repr)?.first()?.clone();
        self.parse_type_repr(&elem, span)
    }

    pub(super) fn declare_runtime(&mut self, decl: &str) {
        if !self.extern_decls.contains(decl) {
            self.extern_decls.insert(decl.to_string());
        }
    }

    /// A copy of `value` with a reference of its own to every counted block.
    /// Its handles are aliases: the value stays their owner.
    pub(super) fn emit_retain(&mut self, value: &Value, fctx: &mut FnCtx) -> Value {
        let Some(repr) = &value.repr else {
            return value.clone();
        };
        if !self.type_has_shared(&value.ty) {
            return value.clone();
        }
        let mut lines = Vec::new();
        let copy = self.push_retain(&value.ty, repr, &mut lines);
        fctx.lines.extend(lines);
        Value {
            ty: value.ty.clone(),
            repr: Some(copy),
        }
    }

    /// Drops the references `value` holds and closes the handles it owns.
    pub(super) fn emit_release(&mut self, value: &Value, fctx: &mut FnCtx) {
        let Some(repr) = &value.repr else {
            return;
        };
        if self.type_has_shared(&value.ty) {
            let mut lines = Vec::new();
            self.push_release(&value.ty, repr, &mut lines);
            fctx.lines.extend(lines);
        }
    }

    /// Emits the retain of `repr` and returns the copy, inline for a single
    /// block and through the type's glue function otherwise.
    pub(super) fn push_retain(
        &mut self,
        ty: &LType,
        repr: &str,
        lines: &mut Vec<String>,
    ) -> String {
        if !self.type_has_shared(ty) {
            return repr.to_string();
        }
        if let Some(block) = self.push_block_pointer(ty, repr, lines) {
            self.push_block_count_change(GlueKind::Retain, &block, BlockContents::Bytes, lines);
            return repr.to_string();
        }
        let llvm_ty = llvm_type(ty);
        let glue = self.memory_glue(GlueKind::Retain, ty);
        if self.type_has_alias(ty) {
            let copy = self.new_temp();
            lines.push(format!(
                "  {copy} = call {llvm_ty} @{glue}({llvm_ty} {repr})"
            ));
            return copy;
        }
        lines.push(format!("  call void @{glue}({llvm_ty} {repr})"));
        repr.to_string()
    }

    pub(super) fn push_release(&mut self, ty: &LType, repr: &str, lines: &mut Vec<String>) {
        if let Some(block) = self.push_block_pointer(ty, repr, lines) {
            let contents = if matches!(ty, LType::String) {
                BlockContents::Bytes
            } else if self.type_may_be_unique(ty) {
                BlockContents::Ordered
            } else {
                BlockContents::Unordered
            };
            self.push_block_count_change(GlueKind::Release, &block, contents, lines);
            return;
        }
        let glue = self.memory_glue(GlueKind::Release, ty);
        lines.push(format!("  call void @{glue}({} {repr})", llvm_type(ty)));
    }

    /// The counted block of a type that is a reference to a single one.
    fn push_block_pointer(
        &mut self,
        ty: &LType,
        repr: &str,
        lines: &mut Vec<String>,
    ) -> Option<String> {
        let index = block_index(ty)?;
        let field = self.new_temp();
        lines.push(format!(
            "  {field} = extractvalue {} {repr}, {index}",
            llvm_type(ty)
        ));
        if !is_box_type(ty) {
            return Some(field);
        }
        let ptr = self.new_temp();
        lines.push(format!("  {ptr} = inttoptr i64 {field} to i8*"));
        Some(ptr)
    }

    /// Drops one of several references to the block `ptr`.
    pub(super) fn push_shared_release(&mut self, ptr: &str, lines: &mut Vec<String>) {
        self.push_block_count_change(GlueKind::Release, ptr, BlockContents::Unordered, lines);
    }

    fn push_block_count_change(
        &mut self,
        kind: GlueKind,
        ptr: &str,
        contents: BlockContents,
        lines: &mut Vec<String>,
    ) {
        let (name, decl, call) = match (kind, contents) {
            (GlueKind::Retain, _) => (
                "aic_mem_retain",
                "declare void @aic_rt_retain(i8*)",
                "call void @aic_rt_retain(i8* %ptr)",
            ),
            (_, BlockContents::Ordered) => (
                "aic_mem_release_ordered",
                "declare void @aic_rt_box_release(i8*)",
                "call void @aic_rt_box_release(i8* %ptr)",
            ),
            // What is in the block has no `drop` method, so nothing can panic.
            (_, BlockContents::Unordered) => (
                "aic_mem_release_box",
                "declare void @aic_rt_box_release(i8*)",
                "call void @aic_rt_box_release(i8* %ptr) nounwind",
            ),
            (_, BlockContents::Bytes) => (
                "aic_mem_release",
                "declare void @aic_rt_release(i8*, void (i8*)*)",
                "call void @aic_rt_release(i8* %ptr, void (i8*)* null)",
            ),
        };
        if self.null_checked_fns.insert(name) {
            self.declare_runtime(decl);
            let mut body = vec![
                format!("define internal void @{name}(i8* %ptr) {{"),
                "entry:".to_string(),
            ];
            if contents == BlockContents::Ordered {
                push_unless_null("%ptr", call, &mut body);
            } else {
                self.push_inline_count(kind, call, &mut body);
            }
            body.extend(["  ret void".to_string(), "}".to_string()]);
            self.deferred_fn_defs.push(body);
        }
        lines.push(format!("  call void @{name}(i8* {ptr})"));
    }

    pub(super) fn define_inline_counts(&mut self) {
        if self.null_checked_fns.insert("inline_counts") {
            self.globals.push(INLINE_COUNTS.to_string());
        }
    }

    /// Changes the count of the block at `%ptr` without a call, so that LLVM
    /// can remove a copy whose end it sees. The runtime does the rest: the end
    /// of the last reference, the blocks that several threads can see, and
    /// every change when it checks memory use.
    fn push_inline_count(&mut self, kind: GlueKind, call: &str, lines: &mut Vec<String>) {
        self.define_inline_counts();
        let (is_last, step) = match kind {
            GlueKind::Retain => ("false", 1),
            _ => ("%is_one", -1),
        };
        // Another thread can change a shared count, so the load is atomic. The
        // order `unordered` still lets LLVM remove pairs of changes.
        lines.extend(
            [
                "  %is_null = icmp eq i8* %ptr, null",
                "  br i1 %is_null, label %return, label %block",
                "block:",
                "  %inline = load i1, i1* @aic_mem_inline_counts",
                "  br i1 %inline, label %read, label %call",
                "read:",
                "  %header = getelementptr inbounds i8, i8* %ptr, i64 -16",
                "  %slot = bitcast i8* %header to i64*",
                "  %count = load atomic i64, i64* %slot unordered, align 8",
                "  %is_one = icmp eq i64 %count, 1",
                &format!("  br i1 {is_last}, label %call, label %other"),
                "other:",
                "  %is_plain = icmp sgt i64 %count, 0",
                "  br i1 %is_plain, label %change, label %special",
                "change:",
                &format!("  %next = add i64 %count, {step}"),
                "  store atomic i64 %next, i64* %slot unordered, align 8",
                "  br label %return",
                // The count of static data never changes.
                "special:",
                "  %is_static = icmp eq i64 %count, -1",
                "  br i1 %is_static, label %return, label %call",
                "call:",
                &format!("  {call}"),
                "  br label %return",
                "return:",
            ]
            .map(str::to_string),
        );
    }

    /// The function that does `kind` for a value of `ty`, generated on first
    /// use.
    pub(super) fn memory_glue(&mut self, kind: GlueKind, ty: &LType) -> String {
        let key = (kind, format!("{ty:?}"));
        if let Some(name) = self.memory_glue_fns.get(&key) {
            return name.clone();
        }
        let name = format!("aic_mem_{}_{}", kind.name(), self.memory_glue_fns.len());
        self.memory_glue_fns.insert(key, name.clone());
        let lines = match kind {
            GlueKind::Retain => self.retain_glue_body(ty, &name),
            GlueKind::Release => self.release_glue_body(ty, &name),
            GlueKind::Share | GlueKind::Keep => self.share_glue_body(kind, ty, &name),
            GlueKind::HandOver => self.hand_over_glue_body(ty, &name),
            GlueKind::Hold => self.hold_glue_body(ty, &name),
        };
        self.deferred_fn_defs.push(lines);
        name
    }

    /// `define T @retain(T %v)` returns the copy when it differs from the
    /// value (see `type_has_alias`); `define void @retain(T %v)` otherwise.
    fn retain_glue_body(&mut self, ty: &LType, name: &str) -> Vec<String> {
        let llvm_ty = llvm_type(ty);
        let has_alias = self.type_has_alias(ty);
        let ret_ty = if has_alias { llvm_ty.as_str() } else { "void" };
        let ret = |copy: &str| {
            if has_alias {
                format!("  ret {llvm_ty} {copy}")
            } else {
                "  ret void".to_string()
            }
        };
        let mut lines = vec![
            format!("define internal {ret_ty} @{name}({llvm_ty} %v) {{"),
            "entry:".to_string(),
        ];
        let mut current = "%v".to_string();
        if let Some(flag_index) = drop_flag_index(ty) {
            // Only the owner runs `drop`.
            current = self.push_drop_flag(&llvm_ty, "%v", 0, flag_index, &mut lines);
        }
        match ty {
            LType::Async(_) => {
                let next = self.new_temp();
                lines.push(format!(
                    "  {next} = insertvalue {llvm_ty} %v, i8* null, {ASYNC_VALUE_DROP_INDEX}"
                ));
                current = next;
            }
            LType::Struct(_) if is_vec_type(ty) => {
                self.push_vec_count_glue(GlueKind::Retain, ty, &mut lines);
            }
            LType::Struct(_) if counted_handle(ty).is_some() => {
                let counted = counted_handle(ty).expect("a counted type");
                self.push_counted_handle(GlueKind::Retain, counted, &llvm_ty, &mut lines);
            }
            LType::Struct(_) if handle_leaf(ty).is_some() => {
                let (index, _) = handle_leaf(ty).expect("a handle type");
                let handle = self.new_temp();
                lines.push(format!("  {handle} = extractvalue {llvm_ty} %v, {index}"));
                let alias = self.push_handle_alias(&handle, &mut lines);
                let next = self.new_temp();
                lines.push(format!(
                    "  {next} = insertvalue {llvm_ty} %v, i64 {alias}, {index}"
                ));
                current = next;
            }
            LType::Struct(layout) => {
                for (index, field) in layout.fields.iter().enumerate() {
                    current =
                        self.push_part_retain(&llvm_ty, &field.ty, index, current, &mut lines);
                }
            }
            LType::Enum(layout) => {
                let shared = self.shared_payloads(layout);
                self.push_owned_payload(&llvm_ty, &shared, &mut lines);
                for (index, payload) in &shared {
                    lines.push(format!("variant_{index}:"));
                    let copy = self.push_part_retain(
                        &llvm_ty,
                        payload,
                        index + 1,
                        current.clone(),
                        &mut lines,
                    );
                    lines.push(ret(&copy));
                }
                lines.push("done:".to_string());
            }
            _ => {}
        }
        lines.push(ret(&current));
        lines.push("}".to_string());
        lines
    }

    /// Retains the part of `%v` at `index` and puts the copy into `current`.
    fn push_part_retain(
        &mut self,
        llvm_ty: &str,
        part_ty: &LType,
        index: usize,
        current: String,
        lines: &mut Vec<String>,
    ) -> String {
        if !self.type_has_shared(part_ty) {
            return current;
        }
        let part = self.new_temp();
        lines.push(format!("  {part} = extractvalue {llvm_ty} %v, {index}"));
        let copy = self.push_retain(part_ty, &part, lines);
        if copy == part {
            return current;
        }
        let next = self.new_temp();
        lines.push(format!(
            "  {next} = insertvalue {llvm_ty} {current}, {} {copy}, {index}",
            llvm_type(part_ty)
        ));
        next
    }

    /// `define void @release(T %v)`: a `Drop` value first runs its `drop`, and
    /// the parts follow in the order of their declaration.
    fn release_glue_body(&mut self, ty: &LType, name: &str) -> Vec<String> {
        let llvm_ty = llvm_type(ty);
        let mut lines = vec![
            format!("define internal void @{name}({llvm_ty} %v) {{"),
            "entry:".to_string(),
        ];
        if let Some(flag_index) = drop_flag_index(ty) {
            self.push_owner_drop(ty, &llvm_ty, flag_index, &mut lines);
        }
        match ty {
            _ if block_index(ty).is_some() => self.push_release(ty, "%v", &mut lines),
            LType::Async(_) => {
                self.declare_runtime("declare void @aic_rt_async_drop(i8*, i8*)");
                let frame = self.new_temp();
                let drop_fn = self.new_temp();
                lines.push(format!("  {frame} = extractvalue {llvm_ty} %v, 0"));
                lines.push(format!(
                    "  {drop_fn} = extractvalue {llvm_ty} %v, {ASYNC_VALUE_DROP_INDEX}"
                ));
                lines.push(format!(
                    "  call void @aic_rt_async_drop(i8* {frame}, i8* {drop_fn})"
                ));
            }
            LType::Struct(_) if is_vec_type(ty) => {
                self.push_vec_count_glue(GlueKind::Release, ty, &mut lines);
            }
            LType::Struct(_) if counted_handle(ty).is_some() => {
                let counted = counted_handle(ty).expect("a counted type");
                self.push_counted_handle(GlueKind::Release, counted, &llvm_ty, &mut lines);
            }
            LType::Struct(_) if guard_value_type(ty).is_some() => {
                self.push_guard_end(ty, &mut lines);
            }
            LType::Struct(_) if handle_leaf(ty).is_some() => {
                let (index, close_fn) = handle_leaf(ty).expect("a handle type");
                let handle = self.new_temp();
                lines.push(format!("  {handle} = extractvalue {llvm_ty} %v, {index}"));
                let mut body = Vec::new();
                match self.drop_impl_method_for_type(ty) {
                    Some(method) => {
                        self.push_deferral(ty, "%v", &mut body);
                        self.push_handle_drop(
                            &llvm_ty, index, &handle, &method, close_fn, &mut body,
                        );
                    }
                    None => {
                        self.declare_runtime(
                            "declare void @aic_rt_handle_release(i64, i64 (i64)*)",
                        );
                        body.push(format!(
                            "  call void @aic_rt_handle_release(i64 {handle}, i64 (i64)* @{close_fn})"
                        ));
                    }
                }
                self.push_if_owned(&handle, body, &mut lines);
            }
            LType::Struct(layout) => {
                let mut parts = Vec::new();
                for (index, field) in layout.fields.iter().enumerate() {
                    if self.type_has_shared(&field.ty) {
                        let part = self.new_temp();
                        lines.push(format!("  {part} = extractvalue {llvm_ty} %v, {index}"));
                        parts.push((&field.ty, part));
                    }
                }
                // A panic in the `drop` of one part does not keep the others.
                for (part_ty, part) in parts.iter().skip(1).rev() {
                    self.push_owned_value(part_ty, part, &mut lines);
                }
                for (index, (part_ty, part)) in parts.iter().enumerate() {
                    if index > 0 {
                        lines.push(unwind::disown(part));
                    }
                    self.push_release(part_ty, part, &mut lines);
                }
            }
            LType::Enum(layout) => {
                let shared = self.shared_payloads(layout);
                self.push_owned_payload(&llvm_ty, &shared, &mut lines);
                for (index, payload) in &shared {
                    lines.push(format!("variant_{index}:"));
                    let part = self.new_temp();
                    lines.push(format!(
                        "  {part} = extractvalue {llvm_ty} %v, {}",
                        index + 1
                    ));
                    self.push_release(payload, &part, &mut lines);
                    lines.push("  br label %done".to_string());
                }
                lines.push("done:".to_string());
            }
            _ => {}
        }
        lines.push("  ret void".to_string());
        lines.push("}".to_string());
        lines
    }

    /// Whether a value of `ty` has a direct reference, not only one behind
    /// another block, to a `Vec` buffer whose elements can lead back to it.
    pub(super) fn type_has_self_holder(&mut self, ty: &LType) -> bool {
        match ty {
            LType::Struct(layout) if is_vec_type(ty) => {
                let elem = self.vec_element_type(&layout.repr, no_span());
                elem.is_some_and(|elem| self.can_hold_vec_of(&elem, &elem, &mut Vec::new()))
            }
            LType::Struct(_) if is_box_type(ty) => false,
            LType::Struct(layout) => {
                let mut fields = layout.fields.iter();
                fields.any(|field| self.type_has_self_holder(&field.ty))
            }
            LType::Enum(layout) => {
                let mut variants = layout.variants.iter();
                variants.any(|variant| {
                    let payload = variant.payload.as_ref();
                    payload.is_some_and(|payload| self.type_has_self_holder(payload))
                })
            }
            _ => false,
        }
    }

    /// Marks the buffers in `value`, which goes into a heap block. The runtime
    /// then never appends in place to one of them while it is shared: the new
    /// element could lead back to the buffer, which would keep itself alive.
    pub(super) fn emit_hold(&mut self, value: &Value, fctx: &mut FnCtx) {
        let Some(repr) = &value.repr else {
            return;
        };
        let mut lines = Vec::new();
        self.push_hold(&value.ty, repr, &mut lines);
        fctx.lines.extend(lines);
    }

    pub(super) fn push_hold(&mut self, ty: &LType, repr: &str, lines: &mut Vec<String>) {
        if self.type_has_self_holder(ty) {
            let glue = self.memory_glue(GlueKind::Hold, ty);
            lines.push(format!("  call void @{glue}({} {repr})", llvm_type(ty)));
        }
    }

    /// `define void @hold(T %v)`, see `emit_hold`.
    fn hold_glue_body(&mut self, ty: &LType, name: &str) -> Vec<String> {
        let llvm_ty = llvm_type(ty);
        let mut lines = vec![
            format!("define internal void @{name}({llvm_ty} %v) {{"),
            "entry:".to_string(),
        ];
        match ty {
            LType::Struct(_) if is_vec_type(ty) => {
                self.push_vec_count_glue(GlueKind::Hold, ty, &mut lines);
            }
            LType::Struct(layout) => {
                for (index, field) in layout.fields.iter().enumerate() {
                    if self.type_has_self_holder(&field.ty) {
                        let part = self.new_temp();
                        lines.push(format!("  {part} = extractvalue {llvm_ty} %v, {index}"));
                        self.push_hold(&field.ty, &part, &mut lines);
                    }
                }
            }
            LType::Enum(layout) => {
                let mut holders = self.shared_payloads(layout);
                holders.retain(|(_, payload)| self.type_has_self_holder(payload));
                self.push_owned_payload(&llvm_ty, &holders, &mut lines);
                for (index, payload) in &holders {
                    let part = self.new_temp();
                    lines.push(format!("variant_{index}:"));
                    let slot = index + 1;
                    lines.push(format!("  {part} = extractvalue {llvm_ty} %v, {slot}"));
                    self.push_hold(payload, &part, &mut lines);
                    lines.push("  br label %done".to_string());
                }
                lines.push("done:".to_string());
            }
            _ => {}
        }
        lines.push("  ret void".to_string());
        lines.push("}".to_string());
        lines
    }

    /// The end of an owned handle whose type has a user `drop`: the last owner
    /// runs it, with an alias, and then closes what `drop` left open.
    fn push_handle_drop(
        &mut self,
        llvm_ty: &str,
        index: usize,
        handle: &str,
        method: &str,
        close_fn: &str,
        lines: &mut Vec<String>,
    ) {
        self.declare_runtime("declare i64 @aic_rt_handle_owner_ends(i64, i64 (i64)*)");
        self.declare_runtime("declare void @aic_rt_handle_end(i64, i64 (i64)*)");
        let is_last = self.new_temp();
        let last = self.new_temp();
        let last_label = self.new_label("handle_last");
        let kept_label = self.new_label("handle_kept");
        lines.push(format!(
            "  {is_last} = call i64 @aic_rt_handle_owner_ends(i64 {handle}, i64 (i64)* @{close_fn})"
        ));
        lines.push(format!("  {last} = icmp ne i64 {is_last}, 0"));
        lines.push(format!(
            "  br i1 {last}, label %{last_label}, label %{kept_label}"
        ));
        lines.push(format!("{last_label}:"));
        let alias = self.push_handle_alias(handle, lines);
        let value = self.new_temp();
        lines.push(format!(
            "  {value} = insertvalue {llvm_ty} %v, i64 {alias}, {index}"
        ));
        lines.push(unwind::own_call(
            handle,
            "aic_rt_handle_end",
            &format!("i64 {handle}, i64 (i64)* @{close_fn}"),
        ));
        self.push_drop_call(method, llvm_ty, &value, None, lines);
        lines.push(unwind::disown(handle));
        lines.push(format!("  call i64 @{close_fn}(i64 {handle})"));
        lines.push(format!("  br label %{kept_label}"));
        lines.push(format!("{kept_label}:"));
    }

    /// Runs `body` only for a valid handle without the alias bit.
    pub(super) fn push_if_owned(
        &mut self,
        handle: &str,
        body: Vec<String>,
        lines: &mut Vec<String>,
    ) {
        let from_zero = self.new_temp();
        let owned = self.new_temp();
        let owned_label = self.new_label("handle_owned");
        let done_label = self.new_label("handle_done");
        lines.push(format!("  {from_zero} = add i64 {handle}, -1"));
        lines.push(format!(
            "  {owned} = icmp ult i64 {from_zero}, {}",
            HANDLE_ALIAS_BIT - 1
        ));
        lines.push(format!(
            "  br i1 {owned}, label %{owned_label}, label %{done_label}"
        ));
        lines.push(format!("{owned_label}:"));
        lines.extend(body);
        lines.push(format!("  br label %{done_label}"));
        lines.push(format!("{done_label}:"));
    }

    /// The alias of a handle. An invalid handle (zero or an error) stays as it
    /// is.
    fn push_handle_alias(&mut self, handle: &str, lines: &mut Vec<String>) -> String {
        self.push_for_valid_handle(handle, "or", HANDLE_ALIAS_BIT, lines)
    }

    fn push_for_valid_handle(
        &mut self,
        handle: &str,
        op: &str,
        operand: i64,
        lines: &mut Vec<String>,
    ) -> String {
        let valid = self.new_temp();
        let changed = self.new_temp();
        let result = self.new_temp();
        lines.push(format!("  {valid} = icmp sgt i64 {handle}, 0"));
        lines.push(format!("  {changed} = {op} i64 {handle}, {operand}"));
        lines.push(format!(
            "  {result} = select i1 {valid}, i64 {changed}, i64 {handle}"
        ));
        result
    }

    /// The id of the resource that a handle or an alias of it names.
    pub(super) fn emit_handle_id(&mut self, handle: &str, fctx: &mut FnCtx) -> String {
        let mut lines = Vec::new();
        let id = self.push_handle_id(handle, &mut lines);
        fctx.lines.extend(lines);
        id
    }

    pub(super) fn push_handle_id(&mut self, handle: &str, lines: &mut Vec<String>) -> String {
        self.push_for_valid_handle(handle, "and", !HANDLE_ALIAS_BIT, lines)
    }

    /// The variants of `layout` whose payload is shared, by tag.
    fn shared_payloads(&self, layout: &EnumLayoutType) -> Vec<(usize, LType)> {
        layout
            .variants
            .iter()
            .enumerate()
            .filter_map(|(index, variant)| Some((index, variant.payload.clone()?)))
            .filter(|(_, payload)| self.type_has_shared(payload))
            .collect()
    }

    /// [`Self::push_tag_switch`] for the code that ends, copies or hands over what a value
    /// owns.
    ///
    /// An enum that shows its variant with an address looks like the variant without a
    /// payload after a pattern moved that address out. It still owns the rest of the
    /// payload, so there is no question: without a payload, all parts are zero.
    fn push_owned_payload(
        &mut self,
        llvm_ty: &str,
        shared: &[(usize, LType)],
        lines: &mut Vec<String>,
    ) {
        match shared {
            [(index, _)] if enum_layout::has_address_in_part(llvm_ty) => {
                lines.push(format!("  br label %variant_{index}"));
            }
            _ => self.push_tag_switch(llvm_ty, shared, lines),
        }
    }

    /// Branches to `variant_<tag>` for the listed variants and to `done` for
    /// the others: only the payload slot of the active variant is initialized.
    pub(super) fn push_tag_switch(
        &mut self,
        llvm_ty: &str,
        shared: &[(usize, LType)],
        lines: &mut Vec<String>,
    ) {
        let tag = self.new_temp();
        lines.push(format!("  {tag} = extractvalue {llvm_ty} %v, 0"));
        lines.push(format!("  switch i32 {tag}, label %done ["));
        for (index, _) in shared {
            lines.push(format!("    i32 {index}, label %variant_{index}"));
        }
        lines.push("  ]".to_string());
    }

    /// Runs the user's `drop` when `%v` still has to. `drop` gets the value with
    /// a drop flag of zero. The code after it, at `fields`, is for a value that
    /// does not run `drop`, or not any more.
    fn push_owner_drop(
        &mut self,
        ty: &LType,
        llvm_ty: &str,
        flag_index: usize,
        lines: &mut Vec<String>,
    ) {
        self.declare_runtime("declare i64 @aic_rt_drop_flag_ends(i64)");
        let glue = self.memory_glue(GlueKind::Release, ty);
        let [flag, is_none, is_only, is_last, last] = [(); 5].map(|()| self.new_temp());
        lines.extend([
            format!("  {flag} = extractvalue {llvm_ty} %v, {flag_index}"),
            format!("  {is_none} = icmp eq {DROP_FLAG_TYPE} {flag}, 0"),
            format!("  br i1 {is_none}, label %fields, label %due"),
            "due:".to_string(),
        ]);
        self.push_deferral(ty, "%v", lines);
        lines.extend([
            format!("  {is_only} = icmp eq {DROP_FLAG_TYPE} {flag}, {DROP_FLAG_SET}"),
            format!("  br i1 {is_only}, label %owner, label %shared"),
            "shared:".to_string(),
            format!("  {is_last} = call i64 @aic_rt_drop_flag_ends(i64 {flag})"),
            format!("  {last} = icmp ne i64 {is_last}, 0"),
            format!("  br i1 {last}, label %owner, label %fields"),
            "owner:".to_string(),
        ]);
        if let Some(method) = self.drop_impl_method_for_type(ty) {
            let owned = self.push_drop_flag(llvm_ty, "%v", 0, flag_index, lines);
            let rest = self.push_drop_call(&method, llvm_ty, &owned, Some(&glue), lines);
            // This ends at `fields`.
            lines.push(format!("  call void @{glue}({llvm_ty} {rest})"));
        }
        lines.push("  ret void".to_string());
        lines.push("fields:".to_string());
    }

    /// Runs the `drop` method `method` for `value`. The method gets the address
    /// of the value and can take parts of it. The result is what is left, for
    /// the caller to release: a chain of values whose types have a `drop` method
    /// is then no chain of calls. After a panic in the method, `release` gets
    /// what is left.
    fn push_drop_call(
        &mut self,
        method: &str,
        llvm_ty: &str,
        value: &str,
        release: Option<&str>,
        lines: &mut Vec<String>,
    ) -> String {
        self.declare_runtime("declare void @aic_rt_release_suspend(i64*)");
        self.declare_runtime("declare void @aic_rt_release_resume(i64*)");
        let [slot, state, state_ptr, rest] = [(); 4].map(|()| self.new_temp());
        lines.extend([
            format!("  {slot} = alloca {llvm_ty}"),
            format!("  {state} = alloca [3 x i64]"),
            format!("  store {llvm_ty} {value}, {llvm_ty}* {slot}"),
            format!(
                "  {state_ptr} = getelementptr inbounds [3 x i64], [3 x i64]* {state}, i64 0, i64 0"
            ),
            format!("  call void @aic_rt_release_suspend(i64* {state_ptr})"),
        ]);
        let resume = unwind::own_call(
            &state_ptr,
            "aic_rt_release_resume",
            &format!("i64* {state_ptr}"),
        );
        let owned = release.map(|release| unwind::own_slot(release, llvm_ty, &slot));
        lines.extend(owned);
        lines.extend([
            resume,
            format!("  call void @{method}({llvm_ty}* {slot})"),
            unwind::disown(&state_ptr),
            unwind::disown(&slot),
            format!("  call void @aic_rt_release_resume(i64* {state_ptr})"),
            format!("  {rest} = load {llvm_ty}, {llvm_ty}* {slot}"),
        ]);
        rest
    }

    /// Lets the release of `value`, which runs a `drop` method, wait in a box
    /// of its own while the runtime puts off the work that comes before it.
    pub(super) fn push_deferral(&mut self, ty: &LType, value: &str, lines: &mut Vec<String>) {
        self.declare_runtime("declare i64 @aic_rt_release_is_deferring()");
        self.declare_runtime("declare i8* @aic_rt_box_alloc(i64, i8*)");
        self.declare_runtime("declare void @aic_rt_box_release(i8*)");
        let ops = self.box_ops_operand(ty);
        let llvm_ty = llvm_type(ty);
        let [state, waits, cell, typed] = [(); 4].map(|()| self.new_temp());
        let wait_label = self.new_label(PUT_OFF_LABEL);
        let now_label = self.new_label("drop_now");
        lines.extend([
            format!("  {state} = call i64 @aic_rt_release_is_deferring()"),
            format!("  {waits} = icmp ne i64 {state}, 0"),
            format!("  br i1 {waits}, label %{wait_label}, label %{now_label}"),
            format!("{wait_label}:"),
            format!(
                "  {cell} = call i8* @aic_rt_box_alloc(i64 {}, i8* {ops})",
                llvm_size_of(&llvm_ty)
            ),
            format!("  {typed} = bitcast i8* {cell} to {llvm_ty}*"),
            format!("  store {llvm_ty} {value}, {llvm_ty}* {typed}"),
            format!("  call void @aic_rt_box_release(i8* {cell})"),
            "  ret void".to_string(),
            format!("{now_label}:"),
        ]);
    }

    /// The value `repr` with this drop flag.
    fn push_drop_flag(
        &mut self,
        llvm_ty: &str,
        repr: &str,
        flag: i64,
        flag_index: usize,
        lines: &mut Vec<String>,
    ) -> String {
        let changed = self.new_temp();
        lines.push(format!(
            "  {changed} = insertvalue {llvm_ty} {repr}, {DROP_FLAG_TYPE} {flag}, {flag_index}"
        ));
        changed
    }

    /// Prepares the value at `ptr` for a second owner: the two then run each
    /// `drop` once between them. Only the flags that the value stores directly change,
    /// because both have the same parts behind a block.
    pub(super) fn push_share_drop_flags(&mut self, ty: &LType, ptr: &str, lines: &mut Vec<String>) {
        if !self.type_has_drop_flag(ty) {
            return;
        }
        let llvm_ty = llvm_type(ty);
        let part_ptr = |generator: &mut Self, index: usize, lines: &mut Vec<String>| {
            let part = generator.new_temp();
            lines.push(format!(
                "  {part} = getelementptr inbounds {llvm_ty}, {llvm_ty}* {ptr}, i32 0, i32 {index}"
            ));
            part
        };
        if let Some(flag_index) = drop_flag_index(ty) {
            self.declare_runtime("declare void @aic_rt_drop_flag_share(i64*)");
            let flag = part_ptr(self, flag_index, lines);
            lines.push(format!("  call void @aic_rt_drop_flag_share(i64* {flag})"));
        }
        match ty {
            LType::Struct(layout) => {
                for (index, field) in layout.fields.iter().enumerate() {
                    if self.type_has_drop_flag(&field.ty) {
                        let part = part_ptr(self, index, lines);
                        self.push_share_drop_flags(&field.ty, &part, lines);
                    }
                }
            }
            LType::Enum(layout) => {
                let payloads: Vec<(usize, LType)> = (layout.variants.iter().enumerate())
                    .filter_map(|(index, variant)| Some((index, variant.payload.clone()?)))
                    .filter(|(_, payload)| self.type_has_drop_flag(payload))
                    .collect();
                if payloads.is_empty() {
                    return;
                }
                if enum_layout::has_address_in_part(&llvm_ty) {
                    // See `push_owned_payload`.
                    let (index, payload) = &payloads[0];
                    let part = part_ptr(self, index + 1, lines);
                    self.push_share_drop_flags(payload, &part, lines);
                    return;
                }
                let [value, number] = [(); 2].map(|()| self.new_temp());
                let done = self.new_label("flags_shared");
                lines.extend([
                    format!("  {value} = load {llvm_ty}, {llvm_ty}* {ptr}"),
                    format!("  {number} = extractvalue {llvm_ty} {value}, 0"),
                    format!("  switch i32 {number}, label %{done} ["),
                ]);
                for (index, _) in &payloads {
                    lines.push(format!("    i32 {index}, label %{done}.{index}"));
                }
                lines.push("  ]".to_string());
                for (index, payload) in &payloads {
                    lines.push(format!("{done}.{index}:"));
                    let part = part_ptr(self, index + 1, lines);
                    self.push_share_drop_flags(payload, &part, lines);
                    lines.push(format!("  br label %{done}"));
                }
                lines.push(format!("{done}:"));
            }
            _ => {}
        }
    }

    fn push_vec_count_glue(&mut self, kind: GlueKind, ty: &LType, lines: &mut Vec<String>) {
        let LType::Struct(layout) = ty else {
            return;
        };
        let llvm_ty = llvm_type(ty);
        let raw = self.new_temp();
        let ptr = self.new_temp();
        let cap = self.new_temp();
        lines.push(format!("  {raw} = extractvalue {llvm_ty} %v, 0"));
        lines.push(format!("  {ptr} = inttoptr i64 {raw} to i8*"));
        lines.push(format!("  {cap} = extractvalue {llvm_ty} %v, 2"));
        let (size, ops) = self.vec_elem_size_and_ops(&layout.repr);
        if matches!(kind, GlueKind::Retain | GlueKind::Hold) {
            let name = format!("aic_rt_vec_{}", kind.name());
            self.declare_runtime(&format!("declare void @{name}(i8*, i64, i64)"));
            let call = format!("call void @{name}(i8* {ptr}, i64 {cap}, i64 {size})");
            push_unless_null(&ptr, &call, lines);
        } else {
            self.declare_runtime("declare void @aic_rt_vec_release(i8*, i64, i64, i8*)");
            let call = format!(
                "call void @aic_rt_vec_release(i8* {ptr}, i64 {cap}, i64 {size}, i8* {ops})"
            );
            push_unless_null(&ptr, &call, lines);
        }
    }

    /// Element size and element operations of the `Vec` type `vec_repr`, as
    /// operands of a runtime call.
    fn vec_elem_size_and_ops(&mut self, vec_repr: &str) -> (String, String) {
        match self.vec_element_type(vec_repr, crate::span::Span::new(0, 0)) {
            Some(elem) => (
                llvm_size_of(&llvm_slot_type(&elem)),
                self.elem_ops_operand(&elem),
            ),
            None => ("1".to_string(), "null".to_string()),
        }
    }

    /// The `AicRtElemOps` record for `Vec` elements of type `ty`, as an `i8*`
    /// operand; `null` for elements that need no release. `retain` turns the
    /// element in its slot into a copy.
    pub(super) fn elem_ops_operand(&mut self, ty: &LType) -> String {
        if !self.type_has_shared(ty) {
            return "null".to_string();
        }
        let key = format!("elem {ty:?}");
        let name = if let Some(name) = self.memory_ops_globals.get(&key) {
            name.clone()
        } else {
            let id = self.memory_ops_globals.len();
            let name = format!("aic_mem_elem_ops_{id}");
            self.memory_ops_globals.insert(key, name.clone());
            let llvm_ty = llvm_type(ty);
            for kind in [GlueKind::Retain, GlueKind::Release] {
                let mut lines = vec![
                    format!("define internal void @{name}.{}(i8* %slot) {{", kind.name()),
                    "entry:".to_string(),
                    format!("  %typed = bitcast i8* %slot to {llvm_ty}*"),
                    format!("  %v = load {llvm_ty}, {llvm_ty}* %typed"),
                ];
                if kind == GlueKind::Release {
                    self.push_release(ty, "%v", &mut lines);
                } else {
                    let copy = self.push_retain(ty, "%v", &mut lines);
                    if copy != "%v" {
                        lines.push(format!("  store {llvm_ty} {copy}, {llvm_ty}* %typed"));
                    }
                }
                lines.push("  ret void".to_string());
                lines.push("}".to_string());
                self.deferred_fn_defs.push(lines);
            }
            let share = self.share_op(&name, ty);
            let hand_over = self.hand_over_op(ty);
            let hold = if self.type_has_self_holder(ty) {
                let mut lines = vec![
                    format!("define internal void @{name}.hold(i8* %slot) {{"),
                    "entry:".to_string(),
                    format!("  %typed = bitcast i8* %slot to {llvm_ty}*"),
                    format!("  %v = load {llvm_ty}, {llvm_ty}* %typed"),
                ];
                self.push_hold(ty, "%v", &mut lines);
                lines.extend(["  ret void".to_string(), "}".to_string()]);
                self.deferred_fn_defs.push(lines);
                format!("@{name}.hold")
            } else {
                "null".to_string()
            };
            let ordered = self.release_order_is_visible(ty);
            let parts = self.parts_of_ops(ty);
            self.globals.push(format!(
                "@{name} = private constant {ELEM_OPS_TYPE} {{ void (i8*)* @{name}.retain, void (i8*)* @{name}.release, void (i8*, i8*)* {share}, void (i8*, i64)* {hand_over}, void (i8*)* {hold}, i64 {ordered}, i64 {parts} }}"
            ));
            name
        };
        format!("bitcast ({ELEM_OPS_TYPE}* @{name} to i8*)")
    }

    /// The routine that releases an element of type `ty` in its slot.
    pub(super) fn elem_release_op(&mut self, ty: &LType) -> String {
        self.elem_ops_operand(ty);
        match self.memory_ops_globals.get(&format!("elem {ty:?}")) {
            Some(name) => format!("@{name}.release"),
            None => "null".to_string(),
        }
    }

    /// Whether the program can see when a value of `ty` is released, as 0 or 1:
    /// that can run a `drop` method or close a resource. 2 stands for a value
    /// that must not stay in the buffer of a `Vec` that it was removed from
    /// (`AIC_RT_ELEM_LEAVES`), because it keeps a channel or a lock open.
    pub(super) fn release_order_is_visible(&mut self, ty: &LType) -> i64 {
        if self.type_is_counted(ty) {
            return 2;
        }
        i64::from(self.type_may_be_unique(ty))
    }

    /// What the runtime has to know about the parts of a value of `ty` when a lock or an
    /// `Arc` gives it a second owner.
    fn parts_of_ops(&mut self, ty: &LType) -> i64 {
        let mut parts = 0;
        if self.type_contains(ty, Content::PossiblyMap, &mut BTreeSet::new()) {
            parts += PART_MAP;
        }
        if self.type_has_drop_flag(ty) {
            parts += PART_DROP_FLAG;
        }
        parts
    }

    /// The `AicRtBoxOps` record for a block that holds a value of `ty` (a
    /// closure environment, the data of a `dyn` value), as an `i8*` operand.
    pub(super) fn box_ops_operand(&mut self, ty: &LType) -> String {
        let key = format!("box {ty:?}");
        let name = if let Some(name) = self.memory_ops_globals.get(&key) {
            name.clone()
        } else {
            let id = self.memory_ops_globals.len();
            let name = format!("aic_mem_box_ops_{id}");
            self.memory_ops_globals.insert(key, name.clone());
            let llvm_ty = llvm_slot_type(ty);
            let shared = self.type_has_shared(ty);
            let release = if shared {
                let mut lines = vec![
                    format!("define internal void @{name}.release(i8* %box) {{"),
                    "entry:".to_string(),
                    format!("  %typed = bitcast i8* %box to {llvm_ty}*"),
                    format!("  %v = load {llvm_ty}, {llvm_ty}* %typed"),
                ];
                self.push_release(ty, "%v", &mut lines);
                lines.push("  ret void".to_string());
                lines.push("}".to_string());
                self.deferred_fn_defs.push(lines);
                format!("@{name}.release")
            } else {
                "null".to_string()
            };
            let share = if shared {
                self.share_op(&name, ty)
            } else {
                "null".to_string()
            };
            let hand_over = self.hand_over_op(ty);
            let ordered = self.release_order_is_visible(ty);
            let parts = self.parts_of_ops(ty);
            self.globals.push(format!(
                "@{name} = private constant {BOX_OPS_TYPE} {{ void (i8*)* {release}, void (i8*, i8*)* {share}, void (i8*, i64)* {hand_over}, i64 {}, i64 {ordered}, i64 {parts} }}",
                llvm_size_of(&llvm_ty)
            ));
            name
        };
        format!("bitcast ({BOX_OPS_TYPE}* @{name} to i8*)")
    }

    /// `void @<record>.share(i8* dst, i8* src)`: the second owner of a value.
    fn share_op(&mut self, record: &str, ty: &LType) -> String {
        let llvm_ty = llvm_slot_type(ty);
        let mut lines = vec![
            format!("define internal void @{record}.share(i8* %dst, i8* %src) {{"),
            "entry:".to_string(),
            format!("  %from = bitcast i8* %src to {llvm_ty}*"),
            format!("  %to = bitcast i8* %dst to {llvm_ty}*"),
        ];
        self.push_share_drop_flags(ty, "%from", &mut lines);
        lines.push(format!("  %v = load {llvm_ty}, {llvm_ty}* %from"));
        let copy = self.push_share(ty, "%v", &mut lines);
        lines.extend([
            format!("  store {llvm_ty} {copy}, {llvm_ty}* %to"),
            "  ret void".to_string(),
            "}".to_string(),
        ]);
        self.deferred_fn_defs.push(lines);
        format!("@{record}.share")
    }

    /// The function that hands over a value in its slot; `null` when there is
    /// nothing to do for `ty`.
    fn hand_over_op(&mut self, ty: &LType) -> String {
        if !self.type_has_blocks(ty) {
            return "null".to_string();
        }
        if *ty == LType::String {
            self.declare_runtime("declare void @aic_rt_string_hand_over(i8*, i64)");
            return "@aic_rt_string_hand_over".to_string();
        }
        if is_box_type(ty) {
            self.declare_runtime("declare void @aic_rt_box_hand_over(i8*, i64)");
            return "@aic_rt_box_hand_over".to_string();
        }
        format!("@{}", self.memory_glue(GlueKind::HandOver, ty))
    }

    /// Whether a value of `ty` holds a counted block, a map or the frame of a
    /// future. Other handles and drop flags go to another thread as they are.
    fn type_has_blocks(&self, ty: &LType) -> bool {
        match ty {
            LType::String | LType::Fn(_) | LType::DynTrait(_) | LType::Async(_) => true,
            LType::Struct(_) if is_vec_type(ty) || is_box_type(ty) => true,
            LType::Struct(_) if handle_leaf(ty).is_some() => is_map_handle(ty),
            LType::Struct(layout) => layout
                .fields
                .iter()
                .any(|field| self.type_has_blocks(&field.ty)),
            LType::Enum(layout) => layout
                .variants
                .iter()
                .filter_map(|variant| variant.payload.as_ref())
                .any(|payload| self.type_has_blocks(payload)),
            _ => false,
        }
    }

    /// `define void @hand_over(i8* %slot, i64 %mode)`.
    fn hand_over_glue_body(&mut self, ty: &LType, name: &str) -> Vec<String> {
        let llvm_ty = llvm_type(ty);
        let mut lines = vec![
            format!("define internal void @{name}(i8* %slot, i64 %mode) {{"),
            "entry:".to_string(),
        ];
        match ty {
            LType::Struct(layout) if !is_vec_type(ty) && handle_leaf(ty).is_none() => {
                lines.push(format!("  %typed = bitcast i8* %slot to {llvm_ty}*"));
                for (index, field) in layout.fields.iter().enumerate() {
                    self.push_part_hand_over(&llvm_ty, &field.ty, index, &mut lines);
                }
            }
            LType::Enum(layout) => {
                let payloads: Vec<(usize, LType)> = self
                    .shared_payloads(layout)
                    .into_iter()
                    .filter(|(_, payload)| self.type_has_blocks(payload))
                    .collect();
                lines.push(format!("  %typed = bitcast i8* %slot to {llvm_ty}*"));
                lines.push(format!("  %v = load {llvm_ty}, {llvm_ty}* %typed"));
                self.push_owned_payload(&llvm_ty, &payloads, &mut lines);
                for (index, payload) in &payloads {
                    lines.push(format!("variant_{index}:"));
                    self.push_part_hand_over(&llvm_ty, payload, index + 1, &mut lines);
                    lines.push("  br label %done".to_string());
                }
                lines.push("done:".to_string());
            }
            _ => self.push_hand_over(ty, "%slot", "%mode", &mut lines),
        }
        lines.push("  ret void".to_string());
        lines.push("}".to_string());
        lines
    }

    fn push_part_hand_over(
        &mut self,
        llvm_ty: &str,
        part_ty: &LType,
        index: usize,
        lines: &mut Vec<String>,
    ) {
        if !self.type_has_blocks(part_ty) {
            return;
        }
        let part = self.new_temp();
        let raw = self.new_temp();
        lines.push(format!(
            "  {part} = getelementptr inbounds {llvm_ty}, {llvm_ty}* %typed, i32 0, i32 {index}"
        ));
        lines.push(format!(
            "  {raw} = bitcast {}* {part} to i8*",
            llvm_type(part_ty)
        ));
        self.push_hand_over(part_ty, &raw, "%mode", lines);
    }

    /// Hands over the value of `ty` in the slot at `slot` (an `i8*`).
    pub(super) fn push_hand_over(
        &mut self,
        ty: &LType,
        slot: &str,
        mode: &str,
        lines: &mut Vec<String>,
    ) {
        if !self.type_has_blocks(ty) {
            return;
        }
        match ty {
            LType::String => {
                self.declare_runtime("declare void @aic_rt_string_hand_over(i8*, i64)");
                lines.push(format!(
                    "  call void @aic_rt_string_hand_over(i8* {slot}, i64 {mode})"
                ));
            }
            LType::Struct(_) if is_box_type(ty) => {
                self.declare_runtime("declare void @aic_rt_box_hand_over(i8*, i64)");
                lines.push(format!(
                    "  call void @aic_rt_box_hand_over(i8* {slot}, i64 {mode})"
                ));
            }
            LType::Fn(_) | LType::DynTrait(_) => {
                self.declare_runtime("declare void @aic_rt_box_hand_over(i8*, i64)");
                let index = if matches!(ty, LType::Fn(_)) {
                    FN_VALUE_ENV_INDEX
                } else {
                    DYN_VALUE_DATA_INDEX
                };
                let block = self.push_pointer_field(slot, index, lines);
                lines.push(format!(
                    "  call void @aic_rt_box_hand_over(i8* {block}, i64 {mode})"
                ));
            }
            LType::Async(_) => {
                self.declare_runtime("declare void @aic_rt_async_hand_over(i8*)");
                let at = self.push_pointer_field(slot, 0, lines);
                let typed = self.new_temp();
                let frame = self.new_temp();
                lines.push(format!("  {typed} = bitcast i8* {at} to i8**"));
                lines.push(format!("  {frame} = load i8*, i8** {typed}"));
                lines.push(format!("  call void @aic_rt_async_hand_over(i8* {frame})"));
            }
            LType::Struct(layout) if is_vec_type(ty) => {
                self.declare_runtime("declare void @aic_rt_vec_hand_over(i8*, i64, i8*, i64)");
                let (size, ops) = self.vec_elem_size_and_ops(&layout.repr);
                lines.push(format!(
                    "  call void @aic_rt_vec_hand_over(i8* {slot}, i64 {size}, i8* {ops}, i64 {mode})"
                ));
            }
            LType::Struct(_) if is_map_handle(ty) => {
                let llvm_ty = llvm_type(ty);
                let (index, _) = handle_leaf(ty).expect("a handle type");
                let [typed, field, raw] = [(); 3].map(|()| self.new_temp());
                lines.extend([
                    format!("  {typed} = bitcast i8* {slot} to {llvm_ty}*"),
                    format!(
                        "  {field} = getelementptr inbounds {llvm_ty}, {llvm_ty}* {typed}, i32 0, i32 {index}"
                    ),
                    format!("  {raw} = bitcast i64* {field} to i8*"),
                    format!("  call void @aic_rt_map_hand_over(i8* {raw}, i64 {mode})"),
                ]);
            }
            _ => {
                let glue = self.memory_glue(GlueKind::HandOver, ty);
                lines.push(format!("  call void @{glue}(i8* {slot}, i64 {mode})"));
            }
        }
    }

    /// The address of the pointer at `index` in a value that is made of
    /// pointers, as an `i8*`.
    fn push_pointer_field(&mut self, slot: &str, index: usize, lines: &mut Vec<String>) -> String {
        let pointers = self.new_temp();
        let field = self.new_temp();
        let raw = self.new_temp();
        lines.push(format!("  {pointers} = bitcast i8* {slot} to i8**"));
        lines.push(format!(
            "  {field} = getelementptr inbounds i8*, i8** {pointers}, i64 {index}"
        ));
        lines.push(format!("  {raw} = bitcast i8** {field} to i8*"));
        raw
    }

    /// The record of the routines for the frame of an `async` function: the
    /// frame hands over what it holds when its future leaves the thread. `null`
    /// for a frame without blocks. Its end is up to the drop function, and
    /// there is never a second frame.
    pub(super) fn async_frame_ops(
        &mut self,
        suffix: usize,
        sig: &FnSig,
        plan: &AsyncFramePlan,
        poll: &AsyncPollCtx,
    ) -> String {
        let frame_llvm = &plan.frame_llvm;
        let params = sig.params.iter().zip(&plan.param_indices);
        let locals = plan.local_indices.iter().filter_map(|(symbol, index)| {
            let ty = plan.local_types.get(symbol)?;
            Some((ty, index))
        });
        // A name that borrows points to a block of another slot.
        let spills = poll
            .spill_types
            .iter()
            .enumerate()
            .filter(|(index, _)| !poll.borrowed_spills.contains(index));
        let mut parts: Vec<(LType, String)> = params
            .chain(locals)
            .map(|(ty, index)| (ty.clone(), format!("i32 0, i32 {index}")))
            .collect();
        parts.extend(spills.map(|(index, ty)| {
            let path = format!("i32 0, i32 {}, i32 {index}", plan.spill_index);
            (ty.clone(), path)
        }));
        parts.retain(|(ty, _)| self.type_has_blocks(ty));

        let future = LType::Async(Box::new(LType::Unit));
        let mut lines = Vec::new();
        let awaited: Vec<i32> = poll
            .pending_states
            .iter()
            .filter(|state| state.kind == AsyncPendingKind::Future)
            .map(|state| state.state_id)
            .collect();
        if !awaited.is_empty() {
            let state = self.new_temp();
            let state_ptr = self.new_temp();
            lines.push(format!(
                "  {state_ptr} = getelementptr inbounds {frame_llvm}, {frame_llvm}* %frame, i32 0, i32 {}",
                plan.state_index
            ));
            lines.push(format!("  {state} = load i32, i32* {state_ptr}"));
            lines.push(format!("  switch i32 {state}, label %own ["));
            for id in awaited {
                lines.push(format!("    i32 {id}, label %awaits"));
            }
            lines.push("  ]".to_string());
            lines.push("awaits:".to_string());
            let path = format!("i32 0, i32 {}", plan.await_storage_index);
            let storage = llvm_type(&self.async_await_storage_ty());
            self.push_frame_part_hand_over(frame_llvm, &path, &future, &storage, &mut lines);
            lines.push("  br label %own".to_string());
            lines.push("own:".to_string());
        }
        for (ty, path) in parts {
            self.push_frame_part_hand_over(frame_llvm, &path, &ty, &llvm_type(&ty), &mut lines);
        }
        self.frame_ops_record(&format!("__aic_async_ops_{suffix}"), frame_llvm, lines)
    }

    /// Like `async_frame_ops` for the frame `{ i1 consumed, T }` of a future
    /// that is ready from the start.
    pub(super) fn async_ready_frame_ops(
        &mut self,
        suffix: usize,
        inner_ty: &LType,
        frame_llvm: &str,
    ) -> String {
        let mut lines = Vec::new();
        if self.type_has_blocks(inner_ty) {
            lines.extend([
                format!(
                    "  %consumed_ptr = getelementptr inbounds {frame_llvm}, {frame_llvm}* %frame, i32 0, i32 0"
                ),
                "  %consumed = load i1, i1* %consumed_ptr".to_string(),
                "  br i1 %consumed, label %done, label %own".to_string(),
                "own:".to_string(),
            ]);
            let inner_llvm = llvm_type(inner_ty);
            self.push_frame_part_hand_over(
                frame_llvm,
                "i32 0, i32 1",
                inner_ty,
                &inner_llvm,
                &mut lines,
            );
            lines.push("  br label %done".to_string());
            lines.push("done:".to_string());
        }
        self.frame_ops_record(
            &format!("__aic_async_ready_ops_{suffix}"),
            frame_llvm,
            lines,
        )
    }

    /// Hands over the value of `ty` that the frame stores at `path`, where its
    /// slot has the LLVM type `slot_llvm`.
    fn push_frame_part_hand_over(
        &mut self,
        frame_llvm: &str,
        path: &str,
        ty: &LType,
        slot_llvm: &str,
        lines: &mut Vec<String>,
    ) {
        let part = self.new_temp();
        let raw = self.new_temp();
        lines.push(format!(
            "  {part} = getelementptr inbounds {frame_llvm}, {frame_llvm}* %frame, {path}"
        ));
        lines.push(format!("  {raw} = bitcast {slot_llvm}* {part} to i8*"));
        self.push_hand_over(ty, &raw, "%mode", lines);
    }

    /// The `AicRtBoxOps` record of a frame, with `body` as its `hand_over`.
    fn frame_ops_record(&mut self, name: &str, frame_llvm: &str, body: Vec<String>) -> String {
        if body.is_empty() {
            return "null".to_string();
        }
        let mut lines = vec![
            format!("define internal void @{name}.hand_over(i8* %raw, i64 %mode) {{"),
            "entry:".to_string(),
            format!("  %frame = bitcast i8* %raw to {frame_llvm}*"),
        ];
        lines.extend(body);
        lines.extend(["  ret void".to_string(), "}".to_string()]);
        self.deferred_fn_defs.push(lines);
        self.globals.push(format!(
            "@{name} = private constant {BOX_OPS_TYPE} {{ void (i8*)* null, void (i8*, i8*)* null, void (i8*, i64)* @{name}.hand_over, i64 0, i64 0, i64 0 }}"
        ));
        format!("bitcast ({BOX_OPS_TYPE}* @{name} to i8*)")
    }

    /// A second owner of `repr`: it has references of its own to the blocks, and
    /// owns the handles together with the value. The last one to go closes them.
    /// Drop flags are copied as they are, see `push_share_drop_flags`.
    pub(super) fn push_share(&mut self, ty: &LType, repr: &str, lines: &mut Vec<String>) -> String {
        self.push_second_owner(GlueKind::Share, ty, repr, lines)
    }

    /// See [`Self::push_share`] and [`GlueKind::Keep`].
    fn push_second_owner(
        &mut self,
        kind: GlueKind,
        ty: &LType,
        repr: &str,
        lines: &mut Vec<String>,
    ) -> String {
        if !self.type_has_alias(ty) {
            return self.push_retain(ty, repr, lines);
        }
        let glue = self.memory_glue(kind, ty);
        let llvm_ty = llvm_type(ty);
        let copy = self.new_temp();
        lines.push(format!(
            "  {copy} = call {llvm_ty} @{glue}({llvm_ty} {repr})"
        ));
        copy
    }

    /// Moves `value` into a slot, for a runtime function that takes it over.
    /// Returns the slot, the size of the value and the record of its routines.
    pub(super) fn emit_value_for_runtime(
        &mut self,
        value: &Value,
        fctx: &mut FnCtx,
    ) -> (String, String, String) {
        let value = self.own_operand(value.clone(), fctx);
        let ops = self.box_ops_operand(&value.ty);
        let llvm_ty = llvm_slot_type(&value.ty);
        let slot = self.alloc_entry_slot(&value.ty, fctx);
        let raw = self.new_temp();
        fctx.lines.push(format!(
            "  store {llvm_ty} {}, {llvm_ty}* {slot}",
            slot_repr(&value, &value.ty)
        ));
        fctx.lines
            .push(format!("  {raw} = bitcast {llvm_ty}* {slot} to i8*"));
        (raw, llvm_size_of(&llvm_ty), ops)
    }

    /// Allocates a counted block that owns `value` and returns its `i8*`.
    pub(super) fn emit_box_alloc(&mut self, value: &Value, fctx: &mut FnCtx) -> String {
        let value = self.own_value(value.clone(), fctx);
        self.emit_owned_box(&value, fctx)
    }

    /// Like `emit_box_alloc` for a value that is already owned.
    pub(super) fn emit_owned_box(&mut self, value: &Value, fctx: &mut FnCtx) -> String {
        let repr = slot_repr(value, &value.ty);
        self.push_owned_box(&value.ty, &repr, &mut fctx.lines)
    }

    /// `emit_owned_box` for a function that the compiler makes.
    pub(super) fn push_owned_box(
        &mut self,
        ty: &LType,
        repr: &str,
        lines: &mut Vec<String>,
    ) -> String {
        self.push_hold(ty, repr, lines);
        let ops = self.box_ops_operand(ty);
        let llvm_ty = llvm_slot_type(ty);
        self.declare_runtime("declare i8* @aic_rt_box_alloc(i64, i8*)");
        let [raw, typed] = [(); 2].map(|()| self.new_temp());
        lines.extend([
            format!(
                "  {raw} = call i8* @aic_rt_box_alloc(i64 {}, i8* {ops})",
                llvm_size_of(&llvm_ty)
            ),
            format!("  {typed} = bitcast i8* {raw} to {llvm_ty}*"),
            format!("  store {llvm_ty} {repr}, {llvm_ty}* {typed}"),
        ]);
        raw
    }

    /// `define T @share(T %v)`, for a type whose copies would have aliases of
    /// its handles (see `type_has_alias`). See `push_share`.
    fn share_glue_body(&mut self, kind: GlueKind, ty: &LType, name: &str) -> Vec<String> {
        let llvm_ty = llvm_type(ty);
        let mut lines = vec![
            format!("define internal {llvm_ty} @{name}({llvm_ty} %v) {{"),
            "entry:".to_string(),
        ];
        let mut current = "%v".to_string();
        match ty {
            LType::Async(_) => {
                self.declare_runtime("declare void @aic_rt_async_share(i8*, i8*)");
                let frame = self.new_temp();
                let drop_fn = self.new_temp();
                lines.push(format!("  {frame} = extractvalue {llvm_ty} %v, 0"));
                lines.push(format!(
                    "  {drop_fn} = extractvalue {llvm_ty} %v, {ASYNC_VALUE_DROP_INDEX}"
                ));
                lines.push(format!(
                    "  call void @aic_rt_async_share(i8* {frame}, i8* {drop_fn})"
                ));
            }
            LType::Struct(_) if handle_leaf(ty).is_some() => {
                let (index, close_fn) = handle_leaf(ty).expect("a handle type");
                self.declare_runtime("declare void @aic_rt_handle_share(i64, i64 (i64)*)");
                let handle = self.new_temp();
                lines.push(format!("  {handle} = extractvalue {llvm_ty} %v, {index}"));
                let handle = if kind == GlueKind::Keep {
                    let owner = self.push_handle_id(&handle, &mut lines);
                    current = self.new_temp();
                    lines.push(format!(
                        "  {current} = insertvalue {llvm_ty} %v, i64 {owner}, {index}"
                    ));
                    owner
                } else {
                    handle
                };
                let share = format!(
                    "  call void @aic_rt_handle_share(i64 {handle}, i64 (i64)* @{close_fn})"
                );
                self.push_if_owned(&handle, vec![share], &mut lines);
            }
            LType::Struct(layout) => {
                for (index, field) in layout.fields.iter().enumerate() {
                    current = self
                        .push_part_share(kind, &llvm_ty, &field.ty, index, &current, &mut lines);
                }
            }
            LType::Enum(layout) => {
                let shared = self.shared_payloads(layout);
                self.push_owned_payload(&llvm_ty, &shared, &mut lines);
                for (index, payload) in &shared {
                    lines.push(format!("variant_{index}:"));
                    let copied = self.push_part_share(
                        kind,
                        &llvm_ty,
                        payload,
                        index + 1,
                        &current,
                        &mut lines,
                    );
                    lines.push(format!("  ret {llvm_ty} {copied}"));
                }
                lines.push("done:".to_string());
            }
            _ => {}
        }
        lines.push(format!("  ret {llvm_ty} {current}"));
        lines.push("}".to_string());
        lines
    }

    fn push_part_share(
        &mut self,
        kind: GlueKind,
        llvm_ty: &str,
        part_ty: &LType,
        index: usize,
        current: &str,
        lines: &mut Vec<String>,
    ) -> String {
        if !self.type_has_shared(part_ty) {
            return current.to_string();
        }
        let part = self.new_temp();
        lines.push(format!("  {part} = extractvalue {llvm_ty} %v, {index}"));
        let copy = self.push_second_owner(kind, part_ty, &part, lines);
        if copy == part {
            return current.to_string();
        }
        let next = self.new_temp();
        lines.push(format!(
            "  {next} = insertvalue {llvm_ty} {current}, {} {copy}, {index}",
            llvm_type(part_ty)
        ));
        next
    }

    /// A new `Vec` with the items of `%v`, each copied with `ops`.
    pub(super) fn push_vec_clone_with(
        &mut self,
        repr: &str,
        llvm_ty: &str,
        ops: &str,
        lines: &mut Vec<String>,
    ) -> String {
        self.declare_runtime(
            "declare void @aic_rt_vec_clone(i8*, i64, i64, i8*, i8**, i64*, i64*)",
        );
        let (size, _) = self.vec_elem_size_and_ops(repr);
        lines.extend(
            [
                "  %ptr_slot = alloca i8*".to_string(),
                "  %len_slot = alloca i64".to_string(),
                "  %cap_slot = alloca i64".to_string(),
                format!("  %raw = extractvalue {llvm_ty} %v, 0"),
                "  %ptr = inttoptr i64 %raw to i8*".to_string(),
                format!("  %len = extractvalue {llvm_ty} %v, 1"),
                format!(
                    "  call void @aic_rt_vec_clone(i8* %ptr, i64 %len, i64 {size}, i8* {ops}, i8** %ptr_slot, i64* %len_slot, i64* %cap_slot)"
                ),
                "  %new_ptr = load i8*, i8** %ptr_slot".to_string(),
                "  %new_raw = ptrtoint i8* %new_ptr to i64".to_string(),
                "  %new_len = load i64, i64* %len_slot".to_string(),
                "  %new_cap = load i64, i64* %cap_slot".to_string(),
                format!("  %with_ptr = insertvalue {llvm_ty} %v, i64 %new_raw, 0"),
                format!("  %with_len = insertvalue {llvm_ty} %with_ptr, i64 %new_len, 1"),
                format!("  %with_cap = insertvalue {llvm_ty} %with_len, i64 %new_cap, 2"),
            ],
        );
        "%with_cap".to_string()
    }

    /// Sets the drop flag of a newly built value of a `Drop` type, which then
    /// has to run `drop`. Other types are returned as is.
    pub(super) fn set_drop_flag(&mut self, value: Value, fctx: &mut FnCtx) -> Value {
        self.with_flag_value(value, DROP_FLAG_SET, fctx)
    }

    fn with_flag_value(&mut self, value: Value, flag: i64, fctx: &mut FnCtx) -> Value {
        let (Some(index), Some(repr)) = (drop_flag_index(&value.ty), value.repr.clone()) else {
            return value;
        };
        let llvm_ty = llvm_type(&value.ty);
        let changed = self.push_drop_flag(&llvm_ty, &repr, flag, index, &mut fctx.lines);
        Value {
            ty: value.ty,
            repr: Some(changed),
        }
    }

    /// Releases an owned value of a `Drop` type without running its `drop`.
    pub(super) fn release_without_drop(&mut self, value: Value, fctx: &mut FnCtx) {
        let fields = self.with_flag_value(value, 0, fctx);
        self.emit_release(&fields, fctx);
    }

    /// Hands an owned value to the innermost scope, which releases it unless
    /// `own_value` takes it first.
    pub(super) fn temp_value(&mut self, value: Value, fctx: &mut FnCtx) -> Value {
        let Some(mut repr) = value.repr.clone() else {
            return value;
        };
        if fctx.terminated
            || !self.type_has_shared(&value.ty)
            || innermost_temp(fctx, &value).is_some()
        {
            return value;
        }
        // A copy can have the register of the value it was made from. From here
        // on the scope owns it, whatever happens to the place of the original.
        fctx.mem.places.remove(&repr);
        fctx.mem.borrowed.remove(&repr);
        let holds_handle = self.type_is_unique(&value.ty);
        let slot = if holds_handle || fctx.async_poll_ctx.is_some() {
            let slot = self.alloc_binding_slot(&value.ty, fctx);
            let llvm_ty = llvm_type(&value.ty);
            fctx.lines
                .push(format!("  store {llvm_ty} {repr}, {llvm_ty}* {slot}"));
            if holds_handle && !repr.starts_with('%') {
                // A constant has no register to look its place up by.
                repr = self.new_temp();
                fctx.lines
                    .push(format!("  {repr} = load {llvm_ty}, {llvm_ty}* {slot}"));
            }
            Some(slot)
        } else {
            None
        };
        if let Some(slot) = slot.as_ref().filter(|_| holds_handle) {
            fctx.mem.places.insert(
                repr.clone(),
                ValuePlace {
                    root: Local {
                        ty: value.ty.clone(),
                        ptr: slot.clone(),
                        indirect: false,
                    },
                    path: Vec::new(),
                    // Nobody else owns a temporary, so whoever keeps a part
                    // of it takes that part.
                    moved: MovedParts::from([Vec::new()]),
                    shared: MovedParts::new(),
                    last_use: None,
                    can_transfer: false,
                },
            );
        }
        let temp = TempSlot {
            ty: value.ty.clone(),
            repr: repr.clone(),
            slot,
        };
        self.note_owned_temp(&temp, fctx);
        fctx.drop_scopes
            .last_mut()
            .expect("a function has a drop scope")
            .temps
            .push(temp);
        Value {
            ty: value.ty,
            repr: Some(repr),
        }
    }

    /// The function owns `temp` from here on, also when a panic leaves it (see
    /// `unwind`).
    pub(super) fn note_owned_temp(&mut self, temp: &TempSlot, fctx: &mut FnCtx) {
        match &temp.slot {
            Some(slot) => self.note_owned_binding(&temp.ty, slot, fctx),
            None => self.note_owned_value(&temp.ty, &temp.repr, fctx),
        }
    }

    /// The function owns what is in the slot `ptr`, which `alloc_binding_slot` or
    /// `let_slot` made, from here on.
    pub(super) fn note_owned_binding(&mut self, ty: &LType, ptr: &str, fctx: &mut FnCtx) {
        let event = self.owned_binding_event(ty, ptr, fctx);
        fctx.lines.extend(event);
    }

    /// The line for `note_owned_binding`.
    pub(super) fn owned_binding_event(
        &mut self,
        ty: &LType,
        ptr: &str,
        fctx: &FnCtx,
    ) -> Option<String> {
        // The slots of an `async` function are in its frame, which belongs to the
        // owner of the future.
        if fctx.async_poll_ctx.is_some() {
            return None;
        }
        self.owned_slot_event(ty, ptr)
    }

    /// The function owns what is in the stack slot `ptr` from here on.
    pub(super) fn note_owned_slot(&mut self, ty: &LType, ptr: &str, fctx: &mut FnCtx) {
        let event = self.owned_slot_event(ty, ptr);
        fctx.lines.extend(event);
    }

    fn owned_slot_event(&mut self, ty: &LType, ptr: &str) -> Option<String> {
        if !self.type_has_shared(ty) {
            return None;
        }
        let release = self.memory_glue(GlueKind::Release, ty);
        Some(unwind::own_slot(&release, &llvm_type(ty), ptr))
    }

    /// The function owns the value in the register `repr` from here on.
    pub(super) fn note_owned_value(&mut self, ty: &LType, repr: &str, fctx: &mut FnCtx) {
        if !fctx.terminated {
            self.push_owned_value(ty, repr, &mut fctx.lines);
        }
    }

    /// Like `note_owned_value`, for a function that the program does not have.
    pub(super) fn push_owned_value(&mut self, ty: &LType, repr: &str, lines: &mut Vec<String>) {
        // A constant has nothing to release.
        if repr.starts_with('%') && self.type_has_shared(ty) {
            let release = self.memory_glue(GlueKind::Release, ty);
            lines.push(unwind::own_value(&release, &llvm_type(ty), repr));
        }
    }

    /// The function does not own the slot or register `place` any more.
    pub(super) fn note_disowned(&self, place: &str, fctx: &mut FnCtx) {
        if place.starts_with('%') {
            fctx.lines.push(unwind::disown(place));
        }
    }

    /// The end of `note_owned_value`. A reference has the name of the slot that it
    /// refers to, which still belongs to somebody.
    pub(super) fn note_disowned_value(&mut self, value: &Value, fctx: &mut FnCtx) {
        if let Some(repr) = value
            .repr
            .as_ref()
            .filter(|_| self.type_has_shared(&value.ty))
        {
            self.note_disowned(repr, fctx);
        }
    }

    fn note_disowned_temp(&self, temp: &TempSlot, fctx: &mut FnCtx) {
        self.note_disowned(temp.slot.as_ref().unwrap_or(&temp.repr), fctx);
    }

    /// Runs `lower`, which can call code of the program, while the function owns
    /// `values`. No scope has them.
    pub(super) fn while_owned<R>(
        &mut self,
        values: &[Value],
        fctx: &mut FnCtx,
        lower: impl FnOnce(&mut Self, &mut FnCtx) -> R,
    ) -> R {
        for value in values {
            if let Some(repr) = &value.repr {
                self.note_owned_value(&value.ty, repr, fctx);
            }
        }
        let result = lower(self, fctx);
        for value in values {
            self.note_disowned_value(value, fctx);
        }
        result
    }

    /// The value for whoever keeps it: the temporary itself when the innermost
    /// scope owns it, what moves out of its place when it holds a handle or is
    /// used for the last time, and a copy with references of its own otherwise.
    pub(super) fn own_value(&mut self, value: Value, fctx: &mut FnCtx) -> Value {
        self.own_value_at(value, false, fctx)
    }

    /// Like `own_value`, for an operand of an expression whose other operands
    /// are all evaluated.
    pub(super) fn own_operand(&mut self, value: Value, fctx: &mut FnCtx) -> Value {
        self.own_value_at(value, true, fctx)
    }

    /// The owned value of an operand when nothing needs `value` later: a value
    /// without a name, or the last use of a place. The operands are evaluated.
    /// `None` when something else keeps it, which this does not change.
    pub(super) fn take_if_last(&mut self, value: &Value, fctx: &mut FnCtx) -> Option<Value> {
        let repr = value.repr.as_ref()?;
        if fctx.terminated || fctx.mem.literals.contains(repr) {
            return None;
        }
        let is_last = fctx.mem.refilled.contains_key(repr)
            || innermost_temp(fctx, value).is_some()
            || match fctx.mem.places.get(repr).and_then(|place| place.last_use) {
                Some(last_use) => self.type_is_transferable(&value.ty, last_use.of_for_loop),
                None => false,
            };
        is_last.then(|| self.own_operand(value.clone(), fctx))
    }

    fn own_value_at(
        &mut self,
        value: Value,
        operands_are_evaluated: bool,
        fctx: &mut FnCtx,
    ) -> Value {
        let Some(repr) = value.repr.clone() else {
            return value;
        };
        if fctx.terminated || !self.type_has_shared(&value.ty) || fctx.mem.literals.contains(&repr)
        {
            return value;
        }
        if let Some(refilled) = fctx.mem.refilled.remove(&repr) {
            if refilled.can_be_taken(operands_are_evaluated) {
                if let Some(taken) = self.take_refilled(&refilled, fctx) {
                    return taken;
                }
            }
            return self.emit_retain(&value, fctx);
        }
        if let Some(position) = innermost_temp(fctx, &value) {
            let temp = fctx
                .drop_scopes
                .last_mut()
                .expect("a function has a drop scope")
                .temps
                .remove(position);
            self.note_disowned_temp(&temp, fctx);
            let place = fctx.mem.places.remove(&repr);
            return match &temp.slot {
                Some(slot) if place.is_some() => self.take_slot(slot, &value.ty, fctx),
                Some(slot) => {
                    self.clear_slot(slot, &value.ty, fctx);
                    value
                }
                None => value,
            };
        }
        let Some(place) = fctx.mem.places.get(&repr).cloned() else {
            return self.emit_retain(&value, fctx);
        };
        if self.type_is_unique(&value.ty) {
            if place.moved.is_empty() && place.shared.is_empty() {
                return self.emit_retain(&value, fctx);
            }
            return self.take_from_place(value, &place, fctx);
        }
        let Some(last_use) = place
            .last_use
            .filter(|last| operands_are_evaluated || !last.after_operands)
        else {
            return self.emit_retain(&value, fctx);
        };
        if !self.type_is_transferable(&value.ty, last_use.of_for_loop) {
            if let Some(paths) = self.closure_environments(&value.ty, &place, fctx) {
                fctx.mem.places.remove(&repr);
                return self.take_closures_if_safe(&place, &value.ty, paths, fctx);
            }
            return self.emit_retain(&value, fctx);
        }
        // The value is still valid here, but its place is empty.
        fctx.mem.places.remove(&repr);
        self.take_place(&place, &value.ty, fctx)
    }

    /// Takes the whole value out of `place`.
    fn take_place(&mut self, place: &ValuePlace, ty: &LType, fctx: &mut FnCtx) -> Value {
        if self.type_is_unique(ty) || !Self::is_boxed(place, fctx) {
            let ptr = self.place_ptr(place, fctx);
            let taken = self.take_part_of(place, &ptr, ty, fctx);
            self.note_moved(place, fctx);
            self.note_guards_emptied(place, fctx);
            return taken;
        }
        let Some(place) = Self::exact_place(place, fctx) else {
            let ptr = self.place_ptr(place, fctx);
            let llvm_ty = llvm_type(ty);
            let loaded = self.new_temp();
            fctx.lines
                .push(format!("  {loaded} = load {llvm_ty}, {llvm_ty}* {ptr}"));
            let value = Value {
                ty: ty.clone(),
                repr: Some(loaded),
            };
            return self.emit_retain(&value, fctx);
        };
        let (ptr, cells) = self.place_ptr_and_cells(&place, fctx);
        self.take_from_cells(&ptr, ty, &cells, fctx)
    }

    /// Loads the value in a slot that owns it and leaves zero there.
    pub(super) fn take_slot(&mut self, ptr: &str, ty: &LType, fctx: &mut FnCtx) -> Value {
        let llvm_ty = llvm_type(ty);
        let taken = self.new_temp();
        fctx.lines
            .push(format!("  {taken} = load {llvm_ty}, {llvm_ty}* {ptr}"));
        self.clear_slot(ptr, ty, fctx);
        Value {
            ty: ty.clone(),
            repr: Some(taken),
        }
    }

    /// `take_slot` for `ptr` in `place`. Behind a pointer from the caller, the owner of
    /// the place can read what is left there after a panic. Nobody reads a local that
    /// gave its value away, and one with a `drop` method keeps its parts.
    fn take_part_of(
        &mut self,
        place: &ValuePlace,
        ptr: &str,
        ty: &LType,
        fctx: &mut FnCtx,
    ) -> Value {
        if !place.root.indirect && place.root.ptr != BY_REF_RECEIVER {
            return self.take_slot(ptr, ty, fctx);
        }
        let llvm_ty = llvm_type(ty);
        let taken = self.new_temp();
        let mut lines = vec![format!("  {taken} = load {llvm_ty}, {llvm_ty}* {ptr}")];
        let emptied = self.push_emptied(ty, &taken, &mut lines);
        lines.push(format!("  store {llvm_ty} {emptied}, {llvm_ty}* {ptr}"));
        fctx.lines.extend(lines);
        Value {
            ty: ty.clone(),
            repr: Some(taken),
        }
    }

    fn clear_slot(&mut self, ptr: &str, ty: &LType, fctx: &mut FnCtx) {
        let llvm_ty = llvm_type(ty);
        fctx.lines.push(format!(
            "  store {llvm_ty} zeroinitializer, {llvm_ty}* {ptr}"
        ));
    }

    /// Takes the parts of `value` that move out of `place`, and copies the
    /// rest.
    fn take_from_place(&mut self, value: Value, place: &ValuePlace, fctx: &mut FnCtx) -> Value {
        if place.moved.contains(&Vec::new()) {
            return self.take_place(place, &value.ty, fctx);
        }
        if place.moved.is_empty() && place.shared.contains(&Vec::new()) {
            return self.share_place(place, &value.ty, fctx);
        }
        let llvm_ty = llvm_type(&value.ty);
        let mut rest = coerce_repr(&value, &value.ty);
        let mut parts: Vec<(Vec<String>, String, Value)> = Vec::new();
        for path in place.moved.iter().chain(&place.shared) {
            if parts.iter().any(|(taken, _, _)| path.starts_with(taken)) {
                continue;
            }
            // A generic function records the moves of all its instances.
            let Some((indices, ty)) = part_at(&value.ty, path) else {
                continue;
            };
            if !self.type_is_unique(&ty) {
                continue;
            }
            let mut part_place = place.clone();
            part_place.path.extend(&indices);
            let part = if place.moved.contains(path) {
                let ptr = self.place_ptr(&part_place, fctx);
                let part = self.take_part_of(&part_place, &ptr, &ty, fctx);
                self.note_guards_emptied(&part_place, fctx);
                part
            } else {
                self.share_place(&part_place, &ty, fctx)
            };
            let indices = indices
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let next = self.new_temp();
            fctx.lines.push(format!(
                "  {next} = insertvalue {llvm_ty} {rest}, {} zeroinitializer, {indices}",
                llvm_type(&ty)
            ));
            rest = next;
            parts.push((path.clone(), indices, part));
        }
        let rest = Value {
            ty: value.ty,
            repr: Some(rest),
        };
        let mut result = self.emit_retain(&rest, fctx);
        for (_, indices, part) in parts {
            let next = self.new_temp();
            fctx.lines.push(format!(
                "  {next} = insertvalue {llvm_ty} {}, {} {}, {indices}",
                coerce_repr(&result, &result.ty),
                llvm_type(&part.ty),
                coerce_repr(&part, &part.ty)
            ));
            result.repr = Some(next);
        }
        result
    }

    /// A second owner for the value in `place`. When the place has only an alias, the
    /// result is one too.
    fn share_place(&mut self, place: &ValuePlace, ty: &LType, fctx: &mut FnCtx) -> Value {
        let ptr = self.place_ptr(place, fctx);
        self.share_at(&ptr, ty, fctx)
    }

    /// [`Self::share_place`] for the value of type `ty` at the address `ptr`.
    pub(super) fn share_at(&mut self, ptr: &str, ty: &LType, fctx: &mut FnCtx) -> Value {
        let llvm_ty = llvm_type(ty);
        let loaded = self.new_temp();
        let mut lines = Vec::new();
        self.push_share_drop_flags(ty, ptr, &mut lines);
        lines.push(format!("  {loaded} = load {llvm_ty}, {llvm_ty}* {ptr}"));
        let copy = self.push_share(ty, &loaded, &mut lines);
        fctx.lines.extend(lines);
        Value {
            ty: ty.clone(),
            repr: Some(copy),
        }
    }

    /// An owner for `value`, which can be a name for a value that something else owns.
    pub(super) fn keep_value(&mut self, value: &Value, fctx: &mut FnCtx) -> Value {
        let repr = coerce_repr(value, &value.ty);
        let mut lines = Vec::new();
        let copy = self.push_second_owner(GlueKind::Keep, &value.ty, &repr, &mut lines);
        fctx.lines.extend(lines);
        Value {
            ty: value.ty.clone(),
            repr: Some(copy),
        }
    }

    /// Whether a value of `ty` stores directly who has to end it, and a copy of the value
    /// does not: a drop flag, or the frame of a future.
    pub(super) fn has_drop_state(&self, ty: &LType) -> bool {
        match ty {
            LType::Async(_) => true,
            LType::Struct(_) if is_vec_type(ty) || is_box_type(ty) => false,
            LType::Struct(layout) => {
                let mut fields = layout.fields.iter();
                layout.drop_flag || fields.any(|field| self.has_drop_state(&field.ty))
            }
            LType::Enum(layout) => {
                let payloads = layout.variants.iter();
                let mut payloads = payloads.filter_map(|variant| variant.payload.as_ref());
                layout.drop_flag || payloads.any(|payload| self.has_drop_state(payload))
            }
            _ => false,
        }
    }

    /// A pointer to the storage of `place`.
    pub(super) fn place_ptr(&mut self, place: &ValuePlace, fctx: &mut FnCtx) -> String {
        self.place_ptr_and_cells(place, fctx).0
    }

    /// A pointer to the storage of `place`, and the cells of the boxes around
    /// it.
    fn place_ptr_and_cells(
        &mut self,
        place: &ValuePlace,
        fctx: &mut FnCtx,
    ) -> (String, Vec<String>) {
        let mut ptr = self.local_ptr(&place.root, fctx);
        let mut ty = place.root.ty.clone();
        let mut cells = Vec::new();
        for (position, steps) in place.path.split(|step| *step == BOX_STEP).enumerate() {
            if position > 0 {
                let contents = self
                    .box_contents(&ty)
                    .expect("a place goes through the types of its value");
                let (typed, raw) = self.cell_of(&ptr, &ty, &contents, fctx);
                cells.push(raw);
                (ptr, ty) = (typed, contents);
            }
            if steps.is_empty() {
                continue;
            }
            let llvm_ty = llvm_slot_type(&ty);
            let mut indices = String::new();
            for step in steps {
                indices.push_str(&format!(", i32 {step}"));
                if let Some(part) = self.part_type(&ty, *step) {
                    ty = part;
                }
            }
            let part = self.new_temp();
            fctx.lines.push(format!(
                "  {part} = getelementptr inbounds {llvm_ty}, {llvm_ty}* {ptr}, i32 0{indices}"
            ));
            ptr = part;
        }
        (ptr, cells)
    }

    /// Remembers that a local gave its whole value away.
    fn note_moved(&mut self, place: &ValuePlace, fctx: &mut FnCtx) {
        if place.path.is_empty() && !place.root.indirect {
            fctx.mem.empty_slots.insert(place.root.ptr.clone());
        }
    }

    /// Records that `repr` was read from `local` by the expression `node`.
    pub(super) fn track_local(
        &mut self,
        node: ir::NodeId,
        local: &Local,
        repr: &str,
        fctx: &mut FnCtx,
    ) {
        let last_use = self.last_uses.of_expr(node);
        let starts_last_use = last_use.is_some() || self.last_uses.starts_at(node);
        let can_transfer = starts_last_use && Self::owns_slot(local, fctx);
        if !can_transfer && !self.type_has_shared(&local.ty) {
            return;
        }
        let moved = self.moved_parts(node, local, fctx);
        let shared = self.shared_parts(node, local, fctx);
        fctx.mem.places.insert(
            repr.to_string(),
            ValuePlace {
                root: local.clone(),
                path: Vec::new(),
                moved,
                shared,
                last_use: last_use.filter(|_| can_transfer),
                can_transfer: can_transfer && !ends_as_a_whole(&local.ty),
            },
        );
    }

    /// The value of `local` for the environment of the closure `node`, which
    /// captures it.
    pub(super) fn capture_local(
        &mut self,
        node: ir::NodeId,
        name: &str,
        local: &Local,
        fctx: &mut FnCtx,
    ) -> Value {
        let moved = self.moved_parts(node, local, fctx);
        let moves = moved.contains(&vec![name.to_string()]);
        let takes = if self.type_is_unique(&local.ty) {
            moves
        } else {
            self.last_uses.captures(node, name)
                && Self::owns_slot(local, fctx)
                && self.type_is_transferable(&local.ty, false)
        };
        if takes {
            let place = ValuePlace {
                root: local.clone(),
                path: Vec::new(),
                moved: MovedParts::new(),
                shared: MovedParts::new(),
                last_use: None,
                can_transfer: false,
            };
            return self.take_place(&place, &local.ty, fctx);
        }
        let value = self.load_local(local, fctx);
        self.emit_retain(&value, fctx)
    }

    /// The value of `local`, without a reference of its own.
    pub(super) fn load_local(&mut self, local: &Local, fctx: &mut FnCtx) -> Value {
        let llvm_ty = llvm_slot_type(&local.ty);
        let ptr = self.local_ptr(local, fctx);
        let repr = self.new_temp();
        fctx.lines
            .push(format!("  {repr} = load {llvm_ty}, {llvm_ty}* {ptr}"));
        Value {
            ty: local.ty.clone(),
            repr: Some(repr),
        }
    }

    /// Whether the function may leave the slot of `local` empty. A binding that
    /// stands for a part of a matched value has no slot of its own.
    pub(super) fn owns_slot(local: &Local, fctx: &FnCtx) -> bool {
        let alias = fctx.mem.aliases.get(&local.ptr);
        local.ptr == BY_REF_RECEIVER
            || alias.is_some_and(|alias| alias.can_take)
            || fctx.drop_scopes.iter().any(|scope| {
                scope
                    .locals
                    .values()
                    .chain(&scope.bindings)
                    .any(|slot| slot.ptr == local.ptr)
            })
    }

    pub(super) fn moved_parts(&self, node: ir::NodeId, root: &Local, fctx: &FnCtx) -> MovedParts {
        // The caller owns what a borrowed slot holds. A move out of it only
        // gives this function a reference of its own.
        if fctx.mem.borrowed_slots.contains(&root.ptr)
            && !fctx.mem.reference_slots.contains(&root.ptr)
        {
            return MovedParts::new();
        }
        self.program
            .ownership
            .moves
            .get(&node)
            .cloned()
            .unwrap_or_default()
    }

    /// See [`Ownership::shares`].
    fn shared_parts(&self, node: ir::NodeId, root: &Local, fctx: &FnCtx) -> MovedParts {
        if fctx.mem.borrowed_slots.contains(&root.ptr) {
            return MovedParts::new();
        }
        let shares = &self.program.ownership.shares;
        shares.get(&node).cloned().unwrap_or_default()
    }

    /// The part of `value` in the LLVM field `index`. `node` is the expression
    /// that names it, when there is one.
    pub(super) fn extract_part(
        &mut self,
        value: &Value,
        index: usize,
        ty: &LType,
        node: Option<ir::NodeId>,
        fctx: &mut FnCtx,
    ) -> Value {
        let mut repr = self.new_temp();
        fctx.lines.push(format!(
            "  {repr} = extractvalue {} {}, {index}",
            llvm_type(&value.ty),
            coerce_repr(value, &value.ty)
        ));
        if handle_index(&value.ty) == Some(index) {
            repr = self.emit_handle_id(&repr, fctx);
            if is_map_handle(&value.ty) {
                // The program can give the number to another thread.
                fctx.lines
                    .push(format!("  call void @aic_rt_map_expose(i64 {repr})"));
            }
        }
        self.track_part(value, &repr, index, ty, node, fctx);
        Value {
            ty: ty.clone(),
            repr: Some(repr),
        }
    }

    /// Records that `repr` is the part of `value` that `index` leads to.
    pub(super) fn track_part(
        &mut self,
        value: &Value,
        repr: &str,
        index: usize,
        ty: &LType,
        node: Option<ir::NodeId>,
        fctx: &mut FnCtx,
    ) {
        let place = value
            .repr
            .as_ref()
            .and_then(|value| fctx.mem.places.get(value));
        if let Some(place) = place {
            let step = part_name(&value.ty, index);
            let path_end = node.and_then(|node| self.last_uses.of_expr(node));
            let mut part = ValuePlace {
                root: place.root.clone(),
                path: place.path.clone(),
                last_use: place.last_use.or(path_end).filter(|_| place.can_transfer),
                can_transfer: place.can_transfer && !ends_as_a_whole(ty),
                moved: parts_behind(&place.moved, step.as_ref()),
                shared: parts_behind(&place.shared, step.as_ref()),
            };
            part.path.push(index);
            if let Some(node) = node {
                part.moved.extend(self.moved_parts(node, &part.root, fctx));
                part.shared
                    .extend(self.shared_parts(node, &part.root, fctx));
            }
            fctx.mem.places.insert(repr.to_string(), part);
        }
        let borrowed = value.repr.as_ref().and_then(|r| fctx.mem.borrowed.get(r));
        if let Some(owners) = borrowed.cloned() {
            fctx.mem.borrowed.insert(repr.to_string(), owners);
        }
    }

    /// Makes whoever keeps `value` take it out of its place.
    pub(super) fn move_out(&mut self, value: &Value, fctx: &mut FnCtx) {
        if let Some(place) = value
            .repr
            .as_ref()
            .and_then(|repr| fctx.mem.places.get_mut(repr))
        {
            place.moved.insert(Vec::new());
        }
    }

    /// The runtime closed the handle `value` (or gave it up): its owner must
    /// not close it again.
    pub(super) fn consume_argument(&mut self, value: &Value, fctx: &mut FnCtx) {
        if fctx.terminated {
            return;
        }
        if let Some(position) = innermost_temp(fctx, value) {
            let temp = fctx
                .drop_scopes
                .last_mut()
                .expect("a function has a drop scope")
                .temps
                .remove(position);
            self.note_disowned_temp(&temp, fctx);
            if let Some(slot) = &temp.slot {
                self.clear_slot(slot, &temp.ty, fctx);
            }
            return;
        }
        let place = value
            .repr
            .as_ref()
            .and_then(|repr| fctx.mem.places.get(repr))
            .filter(|place| place.moved.contains(&Vec::new()))
            .cloned();
        if let Some(place) = place {
            let ptr = self.place_ptr(&place, fctx);
            self.clear_slot(&ptr, &value.ty, fctx);
            self.note_moved(&place, fctx);
            self.note_guards_emptied(&place, fctx);
        }
    }

    /// Closes the handle with the id `id`, which `value` holds, for a call
    /// that asks for it: the owner is left without a handle, and copies of it
    /// in other threads have nothing left to close. Returns the status.
    pub(super) fn emit_handle_close(
        &mut self,
        close_fn: &str,
        value: &Value,
        id: &str,
        fctx: &mut FnCtx,
    ) -> String {
        self.declare_runtime("declare i64 @aic_rt_handle_close(i64, i64 (i64)*)");
        let status = self.new_temp();
        fctx.lines.push(format!(
            "  {status} = call i64 @aic_rt_handle_close(i64 {id}, i64 (i64)* @{close_fn})"
        ));
        self.consume_argument(value, fctx);
        status
    }

    /// A handle that the program builds from an id, `Map { handle: id }`, is
    /// an alias: the program does not say who owns the resource.
    pub(super) fn literal_handle(&mut self, value: Value, fctx: &mut FnCtx) -> Value {
        self.map_handle(value, fctx, Self::push_handle_alias)
    }

    fn map_handle(
        &mut self,
        value: Value,
        fctx: &mut FnCtx,
        change: impl FnOnce(&mut Self, &str, &mut Vec<String>) -> String,
    ) -> Value {
        let (Some(index), Some(repr)) = (handle_index(&value.ty), value.repr.clone()) else {
            return value;
        };
        let llvm_ty = llvm_type(&value.ty);
        let handle = self.new_temp();
        let mut lines = vec![format!(
            "  {handle} = extractvalue {llvm_ty} {repr}, {index}"
        )];
        let changed = change(self, &handle, &mut lines);
        let result = self.new_temp();
        lines.push(format!(
            "  {result} = insertvalue {llvm_ty} {repr}, i64 {changed}, {index}"
        ));
        fctx.lines.extend(lines);
        Value {
            ty: value.ty,
            repr: Some(result),
        }
    }

    /// The two runtime calls that std uses to say who owns a resource:
    /// `aic_*_own_handle_intrinsic(h)` returns `h` as the owner, and
    /// `aic_conc_detach_intrinsic(h)` takes a channel, lock or task from its owner.
    /// It returns the id for the values that share the object from then on, which
    /// have to be made with the other call: one for each kind of them.
    pub(super) fn gen_handle_builtin_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        let detach = match name {
            "aic_conc_own_handle_intrinsic"
            | "aic_net_own_handle_intrinsic"
            | "aic_proc_own_handle_intrinsic"
            | "aic_secret_own_handle_intrinsic"
            | "aic_tls_own_handle_intrinsic" => false,
            "aic_conc_detach_intrinsic" => true,
            _ => return None,
        };
        let [arg] = args else {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                format!("{name} expects one argument"),
                self.file,
                span,
            ));
            return Some(None);
        };
        let Some(value) = self.gen_expr_with_expected(arg, expected_ty.filter(|_| !detach), fctx)
        else {
            return Some(None);
        };
        let handle_and_close = match handle_leaf(&value.ty) {
            // Nothing takes an object from the values that share it.
            None if !detach => handle_index(&value.ty).map(|index| (index, "")),
            None => counted_handle(&value.ty).map(|counted| (0, counted.end_fn)),
            found => found,
        };
        let Some((index, close_fn)) = handle_and_close else {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "{name} expects a resource handle, found '{}'",
                    render_type(&value.ty)
                ),
                self.file,
                arg.span,
            ));
            return Some(None);
        };
        if !detach {
            let value = self.own_value(value, fctx);
            let owner = self.map_handle(value, fctx, |generator, handle, lines| {
                generator.push_for_valid_handle(handle, "and", !HANDLE_ALIAS_BIT, lines)
            });
            return Some(Some(owner));
        }
        let is_counted = counted_handle(&value.ty).is_some();
        let value = if is_counted {
            self.own_value(value, fctx)
        } else {
            value
        };
        let handle = self.new_temp();
        fctx.lines.push(format!(
            "  {handle} = extractvalue {} {}, {index}",
            llvm_type(&value.ty),
            coerce_repr(&value, &value.ty)
        ));
        let id = self.emit_handle_id(&handle, fctx);
        if is_counted {
            // The count of this value stays with the object, and the caller makes
            // an owner out of the id.
            return Some(Some(Value {
                ty: LType::Int,
                repr: Some(id),
            }));
        }
        self.declare_runtime("declare void @aic_rt_handle_detach(i64, i64 (i64)*)");
        fctx.lines.push(format!(
            "  call void @aic_rt_handle_detach(i64 {id}, i64 (i64)* @{close_fn})"
        ));
        self.consume_argument(&value, fctx);
        Some(Some(Value {
            ty: LType::Int,
            repr: Some(id),
        }))
    }

    /// The address of a local. A pattern binding that holds a handle stands
    /// for a part of the matched value: its slot holds the address of the part.
    pub(super) fn local_ptr(&mut self, local: &Local, fctx: &mut FnCtx) -> String {
        if !local.indirect {
            return local.ptr.clone();
        }
        let llvm_ty = llvm_slot_type(&local.ty);
        let ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {ptr} = load {llvm_ty}*, {llvm_ty}** {}",
            local.ptr
        ));
        ptr
    }

    /// Whether a pattern binds a name of type `ty` to the matched value itself
    /// instead of a copy.
    pub(super) fn binds_in_place(&mut self, ty: &LType) -> bool {
        self.type_is_unique(ty)
    }

    /// A slot for the address of a value of type `ty`, see `local_ptr`.
    pub(super) fn alloc_address_slot(&mut self, ty: &LType, fctx: &mut FnCtx) -> String {
        let address = LType::Ref {
            is_mutable: false,
            target: Box::new(ty.clone()),
        };
        self.alloc_binding_slot(&address, fctx)
    }

    /// Whether `value` was read from known storage.
    pub(super) fn has_place(&self, value: &Value, fctx: &FnCtx) -> bool {
        value
            .repr
            .as_ref()
            .is_some_and(|repr| fctx.mem.places.contains_key(repr))
    }

    /// Stores the address of `value` in a slot of `alloc_address_slot`.
    pub(super) fn store_address(&mut self, value: Value, slot: &str, fctx: &mut FnCtx) {
        // A borrowed value without storage: a copy gets some.
        let value = if self.has_place(&value, fctx) {
            value
        } else {
            self.share_value(value, fctx)
        };
        let Some(place) = value
            .repr
            .as_ref()
            .and_then(|repr| fctx.mem.places.get(repr))
            .cloned()
        else {
            return;
        };
        if fctx.mem.borrowed_slots.contains(&place.root.ptr) {
            fctx.mem.borrowed_slots.insert(slot.to_string());
        }
        if fctx.mem.reference_slots.contains(&place.root.ptr) {
            fctx.mem.reference_slots.insert(slot.to_string());
        }
        let llvm_ty = llvm_slot_type(&value.ty);
        let ptr = self.place_ptr(&place, fctx);
        fctx.lines
            .push(format!("  store {llvm_ty}* {ptr}, {llvm_ty}** {slot}"));
    }

    /// Declares the pattern binding whose address is in `slot`.
    pub(super) fn bind_address(&mut self, name: &str, ty: LType, slot: String, fctx: &mut FnCtx) {
        fctx.vars.last_mut().expect("scope").insert(
            name.to_string(),
            Local {
                ty,
                ptr: slot,
                indirect: true,
            },
        );
        self.note_variable(name, None, fctx);
    }

    /// Opens a scope for code that runs conditionally or repeatedly.
    pub(super) fn open_region(&mut self, fctx: &mut FnCtx) {
        fctx.drop_scopes.push(DropScope {
            empty_before: Some(fctx.mem.empty_slots.clone()),
            ..DropScope::default()
        });
    }

    /// Opens a scope for the temporaries of code that always runs.
    pub(super) fn open_statement(&mut self, fctx: &mut FnCtx) {
        fctx.drop_scopes.push(DropScope::default());
    }

    /// Ends the scope of `open_region` or `open_statement`. The result is
    /// owned and belongs to no scope: store it, return it, or hand it on with
    /// `temp_value`.
    pub(super) fn close_region(&mut self, value: Option<Value>, fctx: &mut FnCtx) -> Option<Value> {
        let value = value.map(|value| self.own_value(value, fctx));
        self.close_region_around(value.as_ref(), fctx);
        value
    }

    /// Ends the scope of `open_region` or `open_statement`. The function owns
    /// `value`, which belongs to no scope.
    pub(super) fn close_region_around(&mut self, value: Option<&Value>, fctx: &mut FnCtx) {
        if !fctx.terminated {
            let index = fctx.drop_scopes.len().saturating_sub(1);
            self.emit_drops_around(value, index, fctx);
        }
        if let Some(before) = fctx.drop_scopes.pop().and_then(|scope| scope.empty_before) {
            // On the other path the slots were not emptied, or filled again.
            fctx.mem.empty_slots.retain(|slot| before.contains(slot));
        }
    }

    /// Releases what the scopes from the innermost one to `index` own. The
    /// function owns `value` meanwhile, which none of them has.
    pub(super) fn emit_drops_around(
        &mut self,
        value: Option<&Value>,
        index: usize,
        fctx: &mut FnCtx,
    ) {
        let is_empty = |scope: &DropScope| {
            scope.temps.is_empty() && scope.locals.is_empty() && scope.bindings.is_empty()
        };
        let value = value.filter(|_| !fctx.drop_scopes[index..].iter().all(is_empty));
        let values: Vec<Value> = value.cloned().into_iter().collect();
        self.while_owned(&values, fctx, |generator, fctx| {
            generator.emit_scope_drops_to_depth(index, fctx);
        });
    }

    /// Releases the temporaries of a scope, newest first.
    pub(super) fn emit_temp_releases(&mut self, temps: &[TempSlot], fctx: &mut FnCtx) {
        for temp in temps.iter().rev() {
            self.note_disowned_temp(temp, fctx);
            let repr = match &temp.slot {
                Some(slot) => {
                    let llvm_ty = llvm_type(&temp.ty);
                    let loaded = self.new_temp();
                    fctx.lines
                        .push(format!("  {loaded} = load {llvm_ty}, {llvm_ty}* {slot}"));
                    if fctx.async_poll_ctx.is_some() {
                        self.clear_slot(slot, &temp.ty, fctx);
                    }
                    loaded
                }
                None => temp.repr.clone(),
            };
            let value = Value {
                ty: temp.ty.clone(),
                repr: Some(repr),
            };
            self.emit_release(&value, fctx);
        }
    }

    /// Releases the value of a local at the end of its scope.
    pub(super) fn emit_local_release(&mut self, slot: &DropSlot, fctx: &mut FnCtx) {
        if !self.type_has_shared(&slot.ty) {
            return;
        }
        self.note_disowned(&slot.ptr, fctx);
        if fctx.mem.empty_slots.contains(&slot.ptr) {
            return;
        }
        let llvm_ty = llvm_type(&slot.ty);
        let loaded = self.new_temp();
        fctx.lines.push(format!(
            "  {loaded} = load {llvm_ty}, {llvm_ty}* {}",
            slot.ptr
        ));
        if fctx.async_poll_ctx.is_some() {
            self.clear_slot(&slot.ptr, &slot.ty, fctx);
        }
        let value = Value {
            ty: slot.ty.clone(),
            repr: Some(loaded),
        };
        self.emit_release(&value, fctx);
    }

    /// Turns the value in the slot `ptr`, which belongs to something else, into
    /// a copy with references of its own.
    pub(super) fn retain_slot(&mut self, ptr: &str, ty: &LType, fctx: &mut FnCtx) {
        if !self.type_has_shared(ty) {
            return;
        }
        let llvm_ty = llvm_type(ty);
        let loaded = self.new_temp();
        fctx.lines
            .push(format!("  {loaded} = load {llvm_ty}, {llvm_ty}* {ptr}"));
        let value = Value {
            ty: ty.clone(),
            repr: Some(loaded),
        };
        let copy = self.emit_retain(&value, fctx);
        if copy.repr != value.repr {
            fctx.lines.push(format!(
                "  store {llvm_ty} {}, {llvm_ty}* {ptr}",
                coerce_repr(&copy, ty)
            ));
        }
    }

    /// Stores the owned `value` in the place `ptr` and releases what was there.
    pub(super) fn emit_replace(&mut self, ptr: &str, value: &Value, ty: &LType, fctx: &mut FnCtx) {
        let llvm_ty = llvm_slot_type(ty);
        let shared = self.type_has_shared(ty);
        let old = self.new_temp();
        if shared {
            fctx.lines
                .push(format!("  {old} = load {llvm_ty}, {llvm_ty}* {ptr}"));
        }
        fctx.lines.push(format!(
            "  store {llvm_ty} {}, {llvm_ty}* {ptr}",
            slot_repr(value, ty)
        ));
        if shared {
            let old = Value {
                ty: ty.clone(),
                repr: Some(old),
            };
            self.emit_release(&old, fctx);
        }
    }

    /// The arguments that have to hand over a local for a tail call, which runs
    /// after the cleanup of the caller's locals: every handle the function owns
    /// must be one of them. `None` when the call has to come first.
    pub(super) fn tail_call_handovers(
        &mut self,
        args: &[ir::Expr],
        params: &[LType],
        fctx: &FnCtx,
    ) -> Option<BTreeSet<usize>> {
        let mut handovers = BTreeSet::new();
        if !params.iter().any(|ty| self.type_may_be_unique(ty)) {
            return Some(handovers);
        }
        for scope in &fctx.drop_scopes {
            if scope.temps.iter().any(|temp| self.type_is_unique(&temp.ty)) {
                return None;
            }
            for slot in scope.locals.values().chain(&scope.bindings) {
                if fctx.mem.empty_slots.contains(&slot.ptr) || !self.type_is_unique(&slot.ty) {
                    continue;
                }
                handovers.insert(args.iter().position(|arg| {
                    matches!(&arg.kind, ir::ExprKind::Var(name)
                        if find_local(&fctx.vars, name)
                            .is_some_and(|local| local.ptr == slot.ptr))
                })?);
            }
        }
        Some(handovers)
    }

    /// Whether a value of `ty` can refer to a resource handle: it holds one,
    /// or a closure or `dyn` value that may hold one.
    fn type_may_be_unique(&mut self, ty: &LType) -> bool {
        self.type_contains(ty, Content::PossiblyUnique, &mut BTreeSet::new())
            || self.type_is_counted(ty)
    }

    /// Whether a value of `ty` is or holds a sender, a receiver or a lock.
    pub(super) fn type_is_counted(&mut self, ty: &LType) -> bool {
        self.type_contains(ty, Content::Counted, &mut BTreeSet::new())
    }

    /// What the function with the LLVM name `llvm_name` does with its
    /// parameters. A function without an entry takes all of them.
    pub(super) fn modes_of(&self, llvm_name: &str) -> &[ParamMode] {
        self.fn_symbols
            .get(llvm_name)
            .map_or(&[], |symbol| self.modes_of_symbol(*symbol))
    }

    pub(super) fn modes_of_symbol(&self, symbol: ir::SymbolId) -> &[ParamMode] {
        let calls = &self.program.ownership.calls;
        calls.get(&symbol).map_or(&[], Vec::as_slice)
    }

    /// Whether a function value with the result `ret` borrows a parameter of type `ty`: the
    /// result has no storage, so it cannot hold the argument. The call, the body of a closure
    /// and the adapter of a named function all ask this. A value whose end a program can see
    /// goes over in any case: one with a single owner, and one with a channel, a lock, a
    /// closure or a `dyn` value in it. `DataAnalysis::lends` has the same rule.
    pub(super) fn callback_borrows(&mut self, ty: &LType, ret: &LType) -> bool {
        !self.program.ownership.counts_every_copy
            && self.type_has_shared(ty)
            && !self.type_has_shared(ret)
            && !self.type_may_be_unique(ty)
    }

    /// Releases the parameter `name` of a wrapper, which owns it, after a call
    /// of a function that only borrows it.
    pub(super) fn push_param_release(&mut self, ty: &LType, name: &str, lines: &mut Vec<String>) {
        if self.type_has_shared(ty) {
            self.push_release(ty, name, lines);
        }
    }

    /// The same for a value that `push_owned_value` was told about.
    pub(super) fn push_owned_release(&mut self, ty: &LType, repr: &str, lines: &mut Vec<String>) {
        lines.push(unwind::disown(repr));
        self.push_param_release(ty, repr, lines);
    }

    /// Calls a function that borrows `params`, which the caller of this wrapper
    /// handed over, and releases them after `call`. `result` is the owned value
    /// that `call` leaves in a register.
    pub(super) fn push_borrowing_call(
        &mut self,
        call: String,
        result: Option<(&LType, &str)>,
        params: &[(LType, String)],
        lines: &mut Vec<String>,
    ) {
        for (ty, name) in params.iter().rev() {
            self.push_owned_value(ty, name, lines);
        }
        lines.push(call);
        if params.is_empty() {
            return;
        }
        if let Some((ty, repr)) = result {
            self.push_owned_value(ty, repr, lines);
        }
        for (ty, name) in params {
            self.push_owned_release(ty, name, lines);
        }
        if let Some((_, repr)) = result {
            lines.push(unwind::disown(repr));
        }
    }

    /// The operands for a call of `callee`, whose arguments are all evaluated.
    /// `modes` tells which ones the function takes over. The others stay
    /// valid until the call returns: a temporary waits for the end of the
    /// statement, and so does the value of a local that is used for the last
    /// time here. `receiver` is the address of a `&mut self` receiver, which
    /// is the first value.
    pub(super) fn call_operands(
        &mut self,
        values: Vec<(Value, LType)>,
        callee: Option<ir::SymbolId>,
        modes: &[ParamMode],
        receiver: Option<&str>,
        fctx: &mut FnCtx,
    ) -> Vec<String> {
        self.take_operands(values, callee, modes, receiver, fctx).0
    }

    /// The operands of `call_operands`, and the values among them that the
    /// function takes over. No scope has them any more. Code between this and the
    /// call that can panic runs in `while_owned`.
    pub(super) fn take_operands(
        &mut self,
        values: Vec<(Value, LType)>,
        callee: Option<ir::SymbolId>,
        modes: &[ParamMode],
        receiver: Option<&str>,
        fctx: &mut FnCtx,
    ) -> (Vec<String>, Vec<Value>) {
        let is_borrowed = |index: usize| modes.get(index) == Some(&ParamMode::Use);
        // The places that change or become empty before the call returns.
        let mut unstable = Vec::new();
        let mut receiver_is_known = true;
        for (index, (value, _)) in values.iter().enumerate() {
            let is_receiver = index == 0 && receiver.is_some();
            if is_receiver || (!is_borrowed(index) && self.leaves_place(value, fctx)) {
                let places = self.owners_of(value, fctx);
                receiver_is_known &= !is_receiver || places.is_some();
                unstable.extend(places.unwrap_or_default());
            }
        }
        let mut operands = Vec::with_capacity(values.len());
        let mut taken = Vec::new();
        for (index, (value, param)) in values.into_iter().enumerate() {
            if let (0, Some(receiver)) = (index, receiver) {
                operands.push(format!("{}* {receiver}", llvm_slot_type(&param)));
            } else if is_borrowed(index) {
                let is_stable = receiver_is_known
                    && self.owners_of(&value, fctx).is_some_and(|places| {
                        let changes =
                            |place: &ValuePlace| unstable.iter().any(|other| place.overlaps(other));
                        !places.iter().any(changes)
                    });
                let value = self.borrowed_argument(value, is_stable, fctx);
                operands.push(slot_operand(&value, &param));
            } else if modes.get(index) == Some(&ParamMode::Count) && self.type_is_counted(&value.ty)
            {
                // The value stays here for as long as without the copy.
                let copy = self.emit_retain(&value, fctx);
                operands.push(slot_operand(&copy, &param));
                taken.push(copy);
            } else {
                let value = self.owned_argument(value, callee, index, fctx);
                operands.push(slot_operand(&value, &param));
                taken.push(value);
            }
        }
        (operands, taken)
    }

    /// Whether whoever keeps `value` may take it, or a part of it, out of its
    /// place once all operands are evaluated.
    fn leaves_place(&mut self, value: &Value, fctx: &FnCtx) -> bool {
        let Some(place) = known_place(value, fctx) else {
            return false;
        };
        if self.type_is_unique(&value.ty) {
            return !place.moved.is_empty();
        }
        // A sibling borrow must survive either outcome of a conditional take.
        place.last_use.is_some_and(|last_use| {
            self.type_is_transferable(&value.ty, last_use.of_for_loop)
                || self.closure_environments(&value.ty, place, fctx).is_some()
        })
    }

    /// An argument that the callee only uses. It is passed as it is when its
    /// owner certainly keeps it during the call (`is_stable`), and gets a
    /// second owner here otherwise.
    fn borrowed_argument(&mut self, value: Value, is_stable: bool, fctx: &mut FnCtx) -> Value {
        let is_literal = |repr: &String| fctx.mem.literals.contains(repr);
        if fctx.terminated
            || !self.type_has_shared(&value.ty)
            || innermost_temp(fctx, &value).is_some()
            || value.repr.as_ref().is_none_or(is_literal)
        {
            return value;
        }
        if !is_stable {
            let copy = self.emit_retain(&value, fctx);
            return self.temp_value(copy, fctx);
        }
        // A stable borrow needs no new owner. End a last use here only if we
        // can transfer it outright. A conditional take would copy on failure.
        // A channel or lock stays open to the end of the scope.
        let last_use = known_place(&value, fctx).and_then(|place| place.last_use);
        if last_use.is_some_and(|last| self.type_is_transferable(&value.ty, last.of_for_loop))
            && !self.type_is_counted(&value.ty)
        {
            let value = self.own_operand(value, fctx);
            return self.temp_value(value, fctx);
        }
        value
    }

    /// The operand for the parameter `index` of the function `callee`, which
    /// owns it. When the result refers to the argument, a temporary stays
    /// here, so that it outlives the call.
    fn owned_argument(
        &mut self,
        value: Value,
        callee: Option<ir::SymbolId>,
        index: usize,
        fctx: &mut FnCtx,
    ) -> Value {
        let is_viewed = callee
            .and_then(|callee| self.program.ownership.functions.get(&callee))
            .is_some_and(|summary| summary.viewed.contains(&index));
        if is_viewed && innermost_temp(fctx, &value).is_some() && self.type_is_unique(&value.ty) {
            self.emit_retain(&value, fctx)
        } else {
            self.own_operand(value, fctx)
        }
    }

    /// A temporary with a reference of its own to a value that may be
    /// borrowed.
    pub(super) fn share_value(&mut self, value: Value, fctx: &mut FnCtx) -> Value {
        let value = self.own_value(value, fctx);
        self.temp_value(value, fctx)
    }

    /// A slot that outlives a suspension: in the frame of an `async` function,
    /// on the stack otherwise.
    pub(super) fn alloc_binding_slot(&mut self, ty: &LType, fctx: &mut FnCtx) -> String {
        let Some(ctx) = fctx.async_poll_ctx.as_mut() else {
            return self.alloc_entry_slot(ty, fctx);
        };
        // A `()` slot is one byte, as `Bool`'s is one bit.
        let slot_ty = if *ty == LType::Unit {
            LType::UInt8
        } else {
            ty.clone()
        };
        ctx.spill_types.push(slot_ty);
        let index = ctx.spill_types.len() - 1;
        let (spill_llvm, spill_ptr) = (ctx.spill_llvm.clone(), ctx.spill_ptr.clone());
        let placeholder = ctx.dispatch_placeholder.clone();
        let ptr = self.new_temp();
        // The entry block dominates every resume point.
        let position = fctx
            .lines
            .iter()
            .position(|line| *line == placeholder)
            .expect("the entry block of a poll function ends with its dispatch");
        fctx.lines.insert(
            position,
            format!(
                "  {ptr} = getelementptr inbounds {spill_llvm}, {spill_llvm}* {spill_ptr}, i32 0, i32 {index}"
            ),
        );
        ptr
    }

    /// Storage for a temporary `&mut self` receiver, which the method updates
    /// in place. `release_temporary_receiver` takes the value back.
    pub(super) fn temporary_receiver_storage(&mut self, value: Value, fctx: &mut FnCtx) -> String {
        let value = self.own_value(value, fctx);
        // An argument can suspend.
        let slot = self.alloc_binding_slot(&value.ty, fctx);
        fctx.lines.push(format!(
            "  store {}, {}* {slot}",
            slot_operand(&value, &value.ty),
            llvm_slot_type(&value.ty)
        ));
        self.note_owned_binding(&value.ty, &slot, fctx);
        slot
    }

    pub(super) fn release_temporary_receiver(
        &mut self,
        receiver: Option<(String, LType)>,
        fctx: &mut FnCtx,
    ) {
        let Some((slot, ty)) = receiver.filter(|(_, ty)| self.type_has_shared(ty)) else {
            return;
        };
        let llvm_ty = llvm_type(&ty);
        let loaded = self.new_temp();
        self.note_disowned(&slot, fctx);
        fctx.lines
            .push(format!("  {loaded} = load {llvm_ty}, {llvm_ty}* {slot}"));
        if fctx.async_poll_ctx.is_some() {
            self.clear_slot(&slot, &ty, fctx);
        }
        let value = Value {
            ty,
            repr: Some(loaded),
        };
        self.temp_value(value, fctx);
    }

    /// Declares a parameter whose value stays with the caller.
    pub(super) fn bind_borrowed_slot(
        &mut self,
        name: &str,
        ty: LType,
        ptr: String,
        fctx: &mut FnCtx,
    ) {
        fctx.mem.borrowed_slots.insert(ptr.clone());
        let local = Local {
            ty,
            ptr,
            indirect: false,
        };
        let scope = fctx.vars.last_mut().expect("scope");
        scope.insert(name.to_string(), local);
    }

    /// Whether the value of `expr` stays valid when the current function ends:
    /// a literal, or a parameter that belongs to the caller, or a part of one.
    /// `DataAnalysis::outlives_frame` in the ownership pass has the same rule.
    pub(super) fn outlives_frame(expr: &ir::Expr, fctx: &FnCtx) -> bool {
        match &expr.kind {
            ir::ExprKind::String(_) => true,
            ir::ExprKind::Var(name) => find_local(&fctx.vars, name)
                .is_some_and(|local| fctx.mem.borrowed_slots.contains(&local.ptr)),
            ir::ExprKind::FieldAccess { base, .. } => {
                !matches!(base.kind, ir::ExprKind::String(_)) && Self::outlives_frame(base, fctx)
            }
            _ => false,
        }
    }

    /// Declares a local that the innermost scope releases.
    pub(super) fn bind_owned_slot(&mut self, name: &str, ty: LType, ptr: String, fctx: &mut FnCtx) {
        if self.type_has_shared(&ty) {
            self.note_owned_binding(&ty, &ptr, fctx);
            fctx.drop_scopes
                .last_mut()
                .expect("a function has a drop scope")
                .bindings
                .push(DropSlot {
                    ty: ty.clone(),
                    ptr: ptr.clone(),
                });
        }
        fctx.vars.last_mut().expect("scope").insert(
            name.to_string(),
            Local {
                ty,
                ptr,
                indirect: false,
            },
        );
    }

    /// Replaces the value of a local with the owned `value` and releases the
    /// old one.
    pub(super) fn assign_local(&mut self, local: &Local, value: &Value, fctx: &mut FnCtx) {
        if fctx.terminated {
            return;
        }
        let ptr = self.local_ptr(local, fctx);
        self.emit_replace(&ptr, value, &local.ty, fctx);
        fctx.mem.empty_slots.remove(&local.ptr);
    }

    /// Releases what the hidden item of `for _ in items` holds, before the
    /// body runs: `$for_discard_item(item, iter)`.
    pub(super) fn gen_for_discard_item_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let [item, _] = args else {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "`for _` item discard expects two arguments",
                self.file,
                span,
            ));
            return None;
        };
        self.release_for_item(item, fctx);
        Some(Value {
            ty: LType::Unit,
            repr: None,
        })
    }

    /// Empties the two places of a `for _` loop that own the current item: the
    /// hidden binding `aic_for_item_<id>` and the field `item` of the hidden
    /// step `aic_for_step_<id>` (see `desugar_for_iter` in the parser).
    fn release_for_item(&mut self, item: &ir::Expr, fctx: &mut FnCtx) {
        let ir::ExprKind::Var(item_name) = &item.kind else {
            return;
        };
        let item = find_local(&fctx.vars, item_name);
        if item
            .as_ref()
            .is_some_and(|item| fctx.mem.aliases.contains_key(&item.ptr))
        {
            // The items stay where they are.
            return;
        }
        if let Some(local) = item.filter(|local| !local.indirect) {
            self.release_place(&local.ptr, &local.ty, fctx);
        }
        let step_name = item_name.replace("aic_for_item_", "aic_for_step_");
        let Some(step) = find_local(&fctx.vars, &step_name) else {
            return;
        };
        if fctx.mem.aliases.contains_key(&step.ptr) {
            // The step borrows from the list. An item in a `Box` still has an owner here.
            return;
        }
        let LType::Struct(layout) = &step.ty else {
            return;
        };
        let Some(index) = layout.fields.iter().position(|field| field.name == "item") else {
            return;
        };
        let field_ptr = self.new_temp();
        let step_ty = llvm_type(&step.ty);
        fctx.lines.push(format!(
            "  {field_ptr} = getelementptr inbounds {step_ty}, {step_ty}* {}, i32 0, i32 {index}",
            step.ptr
        ));
        self.release_place(&field_ptr, &layout.fields[index].ty, fctx);
    }

    /// Releases the value stored at `ptr` before its scope ends and leaves an
    /// empty value there.
    fn release_place(&mut self, ptr: &str, ty: &LType, fctx: &mut FnCtx) {
        if self.type_has_shared(ty) {
            let held = self.take_slot(ptr, ty, fctx);
            self.emit_release(&held, fctx);
        }
    }

    /// Whether evaluating `expr` can assign to a local of the enclosing
    /// function: it contains an assignment, calls a `&mut self` method, makes a
    /// `RefMut`, or makes a closure that captured one.
    pub(super) fn expr_may_assign(&mut self, expr: &ir::Expr) -> bool {
        if let Some(known) = self.assigning_exprs.get(&expr.node) {
            return *known;
        }
        let result = match &expr.kind {
            ir::ExprKind::Call {
                callee,
                args,
                symbol,
                ..
            } => {
                self.calls_mutable_receiver(callee, *symbol)
                    || self.expr_may_assign(callee)
                    || args.iter().any(|arg| self.expr_may_assign(arg))
            }
            ir::ExprKind::StructInit { fields, .. } => fields
                .iter()
                .any(|(_, value, _)| self.expr_may_assign(value)),
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.expr_may_assign(lhs) || self.expr_may_assign(rhs)
            }
            // Whoever gets the reference can assign through it.
            ir::ExprKind::Borrow { mutable: true, .. } => true,
            ir::ExprKind::Var(_) | ir::ExprKind::Closure { .. } => {
                self.last_uses.hands_on_mutable_reference(expr.node)
            }
            ir::ExprKind::Unary { expr, .. }
            | ir::ExprKind::Borrow { expr, .. }
            | ir::ExprKind::Await { expr }
            | ir::ExprKind::Try { expr }
            | ir::ExprKind::FieldAccess { base: expr, .. } => self.expr_may_assign(expr),
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.expr_may_assign(cond)
                    || self.block_may_assign(then_block)
                    || self.block_may_assign(else_block)
            }
            ir::ExprKind::Match { expr, arms } => {
                self.expr_may_assign(expr)
                    || arms.iter().any(|arm| {
                        arm.guard
                            .as_ref()
                            .is_some_and(|guard| self.expr_may_assign(guard))
                            || self.expr_may_assign(&arm.body)
                    })
            }
            ir::ExprKind::While { cond, body, .. } => {
                self.expr_may_assign(cond) || self.block_may_assign(body)
            }
            ir::ExprKind::Loop { body, .. }
            | ir::ExprKind::UnsafeBlock { block: body }
            | ir::ExprKind::Block { block: body } => self.block_may_assign(body),
            ir::ExprKind::Break { expr, .. } => {
                expr.as_ref().is_some_and(|expr| self.expr_may_assign(expr))
            }
            ir::ExprKind::Return { expr } => {
                expr.as_ref().is_some_and(|expr| self.expr_may_assign(expr))
            }
            _ => false,
        };
        self.assigning_exprs.insert(expr.node, result);
        result
    }

    fn calls_mutable_receiver(&self, callee: &ir::Expr, symbol: Option<ir::SymbolId>) -> bool {
        symbol.is_some_and(|symbol| self.mutable_receiver_symbols.contains(&symbol))
            || self.calls_mutable_receiver_by_name(callee)
    }

    fn calls_mutable_receiver_by_name(&self, callee: &ir::Expr) -> bool {
        let ir::ExprKind::FieldAccess { field, .. } = &callee.kind else {
            return false;
        };
        let suffix = format!("::{field}");
        self.mutable_receiver_fns
            .iter()
            .any(|name| name.ends_with(&suffix))
    }

    fn block_may_assign(&mut self, block: &ir::Block) -> bool {
        block.stmts.iter().any(|stmt| match stmt {
            ir::Stmt::Assign { .. } => true,
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => self.expr_may_assign(expr),
            ir::Stmt::Return { expr, .. } => {
                expr.as_ref().is_some_and(|expr| self.expr_may_assign(expr))
            }
        }) || block
            .tail
            .as_ref()
            .is_some_and(|tail| self.expr_may_assign(tail))
    }

    /// The operand hazard for the operands of `expr` (see `MemCtx`). A path
    /// such as `p.items` has none: its whole value gets the copy.
    pub(super) fn operand_hazard(&mut self, expr: &ir::Expr) -> bool {
        match &expr.kind {
            ir::ExprKind::Call { callee, args, .. } => {
                self.expr_may_assign(callee) || args.iter().any(|arg| self.expr_may_assign(arg))
            }
            ir::ExprKind::StructInit { fields, .. } => fields
                .iter()
                .any(|(_, value, _)| self.expr_may_assign(value)),
            // The left operand is used up before the right one runs.
            ir::ExprKind::Binary {
                op: BinOp::And | BinOp::Or,
                ..
            } => false,
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.expr_may_assign(lhs) || self.expr_may_assign(rhs)
            }
            // Only the guards run between the matched value and its last use.
            ir::ExprKind::Match { arms, .. } => arms.iter().any(|arm| {
                arm.guard
                    .as_ref()
                    .is_some_and(|guard| self.expr_may_assign(guard))
            }),
            _ => false,
        }
    }
}

/// Whether `expr` names a variable or a part of one.
pub(super) fn is_place_expr(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Var(_) => true,
        ir::ExprKind::Try { expr } | ir::ExprKind::FieldAccess { base: expr, .. } => {
            is_place_expr(expr)
        }
        _ => false,
    }
}

/// The name the ownership pass uses for the LLVM field `index` of `ty`.
fn part_name(ty: &LType, index: usize) -> Option<String> {
    if index == BOX_STEP {
        return Some(DEREF_FIELD.to_string());
    }
    match ty {
        LType::Struct(layout) => layout.fields.get(index).map(|field| field.name.clone()),
        LType::Enum(layout) => layout
            .variants
            .get(index.checked_sub(1)?)
            .map(|variant| format!("{}.0", variant.name)),
        _ => None,
    }
}

/// The LLVM field indices and the type of the part of `ty` at `path`. A path never goes into
/// an enum: a payload moves together with the enum around it (`path_of_fields` in
/// `src/ownership.rs`), so nobody has to look at the number of the enum here.
fn part_at(ty: &LType, path: &[String]) -> Option<(Vec<usize>, LType)> {
    let mut indices = Vec::new();
    let mut current = ty.clone();
    for step in path {
        let (index, part) = match &current {
            LType::Struct(layout) => {
                let index = layout.fields.iter().position(|field| field.name == *step)?;
                (index, layout.fields[index].ty.clone())
            }
            _ => {
                let is_payload = step.contains('.');
                assert!(
                    !is_payload,
                    "internal error: '{step}' moves without its enum"
                );
                return None;
            }
        };
        indices.push(index);
        current = part;
    }
    Some((indices, current))
}

/// Runs `call` unless `ptr` is null, once per function. The check is in generated
/// code, so that the optimizer can remove the release of a value that moved
/// away.
/// Whether generated code changes reference counts itself.
const INLINE_COUNTS: &str = "@aic_mem_inline_counts = internal constant i1 true";

/// Leaves every count to the runtime, which can then check each block, or whose
/// block layout the generated code does not know (the host of a wasm module).
pub(super) fn count_in_runtime(llvm_ir: &str) -> String {
    llvm_ir.replacen(INLINE_COUNTS, &INLINE_COUNTS.replace("true", "false"), 1)
}

fn push_unless_null(ptr: &str, call: &str, lines: &mut Vec<String>) {
    lines.push(format!("  %is_null = icmp eq i8* {ptr}, null"));
    lines.push("  br i1 %is_null, label %return, label %counted".to_string());
    lines.push("counted:".to_string());
    lines.push(format!("  {call}"));
    lines.push("  br label %return".to_string());
    lines.push("return:".to_string());
}

/// For type lookups that cannot fail with a diagnostic of their own.
fn no_span() -> crate::span::Span {
    crate::span::Span::new(0, 0)
}

fn known_place<'f>(value: &Value, fctx: &'f FnCtx) -> Option<&'f ValuePlace> {
    fctx.mem.places.get(value.repr.as_ref()?)
}

/// Position of `value` among the temporaries of the innermost scope.
pub(super) fn innermost_temp(fctx: &FnCtx, value: &Value) -> Option<usize> {
    let repr = value.repr.as_ref()?;
    fctx.drop_scopes
        .last()?
        .temps
        .iter()
        .rposition(|temp| temp.repr == *repr && temp.ty == value.ty)
}

/// Moves the stack slots of a function to its entry block. A slot anywhere
/// else would take new stack space every time control passes it, so a long
/// loop would run out of stack.
pub(super) fn hoist_allocas(lines: &mut Vec<String>) {
    let is_alloca = |line: &String| line.starts_with("  %") && line.contains(" = alloca ");
    let mut body = std::mem::take(lines).into_iter();
    lines.extend(body.next());
    let (slots, rest): (Vec<_>, Vec<_>) = body.partition(is_alloca);
    lines.extend(slots);
    lines.extend(rest);
}

/// Index of the drop flag in the LLVM struct of `ty`, for a user type with a
/// `Drop` impl.
pub(super) fn drop_flag_index(ty: &LType) -> Option<usize> {
    match ty {
        LType::Struct(layout) if layout.drop_flag => Some(layout.fields.len()),
        LType::Enum(layout) if layout.drop_flag => Some(layout.variants.len() + 1),
        _ => None,
    }
}
