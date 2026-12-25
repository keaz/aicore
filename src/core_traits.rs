//! The core traits: those of `std.traits`, `Serialize` and `Deserialize` of `std.json`,
//! and `Arbitrary` of `std.testing`. Which built-in types have them.
//!
//! The implementations for the types of the language and of `std` are rules of
//! the compiler, because the operators must work without an import. The checker
//! asks [`built_in`] and the declarations of the program
//! (`Checker::core_trait_failure`); the code generator makes the functions
//! (`codegen/generator_traits.rs`, `codegen/generator_json_write.rs` for JSON, and
//! `codegen/generator_arbitrary.rs`).

use std::collections::BTreeMap;

use crate::derive::Derives;
use crate::ir;
use crate::typecheck::MethodImpls;

/// The module of `Eq`, `Ord`, `Hash`, `Display`, `Debug` and `Clone`.
pub const MODULE: &str = "std.traits";
/// The module of `Serialize` and `Deserialize`.
pub const JSON_MODULE: &str = "std.json";
/// The module of `Arbitrary`.
pub const TESTING_MODULE: &str = "std.testing";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CoreTrait {
    Eq,
    Ord,
    Hash,
    Display,
    Debug,
    Clone,
    Serialize,
    Deserialize,
    Arbitrary,
}

impl CoreTrait {
    pub const ALL: [CoreTrait; 9] = [
        CoreTrait::Eq,
        CoreTrait::Ord,
        CoreTrait::Hash,
        CoreTrait::Display,
        CoreTrait::Debug,
        CoreTrait::Clone,
        CoreTrait::Serialize,
        CoreTrait::Deserialize,
        CoreTrait::Arbitrary,
    ];

    /// The module that declares the trait.
    pub fn module(self) -> &'static str {
        match self {
            CoreTrait::Serialize | CoreTrait::Deserialize => JSON_MODULE,
            CoreTrait::Arbitrary => TESTING_MODULE,
            _ => MODULE,
        }
    }

    /// Whether the trait says how JSON shows a type.
    pub fn is_json(self) -> bool {
        matches!(self, CoreTrait::Serialize | CoreTrait::Deserialize)
    }

    /// `Deserialize` for `Serialize`, and the other way round.
    pub fn other_json_direction(self) -> Option<Self> {
        match self {
            CoreTrait::Serialize => Some(CoreTrait::Deserialize),
            CoreTrait::Deserialize => Some(CoreTrait::Serialize),
            _ => None,
        }
    }

    /// Whether the method has the value in front of the dot, as in `x.cmp(y)`.
    /// `from_json` and `arbitrary` make the value.
    pub fn has_receiver(self) -> bool {
        self.maker().is_none()
    }

    /// The function of the module that a call such as `T::from_json(value)` becomes. Its
    /// type parameter is the type of the value.
    pub fn maker(self) -> Option<&'static str> {
        match self {
            CoreTrait::Deserialize => Some("aic_json_from_value"),
            CoreTrait::Arbitrary => Some("aic_arbitrary_value"),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            CoreTrait::Eq => "Eq",
            CoreTrait::Ord => "Ord",
            CoreTrait::Hash => "Hash",
            CoreTrait::Display => "Display",
            CoreTrait::Debug => "Debug",
            CoreTrait::Clone => "Clone",
            CoreTrait::Serialize => "Serialize",
            CoreTrait::Deserialize => "Deserialize",
            CoreTrait::Arbitrary => "Arbitrary",
        }
    }

    pub fn method(self) -> &'static str {
        match self {
            CoreTrait::Eq => "eq",
            CoreTrait::Ord => "cmp",
            CoreTrait::Hash => "hash",
            CoreTrait::Display => "display",
            CoreTrait::Debug => "debug",
            CoreTrait::Clone => "clone",
            CoreTrait::Serialize => "to_json",
            CoreTrait::Deserialize => "from_json",
            CoreTrait::Arbitrary => "arbitrary",
        }
    }

    /// The builtin that a call of the method becomes when the type decides which
    /// function runs. Like every name with `$`, it only reads its arguments.
    pub fn builtin(self) -> &'static str {
        match self {
            CoreTrait::Eq => "$eq",
            CoreTrait::Ord => "$cmp",
            CoreTrait::Hash => "$hash",
            CoreTrait::Display => crate::ast::DISPLAY_BUILTIN,
            CoreTrait::Debug => "$debug",
            CoreTrait::Clone => "$clone",
            CoreTrait::Serialize => "$to_json",
            CoreTrait::Deserialize => "$from_json",
            CoreTrait::Arbitrary => "$arbitrary",
        }
    }

    /// The method as an `impl` has to write it.
    pub fn signature(self, ty: &str) -> String {
        let method = self.method();
        match self {
            CoreTrait::Eq => format!("fn {method}(self: {ty}, other: {ty}) -> Bool"),
            CoreTrait::Ord => format!("fn {method}(self: {ty}, other: {ty}) -> Ordering"),
            CoreTrait::Hash => format!("fn {method}(self: {ty}) -> UInt64"),
            CoreTrait::Display | CoreTrait::Debug => {
                format!("fn {method}(self: {ty}) -> String")
            }
            CoreTrait::Clone => format!("fn {method}(self: {ty}) -> {ty}"),
            CoreTrait::Serialize => {
                format!("fn {method}(self: {ty}) -> Result[JsonValue, JsonError]")
            }
            CoreTrait::Deserialize => {
                format!("fn {method}(value: JsonValue) -> Result[{ty}, JsonError]")
            }
            CoreTrait::Arbitrary => format!("fn {method}(gen: RefMut[Gen]) -> {ty}"),
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|it| it.name() == name)
    }

    pub fn from_method(method: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|it| it.method() == method)
    }

    pub fn from_builtin(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|it| it.builtin() == name)
    }
}

/// How the types of the program get the core traits.
#[derive(Debug, Clone, Default)]
pub struct CoreImpls {
    /// The methods in the `impl` blocks.
    methods: BTreeMap<CoreTrait, MethodImpls>,
    pub derives: Derives,
}

impl CoreImpls {
    pub fn new(derives: Derives) -> Self {
        Self {
            derives,
            ..Self::default()
        }
    }

    pub fn insert(&mut self, core: CoreTrait, methods: MethodImpls) {
        self.methods.insert(core, methods);
    }

    /// Whether the trait with the name is the one of `std`. A program can have a trait
    /// `Eq` of its own.
    pub fn declares(&self, core: CoreTrait) -> bool {
        self.methods.contains_key(&core)
    }

    /// The method for values of the type `ty`, as `render_type` writes it. Its type
    /// arguments are the ones of the `impl`.
    pub fn find(&self, core: CoreTrait, ty: &str) -> Option<ir::CallTypeArgs> {
        let key = crate::typecheck::impl_type_key(ty);
        let (method, types) = self.methods.get(&core)?.find_with_types(&[key])?;
        Some(ir::CallTypeArgs::of(method, types))
    }

    pub fn methods(&self) -> impl Iterator<Item = (CoreTrait, ir::SymbolId)> + '_ {
        let methods = self.methods.iter();
        methods.flat_map(|(core, found)| found.symbols().map(move |method| (*core, method)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltIn {
    Yes,
    /// When every type argument has the trait.
    ByParts,
    No,
}

/// Whether the types of the language and of `std` with this name have the trait.
/// `None` for a struct or enum whose declaration decides. `base` has no module
/// path and no type arguments.
///
/// For JSON, a plain type of `std` such as `Duration` has the form of its fields.
pub fn built_in(core: CoreTrait, base: &str) -> Option<BuiltIn> {
    use CoreTrait::{Debug, Display, Eq, Hash, Ord};
    let when = |has: bool, yes: BuiltIn| if has { yes } else { BuiltIn::No };
    if core.is_json() {
        match base {
            // Any JSON text.
            "JsonValue" => return Some(BuiltIn::Yes),
            // An object, so the keys have to be `String`; `is_json_key` says so.
            "Map" => return Some(BuiltIn::ByParts),
            // Their parts are not what they stand for.
            "Deque" | "Set" => return Some(BuiltIn::No),
            "Bytes" | "BigInt" | "BigUInt" | "Decimal" => return None,
            _ => {}
        }
    }
    if core == CoreTrait::Arbitrary {
        match base {
            "()" => return Some(BuiltIn::Yes),
            // A test makes them from a `Vec`, which says what is in them.
            "Bytes" | "Deque" | "Map" | "Set" => return Some(BuiltIn::No),
            _ => {}
        }
    }
    Some(match base {
        "!" | "Bool" | "Char" | "String" | "Int" | "ISize" | "USize" | "UInt" | "Int8"
        | "Int16" | "Int32" | "Int64" | "Int128" | "UInt8" | "UInt16" | "UInt32" | "UInt64"
        | "UInt128" => BuiltIn::Yes,
        // NaN has no place in an order, and it is not equal to itself, so a key
        // could never be found again.
        "Float" | "Float32" | "Float64" => when(!matches!(core, Ord | Hash), BuiltIn::Yes),
        "()" | "Bytes" => when(core != Display, BuiltIn::Yes),
        "Option" | "Result" | "Tuple" | "Vec" | "Deque" | "Box" => {
            when(core != Display, BuiltIn::ByParts)
        }
        "Map" | "Set" => when(matches!(core, Eq | Debug), BuiltIn::ByParts),
        // Two of these can stand for one value and have different text.
        "JsonValue" | "BigInt" | "BigUInt" | "Decimal" => BuiltIn::No,
        "Fn" | "Ref" | "RefMut" => BuiltIn::No,
        _ if base.starts_with("dyn ") || crate::ownership::HANDLE_TYPES.contains(&base) => {
            BuiltIn::No
        }
        _ => return None,
    })
}

/// Whether the keys of a map of this type can be the names in a JSON object.
pub fn is_json_key(ty: &str) -> bool {
    ty == "String"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_methods_and_builtins_belong_together() {
        for core in CoreTrait::ALL {
            assert_eq!(CoreTrait::from_name(core.name()), Some(core));
            assert_eq!(CoreTrait::from_method(core.method()), Some(core));
            assert_eq!(CoreTrait::from_builtin(core.builtin()), Some(core));
            assert!(core.signature("P").contains(core.method()));
            let has_self = core.signature("P").contains("self: P");
            assert_eq!(has_self, core.has_receiver());
        }
        assert_eq!(CoreTrait::from_name("Show"), None);
    }

    #[test]
    fn floats_have_no_order_and_no_hash() {
        for core in CoreTrait::ALL {
            let has = built_in(core, "Float32") == Some(BuiltIn::Yes);
            assert_eq!(has, !matches!(core, CoreTrait::Ord | CoreTrait::Hash));
        }
    }

    #[test]
    fn handles_have_no_trait_and_declarations_decide_for_other_types() {
        for core in CoreTrait::ALL {
            assert_eq!(built_in(core, "FileHandle"), Some(BuiltIn::No));
            assert_eq!(built_in(core, "dyn Show"), Some(BuiltIn::No));
            assert_eq!(built_in(core, "Point"), None);
        }
        assert_eq!(built_in(CoreTrait::Eq, "Map"), Some(BuiltIn::ByParts));
        assert_eq!(built_in(CoreTrait::Clone, "Map"), Some(BuiltIn::No));
        assert_eq!(built_in(CoreTrait::Eq, "Box"), Some(BuiltIn::ByParts));
        assert_eq!(built_in(CoreTrait::Display, "Box"), Some(BuiltIn::No));
    }

    #[test]
    fn json_has_lists_and_objects_and_the_parts_of_plain_types() {
        for core in [CoreTrait::Serialize, CoreTrait::Deserialize] {
            for base in ["Vec", "Map", "Option", "Tuple"] {
                assert_eq!(built_in(core, base), Some(BuiltIn::ByParts), "{base}");
            }
            for base in ["Int128", "Float32", "()", "JsonValue"] {
                assert_eq!(built_in(core, base), Some(BuiltIn::Yes), "{base}");
            }
            for base in ["Set", "Deque", "Fn", "Ref"] {
                assert_eq!(built_in(core, base), Some(BuiltIn::No), "{base}");
            }
            assert_eq!(built_in(core, "Decimal"), None);
        }
    }

    #[test]
    fn tests_get_plain_values_lists_and_boxes() {
        let has = |base: &str| built_in(CoreTrait::Arbitrary, base);
        for base in ["Int128", "UInt8", "Float32", "Char", "String", "()"] {
            assert_eq!(has(base), Some(BuiltIn::Yes), "{base}");
        }
        for base in ["Vec", "Option", "Result", "Tuple", "Box"] {
            assert_eq!(has(base), Some(BuiltIn::ByParts), "{base}");
        }
        for base in ["Map", "Set", "Deque", "Bytes", "JsonValue", "Fn", "RefMut"] {
            assert_eq!(has(base), Some(BuiltIn::No), "{base}");
        }
    }
}
