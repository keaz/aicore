//! Forms of other languages (DIAG-T7, #552).
//!
//! The parser knows Liyana only. When it stops at an error, [`FORMS`] has a look at the
//! tokens there. For a form of another language the error is `E1325` and names the form of
//! Liyana, and the parser reads the file again with that form in its place. So one mistake
//! is one error, the text after it is checked too, and a fix has the text that the parser
//! has accepted. A program without errors never gets here.

use std::collections::BTreeSet;
use std::ops::Range;

use super::Parser;
use crate::diagnostics::{Confidence, Diagnostic, SuggestedFix};
use crate::lexer::{lex, Token, TokenKind};
use crate::span::Span;
use crate::std_names;

mod expressions;
mod items;
mod statements;
mod types;

/// The most forms that one file is corrected for. The rest shows after the next run.
const MOST_FORMS: usize = 64;

/// Looks at the tokens at the place of an error, whose code is the last argument.
type Find = fn(&View, usize, &str) -> Option<Found>;

/// The forms, with the name that the tests use. The first one that fits counts.
const FORMS: &[&[(&str, Find)]] = &[
    expressions::FORMS,
    statements::FORMS,
    items::FORMS,
    types::FORMS,
];

/// A form of another language in the tokens.
struct Found {
    message: String,
    help: Option<String>,
    /// The tokens of the form.
    at: Range<usize>,
    /// What the parser reads in their place.
    becomes: Vec<Part>,
    /// `None`: the help says it all, and there is no fix.
    fix: Option<Confidence>,
    /// The place of the fix, when it is not that of the tokens.
    place: Option<Span>,
    /// The text of the fix, when it is not what the parser reads.
    replacement: Option<String>,
    /// The module that the fix also imports at the start of the file.
    import: Option<String>,
    /// Nothing after the form has a meaning for the parser.
    is_last: bool,
}

enum Part {
    Text(String),
    Tokens(Range<usize>),
}

fn text(it: &str) -> Part {
    Part::Text(it.to_string())
}

impl Found {
    /// The form in the tokens `at` is `becomes` in Liyana.
    fn new(at: Range<usize>, becomes: Vec<Part>, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            help: None,
            at,
            becomes,
            fix: Some(Confidence::Certain),
            place: None,
            replacement: None,
            import: None,
            is_last: false,
        }
    }

    /// The same with one text for the tokens.
    fn swap(at: Range<usize>, by: &str, message: impl Into<String>) -> Self {
        Self::new(at, vec![text(by)], message)
    }

    fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    fn guess_if(mut self, is_guess: bool) -> Self {
        if is_guess && self.fix.is_some() {
            self.fix = Some(Confidence::Guess);
        }
        self
    }

    fn without_fix(mut self) -> Self {
        self.fix = None;
        self
    }

    fn with_place(mut self, start: usize, end: usize) -> Self {
        self.place = Some(Span::new(start, end));
        self
    }

    fn last(mut self) -> Self {
        self.is_last = true;
        self.without_fix()
    }
}

/// The tokens of a file. An index outside of them is the end of the file.
struct View<'t> {
    source: &'t str,
    tokens: &'t [Token],
}

impl<'t> View<'t> {
    fn kind(&self, i: usize) -> &'t TokenKind {
        self.tokens.get(i).map_or(&TokenKind::Eof, |it| &it.kind)
    }

    /// The token `n` places before `i`.
    fn before(&self, i: usize, n: usize) -> &'t TokenKind {
        i.checked_sub(n).map_or(&TokenKind::Eof, |it| self.kind(it))
    }

    fn is(&self, i: usize, kind: TokenKind) -> bool {
        *self.kind(i) == kind
    }

    fn was(&self, i: usize, n: usize, kind: TokenKind) -> bool {
        *self.before(i, n) == kind
    }

    /// The name at `i`, which is no keyword.
    fn word(&self, i: usize) -> Option<&'t str> {
        match self.kind(i) {
            TokenKind::Ident(name) => Some(name),
            _ => None,
        }
    }

    fn word_before(&self, i: usize, n: usize) -> Option<&'t str> {
        i.checked_sub(n).and_then(|it| self.word(it))
    }

    fn span(&self, i: usize) -> Span {
        let end = Span::new(self.source.len(), self.source.len());
        self.tokens.get(i).map_or(end, |it| it.span)
    }

    fn span_of(&self, range: &Range<usize>) -> Span {
        let start = self.span(range.start).start;
        match range.is_empty() {
            true => Span::new(start, start),
            false => Span::new(start, self.span(range.end - 1).end.max(start)),
        }
    }

    fn text(&self, range: Range<usize>) -> &'t str {
        let span = self.span_of(&range);
        self.source.get(span.start..span.end).unwrap_or_default()
    }

    /// Whether nothing is between the token `i` and the next one.
    fn touches_next(&self, i: usize) -> bool {
        self.span(i).end == self.span(i + 1).start
    }

    /// Whether the token `i` is the first one of its line.
    fn starts_line(&self, i: usize) -> bool {
        let Some(last) = i.checked_sub(1) else {
            return true;
        };
        let between = self.source.get(self.span(last).end..self.span(i).start);
        between.unwrap_or_default().contains('\n')
    }

    /// The first token after the line of `i`.
    fn end_of_line(&self, i: usize) -> usize {
        let from = self.span(i).start;
        let end = self.source[from..].find('\n');
        let end = end.map_or(self.source.len(), |it| from + it);
        let mut last = i;
        while last < self.tokens.len()
            && !self.is(last, TokenKind::Eof)
            && self.span(last).start < end
        {
            last += 1;
        }
        last
    }

    /// The bracket that closes the one at `open`.
    fn closer(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        for i in open..self.tokens.len() {
            if opens(self.kind(i)) {
                depth += 1;
            } else if closes(self.kind(i)) {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
        None
    }

    /// The bracket that opens the one at `close`.
    fn opener(&self, close: usize) -> Option<usize> {
        let mut depth = 0usize;
        for i in (0..=close).rev() {
            if closes(self.kind(i)) {
                depth += 1;
            } else if opens(self.kind(i)) {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
        None
    }

    /// The bracket around the token `i`.
    fn around(&self, i: usize) -> Option<usize> {
        let mut at = i;
        loop {
            at = at.checked_sub(1)?;
            if opens(self.kind(at)) {
                return Some(at);
            }
            if closes(self.kind(at)) {
                at = self.opener(at)?;
            }
        }
    }

    /// The end of the expression that starts at `from`: a token outside of brackets where an
    /// expression ends, or that `stop` names.
    fn end_from(&self, from: usize, stop: impl Fn(usize) -> bool) -> usize {
        let mut i = from;
        while i < self.tokens.len() {
            let kind = self.kind(i);
            let ends = closes(kind)
                || matches!(
                    kind,
                    TokenKind::Semi
                        | TokenKind::Comma
                        | TokenKind::FatArrow
                        | TokenKind::KwElse
                        | TokenKind::Eof
                );
            // A `{` after the start belongs to a head, or to a literal of the struct before it.
            let block = i > from && *kind == TokenKind::LBrace && !self.is_struct_literal(i);
            if ends || block || (i > from && stop(i)) {
                return i;
            }
            i = match opens(kind).then(|| self.closer(i)).flatten() {
                Some(close) => close + 1,
                None => i + 1,
            };
        }
        self.tokens.len()
    }

    /// The first token of the expression that has the token `at` in it, outside of brackets.
    fn start_of(&self, at: usize) -> usize {
        let mut start = at + 1;
        while let Some(i) = start.checked_sub(1) {
            let kind = self.kind(i);
            if closes(kind) {
                // `} x`: the block before is a statement of its own.
                let is_block = *kind == TokenKind::RBrace && self.starts_expression(start);
                if is_block && start <= at {
                    return start;
                }
                match self.opener(i) {
                    Some(open) => {
                        start = open;
                        continue;
                    }
                    None => return start,
                }
            }
            let is_before = opens(kind)
                || super::assignment_operator(kind).is_some()
                || matches!(
                    kind,
                    TokenKind::Semi
                        | TokenKind::Comma
                        | TokenKind::Colon
                        | TokenKind::FatArrow
                        | TokenKind::KwReturn
                        | TokenKind::KwLet
                        | TokenKind::KwIf
                        | TokenKind::KwElse
                        | TokenKind::KwWhile
                        | TokenKind::KwMatch
                        | TokenKind::KwFor
                        | TokenKind::KwIn
                        | TokenKind::KwRequires
                        | TokenKind::KwEnsures
                );
            if is_before {
                return start;
            }
            start = i;
        }
        0
    }

    /// The first token of the statement or item that has the token `at` in it.
    fn start_of_statement(&self, at: usize) -> usize {
        let mut start = at;
        while let Some(i) = start.checked_sub(1) {
            match self.kind(i) {
                TokenKind::Semi | TokenKind::LBrace | TokenKind::RBrace => return start,
                kind if closes(kind) => match self.opener(i) {
                    Some(open) => start = open,
                    None => return start,
                },
                _ => start = i,
            }
        }
        0
    }

    /// The first token after the block or the `;` that ends the statement at `start`. The end of
    /// the file belongs to no statement: without it, the parser does not stop.
    fn end_of_statement(&self, start: usize) -> usize {
        let end = self.tokens.len().saturating_sub(1);
        let mut i = start;
        while i < end {
            match self.kind(i) {
                TokenKind::Semi => return i + 1,
                TokenKind::RBrace => return i,
                TokenKind::LBrace => return self.closer(i).map_or(end, |it| it + 1),
                kind if opens(kind) => i = self.closer(i).unwrap_or(end) + 1,
                _ => i += 1,
            }
        }
        end
    }

    /// The parts of the list in the brackets at `open`, without the commas.
    fn elements(&self, open: usize) -> Option<Vec<Range<usize>>> {
        let close = self.closer(open)?;
        let mut found = Vec::new();
        let (mut start, mut i) = (open + 1, open + 1);
        while i < close {
            if self.is(i, TokenKind::Comma) {
                found.push(start..i);
                start = i + 1;
            }
            i = match opens(self.kind(i)) {
                true => self.closer(i)? + 1,
                false => i + 1,
            };
        }
        if start < close {
            found.push(start..close);
        }
        Some(found)
    }

    /// Whether the `{` starts a literal of the struct that the token before names.
    fn is_struct_literal(&self, open: usize) -> bool {
        let is_type = |name: &str| name.starts_with(|c: char| c.is_ascii_uppercase());
        self.word_before(open, 1).is_some_and(is_type)
            && (self.word(open + 1).is_some() && self.is(open + 2, TokenKind::Colon))
    }

    fn ends_expression(&self, i: usize) -> bool {
        matches!(
            self.kind(i),
            TokenKind::Ident(_)
                | TokenKind::Int(_)
                | TokenKind::Float(_)
                | TokenKind::String(_)
                | TokenKind::Template(_)
                | TokenKind::Char(_)
                | TokenKind::KwTrue
                | TokenKind::KwFalse
                | TokenKind::KwNull
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Question
        )
    }

    fn starts_expression(&self, i: usize) -> bool {
        let is_start = matches!(
            self.kind(i),
            TokenKind::LParen
                | TokenKind::LBracket
                | TokenKind::Minus
                | TokenKind::Bang
                | TokenKind::Tilde
                | TokenKind::Star
                | TokenKind::Ampersand
                | TokenKind::Pipe
                | TokenKind::OrOr
                | TokenKind::KwIf
                | TokenKind::KwMatch
        );
        is_start
            || (self.ends_expression(i)
                && !closes(self.kind(i))
                && !self.is(i, TokenKind::Question))
    }

    /// Whether the tokens are one value without an operator: `a`, `f(x).b`, `(a + b)`.
    fn is_operand(&self, range: Range<usize>) -> bool {
        let mut i = range.start;
        while i < range.end {
            let kind = self.kind(i);
            let is_part = opens(kind)
                || matches!(kind, TokenKind::Dot | TokenKind::ColonColon)
                || self.ends_expression(i);
            // Two values without an operator between them are none.
            let is_second = i > range.start
                && self.starts_expression(i)
                && !opens(kind)
                && !matches!(self.kind(i - 1), TokenKind::Dot | TokenKind::ColonColon);
            if !is_part || is_second || *kind == TokenKind::LBrace {
                return false;
            }
            i = match opens(kind).then(|| self.closer(i)).flatten() {
                Some(close) => close + 1,
                None => i + 1,
            };
        }
        !range.is_empty()
    }

    /// The tokens as one operand: in parentheses when there is an operator in them.
    fn operand(&self, range: Range<usize>) -> Vec<Part> {
        match self.is_operand(range.clone()) {
            true => vec![Part::Tokens(range)],
            false => vec![text("("), Part::Tokens(range), text(")")],
        }
    }

    /// Whether no block is open at `i`. After an error the parser can look for an item in
    /// the middle of a function.
    fn is_top_level(&self, i: usize) -> bool {
        let mut depth = 0i64;
        for token in self.tokens.iter().take(i) {
            match token.kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => depth -= 1,
                _ => {}
            }
        }
        depth == 0
    }

    /// Whether the tokens from `from` to `to` give the variable `name` another value.
    fn changes(&self, name: &str, range: Range<usize>) -> bool {
        range.into_iter().any(|i| {
            let is_declared = matches!(self.before(i, 1), TokenKind::KwLet | TokenKind::KwMut);
            let is_step = |kind: TokenKind| {
                self.is(i + 1, kind.clone()) && self.is(i + 2, kind) && self.touches_next(i + 1)
            };
            let is_new = super::assignment_operator(self.kind(i + 1)).is_some()
                || is_step(TokenKind::Plus)
                || is_step(TokenKind::Minus);
            // `x := 1` is a new variable.
            self.word(i) == Some(name) && is_new && !is_declared && !self.was(i, 1, TokenKind::Dot)
        })
    }

    /// The end of the block that has the token `i` in it.
    fn end_of_block(&self, i: usize) -> usize {
        let mut depth = 0usize;
        for at in i..self.tokens.len() {
            match self.kind(at) {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace if depth == 0 => return at,
                TokenKind::RBrace => depth -= 1,
                _ => {}
            }
        }
        self.tokens.len()
    }

    /// `name`, or the first of `name2`, `name3` .. that the file does not use.
    fn unused_name(&self, name: &str) -> String {
        let is_used = |it: &str| (0..self.tokens.len()).any(|i| self.word(i) == Some(it));
        let numbered = (2..).map(|n| format!("{name}{n}"));
        let mut names = std::iter::once(name.to_string()).chain(numbered);
        names
            .find(|it| !is_used(it))
            .unwrap_or_else(|| name.to_string())
    }
}

fn opens(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::LParen | TokenKind::LBrace | TokenKind::LBracket
    )
}

fn closes(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::RParen | TokenKind::RBrace | TokenKind::RBracket
    )
}

/// Parses `tokens`, and again after each form of another language. `errors` has the errors
/// of the lexer, and gets the ones of the parser.
pub(super) fn parse<'a>(
    source: &'a str,
    file: &'a str,
    mut tokens: Vec<Token>,
    step_budget: Option<usize>,
    errors: &mut Vec<Diagnostic>,
) -> (Parser<'a>, Option<crate::ast::Program>) {
    // Most texts have no error, and need no copy of the tokens.
    let mut first = std::mem::take(&mut tokens);
    let mut forms: Vec<Diagnostic> = Vec::new();
    let mut edited: Vec<Span> = Vec::new();
    let mut known = BTreeSet::new();
    let has_move = expressions::has_move(&first);
    // The rest of the line after an open quote is lost, and with it what an error misses.
    let open_quote = errors.iter().find(|it| it.code == "E0006");
    let open_quote = open_quote.and_then(|it| Some(it.spans.first()?.start));
    loop {
        let is_first = tokens.is_empty();
        let now = match is_first {
            true => std::mem::take(&mut first),
            false => tokens.clone(),
        };
        let mut parser = Parser::new(file, now);
        parser.source = source;
        if let Some(step_budget) = step_budget {
            parser.step_budget = step_budget;
        }
        let program = parser.parse_program();
        if let Some(open_quote) = open_quote {
            let fixes = parser.diagnostics.iter_mut();
            for fix in fixes.flat_map(|it| &mut it.suggested_fixes) {
                if fix.start.is_some_and(|it| it > open_quote) {
                    fix.confidence = Confidence::Guess;
                }
            }
        }
        let has_error = parser.diagnostics.iter().any(Diagnostic::is_error);
        if !has_error && !has_move && forms.is_empty() {
            return (parser, program);
        }
        if is_first {
            tokens = lex(source, file).0;
        }
        let view = View {
            source,
            tokens: &tokens,
        };
        let may_go_on = forms.len() < MOST_FORMS && !parser.budget_exhausted();
        let next = may_go_on.then(|| {
            let moving = Some(&view).filter(|_| has_move);
            let moving = moving.and_then(expressions::moving_closure);
            moving.or_else(|| find(&view, &parser.diagnostics, &mut known))
        });
        let Some(found) = next.flatten() else {
            if !forms.is_empty() {
                parser.diagnostics.append(&mut forms);
                let place = |it: &Diagnostic| it.spans.first().map_or(0, |span| span.start);
                parser.diagnostics.sort_by_key(place);
            }
            return (parser, program);
        };
        let span = view.span_of(&found.at);
        // The text of a comment or of a string in the form has no errors of its own.
        errors.retain(|it| {
            let is_in = |at: &crate::diagnostics::DiagnosticSpan| {
                span.start <= at.start && at.end <= span.end
            };
            !(found.becomes.is_empty() && it.spans.first().is_some_and(is_in))
        });
        forms.push(diagnostic(&view, &found, file, &mut edited));
        if found.is_last {
            forms.extend(parser.diagnostics.drain(..).filter(|it| {
                let at = it.spans.first();
                at.is_some_and(|at| at.end <= span.start && at.start < span.start)
            }));
            let place = |it: &Diagnostic| it.spans.first().map_or(0, |at| at.start);
            forms.sort_by_key(place);
            parser.diagnostics = forms;
            return (parser, program);
        }
        tokens = with_form(&view, &found);
    }
}

/// Errors about the meaning of a text that has the form of Liyana: a name that is there twice,
/// or an attribute that does not exist.
const ERRORS_OF_MEANING: [&str; 4] = ["E1111", "E1245", "E1252", "E1376"];

/// The first form at the place of an error. `known` has the ones that were there before: the
/// parser did not accept what they became, so they would come again and again.
fn find(view: &View, errors: &[Diagnostic], known: &mut BTreeSet<(usize, &str)>) -> Option<Found> {
    let is_of_meaning = |it: &Diagnostic| ERRORS_OF_MEANING.contains(&it.code.as_str());
    let errors = errors.iter().filter(|it| it.is_error());
    for error in errors.filter(|it| !is_of_meaning(it)) {
        let Some(at) = error.spans.first() else {
            continue;
        };
        // The tokens that a form became are not in the order of the file.
        let mut tokens = view.tokens.iter();
        let is_there = |token: &Token| token.span.start == at.start && token.span.end >= at.end;
        let i = tokens.position(is_there).unwrap_or_else(|| {
            let mut tokens = view.tokens.iter();
            let is_after = |token: &Token| token.span.start >= at.start;
            tokens.position(is_after).unwrap_or(view.tokens.len())
        });
        for (name, find) in FORMS.iter().copied().flatten() {
            let Some(found) = find(view, i, &error.code) else {
                continue;
            };
            if known.insert((view.span_of(&found.at).start, *name)) {
                return Some(found);
            }
        }
    }
    None
}

fn diagnostic(view: &View, found: &Found, file: &str, edited: &mut Vec<Span>) -> Diagnostic {
    let span = view.span_of(&found.at);
    let mut diagnostic = Diagnostic::error("E1325", found.message.as_str(), file, span);
    if let Some(help) = &found.help {
        diagnostic = diagnostic.with_help(help.as_str());
    }
    let place = found.place.unwrap_or(span);
    // Two edits of one text cannot both be right.
    let is_free = |it: &Span| it.end <= place.start || place.end <= it.start;
    let Some(confidence) = found.fix.filter(|_| edited.iter().all(is_free)) else {
        return diagnostic;
    };
    let texts = found.becomes.iter().map(|part| match part {
        Part::Text(text) => text.as_str(),
        Part::Tokens(range) => view.text(range.clone()),
    });
    let replacement = (found.replacement.clone()).unwrap_or_else(|| texts.collect());
    let shown = match replacement.trim() {
        "" => "remove it".to_string(),
        shown => format!("write `{shown}`"),
    };
    edited.push(place);
    let diagnostic = diagnostic.with_fix(SuggestedFix {
        message: shown,
        replacement: Some(replacement),
        start: Some(place.start),
        end: Some(place.end),
        confidence,
    });
    match &found.import {
        Some(module) => {
            let fix = crate::import_fix::import_fix(view.source, module);
            diagnostic.with_fix(SuggestedFix { confidence, ..fix })
        }
        None => diagnostic,
    }
}

/// The tokens with what the form becomes. A new token has the place of the form.
fn with_form(view: &View, found: &Found) -> Vec<Token> {
    let place = view.span_of(&found.at);
    let mut becomes = Vec::new();
    // A token that goes on after the new ones must not have an earlier place.
    let mut last = place.start;
    for part in &found.becomes {
        match part {
            Part::Tokens(range) => {
                becomes.extend_from_slice(&view.tokens[range.clone()]);
                last = view.span_of(range).end;
            }
            Part::Text(text) => {
                let (mut new, _) = lex(text, "");
                new.retain(|it| it.kind != TokenKind::Eof);
                let next = Span::new(last, last.max(place.end));
                new.iter_mut().for_each(|it| it.span = next);
                becomes.append(&mut new);
            }
        }
    }
    let mut tokens = view.tokens.to_vec();
    tokens.splice(found.at.clone(), becomes);
    tokens
}
