use super::generator_borrow::BranchValue;
use super::generator_traits::bool_value;
use super::*;

/// A name in the pattern of an arm that owns its value once the guard of the arm
/// holds. Until then it borrows it, because the next arms can still look at the
/// value. The guard can have a `match` of its own, so only the code of the arm
/// keeps the list of these names.
pub(super) struct GuardedName {
    pub(super) node: ir::NodeId,
    pub(super) name: String,
    pub(super) local: Local,
}

impl<'a> Generator<'a> {
    pub(super) fn store_match_arm_value(
        &mut self,
        value: Value,
        arm_span: crate::span::Span,
        expected_hint: Option<&LType>,
        result_slot: &mut Option<String>,
        result_ty: &mut Option<LType>,
        branches: &mut BranchValue,
        fctx: &mut FnCtx,
    ) -> bool {
        if value.ty == LType::Unit {
            return true;
        }

        if result_slot.is_none() {
            let slot_ty = expected_hint
                .filter(|ty| **ty != LType::Unit)
                .cloned()
                .unwrap_or_else(|| value.ty.clone());
            let ptr = self.alloc_entry_slot(&slot_ty, fctx);
            *result_ty = Some(slot_ty);
            *result_slot = Some(ptr);
        }

        let (Some(slot), Some(expected_ty)) = (result_slot.as_ref(), result_ty.as_ref()) else {
            return false;
        };

        let Some(value) = self.coerce_value_to_expected(value, expected_ty, arm_span, fctx) else {
            return false;
        };
        if value.ty != *expected_ty {
            self.diagnostics.push(Diagnostic::error(
                "E5016",
                "match arms resolved to incompatible types",
                self.file,
                arm_span,
            ));
            return false;
        }

        let value = self.branch_value(value, branches, fctx);
        let repr = coerce_repr(&value, expected_ty);
        fctx.lines.push(format!(
            "  store {} {}, {}* {}",
            llvm_type(expected_ty),
            repr,
            llvm_type(expected_ty),
            slot
        ));
        if self.branches_own(branches, expected_ty) {
            self.note_owned_slot(expected_ty, slot, fctx);
        }
        true
    }

    /// Declares the name `node` of a pattern. It borrows its part of the matched
    /// value, or owns it until the arm's scope ends. With a guard, a name that
    /// owns its value gets it once the guard holds: the caller passes the
    /// result to `own_guarded_names` then. A binding that holds a handle is the
    /// part of the matched value itself.
    fn bind_pattern_value(
        &mut self,
        node: ir::NodeId,
        name: &str,
        value: Value,
        has_guard: bool,
        fctx: &mut FnCtx,
    ) -> Option<GuardedName> {
        if self.binds_in_place(&value.ty) {
            let ty = value.ty.clone();
            let slot = self.alloc_address_slot(&ty, fctx);
            self.store_address(value, &slot, fctx);
            self.bind_address(name, ty, slot, fctx);
            return None;
        }
        let can_borrow = self.last_uses.borrows().patterns.contains(&node);
        let borrows = self.borrows_value(can_borrow, &value.ty);
        if (borrows || has_guard) && self.type_is_counted_data(&value.ty) {
            let scope = fctx.drop_scopes.len() - 1;
            if let Some(local) = self.borrow_as_local(&value, scope, fctx) {
                let names = fctx.vars.last_mut().expect("scope");
                names.insert(name.to_string(), local.clone());
                let name = name.to_string();
                return (!borrows).then_some(GuardedName { node, name, local });
            }
        }
        let value = self.own_part(node, value, fctx);
        let llvm_ty = llvm_slot_type(&value.ty);
        let ptr = self.alloc_binding_slot(&value.ty, fctx);
        fctx.lines.push(format!(
            "  store {llvm_ty} {}, {llvm_ty}* {ptr}",
            slot_repr(&value, &value.ty)
        ));
        self.bind_owned_slot(name, value.ty, ptr, fctx);
        None
    }

    fn gen_match_guard_branch(
        &mut self,
        guard: &ir::Expr,
        pass_label: &str,
        fail_label: &str,
        fctx: &mut FnCtx,
    ) -> Option<()> {
        self.open_region(fctx);
        let guard_value = self.gen_expr(guard, fctx);
        let guard_value = self.close_region(guard_value, fctx)?;
        if guard_value.ty != LType::Bool {
            self.diagnostics.push(Diagnostic::error(
                "E5015",
                "match guard must be Bool in codegen",
                self.file,
                guard.span,
            ));
            return None;
        }

        let guard_repr = guard_value.repr.unwrap_or_else(|| "0".to_string());
        self.branch_on_guard(&guard_repr, pass_label, fail_label, fctx);
        Some(())
    }

    /// Hands the names of a pattern that own their value that value. The guard
    /// of the arm holds, so no other arm looks at it.
    pub(super) fn own_guarded_names(&mut self, names: Vec<GuardedName>, fctx: &mut FnCtx) {
        for GuardedName { node, name, local } in names {
            self.own_borrowed_name(node, &name, &local, fctx);
        }
    }

    /// Leaves the arm when its guard is false. The pattern bindings, which the
    /// innermost scope owns, are released on that path.
    pub(super) fn branch_on_guard(
        &mut self,
        guard: &str,
        pass_label: &str,
        fail_label: &str,
        fctx: &mut FnCtx,
    ) {
        let arm_scope = fctx.drop_scopes.len().saturating_sub(1);
        let scope = &fctx.drop_scopes[arm_scope];
        if scope.bindings.is_empty() && scope.temps.is_empty() {
            fctx.lines.push(format!(
                "  br i1 {guard}, label %{pass_label}, label %{fail_label}"
            ));
            return;
        }
        let release_label = self.new_label("match_guard_failed");
        fctx.lines.push(format!(
            "  br i1 {guard}, label %{pass_label}, label %{release_label}"
        ));
        fctx.lines.push(format!("{release_label}:"));
        fctx.current_label = release_label;
        self.emit_scope_drops_at(arm_scope, fctx);
        fctx.lines.push(format!("  br label %{fail_label}"));
    }

    fn bind_enum_match_pattern_for_variant(
        &mut self,
        arm: &ir::MatchArm,
        pattern: &ir::Pattern,
        scrutinee: &Value,
        layout: &EnumLayoutType,
        variant_idx: usize,
        fctx: &mut FnCtx,
    ) -> Option<Vec<GuardedName>> {
        let variant = &layout.variants[variant_idx];
        let has_guard = arm.guard.is_some();
        let mut guarded = None;
        match &pattern.kind {
            ir::PatternKind::Var(binding) => {
                let node = binding_node(&arm.pattern, binding, pattern.node);
                guarded =
                    self.bind_pattern_value(node, binding, scrutinee.clone(), has_guard, fctx);
            }
            ir::PatternKind::Variant { args, .. } => {
                if let (Some(payload_ty), Some(binding_pat)) = (&variant.payload, args.first()) {
                    match &binding_pat.kind {
                        ir::PatternKind::Var(name) => {
                            let payload = self.extract_part(
                                scrutinee,
                                variant_idx + 1,
                                payload_ty,
                                None,
                                fctx,
                            );
                            let node = binding_node(&arm.pattern, name, binding_pat.node);
                            guarded = self.bind_pattern_value(node, name, payload, has_guard, fctx);
                        }
                        ir::PatternKind::Wildcard => {}
                        _ => {
                            self.diagnostics.push(Diagnostic::error(
                                "E5017",
                                "enum payload pattern codegen supports var or wildcard payload",
                                self.file,
                                binding_pat.span,
                            ));
                            return None;
                        }
                    }
                }
            }
            _ => {}
        }

        Some(guarded.into_iter().collect())
    }

    /// The enum value with the number `tag`, which is one of a variant without a
    /// payload.
    pub(super) fn build_no_payload_enum_with_tag(
        &mut self,
        layout: &EnumLayoutType,
        tag: &str,
        fctx: &mut FnCtx,
    ) -> Value {
        let ty = LType::Enum(layout.clone());
        let llvm_ty = llvm_type(&ty);
        let mut acc = self.new_temp();
        fctx.lines.push(format!(
            "  {acc} = insertvalue {llvm_ty} undef, i32 {tag}, 0"
        ));
        for (idx, variant) in layout.variants.iter().enumerate() {
            let reg = self.new_temp();
            let none = match &variant.payload {
                Some(payload) => format!("{} zeroinitializer", llvm_slot_type(payload)),
                None => "i8 0".to_string(),
            };
            fctx.lines.push(format!(
                "  {reg} = insertvalue {llvm_ty} {acc}, {none}, {}",
                idx + 1
            ));
            acc = reg;
        }
        let value = Value {
            ty,
            repr: Some(acc),
        };
        self.set_drop_flag(value, fctx)
    }

    pub(super) fn gen_struct_init(
        &mut self,
        name: &str,
        fields: &[(String, ir::Expr, crate::span::Span)],
        expected_ty: Option<&LType>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if name == TUPLE_INTERNAL_NAME {
            return self.gen_tuple_init(fields, expected_ty, span, fctx);
        }
        let Some(template) = self.struct_templates.get(name).cloned() else {
            self.diagnostics.push(Diagnostic::error(
                "E5004",
                format!("unknown struct '{}' in codegen", name),
                self.file,
                span,
            ));
            return None;
        };
        let expected_layout = if let Some(LType::Struct(layout)) = expected_ty {
            if base_type_name(&layout.repr) == name {
                Some(layout.clone())
            } else {
                None
            }
        } else if template.generics.is_empty() {
            match self.parse_type_repr(name, span) {
                Some(LType::Struct(layout)) if base_type_name(&layout.repr) == name => Some(layout),
                _ => None,
            }
        } else {
            None
        };

        let mut provided = BTreeMap::new();
        for (field_name, field_expr, field_span) in fields {
            if provided.contains_key(field_name) {
                self.diagnostics.push(Diagnostic::error(
                    "E5004",
                    format!(
                        "duplicate field '{}.{}' in struct literal",
                        name, field_name
                    ),
                    self.file,
                    *field_span,
                ));
                continue;
            }
            let field_expected_from_layout = expected_layout.as_ref().and_then(|layout| {
                layout
                    .fields
                    .iter()
                    .find(|info| info.name == *field_name)
                    .map(|info| &info.ty)
            });
            let value =
                self.gen_expr_with_expected(field_expr, field_expected_from_layout, fctx)?;
            provided.insert(field_name.clone(), (value, *field_span));
        }

        let (ty, layout) = if let Some(layout) = expected_layout.clone() {
            (LType::Struct(layout.clone()), layout)
        } else {
            // Bind in the literal's field order, as the checker does: the
            // first field fixes `T`, and a later integer field of another
            // width widens into it below.
            let mut bindings = BTreeMap::new();
            for (field_name, _, _) in fields {
                let Some((_, expected_ty)) = template
                    .fields
                    .iter()
                    .find(|(template_field, _)| template_field == field_name)
                else {
                    continue;
                };
                let Some((value, _)) = provided.get(field_name) else {
                    continue;
                };
                let actual = render_type(&value.ty);
                infer_generic_bindings(expected_ty, &actual, &template.generics, &mut bindings);
            }

            let applied_args = template
                .generics
                .iter()
                .map(|g| {
                    // The checker refuses a value whose type matters and that
                    // nothing names, so here every type is right.
                    let ty = bindings.get(g).cloned();
                    ty.unwrap_or_else(|| crate::type_params::PLACEHOLDER_TYPE.to_string())
                })
                .collect::<Vec<_>>();
            let applied_repr = render_applied_type_from_parts(name, &applied_args);
            let ty = self.parse_type_repr(&applied_repr, span)?;
            let LType::Struct(layout) = ty.clone() else {
                self.diagnostics.push(Diagnostic::error(
                    "E5004",
                    format!("failed to lower struct layout for '{}'", applied_repr),
                    self.file,
                    span,
                ));
                return None;
            };
            (ty, layout)
        };

        let mut acc = "undef".to_string();
        for (idx, field) in layout.fields.iter().enumerate() {
            let provided_value = provided.get(&field.name).map(|(value, field_span)| {
                let value = self.widen_integer_field_value(value, &field.ty, *field_span, fctx);
                let value = self.trait_object_field_value(&value, &field.ty, *field_span, fctx);
                (self.own_operand(value, fctx), *field_span)
            });
            let rendered = if let Some((value, field_span)) = provided_value.as_ref() {
                if value.ty != field.ty {
                    self.diagnostics.push(Diagnostic::error(
                        "E5004",
                        format!(
                            "field '{}.{}' expects '{}', found '{}'",
                            name,
                            field.name,
                            render_type(&field.ty),
                            render_type(&value.ty)
                        ),
                        self.file,
                        *field_span,
                    ));
                    slot_default_value(&field.ty)
                } else {
                    slot_repr(value, &field.ty)
                }
            } else if let Some(default_expr) = template.field_defaults.get(&field.name) {
                if let Some(default_field_value) =
                    self.eval_struct_field_default(name, &field.name, default_expr, &field.ty, fctx)
                {
                    let default_field_value = self.own_value(default_field_value, fctx);
                    slot_repr(&default_field_value, &field.ty)
                } else {
                    slot_default_value(&field.ty)
                }
            } else {
                self.diagnostics.push(Diagnostic::error(
                    "E5004",
                    format!("missing field '{}.{}' in struct literal", name, field.name),
                    self.file,
                    span,
                ));
                slot_default_value(&field.ty)
            };
            let reg = self.new_temp();
            fctx.lines.push(format!(
                "  {} = insertvalue {} {}, {} {}, {}",
                reg,
                llvm_type(&ty),
                acc,
                llvm_slot_type(&field.ty),
                rendered,
                idx
            ));
            acc = reg;
        }

        let repr = if layout.fields.is_empty() {
            default_value(&ty)
        } else {
            acc
        };
        let value = Value {
            ty,
            repr: Some(repr),
        };
        Some(self.finished_struct(value, fctx))
    }

    /// The struct value `value`, whose fields are set. The scope owns it from here on.
    fn finished_struct(&mut self, value: Value, fctx: &mut FnCtx) -> Value {
        let value = self.literal_handle(value, fctx);
        let value = self.set_drop_flag(value, fctx);
        let value = self.filled_guard(value, fctx);
        self.temp_value(value, fctx)
    }

    /// A field or tuple element that is a trait object takes any value whose
    /// type implements the trait.
    fn trait_object_field_value(
        &mut self,
        value: &Value,
        field_ty: &LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Value {
        let is_object = matches!(field_ty, LType::DynTrait(_));
        let object = is_object
            .then(|| self.coerce_value_to_expected(value.clone(), field_ty, span, fctx))
            .flatten();
        object.unwrap_or_else(|| value.clone())
    }

    /// A struct field value converted to the field type when it is an
    /// integer that widens losslessly into it (the checker accepts
    /// `P { a: small }` for an `Int` field, and `[small, 300]` for a
    /// `Vec[Int]`). Any other value is returned
    /// unchanged, so a real mismatch is still reported. Tuple elements are
    /// type arguments and are never widened.
    pub(super) fn widen_integer_field_value(
        &mut self,
        value: &Value,
        field_ty: &LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Value {
        if value.ty == *field_ty || !integer_value_widens_losslessly(field_ty, &value.ty) {
            return value.clone();
        }
        self.coerce_value_to_expected(value.clone(), field_ty, span, fctx)
            .unwrap_or_else(|| value.clone())
    }

    /// The value at the end of a path of an `if` or `loop` as the type of the whole
    /// expression, when the paths give integers of different types, or values that
    /// become a `dyn` value.
    fn widen_path_value(
        &mut self,
        value: Value,
        expected_ty: Option<&LType>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Value {
        match expected_ty {
            Some(LType::DynTrait(name)) if !fctx.terminated && value.ty != LType::Unit => {
                let converted = self.coerce_value_to_dyn_trait(value.clone(), name, span, fctx);
                converted.unwrap_or(value)
            }
            Some(expected_ty) if !fctx.terminated => {
                self.widen_integer_field_value(&value, expected_ty, span, fctx)
            }
            _ => value,
        }
    }

    pub(super) fn gen_tuple_init(
        &mut self,
        fields: &[(String, ir::Expr, crate::span::Span)],
        expected_ty: Option<&LType>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let expected_layout = match expected_ty {
            Some(LType::Struct(layout)) if base_type_name(&layout.repr) == TUPLE_INTERNAL_NAME => {
                Some(layout.clone())
            }
            _ => None,
        };

        let mut provided: BTreeMap<usize, (Value, crate::span::Span)> = BTreeMap::new();
        for (field_name, field_expr, field_span) in fields {
            let Ok(index) = field_name.parse::<usize>() else {
                self.diagnostics.push(Diagnostic::error(
                    "E5004",
                    format!("tuple field '{}' is not a valid numeric index", field_name),
                    self.file,
                    *field_span,
                ));
                continue;
            };
            if provided.contains_key(&index) {
                self.diagnostics.push(Diagnostic::error(
                    "E5004",
                    format!("duplicate tuple element index '{}'", index),
                    self.file,
                    *field_span,
                ));
                continue;
            }
            let expected_field_ty = expected_layout
                .as_ref()
                .and_then(|layout| layout.fields.get(index).map(|field| &field.ty));
            let value = self.gen_expr_with_expected(field_expr, expected_field_ty, fctx)?;
            provided.insert(index, (value, *field_span));
        }

        let (ty, layout) = if let Some(layout) = expected_layout {
            (LType::Struct(layout.clone()), layout)
        } else {
            if provided.is_empty() {
                self.diagnostics.push(Diagnostic::error(
                    "E5004",
                    "tuple literal must contain at least one element",
                    self.file,
                    span,
                ));
                return None;
            }
            let max_index = provided.keys().copied().max().unwrap_or(0);
            let mut items = Vec::new();
            for index in 0..=max_index {
                let Some((value, _)) = provided.get(&index) else {
                    self.diagnostics.push(Diagnostic::error(
                        "E5004",
                        format!("tuple literal is missing element index '{}'", index),
                        self.file,
                        span,
                    ));
                    return None;
                };
                items.push(value.ty.clone());
            }
            let fields = items
                .iter()
                .enumerate()
                .map(|(idx, item)| StructFieldType {
                    name: idx.to_string(),
                    ty: item.clone(),
                })
                .collect::<Vec<_>>();
            let layout = StructLayoutType {
                drop_flag: false,
                repr: render_applied_type(TUPLE_INTERNAL_NAME, &items),
                fields,
            };
            (LType::Struct(layout.clone()), layout)
        };

        let mut acc = "undef".to_string();
        for (idx, field) in layout.fields.iter().enumerate() {
            let provided_value = provided.get(&idx).map(|(value, field_span)| {
                let value = self.trait_object_field_value(value, &field.ty, *field_span, fctx);
                (self.own_operand(value, fctx), *field_span)
            });
            let rendered = if let Some((value, field_span)) = provided_value.as_ref() {
                if value.ty != field.ty {
                    self.diagnostics.push(Diagnostic::error(
                        "E5004",
                        format!(
                            "tuple element .{} expects '{}', found '{}'",
                            idx,
                            render_type(&field.ty),
                            render_type(&value.ty)
                        ),
                        self.file,
                        *field_span,
                    ));
                    slot_default_value(&field.ty)
                } else {
                    slot_repr(value, &field.ty)
                }
            } else {
                self.diagnostics.push(Diagnostic::error(
                    "E5004",
                    format!("missing tuple element .{} in tuple literal", idx),
                    self.file,
                    span,
                ));
                slot_default_value(&field.ty)
            };
            let reg = self.new_temp();
            fctx.lines.push(format!(
                "  {} = insertvalue {} {}, {} {}, {}",
                reg,
                llvm_type(&ty),
                acc,
                llvm_slot_type(&field.ty),
                rendered,
                idx
            ));
            acc = reg;
        }

        let repr = if layout.fields.is_empty() {
            default_value(&ty)
        } else {
            acc
        };
        let value = Value {
            ty,
            repr: Some(repr),
        };
        let value = self.set_drop_flag(value, fctx);
        Some(self.temp_value(value, fctx))
    }

    pub(super) fn gen_field_access(
        &mut self,
        base: &ir::Expr,
        field: &str,
        node: ir::NodeId,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if field == REFERENCE_FIELD {
            return self.gen_dereference(node, base, fctx);
        }
        let value = self.gen_expr(base, fctx)?;
        if field == DEREF_FIELD {
            let value = self.store_temporary(value, fctx);
            let contents = self.open_box(&value, Some(node), span, fctx);
            if contents.is_none() {
                self.diagnostics.push(Diagnostic::error(
                    "E5005",
                    format!("`*` requires a `Box`, found '{}'", render_type(&value.ty)),
                    self.file,
                    span,
                ));
            }
            return contents;
        }
        let LType::Struct(layout) = value.ty.clone() else {
            self.diagnostics.push(Diagnostic::error(
                "E5005",
                format!(
                    "field access requires struct value, found '{}'",
                    render_type(&value.ty)
                ),
                self.file,
                span,
            ));
            return None;
        };
        let Some((index, field_layout)) = layout
            .fields
            .iter()
            .enumerate()
            .find(|(_, info)| info.name == field)
        else {
            self.diagnostics.push(Diagnostic::error(
                "E5005",
                format!("struct '{}' has no field '{}'", layout.repr, field),
                self.file,
                span,
            ));
            return None;
        };

        if field_layout.ty == LType::Unit {
            // A `()` field's slot always holds 0; the value has no register.
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }
        let value = if self.type_has_shared(&field_layout.ty) {
            self.store_temporary(value, fctx)
        } else {
            value
        };
        let part = self.extract_part(&value, index, &field_layout.ty, Some(node), fctx);
        if field == "cap" && generator_memory::is_vec_type(&value.ty) {
            // The high bits count the elements removed from the front.
            let capacity = self.new_temp();
            fctx.lines.push(format!(
                "  {capacity} = and i64 {}, {}",
                coerce_repr(&part, &LType::Int),
                generator_memory::VEC_CAPACITY_MASK
            ));
            return Some(Value {
                ty: LType::Int,
                repr: Some(capacity),
            });
        }
        Some(part)
    }

    pub(super) fn gen_variant_constructor(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        expected_ty: Option<&LType>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        if args.len() > 1 {
            // `V(a, b)` builds the tuple payload `V((a, b))` of a
            // multi-field variant.
            let tuple = ir::Expr {
                node: args[0].node,
                kind: ir::ExprKind::StructInit {
                    name: TUPLE_INTERNAL_NAME.to_string(),
                    fields: args
                        .iter()
                        .enumerate()
                        .map(|(idx, arg)| (idx.to_string(), arg.clone(), arg.span))
                        .collect(),
                },
                span,
            };
            return self.gen_variant_constructor(name, &[tuple], expected_ty, span, fctx);
        }
        // `Enum::Variant` names one enum's variant.
        let (enum_filter, name) = match name.rsplit_once("::") {
            Some((enum_name, variant)) if !enum_name.is_empty() => (Some(enum_name), variant),
            _ => (None, name),
        };
        let Some(mut candidates) = self.variant_ctors.get(name).cloned() else {
            return None;
        };
        if let Some(enum_name) = enum_filter {
            let enum_name = base_type_name(enum_name);
            candidates.retain(|candidate| candidate.enum_name == enum_name);
            if candidates.is_empty() {
                return None;
            }
        } else if let Some(owner) = match name {
            "Some" | "None" => Some("Option"),
            "Ok" | "Err" => Some("Result"),
            _ => None,
        } {
            // The checker takes these names for the types of the language, also
            // when an enum of the program has a variant of that name.
            candidates.retain(|candidate| candidate.enum_name == owner);
        }
        let expected_layout = if let Some(LType::Enum(layout)) = expected_ty {
            Some(layout.clone())
        } else {
            None
        };
        if let Some(LType::Enum(layout)) = expected_ty {
            let expected_enum = base_type_name(&layout.repr);
            candidates.retain(|candidate| candidate.enum_name == expected_enum);
        }
        if args.len() > 1 {
            self.diagnostics.push(Diagnostic::error(
                "E5009",
                format!("variant constructor '{}' takes at most one argument", name),
                self.file,
                span,
            ));
            return Some(None);
        }

        let payload_expected_ty = if args.len() == 1 {
            expected_layout.as_ref().and_then(|layout| {
                candidates.iter().find_map(|candidate| {
                    if base_type_name(&layout.repr) != candidate.enum_name {
                        return None;
                    }
                    layout
                        .variants
                        .get(candidate.variant_index)
                        .and_then(|variant| variant.payload.clone())
                })
            })
        } else {
            None
        };
        let payload_value = if args.len() == 1 {
            Some(self.gen_expr_with_expected(&args[0], payload_expected_ty.as_ref(), fctx)?)
        } else {
            None
        };

        let mut chosen: Option<(EnumLayoutType, usize)> = None;
        for candidate in candidates {
            if let Some(layout) = expected_layout.as_ref() {
                if base_type_name(&layout.repr) != candidate.enum_name {
                    continue;
                }
                let Some(variant) = layout.variants.get(candidate.variant_index) else {
                    continue;
                };
                let payload_arity = usize::from(variant.payload.is_some());
                if payload_arity != args.len() {
                    continue;
                }
                chosen = Some((layout.clone(), candidate.variant_index));
                break;
            }
            let Some(template) = self.enum_templates.get(&candidate.enum_name) else {
                continue;
            };
            let Some((_, payload_template)) = template.variants.get(candidate.variant_index) else {
                continue;
            };

            let payload_arity = usize::from(payload_template.is_some());
            if payload_arity != args.len() {
                continue;
            }

            let mut bindings = BTreeMap::new();
            if let (Some(raw_payload), Some(payload)) = (payload_template, payload_value.as_ref()) {
                if !infer_generic_bindings(
                    raw_payload,
                    &render_type(&payload.ty),
                    &template.generics,
                    &mut bindings,
                ) {
                    continue;
                }
            }
            let args = template
                .generics
                .iter()
                .map(|g| {
                    // The checker refuses a value whose type matters and that
                    // nothing names, so here every type is right.
                    let ty = bindings.get(g).cloned();
                    ty.unwrap_or_else(|| crate::type_params::PLACEHOLDER_TYPE.to_string())
                })
                .collect::<Vec<_>>();
            let repr = render_applied_type_from_parts(&candidate.enum_name, &args);
            let Some(LType::Enum(layout)) = self.parse_type_repr(&repr, span) else {
                continue;
            };
            chosen = Some((layout, candidate.variant_index));
            break;
        }

        let Some((layout, variant_index)) = chosen else {
            self.diagnostics.push(Diagnostic::error(
                "E5009",
                format!("no viable enum constructor overload for '{}'", name),
                self.file,
                span,
            ));
            return Some(None);
        };

        let ty = LType::Enum(layout.clone());
        let mut acc = self.new_temp();
        fctx.lines.push(format!(
            "  {} = insertvalue {} undef, i32 {}, 0",
            acc,
            llvm_type(&ty),
            variant_index
        ));

        for (idx, variant) in layout.variants.iter().enumerate() {
            let (slot_ty, slot_repr) = if let Some(payload_ty) = &variant.payload {
                if idx == variant_index {
                    if let Some(payload) = payload_value.as_ref() {
                        if let Some(payload) =
                            self.coerce_value_to_expected(payload.clone(), payload_ty, span, fctx)
                        {
                            let payload = self.own_value(payload, fctx);
                            if self.types_compatible_for_codegen(payload_ty, &payload.ty, span) {
                                (
                                    llvm_type(payload_ty),
                                    payload
                                        .repr
                                        .clone()
                                        .unwrap_or_else(|| default_value(payload_ty)),
                                )
                            } else {
                                self.diagnostics.push(Diagnostic::error(
                                    "E5009",
                                    format!(
                                        "variant '{}' payload expects '{}', found '{}'",
                                        name,
                                        render_type(payload_ty),
                                        render_type(&payload.ty)
                                    ),
                                    self.file,
                                    span,
                                ));
                                (llvm_type(payload_ty), default_value(payload_ty))
                            }
                        } else {
                            self.diagnostics.push(Diagnostic::error(
                                "E5009",
                                format!(
                                    "variant '{}' payload could not be coerced to '{}'",
                                    name,
                                    render_type(payload_ty)
                                ),
                                self.file,
                                span,
                            ));
                            (llvm_type(payload_ty), default_value(payload_ty))
                        }
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "E5009",
                            format!("variant '{}' expects a payload argument", name),
                            self.file,
                            span,
                        ));
                        (llvm_type(payload_ty), default_value(payload_ty))
                    }
                } else {
                    (llvm_type(payload_ty), default_value(payload_ty))
                }
            } else {
                ("i8".to_string(), "0".to_string())
            };
            // A `()` payload (`Ok(())` in `Result[(), E]`) has an `i8` slot,
            // as in `build_enum_variant`; `llvm_type(())` is `void`.
            let (slot_ty, slot_repr) = match &variant.payload {
                Some(LType::Unit) => ("i8".to_string(), "0".to_string()),
                _ => (slot_ty, slot_repr),
            };

            let reg = self.new_temp();
            fctx.lines.push(format!(
                "  {} = insertvalue {} {}, {} {}, {}",
                reg,
                llvm_type(&ty),
                acc,
                slot_ty,
                slot_repr,
                idx + 1
            ));
            acc = reg;
        }

        let value = Value {
            ty,
            repr: Some(acc),
        };
        let value = self.set_drop_flag(value, fctx);
        Some(Some(self.temp_value(value, fctx)))
    }

    pub(super) fn gen_try(
        &mut self,
        inner_expr: &ir::Expr,
        node: ir::NodeId,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let result = self.gen_expr(inner_expr, fctx)?;
        let result = self.store_temporary(result, fctx);
        let LType::Enum(result_layout) = result.ty.clone() else {
            self.diagnostics.push(Diagnostic::error(
                "E5021",
                format!(
                    "`?` expects Result[T, E] in codegen, found '{}'",
                    render_type(&result.ty)
                ),
                self.file,
                span,
            ));
            return None;
        };
        if base_type_name(&result_layout.repr) == "Option" {
            return self.gen_option_try(result, &result_layout, node, span, fctx);
        }
        if base_type_name(&result_layout.repr) != "Result" {
            self.diagnostics.push(Diagnostic::error(
                "E5021",
                format!(
                    "`?` expects Result[T, E] in codegen, found '{}'",
                    result_layout.repr
                ),
                self.file,
                span,
            ));
            return None;
        }
        let Some(ok_idx) = result_layout.variants.iter().position(|v| v.name == "Ok") else {
            self.diagnostics.push(Diagnostic::error(
                "E5021",
                "Result layout missing Ok variant for `?`",
                self.file,
                span,
            ));
            return None;
        };
        let Some(err_idx) = result_layout.variants.iter().position(|v| v.name == "Err") else {
            self.diagnostics.push(Diagnostic::error(
                "E5021",
                "Result layout missing Err variant for `?`",
                self.file,
                span,
            ));
            return None;
        };
        let Some(ok_payload_ty) = result_layout.variants[ok_idx].payload.clone() else {
            self.diagnostics.push(Diagnostic::error(
                "E5021",
                "Result Ok variant must carry a payload for `?`",
                self.file,
                span,
            ));
            return None;
        };
        let Some(err_payload_ty) = result_layout.variants[err_idx].payload.clone() else {
            self.diagnostics.push(Diagnostic::error(
                "E5021",
                "Result Err variant must carry a payload for `?`",
                self.file,
                span,
            ));
            return None;
        };

        let LType::Enum(fn_ret_layout) = fctx.ret_ty.clone() else {
            self.diagnostics.push(Diagnostic::error(
                "E5022",
                format!(
                    "`?` requires Result return type in enclosing function, found '{}'",
                    render_type(&fctx.ret_ty)
                ),
                self.file,
                span,
            ));
            return None;
        };
        if base_type_name(&fn_ret_layout.repr) != "Result" {
            self.diagnostics.push(Diagnostic::error(
                "E5022",
                format!(
                    "`?` requires Result return type in enclosing function, found '{}'",
                    fn_ret_layout.repr
                ),
                self.file,
                span,
            ));
            return None;
        }
        let Some(fn_err_idx) = fn_ret_layout.variants.iter().position(|v| v.name == "Err") else {
            self.diagnostics.push(Diagnostic::error(
                "E5022",
                "enclosing Result return type missing Err variant for `?`",
                self.file,
                span,
            ));
            return None;
        };
        let Some(fn_err_payload_ty) = fn_ret_layout.variants[fn_err_idx].payload.clone() else {
            self.diagnostics.push(Diagnostic::error(
                "E5022",
                "enclosing Result Err variant must carry a payload for `?`",
                self.file,
                span,
            ));
            return None;
        };
        if err_payload_ty != fn_err_payload_ty {
            self.diagnostics.push(Diagnostic::error(
                "E5022",
                format!(
                    "`?` error type mismatch in codegen: expression has '{}', function expects '{}'",
                    render_type(&err_payload_ty),
                    render_type(&fn_err_payload_ty)
                ),
                self.file,
                span,
            ));
            return None;
        }

        let result_repr = result
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&result.ty));
        let tag = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, 0",
            tag,
            llvm_type(&result.ty),
            result_repr.as_str()
        ));
        let is_ok = self.new_temp();
        fctx.lines
            .push(format!("  {} = icmp eq i32 {}, {}", is_ok, tag, ok_idx));
        let ok_label = self.new_label("try_ok");
        let err_label = self.new_label("try_err");
        fctx.lines.push(format!(
            "  br i1 {}, label %{}, label %{}",
            is_ok, ok_label, err_label
        ));

        fctx.lines.push(format!("{}:", err_label));
        let err_value = self.extract_part(&result, err_idx + 1, &err_payload_ty, None, fctx);
        let err_value = self.own_value(err_value, fctx);
        let ret_enum = self.build_enum_variant_value(
            &fn_ret_layout,
            fn_err_idx,
            Some(&err_value),
            span,
            fctx,
        )?;
        self.emit_early_return(ret_enum, span, fctx);

        fctx.lines.push(format!("{}:", ok_label));
        fctx.current_label = ok_label;
        if ok_payload_ty == LType::Unit {
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }

        Some(self.extract_part(&result, ok_idx + 1, &ok_payload_ty, Some(node), fctx))
    }

    /// The return of `?`. The code after it runs on the other path, so the
    /// scopes stay as they are.
    fn emit_early_return(&mut self, repr: String, span: crate::span::Span, fctx: &mut FnCtx) {
        let value = Value {
            ty: fctx.ret_ty.clone(),
            repr: Some(repr),
        };
        self.emit_return_value(value, span, fctx);
        fctx.terminated = false;
    }

    /// `option?`: the `Some` payload, or an early `return None` from the
    /// enclosing function, which returns an `Option`.
    fn gen_option_try(
        &mut self,
        option: Value,
        option_layout: &EnumLayoutType,
        node: ir::NodeId,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let variant_index = |layout: &EnumLayoutType, name: &str| {
            layout
                .variants
                .iter()
                .position(|variant| variant.name == name)
        };
        let (Some(some_idx), Some(_)) = (
            variant_index(option_layout, "Some"),
            variant_index(option_layout, "None"),
        ) else {
            self.diagnostics.push(Diagnostic::error(
                "E5021",
                "Option layout missing Some/None variants for `?`",
                self.file,
                span,
            ));
            return None;
        };
        let Some(some_payload_ty) = option_layout.variants[some_idx].payload.clone() else {
            self.diagnostics.push(Diagnostic::error(
                "E5021",
                "Option Some variant must carry a payload for `?`",
                self.file,
                span,
            ));
            return None;
        };
        let fn_ret_layout = match fctx.ret_ty.clone() {
            LType::Enum(layout) if base_type_name(&layout.repr) == "Option" => layout,
            other => {
                self.diagnostics.push(Diagnostic::error(
                    "E5022",
                    format!(
                        "`?` on Option requires an Option return type in the enclosing function, found '{}'",
                        render_type(&other)
                    ),
                    self.file,
                    span,
                ));
                return None;
            }
        };
        let Some(fn_none_idx) = variant_index(&fn_ret_layout, "None") else {
            self.diagnostics.push(Diagnostic::error(
                "E5022",
                "enclosing Option return type missing None variant for `?`",
                self.file,
                span,
            ));
            return None;
        };

        let option_repr = option
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&option.ty));
        let tag = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, 0",
            tag,
            llvm_type(&option.ty),
            option_repr
        ));
        let is_some = self.new_temp();
        fctx.lines
            .push(format!("  {is_some} = icmp eq i32 {tag}, {some_idx}"));
        let some_label = self.new_label("try_some");
        let none_label = self.new_label("try_none");
        fctx.lines.push(format!(
            "  br i1 {is_some}, label %{some_label}, label %{none_label}"
        ));

        fctx.lines.push(format!("{none_label}:"));
        let ret_none =
            self.build_enum_variant_value(&fn_ret_layout, fn_none_idx, None, span, fctx)?;
        self.emit_early_return(ret_none, span, fctx);

        fctx.lines.push(format!("{some_label}:"));
        fctx.current_label = some_label;
        if some_payload_ty == LType::Unit {
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }
        Some(self.extract_part(&option, some_idx + 1, &some_payload_ty, Some(node), fctx))
    }

    pub(super) fn build_enum_variant_value(
        &mut self,
        layout: &EnumLayoutType,
        variant_index: usize,
        payload: Option<&Value>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<String> {
        let ty = LType::Enum(layout.clone());
        let mut acc = self.new_temp();
        fctx.lines.push(format!(
            "  {} = insertvalue {} undef, i32 {}, 0",
            acc,
            llvm_type(&ty),
            variant_index
        ));

        for (idx, variant) in layout.variants.iter().enumerate() {
            let (slot_ty, slot_repr) = if let Some(payload_ty) = &variant.payload {
                let slot_ty_for_payload = if *payload_ty == LType::Unit {
                    "i8".to_string()
                } else {
                    llvm_type(payload_ty)
                };
                let slot_default_for_payload = if *payload_ty == LType::Unit {
                    "0".to_string()
                } else {
                    default_value(payload_ty)
                };
                if idx == variant_index {
                    if let Some(value) = payload {
                        if value.ty == *payload_ty {
                            let slot_repr = if *payload_ty == LType::Unit {
                                "0".to_string()
                            } else {
                                value
                                    .repr
                                    .clone()
                                    .unwrap_or_else(|| default_value(payload_ty))
                            };
                            (slot_ty_for_payload, slot_repr)
                        } else {
                            self.diagnostics.push(Diagnostic::error(
                                "E5022",
                                format!(
                                    "variant '{}' payload expects '{}', found '{}'",
                                    variant.name,
                                    render_type(payload_ty),
                                    render_type(&value.ty)
                                ),
                                self.file,
                                span,
                            ));
                            return None;
                        }
                    } else {
                        self.diagnostics.push(Diagnostic::error(
                            "E5022",
                            format!(
                                "variant '{}' requires payload in `?` lowering",
                                variant.name
                            ),
                            self.file,
                            span,
                        ));
                        return None;
                    }
                } else {
                    (slot_ty_for_payload, slot_default_for_payload)
                }
            } else {
                ("i8".to_string(), "0".to_string())
            };

            let reg = self.new_temp();
            fctx.lines.push(format!(
                "  {} = insertvalue {} {}, {} {}, {}",
                reg,
                llvm_type(&ty),
                acc,
                slot_ty,
                slot_repr,
                idx + 1
            ));
            acc = reg;
        }
        let value = Value {
            ty,
            repr: Some(acc),
        };
        self.set_drop_flag(value, fctx).repr
    }

    pub(super) fn gen_while(
        &mut self,
        cond_expr: &ir::Expr,
        body: &ir::Block,
        source_label: Option<&str>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let cond_label = self.new_label("while_cond");
        let body_label = self.new_label("while_body");
        let exit_label = self.new_label("while_exit");

        let saved_scope = fctx.vars.clone();
        let saved_drop_scopes = fctx.drop_scopes.clone();
        let saved_terminated = fctx.terminated;

        // A later round finds what the body assigned.
        fctx.mem.empty_slots.clear();
        fctx.lines.push(format!("  br label %{}", cond_label));
        fctx.loop_stack.push(LoopFrame {
            source_label: source_label.map(str::to_string),
            break_label: exit_label.clone(),
            continue_label: cond_label.clone(),
            expected_ty: None,
            result_ty: None,
            result_slot: None,
            scope_depth: saved_drop_scopes.len(),
            broken: false,
        });

        fctx.vars = saved_scope.clone();
        fctx.drop_scopes = saved_drop_scopes.clone();
        fctx.terminated = false;
        fctx.lines.push(format!("{}:", cond_label));
        fctx.current_label = cond_label.clone();
        self.open_region(fctx);
        let cond = self.gen_expr(cond_expr, fctx);
        let cond = self.close_region(cond, fctx)?;
        if cond.ty != LType::Bool {
            self.diagnostics.push(Diagnostic::error(
                "E5015",
                "while condition must be Bool in codegen",
                self.file,
                cond_expr.span,
            ));
            return None;
        }
        if !fctx.terminated {
            let cond_repr = cond.repr.unwrap_or_else(|| "0".to_string());
            fctx.lines.push(format!(
                "  br i1 {}, label %{}, label %{}",
                cond_repr, body_label, exit_label
            ));
        }

        fctx.vars = saved_scope.clone();
        fctx.drop_scopes = saved_drop_scopes.clone();
        fctx.terminated = false;
        fctx.lines.push(format!("{}:", body_label));
        fctx.current_label = body_label.clone();
        self.open_region(fctx);
        self.gen_block(body, fctx);
        self.close_region(None, fctx);
        if !fctx.terminated {
            fctx.lines.push(format!("  br label %{}", cond_label));
        }

        let frame = fctx.loop_stack.pop().expect("loop frame");
        fctx.vars = saved_scope;
        fctx.drop_scopes = saved_drop_scopes;
        fctx.terminated = saved_terminated;
        fctx.lines.push(format!("{}:", exit_label));
        fctx.current_label = exit_label;

        if let (Some(slot), Some(result_ty)) = (frame.result_slot, frame.result_ty) {
            self.note_disowned(&slot, fctx);
            let reg = self.new_temp();
            fctx.lines.push(format!(
                "  {} = load {}, {}* {}",
                reg,
                llvm_type(&result_ty),
                llvm_type(&result_ty),
                slot
            ));
            let value = Value {
                ty: result_ty,
                repr: Some(reg),
            };
            Some(self.temp_value(value, fctx))
        } else {
            Some(Value {
                ty: LType::Unit,
                repr: None,
            })
        }
    }

    pub(super) fn gen_loop(
        &mut self,
        body: &ir::Block,
        source_label: Option<&str>,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let body_label = self.new_label("loop_body");
        let exit_label = self.new_label("loop_exit");

        let saved_scope = fctx.vars.clone();
        let saved_drop_scopes = fctx.drop_scopes.clone();
        let saved_terminated = fctx.terminated;

        // A later round finds what the body assigned.
        fctx.mem.empty_slots.clear();
        fctx.lines.push(format!("  br label %{}", body_label));
        fctx.loop_stack.push(LoopFrame {
            source_label: source_label.map(str::to_string),
            break_label: exit_label.clone(),
            continue_label: body_label.clone(),
            expected_ty: expected_ty.cloned(),
            result_ty: None,
            result_slot: None,
            scope_depth: saved_drop_scopes.len(),
            broken: false,
        });

        fctx.vars = saved_scope.clone();
        fctx.drop_scopes = saved_drop_scopes.clone();
        fctx.terminated = false;
        fctx.lines.push(format!("{}:", body_label));
        fctx.current_label = body_label.clone();
        self.open_region(fctx);
        self.gen_block(body, fctx);
        self.close_region(None, fctx);
        if !fctx.terminated {
            fctx.lines.push(format!("  br label %{}", body_label));
        }

        let frame = fctx.loop_stack.pop().expect("loop frame");
        fctx.vars = saved_scope;
        fctx.drop_scopes = saved_drop_scopes;
        fctx.terminated = saved_terminated;
        fctx.lines.push(format!("{}:", exit_label));
        fctx.current_label = exit_label;

        if !frame.broken {
            // No `break` targets this loop: the exit block is unreachable and
            // the loop only leaves through `return` or a panic.
            fctx.lines.push("  unreachable".to_string());
            fctx.terminated = true;
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }

        if let (Some(slot), Some(result_ty)) = (frame.result_slot, frame.result_ty) {
            self.note_disowned(&slot, fctx);
            let reg = self.new_temp();
            fctx.lines.push(format!(
                "  {} = load {}, {}* {}",
                reg,
                llvm_type(&result_ty),
                llvm_type(&result_ty),
                slot
            ));
            let value = Value {
                ty: result_ty,
                repr: Some(reg),
            };
            Some(self.temp_value(value, fctx))
        } else {
            Some(Value {
                ty: LType::Unit,
                repr: None,
            })
        }
    }

    /// The frame a `break`/`continue` targets: the innermost loop, or the
    /// enclosing loop with `source_label`.
    fn loop_frame_index(fctx: &FnCtx, source_label: Option<&str>) -> Option<usize> {
        match source_label {
            None => fctx.loop_stack.len().checked_sub(1),
            Some(label) => fctx
                .loop_stack
                .iter()
                .rposition(|frame| frame.source_label.as_deref() == Some(label)),
        }
    }

    pub(super) fn gen_break(
        &mut self,
        break_expr: Option<&ir::Expr>,
        source_label: Option<&str>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let Some(loop_index) = Self::loop_frame_index(fctx, source_label) else {
            self.diagnostics.push(Diagnostic::error(
                "E5025",
                "`break` used outside of a loop during codegen",
                self.file,
                span,
            ));
            return None;
        };
        fctx.loop_stack[loop_index].broken = true;
        if let Some(break_expr) = break_expr {
            let expected_ty = fctx.loop_stack[loop_index].expected_ty.clone();
            let value = self.gen_expr_with_expected(break_expr, expected_ty.as_ref(), fctx)?;
            let value = self.widen_path_value(value, expected_ty.as_ref(), break_expr.span, fctx);
            // `break ()` needs no result slot: the loop's value is `()`.
            if value.ty != LType::Unit && fctx.loop_stack[loop_index].result_slot.is_none() {
                let ptr = self.alloc_entry_slot(&value.ty, fctx);
                fctx.loop_stack[loop_index].result_ty = Some(value.ty.clone());
                fctx.loop_stack[loop_index].result_slot = Some(ptr);
            }

            let expected_ty = fctx.loop_stack[loop_index]
                .result_ty
                .clone()
                .unwrap_or(LType::Unit);
            if value.ty != expected_ty {
                self.diagnostics.push(Diagnostic::error(
                    "E5007",
                    format!(
                        "loop break type mismatch in codegen: expected '{}', found '{}'",
                        render_type(&expected_ty),
                        render_type(&value.ty)
                    ),
                    self.file,
                    span,
                ));
            }
            if let Some(slot) = fctx.loop_stack[loop_index].result_slot.clone() {
                let value = self.own_value(value, fctx);
                let repr = coerce_repr(&value, &expected_ty);
                fctx.lines.push(format!(
                    "  store {} {}, {}* {}",
                    llvm_type(&expected_ty),
                    repr,
                    llvm_type(&expected_ty),
                    slot
                ));
                self.note_owned_slot(&expected_ty, &slot, fctx);
            }
        } else if let (Some(slot), Some(expected_ty)) = (
            fctx.loop_stack[loop_index].result_slot.clone(),
            fctx.loop_stack[loop_index].result_ty.clone(),
        ) {
            let repr = default_value(&expected_ty);
            fctx.lines.push(format!(
                "  store {} {}, {}* {}",
                llvm_type(&expected_ty),
                repr,
                llvm_type(&expected_ty),
                slot
            ));
        }

        let scope_depth = fctx.loop_stack[loop_index].scope_depth;
        self.emit_scope_drops_to_depth(scope_depth, fctx);
        let break_label = fctx.loop_stack[loop_index].break_label.clone();
        fctx.lines.push(format!("  br label %{}", break_label));
        fctx.terminated = true;
        Some(Value {
            ty: LType::Unit,
            repr: None,
        })
    }

    pub(super) fn gen_continue(
        &mut self,
        source_label: Option<&str>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let Some((scope_depth, continue_label)) = Self::loop_frame_index(fctx, source_label)
            .map(|index| &fctx.loop_stack[index])
            .map(|frame| (frame.scope_depth, frame.continue_label.clone()))
        else {
            self.diagnostics.push(Diagnostic::error(
                "E5026",
                "`continue` used outside of a loop during codegen",
                self.file,
                span,
            ));
            return None;
        };
        self.emit_scope_drops_to_depth(scope_depth, fctx);
        fctx.lines.push(format!("  br label %{}", continue_label));
        fctx.terminated = true;
        Some(Value {
            ty: LType::Unit,
            repr: None,
        })
    }

    pub(super) fn gen_if(
        &mut self,
        node: ir::NodeId,
        cond_expr: &ir::Expr,
        then_block: &ir::Block,
        else_block: &ir::Block,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let is_tail = std::mem::take(&mut fctx.tail_return_mode);
        let cond = self.gen_expr(cond_expr, fctx)?;
        fctx.tail_return_mode = is_tail;
        if cond.ty != LType::Bool {
            self.diagnostics.push(Diagnostic::error(
                "E5015",
                "if condition must be Bool in codegen",
                self.file,
                cond_expr.span,
            ));
            return None;
        }

        let then_label = self.new_label("if_then");
        let else_label = self.new_label("if_else");
        let cont_label = self.new_label("if_cont");

        let mut result_ty: Option<LType> = None;
        let mut result_slot: Option<String> = None;
        let mut branches = self.open_branches(node, fctx);

        let cond_repr = cond.repr.unwrap_or_else(|| "0".to_string());
        fctx.lines.push(format!(
            "  br i1 {}, label %{}, label %{}",
            cond_repr, then_label, else_label
        ));

        // Then branch
        let saved_scope = fctx.vars.clone();
        let saved_drop_scopes = fctx.drop_scopes.clone();
        let saved_terminated = fctx.terminated;
        fctx.terminated = false;
        fctx.lines.push(format!("{}:", then_label));
        fctx.current_label = then_label.clone();
        self.open_region(fctx);
        fctx.tail_return_mode = branches.is_tail;
        let then_value = self.gen_block_with_expected_tail(then_block, expected_ty, fctx);
        fctx.tail_return_mode = false;
        let then_value = then_value.map(|value| {
            let value = self.widen_path_value(value, expected_ty, then_block.span, fctx);
            self.branch_value(value, &mut branches, fctx)
        });
        let in_flight = then_value.as_ref();
        let in_flight = in_flight.filter(|value| self.branches_own(&branches, &value.ty));
        self.close_region_around(in_flight, fctx);
        let then_terminated = fctx.terminated;
        if !then_terminated {
            if let Some(value) = then_value {
                if value.ty != LType::Unit {
                    if result_slot.is_none() {
                        let ptr = self.alloc_entry_slot(&value.ty, fctx);
                        result_ty = Some(value.ty.clone());
                        result_slot = Some(ptr);
                    }
                    if let (Some(slot), Some(expected_ty)) =
                        (result_slot.as_ref(), result_ty.as_ref())
                    {
                        if value.ty != *expected_ty {
                            self.diagnostics.push(Diagnostic::error(
                                "E5007",
                                "if expression branches resolved to incompatible types",
                                self.file,
                                then_block.span,
                            ));
                        }
                        let repr = coerce_repr(&value, expected_ty);
                        fctx.lines.push(format!(
                            "  store {} {}, {}* {}",
                            llvm_type(expected_ty),
                            repr,
                            llvm_type(expected_ty),
                            slot
                        ));
                    }
                }
            }
            fctx.lines.push(format!("  br label %{}", cont_label));
        }

        // Else branch
        fctx.vars = saved_scope.clone();
        fctx.drop_scopes = saved_drop_scopes.clone();
        fctx.terminated = false;
        fctx.lines.push(format!("{}:", else_label));
        fctx.current_label = else_label.clone();
        self.open_region(fctx);
        fctx.tail_return_mode = branches.is_tail;
        let else_value = self.gen_block_with_expected_tail(else_block, expected_ty, fctx);
        fctx.tail_return_mode = false;
        let else_value = else_value.map(|value| {
            let value = self.widen_path_value(value, expected_ty, else_block.span, fctx);
            self.branch_value(value, &mut branches, fctx)
        });
        let in_flight = else_value.as_ref();
        let in_flight = in_flight.filter(|value| self.branches_own(&branches, &value.ty));
        self.close_region_around(in_flight, fctx);
        let else_terminated = fctx.terminated;
        if !else_terminated {
            if let Some(value) = else_value {
                if value.ty != LType::Unit {
                    if result_slot.is_none() {
                        let ptr = self.alloc_entry_slot(&value.ty, fctx);
                        result_ty = Some(value.ty.clone());
                        result_slot = Some(ptr);
                    }
                    if let (Some(slot), Some(expected_ty)) =
                        (result_slot.as_ref(), result_ty.as_ref())
                    {
                        if value.ty != *expected_ty {
                            self.diagnostics.push(Diagnostic::error(
                                "E5007",
                                "if expression branches resolved to incompatible types",
                                self.file,
                                else_block.span,
                            ));
                        }
                        let repr = coerce_repr(&value, expected_ty);
                        fctx.lines.push(format!(
                            "  store {} {}, {}* {}",
                            llvm_type(expected_ty),
                            repr,
                            llvm_type(expected_ty),
                            slot
                        ));
                    }
                }
            }
            fctx.lines.push(format!("  br label %{}", cont_label));
        }

        fctx.vars = saved_scope;
        fctx.drop_scopes = saved_drop_scopes;
        fctx.terminated = saved_terminated;

        if then_terminated && else_terminated {
            // Both branches end control-flow (for example, `return` in each arm).
            // Propagate termination so enclosing blocks do not attempt to synthesize
            // a fallback tail value after this expression.
            fctx.terminated = true;
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }

        fctx.lines.push(format!("{}:", cont_label));
        fctx.current_label = cont_label;

        if let (Some(slot), Some(result_ty)) = (result_slot, result_ty) {
            let reg = self.new_temp();
            fctx.lines.push(format!(
                "  {} = load {}, {}* {}",
                reg,
                llvm_type(&result_ty),
                llvm_type(&result_ty),
                slot
            ));
            let value = Value {
                ty: result_ty,
                repr: Some(reg),
            };
            Some(self.close_branches(value, branches, fctx))
        } else {
            Some(Value {
                ty: LType::Unit,
                repr: None,
            })
        }
    }

    /// `lhs && rhs` and `lhs || rhs`. The right operand runs only when the left
    /// one does not decide the result, so it has a scope of its own, like a
    /// branch of an `if`: what it makes ends there.
    pub(super) fn gen_logical(
        &mut self,
        op: BinOp,
        lhs: &ir::Expr,
        rhs: &ir::Expr,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        // The right operand decides the whole value when it runs, so a call there
        // can be a tail call.
        let is_tail = std::mem::take(&mut fctx.tail_return_mode);
        let left = self.gen_expr(lhs, fctx)?;
        if fctx.terminated {
            return Some(bool_value("false".to_string()));
        }
        let left = self.logical_operand(left, lhs)?;
        let slot = self.alloc_entry_slot(&LType::Bool, fctx);
        let [right_label, end_label] = ["logic_right", "logic_end"].map(|it| self.new_label(it));
        // The left operand decides the result when it is equal to `decides`.
        let (decides, targets) = if op == BinOp::And {
            ("false", [&right_label, &end_label])
        } else {
            ("true", [&end_label, &right_label])
        };
        fctx.lines.extend([
            format!("  store i1 {decides}, i1* {slot}"),
            format!(
                "  br i1 {left}, label %{}, label %{}",
                targets[0], targets[1]
            ),
            format!("{right_label}:"),
        ]);

        let saved_scope = fctx.vars.clone();
        let saved_drop_scopes = fctx.drop_scopes.clone();
        fctx.current_label = right_label;
        self.open_region(fctx);
        fctx.tail_return_mode = is_tail;
        let right = match self.try_emit_musttail_tail_expr_return(rhs, fctx) {
            true => None,
            false => self.gen_expr(rhs, fctx),
        };
        fctx.tail_return_mode = false;
        let right = self.close_region(right, fctx);
        if !fctx.terminated {
            let right = self.logical_operand(right?, rhs)?;
            fctx.lines.extend([
                format!("  store i1 {right}, i1* {slot}"),
                format!("  br label %{end_label}"),
            ]);
        }
        fctx.vars = saved_scope;
        fctx.drop_scopes = saved_drop_scopes;
        fctx.terminated = false;

        let result = self.new_temp();
        fctx.lines.extend([
            format!("{end_label}:"),
            format!("  {result} = load i1, i1* {slot}"),
        ]);
        fctx.current_label = end_label;
        Some(bool_value(result))
    }

    fn logical_operand(&mut self, value: Value, expr: &ir::Expr) -> Option<String> {
        if value.ty != LType::Bool {
            self.diagnostics.push(Diagnostic::error(
                "E5006",
                "logical codegen only supports Bool",
                self.file,
                expr.span,
            ));
            return None;
        }
        Some(value.repr.unwrap_or_else(|| "false".to_string()))
    }

    /// The value a `match` looks at. The arms bind the parts that hold handles
    /// in place, so such a value needs storage that can be moved out of.
    fn gen_scrutinee(&mut self, expr: &ir::Expr, fctx: &mut FnCtx) -> Option<Value> {
        let hazard = std::mem::take(&mut fctx.mem.operand_hazard);
        let value = self.gen_expr(expr, fctx);
        fctx.mem.operand_hazard = hazard;
        let value = value?;
        if self.binds_in_place(&value.ty) {
            return Some(if self.has_place(&value, fctx) {
                value
            } else {
                self.share_value(value, fctx)
            });
        }
        let is_borrowed = generator_memory::is_place_expr(expr)
            || (self.type_is_counted_data(&value.ty) && self.has_owner(&value, fctx));
        let value = if hazard && is_borrowed {
            self.share_value(value, fctx)
        } else {
            value
        };
        Some(self.store_temporary(value, fctx))
    }

    pub(super) fn gen_match(
        &mut self,
        node: ir::NodeId,
        scrutinee_expr: &ir::Expr,
        arms: &[ir::MatchArm],
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let is_tail = std::mem::take(&mut fctx.tail_return_mode);
        let scrutinee = self.gen_scrutinee(scrutinee_expr, fctx)?;
        fctx.tail_return_mode = is_tail;
        // Nothing runs between an arm and the use of its value.
        fctx.mem.operand_hazard = false;
        let mut branches = self.open_branches(node, fctx);
        let value = self.gen_match_arms(
            scrutinee,
            scrutinee_expr.span,
            arms,
            expected_ty,
            &mut branches,
            fctx,
        )?;
        Some(self.close_branches(value, branches, fctx))
    }

    /// The body of a match arm. It returns nothing when it ends in a tail call.
    pub(super) fn gen_arm_body(
        &mut self,
        body: &ir::Expr,
        expected_ty: Option<&LType>,
        branches: &BranchValue,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        fctx.tail_return_mode = branches.is_tail;
        let value = if self.try_emit_musttail_tail_expr_return(body, fctx) {
            None
        } else {
            self.gen_expr_with_expected(body, expected_ty, fctx)
        };
        fctx.tail_return_mode = false;
        value
    }

    fn gen_match_arms(
        &mut self,
        scrutinee: Value,
        span: crate::span::Span,
        arms: &[ir::MatchArm],
        expected_ty: Option<&LType>,
        branches: &mut BranchValue,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if self.match_needs_general_lowering(&scrutinee.ty, arms) {
            return self.gen_match_general(scrutinee, arms, expected_ty, span, branches, fctx);
        }

        match scrutinee.ty.clone() {
            LType::Bool => self.gen_match_bool(scrutinee, arms, expected_ty, branches, fctx),
            LType::Enum(layout) => {
                self.gen_match_enum(scrutinee, &layout, arms, expected_ty, branches, fctx)
            }
            LType::Struct(layout) if base_type_name(&layout.repr) == TUPLE_INTERNAL_NAME => {
                self.gen_match_tuple(scrutinee, &layout, arms, expected_ty, branches, fctx)
            }
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "E5016",
                    "match codegen currently supports Bool, tuple, and Enum-like ADTs",
                    self.file,
                    span,
                ));
                None
            }
        }
    }

    pub(super) fn gen_match_bool(
        &mut self,
        scrutinee: Value,
        arms: &[ir::MatchArm],
        expected_ty: Option<&LType>,
        branches: &mut BranchValue,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if arms.iter().any(|arm| arm.guard.is_some()) {
            return self.gen_match_bool_with_guards(scrutinee, arms, expected_ty, branches, fctx);
        }

        let Some((true_arm, true_pattern)) = arms.iter().find_map(|arm| {
            self.select_bool_pattern(&arm.pattern, true)
                .map(|p| (arm, p))
        }) else {
            self.diagnostics.push(Diagnostic::error(
                "E5016",
                "non-exhaustive bool match reached codegen for `true` branch",
                self.file,
                crate::span::Span::new(0, 0),
            ));
            return None;
        };

        let Some((false_arm, false_pattern)) = arms.iter().find_map(|arm| {
            self.select_bool_pattern(&arm.pattern, false)
                .map(|p| (arm, p))
        }) else {
            self.diagnostics.push(Diagnostic::error(
                "E5016",
                "non-exhaustive bool match reached codegen for `false` branch",
                self.file,
                crate::span::Span::new(0, 0),
            ));
            return None;
        };

        let then_label = self.new_label("match_true");
        let else_label = self.new_label("match_false");
        let cont_label = self.new_label("match_cont");

        let mut result_ty: Option<LType> = None;
        let mut result_slot: Option<String> = None;

        let cond_repr = scrutinee.repr.unwrap_or_else(|| "0".to_string());
        fctx.lines.push(format!(
            "  br i1 {}, label %{}, label %{}",
            cond_repr, then_label, else_label
        ));

        let saved_scope = fctx.vars.clone();
        let saved_drop_scopes = fctx.drop_scopes.clone();
        let saved_terminated = fctx.terminated;

        fctx.terminated = false;
        fctx.lines.push(format!("{}:", then_label));
        self.open_region(fctx);
        self.bind_bool_match_pattern(true_pattern, true, fctx);
        let tv = self.gen_arm_body(&true_arm.body, expected_ty, branches, fctx);
        let t_term = fctx.terminated;
        if !t_term {
            if let Some(tv) = tv {
                let _ = self.store_match_arm_value(
                    tv,
                    true_arm.span,
                    expected_ty,
                    &mut result_slot,
                    &mut result_ty,
                    branches,
                    fctx,
                );
            }
            self.close_region(None, fctx);
            fctx.lines.push(format!("  br label %{}", cont_label));
        } else {
            self.close_region(None, fctx);
        }

        fctx.vars = saved_scope.clone();
        fctx.drop_scopes = saved_drop_scopes.clone();
        fctx.terminated = false;
        fctx.lines.push(format!("{}:", else_label));
        self.open_region(fctx);
        self.bind_bool_match_pattern(false_pattern, false, fctx);
        let ev = self.gen_arm_body(&false_arm.body, expected_ty, branches, fctx);
        let e_term = fctx.terminated;
        if !e_term {
            if let Some(ev) = ev {
                let _ = self.store_match_arm_value(
                    ev,
                    false_arm.span,
                    expected_ty,
                    &mut result_slot,
                    &mut result_ty,
                    branches,
                    fctx,
                );
            }
            self.close_region(None, fctx);
            fctx.lines.push(format!("  br label %{}", cont_label));
        } else {
            self.close_region(None, fctx);
        }

        fctx.vars = saved_scope;
        fctx.drop_scopes = saved_drop_scopes;
        fctx.terminated = saved_terminated;

        self.finish_match(cont_label, t_term && e_term, result_slot, result_ty, fctx)
    }

    /// The end of a `match`: its value, or nothing when every arm leaves.
    pub(super) fn finish_match(
        &mut self,
        cont_label: String,
        terminated_all: bool,
        result_slot: Option<String>,
        result_ty: Option<LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if terminated_all {
            fctx.terminated = true;
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        }

        fctx.lines.push(format!("{cont_label}:"));
        fctx.current_label = cont_label;
        let (Some(slot), Some(ty)) = (result_slot, result_ty) else {
            return Some(Value {
                ty: LType::Unit,
                repr: None,
            });
        };
        self.note_disowned(&slot, fctx);
        let loaded = self.new_temp();
        let llvm_ty = llvm_type(&ty);
        fctx.lines
            .push(format!("  {loaded} = load {llvm_ty}, {llvm_ty}* {slot}"));
        Some(Value {
            ty,
            repr: Some(loaded),
        })
    }

    fn gen_match_bool_with_guards(
        &mut self,
        scrutinee: Value,
        arms: &[ir::MatchArm],
        expected_ty: Option<&LType>,
        branches: &mut BranchValue,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let true_candidates = arms
            .iter()
            .filter_map(|arm| {
                self.select_bool_pattern(&arm.pattern, true)
                    .map(|pattern| (arm, pattern))
            })
            .collect::<Vec<_>>();
        let false_candidates = arms
            .iter()
            .filter_map(|arm| {
                self.select_bool_pattern(&arm.pattern, false)
                    .map(|pattern| (arm, pattern))
            })
            .collect::<Vec<_>>();

        if true_candidates.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "E5016",
                "non-exhaustive bool match reached codegen for `true` branch",
                self.file,
                crate::span::Span::new(0, 0),
            ));
            return None;
        }
        if false_candidates.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "E5016",
                "non-exhaustive bool match reached codegen for `false` branch",
                self.file,
                crate::span::Span::new(0, 0),
            ));
            return None;
        }

        let then_label = self.new_label("match_true");
        let else_label = self.new_label("match_false");
        let default_label = self.new_label("match_guard_default");
        let cont_label = self.new_label("match_cont");

        let true_eval_labels = (1..true_candidates.len())
            .map(|idx| self.new_label(&format!("match_true_guard_{idx}")))
            .collect::<Vec<_>>();
        let false_eval_labels = (1..false_candidates.len())
            .map(|idx| self.new_label(&format!("match_false_guard_{idx}")))
            .collect::<Vec<_>>();

        let mut result_ty: Option<LType> = None;
        let mut result_slot: Option<String> = None;

        let cond_repr = scrutinee.repr.unwrap_or_else(|| "0".to_string());
        fctx.lines.push(format!(
            "  br i1 {}, label %{}, label %{}",
            cond_repr, then_label, else_label
        ));

        let saved_scope = fctx.vars.clone();
        let saved_drop_scopes = fctx.drop_scopes.clone();
        let saved_terminated = fctx.terminated;

        let mut true_terminated = true;
        for (idx, (arm, selected_pattern)) in true_candidates.iter().enumerate() {
            let eval_label = if idx == 0 {
                then_label.clone()
            } else {
                true_eval_labels[idx - 1].clone()
            };
            let next_label = if idx < true_eval_labels.len() {
                true_eval_labels[idx].clone()
            } else {
                default_label.clone()
            };

            fctx.vars = saved_scope.clone();
            fctx.drop_scopes = saved_drop_scopes.clone();
            fctx.terminated = false;
            fctx.lines.push(format!("{}:", eval_label));
            fctx.current_label = eval_label.clone();
            self.open_region(fctx);
            self.bind_bool_match_pattern(selected_pattern, true, fctx);

            if let Some(guard) = arm.guard.as_ref() {
                let body_label = self.new_label(&format!("match_true_body_{idx}"));
                self.gen_match_guard_branch(guard, &body_label, &next_label, fctx)?;
                fctx.lines.push(format!("{}:", body_label));
                fctx.current_label = body_label;
            }

            let arm_value = self.gen_arm_body(&arm.body, expected_ty, branches, fctx);
            let arm_terminated = fctx.terminated;
            if !arm_terminated {
                true_terminated = false;
                if let Some(value) = arm_value {
                    let _ = self.store_match_arm_value(
                        value,
                        arm.span,
                        expected_ty,
                        &mut result_slot,
                        &mut result_ty,
                        branches,
                        fctx,
                    );
                }
                self.close_region(None, fctx);
                fctx.lines.push(format!("  br label %{}", cont_label));
            } else {
                self.close_region(None, fctx);
            }
        }

        let mut false_terminated = true;
        for (idx, (arm, selected_pattern)) in false_candidates.iter().enumerate() {
            let eval_label = if idx == 0 {
                else_label.clone()
            } else {
                false_eval_labels[idx - 1].clone()
            };
            let next_label = if idx < false_eval_labels.len() {
                false_eval_labels[idx].clone()
            } else {
                default_label.clone()
            };

            fctx.vars = saved_scope.clone();
            fctx.drop_scopes = saved_drop_scopes.clone();
            fctx.terminated = false;
            fctx.lines.push(format!("{}:", eval_label));
            fctx.current_label = eval_label.clone();
            self.open_region(fctx);
            self.bind_bool_match_pattern(selected_pattern, false, fctx);

            if let Some(guard) = arm.guard.as_ref() {
                let body_label = self.new_label(&format!("match_false_body_{idx}"));
                self.gen_match_guard_branch(guard, &body_label, &next_label, fctx)?;
                fctx.lines.push(format!("{}:", body_label));
                fctx.current_label = body_label;
            }

            let arm_value = self.gen_arm_body(&arm.body, expected_ty, branches, fctx);
            let arm_terminated = fctx.terminated;
            if !arm_terminated {
                false_terminated = false;
                if let Some(value) = arm_value {
                    let _ = self.store_match_arm_value(
                        value,
                        arm.span,
                        expected_ty,
                        &mut result_slot,
                        &mut result_ty,
                        branches,
                        fctx,
                    );
                }
                self.close_region(None, fctx);
                fctx.lines.push(format!("  br label %{}", cont_label));
            } else {
                self.close_region(None, fctx);
            }
        }

        fctx.vars = saved_scope;
        fctx.drop_scopes = saved_drop_scopes;
        fctx.terminated = saved_terminated;

        fctx.lines.push(format!("{}:", default_label));
        fctx.lines.push("  unreachable".to_string());

        self.finish_match(
            cont_label,
            true_terminated && false_terminated,
            result_slot,
            result_ty,
            fctx,
        )
    }

    pub(super) fn gen_match_enum(
        &mut self,
        scrutinee: Value,
        layout: &EnumLayoutType,
        arms: &[ir::MatchArm],
        expected_ty: Option<&LType>,
        branches: &mut BranchValue,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if arms.iter().any(|arm| arm.guard.is_some()) {
            return self.gen_match_enum_with_guards(
                scrutinee,
                layout,
                arms,
                expected_ty,
                branches,
                fctx,
            );
        }

        let mut selected_arms = Vec::new();
        for variant in &layout.variants {
            let selected = arms.iter().find_map(|arm| {
                self.select_enum_pattern(&arm.pattern, &variant.name)
                    .map(|p| (arm, p))
            });
            let Some((arm, selected_pattern)) = selected else {
                self.diagnostics.push(Diagnostic::error(
                    "E5016",
                    format!(
                        "non-exhaustive enum match reached codegen for '{}' variant '{}'",
                        layout.repr, variant.name
                    ),
                    self.file,
                    crate::span::Span::new(0, 0),
                ));
                return None;
            };
            selected_arms.push((arm, selected_pattern));
        }

        let mut result_ty: Option<LType> = None;
        let mut result_slot: Option<String> = None;

        let tag = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, 0",
            tag,
            llvm_type(&scrutinee.ty),
            scrutinee
                .repr
                .clone()
                .unwrap_or_else(|| default_value(&scrutinee.ty))
        ));

        let default_label = self.new_label("match_default");
        let cont_label = self.new_label("match_cont");
        let case_labels = layout
            .variants
            .iter()
            .map(|variant| self.new_label(&format!("match_{}", variant.name.to_lowercase())))
            .collect::<Vec<_>>();

        fctx.lines
            .push(format!("  switch i32 {}, label %{} [", tag, default_label));
        for (idx, label) in case_labels.iter().enumerate() {
            fctx.lines
                .push(format!("    i32 {}, label %{}", idx, label));
        }
        fctx.lines.push("  ]".to_string());

        let saved_scope = fctx.vars.clone();
        let saved_drop_scopes = fctx.drop_scopes.clone();
        let saved_terminated = fctx.terminated;

        let mut terminated_all = true;
        for (idx, (arm, selected_pattern)) in selected_arms.iter().enumerate() {
            fctx.vars = saved_scope.clone();
            fctx.drop_scopes = saved_drop_scopes.clone();
            fctx.terminated = false;
            fctx.lines.push(format!("{}:", case_labels[idx]));

            self.open_region(fctx);
            self.bind_enum_match_pattern_for_variant(
                arm,
                selected_pattern,
                &scrutinee,
                layout,
                idx,
                fctx,
            )?;

            let arm_value = self.gen_arm_body(&arm.body, expected_ty, branches, fctx);
            let arm_terminated = fctx.terminated;
            if !arm_terminated {
                terminated_all = false;
                if let Some(value) = arm_value {
                    let _ = self.store_match_arm_value(
                        value,
                        arm.span,
                        expected_ty,
                        &mut result_slot,
                        &mut result_ty,
                        branches,
                        fctx,
                    );
                }
                self.close_region(None, fctx);
                fctx.lines.push(format!("  br label %{}", cont_label));
            } else {
                self.close_region(None, fctx);
            }
        }

        fctx.vars = saved_scope;
        fctx.drop_scopes = saved_drop_scopes;
        fctx.terminated = saved_terminated;
        // The checker makes sure that some arm matches.
        fctx.lines.push(format!("{}:", default_label));
        fctx.lines.push("  unreachable".to_string());

        self.finish_match(cont_label, terminated_all, result_slot, result_ty, fctx)
    }

    fn gen_match_enum_with_guards(
        &mut self,
        scrutinee: Value,
        layout: &EnumLayoutType,
        arms: &[ir::MatchArm],
        expected_ty: Option<&LType>,
        branches: &mut BranchValue,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let mut variant_candidates = Vec::with_capacity(layout.variants.len());
        for variant in &layout.variants {
            let candidates = arms
                .iter()
                .filter_map(|arm| {
                    self.select_enum_pattern(&arm.pattern, &variant.name)
                        .map(|pattern| (arm, pattern))
                })
                .collect::<Vec<_>>();
            if candidates.is_empty() {
                self.diagnostics.push(Diagnostic::error(
                    "E5016",
                    format!(
                        "non-exhaustive enum match reached codegen for '{}' variant '{}'",
                        layout.repr, variant.name
                    ),
                    self.file,
                    crate::span::Span::new(0, 0),
                ));
                return None;
            }
            variant_candidates.push(candidates);
        }

        let mut result_ty: Option<LType> = None;
        let mut result_slot: Option<String> = None;

        let tag = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, 0",
            tag,
            llvm_type(&scrutinee.ty),
            scrutinee
                .repr
                .clone()
                .unwrap_or_else(|| default_value(&scrutinee.ty))
        ));

        let default_label = self.new_label("match_guard_default");
        let cont_label = self.new_label("match_cont");
        let case_labels = layout
            .variants
            .iter()
            .map(|variant| self.new_label(&format!("match_{}", variant.name.to_lowercase())))
            .collect::<Vec<_>>();

        fctx.lines
            .push(format!("  switch i32 {}, label %{} [", tag, default_label));
        for (idx, label) in case_labels.iter().enumerate() {
            fctx.lines
                .push(format!("    i32 {}, label %{}", idx, label));
        }
        fctx.lines.push("  ]".to_string());

        let saved_scope = fctx.vars.clone();
        let saved_drop_scopes = fctx.drop_scopes.clone();
        let saved_terminated = fctx.terminated;

        let mut terminated_all = true;
        for (variant_idx, candidates) in variant_candidates.iter().enumerate() {
            let extra_eval_labels = (1..candidates.len())
                .map(|idx| {
                    self.new_label(&format!(
                        "match_{}_guard_{}",
                        layout.variants[variant_idx].name.to_lowercase(),
                        idx
                    ))
                })
                .collect::<Vec<_>>();

            for (idx, (arm, selected_pattern)) in candidates.iter().enumerate() {
                let eval_label = if idx == 0 {
                    case_labels[variant_idx].clone()
                } else {
                    extra_eval_labels[idx - 1].clone()
                };
                let next_label = if idx < extra_eval_labels.len() {
                    extra_eval_labels[idx].clone()
                } else {
                    default_label.clone()
                };

                fctx.vars = saved_scope.clone();
                fctx.drop_scopes = saved_drop_scopes.clone();
                fctx.terminated = false;
                fctx.lines.push(format!("{}:", eval_label));
                fctx.current_label = eval_label.clone();

                self.open_region(fctx);
                let guarded = self.bind_enum_match_pattern_for_variant(
                    arm,
                    selected_pattern,
                    &scrutinee,
                    layout,
                    variant_idx,
                    fctx,
                )?;

                if let Some(guard) = arm.guard.as_ref() {
                    let body_label = self.new_label(&format!(
                        "match_{}_body_{}",
                        layout.variants[variant_idx].name.to_lowercase(),
                        idx
                    ));
                    self.gen_match_guard_branch(guard, &body_label, &next_label, fctx)?;
                    fctx.lines.push(format!("{}:", body_label));
                    fctx.current_label = body_label;
                    self.own_guarded_names(guarded, fctx);
                }

                let arm_value = self.gen_arm_body(&arm.body, expected_ty, branches, fctx);
                let arm_terminated = fctx.terminated;
                if !arm_terminated {
                    terminated_all = false;
                    if let Some(value) = arm_value {
                        let _ = self.store_match_arm_value(
                            value,
                            arm.span,
                            expected_ty,
                            &mut result_slot,
                            &mut result_ty,
                            branches,
                            fctx,
                        );
                    }
                    self.close_region(None, fctx);
                    fctx.lines.push(format!("  br label %{}", cont_label));
                } else {
                    self.close_region(None, fctx);
                }
            }
        }

        fctx.vars = saved_scope;
        fctx.drop_scopes = saved_drop_scopes;
        fctx.terminated = saved_terminated;

        fctx.lines.push(format!("{}:", default_label));
        fctx.lines.push("  unreachable".to_string());

        self.finish_match(cont_label, terminated_all, result_slot, result_ty, fctx)
    }

    pub(super) fn gen_match_tuple(
        &mut self,
        scrutinee: Value,
        layout: &StructLayoutType,
        arms: &[ir::MatchArm],
        expected_ty: Option<&LType>,
        branches: &mut BranchValue,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if base_type_name(&layout.repr) != TUPLE_INTERNAL_NAME {
            self.diagnostics.push(Diagnostic::error(
                "E5016",
                "tuple match codegen received non-tuple layout",
                self.file,
                crate::span::Span::new(0, 0),
            ));
            return None;
        }
        if arms.iter().any(|arm| arm.guard.is_some()) {
            return self.gen_match_tuple_with_guards(
                scrutinee,
                layout,
                arms,
                expected_ty,
                branches,
                fctx,
            );
        }
        if arms.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "E5016",
                "tuple match has no arms during codegen",
                self.file,
                crate::span::Span::new(0, 0),
            ));
            return None;
        }

        let cond_labels = (0..arms.len())
            .map(|idx| self.new_label(&format!("match_tuple_cond_{idx}")))
            .collect::<Vec<_>>();
        let arm_labels = (0..arms.len())
            .map(|idx| self.new_label(&format!("match_tuple_arm_{idx}")))
            .collect::<Vec<_>>();
        let default_label = self.new_label("match_tuple_default");
        let cont_label = self.new_label("match_tuple_cont");

        let mut result_ty: Option<LType> = None;
        let mut result_slot: Option<String> = None;

        let saved_scope = fctx.vars.clone();
        let saved_drop_scopes = fctx.drop_scopes.clone();
        let saved_terminated = fctx.terminated;

        let mut terminated_all = true;
        fctx.lines.push(format!("  br label %{}", cond_labels[0]));
        for (idx, arm) in arms.iter().enumerate() {
            fctx.lines.push(format!("{}:", cond_labels[idx]));
            let cond = self.pattern_condition_for_tuple_match(&arm.pattern, &scrutinee, fctx)?;
            let next_label = if idx + 1 < arms.len() {
                cond_labels[idx + 1].clone()
            } else {
                default_label.clone()
            };
            fctx.lines.push(format!(
                "  br i1 {}, label %{}, label %{}",
                cond, arm_labels[idx], next_label
            ));

            fctx.vars = saved_scope.clone();
            fctx.drop_scopes = saved_drop_scopes.clone();
            fctx.terminated = false;
            fctx.lines.push(format!("{}:", arm_labels[idx]));
            self.open_region(fctx);
            self.bind_tuple_match_pattern(arm, &arm.pattern, &scrutinee, fctx)?;

            let arm_value = self.gen_arm_body(&arm.body, expected_ty, branches, fctx);
            let arm_terminated = fctx.terminated;
            if !arm_terminated {
                terminated_all = false;
                if let Some(value) = arm_value {
                    let _ = self.store_match_arm_value(
                        value,
                        arm.span,
                        expected_ty,
                        &mut result_slot,
                        &mut result_ty,
                        branches,
                        fctx,
                    );
                }
                self.close_region(None, fctx);
                fctx.lines.push(format!("  br label %{}", cont_label));
            } else {
                self.close_region(None, fctx);
            }
        }

        fctx.vars = saved_scope;
        fctx.drop_scopes = saved_drop_scopes;
        fctx.terminated = saved_terminated;

        // The checker makes sure that some arm matches.
        fctx.lines.push(format!("{}:", default_label));
        fctx.lines.push("  unreachable".to_string());

        self.finish_match(cont_label, terminated_all, result_slot, result_ty, fctx)
    }

    fn gen_match_tuple_with_guards(
        &mut self,
        scrutinee: Value,
        layout: &StructLayoutType,
        arms: &[ir::MatchArm],
        expected_ty: Option<&LType>,
        branches: &mut BranchValue,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if base_type_name(&layout.repr) != TUPLE_INTERNAL_NAME {
            self.diagnostics.push(Diagnostic::error(
                "E5016",
                "tuple match codegen received non-tuple layout",
                self.file,
                crate::span::Span::new(0, 0),
            ));
            return None;
        }
        if arms.is_empty() {
            self.diagnostics.push(Diagnostic::error(
                "E5016",
                "tuple match has no arms during codegen",
                self.file,
                crate::span::Span::new(0, 0),
            ));
            return None;
        }

        let cond_labels = (0..arms.len())
            .map(|idx| self.new_label(&format!("match_tuple_cond_{idx}")))
            .collect::<Vec<_>>();
        let arm_labels = (0..arms.len())
            .map(|idx| self.new_label(&format!("match_tuple_arm_{idx}")))
            .collect::<Vec<_>>();
        let default_label = self.new_label("match_tuple_guard_default");
        let cont_label = self.new_label("match_tuple_cont");

        let mut result_ty: Option<LType> = None;
        let mut result_slot: Option<String> = None;

        let saved_scope = fctx.vars.clone();
        let saved_drop_scopes = fctx.drop_scopes.clone();
        let saved_terminated = fctx.terminated;

        let mut terminated_all = true;
        fctx.lines.push(format!("  br label %{}", cond_labels[0]));
        for (idx, arm) in arms.iter().enumerate() {
            let next_label = if idx + 1 < arms.len() {
                cond_labels[idx + 1].clone()
            } else {
                default_label.clone()
            };

            fctx.lines.push(format!("{}:", cond_labels[idx]));
            fctx.current_label = cond_labels[idx].clone();
            let cond = self.pattern_condition_for_tuple_match(&arm.pattern, &scrutinee, fctx)?;
            fctx.lines.push(format!(
                "  br i1 {}, label %{}, label %{}",
                cond, arm_labels[idx], next_label
            ));

            fctx.vars = saved_scope.clone();
            fctx.drop_scopes = saved_drop_scopes.clone();
            fctx.terminated = false;
            fctx.lines.push(format!("{}:", arm_labels[idx]));
            fctx.current_label = arm_labels[idx].clone();
            self.open_region(fctx);
            let guarded = self.bind_tuple_match_pattern(arm, &arm.pattern, &scrutinee, fctx)?;

            if let Some(guard) = arm.guard.as_ref() {
                let body_label = self.new_label(&format!("match_tuple_body_{idx}"));
                self.gen_match_guard_branch(guard, &body_label, &next_label, fctx)?;
                fctx.lines.push(format!("{}:", body_label));
                fctx.current_label = body_label;
                self.own_guarded_names(guarded, fctx);
            }

            let arm_value = self.gen_arm_body(&arm.body, expected_ty, branches, fctx);
            let arm_terminated = fctx.terminated;
            if !arm_terminated {
                terminated_all = false;
                if let Some(value) = arm_value {
                    let _ = self.store_match_arm_value(
                        value,
                        arm.span,
                        expected_ty,
                        &mut result_slot,
                        &mut result_ty,
                        branches,
                        fctx,
                    );
                }
                self.close_region(None, fctx);
                fctx.lines.push(format!("  br label %{}", cont_label));
            } else {
                self.close_region(None, fctx);
            }
        }

        fctx.vars = saved_scope;
        fctx.drop_scopes = saved_drop_scopes;
        fctx.terminated = saved_terminated;

        fctx.lines.push(format!("{}:", default_label));
        fctx.lines.push("  unreachable".to_string());

        self.finish_match(cont_label, terminated_all, result_slot, result_ty, fctx)
    }

    pub(super) fn pattern_condition_for_tuple_match(
        &mut self,
        pattern: &ir::Pattern,
        value: &Value,
        fctx: &mut FnCtx,
    ) -> Option<String> {
        match &pattern.kind {
            ir::PatternKind::Wildcard | ir::PatternKind::Var(_) => Some("1".to_string()),
            ir::PatternKind::Int(v, ..) => {
                if !is_integral_type(&value.ty) {
                    self.diagnostics.push(Diagnostic::error(
                        "E5017",
                        "tuple match int pattern expects integer value",
                        self.file,
                        pattern.span,
                    ));
                    return Some("0".to_string());
                }
                let reg = self.new_temp();
                let repr = value
                    .repr
                    .clone()
                    .unwrap_or_else(|| default_value(&value.ty));
                fctx.lines.push(format!(
                    "  {} = icmp eq {} {}, {}",
                    reg,
                    llvm_type(&value.ty),
                    repr,
                    v
                ));
                Some(reg)
            }
            ir::PatternKind::Char(v) => {
                if value.ty != LType::Char {
                    self.diagnostics.push(Diagnostic::error(
                        "E5017",
                        "tuple match char pattern expects Char value",
                        self.file,
                        pattern.span,
                    ));
                    return Some("0".to_string());
                }
                let reg = self.new_temp();
                let repr = value.repr.clone().unwrap_or_else(|| "0".to_string());
                fctx.lines
                    .push(format!("  {} = icmp eq i32 {}, {}", reg, repr, *v as u32));
                Some(reg)
            }
            ir::PatternKind::String(_) => {
                self.diagnostics.push(Diagnostic::error(
                    "E5017",
                    "tuple match codegen does not support String literal patterns yet",
                    self.file,
                    pattern.span,
                ));
                Some("0".to_string())
            }
            ir::PatternKind::Bool(v) => {
                if value.ty != LType::Bool {
                    self.diagnostics.push(Diagnostic::error(
                        "E5017",
                        "tuple match bool pattern expects Bool value",
                        self.file,
                        pattern.span,
                    ));
                    return Some("0".to_string());
                }
                let reg = self.new_temp();
                let repr = value.repr.clone().unwrap_or_else(|| "0".to_string());
                let expected = if *v { "1" } else { "0" };
                fctx.lines
                    .push(format!("  {} = icmp eq i1 {}, {}", reg, repr, expected));
                Some(reg)
            }
            ir::PatternKind::Unit => {
                if value.ty != LType::Unit {
                    self.diagnostics.push(Diagnostic::error(
                        "E5017",
                        "tuple match unit pattern expects unit value",
                        self.file,
                        pattern.span,
                    ));
                    return Some("0".to_string());
                }
                Some("1".to_string())
            }
            ir::PatternKind::Or { patterns } => {
                let mut acc: Option<String> = None;
                for part in patterns {
                    let cond = self.pattern_condition_for_tuple_match(part, value, fctx)?;
                    acc = Some(if let Some(prev) = acc {
                        let reg = self.new_temp();
                        fctx.lines
                            .push(format!("  {} = or i1 {}, {}", reg, prev, cond));
                        reg
                    } else {
                        cond
                    });
                }
                Some(acc.unwrap_or_else(|| "0".to_string()))
            }
            ir::PatternKind::Variant { name, args } if name == TUPLE_INTERNAL_NAME => {
                let LType::Struct(tuple_layout) = &value.ty else {
                    self.diagnostics.push(Diagnostic::error(
                        "E5017",
                        "tuple pattern codegen expects tuple struct value",
                        self.file,
                        pattern.span,
                    ));
                    return Some("0".to_string());
                };
                if base_type_name(&tuple_layout.repr) != TUPLE_INTERNAL_NAME {
                    self.diagnostics.push(Diagnostic::error(
                        "E5017",
                        "tuple pattern codegen expects tuple layout",
                        self.file,
                        pattern.span,
                    ));
                    return Some("0".to_string());
                }
                if args.len() != tuple_layout.fields.len() {
                    self.diagnostics.push(Diagnostic::error(
                        "E5017",
                        format!(
                            "tuple pattern arity mismatch: expected {}, found {}",
                            tuple_layout.fields.len(),
                            args.len()
                        ),
                        self.file,
                        pattern.span,
                    ));
                    return Some("0".to_string());
                }
                let mut acc = "1".to_string();
                for (idx, arg) in args.iter().enumerate() {
                    let field_value = self.extract_tuple_field_value(
                        value,
                        idx,
                        &tuple_layout.fields[idx].ty,
                        fctx,
                    );
                    let cond = self.pattern_condition_for_tuple_match(arg, &field_value, fctx)?;
                    let merged = self.new_temp();
                    fctx.lines
                        .push(format!("  {} = and i1 {}, {}", merged, acc, cond));
                    acc = merged;
                }
                Some(acc)
            }
            ir::PatternKind::Variant { .. } => {
                self.diagnostics.push(Diagnostic::error(
                    "E5017",
                    "tuple match codegen does not support enum-style patterns in tuple branches",
                    self.file,
                    pattern.span,
                ));
                Some("0".to_string())
            }
            ir::PatternKind::Struct { .. } => {
                self.diagnostics.push(Diagnostic::error(
                    "E5017",
                    "tuple match codegen does not support struct destructuring patterns yet",
                    self.file,
                    pattern.span,
                ));
                Some("0".to_string())
            }
            // Matches with these patterns use the general lowering
            // (`pattern_is_flat` is false for them).
            ir::PatternKind::Float(_)
            | ir::PatternKind::Range { .. }
            | ir::PatternKind::Binding { .. } => {
                self.diagnostics.push(Diagnostic::error(
                    "E5017",
                    "float, range and `@` patterns are lowered by the general match lowering",
                    self.file,
                    pattern.span,
                ));
                Some("0".to_string())
            }
        }
    }

    pub(super) fn bind_tuple_match_pattern(
        &mut self,
        arm: &ir::MatchArm,
        pattern: &ir::Pattern,
        value: &Value,
        fctx: &mut FnCtx,
    ) -> Option<Vec<GuardedName>> {
        match &pattern.kind {
            ir::PatternKind::Wildcard
            | ir::PatternKind::Int(_, ..)
            | ir::PatternKind::Char(_)
            | ir::PatternKind::String(_)
            | ir::PatternKind::Bool(_)
            | ir::PatternKind::Float(_)
            | ir::PatternKind::Range { .. }
            | ir::PatternKind::Unit => Some(Vec::new()),
            ir::PatternKind::Binding { pattern: inner, .. } => {
                self.diagnostics.push(Diagnostic::error(
                    "E5017",
                    "`@` patterns are lowered by the general match lowering",
                    self.file,
                    pattern.span,
                ));
                self.bind_tuple_match_pattern(arm, inner, value, fctx)
            }
            ir::PatternKind::Var(binding) => {
                let node = binding_node(&arm.pattern, binding, pattern.node);
                let has_guard = arm.guard.is_some();
                let guarded =
                    self.bind_pattern_value(node, binding, value.clone(), has_guard, fctx);
                Some(guarded.into_iter().collect())
            }
            ir::PatternKind::Or { patterns } => {
                if let Some(first) = patterns.first() {
                    self.bind_tuple_match_pattern(arm, first, value, fctx)
                } else {
                    Some(Vec::new())
                }
            }
            ir::PatternKind::Variant { name, args } if name == TUPLE_INTERNAL_NAME => {
                let LType::Struct(tuple_layout) = &value.ty else {
                    self.diagnostics.push(Diagnostic::error(
                        "E5017",
                        "tuple pattern binding expects tuple struct value",
                        self.file,
                        pattern.span,
                    ));
                    return None;
                };
                if base_type_name(&tuple_layout.repr) != TUPLE_INTERNAL_NAME {
                    self.diagnostics.push(Diagnostic::error(
                        "E5017",
                        "tuple pattern binding expects tuple layout",
                        self.file,
                        pattern.span,
                    ));
                    return None;
                }
                if args.len() != tuple_layout.fields.len() {
                    self.diagnostics.push(Diagnostic::error(
                        "E5017",
                        format!(
                            "tuple pattern arity mismatch: expected {}, found {}",
                            tuple_layout.fields.len(),
                            args.len()
                        ),
                        self.file,
                        pattern.span,
                    ));
                    return None;
                }
                let mut guarded = Vec::new();
                for (idx, arg) in args.iter().enumerate() {
                    let field_value = self.extract_tuple_field_value(
                        value,
                        idx,
                        &tuple_layout.fields[idx].ty,
                        fctx,
                    );
                    guarded.extend(self.bind_tuple_match_pattern(arm, arg, &field_value, fctx)?);
                }
                Some(guarded)
            }
            ir::PatternKind::Variant { .. } => {
                self.diagnostics.push(Diagnostic::error(
                    "E5017",
                    "tuple match binding does not support non-tuple variant patterns",
                    self.file,
                    pattern.span,
                ));
                None
            }
            ir::PatternKind::Struct { .. } => {
                self.diagnostics.push(Diagnostic::error(
                    "E5017",
                    "tuple match binding does not support struct destructuring patterns yet",
                    self.file,
                    pattern.span,
                ));
                None
            }
        }
    }

    pub(super) fn extract_tuple_field_value(
        &mut self,
        value: &Value,
        index: usize,
        field_ty: &LType,
        fctx: &mut FnCtx,
    ) -> Value {
        self.extract_part(value, index, field_ty, None, fctx)
    }

    pub(super) fn select_bool_pattern<'p>(
        &self,
        pattern: &'p ir::Pattern,
        value: bool,
    ) -> Option<&'p ir::Pattern> {
        match &pattern.kind {
            ir::PatternKind::Bool(v) if *v == value => Some(pattern),
            ir::PatternKind::Wildcard | ir::PatternKind::Var(_) => Some(pattern),
            ir::PatternKind::Or { patterns } => patterns
                .iter()
                .find_map(|part| self.select_bool_pattern(part, value)),
            _ => None,
        }
    }

    pub(super) fn select_enum_pattern<'p>(
        &self,
        pattern: &'p ir::Pattern,
        variant_name: &str,
    ) -> Option<&'p ir::Pattern> {
        match &pattern.kind {
            ir::PatternKind::Wildcard | ir::PatternKind::Var(_) => Some(pattern),
            ir::PatternKind::Variant { name, .. }
                if name == variant_name
                    || name
                        .rsplit_once("::")
                        .is_some_and(|(_, short)| short == variant_name) =>
            {
                Some(pattern)
            }
            ir::PatternKind::Or { patterns } => patterns
                .iter()
                .find_map(|part| self.select_enum_pattern(part, variant_name)),
            _ => None,
        }
    }

    pub(super) fn bind_bool_match_pattern(
        &mut self,
        pattern: &ir::Pattern,
        value: bool,
        fctx: &mut FnCtx,
    ) {
        if let ir::PatternKind::Var(binding) = &pattern.kind {
            let ptr = self.new_temp();
            fctx.lines.push(format!("  {} = alloca i1", ptr));
            let bit = if value { "1" } else { "0" };
            fctx.lines.push(format!("  store i1 {}, i1* {}", bit, ptr));
            fctx.vars.last_mut().expect("scope").insert(
                binding.clone(),
                Local {
                    ty: LType::Bool,
                    ptr,
                    indirect: false,
                },
            );
        }
    }

    pub(super) fn evaluate_all_consts(&mut self) {
        let names = self.const_defs.keys().cloned().collect::<Vec<_>>();
        for name in names {
            let mut stack = Vec::new();
            let _ = self.evaluate_const_by_name(&name, &mut stack);
        }
    }

    pub(super) fn evaluate_const_by_name(
        &mut self,
        name: &str,
        stack: &mut Vec<String>,
    ) -> Option<ConstValue> {
        if let Some(value) = self.const_values.get(name).cloned() {
            return Some(value);
        }
        if self.const_failures.contains(name) {
            return None;
        }
        if stack.iter().any(|entry| entry == name) {
            self.diagnostics.push(Diagnostic::error(
                "E5023",
                format!(
                    "cyclic const dependency detected during codegen: {} -> {}",
                    stack.join(" -> "),
                    name
                ),
                self.file,
                crate::span::Span::new(0, 0),
            ));
            self.const_failures.insert(name.to_string());
            return None;
        }

        let Some(def) = self.const_defs.get(name).cloned() else {
            self.const_failures.insert(name.to_string());
            return None;
        };
        let Some(init) = def.init.clone() else {
            self.diagnostics.push(Diagnostic::error(
                "E5023",
                format!("const '{}' is missing an initializer during codegen", name),
                self.file,
                def.span,
            ));
            self.const_failures.insert(name.to_string());
            return None;
        };

        let expected_ty = self.parse_type_repr(&def.declared_ty, def.span);
        let context = format!("const '{}'", name);
        stack.push(name.to_string());
        let evaluated =
            self.eval_const_for_slot(&context, &init, expected_ty.as_ref(), "E5007", stack);
        stack.pop();

        let Some(value) = evaluated else {
            self.const_failures.insert(name.to_string());
            return None;
        };
        self.const_values.insert(name.to_string(), value.clone());
        Some(value)
    }

    /// Evaluates a const initializer or field default for a slot of type
    /// `expected_ty`, reporting a mismatch between the value and the slot with
    /// `mismatch_code`. The checker rejects every failure first (`E1316`,
    /// `E1317`, `E1288`, `E1226`); these reports are backstops.
    fn eval_const_for_slot(
        &mut self,
        context: &str,
        expr: &ir::Expr,
        expected_ty: Option<&LType>,
        mismatch_code: &'static str,
        stack: &mut Vec<String>,
    ) -> Option<ConstValue> {
        let slot_kind = expected_ty.and_then(const_num_kind_of);
        let value = self.eval_const_expr(context, expr, slot_kind, stack)?;
        let Some(expected_ty) = expected_ty else {
            return Some(value);
        };
        if !const_fits_slot(&value, expected_ty) {
            self.diagnostics.push(Diagnostic::error(
                mismatch_code,
                format!(
                    "{} codegen type mismatch: expected '{}', found '{}'",
                    context,
                    render_type(expected_ty),
                    value.kind_name()
                ),
                self.file,
                expr.span,
            ));
            return None;
        }
        match const_eval::fit_to_slot(value, slot_kind, expr.span) {
            Ok(value) => Some(value),
            Err(err) => {
                self.diagnostics.push(Diagnostic::error(
                    mismatch_code,
                    format!("{} {}", context, err.message()),
                    self.file,
                    err.span,
                ));
                None
            }
        }
    }

    pub(super) fn eval_const_expr(
        &mut self,
        const_name: &str,
        expr: &ir::Expr,
        expected: Option<const_eval::NumKind>,
        stack: &mut Vec<String>,
    ) -> Option<ConstValue> {
        let result = {
            let mut lookup = |expr: &ir::Expr| {
                if let Some(value) = self.program.constant_values.get(&expr.node) {
                    return const_eval::ConstLookup::Value(value.clone());
                }
                let ir::ExprKind::Var(name) = &expr.kind else {
                    return const_eval::ConstLookup::Unknown;
                };
                if self.const_defs.contains_key(name) || self.const_values.contains_key(name) {
                    match self.evaluate_const_by_name(name, stack) {
                        Some(value) => const_eval::ConstLookup::Value(value),
                        None => const_eval::ConstLookup::Failed,
                    }
                } else {
                    const_eval::ConstLookup::Unknown
                }
            };
            const_eval::eval_expr(expr, expected, &mut lookup)
        };
        match result {
            Ok(value) => value,
            Err(err) => {
                let code = match &err.kind {
                    const_eval::ConstEvalErrorKind::UnknownConst(_) => "E5001",
                    const_eval::ConstEvalErrorKind::UnsupportedExpr(_) => "E5023",
                    const_eval::ConstEvalErrorKind::UnsupportedUnary { .. } => "E5002",
                    _ => "E5006",
                };
                self.diagnostics.push(Diagnostic::error(
                    code,
                    format!("{} initializer {}", const_name, err.message()),
                    self.file,
                    err.span,
                ));
                None
            }
        }
    }

    /// Lowers a constant to a runtime value. An integer takes the integer type
    /// `ty` (the declared type of the constant or field) when one is given;
    /// callers coerce other values to the slot type.
    pub(super) fn runtime_value_from_const(
        &mut self,
        value: &ConstValue,
        ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Value {
        match value {
            ConstValue::Int { value, .. } => {
                let ty = ty
                    .filter(|ty| is_integral_type(ty))
                    .cloned()
                    .unwrap_or(LType::Int);
                let bits = integer_width_bits(&ty).unwrap_or(64) as u8;
                Value {
                    repr: Some(ConstValue::int_repr_for_width(*value, bits).to_string()),
                    ty,
                }
            }
            // LLVM writes a `float` constant with the bits of the `double`.
            ConstValue::Float { value: v, width } => Value {
                ty: match width {
                    Some(ir::FloatLiteralWidth::W32) => LType::Float32,
                    _ => LType::Float64,
                },
                repr: Some(llvm_float_literal(*v)),
            },
            ConstValue::Bool(v) => Value {
                ty: LType::Bool,
                repr: Some(if *v { "1".to_string() } else { "0".to_string() }),
            },
            ConstValue::Char(v) => Value {
                ty: LType::Char,
                repr: Some((*v as u32).to_string()),
            },
            ConstValue::Unit => Value {
                ty: LType::Unit,
                repr: None,
            },
            ConstValue::String(v) => self.string_literal(v, fctx),
            ConstValue::Struct(fields) => self.struct_from_const(fields, ty, fctx),
        }
    }

    /// A new value of the tuple struct `ty` with the constant `fields`.
    fn struct_from_const(
        &mut self,
        fields: &[ConstValue],
        ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Value {
        let Some(LType::Struct(layout)) = ty else {
            unreachable!("`const_fits_slot` accepted the value");
        };
        let ty = LType::Struct(layout.clone());
        let llvm_ty = llvm_type(&ty);
        let mut built = "undef".to_string();
        for (index, (field, slot)) in fields.iter().zip(&layout.fields).enumerate() {
            let value = self.runtime_value_from_const(field, Some(&slot.ty), fctx);
            let value = self.own_operand(value, fctx);
            let slot_ty = llvm_slot_type(&slot.ty);
            let field = slot_repr(&value, &slot.ty);
            let next = self.new_temp();
            let line =
                format!("  {next} = insertvalue {llvm_ty} {built}, {slot_ty} {field}, {index}");
            fctx.lines.push(line);
            built = next;
        }
        let value = Value {
            ty,
            repr: Some(built),
        };
        self.finished_struct(value, fctx)
    }

    pub(super) fn eval_struct_field_default(
        &mut self,
        struct_name: &str,
        field_name: &str,
        expr: &ir::Expr,
        expected_ty: &LType,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let context = format!("default value for field '{}.{}'", struct_name, field_name);
        let value =
            self.eval_const_for_slot(&context, expr, Some(expected_ty), "E5004", &mut Vec::new())?;
        let const_value = self.runtime_value_from_const(&value, Some(expected_ty), fctx);
        self.coerce_value_to_expected(const_value, expected_ty, expr.span, fctx)
    }

    pub(super) fn normalize_type_repr(
        &mut self,
        ty: &str,
        span: crate::span::Span,
    ) -> Option<String> {
        self.normalize_type_repr_with_stack(ty, span, &mut BTreeSet::new())
    }

    pub(super) fn normalize_type_repr_with_stack(
        &mut self,
        ty: &str,
        span: crate::span::Span,
        visiting: &mut BTreeSet<String>,
    ) -> Option<String> {
        let ty = ty.trim();
        let base = base_type_name(ty);
        let has_args = extract_generic_args(ty).is_some();
        let raw_args = extract_generic_args(ty).unwrap_or_default();
        let mut normalized_args = Vec::new();
        for arg in raw_args {
            normalized_args.push(self.normalize_type_repr_with_stack(&arg, span, visiting)?);
        }

        if let Some(alias) = self.type_aliases.get(base).cloned() {
            if !visiting.insert(base.to_string()) {
                self.diagnostics.push(Diagnostic::error(
                    "E5019",
                    format!("cyclic type alias '{}' cannot be lowered in codegen", base),
                    self.file,
                    span,
                ));
                return None;
            }

            let expanded = if alias.generics.is_empty() {
                if !normalized_args.is_empty() {
                    self.diagnostics.push(Diagnostic::error(
                        "E5019",
                        format!(
                            "generic arity mismatch for type alias '{}': expected 0, found {}",
                            base,
                            normalized_args.len()
                        ),
                        self.file,
                        alias.span,
                    ));
                    visiting.remove(base);
                    return None;
                }
                alias.target
            } else {
                if normalized_args.len() != alias.generics.len() {
                    self.diagnostics.push(Diagnostic::error(
                        "E5019",
                        format!(
                            "generic arity mismatch for type alias '{}': expected {}, found {}",
                            base,
                            alias.generics.len(),
                            normalized_args.len()
                        ),
                        self.file,
                        alias.span,
                    ));
                    visiting.remove(base);
                    return None;
                }
                let mut bindings = BTreeMap::new();
                for (generic, arg) in alias.generics.iter().zip(normalized_args.iter()) {
                    bindings.insert(generic.clone(), arg.clone());
                }
                substitute_type_vars(&alias.target, &bindings)
            };

            let resolved = self.normalize_type_repr_with_stack(&expanded, span, visiting);
            visiting.remove(base);
            return resolved;
        }

        // `Counter::Item` is what the `impl` says.
        if projection::is_projection(base) {
            let found = self.program.projections.find(base, &normalized_args);
            if let Some(found) = found.filter(|_| visiting.len() < projection::MAX_STEPS) {
                let step = format!("{base}[{}]", normalized_args.join(", "));
                visiting.insert(step.clone());
                let found = self.normalize_type_repr_with_stack(&found, span, visiting);
                visiting.remove(&step);
                return found;
            }
        }

        if has_args {
            Some(render_applied_type_from_parts(base, &normalized_args))
        } else {
            Some(base.to_string())
        }
    }

    pub(super) fn type_from_id(
        &mut self,
        id: ir::TypeId,
        span: crate::span::Span,
    ) -> Option<LType> {
        let Some(repr) = self.type_map.get(&id).cloned() else {
            self.diagnostics.push(Diagnostic::error(
                "E5018",
                format!("unknown type id {} in codegen", id.0),
                self.file,
                span,
            ));
            return None;
        };
        let concrete = if let Some(bindings) = &self.active_type_bindings {
            substitute_type_vars(&repr, bindings)
        } else {
            repr.clone()
        };
        match self.parse_type_repr(&concrete, span) {
            Some(ty) => Some(ty),
            None => {
                self.diagnostics.push(Diagnostic::error(
                    "E5019",
                    format!("unsupported type '{}' in codegen MVP", concrete),
                    self.file,
                    span,
                ));
                None
            }
        }
    }

    pub(super) fn parse_type_repr(&mut self, repr: &str, span: crate::span::Span) -> Option<LType> {
        let normalized = self.normalize_type_repr(repr, span)?;
        let repr = normalized.trim();
        if let Some(numeric) = numeric_primitive_type(repr) {
            return Some(numeric);
        }
        match repr {
            "Bool" => return Some(LType::Bool),
            "Char" => return Some(LType::Char),
            "String" => return Some(LType::String),
            "()" => return Some(LType::Unit),
            _ => {}
        }

        if let Some(trait_name) = repr.strip_prefix("dyn ").map(str::trim) {
            if trait_name.is_empty() {
                self.diagnostics.push(Diagnostic::error(
                    "E5019",
                    "dyn type must name a trait",
                    self.file,
                    span,
                ));
                return None;
            }
            return Some(LType::DynTrait(trait_name.to_string()));
        }

        let base = base_type_name(repr);
        let arg_texts = extract_generic_args(repr).unwrap_or_default();

        if base == "Fn" {
            if arg_texts.is_empty() {
                self.diagnostics.push(Diagnostic::error(
                    "E5019",
                    "Fn type must declare at least a return type",
                    self.file,
                    span,
                ));
                return None;
            }
            return Some(LType::Fn(self.type_text(repr, span)?));
        }

        if base == "Async" {
            if arg_texts.len() != 1 {
                self.diagnostics.push(Diagnostic::error(
                    "E5019",
                    format!(
                        "generic arity mismatch for Async: expected 1, found {}",
                        arg_texts.len()
                    ),
                    self.file,
                    span,
                ));
                return None;
            }
            let inner = self.parse_type_repr(&arg_texts[0], span)?;
            return Some(LType::Async(Box::new(inner)));
        }

        if let ("Ref" | "RefMut", [target]) = (base, arg_texts.as_slice()) {
            return Some(LType::Ref {
                is_mutable: base == "RefMut",
                target: Box::new(self.parse_type_repr(target, span)?),
            });
        }

        if base == TUPLE_INTERNAL_NAME {
            let args = arg_texts
                .iter()
                .map(|text| self.parse_type_repr(text, span))
                .collect::<Option<Vec<_>>>()?;
            let fields = args
                .iter()
                .enumerate()
                .map(|(idx, ty)| StructFieldType {
                    name: idx.to_string(),
                    ty: ty.clone(),
                })
                .collect::<Vec<_>>();
            return Some(LType::Struct(StructLayoutType {
                drop_flag: false,
                repr: render_applied_type(base, &args),
                fields,
            }));
        }

        if let Some(template) = self.visible_struct_template(base).cloned() {
            if template.generics.len() != arg_texts.len() {
                self.diagnostics.push(Diagnostic::error(
                    "E5019",
                    format!(
                        "generic arity mismatch for struct '{}': expected {}, found {}",
                        base,
                        template.generics.len(),
                        arg_texts.len()
                    ),
                    self.file,
                    span,
                ));
                return None;
            }

            // Only the text of the arguments: the type may contain itself
            // through a `Box`, a `Vec` or a function value.
            let args = arg_texts
                .iter()
                .map(|text| self.type_text(text, span))
                .collect::<Option<Vec<_>>>()?;
            let bindings = template
                .generics
                .iter()
                .cloned()
                .zip(args.iter().cloned())
                .collect::<BTreeMap<_, _>>();

            let mut fields = Vec::new();
            for (name, field_ty) in template.fields {
                let concrete = substitute_type_vars(&field_ty, &bindings);
                let ty = self.parse_type_repr(&concrete, span)?;
                fields.push(StructFieldType { name, ty });
            }

            let layout = StructLayoutType {
                drop_flag: false,
                repr: render_applied_type_from_parts(base, &args),
                fields,
            };
            return Some(self.with_drop_flag(LType::Struct(layout)));
        }

        if let Some(template) = self.visible_enum_template(base).cloned() {
            if template.generics.len() != arg_texts.len() {
                self.diagnostics.push(Diagnostic::error(
                    "E5019",
                    format!(
                        "generic arity mismatch for enum '{}': expected {}, found {}",
                        base,
                        template.generics.len(),
                        arg_texts.len()
                    ),
                    self.file,
                    span,
                ));
                return None;
            }

            // Only the text of the arguments: the type may contain itself
            // through a `Box`, a `Vec` or a function value.
            let args = arg_texts
                .iter()
                .map(|text| self.type_text(text, span))
                .collect::<Option<Vec<_>>>()?;
            let bindings = template
                .generics
                .iter()
                .cloned()
                .zip(args.iter().cloned())
                .collect::<BTreeMap<_, _>>();

            let mut variants = Vec::new();
            for (name, payload) in template.variants {
                let payload_ty = if let Some(raw) = payload {
                    let concrete = substitute_type_vars(&raw, &bindings);
                    Some(self.parse_type_repr(&concrete, span)?)
                } else {
                    None
                };
                variants.push(EnumVariantType {
                    name,
                    payload: payload_ty,
                });
            }

            let layout = EnumLayoutType {
                drop_flag: false,
                repr: render_applied_type_from_parts(base, &args),
                variants,
            };
            return Some(self.with_drop_flag(LType::Enum(layout)));
        }

        None
    }

    /// The text of a type as `render_type` gives it, without the layout of the
    /// type. `None`, with an error where `parse_type_repr` reports one, when it
    /// names no type or has the wrong number of arguments.
    fn type_text(&mut self, repr: &str, span: crate::span::Span) -> Option<String> {
        let repr = repr.trim();
        if let Some(numeric) = numeric_primitive_type(repr) {
            return Some(render_type(&numeric));
        }
        if matches!(repr, "Bool" | "Char" | "String" | "()") {
            return Some(repr.to_string());
        }
        if repr.starts_with("dyn ") {
            return self.parse_type_repr(repr, span).map(|ty| render_type(&ty));
        }
        let base = base_type_name(repr);
        let args = extract_generic_args(repr)
            .unwrap_or_default()
            .iter()
            .map(|arg| self.type_text(arg, span))
            .collect::<Option<Vec<_>>>()?;
        let (kind, expected) = if base == TUPLE_INTERNAL_NAME {
            ("tuple", args.len())
        } else if base == "Fn" {
            ("Fn", args.len().max(1))
        } else if matches!(base, "Async" | "Ref" | "RefMut") {
            (base, 1)
        } else if let Some(template) = self.visible_struct_template(base) {
            ("struct", template.generics.len())
        } else if let Some(template) = self.visible_enum_template(base) {
            ("enum", template.generics.len())
        } else {
            return None;
        };
        if args.len() != expected {
            self.diagnostics.push(Diagnostic::error(
                "E5019",
                format!(
                    "generic arity mismatch for {kind} '{base}': expected {expected}, found {}",
                    args.len()
                ),
                self.file,
                span,
            ));
            return None;
        }
        Some(render_applied_type_from_parts(base, &args))
    }

    /// The parameter types and the return type of the function type `repr`.
    pub(super) fn fn_layout(
        &mut self,
        repr: &str,
        span: crate::span::Span,
    ) -> Option<FnLayoutType> {
        let mut params = extract_generic_args(repr)?
            .iter()
            .map(|text| self.parse_type_repr(text, span))
            .collect::<Option<Vec<_>>>()?;
        let ret = Box::new(params.pop()?);
        Some(FnLayoutType {
            repr: repr.to_string(),
            params,
            ret,
        })
    }

    pub(super) fn string_literal(&mut self, s: &str, fctx: &mut FnCtx) -> Value {
        // The characters follow the header of a counted block whose count is
        // negative: the runtime never counts or frees it.
        let id = self.string_counter;
        self.string_counter += 1;
        let name = format!("@.str.{}", id);
        let (bytes, len_with_nul) = escape_c_string_bytes(s);
        let len = len_with_nul.saturating_sub(1) as i64;
        let const_text = format!(
            "{name} = private unnamed_addr constant {{ i64, i64, [{len_with_nul} x i8] }} {{ i64 -1, i64 0, [{len_with_nul} x i8] c\"{bytes}\" }}"
        );
        self.globals.push(const_text);

        let ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {ptr} = getelementptr inbounds {{ i64, i64, [{len_with_nul} x i8] }}, {{ i64, i64, [{len_with_nul} x i8] }}* {name}, i64 0, i32 2, i64 0"
        ));

        let ty = LType::String;
        let reg0 = self.new_temp();
        fctx.lines.push(format!(
            "  {} = insertvalue {} undef, i8* {}, 0",
            reg0,
            llvm_type(&ty),
            ptr
        ));
        let reg1 = self.new_temp();
        fctx.lines.push(format!(
            "  {} = insertvalue {} {}, i64 {}, 1",
            reg1,
            llvm_type(&ty),
            reg0,
            len
        ));
        let reg2 = self.new_temp();
        fctx.lines.push(format!(
            "  {} = insertvalue {} {}, i64 {}, 2",
            reg2,
            llvm_type(&ty),
            reg1,
            len
        ));
        fctx.mem.literals.insert(reg2.clone());
        Value {
            ty,
            repr: Some(reg2),
        }
    }

    pub(super) fn alloc_entry_slot(&mut self, ty: &LType, fctx: &mut FnCtx) -> String {
        self.alloc_entry_slot_llvm(&llvm_slot_type(ty), fctx)
    }

    /// An `alloca` of the LLVM type `llvm_ty` in the function's entry block,
    /// so a slot used inside a loop does not grow the stack per iteration.
    pub(super) fn alloc_entry_slot_llvm(&mut self, llvm_ty: &str, fctx: &mut FnCtx) -> String {
        let ptr = self.new_temp();
        let line = format!("  {} = alloca {}", ptr, llvm_ty);
        let mut insert_at = 1usize;
        while insert_at < fctx.lines.len() {
            let text = fctx.lines[insert_at].trim_start();
            if !text.starts_with('%') || !text.contains("alloca") {
                break;
            }
            insert_at += 1;
        }
        fctx.lines.insert(insert_at, line);
        ptr
    }

    pub(super) fn string_parts(
        &mut self,
        value: &Value,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<(String, String, String)> {
        if value.ty != LType::String {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                "expected String value in codegen string ABI path",
                self.file,
                span,
            ));
            return None;
        }
        let repr = value
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&value.ty));
        let ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, 0",
            ptr,
            llvm_type(&value.ty),
            repr
        ));
        let repr = value
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&value.ty));
        let len = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, 1",
            len,
            llvm_type(&value.ty),
            repr
        ));
        let repr = value
            .repr
            .clone()
            .unwrap_or_else(|| default_value(&value.ty));
        let cap = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, 2",
            cap,
            llvm_type(&value.ty),
            repr
        ));
        Some((ptr, len, cap))
    }

    pub(super) fn bytes_data_value(
        &mut self,
        value: &Value,
        context: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let LType::Struct(layout) = &value.ty else {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("{context} expects Bytes"),
                self.file,
                span,
            ));
            return None;
        };
        if !base_type_name(&layout.repr).ends_with("Bytes")
            || layout.fields.len() != 1
            || layout.fields[0].name != "data"
            || layout.fields[0].ty != LType::String
        {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("{context} expects Bytes"),
                self.file,
                span,
            ));
            return None;
        }
        let data_reg = self.new_temp();
        fctx.lines.push(format!(
            "  {} = extractvalue {} {}, 0",
            data_reg,
            llvm_type(&value.ty),
            value
                .repr
                .clone()
                .unwrap_or_else(|| default_value(&value.ty))
        ));
        Some(Value {
            ty: LType::String,
            repr: Some(data_reg),
        })
    }

    pub(super) fn bytes_parts(
        &mut self,
        value: &Value,
        context: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<(String, String, String)> {
        let data = self.bytes_data_value(value, context, span, fctx)?;
        self.string_parts(&data, span, fctx)
    }

    pub(super) fn build_bytes_value_from_data(
        &mut self,
        bytes_ty: &LType,
        data_value: Value,
        context: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let LType::Struct(layout) = bytes_ty else {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("{context} expects Bytes payload"),
                self.file,
                span,
            ));
            return None;
        };
        if !base_type_name(&layout.repr).ends_with("Bytes")
            || layout.fields.len() != 1
            || layout.fields[0].name != "data"
            || layout.fields[0].ty != LType::String
        {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!("{context} expects Bytes payload"),
                self.file,
                span,
            ));
            return None;
        }
        self.build_struct_value(layout, &[data_value], span, fctx)
    }

    pub(super) fn span_line_col(&self, span: crate::span::Span) -> (u64, u64) {
        // Spans are byte offsets into the file of the function being
        // generated, and the source map is the entry file's. A function from
        // another module (std, or another file of the package) has no line
        // here, so it reports none instead of a wrong one.
        if !self.generating_entry_file_function() {
            return (0, 0);
        }
        if let Some(source_map) = &self.source_map {
            source_map.line_col(span.start)
        } else {
            (0, 0)
        }
    }

    fn generating_entry_file_function(&self) -> bool {
        let Some(module) = self.current_type_module() else {
            return true;
        };
        let entry = self
            .resolution
            .and_then(|resolution| resolution.entry_module.as_deref())
            .unwrap_or("<root>");
        module == entry || module == "<root>"
    }

    pub(super) fn emit_panic_call(
        &mut self,
        ptr: &str,
        len: &str,
        cap: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) {
        let (line, column) = self.span_line_col(span);
        let outer = self.note_place(span.start, fctx);
        fctx.lines.push(format!(
            "  call void @aic_rt_panic(i8* {}, i64 {}, i64 {}, i64 {}, i64 {})",
            ptr, len, cap, line, column
        ));
        fctx.set_place(outer);
    }

    pub(super) fn flush_deferred_fn_defs(&mut self) {
        if self.deferred_fn_defs.is_empty() {
            return;
        }
        for def in self.deferred_fn_defs.drain(..) {
            self.out.extend(def);
            self.out.push(String::new());
        }
    }

    pub(super) fn new_temp(&mut self) -> String {
        let n = self.temp_counter;
        self.temp_counter += 1;
        format!("%t{}", n)
    }

    pub(super) fn new_label(&mut self, prefix: &str) -> String {
        let n = self.label_counter;
        self.label_counter += 1;
        format!("{}_{}", prefix, n)
    }
}

/// The node of `name` in its first place in `pattern`. The ownership pass knows
/// a name in an or-pattern by it.
pub(super) fn binding_node(pattern: &ir::Pattern, name: &str, node: ir::NodeId) -> ir::NodeId {
    fn find(pattern: &ir::Pattern, wanted: &str) -> Option<ir::NodeId> {
        match &pattern.kind {
            ir::PatternKind::Var(name) => (name == wanted).then_some(pattern.node),
            ir::PatternKind::Binding {
                name,
                pattern: inner,
            } => {
                if name == wanted {
                    return Some(pattern.node);
                }
                find(inner, wanted)
            }
            ir::PatternKind::Or { patterns } | ir::PatternKind::Variant { args: patterns, .. } => {
                patterns.iter().find_map(|pattern| find(pattern, wanted))
            }
            ir::PatternKind::Struct { fields, .. } => {
                let mut patterns = fields.iter().map(|field| &field.pattern);
                patterns.find_map(|pattern| find(pattern, wanted))
            }
            _ => None,
        }
    }
    find(pattern, name).unwrap_or(node)
}
