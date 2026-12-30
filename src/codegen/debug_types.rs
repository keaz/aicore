//! The types of variables in the debug information, and the layout of values.
//!
//! LLVM lays out the types that `llvm_type` writes, but debug information needs each
//! offset as a number. So this file has the rules of LLVM for them: every part starts at
//! a multiple of its alignment, and the size is a multiple of the largest alignment. A
//! test compares the numbers with those of clang.
//!
//! A change of `llvm_type` for a struct, `String` or `Vec` needs one here, in [`Layout::push`] and
//! in `Generator::debug_type`. `enum_layout` knows the places in an enum.

use super::debug_info::{Place, Variable};
use super::generator_memory::is_vec_type;
use super::*;
use crate::ast::DISCARD_BINDING;

const POINTER_SIZE: u64 = 8;
const DROP_FLAG_SIZE: u64 = 8;

/// Marks the text of a node for the clang versions whose 128-bit integers start at a
/// multiple of 8 on x86-64. The later ones follow the ABI of C with 16.
const OLD_X86_64: &str = " ; x86-64 before LLVM 18: ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Layout {
    size: u64,
    align: u64,
}

#[cfg(test)]
thread_local! {
    pub(super) static FIELD_PLACEMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Layout {
    const fn of(size: u64) -> Self {
        Self { size, align: size }
    }

    const fn words(count: u64) -> Self {
        Self {
            size: count * POINTER_SIZE,
            align: POINTER_SIZE,
        }
    }

    const EMPTY: Self = Self { size: 0, align: 1 };

    /// Place fields in LLVM order. With no interior backtracking the current
    /// end suffices. The member node consumes the offset immediately.
    fn push(&mut self, part: Self) -> (u64, u64) {
        #[cfg(test)]
        FIELD_PLACEMENTS.set(FIELD_PLACEMENTS.get() + 1);
        let offset = self.size.next_multiple_of(part.align);
        self.size = offset + part.size;
        self.align = self.align.max(part.align);
        (offset, part.size)
    }

    fn finish(mut self, drop_flag: bool) -> Self {
        if drop_flag {
            self.push(Self::of(DROP_FLAG_SIZE));
        }
        if self.size == 0 {
            self.push(Self::of(1));
        }
        self.size = self.size.next_multiple_of(self.align);
        self
    }
}

// Both target layouts are emitted together into the same module.
const ALIGNMENTS: [u64; 2] = [16, 8];

fn index_of(align: u64) -> usize {
    debug_assert!(ALIGNMENTS.contains(&align));
    usize::from(align == 8)
}

fn layout_of(ty: &LType, int128_align: u64) -> Layout {
    match ty {
        LType::Bool | LType::Unit | LType::Int8 | LType::UInt8 => Layout::of(1),
        LType::Int16 | LType::UInt16 => Layout::of(2),
        LType::Int32 | LType::UInt32 | LType::Float32 | LType::Char => Layout::of(4),
        LType::Int
        | LType::ISize
        | LType::USize
        | LType::Int64
        | LType::UInt64
        | LType::Float64
        | LType::Ref { .. } => Layout::of(8),
        LType::Int128 | LType::UInt128 => Layout {
            size: 16,
            align: int128_align,
        },
        LType::Fn(_) | LType::DynTrait(_) => Layout::words(2),
        LType::String | LType::Async(_) => Layout::words(3),
        LType::Struct(record) => {
            // A recursive type can reach an unfinished container through a
            // pointer. Here only its physical fields determine the size.
            let mut result = Layout::EMPTY;
            for field in &record.fields {
                result.push(layout_of(&field.ty, int128_align));
            }
            result.finish(record.drop_flag)
        }
        LType::Enum(_) => {
            let (size, align) = enum_layout::size_and_align(&llvm_type(ty), int128_align);
            Layout { size, align }
        }
    }
}

/// The offset and size of an address or length.
fn word(index: u64) -> (u64, u64) {
    (index * POINTER_SIZE, POINTER_SIZE)
}

/// A node whose numbers depend on the alignment of 128-bit integers.
fn node_for_both(text: impl Fn(u64) -> String) -> String {
    let (new, old) = (text(16), text(8));
    if new == old {
        new
    } else {
        format!("{new}{OLD_X86_64}{old}")
    }
}

/// `llvm_ir` for a clang that lays out 128-bit integers in the old way.
pub(super) fn with_old_layout(llvm_ir: &str) -> String {
    let llvm_ir = enum_layout::with_old_layout(llvm_ir);
    if !llvm_ir.contains(OLD_X86_64) {
        return llvm_ir;
    }
    let mut result = String::with_capacity(llvm_ir.len());
    for line in llvm_ir.split_inclusive('\n') {
        match line.split_once(OLD_X86_64) {
            Some((new, old)) if line.starts_with('!') => {
                let id = new.split_once(" = ").map_or(new, |(id, _)| id);
                result.push_str(&format!("{id} = {old}"));
            }
            _ => result.push_str(line),
        }
    }
    result
}

/// Whether a 128-bit integer starts at a multiple of 8 for this clang, and not of 16 as in C.
pub(super) fn has_old_layout(target_triple: Option<&str>, clang: &ToolchainInfo) -> bool {
    let is_x86_64 = match target_triple {
        Some(target) => target.starts_with("x86_64"),
        None => cfg!(target_arch = "x86_64"),
    };
    // Apple has version numbers of its own: 16 is LLVM 17, 17 is LLVM 19, and 21 is LLVM 21.
    let is_apple = clang.clang_version.contains("Apple");
    let first_new = match (is_x86_64, is_apple) {
        (true, true) => 17,
        (true, false) => 18,
        (false, true) => 21,
        (false, false) => 20,
    };
    (is_x86_64 || target_is_wasm(target_triple)) && clang.llvm_major < first_new
}

/// The line in front of a module for `clang`. Without it, LLVM reads the module with a layout
/// of its own, and gives a place on the stack the alignment of that layout: 8 for a 128-bit
/// integer. The optimizer then knows the layout of the target and uses instructions for a
/// multiple of 16, which stop a program on x86-64. `clang` puts the whole layout of the target
/// in place of this one, so it only has what decides an alignment.
pub(super) fn data_layout(target_triple: Option<&str>, has_old_layout: bool) -> String {
    let pointers = match target_is_wasm(target_triple) {
        true => "-p:32:32",
        false => "",
    };
    let int128 = match has_old_layout {
        true => "",
        false => "-i128:128",
    };
    format!("target datalayout = \"e{pointers}-i64:64{int128}\"\n")
}

/// The names that the compiler makes are not in the source.
fn is_in_source(name: &str) -> bool {
    name != DISCARD_BINDING
        && !name.contains('$')
        && !name.starts_with("__aic_")
        && !name.starts_with(crate::typecheck::FOR_ITER_BINDING_PREFIX)
        && !crate::parser::is_destructured_temporary(name)
}

impl Generator<'_> {
    /// The place of the byte `offset` of the file of the current function.
    pub(super) fn debug_place(&self, offset: usize, fctx: &FnCtx) -> Option<Place> {
        let (scope, debug) = (fctx.debug_scope?, self.debug.as_ref()?);
        let locals = fctx.vars.iter().flat_map(BTreeMap::values);
        debug.place(scope, locals.map(|local| local.ptr.as_str()), offset)
    }

    /// Notes the variable `name` for a debugger, once it has its value. A parameter has
    /// the number `argument`, and the first one is 1.
    pub(super) fn note_variable(&mut self, name: &str, argument: Option<usize>, fctx: &mut FnCtx) {
        let has_variables = self.debug.as_ref().is_some_and(|debug| debug.has_variables);
        let Some(function) = fctx.debug_scope.filter(|_| has_variables) else {
            return;
        };
        if fctx.terminated || !is_in_source(name) {
            return;
        }
        let Some(local) = find_local(&fctx.vars, name) else {
            return;
        };
        // The step of a loop over a `Vec` is no value of the source.
        if generator_borrow::is_vec_loop_step(&local.ty) {
            return;
        }
        let ty = self.debug_type(&local.ty);
        let debug = self.debug.as_mut().expect("debug information");
        let variable = Variable {
            name,
            argument,
            ty,
            llvm_type: &llvm_slot_type(&local.ty),
            address: &local.ptr,
            is_indirect: local.indirect,
        };
        if let Some((note, place)) = debug.variable(function, fctx.debug_place, &variable) {
            fctx.lines.push(note);
            fctx.set_place(place);
        }
    }

    /// The number of the node for `ty`.
    fn debug_type(&mut self, ty: &LType) -> usize {
        let name = render_type(ty);
        let debug = self.debug.as_mut().expect("debug information");
        if let Some(known) = debug.types.get(&name) {
            return *known;
        }
        // A type can contain itself through a `Box` or a `Vec`.
        let id = debug.push(String::new());
        debug.types.insert(name.clone(), id);
        let shown = escape_llvm_string(&crate::type_names::written(&name));
        let node = self.debug_type_node(ty, &shown, id);
        self.debug
            .as_mut()
            .expect("debug information")
            .set(id, node);
        id
    }

    fn debug_type_node(&mut self, ty: &LType, name: &str, id: usize) -> String {
        let number = |encoding: &str| {
            let bits = layout_of(ty, 16).size * 8;
            format!("!DIBasicType(name: \"{name}\", size: {bits}, encoding: {encoding})")
        };
        let mut aggregate = None;
        let members = match ty {
            LType::Int
            | LType::ISize
            | LType::Int8
            | LType::Int16
            | LType::Int32
            | LType::Int64
            | LType::Int128 => return number("DW_ATE_signed"),
            LType::USize
            | LType::UInt8
            | LType::UInt16
            | LType::UInt32
            | LType::UInt64
            | LType::UInt128 => return number("DW_ATE_unsigned"),
            LType::Float32 | LType::Float64 => return number("DW_ATE_float"),
            LType::Bool => return number("DW_ATE_boolean"),
            LType::Char => {
                // GDB uses the name char32_t to read one code point. With only DW_ATE_UTF
                // it reads four UTF-8 bytes, and can crash on the bytes of another variant.
                let scalar = self.debug_node("base of Char", || {
                    "!DIBasicType(name: \"char32_t\", size: 32, encoding: DW_ATE_UTF)".to_string()
                });
                return format!(
                    "!DIDerivedType(tag: DW_TAG_typedef, name: \"{name}\", baseType: !{scalar})"
                );
            }
            LType::Ref { target, .. } => {
                let target = self.debug_type(target);
                return pointer(target);
            }
            LType::Unit => Vec::new(),
            LType::String => {
                let bytes = self.debug_node("Byte", || {
                    "!DIBasicType(name: \"Byte\", size: 8, encoding: DW_ATE_unsigned_char)"
                        .to_string()
                });
                let bytes = self.debug_node("Byte*", || pointer(bytes));
                let int = self.debug_type(&LType::Int);
                vec![
                    self.member("ptr", bytes, |_| word(0)),
                    self.member("len", int, |_| word(1)),
                    self.member("cap", int, |_| word(2)),
                ]
            }
            LType::Fn(_) => self.addresses(&["code", "captured"]),
            LType::DynTrait(_) => self.addresses(&["value", "methods"]),
            LType::Async(_) => self.addresses(&["frame", "poll", "drop"]),
            LType::Struct(layout) => {
                let mut layouts = [Layout::EMPTY; 2];
                let contents = self.contents_of_container(ty);
                let mut members = Vec::with_capacity(layout.fields.len());
                for (index, field) in layout.fields.iter().enumerate() {
                    // `Vec` and `Box` keep the address of their contents in an `Int`.
                    let (name, node) = match &contents {
                        Some((name, contents)) if index == 0 => {
                            let contents = self.debug_type(contents);
                            let key = format!("contents of {}", layout.repr);
                            (*name, self.debug_node(&key, || pointer(contents)))
                        }
                        _ => (field.name.as_str(), self.debug_type(&field.ty)),
                    };
                    let sizes = self
                        .debug
                        .as_ref()
                        .and_then(|debug| debug.layouts.get(&node))
                        .copied()
                        .unwrap_or_else(|| ALIGNMENTS.map(|align| layout_of(&field.ty, align)));
                    let places = [layouts[0].push(sizes[0]), layouts[1].push(sizes[1])];
                    members.push(self.member(name, node, |align| places[index_of(align)]));
                }
                aggregate = Some(layouts.map(|value| value.finish(layout.drop_flag)));
                members
            }
            LType::Enum(layout) => {
                // The address in the only payload can stand for the number of the variant.
                // Then only the other variant has a value with a name.
                let llvm = llvm_type(ty);
                let fields = ALIGNMENTS.map(|align| enum_layout::debug_layout(&llvm, align));
                aggregate = Some(fields.each_ref().map(|layout| Layout {
                    size: layout.size,
                    align: layout.align,
                }));
                let place = |index: usize, align| fields[index_of(align)].places[index];
                let empty = enum_layout::variant_without_address(&llvm);
                let names = layout.variants.iter().enumerate();
                let names = names.filter(|(index, _)| empty.is_none_or(|empty| *index == empty));
                let names = names.map(|(index, variant)| {
                    let name = escape_llvm_string(&variant.name);
                    let value = if empty.is_some() { 0 } else { index };
                    format!("!DIEnumerator(name: \"{name}\", value: {value})")
                });
                let names = names.collect::<Vec<_>>();
                let bits = place(0, 16).1 * 8;
                let number = match bits {
                    8 => LType::UInt8,
                    16 => LType::UInt16,
                    32 => LType::UInt32,
                    _ => LType::UInt64,
                };
                let debug = self.debug.as_mut().expect("debug information");
                let names = names.into_iter().map(|node| debug.push(node));
                let names = list(&names.collect::<Vec<_>>());
                let tag = self.debug_type(&number);
                let tag = self.debug_node(&format!("variant of {}", layout.repr), || {
                    format!("distinct !DICompositeType(tag: DW_TAG_enumeration_type, name: \"{name} variant\", size: {bits}, baseType: !{tag}, elements: {names})")
                });
                let mut members = vec![self.member("variant", tag, |align| place(0, align))];
                for (index, variant) in layout.variants.iter().enumerate() {
                    let Some(payload) = &variant.payload else {
                        continue;
                    };
                    let node = self.debug_type(payload);
                    members.push(self.member(&variant.name, node, |align| place(index + 1, align)));
                }
                members
            }
        };
        let members = list(&members);
        if let Some(layouts) = aggregate {
            self.debug
                .as_mut()
                .expect("debug information")
                .layouts
                .insert(id, layouts);
        }
        node_for_both(|align| {
            let layout =
                aggregate.map_or_else(|| layout_of(ty, align), |known| known[index_of(align)]);
            let bits = layout.size * 8;
            format!("distinct !DICompositeType(tag: DW_TAG_structure_type, name: \"{name}\", size: {bits}, elements: {members})")
        })
    }

    /// What the first field of a `Vec` or a `Box` points to, and the name for it.
    fn contents_of_container(&mut self, ty: &LType) -> Option<(&'static str, LType)> {
        if let Some(contents) = self.box_contents(ty) {
            return Some(("value", contents));
        }
        match ty {
            LType::Struct(layout) if is_vec_type(ty) => {
                let element = self.vec_element_type(&layout.repr, crate::span::Span::new(0, 0));
                Some(("ptr", element?))
            }
            _ => None,
        }
    }

    fn addresses(&mut self, names: &[&str]) -> Vec<usize> {
        let address = self.debug_node("address", || {
            "!DIDerivedType(tag: DW_TAG_pointer_type, baseType: null, size: 64)".to_string()
        });
        let mut members = Vec::with_capacity(names.len());
        for (index, name) in names.iter().enumerate() {
            members.push(self.member(name, address, |_| word(index as u64)));
        }
        members
    }

    /// The node with the name `key`, which is no name of a type in the source.
    fn debug_node(&mut self, key: &str, node: impl FnOnce() -> String) -> usize {
        let debug = self.debug.as_mut().expect("debug information");
        if let Some(known) = debug.types.get(key) {
            return *known;
        }
        let id = debug.push(node());
        debug.types.insert(key.to_string(), id);
        id
    }

    /// A member of a structure. `place` gives its offset and its size for an alignment of
    /// 128-bit integers.
    fn member(&mut self, name: &str, ty: usize, place: impl Fn(u64) -> (u64, u64)) -> usize {
        // The names of C start with no digit, and debuggers leave out a member like this.
        let start = if name.starts_with(|c: char| c.is_ascii_digit()) {
            "_"
        } else {
            ""
        };
        let name = escape_llvm_string(name);
        let node = node_for_both(|align| {
            let (offset, size) = place(align);
            let (offset, size) = (offset * 8, size * 8);
            format!("!DIDerivedType(tag: DW_TAG_member, name: \"{start}{name}\", baseType: !{ty}, size: {size}, offset: {offset})")
        });
        self.debug.as_mut().expect("debug information").push(node)
    }
}

fn pointer(target: usize) -> String {
    format!("!DIDerivedType(tag: DW_TAG_pointer_type, baseType: !{target}, size: 64)")
}

fn list(nodes: &[usize]) -> String {
    let nodes = nodes.iter().map(|id| format!("!{id}"));
    format!("!{{{}}}", nodes.collect::<Vec<_>>().join(", "))
}
