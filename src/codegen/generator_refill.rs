//! `v[i] = change(v[i]);` and `*r = change(*r);`: the old value moves into the
//! expression, and the statement gives the place a new one.
//!
//! The ownership pass finds these reads (`Borrows::refilled`, see
//! `src/ownership/data/refill.rs`). The value stays in its place until something
//! keeps it. Then [`Generator::take_refilled`] takes it from there and leaves
//! zero, so that `change` is the only owner and need not copy it.
//!
//! When `change` panics, a `drop` method and the code after `clear_panic` read what
//! is left there. A type with a condition has to be right for them too, because the
//! compiler leaves out checks that follow from the condition. So zero is not enough
//! for such a part, see [`Generator::push_emptied`].

use super::generator_box::is_box_type;
use super::generator_memory::is_vec_type;
use super::*;

/// The place of a value that the assignment around it fills again.
#[derive(Debug, Clone)]
pub(super) struct RefilledPlace {
    place: ir::Expr,
    /// See [`crate::ownership::Borrows::refilled`].
    after_operands: bool,
    /// The hidden locals with the indexes of the assigned place.
    indexes: Vec<String>,
}

impl RefilledPlace {
    pub(super) fn can_be_taken(&self, operands_are_evaluated: bool) -> bool {
        operands_are_evaluated || !self.after_operands
    }
}

impl<'a> Generator<'a> {
    /// Whether `expr` is the place that the statement around it fills, and its
    /// value can move out. Emits no code.
    pub(super) fn refilled_place(
        &mut self,
        expr: &ir::Expr,
        fctx: &FnCtx,
    ) -> Option<RefilledPlace> {
        let after_operands = *self.last_uses.borrows().refilled.get(&expr.node)?;
        let place = ir::place_of_read(expr);
        // In generic code, only the concrete type tells whether the value has one
        // owner. `ValuePlace::moved` is for those.
        let ty = self.place_type_without_codegen(&place, fctx)?;
        self.type_is_transferable(&ty, false)
            .then(|| RefilledPlace {
                place,
                after_operands,
                indexes: fctx.mem.assigned_indexes.clone(),
            })
    }

    /// The value in `refilled`. It stays there until [`Self::take_refilled`].
    pub(super) fn gen_refilled(
        &mut self,
        refilled: RefilledPlace,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let owner = self.lent_place(&refilled.place, fctx)?.owner;
        self.gen_place_indexes(&refilled.place, fctx)?;
        let (ptr, ty) = self.place_address(&refilled.place, false, fctx)?;
        let llvm_ty = llvm_type(&ty);
        let repr = self.new_temp();
        fctx.lines
            .push(format!("  {repr} = load {llvm_ty}, {llvm_ty}* {ptr}"));
        fctx.mem.refilled.insert(repr.clone(), refilled);
        let owners = self.owners_of_place(&owner, fctx);
        fctx.mem.borrowed.insert(repr.clone(), owners);
        Some(Value {
            ty,
            repr: Some(repr),
        })
    }

    /// Takes the value out of `refilled`. If the indexes lead to another element
    /// than the assigned one, that element keeps it, and the result is a second
    /// owner.
    pub(super) fn take_refilled(
        &mut self,
        refilled: &RefilledPlace,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let (ptr, ty) = self.place_address(&refilled.place, true, fctx)?;
        let mut is_same = "true".to_string();
        let indexes = ir::place_indexes(&refilled.place);
        for (index, assigned) in indexes.into_iter().zip(&refilled.indexes) {
            let read = fctx.mem.place_indexes.get(&index.node)?.clone();
            let assigned = find_local(&fctx.vars, assigned)?;
            let assigned = self.local_ptr(&assigned, fctx);
            let [left, right, equal, all] = [(); 4].map(|()| self.new_temp());
            fctx.lines.extend([
                format!("  {left} = load i64, i64* {read}"),
                format!("  {right} = load i64, i64* {assigned}"),
                format!("  {equal} = icmp eq i64 {left}, {right}"),
                format!("  {all} = and i1 {is_same}, {equal}"),
            ]);
            is_same = all;
        }
        Some(self.take_if(&ptr, &ty, &is_same, fctx))
    }

    /// The type of the value in a newtype or a refinement type with a condition.
    fn contents_with_condition(&self, ty: &LType) -> Option<LType> {
        let contents = self.newtype_contents(ty)?;
        let LType::Struct(layout) = ty else {
            return None;
        };
        let template = self.struct_templates.get(base_type_name(&layout.repr))?;
        template.has_condition.then_some(contents)
    }

    /// Whether zero is no value of `ty`, because a part of it has a type with a
    /// condition. The elements of a list do not count: an empty list has none.
    fn zero_breaks_a_condition(&self, ty: &LType) -> bool {
        match ty {
            LType::Struct(_) if is_vec_type(ty) || is_box_type(ty) => false,
            LType::Struct(layout) => {
                let mut fields = layout.fields.iter();
                self.contents_with_condition(ty).is_some()
                    || fields.any(|field| self.zero_breaks_a_condition(&field.ty))
            }
            LType::Enum(layout) => {
                let mut payloads = layout.variants.iter().filter_map(|it| it.payload.as_ref());
                payloads.any(|payload| self.zero_breaks_a_condition(payload))
            }
            _ => false,
        }
    }

    /// What stays in a place that `value` moved out of, and that other code can read
    /// after a panic. Mostly it is zero, which owns nothing. The parts of a type with a
    /// condition keep their value: a number stays, and a text gets one more owner. An
    /// enum is its first variant without such a part.
    pub(super) fn push_emptied(
        &mut self,
        ty: &LType,
        value: &str,
        lines: &mut Vec<String>,
    ) -> String {
        if !self.zero_breaks_a_condition(ty) {
            return "zeroinitializer".to_string();
        }
        let key = format!("emptied {ty:?}");
        let name = match self.memory_ops_globals.get(&key) {
            Some(name) => name.clone(),
            None => self.emptied_fn(ty, key),
        };
        let llvm_ty = llvm_type(ty);
        let emptied = self.new_temp();
        lines.push(format!(
            "  {emptied} = call {llvm_ty} @{name}({llvm_ty} {value})"
        ));
        emptied
    }

    /// `define T @emptied(T %v)`, see [`Self::push_emptied`].
    fn emptied_fn(&mut self, ty: &LType, key: String) -> String {
        let name = format!("aic_mem_emptied_{}", self.memory_ops_globals.len());
        self.memory_ops_globals.insert(key, name.clone());
        let llvm_ty = llvm_type(ty);
        let mut lines = vec![
            format!("define internal {llvm_ty} @{name}({llvm_ty} %v) {{"),
            "entry:".to_string(),
        ];
        match ty {
            LType::Struct(layout) => {
                let keeps = self.contents_with_condition(ty).is_some();
                let mut rest = "zeroinitializer".to_string();
                for (index, field) in layout.fields.iter().enumerate() {
                    if !keeps && !self.zero_breaks_a_condition(&field.ty) {
                        continue;
                    }
                    let part = self.push_part(ty, "%v", index, &mut lines);
                    // A condition stands on a number, a `Bool`, a `Char` or a text.
                    let part = match keeps {
                        true => self.push_retain(&field.ty, &part, &mut lines),
                        false => self.push_emptied(&field.ty, &part, &mut lines),
                    };
                    rest = self.push_with_part(ty, &rest, (index, &field.ty, &part), &mut lines);
                }
                lines.push(format!("  ret {llvm_ty} {rest}"));
            }
            LType::Enum(layout) => {
                let payloads = layout.variants.iter().map(|it| it.payload.as_ref());
                let mut can_be_zero =
                    payloads.map(|it| it.is_none_or(|it| !self.zero_breaks_a_condition(it)));
                if let Some(index) = can_be_zero.position(|it| it) {
                    let empty = format!("insertvalue {llvm_ty} zeroinitializer, i32 {index}, 0");
                    lines.push(format!("  %empty = {empty}"));
                    lines.push(format!("  ret {llvm_ty} %empty"));
                } else {
                    let payloads = layout.variants.iter().enumerate();
                    let payloads = payloads
                        .filter_map(|(index, it)| Some((index, it.payload.clone()?)))
                        .collect::<Vec<_>>();
                    self.push_tag_switch(&llvm_ty, &payloads, &mut lines);
                    for (index, payload) in &payloads {
                        lines.push(format!("variant_{index}:"));
                        let part = self.push_part(ty, "%v", index + 1, &mut lines);
                        let part = self.push_emptied(payload, &part, &mut lines);
                        let tag = index.to_string();
                        let tag = (0, &LType::Int32, tag.as_str());
                        let tagged = self.push_with_part(ty, "zeroinitializer", tag, &mut lines);
                        let whole = (index + 1, payload, part.as_str());
                        let whole = self.push_with_part(ty, &tagged, whole, &mut lines);
                        lines.push(format!("  ret {llvm_ty} {whole}"));
                    }
                    lines.push("done:".to_string());
                    lines.push(format!("  ret {llvm_ty} zeroinitializer"));
                }
            }
            _ => lines.push(format!("  ret {llvm_ty} zeroinitializer")),
        }
        lines.push("}".to_string());
        self.deferred_fn_defs.push(lines);
        name
    }

    /// `value` of the type `ty` with another part at an index of its LLVM type.
    fn push_with_part(
        &mut self,
        ty: &LType,
        value: &str,
        (index, part_ty, part): (usize, &LType, &str),
        lines: &mut Vec<String>,
    ) -> String {
        let result = self.new_temp();
        lines.push(format!(
            "  {result} = insertvalue {} {value}, {} {part}, {index}",
            llvm_type(ty),
            llvm_type(part_ty)
        ));
        result
    }
}
