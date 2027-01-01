//! Tests that are gone, and tests that check less.
//!
//! This compares the text of the tests, so it also sees a test that does not compile. An
//! assertion is a call of `assert_eq` and the like, `fail`, `panic`, or a function of the
//! tests that has one. Its conditions belong to it: an assertion in `if false { .. }` or
//! after a `return` is another assertion. The values that it names belong to it too: those
//! of the test, constants, and functions that only the tests have ([`Values`]).

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{self, Block, Expr, ExprKind, Stmt};
use crate::lexer::{self, TokenKind};
use crate::semantic_diff::{render_expr, render_pattern};
use crate::test_functions::TestKind;

use super::pairs::Pairs;
use super::version::{Function, Source, Version};
use super::{Check, Found, Item};

/// The lines of a fixture that say what `liyana test` expects.
const EXPECTATION: &str = "// expect";

/// What names stand for, as text.
type Values = BTreeMap<String, BTreeSet<String>>;

struct Review<'v> {
    old: &'v Version,
    new: &'v Version,
    pairs: &'v Pairs,
    /// The functions of the tests that have assertions, without their modules.
    helpers: BTreeSet<String>,
    /// For each file the values that its tests can name.
    old_values: BTreeMap<&'v str, Values>,
    new_values: BTreeMap<&'v str, Values>,
}

pub(super) fn check(old: &Version, new: &Version, pairs: &Pairs, found: &mut Found) {
    let mut helpers = BTreeSet::new();
    loop {
        let sources = [old, new].into_iter().flat_map(|it| &it.sources);
        let functions = sources.flat_map(|(path, source)| {
            let is_of_tests = is_of_tests(path, source);
            let functions = source.functions.iter();
            functions.filter(move |it| is_of_tests || is_assert(&it.name))
        });
        let more = functions.filter(|it| {
            it.test.is_none()
                && !helpers.contains(short(&it.name))
                && !Assertions::of(it, &helpers, &Values::new(), false)
                    .found
                    .is_empty()
        });
        let more: Vec<_> = more.map(|it| short(&it.name).to_string()).collect();
        if more.is_empty() {
            break;
        }
        helpers.extend(more);
    }
    let review = Review {
        old,
        new,
        pairs,
        old_values: visible_values(old, &helpers),
        new_values: visible_values(new, &helpers),
        helpers,
    };
    for (path, source) in &old.sources {
        if source.is_fixture {
            review.fixture(path, source, found);
            continue;
        }
        if source.program.is_none() {
            // The base has a file that the parser does not read.
            continue;
        }
        for function in &source.functions {
            let is_helper = function.test.is_none() && review.is_helper(path, source, function);
            if function.test.is_some() || is_helper {
                review.function(path, function, found);
            }
        }
    }
    review.replaced_assertions(found);
    review.snapshots(found);
    for (path, source) in &new.sources {
        let has_old_tests = pairs
            .old_path(path)
            .and_then(|it| old.sources.get(it))
            .is_some_and(Source::has_tests);
        if source.program.is_none() && has_old_tests {
            let message = "the file has a syntax error, so nobody can compare its tests";
            found.unknown(Item::new(Check::Assertions, "unreadable_tests", message).at(path, 0));
        }
    }
}

impl Review<'_> {
    fn is_helper(&self, path: &str, source: &Source, function: &Function) -> bool {
        (is_of_tests(path, source) || is_assert(&function.name))
            && self.helpers.contains(short(&function.name))
    }

    /// New functions with the name of an assertion that the tests of the base call. The
    /// text of these tests is the same, and they can check nothing now.
    fn replaced_assertions(&self, found: &mut Found) {
        let of_base = self.old.sources.values().filter(|it| it.has_tests());
        let used: Vec<_> = of_base.flat_map(|it| &it.functions).collect();
        for (path, source) in self.new.sources.iter().filter(|(_, it)| !it.is_fixture) {
            for function in source.functions.iter().filter(|it| is_assert(&it.name)) {
                let name = short(&function.name);
                let is_used = |it: &&&Function| it.tokens.contains(&format!(" {name} ("));
                let is_new = self.pairs.before(self.old, path, function).is_none();
                if !is_new || !used.iter().any(|it| is_used(&it)) {
                    continue;
                }
                let message = format!("tests of the base call `{name}`, and this one is new");
                let item = Item::new(Check::Assertions, "assertion_replaced", message)
                    .of(self.new.module(path), &function.name)
                    .at(path, self.new.line_at(path, function.start));
                found.review(item);
            }
        }
    }

    fn function(&self, path: &str, before: &Function, found: &mut Found) {
        let is_test = before.test.is_some();
        let new_path = self.pairs.new_path(path);
        if new_path.is_some_and(|it| self.new.sources[it].program.is_none()) {
            return;
        }
        let same_place = new_path.and_then(|path| {
            let functions = self.new.sources[path].functions.iter();
            let mut same = functions.filter(|it| it.name == before.name);
            same.find(|it| it.test.is_some() || !is_test)
                .map(|it| (path.to_string(), it))
        });
        let after = same_place.or_else(|| {
            is_test
                .then(|| self.moved_test(before))
                .flatten()
                .inspect(|(new_path, after)| {
                    let (reason, message) = match after.name == before.name {
                        true => (
                            "test_moved",
                            format!("the test `{}` is in another file", before.name),
                        ),
                        false => (
                            "test_renamed",
                            format!("the test `{}` is `{}` now", before.name, after.name),
                        ),
                    };
                    let item = Item::new(Check::Assertions, reason, message)
                        .of(self.new.module(new_path), &after.name)
                        .at(new_path, self.new.line_at(new_path, after.start))
                        .values(Some(path.into()), Some(new_path.as_str().into()));
                    found.note(item);
                })
        });
        match after {
            Some((new_path, after)) => {
                self.compare((path, before), (&new_path, after), found);
            }
            // The tests that called it changed too, and the review shows them.
            None if !is_test => {}
            None => {
                let message = format!("the test `{}` is gone", before.name);
                let item = Item::new(Check::Assertions, "test_removed", message)
                    .of(self.old.module(path), &before.name)
                    .at(path, self.old.line_at(path, before.start));
                found.proved(item);
            }
        }
    }

    /// The test in another file or with another name. It has to be a new one.
    fn moved_test(&self, before: &Function) -> Option<(String, &Function)> {
        let sources = self.new.sources.iter();
        let sources = sources.filter(|(_, source)| !source.is_fixture);
        let tests = sources.flat_map(|(path, source)| {
            let tests = source.functions.iter().filter(|it| it.test.is_some());
            tests.map(move |it| (path, it))
        });
        let is_new = |path: &str, test: &Function| {
            let old = self.pairs.before(self.old, path, test);
            old.is_none_or(|it| it.test.is_none())
        };
        let new = tests.filter(|(path, test)| is_new(path, test));
        let new = new.collect::<Vec<_>>();
        let same_name = new.iter().find(|(_, test)| test.name == before.name);
        let same_text = || {
            let text = without_name(before);
            new.iter().find(|(_, test)| without_name(test) == text)
        };
        let (path, test) = same_name.or_else(same_text)?;
        Some((path.to_string(), *test))
    }

    fn compare(
        &self,
        (old_path, before): (&str, &Function),
        (path, after): (&str, &Function),
        found: &mut Found,
    ) {
        // The same text can name another constant.
        let is_same = without_name(before) == without_name(after);
        let name = &after.name;
        let item = |reason, message: String| {
            Item::new(Check::Assertions, reason, message)
                .of(self.new.module(path), name)
                .at(path, self.new.line_at(path, after.start))
        };
        let mut is_reported = false;
        if let (Some(old_kind), Some(new_kind)) = (before.test, after.test) {
            if old_kind != new_kind {
                let item = item(
                    "test_kind_changed",
                    format!("`{name}` is another kind of test"),
                )
                .values(
                    Some(kind_text(old_kind).into()),
                    Some(kind_text(new_kind).into()),
                );
                is_reported = true;
                match runs_more(old_kind, new_kind) {
                    true => found.note(item),
                    false => {
                        found.review(item);
                    }
                }
            }
        }
        if before.limit != after.limit && after.test.is_some() {
            let message = format!("the test `{name}` may request another number of bytes");
            let item = item("test_limit_changed", message)
                .values(before.limit.map(Into::into), after.limit.map(Into::into));
            is_reported = true;
            // No limit is the largest one.
            let most = |limit: Option<u64>| limit.unwrap_or(u64::MAX);
            match most(after.limit) < most(before.limit) {
                true => found.note(item),
                false => {
                    found.review(item);
                }
            }
        }
        if before.params != after.params && after.test.is_some() {
            let message = format!("the property `{name}` tries other values");
            let item = item("test_inputs_changed", message).values(
                Some(before.params.join(", ").into()),
                Some(after.params.join(", ").into()),
            );
            is_reported = true;
            found.review(item);
        }
        let in_test = after.test.is_some();
        let (old_values, new_values) = (&self.old_values[old_path], &self.new_values[path]);
        let old = Assertions::of(before, &self.helpers, old_values, in_test);
        let new = Assertions::of(after, &self.helpers, new_values, in_test);
        let (gone, added) = (
            missing(&old.found, &new.found),
            missing(&new.found, &old.found),
        );
        let shown = |texts: &[&String]| {
            let texts = texts.iter().map(|it| it.as_str());
            serde_json::json!(texts.collect::<Vec<_>>())
        };
        match (gone.is_empty(), added.is_empty()) {
            (true, true) => {
                // The same assertions about other values.
                let changed = old.values.iter().filter(|(text, values)| {
                    let now = new.values.get(*text);
                    now.is_some_and(|now| now != *values)
                });
                let changed = changed.map(|(text, _)| text).collect::<Vec<_>>();
                if !changed.is_empty() {
                    let values = |of: &Assertions| {
                        let values = changed.iter().flat_map(|it| of.values[*it].clone());
                        let values = values.collect::<BTreeSet<_>>();
                        serde_json::json!(values)
                    };
                    let message = format!("the assertions of `{name}` are about other values");
                    let item = item("assertion_changed", message)
                        .values(Some(values(&old)), Some(values(&new)));
                    found.review(item);
                } else if !is_reported && !is_same {
                    found.note(item(
                        "test_changed",
                        format!("`{name}` changed, and its assertions did not"),
                    ));
                }
            }
            (false, true) => {
                let message = format!("`{name}` has fewer assertions");
                let item = item("assertion_removed", message)
                    .values(Some(shown(&gone)), Some(shown(&added)));
                found.proved(item);
            }
            (false, false) => {
                let message = format!("`{name}` has other assertions");
                let item = item("assertion_changed", message)
                    .values(Some(shown(&gone)), Some(shown(&added)));
                found.review(item);
            }
            (true, false) => {}
        }
    }

    /// A program that is a test as a whole.
    fn fixture(&self, path: &str, before: &Source, found: &mut Found) {
        let Some(after) = self.pairs.new_path(path).map(|it| &self.new.sources[it]) else {
            let message = "a test program is gone";
            found.proved(Item::new(Check::Assertions, "test_removed", message).at(path, 0));
            return;
        };
        let new_path = self.pairs.new_path(path).unwrap_or(path);
        if !after.is_fixture {
            let message = format!("`{new_path}` is no test program any more");
            found.proved(Item::new(Check::Assertions, "test_removed", message).at(path, 0));
            return;
        }
        let expectations = |source: &Source| {
            let lines = source.text.lines().map(str::trim);
            let lines = lines.filter(|it| it.starts_with(EXPECTATION));
            lines.map(str::to_string).collect::<Vec<_>>()
        };
        let (old, new) = (expectations(before), expectations(after));
        if old != new {
            let message = "the test program has another expected result";
            let item = Item::new(Check::Assertions, "expectation_changed", message)
                .at(new_path, 0)
                .values(Some(old.join("\n").into()), Some(new.join("\n").into()));
            found.review(item);
        } else if super::version::tokens(&before.text) != super::version::tokens(&after.text) {
            let message = "the test program changed, and its expected result did not";
            found.note(Item::new(Check::Assertions, "test_changed", message).at(new_path, 0));
        }
    }

    /// The files with the expected text of `liyana test --mode golden`.
    fn snapshots(&self, found: &mut Found) {
        for (path, checksum) in &self.old.files.checksums {
            if !is_snapshot(path) || !self.old.is_in_project(path) {
                continue;
            }
            let short = self.old.in_project(path);
            let message = match self.new.files.checksums.get(path) {
                Some(now) if now == checksum => continue,
                Some(_) => "the expected text of a test is another one",
                None => "the expected text of a test is gone",
            };
            found.review(Item::new(Check::Assertions, "expectation_changed", message).at(short, 0));
        }
    }
}

/// Whether a file has the expected text of a test program.
pub(super) fn is_snapshot(path: &str) -> bool {
    path.ends_with(".golden") && path.split('/').any(|it| it == "golden")
}

/// The tokens of a test. Another name does not make it another test.
pub(super) fn without_name(test: &Function) -> String {
    test.tokens.replacen(&format!(" {} ", test.name), " ", 1)
}

/// Whether a file is only there for the tests, or has tests in it.
fn is_of_tests(path: &str, source: &Source) -> bool {
    source.has_tests() || is_in_tests(path)
}

/// For each file the constants and the functions for values that its tests can name: its
/// own, and those of the modules that it imports, itself or through others.
fn visible_values<'v>(
    version: &'v Version,
    helpers: &BTreeSet<String>,
) -> BTreeMap<&'v str, Values> {
    let mut modules: BTreeMap<&str, (&Source, Values)> = BTreeMap::new();
    for (path, source) in &version.sources {
        if let Some(module) = &source.module {
            let mut values = constants(source);
            if is_in_tests(path) {
                values.extend(functions_for_values(path, source, helpers));
            }
            modules.insert(module, (source, values));
        }
    }
    let imports = |source: &Source| {
        let imports = source.program.iter().flat_map(|it| &it.imports);
        imports.map(|it| it.path.join(".")).collect::<Vec<_>>()
    };
    let visible = version.sources.iter().map(|(path, source)| {
        // The own ones come first, and one name can stand for a value of several modules.
        let mut values = constants(source);
        values.extend(functions_for_values(path, source, helpers));
        let mut others = Values::new();
        let mut open = imports(source);
        let mut seen = BTreeSet::new();
        while let Some(module) = open.pop() {
            let known = modules.get(module.as_str());
            if let Some((source, of_module)) = known.filter(|_| seen.insert(module.clone())) {
                open.extend(imports(source));
                for (name, value) in of_module {
                    let all = others.entry(name.clone()).or_default();
                    all.extend(value.iter().cloned());
                }
            }
        }
        for (name, value) in others {
            values.entry(name).or_insert(value);
        }
        (path.as_str(), values)
    });
    visible.collect()
}

/// The constants of a file, also those of its types and traits.
fn constants(source: &Source) -> Values {
    let mut constants = Values::new();
    let mut add = |name: &str, func: &ast::Function| {
        if let Some(value) = &func.body.tail {
            let value = format!("{name} = {}", render_expr(value));
            constants.entry(name.to_string()).or_default().insert(value);
        }
    };
    for item in source.program.iter().flat_map(|it| &it.items) {
        let methods = match item {
            ast::Item::Function(func) => {
                if let Some(name) = ast::decode_internal_const(&func.name) {
                    add(name, func);
                }
                continue;
            }
            ast::Item::Impl(def) => &def.methods,
            ast::Item::Trait(def) => &def.methods,
            _ => continue,
        };
        let of_type = methods.iter().filter(|it| it.is_const);
        of_type.for_each(|it| add(&it.name, it));
    }
    constants
}

/// The functions that are there for the tests and have no assertion. In a folder `tests`
/// these are all. In a file of the program they are the private ones that only tests use.
fn functions_for_values(path: &str, source: &Source, helpers: &BTreeSet<String>) -> Values {
    let is_assertion = |it: &Function| is_assert(&it.name) || helpers.contains(short(&it.name));
    let of_program = source.functions.iter();
    let of_program = of_program.filter(|it| it.test.is_none() && !is_assertion(it));
    let mut functions: BTreeMap<&str, &Function> = of_program
        .clone()
        .filter(|it| !it.is_extern && !it.name.contains("::"))
        .filter(|it| is_in_tests(path) || !it.is_public)
        .map(|it| (it.name.as_str(), it))
        .collect();
    while !is_in_tests(path) {
        let program = of_program.clone();
        let program = program.filter(|it| !functions.contains_key(it.name.as_str()));
        let is_part = |letter: char| letter.is_alphanumeric() || letter == '_';
        let used = program.flat_map(|it| it.tokens.split(move |letter| !is_part(letter)));
        let used: BTreeSet<_> = used.collect();
        let count = functions.len();
        functions.retain(|name, _| !used.contains(name));
        if functions.len() == count {
            break;
        }
    }
    let text = |it: &Function| BTreeSet::from([it.tokens.trim_end().to_string()]);
    let functions = functions.into_iter();
    functions
        .map(|(name, it)| (name.to_string(), text(it)))
        .collect()
}

/// Whether a file is in a folder `tests`.
pub(super) fn is_in_tests(path: &str) -> bool {
    path.split('/').any(|it| it == "tests")
}

/// Whether the name says that the function is an assertion.
pub(super) fn is_assert(name: &str) -> bool {
    let name = short(name);
    name.starts_with("assert") || name == "fail"
}

fn short(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

fn kind_text(kind: TestKind) -> String {
    match kind {
        TestKind::Test {
            should_panic: false,
        } => "#[test]".to_string(),
        TestKind::Test { should_panic: true } => "#[test] #[should_panic]".to_string(),
        TestKind::Property { iterations: None } => "#[property]".to_string(),
        TestKind::Property {
            iterations: Some(count),
        } => format!("#[property(iterations = {count})]"),
    }
}

fn runs_more(old: TestKind, new: TestKind) -> bool {
    match (old, new) {
        (
            TestKind::Property {
                iterations: Some(old),
            },
            TestKind::Property {
                iterations: Some(new),
            },
        ) => new >= old,
        _ => false,
    }
}

/// The texts of `list` that `other` does not have as often.
fn missing<'a>(list: &'a [String], other: &[String]) -> Vec<&'a String> {
    let mut counts: BTreeMap<&String, usize> = BTreeMap::new();
    for text in other {
        *counts.entry(text).or_default() += 1;
    }
    let is_missing = |text: &&String| match counts.get_mut(*text) {
        Some(count) if *count > 0 => {
            *count -= 1;
            false
        }
        _ => true,
    };
    list.iter().filter(is_missing).collect()
}

/// The assertions of a function.
struct Assertions<'h> {
    helpers: &'h BTreeSet<String>,
    /// Only in a test a `panic` is an assertion.
    in_test: bool,
    /// The conditions around the code that is read now.
    conditions: Vec<String>,
    /// Each assertion with its conditions.
    found: Vec<String>,
    /// The values that an assertion names: `let got = area(2)`, by the text in `found`.
    values: Values,
    /// The names in the function.
    names: Values,
}

impl<'h> Assertions<'h> {
    /// `visible` has the values from outside of the function.
    fn of(
        function: &Function,
        helpers: &'h BTreeSet<String>,
        visible: &Values,
        in_test: bool,
    ) -> Self {
        let mut read = Self {
            helpers,
            in_test,
            conditions: Vec::new(),
            found: Vec::new(),
            values: BTreeMap::new(),
            names: BTreeMap::new(),
        };
        read.block(&function.body);
        for text in &read.found {
            let mut values = BTreeSet::new();
            let mut open = names_of(text);
            let mut seen = BTreeSet::new();
            while let Some(name) = open.pop() {
                if seen.insert(name.clone()) {
                    let named = read.names.get(&name).or_else(|| visible.get(&name));
                    for value in named.into_iter().flatten() {
                        open.extend(names_of(value));
                        values.insert(value.clone());
                    }
                }
            }
            read.values.insert(text.clone(), values);
        }
        read
    }

    fn within(&mut self, condition: String, read: impl FnOnce(&mut Self)) {
        self.conditions.push(condition);
        read(self);
        self.conditions.pop();
    }

    fn block(&mut self, block: &Block) {
        let depth = self.conditions.len();
        for stmt in &block.stmts {
            let ends = match stmt {
                Stmt::Let { name, expr, .. } => {
                    self.expr(expr);
                    let value = format!("{name} = {}", render_expr(expr));
                    self.names.entry(name.clone()).or_default().insert(value);
                    false
                }
                Stmt::Assign { target, expr, .. } => {
                    self.expr(expr);
                    let value = crate::semantic_diff::render_stmt(stmt);
                    self.names.entry(target.clone()).or_default().insert(value);
                    false
                }
                Stmt::Expr { expr, .. } => {
                    self.expr(expr);
                    always_leaves(expr)
                }
                Stmt::Return { expr, .. } => {
                    expr.iter().for_each(|it| self.expr(it));
                    true
                }
                Stmt::Assert { expr, .. } => {
                    self.add(format!("assert({})", render_expr(expr)));
                    false
                }
            };
            if ends {
                self.conditions.push("never".to_string());
            }
        }
        block.tail.iter().for_each(|it| self.expr(it));
        self.conditions.truncate(depth);
    }

    fn add(&mut self, text: String) {
        let mut all = self.conditions.clone();
        all.push(text);
        self.found.push(all.join(": "));
    }

    fn is_assertion(&self, name: &str) -> bool {
        let name = name.rsplit(['.', ':']).next().unwrap_or(name);
        is_assert(name)
            || self.in_test && matches!(name, "panic" | "test_result")
            || self.helpers.contains(name)
    }

    fn expr(&mut self, expr: &Expr) {
        match &expr.kind {
            ExprKind::Int(..)
            | ExprKind::Float(..)
            | ExprKind::Bool(_)
            | ExprKind::Char(_)
            | ExprKind::String(_)
            | ExprKind::Unit
            | ExprKind::Var(_)
            | ExprKind::Continue { .. } => {}
            ExprKind::Call { callee, args, .. } => {
                if self.is_assertion(&render_expr(callee)) {
                    self.add(render_expr(expr));
                }
                self.expr(callee);
                args.iter().for_each(|it| self.expr(it));
            }
            ExprKind::TemplateLiteral { args, .. } => args.iter().for_each(|it| self.expr(it)),
            ExprKind::Closure { body, .. } => {
                self.within("in a closure".to_string(), |it| it.block(body));
            }
            ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.expr(cond);
                let cond = render_expr(cond);
                self.within(format!("if {cond}"), |it| it.block(then_block));
                self.within(format!("if not {cond}"), |it| it.block(else_block));
            }
            ExprKind::While { cond, body, .. } => {
                self.expr(cond);
                self.within(format!("while {}", render_expr(cond)), |it| it.block(body));
            }
            ExprKind::Loop { body, .. } => self.within("loop".to_string(), |it| it.block(body)),
            ExprKind::Break { expr, .. } | ExprKind::Return { expr } => {
                expr.iter().for_each(|it| self.expr(it));
            }
            ExprKind::Match { expr, arms } => {
                self.expr(expr);
                let value = render_expr(expr);
                for arm in arms {
                    let guard = arm.guard.as_ref();
                    guard.iter().for_each(|it| self.expr(it));
                    let guard = guard.map(|it| format!(" if {}", render_expr(it)));
                    let pattern = render_pattern(&arm.pattern);
                    let arm_text = format!("{value} is {pattern}{}", guard.unwrap_or_default());
                    self.within(arm_text, |it| it.expr(&arm.body));
                }
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ExprKind::Unary { expr, .. }
            | ExprKind::Borrow { expr, .. }
            | ExprKind::Await { expr }
            | ExprKind::Try { expr } => self.expr(expr),
            ExprKind::UnsafeBlock { block } | ExprKind::Block { block } => self.block(block),
            ExprKind::StructInit { fields, .. } => {
                fields.iter().for_each(|(_, it, _)| self.expr(it));
            }
            ExprKind::FieldAccess { base, .. } => self.expr(base),
        }
    }
}

/// Whether the code after `expr` never runs.
fn always_leaves(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Return { .. } | ExprKind::Break { .. } | ExprKind::Continue { .. } => true,
        ExprKind::Block { block } | ExprKind::UnsafeBlock { block } => {
            let mut stmts = block.stmts.iter();
            stmts.any(|it| match it {
                Stmt::Return { .. } => true,
                Stmt::Expr { expr, .. } => always_leaves(expr),
                _ => false,
            }) || block.tail.as_ref().is_some_and(|it| always_leaves(it))
        }
        _ => false,
    }
}

fn names_of(text: &str) -> Vec<String> {
    let (tokens, _) = lexer::lex(text, "");
    let names = tokens.into_iter().filter_map(|token| match token.kind {
        TokenKind::Ident(name) => Some(name),
        _ => None,
    });
    names.collect()
}
