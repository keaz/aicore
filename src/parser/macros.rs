//! Macro calls of Rust, `println!("x = {}", x)`. AICore has functions and f-strings for
//! them (`E1322`).

use super::*;

/// What stands in place of a macro call.
struct Becomes {
    text: String,
    module: Option<&'static str>,
}

impl Parser<'_> {
    /// A macro call `name!(..)`, `name![..]` or `name!{..}`. The path `name` starts at
    /// `start`, and the parser is at the `!`. Gives the value of `vec![..]`, or nothing for
    /// a call, which goes on as `name(..)`. `None`: the statement cannot go on.
    pub(super) fn parse_macro_call(&mut self, name: &str, start: usize) -> Option<Option<Expr>> {
        let bang = self.current_span();
        let help = match name {
            "println" | "print" | "eprintln" | "eprint" => format!(
                "call a function instead: `{0}_str(s)` or `{0}_int(n)` from std.io; build text with string interpolation f\"x = {{x}}\"",
                name.replace("eprintln", "eprint"),
            ),
            "format" => "build text with string interpolation: f\"x = {x}\", or `string.format(template, args)` from std.string".to_string(),
            "vec" => "write the list between `[` and `]`: `[1, 2]`; `vec.new_vec()` from std.vec is an empty one".to_string(),
            _ => format!("call the function `{name}(..)` without `!`"),
        };
        let message = format!("`{name}!` is a macro call, and AICore has no macros");
        let mut error = Diagnostic::error("E1322", message, self.file, bang).with_help(help);

        let open = self.index + 1;
        let is_call = self.is_token(open, &TokenKind::LParen);
        let is_list = name == "vec" && self.is_token(open, &TokenKind::LBracket);
        let known = [
            "println",
            "print",
            "eprintln",
            "eprint",
            "format",
            "panic",
            "vec",
            "unreachable",
        ];
        if let Some((becomes, end)) = self.function_for_macro(name, open) {
            let shown = &becomes.text;
            error = error.with_fix(SuggestedFix {
                message: format!("write `{shown}`"),
                replacement: Some(becomes.text.clone()),
                start: Some(start),
                end: Some(end),
                confidence: Confidence::Certain,
            });
            let module = becomes.module.filter(|it| !self.imports(it));
            if let Some(module) = module {
                error = error.with_fix(crate::import_fix::import_fix(self.source, module));
            }
        } else if is_call && !known.contains(&name) {
            error = error.with_fix(SuggestedFix {
                message: "remove the '!'".to_string(),
                replacement: Some(String::new()),
                start: Some(bang.start),
                end: Some(bang.end),
                // A macro of a library has no function with its name.
                confidence: Confidence::certain_if(self.has_function(name)),
            });
        }
        self.diagnostics.push(error);
        if !is_call && !is_list {
            return None;
        }
        self.bump(); // !
        match is_list {
            true => self.parse_primary().map(Some),
            false => Some(None),
        }
    }

    fn is_token(&self, index: usize, kind: &TokenKind) -> bool {
        self.tokens.get(index).is_some_and(|it| it.kind == *kind)
    }

    /// Whether the file has a function with this name.
    fn has_function(&self, name: &str) -> bool {
        self.tokens.windows(2).any(|it| {
            it[0].kind == TokenKind::KwFn
                && matches!(&it[1].kind, TokenKind::Ident(it) if it == name)
        })
    }

    /// Whether the file imports `std.io`, or has tests, which have `std.testing`.
    fn imports(&self, module: &str) -> bool {
        let import = format!("import {module};");
        let has_tests = || self.source.contains("#[test]") || self.source.contains("#[property");
        self.source.contains(&import) || (module == "std.testing" && has_tests())
    }

    /// The function for a macro whose arguments are between the bracket `open` and the end
    /// of the file, and the place where the macro ends.
    fn function_for_macro(&self, name: &str, open: usize) -> Option<(Becomes, usize)> {
        let args = MacroArgs::new(self, open)?;
        let of = |text: String, module| Becomes { text, module };
        let becomes = match name {
            "println" | "print" => of(format!("{name}_str({})", args.as_text("")?), Some("std.io")),
            "eprint" => of(format!("eprint_str({})", args.as_text("")?), Some("std.io")),
            // `eprint_str` ends no line.
            "eprintln" => of(
                format!("eprint_str({})", args.as_text("\\n")?),
                Some("std.io"),
            ),
            "format" => of(args.as_text("")?, None),
            "panic" => of(format!("panic({})", args.as_text("")?), Some("std.io")),
            "unreachable" => of(format!("unreachable({})", args.as_text("")?), None),
            "vec" if args.is_list => of(format!("[{}]", args.text), Some("std.vec")),
            "assert" if args.parts.len() == 1 => {
                of(format!("assert({})", args.text), Some("std.testing"))
            }
            "assert_eq" | "assert_ne" if args.parts.len() == 2 => {
                of(format!("{name}({})", args.text), Some("std.testing"))
            }
            _ => return None,
        };
        Some((becomes, args.end))
    }
}

/// The arguments of a macro call.
struct MacroArgs<'s> {
    /// All of them.
    text: &'s str,
    parts: Vec<&'s str>,
    is_text: bool,
    /// They stand between `[` and `]`, and are no `[value; count]`.
    is_list: bool,
    end: usize,
}

impl<'s> MacroArgs<'s> {
    fn new(parser: &Parser<'s>, open: usize) -> Option<Self> {
        let tokens = parser.tokens.get(open..)?;
        let mut depth = 0usize;
        let mut starts = vec![tokens.first()?.span.end];
        let mut ends = Vec::new();
        let mut last = 0;
        let mut has_count = false;
        for token in tokens {
            // A token that another form put there has no text of its own.
            if token.span.start < last {
                return None;
            }
            last = token.span.end;
            match token.kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        ends.push(token.span.start);
                        break;
                    }
                }
                TokenKind::Comma if depth == 1 => {
                    ends.push(token.span.start);
                    starts.push(token.span.end);
                }
                TokenKind::Semi if depth == 1 => has_count = true,
                TokenKind::Eof => return None,
                _ => {}
            }
        }
        let text = parser.source.get(starts[0]..*ends.last()?)?;
        let ranges = starts.iter().zip(&ends);
        let parts = ranges.map(|(start, end)| Some(parser.source.get(*start..*end)?.trim()));
        let mut parts = parts.collect::<Option<Vec<_>>>()?;
        // `f(a, b,)`
        parts.pop_if(|it| it.is_empty());
        Some(Self {
            text,
            parts,
            is_text: matches!(tokens.get(1)?.kind, TokenKind::String(_)),
            is_list: tokens[0].kind == TokenKind::LBracket && !has_count,
            end: last,
        })
    }

    /// `"x = {}", x` as `f"x = {x}"`, with `end` as the last characters. `None` for a format
    /// that an f-string does not have.
    fn as_text(&self, end: &str) -> Option<String> {
        let (format, args) = match self.parts.split_first() {
            Some((format, args)) if self.is_text => (*format, args),
            None if !end.is_empty() => return Some(format!("\"{end}\"")),
            None => return Some("\"\"".to_string()),
            _ => return None,
        };
        let format = format.strip_prefix('"')?.strip_suffix('"')?;
        // `"""a"""` keeps its lines.
        if format.starts_with('"') {
            return None;
        }
        let mut text = String::new();
        let mut used = 0;
        let mut is_plain = true;
        let mut rest = format;
        while let Some(letter) = rest.chars().next() {
            let pair = rest.get(..2).unwrap_or_default();
            if letter == '\\' || pair == "{{" || pair == "}}" {
                is_plain &= letter == '\\';
                let length = 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
                text.push_str(&rest[..length]);
                rest = &rest[length..];
                continue;
            }
            if letter != '{' {
                text.push(letter);
                rest = &rest[letter.len_utf8()..];
                continue;
            }
            is_plain = false;
            let close = rest.find('}')?;
            let (name, how) = rest[1..close]
                .split_once(':')
                .unwrap_or((&rest[1..close], ""));
            if !matches!(how, "" | "?") {
                return None;
            }
            let value = match name.trim() {
                "" => {
                    used += 1;
                    *args.get(used - 1)?
                }
                name if name.starts_with(|it: char| it.is_ascii_digit()) => return None,
                name => name,
            };
            // A line break or a comment cannot stand in an f-string.
            if value.is_empty() || value.contains('\n') || value.contains("//") {
                return None;
            }
            text.push_str(&format!("{{{value}}}"));
            rest = &rest[close + 1..];
        }
        if used != args.len() {
            return None;
        }
        text.push_str(end);
        Some(format!("{}\"{text}\"", if is_plain { "" } else { "f" }))
    }
}

#[cfg(test)]
mod tests {
    use crate::diagnostics::{Confidence, Diagnostic};
    use crate::parser::parse;

    /// The program after all fixes, and the errors.
    fn fixed(source: &str) -> (String, Vec<Diagnostic>) {
        let (_, errors) = parse(source, "test.aic");
        let mut text = source.to_string();
        let mut fixes: Vec<_> = errors.iter().flat_map(|it| &it.suggested_fixes).collect();
        fixes.sort_by_key(|fix| std::cmp::Reverse(fix.start));
        for fix in fixes {
            assert_eq!(fix.confidence, Confidence::Certain, "{source}");
            let place = fix.start.expect("start")..fix.end.expect("end");
            text.replace_range(place, fix.replacement.as_deref().expect("text"));
        }
        (text, errors)
    }

    #[test]
    fn a_macro_with_a_text_becomes_a_function_with_an_f_string() {
        for (call, function) in [
            (r#"println!("a")"#, r#"println_str("a")"#),
            ("println!()", r#"println_str("")"#),
            (
                r#"print!("{} {}\n", a, b.len())"#,
                r#"print_str(f"{a} {b.len()}\n")"#,
            ),
            (
                r#"println!("{a:?} is {{}}", )"#,
                r#"println_str(f"{a} is {{}}")"#,
            ),
            (r#"eprintln!("no")"#, r#"eprint_str("no\n")"#),
            (r#"format!("{}", f(1, "x"))"#, r#"f"{f(1, "x")}""#),
            (r#"panic!("bad: {}", a)"#, r#"panic(f"bad: {a}")"#),
            ("vec![1, 2]", "[1, 2]"),
            ("vec![]", "[]"),
        ] {
            let program = |call: &str| {
                format!("import std.io;\nimport std.vec;\nfn main() -> Int {{\n    {call};\n    0\n}}\n")
            };
            let (text, errors) = fixed(&program(call));
            assert_eq!(text, program(function));
            assert_eq!(errors.len(), 1, "{errors:#?}");
            assert_eq!(errors[0].code, "E1322");
        }
    }

    #[test]
    fn the_fix_brings_the_import() {
        let (text, _) = fixed("fn main() -> Int { println!(\"a\"); 0 }\n");
        let expected = "import std.io;\nfn main() -> Int { println_str(\"a\"); 0 }\n";
        assert_eq!(text, expected);
        let (text, _) = fixed("#[test]\nfn t() { assert!(true); }\n");
        assert_eq!(text, "#[test]\nfn t() { assert(true); }\n");
    }

    #[test]
    fn a_macro_without_an_equal_function_has_no_certain_fix() {
        for call in [
            r#"println!("{:>5}", a)"#,
            r#"println!("{} {}", a)"#,
            r#"println!("{0}", a)"#,
            "vec![0; 3]",
            "json!({ })",
            "assert!(a, \"text\")",
        ] {
            let (_, errors) = parse(&format!("fn main() -> Int {{ {call}; 0 }}"), "test.aic");
            assert_eq!(errors[0].code, "E1322", "{call}");
            let mut fixes = errors[0].suggested_fixes.iter();
            assert!(fixes.all(|it| it.confidence == Confidence::Guess), "{call}");
        }
        let (text, _) = fixed("fn f(n: Int) -> Int { n } fn main() -> Int { f!(1) }");
        assert_eq!(text, "fn f(n: Int) -> Int { n } fn main() -> Int { f(1) }");
    }
}
