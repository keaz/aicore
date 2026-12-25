//! Contracts with the solver `z3` (`aic check --solver`).
//!
//! The interval verifier leaves clauses open that need more than the limits of a
//! value. For each of them, [`walk`] writes down the condition under which the
//! clause is not true, and `z3` looks for values that make the condition true:
//!
//! - There are none: the clause is proved. The check at run time stays, so a
//!   mistake here cannot change a program.
//! - There are some, and a run of the function with these arguments breaks the
//!   clause too ([`evaluate`]): the program has an error.
//! - In all other cases the clause stays a check at run time.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use self::evaluate::{first_broken, Broken};
use self::program::{Type, TypedProgram};
use self::terms::{Answer, Example, Term};
use self::walk::{Obligation, Questions};
use super::intervals::{prove_ensures, prove_requires, EnsuresProof, ProofState, TypeNames};
use crate::ast::IntPatternValue as ExactInt;
use crate::driver::COMPILER_THREAD_STACK_BYTES;
use crate::ir;
use crate::span::Span;
use crate::typecheck::TypecheckOutput;

mod evaluate;
mod program;
mod terms;
#[cfg(test)]
mod tests;
mod walk;
mod z3;

/// The questions for an example ask for small values first, which are easier to
/// read: from `-1` to `1`, then from `-10` to `10`, and then all.
const LIMITS: [Option<u32>; 3] = [Some(1), Some(10), None];
/// How many programs `z3` run at the same time.
const MAX_WORKERS: usize = 4;

/// Where a clause must be true.
#[derive(Clone, Copy)]
pub(super) enum Place<'p> {
    /// At a call of `callee`.
    Call {
        node: ir::NodeId,
        span: Span,
        callee: &'p ir::Function,
    },
    /// At each return of the function.
    Return,
}

/// What the solver found out about a clause at a place.
pub(super) struct Finding<'p> {
    /// The function with the place.
    pub(super) func: &'p ir::Function,
    pub(super) place: Place<'p>,
    pub(super) clause: &'p ir::Expr,
    pub(super) verdict: Verdict,
}

pub(super) enum Verdict {
    Proved,
    Broken(BrokenExample),
    /// The reason why the solver has no answer.
    Open(String),
}

/// Arguments with which a function breaks a clause.
pub(super) struct BrokenExample {
    /// The parameters with their values. One without a value can have any.
    pub(super) args: Vec<(String, String)>,
    /// The values of the names in the clause.
    pub(super) values: Vec<(String, String)>,
    /// The place of the result, for an `ensures` clause.
    pub(super) result: Option<Span>,
}

/// Checks the contracts of `functions` that the interval verifier left open, and
/// their calls. The error is a message about `z3`.
pub(super) fn check<'p>(
    program: &'p ir::Program,
    checked: &'p TypecheckOutput,
    functions: &[&'p ir::Function],
) -> Result<Vec<Finding<'p>>, String> {
    z3::find()?;
    let types: &dyn TypeNames = &program.types;
    let is_proved = |func: &ir::Function, clause: &ir::Expr| {
        let is_requires = |it: &&ir::Expr| std::ptr::eq(*it, clause);
        match func.requires_clauses().iter().any(is_requires) {
            true => prove_requires(func, clause, types) == ProofState::True,
            false => prove_ensures(func, clause, types) == EnsuresProof::True,
        }
    };
    let program = TypedProgram::new(program, checked);
    let breaks_contracts =
        |func: &ir::Function| func.attrs.iter().any(|it| it.name == "should_panic");
    let mut questions = Vec::new();
    for func in functions {
        let has_body = !func.is_extern && !func.is_intrinsic;
        if has_body && !breaks_contracts(func) {
            let of_function = walk::questions(&program, &is_proved, func);
            if !of_function.obligations.is_empty() {
                questions.push((*func, of_function));
            }
        }
    }
    let jobs = questions.iter_mut().flat_map(|(func, questions)| {
        let Questions {
            terms,
            params,
            obligations,
        } = questions;
        // Only an example without unknown values is one of the program.
        let known = obligations.iter().map(|it| terms.is_known(it.is_broken));
        let known = known.collect::<Vec<_>>();
        let (terms, params) = (&*terms, &*params);
        let obligations = obligations.iter().zip(known);
        obligations.map(move |(obligation, is_known)| Job {
            func,
            terms,
            params,
            obligation,
            is_known,
        })
    });
    let jobs = jobs.collect::<Vec<_>>();
    let verdicts = in_parallel(&jobs, |job| job.verdict(&program));
    let findings = jobs.iter().zip(verdicts).map(|(job, verdict)| {
        Ok(Finding {
            func: job.func,
            place: job.obligation.place,
            clause: job.obligation.clause,
            verdict: verdict?,
        })
    });
    findings.collect()
}

/// The results of `work` for all `jobs`, in their order.
fn in_parallel<J: Sync, R: Send>(jobs: &[J], work: impl Fn(&J) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    let cores = std::thread::available_parallelism().map_or(1, |cores| cores.get());
    std::thread::scope(|scope| {
        for _ in 0..cores.min(MAX_WORKERS).min(jobs.len()) {
            let run = || loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(job) = jobs.get(index) else {
                    break;
                };
                let result = work(job);
                results.lock().expect("no job panics").push((index, result));
            };
            let worker = std::thread::Builder::new().stack_size(COMPILER_THREAD_STACK_BYTES);
            worker.spawn_scoped(scope, run).expect("a new thread");
        }
    });
    let mut results = results.into_inner().expect("no job panics");
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
}

/// One clause at one place.
struct Job<'p, 'q> {
    func: &'p ir::Function,
    terms: &'q terms::Terms,
    params: &'q [(&'p ir::Param, Type, Option<Term>)],
    obligation: &'q Obligation<'p>,
    /// No unknown value decides whether the clause is broken.
    is_known: Term,
}

impl<'p> Job<'p, '_> {
    fn verdict(&self, program: &TypedProgram<'p>) -> Result<Verdict, String> {
        let Obligation {
            is_open, is_broken, ..
        } = *self.obligation;
        if is_open == Term::Bool(false) {
            return Ok(Verdict::Proved);
        }
        let mut gave_up = match z3::answer(&self.terms.query(&[is_open], None))? {
            Answer::Never => return Ok(Verdict::Proved),
            answer => answer == Answer::Unknown,
        };
        let facts = [is_broken, self.is_known];
        let mut unconfirmed = None;
        if !facts.contains(&Term::Bool(false)) {
            for limit in LIMITS {
                match z3::answer(&self.terms.query(&facts, limit))? {
                    Answer::Never => {}
                    Answer::Unknown => gave_up = true,
                    Answer::Example(example) => {
                        let args = self.args(&example);
                        if let Some(broken) = self.run(program, args.clone()) {
                            return Ok(Verdict::Broken(self.example(&args, &broken)));
                        }
                        unconfirmed = Some(list(&self.named(&args)));
                    }
                }
            }
        }
        let unknown = self.terms.unknowns_in(is_open).next();
        Ok(Verdict::Open(match (unknown, unconfirmed) {
            (Some(unknown), _) => format!("the solver does not know {}", unknown.what),
            (None, Some(args)) => format!("a run with {args} did not confirm the solver"),
            (None, None) if gave_up => "the solver gave up".to_string(),
            (None, None) => "the solver found that the clause itself can panic".to_string(),
        }))
    }

    /// The arguments of the function in `example`.
    fn args(&self, example: &Example) -> Vec<evaluate::Value> {
        let args = self.params.iter().map(|(_, ty, term)| {
            let known = match term {
                Some(Term::Name(name)) => example.get(name),
                _ => None,
            };
            match (ty, known) {
                (Type::Int(kind), Some(Term::Int(value))) => evaluate::Value::Int {
                    value: *value,
                    kind: *kind,
                },
                // An argument without a part in the example.
                (Type::Int(kind), _) => evaluate::Value::Int {
                    value: ExactInt::from(0u128),
                    kind: *kind,
                },
                (Type::Bool, known) => evaluate::Value::Bool(known == Some(&Term::Bool(true))),
                (Type::Unit, _) => evaluate::Value::Unit,
                _ => evaluate::Value::Any,
            }
        });
        args.collect()
    }

    /// Runs the function and looks whether it breaks this clause at this place.
    fn run(&self, program: &TypedProgram<'p>, args: Vec<evaluate::Value>) -> Option<Broken<'p>> {
        let broken = first_broken(program, self.func, args)?;
        let call = match self.obligation.place {
            Place::Call { node, .. } => Some(node),
            Place::Return => None,
        };
        let is_same = std::ptr::eq(broken.clause, self.obligation.clause) && broken.call == call;
        is_same.then_some(broken)
    }

    fn example(&self, args: &[evaluate::Value], broken: &Broken) -> BrokenExample {
        let mut values = Vec::new();
        super::calls::each_place(self.obligation.clause, &mut |place| {
            let name = super::text::expr(place);
            let known = broken.names.iter().rfind(|(it, _)| *it == name);
            let known = known.and_then(|(_, value)| value.text());
            if let Some(known) = known.filter(|_| values.iter().all(|(it, _)| *it != name)) {
                values.push((name, known));
            }
        });
        BrokenExample {
            args: self.named(args),
            values,
            result: broken.result,
        }
    }

    /// The known `args` with the names of their parameters.
    fn named(&self, args: &[evaluate::Value]) -> Vec<(String, String)> {
        let args = self.params.iter().zip(args);
        let args = args.filter_map(|((param, ..), arg)| Some((param.name.clone(), arg.text()?)));
        args.collect()
    }
}

/// "`x = 1`, `y = 2` and `z = 3`".
pub(super) fn list(values: &[(String, String)]) -> String {
    let values = values
        .iter()
        .map(|(name, value)| format!("`{name} = {value}`"));
    let values = values.collect::<Vec<_>>();
    match values.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, first)) => format!("{} and {last}", first.join(", ")),
        None => "no arguments".to_string(),
    }
}
