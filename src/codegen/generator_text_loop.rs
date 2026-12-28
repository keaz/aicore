//! A direct `for` loop over `string.split` or `char.chars` (`LoopMode::Parts`).
//!
//! Only the loop sees the list. Instead of building it, keep the text and the optional
//! delimiter until the loop ends. Each turn owns its part, either a string or a scalar.

use super::*;
use crate::ownership::LoopMode;

/// The last field is always the byte index where the next part starts.
const TEXT_LOOP: &str = "__TextLoop";
const CHAR_LOOP: &str = "__CharLoop";

pub(super) fn is_text_loop(ty: &LType) -> bool {
    matches!(ty, LType::Struct(layout) if layout.repr == TEXT_LOOP || layout.repr == CHAR_LOOP)
}

fn text_loop_type(split: bool) -> LType {
    let field = |name: &str, ty: LType| StructFieldType {
        name: name.to_string(),
        ty,
    };
    let mut fields = vec![field("text", LType::String)];
    if split {
        fields.push(field("delimiter", LType::String));
    }
    fields.push(field("place", LType::Int));
    LType::from(StructLayoutType {
        llvm: Default::default(),
        drop_flag: false,
        repr: if split { TEXT_LOOP } else { CHAR_LOOP }.to_string(),
        fields,
    })
}

impl Generator<'_> {
    /// Lowers a text loop only when the program has no other use for its list.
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
        let (text, delimiter) = match args.as_slice() {
            [text] => (text, None),
            [text, delimiter] => (text, Some(delimiter)),
            _ => return None,
        };
        let state = self.gen_expr_by(source, fctx, |generator, fctx| {
            generator.text_loop_state(text, delimiter, fctx)
        });
        Some(state.map(|state| {
            let slot = self.alloc_binding_slot(&state.ty, fctx);
            self.store_in_slot(&state, &slot, fctx);
            fctx.mem.vec_views.insert(slot.clone());
            LetBinding::new(symbol, name, state.ty, slot)
        }))
    }

    /// Evaluate both operands before taking ownership. The delimiter can change the text.
    fn text_loop_state(
        &mut self,
        text: &ir::Expr,
        delimiter: Option<&ir::Expr>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let text = self.gen_expr(text, fctx)?;
        let delimiter = match delimiter {
            Some(expr) => Some(self.gen_expr(expr, fctx)?),
            None => None,
        };
        let ty = text_loop_type(delimiter.is_some());
        let llvm = llvm_type(&ty);
        let mut state = "zeroinitializer".to_string();
        for (index, value) in std::iter::once(text).chain(delimiter).enumerate() {
            let value = self.own_operand(value, fctx);
            let next = self.new_temp();
            fctx.lines.push(format!(
                "  {next} = insertvalue {llvm} {state}, {} {}, {index}",
                llvm_type(&value.ty),
                coerce_repr(&value, &value.ty)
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
        let LType::Struct(layout) = &state.ty else {
            return None;
        };
        let place_field = layout.fields.len() - 1;
        let mut operands = Vec::new();
        for index in 0..place_field {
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
        let [place, found, has_value] = [(); 3].map(|()| self.new_temp());
        fctx.lines.push(format!(
            "  {place} = getelementptr inbounds {llvm}, {llvm}* {}, i32 0, i32 {place_field}",
            state.ptr
        ));
        if layout.repr == CHAR_LOOP {
            fctx.lines.extend([
                format!(
                    "  {found} = call i32 @aic_rt_char_next({}, i64* {place})",
                    operands[0]
                ),
                format!("  {has_value} = icmp sge i32 {found}, 0"),
            ]);
            let item = Value {
                ty: LType::Char,
                repr: Some(found),
            };
            let option_ty = self.parse_type_repr("Option[Char]", span)?;
            return self.wrap_option_with_condition(&option_ty, item, &has_value, span, fctx);
        }
        let part_ptr = self.alloc_entry_slot_llvm("i8*", fctx);
        let part_len = self.alloc_entry_slot_llvm("i64", fctx);
        let [ptr, len] = [(); 2].map(|()| self.new_temp());
        fctx.lines.extend([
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
