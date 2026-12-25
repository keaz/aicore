//! The traits of `std.iterator` as they were before associated types: the type of the
//! items stood in the head of the `impl`, and the method had two type parameters
//! without a use.
//!
//! ```text
//! impl Iterator[Counter, Int] { fn next[A, B](self: Counter) -> IterStep[Int, Counter] { .. } }
//! ```
//!
//! This pass reports such a block, with the edit that gives it the form of today. It
//! goes on with that form, so the later passes check the block and say nothing about
//! its old parts.

use std::collections::BTreeMap;

use crate::ast::{self, TypeExpr};
use crate::diagnostics::{Confidence, Diagnostic, SuggestedFix};
use crate::ir_builder::type_repr;
use crate::lexer::{lex, Token, TokenKind};
use crate::package_loader::{source_text, Sources};
use crate::span::Span;
use crate::type_names::{self, Modules};

const MODULE: &str = "std.iterator";
const IMPL: &str = "impl";

/// A trait whose types were type arguments.
struct FormerTrait {
    name: &'static str,
    /// What its type argument is.
    of: &'static str,
    method: &'static str,
    /// The associated types, in the order of the type arguments that they were.
    types: &'static [&'static str],
}

const TRAITS: [FormerTrait; 2] = [
    FormerTrait {
        name: "Iterator",
        of: "iterator",
        method: "next",
        types: &["Item"],
    },
    FormerTrait {
        name: "Iterable",
        of: "collection",
        method: "iter",
        types: &["Item", "State"],
    },
];

/// Gives the blocks of the old form the one of today. Returns the items as they were,
/// with their places in the program, and an error for each one.
pub(super) fn update(
    program: &mut ast::Program,
    modules: &Modules,
    sources: &Sources,
) -> (Vec<(usize, ast::Item)>, Vec<Diagnostic>) {
    let module_of = |index: usize| {
        let module = modules.of_items.get(index).and_then(Option::as_ref);
        module.map(|path| path.join("."))
    };
    // When the program has a trait with the name too, the one of `std` has another name
    // here.
    let mut traits: BTreeMap<String, &FormerTrait> = BTreeMap::new();
    for (index, item) in program.items.iter().enumerate() {
        let ast::Item::Trait(def) = item else {
            continue;
        };
        let found = TRAITS
            .iter()
            .find(|of| of.name == type_names::written(&def.name));
        if let Some(found) = found.filter(|_| module_of(index).as_deref() == Some(MODULE)) {
            traits.insert(def.name.clone(), found);
        }
    }
    let mut originals = Vec::new();
    let mut errors = Vec::new();
    for (index, item) in program.items.iter_mut().enumerate() {
        let ast::Item::Impl(def) = item else {
            continue;
        };
        let of = traits.get(&def.trait_name).filter(|_| !def.is_inherent);
        let Some(of) = of.filter(|of| def.trait_args.len() == of.types.len() + 1) else {
            continue;
        };
        let original = ast::Item::Impl(def.clone());
        let file = module_of(index).and_then(|module| modules.files.get(&module));
        let file = file.map_or(modules.entry_file, String::as_str);
        let text = source_text(sources, file).unwrap_or_default();
        errors.push(Block::new(def, of, &text, file).update());
        originals.push((index, original));
    }
    (originals, errors)
}

/// A block of the old form.
struct Block<'a> {
    def: &'a mut ast::ImplDef,
    of: &'a FormerTrait,
    text: &'a str,
    /// The tokens of the block.
    tokens: Vec<Token>,
    file: &'a str,
    /// The new text for places in the block.
    edits: Vec<(Span, String)>,
}

impl<'a> Block<'a> {
    fn new(def: &'a mut ast::ImplDef, of: &'a FormerTrait, text: &'a str, file: &'a str) -> Self {
        let (mut tokens, _) = lex(text, file);
        let span = def.span;
        tokens.retain(|it| span.start <= it.span.start && it.span.end <= span.end);
        Self {
            def,
            of,
            text,
            tokens,
            file,
            edits: Vec::new(),
        }
    }

    fn update(mut self) -> Diagnostic {
        let FormerTrait {
            name, of, method, ..
        } = *self.of;
        self.update_parameters();
        let lines = self.move_types();
        let params = parameters(&self.def.generics);
        let target = self.written(&self.def.trait_args[0]);
        let types: Vec<_> = lines.iter().map(|line| format!("`{line}`")).collect();
        let message =
            format!(
            "`{name}` takes only the type of the {of}: the `impl` says with {} what the other {}",
            types.join(" and "),
            if types.len() == 1 { "type is" } else { "types are" },
        );
        let help = format!(
            "write `impl{params} {name}[{target}] {{ {} fn {method}(self: {target}) -> .. }}`: `{method}` has no type parameters",
            lines.join(" "),
        );
        let error = Diagnostic::error("E1345", message, self.file, self.def.head).with_help(help);
        match self.fix() {
            Some(fix) => error.with_fix(fix),
            None => error,
        }
    }

    /// One fix with all edits, because the block compiles only with all of them. `None`
    /// when the file is not there any more or has another text by now.
    fn fix(mut self) -> Option<SuggestedFix> {
        self.edits.sort_by_key(|(place, _)| place.start);
        let start = self.edits.first().map_or(0, |(place, _)| place.start);
        let mut replacement = String::new();
        let mut end = start;
        for (place, text) in &self.edits {
            replacement += self.text.get(end..place.start)?;
            replacement += text;
            end = place.end;
        }
        Some(SuggestedFix {
            message: "say what the types are in the block, not in its head".to_string(),
            replacement: Some(replacement),
            start: Some(start),
            end: Some(end),
            confidence: Confidence::Certain,
        })
    }

    /// Removes the type parameters of the method. One that the head names belongs to
    /// the `impl`: `impl Iterator[Stack[T], T] { fn next[T, U](..) }`.
    fn update_parameters(&mut self) {
        let is_method = |it: &&mut ast::Function| it.name == self.of.method && !it.is_const;
        let Some(method) = self.def.methods.iter_mut().find(is_method) else {
            return;
        };
        let count = |name: &str, span: Span| {
            let tokens = self.tokens.iter().filter(|it| {
                span.start <= it.span.start
                    && it.span.end <= span.end
                    && matches!(&it.kind, TokenKind::Ident(text) if text == name)
            });
            tokens.count()
        };
        let old = std::mem::take(&mut method.generics);
        let (Some(first), Some(last)) = (old.first(), old.last()) else {
            return;
        };
        let place = brackets_around(&self.tokens, first.span, last.span);
        // The block has type parameters of its own, or it gets them.
        let has_params = !self.def.generics.is_empty();
        let head = self.def.head;
        let (of_impl, of_method): (Vec<_>, Vec<_>) =
            (old.into_iter()).partition(|it| !has_params && count(&it.name, head) > 0);
        let is_used = |it: &ast::GenericParam| count(&it.name, method.span) > 1;
        let kept: Vec<_> = of_method.into_iter().filter(is_used).collect();
        if let Some(place) = place {
            self.edits.push((place, parameters(&kept)));
        }
        if !of_impl.is_empty() {
            let at = self.def.span.start + IMPL.len();
            self.edits.push((Span::new(at, at), parameters(&of_impl)));
            self.def.generics = of_impl;
        }
        method.generics = kept;
    }

    /// Moves the types from the head into the block, and returns their lines.
    fn move_types(&mut self) -> Vec<String> {
        let types = self.def.trait_args.split_off(1);
        let after = self.def.trait_args[0].span.end;
        let end = types.last().map_or(after, |ty| ty.span.end);
        self.edits.push((Span::new(after, end), String::new()));
        let mut lines = Vec::new();
        let mut new = Vec::new();
        for (name, ty) in self.of.types.iter().zip(types) {
            let line = format!("type {name} = {};", self.written(&ty));
            if self.def.types.iter().all(|it| it.name != *name) {
                new.push(line.clone());
                self.def.types.push(ast::AssociatedType {
                    name: name.to_string(),
                    attrs: Vec::new(),
                    bounds: Vec::new(),
                    name_span: ty.span,
                    span: ty.span,
                    ty: Some(ty),
                });
            }
            lines.push(line);
        }
        let mut tokens = self.tokens.iter();
        let brace = tokens
            .find(|it| it.span.start >= self.def.head.end && matches!(it.kind, TokenKind::LBrace));
        if let Some(brace) = brace.filter(|_| !new.is_empty()) {
            let at = brace.span.end;
            let lines = self.lines_after(at, &new);
            self.edits.push((Span::new(at, at), lines));
        }
        lines
    }

    /// The text that puts `lines` after the `{` of the block, which ends at `at`.
    fn lines_after(&self, at: usize, lines: &[String]) -> String {
        let is_one_line = !self.text[at..]
            .trim_start_matches([' ', '\t'])
            .starts_with(['\n', '\r']);
        if is_one_line {
            return format!(" {}", lines.join(" "));
        }
        let before = self.text.get(..self.def.span.start).unwrap_or_default();
        let start = before.rfind('\n').map_or(0, |it| it + 1);
        let line = &self.text[start..];
        let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
        let lines = lines.iter().map(|line| format!("\n{indent}    {line}"));
        format!("{}\n", lines.collect::<String>())
    }

    /// The type as the program writes it.
    fn written(&self, ty: &TypeExpr) -> String {
        match self.text.get(ty.span.start..ty.span.end) {
            Some(text) if !text.is_empty() => text.to_string(),
            _ => shown(ty),
        }
    }
}

/// `[T: Show]`, or nothing without a parameter.
fn parameters(params: &[ast::GenericParam]) -> String {
    let params = params
        .iter()
        .map(|it| ast::type_parameter_text(&it.name, &it.bounds, &it.items, &shown));
    let params: Vec<_> = params.collect();
    match params.is_empty() {
        true => String::new(),
        false => format!("[{}]", params.join(", ")),
    }
}

fn shown(ty: &TypeExpr) -> String {
    type_names::shown_string(type_repr(ty))
}

/// The place of the `[..]` with the type parameters from `first` to `last`.
fn brackets_around(tokens: &[Token], first: Span, last: Span) -> Option<Span> {
    let before = tokens.iter().rposition(|it| it.span.end <= first.start)?;
    let mut depth = 0;
    for token in &tokens[before..] {
        match token.kind {
            TokenKind::LBracket => depth += 1,
            TokenKind::RBracket => depth -= 1,
            _ => {}
        }
        if depth == 0 && token.span.start >= last.end {
            return Some(Span::new(tokens[before].span.start, token.span.end));
        }
    }
    None
}
