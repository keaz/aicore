//! The limits of what a function returns, for an `ensures` clause that is missing.
//!
//! `z3` looks into a called function, and the compiler looks only at its clauses. So when only
//! `z3` proves an operation, a clause with the limits of the called function can be enough.
//! Nobody has to trust these limits: the compiler proves a clause itself, or it is no proposal.

use super::operations::Asker;
use super::terms::{Answer, Term, Terms};
use super::walk::{self, Returned};
use crate::ast::{BinOp, IntPatternValue as ExactInt};
use crate::const_eval::{binary_op_symbol, IntKind};
use crate::ir;

/// The most integers in a result that get limits.
const MAX_PARTS: usize = 4;
/// The most integers and lists of the parameters that a part is compared with.
const MAX_PARAMS: usize = 4;
/// Most limits are small. So the search for a limit looks between these numbers first.
const STEPS: [i128; 9] = [
    -(1 << 32),
    -(1 << 16),
    -(1 << 8),
    -1,
    0,
    1 << 8,
    1 << 16,
    1 << 32,
    1 << 62,
];

/// A condition about a result that is always true.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::contracts) struct Limit {
    /// The condition as the program writes it.
    pub(in crate::contracts) text: String,
    /// It says how small the result can be, and not how large.
    pub(in crate::contracts) is_lower: bool,
    /// How large the number in it is. `None` for a parameter.
    pub(in crate::contracts) number: Option<u128>,
}

impl<'p> Asker<'p> {
    /// The limits of the integers that `func` returns.
    pub(in crate::contracts) fn limits_of(
        &self,
        func: &'p ir::Function,
    ) -> Result<Vec<Limit>, String> {
        let Returned {
            terms,
            params,
            returns,
            value,
        } = walk::returned(&self.program, func);
        let mut parts = Vec::new();
        integers_in("result", &value, &mut parts);
        parts.truncate(MAX_PARTS);
        let mut others = Vec::new();
        for (param, value) in &params {
            // `ensures` sees the value that `&mut self` has at the end.
            if !param.mutable_receiver {
                match value {
                    walk::Value::Int { term, kind } => {
                        others.push((param.name.clone(), *term, *kind));
                    }
                    walk::Value::List { length, .. } => {
                        others.push((format!("{}.len()", param.name), *length, IntKind::INT));
                    }
                    _ => {}
                }
            }
        }
        others.truncate(MAX_PARAMS);
        let mut search = Search {
            asker: self,
            terms,
            returns,
        };
        let mut limits = Vec::new();
        for (name, part, kind) in parts {
            for (other, term, of_other) in &others {
                if *of_other != kind {
                    continue;
                }
                // The first one of a pair says more.
                for pair in [[BinOp::Lt, BinOp::Le], [BinOp::Gt, BinOp::Ge]] {
                    for op in pair {
                        if search.is_always(op, part, *term)? {
                            limits.push(Limit {
                                text: format!("{name} {} {other}", binary_op_symbol(op)),
                                is_lower: is_lower(op),
                                number: None,
                            });
                            break;
                        }
                    }
                }
            }
            for op in [BinOp::Ge, BinOp::Le] {
                if let Some(number) = search.closest(op, part, kind)? {
                    limits.push(Limit {
                        text: format!("{name} {} {number}", binary_op_symbol(op)),
                        is_lower: is_lower(op),
                        number: Some(number.unsigned_abs()),
                    });
                }
            }
        }
        Ok(limits)
    }
}

fn is_lower(op: BinOp) -> bool {
    matches!(op, BinOp::Gt | BinOp::Ge)
}

/// The integers in `value`, which the program calls `name`.
fn integers_in(name: &str, value: &walk::Value, found: &mut Vec<(String, Term, IntKind)>) {
    match value {
        walk::Value::Int { term, kind } if kind.bits <= 64 => {
            found.push((name.to_string(), *term, *kind));
        }
        walk::Value::Struct { fields, .. } => {
            for (field, value) in fields {
                integers_in(&format!("{name}.{field}"), value, found);
            }
        }
        _ => {}
    }
}

struct Search<'p, 'a> {
    asker: &'a Asker<'p>,
    terms: Terms,
    returns: Term,
}

impl Search<'_, '_> {
    /// Whether `value op other` is true for each result.
    fn is_always(&mut self, op: BinOp, value: Term, other: Term) -> Result<bool, String> {
        let is_true = self.terms.compare(op, value, other);
        let is_false = self.terms.not(is_true);
        let query = self.terms.query(&[self.returns, is_false], None);
        Ok(self.asker.solver.answer(&query)? == Answer::Never)
    }

    /// The smallest number with `value <= number`, or the largest one with `value >= number`.
    /// `None` when the type says as much.
    fn closest(&mut self, op: BinOp, value: Term, kind: IntKind) -> Result<Option<i128>, String> {
        // The search is for a smallest number. A lower limit has the opposite sign there.
        let sign = if op == BinOp::Ge { -1 } else { 1 };
        let (min, max) = (kind.min(), kind.max());
        let (first, last) = match op {
            BinOp::Ge => (-max, -min - 1),
            _ => (min, max - 1),
        };
        let mut is_limit = |number: i128| {
            let number = sign * number;
            let number = ExactInt::new(number < 0, number.unsigned_abs());
            self.is_always(op, value, Term::Int(number))
        };
        if !is_limit(last)? {
            return Ok(None);
        }
        let (mut low, mut high) = (first, last);
        let steps = STEPS.into_iter().filter(|it| first < *it && *it < last);
        let steps = steps.collect::<Vec<_>>();
        let mut steps = steps.as_slice();
        while !steps.is_empty() {
            let middle = steps.len() / 2;
            if is_limit(steps[middle])? {
                high = steps[middle];
                steps = &steps[..middle];
            } else {
                low = steps[middle] + 1;
                steps = &steps[middle + 1..];
            }
        }
        while low < high {
            let middle = low + (high - low) / 2;
            match is_limit(middle)? {
                true => high = middle,
                false => low = middle + 1,
            }
        }
        Ok(Some(sign * high))
    }
}
