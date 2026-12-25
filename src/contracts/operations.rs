//! Operations of `total` functions that cannot panic on any way to them.
//!
//! The type checker knows the ranges of the operands from their types and from
//! `requires`. [`rounds`](super::rounds) also knows the conditions around the
//! operation and the clauses of loops, so `i += 1` is fine below `while i < n`. So is a
//! call of a function whose `requires` clauses are true there, and a new struct whose
//! `invariant` is: the check at run time stays, but it cannot fail.

use std::collections::{BTreeMap, BTreeSet};

use super::calls::functions;
use super::inherit::{requires_for_ranges, TraitContracts};
use super::rounds::{examine, Answer, Answers, Question, Scope};
use crate::diagnostics::Diagnostic;
use crate::ir;
use crate::totality::{OpenOperation, Operation};

/// Removes the errors about operations that cannot panic from `diagnostics`.
pub(crate) fn drop_proved(
    program: &ir::Program,
    operations: &[OpenOperation],
    diagnostics: &mut Vec<Diagnostic>,
) {
    if operations.is_empty() {
        return;
    }
    let of_traits = methods_with_clauses_of_traits(program);
    let scope = Scope::of_program(program).with(&of_traits);
    let mut answers = BTreeMap::<_, Answers>::new();
    for open in operations {
        let Some(func) = scope.function(open.function) else {
            continue;
        };
        let answers = answers.entry(open.function).or_insert_with(|| {
            let own = operations.iter().filter(|it| it.function == func.symbol);
            let kinds = own.map(|it| (it.operation, it.kind)).collect();
            examine(&scope, func, &BTreeSet::new(), &kinds)
        });
        let is_proved = |question| answers.to(question) == Answer::Yes;
        let (has_divisor, is_fine) = match open.operation {
            Operation::Checked(node) => (true, is_proved(Question::Met(node))),
            operation => (
                is_proved(Question::Divisor(operation)),
                is_proved(Question::Fits(operation)),
            ),
        };
        let found = diagnostics.iter().position(|it| open.is_about(it));
        let Some(index) = found else {
            continue;
        };
        if has_divisor && is_fine {
            diagnostics.remove(index);
        } else if let (true, Some((message, help))) = (has_divisor, &open.with_divisor) {
            diagnostics[index].message = message.clone();
            diagnostics[index].help = vec![help.clone()];
        }
    }
}

/// The methods that have no `requires` clause of their own, with those of their trait.
fn methods_with_clauses_of_traits(program: &ir::Program) -> BTreeMap<ir::SymbolId, ir::Function> {
    let of_traits = TraitContracts::of(program).of_methods();
    let methods = functions(program).filter(|func| func.requires.is_none());
    let methods = methods.filter_map(|func| {
        let of_trait = of_traits.get(&func.symbol)?;
        let with_requires = ir::Function {
            requires: Some(requires_for_ranges(of_trait, func)?),
            requires_clause_count: of_trait.requires_clause_count,
            ..func.clone()
        };
        Some((func.symbol, with_requires))
    });
    methods.collect()
}
