//! The proofs that a program checks when it runs, for the tests of the compiler.
//!
//! A wrong proof is the worst fault of a compiler that proves things: somebody believes
//! it. With `LIYANA_CHECK_PROOFS=1`, a build keeps each check, also those that a normal build
//! leaves out. A check that fails at a proved place then stops the program with a message
//! about the compiler, and nothing can catch that. So each test and each example is also
//! a test of the proofs.
//!
//! `LIYANA_CHECK_PROOFS=wrong` says that each place is proved. Then the first panic of a
//! program must end like this. The tests see with it that no kind of place is left out.
//!
//! A build without the variable knows nothing of this module.

use std::collections::{BTreeMap, BTreeSet};

use super::places::{places_of, Place};
use super::{prove_invariant, prove_requires, ProofState};
use crate::codegen::env_flag_enabled;
use crate::driver::FrontendOutput;
use crate::ir;
use crate::loop_clauses::measure;
use crate::span::Span;

/// The name of the variable.
const VARIABLE: &str = "LIYANA_CHECK_PROOFS";

/// The check in the code that belongs to a place. Two checks can have the same span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Check {
    Operation,
    Index,
    /// A clause, where the check is in the function with the clause.
    Clause,
    /// The `requires` clauses of a called function, or the condition of a new value. The
    /// check is in the called function, so the call says that it is proved.
    Call,
    /// The invariants around a changed place. The check is in a called function too.
    Change,
    Panic,
    /// The measure of the called function, which must be smaller in each call.
    Measure(ir::SymbolId),
}

/// The checks of a program that must never fail.
#[derive(Debug, Clone, Default)]
pub struct CheckedProofs {
    proved: BTreeSet<Key>,
}

/// The file, the start and the end of a place, and its check.
type Key = (String, usize, usize, Check);

impl CheckedProofs {
    pub(crate) fn requested() -> bool {
        env_flag_enabled(VARIABLE)
    }

    /// The proofs for a build, when the environment asks for them.
    pub(crate) fn from_env(front: &FrontendOutput) -> Option<Self> {
        Self::requested().then(|| {
            let trusts_each =
                crate::settings::var(VARIABLE).is_ok_and(|value| value.trim() == "wrong");
            let is_proved = |place: &Place| trusts_each || place.state.is_claimed();
            Self::of(front, is_proved, |_, _| {})
        })
    }

    /// The checks of the places for which `is_proved` is true. `open` gets each other place
    /// with its file.
    pub(crate) fn of(
        front: &FrontendOutput,
        is_proved: impl Fn(&Place) -> bool,
        mut open_place: impl FnMut(&str, Place),
    ) -> Self {
        let program = &front.ir;
        let mut files = BTreeMap::new();
        let mut functions = Vec::new();
        // Some places have the same span, such as those of a method with a default body in
        // each `impl`. All of them must be proved.
        let mut proved = BTreeSet::new();
        let mut open = BTreeSet::new();
        let key = |file: &str, span: Span, check| (file.to_string(), span.start, span.end, check);
        for (index, item) in program.items.iter().enumerate() {
            let file = front.file_of_item(index);
            if let ir::Item::Struct(def) = item {
                if let Some(clause) = &def.invariant {
                    if prove_invariant(&def.fields, clause, program) == ProofState::True {
                        proved.insert(key(file, clause.span, Check::Clause));
                    }
                }
            }
            for func in item.functions() {
                files.insert(func.symbol, file);
                functions.push(func);
                for clause in func.requires_clauses() {
                    let always = prove_requires(func, clause, program) == ProofState::True;
                    let to = if always { &mut proved } else { &mut open };
                    to.insert(key(file, clause.span, Check::Clause));
                }
            }
        }
        let measures = functions.iter().filter_map(|func| {
            let own = measure(&func.body)?;
            Some((func.symbol, own.value.span))
        });
        let measures: BTreeMap<_, _> = measures.collect();
        let all = functions.iter().map(|func| func.symbol).collect();
        for found in places_of(program, &all, functions.iter().copied()) {
            let file = files[&found.function];
            for place in found.places {
                let is_proved = is_proved(&place);
                let to = if is_proved { &mut proved } else { &mut open };
                match place.check {
                    Some((Check::Measure(callee), _)) => {
                        if let (Some(file), Some(span)) =
                            (files.get(&callee), measures.get(&callee))
                        {
                            to.insert(key(file, *span, Check::Clause));
                        }
                    }
                    Some((check, span)) => {
                        to.insert(key(file, span, check));
                    }
                    None => {}
                }
                if !is_proved {
                    open_place(file, place);
                }
            }
        }
        proved.retain(|it| !open.contains(it));
        Self { proved }
    }

    pub(crate) fn has(&self, file: &str, span: Span, check: Check) -> bool {
        let key = (file.to_string(), span.start, span.end, check);
        self.proved.contains(&key)
    }
}
