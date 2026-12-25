//! Associated types in the IR.
//!
//! The IR has types as text. `T::Item` with `T: Iterator` is the text
//! `IteratorǃItem[T]` there: the name of the trait and of the type with a letter
//! between them that no source name can have, and then the type arguments of the
//! trait. So text that is split into words keeps the name in one piece, and code
//! that replaces type parameters needs to know nothing about it. The pass
//! [`crate::associated_types`] makes these names, and [`shown`] turns them back.
//!
//! Where the types are known, [`Projections`] says what the associated type is.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use crate::fn_effects::{self, EFFECT_MARK};
use crate::type_names::is_prelude_type;
use crate::typecheck::{extract_generic_args, matches_type, substitute_type_vars};

/// Between the name of a trait and the name of its type.
const MARK: char = '\u{01C3}';

/// How many associated types can lead to each other. Only a type that needs itself
/// has more.
pub const MAX_STEPS: usize = 64;

/// No type of a program is so long. One that needs itself twice gets there before
/// [`MAX_STEPS`].
pub const MAX_TEXT: usize = 1 << 16;

/// The name in the IR of the type `item` of the trait `trait_name`.
pub fn name_of(trait_name: &str, item: &str) -> String {
    format!("{trait_name}{MARK}{item}")
}

/// The trait and the name of an associated type, from its name in the IR.
pub fn parts_of_name(name: &str) -> Option<(&str, &str)> {
    name.split_once(MARK)
}

/// Whether the type `ty` is an associated type. The types in its arguments do not
/// count.
pub fn is_projection(ty: &str) -> bool {
    let name = ty.split('[').next().unwrap_or(ty);
    name.contains(MARK)
}

/// Whether an associated type is in `ty`.
pub fn has_projection(ty: &str) -> bool {
    ty.contains(MARK)
}

/// The trait, the name and the type arguments of the trait, when `ty` is an
/// associated type.
pub fn parts_of(ty: &str) -> Option<(&str, &str, Vec<String>)> {
    let (trait_name, item) = parts_of_name(ty.split('[').next()?)?;
    Some((trait_name, item, extract_generic_args(ty)?))
}

/// `text` with its associated types as a program writes them: `T::Item`, and
/// `Convert[T, Int]::Out` for a trait with more type parameters or when another type
/// in the text has the same short form.
pub fn shown(text: &str) -> Cow<'_, str> {
    if !has_projection(text) {
        return Cow::Borrowed(text);
    }
    let mut full = BTreeMap::new();
    let short = replaced(text, &mut |trait_name, item, args| {
        let short = short_form(trait_name, item, args);
        let traits: &mut BTreeSet<String> = full.entry(short.clone()).or_default();
        traits.insert(trait_name.to_string());
        short
    });
    if full.values().all(|traits| traits.len() == 1) {
        return Cow::Owned(short);
    }
    Cow::Owned(replaced(text, &mut full_form))
}

/// `text` with `_` in place of its associated types. `I::Item` names `I`, but it does not
/// say what `I` is.
pub fn without_items(text: &str) -> Cow<'_, str> {
    match has_projection(text) {
        true => Cow::Owned(replaced(text, &mut |_, _, _| "_".to_string())),
        false => Cow::Borrowed(text),
    }
}

fn short_form(trait_name: &str, item: &str, args: &[String]) -> String {
    match args {
        [ty] => format!("{ty}::{item}"),
        _ => full_form(trait_name, item, args),
    }
}

/// `Left[T]::Out`, which also says the trait.
pub fn full_form(trait_name: &str, item: &str, args: &[String]) -> String {
    format!("{trait_name}[{}]::{item}", args.join(", "))
}

/// `text` with `form` of each associated type in it.
fn replaced(text: &str, form: &mut dyn FnMut(&str, &str, &[String]) -> String) -> String {
    let is_part = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(MARK) {
        let (start, trait_name) = before.split_at(before.trim_end_matches(is_part).len());
        let end = after.find(|c| !is_part(c)).unwrap_or(after.len());
        let (item, args) = after.split_at(end);
        match end_of_args(args).filter(|_| !trait_name.is_empty() && !item.is_empty()) {
            Some(end) => {
                let args = extract_generic_args(&args[..end]).unwrap_or_default();
                let args: Vec<_> = args.iter().map(|arg| replaced(arg, form)).collect();
                out.push_str(start);
                out.push_str(&form(trait_name, item, &args));
                rest = &after[item.len() + end..];
            }
            // Text of a program can have the letter too.
            None => {
                out.push_str(before);
                out.push(MARK);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The end of the `[..]` at the start of `text`.
fn end_of_args(text: &str) -> Option<usize> {
    let mut depth = 0;
    for (index, c) in text.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return (index > 0).then_some(index + 1);
        }
    }
    None
}

/// The type `text` with the names in it replaced. The name after `dyn` is a trait, and
/// the one after [`EFFECT_MARK`] is an effect.
pub fn with_names(text: &str, names: &BTreeMap<String, String>) -> String {
    let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(is_part) {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let (word, after) = rest.split_at(rest.find(|c| !is_part(c)).unwrap_or(rest.len()));
        let is_type = !out.ends_with("dyn ") && !out.ends_with(EFFECT_MARK);
        let new = names.get(word).filter(|_| is_type);
        out.push_str(new.map_or(word, String::as_str));
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The associated types of the `impl` blocks of a program.
#[derive(Debug, Clone, Default)]
pub struct Projections {
    /// By their name in the IR.
    types: BTreeMap<String, Vec<TypeOfImpl>>,
    /// The structs and enums of the program. Any other name can be a type parameter.
    declared: BTreeSet<String>,
}

/// `type Item = T;` of `impl[T] Iterator[Stack[T]]`.
#[derive(Debug, Clone)]
pub struct TypeOfImpl {
    /// The type arguments of the trait, with the type parameters of the `impl`.
    pub head: Vec<String>,
    pub params: BTreeSet<String>,
    pub ty: String,
    /// The `impl` in the program, and the others that are the right one where both
    /// fit, because a bound of this one never holds there.
    pub item: usize,
    pub gives_way_to: Vec<usize>,
}

impl Projections {
    pub fn declare(&mut self, name: &str) {
        self.declared.insert(name.to_string());
    }

    pub fn is_declared(&self, name: &str) -> bool {
        self.declared.contains(name) || is_prelude_type(name)
    }

    pub fn insert(&mut self, trait_name: &str, item: &str, ty: TypeOfImpl) {
        let types = self.types.entry(name_of(trait_name, item)).or_default();
        types.push(ty);
    }

    /// Takes the effects out of the function types, as after the check.
    pub fn erase_effects(&mut self) {
        for ty in self.types.values_mut().flatten() {
            for text in ty.head.iter_mut().chain([&mut ty.ty]) {
                if let Cow::Owned(new) = fn_effects::erase(text) {
                    *text = new;
                }
            }
        }
    }

    /// The type that the `impl` for the type arguments `args` gives the associated
    /// type `name`. `None` when no `impl` is for them, as for a type parameter.
    pub fn find(&self, name: &str, args: &[String]) -> Option<String> {
        let mut fits = Vec::new();
        for ty in self.types.get(name)? {
            let mut found = BTreeMap::new();
            let is_for = ty.head.len() == args.len()
                && (ty.head.iter().zip(args))
                    .all(|(pattern, arg)| matches_type(pattern, arg, &ty.params, &mut found));
            if is_for {
                fits.push((ty, found));
            }
        }
        let gives_way = |ty: &TypeOfImpl| {
            let mut others = fits.iter().map(|(other, _)| other.item);
            others.any(|other| ty.gives_way_to.contains(&other))
        };
        let (ty, found) = fits.iter().find(|(ty, _)| !gives_way(ty))?;
        Some(substitute_type_vars(&ty.ty, found, &ty.params))
    }

    /// [`resolved`](Self::resolved) for a program that passed the check for types that
    /// need themselves.
    pub fn known(&self, ty: String) -> String {
        match has_projection(&ty) {
            true => self.resolved(&ty).unwrap_or(ty),
            false => ty,
        }
    }

    /// `ty`, a type without aliases, with what the `impl` blocks say about the associated
    /// types in it. One of a type parameter stays, because a bound can give it. `None`
    /// when a type needs itself.
    pub fn resolved(&self, ty: &str) -> Option<String> {
        self.resolved_in(ty, MAX_STEPS)
    }

    fn resolved_in(&self, ty: &str, steps: usize) -> Option<String> {
        let args = extract_generic_args(ty).filter(|_| has_projection(ty));
        let (Some(args), Some((name, _))) = (args, ty.split_once('[')) else {
            return Some(ty.to_string());
        };
        let args = args.iter().map(|arg| self.resolved_in(arg, steps));
        let args: Vec<_> = args.collect::<Option<_>>()?;
        let is_param = |ty: &String| {
            let is_name = ty.chars().all(|c| c.is_alphanumeric() || c == '_');
            is_projection(ty) || (is_name && !self.is_declared(ty))
        };
        let is_open = !is_projection(name) || args.first().is_none_or(is_param);
        match self.find(name, &args).filter(|_| !is_open) {
            Some(next) if steps == 0 || next.len() > MAX_TEXT => None,
            Some(next) => self.resolved_in(&next, steps - 1),
            None => Some(format!("{name}[{}]", args.join(", "))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_associated_type_is_shown_as_a_program_writes_it() {
        let item = |of: &str, name: &str, args: &str| format!("{}[{args}]", name_of(of, name));
        let of_param = item("Iterator", "Item", "T");
        assert_eq!(shown(&of_param), "T::Item");
        let nested = item("Iterator", "Item", &item("Iterable", "Iter", "Vec[T]"));
        assert_eq!(
            shown(&format!("found '{nested}', not Int")),
            "found 'Vec[T]::Iter::Item', not Int"
        );
        assert_eq!(
            shown(&item("Convert", "Out", "T, Vec[Int]")),
            "Convert[T, Vec[Int]]::Out"
        );
        let both = format!(
            "{} and {}",
            item("Left", "Out", "T"),
            item("Right", "Out", "T")
        );
        assert_eq!(shown(&both), "Left[T]::Out and Right[T]::Out");
        assert_eq!(
            shown(&format!("{of_param} and {of_param}")),
            "T::Item and T::Item"
        );
    }

    #[test]
    fn the_parts_of_an_associated_type_are_found() {
        let name = name_of("Convert", "Out");
        let ty = format!("{name}[T, Vec[Int, Int]]");
        assert_eq!(
            parts_of(&ty),
            Some((
                "Convert",
                "Out",
                vec!["T".to_string(), "Vec[Int, Int]".to_string()]
            ))
        );
        assert!(is_projection(&ty) && !is_projection(&format!("Vec[{ty}]")));
        assert_eq!(parts_of("Vec[Int]"), None);
    }

    #[test]
    fn a_function_type_keeps_its_effects() {
        let print = "Fn[Int, effects[Int, ~T, ~io]]";
        let item = |arg: &str| format!("{}[{arg}]", name_of("Source", "Item"));
        let ty = format!("Fn[Int, effects[{}, ~T, ~io]]", item("T"));
        let names = BTreeMap::from([("T".to_string(), print.to_string())]);
        let named = with_names(&ty, &names);
        let of_print = format!("Fn[Int, effects[{}, ~T, ~io]]", item(print));
        assert_eq!(
            named, of_print,
            "an effect is no type, also with the name of one"
        );
        assert_eq!(
            shown(&named),
            format!("Fn[Int, effects[{print}::Item, ~T, ~io]]")
        );

        let mut projections = Projections::default();
        let of_impl = TypeOfImpl {
            head: vec!["Printer".to_string()],
            params: BTreeSet::new(),
            ty: print.to_string(),
            item: 0,
            gives_way_to: Vec::new(),
        };
        projections.declare("Printer");
        projections.insert("Source", "Item", of_impl);
        let ty = format!("Fn[{}, effects[{}, ~io]]", item("Printer"), item("Printer"));
        assert_eq!(
            projections.resolved(&ty),
            Some(format!("Fn[{print}, effects[{print}, ~io]]"))
        );
        projections.erase_effects();
        assert_eq!(
            projections.resolved(&item("Printer")),
            Some("Fn[Int, Int]".to_string())
        );
    }
}
