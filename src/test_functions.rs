//! The test functions of a source file, for `aic test`.
//!
//! The tokens say what a test is. So line breaks, comments and strings do not
//! matter, and a file with a syntax error keeps its tests: they fail with it.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::Path;

use crate::codegen::EditedSource;
use crate::diagnostics::Diagnostic;
use crate::driver::FrontendOptions;
use crate::lexer::{self, Token, TokenKind};
use crate::package_loader::LoadOptions;
use crate::parser;
use crate::program_tests::imported_assertions;

/// The name of the program's own `main` while its tests run, because the test runner
/// adds a `main` that calls the test.
pub(crate) const PROGRAM_MAIN: &str = "main_of_program_under_test";

pub(crate) struct TestFunction {
    pub(crate) name: String,
    pub(crate) kind: TestKind,
    /// From `fn` to the last token before the body, without comments.
    pub(crate) signature: String,
    /// The function in the file, with its attributes.
    pub(crate) range: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TestKind {
    Test { should_panic: bool },
    Property { iterations: Option<usize> },
}

struct Edit {
    start: usize,
    end: usize,
    text: String,
}

pub(crate) struct TestFile<'a> {
    source: &'a str,
    tokens: Vec<Token>,
    functions: Vec<TestFunction>,
    /// The assertions that the file has from a module of the user.
    imported_assertions: BTreeSet<&'static str>,
    /// Removes the attributes of the tests, but for `#[should_panic]`, gives them
    /// their effects, and gives `main` the name [`PROGRAM_MAIN`].
    edits: Vec<Edit>,
}

struct TestAttribute {
    start: usize,
    end: usize,
    kind: TestKind,
}

/// The errors of attributes that do nothing. `aic test` reports them, because a
/// test that never runs looks like a test that passes.
pub(crate) fn attribute_errors(source: &str, file: &str) -> Vec<Diagnostic> {
    if !source.contains('#') {
        return Vec::new();
    }
    let (_, mut diagnostics) = parser::parse(source, file);
    diagnostics.retain(|diag| diag.code == parser::ATTRIBUTE_WITHOUT_EFFECT);
    diagnostics
}

impl<'a> TestFile<'a> {
    pub(crate) fn new(source: &'a str) -> Self {
        let (tokens, _) = lexer::lex(source, "");
        let mut file = Self {
            source,
            tokens,
            functions: Vec::new(),
            imported_assertions: BTreeSet::new(),
            edits: Vec::new(),
        };
        let mut depth = 0usize;
        let mut index = 0;
        while index < file.tokens.len() {
            match file.tokens[index].kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => depth = depth.saturating_sub(1),
                TokenKind::Hash if depth == 0 => {
                    index = file.read_attributes(index);
                    continue;
                }
                _ => {}
            }
            index += 1;
        }
        file.rename_main();
        file
    }

    /// Like [`Self::new`] for the text of `path`, whose copy has no other assertions than
    /// the ones that the file imports.
    pub(crate) fn of_file(source: &'a str, path: &Path, options: FrontendOptions) -> Self {
        let mut file = Self::new(source);
        let is_own = |module: &str| !module.starts_with("std.");
        if !file.imports("std.testing") && file.imported().any(is_own) {
            let offline = options.offline;
            file.imported_assertions = imported_assertions(path, LoadOptions { offline });
        }
        file
    }

    pub(crate) fn functions(&self) -> &[TestFunction] {
        &self.functions
    }

    /// Renames the function `main` and its calls. A method can keep the name.
    fn rename_main(&mut self) {
        let mut depth = 0usize;
        let mut is_defined = false;
        let mut names = Vec::new();
        for index in 0..self.tokens.len() {
            let is_name = match self.kind(index) {
                TokenKind::LBrace => {
                    depth += 1;
                    false
                }
                TokenKind::RBrace => {
                    depth = depth.saturating_sub(1);
                    false
                }
                TokenKind::Ident(name) => name == "main",
                _ => false,
            };
            if !is_name || index == 0 || !matches!(self.kind(index + 1), TokenKind::LParen) {
                continue;
            }
            match self.kind(index - 1) {
                TokenKind::KwFn if depth == 0 => is_defined = true,
                TokenKind::KwFn | TokenKind::Dot | TokenKind::ColonColon => continue,
                _ => {}
            }
            names.push(self.tokens[index].span);
        }
        if is_defined {
            self.edits.extend(names.into_iter().map(|span| Edit {
                start: span.start,
                end: span.end,
                text: PROGRAM_MAIN.to_string(),
            }));
        }
    }

    /// The file with functions that a new `main` can call: without the attributes of
    /// the tests, except those that can panic, with the effects of the assertions,
    /// and with another name for its own `main`. It has none of the tests `left_out`, and
    /// no attribute that does nothing: `aic test` reports each of these as one failure.
    pub(crate) fn runnable(&self, imports: &[&str], left_out: &BTreeSet<usize>) -> EditedSource {
        let left_out = left_out.iter().map(|it| &self.functions[*it].range);
        let left_out = left_out.map(|range| Edit {
            start: range.start,
            end: range.end,
            // The other lines keep their numbers.
            text: "\n".repeat(self.source[range.clone()].matches('\n').count()),
        });
        let mut left_out = left_out.collect::<Vec<_>>();
        for error in attribute_errors(self.source, "") {
            let Some(span) = error.spans.first() else {
                continue;
            };
            let (start, end) = (span.start, span.end);
            let mut others = self.edits.iter().chain(&left_out);
            if !others.any(|it| it.start < end && start < it.end) {
                let text = self.blank(start, end);
                left_out.push(Edit { start, end, text });
            }
        }
        let is_left_out = |edit: &&Edit| {
            let mut ranges = left_out.iter();
            ranges.any(|it| it.start <= edit.start && edit.end <= it.end)
        };
        let edits = self.edits.iter().filter(|edit| !is_left_out(edit));
        self.with_assertions(imports, edits.chain(&left_out))
    }

    /// The file with the assertions that a test can call.
    pub(crate) fn checkable(&self) -> String {
        self.with_assertions(&["std.io"], [].iter()).text
    }

    fn kind(&self, index: usize) -> &TokenKind {
        self.tokens
            .get(index)
            .map_or(&TokenKind::Eof, |token| &token.kind)
    }

    /// Reads the attributes at `index` and the function they belong to.
    fn read_attributes(&mut self, mut index: usize) -> usize {
        let mut attributes = Vec::new();
        let first = index;
        while matches!(self.kind(index), TokenKind::Hash) {
            let start = index;
            let mut depth = 0usize;
            loop {
                index += 1;
                match self.kind(index) {
                    TokenKind::LBracket => depth += 1,
                    TokenKind::RBracket => depth = depth.saturating_sub(1),
                    TokenKind::Eof => return index + 1,
                    _ => {}
                }
                if depth == 0 {
                    break;
                }
            }
            index += 1;
            attributes.extend(self.test_attribute(start, index));
        }
        let is_test =
            |attribute: &&TestAttribute| attribute.kind != TestKind::Test { should_panic: true };
        let is_property =
            |attribute: &&TestAttribute| matches!(attribute.kind, TestKind::Property { .. });
        let property = attributes.iter().find(is_property);
        let Some(test) = property.or_else(|| attributes.iter().find(is_test)) else {
            return index;
        };
        let kind = match test.kind {
            TestKind::Property { .. } => test.kind,
            TestKind::Test { .. } => TestKind::Test {
                should_panic: attributes.iter().any(|attribute| !is_test(&attribute)),
            },
        };

        while match self.kind(index) {
            TokenKind::KwPub | TokenKind::KwPriv | TokenKind::KwCrate | TokenKind::KwUnsafe => true,
            TokenKind::LParen | TokenKind::RParen => true,
            TokenKind::Ident(name) => name == "total",
            _ => false,
        } {
            index += 1;
        }
        let (TokenKind::KwFn, TokenKind::Ident(name)) = (self.kind(index), self.kind(index + 1))
        else {
            return index;
        };
        let name = name.clone();
        // The compiler lets a `#[should_panic]` function break contracts.
        let is_kept = kind == TestKind::Test { should_panic: true };
        for TestAttribute { start, end, .. } in attributes.iter().filter(|_| !is_kept) {
            let text = self.blank(*start, *end);
            let (start, end) = (*start, *end);
            self.edits.push(Edit { start, end, text });
        }
        let (body, signature) = self.read_signature(index);
        self.functions.push(TestFunction {
            name,
            kind,
            signature,
            range: self.tokens[first].span.start..self.function_end(body),
        });
        body
    }

    /// The end of the function whose signature ends before the token at `index`. The
    /// expressions of its contracts can have blocks too.
    fn function_end(&self, mut index: usize) -> usize {
        let mut depth = 0usize;
        while !matches!(self.kind(index), TokenKind::Eof) {
            match self.kind(index) {
                TokenKind::LBrace | TokenKind::LParen | TokenKind::LBracket => depth += 1,
                TokenKind::RParen | TokenKind::RBracket => depth = depth.saturating_sub(1),
                TokenKind::RBrace => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 && starts_item(self.kind(index + 1)) {
                        return self.tokens[index].span.end;
                    }
                }
                _ => {}
            }
            index += 1;
        }
        self.source.len()
    }

    /// Whether the text of the test at `index` has the name of the test at `other`.
    pub(crate) fn names(&self, index: usize, other: usize) -> bool {
        let (Range { start, end }, name) =
            (&self.functions[index].range, &self.functions[other].name);
        let first = self.tokens.partition_point(|it| it.span.start < *start);
        let tokens = self.tokens[first..].iter();
        let mut tokens = tokens.take_while(|it| it.span.start < *end);
        tokens.any(|it| matches!(&it.kind, TokenKind::Ident(it) if it == name))
    }

    /// Spaces for the text from `start` to `end`.
    fn blank(&self, start: usize, end: usize) -> String {
        let blank = |letter| if letter == '\n' { '\n' } else { ' ' };
        self.source[start..end].chars().map(blank).collect()
    }

    /// The attribute of the tokens from `start` to `end`, when it is one of a test.
    fn test_attribute(&self, start: usize, end: usize) -> Option<TestAttribute> {
        let TokenKind::Ident(name) = self.kind(start + 2) else {
            return None;
        };
        let kind = match name.as_str() {
            "test" => TestKind::Test {
                should_panic: false,
            },
            "should_panic" => TestKind::Test { should_panic: true },
            "property" => TestKind::Property {
                iterations: self.tokens[start..end]
                    .iter()
                    .find_map(|token| match &token.kind {
                        TokenKind::Int(number) => usize::try_from(number.value).ok(),
                        _ => None,
                    }),
            },
            _ => return None,
        };
        Some(TestAttribute {
            start: self.tokens[start].span.start,
            end: self.tokens[end - 1].span.end,
            kind,
        })
    }

    /// Reads the signature of the function at `start` (`fn`). The result is the
    /// index of the token after it, and its text.
    fn read_signature(&mut self, start: usize) -> (usize, String) {
        let mut index = start + 2;
        let mut depth = 0usize;
        let mut parameters_end = None;
        let mut has_result = false;
        let mut effects = None;
        let mut capabilities = None;
        loop {
            match self.kind(index) {
                TokenKind::LParen | TokenKind::LBracket => depth += 1,
                TokenKind::RParen | TokenKind::RBracket => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 && matches!(self.kind(index), TokenKind::RParen) {
                        parameters_end.get_or_insert(index);
                    }
                }
                TokenKind::Eof => break,
                _ if depth > 0 => {}
                TokenKind::Arrow => has_result = true,
                TokenKind::KwEffects | TokenKind::KwCapabilities => {
                    let clause = index;
                    while !matches!(self.kind(index), TokenKind::RBrace | TokenKind::Eof) {
                        index += 1;
                    }
                    match self.kind(clause) {
                        TokenKind::KwEffects => effects = Some((clause, index)),
                        _ => capabilities = Some((clause, index)),
                    }
                    if matches!(self.kind(index), TokenKind::Eof) {
                        break;
                    }
                }
                TokenKind::KwRequires | TokenKind::KwEnsures => break,
                TokenKind::LBrace | TokenKind::Semi | TokenKind::KwFn => break,
                _ => {}
            }
            index += 1;
        }

        let end_of = |index: usize| self.tokens[index - 1].span.end;
        let mut insert = |at: usize, text: &str| {
            self.edits.push(Edit {
                start: at,
                end: at,
                text: text.to_string(),
            });
        };
        if let (false, Some(parameters_end)) = (has_result, parameters_end) {
            insert(end_of(parameters_end + 1), " -> ()");
        }
        // Assertions panic, so every test function has `panic`.
        match effects {
            None => insert(
                end_of(capabilities.map_or(index, |(start, _)| start)),
                " effects { io, panic }",
            ),
            // `effects { }`
            Some((start, end)) if end == start + 2 => insert(end_of(end), " io, panic"),
            Some((start, end)) => {
                let is_panic = |token: &Token| matches!(&token.kind, TokenKind::Ident(name) if name == "panic");
                if end > start + 1 && !self.tokens[start..end].iter().any(is_panic) {
                    insert(end_of(start + 2), " panic,");
                }
            }
        }
        match capabilities {
            None => insert(end_of(index), " capabilities { io }"),
            Some((start, end)) if end == start + 2 => insert(end_of(end), " io"),
            Some(_) => {}
        }
        let mut signature = String::new();
        for (offset, token) in self.tokens[start..index].iter().enumerate() {
            if offset > 0 && end_of(start + offset) < token.span.start {
                signature.push(' ');
            }
            signature.push_str(&self.source[token.span.start..token.span.end]);
        }
        (index, signature)
    }

    /// Whether the file imports `module` (`std.io`).
    fn imports(&self, module: &str) -> bool {
        self.imported()
            .any(|path| path == module || path.starts_with(&format!("{module} ")))
    }

    /// The modules that the file imports, as it writes them.
    fn imported(&self) -> impl Iterator<Item = &str> {
        self.tokens
            .split(|token| matches!(token.kind, TokenKind::Semi))
            .filter_map(|tokens| {
                let import = tokens
                    .iter()
                    .position(|token| matches!(token.kind, TokenKind::KwImport))?;
                let (first, last) = (tokens.get(import + 1)?, tokens.last()?);
                Some(&self.source[first.span.start..last.span.end])
            })
    }

    /// Whether the file has a function `name` that is no method.
    fn has_function(&self, name: &str) -> bool {
        let mut depth = 0usize;
        self.tokens.windows(2).any(|pair| {
            match pair[0].kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => depth = depth.saturating_sub(1),
                TokenKind::KwFn if depth == 0 => {
                    return matches!(&pair[1].kind, TokenKind::Ident(it) if it == name);
                }
                _ => {}
            }
            false
        })
    }

    /// The file with `edits`, and the assertions when it does not import `std.testing`,
    /// whose `assert`, `assert_eq` and `assert_ne` print structured reports. Each line
    /// keeps its number.
    fn with_assertions<'e>(
        &self,
        imports: &[&str],
        edits: impl Iterator<Item = &'e Edit>,
    ) -> EditedSource {
        let mut edits = edits
            .map(|edit| (edit.start..edit.end, edit.text.as_str()))
            .collect::<Vec<_>>();
        let has_module = matches!(self.kind(0), TokenKind::KwModule);
        let module_end = self
            .tokens
            .iter()
            .find(|token| has_module && matches!(token.kind, TokenKind::Semi))
            .map_or(0, |token| token.span.end);
        let missing = imports.iter().filter(|module| !self.imports(module));
        let imports: Vec<_> = missing
            .map(|module| match module_end {
                0 => format!("import {module}; "),
                _ => format!(" import {module};"),
            })
            .collect();
        edits.extend(
            imports
                .iter()
                .map(|it| (module_end..module_end, it.as_str())),
        );

        // An import goes before an attribute at the start of the file.
        edits.sort_by_key(|(range, _)| (range.start, range.end));
        let mut program = EditedSource::new(self.source, &edits);
        program.text.push('\n');
        if !self.imports("std.testing") {
            let missing = |(name, _): &&(&str, &str)| {
                !self.has_function(name) && !self.imported_assertions.contains(name)
            };
            let missing = ASSERTIONS.iter().filter(missing);
            program.push_helpers(missing.map(|(_, function)| *function));
        }
        program
    }
}

/// Whether an item, or the end of the file, starts with a token of this kind. After a
/// block, no expression goes on with one.
fn starts_item(kind: &TokenKind) -> bool {
    match kind {
        TokenKind::Eof | TokenKind::Hash | TokenKind::Ident(_) => true,
        TokenKind::KwModule | TokenKind::KwImport => true,
        TokenKind::KwPub | TokenKind::KwPriv | TokenKind::KwCrate => true,
        TokenKind::KwAsync | TokenKind::KwUnsafe => true,
        TokenKind::KwExtern | TokenKind::KwIntrinsic | TokenKind::KwFn => true,
        TokenKind::KwType | TokenKind::KwConst => true,
        TokenKind::KwStruct | TokenKind::KwEnum => true,
        TokenKind::KwTrait | TokenKind::KwImpl => true,
        _ => false,
    }
}

/// Functions of a file go before the ones of an import, so `std.testing` can be there too.
pub(crate) const ASSERTIONS: [(&str, &str); 3] = [
    (
        "assert",
        r#"
fn assert(cond: Bool) -> () effects { panic } {
    if cond {
        ()
    } else {
        panic("assert failed")
    }
}
"#,
    ),
    (
        "assert_eq",
        r#"
fn assert_eq[T](left: T, right: T) -> () effects { panic } {
    if left == right {
        ()
    } else {
        panic("assert_eq failed: left != right")
    }
}
"#,
    ),
    (
        "assert_ne",
        r#"
fn assert_ne[T](left: T, right: T) -> () effects { panic } {
    if left != right {
        ()
    } else {
        panic("assert_ne failed: left == right")
    }
}
"#,
    ),
];
