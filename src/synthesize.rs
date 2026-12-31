use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context};
use serde::Serialize;

use crate::ast::{
    self, BinOp, Expr, ExprKind, IntPatternValue as ExactInt, Item, TypeExpr, TypeKind, UnaryOp,
};
use crate::const_eval::IntKind;
use crate::default_values::{self, default_value};
use crate::diagnostics::Diagnostic;
use crate::formatter::format_program;
use crate::ir_builder;
use crate::lexer::{self, TokenKind};
use crate::machine_paths::{canonical_machine_path_buf, normalize_separators_path};
use crate::package_loader::{Sources, ON_DISK};
use crate::package_workflow::collect_project_sources;
use crate::parser;
use crate::scaffold::{self, FnScaffoldOptions, ParamSpec};
use crate::source_files::{with_ending_of, ENDINGS};
use crate::span::Span;
use crate::spec_files::is_spec_file;
use crate::std_names::type_named;
use crate::testgen::{emit, emitted_path};
use crate::type_names;

mod arguments;
mod clauses;
mod project;

use arguments::{Cases, Search};
use clauses::{Bodies, Facts, KeptClause};
use project::ProjectFunction;

const SYNTHESIZE_PROTOCOL_VERSION: &str = "1.0";
const SYNTHESIZE_PHASE: &str = "synthesize";
const SOURCE_KIND_SPEC: &str = "spec";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SynthesizeResponse {
    pub protocol_version: &'static str,
    pub phase: &'static str,
    pub source_kind: &'static str,
    pub target: String,
    pub spec_file: String,
    pub artifacts: Vec<SynthesizeArtifact>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SynthesizeArtifact {
    pub kind: String,
    pub name: String,
    pub path_hint: String,
    pub content: String,
    /// What the tests call: `imports-project` is the function of the project, and
    /// `self-contained` a copy of the function in the file of the tests.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub form: Option<&'static str>,
    /// The file that `--emit-dir` wrote.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub written_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone)]
struct ParsedSpec {
    file: PathBuf,
    source: String,
    function: ast::Function,
    raw_requires: Option<String>,
    raw_ensures: Option<String>,
    source_map: SyntheticSourceMap,
}

#[derive(Debug, Clone, Default)]
struct SpecClauses {
    requires: Option<SourceFragment>,
    ensures: Option<SourceFragment>,
    effects: Option<SourceFragment>,
    capabilities: Option<SourceFragment>,
}

#[derive(Debug, Clone, Default)]
struct TypeIndex {
    structs: BTreeMap<String, Vec<StructShape>>,
    enums: BTreeMap<String, Vec<EnumShape>>,
    /// `type UserId = Int;`: the types that such a name stands for.
    aliases: BTreeMap<String, Vec<TypeExpr>>,
    /// The module of each of these types.
    modules: BTreeMap<String, String>,
    /// The functions of the project outside of its tests, without methods.
    functions: BTreeMap<String, Vec<ProjectFunction>>,
}

#[derive(Debug, Clone)]
struct StructShape {
    name: String,
    form: ast::StructShape,
    fields: Vec<FieldShape>,
    invariant: Option<Expr>,
    invariant_text: Option<String>,
}

#[derive(Debug, Clone)]
struct FieldShape {
    name: String,
    ty: TypeExpr,
}

#[derive(Debug, Clone)]
struct EnumShape {
    name: String,
    variants: Vec<VariantShape>,
}

#[derive(Debug, Clone)]
struct VariantShape {
    name: String,
    payload: Option<TypeExpr>,
}

#[derive(Debug, Clone)]
struct BoundaryCase {
    path: Vec<String>,
    positive_value: String,
    negative_value: String,
    label: String,
    /// `path op literal`.
    op: BinOp,
    literal: String,
}

#[derive(Debug, Clone)]
enum LiteralValue {
    Int(i128),
    Float(f64),
    Bool(bool),
    Char(char),
    String(String),
}

#[derive(Debug, Clone)]
struct SourceFragment {
    text: String,
    span: Span,
}

#[derive(Debug, Clone)]
struct SyntheticSourceMap {
    file: PathBuf,
    source: String,
    synthetic_source: String,
    fallback_span: Span,
    mappings: Vec<SpanMapping>,
}

#[derive(Debug, Clone, Copy)]
struct SpanMapping {
    synthetic: Span,
    original: Span,
}

#[derive(Debug, Clone)]
struct SynthesizeFailure {
    summary: String,
    diagnostics: Vec<SynthesizeRenderedDiagnostic>,
}

#[derive(Debug, Clone)]
struct SynthesizeRenderedDiagnostic {
    code: Option<String>,
    severity: &'static str,
    message: String,
    file: String,
    span: Span,
    line: usize,
    column: usize,
    label: Option<String>,
    help: Vec<String>,
    remediations: Vec<String>,
}

type OverrideMap = BTreeMap<Vec<String>, String>;

impl SourceFragment {
    fn trimmed_text(&self) -> String {
        self.text.trim().to_string()
    }
}

impl SpecClauses {
    fn raw_requires(&self) -> Option<String> {
        self.requires.as_ref().map(SourceFragment::trimmed_text)
    }

    fn raw_ensures(&self) -> Option<String> {
        self.ensures.as_ref().map(SourceFragment::trimmed_text)
    }
}

impl SyntheticSourceMap {
    fn resolve_span(&self, span: Span) -> SynthesizeRenderedDiagnosticSpan {
        let start = self
            .map_offset(span.start)
            .unwrap_or(self.fallback_span.start);
        let end = self
            .map_offset(span.end)
            .or_else(|| self.map_offset(span.start))
            .unwrap_or(start);
        let resolved = Span::new(
            start.min(self.source.len()),
            end.min(self.source.len()).max(start),
        );
        let (line, column) = line_col_for_offset(&self.source, resolved.start);
        SynthesizeRenderedDiagnosticSpan {
            file: normalize_separators_path(&self.file),
            span: resolved,
            line,
            column,
        }
    }

    fn map_offset(&self, offset: usize) -> Option<usize> {
        let clamped = offset.min(self.synthetic_source.len());
        if let Some(mapped) = self.mappings.iter().find_map(|mapping| {
            if clamped < mapping.synthetic.start || clamped > mapping.synthetic.end {
                return None;
            }
            let relative = clamped.saturating_sub(mapping.synthetic.start);
            let original_len = mapping.original.end.saturating_sub(mapping.original.start);
            Some(mapping.original.start + relative.min(original_len))
        }) {
            return Some(mapped);
        }

        self.mappings
            .iter()
            .rev()
            .find(|mapping| mapping.synthetic.end <= clamped)
            .map(|mapping| mapping.original.end)
            .or_else(|| {
                self.mappings
                    .iter()
                    .find(|mapping| mapping.synthetic.start >= clamped)
                    .map(|mapping| mapping.original.start)
            })
    }
}

#[derive(Debug, Clone)]
struct SynthesizeRenderedDiagnosticSpan {
    span: Span,
    file: String,
    line: usize,
    column: usize,
}

impl fmt::Display for SynthesizeFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.summary)?;
        for (index, diagnostic) in self.diagnostics.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            if let Some(code) = &diagnostic.code {
                writeln!(
                    f,
                    "{}[{}]: {}",
                    diagnostic.severity, code, diagnostic.message
                )?;
            } else {
                writeln!(f, "{}: {}", diagnostic.severity, diagnostic.message)?;
            }
            writeln!(
                f,
                "  --> {}:{}:{} [{}..{}]",
                diagnostic.file,
                diagnostic.line,
                diagnostic.column,
                diagnostic.span.start,
                diagnostic.span.end
            )?;
            if let Some(label) = &diagnostic.label {
                writeln!(f, "      = {}", label)?;
            }
            for help in &diagnostic.help {
                writeln!(f, "      help: {}", help)?;
            }
            for remediation in &diagnostic.remediations {
                writeln!(f, "      remediation: {}", remediation)?;
            }
        }
        Ok(())
    }
}

impl std::error::Error for SynthesizeFailure {}

/// What the function and the tests for a spec are made of.
struct Inputs {
    bodies: Bodies,
    dependencies: Dependencies,
    positive: OverrideMap,
    facts: Facts,
}

impl Inputs {
    /// The errors are those of the spec.
    fn of(spec: &ParsedSpec, type_index: &TypeIndex) -> anyhow::Result<Self> {
        validate_signature_types(spec, type_index)?;
        let bodies = Bodies::of(spec, type_index)?;
        let dependencies = collect_type_dependencies(&spec.function, type_index)?;
        let boundaries = match &spec.function.requires {
            Some(requires) => boundary_cases(&spec.function, requires, type_index),
            None => Vec::new(),
        };
        let mut positive = positive_overrides(&boundaries);
        let first = build_param_bindings(&spec.function, type_index, &positive)?;
        let mut facts = Facts::new(&dependencies.types, type_index, &first)?;
        // Each bound has a value, but these do not have to fit each other.
        let search = Search::new(&spec.function, type_index, &dependencies, &facts);
        if let Some(accepted) = search.accepted(&positive)? {
            let first = build_param_bindings(&spec.function, type_index, &accepted)?;
            facts = Facts::new(&dependencies.types, type_index, &first)?;
            positive = accepted;
        }
        Ok(Self {
            bodies,
            dependencies,
            positive,
            facts,
        })
    }
}

/// The first error of each `spec fn` in `source`, for which [`synthesize_from_spec`] gives
/// nothing, with its place. `source` is the text of `file` in `sources`, which has the texts
/// of the files that are not the ones on the disk.
pub(crate) fn spec_errors(
    project_root: &Path,
    file: &Path,
    source: &str,
    sources: &Sources,
) -> anyhow::Result<Vec<String>> {
    let texts = project_texts(project_root, sources)?;
    let type_index = type_index_of(project_root, &texts);
    let specs = match extract_specs_from_source(source, file) {
        Ok(specs) => specs,
        Err(error) => return Ok(vec![one_line(&error, file)]),
    };
    let mut places: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (other, text) in &texts {
        // A broken file has its own error.
        for spec in extract_specs_from_source(text, other).unwrap_or_default() {
            let place = spec.place();
            places.entry(spec.function.name).or_default().push(place);
        }
    }
    let errors = specs.iter().filter_map(|spec| {
        let name = &spec.function.name;
        let same = places.get(name).filter(|places| places.len() > 1);
        if let Some(places) = same {
            let places = places.join(", ");
            return Some(format!(
                "multiple `spec fn {name}` definitions found: {places}"
            ));
        }
        let error = Inputs::of(spec, &type_index).err()?;
        Some(match error.is::<SynthesizeFailure>() {
            true => one_line(&error, file),
            false => format!("{error:#} (at {})", spec.place()),
        })
    });
    Ok(errors.collect())
}

/// The error without its help.
fn one_line(error: &anyhow::Error, file: &Path) -> String {
    let Some(failure) = error.downcast_ref::<SynthesizeFailure>() else {
        return format!("{error:#} (at {})", normalize_separators_path(file));
    };
    let lines = failure.diagnostics.iter().map(|it| {
        let code = it.code.as_ref().map(|code| format!("{code}: "));
        let code = code.unwrap_or_default();
        format!(
            "{code}{} (at {}:{}:{})",
            it.message, it.file, it.line, it.column
        )
    });
    lines.collect::<Vec<_>>().join(" | ")
}

impl ParsedSpec {
    fn place(&self) -> String {
        let start = self.source_map.resolve_span(self.function.span);
        format!("{}:{}:{}", start.file, start.line, start.column)
    }
}

/// The function and the tests for the spec `target`. With `emit_dir`, a folder below the
/// project or an absolute one, it also writes them to files there.
pub fn synthesize_from_spec(
    project_root: &Path,
    target: &str,
    emit_dir: Option<&Path>,
) -> anyhow::Result<SynthesizeResponse> {
    let spec = load_spec(project_root, target)?;
    let type_index = type_index_of(project_root, &project_texts(project_root, &ON_DISK)?);
    let Inputs {
        bodies,
        dependencies,
        positive,
        mut facts,
    } = Inputs::of(&spec, &type_index)?;
    let function_of = |spec: &ParsedSpec, body: &str| {
        let function = scaffold::scaffold_function_with_body(&synthesize_fn_options(spec), body);
        format_artifact_source(&function.content)
    };
    let signature = std_modules_of_signature(&spec.function, &type_index);

    let ensures = spec.function.ensures.as_ref();
    let body = bodies.best(ensures, &mut facts, false);
    let function_content = import_lines(&signature) + &function_of(&spec, &body)?;

    let (mut own_spec, effects) = with_own_effects(&spec);
    let own_body = bodies.best(ensures, &mut facts, true);
    let requires = spec.function.requires.as_ref();
    let requires = clauses::keep(requires, spec.raw_requires.as_ref(), &facts);
    let ensures = clauses::keep(ensures, spec.raw_ensures.as_ref(), &facts);
    let known = project::Known {
        dependencies: &dependencies,
        positive: &positive,
        fulfills_requires: requires.left_out.is_empty(),
        body: &own_body,
    };
    let (of_project, tests) = match project::function_of(&spec.function, &type_index) {
        Ok(None) => (None, Err(anyhow!("the project has no function `{target}`"))),
        Ok(Some(found)) => {
            let tests = project::tests(&spec, &type_index, found, &known, project_root);
            let place = format!("{} has `{target}`", found.file.display());
            (Some(place), tests)
        }
        Err(error) => (Some(error.to_string()), Err(error)),
    };
    let mut notes = Vec::new();
    let (content, form, reason) = match tests {
        Ok((content, of_cases)) => {
            notes.extend(of_cases);
            let reason =
                "tests that call the function of the project and check the clauses of the spec";
            (content, "imports-project", reason.to_string())
        }
        Err(error) => {
            if of_project.is_some() {
                notes.push(format!(
                    "the tests call a copy of `{target}` and not the function of the project: {error}"
                ));
            }
            notes.extend(notes_of_clauses(&requires, &ensures, &own_body));
            own_spec.function.requires = requires.clause;
            own_spec.raw_requires = requires.text;
            own_spec.function.ensures = ensures.clause;
            own_spec.raw_ensures = ensures.text;
            let own_function = function_of(&own_spec, &own_body)?;
            let cases = cases_of_bounds(&own_spec, &type_index, &dependencies, &positive)?;
            notes.extend(arguments::notes(&own_spec, &cases));
            let tests = build_generated_tests(&own_spec, &cases);
            let (content, is_from_ensures) = build_self_contained_fixture(
                &own_spec,
                &type_index,
                &dependencies,
                &effects,
                &own_function,
                tests,
            )?;
            if is_from_ensures {
                notes.push(
                    "no supported requires boundary was found; generated the failing test from a result-only ensures clause instead"
                        .to_string(),
                );
            }
            let reason = format!("self-contained tests of a copy of the function: {error}");
            (content, "self-contained", reason)
        }
    };

    let base_name = sanitize_identifier(&spec.function.name);
    let path = |stem: String| with_ending_of(&spec.file, &stem);
    let mut artifacts = vec![
        SynthesizeArtifact {
            kind: "function".to_string(),
            name: spec.function.name.clone(),
            path_hint: path(format!("src/generated/{base_name}")),
            content: function_content,
            form: None,
            written_path: None,
            reason: Some(
                "materialize this into project source once the synthesized body is ready for iterative refinement"
                    .to_string(),
            ),
        },
        SynthesizeArtifact {
            kind: "attribute-test-fixture".to_string(),
            name: format!("{}_spec_tests", spec.function.name),
            path_hint: path(format!("tests/generated/{base_name}_spec_tests")),
            content,
            form: Some(form),
            written_path: None,
            reason: Some(reason),
        },
    ];
    if let Some(dir) = emit_dir {
        let dir = project_root.join(dir);
        for artifact in &mut artifacts {
            // The function can have a real body by now.
            if artifact.kind == "function" {
                let path = &artifact.path_hint;
                let reason = match &of_project {
                    Some(reason) => Some(reason.clone()),
                    None if emitted_path(project_root, &dir, path).exists() => {
                        Some("the file is there already".to_string())
                    }
                    None => None,
                };
                if let Some(reason) = reason {
                    notes.push(format!("did not write `{path}`: {reason}"));
                    continue;
                }
            }
            let (path, content) = (&artifact.path_hint, &artifact.content);
            artifact.written_path = Some(emit(project_root, &dir, path, content)?);
        }
    }

    Ok(SynthesizeResponse {
        protocol_version: SYNTHESIZE_PROTOCOL_VERSION,
        phase: SYNTHESIZE_PHASE,
        source_kind: SOURCE_KIND_SPEC,
        target: spec.function.name.clone(),
        spec_file: normalize_separators_path(&spec.file),
        artifacts,
        notes,
    })
}

pub fn format_text(response: &SynthesizeResponse) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "synthesize: {} {}",
        response.source_kind, response.target
    ));
    lines.push(format!("spec file: {}", response.spec_file));
    if !response.notes.is_empty() {
        lines.push("notes:".to_string());
        for note in &response.notes {
            lines.push(format!("  - {note}"));
        }
    }

    for artifact in &response.artifacts {
        lines.push(String::new());
        lines.push(format!(
            "artifact {} -> {}",
            artifact.kind, artifact.path_hint
        ));
        if let Some(form) = artifact.form {
            lines.push(format!("form: {form}"));
        }
        if let Some(path) = &artifact.written_path {
            lines.push(format!("written: {path}"));
        }
        if let Some(reason) = &artifact.reason {
            lines.push(format!("reason: {reason}"));
        }
        lines.push(artifact.content.clone());
    }

    lines.join("\n")
}

fn load_spec(project_root: &Path, target: &str) -> anyhow::Result<ParsedSpec> {
    let mut matches = Vec::new();
    for (file, source) in project_texts(project_root, &ON_DISK)? {
        matches.extend(extract_specs_from_source(&source, &file)?);
    }

    let mut selected = matches
        .into_iter()
        .filter(|spec| spec.function.name == target)
        .collect::<Vec<_>>();

    match selected.len() {
        0 => bail!(
            "no `spec fn {target}` found under {}; place specs in `specs/*.{}` or in another file that no program imports",
            project_root.display(),
            ENDINGS[0]
        ),
        1 => Ok(selected.remove(0)),
        _ => {
            let files = selected
                .into_iter()
                .map(|spec| spec.file.to_string_lossy().to_string())
                .collect::<Vec<_>>();
            bail!(
                "multiple `spec fn {target}` definitions found: {}",
                files.join(", ")
            )
        }
    }
}

fn extract_specs_from_source(source: &str, file: &Path) -> anyhow::Result<Vec<ParsedSpec>> {
    let mut specs = Vec::new();
    let mut cursor = 0usize;

    while let Some(start) = find_next_spec_start(source, cursor) {
        let (spec, end) = parse_spec_at(source, file, start)?;
        specs.push(spec);
        cursor = end;
    }

    Ok(specs)
}

fn find_next_spec_start(source: &str, from: usize) -> Option<usize> {
    for (rel, _) in source[from..].match_indices("spec fn") {
        let idx = from + rel;
        let line_start = source[..idx]
            .rfind('\n')
            .map(|value| value + 1)
            .unwrap_or(0);
        if source[line_start..idx].trim().is_empty() {
            return Some(idx);
        }
    }
    None
}

fn parse_spec_at(source: &str, file: &Path, start: usize) -> anyhow::Result<(ParsedSpec, usize)> {
    let after_spec = start + "spec ".len();
    let body_start = find_spec_body_start(source, after_spec).map_err(|_| {
        single_synthesize_error(
            "invalid spec declaration",
            render_manual_synthesize_diagnostic(
                None,
                "error",
                "unterminated spec header",
                file,
                source,
                Span::new(
                    start,
                    source.len().min(after_spec.max(start + "spec fn".len())),
                ),
                None,
                Vec::new(),
                vec![
                    "Terminate the signature with a `{ ... }` body that contains the spec clauses."
                        .to_string(),
                ],
            ),
        )
    })?;
    let body_end = find_matching_brace(source, body_start).map_err(|_| {
        single_synthesize_error(
            "invalid spec declaration",
            render_manual_synthesize_diagnostic(
                None,
                "error",
                "unterminated spec body",
                file,
                source,
                Span::new(body_start, source.len()),
                None,
                Vec::new(),
                vec!["Close the spec body with `}` after the final clause line.".to_string()],
            ),
        )
    })?;
    let header = trimmed_fragment(source, after_spec, body_start).ok_or_else(|| {
        single_synthesize_error(
            "invalid spec declaration",
            render_manual_synthesize_diagnostic(
                None,
                "error",
                "spec declarations must start with `spec fn`",
                file,
                source,
                Span::new(start, body_start.min(start + "spec fn".len())),
                None,
                Vec::new(),
                vec!["Start the declaration with `spec fn <name>(...) -> <type>`.".to_string()],
            ),
        )
    })?;
    if !header.text.starts_with("fn ") {
        return Err(single_synthesize_error(
            "invalid spec declaration",
            render_manual_synthesize_diagnostic(
                None,
                "error",
                "spec declarations must start with `spec fn`",
                file,
                source,
                header.span,
                None,
                Vec::new(),
                vec!["Start the declaration with `spec fn <name>(...) -> <type>`.".to_string()],
            ),
        ));
    }
    for keyword in ["effects", "capabilities", "requires", "ensures"] {
        if let Some(relative) = find_clause(&header.text, keyword) {
            return Err(single_synthesize_error(
                "invalid spec declaration",
                render_manual_synthesize_diagnostic(
                    None,
                    "error",
                    "keep `effects`, `capabilities`, `requires`, and `ensures` inside the spec body for `liyana synthesize`",
                    file,
                    source,
                    Span::new(
                        header.span.start + relative,
                        header.span.start + relative + keyword.len(),
                    ),
                    None,
                    vec![
                        "Only the function signature belongs in the `spec fn` header.".to_string(),
                    ],
                    vec![
                        "Move clause declarations into the `{ ... }` body, one clause per line."
                            .to_string(),
                    ],
                ),
            ));
        }
    }

    let body = &source[body_start + 1..body_end];
    let clauses = parse_spec_body(body, file, source, body_start + 1)?;
    let synthetic = build_synthetic_function_source(file, source, &header, &clauses);
    let function = parse_synthetic_function(&synthetic)?;

    Ok((
        ParsedSpec {
            file: file.to_path_buf(),
            source: source.to_string(),
            function,
            raw_requires: clauses.raw_requires(),
            raw_ensures: clauses.raw_ensures(),
            source_map: synthetic,
        },
        body_end + 1,
    ))
}

/// The tokens of `source` from `start` on, with their places. A bracket in a string or in a
/// comment is no token.
fn tokens_from(source: &str, start: usize) -> impl Iterator<Item = (usize, TokenKind)> {
    let tokens = lexer::lex(&source[start..], "").0.into_iter();
    tokens.map(move |token| (start + token.span.start, token.kind))
}

fn find_spec_body_start(source: &str, start: usize) -> anyhow::Result<usize> {
    let mut depth = 0usize;
    for (at, kind) in tokens_from(source, start) {
        match kind {
            TokenKind::LParen | TokenKind::LBracket => depth += 1,
            TokenKind::RParen | TokenKind::RBracket => depth = depth.saturating_sub(1),
            TokenKind::LBrace if depth == 0 => return Ok(at),
            _ => {}
        }
    }

    bail!("unterminated spec header")
}

/// Where the clause `keyword` of the function starts in its header. The type of a
/// parameter or of the result can have `effects` too: `Fn(T) -> Int effects { E }`.
fn find_clause(header: &str, keyword: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut word_start = None;
    for (at, ch) in header.char_indices().chain([(header.len(), ' ')]) {
        if ch.is_alphanumeric() || ch == '_' {
            word_start.get_or_insert(at);
            continue;
        }
        if let Some(start) = word_start.take() {
            if depth == 0 && &header[start..at] == keyword {
                return Some(start);
            }
        }
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

fn find_matching_brace(source: &str, open_brace: usize) -> anyhow::Result<usize> {
    let mut depth = 0usize;
    for (at, kind) in tokens_from(source, open_brace) {
        match kind {
            TokenKind::LBrace => depth += 1,
            TokenKind::RBrace => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Ok(at);
                }
            }
            _ => {}
        }
    }

    bail!("unterminated spec body")
}

fn parse_spec_body(
    body: &str,
    file: &Path,
    source: &str,
    body_start: usize,
) -> anyhow::Result<SpecClauses> {
    let mut clauses = SpecClauses::default();
    let mut offset = body_start;
    for raw_line in body.split_inclusive('\n') {
        let line = raw_line.strip_suffix('\n').unwrap_or(raw_line);
        let without_comment = strip_line_comment(line);
        let raw = without_comment.trim();
        if raw.is_empty() {
            offset += raw_line.len();
            continue;
        }
        let trimmed_start_in_line = without_comment.find(raw).unwrap_or(0);
        let trimmed_start = offset + trimmed_start_in_line;
        let trimmed_span = Span::new(trimmed_start, trimmed_start + raw.len());
        if let Some(rest) = raw.strip_prefix("requires ") {
            if clauses.requires.is_some() {
                return Err(single_synthesize_error(
                    "invalid spec clause",
                    render_manual_synthesize_diagnostic(
                        None,
                        "error",
                        "duplicate `requires` clause",
                        file,
                        source,
                        trimmed_span,
                        None,
                        Vec::new(),
                        vec![
                            "Keep a single `requires` line in the spec body and merge conditions with `&&` if needed.".to_string(),
                        ],
                    ),
                ));
            }
            let value_start = trimmed_start + "requires ".len();
            clauses.requires = Some(SourceFragment {
                text: rest.to_string(),
                span: Span::new(value_start, value_start + rest.len()),
            });
            offset += raw_line.len();
            continue;
        }
        if let Some(rest) = raw.strip_prefix("ensures ") {
            if clauses.ensures.is_some() {
                return Err(single_synthesize_error(
                    "invalid spec clause",
                    render_manual_synthesize_diagnostic(
                        None,
                        "error",
                        "duplicate `ensures` clause",
                        file,
                        source,
                        trimmed_span,
                        None,
                        Vec::new(),
                        vec![
                            "Keep a single `ensures` line in the spec body and merge conditions with `&&` if needed.".to_string(),
                        ],
                    ),
                ));
            }
            let value_start = trimmed_start + "ensures ".len();
            clauses.ensures = Some(SourceFragment {
                text: rest.to_string(),
                span: Span::new(value_start, value_start + rest.len()),
            });
            offset += raw_line.len();
            continue;
        }
        if raw.starts_with("effects") {
            if clauses.effects.is_some() {
                return Err(single_synthesize_error(
                    "invalid spec clause",
                    render_manual_synthesize_diagnostic(
                        None,
                        "error",
                        "duplicate `effects` clause",
                        file,
                        source,
                        trimmed_span,
                        None,
                        Vec::new(),
                        vec![
                            "Keep one `effects { ... }` line and list every required effect inside the same braces.".to_string(),
                        ],
                    ),
                ));
            }
            clauses.effects = Some(parse_braced_clause(
                raw,
                "effects",
                trimmed_start,
                file,
                source,
            )?);
            offset += raw_line.len();
            continue;
        }
        if raw.starts_with("capabilities") {
            if clauses.capabilities.is_some() {
                return Err(single_synthesize_error(
                    "invalid spec clause",
                    render_manual_synthesize_diagnostic(
                        None,
                        "error",
                        "duplicate `capabilities` clause",
                        file,
                        source,
                        trimmed_span,
                        None,
                        Vec::new(),
                        vec![
                            "Keep one `capabilities { ... }` line and list every required capability inside the same braces.".to_string(),
                        ],
                    ),
                ));
            }
            clauses.capabilities = Some(parse_braced_clause(
                raw,
                "capabilities",
                trimmed_start,
                file,
                source,
            )?);
            offset += raw_line.len();
            continue;
        }
        return Err(single_synthesize_error(
            "invalid spec clause",
            render_manual_synthesize_diagnostic(
                None,
                "error",
                format!("unsupported spec clause `{raw}`"),
                file,
                source,
                trimmed_span,
                None,
                vec![
                    "Supported clauses are `requires`, `ensures`, `effects { ... }`, and `capabilities { ... }`.".to_string(),
                ],
                vec![
                    "Rewrite the line to one of the supported clause forms before re-running `liyana synthesize`.".to_string(),
                ],
            ),
        ));
    }
    Ok(clauses)
}

fn strip_line_comment(line: &str) -> &str {
    let comments = lexer::lex_with_comments(line, "").1;
    comments
        .first()
        .map_or(line, |comment| &line[..comment.span.start])
}

fn parse_braced_clause(
    raw: &str,
    keyword: &str,
    trimmed_start: usize,
    file: &Path,
    source: &str,
) -> anyhow::Result<SourceFragment> {
    let rest = raw[keyword.len()..].trim();
    if !rest.starts_with('{') || !rest.ends_with('}') {
        return Err(single_synthesize_error(
            "invalid spec clause",
            render_manual_synthesize_diagnostic(
                None,
                "error",
                format!("`{keyword}` clauses must use `{{ ... }}`"),
                file,
                source,
                Span::new(trimmed_start, trimmed_start + raw.len()),
                None,
                Vec::new(),
                vec![format!(
                    "Write `{keyword} {{ item1, item2 }}` with comma-separated names inside braces."
                )],
            ),
        ));
    }
    let open_rel = raw
        .find('{')
        .ok_or_else(|| anyhow!("missing opening brace in `{keyword}` clause"))?;
    let close_rel = raw
        .rfind('}')
        .ok_or_else(|| anyhow!("missing closing brace in `{keyword}` clause"))?;
    let inner = raw[open_rel + 1..close_rel].to_string();
    Ok(SourceFragment {
        text: inner,
        span: Span::new(trimmed_start + open_rel + 1, trimmed_start + close_rel),
    })
}

fn build_synthetic_function_source(
    file: &Path,
    source: &str,
    header: &SourceFragment,
    clauses: &SpecClauses,
) -> SyntheticSourceMap {
    let mut synthetic = String::from("module synth.internal;\n");
    let mut mappings = Vec::new();

    append_mapped_fragment(&mut synthetic, &mut mappings, header);
    if let Some(effects) = &clauses.effects {
        synthetic.push_str(" effects { ");
        append_mapped_fragment(&mut synthetic, &mut mappings, effects);
        synthetic.push_str(" }");
    }
    if let Some(capabilities) = &clauses.capabilities {
        synthetic.push_str(" capabilities { ");
        append_mapped_fragment(&mut synthetic, &mut mappings, capabilities);
        synthetic.push_str(" }");
    }
    if let Some(requires) = &clauses.requires {
        synthetic.push_str(" requires ");
        append_mapped_fragment(&mut synthetic, &mut mappings, requires);
    }
    if let Some(ensures) = &clauses.ensures {
        synthetic.push_str(" ensures ");
        append_mapped_fragment(&mut synthetic, &mut mappings, ensures);
    }
    synthetic.push_str(" {\n    ()\n}\n");

    SyntheticSourceMap {
        file: file.to_path_buf(),
        source: source.to_string(),
        synthetic_source: synthetic,
        fallback_span: header.span,
        mappings,
    }
}

fn parse_synthetic_function(source: &SyntheticSourceMap) -> anyhow::Result<ast::Function> {
    let (program, diagnostics) = parser::parse(&source.synthetic_source, "<synthesize-spec>");
    if diagnostics.iter().any(|diag| diag.is_error()) {
        return Err(mapped_synthesize_error(
            "failed to parse synthesized runtime function from spec",
            source,
            diagnostics
                .iter()
                .filter(|diag| diag.is_error())
                .collect::<Vec<_>>(),
        ));
    }
    let program = program.ok_or_else(|| anyhow!("synthetic spec parse produced no AST"))?;
    for item in program.items {
        if let Item::Function(function) = item {
            return Ok(function);
        }
    }
    bail!("synthetic spec parse did not produce a function")
}

fn trimmed_fragment(source: &str, start: usize, end: usize) -> Option<SourceFragment> {
    let slice = source.get(start..end)?;
    let trimmed = slice.trim();
    if trimmed.is_empty() {
        return None;
    }
    let leading = slice.len().saturating_sub(slice.trim_start().len());
    let trailing = slice.len().saturating_sub(slice.trim_end().len());
    let trimmed_start = start + leading;
    let trimmed_end = end.saturating_sub(trailing);
    Some(SourceFragment {
        text: source[trimmed_start..trimmed_end].to_string(),
        span: Span::new(trimmed_start, trimmed_end),
    })
}

fn append_mapped_fragment(
    synthetic: &mut String,
    mappings: &mut Vec<SpanMapping>,
    fragment: &SourceFragment,
) {
    let start = synthetic.len();
    synthetic.push_str(&fragment.text);
    let end = synthetic.len();
    mappings.push(SpanMapping {
        synthetic: Span::new(start, end),
        original: fragment.span,
    });
}

fn single_synthesize_error(
    summary: impl Into<String>,
    diagnostic: SynthesizeRenderedDiagnostic,
) -> anyhow::Error {
    SynthesizeFailure {
        summary: summary.into(),
        diagnostics: vec![diagnostic],
    }
    .into()
}

fn mapped_synthesize_error(
    summary: impl Into<String>,
    source_map: &SyntheticSourceMap,
    diagnostics: Vec<&Diagnostic>,
) -> anyhow::Error {
    SynthesizeFailure {
        summary: summary.into(),
        diagnostics: diagnostics
            .into_iter()
            .map(|diagnostic| render_mapped_synthesize_diagnostic(source_map, diagnostic))
            .collect(),
    }
    .into()
}

fn render_manual_synthesize_diagnostic(
    code: Option<&str>,
    severity: &'static str,
    message: impl Into<String>,
    file: &Path,
    source: &str,
    span: Span,
    label: Option<String>,
    help: Vec<String>,
    remediations: Vec<String>,
) -> SynthesizeRenderedDiagnostic {
    let resolved_span = Span::new(
        span.start.min(source.len()),
        span.end.min(source.len()).max(span.start.min(source.len())),
    );
    let (line, column) = line_col_for_offset(source, resolved_span.start);
    SynthesizeRenderedDiagnostic {
        code: code.map(ToString::to_string),
        severity,
        message: message.into(),
        file: normalize_separators_path(file),
        span: resolved_span,
        line,
        column,
        label,
        help,
        remediations,
    }
}

fn render_mapped_synthesize_diagnostic(
    source_map: &SyntheticSourceMap,
    diagnostic: &Diagnostic,
) -> SynthesizeRenderedDiagnostic {
    let resolved = diagnostic
        .spans
        .first()
        .map(|span| source_map.resolve_span(Span::new(span.start, span.end)))
        .unwrap_or_else(|| source_map.resolve_span(source_map.fallback_span));
    let mut remediations = diagnostic
        .suggested_fixes
        .iter()
        .map(|fix| match &fix.replacement {
            Some(replacement) => {
                format!("{}; suggested replacement `{}`", fix.message, replacement)
            }
            None => fix.message.clone(),
        })
        .collect::<Vec<_>>();
    if remediations.is_empty() {
        remediations.push(
            "Correct the spec clause syntax and rerun `liyana synthesize --from spec <name>`."
                .to_string(),
        );
    }
    SynthesizeRenderedDiagnostic {
        code: Some(diagnostic.code.clone()),
        severity: "error",
        message: diagnostic.message.clone(),
        file: resolved.file,
        span: resolved.span,
        line: resolved.line,
        column: resolved.column,
        label: diagnostic.spans.first().and_then(|span| span.label.clone()),
        help: diagnostic.help.clone(),
        remediations,
    }
}

fn line_col_for_offset(source: &str, offset: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut column = 1usize;

    for byte in source.as_bytes().iter().take(offset.min(source.len())) {
        if *byte == b'\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }

    (line, column)
}

fn format_artifact_source(source: &str) -> anyhow::Result<String> {
    let (program, diagnostics) = parser::parse(source, "<synthesize-artifact>");
    if diagnostics.iter().any(|diag| diag.is_error()) {
        bail!("failed to format synthesized artifact: {diagnostics:#?}");
    }
    let program = program.ok_or_else(|| anyhow!("synthesized artifact parse produced no AST"))?;
    Ok(format_program(&ir_builder::build(&program)))
}

fn validate_signature_types(spec: &ParsedSpec, type_index: &TypeIndex) -> anyhow::Result<()> {
    for param in &spec.function.params {
        validate_signature_type(
            spec,
            type_index,
            &param.ty,
            &format!("parameter `{}`", param.name),
        )?;
    }
    validate_signature_type(spec, type_index, &spec.function.ret_type, "return type")
}

fn validate_signature_type(
    spec: &ParsedSpec,
    type_index: &TypeIndex,
    ty: &TypeExpr,
    context: &str,
) -> anyhow::Result<()> {
    match &ty.kind {
        TypeKind::Unit => Ok(()),
        TypeKind::WithEffects { result, .. } => {
            validate_signature_type(spec, type_index, result, context)
        }
        TypeKind::Hole => Err(single_synthesize_error(
            "invalid spec type",
            render_manual_synthesize_diagnostic(
                None,
                "error",
                format!("type holes are not supported in the {context} for `liyana synthesize`"),
                &spec.file,
                &spec.source,
                spec.source_map.resolve_span(ty.span).span,
                None,
                Vec::new(),
                vec!["Replace `_` with a concrete type before synthesizing.".to_string()],
            ),
        )),
        TypeKind::DynTrait { trait_name } => Err(single_synthesize_error(
            "invalid spec type",
            render_manual_synthesize_diagnostic(
                None,
                "error",
                format!("dynamic trait type `dyn {trait_name}` is not supported in the {context} for `liyana synthesize`"),
                &spec.file,
                &spec.source,
                spec.source_map.resolve_span(ty.span).span,
                None,
                vec![
                    "The current synthesize flow only supports concrete named and builtin types in spec signatures.".to_string(),
                ],
                vec!["Replace the dynamic trait type with a concrete project type.".to_string()],
            ),
        )),
        TypeKind::Named { name, .. } if name == "Fn" => Err(single_synthesize_error(
            "invalid spec type",
            render_manual_synthesize_diagnostic(
                None,
                "error",
                format!("function types are not supported in the {context} for `liyana synthesize`"),
                &spec.file,
                &spec.source,
                spec.source_map.resolve_span(ty.span).span,
                None,
                vec![
                    "The generated test needs a value for each parameter, and `liyana synthesize` cannot make up a function.".to_string(),
                ],
                vec!["Write this function and its tests without a spec.".to_string()],
            ),
        )),
        TypeKind::Named { name, args } => {
            for arg in args {
                validate_signature_type(spec, type_index, arg, context)?;
            }
            if type_names::is_language_type(name) || type_index.alias(name)?.is_some() {
                return Ok(());
            }

            let struct_lookup = type_index.struct_shape(name);
            let enum_lookup = type_index.enum_shape(name);
            match (struct_lookup, enum_lookup) {
                (Ok(Some(_)), Ok(None)) | (Ok(None), Ok(Some(_))) => Ok(()),
                (Ok(None), Ok(None)) if has_value_without_declaration(name) => Ok(()),
                (Ok(None), Ok(None)) if default_values::is_known_type(name) => {
                    Err(single_synthesize_error(
                        "invalid spec type",
                        render_manual_synthesize_diagnostic(
                            None,
                            "error",
                            format!("type `{name}` is not supported in the {context} for `liyana synthesize`"),
                            &spec.file,
                            &spec.source,
                            spec.source_map.resolve_span(ty.span).span,
                            None,
                            vec![format!(
                                "The generated tests need a value of each type. There is one for {}.",
                                default_values::TYPES_WITH_VALUE
                            )],
                            vec!["Write this function and its tests without a spec.".to_string()],
                        ),
                    ))
                }
                (Ok(None), Ok(None)) => Err(single_synthesize_error(
                    "invalid spec type",
                    render_manual_synthesize_diagnostic(
                        None,
                        "error",
                        format!("unknown type `{name}` in {context}"),
                        &spec.file,
                        &spec.source,
                        spec.source_map.resolve_span(ty.span).span,
                        None,
                        Vec::new(),
                        vec![match type_named(name) {
                            Some(own) => format!("Write `{own}`."),
                            None => "Declare the type in project sources outside `specs/`, or correct the referenced type name.".to_string(),
                        }],
                    ),
                )),
                (Err(err), _) | (_, Err(err)) => Err(single_synthesize_error(
                    "invalid spec type",
                    render_manual_synthesize_diagnostic(
                        None,
                        "error",
                        err.to_string(),
                        &spec.file,
                        &spec.source,
                        spec.source_map.resolve_span(ty.span).span,
                        None,
                        vec![
                            format!(
                                "The {context} must resolve to exactly one project-defined type before synthesis can continue."
                            ),
                        ],
                        vec![
                            "Rename or remove conflicting type definitions so the spec refers to a single project type.".to_string(),
                        ],
                    ),
                )),
                (Ok(Some(_)), Ok(Some(_))) => Err(single_synthesize_error(
                    "invalid spec type",
                    render_manual_synthesize_diagnostic(
                        None,
                        "error",
                        format!("type `{name}` is ambiguous across multiple project definitions"),
                        &spec.file,
                        &spec.source,
                        spec.source_map.resolve_span(ty.span).span,
                        None,
                        Vec::new(),
                        vec![
                            "Rename or remove the conflicting project types so the spec resolves uniquely.".to_string(),
                        ],
                    ),
                )),
            }
        }
    }
}

/// The files of the project with their texts, in the order of their paths. `sources` has the
/// texts of the files that are not the ones on the disk, also of files that are not there.
fn project_texts(project_root: &Path, sources: &Sources) -> anyhow::Result<Vec<(PathBuf, String)>> {
    let mut files = Vec::new();
    collect_project_sources(project_root, &mut files)?;
    let root = canonical_machine_path_buf(project_root);
    let new = sources.keys().filter(|file| !file.exists());
    let new = new.filter_map(|file| Some(project_root.join(file.strip_prefix(&root).ok()?)));
    files.extend(new);
    files.sort();
    let texts = files.into_iter().map(|file| {
        let text = match sources.get(&canonical_machine_path_buf(&file)) {
            Some(text) => text.clone(),
            None => fs::read_to_string(&file)
                .with_context(|| format!("failed to read {}", file.display()))?,
        };
        Ok((file, text))
    });
    texts.collect()
}

fn type_index_of(project_root: &Path, texts: &[(PathBuf, String)]) -> TypeIndex {
    let mut index = TypeIndex::default();
    for (file, source) in texts {
        let below = file.strip_prefix(project_root).unwrap_or(file);
        if path_has_component(below, "specs") || is_spec_file(source) {
            continue;
        }
        let (program, diagnostics) = parser::parse(source, &file.to_string_lossy());
        if diagnostics.iter().any(|diag| diag.is_error()) {
            continue;
        }
        let Some(program) = program else {
            continue;
        };
        let module_name = program.module.as_ref().map(|module| module.path.join("."));
        if is_generated_module(module_name.as_deref()) {
            continue;
        }

        if !path_has_component(below, "tests") {
            index.add_functions(&program, source, below);
        }
        if let Some(module) = module_name {
            for item in &program.items {
                let name = match item {
                    Item::Struct(it) => Some(it.name.as_str()),
                    Item::Enum(it) => Some(it.name.as_str()),
                    Item::Function(it) => ast::decode_internal_type_alias(&it.name),
                    _ => None,
                };
                if let Some(name) = name {
                    index.modules.insert(name.to_string(), module.clone());
                }
            }
        }
        index.extend_from_program(&program, source);
    }

    index
}

fn path_has_component(path: &Path, needle: &str) -> bool {
    path.components()
        .any(|component| component.as_os_str().to_string_lossy() == needle)
}

/// Whether the module is a file of `liyana testgen` or `liyana synthesize`.
fn is_generated_module(module: Option<&str>) -> bool {
    let mut parts = module.unwrap_or_default().split('.');
    parts.next() == Some("generated") && matches!(parts.next(), Some("testgen" | "synthesize"))
}

impl TypeIndex {
    /// The functions of a file that tests can call by their names.
    fn add_functions(&mut self, program: &ast::Program, source: &str, file: &Path) {
        let imports = program.imports.iter();
        let imports = imports.filter_map(|it| source.get(it.span.start..it.span.end));
        let imports = imports.map(|it| format!("{};", it.trim_end_matches(';')));
        let imports: Vec<_> = imports.collect();
        for item in &program.items {
            let Item::Function(function) = item else {
                continue;
            };
            let name = &function.name;
            if ast::decode_internal_type_alias(name).is_some()
                || ast::decode_internal_const(name).is_some()
            {
                continue;
            }
            let functions = self.functions.entry(name.clone()).or_default();
            functions.push(ProjectFunction {
                file: file.to_path_buf(),
                module: program.module.as_ref().map(|it| it.path.join(".")),
                imports: imports.clone(),
                function: function.clone(),
            });
        }
    }

    fn extend_from_program(&mut self, program: &ast::Program, source: &str) {
        for item in &program.items {
            match item {
                Item::Struct(strukt) => {
                    self.structs
                        .entry(strukt.name.clone())
                        .or_default()
                        .push(StructShape {
                            name: strukt.name.clone(),
                            form: strukt.shape,
                            fields: strukt
                                .fields
                                .iter()
                                .map(|field| FieldShape {
                                    name: field.name.clone(),
                                    ty: field.ty.clone(),
                                })
                                .collect(),
                            invariant: strukt.invariant.clone(),
                            invariant_text: strukt
                                .invariant
                                .as_ref()
                                .and_then(|expr| source.get(expr.span.start..expr.span.end))
                                .map(|value| value.trim().to_string()),
                        });
                }
                Item::Enum(enm) => {
                    self.enums
                        .entry(enm.name.clone())
                        .or_default()
                        .push(EnumShape {
                            name: enm.name.clone(),
                            variants: enm
                                .variants
                                .iter()
                                .map(|variant| VariantShape {
                                    name: variant.name.clone(),
                                    payload: variant.payload.clone(),
                                })
                                .collect(),
                        });
                }
                Item::Function(function) if function.generics.is_empty() => {
                    if let Some(name) = ast::decode_internal_type_alias(&function.name) {
                        let targets = self.aliases.entry(name.to_string()).or_default();
                        targets.push(function.ret_type.clone());
                    }
                }
                Item::Function(_) | Item::Trait(_) | Item::Impl(_) | Item::Effect(_) => {}
            }
        }
    }

    /// Whether the project declares the type `name` itself.
    fn declares(&self, name: &str) -> bool {
        self.structs.contains_key(name)
            || self.enums.contains_key(name)
            || self.aliases.contains_key(name)
    }

    fn alias(&self, name: &str) -> anyhow::Result<Option<&TypeExpr>> {
        match self.aliases.get(name).map(Vec::as_slice) {
            None => Ok(None),
            Some([target]) => Ok(Some(target)),
            Some(_) => bail!("type `{name}` is ambiguous across multiple project files"),
        }
    }

    /// The kind of the integer that `path` names, for example `user.age` or `result`.
    fn integer_at(&self, function: &ast::Function, path: &[String]) -> Option<IntKind> {
        let (root, mut fields) = path.split_first()?;
        let param = function.params.iter().find(|it| &it.name == root);
        let mut ty = match param {
            Some(param) => &param.ty,
            None if root == "result" => &function.ret_type,
            None => return None,
        };
        // Each step takes a field or an alias; a circle of aliases has no end.
        for _ in 0..64 {
            let TypeKind::Named { name, args } = &ty.kind else {
                return None;
            };
            if let Some(kind) = IntKind::from_type_name(name) {
                return fields.is_empty().then_some(kind);
            }
            if let Some(target) = self.alias(name).ok()? {
                ty = target;
                continue;
            }
            let shape = self.struct_shape(name).ok()?;
            ty = match (fields.split_first(), shape) {
                (Some((field, rest)), shape) => {
                    fields = rest;
                    match shape {
                        Some(shape) => &shape.fields.iter().find(|it| &it.name == field)?.ty,
                        None if name == "Tuple" => args.get(field.parse::<usize>().ok()?)?,
                        None => return None,
                    }
                }
                (None, Some(shape)) if shape.form == ast::StructShape::Refined => {
                    &shape.fields.first()?.ty
                }
                (None, _) => return None,
            };
        }
        None
    }

    fn struct_shape(&self, name: &str) -> anyhow::Result<Option<&StructShape>> {
        match self.structs.get(name) {
            None => Ok(None),
            Some(entries) if entries.len() == 1 => Ok(entries.first()),
            Some(_) => bail!("type `{name}` is ambiguous across multiple project files"),
        }
    }

    fn enum_shape(&self, name: &str) -> anyhow::Result<Option<&EnumShape>> {
        match self.enums.get(name) {
            None => Ok(None),
            Some(entries) if entries.len() == 1 => Ok(entries.first()),
            Some(_) => bail!("type `{name}` is ambiguous across multiple project files"),
        }
    }
}

fn synthesize_fn_options(spec: &ParsedSpec) -> FnScaffoldOptions {
    FnScaffoldOptions {
        name: spec.function.name.clone(),
        params: spec
            .function
            .params
            .iter()
            .map(|param| ParamSpec {
                name: param.name.clone(),
                ty: render_type_expr(&param.ty),
            })
            .collect(),
        return_type: render_type_expr(&spec.function.ret_type),
        effects: spec.function.effects.clone(),
        capabilities: spec.function.capabilities.clone(),
        requires: spec.raw_requires.clone(),
        ensures: spec.raw_ensures.clone(),
    }
}

/// Says which parts of the clauses the tests do not have. The function has all of them.
fn notes_of_clauses(requires: &KeptClause, ensures: &KeptClause, body: &str) -> Vec<String> {
    let mut notes = Vec::new();
    let clauses = [("requires", requires), ("ensures", ensures)];
    for (keyword, clause) in clauses {
        for (text, is_broken) in &clause.left_out {
            let reason = match (is_broken, keyword) {
                (true, "requires") => "found no values that fulfill it".to_string(),
                (true, _) => format!("the generated body `{body}` breaks it"),
                (false, _) => "it uses more than the parameters, `result`, literals, constructors and operators".to_string(),
            };
            notes.push(format!(
                "left `{}` out of the `{keyword}` clause in the tests: {reason}",
                text.trim()
            ));
        }
    }
    notes
}

/// `spec` with the short names of its effects, and the names among them that the
/// language does not have. The fixture imports no module, so it declares those.
fn with_own_effects(spec: &ParsedSpec) -> (ParsedSpec, BTreeSet<String>) {
    let mut spec = spec.clone();
    let mut declared = BTreeSet::new();
    let function = &mut spec.function;
    for names in [&mut function.effects, &mut function.capabilities] {
        let mut seen = BTreeSet::new();
        for name in std::mem::take(names) {
            let short = name.rsplit('.').next().unwrap_or(&name).to_string();
            if !crate::effects::KNOWN_EFFECTS.contains(&short.as_str()) {
                declared.insert(short.clone());
            }
            if seen.insert(short.clone()) {
                names.push(short);
            }
        }
    }
    (spec, declared)
}

fn build_self_contained_fixture(
    spec: &ParsedSpec,
    type_index: &TypeIndex,
    dependencies: &Dependencies,
    effects: &BTreeSet<String>,
    function_content: &str,
    (tests, used_ensures_fallback): (Vec<String>, bool),
) -> anyhow::Result<(String, bool)> {
    let mut sections = vec![project::module_line(&spec.function.name)];
    let mut modules = dependencies.modules.clone();
    if tests.iter().any(|test| test.contains("    assert(")) {
        modules.insert("std.testing");
    }
    if !modules.is_empty() {
        sections.push(import_lines(&modules).trim_end().to_string());
        sections.push(String::new());
    }
    for effect in effects {
        sections.push(format!("effect {effect};\n"));
    }
    for dependency in &dependencies.types {
        sections.push(render_dependency(dependency, type_index)?);
        sections.push(String::new());
    }
    sections.push(function_content.to_string());
    sections.push(String::new());

    for test in tests {
        sections.push(test);
        sections.push(String::new());
    }

    while matches!(sections.last(), Some(last) if last.is_empty()) {
        sections.pop();
    }

    Ok((sections.join("\n"), used_ensures_fallback))
}

/// What a file needs to name the types of a signature.
#[derive(Default)]
struct Dependencies {
    /// The types of the project, each one after the types in it.
    types: Vec<String>,
    /// The modules of `std` to import.
    modules: BTreeSet<&'static str>,
}

fn import_lines(modules: &BTreeSet<&'static str>) -> String {
    let lines = modules.iter().map(|module| format!("import {module};\n"));
    match modules.is_empty() {
        true => String::new(),
        false => lines.collect::<String>() + "\n",
    }
}

/// The modules of `std` for the types that the signature itself names.
fn std_modules_of_signature(
    function: &ast::Function,
    type_index: &TypeIndex,
) -> BTreeSet<&'static str> {
    fn visit(ty: &TypeExpr, type_index: &TypeIndex, modules: &mut BTreeSet<&'static str>) {
        if let TypeKind::Named { name, args } = &ty.kind {
            if !type_index.declares(name) {
                modules.extend(default_values::std_module(name));
            }
            for arg in args {
                visit(arg, type_index, modules);
            }
        }
    }
    let mut modules = BTreeSet::new();
    let params = function.params.iter().map(|param| &param.ty);
    for ty in params.chain([&function.ret_type]) {
        visit(ty, type_index, &mut modules);
    }
    modules
}

/// Whether the tests can have a value of the type `name` although the project does
/// not declare it.
fn has_value_without_declaration(name: &str) -> bool {
    matches!(name, "String" | "Option" | "Result") || default_values::std_module(name).is_some()
}

fn collect_type_dependencies(
    function: &ast::Function,
    type_index: &TypeIndex,
) -> anyhow::Result<Dependencies> {
    let mut ordered = Dependencies::default();
    let mut visited = BTreeSet::new();
    let mut stack = BTreeSet::new();

    for param in &function.params {
        visit_type_dependencies(
            &param.ty,
            type_index,
            &mut visited,
            &mut stack,
            &mut ordered,
        )?;
    }
    visit_type_dependencies(
        &function.ret_type,
        type_index,
        &mut visited,
        &mut stack,
        &mut ordered,
    )?;

    Ok(ordered)
}

fn visit_type_dependencies(
    ty: &TypeExpr,
    type_index: &TypeIndex,
    visited: &mut BTreeSet<String>,
    stack: &mut BTreeSet<String>,
    ordered: &mut Dependencies,
) -> anyhow::Result<()> {
    if let TypeKind::WithEffects { result, .. } = &ty.kind {
        return visit_type_dependencies(result, type_index, visited, stack, ordered);
    }
    let TypeKind::Named { name, args } = &ty.kind else {
        return Ok(());
    };

    if type_names::is_language_type(name)
        || !type_index.declares(name) && has_value_without_declaration(name)
    {
        ordered.modules.extend(default_values::std_module(name));
        for arg in args {
            visit_type_dependencies(arg, type_index, visited, stack, ordered)?;
        }
        return Ok(());
    }

    if visited.contains(name) {
        return Ok(());
    }
    if !stack.insert(name.clone()) {
        return Ok(());
    }

    if let Some(target) = type_index.alias(name)? {
        visit_type_dependencies(target, type_index, visited, stack, ordered)?;
        ordered.types.push(name.clone());
        visited.insert(name.clone());
        stack.remove(name);
        return Ok(());
    }

    if let Some(strukt) = type_index.struct_shape(name)? {
        for field in &strukt.fields {
            visit_type_dependencies(&field.ty, type_index, visited, stack, ordered)?;
        }
        ordered.types.push(name.clone());
        visited.insert(name.clone());
        stack.remove(name);
        return Ok(());
    }

    if let Some(enm) = type_index.enum_shape(name)? {
        for variant in &enm.variants {
            if let Some(payload) = &variant.payload {
                visit_type_dependencies(payload, type_index, visited, stack, ordered)?;
            }
        }
        ordered.types.push(name.clone());
        visited.insert(name.clone());
        stack.remove(name);
        return Ok(());
    }

    bail!("cannot synthesize self-contained fixture because type `{name}` is not defined in project sources")
}

fn render_dependency(name: &str, type_index: &TypeIndex) -> anyhow::Result<String> {
    if let Some(target) = type_index.alias(name)? {
        return Ok(format!("type {name} = {};", render_type_expr(target)));
    }
    if let Some(strukt) = type_index.struct_shape(name)? {
        return Ok(render_struct_definition(strukt));
    }
    if let Some(enm) = type_index.enum_shape(name)? {
        return Ok(render_enum_definition(enm));
    }
    bail!("missing dependency definition for `{name}`")
}

fn render_struct_definition(strukt: &StructShape) -> String {
    let name = &strukt.name;
    let types = strukt.fields.iter().map(|it| render_type_expr(&it.ty));
    let types = types.collect::<Vec<_>>().join(", ");
    let condition = |keyword: &str| match &strukt.invariant_text {
        Some(text) => format!(" {keyword} {}", text.trim()),
        None => String::new(),
    };
    match strukt.form {
        ast::StructShape::Named => {}
        ast::StructShape::Tuple => {
            return format!("struct {name}({types}){};", condition("invariant"))
        }
        ast::StructShape::Unit => return format!("struct {name};"),
        ast::StructShape::Newtype => {
            return format!("newtype {name} = {types}{};", condition("where"))
        }
        ast::StructShape::Refined => {
            return format!("type {name} = {types}{};", condition("where"))
        }
    }
    let mut lines = Vec::new();
    lines.push(format!("struct {} {{", strukt.name));
    for field in &strukt.fields {
        lines.push(format!(
            "    {}: {},",
            field.name,
            render_type_expr(&field.ty)
        ));
    }
    lines.push("}".to_string());
    if let Some(invariant) = &strukt.invariant_text {
        lines.push(format!("invariant {}", invariant.trim()));
    }
    lines.join("\n")
}

fn render_enum_definition(enm: &EnumShape) -> String {
    let mut lines = Vec::new();
    lines.push(format!("enum {} {{", enm.name));
    for variant in &enm.variants {
        match &variant.payload {
            Some(payload) => {
                lines.push(format!(
                    "    {}({}),",
                    variant.name,
                    render_type_expr(payload)
                ));
            }
            None => lines.push(format!("    {},", variant.name)),
        }
    }
    lines.push("}".to_string());
    lines.join("\n")
}

/// The comparisons in `clause` that give a parameter or a part of it a bound. `x >= 0` holds
/// for each `UInt8`, so there is none for it.
fn boundary_cases(
    function: &ast::Function,
    clause: &Expr,
    type_index: &TypeIndex,
) -> Vec<BoundaryCase> {
    let mut cases = derive_boundary_cases(clause);
    cases.retain(|case| match type_index.integer_at(function, &case.path) {
        Some(kind) => {
            let is_inside = |value: &String| {
                let value = value.parse::<i128>();
                value.is_ok_and(|it| kind.contains(ExactInt::from(it)))
            };
            is_inside(&case.positive_value) && is_inside(&case.negative_value)
        }
        None => true,
    });
    cases
}

/// The arguments for the `requires` clause of `spec`. `positive` fulfills it.
fn cases_of_bounds(
    spec: &ParsedSpec,
    type_index: &TypeIndex,
    dependencies: &Dependencies,
    positive: &OverrideMap,
) -> anyhow::Result<Cases> {
    let first = build_param_bindings(&spec.function, type_index, positive)?;
    let facts = Facts::new(&dependencies.types, type_index, &first)?;
    Search::new(&spec.function, type_index, dependencies, &facts).cases(spec, positive)
}

/// The tests for the arguments in `cases` that call `callee`.
fn render_tests(
    spec: &ParsedSpec,
    callee: &str,
    cases: &Cases,
    assert_ensures: bool,
) -> Vec<String> {
    let name = "happy_path";
    let mut tests = vec![render_positive_test(
        spec,
        callee,
        &cases.accepted,
        name,
        assert_ensures,
    )];
    for (label, bindings) in &cases.edges {
        let name = format!("at_{label}");
        let test = render_positive_test(spec, callee, bindings, &name, assert_ensures);
        tests.push(test);
    }
    for refused in &cases.refused {
        let (bindings, label) = (&refused.bindings, &refused.label);
        tests.push(render_negative_boundary_test(spec, callee, bindings, label));
    }
    tests
}

/// The tests for `spec`, whose clauses are the kept ones. The flag says that the failing test
/// comes from the `ensures` clause.
fn build_generated_tests(spec: &ParsedSpec, cases: &Cases) -> (Vec<String>, bool) {
    let has_refused = !cases.refused.is_empty();
    let mut tests = render_tests(spec, &spec.function.name, cases, !has_refused);
    if has_refused {
        return (tests, false);
    }

    if let (Some(ensures), Some(raw_ensures)) =
        (spec.function.ensures.as_ref(), spec.raw_ensures.as_ref())
    {
        let names = spec.function.params.iter().map(|it| it.name.clone());
        if !expr_mentions_params(ensures, &names.collect()) {
            let test = render_negative_ensures_test(spec, &cases.accepted, raw_ensures.trim());
            tests.push(test);
            return (tests, true);
        }
    }

    (tests, false)
}

/// The values that fulfill the `boundaries`: for each path the last one that fulfills all of
/// its boundaries.
fn positive_overrides(boundaries: &[BoundaryCase]) -> OverrideMap {
    let mut overrides = OverrideMap::new();
    for boundary in boundaries {
        let of_path = || boundaries.iter().filter(|it| it.path == boundary.path);
        let fulfills_all =
            |value: &str| of_path().all(|it| clauses::literals_hold(it.op, value, &it.literal));
        let value = &boundary.positive_value;
        if !overrides.contains_key(&boundary.path) || fulfills_all(value) {
            overrides.insert(boundary.path.clone(), value.clone());
        }
    }
    overrides
}

/// `let name: ty = value;` in a test.
#[derive(Clone)]
struct Binding {
    name: String,
    ty: String,
    value: String,
}

fn build_param_bindings(
    function: &ast::Function,
    type_index: &TypeIndex,
    overrides: &OverrideMap,
) -> anyhow::Result<Vec<Binding>> {
    function
        .params
        .iter()
        .map(|param| {
            let value = default_value_for_type(
                &param.ty,
                type_index,
                &overrides_for_root(overrides, &param.name),
            )?;
            Ok(Binding {
                name: param.name.clone(),
                ty: render_type_expr(&param.ty),
                value,
            })
        })
        .collect()
}

fn overrides_for_root(overrides: &OverrideMap, root: &str) -> OverrideMap {
    let mut relative = OverrideMap::new();
    for (path, value) in overrides {
        if path.first().map(|segment| segment.as_str()) == Some(root) {
            relative.insert(path[1..].to_vec(), value.clone());
        }
    }
    relative
}

/// A test that calls `callee`, which is the function of `spec` or the one of the project.
fn render_positive_test(
    spec: &ParsedSpec,
    callee: &str,
    bindings: &[Binding],
    name: &str,
    assert_ensures: bool,
) -> String {
    let ensures = spec.raw_ensures.as_ref().filter(|_| assert_ensures);
    let mut lines = Vec::new();
    lines.push("#[test]".to_string());
    lines.push(format!(
        "fn test_{}_{}() -> (){} {{",
        sanitize_identifier(&spec.function.name),
        sanitize_identifier(name),
        effect_clauses(&spec.function, ensures.is_some())
    ));
    append_bindings(&mut lines, bindings);
    let call = call_expression(callee, bindings);
    match ensures {
        Some(ensures) => {
            let (old, ensures) = clauses::after_call(ensures.trim(), &spec.function.params);
            lines.extend(old);
            lines.push(format!("    let result = {call};"));
            lines.push(format!("    assert({ensures});"));
        }
        None => lines.push(call_for_nothing(&spec.function, &call)),
    }
    lines.push("}".to_string());
    lines.join("\n")
}

fn render_negative_boundary_test(
    spec: &ParsedSpec,
    callee: &str,
    bindings: &[Binding],
    label: &str,
) -> String {
    let mut lines = Vec::new();
    lines.push("#[test]".to_string());
    lines.push("#[should_panic]".to_string());
    lines.push(format!(
        "fn test_{}_requires_{}() -> (){} {{",
        sanitize_identifier(&spec.function.name),
        sanitize_identifier(label),
        effect_clauses(&spec.function, false)
    ));
    append_bindings(&mut lines, bindings);
    let call = call_expression(callee, bindings);
    lines.push(call_for_nothing(&spec.function, &call));
    lines.push("}".to_string());
    lines.join("\n")
}

fn render_negative_ensures_test(spec: &ParsedSpec, bindings: &[Binding], ensures: &str) -> String {
    let mut lines = Vec::new();
    lines.push("#[test]".to_string());
    lines.push("#[should_panic]".to_string());
    lines.push(format!(
        "fn test_{}_ensures_guard() -> (){} {{",
        sanitize_identifier(&spec.function.name),
        effect_clauses(&spec.function, true)
    ));
    append_bindings(&mut lines, bindings);
    let call = call_expression(&spec.function.name, bindings);
    lines.push(format!("    let result = {call};"));
    lines.push(format!("    assert(!({ensures}));"));
    lines.push("}".to_string());
    lines.join("\n")
}

/// The statement for a call whose result the test does not use.
fn call_for_nothing(function: &ast::Function, call: &str) -> String {
    match render_type_expr(&function.ret_type).as_str() {
        "()" => format!("    {call};"),
        _ => format!("    let _ = {call};"),
    }
}

/// The effects and capabilities of the function, for a test that calls it. `assert` panics.
fn effect_clauses(function: &ast::Function, has_assertion: bool) -> String {
    let clause = |keyword: &str, names: &[String]| match names {
        [] => String::new(),
        names => format!(" {keyword} {{ {} }}", names.join(", ")),
    };
    let mut effects = function.effects.clone();
    if has_assertion && !effects.iter().any(|it| it == "panic") {
        effects.push("panic".to_string());
    }
    clause("effects", &effects) + &clause("capabilities", &function.capabilities)
}

fn append_bindings(lines: &mut Vec<String>, bindings: &[Binding]) {
    for Binding { name, ty, value } in bindings {
        lines.push(format!("    let {name}: {ty} = {value};"));
    }
}

fn call_expression(callee: &str, bindings: &[Binding]) -> String {
    let args = bindings
        .iter()
        .map(|binding| binding.name.clone())
        .collect::<Vec<_>>()
        .join(", ");
    format!("{callee}({args})")
}

fn derive_boundary_cases(expr: &Expr) -> Vec<BoundaryCase> {
    let mut out = Vec::new();
    collect_boundary_cases(expr, &mut out);
    out
}

fn collect_boundary_cases(expr: &Expr, out: &mut Vec<BoundaryCase>) {
    match &expr.kind {
        ExprKind::Binary {
            op: BinOp::And,
            lhs,
            rhs,
        } => {
            collect_boundary_cases(lhs, out);
            collect_boundary_cases(rhs, out);
        }
        _ => {
            if let Some(case) = boundary_case(expr) {
                out.push(case);
            }
        }
    }
}

fn boundary_case(expr: &Expr) -> Option<BoundaryCase> {
    match &expr.kind {
        ExprKind::Var(name) => Some(BoundaryCase {
            path: vec![name.clone()],
            positive_value: "true".to_string(),
            negative_value: "false".to_string(),
            label: format!("{name}_is_true"),
            op: BinOp::Eq,
            literal: "true".to_string(),
        }),
        ExprKind::Unary {
            op: UnaryOp::Not,
            expr,
        } => access_path(expr).map(|path| BoundaryCase {
            label: format!("{}_is_false", path.join("_")),
            path,
            positive_value: "false".to_string(),
            negative_value: "true".to_string(),
            op: BinOp::Eq,
            literal: "false".to_string(),
        }),
        ExprKind::Binary { op, lhs, rhs } => {
            if let (Some(path), Some(literal)) = (access_path(lhs), literal_value(rhs)) {
                return boundary_case_from_comparison(path, *op, literal);
            }
            if let (Some(path), Some(literal)) = (access_path(rhs), literal_value(lhs)) {
                return boundary_case_from_comparison(path, flip_operator(*op), literal);
            }
            None
        }
        _ => None,
    }
}

fn boundary_case_from_comparison(
    path: Vec<String>,
    op: BinOp,
    literal: LiteralValue,
) -> Option<BoundaryCase> {
    let label = format!("{}_{}", path.join("_"), operator_name(op));
    match literal {
        LiteralValue::Int(value) => {
            let (positive, negative) = match op {
                BinOp::Gt => (value + 1, value),
                BinOp::Ge => (value, value - 1),
                BinOp::Lt => (value - 1, value),
                BinOp::Le => (value, value + 1),
                BinOp::Eq => (value, value + 1),
                BinOp::Ne => (value + 1, value),
                _ => return None,
            };
            Some(BoundaryCase {
                path,
                positive_value: positive.to_string(),
                negative_value: negative.to_string(),
                label,
                op,
                literal: value.to_string(),
            })
        }
        LiteralValue::Float(value) => {
            let epsilon = 1.0;
            let (positive, negative) = match op {
                BinOp::Gt => (value + epsilon, value),
                BinOp::Ge => (value, value - epsilon),
                BinOp::Lt => (value - epsilon, value),
                BinOp::Le => (value, value + epsilon),
                BinOp::Eq => (value, value + epsilon),
                BinOp::Ne => (value + epsilon, value),
                _ => return None,
            };
            Some(BoundaryCase {
                path,
                positive_value: trim_float(positive),
                negative_value: trim_float(negative),
                label,
                op,
                literal: trim_float(value),
            })
        }
        LiteralValue::Bool(value) => {
            let (positive, negative) = match op {
                BinOp::Eq => (value, !value),
                BinOp::Ne => (!value, value),
                _ => return None,
            };
            Some(BoundaryCase {
                path,
                positive_value: positive.to_string(),
                negative_value: negative.to_string(),
                label,
                op,
                literal: value.to_string(),
            })
        }
        LiteralValue::Char(value) => {
            let positive = match op {
                BinOp::Eq => value,
                BinOp::Ne => next_char(value),
                _ => return None,
            };
            let negative = match op {
                BinOp::Eq => next_char(value),
                BinOp::Ne => value,
                _ => return None,
            };
            Some(BoundaryCase {
                path,
                positive_value: render_char(positive),
                negative_value: render_char(negative),
                label,
                op,
                literal: render_char(value),
            })
        }
        LiteralValue::String(value) => {
            let alternative = if value.is_empty() {
                "sample".to_string()
            } else {
                format!("{value}_alt")
            };
            let (positive, negative) = match op {
                BinOp::Eq => (&value, &alternative),
                BinOp::Ne => (&alternative, &value),
                _ => return None,
            };
            Some(BoundaryCase {
                path,
                positive_value: render_string_literal(positive),
                negative_value: render_string_literal(negative),
                label,
                op,
                literal: render_string_literal(&value),
            })
        }
    }
}

fn default_value_for_type(
    ty: &TypeExpr,
    type_index: &TypeIndex,
    overrides: &OverrideMap,
) -> anyhow::Result<String> {
    value_inside(ty, type_index, overrides, &mut Vec::new())
}

/// A value of `ty` with the `overrides` in it. `open` has the types of the project
/// that the value is a part of.
fn value_inside(
    ty: &TypeExpr,
    type_index: &TypeIndex,
    overrides: &OverrideMap,
    open: &mut Vec<String>,
) -> anyhow::Result<String> {
    let outer = match &ty.kind {
        TypeKind::Named { name, .. } => Some(name.as_str()),
        _ => None,
    };
    if let (Some("Tuple"), TypeKind::Named { args, .. }) = (outer, &ty.kind) {
        let parts = args.iter().enumerate().map(|(index, arg)| {
            let overrides = child_overrides(overrides, &index.to_string());
            value_inside(arg, type_index, &overrides, open)
        });
        let parts = parts.collect::<anyhow::Result<Vec<_>>>()?;
        let comma = if parts.len() == 1 { "," } else { "" };
        return Ok(format!("({}{comma})", parts.join(", ")));
    }
    let is_of_project = outer.is_some_and(|name| type_index.declares(name));
    if let (Some(value), false) = (overrides.get(&Vec::new()), is_of_project) {
        return Ok(value.clone());
    }
    let value = default_value(ty, &mut |name| {
        if !type_index.declares(name) {
            return Ok(None);
        }
        // The overrides are for the outer type, not for the `User` in `Option[User]`.
        let none = OverrideMap::new();
        let overrides = if outer == Some(name) {
            overrides
        } else {
            &none
        };
        if open.iter().any(|it| it == name) {
            bail!("cannot synthesize a value of `{name}`, because it contains itself");
        }
        open.push(name.to_string());
        let value = value_of_project_type(name, type_index, overrides, open);
        open.pop();
        value.map(Some)
    })?;
    value.ok_or_else(|| {
        let ty = render_type_expr(ty);
        anyhow!("cannot synthesize a value of the type `{ty}`")
    })
}

fn value_of_project_type(
    name: &str,
    type_index: &TypeIndex,
    overrides: &OverrideMap,
    open: &mut Vec<String>,
) -> anyhow::Result<String> {
    if let Some(target) = type_index.alias(name)? {
        return value_inside(target, type_index, overrides, open);
    }
    if let Some(strukt) = type_index.struct_shape(name)? {
        return render_struct_literal(strukt, type_index, overrides, open);
    }
    match type_index.enum_shape(name)? {
        Some(shape) => render_enum_literal(shape, type_index, open),
        None => bail!("cannot synthesize value for unknown type `{name}`"),
    }
}

fn render_struct_literal(
    strukt: &StructShape,
    type_index: &TypeIndex,
    overrides: &OverrideMap,
    open: &mut Vec<String>,
) -> anyhow::Result<String> {
    let mut merged = invariant_positive_overrides(strukt);
    for (path, value) in overrides {
        // `port > 1024` compares the one value of a refinement type.
        let path = if path.is_empty() {
            &["0".to_string()][..]
        } else {
            path
        };
        merged.insert(path.to_vec(), value.clone());
    }

    let mut values = Vec::new();
    for field in &strukt.fields {
        let nested = child_overrides(&merged, &field.name);
        values.push(value_inside(&field.ty, type_index, &nested, open)?);
    }
    let name = &strukt.name;
    Ok(match strukt.form {
        ast::StructShape::Unit => name.clone(),
        ast::StructShape::Named => {
            let fields = strukt.fields.iter().zip(values);
            let fields = fields.map(|(field, value)| format!("{}: {value}", field.name));
            format!("{name} {{ {} }}", fields.collect::<Vec<_>>().join(", "))
        }
        _ => format!("{name}({})", values.join(", ")),
    })
}

/// The first variant that has a value. `Node(Box[Tree])` of a `Tree` has none.
fn render_enum_literal(
    enm: &EnumShape,
    type_index: &TypeIndex,
    open: &mut Vec<String>,
) -> anyhow::Result<String> {
    let mut failure = anyhow!("enum `{}` has no variants", enm.name);
    for variant in &enm.variants {
        let Some(payload) = &variant.payload else {
            return Ok(format!("{}()", variant.name));
        };
        match value_inside(payload, type_index, &OverrideMap::new(), open) {
            Ok(value) => return Ok(format!("{}({value})", variant.name)),
            Err(error) => failure = error,
        }
    }
    Err(failure)
}

fn invariant_positive_overrides(strukt: &StructShape) -> OverrideMap {
    let Some(invariant) = &strukt.invariant else {
        return OverrideMap::new();
    };
    let mut boundaries = derive_boundary_cases(invariant);
    for boundary in &mut boundaries {
        // `self.age` and `age` name the same field, and `self` alone is the one value of a
        // newtype or of a refinement type.
        if boundary.path[0] == "self" {
            boundary.path.remove(0);
            if boundary.path.is_empty() {
                boundary.path.push("0".to_string());
            }
        }
    }
    positive_overrides(&boundaries)
}

fn child_overrides(overrides: &OverrideMap, root: &str) -> OverrideMap {
    let mut relative = OverrideMap::new();
    for (path, value) in overrides {
        if path.first().map(|segment| segment.as_str()) == Some(root) {
            relative.insert(path[1..].to_vec(), value.clone());
        }
    }
    relative
}

fn access_path(expr: &Expr) -> Option<Vec<String>> {
    match &expr.kind {
        ExprKind::Var(name) => Some(vec![name.clone()]),
        ExprKind::FieldAccess { base, field } => {
            let mut path = access_path(base)?;
            path.push(field.clone());
            Some(path)
        }
        _ => None,
    }
}

fn literal_value(expr: &Expr) -> Option<LiteralValue> {
    match &expr.kind {
        ExprKind::Int(value, ..) => i128::try_from(*value).ok().map(LiteralValue::Int),
        ExprKind::Float(value, ..) => Some(LiteralValue::Float(*value)),
        ExprKind::Bool(value) => Some(LiteralValue::Bool(*value)),
        ExprKind::Char(value) => Some(LiteralValue::Char(*value)),
        ExprKind::String(value) => Some(LiteralValue::String(value.clone())),
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => match literal_value(expr)? {
            LiteralValue::Int(value) => Some(LiteralValue::Int(-value)),
            LiteralValue::Float(value) => Some(LiteralValue::Float(-value)),
            _ => None,
        },
        _ => None,
    }
}

fn flip_operator(op: BinOp) -> BinOp {
    match op {
        BinOp::Lt => BinOp::Gt,
        BinOp::Le => BinOp::Ge,
        BinOp::Gt => BinOp::Lt,
        BinOp::Ge => BinOp::Le,
        other => other,
    }
}

fn operator_name(op: BinOp) -> &'static str {
    match op {
        BinOp::Eq => "eq",
        BinOp::Ne => "ne",
        BinOp::Lt => "lt",
        BinOp::Le => "le",
        BinOp::Gt => "gt",
        BinOp::Ge => "ge",
        BinOp::And => "and",
        BinOp::Or => "or",
        BinOp::Add => "add",
        BinOp::Sub => "sub",
        BinOp::Mul => "mul",
        BinOp::Div => "div",
        BinOp::Mod => "mod",
        BinOp::BitAnd => "bitand",
        BinOp::BitOr => "bitor",
        BinOp::BitXor => "bitxor",
        BinOp::Shl => "shl",
        BinOp::Shr => "shr",
        BinOp::Ushr => "ushr",
    }
}

fn expr_mentions_params(expr: &Expr, params: &BTreeSet<String>) -> bool {
    let mut mentioned = false;
    visit_expr(expr, &mut |node| {
        if let ExprKind::Var(name) = &node.kind {
            if params.contains(name) {
                mentioned = true;
            }
        }
    });
    mentioned
}

fn visit_expr(expr: &Expr, visit: &mut dyn FnMut(&Expr)) {
    visit(expr);
    match &expr.kind {
        ExprKind::Call { callee, args, .. } => {
            visit_expr(callee, visit);
            for arg in args {
                visit_expr(arg, visit);
            }
        }
        ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                visit_expr(arg, visit);
            }
        }
        ExprKind::Closure { body, .. } => visit_block(body, visit),
        ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            visit_expr(cond, visit);
            visit_block(then_block, visit);
            visit_block(else_block, visit);
        }
        ExprKind::While { cond, body, .. } => {
            visit_expr(cond, visit);
            visit_block(body, visit);
        }
        ExprKind::Loop { body, .. }
        | ExprKind::UnsafeBlock { block: body }
        | ExprKind::Block { block: body } => visit_block(body, visit),
        ExprKind::Break { expr, .. } | ExprKind::Return { expr } => {
            if let Some(expr) = expr.as_deref() {
                visit_expr(expr, visit);
            }
        }
        ExprKind::Match { expr, arms } => {
            visit_expr(expr, visit);
            for arm in arms {
                if let Some(guard) = arm.guard.as_ref() {
                    visit_expr(guard, visit);
                }
                visit_expr(&arm.body, visit);
            }
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            visit_expr(lhs, visit);
            visit_expr(rhs, visit);
        }
        ExprKind::Unary { expr, .. }
        | ExprKind::Borrow { expr, .. }
        | ExprKind::Await { expr }
        | ExprKind::Try { expr } => visit_expr(expr, visit),
        ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                visit_expr(value, visit);
            }
        }
        ExprKind::FieldAccess { base, .. } => visit_expr(base, visit),
        ExprKind::Int(..)
        | ExprKind::Float(..)
        | ExprKind::Bool(_)
        | ExprKind::Char(_)
        | ExprKind::String(_)
        | ExprKind::Unit
        | ExprKind::Var(_)
        | ExprKind::Continue { .. } => {}
    }
}

fn visit_block(block: &ast::Block, visit: &mut dyn FnMut(&Expr)) {
    for stmt in &block.stmts {
        match stmt {
            ast::Stmt::Let { expr, .. } | ast::Stmt::Expr { expr, .. } => {
                visit_expr(expr, visit);
            }
            ast::Stmt::Assign { path, expr, .. } => {
                for index in ast::place_index_exprs(path) {
                    visit_expr(index, visit);
                }
                visit_expr(expr, visit);
            }
            ast::Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    visit_expr(expr, visit);
                }
            }
            ast::Stmt::Assert { expr, .. } => visit_expr(expr, visit),
        }
    }
    if let Some(tail) = block.tail.as_deref() {
        visit_expr(tail, visit);
    }
}

fn render_expr(expr: &Expr) -> anyhow::Result<String> {
    if let Some(value) = ast::old_value(expr) {
        return Ok(format!("old({})", render_expr(value)?));
    }
    match &expr.kind {
        ExprKind::Int(value, ..) => Ok(value.to_string()),
        ExprKind::Float(value, ..) => Ok(trim_float(*value)),
        ExprKind::Bool(value) => Ok(value.to_string()),
        ExprKind::Char(value) => Ok(render_char(*value)),
        ExprKind::String(value) => Ok(render_string_literal(value)),
        ExprKind::Unit => Ok("()".to_string()),
        ExprKind::Var(name) => Ok(name.clone()),
        ExprKind::Call {
            callee,
            args,
            arg_names,
            type_args,
            is_path: false,
        } if type_args.is_empty() => {
            let args = args.iter().enumerate().map(|(index, arg)| {
                let arg = render_expr(arg)?;
                Ok(match arg_names.get(index) {
                    Some(Some(name)) => format!("{name}: {arg}"),
                    _ => arg,
                })
            });
            let args = args.collect::<anyhow::Result<Vec<_>>>()?;
            Ok(format!("{}({})", render_operand(callee)?, args.join(", ")))
        }
        ExprKind::Binary { op, lhs, rhs } => Ok(format!(
            "{} {} {}",
            render_operand(lhs)?,
            render_bin_op(*op),
            render_operand(rhs)?
        )),
        ExprKind::Unary { op, expr } => {
            Ok(format!("{}{}", render_unary_op(*op), render_operand(expr)?))
        }
        ExprKind::FieldAccess { base, field } => {
            let deref = matches!(&base.kind, ExprKind::FieldAccess { field, .. }
                if ast::is_dereference(field));
            Ok(ast::render_field_access(
                &render_operand(base)?,
                deref,
                field,
            ))
        }
        ExprKind::StructInit { name, fields } if name == "Tuple" => {
            let parts = fields.iter().map(|(_, value, _)| render_expr(value));
            let parts = parts.collect::<anyhow::Result<Vec<_>>>()?;
            let comma = if parts.len() == 1 { "," } else { "" };
            Ok(format!("({}{comma})", parts.join(", ")))
        }
        ExprKind::StructInit { name, fields } => {
            let fields = fields
                .iter()
                .map(|(field, value, _)| Ok(format!("{field}: {}", render_expr(value)?)))
                .collect::<anyhow::Result<Vec<_>>>()?
                .join(", ");
            Ok(format!("{name} {{ {fields} }}"))
        }
        _ => bail!("unsupported expression form for synthesized body"),
    }
}

/// `expr` as a part of another expression. The formatter removes the parentheses that the
/// artifact does not need.
fn render_operand(expr: &Expr) -> anyhow::Result<String> {
    let text = render_expr(expr)?;
    Ok(match &expr.kind {
        ExprKind::Binary { .. } | ExprKind::Unary { .. } => format!("({text})"),
        _ => text,
    })
}

fn render_type_expr(ty: &TypeExpr) -> String {
    if let Some((owner, name)) = crate::ast::associated_type(ty) {
        return format!("{}::{name}", render_type_expr(owner));
    }
    match &ty.kind {
        TypeKind::Unit => "()".to_string(),
        TypeKind::Hole => "_".to_string(),
        TypeKind::DynTrait { trait_name } => format!("dyn {trait_name}"),
        TypeKind::WithEffects { result, .. } => render_type_expr(result),
        TypeKind::Named { name, args } if name == "Fn" => {
            crate::ast::function_type_text(args, render_type_expr)
        }
        TypeKind::Named { name, args } if name == "Tuple" => {
            let comma = if args.len() == 1 { "," } else { "" };
            let parts = args.iter().map(render_type_expr).collect::<Vec<_>>();
            format!("({}{comma})", parts.join(", "))
        }
        TypeKind::Named { name, args } => {
            if args.is_empty() {
                name.clone()
            } else {
                format!(
                    "{name}[{}]",
                    args.iter()
                        .map(render_type_expr)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
    }
}

fn render_bin_op(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Mod => "%",
        BinOp::BitAnd => "&",
        BinOp::BitOr => "|",
        BinOp::BitXor => "^",
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
        BinOp::Ushr => ">>>",
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        BinOp::And => "&&",
        BinOp::Or => "||",
    }
}

fn render_unary_op(op: UnaryOp) -> &'static str {
    match op {
        UnaryOp::Neg => "-",
        UnaryOp::Not => "!",
        UnaryOp::BitNot => "~",
    }
}

fn render_string_literal(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn render_char(value: char) -> String {
    let escaped = match value {
        '\'' => "\\'".to_string(),
        '\\' => "\\\\".to_string(),
        '\n' => "\\n".to_string(),
        '\r' => "\\r".to_string(),
        '\t' => "\\t".to_string(),
        other => other.to_string(),
    };
    format!("'{escaped}'")
}

fn trim_float(value: f64) -> String {
    let mut rendered = format!("{value}");
    if !rendered.contains('.') {
        rendered.push_str(".0");
    }
    rendered
}

fn next_char(value: char) -> char {
    char::from_u32(value as u32 + 1).unwrap_or('z')
}

fn sanitize_identifier(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "synth".to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use crate::attr_test_runner::run_attribute_tests;
    use crate::formatter::format_program;
    use crate::ir_builder;
    use crate::parser;

    use super::{
        find_matching_brace, find_spec_body_start, format_text, strip_line_comment,
        synthesize_from_spec,
    };

    #[test]
    fn a_bracket_in_a_literal_or_in_a_comment_ends_no_spec() {
        let spec = r#"spec fn f(c: Char /* { */) -> Bool { // }
            requires c != '"' && f"{pad("}")}" != "}"
        } fn"#;
        let open = find_spec_body_start(spec, "spec fn f".len()).expect("start");
        assert!(spec[open..].starts_with("{ // }"), "{open}");
        let close = find_matching_brace(spec, open).expect("end");
        assert_eq!(&spec[close..], "} fn");
        assert!(find_matching_brace(&spec[..close], open).is_err());
        assert_eq!(strip_line_comment(r#"a != "//" // b"#), r#"a != "//" "#);
    }

    fn write_spec_project(root: &std::path::Path, spec_body: &str) {
        fs::create_dir_all(root.join("src")).expect("mkdir src");
        fs::create_dir_all(root.join("specs")).expect("mkdir specs");
        fs::write(
            root.join("liyana.toml"),
            "[package]\nname = \"spec_first\"\nmain = \"src/main.liy\"\n",
        )
        .expect("write liyana.toml");
        fs::write(
            root.join("src/main.liy"),
            concat!(
                "module demo.spec_first;\n",
                "struct User {\n",
                "    age: Int,\n",
                "    name: String,\n",
                "} invariant age >= 0\n",
                "\n",
                "enum ValidationError {\n",
                "    Internal,\n",
                "    EmptyName,\n",
                "}\n",
                "\n",
                "fn main() -> Int {\n",
                "    0\n",
                "}\n",
            ),
        )
        .expect("write main.liy");
        fs::write(root.join("specs/validate_user.liy"), spec_body).expect("write spec");
    }

    fn format_stable(source: &str) -> String {
        let (program, diagnostics) = parser::parse(source, "<synthesize-test>");
        assert!(
            !diagnostics.iter().any(|diag| diag.is_error()),
            "parse diagnostics: {diagnostics:#?}"
        );
        let program = program.expect("parsed program");
        let ir = ir_builder::build(&program);
        format_program(&ir)
    }

    #[test]
    fn synthesize_generates_runnable_attribute_fixture() {
        let project = tempdir().expect("tempdir");
        write_spec_project(
            project.path(),
            concat!(
                "spec fn validate_user(user: User) -> Result[Bool, ValidationError] {\n",
                "    requires user.age >= 0\n",
                "    ensures result == Ok(false)\n",
                "    effects { io }\n",
                "}\n",
            ),
        );

        let response = synthesize_from_spec(project.path(), "validate_user", None)
            .expect("synthesize response");
        assert_eq!(response.phase, "synthesize");
        assert_eq!(response.source_kind, "spec");
        assert_eq!(response.artifacts.len(), 2);
        let function = response
            .artifacts
            .iter()
            .find(|artifact| artifact.kind == "function")
            .expect("function artifact");
        assert!(function.content.contains("effects { io }"));
        assert!(function.content.contains("Ok(false)"));

        let fixture = response
            .artifacts
            .iter()
            .find(|artifact| artifact.kind == "attribute-test-fixture")
            .expect("fixture artifact");
        assert!(fixture.content.contains("#[should_panic]"));

        fs::write(project.path().join("generated_tests.liy"), &fixture.content)
            .expect("write generated fixture");
        let report =
            run_attribute_tests(project.path(), Some("validate_user"), 0).expect("run tests");
        assert_eq!(report.total, 2);
        assert_eq!(report.failed, 0, "{report:#?}");
    }

    #[test]
    fn synthesize_leaves_the_capabilities_to_the_spec() {
        for clauses in [
            "effects { io, panic }",
            "effects { diverge, panic }",
            "effects { app.store.db, io } capabilities { app.store.db }",
        ] {
            let project = tempdir().expect("tempdir");
            write_spec_project(
                project.path(),
                &format!(
                    "spec fn validate_user(user: User) -> Bool {{\n    ensures result == true\n    {}\n}}\n",
                    clauses.replace(" capabilities", "\n    capabilities")
                ),
            );
            let response = synthesize_from_spec(project.path(), "validate_user", None)
                .expect("synthesize response");
            let function = (response.artifacts.iter())
                .find(|artifact| artifact.kind == "function")
                .expect("function artifact");
            // Clauses that do not fit on the line of the head have their own lines.
            let words = function.content.split_whitespace().collect::<Vec<_>>();
            assert!(words.join(" ").contains(clauses));
            let has_clause = function.content.contains("capabilities");
            assert_eq!(has_clause, clauses.contains("capabilities"));
            assert!(!response.notes.iter().any(|it| it.contains("capabilit")));

            let fixture = (response.artifacts.iter())
                .find(|artifact| artifact.kind == "attribute-test-fixture")
                .expect("fixture artifact");
            fs::write(project.path().join("generated_tests.liy"), &fixture.content)
                .expect("write generated fixture");
            let report =
                run_attribute_tests(project.path(), Some("validate_user"), 0).expect("run tests");
            assert!(report.total > 0);
            assert_eq!(report.failed, 0, "{report:#?}");
        }
    }

    #[test]
    fn synthesize_uses_result_only_ensures_when_requires_are_absent() {
        let project = tempdir().expect("tempdir");
        write_spec_project(
            project.path(),
            concat!(
                "spec fn validate_user(user: User) -> Bool {\n",
                "    ensures result == true\n",
                "}\n",
            ),
        );

        let response = synthesize_from_spec(project.path(), "validate_user", None)
            .expect("synthesize response");
        let function = response
            .artifacts
            .iter()
            .find(|artifact| artifact.kind == "function")
            .expect("function artifact");
        assert!(function.content.contains("\n    true\n}"));
        assert!(response
            .artifacts
            .iter()
            .find(|artifact| artifact.kind == "attribute-test-fixture")
            .expect("fixture artifact")
            .content
            .contains("assert(!(result == true));"));
        assert!(format_text(&response).contains("synthesize: spec validate_user"));
    }

    #[test]
    fn synthesize_ignores_generated_testgen_dependency_shapes() {
        let project = tempdir().expect("tempdir");
        write_spec_project(
            project.path(),
            concat!(
                "spec fn validate_user(user: User) -> Result[Bool, ValidationError] {\n",
                "    ensures result == Ok(false)\n",
                "}\n",
            ),
        );
        let generated = project.path().join("tests/generated");
        fs::create_dir_all(&generated).expect("mkdir generated tests");
        fs::write(
            generated.join("boundary_validate_user.liy"),
            concat!(
                "module generated.testgen.boundary.validate_user;\n\n",
                "enum ValidationError {\n",
                "    Internal,\n",
                "}\n\n",
                "#[test]\n",
                "fn test_validate_user_generated() -> () {\n",
                "    assert(true);\n",
                "}\n",
            ),
        )
        .expect("write generated testgen fixture");

        let response = synthesize_from_spec(project.path(), "validate_user", None)
            .expect("synthesize response");
        assert_eq!(response.phase, "synthesize");
        assert_eq!(response.artifacts.len(), 2);
    }

    #[test]
    fn synthesize_maps_parse_and_type_failures_back_to_spec_source() {
        let project = tempdir().expect("tempdir");
        write_spec_project(
            project.path(),
            concat!(
                "spec fn validate_user(user: User) -> Bool {\n",
                "    requires user.age >\n",
                "}\n",
            ),
        );

        let parse_error = synthesize_from_spec(project.path(), "validate_user", None)
            .expect_err("expected parse error");
        let parse_message = parse_error.to_string();
        assert!(parse_message.contains("failed to parse synthesized runtime function from spec"));
        assert!(parse_message.contains("specs/validate_user.liy:2:24"));
        assert!(parse_message.contains("remediation: insert an expression"));

        write_spec_project(
            project.path(),
            concat!(
                "spec fn validate_user(user: MissingUser) -> Bool {\n",
                "    ensures result == true\n",
                "}\n",
            ),
        );

        let type_error = synthesize_from_spec(project.path(), "validate_user", None)
            .expect_err("expected type error");
        let type_message = type_error.to_string();
        assert!(type_message.contains("invalid spec type"));
        assert!(type_message.contains("unknown type `MissingUser` in parameter `user`"));
        assert!(type_message.contains("specs/validate_user.liy:1:29"));
        assert!(type_message.contains("remediation:"));
    }

    #[test]
    fn synthesized_artifacts_are_formatter_stable() {
        let project = tempdir().expect("tempdir");
        write_spec_project(
            project.path(),
            concat!(
                "spec fn validate_user(user: User) -> Result[Bool, ValidationError] {\n",
                "    requires user.age >= 0\n",
                "    ensures result == Ok(false)\n",
                "    effects { io }\n",
                "}\n",
            ),
        );

        let response = synthesize_from_spec(project.path(), "validate_user", None)
            .expect("synthesize response");
        let function = response
            .artifacts
            .iter()
            .find(|artifact| artifact.kind == "function")
            .expect("function artifact");
        let fixture = response
            .artifacts
            .iter()
            .find(|artifact| artifact.kind == "attribute-test-fixture")
            .expect("fixture artifact");

        let wrapped_function = format!(
            "module synth.format;\n\nstruct User {{\n    age: Int,\n    name: String,\n}} invariant age >= 0\n\nenum ValidationError {{\n    Internal,\n    EmptyName,\n}}\n\n{}\n",
            function.content
        );
        let formatted_once = format_stable(&wrapped_function);
        assert_eq!(format_stable(&formatted_once), formatted_once);
        assert!(fixture.content.contains("#[test]"));
    }
}
