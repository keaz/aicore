//! `json.decode_with` and `from_json()`: reads a value of any type from JSON.
//!
//! Each type that is no number, `Bool`, `Char`, `String` or `()` gets one function,
//! `i64 @aic_json_read_N(i8* %ptr, i64 %len, T* %out, E* %error)`. The text is a part of
//! one that the runtime has checked. The function fills the slot `%out` in place and
//! returns 0 or the code of an error, as the functions of `generator_json_write.rs` do.
//!
//! The slot starts as zeros, and it is a value at each moment: an empty text, an empty
//! `Vec`, a map with no handle. So `@aic_json_decode_N`, which the call uses, can release
//! what is there after an error or a panic. The drop flags stay zero until the whole
//! value is there ([`Generator::arm_drop_flags_fn`]): `drop` never runs for a value that
//! the program did not get.

use super::generator_json_path::JsonPart;
use super::generator_json_write::{is_json_value, HAS_ERROR};
use super::generator_memory::{drop_flag_index, is_vec_type, llvm_size_of, GlueKind};
use super::generator_traits::{field_parts, is_named, payload_parts};
use super::*;
use crate::core_traits::CoreTrait;

/// A part of the text, or a name: pointer and length.
const SLICE_TYPE: &str = "{ i8*, i64 }";
/// The variants of `JsonKind` in the order of the numbers that the runtime has for them.
const KINDS: [&str; 6] = [
    "NullValue",
    "BoolValue",
    "NumberValue",
    "StringValue",
    "ArrayValue",
    "ObjectValue",
];

impl Generator<'_> {
    /// `Result[T, JsonError]` with the value of the type `T` in the `JsonValue` `json`.
    pub(super) fn gen_from_json(
        &mut self,
        json: &Value,
        result_ty: &LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let (_, ty, error_ty, _, _) = self.result_layout_parts(result_ty, span)?;
        let (ptr, len, _) = self.json_raw_parts(json, span, fctx)?;
        let function = self.json_decode_fn(&ty, &error_ty);
        let (llvm_ty, error_llvm) = (llvm_slot_type(&ty), llvm_type(&error_ty));
        let out = self.alloc_entry_slot(&ty, fctx);
        let error = self.alloc_entry_slot(&error_ty, fctx);
        let [code, value] = [(); 2].map(|()| self.new_temp());
        fctx.lines.extend([
            format!("  store {llvm_ty} zeroinitializer, {llvm_ty}* {out}"),
            format!("  store {error_llvm} zeroinitializer, {error_llvm}* {error}"),
            format!(
                "  {code} = call i64 @{function}(i8* {ptr}, i64 {len}, {llvm_ty}* {out}, {error_llvm}* {error})"
            ),
            format!("  {value} = load {llvm_ty}, {llvm_ty}* {out}"),
        ]);
        let value = Value {
            repr: (ty != LType::Unit).then_some(value),
            ty,
        };
        self.json_result(result_ty, value, &code, &error, span, fctx)
    }

    /// Like `@aic_json_read_N`, for a text that nobody has checked. `%out` gets a value
    /// only without an error.
    fn json_decode_fn(&mut self, ty: &LType, error_ty: &LType) -> String {
        let key = format!("json decode {ty:?}");
        if let Some(name) = self.memory_ops_globals.get(&key) {
            return name.clone();
        }
        let name = format!("aic_json_decode_{}", self.memory_ops_globals.len());
        self.memory_ops_globals.insert(key, name.clone());
        self.declare_runtime("declare i64 @aic_rt_json_document(i8*, i64, i8**, i64*)");
        let llvm_ty = llvm_slot_type(ty);
        let mut lines = self.json_read_head(&name, ty, error_ty);
        lines.extend([
            "  %start_slot = alloca i8*".to_string(),
            "  %size_slot = alloca i64".to_string(),
            format!("  %slot = alloca {llvm_ty}"),
            format!("  store {llvm_ty} zeroinitializer, {llvm_ty}* %slot"),
        ]);
        let mut cleanup = Vec::new();
        self.push_owned_slot(ty, "%slot", &mut lines, &mut cleanup);
        lines.push(
            "  %checked = call i64 @aic_rt_json_document(i8* %ptr, i64 %len, i8** %start_slot, i64* %size_slot)"
                .to_string(),
        );
        self.push_json_step("%checked", &mut lines);
        lines.extend([
            "  %start = load i8*, i8** %start_slot".to_string(),
            "  %size = load i64, i64* %size_slot".to_string(),
        ]);
        self.push_json_read(ty, ["%start", "%size", "%slot"], &mut lines);
        self.push_arm(ty, "%slot", &mut lines);
        lines.extend([
            format!("  %value = load {llvm_ty}, {llvm_ty}* %slot"),
            format!("  store {llvm_ty} %value, {llvm_ty}* %out"),
            format!("  store {llvm_ty} zeroinitializer, {llvm_ty}* %slot"),
        ]);
        self.push_json_end(cleanup, &mut lines);
        self.deferred_fn_defs.push(lines);
        name
    }

    fn json_read_head(&mut self, name: &str, ty: &LType, error_ty: &LType) -> Vec<String> {
        let mut lines = vec![
            format!(
                "define internal i64 @{name}(i8* %ptr, i64 %len, {}* %out, {}* %error) {{",
                llvm_slot_type(ty),
                llvm_type(error_ty)
            ),
            "entry:".to_string(),
        ];
        self.push_json_start(&mut lines);
        lines
    }

    /// The function owns what is in the slot `place`, from here on and until `cleanup`.
    fn push_owned_slot(
        &mut self,
        ty: &LType,
        place: &str,
        lines: &mut Vec<String>,
        cleanup: &mut Vec<String>,
    ) {
        if !self.type_has_shared(ty) {
            return;
        }
        let llvm_ty = llvm_type(ty);
        let release = self.memory_glue(GlueKind::Release, ty);
        let rest = self.new_temp();
        lines.push(unwind::own_slot(&release, &llvm_ty, place));
        cleanup.extend([
            unwind::disown(place),
            format!("  {rest} = load {llvm_ty}, {llvm_ty}* {place}"),
            format!("  call void @{release}({llvm_ty} {rest})"),
        ]);
    }

    /// Reads the text at `ptr` with the length `len` into the slot `out`.
    fn push_json_read(&mut self, ty: &LType, place: [&str; 3], lines: &mut Vec<String>) {
        let [ptr, len, out] = place;
        let llvm_ty = llvm_slot_type(ty);
        let raw = self.new_temp();
        let code = self.new_temp();
        let (name, params, args) = match ty {
            LType::Unit => ("null", "", String::new()),
            LType::Bool => ("bool", ", i8*", format!(", i8* {raw}")),
            LType::Char => ("char", ", i8*", format!(", i8* {raw}")),
            LType::String => ("string", ", i8*", format!(", i8* {raw}")),
            LType::Float32 => ("float", ", i8*, i64", format!(", i8* {raw}, i64 32")),
            LType::Float64 => ("float", ", i8*, i64", format!(", i8* {raw}, i64 64")),
            _ if is_integral_type(ty) => {
                let bits = integer_width_bits(ty).unwrap_or(64);
                let is_unsigned = i64::from(is_unsigned_integer_type(ty));
                let args = format!(", i8* {raw}, i64 {bits}, i64 {is_unsigned}");
                ("int", ", i8*, i64, i64", args)
            }
            _ => {
                let Some(error_ty) = self.json_error_type(crate::span::Span::new(0, 0)) else {
                    return;
                };
                let function = self.json_read_fn(ty, &error_ty);
                lines.push(format!(
                    "  {code} = call i64 @{function}(i8* {ptr}, i64 {len}, {llvm_ty}* {out}, {}* %error)",
                    llvm_type(&error_ty)
                ));
                self.push_json_step(&code, lines);
                return;
            }
        };
        self.declare_runtime(&format!(
            "declare i64 @aic_rt_json_read_{name}(i8*, i64{params})"
        ));
        if !args.is_empty() {
            lines.push(format!("  {raw} = bitcast {llvm_ty}* {out} to i8*"));
        }
        lines.push(format!(
            "  {code} = call i64 @aic_rt_json_read_{name}(i8* {ptr}, i64 {len}{args})"
        ));
        self.push_json_step(&code, lines);
    }

    fn json_read_fn(&mut self, ty: &LType, error_ty: &LType) -> String {
        let key = format!("json read {ty:?}");
        if let Some(name) = self.memory_ops_globals.get(&key) {
            return name.clone();
        }
        let name = format!("aic_json_read_{}", self.memory_ops_globals.len());
        self.memory_ops_globals.insert(key, name.clone());
        let mut lines = self.json_read_head(&name, ty, error_ty);
        let leave = self.push_json_enter(CoreTrait::Deserialize, ty, &mut lines);
        let mut cleanup = self.push_json_read_body(ty, error_ty, &mut lines);
        cleanup.extend(leave);
        self.push_json_end(cleanup, &mut lines);
        self.deferred_fn_defs.push(lines);
        name
    }

    /// Returns the code that gives back what the function owns.
    fn push_json_read_body(
        &mut self,
        ty: &LType,
        error_ty: &LType,
        lines: &mut Vec<String>,
    ) -> Vec<String> {
        if let Some(method) = self.core_impl(CoreTrait::Deserialize, ty) {
            self.push_from_json_method(ty, &method, error_ty, lines);
        } else if is_json_value(ty) {
            let json = self.push_json_value_of_text(ty, lines).unwrap_or_default();
            let llvm_ty = llvm_type(ty);
            lines.push(format!("  store {llvm_ty} {json}, {llvm_ty}* %out"));
        } else if let Some(contents) = self.box_contents(ty) {
            self.push_json_read_box(ty, &contents, lines);
        } else if let Some(contents) = self.newtype_contents(ty) {
            let part = self.push_place_of_part(ty, "%out", 0, lines);
            self.push_json_read(&contents, ["%ptr", "%len", &part], lines);
            self.push_json_invariant(ty, lines);
        } else if is_vec_type(ty) {
            self.push_json_read_vec(ty, lines);
        } else if is_named(ty, "Map") {
            return self.push_json_read_map(ty, lines);
        } else if let LType::Struct(layout) = ty {
            self.push_json_read_struct(ty, layout, lines);
        } else if let LType::Enum(layout) = ty {
            return self.push_json_read_enum(ty, layout, error_ty, lines);
        } else {
            self.refuse_json(ty);
        }
        Vec::new()
    }

    /// The address of part `index` of the value in the slot `place`.
    pub(super) fn push_place_of_part(
        &mut self,
        ty: &LType,
        place: &str,
        index: usize,
        lines: &mut Vec<String>,
    ) -> String {
        let llvm_ty = llvm_slot_type(ty);
        let part = self.new_temp();
        lines.push(format!(
            "  {part} = getelementptr inbounds {llvm_ty}, {llvm_ty}* {place}, i32 0, i32 {index}"
        ));
        part
    }

    /// A list of names for the runtime, as an `i8*` operand.
    fn json_names_operand(&mut self, names: &[&str]) -> String {
        if names.is_empty() {
            return "null".to_string();
        }
        let key = format!("json names {names:?}");
        let list_ty = format!("[{} x {SLICE_TYPE}]", names.len());
        let list = if let Some(list) = self.memory_ops_globals.get(&key) {
            list.clone()
        } else {
            let list = format!("aic_json_names_{}", self.memory_ops_globals.len());
            self.memory_ops_globals.insert(key, list.clone());
            let items: Vec<_> = (names.iter())
                .map(|name| {
                    let ptr = self.text_constant(name);
                    format!("{SLICE_TYPE} {{ i8* {ptr}, i64 {} }}", name.len())
                })
                .collect();
            self.globals.push(format!(
                "@{list} = private unnamed_addr constant {list_ty} [{}]",
                items.join(", ")
            ));
            list
        };
        format!("bitcast ({list_ty}* @{list} to i8*)")
    }

    /// Finds the values of the fields `names` in the object, as pointers and lengths.
    fn push_json_fields(
        &mut self,
        names: &[&str],
        lines: &mut Vec<String>,
    ) -> Vec<(String, String)> {
        self.declare_runtime("declare i64 @aic_rt_json_fields(i8*, i64, i8*, i64, i8*)");
        let list = self.json_names_operand(names);
        let slots_ty = format!("[{} x {SLICE_TYPE}]", names.len());
        let [slots, raw, code] = [(); 3].map(|()| self.new_temp());
        lines.extend([
            format!("  {slots} = alloca {slots_ty}"),
            format!("  {raw} = bitcast {slots_ty}* {slots} to i8*"),
            format!(
                "  {code} = call i64 @aic_rt_json_fields(i8* %ptr, i64 %len, i8* {list}, i64 {}, i8* {raw})",
                names.len()
            ),
        ]);
        self.push_json_step(&code, lines);
        let mut values = Vec::new();
        for index in 0..names.len() {
            let [place, slice, ptr, len] = [(); 4].map(|()| self.new_temp());
            lines.extend([
                format!(
                    "  {place} = getelementptr inbounds {slots_ty}, {slots_ty}* {slots}, i64 0, i64 {index}"
                ),
                format!("  {slice} = load {SLICE_TYPE}, {SLICE_TYPE}* {place}"),
                format!("  {ptr} = extractvalue {SLICE_TYPE} {slice}, 0"),
                format!("  {len} = extractvalue {SLICE_TYPE} {slice}, 1"),
            ]);
            values.push((ptr, len));
        }
        values
    }

    /// Ends with `MissingField` when the field was not there.
    fn push_json_has_field(&mut self, ptr: &str, lines: &mut Vec<String>) {
        let [is_missing, code] = [(); 2].map(|()| self.new_temp());
        lines.extend([
            format!("  {is_missing} = icmp eq i8* {ptr}, null"),
            format!("  {code} = select i1 {is_missing}, i64 3, i64 0"),
        ]);
        self.push_json_step(&code, lines);
    }

    fn push_json_read_struct(
        &mut self,
        ty: &LType,
        layout: &Rc<StructLayoutType>,
        lines: &mut Vec<String>,
    ) {
        let fields = self.json_fields(layout);
        let names: Vec<&str> = fields.iter().map(|(_, name)| name.as_str()).collect();
        let values = self.push_json_fields(&names, lines);
        for ((index, name), (ptr, len)) in fields.iter().zip(values) {
            self.push_json_part(JsonPart::Field(name), lines, |this, lines| {
                this.push_json_has_field(&ptr, lines);
                let part = this.push_place_of_part(ty, "%out", *index, lines);
                this.push_json_read(&layout.fields[*index].ty, [&ptr, &len, &part], lines);
            });
        }
        self.push_json_invariant(ty, lines);
    }

    /// The value at `%out` is complete, so its invariant has to hold.
    fn push_json_invariant(&mut self, ty: &LType, lines: &mut Vec<String>) {
        if let Some(holds) = self.json_invariant_fn(ty) {
            let llvm_ty = llvm_type(ty);
            let [value, is_valid, code] = [(); 3].map(|()| self.new_temp());
            lines.extend([
                format!("  {value} = load {llvm_ty}, {llvm_ty}* %out"),
                format!("  {is_valid} = call i1 @{holds}({llvm_ty} {value})"),
                format!("  {code} = select i1 {is_valid}, i64 0, i64 6"),
            ]);
            self.push_json_step(&code, lines);
        }
    }

    /// `define i1 @f(T %v)`: whether the invariant of the struct holds. The text comes
    /// from outside, so a value that breaks it is an error and no panic.
    fn json_invariant_fn(&mut self, ty: &LType) -> Option<String> {
        if !self.has_checked_invariant(ty) {
            return None;
        }
        let key = format!("json invariant {ty:?}");
        if let Some(name) = self.memory_ops_globals.get(&key) {
            return Some(name.clone());
        }
        let name = format!("aic_json_invariant_{}", self.memory_ops_globals.len());
        self.memory_ops_globals.insert(key, name.clone());
        let mut fctx = FnCtx::of_helper(&name, vec![ty.clone()], LType::Bool);
        let value = Value {
            ty: ty.clone(),
            repr: Some("%v".to_string()),
        };
        let span = crate::span::Span::new(0, 0);
        let holds = self.struct_invariant_holds(&value, span, &mut fctx)?;
        self.close_region(None, &mut fctx);
        let mut lines = vec![format!(
            "define internal i1 @{name}({} %v) {{",
            llvm_type(ty)
        )];
        generator_memory::hoist_allocas(&mut fctx.lines);
        lines.extend(fctx.lines);
        lines.extend([format!("  ret i1 {holds}"), "}".to_string()]);
        self.deferred_fn_defs.push(lines);
        Some(name)
    }

    fn push_json_read_enum(
        &mut self,
        ty: &LType,
        layout: &Rc<EnumLayoutType>,
        error_ty: &LType,
        lines: &mut Vec<String>,
    ) -> Vec<String> {
        let string = llvm_type(&LType::String);
        self.declare_runtime(
            "declare i64 @aic_rt_json_read_variant(i8*, i64, i8*, i64, i64*, i8*)",
        );
        let values = self.push_json_fields(&["tag", "value"], lines);
        let [(tag_ptr, tag_len), (value_ptr, value_len)] = &values[..] else {
            return Vec::new();
        };
        for (name, ptr) in [("tag", tag_ptr), ("value", value_ptr)] {
            self.push_json_part(JsonPart::Field(name), lines, |this, lines| {
                this.push_json_has_field(ptr, lines);
            });
        }
        let names: Vec<&str> = (layout.variants.iter())
            .map(|variant| variant.name.as_str())
            .collect();
        let names_list = self.json_names_operand(&names);
        let start = lines.len();
        lines.extend([
            "  %index_slot = alloca i64".to_string(),
            "  store i64 0, i64* %index_slot".to_string(),
            format!("  %unknown_slot = alloca {string}"),
            format!("  store {string} zeroinitializer, {string}* %unknown_slot"),
            format!("  %unknown_raw = bitcast {string}* %unknown_slot to i8*"),
            format!(
                "  %tag_code = call i64 @aic_rt_json_read_variant(i8* {tag_ptr}, i64 {tag_len}, i8* {names_list}, i64 {}, i64* %index_slot, i8* %unknown_raw)",
                names.len()
            ),
            format!("  %is_unknown = icmp eq i64 %tag_code, {HAS_ERROR}"),
            "  br i1 %is_unknown, label %unknown, label %known".to_string(),
            "unknown:".to_string(),
            format!("  %unknown_text = load {string}, {string}* %unknown_slot"),
        ]);
        let error = self.push_unknown_variant(error_ty, "%unknown_text", lines);
        self.push_json_error(error_ty, &error, lines);
        lines.push("known:".to_string());
        self.push_json_step("%tag_code", lines);
        self.push_json_part_since(JsonPart::Field("tag"), start, lines);
        let llvm_ty = llvm_type(ty);
        lines.extend([
            "  %index = load i64, i64* %index_slot".to_string(),
            "  %tag = trunc i64 %index to i32".to_string(),
            // The payload is empty until its value exists.
            format!("  %tagged = insertvalue {llvm_ty} zeroinitializer, i32 %tag, 0"),
            format!("  store {llvm_ty} %tagged, {llvm_ty}* %out"),
            "  switch i32 %tag, label %plain [".to_string(),
        ]);
        let payloads = payload_parts(layout);
        for (index, _) in &payloads {
            lines.push(format!("    i32 {index}, label %variant_{index}"));
        }
        lines.push("  ]".to_string());
        for (index, payload_ty) in payloads {
            lines.push(format!("variant_{index}:"));
            let part = self.push_place_of_part(ty, "%out", index + 1, lines);
            self.push_json_part(JsonPart::Field("value"), lines, |this, lines| {
                this.push_json_read(&payload_ty, [value_ptr, value_len, &part], lines);
            });
            lines.push("  br label %finish".to_string());
        }
        lines.push("plain:".to_string());
        self.push_json_part(JsonPart::Field("value"), lines, |this, lines| {
            this.push_json_read(&LType::Unit, [value_ptr, value_len, ""], lines);
        });
        Vec::new()
    }

    /// The error `UnknownVariant` with an empty path and the owned text `text`.
    fn push_unknown_variant(
        &mut self,
        error_ty: &LType,
        text: &str,
        lines: &mut Vec<String>,
    ) -> String {
        let index = match error_ty {
            LType::Enum(layout) => {
                let mut variants = layout.variants.iter();
                variants.position(|variant| variant.name == "UnknownVariant")
            }
            _ => None,
        };
        let Some(index) = index else {
            self.refuse_json(error_ty);
            return "zeroinitializer".to_string();
        };
        let llvm_ty = llvm_type(error_ty);
        let [tagged, error] = [(); 2].map(|()| self.new_temp());
        // The path is part 0 of the pair, and the text part 1.
        lines.extend([
            format!("  {tagged} = insertvalue {llvm_ty} zeroinitializer, i32 {index}, 0"),
            format!(
                "  {error} = insertvalue {llvm_ty} {tagged}, {} {text}, {}, 1",
                llvm_type(&LType::String),
                index + 1
            ),
        ]);
        error
    }

    /// A box with an empty value first, which the contents then go into.
    fn push_json_read_box(&mut self, ty: &LType, contents: &LType, lines: &mut Vec<String>) {
        let (llvm_ty, contents_llvm) = (llvm_type(ty), llvm_slot_type(contents));
        let value = self.push_new_box(ty, contents, "zeroinitializer", lines);
        let address = self.push_part(ty, &value, 0, lines);
        lines.extend([
            format!("  store {llvm_ty} {value}, {llvm_ty}* %out"),
            format!("  %cell = inttoptr i64 {address} to {contents_llvm}*"),
        ]);
        self.push_json_read(contents, ["%ptr", "%len", "%cell"], lines);
        self.push_hold_at(contents, "%cell", lines);
    }

    /// The value in the slot `place`, which is in a heap block, is there now.
    fn push_hold_at(&mut self, ty: &LType, place: &str, lines: &mut Vec<String>) {
        if self.type_has_self_holder(ty) {
            let llvm_ty = llvm_type(ty);
            let value = self.new_temp();
            lines.push(format!("  {value} = load {llvm_ty}, {llvm_ty}* {place}"));
            self.push_hold(ty, &value, lines);
        }
    }

    /// Starts the loop over the items of the list in the text. `next` is the call that
    /// moves to the next one, or returns -1 at the end.
    fn push_json_loop_start(&mut self, next: &str, lines: &mut Vec<String>) {
        lines.extend([
            "loop:".to_string(),
            format!("  %next = call i64 @aic_rt_json_next_{next}"),
            "  %is_end = icmp eq i64 %next, -1".to_string(),
            "  br i1 %is_end, label %finish, label %item".to_string(),
            "item:".to_string(),
        ]);
        self.push_json_step("%next", lines);
        lines.extend([
            "  %item_ptr = load i8*, i8** %item_ptr_slot".to_string(),
            "  %item_len = load i64, i64* %item_len_slot".to_string(),
        ]);
    }

    fn push_json_loop_slots(&mut self, lines: &mut Vec<String>) {
        lines.extend([
            "  %cursor = alloca i64".to_string(),
            "  store i64 0, i64* %cursor".to_string(),
            "  %item_ptr_slot = alloca i8*".to_string(),
            "  %item_len_slot = alloca i64".to_string(),
        ]);
    }

    /// Each item is an empty value at the end of the `Vec` first.
    fn push_json_read_vec(&mut self, ty: &LType, lines: &mut Vec<String>) {
        let LType::Struct(layout) = ty else {
            return;
        };
        let span = crate::span::Span::new(0, 0);
        let Some(item_ty) = self.vec_element_type(&layout.repr, span) else {
            return;
        };
        let item_llvm = llvm_slot_type(&item_ty);
        let ops = self.elem_ops_operand(&item_ty);
        self.declare_runtime("declare i64 @aic_rt_json_next_item(i8*, i64, i64*, i8**, i64*)");
        self.push_json_loop_slots(lines);
        let [ptr, len, cap] =
            [0, 1, 2].map(|part| self.push_place_of_part(ty, "%out", part, lines));
        lines.extend([
            format!("  %empty = alloca {item_llvm}"),
            format!("  store {item_llvm} zeroinitializer, {item_llvm}* %empty"),
            format!("  %empty_raw = bitcast {item_llvm}* %empty to i8*"),
            format!("  %buffer = bitcast i64* {ptr} to i8**"),
            "  br label %loop".to_string(),
        ]);
        self.push_json_loop_start(
            "item(i8* %ptr, i64 %len, i64* %cursor, i8** %item_ptr_slot, i64* %item_len_slot)",
            lines,
        );
        lines.extend([
            format!(
                "  call void @aic_rt_vec_push_counted(i8** %buffer, i64* {len}, i64* {cap}, i64 {}, i8* %empty_raw, i8* {ops})",
                llvm_size_of(&item_llvm)
            ),
            format!("  %items_raw = load i64, i64* {ptr}"),
            format!("  %items = inttoptr i64 %items_raw to {item_llvm}*"),
            format!("  %count = load i64, i64* {len}"),
            "  %last = sub i64 %count, 1".to_string(),
            format!("  %place = getelementptr inbounds {item_llvm}, {item_llvm}* %items, i64 %last"),
        ]);
        self.push_json_part(JsonPart::Item("%last"), lines, |this, lines| {
            this.push_json_read(&item_ty, ["%item_ptr", "%item_len", "%place"], lines);
        });
        self.push_hold_at(&item_ty, "%place", lines);
        lines.extend(["  br label %loop".to_string(), "done:".to_string()]);
    }

    /// The map takes over the key and the value of an entry when both are there.
    fn push_json_read_map(&mut self, ty: &LType, lines: &mut Vec<String>) -> Vec<String> {
        let mut cleanup = Vec::new();
        let span = crate::span::Span::new(0, 0);
        let Some(types) = self.map_types(ty, "JSON", span) else {
            return cleanup;
        };
        if types.key != LType::String {
            self.refuse_json(ty);
            return cleanup;
        }
        // Before the first step that can fail, because `cleanup` reads the slots.
        let slots = [("%key", &types.key), ("%entry_value", &types.value)];
        for (slot, ty) in slots {
            let llvm_ty = llvm_slot_type(ty);
            lines.extend([
                format!("  {slot} = alloca {llvm_ty}"),
                format!("  store {llvm_ty} zeroinitializer, {llvm_ty}* {slot}"),
                format!("  {slot}_raw = bitcast {llvm_ty}* {slot} to i8*"),
            ]);
            self.push_owned_slot(ty, slot, lines, &mut cleanup);
        }
        // The object, and no key twice.
        self.push_json_fields(&[], lines);
        let descriptor = self.map_type_operand(&types);
        let handle_place = self.push_place_of_part(ty, "%out", 0, lines);
        self.declare_runtime(
            "declare i64 @aic_rt_json_next_entry(i8*, i64, i64*, i8*, i8**, i64*)",
        );
        lines.extend([
            format!("  %opened = call i64 @aic_rt_map_new(i8* {descriptor}, i64* {handle_place})"),
            "  %is_open_map = icmp eq i64 %opened, 0".to_string(),
            "  %open_code = select i1 %is_open_map, i64 0, i64 7".to_string(),
        ]);
        self.push_json_step("%open_code", lines);
        lines.push(format!("  %handle = load i64, i64* {handle_place}"));
        self.push_json_loop_slots(lines);
        lines.push("  br label %loop".to_string());
        self.push_json_loop_start(
            "entry(i8* %ptr, i64 %len, i64* %cursor, i8* %key_raw, i8** %item_ptr_slot, i64* %item_len_slot)",
            lines,
        );
        let string = llvm_type(&LType::String);
        lines.push(format!("  %name = load {string}, {string}* %key"));
        self.push_json_part(JsonPart::Key("%name"), lines, |this, lines| {
            this.push_json_read(
                &types.value,
                ["%item_ptr", "%item_len", "%entry_value"],
                lines,
            );
        });
        let hash = self.push_map_hash(&types.key, "%name", lines);
        lines.extend([
            unwind::disown("%entry_value"),
            unwind::disown("%key"),
            format!(
                "  call void @aic_rt_map_insert(i8* {descriptor}, i64 %handle, i64 {hash}, i8* %key_raw, i8* %entry_value_raw)"
            ),
        ]);
        for (slot, ty) in slots {
            let llvm_ty = llvm_slot_type(ty);
            lines.push(format!(
                "  store {llvm_ty} zeroinitializer, {llvm_ty}* {slot}"
            ));
            self.push_owned_slot(ty, slot, lines, &mut Vec::new());
        }
        lines.extend(["  br label %loop".to_string(), "done:".to_string()]);
        cleanup
    }

    /// The `JsonValue` for the text of the function.
    fn push_json_value_of_text(&mut self, ty: &LType, lines: &mut Vec<String>) -> Option<String> {
        let span = crate::span::Span::new(0, 0);
        let (_, raw_index, kind_index, kind_ty) = self.json_value_layout(ty, span)?;
        let has_kinds = matches!(&kind_ty, LType::Enum(layout)
            if layout.variants.iter().map(|it| it.name.as_str()).eq(KINDS));
        if !has_kinds {
            self.refuse_json(ty);
            return None;
        }
        self.declare_runtime("declare void @aic_rt_json_read_value(i8*, i64, i8*, i64*)");
        let (llvm_ty, kind_llvm) = (llvm_type(ty), llvm_type(&kind_ty));
        let string = llvm_type(&LType::String);
        lines.extend([
            format!("  %raw_slot = alloca {string}"),
            "  %kind_slot = alloca i64".to_string(),
            format!("  %raw_slot_raw = bitcast {string}* %raw_slot to i8*"),
            "  call void @aic_rt_json_read_value(i8* %ptr, i64 %len, i8* %raw_slot_raw, i64* %kind_slot)"
                .to_string(),
            format!("  %raw = load {string}, {string}* %raw_slot"),
            "  %kind_code = load i64, i64* %kind_slot".to_string(),
            "  %kind_tag = trunc i64 %kind_code to i32".to_string(),
            format!("  %kind = insertvalue {kind_llvm} zeroinitializer, i32 %kind_tag, 0"),
            format!("  %with_raw = insertvalue {llvm_ty} zeroinitializer, {string} %raw, {raw_index}"),
            format!("  %json = insertvalue {llvm_ty} %with_raw, {kind_llvm} %kind, {kind_index}"),
        ]);
        Some("%json".to_string())
    }

    /// Calls `from_json` of the program with a `JsonValue` for the text.
    fn push_from_json_method(
        &mut self,
        ty: &LType,
        method: &ir::CallTypeArgs,
        error_ty: &LType,
        lines: &mut Vec<String>,
    ) {
        let span = crate::span::Span::new(0, 0);
        let Some(json_ty) = self.json_value_type(span) else {
            return;
        };
        let Some(ret) = self.core_impl_ret(method) else {
            return;
        };
        let Some((_, _, _, ok, err)) = self.result_layout_parts(&ret, span) else {
            return;
        };
        let Some(name) = self.method_llvm_name(method, span) else {
            return;
        };
        let Some(json) = self.push_json_value_of_text(&json_ty, lines) else {
            return;
        };
        let is_borrowed = self.modes_of_symbol(method.callee).first() == Some(&ParamMode::Use);
        let (ret_llvm, json_llvm) = (llvm_type(&ret), llvm_type(&json_ty));
        if is_borrowed {
            self.push_owned_value(&json_ty, &json, lines);
        }
        lines.push(format!(
            "  %made = call {ret_llvm} @{name}({json_llvm} {json})"
        ));
        if is_borrowed {
            self.push_owned_value(&ret, "%made", lines);
            self.push_owned_release(&json_ty, &json, lines);
            lines.push(unwind::disown("%made"));
        }
        let tag = self.push_part(&ret, "%made", 0, lines);
        lines.extend([
            format!("  %is_ok = icmp eq i32 {tag}, {ok}"),
            "  br i1 %is_ok, label %has_value, label %has_error".to_string(),
            "has_error:".to_string(),
        ]);
        let error = self.push_part(&ret, "%made", err + 1, lines);
        self.push_json_error(error_ty, &error, lines);
        lines.push("has_value:".to_string());
        if *ty != LType::Unit {
            let value = self.push_part(&ret, "%made", ok + 1, lines);
            let llvm_ty = llvm_type(ty);
            lines.push(format!("  store {llvm_ty} {value}, {llvm_ty}* %out"));
        }
    }

    // Drop flags

    fn push_arm(&mut self, ty: &LType, place: &str, lines: &mut Vec<String>) {
        if let Some(arm) = self.arm_drop_flags_fn(ty) {
            let raw = self.new_temp();
            lines.extend([
                format!("  {raw} = bitcast {}* {place} to i8*", llvm_slot_type(ty)),
                format!("  call void @{arm}(i8* {raw})"),
            ]);
        }
    }

    /// `define void @arm(i8* %raw)`: the value in the slot has to run `drop` from now on,
    /// and so do the values in it, also in its boxes and lists. Only for a new value,
    /// which has its blocks for itself. `None` when `ty` has no such values. A map has
    /// none (`E1362`), and what an `impl` of the program made is complete.
    fn arm_drop_flags_fn(&mut self, ty: &LType) -> Option<String> {
        if !self.type_can_run_drop(ty) || self.core_impl(CoreTrait::Deserialize, ty).is_some() {
            return None;
        }
        let key = format!("arm {ty:?}");
        if let Some(name) = self.memory_ops_globals.get(&key) {
            return Some(name.clone());
        }
        let name = format!("aic_mem_arm_{}", self.memory_ops_globals.len());
        self.memory_ops_globals.insert(key, name.clone());
        let llvm_ty = llvm_type(ty);
        let mut lines = vec![
            format!("define internal void @{name}(i8* %raw) {{"),
            "entry:".to_string(),
            format!("  %place = bitcast i8* %raw to {llvm_ty}*"),
        ];
        if let Some(index) = drop_flag_index(ty) {
            let flag = self.push_place_of_part(ty, "%place", index, &mut lines);
            lines.push(format!("  store i64 1, i64* {flag}"));
        }
        if let Some(contents) = self.box_contents(ty) {
            let slot = self.push_place_of_part(ty, "%place", 0, &mut lines);
            lines.extend([
                format!("  %address = load i64, i64* {slot}"),
                format!(
                    "  %cell = inttoptr i64 %address to {}*",
                    llvm_slot_type(&contents)
                ),
            ]);
            self.push_arm(&contents, "%cell", &mut lines);
        } else if is_vec_type(ty) {
            self.push_arm_items(ty, &mut lines);
        } else if let LType::Struct(layout) = ty {
            for (index, part_ty) in field_parts(layout) {
                if self.arm_drop_flags_fn(&part_ty).is_some() {
                    let part = self.push_place_of_part(ty, "%place", index, &mut lines);
                    self.push_arm(&part_ty, &part, &mut lines);
                }
            }
        } else if let LType::Enum(layout) = ty {
            let mut arms = payload_parts(layout);
            arms.retain(|(_, payload_ty)| self.arm_drop_flags_fn(payload_ty).is_some());
            lines.push(format!("  %v = load {llvm_ty}, {llvm_ty}* %place"));
            self.push_tag_switch(&llvm_ty, &arms, &mut lines);
            for (index, payload_ty) in arms {
                lines.push(format!("variant_{index}:"));
                let part = self.push_place_of_part(ty, "%place", index + 1, &mut lines);
                self.push_arm(&payload_ty, &part, &mut lines);
                lines.push("  br label %done".to_string());
            }
            lines.push("done:".to_string());
        }
        lines.extend(["  ret void".to_string(), "}".to_string()]);
        let mut body = lines.split_off(1);
        generator_memory::hoist_allocas(&mut body);
        lines.extend(body);
        self.deferred_fn_defs.push(lines);
        Some(name)
    }

    /// Arms each item of the `Vec` at `%place`.
    fn push_arm_items(&mut self, ty: &LType, lines: &mut Vec<String>) {
        let llvm_ty = llvm_type(ty);
        lines.push(format!("  %v = load {llvm_ty}, {llvm_ty}* %place"));
        let Some(items) = self.push_items(ty, "%v", lines) else {
            return;
        };
        let item_llvm = llvm_slot_type(&items.ty);
        self.push_loop_start(&items.len, lines);
        lines.push(format!(
            "  %item_place = getelementptr inbounds {item_llvm}, {item_llvm}* {}, i64 %index",
            items.ptr
        ));
        self.push_arm(&items.ty, "%item_place", lines);
        self.push_loop_end(lines);
    }
}
