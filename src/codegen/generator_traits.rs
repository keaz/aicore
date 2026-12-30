//! The functions of the core traits (`crate::core_traits`): equality, order,
//! hash, text and clone.
//!
//! Each trait gets one function for each type, made on first use, so a program
//! that compares nothing has none, and a type that contains itself needs no
//! special care. A function reads its operands: it keeps no reference to them
//! and never ends them.
//!
//! | Trait | Function |
//! |---|---|
//! | `Eq` | `i1 (T %v, T %w)` |
//! | `Ord` | `i64 (T %v, T %w)`, the result is -1, 0 or 1 |
//! | `Hash` | `i64 (T %v)` |
//! | `Debug` | `void (T %v, i8* %text)`, adds to a text of the runtime |
//! | `Clone` | `T (T %v)` |
//!
//! `==` on a type that contains itself works for a value of any depth. The
//! function of each `Box`, `Vec` or `Deque` on the way calls
//! `aic_rt_eq_step` in the runtime, which puts a comparison that is too deep
//! into a list. The other traits need an `impl` for such a type, so there the
//! program recurses itself.

use super::generator_map::MapPart;
use super::generator_memory::GlueKind;
use super::*;
use crate::core_traits::{built_in, BuiltIn, CoreTrait};

/// The start value of every hash.
const HASH_SEED: u64 = 0x243F_6A88_85A3_08D3;
/// Two seeds of the process for the hashes in maps, `aic_rt_map_seeds` in the
/// runtime.
const MAP_SEEDS: &str = "[2 x i64]* @aic_rt_map_seeds";
/// The text that `debug()` builds, `AicRtText` in the runtime.
pub(super) const TEXT_TYPE: &str = "{ i8*, i64, i64 }";

/// Who asks for a hash.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HashUse {
    /// The program. The hash is the same in every process.
    Program,
    /// A map. The hash has the seed of the process, see "The hashes of keys" in
    /// the runtime.
    Map,
}

/// `aic_rt_hash_mix` in the runtime computes the same.
const HASH_MIX: &str = "\
define internal i64 @aic_hash_mix(i64 %hash, i64 %value) {
entry:
  %both = xor i64 %hash, %value
  %a = add i64 %both, 11400714819323198485
  %b = mul i64 %a, 11400714819323198485
  %b_high = lshr i64 %b, 32
  %c = xor i64 %b, %b_high
  %d = mul i64 %c, 15485907386658061715
  %d_high = lshr i64 %d, 32
  %e = xor i64 %d, %d_high
  ret i64 %e
}";

/// The items of a `Vec`, or of a `Deque` in the order of its queue.
pub(super) struct Items {
    pub(super) ty: LType,
    pub(super) len: String,
    pub(super) ptr: String,
    /// Pointer and length of `front`, which holds its items in reverse.
    front: Option<(String, String)>,
}

fn is_deque_type(ty: &LType) -> bool {
    let LType::Struct(layout) = ty else {
        return false;
    };
    matches!(&layout.fields[..], [front, back]
        if front.name == "front" && back.name == "back"
            && generator_memory::is_vec_type(&front.ty) && front.ty == back.ty)
        && is_named(ty, "Deque")
}

pub(super) fn is_named(ty: &LType, name: &str) -> bool {
    let repr = match ty {
        LType::Struct(layout) => &layout.repr,
        LType::Enum(layout) => &layout.repr,
        _ => return false,
    };
    base_type_name(repr).rsplit('.').next() == Some(name)
}

/// The parts of a struct or tuple, with their index in the LLVM value.
pub(super) fn field_parts(layout: &StructLayoutType) -> Vec<(usize, LType)> {
    let fields = layout.fields.iter().enumerate();
    fields
        .map(|(index, field)| (index, field.ty.clone()))
        .collect()
}

/// The payloads of an enum by variant.
pub(super) fn payload_parts(layout: &EnumLayoutType) -> Vec<(usize, LType)> {
    let variants = layout.variants.iter().enumerate();
    variants
        .filter_map(|(index, variant)| Some((index, variant.payload.clone()?)))
        .collect()
}

pub(super) fn bool_value(repr: String) -> Value {
    Value {
        ty: LType::Bool,
        repr: Some(repr),
    }
}

pub(super) fn without_module(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

impl<'a> Generator<'a> {
    /// A call of the builtin of a core trait, such as `$eq(x, y)`.
    pub(super) fn gen_core_builtin(
        &mut self,
        core: CoreTrait,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        if core == CoreTrait::Display {
            return self.gen_display(args, span, fctx);
        }
        let value = self.gen_expr(args.first()?, fctx)?;
        match core {
            CoreTrait::Eq | CoreTrait::Ord => {
                let other = self.gen_expr_with_expected(args.get(1)?, Some(&value.ty), fctx)?;
                let result = self.gen_core_comparison(core, &value, other, span, fctx)?;
                if core == CoreTrait::Eq {
                    return Some(result);
                }
                let ty = self.type_of_module(core.module(), "Ordering", span)?;
                let repr = result.repr?;
                let (tag, wide, ordering) = (self.new_temp(), self.new_temp(), self.new_temp());
                fctx.lines.extend([
                    format!("  {wide} = add i64 {repr}, 1"),
                    format!("  {tag} = trunc i64 {wide} to i32"),
                    format!(
                        "  {ordering} = insertvalue {} zeroinitializer, i32 {tag}, 0",
                        llvm_type(&ty)
                    ),
                ]);
                Some(Value {
                    ty,
                    repr: Some(ordering),
                })
            }
            CoreTrait::Hash => {
                let repr = value.repr.unwrap_or_default();
                let hash = self.push_hash(&value.ty, &repr, &mut fctx.lines);
                Some(Value {
                    ty: LType::UInt64,
                    repr: Some(hash),
                })
            }
            CoreTrait::Display | CoreTrait::Debug => {
                let function = self.text_fn(CoreTrait::Debug, &value.ty);
                Some(self.gen_text_call(&function, &value, fctx))
            }
            CoreTrait::Serialize => {
                let result = "Result[JsonValue, JsonError]";
                let ty = self.type_of_module(core.module(), result, span)?;
                self.gen_to_json(&value, &ty, span, fctx)
            }
            CoreTrait::Deserialize | CoreTrait::Arbitrary => {
                self.refuse_core(core, &value.ty);
                None
            }
            CoreTrait::Clone => {
                if !self.clone_runs_code(&value.ty) {
                    return Some(self.share_value(value, fctx));
                }
                let repr = value.repr.clone()?;
                let copy = self.push_clone(&value.ty, &repr, &mut fctx.lines);
                let copy = Value {
                    ty: value.ty,
                    repr: Some(copy),
                };
                Some(self.temp_value(copy, fctx))
            }
        }
    }

    /// A type as the module `module` of `std` names it.
    fn type_of_module(
        &mut self,
        module: &str,
        repr: &str,
        span: crate::span::Span,
    ) -> Option<LType> {
        self.type_module_stack.push(module.to_string());
        let ty = self.parse_type_repr(repr, span);
        self.type_module_stack.pop();
        ty
    }

    /// A comparison operator on operands that are not numbers or strings.
    pub(super) fn gen_core_operator(
        &mut self,
        op: BinOp,
        lhs: &Value,
        rhs: Value,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let core = match op {
            BinOp::Eq | BinOp::Ne => CoreTrait::Eq,
            _ => CoreTrait::Ord,
        };
        let compared = self.gen_core_comparison(core, lhs, rhs, span, fctx)?;
        let compared = compared.repr?;
        let result = self.new_temp();
        fctx.lines.push(match op {
            BinOp::Eq => return Some(bool_value(compared)),
            BinOp::Ne => format!("  {result} = xor i1 {compared}, true"),
            BinOp::Lt => format!("  {result} = icmp slt i64 {compared}, 0"),
            BinOp::Le => format!("  {result} = icmp sle i64 {compared}, 0"),
            BinOp::Gt => format!("  {result} = icmp sgt i64 {compared}, 0"),
            _ => format!("  {result} = icmp sge i64 {compared}, 0"),
        });
        Some(bool_value(result))
    }

    /// `Bool` for `Eq`; for `Ord` an `Int` that is -1, 0 or 1.
    pub(super) fn gen_core_comparison(
        &mut self,
        core: CoreTrait,
        lhs: &Value,
        rhs: Value,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let ty = if core == CoreTrait::Eq {
            LType::Bool
        } else {
            LType::Int
        };
        if fctx.terminated {
            // An operand that never ends, such as `panic(..)`.
            let repr = Some(default_value(&ty));
            return Some(Value { ty, repr });
        }
        let rhs = if rhs.ty == lhs.ty {
            rhs
        } else {
            self.coerce_value_to_expected(rhs, &lhs.ty, span, fctx)?
        };
        if llvm_type(&rhs.ty) != llvm_type(&lhs.ty) {
            let message = format!(
                "cannot compare '{}' with '{}' in codegen",
                render_type(&lhs.ty),
                render_type(&rhs.ty)
            );
            self.diagnostics
                .push(Diagnostic::error("E5006", message, self.file, span));
            return None;
        }
        let left = slot_repr(lhs, &lhs.ty);
        let right = slot_repr(&rhs, &lhs.ty);
        let result = if core == CoreTrait::Eq {
            self.push_whole_eq(&lhs.ty, &left, &right, &mut fctx.lines)
        } else {
            self.push_cmp(&lhs.ty, &left, &right, &mut fctx.lines)
        };
        Some(Value {
            ty,
            repr: Some(result),
        })
    }

    /// The text of a value of a type with a `Display` impl.
    pub(super) fn gen_core_display(&mut self, value: &Value, fctx: &mut FnCtx) -> Option<Value> {
        let repr = slot_repr(value, &value.ty);
        let text = self.push_core_method(
            CoreTrait::Display,
            &value.ty,
            &[&repr],
            &llvm_type(&LType::String),
            &mut fctx.lines,
        )?;
        let text = Value {
            ty: LType::String,
            repr: Some(text),
        };
        Some(self.temp_value(text, fctx))
    }

    /// Calls the method of the program for values of `ty`, if there is one. A
    /// method that keeps its argument gets a reference of its own to the data.
    pub(super) fn push_core_method(
        &mut self,
        core: CoreTrait,
        ty: &LType,
        operands: &[&str],
        ret: &str,
        lines: &mut Vec<String>,
    ) -> Option<String> {
        let method = self.core_impl(core, ty)?;
        let name = self.method_llvm_name(&method, crate::span::Span::new(0, 0))?;
        let modes = self.modes_of_symbol(method.callee).to_vec();
        let llvm_ty = llvm_slot_type(ty);
        let mut args = Vec::new();
        for (index, operand) in operands.iter().enumerate() {
            let operand = if modes.get(index) == Some(&ParamMode::Use) {
                operand.to_string()
            } else {
                self.push_retain(ty, operand, lines)
            };
            args.push(format!("{llvm_ty} {operand}"));
        }
        let result = self.new_temp();
        lines.push(format!(
            "  {result} = call {ret} @{name}({})",
            args.join(", ")
        ));
        Some(result)
    }

    pub(super) fn core_impl(&self, core: CoreTrait, ty: &LType) -> Option<ir::CallTypeArgs> {
        let is_declared = matches!(ty, LType::Struct(_) | LType::Enum(_));
        let ty = is_declared.then(|| render_type(ty))?;
        self.program.core_impls.find(core, &ty)
    }

    /// The type of the result of a method that [`core_impl`](Self::core_impl) found.
    pub(super) fn core_impl_ret(&mut self, method: &ir::CallTypeArgs) -> Option<LType> {
        if method.types.is_empty() {
            let sig = self.fn_sigs_by_symbol.get(&method.callee);
            return sig.map(|sig| sig.ret.clone());
        }
        let instance = self.instance_with_type_args(method, crate::span::Span::new(0, 0))?;
        Some(instance.ret)
    }

    /// Whether values of `ty` have the trait. The checker has the same rules
    /// (`Checker::core_gap`). It decides for each use of a trait in the program; this
    /// is for what the generated code can do without the trait.
    pub(super) fn has_core_trait(&mut self, core: CoreTrait, ty: &LType) -> bool {
        self.has_trait(core.name(), Some(core), ty, &mut Vec::new())
    }

    /// `core` is the trait of `std.traits` with the name, unless the program declares
    /// a trait with it. `open` has the questions that this one is a part of.
    fn has_trait(
        &mut self,
        name: &str,
        core: Option<CoreTrait>,
        ty: &LType,
        open: &mut Vec<(String, String)>,
    ) -> bool {
        // Those two change nothing in the generated code.
        if matches!(name, "Send" | "Sync") {
            return true;
        }
        let repr = render_type(ty);
        let goal = (name.to_string(), repr.clone());
        if open.contains(&goal) {
            return core.is_some();
        }
        open.push(goal);
        let is_declared = core.is_none_or(|core| self.program.core_impls.declares(core));
        let written = match is_declared {
            true => self.written_impl_holds(name, &repr, open),
            false => None,
        };
        let holds = written.unwrap_or_else(|| {
            let Some(core) = core else {
                return false;
            };
            let args = extract_generic_args(&repr).unwrap_or_default();
            let base = match args.is_empty() {
                true => &repr,
                false => base_type_name(&repr),
            };
            let parts = match built_in(core, without_module(base)) {
                Some(BuiltIn::Yes) => return true,
                Some(BuiltIn::ByParts) => {
                    let span = crate::span::Span::new(0, 0);
                    let parts = args.iter().map(|arg| self.parse_type_repr(arg, span));
                    parts.collect::<Option<Vec<_>>>()
                }
                None if core == CoreTrait::Eq || self.is_derived(core, ty) => {
                    Some(self.parts_of(ty))
                }
                _ => None,
            };
            let has = |part: &LType| self.has_trait(name, Some(core), part, open);
            parts.is_some_and(|parts| parts.iter().all(has))
        });
        open.pop();
        holds
    }

    /// Whether the bounds of an `impl` of the trait for the type hold. `None` when no
    /// `impl` is for the type.
    fn written_impl_holds(
        &mut self,
        name: &str,
        ty: &str,
        open: &mut Vec<(String, String)>,
    ) -> Option<bool> {
        let key = crate::typecheck::impl_type_key(ty);
        let mut found = None;
        for item in &self.program.items {
            let ir::Item::Impl(def) = item else {
                continue;
            };
            let is_of_trait = without_module(&def.trait_name) == name;
            let [target] = def.trait_args[..] else {
                continue;
            };
            if def.is_inherent || !is_of_trait {
                continue;
            }
            let Some(types) = self
                .type_map
                .get(&target)
                .and_then(|target| crate::typecheck::types_of_impl(target, &def.generics, &key))
            else {
                continue;
            };
            let bounds = def.generics.iter().zip(types);
            let mut bounds =
                bounds.flat_map(|(param, ty)| param.bounds.iter().map(move |it| (it, ty.clone())));
            let holds = bounds.all(|(bound, ty)| {
                let ty = self.parse_type_repr(&ty, def.span);
                let name = without_module(bound);
                let core = CoreTrait::from_name(name)
                    .filter(|core| self.program.core_impls.declares(*core));
                ty.is_some_and(|ty| self.has_trait(name, core, &ty, open))
            });
            if holds {
                return Some(true);
            }
            found = Some(false);
        }
        found
    }

    /// The name of the function of `core` for `ty`.
    fn core_fn(&mut self, core: CoreTrait, ty: &LType) -> String {
        self.core_fn_for(core, ty, HashUse::Program)
    }

    /// `hash_use` counts for `Hash` only.
    fn core_fn_for(&mut self, core: CoreTrait, ty: &LType, hash_use: HashUse) -> String {
        let use_name = match hash_use {
            HashUse::Program => "",
            HashUse::Map => "map_",
        };
        let key = (core, format!("{use_name}{ty:?}"));
        if let Some(name) = self.core_fns.get(&key) {
            return name.clone();
        }
        let name = format!("aic_{use_name}{}_{}", core.method(), self.core_fns.len());
        self.core_fns.insert(key, name.clone());
        let llvm_ty = llvm_slot_type(ty);
        let (ret, params) = match core {
            CoreTrait::Eq => ("i1", format!("{llvm_ty} %v, {llvm_ty} %w")),
            CoreTrait::Ord => ("i64", format!("{llvm_ty} %v, {llvm_ty} %w")),
            CoreTrait::Hash => ("i64", format!("{llvm_ty} %v")),
            CoreTrait::Debug => ("void", format!("{llvm_ty} %v, i8* %text")),
            CoreTrait::Clone
            | CoreTrait::Display
            | CoreTrait::Serialize
            | CoreTrait::Deserialize
            | CoreTrait::Arbitrary => (llvm_ty.as_str(), format!("{llvm_ty} %v")),
        };
        let mut lines = vec![
            format!("define internal {ret} @{name}({params}) {{"),
            "entry:".to_string(),
        ];
        match core {
            CoreTrait::Eq if self.is_deep_step(ty) => self.push_deep_eq_body(ty, &name, &mut lines),
            CoreTrait::Eq => self.push_eq_body(ty, &mut lines),
            CoreTrait::Ord => self.push_cmp_body(ty, &mut lines),
            CoreTrait::Hash => self.push_hash_body(ty, hash_use, &mut lines),
            CoreTrait::Debug => self.push_debug_body(ty, &mut lines),
            CoreTrait::Clone | CoreTrait::Display => self.push_clone_body(ty, &mut lines),
            // They have functions of their own (`generator_json_write.rs`,
            // `generator_arbitrary.rs`).
            CoreTrait::Serialize | CoreTrait::Deserialize | CoreTrait::Arbitrary => {
                self.refuse_core(core, ty)
            }
        }
        lines.push("}".to_string());
        self.deferred_fn_defs.push(lines);
        name
    }

    pub(super) fn push_part(
        &mut self,
        ty: &LType,
        value: &str,
        index: usize,
        lines: &mut Vec<String>,
    ) -> String {
        let part = self.new_temp();
        lines.push(format!(
            "  {part} = extractvalue {} {value}, {index}",
            llvm_type(ty)
        ));
        part
    }

    // Eq

    pub(super) fn push_eq(
        &mut self,
        ty: &LType,
        lhs: &str,
        rhs: &str,
        lines: &mut Vec<String>,
    ) -> String {
        if *ty == LType::Unit {
            return "true".to_string();
        }
        let result = self.new_temp();
        let llvm_ty = llvm_type(ty);
        if *ty == LType::String {
            let order = self.push_string_order(lhs, rhs, lines);
            lines.push(format!("  {result} = icmp eq i64 {order}, 0"));
        } else if is_float_type(ty) {
            lines.push(format!("  {result} = fcmp oeq {llvm_ty} {lhs}, {rhs}"));
        } else if is_integral_type(ty) || matches!(ty, LType::Bool | LType::Char) {
            lines.push(format!("  {result} = icmp eq {llvm_ty} {lhs}, {rhs}"));
        } else {
            let function = self.core_fn(CoreTrait::Eq, ty);
            lines.push(format!(
                "  {result} = call i1 @{function}({llvm_ty} {lhs}, {llvm_ty} {rhs})"
            ));
        }
        result
    }

    /// `push_eq` for code outside of these functions. A comparison that an
    /// `impl Eq` makes while another one runs is complete when it returns.
    pub(super) fn push_whole_eq(
        &mut self,
        ty: &LType,
        lhs: &str,
        rhs: &str,
        lines: &mut Vec<String>,
    ) -> String {
        if !self.contains_recursive_type(ty) {
            return self.push_eq(ty, lhs, rhs, lines);
        }
        let name = format!("{}.whole", self.core_fn(CoreTrait::Eq, ty));
        let llvm_ty = llvm_slot_type(ty);
        if self
            .core_fns
            .insert((CoreTrait::Eq, name.clone()), name.clone())
            .is_none()
        {
            for call in ["suspend", "resume"] {
                self.extern_decls
                    .insert(format!("declare void @aic_rt_eq_{call}(i64*)"));
            }
            let mut body = vec![
                format!("define internal i1 @{name}({llvm_ty} %v, {llvm_ty} %w) {{"),
                "entry:".to_string(),
                "  %slot = alloca [2 x i64]".to_string(),
                "  %saved = getelementptr [2 x i64], [2 x i64]* %slot, i64 0, i64 0".to_string(),
                "  call void @aic_rt_eq_suspend(i64* %saved)".to_string(),
                unwind::own_call("%saved", "aic_rt_eq_resume", "i64* %saved"),
            ];
            let same = self.push_eq(ty, "%v", "%w", &mut body);
            body.extend([
                unwind::disown("%saved"),
                "  call void @aic_rt_eq_resume(i64* %saved)".to_string(),
                format!("  ret i1 {same}"),
                "}".to_string(),
            ]);
            self.deferred_fn_defs.push(body);
        }
        let result = self.new_temp();
        lines.push(format!(
            "  {result} = call i1 @{name}({llvm_ty} {lhs}, {llvm_ty} {rhs})"
        ));
        result
    }

    /// The types of the parts of a value, also of what is in its boxes and
    /// vectors.
    pub(super) fn parts_of(&mut self, ty: &LType) -> Vec<LType> {
        if let Some(contents) = self.box_contents(ty) {
            return vec![contents];
        }
        let parts = match ty {
            LType::Struct(layout) if generator_memory::is_vec_type(ty) => {
                let item = self.vec_element_type(&layout.repr, crate::span::Span::new(0, 0));
                return item.into_iter().collect();
            }
            LType::Struct(layout) => field_parts(layout),
            LType::Enum(layout) => payload_parts(layout),
            _ => Vec::new(),
        };
        parts.into_iter().map(|(_, part)| part).collect()
    }

    /// Whether `ty` or a part of it contains itself, without an `impl Eq` on
    /// the way.
    fn contains_recursive_type(&mut self, ty: &LType) -> bool {
        let key = render_type(ty);
        if let Some(known) = self.recursive_core_types.get(&key) {
            return *known;
        }
        // The names on the way to a type, and the types that are left to visit.
        let mut path: Vec<String> = Vec::new();
        let mut done = BTreeSet::new();
        let mut left = vec![(0, ty.clone())];
        let mut found = false;
        while let Some((depth, ty)) = left.pop() {
            done.extend(path.drain(depth..));
            let name = render_type(&ty);
            if path.contains(&name) {
                found = true;
                break;
            }
            if done.contains(&name) {
                continue;
            }
            path.push(name);
            if self.core_impl(CoreTrait::Eq, &ty).is_some() {
                continue;
            }
            let parts = self.parts_of(&ty);
            left.extend(parts.into_iter().map(|part| (path.len(), part)));
        }
        self.recursive_core_types.insert(key, found);
        found
    }

    /// Whether a comparison of `ty` goes to the heap for a type that contains
    /// itself, so that it can be too deep for the stack.
    fn is_deep_step(&mut self, ty: &LType) -> bool {
        (generator_box::is_box_type(ty) || generator_memory::is_vec_type(ty) || is_deque_type(ty))
            && self.contains_recursive_type(ty)
    }

    /// Compares through `aic_rt_eq_step`, which calls `@<name>.run` now or
    /// later.
    fn push_deep_eq_body(&mut self, ty: &LType, name: &str, lines: &mut Vec<String>) {
        let llvm_ty = llvm_type(ty);
        let size = generator_memory::llvm_size_of(&llvm_ty);
        self.extern_decls
            .insert("declare i64 @aic_rt_eq_step(i64 (i8*, i8*)*, i8*, i8*, i64)".to_string());
        lines.extend([
            format!("  %v_slot = alloca {llvm_ty}"),
            format!("  %w_slot = alloca {llvm_ty}"),
            format!("  store {llvm_ty} %v, {llvm_ty}* %v_slot"),
            format!("  store {llvm_ty} %w, {llvm_ty}* %w_slot"),
            format!("  %v_ptr = bitcast {llvm_ty}* %v_slot to i8*"),
            format!("  %w_ptr = bitcast {llvm_ty}* %w_slot to i8*"),
            format!(
                "  %step = call i64 @aic_rt_eq_step(i64 (i8*, i8*)* @{name}.run, i8* %v_ptr, i8* %w_ptr, i64 {size})"
            ),
            "  %same = icmp ne i64 %step, 0".to_string(),
            "  ret i1 %same".to_string(),
        ]);
        self.deferred_fn_defs.push(vec![
            format!("define internal i64 @{name}.run(i8* %v_ptr, i8* %w_ptr) {{"),
            "entry:".to_string(),
            format!("  %v_slot = bitcast i8* %v_ptr to {llvm_ty}*"),
            format!("  %w_slot = bitcast i8* %w_ptr to {llvm_ty}*"),
            format!("  %v = load {llvm_ty}, {llvm_ty}* %v_slot"),
            format!("  %w = load {llvm_ty}, {llvm_ty}* %w_slot"),
            format!("  %is_same = call i1 @{name}.parts({llvm_ty} %v, {llvm_ty} %w)"),
            "  %same = zext i1 %is_same to i64".to_string(),
            "  ret i64 %same".to_string(),
            "}".to_string(),
        ]);
        let mut parts = vec![
            format!("define internal i1 @{name}.parts({llvm_ty} %v, {llvm_ty} %w) {{"),
            "entry:".to_string(),
        ];
        self.push_eq_body(ty, &mut parts);
        parts.push("}".to_string());
        self.deferred_fn_defs.push(parts);
    }

    /// The value in a box.
    pub(super) fn push_contents(
        &mut self,
        contents: &LType,
        value: &str,
        lines: &mut Vec<String>,
    ) -> String {
        if *contents == LType::Unit {
            return default_value(contents);
        }
        let llvm_ty = llvm_slot_type(contents);
        let [address, cell, ptr, result] = std::array::from_fn(|_| self.new_temp());
        lines.extend([
            format!("  {address} = extractvalue {{ i64 }} {value}, 0"),
            format!("  {cell} = inttoptr i64 {address} to i8*"),
        ]);
        self.push_panic_if_empty(&cell, &PanicPlace::unknown(), lines);
        lines.extend([
            format!("  {ptr} = bitcast i8* {cell} to {llvm_ty}*"),
            format!("  {result} = load {llvm_ty}, {llvm_ty}* {ptr}"),
        ]);
        result
    }

    fn push_eq_body(&mut self, ty: &LType, lines: &mut Vec<String>) {
        if let Some(result) = self.push_core_method(CoreTrait::Eq, ty, &["%v", "%w"], "i1", lines) {
            lines.push(format!("  ret i1 {result}"));
            return;
        }
        let equal_parts = |this: &mut Self, part_ty: &LType, index, lines: &mut Vec<String>| {
            let left = this.push_part(ty, "%v", index, lines);
            let right = this.push_part(ty, "%w", index, lines);
            this.push_eq(part_ty, &left, &right, lines)
        };
        if let Some(contents) = self.box_contents(ty) {
            let left = self.push_contents(&contents, "%v", lines);
            let right = self.push_contents(&contents, "%w", lines);
            let same = self.push_eq(&contents, &left, &right, lines);
            lines.push(format!("  ret i1 {same}"));
            return;
        }
        if let Some([left, right]) = self.push_items_of_both(ty, lines) {
            let same_len = self.new_temp();
            lines.push(format!(
                "  {same_len} = icmp eq i64 {}, {}",
                left.len, right.len
            ));
            lines.push(format!(
                "  br i1 {same_len}, label %items, label %different"
            ));
            lines.push("items:".to_string());
            self.push_loop_start(&left.len, lines);
            let left_item = self.push_item(&left, lines);
            let right_item = self.push_item(&right, lines);
            let same = self.push_eq(&left.ty, &left_item, &right_item, lines);
            lines.push(format!("  br i1 {same}, label %same, label %different"));
            lines.push("same:".to_string());
            self.push_loop_end(lines);
        } else if is_named(ty, "Map") {
            self.push_map_eq(ty, lines);
            return;
        } else if let LType::Struct(layout) = ty {
            for (index, part_ty) in field_parts(layout) {
                let same = equal_parts(self, &part_ty, index, lines);
                let next = self.new_label("next");
                lines.push(format!("  br i1 {same}, label %{next}, label %different"));
                lines.push(format!("{next}:"));
            }
        } else if let LType::Enum(layout) = ty {
            let same = equal_parts(self, &LType::Int32, 0, lines);
            lines.push(format!("  br i1 {same}, label %payloads, label %different"));
            lines.push("payloads:".to_string());
            let payloads = payload_parts(layout);
            self.push_tag_switch(&llvm_type(ty), &payloads, lines);
            for (index, payload_ty) in &payloads {
                lines.push(format!("variant_{index}:"));
                let same = equal_parts(self, payload_ty, index + 1, lines);
                lines.push(format!("  ret i1 {same}"));
            }
            lines.push("done:".to_string());
        } else {
            self.refuse_core(CoreTrait::Eq, ty);
        }
        lines.push("  ret i1 true".to_string());
        lines.push("different:".to_string());
        lines.push("  ret i1 false".to_string());
    }

    /// The function behind `vec.contains` and `vec.index_of`: the index of the
    /// first item of `%v` that equals `%x`, or -1.
    pub(super) fn vec_index_fn(&mut self, vec_ty: &LType, elem_ty: &LType) -> String {
        let key = (CoreTrait::Eq, format!("index of {elem_ty:?}"));
        if let Some(name) = self.core_fns.get(&key) {
            return name.clone();
        }
        let name = format!("aic_index_of_{}", self.core_fns.len());
        self.core_fns.insert(key, name.clone());
        let mut lines = vec![
            format!(
                "define internal i64 @{name}({} %v, {} %x) {{",
                llvm_type(vec_ty),
                llvm_slot_type(elem_ty)
            ),
            "entry:".to_string(),
        ];
        if let Some(items) = self.push_items(vec_ty, "%v", &mut lines) {
            self.push_loop_start(&items.len, &mut lines);
            let item = self.push_item(&items, &mut lines);
            let same = self.push_whole_eq(elem_ty, &item, "%x", &mut lines);
            lines.extend([
                format!("  br i1 {same}, label %found, label %other"),
                "found:".to_string(),
                "  ret i64 %index".to_string(),
                "other:".to_string(),
            ]);
            self.push_loop_end(&mut lines);
        }
        lines.extend(["  ret i64 -1".to_string(), "}".to_string()]);
        self.deferred_fn_defs.push(lines);
        name
    }

    // Ord

    /// -1, 0 or 1 as an `i64`.
    pub(super) fn push_cmp(
        &mut self,
        ty: &LType,
        lhs: &str,
        rhs: &str,
        lines: &mut Vec<String>,
    ) -> String {
        let llvm_ty = llvm_type(ty);
        if *ty == LType::Unit {
            return "0".to_string();
        }
        if *ty == LType::String {
            let order = self.push_string_order(lhs, rhs, lines);
            return self.push_number_order(&LType::Int, &order, "0", lines);
        }
        if is_integral_type(ty) || matches!(ty, LType::Bool | LType::Char) {
            return self.push_number_order(ty, lhs, rhs, lines);
        }
        let function = self.core_fn(CoreTrait::Ord, ty);
        let result = self.new_temp();
        lines.push(format!(
            "  {result} = call i64 @{function}({llvm_ty} {lhs}, {llvm_ty} {rhs})"
        ));
        result
    }

    fn push_number_order(
        &mut self,
        ty: &LType,
        lhs: &str,
        rhs: &str,
        lines: &mut Vec<String>,
    ) -> String {
        let is_unsigned = is_unsigned_integer_type(ty) || *ty == LType::Bool;
        let (less, greater) = if is_unsigned {
            ("ult", "ugt")
        } else {
            ("slt", "sgt")
        };
        let llvm_ty = llvm_type(ty);
        let [is_less, is_greater, low, high, result] = std::array::from_fn(|_| self.new_temp());
        lines.extend([
            format!("  {is_less} = icmp {less} {llvm_ty} {lhs}, {rhs}"),
            format!("  {is_greater} = icmp {greater} {llvm_ty} {lhs}, {rhs}"),
            format!("  {low} = zext i1 {is_less} to i64"),
            format!("  {high} = zext i1 {is_greater} to i64"),
            format!("  {result} = sub i64 {high}, {low}"),
        ]);
        result
    }

    fn push_string_order(&mut self, lhs: &str, rhs: &str, lines: &mut Vec<String>) -> String {
        let mut args = Vec::new();
        for operand in [lhs, rhs] {
            for (index, ty) in ["i8*", "i64", "i64"].into_iter().enumerate() {
                let part = self.push_part(&LType::String, operand, index, lines);
                args.push(format!("{ty} {part}"));
            }
        }
        let order = self.new_temp();
        lines.push(format!(
            "  {order} = call i64 @aic_rt_string_compare({})",
            args.join(", ")
        ));
        order
    }

    /// Returns `order` when it is not 0 and continues otherwise.
    fn push_return_order(&mut self, order: &str, lines: &mut Vec<String>) {
        let is_equal = self.new_temp();
        let decided = self.new_label("decided");
        let next = self.new_label("next");
        lines.extend([
            format!("  {is_equal} = icmp eq i64 {order}, 0"),
            format!("  br i1 {is_equal}, label %{next}, label %{decided}"),
            format!("{decided}:"),
            format!("  ret i64 {order}"),
            format!("{next}:"),
        ]);
    }

    fn push_cmp_body(&mut self, ty: &LType, lines: &mut Vec<String>) {
        if let Some(method) = self.core_impl(CoreTrait::Ord, ty) {
            let ret = self.core_impl_ret(&method).map(|ret| llvm_type(&ret));
            let ret = ret.unwrap_or_default();
            let result = self.push_core_method(CoreTrait::Ord, ty, &["%v", "%w"], &ret, lines);
            let ordering = result.unwrap_or_default();
            let [tag, wide, order] = std::array::from_fn(|_| self.new_temp());
            lines.extend([
                format!("  {tag} = extractvalue {ret} {ordering}, 0"),
                format!("  {wide} = sext i32 {tag} to i64"),
                format!("  {order} = sub i64 {wide}, 1"),
                format!("  ret i64 {order}"),
            ]);
            return;
        }
        let part_order = |this: &mut Self, part_ty: &LType, index, lines: &mut Vec<String>| {
            let left = this.push_part(ty, "%v", index, lines);
            let right = this.push_part(ty, "%w", index, lines);
            this.push_cmp(part_ty, &left, &right, lines)
        };
        if let Some(contents) = self.box_contents(ty) {
            let left = self.push_contents(&contents, "%v", lines);
            let right = self.push_contents(&contents, "%w", lines);
            let order = self.push_cmp(&contents, &left, &right, lines);
            lines.push(format!("  ret i64 {order}"));
            return;
        }
        if let Some([left, right]) = self.push_items_of_both(ty, lines) {
            let [left_is_short, shorter] = std::array::from_fn(|_| self.new_temp());
            lines.extend([
                format!(
                    "  {left_is_short} = icmp slt i64 {}, {}",
                    left.len, right.len
                ),
                format!(
                    "  {shorter} = select i1 {left_is_short}, i64 {}, i64 {}",
                    left.len, right.len
                ),
            ]);
            self.push_loop_start(&shorter, lines);
            let left_item = self.push_item(&left, lines);
            let right_item = self.push_item(&right, lines);
            let order = self.push_cmp(&left.ty, &left_item, &right_item, lines);
            self.push_return_order(&order, lines);
            self.push_loop_end(lines);
            let order = self.push_number_order(&LType::Int, &left.len, &right.len, lines);
            lines.push(format!("  ret i64 {order}"));
        } else if let LType::Struct(layout) = ty {
            for (index, part_ty) in field_parts(layout) {
                let order = part_order(self, &part_ty, index, lines);
                self.push_return_order(&order, lines);
            }
            lines.push("  ret i64 0".to_string());
        } else if let LType::Enum(layout) = ty {
            let order = part_order(self, &LType::Int32, 0, lines);
            self.push_return_order(&order, lines);
            let payloads = payload_parts(layout);
            self.push_tag_switch(&llvm_type(ty), &payloads, lines);
            for (index, payload_ty) in &payloads {
                lines.push(format!("variant_{index}:"));
                let order = part_order(self, payload_ty, index + 1, lines);
                lines.push(format!("  ret i64 {order}"));
            }
            lines.push("done:".to_string());
            lines.push("  ret i64 0".to_string());
        } else {
            self.refuse_core(CoreTrait::Ord, ty);
            lines.push("  ret i64 0".to_string());
        }
    }

    // Hash

    fn push_hash_mix(&mut self, hash: &str, value: &str, lines: &mut Vec<String>) -> String {
        if self.null_checked_fns.insert("aic_hash_mix") {
            let body = HASH_MIX.lines().map(str::to_string).collect();
            self.deferred_fn_defs.push(body);
        }
        let mixed = self.new_temp();
        lines.push(format!(
            "  {mixed} = call i64 @aic_hash_mix(i64 {hash}, i64 {value})"
        ));
        mixed
    }

    /// The value of `hash()` in the program.
    fn push_hash(&mut self, ty: &LType, repr: &str, lines: &mut Vec<String>) -> String {
        self.push_hash_for(HashUse::Program, ty, repr, lines)
    }

    /// The hash of a key in a map. A map with `String` keys has the same one in
    /// the runtime.
    pub(super) fn push_map_hash(
        &mut self,
        ty: &LType,
        repr: &str,
        lines: &mut Vec<String>,
    ) -> String {
        let hash = self.push_hash_for(HashUse::Map, ty, repr, lines);
        if *ty == LType::String {
            return hash;
        }
        let seed = self.push_map_seed(1, lines);
        self.push_hash_mix(&hash, &seed, lines)
    }

    fn push_map_seed(&mut self, index: usize, lines: &mut Vec<String>) -> String {
        self.extern_decls
            .insert("@aic_rt_map_seeds = external global [2 x i64]".to_string());
        let seed = self.new_temp();
        lines.push(format!(
            "  {seed} = load i64, i64* getelementptr inbounds ([2 x i64], {MAP_SEEDS}, i64 0, i64 {index})"
        ));
        seed
    }

    /// The start value of a hash.
    fn push_hash_seed(&mut self, hash_use: HashUse, lines: &mut Vec<String>) -> String {
        match hash_use {
            HashUse::Program => HASH_SEED.to_string(),
            HashUse::Map => self.push_map_seed(0, lines),
        }
    }

    fn push_hash_for(
        &mut self,
        hash_use: HashUse,
        ty: &LType,
        repr: &str,
        lines: &mut Vec<String>,
    ) -> String {
        if *ty == LType::Unit {
            let seed = self.push_hash_seed(hash_use, lines);
            return self.push_hash_mix(&seed, "0", lines);
        }
        if *ty == LType::String {
            let function = match hash_use {
                HashUse::Program => "aic_rt_string_hash",
                HashUse::Map => "aic_rt_map_text_hash",
            };
            self.extern_decls
                .insert(format!("declare i64 @{function}(i8*, i64)"));
            let ptr = self.push_part(ty, repr, 0, lines);
            let len = self.push_part(ty, repr, 1, lines);
            let hash = self.new_temp();
            lines.push(format!(
                "  {hash} = call i64 @{function}(i8* {ptr}, i64 {len})"
            ));
            return hash;
        }
        let bits = match ty {
            LType::Bool => Some(1),
            LType::Char => Some(32),
            _ => integer_width_bits(ty),
        };
        let llvm_ty = llvm_type(ty);
        let Some(bits) = bits else {
            let function = self.core_fn_for(CoreTrait::Hash, ty, hash_use);
            let hash = self.new_temp();
            lines.push(format!("  {hash} = call i64 @{function}({llvm_ty} {repr})"));
            return hash;
        };
        let seed = self.push_hash_seed(hash_use, lines);
        match bits {
            64 => self.push_hash_mix(&seed, repr, lines),
            128 => {
                let [low, shifted, high] = std::array::from_fn(|_| self.new_temp());
                lines.extend([
                    format!("  {low} = trunc i128 {repr} to i64"),
                    format!("  {shifted} = lshr i128 {repr}, 64"),
                    format!("  {high} = trunc i128 {shifted} to i64"),
                ]);
                let hash = self.push_hash_mix(&seed, &low, lines);
                self.push_hash_mix(&hash, &high, lines)
            }
            _ => {
                let is_signed = is_signed_integer_type(ty);
                let extend = if is_signed { "sext" } else { "zext" };
                let wide = self.new_temp();
                lines.push(format!("  {wide} = {extend} {llvm_ty} {repr} to i64"));
                self.push_hash_mix(&seed, &wide, lines)
            }
        }
    }

    fn push_hash_body(&mut self, ty: &LType, hash_use: HashUse, lines: &mut Vec<String>) {
        if let Some(hash) = self.push_core_method(CoreTrait::Hash, ty, &["%v"], "i64", lines) {
            lines.push(format!("  ret i64 {hash}"));
            return;
        }
        if let Some(contents) = self.box_contents(ty) {
            let value = self.push_contents(&contents, "%v", lines);
            let hash = self.push_hash_for(hash_use, &contents, &value, lines);
            lines.push(format!("  ret i64 {hash}"));
            return;
        }
        let seed = self.push_hash_seed(hash_use, lines);
        if let Some(items) = self.push_items(ty, "%v", lines) {
            // The length keeps `([1], [])` and `([], [1])` apart.
            let start = self.push_hash_mix(&seed, &items.len, lines);
            lines.push("  %hash_slot = alloca i64".to_string());
            lines.push(format!("  store i64 {start}, i64* %hash_slot"));
            self.push_loop_start(&items.len, lines);
            let item = self.push_item(&items, lines);
            let hash = self.push_hash_for(hash_use, &items.ty, &item, lines);
            let before = self.new_temp();
            lines.push(format!("  {before} = load i64, i64* %hash_slot"));
            let after = self.push_hash_mix(&before, &hash, lines);
            lines.push(format!("  store i64 {after}, i64* %hash_slot"));
            self.push_loop_end(lines);
            let hash = self.new_temp();
            lines.push(format!("  {hash} = load i64, i64* %hash_slot"));
            lines.push(format!("  ret i64 {hash}"));
        } else if let LType::Struct(layout) = ty {
            let mut hash = seed;
            for (index, part_ty) in field_parts(layout) {
                let part = self.push_part(ty, "%v", index, lines);
                let part_hash = self.push_hash_for(hash_use, &part_ty, &part, lines);
                hash = self.push_hash_mix(&hash, &part_hash, lines);
            }
            lines.push(format!("  ret i64 {hash}"));
        } else if let LType::Enum(layout) = ty {
            let tag = self.push_part(ty, "%v", 0, lines);
            let wide = self.new_temp();
            lines.push(format!("  {wide} = sext i32 {tag} to i64"));
            let hash = self.push_hash_mix(&seed, &wide, lines);
            let payloads = payload_parts(layout);
            self.push_tag_switch(&llvm_type(ty), &payloads, lines);
            for (index, payload_ty) in &payloads {
                lines.push(format!("variant_{index}:"));
                let part = self.push_part(ty, "%v", index + 1, lines);
                let part_hash = self.push_hash_for(hash_use, payload_ty, &part, lines);
                let hash = self.push_hash_mix(&hash, &part_hash, lines);
                lines.push(format!("  ret i64 {hash}"));
            }
            lines.push("done:".to_string());
            lines.push(format!("  ret i64 {hash}"));
        } else {
            self.refuse_core(CoreTrait::Hash, ty);
            lines.push("  ret i64 0".to_string());
        }
    }

    // Debug

    /// Calls a function of [`text_fn`](Self::text_fn).
    pub(super) fn gen_text_call(
        &mut self,
        function: &str,
        value: &Value,
        fctx: &mut FnCtx,
    ) -> Value {
        let text = self.new_temp();
        fctx.lines.push(format!(
            "  {text} = call {} @{function}({})",
            llvm_type(&LType::String),
            slot_operand(value, &value.ty)
        ));
        let text = Value {
            ty: LType::String,
            repr: Some(text),
        };
        self.temp_value(text, fctx)
    }

    /// The function that returns a text of a `T` as a `String`: the one of `Debug`, or
    /// the derived `Display` of an enum.
    pub(super) fn text_fn(&mut self, core: CoreTrait, ty: &LType) -> String {
        let method = core.method();
        let key = format!("{method} {ty:?}");
        if let Some(name) = self.core_text_fns.get(&key) {
            return name.clone();
        }
        let name = format!("aic_{method}_text_{}", self.core_text_fns.len());
        self.core_text_fns.insert(key, name.clone());
        let string = llvm_type(&LType::String);
        let mut lines = vec![
            format!(
                "define internal {string} @{name}({} %v) {{",
                llvm_slot_type(ty)
            ),
            "entry:".to_string(),
            format!("  %slot = alloca {TEXT_TYPE}"),
            format!("  store {TEXT_TYPE} zeroinitializer, {TEXT_TYPE}* %slot"),
            format!("  %text = bitcast {TEXT_TYPE}* %slot to i8*"),
            // At each moment it is a `String` as well.
            unwind::own_slot(
                &self.memory_glue(GlueKind::Release, &LType::String),
                TEXT_TYPE,
                "%slot",
            ),
        ];
        match core {
            CoreTrait::Display => self.push_variant_name(ty, &mut lines),
            _ => self.push_debug(ty, "%v", &mut lines),
        }
        self.push_text_call("finish", "", &mut lines);
        // `finish` leaves the text as a `String`.
        lines.extend([
            format!("  %string = load {TEXT_TYPE}, {TEXT_TYPE}* %slot"),
            format!("  ret {string} %string"),
            "}".to_string(),
        ]);
        self.deferred_fn_defs.push(lines);
        name
    }

    /// Calls `aic_rt_text_<name>(%text, args)`.
    pub(super) fn push_text_call(&mut self, name: &str, args: &str, lines: &mut Vec<String>) {
        let params = match name {
            "add" => ", i8*, i64",
            "add_int" => ", i128, i64",
            "add_float" => ", double, i64",
            "add_char" => ", i32",
            "add_quoted" => ", i8*, i64, i64",
            _ => "",
        };
        self.extern_decls
            .insert(format!("declare void @aic_rt_text_{name}(i8*{params})"));
        let args = if args.is_empty() {
            String::new()
        } else {
            format!(", {args}")
        };
        lines.push(format!("  call void @aic_rt_text_{name}(i8* %text{args})"));
    }

    pub(super) fn text_constant(&mut self, text: &str) -> String {
        let (bytes, size) = escape_c_string_bytes(text);
        let name = format!("@.debug.{}", self.string_counter);
        self.string_counter += 1;
        self.globals.push(format!(
            "{name} = private unnamed_addr constant [{size} x i8] c\"{bytes}\""
        ));
        format!("getelementptr inbounds ([{size} x i8], [{size} x i8]* {name}, i64 0, i64 0)")
    }

    pub(super) fn push_text(&mut self, text: &str, lines: &mut Vec<String>) {
        let ptr = self.text_constant(text);
        self.push_text_call("add", &format!("i8* {ptr}, i64 {}", text.len()), lines);
    }

    /// Adds the text of `repr` to `%text`.
    pub(super) fn push_debug(&mut self, ty: &LType, repr: &str, lines: &mut Vec<String>) {
        let llvm_ty = llvm_type(ty);
        match ty {
            LType::Unit => self.push_text("()", lines),
            LType::String => {
                let ptr = self.push_part(ty, repr, 0, lines);
                let len = self.push_part(ty, repr, 1, lines);
                self.push_text_call("add_quoted", &format!("i8* {ptr}, i64 {len}, i64 0"), lines);
            }
            LType::Char => self.push_text_call("add_char", &format!("i32 {repr}"), lines),
            LType::Bool => {
                let texts = ["true", "false"].map(|text| self.text_constant(text));
                let [ptr, len] = std::array::from_fn(|_| self.new_temp());
                lines.extend([
                    format!(
                        "  {ptr} = select i1 {repr}, i8* {}, i8* {}",
                        texts[0], texts[1]
                    ),
                    format!("  {len} = select i1 {repr}, i64 4, i64 5"),
                ]);
                self.push_text_call("add", &format!("i8* {ptr}, i64 {len}"), lines);
            }
            LType::Float32 => {
                let double = self.new_temp();
                lines.push(format!("  {double} = fpext float {repr} to double"));
                self.push_text_call("add_float", &format!("double {double}, i64 1"), lines);
            }
            LType::Float64 => {
                self.push_text_call("add_float", &format!("double {repr}, i64 0"), lines);
            }
            _ if is_integral_type(ty) => {
                let is_unsigned = is_unsigned_integer_type(ty);
                let mut wide = repr.to_string();
                if integer_width_bits(ty) != Some(128) {
                    wide = self.new_temp();
                    let extend = if is_unsigned { "zext" } else { "sext" };
                    lines.push(format!("  {wide} = {extend} {llvm_ty} {repr} to i128"));
                }
                let args = format!("i128 {wide}, i64 {}", i64::from(is_unsigned));
                self.push_text_call("add_int", &args, lines);
            }
            _ => {
                let function = self.core_fn(CoreTrait::Debug, ty);
                lines.push(format!(
                    "  call void @{function}({llvm_ty} {repr}, i8* %text)"
                ));
            }
        }
    }

    fn push_debug_body(&mut self, ty: &LType, lines: &mut Vec<String>) {
        let string = llvm_type(&LType::String);
        if let Some(text) = self.push_core_method(CoreTrait::Debug, ty, &["%v"], &string, lines) {
            let ptr = self.push_part(&LType::String, &text, 0, lines);
            let len = self.push_part(&LType::String, &text, 1, lines);
            self.push_owned_value(&LType::String, &text, lines);
            self.push_text_call("add", &format!("i8* {ptr}, i64 {len}"), lines);
            self.push_owned_release(&LType::String, &text, lines);
        } else if let Some(contents) = self.box_contents(ty) {
            let value = self.push_contents(&contents, "%v", lines);
            self.push_debug(&contents, &value, lines);
        } else if let Some(items) = self.push_items(ty, "%v", lines) {
            self.push_text_list(&items, ["[", ", ", "]"], lines, |this, item, lines| {
                this.push_debug(&items.ty, item, lines);
            });
        } else if is_named(ty, "Map") {
            self.push_debug_map(ty, "%v", true, lines);
        } else if let (true, LType::Struct(layout)) = (is_named(ty, "Set"), ty) {
            let map = self.push_part(ty, "%v", 0, lines);
            self.push_debug_map(&layout.fields[0].ty.clone(), &map, false, lines);
        } else if is_named(ty, "Bytes") {
            let data = self.push_part(ty, "%v", 0, lines);
            let ptr = self.push_part(&LType::String, &data, 0, lines);
            let len = self.push_part(&LType::String, &data, 1, lines);
            self.push_text_call("add_quoted", &format!("i8* {ptr}, i64 {len}, i64 1"), lines);
        } else if let (false, LType::Struct(layout)) = (is_named(ty, "Tuple"), ty) {
            self.push_debug_struct(layout, "%v", lines);
        } else if let LType::Struct(layout) = ty {
            for (index, part_ty) in field_parts(layout) {
                self.push_text(if index == 0 { "(" } else { ", " }, lines);
                let part = self.push_part(ty, "%v", index, lines);
                self.push_debug(&part_ty, &part, lines);
            }
            self.push_text(")", lines);
        } else if let LType::Enum(layout) = ty {
            self.push_debug_enum(layout, lines);
        } else {
            self.refuse_core(CoreTrait::Debug, ty);
        }
        lines.push("  ret void".to_string());
    }

    /// The texts are those before, between and after the items.
    pub(super) fn push_text_list(
        &mut self,
        items: &Items,
        [open, comma, close]: [&str; 3],
        lines: &mut Vec<String>,
        push_item: impl FnOnce(&mut Self, &str, &mut Vec<String>),
    ) {
        self.push_text(open, lines);
        self.push_loop_start(&items.len, lines);
        let comma_size = comma.len();
        let comma = self.text_constant(comma);
        let [is_first, comma_len] = std::array::from_fn(|_| self.new_temp());
        lines.extend([
            format!("  {is_first} = icmp eq i64 %index, 0"),
            format!("  {comma_len} = select i1 {is_first}, i64 0, i64 {comma_size}"),
        ]);
        self.push_text_call("add", &format!("i8* {comma}, i64 {comma_len}"), lines);
        let item = self.push_item(items, lines);
        push_item(self, &item, lines);
        self.push_loop_end(lines);
        self.push_text(close, lines);
    }

    /// `{"a": 1}` for a map, `{"a"}` for the map of a set.
    fn push_debug_map(&mut self, ty: &LType, map: &str, values: bool, lines: &mut Vec<String>) {
        let Some((entries_ty, entries)) = self.push_map_entries(ty, map, lines) else {
            return;
        };
        let Some(items) = self.push_items(&entries_ty, &entries, lines) else {
            return;
        };
        let LType::Struct(entry) = &items.ty else {
            return;
        };
        self.push_owned_value(&entries_ty, &entries, lines);
        self.push_text_list(&items, ["{", ", ", "}"], lines, |this, item, lines| {
            let key = this.push_part(&items.ty, item, 0, lines);
            this.push_debug(&entry.fields[0].ty, &key, lines);
            if values {
                this.push_text(": ", lines);
                let value = this.push_part(&items.ty, item, 1, lines);
                this.push_debug(&entry.fields[1].ty, &value, lines);
            }
        });
        self.push_owned_release(&entries_ty, &entries, lines);
    }

    // Clone

    /// Whether `clone()` runs a method of the program for `ty` or a part of it.
    /// All other data only gets another owner.
    fn clone_runs_code(&mut self, ty: &LType) -> bool {
        let mut visited = BTreeSet::new();
        let mut left = vec![ty.clone()];
        while let Some(ty) = left.pop() {
            if self.core_impl(CoreTrait::Clone, &ty).is_some() {
                return true;
            }
            if visited.insert(render_type(&ty)) {
                left.extend(self.parts_of(&ty));
            }
        }
        false
    }

    fn push_clone(&mut self, ty: &LType, repr: &str, lines: &mut Vec<String>) -> String {
        if !self.clone_runs_code(ty) {
            return self.push_retain(ty, repr, lines);
        }
        let function = self.core_fn(CoreTrait::Clone, ty);
        let llvm_ty = llvm_type(ty);
        let copy = self.new_temp();
        lines.push(format!(
            "  {copy} = call {llvm_ty} @{function}({llvm_ty} {repr})"
        ));
        copy
    }

    fn push_clone_body(&mut self, ty: &LType, lines: &mut Vec<String>) {
        let llvm_ty = llvm_type(ty);
        if let Some(copy) = self.push_core_method(CoreTrait::Clone, ty, &["%v"], &llvm_ty, lines) {
            lines.push(format!("  ret {llvm_ty} {copy}"));
            return;
        }
        let mut current = "%v".to_string();
        if let Some(contents) = self.box_contents(ty) {
            let value = self.push_contents(&contents, "%v", lines);
            let copy = self.push_clone(&contents, &value, lines);
            current = self.push_new_box(ty, &contents, &copy, lines);
        } else if let (true, LType::Struct(layout)) = (generator_memory::is_vec_type(ty), ty) {
            let item = self.vec_element_type(&layout.repr, crate::span::Span::new(0, 0));
            // Only a `Vec` whose items run code for a copy gets here.
            if let Some(item) = item {
                let ops = self.clone_ops_operand(&item);
                current = self.push_vec_clone_with(&layout.repr, &llvm_ty, &ops, lines);
            }
        } else if let LType::Struct(layout) = ty {
            let mut copies = Vec::new();
            for (index, part_ty) in field_parts(layout) {
                let part = self.push_part(ty, "%v", index, lines);
                let copy = self.push_clone(&part_ty, &part, lines);
                // The `clone` method of the next part can panic.
                self.push_owned_value(&part_ty, &copy, lines);
                copies.push((index, part_ty, copy));
            }
            for (index, part_ty, copy) in copies {
                if copy.starts_with('%') {
                    lines.push(unwind::disown(&copy));
                }
                let next = self.new_temp();
                lines.push(format!(
                    "  {next} = insertvalue {llvm_ty} {current}, {} {copy}, {index}",
                    llvm_slot_type(&part_ty)
                ));
                current = next;
            }
        } else if let LType::Enum(layout) = ty {
            let payloads = payload_parts(layout);
            self.push_tag_switch(&llvm_ty, &payloads, lines);
            for (index, payload_ty) in &payloads {
                lines.push(format!("variant_{index}:"));
                let part = self.push_part(ty, "%v", index + 1, lines);
                let copy = self.push_clone(payload_ty, &part, lines);
                let next = self.new_temp();
                lines.push(format!(
                    "  {next} = insertvalue {llvm_ty} %v, {} {copy}, {}",
                    llvm_slot_type(payload_ty),
                    index + 1
                ));
                lines.push(format!("  ret {llvm_ty} {next}"));
            }
            lines.push("done:".to_string());
        }
        lines.push(format!("  ret {llvm_ty} {current}"));
    }

    /// The operations for `aic_rt_vec_clone`, which clones items, and releases
    /// them again when the `clone` of a later one panics.
    fn clone_ops_operand(&mut self, ty: &LType) -> String {
        let name = format!("aic_clone_ops_{}", self.core_fn(CoreTrait::Clone, ty));
        let ops_ty = generator_memory::ELEM_OPS_TYPE;
        if self
            .memory_ops_globals
            .insert(name.clone(), name.clone())
            .is_none()
        {
            let llvm_ty = llvm_type(ty);
            let mut lines = vec![
                format!("define internal void @{name}.clone(i8* %dst, i8* %src) {{"),
                "entry:".to_string(),
                format!("  %from = bitcast i8* %src to {llvm_ty}*"),
                format!("  %to = bitcast i8* %dst to {llvm_ty}*"),
                format!("  %v = load {llvm_ty}, {llvm_ty}* %from"),
            ];
            let copy = self.push_clone(ty, "%v", &mut lines);
            // An `impl Clone` can return a buffer that others have too.
            self.push_hold(ty, &copy, &mut lines);
            lines.extend([
                format!("  store {llvm_ty} {copy}, {llvm_ty}* %to"),
                "  ret void".to_string(),
                "}".to_string(),
            ]);
            self.deferred_fn_defs.push(lines);
            let release = self.elem_release_op(ty);
            self.globals.push(format!(
                "@{name} = private constant {ops_ty} {{ void (i8*)* null, void (i8*)* {release}, void (i8*, i8*)* @{name}.clone, void (i8*, i64)* null, void (i8*)* null, i64 0, i64 0 }}"
            ));
        }
        format!("bitcast ({ops_ty}* @{name} to i8*)")
    }

    // Items of collections

    fn push_items_of_both(&mut self, ty: &LType, lines: &mut Vec<String>) -> Option<[Items; 2]> {
        Some([
            self.push_items(ty, "%v", lines)?,
            self.push_items(ty, "%w", lines)?,
        ])
    }

    pub(super) fn push_items(
        &mut self,
        ty: &LType,
        value: &str,
        lines: &mut Vec<String>,
    ) -> Option<Items> {
        let LType::Struct(layout) = ty else {
            return None;
        };
        if is_deque_type(ty) {
            let vec_ty = layout.fields[0].ty.clone();
            let front = self.push_part(ty, value, 0, lines);
            let back = self.push_part(ty, value, 1, lines);
            let front = self.push_items(&vec_ty, &front, lines)?;
            let back = self.push_items(&vec_ty, &back, lines)?;
            let len = self.new_temp();
            lines.push(format!("  {len} = add i64 {}, {}", front.len, back.len));
            return Some(Items {
                len,
                front: Some((front.ptr, front.len)),
                ..back
            });
        }
        if !generator_memory::is_vec_type(ty) {
            return None;
        }
        let item_ty = self.vec_element_type(&layout.repr, crate::span::Span::new(0, 0))?;
        let raw = self.push_part(ty, value, 0, lines);
        let len = self.push_part(ty, value, 1, lines);
        let ptr = self.new_temp();
        lines.push(format!(
            "  {ptr} = inttoptr i64 {raw} to {}*",
            llvm_slot_type(&item_ty)
        ));
        Some(Items {
            ty: item_ty,
            len,
            ptr,
            front: None,
        })
    }

    /// The item at `%index`.
    fn push_item(&mut self, items: &Items, lines: &mut Vec<String>) -> String {
        let llvm_ty = llvm_slot_type(&items.ty);
        let (mut ptr, mut index) = (items.ptr.clone(), "%index".to_string());
        if let Some((front, front_len)) = &items.front {
            let [is_front, after, from_end, in_back] = std::array::from_fn(|_| self.new_temp());
            let [chosen, place] = std::array::from_fn(|_| self.new_temp());
            lines.extend([
                format!("  {is_front} = icmp slt i64 %index, {front_len}"),
                format!("  {after} = add i64 %index, 1"),
                format!("  {from_end} = sub i64 {front_len}, {after}"),
                format!("  {in_back} = sub i64 %index, {front_len}"),
                format!("  {chosen} = select i1 {is_front}, {llvm_ty}* {front}, {llvm_ty}* {ptr}"),
                format!("  {place} = select i1 {is_front}, i64 {from_end}, i64 {in_back}"),
            ]);
            (ptr, index) = (chosen, place);
        }
        let [address, item] = std::array::from_fn(|_| self.new_temp());
        lines.extend([
            format!(
                "  {address} = getelementptr inbounds {llvm_ty}, {llvm_ty}* {ptr}, i64 {index}"
            ),
            format!("  {item} = load {llvm_ty}, {llvm_ty}* {address}"),
        ]);
        item
    }

    /// Starts the loop of a function, which has at most one: `%index` goes from
    /// 0 to `len`.
    pub(super) fn push_loop_start(&mut self, len: &str, lines: &mut Vec<String>) {
        lines.extend([
            "  %index_slot = alloca i64".to_string(),
            "  store i64 0, i64* %index_slot".to_string(),
            "  br label %loop".to_string(),
            "loop:".to_string(),
            "  %index = load i64, i64* %index_slot".to_string(),
            format!("  %has_item = icmp slt i64 %index, {len}"),
            "  br i1 %has_item, label %item, label %end".to_string(),
            "item:".to_string(),
        ]);
    }

    pub(super) fn push_loop_end(&mut self, lines: &mut Vec<String>) {
        lines.extend(
            [
                "  %next_index = add i64 %index, 1",
                "  store i64 %next_index, i64* %index_slot",
                "  br label %loop",
                "end:",
            ]
            .map(str::to_string),
        );
    }

    /// Two maps are equal when they have as many entries, and `%w` has an equal
    /// value for each key of `%v`. This needs no order of the keys.
    fn push_map_eq(&mut self, ty: &LType, lines: &mut Vec<String>) {
        let span = crate::span::Span::new(0, 0);
        let Some(types) = self.map_types(ty, "a core trait", span) else {
            return;
        };
        let Some((entries_ty, entries)) = self.push_map_entries(ty, "%v", lines) else {
            return;
        };
        let Some(items) = self.push_items(&entries_ty, &entries, lines) else {
            return;
        };
        self.push_owned_value(&entries_ty, &entries, lines);
        let descriptor = self.map_type_operand(&types);
        let handle = self.push_part(ty, "%w", 0, lines);
        let handle = self.push_handle_id(&handle, lines);
        let key_llvm = llvm_slot_type(&types.key);
        let value_llvm = llvm_slot_type(&types.value);
        lines.extend([
            "  %size_slot = alloca i64".to_string(),
            format!("  %key_slot = alloca {key_llvm}"),
            format!("  %value_slot = alloca {value_llvm}"),
            format!("  %key_raw = bitcast {key_llvm}* %key_slot to i8*"),
            format!("  %value_raw = bitcast {value_llvm}* %value_slot to i8*"),
        ]);
        let size = self.push_map_size(&handle, "%size_slot", lines);
        lines.extend([
            format!("  %same_size = icmp eq i64 {}, {size}", items.len),
            "  br i1 %same_size, label %items, label %different".to_string(),
            "items:".to_string(),
        ]);
        self.push_loop_start(&items.len, lines);
        let item = self.push_item(&items, lines);
        let key = self.push_part(&items.ty, &item, 0, lines);
        let value = self.push_part(&items.ty, &item, 1, lines);
        let hash = self.push_map_hash(&types.key, &key, lines);
        lines.extend([
            format!("  store {key_llvm} {key}, {key_llvm}* %key_slot"),
            format!(
                "  %found = call i64 @aic_rt_map_get(i8* {descriptor}, i64 {handle}, i64 {hash}, i8* %key_raw, i8* %value_raw)"
            ),
            "  %is_found = icmp ne i64 %found, 0".to_string(),
            "  br i1 %is_found, label %compare, label %different".to_string(),
            "compare:".to_string(),
            format!("  %other = load {value_llvm}, {value_llvm}* %value_slot"),
        ]);
        // `%other` goes away below, so no comparison may wait.
        self.push_owned_value(&types.value, "%other", lines);
        let same = self.push_whole_eq(&types.value, &value, "%other", lines);
        self.push_owned_release(&types.value, "%other", lines);
        lines.push(format!("  br i1 {same}, label %same, label %different"));
        lines.push("same:".to_string());
        self.push_loop_end(lines);
        self.push_owned_release(&entries_ty, &entries, lines);
        lines.push("  ret i1 true".to_string());
        lines.push("different:".to_string());
        self.push_owned_release(&entries_ty, &entries, lines);
        lines.push("  ret i1 false".to_string());
    }

    /// The entries of a map as a new `Vec[MapEntry[K, V]]`, in its order.
    pub(super) fn push_map_entries(
        &mut self,
        ty: &LType,
        map: &str,
        lines: &mut Vec<String>,
    ) -> Option<(LType, String)> {
        let span = crate::span::Span::new(0, 0);
        let types = self.map_types(ty, "a core trait", span)?;
        let (key_ty, value_ty) = (render_type(&types.key), render_type(&types.value));
        let vec_repr = format!("Vec[MapEntry[{key_ty}, {value_ty}]]");
        let vec_ty = self.parse_type_repr(&vec_repr, span)?;
        let descriptor = self.map_type_operand(&types);
        self.extern_decls
            .insert("declare void @aic_rt_vec_adopt(i8*, i64)".to_string());
        let llvm_ty = llvm_type(&vec_ty);
        let handle = self.push_part(ty, map, 0, lines);
        let handle = self.push_handle_id(&handle, lines);
        let [items_slot, count_slot, raw] = std::array::from_fn(|_| self.new_temp());
        lines.push(format!("  {items_slot} = alloca i8*"));
        lines.push(format!("  {count_slot} = alloca i64"));
        let slots = [&items_slot[..], &count_slot];
        let (items, count) =
            self.push_map_items(&descriptor, &handle, MapPart::Entries, slots, lines);
        let [with_ptr, with_len, entries] = std::array::from_fn(|_| self.new_temp());
        lines.extend([
            format!("  call void @aic_rt_vec_adopt(i8* {items}, i64 {count})"),
            format!("  {raw} = ptrtoint i8* {items} to i64"),
            format!("  {with_ptr} = insertvalue {llvm_ty} undef, i64 {raw}, 0"),
            format!("  {with_len} = insertvalue {llvm_ty} {with_ptr}, i64 {count}, 1"),
            format!("  {entries} = insertvalue {llvm_ty} {with_len}, i64 {count}, 2"),
        ]);
        Some((vec_ty, entries))
    }

    /// The checker accepts no program that comes here.
    pub(super) fn refuse_core(&mut self, core: CoreTrait, ty: &LType) {
        let message = format!("no `{}` for '{}' in codegen", core.name(), render_type(ty));
        self.diagnostics.push(Diagnostic::error(
            "E5006",
            message,
            self.file,
            crate::span::Span::new(0, 0),
        ));
    }
}
