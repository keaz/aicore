//! JSON encoding and decoding of recursive types.
//!
//! The JSON form of a `Box[T]` is the one of its contents. A type can contain
//! itself only through a box, so each contents type gets one function that
//! encodes and one that decodes it (`aic_json_encode_N`, `aic_json_decode_N`),
//! and the code for a type without boxes stays in place. These functions call
//! each other as deep as the value goes. The runtime counts the calls and
//! refuses to go deeper than JSON text may be nested (128 levels, or
//! `AIC_RT_LIMIT_JSON_DEPTH`), with the same error: `InvalidInput`.
//!
//! The type of an enum's payload slot says nothing about the value in it unless
//! the variant is the active one. So the code for a payload, and for a field
//! that may be missing, is on a path of its own ([`JsonPaths`]).

use super::generator_box::is_box_type;
use super::generator_memory::{drop_flag_index, hoist_allocas};
use super::*;

/// The value of a step that takes one of several paths, with its error code.
pub(super) struct JsonPaths {
    ty: LType,
    value: String,
    err_code: String,
    cont_label: String,
}

/// Whether a value of `ty` stores a box directly.
pub(super) fn holds_box(ty: &LType) -> bool {
    match ty {
        LType::Struct(layout) => {
            is_box_type(ty) || layout.fields.iter().any(|field| holds_box(&field.ty))
        }
        LType::Enum(layout) => {
            let payloads = layout.variants.iter().filter_map(|v| v.payload.as_ref());
            payloads.into_iter().any(holds_box)
        }
        _ => false,
    }
}

/// What a decoder returns next to an error.
pub(super) fn no_json_value(ty: &LType) -> ValueWithErr {
    ValueWithErr {
        value: Value {
            ty: ty.clone(),
            repr: (*ty != LType::Unit).then(|| default_value(ty)),
        },
        err_code: "0".to_string(),
    }
}

impl<'a> Generator<'a> {
    pub(super) fn is_no_error(&mut self, err_code: &str, fctx: &mut FnCtx) -> String {
        let is_ok = self.new_temp();
        fctx.lines
            .push(format!("  {is_ok} = icmp eq i64 {err_code}, 0"));
        is_ok
    }

    /// Starts a step whose value, of type `ty`, comes from one of the paths
    /// that follow.
    pub(super) fn open_json_paths(&mut self, ty: &LType, fctx: &mut FnCtx) -> JsonPaths {
        JsonPaths {
            ty: ty.clone(),
            value: self.alloc_entry_slot(ty, fctx),
            err_code: self.alloc_entry_slot(&LType::Int, fctx),
            cont_label: self.new_label("json_cont"),
        }
    }

    /// The path for `condition`.
    pub(super) fn json_path(
        &mut self,
        paths: &JsonPaths,
        condition: &str,
        fctx: &mut FnCtx,
        body: impl FnOnce(&mut Self, &mut FnCtx) -> Option<ValueWithErr>,
    ) -> Option<()> {
        let path_label = self.new_label("json_path");
        let next_label = self.new_label("json_next");
        fctx.lines.push(format!(
            "  br i1 {condition}, label %{path_label}, label %{next_label}"
        ));
        fctx.lines.push(format!("{path_label}:"));
        fctx.current_label = path_label;
        self.json_last_path(paths, fctx, body)?;
        fctx.lines.push(format!("{next_label}:"));
        fctx.current_label = next_label;
        Some(())
    }

    /// The path when no condition holds. `body` makes a new value.
    pub(super) fn json_last_path(
        &mut self,
        paths: &JsonPaths,
        fctx: &mut FnCtx,
        body: impl FnOnce(&mut Self, &mut FnCtx) -> Option<ValueWithErr>,
    ) -> Option<()> {
        self.open_region(fctx);
        let result = body(self, fctx);
        let (value, err_code) = match result {
            Some(result) => (Some(self.temp_value(result.value, fctx)), result.err_code),
            None => (None, String::new()),
        };
        let value = self.close_region(value, fctx)?;
        self.store_in_slot(&value, &paths.value, fctx);
        fctx.lines.extend([
            format!("  store i64 {err_code}, i64* {}", paths.err_code),
            format!("  br label %{}", paths.cont_label),
        ]);
        Some(())
    }

    /// The end of all paths.
    pub(super) fn close_json_paths(&mut self, paths: JsonPaths, fctx: &mut FnCtx) -> ValueWithErr {
        fctx.lines.push(format!("{}:", paths.cont_label));
        fctx.current_label = paths.cont_label;
        let err_code = self.new_temp();
        fctx.lines
            .push(format!("  {err_code} = load i64, i64* {}", paths.err_code));
        let repr = (paths.ty != LType::Unit).then(|| {
            let llvm_ty = llvm_type(&paths.ty);
            let repr = self.new_temp();
            fctx.lines.push(format!(
                "  {repr} = load {llvm_ty}, {llvm_ty}* {}",
                paths.value
            ));
            repr
        });
        let value = Value { ty: paths.ty, repr };
        ValueWithErr {
            value: self.temp_value(value, fctx),
            err_code,
        }
    }

    pub(super) fn json_encode_box(
        &mut self,
        value: &Value,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<ValueWithErr> {
        let contents = self.box_contents(&value.ty)?;
        let json_ty = self.json_value_type(span)?;
        let encode = self.json_box_fn("encode", &contents, |generator, name| {
            generator.define_json_encode_fn(name, &contents, &json_ty, span)
        })?;
        let (address, cell) = (self.new_temp(), self.new_temp());
        fctx.lines.extend([
            format!(
                "  {address} = extractvalue {} {}, 0",
                llvm_type(&value.ty),
                coerce_repr(value, &value.ty)
            ),
            format!("  {cell} = inttoptr i64 {address} to i8*"),
        ]);
        self.panic_if_empty(&cell, span, fctx);
        Some(self.call_json_fn(&encode, &json_ty, &format!("i8* {cell}"), fctx))
    }

    pub(super) fn json_decode_box(
        &mut self,
        box_ty: &LType,
        json: &Value,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<ValueWithErr> {
        let contents = self.box_contents(box_ty)?;
        let decode = self.json_box_fn("decode", &contents, |generator, name| {
            generator.define_json_decode_fn(name, box_ty, &contents, &json.ty, span)
        })?;
        let argument = format!("{} {}", llvm_type(&json.ty), coerce_repr(json, &json.ty));
        Some(self.call_json_fn(&decode, box_ty, &argument, fctx))
    }

    /// The function that encodes or decodes a box with `contents`. `define`
    /// writes it. The name is known before, because the function can call
    /// itself.
    fn json_box_fn(
        &mut self,
        action: &str,
        contents: &LType,
        define: impl FnOnce(&mut Self, &str) -> Option<()>,
    ) -> Option<String> {
        let key = format!("json {action} {contents:?}");
        if let Some(name) = self.memory_ops_globals.get(&key) {
            return Some(name.clone());
        }
        let name = format!("aic_json_{action}_{}", self.memory_ops_globals.len());
        self.memory_ops_globals.insert(key, name.clone());
        self.extern_decls
            .insert("declare i64 @aic_rt_json_enter()".to_string());
        self.extern_decls
            .insert("declare void @aic_rt_json_leave()".to_string());
        define(self, &name)?;
        Some(name)
    }

    /// Calls `define {T, i64} @name(argument)`, which returns an owned value
    /// and an error code.
    fn call_json_fn(
        &mut self,
        name: &str,
        ty: &LType,
        argument: &str,
        fctx: &mut FnCtx,
    ) -> ValueWithErr {
        let result_ty = format!("{{ {}, i64 }}", llvm_type(ty));
        let [result, repr, err_code] = [(); 3].map(|()| self.new_temp());
        fctx.lines.extend([
            format!("  {result} = call {result_ty} @{name}({argument})"),
            format!("  {repr} = extractvalue {result_ty} {result}, 0"),
            format!("  {err_code} = extractvalue {result_ty} {result}, 1"),
        ]);
        let value = Value {
            ty: ty.clone(),
            repr: Some(repr),
        };
        ValueWithErr {
            value: self.temp_value(value, fctx),
            err_code,
        }
    }

    fn define_json_encode_fn(
        &mut self,
        name: &str,
        contents: &LType,
        json_ty: &LType,
        span: crate::span::Span,
    ) -> Option<()> {
        self.define_json_fn(name, "i8* %cell", json_ty, |generator, fctx| {
            let llvm_ty = llvm_slot_type(contents);
            let (typed, loaded) = (generator.new_temp(), generator.new_temp());
            fctx.lines.extend([
                format!("  {typed} = bitcast i8* %cell to {llvm_ty}*"),
                format!("  {loaded} = load {llvm_ty}, {llvm_ty}* {typed}"),
            ]);
            let value = Value {
                ty: contents.clone(),
                repr: (*contents != LType::Unit).then_some(loaded),
            };
            generator.json_encode_value(&value, span, fctx)
        })
    }

    fn define_json_decode_fn(
        &mut self,
        name: &str,
        box_ty: &LType,
        contents: &LType,
        json_ty: &LType,
        span: crate::span::Span,
    ) -> Option<()> {
        let param = format!("{} %json", llvm_type(json_ty));
        self.define_json_fn(name, &param, box_ty, |generator, fctx| {
            let json = Value {
                ty: json_ty.clone(),
                repr: Some("%json".to_string()),
            };
            let decoded = generator.json_decode_value(contents, &json, span, fctx)?;
            let contents = generator.own_value(decoded.value, fctx);
            Some(ValueWithErr {
                value: generator.new_box(&contents, box_ty, fctx),
                err_code: decoded.err_code,
            })
        })
    }

    /// `define {T, i64} @name(param)`, for a `body` that leaves its value to a
    /// temporary.
    fn define_json_fn(
        &mut self,
        name: &str,
        param: &str,
        ty: &LType,
        body: impl FnOnce(&mut Self, &mut FnCtx) -> Option<ValueWithErr>,
    ) -> Option<()> {
        let llvm_ty = llvm_type(ty);
        let result_ty = format!("{{ {llvm_ty}, i64 }}");
        let mut fctx = FnCtx::of_helper(name, Vec::new(), ty.clone());
        fctx.lines.extend([
            "  %refused = call i64 @aic_rt_json_enter()".to_string(),
            "  %is_open = icmp eq i64 %refused, 0".to_string(),
            "  br i1 %is_open, label %open, label %refuse".to_string(),
            "refuse:".to_string(),
            format!("  %none = insertvalue {result_ty} zeroinitializer, i64 %refused, 1"),
            format!("  ret {result_ty} %none"),
            "open:".to_string(),
            unwind::own_call("%refused", "aic_rt_json_leave", ""),
        ]);
        fctx.current_label = "open".to_string();
        let result = body(self, &mut fctx)?;
        let value = self.close_region(Some(result.value), &mut fctx)?;
        let mut lines = vec![format!("define internal {result_ty} @{name}({param}) {{")];
        hoist_allocas(&mut fctx.lines);
        lines.extend(fctx.lines);
        lines.extend([
            unwind::disown("%refused"),
            "  call void @aic_rt_json_leave()".to_string(),
            format!(
                "  %with_value = insertvalue {result_ty} undef, {llvm_ty} {}, 0",
                coerce_repr(&value, ty)
            ),
            format!(
                "  %result = insertvalue {result_ty} %with_value, i64 {}, 1",
                result.err_code
            ),
            format!("  ret {result_ty} %result"),
            "}".to_string(),
        ]);
        self.deferred_fn_defs.push(lines);
        Some(())
    }

    /// `define void @arm(T* %place)`: the value there has to run `drop` from now
    /// on, and so do the values in it, also in its boxes. Only for a new value,
    /// which has its boxes for itself. `None` when `ty` has no such values.
    pub(super) fn arm_drop_flags_fn(&mut self, ty: &LType) -> Option<String> {
        if !self.type_can_run_drop(ty) {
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
            format!("define internal void @{name}({llvm_ty}* %place) {{"),
            "entry:".to_string(),
        ];
        let part_ptr = |generator: &mut Self, index: usize, lines: &mut Vec<String>| {
            let part = generator.new_temp();
            lines.push(format!(
                "  {part} = getelementptr inbounds {llvm_ty}, {llvm_ty}* %place, i32 0, i32 {index}"
            ));
            part
        };
        if let Some(index) = drop_flag_index(ty) {
            let flag = part_ptr(self, index, &mut lines);
            lines.push(format!("  store i64 1, i64* {flag}"));
        }
        if let Some(contents) = self.box_contents(ty) {
            if let Some(arm) = self.arm_drop_flags_fn(&contents) {
                let slot = part_ptr(self, 0, &mut lines);
                let contents_ty = llvm_slot_type(&contents);
                lines.extend([
                    format!("  %address = load i64, i64* {slot}"),
                    format!("  %cell = inttoptr i64 %address to {contents_ty}*"),
                    format!("  call void @{arm}({contents_ty}* %cell)"),
                ]);
            }
        } else if let LType::Struct(layout) = ty {
            for (index, field) in layout.fields.iter().enumerate() {
                if let Some(arm) = self.arm_drop_flags_fn(&field.ty) {
                    let part = part_ptr(self, index, &mut lines);
                    lines.push(format!(
                        "  call void @{arm}({}* {part})",
                        llvm_type(&field.ty)
                    ));
                }
            }
        } else if let LType::Enum(layout) = ty {
            let mut arms = Vec::new();
            for (index, variant) in layout.variants.iter().enumerate() {
                let Some(payload) = &variant.payload else {
                    continue;
                };
                if let Some(arm) = self.arm_drop_flags_fn(payload) {
                    arms.push((index, arm, llvm_type(payload)));
                }
            }
            let tag = part_ptr(self, 0, &mut lines);
            lines.push(format!("  %tag = load i32, i32* {tag}"));
            lines.push("  switch i32 %tag, label %done [".to_string());
            for (index, _, _) in &arms {
                lines.push(format!("    i32 {index}, label %variant_{index}"));
            }
            lines.push("  ]".to_string());
            for (index, arm, payload_ty) in arms {
                lines.push(format!("variant_{index}:"));
                let part = part_ptr(self, index + 1, &mut lines);
                lines.push(format!("  call void @{arm}({payload_ty}* {part})"));
                lines.push("  br label %done".to_string());
            }
            lines.push("done:".to_string());
        }
        lines.extend(["  ret void".to_string(), "}".to_string()]);
        self.deferred_fn_defs.push(lines);
        Some(name)
    }
}
