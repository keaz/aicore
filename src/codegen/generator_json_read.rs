//! `json.decode_with` and `from_json()`: reads a value of any type from JSON.
//!
//! Each type that is no number, `Bool`, `Char`, `String` or `()` gets one function,
//! `i64 @aic_json_read_N(i8* %json, T* %out, E* %error)`. `%json` is the place in the text
//! (`AicJsonReader` in `runtime/json_read.c`), which the function moves behind its value.
//! It fills the slot `%out` in place and returns 0 or the code of an error, as the
//! functions of `generator_json_write.rs` do.
//!
//! `@aic_json_decode_N`, which the call uses, first reads a text that nobody has checked,
//! in one pass. When that does not work, it lets the runtime check the whole text and
//! reads it again with the same functions, now in the order of the type. So an error is
//! always the first one in that order, and a text that is no JSON has the error of the
//! check. A type with code of the program in it (`from_json`, an invariant) only has the
//! second way: the program would see values of a text that is no JSON, and some twice.
//!
//! The slot starts as zeros, and it is a value at each moment: an empty text, an empty
//! `Vec`, a map with no handle. So `@aic_json_decode_N` can release what is there after an
//! error or a panic. The drop flags stay zero until the whole
//! value is there ([`Generator::arm_drop_flags_fn`]): `drop` never runs for a value that
//! the program did not get.

use super::generator_json_path::JsonPart;
use super::generator_json_write::{is_json_value, push_function_end, HAS_ERROR};
use super::generator_memory::{drop_flag_index, is_vec_type, llvm_size_of, GlueKind};
use super::generator_traits::{field_parts, is_named, payload_parts};
use super::*;
use crate::core_traits::CoreTrait;

/// A name: pointer and length.
pub(super) const SLICE_TYPE: &str = "{ i8*, i64 }";
/// The code of the first way for a text that needs the second one,
/// `AIC_RT_JSON_READ_AGAIN` in the runtime.
const READ_AGAIN: i64 = 9;
/// The code of `MissingField`.
const MISSING_FIELD: i64 = 3;
/// The room for an `AicJsonReader` and for an `AicJsonObject` without fields, in words.
const READER_WORDS: usize = 6;
const OBJECT_WORDS: usize = 11;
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

    /// `define i64 @f(i8* %ptr, i64 %len, T* %out, E* %error)`: reads a whole text that
    /// nobody has checked. `%out` gets a value only without an error.
    fn json_decode_fn(&mut self, ty: &LType, error_ty: &LType) -> String {
        let key = format!("json decode {ty:?}");
        if let Some(name) = self.memory_ops_globals.get(&key) {
            return name.clone();
        }
        let name = format!("aic_json_decode_{}", self.memory_ops_globals.len());
        self.memory_ops_globals.insert(key, name.clone());
        for (function, params) in [("start", "i8*, i8*, i64, i64"), ("end", "i8*")] {
            self.declare_runtime(&format!(
                "declare i64 @aic_rt_json_read_{function}({params})"
            ));
        }
        let (llvm_ty, error_llvm) = (llvm_slot_type(ty), llvm_type(error_ty));
        let only_checked = i64::from(self.reads_with_program_code(ty));
        let mut lines = self.json_read_head(&name, "i8* %ptr, i64 %len", ty, error_ty);
        lines.extend([
            format!("  %place = alloca [{READER_WORDS} x i64]"),
            format!("  %json = bitcast [{READER_WORDS} x i64]* %place to i8*"),
            "  %is_checked_slot = alloca i64".to_string(),
            format!("  store i64 {only_checked}, i64* %is_checked_slot"),
            format!("  %slot = alloca {llvm_ty}"),
            format!("  store {llvm_ty} zeroinitializer, {llvm_ty}* %slot"),
        ]);
        let mut cleanup = Vec::new();
        self.push_owned_slot(ty, "%slot", &mut lines, &mut cleanup);
        lines.extend([
            "  br label %read".to_string(),
            "read:".to_string(),
            "  %is_checked = load i64, i64* %is_checked_slot".to_string(),
        ]);
        let start = lines.len();
        lines.push(
            "  %started = call i64 @aic_rt_json_read_start(i8* %json, i8* %ptr, i64 %len, i64 %is_checked)"
                .to_string(),
        );
        self.push_json_step("%started", &mut lines);
        self.push_json_read(ty, "%slot", &mut lines);
        lines.push("  %ended = call i64 @aic_rt_json_read_end(i8* %json)".to_string());
        self.push_json_step("%ended", &mut lines);
        for line in &mut lines[start..] {
            if let Some(jump) = line.strip_suffix("label %finish") {
                *line = format!("{jump}label %failed");
            }
        }
        self.push_arm(ty, "%slot", &mut lines);
        lines.extend([
            format!("  %value = load {llvm_ty}, {llvm_ty}* %slot"),
            format!("  store {llvm_ty} %value, {llvm_ty}* %out"),
            format!("  store {llvm_ty} zeroinitializer, {llvm_ty}* %slot"),
            "  br label %finish".to_string(),
            "failed:".to_string(),
            "  %is_final = icmp ne i64 %is_checked, 0".to_string(),
            "  br i1 %is_final, label %finish, label %again".to_string(),
            "again:".to_string(),
            format!("  %rest = load {llvm_ty}, {llvm_ty}* %slot"),
            format!("  store {llvm_ty} zeroinitializer, {llvm_ty}* %slot"),
        ]);
        if self.type_has_shared(ty) {
            let release = self.memory_glue(GlueKind::Release, ty);
            lines.push(format!("  call void @{release}({llvm_ty} %rest)"));
        }
        let release = self.memory_glue(GlueKind::Release, error_ty);
        lines.extend([
            format!("  %first_error = load {error_llvm}, {error_llvm}* %error"),
            format!("  store {error_llvm} zeroinitializer, {error_llvm}* %error"),
            format!("  call void @{release}({error_llvm} %first_error)"),
            "  store i64 0, i64* %code".to_string(),
            "  store i64 1, i64* %is_checked_slot".to_string(),
            "  br label %read".to_string(),
        ]);
        push_function_end(cleanup, &mut lines);
        self.deferred_fn_defs.push(lines);
        name
    }

    /// Whether reading a value of `ty` runs code of the program.
    fn reads_with_program_code(&mut self, ty: &LType) -> bool {
        let mut seen = BTreeSet::new();
        let mut left = vec![ty.clone()];
        while let Some(part) = left.pop() {
            if self.core_impl(CoreTrait::Deserialize, &part).is_some()
                || self.has_checked_invariant(&part)
            {
                return true;
            }
            if seen.insert(render_type(&part)) {
                left.extend(self.json_parts_of(&part));
            }
        }
        false
    }

    /// `source` are the parameters for the text.
    fn json_read_head(
        &mut self,
        name: &str,
        source: &str,
        ty: &LType,
        error_ty: &LType,
    ) -> Vec<String> {
        let mut lines = vec![
            format!(
                "define internal i64 @{name}({source}, {}* %out, {}* %error) {{",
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

    /// Reads the next value into the slot `out`.
    fn push_json_read(&mut self, ty: &LType, out: &str, lines: &mut Vec<String>) {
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
                    "  {code} = call i64 @{function}(i8* %json, {llvm_ty}* {out}, {}* %error)",
                    llvm_type(&error_ty)
                ));
                self.push_json_step(&code, lines);
                return;
            }
        };
        self.declare_runtime(&format!(
            "declare i64 @aic_rt_json_read_{name}(i8*{params})"
        ));
        if !args.is_empty() {
            lines.push(format!("  {raw} = bitcast {llvm_ty}* {out} to i8*"));
        }
        lines.push(format!(
            "  {code} = call i64 @aic_rt_json_read_{name}(i8* %json{args})"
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
        let mut lines = self.json_read_head(&name, "i8* %json", ty, error_ty);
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
            let json = self.push_next_json_value(ty, lines).unwrap_or_default();
            let llvm_ty = llvm_type(ty);
            lines.push(format!("  store {llvm_ty} {json}, {llvm_ty}* %out"));
        } else if let Some(contents) = self.box_contents(ty) {
            self.push_json_read_box(ty, &contents, lines);
        } else if let Some(contents) = self.newtype_contents(ty) {
            let part = self.push_place_of_part(ty, "%out", 0, lines);
            self.push_json_read(&contents, &part, lines);
            self.push_json_invariant(ty, lines);
        } else if is_vec_type(ty) {
            self.push_json_read_vec(ty, lines);
        } else if is_named(ty, "Map") {
            return self.push_json_read_map(ty, lines);
        } else if let LType::Struct(layout) = ty {
            self.push_json_read_struct(ty, layout, lines);
        } else if let LType::Enum(layout) = ty {
            self.push_json_read_enum(ty, layout, error_ty, lines);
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

    /// The room for an object with `count` fields that the function has a name for.
    fn push_json_object(count: usize, lines: &mut Vec<String>) {
        let object_ty = format!("[{} x i64]", OBJECT_WORDS + 2 * count);
        lines.extend([
            format!("  %object_slot = alloca {object_ty}"),
            format!("  %object = bitcast {object_ty}* %object_slot to i8*"),
        ]);
    }

    /// The fields come in the order of the runtime, and each one goes to its place.
    fn push_json_read_struct(
        &mut self,
        ty: &LType,
        layout: &Rc<StructLayoutType>,
        lines: &mut Vec<String>,
    ) {
        let fields = self.json_fields(layout);
        let names: Vec<&str> = fields.iter().map(|(_, name)| name.as_str()).collect();
        let list = self.json_names_operand(&names);
        let count = names.len();
        for function in ["object", "field"] {
            self.declare_runtime(&format!(
                "declare i64 @aic_rt_json_read_{function}(i8*, i8*, i64, i8*)"
            ));
        }
        Self::push_json_object(count, lines);
        lines.push(format!(
            "  %opened = call i64 @aic_rt_json_read_object(i8* %json, i8* {list}, i64 {count}, i8* %object)"
        ));
        self.push_json_step("%opened", lines);
        lines.extend([
            "  br label %fields".to_string(),
            "fields:".to_string(),
            format!(
                "  %field = call i64 @aic_rt_json_read_field(i8* %json, i8* {list}, i64 {count}, i8* %object)"
            ),
            "  switch i64 %field, label %no_field [".to_string(),
        ]);
        lines.extend((0..count).map(|index| format!("    i64 {index}, label %field_{index}")));
        lines.extend([
            format!("    i64 {count}, label %all_fields"),
            "  ]".to_string(),
        ]);
        for (field, (index, name)) in fields.iter().enumerate() {
            lines.push(format!("field_{field}:"));
            self.push_json_part(JsonPart::Field(name), lines, |this, lines| {
                let part = this.push_place_of_part(ty, "%out", *index, lines);
                this.push_json_read(&layout.fields[*index].ty, &part, lines);
            });
            lines.push("  br label %fields".to_string());
        }
        lines.push("no_field:".to_string());
        if count > 0 {
            lines.extend([
                "  %is_missing = icmp slt i64 %field, -1".to_string(),
                "  br i1 %is_missing, label %missing, label %unread".to_string(),
                "missing:".to_string(),
                "  %missing_field = sub i64 -2, %field".to_string(),
                format!("  %names = bitcast i8* {list} to {SLICE_TYPE}*"),
                format!(
                    "  %missing_place = getelementptr inbounds {SLICE_TYPE}, {SLICE_TYPE}* %names, i64 %missing_field"
                ),
                format!("  %missing_name = load {SLICE_TYPE}, {SLICE_TYPE}* %missing_place"),
            ]);
            lines.push(format!("  store i64 {MISSING_FIELD}, i64* %code"));
            self.push_json_error_in(JsonPart::FieldNamed("%missing_name"), lines);
            lines.push("unread:".to_string());
        }
        lines.extend([
            format!("  store i64 {READ_AGAIN}, i64* %code"),
            "  br label %finish".to_string(),
            "all_fields:".to_string(),
        ]);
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
    ) {
        let string = llvm_type(&LType::String);
        for (function, params) in [
            ("enum", "i8*, i8*"),
            ("variant", "i8*, i8*, i8*, i64, i64*, i8*"),
            ("enum_end", "i8*, i8*"),
        ] {
            self.declare_runtime(&format!(
                "declare i64 @aic_rt_json_read_{function}({params})"
            ));
        }
        let parts = ["tag", "value"];
        Self::push_json_object(parts.len(), lines);
        lines.push(
            "  %opened = call i64 @aic_rt_json_read_enum(i8* %json, i8* %object)".to_string(),
        );
        self.push_json_step("%opened", lines);
        for (index, name) in parts.into_iter().enumerate() {
            let object_ty = format!("[{} x i64]", OBJECT_WORDS + 2 * parts.len());
            let [word, place, ptr, is_missing, code] = [(); 5].map(|()| self.new_temp());
            self.push_json_part(JsonPart::Field(name), lines, |this, lines| {
                lines.extend([
                    format!(
                        "  {word} = getelementptr inbounds {object_ty}, {object_ty}* %object_slot, i64 0, i64 {}",
                        OBJECT_WORDS + 2 * index
                    ),
                    format!("  {place} = bitcast i64* {word} to i8**"),
                    format!("  {ptr} = load i8*, i8** {place}"),
                    format!("  {is_missing} = icmp eq i8* {ptr}, null"),
                    format!("  {code} = select i1 {is_missing}, i64 {MISSING_FIELD}, i64 0"),
                ]);
                this.push_json_step(&code, lines);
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
                "  %tag_code = call i64 @aic_rt_json_read_variant(i8* %json, i8* %object, i8* {names_list}, i64 {}, i64* %index_slot, i8* %unknown_raw)",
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
                this.push_json_read(&payload_ty, &part, lines);
            });
            lines.push("  br label %has_value".to_string());
        }
        lines.push("plain:".to_string());
        self.push_json_part(JsonPart::Field("value"), lines, |this, lines| {
            this.push_json_read(&LType::Unit, "", lines);
        });
        lines.extend([
            "  br label %has_value".to_string(),
            "has_value:".to_string(),
            "  %closed = call i64 @aic_rt_json_read_enum_end(i8* %json, i8* %object)".to_string(),
        ]);
        self.push_json_step("%closed", lines);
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
        self.push_json_read(contents, "%cell", lines);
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

    /// Starts the loop over the items of a list or a map. `next` is the call that moves to
    /// the next one, or returns -1 behind the last one. It counts them in `%items_read`.
    fn push_json_loop_start(&mut self, next: &str, lines: &mut Vec<String>) {
        lines.extend([
            "  %items_read = alloca i64".to_string(),
            "  store i64 0, i64* %items_read".to_string(),
            "  br label %loop".to_string(),
            "loop:".to_string(),
            format!("  %next = call i64 @aic_rt_json_read_{next}"),
            "  %is_end = icmp eq i64 %next, -1".to_string(),
            "  br i1 %is_end, label %finish, label %item".to_string(),
            "item:".to_string(),
        ]);
        self.push_json_step("%next", lines);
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
        self.declare_runtime("declare i64 @aic_rt_json_read_item(i8*, i64*)");
        let [ptr, len, cap] =
            [0, 1, 2].map(|part| self.push_place_of_part(ty, "%out", part, lines));
        lines.extend([
            format!("  %empty = alloca {item_llvm}"),
            format!("  store {item_llvm} zeroinitializer, {item_llvm}* %empty"),
            format!("  %empty_raw = bitcast {item_llvm}* %empty to i8*"),
            format!("  %buffer = bitcast i64* {ptr} to i8**"),
        ]);
        self.push_json_loop_start("item(i8* %json, i64* %items_read)", lines);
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
            this.push_json_read(&item_ty, "%place", lines);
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
        self.declare_runtime("declare i64 @aic_rt_json_read_map(i8*)");
        self.declare_runtime("declare i64 @aic_rt_json_read_entry(i8*, i64*, i64, i8*)");
        lines.push("  %started = call i64 @aic_rt_json_read_map(i8* %json)".to_string());
        self.push_json_step("%started", lines);
        let descriptor = self.map_type_operand(&types);
        let handle_place = self.push_place_of_part(ty, "%out", 0, lines);
        lines.extend([
            format!("  %opened = call i64 @aic_rt_map_new(i8* {descriptor}, i64* {handle_place})"),
            "  %is_open_map = icmp eq i64 %opened, 0".to_string(),
            "  %open_code = select i1 %is_open_map, i64 0, i64 7".to_string(),
        ]);
        self.push_json_step("%open_code", lines);
        lines.push(format!("  %handle = load i64, i64* {handle_place}"));
        self.push_json_loop_start(
            "entry(i8* %json, i64* %items_read, i64 %handle, i8* %key_raw)",
            lines,
        );
        let string = llvm_type(&LType::String);
        lines.push(format!("  %name = load {string}, {string}* %key"));
        self.push_json_part(JsonPart::Key("%name"), lines, |this, lines| {
            this.push_json_read(&types.value, "%entry_value", lines);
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

    /// The next value as a `JsonValue`.
    fn push_next_json_value(&mut self, ty: &LType, lines: &mut Vec<String>) -> Option<String> {
        let span = crate::span::Span::new(0, 0);
        let (_, raw_index, kind_index, kind_ty) = self.json_value_layout(ty, span)?;
        let has_kinds = matches!(&kind_ty, LType::Enum(layout)
            if layout.variants.iter().map(|it| it.name.as_str()).eq(KINDS));
        if !has_kinds {
            self.refuse_json(ty);
            return None;
        }
        self.declare_runtime("declare i64 @aic_rt_json_read_value(i8*, i8*, i64*)");
        let (llvm_ty, kind_llvm) = (llvm_type(ty), llvm_type(&kind_ty));
        let string = llvm_type(&LType::String);
        lines.extend([
            format!("  %raw_slot = alloca {string}"),
            "  %kind_slot = alloca i64".to_string(),
            format!("  %raw_slot_raw = bitcast {string}* %raw_slot to i8*"),
            "  %value_code = call i64 @aic_rt_json_read_value(i8* %json, i8* %raw_slot_raw, i64* %kind_slot)"
                .to_string(),
        ]);
        self.push_json_step("%value_code", lines);
        lines.extend([
            format!("  %raw = load {string}, {string}* %raw_slot"),
            "  %kind_code = load i64, i64* %kind_slot".to_string(),
            "  %kind_tag = trunc i64 %kind_code to i32".to_string(),
            format!("  %kind = insertvalue {kind_llvm} zeroinitializer, i32 %kind_tag, 0"),
            format!(
                "  %with_raw = insertvalue {llvm_ty} zeroinitializer, {string} %raw, {raw_index}"
            ),
            format!(
                "  %read_value = insertvalue {llvm_ty} %with_raw, {kind_llvm} %kind, {kind_index}"
            ),
        ]);
        Some("%read_value".to_string())
    }

    /// Calls `from_json` of the program with the next value.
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
        let Some(json) = self.push_next_json_value(&json_ty, lines) else {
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
