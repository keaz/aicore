//! `catch` of `std.panic`: runs a closure, and makes an error value out of a
//! panic in it (MEM-T6, #474).
//!
//! The closure and the place for its result are in a record on the stack. For
//! each call a helper function reads the one and writes the other, so
//! `aic_rt_panic_catch` in the runtime needs to know neither type. The call only
//! borrows the closure: a panic releases what the body owns, and the owner of the
//! closure releases what it captured.

use super::*;

/// The intrinsic behind `panic.catch`.
pub(super) const CATCH_INTRINSIC: &str = "aic_panic_catch_intrinsic";

/// The record that the helper function gets: the closure, then its result.
const CLOSURE: usize = 0;
const RESULT: usize = 1;

/// Whether `ty` is laid out as `AicRtPanicInfo` in the runtime.
fn is_panic_info(ty: &LType) -> bool {
    let LType::Struct(layout) = ty else {
        return false;
    };
    let fields = layout.fields.iter().map(|field| &field.ty);
    fields.eq([&LType::String, &LType::String, &LType::Int, &LType::Int])
}

impl<'a> Generator<'a> {
    /// `aic_panic_catch_intrinsic(body)`.
    pub(super) fn gen_catch_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let [arg] = args else {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                format!("{CATCH_INTRINSIC} expects one argument"),
                self.file,
                span,
            ));
            return None;
        };
        let body = self.gen_expr(arg, fctx)?;
        let layout = match &body.ty {
            LType::Fn(repr) => Some(self.fn_layout(repr, arg.span)?),
            _ => None,
        };
        let Some(layout) = layout.filter(|layout| layout.params.is_empty()) else {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "{CATCH_INTRINSIC} expects Fn() -> T, found '{}'",
                    render_type(&body.ty)
                ),
                self.file,
                arg.span,
            ));
            return None;
        };
        let result_ty = match self.fn_sig(CATCH_INTRINSIC) {
            Some(sig) => sig.ret.clone(),
            None => {
                let repr = format!("Result[{}, PanicInfo]", render_type(&layout.ret));
                self.parse_type_repr(&repr, span)?
            }
        };
        let (result_layout, ok_ty, err_ty, ok_index, err_index) =
            self.result_layout_parts(&result_ty, span)?;
        if ok_ty != *layout.ret || !is_panic_info(&err_ty) {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "{CATCH_INTRINSIC} cannot return '{}' for a body of type '{}'",
                    render_type(&result_ty),
                    render_type(&body.ty)
                ),
                self.file,
                span,
            ));
            return None;
        }

        let record_ty = format!("{{ {}, {} }}", llvm_type(&body.ty), llvm_slot_type(&ok_ty));
        let helper = self.push_catch_helper(&body.ty, &ok_ty, &record_ty);
        self.declare_runtime("declare i64 @aic_rt_panic_catch(void (i8*)*, i8*, i8*)");
        let record = self.alloc_entry_slot_llvm(&record_ty, fctx);
        let info = self.alloc_entry_slot(&err_ty, fctx);
        let result = self.alloc_entry_slot(&result_ty, fctx);
        let (info_ty, result_llvm) = (llvm_type(&err_ty), llvm_type(&result_ty));
        let [closure_at, record_raw, info_raw, has_panic, is_ok] =
            [(); 5].map(|()| self.new_temp());
        let [ok, err, end] =
            ["ok", "err", "end"].map(|suffix| self.new_label(&format!("catch_{suffix}")));
        fctx.lines.extend([
            format!(
                "  {closure_at} = getelementptr {record_ty}, {record_ty}* {record}, i32 0, i32 {CLOSURE}"
            ),
            format!(
                "  store {}, {}* {closure_at}",
                slot_operand(&body, &body.ty),
                llvm_type(&body.ty)
            ),
            format!("  {record_raw} = bitcast {record_ty}* {record} to i8*"),
            format!("  {info_raw} = bitcast {info_ty}* {info} to i8*"),
            format!(
                "  {has_panic} = call i64 @aic_rt_panic_catch(void (i8*)* @{helper}, i8* {record_raw}, i8* {info_raw})"
            ),
            format!("  {is_ok} = icmp eq i64 {has_panic}, 0"),
            format!("  br i1 {is_ok}, label %{ok}, label %{err}"),
            format!("{ok}:"),
        ]);
        let value = if ok_ty == LType::Unit {
            None
        } else {
            let [value_at, value] = [(); 2].map(|()| self.new_temp());
            let value_ty = llvm_type(&ok_ty);
            fctx.lines.extend([
                format!(
                    "  {value_at} = getelementptr {record_ty}, {record_ty}* {record}, i32 0, i32 {RESULT}"
                ),
                format!("  {value} = load {value_ty}, {value_ty}* {value_at}"),
            ]);
            Some(value)
        };
        let ok_payload = Value {
            ty: ok_ty,
            repr: value,
        };
        let ok_value =
            self.build_enum_variant(&result_layout, ok_index, Some(ok_payload), span, fctx)?;
        fctx.lines.extend([
            format!(
                "  store {result_llvm} {}, {result_llvm}* {result}",
                coerce_repr(&ok_value, &result_ty)
            ),
            format!("  br label %{end}"),
            format!("{err}:"),
        ]);
        let info_value = self.new_temp();
        fctx.lines.push(format!(
            "  {info_value} = load {info_ty}, {info_ty}* {info}"
        ));
        let err_payload = Value {
            ty: err_ty,
            repr: Some(info_value),
        };
        let err_value =
            self.build_enum_variant(&result_layout, err_index, Some(err_payload), span, fctx)?;
        let repr = self.new_temp();
        fctx.lines.extend([
            format!(
                "  store {result_llvm} {}, {result_llvm}* {result}",
                coerce_repr(&err_value, &result_ty)
            ),
            format!("  br label %{end}"),
            format!("{end}:"),
            format!("  {repr} = load {result_llvm}, {result_llvm}* {result}"),
        ]);
        Some(Value {
            ty: result_ty,
            repr: Some(repr),
        })
    }

    /// `void helper(i8* record)`: runs the closure in the record and writes its
    /// result there. Returns the name of the helper.
    fn push_catch_helper(&mut self, body_ty: &LType, ret: &LType, record_ty: &str) -> String {
        let name = format!("__aic_catch_body_{}", self.closure_counter);
        self.closure_counter += 1;
        let (pair_ty, ret_ty) = (llvm_type(body_ty), llvm_type(ret));
        let mut lines = vec![
            format!("define internal void @{name}(i8* %raw) {{"),
            "entry:".to_string(),
            format!("  %record = bitcast i8* %raw to {record_ty}*"),
            format!(
                "  %closure_at = getelementptr {record_ty}, {record_ty}* %record, i32 0, i32 {CLOSURE}"
            ),
            format!("  %closure = load {pair_ty}, {pair_ty}* %closure_at"),
            format!("  %code_raw = extractvalue {pair_ty} %closure, 0"),
            format!("  %env = extractvalue {pair_ty} %closure, 1"),
        ];
        self.push_panic_if_empty("%code_raw", &PanicPlace::unknown(), &mut lines);
        lines.push(format!(
            "  %code = bitcast i8* %code_raw to {ret_ty} (i8*)*"
        ));
        if *ret == LType::Unit {
            lines.push("  call void %code(i8* %env)".to_string());
        } else {
            lines.extend([
                format!("  %value = call {ret_ty} %code(i8* %env)"),
                format!(
                    "  %value_at = getelementptr {record_ty}, {record_ty}* %record, i32 0, i32 {RESULT}"
                ),
                format!("  store {ret_ty} %value, {ret_ty}* %value_at"),
            ]);
        }
        lines.extend(["  ret void".to_string(), "}".to_string()]);
        self.deferred_fn_defs.push(lines);
        name
    }
}
