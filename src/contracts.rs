use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::diagnostics::{
    ClauseKind, ClauseProof, Diagnostic, DiagnosticSpan, ProofMethod, Severity,
};
use crate::driver::{sort_diagnostics, FrontendOutput};
use crate::ir;
use crate::ownership::MovedParts;
use crate::project_root::package_cache_root;
use crate::span::Span;
use crate::typecheck::TypecheckOutput;

pub(crate) mod calls;
pub mod checked_proofs;
mod constructors;
mod counters;
mod failed_elements;
pub(crate) mod foreign;
mod inherit;
mod intervals;
mod linear;
mod measures;
mod names;
mod of_trait;
pub(crate) mod old;
mod open_operations;
pub(crate) mod operations;
pub(crate) mod places;
pub mod proved_steps;
mod rounds;
pub(crate) use rounds::has_empty_places;
pub(crate) mod solver;
pub(crate) mod text;
pub mod trial;
mod values;
pub(crate) mod versions;
mod weak_tests;

use calls::Callee;
use checked_proofs::CheckedProofs;
use constructors::Constructors;
pub(crate) use inherit::{inherit, requires_for_ranges, TraitContracts};
pub(crate) use intervals::TypeNames;
use intervals::{
    contradicting_requires, prove_ensures, prove_invariant, prove_requires, EnsuresProof,
    ProofState,
};

pub use open_operations::ask_about_operations;

pub(crate) use names::{free_paths, rename_in_block, rename_params};
use of_trait::OfTrait;
use rounds::Question;
use solver::{Finding, Place, Verdict};
pub(crate) use weak_tests::is_about_weak_checks;

const ROOT_MODULE: &str = "<root>";

#[derive(Debug, Clone)]
struct InvariantSpec {
    name: String,
    span: crate::span::Span,
    generics: Vec<ir::GenericParam>,
    fields: Vec<ir::Field>,
    invariant: ir::Expr,
}

pub fn verify_static(program: &ir::Program, file: &str) -> Vec<Diagnostic> {
    verify_static_with_context(program, file, None, None)
}

pub fn verify_static_with_context(
    program: &ir::Program,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
) -> Vec<Diagnostic> {
    verify_for_build(program, file, item_modules, module_files, None)
}

/// The positive verdicts of one immutable build. Symbols and nodes name a clause only
/// within that build. The program, type information and build settings stay together
/// in the driver until lowering. Neither serialized IR nor reports carry these facts.
#[derive(Default)]
pub(crate) struct VerifiedClauses {
    proved: BTreeSet<(ir::SymbolId, ClauseKind, ir::NodeId)>,
}

impl VerifiedClauses {
    fn accepts(func: &ir::Function) -> bool {
        (func.requires.is_some() || func.ensures.is_some())
            && !func.is_extern
            && !func.is_async
            && !func.is_unsafe
            && func.default_method.is_none()
            && func.generics.is_empty()
            && func.effects.is_empty()
            && func.effect_variables.is_empty()
            && func.capabilities.is_empty()
            && func
                .ensures
                .as_ref()
                .is_none_or(|ens| old::old_values(ens).is_empty())
    }
}

pub(crate) fn verify_for_build(
    program: &ir::Program,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
    mut verified: Option<&mut VerifiedClauses>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let files = SourceFiles {
        program,
        file,
        item_modules,
        module_files,
    };

    for (index, item) in program.items.iter().enumerate() {
        let module_name = module_for_item(program, item_modules, index);
        let item_file = file_for_module(module_files, &module_name, file);
        let before = diagnostics.len();
        match item {
            ir::Item::Function(func) => {
                verify_function_contracts(
                    func,
                    None,
                    program,
                    item_file,
                    &mut diagnostics,
                    verified.as_deref_mut(),
                );
            }
            ir::Item::Impl(impl_def) => {
                for method in &impl_def.methods {
                    let of_trait = OfTrait::of_method(method.symbol, files);
                    verify_function_contracts(
                        method,
                        of_trait.as_ref(),
                        program,
                        item_file,
                        &mut diagnostics,
                        verified
                            .as_deref_mut()
                            .filter(|_| !program.inherited_contracts.contains_key(&method.symbol)),
                    );
                }
            }
            ir::Item::Struct(strukt) => {
                if let Some(inv) = &strukt.invariant {
                    let condition = strukt.shape.condition_of(&strukt.name);
                    let allowed = program.allowed_values.get(&strukt.symbol);
                    let proof = match allowed.is_some_and(Vec::is_empty) {
                        true => ProofState::False,
                        false => prove_invariant(&strukt.fields, inv, program),
                    };
                    match proof {
                        ProofState::False => diagnostics.push(
                            Diagnostic::error(
                                "E4004",
                                format!("{condition} is always false"),
                                item_file,
                                inv.span,
                            )
                            .with_help(match strukt.shape.is_one_value() {
                                true => {
                                    "change the condition, so that at least one value fulfills it"
                                }
                                false => "fix the invariant expression",
                            }),
                        ),
                        ProofState::True => diagnostics.push(empty_clause_warning(
                            ClauseKind::Invariant,
                            item_file,
                            inv.span,
                            format!("{condition} is true for each value"),
                        )),
                        ProofState::Unknown => diagnostics.push(residual_note(
                            ClauseKind::Invariant,
                            item_file,
                            inv.span,
                            format!("{condition} kept as residual runtime obligation"),
                        )),
                    }
                }
            }
            ir::Item::Enum(_) | ir::Item::Trait(_) | ir::Item::Effect(_) => {}
        }
        if module_name.starts_with("std.") {
            // How the compiler checks a contract of `std` says nothing about the program.
            let of_std = diagnostics.split_off(before);
            let errors = of_std
                .into_iter()
                .filter(|it| it.severity != Severity::Note);
            diagnostics.extend(errors);
        }
    }

    diagnostics
}

/// Reports what is wrong with the `invariant` and `decreases` clauses of a program that
/// the type checker accepted (`E4011` to `E4013`).
pub fn check_measures(
    program: &ir::Program,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
) -> Vec<Diagnostic> {
    measures::verify(SourceFiles {
        program,
        file,
        item_modules,
        module_files,
    })
}

/// Reports the tests that check nothing (`E4019`) and the assertions that are always true
/// (`E4020`), in a program that the type checker accepted.
pub fn check_tests(
    program: &ir::Program,
    checked: &TypecheckOutput,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
) -> Vec<Diagnostic> {
    let files = SourceFiles {
        program,
        file,
        item_modules,
        module_files,
    };
    weak_tests::check(files, checked)
}

/// Reports each call that always breaks a `requires` clause (`E4006`), in a program
/// that the type checker accepted.
pub fn check_calls(
    program: &ir::Program,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
) -> Vec<Diagnostic> {
    let Some(callees) = calls::Callees::of_program(program) else {
        return Vec::new();
    };
    let files = SourceFiles {
        program,
        file,
        item_modules,
        module_files,
    };
    let mut diagnostics = Vec::new();
    for (index, item) in program.items.iter().enumerate() {
        let broken = match item {
            ir::Item::Function(func) => callees.broken_in_function(func),
            ir::Item::Impl(def) => {
                let methods = def.methods.iter();
                methods
                    .flat_map(|method| callees.broken_in_function(method))
                    .collect()
            }
            ir::Item::Struct(strukt) => callees.broken_in_struct(strukt),
            ir::Item::Enum(_) | ir::Item::Trait(_) | ir::Item::Effect(_) => Vec::new(),
        };
        for call in broken {
            let callee_file = match call.callee {
                Callee::Function(callee) => files.of_requires(callee),
                Callee::Type(def) => files.of_symbol(def.symbol),
            };
            diagnostics.push(broken_call_error(&call, files.of_item(index), callee_file));
        }
    }
    diagnostics
}

/// The files of the items of a program.
#[derive(Clone, Copy)]
struct SourceFiles<'a> {
    program: &'a ir::Program,
    file: &'a str,
    item_modules: Option<&'a [Option<Vec<String>>]>,
    module_files: Option<&'a BTreeMap<String, String>>,
}

impl<'a> SourceFiles<'a> {
    fn of_item(self, index: usize) -> &'a str {
        let module_name = module_for_item(self.program, self.item_modules, index);
        file_for_module(self.module_files, &module_name, self.file)
    }

    /// The file of the function, method or struct `symbol`.
    fn of_symbol(self, symbol: ir::SymbolId) -> &'a str {
        let declares = |item: &ir::Item| match item {
            ir::Item::Function(func) => func.symbol == symbol,
            ir::Item::Impl(def) => def.methods.iter().any(|method| method.symbol == symbol),
            ir::Item::Struct(def) => def.symbol == symbol,
            _ => false,
        };
        let item = self.program.items.iter().position(declares);
        item.map_or(self.file, |index| self.of_item(index))
    }

    /// The file of the `requires` clauses of `callee`, which can be those of its trait.
    fn of_requires(self, callee: &ir::Function) -> &'a str {
        let inherited = self.program.inherited_contracts.get(&callee.symbol);
        let is_of_trait = |it: &&ir::InheritedContract| it.has_requires || it.for_callers.is_some();
        let of_trait = inherited.filter(is_of_trait).and_then(|it| it.of);
        self.of_symbol(of_trait.unwrap_or(callee.symbol))
    }
}

/// Reports what the `impl` blocks may not do with the contracts of their traits
/// (`E4015`, `E4016`), in a program that the type checker accepted.
pub(crate) fn check_contracts_of_traits(
    program: &ir::Program,
    checked: &TypecheckOutput,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
) -> Vec<Diagnostic> {
    let files = SourceFiles {
        program,
        file,
        item_modules,
        module_files,
    };
    let mut diagnostics = of_trait::check_requires(files, checked);
    diagnostics.extend(of_trait::check_total_methods(files));
    diagnostics
}

/// Asks the solver about the clauses that [`verify_static`] left open and about the
/// calls in the package of the entry file (`liyana check --solver`). `front` has no
/// errors.
pub fn check_with_solver(front: &mut FrontendOutput) {
    let files = SourceFiles {
        program: &front.ir,
        file: &front.file,
        item_modules: Some(&front.item_modules),
        module_files: Some(&front.module_files),
    };
    let mut functions = Vec::new();
    let mut weaker = Vec::new();
    for (index, _) in front.package_items() {
        match front.ir.items.get(index) {
            Some(ir::Item::Function(func)) => functions.push(func),
            Some(ir::Item::Impl(def)) => {
                let written = |it: &&ir::Function| it.default_method.is_none();
                functions.extend(def.methods.iter().filter(written));
                let methods = def.methods.iter();
                let inherited =
                    methods.filter_map(|it| front.ir.inherited_contracts.get(&it.symbol));
                weaker.extend(inherited.filter_map(|it| it.weaker.as_deref()));
            }
            _ => {}
        }
    }
    // The type checker computes the values of constants, with their invariants.
    functions.retain(|it| {
        let is_const = it.is_const || crate::ast::decode_internal_const(&it.name).is_some();
        !is_const || !it.generics.is_empty()
    });
    functions.extend(front.package_functions_of_traits());
    // One without a clause of the trait is an error already.
    weaker.retain(|it| it.requires.is_some());
    functions.extend(&weaker);
    let is_weaker = |func: &ir::Function| weaker.iter().any(|it| std::ptr::eq(*it, func));
    let answers = package_cache_root(Path::new(&front.file)).map(|cache| cache.join("solver"));
    let findings = solver::check(&front.ir, &front.typecheck, &functions, answers);
    // The solver says more about a clause that the interval verifier left open.
    let place = |it: &Diagnostic| {
        let first = it.spans.first();
        first.map(|at| (at.file.clone(), at.start, at.end))
    };
    let open_with = |code: &str| {
        let open = front.diagnostics.iter().filter(|it| it.code == code);
        open.map(place).collect::<BTreeSet<_>>()
    };
    let mut diagnostics = Vec::new();
    let mut answered = BTreeMap::from([("E4003", BTreeSet::new()), ("E4016", BTreeSet::new())]);
    match findings {
        Ok(findings) => {
            let open_requires = open_with("E4016");
            for finding in without_repeated(&findings) {
                let is_result = matches!(finding.place, Place::Return);
                let (code, diagnostic) = if is_weaker(finding.func) {
                    let diagnostic = weaker_diagnostic(finding, files);
                    // The method and the trait have the calls in the clauses.
                    if !is_result || !open_requires.contains(&place(&diagnostic)) {
                        continue;
                    }
                    ("E4016", diagnostic)
                } else {
                    // Each `impl` has a result.
                    if is_result && finding.func.default_method == ir::DefaultMethod::Contract {
                        continue;
                    }
                    if is_result
                        && front
                            .ir
                            .inherited_contracts
                            .contains_key(&finding.func.symbol)
                    {
                        // The head has the notes about the clauses of the trait, and an
                        // error is at the returned value.
                        let file = files.of_symbol(finding.func.symbol).to_string();
                        let head = head_of(finding.func);
                        let notes = answered.entry("E4003").or_default();
                        notes.insert(Some((file, head.start, head.end)));
                    }
                    ("E4003", finding_diagnostic(finding, files))
                };
                answered.entry(code).or_default().insert(place(&diagnostic));
                diagnostics.push(diagnostic);
            }
        }
        Err(message) => {
            diagnostics.push(no_solver_error(&message, &front.file));
        }
    }
    front.diagnostics.retain(|it| {
        let answered = answered.get(it.code.as_str());
        !answered.is_some_and(|places| places.contains(&place(it)))
    });
    front.diagnostics.extend(diagnostics);
    sort_diagnostics(&mut front.diagnostics);
}

/// `z3` is not there, or it gives no answers. `message` says why.
fn no_solver_error(message: &str, file: &str) -> Diagnostic {
    let message = format!("`liyana check --solver` cannot use the solver: {message}");
    Diagnostic::error("E4009", message, file, Span::new(0, 0))
        .with_help("put the right version in `PATH`, or run `liyana check` without `--solver`")
}

/// What the solver says about an own `requires` clause of a method of an `impl`.
fn weaker_diagnostic(finding: &Finding, files: SourceFiles) -> Diagnostic {
    let of_trait = OfTrait::of_method(finding.func.symbol, files);
    let file = files.of_symbol(finding.func.symbol);
    let name = &finding.func.name;
    of_trait.map_or_else(
        || finding_diagnostic(finding, files),
        |it| it.finding(file, name, finding.clause, &finding.verdict),
    )
}

fn finding_diagnostic(finding: &Finding, files: SourceFiles) -> Diagnostic {
    let file = files.of_symbol(finding.func.symbol);
    let name = &finding.func.name;
    let mut text = text::expr(finding.clause);
    if let Place::Struct { owner, .. } = finding.place {
        text = text::in_type(owner, text);
    }
    if let Place::Return = finding.place {
        let of_trait = OfTrait::of_method(finding.func.symbol, files);
        let clauses = finding.func.ensures_clauses();
        let index = clauses
            .iter()
            .position(|it| std::ptr::eq(*it, finding.clause));
        let of_trait = of_trait.filter(|it| index.is_some_and(|index| it.ensures(index).is_some()));
        if let Some(of_trait) = of_trait {
            return of_trait.ensures_finding(finding, file, index.unwrap_or_default());
        }
    }
    let span = match finding.place {
        Place::Return | Place::Loop(_) => finding.clause.span,
        Place::Call { span, .. } | Place::Struct { span, .. } | Place::Recursion { span, .. } => {
            span
        }
    };
    let stays = "the check at run time stays";
    match (&finding.verdict, finding.place) {
        (_, Place::Loop(question)) => loop_diagnostic(finding, question, &text, file),
        (_, Place::Recursion { callee, .. }) => {
            recursion_diagnostic(finding, span, callee, &text, files)
        }
        (Verdict::Proved, Place::Return) => solver_note(
            ClauseKind::Ensures,
            file,
            span,
            format!("ensures contract for '{name}' is proved by the solver; {stays}"),
        ),
        (Verdict::Proved, Place::Call { callee, .. }) => solver_note(
            ClauseKind::Call,
            file,
            span,
            format!(
                "this call always fulfills `{text}`, which '{}' requires; the solver proved it, \
                 and {stays}",
                callee.name
            ),
        ),
        (Verdict::Proved, Place::Struct { owner, .. }) => solver_note(
            ClauseKind::Value,
            file,
            span,
            format!(
                "the {} `{text}` of '{}' is always true here; the solver proved it, and {stays}",
                clause_of(owner),
                owner.name
            ),
        ),
        (Verdict::Open(reason), Place::Return) => residual_note(
            ClauseKind::Ensures,
            file,
            span,
            format!("ensures contract for '{name}' kept as residual runtime obligation; {reason}"),
        ),
        (Verdict::Open(reason), Place::Call { callee, .. }) => residual_note(
            ClauseKind::Call,
            file,
            span,
            format!(
                "'{}' requires `{text}`, which stays a runtime check for this call; {reason}",
                callee.name
            ),
        ),
        (Verdict::Open(reason), Place::Struct { owner, .. }) => residual_note(
            ClauseKind::Value,
            file,
            span,
            format!(
                "the {} `{text}` of '{}' stays a runtime check here; {reason}",
                clause_of(owner),
                owner.name
            ),
        ),
        (Verdict::Broken(example), Place::Return) => {
            broken_ensures_error(finding, example, &text, file)
        }
        (Verdict::Broken(example), Place::Call { callee, .. }) => {
            let help = "call it only when the arguments fit, or exclude the arguments that lead \
                        here with a `requires` clause";
            let values = example_text(example);
            let message = format!("'{}' requires `{text}`, {values}", callee.name);
            let clause_file = files.of_requires(callee);
            let label = "the call can break this clause";
            let error = Diagnostic::error("E4007", message, file, span).with_help(help);
            with_place(error, clause_file, finding.clause.span, label)
        }
        (Verdict::Broken(example), Place::Struct { owner, .. }) if owner.shape.is_one_value() => {
            let name = &owner.name;
            let help = format!(
                "make the value only from one that fits, take `{name}::try_new(..)`, or \
                 exclude the arguments that lead here with a `requires` clause"
            );
            let values = text::in_type(owner, example_text(example));
            let message = format!("'{name}' requires `{text}`, {values}");
            let clause_file = files.of_symbol(owner.symbol);
            let label = "the call can break this clause";
            let error = Diagnostic::error("E4007", message, file, span).with_help(help);
            with_place(error, clause_file, finding.clause.span, label)
        }
        (Verdict::Broken(example), Place::Struct { owner, .. }) => {
            let help = "make the struct only with values that fit, or exclude the arguments that \
                        lead here with a `requires` clause";
            let values = example_text(example);
            let message = format!("'{}' has the invariant `{text}`, {values}", owner.name);
            let clause_file = files.of_symbol(owner.symbol);
            let label = "this invariant can be false";
            let error = Diagnostic::error("E4008", message, file, span).with_help(help);
            with_place(error, clause_file, finding.clause.span, label)
        }
    }
}

/// The diagnostic about a clause of a loop.
fn loop_diagnostic(finding: &Finding, question: Question, text: &str, file: &str) -> Diagnostic {
    let name = &finding.func.name;
    let span = finding.clause.span;
    let is_invariant = matches!(question, Question::Start(_) | Question::Again(_));
    let about = match is_invariant {
        true => ClauseKind::LoopInvariant,
        false => ClauseKind::Measure,
    };
    let what = match is_invariant {
        true => format!("loop invariant in '{name}'"),
        false => format!("measure of a loop in '{name}'"),
    };
    // At the start of the loop there is nothing to say about the place.
    let is_later = matches!(question, Question::Again(_) | Question::Smaller(_));
    let when = if is_later { "after a pass, " } else { "" };
    match &finding.verdict {
        Verdict::Proved => {
            let message = format!("{what} is proved by the solver; the check at run time stays");
            solver_note(about, file, span, message)
        }
        Verdict::Open(reason) => {
            let message = format!("{what} kept as residual runtime obligation; {when}{reason}");
            residual_note(about, file, span, message)
        }
        Verdict::Broken(example) => {
            let values = example_text(example);
            let (code, message, help) = match question {
                Question::Start(_) | Question::Again(_) => (
                    "E4012",
                    format!("the loop has the invariant `{text}`, {values}"),
                    "write a condition that is true each time before the loop looks at its own, \
                     or exclude the arguments that lead here with a `requires` clause",
                ),
                Question::Bounded(_) => (
                    "E4013",
                    format!("the measure `{text}` must be 0 or more in each pass, {values}"),
                    "take a number that is 0 or more while the condition of the loop is true, or \
                     exclude the arguments that lead here with a `requires` clause",
                ),
                _ => (
                    "E4013",
                    format!("the measure `{text}` must get smaller in each pass, {values}"),
                    "change a number of the measure in each pass, or take another measure",
                ),
            };
            Diagnostic::error(code, message, file, span).with_help(help)
        }
    }
}

/// The diagnostic about the measure `text` of a call that leads back into its function.
fn recursion_diagnostic(
    finding: &Finding,
    span: Span,
    callee: &ir::Function,
    text: &str,
    files: SourceFiles,
) -> Diagnostic {
    let file = files.of_symbol(finding.func.symbol);
    let (name, callee_name) = (&finding.func.name, &callee.name);
    match &finding.verdict {
        Verdict::Proved => {
            let message = format!(
                "the measure of this call of '{callee_name}' is always smaller than that of \
                 '{name}'; the solver proved it, and the check at run time stays"
            );
            solver_note(ClauseKind::Measure, file, span, message)
        }
        Verdict::Open(reason) => {
            let message = format!(
                "smaller measure of this call in '{name}' kept as residual runtime obligation; \
                 {reason}"
            );
            residual_note(ClauseKind::Measure, file, span, message)
        }
        Verdict::Broken(example) => {
            let values = example_text(example);
            let message = format!(
                "the measure `{text}` of '{callee_name}' must be smaller than that of '{name}', \
                 and that must be 0 or more, {values}"
            );
            let help = "call it with arguments that make the measure smaller, and only where the \
                        measure is 0 or more";
            let error = Diagnostic::error("E4013", message, file, span).with_help(help);
            let clause_file = files.of_symbol(callee.symbol);
            with_place(
                error,
                clause_file,
                finding.clause.span,
                "the measure of the call",
            )
        }
    }
}

/// Of the two answers about a clause of a loop, the one that says less good news. All
/// other findings are about places of their own.
fn without_repeated<'f, 'p>(findings: &'f [Finding<'p>]) -> impl Iterator<Item = &'f Finding<'p>> {
    let rank = |finding: &Finding| match finding.verdict {
        Verdict::Broken(_) => 0,
        Verdict::Open(_) => 1,
        Verdict::Proved => 2,
    };
    let is_same = |a: &Finding, b: &Finding| {
        matches!((a.place, b.place), (Place::Loop(_), Place::Loop(_)))
            && std::ptr::eq(a.clause, b.clause)
    };
    findings
        .iter()
        .enumerate()
        .filter_map(move |(index, finding)| {
            let mut others = findings.iter().enumerate();
            let is_repeated = others.any(|(other, it)| {
                is_same(it, finding) && (rank(it), other) < (rank(finding), index)
            });
            (!is_repeated).then_some(finding)
        })
}

/// What a message calls the clause of a type.
fn clause_of(def: &ir::StructDef) -> &'static str {
    match def.shape.is_one_value() {
        true => "condition",
        false => "invariant",
    }
}

/// "but `x` is `-4` here for `n = -1`".
fn example_text(example: &solver::BrokenExample) -> String {
    let values = example.values.iter();
    let values = values.map(|(name, value)| format!("`{name}` is `{value}`"));
    let values = match values.collect::<Vec<_>>().join(" and ") {
        values if values.is_empty() => "which is false here".to_string(),
        values => format!("but {values} here"),
    };
    match example.args.as_slice() {
        [] => values,
        args => format!("{values} for {}", solver::list(args)),
    }
}

/// ": `-1` for `n = -1`": the result and the arguments of `example`, for the end of a
/// message.
fn broken_result_text(example: &solver::BrokenExample) -> String {
    let results = example.values.iter().filter_map(|(name, value)| {
        let part = name.strip_prefix("result")?;
        match part.chars().next() {
            None => Some(format!("`{value}`")),
            Some('.') => Some(format!("`{name} = {value}`")),
            Some(_) => None,
        }
    });
    let results = results.collect::<Vec<_>>().join(" and ");
    let args = match example.args.as_slice() {
        [] => String::new(),
        args => format!("for {}", solver::list(args)),
    };
    let found = [results, args].join(" ");
    match found.trim() {
        "" => String::new(),
        found => format!(": {found}"),
    }
}

fn broken_ensures_error(
    finding: &Finding,
    example: &solver::BrokenExample,
    text: &str,
    file: &str,
) -> Diagnostic {
    let found = broken_result_text(example);
    let name = &finding.func.name;
    let message = format!("'{name}' can return a value that breaks `{text}`{found}");
    let error = Diagnostic::error("E4008", message, file, finding.clause.span).with_help(
        "return another value on this path, exclude the arguments that lead to it with \
         `requires`, or change the clause",
    );
    match example.result {
        Some(span) => with_place(error, file, span, "this result breaks the clause"),
        None => error,
    }
}

fn broken_call_error(call: &calls::BrokenCall, file: &str, callee_file: &str) -> Diagnostic {
    let clause = text::expr(call.clause);
    let values = call.values.iter();
    let values = values.map(|(name, value)| format!("`{name}` is {value}"));
    let values = values.collect::<Vec<_>>().join(" and ");
    let reason = match values.is_empty() {
        true => "which is never true for this call".to_string(),
        false => format!("but {values} here"),
    };
    let needs = format!("requires `{clause}`, {reason}");
    let (message, help) = match call.callee {
        Callee::Function(callee) => {
            let help = match callee.default_method.is_function_of_trait() {
                true => {
                    "the type behind this call is not known here, so the contract of the trait \
                     counts; pass other arguments, or call the method only when they fit"
                }
                false => {
                    "this call always panics; pass other arguments, or call it only when they fit"
                }
            };
            (format!("'{}' {needs}", callee.name), help.to_string())
        }
        Callee::Type(def) => (
            text::in_type(def, format!("'{}' {needs}", def.name)),
            format!(
                "this call always panics; `{}::try_new(..)` gives an `Option` for a value that \
                 may not fit",
                def.name
            ),
        ),
    };
    let error = Diagnostic::error("E4006", message, file, call.span).with_help(help);
    let label = "the call breaks this clause";
    with_place(error, callee_file, call.clause.span, label)
}

/// The place of the head of `func`.
fn head_of(func: &ir::Function) -> Span {
    let start = func.span.start;
    Span::new(start, func.body.span.start.max(start))
}

/// `diagnostic` with a second place.
fn with_place(mut diagnostic: Diagnostic, file: &str, span: Span, label: &str) -> Diagnostic {
    diagnostic.spans.push(DiagnosticSpan {
        file: file.to_string(),
        start: span.start,
        end: span.end,
        label: Some(label.to_string()),
        ..DiagnosticSpan::default()
    });
    diagnostic
}

/// Statically checks `requires`/`ensures` of a free function or impl method.
/// Impl methods are named `Type::method`, which becomes the contract owner. The trait
/// reports the `requires` clauses that a method has from it.
fn verify_function_contracts(
    func: &ir::Function,
    of_trait: Option<&OfTrait>,
    types: &dyn TypeNames,
    item_file: &str,
    diagnostics: &mut Vec<Diagnostic>,
    verified: Option<&mut VerifiedClauses>,
) {
    if func.is_intrinsic {
        // There is no body to prove its clauses with.
        return;
    }
    // Inherited clauses can change source locations during lowering.
    let mut verified = verified.filter(|_| of_trait.is_none() && VerifiedClauses::accepts(func));
    let mut remember = |kind, node| {
        if let Some(known) = verified.as_deref_mut() {
            known.proved.insert((func.symbol, kind, node));
        }
    };
    // Each written clause is proved and reported on its own, so a false or
    // discharged clause points at that clause (#504).
    let mut requires = func.requires_clauses();
    if of_trait.is_some_and(|it| it.inherited.has_requires) {
        requires.clear();
    }
    let verdicts = requires
        .iter()
        .map(|req| prove_requires(func, req, types))
        .collect::<Vec<_>>();
    let contradiction = match requires.is_empty() || verdicts.contains(&ProofState::False) {
        true => None,
        false => contradicting_requires(func, types),
    };
    for (req, verdict) in requires.into_iter().zip(verdicts) {
        if contradiction.is_some_and(|clause| std::ptr::eq(clause, req)) {
            diagnostics.push(
                Diagnostic::error(
                    "E4001",
                    format!(
                        "requires contracts for '{}' are never true together",
                        func.name
                    ),
                    item_file,
                    req.span,
                )
                .with_help(
                    "no argument fulfills this clause and the ones before it; change one of them",
                ),
            );
            continue;
        }
        if verdict == ProofState::True {
            remember(ClauseKind::Requires, req.node);
        }
        match verdict {
            ProofState::False => diagnostics.push(
                Diagnostic::error(
                    "E4001",
                    format!("requires contract for '{}' is always false", func.name),
                    item_file,
                    req.span,
                )
                .with_help("fix the contract or function preconditions"),
            ),
            ProofState::True if of_trait.is_some_and(OfTrait::requires_something) => {
                diagnostics.push(discharge_note(
                    ClauseKind::Requires,
                    item_file,
                    req.span,
                    format!(
                        "requires contract for '{}' discharged at compile time",
                        func.name
                    ),
                ));
            }
            ProofState::True => diagnostics.push(empty_clause_warning(
                ClauseKind::Requires,
                item_file,
                req.span,
                format!(
                    "requires contract for '{}' is true for each argument",
                    func.name
                ),
            )),
            ProofState::Unknown => diagnostics.push(residual_note(
                ClauseKind::Requires,
                item_file,
                req.span,
                format!(
                    "requires contract for '{}' kept as residual runtime obligation",
                    func.name
                ),
            )),
        }
    }

    for (index, ens) in func.ensures_clauses().into_iter().enumerate() {
        let proof = prove_ensures(func, ens, types);
        if proof.is_proved() {
            remember(ClauseKind::Ensures, ens.node);
        }
        let is_about_each_result =
            matches!(proof, EnsuresProof::AlwaysFalse | EnsuresProof::SaysNothing);
        if func.default_method == ir::DefaultMethod::Contract && !is_about_each_result {
            // Each `impl` has a result.
            continue;
        }
        if let Some((of_trait, clause)) = of_trait.and_then(|it| Some((it, it.ensures(index)?))) {
            diagnostics.push(of_trait.ensures_proof(func, clause, &proof, item_file));
            continue;
        }
        match proof {
            EnsuresProof::AlwaysFalse => diagnostics.push(
                Diagnostic::error(
                    "E4002",
                    format!("ensures contract for '{}' is always false", func.name),
                    item_file,
                    ens.span,
                )
                .with_help("fix the postcondition expression"),
            ),
            EnsuresProof::BrokenAt(result) => {
                let mut diagnostic = Diagnostic::error(
                    "E4002",
                    format!(
                        "'{}' can return a value that breaks its ensures contract",
                        func.name
                    ),
                    item_file,
                    ens.span,
                )
                .with_help(
                    "return another value on this path, exclude the arguments that lead to it \
                     with `requires`, or change the clause",
                );
                diagnostic.spans.push(DiagnosticSpan {
                    file: item_file.to_string(),
                    start: result.start,
                    end: result.end,
                    label: Some("this result breaks the clause".to_string()),
                    ..DiagnosticSpan::default()
                });
                diagnostics.push(diagnostic);
            }
            EnsuresProof::SaysNothing => diagnostics.push(empty_clause_warning(
                ClauseKind::Ensures,
                item_file,
                ens.span,
                format!(
                    "ensures contract for '{}' is true for each result",
                    func.name
                ),
            )),
            EnsuresProof::True => diagnostics.push(discharge_note(
                ClauseKind::Ensures,
                item_file,
                ens.span,
                format!(
                    "ensures contract for '{}' discharged at compile time",
                    func.name
                ),
            )),
            EnsuresProof::Unknown => diagnostics.push(residual_note(
                ClauseKind::Ensures,
                item_file,
                ens.span,
                format!(
                    "ensures contract for '{}' kept as residual runtime obligation",
                    func.name
                ),
            )),
        }
    }
}

/// Whether one of the clauses of `func` can be false for some argument or result.
fn says_something(func: &ir::Function, types: &dyn TypeNames) -> bool {
    let requires = func.requires_clauses().into_iter();
    let ensures = func.ensures_clauses().into_iter();
    let is_required = |clause| prove_requires(func, clause, types) != ProofState::True;
    let is_ensured = |clause| prove_ensures(func, clause, types) != EnsuresProof::SaysNothing;
    { requires }.any(is_required) || { ensures }.any(is_ensured)
}

/// Whether `func`'s `requires` clause stays a runtime check at entry: it
/// exists and the static range prover cannot discharge it. A call to such a
/// function can panic with `contract_violation{kind:requires,...}`.
pub(crate) fn requires_checked_at_runtime(func: &ir::Function, types: &dyn TypeNames) -> bool {
    if func.is_intrinsic {
        return false;
    }
    func.requires
        .as_ref()
        .is_some_and(|req| prove_requires(func, req, types) != ProofState::True)
}

/// Whether `func`'s `ensures` clause stays a runtime check on return: it
/// exists and the static range prover cannot discharge it, so the function
/// can panic with `contract_violation{kind:ensures,...}`. The program always checks what an
/// `extern` function promises.
pub(crate) fn ensures_checked_at_runtime(func: &ir::Function, types: &dyn TypeNames) -> bool {
    if func.is_extern || func.is_intrinsic {
        return func.is_extern && func.ensures.is_some();
    }
    func.ensures
        .as_ref()
        .is_some_and(|ens| !prove_ensures(func, ens, types).is_proved())
}

pub fn lower_runtime_asserts(program: &ir::Program) -> ir::Program {
    lower_with_proofs(program, None)
}

/// Like [`lower_runtime_asserts`]. With `proofs`, the program keeps the checks that are
/// proved, and says so when one of them fails.
pub(crate) fn lower_with_proofs(
    program: &ir::Program,
    proofs: Option<CheckedProofs>,
) -> ir::Program {
    lower_program(program, proofs, None)
}

pub(crate) fn lower_verified(program: &ir::Program, verified: &VerifiedClauses) -> ir::Program {
    lower_program(program, None, Some(verified))
}

fn lower_program(
    program: &ir::Program,
    proofs: Option<CheckedProofs>,
    verified: Option<&VerifiedClauses>,
) -> ir::Program {
    let keeps_all = proofs.is_some();
    let mut lowered = program.clone();
    lowered.checked_proofs = proofs.map(Box::new);
    inherit::use_places_of_methods(&mut lowered);
    let checks = match keeps_all {
        true => measures::Checks::all_of_program(program),
        false => measures::Checks::of_program(program),
    };
    let invariant_specs = collect_invariant_specs(&lowered);
    // Keep the proof and inherited metadata above even when no body needs
    // a check. The general path also interns Int for measures in an IR that
    // lacks it. Only skip the ID scans if that type is already present.
    if checks.is_empty()
        && invariant_specs.is_empty()
        && lowered
            .items
            .iter()
            .flat_map(ir::Item::functions_with_code)
            .all(|func| func.requires.is_none() && func.ensures.is_none())
        && lowered.types.iter().any(|ty| ty.repr == "Int")
    {
        lowered.measured_calls = checks.into_calls();
        return lowered;
    }
    let mut alloc = IdAlloc::from_program(&lowered);
    let int = measures::measure_type(&mut lowered, &mut alloc);
    let proved = if keeps_all || invariant_specs.is_empty() {
        BTreeSet::new()
    } else {
        operations::proved_values(program)
    };
    let constructors = Constructors::of(&invariant_specs, proved);

    let mut c_functions = Vec::new();
    for item in &mut lowered.items {
        match item {
            ir::Item::Function(func) => {
                if let Some(c_function) = foreign::lower(func, &constructors, &mut alloc) {
                    c_functions.push(ir::Item::Function(c_function));
                    continue;
                }
                let rewritten = checks.lower(func, int, &mut alloc);
                lower_function_contracts(
                    func,
                    (program, keeps_all, verified.filter(|_| !rewritten)),
                    &constructors,
                    &mut lowered.ownership.moves,
                    &mut alloc,
                );
                checks.add_outer(func, int, &mut alloc);
            }
            ir::Item::Impl(impl_def) => {
                for method in &mut impl_def.methods {
                    let rewritten = checks.lower(method, int, &mut alloc);
                    lower_function_contracts(
                        method,
                        (program, keeps_all, verified.filter(|_| !rewritten)),
                        &constructors,
                        &mut lowered.ownership.moves,
                        &mut alloc,
                    );
                    checks.add_outer(method, int, &mut alloc);
                }
            }
            ir::Item::Struct(_) | ir::Item::Enum(_) | ir::Item::Trait(_) | ir::Item::Effect(_) => {}
        }
    }

    lowered.items.append(&mut c_functions);
    let helper_functions =
        build_invariant_helpers(&mut lowered, &invariant_specs, &constructors, &mut alloc);
    for helper in helper_functions {
        lowered.items.push(ir::Item::Function(helper));
    }
    lowered.measured_calls = checks.into_calls();
    // The ownership analysis ran before this lowering.
    for node in alloc.moved_nodes {
        lowered.ownership.moves.insert(node, [Vec::new()].into());
    }
    // The type checker ran before too: a copy has the types of its original.
    for (original, copy) in alloc.copied_nodes {
        if let Some(hint) = lowered.expr_type_hints.get(&original).cloned() {
            lowered.expr_type_hints.insert(copy, hint);
        }
        if let Some(type_args) = lowered.call_type_args.get(&original).cloned() {
            lowered.call_type_args.insert(copy, type_args);
        }
        if let Some(symbol) = lowered.value_symbols.get(&original).copied() {
            lowered.value_symbols.insert(copy, symbol);
        }
        if let Some(allowed) = lowered.allowed_at.get(&original).cloned() {
            lowered.allowed_at.insert(copy, allowed);
        }
    }

    lowered
}

/// Lowers residual `requires`/`ensures` of a free function or impl method to
/// runtime asserts and routes struct literals through invariant constructors.
fn lower_function_contracts(
    func: &mut ir::Function,
    (types, keeps_all, verified): (&dyn TypeNames, bool, Option<&VerifiedClauses>),
    constructors: &Constructors,
    moves: &mut BTreeMap<ir::NodeId, MovedParts>,
    alloc: &mut IdAlloc,
) {
    if func.is_extern
        || func.is_intrinsic
        || (constructors.is_empty() && func.requires.is_none() && func.ensures.is_none())
    {
        return;
    }

    // Only the clauses the prover cannot discharge are checked at run time,
    // in source order, so the first violated clause panics (#504).
    let proved = |kind, node| {
        verified.is_some_and(|known| known.proved.contains(&(func.symbol, kind, node)))
    };
    let mut residual_requires = func
        .requires_clauses()
        .into_iter()
        .filter(|req| {
            keeps_all
                || (!proved(ClauseKind::Requires, req.node)
                    && prove_requires(func, req, types) != ProofState::True)
        })
        .cloned()
        .collect::<Vec<_>>();
    let mut residual_ensures = func
        .ensures_clauses()
        .into_iter()
        .filter(|ens| {
            keeps_all
                || (!proved(ClauseKind::Ensures, ens.node)
                    && !prove_ensures(func, ens, types).is_proved())
        })
        .cloned()
        .collect::<Vec<_>>();

    if !constructors.is_empty() {
        constructors.check_in_block(&mut func.body, alloc);
        for clause in residual_requires.iter_mut().chain(&mut residual_ensures) {
            constructors.check_in(clause, alloc);
        }
    }

    let old_values = residual_ensures.iter_mut().flat_map(old::take_old_values);
    let old_values = old_values.collect::<Vec<_>>();
    let start = residual_requires.len();
    if !residual_requires.is_empty() {
        let mut stmts = residual_requires
            .iter()
            .map(|req| {
                let expr = clone_expr(req, alloc);
                contract_check(expr, "requires", &func.name, func.span, alloc)
            })
            .collect::<Vec<_>>();
        stmts.extend(std::mem::take(&mut func.body.stmts));
        func.body.stmts = stmts;
    }

    if !residual_ensures.is_empty() {
        names::free_names_of_clauses(&mut func.body, &residual_ensures, moves);
        lower_ensures_in_block(
            &mut func.body,
            &residual_ensures,
            func.ret_type,
            &func.name,
            alloc,
            true,
        );
        // After the `requires` clauses, which `old(a / b)` can count on.
        func.body.stmts.splice(start..start, old_values);
    }
}

/// A clause that the compiler proves in each build, so the program does not check it.
fn discharge_note(about: ClauseKind, file: &str, span: Span, message: String) -> Diagnostic {
    let mut diag = Diagnostic::error("E4005", message, file, span);
    diag.severity = Severity::Note;
    diag.clause = Some(ClauseProof {
        about,
        proof: ProofMethod::Compiler,
        runtime_check: false,
    });
    diag
}

/// A clause that only the solver proved. A build does not ask it, so the program still
/// checks the clause.
fn solver_note(about: ClauseKind, file: &str, span: Span, message: String) -> Diagnostic {
    let mut diag = discharge_note(about, file, span, message);
    diag.clause = Some(ClauseProof {
        about,
        proof: ProofMethod::Solver,
        runtime_check: true,
    });
    diag
}

/// A clause that no value breaks. It is proved too, so there is no check at run time.
fn empty_clause_warning(about: ClauseKind, file: &str, span: Span, fact: String) -> Diagnostic {
    let message = format!("{fact}, so it says nothing");
    let mut diag = Diagnostic::warning("E4018", message, file, span)
        .with_help("write what a wrong value breaks, or remove the clause");
    diag.clause = Some(ClauseProof {
        about,
        proof: ProofMethod::Compiler,
        runtime_check: false,
    });
    diag
}

fn residual_note(about: ClauseKind, file: &str, span: Span, message: String) -> Diagnostic {
    let mut diag = Diagnostic::error("E4003", message, file, span);
    diag.severity = Severity::Note;
    diag.clause = Some(ClauseProof {
        about,
        proof: ProofMethod::None,
        runtime_check: true,
    });
    diag
}

fn module_for_item(
    program: &ir::Program,
    item_modules: Option<&[Option<Vec<String>>]>,
    index: usize,
) -> String {
    if let Some(module) = item_modules
        .and_then(|mods| mods.get(index))
        .and_then(|module| module.as_ref())
    {
        return module.join(".");
    }
    if let Some(module) = &program.module {
        return module.join(".");
    }
    ROOT_MODULE.to_string()
}

fn file_for_module<'a>(
    module_files: Option<&'a BTreeMap<String, String>>,
    module_name: &str,
    fallback: &'a str,
) -> &'a str {
    module_files
        .and_then(|files| files.get(module_name).map(|path| path.as_str()))
        .unwrap_or(fallback)
}

/// The check of a clause at run time. `clause` is a copy for it.
fn contract_check(
    mut clause: ir::Expr,
    kind: &str,
    owner: &str,
    span: crate::span::Span,
    alloc: &mut IdAlloc,
) -> ir::Stmt {
    let message = contract_message(kind, owner);
    failed_elements::name_failed_elements(&mut clause, &message, alloc);
    ir::Stmt::Assert {
        expr: clause,
        message,
        span,
    }
}

fn contract_message(kind: &str, owner: &str) -> String {
    let owner = crate::type_names::written(owner);
    format!("contract_violation{{kind:{kind},owner:{owner}}}: {kind} failed in {owner}")
}

fn collect_invariant_specs(program: &ir::Program) -> BTreeMap<String, InvariantSpec> {
    let mut specs = BTreeMap::new();
    for item in &program.items {
        let ir::Item::Struct(strukt) = item else {
            continue;
        };
        let Some(invariant) = &strukt.invariant else {
            continue;
        };
        specs.insert(
            strukt.name.clone(),
            InvariantSpec {
                name: strukt.name.clone(),
                span: strukt.span,
                generics: strukt.generics.clone(),
                fields: strukt.fields.clone(),
                invariant: invariant.clone(),
            },
        );
    }
    specs
}

/// Prefix of the function that checks a struct invariant and builds the value.
pub(crate) const INVARIANT_HELPER_PREFIX: &str = "__aic_invariant_ctor_";

/// Prefix of the function that says whether a struct invariant holds.
pub(crate) const INVARIANT_HOLDS_PREFIX: &str = "__aic_invariant_holds_";

fn invariant_helper_name(struct_name: &str) -> String {
    format!("{INVARIANT_HELPER_PREFIX}{struct_name}")
}

/// The functions for each struct with an invariant: one that checks it and
/// builds the value, and one that only says whether it holds. Decoding calls
/// the second one, because a text from outside must not cause a panic. An
/// invariant that is proved needs no check, so there is no second function.
fn build_invariant_helpers(
    program: &mut ir::Program,
    specs: &BTreeMap<String, InvariantSpec>,
    constructors: &Constructors,
    alloc: &mut IdAlloc,
) -> Vec<ir::Function> {
    let mut helpers = Vec::new();

    for (name, spec) in specs {
        let ret_repr = if spec.generics.is_empty() {
            name.clone()
        } else {
            format!(
                "{}[{}]",
                name,
                spec.generics
                    .iter()
                    .map(|g| g.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let ret_type = intern_type(program, &ret_repr, alloc);

        let invariant_discharged = program.checked_proofs.is_none()
            && prove_invariant(&spec.fields, &spec.invariant, &*program) == ProofState::True;

        let mut invariant = spec.invariant.clone();
        constructors.check_in(&mut invariant, alloc);
        let mut stmts = Vec::new();
        if !invariant_discharged {
            let expr = clone_expr(&invariant, alloc);
            let span = spec.invariant.span;
            stmts.push(contract_check(expr, "invariant", &spec.name, span, alloc));
        }

        let tail = ir::Expr {
            node: ir::NodeId(alloc.next_node()),
            kind: ir::ExprKind::StructInit {
                name: spec.name.clone(),
                fields: spec
                    .fields
                    .iter()
                    .map(|field| {
                        (
                            field.name.clone(),
                            ir::Expr {
                                node: ir::NodeId(alloc.next_moved_node()),
                                kind: ir::ExprKind::Var(field.name.clone()),
                                span: field.span,
                            },
                            field.span,
                        )
                    })
                    .collect::<Vec<_>>(),
            },
            span: spec.span,
        };
        helpers.push(invariant_function(
            spec,
            invariant_helper_name(name),
            ret_type,
            stmts,
            tail,
            alloc,
        ));

        if !invariant_discharged {
            let bool_type = intern_type(program, "Bool", alloc);
            let holds = clone_expr(&invariant, alloc);
            helpers.push(invariant_function(
                spec,
                format!("{INVARIANT_HOLDS_PREFIX}{name}"),
                bool_type,
                Vec::new(),
                holds,
                alloc,
            ));
        }
    }

    helpers
}

/// A private function whose parameters are the fields of the struct.
fn invariant_function(
    spec: &InvariantSpec,
    name: String,
    ret_type: ir::TypeId,
    stmts: Vec<ir::Stmt>,
    tail: ir::Expr,
    alloc: &mut IdAlloc,
) -> ir::Function {
    let params = spec
        .fields
        .iter()
        .map(|field| ir::Param {
            symbol: ir::SymbolId(alloc.next_symbol()),
            name: field.name.clone(),
            attrs: Vec::new(),
            ty: field.ty,
            mutable_receiver: false,
            span: field.span,
        })
        .collect::<Vec<_>>();
    ir::Function {
        symbol: ir::SymbolId(alloc.next_symbol()),
        name,
        visibility: crate::ast::Visibility::Private,
        attrs: Vec::new(),
        is_async: false,
        is_unsafe: false,
        is_extern: false,
        extern_abi: None,
        is_intrinsic: false,
        intrinsic_abi: None,
        is_total: false,
        is_const: false,
        default_method: ir::DefaultMethod::None,
        generics: spec.generics.clone(),
        effect_variables: Vec::new(),
        params,
        ret_type,
        effects: Vec::new(),
        capabilities: Vec::new(),
        requires: None,
        ensures: None,
        requires_clause_count: 0,
        ensures_clause_count: 0,
        body: ir::Block {
            node: ir::NodeId(alloc.next_node()),
            stmts,
            tail: Some(Box::new(tail)),
            span: spec.span,
        },
        span: spec.span,
    }
}

fn lower_ensures_in_block(
    block: &mut ir::Block,
    ensures: &[ir::Expr],
    ret_type: ir::TypeId,
    function_name: &str,
    alloc: &mut IdAlloc,
    instrument_tail: bool,
) {
    let mut lowered_stmts = Vec::new();
    for stmt in std::mem::take(&mut block.stmts) {
        match stmt {
            ir::Stmt::Let {
                symbol,
                name,
                mutable,
                ty,
                pattern,
                mut expr,
                span,
            } => {
                lower_ensures_in_expr(&mut expr, ensures, ret_type, function_name, alloc);
                lowered_stmts.push(ir::Stmt::Let {
                    symbol,
                    name,
                    mutable,
                    ty,
                    pattern,
                    expr,
                    span,
                });
            }
            ir::Stmt::Assign {
                target,
                path,
                op,
                mut expr,
                span,
            } => {
                lower_ensures_in_expr(&mut expr, ensures, ret_type, function_name, alloc);
                lowered_stmts.push(ir::Stmt::Assign {
                    target,
                    path,
                    op,
                    expr,
                    span,
                });
            }
            ir::Stmt::Expr { mut expr, span } => {
                lower_ensures_in_expr(&mut expr, ensures, ret_type, function_name, alloc);
                lowered_stmts.push(ir::Stmt::Expr { expr, span });
            }
            ir::Stmt::Assert {
                mut expr,
                message,
                span,
            } => {
                lower_ensures_in_expr(&mut expr, ensures, ret_type, function_name, alloc);
                lowered_stmts.push(ir::Stmt::Assert {
                    expr,
                    message,
                    span,
                });
            }
            ir::Stmt::Return { expr, span } => {
                let mut lowered =
                    lower_exit_with_ensures(expr, span, ensures, ret_type, function_name, alloc);
                lowered_stmts.append(&mut lowered);
            }
        }
    }
    block.stmts = lowered_stmts;

    if instrument_tail {
        let tail_expr = block.tail.take().map(|tail| *tail);
        let mut lowered = lower_exit_with_ensures(
            tail_expr,
            block.span,
            ensures,
            ret_type,
            function_name,
            alloc,
        );
        block.stmts.append(&mut lowered);
        block.tail = None;
    } else if let Some(tail) = &mut block.tail {
        lower_ensures_in_expr(tail, ensures, ret_type, function_name, alloc);
    }
}

fn lower_ensures_in_expr(
    expr: &mut ir::Expr,
    ensures: &[ir::Expr],
    ret_type: ir::TypeId,
    function_name: &str,
    alloc: &mut IdAlloc,
) {
    match &mut expr.kind {
        ir::ExprKind::Call { callee, args, .. } => {
            lower_ensures_in_expr(callee, ensures, ret_type, function_name, alloc);
            for arg in args {
                lower_ensures_in_expr(arg, ensures, ret_type, function_name, alloc);
            }
        }
        ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                lower_ensures_in_expr(arg, ensures, ret_type, function_name, alloc);
            }
        }
        // `return` inside a closure leaves the closure, not the function, so
        // the function's `ensures` does not apply there.
        ir::ExprKind::Closure { .. } => {}
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            lower_ensures_in_expr(cond, ensures, ret_type, function_name, alloc);
            lower_ensures_in_block(then_block, ensures, ret_type, function_name, alloc, false);
            lower_ensures_in_block(else_block, ensures, ret_type, function_name, alloc, false);
        }
        ir::ExprKind::While { cond, body, .. } => {
            lower_ensures_in_expr(cond, ensures, ret_type, function_name, alloc);
            lower_ensures_in_block(body, ensures, ret_type, function_name, alloc, false);
        }
        ir::ExprKind::Loop { body, .. } => {
            lower_ensures_in_block(body, ensures, ret_type, function_name, alloc, false);
        }
        ir::ExprKind::Break { expr, .. } => {
            if let Some(expr) = expr {
                lower_ensures_in_expr(expr, ensures, ret_type, function_name, alloc);
            }
        }
        ir::ExprKind::Return { expr: value } => {
            // `return e` in expression position becomes
            // `return { let r = e; assert ensures(r); r }`. The block is an
            // `UnsafeBlock` because lowered IR has no other block expression;
            // lowering runs after type and effect checking, so the marker only
            // means "evaluate these statements, then the tail".
            let span = expr.span;
            let mut stmts = lower_exit_with_ensures(
                value.take().map(|value| *value),
                span,
                ensures,
                ret_type,
                function_name,
                alloc,
            );
            let Some(ir::Stmt::Return {
                expr: Some(result), ..
            }) = stmts.pop()
            else {
                unreachable!("lower_exit_with_ensures ends with `return result`");
            };
            *value = Some(Box::new(ir::Expr {
                node: ir::NodeId(alloc.next_node()),
                kind: ir::ExprKind::UnsafeBlock {
                    block: ir::Block {
                        node: ir::NodeId(alloc.next_node()),
                        stmts,
                        tail: Some(Box::new(result)),
                        span,
                    },
                },
                span,
            }));
        }
        ir::ExprKind::Continue { .. } => {}
        ir::ExprKind::Match { expr, arms } => {
            lower_ensures_in_expr(expr, ensures, ret_type, function_name, alloc);
            for arm in arms {
                for expr in arm.guard.iter_mut().chain([&mut arm.body]) {
                    lower_ensures_in_expr(expr, ensures, ret_type, function_name, alloc);
                }
            }
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            lower_ensures_in_expr(lhs, ensures, ret_type, function_name, alloc);
            lower_ensures_in_expr(rhs, ensures, ret_type, function_name, alloc);
        }
        ir::ExprKind::Unary { expr, .. } => {
            lower_ensures_in_expr(expr, ensures, ret_type, function_name, alloc);
        }
        ir::ExprKind::Borrow { expr, .. } => {
            lower_ensures_in_expr(expr, ensures, ret_type, function_name, alloc);
        }
        ir::ExprKind::Await { expr } => {
            lower_ensures_in_expr(expr, ensures, ret_type, function_name, alloc);
        }
        ir::ExprKind::Try { expr } => {
            lower_ensures_in_expr(expr, ensures, ret_type, function_name, alloc);
        }
        ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
            lower_ensures_in_block(block, ensures, ret_type, function_name, alloc, false);
        }
        ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields.iter_mut() {
                lower_ensures_in_expr(value, ensures, ret_type, function_name, alloc);
            }
        }
        ir::ExprKind::FieldAccess { base, .. } => {
            lower_ensures_in_expr(base, ensures, ret_type, function_name, alloc);
        }
        ir::ExprKind::Int(_, ..)
        | ir::ExprKind::Float(_, ..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_) => {}
    }
}

fn lower_exit_with_ensures(
    expr: Option<ir::Expr>,
    span: crate::span::Span,
    ensures: &[ir::Expr],
    ret_type: ir::TypeId,
    function_name: &str,
    alloc: &mut IdAlloc,
) -> Vec<ir::Stmt> {
    let mut exit_expr = expr.unwrap_or_else(|| ir::Expr {
        node: ir::NodeId(alloc.next_node()),
        kind: ir::ExprKind::Unit,
        span,
    });
    lower_ensures_in_expr(&mut exit_expr, ensures, ret_type, function_name, alloc);

    let result_symbol = ir::SymbolId(alloc.next_symbol());
    let result_name = format!("__aic_result_{}", result_symbol.0);
    let let_stmt = ir::Stmt::Let {
        symbol: result_symbol,
        name: result_name.clone(),
        mutable: false,
        ty: Some(ret_type),
        pattern: None,
        expr: exit_expr,
        span,
    };
    // One assert per residual clause, in source order: the first violated
    // clause panics, at its own location.
    let assert_stmts = ensures
        .iter()
        .map(|clause| {
            let mut expr = clone_expr(clause, alloc);
            names::name_result(&mut expr, &result_name);
            contract_check(expr, "ensures", function_name, span, alloc)
        })
        .collect::<Vec<_>>();
    let return_stmt = ir::Stmt::Return {
        expr: Some(ir::Expr {
            node: ir::NodeId(alloc.next_moved_node()),
            kind: ir::ExprKind::Var(result_name),
            span,
        }),
        span,
    };
    let mut stmts = Vec::with_capacity(assert_stmts.len() + 2);
    stmts.push(let_stmt);
    stmts.extend(assert_stmts);
    stmts.push(return_stmt);
    stmts
}

struct IdAlloc {
    next_symbol: u32,
    next_node: u32,
    next_type: u32,
    /// The new expressions that move a value out of a local.
    moved_nodes: Vec<ir::NodeId>,
    /// The expressions of a clause and their copies in the checks.
    copied_nodes: Vec<(ir::NodeId, ir::NodeId)>,
}

impl IdAlloc {
    fn from_program(program: &ir::Program) -> Self {
        let next_symbol = program.symbols.iter().map(|s| s.id.0).max().unwrap_or(0) + 1;
        let next_node = max_node(program) + 1;
        let next_type = program.types.iter().map(|t| t.id.0).max().unwrap_or(0) + 1;
        Self {
            next_symbol,
            next_node,
            next_type,
            moved_nodes: Vec::new(),
            copied_nodes: Vec::new(),
        }
    }

    fn next_symbol(&mut self) -> u32 {
        let out = self.next_symbol;
        self.next_symbol += 1;
        out
    }

    fn next_node(&mut self) -> u32 {
        let out = self.next_node;
        self.next_node += 1;
        out
    }

    /// The node of a copy of the expression `original`.
    fn next_copy_node(&mut self, original: ir::NodeId) -> ir::NodeId {
        let copy = ir::NodeId(self.next_node());
        self.copied_nodes.push((original, copy));
        copy
    }

    /// The node of an expression whose value leaves the local it names.
    fn next_moved_node(&mut self) -> u32 {
        let node = self.next_node();
        self.moved_nodes.push(ir::NodeId(node));
        node
    }

    fn next_type(&mut self) -> u32 {
        let out = self.next_type;
        self.next_type += 1;
        out
    }
}

fn intern_type(program: &mut ir::Program, repr: &str, alloc: &mut IdAlloc) -> ir::TypeId {
    if let Some(existing) = program.types.iter().find(|ty| ty.repr == repr) {
        return existing.id;
    }

    let id = ir::TypeId(alloc.next_type());
    program.types.push(ir::TypeDef {
        id,
        repr: repr.to_string(),
    });
    id
}

fn max_node(program: &ir::Program) -> u32 {
    let mut max = 0;
    for item in &program.items {
        for func in item.functions_with_code() {
            max = max.max(max_node_block(&func.body));
            if let Some(req) = &func.requires {
                max = max.max(max_node_expr(req));
            }
            if let Some(ens) = &func.ensures {
                max = max.max(max_node_expr(ens));
            }
        }
        if let ir::Item::Struct(s) = item {
            if let Some(inv) = &s.invariant {
                max = max.max(max_node_expr(inv));
            }
        }
    }
    // The verifiers know facts about these too.
    for inherited in program.inherited_contracts.values() {
        for func in inherited.weaker.iter().chain(&inherited.for_callers) {
            max = max.max(func.body.node.allocation_id());
            for clause in func.requires.iter().chain(&func.ensures) {
                max = max.max(max_node_expr(clause));
            }
        }
    }
    max
}

fn max_node_block(block: &ir::Block) -> u32 {
    let mut max = block.node.allocation_id();
    for stmt in &block.stmts {
        match stmt {
            ir::Stmt::Let { expr, .. } => max = max.max(max_node_expr(expr)),
            ir::Stmt::Assign { expr, .. } => max = max.max(max_node_expr(expr)),
            ir::Stmt::Expr { expr, .. } => max = max.max(max_node_expr(expr)),
            ir::Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    max = max.max(max_node_expr(expr));
                }
            }
            ir::Stmt::Assert { expr, .. } => max = max.max(max_node_expr(expr)),
        }
    }
    if let Some(tail) = &block.tail {
        max = max.max(max_node_expr(tail));
    }
    max
}

fn max_node_expr(expr: &ir::Expr) -> u32 {
    let mut max = expr.node.allocation_id();
    match &expr.kind {
        ir::ExprKind::Call { callee, args, .. } => {
            max = max.max(max_node_expr(callee));
            for arg in args {
                max = max.max(max_node_expr(arg));
            }
        }
        ir::ExprKind::Closure { body, .. } => {
            max = max.max(max_node_block(body));
        }
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            max = max.max(max_node_expr(cond));
            max = max.max(max_node_block(then_block));
            max = max.max(max_node_block(else_block));
        }
        ir::ExprKind::Match { expr, arms } => {
            max = max.max(max_node_expr(expr));
            for arm in arms {
                max = max.max(max_node_pattern(&arm.pattern));
                if let Some(guard) = &arm.guard {
                    max = max.max(max_node_expr(guard));
                }
                max = max.max(max_node_expr(&arm.body));
            }
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            max = max.max(max_node_expr(lhs));
            max = max.max(max_node_expr(rhs));
        }
        ir::ExprKind::Unary { expr, .. } => {
            max = max.max(max_node_expr(expr));
        }
        ir::ExprKind::Borrow { expr, .. } => {
            max = max.max(max_node_expr(expr));
        }
        ir::ExprKind::Await { expr } | ir::ExprKind::Try { expr } => {
            max = max.max(max_node_expr(expr));
        }
        ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
            max = max.max(max_node_block(block));
        }
        ir::ExprKind::StructInit { fields, .. } => {
            for (_, expr, _) in fields {
                max = max.max(max_node_expr(expr));
            }
        }
        ir::ExprKind::FieldAccess { base, .. } => {
            max = max.max(max_node_expr(base));
        }
        ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                max = max.max(max_node_expr(arg));
            }
        }
        ir::ExprKind::While { cond, body, .. } => {
            max = max.max(max_node_expr(cond));
            max = max.max(max_node_block(body));
        }
        ir::ExprKind::Loop { body, .. } => {
            max = max.max(max_node_block(body));
        }
        ir::ExprKind::Break { expr, .. } | ir::ExprKind::Return { expr } => {
            if let Some(expr) = expr {
                max = max.max(max_node_expr(expr));
            }
        }
        ir::ExprKind::Int(_, ..)
        | ir::ExprKind::Float(_, ..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_)
        | ir::ExprKind::Continue { .. } => {}
    }
    max
}

fn max_node_pattern(pattern: &ir::Pattern) -> u32 {
    let mut max = pattern.node.allocation_id();
    match &pattern.kind {
        ir::PatternKind::Or { patterns } => {
            for part in patterns {
                max = max.max(max_node_pattern(part));
            }
        }
        ir::PatternKind::Variant { args, .. } => {
            for arg in args {
                max = max.max(max_node_pattern(arg));
            }
        }
        ir::PatternKind::Struct { fields, .. } => {
            for field in fields {
                max = max.max(max_node_pattern(&field.pattern));
            }
        }
        ir::PatternKind::Binding { pattern, .. } => {
            max = max.max(max_node_pattern(pattern));
        }
        ir::PatternKind::Float(_) | ir::PatternKind::Range { .. } => {}
        ir::PatternKind::Wildcard
        | ir::PatternKind::Var(_)
        | ir::PatternKind::Int(_, ..)
        | ir::PatternKind::Bool(_)
        | ir::PatternKind::Char(_)
        | ir::PatternKind::String(_)
        | ir::PatternKind::Unit => {}
    }
    max
}

fn clone_expr(expr: &ir::Expr, alloc: &mut IdAlloc) -> ir::Expr {
    let kind = match &expr.kind {
        ir::ExprKind::Int(v, meta) => ir::ExprKind::Int(*v, meta.clone()),
        ir::ExprKind::Float(v, meta) => ir::ExprKind::Float(*v, meta.clone()),
        ir::ExprKind::Bool(v) => ir::ExprKind::Bool(*v),
        ir::ExprKind::Char(v) => ir::ExprKind::Char(*v),
        ir::ExprKind::String(v) => ir::ExprKind::String(v.clone()),
        ir::ExprKind::Unit => ir::ExprKind::Unit,
        ir::ExprKind::Var(v) => ir::ExprKind::Var(v.clone()),
        ir::ExprKind::Call {
            callee,
            args,
            arg_names,
            symbol,
            type_args,
            is_path,
        } => ir::ExprKind::Call {
            is_path: *is_path,
            callee: Box::new(clone_expr(callee, alloc)),
            args: args.iter().map(|a| clone_expr(a, alloc)).collect(),
            arg_names: arg_names.clone(),
            symbol: *symbol,
            type_args: type_args.clone(),
        },
        ir::ExprKind::TemplateLiteral { template, args } => ir::ExprKind::TemplateLiteral {
            template: template.clone(),
            args: args.iter().map(|a| clone_expr(a, alloc)).collect(),
        },
        ir::ExprKind::Closure {
            params,
            ret_type,
            body,
        } => ir::ExprKind::Closure {
            params: params.clone(),
            ret_type: *ret_type,
            body: clone_block(body, alloc),
        },
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => ir::ExprKind::If {
            cond: Box::new(clone_expr(cond, alloc)),
            then_block: clone_block(then_block, alloc),
            else_block: clone_block(else_block, alloc),
        },
        ir::ExprKind::While { cond, body, label } => ir::ExprKind::While {
            label: label.clone(),
            cond: Box::new(clone_expr(cond, alloc)),
            body: clone_block(body, alloc),
        },
        ir::ExprKind::Loop { body, label } => ir::ExprKind::Loop {
            label: label.clone(),
            body: clone_block(body, alloc),
        },
        ir::ExprKind::Break { expr, label } => ir::ExprKind::Break {
            label: label.clone(),
            expr: expr.as_ref().map(|expr| Box::new(clone_expr(expr, alloc))),
        },
        ir::ExprKind::Return { expr } => ir::ExprKind::Return {
            expr: expr.as_ref().map(|expr| Box::new(clone_expr(expr, alloc))),
        },
        ir::ExprKind::Continue { label } => ir::ExprKind::Continue {
            label: label.clone(),
        },
        ir::ExprKind::Match { expr, arms } => ir::ExprKind::Match {
            expr: Box::new(clone_expr(expr, alloc)),
            arms: arms
                .iter()
                .map(|arm| ir::MatchArm {
                    pattern: clone_pattern(&arm.pattern, alloc),
                    guard: arm.guard.as_ref().map(|g| clone_expr(g, alloc)),
                    body: clone_expr(&arm.body, alloc),
                    span: arm.span,
                })
                .collect(),
        },
        ir::ExprKind::Binary { op, lhs, rhs } => ir::ExprKind::Binary {
            op: *op,
            lhs: Box::new(clone_expr(lhs, alloc)),
            rhs: Box::new(clone_expr(rhs, alloc)),
        },
        ir::ExprKind::Unary { op, expr } => ir::ExprKind::Unary {
            op: *op,
            expr: Box::new(clone_expr(expr, alloc)),
        },
        ir::ExprKind::Borrow { mutable, expr } => ir::ExprKind::Borrow {
            mutable: *mutable,
            expr: Box::new(clone_expr(expr, alloc)),
        },
        ir::ExprKind::Await { expr } => ir::ExprKind::Await {
            expr: Box::new(clone_expr(expr, alloc)),
        },
        ir::ExprKind::Try { expr } => ir::ExprKind::Try {
            expr: Box::new(clone_expr(expr, alloc)),
        },
        ir::ExprKind::UnsafeBlock { block } => ir::ExprKind::UnsafeBlock {
            block: clone_block(block, alloc),
        },
        ir::ExprKind::Block { block } => ir::ExprKind::Block {
            block: clone_block(block, alloc),
        },
        ir::ExprKind::StructInit { name, fields } => ir::ExprKind::StructInit {
            name: name.clone(),
            fields: fields
                .iter()
                .map(|(name, expr, span)| (name.clone(), clone_expr(expr, alloc), *span))
                .collect(),
        },
        ir::ExprKind::FieldAccess { base, field } => ir::ExprKind::FieldAccess {
            base: Box::new(clone_expr(base, alloc)),
            field: field.clone(),
        },
    };

    ir::Expr {
        node: alloc.next_copy_node(expr.node),
        kind,
        span: expr.span,
    }
}

fn clone_block(block: &ir::Block, alloc: &mut IdAlloc) -> ir::Block {
    ir::Block {
        node: ir::NodeId(alloc.next_node()),
        stmts: block
            .stmts
            .iter()
            .map(|stmt| match stmt {
                ir::Stmt::Let {
                    symbol,
                    name,
                    mutable,
                    ty,
                    pattern,
                    expr,
                    span,
                } => ir::Stmt::Let {
                    symbol: *symbol,
                    name: name.clone(),
                    mutable: *mutable,
                    ty: *ty,
                    pattern: pattern.clone(),
                    expr: clone_expr(expr, alloc),
                    span: *span,
                },
                ir::Stmt::Assign {
                    target,
                    path,
                    op,
                    expr,
                    span,
                } => ir::Stmt::Assign {
                    target: target.clone(),
                    path: path.clone(),
                    op: *op,
                    expr: clone_expr(expr, alloc),
                    span: *span,
                },
                ir::Stmt::Expr { expr, span } => ir::Stmt::Expr {
                    expr: clone_expr(expr, alloc),
                    span: *span,
                },
                ir::Stmt::Return { expr, span } => ir::Stmt::Return {
                    expr: expr.as_ref().map(|e| clone_expr(e, alloc)),
                    span: *span,
                },
                ir::Stmt::Assert {
                    expr,
                    message,
                    span,
                } => ir::Stmt::Assert {
                    expr: clone_expr(expr, alloc),
                    message: message.clone(),
                    span: *span,
                },
            })
            .collect(),
        tail: block.tail.as_ref().map(|e| Box::new(clone_expr(e, alloc))),
        span: block.span,
    }
}

fn clone_pattern(pattern: &ir::Pattern, alloc: &mut IdAlloc) -> ir::Pattern {
    let kind = match &pattern.kind {
        ir::PatternKind::Wildcard => ir::PatternKind::Wildcard,
        ir::PatternKind::Var(v) => ir::PatternKind::Var(v.clone()),
        ir::PatternKind::Int(v, meta) => ir::PatternKind::Int(*v, meta.clone()),
        ir::PatternKind::Bool(v) => ir::PatternKind::Bool(*v),
        ir::PatternKind::Char(v) => ir::PatternKind::Char(*v),
        ir::PatternKind::String(v) => ir::PatternKind::String(v.clone()),
        ir::PatternKind::Unit => ir::PatternKind::Unit,
        ir::PatternKind::Float(v) => ir::PatternKind::Float(*v),
        ir::PatternKind::Range {
            start,
            end,
            inclusive,
        } => ir::PatternKind::Range {
            start: start.clone(),
            end: end.clone(),
            inclusive: *inclusive,
        },
        ir::PatternKind::Binding { name, pattern } => ir::PatternKind::Binding {
            name: name.clone(),
            pattern: Box::new(clone_pattern(pattern, alloc)),
        },
        ir::PatternKind::Or { patterns } => ir::PatternKind::Or {
            patterns: patterns.iter().map(|p| clone_pattern(p, alloc)).collect(),
        },
        ir::PatternKind::Variant { name, args } => ir::PatternKind::Variant {
            name: name.clone(),
            args: args.iter().map(|a| clone_pattern(a, alloc)).collect(),
        },
        ir::PatternKind::Struct {
            name,
            fields,
            has_rest,
        } => ir::PatternKind::Struct {
            name: name.clone(),
            fields: fields
                .iter()
                .map(|field| ir::StructPatternField {
                    name: field.name.clone(),
                    pattern: clone_pattern(&field.pattern, alloc),
                })
                .collect(),
            has_rest: *has_rest,
        },
    };
    ir::Pattern {
        node: ir::NodeId(alloc.next_node()),
        kind,
        span: pattern.span,
    }
}

#[cfg(test)]
mod tests {
    use crate::ir;
    use crate::{ir_builder::build, parser::parse};

    use super::{lower_runtime_asserts, verify_static};

    #[test]
    fn no_contracts_still_preserves_proofs_and_initializes_measure_metadata() {
        let (ast, diagnostics) = parse("fn id(x: Int) -> Int { x }", "test.aic");
        assert!(diagnostics.is_empty());
        let mut checked = build(&ast.unwrap());
        checked
            .measured_calls
            .insert(ir::NodeId(99), "prior".into());
        let lowered = super::lower_with_proofs(&checked, Some(Default::default()));
        assert!(lowered.checked_proofs.is_some());
        assert!(lowered.measured_calls.is_empty());
        assert_eq!(checked.measured_calls.len(), 1);
        assert!(checked.checked_proofs.is_none());
        assert_eq!(
            serde_json::to_vec(&lowered).unwrap(),
            serde_json::to_vec(&checked).unwrap()
        );

        let (ast, diagnostics) = parse("fn id(x: Bool) -> Bool { x }", "test.aic");
        assert!(diagnostics.is_empty());
        let checked = build(&ast.unwrap());
        assert!(!checked.types.iter().any(|ty| ty.repr == "Int"));
        let lowered = lower_runtime_asserts(&checked);
        assert!(lowered.types.iter().any(|ty| ty.repr == "Int"));
    }

    #[test]
    fn static_contract_false_is_reported() {
        let src = "fn f() -> Int ensures false { 1 }";
        let (program, d) = parse(src, "test.aic");
        assert!(d.is_empty());
        let ir = build(&program.expect("program"));
        let diags = verify_static(&ir, "test.aic");
        assert!(diags.iter().any(|d| d.code == "E4002"));
    }

    #[test]
    fn residual_lowering_only_reproves_open_clauses() {
        use super::{Constructors, IdAlloc, TypeNames, VerifiedClauses};
        use std::cell::Cell;

        // Both provers ask for the parameter type on entry.
        struct Types<'a>(&'a ir::Program, Cell<usize>);
        impl TypeNames for Types<'_> {
            fn type_name(&self, id: ir::TypeId) -> Option<&str> {
                self.1.set(self.1.get() + 1);
                self.0.type_name(id)
            }
        }
        for (clauses, count, all_proved) in [
            ("requires true ensures result >= 0", 2, true),
            (
                "requires x >= 0 requires true ensures result >= 0 ensures result == x",
                2,
                false,
            ),
            ("requires x >= 0 ensures result == x", 0, false),
            (
                "requires x >= 0 requires true ensures result >= 0 ensures result == old(x)",
                0,
                false,
            ),
            (
                "effects { panic } requires true ensures result >= 0",
                0,
                false,
            ),
        ] {
            let src = format!("fn f(x: Int) -> Int {clauses} {{ if x < 0 {{ 0 }} else {{ x }} }}");
            let (ast, diagnostics) = parse(&src, "test.aic");
            assert!(diagnostics.is_empty(), "{clauses}: {diagnostics:?}");
            let program = build(&ast.expect("program"));
            let mut known = VerifiedClauses::default();
            let diagnostics =
                super::verify_for_build(&program, "test.aic", None, None, Some(&mut known));
            assert!(
                !crate::driver::has_errors(&diagnostics),
                "{clauses}: {diagnostics:?}"
            );
            assert_eq!(known.proved.len(), count, "{clauses}");
            let ir::Item::Function(func) = &program.items[0] else {
                unreachable!()
            };
            let lower = |verified| {
                let types = Types(&program, Cell::new(0));
                let mut lowered = func.clone();
                super::lower_function_contracts(
                    &mut lowered,
                    (&types, false, verified),
                    &Constructors::of(&Default::default(), Default::default()),
                    &mut Default::default(),
                    &mut IdAlloc::from_program(&program),
                );
                (types.1.get(), serde_json::to_vec(&lowered).unwrap())
            };
            let (before, original) = lower(None);
            let (after, candidate) = lower(Some(&known));
            assert_eq!(original, candidate, "{clauses}");
            assert_eq!(after == 0, all_proved, "{clauses}");
            assert_eq!(after < before, count != 0, "{clauses}");
        }
    }

    fn impl_methods(program: &ir::Program) -> Vec<&ir::Function> {
        program
            .items
            .iter()
            .filter_map(|item| match item {
                ir::Item::Impl(impl_def) => Some(impl_def.methods.iter()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    fn assert_messages(func: &ir::Function) -> Vec<String> {
        func.body
            .stmts
            .iter()
            .filter_map(|stmt| match stmt {
                ir::Stmt::Assert { message, .. } => Some(message.clone()),
                _ => None,
            })
            .collect()
    }

    const METHOD_CONTRACTS_SRC: &str = r#"
trait Score[T] {
    fn score(self: T, bonus: Int) -> Int requires bonus >= 0;
}
struct Acct { bal: Int }
impl Acct {
    fn withdraw(self: Acct, amt: Int) -> Int requires amt <= self.bal ensures result >= 0 {
        self.bal - amt
    }
    fn plain(self: Acct) -> Int { self.bal }
    fn always_bad(self: Acct) -> Int requires false { 0 }
}
impl Score[Acct] {
    fn score(self: Acct, bonus: Int) -> Int requires bonus >= 0 { self.bal + bonus }
}
fn main() -> Int { 0 }
"#;

    #[test]
    fn static_verification_covers_inherent_and_trait_impl_methods() {
        let (program, d) = parse(METHOD_CONTRACTS_SRC, "test.aic");
        assert!(d.is_empty(), "{d:#?}");
        let ir = build(&program.expect("program"));
        let diags = verify_static(&ir, "test.aic");
        let messages: Vec<(String, String)> = diags
            .iter()
            .map(|d| (d.code.clone(), d.message.clone()))
            .collect();
        for expected in [
            (
                "E4003",
                "requires contract for 'Acct::withdraw' kept as residual runtime obligation",
            ),
            (
                "E4003",
                "ensures contract for 'Acct::withdraw' kept as residual runtime obligation",
            ),
            (
                "E4001",
                "requires contract for 'Acct::always_bad' is always false",
            ),
            (
                "E4003",
                "requires contract for 'Acct::score' kept as residual runtime obligation",
            ),
        ] {
            assert!(
                messages.contains(&(expected.0.to_string(), expected.1.to_string())),
                "missing {expected:?} in {messages:#?}"
            );
        }
        assert!(!messages.iter().any(|(_, m)| m.contains("'Acct::plain'")));
    }

    #[test]
    fn lowering_inserts_asserts_into_impl_methods_with_method_owner() {
        let (program, d) = parse(METHOD_CONTRACTS_SRC, "test.aic");
        assert!(d.is_empty(), "{d:#?}");
        let ir = build(&program.expect("program"));
        let lowered = lower_runtime_asserts(&ir);
        let methods = impl_methods(&lowered);
        let by_name = |name: &str| {
            methods
                .iter()
                .find(|m| m.name == name)
                .copied()
                .unwrap_or_else(|| panic!("missing method {name}"))
        };

        let withdraw = assert_messages(by_name("Acct::withdraw"));
        assert_eq!(
            withdraw.first().map(String::as_str),
            Some("contract_violation{kind:requires,owner:Acct::withdraw}: requires failed in Acct::withdraw")
        );
        assert!(
            withdraw
                .iter()
                .any(|m| m.starts_with("contract_violation{kind:ensures,owner:Acct::withdraw}")),
            "withdraw asserts={withdraw:#?}"
        );
        assert_eq!(
            assert_messages(by_name("Acct::score")),
            vec!["contract_violation{kind:requires,owner:Acct::score}: requires failed in Acct::score"]
        );
        assert!(assert_messages(by_name("Acct::plain")).is_empty());
    }

    #[test]
    fn lowering_routes_struct_literals_in_methods_through_invariant_helper() {
        let src = r#"
struct Positive { n: Int } invariant n > 0
struct Factory { seed: Int }
impl Factory {
    fn make(self: Factory) -> Positive { Positive { n: self.seed } }
}
fn main() -> Int { 0 }
"#;
        let (program, d) = parse(src, "test.aic");
        assert!(d.is_empty(), "{d:#?}");
        let ir = build(&program.expect("program"));
        let lowered = lower_runtime_asserts(&ir);
        let make = impl_methods(&lowered)
            .into_iter()
            .find(|m| m.name == "Factory::make")
            .expect("make");
        let tail = make.body.tail.as_ref().expect("tail");
        match &tail.kind {
            ir::ExprKind::Call { callee, .. } => match &callee.kind {
                ir::ExprKind::Var(name) => assert_eq!(name, "__aic_invariant_ctor_Positive"),
                other => panic!("unexpected callee {other:?}"),
            },
            other => panic!("struct literal was not rewritten: {other:?}"),
        }
    }

    #[test]
    fn lowered_method_nodes_do_not_collide_with_existing_ids() {
        let (program, d) = parse(METHOD_CONTRACTS_SRC, "test.aic");
        assert!(d.is_empty(), "{d:#?}");
        let ir = build(&program.expect("program"));
        let before = super::max_node(&ir);
        let lowered = lower_runtime_asserts(&ir);
        let withdraw = impl_methods(&lowered)
            .into_iter()
            .find(|m| m.name == "Acct::withdraw")
            .expect("withdraw");
        let ir::Stmt::Assert { expr, .. } = &withdraw.body.stmts[0] else {
            panic!("expected requires assert first");
        };
        assert!(
            expr.node.0 > before,
            "cloned contract reused node id {}",
            expr.node.0
        );
    }

    #[test]
    fn lowering_inserts_asserts() {
        let src = "fn f(x: Int) -> Int requires x > 0 ensures result > 0 { x }";
        let (program, d) = parse(src, "test.aic");
        assert!(d.is_empty());
        let ir = build(&program.expect("program"));
        let lowered = lower_runtime_asserts(&ir);
        let func = match &lowered.items[0] {
            ir::Item::Function(f) => f,
            _ => panic!(),
        };
        assert!(func
            .body
            .stmts
            .iter()
            .any(|s| matches!(s, ir::Stmt::Assert { .. })));
    }

    #[test]
    fn lowering_skips_discharged_requires_and_ensures() {
        let src = "fn id(x: Int) -> Int requires x == x ensures result == result { x }";
        let (program, d) = parse(src, "test.aic");
        assert!(d.is_empty());
        let ir = build(&program.expect("program"));
        let lowered = lower_runtime_asserts(&ir);
        let func = match &lowered.items[0] {
            ir::Item::Function(f) => f,
            _ => panic!(),
        };
        assert!(
            !func
                .body
                .stmts
                .iter()
                .any(|stmt| matches!(stmt, ir::Stmt::Assert { .. })),
            "lowered={:#?}",
            func.body
        );
    }

    #[test]
    fn static_verifier_discharges_abs_postcondition() {
        let src = r#"
fn abs(x: Int) -> Int ensures result >= 0 {
    if x >= 0 { x } else { 0 - x }
}
"#;
        let (program, d) = parse(src, "test.aic");
        assert!(d.is_empty());
        let ir = build(&program.expect("program"));
        let diags = verify_static(&ir, "test.aic");
        assert!(
            !diags.iter().any(|d| d.code == "E4002"),
            "diags={:#?}",
            diags
        );
        assert!(
            diags.iter().any(|d| d.code == "E4005"),
            "diags={:#?}",
            diags
        );
    }

    #[test]
    fn static_verifier_keeps_unknown_obligations_runtime_checked() {
        let src = r#"
fn choose(x: Int, y: Int) -> Int ensures result >= y {
    x
}
"#;
        let (program, d) = parse(src, "test.aic");
        assert!(d.is_empty());
        let ir = build(&program.expect("program"));
        let diags = verify_static(&ir, "test.aic");
        assert!(
            !diags.iter().any(|d| d.code == "E4002"),
            "diags={:#?}",
            diags
        );
        assert!(
            !diags.iter().any(|d| d.code == "E4005"),
            "diags={:#?}",
            diags
        );
        assert!(
            diags.iter().any(|d| d.code == "E4003"),
            "diags={:#?}",
            diags
        );
    }

    #[test]
    fn lowering_instruments_ensures_on_explicit_returns() {
        let src = r#"
fn f(x: Int) -> Int ensures result >= 0 {
    if x >= 0 {
        return x;
    } else {
        return 0 - x;
    };
    0
}
"#;
        let (program, d) = parse(src, "test.aic");
        assert!(d.is_empty());
        let ir = build(&program.expect("program"));
        let lowered = lower_runtime_asserts(&ir);
        let func = match &lowered.items[0] {
            ir::Item::Function(f) => f,
            _ => panic!(),
        };
        assert!(
            count_asserts_in_block(&func.body) >= 2,
            "lowered={:#?}",
            func.body
        );
    }

    #[test]
    fn lowering_rewrites_struct_init_to_invariant_helper() {
        let src = r#"
struct NonEmpty {
    value: Int,
} invariant value > 0

fn make(x: Int) -> NonEmpty {
    NonEmpty { value: x }
}
"#;
        let (program, d) = parse(src, "test.aic");
        assert!(d.is_empty(), "parse diagnostics={:#?}", d);
        let ir = build(&program.expect("program"));
        let lowered = lower_runtime_asserts(&ir);

        let helper = lowered
            .items
            .iter()
            .find_map(|item| match item {
                ir::Item::Function(func) if func.name == "__aic_invariant_ctor_NonEmpty" => {
                    Some(func)
                }
                _ => None,
            })
            .expect("missing synthesized invariant helper");
        assert!(
            helper
                .body
                .stmts
                .iter()
                .any(|stmt| matches!(stmt, ir::Stmt::Assert { .. })),
            "helper body should assert invariant"
        );

        let make_fn = lowered
            .items
            .iter()
            .find_map(|item| match item {
                ir::Item::Function(func) if func.name == "make" => Some(func),
                _ => None,
            })
            .expect("missing make function");
        let tail = make_fn.body.tail.as_ref().expect("make tail");
        let ir::ExprKind::Call { callee, .. } = &tail.kind else {
            panic!("expected tail call to invariant helper");
        };
        let ir::ExprKind::Var(name) = &callee.kind else {
            panic!("expected callee var");
        };
        assert_eq!(name, "__aic_invariant_ctor_NonEmpty");
    }

    fn count_asserts_in_block(block: &ir::Block) -> usize {
        let mut count = 0;
        for stmt in &block.stmts {
            match stmt {
                ir::Stmt::Assert { .. } => count += 1,
                ir::Stmt::Let { expr, .. }
                | ir::Stmt::Assign { expr, .. }
                | ir::Stmt::Expr { expr, .. } => {
                    count += count_asserts_in_expr(expr);
                }
                ir::Stmt::Return {
                    expr: Some(expr), ..
                } => {
                    count += count_asserts_in_expr(expr);
                }
                ir::Stmt::Return { expr: None, .. } => {}
            }
        }
        if let Some(tail) = &block.tail {
            count += count_asserts_in_expr(tail);
        }
        count
    }

    fn count_asserts_in_expr(expr: &ir::Expr) -> usize {
        match &expr.kind {
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                count_asserts_in_expr(cond)
                    + count_asserts_in_block(then_block)
                    + count_asserts_in_block(else_block)
            }
            ir::ExprKind::While { cond, body, .. } => {
                count_asserts_in_expr(cond) + count_asserts_in_block(body)
            }
            ir::ExprKind::Loop { body, .. } => count_asserts_in_block(body),
            ir::ExprKind::Break { expr, .. } | ir::ExprKind::Return { expr } => {
                expr.as_ref().map_or(0, |expr| count_asserts_in_expr(expr))
            }
            ir::ExprKind::Continue { .. } => 0,
            ir::ExprKind::Match { expr, arms } => {
                count_asserts_in_expr(expr)
                    + arms
                        .iter()
                        .map(|arm| count_asserts_in_expr(&arm.body))
                        .sum::<usize>()
            }
            ir::ExprKind::Call { callee, args, .. } => {
                count_asserts_in_expr(callee)
                    + args.iter().map(count_asserts_in_expr).sum::<usize>()
            }
            ir::ExprKind::TemplateLiteral { args, .. } => {
                args.iter().map(count_asserts_in_expr).sum::<usize>()
            }
            ir::ExprKind::Closure { body, .. } => count_asserts_in_block(body),
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                count_asserts_in_expr(lhs) + count_asserts_in_expr(rhs)
            }
            ir::ExprKind::Unary { expr, .. } => count_asserts_in_expr(expr),
            ir::ExprKind::Borrow { expr, .. } => count_asserts_in_expr(expr),
            ir::ExprKind::Await { expr } => count_asserts_in_expr(expr),
            ir::ExprKind::Try { expr } => count_asserts_in_expr(expr),
            ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
                count_asserts_in_block(block)
            }
            ir::ExprKind::StructInit { fields, .. } => fields
                .iter()
                .map(|(_, value, _)| count_asserts_in_expr(value))
                .sum(),
            ir::ExprKind::FieldAccess { base, .. } => count_asserts_in_expr(base),
            ir::ExprKind::Int(_, ..)
            | ir::ExprKind::Float(_, ..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit
            | ir::ExprKind::Var(_) => 0,
        }
    }

    /// Repeated clauses (#504): one runtime assert per clause the prover
    /// cannot discharge, in source order; a discharged clause gets none.
    #[test]
    fn repeated_clauses_lower_to_one_assert_per_residual_clause() {
        let src = r#"
fn f(x: Int) -> Int requires x > 0 requires true requires x < 10 ensures result > 0 ensures true ensures result < 10 {
    g(x)
}
fn g(x: Int) -> Int { x * x }
struct Counter { value: Int }
impl Counter {
    fn add(self: Counter, n: Int) -> Int requires n > 0 requires n < 10 { self.value + n }
}
fn main() -> Int { 0 }
"#;
        let (program, d) = parse(src, "test.aic");
        assert!(d.is_empty(), "{d:#?}");
        let ir = build(&program.expect("program"));
        let lowered = lower_runtime_asserts(&ir);
        let asserted_clauses = |func: &ir::Function| -> Vec<&str> {
            func.body
                .stmts
                .iter()
                .filter_map(|stmt| match stmt {
                    ir::Stmt::Assert { expr, .. } => Some(&src[expr.span.start..expr.span.end]),
                    _ => None,
                })
                .collect()
        };
        let f = lowered
            .items
            .iter()
            .find_map(|item| match item {
                ir::Item::Function(func) if func.name == "f" => Some(func),
                _ => None,
            })
            .expect("f");
        assert_eq!(
            asserted_clauses(f),
            vec!["x > 0", "x < 10", "result > 0", "result < 10"]
        );
        assert_eq!(
            assert_messages(f),
            vec![
                "contract_violation{kind:requires,owner:f}: requires failed in f",
                "contract_violation{kind:requires,owner:f}: requires failed in f",
                "contract_violation{kind:ensures,owner:f}: ensures failed in f",
                "contract_violation{kind:ensures,owner:f}: ensures failed in f",
            ]
        );
        let add = impl_methods(&lowered)
            .into_iter()
            .find(|m| m.name == "Counter::add")
            .expect("add");
        assert_eq!(asserted_clauses(add), vec!["n > 0", "n < 10"]);
    }
}
