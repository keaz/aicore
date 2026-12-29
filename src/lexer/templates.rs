//! Where an f-string ends, and where the code between its braces is.
//!
//! The code between `{` and `}` is code of the program: strings, chars, comments and other
//! f-strings in it can have quotes and braces of their own. A string in it can also stand
//! between `\"`, as in `f"{pad(\"-\")}"`, for a writer who takes the whole f-string for one
//! string. Outside of the braces `\"` is a quote of the text, as in each string.

use std::ops::Range;

use super::{Lexer, Token, TokenKind};
use crate::diagnostics::Diagnostic;
use crate::span::Span;

/// `{` without a `}` could take the rest of a file. No written expression is longer.
const MAX_LINE_BREAKS: usize = 50;

/// The f-strings that can be inside of each other.
const MAX_NESTED: usize = 50;

const LET_FIRST: &str = "bind the value with `let` first, and write its name between the braces";

/// Why an f-string is wrong. The places are in the scanned text.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fault {
    at: Range<usize>,
    kind: FaultKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FaultKind {
    /// No `}`.
    Open,
    /// The expression goes over more than one line.
    LineBreak,
    /// `//` hides the `}`.
    Comment,
    /// A string starts with `\"` and has no `\"` at its end.
    OpenString,
    /// `\\` in a string between `\"`: one backslash, or the start of `\\n`?
    Backslash,
    /// More than [`MAX_NESTED`] f-strings.
    Nested,
    /// `r\"..\"` or `\"\"\"..\"\"\"`.
    SpecialString,
}

impl Fault {
    /// `offset` is the place of the scanned text in the file.
    fn diagnostic(&self, file: &str, offset: usize) -> Diagnostic {
        let (message, helps): (&str, &[&str]) = match self.kind {
            FaultKind::Open => (
                "unterminated interpolation expression",
                &["close the expression with `}`, or write `{{` for a brace of the text"],
            ),
            FaultKind::LineBreak => (
                "an expression in an f-string cannot go over more than one line",
                &[LET_FIRST],
            ),
            FaultKind::Comment => (
                "a `//` comment in an f-string hides the end of the expression",
                &["write the comment outside of the f-string"],
            ),
            FaultKind::OpenString => (
                "the string that starts with `\\\"` has no `\\\"` at its end",
                &["a string between the braces can have plain quotes: `f\"{pad(\"-\")}\"`"],
            ),
            FaultKind::Backslash => (
                "`\\\\` in a string between `\\\"` can mean one backslash or two",
                &[
                    "take plain quotes for this string: `f\"{pad(\"\\\\\")}\"` has one backslash",
                    LET_FIRST,
                ],
            ),
            FaultKind::Nested => ("too many f-strings inside of each other", &[LET_FIRST]),
            FaultKind::SpecialString => (
                "a raw or multiline string between the braces of an f-string needs plain quotes",
                &[
                    "write `r\"..\"` or `\"\"\"..\"\"\"` without `\\`",
                    LET_FIRST,
                ],
            ),
        };
        let span = Span::new(offset + self.at.start, offset + self.at.end);
        let error = Diagnostic::error("E1001", message, file, span);
        helps
            .iter()
            .fold(error, |error, help| error.with_help(*help))
    }
}

/// What the scan is in, from the outside to the inside.
#[derive(Debug, Clone, Copy)]
enum Open {
    /// The text of an f-string that starts at `start`. With `escaped`, `\"` ends it.
    Text { start: usize, escaped: bool },
    /// The code after the `{` at `start`, in `depth` more braces.
    Code { start: usize, depth: usize },
}

/// The scan cannot go on.
struct Stopped(Fault);

struct Scan<'t> {
    text: &'t [u8],
    at: usize,
    open: Vec<Open>,
    /// The first fault that does not hide the end.
    fault: Option<Fault>,
    line_breaks: usize,
}

impl<'t> Scan<'t> {
    fn new(text: &'t str, at: usize, open: Open) -> Self {
        Self {
            text: text.as_bytes(),
            at,
            open: vec![open],
            fault: None,
            line_breaks: 0,
        }
    }

    /// The place of the quote or the brace that ends the outermost part.
    fn run(&mut self) -> Result<usize, Stopped> {
        loop {
            let Some(open) = self.open.last().copied() else {
                unreachable!("the scan ends with its outermost part");
            };
            let closed_at = match open {
                Open::Text { start, escaped } => self.text(start, escaped)?,
                Open::Code { .. } => self.code()?,
            };
            if let Some(end) = closed_at {
                self.open.pop();
                if self.open.is_empty() {
                    return Ok(end);
                }
            }
        }
    }

    fn has(&self, word: &str) -> bool {
        self.text[self.at.min(self.text.len())..].starts_with(word.as_bytes())
    }

    /// Notes a fault that does not hide the end of the f-string.
    fn note(&mut self, at: Range<usize>, kind: FaultKind) {
        self.fault.get_or_insert(Fault { at, kind });
    }

    fn stopped<T>(&mut self, at: usize, kind: FaultKind) -> Result<T, Stopped> {
        let at = at..self.at.min(self.text.len()).max(at);
        let fault = Fault { at, kind };
        // Behind a `{` without `}`, a line break says nothing.
        let first = self.fault.take();
        let first = first.filter(|first| first.kind != FaultKind::LineBreak);
        Err(Stopped(first.unwrap_or(fault)))
    }

    /// The text ends inside of an expression.
    fn never_closed<T>(&mut self) -> Result<T, Stopped> {
        let mut parts = self.open.iter().rev();
        let brace = parts.find_map(|open| match open {
            Open::Code { start, .. } => Some(*start),
            Open::Text { .. } => None,
        });
        self.stopped(brace.unwrap_or(0), FaultKind::Open)
    }

    /// One step in the text of an f-string, or the place of the quote that ends it.
    fn text(&mut self, start: usize, escaped: bool) -> Result<Option<usize>, Stopped> {
        let at = self.at;
        match self.text.get(at) {
            None | Some(b'\n') => return self.never_closed(),
            Some(b'"') if escaped => return self.stopped(start, FaultKind::OpenString),
            Some(b'"') => {
                self.at += 1;
                return Ok(Some(at));
            }
            Some(b'\\') if escaped && self.has("\\\"") => {
                self.at += 2;
                return Ok(Some(at));
            }
            Some(b'\\') => self.escape(escaped),
            Some(b'{') if self.has("{{") => self.at += 2,
            Some(b'{') => {
                self.at += 1;
                self.open.push(Open::Code {
                    start: at,
                    depth: 0,
                });
            }
            Some(_) => self.at += 1,
        }
        Ok(None)
    }

    /// Goes behind an escape. `escaped` says that it is between `\"`.
    fn escape(&mut self, escaped: bool) {
        if escaped && self.has("\\\\") {
            self.note(self.at..self.at + 2, FaultKind::Backslash);
        }
        if !self.has("\\u{") {
            self.at += 2;
            return;
        }
        self.at += 3;
        while self.text.get(self.at).is_some_and(u8::is_ascii_hexdigit) {
            self.at += 1;
        }
        if self.has("}") {
            self.at += 1;
        }
    }

    /// One step in the code, or the place of the `}` that ends it.
    fn code(&mut self) -> Result<Option<usize>, Stopped> {
        let at = self.at;
        let Some(&byte) = self.text.get(at) else {
            return self.never_closed();
        };
        match byte {
            b'\n' => {
                self.at += 1;
                self.line_break(at)?;
            }
            b'"' if self.has("\"\"\"") => self.long(3, "\"\"\"", true)?,
            b'"' => self.string()?,
            b'\\' if self.has("\\\"\\\"\\\"") => self.special(6, "\\\"\\\"\\\"")?,
            b'\\' if self.has("\\\"") => self.escaped_string()?,
            b'\'' => self.char_or_label(),
            b'f' | b'$' if self.text.get(at + 1) == Some(&b'"') => {
                self.at += 2;
                self.nested(at, false)?;
            }
            b'f' | b'$' if self.text[at + 1..].starts_with(b"\\\"") => {
                self.at += 3;
                self.nested(at, true)?;
            }
            b'r' if self.raw_string()? => {}
            b'/' if self.has("//") => {
                self.at += 2;
                return self.stopped(at, FaultKind::Comment);
            }
            b'/' if self.has("/*") => self.comment()?,
            b'{' | b'}' => {
                let Some(Open::Code { depth, .. }) = self.open.last_mut() else {
                    unreachable!("the scan is in code");
                };
                self.at += 1;
                match (byte, *depth) {
                    (b'{', _) => *depth += 1,
                    (_, 0) => return Ok(Some(at)),
                    _ => *depth -= 1,
                }
            }
            // The `f` at the end of a name starts no f-string.
            byte if is_word(byte) => {
                while self.text.get(self.at).copied().is_some_and(is_word) {
                    self.at += 1;
                }
            }
            _ => self.at += 1,
        }
        Ok(None)
    }

    /// An f-string in the code.
    fn nested(&mut self, start: usize, escaped: bool) -> Result<(), Stopped> {
        self.open.push(Open::Text { start, escaped });
        // Between two of them is the code of the outer one.
        match self.open.len() > 2 * MAX_NESTED {
            true => self.stopped(start, FaultKind::Nested),
            false => Ok(()),
        }
    }

    fn line_break(&mut self, at: usize) -> Result<(), Stopped> {
        self.note(at..at + 1, FaultKind::LineBreak);
        self.line_breaks += 1;
        match self.line_breaks > MAX_LINE_BREAKS {
            true => self.never_closed(),
            false => Ok(()),
        }
    }

    /// Goes behind a part that can have line breaks: `start` bytes, and all up to `end`.
    fn long(&mut self, start: usize, end: &str, has_escapes: bool) -> Result<(), Stopped> {
        self.at += start;
        while !self.has(end) {
            match self.text.get(self.at) {
                None => return self.never_closed(),
                Some(b'\n') => {
                    self.line_break(self.at)?;
                    self.at += 1;
                }
                Some(b'\\') if has_escapes => self.at += 2,
                Some(_) => self.at += 1,
            }
        }
        self.at += end.len();
        Ok(())
    }

    /// `".."`.
    fn string(&mut self) -> Result<(), Stopped> {
        self.at += 1;
        loop {
            match self.text.get(self.at) {
                None | Some(b'\n') => return self.never_closed(),
                Some(b'"') => break,
                Some(b'\\') => self.escape(false),
                Some(_) => self.at += 1,
            }
        }
        self.at += 1;
        Ok(())
    }

    /// `\"..\"`.
    fn escaped_string(&mut self) -> Result<(), Stopped> {
        let start = self.at;
        self.at += 2;
        while !self.has("\\\"") {
            match self.text.get(self.at) {
                None | Some(b'\n' | b'"') => return self.stopped(start, FaultKind::OpenString),
                Some(b'\\') => self.escape(true),
                Some(_) => self.at += 1,
            }
        }
        self.at += 2;
        Ok(())
    }

    /// A raw or multiline string between `\"`, which starts here with `len` bytes.
    fn special(&mut self, len: usize, end: &str) -> Result<(), Stopped> {
        self.note(self.at..self.at + len, FaultKind::SpecialString);
        self.long(len, end, false)
    }

    /// Whether a raw string starts here. Then the scan goes behind it.
    fn raw_string(&mut self) -> Result<bool, Stopped> {
        let rest = &self.text[self.at + 1..];
        let hashes = rest.iter().take_while(|byte| **byte == b'#').count();
        let quote = &rest[hashes..];
        let end = "#".repeat(hashes);
        if quote.starts_with(b"\"") {
            self.long(hashes + 2, &format!("\"{end}"), false)?;
            return Ok(true);
        }
        if quote.starts_with(b"\\\"") {
            self.special(hashes + 3, &format!("\\\"{end}"))?;
            return Ok(true);
        }
        Ok(false)
    }

    /// The same as `Lexer::lex_char`.
    fn char_or_label(&mut self) {
        self.at += 1;
        let rest = &self.text[self.at.min(self.text.len())..];
        let word = rest.iter().take_while(|byte| is_word(**byte)).count();
        let starts_name = rest.first().is_some_and(|byte| !byte.is_ascii_digit());
        if word > 0 && starts_name && rest.get(word) != Some(&b'\'') {
            self.at += word;
            return;
        }
        match rest.first() {
            Some(b'\\') => self.escape(false),
            Some(b'\'' | b'\n') | None => {}
            Some(_) => self.at += 1,
        }
        while self
            .text
            .get(self.at)
            .is_some_and(|byte| !b"'\n".contains(byte))
        {
            self.at += 1;
        }
        if self.has("'") {
            self.at += 1;
        }
    }

    /// `/* .. */` with the comments in it.
    fn comment(&mut self) -> Result<(), Stopped> {
        let mut depth = 0usize;
        loop {
            if self.has("/*") {
                depth += 1;
                self.at += 2;
            } else if self.has("*/") {
                depth -= 1;
                self.at += 2;
                if depth == 0 {
                    return Ok(());
                }
            } else {
                match self.text.get(self.at) {
                    None => return self.never_closed(),
                    Some(b'\n') => {
                        self.line_break(self.at)?;
                        self.at += 1;
                    }
                    Some(_) => self.at += 1,
                }
            }
        }
    }
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The places of the expressions in `raw`, the text of a [`TokenKind::Template`].
pub fn template_expressions(raw: &str) -> Vec<Range<usize>> {
    let mut scan = Scan::new(
        raw,
        0,
        Open::Text {
            start: 0,
            escaped: false,
        },
    );
    let mut found = Vec::new();
    while scan.at < raw.len() {
        let was_open = scan.open.len();
        if scan.text(0, false).is_err() {
            break;
        }
        if scan.open.len() > was_open {
            scan.open.pop();
            let start = scan.at;
            let Some(end) = end_of_expression(raw, start) else {
                break;
            };
            found.push(start..end);
            scan.at = end + 1;
        }
    }
    found
}

/// The place of the `}` that ends the expression at `start` in the text of an f-string.
pub(crate) fn end_of_expression(raw: &str, start: usize) -> Option<usize> {
    let open = Open::Code {
        start: start.saturating_sub(1),
        depth: 0,
    };
    Scan::new(raw, start, open).run().ok()
}

/// Where the text of an f-string token starts in it: behind `f"` or, in an expression of
/// another f-string, behind `f\"`.
pub(crate) fn template_text_start(token: Span, raw: &str) -> usize {
    let quotes = (token.end - token.start).saturating_sub(raw.len() + 1);
    1 + quotes / 2
}

/// Lexes an expression of an f-string, where a string can stand between `\"`.
pub fn lex_template_expression(source: &str, file: &str) -> (Vec<Token>, Vec<Diagnostic>) {
    let mut lexer = Lexer::new(source, file);
    lexer.in_template = true;
    lexer.run();
    (lexer.tokens, lexer.diagnostics)
}

/// The tokens of all expressions in the f-string `token` of `source`, also those of an
/// f-string in an expression, with their places in `source`.
pub(crate) fn tokens_in_template(source: &str, token: &Token) -> Vec<Token> {
    let mut found = Vec::new();
    let mut left = vec![token.clone()];
    while let Some(token) = left.pop() {
        let TokenKind::Template(raw) = &token.kind else {
            continue;
        };
        let text = token.span.start + template_text_start(token.span, raw);
        for expression in template_expressions(raw) {
            let offset = text + expression.start;
            let code = source.get(offset..text + expression.end).unwrap_or("");
            for mut token in lex_template_expression(code, "").0 {
                token.span = Span::new(token.span.start + offset, token.span.end + offset);
                match token.kind {
                    TokenKind::Eof => {}
                    TokenKind::Template(_) => left.push(token),
                    _ => found.push(token),
                }
            }
        }
    }
    found.sort_by_key(|token| token.span.start);
    found
}

impl Lexer<'_> {
    /// Whether `\"` is `skip` bytes from here, in an expression of an f-string.
    pub(super) fn at_escaped_quote(&self, skip: usize) -> bool {
        self.in_template && self.source[self.offset + skip..].starts_with("\\\"")
    }

    pub(super) fn lex_template_string(&mut self) {
        let start = self.offset;
        let escaped = self.at_escaped_quote(1);
        let quote = if escaped { 2 } else { 1 };
        let text = start + 1 + quote;
        let rest = &self.source[text..];
        let mut scan = Scan::new(rest, 0, Open::Text { start: 0, escaped });
        let (end, fault) = match scan.run() {
            Ok(end) => (Some(end), scan.fault),
            Err(Stopped(fault)) => (first_quote(rest), Some(fault)),
        };
        let Some(end) = end else {
            self.offset = text + rest.find('\n').unwrap_or(rest.len());
            self.error(
                "E0006",
                "unterminated template string literal",
                Span::new(start, self.offset),
            );
            return;
        };
        self.offset = text + end + quote;
        let span = Span::new(start, self.offset);
        let Some(mut fault) = fault else {
            self.push(TokenKind::Template(rest[..end].to_string()), span);
            return;
        };
        fault.at.end = fault.at.end.min(end.max(fault.at.start + 1));
        self.diagnostics.push(fault.diagnostic(self.file, text));
        // The code around the f-string is right, as far as the lexer knows.
        self.push(TokenKind::String(String::new()), span);
    }

    /// `\"..\"` in an expression of an f-string.
    pub(super) fn lex_escaped_string(&mut self) {
        let start = self.offset;
        self.offset += 2;
        let mut out = String::new();
        while !self.at_escaped_quote(0) {
            match self.peek() {
                None => {
                    self.error(
                        "E0006",
                        "unterminated string literal",
                        Span::new(start, self.offset),
                    );
                    return;
                }
                Some('\\') => {
                    self.bump();
                    out.extend(self.lex_escape_sequence());
                }
                Some(c) => {
                    self.bump();
                    out.push(c);
                }
            }
        }
        self.offset += 2;
        self.push(TokenKind::String(out), Span::new(start, self.offset));
    }
}

/// The first quote of the line that is not `\"`: the end of an f-string whose braces do not
/// say where it is.
fn first_quote(text: &str) -> Option<usize> {
    let mut at = 0;
    let text = text.as_bytes();
    loop {
        match text.get(at)? {
            b'\n' => return None,
            b'"' => return Some(at),
            b'\\' => at += 2,
            _ => at += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::recorded::lex;
    use super::super::{Token, TokenKind};
    use super::{template_expressions, tokens_in_template};

    fn template(source: &str) -> (Token, String) {
        let (tokens, diagnostics) = lex(source, "test.aic");
        assert!(diagnostics.is_empty(), "{source}: {diagnostics:#?}");
        let TokenKind::Template(raw) = tokens[0].kind.clone() else {
            panic!("{source}: {tokens:#?}");
        };
        assert_eq!(tokens[0].span.end, source.len(), "{source}");
        (tokens[0].clone(), raw)
    }

    #[test]
    fn the_code_between_braces_has_its_own_quotes_and_braces() {
        for (source, expected) in [
            (r#"f"a {x} {{b}} \{c\} \u{41} {y}""#, vec!["x", "y"]),
            (
                r#"f"{pad("-", 3)}{pad("}")}""#,
                vec![r#"pad("-", 3)"#, r#"pad("}")"#],
            ),
            (r#"$"{pad(\"-\", "}")}""#, vec![r#"pad(\"-\", "}")"#]),
            (
                r#"f"\"{f"{x}"}\"{f\"{"}"}\"}""#,
                vec![r#"f"{x}""#, r#"f\"{"}"}\""#],
            ),
            (
                r##"f"{a('"', '}', '\'', r#""}"#, """"}""")}""##,
                vec![r##"a('"', '}', '\'', r#""}"#, """"}""")"##],
            ),
            (
                r#"f"{ /* } " */ x }{{ {y} }}""#,
                vec![r#" /* } " */ x "#, "y"],
            ),
            (
                r#"f"{ {'l: loop { break 'l 1 }} }""#,
                vec![" {'l: loop { break 'l 1 }} "],
            ),
            (r#"f"{buf}{""}{\"\"}é""#, vec!["buf", r#""""#, r#"\"\""#]),
            (
                r#"f"{r}{f}{if a { "}" } else { "{" }}""#,
                vec!["r", "f", r#"if a { "}" } else { "{" }"#],
            ),
        ] {
            let (_, raw) = template(source);
            let found = template_expressions(&raw);
            let found: Vec<_> = found.into_iter().map(|at| &raw[at]).collect();
            assert_eq!(found, expected, "{source}");
        }
    }

    #[test]
    fn a_string_between_escaped_quotes_has_the_escapes_of_a_string() {
        let source = r#"f"{pad(\"\ta\u{42}'{\", "b\"c")}""#;
        let (token, _) = template(source);
        let strings = tokens_in_template(source, &token).into_iter();
        let strings = strings.filter_map(|token| match token.kind {
            TokenKind::String(text) => Some((text, &source[token.span.start..token.span.end])),
            _ => None,
        });
        let strings: Vec<_> = strings.collect();
        let expected = [
            ("\taB'{".to_string(), r#"\"\ta\u{42}'{\""#),
            ("b\"c".to_string(), r#""b\"c""#),
        ];
        assert_eq!(strings, expected);
    }

    #[test]
    fn names_in_nested_f_strings_have_their_places() {
        let source = r#"f"é {f\"{f"{one}"} {two}\"} {"one"} {one}""#;
        let (token, _) = template(source);
        let tokens = tokens_in_template(source, &token);
        let names = tokens.iter().filter_map(|token| match &token.kind {
            TokenKind::Ident(name) => Some((name.as_str(), token.span.start)),
            _ => None,
        });
        let places = |name: &str| {
            source
                .match_indices(name)
                .map(|(at, _)| at)
                .collect::<Vec<_>>()
        };
        let (one, two) = (places("one"), places("two"));
        assert_eq!(
            names.collect::<Vec<_>>(),
            [("one", one[0]), ("two", two[0]), ("one", one[2])]
        );
    }

    /// Checks the first error of `source`, and gives the number of errors and the tokens.
    fn first_error(source: &str, message: &str, place: &str) -> (usize, Vec<Token>) {
        let (tokens, diagnostics) = lex(source, "test.aic");
        let first = &diagnostics[0];
        assert_eq!(first.code, "E1001", "{source}: {diagnostics:#?}");
        assert!(first.message.contains(message), "{source}: {first:#?}");
        assert!(!first.help.is_empty(), "{source}");
        let at = &source[first.spans[0].start..first.spans[0].end];
        assert!(at.starts_with(place), "{source}: {at}");
        (diagnostics.len(), tokens)
    }

    #[test]
    fn a_form_without_support_has_one_error_of_its_own() {
        const RAW: &str = "a raw or multiline string";
        const LINES: &str = "cannot go over more than one line";
        let nested = format!("{}x{}", "f\"{".repeat(60), "}\"".repeat(60));
        for (source, message, place) in [
            (r#"f"a {b""#, "unterminated interpolation", "{b"),
            (r#"f"{pad(\"\\n\")}""#, r"`\\` in a string", r"\\"),
            (r#"f"{f\"\\n\"}""#, r"`\\` in a string", r"\\"),
            (r#"f"{pad(r\"a\")}""#, RAW, r#"r\""#),
            (r##"f"{pad(r#\"a\"#)}""##, RAW, r##"r#\""##),
            (r#"f"{pad(\"\"\"a\"\"\")}""#, RAW, r#"\"\"\""#),
            ("f\"{pad(\n1)}\"", LINES, "\n"),
            ("f\"{pad(\"\"\"a\nb\"\"\")}\"", LINES, "\n"),
            ("f\"{x /* a\nb */}\"", LINES, "\n"),
            (r#"f"{x // c}""#, "a `//` comment in an f-string", "/"),
        ] {
            let source = format!("{source}; let y = 1;");
            let (errors, tokens) = first_error(&source, message, place);
            assert_eq!(errors, 1, "{source}");
            assert_eq!(tokens[1].kind, TokenKind::Semi, "{source}: {tokens:#?}");
        }
        // The end of these is a guess.
        for (source, message, place) in [
            (r#"f"{f"{b"}""#, "unterminated interpolation", "{"),
            (r#"f"{pad("-)}""#, "unterminated interpolation", r#"{pad("#),
            (r#"f"{pad(\"-)}""#, r#"starts with `\"` has no"#, r#"\"-)}"#),
            (&nested, "too many f-strings", "f"),
        ] {
            first_error(source, message, place);
        }
        let open = lex("f\"a {b\nc\"", "test.aic").1;
        assert_eq!(open[0].code, "E0006", "{open:#?}");
    }
}
