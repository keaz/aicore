//! Compare the actual before/after of each patch document. Resolve callers in
//! both the original programs and the final in-memory candidate, including
//! tests that the main program never imports. No test runner is invoked.
use super::*;
use crate::impact::Graph;
use crate::package_loader::{source_text, Sources, ON_DISK};
use crate::review::ReviewSource;
use crate::semantic_diff::project::Project;
use std::collections::VecDeque;

pub(super) const DEFAULT_LIMIT: usize = 256;

#[derive(Debug, Serialize)]
pub(super) struct Change {
    pub key: plan::OperationKey,
    pub selector: String,
    pub file: String,
    pub kinds: BTreeSet<String>,
    pub public_interface: bool,
    pub signature_changed: bool,
    pub contract_changed: bool,
    pub effects_changed: bool,
    pub implementation_only: bool,
}

fn qualified(module: &str, name: &str) -> String {
    if crate::package_workflow::is_source(Path::new(module)) {
        format!("{module}::{name}")
    } else {
        format!("{module}.{name}")
    }
}

/// Keep attribution even when two sequenced operations edit the same symbol.
/// Comparing only the final state would lose the first author's changes.
pub(super) fn compare(
    root: &Path,
    op: &PlannedOperation,
    delta: patch_protocol::DocumentChange,
) -> Vec<Change> {
    let file = relativize_path(root, &delta.path);
    let inspect = |text: String| {
        let source = ReviewSource::new(&file, text);
        let module = source.name(&file);
        let tokens = source.function_tokens();
        let mut project = Project::default();
        if let Some(program) = source.program {
            project.add_file(&delta.path, &module, program);
        }
        (project, module, tokens)
    };
    let (mut old, _, before) = inspect(delta.before.unwrap_or_default());
    let (mut new, module, after) = inspect(delta.after);
    let mut changes = BTreeMap::<String, (BTreeSet<String>, bool)>::new();
    for diff in new.changes_since(&mut old) {
        let item = diff
            .item
            .as_ref()
            .or(diff.effect.as_ref())
            .filter(|_| diff.function.is_empty())
            .unwrap_or(&diff.function);
        let row = changes.entry(qualified(&diff.module, item)).or_default();
        row.1 |= old.has_public(&diff) || new.has_public(&diff);
        row.0.insert(diff.kind);
    }
    for (name, tokens) in &after {
        if before.get(name).is_some_and(|old| old != tokens) {
            let row = changes.entry(qualified(&module, name)).or_default();
            if row.0.is_empty() {
                row.0.insert("implementation".into());
            }
        }
    }
    if changes.is_empty() {
        // Imports, comments and specs can change without changing a function.
        changes.entry(module).or_default().0.insert("source".into());
    }
    changes
        .into_iter()
        .map(|(selector, (kinds, public_interface))| {
            let has = |labels: &[&str]| labels.iter().any(|k| kinds.contains(*k));
            Change {
                key: op.key(),
                file: file.clone(),
                selector,
                public_interface,
                contract_changed: has(&[
                    "requires_changed",
                    "ensures_changed",
                    "cost_contracts_changed",
                    "invariant_changed",
                ]),
                effects_changed: has(&[
                    "effects_changed",
                    "capabilities_changed",
                    "effect_added",
                    "effect_removed",
                ]),
                signature_changed: has(&[
                    "params_changed",
                    "return_changed",
                    "generics_changed",
                    "default_changed",
                    "function_removed",
                    "parameter_mode_changed",
                ]),
                implementation_only: kinds.contains("implementation"),
                kinds,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Link {
    pub selector: String,
    pub file: String,
    pub evidence: &'static str,
    pub reason: &'static str,
    pub distance: usize,
    pub in_base: bool,
    pub in_candidate: bool,
}

#[derive(Debug, Serialize)]
pub(super) struct Finding {
    #[serde(flatten)]
    pub change: Change,
    pub callers: Vec<Link>,
    pub tests: Vec<Link>,
    pub test_coverage: &'static str,
}

#[derive(Debug, Serialize, PartialOrd, Ord, PartialEq, Eq)]
pub(super) struct Unknown {
    pub kind: &'static str,
    pub location: String,
}

#[derive(Debug, Default, Serialize)]
pub(super) struct Report {
    pub revision: String,
    pub complete: bool,
    pub truncated: bool,
    pub unknowns: BTreeSet<Unknown>,
    pub findings: Vec<Finding>,
}

impl Report {
    fn unknown(&mut self, kind: &'static str, location: &str) {
        self.unknowns.insert(Unknown {
            kind,
            location: location.to_owned(),
        });
    }
}

/// The programs and tests of one package. Avoid compiling a loaded module
/// repeatedly. The set of files read for this report goes into the receipt.
fn graph(
    root: &Path,
    sources: &Sources,
    offline: bool,
    inputs: &mut BTreeSet<PathBuf>,
    report: &mut Report,
) -> anyhow::Result<Graph> {
    let mut graph = Graph::default();
    let mut files = leases::project_inputs(root)?;
    files.extend(sources.keys().cloned());
    let mut loaded = BTreeSet::new();
    for path in files {
        if !crate::package_workflow::is_source(&path)
            || loaded.contains(&path)
            || crate::project_root::find_manifest_root(&path).is_some_and(|owner| owner != root)
        {
            continue;
        }
        let label = relativize_path(root, &path);
        if label
            .split('/')
            .any(|part| matches!(part, "compile-fail" | "golden"))
        {
            continue;
        }
        let Some(text) = source_text(sources, &display_path(&path)) else {
            report.unknown("unreadable_source", &label);
            continue;
        };
        if crate::spec_files::is_spec_file(&text) {
            continue;
        }
        let Ok(front) = run_frontend_with_sources(&path, FrontendOptions { offline }, sources)
        else {
            report.unknown("unresolved_program", &label);
            continue;
        };
        if has_errors(&front.diagnostics) {
            report.unknown("unresolved_program", &label);
        }
        graph.add(&front, Some(&label));
        for file in front
            .module_files
            .values()
            .chain(std::iter::once(&front.file))
        {
            let file = machine_paths::canonical_machine_path_buf(Path::new(file));
            if let Some(package) = crate::project_root::find_manifest_root(&file) {
                inputs.extend(crate::package_workflow::package_files(&package));
            }
            inputs.insert(file.clone());
            loaded.insert(file);
        }
    }
    Ok(graph)
}

fn callers(
    root: &Path,
    graph: &Graph,
    selector: &str,
    limit: usize,
    candidate: bool,
    report: &mut Report,
    links: &mut BTreeMap<String, Link>,
    tests: &mut BTreeMap<String, Link>,
) {
    let mut seen = BTreeSet::from([selector.to_owned()]);
    let mut pending = VecDeque::from([(selector.to_owned(), 0)]);
    while let Some((target, depth)) = pending.pop_front() {
        if graph
            .functions()
            .get(&target)
            .is_some_and(|node| node.may_have_unlisted_callers())
        {
            report.unknown("indirect_calls", &target);
        }
        for name in graph.direct_callers(&target) {
            if !seen.insert(name.clone()) {
                continue;
            }
            if seen.len() - 1 > limit {
                report.truncated = true;
                report.unknown("truncated", selector);
                return;
            }
            pending.push_back((name.clone(), depth + 1));
            let Some(node) = graph.functions().get(&name) else {
                report.unknown("unlocated_caller", &name);
                continue;
            };
            let Some((path, _)) = &node.at else {
                report.unknown("unlocated_caller", &name);
                continue;
            };
            let Ok(relative) = Path::new(path).strip_prefix(root) else {
                report.unknown("external_caller", &name);
                continue;
            };
            let link = links.entry(name.clone()).or_insert_with(|| Link {
                file: machine_paths::normalize_separators_path(relative),
                selector: name.clone(),
                evidence: "inferred",
                reason: "transitive_caller",
                distance: depth + 1,
                in_base: false,
                in_candidate: false,
            });
            link.distance = link.distance.min(depth + 1);
            if candidate {
                link.in_candidate = true;
            } else {
                link.in_base = true;
            }
            if depth == 0 {
                link.evidence = "direct";
                link.reason = "calls_changed_function";
            }
            if node.is_test {
                tests.insert(name, link.clone());
            }
        }
    }
}

pub(super) fn analyze(
    root: &Path,
    offline: bool,
    overlay: &mut Overlay,
    index: &SessionIndex,
    limit: usize,
) -> anyhow::Result<Report> {
    let mut report = Report::default();
    if !overlay.report.valid {
        report.unknown("validation_failed", &overlay.report.entry);
    }
    for warning in &index.status.skipped_files {
        report.unknown("skipped_file", &warning.file);
    }
    let base = graph(root, &ON_DISK, offline, &mut overlay.checked, &mut report)?;
    let candidate = graph(
        root,
        &overlay.project.sources(),
        offline,
        &mut overlay.checked,
        &mut report,
    )?;
    for change in std::mem::take(&mut overlay.changes) {
        let mut linked = BTreeMap::new();
        let mut tests = BTreeMap::new();
        for (graph, is_new) in [(&base, false), (&candidate, true)] {
            if graph
                .functions()
                .get(&change.selector)
                .is_some_and(|node| node.is_test)
            {
                let test = tests
                    .entry(change.selector.clone())
                    .or_insert_with(|| Link {
                        selector: change.selector.clone(),
                        file: change.file.clone(),
                        evidence: "direct",
                        reason: "changed_test",
                        distance: 0,
                        in_base: false,
                        in_candidate: false,
                    });
                if is_new {
                    test.in_candidate = true;
                } else {
                    test.in_base = true;
                }
            }
            callers(
                root,
                graph,
                &change.selector,
                limit,
                is_new,
                &mut report,
                &mut linked,
                &mut tests,
            );
        }
        let short = change
            .selector
            .rsplit(['.', ':'])
            .next()
            .unwrap_or_default();
        for symbol in &index.symbols {
            if symbol.kind != SymbolKind::Function
                || !crate::context_query::is_test_symbol(symbol)
                || short.is_empty()
                || !symbol.name.contains(short)
            {
                continue;
            }
            let file = relativize_path(root, Path::new(&symbol.location.file));
            let selector = qualified(
                symbol.module.as_deref().unwrap_or(&file),
                &symbol.full_name(),
            );
            if tests.contains_key(&selector) {
                continue;
            }
            if tests.len() >= limit {
                report.truncated = true;
                report.unknown("truncated", &change.selector);
                break;
            }
            let present = candidate.functions().contains_key(&selector);
            tests.insert(
                selector.clone(),
                Link {
                    selector,
                    file,
                    evidence: "inferred",
                    reason: "test_name_match",
                    distance: 0,
                    in_base: true,
                    in_candidate: present,
                },
            );
        }
        let coverage = if tests.is_empty() {
            report.unknown("no_linked_tests", &change.selector);
            "unknown"
        } else {
            "recommended"
        };
        report.findings.push(Finding {
            change,
            callers: linked.into_values().collect(),
            tests: tests.into_values().collect(),
            test_coverage: coverage,
        });
    }
    report.complete = report.unknowns.is_empty();
    Ok(report)
}
