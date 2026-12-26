//! What cannot panic in a `total` function on any way to it.
//!
//! The type checker knows the ranges of the operands from their types and from
//! `requires`. [`rounds`](super::rounds) also knows the conditions around the
//! operation, the clauses of loops and the conditions of types, so `i += 1` is fine below
//! `while i < n`, and `Port(p - 1)` below `if p > 1`. So is a call of a function whose
//! `requires` clauses are true there: the check at run time stays, but it cannot fail.

use std::collections::{BTreeMap, BTreeSet};

use super::calls::functions;
use super::inherit::{requires_for_ranges, TraitContracts};
use super::rounds::{examine, Answer, Answers, Question, Scope};
use super::{ensures_checked_at_runtime, requires_checked_at_runtime};
use crate::const_eval::IntKind;
use crate::diagnostics::Diagnostic;
use crate::ir;
use crate::totality::{OpenCheck, OpenSubject, Operation};

/// Removes the errors about what cannot panic from `diagnostics`.
pub(crate) fn drop_proved(
    program: &ir::Program,
    checks: &[OpenCheck],
    diagnostics: &mut Vec<Diagnostic>,
) {
    if checks.is_empty() {
        return;
    }
    let contracts = TraitContracts::of(program).of_methods();
    let of_traits = methods_with_clauses_of_traits(program, &contracts);
    let scope = Scope::of_program(program).with(&of_traits);
    // Without a clause of its own, a method has those of its trait.
    let clauses_of = |func: &'_ ir::Function| {
        let of_trait = contracts.get(&func.symbol).copied();
        of_trait.filter(|_| func.requires.is_none())
    };
    let mut answers = BTreeMap::<_, Answers>::new();
    for open in checks {
        let Some(func) = scope.function(open.function) else {
            continue;
        };
        let mut answer = |question| {
            let answers = answers.entry(open.function).or_insert_with(|| {
                let operations = operations_of(func, checks);
                examine(&scope, func, &BTreeSet::new(), &operations)
            });
            answers.to(question) == Answer::Yes
        };
        let mut with_less = None;
        let is_proved = match &open.subject {
            OpenSubject::Operation {
                operation,
                with_divisor,
                ..
            } => {
                let has_divisor = answer(Question::Divisor(*operation));
                with_less = with_divisor.as_ref().filter(|_| has_divisor);
                has_divisor && answer(Question::Fits(*operation))
            }
            OpenSubject::Made(node) => answer(Question::Made(*node)),
            OpenSubject::Requires { callee, node } => {
                let is_met = node.is_some_and(|node| answer(Question::Met(node)));
                // The clauses can be true for all arguments of their types.
                let is_always_true = scope.function(*callee).is_some_and(|callee| {
                    let checked = clauses_of(callee).unwrap_or(callee);
                    !requires_checked_at_runtime(checked, program)
                });
                is_met || is_always_true
            }
            OpenSubject::Ensures => !ensures_checked_at_runtime(func, program),
        };
        let found = diagnostics.iter().position(|it| open.is_about(it));
        let Some(index) = found else {
            continue;
        };
        if is_proved {
            diagnostics.remove(index);
        } else if let Some((message, help)) = with_less {
            diagnostics[index].message = message.clone();
            diagnostics[index].help = vec![help.clone()];
        }
    }
}

/// The methods that have no `requires` clause of their own, with those of their trait.
pub(super) fn methods_with_clauses_of_traits(
    program: &ir::Program,
    contracts: &BTreeMap<ir::SymbolId, &ir::Function>,
) -> BTreeMap<ir::SymbolId, ir::Function> {
    let methods = functions(program).filter(|func| func.requires.is_none());
    let methods = methods.filter_map(|func| {
        let of_trait = contracts.get(&func.symbol)?;
        let with_requires = ir::Function {
            requires: Some(requires_for_ranges(of_trait, func)?),
            requires_clause_count: of_trait.requires_clause_count,
            ..func.clone()
        };
        Some((func.symbol, with_requires))
    });
    methods.collect()
}

/// The operations and calls of `func` in `checks`, with the types of the operations.
fn operations_of(
    func: &ir::Function,
    checks: &[OpenCheck],
) -> BTreeMap<Operation, Option<IntKind>> {
    let own = checks.iter().filter(|it| it.function == func.symbol);
    let operations = own.filter_map(|it| match &it.subject {
        OpenSubject::Operation {
            operation, kind, ..
        } => Some((*operation, Some(*kind))),
        OpenSubject::Requires { node, .. } => Some((Operation::Checked((*node)?), None)),
        OpenSubject::Made(_) | OpenSubject::Ensures => None,
    });
    operations.collect()
}

/// The literals of structs with an invariant, and the constructors of types with a
/// condition, that never get a wrong value. The program does not check them.
pub(super) fn proved_values(program: &ir::Program) -> BTreeSet<ir::NodeId> {
    let scope = Scope::of_program(program);
    let mut proved = BTreeSet::new();
    if !scope.has_conditions() {
        return proved;
    }
    let mut open = BTreeSet::new();
    for func in functions(program) {
        if func.is_extern || func.is_intrinsic || scope.values_with_conditions(func).is_empty() {
            continue;
        }
        if crate::ir_builder::is_generated_try_new(func, program) {
            // `if condition { Some(Port(value)) }`
            proved.extend(scope.values_with_conditions(func));
            continue;
        }
        let answers = examine(&scope, func, &BTreeSet::new(), &BTreeMap::new());
        // Without an answer the check stays too: the walk stops in a very long function.
        for node in scope.values_with_conditions(func) {
            match answers.to(Question::Made(node)) {
                Answer::Yes => proved.insert(node),
                Answer::No | Answer::Unknown => open.insert(node),
            };
        }
    }
    // Two functions can have the same expression, such as a method with a default body.
    proved.difference(&open).copied().collect()
}
