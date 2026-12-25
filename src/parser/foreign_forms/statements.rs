//! Statements, loops and `match` arms of other languages.

use super::expressions::is_nothing;
use super::*;
use crate::std_names::type_named;

pub(super) const FORMS: &[(&str, Find)] = &[
    ("x := 1", short_declaration),
    ("const x = 1", local_const),
    ("int x = 1", typed_declaration),
    ("let a, b = c", several_names),
    ("for (i, x) in v", tuple_loop),
    ("for (let i = 0; i < n; i++)", counting_loop),
    ("for (x of v)", loop_of),
    ("foreach x in v", foreach_loop),
    ("do { } while (a)", do_while),
    ("switch x { }", switch),
    ("try { } catch { }", try_catch),
    ("throw e", throw),
    ("go f()", go),
    ("defer f()", defer),
    ("del x", delete),
    ("# text", hash_comment),
    ("if (a) b;", body_without_braces),
    ("if a:", block_after_colon),
    ("if a = 1", assignment_in_condition),
    ("1 => x = 2", assignment_in_arm),
    ("1 = 2 in a match", equals_in_arm),
    ("case 1 => 2", case_arm),
    ("else => 2", else_arm),
];

/// Whether a statement starts with the token.
fn starts_statement(view: &View, i: usize) -> bool {
    matches!(
        view.before(i, 1),
        TokenKind::Semi | TokenKind::LBrace | TokenKind::RBrace
    )
}

/// `let`, or `let mut` when the block changes the variable later.
fn let_for(view: &View, name: &str, after: usize) -> &'static str {
    match view.changes(name, after..view.end_of_block(after)) {
        true => "let mut",
        false => "let",
    }
}

/// `x := 1` of Go and Python.
fn short_declaration(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = i.checked_sub(1)?;
    let name = view.word(first)?;
    let is_it = view.is(i, TokenKind::Colon)
        && view.is(i + 1, TokenKind::Eq)
        && view.touches_next(i)
        && starts_statement(view, first);
    is_it.then(|| {
        let word = let_for(view, name, i + 2);
        let message = format!("`:=` declares no variable: write `{word} {name} = ..`");
        Found::swap(first..i + 2, &format!("{word} {name} ="), message)
    })
}

/// `const x = 1;` in a function.
fn local_const(view: &View, i: usize, code: &str) -> Option<Found> {
    (code == "E1041" && view.is(i, TokenKind::KwConst) && starts_statement(view, i)).then(|| {
        let message = "`const` is for a constant of a module: write `let` in a function";
        Found::swap(i..i + 1, "let", message)
    })
}

/// `int x = 1;` of C and Java, `auto x = 1;`, `val x = 1;`.
fn typed_declaration(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = i.checked_sub(1)?;
    let (word, name) = (view.word(first)?, view.word(i)?);
    let is_let = view.was(first, 1, TokenKind::KwLet);
    let is_declared = view.is(i + 1, TokenKind::Eq);
    if !is_declared || !(is_let || starts_statement(view, first)) {
        return None;
    }
    let ty = match word {
        "auto" | "val" | "final" | "local" | "my" | "dim" => String::new(),
        _ => match type_named(word) {
            Some(ty) => format!(": {ty}"),
            None if is_number_type(word) => format!(": {word}"),
            None => return None,
        },
    };
    let start = first - usize::from(is_let);
    let keyword = let_for(view, name, i + 1);
    let message = format!("a variable starts with `let`: write `{keyword} {name}{ty} = ..`");
    let by = format!("{keyword} {name}{ty}");
    let found = Found::swap(start..i + 1, &by, message);
    Some(found)
}

/// `let a, b = f();`
fn several_names(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = i.checked_sub(1)?;
    if !view.is(i, TokenKind::Comma) || !view.was(first, 1, TokenKind::KwLet) {
        return None;
    }
    let equals = (i..view.tokens.len()).find(|it| view.is(*it, TokenKind::Eq))?;
    let is_name = |it: usize| match (it - first) % 2 {
        0 => view.word(it).is_some(),
        _ => view.is(it, TokenKind::Comma),
    };
    if !(first..equals).all(is_name) {
        return None;
    }
    let mut end = view.end_from(equals + 1, |_| false);
    let has_several = view.is(end, TokenKind::Comma);
    while view.is(end, TokenKind::Comma) {
        end = view.end_from(end + 1, |_| false);
    }
    let mut becomes = vec![text("("), Part::Tokens(first..equals), text(") = ")];
    match has_several {
        true => becomes.extend([text("("), Part::Tokens(equals + 1..end), text(")")]),
        false => becomes.push(Part::Tokens(equals + 1..end)),
    }
    let message = "several variables are a tuple: write `let (a, b) = ..`";
    Some(Found::new(first..end, becomes, message))
}

/// `for (i, x) in v.enumerate() { .. }`: a loop has one variable.
fn tuple_loop(view: &View, i: usize, _: &str) -> Option<Found> {
    // Go: `for i, x := range v`.
    let is_list = view.is(i, TokenKind::Comma) && view.was(i, 2, TokenKind::KwFor);
    let (open, names, after) = match view.kind(i) {
        TokenKind::LParen if view.was(i, 1, TokenKind::KwFor) => {
            (i, view.elements(i)?, view.closer(i)? + 1)
        }
        _ if is_list => {
            let after = (i..view.tokens.len())
                .find(|it| matches!(view.kind(*it), TokenKind::KwIn | TokenKind::Colon))?;
            let name = |it: usize| it..it + 1;
            let names = (i - 1..after).step_by(2).map(name).collect();
            (i - 1, names, after)
        }
        _ => return None,
    };
    let is_go = view.is(after, TokenKind::Colon)
        && view.is(after + 1, TokenKind::Eq)
        && view.word(after + 2) == Some("range");
    if !(view.is(after, TokenKind::KwIn) || is_go) || names.len() < 2 {
        return None;
    }
    let names: Option<Vec<&str>> = names
        .into_iter()
        .map(|it| match view.kind(it.start) {
            TokenKind::Underscore if it.len() == 1 => Some("_"),
            _ if it.len() == 1 => view.word(it.start),
            _ => None,
        })
        .collect();
    let names = names?;
    let mut values = after + 1 + usize::from(is_go) * 2..0;
    values.end = view.end_from(values.start, |it| view.is(it, TokenKind::LBrace));
    if !view.is(values.end, TokenKind::LBrace) {
        return None;
    }
    let mut becomes = Vec::new();
    // `for i, x := range v` has the index and the value, as `enumerate` has.
    let is_call = |name: &str| {
        let last = values.end.wrapping_sub(3);
        view.word(last) == Some(name) && view.is(values.end - 1, TokenKind::RParen)
    };
    let is_function = |name: &str| {
        view.word(values.start) == Some(name) && view.is(values.start + 1, TokenKind::LParen)
    };
    let argument = values.start + 2..values.end - 1;
    let (fields, is_known): (Option<[&str; 2]>, bool) = if is_go {
        if names[0] == "_" && names.len() == 2 {
            becomes.push(text(&format!("{} in ", names[1])));
            becomes.push(Part::Tokens(values.clone()));
            let message = "a loop is `for x in values`";
            return Some(Found::new(open..values.end, becomes, message));
        }
        (Some(["index", "value"]), false)
    } else if is_call("enumerate") || is_function("enumerate") {
        (Some(["index", "value"]), true)
    } else if is_call("entries") || is_call("items") {
        (Some(["key", "value"]), !is_call("items"))
    } else if is_call("zip") || is_function("zip") {
        (Some(["left", "right"]), is_call("zip"))
    } else {
        (None, false)
    };
    let item = view.unused_name(match fields {
        Some(["key", _]) => "entry",
        Some(["index", _]) => "item",
        _ => "pair",
    });
    if fields.is_some() && names.len() != 2 {
        return None;
    }
    becomes.push(text(&format!("{item} in ")));
    if is_go {
        becomes.extend(view.operand(values.clone()));
        becomes.push(text(".enumerate()"));
    } else if is_function("enumerate") && !argument.is_empty() {
        becomes.extend(view.operand(argument));
        becomes.push(text(".enumerate()"));
    } else if is_call("items") {
        becomes.push(Part::Tokens(values.start..values.end - 3));
        becomes.push(text("entries()"));
    } else {
        becomes.push(Part::Tokens(values.clone()));
    }
    let bound: Vec<String> = match fields {
        Some(fields) => {
            let of_field = names.iter().zip(fields).filter(|(name, _)| **name != "_");
            let of_field = of_field.map(|(name, field)| format!("let {name} = {item}.{field};"));
            of_field.collect()
        }
        None => vec![format!("let ({}) = {item};", names.join(", "))],
    };
    becomes.push(text(&format!(" {{ {}", bound.join(" "))));
    let message = "a loop has one variable: take the parts of its value in the block";
    let found = Found::new(open..values.end + 1, becomes, message).help(
        "an item of `v.enumerate()` has the fields `index` and `value`, an entry of a `Map` has `key` and `value`, and a tuple is `let (a, b) = pair;`",
    );
    Some(found.guess_if(!is_known))
}

/// `for (let i = 0; i < n; i++)` of C and JavaScript, `for i := 0; i < n; i++` of Go.
fn counting_loop(view: &View, i: usize, _: &str) -> Option<Found> {
    let in_parentheses = view.is(i, TokenKind::LParen) && view.was(i, 1, TokenKind::KwFor);
    let (first, end) = match in_parentheses {
        true => (i, view.closer(i)? + 1),
        false => {
            let first = (0..i)
                .rev()
                .take(4)
                .find(|it| view.is(*it, TokenKind::KwFor))?
                + 1;
            let body = (first..view.tokens.len()).find(|it| view.is(*it, TokenKind::LBrace))?;
            (first, body)
        }
    };
    let inner = first + usize::from(in_parentheses)..end - usize::from(in_parentheses);
    let semis: Vec<usize> = inner
        .clone()
        .filter(|it| view.is(*it, TokenKind::Semi))
        .collect();
    let [one, two] = semis[..] else {
        return None;
    };
    let head = || {
        // `let mut i: Int = 0`, `int i = 0`, `i := 0`
        let equals = (inner.start..one).find(|it| view.is(*it, TokenKind::Eq))?;
        let name = (inner.start..equals).rev().find(|it| {
            view.word(*it).is_some()
                && !view.was(*it, 1, TokenKind::Colon)
                && matches!(view.kind(it + 1), TokenKind::Colon | TokenKind::Eq)
        })?;
        let name = view.word(name)?;
        let limit = view.word(one + 1) == Some(name);
        let dots = match view.kind(one + 2) {
            TokenKind::Lt if limit => "..",
            TokenKind::Le if limit => "..=",
            _ => return None,
        };
        let step = view.text(two + 1..inner.end).replace(' ', "");
        let steps = [
            format!("{name}++"),
            format!("++{name}"),
            format!("{name}+=1"),
            format!("{name}={name}+1"),
        ];
        steps.contains(&step).then_some((name, dots, equals))
    };
    // The body has a block, or one statement without braces.
    let close = view.end_of_statement(end);
    let while_help = "a loop with other steps is a `while` with a variable of its own: `let mut i = 0; while i < n { ..; i += 2; }`";
    let message = "a loop is `for x in values`: write `for i in 0..n`";
    let Some((name, dots, equals)) = head() else {
        let found = Found::swap(first - 1..end, "loop", message);
        return Some(found.help(while_help).without_fix());
    };
    let limit = one + 3..two;
    // The range is computed once, and the variable of a loop does not change.
    let body = || end..close;
    let is_fixed = limit.clone().all(|it| match view.kind(it) {
        TokenKind::Ident(name) if view.was(it, 1, TokenKind::Dot) => is_length(name),
        TokenKind::Ident(name) if view.is(it + 1, TokenKind::Dot) => {
            !view.changes(name, body()) && keeps_length(view, name, body())
        }
        TokenKind::Ident(name) => !view.changes(name, body()),
        // `v.len()`
        TokenKind::LParen => view.is(it + 1, TokenKind::RParen),
        kind => matches!(kind, TokenKind::Int(_) | TokenKind::Dot | TokenKind::RParen),
    });
    let becomes = vec![
        text(&format!("{name} in ")),
        Part::Tokens(equals + 1..one),
        text(dots),
        Part::Tokens(limit),
    ];
    let found = Found::new(first..end, becomes, message).help(while_help);
    Some(found.guess_if(!is_fixed || view.changes(name, body())))
}

fn is_length(name: &str) -> bool {
    matches!(name, "len" | "length" | "size")
}

/// Whether the tokens of `body` only read the elements and the length of `name`.
fn keeps_length(view: &View, name: &str, body: Range<usize>) -> bool {
    let mut uses = body.filter(|it| view.word(*it) == Some(name));
    uses.all(|it| {
        view.is(it + 1, TokenKind::LBracket)
            || (view.is(it + 1, TokenKind::Dot)
                && view
                    .word(it + 2)
                    .is_some_and(|it| is_length(it) || it == "get"))
    })
}

/// `for (let x of v)` of JavaScript, `for (auto x : v)` of C++, `for x of v`.
fn loop_of(view: &View, i: usize, _: &str) -> Option<Found> {
    let message = "a loop is `for x in values`";
    let is_of = |it: usize| {
        view.word(it) == Some("of") || matches!(view.kind(it), TokenKind::Colon | TokenKind::KwIn)
    };
    if view.word(i) == Some("of") && view.was(i, 2, TokenKind::KwFor) {
        return Some(Found::swap(i..i + 1, "in", message));
    }
    if !view.is(i, TokenKind::LParen) || !view.was(i, 1, TokenKind::KwFor) {
        return None;
    }
    let close = view.closer(i)?;
    let of = (i + 2..close).find(|it| is_of(*it))?;
    let name = view.word(of - 1)?;
    // `let`, `const`, `final String` .. before the name.
    let is_head = |it: usize| {
        view.word(it).is_some()
            || matches!(
                view.kind(it),
                TokenKind::KwLet | TokenKind::KwConst | TokenKind::KwMut
            )
    };
    // `for (x in v)` has the error `E1326`.
    let is_only_in_parens = of == i + 2 && view.is(of, TokenKind::KwIn);
    if is_only_in_parens || !(i + 1..of - 1).all(is_head) {
        return None;
    }
    let becomes = vec![text(&format!("{name} in ")), Part::Tokens(of + 1..close)];
    Some(Found::new(i..close + 1, becomes, message))
}

/// `foreach x in v`.
fn foreach_loop(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = i.checked_sub(1)?;
    let is_it = view.word(first) == Some("foreach")
        && view.word(i).is_some()
        && view.is(i + 1, TokenKind::KwIn);
    is_it.then(|| {
        let message = "a loop is `for x in values`";
        Found::swap(first..i, "for", message)
    })
}

/// `do { .. } while (a);`
fn do_while(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = i.checked_sub(1)?;
    if view.word(first) != Some("do") || !view.is(i, TokenKind::LBrace) {
        return None;
    }
    let close = view.closer(i)?;
    if !view.is(close + 1, TokenKind::KwWhile) {
        return None;
    }
    let condition = close + 2..view.end_from(close + 2, |_| false);
    let end = condition.end + usize::from(view.is(condition.end, TokenKind::Semi));
    let is_open =
        close > i + 1 && !matches!(view.kind(close - 1), TokenKind::Semi | TokenKind::RBrace);
    let mut becomes = vec![text("loop "), Part::Tokens(i..close)];
    becomes.push(text(if is_open { "; if !" } else { " if !" }));
    becomes.extend(view.operand(condition));
    becomes.push(text(" { break; } }"));
    let message = "AICore has no `do`: write `loop { ..; if !a { break; } }`";
    // `continue` goes to the start of the `loop`, and does not look at the condition.
    let has_continue = (i..close).any(|it| view.is(it, TokenKind::KwContinue));
    Some(Found::new(first..end, becomes, message).guess_if(has_continue))
}

/// The statement that has the token `i` in it, when it starts with one of the words.
fn statement_with(view: &View, i: usize, words: &[&str]) -> Option<usize> {
    let start = view.start_of_statement(i.checked_sub(1)?);
    let is_word = view.word(start).is_some_and(|word| words.contains(&word));
    let is_it =
        is_word && !view.is(start + 1, TokenKind::Eq) && !view.is(start + 1, TokenKind::Dot);
    is_it.then_some(start)
}

fn switch(view: &View, i: usize, _: &str) -> Option<Found> {
    let start = statement_with(view, i, &["switch"])?;
    let end = view.end_of_statement(start);
    view.is(end.checked_sub(1)?, TokenKind::RBrace).then(|| {
        let message = "AICore has no `switch`: write `match x { 1 => a, 2 | 3 => b, _ => c }`";
        Found::swap(start..end, "", message)
            .help(
                "an arm of a `match` ends by itself, without a `break`, and all values need an arm",
            )
            .without_fix()
    })
}

fn try_catch(view: &View, i: usize, _: &str) -> Option<Found> {
    let start = statement_with(view, i, &["try"])?;
    if !view.is(start + 1, TokenKind::LBrace) {
        return None;
    }
    let mut end = view.end_of_statement(start);
    while matches!(view.word(end), Some("catch" | "except" | "finally")) {
        end = view.end_of_statement(end);
    }
    let message = "AICore has no exceptions: a function that can fail gives a `Result[T, E]`";
    Some(
        Found::swap(start..end, "", message)
            .help("`f()?` gives an error on to the caller, and `match f() { Ok(value) => a, Err(error) => b }` handles it")
            .without_fix(),
    )
}

fn throw(view: &View, i: usize, _: &str) -> Option<Found> {
    let start = statement_with(view, i, &["throw", "raise"])?;
    let end = view.end_from(start + 1, |_| false);
    let becomes = vec![text("return Err("), Part::Tokens(start + 1..end), text(")")];
    let message =
        "AICore has no exceptions: write `return Err(e)` in a function that gives a `Result[T, E]`";
    Some(
        Found::new(start..end, becomes, message)
            .help("`panic(\"text\")` stops the program, for an error that nobody can handle")
            .guess_if(true),
    )
}

fn go(view: &View, i: usize, _: &str) -> Option<Found> {
    let start = statement_with(view, i, &["go"])?;
    let end = view.end_of_statement(start);
    let message = "AICore has no `go`: write `concurrent.try_spawn(|| -> () { f() })` with `import std.concurrent;`";
    Some(
        Found::swap(start..end, "", message)
            .help("`concurrent.join(task)` waits for the task and gives its result")
            .without_fix(),
    )
}

fn defer(view: &View, i: usize, _: &str) -> Option<Found> {
    let start = statement_with(view, i, &["defer"])?;
    let end = view.end_of_statement(start);
    let message =
        "AICore has no `defer`: a value with an `impl Drop` cleans up at the end of its block";
    Some(
        Found::swap(start..end, "", message)
            .help("`impl Drop[Lease] { fn drop(self: Lease) -> () { .. } }` runs on each way out of the block")
            .without_fix(),
    )
}

/// `del x;` of Python, `delete x;` of C++.
fn delete(view: &View, i: usize, _: &str) -> Option<Found> {
    let start = statement_with(view, i, &["del", "delete"])?;
    let end = view.end_of_statement(start);
    let message = "AICore frees a value at the end of its block";
    let is_name = view.word(start + 1).is_some() && view.is(start + 2, TokenKind::Semi);
    let found = Found::swap(start..end, "", message)
        .help("`map.remove(m, key)` takes one entry out of a `Map`, and `vec.remove_at(v, index)` one value out of a `Vec`");
    Some(match is_name {
        true => found.guess_if(true),
        false => found.without_fix(),
    })
}

/// `# text` of Python and of a shell.
fn hash_comment(view: &View, i: usize, _: &str) -> Option<Found> {
    if !view.is(i, TokenKind::Hash) || view.is(i + 1, TokenKind::LBracket) {
        return None;
    }
    let end = view.end_of_line(i);
    if view.touches_next(i) && matches!(view.word(i + 1), Some("include" | "define")) {
        let message = "AICore has no preprocessor";
        let help = "`import std.io;` makes the functions of a module visible, and `const LIMIT: Int = 5;` is a constant";
        return Some(Found::swap(i..end, "", message).help(help).without_fix());
    }
    let mut found = Found::new(i..end, Vec::new(), "a comment starts with `//`");
    let hash = view.span(i);
    found.place = Some(hash);
    found.replacement = Some("//".to_string());
    Some(found)
}

/// `if (a) b;`, `else b;`, `while (a) b;`
fn body_without_braces(view: &View, i: usize, code: &str) -> Option<Found> {
    let last = i.checked_sub(1)?;
    let is_body = match view.kind(last) {
        TokenKind::KwElse => true,
        TokenKind::RParen => {
            let head = view.opener(last)?;
            matches!(
                view.before(head, 1),
                TokenKind::KwIf | TokenKind::KwWhile | TokenKind::KwFor
            )
        }
        _ => false,
    };
    let is_statement = view.starts_expression(i)
        || matches!(
            view.kind(i),
            TokenKind::KwReturn | TokenKind::KwBreak | TokenKind::KwContinue
        );
    if code != "E1029" || !is_body || !is_statement || view.word(i).is_some_and(is_operator) {
        return None;
    }
    let end = view.end_from(i, |_| false);
    if !view.is(end, TokenKind::Semi) {
        return None;
    }
    let becomes = vec![text("{ "), Part::Tokens(i..end + 1), text(" }")];
    let message = "a block needs its braces: write `if a { b; }`";
    Some(Found::new(i..end + 1, becomes, message))
}

fn is_operator(word: &str) -> bool {
    matches!(word, "and" | "or" | "is" | "not" | "mod" | "div" | "xor")
}

/// `if a:` and the lines after it, of Python.
fn block_after_colon(view: &View, i: usize, code: &str) -> Option<Found> {
    let is_it = matches!(code, "E1029" | "E1041" | "E1030")
        && view.is(i, TokenKind::Colon)
        && view.starts_line(i + 1);
    let start = view.start_of_statement(i);
    let is_block = matches!(
        view.kind(start),
        TokenKind::KwIf
            | TokenKind::KwElse
            | TokenKind::KwWhile
            | TokenKind::KwFor
            | TokenKind::KwMatch
    );
    (is_it && is_block).then(|| {
        let message = "a block is in braces: write `if a { .. }`, without a `:`";
        Found::swap(i..i + 1, "", message)
            .help("the indentation of a line has no meaning")
            .last()
    })
}

/// `if a = 1 { .. }`
fn assignment_in_condition(view: &View, i: usize, code: &str) -> Option<Found> {
    let is_condition = matches!(
        view.before(view.start_of_statement(i), 0),
        TokenKind::KwIf | TokenKind::KwWhile
    );
    (code == "E1029" && view.is(i, TokenKind::Eq) && is_condition).then(|| {
        let message = "`=` gives a variable a new value: write `==` to compare";
        Found::swap(i..i + 1, "==", message).guess_if(true)
    })
}

/// `1 => x = 2,`
fn assignment_in_arm(view: &View, i: usize, _: &str) -> Option<Found> {
    super::super::assignment_operator(view.kind(i))?;
    let start = view.start_of(i.checked_sub(1)?);
    if !view.was(start, 1, TokenKind::FatArrow) {
        return None;
    }
    let end = view.end_from(i + 1, |_| false);
    let becomes = vec![text("{ "), Part::Tokens(start..end), text("; }")];
    let message = "an assignment is a statement: write `1 => { x = 2; },`";
    Some(Found::new(start..end, becomes, message))
}

/// `match n { 1 = 2 }`
fn equals_in_arm(view: &View, i: usize, code: &str) -> Option<Found> {
    (code == "E1044" && view.is(i, TokenKind::Eq)).then(|| {
        let message = "an arm of a `match` has `=>` before its value";
        Found::swap(i..i + 1, "=>", message)
    })
}

/// `case 1 => 2` of Scala, Swift and C.
fn case_arm(view: &View, i: usize, code: &str) -> Option<Found> {
    let first = i.checked_sub(1)?;
    (code == "E1044" && matches!(view.word(first), Some("case" | "when"))).then(|| {
        let message = "an arm of a `match` starts with its pattern: write `1 => a`";
        let place = view.span(first).start;
        Found::swap(first..i, "", message).with_place(place, view.span(i).start)
    })
}

/// `else => 2` of Kotlin and Zig.
fn else_arm(view: &View, i: usize, _: &str) -> Option<Found> {
    let is_arm = view.is(i, TokenKind::KwElse)
        && matches!(
            view.kind(i + 1),
            TokenKind::FatArrow | TokenKind::Arrow | TokenKind::Colon
        );
    is_arm.then(|| {
        let message = "the arm for all other values is `_ => ..`";
        Found::swap(i..i + 1, "_", message)
    })
}

/// Whether the tokens name no value, for a type such as `Int | null`.
pub(super) fn is_no_value(view: &View, range: &Range<usize>) -> bool {
    range.len() == 1 && is_nothing(view, range.start)
}

/// Whether `word` is a type of AICore that other languages write before a name.
fn is_number_type(word: &str) -> bool {
    crate::const_eval::IntKind::from_type_name(word).is_some()
        || ["Bool", "Char", "Float", "Float32", "Float64", "String"].contains(&word)
}
