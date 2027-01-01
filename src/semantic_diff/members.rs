//! What `liyana diff --semantic` compares besides functions: traits, `impl` blocks, and the
//! constants and types in them. The methods are functions with a name such as
//! `Circle::area`, `Show::show` or `Show[Circle]::show`.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::{
    render_expr, render_generic_param, render_type,
    types::{reach, visibility_name},
    Declarations, FunctionKey, SemanticChange,
};
use crate::ast::{self, TypeExpr, TypeKind, Visibility};
use crate::derive;
use crate::resolver::effective_visibility;
use crate::self_type::{self_in_type, without_self};

/// Where a function, a constant or a type is declared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Place {
    /// In a module, or in an `impl` without a trait.
    Own,
    /// In the trait with this name. The flag says whether it has a value or a body there,
    /// which an `impl` can leave out.
    Trait(String, bool),
    /// In the `impl` of a trait with this name, such as `Show[Circle]`.
    Impl(String),
}

/// The module, the kind and the name of an item.
pub(super) type ItemKey = (String, ItemKind, String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ItemKind {
    Constant,
    Impl,
    Trait,
    Type,
}

impl ItemKind {
    fn name(self) -> &'static str {
        match self {
            Self::Constant => "constant",
            Self::Impl => "impl",
            Self::Trait => "trait",
            Self::Type => "type",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Item {
    Constant {
        ty: String,
        value: Option<String>,
        visibility: Visibility,
        place: Place,
    },
    Impl {
        /// `None` for a derived trait, which has no type parameters of its own.
        generics: Option<Vec<String>>,
    },
    Trait {
        visibility: Visibility,
        generics: Vec<String>,
        supertraits: Vec<String>,
    },
    Type {
        /// The bounds in a trait, or the type in an `impl`.
        text: String,
        place: Place,
    },
}

impl Item {
    fn payload(&self) -> Value {
        match self {
            Self::Constant { ty, value, .. } => json!({ "type": ty, "value": value }),
            Self::Impl { generics } => json!({ "generics": generics }),
            Self::Trait {
                visibility,
                generics,
                supertraits,
            } => json!({
                "visibility": visibility_name(*visibility),
                "generics": generics,
                "supertraits": supertraits,
            }),
            Self::Type {
                text,
                place: Place::Trait(..),
            } => json!({ "bounds": text }),
            Self::Type { text, .. } => json!({ "type": text }),
        }
    }

    fn place(&self) -> &Place {
        match self {
            Self::Constant { place, .. } | Self::Type { place, .. } => place,
            Self::Impl { .. } | Self::Trait { .. } => &Place::Own,
        }
    }
}

impl Declarations {
    pub(super) fn add_trait(&mut self, module: &str, def: &ast::TraitDef) {
        // `Self` and the first type parameter are the same type.
        let own = def.generics.first().map(|it| TypeExpr {
            kind: TypeKind::Named {
                name: it.name.clone(),
                args: Vec::new(),
            },
            span: it.span,
        });
        for method in &def.methods {
            let method = match &own {
                Some(own) => without_self(method, own, &def.generics[0].name),
                None => method.clone(),
            };
            let place = Place::Trait(def.name.clone(), method.is_default);
            self.add_member(module, &def.name, &method, place, &[]);
        }
        for ty in &def.types {
            let item = Item::Type {
                text: ty.bounds.join(" + "),
                place: Place::Trait(def.name.clone(), false),
            };
            let name = format!("{}::{}", def.name, ty.name);
            self.items
                .insert((module.to_string(), ItemKind::Type, name), item);
        }
        let supertraits = def.supertraits.iter().map(|it| {
            let args: Vec<_> = it.args.iter().map(render_type).collect();
            match args.is_empty() {
                true => it.name.clone(),
                false => format!("{}[{}]", it.name, args.join(", ")),
            }
        });
        let item = Item::Trait {
            visibility: effective_visibility(module, def.visibility, &def.name),
            generics: def.generics.iter().map(render_generic_param).collect(),
            supertraits: supertraits.collect(),
        };
        let key = (module.to_string(), ItemKind::Trait, def.name.clone());
        self.items.insert(key, item);
    }

    pub(super) fn add_impl(&mut self, module: &str, def: &ast::ImplDef) {
        let params: BTreeSet<_> = def.generics.iter().map(|it| it.name.as_str()).collect();
        let target = match def.is_inherent {
            true => def.target.as_ref(),
            false => def.trait_args.first(),
        };
        let name = match (def.is_inherent, target) {
            (true, Some(target)) => shown(target, &params),
            (true, None) => def.trait_name.clone(),
            (false, _) => {
                let args: Vec<_> = (def.trait_args.iter())
                    .map(|ty| shown(ty, &params))
                    .collect();
                format!("{}[{}]", def.trait_name, args.join(", "))
            }
        };
        let place = match def.is_inherent {
            true => Place::Own,
            false => Place::Impl(name.clone()),
        };
        let target_name = match target.map(|ty| &ty.kind) {
            Some(TypeKind::Named { name, .. }) => name.as_str(),
            _ => "",
        };
        let of_methods = match def.is_inherent {
            true => def.generics.as_slice(),
            false => &[],
        };
        for method in &def.methods {
            let method = match target {
                Some(target) => without_self(method, target, target_name),
                None => method.clone(),
            };
            self.add_member(module, &name, &method, place.clone(), of_methods);
        }
        if def.is_inherent {
            return;
        }
        for ty in &def.types {
            let mut found = ty.ty.clone();
            if let (Some(found), Some(target)) = (&mut found, target) {
                self_in_type(found, target);
            }
            let item = Item::Type {
                text: found.as_ref().map(render_type).unwrap_or_default(),
                place: place.clone(),
            };
            let key = (
                module.to_string(),
                ItemKind::Type,
                format!("{name}::{}", ty.name),
            );
            self.items.insert(key, item);
        }
        let generics = Some(def.generics.iter().map(render_generic_param).collect());
        let key = (module.to_string(), ItemKind::Impl, name);
        self.items.insert(key, Item::Impl { generics });
    }

    /// The traits that `#[derive(..)]` gives to the type `name`.
    pub(super) fn add_derives(&mut self, module: &str, name: &str, attrs: &[ast::Attribute]) {
        for (of, _) in derive::names(attrs) {
            let key = (module.to_string(), ItemKind::Impl, format!("{of}[{name}]"));
            self.items.insert(key, Item::Impl { generics: None });
        }
    }

    /// Adds a method or a constant of the block `of`. `generics` are the type parameters of
    /// an `impl` without a trait: its methods show a change of them. For the `impl` of a
    /// trait that is a change of the block.
    fn add_member(
        &mut self,
        module: &str,
        of: &str,
        member: &ast::Function,
        place: Place,
        generics: &[ast::GenericParam],
    ) {
        let name = format!("{of}::{}", member.name);
        if member.is_const {
            self.add_constant(module, name, member, place);
            return;
        }
        let mut semantic = self.function_semantic(module, member);
        semantic.place = place;
        let of_block = generics.iter().map(render_generic_param);
        semantic.signature.generics = of_block.chain(semantic.signature.generics).collect();
        let key = FunctionKey {
            module: module.to_string(),
            function: name,
        };
        self.functions.insert(key, semantic);
    }

    pub(super) fn add_constant(
        &mut self,
        module: &str,
        name: String,
        constant: &ast::Function,
        place: Place,
    ) {
        let has_value = !matches!(place, Place::Trait(_, false));
        let value = constant.body.tail.as_ref().filter(|_| has_value);
        let item = Item::Constant {
            ty: render_type(&constant.ret_type),
            visibility: effective_visibility(module, constant.visibility, &name),
            value: value.map(|value| render_expr(value)),
            place,
        };
        self.items
            .insert((module.to_string(), ItemKind::Constant, name), item);
    }

    /// Whether the block of `place` is only in this program and not in `other`. For the
    /// block of an `impl` there is one change, and none for its members.
    pub(super) fn is_new_block(&self, module: &str, place: &Place, other: &Self) -> bool {
        let (kind, name) = match place {
            Place::Own => return false,
            Place::Trait(name, _) => (ItemKind::Trait, name),
            Place::Impl(name) => (ItemKind::Impl, name),
        };
        let key = (module.to_string(), kind, name.clone());
        self.items.contains_key(&key) && !other.items.contains_key(&key)
    }
}

/// The type as a part of the name of a block. A type parameter is `_`, because another
/// name for it changes nothing, and `Stack[_]` is `Stack`.
fn shown(ty: &TypeExpr, params: &BTreeSet<&str>) -> String {
    let TypeKind::Named { name, args } = &ty.kind else {
        return render_type(ty);
    };
    if ast::associated_type(ty).is_some() {
        return render_type(ty);
    }
    if args.is_empty() && params.contains(name.as_str()) {
        return "_".to_string();
    }
    let args: Vec<_> = args.iter().map(|ty| shown(ty, params)).collect();
    match args.iter().all(|it| it == "_") {
        true => name.clone(),
        false => format!("{name}[{}]", args.join(", ")),
    }
}

/// The changes of constants, associated types, traits and `impl` blocks.
pub(super) fn item_changes(old: &Declarations, new: &Declarations) -> Vec<SemanticChange> {
    let keys: BTreeSet<_> = old.items.keys().chain(new.items.keys()).collect();
    let mut changes = Vec::new();
    for key in keys {
        let (before, after) = (old.items.get(key), new.items.get(key));
        let mut push = |what: &str, breaking: bool, old: Option<Value>, new: Option<Value>| {
            changes.push(SemanticChange {
                kind: what.to_string(),
                module: key.0.clone(),
                function: String::new(),
                effect: None,
                item: Some(key.2.clone()),
                breaking,
                old,
                new,
                detail: None,
            });
        };
        let kind = key.1.name();
        match (before, after) {
            (None, Some(after)) => {
                let is_new = new.is_new_block(&key.0, after.place(), old);
                if is_new && matches!(after.place(), Place::Impl(_)) {
                    continue;
                }
                // Each `impl` of the trait needs it.
                let is_missing = matches!(after.place(), Place::Trait(_, false)) && !is_new;
                push(
                    &format!("{kind}_added"),
                    is_missing,
                    None,
                    Some(after.payload()),
                );
            }
            (Some(before), None) => {
                let is_gone = old.is_new_block(&key.0, before.place(), new);
                let is_of_impl = matches!(before.place(), Place::Impl(_));
                if is_gone && is_of_impl {
                    continue;
                }
                // The `impl` has the value of the trait now.
                let has_default = is_of_impl && key.1 == ItemKind::Constant;
                push(
                    &format!("{kind}_removed"),
                    !has_default,
                    Some(before.payload()),
                    None,
                );
            }
            (Some(before), Some(after)) => compare_item(before, after, &mut push),
            (None, None) => {}
        }
    }
    changes
}

fn compare_item(
    before: &Item,
    after: &Item,
    push: &mut impl FnMut(&str, bool, Option<Value>, Option<Value>),
) {
    let mut compare = |what: &str, before: &Value, after: &Value, breaking: bool| {
        if before != after {
            push(what, breaking, Some(before.clone()), Some(after.clone()));
        }
    };
    match (before, after) {
        (
            Item::Constant { ty, value, .. },
            Item::Constant {
                ty: new_ty,
                value: new_value,
                ..
            },
        ) => {
            compare("constant_type_changed", &json!(ty), &json!(new_ty), true);
            // Without the value in the trait, each `impl` needs one.
            let is_gone = value.is_some() && new_value.is_none();
            compare(
                "constant_value_changed",
                &json!(value),
                &json!(new_value),
                is_gone,
            );
        }
        (Item::Type { text, .. }, Item::Type { text: new_text, .. }) => {
            compare("type_changed", &json!(text), &json!(new_text), true);
        }
        (
            Item::Trait {
                visibility,
                generics,
                supertraits,
            },
            Item::Trait {
                visibility: new_visibility,
                generics: new_generics,
                supertraits: new_supertraits,
            },
        ) => {
            compare(
                "visibility_changed",
                &json!(visibility_name(*visibility)),
                &json!(visibility_name(*new_visibility)),
                reach(*new_visibility) < reach(*visibility),
            );
            compare(
                "generics_changed",
                &json!(generics),
                &json!(new_generics),
                true,
            );
            compare(
                "supertraits_changed",
                &json!(supertraits),
                &json!(new_supertraits),
                true,
            );
        }
        (
            Item::Impl {
                generics: Some(generics),
            },
            Item::Impl {
                generics: Some(new_generics),
            },
        ) => {
            compare(
                "generics_changed",
                &json!(generics),
                &json!(new_generics),
                true,
            );
        }
        // One of the two is derived.
        _ => {}
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::fs;

    use super::super::{diff_files, SemanticDiffReport};

    pub(crate) fn diff(old: &str, new: &str) -> SemanticDiffReport {
        let dir = tempfile::tempdir().expect("tempdir");
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            fs::write(&path, format!("module demo.main;\n{text}")).expect("write file");
            path
        };
        diff_files(&write("v1.liy", old), &write("v2.liy", new)).expect("diff")
    }

    pub(crate) fn assert_changes(old: &str, new: &str, expected: &[(&str, &str, bool)]) {
        let report = diff(old, new);
        let found: Vec<_> = (report.changes.iter())
            .map(|it| {
                let name = it.item.as_deref().unwrap_or(&it.function);
                (it.kind.as_str(), name, it.breaking)
            })
            .collect();
        assert_eq!(found, expected);
    }

    #[test]
    fn methods_are_compared_as_functions() {
        assert_changes(
            r#"
struct Circle { r: Int }
struct Stack[T] { items: Vec[T] }
impl Circle {
    fn area(self) -> Int { self.r }
    fn scale(self: Circle, by: Int) -> Circle { Circle { r: self.r * by } }
    fn old(self) -> Int { 0 }
}
impl[T] Stack[T] { fn size(self) -> Int { 0 } }
impl Stack[Int] { fn total(self) -> Int { 0 } }
"#,
            r#"
struct Circle { r: Int }
struct Stack[T] { items: Vec[T] }
impl Circle {
    fn area(self: Circle) -> Int effects { io } requires self.r > 0 { self.r }
    fn scale(self, by: Float64) -> Self { self }
    fn new(r: Int) -> Self { Circle { r: r } }
}
impl[T: Eq] Stack[T] { fn size(self) -> Int { 0 } }
impl Stack[Int] { fn total(self) -> Float64 { 0.0 } }
"#,
            &[
                ("effects_changed", "Circle::area", true),
                ("requires_changed", "Circle::area", true),
                ("function_added", "Circle::new", false),
                ("function_removed", "Circle::old", true),
                ("params_changed", "Circle::scale", true),
                ("generics_changed", "Stack::size", true),
                ("return_changed", "Stack[Int]::total", true),
            ],
        );
    }

    #[test]
    fn capabilities_are_compared_like_effects() {
        assert_changes(
            r#"
trait Source { fn next(self: Self) -> Bool effects { fs } capabilities { fs }; }
fn copy(p: String) -> Bool effects { fs, io } capabilities { io, fs } { true }
fn less(p: String) -> Bool effects { fs } capabilities { fs } { true }
fn more(p: String) -> Bool effects { fs } { true }
"#,
            r#"
trait Source { fn next(self: Self) -> Bool effects { fs }; }
fn copy(p: String) -> Bool effects { io, fs } capabilities { fs, io } { true }
fn less(p: String) -> Bool effects { fs } { true }
fn more(p: String) -> Bool effects { fs } capabilities { fs } { true }
"#,
            &[
                ("capabilities_changed", "Source::next", true),
                ("capabilities_changed", "less", false),
                ("capabilities_changed", "more", true),
            ],
        );
    }

    #[test]
    fn the_effects_in_a_function_type_are_a_part_of_it() {
        assert_changes(
            r#"
struct Jobs { left: Int }
fn each(f: Fn(Int) -> Int) -> () { () }
fn make() -> Fn() -> Int { || -> Int { 1 } }
fn order(f: Fn(Int) -> Int effects { io, fs }) -> () { () }
fn run[T](f: Fn(T) -> T, x: T) -> T { x }
impl Jobs { fn walk(self, f: Fn() -> Int effects { io }) -> () { () } }
impl Iterator[Jobs] { type Item = Fn() -> Int; }
"#,
            r#"
struct Jobs { left: Int }
fn each(f: Fn(Int) -> Int effects { io }) -> () { () }
fn make() -> (Fn() -> Int effects { io }) { || -> Int { 1 } }
fn order(f: Fn(Int) -> Int effects { fs, io }) -> () { () }
fn run[T, effect E](f: Fn(T) -> T effects { E }, x: T) -> T effects { E } { x }
impl Jobs { fn walk(self, f: Fn() -> Int) -> () { () } }
impl Iterator[Jobs] { type Item = Fn() -> Int effects { io }; }
"#,
            &[
                ("type_changed", "Iterator[Jobs]::Item", true),
                ("params_changed", "Jobs::walk", true),
                ("params_changed", "each", true),
                ("return_changed", "make", true),
                ("generics_changed", "run", true),
                ("params_changed", "run", true),
                ("effects_changed", "run", true),
            ],
        );
    }

    #[test]
    fn a_change_of_a_trait_counts_for_its_callers_and_its_impls() {
        assert_changes(
            r#"
trait Shape[T] {
    const SIDES: Int;
    const NAME: String = "shape";
    type Unit: Display;
    fn area(self: T) -> Int;
    fn edge(self: T) -> Int { 0 }
    fn log(self: T) -> () effects { io };
    fn scale(self: T, by: Int) -> Int requires by > 0;
    fn width(self: T) -> Int;
}
trait Old[T] { fn gone(self: T) -> Int; }
"#,
            r#"
trait Shape[T]: Named {
    const SIDES: UInt8;
    const NAME: String;
    const KIND: Int;
    const LIMIT: Int = 3;
    type Unit: Display + Eq;
    type Color;
    fn area(self) -> Int { 0 }
    fn edge(self: T) -> Int;
    fn log(self: T) -> ();
    fn scale(self: T, by: Int) -> Int;
    fn width(self: T) -> Int ensures result >= 0;
    fn must(self: T) -> Int;
    fn may(self: T) -> Int { 1 }
}
trait Named[T] { fn name(self: T) -> String; }
"#,
            &[
                ("constant_added", "Shape::KIND", true),
                ("constant_added", "Shape::LIMIT", false),
                ("constant_value_changed", "Shape::NAME", true),
                ("constant_type_changed", "Shape::SIDES", true),
                ("trait_added", "Named", false),
                ("trait_removed", "Old", true),
                ("supertraits_changed", "Shape", true),
                ("type_added", "Shape::Color", true),
                ("type_changed", "Shape::Unit", true),
                ("function_added", "Named::name", false),
                ("function_removed", "Old::gone", true),
                ("default_changed", "Shape::area", false),
                ("default_changed", "Shape::edge", true),
                // An `impl` with the effect does not fit any more.
                ("effects_changed", "Shape::log", true),
                ("function_added", "Shape::may", false),
                ("function_added", "Shape::must", true),
                // An `impl` with a `requires` clause does not fit any more, and one that
                // breaks the new `ensures` clause does not either.
                ("requires_changed", "Shape::scale", true),
                ("ensures_changed", "Shape::width", true),
            ],
        );
    }

    #[test]
    fn an_impl_of_a_trait_is_one_change() {
        let header = r#"
struct Circle { r: Int }
struct Stack[T] { items: Vec[T] }
trait Shape[T] {
    const SIDES: Int = 0;
    type Unit;
    fn area(self: T) -> Int;
    fn edge(self: T) -> Int { 0 }
}
"#;
        let old = r#"
impl Shape[Circle] {
    const SIDES: Int = 1;
    type Unit = Int;
    fn area(self) -> Int effects { io } { 1 }
    fn edge(self) -> Int { 2 }
}
impl[T] Shape[Stack[T]] { type Unit = Self; fn area(self) -> Int { 1 } }
impl Mark[Circle];
#[derive(Eq, Debug)]
struct Point { x: Int }
"#;
        let new = r#"
impl Shape[Circle] {
    type Unit = String;
    fn area(self: Circle) -> Int { 1 }
}
impl[Item: Eq] Shape[Stack[Item]] { type Unit = Stack[Item]; fn area(self) -> Int { 1 } }
impl[T: Eq] Mark[T] {}
struct Point { x: Int }
impl Eq[Point] { fn eq(self: Point, other: Point) -> Bool { true } }
"#;
        assert_changes(
            &format!("{header}{old}"),
            &format!("{header}{new}"),
            &[
                ("constant_removed", "Shape[Circle]::SIDES", false),
                ("impl_removed", "Debug[Point]", true),
                ("impl_removed", "Mark[Circle]", true),
                ("impl_added", "Mark[_]", false),
                ("generics_changed", "Shape[Stack]", true),
                ("type_changed", "Shape[Circle]::Unit", true),
                ("type_changed", "Shape[Stack]::Unit", true),
                ("function_added", "Eq[Point]::eq", false),
                ("effects_changed", "Shape[Circle]::area", false),
                ("function_removed", "Shape[Circle]::edge", false),
                ("params_changed", "Shape[Stack]::area", true),
            ],
        );
    }

    #[test]
    fn a_constant_has_a_type_and_a_value() {
        let report = diff(
            "const LIMIT: Int = 3;\nstruct H { n: Int }\nimpl H { const SIZE: Int = 4; const OLD: Int = 1; }\n",
            "const LIMIT: Int = 2 + 2;\nstruct H { n: Int }\nimpl H { const SIZE: UInt8 = 4; }\n",
        );
        let json = serde_json::to_value(&report).expect("json");
        assert_eq!(
            json["changes"],
            serde_json::json!([
                {
                    "kind": "constant_removed",
                    "module": "demo.main",
                    "item": "H::OLD",
                    "breaking": true,
                    "old": { "type": "Int", "value": "1" },
                },
                {
                    "kind": "constant_type_changed",
                    "module": "demo.main",
                    "item": "H::SIZE",
                    "breaking": true,
                    "old": "Int",
                    "new": "UInt8",
                },
                {
                    "kind": "constant_value_changed",
                    "module": "demo.main",
                    "item": "LIMIT",
                    "breaking": false,
                    "old": "3",
                    "new": "(2 + 2)",
                },
            ])
        );
    }
}
