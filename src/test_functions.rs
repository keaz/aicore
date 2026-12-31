//! The test functions of a source file, for `liyana test`.
//!
//! The tokens say what a test is. So line breaks, comments and strings do not
//! matter, and a file with a syntax error keeps its tests: they fail with it.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::Path;

use crate::allocation_limit::{AllocationLimit, ALLOCATION_LIMIT, WRONG_LIMIT};
use crate::codegen::EditedSource;
use crate::diagnostics::Diagnostic;
use crate::driver::FrontendOptions;
use crate::lexer::{self, Token, TokenKind};
use crate::package_loader::LoadOptions;
use crate::parser;
use crate::program_tests::imported_assertions;
use crate::span::Span;
use crate::test_suite::END_OF_TEST;

/// The name of the program's own `main` while its tests run, because the test runner
/// adds a `main` that calls the test.
pub(crate) const PROGRAM_MAIN: &str = "main_of_program_under_test";

#[derive(Debug, Clone)]
pub(crate) struct TestFunction {
    pub(crate) name: String,
    pub(crate) kind: TestKind,
    /// From `fn` to the last token before the body, without comments.
    pub(crate) signature: String,
    /// It is no `#[test]` with parameters or type parameters (`E1376`).
    pub(crate) is_callable: bool,
    /// Whether it returns a `Result`, so that an `Err` is a failure.
    pub(crate) returns_result: bool,
    /// The most memory that the test may request.
    pub(crate) limit: Option<AllocationLimit>,
    /// The function in the file, with its attributes.
    pub(crate) range: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TestKind {
    Test { should_panic: bool },
    Property { iterations: Option<usize> },
}

/// More names for one type than this mean a circle, which the compiler reports.
const MAX_ALIASES: usize = 8;

struct Edit {
    start: usize,
    end: usize,
    text: String,
    /// The position in [`TestFile::functions`] of the test that gets an effect.
    effect_of: Option<usize>,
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

impl TestFunction {
    /// The statement that runs the test. A test with `#[should_panic]` has to panic, so an
    /// `Err` is not enough there.
    pub(crate) fn call(&self, args: &str) -> String {
        let should_panic = self.kind == TestKind::Test { should_panic: true };
        let name = &self.name;
        match self.returns_result && !should_panic {
            true if self.limit.is_some() => format!(
                "        let result = {name}({args});\n        unsafe {{ {END_OF_TEST}() }};\n        \
                 testing.test_result(result);\n"
            ),
            true => format!("        testing.test_result({name}({args}));\n"),
            false => format!("        {name}({args});\n"),
        }
    }
}

/// The errors of attributes that do nothing, or that have a wrong limit. `liyana test`
/// reports them, because a test that never runs looks like a test that passes.
pub(crate) fn attribute_errors(source: &str, file: &str) -> Vec<Diagnostic> {
    if !source.contains('#') {
        return Vec::new();
    }
    let (_, mut diagnostics) = parser::parse(source, file);
    let codes = [parser::ATTRIBUTE_WITHOUT_EFFECT, WRONG_LIMIT];
    diagnostics.retain(|diag| codes.contains(&diag.code.as_str()));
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

    /// The text of the file.
    pub(crate) fn source(&self) -> &str {
        self.source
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
                effect_of: None,
            }));
        }
    }

    /// The file with functions that a new `main` can call: without the attributes of
    /// the tests, except those that can panic, with the effects of the assertions,
    /// and with another name for its own `main`. It has none of the tests `left_out`, and
    /// no attribute that does nothing: `liyana test` reports each of these as one failure.
    /// The tests with one of the names `unchanged` have only the effects that they declare.
    pub(crate) fn runnable(
        &self,
        imports: &[&str],
        left_out: &BTreeSet<usize>,
        unchanged: &BTreeSet<String>,
    ) -> EditedSource {
        let removed = self.removed(left_out);
        let is_unchanged = |edit: &&Edit| {
            let test = edit.effect_of.map(|it| &self.functions[it].name);
            test.is_some_and(|name| unchanged.contains(name))
        };
        let is_removed = |edit: &&Edit| {
            let mut ranges = removed.iter();
            ranges.any(|it| it.start <= edit.start && edit.end <= it.end)
        };
        let edits = self.edits.iter();
        let edits = edits.filter(|edit| !is_removed(edit) && !is_unchanged(edit));
        self.with_assertions(imports, edits.chain(&removed))
    }

    /// The file as the user wrote it, without the tests `left_out` and without attributes
    /// that do nothing.
    pub(crate) fn checkable(&self, left_out: &BTreeSet<usize>) -> EditedSource {
        let mut edits = self.removed(left_out);
        edits.sort_by_key(|edit| edit.start);
        let edits = edits
            .iter()
            .map(|edit| (edit.start..edit.end, edit.text.as_str()));
        EditedSource::new(self.source, &edits.collect::<Vec<_>>())
    }

    /// Spaces for the tests `left_out` and for each attribute that does nothing.
    fn removed(&self, left_out: &BTreeSet<usize>) -> Vec<Edit> {
        let left_out = left_out.iter().map(|it| self.functions[*it].range.clone());
        let errors = attribute_errors(self.source, "");
        let attributes = errors.iter().flat_map(|error| error.spans.first());
        let mut removed: Vec<Edit> = Vec::new();
        for Range { start, end } in left_out.chain(attributes.map(|span| span.start..span.end)) {
            if !removed.iter().any(|it| it.start < end && start < it.end) {
                let text = self.blank(start, end);
                removed.push(Edit {
                    start,
                    end,
                    text,
                    effect_of: None,
                });
            }
        }
        removed
    }

    fn kind(&self, index: usize) -> &TokenKind {
        self.tokens
            .get(index)
            .map_or(&TokenKind::Eof, |token| &token.kind)
    }

    /// Reads the attributes at `index` and the function they belong to.
    fn read_attributes(&mut self, mut index: usize) -> usize {
        let mut attributes = Vec::new();
        let mut limits = Vec::new();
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
            limits.extend(self.allocation_limit(start, index));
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
        let attributes = attributes.iter().map(|it| (it.start, it.end));
        let of_limits = limits.iter().map(|it| (it.span.start, it.span.end));
        for (start, end) in attributes.chain(of_limits).filter(|_| !is_kept) {
            let text = self.blank(start, end);
            self.edits.push(Edit {
                start,
                end,
                text,
                effect_of: None,
            });
        }
        let after_name = (self.kind(index + 2), self.kind(index + 3));
        let is_callable = matches!(kind, TestKind::Property { .. })
            || matches!(after_name, (TokenKind::LParen, TokenKind::RParen));
        let (body, signature) = self.read_signature(index);
        let arrow = (index..body).find(|it| matches!(self.kind(*it), TokenKind::Arrow));
        let returns_result = arrow.is_some_and(|it| self.is_result(it + 1, 0));
        self.functions.push(TestFunction {
            name,
            kind,
            signature,
            is_callable,
            returns_result,
            limit: limits.first().copied(),
            range: self.tokens[first].span.start..self.function_end(body),
        });
        body
    }

    /// Whether the type at `index` is a `Result`, or a name that the file gives to one, at
    /// most `depth` names away from it.
    fn is_result(&self, mut index: usize, depth: usize) -> bool {
        while matches!(self.kind(index + 1), TokenKind::Dot) {
            index += 2;
        }
        let TokenKind::Ident(name) = self.kind(index) else {
            return false;
        };
        let names_it = |at: &usize| {
            matches!(self.kind(*at), TokenKind::KwType)
                && matches!(self.kind(at + 1), TokenKind::Ident(it) if it == name)
        };
        let Some(alias) = (0..self.tokens.len()).find(names_it) else {
            return name == "Result";
        };
        let is_equals = |at: &usize| matches!(self.kind(*at), TokenKind::Eq);
        let value = (alias..self.tokens.len()).find(is_equals);
        depth < MAX_ALIASES && value.is_some_and(|it| self.is_result(it + 1, depth + 1))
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

    /// The errors of the tests that nothing can call. The error of the attribute says why.
    pub(crate) fn not_callable(&self, file: &str) -> BTreeMap<usize, Vec<Diagnostic>> {
        let mut found: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for error in attribute_errors(self.source, file) {
            let start = error.spans.first().map_or(0, |span| span.start);
            let mut functions = self.functions.iter();
            let function = functions.position(|it| it.range.contains(&start) && !it.is_callable);
            if let Some(function) = function {
                found.entry(function).or_default().push(error);
            }
        }
        found
    }

    /// Which of the tests has the name that is at `offset`.
    pub(crate) fn named_at(&self, offset: usize) -> Option<usize> {
        let index = self.tokens.partition_point(|it| it.span.start < offset);
        let token = self
            .tokens
            .get(index)
            .filter(|it| it.span.start == offset)?;
        let TokenKind::Ident(name) = &token.kind else {
            return None;
        };
        self.functions.iter().position(|it| it.name == *name)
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

    /// The attribute of the tokens from `start` to `end`, when it limits the memory of a
    /// test. The parser reports one without a number.
    fn allocation_limit(&self, start: usize, end: usize) -> Option<AllocationLimit> {
        let is_limit =
            matches!(self.kind(start + 2), TokenKind::Ident(it) if it == ALLOCATION_LIMIT);
        let TokenKind::Int(number) = self.kind(start + 4) else {
            return None;
        };
        let bytes = u64::try_from(number.value).ok().filter(|_| is_limit)?;
        let span = Span::new(self.tokens[start].span.start, self.tokens[end - 1].span.end);
        Some(AllocationLimit { bytes, span })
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
        let edit = |at: usize, text: &str, effect_of| Edit {
            start: at,
            end: at,
            text: text.to_string(),
            effect_of,
        };
        if let (false, Some(parameters_end)) = (has_result, parameters_end) {
            let result = edit(end_of(parameters_end + 1), " -> ()", None);
            self.edits.push(result);
        }
        let function = self.functions.len();
        let mut insert = |at, text| self.edits.push(edit(at, text, Some(function)));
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
