//! The keys and the values of JSON objects.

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
}
