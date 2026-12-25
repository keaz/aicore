//! The core traits of `std.traits`: which built-in types have them.
//!
//! The implementations for the types of the language and of `std` are rules of
//! the compiler, because the operators must work without an import. The checker
//! asks [`built_in`] and the declarations of the program
//! (`Checker::core_trait_failure`); the code generator makes the functions
//! (`codegen/generator_traits.rs`).

use std::collections::BTreeMap;

use crate::derive::Derives;
use crate::ir;
use crate::typecheck::MethodImpls;

pub const MODULE: &str = "std.traits";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CoreTrait {
    Eq,
    Ord,
    Hash,
    Display,
    Debug,
    Clone,
}

impl CoreTrait {
    pub const ALL: [CoreTrait; 6] = [
        CoreTrait::Eq,
        CoreTrait::Ord,
        CoreTrait::Hash,
        CoreTrait::Display,
        CoreTrait::Debug,
        CoreTrait::Clone,
    ];

    pub fn name(self) -> &'static str {
        match self {
            CoreTrait::Eq => "Eq",
            CoreTrait::Ord => "Ord",
            CoreTrait::Hash => "Hash",
            CoreTrait::Display => "Display",
            CoreTrait::Debug => "Debug",
            CoreTrait::Clone => "Clone",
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

    /// Whether the trait with the name is the one of `std.traits`. A program can have
    /// a trait `Eq` of its own.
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
pub fn built_in(core: CoreTrait, base: &str) -> Option<BuiltIn> {
    use CoreTrait::{Debug, Display, Eq, Hash, Ord};
    let when = |has: bool, yes: BuiltIn| if has { yes } else { BuiltIn::No };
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
}
