//! Asks the solver whether two versions of a function do the same.
//!
//! [`walk::both`] writes down when the results of the two versions are different, and when
//! only one version returns. When no arguments make a condition true, no call shows such a
//! difference. The walk knows less than a run about texts, floats and loops, so for many
//! functions there is no answer.

use super::evaluate::Value;
use super::program::TypedProgram;
use super::terms::{Answer, Term, Terms};
use super::walk::{both, Both};
use super::z3::Solver;
use super::{concrete, no_list, LIMITS};
use crate::ir;

/// The program `z3`, for questions about two versions.
pub(crate) struct Prover(Solver);

/// What the solver says about two versions of a function, for all arguments that both
/// accept.
pub(crate) struct Sameness {
    /// The results are the same when both versions return.
    pub(crate) of_results: bool,
    /// Either both versions return or both stop.
    pub(crate) of_ends: bool,
    /// Without a proof: arguments with which the solver sees a difference. Only a run can
    /// say that there is one.
    pub(crate) examples: Vec<Vec<Value>>,
}

impl Prover {
    /// The error says why there is no solver.
    pub(crate) fn find() -> Result<Self, String> {
        Solver::find(None).map(Self)
    }

    /// Compares two versions whose parameters and results have the same types.
    pub(crate) fn compare<'p>(
        &self,
        old: (&TypedProgram<'p>, &'p ir::Function),
        new: (&TypedProgram<'p>, &'p ir::Function),
    ) -> Result<Sameness, String> {
        let Both {
            mut terms,
            params,
            invariants,
            differs,
            one_returns,
        } = both(old, new);
        let mut examples = Vec::new();
        let mut is_never = |condition: Term| {
            if self.0.answer(&terms.query(&[condition], None))? == Answer::Never {
                return Ok(true);
            }
            if let Some(example) = self.example(&mut terms, condition, invariants)? {
                let args = params.iter();
                let args = args.map(|(_, value)| concrete(new.0, value, &example, true, &no_list));
                examples.push(args.collect::<Vec<_>>());
            }
            Ok::<_, String>(false)
        };
        let of_results = match differs {
            Some(differs) => is_never(differs)?,
            None => false,
        };
        let of_ends = is_never(one_returns)?;
        Ok(Sameness {
            of_results,
            of_ends,
            examples,
        })
    }

    /// Arguments that make `condition` true, whatever the values are that the walk does not
    /// know.
    fn example(
        &self,
        terms: &mut Terms,
        condition: Term,
        invariants: Term,
    ) -> Result<Option<super::terms::Example>, String> {
        let is_known = terms.is_known(condition);
        let facts = [condition, is_known, invariants];
        if facts.contains(&Term::Bool(false)) {
            return Ok(None);
        }
        for limit in LIMITS {
            if let Answer::Example(example) = self.0.answer(&terms.query(&facts, limit))? {
                return Ok(Some(example));
            }
        }
        Ok(None)
    }
}
