use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use serde::Serialize;

use crate::ast;
use crate::cli_contract::CLI_JSON_PROTOCOL_DEFAULT_VERSION;
use crate::cost::evidence::{self, Basis, Detail, Evidence, EvidenceIndex, Status};
use crate::driver::{
    run_frontend_for_costs, run_frontend_with_options, FrontendOptions, FrontendOutput,
};
use crate::effect_docs::{effects_at, EffectDoc};
use crate::effects::KNOWN_EFFECTS;
use crate::ir;
use crate::lsp::symbol_docs_for_offset;
use crate::lsp_names::{files_of_items, item_with_code_of, written_functions};
use crate::machine_paths::canonical_machine_path;
use crate::ownership::{self, ParameterMode};
use crate::package_loader::ON_DISK;
use crate::package_workflow::{collect_project_sources, package_files};
use crate::parameter_modes::ModeIndex;
use crate::parser;
use crate::project_root::{find_manifest_root, find_project_root, project_dir};
use crate::span::Span;
use crate::symbol_query::{self, SymbolKind, SymbolRecord};
use crate::toolchain::default_std_root_for_tools;

mod pages;

/// Use the same path, absence and content encoding as a context cursor.
pub(crate) fn revision_of(files: BTreeSet<PathBuf>) -> String {
    pages::revision_of(files)
}

pub use pages::{ContextPages, Cursor, Page, Section};
use pages::{Cutter, Reach};

/// The version whose reports have [`ContextPages`].
const PAGED_PROTOCOL_VERSION: &str = "1.1";

/// The version whose reports also have a [`ContextOwnership`].
const OWNERSHIP_PROTOCOL_VERSION: &str = "1.2";

/// How many files with errors the text output names.
const SHOWN_SKIPPED_FILES: usize = 3;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ContextTarget {
    pub name: String,
    pub kind: SymbolKind,
    pub signature: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    /// What a function does with each parameter that is not plain; missing
    /// when its file has errors.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Vec<ParameterMode>>,
    /// The `///` text of an effect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ContextDependency {
    pub name: String,
    pub kind: SymbolKind,
    pub signature: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    pub relation: String,
    pub distance: usize,
    /// The same as in [`ContextTarget::parameters`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Vec<ParameterMode>>,
    /// The `///` text of an effect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub effects: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub capabilities: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requires: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ensures: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invariant: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ContextCaller {
    pub name: String,
    pub signature: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    pub distance: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ContextContracts {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requires: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ensures: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invariant: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ContextReport {
    pub protocol_version: String,
    pub phase: String,
    pub depth: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    pub signature: String,
    pub target: ContextTarget,
    /// A report for a cursor has only the section of the cursor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dependencies: Option<Vec<ContextDependency>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callers: Option<Vec<ContextCaller>>,
    pub contracts: ContextContracts,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related_tests: Option<Vec<String>>,
    /// Only when the query asks for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ownership: Option<ContextOwnership>,
    #[serde(flatten)]
    pub pages: Option<ContextPages>,
}

/// What a call of the target costs.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ContextOwnership {
    #[serde(flatten)]
    pub basis: Basis,
    #[serde(flatten)]
    pub evidence: Evidence,
}

impl ContextReport {
    /// The report for a client that knows version 1.0 only.
    pub fn without_pages(mut self) -> Self {
        self.protocol_version = CLI_JSON_PROTOCOL_DEFAULT_VERSION.to_string();
        self.pages = None;
        self
    }
}

/// What `liyana context` is asked for.
#[derive(Debug, Clone, Copy)]
pub struct ContextQuery<'a> {
    /// A folder or the file of a program.
    pub project: &'a Path,
    /// The words of a selector, such as `function` and `map.size`.
    pub target: &'a [String],
    /// The number of calls that a function can be away.
    pub depth: usize,
    /// The number of entries that a section can have.
    pub limit: Option<usize>,
    pub cursor: Option<&'a Cursor>,
    /// The report has what a call of the target costs. This needs the code of the program.
    pub ownership: bool,
}

#[derive(Debug, Clone)]
struct TargetSelector {
    kind: Option<SymbolKind>,
    name: String,
    module: Option<String>,
}

/// The context of a function or a type.
pub fn build_context_report(query: ContextQuery) -> anyhow::Result<ContextReport> {
    let ContextQuery {
        project,
        target: target_tokens,
        depth,
        limit,
        cursor,
        ownership,
    } = query;
    if depth == 0 {
        bail!("--depth must be greater than 0");
    }

    if !project_dir(project).exists() {
        bail!("there is no file or folder `{}`", project.display());
    }
    let selector = parse_target_selector(target_tokens)?;
    let root = find_project_root(project);
    let project_root = project_dir(&root);
    let (mut symbols, mut skipped_files) = symbol_query::list_symbols_and_skipped(project_root)?;
    let mut roots = vec![project_root.to_path_buf()];
    let is_project_target = symbols
        .iter()
        .any(|symbol| symbol_matches_selector(symbol, &selector));
    let std_selector = if is_project_target {
        None
    } else {
        // `map.close_map` or `std.map.close_map`: `std` is not a part of the
        // project, and the project does not have to use the module yet.
        let std_root = default_std_root_for_tools()?;
        let (std_symbols, skipped) = symbol_query::list_symbols_and_skipped(&std_root)?;
        let found = std_target_selector(&std_symbols, &selector);
        if found.is_some() {
            symbols.extend(std_symbols);
            skipped_files.extend(skipped);
            roots.push(std_root);
        }
        found
    };
    let target_symbol = select_target_symbol(&symbols, std_selector.as_ref().unwrap_or(&selector))?;

    let mut modes = ModeIndex::default();
    let mut call_graph = CallGraph::default();
    let entry = match project.is_file() {
        true => project,
        false => project_root,
    };
    let asked = target_symbol.kind == SymbolKind::Function;
    let asked = (ownership && asked).then(|| target_symbol.declaration());
    let options = FrontendOptions::default();
    let front = match asked {
        Some(_) => run_frontend_for_costs(entry, options, &ON_DISK),
        None => run_frontend_with_options(entry, options),
    };
    let front = front
        .with_context(|| format!("cannot load the program `{}`", entry.display()))
        .and_then(|front| match front.package_error() {
            Some(error) => Err(error.into()),
            None => Ok(front),
        });
    let mut declared_effects = None;
    let mut evidence = EvidenceIndex::new(asked.clone(), Detail::Places, &ON_DISK);
    let mut files: BTreeSet<PathBuf> = package_files(project_root).into_iter().collect();
    match front {
        Ok(mut front) => {
            files.extend(front.module_files.values().map(PathBuf::from));
            files.insert(PathBuf::from(&front.file));
            declared_effects = declared_effects_of(&front, &target_symbol);
            call_graph.add_program(&front);
            // The modes come second: they need no analysis when the costs did one.
            evidence.add(&mut front, entry);
            modes.add(&front);
        }
        // A folder of files without a program and a function of `std` have a
        // context too: the files say which functions they call.
        Err(_) if roots.len() > 1 || find_manifest_root(project).is_none() => {}
        Err(error) => return Err(error),
    }
    for root in &roots {
        call_graph.add_files(root, &symbols)?;
        let mut sources = Vec::new();
        collect_project_sources(root, &mut sources)?;
        files.extend(sources);
    }
    let functions: BTreeMap<FunctionKey, &SymbolRecord> = symbols
        .iter()
        .filter(|symbol| symbol.kind == SymbolKind::Function)
        .map(|symbol| (key_of(symbol), symbol))
        .collect();
    let target_key = key_of(&target_symbol);

    let type_dependency_names = collect_type_dependency_names(&target_symbol)?;
    let mut dependencies = Vec::new();

    for ty_name in type_dependency_names {
        for symbol in symbols.iter().filter(|symbol| {
            symbol.name == ty_name
                && matches!(
                    symbol.kind,
                    SymbolKind::Struct | SymbolKind::Enum | SymbolKind::Trait
                )
        }) {
            dependencies.push(ContextDependency {
                name: symbol.name.clone(),
                kind: symbol.kind,
                signature: symbol.signature.clone(),
                module: symbol.module.clone(),
                relation: "signature_type".to_string(),
                distance: 1,
                effects: symbol.effects.clone(),
                capabilities: symbol.capabilities.clone(),
                requires: symbol.requires.clone(),
                ensures: symbol.ensures.clone(),
                invariant: symbol.invariant.clone(),
                parameters: None,
                doc: None,
            });
        }
    }

    let mut called_reach = Reach::default();
    let mut caller_reach = Reach::default();
    if target_symbol.kind == SymbolKind::Function {
        let reach = |graph| call_graph.reach(graph, &target_key, depth, &functions);
        called_reach = reach(&call_graph.callees);
        caller_reach = reach(&call_graph.callers);
        for (key, distance) in distances(&call_graph.callees, &target_key, depth) {
            if let Some(symbol) = functions.get(&key) {
                dependencies.push(ContextDependency {
                    name: symbol.name.clone(),
                    kind: symbol.kind,
                    signature: symbol.signature.clone(),
                    module: symbol.module.clone(),
                    relation: "call".to_string(),
                    distance,
                    effects: symbol.effects.clone(),
                    capabilities: symbol.capabilities.clone(),
                    requires: symbol.requires.clone(),
                    ensures: symbol.ensures.clone(),
                    invariant: symbol.invariant.clone(),
                    parameters: None,
                    doc: None,
                });
            }
        }
    }

    let declared_effects = declared_effects.or_else(|| {
        // The program of the project does not have the function.
        let names = target_symbol.effects.iter();
        let mut names = names.chain(&target_symbol.capabilities);
        names.find(|name| !KNOWN_EFFECTS.contains(&name.as_str()))?;
        let file = Path::new(&target_symbol.location.file);
        let front = run_frontend_with_options(file, FrontendOptions::default()).ok()?;
        declared_effects_of(&front, &target_symbol)
    });
    for effect in declared_effects.into_iter().flatten() {
        dependencies.push(ContextDependency {
            signature: format!("effect {};", effect.name),
            name: effect.name,
            kind: SymbolKind::Effect,
            module: effect.module,
            relation: "effect".to_string(),
            distance: 1,
            parameters: None,
            doc: effect.doc,
            effects: Vec::new(),
            capabilities: Vec::new(),
            requires: None,
            ensures: None,
            invariant: None,
        });
    }

    dependencies.sort_by(|lhs, rhs| {
        lhs.distance
            .cmp(&rhs.distance)
            .then(relation_rank(&lhs.relation).cmp(&relation_rank(&rhs.relation)))
            .then(lhs.kind.as_str().cmp(rhs.kind.as_str()))
            .then(lhs.name.cmp(&rhs.name))
            .then(lhs.module.cmp(&rhs.module))
            .then(lhs.signature.cmp(&rhs.signature))
    });
    dependencies.dedup_by(|lhs, rhs| {
        lhs.distance == rhs.distance
            && lhs.relation == rhs.relation
            && lhs.kind == rhs.kind
            && lhs.name == rhs.name
            && lhs.module == rhs.module
            && lhs.signature == rhs.signature
    });

    let callers_within = |depth| {
        let mut rows = Vec::new();
        if target_symbol.kind == SymbolKind::Function {
            for (key, distance) in distances(&call_graph.callers, &target_key, depth) {
                if let Some(symbol) = functions.get(&key) {
                    rows.push(ContextCaller {
                        name: symbol.name.clone(),
                        signature: symbol.signature.clone(),
                        module: symbol.module.clone(),
                        distance,
                    });
                }
            }
        }
        rows.sort_by(|lhs, rhs| {
            lhs.distance
                .cmp(&rhs.distance)
                .then(lhs.name.cmp(&rhs.name))
                .then(lhs.module.cmp(&rhs.module))
                .then(lhs.signature.cmp(&rhs.signature))
        });
        rows.dedup();
        rows
    };
    let callers = callers_within(depth);
    let tests_of =
        |callers: &[ContextCaller]| collect_related_tests(&symbols, &target_symbol.name, callers);
    let related_tests = tests_of(&callers);
    let test_reach = Reach {
        beyond_depth: tests_of(&callers_within(usize::MAX)).len() > related_tests.len(),
        ..Reach::default()
    };
    let mut cutter = Cutter {
        limit,
        cursor,
        query: pages::digest(&(
            canonical_machine_path(entry),
            target_symbol.kind,
            &target_symbol.module,
            target_symbol.full_name(),
            depth,
        )),
        pages: ContextPages {
            revision: pages::revision_of(files),
            sections: BTreeMap::new(),
            // The answer that has the cursor has them too.
            skipped_files: match cursor {
                None => skipped_files,
                Some(_) => Vec::new(),
            },
        },
    };
    let mut dependencies = cutter.cut(Section::Dependencies, dependencies, called_reach)?;
    let callers = cutter.cut(Section::Callers, callers, caller_reach)?;
    let related_tests = cutter.cut(Section::RelatedTests, related_tests, test_reach)?;

    evidence.complete(&mut modes);
    let ownership = ownership.then(|| ContextOwnership {
        basis: Basis::default(),
        evidence: match &asked {
            Some(function) => evidence.take(function),
            None => Evidence::without_answer(Status::NotAFunction),
        },
    });

    // Only the functions that the report shows need modes.
    let mut target_symbol = target_symbol;
    symbol_query::complete_parameter_modes(&mut modes, std::slice::from_mut(&mut target_symbol));
    let mut called: Vec<SymbolRecord> = symbols
        .into_iter()
        .filter(|symbol| {
            symbol.kind == SymbolKind::Function
                && dependencies.iter().flatten().any(|dependency| {
                    dependency.name == symbol.name
                        && dependency.module == symbol.module
                        && dependency.signature == symbol.signature
                })
        })
        .collect();
    symbol_query::complete_parameter_modes(&mut modes, &mut called);
    for dependency in dependencies.iter_mut().flatten() {
        dependency.parameters = called
            .iter()
            .find(|symbol| {
                dependency.kind == SymbolKind::Function
                    && dependency.name == symbol.name
                    && dependency.module == symbol.module
                    && dependency.signature == symbol.signature
            })
            .and_then(|symbol| symbol.parameters.clone());
    }

    Ok(ContextReport {
        protocol_version: match ownership {
            Some(_) => OWNERSHIP_PROTOCOL_VERSION.to_string(),
            None => PAGED_PROTOCOL_VERSION.to_string(),
        },
        phase: "context".to_string(),
        depth,
        limit,
        signature: target_symbol.signature.clone(),
        target: ContextTarget {
            name: target_symbol.name.clone(),
            kind: target_symbol.kind,
            signature: target_symbol.signature.clone(),
            module: target_symbol.module.clone(),
            parameters: target_symbol.parameters.clone(),
            doc: (target_symbol.kind == SymbolKind::Effect)
                .then(|| {
                    let location = &target_symbol.location;
                    let source = fs::read_to_string(&location.file).ok()?;
                    symbol_docs_for_offset(&source, location.span_start).1
                })
                .flatten(),
        },
        dependencies,
        callers,
        contracts: ContextContracts {
            requires: target_symbol.requires.clone(),
            ensures: target_symbol.ensures.clone(),
            invariant: target_symbol.invariant.clone(),
        },
        related_tests,
        ownership,
        pages: Some(cutter.pages),
    })
}

fn declared_effects_of(front: &FrontendOutput, target: &SymbolRecord) -> Option<Vec<EffectDoc>> {
    let location = &target.location;
    let file = Path::new(&location.file);
    effects_at(front, &ON_DISK, file, location.span_start)
        .filter(|_| target.kind == SymbolKind::Function)
}

pub fn format_context_report_text(report: &ContextReport) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "context target: {} {}",
        report.target.kind.as_str(),
        qualified_name(&report.target.module, &report.target.name)
    ));
    lines.push(format!("signature: {}", report.signature));
    let doc = report.target.doc.iter().flat_map(|doc| doc.lines());
    lines.extend(doc.map(|line| format!("  {line}")));
    if report.target.kind == SymbolKind::Function {
        match &report.target.parameters {
            None => lines.push("parameter modes: unknown (the program has errors, or nothing implements the method)".to_string()),
            Some(parameters) if parameters.is_empty() => {}
            Some(parameters) => {
                lines.push("parameter modes:".to_string());
                lines.extend(
                    parameters
                        .iter()
                        .map(|param| format!("  {} {}", param.name, param.describe())),
                );
            }
        }
    }
    if let Some(ownership) = &report.ownership {
        lines.push("costs of a call:".to_string());
        let facts = evidence::lines(&ownership.evidence).into_iter();
        lines.extend(facts.map(|line| format!("  {line}")));
    }
    lines.push(format!("depth: {}", report.depth));
    if let Some(limit) = report.limit {
        lines.push(format!("limit: {limit}"));
    }

    let has_contracts = report.contracts.requires.is_some()
        || report.contracts.ensures.is_some()
        || report.contracts.invariant.is_some();
    if has_contracts {
        lines.push("contracts:".to_string());
        if let Some(requires) = &report.contracts.requires {
            lines.push(format!("  requires: {requires}"));
        }
        if let Some(ensures) = &report.contracts.ensures {
            lines.push(format!("  ensures: {ensures}"));
        }
        if let Some(invariant) = &report.contracts.invariant {
            lines.push(format!("  invariant: {invariant}"));
        }
    }

    let mut add_section = |section, name, entries: Option<Vec<String>>| {
        lines.extend(section_text(report.pages.as_ref(), section, name, entries));
    };
    let dependency = |dependency: &ContextDependency| {
        let mut text = format!(
            "  [d{} {}] {} {}",
            dependency.distance,
            dependency.relation,
            dependency.kind.as_str(),
            qualified_name(&dependency.module, &dependency.name)
        );
        for param in dependency.parameters.iter().flatten() {
            text += &format!("\n      {} {}", param.name, param.describe());
        }
        for line in dependency.doc.iter().flat_map(|doc| doc.lines()) {
            text += &format!("\n      {line}");
        }
        text
    };
    let dependencies = report.dependencies.as_ref();
    let dependencies = dependencies.map(|all| all.iter().map(dependency).collect());
    add_section(Section::Dependencies, "dependencies", dependencies);
    let caller = |caller: &ContextCaller| {
        let name = qualified_name(&caller.module, &caller.name);
        format!("  [d{}] {name}", caller.distance)
    };
    let callers = report.callers.as_ref();
    let callers = callers.map(|all| all.iter().map(caller).collect());
    add_section(Section::Callers, "callers", callers);
    let tests = report.related_tests.as_ref();
    let tests = tests.map(|all| all.iter().map(|name| format!("  {name}")).collect());
    add_section(Section::RelatedTests, "related_tests", tests);

    let skipped = report.pages.iter().flat_map(|pages| &pages.skipped_files);
    let skipped: Vec<String> = skipped
        .map(|it| format!("  {}: {}", it.file, it.summary))
        .collect();
    if !skipped.is_empty() {
        let count = skipped.len();
        lines.push(format!(
            "files with errors, which the report leaves out ({count}):"
        ));
        lines.extend(skipped.into_iter().take(SHOWN_SKIPPED_FILES));
        if count > SHOWN_SKIPPED_FILES {
            lines.push(format!("  and {} more", count - SHOWN_SKIPPED_FILES));
        }
    }

    lines.join("\n")
}

/// The lines of a section, or none when the report does not have it.
fn section_text(
    pages: Option<&ContextPages>,
    section: Section,
    name: &str,
    entries: Option<Vec<String>>,
) -> Vec<String> {
    let Some(entries) = entries else {
        return Vec::new();
    };
    let page = pages.and_then(|pages| pages.sections.get(&section));
    let mut lines = vec![match page {
        _ if entries.is_empty() => format!("{name}: none"),
        Some(page) if page.returned < page.total => {
            let (first, last) = (page.offset + 1, page.offset + page.returned);
            format!("{name} ({first} to {last} of {}):", page.total)
        }
        _ => format!("{name} ({}):", entries.len()),
    }];
    lines.extend(entries);
    let Some(page) = page else {
        return lines;
    };
    if let Some(cursor) = &page.next_cursor {
        lines.push(format!("  the next ones: --cursor {cursor}"));
    }
    if !page.reach.excluded_modules.is_empty() {
        let modules = page.reach.excluded_modules.join(", ");
        lines.push(format!("  not listed: functions of {modules}"));
    }
    if page.reach.beyond_depth {
        lines.push("  a greater --depth gives more".to_string());
    }
    lines
}

fn parse_target_selector(tokens: &[String]) -> anyhow::Result<TargetSelector> {
    if tokens.is_empty() {
        bail!("--for requires a target selector");
    }

    let flattened = tokens.join(" ");
    let parts = flattened
        .split_whitespace()
        .map(str::to_string)
        .collect::<Vec<_>>();
    if parts.is_empty() {
        bail!("--for requires a non-empty target selector");
    }

    let (kind, raw_name) = if let Some(kind) = parse_symbol_kind_label(&parts[0]) {
        if parts.len() < 2 {
            bail!("--for requires a symbol name after `{}`", parts[0]);
        }
        (Some(kind), parts[1..].join(" "))
    } else {
        (None, parts.join(" "))
    };

    let raw_name = raw_name.trim();
    if raw_name.is_empty() {
        bail!("--for requires a non-empty symbol name");
    }

    let (module, name) = split_module_and_name(raw_name);
    Ok(TargetSelector { kind, name, module })
}

fn parse_symbol_kind_label(raw: &str) -> Option<SymbolKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "function" | "fn" => Some(SymbolKind::Function),
        "struct" => Some(SymbolKind::Struct),
        "enum" => Some(SymbolKind::Enum),
        "variant" => Some(SymbolKind::Variant),
        "trait" => Some(SymbolKind::Trait),
        "impl" => Some(SymbolKind::Impl),
        "effect" => Some(SymbolKind::Effect),
        "type" => Some(SymbolKind::Type),
        "const" => Some(SymbolKind::Const),
        "module" => Some(SymbolKind::Module),
        _ => None,
    }
}

fn split_module_and_name(raw: &str) -> (Option<String>, String) {
    if let Some((module, name)) = raw.rsplit_once("::") {
        let module = module.trim().replace("::", ".");
        let name = name.trim().to_string();
        if !module.is_empty() && !name.is_empty() {
            return (Some(module), name);
        }
    }
    if let Some((module, name)) = raw.rsplit_once('.') {
        let module = module.trim().to_string();
        let name = name.trim().to_string();
        if !module.is_empty() && !name.is_empty() {
            return (Some(module), name);
        }
    }
    (None, raw.trim().to_string())
}

fn select_target_symbol(
    symbols: &[SymbolRecord],
    selector: &TargetSelector,
) -> anyhow::Result<SymbolRecord> {
    let mut candidates = symbols
        .iter()
        .filter(|symbol| symbol_matches_selector(symbol, selector))
        .cloned()
        .collect::<Vec<_>>();

    if candidates.is_empty() {
        bail!(
            "unknown context target `{}`",
            qualified_name(&selector.module, &selector.name)
        );
    }

    if selector.kind.is_none() {
        let function_candidates = candidates
            .iter()
            .filter(|symbol| symbol.kind == SymbolKind::Function)
            .cloned()
            .collect::<Vec<_>>();
        if function_candidates.len() == 1 {
            return Ok(function_candidates[0].clone());
        }
        if !function_candidates.is_empty() {
            candidates = function_candidates;
        }
    }

    candidates.sort_by(|lhs, rhs| {
        lhs.kind
            .as_str()
            .cmp(rhs.kind.as_str())
            .then(lhs.module.cmp(&rhs.module))
            .then(lhs.location.file.cmp(&rhs.location.file))
            .then(lhs.location.span_start.cmp(&rhs.location.span_start))
    });
    candidates.dedup_by(|lhs, rhs| {
        lhs.kind == rhs.kind
            && lhs.module == rhs.module
            && lhs.location.file == rhs.location.file
            && lhs.location.span_start == rhs.location.span_start
            && lhs.location.span_end == rhs.location.span_end
    });

    if candidates.len() > 1 {
        let options = candidates
            .iter()
            .map(|symbol| {
                format!(
                    "{} {}",
                    symbol.kind.as_str(),
                    qualified_name(&symbol.module, &symbol.full_name())
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "ambiguous context target `{}`; candidates: {}",
            qualified_name(&selector.module, &selector.name),
            options
        );
    }

    Ok(candidates.remove(0))
}

fn symbol_matches_selector(symbol: &SymbolRecord, selector: &TargetSelector) -> bool {
    // `Acc::near` has the type where another name has its module.
    let is_owner = |place: &str| {
        let owner = symbol.owner.as_deref();
        let Some(module) = owner.and_then(|owner| place.strip_suffix(owner)) else {
            return false;
        };
        let has_module = |name: &str| symbol.module.as_deref() == Some(name);
        module.is_empty() || module.strip_suffix('.').is_some_and(has_module)
    };
    if symbol.name != selector.name {
        return false;
    }
    if let Some(kind) = selector.kind {
        if symbol.kind != kind {
            return false;
        }
    }
    match &selector.module {
        Some(module) => symbol.module.as_deref() == Some(module.as_str()) || is_owner(module),
        None => true,
    }
}

/// The selector for a target in `std`: a module can be named without `std.`.
fn std_target_selector(
    std_symbols: &[SymbolRecord],
    selector: &TargetSelector,
) -> Option<TargetSelector> {
    let mut found = selector.clone();
    if let Some(module) = &selector.module {
        if module != "std" && !module.starts_with("std.") {
            found.module = Some(format!("std.{module}"));
        }
    }
    std_symbols
        .iter()
        .any(|symbol| symbol_matches_selector(symbol, &found))
        .then_some(found)
}

/// The file of a function and where its declaration starts. Two modules can each
/// have a function with one name, so the name is not enough.
type FunctionKey = (String, usize);

fn key_of(symbol: &SymbolRecord) -> FunctionKey {
    (symbol.location.file.clone(), symbol.location.span_start)
}

/// Which functions call which ones.
#[derive(Default)]
struct CallGraph {
    callees: BTreeMap<FunctionKey, BTreeSet<FunctionKey>>,
    callers: BTreeMap<FunctionKey, BTreeSet<FunctionKey>>,
    /// The calls whose function the type checker knows: file, start and end.
    checked: BTreeSet<(String, usize, usize)>,
    /// The module of each file.
    modules: BTreeMap<String, String>,
}

impl CallGraph {
    fn add(&mut self, caller: &FunctionKey, callee: &FunctionKey) {
        let callees = self.callees.entry(caller.clone()).or_default();
        callees.insert(callee.clone());
        let callers = self.callers.entry(callee.clone()).or_default();
        callers.insert(caller.clone());
    }

    /// What a list of the functions that `target` reaches in `graph` leaves out: `graph`
    /// is one of the two maps, and `listed` has the functions that can be in the list.
    fn reach(
        &self,
        graph: &BTreeMap<FunctionKey, BTreeSet<FunctionKey>>,
        target: &FunctionKey,
        depth: usize,
        listed: &BTreeMap<FunctionKey, &SymbolRecord>,
    ) -> Reach {
        let mut found = distances(graph, target, depth.saturating_add(1));
        found.insert(target.clone(), 0);
        found.retain(|function, _| listed.contains_key(function));
        let near = found.iter().filter(|(_, distance)| **distance < depth);
        let next = near.flat_map(|(function, _)| graph.get(function).into_iter().flatten());
        let excluded = next.filter(|function| !listed.contains_key(*function));
        let module_of = |(file, _): &FunctionKey| self.modules.get(file).unwrap_or(file).clone();
        Reach {
            beyond_depth: found.values().any(|distance| *distance > depth),
            excluded_modules: excluded
                .map(module_of)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        }
    }

    /// Adds the calls that the type checker found in a program.
    fn add_program(&mut self, front: &FrontendOutput) {
        for (module, file) in &front.module_files {
            let file = canonical_machine_path(Path::new(file));
            self.modules.insert(file, module.clone());
        }
        let files: Vec<String> = files_of_items(front)
            .iter()
            .map(|file| file.to_string_lossy().into_owned())
            .collect();
        let functions = written_functions(front, &files);
        let key = |symbol: &ir::SymbolId| -> Option<FunctionKey> {
            let at = functions.get(symbol)?;
            let func = &front.ast.items[at.item].functions()[at.method.unwrap_or(0)];
            Some((files[at.item].clone(), func.span.start))
        };
        for (index, item) in front.ir.items.iter().enumerate() {
            for func in item.functions() {
                let is_written = item_with_code_of(front, &functions, index, func).is_some();
                let Some(caller) = key(&func.symbol).filter(|_| is_written) else {
                    continue;
                };
                ownership::visit_block(&func.body, &mut |expr| {
                    let ir::ExprKind::Call { symbol, .. } = &expr.kind else {
                        return;
                    };
                    let symbol =
                        symbol.or_else(|| front.typecheck.call_symbols.get(&expr.node).copied());
                    if let Some(callee) = symbol.as_ref().and_then(key) {
                        self.add(&caller, &callee);
                        let place = (caller.0.clone(), expr.span.start, expr.span.end);
                        self.checked.insert(place);
                    }
                });
            }
        }
    }

    /// Adds the calls in the files under `root` that the type checker did not
    /// find: a file that no program loads, or a method that a value has by its
    /// trait. The modules that a file imports say what a name can mean.
    fn add_files(&mut self, root: &Path, symbols: &[SymbolRecord]) -> anyhow::Result<()> {
        let mut files = Vec::new();
        collect_project_sources(root, &mut files)?;
        files.sort();
        let mut functions: BTreeMap<&str, Vec<&SymbolRecord>> = BTreeMap::new();
        for symbol in symbols {
            if symbol.kind == SymbolKind::Function {
                functions.entry(&symbol.name).or_default().push(symbol);
            }
        }
        for file in files {
            let Ok(source) = fs::read_to_string(&file) else {
                continue;
            };
            let file = canonical_machine_path(&file);
            let (program, diagnostics) = parser::parse(&source, &file);
            let Some(program) = program.filter(|_| !diagnostics.iter().any(|it| it.is_error()))
            else {
                continue;
            };
            if let Some(module) = &program.module {
                self.modules.insert(file.clone(), module.path.join("."));
            }
            let imports = program.imports.iter().map(|it| it.path.join("."));
            let scope = Scope {
                functions: &functions,
                imports: imports.collect(),
                file: &file,
            };
            for func in program.items.iter().flat_map(ast::Item::functions) {
                let caller = (file.clone(), func.span.start);
                let mut calls = Calls {
                    locals: func.params.iter().map(|it| it.name.clone()).collect(),
                    visit: &mut |callee, span| {
                        if !self.checked.contains(&(file.clone(), span.start, span.end)) {
                            for found in scope.functions_called(callee) {
                                self.add(&caller, &key_of(found));
                            }
                        }
                    },
                };
                calls.visit_block(&func.body);
            }
        }
        Ok(())
    }
}

/// The functions that a file sees.
struct Scope<'a> {
    functions: &'a BTreeMap<&'a str, Vec<&'a SymbolRecord>>,
    imports: BTreeSet<String>,
    file: &'a str,
}

impl<'a> Scope<'a> {
    /// The functions that a call of `callee` can mean by its name.
    fn functions_called(&self, callee: &ast::Expr) -> Vec<&'a SymbolRecord> {
        let mut path = Vec::new();
        let (is_method, name) = match &callee.kind {
            _ if collect_expr_path_segments(callee, &mut path) => {
                let name = path.pop().unwrap_or_default();
                (!path.is_empty(), name)
            }
            // `make().name()`
            ast::ExprKind::FieldAccess { field, .. } => (true, field.clone()),
            _ => return Vec::new(),
        };
        let (owner, name) = match name.rsplit_once("::") {
            Some((owner, name)) => (Some(owner), name),
            None => (None, name.as_str()),
        };
        let named = self.functions.get(name).map_or(&[][..], Vec::as_slice);
        let pick = |is_wanted: &dyn Fn(&SymbolRecord) -> bool| -> Vec<&'a SymbolRecord> {
            named.iter().copied().filter(|it| is_wanted(it)).collect()
        };
        let is_own = |it: &SymbolRecord| it.location.file == self.file;
        let is_seen = |it: &SymbolRecord| {
            let module = it.module.as_ref();
            is_own(it) || module.is_some_and(|module| self.imports.contains(module))
        };
        if let Some(owner) = owner {
            let owner = owner.rsplit('.').next().unwrap_or(owner);
            let is_part = |c: char| c == '_' || c.is_alphanumeric();
            let has_owner = |it: &SymbolRecord| {
                let container = it.container.as_deref().unwrap_or_default();
                container.split(|c| !is_part(c)).any(|word| word == owner)
            };
            return pick(&|it| has_owner(it) && is_seen(it));
        }
        if !is_method {
            let own = pick(&|it| it.container.is_none() && is_own(it));
            if !own.is_empty() {
                return own;
            }
            let seen = pick(&|it| it.container.is_none() && is_seen(it));
            if !seen.is_empty() {
                return seen;
            }
            // The modules of `std` call functions of each other without an import.
            let all = pick(&|it| it.container.is_none());
            return if all.len() == 1 { all } else { Vec::new() };
        }
        // `map.get()` and `std.map.get()` name a module.
        let path = path.join(".");
        let is_named = |module: &str| {
            let rest = module.strip_suffix(path.as_str());
            !path.is_empty() && rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        };
        if self.imports.iter().any(|module| is_named(module)) {
            return pick(&|it| {
                it.container.is_none() && is_seen(it) && it.module.as_deref().is_some_and(is_named)
            });
        }
        // A method can belong to a type of a module that the file does not import.
        let seen = pick(&|it| it.container.is_some() && is_seen(it));
        match seen.is_empty() {
            true => pick(&|it| it.container.is_some()),
            false => seen,
        }
    }
}

/// The functions that `target` reaches over at most `depth` calls in `graph`,
/// with the number of calls.
fn distances(
    graph: &BTreeMap<FunctionKey, BTreeSet<FunctionKey>>,
    target: &FunctionKey,
    depth: usize,
) -> BTreeMap<FunctionKey, usize> {
    let mut seen = BTreeMap::from([(target.clone(), 0)]);
    let mut queue = VecDeque::from([(target.clone(), 0)]);
    while let Some((function, distance)) = queue.pop_front() {
        if distance == depth {
            continue;
        }
        for next in graph.get(&function).into_iter().flatten() {
            if !seen.contains_key(next) {
                seen.insert(next.clone(), distance + 1);
                queue.push_back((next.clone(), distance + 1));
            }
        }
    }
    seen.remove(target);
    seen
}

/// Gives `visit` the callee and the place of each call of a function.
struct Calls<'a> {
    /// The variables that the place sees.
    locals: Vec<String>,
    visit: &'a mut dyn FnMut(&ast::Expr, Span),
}

impl Calls<'_> {
    fn visit_block(&mut self, block: &ast::Block) {
        let outside = self.locals.len();
        for stmt in &block.stmts {
            match stmt {
                ast::Stmt::Let { name, expr, .. } => {
                    self.visit_expr(expr);
                    self.locals.push(name.clone());
                }
                ast::Stmt::Expr { expr, .. } | ast::Stmt::Assert { expr, .. } => {
                    self.visit_expr(expr);
                }
                ast::Stmt::Assign { path, expr, .. } => {
                    for index in ast::place_index_exprs(path) {
                        self.visit_expr(index);
                    }
                    self.visit_expr(expr);
                }
                ast::Stmt::Return { expr, .. } => {
                    if let Some(expr) = expr {
                        self.visit_expr(expr);
                    }
                }
            }
        }

        if let Some(tail) = &block.tail {
            self.visit_expr(tail);
        }
        self.locals.truncate(outside);
    }

    fn visit_expr(&mut self, expr: &ast::Expr) {
        match &expr.kind {
            ast::ExprKind::Call { callee, args, .. } => {
                // A closure in a variable hides the function with its name.
                if !matches!(&callee.kind, ast::ExprKind::Var(name) if self.locals.contains(name)) {
                    (self.visit)(callee, expr.span);
                }
                self.visit_expr(callee);
                for arg in args {
                    self.visit_expr(arg);
                }
            }
            ast::ExprKind::TemplateLiteral { args, .. } => {
                for arg in args {
                    self.visit_expr(arg);
                }
            }
            ast::ExprKind::Closure { params, body, .. } => {
                let outside = self.locals.len();
                self.locals.extend(params.iter().map(|it| it.name.clone()));
                self.visit_block(body);
                self.locals.truncate(outside);
            }
            ast::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.visit_expr(cond);
                self.visit_block(then_block);
                self.visit_block(else_block);
            }
            ast::ExprKind::While { cond, body, .. } => {
                self.visit_expr(cond);
                self.visit_block(body);
            }
            ast::ExprKind::Loop { body, .. } => {
                self.visit_block(body);
            }
            ast::ExprKind::Break { expr, .. } | ast::ExprKind::Return { expr } => {
                if let Some(expr) = expr {
                    self.visit_expr(expr);
                }
            }
            ast::ExprKind::Continue { .. } => {}
            ast::ExprKind::Match { expr, arms } => {
                self.visit_expr(expr);
                for arm in arms {
                    let outside = self.locals.len();
                    parser::collect_pattern_binding_names(&arm.pattern, &mut self.locals);
                    if let Some(guard) = &arm.guard {
                        self.visit_expr(guard);
                    }
                    self.visit_expr(&arm.body);
                    self.locals.truncate(outside);
                }
            }
            ast::ExprKind::Binary { lhs, rhs, .. } => {
                self.visit_expr(lhs);
                self.visit_expr(rhs);
            }
            ast::ExprKind::Unary { expr, .. }
            | ast::ExprKind::Borrow { expr, .. }
            | ast::ExprKind::Await { expr }
            | ast::ExprKind::Try { expr } => {
                self.visit_expr(expr);
            }
            ast::ExprKind::UnsafeBlock { block } | ast::ExprKind::Block { block } => {
                self.visit_block(block);
            }
            ast::ExprKind::StructInit { fields, .. } => {
                for (_, field_expr, _) in fields {
                    self.visit_expr(field_expr);
                }
            }
            ast::ExprKind::FieldAccess { base, .. } => {
                self.visit_expr(base);
            }
            ast::ExprKind::Int(..)
            | ast::ExprKind::Float(..)
            | ast::ExprKind::Bool(_)
            | ast::ExprKind::Char(_)
            | ast::ExprKind::String(_)
            | ast::ExprKind::Unit
            | ast::ExprKind::Var(_) => {}
        }
    }
}

fn collect_expr_path_segments(expr: &ast::Expr, out: &mut Vec<String>) -> bool {
    match &expr.kind {
        ast::ExprKind::Var(name) => {
            out.push(name.clone());
            true
        }
        ast::ExprKind::FieldAccess { base, field } if collect_expr_path_segments(base, out) => {
            out.push(field.clone());
            true
        }
        _ => false,
    }
}

fn collect_type_dependency_names(target: &SymbolRecord) -> anyhow::Result<BTreeSet<String>> {
    let source = fs::read_to_string(&target.location.file)?;
    let (program, diagnostics) = parser::parse(&source, &target.location.file);
    if diagnostics.iter().any(|diag| diag.is_error()) {
        return Ok(BTreeSet::new());
    }

    let Some(program) = program else {
        return Ok(BTreeSet::new());
    };

    let mut names = BTreeSet::new();
    let mut generics = BTreeSet::new();

    for item in &program.items {
        match item {
            ast::Item::Function(function) => {
                if target.kind == SymbolKind::Function
                    && span_matches(target, function.span)
                    && target.name == function.name
                {
                    collect_type_names_for_function(function, &mut names, &mut generics);
                }
            }
            ast::Item::Effect(_) => {}
            ast::Item::Struct(strukt) => {
                if target.kind == SymbolKind::Struct
                    && span_matches(target, strukt.span)
                    && target.name == strukt.name
                {
                    generics.extend(strukt.generics.iter().map(|param| param.name.clone()));
                    collect_type_names_of_items(&strukt.generics, &mut names);
                    for field in &strukt.fields {
                        collect_type_names_from_type_expr(&field.ty, &mut names);
                    }
                }
            }
            ast::Item::Enum(enm) => {
                if target.kind == SymbolKind::Enum
                    && span_matches(target, enm.span)
                    && target.name == enm.name
                {
                    generics.extend(enm.generics.iter().map(|param| param.name.clone()));
                    collect_type_names_of_items(&enm.generics, &mut names);
                    for variant in &enm.variants {
                        if let Some(payload) = &variant.payload {
                            collect_type_names_from_type_expr(payload, &mut names);
                        }
                    }
                }
                if target.kind == SymbolKind::Variant
                    && target.container.as_deref() == Some(&enm.name)
                {
                    for variant in &enm.variants {
                        if target.name == variant.name && span_matches(target, variant.span) {
                            if let Some(payload) = &variant.payload {
                                collect_type_names_from_type_expr(payload, &mut names);
                            }
                        }
                    }
                }
            }
            ast::Item::Trait(trait_def) => {
                if target.kind == SymbolKind::Trait
                    && span_matches(target, trait_def.span)
                    && target.name == trait_def.name
                {
                    generics.extend(trait_def.generics.iter().map(|param| param.name.clone()));
                    for supertrait in &trait_def.supertraits {
                        names.insert(supertrait.name.clone());
                        for arg in &supertrait.args {
                            collect_type_names_from_type_expr(arg, &mut names);
                        }
                    }
                    collect_type_names_of_items(&trait_def.generics, &mut names);
                    for method in &trait_def.methods {
                        collect_type_names_for_function(method, &mut names, &mut generics);
                    }
                }
                if target.kind == SymbolKind::Function {
                    for method in &trait_def.methods {
                        if span_matches(target, method.span) && target.name == method.name {
                            collect_type_names_for_function(method, &mut names, &mut generics);
                        }
                    }
                }
            }
            ast::Item::Impl(impl_def) => {
                let of_impl = impl_def.generics.iter().map(|param| param.name.clone());
                if target.kind == SymbolKind::Impl
                    && span_matches(target, impl_def.span)
                    && target.name == impl_name(impl_def)
                {
                    for arg in &impl_def.trait_args {
                        collect_type_names_from_type_expr(arg, &mut names);
                    }
                    if let Some(target_ty) = &impl_def.target {
                        collect_type_names_from_type_expr(target_ty, &mut names);
                    }
                    collect_type_names_of_items(&impl_def.generics, &mut names);
                    for ty in impl_def.types.iter().filter_map(|it| it.ty.as_ref()) {
                        collect_type_names_from_type_expr(ty, &mut names);
                    }
                    for method in &impl_def.methods {
                        collect_type_names_for_function(method, &mut names, &mut generics);
                    }
                    generics.extend(of_impl.clone());
                }
                if target.kind == SymbolKind::Function {
                    for method in &impl_def.methods {
                        if span_matches(target, method.span) && target.name == method.name {
                            generics.extend(of_impl.clone());
                            collect_type_names_for_function(method, &mut names, &mut generics);
                        }
                    }
                }
            }
        }
    }

    for generic in generics {
        names.remove(&generic);
    }

    Ok(names)
}

fn collect_type_names_for_function(
    function: &ast::Function,
    names: &mut BTreeSet<String>,
    generics: &mut BTreeSet<String>,
) {
    generics.extend(function.generics.iter().map(|param| param.name.clone()));
    for param in &function.params {
        collect_type_names_from_type_expr(&param.ty, names);
    }
    collect_type_names_from_type_expr(&function.ret_type, names);
    collect_type_names_of_items(&function.generics, names);
}

/// The types that the bounds of `generics` give to associated types: `Int` of
/// `Source[Item = Int]`.
fn collect_type_names_of_items(generics: &[ast::GenericParam], names: &mut BTreeSet<String>) {
    let items = generics.iter().flat_map(|param| &param.items);
    for equal in items.flat_map(|item| &item.equal) {
        collect_type_names_from_type_expr(&equal.ty, names);
    }
}

fn collect_type_names_from_type_expr(ty: &ast::TypeExpr, out: &mut BTreeSet<String>) {
    match &ty.kind {
        ast::TypeKind::Unit | ast::TypeKind::Hole => {}
        ast::TypeKind::DynTrait { trait_name } => {
            out.insert(trait_name.clone());
        }
        ast::TypeKind::Named { name, args } => {
            if ast::associated_type(ty).is_none() {
                out.insert(name.clone());
            }
            for arg in args {
                collect_type_names_from_type_expr(arg, out);
            }
        }
        ast::TypeKind::WithEffects { result, .. } => collect_type_names_from_type_expr(result, out),
    }
}

fn span_matches(target: &SymbolRecord, span: Span) -> bool {
    target.location.span_start == span.start && target.location.span_end == span.end
}

fn impl_name(impl_def: &ast::ImplDef) -> String {
    if impl_def.is_inherent {
        impl_def
            .target
            .as_ref()
            .and_then(type_expr_named_root)
            .unwrap_or_else(|| impl_def.trait_name.clone())
    } else {
        impl_def.trait_name.clone()
    }
}

fn type_expr_named_root(ty: &ast::TypeExpr) -> Option<String> {
    match &ty.kind {
        ast::TypeKind::Named { name, .. } => Some(name.clone()),
        ast::TypeKind::Unit
        | ast::TypeKind::WithEffects { .. }
        | ast::TypeKind::DynTrait { .. }
        | ast::TypeKind::Hole => None,
    }
}

fn collect_related_tests(
    symbols: &[SymbolRecord],
    target_name: &str,
    callers: &[ContextCaller],
) -> Vec<String> {
    let callers = callers
        .iter()
        .map(|caller| (&caller.module, &caller.name))
        .collect::<BTreeSet<_>>();

    let mut tests = symbols
        .iter()
        .filter(|symbol| symbol.kind == SymbolKind::Function)
        .filter(|symbol| {
            if !is_test_symbol(symbol) {
                return false;
            }
            callers.contains(&(&symbol.module, &symbol.name)) || symbol.name.contains(target_name)
        })
        .map(|symbol| qualified_name(&symbol.module, &symbol.name))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();

    tests.sort();
    tests
}

pub(crate) fn is_test_symbol(symbol: &SymbolRecord) -> bool {
    if symbol.name.starts_with("test_") || symbol.name.ends_with("_test") {
        return true;
    }
    symbol
        .module
        .as_deref()
        .map(module_is_test_like)
        .unwrap_or(false)
}

fn module_is_test_like(module: &str) -> bool {
    module
        .split('.')
        .any(|segment| matches!(segment, "test" | "tests" | "spec" | "specs" | "harness"))
}

fn qualified_name(module: &Option<String>, name: &str) -> String {
    match module {
        Some(module) => format!("{module}.{name}"),
        None => name.to_string(),
    }
}

fn relation_rank(relation: &str) -> usize {
    match relation {
        "signature_type" | "effect" => 0,
        "call" => 1,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use std::path::Path;

    use super::{ContextQuery, ContextReport, Cursor, Section};

    fn build_context_report(
        project: &Path,
        target: &[String],
        depth: usize,
        limit: Option<usize>,
    ) -> anyhow::Result<ContextReport> {
        super::build_context_report(ContextQuery {
            project,
            target,
            depth,
            limit,
            cursor: None,
            ownership: false,
        })
    }

    impl ContextReport {
        fn dependencies(&self) -> &[super::ContextDependency] {
            self.dependencies.as_deref().expect("dependencies")
        }

        fn callers(&self) -> &[super::ContextCaller] {
            self.callers.as_deref().expect("callers")
        }

        fn related_tests(&self) -> &[String] {
            self.related_tests.as_deref().expect("related tests")
        }
    }

    fn write_context_fixture(root: &std::path::Path) {
        fs::create_dir_all(root.join("src")).expect("mkdir src");
        fs::write(
            root.join("liyana.toml"),
            "[package]\nname = \"context_fixture\"\nmain = \"src/main.liy\"\n",
        )
        .expect("write liyana.toml");
        fs::write(
            root.join("src/models.liy"),
            concat!(
                "module demo.context.models;\n",
                "pub struct User {\n",
                "    pub age: Int,\n",
                "} invariant age >= 0\n",
            ),
        )
        .expect("write models");
        fs::write(
            root.join("src/validators.liy"),
            concat!(
                "module demo.context.validators;\n",
                "import demo.context.models;\n",
                "\n",
                "pub fn normalize_age(age: Int) -> Int requires age >= 0 ensures result >= 0 {\n",
                "    age\n",
                "}\n",
                "\n",
                "pub fn validate_user(user: User) -> Bool requires user.age >= 0 ensures result == true {\n",
                "    normalize_age(user.age) >= 0\n",
                "}\n",
            ),
        )
        .expect("write validators");
        fs::write(
            root.join("src/workflow.liy"),
            concat!(
                "module demo.context.workflow;\n",
                "import demo.context.models;\n",
                "import demo.context.validators;\n",
                "\n",
                "pub enum AppError {\n",
                "    InvalidInput,\n",
                "}\n",
                "\n",
                "pub fn process_user(user: User) -> Result[Int, AppError] requires user.age >= 0 ensures true {\n",
                "    if validate_user(user) {\n",
                "        Ok(1)\n",
                "    } else {\n",
                "        Err(InvalidInput())\n",
                "    }\n",
                "}\n",
            ),
        )
        .expect("write workflow");
        fs::write(
            root.join("src/main.liy"),
            concat!(
                "module demo.context.app;\n",
                "import demo.context.models;\n",
                "import demo.context.workflow;\n",
                "\n",
                "fn orchestrate() -> Int {\n",
                "    match process_user(User { age: 1 }) {\n",
                "        Ok(v) => v,\n",
                "        Err(_) => 0,\n",
                "    }\n",
                "}\n",
                "\n",
                "fn main() -> Int {\n",
                "    orchestrate()\n",
                "}\n",
            ),
        )
        .expect("write main");
        fs::write(
            root.join("src/tests_support.liy"),
            concat!(
                "module demo.context.tests;\n",
                "import demo.context.models;\n",
                "import demo.context.workflow;\n",
                "\n",
                "fn test_process_user_ok() -> Int {\n",
                "    match process_user(User { age: 1 }) {\n",
                "        Ok(v) => v,\n",
                "        Err(_) => 0,\n",
                "    }\n",
                "}\n",
            ),
        )
        .expect("write tests");
    }

    #[test]
    fn context_report_collects_dependencies_and_callers() {
        let project = tempdir().expect("tempdir");
        write_context_fixture(project.path());

        let report = build_context_report(
            project.path(),
            &["function".to_string(), "process_user".to_string()],
            2,
            None,
        )
        .expect("context report");

        assert_eq!(report.target.name, "process_user");
        assert!(report.signature.contains("fn process_user"));
        assert!(
            report
                .dependencies()
                .iter()
                .any(|dependency| dependency.name == "User"
                    && dependency.relation == "signature_type")
        );
        assert!(report
            .dependencies()
            .iter()
            .any(|dependency| dependency.name == "validate_user" && dependency.relation == "call"));
        assert!(report
            .dependencies()
            .iter()
            .any(|dependency| dependency.name == "normalize_age"
                && dependency.relation == "call"
                && dependency.distance == 2));
        assert!(report
            .callers()
            .iter()
            .any(|caller| caller.name == "orchestrate" && caller.distance == 1));
        assert!(report
            .callers()
            .iter()
            .any(|caller| caller.name == "test_process_user_ok" && caller.distance == 1));
        assert!(report
            .related_tests()
            .iter()
            .any(|name| name.ends_with(".test_process_user_ok")));
    }

    /// The functions that the target calls and the ones that call it, with their
    /// modules.
    fn calls(project: &std::path::Path, target: &str) -> (Vec<String>, Vec<String>) {
        let target = ["function".to_string(), target.to_string()];
        let report = build_context_report(project, &target, 1, None).expect("context");
        let name = |module: &Option<String>, name: &str| super::qualified_name(module, name);
        let callees = report.dependencies().iter();
        let callees = callees.filter(|it| it.relation == "call");
        (
            callees.map(|it| name(&it.module, &it.name)).collect(),
            (report.callers().iter().map(|it| name(&it.module, &it.name))).collect(),
        )
    }

    fn write_files(root: &std::path::Path, files: &[(&str, &str)]) {
        for (name, text) in files {
            let path = root.join(name);
            fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            fs::write(path, text).expect("file");
        }
    }

    #[test]
    fn functions_with_one_name_keep_their_own_calls() {
        let project = tempdir().expect("tempdir");
        write_files(
            project.path(),
            &[
                (
                    "src/a.liy",
                    "module demo.a;\n\
                     pub struct Room { pub n: Int }\n\
                     impl Room { pub fn size(self) -> Int { only_a() } }\n\
                     fn only_a() -> Int { 1 }\n\
                     pub fn get() -> Int { only_a() }\n",
                ),
                (
                    "src/b.liy",
                    "module demo.b;\n\
                     pub struct Hall { pub n: Int }\n\
                     impl Hall { pub fn size(self) -> Int { only_b() } }\n\
                     fn only_b() -> Int { 2 }\n\
                     pub fn get() -> Int { only_b() }\n",
                ),
                (
                    "src/main.liy",
                    "module demo.main;\nimport demo.a;\nimport demo.b;\n\
                     fn first() -> Int { a.get() }\n\
                     fn second() -> Int { b.get() + Hall { n: 1 }.size() }\n\
                     fn main() -> Int { first() + second() }\n",
                ),
                // The program does not load this file.
                (
                    "src/more.liy",
                    "module demo.more;\nimport demo.b;\n\
                     fn third() -> Int { b.get() }\n\
                     fn fourth(hall: Hall) -> Int { let get = |n: Int| n; hall.size() + get(1) }\n",
                ),
            ],
        );
        for (target, callees, callers) in [
            ("demo.a.get", vec!["demo.a.only_a"], vec!["demo.main.first"]),
            (
                "demo.b.get",
                vec!["demo.b.only_b"],
                vec!["demo.main.second", "demo.more.third"],
            ),
            ("demo.a.size", vec!["demo.a.only_a"], vec![]),
            (
                "demo.b.size",
                vec!["demo.b.only_b"],
                vec!["demo.more.fourth", "demo.main.second"],
            ),
            (
                "second",
                vec!["demo.b.get", "demo.b.size"],
                vec!["demo.main.main"],
            ),
        ] {
            let found = calls(project.path(), target);
            assert_eq!(
                (found.0, found.1),
                (
                    callees.into_iter().map(str::to_string).collect(),
                    callers.into_iter().map(str::to_string).collect(),
                ),
                "{target}"
            );
        }
    }

    #[test]
    fn a_function_of_std_has_the_calls_of_its_module() {
        let project = tempdir().expect("tempdir");
        let (callees, callers) = calls(project.path(), "map.get");
        assert!(!callees.is_empty());
        for name in callees {
            assert!(name.starts_with("std.map."), "{name}");
        }
        assert!(
            !callers.iter().any(|it| it.starts_with("std.vec.")),
            "{callers:?}"
        );
    }

    /// `std.net` does not import `std.vec`.
    #[test]
    fn a_module_of_std_calls_functions_of_another_one() {
        let project = tempdir().expect("tempdir");
        let (callees, _) = calls(project.path(), "net.async_wait_any_accept");
        let intrinsic = "std.vec.aic_vec_push_intrinsic".to_string();
        assert!(callees.contains(&intrinsic), "{callees:?}");
    }

    #[test]
    fn a_file_without_a_project_has_a_context() {
        let folder = tempdir().expect("tempdir");
        write_files(
            folder.path(),
            &[(
                "task.liy",
                "fn helper(n: Int) -> Int { n }\nfn main() -> Int { helper(1) }\n",
            )],
        );
        let expected = (vec!["helper".to_string()], Vec::new());
        assert_eq!(calls(folder.path(), "main"), expected);
        assert_eq!(calls(&folder.path().join("task.liy"), "main"), expected);
        let missing = folder.path().join("other.liy");
        let error = build_context_report(&missing, &["main".to_string()], 1, None);
        let error = error.expect_err("no file").to_string();
        assert!(error.contains("other.liy`"), "{error}");

        // A project has to name a file that exists.
        write_files(
            folder.path(),
            &[(
                "liyana.toml",
                "[package]\nname = \"p\"\nmain = \"src/app.liy\"\n",
            )],
        );
        let error = build_context_report(folder.path(), &["main".to_string()], 1, None);
        let error = error.expect_err("no main file").to_string();
        assert!(error.contains("src/app.liy`"), "{error}");
    }

    #[test]
    fn context_report_rejects_ambiguous_targets() {
        let project = tempdir().expect("tempdir");
        fs::create_dir_all(project.path().join("src")).expect("mkdir src");
        fs::write(
            project.path().join("src/main.liy"),
            concat!(
                "module demo.main;\n",
                "fn duplicate() -> Int {\n",
                "    0\n",
                "}\n",
            ),
        )
        .expect("write source");
        fs::write(
            project.path().join("src/other.liy"),
            concat!(
                "module demo.other;\n",
                "fn duplicate() -> Int {\n",
                "    1\n",
                "}\n",
            ),
        )
        .expect("write secondary source");

        let err = build_context_report(project.path(), &["duplicate".to_string()], 1, None)
            .expect_err("ambiguous target should fail");
        assert!(
            err.to_string().contains("ambiguous"),
            "unexpected error: {err:#}"
        );
    }

    #[test]
    fn the_type_of_a_method_chooses_one_of_two_with_a_name() {
        let project = tempdir().expect("tempdir");
        let source = "module demo.main;\nstruct A { n: Int }\nstruct AA { n: Int }\n\
                      impl A { fn show(self) -> Int { 1 } }\n\
                      trait Show[T] { fn show(self: T) -> Int; }\n\
                      impl Show[AA] { fn show(self: AA) -> Int { 2 } }\n\
                      fn main() -> Int { 0 }\n";
        write_files(project.path(), &[("src/main.liy", source)]);
        let report = |name: &str| {
            let report = build_context_report(project.path(), &[name.to_string()], 1, None);
            report.map(|it| it.target.signature)
        };
        let error = report("show").expect_err("three methods").to_string();
        assert!(error.contains("function demo.main.AA::show"), "{error}");
        for (name, of) in [("A::show", "Self"), ("demo.main.AA::show", "AA")] {
            let signature = report(name).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(signature, format!("fn show(self: {of}) -> Int"), "{name}");
        }
        assert!(report("other.A::show").is_err());
    }

    #[test]
    fn context_report_applies_limit_after_deterministic_sort() {
        let project = tempdir().expect("tempdir");
        write_context_fixture(project.path());

        let report = build_context_report(
            project.path(),
            &["function".to_string(), "process_user".to_string()],
            2,
            Some(2),
        )
        .expect("context report");

        assert_eq!(report.limit, Some(2));
        assert_eq!(report.dependencies().len(), 2);
        assert_eq!(report.callers().len(), 2);
        assert_eq!(report.related_tests().len(), 1);
        assert_eq!(report.dependencies()[0].name, "AppError");
        assert_eq!(report.dependencies()[1].name, "User");
    }

    /// The entries of a section with their modules.
    fn entries(report: &ContextReport, section: Section) -> Option<Vec<String>> {
        let name = |module: &Option<String>, name: &str| super::qualified_name(module, name);
        match section {
            Section::Dependencies => {
                let all = report.dependencies.as_ref()?;
                Some(all.iter().map(|it| name(&it.module, &it.name)).collect())
            }
            Section::Callers => {
                let all = report.callers.as_ref()?;
                Some(all.iter().map(|it| name(&it.module, &it.name)).collect())
            }
            Section::RelatedTests => report.related_tests.clone(),
        }
    }

    const SECTIONS: [Section; 3] = [
        Section::Dependencies,
        Section::Callers,
        Section::RelatedTests,
    ];

    fn page_of(report: &ContextReport, section: Section) -> &super::Page {
        &report.pages.as_ref().expect("pages").sections[&section]
    }

    /// The report for `cursor`, or the error.
    fn next_page(
        project: &Path,
        target: &str,
        depth: usize,
        limit: Option<usize>,
        cursor: &str,
    ) -> Result<ContextReport, String> {
        let cursor: Cursor = cursor.parse()?;
        super::build_context_report(ContextQuery {
            project,
            target: &[target.to_string()],
            depth,
            limit,
            cursor: Some(&cursor),
            ownership: false,
        })
        .map_err(|error| error.to_string())
    }

    /// Follows the cursors of each section and compares all pages with the report without a
    /// limit.
    fn check_pages(project: &Path, target: &str, depth: usize) {
        let whole = build_context_report(project, &[target.to_string()], depth, None);
        let whole = whole.expect("the whole report");
        for limit in [1, 2, 3, usize::MAX] {
            let first = build_context_report(project, &[target.to_string()], depth, Some(limit));
            let first = first.expect("the first page");
            for section in SECTIONS {
                let expected = entries(&whole, section).expect("a section");
                let mut found = entries(&first, section).expect("a section");
                let mut page = page_of(&first, section).clone();
                while let Some(cursor) = &page.next_cursor {
                    assert!(!page.complete);
                    let next = next_page(project, target, depth, Some(limit), cursor);
                    let next = next.expect("the next page");
                    for other in SECTIONS {
                        assert_eq!(entries(&next, other).is_some(), other == section);
                    }
                    page = page_of(&next, section).clone();
                    assert_eq!(page.offset, found.len());
                    found.extend(entries(&next, section).expect("a section"));
                }
                assert!(page.complete);
                assert_eq!((page.total, &found), (expected.len(), &expected));
            }
        }
    }

    #[test]
    fn a_limited_report_says_how_much_it_has() {
        let project = tempdir().expect("tempdir");
        write_context_fixture(project.path());
        let target = ["process_user".to_string()];
        let report = build_context_report(project.path(), &target, 2, Some(1)).expect("context");
        let counts = SECTIONS.map(|section| {
            let page = page_of(&report, section);
            assert_eq!(page.complete, page.next_cursor.is_none());
            (page.offset, page.returned, page.total, page.complete)
        });
        assert_eq!(
            counts,
            [(0, 1, 4, false), (0, 1, 3, false), (0, 1, 1, true)]
        );
        check_pages(project.path(), "process_user", 2);
        let far = ["normalize_age".to_string()];
        let far = build_context_report(project.path(), &far, 1, None).expect("context");
        let tests = page_of(&far, Section::RelatedTests);
        assert!(tests.total == 0 && tests.reach.beyond_depth);
        // The limit is the size of the section, and there is nothing in a section.
        let report = build_context_report(project.path(), &target, 2, Some(3)).expect("context");
        assert!(page_of(&report, Section::Callers).complete);
        check_pages(project.path(), "User", 1);
        // A cursor without a limit gives the rest.
        let cursor = page_of(&report, Section::Dependencies).next_cursor.clone();
        let cursor = cursor.expect("a cursor");
        let rest = next_page(project.path(), "process_user", 2, None, &cursor).expect("the rest");
        let page = page_of(&rest, Section::Dependencies);
        assert_eq!((page.offset, page.returned, page.complete), (3, 1, true));
        // An older client sees nothing of this.
        let old = serde_json::to_value(report.without_pages()).expect("json");
        assert_eq!(old["protocol_version"], "1.0");
        for field in ["sections", "revision", "skipped_files"] {
            assert!(old.get(field).is_none(), "{field}");
        }
    }

    #[test]
    fn pages_keep_equal_names_of_different_modules_apart() {
        let project = tempdir().expect("tempdir");
        let mut files = vec![(
            "src/base.liy".to_string(),
            "module demo.base;\npub fn get() -> Int { 1 }\n".to_string(),
        )];
        let mut main = "module demo.main;\n".to_string();
        for name in ["d", "b", "a", "c"] {
            let text = format!(
                "module demo.{name};\nimport demo.base;\npub fn run() -> Int {{ base.get() }}\n"
            );
            files.push((format!("src/{name}.liy"), text));
            main += &format!("import demo.{name};\n");
        }
        main += "fn main() -> Int { a.run() + b.run() + c.run() + d.run() }\n";
        files.push(("src/main.liy".to_string(), main));
        let files: Vec<_> = files
            .iter()
            .map(|(path, text)| (path.as_str(), text.as_str()))
            .collect();
        write_files(project.path(), &files);
        let target = ["demo.base.get".to_string()];
        let report = build_context_report(project.path(), &target, 1, None).expect("context");
        let callers = ["a", "b", "c", "d"].map(|name| format!("demo.{name}.run"));
        assert_eq!(entries(&report, Section::Callers), Some(callers.to_vec()));
        check_pages(project.path(), "demo.base.get", 1);
        check_pages(project.path(), "main", 2);
    }

    #[test]
    fn a_cursor_belongs_to_one_query_and_one_state_of_the_files() {
        let project = tempdir().expect("tempdir");
        let root = project.path();
        write_context_fixture(root);
        let target = ["process_user".to_string()];
        let first = build_context_report(root, &target, 2, Some(1)).expect("context");
        let cursor = page_of(&first, Section::Callers)
            .next_cursor
            .clone()
            .expect("a cursor");
        let error = |target, depth, cursor: &str| {
            next_page(root, target, depth, Some(1), cursor).expect_err("an error")
        };
        for (target, depth) in [("validate_user", 2), ("process_user", 1)] {
            assert!(error(target, depth, &cursor).contains("belongs to another query"));
        }
        // Another section has other entries, and a section has an end.
        let other = cursor.replace("callers.1", "dependencies.1");
        assert!(error("process_user", 2, &other).contains("is out of date"));
        let far = cursor.replace("callers.1", "callers.3");
        assert!(error("process_user", 2, &far).contains("is out of date"));
        for wrong in [
            "",
            "callers",
            "callers.1",
            "callers.1.0.0",
            "next.1",
            &cursor[1..],
        ] {
            assert!(wrong.parse::<Cursor>().is_err(), "{wrong}");
        }
        for (from, to) in [
            ("callers.1", "callers.0"),
            ("callers.1", "callers.-1"),
            ("callers", "calls"),
        ] {
            assert!(cursor.replace(from, to).parse::<Cursor>().is_err(), "{to}");
        }
        assert_eq!(
            cursor.parse::<Cursor>().expect("a cursor").to_string(),
            cursor
        );

        // A file that is no part of the program does not matter. A source file does.
        fs::write(root.join("README.md"), "text").expect("a file");
        next_page(root, "process_user", 2, Some(1), &cursor).expect("the next page");
        let more = "module demo.context.more;\nfn other() -> Int { 1 }\n";
        fs::write(root.join("src/more.liy"), more).expect("a file");
        assert!(error("process_user", 2, &cursor).contains("is out of date"));
        fs::remove_file(root.join("src/more.liy")).expect("no file");
        next_page(root, "process_user", 2, Some(1), &cursor).expect("the next page");
    }

    #[test]
    fn a_report_says_what_it_leaves_out() {
        let project = tempdir().expect("tempdir");
        write_files(
            project.path(),
            &[
                (
                    "src/main.liy",
                    "module demo.main;\nimport std.string;\n\
                     fn size(text: String) -> Int { string.len(text) }\n\
                     fn twice(text: String) -> Int { size(text) * 2 }\n\
                     fn main() -> Int { twice(\"ab\") }\n",
                ),
                (
                    "src/broken.liy",
                    "module demo.broken;\nfn wrong( -> Int { size(\"\") }\n",
                ),
            ],
        );
        let report = |depth| {
            let target = ["size".to_string()];
            build_context_report(project.path(), &target, depth, None).expect("context")
        };
        let near = report(1);
        let callers = page_of(&near, Section::Callers);
        assert!(callers.complete && callers.reach.beyond_depth);
        let dependencies = page_of(&near, Section::Dependencies);
        assert!(!dependencies.reach.beyond_depth);
        assert_eq!(dependencies.reach.excluded_modules, ["std.string"]);
        assert!(!page_of(&report(2), Section::Callers).reach.beyond_depth);
        // `twice` and `main` are no tests.
        assert!(!page_of(&near, Section::RelatedTests).reach.beyond_depth);
        let skipped = &near.pages.as_ref().expect("pages").skipped_files;
        assert_eq!(skipped.len(), 1);
        assert!(skipped[0].file.ends_with("src/broken.liy"));
        let text = super::format_context_report_text(&near);
        for part in [
            "not listed: functions of std.string",
            "a greater --depth gives more",
            "broken.liy",
        ] {
            assert!(text.contains(part), "{part} is not in:\n{text}");
        }
    }
}
