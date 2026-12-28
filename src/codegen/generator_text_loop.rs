//! A `for` loop over the parts of a text: `for line in string.split(text, "\n")`.
//!
//! Only the loop sees the list that `string.split` returns, so there is no list. The
//! loop owns the text and the delimiter, and makes one part in each turn
//! (`LoopMode::Parts`). A part is a `String` like one from the list: it belongs to the
//! turn, which can keep it. So the loop needs memory for one part, not for all.

use super::*;
use crate::ownership::LoopMode;

/// The type of the state of such a loop: the text, the delimiter, and the index of the
/// byte where the next part starts. The index is -1 after the last part.
const TEXT_LOOP: &str = "__TextLoop";
const PLACE_FIELD: usize = 2;

pub(super) fn is_text_loop(ty: &LType) -> bool {
    matches!(ty, LType::Struct(layout) if layout.repr == TEXT_LOOP)
}

fn text_loop_type() -> LType {
    let field = |name: &str, ty: LType| StructFieldType {
        name: name.to_string(),
        ty,
    };
    LType::from(StructLayoutType {
        llvm: Default::default(),
        drop_flag: false,
        repr: TEXT_LOOP.to_string(),
        fields: vec![
            field("text", LType::String),
            field("delimiter", LType::String),
            field("place", LType::Int),
        ],
    })
}

impl Generator<'_> {
    /// Lowers `let iterator = aic_for_into_iter(string.split(text, delimiter))`. `None`
    /// for other loops, and for a loop that needs the list.
    pub(super) fn gen_text_loop_start(
        &mut self,
        symbol: ir::SymbolId,
        name: &str,
        source: &ir::Expr,
        fctx: &mut FnCtx,
    ) -> Option<Option<LetBinding>> {
        if self.last_uses.borrows().loops.get(&symbol) != Some(&LoopMode::Parts) {
            return None;
        }
        let ir::ExprKind::Call { args, .. } = &source.kind else {
            return None;
        };
        let [text, delimiter] = args.as_slice() else {
            return None;
        };
        // The delimiter can change the text, as in every call.
        let state = self.gen_expr_by(source, fctx, |generator, fctx| {
            generator.text_loop_state([text, delimiter], fctx)
        });
        Some(state.map(|state| {
            let slot = self.alloc_binding_slot(&state.ty, fctx);
            self.store_in_slot(&state, &slot, fctx);
            fctx.mem.vec_views.insert(slot.clone());
            LetBinding::new(symbol, name, state.ty, slot)
        }))
    }

    /// The state before the first part. It owns the text and the delimiter.
    fn text_loop_state(
        &mut self,
        [text, delimiter]: [&ir::Expr; 2],
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let text = self.gen_expr(text, fctx)?;
        let delimiter = self.gen_expr(delimiter, fctx)?;
        let owned = [text, delimiter].map(|value| self.own_operand(value, fctx));
        let ty = text_loop_type();
        let llvm = llvm_type(&ty);
        let mut state = "zeroinitializer".to_string();
        for (index, value) in owned.iter().enumerate() {
            let next = self.new_temp();
            fctx.lines.push(format!(
                "  {next} = insertvalue {llvm} {state}, {} {}, {index}",
                llvm_type(&value.ty),
                coerce_repr(value, &value.ty)
            ));
            state = next;
        }
        Some(Value {
            ty,
            repr: Some(state),
        })
    }

    /// The next part of the text of a loop from `gen_text_loop_start`, as an `Option`
    /// that owns it.
    pub(super) fn next_text_part(
        &mut self,
        state: &Local,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let llvm = llvm_type(&state.ty);
        let mut operands = Vec::new();
        for index in 0..PLACE_FIELD {
            let [address, field] = [(); 2].map(|()| self.new_temp());
            let string = llvm_type(&LType::String);
            fctx.lines.extend([
                format!(
                    "  {address} = getelementptr inbounds {llvm}, {llvm}* {}, i32 0, i32 {index}",
                    state.ptr
                ),
                format!("  {field} = load {string}, {string}* {address}"),
            ]);
            let field = Value {
                ty: LType::String,
                repr: Some(field),
            };
            let (ptr, len, _) = self.string_parts(&field, span, fctx)?;
            operands.push(format!("i8* {ptr}, i64 {len}"));
        }
        let part_ptr = self.alloc_entry_slot_llvm("i8*", fctx);
        let part_len = self.alloc_entry_slot_llvm("i64", fctx);
        let [place, found, has_value, ptr, len] = [(); 5].map(|()| self.new_temp());
        fctx.lines.extend([
            format!(
                "  {place} = getelementptr inbounds {llvm}, {llvm}* {}, i32 0, i32 {PLACE_FIELD}",
                state.ptr
            ),
            format!(
                "  {found} = call i64 @aic_rt_string_next_part({}, i64* {place}, i8** {part_ptr}, i64* {part_len})",
                operands.join(", ")
            ),
            format!("  {has_value} = icmp ne i64 {found}, 0"),
            format!("  {ptr} = load i8*, i8** {part_ptr}"),
            format!("  {len} = load i64, i64* {part_len}"),
        ]);
        let part = self.build_string_value(&ptr, &len, &len, fctx);
        let option_ty = self.parse_type_repr("Option[String]", span)?;
        self.wrap_option_with_condition(&option_ty, part, &has_value, span, fctx)
    }
}
