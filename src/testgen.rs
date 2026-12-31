//! Tests for a function, a struct or an enum (`liyana testgen`).
//!
//! The tests call the real program. [`search`] finds the arguments: those at the edges
//! of the comparisons in the target, or those for each way of its `match` expressions.
//! The tests compare the `ensures` clauses of the target, or expect a panic. The front
//! end checks each file before anybody gets it.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context};
use serde::Serialize;

use self::property::property_suite;
use self::render::{Arguments, Home};
use self::strategies::{accepted_call, enum_suite, function_suite, struct_suite, Suite};
use self::target::{Item, Target};
use crate::diagnostics::Diagnostic;
use crate::driver::{run_frontend_on_text, FrontendOptions, Tests};
use crate::formatter::format_source;
use crate::ir;
use crate::machine_paths::normalize_separators_path;
use crate::source_files::{with_ending_of, with_other_ending};
use crate::symbol_query::{self, SymbolKind, SymbolRecord};

mod property;
mod render;
mod search;
mod strategies;
mod target;

pub(crate) use self::strategies::{contract_arguments, ContractArguments};
pub(crate) use self::target::error_text;

const TESTGEN_PROTOCOL_VERSION: &str = "1.0";
const TESTGEN_PHASE: &str = "testgen";
const EFFECT_DIAGNOSTIC_CODE: &str = "E2001";
/// A property has a parameter without `Arbitrary`.
const NO_ARBITRARY_CODE: &str = "E1258";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestgenStrategy {
    Boundary,
    InvariantViolation,
    ExhaustiveMatch,
    EffectCoverage,
    Property,
}

impl TestgenStrategy {
    /// The word in the names of the tests.
    fn test_word(self) -> &'static str {
        match self {
            Self::Boundary => "boundary",
            Self::InvariantViolation => "invariant",
            Self::ExhaustiveMatch => "match",
            Self::EffectCoverage => "effect",
            Self::Property => "property",
        }
    }

    /// The word in the names of the files.
    fn file_word(self) -> &'static str {
        match self {
            Self::ExhaustiveMatch => "exhaustive",
            other => other.test_word(),
        }
    }

    /// The word in the names of the modules. `match` and `invariant` are keywords.
    fn module_word(self) -> String {
        self.as_str().replace('-', "_")
    }

    fn check_kind(self, target: &SymbolRecord) -> anyhow::Result<()> {
        let (is_right, wanted) = match self {
            Self::Boundary | Self::EffectCoverage | Self::Property => {
                (target.kind == SymbolKind::Function, "a function target")
            }
            Self::InvariantViolation => (
                target.kind == SymbolKind::Struct,
                "a struct target, or a type with a condition",
            ),
            Self::ExhaustiveMatch => (
                matches!(target.kind, SymbolKind::Function | SymbolKind::Enum),
                "a function or enum target",
            ),
        };
        if !is_right {
            bail!(
                "strategy `{}` requires {wanted}; got {} `{}`",
                self.as_str(),
                target.kind.as_str(),
                target.name
            );
        }
        Ok(())
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Boundary => "boundary",
            Self::InvariantViolation => "invariant-violation",
            Self::ExhaustiveMatch => "exhaustive-match",
            Self::EffectCoverage => "effect-coverage",
            Self::Property => "property",
        }
    }
}

pub type TestStrategy = TestgenStrategy;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TestgenTarget {
    pub name: String,
    pub kind: SymbolKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TestgenArtifact {
    pub kind: String,
    pub name: String,
    pub path_hint: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub written_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TestgenResponse {
    pub protocol_version: String,
    pub phase: String,
    pub strategy: String,
    pub seed: u64,
    pub target: TestgenTarget,
    pub artifacts: Vec<TestgenArtifact>,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone)]
struct TargetSelector {
    /// The kinds that the target can have; all of them when there is none.
    kinds: &'static [SymbolKind],
    name: String,
    module: Option<String>,
}

/// Generates tests. With `emit_dir`, a folder below the project or an absolute one, it
/// also writes them to files there. With `use_solver`, `z3` looks for arguments with
/// which the target breaks a contract.
pub fn generate(
    project_root: &Path,
    strategy: TestStrategy,
    target_tokens: &[String],
    seed: u64,
    emit_dir: Option<&Path>,
    use_solver: bool,
) -> anyhow::Result<TestgenResponse> {
    let selector = parse_target_selector(target_tokens)?;
    let (symbols, skipped) = symbol_query::list_symbols_and_skipped(project_root)?;
    let symbol = select_target_symbol(&symbols, &selector).map_err(|error| {
        // The target can be in a file that is not in the list.
        match skipped.first() {
            Some(skipped) => anyhow!("{error}; {} has errors: {}", skipped.file, skipped.summary),
            None => error,
        }
    })?;
    if use_solver && strategy != TestgenStrategy::Boundary {
        bail!("`--solver` works with the strategy `boundary`");
    }
    strategy.check_kind(symbol)?;
    let file = &symbol.location.file;
    let source = fs::read_to_string(file).with_context(|| format!("failed to read {file}"))?;
    let front = target::load(symbol)?;
    let target = Target::new(&front, &source, symbol, project_root, seed)?;
    let generator = Generator {
        target: &target,
        strategy,
        project_root,
        name: &symbol.name,
        can_use_target_file: emit_dir.is_none(),
    };
    let (mut artifacts, notes) = match (&target.item, strategy) {
        (Item::Function(func), TestgenStrategy::EffectCoverage) => generator.effects(func)?,
        (Item::Function(func), TestgenStrategy::Property) => {
            generator.tests(property_suite(&target, func)?)?
        }
        (Item::Function(func), _) => {
            generator.tests(function_suite(&target, func, strategy, use_solver)?)?
        }
        (Item::Struct(def), _) => generator.tests(struct_suite(&target, def)?)?,
        (Item::Enum(def), _) => generator.tests(enum_suite(&target, def)?)?,
    };
    if let Some(dir) = emit_dir {
        let dir = match dir.is_absolute() {
            true => dir.to_path_buf(),
            false => project_root.join(dir),
        };
        materialize_artifacts(&mut artifacts, project_root, &dir)?;
    }
    Ok(TestgenResponse {
        protocol_version: TESTGEN_PROTOCOL_VERSION.to_string(),
        phase: TESTGEN_PHASE.to_string(),
        strategy: strategy.as_str().to_string(),
        seed,
        target: TestgenTarget {
            name: symbol.name.clone(),
            kind: symbol.kind,
            module: symbol.module.clone(),
        },
        artifacts,
        notes,
    })
}

/// Makes the files of the tests.
struct Generator<'t> {
    target: &'t Target<'t>,
    strategy: TestgenStrategy,
    project_root: &'t Path,
    name: &'t str,
    /// Whether the tests can be functions for the file of the target.
    can_use_target_file: bool,
}

type Generated = (Vec<TestgenArtifact>, Vec<String>);

impl Generator<'_> {
    /// The path of a new file, with the ending of the file that it tests.
    fn path(&self, name: &str) -> String {
        with_ending_of(&self.target.file, &format!("tests/generated/{name}"))
    }

    /// A file with test functions. When its own module cannot use the target, the
    /// functions are for the file of the target.
    fn tests(&self, suite: Suite) -> anyhow::Result<Generated> {
        let target = self.target;
        let word = self.strategy.test_word();
        let label = &target.label;
        let mut notes = suite.notes.clone();
        let path = self.path(&format!("{}_{label}", self.strategy.file_word()));
        let error = match &target.module {
            None => format!("{} has no `module` line", target.file.display()),
            Some(_) => {
                let tests = (suite.tests)(Home::OwnModule);
                let lines = tests.iter().map(|test| test.lines.as_slice());
                let lines = lines.collect::<Vec<_>>();
                let functions = suite.declared() + &target.functions(word, &tests);
                let module = format!("{}.{label}_tests", self.strategy.module_word());
                let (content, errors) = self.file(&path, |has_file_imports| {
                    let header = target.header(
                        &module,
                        &lines,
                        &suite.values,
                        &suite.type_names,
                        has_file_imports,
                    );
                    format!("{header}\n{functions}")
                })?;
                self.check_arbitrary(&errors)?;
                if errors.is_empty() {
                    let reason = "tests that call the target from a module of their own";
                    let artifact =
                        self.artifact("attribute-test-fixture", word, path, content, reason);
                    return Ok((vec![artifact], notes));
                }
                error_text(&errors)
            }
        };
        let name = self.name;
        let file = target.file.display();
        if !self.can_use_target_file {
            bail!(
                "a module of its own cannot test `{name}`: {error}. Make what the tests use \
                 `pub(crate)` in a file with a `module` line, or run the command without \
                 `--emit-dir` and add the tests to {file}"
            );
        }
        let functions = target.functions(word, &(suite.tests)(Home::TargetModule));
        let content = formatted(&(suite.declared() + &functions), &path)?;
        // The file can have the tests of an earlier run.
        let mut checked = content.replace("\nfn test_", "\nfn check_of_test_");
        for (name, _) in &suite.declarations {
            checked = checked.replace(name, &format!("CheckOf{name}"));
        }
        let checked = format!("{}\n{checked}", target.source);
        let errors = self.errors(&self.project_root.join(&target.file), &checked)?;
        self.check_arbitrary(&errors)?;
        if !errors.is_empty() {
            bail!(
                "`liyana testgen` cannot write tests for `{name}`: in a module of their own: {error}; \
                 in {file}: {}",
                error_text(&errors)
            );
        }
        let has_testing = target.imports.iter().any(|it| it == "import std.testing;");
        if content.contains("assert(") && !has_testing {
            notes.push(format!(
                "add `import std.testing;` to {file}, so that `liyana check` knows `assert`"
            ));
        }
        let hint = normalize_separators_path(&target.file);
        let reason = format!("test functions to add to {file}, because {error}");
        let artifact = self.artifact("module-tests", word, hint, content, &reason);
        Ok((vec![artifact], notes))
    }

    /// An error when `liyana test` cannot make a parameter of the property.
    fn check_arbitrary(&self, errors: &[Diagnostic]) -> anyhow::Result<()> {
        let Some(error) = errors.iter().find(|it| it.code == NO_ARBITRARY_CODE) else {
            return Ok(());
        };
        let help = error.help.iter().map(|help| format!(". {help}"));
        bail!(
            "`liyana testgen` writes no property for `{}`: {}{}",
            self.name,
            error.message,
            help.collect::<String>()
        );
    }

    /// A program that calls the function with its effects, and one without them.
    fn effects(&self, func: &ir::Function) -> anyhow::Result<Generated> {
        let target = self.target;
        let label = &target.label;
        let word = self.strategy.module_word();
        if target.module.is_none() {
            bail!(
                "a program of its own cannot call `{}`, because {} has no `module` line",
                self.name,
                target.file.display()
            );
        }
        let (args, mut notes) = accepted_call(target, func)?;

        let values = Arguments::Values(&args);
        let lines = target.call(func, &values, Home::OwnModule, true);
        let effects = target.effect_clauses(&lines, &["io"]);
        let path = self.path(&format!("run-pass/effect_{label}_declared"));
        let module = format!("{word}.{label}_declared");
        let (content, errors) = self.file(&path, |has_file_imports| {
            let header = target.header(&module, &[&lines], &args, &[], has_file_imports);
            let header = match header.contains("import std.io;") {
                true => header,
                false => format!("{header}import std.io;\n"),
            };
            let body = lines.join("\n    ");
            format!(
                "// expect: 1\n{header}\nfn main() -> Int{effects} {{\n    {body}\n    \
                 print_int(1);\n    0\n}}\n"
            )
        })?;
        if !errors.is_empty() {
            bail!(
                "a program of its own cannot call `{}`: {}. Make what it uses `pub(crate)`",
                self.name,
                error_text(&errors)
            );
        }
        let reason = "a program that declares the effects and capabilities of the target";
        let mut artifacts =
            vec![self.artifact("run-pass-fixture", "effect_declared", path, content, reason)];
        if func.effects.is_empty() && func.capabilities.is_empty() {
            notes.push("the target has no effects, so there is no fixture without them".into());
            return Ok((artifacts, notes));
        }

        let lines = target.call(func, &values, Home::OwnModule, false);
        let path = self.path(&format!("compile-fail/effect_{label}_missing_effect"));
        let module = format!("{word}.{label}_missing_effect");
        let (content, errors) = self.file(&path, |_| {
            let header = target.header(&module, &[&lines], &args, &[], false);
            let body = lines.join("\n    ");
            format!(
                "// expect-error: {EFFECT_DIAGNOSTIC_CODE}\n{header}\nfn main() -> Int {{\n    \
                 {body}\n    0\n}}\n"
            )
        })?;
        if !errors.iter().any(|it| it.code == EFFECT_DIAGNOSTIC_CODE) {
            bail!(
                "a call of `{}` without its effects does not give {EFFECT_DIAGNOSTIC_CODE}: {}",
                self.name,
                error_text(&errors)
            );
        }
        let reason = "a program that calls the target without its effects";
        let name = "effect_missing_effect";
        artifacts.push(self.artifact("compile-fail-fixture", name, path, content, reason));
        Ok((artifacts, notes))
    }

    /// The file `path` with the text of `source`, and the errors in it. `source` gets
    /// `true` when the file needs the imports of the target's file.
    fn file(
        &self,
        path: &str,
        source: impl Fn(bool) -> String,
    ) -> anyhow::Result<(String, Vec<Diagnostic>)> {
        // The folder of the file does not have to exist.
        let file = self.project_root.join("testgen.aic");
        let content = formatted(&source(false), path)?;
        let errors = self.errors(&file, &content)?;
        if errors.is_empty() {
            return Ok((content, errors));
        }
        let with_imports = formatted(&source(true), path)?;
        let other_errors = self.errors(&file, &with_imports)?;
        match other_errors.is_empty() {
            true => Ok((with_imports, other_errors)),
            false => Ok((content, errors)),
        }
    }

    /// The errors of a program or a test file with the text `source`, as if it was the
    /// file `file`.
    fn errors(&self, file: &Path, source: &str) -> anyhow::Result<Vec<Diagnostic>> {
        let front = run_frontend_on_text(file, source, FrontendOptions::default(), Tests::Checked)?;
        let errors = front.diagnostics.into_iter().filter(|it| it.is_error());
        Ok(errors.collect())
    }

    fn artifact(
        &self,
        kind: &str,
        suffix: &str,
        path_hint: String,
        content: String,
        reason: &str,
    ) -> TestgenArtifact {
        TestgenArtifact {
            kind: kind.to_string(),
            name: format!("{}_{suffix}", self.name),
            path_hint,
            content,
            written_path: None,
            reason: Some(reason.to_string()),
        }
    }
}

/// `source` in the form of `liyana fmt`.
fn formatted(source: &str, file: &str) -> anyhow::Result<String> {
    format_source(source, file)
        .map_err(|error| anyhow!("cannot format the generated tests: {error}"))
}

pub fn format_text(response: &TestgenResponse) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "testgen: {} {}",
        response.strategy, response.target.name
    ));
    lines.push(format!("seed: {}", response.seed));
    if response.artifacts.is_empty() {
        lines.push("artifacts: none".to_string());
    } else {
        lines.push(format!("artifacts ({}):", response.artifacts.len()));
        for artifact in &response.artifacts {
            let mut line = format!(
                "  [{}] {} -> {}",
                artifact.kind, artifact.name, artifact.path_hint
            );
            if let Some(written_path) = &artifact.written_path {
                line.push_str(&format!(" (written {written_path})"));
            }
            lines.push(line);
        }
    }
    if !response.notes.is_empty() {
        lines.push("notes:".to_string());
        for note in &response.notes {
            lines.push(format!("  - {note}"));
        }
    }
    lines.join("\n")
}

fn parse_target_selector(tokens: &[String]) -> anyhow::Result<TargetSelector> {
    if tokens.is_empty() {
        bail!("--for requires a target selector");
    }

    let joined = tokens.join(" ");
    let parts = joined
        .split_whitespace()
        .map(str::to_string)
        .collect::<Vec<_>>();
    if parts.is_empty() {
        bail!("--for requires a non-empty target selector");
    }

    let (kinds, raw_name) = if let Some(kind) = parse_kind_label(&parts[0]) {
        if parts.len() < 2 {
            bail!("--for requires a symbol name after `{}`", parts[0]);
        }
        (kind, parts[1..].join(" "))
    } else {
        (&[][..], parts.join(" "))
    };

    let raw_name = raw_name.trim();
    if raw_name.is_empty() {
        bail!("--for requires a non-empty symbol name");
    }

    let (module, name) = split_module_and_name(raw_name);
    Ok(TargetSelector {
        kinds,
        name,
        module,
    })
}

fn parse_kind_label(raw: &str) -> Option<&'static [SymbolKind]> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "function" | "fn" => Some(&[SymbolKind::Function]),
        "struct" | "newtype" => Some(&[SymbolKind::Struct]),
        // A type with a condition or another name of a type.
        "type" => Some(&[SymbolKind::Struct, SymbolKind::Type]),
        "enum" => Some(&[SymbolKind::Enum]),
        _ => None,
    }
}

fn split_module_and_name(raw: &str) -> (Option<String>, String) {
    if let Some((module, name)) = raw.rsplit_once('.') {
        if !module.trim().is_empty() && !name.trim().is_empty() {
            return (Some(module.trim().to_string()), name.trim().to_string());
        }
    }
    (None, raw.trim().to_string())
}

fn select_target_symbol<'a>(
    symbols: &'a [SymbolRecord],
    selector: &TargetSelector,
) -> anyhow::Result<&'a SymbolRecord> {
    let mut candidates = symbols
        .iter()
        .filter(|symbol| symbol.has_name(&selector.name))
        .filter(|symbol| selector.kinds.is_empty() || selector.kinds.contains(&symbol.kind))
        .filter(|symbol| {
            selector
                .module
                .as_ref()
                .is_none_or(|module| symbol.module.as_ref() == Some(module))
        })
        .collect::<Vec<_>>();

    // A trait only declares its methods. The tests are for one of its impls.
    let is_declared = |symbol: &&SymbolRecord| {
        symbol.kind == SymbolKind::Function
            && symbol.owner.is_some()
            && symbol.owner == symbol.container
    };
    let declared = candidates.iter().find(|it| is_declared(it)).copied();
    candidates.retain(|symbol| !is_declared(symbol));
    if let Some(declared) = declared.filter(|_| candidates.is_empty()) {
        bail!(
            "`{}` is a method of a trait; name the type of an `impl`, such as `Type::{}`",
            declared.full_name(),
            declared.name
        );
    }

    candidates.sort_by(|lhs, rhs| {
        lhs.kind
            .as_str()
            .cmp(rhs.kind.as_str())
            .then(lhs.module.cmp(&rhs.module))
            .then(lhs.location.file.cmp(&rhs.location.file))
            .then(lhs.location.span_start.cmp(&rhs.location.span_start))
    });

    match candidates.as_slice() {
        [] => bail!("unknown testgen target `{}`", selector.name),
        [symbol] => Ok(*symbol),
        many => {
            let rendered = many
                .iter()
                .map(|symbol| {
                    let module = symbol
                        .module
                        .clone()
                        .unwrap_or_else(|| "<root>".to_string());
                    format!("{} {} ({module})", symbol.kind.as_str(), symbol.full_name())
                })
                .collect::<Vec<_>>()
                .join(", ");
            bail!(
                "ambiguous testgen target `{}`; candidates: {rendered}",
                selector.name
            )
        }
    }
}

fn materialize_artifacts(
    artifacts: &mut [TestgenArtifact],
    project_root: &Path,
    emit_dir: &Path,
) -> anyhow::Result<()> {
    for artifact in artifacts {
        let (path, content) = (&artifact.path_hint, &artifact.content);
        artifact.written_path = Some(emit(project_root, emit_dir, path, content)?);
    }
    Ok(())
}

/// Where `--emit-dir` puts the file `path_hint`. `tests/generated/a.liy` with the folder
/// `tests` stays that path.
pub(crate) fn emitted_path(project_root: &Path, emit_dir: &Path, path_hint: &str) -> PathBuf {
    let emit_dir_rel = emit_dir
        .strip_prefix(project_root)
        .ok()
        .filter(|path| !path.as_os_str().is_empty());
    let hint = Path::new(path_hint);
    let tail = emit_dir_rel
        .and_then(|prefix| hint.strip_prefix(prefix).ok())
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(hint);
    emit_dir.join(tail)
}

/// Writes a generated file, and gives its path below the project. The file of an earlier run
/// gets the new text. When it has the other ending, there would be two files with one module.
pub(crate) fn emit(
    project_root: &Path,
    emit_dir: &Path,
    path_hint: &str,
    content: &str,
) -> anyhow::Result<String> {
    let destination = emitted_path(project_root, emit_dir, path_hint);
    let other = with_other_ending(&destination).filter(|other| other.exists());
    if let Some(other) = other {
        bail!(
            "cannot write `{path_hint}`: `{}` is there, and both would have the same tests. \
             Delete it, or give it the new ending",
            other.display()
        );
    }
    let parent = destination
        .parent()
        .ok_or_else(|| anyhow!("cannot write `{path_hint}` without a parent directory"))?;
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create output directory {}", parent.display()))?;
    fs::write(&destination, content).with_context(|| {
        format!(
            "failed to write generated artifact {}",
            destination.display()
        )
    })?;
    Ok(normalize_separators_path(
        destination
            .strip_prefix(project_root)
            .unwrap_or(&destination),
    ))
}

fn seeded_index(seed: u64, label: &str, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    (stable_hash(seed, label) % len as u64) as usize
}

fn seeded_small_int(seed: u64, label: &str) -> i64 {
    (stable_hash(seed, label) % 5) as i64 + 1
}

fn stable_hash(seed: u64, label: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    seed.hash(&mut hasher);
    label.hash(&mut hasher);
    hasher.finish()
}

fn sanitize_identifier(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == '_' || ch == '-' || ch == '.') && !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "generated".to_string()
    } else {
        trimmed
    }
}
