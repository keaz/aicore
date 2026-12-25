//! Completion between the braces of `effects { .. }` and `capabilities { .. }`.

use super::*;
use crate::driver::{run_frontend_with_sources, FrontendOptions};
use crate::effect_docs::effects_at;
use crate::effects::{KNOWN_CAPABILITIES, KNOWN_EFFECTS};
use crate::package_loader::resolve_entry_path;

/// The names of the language that fit at `offset`, when it is in one of the two
/// clauses.
pub(super) fn known_names_at(source: &str, offset: usize) -> Option<&'static [&'static str]> {
    let before = source.get(..offset)?;
    let (head, names) = before.rsplit_once('{')?;
    let is_name = |c: char| c.is_ascii_alphanumeric() || c.is_whitespace() || "_.,".contains(c);
    if !names.chars().all(is_name) {
        return None;
    }
    let head = head.trim_end();
    let word = head.rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    match word.into_iter().next()? {
        "effects" => Some(KNOWN_EFFECTS),
        "capabilities" => Some(KNOWN_CAPABILITIES),
        _ => None,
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
        let at = |text: &str| known_names_at(text, text.len());
        assert_eq!(at("fn f() -> Int effects { "), Some(KNOWN_EFFECTS));
        assert_eq!(at("fn f() -> Int effects { io, stor"), Some(KNOWN_EFFECTS));
        assert_eq!(
            at("fn f() -> Int effects { io } capabilities {\n    app.db"),
            Some(KNOWN_CAPABILITIES)
        );
        assert_eq!(at("fn f() -> Int effects { io }"), None);
        assert_eq!(at("fn f() -> Int { side_effects"), None);
        assert_eq!(at("fn f() -> Int effects { io } { let x = "), None);
        assert_eq!(at("struct Effects { "), None);
    }
}
