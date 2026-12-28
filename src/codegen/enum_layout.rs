//! How an enum lies in memory.
//!
//! The generator writes an enum as a structure with the number of the variant, a field for
//! the payload of each variant, and the drop flag. Only one payload has a value at a time,
//! so in memory all of them share one area. [`share_payloads`] translates the instructions
//! with a field of an enum at the end, when all functions exist. Until then no code may
//! touch the payload of a variant that the value does not have.
//!
//! The area has a word for each group of parts that overlap. The word has the type of the
//! parts when they agree, and an integer of the size of the largest one when they do not. A
//! payload has the same layout in the area as alone, so its address works too.
//!
//! An enum of a variant without a payload, and of one whose payload is or has a box, a
//! closure or a trait object, has no number: the address in the payload is never zero. The
//! memory of the variant without a payload is all zero. That matters when a pattern moved
//! the address out of the payload: such a value looks like the other variant, but it still
//! owns the rest of its payload, see [`has_address_in_part`].

use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::async_keep::{operation, part_type, set_register, split_parts, type_at};
use super::type_names;
use super::EnumStorage;

/// The number of the variant in the code of the generator.
const NUMBER_TYPE: &str = "i32";
/// The payload `()` there. It has no value.
const UNIT_TYPE: &str = "i8";
/// The field of the area in an enum with a number.
const AREA: usize = 1;

thread_local! {
    static STORAGE: Cell<EnumStorage> = const { Cell::new(EnumStorage::Pointers64) };
    /// The enums of the program that this thread translates, by the name of the type.
    static ENUMS: RefCell<BTreeMap<String, Rc<EnumLayout>>> =
        const { RefCell::new(BTreeMap::new()) };
}

/// The payload of a variant.
pub(super) enum Payload {
    None,
    Unit,
    /// A value of this type.
    Value(String),
}

/// An enum as the generator writes it.
pub(super) struct Variants {
    pub(super) payloads: Vec<Payload>,
    /// The type of the drop flag.
    pub(super) drop_flag: Option<&'static str>,
    /// Where the first payload that is a value has an address that is never zero.
    pub(super) address: Option<Vec<usize>>,
}

#[derive(Debug, PartialEq)]
struct EnumLayout {
    number: Number,
    /// Where the payload of each variant is, and the drop flag after them.
    places: Vec<Place>,
    /// The type with the fields that the memory has.
    text: String,
}

/// How a value shows its variant.
#[derive(Debug, PartialEq)]
enum Number {
    /// In the first field, which has this type.
    Field(&'static str),
    /// It has the variant `some` when the address of type `ty` at `path` is not zero, and
    /// the variant `none` otherwise.
    Address {
        path: Vec<usize>,
        ty: String,
        some: usize,
        none: usize,
    },
}

#[derive(Debug, Clone, PartialEq)]
enum Place {
    /// A field with the type of the payload.
    Field(usize),
    /// The words of the area. `ty` is the type of the payload.
    Words { ty: String, parts: Vec<Part> },
    /// There is no value to store.
    Nowhere,
}

/// A number or an address in a payload.
#[derive(Debug, Clone, PartialEq)]
struct Part {
    path: Vec<usize>,
    ty: String,
    offset: u64,
    size: u64,
    word: Word,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Word {
    /// The field in the area.
    index: usize,
    ty: String,
    offset: u64,
    size: u64,
}

/// Forgets the enums of the program before.
pub(super) fn start(storage: EnumStorage) {
    STORAGE.set(storage);
    ENUMS.take();
}

/// The name of the type of an enum. Two enums have the same name only when their layouts are
/// equal: `Option[Int8]` and `Result[Int8, ()]` have the same fields, but not the same
/// places for their payloads.
pub(super) fn name_for(variants: &Variants) -> String {
    let payloads = variants.payloads.iter().map(|payload| match payload {
        Payload::Value(ty) => ty.as_str(),
        Payload::None | Payload::Unit => UNIT_TYPE,
    });
    let fields: Vec<_> = std::iter::once(NUMBER_TYPE)
        .chain(payloads)
        .chain(variants.drop_flag)
        .collect();
    let layout = EnumLayout::of(variants);
    let name = type_names::name_of_enum(&structure(&fields), &format!("{layout:?}"));
    ENUMS.with_borrow_mut(|enums| match enums.get(&name) {
        Some(known) => assert_eq!(**known, layout, "two enums have the name {name}"),
        None => {
            enums.insert(name.clone(), layout.into());
        }
    });
    name
}

fn structure(fields: &[impl AsRef<str>]) -> String {
    let fields: Vec<_> = fields.iter().map(AsRef::as_ref).collect();
    format!("{{ {} }}", fields.join(", "))
}

fn enum_with_name(name: &str) -> Option<Rc<EnumLayout>> {
    if !type_names::has_name(name) {
        return None;
    }
    ENUMS.with_borrow(|enums| enums.get(name).cloned())
}

impl EnumLayout {
    fn of(variants: &Variants) -> Self {
        Self::without_number(variants).unwrap_or_else(|| Self::with_number(variants))
    }

    fn without_number(variants: &Variants) -> Option<Self> {
        let address = variants.address.as_ref();
        let address = address.filter(|_| variants.drop_flag.is_none())?;
        let (some, none, ty) = match &variants.payloads[..] {
            [Payload::None, Payload::Value(ty)] => (1, 0, ty),
            [Payload::Value(ty), Payload::None] => (0, 1, ty),
            _ => return None,
        };
        let mut places = vec![Place::Nowhere; 2];
        places[some] = Place::Field(0);
        let mut address_ty = ty.to_string();
        for index in address {
            address_ty = part_type(&address_ty, *index)?;
        }
        Some(Self {
            number: Number::Address {
                path: [&[0], &address[..]].concat(),
                ty: address_ty,
                some,
                none,
            },
            places,
            text: structure(&[ty]),
        })
    }

    fn with_number(variants: &Variants) -> Self {
        // One byte is enough as long as it has a value for each variant.
        let number = match variants.payloads.len() {
            0..=0x100 => "i8",
            0x101..=0x1_0000 => "i16",
            _ => NUMBER_TYPE,
        };
        let mut fields = vec![number.to_string()];
        let types = variants
            .payloads
            .iter()
            .filter_map(|payload| match payload {
                Payload::Value(ty) => Some(ty.as_str()),
                Payload::None | Payload::Unit => None,
            });
        let mut places: BTreeMap<&str, Place> = BTreeMap::new();
        let mut shared: Vec<(&str, Vec<Part>)> = Vec::new();
        let mut apart = Vec::new();
        for ty in types {
            if places.insert(ty, Place::Nowhere).is_none() {
                match parts_of(ty) {
                    Some(parts) => shared.push((ty, parts)),
                    // Not each `clang` puts a 128-bit integer at the same place.
                    None => apart.push(ty),
                }
            }
        }
        if let [(ty, _)] = shared[..] {
            places.insert(ty, Place::Field(AREA));
            fields.push(ty.to_string());
        } else if !shared.is_empty() {
            let area = words_for(&mut shared);
            for (ty, parts) in shared {
                let place = if ty == area {
                    Place::Field(AREA)
                } else {
                    let ty = ty.to_string();
                    Place::Words { ty, parts }
                };
                places.insert(ty, place);
            }
            fields.push(area);
        }
        for ty in apart {
            places.insert(ty, Place::Field(fields.len()));
            fields.push(ty.to_string());
        }
        let is_unit = |payload: &Payload| matches!(payload, Payload::Unit);
        if fields.len() == AREA && variants.payloads.iter().any(is_unit) {
            // Code can write a `()` to its address.
            fields.push(UNIT_TYPE.to_string());
        }
        let mut places: Vec<_> = (variants.payloads.iter())
            .map(|payload| match payload {
                Payload::Value(ty) => places[ty.as_str()].clone(),
                Payload::None | Payload::Unit => Place::Nowhere,
            })
            .collect();
        if let Some(flag) = variants.drop_flag {
            places.push(Place::Field(fields.len()));
            fields.push(flag.to_string());
        }
        Self {
            number: Number::Field(number),
            places,
            text: structure(&fields),
        }
    }
}

// Sizes

/// The size and the alignment of a type, and the offsets of its fields when it has some.
/// `None` for a type that the generator does not write.
fn measure(ty: &str, int128_align: u64) -> Option<(u64, u64, Vec<u64>)> {
    let number = match ty {
        "i1" | "i8" => 1,
        "i16" => 2,
        "i32" | "float" => 4,
        "i64" | "double" => 8,
        "i128" => return Some((16, int128_align, Vec::new())),
        _ if is_pointer(ty) => match STORAGE.get() {
            EnumStorage::Pointers32 => 4,
            EnumStorage::Pointers64 | EnumStorage::FieldPerVariant => 8,
        },
        _ => {
            if let Some(size) = padding(ty) {
                return Some((size, 1, Vec::new()));
            }
            let fields = fields_of(ty)?;
            let mut offsets = Vec::with_capacity(fields.len());
            let (size, align) =
                measure_fields(&fields, int128_align, |offset, _| offsets.push(offset))?;
            return Some((size, align, offsets));
        }
    };
    Some((number, number, Vec::new()))
}

fn measure_fields(
    fields: &[String],
    int128_align: u64,
    mut record: impl FnMut(u64, u64),
) -> Option<(u64, u64)> {
    let (mut end, mut align) = (0u64, 1);
    for field in fields {
        let (size, field_align, _) = measure(field, int128_align)?;
        let offset = end.next_multiple_of(field_align);
        record(offset, size);
        end = offset + size;
        align = align.max(field_align);
    }
    Some((end.next_multiple_of(align), align))
}

/// The size of `[3 x i8]`, which is only in an area.
fn padding(ty: &str) -> Option<u64> {
    ty.strip_prefix('[')?.strip_suffix(" x i8]")?.parse().ok()
}

/// The types of the fields that a structure has in memory.
fn fields_of(ty: &str) -> Option<Vec<String>> {
    let text: Rc<str> = match enum_with_name(ty) {
        Some(layout) => layout.text.as_str().into(),
        None => type_names::text_of(ty).unwrap_or_else(|| ty.into()),
    };
    let fields = text.strip_prefix('{')?.strip_suffix('}')?;
    let fields = split_parts(fields.trim()).into_iter();
    Some(fields.map(str::to_string).collect())
}

/// The size and the alignment of an enum.
pub(super) fn size_and_align(ty: &str, int128_align: u64) -> (u64, u64) {
    let (size, align, _) = measure(ty, int128_align).expect("the size of an enum");
    (size, align)
}

pub(super) struct DebugLayout {
    pub(super) size: u64,
    pub(super) align: u64,
    /// The discriminator, payloads in source order, then the optional drop flag.
    pub(super) places: Vec<(u64, u64)>,
}

/// Measure the physical fields once for a target, even when many variants
/// have the same place or use the same payload area.
pub(super) fn debug_layout(ty: &str, int128_align: u64) -> DebugLayout {
    let layout = enum_with_name(ty).expect("the layout of an enum");
    let fields = fields_of(ty).expect("the fields of an enum");
    let mut physical = Vec::with_capacity(fields.len());
    let (size, align) = measure_fields(&fields, int128_align, |offset, size| {
        physical.push((offset, size))
    })
    .expect("enum field layout");
    let size_of = |ty| measure(ty, int128_align).expect("enum payload layout").0;
    let tag = match &layout.number {
        Number::Field(_) => physical[0],
        Number::Address { path, ty, .. } => {
            let (mut start, mut part) = (physical[path[0]].0, fields[path[0]].clone());
            for index in &path[1..] {
                start += measure(&part, int128_align).expect("address field").2[*index];
                part = fields_of(&part).expect("a part").swap_remove(*index);
            }
            (start, size_of(ty))
        }
    };
    let mut places = Vec::with_capacity(layout.places.len() + 1);
    places.push(tag);
    places.extend(layout.places.iter().map(|place| match place {
        Place::Field(field) => physical[*field],
        Place::Words { ty, .. } => (physical[AREA].0, size_of(ty)),
        Place::Nowhere => (0, 1), // A unit payload has no storage.
    }));
    DebugLayout {
        size,
        align,
        places,
    }
}

/// The variant that a value has when its address is zero, for an enum without a number.
pub(super) fn variant_without_address(ty: &str) -> Option<usize> {
    match enum_with_name(ty)?.number {
        Number::Field(_) => None,
        Number::Address { none, .. } => Some(none),
    }
}

/// Whether the address that shows the variant is in a part of the payload, and not in the
/// payload itself. Then the address can move out alone.
pub(super) fn has_address_in_part(ty: &str) -> bool {
    enum_with_name(ty).is_some_and(
        |layout| matches!(&layout.number, Number::Address { path, .. } if path.len() > 2),
    )
}

/// The numbers and addresses in a value. `None` when their places differ between targets
/// that the code does not know.
fn parts_of(ty: &str) -> Option<Vec<Part>> {
    fn collect(ty: &str, path: &mut Vec<usize>, offset: u64, out: &mut Vec<Part>) -> Option<()> {
        if padding(ty).is_some() {
            return Some(());
        }
        // Any alignment is good: a type with a 128-bit integer has no parts.
        let (size, _, offsets) = measure(ty, 16)?;
        let Some(fields) = fields_of(ty) else {
            let part = Part {
                path: path.clone(),
                ty: ty.to_string(),
                offset,
                size,
                word: Word::default(),
            };
            out.push(part);
            return (ty != "i128").then_some(());
        };
        for (index, (field, start)) in fields.iter().zip(offsets).enumerate() {
            path.push(index);
            collect(field, path, offset + start, out)?;
            path.pop();
        }
        Some(())
    }
    let mut parts = Vec::new();
    collect(ty, &mut Vec::new(), 0, &mut parts)?;
    Some(parts)
}

/// Gives each part its word, and returns the type of the area.
fn words_for(payloads: &mut [(&str, Vec<Part>)]) -> String {
    // Each part starts at a multiple of its size, and all sizes are powers of two. So two
    // parts are apart, or one of them is in the other one.
    let mut parts: Vec<&mut Part> = (payloads.iter_mut()).flat_map(|(_, parts)| parts).collect();
    parts.sort_by_key(|part| (part.offset, Reverse(part.size)));
    let mut words: Vec<Word> = Vec::new();
    for part in &parts {
        match words.last_mut() {
            Some(word) if part.offset < word.offset + word.size => {
                let is_whole = part.size == word.size;
                if is_whole && part.ty == word.ty {
                    continue;
                }
                word.ty = match is_whole && is_pointer(&part.ty) && is_pointer(&word.ty) {
                    true => "i8*".to_string(),
                    false => format!("i{}", word.size * 8),
                };
            }
            _ => words.push(Word {
                index: 0,
                ty: part.ty.clone(),
                offset: part.offset,
                size: part.size,
            }),
        }
    }
    let mut fields = Vec::new();
    let mut end = 0u64;
    for word in &mut words {
        // The end of a structure in a payload can be more than its alignment asks for.
        if end.next_multiple_of(word.size) < word.offset {
            fields.push(format!("[{} x i8]", word.offset - end));
        }
        word.index = fields.len();
        fields.push(word.ty.clone());
        end = word.offset + word.size;
    }
    for part in parts {
        let is_around = |word: &&Word| part.offset < word.offset + word.size;
        part.word = words.iter().find(is_around).cloned().expect("a word");
    }
    structure(&fields)
}

// Instructions

/// Gives the payloads of each enum one area.
pub(super) fn share_payloads(lines: &mut Vec<String>) {
    if STORAGE.get() == EnumStorage::FieldPerVariant {
        return;
    }
    let enums = ENUMS.with_borrow(Clone::clone);
    if !enums.is_empty() {
        let mut out = Vec::with_capacity(lines.len());
        for line in std::mem::take(lines) {
            match translate(&line) {
                Some(steps) => out.extend(steps),
                None => out.push(line),
            }
        }
        *lines = out;
    }
    for (name, layout) in enums {
        type_names::set_text(&name, &layout.text);
    }
}

/// The instructions for one that names a field of an enum. `None` when there is no enum on
/// its path.
///
/// Each other line has to be clear. `clang` does not see it when the field of an address
/// keeps its old number.
fn translate(line: &str) -> Option<Vec<String>> {
    if !line.contains(type_names::PREFIX) {
        return None;
    }
    let (name, operands) = operation(line);
    let first = match name {
        "extractvalue" => 1,
        "insertvalue" => 2,
        "getelementptr" => 3,
        _ => {
            clear(line, (!has_hidden_access(line)).then_some(()));
            return None;
        }
    };
    let result = clear(line, set_register(line));
    let mut operands = split_parts(operands);
    let notes = match operands.iter().position(|operand| operand.starts_with('!')) {
        Some(at) => format!(", {}", operands.split_off(at).join(", ")),
        None => String::new(),
    };
    let numbers = clear(line, operands.get(first..)).iter();
    let numbers: Vec<Option<usize>> = numbers
        .map(|index| index.rsplit(' ').next()?.parse().ok())
        .collect();
    let whole = operands[0];
    let whole = whole.strip_prefix("inbounds ").unwrap_or(whole);
    let ty = type_at(whole);
    // All items of an array have the same type, so their index can come from a register.
    let path: Vec<usize> = numbers.iter().map(|it| it.unwrap_or(0)).collect();
    clear(line, find_enum(ty, &path))?;
    clear(line, (!numbers.contains(&None)).then_some(()));
    let mut steps = Steps {
        result,
        all: Vec::new(),
    };
    let made = match name {
        "extractvalue" => steps.extract(ty, whole[ty.len()..].trim(), &path),
        "insertvalue" => {
            let part_ty = type_at(operands[1]);
            let part = (part_ty, operands[1][part_ty.len()..].trim());
            steps.insert(ty, whole[ty.len()..].trim(), part, &path)
        }
        _ => {
            let (_, address) = clear(line, operands[1].rsplit_once(' '));
            steps.address(ty, address, operands[2], &path)
        }
    };
    Some(steps.finish(&made, &notes))
}

/// `found`, which a line with a field of an enum always has.
fn clear<T>(line: &str, found: Option<T>) -> T {
    found.unwrap_or_else(|| panic!("internal error: which field of an enum is it in `{line}`?"))
}

/// Whether `line` names a part of a value where [`operation`] does not see it: after other
/// spaces than usual, or behind another line. The text of a constant can say anything.
fn has_hidden_access(line: &str) -> bool {
    let has_code = line.starts_with(' ') || line.contains('\n');
    let accesses = [" = extractvalue ", " = insertvalue ", " = getelementptr "];
    has_code && accesses.iter().any(|access| line.contains(access))
}

/// An enum around a part: how many steps lead to it, and its type.
type EnumOnPath = (usize, String, Rc<EnumLayout>);

/// The first enum around the part of `ty` at `path`, or `Some(None)` when there is none.
/// `None` when the path does not fit the type.
fn find_enum(ty: &str, path: &[usize]) -> Option<Option<EnumOnPath>> {
    let mut ty = ty.to_string();
    for (at, index) in path.iter().enumerate() {
        if let Some(layout) = enum_with_name(&ty) {
            // The number, a payload for each variant, and the drop flag.
            let fields = layout.places.len() + 1;
            return (*index < fields).then_some(Some((at, ty, layout)));
        }
        // The last step is into a type that is no enum, so it needs no other number. The
        // type can be the frame of an `async` function, which only its definition describes.
        if at + 1 < path.len() {
            ty = part_type(&ty, *index)?;
        }
    }
    Some(None)
}

fn enum_on(ty: &str, path: &[usize]) -> Option<EnumOnPath> {
    find_enum(ty, path).expect("a path that fits the type")
}

fn indices(path: &[usize]) -> String {
    path.iter().map(|index| format!(", {index}")).collect()
}

fn is_pointer(ty: &str) -> bool {
    ty.ends_with('*')
}

/// The instructions for one line. The last one sets the register of the line.
struct Steps<'l> {
    result: &'l str,
    all: Vec<String>,
}

impl Steps<'_> {
    fn register(&self, number: usize) -> String {
        format!("{}.e{number}", self.result)
    }

    fn add(&mut self, text: String) -> String {
        self.all.push(text);
        self.register(self.all.len() - 1)
    }

    fn finish(self, made: &str, notes: &str) -> Vec<String> {
        let last = self.all.len() - 1;
        assert_eq!(made, self.register(last), "the last step makes the value");
        let lines = self.all.iter().enumerate().map(|(number, text)| {
            let register = match number == last {
                true => self.result.to_string(),
                false => self.register(number),
            };
            format!("  {register} = {text}{notes}")
        });
        lines.collect()
    }

    /// The part of `value` at `path`.
    fn extract(&mut self, ty: &str, value: &str, path: &[usize]) -> String {
        if path.is_empty() {
            return value.to_string();
        }
        let Some((at, enum_ty, layout)) = enum_on(ty, path) else {
            return self.add(format!("extractvalue {ty} {value}{}", indices(path)));
        };
        let value = self.extract(ty, value, &path[..at]);
        let (index, rest) = (path[at], &path[at + 1..]);
        let Some(index) = index.checked_sub(1) else {
            return self.number(&enum_ty, &value, &layout);
        };
        let payload_ty = part_type(&enum_ty, path[at]).expect("the type of a payload");
        match &layout.places[index] {
            Place::Field(field) => {
                let payload = self.add(format!("extractvalue {enum_ty} {value}, {field}"));
                self.extract(&payload_ty, &payload, rest)
            }
            Place::Words { parts, .. } => {
                let payload = self.from_words(&enum_ty, &value, &payload_ty, parts);
                self.extract(&payload_ty, &payload, rest)
            }
            Place::Nowhere => self.add(format!("add {UNIT_TYPE} 0, 0")),
        }
    }

    /// `value` with `part`, a type and an operand, at `path`.
    fn insert(&mut self, ty: &str, value: &str, part: (&str, &str), path: &[usize]) -> String {
        let (part_ty, part_value) = part;
        let Some((at, enum_ty, layout)) = enum_on(ty, path) else {
            if path.is_empty() {
                return part_value.to_string();
            }
            return self.add(format!(
                "insertvalue {ty} {value}, {part_ty} {part_value}{}",
                indices(path)
            ));
        };
        let (before, rest) = (&path[..at], &path[at + 1..]);
        let old = self.extract(ty, value, before);
        let changed = match path[at].checked_sub(1) {
            None => self.with_number(&enum_ty, &old, &layout, part_value),
            Some(index) => {
                let payload_ty = part_type(&enum_ty, path[at]).expect("the type of a payload");
                match &layout.places[index] {
                    Place::Field(field) => {
                        let payload = match rest {
                            [] => part_value.to_string(),
                            _ => {
                                let old =
                                    self.add(format!("extractvalue {enum_ty} {old}, {field}"));
                                self.insert(&payload_ty, &old, part, rest)
                            }
                        };
                        self.add(format!(
                            "insertvalue {enum_ty} {old}, {payload_ty} {payload}, {field}"
                        ))
                    }
                    Place::Words { parts, .. } => {
                        let payload = match rest {
                            [] => part_value.to_string(),
                            _ => {
                                let old = self.from_words(&enum_ty, &old, &payload_ty, parts);
                                self.insert(&payload_ty, &old, part, rest)
                            }
                        };
                        self.to_words(&enum_ty, &old, &payload_ty, &payload, parts)
                    }
                    Place::Nowhere => {
                        self.add(format!("select i1 true, {enum_ty} {old}, {enum_ty} {old}"))
                    }
                }
            }
        };
        self.insert(ty, value, (&enum_ty, &changed), before)
    }

    /// The address of the part at `path` of the value at `address`.
    fn address(&mut self, ty: &str, address: &str, first: &str, path: &[usize]) -> String {
        let Some((at, enum_ty, layout)) = enum_on(ty, path) else {
            let path: String = path.iter().map(|index| format!(", i32 {index}")).collect();
            return self.add(format!(
                "getelementptr inbounds {ty}, {ty}* {address}, {first}{path}"
            ));
        };
        let whole = match (at, first) {
            (0, "i32 0" | "i64 0") => address.to_string(),
            _ => self.address(ty, address, first, &path[..at]),
        };
        let index = path[at].checked_sub(1);
        let index = index.expect("no code asks for the address of the number of a variant");
        let payload_ty = part_type(&enum_ty, path[at]).expect("the type of a payload");
        let payload = match &layout.places[index] {
            Place::Field(field) => self.address_of_field(&enum_ty, &whole, *field),
            // Nobody reads a `()`, and its variant has nothing else in the area.
            Place::Words { .. } | Place::Nowhere => {
                let area = self.address_of_field(&enum_ty, &whole, AREA);
                let area_ty = &fields_of(&enum_ty).expect("the fields of an enum")[AREA];
                self.add(format!("bitcast {area_ty}* {area} to {payload_ty}*"))
            }
        };
        match &path[at + 1..] {
            [] => payload,
            rest => self.address(&payload_ty, &payload, "i32 0", rest),
        }
    }

    fn address_of_field(&mut self, ty: &str, address: &str, field: usize) -> String {
        self.add(format!(
            "getelementptr inbounds {ty}, {ty}* {address}, i32 0, i32 {field}"
        ))
    }

    /// The number of the variant of `value`.
    fn number(&mut self, ty: &str, value: &str, layout: &EnumLayout) -> String {
        match &layout.number {
            Number::Field(field) => {
                let number = self.add(format!("extractvalue {ty} {value}, 0"));
                match *field {
                    NUMBER_TYPE => number,
                    field => self.add(format!("zext {field} {number} to {NUMBER_TYPE}")),
                }
            }
            Number::Address {
                path,
                ty: address_ty,
                some,
                none,
            } => {
                let address = self.add(format!("extractvalue {ty} {value}{}", indices(path)));
                let is_some = self.add(format!(
                    "icmp ne {address_ty} {address}, {}",
                    zero(address_ty)
                ));
                self.add(format!(
                    "select i1 {is_some}, {NUMBER_TYPE} {some}, {NUMBER_TYPE} {none}"
                ))
            }
        }
    }

    /// `value`, which is a constant, with `number`.
    fn with_number(&mut self, ty: &str, value: &str, layout: &EnumLayout, number: &str) -> String {
        match &layout.number {
            Number::Field(field) => {
                let number = match *field {
                    NUMBER_TYPE => number.to_string(),
                    _ if number.starts_with(|c: char| c.is_ascii_digit()) => number.to_string(),
                    field => self.add(format!("trunc {NUMBER_TYPE} {number} to {field}")),
                };
                self.add(format!("insertvalue {ty} {value}, {field} {number}, 0"))
            }
            // The payload comes after the number, and the other variant is all zero.
            Number::Address {
                path,
                ty: address,
                none,
                ..
            } => {
                assert!(!value.starts_with('%'), "a new enum starts with its number");
                // Without its payload, a value with an address in a part of it is all zero.
                assert!(
                    path.len() == 2 || !number.starts_with('%') || value == "zeroinitializer",
                    "the number of an enum with an address in a part of its payload is a constant"
                );
                let is_none = number.parse() == Ok(*none);
                let value = if is_none { "zeroinitializer" } else { value };
                self.add(format!(
                    "insertvalue {ty} {value}, {address} {}{}",
                    zero(address),
                    indices(path)
                ))
            }
        }
    }

    /// The payload with these parts from the area of `value`.
    fn from_words(&mut self, ty: &str, value: &str, payload_ty: &str, parts: &[Part]) -> String {
        let mut words: BTreeMap<usize, String> = BTreeMap::new();
        let mut payload = "undef".to_string();
        for part in parts {
            let index = part.word.index;
            let word = match words.get(&index) {
                Some(word) => word.clone(),
                None => {
                    let word = self.add(format!("extractvalue {ty} {value}, {AREA}, {index}"));
                    words.insert(index, word.clone());
                    word
                }
            };
            let value = self.part_of_word(part, word);
            // The fields of an enum in the payload are those in memory.
            payload = match &part.path[..] {
                [] => value,
                path => self.add(format!(
                    "insertvalue {payload_ty} {payload}, {} {value}{}",
                    part.ty,
                    indices(path)
                )),
            };
        }
        payload
    }

    fn part_of_word(&mut self, part: &Part, mut value: String) -> String {
        let word = &part.word;
        if word.ty == part.ty {
            return value;
        }
        if is_pointer(&word.ty) {
            return self.add(format!("bitcast {} {value} to {}", word.ty, part.ty));
        }
        if part.offset > word.offset {
            let bits = (part.offset - word.offset) * 8;
            value = self.add(format!("lshr {} {value}, {bits}", word.ty));
        }
        let number = format!("i{}", part.size * 8);
        if part.size < word.size {
            value = self.add(format!("trunc {} {value} to {number}", word.ty));
        }
        let how = match part.ty.as_str() {
            ty if ty == number => return value,
            ty if is_pointer(ty) => "inttoptr",
            "i1" => "trunc",
            _ => "bitcast",
        };
        self.add(format!("{how} {number} {value} to {}", part.ty))
    }

    /// `value` with a payload of these parts in its area.
    fn to_words(
        &mut self,
        ty: &str,
        value: &str,
        payload_ty: &str,
        payload: &str,
        parts: &[Part],
    ) -> String {
        let mut words: BTreeMap<usize, (&Word, String)> = BTreeMap::new();
        for part in parts {
            let word = &part.word;
            if payload == "zeroinitializer" {
                words.insert(word.index, (word, zero(&word.ty).to_string()));
                continue;
            }
            let part_value = match &part.path[..] {
                [] => payload.to_string(),
                path => self.add(format!(
                    "extractvalue {payload_ty} {payload}{}",
                    indices(path)
                )),
            };
            let bits = self.word_of_part(part, part_value);
            let bits = match words.remove(&word.index) {
                Some((_, others)) => self.add(format!("or {} {others}, {bits}", word.ty)),
                None => bits,
            };
            words.insert(word.index, (word, bits));
        }
        let mut changed = value.to_string();
        for (word, bits) in words.into_values() {
            changed = self.add(format!(
                "insertvalue {ty} {changed}, {} {bits}, {AREA}, {}",
                word.ty, word.index
            ));
        }
        changed
    }

    fn word_of_part(&mut self, part: &Part, mut value: String) -> String {
        let word = &part.word;
        if word.ty == part.ty {
            return value;
        }
        if is_pointer(&word.ty) {
            return self.add(format!("bitcast {} {value} to {}", part.ty, word.ty));
        }
        let number = format!("i{}", part.size * 8);
        let how = match part.ty.as_str() {
            ty if ty == number => None,
            ty if is_pointer(ty) => Some("ptrtoint"),
            "i1" => Some("zext"),
            _ => Some("bitcast"),
        };
        if let Some(how) = how {
            value = self.add(format!("{how} {} {value} to {number}", part.ty));
        }
        if part.size < word.size {
            value = self.add(format!("zext {number} {value} to {}", word.ty));
        }
        if part.offset > word.offset {
            let bits = (part.offset - word.offset) * 8;
            value = self.add(format!("shl {} {value}, {bits}", word.ty));
        }
        value
    }
}

/// The constant zero of a number or an address.
fn zero(ty: &str) -> &'static str {
    match ty {
        "float" | "double" => "0.0",
        _ if is_pointer(ty) => "null",
        _ => "0",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STRING: &str = "{ i8*, i64, i64 }";
    const LIST: &str = "{ i64, i64, i64 }";
    const BOX: &str = "{ i64 }";

    fn begin(storage: EnumStorage) {
        type_names::start();
        start(storage);
    }

    /// The name of an enum. A payload of `-` is none.
    fn enum_of(payloads: &[&str], drop_flag: bool, address: Option<&[usize]>) -> String {
        let payload = |ty: &&str| match *ty {
            "-" => Payload::None,
            "()" => Payload::Unit,
            ty => Payload::Value(ty.to_string()),
        };
        name_for(&Variants {
            payloads: payloads.iter().map(payload).collect(),
            drop_flag: drop_flag.then_some("i64"),
            address: address.map(<[usize]>::to_vec),
        })
    }

    fn memory_of(name: &str) -> String {
        enum_with_name(name).expect("an enum").text.clone()
    }

    fn memory(payloads: &[&str]) -> String {
        memory_of(&enum_of(payloads, false, None))
    }

    #[test]
    fn the_payloads_share_one_area() {
        begin(EnumStorage::Pointers64);
        for (payloads, text) in [
            (&["-", "-", "-"][..], "{ i8 }"),
            (&["-", "i64"], "{ i8, i64 }"),
            (&["()", STRING], "{ i8, { i8*, i64, i64 } }"),
            (&["()", "i8"], "{ i8, i8 }"),
            (&["()", "-"], "{ i8, i8 }"),
            // An address and a number need a word for both.
            (&[STRING, LIST], "{ i8, { i64, i64, i64 } }"),
            (&["i1", "i8", "{ i8, i16 }"], "{ i8, { i8, i16 } }"),
            (&["double", "i64", "float"], "{ i8, { i64 } }"),
            (&["i8*", "i64*"], "{ i8, { i8* } }"),
            (&["{ i32, i32 }", "{ i64, i1 }"], "{ i8, { i64, i1 } }"),
            // The end of the inner structure has 7 bytes that belong to it.
            (
                &["{ { i64, i8 }, i8 }", "i1"],
                "{ i8, { i64, i8, [7 x i8], i8 } }",
            ),
            (&["i128", "i64", "i8"], "{ i8, { i64 }, i128 }"),
        ] {
            assert_eq!(memory(payloads), text, "{payloads:?}");
        }
        let all = vec!["-"; 0x101];
        assert_eq!(memory(&all[1..]), "{ i8 }");
        assert_eq!(memory(&all), "{ i16 }");
        let with_flag = enum_of(&["i64", "-"], true, None);
        assert_eq!(memory_of(&with_flag), "{ i8, i64, i64 }");
    }

    #[test]
    fn an_enum_is_little_larger_than_its_largest_variant() {
        begin(EnumStorage::Pointers64);
        let payloads = [
            "i64",
            STRING,
            LIST,
            "{ i1, double, i32 }",
            "{ { i8*, i64, i64 }, { i64 }, i8 }",
            "float",
            "-",
        ];
        let name = enum_of(&payloads, false, None);
        let largest = payloads.iter().filter_map(|ty| measure(ty, 16));
        let largest = largest.map(|(size, ..)| size).max();
        assert_eq!(largest, Some(40));
        assert_eq!(size_and_align(&name, 16), (48, 8));
    }

    #[test]
    fn an_address_takes_the_place_of_the_number() {
        begin(EnumStorage::Pointers64);
        for (payloads, none) in [(["-", BOX], 0), ([BOX, "-"], 1)] {
            let name = enum_of(&payloads, false, Some(&[0]));
            assert_eq!(memory_of(&name), "{ { i64 } }");
            assert_eq!(size_and_align(&name, 16), (8, 8));
            assert_eq!(variant_without_address(&name), Some(none));
        }
        // The flag, a second payload or a third variant need the number.
        let flag = enum_of(&["-", BOX], true, Some(&[0]));
        let two = enum_of(&[BOX, BOX], false, Some(&[0]));
        let three = enum_of(&["-", BOX, "-"], false, Some(&[0]));
        for name in [flag, two, three] {
            assert_eq!(variant_without_address(&name), None);
        }
        // The address can be in a part of the payload.
        for (payload, path, text, size) in [
            (
                "{ { i64 }, { i64 } }",
                &[0, 0][..],
                "{ { { i64 }, { i64 } } }",
                16,
            ),
            (
                "{ i64, i8, { i64 } }",
                &[2, 0],
                "{ { i64, i8, { i64 } } }",
                24,
            ),
            (
                "{ i8, { i32, i8* } }",
                &[1, 1],
                "{ { i8, { i32, i8* } } }",
                24,
            ),
        ] {
            let name = enum_of(&["-", payload], false, Some(path));
            assert_eq!(memory_of(&name), text);
            assert_eq!(size_and_align(&name, 16), (size, 8));
            assert_eq!(
                debug_layout(&name, 16).places[0],
                (size - 8 * u64::from(path == [0, 0]) - 8, 8)
            );
            assert!(has_address_in_part(&name));
        }
        assert!(!has_address_in_part(&enum_of(
            &["-", BOX],
            false,
            Some(&[0])
        )));
        // Two types with the same fields.
        let number = enum_of(&["-", BOX], false, None);
        assert_ne!(number, enum_of(&["-", BOX], false, Some(&[0])));
    }

    #[test]
    fn a_small_address_has_a_small_place() {
        begin(EnumStorage::Pointers32);
        let pair = "{ i8*, i8* }";
        assert_eq!(memory(&[pair, "i32"]), "{ i8, { i32, i8* } }");
        assert_eq!(memory(&[pair, "i64"]), "{ i8, { i64 } }");
        begin(EnumStorage::Pointers64);
        assert_eq!(memory(&[pair, "i64"]), "{ i8, { i64, i8* } }");
    }

    #[test]
    fn enums_with_the_same_fields_have_names_of_their_own() {
        begin(EnumStorage::Pointers64);
        // `Option[Int8]`, `Result[Int8, ()]`, and an enum with two payloads `()`.
        let same = [["-", "i8"], ["i8", "()"], ["()", "()"]];
        let names = same.map(|payloads| enum_of(&payloads, false, None));
        for name in &names {
            assert_eq!(memory_of(name), "{ i8, i8 }");
            let fields = type_names::text_of(name);
            assert_eq!(fields.as_deref(), Some("{ i32, i8, i8 }"));
        }
        assert_ne!(names[0], names[1]);
        assert_ne!(names[1], names[2]);
        assert_ne!(names[0], names[2]);
        let places = |name| enum_with_name(name).expect("an enum").places.clone();
        assert_eq!(places(&names[0]), [Place::Nowhere, Place::Field(AREA)]);
        assert_eq!(places(&names[1]), [Place::Field(AREA), Place::Nowhere]);
        // The same enum has its name again, also when it comes from another type.
        assert_eq!(enum_of(&["i8", "()"], false, None), names[1]);
        assert_eq!(enum_of(&["-", "i8"], false, None), names[0]);
    }

    /// The text of `line`, in which `E` is the enum `name`, after the translation.
    fn translated(line: &str, name: &str) -> String {
        let line = line.replace('E', name);
        let lines = translate(&line).unwrap_or(vec![line]);
        lines.join("\n").replace(name, "E").replace("%r.e", "%")
    }

    #[test]
    fn the_number_is_a_byte_or_an_address() {
        begin(EnumStorage::Pointers64);
        let name = enum_of(&["-", "i64"], false, None);
        assert_eq!(
            translated("  %r = extractvalue E %v, 0", &name),
            "  %0 = extractvalue E %v, 0\n  %r = zext i8 %0 to i32"
        );
        assert_eq!(
            translated("  %r = insertvalue E undef, i32 1, 0", &name),
            "  %r = insertvalue E undef, i8 1, 0"
        );
        assert_eq!(
            translated("  %r = insertvalue E undef, i32 %n, 0", &name),
            "  %0 = trunc i32 %n to i8\n  %r = insertvalue E undef, i8 %0, 0"
        );
        begin(EnumStorage::Pointers64);
        let name = enum_of(&["-", BOX], false, Some(&[0]));
        assert_eq!(
            translated("  %r = extractvalue E %v, 0, !dbg !3", &name),
            "  %0 = extractvalue E %v, 0, 0, !dbg !3\n  \
             %1 = icmp ne i64 %0, 0, !dbg !3\n  \
             %r = select i1 %1, i32 1, i32 0, !dbg !3"
        );
        assert_eq!(
            translated("  %r = insertvalue E undef, i32 1, 0", &name),
            "  %r = insertvalue E undef, i64 0, 0, 0"
        );
        // Without a payload, the other parts are zero too.
        let name = enum_of(&["-", "{ i64, { i64 } }"], false, Some(&[1, 0]));
        assert_eq!(
            translated("  %r = insertvalue E undef, i32 0, 0", &name),
            "  %r = insertvalue E zeroinitializer, i64 0, 0, 1, 0"
        );
        assert_eq!(
            translated("  %r = insertvalue E undef, i32 1, 0", &name),
            "  %r = insertvalue E undef, i64 0, 0, 1, 0"
        );
    }

    #[test]
    fn a_payload_comes_from_the_words_of_the_area() {
        begin(EnumStorage::Pointers64);
        let name = enum_of(&[STRING, LIST, "{ i8, i1, float }"], false, None);
        assert_eq!(memory_of(&name), "{ i8, { i64, i64, i64 } }");
        // The type of the area.
        assert_eq!(
            translated("  %r = extractvalue E %v, 2", &name),
            "  %r = extractvalue E %v, 1"
        );
        assert_eq!(
            translated("  %r = extractvalue E %v, 3", &name),
            "  %0 = extractvalue E %v, 1, 0\n  \
             %1 = trunc i64 %0 to i8\n  \
             %2 = insertvalue { i8, i1, float } undef, i8 %1, 0\n  \
             %3 = lshr i64 %0, 8\n  \
             %4 = trunc i64 %3 to i8\n  \
             %5 = trunc i8 %4 to i1\n  \
             %6 = insertvalue { i8, i1, float } %2, i1 %5, 1\n  \
             %7 = lshr i64 %0, 32\n  \
             %8 = trunc i64 %7 to i32\n  \
             %9 = bitcast i32 %8 to float\n  \
             %r = insertvalue { i8, i1, float } %6, float %9, 2"
        );
        assert_eq!(
            translated("  %r = insertvalue E %v, { i8*, i64, i64 } %s, 1", &name),
            "  %0 = extractvalue { i8*, i64, i64 } %s, 0\n  \
             %1 = ptrtoint i8* %0 to i64\n  \
             %2 = extractvalue { i8*, i64, i64 } %s, 1\n  \
             %3 = extractvalue { i8*, i64, i64 } %s, 2\n  \
             %4 = insertvalue E %v, i64 %1, 1, 0\n  \
             %5 = insertvalue E %4, i64 %2, 1, 1\n  \
             %r = insertvalue E %5, i64 %3, 1, 2"
        );
        assert_eq!(
            translated(
                "  %r = insertvalue E %v, { i8, i1, float } zeroinitializer, 3",
                &name
            ),
            "  %r = insertvalue E %v, i64 0, 1, 0"
        );
        assert_eq!(
            translated(
                "  %r = getelementptr inbounds E, E* %p, i32 0, i32 1, i32 2",
                &name
            ),
            "  %0 = getelementptr inbounds E, E* %p, i32 0, i32 1\n  \
             %1 = bitcast { i64, i64, i64 }* %0 to { i8*, i64, i64 }*\n  \
             %r = getelementptr inbounds { i8*, i64, i64 }, { i8*, i64, i64 }* %1, i32 0, i32 2"
        );
    }

    #[test]
    fn a_path_can_go_through_an_enum() {
        begin(EnumStorage::Pointers64);
        let name = enum_of(&["-", STRING], false, None);
        assert_eq!(
            translated("  %r = extractvalue { i64, E } %v, 1, 2, 0", &name),
            "  %0 = extractvalue { i64, E } %v, 1\n  \
             %1 = extractvalue E %0, 1\n  \
             %r = extractvalue { i8*, i64, i64 } %1, 0"
        );
        assert_eq!(
            translated("  %r = insertvalue { i64, E } %v, i64 7, 1, 2, 1", &name),
            "  %0 = extractvalue { i64, E } %v, 1\n  \
             %1 = extractvalue E %0, 1\n  \
             %2 = insertvalue { i8*, i64, i64 } %1, i64 7, 1\n  \
             %3 = insertvalue E %0, { i8*, i64, i64 } %2, 1\n  \
             %r = insertvalue { i64, E } %v, E %3, 1"
        );
        for line in [
            "  %r = extractvalue { i64, E } %v, 1",
            "  %r = load E, E* %p",
            "  %r = getelementptr E, E* %p, i64 %n",
        ] {
            assert_eq!(translated(line, &name), line);
        }
    }

    #[test]
    fn a_path_that_is_not_clear_is_an_error() {
        begin(EnumStorage::Pointers64);
        let name = enum_of(&["-", "i64"], false, None);
        for line in [
            // The field comes from a register, or there is none with this number.
            "  %r = getelementptr inbounds E, E* %p, i32 0, i32 %n",
            "  %r = getelementptr inbounds [4 x E], [4 x E]* %p, i64 0, i64 %n, i32 2",
            "  %r = extractvalue E %v, 3",
            "  %r = extractvalue { i64, E } %v, 2, 1",
            // The path goes on behind a type that only its definition describes.
            "  %r = getelementptr { E, %frame }, { E, %frame }* %p, i32 0, i32 1, i32 2, i32 1",
            // Code that is not one instruction in a line of its own.
            "    %r = extractvalue E %v, 2",
            "  %n = add i32 0, 0\n  %r = extractvalue E %v, 2",
        ] {
            let result = std::panic::catch_unwind(|| translated(line, &name));
            let error = result.expect_err(line);
            let error = error.downcast_ref::<String>().expect("a text");
            assert!(error.contains("path") || error.contains("field"), "{error}");
        }
        for line in [
            "  %r = getelementptr inbounds [4 x E], [4 x E]* %p, i64 0, i64 %n",
            "  %r = getelementptr { E, %frame }, { E, %frame }* %p, i32 0, i32 1, i32 2",
            "@.str.1 = constant [39 x i8] c\"  %r = extractvalue E %v, 2\\00\"",
        ] {
            assert_eq!(translated(line, &name), line);
        }
    }

    #[test]
    fn the_type_has_the_fields_in_memory_afterwards() {
        begin(EnumStorage::Pointers64);
        let name = enum_of(&["-", "i64"], false, None);
        let mut lines = vec![format!("  %r = extractvalue {name} %v, 2")];
        share_payloads(&mut lines);
        assert_eq!(lines, [format!("  %r = extractvalue {name} %v, 1")]);
        assert_eq!(type_names::text_of(&name).as_deref(), Some("{ i8, i64 }"));
    }

    #[test]
    fn a_field_for_each_variant_stays() {
        begin(EnumStorage::FieldPerVariant);
        let name = enum_of(&["i64", STRING], false, None);
        let line = format!("  %r = extractvalue {name} %v, 2");
        let mut lines = vec![line.clone()];
        share_payloads(&mut lines);
        assert_eq!(lines, [line]);
        let text = type_names::text_of(&name);
        assert_eq!(text.as_deref(), Some("{ i32, i64, { i8*, i64, i64 } }"));
    }
}
