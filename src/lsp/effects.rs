//! Completion between the braces of `effects { .. }` and `capabilities { .. }`.

use super::*;
use crate::driver::{run_frontend_with_sources, FrontendOptions};
use crate::effect_docs::effects_at;
use crate::effects::{KNOWN_CAPABILITIES, KNOWN_EFFECTS};
use crate::package_loader::resolve_entry_path;

/// The names of the language that fit at `offset`, when it is in one of the two
/// clauses, and the effect variables of the function.
pub(super) fn known_names_at(
    source: &str,
    offset: usize,
) -> Option<(&'static [&'static str], Vec<&str>)> {
    let before = source.get(..offset)?;
    let (head, names) = before.rsplit_once('{')?;
    let is_name = |c: char| c.is_ascii_alphanumeric() || c.is_whitespace() || "_.,".contains(c);
    if !names.chars().all(is_name) {
        return None;
    }
    let head = head.trim_end();
    let word = head.rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    match word.into_iter().next()? {
        "effects" => Some((KNOWN_EFFECTS, variables_in(before))),
        "capabilities" => Some((KNOWN_CAPABILITIES, Vec::new())),
        _ => None,
    }
}

/// The effect variables of the last function that `text` declares. The function is not
/// complete while someone writes it, so the parser cannot say it.
fn variables_in(text: &str) -> Vec<&str> {
    let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let starts = text.match_indices("fn").map(|(at, _)| at);
    let is_word = |at: &usize| {
        !text[..*at].ends_with(is_name) && text[at + 2..].starts_with(char::is_whitespace)
    };
    let Some(start) = starts.filter(is_word).last() else {
        return Vec::new();
    };
    let after_name = text[start + 2..].trim_start().trim_start_matches(is_name);
    let Some(list) = after_name.trim_start().strip_prefix('[') else {
        return Vec::new();
    };
    let words = list.split(['(', '{']).next().unwrap_or_default();
    let words: Vec<&str> = (words.split(|c| !is_name(c)))
        .filter(|word| !word.is_empty())
        .collect();
    let pairs = words.windows(2).filter(|pair| pair[0] == "effect");
    pairs.map(|pair| pair[1]).collect()
}

pub(super) fn variable_items(variables: &[&str]) -> Vec<Value> {
    let items = variables.iter().map(|name| {
        json!({
            "label": name,
            "kind": completion_kind("effect"),
            "detail": "effect variable of the function",
            "sortText": format!("0-{name}")
        })
    });
    items.collect()
}

/// What the effect variable that `text` declares at `at` stands for.
pub(super) fn variable_markdown(text: &str, file: &Path, at: Span) -> Option<String> {
    let (program, _) = parser::parse(text, &file.to_string_lossy());
    let program = program?;
    let functions = program.items.iter().flat_map(ast::Item::functions);
    let mut declared = functions.flat_map(|func| {
        let variables = func.effect_variables.iter();
        variables.map(move |variable| (func, variable))
    });
    let (func, variable) = declared.find(|(_, it)| it.span.start == at.start)?;
    let name = &variable.name;
    let params = func.params.iter().filter(|it| has_effect(&it.ty, name));
    let params: Vec<_> = params.map(|it| format!("`{}`", it.name)).collect();
    let of = match params.is_empty() {
        true => String::new(),
        false => format!(" of {}", params.join(" and ")),
    };
    Some(format!(
        "```aic\neffect {name}\n```\n\nThe effects{of} in a call of `{}`. Each call has its own.",
        func.name
    ))
}

/// Whether the clause of a function type in `ty` has the effect.
fn has_effect(ty: &ast::TypeExpr, name: &str) -> bool {
    match &ty.kind {
        ast::TypeKind::Named { args, .. } => args.iter().any(|arg| has_effect(arg, name)),
        ast::TypeKind::WithEffects { result, effects } => {
            effects.iter().any(|it| it.name == name) || has_effect(result, name)
        }
        ast::TypeKind::DynTrait { .. } | ast::TypeKind::Unit | ast::TypeKind::Hole => false,
    }
}

/// The effects of the language and the ones that the project declares.
pub(super) fn completion_items(
    known: &[&str],
    declarations: &BTreeMap<String, Vec<SymbolDecl>>,
    imports: &CompletionImportContext,
) -> Vec<Value> {
    let language = known.iter().map(|name| {
        json!({
            "label": name,
            "kind": completion_kind("effect"),
            "detail": "effect of the language",
            "sortText": format!("2-{name}")
        })
    });
    let declared = declarations.values().flatten();
    let declared = declared.filter(|decl| decl.kind == "effect");
    let declared =
        declared.map(|decl| completion_item(&decl.name, std::slice::from_ref(decl), imports));
    declared.chain(language).collect()
}

/// What the declared effects of a function mean. `active` is the file with the
/// cursor, whose program has the function.
pub(super) fn markdown(active: &Path, decl: &SymbolDecl, open: &Sources) -> String {
    let clauses = decl.signature.rsplit(')').next().unwrap_or_default();
    let clauses = clauses.split_once('{').map_or("", |(_, clauses)| clauses);
    let names = clauses.split(|c: char| c.is_whitespace() || "{},".contains(c));
    let is_of_language =
        |name: &str| name.is_empty() || name == "capabilities" || KNOWN_EFFECTS.contains(&name);
    if names.into_iter().all(is_of_language) {
        return String::new();
    }
    let front = resolve_entry_path(active)
        .and_then(|entry| run_frontend_with_sources(&entry, FrontendOptions::default(), open));
    let found = front
        .ok()
        .and_then(|front| effects_at(&front, open, &decl.file, decl.span.start));
    let lines = found.into_iter().flatten().map(|effect| {
        let text = effect.summary.unwrap_or_else(|| match &effect.module {
            Some(module) => format!("declared in `{module}`"),
            None => "declared in this file".to_string(),
        });
        format!("\n- `{}`: {text}", effect.shown)
    });
    let lines: String = lines.collect();
    match lines.is_empty() {
        true => lines,
        false => format!("\n\n**Effects:**\n{lines}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_effects_belong_between_the_braces_of_a_clause() {
        let at = |text: &str| known_names_at(text, text.len()).map(|(known, _)| known);
        assert_eq!(at("fn f() -> Int effects { "), Some(KNOWN_EFFECTS));
        assert_eq!(at("fn f() -> Int effects { io, stor"), Some(KNOWN_EFFECTS));
        assert_eq!(at("fn f(g: Fn(Int) -> Int effects { "), Some(KNOWN_EFFECTS));
        assert_eq!(
            at("fn f() -> Int effects { io } capabilities {\n    app.db"),
            Some(KNOWN_CAPABILITIES)
        );
        assert_eq!(at("fn f() -> Int effects { io }"), None);
        assert_eq!(at("fn f() -> Int { side_effects"), None);
        assert_eq!(at("fn f() -> Int effects { io } { let x = "), None);
        assert_eq!(at("struct Effects { "), None);
    }

    #[test]
    fn effect_variables_fit_in_the_clauses_of_their_function() {
        fn at(text: &str) -> Option<Vec<&str>> {
            known_names_at(text, text.len()).map(|(_, variables)| variables)
        }
        let head = "fn a[effect X]() -> Int { 1 } fn b[T: Show, effect E, effect F](g: Fn(T) -> Int effects { ";
        assert_eq!(at(head), Some(vec!["E", "F"]));
        assert_eq!(
            at(&format!("{head}E }}) -> Int effects {{ ")),
            Some(vec!["E", "F"])
        );
        assert_eq!(
            at("fn a[effect X]() -> Int { 1 } fn c() -> Int effects { "),
            Some(vec![])
        );
        assert_eq!(at("fn a[effect X]() -> Int capabilities { "), Some(vec![]));
    }

    #[test]
    fn an_effect_variable_says_which_parameters_have_it() {
        let text = "fn apply[T, effect E](f: Fn(T) -> Int effects { E }, x: T) -> Int effects { E } { f(x) }";
        let start = text.find("E]").expect("the variable");
        let about = variable_markdown(text, Path::new("a.aic"), Span::new(start, start + 1));
        assert_eq!(
            about.as_deref(),
            Some("```aic\neffect E\n```\n\nThe effects of `f` in a call of `apply`. Each call has its own.")
        );
        assert_eq!(
            variable_markdown(text, Path::new("a.aic"), Span::new(0, 1)),
            None
        );
    }
}
