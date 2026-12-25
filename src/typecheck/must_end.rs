//! `#[must_end(commit, rollback)]` before a struct or an enum: the methods that end a
//! value of it (`E2027`). `src/ownership/must_end.rs` follows the values.

use super::*;
use crate::ast::Attribute;
use crate::ownership::{ending_methods, with_article, MUST_END};
use crate::span::Span;
use crate::suggest;

/// What a type with the attribute has under the name of a listed method.
enum Listed<'a> {
    /// A method that takes `self`.
    Ends,
    /// A method with `&mut self`, or a function without `self`.
    Keeps(&'a ir::Function),
    Missing,
}

/// A type with listed methods, such as `Conn[Open]`.
struct State {
    ty: String,
    generics: Vec<ir::GenericParam>,
    /// The listed methods, each with what it returns.
    returns: Vec<(String, String)>,
    /// Whether one of them can be the last one.
    has_end: bool,
}

/// Whether a program can end a value of type `ty`. A `Result` can be the side without a
/// value to end. So can an `Option`, a `Vec` and an enum, and nothing is said about them.
fn can_end(ty: &str, states: &[State]) -> bool {
    let key = impl_type_key(ty);
    let mut states_of_ty = states
        .iter()
        .filter(|state| types_of_impl(&state.ty, &state.generics, &key).is_some());
    if let Some(state) = states_of_ty.next() {
        return state.has_end || states_of_ty.any(|state| state.has_end);
    }
    let args = extract_generic_args(ty).unwrap_or_default();
    let mut args = args.iter();
    match base_type_name(ty) {
        "Result" => args.any(|ty| can_end(ty, states)),
        "Tuple" | "Box" => args.all(|ty| can_end(ty, states)),
        _ => true,
    }
}

/// Whether the call of `method` takes its receiver by value.
pub(super) fn takes_self(method: &ir::Function) -> bool {
    let receiver = method.params.first();
    receiver.is_some_and(|param| param.name == "self" && !param.mutable_receiver)
}

pub(super) fn name_of_method(method: &ir::Function) -> &str {
    method.name.rsplit("::").next().unwrap_or(&method.name)
}

impl Checker<'_> {
    /// The type that an `impl` block is for.
    pub(super) fn target_of_impl(&self, def: &ir::ImplDef) -> Option<String> {
        let target = match def.is_inherent {
            true => def.target.as_ref(),
            false => def.trait_args.first(),
        };
        Some(self.normalize_type(self.types.get(target?)?))
    }

    /// The types whose values must be ended, each with the type parameters of the
    /// `impl` that has a listed method. A state without such a method, as in
    /// `Conn[Done]`, is not among them.
    pub(super) fn collect_must_end_targets(&self) -> Vec<(String, Vec<ir::GenericParam>)> {
        let items = &self.program.items;
        let marked = items.iter().filter_map(|item| {
            let (name, attrs) = match item {
                ir::Item::Struct(def) => (&def.name, &def.attrs),
                ir::Item::Enum(def) => (&def.name, &def.attrs),
                _ => return None,
            };
            let listed: Vec<_> = ending_methods(attrs).map(|(name, _)| name).collect();
            (!listed.is_empty()).then(|| (Self::unqualified_name(name), listed))
        });
        let marked: BTreeMap<_, _> = marked.collect();
        if marked.is_empty() {
            return Vec::new();
        }
        let targets = items.iter().filter_map(|item| {
            let ir::Item::Impl(def) = item else {
                return None;
            };
            let target = self.target_of_impl(def)?;
            let listed = marked.get(Self::unqualified_name(base_type_name(&target)))?;
            let mut methods = def.methods.iter().filter(|method| takes_self(method));
            methods
                .any(|method| listed.contains(&name_of_method(method)))
                .then(|| (target, def.generics.clone()))
        });
        targets.collect()
    }

    /// Whether a value of the type, as [`impl_type_key`] writes it, must be ended.
    pub(super) fn has_must_end_target(&self, ty: &str) -> bool {
        let mut targets = self.must_end_targets.iter();
        targets.any(|(target, generics)| types_of_impl(target, generics, ty).is_some())
    }

    /// Whether the declaration of the type `base` has the attribute.
    pub(super) fn is_marked_must_end(&self, base: &str) -> bool {
        self.program.items.iter().any(|item| {
            let (name, attrs) = match item {
                ir::Item::Struct(def) => (&def.name, &def.attrs),
                ir::Item::Enum(def) => (&def.name, &def.attrs),
                _ => return false,
            };
            Self::unqualified_name(name) == base && attrs.iter().any(|attr| attr.name == MUST_END)
        })
    }

    /// Checks the attribute of the type `name`: every listed name is a method that
    /// takes `self`, and the type has no `drop` method.
    pub(super) fn check_must_end(&mut self, name: &str, attrs: &[Attribute]) {
        let Some(attr) = attrs.iter().find(|attr| attr.name == MUST_END) else {
            return;
        };
        let base = Self::unqualified_name(name);
        let program = self.program;
        let mut dropped = self.drop_targets.iter();
        if dropped.any(|(target, _)| Self::unqualified_name(base_type_name(target)) == base) {
            self.report_must_end(
                attr.span,
                format!("'{name}' has a `drop` method, so it cannot have `#[must_end(..)]`"),
                "`drop` ends a value by itself, and `#[must_end(..)]` says that the program has to do it: remove one of the two",
            );
        }
        let defs: Vec<&ir::ImplDef> = (program.items.iter())
            .filter_map(|item| match item {
                ir::Item::Impl(def) => Some(def),
                _ => None,
            })
            .filter(|def| {
                let target = self.target_of_impl(def);
                target.is_some_and(|it| Self::unqualified_name(base_type_name(&it)) == base)
            })
            .collect();
        let methods: Vec<&ir::Function> = defs.iter().flat_map(|def| &def.methods).collect();
        let listed: Vec<_> = ending_methods(attrs).collect();
        let names: Vec<_> = listed.iter().map(|(name, _)| *name).collect();
        let known_errors = self.diagnostics.len();
        for (method, span) in listed {
            let named = methods.iter().filter(|it| name_of_method(it) == method);
            let found = named.fold(Listed::Missing, |found, it| match (found, takes_self(it)) {
                (Listed::Ends, _) | (_, true) => Listed::Ends,
                _ => Listed::Keeps(it),
            });
            match found {
                Listed::Ends => {}
                Listed::Keeps(it) => {
                    let has_receiver = it.params.first().is_some_and(|it| it.name == "self");
                    let why = match has_receiver {
                        true => "takes `&mut self`, so its caller keeps the value",
                        false => "has no `self`",
                    };
                    self.report_must_end(
                        span,
                        format!("'{method}' cannot end a '{name}': it {why}"),
                        format!("write `fn {method}(self)`, or remove '{method}' from the list"),
                    );
                }
                Listed::Missing => {
                    let known = methods.iter().filter(|it| takes_self(it));
                    let near = suggest::closest_name(method, known.map(|it| name_of_method(it)));
                    let help = match &near {
                        Some(near) => format!("did you mean `{near}`?"),
                        None => format!(
                            "add `fn {method}(self)` to an `impl` block of '{name}', or remove '{method}' from the list"
                        ),
                    };
                    self.report_must_end(
                        span,
                        format!("'{name}' has no method '{method}' that could end it"),
                        help,
                    );
                    if let (Some(near), Some(error)) = (near, self.diagnostics.last_mut()) {
                        error.suggested_fixes.push(SuggestedFix {
                            message: format!("replace '{method}' with `{near}`"),
                            replacement: Some(near),
                            start: Some(span.start),
                            end: Some(span.end),
                            confidence: Confidence::Guess,
                        });
                    }
                }
            }
        }
        if self.diagnostics.len() == known_errors {
            self.check_states_end(name, attr.span, &defs, &names);
        }
    }

    /// Reports a state from which every listed method only leads to another value that
    /// must be ended: no program could use the type.
    fn check_states_end(&mut self, name: &str, span: Span, defs: &[&ir::ImplDef], listed: &[&str]) {
        let mut states: Vec<State> = Vec::new();
        for def in defs {
            let Some(ty) = self.target_of_impl(def) else {
                continue;
            };
            let ends = def
                .methods
                .iter()
                .filter(|method| takes_self(method) && listed.contains(&name_of_method(method)));
            let returns = ends.filter_map(|method| {
                let ty = self.types.get(&method.ret_type)?;
                Some((name_of_method(method).to_string(), self.normalize_type(ty)))
            });
            let returns: Vec<_> = returns.collect();
            if !returns.is_empty() {
                let generics = def.generics.clone();
                states.push(State {
                    ty,
                    generics,
                    returns,
                    has_end: false,
                });
            }
        }
        while let Some(index) = states.iter().position(|state| {
            let mut returns = state.returns.iter();
            !state.has_end && returns.any(|(_, ty)| can_end(ty, &states))
        }) {
            states[index].has_end = true;
        }
        let Some(state) = states.iter().find(|state| !state.has_end) else {
            return;
        };
        let leads = states.iter().filter(|state| !state.has_end);
        let leads = leads.flat_map(|state| &state.returns);
        let leads: Vec<_> = leads
            .map(|(method, ty)| format!("`{method}` returns {}", with_article(ty)))
            .collect();
        let message = format!(
            "nothing ends {} for good: {}, which must be ended again",
            with_article(&state.ty),
            leads.join(", and ")
        );
        let mut help = "let one of them return `()`".to_string();
        if extract_generic_args(&state.ty).is_some() {
            help +=
                &format!(", or a last state without a method in the list, such as `{name}[Done]`");
        }
        self.report_must_end(span, message, help);
    }

    fn report_must_end(&mut self, span: Span, message: String, help: impl Into<String>) {
        self.diagnostics
            .push(Diagnostic::error("E2027", message, self.file, span).with_help(help));
    }
}
