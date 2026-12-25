//! Lists between brackets: arguments, items, fields, parameters, payloads and patterns.
//!
//! A list with a comma behind its last item, or with a comment between its items, is on
//! several lines. Each other list is on one line when it fits (see [`super::layout`]).

use std::collections::HashMap;

use crate::ir;
use crate::lexer::{Comment, Token, TokenKind};
use crate::span::Span;

use super::layout::GroupKind;
use super::{Printer, SourceContext};

/// Two brackets of the source, or the two `|` around the parameters of a closure.
#[derive(Debug, Clone, Copy)]
pub(super) struct Brackets {
    /// Where the opening one and the closing one start.
    pub(super) open: usize,
    pub(super) close: usize,
    has_last_comma: bool,
    /// There is a comment between them that is not between two others.
    has_comment: bool,
}

/// The brackets of a text, by the end of the closing one.
pub(super) fn brackets(tokens: &[Token], comments: &[Comment]) -> HashMap<usize, Brackets> {
    let mut found = HashMap::new();
    let mut open: Vec<Open> = Vec::new();
    let mut comments = comments.iter().peekable();
    let mut has_last_comma = false;
    // Behind an operand, `|` is an operator or stands between two patterns.
    let mut is_behind_operand = false;
    for token in tokens {
        let is_before = |comment: &&Comment| comment.span.start < token.span.start;
        while comments.next_if(is_before).is_some() {
            if let Some(open) = open.last_mut() {
                open.has_comment = true;
            }
        }
        let is_in_closure = open.last().is_some_and(|it| it.is_closure);
        let closed = match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                open.push(Open::new(token, false));
                None
            }
            TokenKind::Pipe if is_in_closure => open.pop(),
            TokenKind::Pipe if !is_behind_operand => {
                open.push(Open::new(token, true));
                None
            }
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => open.pop(),
            _ => None,
        };
        if let Some(open) = closed {
            let brackets = Brackets {
                open: open.start,
                close: token.span.start,
                has_last_comma,
                has_comment: open.has_comment,
            };
            found.insert(token.span.end, brackets);
        }
        has_last_comma = matches!(token.kind, TokenKind::Comma);
        is_behind_operand = is_operand_end(&token.kind);
    }
    found
}

/// Whether an expression or a pattern can end with `token`.
fn is_operand_end(token: &TokenKind) -> bool {
    matches!(
        token,
        TokenKind::Ident(_)
            | TokenKind::Int(_)
            | TokenKind::Float(_)
            | TokenKind::String(_)
            | TokenKind::Template(_)
            | TokenKind::Char(_)
            | TokenKind::KwTrue
            | TokenKind::KwFalse
            | TokenKind::KwNull
            | TokenKind::KwAwait
            | TokenKind::RParen
            | TokenKind::RBracket
            | TokenKind::RBrace
            | TokenKind::Question
            | TokenKind::Underscore
    )
}

/// A bracket without the one that closes it.
struct Open {
    start: usize,
    is_closure: bool,
    has_comment: bool,
}

impl Open {
    fn new(token: &Token, is_closure: bool) -> Self {
        Self {
            start: token.span.start,
            is_closure,
            has_comment: false,
        }
    }
}

pub(super) enum ListItem<'i> {
    /// An argument or the value of a field, with its name.
    Value(Option<&'i str>, &'i ir::Expr),
    Pattern(Option<&'i str>, &'i ir::Pattern),
    /// A part of the pattern of a `let`.
    Tokens(&'i [Token]),
    /// A parameter or a type, and where it is when that is known.
    Text(String, Option<Span>),
}

impl ListItem<'_> {
    pub(super) fn span(&self) -> Option<Span> {
        match self {
            Self::Value(_, value) => Some(value.span),
            Self::Pattern(_, pattern) => Some(pattern.span),
            Self::Tokens(tokens) => {
                let (first, last) = (tokens.first()?, tokens.last()?);
                Some(Span::new(first.span.start, last.span.end))
            }
            Self::Text(_, span) => *span,
        }
    }
}

/// The comma behind the last item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LastComma {
    /// There is one when the list is on several lines.
    OnLines,
    /// `(a,)` is a tuple, and `(a)` is not.
    Always,
    /// Nothing comes behind `..`.
    Never,
}

impl SourceContext<'_> {
    /// The brackets of the list whose last item ends at `end`.
    fn brackets_behind(&self, end: usize) -> Option<Brackets> {
        let mut index = self.token_index_at_or_after(end);
        if matches!(self.tokens.get(index)?.kind, TokenKind::Comma) {
            index += 1;
        }
        let brackets = self.brackets.get(&self.tokens.get(index)?.span.end)?;
        (brackets.open < end).then_some(*brackets)
    }

    /// The source range of the list whose last item ends at `end`, when it has comments: the
    /// list prints them itself.
    pub(super) fn list_with_comments(&self, end: usize) -> Option<(usize, usize)> {
        let brackets = self.brackets_behind(end)?;
        let range = (brackets.open, brackets.close);
        brackets.has_comment.then_some(range)
    }

    /// Whether the text of `span` is one expression between parentheses.
    pub(super) fn has_parentheses(&self, span: Span) -> bool {
        let brackets = self.brackets.get(&span.end);
        let is_open = brackets.is_some_and(|it| it.open == span.start);
        is_open && self.text[span.start..].starts_with('(')
    }
}

impl<'a> Printer<'a> {
    /// Prints a list with the brackets `open` and `close`. A space at the end of `open` is
    /// also before `close`.
    pub(super) fn list(
        &mut self,
        (open, close): (&str, &str),
        items: &[ListItem<'_>],
        last_comma: LastComma,
        indent: usize,
    ) {
        let bracket = open.trim_end();
        self.out.push_str(bracket);
        let Some(last) = items.last() else {
            self.out.push_str(close);
            return;
        };
        let in_head = std::mem::replace(&mut self.in_head, false);
        let source = self.source.as_ref();
        let brackets = last
            .span()
            .and_then(|span| source?.brackets_behind(span.end));
        let can_have_comments =
            |item: &ListItem| matches!(item, ListItem::Value(..) | ListItem::Text(_, Some(_)));
        let brackets = brackets.filter(|it| {
            (it.has_comment && items.iter().all(can_have_comments))
                || (it.has_last_comma && last_comma == LastComma::OnLines)
        });
        if let Some(brackets) = brackets {
            self.list_on_lines(brackets, items, indent);
        } else {
            let kind = match last_comma {
                LastComma::OnLines => GroupKind::List,
                LastComma::Always | LastComma::Never => GroupKind::Chain,
            };
            let space = open.len() - bracket.len();
            self.layout.open(self.out.len(), kind, indent);
            self.layout.line_break(self.out.len(), space);
            self.push_indent(space);
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    self.out.push(',');
                    self.layout.line_break(self.out.len(), 1);
                    self.out.push(' ');
                }
                self.list_item(item, indent);
            }
            let added = match last_comma {
                LastComma::OnLines => ",",
                LastComma::Always | LastComma::Never => "",
            };
            if last_comma == LastComma::Always {
                self.out.push(',');
            }
            self.layout.last_break(self.out.len(), space, added);
            self.push_indent(space);
            self.layout.close(self.out.len());
        }
        self.out.push_str(close);
        self.in_head = in_head;
    }

    fn list_on_lines(&mut self, brackets: Brackets, items: &[ListItem<'_>], indent: usize) {
        let lines = self.layout.start_kept_list(self.out.len());
        self.trailing(brackets.open + 1);
        self.out.push('\n');
        let inner = indent + 4;
        let mut prev = None;
        for item in items {
            let span = item.span();
            if let Some(span) = span {
                let mut regions = Vec::new();
                if let ListItem::Value(_, value) = item {
                    super::nested_regions(value, self.source.as_ref(), &mut regions);
                }
                self.leading_hoisted(span, &regions, inner, prev);
            }
            self.push_indent(inner);
            self.list_item(item, inner);
            self.out.push(',');
            if let Some(span) = span {
                self.trailing(span.end);
            }
            self.out.push('\n');
            prev = span.map(|span| span.end);
        }
        self.comments_before(brackets.close, inner, prev);
        self.push_indent(indent);
        self.layout.end_lines(lines, self.out.len());
    }

    fn list_item(&mut self, item: &ListItem<'_>, indent: usize) {
        match item {
            ListItem::Value(name, value) => {
                if let Some(name) = name {
                    self.out.push_str(name);
                    self.out.push_str(": ");
                }
                self.expr(value, 0, indent);
            }
            ListItem::Pattern(name, pattern) => {
                if let Some(name) = name {
                    self.out.push_str(name);
                    if matches!(&pattern.kind, ir::PatternKind::Var(it) if it == name) {
                        return;
                    }
                    self.out.push_str(": ");
                }
                self.pattern(pattern, indent);
            }
            ListItem::Tokens(tokens) => self.let_pattern(tokens, indent),
            ListItem::Text(text, _) => self.out.push_str(text),
        }
    }

    /// The pattern of a `let` statement, from its tokens.
    pub(super) fn let_pattern(&mut self, tokens: &[Token], indent: usize) {
        let mut index = 0;
        while let Some(token) = tokens.get(index) {
            index += 1;
            let brackets = match &token.kind {
                TokenKind::LParen => ("(", ")"),
                TokenKind::LBrace => (" { ", "}"),
                TokenKind::Colon => {
                    self.out.push_str(": ");
                    continue;
                }
                _ => {
                    let source = self.source.as_ref();
                    let text = source.and_then(|it| it.text.get(token.span.start..token.span.end));
                    self.out.push_str(text.unwrap_or("_"));
                    continue;
                }
            };
            let (items, end) = split_items(&tokens[index..]);
            let has_comma = matches!(
                tokens[index..index + end].last().map(|it| &it.kind),
                Some(TokenKind::Comma)
            );
            let is_rest = |item: &&[Token]| matches!(item[0].kind, TokenKind::DotDot);
            let last_comma = match items.last() {
                Some(last) if is_rest(last) => LastComma::Never,
                Some(_) if brackets.0 == "(" && items.len() == 1 && has_comma => LastComma::Always,
                _ => LastComma::OnLines,
            };
            let items: Vec<_> = items.into_iter().map(ListItem::Tokens).collect();
            self.list(brackets, &items, last_comma, indent);
            index += end + 1;
        }
    }
}

/// The items before the closing bracket of a list, and the index of this bracket.
fn split_items(tokens: &[Token]) -> (Vec<&[Token]>, usize) {
    let mut items = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (index, token) in tokens.iter().enumerate() {
        let is_end = match token.kind {
            TokenKind::LParen | TokenKind::LBrace => {
                depth += 1;
                false
            }
            TokenKind::RParen | TokenKind::RBrace if depth > 0 => {
                depth -= 1;
                false
            }
            TokenKind::RParen | TokenKind::RBrace => true,
            TokenKind::Comma => {
                if depth == 0 && start < index {
                    items.push(&tokens[start..index]);
                    start = index + 1;
                }
                false
            }
            _ => false,
        };
        if is_end {
            if start < index {
                items.push(&tokens[start..index]);
            }
            return (items, index);
        }
    }
    (items, tokens.len())
}
