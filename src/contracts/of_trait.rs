//! What a method of an `impl` owes to the contract of its trait method.
//!
//! A caller that only knows the trait relies on the contract of the trait. So a method
//! with its own `requires` clauses may ask for less than the trait, never for more:
//! `E4015` when it does, and `E4016` when the compiler cannot tell. A method keeps the
//! `ensures` clauses of the trait, and errors about them name both places.

use std::rc::Rc;

use super::calls::{conjuncts, constants};
use super::intervals::{contradicting_requires, prove_allowed, prove_requires, ProofState};
use super::solver::{self, BrokenExample, Finding, Verdict};
use super::{
    broken_result_text, discharge_note, head_of, prove_ensures, residual_note, solver_note, text,
    with_place, EnsuresProof, SourceFiles,
};
use crate::diagnostics::{ClauseKind, Diagnostic};
use crate::ir;
use crate::span::Span;
use crate::typecheck::TypecheckOutput;

/// The contract of the trait method that a method of an `impl` implements.
#[derive(Clone)]
pub(super) struct OfTrait<'p> {
    pub(super) inherited: &'p ir::InheritedContract,
    /// The function with the contract, when there is one.
    contract: Option<&'p ir::Function>,
    /// The trait method.
    declared: &'p ir::Function,
    /// The name of the trait method: `Score::score`.
    pub(super) name: String,
    /// The file of the trait.
    pub(super) file: &'p str,
}

impl<'p> OfTrait<'p> {
    pub(super) fn of_method(method: ir::SymbolId, files: SourceFiles<'p>) -> Option<Self> {
        let program = files.program;
        let inherited = program.inherited_contracts.get(&method)?;
        let mut items = program.items.iter().enumerate();
        let (item, of_trait, declared) = items.find_map(|(index, item)| {
            let ir::Item::Trait(def) = item else {
                return None;
            };
            let mut methods = def.methods.iter();
            let declared = methods.find(|it| it.symbol == inherited.declared)?;
            Some((index, def, declared))
        })?;
        let contract = program.items.iter().find_map(|item| match item {
            ir::Item::Function(func) if Some(func.symbol) == inherited.of => Some(func),
            _ => None,
        });
        Some(Self {
            inherited,
            contract,
            declared,
            name: format!("{}::{}", of_trait.name, declared.name),
            file: files.of_item(item),
        })
    }

    /// Whether the trait method has a `requires` clause. One in the `impl` goes in its
    /// place, so `requires true` says something there.
    pub(super) fn requires_something(&self) -> bool {
        let contract = self.contract.map(ir::Function::requires_clauses);
        contract.is_some_and(|clauses| !clauses.is_empty())
    }

    /// The clause of the trait with the number `index`, when the `ensures` clause of the
    /// method with this number is a copy of it.
    pub(super) fn ensures(&self, index: usize) -> Option<&'p ir::Expr> {
        let clauses = self.contract?.ensures_clauses();
        let is_copy = index < self.inherited.ensures_count;
        clauses.get(index).copied().filter(|_| is_copy)
    }

    /// `error` with what the trait method requires as its second place.
    fn with_requires(&self, error: Diagnostic) -> Diagnostic {
        let clauses = self.contract.map(ir::Function::requires_clauses);
        let clauses = clauses.unwrap_or_default();
        let (span, label) = match (clauses.first(), clauses.last()) {
            (Some(first), Some(last)) => {
                let span = Span::new(first.span.start, last.span.end);
                (span, "the trait method requires only this")
            }
            _ => (self.declared.span, "the trait method requires nothing"),
        };
        with_place(error, self.file, span, label)
    }

    /// `E4015` for the `requires` clause `clause` of the method `name`. `why` ends the
    /// message.
    fn asks_for_more(&self, file: &str, name: &str, clause: &ir::Expr, why: &str) -> Diagnostic {
        let text = text::expr(clause);
        let message = format!("'{name}' requires `{text}`, but {why}");
        let error = Diagnostic::error("E4015", message, file, clause.span).with_help(
            "code that only knows the trait calls the method with everything that the trait \
             allows; require less here, or put the clause on the trait method",
        );
        self.with_requires(error)
    }

    /// `E4015` when an example shows that the trait allows more than `clause`.
    fn breaks_with(
        &self,
        file: &str,
        name: &str,
        clause: &ir::Expr,
        example: &BrokenExample,
    ) -> Diagnostic {
        let allowed = match example.args.as_slice() {
            [] => "other values".to_string(),
            args => solver::list(args),
        };
        let why = format!("the trait method '{}' allows {allowed}", self.name);
        self.asks_for_more(file, name, clause, &why)
    }

    /// `E4016`: nobody knows whether the trait allows more than `clause`.
    fn may_ask_for_more(
        &self,
        file: &str,
        name: &str,
        clause: &ir::Expr,
        reason: &str,
    ) -> Diagnostic {
        let text = text::expr(clause);
        let mut note = residual_note(
            ClauseKind::Requires,
            file,
            clause.span,
            format!(
                "'{name}' requires `{text}`, which stays a runtime check for calls through the \
                 trait: the compiler cannot show that it is true for everything that '{}' \
                 allows{reason}",
                self.name
            ),
        );
        note.code = "E4016".to_string();
        self.with_requires(note)
    }

    /// Reports what the interval verifier found out about `clause`, an `ensures` clause of
    /// the trait, for `method`.
    pub(super) fn ensures_proof(
        &self,
        method: &ir::Function,
        clause: &ir::Expr,
        proof: &EnsuresProof,
        file: &str,
    ) -> Diagnostic {
        let name = &method.name;
        let text = text::expr(clause);
        let promise = format!("`{text}`, which the trait method '{}' ensures", self.name);
        let head = head_of(method);
        let broken = |message, span| {
            Diagnostic::error("E4002", message, file, span).with_help(
                "return another value on this path; an `impl` can promise more than its trait, \
                 never less",
            )
        };
        let found = match proof {
            EnsuresProof::AlwaysFalse => broken(format!("'{name}' always breaks {promise}"), head),
            EnsuresProof::BrokenAt(result) => {
                let message = format!("'{name}' can return a value that breaks {promise}");
                broken(message, *result)
            }
            EnsuresProof::SaysNothing | EnsuresProof::True => {
                let message = format!("'{name}' always fulfills {promise}");
                discharge_note(ClauseKind::Ensures, file, head, message)
            }
            EnsuresProof::Unknown => {
                let message = format!("'{name}' checks {promise}, when it returns");
                residual_note(ClauseKind::Ensures, file, head, message)
            }
        };
        self.with_ensures(found, clause)
    }

    /// Reports what the solver found out about the `ensures` clause of the trait with the
    /// number `index`.
    pub(super) fn ensures_finding(
        &self,
        finding: &Finding,
        file: &str,
        index: usize,
    ) -> Diagnostic {
        let name = &finding.func.name;
        let clause = self.ensures(index).unwrap_or(finding.clause);
        let text = text::expr(clause);
        let promise = format!("`{text}`, which the trait method '{}' ensures", self.name);
        let head = head_of(finding.func);
        let found = match &finding.verdict {
            Verdict::Proved => {
                let message = format!(
                    "'{name}' always fulfills {promise}; the solver proved it, and the check at \
                     run time stays"
                );
                solver_note(ClauseKind::Ensures, file, head, message)
            }
            Verdict::Open(reason) => {
                let message = format!("'{name}' checks {promise}, when it returns; {reason}");
                residual_note(ClauseKind::Ensures, file, head, message)
            }
            Verdict::Broken(example) => {
                let found = broken_result_text(example);
                let message = format!("'{name}' can return a value that breaks {promise}{found}");
                let span = example.result.unwrap_or(head);
                Diagnostic::error("E4008", message, file, span).with_help(
                    "return another value on this path; an `impl` can promise more than its \
                     trait, never less",
                )
            }
        };
        self.with_ensures(found, clause)
    }

    fn with_ensures(&self, found: Diagnostic, clause: &ir::Expr) -> Diagnostic {
        with_place(
            found,
            self.file,
            clause.span,
            "the trait method ensures this",
        )
    }

    /// What the solver found out about `clause`, an own `requires` clause of `name`.
    pub(super) fn finding(
        &self,
        file: &str,
        name: &str,
        clause: &ir::Expr,
        verdict: &solver::Verdict,
    ) -> Diagnostic {
        match verdict {
            solver::Verdict::Proved => {
                let text = text::expr(clause);
                let message = format!(
                    "'{name}' requires `{text}`, which is true for everything that '{}' allows; \
                     the solver proved it",
                    self.name
                );
                solver_note(ClauseKind::Requires, file, clause.span, message)
            }
            solver::Verdict::Broken(example) => self.breaks_with(file, name, clause, example),
            solver::Verdict::Open(reason) => {
                self.may_ask_for_more(file, name, clause, &format!("; {reason}"))
            }
        }
    }
}

/// Reports each `requires` clause of a method of an `impl` that asks for more than the
/// trait method (`E4015`), or that may do so (`E4016`), in a program that the type
/// checker accepted.
pub(super) fn check_requires(files: SourceFiles, checked: &TypecheckOutput) -> Vec<Diagnostic> {
    let program = files.program;
    let has_own = |it: &ir::InheritedContract| it.weaker.is_some();
    if !program.inherited_contracts.values().any(has_own) {
        return Vec::new();
    }
    let constants = Rc::new(constants(program, program));
    let mut diagnostics = Vec::new();
    for (index, item) in program.items.iter().enumerate() {
        let ir::Item::Impl(def) = item else {
            continue;
        };
        let file = files.of_item(index);
        for method in &def.methods {
            let Some(of_trait) = OfTrait::of_method(method.symbol, files) else {
                continue;
            };
            let Some(weaker) = of_trait.inherited.weaker.as_deref() else {
                continue;
            };
            let verdict = |clause: &ir::Expr| prove_requires(method, clause, program);
            let clauses = method.requires_clauses();
            if clauses.iter().any(|it| verdict(it) == ProofState::False)
                || contradicting_requires(method, program).is_some()
            {
                // No call is right (`E4001`).
                continue;
            }
            let mut open = Vec::new();
            for (clause, copy) in clauses.into_iter().zip(weaker.ensures_clauses()) {
                let is_known = verdict(clause) == ProofState::True
                    || weaker.requires.as_ref().is_some_and(|it| says(it, copy));
                if is_known {
                    continue;
                }
                if weaker.requires.is_none() {
                    let why = format!("the trait method '{}' requires nothing", of_trait.name);
                    let error = of_trait.asks_for_more(file, &method.name, clause, &why);
                    diagnostics.push(error);
                    continue;
                }
                match prove_allowed(weaker, copy, constants.clone(), program) {
                    ProofState::True => {}
                    verdict => open.push((clause, copy, verdict)),
                }
            }
            if open.is_empty() {
                continue;
            }
            let examples = solver::simple_examples(program, checked, weaker);
            for (clause, copy, verdict) in open {
                let mut examples = examples.iter();
                let example = examples.find(|(broken, _)| std::ptr::eq(*broken, copy));
                diagnostics.push(match (example, verdict) {
                    (Some((_, example)), _) => {
                        of_trait.breaks_with(file, &method.name, clause, example)
                    }
                    (None, ProofState::False) => {
                        let why = format!(
                            "the trait method '{}' allows values for which this is false",
                            of_trait.name
                        );
                        of_trait.asks_for_more(file, &method.name, clause, &why)
                    }
                    (None, _) => of_trait.may_ask_for_more(file, &method.name, clause, ""),
                });
            }
        }
    }
    diagnostics
}

/// Reports each total method that checks an `ensures` clause of its trait at run time
/// (`E2015`). The type checker does this for the clauses of the method itself.
pub(super) fn check_total_methods(files: SourceFiles) -> Vec<Diagnostic> {
    let program = files.program;
    let mut diagnostics = Vec::new();
    for (index, item) in program.items.iter().enumerate() {
        let ir::Item::Impl(def) = item else {
            continue;
        };
        for method in def.methods.iter().filter(|method| method.is_total) {
            let Some(of_trait) = OfTrait::of_method(method.symbol, files) else {
                continue;
            };
            let clauses = method.ensures_clauses().into_iter().enumerate();
            for (number, clause) in clauses {
                let Some(written) = of_trait.ensures(number) else {
                    break;
                };
                if prove_ensures(method, clause, program).is_proved() {
                    continue;
                }
                let message = format!(
                    "total function '{}' may panic: it checks `{}`, which the trait method '{}' \
                     ensures, at run time",
                    method.name,
                    text::expr(written),
                    of_trait.name
                );
                let file = files.of_item(index);
                let error = Diagnostic::error("E2015", message, file, head_of(method)).with_help(
                    "the compiler could not prove the clause; state it as limits of an integer, \
                     or remove `total`. A proof by `liyana check --solver` does not remove the check",
                );
                diagnostics.push(of_trait.with_ensures(error, written));
            }
        }
    }
    diagnostics
}

/// Whether each part of `clause` stands in `given` as it is.
fn says(given: &ir::Expr, clause: &ir::Expr) -> bool {
    let given: Vec<_> = conjuncts(given).into_iter().map(words).collect();
    let mut parts = conjuncts(clause).into_iter().map(words);
    parts.all(|part| given.contains(&part))
}

/// The text of `clause` with the functions that it calls: equal texts of two modules can
/// name different ones.
fn words(clause: &ir::Expr) -> (String, Vec<ir::SymbolId>) {
    let mut functions = Vec::new();
    let mut names = Vec::new();
    crate::ownership::visit_expr(clause, &mut |expr| match &expr.kind {
        ir::ExprKind::Call { symbol, .. } => functions.extend(symbol),
        ir::ExprKind::Var(name) => names.push(name.clone()),
        _ => {}
    });
    let text = format!("{} {}", text::expr(clause), names.join(" "));
    (text, functions)
}
