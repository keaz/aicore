//! Operations of `total` functions that cannot panic on any way to them.
//!
//! The type checker knows the ranges of the operands from their types and from
//! `requires`. [`rounds`](super::rounds) also knows the conditions around the
//! operation and the clauses of loops, so `i += 1` is fine below `while i < n`.

use std::collections::{BTreeMap, BTreeSet};

use super::inherit::{requires_for_ranges, TraitContracts};
use super::rounds::{examine, Answer, Answers, Question, Scope};
use crate::diagnostics::Diagnostic;
use crate::ir;
use crate::totality::OpenOperation;

/// Removes the errors about operations that cannot panic from `diagnostics`.
pub(crate) fn drop_proved(
    program: &ir::Program,
    operations: &[OpenOperation],
    diagnostics: &mut Vec<Diagnostic>,
) {
    if operations.is_empty() {
        return;
    }
    let scope = Scope::of_program(program);
    let of_traits = TraitContracts::of(program).of_methods();
    let mut answers = BTreeMap::<_, Answers>::new();
    for open in operations {
        let Some(func) = scope.function(open.function) else {
            continue;
        };
        let answers = answers.entry(open.function).or_insert_with(|| {
            let own = operations.iter().filter(|it| it.function == func.symbol);
            let kinds = own.map(|it| (it.operation, it.kind)).collect();
            // Without a clause of its own, a method has those of its trait.
            let of_trait = of_traits.get(&func.symbol);
            let of_trait = of_trait.filter(|_| func.requires.is_none());
            let requires = of_trait.and_then(|it| requires_for_ranges(it, func));
            let with_requires = requires.zip(of_trait).map(|(requires, it)| ir::Function {
                requires: Some(requires),
                requires_clause_count: it.requires_clause_count,
                ..func.clone()
            });
            let func = with_requires.as_ref().unwrap_or(func);
            examine(&scope, func, &BTreeSet::new(), &kinds)
        });
        let is_proved = |question| answers.to(question) == Answer::Yes;
        let has_divisor = is_proved(Question::Divisor(open.operation));
        let found = diagnostics.iter().position(|it| open.is_about(it));
        let Some(index) = found else {
            continue;
        };
        if has_divisor && is_proved(Question::Fits(open.operation)) {
            diagnostics.remove(index);
        } else if let (true, Some((message, help))) = (has_divisor, &open.with_divisor) {
            diagnostics[index].message = message.clone();
            diagnostics[index].help = vec![help.clone()];
        }
    }
}
