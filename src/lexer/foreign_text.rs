//! Text in the quotes of another language: `'abc'`, `'''abc'''`, `f'{x}'` and
//! `` `abc ${x}` ``.
//!
//! The error has a fix with a string of this language, and the parser gets the tokens of
//! that string. So it reports nothing about the text itself.

use super::{lex, Lexer, TokenKind};
use crate::diagnostics::{Confidence, Diagnostic, SuggestedFix};
use crate::span::Span;

const ONE_CHARACTER: &str = "char literal must contain exactly one Unicode codepoint";

impl Lexer<'_> {
    /// Whether the name with `len` bytes after a `'` is the start of a text such as
    /// `'hello world'`, and not a label.
    pub(super) fn is_quoted_text(&self, len: usize) -> bool {
        let of_label =
            |kind: &TokenKind| matches!(kind, TokenKind::KwBreak | TokenKind::KwContinue);
        if self
            .tokens
            .last()
            .is_some_and(|token| of_label(&token.kind))
        {
            return false;
        }
        let rest = self.source[self.offset + len..].lines().next();
        let rest = rest.unwrap_or_default();
        if !rest.contains('\'') || self.is_lifetime(rest) {
            return false;
        }
        // The offset is after the `'`.
        if self.text_prefix(self.offset - 1).is_some() {
            return true;
        }
        let after = rest.trim_start();
        let is_block = after
            .strip_prefix(':')
            .is_some_and(|it| it.trim_start().starts_with('{'));
        let after = after.trim_start_matches(':').trim_start();
        let mut loops = ["loop", "while", "for"].iter();
        !is_block && !loops.any(|it| after.starts_with(it))
    }

    /// Whether the name after a `'` is the lifetime of `&'a T` or `<'a, 'b: 'a>` in Rust.
    /// `rest` is the text after the name.
    fn is_lifetime(&self, rest: &str) -> bool {
        let mut before = self.tokens.iter().rev();
        let Some(last) = before.next() else {
            return false;
        };
        // The offset is after the `'`.
        let touches = last.span.end + 1 == self.offset;
        let is_in_list = rest.trim_start().starts_with([',', '>', ':', '+']);
        match last.kind {
            TokenKind::Ampersand => touches,
            TokenKind::Lt => touches && is_in_list,
            TokenKind::Comma | TokenKind::Colon | TokenKind::Plus => {
                let is_after_one =
                    matches!(before.next(), Some(it) if matches!(it.kind, TokenKind::Label(_)));
                is_after_one && is_in_list
            }
            _ => false,
        }
    }

    /// The letter before a quote at `start`, `f'{x}'` or `r'\d'`. It is a name for the
    /// lexer.
    fn text_prefix(&self, start: usize) -> Option<String> {
        let last = self.tokens.last().filter(|it| it.span.end == start)?;
        match &last.kind {
            TokenKind::Ident(name) if name == "f" || name == "r" => Some(name.clone()),
            _ => None,
        }
    }

    /// Reports the text in single quotes from `start` on, and reads to its end.
    pub(super) fn report_quoted_text(&mut self, start: usize) {
        let rest = &self.source[start..];
        let quote = if rest.starts_with("'''") { "'''" } else { "'" };
        let line = rest[quote.len()..].lines().next().unwrap_or_default();
        let place = match quote {
            "'" => line,
            _ => &rest[quote.len()..],
        };
        let Some(len) = end_of_text(place, quote) else {
            let end = start + quote.len() + line.len();
            self.offset = end;
            self.error("E0008", ONE_CHARACTER, Span::new(start, end));
            return;
        };
        let text = &place[..len];
        self.offset = start + 2 * quote.len() + len;
        let prefix = self.text_prefix(start).unwrap_or_default();
        let start = start - prefix.len();
        if !prefix.is_empty() {
            self.tokens.pop();
        }
        let quote = quote.replace('\'', "\"");
        let text = match prefix.as_str() {
            "r" => text.to_string(),
            _ => with_escaped_quotes(text, '\''),
        };
        let replacement = format!("{prefix}{quote}{text}{quote}");
        let help = "a text has double quotes: `\"abc\"`";
        self.report_text(start, "E0008", ONE_CHARACTER, help, Some(replacement));
    }

    /// Reports the text between two `` ` `` at the offset. `false`: there is none.
    pub(super) fn report_backtick_text(&mut self) -> bool {
        let start = self.offset;
        let rest = &self.source[start + 1..];
        let Some(len) = end_of_text(rest, "`").filter(|len| *len > 0) else {
            return false;
        };
        let text = &rest[..len];
        self.offset = start + len + 2;
        let replacement = match (text.contains('\n'), text.contains("${")) {
            (true, _) => None,
            (false, false) => Some(format!("\"{}\"", with_escaped_quotes(text, '`'))),
            (false, true) => template(text).map(|it| format!("f\"{it}\"")),
        };
        let help = match replacement {
            Some(_) => "a text has double quotes: `\"abc\"`, or `f\"a {b}\"` with a value in it",
            None => "a text on several lines is between `\"\"\"` and `\"\"\"`",
        };
        self.report_text(
            start,
            "E0001",
            "unexpected character '`'",
            help,
            replacement,
        );
        true
    }

    /// Reports the text from `start` to the offset, and goes on as if it was `replacement`.
    fn report_text(
        &mut self,
        start: usize,
        code: &str,
        message: &str,
        help: &str,
        replacement: Option<String>,
    ) {
        let span = Span::new(start, self.offset);
        let mut error = Diagnostic::error(code, message, self.file, span).with_help(help);
        let mut kind = TokenKind::String(String::new());
        if let Some(replacement) = replacement {
            let (mut tokens, errors) = lex(&replacement, self.file);
            // An escape can have another meaning, or none.
            let is_certain = errors.is_empty() && tokens.len() == 2 && !replacement.contains('\\');
            if errors.is_empty() && tokens.len() == 2 {
                kind = tokens.swap_remove(0).kind;
            }
            error = error.with_fix(SuggestedFix {
                message: format!("write `{replacement}`"),
                replacement: Some(replacement),
                start: Some(span.start),
                end: Some(span.end),
                confidence: Confidence::certain_if(is_certain),
            });
        }
        self.diagnostics.push(error);
        self.push(kind, span);
    }
}

/// The bytes before the first `quote` that has no `\` in front.
fn end_of_text(text: &str, quote: &str) -> Option<usize> {
    let mut at = 0;
    while let Some(ch) = text[at..].chars().next() {
        if text[at..].starts_with(quote) {
            return Some(at);
        }
        at += ch.len_utf8();
        if ch == '\\' {
            at += text[at..].chars().next().map_or(0, char::len_utf8);
        }
    }
    None
}

/// The text for double quotes: `"` needs a `\` there, and `quote` does not.
fn with_escaped_quotes(text: &str, quote: char) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next() {
                Some(next) if next == quote => result.push(next),
                next => {
                    result.push(ch);
                    result.extend(next);
                }
            },
            '"' => result.push_str("\\\""),
            _ => result.push(ch),
        }
    }
    result
}

/// `a {b}` for `a ${b}`.
fn template(text: &str) -> Option<String> {
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        result.push_str(&with_braces(&rest[..at]));
        let inner = &rest[at + 2..];
        let mut depth = 1;
        let end = inner.char_indices().find(|(_, ch)| {
            match ch {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            depth == 0
        });
        let (end, _) = end?;
        result.push_str(&format!("{{{}}}", inner[..end].trim()));
        rest = &inner[end + 1..];
    }
    result.push_str(&with_braces(rest));
    Some(result)
}

fn with_braces(text: &str) -> String {
    let text = with_escaped_quotes(text, '`');
    text.replace('{', "\\{").replace('}', "\\}")
}

#[cfg(test)]
mod tests {
    use super::super::recorded::lex;
    use super::*;

    #[test]
    fn a_text_in_other_quotes_gets_double_quotes() {
        use Confidence::{Certain, Guess};
        for (source, fixed, confidence) in [
            ("'abc'", "\"abc\"", Certain),
            ("'hello world'", "\"hello world\"", Certain),
            ("''", "\"\"", Certain),
            ("'say \"hi\"'", "\"say \\\"hi\\\"\"", Guess),
            ("'it\\'s'", "\"it's\"", Certain),
            ("'''abc'''", "\"\"\"abc\"\"\"", Certain),
            ("f'a {b}'", "f\"a {b}\"", Certain),
            ("r'abc'", "r\"abc\"", Certain),
            ("`abc`", "\"abc\"", Certain),
            ("`a ${b} c`", "f\"a {b} c\"", Certain),
            ("`a ${ b + 1 }`", "f\"a {b + 1}\"", Certain),
            ("`{a} ${b}`", "f\"\\{a\\} {b}\"", Guess),
        ] {
            let source = format!("let a = {source};");
            let (tokens, errors) = lex(&source, "test.liy");
            let [error] = &errors[..] else {
                panic!("{source}: {errors:#?}");
            };
            let [fix] = &error.suggested_fixes[..] else {
                panic!("{source}: {error:#?}");
            };
            assert_eq!(fix.replacement.as_deref(), Some(fixed), "{source}");
            assert_eq!(fix.confidence, confidence, "{source}");
            let place = (fix.start, fix.end);
            assert_eq!(place, (Some(8), Some(source.len() - 1)), "{source}");
            let with_fix = lex(&format!("let a = {fixed};"), "test.liy").0;
            let kinds = |tokens: &[super::super::Token]| -> Vec<TokenKind> {
                tokens.iter().map(|it| it.kind.clone()).collect()
            };
            assert_eq!(kinds(&tokens), kinds(&with_fix), "{source}");
        }
    }

    #[test]
    fn labels_and_open_quotes_stay_as_they_are() {
        for source in [
            "'a: loop { 'b: while x { break 'a; } }",
            "'a: loop { break 'a 'x'; }",
            "'a : for x in v { continue 'a; }",
            "fn f<'a, 'b: 'a, T>(x: &'a T, y: &'b mut T) -> R<'a> { 'x' }",
        ] {
            let (_, errors) = lex(source, "test.liy");
            assert!(errors.is_empty(), "{source}: {errors:#?}");
        }
        for (source, code) in [
            ("a + `b", "E0001"),
            ("a `` b", "E0001"),
            ("`a\nb`", "E0001"),
        ] {
            let (_, errors) = lex(source, "test.liy");
            assert_eq!(errors[0].code, code, "{source}");
            assert!(errors[0].suggested_fixes.is_empty(), "{source}");
        }
    }
}
