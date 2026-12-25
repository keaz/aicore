//! Operators and values of other languages.

use super::*;

pub(super) const FORMS: &[(&str, Find)] = &[
    ("===", triple_equals),
    ("<>", angle_inequality),
    ("and", word_operator),
    ("not", word_not),
    ("a ?? b", fallback),
    ("a ? b : c", ternary),
    ("b if a else c", python_ternary),
    ("x is None", word_is),
    ("x in v", word_in),
    ("a // b", floor_division),
    ("(x) => y", arrow_closure),
    ("lambda x: y", python_lambda),
    ("[...v]", spread),
    ("new P(..)", new_value),
    ("P { a }", struct_literal),
    ("f::<T>()", angle_arguments),
];

/// `a === b` and `a !== b` of JavaScript. The error is at the last `=`.
fn triple_equals(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = i.checked_sub(1)?;
    let operator = match view.kind(first) {
        TokenKind::EqEq => "==",
        TokenKind::Ne => "!=",
        _ => return None,
    };
    (view.is(i, TokenKind::Eq) && view.touches_next(first)).then(|| {
        let message = format!("`{operator}=` is not an operator: write `{operator}`");
        Found::swap(first..i + 1, operator, message)
            .help("`==` compares two values of the same type, and converts nothing")
    })
}

/// `a <> b` of SQL and Pascal.
fn angle_inequality(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = i.checked_sub(1)?;
    let is_it = view.is(first, TokenKind::Lt)
        && view.is(i, TokenKind::Gt)
        && view.touches_next(first)
        && view.starts_expression(i + 1);
    is_it.then(|| {
        let message = "`<>` is not an operator: write `!=`";
        Found::swap(first..i + 1, "!=", message)
    })
}

/// `a and b`, `a or b`.
fn word_operator(view: &View, i: usize, _: &str) -> Option<Found> {
    let word = view.word(i)?;
    let operator = match word {
        "and" => "&&",
        "or" => "||",
        _ => return None,
    };
    let has_operands = i > 0 && view.ends_expression(i - 1) && starts_operand(view, i + 1);
    // The parser reads `not (b)` as a call, so there is no error at it.
    if has_operands && view.word(i + 1) == Some("not") && view.is(i + 2, TokenKind::LParen) {
        let end = view.end_from(i + 2, |it| is_logical(view, it));
        let mut becomes = vec![text(&format!("{operator} !"))];
        becomes.extend(view.operand(i + 2..end));
        let message = format!("`{word}` and `not` are not operators: write `{operator}` and `!`");
        return Some(Found::new(i..end, becomes, message));
    }
    has_operands.then(|| {
        let message = format!("`{word}` is not an operator: write `{operator}`");
        Found::swap(i..i + 1, operator, message)
    })
}

fn starts_operand(view: &View, i: usize) -> bool {
    view.starts_expression(i)
}

/// Whether the token at `i` ends the operand of a `not`.
fn is_logical(view: &View, i: usize) -> bool {
    matches!(view.kind(i), TokenKind::AndAnd | TokenKind::OrOr)
        || matches!(view.word(i), Some("and" | "or"))
}

/// `not a`. In Python the operand goes up to the next `and` or `or`.
fn word_not(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = i.checked_sub(1)?;
    let is_prefix = view.word(first) == Some("not")
        && !(first > 0 && view.ends_expression(first - 1) && !is_logical(view, first - 1));
    if !is_prefix || !view.starts_expression(i) {
        return None;
    }
    let end = view.end_from(i, |it| is_logical(view, it));
    let mut becomes = vec![text("!")];
    becomes.extend(view.operand(i..end));
    let message = "`not` is not an operator: write `!`";
    Some(Found::new(first..end, becomes, message))
}

/// The `?` of `a ? b : c`, `a ?? b` or `a ?: b` that is before the error at `i`.
fn question_before(view: &View, i: usize) -> Option<usize> {
    let mut at = i.checked_sub(1)?;
    loop {
        match view.kind(at) {
            TokenKind::Question => return Some(at),
            kind if closes(kind) => at = view.opener(at)?,
            TokenKind::Semi
            | TokenKind::Comma
            | TokenKind::Colon
            | TokenKind::FatArrow
            | TokenKind::KwLet => return None,
            kind if opens(kind) || super::super::assignment_operator(kind).is_some() => {
                return None
            }
            _ => {}
        }
        at = at.checked_sub(1)?;
    }
}

/// `a ?? b` of JavaScript and C#, `a ?: b` of Kotlin.
fn fallback(view: &View, i: usize, _: &str) -> Option<Found> {
    let last = match view.kind(i) {
        TokenKind::Question | TokenKind::Colon => i,
        _ => i.checked_sub(1)?,
    };
    let first = last.checked_sub(1)?;
    let operator = match (view.kind(first), view.kind(last)) {
        (TokenKind::Question, TokenKind::Question) => "??",
        (TokenKind::Question, TokenKind::Colon) => "?:",
        _ => return None,
    };
    if !view.touches_next(first) || !view.starts_expression(last + 1) {
        return None;
    }
    let start = view.start_of(first.checked_sub(1)?);
    let end = view.end_from(last + 1, |_| false);
    let mut becomes = view.operand(start..first);
    becomes.push(text(".unwrap_or("));
    becomes.push(Part::Tokens(last + 1..end));
    becomes.push(text(")"));
    // `unwrap_or` computes its argument in each case.
    let has_call = (last + 1..end).any(|it| view.is(it, TokenKind::LParen));
    let message = format!("`{operator}` is not an operator: write `.unwrap_or(..)`");
    let found = Found::new(start..end, becomes, message).help(
        "`value.unwrap_or(other)` is for an `Option` and a `Result`; `unwrap_or_else(|| other)` computes the other value only when it is needed",
    );
    Some(found.guess_if(has_call))
}

/// `a ? b : c`.
fn ternary(view: &View, i: usize, _: &str) -> Option<Found> {
    let question = question_before(view, i)?;
    let start = view.start_of(question.checked_sub(1)?);
    // `b` can have a ternary of its own, with one more `:`.
    let mut open = 0usize;
    let mut colon = question + 1;
    loop {
        colon = view.end_from(colon, |it| {
            matches!(view.kind(it), TokenKind::Colon | TokenKind::Question)
        });
        match view.kind(colon) {
            TokenKind::Question => open += 1,
            TokenKind::Colon if open == 0 => break,
            TokenKind::Colon => open -= 1,
            _ => return None,
        }
        colon += 1;
    }
    let end = view.end_from(colon + 1, |_| false);
    if colon == question + 1 || end == colon + 1 || start == question {
        return None;
    }
    let becomes = vec![
        text("if "),
        Part::Tokens(start..question),
        text(" { "),
        Part::Tokens(question + 1..colon),
        text(" } else { "),
        Part::Tokens(colon + 1..end),
        text(" }"),
    ];
    let message = "`a ? b : c` is not an operator: write `if a { b } else { c }`";
    Some(Found::new(start..end, becomes, message))
}

/// `b if a else c` of Python.
fn python_ternary(view: &View, i: usize, _: &str) -> Option<Found> {
    let is_after_value =
        view.is(i, TokenKind::KwIf) && i > 0 && view.ends_expression(i - 1) && !view.starts_line(i);
    if !is_after_value {
        return None;
    }
    let start = view.start_of(i - 1);
    let other = view.end_from(i + 1, |_| false);
    if !view.is(other, TokenKind::KwElse) || view.is(other + 1, TokenKind::LBrace) {
        return None;
    }
    let end = view.end_from(other + 1, |_| false);
    let becomes = vec![
        text("if "),
        Part::Tokens(i + 1..other),
        text(" { "),
        Part::Tokens(start..i),
        text(" } else { "),
        Part::Tokens(other + 1..end),
        text(" }"),
    ];
    let message = "a value with a condition starts with `if`: write `if a { b } else { c }`";
    Some(Found::new(start..end, becomes, message))
}

/// Whether the token is the word of another language for no value.
pub(super) fn is_nothing(view: &View, i: usize) -> bool {
    let is_word = matches!(
        view.word(i),
        Some("None" | "nil" | "undefined" | "Null" | "NULL" | "nullptr")
    );
    is_word || view.is(i, TokenKind::KwNull)
}

/// `x is None`, `x is not None`, `x is y`.
fn word_is(view: &View, i: usize, _: &str) -> Option<Found> {
    if view.word(i) != Some("is") || i == 0 || !view.ends_expression(i - 1) {
        return None;
    }
    let is_not = view.word(i + 1) == Some("not");
    let value = i + 1 + usize::from(is_not);
    if !view.starts_expression(value) {
        return None;
    }
    if is_nothing(view, value) {
        let method = if is_not { "is_some" } else { "is_none" };
        let message = format!("`is` is not an operator: write `.{method}()`");
        let start = view.start_of_operand(i - 1);
        let mut becomes = view.operand(start..i);
        becomes.push(text(&format!(".{method}()")));
        return Some(Found::new(start..value + 1, becomes, message));
    }
    let operator = if is_not { "!=" } else { "==" };
    let message = format!("`is` is not an operator: write `{operator}`");
    Some(Found::swap(i..value, operator, message))
}

/// `x in v`, `x not in v`. A `for` takes its `in` itself.
fn word_in(view: &View, i: usize, _: &str) -> Option<Found> {
    let is_not = view.word(i) == Some("not") && view.is(i + 1, TokenKind::KwIn);
    let last = i + usize::from(is_not);
    if !view.is(last, TokenKind::KwIn) || i == 0 || !view.ends_expression(i - 1) {
        return None;
    }
    let start = view.start_of_operand(i - 1);
    let end = view.end_from(last + 1, |it| is_logical(view, it));
    if end == last + 1 || view.was(start, 1, TokenKind::KwFor) {
        return None;
    }
    let mut becomes = vec![text(if is_not { "!" } else { "" })];
    becomes.extend(view.operand(last + 1..end));
    becomes.push(text(".contains("));
    becomes.push(Part::Tokens(start..i));
    becomes.push(text(")"));
    let message = "`in` is not an operator: write `values.contains(value)`";
    let found = Found::new(start..end, becomes, message).help(
        "`contains` is for a `Vec` and a `String`, `contains_key` for a `Map` and `has` for a `Set`",
    );
    Some(found.guess_if(true))
}

impl View<'_> {
    /// The start of the operand of a comparison that ends with the token `at`.
    fn start_of_operand(&self, at: usize) -> usize {
        let start = self.start_of(at);
        let mut from = start;
        let mut i = start;
        while i <= at {
            if is_logical(self, i) || self.is(i, TokenKind::Bang) || self.word(i) == Some("not") {
                from = i + 1;
            }
            i = match opens(self.kind(i)).then(|| self.closer(i)).flatten() {
                Some(close) => close + 1,
                None => i + 1,
            };
        }
        from.min(at)
    }
}

/// `a // b;` of Python is `a` and a comment in AICore.
fn floor_division(view: &View, i: usize, code: &str) -> Option<Found> {
    let last = i.checked_sub(1)?;
    let is_missing_semi = matches!(code, "E1033" | "E1034" | "E1062" | "E1030");
    if !is_missing_semi || !view.ends_expression(last) {
        return None;
    }
    let start = view.span(last).end;
    let rest = view.source.get(start..)?.lines().next()?;
    let (before, divisor) = rest.split_once("//")?;
    let value = divisor.trim().strip_suffix(';')?;
    let (tokens, errors) = lex(value, "");
    let is_value = {
        let view = View {
            source: value,
            tokens: &tokens,
        };
        errors.is_empty() && view.is_operand(0..tokens.len().saturating_sub(1))
    };
    if !before.trim().is_empty() || !is_value {
        return None;
    }
    let becomes = vec![text(&format!(" / {value};"))];
    let message = "`//` starts a comment: write `/` for a division";
    let found = Found::new(i..i, becomes, message)
        .help("`/` between two integers gives an integer, and rounds toward zero")
        .with_place(start, start + rest.trim_end().len());
    Some(found.guess_if(true))
}

/// The parameters of a closure, `x: Int, y`, and whether one has no type.
fn closure_parameters(view: &View, open: usize) -> Option<bool> {
    let mut is_open = false;
    for part in view.elements(open)? {
        view.word(part.start)?;
        match part.len() {
            1 => is_open = true,
            _ if view.is(part.start + 1, TokenKind::Colon) => {}
            _ => return None,
        }
    }
    Some(is_open)
}

/// `(x: Int) => x + 1` and `x => x + 1` of JavaScript, `(x) -> x + 1` of Java.
fn arrow_closure(view: &View, i: usize, _: &str) -> Option<Found> {
    let is_arrow = |it: usize| matches!(view.kind(it), TokenKind::FatArrow | TokenKind::Arrow);
    let arrow = match is_arrow(i) {
        true => i,
        false => view.closer(view.around(i)?)? + 1,
    };
    if !is_arrow(arrow) {
        return None;
    }
    let last = arrow.checked_sub(1)?;
    let (start, parameters, is_open) = match view.kind(last) {
        TokenKind::RParen => {
            let open = view.opener(last)?;
            (open, open + 1..last, closure_parameters(view, open)?)
        }
        TokenKind::Ident(_) => (last, last..last + 1, true),
        _ => return None,
    };
    let is_argument = matches!(view.before(start, 1), TokenKind::LParen | TokenKind::Comma)
        && is_in_list(view, start);
    let is_value =
        is_argument || matches!(view.before(start, 1), TokenKind::Eq | TokenKind::KwReturn);
    let has_type = view.is(arrow, TokenKind::Arrow) && view.is(arrow + 2, TokenKind::LBrace);
    if !is_value || has_type {
        return None;
    }
    let becomes = vec![text("|"), Part::Tokens(parameters), text("| ")];
    let message = "a closure has its parameters between `|`: write `|x: Int| x + 1`";
    let found = Found::new(start..arrow + 1, becomes, message)
        .help("with a block it is `|x: Int| -> Int { x + 1 }`")
        .with_place(view.span(start).start, view.span(arrow + 1).start);
    // Only an argument gets the types of its parameters from the function.
    Some(found.guess_if(is_open && !is_argument))
}

/// Whether the brackets around the token `i` have the arguments of a call or the items of a
/// list, and no pattern of an arm that is not closed: `(a, b => a`.
fn is_in_list(view: &View, i: usize) -> bool {
    view.around(i).is_some_and(|open| {
        let close = view.closer(open).map(|it| view.kind(it));
        match view.kind(open) {
            TokenKind::LParen => {
                let is_call = matches!(
                    view.before(open, 1),
                    TokenKind::Ident(_) | TokenKind::RParen | TokenKind::RBracket
                );
                is_call && matches!(close, Some(TokenKind::RParen))
            }
            TokenKind::LBracket => matches!(close, Some(TokenKind::RBracket)),
            _ => false,
        }
    })
}

/// `lambda x: x + 1` of Python.
fn python_lambda(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = i.checked_sub(1)?;
    if view.word(first) != Some("lambda") {
        return None;
    }
    let colon = (i..view.tokens.len()).find(|it| view.is(*it, TokenKind::Colon))?;
    let is_name = |it: usize| match (it - i) % 2 {
        0 => view.word(it).is_some(),
        _ => view.is(it, TokenKind::Comma),
    };
    if !(i..colon).all(is_name) {
        return None;
    }
    let is_argument = matches!(view.before(first, 1), TokenKind::LParen | TokenKind::Comma);
    let becomes = vec![text("|"), Part::Tokens(i..colon), text("| ")];
    let message = "a closure has its parameters between `|`: write `|x: Int| x + 1`";
    let found = Found::new(first..colon + 1, becomes, message)
        .with_place(view.span(first).start, view.span(colon + 1).start);
    Some(found.guess_if(colon > i && !is_argument))
}

/// `[...v, 1]`, `f(...args)`.
fn spread(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = match view.kind(i) {
        TokenKind::DotDot => i,
        _ => i.checked_sub(1)?,
    };
    let is_it = view.is(first, TokenKind::DotDot)
        && view.is(first + 1, TokenKind::Dot)
        && view.touches_next(first)
        && !matches!(
            view.around(first).map(|it| view.kind(it)),
            Some(TokenKind::LBrace)
        );
    is_it.then(|| {
        let message = "AICore has no `...` for the elements of a value";
        Found::swap(first..first + 2, "", message)
            .help("`left.append(right)` of `std.vec` makes one `Vec` of two: `v.append([1])`")
            .without_fix()
    })
}

/// `new P(1, 2)`, `new Map()`.
fn new_value(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = i.checked_sub(1)?;
    let name = view.word(i)?;
    if view.word(first) != Some("new") {
        return None;
    }
    let mut modules = std_names::modules_named(name).into_iter();
    let function = modules.find_map(|module| {
        let found = std_names::answers(Some(module), "new", None);
        found.first().map(|it| it.function)
    });
    let function = function.filter(|_| view.is(i + 1, TokenKind::LParen));
    if let Some(function) = function {
        let alias = std_names::alias_of(function.module);
        let function = format!("{alias}.{}", function.name);
        let message = format!("`new` is no keyword: write `{function}()`");
        return Some(Found::swap(first..i + 1, &function, message));
    }
    let message = "`new` is no keyword";
    let found = Found::new(first..i + 1, vec![Part::Tokens(i..i + 1)], message);
    Some(
        found
            .help(format!(
                "a struct value is `{name} {{ field: value }}`, that of a tuple struct is `{name}(value)`, and each other one comes from a function"
            ))
            .without_fix(),
    )
}

/// The names of the fields of the struct `name`, when the file declares it.
fn fields_of<'t>(view: &View<'t>, name: &str) -> Option<Vec<&'t str>> {
    let mut all = 0..view.tokens.len();
    let at = all.find(|i| view.is(*i, TokenKind::KwStruct) && view.word(i + 1) == Some(name))?;
    let open = (at..view.tokens.len()).find(|i| view.is(*i, TokenKind::LBrace))?;
    let fields = view.elements(open)?;
    let name_of = |field: Range<usize>| {
        let mut words = field.filter(|i| view.is(i + 1, TokenKind::Colon));
        words.next().and_then(|i| view.word(i))
    };
    fields.into_iter().map(name_of).collect()
}

/// `P { a, b }`, `P { a = 1 }` and `P { a: 1, ..other }`.
fn struct_literal(view: &View, i: usize, code: &str) -> Option<Found> {
    let open = match view.kind(i) {
        TokenKind::LBrace => i,
        _ if code == "E1038" => view.around(i)?,
        _ => return None,
    };
    let name = view.word_before(open, 1)?;
    if !name.starts_with(|c: char| c.is_ascii_uppercase()) || !view.is(open, TokenKind::LBrace) {
        return None;
    }
    let close = view.closer(open)?;
    let fields = view.elements(open)?;
    let mut written = Vec::new();
    let mut becomes = Vec::new();
    let (mut has_short, mut has_equals, mut base) = (false, false, None);
    for (n, field) in fields.iter().enumerate() {
        if n > 0 {
            becomes.push(text(", "));
        }
        if view.is(field.start, TokenKind::DotDot) {
            let dots = 1 + usize::from(view.is(field.start + 1, TokenKind::Dot));
            base = Some(field.start + dots..field.end);
            becomes.pop();
            // It is the last one.
            if n + 1 < fields.len() || field.len() <= dots {
                return None;
            }
            break;
        }
        let field_name = view.word(field.start)?;
        written.push(field_name);
        match view.kind(field.start + 1) {
            _ if field.len() == 1 => {
                has_short = true;
                becomes.push(text(&format!("{field_name}: {field_name}")));
            }
            TokenKind::Colon => becomes.push(Part::Tokens(field.clone())),
            TokenKind::Eq => {
                has_equals = true;
                becomes.push(text(&format!("{field_name}: ")));
                becomes.push(Part::Tokens(field.start + 2..field.end));
            }
            _ => return None,
        }
    }
    let at = open + 1..close;
    if let Some(base) = base {
        let message = "a struct value has all its fields: AICore has no `..` for the others";
        let others = fields_of(view, name).filter(|_| view.is_operand(base.clone()));
        let is_place = !base.clone().any(|it| opens(view.kind(it)));
        let Some(others) = others.filter(|_| is_place) else {
            let found = Found::new(at, becomes, message);
            let help = "write each field that is left, `b: other.b`";
            return Some(found.help(help).without_fix());
        };
        let from = view.text(base);
        let others = others.iter().filter(|it| !written.contains(it));
        let others: Vec<String> = others.map(|it| format!("{it}: {from}.{it}")).collect();
        if !written.is_empty() && !others.is_empty() {
            becomes.push(text(", "));
        }
        becomes.push(text(&others.join(", ")));
        return Some(Found::new(at, becomes, message));
    }
    let message = match (has_short, has_equals) {
        (_, true) => "a field and its value have a `:` between them: write `a: 1`",
        (true, _) => "a field needs its value: write `a: a`",
        _ => return None,
    };
    Some(Found::new(at, becomes, message))
}

/// `f::<T>()` of Rust, and the parameters of a declaration, `fn f<T>(x: T)`.
fn angle_arguments(view: &View, i: usize, _: &str) -> Option<Found> {
    let open = match view.kind(i) {
        TokenKind::ColonColon => i + 1,
        _ => i,
    };
    let is_turbofish = view.was(open, 1, TokenKind::ColonColon);
    let is_declaration = view.was(open, 1, TokenKind::KwImpl)
        || matches!(
            view.before(open, 2),
            TokenKind::KwFn
                | TokenKind::KwStruct
                | TokenKind::KwEnum
                | TokenKind::KwTrait
                | TokenKind::KwType
        );
    if !view.is(open, TokenKind::Lt) || !(is_turbofish || is_declaration) {
        return None;
    }
    // `<'a>` has nothing for the brackets.
    let lifetimes = super::types::end_of_lifetimes(view, open + 1);
    if lifetimes > open + 1 && view.is(lifetimes, TokenKind::Gt) {
        return None;
    }
    let mut depth = 0usize;
    let mut becomes = Vec::new();
    let mut kept = open;
    for at in open..view.tokens.len() {
        if (open + 1..lifetimes).contains(&at) {
            kept = at + 1;
            continue;
        }
        let (closed, written) = match view.kind(at) {
            TokenKind::Lt => (0, "["),
            TokenKind::Gt => (1, "]"),
            TokenKind::RShift => (2, "]]"),
            TokenKind::URShift => (3, "]]]"),
            TokenKind::Semi | TokenKind::LBrace | TokenKind::Eof => return None,
            _ => continue,
        };
        if kept < at {
            becomes.push(Part::Tokens(kept..at));
        }
        kept = at + 1;
        becomes.push(text(written));
        depth = match closed {
            0 => depth + 1,
            _ => depth.checked_sub(closed)?,
        };
        if depth == 0 {
            let message = "type arguments are in square brackets: write `[T]`, not `<T>`";
            return Some(Found::new(open..at + 1, becomes, message));
        }
    }
    None
}

/// Whether the word at `i` is the `move` of `move |x| x + 1` in Rust.
fn is_move(tokens: &[Token], i: usize) -> bool {
    let next = tokens.get(i + 1).map(|it| &it.kind);
    matches!(next, Some(TokenKind::Pipe | TokenKind::OrOr)) && is_word_move(&tokens[i])
}

fn is_word_move(token: &Token) -> bool {
    matches!(&token.kind, TokenKind::Ident(name) if name == "move")
}

/// Whether a closure of the file starts with `move`. The parser alone does not see it: for it
/// `move | x | x + 1` joins the bits of variables. A file that has the word in another place
/// too can have a variable with this name.
pub(super) fn has_move(tokens: &[Token]) -> bool {
    let mut words = (0..tokens.len()).filter(|i| is_word_move(&tokens[*i]));
    let Some(first) = words.next() else {
        return false;
    };
    is_move(tokens, first) && words.all(|i| is_move(tokens, i))
}

/// The first `move` before a closure.
pub(super) fn moving_closure(view: &View) -> Option<Found> {
    let word = (0..view.tokens.len()).find(|i| is_move(view.tokens, *i))?;
    let message = "a closure has no `move`: leave it out";
    let found = Found::new(word..word + 1, Vec::new(), message);
    let found = found.help("a closure keeps the values that it uses");
    Some(found.with_place(view.span(word).start, view.span(word + 1).start))
}
