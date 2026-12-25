//! The effects in a function type, in the text form that the IR has for types.
//!
//! `Fn(Int) -> Int` is `Fn[Int, Int]`. The effects of a function type are around
//! its result: `Fn(Int) -> Int effects { fs, io }` is
//! `Fn[Int, effects[Int, ~fs, ~io]]`. `effects` is a word of the language, so no type
//! of a program has this name, and the `~` keeps an effect `db` apart from a type
//! `db`. In a checked program the names are sorted, each stands there once, and the
//! word is left out when there are none.
//!
//! The type check needs the effects, and nothing after it does: [`erase`] takes them
//! out, so two functions that differ only in them are one type for the ownership
//! pass and for the code generation.

use std::borrow::Cow;
use std::collections::BTreeSet;

use crate::type_names::{generated_name, is_generated};

const WORD: &str = "effects";
const OPEN: &str = "effects[";

/// Before the name of an effect.
pub(crate) const EFFECT_MARK: char = '~';

/// Stands in the effects of a function type that are not known yet, as in any type.
pub(crate) const HOLE: &str = "<?>";

/// The name that the effect variable `name` of the function `function` has in a
/// loaded program. [`crate::type_names::shown`] turns it back.
pub(crate) fn variable(name: &str, function: u32) -> String {
    generated_name(name, function)
}

/// Whether `effect` is an effect variable of a loaded program.
pub(crate) fn is_variable(effect: &str) -> bool {
    is_generated(effect)
}

/// Whether a function type in `ty` has effects.
pub(crate) fn has_effects(ty: &str) -> bool {
    find_open(ty).is_some()
}

/// The result of a function type that has `effects`, in the given order.
pub(crate) fn result_with<'e>(
    result: &str,
    effects: impl IntoIterator<Item = &'e String>,
) -> String {
    let mut text = format!("{OPEN}{result}");
    let mut is_pure = true;
    for effect in effects {
        is_pure = false;
        text.push_str(", ");
        text.push(EFFECT_MARK);
        text.push_str(effect);
    }
    match is_pure {
        true => result.to_string(),
        false => text + "]",
    }
}

/// The parts of the last argument of a `Fn` type: the result, and the effects in
/// their order.
pub(crate) fn split_result(last: &str) -> (&str, Vec<&str>) {
    let Some(inner) = last.strip_prefix(OPEN).and_then(|it| it.strip_suffix(']')) else {
        return (last, Vec::new());
    };
    let mut parts = split_top_level(inner);
    let result = parts.next().unwrap_or_default();
    let effects = parts.map(|it| it.strip_prefix(EFFECT_MARK).unwrap_or(it));
    (result, effects.collect())
}

/// `ty` without the effects of function types.
pub(crate) fn erase(ty: &str) -> Cow<'_, str> {
    map_results(ty, |result, _| result.to_string())
}

/// [`erase`] for a text that nobody else needs.
pub(crate) fn erase_string(ty: String) -> String {
    match erase(&ty) {
        Cow::Owned(new) => new,
        Cow::Borrowed(_) => ty,
    }
}

/// `ty` with other effects in each function type of it: `change` gets the effects
/// and says which ones to write.
pub(crate) fn map_effects(
    ty: &str,
    mut change: impl FnMut(BTreeSet<String>) -> BTreeSet<String>,
) -> Cow<'_, str> {
    map_results(ty, |result, effects| {
        let effects = effects.iter().map(|it| it.to_string()).collect();
        result_with(result, &change(effects))
    })
}

/// `text`, a message, with each function type as the source writes it:
/// `Fn(Int) -> Int` and not `Fn[Int, Int]`. One with a path after it is in parentheses:
/// `(Fn(Int) -> Int)::Item`.
pub(crate) fn in_source_form(text: String) -> String {
    const FUNCTION: &str = "Fn[";
    if !text.contains(FUNCTION) {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for (start, _) in text.match_indices(FUNCTION) {
        if start < done || !is_word_start(&text, start) {
            continue;
        }
        let open = start + FUNCTION.len() - 1;
        let end = open + matching_bracket(&text[open..]) + 1;
        if !text[..end].ends_with(']') {
            continue;
        }
        out.push_str(&text[done..start]);
        let ty = crate::formatter::format_type_repr(&text[start..end]);
        match text[end..].starts_with("::") {
            true => out.push_str(&format!("({ty})")),
            false => out.push_str(&ty),
        }
        done = end;
    }
    out.push_str(&text[done..]);
    out
}

/// [`in_source_form`] for the type that a function returns. A function type with a
/// clause of its own is in parentheses there.
pub(crate) fn result_in_source_form(text: String) -> String {
    let text = in_source_form(text);
    match text.starts_with("Fn(") && text.ends_with('}') {
        true => format!("({text})"),
        false => text,
    }
}

/// Replaces each `effects[..]` in `ty`, the inner ones first.
fn map_results(ty: &str, mut render: impl FnMut(&str, &[&str]) -> String) -> Cow<'_, str> {
    let Some(_) = find_open(ty) else {
        return Cow::Borrowed(ty);
    };
    let mut text = ty.to_string();
    let mut end = text.len();
    // From the last one to the first, so that the text inside is done already.
    while let Some(start) = rfind_open(&text[..end]) {
        let close = start + WORD.len() + matching_bracket(&text[start + WORD.len()..]);
        let (result, effects) = split_result(&text[start..=close]);
        let new = render(result, &effects);
        text.replace_range(start..=close, &new);
        end = start;
    }
    Cow::Owned(text)
}

fn is_word_start(text: &str, start: usize) -> bool {
    let before = text[..start].chars().next_back();
    !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.')
}

fn find_open(text: &str) -> Option<usize> {
    let mut found = text.match_indices(OPEN).map(|(start, _)| start);
    found.find(|start| is_word_start(text, *start))
}

fn rfind_open(text: &str) -> Option<usize> {
    let mut found = text.rmatch_indices(OPEN).map(|(start, _)| start);
    found.find(|start| is_word_start(text, *start))
}

/// Where the bracket that `text` starts with is closed.
fn matching_bracket(text: &str) -> usize {
    let mut depth = 0;
    for (index, c) in text.char_indices() {
        match c {
            '[' => depth += 1,
            ']' if depth == 1 => return index,
            ']' => depth -= 1,
            _ => {}
        }
    }
    text.len() - 1
}

fn split_top_level(text: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0;
    text.split(move |c| {
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            _ => {}
        }
        c == ',' && depth == 0
    })
    .map(str::trim)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|it| it.to_string()).collect()
    }

    #[test]
    fn the_effects_stand_around_the_result() {
        let result = result_with("Vec[Int]", &set(&["io", "fs"]));
        assert_eq!(result, "effects[Vec[Int], ~fs, ~io]");
        assert_eq!(split_result(&result), ("Vec[Int]", vec!["fs", "io"]));
        assert_eq!(result_with("Int", &set(&[])), "Int");
        assert_eq!(split_result("Map[Int, Bool]"), ("Map[Int, Bool]", vec![]));
        assert_eq!(
            split_result("side_effects[Int]"),
            ("side_effects[Int]", vec![])
        );
    }

    #[test]
    fn no_effects_are_left_after_erasing() {
        for (ty, expected) in [
            ("Vec[Int]", "Vec[Int]"),
            ("Fn[Int, effects[Int, ~io]]", "Fn[Int, Int]"),
            (
                "Vec[Fn[Fn[effects[(), ~net]], effects[Fn[Int, effects[Bool, ~db, ~io]], ~fs]]]",
                "Vec[Fn[Fn[()], Fn[Int, Bool]]]",
            ),
            ("side_effects[Int, effects]", "side_effects[Int, effects]"),
            (
                "Two[Fn[effects[Int, ~io]], Fn[effects[Map[Int, Int], ~io]]]",
                "Two[Fn[Int], Fn[Map[Int, Int]]]",
            ),
        ] {
            assert_eq!(erase(ty), expected, "{ty}");
            assert_eq!(has_effects(ty), ty != expected, "{ty}");
        }
    }

    #[test]
    fn a_change_reaches_every_function_type() {
        let variable = variable("E", 7);
        assert!(is_variable(&variable) && !is_variable("io"));
        let ty = format!("Fn[Fn[effects[Int, ~{variable}]], effects[Int, ~{variable}, ~io]]");
        let filled = map_effects(&ty, |effects| {
            let without: BTreeSet<_> = effects.into_iter().filter(|it| !is_variable(it)).collect();
            without.into_iter().chain(["fs".to_string()]).collect()
        });
        assert_eq!(filled, "Fn[Fn[effects[Int, ~fs]], effects[Int, ~fs, ~io]]");
        let pure = map_effects(&ty, |_| BTreeSet::new());
        assert_eq!(pure, "Fn[Fn[Int], Int]");
    }
}
