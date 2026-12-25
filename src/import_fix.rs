//! The fix that adds an `import` to a file.

use crate::diagnostics::{Confidence, SuggestedFix};
use crate::lexer::{lex, TokenKind};

/// Byte offset where a new `import` line goes in `source`: after the last import before the
/// first item, else after the `module` line, else at the start of the file.
fn insertion_offset(source: &str) -> usize {
    let (tokens, _) = lex(source, "");
    let mut offset = 0;
    let mut at = 0;
    while let Some(first) = tokens.get(at) {
        let is_module = at == 0 && first.kind == TokenKind::KwModule;
        if !is_module && first.kind != TokenKind::KwImport {
            break;
        }
        let rest = &tokens[at..];
        let Some(length) = rest.iter().position(|it| it.kind == TokenKind::Semi) else {
            break;
        };
        offset = rest[length].span.end;
        at += length + 1;
    }
    // The line goes on with a comment, or with an item that stays after the import.
    let line = source[offset..].split_inclusive('\n').next();
    let line = line.unwrap_or_default();
    let rest = line.trim();
    match offset > 0 && (rest.is_empty() || rest.starts_with("//")) {
        true => offset + line.len(),
        false => offset,
    }
}

/// Inserts `import <module>;` into the file with the text `source`.
pub fn import_fix(source: &str, module: &str) -> SuggestedFix {
    let offset = insertion_offset(source);
    // A file that does not end in a newline needs one before the import.
    let needs_newline = offset > 0 && !source[..offset].ends_with('\n');
    SuggestedFix {
        message: format!("add `import {module};`"),
        replacement: Some(format!(
            "{}import {module};\n",
            if needs_newline { "\n" } else { "" },
        )),
        start: Some(offset),
        end: Some(offset),
        confidence: Confidence::Certain,
    }
}

#[cfg(test)]
mod tests {
    use super::import_fix;

    fn with_import(source: &str) -> String {
        let fix = import_fix(source, "std.math");
        let at = fix.start.expect("a place");
        let new = fix.replacement.expect("a text");
        format!("{}{new}{}", &source[..at], &source[at..])
    }

    #[test]
    fn the_import_comes_before_the_first_item() {
        let import = "import std.math;\n";
        for (before, after) in [
            ("", "fn f() -> Int { 1 }\n"),
            ("module a;\n", "\nfn f() -> Int { 1 }\n"),
            ("import std.io; // text\n", "fn f() -> Int { 1 }\n"),
            // A late import, and the line of a text.
            ("import std.io;\n", "fn f() -> Int { 1 }\nimport std.vec;\n"),
            (
                "import std.io;\n",
                "const A: String = \"\"\"\nimport b;\n\"\"\";\n",
            ),
        ] {
            let source = format!("{before}{after}");
            assert_eq!(with_import(&source), format!("{before}{import}{after}"));
        }
        assert_eq!(
            with_import("import std.io; fn f() -> Int { 1 }"),
            "import std.io;\nimport std.math;\n fn f() -> Int { 1 }"
        );
        assert_eq!(
            with_import("import std.io;"),
            "import std.io;\nimport std.math;\n"
        );
    }
}
