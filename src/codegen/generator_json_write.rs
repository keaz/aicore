//! `json.encode` and `to_json()`: writes a value of any type as JSON.
//!
//! Each type that is no number, `Bool`, `Char`, `String` or `()` gets one function,
//! `i64 @aic_json_write_N(T %v, i8* %text, E* %error)`. It adds the JSON of `%v` to
//! `%text`, the buffer of `aic_rt_text_add`, and returns 0 or the code of an error.
//! One more function per call type, `@aic_json_encode_N`, owns the buffer and checks the
//! whole text at the end, which keeps the limits for the depth and the size in one place.
//!
//! The codes are those of the C runtime, in the order of `JsonError`. [`HAS_ERROR`]
//! stands for the value in `%error`: an error that an `impl` of the program returned, or
//! one with a text.
//!
//! The functions have one exit, `finish`, which returns the code in the slot `%code` and
//! gives back what the function owns ([`Generator::push_json_step`]).
//!
//! The forms: a struct is an object with its fields in the order of their names, and a
//! tuple one with the names "0", "1"; an enum is `{"tag":"Name","value":..}`, also
//! `Option` and `Result`; a `Vec` is an array; a `Map` with `String` keys is an object in
//! the order of the keys; a box and a newtype are the value in it. A type with an
//! `impl Serialize` has the form that the `impl` returns.

use super::generator_json_path::JsonPart;
use super::generator_memory::{hoist_allocas, is_vec_type, GlueKind};
use super::generator_traits::{field_parts, is_named, TEXT_TYPE};
use super::*;
use crate::core_traits::CoreTrait;

/// The error code for "the error is in the slot `%error`".
pub(super) const HAS_ERROR: i64 = 8;

/// Whether the value has any JSON text in it.
pub(super) fn is_json_value(ty: &LType) -> bool {
    is_named(ty, "JsonValue")
}

impl Generator<'_> {
    /// The numbers and the names in the JSON text of the fields, sorted by these names:
    /// the order in the text.
    pub(super) fn json_fields(&self, layout: &StructLayoutType) -> Vec<(usize, String)> {
        let template = self.struct_templates.get(base_type_name(&layout.repr));
        let written = template.map(|template| template.written_names.as_slice());
        let names = layout.fields.iter().enumerate().map(|(index, field)| {
            let name = written.and_then(|names| names.get(index));
            (index, name.unwrap_or(&field.name).clone())
        });
        let mut names: Vec<_> = names.collect();
        names.sort_by(|a, b| a.1.cmp(&b.1));
        names
    }

    /// The type `JsonError` of `std.json`.
    pub(super) fn json_error_type(&mut self, span: crate::span::Span) -> Option<LType> {
        self.parse_type_repr("JsonError", span)
    }

    /// `Result[JsonValue, JsonError]` with the JSON of `value`.
    pub(super) fn gen_to_json(
        &mut self,
        value: &Value,
        result_ty: &LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let (_, json_ty, error_ty, _, _) = self.result_layout_parts(result_ty, span)?;
        let (_, _, _, kind_ty) = self.json_value_layout(&json_ty, span)?;
        let function = self.json_encode_fn(&value.ty, &error_ty);
        let error_llvm = llvm_type(&error_ty);
        let text = self.alloc_entry_slot(&LType::String, fctx);
        let kind = self.alloc_entry_slot(&LType::Int, fctx);
        let error = self.alloc_entry_slot(&error_ty, fctx);
        let [code, raw, kind_code] = [(); 3].map(|()| self.new_temp());
        fctx.lines.extend([
            format!("  store {TEXT_TYPE} zeroinitializer, {TEXT_TYPE}* {text}"),
            format!("  store i64 0, i64* {kind}"),
            format!("  store {error_llvm} zeroinitializer, {error_llvm}* {error}"),
            format!(
                "  {code} = call i64 @{function}({}, {TEXT_TYPE}* {text}, i64* {kind}, {error_llvm}* {error})",
                slot_operand(value, &value.ty)
            ),
            format!("  {raw} = load {TEXT_TYPE}, {TEXT_TYPE}* {text}"),
            format!("  {kind_code} = load i64, i64* {kind}"),
        ]);
        let raw = Value {
            ty: LType::String,
            repr: Some(raw),
        };
        let kind = self.build_json_kind_from_code(&kind_ty, &kind_code, span, fctx)?;
        let json = self.build_json_value_struct(&json_ty, raw, kind, span, fctx)?;
        self.json_result(result_ty, json, &code, &error, span, fctx)
    }

    /// `Ok(value)` for the code 0, and the error otherwise. `error` is the slot for
    /// [`HAS_ERROR`].
    pub(super) fn json_result(
        &mut self,
        result_ty: &LType,
        value: Value,
        code: &str,
        error: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let (_, _, error_ty, ok, err) = self.result_layout_parts(result_ty, span)?;
        let of_code = self.build_json_error_from_code(&error_ty, code, span, fctx)?;
        let llvm_ty = llvm_type(&error_ty);
        let [has_error, stored, chosen] = [(); 3].map(|()| self.new_temp());
        fctx.lines.extend([
            format!("  {has_error} = icmp eq i64 {code}, {HAS_ERROR}"),
            format!("  {stored} = load {llvm_ty}, {llvm_ty}* {error}"),
            format!(
                "  {chosen} = select i1 {has_error}, {llvm_ty} {stored}, {llvm_ty} {}",
                coerce_repr(&of_code, &error_ty)
            ),
        ]);
        let error = Value {
            ty: error_ty,
            repr: Some(chosen),
        };
        self.select_result(
            result_ty,
            (ok, value),
            (err, error),
            code,
            "json",
            span,
            fctx,
        )
    }

    /// `define i64 @f(T %v, String* %out, i64* %kind, E* %error)`: the whole text.
    fn json_encode_fn(&mut self, ty: &LType, error_ty: &LType) -> String {
        let key = format!("json encode {ty:?}");
        if let Some(name) = self.memory_ops_globals.get(&key) {
            return name.clone();
        }
        let name = format!("aic_json_encode_{}", self.memory_ops_globals.len());
        self.memory_ops_globals.insert(key, name.clone());
        let release = self.memory_glue(GlueKind::Release, &LType::String);
        self.declare_runtime("declare i64 @aic_rt_json_text_finish(i8*, i64*)");
        let mut lines = vec![
            format!(
                "define internal i64 @{name}({} %v, {TEXT_TYPE}* %out, i64* %kind, {}* %error) {{",
                llvm_slot_type(ty),
                llvm_type(error_ty)
            ),
            "entry:".to_string(),
        ];
        self.push_json_start(&mut lines);
        lines.extend([
            format!("  %slot = alloca {TEXT_TYPE}"),
            format!("  store {TEXT_TYPE} zeroinitializer, {TEXT_TYPE}* %slot"),
            format!("  %text = bitcast {TEXT_TYPE}* %slot to i8*"),
            // At each moment it is a `String` as well.
            unwind::own_slot(&release, TEXT_TYPE, "%slot"),
        ]);
        self.push_json_write(ty, "%v", &mut lines);
        lines.push("  %checked = call i64 @aic_rt_json_text_finish(i8* %text, i64* %kind)".into());
        self.push_json_step("%checked", &mut lines);
        lines.extend([
            format!("  %done = load {TEXT_TYPE}, {TEXT_TYPE}* %slot"),
            format!("  store {TEXT_TYPE} %done, {TEXT_TYPE}* %out"),
            format!("  store {TEXT_TYPE} zeroinitializer, {TEXT_TYPE}* %slot"),
        ]);
        let cleanup = vec![
            unwind::disown("%slot"),
            format!("  %rest = load {TEXT_TYPE}, {TEXT_TYPE}* %slot"),
            format!("  call void @{release}({TEXT_TYPE} %rest)"),
        ];
        self.push_json_end(cleanup, &mut lines);
        self.deferred_fn_defs.push(lines);
        name
    }

    // The frame of the functions for JSON

    pub(super) fn push_json_start(&mut self, lines: &mut Vec<String>) {
        lines.extend([
            "  %code = alloca i64".to_string(),
            "  store i64 0, i64* %code".to_string(),
        ]);
    }

    /// Goes on when `code` is 0, and leaves the function with it otherwise.
    pub(super) fn push_json_step(&mut self, code: &str, lines: &mut Vec<String>) {
        let is_ok = self.new_temp();
        let next = self.new_label("json");
        lines.extend([
            format!("  store i64 {code}, i64* %code"),
            format!("  {is_ok} = icmp eq i64 {code}, 0"),
            format!("  br i1 {is_ok}, label %{next}, label %finish"),
            format!("{next}:"),
        ]);
    }

    /// Leaves the function with the value `repr` of the type `JsonError`, which the
    /// caller owns then.
    pub(super) fn push_json_error(
        &mut self,
        error_ty: &LType,
        repr: &str,
        lines: &mut Vec<String>,
    ) {
        let llvm_ty = llvm_type(error_ty);
        lines.extend([
            format!("  store {llvm_ty} {repr}, {llvm_ty}* %error"),
            format!("  store i64 {HAS_ERROR}, i64* %code"),
            "  br label %finish".to_string(),
        ]);
    }

    /// The end of the function, also for the way without an error. `cleanup` gives back
    /// what the function owns.
    pub(super) fn push_json_end(&mut self, cleanup: Vec<String>, lines: &mut Vec<String>) {
        lines.push("  br label %finish".to_string());
        push_function_end(cleanup, lines);
    }

    /// For a type that can contain itself, and for one with an `impl`: counts the calls
    /// that wait for each other, so that a deep value ends in an error and not at the end
    /// of the stack. Returns what `cleanup` needs.
    pub(super) fn push_json_enter(
        &mut self,
        core: CoreTrait,
        ty: &LType,
        lines: &mut Vec<String>,
    ) -> Vec<String> {
        let is_box = generator_box::is_box_type(ty);
        let can_go_deep = !is_box && (self.core_impl(core, ty).is_some() || self.holds_itself(ty));
        if !can_go_deep {
            return Vec::new();
        }
        self.declare_runtime("declare i64 @aic_rt_json_enter()");
        self.declare_runtime("declare void @aic_rt_json_leave()");
        lines.extend([
            "  %refused = call i64 @aic_rt_json_enter()".to_string(),
            "  %is_open = icmp eq i64 %refused, 0".to_string(),
            "  br i1 %is_open, label %open, label %refuse".to_string(),
            "refuse:".to_string(),
            "  ret i64 %refused".to_string(),
            "open:".to_string(),
            unwind::own_call("%refused", "aic_rt_json_leave", ""),
        ]);
        vec![
            unwind::disown("%refused"),
            "  call void @aic_rt_json_leave()".to_string(),
        ]
    }

    /// The types of the values that the JSON of `ty` shows. A `JsonValue` is a text.
    pub(super) fn json_parts_of(&mut self, ty: &LType) -> Vec<LType> {
        if is_json_value(ty) {
            return Vec::new();
        }
        if is_named(ty, "Map") {
            let types = self.map_types(ty, "JSON", crate::span::Span::new(0, 0));
            return types.into_iter().map(|types| types.value).collect();
        }
        self.parts_of(ty)
    }

    /// Whether a value of `ty` can contain another one of the same type.
    pub(super) fn holds_itself(&mut self, ty: &LType) -> bool {
        let goal = render_type(ty);
        if let Some(known) = self.recursive_json_types.get(&goal) {
            return *known;
        }
        let mut seen = BTreeSet::new();
        let mut left = self.json_parts_of(ty);
        let mut found = false;
        while let Some(part) = left.pop() {
            let name = render_type(&part);
            found = found || name == goal;
            if !found && seen.insert(name) {
                left.extend(self.json_parts_of(&part));
            }
        }
        self.recursive_json_types.insert(goal, found);
        found
    }

    // Writing

    /// Adds the JSON of `repr` to `%text`.
    fn push_json_write(&mut self, ty: &LType, repr: &str, lines: &mut Vec<String>) {
        match ty {
            LType::Unit => self.push_text("null", lines),
            // The digits, and `true` or `false`.
            LType::Bool => self.push_debug(ty, repr, lines),
            _ if is_integral_type(ty) => self.push_debug(ty, repr, lines),
            LType::Char => {
                let wide = self.new_temp();
                lines.push(format!("  {wide} = zext i32 {repr} to i128"));
                self.push_text_call("add_int", &format!("i128 {wide}, i64 0"), lines);
            }
            LType::Float32 | LType::Float64 => {
                let mut double = repr.to_string();
                if *ty == LType::Float32 {
                    double = self.new_temp();
                    lines.push(format!("  {double} = fpext float {repr} to double"));
                }
                self.declare_runtime("declare i64 @aic_rt_json_text_float(i8*, double, i64)");
                let is_single = i64::from(*ty == LType::Float32);
                let code = self.new_temp();
                lines.push(format!(
                    "  {code} = call i64 @aic_rt_json_text_float(i8* %text, double {double}, i64 {is_single})"
                ));
                self.push_json_step(&code, lines);
            }
            LType::String => {
                let ptr = self.push_part(ty, repr, 0, lines);
                let len = self.push_part(ty, repr, 1, lines);
                self.declare_runtime("declare void @aic_rt_json_text_string(i8*, i8*, i64)");
                lines.push(format!(
                    "  call void @aic_rt_json_text_string(i8* %text, i8* {ptr}, i64 {len})"
                ));
            }
            _ => {
                let span = crate::span::Span::new(0, 0);
                let Some(error_ty) = self.json_error_type(span) else {
                    return;
                };
                let function = self.json_write_fn(ty, &error_ty);
                let code = self.new_temp();
                lines.push(format!(
                    "  {code} = call i64 @{function}({} {repr}, i8* %text, {}* %error)",
                    llvm_slot_type(ty),
                    llvm_type(&error_ty)
                ));
                self.push_json_step(&code, lines);
            }
        }
    }

    fn json_write_fn(&mut self, ty: &LType, error_ty: &LType) -> String {
        let key = format!("json write {ty:?}");
        if let Some(name) = self.memory_ops_globals.get(&key) {
            return name.clone();
        }
        let name = format!("aic_json_write_{}", self.memory_ops_globals.len());
        self.memory_ops_globals.insert(key, name.clone());
        let mut lines = vec![
            format!(
                "define internal i64 @{name}({} %v, i8* %text, {}* %error) {{",
                llvm_slot_type(ty),
                llvm_type(error_ty)
            ),
            "entry:".to_string(),
        ];
        self.push_json_start(&mut lines);
        let leave = self.push_json_enter(CoreTrait::Serialize, ty, &mut lines);
        let mut cleanup = self.push_json_write_body(ty, error_ty, &mut lines);
        cleanup.extend(leave);
        self.push_json_end(cleanup, &mut lines);
        self.deferred_fn_defs.push(lines);
        name
    }

    /// The type of the value in a newtype or a refinement type. In JSON they are that value.
    pub(super) fn newtype_contents(&self, ty: &LType) -> Option<LType> {
        let LType::Struct(layout) = ty else {
            return None;
        };
        let template = self.struct_templates.get(base_type_name(&layout.repr))?;
        let is_one_value = template.shape.is_one_value();
        is_one_value.then(|| layout.fields.first().map(|field| field.ty.clone()))?
    }

    /// Returns the code that gives back what the function owns.
    fn push_json_write_body(
        &mut self,
        ty: &LType,
        error_ty: &LType,
        lines: &mut Vec<String>,
    ) -> Vec<String> {
        let mut cleanup = Vec::new();
        if let Some(method) = self.core_impl(CoreTrait::Serialize, ty) {
            return self.push_json_of_method(ty, &method, error_ty, lines);
        }
        if is_json_value(ty) {
            self.push_json_text_value(ty, "%v", lines);
        } else if let Some(contents) = self.box_contents(ty) {
            let value = self.push_contents(&contents, "%v", lines);
            self.push_json_write(&contents, &value, lines);
        } else if let Some(contents) = self.newtype_contents(ty) {
            let value = self.push_part(ty, "%v", 0, lines);
            self.push_json_write(&contents, &value, lines);
        } else if is_vec_type(ty) {
            let Some(items) = self.push_items(ty, "%v", lines) else {
                return cleanup;
            };
            self.push_text_list(&items, ["[", ",", "]"], lines, |this, item, lines| {
                this.push_json_part(JsonPart::Item("%index"), lines, |this, lines| {
                    this.push_json_write(&items.ty, item, lines);
                });
            });
        } else if is_named(ty, "Map") {
            let Some((entries_ty, entries)) = self.push_map_entries(ty, "%v", lines) else {
                return cleanup;
            };
            let Some(items) = self.push_items(&entries_ty, &entries, lines) else {
                return cleanup;
            };
            let LType::Struct(entry) = &items.ty else {
                return cleanup;
            };
            self.push_owned_value(&entries_ty, &entries, lines);
            self.push_text_list(&items, ["{", ",", "}"], lines, |this, item, lines| {
                let key = this.push_part(&items.ty, item, 0, lines);
                this.push_json_write(&entry.fields[0].ty, &key, lines);
                this.push_text(":", lines);
                let value = this.push_part(&items.ty, item, 1, lines);
                this.push_json_part(JsonPart::Key(&key), lines, |this, lines| {
                    this.push_json_write(&entry.fields[1].ty, &value, lines);
                });
            });
            self.push_owned_release(&entries_ty, &entries, &mut cleanup);
        } else if let LType::Struct(layout) = ty {
            let parts = field_parts(layout);
            for (position, (index, name)) in self.json_fields(layout).into_iter().enumerate() {
                let open = if position == 0 { "{" } else { "," };
                let text = json_escape_string(&name);
                self.push_text(&format!("{open}\"{text}\":"), lines);
                let part = self.push_part(ty, "%v", index, lines);
                self.push_json_part(JsonPart::Field(&name), lines, |this, lines| {
                    this.push_json_write(&parts[index].1, &part, lines);
                });
            }
            let close = if parts.is_empty() { "{}" } else { "}" };
            self.push_text(close, lines);
        } else if let LType::Enum(layout) = ty {
            self.push_json_write_enum(ty, layout, lines);
        } else {
            self.refuse_json(ty);
        }
        cleanup
    }

    fn push_json_write_enum(
        &mut self,
        ty: &LType,
        layout: &Rc<EnumLayoutType>,
        lines: &mut Vec<String>,
    ) {
        let all: Vec<_> = (layout.variants.iter().enumerate())
            .map(|(index, variant)| (index, variant.payload.clone().unwrap_or(LType::Unit)))
            .collect();
        self.push_tag_switch(&llvm_type(ty), &all, lines);
        for (index, payload_ty) in all {
            let variant = &layout.variants[index];
            let name = json_escape_string(&variant.name);
            lines.push(format!("variant_{index}:"));
            if variant.payload.is_some() {
                self.push_text(&format!("{{\"tag\":\"{name}\",\"value\":"), lines);
                let payload = self.push_part(ty, "%v", index + 1, lines);
                self.push_json_part(JsonPart::Field("value"), lines, |this, lines| {
                    this.push_json_write(&payload_ty, &payload, lines);
                });
                self.push_text("}", lines);
            } else {
                self.push_text(&format!("{{\"tag\":\"{name}\",\"value\":null}}"), lines);
            }
            lines.push("  br label %done".to_string());
        }
        lines.push("done:".to_string());
    }

    /// Adds the text of the `JsonValue` in `value`.
    fn push_json_text_value(&mut self, ty: &LType, value: &str, lines: &mut Vec<String>) {
        let span = crate::span::Span::new(0, 0);
        let Some((_, raw_index, _, _)) = self.json_value_layout(ty, span) else {
            return;
        };
        let raw = self.push_part(ty, value, raw_index, lines);
        let ptr = self.push_part(&LType::String, &raw, 0, lines);
        let len = self.push_part(&LType::String, &raw, 1, lines);
        let code = self.new_temp();
        self.declare_runtime("declare i64 @aic_rt_json_text_value(i8*, i8*, i64)");
        lines.push(format!(
            "  {code} = call i64 @aic_rt_json_text_value(i8* %text, i8* {ptr}, i64 {len})"
        ));
        self.push_json_step(&code, lines);
    }

    /// The JSON that `to_json` of the program returns.
    fn push_json_of_method(
        &mut self,
        ty: &LType,
        method: &ir::CallTypeArgs,
        error_ty: &LType,
        lines: &mut Vec<String>,
    ) -> Vec<String> {
        let mut cleanup = Vec::new();
        let span = crate::span::Span::new(0, 0);
        let Some(ret) = self.core_impl_ret(method) else {
            return cleanup;
        };
        let Some((_, json_ty, _, ok, err)) = self.result_layout_parts(&ret, span) else {
            return cleanup;
        };
        let ret_llvm = llvm_type(&ret);
        let call = self.push_core_method(CoreTrait::Serialize, ty, &["%v"], &ret_llvm, lines);
        let Some(result) = call else {
            return cleanup;
        };
        self.push_owned_value(&ret, &result, lines);
        let tag = self.push_part(&ret, &result, 0, lines);
        lines.extend([
            format!("  %is_ok = icmp eq i32 {tag}, {ok}"),
            "  br i1 %is_ok, label %has_json, label %has_error".to_string(),
            "has_error:".to_string(),
        ]);
        let error = self.push_part(&ret, &result, err + 1, lines);
        let error = self.push_retain(error_ty, &error, lines);
        self.push_json_error(error_ty, &error, lines);
        lines.push("has_json:".to_string());
        let json = self.push_part(&ret, &result, ok + 1, lines);
        self.push_json_text_value(&json_ty, &json, lines);
        self.push_owned_release(&ret, &result, &mut cleanup);
        cleanup
    }

    /// The checker accepts no program that comes here (`E1319`).
    pub(super) fn refuse_json(&mut self, ty: &LType) {
        let message = format!("JSON of '{}' is not supported", render_type(ty));
        self.diagnostics.push(Diagnostic::error(
            "E5036",
            message,
            self.file,
            crate::span::Span::new(0, 0),
        ));
    }
}

/// Like [`Generator::push_json_end`], after a block that has its end already.
pub(super) fn push_function_end(cleanup: Vec<String>, lines: &mut Vec<String>) {
    lines.push("finish:".to_string());
    lines.extend(cleanup);
    lines.extend([
        "  %result = load i64, i64* %code".to_string(),
        "  ret i64 %result".to_string(),
        "}".to_string(),
    ]);
    let mut body = lines.split_off(1);
    hoist_allocas(&mut body);
    lines.extend(body);
}
