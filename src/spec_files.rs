//! Files with `spec fn` declarations, which are for `liyana synthesize` and no part of a program.

use crate::lexer::{lex, TokenKind};

/// Whether `source` has only `spec fn` declarations. The tools that read all files of a
/// project leave such a file out. A file that has also code of a program, a `module` line or
/// an `import` is no spec file, and its `spec fn` is an error.
///
/// A declaration with a mistake inside still counts: `liyana synthesize` reports it.
pub fn is_spec_file(source: &str) -> bool {
    if !source.contains("spec") {
        return false;
    }
    let tokens = lex(source, "").0;
    let mut kinds = tokens.iter().map(|token| &token.kind).peekable();
    let mut has_spec = false;
    loop {
        match kinds.next() {
            None | Some(TokenKind::Eof) => return has_spec,
            Some(TokenKind::Ident(word)) if word == "spec" => {}
            Some(_) => return false,
        }
        if !matches!(kinds.next(), Some(TokenKind::KwFn)) {
            return false;
        }
        has_spec = true;
        let mut depth = 0usize;
        for kind in kinds.by_ref() {
            match kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace if depth <= 1 => break,
                TokenKind::RBrace => depth -= 1,
                TokenKind::KwModule
                | TokenKind::KwImport
                | TokenKind::KwFn
                | TokenKind::KwStruct
                | TokenKind::KwEnum
                | TokenKind::KwTrait
                | TokenKind::KwImpl
                | TokenKind::KwConst
                | TokenKind::KwType
                | TokenKind::KwPub
                | TokenKind::KwAsync
                | TokenKind::KwUnsafe
                | TokenKind::KwExtern => return false,
                TokenKind::Eof => return true,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_spec_file;

    const SPEC: &str = "spec fn f(x: Int) -> Int {\n    ensures result >= x\n}\n";

    #[test]
    fn a_file_with_only_specs_is_a_spec_file() {
        let broken = [
            "spec fn f(x: Int -> Int {\n}\n",
            "spec fn f(x: Int) -> Int",
            "spec fn f(x: Int) -> Int {\n    ensures result >=\n",
            "spec fn",
        ];
        let good = [
            SPEC.to_string(),
            format!("// For `fn f`.\n{SPEC}\n/* struct */\n{SPEC}"),
            "spec fn f() -> Int {\n    effects { io }\n    ensures P { x: 1 }.x == 1\n}\n".into(),
        ];
        for source in broken.map(String::from).iter().chain(&good) {
            assert!(is_spec_file(source), "{source}");
        }
    }

    #[test]
    fn a_file_with_code_or_without_a_spec_is_none() {
        let code = "fn main() -> Int {\n    0\n}\n";
        let sources = [
            String::new(),
            "// spec fn f\n".into(),
            code.into(),
            "fn spec() -> Int {\n    0\n}\n".into(),
            "spec f() -> Int {\n}\n".into(),
            format!("{code}{SPEC}"),
            format!("{SPEC}{code}"),
            format!("spec fn f() -> Int\n{code}"),
            format!("module a.b;\n\n{SPEC}"),
            format!("import std.io;\n\n{SPEC}"),
            format!("#[test]\n{SPEC}"),
        ];
        for source in sources {
            assert!(!is_spec_file(&source), "{source}");
        }
    }
}
