//! Reads, writes and `push` of the elements of a `Vec`, and reads of the bytes of a
//! text, without a call of the runtime.
//!
//! Each kind of access is a small function in the module, one for each type of
//! element. LLVM puts it in the place of its call and drops what the program does not
//! need, such as the fields of a struct that nothing reads. The runtime keeps the
//! slow part: more room, a copy because of a second owner, and the end of elements
//! behind the value. It also does all of the work in a build that checks or counts
//! memory use, and on wasm, see [`count_in_runtime`].
//!
//! A buffer has room in front of its elements for the header of the block and for the
//! elements that the value skips, see "Vec value semantics" in the runtime.
//!
//! [`count_in_runtime`]: super::generator_memory::count_in_runtime

use super::generator_memory::{llvm_size_of, VEC_CAPACITY_BITS};
use super::*;

/// The way of all functions here: the fast part starts at `check`, and the runtime
/// does the rest at `call`.
const CHOOSE_PART: [&str; 2] = [
    "  %inline = load i1, i1* @aic_mem_inline_counts",
    "  br i1 %inline, label %check, label %call",
];

/// Whether this value is the only owner of the buffer.
const IS_OWN: &str = "  %is_own = call i1 @aic_mem_own(i8* %buffer)";

/// Whether the buffer has no element behind the value, and none of the marks HELD, GIVEN or WAIT:
/// the runtime has to change a buffer with a mark. A buffer whose elements have no parts
/// never gets the mark GIVEN.
const IS_END: [&str; 2] = [
    "  %committed = load i64, i64* %committed_slot",
    "  %is_end = icmp eq i64 %committed, %end",
];

/// How a push gets a buffer that it can change.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PushWay {
    /// Always in the runtime.
    Runtime,
    /// Generated code asks each time.
    Asks,
    /// Generated code asks when the mark of the list is not set, see `owner_marks`.
    Marked,
}

/// The address of `items`, and of the buffer with the skipped elements in front of them.
/// Needs `%ptr` and `%cap`.
fn push_buffer(llvm_ty: &str, lines: &mut Vec<String>) {
    lines.extend([
        format!("  %items = bitcast i8* %ptr to {llvm_ty}*"),
        format!("  %skipped = lshr i64 %cap, {VEC_CAPACITY_BITS}"),
        "  %back = sub i64 0, %skipped".to_string(),
        format!("  %first = getelementptr inbounds {llvm_ty}, {llvm_ty}* %items, i64 %back"),
        format!("  %buffer = bitcast {llvm_ty}* %first to i8*"),
    ]);
}

/// The number of elements up to the end of the value, and where the buffer has its own.
fn push_end(lines: &mut Vec<String>) {
    lines.extend(
        [
            "  %word = getelementptr inbounds i8, i8* %buffer, i64 -8",
            "  %committed_slot = bitcast i8* %word to i64*",
            "  %end = add i64 %skipped, %len",
        ]
        .map(str::to_string),
    );
}

/// The address of the items and whether this value is the only owner of the buffer.
fn push_owner_check(llvm_ty: &str, lines: &mut Vec<String>) {
    push_buffer(llvm_ty, lines);
    lines.push(IS_OWN.to_string());
}

fn push_end_check(lines: &mut Vec<String>) {
    push_end(lines);
    lines.extend(IS_END.map(str::to_string));
}

/// A call of the runtime that changes the `Vec` in `%ptr_slot`, `%len_slot` and
/// `%cap_slot`.
///
/// Without `ops` nothing in it can panic, so the call can work on copies of the slots.
/// Then the slots have no address that leaves the function, and LLVM keeps the `Vec`
/// in registers. With `ops` a `drop` method can panic, and the caller has to find the
/// changed `Vec` in its own slots.
///
/// A call that returns has added the element of a push, or has kept the number of elements.
/// So the length after it is not read from the runtime. LLVM then knows the length of a list
/// that a loop has filled, and a loop over all of its elements needs no check of the index.
struct SlowCall {
    slots: [&'static str; 3],
    before: Vec<String>,
    after: Vec<String>,
}

const SLOTS: [(&str, &str); 3] = [("ptr", "i8*"), ("len", "i64"), ("cap", "i64")];

impl SlowCall {
    /// `added` is the number of elements that the call adds.
    fn new(ops: &str, added: u8) -> Self {
        let set_length = [
            format!("  %len_new = add nuw i64 %len_old, {added}"),
            "  store i64 %len_new, i64* %len_slot".to_string(),
        ];
        if ops != "null" {
            return Self {
                slots: ["%ptr_slot", "%len_slot", "%cap_slot"],
                before: vec!["  %len_old = load i64, i64* %len_slot".to_string()],
                after: set_length.into(),
            };
        }
        let copy = |(name, ty): (&str, &str), [from, to, step]: [&str; 3]| {
            [
                format!("  %{name}_{step} = load {ty}, {ty}* %{name}_{from}"),
                format!("  store {ty} %{name}_{step}, {ty}* %{name}_{to}"),
            ]
        };
        let [ptr, _, cap] = SLOTS;
        Self {
            slots: ["%ptr_copy", "%len_copy", "%cap_copy"],
            before: SLOTS
                .map(|slot| copy(slot, ["slot", "copy", "old"]))
                .concat(),
            after: [
                copy(ptr, ["copy", "slot", "new"]),
                set_length,
                copy(cap, ["copy", "slot", "new"]),
            ]
            .concat(),
        }
    }

    /// The slots that the call needs, for the start of the function.
    fn allocas(&self) -> Vec<String> {
        if self.slots[0] == "%ptr_slot" {
            return Vec::new();
        }
        SLOTS
            .map(|(name, ty)| format!("  %{name}_copy = alloca {ty}"))
            .into()
    }

    /// The first operands of the call.
    fn operands(&self) -> String {
        let [ptr, len, cap] = self.slots;
        format!("i8** {ptr}, i64* {len}, i64* {cap}")
    }
}

impl Generator<'_> {
    /// Puts the element at `index` into the slot `out`, for a `Vec` with these parts.
    /// Returns an `i64`: 0 when there is no such element, and then the slot keeps what
    /// it has. The element also stays in the `Vec`.
    pub(super) fn read_vec_element(
        &mut self,
        [ptr, len, cap]: [&str; 3],
        index: &str,
        elem_ty: &LType,
        out: &str,
        fctx: &mut FnCtx,
    ) -> String {
        let read = self.vec_read_fn(elem_ty);
        let found = self.new_temp();
        fctx.lines.push(format!(
            "  {found} = call i64 @{read}(i8* {ptr}, i64 {len}, i64 {cap}, i64 {index}, {}* {out})",
            llvm_slot_type(elem_ty)
        ));
        found
    }

    /// Check a consumed vector once, before the view advances. Only an exclusive
    /// buffer with no elements behind the view and no runtime marks can have
    /// its slots cleared directly. An empty vector need not have a header.
    pub(super) fn can_drain_vec(
        &mut self,
        value: &Value,
        elem_ty: &LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<String> {
        let (ptr, len, cap) = self.vec_parts(value, span, fctx)?;
        let llvm_ty = llvm_slot_type(elem_ty);
        let (name, is_new) = self.access_fn_name("drain", &llvm_ty, "");
        if is_new {
            self.define_own();
            let mut lines = vec![
                format!("define internal i1 @{name}(i64 %address, i64 %len, i64 %cap) {{"),
                "entry:".to_string(),
                "  %present = icmp sgt i64 %len, 0".to_string(),
                "  br i1 %present, label %check, label %copy".to_string(),
                "check:".to_string(),
                "  %ptr = inttoptr i64 %address to i8*".to_string(),
            ];
            push_owner_check(&llvm_ty, &mut lines);
            lines.extend([
                "  br i1 %is_own, label %tail, label %copy".to_string(),
                "tail:".to_string(),
            ]);
            push_end_check(&mut lines);
            lines.extend([
                "  ret i1 %is_end".to_string(),
                "copy:".to_string(),
                "  ret i1 false".to_string(),
                "}".to_string(),
            ]);
            self.deferred_fn_defs.push(lines);
        }
        let own = self.new_temp();
        fctx.lines.push(format!(
            "  {own} = call i1 @{name}(i64 {ptr}, i64 {len}, i64 {cap})"
        ));
        Some(own)
    }

    /// The address of the element at `index` for a write, or null when there is none.
    /// The `Vec` in the slots gets a buffer of its own first when it shares one.
    pub(super) fn own_vec_element(
        &mut self,
        [ptr_slot, len_slot, cap_slot]: [&str; 3],
        index: &str,
        elem_ty: &LType,
        fctx: &mut FnCtx,
    ) -> String {
        let own = self.vec_own_element_fn(elem_ty);
        let element = self.new_temp();
        fctx.lines.push(format!(
            "  {element} = call {}* @{own}(i8** {ptr_slot}, i64* {len_slot}, i64* {cap_slot}, i64 {index})",
            llvm_slot_type(elem_ty)
        ));
        element
    }

    /// The call that moves `value` behind the last element of the `Vec` in the slots.
    pub(super) fn vec_push_call(
        &mut self,
        [ptr_slot, len_slot, cap_slot]: [&str; 3],
        elem_ty: &LType,
        value: &Value,
    ) -> String {
        let push = self.vec_push_fn(elem_ty);
        format!(
            "  call void @{push}(i8** {ptr_slot}, i64* {len_slot}, i64* {cap_slot}, {} {})",
            llvm_slot_type(elem_ty),
            slot_repr(value, elem_ty)
        )
    }

    /// The byte at `index` of a text with these parts, as an `i64`, or 0 when there is
    /// none.
    pub(super) fn read_text_byte(
        &mut self,
        [ptr, len, cap]: [&str; 3],
        index: &str,
        fctx: &mut FnCtx,
    ) -> String {
        const NAME: &str = "aic_mem_text_byte";
        if self.null_checked_fns.insert(NAME) {
            self.define_inline_counts();
            let mut lines = vec![
                format!("define internal i64 @{NAME}(i8* %ptr, i64 %len, i64 %cap, i64 %index) {{"),
                "entry:".to_string(),
            ];
            lines.extend(CHOOSE_PART.map(str::to_string));
            lines.extend(
                [
                    "check:",
                    // No index is as large as a negative one without its sign.
                    "  %found = icmp ult i64 %index, %len",
                    "  br i1 %found, label %read, label %missing",
                    "read:",
                    "  %item = getelementptr inbounds i8, i8* %ptr, i64 %index",
                    "  %byte = load i8, i8* %item",
                    "  %wide = zext i8 %byte to i64",
                    "  ret i64 %wide",
                    "missing:",
                    "  ret i64 0",
                    "call:",
                    "  %result = call i64 @aic_rt_bytes_byte_at(i8* %ptr, i64 %len, i64 %cap, i64 %index)",
                    "  ret i64 %result",
                    "}",
                ]
                .map(str::to_string),
            );
            self.deferred_fn_defs.push(lines);
        }
        let byte = self.new_temp();
        fctx.lines.push(format!(
            "  {byte} = call i64 @{NAME}(i8* {ptr}, i64 {len}, i64 {cap}, i64 {index})"
        ));
        byte
    }

    /// The name of the function for `kind` of access. The second value tells whether
    /// the function has to be defined.
    fn access_fn_name(&mut self, kind: &str, llvm_ty: &str, ops: &str) -> (String, bool) {
        let key = format!("vec {kind} {llvm_ty} {ops}");
        if let Some(name) = self.memory_ops_globals.get(&key) {
            return (name.clone(), false);
        }
        let name = format!("aic_mem_vec_{kind}_{}", self.memory_ops_globals.len());
        self.memory_ops_globals.insert(key, name.clone());
        self.define_inline_counts();
        (name, true)
    }

    /// `define i64 @read(i8* %ptr, i64 %len, i64 %cap, i64 %index, T* %out)`
    fn vec_read_fn(&mut self, elem_ty: &LType) -> String {
        let llvm_ty = llvm_slot_type(elem_ty);
        let (name, is_new) = self.access_fn_name("read", &llvm_ty, "");
        if !is_new {
            return name;
        }
        let mut lines = vec![
            format!(
                "define internal i64 @{name}(i8* %ptr, i64 %len, i64 %cap, i64 %index, {llvm_ty}* %out) {{"
            ),
            "entry:".to_string(),
        ];
        lines.extend(CHOOSE_PART.map(str::to_string));
        lines.extend([
            "check:".to_string(),
            // No index is as large as a negative one without its sign.
            "  %found = icmp ult i64 %index, %len".to_string(),
            "  br i1 %found, label %read, label %missing".to_string(),
            "read:".to_string(),
            format!("  %items = bitcast i8* %ptr to {llvm_ty}*"),
            format!("  %item = getelementptr inbounds {llvm_ty}, {llvm_ty}* %items, i64 %index"),
            format!("  %v = load {llvm_ty}, {llvm_ty}* %item"),
            format!("  store {llvm_ty} %v, {llvm_ty}* %out"),
            "  ret i64 1".to_string(),
            "missing:".to_string(),
            "  ret i64 0".to_string(),
            "call:".to_string(),
            format!("  %raw = bitcast {llvm_ty}* %out to i8*"),
            format!(
                "  %result = call i64 @aic_rt_vec_get(i8* %ptr, i64 %len, i64 %cap, i64 %index, i64 {}, i8* %raw)",
                llvm_size_of(&llvm_ty)
            ),
            "  ret i64 %result".to_string(),
            "}".to_string(),
        ]);
        self.deferred_fn_defs.push(lines);
        name
    }

    /// `define T* @own(i8** %ptr_slot, i64* %len_slot, i64* %cap_slot, i64 %index)`
    fn vec_own_element_fn(&mut self, elem_ty: &LType) -> String {
        let llvm_ty = llvm_slot_type(elem_ty);
        let ops = self.elem_ops_operand(elem_ty);
        let (name, is_new) = self.access_fn_name("own", &llvm_ty, &ops);
        if !is_new {
            return name;
        }
        self.element_writes
            .insert(name.clone(), (llvm_ty.clone(), ops.clone()));
        self.define_own();
        self.declare_runtime(
            "declare i8* @aic_rt_vec_element_mut(i8**, i64*, i64*, i64, i64, i8*)",
        );
        let slow = SlowCall::new(&ops, 0);
        let mut lines = vec![
            format!(
                "define internal {llvm_ty}* @{name}(i8** %ptr_slot, i64* %len_slot, i64* %cap_slot, i64 %index) {{"
            ),
            "entry:".to_string(),
        ];
        lines.extend(slow.allocas());
        lines.extend(CHOOSE_PART.map(str::to_string));
        lines.extend(
            [
                "check:",
                "  %len = load i64, i64* %len_slot",
                "  %found = icmp ult i64 %index, %len",
                "  br i1 %found, label %read, label %missing",
                "read:",
                "  %ptr = load i8*, i8** %ptr_slot",
                "  %cap = load i64, i64* %cap_slot",
            ]
            .map(str::to_string),
        );
        push_owner_check(&llvm_ty, &mut lines);
        if ops == "null" {
            lines.push("  br i1 %is_own, label %own, label %call".to_string());
        } else {
            // Elements behind the value end before a write, see `aic_rt_vec_take`.
            lines.extend([
                "  br i1 %is_own, label %tail, label %call".to_string(),
                "tail:".to_string(),
            ]);
            push_end_check(&mut lines);
            lines.push("  br i1 %is_end, label %own, label %call".to_string());
        }
        lines.extend([
            "own:".to_string(),
            format!("  %item = getelementptr inbounds {llvm_ty}, {llvm_ty}* %items, i64 %index"),
            format!("  ret {llvm_ty}* %item"),
            "missing:".to_string(),
            format!("  ret {llvm_ty}* null"),
            "call:".to_string(),
        ]);
        let operands = slow.operands();
        lines.extend(slow.before);
        lines.push(format!(
            "  %element = call i8* @aic_rt_vec_element_mut({operands}, i64 %index, i64 {}, i8* {ops}) cold",
            llvm_size_of(&llvm_ty)
        ));
        lines.extend(slow.after);
        lines.extend([
            format!("  %typed = bitcast i8* %element to {llvm_ty}*"),
            format!("  ret {llvm_ty}* %typed"),
            "}".to_string(),
        ]);
        self.deferred_fn_defs.push(lines);
        name
    }

    /// Lets the local lists of a finished function remember that they have one owner, see
    /// `owner_marks`.
    pub(super) fn mark_owners(&mut self, lines: &mut Vec<String>) {
        // The reference build asks at every write.
        if self.program.ownership.counts_every_copy {
            return;
        }
        let (writes, pushes) = (&self.element_writes, &self.element_pushes);
        let is_plain = |name: &str| writes.get(name).is_some_and(|(_, ops)| ops == "null");
        let can_push = |name: &str| pushes.contains_key(name);
        for name in owner_marks::add_marks(lines, is_plain, can_push) {
            if !self.marked_accesses.insert(name.clone()) {
                continue;
            }
            let marked = owner_marks::marked_name(&name);
            if let Some((llvm_ty, ops)) = self.element_writes.get(&name).cloned() {
                self.define_marked_write(&marked, &llvm_ty, &ops);
            } else {
                let (llvm_ty, ops) = self.element_pushes[&name].clone();
                self.define_push(&marked, &llvm_ty, &ops, PushWay::Marked);
            }
        }
    }

    /// `define T* @marked(i8** %ptr_slot, i64* %len_slot, i64* %cap_slot, i64 %index, i1* %mark)`
    ///
    /// Like the function of `vec_own_element_fn`. With `%mark` set, the buffer has one
    /// owner and no element behind the value, so nothing changes the slots.
    fn define_marked_write(&mut self, name: &str, llvm_ty: &str, ops: &str) {
        self.declare_runtime(
            "declare i8* @aic_rt_vec_element_marked(i8**, i64*, i64*, i64, i64, i8*, i8*)",
        );
        self.declare_runtime("declare void @llvm.assume(i1)");
        let slow = SlowCall::new(ops, 0);
        let mut lines = vec![
            format!(
                "define internal {llvm_ty}* @{name}(i8** %ptr_slot, i64* %len_slot, i64* %cap_slot, i64 %index, i1* %mark) {{"
            ),
            "entry:".to_string(),
            "  %mark_copy = alloca i8".to_string(),
        ];
        lines.extend(slow.allocas());
        lines.push("  %known = load i1, i1* %mark".to_string());
        lines.extend(CHOOSE_PART.map(str::to_string));
        lines.extend(
            [
                "check:",
                "  %len = load i64, i64* %len_slot",
                "  %found = icmp ult i64 %index, %len",
                "  br i1 %found, label %read, label %missing",
                "read:",
                "  %ptr = load i8*, i8** %ptr_slot",
                "  br i1 %known, label %own, label %ask",
                "ask:",
                "  %cap = load i64, i64* %cap_slot",
            ]
            .map(str::to_string),
        );
        push_owner_check(llvm_ty, &mut lines);
        if ops == "null" {
            lines.push("  br i1 %is_own, label %set, label %call".to_string());
        } else {
            // A buffer with a mark of the runtime gets none here, because the runtime has
            // to know each change of it.
            lines.extend([
                "  br i1 %is_own, label %tail, label %call".to_string(),
                "tail:".to_string(),
            ]);
            push_end_check(&mut lines);
            lines.push("  br i1 %is_end, label %set, label %call".to_string());
        }
        lines.extend([
            "set:".to_string(),
            "  store i1 true, i1* %mark".to_string(),
            "  br label %own".to_string(),
            // All ways compute the address here, so LLVM sees which writes are next to each
            // other. It makes one of them, and a read of both does not wait for two.
            "own:".to_string(),
            "  %list = phi i8* [ %ptr, %read ], [ %ptr, %set ], [ %ptr_new, %call ]".to_string(),
            format!("  %start = bitcast i8* %list to {llvm_ty}*"),
            format!("  %item = getelementptr inbounds {llvm_ty}, {llvm_ty}* %start, i64 %index"),
            // A list with items has a buffer, so the caller does not have to look again.
            format!("  %is_item = icmp ne {llvm_ty}* %item, null"),
            "  call void @llvm.assume(i1 %is_item)".to_string(),
            format!("  ret {llvm_ty}* %item"),
            "missing:".to_string(),
            format!("  ret {llvm_ty}* null"),
            "call:".to_string(),
        ]);
        let operands = slow.operands();
        lines.extend(slow.before);
        lines.extend([
            "  %known_byte = zext i1 %known to i8".to_string(),
            "  store i8 %known_byte, i8* %mark_copy".to_string(),
            format!(
                "  %element = call i8* @aic_rt_vec_element_marked({operands}, i64 %index, i64 {}, i8* {ops}, i8* %mark_copy) cold",
                llvm_size_of(llvm_ty)
            ),
        ]);
        lines.extend(slow.after);
        lines.push("  %is_found = icmp ne i8* %element, null".to_string());
        if ops == "null" {
            // The runtime makes each buffer ready, as long as the index is right. So LLVM
            // sees that the mark stays after the first write of a loop.
            lines.extend(
                [
                    "  store i1 %is_found, i1* %mark",
                    "  %is_outside = icmp uge i64 %index, %len_old",
                    "  %is_right = or i1 %is_found, %is_outside",
                    "  call void @llvm.assume(i1 %is_right)",
                ]
                .map(str::to_string),
            );
        } else {
            lines.extend(
                [
                    "  %ptr_new = load i8*, i8** %ptr_slot",
                    "  %mark_byte = load i8, i8* %mark_copy",
                    "  %is_marked = icmp ne i8 %mark_byte, 0",
                    "  store i1 %is_marked, i1* %mark",
                ]
                .map(str::to_string),
            );
        }
        lines.extend([
            "  br i1 %is_found, label %own, label %missing".to_string(),
            "}".to_string(),
        ]);
        self.deferred_fn_defs.push(lines);
    }

    /// `define void @push(i8** %ptr_slot, i64* %len_slot, i64* %cap_slot, T %value)`
    fn vec_push_fn(&mut self, elem_ty: &LType) -> String {
        let llvm_ty = llvm_slot_type(elem_ty);
        let ops = self.elem_ops_operand(elem_ty);
        let (name, is_new) = self.access_fn_name("push", &llvm_ty, &ops);
        if !is_new {
            return name;
        }
        if self.type_has_self_holder(elem_ty) {
            self.define_push(&name, &llvm_ty, &ops, PushWay::Runtime);
        } else {
            self.define_push(&name, &llvm_ty, &ops, PushWay::Asks);
            self.element_pushes.insert(name.clone(), (llvm_ty, ops));
        }
        name
    }

    /// `define void @push(i8** %ptr_slot, i64* %len_slot, i64* %cap_slot, T %value)`, and with
    /// a mark also `i1* %mark`: the buffer has one owner, it ends where the list ends, and the
    /// runtime has no note on it. After a push in generated code all of this is still so.
    fn define_push(&mut self, name: &str, llvm_ty: &str, ops: &str, way: PushWay) {
        let has_mark = way == PushWay::Marked;
        let slow = SlowCall::new(ops, 1);
        let mark = if has_mark { ", i1* %mark" } else { "" };
        let mut lines = vec![
            format!(
                "define internal void @{name}(i8** %ptr_slot, i64* %len_slot, i64* %cap_slot, {llvm_ty} %value{mark}) {{"
            ),
            "entry:".to_string(),
        ];
        if has_mark {
            lines.push("  %known = load i1, i1* %mark".to_string());
        } else {
            lines.push(format!("  %value_slot = alloca {llvm_ty}"));
            lines.extend(slow.allocas());
        }
        if way == PushWay::Runtime {
            // The runtime marks the buffers in such an element first.
            lines.push("  br label %call".to_string());
        } else {
            self.define_own();
            if has_mark {
                lines.extend(self.define_checked_push(name, llvm_ty, ops));
            } else {
                lines.extend(CHOOSE_PART.map(str::to_string));
            }
            lines.extend([
                "check:".to_string(),
                "  %len = load i64, i64* %len_slot".to_string(),
                "  %cap = load i64, i64* %cap_slot".to_string(),
                format!(
                    "  %room = and i64 %cap, {}",
                    (1_i64 << VEC_CAPACITY_BITS) - 1
                ),
                "  %fits = icmp ult i64 %len, %room".to_string(),
                "  br i1 %fits, label %read, label %call".to_string(),
                "read:".to_string(),
                "  %ptr = load i8*, i8** %ptr_slot".to_string(),
            ]);
            push_buffer(llvm_ty, &mut lines);
            push_end(&mut lines);
            let next = if has_mark {
                "i1 %known, label %add, "
            } else {
                ""
            };
            lines.extend([
                format!("  br {next}label %ask"),
                "ask:".to_string(),
                IS_OWN.to_string(),
                "  br i1 %is_own, label %tail, label %call".to_string(),
                "tail:".to_string(),
            ]);
            lines.extend(IS_END.map(str::to_string));
            lines.extend([
                "  br i1 %is_end, label %add, label %call".to_string(),
                "add:".to_string(),
                format!("  %item = getelementptr inbounds {llvm_ty}, {llvm_ty}* %items, i64 %len"),
                format!("  store {llvm_ty} %value, {llvm_ty}* %item"),
                "  %next_end = add i64 %end, 1".to_string(),
                "  store i64 %next_end, i64* %committed_slot".to_string(),
                "  %next_len = add i64 %len, 1".to_string(),
                "  store i64 %next_len, i64* %len_slot".to_string(),
            ]);
            if has_mark {
                lines.push("  store i1 true, i1* %mark".to_string());
            }
            lines.push("  ret void".to_string());
        }
        lines.push("call:".to_string());
        if has_mark {
            lines.extend(self.define_slow_push(name, llvm_ty, ops));
        } else {
            let operands = slow.operands();
            lines.extend(slow.before);
            lines.extend([
                format!("  store {llvm_ty} %value, {llvm_ty}* %value_slot"),
                format!("  %raw = bitcast {llvm_ty}* %value_slot to i8*"),
                format!(
                    "  call void @aic_rt_vec_push_counted({operands}, i64 {}, i8* %raw, i8* {ops}) cold",
                    llvm_size_of(llvm_ty)
                ),
            ]);
            lines.extend(slow.after);
        }
        lines.extend(["  ret void".to_string(), "}".to_string()]);
        self.deferred_fn_defs.push(lines);
    }

    /// The first steps of the push `name` with a mark. A build that counts or checks memory
    /// goes to the runtime for each push, and there the runtime also checks and sets the mark.
    /// So `--check-leaks` finds a wrong mark. In other builds LLVM removes this way.
    fn define_checked_push(&mut self, name: &str, llvm_ty: &str, ops: &str) -> [String; 5] {
        self.declare_runtime(
            "declare void @aic_rt_vec_push_checked(i8**, i64*, i64*, i64, i8*, i8*, i8*)",
        );
        let size = llvm_size_of(llvm_ty);
        self.deferred_fn_defs.push(vec![
            format!(
                "define internal void @{name}_checked(i8** %ptr_slot, i64* %len_slot, i64* %cap_slot, {llvm_ty} %value, i1* %mark) cold noinline {{"
            ),
            "entry:".to_string(),
            format!("  %value_slot = alloca {llvm_ty}"),
            format!("  store {llvm_ty} %value, {llvm_ty}* %value_slot"),
            format!("  %raw = bitcast {llvm_ty}* %value_slot to i8*"),
            "  %mark_slot = alloca i8".to_string(),
            "  %known = load i1, i1* %mark".to_string(),
            "  %known_byte = zext i1 %known to i8".to_string(),
            "  store i8 %known_byte, i8* %mark_slot".to_string(),
            // A `drop` method can panic in the call.
            "  store i1 false, i1* %mark".to_string(),
            format!(
                "  call void @aic_rt_vec_push_checked(i8** %ptr_slot, i64* %len_slot, i64* %cap_slot, i64 {size}, i8* %raw, i8* {ops}, i8* %mark_slot)"
            ),
            "  %next_byte = load i8, i8* %mark_slot".to_string(),
            "  %next = icmp ne i8 %next_byte, 0".to_string(),
            "  store i1 %next, i1* %mark".to_string(),
            "  ret void".to_string(),
            "}".to_string(),
        ]);
        [
            CHOOSE_PART[0].to_string(),
            "  br i1 %inline, label %check, label %checked".to_string(),
            "checked:".to_string(),
            format!(
                "  call void @{name}_checked(i8** %ptr_slot, i64* %len_slot, i64* %cap_slot, {llvm_ty} %value, i1* %mark)"
            ),
            "  ret void".to_string(),
        ]
    }

    /// The call of the runtime for the push `name` with a mark, in a function of its own.
    /// Returns the lines that call it.
    ///
    /// With this part inside, the push is as large as LLVM puts in the place of a call, and one
    /// step more makes it a real call in each function with a push (`cost=230, threshold=225`).
    fn define_slow_push(&mut self, name: &str, llvm_ty: &str, ops: &str) -> Vec<String> {
        let has_drops = ops != "null";
        // The same choice as in `SlowCall`: the slots of the caller, or only their values.
        let ([ptr, len, cap], result) = match has_drops {
            true => (
                ["i8** %ptr_slot", "i64* %len_slot", "i64* %cap_slot"],
                "void",
            ),
            false => (["i8* %ptr", "i64 %len", "i64 %cap"], "{ i8*, i64 }"),
        };
        let mut lines = vec![
            format!(
                "define internal {result} @{name}_slow({ptr}, {len}, {cap}, {llvm_ty} %value) cold noinline {{"
            ),
            "entry:".to_string(),
            format!("  %value_slot = alloca {llvm_ty}"),
        ];
        if !has_drops {
            for (name, ty) in SLOTS {
                lines.extend([
                    format!("  %{name}_slot = alloca {ty}"),
                    format!("  store {ty} %{name}, {ty}* %{name}_slot"),
                ]);
            }
        }
        lines.extend([
            format!("  store {llvm_ty} %value, {llvm_ty}* %value_slot"),
            format!("  %raw = bitcast {llvm_ty}* %value_slot to i8*"),
            format!(
                "  call void @aic_rt_vec_push_counted(i8** %ptr_slot, i64* %len_slot, i64* %cap_slot, i64 {}, i8* %raw, i8* {ops})",
                llvm_size_of(llvm_ty)
            ),
        ]);
        // The runtime can add an element to a buffer that has a second owner, and a `drop` method
        // can panic in the call. So the next push asks again.
        let mut call = vec![
            "  %len_old = load i64, i64* %len_slot".to_string(),
            "  store i1 false, i1* %mark".to_string(),
        ];
        if has_drops {
            lines.push("  ret void".to_string());
            call.push(format!(
                "  call void @{name}_slow({ptr}, {len}, {cap}, {llvm_ty} %value) cold"
            ));
        } else {
            lines.extend(
                [
                    "  %ptr_new = load i8*, i8** %ptr_slot",
                    "  %cap_new = load i64, i64* %cap_slot",
                    "  %half = insertvalue { i8*, i64 } undef, i8* %ptr_new, 0",
                    "  %both = insertvalue { i8*, i64 } %half, i64 %cap_new, 1",
                    "  ret { i8*, i64 } %both",
                ]
                .map(str::to_string),
            );
            call.extend([
                "  %ptr_old = load i8*, i8** %ptr_slot".to_string(),
                "  %cap_old = load i64, i64* %cap_slot".to_string(),
                format!(
                    "  %grown = call {result} @{name}_slow(i8* %ptr_old, i64 %len_old, i64 %cap_old, {llvm_ty} %value) cold"
                ),
                format!("  %ptr_new = extractvalue {result} %grown, 0"),
                "  store i8* %ptr_new, i8** %ptr_slot".to_string(),
                format!("  %cap_new = extractvalue {result} %grown, 1"),
                "  store i64 %cap_new, i64* %cap_slot".to_string(),
            ]);
        }
        call.extend([
            "  %len_new = add nuw i64 %len_old, 1".to_string(),
            "  store i64 %len_new, i64* %len_slot".to_string(),
        ]);
        lines.push("}".to_string());
        self.deferred_fn_defs.push(lines);
        call
    }
}
