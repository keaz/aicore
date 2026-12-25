//! Declarations and imports of other languages.

use super::*;

pub(super) const FORMS: &[(&str, Find)] = &[
    ("def f()", function_word),
    ("class C { }", class),
    ("interface I { }", interface),
    ("type C struct { }", go_type),
    ("export fn f()", visibility_word),
    ("static X: Int = 1;", static_item),
    ("use std::io;", rust_use),
    ("fn f() { } import std.io;", late_import),
    ("import std::io;", import_path),
    ("from std import io;", python_from),
    ("import { a } from \"b\";", named_import),
    ("import std.io.{a};", import_list),
    ("import std.io as io;", import_as),
    ("import std.io", import_without_semicolon),
];

/// The word before an item, at the place where the parser wants one.
fn item_word<'t>(view: &View<'t>, i: usize, code: &str) -> Option<&'t str> {
    let word = view.word(i)?;
    (code == "E1003" && view.is_top_level(i)).then_some(word)
}

/// `def f()`, `func f()`, `function f()`.
fn function_word(view: &View, i: usize, code: &str) -> Option<Found> {
    // `async def f()`
    let word = match code {
        "E1052" => view.word(i)?,
        _ => item_word(view, i, code)?,
    };
    let is_word = matches!(word, "def" | "func" | "function" | "fun" | "proc" | "sub");
    let is_function = view.word(i + 1).is_some()
        && matches!(
            view.kind(i + 2),
            TokenKind::LParen | TokenKind::Lt | TokenKind::LBracket
        );
    (is_word && is_function).then(|| {
        let message = format!("`{word}` is no keyword: a function starts with `fn`");
        Found::swap(i..i + 1, "fn", message).help("`fn add(a: Int, b: Int) -> Int { a + b }`")
    })
}

/// `class C { a: Int }`. A class with methods is a struct and an `impl`.
fn class(view: &View, i: usize, code: &str) -> Option<Found> {
    let word = item_word(view, i, code)?;
    if !matches!(word, "class" | "record" | "object") || view.word(i + 1).is_none() {
        return None;
    }
    let end = view.end_of_statement(i);
    let message = format!(
        "AICore has no `{word}`: write a `struct` for the fields, and an `impl` for the methods"
    );
    let help = "`struct Point { x: Int }` and `impl Point { fn moved(self: Point, by: Int) -> Point { .. } }`";
    let is_field = |field: &Range<usize>| {
        view.word(field.start).is_some() && view.is(field.start + 1, TokenKind::Colon)
    };
    let fields = view
        .is(i + 2, TokenKind::LBrace)
        .then(|| view.elements(i + 2));
    let has_only_fields = fields
        .flatten()
        .is_some_and(|it| !it.is_empty() && it.iter().all(is_field))
        && !(i + 2..end).any(|it| matches!(view.kind(it), TokenKind::LParen | TokenKind::Semi));
    Some(match has_only_fields {
        true => Found::swap(i..i + 1, "struct", message).help(help),
        false => Found::swap(i..end, "", message).help(help).without_fix(),
    })
}

/// `interface I { .. }` of Java, Go and TypeScript, `protocol I { .. }` of Swift.
fn interface(view: &View, i: usize, code: &str) -> Option<Found> {
    let word = item_word(view, i, code)?;
    if !matches!(word, "interface" | "protocol") || view.word(i + 1).is_none() {
        return None;
    }
    let name = view.word(i + 1)?;
    let message = format!("AICore has no `{word}`: write a `trait`");
    let help = format!(
        "`trait {name}[T] {{ fn area(self: T) -> Int; }}`, and `impl {name}[Square] {{ .. }}` for each type"
    );
    let found = Found::swap(i..view.end_of_statement(i), "", message);
    Some(found.help(help).without_fix())
}

/// `type C struct { a: Int }` of Go. The error is at `struct`.
fn go_type(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = i.checked_sub(2)?;
    let name = view.word(first + 1)?;
    if !view.is(first, TokenKind::KwType) {
        return None;
    }
    if view.word(i) == Some("interface") {
        let message = "AICore has no `interface`: write a `trait`";
        let help = format!("`trait {name}[T] {{ fn area(self: T) -> Int; }}`");
        let found = Found::swap(first..view.end_of_statement(i), "", message);
        return Some(found.help(help).without_fix());
    }
    view.is(i, TokenKind::KwStruct).then(|| {
        let by = format!("struct {name}");
        let message = format!("a struct starts with its keyword: write `{by} {{ .. }}`");
        Found::swap(first..i + 1, &by, message)
    })
}

/// `export fn f()`, `public fn f()`, `private fn f()`.
fn visibility_word(view: &View, i: usize, code: &str) -> Option<Found> {
    let word = item_word(view, i, code)?;
    let by = match word {
        "export" | "public" => "pub",
        "private" => "priv",
        "internal" => "pub(crate)",
        _ => return None,
    };
    let is_item = matches!(
        view.kind(i + 1),
        TokenKind::KwFn
            | TokenKind::KwAsync
            | TokenKind::KwStruct
            | TokenKind::KwEnum
            | TokenKind::KwTrait
            | TokenKind::KwType
            | TokenKind::KwConst
    ) || view.word(i + 1).is_some();
    is_item.then(|| {
        let message = format!("`{word}` is no keyword: write `{by}`");
        Found::swap(i..i + 1, by, message)
    })
}

/// `static X: Int = 1;`, and a `let` or `var` outside of a function.
fn static_item(view: &View, i: usize, code: &str) -> Option<Found> {
    let is_let = view.is(i, TokenKind::KwLet);
    let is_word = matches!(view.word(i), Some("static" | "var" | "final" | "val"));
    if code != "E1003" || !(is_let || is_word) || !view.is_top_level(i) {
        return None;
    }
    let is_mutable = view.is(i + 1, TokenKind::KwMut) || view.word(i) == Some("var");
    let name = i + 1 + usize::from(view.is(i + 1, TokenKind::KwMut));
    view.word(name)?;
    let has_type = view.is(name + 1, TokenKind::Colon);
    let message = "a module has constants and no variables: write `const LIMIT: Int = 1;`";
    let found = match has_type && !is_mutable {
        true => Found::swap(i..i + 1, "const", message),
        false => Found::swap(i..view.end_of_statement(i), "", message).without_fix(),
    };
    Some(found.help(match is_mutable {
        true => "a function that changes a value gets it as a parameter, `count: RefMut[Int]`",
        false => "a constant needs its type, and a value that the compiler can compute",
    }))
}

/// The module of `std` in a path such as `std.io.print_int`, or the whole path.
fn module_of(path: &[&str]) -> String {
    let len = match path.first() {
        Some(&"std") => path.len().min(2),
        _ => path.len(),
    };
    path[..len].join(".")
}

/// The names of a path from `i`, with `.` or `::` between them, and the token after it.
fn path_from<'t>(view: &View<'t>, i: usize) -> Option<(Vec<&'t str>, usize)> {
    let mut path = vec![view.word(i)?];
    let mut at = i + 1;
    while matches!(view.kind(at), TokenKind::Dot | TokenKind::ColonColon) {
        let Some(name) = view.word(at + 1) else {
            break;
        };
        path.push(name);
        at += 2;
    }
    Some((path, at))
}

/// The import of the module at `at`. All names of a module of `std` are then visible.
fn import(view: &View, start: usize, path: &[&str], end: usize) -> Option<Found> {
    let module = module_of(path);
    let has_semi = view.is(end, TokenKind::Semi);
    // An import after an item moves to the start of the file.
    let is_late = !view.is_before_items(start);
    let by = match is_late {
        true => String::new(),
        false => format!("import {module};"),
    };
    let mut found = Found::swap(start..end + usize::from(has_semi), &by, String::new());
    found.import = is_late.then_some(module);
    let found = found.help("an import makes all public names of the module visible, `print_int(1)` as well as `io.print_int(1)`");
    let is_known = path.first() == Some(&"std") && path.len() > 1;
    Some(found.guess_if(!is_known))
}

fn with_message(found: Option<Found>, message: &str) -> Option<Found> {
    found.map(|mut found| {
        found.message = message.to_string();
        found
    })
}

/// The token after a list in braces, or `end`.
fn after_list(view: &View, end: usize) -> usize {
    let open = end
        + usize::from(matches!(
            view.kind(end),
            TokenKind::Dot | TokenKind::ColonColon
        ));
    match view.kind(open) {
        TokenKind::LBrace => view.closer(open).map_or(end, |it| it + 1),
        TokenKind::Star => open + 1,
        _ => end,
    }
}

/// `use std::io;`, `use std::io::{a, b};` of Rust, `using std.io;` of C#.
fn rust_use(view: &View, i: usize, code: &str) -> Option<Found> {
    let word = item_word(view, i, code)?;
    if !matches!(word, "use" | "using" | "require" | "include") {
        return None;
    }
    let (path, end) = path_from(view, i + 1)?;
    let message = "a module comes in with `import`: write `import std.io;`";
    with_message(import(view, i, &path, after_list(view, end)), message)
}

/// An `import` after the first item.
fn late_import(view: &View, i: usize, code: &str) -> Option<Found> {
    if code != "E1003" || !view.is(i, TokenKind::KwImport) || !view.is_top_level(i) {
        return None;
    }
    let (path, end) = path_from(view, i + 1)?;
    if view.word(end) == Some("as") {
        return renamed_import(view, i, &path, end);
    }
    let message = "the imports of a file come before its first item";
    let after = after_list(view, end);
    let mut found = with_message(import(view, i, &path, after), message)?;
    if after == end {
        found.fix = Some(Confidence::Certain);
    }
    Some(found)
}

/// `import std::io;`: the error is at `::`.
fn import_path(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = view.start_of_statement(i.checked_sub(1)?);
    if !view.is(i, TokenKind::ColonColon) || !view.is(first, TokenKind::KwImport) {
        return None;
    }
    let (path, end) = path_from(view, first + 1)?;
    let message = "the names of a module have a `.` between them: write `import std.io;`";
    with_message(import(view, first, &path, after_list(view, end)), message)
}

/// `from std import io;`, `from std.io import print_int` of Python.
fn python_from(view: &View, i: usize, code: &str) -> Option<Found> {
    if item_word(view, i, code)? != "from" {
        return None;
    }
    let (mut path, at) = path_from(view, i + 1)?;
    if !view.is(at, TokenKind::KwImport) {
        return None;
    }
    let mut end = at + 1;
    while view.word(end).is_some() || matches!(view.kind(end), TokenKind::Comma | TokenKind::Star) {
        end += 1;
        if view.starts_line(end) {
            break;
        }
    }
    // `from std import io, fs` has two modules.
    let is_one = end == at + 2;
    if path.len() == 1 {
        path.push(view.word(at + 1)?);
    }
    let message = "a module comes in with `import`: write `import std.io;`";
    let found = with_message(import(view, i, &path, end), message);
    found.map(|it| it.guess_if(!is_one))
}

/// `import { a } from "b";` of JavaScript, `import "fmt"` of Go.
fn named_import(view: &View, i: usize, _: &str) -> Option<Found> {
    let first = i.checked_sub(1)?;
    let is_it = matches!(
        view.kind(i),
        TokenKind::LBrace | TokenKind::String(_) | TokenKind::Star | TokenKind::LParen
    );
    (is_it && view.is(first, TokenKind::KwImport)).then(|| {
        let end = match view.end_of_line(i) {
            end if view.is(end - 1, TokenKind::Semi) => end,
            _ => view.end_from(after_list(view, i).max(i + 1), |it| view.starts_line(it)),
        };
        Found::swap(first..end, "", "an import names a module: write `import std.io;`")
            .help("the modules of `std` are in `docs/std-api/`; a module of your own is `import app.names;`")
            .without_fix()
    })
}

/// `import std.io.{a, b};`, `import std.io.*;`
fn import_list(view: &View, i: usize, code: &str) -> Option<Found> {
    let is_list = matches!(view.kind(i), TokenKind::LBrace | TokenKind::Star);
    let first = view.start_of_statement(i.checked_sub(1)?);
    if code != "E1050" || !is_list || !view.is(first, TokenKind::KwImport) {
        return None;
    }
    let (path, end) = path_from(view, first + 1)?;
    let message = "an import has no list of names: write `import std.io;`";
    with_message(import(view, first, &path, after_list(view, end)), message)
}

/// `import std.io as io;`
fn import_as(view: &View, i: usize, code: &str) -> Option<Found> {
    let first = view.start_of_statement(i.checked_sub(1)?);
    let is_it = code == "E1002" && view.word(i) == Some("as");
    if !is_it || !view.is(first, TokenKind::KwImport) {
        return None;
    }
    let (path, _) = path_from(view, first + 1)?;
    renamed_import(view, first, &path, i)
}

/// The import at `first` with another name after the `as` at `i`.
fn renamed_import(view: &View, first: usize, path: &[&str], i: usize) -> Option<Found> {
    let name = view.word(i + 1)?;
    let is_same = path.last() == Some(&name);
    let message =
        "an imported module has one name, its last one: `io.print_int(1)` for `import std.io;`";
    let found = with_message(import(view, first, path, i + 2), message)?;
    Some(match is_same {
        true => found,
        false => found.without_fix(),
    })
}

/// `import std.io` at the end of its line.
fn import_without_semicolon(view: &View, i: usize, code: &str) -> Option<Found> {
    let last = i.checked_sub(1)?;
    let first = view.start_of_import(last)?;
    let is_it = matches!(code, "E1001" | "E1002") && view.word(last).is_some();
    if !is_it || !view.starts_line(i) {
        return None;
    }
    let word = view.text(first..first + 1);
    let end = view.span(last).end;
    let becomes = vec![Part::Tokens(first..i), text(";")];
    let mut found = Found::new(first..i, becomes, format!("expected ';' after the {word}"));
    found.place = Some(Span::new(end, end));
    found.replacement = Some(";".to_string());
    Some(found)
}

impl View<'_> {
    /// Whether only the module and imports are before the token `i`.
    fn is_before_items(&self, i: usize) -> bool {
        let mut at = 0;
        while at < i {
            if !matches!(self.kind(at), TokenKind::KwModule | TokenKind::KwImport) {
                return false;
            }
            at = self.end_of_statement(at).max(at + 1);
        }
        true
    }

    /// The `import` or `module` of the path that ends at `last`.
    fn start_of_import(&self, last: usize) -> Option<usize> {
        let mut at = last;
        while self.was(at, 1, TokenKind::Dot) {
            at = at.checked_sub(2)?;
        }
        let first = at.checked_sub(1)?;
        matches!(self.kind(first), TokenKind::KwImport | TokenKind::KwModule).then_some(first)
    }
}
