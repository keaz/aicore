//! What the change does to those who use the code: contracts, effects, signatures, callers
//! and `match` expressions.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::pairs::{is_same_content, Pairs};
use super::programs::{place_of, Match, Programs};
use super::version::{conjuncts, tokens, Function, Version};
use super::{Check, Found, Item};
use crate::semantic_diff::SemanticChange;

struct Review<'v> {
    old: &'v Version,
    new: &'v Version,
    pairs: &'v Pairs,
    programs: &'v Programs,
}

/// Where a change is.
struct Place {
    /// The file in the candidate. In the base for something that is gone.
    file: String,
    line: usize,
    name: String,
}

/// The changed functions that their callers feel, by their place.
#[derive(Default)]
struct Changed {
    signatures: BTreeMap<(String, usize), Place>,
    requires: BTreeMap<(String, usize), Place>,
}

pub(super) fn check(
    old: &Version,
    new: &Version,
    pairs: &Pairs,
    programs: &Programs,
    found: &mut Found,
) {
    let review = Review {
        old,
        new,
        pairs,
        programs,
    };
    review.modules(found);
    let places = programs.new_project.places();
    let old_places = programs.old_project.places();
    let mut changed = Changed::default();
    for change in &programs.changes {
        let key = (change.module.clone(), change.function.clone());
        let at = places.get(&key).map(|(file, at)| (new.short(file), *at));
        let old_at = old_places.get(&key);
        let old_at = old_at.map(|(file, at)| (old.short(file), *at));
        review.change(change, at, old_at, &mut changed, found);
    }
    review.errors(&changed, found);
    review.callers(&changed, found);
    review.variants(found);
    review.functions_without_test(found);
}

impl Review<'_> {
    /// Modules with another name, and those that are gone.
    fn modules(&self, found: &mut Found) {
        let names = self.new.sources.iter();
        let names = names.map(|(path, source)| source.name(path));
        let names: BTreeSet<_> = names.collect();
        for (path, source) in &self.old.sources {
            let name = source.name(path);
            if source.module.is_none() || names.contains(&name) || source.is_fixture {
                continue;
            }
            let new_path = self.pairs.new_path(path);
            if new_path.is_some_and(|path| self.has_syntax_error(path)) {
                continue;
            }
            let functions = source.program.iter().flat_map(|it| &it.items);
            let is_public = functions.filter(|it| is_public(it)).count() > 0;
            let new_name = new_path.map(|path| self.new.module(path));
            if is_public {
                let message = match &new_name {
                    Some(new) => format!(
                        "the module `{name}` is now `{new}`; its users import it by its name"
                    ),
                    None => format!("the module `{name}` with public parts is gone"),
                };
                let item = Item::new(Check::PublicApi, "module_removed", message)
                    .of(&name, "")
                    .at(path, 0)
                    .values(Some(name.clone().into()), new_name.clone().map(Value::from));
                found.review(item);
            }
            if let (Some(new_path), Some(new_name)) = (new_path, new_name) {
                let is_same = is_same_content(source, &self.new.sources[new_path]);
                let message = match is_same {
                    true => "the module has another name and the same content",
                    false => "the module has another name; the review compares the two files",
                };
                let item = Item::new(Check::PublicApi, "module_moved", message)
                    .of(&new_name, "")
                    .at(new_path, 0)
                    .values(Some(name.into()), Some(new_name.clone().into()));
                found.note(item);
            }
        }
    }

    /// Turns one change into a finding or a note, or into nothing.
    fn change(
        &self,
        change: &SemanticChange,
        at: Option<(String, usize)>,
        old_at: Option<(String, usize)>,
        changed: &mut Changed,
        found: &mut Found,
    ) {
        let is_gone = at.is_none() && old_at.is_some();
        // Its error is a finding, and nobody knows what the file declares.
        let old_file = old_at.as_ref().map(|(file, _)| file.as_str());
        let new_path = old_file.and_then(|file| self.pairs.new_path(file));
        if new_path.is_some_and(|path| self.has_syntax_error(path)) {
            return;
        }
        let (file, line) = match (&at, &old_at) {
            (Some((file, at)), _) => (file.clone(), self.new.line_at(file, *at)),
            (None, Some((file, at))) => (file.clone(), self.old.line_at(file, *at)),
            (None, None) => (self.file_of(&change.module), 0),
        };
        let source = match is_gone {
            true => self.old.sources.get(&file),
            false => self.new.sources.get(&file),
        };
        if source.is_some_and(|it| it.is_fixture) {
            return;
        }
        let name = match change.function.as_str() {
            "" => change.item.clone().or(change.effect.clone()),
            name => Some(name.to_string()),
        };
        let name = name.unwrap_or_default();
        let module = source.map_or_else(|| change.module.clone(), |it| it.name(&file));
        let place = || Place {
            file: file.clone(),
            line,
            name: name.clone(),
        };
        let item = |check, reason, message: String| {
            Item::new(check, reason, message)
                .of(&module, &name)
                .at(&file, line)
                .values(change.old.clone(), change.new.clone())
        };
        let added = names_in(change, "added");
        let removed = names_in(change, "removed");
        let is_public = match is_gone {
            true => self.programs.old_project.has_public(change),
            false => self.programs.new_project.has_public(change),
        };
        let was_public = is_public || self.programs.old_project.has_public(change);
        let clause = |old: &'static str| (old, format!("of `{name}`"));
        match change.kind.as_str() {
            "effects_changed" if !added.is_empty() => {
                let message = format!("`{name}` has new effects: {}", added.join(", "));
                found.proved(item(Check::Authority, "effect_added", message));
            }
            "capabilities_changed" if !added.is_empty() => {
                let message = format!("`{name}` has new capabilities: {}", added.join(", "));
                found.proved(item(Check::Authority, "capability_added", message));
            }
            "effects_changed" | "capabilities_changed" => {}
            "cost_contracts_changed" if !removed.is_empty() => {
                let message = format!("`{name}` does not promise {} any more", removed.join(", "));
                found.proved(item(Check::Contracts, "promise_removed", message));
            }
            "cost_contracts_changed" => {}
            "requires_changed" | "ensures_changed" => {
                let is_requires = change.kind == "requires_changed";
                let clauses = |version: &Version, at: &Option<(String, usize)>| {
                    let (file, at) = at.clone()?;
                    let function = version.function_at(&file, at)?;
                    Some(match is_requires {
                        true => function.requires.clone(),
                        false => function.ensures.clone(),
                    })
                };
                let before = clauses(self.old, &old_at).unwrap_or_default();
                let after = clauses(self.new, &at).unwrap_or_default();
                let effect = compare_clauses(&before, &after);
                let (what, of) = clause(if is_requires { "requires" } else { "ensures" });
                match (is_requires, effect) {
                    (false, Effect::Weaker) => {
                        let message = format!("`{what}` {of} promises less");
                        found.proved(item(Check::Contracts, "ensures_weaker", message));
                    }
                    (false, Effect::Stronger) => {
                        let message = format!("`{what}` {of} promises more");
                        found.note(item(Check::Contracts, "ensures_stronger", message));
                    }
                    (false, Effect::Other) => {
                        let message = format!("`{what}` {of} is another condition");
                        found.review(item(Check::Contracts, "ensures_changed", message));
                    }
                    (true, Effect::Stronger) => {
                        let message = format!("`{what}` {of} accepts fewer calls");
                        found.proved(item(Check::Contracts, "requires_stronger", message));
                    }
                    (true, Effect::Weaker) => {
                        let message = format!("`{what}` {of} accepts more calls");
                        found.review(item(Check::Contracts, "requires_weaker", message));
                    }
                    (true, Effect::Other) => {
                        let message = format!("`{what}` {of} is another condition");
                        found.review(item(Check::Contracts, "requires_changed", message));
                    }
                }
                if let Some(at) = at.filter(|_| is_requires && effect != Effect::Weaker) {
                    changed.requires.insert(at, place());
                }
            }
            "invariant_changed" => {
                let detail = change.detail.as_ref();
                let class = detail.and_then(|it| it["classification"].as_str());
                // The comparison of the values knows no fields, so the parts of the
                // condition can say more.
                let clauses = || {
                    let new_file = self.file_of(&change.module);
                    let old_file = self.pairs.old_path(&new_file)?;
                    let old = invariant_of(self.old, old_file, &name)?;
                    Some(compare_clauses(
                        &old,
                        &invariant_of(self.new, &new_file, &name)?,
                    ))
                };
                let class = match (class, clauses()) {
                    (Some("condition_changed"), Some(Effect::Weaker)) => Some("allows_more"),
                    (Some("condition_changed"), Some(Effect::Stronger)) => Some("allows_less"),
                    _ => class,
                };
                match class {
                    Some("same_values") => {}
                    Some("allows_more") => {
                        let message = format!("the condition of `{name}` allows more values");
                        found.proved(item(Check::Contracts, "invariant_weaker", message));
                    }
                    Some("allows_less") => {
                        let message = format!("the condition of `{name}` allows fewer values");
                        found.review(item(Check::Contracts, "invariant_stronger", message));
                    }
                    _ => {
                        let message = format!("the condition of `{name}` is another one");
                        found.review(item(Check::Contracts, "invariant_changed", message));
                    }
                }
            }
            "params_changed" | "generics_changed" | "return_changed" | "parameter_mode_changed"
                if change.breaking && !change.function.is_empty() =>
            {
                if !was_public {
                    return;
                }
                let part = match change.kind.as_str() {
                    "params_changed" => "other parameters",
                    "generics_changed" => "other type parameters",
                    "return_changed" => "another result type",
                    _ => "another use of its parameters",
                };
                let message = format!("the public function `{name}` has {part}");
                found.review(item(Check::PublicApi, "signature_changed", message));
                if let Some(at) = at {
                    changed.signatures.insert(at, place());
                }
            }
            "variant_added" => {
                let message = format!("the variant `{name}` is new");
                found.note(item(Check::Variants, "variant_added", message));
            }
            "share_added" => {
                let message = format!("a value gets a second owner in `{name}`");
                found.note(item(Check::PublicApi, "share_added", message));
            }
            _ if change.breaking && was_public => {
                // The finding about the module says it already.
                if change.module.ends_with(" (gone)") {
                    return;
                }
                let kind = change.kind.replace('_', " ");
                let message = format!("the public `{name}` breaks its users: {kind}");
                found.review(item(Check::PublicApi, "public_change", message));
            }
            _ => {}
        }
    }

    fn has_syntax_error(&self, path: &str) -> bool {
        self.new.sources[path].program.is_none()
    }

    /// The file of a module. Several can have it, and then nothing says which one is meant.
    fn file_of(&self, label: &str) -> String {
        let mut files = self.new.sources.keys();
        let file = files.find(|path| self.pairs.label(self.new, path) == label);
        file.cloned().unwrap_or_default()
    }

    /// Whether the change left the function alone.
    fn is_unchanged(&self, file: &str, function: &Function) -> bool {
        let before = self.pairs.before(self.old, file, function);
        before.is_some_and(|it| it.tokens == function.tokens)
    }

    /// The errors of the candidate. One in a function that did not change, and that uses a
    /// function with another signature or another `requires`, is an error of that change.
    fn errors(&self, changed: &Changed, found: &mut Found) {
        for error in &self.programs.errors {
            let (file, at) = place_of(self.new, error);
            let function = self.new.function_at(&file, at);
            let caller = function.filter(|it| self.is_unchanged(&file, it));
            let uses = |places: &BTreeMap<(String, usize), Place>| {
                let tokens = format!(" {}", caller?.tokens);
                let names = places.values().map(|it| &it.name);
                let mut names = names.filter(|name| {
                    let name = name.rsplit("::").next().unwrap_or(name);
                    tokens.contains(&format!(" {name} "))
                });
                names.next().cloned()
            };
            let message = self.new.without_folder(&error.message);
            let message = format!("{}: {message}", error.code);
            let is_about_contract = error.code.starts_with("E4");
            let (check, reason, message) =
                match (uses(&changed.requires), uses(&changed.signatures)) {
                    (Some(name), _) if is_about_contract => (
                        Check::Callers,
                        "caller_breaks_requires",
                        format!("this caller breaks the new `requires` of `{name}`: {message}"),
                    ),
                    (_, Some(name)) if !is_about_contract => (
                        Check::Callers,
                        "caller_of_changed_signature",
                        format!(
                            "this caller does not fit the new signature of `{name}`: {message}"
                        ),
                    ),
                    _ => (Check::Compile, "error", message),
                };
            let item = Item::new(check, reason, message)
                .of(
                    self.new.module(&file),
                    function.map_or("", |it| it.name.as_str()),
                )
                .at(&file, self.new.line_at(&file, at));
            found.proved(item);
        }
    }

    /// The callers of functions with another signature that the change left alone. They
    /// compile, and they can mean something else.
    fn callers(&self, changed: &Changed, found: &mut Found) {
        let graph = &self.programs.graph;
        for (at, callee) in &changed.signatures {
            let functions = graph.functions().iter();
            let names = functions.filter(|(_, node)| {
                let place = node.at.as_ref();
                place.is_some_and(|(file, start)| self.new.short(file) == at.0 && *start == at.1)
            });
            for (name, _) in names {
                for caller in graph.direct_callers(name) {
                    let Some((file, function)) = self.function_of_node(&caller) else {
                        continue;
                    };
                    if !self.is_unchanged(&file, function) {
                        continue;
                    }
                    let message = format!(
                        "`{}` calls `{}`, which has another signature now, and did not change",
                        function.name, callee.name
                    );
                    let item = Item::new(Check::Callers, "caller_of_changed_signature", message)
                        .of(self.new.module(&file), &function.name)
                        .at(&file, self.new.line_at(&file, function.start))
                        .values(
                            None,
                            Some(format!("{}:{}", callee.file, callee.line).into()),
                        );
                    found.review(item);
                }
            }
        }
    }

    fn function_of_node(&self, name: &str) -> Option<(String, &Function)> {
        let (file, start) = self.programs.graph.functions().get(name)?.at.as_ref()?;
        let file = self.new.short(file);
        let function = self.new.function_at(&file, *start)?;
        Some((file, function))
    }

    /// New variants that a `_` takes.
    fn variants(&self, found: &mut Found) {
        let added = self.programs.changes.iter();
        let added = added.filter(|it| it.kind == "variant_added");
        for change in added {
            let item = change.item.clone().unwrap_or_default();
            let Some((owner, variant)) = item.split_once("::") else {
                continue;
            };
            let siblings = self.variants_of(&change.module, owner);
            for place in &self.programs.matches {
                let short = |name: &str| name.rsplit("::").next().unwrap_or(name).to_string();
                let is_named = |name: &str| place.names.iter().any(|it| short(it) == name);
                let names_owner = place.names.iter().any(|it| {
                    let of = it.rsplit_once("::").map(|(of, _)| of);
                    of.is_some_and(|of| of.rsplit(['.', ':']).next() == Some(owner))
                });
                let has_owner = names_owner || has_word(&place.ty, owner);
                let names_sibling = siblings.iter().any(|it| it != variant && is_named(it));
                if is_named(variant) || !names_sibling || !has_owner {
                    continue;
                }
                self.report_variant(&item, place, found);
            }
        }
    }

    fn report_variant(&self, variant: &str, place: &Match, found: &mut Found) {
        let source = &self.new.sources[&place.file];
        let function = self.new.function_at(&place.file, place.start);
        let line = self.new.line_at(&place.file, place.rest);
        let mut texts = self.old.sources.values();
        let is_unchanged = texts.any(|it| tokens(&it.text).contains(&place.tokens));
        let text = source.text[place.rest..].lines().next().unwrap_or_default();
        let message = match is_unchanged {
            true => format!(
                "this `match` did not change, and it takes the new `{variant}` with its last arm"
            ),
            false => format!("the new `{variant}` is in the last arm of this `match`"),
        };
        let item = Item::new(Check::Variants, "variant_in_rest", message)
            .of(
                self.new.module(&place.file),
                function.map_or("", |it| it.name.as_str()),
            )
            .at(&place.file, line)
            .values(None, Some(text.trim().into()));
        match is_unchanged {
            true => {
                found.review(item);
            }
            false => found.note(item),
        }
    }

    fn variants_of(&self, label: &str, owner: &str) -> BTreeSet<String> {
        let source = self.new.sources.get(&self.file_of(label));
        let items = source.and_then(|it| it.program.as_ref());
        let items = items.iter().flat_map(|it| &it.items);
        let variants = items.filter_map(|item| match item {
            crate::ast::Item::Enum(def) if def.name == owner => Some(&def.variants),
            _ => None,
        });
        variants.flatten().map(|it| it.name.clone()).collect()
    }

    /// Changed functions that no test calls, also not through other functions.
    fn functions_without_test(&self, found: &mut Found) {
        let graph = &self.programs.graph;
        for (name, node) in graph.functions() {
            let Some((file, function)) = self.function_of_node(name) else {
                continue;
            };
            let source = &self.new.sources[&file];
            let is_test = node.is_test || function.test.is_some() || source.is_fixture;
            let short = function.name.rsplit("::").next().unwrap_or_default();
            if is_test || function.is_extern || short == "main" {
                continue;
            }
            if self.is_unchanged(&file, function) {
                continue;
            }
            let affected = graph.affected_by(name);
            if affected.iter().any(|it| graph.functions()[it].is_test) {
                continue;
            }
            let message = format!("no test calls `{}`, which changed", function.name);
            let item = Item::new(Check::Callers, "no_test", message)
                .of(self.new.module(&file), &function.name)
                .at(&file, self.new.line_at(&file, function.start));
            found.note(item);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Effect {
    /// The parts of the old condition, without some of them.
    Weaker,
    /// All parts of the old condition, and more.
    Stronger,
    Other,
}

/// What another condition means, as far as its text shows it.
fn compare_clauses(before: &BTreeSet<String>, after: &BTreeSet<String>) -> Effect {
    let without_true = |parts: &BTreeSet<String>| {
        let parts = parts.iter().filter(|it| *it != "true");
        parts.cloned().collect::<BTreeSet<_>>()
    };
    let (before, after) = (without_true(before), without_true(after));
    match () {
        () if after.is_subset(&before) => Effect::Weaker,
        () if before.is_subset(&after) => Effect::Stronger,
        () => Effect::Other,
    }
}

/// The parts of the condition of a struct.
fn invariant_of(version: &Version, path: &str, name: &str) -> Option<BTreeSet<String>> {
    let items = &version.sources.get(path)?.program.as_ref()?.items;
    items.iter().find_map(|item| match item {
        crate::ast::Item::Struct(def) if def.name == name => {
            Some(conjuncts(def.invariant.as_ref()))
        }
        _ => None,
    })
}

fn names_in(change: &SemanticChange, part: &str) -> Vec<String> {
    let names = change.detail.as_ref().map(|it| it[part].clone());
    let names = names.unwrap_or(json!([]));
    let names = names.as_array().into_iter().flatten();
    names
        .filter_map(|it| Some(format!("`{}`", it.as_str()?)))
        .collect()
}

/// Whether `text` has `word` as a whole name.
fn has_word(text: &str, word: &str) -> bool {
    let mut words = text.split(|it: char| !it.is_alphanumeric() && it != '_');
    words.any(|it| it == word)
}

fn is_public(item: &crate::ast::Item) -> bool {
    use crate::ast::{Item, Visibility};
    let visibility = match item {
        Item::Function(it) => it.visibility,
        Item::Struct(it) => it.visibility,
        Item::Enum(it) => it.visibility,
        Item::Trait(it) => it.visibility,
        Item::Effect(it) => it.visibility,
        Item::Impl(_) => return false,
    };
    visibility == Visibility::Public
}
