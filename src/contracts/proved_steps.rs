//! The additions and subtractions that a program does not check, because the compiler shows
//! that they cannot overflow.
//!
//! The ranges of `codegen::overflow_facts` leave a check out when the types and the literals
//! are enough. Here the proof is that of [`places`](super::places), which also follows
//! conditions, loops and the lengths of lists: `count += 1` below `if count < v.len()` has no
//! check. A wrong proof would give a program a wrong number without a panic, so less counts
//! here than for the list of `liyana check --show-checks`:
//!
//! - No fact comes from an `ensures` clause of a C function, or from an invariant of a value
//!   that the function did not make itself. Nobody has shown these.
//! - A counter that needs more than 100 years keeps its check, because this is no proof.
//! - Each step is known by its node in the program, its operator and its type. The code
//!   generator keeps the check when one of them is another one.
//! - Only `+` and `-` with at most 64 bits are here. The check of an index stays: programs do
//!   not get faster without it (`docs/prod-readiness/rust-speed-plan.md`).
//!
//! With `LIYANA_CHECK_PROOFS=1`, a program has these checks again, and says so when one of them
//! fails (see [`checked_proofs`](super::checked_proofs)).

use std::collections::{BTreeMap, BTreeSet};

use super::places::steps_without_check;
use crate::ast::BinOp;
use crate::const_eval::IntKind;
use crate::ir;
use crate::totality::Operation;

/// The steps without a check, with their operators and types.
#[derive(Debug, Clone, Default)]
pub struct ProvedSteps(BTreeMap<Operation, (BinOp, IntKind)>);

impl ProvedSteps {
    /// The steps in the functions of `program` that are in `with_code`. The others get no
    /// code, so a proof of them would only take time.
    pub(crate) fn of(program: &ir::Program, with_code: &BTreeSet<ir::SymbolId>) -> Self {
        let functions = program.items.iter().flat_map(ir::Item::functions);
        let functions = functions.filter(|func| with_code.contains(&func.symbol));
        let mut proved = BTreeMap::new();
        let mut open = BTreeSet::new();
        for ((operation, op, kind), is_proved) in steps_without_check(program, functions) {
            // A node belongs to one place. If this ever changes, all of them need a proof.
            let is_known = proved.contains_key(&operation);
            match is_proved && !is_known {
                true => {
                    proved.insert(operation, (op, kind));
                }
                false => {
                    open.insert(operation);
                }
            }
        }
        proved.retain(|operation, _| !open.contains(operation));
        Self(proved)
    }

    /// Whether `operation` is a step with this operator and type, and has a proof.
    pub(crate) fn has(&self, operation: Operation, op: BinOp, signed: bool, bits: u32) -> bool {
        self.0.get(&operation).is_some_and(|(known, kind)| {
            *known == op && kind.signed == signed && u32::from(kind.bits) == bits
        })
    }
}
