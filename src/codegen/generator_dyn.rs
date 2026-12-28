//! Trait objects of a trait with supertraits.
//!
//! The table of a `dyn Solid` for `Cube` has the functions of the methods of `Solid`
//! first, then those of all its supertraits. After them it has the tables of the
//! supertraits that can be a `dyn` type themselves. So a `dyn Solid` becomes a
//! `dyn Shape` without a new box: the value keeps its box and gets the other table.

use super::*;
use crate::core_traits::CoreTrait;

/// Makes a method of a core trait for a type that has the trait without an `impl`
/// (`std/traits.aic`).
const BUILT_IN_METHOD_PREFIX: &str = "aic_trait_object_";

impl Generator<'_> {
    /// An immutable trait object constructed here can keep the receiver in
    /// this frame if the next statement only calls a method on it and this is
    /// its last use. Keep the same wrapper, table and call, including unwinding.
    /// Only small, plain receivers are eligible. There is no owner to move
    /// into the object, and the wrapper loads a copy to pass by value.
    pub(super) fn can_borrow_receiver(
        &mut self,
        block: &ir::Block,
        index: usize,
        trait_name: &str,
        concrete: &LType,
        fctx: &FnCtx,
    ) -> bool {
        let ir::Stmt::Let {
            name,
            mutable: false,
            pattern: None,
            expr,
            span,
            ..
        } = &block.stmts[index]
        else {
            return false;
        };
        let LType::Struct(layout) = concrete else {
            return false;
        };
        let scalar = |ty: &LType| {
            is_integral_type(ty) || is_float_type(ty) || matches!(ty, LType::Bool | LType::Char)
        };
        if fctx.async_poll_ctx.is_some()
            || self.program.ownership.counts_every_copy
            || !matches!(expr.kind, ir::ExprKind::StructInit { .. })
            || self.type_has_shared(concrete)
            || layout.fields.len() > 4
            || !layout.fields.iter().all(|field| scalar(&field.ty))
        {
            return false;
        }
        let next = match block.stmts.get(index + 1) {
            Some(ir::Stmt::Let { expr, .. } | ir::Stmt::Expr { expr, .. }) => Some(expr),
            Some(ir::Stmt::Return { expr, .. }) => expr.as_ref(),
            None => block.tail.as_deref(),
            _ => None,
        };
        let Some(ir::ExprKind::Call {
            callee,
            symbol: None,
            args,
            ..
        }) = next.map(|e| &e.kind)
        else {
            return false;
        };
        let ir::ExprKind::FieldAccess { base, field } = &callee.kind else {
            return false;
        };
        if !matches!(&base.kind, ir::ExprKind::Var(receiver) if receiver == name)
            || !self
                .last_uses
                .of_expr(base.node)
                .is_some_and(|last| !last.after_operands)
            || args.iter().any(|arg| match &arg.kind {
                ir::ExprKind::Int(..)
                | ir::ExprKind::Float(..)
                | ir::ExprKind::Bool(_)
                | ir::ExprKind::Char(_) => false,
                ir::ExprKind::Var(other) => other == name,
                _ => true,
            })
        {
            return false;
        }
        let Some(info) = self.ensure_dyn_trait_info(trait_name, *span) else {
            return false;
        };
        let Some(&slot) = info.method_index.get(method_base_name(field)) else {
            return false;
        };
        let method = &info.methods[slot];
        if !method.other_args.is_empty()
            || method.modes.first() != Some(&ParamMode::Use)
            || args.len() != method.params.len()
            || !method.params.iter().all(scalar)
            || !(scalar(&method.ret) || method.ret == LType::Unit)
        {
            return false;
        }
        // Require a concrete, ordinary function with precisely this receiver
        // ABI. A generic or foreign impl can still use the counted path.
        let key = crate::typecheck::impl_type_key(&layout.repr);
        let Some((target, types)) = self
            .program
            .trait_method_impls
            .get(&method.symbol)
            .and_then(|impls| impls.find_with_types(&[key]))
        else {
            return false;
        };
        types.is_empty()
            && self.fn_sigs_by_symbol.get(&target).is_some_and(|sig| {
                !sig.is_extern
                    && !sig.is_intrinsic
                    && sig.params.first() == Some(concrete)
                    && sig.params[1..] == method.params
                    && sig.ret == method.ret
                    && self.modes_of_symbol(target).first() == Some(&ParamMode::Use)
            })
    }

    /// `def` and its supertraits, with what `Self` and their type parameters stand
    /// for.
    pub(super) fn traits_of_dyn(
        &self,
        def: &ir::TraitDef,
    ) -> Vec<(ir::TraitDef, ir::TraitRef, BTreeMap<String, String>)> {
        let own = ir::TraitRef {
            name: def.name.clone(),
            args: vec!["Self".to_string()],
        };
        let supertraits = self.program.dyn_supertraits.get(&def.name);
        let all = std::iter::once(&own).chain(supertraits.into_iter().flatten());
        let traits = all.filter_map(|of| {
            let def = self.program.items.iter().find_map(|item| match item {
                ir::Item::Trait(def) if def.name == of.name => Some(def),
                _ => None,
            })?;
            let params = def.generics.iter().map(|it| it.name.clone());
            let names = params.zip(of.args.iter().cloned()).collect();
            Some((def.clone(), of.clone(), names))
        });
        traits.collect()
    }

    /// The LLVM name of the function that runs for the method on a value of type
    /// `concrete`.
    pub(super) fn dyn_method_function(
        &mut self,
        method: &DynTraitMethodInfo,
        concrete: &LType,
        span: crate::span::Span,
    ) -> Option<String> {
        let concrete = render_type(concrete);
        let types: Vec<_> = (std::iter::once(&concrete).chain(&method.other_args))
            .map(|ty| crate::typecheck::impl_type_key(ty))
            .collect();
        let impls = self.program.trait_method_impls.get(&method.symbol)?;
        let chosen = match impls.find_with_types(&types) {
            Some((symbol, types)) => ir::CallTypeArgs::of(symbol, types),
            None => ir::CallTypeArgs::of(self.built_in_method(&method.name)?, vec![concrete]),
        };
        self.method_llvm_name(&chosen, span)
    }

    /// The LLVM name of the method with these type arguments of its own.
    pub(super) fn method_llvm_name(
        &mut self,
        method: &ir::CallTypeArgs,
        span: crate::span::Span,
    ) -> Option<String> {
        if method.types.is_empty() {
            return self.fn_llvm_names.get(&method.callee).cloned();
        }
        let instance = self.instance_with_type_args(method, span)?;
        Some(mangle(&instance.mangled))
    }

    /// The function of `std` that calls the built-in method `name` of a core
    /// trait.
    fn built_in_method(&self, name: &str) -> Option<ir::SymbolId> {
        let core = CoreTrait::from_method(name)?;
        let wanted = format!("{BUILT_IN_METHOD_PREFIX}{name}");
        self.program.items.iter().find_map(|item| match item {
            ir::Item::Function(func) if func.name == wanted => {
                let module = self.function_modules_by_symbol.get(&func.symbol)?;
                (module == core.module()).then_some(func.symbol)
            }
            _ => None,
        })
    }

    /// Whether a `dyn` value of the trait `found` can become one of the trait
    /// `expected`.
    pub(super) fn is_dyn_supertrait(&self, expected: &str, found: &str) -> bool {
        let supertraits = self.program.dyn_supertraits.get(method_base_name(found));
        let mut supertraits = supertraits.into_iter().flatten();
        supertraits.any(|it| it.name == method_base_name(expected))
    }

    /// The `dyn` value as one of the supertrait `wanted` of its trait `found`.
    pub(super) fn gen_dyn_upcast(
        &mut self,
        value: Value,
        found: &str,
        wanted: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let info = self.ensure_dyn_trait_info(found, span)?;
        let index = info.supertraits.iter().position(|it| it == wanted)?;
        let value = self.own_value(value, fctx);
        let llvm_ty = llvm_type(&value.ty);
        let repr = value.repr?;
        let [table, entries, entry, wanted_table, out] = [(); 5].map(|()| self.new_temp());
        fctx.lines
            .push(format!("  {table} = extractvalue {llvm_ty} {repr}, 1"));
        self.panic_if_empty(&table, span, fctx);
        fctx.lines.extend([
            format!("  {entries} = bitcast i8* {table} to i8**"),
            format!(
                "  {entry} = getelementptr i8*, i8** {entries}, i64 {}",
                info.methods.len() + index
            ),
            format!("  {wanted_table} = load i8*, i8** {entry}"),
            format!("  {out} = insertvalue {llvm_ty} {repr}, i8* {wanted_table}, 1"),
        ]);
        let value = Value {
            ty: LType::DynTrait(wanted.to_string()),
            repr: Some(out),
        };
        Some(self.temp_value(value, fctx))
    }
}
