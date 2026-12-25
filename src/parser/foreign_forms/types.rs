//! Types and parameters of other languages.

use super::statements::is_no_value;
use super::*;

pub(super) const FORMS: &[(&str, Find)] = &[
    ("<'a>", lifetime),
    ("x: &mut T", reference),
    ("x: [T]", list),
    ("x: T[]", list_after_type),
    ("x: T?", optional),
    ("x: A | B", union),
    ("x: fn(A) -> B", function),
    ("x: (A) => B", arrow_function),
    ("x: T = 1", default_parameter),
];

impl View<'_> {
    /// The first token after the type at `i`.
    fn end_of_type(&self, i: usize) -> Option<usize> {
        let mut at = match self.kind(i) {
            TokenKind::LParen | TokenKind::LBracket => self.closer(i)? + 1,
            TokenKind::Ident(_) => i + 1,
            _ => return None,
        };
        loop {
            at = match self.kind(at) {
                TokenKind::Dot | TokenKind::ColonColon if self.word(at + 1).is_some() => at + 2,
                TokenKind::LBracket => self.closer(at)? + 1,
                _ => return Some(at),
            };
        }
    }

    /// The start of the type that ends with the token `last`.
    fn start_of_type(&self, last: usize) -> Option<usize> {
        let mut at = last;
        if self.is(at, TokenKind::RBracket) {
            at = self.opener(at)?;
            if self.word_before(at, 1).is_some() {
                at -= 1;
            }
        } else if self.is(at, TokenKind::RParen) {
            return self.opener(at);
        }
        while self.was(at, 1, TokenKind::Dot) && self.word_before(at, 2).is_some() {
            at -= 2;
        }
        (self.word(at).is_some() || opens(self.kind(at))).then_some(at)
    }

    fn is_type_place(&self, start: usize) -> bool {
        matches!(
            self.before(start, 1),
            TokenKind::Colon | TokenKind::Arrow | TokenKind::LBracket | TokenKind::Comma
        )
    }
}

/// The first token after the lifetimes at `at`: `'a, 'b: 'a + 'c, `.
pub(super) fn end_of_lifetimes(view: &View, mut at: usize) -> usize {
    let is_label = |at: usize| matches!(view.kind(at), TokenKind::Label(_));
    while is_label(at) {
        at += 1;
        while matches!(view.kind(at), TokenKind::Colon | TokenKind::Plus) && is_label(at + 1) {
            at += 2;
        }
        if view.is(at, TokenKind::Comma) {
            at += 1;
        }
    }
    at
}

/// `fn f<'a, T>(..)`, `User<'a>` of Rust, also after the brackets were changed to `[`.
fn lifetime(view: &View, i: usize, _: &str) -> Option<Found> {
    let is_label = |at: usize| matches!(view.kind(at), TokenKind::Label(_));
    let is_open = |at: usize| matches!(view.kind(at), TokenKind::Lt | TokenKind::LBracket);
    let open = if is_open(i) { i } else { i.checked_sub(1)? };
    if !is_open(open) || !is_label(open + 1) {
        return None;
    }
    let at = end_of_lifetimes(view, open + 1);
    let is_all = matches!(view.kind(at), TokenKind::Gt | TokenKind::RBracket);
    let (range, end) = match is_all {
        true => (open..at + 1, view.span(at).end),
        false => (open + 1..at, view.span(at).start),
    };
    let start = view.span(range.start).start;
    let message = "a type has no lifetime: leave it out";
    let help = "a value stays as long as something uses it, so there is nothing to write";
    let found = Found::new(range, Vec::new(), message).help(help);
    Some(found.with_place(start, end))
}

/// `x: &T`, `x: &mut T`, `x: &'a T` of Rust.
fn reference(view: &View, i: usize, code: &str) -> Option<Found> {
    if code != "E1026" || !view.is(i, TokenKind::Ampersand) {
        return None;
    }
    let has_lifetime = matches!(view.kind(i + 1), TokenKind::Label(_));
    let after = i + 1 + usize::from(has_lifetime);
    let is_mutable = view.is(after, TokenKind::KwMut);
    let start = after + usize::from(is_mutable);
    let end = view.end_of_type(start)?;
    let name = if is_mutable { "RefMut" } else { "Ref" };
    let becomes = vec![
        text(&format!("{name}[")),
        Part::Tokens(start..end),
        text("]"),
    ];
    let message = format!("the type of a reference is `{name}[T]`");
    let help =
        "a function that only reads its parameter needs no reference: `x: T` lends the value too";
    Some(Found::new(i..end, becomes, message).help(help))
}

/// `x: [T]`, `x: [T; 3]`, `x: []T`.
fn list(view: &View, i: usize, code: &str) -> Option<Found> {
    if code != "E1026" || !view.is(i, TokenKind::LBracket) {
        return None;
    }
    let close = view.closer(i)?;
    let (value, end) = match close == i + 1 {
        true => (
            close + 1..view.end_of_type(close + 1)?,
            view.end_of_type(close + 1)?,
        ),
        false => {
            let end = view.end_of_type(i + 1)?;
            let has_length = view.is(end, TokenKind::Semi);
            if end != close && !has_length {
                return None;
            }
            (i + 1..end, close + 1)
        }
    };
    let becomes = vec![text("Vec["), Part::Tokens(value), text("]")];
    let message = "the type of a list is `Vec[T]`";
    Some(Found::new(i..end, becomes, message))
}

/// `x: T[]` of TypeScript, Java and C#.
fn list_after_type(view: &View, i: usize, code: &str) -> Option<Found> {
    if code != "E1026" || !view.is(i, TokenKind::RBracket) || !view.was(i, 1, TokenKind::LBracket) {
        return None;
    }
    let start = view.start_of_type(i.checked_sub(2)?)?;
    let mut end = i + 1;
    while view.is(end, TokenKind::LBracket) && view.is(end + 1, TokenKind::RBracket) {
        end += 2;
    }
    let depth = (end - i).div_ceil(2);
    let becomes = vec![
        text(&"Vec[".repeat(depth)),
        Part::Tokens(start..i - 1),
        text(&"]".repeat(depth)),
    ];
    let of_std = ["Vec", "Option", "Result", "Map", "Set", "Deque", "Box"];
    let is_open = view.word(start).is_some_and(|it| of_std.contains(&it)) && start + 2 == i;
    let message = "the type of a list is `Vec[T]`";
    (!is_open).then(|| Found::new(start..end, becomes, message))
}

/// `x: T?` of Kotlin, Swift and TypeScript.
fn optional(view: &View, i: usize, _: &str) -> Option<Found> {
    if !view.is(i, TokenKind::Question) {
        return None;
    }
    let start = view.start_of_type(i.checked_sub(1)?)?;
    if !view.is_type_place(start) {
        return None;
    }
    let becomes = vec![text("Option["), Part::Tokens(start..i), text("]")];
    let message = "the type of a value that can be missing is `Option[T]`";
    let help = "its values are `Some(value)` and `None`";
    Some(Found::new(start..i + 1, becomes, message).help(help))
}

/// `x: A | B` of TypeScript and Python.
fn union(view: &View, i: usize, _: &str) -> Option<Found> {
    if !view.is(i, TokenKind::Pipe) {
        return None;
    }
    let start = view.start_of_type(i.checked_sub(1)?)?;
    if !view.is_type_place(start) {
        return None;
    }
    let mut parts = vec![start..i];
    let mut end = i;
    while view.is(end, TokenKind::Pipe) {
        let next = match view.kind(end + 1) {
            TokenKind::KwNull => end + 2,
            _ => view.end_of_type(end + 1)?,
        };
        parts.push(end + 1..next);
        end = next;
    }
    let (none, types): (Vec<_>, Vec<_>) = parts.into_iter().partition(|it| is_no_value(view, it));
    if let ([_], [ty]) = (&none[..], &types[..]) {
        let becomes = vec![text("Option["), Part::Tokens(ty.clone()), text("]")];
        let message = "the type of a value that can be missing is `Option[T]`";
        return Some(Found::new(start..end, becomes, message));
    }
    let message = "a value of one of several types is an `enum`";
    Some(
        Found::new(start..end, vec![Part::Tokens(start..i)], message)
            .help("`enum Value { Number(Int), Text(String) }`, and `Value::Number(5)` for a value")
            .without_fix(),
    )
}

/// `x: fn(A) -> B` of Rust, `x: func(A) B` of Go.
fn function(view: &View, i: usize, code: &str) -> Option<Found> {
    (code == "E1026" && view.is(i, TokenKind::KwFn)).then(|| {
        let message = "the type of a function is `Fn(A) -> B`";
        Found::swap(i..i + 1, "Fn", message)
    })
}

/// `x: (A) => B` of TypeScript, `x: (A) -> B` of Kotlin and Swift.
fn arrow_function(view: &View, i: usize, _: &str) -> Option<Found> {
    let last = i.checked_sub(1)?;
    let is_arrow = matches!(view.kind(i), TokenKind::FatArrow | TokenKind::Arrow);
    if !is_arrow || !view.is(last, TokenKind::RParen) {
        return None;
    }
    let open = view.opener(last)?;
    if !view.was(open, 1, TokenKind::Colon) {
        return None;
    }
    // `(x: A) => B` names its parameters.
    let mut becomes = vec![text("Fn(")];
    for (n, part) in view.elements(open)?.into_iter().enumerate() {
        let is_named = view.word(part.start).is_some() && view.is(part.start + 1, TokenKind::Colon);
        let ty = part.start + if is_named { 2 } else { 0 }..part.end;
        becomes.push(text(if n > 0 { ", " } else { "" }));
        becomes.push(Part::Tokens(ty));
    }
    becomes.push(text(") -> "));
    let place = Span::new(view.span(open).start, view.span(i + 1).start);
    let message = "the type of a function is `Fn(A) -> B`";
    let found = Found::new(open..i + 1, becomes, message);
    Some(found.with_place(place.start, place.end))
}

/// `fn f(x: Int = 1)`
fn default_parameter(view: &View, i: usize, code: &str) -> Option<Found> {
    if code != "E1024" || !view.is(i, TokenKind::Eq) {
        return None;
    }
    let end = view.end_from(i + 1, |_| false);
    let message = "a parameter has no default value";
    Some(
        Found::swap(i..end, "", message)
            .help("write a second function that calls the first one with this value, or take a struct whose fields have defaults: `struct Options { limit: Int = 10 }`")
            .without_fix(),
    )
}
