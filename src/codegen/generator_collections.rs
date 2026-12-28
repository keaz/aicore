use super::*;

impl<'a> Generator<'a> {
    pub(super) fn fn_sig_ret_by_name_or_suffix(&self, name: &str) -> Option<LType> {
        if let Some(sig) = self.fn_sig(name) {
            return Some(sig.ret.clone());
        }
        let dotted_suffix = format!(".{name}");
        self.fn_sigs
            .iter()
            .find(|(candidate, _)| candidate.ends_with(&dotted_suffix))
            .map(|(_, sig)| sig.ret.clone())
    }

    /// A `Vec` that takes over an array the runtime returned. The array and
    /// the elements in it belong to the new value.
    pub(super) fn build_vec_value_from_raw_i8_ptr(
        &mut self,
        expected_ty: &LType,
        items_ptr: &str,
        count: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let LType::Struct(layout) = expected_ty else {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "map builtin expects Vec return type, found '{}'",
                    render_type(expected_ty)
                ),
                self.file,
                span,
            ));
            return None;
        };
        if base_type_name(&layout.repr) != "Vec"
            || layout.fields.len() != 3
            || layout.fields[0].ty != LType::Int
            || layout.fields[1].ty != LType::Int
            || layout.fields[2].ty != LType::Int
        {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("map builtin expects Vec layout, found '{}'", layout.repr),
                self.file,
                span,
            ));
            return None;
        }
        self.extern_decls
            .insert("declare void @aic_rt_vec_adopt(i8*, i64)".to_string());
        fctx.lines.push(format!(
            "  call void @aic_rt_vec_adopt(i8* {items_ptr}, i64 {count})"
        ));
        let ptr_as_int = self.new_temp();
        fctx.lines.push(format!(
            "  {} = ptrtoint i8* {} to i64",
            ptr_as_int, items_ptr
        ));
        self.build_struct_value(
            layout,
            &[
                Value {
                    ty: LType::Int,
                    repr: Some(ptr_as_int),
                },
                Value {
                    ty: LType::Int,
                    repr: Some(count.to_string()),
                },
                Value {
                    ty: LType::Int,
                    repr: Some(count.to_string()),
                },
            ],
            span,
            fctx,
        )
    }

    pub(super) fn gen_vec_builtin_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        let canonical = match name {
            "aic_vec_new_intrinsic" => "new_vec",
            "aic_vec_new_with_capacity_intrinsic" => "new_vec_with_capacity",
            "aic_vec_of_intrinsic" => "vec_of",
            "aic_vec_get_intrinsic" => "get",
            "aic_vec_first_intrinsic" => "first",
            "aic_vec_last_intrinsic" => "last",
            "aic_vec_push_intrinsic" => "push",
            "aic_vec_pop_intrinsic" => "pop",
            "aic_vec_set_intrinsic" => "set",
            "aic_vec_insert_intrinsic" => "insert",
            "aic_vec_remove_at_intrinsic" => "remove_at",
            "aic_vec_contains_intrinsic" => "contains",
            "aic_vec_index_of_intrinsic" => "index_of",
            "aic_vec_reverse_intrinsic" => "reverse",
            "aic_vec_slice_intrinsic" => "slice",
            "aic_vec_append_intrinsic" => "append",
            "aic_vec_clear_intrinsic" => "clear",
            "aic_vec_reserve_intrinsic" => "reserve",
            "aic_vec_shrink_to_fit_intrinsic" => "shrink_to_fit",
            "aic_vec_take_intrinsic" => "take_at",
            "aic_vec_swap_remove_intrinsic" => "swap_remove",
            "aic_vec_try_reserve_intrinsic" => "try_reserve",
            _ => return None,
        };
        match canonical {
            "new_vec" => Some(self.gen_vec_new_call(name, args, span, expected_ty, fctx)),
            "new_vec_with_capacity" => {
                Some(self.gen_vec_new_with_capacity_call(name, args, span, expected_ty, fctx))
            }
            "vec_of" => Some(self.gen_vec_of_call(name, args, span, expected_ty, fctx)),
            "get" => Some(self.gen_vec_get_call(args, span, fctx)),
            "first" => Some(self.gen_vec_first_call(args, span, fctx)),
            "last" => Some(self.gen_vec_last_call(args, span, fctx)),
            "push" => Some(self.gen_vec_push_call(args, span, expected_ty, fctx)),
            "pop" => Some(self.gen_vec_pop_call(args, span, fctx)),
            "set" => Some(self.gen_vec_set_call(args, span, fctx)),
            "insert" => Some(self.gen_vec_insert_call(args, span, fctx)),
            "remove_at" => Some(self.gen_vec_remove_at_call(args, span, fctx)),
            "contains" => Some(self.gen_vec_contains_call(args, span, fctx)),
            "index_of" => Some(self.gen_vec_index_of_call(args, span, fctx)),
            "reverse" => Some(self.gen_vec_reverse_call(args, span, fctx)),
            "slice" => Some(self.gen_vec_slice_call(args, span, fctx)),
            "append" => Some(self.gen_vec_append_call(args, span, fctx)),
            "clear" => Some(self.gen_vec_clear_call(args, span, fctx)),
            "reserve" | "try_reserve" => {
                Some(self.gen_vec_reserve_call(canonical, args, span, fctx))
            }
            "shrink_to_fit" => Some(self.gen_vec_shrink_to_fit_call(args, span, fctx)),
            "take_at" | "swap_remove" => Some(self.gen_vec_take_call(canonical, args, span, fctx)),
            _ => None,
        }
    }

    pub(super) fn vec_result_ty(
        &mut self,
        name: &str,
        span: crate::span::Span,
        expected_ty: Option<&LType>,
    ) -> Option<LType> {
        let canonical_name = match name {
            "aic_vec_new_intrinsic" => "new_vec",
            "aic_vec_new_with_capacity_intrinsic" => "new_vec_with_capacity",
            "aic_vec_of_intrinsic" => "vec_of",
            "aic_vec_get_intrinsic" => "get",
            "aic_vec_first_intrinsic" => "first",
            "aic_vec_last_intrinsic" => "last",
            "aic_vec_push_intrinsic" => "push",
            "aic_vec_pop_intrinsic" => "pop",
            "aic_vec_set_intrinsic" => "set",
            "aic_vec_insert_intrinsic" => "insert",
            "aic_vec_remove_at_intrinsic" => "remove_at",
            "aic_vec_contains_intrinsic" => "contains",
            "aic_vec_index_of_intrinsic" => "index_of",
            "aic_vec_reverse_intrinsic" => "reverse",
            "aic_vec_slice_intrinsic" => "slice",
            "aic_vec_append_intrinsic" => "append",
            "aic_vec_clear_intrinsic" => "clear",
            "aic_vec_reserve_intrinsic" => "reserve",
            "aic_vec_shrink_to_fit_intrinsic" => "shrink_to_fit",
            _ => name,
        };
        if let Some(result_ty) = self.fn_sig_ret_by_name_or_suffix(name) {
            return Some(result_ty);
        }
        if let Some(result_ty) = self.fn_sig_ret_by_name_or_suffix(canonical_name) {
            return Some(result_ty);
        }
        if let Some(expected) = expected_ty {
            return Some(expected.clone());
        }
        self.diagnostics.push(Diagnostic::error(
            "E5012",
            format!("unknown function '{name}' in codegen"),
            self.file,
            span,
        ));
        None
    }

    /// The type of the elements of `vec_ty`, and its text.
    pub(super) fn vec_element_info(
        &mut self,
        vec_ty: &LType,
        context: &str,
        span: crate::span::Span,
    ) -> Option<(LType, String)> {
        let LType::Struct(layout) = vec_ty else {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("{context} expects Vec[T], found '{}'", render_type(vec_ty)),
                self.file,
                span,
            ));
            return None;
        };
        if base_type_name(&layout.repr) != "Vec" {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("{context} expects Vec[T], found '{}'", layout.repr),
                self.file,
                span,
            ));
            return None;
        }
        if layout.fields.len() != 3
            || layout.fields[0].ty != LType::Int
            || layout.fields[1].ty != LType::Int
            || layout.fields[2].ty != LType::Int
        {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("{context} expects Vec[T] layout with ptr/len/cap Int fields"),
                self.file,
                span,
            ));
            return None;
        }
        let Some(args) = extract_generic_args(&layout.repr) else {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "{context} expects applied Vec[T] type, found '{}'",
                    layout.repr
                ),
                self.file,
                span,
            ));
            return None;
        };
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "{context} expects one Vec type argument, found '{}'",
                    layout.repr
                ),
                self.file,
                span,
            ));
            return None;
        }
        let elem_repr = args[0].clone();
        let Some(elem_ty) = self.parse_type_repr(&elem_repr, span) else {
            return None;
        };
        Some((elem_ty, elem_repr))
    }

    pub(super) fn vec_elem_size(&mut self, elem_ty: &LType, fctx: &mut FnCtx) -> String {
        let elem_ptr = self.new_temp();
        let llvm_elem_ty = llvm_slot_type(elem_ty);
        fctx.lines.push(format!(
            "  {} = getelementptr {}, {}* null, i64 1",
            elem_ptr, llvm_elem_ty, llvm_elem_ty
        ));
        let elem_size = self.new_temp();
        fctx.lines.push(format!(
            "  {} = ptrtoint {}* {} to i64",
            elem_size, llvm_elem_ty, elem_ptr
        ));
        elem_size
    }

    pub(super) fn value_to_i8_ptr(&mut self, value: &Value, fctx: &mut FnCtx) -> String {
        let slot = self.alloc_entry_slot(&value.ty, fctx);
        fctx.lines.push(format!(
            "  store {} {}, {}* {}",
            llvm_slot_type(&value.ty),
            slot_repr(value, &value.ty),
            llvm_slot_type(&value.ty),
            slot
        ));
        let out = self.new_temp();
        fctx.lines.push(format!(
            "  {} = bitcast {}* {} to i8*",
            out,
            llvm_slot_type(&value.ty),
            slot
        ));
        out
    }

    pub(super) fn vec_ptr_len_cap_i8(
        &mut self,
        vec_value: &Value,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<(String, String, String)> {
        let (ptr_int, len, cap) = self.vec_parts(vec_value, span, fctx)?;
        let ptr = self.new_temp();
        fctx.lines
            .push(format!("  {} = inttoptr i64 {} to i8*", ptr, ptr_int));
        Some((ptr, len, cap))
    }

    pub(super) fn vec_slots_from_value(
        &mut self,
        vec_value: &Value,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<(String, String, String)> {
        let (ptr, len, cap) = self.vec_ptr_len_cap_i8(vec_value, span, fctx)?;
        let ptr_slot = self.new_temp();
        let len_slot = self.new_temp();
        let cap_slot = self.new_temp();
        fctx.lines.push(format!("  {} = alloca i8*", ptr_slot));
        fctx.lines.push(format!("  {} = alloca i64", len_slot));
        fctx.lines.push(format!("  {} = alloca i64", cap_slot));
        fctx.lines
            .push(format!("  store i8* {}, i8** {}", ptr, ptr_slot));
        fctx.lines
            .push(format!("  store i64 {}, i64* {}", len, len_slot));
        fctx.lines
            .push(format!("  store i64 {}, i64* {}", cap, cap_slot));
        Some((ptr_slot, len_slot, cap_slot))
    }

    /// Emits `call` of the runtime, which changes a `Vec` in slots. A `drop` or
    /// `clone` method of an element can panic. The function then still has what
    /// the slots hold, whose pointer is in `ptr` and whose capacity is in `cap`.
    fn push_vec_change(
        &mut self,
        call: String,
        [ptr, cap]: [&String; 2],
        elem_size: &str,
        elem_ops: &str,
        fctx: &mut FnCtx,
    ) {
        if elem_ops == "null" {
            fctx.lines.push(call);
            return;
        }
        let release = "aic_rt_vec_slots_release";
        self.declare_runtime(&format!("declare void @{release}(i8**, i64*, i64, i8*)"));
        let operands = format!("i8** {ptr}, i64* {cap}, i64 {elem_size}, i8* {elem_ops}");
        fctx.lines.extend([
            unwind::own_call(ptr, release, &operands),
            call,
            unwind::disown(ptr),
        ]);
    }

    pub(super) fn build_vec_value_from_parts(
        &mut self,
        expected_ty: &LType,
        ptr_i8: &str,
        len: &str,
        cap: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let LType::Struct(layout) = expected_ty else {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "vec builtin expects Vec return type, found '{}'",
                    render_type(expected_ty)
                ),
                self.file,
                span,
            ));
            return None;
        };
        if base_type_name(&layout.repr) != "Vec"
            || layout.fields.len() != 3
            || layout.fields[0].ty != LType::Int
            || layout.fields[1].ty != LType::Int
            || layout.fields[2].ty != LType::Int
        {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("vec builtin expects Vec[T] layout, found '{}'", layout.repr),
                self.file,
                span,
            ));
            return None;
        }
        let ptr_as_int = self.new_temp();
        fctx.lines
            .push(format!("  {} = ptrtoint i8* {} to i64", ptr_as_int, ptr_i8));
        self.build_struct_value(
            layout,
            &[
                Value {
                    ty: LType::Int,
                    repr: Some(ptr_as_int),
                },
                Value {
                    ty: LType::Int,
                    repr: Some(len.to_string()),
                },
                Value {
                    ty: LType::Int,
                    repr: Some(cap.to_string()),
                },
            ],
            span,
            fctx,
        )
    }

    pub(super) fn load_vec_from_slots(
        &mut self,
        expected_ty: &LType,
        ptr_slot: &str,
        len_slot: &str,
        cap_slot: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let ptr = self.new_temp();
        let len = self.new_temp();
        let cap = self.new_temp();
        fctx.lines
            .push(format!("  {} = load i8*, i8** {}", ptr, ptr_slot));
        fctx.lines
            .push(format!("  {} = load i64, i64* {}", len, len_slot));
        fctx.lines
            .push(format!("  {} = load i64, i64* {}", cap, cap_slot));
        self.build_vec_value_from_parts(expected_ty, &ptr, &len, &cap, span, fctx)
    }

    pub(super) fn gen_vec_new_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if !args.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "new_vec expects zero arguments",
                self.file,
                span,
            ));
            return None;
        }
        let result_ty = self.vec_result_ty(name, span, expected_ty)?;
        let _ = self.vec_element_info(&result_ty, "new_vec", span)?;
        let out_ptr_slot = self.new_temp();
        let out_len_slot = self.new_temp();
        let out_cap_slot = self.new_temp();
        fctx.lines.push(format!("  {} = alloca i8*", out_ptr_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_len_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_cap_slot));
        // An empty list is all zeros. Without a call of the runtime, LLVM knows its length.
        fctx.lines.extend([
            format!("  store i8* null, i8** {out_ptr_slot}"),
            format!("  store i64 0, i64* {out_len_slot}"),
            format!("  store i64 0, i64* {out_cap_slot}"),
        ]);
        self.load_vec_from_slots(
            &result_ty,
            &out_ptr_slot,
            &out_len_slot,
            &out_cap_slot,
            span,
            fctx,
        )
    }

    pub(super) fn gen_vec_new_with_capacity_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "new_vec_with_capacity expects one argument",
                self.file,
                span,
            ));
            return None;
        }
        let capacity = self.gen_expr(&args[0], fctx)?;
        if capacity.ty != LType::Int {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                "new_vec_with_capacity expects Int capacity",
                self.file,
                args[0].span,
            ));
            return None;
        }
        let result_ty = self.vec_result_ty(name, span, expected_ty)?;
        let (elem_ty, _) = self.vec_element_info(&result_ty, "new_vec_with_capacity", span)?;
        let elem_size = self.vec_elem_size(&elem_ty, fctx);
        let out_ptr_slot = self.new_temp();
        let out_len_slot = self.new_temp();
        let out_cap_slot = self.new_temp();
        fctx.lines.push(format!("  {} = alloca i8*", out_ptr_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_len_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_cap_slot));
        fctx.lines.push(format!(
            "  call void @aic_rt_vec_with_capacity(i64 {}, i64 {}, i8** {}, i64* {}, i64* {})",
            capacity.repr.clone().unwrap_or_else(|| "0".to_string()),
            elem_size,
            out_ptr_slot,
            out_len_slot,
            out_cap_slot
        ));
        // Already so, but LLVM does not see it.
        fctx.lines
            .push(format!("  store i64 0, i64* {out_len_slot}"));
        self.load_vec_from_slots(
            &result_ty,
            &out_ptr_slot,
            &out_len_slot,
            &out_cap_slot,
            span,
            fctx,
        )
    }

    pub(super) fn gen_vec_of_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "vec_of expects one argument",
                self.file,
                span,
            ));
            return None;
        }
        // Not for a list literal inside of the first element.
        let room = fctx.mem.list_len.take().unwrap_or(1);
        let dyn_elem = match expected_ty.filter(|ty| self.mentions_dyn(ty)) {
            Some(expected) => Some(self.vec_element_info(expected, "vec_of", span)?.0),
            None => None,
        };
        let mut value = self.gen_expr_with_expected(&args[0], dyn_elem.as_ref(), fctx)?;
        if let Some(elem) = &dyn_elem {
            value = self.coerce_value_to_expected(value, elem, args[0].span, fctx)?;
        }
        let canonical_name = match name {
            "aic_vec_of_intrinsic" => "vec_of",
            _ => name,
        };
        let result_ty = if let Some(expected) = expected_ty {
            expected.clone()
        } else if let Some(known) = self
            .fn_sigs
            .get(name)
            .map(|sig| sig.ret.clone())
            .or_else(|| self.fn_sig(canonical_name).map(|sig| sig.ret.clone()))
        {
            known
        } else {
            let inferred = format!("Vec[{}]", render_type(&value.ty));
            self.parse_type_repr(&inferred, span)?
        };
        let (elem_ty, elem_repr) = self.vec_element_info(&result_ty, "vec_of", span)?;
        let value = self.widen_integer_field_value(&value, &elem_ty, args[0].span, fctx);
        if value.ty != elem_ty {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "vec_of value type mismatch: expected '{}', found '{}'",
                    elem_repr,
                    render_type(&value.ty)
                ),
                self.file,
                args[0].span,
            ));
            return None;
        }
        let value = self.own_operand(value, fctx);
        self.emit_hold(&value, fctx);
        let value_ptr = self.value_to_i8_ptr(&value, fctx);
        let elem_size = self.vec_elem_size(&elem_ty, fctx);
        let out_ptr_slot = self.new_temp();
        let out_len_slot = self.new_temp();
        let out_cap_slot = self.new_temp();
        fctx.lines.push(format!("  {} = alloca i8*", out_ptr_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_len_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_cap_slot));
        fctx.lines.push(format!(
            "  call void @aic_rt_vec_of(i8* {}, i64 {}, i64 {}, i8** {}, i64* {}, i64* {})",
            value_ptr, elem_size, room, out_ptr_slot, out_len_slot, out_cap_slot
        ));
        // Already so, but LLVM does not see it.
        fctx.lines
            .push(format!("  store i64 1, i64* {out_len_slot}"));
        self.load_vec_from_slots(
            &result_ty,
            &out_ptr_slot,
            &out_len_slot,
            &out_cap_slot,
            span,
            fctx,
        )
    }

    pub(super) fn gen_vec_get_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 2 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "get expects two arguments",
                self.file,
                span,
            ));
            return None;
        }
        let vec_value = self.gen_expr(&args[0], fctx)?;
        let index_value = self.gen_expr(&args[1], fctx)?;
        if index_value.ty != LType::Int {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                "get expects Int index",
                self.file,
                args[1].span,
            ));
            return None;
        }
        let (elem_ty, elem_repr) = self.vec_element_info(&vec_value.ty, "get", args[0].span)?;
        let option_ty = self.parse_type_repr(&format!("Option[{}]", elem_repr), span)?;
        let (ptr, len, cap) = self.vec_ptr_len_cap_i8(&vec_value, args[0].span, fctx)?;
        let out_slot = self.alloc_entry_slot(&elem_ty, fctx);
        let parts = [&ptr, &len, &cap].map(String::as_str);
        let found = self.read_vec_element(
            parts,
            index_value.repr.as_deref().unwrap_or("0"),
            &elem_ty,
            &out_slot,
            fctx,
        );
        let has_value = self.new_temp();
        fctx.lines
            .push(format!("  {} = icmp ne i64 {}, 0", has_value, found));
        let loaded = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load {}, {}* {}",
            loaded,
            llvm_slot_type(&elem_ty),
            llvm_slot_type(&elem_ty),
            out_slot
        ));
        self.wrap_borrowed_option(
            &option_ty,
            Value {
                ty: elem_ty,
                repr: Some(loaded),
            },
            &has_value,
            span,
            fctx,
        )
    }

    /// `aic_vec_take_intrinsic(v, i)` and `aic_vec_swap_remove_intrinsic(v, i)`:
    /// the element at `i`, which moves out of the Vec, together with the Vec
    /// without it. `name` is `take_at` or `swap_remove`.
    pub(super) fn gen_vec_take_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 2 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                format!("{name} expects two arguments"),
                self.file,
                span,
            ));
            return None;
        }
        let vec_value = self.gen_expr(&args[0], fctx)?;
        let index_value = self.gen_expr(&args[1], fctx)?;
        if index_value.ty != LType::Int {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("{name} expects Int index"),
                self.file,
                args[1].span,
            ));
            return None;
        }
        let (elem_ty, elem_repr) = self.vec_element_info(&vec_value.ty, name, args[0].span)?;
        let option_ty = self.parse_type_repr(&format!("Option[{elem_repr}]"), span)?;
        let result_ty = self.parse_type_repr(
            &format!(
                "{TUPLE_INTERNAL_NAME}[Option[{elem_repr}], {}]",
                render_type(&vec_value.ty)
            ),
            span,
        )?;
        let elem_size = self.vec_elem_size(&elem_ty, fctx);
        let elem_ops = self.elem_ops_operand(&elem_ty);
        let vec_value = self.own_operand(vec_value, fctx);
        let (ptr_slot, len_slot, cap_slot) =
            self.vec_slots_from_value(&vec_value, args[0].span, fctx)?;
        let elem_llvm = llvm_slot_type(&elem_ty);
        let out_slot = self.alloc_entry_slot(&elem_ty, fctx);
        let out_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {out_ptr} = bitcast {elem_llvm}* {out_slot} to i8*"
        ));
        let index = index_value.repr.as_deref().unwrap_or("0");
        // A `for` loop takes the first element on every turn.
        let is_loop_step = name == "take_at" && index == "0";
        let after_call = (is_loop_step && elem_ops == "null").then(|| {
            self.take_first_uncounted(&elem_llvm, &out_slot, &ptr_slot, &len_slot, &cap_slot, fctx)
        });
        let mut found = self.new_temp();
        let call = format!(
            "  {found} = call i64 @aic_rt_vec_{name}(i8** {ptr_slot}, i64* {len_slot}, i64* {cap_slot}, i64 {index}, i64 {elem_size}, i8* {out_ptr}, i8* {elem_ops})"
        );
        let slots = [&ptr_slot, &cap_slot];
        self.push_vec_change(call, slots, &elem_size, &elem_ops, fctx);
        if let Some((taken_label, done_label)) = after_call {
            let called = found;
            found = self.new_temp();
            fctx.lines.push(format!("  br label %{done_label}"));
            fctx.lines.push(format!("{done_label}:"));
            fctx.lines.push(format!(
                "  {found} = phi i64 [ 1, %{taken_label} ], [ {called}, %{} ]",
                fctx.current_label
            ));
            fctx.current_label = done_label;
        }
        let has_value = self.new_temp();
        fctx.lines
            .push(format!("  {has_value} = icmp ne i64 {found}, 0"));
        let item = self.new_temp();
        fctx.lines.push(format!(
            "  {item} = load {elem_llvm}, {elem_llvm}* {out_slot}"
        ));
        let item = Value {
            ty: elem_ty,
            repr: Some(item),
        };
        let item = self.wrap_option_with_condition(&option_ty, item, &has_value, span, fctx)?;
        let rest =
            self.load_vec_from_slots(&vec_value.ty, &ptr_slot, &len_slot, &cap_slot, span, fctx)?;
        let result_llvm = llvm_type(&result_ty);
        let with_item = self.new_temp();
        fctx.lines.push(format!(
            "  {with_item} = insertvalue {result_llvm} undef, {} {}, 0",
            llvm_type(&item.ty),
            coerce_repr(&item, &item.ty)
        ));
        let result = self.new_temp();
        fctx.lines.push(format!(
            "  {result} = insertvalue {result_llvm} {with_item}, {} {}, 1",
            llvm_type(&rest.ty),
            coerce_repr(&rest, &rest.ty)
        ));
        Some(Value {
            ty: result_ty,
            repr: Some(result),
        })
    }

    /// What `aic_rt_vec_take_at` does for the first element, without a call,
    /// for elements that are not counted: the value becomes a view that starts
    /// one element later. The code that follows runs in the other cases (no
    /// element, or an offset that does not fit). Returns the labels of the
    /// block that took the element and of the block where both paths meet.
    fn take_first_uncounted(
        &mut self,
        elem_llvm: &str,
        out_slot: &str,
        ptr_slot: &str,
        len_slot: &str,
        cap_slot: &str,
        fctx: &mut FnCtx,
    ) -> (String, String) {
        use generator_memory::{VEC_CAPACITY_BITS, VEC_MAX_OFFSET};
        let taken_label = self.new_label("take_first");
        let call_label = self.new_label("take_call");
        let done_label = self.new_label("take_done");
        let [len, cap, offset, fits, has_items, inline] = [(); 6].map(|()| self.new_temp());
        let [ptr, first, item, next_first, next_ptr, next_len, next_cap] =
            [(); 7].map(|()| self.new_temp());
        fctx.lines.extend([
            format!("  {len} = load i64, i64* {len_slot}"),
            format!("  {cap} = load i64, i64* {cap_slot}"),
            format!("  {offset} = lshr i64 {cap}, {VEC_CAPACITY_BITS}"),
            format!("  {fits} = icmp ult i64 {offset}, {VEC_MAX_OFFSET}"),
            format!("  {has_items} = icmp sgt i64 {len}, 0"),
            format!("  {inline} = and i1 {fits}, {has_items}"),
            format!("  br i1 {inline}, label %{taken_label}, label %{call_label}"),
            format!("{taken_label}:"),
            format!("  {ptr} = load i8*, i8** {ptr_slot}"),
            format!("  {first} = bitcast i8* {ptr} to {elem_llvm}*"),
            format!("  {item} = load {elem_llvm}, {elem_llvm}* {first}"),
            format!("  store {elem_llvm} {item}, {elem_llvm}* {out_slot}"),
            format!("  {next_first} = getelementptr {elem_llvm}, {elem_llvm}* {first}, i64 1"),
            format!("  {next_ptr} = bitcast {elem_llvm}* {next_first} to i8*"),
            format!("  store i8* {next_ptr}, i8** {ptr_slot}"),
            format!("  {next_len} = sub i64 {len}, 1"),
            format!("  store i64 {next_len}, i64* {len_slot}"),
            // One more element to skip, and one less after it.
            format!(
                "  {next_cap} = add i64 {cap}, {}",
                (1_i64 << VEC_CAPACITY_BITS) - 1
            ),
            format!("  store i64 {next_cap}, i64* {cap_slot}"),
            format!("  br label %{done_label}"),
            format!("{call_label}:"),
        ]);
        fctx.current_label = call_label;
        (taken_label, done_label)
    }

    pub(super) fn gen_vec_first_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "first expects one argument",
                self.file,
                span,
            ));
            return None;
        }
        let vec_value = self.gen_expr(&args[0], fctx)?;
        let (elem_ty, elem_repr) = self.vec_element_info(&vec_value.ty, "first", args[0].span)?;
        let option_ty = self.parse_type_repr(&format!("Option[{}]", elem_repr), span)?;
        let (ptr, len, cap) = self.vec_ptr_len_cap_i8(&vec_value, args[0].span, fctx)?;
        let out_slot = self.alloc_entry_slot(&elem_ty, fctx);
        let parts = [&ptr, &len, &cap].map(String::as_str);
        let found = self.read_vec_element(parts, "0", &elem_ty, &out_slot, fctx);
        let has_value = self.new_temp();
        fctx.lines
            .push(format!("  {} = icmp ne i64 {}, 0", has_value, found));
        let loaded = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load {}, {}* {}",
            loaded,
            llvm_slot_type(&elem_ty),
            llvm_slot_type(&elem_ty),
            out_slot
        ));
        self.wrap_borrowed_option(
            &option_ty,
            Value {
                ty: elem_ty,
                repr: Some(loaded),
            },
            &has_value,
            span,
            fctx,
        )
    }

    pub(super) fn gen_vec_last_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "last expects one argument",
                self.file,
                span,
            ));
            return None;
        }
        let vec_value = self.gen_expr(&args[0], fctx)?;
        let (elem_ty, elem_repr) = self.vec_element_info(&vec_value.ty, "last", args[0].span)?;
        let option_ty = self.parse_type_repr(&format!("Option[{}]", elem_repr), span)?;
        let (ptr, len, cap) = self.vec_ptr_len_cap_i8(&vec_value, args[0].span, fctx)?;
        let index = self.new_temp();
        fctx.lines.push(format!("  {} = sub i64 {}, 1", index, len));
        let out_slot = self.alloc_entry_slot(&elem_ty, fctx);
        let parts = [&ptr, &len, &cap].map(String::as_str);
        let found = self.read_vec_element(parts, &index, &elem_ty, &out_slot, fctx);
        let has_value = self.new_temp();
        fctx.lines
            .push(format!("  {} = icmp ne i64 {}, 0", has_value, found));
        let loaded = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load {}, {}* {}",
            loaded,
            llvm_slot_type(&elem_ty),
            llvm_slot_type(&elem_ty),
            out_slot
        ));
        self.wrap_borrowed_option(
            &option_ty,
            Value {
                ty: elem_ty,
                repr: Some(loaded),
            },
            &has_value,
            span,
            fctx,
        )
    }

    pub(super) fn gen_vec_push_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 2 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "push expects two arguments",
                self.file,
                span,
            ));
            return None;
        }
        // The outermost step of a list literal asks for room for all of its elements.
        let literal_len = match fctx.mem.list_len {
            Some(_) => None,
            None => list_literal_len(args, span),
        };
        if literal_len.is_some() {
            fctx.mem.list_len = literal_len;
        }
        // `[Dog { .. }]` for a `Vec[dyn Speak]`: the elements do not tell the
        // type of the Vec.
        let vec_expected = expected_ty.filter(|ty| self.mentions_dyn(ty));
        let vec_value = self.gen_expr_with_expected(&args[0], vec_expected, fctx)?;
        let (elem_ty, elem_repr) = self.vec_element_info(&vec_value.ty, "push", args[0].span)?;
        let value = self.gen_expr_with_expected(&args[1], Some(&elem_ty), fctx)?;
        let Some(value) = self.coerce_value_to_expected(value, &elem_ty, args[1].span, fctx) else {
            return None;
        };
        if !self.types_compatible_for_codegen(&elem_ty, &value.ty, args[1].span) {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "push value type mismatch: expected '{}', found '{}'",
                    elem_repr,
                    render_type(&value.ty)
                ),
                self.file,
                args[1].span,
            ));
            return None;
        }
        let elem_size = self.vec_elem_size(&elem_ty, fctx);
        let value = self.own_operand(value, fctx);
        let elem_ops = self.elem_ops_operand(&elem_ty);
        let vec_value = self.own_operand(vec_value, fctx);
        let (ptr_slot, len_slot, cap_slot) =
            self.vec_slots_from_value(&vec_value, args[0].span, fctx)?;
        let call = self.vec_push_call([&ptr_slot, &len_slot, &cap_slot], &elem_ty, &value);
        let slots = [&ptr_slot, &cap_slot];
        self.push_vec_change(call, slots, &elem_size, &elem_ops, fctx);
        if let Some(len) = literal_len {
            // A constant, so LLVM can see how often a loop over a small list turns.
            fctx.lines
                .push(format!("  store i64 {len}, i64* {len_slot}"));
        }
        self.load_vec_from_slots(&vec_value.ty, &ptr_slot, &len_slot, &cap_slot, span, fctx)
    }

    pub(super) fn gen_vec_pop_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "pop expects one argument",
                self.file,
                span,
            ));
            return None;
        }
        let vec_value = self.gen_expr(&args[0], fctx)?;
        let (elem_ty, _) = self.vec_element_info(&vec_value.ty, "pop", args[0].span)?;
        let elem_size = self.vec_elem_size(&elem_ty, fctx);
        let elem_ops = self.elem_ops_operand(&elem_ty);
        let vec_value = self.own_operand(vec_value, fctx);
        let (ptr_slot, len_slot, cap_slot) =
            self.vec_slots_from_value(&vec_value, args[0].span, fctx)?;
        let call = format!(
            "  call void @aic_rt_vec_pop(i8** {}, i64* {}, i64* {}, i64 {}, i8* {})",
            ptr_slot, len_slot, cap_slot, elem_size, elem_ops
        );
        let slots = [&ptr_slot, &cap_slot];
        self.push_vec_change(call, slots, &elem_size, &elem_ops, fctx);
        self.load_vec_from_slots(&vec_value.ty, &ptr_slot, &len_slot, &cap_slot, span, fctx)
    }

    pub(super) fn gen_vec_set_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 3 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "set expects three arguments",
                self.file,
                span,
            ));
            return None;
        }
        let vec_value = self.gen_expr(&args[0], fctx)?;
        let index = self.gen_expr(&args[1], fctx)?;
        if index.ty != LType::Int {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                "set expects Int index",
                self.file,
                args[1].span,
            ));
            return None;
        }
        let (elem_ty, elem_repr) = self.vec_element_info(&vec_value.ty, "set", args[0].span)?;
        let value = self.gen_expr_with_expected(&args[2], Some(&elem_ty), fctx)?;
        let Some(value) = self.coerce_value_to_expected(value, &elem_ty, args[2].span, fctx) else {
            return None;
        };
        if !self.types_compatible_for_codegen(&elem_ty, &value.ty, args[2].span) {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "set value type mismatch: expected '{}', found '{}'",
                    elem_repr,
                    render_type(&value.ty)
                ),
                self.file,
                args[2].span,
            ));
            return None;
        }
        let value = self.own_operand(value, fctx);
        // `set` returns a new Vec; the runtime copies a buffer that other
        // values share, so they keep their contents.
        let elem_ops = self.elem_ops_operand(&elem_ty);
        let vec_value = self.own_operand(vec_value, fctx);
        let (ptr_slot, len_slot, cap_slot) =
            self.vec_slots_from_value(&vec_value, args[0].span, fctx)?;
        let index = index.repr.as_deref().unwrap_or("0");
        if elem_ops == "null" {
            // Nothing ends with the old element, so a store is enough.
            let slots = [&ptr_slot, &len_slot, &cap_slot].map(String::as_str);
            let element = self.own_vec_element(slots, index, &elem_ty, fctx);
            let elem_llvm = llvm_slot_type(&elem_ty);
            let found = self.new_temp();
            let store_label = self.new_label("set_store");
            let done_label = self.new_label("set_done");
            fctx.lines.extend([
                format!("  {found} = icmp ne {elem_llvm}* {element}, null"),
                format!("  br i1 {found}, label %{store_label}, label %{done_label}"),
                format!("{store_label}:"),
                format!(
                    "  store {}, {elem_llvm}* {element}",
                    slot_operand(&value, &elem_ty)
                ),
                format!("  br label %{done_label}"),
                format!("{done_label}:"),
            ]);
            fctx.current_label = done_label;
        } else {
            let elem_size = self.vec_elem_size(&elem_ty, fctx);
            let value_ptr = self.value_to_i8_ptr(&value, fctx);
            let updated = self.new_temp();
            let call = format!(
                "  {updated} = call i64 @aic_rt_vec_set(i8** {ptr_slot}, i64* {len_slot}, i64* {cap_slot}, i64 {index}, i64 {elem_size}, i8* {value_ptr}, i8* {elem_ops})"
            );
            let slots = [&ptr_slot, &cap_slot];
            self.push_vec_change(call, slots, &elem_size, &elem_ops, fctx);
        }
        self.load_vec_from_slots(&vec_value.ty, &ptr_slot, &len_slot, &cap_slot, span, fctx)
    }

    pub(super) fn gen_vec_insert_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 3 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "insert expects three arguments",
                self.file,
                span,
            ));
            return None;
        }
        let vec_value = self.gen_expr(&args[0], fctx)?;
        let index = self.gen_expr(&args[1], fctx)?;
        if index.ty != LType::Int {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                "insert expects Int index",
                self.file,
                args[1].span,
            ));
            return None;
        }
        let (elem_ty, elem_repr) = self.vec_element_info(&vec_value.ty, "insert", args[0].span)?;
        let value = self.gen_expr_with_expected(&args[2], Some(&elem_ty), fctx)?;
        let Some(value) = self.coerce_value_to_expected(value, &elem_ty, args[2].span, fctx) else {
            return None;
        };
        if !self.types_compatible_for_codegen(&elem_ty, &value.ty, args[2].span) {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "insert value type mismatch: expected '{}', found '{}'",
                    elem_repr,
                    render_type(&value.ty)
                ),
                self.file,
                args[2].span,
            ));
            return None;
        }
        let elem_size = self.vec_elem_size(&elem_ty, fctx);
        let value = self.own_operand(value, fctx);
        let value_ptr = self.value_to_i8_ptr(&value, fctx);
        let elem_ops = self.elem_ops_operand(&elem_ty);
        let vec_value = self.own_operand(vec_value, fctx);
        let (ptr_slot, len_slot, cap_slot) =
            self.vec_slots_from_value(&vec_value, args[0].span, fctx)?;
        let call = format!(
            "  call void @aic_rt_vec_insert(i8** {}, i64* {}, i64* {}, i64 {}, i64 {}, i8* {}, i8* {})",
            ptr_slot,
            len_slot,
            cap_slot,
            index.repr.clone().unwrap_or_else(|| "0".to_string()),
            elem_size,
            value_ptr,
            elem_ops
        );
        let slots = [&ptr_slot, &cap_slot];
        self.push_vec_change(call, slots, &elem_size, &elem_ops, fctx);
        self.load_vec_from_slots(&vec_value.ty, &ptr_slot, &len_slot, &cap_slot, span, fctx)
    }

    pub(super) fn gen_vec_remove_at_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 2 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "remove_at expects two arguments",
                self.file,
                span,
            ));
            return None;
        }
        let vec_value = self.gen_expr(&args[0], fctx)?;
        let index = self.gen_expr(&args[1], fctx)?;
        if index.ty != LType::Int {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                "remove_at expects Int index",
                self.file,
                args[1].span,
            ));
            return None;
        }
        let (elem_ty, _) = self.vec_element_info(&vec_value.ty, "remove_at", args[0].span)?;
        let elem_size = self.vec_elem_size(&elem_ty, fctx);
        let elem_ops = self.elem_ops_operand(&elem_ty);
        let vec_value = self.own_operand(vec_value, fctx);
        let (ptr_slot, len_slot, cap_slot) =
            self.vec_slots_from_value(&vec_value, args[0].span, fctx)?;
        let call = format!(
            "  call void @aic_rt_vec_remove_at(i8** {}, i64* {}, i64* {}, i64 {}, i64 {}, i8* {})",
            ptr_slot,
            len_slot,
            cap_slot,
            index.repr.clone().unwrap_or_else(|| "0".to_string()),
            elem_size,
            elem_ops
        );
        let slots = [&ptr_slot, &cap_slot];
        self.push_vec_change(call, slots, &elem_size, &elem_ops, fctx);
        self.load_vec_from_slots(&vec_value.ty, &ptr_slot, &len_slot, &cap_slot, span, fctx)
    }

    /// The index of the first item that equals the value, as an `i64`; -1 when
    /// there is none.
    fn gen_vec_search(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<String> {
        let [vec, wanted] = args else {
            let message = format!("{name} expects two arguments");
            self.diagnostics
                .push(Diagnostic::error("E5010", message, self.file, span));
            return None;
        };
        let vec_value = self.gen_expr(vec, fctx)?;
        let (elem_ty, elem_repr) = self.vec_element_info(&vec_value.ty, name, vec.span)?;
        let needle = self.gen_expr_with_expected(wanted, Some(&elem_ty), fctx)?;
        if needle.ty != elem_ty {
            let found = render_type(&needle.ty);
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("{name} value type mismatch: expected '{elem_repr}', found '{found}'"),
                self.file,
                wanted.span,
            ));
            return None;
        }
        let function = self.vec_index_fn(&vec_value.ty, &elem_ty);
        let index = self.new_temp();
        fctx.lines.push(format!(
            "  {index} = call i64 @{function}({} {}, {})",
            llvm_type(&vec_value.ty),
            vec_value.repr?,
            slot_operand(&needle, &elem_ty)
        ));
        Some(index)
    }

    pub(super) fn gen_vec_contains_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let index = self.gen_vec_search("contains", args, span, fctx)?;
        let found = self.new_temp();
        fctx.lines
            .push(format!("  {found} = icmp sge i64 {index}, 0"));
        Some(Value {
            ty: LType::Bool,
            repr: Some(found),
        })
    }

    pub(super) fn gen_vec_index_of_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let index = self.gen_vec_search("index_of", args, span, fctx)?;
        let option_ty = self.parse_type_repr("Option[Int]", span)?;
        let found = self.new_temp();
        fctx.lines
            .push(format!("  {found} = icmp sge i64 {index}, 0"));
        let index = Value {
            ty: LType::Int,
            repr: Some(index),
        };
        self.wrap_option_with_condition(&option_ty, index, &found, span, fctx)
    }

    pub(super) fn gen_vec_reverse_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "reverse expects one argument",
                self.file,
                span,
            ));
            return None;
        }
        let vec_value = self.gen_expr(&args[0], fctx)?;
        let (elem_ty, _) = self.vec_element_info(&vec_value.ty, "reverse", args[0].span)?;
        let elem_size = self.vec_elem_size(&elem_ty, fctx);
        let elem_ops = self.elem_ops_operand(&elem_ty);
        let vec_value = self.own_operand(vec_value, fctx);
        let (ptr_slot, len_slot, cap_slot) =
            self.vec_slots_from_value(&vec_value, args[0].span, fctx)?;
        let call = format!(
            "  call void @aic_rt_vec_reverse(i8** {}, i64* {}, i64* {}, i64 {}, i8* {})",
            ptr_slot, len_slot, cap_slot, elem_size, elem_ops
        );
        let slots = [&ptr_slot, &cap_slot];
        self.push_vec_change(call, slots, &elem_size, &elem_ops, fctx);
        self.load_vec_from_slots(&vec_value.ty, &ptr_slot, &len_slot, &cap_slot, span, fctx)
    }

    pub(super) fn gen_vec_slice_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 3 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "slice expects three arguments",
                self.file,
                span,
            ));
            return None;
        }
        let vec_value = self.gen_expr(&args[0], fctx)?;
        let start = self.gen_expr(&args[1], fctx)?;
        let end = self.gen_expr(&args[2], fctx)?;
        if start.ty != LType::Int || end.ty != LType::Int {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                "slice expects Int start/end",
                self.file,
                span,
            ));
            return None;
        }
        let (elem_ty, _) = self.vec_element_info(&vec_value.ty, "slice", args[0].span)?;
        let elem_size = self.vec_elem_size(&elem_ty, fctx);
        let (ptr, len, cap) = self.vec_ptr_len_cap_i8(&vec_value, args[0].span, fctx)?;
        let out_ptr_slot = self.new_temp();
        let out_len_slot = self.new_temp();
        let out_cap_slot = self.new_temp();
        fctx.lines.push(format!("  {} = alloca i8*", out_ptr_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_len_slot));
        fctx.lines.push(format!("  {} = alloca i64", out_cap_slot));
        let elem_ops = self.elem_ops_operand(&elem_ty);
        fctx.lines.push(format!(
            "  call void @aic_rt_vec_slice(i8* {}, i64 {}, i64 {}, i64 {}, i64 {}, i64 {}, i8** {}, i64* {}, i64* {}, i8* {})",
            ptr,
            len,
            cap,
            start.repr.clone().unwrap_or_else(|| "0".to_string()),
            end.repr.clone().unwrap_or_else(|| "0".to_string()),
            elem_size,
            out_ptr_slot,
            out_len_slot,
            out_cap_slot,
            elem_ops
        ));
        self.load_vec_from_slots(
            &vec_value.ty,
            &out_ptr_slot,
            &out_len_slot,
            &out_cap_slot,
            span,
            fctx,
        )
    }

    pub(super) fn gen_vec_append_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 2 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "append expects two arguments",
                self.file,
                span,
            ));
            return None;
        }
        let left = self.gen_expr(&args[0], fctx)?;
        let right = self.gen_expr(&args[1], fctx)?;
        let (elem_ty, _) = self.vec_element_info(&left.ty, "append", args[0].span)?;
        if left.ty != right.ty {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "append expects matching Vec types, found '{}' and '{}'",
                    render_type(&left.ty),
                    render_type(&right.ty)
                ),
                self.file,
                span,
            ));
            return None;
        }
        let elem_size = self.vec_elem_size(&elem_ty, fctx);
        let right = self.own_operand(right, fctx);
        let left = self.own_operand(left, fctx);
        let (right_ptr, right_len, right_cap) =
            self.vec_ptr_len_cap_i8(&right, args[1].span, fctx)?;
        let (ptr_slot, len_slot, cap_slot) =
            self.vec_slots_from_value(&left, args[0].span, fctx)?;
        let elem_ops = self.elem_ops_operand(&elem_ty);
        let call = format!(
            "  call void @aic_rt_vec_append(i8** {}, i64* {}, i64* {}, i64 {}, i8* {}, i64 {}, i64 {}, i8* {})",
            ptr_slot,
            len_slot,
            cap_slot,
            elem_size,
            right_ptr,
            right_len,
            right_cap,
            elem_ops
        );
        let slots = [&ptr_slot, &cap_slot];
        self.push_vec_change(call, slots, &elem_size, &elem_ops, fctx);
        self.load_vec_from_slots(&left.ty, &ptr_slot, &len_slot, &cap_slot, span, fctx)
    }

    pub(super) fn gen_vec_clear_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "clear expects one argument",
                self.file,
                span,
            ));
            return None;
        }
        let vec_value = self.gen_expr(&args[0], fctx)?;
        let (elem_ty, _) = self.vec_element_info(&vec_value.ty, "clear", args[0].span)?;
        let elem_size = self.vec_elem_size(&elem_ty, fctx);
        let elem_ops = self.elem_ops_operand(&elem_ty);
        let vec_value = self.own_operand(vec_value, fctx);
        let (ptr_slot, len_slot, cap_slot) =
            self.vec_slots_from_value(&vec_value, args[0].span, fctx)?;
        let call = format!(
            "  call void @aic_rt_vec_clear(i8** {}, i64* {}, i64* {}, i64 {}, i8* {})",
            ptr_slot, len_slot, cap_slot, elem_size, elem_ops
        );
        let slots = [&ptr_slot, &cap_slot];
        self.push_vec_change(call, slots, &elem_size, &elem_ops, fctx);
        self.load_vec_from_slots(&vec_value.ty, &ptr_slot, &len_slot, &cap_slot, span, fctx)
    }

    /// `reserve(v, n)`, and `try_reserve(v, n)`, which returns the status of the
    /// runtime with the vector: 0 when it has room.
    pub(super) fn gen_vec_reserve_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 2 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                format!("{name} expects two arguments"),
                self.file,
                span,
            ));
            return None;
        }
        let vec_value = self.gen_expr(&args[0], fctx)?;
        let additional = self.gen_expr(&args[1], fctx)?;
        if additional.ty != LType::Int {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("{name} expects Int additional"),
                self.file,
                args[1].span,
            ));
            return None;
        }
        let (elem_ty, elem_repr) = self.vec_element_info(&vec_value.ty, name, args[0].span)?;
        let elem_size = self.vec_elem_size(&elem_ty, fctx);
        let elem_ops = self.elem_ops_operand(&elem_ty);
        let vec_value = self.own_operand(vec_value, fctx);
        let (ptr_slot, len_slot, cap_slot) =
            self.vec_slots_from_value(&vec_value, args[0].span, fctx)?;
        let status = self.new_temp();
        let call = match name {
            "reserve" => "call void".to_string(),
            _ => format!("{status} = call i64"),
        };
        let call = format!(
            "  {call} @aic_rt_vec_{name}(i8** {ptr_slot}, i64* {len_slot}, i64* {cap_slot}, i64 {}, i64 {elem_size}, i8* {elem_ops})",
            additional.repr.as_deref().unwrap_or("0"),
        );
        let slots = [&ptr_slot, &cap_slot];
        // More room changes no length, but LLVM does not see it.
        let kept_len = self.new_temp();
        fctx.lines
            .push(format!("  {kept_len} = load i64, i64* {len_slot}"));
        self.push_vec_change(call, slots, &elem_size, &elem_ops, fctx);
        fctx.lines
            .push(format!("  store i64 {kept_len}, i64* {len_slot}"));
        let grown =
            self.load_vec_from_slots(&vec_value.ty, &ptr_slot, &len_slot, &cap_slot, span, fctx)?;
        if name == "reserve" {
            return Some(grown);
        }
        let result_ty = self.parse_type_repr(&format!("Tuple[Int, Vec[{elem_repr}]]"), span)?;
        let result_llvm = llvm_type(&result_ty);
        let [with_status, result] = [(); 2].map(|()| self.new_temp());
        fctx.lines.extend([
            format!("  {with_status} = insertvalue {result_llvm} undef, i64 {status}, 0"),
            format!(
                "  {result} = insertvalue {result_llvm} {with_status}, {} {}, 1",
                llvm_type(&grown.ty),
                coerce_repr(&grown, &grown.ty)
            ),
        ]);
        Some(Value {
            ty: result_ty,
            repr: Some(result),
        })
    }

    pub(super) fn gen_vec_shrink_to_fit_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if args.len() != 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5010",
                "shrink_to_fit expects one argument",
                self.file,
                span,
            ));
            return None;
        }
        let vec_value = self.gen_expr(&args[0], fctx)?;
        let (elem_ty, _) = self.vec_element_info(&vec_value.ty, "shrink_to_fit", args[0].span)?;
        let elem_size = self.vec_elem_size(&elem_ty, fctx);
        let elem_ops = self.elem_ops_operand(&elem_ty);
        let vec_value = self.own_operand(vec_value, fctx);
        let (ptr_slot, len_slot, cap_slot) =
            self.vec_slots_from_value(&vec_value, args[0].span, fctx)?;
        let call = format!(
            "  call void @aic_rt_vec_shrink_to_fit(i8** {}, i64* {}, i64* {}, i64 {}, i8* {})",
            ptr_slot, len_slot, cap_slot, elem_size, elem_ops
        );
        let slots = [&ptr_slot, &cap_slot];
        self.push_vec_change(call, slots, &elem_size, &elem_ops, fctx);
        self.load_vec_from_slots(&vec_value.ty, &ptr_slot, &len_slot, &cap_slot, span, fctx)
    }
}

/// The length of a list literal, from the arguments of its last step: `[a, b]` is
/// `vec.push(vec.vec_of(a), b)`, and each step has the span of the literal.
fn list_literal_len(args: &[ir::Expr], span: crate::span::Span) -> Option<usize> {
    let mut len = 1;
    let mut rest = args.first()?;
    while rest.span == span {
        let ir::ExprKind::Call { callee, args, .. } = &rest.kind else {
            return None;
        };
        if !crate::ownership::is_list_literal(rest, callee, args) {
            return None;
        }
        len += 1;
        rest = args.first()?;
    }
    (len > 1).then_some(len)
}
