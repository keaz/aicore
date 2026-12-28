//! `std.map`: the calls of the runtime functions for maps, and the descriptor
//! that tells the runtime about the keys and values of a `Map[K, V]`.

use super::generator_memory::ValuePlace;
use super::*;
use crate::core_traits::CoreTrait;

/// `AicRtMapType` in the C runtime.
const MAP_TYPE: &str =
    "{ i64, i64, i64, i64, i64, i64, i8*, i8*, i64 (i8*, i8*)*, i64 (i8*, i8*)* }";

/// The descriptor of `Map[String, String]`. The runtime has it, because all programs share
/// this type.
const STRINGS_TYPE: &str = "@aic_rt_map_strings";

/// `AIC_RT_MAP_KEY_*` in the C runtime.
const KEY_OTHER: i64 = 0;
const KEY_INT: i64 = 1;
const KEY_UINT: i64 = 2;
const KEY_TEXT: i64 = 3;

/// `AIC_RT_MAP_*` in the C runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MapPart {
    Keys = 0,
    Values = 1,
    Entries = 2,
}

/// The types of a map.
#[derive(Debug, Clone)]
pub(super) struct MapTypes {
    pub(super) key: LType,
    pub(super) value: LType,
}

impl MapTypes {
    fn entry_llvm(&self) -> String {
        let (key, value) = (llvm_slot_type(&self.key), llvm_slot_type(&self.value));
        format!("{{ {key}, {value} }}")
    }
}

/// A value in the place where a map keeps it.
pub(super) struct FoundValue {
    pub(super) value: Value,
    pub(super) has_value: String,
    /// Owns the value when another thread can reach the map, and has nothing otherwise.
    pub(super) keeper: Option<ValuePlace>,
}

/// The map argument of a call.
struct MapOperand {
    value: Value,
    handle: String,
    types: MapTypes,
    /// The descriptor, an `i8*` operand.
    descriptor: String,
}

/// One number for all spellings of a type.
fn type_id(types: &MapTypes) -> i64 {
    let key = |ty| crate::typecheck::impl_type_key(&render_type(ty));
    let name = format!("{}: {}", key(&types.key), key(&types.value));
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    // 0 is the id of `Map[String, String]`.
    (hash | 1) as i64
}

impl<'a> Generator<'a> {
    pub(super) fn gen_map_builtin_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Option<Value>> {
        let value = match name {
            "new_map" | "aic_map_new_intrinsic" => {
                self.gen_map_new_call(name, args, span, expected_ty, fctx)
            }
            "close_map" | "aic_map_close_intrinsic" => self.gen_map_close_call(args, span, fctx),
            "insert" | "aic_map_insert_intrinsic" => self.gen_map_insert_call(args, span, fctx),
            "aic_map_take_intrinsic" => self.gen_map_take_call(args, span, fctx),
            "aic_map_put_back_intrinsic" => self.gen_map_put_back_call(args, span, fctx),
            "get" | "aic_map_get_intrinsic" => self.gen_map_get_call(args, span, fctx),
            "contains_key" | "aic_map_contains_key_intrinsic" => {
                self.gen_map_contains_key_call(args, span, fctx)
            }
            "remove" | "aic_map_remove_intrinsic" => self.gen_map_remove_call(args, span, fctx),
            "clear" | "aic_map_clear_intrinsic" => self.gen_map_clear_call(args, span, fctx),
            "size" | "aic_map_size_intrinsic" => self.gen_map_size_call(args, span, fctx),
            "keys" | "aic_map_keys_intrinsic" => {
                self.gen_map_items_call("keys", MapPart::Keys, args, span, fctx)
            }
            "values" | "aic_map_values_intrinsic" => {
                self.gen_map_items_call("values", MapPart::Values, args, span, fctx)
            }
            "entries" | "aic_map_entries_intrinsic" => {
                self.gen_map_items_call("entries", MapPart::Entries, args, span, fctx)
            }
            _ => return None,
        };
        Some(value)
    }

    fn map_error(&mut self, code: &str, message: String, span: crate::span::Span) {
        self.diagnostics
            .push(Diagnostic::error(code, message, self.file, span));
    }

    fn map_result_ty(
        &mut self,
        name: &str,
        span: crate::span::Span,
        expected_ty: Option<&LType>,
    ) -> Option<LType> {
        let found = self.fn_sig_ret_by_name_or_suffix(name);
        let found = found.or_else(|| expected_ty.cloned());
        if found.is_none() {
            self.map_error(
                "E5012",
                format!("unknown function '{name}' in codegen"),
                span,
            );
        }
        found
    }

    /// The key and value type of a `Map[K, V]`.
    pub(super) fn map_types(
        &mut self,
        map_ty: &LType,
        context: &str,
        span: crate::span::Span,
    ) -> Option<MapTypes> {
        let repr = render_type(map_ty);
        let args = extract_generic_args(&repr).filter(|_| base_type_name(&repr) == "Map");
        let Some([key, value]) = args.as_deref() else {
            let message = format!("{context} expects Map[K, V], found '{repr}'");
            self.map_error("E5011", message, span);
            return None;
        };
        Some(MapTypes {
            key: self.parse_type_repr(key, span)?,
            value: self.parse_type_repr(value, span)?,
        })
    }

    pub(super) fn build_map_value_from_handle(
        &mut self,
        map_ty: &LType,
        handle: &str,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let layout = match map_ty {
            LType::Struct(layout)
                if base_type_name(&layout.repr) == "Map"
                    && matches!(&layout.fields[..], [field] if field.name == "handle" && field.ty == LType::Int) =>
            {
                layout
            }
            _ => {
                let found = render_type(map_ty);
                let message = format!("map builtin expects Map[_, _] layout, found '{found}'");
                self.map_error("E5011", message, span);
                return None;
            }
        };
        let handle = Value {
            ty: LType::Int,
            repr: Some(handle.to_string()),
        };
        self.build_struct_value(layout, &[handle], span, fctx)
    }

    /// The descriptor of a map type (`AicRtMapType`), as an `i8*` operand.
    pub(super) fn map_type_operand(&mut self, types: &MapTypes) -> String {
        if types.key == LType::String && types.value == LType::String {
            return STRINGS_TYPE.to_string();
        }
        let cache_key = format!("map {:?} {:?}", types.key, types.value);
        let name = if let Some(name) = self.memory_ops_globals.get(&cache_key) {
            name.clone()
        } else {
            let name = format!("aic_map_type_{}", self.memory_ops_globals.len());
            self.memory_ops_globals.insert(cache_key, name.clone());
            let kind = match &types.key {
                LType::Int | LType::Int64 | LType::ISize => KEY_INT,
                LType::UInt64 | LType::USize => KEY_UINT,
                LType::String => KEY_TEXT,
                _ => KEY_OTHER,
            };
            // The runtime compares the keys of the other kinds itself.
            let eq = kind == KEY_OTHER;
            let cmp = eq && self.has_core_trait(CoreTrait::Ord, &types.key);
            let [eq, cmp] = [(CoreTrait::Eq, eq), (CoreTrait::Ord, cmp)].map(|(core, is_used)| {
                if is_used {
                    self.map_key_function(core, &types.key, &format!("{name}.{}", core.method()))
                } else {
                    "null".to_string()
                }
            });
            let entry = types.entry_llvm();
            let [key_size, value_size] = [&types.key, &types.value]
                .map(|ty| generator_memory::llvm_size_of(&llvm_slot_type(ty)));
            let value_llvm = llvm_slot_type(&types.value);
            let value_offset = format!(
                "ptrtoint ({value_llvm}* getelementptr ({entry}, {entry}* null, i64 0, i32 1) to i64)"
            );
            let entry_size = generator_memory::llvm_size_of(&entry);
            let key_ops = self.elem_ops_operand(&types.key);
            let value_ops = self.elem_ops_operand(&types.value);
            self.globals.push(format!(
                "@{name} = private constant {MAP_TYPE} {{ i64 {}, i64 {kind}, i64 {key_size}, i64 {value_offset}, i64 {value_size}, i64 {entry_size}, i8* {key_ops}, i8* {value_ops}, i64 (i8*, i8*)* {eq}, i64 (i8*, i8*)* {cmp} }}",
                type_id(types)
            ));
            name
        };
        format!("bitcast ({MAP_TYPE}* @{name} to i8*)")
    }

    /// `i64 name(i8* left, i8* right)` for two slots with keys.
    fn map_key_function(&mut self, core: CoreTrait, key: &LType, name: &str) -> String {
        let llvm_ty = llvm_slot_type(key);
        let mut lines = vec![
            format!("define internal i64 @{name}(i8* %left, i8* %right) {{"),
            "entry:".to_string(),
            format!("  %left_slot = bitcast i8* %left to {llvm_ty}*"),
            format!("  %right_slot = bitcast i8* %right to {llvm_ty}*"),
            format!("  %v = load {llvm_ty}, {llvm_ty}* %left_slot"),
            format!("  %w = load {llvm_ty}, {llvm_ty}* %right_slot"),
        ];
        if core == CoreTrait::Eq {
            let same = self.push_whole_eq(key, "%v", "%w", &mut lines);
            lines.push(format!("  %result = zext i1 {same} to i64"));
            lines.push("  ret i64 %result".to_string());
        } else {
            let order = self.push_cmp(key, "%v", "%w", &mut lines);
            lines.push(format!("  ret i64 {order}"));
        }
        lines.push("}".to_string());
        self.deferred_fn_defs.push(lines);
        format!("@{name}")
    }

    fn check_map_arity(
        &mut self,
        context: &str,
        args: &[ir::Expr],
        count: usize,
        span: crate::span::Span,
    ) -> Option<()> {
        if args.len() == count {
            return Some(());
        }
        let message = format!("{context} expects {count} arguments, found {}", args.len());
        self.map_error("E5010", message, span);
        None
    }

    /// Evaluates the first argument of a call with `count` arguments.
    fn gen_map_operand(
        &mut self,
        context: &str,
        args: &[ir::Expr],
        count: usize,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<MapOperand> {
        self.check_map_arity(context, args, count, span)?;
        let value = self.gen_expr(&args[0], fctx)?;
        let types = self.map_types(&value.ty, context, args[0].span)?;
        let handle =
            self.extract_named_handle_from_value(&value, "Map", context, args[0].span, fctx)?;
        let descriptor = self.map_type_operand(&types);
        Some(MapOperand {
            value,
            handle,
            types,
            descriptor,
        })
    }

    /// Evaluates a key or value argument.
    fn gen_map_element(
        &mut self,
        context: &str,
        arg: &ir::Expr,
        ty: &LType,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let value = self.gen_expr_with_expected(arg, Some(ty), fctx)?;
        let value = self.coerce_value_to_expected(value, ty, arg.span, fctx)?;
        if !self.types_compatible_for_codegen(ty, &value.ty, arg.span) {
            let (expected, found) = (render_type(ty), render_type(&value.ty));
            let message =
                format!("{context} type mismatch: expected '{expected}', found '{found}'");
            self.map_error("E5011", message, arg.span);
            return None;
        }
        Some(value)
    }

    fn map_key_hash(&mut self, key: &Value, fctx: &mut FnCtx) -> String {
        let mut lines = Vec::new();
        let repr = slot_repr(key, &key.ty);
        let hash = self.push_map_hash(&key.ty, &repr, &mut lines);
        fctx.lines.extend(lines);
        hash
    }

    fn gen_map_new_call(
        &mut self,
        name: &str,
        args: &[ir::Expr],
        span: crate::span::Span,
        expected_ty: Option<&LType>,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        self.check_map_arity("new_map", args, 0, span)?;
        let result_ty = self.map_result_ty(name, span, expected_ty)?;
        let types = self.map_types(&result_ty, "new_map", span)?;
        let descriptor = self.map_type_operand(&types);
        let handle = self.emit_map_new(&descriptor, fctx);
        self.build_map_value_from_handle(&result_ty, &handle, span, fctx)
    }

    /// Opens a map and returns its handle.
    fn emit_map_new(&mut self, descriptor: &str, fctx: &mut FnCtx) -> String {
        let slot = self.alloc_entry_slot(&LType::Int, fctx);
        let status = self.new_temp();
        let handle = self.new_temp();
        fctx.lines.extend([
            format!("  {status} = call i64 @aic_rt_map_new(i8* {descriptor}, i64* {slot})"),
            format!("  {handle} = load i64, i64* {slot}"),
        ]);
        handle
    }

    fn gen_map_close_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        self.check_map_arity("close_map", args, 1, span)?;
        let map = self.gen_expr(&args[0], fctx)?;
        let handle =
            self.extract_named_handle_from_value(&map, "Map", "close_map", args[0].span, fctx)?;
        self.emit_handle_close("aic_rt_map_close", &map, &handle, fctx);
        Some(Value {
            ty: LType::Unit,
            repr: None,
        })
    }

    /// `insert` takes over the key and the value.
    fn gen_map_insert_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let map = self.gen_map_operand("insert", args, 3, span, fctx)?;
        let key = self.gen_map_element("insert key", &args[1], &map.types.key, fctx)?;
        let value = self.gen_map_element("insert value", &args[2], &map.types.value, fctx)?;
        let hash = self.map_key_hash(&key, fctx);
        let key = self.own_operand(key, fctx);
        let value = self.own_operand(value, fctx);
        let key = self.value_to_i8_ptr(&key, fctx);
        let value = self.value_to_i8_ptr(&value, fctx);
        fctx.lines.push(format!(
            "  call void @aic_rt_map_insert(i8* {}, i64 {}, i64 {hash}, i8* {key}, i8* {value})",
            map.descriptor, map.handle
        ));
        Some(self.share_value(map.value, fctx))
    }

    /// `aic_map_take_intrinsic(m, key, first)`, the first half of `update`: the two numbers of
    /// the place (`AicMapPlace`), the hash, and a key and a value that belong to the caller.
    fn gen_map_take_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let map = self.gen_map_operand("update", args, 3, span, fctx)?;
        let key = self.gen_map_element("update key", &args[1], &map.types.key, fctx)?;
        let first = self.gen_map_element("update value", &args[2], &map.types.value, fctx)?;
        let hash = self.map_key_hash(&key, fctx);
        let key = self.own_operand(key, fctx);
        let first = self.own_operand(first, fctx);
        let key = self.value_to_i8_ptr(&key, fctx);
        let first = self.value_to_i8_ptr(&first, fctx);
        let place = self.alloc_entry_slot_llvm("[2 x i64]", fctx);
        let place_ptr = self.new_temp();
        let key_slot = self.alloc_entry_slot(&map.types.key, fctx);
        let value_slot = self.alloc_entry_slot(&map.types.value, fctx);
        let [key_ty, value_ty] = [&map.types.key, &map.types.value].map(llvm_slot_type);
        let [out_key, out_value] = std::array::from_fn(|_| self.new_temp());
        fctx.lines.extend([
            format!("  {place_ptr} = bitcast [2 x i64]* {place} to i8*"),
            format!("  {out_key} = bitcast {key_ty}* {key_slot} to i8*"),
            format!("  {out_value} = bitcast {value_ty}* {value_slot} to i8*"),
            format!(
                "  call void @aic_rt_map_take(i8* {}, i64 {}, i64 {hash}, i8* {key}, i8* {first}, i8* {out_key}, i8* {out_value}, i8* {place_ptr})",
                map.descriptor, map.handle
            ),
        ]);
        let mut loaded = |ty: &LType, slot: &str| {
            let llvm_ty = llvm_slot_type(ty);
            let repr = self.new_temp();
            fctx.lines
                .push(format!("  {repr} = load {llvm_ty}, {llvm_ty}* {slot}"));
            Value {
                repr: (*ty != LType::Unit).then_some(repr),
                ty: ty.clone(),
            }
        };
        let key = loaded(&map.types.key, &key_slot);
        let value = loaded(&map.types.value, &value_slot);
        let place = [0, 1].map(|index| {
            let part = self.new_temp();
            fctx.lines.push(format!(
                "  {part} = getelementptr [2 x i64], [2 x i64]* {place}, i64 0, i64 {index}"
            ));
            let repr = self.new_temp();
            fctx.lines.push(format!("  {repr} = load i64, i64* {part}"));
            repr
        });
        let [entry, changes] = place;
        let numbers = [entry, changes, hash].map(|repr| Value {
            ty: LType::Int,
            repr: Some(repr),
        });
        let parts = numbers.into_iter().chain([key, value]).collect::<Vec<_>>();
        let types = parts.iter().map(|part| part.ty.clone()).collect::<Vec<_>>();
        let result = render_applied_type(TUPLE_INTERNAL_NAME, &types);
        let Some(LType::Struct(layout)) = self.parse_type_repr(&result, span) else {
            return None;
        };
        self.build_struct_value(&layout, &parts, span, fctx)
    }

    /// `aic_map_put_back_intrinsic(m, entry, changes, hash, key, value)`, the second half of
    /// `update`.
    fn gen_map_put_back_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let map = self.gen_map_operand("update", args, 6, span, fctx)?;
        let mut numbers = Vec::new();
        for arg in &args[1..4] {
            let number = self.gen_map_element("update place", arg, &LType::Int, fctx)?;
            numbers.push(slot_repr(&number, &number.ty));
        }
        let key = self.gen_map_element("update key", &args[4], &map.types.key, fctx)?;
        let value = self.gen_map_element("update value", &args[5], &map.types.value, fctx)?;
        let key = self.own_operand(key, fctx);
        let value = self.own_operand(value, fctx);
        let key = self.value_to_i8_ptr(&key, fctx);
        let value = self.value_to_i8_ptr(&value, fctx);
        fctx.lines.push(format!(
            "  call void @aic_rt_map_put_back(i8* {}, i64 {}, i64 {}, i8* {key}, i8* {value}, i64 {}, i64 {})",
            map.descriptor, map.handle, numbers[2], numbers[0], numbers[1]
        ));
        Some(self.share_value(map.value, fctx))
    }

    /// Looks a key up and leaves the value to the map. When another thread can reach the
    /// map, the value gets an owner here, see `keep_found_value`.
    pub(super) fn gen_map_peek(
        &mut self,
        node: ir::NodeId,
        map: &Value,
        map_span: crate::span::Span,
        key: &ir::Expr,
        fctx: &mut FnCtx,
    ) -> Option<FoundValue> {
        let types = self.map_types(&map.ty, "get", map_span)?;
        let handle = self.extract_named_handle_from_value(map, "Map", "get", map_span, fctx)?;
        let descriptor = self.map_type_operand(&types);
        let key = self.gen_map_element("get key", key, &types.key, fctx)?;
        let hash = self.map_key_hash(&key, fctx);
        let key = self.value_to_i8_ptr(&key, fctx);
        let slot = self.alloc_entry_slot(&types.value, fctx);
        let ty = llvm_slot_type(&types.value);
        let [out, status, has_value, value, is_owned, owned] =
            std::array::from_fn(|_| self.new_temp());
        fctx.lines.extend([
            format!("  {out} = bitcast {ty}* {slot} to i8*"),
            format!(
                "  {status} = call i64 @aic_rt_map_peek(i8* {descriptor}, i64 {handle}, i64 {hash}, i8* {key}, i8* {out})"
            ),
            format!("  {has_value} = icmp ne i64 {status}, 0"),
            format!("  {value} = load {ty}, {ty}* {slot}"),
        ]);
        let mut keeper = None;
        if self.type_has_shared(&types.value) {
            fctx.lines.extend([
                format!("  {is_owned} = icmp eq i64 {status}, 2"),
                format!("  {owned} = select i1 {is_owned}, {ty} {value}, {ty} zeroinitializer"),
            ]);
            let owned = Value {
                ty: types.value.clone(),
                repr: Some(owned),
            };
            keeper = Some(self.keep_found_value(node, &owned, fctx));
        }
        Some(FoundValue {
            value: Value {
                repr: (types.value != LType::Unit).then_some(value),
                ty: types.value,
            },
            has_value,
            keeper,
        })
    }

    fn gen_map_get_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let map = self.gen_map_operand("get", args, 2, span, fctx)?;
        self.gen_map_lookup(&map, &args[1], span, fctx)
    }

    /// `map.get(map, key)`, whose result has references of its own.
    pub(super) fn gen_map_find(
        &mut self,
        map: &Value,
        map_span: crate::span::Span,
        key: &ir::Expr,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let types = self.map_types(&map.ty, "get", map_span)?;
        let handle = self.extract_named_handle_from_value(map, "Map", "get", map_span, fctx)?;
        let descriptor = self.map_type_operand(&types);
        let map = MapOperand {
            value: map.clone(),
            types,
            handle,
            descriptor,
        };
        self.gen_map_lookup(&map, key, span, fctx)
    }

    fn gen_map_lookup(
        &mut self,
        map: &MapOperand,
        key: &ir::Expr,
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let key = self.gen_map_element("get key", key, &map.types.key, fctx)?;
        let hash = self.map_key_hash(&key, fctx);
        let key = self.value_to_i8_ptr(&key, fctx);
        let value_ty = map.types.value.clone();
        let slot = self.alloc_entry_slot(&value_ty, fctx);
        let llvm_ty = llvm_slot_type(&value_ty);
        let [out, status, found, loaded] = std::array::from_fn(|_| self.new_temp());
        fctx.lines.extend([
            format!("  {out} = bitcast {llvm_ty}* {slot} to i8*"),
            format!(
                "  {status} = call i64 @aic_rt_map_get(i8* {}, i64 {}, i64 {hash}, i8* {key}, i8* {out})",
                map.descriptor, map.handle
            ),
            format!("  {found} = icmp ne i64 {status}, 0"),
            format!("  {loaded} = load {llvm_ty}, {llvm_ty}* {slot}"),
        ]);
        let payload = Value {
            repr: (value_ty != LType::Unit).then_some(loaded),
            ty: value_ty,
        };
        let option = format!("Option[{}]", render_type(&map.types.value));
        let option = self.parse_type_repr(&option, span)?;
        self.wrap_option_with_condition(&option, payload, &found, span, fctx)
    }

    fn gen_map_contains_key_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let map = self.gen_map_operand("contains_key", args, 2, span, fctx)?;
        let key = self.gen_map_element("contains_key key", &args[1], &map.types.key, fctx)?;
        let hash = self.map_key_hash(&key, fctx);
        let key = self.value_to_i8_ptr(&key, fctx);
        let [status, found] = std::array::from_fn(|_| self.new_temp());
        fctx.lines.extend([
            format!(
                "  {status} = call i64 @aic_rt_map_contains(i8* {}, i64 {}, i64 {hash}, i8* {key})",
                map.descriptor, map.handle
            ),
            format!("  {found} = icmp ne i64 {status}, 0"),
        ]);
        Some(Value {
            ty: LType::Bool,
            repr: Some(found),
        })
    }

    fn gen_map_remove_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let map = self.gen_map_operand("remove", args, 2, span, fctx)?;
        let key = self.gen_map_element("remove key", &args[1], &map.types.key, fctx)?;
        let hash = self.map_key_hash(&key, fctx);
        let key = self.value_to_i8_ptr(&key, fctx);
        let entry = map.types.entry_llvm();
        let slot = self.alloc_entry_slot_llvm(&entry, fctx);
        let scratch = self.new_temp();
        fctx.lines.extend([
            format!("  {scratch} = bitcast {entry}* {slot} to i8*"),
            format!(
                "  call void @aic_rt_map_remove(i8* {}, i64 {}, i64 {hash}, i8* {key}, i8* {scratch})",
                map.descriptor, map.handle
            ),
        ]);
        Some(self.share_value(map.value, fctx))
    }

    fn gen_map_clear_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        self.check_map_arity("clear", args, 1, span)?;
        let map = self.gen_expr(&args[0], fctx)?;
        let handle =
            self.extract_named_handle_from_value(&map, "Map", "clear", args[0].span, fctx)?;
        fctx.lines
            .push(format!("  call void @aic_rt_map_clear(i64 {handle})"));
        Some(self.share_value(map, fctx))
    }

    fn gen_map_size_call(
        &mut self,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        self.check_map_arity("size", args, 1, span)?;
        let map = self.gen_expr(&args[0], fctx)?;
        let handle =
            self.extract_named_handle_from_value(&map, "Map", "size", args[0].span, fctx)?;
        let mut lines = Vec::new();
        let slot = self.alloc_entry_slot(&LType::Int, fctx);
        let size = self.push_map_size(&handle, &slot, &mut lines);
        fctx.lines.extend(lines);
        Some(Value {
            ty: LType::Int,
            repr: Some(size),
        })
    }

    pub(super) fn push_map_size(
        &mut self,
        handle: &str,
        slot: &str,
        lines: &mut Vec<String>,
    ) -> String {
        let [status, size] = std::array::from_fn(|_| self.new_temp());
        lines.extend([
            format!("  {status} = call i64 @aic_rt_map_size(i64 {handle}, i64* {slot})"),
            format!("  {size} = load i64, i64* {slot}"),
        ]);
        size
    }

    fn gen_map_items_call(
        &mut self,
        context: &str,
        part: MapPart,
        args: &[ir::Expr],
        span: crate::span::Span,
        fctx: &mut FnCtx,
    ) -> Option<Value> {
        let map = self.gen_map_operand(context, args, 1, span, fctx)?;
        let (key, value) = (render_type(&map.types.key), render_type(&map.types.value));
        let result = match part {
            MapPart::Keys => format!("Vec[{key}]"),
            MapPart::Values => format!("Vec[{value}]"),
            MapPart::Entries => format!("Vec[MapEntry[{key}, {value}]]"),
        };
        let result = self.parse_type_repr(&result, span)?;
        let items_slot = self.alloc_entry_slot_llvm("i8*", fctx);
        let count_slot = self.alloc_entry_slot(&LType::Int, fctx);
        let mut lines = Vec::new();
        let slots = [&items_slot[..], &count_slot];
        let (items, count) =
            self.push_map_items(&map.descriptor, &map.handle, part, slots, &mut lines);
        fctx.lines.extend(lines);
        self.build_vec_value_from_raw_i8_ptr(&result, &items, &count, span, fctx)
    }

    /// The buffer and the length for a `Vec` with a part of the map, in the
    /// order of the map.
    pub(super) fn push_map_items(
        &mut self,
        descriptor: &str,
        handle: &str,
        part: MapPart,
        [items_slot, count_slot]: [&str; 2],
        lines: &mut Vec<String>,
    ) -> (String, String) {
        let [items, count] = std::array::from_fn(|_| self.new_temp());
        lines.extend([
            format!(
                "  call void @aic_rt_map_items(i8* {descriptor}, i64 {handle}, i64 {}, i8** {items_slot}, i64* {count_slot})",
                part as i64
            ),
            format!("  {items} = load i8*, i8** {items_slot}"),
            format!("  {count} = load i64, i64* {count_slot}"),
        ]);
        (items, count)
    }
}
