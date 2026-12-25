//! `E2016`: a function value has effects that the type of its place does not allow.
//!
//! The place decides what helps. The parameter of a function in this file and the type
//! of a `let` get a fix that writes the effects into the type. For other places the
//! help shows the type to write.

use super::effect_names::with_clause_fix;
use super::fn_effects::with_effects;
use super::*;
use crate::fn_effects::{erase, has_effects};
use crate::formatter::format_type_repr;

/// Where the type is written that a value does not fit.
pub(super) enum Declared<'d> {
    /// The parameter `index` of a function that the message calls `callee`.
    Param {
        callee: &'d str,
        function: Option<ir::SymbolId>,
        index: usize,
    },
    /// The type of a `let`, between the start of the statement and its value.
    Let {
        name: &'d str,
        before_value: crate::span::Span,
    },
    /// A variable, by its first value.
    Variable(String),
    Field {
        owner: &'d str,
        name: &'d str,
    },
    /// The payload of a variant of the enum `owner`.
    Payload {
        owner: &'d str,
        variant: &'d str,
    },
    /// The result of a function.
    Result(&'d str),
    /// The result of a closure.
    ClosureResult,
    /// Nowhere: the paths of an `if`, a `match` or a `loop` say it together.
    Paths,
    Unknown,
}

/// A parameter in the source.
struct ParamPlace {
    name: String,
    file: String,
    module: String,
    span: crate::span::Span,
    is_std: bool,
}

impl Checker<'_> {
    /// Whether the two types are the same but for the effects of function types.
    pub(super) fn only_effects_differ(&self, expected: &str, found: &str) -> bool {
        let (expected, found) = (self.normalize_type(expected), self.normalize_type(found));
        (has_effects(&expected) || has_effects(&found))
            && !self.types_compatible(&expected, &found)
            && self.types_compatible(&erase(&expected), &erase(&found))
    }

    /// `diagnostic`, about a value of the type `found` where `expected` is needed, as
    /// `E2016` when only the effects are wrong.
    pub(super) fn explain_effects(
        &mut self,
        expected: &str,
        found: &str,
        declared: &Declared<'_>,
        mut diagnostic: Diagnostic,
    ) -> Diagnostic {
        if !self.only_effects_differ(expected, found) {
            return diagnostic;
        }
        crate::diagnostic_codes::assert_registered("E2016");
        diagnostic.code = "E2016".to_string();
        diagnostic.help.clear();
        diagnostic.suggested_fixes.clear();
        let (expected, found) = (self.normalize_type(expected), self.normalize_type(found));
        let too_many = &effects_of(&found) - &effects_of(&expected);
        let all = &effects_of(&expected) | &too_many;
        let wider = with_effects(&expected, &all);
        if too_many.is_empty() || !self.types_compatible(&wider, &found) {
            let diagnostic = diagnostic
                .with_help("the effects inside of a type must be equal, because the value there is not converted");
            if matches!(declared, Declared::Paths) {
                return diagnostic.with_help(
                    "write the type where the value goes, with the effects of all paths",
                );
            }
            return diagnostic.with_help(format!(
                "make the value as a `{}`, or let the place have the type `{}`",
                format_type_repr(&expected),
                format_type_repr(&found)
            ));
        }
        self.help_with_effects(&wider, &all, declared, diagnostic)
    }

    /// `wider` is the type with the effects `all`, which the value fits.
    fn help_with_effects(
        &mut self,
        wider: &str,
        all: &Effects,
        declared: &Declared<'_>,
        diagnostic: Diagnostic,
    ) -> Diagnostic {
        let ty = format_type_repr(wider);
        match declared {
            Declared::Param {
                callee,
                function,
                index,
            } => {
                let place = function.and_then(|it| self.param_place(it, *index));
                let Some(place) = place else {
                    return diagnostic.with_help(format!(
                        "'{callee}' must allow the effects: the type of its parameter is then `{ty}`"
                    ));
                };
                if place.is_std {
                    return diagnostic.with_help(format!(
                        "'{callee}' takes only functions with the effects of its type; do the work with other effects before or after the call"
                    ));
                }
                let diagnostic = diagnostic
                    .with_help(format!(
                        "allow the effects in the declaration of '{callee}': `{}: {ty}`",
                        place.name
                    ))
                    .with_help(format!(
                        "or let '{callee}' take functions with any effects: `effect E` in its type parameters, and `effects {{ E }}` in the type of '{}' and in its own effects",
                        place.name
                    ));
                if place.file != self.file {
                    return diagnostic;
                }
                self.with_type_fix(diagnostic, place.span, &place.name, all, &place.module)
            }
            Declared::Let { name, before_value } => {
                let diagnostic = diagnostic.with_help(format!(
                    "allow the effects in the type of the variable: `let {name}: {ty} = ..`"
                ));
                let module = self.current_module_name();
                self.with_type_fix(diagnostic, *before_value, name, all, &module)
            }
            Declared::Variable(name) => diagnostic.with_help(format!(
                "'{name}' has the type of its first value; allow the effects where it is declared: `{name}: {ty}`"
            )),
            Declared::Field { owner, name } => diagnostic.with_help(format!(
                "allow the effects in the declaration of '{owner}': `{name}: {ty}`"
            )),
            Declared::Payload { owner, variant } => diagnostic.with_help(format!(
                "allow the effects in the declaration of '{owner}': `{variant}({ty})`"
            )),
            Declared::ClosureResult => {
                let ty = crate::formatter::format_return_type_repr(wider);
                diagnostic.with_help(format!("allow the effects in the result: `|..| -> {ty}`"))
            }
            Declared::Result(function) => {
                if let Some(item) = self.associated_type_of_result(function) {
                    return diagnostic.with_help(format!(
                        "allow the effects in the associated type: `type {item} = {ty};`"
                    ));
                }
                let ty = crate::formatter::format_return_type_repr(wider);
                diagnostic.with_help(format!(
                    "allow the effects in the result: `fn {function}(..) -> {ty}`; without the parentheses the clause would belong to '{function}'"
                ))
            }
            Declared::Paths | Declared::Unknown => {
                diagnostic.with_help(format!("the type of the place must allow the effects: `{ty}`"))
            }
        }
    }

    /// The associated type of the `impl` that the method `function` in it returns: `Item`
    /// where the trait has `fn next(self: S) -> Self::Item;`.
    fn associated_type_of_result(&self, function: &str) -> Option<String> {
        let ir::Item::Impl(def) = self.program.items.get(self.current_item_index)? else {
            return None;
        };
        let method = function.rsplit("::").next()?;
        let methods = &self.resolution.traits.get(&def.trait_name)?.methods;
        let ret = self.type_text(methods.get(method)?.ret_type);
        let (_, item, _) = crate::projection::parts_of(&ret)?;
        let is_own = def.types.iter().any(|it| it.name == item);
        is_own.then(|| item.to_string())
    }

    fn param_place(&self, function: ir::SymbolId, index: usize) -> Option<ParamPlace> {
        let items = self.program.items.iter().enumerate();
        let (item, func) = items
            .flat_map(|(item, found)| {
                let functions = match found {
                    ir::Item::Function(func) => std::slice::from_ref(func),
                    ir::Item::Trait(def) => &def.methods[..],
                    ir::Item::Impl(def) => &def.methods[..],
                    _ => &[],
                };
                functions.iter().map(move |func| (item, func))
            })
            .find(|(_, func)| func.symbol == function)?;
        let param = func.params.get(index)?;
        let module = self.module_name_for_item(item);
        Some(ParamPlace {
            name: param.name.clone(),
            file: self.file_of_item(item),
            is_std: is_std_module_name(&module),
            module,
            span: param.span,
        })
    }

    /// Adds the fix that writes `effects` into the type of `name`, as `module` names
    /// them. `span` is `name: Type`, with more around it for a `let`. Two calls can
    /// need different effects of one parameter: then both get the fix with all of them.
    fn with_type_fix(
        &mut self,
        diagnostic: Diagnostic,
        span: crate::span::Span,
        name: &str,
        effects: &Effects,
        module: &str,
    ) -> Diagnostic {
        let Some(source) = self.cached_source(self.file) else {
            return diagnostic;
        };
        let place = (self.file.to_string(), span.start);
        let all = self.effects_of_fixes.entry(place).or_default();
        all.extend(effects.iter().cloned());
        let all = all.clone();
        let names = self.effect_names_in(&all, module);
        let fix = source.get(span.start..span.end).and_then(|text| {
            let (start, end) = function_type_in(text, name)?;
            let (start, end) = (span.start + start, span.start + end);
            let ty = &source[start..end];
            let clause = format!("effects {{ {} }}", names.list());
            // The clause at the end belongs to the outer one of two function types.
            let old = ty.ends_with('}').then(|| ty.rfind("effects")).flatten();
            let (start, replacement) = match old {
                Some(old) => (start + old, clause),
                None => (end, format!(" {clause}")),
            };
            Some(SuggestedFix {
                message: format!("allow the effects in the type of '{name}'"),
                replacement: Some(replacement),
                start: Some(start),
                end: Some(end),
            })
        });
        if let Some(fix) = &fix {
            let is_same = |old: &&mut SuggestedFix| {
                old.message == fix.message && (old.start, old.end) == (fix.start, fix.end)
            };
            let known = self.diagnostics.iter_mut().filter(|it| it.code == "E2016");
            let known = known.flat_map(|it| it.suggested_fixes.iter_mut());
            for old in known.filter(is_same) {
                old.replacement.clone_from(&fix.replacement);
            }
        }
        with_clause_fix(diagnostic, fix, &names, &source)
    }
}

/// Where the type is in `name: Fn(..) -> ..` or in `let mut name: Fn(..) -> .. =`.
/// `None` for a type with another name, such as an alias.
fn function_type_in(text: &str, name: &str) -> Option<(usize, usize)> {
    let (before, _) = text.split_once(':')?;
    let is_name = before.split_whitespace().next_back() == Some(name);
    let start = before.len() + 1;
    let ty = text[start..].trim_end();
    let ty = ty.strip_suffix('=').unwrap_or(ty).trim_end();
    let end = start + ty.len();
    let start = end - ty.trim_start().len();
    let is_function = text[start..end]
        .strip_prefix("Fn")
        .is_some_and(|rest| rest.trim_start().starts_with('('));
    (is_name && is_function).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::function_type_in;

    #[test]
    fn finds_the_function_type_of_a_name() {
        let found = |text: &'static str, name| {
            function_type_in(text, name).map(|(start, end)| &text[start..end])
        };
        assert_eq!(found("f: Fn(Int) -> Int", "f"), Some("Fn(Int) -> Int"));
        assert_eq!(
            found("let mut f : Fn() -> Int effects { io } = ", "f"),
            Some("Fn() -> Int effects { io }")
        );
        assert_eq!(found("f: Hook", "f"), None);
        assert_eq!(found("let (f, g): Fn() -> Int = ", "f"), None);
        assert_eq!(found("f: Option[Fn() -> Int]", "f"), None);
    }
}
