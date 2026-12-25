//! Where the language server finds the declaration of a module.

use crate::lexer::{lex, TokenKind};
use crate::span::Span;

/// The `module` line of a file with the text `text`. It is the start of the file when
/// there is none.
pub(super) fn declaration(text: &str) -> Span {
    let (tokens, _) = lex(text, "");
    let mut tokens = tokens.iter();
    let start = tokens.find(|token| token.kind == TokenKind::KwModule);
    let end = tokens.find(|token| token.kind == TokenKind::Semi);
    match (start, end) {
        (Some(start), Some(end)) => Span::new(start.span.start, end.span.end),
        _ => Span::new(0, 0),
    }
}
