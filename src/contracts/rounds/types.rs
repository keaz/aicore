//! The names of types on the ways through a function, when the walk asks about all places.
//!
//! A value has the name of its type, such as `Option[Int]`. In a generic function, the
//! names of its type parameters stand for the types of the call, as far as the checker
//! knows them. A name that stays a type parameter can be any type.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::{Known, Scope, Walk};
use crate::const_eval::IntKind;
use crate::contracts::calls::functions;
use crate::ir;

/// The type of a value that has one, which the walk does not know.
pub(super) const UNKNOWN: &str = "?";
pub(super) const TUPLE: &str = "Tuple";
/// Types inside of each other, to find out whether a value needs memory.
const MAX_DEPTH: usize = 8;

/// The type parameters of a call, with the types that they stand for.
pub(super) type Arguments = BTreeMap<String, String>;

/// The structs and the enums of a program, by their names.
pub(super) struct Types<'p> {
    structs: BTreeMap<&'p str, &'p ir::StructDef>,
    enums: BTreeMap<&'p str, &'p ir::EnumDef>,
    variants: BTreeSet<&'p str>,
    /// The names of all type parameters.
    parameters: BTreeSet<&'p str>,
}

impl<'p> Types<'p> {
    fn of_program(program: &'p ir::Program) -> Self {
        let mut structs = BTreeMap::new();
        let mut enums = BTreeMap::new();
        let mut parameters = BTreeSet::new();
        let mut unclear = BTreeSet::new();
        for item in &program.items {
            let generics = match item {
                ir::Item::Struct(def) => {
                    let other = structs.insert(def.name.as_str(), def);
                    if other.is_some_and(|other| !have_same_fields(other, def)) {
                        unclear.insert(def.name.as_str());
                    }
                    &def.generics
                }
                ir::Item::Enum(def) => {
                    let other = enums.insert(def.name.as_str(), def);
                    if other.is_some_and(|other| !have_same_variants(other, def)) {
                        unclear.insert(def.name.as_str());
                    }
                    &def.generics
                }
                ir::Item::Trait(def) => &def.generics,
                _ => continue,
            };
            parameters.extend(generics.iter().map(|it| it.name.as_str()));
        }
        let of_functions = functions(program).flat_map(|func| &func.generics);
        parameters.extend(of_functions.map(|it| it.name.as_str()));
        for name in unclear {
            structs.remove(name);
            enums.remove(name);
        }
        let variants = program.items.iter().filter_map(|item| match item {
            ir::Item::Enum(def) => Some(&def.variants),
            _ => None,
        });
        Self {
            variants: variants.flatten().map(|it| it.name.as_str()).collect(),
            structs,
            enums,
            parameters,
        }
    }

    pub(super) fn is_parameter(&self, name: &str) -> bool {
        self.parameters.contains(name)
    }

    pub(super) fn variants_of(&self, name: &str) -> Option<&'p [ir::VariantDef]> {
        Some(&self.enums.get(name)?.variants)
    }

    pub(super) fn is_variant(&self, name: &str) -> bool {
        self.variants.contains(name)
    }
}

/// More than one module of `std` declares some types, such as `Bytes`.
fn have_same_fields(a: &ir::StructDef, b: &ir::StructDef) -> bool {
    let is_same = |(a, b): (&ir::Field, &ir::Field)| a.name == b.name && a.ty == b.ty;
    have_same_generics(&a.generics, &b.generics)
        && a.fields.len() == b.fields.len()
        && a.fields.iter().zip(&b.fields).all(is_same)
}

fn have_same_variants(a: &ir::EnumDef, b: &ir::EnumDef) -> bool {
    let is_same =
        |(a, b): (&ir::VariantDef, &ir::VariantDef)| a.name == b.name && a.payload == b.payload;
    have_same_generics(&a.generics, &b.generics)
        && a.variants.len() == b.variants.len()
        && a.variants.iter().zip(&b.variants).all(is_same)
}

fn have_same_generics(a: &[ir::GenericParam], b: &[ir::GenericParam]) -> bool {
    let names = |generics: &[ir::GenericParam]| {
        let names = generics.iter().map(|it| it.name.clone());
        names.collect::<Vec<_>>()
    };
    names(a) == names(b)
}

/// `Result` and its arguments `Vec[Int]` and `E`, for `Result[Vec[Int], E]`.
pub(super) fn split(ty: &str) -> (&str, Vec<&str>) {
    let Some((name, inner)) = ty.split_once('[') else {
        return (ty, Vec::new());
    };
    let Some(inner) = inner.strip_suffix(']') else {
        return (ty, Vec::new());
    };
    let mut args = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (at, ch) in inner.char_indices() {
        match ch {
            '[' | '(' => depth += 1,
            ']' | ')' => depth -= 1,
            ',' if depth == 0 => {
                args.push(inner[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    args.push(inner[start..].trim());
    (name, args)
}

/// `ty` with the types of `arguments` in the place of their names.
fn with_arguments(ty: &str, arguments: &Arguments) -> String {
    let is_part = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut written = String::new();
    let mut rest = ty;
    while !rest.is_empty() {
        let end = rest.find(|ch| !is_part(ch)).unwrap_or(rest.len());
        let (name, after) = rest.split_at(end);
        written += arguments.get(name).map_or(name, String::as_str);
        let end = after.find(is_part).unwrap_or(after.len());
        written += &after[..end];
        rest = &after[end..];
    }
    written
}

impl<'p> Scope<'p> {
    pub(super) fn names(&self) -> &Types<'p> {
        self.names.get_or_init(|| Types::of_program(self.program))
    }

    pub(super) fn fields_of(&self, name: &str) -> Option<&'p [ir::Field]> {
        Some(&self.names().structs.get(name)?.fields)
    }

    /// The type of the field `field` of a value of the type `ty`.
    pub(super) fn type_of_field(&self, ty: &str, field: &str) -> Option<String> {
        let (name, args) = split(ty);
        if name == TUPLE {
            let index = field.parse::<usize>().ok()?;
            return Some(args.get(index)?.to_string());
        }
        let def = self.names().structs.get(name)?;
        let field = def.fields.iter().find(|it| it.name == field)?;
        self.with_generics(field.ty, &def.generics, &args)
    }

    /// The type of the value in the variant `variant` of a value of the type `ty`.
    pub(super) fn type_in_variant(&self, ty: &str, variant: &str) -> Option<String> {
        let (name, args) = split(ty);
        let def = self.names().enums.get(name)?;
        let variant = def.variants.iter().find(|it| it.name == variant)?;
        self.with_generics(variant.payload?, &def.generics, &args)
    }

    fn with_generics(
        &self,
        ty: ir::TypeId,
        generics: &[ir::GenericParam],
        args: &[&str],
    ) -> Option<String> {
        let ty = self.type_name(ty)?;
        if generics.is_empty() || generics.len() != args.len() {
            return Some(ty.to_string());
        }
        let args = args.iter().map(|it| it.to_string());
        let names = generics.iter().map(|it| it.name.clone());
        Some(with_arguments(ty, &names.zip(args).collect()))
    }

    /// Whether each value of the type `ty` needs at least one byte. "No" can also mean that
    /// the walk does not know it, as for a type parameter.
    pub(super) fn needs_memory(&self, ty: &str) -> bool {
        self.needs_memory_at(ty, 0)
    }

    fn needs_memory_at(&self, ty: &str, depth: usize) -> bool {
        let (name, args) = split(ty);
        let names = self.names();
        if depth == MAX_DEPTH || names.is_parameter(name) {
            return false;
        }
        if IntKind::from_type_name(name).is_some() {
            return true;
        }
        let is_large =
            |ty: Option<String>| ty.is_some_and(|it| self.needs_memory_at(&it, depth + 1));
        if let Some(def) = names.enums.get(name) {
            // With two variants, a value has to say which one it is.
            let mut variants = def.variants.iter();
            return def.variants.len() > 1
                || variants.any(|it| is_large(self.type_in_variant(ty, &it.name)));
        }
        match name {
            "Bool" | "Char" | "Float" | "Float32" | "Float64" | "String" | "Vec" => true,
            TUPLE => args.iter().any(|ty| self.needs_memory_at(ty, depth + 1)),
            _ => names.structs.get(name).is_some_and(|def| {
                let mut fields = def.fields.iter();
                fields.any(|field| is_large(self.type_of_field(ty, &field.name)))
            }),
        }
    }
}

impl<'p> Walk<'p, '_> {
    /// The name of a type in the code that the walk reads.
    pub(super) fn type_at(&self, id: ir::TypeId) -> Option<Rc<str>> {
        let known = self.type_names.borrow().get(&id).cloned();
        let name = match known {
            Some(name) => name,
            None => {
                let name = Rc::<str>::from(self.scope.type_name(id)?);
                self.type_names.borrow_mut().insert(id, name.clone());
                name
            }
        };
        let mut arguments = self.arguments.keys();
        Some(match arguments.any(|it| name.contains(it.as_str())) {
            true => with_arguments(&name, &self.arguments).into(),
            false => name,
        })
    }

    /// The type of the result of `callee`. When the function gives back the type of an
    /// argument, the walk can know more about it than the declaration says.
    pub(super) fn type_of_result(
        &self,
        callee: &ir::Function,
        values: &[Known],
    ) -> Option<Rc<str>> {
        let mut params = callee.params.iter().zip(values);
        let same = params.find(|(param, _)| param.ty == callee.ret_type);
        let known = match same {
            Some((_, Known::Data(atom))) if self.talk.is_some() => {
                self.atoms[*atom as usize].clone()
            }
            _ => None,
        };
        let known = known.filter(|ty| !ty.contains(UNKNOWN));
        known.or_else(|| self.type_at(callee.ret_type))
    }

    /// The types that the type parameters of `callee` stand for in the call `node`.
    pub(super) fn arguments_of(&self, node: ir::NodeId, callee: &ir::Function) -> Arguments {
        let types = match self.talk {
            Some(_) => self.scope.program.call_type_args.get(&node),
            None => None,
        };
        let is_known = |it: &&ir::CallTypeArgs| {
            it.callee == callee.symbol
                && it.own.is_none()
                && it.of_method.is_empty()
                && it.types.len() == callee.generics.len()
        };
        let Some(types) = types.filter(is_known) else {
            return Arguments::new();
        };
        let names = callee.generics.iter().map(|it| it.name.clone());
        let types = types.types.iter();
        let types = types.map(|ty| with_arguments(ty, &self.arguments));
        names.zip(types).collect()
    }

    /// Notes the type of a value that has none yet.
    pub(super) fn has_type(&mut self, value: &Known, ty: Option<&str>) {
        let (Known::Data(atom), Some(ty), Some(_)) = (value, ty, &self.talk) else {
            return;
        };
        let known = &mut self.atoms[*atom as usize];
        if known.as_deref() == Some(UNKNOWN) && !ty.contains(UNKNOWN) {
            *known = Some(ty.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{split, with_arguments, Arguments};

    #[test]
    fn a_type_has_a_name_and_arguments() {
        assert_eq!(split("Int"), ("Int", vec![]));
        assert_eq!(split("Vec[Int]"), ("Vec", vec!["Int"]));
        assert_eq!(
            split("Result[Tuple[Int, T], Fn[A, B]]"),
            ("Result", vec!["Tuple[Int, T]", "Fn[A, B]"])
        );
    }

    /// Two names change at the same time: `T` stands for a type with a `U` of another
    /// function.
    #[test]
    fn arguments_take_the_place_of_whole_names() {
        let types = [("T", "Vec[U]"), ("U", "Int")];
        let types = types.map(|(name, ty)| (name.to_string(), ty.to_string()));
        let types = Arguments::from(types);
        let written = with_arguments("Result[T, TU] U T_U", &types);
        assert_eq!(written, "Result[Vec[U], TU] Int T_U");
    }
}
