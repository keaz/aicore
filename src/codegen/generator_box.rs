//! `Box[T]`: one value on the heap (`std/box.liy`).
//!
//! A box is a pointer to a *cell*: a counted block with a value of type `T`,
//! like the environment of a closure. In LLVM it is a struct with one integer,
//! so a type that contains itself through a box has a finite layout.
//!
//! A second owner of a box is one more reference to the same cell. So whoever
//! changes a cell or takes the value out of it has to be its only owner:
//!
//! - A change goes through [`Generator::own_cell`], which gives the box a cell
//!   of its own first (as a `Vec` gets a buffer of its own).
//! - Taking the value out checks the counts of all cells on the way when the
//!   program runs, and makes a second owner of the value if one of them is
//!   shared (see [`Generator::take_from_cells`]).
//!
//! A unique value (ADR 0002) has one owner by itself, so its box has one, too.
//!
//! A box without a cell is only in a place that a panic left empty. The read of
//! one is a panic too, see [`Generator::panic_if_empty`].

use super::generator_memory::{llvm_size_of, BOX_STEP};
use super::*;
use crate::ast::BOX_CELL_FIELD;

/// The function that panics for an empty place, see `panic_if_empty`.
pub(crate) const PANIC_OF_EMPTY_PLACE: &str = "aic_mem_panic_empty";
/// Looks at a place, and calls it.
pub(crate) const PANIC_IF_EMPTY: &str = "aic_mem_panic_if_empty";
/// What the read of a place says whose value a panic took away.
const EMPTY_PLACE: &str = "empty_place: an earlier panic left this place without a value";

/// Whether `ty` is the std `Box[T]`.
pub(super) fn is_box_type(ty: &LType) -> bool {
    matches!(ty, LType::Struct(layout)
        if matches!(layout.fields.as_slice(), [field] if field.name == BOX_CELL_FIELD))
}

/// The start of the names of the functions that give a box a cell of its own before a
/// change. The cost model counts a `detach` for them (`src/cost/events.rs`).
pub(crate) const BOX_OWN: &str = "aic_mem_box_own_";

impl<'a> Generator<'a> {
    /// The type of the value in a box of type `ty`. `None` for other types.
    pub(super) fn box_contents(&mut self, ty: &LType) -> Option<LType> {
        let LType::Struct(layout) = ty else {
            return None;
        };
        if !is_box_type(ty) {
            return None;
        }
        let contents = extract_generic_args(&layout.repr)?.first()?.clone();
        self.parse_type_repr(&contents, crate::span::Span::new(0, 0))
    }

    /// The type of the part that `step` of a value path leads to.
    pub(super) fn part_type(&mut self, ty: &LType, step: usize) -> Option<LType> {
        if step == BOX_STEP {
            return self.box_contents(ty);
        }
        match ty {
            LType::Struct(layout) => layout.fields.get(step).map(|field| field.ty.clone()),
            LType::Enum(layout) => layout.variants.get(step.checked_sub(1)?)?.payload.clone(),
            _ => None,
        }
    }

    /// `box.new_box(value)`.
    pub(super) fn gen_new_box_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let [arg] = args else {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "aic_box_new_intrinsic expects one argument",
                self.file,
                span,
            ));
            return None;
        };
        let expected = expected_ty.filter(|ty| is_box_type(ty)).cloned();
        let expected = expected.or_else(|| {
            let ret = self.fn_sigs.get("aic_box_new_intrinsic")?.ret.clone();
            is_box_type(&ret).then_some(ret)
        });
        let contents = expected.as_ref().and_then(|ty| self.box_contents(ty));
        let value = self.gen_expr_with_expected(arg, contents.as_ref(), fctx)?;
        let value = match &contents {
            Some(contents) => self.coerce_value_to_expected(value, contents, arg.span, fctx)?,
            None => value,
        };
        let ty = match expected {
            Some(ty) => ty,
            None => self.parse_type_repr(&format!("Box[{}]", render_type(&value.ty)), span)?,
        };
        if contents.is_some_and(|contents| contents != value.ty) || !is_box_type(&ty) {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "a '{}' cannot hold a value of type '{}'",
                    render_type(&ty),
                    render_type(&value.ty)
                ),
                self.file,
                arg.span,
            ));
            return None;
        }
        let value = self.own_operand(value, fctx);
        Some(self.new_box(&value, &ty, fctx))
    }

    /// A new box of type `ty` that owns the owned `value`.
    pub(super) fn new_box(&mut self, value: &Value, ty: &LType, fctx: &mut FnCtx) -> Value {
        let contents = slot_repr(value, &value.ty);
        let repr = self.push_new_box(ty, &value.ty, &contents, &mut fctx.lines);
        let result = Value {
            ty: ty.clone(),
            repr: Some(repr),
        };
        self.temp_value(result, fctx)
    }

    /// `new_box` for a function that the compiler makes.
    pub(super) fn push_new_box(
        &mut self,
        ty: &LType,
        contents: &LType,
        value: &str,
        lines: &mut Vec<String>,
    ) -> String {
        let cell = self.push_owned_box(contents, value, lines);
        let [address, repr] = [(); 2].map(|()| self.new_temp());
        lines.extend([
            format!("  {address} = ptrtoint i8* {cell} to i64"),
            format!(
                "  {repr} = insertvalue {} undef, i64 {address}, 0",
                llvm_type(ty)
            ),
        ]);
        repr
    }

    /// The value in the box `value`, which stays there. `node` is the
    /// expression `*value`, when there is one.
    pub(super) fn open_box(
        &mut self,
        value: &Value,
        node: Option<ir::NodeId>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let contents = self.box_contents(&value.ty)?;
        if contents == LType::Unit {
            return Some(Value {
                ty: contents,
                repr: None,
            });
        }
        let cell = self.new_temp();
        fctx.lines.push(format!(
            "  {cell} = extractvalue {} {}, 0",
            llvm_type(&value.ty),
            coerce_repr(value, &value.ty)
        ));
        let (ptr, raw) = self.cell_ptr(&cell, &contents, fctx);
        self.panic_if_empty(&raw, span, fctx);
        let llvm_ty = llvm_slot_type(&contents);
        let repr = self.new_temp();
        fctx.lines
            .push(format!("  {repr} = load {llvm_ty}, {llvm_ty}* {ptr}"));
        self.track_part(value, &repr, BOX_STEP, &contents, node, fctx);
        Some(Value {
            ty: contents,
            repr: Some(repr),
        })
    }

    /// The pointers to the cell at the address `cell`, typed and as `i8*`.
    pub(super) fn cell_ptr(
        &mut self,
        cell: &str,
        contents: &LType,
        fctx: &mut FnCtx,
    ) -> (String, String) {
        let [raw, typed] = [(); 2].map(|()| self.new_temp());
        fctx.lines.extend([
            format!("  {raw} = inttoptr i64 {cell} to i8*"),
            format!(
                "  {typed} = bitcast i8* {raw} to {}*",
                llvm_slot_type(contents)
            ),
        ]);
        (typed, raw)
    }

    /// The address of the value in the box at `ptr`, for a read, and that of its
    /// cell.
    pub(super) fn cell_of(
        &mut self,
        ptr: &str,
        box_ty: &LType,
        contents: &LType,
        fctx: &mut FnCtx,
    ) -> (String, String) {
        // A box is a struct with the address of its cell.
        let [slot, address] = [(); 2].map(|()| self.new_temp());
        let llvm_ty = llvm_type(box_ty);
        fctx.lines.extend([
            format!("  {slot} = bitcast {llvm_ty}* {ptr} to i64*"),
            format!("  {address} = load i64, i64* {slot}"),
        ]);
        self.cell_ptr(&address, contents, fctx)
    }

    /// The address of the value in the box at `ptr`, for a change: the box gets
    /// a cell of its own first when it shares one.
    pub(super) fn own_cell(
        &mut self,
        ptr: &str,
        box_ty: &LType,
        contents: &LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> String {
        let (_, raw) = self.cell_of(ptr, box_ty, contents, fctx);
        self.panic_if_empty(&raw, span, fctx);
        let own = self.own_cell_fn(contents);
        let llvm_ty = llvm_slot_type(contents);
        let box_llvm = llvm_type(box_ty);
        let [slot, cell] = [(); 2].map(|()| self.new_temp());
        fctx.lines.extend([
            format!(
                "  {slot} = getelementptr inbounds {box_llvm}, {box_llvm}* {ptr}, i32 0, i32 0"
            ),
            format!("  {cell} = call {llvm_ty}* @{own}(i64* {slot})"),
        ]);
        cell
    }

    /// Panics when `ptr`, the `i8*` in a box, a closure or a `dyn` value, is
    /// null. No value of the program has a null there. A place has one after its
    /// value went into a call that panicked, and before the place got the new
    /// value: a `drop` method and whoever opens the lock again can read it.
    pub(super) fn panic_if_empty(&mut self, ptr: &str, span: crate::span::Span, fctx: &mut FnCtx) {
        let place = self.panic_place(span, fctx);
        self.push_panic_if_empty(ptr, &place, &mut fctx.lines);
    }

    /// Panics when `payload` comes from an empty place and the address in it shows the
    /// variant of the enum `ty`: the enum would have the other variant. `has_payload` tells
    /// whether the enum gets this payload at all; without it, the enum always does.
    pub(super) fn panic_if_empty_payload(
        &mut self,
        ty: &LType,
        (payload_ty, payload): (&LType, &str),
        has_payload: Option<&str>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) {
        if enum_layout::variant_without_address(&llvm_type(ty)).is_none() {
            return;
        }
        let Some(path) = address_in(payload_ty) else {
            return;
        };
        let mut address = self.new_temp();
        let indices: Vec<_> = path.iter().map(usize::to_string).collect();
        fctx.lines.push(format!(
            "  {address} = extractvalue {} {payload}, {}",
            llvm_type(payload_ty),
            indices.join(", ")
        ));
        let owner = path[..path.len() - 1].iter();
        let owner = owner.fold(payload_ty, |ty, index| match ty {
            LType::Struct(layout) => &layout.fields[*index].ty,
            _ => unreachable!("only a struct has parts with an address"),
        });
        if is_box_type(owner) {
            let cell = std::mem::replace(&mut address, self.new_temp());
            fctx.lines
                .push(format!("  {address} = inttoptr i64 {cell} to i8*"));
        }
        if let Some(has_payload) = has_payload {
            let found = std::mem::replace(&mut address, self.new_temp());
            fctx.lines.push(format!(
                "  {address} = select i1 {has_payload}, i8* {found}, i8* inttoptr (i64 1 to i8*)"
            ));
        }
        self.panic_if_empty(&address, span, fctx);
    }

    /// `panic_if_empty` for a function that the compiler makes, which has no
    /// place in the program.
    pub(super) fn push_panic_if_empty(
        &mut self,
        ptr: &str,
        place: &PanicPlace,
        lines: &mut Vec<String>,
    ) {
        self.define_panic_if_empty();
        lines.push(format!(
            "  call void @aic_mem_panic_if_empty(i8* {ptr}, {place})"
        ));
    }

    fn define_panic_if_empty(&mut self) {
        if !self.null_checked_fns.insert("aic_mem_panic_if_empty") {
            return;
        }
        let (bytes, len_with_nul) = escape_c_string_bytes(EMPTY_PLACE);
        let len = len_with_nul - 1;
        self.globals.push(format!(
            "@aic_mem_empty_place = private unnamed_addr constant [{len_with_nul} x i8] c\"{bytes}\""
        ));
        self.deferred_fn_defs.push(
            [
                "define internal void @aic_mem_panic_if_empty(i8* %ptr, i64 %line, i64 %column, i8* %file) alwaysinline {",
                "entry:",
                "  %is_empty = icmp eq i8* %ptr, null",
                "  br i1 %is_empty, label %empty, label %full",
                "empty:",
                "  call void @aic_mem_panic_empty(i64 %line, i64 %column, i8* %file)",
                "  unreachable",
                "full:",
                "  ret void",
                "}",
            ]
            .map(str::to_string)
            .into(),
        );
        self.deferred_fn_defs.push(vec![
            "define internal void @aic_mem_panic_empty(i64 %line, i64 %column, i8* %file) noinline cold {"
                .to_string(),
            "entry:".to_string(),
            format!(
                "  %text = getelementptr inbounds [{len_with_nul} x i8], [{len_with_nul} x i8]* @aic_mem_empty_place, i64 0, i64 0"
            ),
            format!(
                "  call void @aic_rt_panic(i8* %text, i64 {len}, i64 {len}, i64 %line, i64 %column, i8* %file)"
            ),
            "  unreachable".to_string(),
            "}".to_string(),
        ]);
    }

    /// `define T* @own(i64* %slot)`: the cell of the box in `%slot`, which
    /// nobody else has.
    fn own_cell_fn(&mut self, contents: &LType) -> String {
        let key = format!("own {contents:?}");
        if let Some(name) = self.memory_ops_globals.get(&key) {
            return name.clone();
        }
        let name = format!("{BOX_OWN}{}", self.memory_ops_globals.len());
        self.memory_ops_globals.insert(key, name.clone());
        self.extern_decls
            .insert("declare i8* @aic_rt_box_alloc(i64, i8*)".to_string());
        self.define_own();
        let ops = self.box_ops_operand(contents);
        let llvm_ty = llvm_slot_type(contents);
        let mut lines = vec![
            format!("define internal {llvm_ty}* @{name}(i64* %slot) {{"),
            "entry:".to_string(),
            "  %address = load i64, i64* %slot".to_string(),
            "  %cell = inttoptr i64 %address to i8*".to_string(),
            format!("  %typed = bitcast i8* %cell to {llvm_ty}*"),
            "  %is_own = call i1 @aic_mem_own(i8* %cell)".to_string(),
            "  br i1 %is_own, label %own, label %shared".to_string(),
            "own:".to_string(),
            format!("  ret {llvm_ty}* %typed"),
            "shared:".to_string(),
        ];
        // The two cells own a map or a value with a `drop` method together.
        self.push_share_drop_flags(contents, "%typed", &mut lines);
        lines.push(format!("  %v = load {llvm_ty}, {llvm_ty}* %typed"));
        let copy = self.push_share(contents, "%v", &mut lines);
        lines.extend([
            format!(
                "  %new = call i8* @aic_rt_box_alloc(i64 {}, i8* {ops})",
                llvm_size_of(&llvm_ty)
            ),
            format!("  %new_typed = bitcast i8* %new to {llvm_ty}*"),
            format!("  store {llvm_ty} {copy}, {llvm_ty}* %new_typed"),
            "  %new_address = ptrtoint i8* %new to i64".to_string(),
            "  store i64 %new_address, i64* %slot".to_string(),
        ]);
        self.push_shared_release("%cell", &mut lines);
        lines.extend([format!("  ret {llvm_ty}* %new_typed"), "}".to_string()]);
        self.deferred_fn_defs.push(lines);
        name
    }

    /// Takes the value at `ptr` out of its place, which is in all of `cells`.
    /// A cell with another owner keeps it, and the result is a second owner.
    pub(super) fn take_from_cells(
        &mut self,
        ptr: &str,
        ty: &LType,
        cells: &[String],
        fctx: &mut FnCtx,
    ) -> Value {
        self.define_is_unshared();
        let mut is_own = String::new();
        for cell in cells {
            let unshared = self.new_temp();
            fctx.lines.push(format!(
                "  {unshared} = call i1 @aic_mem_is_unshared(i8* {cell})"
            ));
            if is_own.is_empty() {
                is_own = unshared;
                continue;
            }
            let all = self.new_temp();
            fctx.lines
                .push(format!("  {all} = and i1 {is_own}, {unshared}"));
            is_own = all;
        }
        self.take_if(ptr, ty, &is_own, fctx)
    }

    /// Takes the value at `ptr` out of its place if `is_own`, an `i1`, is true.
    /// The result is a second owner otherwise.
    pub(super) fn take_if(
        &mut self,
        ptr: &str,
        ty: &LType,
        is_own: &str,
        fctx: &mut FnCtx,
    ) -> Value {
        let take = self.take_fn(ty);
        let llvm_ty = llvm_type(ty);
        let taken = self.new_temp();
        fctx.lines.push(format!(
            "  {taken} = call {llvm_ty} @{take}({llvm_ty}* {ptr}, i1 {is_own})"
        ));
        Value {
            ty: ty.clone(),
            repr: Some(taken),
        }
    }

    /// `define T @take(T* %slot, i1 %is_own)`: what the slot has when
    /// `%is_own`, which leaves it empty ([`Self::push_emptied`]), and a second owner of it otherwise.
    fn take_fn(&mut self, ty: &LType) -> String {
        let key = format!("take {ty:?}");
        if let Some(name) = self.memory_ops_globals.get(&key) {
            return name.clone();
        }
        let name = format!("aic_mem_box_take_{}", self.memory_ops_globals.len());
        self.memory_ops_globals.insert(key, name.clone());
        let llvm_ty = llvm_type(ty);
        let lines = vec![
            format!("define internal {llvm_ty} @{name}({llvm_ty}* %slot, i1 %is_own) {{"),
            "entry:".to_string(),
            format!("  %v = load {llvm_ty}, {llvm_ty}* %slot"),
        ];
        self.finish_take(ty, "%is_own", lines);
        name
    }

    /// Both the owner check and the closure check decide whether the caller
    /// may take the value `%v` just loaded from `%slot`. Only a successful
    /// transfer can empty the slot before scope cleanup.
    pub(super) fn finish_take(&mut self, ty: &LType, can_take: &str, mut lines: Vec<String>) {
        let llvm_ty = llvm_type(ty);
        lines.extend([
            format!("  br i1 {can_take}, label %own, label %shared"),
            "own:".to_string(),
        ]);
        let emptied = self.push_emptied(ty, "%v", &mut lines);
        lines.extend([
            format!("  store {llvm_ty} {emptied}, {llvm_ty}* %slot"),
            format!("  ret {llvm_ty} %v"),
            "shared:".to_string(),
        ]);
        let copy = self.push_retain(ty, "%v", &mut lines);
        lines.extend([format!("  ret {llvm_ty} {copy}"), "}".to_string()]);
        self.deferred_fn_defs.push(lines);
    }

    /// `define i1 @aic_mem_is_unshared(i8* %ptr)`: whether the block has one
    /// reference. It asks the runtime when several threads could see the block.
    fn define_is_unshared(&mut self) {
        self.define_owner_check("aic_mem_is_unshared", "aic_rt_is_unique");
    }

    /// `define i1 @aic_mem_own(i8* %ptr)`: the same, before a change of the block.
    /// Nobody else may have a block around it.
    pub(super) fn define_own(&mut self) {
        self.define_owner_check("aic_mem_own", "aic_rt_own");
    }

    fn define_owner_check(&mut self, name: &'static str, runtime: &str) {
        if !self.null_checked_fns.insert(name) {
            return;
        }
        self.define_inline_counts();
        self.extern_decls
            .insert(format!("declare i64 @{runtime}(i8*)"));
        self.deferred_fn_defs.push(
            [
                &format!("define internal i1 @{name}(i8* %ptr) {{"),
                "entry:",
                "  %inline = load i1, i1* @aic_mem_inline_counts",
                "  br i1 %inline, label %read, label %call",
                "read:",
                "  %header = getelementptr inbounds i8, i8* %ptr, i64 -16",
                "  %slot = bitcast i8* %header to i64*",
                // Another thread can change the count of a shared block.
                "  %count = load atomic i64, i64* %slot unordered, align 8",
                "  %is_one = icmp eq i64 %count, 1",
                "  br i1 %is_one, label %own, label %other",
                "own:",
                "  ret i1 true",
                "other:",
                &format!("  %is_last = icmp eq i64 %count, {}", i64::MIN + 1),
                "  br i1 %is_last, label %call, label %shared",
                "shared:",
                "  ret i1 false",
                "call:",
                &format!("  %unique = call i64 @{runtime}(i8* %ptr)"),
                "  %is_unique = icmp ne i64 %unique, 0",
                "  ret i1 %is_unique",
                "}",
            ]
            .map(str::to_string)
            .into(),
        );
    }
}
