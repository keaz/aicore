//! `liyana impact`: which functions, tests and contracts a change of one function
//! can reach.
//!
//! The callers come from the type checker, so names are resolved like in a
//! build. Files that the input does not load, such as test files, are checked
//! on their own and added to the same graph.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt::{self, Display};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::ast::{self, Visibility};
use crate::diagnostics::Diagnostic;
use crate::driver::{run_frontend_with_options, FrontendOptions, FrontendOutput};
use crate::ir;
use crate::machine_paths::canonical_machine_path;
use crate::package_loader::{collect_sources, resolve_entry_path, ON_DISK};
use crate::parser;
use crate::project_root::{find_manifest_root, project_dir};
use crate::spec_files::is_spec_file;
use crate::type_names::shown_in;
use crate::typecheck::IndirectUseKind;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ImpactReport {
    pub function: String,
    pub direct_callers: Vec<String>,
    pub transitive_callers: Vec<String>,
    pub affected_tests: Vec<String>,
    pub affected_contracts: Vec<String>,
    /// Whether the lists above hold every caller. When not,
    /// `unknown_callers` says why.
    pub callers_complete: bool,
    pub unknown_callers: Vec<String>,
    pub blast_radius: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImpactError {
    UnknownFunction(String),
    AmbiguousFunction {
        function: String,
        candidates: Vec<String>,
    },
}

impl Display for ImpactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownFunction(function) => write!(f, "unknown function `{function}`"),
            Self::AmbiguousFunction {
                function,
                candidates,
            } => write!(
                f,
                "function `{function}` is ambiguous; use one of: {}",
                candidates.join(", ")
            ),
        }
    }
}

impl Error for ImpactError {}

/// Finds what depends on `requested_function`, which is a name (`area`), a
/// method (`Sq::area`) or one of these after its module (`app.math.area`).
/// `front` is the checked `input`.
pub fn analyze(
    input: &Path,
    options: FrontendOptions,
    front: &FrontendOutput,
    requested_function: &str,
) -> Result<ImpactReport, ImpactError> {
    let selector = requested_function.trim().replace("::", ".");
    let mut graph = Graph::default();
    graph.add(front, None);
    let mut other_files = OtherFiles::find(input, options, front);
    let short_name = selector.rsplit('.').next().unwrap_or_default();
    other_files.load(&mut graph, |text| text.contains(short_name));
    // Each program of a package has a `main`; the one of `input` is meant.
    let entry = front.resolution.entry_module.as_deref();
    let own_main = entry.map_or("main".to_string(), |module| format!("{module}.main"));
    let function = if selector == "main" && graph.functions.contains_key(&own_main) {
        own_main
    } else {
        graph.find(&selector, requested_function)?
    };

    // A file that names none of the affected functions has no callers of them.
    // Values are compared, hashed or dropped without the name of a method.
    let affected = loop {
        let affected = graph.affected_by(&function);
        let nodes = affected.iter().map(|name| &graph.functions[name]);
        let implicit = nodes.clone().any(|node| node.runs_without_name);
        let names = nodes.map(|node| node.short_name().to_string());
        let names = names.collect::<BTreeSet<_>>();
        let has_name = |text: &str| implicit || names.iter().any(|name| text.contains(name));
        if !other_files.load(&mut graph, has_name) {
            break affected;
        }
    };

    let direct_callers = graph.direct_callers(&function);
    let mut transitive_callers = affected.clone();
    transitive_callers.retain(|name| !direct_callers.contains(name) && *name != function);
    if let Some(implementations) = graph.implementations.get(&function) {
        transitive_callers.retain(|name| !implementations.contains(name));
    }
    let select = |matches: fn(&FunctionNode) -> bool| {
        let names = affected.iter();
        let names = names.filter(|name| matches(&graph.functions[*name]));
        names.cloned().collect::<Vec<_>>()
    };
    let affected_tests = select(|node| node.is_test);
    let affected_contracts = select(|node| node.has_contract);
    let unknown_callers = unknown_callers(input, &graph, &affected, &other_files);

    let mut blast_radius = classify_blast_radius(
        direct_callers.len() + transitive_callers.len(),
        affected_tests.len(),
        affected_contracts.len(),
    );
    if !unknown_callers.is_empty() && blast_radius != "large" {
        blast_radius = "unknown";
    }
    Ok(ImpactReport {
        function,
        direct_callers: direct_callers.into_iter().collect(),
        transitive_callers: transitive_callers.into_iter().collect(),
        affected_tests,
        affected_contracts,
        callers_complete: unknown_callers.is_empty(),
        unknown_callers,
        blast_radius: blast_radius.to_string(),
    })
}

/// Functions by the name that the report shows: `app.math.area`,
/// `app.shapes.Sq::area`, `main` in the input without a `module` line, and
/// `tests/math_test.liy::doubles` in another file without one.
#[derive(Default)]
pub(crate) struct Graph {
    functions: BTreeMap<String, FunctionNode>,
    callers: BTreeMap<String, BTreeSet<String>>,
    /// The methods that implement a trait method.
    implementations: BTreeMap<String, BTreeSet<String>>,
}

pub(crate) struct FunctionNode {
    /// The name without the module.
    name: String,
    in_std: bool,
    pub(crate) is_test: bool,
    has_contract: bool,
    is_public: bool,
    /// The file and the start of the function there.
    pub(crate) at: Option<(String, usize)>,
    /// A method of a trait of `std` such as `Eq`, or of `Drop`: operators and
    /// the end of a value run it, and the code there does not name it.
    runs_without_name: bool,
    is_drop: bool,
    /// The functions that use this one as a value.
    value_users: BTreeSet<String>,
}

impl FunctionNode {
    pub(crate) fn may_have_unlisted_callers(&self) -> bool {
        self.runs_without_name || !self.value_users.is_empty()
    }

    fn short_name(&self) -> &str {
        self.name.rsplit("::").next().unwrap_or(&self.name)
    }
}

impl Graph {
    /// The functions by their full names.
    pub(crate) fn functions(&self) -> &BTreeMap<String, FunctionNode> {
        &self.functions
    }

    /// Adds the functions and calls of a checked program. `label` stands for
    /// the module of the functions in a file without a `module` line.
    pub(crate) fn add(&mut self, front: &FrontendOutput, label: Option<&str>) {
        let modules = (front.item_modules.iter().flatten())
            .map(|module| module.join("."))
            .collect::<BTreeSet<_>>();
        let full_name = |module: Option<&str>, name: &str| {
            let name = shown_in(name, module);
            match (module, label) {
                (Some(module), _) => format!("{module}.{name}"),
                (None, Some(label)) => format!("{label}::{name}"),
                (None, None) => name.into_owned(),
            }
        };
        // The checker writes `module::name` and `module::Type::method`.
        let name_of_key = |key: &str| match key.split_once("::") {
            Some((module, name)) if modules.contains(module) => full_name(Some(module), name),
            _ => full_name(None, key),
        };
        let trait_module = |name: &str| {
            let name = name.rsplit(['.', ':']).next().unwrap_or(name);
            let module = &front.resolution.traits.get(name)?.module;
            Some((name.to_string(), module.clone()))
        };
        let trait_method = |name: &str, method: &str| {
            let (name, module) = trait_module(name)?;
            let module = modules.contains(&module).then_some(module.as_str());
            Some(full_name(module, &format!("{name}::{method}")))
        };

        // The full names of the functions and of the methods of traits.
        let mut names = BTreeMap::new();
        for (index, item) in front.ir.items.iter().enumerate() {
            let module = front.item_modules.get(index).cloned().flatten();
            let module = module.map(|module| module.join("."));
            let module = module.as_deref();
            let mut add = |name: &str, function: Option<&ir::Function>| {
                let full = full_name(module, name);
                let mut node = FunctionNode::new(module, &shown_in(name, module), function, label);
                if let Some(function) = function {
                    names.insert(function.symbol, full.clone());
                    let file = canonical_machine_path(Path::new(front.file_of_item(index)));
                    node.at = Some((file, function.span.start));
                    let contracts = &front.ir.trait_contracts;
                    node.has_contract |= contracts.contains_key(&function.symbol);
                }
                self.functions.entry(full.clone()).or_insert(node);
                full
            };
            match item {
                ir::Item::Function(function) => {
                    add(&function.name, Some(function));
                }
                ir::Item::Struct(strukt) if strukt.invariant.is_some() => {
                    add(&format!("{}::invariant", strukt.name), None);
                }
                ir::Item::Trait(def) => {
                    for method in &def.methods {
                        let short = method.name.rsplit("::").next().unwrap_or(&method.name);
                        add(&format!("{}::{short}", def.name), Some(method));
                    }
                }
                ir::Item::Impl(def) => {
                    let implemented = trait_module(&def.trait_name);
                    let (is_drop, of_std) = implemented.map_or((false, false), |(name, module)| {
                        (name == "Drop", is_std_module(&module))
                    });
                    let methods = def.methods.iter();
                    let methods = methods.map(|method| add(&method.name, Some(method)));
                    let methods = methods.collect::<Vec<_>>();
                    for full in methods.into_iter().filter(|_| !def.is_inherent) {
                        let node = self.functions.get_mut(&full).expect("added above");
                        node.runs_without_name = of_std || is_drop;
                        node.is_drop = is_drop;
                        if let Some(declared) = trait_method(&def.trait_name, node.short_name()) {
                            let methods = self.implementations.entry(declared).or_default();
                            methods.insert(full);
                        }
                    }
                }
                ir::Item::Struct(_) | ir::Item::Enum(_) | ir::Item::Effect(_) => {}
            }
        }

        let mut calls = Vec::new();
        for (caller, callees) in &front.typecheck.call_graph {
            let caller = name_of_key(caller);
            calls.extend((callees.iter()).map(|callee| (caller.clone(), name_of_key(callee))));
        }
        for indirect in &front.typecheck.indirect_uses {
            let caller = name_of_key(&indirect.caller);
            match indirect.kind {
                IndirectUseKind::Implicit => calls.push((caller, name_of_key(&indirect.callee))),
                IndirectUseKind::Value => {
                    let callee = name_of_key(&indirect.callee);
                    if let Some(node) = self.functions.get_mut(&callee) {
                        node.value_users.insert(caller.clone());
                    }
                    calls.push((caller, callee));
                }
                // Every implementation can be the one that runs.
                IndirectUseKind::TraitMethod => {
                    let Some(declared) = (indirect.callee.rsplit_once("::"))
                        .and_then(|(name, method)| trait_method(name, method))
                    else {
                        continue;
                    };
                    for method in self.implementations.get(&declared).into_iter().flatten() {
                        calls.push((caller.clone(), method.clone()));
                    }
                    calls.push((caller, declared));
                }
            }
        }
        let of_clauses = self.calls_of_inherited_clauses(front, &names, &calls);
        for (caller, callee) in calls.into_iter().chain(of_clauses) {
            if self.functions.contains_key(&caller) {
                self.callers.entry(callee).or_default().insert(caller);
            }
        }
    }

    /// The calls that the methods of `impl` blocks make when they check the clauses of
    /// their traits. `calls` has them for the trait, and `names` has the full names.
    fn calls_of_inherited_clauses(
        &self,
        front: &FrontendOutput,
        names: &BTreeMap<ir::SymbolId, String>,
        calls: &[(String, String)],
    ) -> Vec<(String, String)> {
        let functions = front.ir.items.iter().filter_map(|item| match item {
            ir::Item::Function(func) if func.default_method.is_function_of_trait() => {
                Some((func.symbol, func))
            }
            _ => None,
        });
        let functions: BTreeMap<_, _> = functions.collect();
        let mut found = Vec::new();
        for (method, inherited) in &front.ir.inherited_contracts {
            // A method that the `impl` leaves out calls the function of the trait.
            let is_written = inherited.for_callers.is_none();
            let contract = inherited.of.and_then(|it| functions.get(&it));
            let (Some(contract), Some(method)) = (contract, names.get(method)) else {
                continue;
            };
            let mut named = BTreeSet::new();
            for clause in contract.requires.iter().chain(&contract.ensures) {
                crate::ownership::visit_expr(clause, &mut |expr| {
                    let ir::ExprKind::Call { symbol, .. } = &expr.kind else {
                        return;
                    };
                    let checked = &front.typecheck;
                    let symbol = symbol.as_ref().or(checked.call_symbols.get(&expr.node));
                    let symbol = symbol.or(checked.dyn_calls.get(&expr.node));
                    if let Some(name) = symbol.and_then(|symbol| names.get(symbol)) {
                        let methods = self.implementations.get(name);
                        named.extend(methods.into_iter().flatten().chain([name]));
                    }
                });
            }
            // The calls of a default body are not calls of the method.
            let is_in_clause = |callee: &String| {
                let node = self.functions.get(callee);
                contract.default_method == ir::DefaultMethod::Contract
                    || named.contains(callee)
                    || node.is_some_and(|node| node.runs_without_name)
            };
            let of_trait = names.get(&contract.symbol);
            let calls = calls.iter().filter(|(caller, callee)| {
                is_written && Some(caller) == of_trait && is_in_clause(callee)
            });
            found.extend(calls.map(|(_, callee)| (method.clone(), callee.clone())));
        }
        found
    }

    /// The function that `selector` (`.` between all parts) names. A function
    /// of the program goes before one of `std`, and an exact name before the
    /// short name of a method.
    fn find(&self, selector: &str, requested: &str) -> Result<String, ImpactError> {
        let readings: [fn(&str, &FunctionNode, &str) -> bool; 3] = [
            |full, _, selector| full.replace("::", ".") == selector,
            |_, node, selector| node.name.replace("::", ".") == selector,
            |_, node, selector| node.short_name() == selector,
        ];
        for in_std in [false, true] {
            for matches in readings {
                let candidates = (self.functions.iter())
                    .filter(|(full, node)| node.in_std == in_std && matches(full, node, selector))
                    .map(|(full, _)| full.clone())
                    .collect::<Vec<_>>();
                match candidates.as_slice() {
                    [] => {}
                    [function] => return Ok(function.clone()),
                    _ => {
                        return Err(ImpactError::AmbiguousFunction {
                            function: requested.to_string(),
                            candidates,
                        })
                    }
                }
            }
        }
        Err(ImpactError::UnknownFunction(requested.to_string()))
    }

    /// The callers of `function`. A trait method also has the callers of its
    /// implementations.
    pub(crate) fn direct_callers(&self, function: &str) -> BTreeSet<String> {
        let implementations = self.implementations.get(function).into_iter().flatten();
        std::iter::once(function)
            .chain(implementations.map(String::as_str))
            .filter_map(|name| self.callers.get(name))
            .flatten()
            .cloned()
            .collect()
    }

    /// `function`, its callers, their callers and so on.
    pub(crate) fn affected_by(&self, function: &str) -> BTreeSet<String> {
        let mut affected = BTreeSet::from([function.to_string()]);
        let implementations = self.implementations.get(function).into_iter().flatten();
        affected.extend(implementations.cloned());
        let mut queue = affected.iter().cloned().collect::<Vec<_>>();
        while let Some(name) = queue.pop() {
            for caller in self.callers.get(&name).into_iter().flatten() {
                if affected.insert(caller.clone()) {
                    queue.push(caller.clone());
                }
            }
        }
        affected
    }
}

impl FunctionNode {
    fn new(
        module: Option<&str>,
        name: &str,
        function: Option<&ir::Function>,
        label: Option<&str>,
    ) -> Self {
        let has_attribute = |name: &str| {
            function.is_some_and(|function| function.attrs.iter().any(|attr| attr.name == name))
        };
        let is_test = has_attribute("test")
            || has_attribute("property")
            || name.starts_with("test_")
            || name.ends_with("_test")
            || module.is_some_and(module_is_test_like)
            // `liyana test` runs the `main` function of these files.
            || name == "main" && label.is_some_and(|label| has_directory(label, "run-pass"));
        Self {
            name: name.to_string(),
            in_std: module.is_some_and(is_std_module),
            is_test,
            has_contract: function
                .is_none_or(|function| function.requires.is_some() || function.ensures.is_some()),
            is_public: function.is_some_and(|function| function.visibility == Visibility::Public),
            at: None,
            runs_without_name: false,
            is_drop: false,
            value_users: BTreeSet::new(),
        }
    }
}

/// The files of the package that the input does not load.
struct OtherFiles {
    root: PathBuf,
    options: FrontendOptions,
    files: Vec<(PathBuf, String)>,
    /// Files with errors that can hide calls.
    broken: Vec<String>,
}

impl OtherFiles {
    fn find(input: &Path, options: FrontendOptions, front: &FrontendOutput) -> Self {
        let mut paths = Vec::new();
        let root = find_manifest_root(input);
        if let Some(root) = &root {
            collect_sources(project_dir(root), &mut paths);
        }
        let root = root.unwrap_or_default();
        let loaded = loaded_files(front);
        // The other fixtures of `liyana test` hold programs that do not run. A
        // directory with an own `liyana.toml` is another package.
        paths.retain(|path| {
            let label = path.to_string_lossy();
            !has_directory(&label, "compile-fail")
                && !has_directory(&label, "golden")
                && !loaded.contains(&canonical_machine_path(path))
                && find_manifest_root(path).as_deref() == Some(project_dir(&root))
        });
        let files = paths.into_iter();
        let files = files.filter_map(|path| Some((path.clone(), fs::read_to_string(path).ok()?)));
        let files = files.filter(|(_, text)| !is_spec_file(text));
        Self {
            files: files.collect(),
            root,
            options,
            broken: Vec::new(),
        }
    }

    /// Checks the files whose text `matches` and adds them to the graph.
    /// Returns whether there were such files.
    fn load(&mut self, graph: &mut Graph, matches: impl Fn(&str) -> bool) -> bool {
        let files = std::mem::take(&mut self.files);
        let (selected, rest) = files
            .into_iter()
            .partition::<Vec<_>, _>(|(_, text)| matches(text));
        self.files = rest;
        let any = !selected.is_empty();
        let mut loaded = BTreeSet::new();
        for (path, _) in selected {
            if loaded.contains(&canonical_machine_path(&path)) {
                continue;
            }
            let label = path.strip_prefix(project_dir(&self.root)).unwrap_or(&path);
            let label = label.to_string_lossy().replace('\\', "/");
            let Ok(front) = run_frontend_with_options(&path, self.options) else {
                self.broken.push(label);
                continue;
            };
            if front.diagnostics.iter().any(hides_calls) {
                self.broken.push(label.clone());
            }
            graph.add(&front, Some(&label));
            loaded.extend(loaded_files(&front));
        }
        self.files
            .retain(|(path, _)| !loaded.contains(&canonical_machine_path(path)));
        any
    }
}

fn loaded_files(front: &FrontendOutput) -> BTreeSet<String> {
    let files = front.module_files.values().chain([&front.file]);
    files
        .map(|file| canonical_machine_path(Path::new(file)))
        .collect()
}

/// Whether the checker can have missed calls because of this error. A missing effect
/// hides none.
fn hides_calls(diagnostic: &Diagnostic) -> bool {
    diagnostic.is_error() && !matches!(diagnostic.code.as_str(), "E2001" | "E2009")
}

/// The reasons why the callers of the affected functions can be incomplete.
fn unknown_callers(
    input: &Path,
    graph: &Graph,
    affected: &BTreeSet<String>,
    other_files: &OtherFiles,
) -> Vec<String> {
    let mut reasons = Vec::new();
    let mut public = Vec::new();
    for name in affected {
        let node = &graph.functions[name];
        if node.is_drop {
            reasons.push(format!(
                "`{name}` runs where a value ends; these places are not listed"
            ));
        }
        if !node.value_users.is_empty() {
            let users = node.value_users.iter().cloned().collect::<Vec<_>>();
            reasons.push(format!(
                "`{name}` is used as a value in {}; calls of the value are not listed",
                users.join(", ")
            ));
        }
        if node.is_public && !node.in_std {
            public.push(name.as_str());
        }
    }
    if !public.is_empty() && is_library(input) {
        reasons.push(format!(
            "the package has no `main` function; other packages can call its public functions: {}",
            public.join(", ")
        ));
    }
    let broken = other_files.broken.iter();
    reasons.extend(broken.map(|file| format!("`{file}` has errors; its calls can be missing")));
    reasons
}

/// Whether the entry file of the package, or the input outside of a package,
/// has no `main` function.
fn is_library(input: &Path) -> bool {
    let entry = match find_manifest_root(input) {
        Some(root) => resolve_entry_path(project_dir(&root), &ON_DISK).ok(),
        None => resolve_entry_path(input, &ON_DISK).ok(),
    };
    let Some(source) = entry.and_then(|entry| fs::read_to_string(entry).ok()) else {
        return true;
    };
    let (program, _) = parser::parse(&source, "entry");
    !program.is_some_and(|program| {
        let is_main =
            |item: &ast::Item| matches!(item, ast::Item::Function(function) if function.name == "main");
        program.items.iter().any(is_main)
    })
}

fn is_std_module(module: &str) -> bool {
    module == "std" || module.starts_with("std.")
}

fn module_is_test_like(module: &str) -> bool {
    module
        .split('.')
        .any(|segment| matches!(segment, "test" | "tests" | "spec" | "specs" | "harness"))
}

fn has_directory(path: &str, name: &str) -> bool {
    path.split(['/', '\\']).any(|part| part == name)
}

fn classify_blast_radius(
    caller_count: usize,
    affected_tests_count: usize,
    affected_contracts_count: usize,
) -> &'static str {
    let untested_impact_zone = caller_count > 0 && affected_tests_count == 0;
    if untested_impact_zone {
        return "large";
    }

    let score = caller_count + affected_contracts_count;
    if score <= 2 {
        "small"
    } else if score <= 6 {
        "medium"
    } else {
        "large"
    }
}
