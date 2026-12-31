mod refusals;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::Context;
use serde::Serialize;

use crate::ast::{decode_internal_const, decode_internal_type_alias, BinOp, UnaryOp};
use crate::codegen::divisor_facts::collect_bound_names_in_block;
use crate::diagnostics::Diagnostic;
use crate::driver::{has_errors, run_frontend_with_sources, FrontendOptions, FrontendOutput};
use crate::formatter::ContractPrinter;
use crate::ir::{self, Block, Expr, ExprKind, Function, Item, Stmt};
use crate::ir_builder;
use crate::machine_paths::canonical_machine_path_buf;
use crate::ownership::visit_expr;
use crate::package_loader::Sources;
use crate::totality::{for_each_child, Child};
use crate::type_names::shown_in;
use refusals::Callees;

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct SuggestContractsResponse {
    pub suggestions: Vec<FunctionContractSuggestion>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FunctionContractSuggestion {
    pub function: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    pub suggested_requires: Vec<ContractClauseSuggestion>,
    pub suggested_ensures: Vec<ContractClauseSuggestion>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ContractClauseSuggestion {
    pub expr: String,
    pub confidence: f64,
    pub reason: String,
}

#[derive(Default)]
struct ClauseAccumulator {
    by_expr: BTreeMap<String, ClauseEvidence>,
}

#[derive(Default)]
struct ClauseEvidence {
    confidence: f64,
    reasons: BTreeSet<String>,
}

struct FunctionEntry<'a> {
    name: String,
    module: Option<String>,
    function: &'a Function,
    /// The function as the checker changed it.
    checked: &'a Function,
}

/// A value that the function returns.
enum Returned<'a> {
    Expr(&'a Expr),
    Unit,
    /// `?` returns an error that no expression of the function shows.
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ClauseKind {
    Requires,
    Ensures,
}

/// A clause with its place in the program.
#[derive(Clone)]
struct Candidate {
    kind: ClauseKind,
    /// The index of the function in the list of the functions.
    function: usize,
    file: String,
    /// The start of the body, because the clauses are before it.
    offset: usize,
    clause: ContractClauseSuggestion,
}

impl Candidate {
    fn text(&self) -> String {
        let keyword = match self.kind {
            ClauseKind::Requires => "requires",
            ClauseKind::Ensures => "ensures",
        };
        format!("{keyword} {} ", self.clause.expr)
    }
}

/// The functions of the package that get a suggestion. `front` is the program at
/// `front.file`, and it has no errors.
///
/// The compiler accepts the program with all the clauses. So no clause calls a
/// function with effects or compares values without `==`.
pub fn analyze(
    front: &FrontendOutput,
    options: FrontendOptions,
) -> anyhow::Result<SuggestContractsResponse> {
    // The IR of `front` has what the checker changed in expressions.
    let program = ir_builder::build(&front.ast);
    let mut functions = collect_functions(front, &program);
    functions.sort_by(|left, right| (&left.name, &left.module).cmp(&(&right.name, &right.module)));

    let mut printer = ContractPrinter::new(&program);
    let types = program.types.iter();
    let changeable = types.filter(|it| it.repr.starts_with("RefMut["));
    let changeable: BTreeSet<_> = changeable.map(|it| it.id).collect();
    let callees = Callees::new(front);
    let mut candidates = Vec::new();
    for (index, entry) in functions.iter().enumerate() {
        let module = entry.module.as_ref();
        let file = module.and_then(|module| front.module_files.get(module));
        for (kind, clause) in clauses_of(entry, &callees, &changeable, &mut printer) {
            candidates.push(Candidate {
                kind,
                function: index,
                file: file.unwrap_or(&front.file).clone(),
                offset: entry.function.body.span.start,
                clause,
            });
        }
    }

    let mut suggestions: BTreeMap<usize, FunctionContractSuggestion> = BTreeMap::new();
    for candidate in accepted(front, options, candidates)? {
        let entry = &functions[candidate.function];
        let suggestion =
            suggestions
                .entry(candidate.function)
                .or_insert_with(|| FunctionContractSuggestion {
                    function: entry.name.clone(),
                    module: entry.module.clone(),
                    suggested_requires: Vec::new(),
                    suggested_ensures: Vec::new(),
                });
        let clauses = match candidate.kind {
            ClauseKind::Requires => &mut suggestion.suggested_requires,
            ClauseKind::Ensures => &mut suggestion.suggested_ensures,
        };
        clauses.push(candidate.clause);
    }
    Ok(SuggestContractsResponse {
        suggestions: suggestions.into_values().collect(),
    })
}

/// The candidates that the compiler accepts, in the same order.
fn accepted(
    front: &FrontendOutput,
    options: FrontendOptions,
    mut candidates: Vec<Candidate>,
) -> anyhow::Result<Vec<Candidate>> {
    while !candidates.is_empty() {
        let (places, errors) = errors_with(front, options, &candidates)?;
        if errors.is_empty() {
            break;
        }
        let is_refused = |index: usize| {
            let (start, end) = places[index];
            let mut spans = errors.iter().flat_map(|error| &error.spans);
            spans.any(|span| {
                span.file == candidates[index].file && start <= span.start && span.start < end
            })
        };
        let refused: Vec<bool> = (0..candidates.len()).map(is_refused).collect();
        if !refused.contains(&true) {
            // The error is at another place, for example in the body.
            if candidates.len() == 1 {
                return Ok(Vec::new());
            }
            let rest = candidates.split_off(candidates.len() / 2);
            let mut found = accepted(front, options, candidates)?;
            found.extend(accepted(front, options, rest)?);
            return Ok(found);
        }
        let mut refused = refused.into_iter();
        candidates.retain(|_| !refused.next().unwrap_or(false));
    }
    Ok(candidates)
}

/// The start and the end of each clause in the changed text of its file.
type ClausePlaces = Vec<(usize, usize)>;

/// Compiles the program with the clauses.
fn errors_with(
    front: &FrontendOutput,
    options: FrontendOptions,
    candidates: &[Candidate],
) -> anyhow::Result<(ClausePlaces, Vec<Diagnostic>)> {
    let clauses = candidates
        .iter()
        .map(|it| (it.file.as_str(), it.offset, it.text()));
    let (places, sources) = sources_with(&clauses.collect::<Vec<_>>())?;
    let changed = run_frontend_with_sources(Path::new(&front.file), options, &sources)?;
    let mut errors = changed.diagnostics;
    errors.retain(|diagnostic| has_errors(std::slice::from_ref(diagnostic)));
    Ok((places, errors))
}

/// The text of the changed files with `clauses`. Each clause comes with its file and with
/// its place in the text on the disk.
pub(crate) fn sources_with(
    clauses: &[(&str, usize, String)],
) -> anyhow::Result<(ClausePlaces, Sources)> {
    let mut order: Vec<usize> = (0..clauses.len()).collect();
    order.sort_by_key(|index| clauses[*index].1);
    let mut places = vec![(0, 0); clauses.len()];
    let mut texts: BTreeMap<&str, String> = BTreeMap::new();
    let mut added: BTreeMap<&str, usize> = BTreeMap::new();
    for index in order {
        let (file, offset, clause) = &clauses[index];
        if !texts.contains_key(file) {
            let text =
                fs::read_to_string(file).with_context(|| format!("failed to read {file}"))?;
            texts.insert(file, text);
        }
        let text = texts.get_mut(file).expect("inserted");
        let added = added.entry(file).or_default();
        let start = offset + *added;
        text.insert_str(start, clause);
        *added += clause.len();
        places[index] = (start, start + clause.len());
    }
    let texts = texts.into_iter();
    let sources = texts
        .map(|(file, text)| (canonical_machine_path_buf(Path::new(file)), text))
        .collect();
    Ok((places, sources))
}

pub fn format_text(response: &SuggestContractsResponse) -> String {
    let mut lines = Vec::new();

    for suggestion in &response.suggestions {
        let module = suggestion.module.iter();
        let module = module.map(|module| format!(" (module {module})"));
        let module = module.collect::<String>();
        lines.push(format!("function {}{module}", suggestion.function));
        lines.push("  requires:".to_string());
        append_clause_lines(&mut lines, &suggestion.suggested_requires);
        lines.push("  ensures:".to_string());
        append_clause_lines(&mut lines, &suggestion.suggested_ensures);
        lines.push(String::new());
    }

    if response.suggestions.is_empty() {
        "suggest-contracts: no contract suggestions".to_string()
    } else {
        while matches!(lines.last(), Some(last) if last.is_empty()) {
            lines.pop();
        }
        lines.join("\n")
    }
}

fn append_clause_lines(lines: &mut Vec<String>, clauses: &[ContractClauseSuggestion]) {
    if clauses.is_empty() {
        lines.push("    - (none)".to_string());
        return;
    }

    for clause in clauses {
        lines.push(format!(
            "    - {} [confidence={:.2}] ({})",
            clause.expr, clause.confidence, clause.reason
        ));
    }
}

fn collect_functions<'a>(
    front: &'a FrontendOutput,
    program: &'a ir::Program,
) -> Vec<FunctionEntry<'a>> {
    let mut functions = Vec::new();
    for (index, module) in front.package_items() {
        match &program.items[index] {
            Item::Function(function) => {
                if decode_internal_type_alias(&function.name).is_some()
                    || decode_internal_const(&function.name).is_some()
                {
                    continue;
                }
                let Item::Function(checked) = &front.ir.items[index] else {
                    continue;
                };
                functions.push(FunctionEntry {
                    name: function.name.clone(),
                    module,
                    function,
                    checked,
                });
            }
            // The bodies suggest the clauses, and a method of a trait has none.
            Item::Struct(_) | Item::Enum(_) | Item::Trait(_) | Item::Effect(_) => {}
            Item::Impl(def) => {
                // The IR of `front` has the name with the type: `Money::eq`.
                let Item::Impl(checked) = &front.ir.items[index] else {
                    continue;
                };
                for (method, checked) in def.methods.iter().zip(&checked.methods) {
                    functions.push(FunctionEntry {
                        name: shown_in(&checked.name, module.as_deref()).into_owned(),
                        module: module.clone(),
                        function: method,
                        checked,
                    });
                }
            }
        }
    }
    functions.retain(|entry| !entry.function.is_extern && !entry.function.is_intrinsic);
    functions
}

/// `changeable` are the types that give access to the value of the caller.
fn clauses_of(
    entry: &FunctionEntry,
    callees: &Callees,
    changeable: &BTreeSet<ir::TypeId>,
    printer: &mut ContractPrinter,
) -> Vec<(ClauseKind, ContractClauseSuggestion)> {
    let function = entry.function;
    let params = function.params.iter();
    let references = params.filter(|it| it.mutable_receiver || changeable.contains(&it.ty));
    let mut analysis = Analysis {
        references: references.map(|it| it.name.as_str()).collect(),
        params: function.params.iter().map(|it| it.name.as_str()).collect(),
        changed: BTreeSet::new(),
        printer,
        requires: ClauseAccumulator::default(),
        ensures: ClauseAccumulator::default(),
    };
    collect_bound_names_in_block(&function.body, &mut analysis.changed);
    let needed = refusals::needed(callees, entry.checked, function, &analysis.references);
    for needed in needed {
        let failure = needed.failure;
        analysis.condition(&needed.condition, failure.confidence(), failure.reason());
    }
    analysis.postcondition(function);

    let written = |contract: &Option<Expr>, printer: &mut ContractPrinter| {
        let mut texts = BTreeSet::new();
        let mut rest: Vec<&Expr> = contract.iter().collect();
        while let Some(expr) = rest.pop() {
            texts.insert(printer.print(expr));
            if let ExprKind::Binary {
                op: BinOp::And,
                lhs,
                rhs,
            } = &expr.kind
            {
                rest.extend([&**lhs, &**rhs]);
            }
        }
        texts
    };
    let requires = written(&function.requires, analysis.printer);
    let ensures = written(&function.ensures, analysis.printer);
    let requires = analysis.requires.into_suggestions(&requires);
    let ensures = analysis.ensures.into_suggestions(&ensures);
    let requires = requires.map(|clause| (ClauseKind::Requires, clause));
    let ensures = ensures.map(|clause| (ClauseKind::Ensures, clause));
    requires.chain(ensures).collect()
}

impl ClauseAccumulator {
    fn add(&mut self, expr: String, confidence: f64, reason: &str) {
        let confidence = normalize_confidence(confidence);
        let entry = self.by_expr.entry(expr).or_default();
        if confidence > entry.confidence {
            entry.confidence = confidence;
        }
        entry.reasons.insert(reason.to_string());
    }

    /// The clauses without the `written` ones that the function has.
    fn into_suggestions(
        self,
        written: &BTreeSet<String>,
    ) -> impl Iterator<Item = ContractClauseSuggestion> + '_ {
        let clauses = self.by_expr.into_iter();
        let clauses = clauses.filter(|(expr, _)| !written.contains(expr));
        clauses.map(|(expr, evidence)| ContractClauseSuggestion {
            expr,
            confidence: evidence.confidence,
            reason: evidence.reasons.into_iter().collect::<Vec<_>>().join("; "),
        })
    }
}

/// Finds the clauses for one function.
struct Analysis<'a, 'p> {
    params: BTreeSet<&'a str>,
    /// The names that the body declares or assigns. Such a name does not have the
    /// value of the argument, for example after `let x = x + 1;`.
    changed: BTreeSet<String>,
    /// The parameters that a call can change for the caller, such as `&mut self`.
    references: BTreeSet<&'a str>,
    printer: &'p mut ContractPrinter,
    requires: ClauseAccumulator,
    ensures: ClauseAccumulator,
}

impl<'a> Analysis<'a, '_> {
    fn condition(&mut self, expr: &Expr, confidence: f64, reason: &str) {
        match &expr.kind {
            ExprKind::Binary {
                op: BinOp::And,
                lhs,
                rhs,
            } => {
                self.condition(lhs, confidence, reason);
                self.condition(rhs, confidence, reason);
            }
            ExprKind::Binary { op: BinOp::Or, .. } => {
                self.single_condition(expr, confidence * 0.6, reason)
            }
            _ if is_condition_shape(expr) => self.single_condition(expr, confidence, reason),
            _ => {}
        }
    }

    fn single_condition(&mut self, expr: &Expr, confidence: f64, reason: &str) {
        let mut names = BTreeSet::new();
        collect_names(expr, &mut names);
        let has_param = names.iter().any(|name| self.params.contains(name));
        if has_param && self.is_visible(expr) {
            let text = self.printer.print(expr);
            self.requires.add(text, confidence, reason);
        }
    }

    /// Whether `expr` has the same value in a contract as in the body, as far as
    /// the names tell. The compiler finds the names that a contract cannot use.
    fn is_visible(&self, expr: &Expr) -> bool {
        let mut names = BTreeSet::new();
        collect_names(expr, &mut names);
        !names.iter().any(|name| self.changed.contains(*name))
            && !self.can_change_argument(expr)
            && is_plain(expr)
    }

    /// Whether `expr` has a call that gets a mutable reference. A contract must not
    /// do that again.
    fn can_change_argument(&self, expr: &Expr) -> bool {
        let mut found = false;
        visit_expr(expr, &mut |expr| {
            let mut names = BTreeSet::new();
            if let ExprKind::Call { .. } = expr.kind {
                collect_names(expr, &mut names);
            }
            found |= !names.is_disjoint(&self.references);
        });
        found
    }

    fn postcondition(&mut self, function: &'a Function) {
        let mut returned = Vec::new();
        returned_by_block(&function.body, &mut returned);
        if let Some(tail) = &function.body.tail {
            returned.push(Returned::Expr(tail));
        }

        let mut found: Option<(String, f64, String)> = None;
        for returned in returned {
            let Some(evidence) = self.evidence(returned) else {
                return;
            };
            if found.as_ref().is_some_and(|(text, ..)| *text != evidence.0) {
                return;
            }
            found = Some(evidence);
        }
        if let Some((text, confidence, reason)) = found {
            self.ensures.add(text, confidence, &reason);
        }
    }

    fn evidence(&mut self, returned: Returned) -> Option<(String, f64, String)> {
        let expr = match returned {
            Returned::Error => return None,
            Returned::Unit => {
                let reason = "function returns unit on all observed paths";
                return Some(("result == ()".to_string(), 0.92, reason.to_string()));
            }
            Returned::Expr(expr) => expr,
        };
        let mut names = BTreeSet::new();
        collect_names(expr, &mut names);
        // In a postcondition, `result` is the returned value.
        if names.contains("result") || !self.is_visible(expr) {
            return None;
        }
        let (confidence, reason) = match &expr.kind {
            ExprKind::Int(..)
            | ExprKind::Float(..)
            | ExprKind::Bool(_)
            | ExprKind::Char(_)
            | ExprKind::String(_)
            | ExprKind::Unit => (
                0.92,
                "function returns this literal on all observed paths".to_string(),
            ),
            ExprKind::Var(name) if self.params.contains(name.as_str()) => (
                0.88,
                format!("function returns parameter `{name}` on all observed paths"),
            ),
            _ => (
                0.72,
                "function returns the same parameter-derived expression on all observed paths"
                    .to_string(),
            ),
        };
        let text = self.printer.print_result(expr);
        Some((text, confidence, reason))
    }
}

fn returned_by_block<'a>(block: &'a Block, out: &mut Vec<Returned<'a>>) {
    for stmt in &block.stmts {
        match stmt {
            Stmt::Return { expr, .. } => out.push(match expr {
                Some(expr) => Returned::Expr(expr),
                None => Returned::Unit,
            }),
            Stmt::Let { expr, .. }
            | Stmt::Expr { expr, .. }
            | Stmt::Assign { expr, .. }
            | Stmt::Assert { expr, .. } => returned_by_expr(expr, out),
        }
    }
    if let Some(tail) = &block.tail {
        returned_by_expr(tail, out);
    }
}

fn returned_by_expr<'a>(expr: &'a Expr, out: &mut Vec<Returned<'a>>) {
    match &expr.kind {
        ExprKind::Return { expr } => out.push(match expr {
            Some(expr) => Returned::Expr(expr),
            None => Returned::Unit,
        }),
        ExprKind::Try { .. } => out.push(Returned::Error),
        // A `return` in a closure leaves only the closure.
        ExprKind::Closure { .. } => return,
        _ => {}
    }
    for_each_child(expr, &mut |child| match child {
        Child::Expr(expr) => returned_by_expr(expr, out),
        Child::Block(block) => returned_by_block(block, out),
    });
}

fn collect_names<'a>(expr: &'a Expr, out: &mut BTreeSet<&'a str>) {
    if let ExprKind::Var(name) = &expr.kind {
        out.insert(name);
    }
    for_each_child(expr, &mut |child| {
        if let Child::Expr(expr) = child {
            collect_names(expr, out);
        }
    });
}

/// Whether `expr` has no block, and nothing that leaves the function.
fn is_plain(expr: &Expr) -> bool {
    let mut plain = true;
    visit_expr(expr, &mut |expr| {
        plain &= !matches!(
            expr.kind,
            ExprKind::If { .. }
                | ExprKind::While { .. }
                | ExprKind::Loop { .. }
                | ExprKind::Match { .. }
                | ExprKind::Closure { .. }
                | ExprKind::Break { .. }
                | ExprKind::Return { .. }
                | ExprKind::Continue { .. }
                | ExprKind::Await { .. }
                | ExprKind::Try { .. }
                | ExprKind::UnsafeBlock { .. }
                | ExprKind::Block { .. }
        );
    });
    plain
}

fn is_condition_shape(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Binary { op, .. } => matches!(
            op,
            BinOp::Eq
                | BinOp::Ne
                | BinOp::Lt
                | BinOp::Le
                | BinOp::Gt
                | BinOp::Ge
                | BinOp::And
                | BinOp::Or
        ),
        ExprKind::Unary { op, .. } => matches!(op, UnaryOp::Not),
        ExprKind::Var(_) | ExprKind::Call { .. } | ExprKind::FieldAccess { .. } => true,
        _ => false,
    }
}

fn normalize_confidence(value: f64) -> f64 {
    (value.clamp(0.0, 1.0) * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use crate::driver::{has_errors, run_frontend_with_options, FrontendOptions};
    use crate::suggest_contracts::{analyze, format_text};

    #[test]
    fn suggest_contracts_infers_guards_and_parameter_postconditions() {
        let project = tempdir().expect("temp project");
        let source_path = project.path().join("main.liy");
        fs::write(
            &source_path,
            concat!(
                "module suggest.contracts;\n",
                "import std.io;\n",
                "fn bounded(i: Int, n: Int) -> Option[Int] {\n",
                "    if i >= 0 && i < n {\n",
                "        Some(i)\n",
                "    } else {\n",
                "        None\n",
                "    }\n",
                "}\n",
                "fn passthrough[T](x: T) -> T effects { io } capabilities { io } {\n",
                "    print_int(1);\n",
                "    x\n",
                "}\n",
            ),
        )
        .expect("write source");

        let front = run_frontend_with_options(&source_path, FrontendOptions { offline: false })
            .expect("frontend");
        let first = analyze(&front, FrontendOptions::default()).expect("suggestions");
        let second = analyze(&front, FrontendOptions::default()).expect("suggestions");
        assert_eq!(first, second, "suggestions must be deterministic");

        let bounded = first
            .suggestions
            .iter()
            .find(|entry| entry.function == "bounded")
            .expect("bounded suggestion");
        let requires = bounded
            .suggested_requires
            .iter()
            .map(|clause| clause.expr.as_str())
            .collect::<Vec<_>>();
        assert!(requires.contains(&"i >= 0"));
        assert!(requires.contains(&"i < n"));

        let passthrough = first
            .suggestions
            .iter()
            .find(|entry| entry.function == "passthrough")
            .expect("passthrough suggestion");
        assert_eq!(passthrough.suggested_ensures.len(), 1);
        assert_eq!(passthrough.suggested_ensures[0].expr, "result == x");

        for suggestion in &first.suggestions {
            for clause in suggestion
                .suggested_requires
                .iter()
                .chain(suggestion.suggested_ensures.iter())
            {
                assert!(
                    (0.0..=1.0).contains(&clause.confidence),
                    "confidence must be within [0,1]: {clause:?}"
                );
            }
        }
    }

    /// The clauses for the function `f` in `source`.
    fn clauses(source: &str) -> Vec<String> {
        let project = tempdir().expect("temp project");
        let path = project.path().join("main.liy");
        let head = "module app.main;\nimport std.io;\nimport std.vec;\n\
                    import std.panic;\nimport std.testing;\n\
                    struct P { n: Int }\nfn plus(n: Int) -> Int { n + 1 }\n\
                    fn main() -> Int { 0 }\n";
        fs::write(&path, format!("{head}{source}\n")).expect("write source");
        let options = FrontendOptions::default();
        let front = run_frontend_with_options(&path, options).expect("frontend");
        assert!(!has_errors(&front.diagnostics), "{:#?}", front.diagnostics);
        let found = analyze(&front, options).expect("suggestions").suggestions;
        let is_f = |name: &str| name == "f" || name.ends_with("::f");
        let mut found = found.into_iter().filter(|it| is_f(&it.function));
        let Some(found) = found.next() else {
            return Vec::new();
        };
        let requires = found.suggested_requires.iter();
        let requires = requires.map(|it| format!("requires {}", it.expr));
        let ensures = found.suggested_ensures.iter();
        let ensures = ensures.map(|it| format!("ensures {}", it.expr));
        requires.chain(ensures).collect()
    }

    #[test]
    fn the_compiler_accepts_every_suggestion() {
        for (source, expected) in [
            // The operators and the literals look as in the source.
            (
                "fn f(n: Int) -> Bool { n % 2 == 0 }",
                "result == (n % 2 == 0)",
            ),
            (
                "fn f(n: Int) -> Int { n ^ n * 17 }",
                "result == (n ^ n * 17)",
            ),
            (
                "fn f(a: Int, b: Int) -> (Int, Int) { (b, a) }",
                "result == (b, a)",
            ),
            ("fn f(v: Vec[Int]) -> Int { v[0] }", "result == v[0]"),
            ("fn f(n: Int) -> Vec[Int] { [n, 1] }", "result == [n, 1]"),
            ("fn f(n: UInt8) -> Int { n as Int }", "result == n as Int"),
            ("fn f(n: Int) -> P { P { n: n } }", "result == (P {n: n})"),
            ("fn f(n: Int) -> Int { plus(n) }", "result == plus(n)"),
        ] {
            let expected = [format!("ensures {expected}")];
            assert_eq!(clauses(source), expected, "{source}");
        }
        for source in [
            // A function with effects, a value without `==`, and a loose name.
            "fn f(n: Int) -> () effects { io } capabilities { io } { print_int(n) }",
            "fn f(g: Fn(Int) -> Int) -> Fn(Int) -> Int { g }",
            "fn f(n: Int) -> Int { let m = n; m }",
        ] {
            assert_eq!(clauses(source), [""; 0], "{source}");
        }
    }

    #[test]
    fn a_suggestion_is_about_the_arguments() {
        for (source, expected) in [
            ("fn f(n: Int) -> Int { let n = n + 1; n }", vec![]),
            ("fn f(n: Int) -> Int { let n = n - 1; if n > 0 { 1 } else { 2 } }", vec![]),
            ("fn f(o: Option[Int], n: Int) -> Int { match o { Some(n) => n, None => n }; n }", vec![]),
            // The error of `?` is another result.
            ("fn f(o: Option[Int], n: Int) -> Option[Int] { let m = o?; Some(n) }", vec![]),
            // The `return` of a closure is not one of the function.
            (
                "fn f(n: Int) -> Int { let g = || -> Int { return 1; }; g(); n }",
                vec!["ensures result == n"],
            ),
            // A contract must not do the change again.
            ("impl P { fn f(&mut self) -> Int { self.add() }\n\
              fn add(&mut self) -> Int { self.n += 1; self.n } }", vec![]),
            (
                "impl P { fn f(&mut self, n: Int) -> Bool { if n > self.max() { false } else { n < 9 } }\n\
                 fn max(self) -> Int { 5 } }",
                vec![],
            ),
            (
                "impl P { fn f(self, n: Int) -> Int effects { panic } { assert(n > self.max()); 1 }\n\
                 fn max(self) -> Int { 5 } }",
                vec!["requires n > self.max()", "ensures result == 1"],
            ),
            // The function has two of the clauses.
            (
                "fn f(n: Int) -> Option[Int] requires n > 0 && n < 9 {\n\
                 if n > 0 && n < 9 && n != 5 { Some(n) } else { None } }",
                vec!["requires n != 5"],
            ),
        ] {
            assert_eq!(clauses(source), expected, "{source}");
        }
    }

    #[test]
    fn a_function_needs_what_it_fails_without() {
        let head = "fn f(n: Int, m: Int, b: Bool, x: Float) -> ";
        for (rest, expected) in [
            // A condition that only selects a case is no precondition.
            ("Int { if n > 0 { 1 } else { m } }", vec![]),
            ("Int { let mut i = 0; while i < n { i += 1; }; i }", vec![]),
            ("Int { match n { 1 if m > 2 => 1, _ => m } }", vec![]),
            ("Result[Int, Int] { match n { k if k > 2 => Err(1), _ => Ok(m) } }", vec![]),
            // The end of the function, `return`, and each way to write `else`.
            ("Result[Int, Int] { if n > 2 { return Err(1); }; Ok(n) }", vec!["n <= 2"]),
            ("Result[Int, Int] { if n > 2 { return Err(1); } Ok(n) }", vec!["n <= 2"]),
            ("Result[Int, Int] { if n > 2 { Err(1) } else { Ok(n) } }", vec!["n <= 2"]),
            ("Result[Int, Int] { return if n == 2 { Err(1) } else { Ok(n) }; }", vec!["n != 2"]),
            ("Option[Int] { if n > 2 { Some(n) } else { let k = n; None } }", vec!["n > 2"]),
            ("Option[Int] { if n > 2 { None } else if m > 3 { None } else { Some(n) } }", vec!["m <= 3", "n <= 2"]),
            ("Option[Int] { let k = if n < 0 { return None; } else { n + 1 }; Some(k) }", vec!["n >= 0"]),
            // Each way in the branch fails.
            ("Result[Int, Int] { if n > 2 { if b { return Err(1); } else { return Err(2); } }; Ok(n) }", vec!["n <= 2"]),
            ("Result[Int, Int] { if n > 2 { if b { return Err(1); }; }; Ok(n) }", vec![]),
            ("Result[Int, Int] { if n > 2 { match m { 1 => Err(1), _ => Err(2) } } else { Ok(n) } }", vec!["n <= 2"]),
            ("Result[Int, Int] { if n > 2 { match m { 1 => Err(1), _ => Ok(2) } } else { Ok(n) } }", vec![]),
            ("Result[Int, Int] { if n > 2 { Err(1) } else { Err(2) } }", vec![]),
            // Panics.
            ("Int effects { panic } { if n > 2 { panic(\"no\"); }; m }", vec!["n <= 2"]),
            ("Int effects { panic } { if n > 2 { m } else { unreachable(\"no\") } }", vec!["n > 2"]),
            ("Int effects { panic } { if n > 2 { let panic = |s: String| -> Int { 1 }; panic(\"no\"); }; m }", vec![]),
            // The opposite of each condition.
            ("Option[Int] { if n > 2 || m <= 3 { None } else { Some(1) } }", vec!["m > 3", "n <= 2"]),
            ("Option[Int] { if b && m < 3 { None } else { Some(1) } }", vec!["!b || m >= 3"]),
            ("Option[Int] { if !b { None } else { Some(1) } }", vec!["b"]),
            ("Option[Int] { if b { None } else { Some(1) } }", vec!["!b"]),
            // A NaN is neither above 2.0 nor below.
            ("Option[Int] { if x > 2.0 { None } else { Some(1) } }", vec!["!(x > 2.0)"]),
            // An earlier way out has a result for some of these arguments.
            ("Option[Int] { if m == 0 { return Some(1); }; if n > 2 { None } else { Some(1) } }", vec![]),
            ("Option[Int] { if b { if m == 0 { return Some(1); }; }; if n > 2 { None } else { Some(1) } }", vec![]),
            ("Option[Int] { while b { return Some(1); }; if n > 2 { None } else { Some(1) } }", vec![]),
            ("Option[Int] { let k = Some(m)?; if n > 2 { None } else { Some(k) } }", vec!["n <= 2"]),
            // `None` of another place, and of a closure.
            ("Int { let k: Option[Int] = if n > 2 { None } else { Some(1) }; m }", vec![]),
            ("Int { let g = || -> Option[Int] { if n > 2 { None } else { Some(1) } }; m }", vec![]),
        ] {
            let source = format!("{head}{rest}");
            let found = clauses(&source).into_iter();
            let found = found.filter_map(|it| it.strip_prefix("requires ").map(str::to_string));
            assert_eq!(found.collect::<Vec<_>>(), expected, "{source}");
        }
    }

    #[test]
    fn a_condition_about_a_changed_value_is_no_precondition() {
        let source = |body: &str| {
            format!(
                "impl P {{ fn f(&mut self) -> Int effects {{ panic }} {{ {body}; 1 }}\n\
                 fn add(&mut self) -> () {{ self.n += 1; }} }}"
            )
        };
        let check = "if self.n > 4 { panic(\"no\"); }";
        let result = "ensures result == 1";
        assert_eq!(clauses(&source(check)), ["requires self.n <= 4", result]);
        for before in ["self.add()", "self.n -= 1", "if self.n > 9 { self.add(); }"] {
            let source = source(&format!("{before}; {check}"));
            assert_eq!(clauses(&source), [result], "{source}");
        }
    }

    #[test]
    fn suggest_contracts_text_mode_is_human_readable() {
        let project = tempdir().expect("temp project");
        let source_path = project.path().join("main.liy");
        fs::write(
            &source_path,
            concat!(
                "fn pick(flag: Bool, x: Int) -> Result[Int, Int] {\n",
                "    if flag {\n",
                "        Ok(x)\n",
                "    } else {\n",
                "        Err(x)\n",
                "    }\n",
                "}\n",
            ),
        )
        .expect("write source");

        let front = run_frontend_with_options(&source_path, FrontendOptions { offline: false })
            .expect("frontend");
        let report = analyze(&front, FrontendOptions::default()).expect("suggestions");
        let text = format_text(&report);
        assert!(text.contains("function pick"));
        assert!(text.contains("requires:"));
        assert!(text.contains("confidence="));
    }
}
