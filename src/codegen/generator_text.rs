//! Text that grows: `t = t + "x"`, `t += "x"` and `t = f"{t}x"`.
//!
//! A text is a value that nobody can change, so `a + b` makes a new one. When
//! nothing reads `a` again, its storage can become that of the result: the runtime
//! then adds the bytes of `b` behind it (`aic_rt_string_append`), as it does for
//! the elements of `vec.push`. It copies the text when `a` has a second owner,
//! belongs to several threads or has no room. New storage is twice as large as the
//! old one, so a text that grows in a loop costs the same for each byte.
//!
//! This is no reason to own something. Where `a` is needed later or belongs to the
//! caller, the operation only reads it, and no text gets a second owner.

use super::*;

/// `leaves_room` of the runtime functions.
const LEAVES_ROOM: i64 = 1;

impl<'a> Generator<'a> {
    /// `lhs + rhs` on strings, where `left` is the expression for `lhs`. The
    /// operands are evaluated.
    pub(super) fn gen_text_add(
        &mut self,
        left: &ir::Expr,
        lhs: Value,
        rhs: Value,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let Some(text) = self.take_if_last(&lhs, fctx) else {
            return self.gen_string_concat(lhs, rhs, fctx);
        };
        // In `a + b + c`, the first operation knows whether the text can grow
        // again. The next ones need no spare room.
        let is_chain = matches!(&left.kind, ir::ExprKind::Binary { .. });
        let leaves_room = if is_chain { 0 } else { LEAVES_ROOM };
        let joined = self.append_text(&text, &rhs, leaves_room, fctx);
        Some(self.temp_value(joined, fctx))
    }

    /// `*ptr += rhs` on strings, for a slot that owns its value.
    pub(super) fn append_to_slot(&mut self, ptr: &str, rhs: &Value, fctx: &mut FnCtx) {
        let text = self.take_slot(ptr, &LType::String, fctx);
        let joined = self.append_text(&text, rhs, LEAVES_ROOM, fctx);
        let ty = llvm_type(&LType::String);
        fctx.lines.push(format!(
            "  store {ty} {}, {ty}* {ptr}",
            coerce_repr(&joined, &LType::String)
        ));
    }

    /// The owned `text` with the bytes of `rhs` behind it.
    fn append_text(
        &mut self,
        text: &Value,
        rhs: &Value,
        leaves_room: i64,
        fctx: &mut FnCtx,
    ) -> Value {
        let ty = llvm_type(&LType::String);
        let [ptr, len] = [0, 1].map(|index| {
            let part = self.new_temp();
            let repr = coerce_repr(rhs, &LType::String);
            fctx.lines
                .push(format!("  {part} = extractvalue {ty} {repr}, {index}"));
            part
        });
        self.declare_runtime(&format!(
            "declare void @aic_rt_string_append({ty}*, i8*, i64, i64)"
        ));
        let operands = format!("i8* {ptr}, i64 {len}, i64 {leaves_room}");
        self.change_text("aic_rt_string_append", text, &operands, fctx)
    }

    /// The f-string `template` with `args`, which begins with its first argument
    /// and can use that one up. `None` for any other f-string. `args_ptr` points to
    /// the arguments.
    pub(super) fn gen_template_append(
        &mut self,
        template: &ir::Expr,
        args: &[Value],
        args_ptr: &str,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let ir::ExprKind::String(template) = &template.kind else {
            return None;
        };
        let rest = template.strip_prefix("{0}")?;
        let text = self.take_if_last(args.first()?, fctx)?;
        let rest = self.string_literal(rest, fctx);
        let ty = llvm_type(&LType::String);
        let [ptr, len] = [0, 1].map(|index| {
            let part = self.new_temp();
            let repr = coerce_repr(&rest, &LType::String);
            fctx.lines
                .push(format!("  {part} = extractvalue {ty} {repr}, {index}"));
            part
        });
        self.declare_runtime(&format!(
            "declare void @aic_rt_string_append_format({ty}*, i8*, i64, i8*, i64, i64)"
        ));
        let operands = format!(
            "i8* {ptr}, i64 {len}, i8* {args_ptr}, i64 {}, i64 {LEAVES_ROOM}",
            args.len()
        );
        Some(self.change_text("aic_rt_string_append_format", &text, &operands, fctx))
    }

    /// The owned `text` after `function` of the runtime changed it.
    fn change_text(
        &mut self,
        function: &str,
        text: &Value,
        operands: &str,
        fctx: &mut FnCtx,
    ) -> Value {
        let ty = llvm_type(&LType::String);
        let slot = self.alloc_entry_slot_llvm(&ty, fctx);
        let changed = self.new_temp();
        fctx.lines.extend([
            format!(
                "  store {ty} {}, {ty}* {slot}",
                coerce_repr(text, &LType::String)
            ),
            format!("  call void @{function}({ty}* {slot}, {operands})"),
            format!("  {changed} = load {ty}, {ty}* {slot}"),
        ]);
        Value {
            ty: LType::String,
            repr: Some(changed),
        }
    }
}
