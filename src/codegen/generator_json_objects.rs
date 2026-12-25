//! JSON objects: their keys, and the structs that are made from them.

use super::generator_json_box::no_json_value;
use super::*;

impl<'a> Generator<'a> {
    /// The keys of a JSON object or the texts of its values. `part` is the end
    /// of the name of the runtime function.
    pub(super) fn gen_json_object_parts_call(
        &mut self,
        name: &str,
        part: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let [arg] = args else {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                format!("{part} expects one argument"),
                self.file,
                span,
            ));
            return None;
        };
        let object = self.gen_expr(arg, fctx)?;
        let (ptr, len, cap) = self.json_raw_parts(&object, arg.span, fctx)?;
        let [items_slot, count_slot, err, items, count] = [(); 5].map(|()| self.new_temp());
        fctx.lines.extend([
            format!("  {items_slot} = alloca i8*"),
            format!("  {count_slot} = alloca i64"),
            format!(
                "  {err} = call i64 @aic_rt_json_{part}(i8* {ptr}, i64 {len}, i64 {cap}, i8** {items_slot}, i64* {count_slot})"
            ),
            format!("  {items} = load i8*, i8** {items_slot}"),
            format!("  {count} = load i64, i64* {count_slot}"),
        ]);
        let keys = self.build_vec_string_payload_from_ptr(&items, &count, span, fctx)?;
        let result_ty = self.fn_sig(name)?.ret.clone();
        self.wrap_json_result(&result_ty, keys, &err, span, fctx)
    }

    /// `InvalidInput` if all fields of the struct `value` are there and its
    /// invariant does not hold. The text comes from outside, so this is no
    /// panic.
    pub(super) fn check_decoded_invariant(
        &mut self,
        value: &Value,
        err_code: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<String> {
        if !self.has_checked_invariant(&value.ty) {
            return Some(err_code.to_string());
        }
        let is_ok = self.is_no_error(err_code, fctx);
        let paths = self.open_json_paths(&LType::Unit, fctx);
        self.json_path(&paths, &is_ok, fctx, |generator, fctx| {
            let holds = generator.struct_invariant_holds(value, span, fctx)?;
            let err_code = generator.new_temp();
            fctx.lines
                .push(format!("  {err_code} = select i1 {holds}, i64 0, i64 6"));
            Some(ValueWithErr {
                err_code,
                ..no_json_value(&LType::Unit)
            })
        })?;
        self.json_last_path(&paths, fctx, |_, _| Some(no_json_value(&LType::Unit)))?;
        let checked = self.close_json_paths(paths, fctx);
        Some(self.combine_error_codes(err_code, &checked.err_code, fctx))
    }
}
