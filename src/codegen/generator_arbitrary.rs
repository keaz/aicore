//! `T::arbitrary(gen)`: makes a value of any type for a property test.
//!
//! The functions of `std.testing` choose the numbers, characters, texts and lists. Each
//! struct, tuple, enum and box gets one function here, `T @aic_arbitrary_N(Gen* %gen)`,
//! which makes the parts in the order of the declaration. An `impl Arbitrary` of the
//! program goes first, at every place.
//!
//! An enum asks for the number of a variant. The variants that end soonest come first, so
//! the number 0 always leads to an end: a list of zeros makes the simplest value of a type.
//! `std.testing` relies on that to end the values of recursive types, and `aic test` to
//! make a counterexample smaller.

use super::generator_memory::{drop_flag_index, hoist_allocas, is_vec_type, GlueKind};
use super::generator_traits::field_parts;
use super::*;
use crate::core_traits::{CoreTrait, TESTING_MODULE};

/// How many steps a value of a type needs at least; `None` when it has no end.
type Steps = BTreeMap<String, usize>;

fn no_span() -> crate::span::Span {
    crate::span::Span::new(0, 0)
}

impl Generator<'_> {
    pub(super) fn gen_testing_builtin_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        match (name, args) {
            ("aic_arbitrary_intrinsic", [gen, marker]) => {
                Some(self.gen_arbitrary(gen, marker, fctx))
            }
            ("aic_debug_text_intrinsic", [value]) => Some(self.gen_debug_text(value, fctx)),
            ("aic_test_report_intrinsic", [_]) => Some(self.gen_io_string_void_call(
                "aic_rt_test_report",
                args,
                "aic_test_report_intrinsic",
                no_span(),
                fctx,
            )),
            _ => None,
        }
    }

    /// `gen` is a `RefMut[Gen]`, and the type of `marker` an `Option` of the wanted type.
    fn gen_arbitrary(
        &mut self,
        gen: &ir::Expr,
        marker: &ir::Expr,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let gen_value = self.gen_expr(gen, fctx)?;
        let marker_value = self.gen_expr(marker, fctx)?;
        let ty = self.json_marker_payload_ty(&marker_value.ty, marker.span)?;
        let pointer = coerce_repr(&gen_value, &gen_value.ty);
        let mut lines = Vec::new();
        let repr = self.push_arbitrary(&ty, &gen_value.ty, &pointer, &mut lines);
        fctx.lines.extend(lines);
        Some(Value { ty, repr })
    }

    /// The text of the trait `Debug`, or `<Type>` for a value without one.
    fn gen_debug_text(&mut self, value: &ir::Expr, fctx: &mut FnCtx) -> Option<Value> {
        let value = self.gen_expr(value, fctx)?;
        if self.has_core_trait(CoreTrait::Debug, &value.ty) {
            let function = self.text_fn(CoreTrait::Debug, &value.ty);
            return Some(self.gen_text_call(&function, &value, fctx));
        }
        let shown = crate::type_names::written(&render_type(&value.ty)).into_owned();
        Some(self.string_literal(&format!("<{shown}>"), fctx))
    }

    /// The function `name` of `std.testing`, with the type arguments `types`.
    fn testing_fn(&mut self, name: &str, types: Vec<String>) -> Option<String> {
        let found = self.program.items.iter().find_map(|item| match item {
            ir::Item::Function(func) if func.name == name => {
                let module = self.function_modules_by_symbol.get(&func.symbol)?;
                (module == TESTING_MODULE).then_some(func.symbol)
            }
            _ => None,
        })?;
        self.method_llvm_name(&ir::CallTypeArgs::of(found, types), no_span())
    }

    /// Calls the function `name` of `std.testing` with `gen` and `more`.
    fn push_testing_call(
        &mut self,
        name: &str,
        types: Vec<String>,
        [ret, gen_ty, more]: [&str; 3],
        lines: &mut Vec<String>,
    ) -> String {
        let result = self.new_temp();
        match self.testing_fn(name, types) {
            Some(function) => lines.push(format!(
                "  {result} = call {ret} @{function}({gen_ty} %gen{more})"
            )),
            None => self.diagnostics.push(Diagnostic::error(
                "E5012",
                format!("unknown function '{name}' in codegen"),
                self.file,
                no_span(),
            )),
        }
        result
    }

    /// A new value of `ty`, which the caller owns. `None` for `()`.
    fn push_arbitrary(
        &mut self,
        ty: &LType,
        gen_ty: &LType,
        gen: &str,
        lines: &mut Vec<String>,
    ) -> Option<String> {
        if *ty == LType::Unit {
            return None;
        }
        let function = self.arbitrary_fn(ty, gen_ty)?;
        let made = self.new_temp();
        lines.push(format!(
            "  {made} = call {} @{function}({} {gen})",
            llvm_type(ty),
            llvm_type(gen_ty)
        ));
        Some(made)
    }

    /// `define T @f(Gen* %gen)`.
    fn arbitrary_fn(&mut self, ty: &LType, gen_ty: &LType) -> Option<String> {
        if let Some(method) = self.core_impl(CoreTrait::Arbitrary, ty) {
            return self.method_llvm_name(&method, no_span());
        }
        let key = format!("arbitrary {ty:?}");
        if let Some(name) = self.memory_ops_globals.get(&key) {
            return Some(name.clone());
        }
        let name = format!("aic_arbitrary_{}", self.memory_ops_globals.len());
        self.memory_ops_globals.insert(key, name.clone());
        let mut lines = vec![
            format!(
                "define internal {} @{name}({} %gen) {{",
                llvm_type(ty),
                llvm_type(gen_ty)
            ),
            "entry:".to_string(),
        ];
        self.push_arbitrary_body(ty, gen_ty, &mut lines);
        lines.push("}".to_string());
        let mut body = lines.split_off(1);
        hoist_allocas(&mut body);
        lines.extend(body);
        self.deferred_fn_defs.push(lines);
        Some(name)
    }

    fn push_arbitrary_body(&mut self, ty: &LType, gen_ty: &LType, lines: &mut Vec<String>) {
        let llvm_ty = llvm_type(ty);
        let gen_llvm = llvm_type(gen_ty);
        let call = [llvm_ty.as_str(), gen_llvm.as_str(), ""];
        let made = match ty {
            LType::Bool => self.push_testing_call("aic_arbitrary_bool", vec![], call, lines),
            LType::Char => self.push_testing_call("aic_arbitrary_char", vec![], call, lines),
            LType::String => self.push_testing_call("aic_arbitrary_string", vec![], call, lines),
            LType::Float32 | LType::Float64 => {
                let is_wide = i64::from(*ty == LType::Float64);
                let more = format!(", i1 {is_wide}");
                let wide = ["double", gen_llvm.as_str(), &more];
                let made = self.push_testing_call("aic_arbitrary_float", vec![], wide, lines);
                if *ty == LType::Float64 {
                    made
                } else {
                    let narrow = self.new_temp();
                    lines.push(format!("  {narrow} = fptrunc double {made} to float"));
                    narrow
                }
            }
            _ if is_integral_type(ty) => self.push_arbitrary_number(ty, &gen_llvm, lines),
            _ if is_vec_type(ty) => {
                let item = self.parts_of(ty).pop();
                let types = item.iter().map(render_type).collect();
                self.push_testing_call("aic_arbitrary_vec", types, call, lines)
            }
            _ => {
                self.push_arbitrary_parts(ty, gen_ty, lines);
                return;
            }
        };
        lines.push(format!("  ret {llvm_ty} {made}"));
    }

    /// A number of an integer type. `std.testing` makes it with 64 bits, or with 128 for the
    /// types that need them.
    fn push_arbitrary_number(
        &mut self,
        ty: &LType,
        gen_llvm: &str,
        lines: &mut Vec<String>,
    ) -> String {
        let is_signed = i64::from(!is_unsigned_integer_type(ty));
        let bits = i64::from(integer_width_bits(ty).unwrap_or(64));
        if bits > 64 {
            let call = ["i128", gen_llvm, &format!(", i1 {is_signed}")];
            return self.push_testing_call("aic_arbitrary_wide", vec![], call, lines);
        }
        let more = format!(", i64 {}, i1 {is_signed}", bits - is_signed);
        let call = ["i64", gen_llvm, &more];
        let made = self.push_testing_call("aic_arbitrary_int", vec![], call, lines);
        if bits == 64 {
            return made;
        }
        let number = self.new_temp();
        lines.push(format!(
            "  {number} = trunc i64 {made} to {}",
            llvm_type(ty)
        ));
        number
    }

    /// A box, struct, tuple or enum. Its slot is empty first, and gets one part after the
    /// other. A panic releases the parts that are there. `drop` runs only for a whole
    /// value, so the flag for it comes last.
    fn push_arbitrary_parts(&mut self, ty: &LType, gen_ty: &LType, lines: &mut Vec<String>) {
        let llvm_ty = llvm_type(ty);
        if let Some(contents) = self.box_contents(ty) {
            let value = self.push_arbitrary(&contents, gen_ty, "%gen", lines);
            let value = value.unwrap_or_else(|| "zeroinitializer".to_string());
            let made = self.push_new_box(ty, &contents, &value, lines);
            lines.push(format!("  ret {llvm_ty} {made}"));
            return;
        }
        lines.extend([
            format!("  %slot = alloca {llvm_ty}"),
            format!("  store {llvm_ty} zeroinitializer, {llvm_ty}* %slot"),
        ]);
        let is_owned = self.type_has_shared(ty);
        if is_owned {
            let release = self.memory_glue(GlueKind::Release, ty);
            lines.push(unwind::own_slot(&release, &llvm_ty, "%slot"));
        }
        let can_nest = self.is_a_level(ty);
        self.push_arbitrary_depth(can_nest, 1, gen_ty, lines);
        match ty {
            LType::Struct(layout) => {
                for (index, part_ty) in field_parts(layout) {
                    self.push_arbitrary_part(ty, index, &part_ty, gen_ty, lines);
                }
            }
            LType::Enum(layout) => self.push_arbitrary_variant(ty, layout, gen_ty, lines),
            _ => self.refuse_core(CoreTrait::Arbitrary, ty),
        }
        self.push_arbitrary_depth(can_nest, -1, gen_ty, lines);
        if let Some(index) = drop_flag_index(ty) {
            let flag = self.push_place_of_part(ty, "%slot", index, lines);
            lines.push(format!("  store i64 1, i64* {flag}"));
        }
        if is_owned {
            lines.push(unwind::disown("%slot"));
        }
        lines.extend([
            format!("  %made = load {llvm_ty}, {llvm_ty}* %slot"),
            format!("  ret {llvm_ty} %made"),
        ]);
    }

    /// Makes part `index` of the value in `%slot`.
    fn push_arbitrary_part(
        &mut self,
        ty: &LType,
        index: usize,
        part_ty: &LType,
        gen_ty: &LType,
        lines: &mut Vec<String>,
    ) {
        if let Some(part) = self.push_arbitrary(part_ty, gen_ty, "%gen", lines) {
            let place = self.push_place_of_part(ty, "%slot", index, lines);
            let llvm_ty = llvm_type(part_ty);
            lines.push(format!("  store {llvm_ty} {part}, {llvm_ty}* {place}"));
        }
    }

    /// Tells `gen` how many values of recursive types are around the next one.
    fn push_arbitrary_depth(
        &mut self,
        can_nest: bool,
        step: i64,
        gen_ty: &LType,
        lines: &mut Vec<String>,
    ) {
        if !can_nest {
            return;
        }
        if let Some(function) = self.testing_fn("aic_arbitrary_step", vec![]) {
            let gen_llvm = llvm_type(gen_ty);
            lines.push(format!(
                "  call void @{function}({gen_llvm} %gen, i64 {step})"
            ));
        }
    }

    /// Whether a value of `ty` is one level of a value of a recursive type. An enum of the
    /// program is one, and its payloads, boxes and `Option`s are not. A struct is one when
    /// no such enum is between it and the next one, as in `struct Dir { dirs: Vec[Dir] }`.
    fn is_a_level(&mut self, ty: &LType) -> bool {
        let is_level_enum = |ty: &LType| {
            let name = render_type(ty);
            let is_plain = matches!(base_type_name(&name), "Option" | "Result");
            matches!(ty, LType::Enum(_)) && !is_plain
        };
        if is_level_enum(ty) {
            return self.holds_itself(ty);
        }
        let goal = render_type(ty);
        let mut seen = BTreeSet::new();
        let mut left = vec![ty.clone()];
        while let Some(part) = left.pop() {
            for part in self.json_parts_of(&part) {
                let name = render_type(&part);
                if name == goal {
                    return matches!(ty, LType::Struct(_));
                }
                if !is_level_enum(&part) && seen.insert(name) {
                    left.push(part);
                }
            }
        }
        false
    }

    fn push_arbitrary_variant(
        &mut self,
        ty: &LType,
        layout: &EnumLayoutType,
        gen_ty: &LType,
        lines: &mut Vec<String>,
    ) {
        let steps = self.steps_to_make(ty);
        let steps_of = |variant: &EnumVariantType| match &variant.payload {
            Some(payload) => steps.get(&render_type(payload)).copied(),
            None => Some(0),
        };
        // A variant without an end is the last one.
        let mut order: Vec<(usize, usize)> = (layout.variants.iter().enumerate())
            .map(|(index, variant)| (steps_of(variant).unwrap_or(usize::MAX), index))
            .collect();
        order.sort_unstable();
        let Some((first, _)) = order.first().copied() else {
            return self.refuse_core(CoreTrait::Arbitrary, ty);
        };
        let simple = order.iter().filter(|(steps, _)| *steps == first).count();
        let more = format!(", i64 {}, i64 {simple}", order.len());
        let gen_llvm = llvm_type(gen_ty);
        let choice = self.push_testing_call(
            "aic_arbitrary_variant",
            vec![],
            ["i64", &gen_llvm, &more],
            lines,
        );
        let tag_place = self.push_place_of_part(ty, "%slot", 0, lines);
        lines.push(format!("  switch i64 {choice}, label %choice_0 ["));
        for choice in 1..order.len() {
            lines.push(format!("    i64 {choice}, label %choice_{choice}"));
        }
        lines.push("  ]".to_string());
        for (choice, (_, index)) in order.into_iter().enumerate() {
            lines.push(format!("choice_{choice}:"));
            // The tag comes with the payload: until then a panic finds an empty value.
            if let Some(payload) = layout.variants[index].payload.clone() {
                self.push_arbitrary_part(ty, index + 1, &payload, gen_ty, lines);
            }
            lines.extend([
                format!("  store i32 {index}, i32* {tag_place}"),
                "  br label %chosen".to_string(),
            ]);
        }
        lines.push("chosen:".to_string());
    }

    /// The least number of enums around each other in a value of `ty`, and of the types in
    /// it. A type that is not in the result has no value with an end.
    fn steps_to_make(&mut self, ty: &LType) -> Steps {
        let mut types = BTreeMap::new();
        let mut left = vec![ty.clone()];
        while let Some(ty) = left.pop() {
            let name = render_type(&ty);
            if types.contains_key(&name) {
                continue;
            }
            // Its values come from the program, or can be empty.
            let is_free = self.core_impl(CoreTrait::Arbitrary, &ty).is_some() || is_vec_type(&ty);
            let is_enum = matches!(ty, LType::Enum(_)) && !is_free;
            let ways: Vec<Vec<String>> = match &ty {
                _ if is_free => vec![Vec::new()],
                LType::Enum(layout) => {
                    let payloads = layout.variants.iter().map(|variant| &variant.payload);
                    payloads
                        .map(|payload| payload.iter().map(render_type).collect())
                        .collect()
                }
                _ => vec![self.parts_of(&ty).iter().map(render_type).collect()],
            };
            if !is_free {
                left.extend(self.parts_of(&ty));
            }
            types.insert(name, (is_enum, ways));
        }
        let mut steps = Steps::new();
        // Each round finds the types that need one step more, so the first number that a
        // type gets is the least one.
        for round in 0..=types.len() {
            while steps.len() < types.len() {
                let of_way = |way: &Vec<String>, steps: &Steps| {
                    let parts = way.iter().map(|part| steps.get(part).copied());
                    let most = parts.collect::<Option<Vec<_>>>()?;
                    Some(most.into_iter().max().unwrap_or(0))
                };
                let new: Vec<_> = (types.iter())
                    .filter(|(name, _)| !steps.contains_key(*name))
                    .filter(|(_, (is_enum, ways))| {
                        let least = ways.iter().filter_map(|way| of_way(way, &steps)).min();
                        least.is_some_and(|least| least + usize::from(*is_enum) <= round)
                    })
                    .map(|(name, _)| name.clone())
                    .collect();
                if new.is_empty() {
                    break;
                }
                steps.extend(new.into_iter().map(|name| (name, round)));
            }
        }
        steps
    }
}
