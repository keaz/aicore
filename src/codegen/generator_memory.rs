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
//! In an `async` function temporaries live in the frame, because a register
//! does not survive a suspension. A frame slot is zero unless it owns a value,
//! and releasing a zeroed value does nothing, so dropping a suspended frame
//! can release all of them.

use super::*;

const ELEM_OPS_TYPE: &str = "{ void (i8*)*, void (i8*)*, void (i8*, i8*)* }";
const BOX_OPS_TYPE: &str = "{ void (i8*)*, i8* (i8*)* }";
/// Field of `{ i8* fn, i8* env }` that points to the closure environment.
const FN_VALUE_ENV_INDEX: usize = 1;
/// Field of `{ i8* data, i8* vtable }` that points to the boxed value.
const DYN_VALUE_DATA_INDEX: usize = 0;

/// The bits of a `Vec`'s `cap` word that hold the capacity
/// (`AIC_RT_VEC_CAP_MASK` in the runtime).
pub(super) const VEC_CAPACITY_MASK: i64 = (1 << 40) - 1;

/// An owned temporary of a [`DropScope`].
#[derive(Debug, Clone)]
pub(super) struct TempSlot {
    pub(super) ty: LType,
    pub(super) repr: String,
    /// Index of the frame slot that holds the value, in an `async` function.
    pub(super) spill: Option<usize>,
}

/// Memory-management state of the function being generated.
#[derive(Debug, Clone, Default)]
pub(super) struct MemCtx {
    /// An operand evaluated later can assign to a local, so a value read from
    /// a local now needs a reference of its own.
    pub(super) operand_hazard: bool,
    /// Locals of an `async` function whose resource moved away, until
    /// `flush_async_moves` records it in the frame.
    pub(super) async_moves: Vec<ir::SymbolId>,
    /// While the moves of an initializer are marked: the types that can take
    /// over a local, one entry for the new value and one for each call around
    /// the name. A local is moved when every entry has a type that can hold it.
    /// Empty: every named local is moved.
    pub(super) move_targets: Vec<Vec<LType>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum GlueKind {
    Retain,
    Release,
    Clone,
}

impl GlueKind {
    fn name(self) -> &'static str {
        match self {
            GlueKind::Retain => "retain",
            GlueKind::Release => "release",
            GlueKind::Clone => "clone",
        }
    }
}

/// The size of a slot of LLVM type `llvm_ty`, as a constant expression.
pub(super) fn llvm_size_of(llvm_ty: &str) -> String {
    format!("ptrtoint ({llvm_ty}* getelementptr ({llvm_ty}, {llvm_ty}* null, i64 1) to i64)")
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

impl<'a> Generator<'a> {
    /// Whether a value of `ty` holds a drop cell, its own or that of a part it
    /// stores directly.
    pub(super) fn type_has_drop_cell(&self, ty: &LType) -> bool {
        match ty {
            LType::Struct(layout) => {
                layout.drop_cell
                    || layout
                        .fields
                        .iter()
                        .any(|field| self.type_has_drop_cell(&field.ty))
            }
            LType::Enum(layout) => {
                layout.drop_cell
                    || layout
                        .variants
                        .iter()
                        .filter_map(|variant| variant.payload.as_ref())
                        .any(|payload| self.type_has_drop_cell(payload))
            }
            _ => false,
        }
    }

    /// Whether a value of `ty` holds a counted heap block.
    pub(super) fn type_has_shared(&self, ty: &LType) -> bool {
        match ty {
            LType::String | LType::Fn(_) | LType::DynTrait(_) => true,
            LType::Struct(layout) => {
                layout.drop_cell
                    || is_vec_type(ty)
                    || layout
                        .fields
                        .iter()
                        .any(|field| self.type_has_shared(&field.ty))
            }
            LType::Enum(layout) => {
                layout.drop_cell
                    || layout
                        .variants
                        .iter()
                        .filter_map(|variant| variant.payload.as_ref())
                        .any(|payload| self.type_has_shared(payload))
            }
            _ => false,
        }
    }

    /// Whether a value of `ty` holds a resource handle or a future, which has
    /// a single owner (ADR 0001, rule 5).
    pub(super) fn type_holds_handle(&mut self, ty: &LType, span: crate::span::Span) -> bool {
        self.type_holds_handle_at(ty, span, 0)
    }

    fn type_holds_handle_at(&mut self, ty: &LType, span: crate::span::Span, depth: usize) -> bool {
        if matches!(ty, LType::Async(_)) || resource_drop_action_for_type(ty).is_some() {
            return true;
        }
        // A type can only contain itself through a `Vec`, `Fn` or `dyn`.
        if depth > 32 {
            return false;
        }
        match ty {
            LType::Struct(layout) if is_vec_type(ty) => {
                match self.vec_element_type(&layout.repr, span) {
                    Some(elem) => self.type_holds_handle_at(&elem, span, depth + 1),
                    None => false,
                }
            }
            LType::Struct(layout) => layout
                .fields
                .iter()
                .any(|field| self.type_holds_handle_at(&field.ty, span, depth + 1)),
            LType::Enum(layout) => layout
                .variants
                .iter()
                .filter_map(|variant| variant.payload.as_ref())
                .any(|payload| self.type_holds_handle_at(payload, span, depth + 1)),
            _ => false,
        }
    }

    /// Gives the type a drop cell when it has a `Drop` impl and no resource
    /// handle: its `drop` runs once, for the last copy of a value.
    pub(super) fn with_drop_cell(&mut self, mut ty: LType, span: crate::span::Span) -> LType {
        if self.drop_impl_method_for_type(&ty).is_none() || self.type_holds_handle(&ty, span) {
            return ty;
        }
        match &mut ty {
            LType::Struct(layout) => layout.drop_cell = true,
            LType::Enum(layout) => layout.drop_cell = true,
            _ => {}
        }
        ty
    }

    fn vec_element_type(&mut self, vec_repr: &str, span: crate::span::Span) -> Option<LType> {
        let elem = extract_generic_args(vec_repr)?.first()?.clone();
        self.parse_type_repr(&elem, span)
    }

    fn declare_runtime(&mut self, decl: &str) {
        if !self.extern_decls.contains(decl) {
            self.extern_decls.insert(decl.to_string());
        }
    }

    /// Adds a reference to every counted block `value` holds.
    pub(super) fn emit_retain(&mut self, value: &Value, fctx: &mut FnCtx) {
        self.emit_count_change(GlueKind::Retain, value, fctx);
    }

    /// Drops the references `value` holds.
    pub(super) fn emit_release(&mut self, value: &Value, fctx: &mut FnCtx) {
        self.emit_count_change(GlueKind::Release, value, fctx);
    }

    fn emit_count_change(&mut self, kind: GlueKind, value: &Value, fctx: &mut FnCtx) {
        let Some(repr) = value.repr.clone() else {
            return;
        };
        if self.type_has_shared(&value.ty) {
            let mut lines = Vec::new();
            self.push_count_change(kind, &value.ty, &repr, &mut lines);
            fctx.lines.extend(lines);
        }
    }

    /// Emits the retain or release of `repr`, inline for a single block and
    /// through the type's glue function otherwise.
    fn push_count_change(
        &mut self,
        kind: GlueKind,
        ty: &LType,
        repr: &str,
        lines: &mut Vec<String>,
    ) {
        let llvm_ty = llvm_type(ty);
        match ty {
            LType::String => {
                let ptr = self.new_temp();
                lines.push(format!("  {ptr} = extractvalue {llvm_ty} {repr}, 0"));
                self.push_block_count_change(kind, &ptr, false, lines);
            }
            LType::Fn(_) | LType::DynTrait(_) => {
                let ptr = self.new_temp();
                let index = if matches!(ty, LType::Fn(_)) {
                    FN_VALUE_ENV_INDEX
                } else {
                    DYN_VALUE_DATA_INDEX
                };
                lines.push(format!("  {ptr} = extractvalue {llvm_ty} {repr}, {index}"));
                self.push_block_count_change(kind, &ptr, true, lines);
            }
            _ => {
                let glue = self.memory_glue(kind, ty);
                lines.push(format!("  call void @{glue}({llvm_ty} {repr})"));
            }
        }
    }

    fn push_block_count_change(
        &mut self,
        kind: GlueKind,
        ptr: &str,
        type_erased: bool,
        lines: &mut Vec<String>,
    ) {
        match (kind, type_erased) {
            (GlueKind::Retain, _) => {
                self.declare_runtime("declare void @aic_rt_retain(i8*)");
                lines.push(format!("  call void @aic_rt_retain(i8* {ptr})"));
            }
            (_, true) => {
                self.declare_runtime("declare void @aic_rt_box_release(i8*)");
                lines.push(format!("  call void @aic_rt_box_release(i8* {ptr})"));
            }
            (_, false) => {
                self.declare_runtime("declare void @aic_rt_release(i8*, void (i8*)*)");
                lines.push(format!(
                    "  call void @aic_rt_release(i8* {ptr}, void (i8*)* null)"
                ));
            }
        }
    }

    /// The function that retains, releases or deep-copies a value of `ty`,
    /// generated on first use.
    pub(super) fn memory_glue(&mut self, kind: GlueKind, ty: &LType) -> String {
        let key = (kind, format!("{ty:?}"));
        if let Some(name) = self.memory_glue_fns.get(&key) {
            return name.clone();
        }
        let name = format!("aic_mem_{}_{}", kind.name(), self.memory_glue_fns.len());
        self.memory_glue_fns.insert(key, name.clone());
        let lines = match kind {
            GlueKind::Retain | GlueKind::Release => self.count_glue_body(kind, ty, &name),
            GlueKind::Clone => self.clone_glue_body(ty, &name),
        };
        self.deferred_fn_defs.push(lines);
        name
    }

    fn count_glue_body(&mut self, kind: GlueKind, ty: &LType, name: &str) -> Vec<String> {
        let llvm_ty = llvm_type(ty);
        let mut lines = vec![
            format!("define internal void @{name}({llvm_ty} %v) {{"),
            "entry:".to_string(),
        ];
        if is_vec_type(ty) {
            self.push_vec_count_glue(kind, ty, &mut lines);
            lines.push("  ret void".to_string());
            lines.push("}".to_string());
            return lines;
        }
        if let Some(cell_index) = drop_cell_index(ty) {
            let cell = self.new_temp();
            lines.push(format!(
                "  {cell} = extractvalue {llvm_ty} %v, {cell_index}"
            ));
            if kind == GlueKind::Retain {
                self.push_block_count_change(kind, &cell, false, &mut lines);
            } else {
                self.push_last_copy_drop(ty, &llvm_ty, &cell, cell_index, &mut lines);
            }
        }
        match ty {
            LType::String | LType::Fn(_) | LType::DynTrait(_) => {
                self.push_count_change(kind, ty, "%v", &mut lines);
            }
            LType::Struct(layout) => {
                for (index, field) in layout.fields.iter().enumerate() {
                    if !self.type_has_shared(&field.ty) {
                        continue;
                    }
                    let part = self.new_temp();
                    lines.push(format!("  {part} = extractvalue {llvm_ty} %v, {index}"));
                    self.push_count_change(kind, &field.ty, &part, &mut lines);
                }
            }
            LType::Enum(layout) => {
                let shared = self.shared_payloads(layout);
                self.push_tag_switch(&llvm_ty, &shared, &mut lines);
                for (index, payload) in &shared {
                    lines.push(format!("variant_{index}:"));
                    let part = self.new_temp();
                    lines.push(format!(
                        "  {part} = extractvalue {llvm_ty} %v, {}",
                        index + 1
                    ));
                    self.push_count_change(kind, payload, &part, &mut lines);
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

    /// Branches to `variant_<tag>` for the listed variants and to `done` for
    /// the others: only the payload slot of the active variant is initialized.
    fn push_tag_switch(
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

    /// Releases a reference to a `Drop` value. The last one calls the user's
    /// `drop` with the value, which then owns the fields; `drop` receives it
    /// without its drop cell, so it does not run again.
    fn push_last_copy_drop(
        &mut self,
        ty: &LType,
        llvm_ty: &str,
        cell: &str,
        cell_index: usize,
        lines: &mut Vec<String>,
    ) {
        self.declare_runtime("declare i64 @aic_rt_is_unique(i8*)");
        self.declare_runtime("declare void @aic_rt_release(i8*, void (i8*)*)");
        let unique = self.new_temp();
        lines.push(format!(
            "  {unique} = call i64 @aic_rt_is_unique(i8* {cell})"
        ));
        let last = self.new_temp();
        lines.push(format!("  {last} = icmp ne i64 {unique}, 0"));
        lines.push(format!(
            "  call void @aic_rt_release(i8* {cell}, void (i8*)* null)"
        ));
        lines.push(format!("  br i1 {last}, label %last_copy, label %fields"));
        lines.push("last_copy:".to_string());
        if let Some(method) = self.drop_impl_method_for_type(ty) {
            let owned = self.new_temp();
            lines.push(format!(
                "  {owned} = insertvalue {llvm_ty} %v, i8* null, {cell_index}"
            ));
            lines.push(format!(
                "  call void @{}({llvm_ty} {owned})",
                mangle(&method)
            ));
        }
        lines.push("  ret void".to_string());
        lines.push("fields:".to_string());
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
        if kind == GlueKind::Retain {
            self.declare_runtime("declare void @aic_rt_vec_retain(i8*, i64, i64)");
            lines.push(format!(
                "  call void @aic_rt_vec_retain(i8* {ptr}, i64 {cap}, i64 {size})"
            ));
        } else {
            self.declare_runtime("declare void @aic_rt_vec_release(i8*, i64, i64, i8*)");
            lines.push(format!(
                "  call void @aic_rt_vec_release(i8* {ptr}, i64 {cap}, i64 {size}, i8* {ops})"
            ));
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
    /// operand; `null` for elements that hold no counted block.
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
                self.push_count_change(kind, ty, "%v", &mut lines);
                lines.push("  ret void".to_string());
                lines.push("}".to_string());
                self.deferred_fn_defs.push(lines);
            }
            let clone = self.memory_glue(GlueKind::Clone, ty);
            self.deferred_fn_defs.push(vec![
                format!("define internal void @{name}.clone(i8* %dst, i8* %src) {{"),
                "entry:".to_string(),
                format!("  %from = bitcast i8* %src to {llvm_ty}*"),
                format!("  %to = bitcast i8* %dst to {llvm_ty}*"),
                format!("  %v = load {llvm_ty}, {llvm_ty}* %from"),
                format!("  %copy = call {llvm_ty} @{clone}({llvm_ty} %v)"),
                format!("  store {llvm_ty} %copy, {llvm_ty}* %to"),
                "  ret void".to_string(),
                "}".to_string(),
            ]);
            self.globals.push(format!(
                "@{name} = private constant {ELEM_OPS_TYPE} {{ void (i8*)* @{name}.retain, void (i8*)* @{name}.release, void (i8*, i8*)* @{name}.clone }}"
            ));
            name
        };
        format!("bitcast ({ELEM_OPS_TYPE}* @{name} to i8*)")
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
                self.push_count_change(GlueKind::Release, ty, "%v", &mut lines);
                lines.push("  ret void".to_string());
                lines.push("}".to_string());
                self.deferred_fn_defs.push(lines);
                format!("@{name}.release")
            } else {
                "null".to_string()
            };
            let mut lines = vec![
                format!("define internal i8* @{name}.clone(i8* %box) {{"),
                "entry:".to_string(),
                format!("  %typed = bitcast i8* %box to {llvm_ty}*"),
                format!("  %v = load {llvm_ty}, {llvm_ty}* %typed"),
            ];
            let copy = if shared {
                let clone = self.memory_glue(GlueKind::Clone, ty);
                lines.push(format!("  %copy = call {llvm_ty} @{clone}({llvm_ty} %v)"));
                "%copy"
            } else {
                "%v"
            };
            let ops = format!("bitcast ({BOX_OPS_TYPE}* @{name} to i8*)");
            lines.push(format!(
                "  %out = call i8* @aic_rt_box_alloc(i64 {}, i8* {ops})",
                llvm_size_of(&llvm_ty)
            ));
            lines.push(format!("  %out_typed = bitcast i8* %out to {llvm_ty}*"));
            lines.push(format!("  store {llvm_ty} {copy}, {llvm_ty}* %out_typed"));
            lines.push("  ret i8* %out".to_string());
            lines.push("}".to_string());
            self.declare_runtime("declare i8* @aic_rt_box_alloc(i64, i8*)");
            self.deferred_fn_defs.push(lines);
            self.globals.push(format!(
                "@{name} = private constant {BOX_OPS_TYPE} {{ void (i8*)* {release}, i8* (i8*)* @{name}.clone }}"
            ));
            name
        };
        format!("bitcast ({BOX_OPS_TYPE}* @{name} to i8*)")
    }

    /// An owned copy of `value` that shares no block with it, for another
    /// thread.
    pub(super) fn emit_deep_copy(&mut self, value: &Value, fctx: &mut FnCtx) -> Value {
        if !self.type_has_shared(&value.ty) {
            return value.clone();
        }
        let copy = self.emit_owned_deep_copy(value, fctx);
        self.temp_value(copy, fctx)
    }

    /// Like `emit_deep_copy` for a type with shared parts, but the caller owns
    /// the copy.
    pub(super) fn emit_owned_deep_copy(&mut self, value: &Value, fctx: &mut FnCtx) -> Value {
        let glue = self.memory_glue(GlueKind::Clone, &value.ty);
        let llvm_ty = llvm_type(&value.ty);
        let copy = self.new_temp();
        fctx.lines.push(format!(
            "  {copy} = call {llvm_ty} @{glue}({llvm_ty} {})",
            coerce_repr(value, &value.ty)
        ));
        Value {
            ty: value.ty.clone(),
            repr: Some(copy),
        }
    }

    /// Allocates a counted block that owns `value` and returns its `i8*`.
    pub(super) fn emit_box_alloc(&mut self, value: &Value, fctx: &mut FnCtx) -> String {
        let value = self.own_value(value.clone(), fctx);
        let ops = self.box_ops_operand(&value.ty);
        let llvm_ty = llvm_slot_type(&value.ty);
        self.declare_runtime("declare i8* @aic_rt_box_alloc(i64, i8*)");
        let raw = self.new_temp();
        fctx.lines.push(format!(
            "  {raw} = call i8* @aic_rt_box_alloc(i64 {}, i8* {ops})",
            llvm_size_of(&llvm_ty)
        ));
        let typed = self.new_temp();
        fctx.lines
            .push(format!("  {typed} = bitcast i8* {raw} to {llvm_ty}*"));
        fctx.lines.push(format!(
            "  store {llvm_ty} {}, {llvm_ty}* {typed}",
            slot_repr(&value, &value.ty)
        ));
        raw
    }

    /// `define T @clone(T %v)`: a copy of the value that shares no storage
    /// with it, for a value that moves to another thread.
    fn clone_glue_body(&mut self, ty: &LType, name: &str) -> Vec<String> {
        let llvm_ty = llvm_type(ty);
        let mut lines = vec![
            format!("define internal {llvm_ty} @{name}({llvm_ty} %v) {{"),
            "entry:".to_string(),
        ];
        let mut current = "%v".to_string();
        if let Some(cell_index) = drop_cell_index(ty) {
            let cell = self.push_new_drop_cell(&mut lines);
            let next = self.new_temp();
            lines.push(format!(
                "  {next} = insertvalue {llvm_ty} {current}, i8* {cell}, {cell_index}"
            ));
            current = next;
        }
        match ty {
            LType::String => {
                self.declare_runtime("declare i8* @aic_rt_string_clone(i8*, i64)");
                let ptr = self.new_temp();
                let len = self.new_temp();
                let copy = self.new_temp();
                let with_ptr = self.new_temp();
                let with_cap = self.new_temp();
                lines.push(format!("  {ptr} = extractvalue {llvm_ty} %v, 0"));
                lines.push(format!("  {len} = extractvalue {llvm_ty} %v, 1"));
                lines.push(format!(
                    "  {copy} = call i8* @aic_rt_string_clone(i8* {ptr}, i64 {len})"
                ));
                lines.push(format!(
                    "  {with_ptr} = insertvalue {llvm_ty} %v, i8* {copy}, 0"
                ));
                lines.push(format!(
                    "  {with_cap} = insertvalue {llvm_ty} {with_ptr}, i64 {len}, 2"
                ));
                current = with_cap;
            }
            LType::Fn(_) | LType::DynTrait(_) => {
                self.declare_runtime("declare i8* @aic_rt_box_clone(i8*)");
                let index = if matches!(ty, LType::Fn(_)) {
                    FN_VALUE_ENV_INDEX
                } else {
                    DYN_VALUE_DATA_INDEX
                };
                let ptr = self.new_temp();
                let copy = self.new_temp();
                let next = self.new_temp();
                lines.push(format!("  {ptr} = extractvalue {llvm_ty} %v, {index}"));
                lines.push(format!("  {copy} = call i8* @aic_rt_box_clone(i8* {ptr})"));
                lines.push(format!(
                    "  {next} = insertvalue {llvm_ty} %v, i8* {copy}, {index}"
                ));
                current = next;
            }
            LType::Struct(layout) if is_vec_type(ty) => {
                current = self.push_vec_clone(&layout.repr, &llvm_ty, &mut lines);
            }
            LType::Struct(layout) => {
                for (index, field) in layout.fields.iter().enumerate() {
                    if self.type_has_shared(&field.ty) {
                        current =
                            self.push_part_clone(&llvm_ty, &field.ty, index, &current, &mut lines);
                    }
                }
            }
            LType::Enum(layout) => {
                let shared = self.shared_payloads(layout);
                self.push_tag_switch(&llvm_ty, &shared, &mut lines);
                for (index, payload) in &shared {
                    lines.push(format!("variant_{index}:"));
                    let copied =
                        self.push_part_clone(&llvm_ty, payload, index + 1, &current, &mut lines);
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

    fn push_part_clone(
        &mut self,
        llvm_ty: &str,
        part_ty: &LType,
        index: usize,
        current: &str,
        lines: &mut Vec<String>,
    ) -> String {
        let glue = self.memory_glue(GlueKind::Clone, part_ty);
        let part_llvm = llvm_type(part_ty);
        let part = self.new_temp();
        let copy = self.new_temp();
        let next = self.new_temp();
        lines.push(format!("  {part} = extractvalue {llvm_ty} %v, {index}"));
        lines.push(format!(
            "  {copy} = call {part_llvm} @{glue}({part_llvm} {part})"
        ));
        lines.push(format!(
            "  {next} = insertvalue {llvm_ty} {current}, {part_llvm} {copy}, {index}"
        ));
        next
    }

    fn push_vec_clone(&mut self, repr: &str, llvm_ty: &str, lines: &mut Vec<String>) -> String {
        self.declare_runtime(
            "declare void @aic_rt_vec_clone(i8*, i64, i64, i8*, i8**, i64*, i64*)",
        );
        let (size, ops) = self.vec_elem_size_and_ops(repr);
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

    fn push_new_drop_cell(&mut self, lines: &mut Vec<String>) -> String {
        self.declare_runtime("declare i8* @aic_rt_heap_alloc(i64)");
        let cell = self.new_temp();
        lines.push(format!("  {cell} = call i8* @aic_rt_heap_alloc(i64 1)"));
        cell
    }

    /// Gives a newly built value of a `Drop` type its drop cell, the counted
    /// block that tells the last copy apart. Other types are returned as is.
    pub(super) fn attach_drop_cell(&mut self, value: Value, fctx: &mut FnCtx) -> Value {
        let (Some(index), Some(repr)) = (drop_cell_index(&value.ty), value.repr.clone()) else {
            return value;
        };
        let mut lines = Vec::new();
        let cell = self.push_new_drop_cell(&mut lines);
        fctx.lines.extend(lines);
        let reg = self.new_temp();
        fctx.lines.push(format!(
            "  {reg} = insertvalue {} {repr}, i8* {cell}, {index}",
            llvm_type(&value.ty)
        ));
        Value {
            ty: value.ty,
            repr: Some(reg),
        }
    }

    /// Releases an owned value of a `Drop` type without running its `drop`.
    pub(super) fn release_without_drop(&mut self, value: &Value, fctx: &mut FnCtx) {
        let (Some(index), Some(repr)) = (drop_cell_index(&value.ty), value.repr.clone()) else {
            self.emit_release(value, fctx);
            return;
        };
        let llvm_ty = llvm_type(&value.ty);
        let cell = self.new_temp();
        fctx.lines
            .push(format!("  {cell} = extractvalue {llvm_ty} {repr}, {index}"));
        let mut lines = Vec::new();
        self.push_block_count_change(GlueKind::Release, &cell, false, &mut lines);
        fctx.lines.extend(lines);
        let fields = self.new_temp();
        fctx.lines.push(format!(
            "  {fields} = insertvalue {llvm_ty} {repr}, i8* null, {index}"
        ));
        let fields = Value {
            ty: value.ty.clone(),
            repr: Some(fields),
        };
        self.emit_release(&fields, fctx);
    }

    /// Hands an owned value to the innermost scope, which releases it unless
    /// `own_value` takes it first.
    pub(super) fn temp_value(&mut self, value: Value, fctx: &mut FnCtx) -> Value {
        let Some(repr) = value.repr.clone() else {
            return value;
        };
        if fctx.terminated
            || !self.type_has_shared(&value.ty)
            || innermost_temp(fctx, &value).is_some()
        {
            return value;
        }
        let spill = self.spill_temp(&value.ty, &repr, fctx);
        fctx.drop_scopes
            .last_mut()
            .expect("a function has a drop scope")
            .temps
            .push(TempSlot {
                ty: value.ty.clone(),
                repr,
                spill,
            });
        value
    }

    /// A reference to `value` for whoever keeps it: the temporary itself when
    /// the innermost scope owns it, a new reference otherwise.
    pub(super) fn own_value(&mut self, value: Value, fctx: &mut FnCtx) -> Value {
        if value.repr.is_none() || fctx.terminated || !self.type_has_shared(&value.ty) {
            return value;
        }
        let position = innermost_temp(fctx, &value);
        if let Some(position) = position {
            let temp = fctx
                .drop_scopes
                .last_mut()
                .expect("a function has a drop scope")
                .temps
                .remove(position);
            self.clear_spill(&temp, fctx);
        } else {
            self.emit_retain(&value, fctx);
        }
        value
    }

    /// Opens a scope for code that runs conditionally or repeatedly.
    pub(super) fn open_region(&mut self, fctx: &mut FnCtx) {
        fctx.drop_scopes.push(DropScope::default());
    }

    /// Ends the scope of `open_region`. The result is owned and belongs to no
    /// scope: store it, return it, or hand it on with `temp_value`.
    pub(super) fn close_region(&mut self, value: Option<Value>, fctx: &mut FnCtx) -> Option<Value> {
        let value = value.map(|value| self.own_value(value, fctx));
        if !fctx.terminated {
            let index = fctx.drop_scopes.len().saturating_sub(1);
            self.emit_scope_drops_at(index, fctx);
        }
        fctx.drop_scopes.pop();
        value
    }

    /// Releases the temporaries of a scope, newest first.
    pub(super) fn emit_temp_releases(&mut self, temps: &[TempSlot], fctx: &mut FnCtx) {
        for temp in temps.iter().rev() {
            let repr = match temp.spill {
                Some(index) => {
                    let ptr = self.spill_slot_ptr(index, fctx);
                    let llvm_ty = llvm_type(&temp.ty);
                    let loaded = self.new_temp();
                    fctx.lines
                        .push(format!("  {loaded} = load {llvm_ty}, {llvm_ty}* {ptr}"));
                    fctx.lines.push(format!(
                        "  store {llvm_ty} zeroinitializer, {llvm_ty}* {ptr}"
                    ));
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

    /// Releases the counted blocks of a local at the end of its scope.
    pub(super) fn emit_local_release(&mut self, slot: &DropSlot, fctx: &mut FnCtx) {
        if !self.type_has_shared(&slot.ty) {
            return;
        }
        let llvm_ty = llvm_type(&slot.ty);
        let loaded = self.new_temp();
        fctx.lines.push(format!(
            "  {loaded} = load {llvm_ty}, {llvm_ty}* {}",
            slot.ptr
        ));
        if fctx.async_poll_ctx.is_some() {
            fctx.lines.push(format!(
                "  store {llvm_ty} zeroinitializer, {llvm_ty}* {}",
                slot.ptr
            ));
        }
        let value = Value {
            ty: slot.ty.clone(),
            repr: Some(loaded),
        };
        self.emit_release(&value, fctx);
    }

    /// Adds a reference to the value in the slot `ptr`.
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
        self.emit_retain(&value, fctx);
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

    fn spill_temp(&mut self, ty: &LType, repr: &str, fctx: &mut FnCtx) -> Option<usize> {
        let index = {
            let ctx = fctx.async_poll_ctx.as_mut()?;
            ctx.spill_types.push(ty.clone());
            ctx.spill_types.len() - 1
        };
        let ptr = self.spill_slot_ptr(index, fctx);
        let llvm_ty = llvm_type(ty);
        fctx.lines
            .push(format!("  store {llvm_ty} {repr}, {llvm_ty}* {ptr}"));
        Some(index)
    }

    fn clear_spill(&mut self, temp: &TempSlot, fctx: &mut FnCtx) {
        if let Some(index) = temp.spill {
            let ptr = self.spill_slot_ptr(index, fctx);
            let llvm_ty = llvm_type(&temp.ty);
            fctx.lines.push(format!(
                "  store {llvm_ty} zeroinitializer, {llvm_ty}* {ptr}"
            ));
        }
    }

    fn spill_slot_ptr(&mut self, index: usize, fctx: &mut FnCtx) -> String {
        let (spill_llvm, spill_ptr) = fctx
            .async_poll_ctx
            .as_ref()
            .map(|ctx| (ctx.spill_llvm.clone(), ctx.spill_ptr.clone()))
            .expect("temporaries are spilled only in async functions");
        let ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {ptr} = getelementptr inbounds {spill_llvm}, {spill_llvm}* {spill_ptr}, i32 0, i32 {index}"
        ));
        ptr
    }

    /// Records in the frame that the resources of moved `async` locals have
    /// another owner, so that dropping the frame does not clean them up.
    pub(super) fn flush_async_moves(&mut self, fctx: &mut FnCtx) {
        for symbol in std::mem::take(&mut fctx.mem.async_moves) {
            self.set_resource_live(symbol, false, fctx);
        }
    }

    /// In an `async` function, stores whether the frame owns the resource of
    /// the local `symbol`. The frame's drop function cleans up what it owns.
    pub(super) fn set_resource_live(&mut self, symbol: ir::SymbolId, live: bool, fctx: &mut FnCtx) {
        if fctx.terminated {
            return;
        }
        let Some(ctx) = fctx.async_poll_ctx.as_mut() else {
            return;
        };
        let index = match ctx.live_flags.get(&symbol) {
            Some(index) => *index,
            None if live => {
                ctx.spill_types.push(LType::Bool);
                let index = ctx.spill_types.len() - 1;
                ctx.live_flags.insert(symbol, index);
                index
            }
            None => return,
        };
        let ptr = self.spill_slot_ptr(index, fctx);
        fctx.lines
            .push(format!("  store i1 {}, i1* {ptr}", u8::from(live)));
    }

    /// Leaves the resources of the arguments to the future that a call of an
    /// `async` function returned: its frame owns them from now on.
    pub(super) fn move_resources_into_future(
        &mut self,
        args: &[ir::Expr],
        values: &[Value],
        result: &LType,
        fctx: &mut FnCtx,
    ) {
        if !matches!(result, LType::Async(_)) {
            return;
        }
        for (arg, value) in args.iter().zip(values) {
            if self.type_contains_explicit_drop(&value.ty) {
                self.mark_moved_resource_locals_in_expr(arg, fctx);
            }
        }
        self.flush_async_moves(fctx);
    }

    /// `await` consumes the future of the local it names.
    pub(super) fn move_awaited_local(&mut self, awaited: &ir::Expr, ty: &LType, fctx: &mut FnCtx) {
        if let (ir::ExprKind::Var(name), LType::Async(_)) = (&awaited.kind, ty) {
            self.mark_local_resource_moved(name, fctx);
            self.flush_async_moves(fctx);
        }
    }

    /// Whether a tail call with parameters of the types `params` would run
    /// after the cleanup of a resource that an argument may use.
    pub(super) fn tail_call_outlives_resource(&mut self, params: &[LType], fctx: &FnCtx) -> bool {
        let owns_resource = fctx.drop_scopes.iter().any(|scope| {
            scope
                .locals
                .values()
                .any(|slot| !slot.skip_resource_cleanup && self.type_needs_explicit_drop(&slot.ty))
        });
        owns_resource
            && params
                .iter()
                .any(|ty| self.type_may_use_handle(ty, crate::span::Span::new(0, 0)))
    }

    /// Whether a value of `ty` can refer to a resource handle: it holds one,
    /// or a closure or `dyn` value that may hold one.
    fn type_may_use_handle(&mut self, ty: &LType, span: crate::span::Span) -> bool {
        match ty {
            LType::Fn(_) | LType::DynTrait(_) => true,
            LType::Struct(layout) if !is_vec_type(ty) => {
                layout
                    .fields
                    .iter()
                    .any(|field| self.type_may_use_handle(&field.ty, span))
                    || self.type_holds_handle(ty, span)
            }
            LType::Enum(layout) => layout
                .variants
                .iter()
                .filter_map(|variant| variant.payload.as_ref())
                .any(|payload| self.type_may_use_handle(payload, span)),
            LType::Struct(layout) => match self.vec_element_type(&layout.repr, span) {
                Some(elem) => self.type_may_use_handle(&elem, span),
                None => false,
            },
            _ => self.type_holds_handle(ty, span),
        }
    }

    /// The operand for a parameter the callee owns.
    pub(super) fn owned_argument(
        &mut self,
        value: Value,
        param: &LType,
        fctx: &mut FnCtx,
    ) -> String {
        let value = self.own_value(value, fctx);
        slot_operand(&value, param)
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
        let slot = self.alloc_entry_slot(&value.ty, fctx);
        fctx.lines.push(format!(
            "  store {}, {}* {slot}",
            slot_operand(&value, &value.ty),
            llvm_slot_type(&value.ty)
        ));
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
        fctx.lines
            .push(format!("  {loaded} = load {llvm_ty}, {llvm_ty}* {slot}"));
        let value = Value {
            ty,
            repr: Some(loaded),
        };
        self.temp_value(value, fctx);
    }

    /// Retain of `repr` in a function that is built without an `FnCtx`.
    pub(super) fn push_retain(&mut self, ty: &LType, repr: &str, lines: &mut Vec<String>) {
        if self.type_has_shared(ty) {
            self.push_count_change(GlueKind::Retain, ty, repr, lines);
        }
    }

    /// Declares a local whose counted blocks the innermost scope releases and
    /// whose resources belong to the caller or to another local.
    pub(super) fn bind_owned_slot(
        &mut self,
        name: &str,
        symbol: Option<ir::SymbolId>,
        ty: LType,
        ptr: String,
        fctx: &mut FnCtx,
    ) {
        if self.type_has_shared(&ty) {
            fctx.drop_scopes
                .last_mut()
                .expect("a function has a drop scope")
                .bindings
                .push(DropSlot {
                    ty: ty.clone(),
                    ptr: ptr.clone(),
                    skip_resource_cleanup: true,
                });
        }
        fctx.vars
            .last_mut()
            .expect("scope")
            .insert(name.to_string(), Local { symbol, ty, ptr });
    }

    /// Whether the resource of `local` was moved away on every path so far
    /// that reaches this point, as far as the scopes know.
    pub(super) fn local_resource_moved(&self, local: &Local, fctx: &FnCtx) -> bool {
        local
            .symbol
            .and_then(|symbol| {
                fctx.drop_scopes
                    .iter()
                    .rev()
                    .find_map(|scope| scope.locals.get(&symbol))
            })
            .is_some_and(|slot| slot.skip_resource_cleanup)
    }

    /// Replaces the value of a local with the owned `value` and releases the
    /// old one. A resource the local still owns is cleaned up first, unless
    /// the new value was computed from it (`m = insert(m, k, v)`).
    /// `was_moved` tells whether it had moved away before the assignment.
    pub(super) fn assign_local(
        &mut self,
        local: &Local,
        value: &Value,
        was_moved: bool,
        fctx: &mut FnCtx,
    ) {
        if fctx.terminated {
            return;
        }
        let owner = local
            .symbol
            .filter(|_| self.type_needs_explicit_drop(&local.ty))
            .and_then(|symbol| {
                let depth = fctx
                    .drop_scopes
                    .iter()
                    .rposition(|scope| scope.locals.contains_key(&symbol))?;
                Some((symbol, depth))
            });
        if let Some((symbol, depth)) = owner {
            let slot = fctx.drop_scopes[depth].locals[&symbol].clone();
            // The statement's own scope is the only one inside the block that
            // declares the local, so an earlier move is always overwritten.
            let same_block = depth + 2 == fctx.drop_scopes.len();
            if !slot.skip_resource_cleanup {
                self.emit_drop_action(&slot, fctx);
            } else if !was_moved || same_block {
                if let Some(slot) = fctx.drop_scopes[depth].locals.get_mut(&symbol) {
                    slot.skip_resource_cleanup = false;
                }
            }
            self.set_resource_live(symbol, true, fctx);
        }
        self.emit_replace(&local.ptr, value, &local.ty, fctx);
    }

    /// Whether evaluating `expr` can assign to a local of the enclosing
    /// function: it contains an assignment or calls a `&mut self` method.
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

    /// The types a call through `symbol` can return: one for a plain function,
    /// one per instance for a generic one, none when the callee is not known.
    pub(super) fn call_result_types(&self, symbol: Option<ir::SymbolId>) -> Vec<LType> {
        let Some(symbol) = symbol else {
            return Vec::new();
        };
        if let Some(instances) = self.generic_fn_instances_by_symbol.get(&symbol) {
            return instances
                .iter()
                .map(|instance| instance.ret.clone())
                .collect();
        }
        self.fn_sigs_by_symbol
            .get(&symbol)
            .map(|sig| vec![sig.ret.clone()])
            .unwrap_or_default()
    }

    /// Whether the call `expr` hands a mutable reference to its callee.
    pub(super) fn call_takes_mutable_reference(&self, expr: &ir::Expr) -> bool {
        let ir::ExprKind::Call {
            callee,
            args,
            symbol,
            ..
        } = &expr.kind
        else {
            return false;
        };
        self.calls_mutable_receiver(callee, *symbol)
            || args
                .iter()
                .any(|arg| matches!(arg.kind, ir::ExprKind::Borrow { mutable: true, .. }))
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

    /// The operand hazard for the operands of `expr` (see `MemCtx`).
    pub(super) fn operand_hazard(&mut self, expr: &ir::Expr, inherited: bool) -> bool {
        match &expr.kind {
            ir::ExprKind::Call { callee, args, .. } => {
                self.expr_may_assign(callee) || args.iter().any(|arg| self.expr_may_assign(arg))
            }
            ir::ExprKind::StructInit { fields, .. } => fields
                .iter()
                .any(|(_, value, _)| self.expr_may_assign(value)),
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.expr_may_assign(lhs) || self.expr_may_assign(rhs)
            }
            ir::ExprKind::Match { expr, arms } => {
                self.expr_may_assign(expr)
                    || arms.iter().any(|arm| {
                        arm.guard
                            .as_ref()
                            .is_some_and(|guard| self.expr_may_assign(guard))
                    })
            }
            ir::ExprKind::Var(_)
            | ir::ExprKind::Borrow { .. }
            | ir::ExprKind::FieldAccess { .. }
            | ir::ExprKind::Try { .. } => inherited,
            _ => false,
        }
    }
}

/// Position of `value` among the temporaries of the innermost scope.
fn innermost_temp(fctx: &FnCtx, value: &Value) -> Option<usize> {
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

/// Index of the drop cell in the LLVM struct of `ty`, for a user type with a
/// `Drop` impl that holds no resource handle.
pub(super) fn drop_cell_index(ty: &LType) -> Option<usize> {
    match ty {
        LType::Struct(layout) if layout.drop_cell => Some(layout.fields.len()),
        LType::Enum(layout) if layout.drop_cell => Some(layout.variants.len() + 1),
        _ => None,
    }
}
