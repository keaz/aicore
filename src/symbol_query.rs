use std::fs;
use std::path::{Path, PathBuf};
use std::{error::Error, fmt};

use serde::Serialize;

use crate::ast;
use crate::cost;
use crate::cost::evidence::{Basis, Detail, Evidence, EvidenceIndex};
use crate::cost::report::Declaration;
use crate::machine_paths;
use crate::ownership::ParameterMode;
use crate::package_loader::ON_DISK;
use crate::package_workflow::collect_project_sources;
use crate::parameter_modes::{has_only_plain_parameters, ModeIndex};
use crate::parser;
use crate::project_root::find_project_root;
use crate::span::Span;
use crate::spec_files::is_spec_file;
use crate::unstable;

const SCHEMA_VERSION: &str = "1.0";
/// The version of a query for the costs of the functions.
const OWNERSHIP_SCHEMA_VERSION: &str = "1.2";
const QUERY_MAX_LIMIT: usize = 500;
const QUERY_ERROR_UNSUPPORTED_FILTER_COMBINATION: &str = "unsupported_filter_combination";
const QUERY_ERROR_LIMIT_OUT_OF_RANGE: &str = "limit_out_of_range";
const QUERY_ERROR_INDEX_FAILED: &str = "symbol_index_failed";
const QUERY_ERROR_INDEX_PARTIAL: &str = "symbol_index_partial";
const INDEX_WARNING_CODE_IO_READ_FAILED: &str = "io_read_failed";

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    Function,
    Struct,
    Enum,
    Variant,
    Trait,
    Impl,
    Effect,
    /// `type Bytes = Vec[UInt8];`, another name for a type. A type with a condition of
    /// its own is a `Struct`.
    Type,
    Const,
    Module,
}

impl SymbolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SymbolKind::Function => "function",
            SymbolKind::Struct => "struct",
            SymbolKind::Enum => "enum",
            SymbolKind::Variant => "variant",
            SymbolKind::Trait => "trait",
            SymbolKind::Impl => "impl",
            SymbolKind::Effect => "effect",
            SymbolKind::Type => "type",
            SymbolKind::Const => "const",
            SymbolKind::Module => "module",
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct SymbolContracts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requires: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ensures: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invariant: Option<String>,
}

impl SymbolContracts {
    pub fn has_any(&self) -> bool {
        self.requires.is_some() || self.ensures.is_some() || self.invariant.is_some()
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SymbolLocation {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub span_start: usize,
    pub span_end: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SymbolRecord {
    pub name: String,
    pub kind: SymbolKind,
    pub signature: String,
    pub module: Option<String>,
    pub location: SymbolLocation,
    pub effects: Vec<String>,
    #[serde(default)]
    pub contracts: SymbolContracts,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub capabilities: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub generics: Vec<String>,
    #[serde(skip)]
    pub requires: Option<String>,
    #[serde(skip)]
    pub ensures: Option<String>,
    #[serde(skip)]
    pub invariant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    /// The type of a method or a variant, or the trait of a method: `Acc` for `Acc::near`.
    #[serde(skip)]
    pub owner: Option<String>,
    /// For a function: what it does with each parameter that is not plain.
    /// `None` when that is not known, see [`fill_parameter_modes`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Vec<ParameterMode>>,
    /// What a call of the function costs, when the query asks for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ownership: Option<Evidence>,
}

/// Whether `name` is the head of an `impl` block, such as `impl Show[Point]`.
pub(crate) fn is_impl_head(name: &str) -> bool {
    let rest = name.trim_start().strip_prefix("impl");
    rest.is_some_and(|rest| rest.starts_with(|c: char| c.is_whitespace() || c == '['))
}

/// Whether two heads of `impl` blocks differ only in their spaces.
pub(crate) fn is_same_head(left: &str, right: &str) -> bool {
    let words = |text: &str| -> String { text.split_whitespace().collect() };
    words(left) == words(right)
}

/// `Show` for `Show` and for `impl[T] Show[Stack[T]]`.
fn trait_or_type_of(head: &str) -> &str {
    let mut rest = head.trim();
    if is_impl_head(rest) {
        rest = rest["impl".len()..].trim_start();
        if rest.starts_with('[') {
            let mut depth = 0usize;
            let end = rest.char_indices().find_map(|(at, c)| {
                match c {
                    '[' => depth += 1,
                    ']' => depth -= 1,
                    _ => {}
                }
                (depth == 0).then_some(at + 1)
            });
            rest = rest[end.unwrap_or(rest.len())..].trim_start();
        }
    }
    rest.split(|c: char| c == '[' || c.is_whitespace())
        .next()
        .unwrap_or_default()
}

impl SymbolRecord {
    /// The name as a program writes it: `near`, or `Acc::near`.
    pub(crate) fn full_name(&self) -> String {
        match &self.owner {
            Some(owner) => format!("{owner}::{}", self.name),
            None => self.name.clone(),
        }
    }

    /// Whether an operation of a patch that takes one of `kinds` can mean this symbol with
    /// `name`: `near`, `Acc::near`, the head `impl Show[Acc]`, or `impl Show[Acc]::near`.
    pub(crate) fn is_named(&self, kinds: &[SymbolKind], name: &str) -> bool {
        let name = name.trim();
        let is_of_kind = kinds.contains(&self.kind);
        let Some((owner, member)) = name.rsplit_once("::") else {
            if is_impl_head(name) {
                return is_of_kind && self.kind == SymbolKind::Impl && {
                    let head = self.signature.split('{').next().unwrap_or_default();
                    is_same_head(name, head)
                };
            }
            // Only an operation for functions finds a method by its name alone.
            let is_item = self.container.is_none() || kinds == [SymbolKind::Function];
            return is_of_kind && is_item && self.kind != SymbolKind::Impl && self.name == name;
        };
        let is_owner = |container: &String| {
            let head = container.split('{').next().unwrap_or_default();
            match is_impl_head(owner) {
                true => is_same_head(owner, head),
                false => trait_or_type_of(head) == owner.trim(),
            }
        };
        let is_member = self.container.as_ref().is_some_and(is_owner)
            || self.container.is_some() && self.owner.as_deref() == Some(owner.trim());
        is_of_kind && is_member && self.name == member.trim()
    }

    /// Whether the symbol is a member of the `impl` block or the trait `block`.
    pub(crate) fn is_in(&self, block: &SymbolRecord) -> bool {
        let head = match block.kind {
            SymbolKind::Impl => &block.signature,
            SymbolKind::Trait => &block.name,
            _ => return false,
        };
        self.location.file == block.location.file && self.container.as_ref() == Some(head)
    }

    /// The place of a function in the ownership report.
    pub(crate) fn declaration(&self) -> Declaration {
        let name = self.name.rsplit("::").next().unwrap_or(&self.name);
        let SymbolLocation {
            file, span_start, ..
        } = &self.location;
        (file.clone(), *span_start, name.to_string())
    }

    /// Whether somebody who writes `name` can mean the symbol. The type can be left out.
    pub(crate) fn has_name(&self, name: &str) -> bool {
        self.name == name || self.full_name() == name
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct QueryFilters {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<SymbolKind>,
    #[serde(rename = "name", skip_serializing_if = "Option::is_none")]
    pub name_pattern: Option<String>,
    #[serde(rename = "module", skip_serializing_if = "Option::is_none")]
    pub module_pattern: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub effects: Vec<String>,
    #[serde(default)]
    pub has_contract: bool,
    #[serde(default)]
    pub has_invariant: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generic_over: Option<String>,
    #[serde(default)]
    pub has_requires: bool,
    #[serde(default)]
    pub has_ensures: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct QueryReport {
    pub total_symbols: usize,
    pub matched_symbols: usize,
    pub filters: QueryFilters,
    pub symbols: Vec<SymbolRecord>,
    pub files_scanned: usize,
    pub files_indexed: usize,
    pub files_skipped: usize,
    pub skipped_files: Vec<SymbolIndexWarning>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct QueryResponse {
    pub schema_version: &'static str,
    pub command: &'static str,
    pub ok: bool,
    pub project_root: String,
    pub total_symbols: usize,
    pub matched_symbols: usize,
    pub filters: QueryFilters,
    pub symbols: Vec<SymbolRecord>,
    pub files_scanned: usize,
    pub files_indexed: usize,
    pub files_skipped: usize,
    pub skipped_files: Vec<SymbolIndexWarning>,
    /// What the `ownership` of the symbols is for. Only from version 1.2 on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ownership: Option<Basis>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<QueryError>,
}

/// What a query does besides finding symbols.
#[derive(Debug, Clone, Copy, Default)]
pub struct QueryOptions {
    /// A file with errors is an error of the query.
    pub strict_index: bool,
    /// The functions have what a call of them costs. The answer has version 1.2 then.
    pub ownership: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SymbolsResponse {
    pub schema_version: &'static str,
    pub command: &'static str,
    pub ok: bool,
    pub project_root: String,
    pub symbol_count: usize,
    pub symbols: Vec<SymbolRecord>,
    pub files_scanned: usize,
    pub files_indexed: usize,
    pub files_skipped: usize,
    pub skipped_files: Vec<SymbolIndexWarning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<QueryError>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SymbolIndexWarning {
    pub file: String,
    pub error_count: usize,
    pub code_count: usize,
    pub codes: Vec<String>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SymbolIndexReport {
    symbols: Vec<SymbolRecord>,
    files_scanned: usize,
    files_indexed: usize,
    files_skipped: usize,
    skipped_files: Vec<SymbolIndexWarning>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct QueryError {
    pub code: &'static str,
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
}

impl QueryError {
    pub fn is_usage_error(&self) -> bool {
        matches!(
            self.code,
            QUERY_ERROR_UNSUPPORTED_FILTER_COMBINATION | QUERY_ERROR_LIMIT_OUT_OF_RANGE
        )
    }
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)?;
        if !self.details.is_empty() {
            write!(f, ": {}", self.details.join("; "))?;
        }
        Ok(())
    }
}

impl Error for QueryError {}

/// Adds the parameter modes to the functions in `symbols`. They come from the
/// program that `entry_path` names and, for functions outside of it, from
/// compiling their files, see [`ModeIndex::complete`]. A function in a file
/// with errors stays without.
pub fn fill_parameter_modes(entry_path: &Path, symbols: &mut [SymbolRecord]) {
    let mut index = ModeIndex::default();
    if symbols.iter().any(needs_parameter_modes) {
        // A folder without a project is no program: its files are compiled one
        // by one.
        index.add_program(&symbol_index_root(entry_path));
        let is_other = entry_path.is_file() && !index.has_program(entry_path);
        if is_other && lacks_modes(&index, symbols) {
            index.add_program(entry_path);
        }
        complete_parameter_modes(&mut index, symbols);
    }
}

/// Adds what a call of each function costs. The programs that this needs have the modes
/// too.
fn fill_ownership_and_modes(entry_path: &Path, symbols: &mut [SymbolRecord]) {
    let is_function = |symbol: &&SymbolRecord| symbol.kind == SymbolKind::Function;
    let functions = symbols.iter().filter(is_function);
    let functions: Vec<Declaration> = functions.map(SymbolRecord::declaration).collect();
    let mut modes = ModeIndex::default();
    if !functions.is_empty() {
        let mut evidence = EvidenceIndex::new(functions, Detail::Short, &ON_DISK);
        evidence.add_program(&symbol_index_root(entry_path), &mut modes);
        // A function keeps its first answer, so another program matters only without one.
        let is_other = entry_path.is_file() && !modes.has_program(entry_path);
        if is_other && (evidence.is_open() || lacks_modes(&modes, symbols)) {
            evidence.add_program(entry_path, &mut modes);
        }
        evidence.complete(&mut modes);
        for symbol in symbols.iter_mut() {
            if symbol.kind == SymbolKind::Function {
                symbol.ownership = Some(evidence.take(&symbol.declaration()));
            }
        }
    }
    complete_parameter_modes(&mut modes, symbols);
}

/// Like [`fill_parameter_modes`], with the programs that `index` has.
pub fn complete_parameter_modes(index: &mut ModeIndex, symbols: &mut [SymbolRecord]) {
    index.complete(
        symbols
            .iter()
            .filter(|symbol| needs_parameter_modes(symbol))
            .map(place),
    );
    for symbol in symbols {
        if needs_parameter_modes(symbol) {
            let (file, start, name) = place(symbol);
            symbol.parameters = index.get(file, start, name).cloned();
        }
    }
}

fn place(symbol: &SymbolRecord) -> (&str, usize, &str) {
    let location = &symbol.location;
    (&location.file, location.span_start, &symbol.name)
}

/// Whether `index` has no answer for one of the functions.
fn lacks_modes(index: &ModeIndex, symbols: &[SymbolRecord]) -> bool {
    let mut functions = symbols.iter().filter(|it| needs_parameter_modes(it));
    functions.any(|function| {
        let (file, start, name) = place(function);
        index.get(file, start, name).is_none()
    })
}

fn needs_parameter_modes(symbol: &SymbolRecord) -> bool {
    symbol.kind == SymbolKind::Function && symbol.parameters.is_none()
}

pub fn list_symbols(entry_path: &Path) -> anyhow::Result<Vec<SymbolRecord>> {
    Ok(index_symbols(entry_path)?.symbols)
}

/// The symbols, and the files that the list has no symbols of.
pub(crate) fn list_symbols_and_skipped(
    entry_path: &Path,
) -> anyhow::Result<(Vec<SymbolRecord>, Vec<SymbolIndexWarning>)> {
    let index = index_symbols(entry_path)?;
    Ok((index.symbols, index.skipped_files))
}

fn index_symbols(entry_path: &Path) -> anyhow::Result<SymbolIndexReport> {
    let root = symbol_index_root(entry_path);
    let mut files = Vec::new();
    collect_project_sources(&root, &mut files)?;
    files.sort();

    let mut symbols = Vec::new();
    let mut files_scanned = 0usize;
    let mut files_indexed = 0usize;
    let mut skipped_files = Vec::new();
    for file in files {
        let source = fs::read_to_string(&file);
        if source.as_ref().is_ok_and(|text| is_spec_file(text)) {
            continue;
        }
        files_scanned += 1;
        let source = match source {
            Ok(value) => value,
            Err(err) => {
                skipped_files.push(io_read_warning(&file, &err));
                continue;
            }
        };

        let parse_label = machine_paths::canonical_machine_path(&file);
        let (program, diagnostics) = parser::parse(&source, &parse_label);
        if diagnostics.iter().any(|diag| diag.is_error()) {
            skipped_files.push(parse_error_warning(&file, &diagnostics));
            continue;
        }
        let Some(program) = program else {
            skipped_files.push(SymbolIndexWarning {
                file: machine_paths::canonical_machine_path(&file),
                error_count: 1,
                code_count: 0,
                codes: Vec::new(),
                summary: "parser produced no program".to_string(),
            });
            continue;
        };
        files_indexed += 1;

        let module_name = program.module.as_ref().map(|module| module.path.join("."));
        if is_generated_testgen_module(module_name.as_deref()) {
            continue;
        }

        if let Some(module_decl) = &program.module {
            let module_value = module_name
                .clone()
                .unwrap_or_else(|| module_decl.path.join("."));
            symbols.push(SymbolRecord {
                name: module_value.clone(),
                kind: SymbolKind::Module,
                signature: format!("module {module_value}"),
                module: Some(module_value),
                location: location_for_span(&file, &source, module_decl.span),
                effects: Vec::new(),
                contracts: SymbolContracts::default(),
                capabilities: Vec::new(),
                generics: Vec::new(),
                requires: None,
                ensures: None,
                invariant: None,
                container: None,
                owner: None,
                parameters: None,
                ownership: None,
            });
        }

        for item in program.items {
            match item {
                ast::Item::Function(function) => {
                    symbols.push(function_symbol_record(
                        &file,
                        &source,
                        &module_name,
                        &function,
                        None,
                    ));
                }
                ast::Item::Struct(strukt) => {
                    symbols.push(struct_symbol_record(&file, &source, &module_name, &strukt));
                }
                ast::Item::Enum(enm) => {
                    symbols.push(enum_symbol_record(&file, &source, &module_name, &enm));
                    for variant in &enm.variants {
                        symbols.push(enum_variant_symbol_record(
                            &file,
                            &source,
                            &module_name,
                            &enm,
                            variant,
                        ));
                    }
                }
                ast::Item::Trait(trait_def) => {
                    symbols.push(trait_symbol_record(
                        &file,
                        &source,
                        &module_name,
                        &trait_def,
                    ));
                    for method in &trait_def.methods {
                        let container = Some(trait_def.name.clone());
                        symbols.push(SymbolRecord {
                            owner: container.clone(),
                            ..function_symbol_record(
                                &file,
                                &source,
                                &module_name,
                                method,
                                container,
                            )
                        });
                    }
                }
                ast::Item::Impl(impl_def) => {
                    let impl_signature = render_impl_signature(&impl_def);
                    symbols.push(SymbolRecord {
                        name: impl_symbol_name(&impl_def),
                        kind: SymbolKind::Impl,
                        signature: impl_signature.clone(),
                        module: module_name.clone(),
                        location: location_for_span(&file, &source, impl_def.span),
                        effects: Vec::new(),
                        contracts: SymbolContracts::default(),
                        capabilities: Vec::new(),
                        generics: impl_def
                            .generics
                            .iter()
                            .map(|param| param.name.clone())
                            .collect(),
                        requires: None,
                        ensures: None,
                        invariant: None,
                        container: None,
                        owner: None,
                        parameters: None,
                        ownership: None,
                    });
                    let owner = impl_def.target.as_ref().or(impl_def.trait_args.first());
                    let owner = owner.map(render_type_expr);
                    // Without the type arguments, as in a call.
                    let owner = owner.map(|ty| ty.split('[').next().unwrap_or(&ty).to_string());
                    for method in &impl_def.methods {
                        symbols.push(SymbolRecord {
                            owner: owner.clone(),
                            ..function_symbol_record(
                                &file,
                                &source,
                                &module_name,
                                method,
                                Some(impl_signature.clone()),
                            )
                        });
                    }
                }
                ast::Item::Effect(effect) => symbols.push(SymbolRecord {
                    signature: format!("effect {};", effect.name),
                    name: effect.name,
                    kind: SymbolKind::Effect,
                    module: module_name.clone(),
                    location: location_for_span(&file, &source, effect.span),
                    effects: Vec::new(),
                    contracts: SymbolContracts::default(),
                    capabilities: Vec::new(),
                    generics: Vec::new(),
                    requires: None,
                    ensures: None,
                    invariant: None,
                    container: None,
                    owner: None,
                    parameters: None,
                    ownership: None,
                }),
            }
        }
    }

    symbols.sort_by(|lhs, rhs| {
        lhs.name
            .cmp(&rhs.name)
            .then(lhs.kind.as_str().cmp(rhs.kind.as_str()))
            .then(lhs.module.cmp(&rhs.module))
            .then(lhs.location.file.cmp(&rhs.location.file))
            .then(lhs.location.span_start.cmp(&rhs.location.span_start))
    });

    let files_skipped = skipped_files.len();
    Ok(SymbolIndexReport {
        symbols,
        files_scanned,
        files_indexed,
        files_skipped,
        skipped_files,
    })
}

fn io_read_warning(file: &Path, err: &std::io::Error) -> SymbolIndexWarning {
    SymbolIndexWarning {
        file: machine_paths::canonical_machine_path(file),
        error_count: 1,
        code_count: 1,
        codes: vec![INDEX_WARNING_CODE_IO_READ_FAILED.to_string()],
        summary: format!("failed to read source file: {err}"),
    }
}

fn parse_error_warning(
    file: &Path,
    diagnostics: &[crate::diagnostics::Diagnostic],
) -> SymbolIndexWarning {
    let mut code_counts = std::collections::BTreeMap::<String, usize>::new();
    let mut summaries = Vec::new();
    for diagnostic in diagnostics.iter().filter(|diag| diag.is_error()) {
        *code_counts.entry(diagnostic.code.clone()).or_insert(0) += 1;
        summaries.push(format!("{}: {}", diagnostic.code, diagnostic.message));
    }
    summaries.sort();
    summaries.dedup();
    let summary = summaries
        .into_iter()
        .take(3)
        .collect::<Vec<_>>()
        .join(" | ");
    SymbolIndexWarning {
        file: machine_paths::canonical_machine_path(file),
        error_count: code_counts.values().sum(),
        code_count: code_counts.len(),
        codes: code_counts.keys().cloned().collect(),
        summary,
    }
}

pub fn query_symbols(entry_path: &Path, filters: QueryFilters) -> Result<QueryReport, QueryError> {
    query_symbols_with_options(entry_path, filters, QueryOptions::default())
}

/// `strict_index` is for the caller, which has the files that were left out in the report.
pub fn query_symbols_with_options(
    entry_path: &Path,
    filters: QueryFilters,
    options: QueryOptions,
) -> Result<QueryReport, QueryError> {
    validate_query_filters(&filters)?;
    let index = index_symbols(entry_path).map_err(|err| QueryError {
        code: QUERY_ERROR_INDEX_FAILED,
        message: format!("query: failed to index project symbols ({err})"),
        details: Vec::new(),
    })?;
    let total_symbols = index.symbols.len();

    let mut matched = index
        .symbols
        .into_iter()
        .filter(|symbol| symbol_matches_filters(symbol, &filters))
        .collect::<Vec<_>>();

    if let Some(limit) = filters.limit {
        matched.truncate(limit);
    }
    match options.ownership {
        true => fill_ownership_and_modes(entry_path, &mut matched),
        false => fill_parameter_modes(entry_path, &mut matched),
    }

    Ok(QueryReport {
        total_symbols,
        matched_symbols: matched.len(),
        filters,
        symbols: matched,
        files_scanned: index.files_scanned,
        files_indexed: index.files_indexed,
        files_skipped: index.files_skipped,
        skipped_files: index.skipped_files,
    })
}

pub fn build_query_response(
    entry_path: &Path,
    filters: QueryFilters,
) -> anyhow::Result<QueryResponse> {
    build_query_response_with_options(entry_path, filters, QueryOptions::default())
}

pub fn build_query_response_with_options(
    entry_path: &Path,
    filters: QueryFilters,
    options: QueryOptions,
) -> anyhow::Result<QueryResponse> {
    let schema_version = match options.ownership {
        true => OWNERSHIP_SCHEMA_VERSION,
        false => SCHEMA_VERSION,
    };
    let ownership = options.ownership.then(Basis::default);
    let project_root = machine_paths::canonical_machine_path(&symbol_index_root(entry_path));
    let response = match query_symbols_with_options(entry_path, filters.clone(), options) {
        Ok(report) => {
            let strict_error = if options.strict_index {
                strict_index_error("query", report.files_skipped, &report.skipped_files)
            } else {
                None
            };
            QueryResponse {
                schema_version,
                command: "query",
                ok: strict_error.is_none(),
                project_root,
                total_symbols: report.total_symbols,
                matched_symbols: report.matched_symbols,
                filters: report.filters,
                symbols: report.symbols,
                files_scanned: report.files_scanned,
                files_indexed: report.files_indexed,
                files_skipped: report.files_skipped,
                skipped_files: report.skipped_files,
                ownership,
                error: strict_error,
            }
        }
        Err(error) => QueryResponse {
            schema_version,
            command: "query",
            ok: false,
            project_root,
            total_symbols: 0,
            matched_symbols: 0,
            filters,
            symbols: Vec::new(),
            files_scanned: 0,
            files_indexed: 0,
            files_skipped: 0,
            skipped_files: Vec::new(),
            ownership,
            error: Some(error),
        },
    };
    Ok(response)
}

pub fn build_symbols_response(entry_path: &Path) -> anyhow::Result<SymbolsResponse> {
    build_symbols_response_with_options(entry_path, false)
}

pub fn build_symbols_response_with_options(
    entry_path: &Path,
    strict_index: bool,
) -> anyhow::Result<SymbolsResponse> {
    let project_root = machine_paths::canonical_machine_path(&symbol_index_root(entry_path));
    let mut index = index_symbols(entry_path)?;
    fill_parameter_modes(entry_path, &mut index.symbols);
    let strict_error = if strict_index {
        strict_index_error("symbols", index.files_skipped, &index.skipped_files)
    } else {
        None
    };
    Ok(SymbolsResponse {
        schema_version: SCHEMA_VERSION,
        command: "symbols",
        ok: strict_error.is_none(),
        project_root,
        symbol_count: index.symbols.len(),
        symbols: index.symbols,
        files_scanned: index.files_scanned,
        files_indexed: index.files_indexed,
        files_skipped: index.files_skipped,
        skipped_files: index.skipped_files,
        error: strict_error,
    })
}

fn strict_index_error(
    command: &str,
    files_skipped: usize,
    skipped_files: &[SymbolIndexWarning],
) -> Option<QueryError> {
    if files_skipped == 0 {
        return None;
    }
    let mut details = skipped_files
        .iter()
        .map(|warning| format!("{}: {}", warning.file, warning.summary))
        .collect::<Vec<_>>();
    details.sort();
    Some(QueryError {
        code: QUERY_ERROR_INDEX_PARTIAL,
        message: format!(
            "{command}: strict index mode failed because {files_skipped} file(s) could not be indexed"
        ),
        details,
    })
}

fn function_symbol_record(
    file: &Path,
    source: &str,
    module: &Option<String>,
    function: &ast::Function,
    container: Option<String>,
) -> SymbolRecord {
    let mut effects = function.effects.clone();
    effects.sort();
    effects.dedup();

    let mut capabilities = function.capabilities.clone();
    capabilities.sort();
    capabilities.dedup();

    let requires = contract_snippet(source, &function.requires_clauses());
    let ensures = contract_snippet(source, &function.ensures_clauses());

    // The parser keeps an alias and a constant as a function.
    let alias = ast::decode_internal_type_alias(&function.name);
    let constant = ast::decode_internal_const(&function.name);
    let kind = if alias.is_some() {
        SymbolKind::Type
    } else if constant.is_some() || function.is_const {
        SymbolKind::Const
    } else {
        SymbolKind::Function
    };
    let name = alias.or(constant).unwrap_or(&function.name);

    SymbolRecord {
        name: name.to_string(),
        kind,
        signature: render_function_signature(function, requires.as_deref(), ensures.as_deref()),
        module: module.clone(),
        location: location_for_span(file, source, function.span),
        effects,
        contracts: SymbolContracts {
            requires: requires.clone(),
            ensures: ensures.clone(),
            invariant: None,
        },
        capabilities,
        generics: function
            .generics
            .iter()
            .map(|param| param.name.clone())
            .collect(),
        requires,
        ensures,
        invariant: None,
        container,
        owner: None,
        parameters: has_only_plain_parameters(function).then(Vec::new),
        ownership: None,
    }
}

fn struct_symbol_record(
    file: &Path,
    source: &str,
    module: &Option<String>,
    strukt: &ast::StructDef,
) -> SymbolRecord {
    let invariant = strukt
        .invariant
        .as_ref()
        .and_then(|expr| snippet_for_span(source, expr.span));

    SymbolRecord {
        name: strukt.name.clone(),
        kind: SymbolKind::Struct,
        signature: unstable::written_before_signature(&strukt.attrs)
            + &render_struct_signature(strukt, invariant.as_deref()),
        module: module.clone(),
        location: location_for_span(file, source, strukt.span),
        effects: Vec::new(),
        contracts: SymbolContracts {
            requires: None,
            ensures: None,
            invariant: invariant.clone(),
        },
        capabilities: Vec::new(),
        generics: strukt
            .generics
            .iter()
            .map(|param| param.name.clone())
            .collect(),
        requires: None,
        ensures: None,
        invariant,
        container: None,
        owner: None,
        parameters: None,
        ownership: None,
    }
}

fn enum_symbol_record(
    file: &Path,
    source: &str,
    module: &Option<String>,
    enm: &ast::EnumDef,
) -> SymbolRecord {
    SymbolRecord {
        name: enm.name.clone(),
        kind: SymbolKind::Enum,
        signature: unstable::written_before_signature(&enm.attrs) + &render_enum_signature(enm),
        module: module.clone(),
        location: location_for_span(file, source, enm.span),
        effects: Vec::new(),
        contracts: SymbolContracts::default(),
        capabilities: Vec::new(),
        generics: enm
            .generics
            .iter()
            .map(|param| param.name.clone())
            .collect(),
        requires: None,
        ensures: None,
        invariant: None,
        container: None,
        owner: None,
        parameters: None,
        ownership: None,
    }
}

fn enum_variant_symbol_record(
    file: &Path,
    source: &str,
    module: &Option<String>,
    enm: &ast::EnumDef,
    variant: &ast::VariantDef,
) -> SymbolRecord {
    SymbolRecord {
        name: variant.name.clone(),
        kind: SymbolKind::Variant,
        signature: render_enum_variant_signature(&enm.name, variant),
        module: module.clone(),
        location: location_for_span(file, source, variant.span),
        effects: Vec::new(),
        contracts: SymbolContracts::default(),
        capabilities: Vec::new(),
        generics: Vec::new(),
        requires: None,
        ensures: None,
        invariant: None,
        container: Some(enm.name.clone()),
        owner: Some(enm.name.clone()),
        parameters: None,
        ownership: None,
    }
}

fn trait_symbol_record(
    file: &Path,
    source: &str,
    module: &Option<String>,
    trait_def: &ast::TraitDef,
) -> SymbolRecord {
    SymbolRecord {
        name: trait_def.name.clone(),
        kind: SymbolKind::Trait,
        signature: unstable::written_before_signature(&trait_def.attrs)
            + &render_trait_signature(trait_def),
        module: module.clone(),
        location: location_for_span(file, source, trait_def.span),
        effects: Vec::new(),
        contracts: SymbolContracts::default(),
        capabilities: Vec::new(),
        generics: trait_def
            .generics
            .iter()
            .map(|param| param.name.clone())
            .collect(),
        requires: None,
        ensures: None,
        invariant: None,
        container: None,
        owner: None,
        parameters: None,
        ownership: None,
    }
}

fn symbol_matches_filters(symbol: &SymbolRecord, filters: &QueryFilters) -> bool {
    if let Some(kind) = filters.kind {
        if symbol.kind != kind {
            return false;
        }
    }

    if let Some(pattern) = &filters.name_pattern {
        if !name_matches_pattern(pattern, &symbol.name) {
            return false;
        }
    }

    if let Some(pattern) = &filters.module_pattern {
        let Some(module) = symbol.module.as_deref() else {
            return false;
        };
        if !name_matches_pattern(pattern, module) {
            return false;
        }
    }

    if !filters.effects.is_empty() {
        // `db` finds `storage.db` too.
        let is_named = |effect: &String| {
            symbol.effects.iter().any(|written| {
                let path = written.strip_suffix(effect.as_str());
                path.is_some_and(|path| path.is_empty() || path.ends_with('.'))
            })
        };
        if !filters.effects.iter().all(is_named) {
            return false;
        }
    }

    if filters.has_contract && !symbol.contracts.has_any() {
        return false;
    }

    if filters.has_invariant && symbol.invariant.is_none() {
        return false;
    }

    if let Some(generic_name) = &filters.generic_over {
        if !symbol.generics.iter().any(|param| param == generic_name) {
            return false;
        }
    }

    if filters.has_requires && symbol.requires.is_none() {
        return false;
    }

    if filters.has_ensures && symbol.ensures.is_none() {
        return false;
    }

    true
}

fn name_matches_pattern(pattern: &str, value: &str) -> bool {
    if pattern.contains('*') || pattern.contains('?') {
        wildcard_match(pattern.as_bytes(), value.as_bytes())
    } else {
        value == pattern
    }
}

pub fn validate_query_filters(filters: &QueryFilters) -> Result<(), QueryError> {
    if let Some(limit) = filters.limit {
        if limit > QUERY_MAX_LIMIT {
            return Err(QueryError {
                code: QUERY_ERROR_LIMIT_OUT_OF_RANGE,
                message: format!(
                    "query: --limit must be between 1 and {QUERY_MAX_LIMIT} for deterministic pagination"
                ),
                details: vec![format!("received limit {limit}")],
            });
        }
    }

    let mut details = Vec::new();
    if filters.has_contract
        && (filters.has_requires || filters.has_ensures || filters.has_invariant)
    {
        details.push(
            "--has-contract cannot be combined with --has-requires, --has-ensures, or --has-invariant"
                .to_string(),
        );
    }

    if let Some(kind) = filters.kind {
        if filters.has_invariant && kind != SymbolKind::Struct {
            details.push("--has-invariant is only supported with --kind struct".to_string());
        }

        if (filters.has_requires || filters.has_ensures) && kind != SymbolKind::Function {
            details.push(
                "--has-requires and --has-ensures are only supported with --kind function"
                    .to_string(),
            );
        }
    }

    if details.is_empty() {
        Ok(())
    } else {
        Err(QueryError {
            code: QUERY_ERROR_UNSUPPORTED_FILTER_COMBINATION,
            message: "query: unsupported filter combination".to_string(),
            details,
        })
    }
}

fn wildcard_match(pattern: &[u8], value: &[u8]) -> bool {
    let mut dp = vec![false; value.len() + 1];
    dp[0] = true;

    for token in pattern {
        if *token == b'*' {
            for idx in 1..=value.len() {
                dp[idx] = dp[idx] || dp[idx - 1];
            }
            continue;
        }

        for idx in (1..=value.len()).rev() {
            dp[idx] = dp[idx - 1] && (*token == b'?' || *token == value[idx - 1]);
        }
        dp[0] = false;
    }

    dp[value.len()]
}

fn location_for_span(file: &Path, source: &str, span: Span) -> SymbolLocation {
    let (line, column) = line_col_for_offset(source, span.start);
    SymbolLocation {
        file: machine_paths::canonical_machine_path(file),
        line,
        column,
        span_start: span.start,
        span_end: span.end,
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

/// The source text of a contract's written clauses as one expression; see
/// `ast::join_contract_clause_texts`.
fn contract_snippet(source: &str, clauses: &[&ast::Expr]) -> Option<String> {
    let texts = clauses
        .iter()
        .map(|clause| snippet_for_span(source, clause.span))
        .collect::<Option<Vec<_>>>()?;
    ast::join_contract_clause_texts(texts)
}

fn snippet_for_span(source: &str, span: Span) -> Option<String> {
    let end = span.end.min(source.len());
    let start = span.start.min(end);
    source
        .get(start..end)
        .map(str::trim)
        .filter(|snippet| !snippet.is_empty())
        .map(ToString::to_string)
}

fn render_function_signature(
    function: &ast::Function,
    requires: Option<&str>,
    ensures: Option<&str>,
) -> String {
    let mark = unstable::written_before_signature(&function.attrs);
    let ty = render_type_expr(&function.ret_type);
    if let Some(name) = ast::decode_internal_type_alias(&function.name) {
        let generics = render_generic_params(&function.generics);
        return format!("{mark}type {name}{generics} = {ty}");
    }
    let constant = ast::decode_internal_const(&function.name);
    if constant.is_some() || function.is_const {
        return format!("{mark}const {}: {ty}", constant.unwrap_or(&function.name));
    }
    let params = function
        .params
        .iter()
        .map(|param| {
            if param.mutable_receiver {
                "&mut self".to_string()
            } else {
                format!("{}: {}", param.name, render_type_expr(&param.ty))
            }
        })
        .collect::<Vec<_>>()
        .join(", ");

    let mut signature = format!(
        "{mark}{}fn {}{}({params}) -> {}",
        cost::contracts::written_before_signature(&function.attrs),
        function.name,
        ast::function_generics_text(
            &function.generics,
            &function.effect_variables,
            &render_type_expr
        ),
        ast::return_type_text(&function.ret_type, render_type_expr)
    );
    signature.push_str(&render_where_clause(&function.generics));

    if !function.effects.is_empty() {
        signature.push_str(" effects { ");
        signature.push_str(&function.effects.join(", "));
        signature.push_str(" }");
    }

    if !function.capabilities.is_empty() {
        signature.push_str(" capabilities { ");
        signature.push_str(&function.capabilities.join(", "));
        signature.push_str(" }");
    }

    if let Some(requires) = requires {
        signature.push_str(" requires ");
        signature.push_str(requires);
    }

    if let Some(ensures) = ensures {
        signature.push_str(" ensures ");
        signature.push_str(ensures);
    }

    signature
}

fn render_struct_signature(strukt: &ast::StructDef, invariant: Option<&str>) -> String {
    let fields = strukt
        .fields
        .iter()
        .map(|field| (field.name.clone(), render_type_expr(&field.ty)))
        .collect::<Vec<_>>();

    let mut signature = ast::struct_text(
        strukt.shape,
        &strukt.name,
        &render_generic_params(&strukt.generics),
        &render_where_clause(&strukt.generics),
        &fields,
    );

    if let Some(invariant) = invariant {
        let keyword = strukt.shape.condition_keyword();
        signature.push_str(&format!(" {keyword} {invariant}"));
    }

    signature
}

fn render_enum_signature(enm: &ast::EnumDef) -> String {
    let variants = enm
        .variants
        .iter()
        .map(|variant| {
            if let Some(payload) = &variant.payload {
                format!("{}({})", variant.name, render_type_expr(payload))
            } else {
                variant.name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");

    format!(
        "enum {}{}{} {{ {} }}",
        enm.name,
        render_generic_params(&enm.generics),
        render_where_clause(&enm.generics),
        variants
    )
}

fn render_enum_variant_signature(enum_name: &str, variant: &ast::VariantDef) -> String {
    if let Some(payload) = &variant.payload {
        format!(
            "{}::{}({})",
            enum_name,
            variant.name,
            render_type_expr(payload)
        )
    } else {
        format!("{}::{}", enum_name, variant.name)
    }
}

fn render_trait_signature(trait_def: &ast::TraitDef) -> String {
    let members = render_members(&trait_def.types, &trait_def.methods);
    let mut head = render_generic_params(&trait_def.generics);
    head += &ast::supertrait_clause(&trait_def.supertraits, render_type_expr);
    head += &render_where_clause(&trait_def.generics);

    if members.is_empty() {
        format!("trait {}{head};", trait_def.name)
    } else {
        format!("trait {}{head} {{ {members} }}", trait_def.name)
    }
}

fn impl_symbol_name(impl_def: &ast::ImplDef) -> String {
    if impl_def.is_inherent {
        impl_def
            .target
            .as_ref()
            .map(render_type_expr)
            .unwrap_or_else(|| impl_def.trait_name.clone())
    } else {
        impl_def.trait_name.clone()
    }
}

fn render_impl_signature(impl_def: &ast::ImplDef) -> String {
    let generics = render_generic_params(&impl_def.generics);
    let where_clause = render_where_clause(&impl_def.generics);
    let members = render_members(&impl_def.types, &impl_def.methods);

    if impl_def.is_inherent {
        let target = impl_def
            .target
            .as_ref()
            .map(render_type_expr)
            .unwrap_or_else(|| impl_def.trait_name.clone());
        if members.is_empty() {
            format!("impl{generics} {target}{where_clause} {{}}")
        } else {
            format!("impl{generics} {target}{where_clause} {{ {members} }}")
        }
    } else {
        let trait_args = if impl_def.trait_args.is_empty() {
            String::new()
        } else {
            format!(
                "[{}]",
                impl_def
                    .trait_args
                    .iter()
                    .map(render_type_expr)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let target = impl_def
            .target
            .as_ref()
            .map(render_type_expr)
            .map(|value| format!(" for {value}"))
            .unwrap_or_default();
        if members.is_empty() {
            format!(
                "impl{generics} {}{trait_args}{target}{where_clause};",
                impl_def.trait_name
            )
        } else {
            format!(
                "impl{generics} {}{trait_args}{target}{where_clause} {{ {members} }}",
                impl_def.trait_name
            )
        }
    }
}

/// The associated types, then the methods and constants.
fn render_members(
    types: &[ast::AssociatedType<ast::TypeExpr>],
    methods: &[ast::Function],
) -> String {
    let types = types
        .iter()
        .map(|it| ast::associated_type_text(it, &render_type_expr));
    let methods = methods
        .iter()
        .map(|method| format!("{};", render_function_signature(method, None, None)));
    types.chain(methods).collect::<Vec<_>>().join(" ")
}

fn render_where_clause(generics: &[ast::GenericParam]) -> String {
    let items = generics.iter().flat_map(|it| &it.items);
    ast::where_clause(items, &render_type_expr)
}

fn render_generic_params(generics: &[ast::GenericParam]) -> String {
    if generics.is_empty() {
        return String::new();
    }

    format!(
        "[{}]",
        generics
            .iter()
            .map(|it| ast::type_parameter_text(&it.name, &it.bounds, &it.items, &render_type_expr))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn render_type_expr(ty: &ast::TypeExpr) -> String {
    if let Some((owner, name)) = crate::ast::associated_type(ty) {
        return format!("{}::{name}", render_type_expr(owner));
    }
    match &ty.kind {
        ast::TypeKind::Unit => "Unit".to_string(),
        ast::TypeKind::DynTrait { trait_name } => format!("dyn {trait_name}"),
        ast::TypeKind::Named { name, args } if name == "Fn" => {
            ast::function_type_text(args, render_type_expr)
        }
        ast::TypeKind::Named { name, args } => {
            if args.is_empty() {
                name.clone()
            } else {
                format!(
                    "{}[{}]",
                    name,
                    args.iter()
                        .map(render_type_expr)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        ast::TypeKind::Hole => "_".to_string(),
        ast::TypeKind::WithEffects { result, .. } => render_type_expr(result),
    }
}

fn symbol_index_root(entry_path: &Path) -> PathBuf {
    let root = if entry_path.is_dir() {
        entry_path.to_path_buf()
    } else {
        find_project_root(entry_path)
    };
    machine_paths::canonical_machine_path_buf(&root)
}

fn is_generated_testgen_module(module: Option<&str>) -> bool {
    module.is_some_and(|name| name == "generated.testgen" || name.starts_with("generated.testgen."))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::{
        build_query_response_with_options, build_symbols_response_with_options, query_symbols,
        validate_query_filters, QueryFilters, QueryOptions, SymbolKind,
    };

    #[test]
    fn wildcard_query_filters_are_applied_deterministically() {
        let dir = tempdir().expect("tempdir");
        let src = dir.path().join("src");
        fs::create_dir_all(&src).expect("mkdir src");

        fs::write(
            src.join("main.liy"),
            r#"module demo.main;
struct User {
    age: Int,
} invariant age >= 0

fn validate_user(user: User) -> Bool effects { io } requires user.age >= 0 ensures result == true {
    true
}

fn helper() -> Int {
    0
}
"#,
        )
        .expect("write source");

        let report = query_symbols(
            dir.path(),
            QueryFilters {
                kind: Some(SymbolKind::Function),
                name_pattern: Some("validate*".to_string()),
                module_pattern: None,
                effects: vec!["io".to_string()],
                has_contract: false,
                has_invariant: false,
                generic_over: None,
                has_requires: true,
                has_ensures: true,
                limit: None,
            },
        )
        .expect("query symbols");

        assert_eq!(report.matched_symbols, 1);
        assert_eq!(report.symbols[0].name, "validate_user");
        assert_eq!(report.symbols[0].kind, SymbolKind::Function);
        let expected = crate::machine_paths::canonical_machine_path(&src.join("main.liy"));
        assert_eq!(report.symbols[0].location.file, expected);
    }

    #[test]
    fn generated_testgen_modules_do_not_shadow_source_symbols() {
        let dir = tempdir().expect("tempdir");
        let src = dir.path().join("src");
        let generated = dir.path().join("tests/generated");
        fs::create_dir_all(&src).expect("mkdir src");
        fs::create_dir_all(&generated).expect("mkdir generated tests");

        fs::write(
            src.join("main.liy"),
            r#"module demo.main;
fn validate_user(age: Int) -> Bool requires age >= 0 {
    true
}
"#,
        )
        .expect("write source");
        fs::write(
            generated.join("boundary_validate_user.liy"),
            r#"module generated.testgen.boundary.validate_user;
fn validate_user(age: Int) -> Bool requires age >= 0 {
    true
}

#[test]
fn test_validate_user_boundary_accepts_age_ge_0() -> () {
    assert(validate_user(0));
}
"#,
        )
        .expect("write generated testgen fixture");

        let report = query_symbols(
            dir.path(),
            QueryFilters {
                kind: Some(SymbolKind::Function),
                name_pattern: Some("validate*".to_string()),
                module_pattern: None,
                effects: Vec::new(),
                has_contract: true,
                has_invariant: false,
                generic_over: None,
                has_requires: false,
                has_ensures: false,
                limit: None,
            },
        )
        .expect("query symbols");

        assert_eq!(report.files_scanned, 2);
        assert_eq!(report.files_indexed, 2);
        assert_eq!(report.matched_symbols, 1);
        assert_eq!(report.symbols[0].module.as_deref(), Some("demo.main"));
        assert_eq!(report.symbols[0].name, "validate_user");
    }

    #[test]
    fn struct_invariant_filter_matches_only_structs_with_invariants() {
        let dir = tempdir().expect("tempdir");
        let src = dir.path().join("src");
        fs::create_dir_all(&src).expect("mkdir src");

        fs::write(
            src.join("main.liy"),
            r#"module demo.main;
struct User {
    age: Int,
} invariant age >= 0

struct Empty {
    value: Int,
}
"#,
        )
        .expect("write source");

        let report = query_symbols(
            dir.path(),
            QueryFilters {
                kind: Some(SymbolKind::Struct),
                name_pattern: None,
                module_pattern: None,
                effects: Vec::new(),
                has_contract: false,
                has_invariant: true,
                generic_over: None,
                has_requires: false,
                has_ensures: false,
                limit: None,
            },
        )
        .expect("query symbols");

        assert_eq!(report.matched_symbols, 1);
        assert_eq!(report.symbols[0].name, "User");
    }

    #[test]
    fn invalid_filter_combinations_are_rejected_stably() {
        let error = validate_query_filters(&QueryFilters {
            kind: Some(SymbolKind::Function),
            name_pattern: None,
            module_pattern: None,
            effects: Vec::new(),
            has_contract: false,
            has_invariant: true,
            generic_over: None,
            has_requires: false,
            has_ensures: false,
            limit: None,
        })
        .expect_err("expected invalid query filters");

        assert_eq!(error.code, "unsupported_filter_combination");
        assert!(error
            .details
            .iter()
            .any(|detail| detail == "--has-invariant is only supported with --kind struct"));
    }

    #[test]
    fn query_reports_partial_index_metadata_for_parse_failures() {
        let dir = tempdir().expect("tempdir");
        let src = dir.path().join("src");
        fs::create_dir_all(&src).expect("mkdir src");

        fs::write(
            src.join("main.liy"),
            r#"module demo.main;
fn main() -> Int { 0 }
"#,
        )
        .expect("write source");
        fs::write(
            src.join("broken.liy"),
            "module demo.broken;\nfn broken( -> Int { 0 }\n",
        )
        .expect("write broken source");

        let report = query_symbols(
            dir.path(),
            QueryFilters {
                kind: None,
                name_pattern: None,
                module_pattern: None,
                effects: Vec::new(),
                has_contract: false,
                has_invariant: false,
                generic_over: None,
                has_requires: false,
                has_ensures: false,
                limit: None,
            },
        )
        .expect("query symbols");

        assert_eq!(report.files_scanned, 2);
        assert_eq!(report.files_indexed, 1);
        assert_eq!(report.files_skipped, 1);
        assert_eq!(report.skipped_files.len(), 1);
        assert!(report.skipped_files[0].file.ends_with("broken.liy"));
        assert!(!report.skipped_files[0].summary.is_empty());
    }

    #[test]
    fn strict_index_mode_returns_stable_partial_index_error() {
        let dir = tempdir().expect("tempdir");
        let src = dir.path().join("src");
        fs::create_dir_all(&src).expect("mkdir src");

        fs::write(
            src.join("main.liy"),
            r#"module demo.main;
fn main() -> Int { 0 }
"#,
        )
        .expect("write source");
        fs::write(
            src.join("broken.liy"),
            "module demo.broken;\nfn broken( -> Int { 0 }\n",
        )
        .expect("write broken source");

        let query = build_query_response_with_options(
            dir.path(),
            QueryFilters {
                kind: None,
                name_pattern: None,
                module_pattern: None,
                effects: Vec::new(),
                has_contract: false,
                has_invariant: false,
                generic_over: None,
                has_requires: false,
                has_ensures: false,
                limit: None,
            },
            QueryOptions {
                strict_index: true,
                ownership: false,
            },
        )
        .expect("query response");
        assert!(!query.ok);
        assert_eq!(
            query.error.as_ref().expect("query strict error").code,
            "symbol_index_partial"
        );

        let symbols =
            build_symbols_response_with_options(dir.path(), true).expect("symbols response");
        assert!(!symbols.ok);
        assert_eq!(
            symbols.error.as_ref().expect("symbols strict error").code,
            "symbol_index_partial"
        );
    }
}
