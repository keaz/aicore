//! Which parts of a file belong to the tests, and a file of the base with the tests of the
//! candidate.
//!
//! A file in a folder `tests` that no program imports is there for the tests as a whole. In
//! each other file the functions with `#[test]` or `#[property]` are tests, and an item
//! that is not `pub` and that only tests use is a helper of them. All the rest is code of
//! the program, and it stays as the base has it. A name that stands for two things counts
//! for both, so in doubt an item belongs to the program.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use super::super::assertions::is_in_tests;
use super::super::version::{tokens, Source, Version};
use crate::ast::{self, Visibility};
use crate::lexer;
use crate::parser;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Test,
    /// Only tests use it.
    Helper,
    Program,
}

struct Part {
    /// The names that others use for it: the one of the item, and those of the variants of
    /// an enum and the methods of a trait. An `impl` has none.
    names: Vec<String>,
    kind: Kind,
    range: Range<usize>,
    words: BTreeSet<String>,
    /// For an `impl` the words before its body, which name the type and the trait.
    head: Option<BTreeSet<String>>,
}

/// The items of a file.
pub(super) struct Parts {
    list: Vec<Part>,
}

pub(super) struct Merged {
    pub(super) text: String,
    /// The names of the items that the base got.
    pub(super) items: BTreeSet<String>,
}

/// The names in a text, also those in the texts of the program: `f"{name}"`.
pub(super) fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    let (tokens, _) = lexer::lex(text, "");
    let is_part = |letter: char| letter.is_alphanumeric() || letter == '_';
    let texts = tokens.into_iter().filter_map(move |token| {
        let text = text.get(token.span.start..token.span.end)?;
        Some(text.split(move |letter| !is_part(letter)))
    });
    texts
        .flatten()
        .filter(|it| !it.is_empty())
        .map(str::to_string)
}

/// The names in the code of the program and in the names of its modules.
pub(super) fn words_of_program(source: &Source) -> BTreeSet<String> {
    let parts = Parts::of(&source.text).list.into_iter();
    let program = parts.filter(|it| it.kind == Kind::Program);
    let mut found: BTreeSet<_> = program.flat_map(|it| it.words).collect();
    found.extend(source.module.iter().flat_map(|it| words(it)));
    found
}

/// The files that are there for the tests as a whole.
pub(super) fn test_files(version: &Version) -> BTreeSet<String> {
    let mut files: BTreeSet<_> = version
        .sources
        .keys()
        .filter(|it| is_in_tests(it))
        .collect();
    loop {
        // The program can use a file of the tests, which can use another one.
        let program = version.sources.iter();
        let program = program.filter(|(path, source)| !files.contains(path) && !source.is_fixture);
        let imports = program.flat_map(|(_, source)| imports_of(source));
        let imports: BTreeSet<_> = imports.map(|it| it.path.join(".")).collect();
        let count = files.len();
        files.retain(|path| {
            let module = &version.sources[*path].module;
            !module.as_ref().is_some_and(|it| imports.contains(it))
        });
        if files.len() == count {
            return files.into_iter().cloned().collect();
        }
    }
}

fn imports_of(source: &Source) -> impl Iterator<Item = &ast::ImportDecl> {
    source.program.iter().flat_map(|it| &it.imports)
}

/// From `import` to the `;`.
fn range_of_import(text: &str, import: &ast::ImportDecl) -> Range<usize> {
    let end = text[import.span.end..].find(';');
    import.span.start..end.map_or(import.span.end, |it| import.span.end + it + 1)
}

/// The text of the file with spaces in place of the imports that `is_missing` names.
pub(super) fn without_imports(source: &Source, is_missing: impl Fn(&[String]) -> bool) -> String {
    let missing = imports_of(source).filter(|it| is_missing(&it.path));
    let missing = missing.map(|it| range_of_import(&source.text, it));
    without(&source.text, missing)
}

/// `text` with spaces in place of `ranges`, so that each line keeps its number.
fn without(text: &str, ranges: impl Iterator<Item = Range<usize>>) -> String {
    let mut text = text.to_string();
    for range in ranges {
        let blank = |letter: char| match letter {
            '\n' => "\n".to_string(),
            letter => " ".repeat(letter.len_utf8()),
        };
        let blank: String = text[range.clone()].chars().map(blank).collect();
        text.replace_range(range, &blank);
    }
    text
}

/// The file of the base with the tests `names` of `source` and what only they use. `before`
/// is `None` when the base has no such file. A test whose helper is code of the program in
/// the base is not in the result, and without any test there is no result.
pub(super) fn merge(
    before: Option<&str>,
    source: &Source,
    names: &BTreeSet<&str>,
    is_missing: impl Fn(&[String]) -> bool,
) -> Option<Merged> {
    let base = before.unwrap_or_default();
    let (old, new) = (Parts::of(base), Parts::of(&source.text));
    let same_text = |a: &Part, b: &Part| {
        tokens(&base[a.range.clone()]) == tokens(&source.text[b.range.clone()])
    };
    let mut added: BTreeSet<usize> = BTreeSet::new();
    let mut removed: BTreeSet<usize> = BTreeSet::new();
    for test in new.named(names) {
        let needed = new.used_by(test);
        let mut replaced: BTreeSet<usize> = BTreeSet::new();
        let mut in_place: BTreeSet<usize> = BTreeSet::new();
        let is_separable = needed.iter().all(|&index| {
            let part = &new.list[index];
            let before = old.same_as(part, &source.text, base);
            match before.as_slice() {
                [one] if same_text(&old.list[*one], part) => {
                    in_place.insert(index);
                    true
                }
                before => {
                    replaced.extend(before);
                    before.iter().all(|it| old.list[*it].kind != Kind::Program)
                }
            }
        });
        if is_separable {
            added.extend(needed.difference(&in_place));
            removed.extend(replaced);
        }
    }
    if added.is_empty() {
        return None;
    }
    let ranges = removed.iter().map(|it| old.list[*it].range.clone());
    let mut text = without(base, ranges);

    let parsed = before.map(|text| parser::parse(text, "").0);
    let program = parsed.as_ref().and_then(Option::as_ref);
    let known = program.iter().flat_map(|it| &it.imports);
    let known: BTreeSet<_> = known.map(|it| &it.path).collect();
    let imports = imports_of(source).filter(|it| !known.contains(&it.path));
    let imports = imports.filter(|it| !is_missing(&it.path));
    let imports: String = imports
        .map(|it| format!(" import {};", it.path.join(".")))
        .collect();
    let end_of_line = |at: usize| text[at..].find(';').map_or(at, |it| at + it + 1);
    let last = program.and_then(|it| {
        let module = it.module.as_ref().map(|it| it.span.end);
        let imports = it.imports.iter().map(|it| it.span.end);
        imports.chain(module).max()
    });
    let place = last.map_or(0, end_of_line);
    let module = match (before, &source.module) {
        (None, Some(module)) => format!("module {module};"),
        _ => String::new(),
    };
    text.insert_str(place, &format!("{module}{imports} "));
    let mut items = BTreeSet::new();
    for index in added {
        let part = &new.list[index];
        text.push_str("\n\n");
        text.push_str(&source.text[part.range.clone()]);
        items.extend(part.names.first().cloned());
    }
    text.push('\n');
    Some(Merged { text, items })
}

impl Parts {
    /// The parts of a text without errors of the syntax.
    pub(super) fn of(text: &str) -> Self {
        let (program, ranges, _) = parser::parse_with_item_ranges(text, "");
        let items = program.map(|it| it.items).unwrap_or_default();
        let tests = crate::test_functions::TestFile::new(text);
        let tests: Vec<_> = tests
            .functions()
            .iter()
            .map(|it| it.range.clone())
            .collect();
        let mut parts: BTreeMap<usize, Part> = BTreeMap::new();
        for (item, range) in items.iter().zip(ranges) {
            let range = range.start..range.end;
            let is_test = tests.iter().any(|it| range.contains(&it.start));
            // One text can stand for more than one item.
            let part = parts.entry(range.start).or_insert_with(|| Part {
                names: Vec::new(),
                kind: match is_test {
                    true => Kind::Test,
                    false => Kind::Helper,
                },
                words: words(&text[range.clone()]).collect(),
                head: None,
                range,
            });
            part.add(item, text);
        }
        let mut parts = Self {
            list: parts.into_values().collect(),
        };
        parts.find_program();
        parts
    }

    /// What the program uses belongs to it.
    fn find_program(&mut self) {
        loop {
            let program = self.list.iter().filter(|it| it.kind == Kind::Program);
            let used: BTreeSet<_> = program.flat_map(|it| &it.words).cloned().collect();
            let of_tests = self.list.iter().filter(|it| it.kind != Kind::Program);
            let of_tests: BTreeSet<_> = of_tests.flat_map(|it| &it.names).cloned().collect();
            let mut is_changed = false;
            for part in self.list.iter_mut().filter(|it| it.kind == Kind::Helper) {
                let is_of_program = match &part.head {
                    // An `impl` belongs to a type or a trait of the tests, or to nobody.
                    Some(head) => head.is_disjoint(&of_tests),
                    None => part.names.iter().any(|it| used.contains(it)),
                };
                if is_of_program {
                    part.kind = Kind::Program;
                    is_changed = true;
                }
            }
            if !is_changed {
                return;
            }
        }
    }

    /// The tests with one of the names.
    fn named(&self, names: &BTreeSet<&str>) -> Vec<usize> {
        let parts = self.list.iter().enumerate();
        let tests = parts.filter(|(_, it)| it.kind == Kind::Test);
        let tests = tests.filter(|(_, it)| it.names.iter().any(|it| names.contains(it.as_str())));
        tests.map(|(index, _)| index).collect()
    }

    /// The test at `index`, and what it uses of the tests and their helpers.
    fn used_by(&self, index: usize) -> BTreeSet<usize> {
        let mut found = BTreeSet::from([index]);
        let mut open = vec![index];
        while let Some(index) = open.pop() {
            let part = &self.list[index];
            for (other, it) in self.list.iter().enumerate() {
                let is_used = match &it.head {
                    Some(head) => part.names.iter().any(|name| head.contains(name)),
                    None => it.names.iter().any(|name| part.words.contains(name)),
                };
                if is_used && it.kind != Kind::Program && found.insert(other) {
                    open.push(other);
                }
            }
        }
        found
    }

    /// The parts with a name of `part`, or for an `impl` the ones with the same head.
    fn same_as(&self, part: &Part, text: &str, own: &str) -> Vec<usize> {
        let head = |part: &Part, text: &str| {
            let text = &text[part.range.clone()];
            tokens(text.split('{').next().unwrap_or(text))
        };
        let is_same = |it: &Part| match (&part.head, &it.head) {
            (Some(_), Some(_)) => head(part, text) == head(it, own),
            (None, None) => {
                // A variant can have the name of another item.
                let first = |it: &Part| it.names.first().cloned();
                first(part) == first(it)
            }
            _ => false,
        };
        let parts = self.list.iter().enumerate();
        let parts = parts.filter(|(_, it)| is_same(it));
        parts.map(|(index, _)| index).collect()
    }

    /// Whether the byte `at` is in a test or a helper.
    pub(super) fn is_of_tests(&self, at: usize) -> bool {
        let part = self.list.iter().find(|it| it.range.contains(&at));
        part.is_some_and(|it| it.kind != Kind::Program)
    }
}

impl Part {
    fn add(&mut self, item: &ast::Item, text: &str) {
        let visibility = match item {
            ast::Item::Function(it) => {
                let name = ast::decode_internal_const(&it.name)
                    .or_else(|| ast::decode_internal_type_alias(&it.name));
                self.names.push(name.unwrap_or(&it.name).to_string());
                it.visibility
            }
            ast::Item::Struct(it) => {
                self.names.push(it.name.clone());
                it.visibility
            }
            ast::Item::Enum(it) => {
                self.names.push(it.name.clone());
                let variants = it.variants.iter().map(|it| it.name.clone());
                self.names.extend(variants);
                it.visibility
            }
            ast::Item::Trait(it) => {
                self.names.push(it.name.clone());
                let methods = it.methods.iter().map(|it| it.name.clone());
                self.names.extend(methods);
                it.visibility
            }
            ast::Item::Effect(it) => {
                self.names.push(it.name.clone());
                it.visibility
            }
            ast::Item::Impl(_) => {
                // One text for a type and its `impl` is about the type.
                if self.names.is_empty() {
                    let text = &text[self.range.clone()];
                    let head = text.split('{').next().unwrap_or(text);
                    self.head = Some(words(head).collect());
                }
                Visibility::Private
            }
        };
        let is_main = matches!(item, ast::Item::Function(it) if it.name == "main");
        if self.kind == Kind::Helper && (visibility != Visibility::Private || is_main) {
            self.kind = Kind::Program;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "module shop.calc;
import std.testing;

pub fn eval(op: String) -> Int { match op { \"+\" => plus(), _ => ZERO } }
fn plus() -> Int { 1 }
const ZERO: Int = 0;
const WANT: Int = 6;
struct Case { op: String }
impl Case { fn check(self) -> () effects { panic } { same(eval(self.op), WANT); } }
fn same(a: Int, b: Int) -> () effects { panic } { assert_eq(a, b); }
fn unused() -> Int { 2 }
#[test]
fn test_star() -> () effects { panic } { Case { op: \"*\" }.check(); }
#[test]
fn test_plus() -> () effects { panic } { assert_eq(plus(), 1); }
";

    fn kinds(text: &str) -> Vec<(String, Kind)> {
        let parts = Parts::of(text).list.into_iter();
        let name = |it: &Part| it.names.first().cloned().unwrap_or("impl".to_string());
        parts.map(|it| (name(&it), it.kind)).collect()
    }

    fn source(text: &str) -> Source {
        Source::new("src/calc.aic", text.to_string())
    }

    #[test]
    fn what_only_tests_use_is_a_helper() {
        let expected = [
            ("eval", Kind::Program),
            ("plus", Kind::Program),
            ("ZERO", Kind::Program),
            ("WANT", Kind::Helper),
            ("Case", Kind::Helper),
            ("impl", Kind::Helper),
            ("same", Kind::Helper),
            ("unused", Kind::Helper),
            ("test_star", Kind::Test),
            ("test_plus", Kind::Test),
        ];
        let expected = expected.map(|(name, kind)| (name.to_string(), kind));
        assert_eq!(kinds(FILE), expected);
    }

    #[test]
    fn the_base_gets_the_test_and_its_helpers_only() {
        let base = "module shop.calc;
pub fn eval(op: String) -> Int { match op { \"+\" => 7, _ => 0 } }
const WANT: Int = 5;
#[test]
fn test_old() -> () { }
";
        let names = BTreeSet::from(["test_star"]);
        let merged = merge(Some(base), &source(FILE), &names, |_| false).expect("a file");
        let items: Vec<_> = merged.items.iter().map(String::as_str).collect();
        assert_eq!(items, ["Case", "WANT", "same", "test_star"]);
        let text = &merged.text;
        assert!(
            text.starts_with("module shop.calc; import std.testing; \n"),
            "{text}"
        );
        for part in ["\"+\" => 7", "impl Case {", "WANT: Int = 6;", "test_old"] {
            assert!(text.contains(part), "{part} is missing:\n{text}");
        }
        for part in ["plus()", "WANT: Int = 5;", "unused", "test_plus"] {
            assert!(!text.contains(part), "{part} is there:\n{text}");
        }
    }

    #[test]
    fn a_helper_that_the_program_of_the_base_uses_cannot_be_put_in() {
        let base = "module shop.calc;
pub fn eval(op: String) -> Int { WANT }
const WANT: Int = 5;
";
        let names = BTreeSet::from(["test_star"]);
        assert!(merge(Some(base), &source(FILE), &names, |_| false).is_none());
        // The other test does not need it.
        let names = BTreeSet::from(["test_star", "test_plus"]);
        let merged = merge(Some(base), &source(FILE), &names, |_| false).expect("a file");
        assert_eq!(merged.items, BTreeSet::from(["test_plus".to_string()]));
    }

    #[test]
    fn a_new_file_has_only_the_tests() {
        let names = BTreeSet::from(["test_plus"]);
        let is_missing = |module: &[String]| module == ["std", "testing"];
        let merged = merge(None, &source(FILE), &names, is_missing).expect("a file");
        let text = "module shop.calc; \n\n#[test]\nfn test_plus() -> () effects { panic } { \
                    assert_eq(plus(), 1); }\n";
        assert_eq!(merged.text, text);
    }
}
