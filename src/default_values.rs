//! A first value for each type of the language and of `std` that has one.
//! `liyana scaffold` and `liyana synthesize` write it into a function that has no body yet.

use crate::ast::{TypeExpr, TypeKind};
use crate::const_eval::NumKind;
use crate::type_names;

/// The types of `std` with a simple value: their module, and the call that makes
/// the value. The call has the whole path, because a parameter can have the name of
/// the module (`bytes: Bytes`).
const STD_VALUES: &[(&str, &str, &str)] = &[
    ("BigInt", "std.numeric", "std.numeric.big_int_from_int(0)"),
    ("Box", "std.box", "std.box.new_box"),
    ("ByteBuffer", "std.buffer", "std.buffer.new_buffer(0)"),
    ("Bytes", "std.bytes", "std.bytes.empty()"),
    ("Decimal", "std.numeric", "std.numeric.decimal_from_int(0)"),
    ("Deque", "std.deque", "std.deque.new_deque()"),
    ("JsonValue", "std.json", "std.json.encode_null()"),
    ("Map", "std.map", "std.map.new_map()"),
    ("Set", "std.set", "std.set.new_set()"),
    ("Vec", "std.vec", "std.vec.new_vec()"),
];

/// The value of a type that the program declares: `Ok(None)` when it has none.
type OfProgram<'a> = dyn FnMut(&str) -> anyhow::Result<Option<String>> + 'a;

/// An expression with a value of the type `ty`, or `None` when the compiler knows
/// no simple one. `of_program` is asked first for a name that a program can declare.
pub(crate) fn default_value(
    ty: &TypeExpr,
    of_program: &mut OfProgram<'_>,
) -> anyhow::Result<Option<String>> {
    let (name, args) = match &ty.kind {
        TypeKind::Unit => return Ok(Some("()".to_string())),
        TypeKind::Named { name, args } => (name.as_str(), args),
        _ => return Ok(None),
    };
    if name == "Tuple" {
        let mut parts = Vec::new();
        for arg in args {
            match default_value(arg, of_program)? {
                Some(value) => parts.push(value),
                None => return Ok(None),
            }
        }
        let comma = if parts.len() == 1 { "," } else { "" };
        return Ok(Some(format!("({}{comma})", parts.join(", "))));
    }
    if let Some(value) = value_of_primitive(name) {
        return Ok(Some(value.to_string()));
    }
    if let Some(value) = of_program(name)? {
        return Ok(Some(value));
    }
    let around =
        |maker: &str, value: Option<String>| value.map(|value| format!("{maker}({value})"));
    match (name, args.first()) {
        ("String", _) => Ok(Some("\"\"".to_string())),
        ("Option", _) => Ok(Some("None".to_string())),
        ("Result", Some(value)) => Ok(around("Ok", default_value(value, of_program)?)),
        ("Box", Some(value)) => {
            let value = default_value(value, of_program)?;
            Ok(around("std.box.new_box", value))
        }
        ("Box", None) => Ok(None),
        _ => Ok(std_value(name).map(|(_, value)| value.to_string())),
    }
}

/// The primitive types besides `String`, which a program can declare itself.
fn value_of_primitive(name: &str) -> Option<&'static str> {
    match name {
        "Bool" => Some("false"),
        "Char" => Some("' '"),
        _ => NumKind::from_type_name(name).map(|kind| match kind {
            NumKind::Int(_) => "0",
            NumKind::Float(_) => "0.0",
        }),
    }
}

fn std_value(name: &str) -> Option<(&'static str, &'static str)> {
    let found = STD_VALUES.iter().find(|(known, ..)| *known == name);
    found.map(|(_, module, value)| (*module, *value))
}

/// The module that a file must import to name the type `name` of `std`, for the types
/// that have a value.
pub(crate) fn std_module(name: &str) -> Option<&'static str> {
    std_value(name).map(|(module, _)| module)
}

/// Whether the compiler finds the type `name` without a declaration of the program.
pub(crate) fn is_known_type(name: &str) -> bool {
    type_names::is_language_type(name) || type_names::known_types().any(|known| known == name)
}

/// The types with a value, for messages.
pub(crate) const TYPES_WITH_VALUE: &str = "the number types, `Bool`, `Char`, `String`, `()`, tuples, `Option`, `Result`, and `Bytes`, `ByteBuffer`, `Vec`, `Map`, `Set`, `Deque`, `Box`, `JsonValue`, `BigInt` and `Decimal` of `std`";
