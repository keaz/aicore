//! Place assignment: `p.x = v`, `p.a.0 = v`, `v[i] = x`, `v[i].x = y` and
//! `self.n = v` in `&mut self` methods.
//!
//! An assignment walks the path by address and replaces the value it ends
//! at: a struct or tuple level is a field address, and a `Vec` level is the
//! address of the element in a buffer that belongs to this value alone
//! (`aic_rt_vec_element_mut` copies the buffer first when another value
//! shares it, which keeps `Vec` value semantics). For a `&mut self` receiver
//! the root is the caller's storage, so the update is visible to the caller.
//!
//! Evaluation order: index expressions (already bound to hidden locals by
//! the IR builder), then the right-hand side, then the store. A changed
//! struct whose type declares an invariant is checked again through the
//! struct's invariant helper, which panics with the contract metadata.

use super::*;

/// Names and symbols of the functions and impl methods with a `&mut self`
/// receiver.
pub(super) fn collect_mutable_receiver_fns(
    program: &ir::Program,
) -> (BTreeSet<String>, BTreeSet<ir::SymbolId>) {
    let has_mutable_receiver =
        |func: &ir::Function| func.params.first().is_some_and(|p| p.mutable_receiver);
    let mut names = BTreeSet::new();
    let mut symbols = BTreeSet::new();
    let mut record = |func: &ir::Function| {
        if has_mutable_receiver(func) {
            names.insert(func.name.clone());
            symbols.insert(func.symbol);
        }
    };
    for item in &program.items {
        match item {
            ir::Item::Function(func) => record(func),
            ir::Item::Impl(impl_def) => impl_def.methods.iter().for_each(&mut record),
            _ => {}
        }
    }
    (names, symbols)
}

/// Prefix of the helper that checks a struct invariant and rebuilds the
/// value; see `contracts::lower_runtime_asserts`.
const INVARIANT_HELPER_PREFIX: &str = "__aic_invariant_ctor_";

impl<'a> Generator<'a> {
    /// Address of a place expression rooted in a local (`x`, `x.a.b`), with
    /// its type. Returns `None` for any other expression.
    fn place_address(&mut self, expr: &ir::Expr, fctx: &mut FnCtx) -> Option<(String, LType)> {
        match &expr.kind {
            ir::ExprKind::Var(name) => {
                let local = find_local(&fctx.vars, name)?;
                Some((self.local_ptr(&local, fctx), local.ty))
            }
            ir::ExprKind::FieldAccess { base, field } => {
                let (base_ptr, base_ty) = self.place_address(base, fctx)?;
                let LType::Struct(layout) = &base_ty else {
                    return None;
                };
                let (index, field_layout) = layout
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, info)| info.name == *field)?;
                let ptr = self.new_temp();
                fctx.lines.push(format!(
                    "  {} = getelementptr inbounds {}, {}* {}, i32 0, i32 {}",
                    ptr,
                    llvm_type(&base_ty),
                    llvm_type(&base_ty),
                    base_ptr,
                    index
                ));
                Some((ptr, field_layout.ty.clone()))
            }
            _ => None,
        }
    }

    /// Emits `base.method(args)` when `base` is a place and `method` takes
    /// `&mut self`: the method receives the place's address, so its updates
    /// land in the caller's binding. Returns `None` when this does not
    /// apply and the ordinary method call path should run. `symbol` is the
    /// checker's resolution of the method call.
    pub(super) fn gen_mutable_receiver_method_call(
        &mut self,
        base: &ir::Expr,
        method: &str,
        args: &[ir::Expr],
        symbol: Option<ir::SymbolId>,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        let ty = self.place_type_without_codegen(base, fctx)?;
        let (name, symbol) = self.mutable_receiver_method(&ty, method, symbol)?;
        let (ptr, ty) = self.place_address(base, fctx)?;
        let loaded = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load {}, {}* {}",
            loaded,
            llvm_type(&ty),
            llvm_type(&ty),
            ptr
        ));
        self.track_receiver(base, &loaded, fctx);
        let mut values = Vec::with_capacity(args.len() + 1);
        values.push(Value {
            ty,
            repr: Some(loaded),
        });
        for arg in args {
            let Some(value) = self.gen_expr(arg, fctx) else {
                return Some(None);
            };
            values.push(value);
        }
        Some(self.gen_named_function_call_with_receiver(
            &name,
            symbol,
            values,
            Some(ptr),
            span,
            fctx,
        ))
    }

    /// Emits `Type::method(receiver, args)` for a `&mut self` method: the
    /// receiver's address is passed when it is a place, so the update lands
    /// in the caller's binding. Returns `None` for other functions.
    /// `symbol` is the checker's resolution of the call.
    pub(super) fn gen_mutable_receiver_function_call(
        &mut self,
        name: &str,
        symbol: Option<ir::SymbolId>,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        let symbol = self.callee_symbol(name, symbol);
        if !self.has_mutable_receiver(name, symbol) {
            return None;
        }
        let (receiver_arg, rest) = args.split_first()?;
        let mut values = Vec::with_capacity(args.len());
        let storage = match self.place_address(receiver_arg, fctx) {
            Some((ptr, ty)) => {
                let loaded = self.new_temp();
                fctx.lines.push(format!(
                    "  {} = load {}, {}* {}",
                    loaded,
                    llvm_type(&ty),
                    llvm_type(&ty),
                    ptr
                ));
                self.track_receiver(receiver_arg, &loaded, fctx);
                values.push(Value {
                    ty,
                    repr: Some(loaded),
                });
                Some(ptr)
            }
            None => {
                let Some(value) = self.gen_expr(receiver_arg, fctx) else {
                    return Some(None);
                };
                values.push(value);
                None
            }
        };
        for arg in rest {
            let Some(value) = self.gen_expr(arg, fctx) else {
                return Some(None);
            };
            values.push(value);
        }
        Some(self.gen_named_function_call_with_receiver(name, symbol, values, storage, span, fctx))
    }

    /// Records that `repr` was read from the place `expr`, the receiver of a
    /// `&mut self` method.
    fn track_receiver(&mut self, expr: &ir::Expr, repr: &str, fctx: &mut FnCtx) {
        let mut fields = Vec::new();
        let mut base = expr;
        while let ir::ExprKind::FieldAccess { base: inner, field } = &base.kind {
            fields.push(field);
            base = inner;
        }
        let ir::ExprKind::Var(name) = &base.kind else {
            return;
        };
        let Some(local) = find_local(&fctx.vars, name) else {
            return;
        };
        let mut path = Vec::with_capacity(fields.len());
        let mut ty = &local.ty;
        for field in fields.into_iter().rev() {
            let LType::Struct(layout) = ty else {
                return;
            };
            let position = layout.fields.iter().position(|info| info.name == *field);
            let Some(index) = position else {
                return;
            };
            path.push(index);
            ty = &layout.fields[index].ty;
        }
        fctx.mem.track_place(repr, local.clone(), path);
    }

    /// Type of a place expression rooted in a local, computed without
    /// emitting code.
    fn place_type_without_codegen(&self, expr: &ir::Expr, fctx: &FnCtx) -> Option<LType> {
        match &expr.kind {
            ir::ExprKind::Var(name) => find_local(&fctx.vars, name).map(|local| local.ty),
            ir::ExprKind::FieldAccess { base, field } => {
                let LType::Struct(layout) = self.place_type_without_codegen(base, fctx)? else {
                    return None;
                };
                layout
                    .fields
                    .iter()
                    .find(|info| info.name == *field)
                    .map(|info| info.ty.clone())
            }
            _ => None,
        }
    }

    /// The `Type::method` name, and the checker's symbol when it names that
    /// method, of a `&mut self` method called on a value of type `ty`, when
    /// there is one.
    fn mutable_receiver_method(
        &self,
        ty: &LType,
        method: &str,
        symbol: Option<ir::SymbolId>,
    ) -> Option<(String, Option<ir::SymbolId>)> {
        let repr = match ty {
            LType::Struct(layout) => &layout.repr,
            LType::Enum(layout) => &layout.repr,
            _ => return None,
        };
        let name = format!("{}::{}", base_type_name(repr), method);
        let symbol = self.callee_symbol(&name, symbol);
        self.has_mutable_receiver(&name, symbol)
            .then_some((name, symbol))
    }

    pub(super) fn gen_place_assign(
        &mut self,
        target: &str,
        path: &[ir::PlaceProjection],
        op: Option<BinOp>,
        expr: &ir::Expr,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) {
        let Some(local) = find_local(&fctx.vars, target) else {
            self.diagnostics.push(Diagnostic::error(
                "E5001",
                format!("unknown local variable '{target}' during assignment codegen"),
                self.file,
                span,
            ));
            return;
        };
        let Some(place_ty) = self.place_ltype(&local.ty, path, target) else {
            return;
        };
        let Some(value) = self.gen_expr_with_expected(expr, Some(&place_ty), fctx) else {
            return;
        };
        if fctx.terminated {
            return;
        }
        let value = match op {
            None => value,
            Some(op) => {
                // `place op= expr`: the right-hand side is evaluated first,
                // then the place is read and combined with it.
                let Some(current) = self.read_place(&local, path, fctx) else {
                    return;
                };
                let divisor = if matches!(op, BinOp::Div | BinOp::Mod) {
                    divisor_facts::divisor_fact(expr, &fctx.divisor_facts)
                } else {
                    DivisorFact::Unknown
                };
                let lhs = if path.is_empty() {
                    OverflowOperand::Local(target)
                } else {
                    OverflowOperand::Unknown
                };
                let proven = current.ty == value.ty
                    && self.arith_overflow_proven(op, lhs, expr, &current.ty, fctx);
                let Some(combined) =
                    self.gen_binary(op, current, value, divisor, proven, fctx, span)
                else {
                    return;
                };
                combined
            }
        };
        let Some(value) = self.coerce_value_to_expected(value, &place_ty, span, fctx) else {
            return;
        };
        if value.ty != place_ty {
            self.diagnostics.push(Diagnostic::error(
                "E5007",
                format!(
                    "assignment codegen type mismatch for '{}': expected '{}', found '{}'",
                    ir::render_place(target, path),
                    render_type(&place_ty),
                    render_type(&value.ty)
                ),
                self.file,
                span,
            ));
            return;
        }

        let value = self.own_value(value, fctx);
        let ptr = self.local_ptr(&local, fctx);
        self.assign_at(&ptr, &local.ty, path, &value, span, fctx);
        fctx.mem.empty_slots.remove(&local.ptr);
    }

    /// Current value of the place `local.path`.
    fn read_place(
        &mut self,
        local: &Local,
        path: &[ir::PlaceProjection],
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let ptr = self.local_ptr(local, fctx);
        let reg = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load {}, {}* {}",
            reg,
            llvm_type(&local.ty),
            llvm_type(&local.ty),
            ptr
        ));
        let mut current = Value {
            ty: local.ty.clone(),
            repr: Some(reg),
        };
        for projection in path {
            current = match projection {
                ir::PlaceProjection::Field { name, span } => {
                    let (index, field_ty) = self.place_field(&current.ty, name, "place", *span)?;
                    let field = self.new_temp();
                    fctx.lines.push(format!(
                        "  {} = extractvalue {} {}, {}",
                        field,
                        llvm_type(&current.ty),
                        current
                            .repr
                            .clone()
                            .unwrap_or_else(|| default_value(&current.ty)),
                        index
                    ));
                    Value {
                        ty: field_ty,
                        repr: Some(field),
                    }
                }
                ir::PlaceProjection::Index { binding, span } => {
                    let index = self.load_place_index(binding, *span, fctx)?;
                    let (elem_ty, _, _) =
                        self.vec_element_info(&current.ty, "index assignment", *span)?;
                    self.vec_element_or_panic(&current, &index, &elem_ty, *span, fctx)?
                }
            };
        }
        Some(current)
    }

    /// Loads the hidden `Int` binding that holds a place index.
    fn load_place_index(
        &mut self,
        binding: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<String> {
        let Some(index_local) = find_local(&fctx.vars, binding) else {
            self.diagnostics.push(Diagnostic::error(
                "E5001",
                "missing index binding during place assignment codegen",
                self.file,
                span,
            ));
            return None;
        };
        if index_local.ty != LType::Int {
            self.diagnostics.push(Diagnostic::error(
                "E5011",
                format!(
                    "Vec index must be Int, found '{}'",
                    render_type(&index_local.ty)
                ),
                self.file,
                span,
            ));
            return None;
        }
        let index = self.new_temp();
        fctx.lines
            .push(format!("  {} = load i64, i64* {}", index, index_local.ptr));
        Some(index)
    }

    /// LLVM type of the place `target.path`, or `None` after reporting.
    fn place_ltype(
        &mut self,
        root_ty: &LType,
        path: &[ir::PlaceProjection],
        target: &str,
    ) -> Option<LType> {
        let mut current = root_ty.clone();
        for projection in path {
            current = match projection {
                ir::PlaceProjection::Field { name, span } => {
                    let (_, field_ty) = self.place_field(&current, name, target, *span)?;
                    field_ty
                }
                ir::PlaceProjection::Index { span, .. } => {
                    let (elem_ty, _, _) =
                        self.vec_element_info(&current, "index assignment", *span)?;
                    elem_ty
                }
            };
        }
        Some(current)
    }

    fn place_field(
        &mut self,
        ty: &LType,
        name: &str,
        target: &str,
        span: crate::span::Span,
    ) -> Option<(usize, LType)> {
        let LType::Struct(layout) = ty else {
            self.diagnostics.push(Diagnostic::error(
                "E5005",
                format!(
                    "cannot assign to field '{}' under '{}': '{}' is not a struct",
                    name,
                    target,
                    render_type(ty)
                ),
                self.file,
                span,
            ));
            return None;
        };
        let Some((index, field)) = layout
            .fields
            .iter()
            .enumerate()
            .find(|(_, field)| field.name == name)
        else {
            self.diagnostics.push(Diagnostic::error(
                "E5005",
                format!("struct '{}' has no field '{}'", layout.repr, name),
                self.file,
                span,
            ));
            return None;
        };
        Some((index, field.ty.clone()))
    }

    /// Replaces the value at `path` inside the value of type `ty` at `ptr`
    /// with the owned `value`. Returns `None` after reporting an error.
    fn assign_at(
        &mut self,
        ptr: &str,
        ty: &LType,
        path: &[ir::PlaceProjection],
        value: &Value,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<()> {
        let Some((first, rest)) = path.split_first() else {
            self.emit_replace(ptr, value, ty, fctx);
            return Some(());
        };
        let llvm_ty = llvm_type(ty);
        match first {
            ir::PlaceProjection::Field {
                name,
                span: field_span,
            } => {
                let (index, field_ty) = self.place_field(ty, name, "place", *field_span)?;
                let field_ptr = self.new_temp();
                fctx.lines.push(format!(
                    "  {field_ptr} = getelementptr inbounds {llvm_ty}, {llvm_ty}* {ptr}, i32 0, i32 {index}"
                ));
                self.assign_at(&field_ptr, &field_ty, rest, value, span, fctx)?;
                self.recheck_struct_invariant(ptr, ty, span, fctx)
            }
            ir::PlaceProjection::Index {
                binding,
                span: index_span,
            } => {
                let index = self.load_place_index(binding, *index_span, fctx)?;
                let (elem_ty, _, _) = self.vec_element_info(ty, "index assignment", *index_span)?;
                self.emit_hold(value, fctx);
                let elem_ptr =
                    self.vec_element_storage(ptr, &llvm_ty, &index, &elem_ty, *index_span, fctx);
                self.assign_at(&elem_ptr, &elem_ty, rest, value, span, fctx)
            }
        }
    }

    /// Address of `vec[index]` for a write, where `ptr` points to the `Vec`.
    /// The `Vec` gets a buffer of its own first when it shares one. Panics
    /// when the index is out of bounds.
    fn vec_element_storage(
        &mut self,
        ptr: &str,
        vec_llvm: &str,
        index: &str,
        elem_ty: &LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> String {
        self.extern_decls.insert(
            "declare i8* @aic_rt_vec_element_mut(i8**, i64*, i64*, i64, i64, i8*)".to_string(),
        );
        let mut words = Vec::with_capacity(3);
        for field in 0..3 {
            let word = self.new_temp();
            fctx.lines.push(format!(
                "  {word} = getelementptr inbounds {vec_llvm}, {vec_llvm}* {ptr}, i32 0, i32 {field}"
            ));
            words.push(word);
        }
        let data = self.new_temp();
        fctx.lines
            .push(format!("  {data} = bitcast i64* {} to i8**", words[0]));
        let elem_size = self.vec_elem_size(elem_ty, fctx);
        let ops = self.elem_ops_operand(elem_ty);
        let element = self.new_temp();
        fctx.lines.push(format!(
            "  {element} = call i8* @aic_rt_vec_element_mut(i8** {data}, i64* {}, i64* {}, i64 {index}, i64 {elem_size}, i8* {ops})",
            words[1], words[2]
        ));
        let address = self.new_temp();
        fctx.lines
            .push(format!("  {address} = ptrtoint i8* {element} to i64"));
        self.panic_unless_in_bounds(&address, span, fctx);
        let typed = self.new_temp();
        fctx.lines.push(format!(
            "  {typed} = bitcast i8* {element} to {}*",
            llvm_slot_type(elem_ty)
        ));
        typed
    }

    /// Reads `vec[index]`, panicking when the index is out of bounds.
    fn vec_element_or_panic(
        &mut self,
        vec_value: &Value,
        index: &str,
        elem_ty: &LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let (ptr, len, cap) = self.vec_ptr_len_cap_i8(vec_value, span, fctx)?;
        let elem_size = self.vec_elem_size(elem_ty, fctx);
        let out_slot = self.alloc_entry_slot(elem_ty, fctx);
        let out_ptr = self.new_temp();
        fctx.lines.push(format!(
            "  {} = bitcast {}* {} to i8*",
            out_ptr,
            llvm_slot_type(elem_ty),
            out_slot
        ));
        let found = self.new_temp();
        fctx.lines.push(format!(
            "  {found} = call i64 @aic_rt_vec_get(i8* {ptr}, i64 {len}, i64 {cap}, i64 {index}, i64 {elem_size}, i8* {out_ptr})"
        ));
        self.panic_unless_in_bounds(&found, span, fctx);
        let loaded = self.new_temp();
        fctx.lines.push(format!(
            "  {} = load {}, {}* {}",
            loaded,
            llvm_slot_type(elem_ty),
            llvm_slot_type(elem_ty),
            out_slot
        ));
        Some(Value {
            ty: elem_ty.clone(),
            repr: Some(loaded),
        })
    }

    /// Branches to a panic when the runtime status `status` is 0.
    fn panic_unless_in_bounds(&mut self, status: &str, span: crate::span::Span, fctx: &mut FnCtx) {
        let ok = self.new_temp();
        fctx.lines.push(format!("  {ok} = icmp ne i64 {status}, 0"));
        let fail_label = self.new_label("place_index_oob");
        let ok_label = self.new_label("place_index_ok");
        fctx.lines.push(format!(
            "  br i1 {ok}, label %{ok_label}, label %{fail_label}"
        ));
        fctx.lines.push(format!("{fail_label}:"));
        self.emit_static_panic(
            "index_out_of_bounds{op:assign,type:Vec}: Vec index is out of bounds in assignment",
            span,
            fctx,
        );
        fctx.lines.push(format!("{ok_label}:"));
        fctx.current_label = ok_label;
    }

    /// Runs the invariant helper on the changed struct at `ptr` when its type
    /// declares an invariant.
    fn recheck_struct_invariant(
        &mut self,
        ptr: &str,
        ty: &LType,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<()> {
        let LType::Struct(layout) = ty else {
            return Some(());
        };
        let helper = format!("{INVARIANT_HELPER_PREFIX}{}", base_type_name(&layout.repr));
        if !self.has_callable_name(&helper) {
            return Some(());
        }
        let llvm_ty = llvm_type(ty);
        let current = self.new_temp();
        fctx.lines
            .push(format!("  {current} = load {llvm_ty}, {llvm_ty}* {ptr}"));
        let mut fields = Vec::with_capacity(layout.fields.len());
        for (index, field) in layout.fields.iter().enumerate() {
            if field.ty == LType::Unit {
                fields.push(Value {
                    ty: LType::Unit,
                    repr: None,
                });
                continue;
            }
            let reg = self.new_temp();
            fctx.lines.push(format!(
                "  {reg} = extractvalue {llvm_ty} {current}, {index}"
            ));
            fields.push(Value {
                ty: field.ty.clone(),
                repr: Some(reg),
            });
        }
        // The invariant helper is generated by contract lowering after the
        // checker ran, so no checker symbol exists for this call. It returns a
        // second value with the same fields, which only served the check.
        let checked =
            self.gen_named_function_call_with_values(&helper, None, fields, span, fctx)?;
        let checked = self.own_value(checked, fctx);
        self.release_without_drop(checked, fctx);
        Some(())
    }
}
