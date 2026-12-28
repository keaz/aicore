//! The help for arguments: the function of the call around the cursor, with its
//! parameters and the one that the cursor is at.
//!
//! Someone who writes a call has a program that does not compile yet. So the server looks
//! for the call in the tokens, asks the compiler about the same text with an empty call,
//! `f()`, and shows the function that this call names.

use super::*;
use crate::lexer::{lex, tokens_in_template, Token, TokenKind};

/// A bracket that is open at the cursor.
struct Open {
    /// The place of the bracket in the tokens.
    at: usize,
    /// The number of commas since the bracket, without those of `|a, b|`.
    commas: usize,
    /// Where the argument with the cursor starts in the tokens.
    argument: usize,
    is_in_closure_head: bool,
    /// The `{` of a block or of a declaration, and not the one of `Point { x: 1 }`.
    is_block: bool,
}

/// The call around the cursor.
#[derive(Debug, PartialEq)]
struct Call {
    /// The start of the name that is called, and the name.
    name: (usize, String),
    /// The name before the dot in `a.name(..)`.
    before_dot: Option<(usize, String)>,
    has_dot: bool,
    argument: usize,
    /// `label: value` at the cursor.
    label: Option<String>,
    /// The text with an empty call and the end of its statement.
    completed: String,
}

/// Whether the client uses places for the parameters, from its `initialize`.
pub(super) fn has_label_offsets(message: &Value) -> bool {
    let place = "/params/capabilities/textDocument/signatureHelp/signatureInformation\
                 /parameterInformation/labelOffsetSupport";
    message.pointer(place).and_then(Value::as_bool) == Some(true)
}

fn ident(token: Option<&Token>) -> Option<(usize, String)> {
    match token {
        Some(Token {
            kind: TokenKind::Ident(name),
            span,
        }) => Some((span.start, name.clone())),
        _ => None,
    }
}

/// Whether the `|` at `at` starts the parameters of a closure: no value is before it.
fn starts_closure(tokens: &[Token], at: usize) -> bool {
    use TokenKind::*;
    let before = at.checked_sub(1).map(|it| &tokens[it].kind);
    !matches!(
        before,
        Some(
            Ident(_)
                | Int(_)
                | Float(_)
                | String(_)
                | Template(_)
                | Char(_)
                | KwTrue
                | KwFalse
                | RParen
                | RBracket
                | RBrace
                | Question
        )
    )
}

/// The brackets that are open after `tokens`, from the outer to the inner one.
fn open_brackets(tokens: &[Token]) -> Vec<Open> {
    let mut open: Vec<Open> = Vec::new();
    for (at, token) in tokens.iter().enumerate() {
        match &token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => open.push(Open {
                at,
                commas: 0,
                argument: at + 1,
                is_in_closure_head: false,
                is_block: token.kind == TokenKind::LBrace
                    && !is_struct_literal(tokens, at, !open.is_empty()),
            }),
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                let opener = match token.kind {
                    TokenKind::RParen => TokenKind::LParen,
                    TokenKind::RBracket => TokenKind::LBracket,
                    _ => TokenKind::LBrace,
                };
                // A bracket without its end belongs to an unfinished statement.
                if let Some(index) = open.iter().rposition(|it| tokens[it.at].kind == opener) {
                    open.truncate(index);
                }
            }
            TokenKind::Semi => {
                let block = open
                    .iter()
                    .rposition(|it| tokens[it.at].kind == TokenKind::LBrace);
                open.truncate(block.map_or(0, |index| index + 1));
            }
            TokenKind::Comma => {
                if let Some(last) = open.last_mut().filter(|it| !it.is_in_closure_head) {
                    last.commas += 1;
                    last.argument = at + 1;
                }
            }
            TokenKind::Pipe => {
                if let Some(last) = open.last_mut() {
                    last.is_in_closure_head =
                        !last.is_in_closure_head && starts_closure(tokens, at);
                }
            }
            _ => {}
        }
    }
    open
}

/// Whether the `{` at `at` is the one of `Point { x: 1 }`, and not of a block such as
/// `-> Int {`. `is_inside` tells whether another bracket is open there.
fn is_struct_literal(tokens: &[Token], at: usize, is_inside: bool) -> bool {
    let name = at.checked_sub(1).and_then(|it| ident(tokens.get(it)));
    if !name.is_some_and(|(_, name)| name.starts_with(|c: char| c.is_ascii_uppercase())) {
        return false;
    }
    let is_path = |token: &&Token| {
        use TokenKind::*;
        matches!(token.kind, Ident(_) | Dot | ColonColon)
    };
    let before = tokens[..at].iter().rev().find(|token| !is_path(token));
    match before.map(|token| &token.kind) {
        // `where T: Show, U: Show {`
        Some(TokenKind::Colon | TokenKind::Comma) => is_inside,
        Some(kind) => matches!(
            kind,
            TokenKind::Eq
                | TokenKind::LParen
                | TokenKind::LBracket
                | TokenKind::LBrace
                | TokenKind::RBrace
                | TokenKind::Semi
                | TokenKind::FatArrow
                | TokenKind::Pipe
                | TokenKind::KwReturn
        ),
        None => true,
    }
}

/// The place of the name in `name(` or `name::[T](`, where the `(` is at `paren`.
fn name_before(tokens: &[Token], paren: usize) -> Option<usize> {
    let mut at = paren.checked_sub(1)?;
    if tokens[at].kind == TokenKind::RBracket {
        let mut depth = 0;
        loop {
            match tokens[at].kind {
                TokenKind::RBracket => depth += 1,
                TokenKind::LBracket => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
            at = at.checked_sub(1)?;
        }
        at = at.checked_sub(1)?;
        if tokens[at].kind != TokenKind::ColonColon {
            return None;
        }
        at = at.checked_sub(1)?;
    }
    ident(tokens.get(at)).map(|_| at)
}

/// The call around `offset` in `text`.
fn call_at(text: &str, offset: usize) -> Option<Call> {
    let (tokens, _) = lex(text, "");
    let is_around = |token: &&Token| {
        matches!(token.kind, TokenKind::Template(_))
            && token.span.start < offset
            && offset < token.span.end
    };
    if let Some(template) = tokens.iter().find(is_around) {
        let inner = tokens_in_template(text, template);
        if let Some(call) = call_in(text, offset, &inner, Some(template.span.end)) {
            return Some(call);
        }
    }
    call_in(text, offset, &tokens, None)
}

/// [`call_at`] for the tokens of a file, or of the f-string that ends at `template_end`.
fn call_in(
    text: &str,
    offset: usize,
    tokens: &[Token],
    template_end: Option<usize>,
) -> Option<Call> {
    let before =
        tokens.partition_point(|token| token.span.end <= offset && token.kind != TokenKind::Eof);
    let open = open_brackets(&tokens[..before]);
    let mut found = None;
    for (index, bracket) in open.iter().enumerate().rev() {
        match tokens[bracket.at].kind {
            TokenKind::LBrace if bracket.is_block => break,
            TokenKind::LParen => {
                if let Some(name) = name_before(tokens, bracket.at) {
                    found = Some((index, name));
                    break;
                }
            }
            _ => {}
        }
    }
    let (index, name_at) = found?;
    let kind_before = |count: usize| {
        let at = name_at.checked_sub(count)?;
        Some(&tokens[at].kind)
    };
    if kind_before(1) == Some(&TokenKind::KwFn) {
        return None;
    }
    let has_dot = kind_before(1) == Some(&TokenKind::Dot);
    let before_dot = name_at.checked_sub(2).filter(|_| has_dot);
    let bracket = &open[index];
    let label = match tokens.get(bracket.argument + 1) {
        Some(token) if token.kind == TokenKind::Colon => ident(tokens.get(bracket.argument)),
        _ => None,
    };
    Some(Call {
        name: ident(tokens.get(name_at))?,
        before_dot: before_dot.and_then(|at| ident(tokens.get(at))),
        has_dot,
        argument: bracket.commas,
        label: label.map(|(_, name)| name),
        completed: completed(text, tokens, before, &open, index, template_end),
    })
}

/// The text without the arguments of the call at `open[call]`, and with an end for its
/// statement. `after` is the first token after the cursor.
fn completed(
    text: &str,
    tokens: &[Token],
    after: usize,
    open: &[Open],
    call: usize,
    template_end: Option<usize>,
) -> String {
    let first = open
        .iter()
        .rposition(|it| it.is_block)
        .map_or(0, |index| index + 1);
    let paren = tokens[open[call].at].span.end;

    let mut result = text[..paren].to_string();
    for bracket in open[first..=call].iter().rev() {
        result.push(match tokens[bracket.at].kind {
            TokenKind::LBracket => ']',
            TokenKind::LBrace => '}',
            _ => ')',
        });
    }

    if let Some(end) = template_end {
        // The rest of the f-string starts at the `}` of the expression.
        let from = tokens[after..].first().map_or(paren, |it| it.span.start);
        let from = from
            .min(tokens[after.saturating_sub(1)].span.end)
            .max(paren);
        let rest = text[from..end].find('}').map_or(end - 1, |at| from + at);
        result.push_str(&text[rest..]);
        return result;
    }

    let mut depth = open.len() - first;
    let mut blocks = 0;
    let mut at = after;
    let mut end = String::new();
    while let Some(token) = tokens.get(at) {
        let is_first_in_line = {
            let before = &text[..token.span.start];
            before.trim_end_matches([' ', '\t']).ends_with('\n')
        };
        match token.kind {
            TokenKind::Eof => {
                let blocks = open[..first].iter();
                let blocks = blocks.filter(|it| tokens[it.at].kind == TokenKind::LBrace);
                end = format!(";{}", "}".repeat(blocks.count()));
                break;
            }
            TokenKind::RBrace if blocks == 0 => {
                // The end of a struct literal in the call, or of the block around it.
                let inner = open[first..].iter();
                let is_inner = |it: &Open| tokens[it.at].kind == TokenKind::LBrace;
                if depth == 0 || !inner.clone().any(is_inner) {
                    end = ";".to_string();
                    break;
                }
                depth -= 1;
            }
            TokenKind::RBrace => blocks -= 1,
            TokenKind::LBrace if depth == 0 && blocks == 0 => break,
            TokenKind::LBrace => blocks += 1,
            _ if blocks > 0 => {}
            TokenKind::Semi => break,
            TokenKind::Comma if depth == 0 => break,
            TokenKind::LParen | TokenKind::LBracket => depth += 1,
            TokenKind::RParen | TokenKind::RBracket => depth = depth.saturating_sub(1),
            TokenKind::KwLet
            | TokenKind::KwReturn
            | TokenKind::KwIf
            | TokenKind::KwMatch
            | TokenKind::KwFor
            | TokenKind::KwWhile
            | TokenKind::KwLoop
            | TokenKind::KwFn
            | TokenKind::KwPub
                if is_first_in_line =>
            {
                end = ";".to_string();
                break;
            }
            _ => {}
        }
        at += 1;
    }
    result.push_str(&end);
    result.push('\n');
    let rest = tokens.get(at).map_or(text.len(), |token| token.span.start);
    result.push_str(&text[rest..]);
    result
}

/// The function with its name at `start` in the file with the text `text`.
fn function_at(text: &str, start: usize) -> Option<ast::Function> {
    let (program, _) = parser::parse(text, "");
    let items = program?.items;
    let functions = items.iter().flat_map(|item| item.functions());
    let around = functions.filter(|func| {
        let rest = text.get(start..).unwrap_or_default();
        let is_named = rest.starts_with(func.name.as_str());
        is_named && !func.is_const && (func.span.start..func.span.end).contains(&start)
    });
    around
        .min_by_key(|func| func.span.end - func.span.start)
        .cloned()
}

/// The start and the end of each parameter in `signature`, in UTF-16 units.
fn places_of(params: &[String], signature: &str) -> Option<Vec<(usize, usize)>> {
    let list = format!("({}) -> ", params.join(", "));
    let length = |text: &str| text.encode_utf16().count();
    let mut at = length(&signature[..signature.find(&list)?]) + 1;
    let places = params.iter().map(|param| {
        let start = at;
        at = start + length(param) + 2;
        (start, at - 2)
    });
    Some(places.collect())
}

impl LspServer {
    pub(super) fn signature_help_response(&self, message: &Value) -> anyhow::Result<Value> {
        let (uri, line, character) = request_position(message)?;
        let text = self.document_text(&uri)?;
        let found = line_char_to_offset(&text, line, character);
        let Some(call) = found.and_then(|offset| call_at(&text, offset)) else {
            return Ok(Value::Null);
        };
        let Some(path) = uri_to_path(&uri) else {
            return Ok(Value::Null);
        };

        let mut open = self.open_files();
        let file = machine_paths::canonical_machine_path_buf(&path);
        Rc::make_mut(&mut open).insert(file, call.completed.clone());
        let (start, name) = &call.name;
        let mut names = Names::from_revision(name, open.clone(), None);
        let Some(Meaning::Declared { shown, .. }) = names.meaning(&path, *start) else {
            return Ok(Value::Null);
        };
        let text = open.get(&shown.file).cloned();
        let text = text.unwrap_or_else(|| self.text_of(&shown.file));
        let Some(func) = function_at(&text, shown.start) else {
            return Ok(Value::Null);
        };
        // `value.method(` gives the first parameter, and `module.function(` does not.
        let has_receiver = call.has_dot
            && !call.before_dot.as_ref().is_some_and(|(start, name)| {
                names.look_for(name);
                matches!(names.meaning(&path, *start), Some(Meaning::Module(_)))
            });

        let signature = render_function_signature(&func);
        let params: Vec<_> = func.params.iter().map(render_param_signature).collect();
        let places = places_of(&params, &signature).filter(|_| self.has_label_offsets);
        let labels: Vec<Value> = match places {
            Some(places) => places.iter().map(|(from, to)| json!([from, to])).collect(),
            None => params.iter().map(|param| json!(param)).collect(),
        };
        let labels = labels.into_iter().map(|label| json!({ "label": label }));
        let labelled = call.label.as_ref();
        let labelled =
            labelled.and_then(|label| func.params.iter().position(|it| it.name == *label));
        let active = labelled.unwrap_or(call.argument + usize::from(has_receiver));

        let mut shown_function = json!({
            "label": signature,
            "parameters": labels.collect::<Vec<_>>()
        });
        if let (_, Some(docs)) = symbol_docs_for_offset(&text, func.span.start) {
            shown_function["documentation"] = json!({ "kind": "markdown", "value": docs });
        }
        Ok(json!({
            "signatures": [shown_function],
            "activeSignature": 0,
            "activeParameter": active
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The call at `^`: its name, the number of the argument, its label, and the text.
    fn call(text: &str) -> Option<(String, usize, Option<String>, String)> {
        let offset = text.find('^').expect("cursor");
        let call = call_at(&text.replace('^', ""), offset)?;
        Some((call.name.1, call.argument, call.label, call.completed))
    }

    #[test]
    fn the_cursor_is_in_the_innermost_call() {
        let cases = [
            ("f(^", "f", 0),
            ("f(1, ^", "f", 1),
            ("f(1, 2^)", "f", 1),
            ("f(g(1, 2), ^)", "f", 1),
            ("f(1, g(^))", "g", 0),
            ("f([1, 2, ^", "f", 0),
            ("f((1, 2), (3, ^", "f", 1),
            ("f(\"a, b^\", 2)", "f", 0),
            ("f(1, |a, b| ^", "f", 1),
            ("f(a | b, ^", "f", 1),
            ("f(Point { x: 1, y: ^", "f", 0),
            ("fn a() -> Int { f(1, ^", "f", 1),
            ("f(|x| -> Int { x }, ^", "f", 1),
            ("f::[Int, Bool](1, ^", "f", 1),
            ("a.f(1, ^", "f", 1),
            ("A::f(1, ^", "f", 1),
            ("f(1; g(2, ^", "g", 1),
            ("print(f\"{f(1, ^)} and {2}\")", "f", 1),
            ("print(f\"{f(1)} and ^\")", "print", 0),
        ];
        for (text, name, argument) in cases {
            let found = call(text).map(|(name, argument, ..)| (name, argument));
            assert_eq!(found, Some((name.to_string(), argument)), "{text}");
        }
    }

    #[test]
    fn no_call_is_around_the_cursor() {
        for text in [
            "f(1)^",
            "f^(1)",
            "fn f(^",
            "f(|x| { x + ^ })",
            "f(|x| -> Int { x + ^ })",
            "impl A { ^",
            "(1, ^",
            "f(1; ^",
            "xs[0](^",
        ] {
            assert_eq!(call(text), None, "{text}");
        }
    }

    #[test]
    fn a_label_is_the_name_of_the_argument() {
        for (text, label) in [
            ("f(b: 1, a: ^", Some("a")),
            ("f(b^: 1)", Some("b")),
            ("f(b: 1, ^", None),
        ] {
            let found = call(text).expect(text).2;
            assert_eq!(found.as_deref(), label, "{text}");
        }
    }

    #[test]
    fn the_text_gets_an_empty_call_and_an_end() {
        for (text, expected) in [
            ("let a = f(1, ^", "let a = f();\n"),
            ("{ if a { f(1, ^", "{ if a { f();}}\n"),
            (
                "{ let a = f(1, ^\n let b = 2; }",
                "{ let a = f();\nlet b = 2; }",
            ),
            ("{ g(f(1, ^)); b }", "{ g(f())\n; b }"),
            ("{ g(f(1, ^\n}", "{ g(f());\n}"),
            (
                "{ if f(1, ^) { 1 } else { 2 } }",
                "{ if f()\n{ 1 } else { 2 } }",
            ),
            (
                "match x { A => f(^), B => 2 }",
                "match x { A => f()\n, B => 2 }",
            ),
            (
                "fn a() -> Int { if f(^) { 1 } else { 2 } }",
                "fn a() -> Int { if f()\n{ 1 } else { 2 } }",
            ),
            (
                "{ let p = P { x: f(1, ^ }; p }",
                "{ let p = P { x: f()}\n; p }",
            ),
            ("{ f(P { x: g(^) }); }", "{ f(P { x: g()})\n; }"),
            ("p(f\"{f(1, ^)} {b}\");", "p(f\"{f()} {b}\");"),
            ("p(f\"{f(1, ^} {b}\");", "p(f\"{f()} {b}\");"),
        ] {
            assert_eq!(call(text).expect(text).3, expected, "{text}");
        }
    }

    #[test]
    fn a_parameter_has_its_place_in_the_signature() {
        let params = ["aa: Int".to_string(), "a: Int".to_string()];
        let signature = "fn f(aa: Int, a: Int) -> Int";
        let places = places_of(&params, signature).expect("places");
        let texts: Vec<_> = places
            .iter()
            .map(|(from, to)| &signature[*from..*to])
            .collect();
        assert_eq!(texts, params);
        assert_eq!(places_of(&[], "fn f() -> Int"), Some(Vec::new()));
    }
}
