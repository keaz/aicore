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
//!
//! In a project, `z3` answers each question once: [`Solver`] keeps the answers.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use self::evaluate::{first_broken, Broken};
use self::program::{Data, DataName, TypedProgram};
use self::terms::{Answer, Example, Term};
use self::walk::{Obligation, Questions};
use self::z3::Solver;
use super::intervals::{prove_ensures, prove_invariant, prove_requires, ProofState, TypeNames};
use super::rounds::Question;
use crate::ast::IntPatternValue as ExactInt;
use crate::driver::COMPILER_THREAD_STACK_BYTES;
use crate::ir;
use crate::span::Span;
use crate::typecheck::TypecheckOutput;

pub(super) mod arguments;
pub(crate) mod evaluate;
pub(crate) mod floats;
pub(super) mod limits;
pub(super) mod operations;
pub(crate) mod program;
mod same;
pub(super) mod search;
mod terms;
#[cfg(test)]
mod tests;
mod walk;
mod z3;

pub(crate) use self::same::{Prover, Sameness};
pub(super) use self::search::simple_examples;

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
    /// At a literal of the struct `owner`, or after a write to a part of one.
    Struct {
        node: ir::NodeId,
        span: Span,
        is_write: bool,
        owner: &'p ir::StructDef,
    },
    /// Where a loop looks at one of its clauses.
    Loop(Question),
    /// At a call of `callee`, whose measure must be smaller than that of the function.
    Recursion {
        node: ir::NodeId,
        span: Span,
        callee: &'p ir::Function,
    },
}

/// What tells the places of a function apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Site {
    Node(ir::NodeId),
    Write(ir::NodeId),
    Return,
    Clause(Question),
}

impl Place<'_> {
    fn site(self) -> Site {
        match self {
            Place::Call { node, .. } => Site::Node(node),
            Place::Struct { node, is_write, .. } if is_write => Site::Write(node),
            Place::Struct { node, .. } => Site::Node(node),
            Place::Return => Site::Return,
            Place::Loop(question) => Site::Clause(question),
            Place::Recursion { node, .. } => Site::Clause(Question::Call(node)),
        }
    }
}

/// What a clause belongs to.
#[derive(Clone, Copy)]
enum Contract<'p> {
    Function(&'p ir::Function),
    Struct(&'p ir::StructDef),
}

/// What the solver found out about a clause at a place.
pub(crate) struct Finding<'p> {
    /// The function with the place.
    pub(super) func: &'p ir::Function,
    pub(super) place: Place<'p>,
    pub(super) clause: &'p ir::Expr,
    pub(crate) verdict: Verdict,
}

pub(crate) enum Verdict {
    Proved,
    Broken(BrokenExample),
    /// The reason why the solver has no answer.
    Open(String),
}

/// Arguments with which a function breaks a clause.
pub(crate) struct BrokenExample {
    /// The parameters with their values. One without a value can have any.
    pub(super) args: Vec<(String, String)>,
    /// The same as values, with one for each parameter.
    pub(crate) arguments: Vec<evaluate::Value>,
    /// The values of the names in the clause.
    pub(super) values: Vec<(String, String)>,
    /// The place of the result, for an `ensures` clause.
    pub(super) result: Option<Span>,
}

/// Checks the contracts of `functions` that the interval verifier left open, and
/// their calls. `answers` is the folder for the answers of `z3`. The error is a
/// message about `z3`.
pub(crate) fn check<'p>(
    program: &'p ir::Program,
    checked: &'p TypecheckOutput,
    functions: &[&'p ir::Function],
    answers: Option<PathBuf>,
) -> Result<Vec<Finding<'p>>, String> {
    let solver = Solver::find(answers)?;
    let types: &dyn TypeNames = program;
    let is_proved = |contract: Contract, clause: &ir::Expr| {
        let func = match contract {
            Contract::Function(func) => func,
            Contract::Struct(owner) => {
                return prove_invariant(&owner.fields, clause, types) == ProofState::True;
            }
        };
        let is_requires = |it: &&ir::Expr| std::ptr::eq(*it, clause);
        match func.requires_clauses().iter().any(is_requires) {
            true => prove_requires(func, clause, types) == ProofState::True,
            false => prove_ensures(func, clause, types).is_proved(),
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
            invariants,
            obligations,
        } = questions;
        // Only an example without unknown values is one of the program.
        let are_known = terms.is_known(*invariants);
        let invariants = terms.and(*invariants, are_known);
        let known = obligations.iter().map(|it| terms.is_known(it.is_broken));
        let known = known.collect::<Vec<_>>();
        let (terms, params) = (&*terms, &*params);
        let obligations = obligations.iter().zip(known);
        obligations.map(move |(obligation, is_known)| Job {
            func,
            terms,
            params,
            invariants,
            obligation,
            is_known,
        })
    });
    let jobs = jobs.collect::<Vec<_>>();
    let verdicts = in_parallel(&jobs, |job| job.verdict(&program, &solver));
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
pub(super) fn in_parallel<J: Sync, R: Send>(jobs: &[J], work: impl Fn(&J) -> R + Sync) -> Vec<R> {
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
    params: &'q [(&'p ir::Param, walk::Value)],
    /// The invariants in the parameters are true.
    invariants: Term,
    obligation: &'q Obligation<'p>,
    /// No unknown value decides whether the clause is broken.
    is_known: Term,
}

impl<'p> Job<'p, '_> {
    fn verdict(&self, program: &TypedProgram<'p>, solver: &Solver) -> Result<Verdict, String> {
        let Obligation {
            is_open, is_broken, ..
        } = *self.obligation;
        if is_open == Term::Bool(false) {
            return Ok(Verdict::Proved);
        }
        let mut gave_up = match solver.answer(&self.terms.query(&[is_open], None))? {
            Answer::Never => return Ok(Verdict::Proved),
            answer => answer == Answer::Unknown,
        };
        // In a loop, no value that it changes is known. A run still says whether these
        // arguments lead to the pass that the solver means.
        let is_in_loop = match self.obligation.place {
            Place::Loop(question) => !matches!(question, Question::Start(_)),
            _ => false,
        };
        let is_known = if is_in_loop {
            Term::Bool(true)
        } else {
            self.is_known
        };
        let facts = [is_broken, is_known, self.invariants];
        let mut unconfirmed = None;
        if !facts.contains(&Term::Bool(false)) {
            for limit in LIMITS {
                match solver.answer(&self.terms.query(&facts, limit))? {
                    Answer::Never => {}
                    Answer::Unknown => gave_up = true,
                    Answer::Example(example) => {
                        let args = self.params.iter();
                        let args = args
                            .map(|(_, value)| concrete(program, value, &example, true, &no_list));
                        let args = args.collect::<Vec<_>>();
                        let shown = self.shown(program, &example);
                        if let Some(broken) = self.run(program, args.clone()) {
                            return Ok(Verdict::Broken(self.example(shown, args, &broken)));
                        }
                        unconfirmed = Some(list(&shown));
                    }
                }
            }
        }
        // The invariants alone keep the clause from being broken.
        let mut needs_invariants = false;
        if unconfirmed.is_none() && !gave_up && self.invariants != Term::Bool(true) {
            let facts = self.terms.query(&facts[..2], None);
            needs_invariants = matches!(solver.answer(&facts)?, Answer::Example(_));
        }
        let unknown = self.terms.unknowns_in(is_open).next();
        Ok(Verdict::Open(match (unknown, unconfirmed) {
            (Some(unknown), _) => format!("the solver does not know {}", unknown.what),
            (None, Some(args)) => format!("a run with {args} did not confirm the solver"),
            (None, None) if needs_invariants => {
                "the solver does not rely on the invariant of an argument".to_string()
            }
            (None, None) if gave_up => "the solver gave up".to_string(),
            (None, None) => "the solver found that the clause itself can panic".to_string(),
        }))
    }

    /// The parameters with their values in `example`, without what does not matter.
    fn shown(&self, program: &TypedProgram, example: &Example) -> Vec<(String, String)> {
        let shown = self.params.iter().filter_map(|(param, value)| {
            let is_simple = !matches!(value, walk::Value::Struct { .. } | walk::Value::Enum { .. });
            let value = concrete(program, value, example, is_simple, &no_list);
            Some((param.name.clone(), value.text()?))
        });
        shown.collect()
    }

    /// Runs the function and looks whether it breaks this clause at this place.
    fn run(&self, program: &TypedProgram<'p>, args: Vec<evaluate::Value>) -> Option<Broken<'p>> {
        let broken = first_broken(program, self.func, args)?;
        let is_clause = std::ptr::eq(broken.clause, self.obligation.clause);
        let is_same = is_clause && broken.site == self.obligation.place.site();
        is_same.then_some(broken)
    }

    fn example(
        &self,
        args: Vec<(String, String)>,
        arguments: Vec<evaluate::Value>,
        broken: &Broken,
    ) -> BrokenExample {
        let mut values = Vec::new();
        super::calls::each_place(self.obligation.clause, &mut |place| {
            let name = super::text::expr(place);
            let known = broken.value_of(place).and_then(|value| value.text());
            if let Some(known) = known.filter(|_| values.iter().all(|(it, _)| *it != name)) {
                values.push((name, known));
            }
        });
        BrokenExample {
            args,
            arguments,
            values,
            result: broken.result,
        }
    }
}

/// The `value` of a parameter in `example`. A part that does not matter there is
/// zero with `is_whole`, else it is not known. `list` makes a list from its type and its
/// length, which is `None` when it does not matter or is too large.
fn concrete(
    program: &TypedProgram,
    value: &walk::Value,
    example: &Example,
    is_whole: bool,
    list: &dyn Fn(&DataName, Option<usize>) -> evaluate::Value,
) -> evaluate::Value {
    let known = |term: &Term| match term {
        Term::Name(name) => example.get(name).copied(),
        term => Some(*term),
    };
    let nothing = |value| match is_whole {
        true => value,
        false => evaluate::Value::Any,
    };
    match value {
        walk::Value::Int { term, kind } => {
            let whole = |value| evaluate::Value::Int { value, kind: *kind };
            match known(term) {
                Some(Term::Int(value)) => whole(value),
                _ => nothing(whole(ExactInt::from(0u128))),
            }
        }
        walk::Value::Bool(term) => match known(term) {
            Some(Term::Bool(value)) => evaluate::Value::Bool(value),
            _ => nothing(evaluate::Value::Bool(false)),
        },
        walk::Value::Unit => evaluate::Value::Unit,
        walk::Value::Struct { ty, fields } => {
            let fields = fields.iter().map(|(name, field)| {
                let field = concrete(program, field, example, is_whole, list);
                (name.clone(), field)
            });
            evaluate::Value::Struct {
                ty: ty.clone(),
                fields: fields.collect(),
            }
        }
        walk::Value::Enum {
            ty,
            variant,
            payloads,
        } => {
            let index = match known(variant) {
                Some(Term::Int(index)) => usize::try_from(index.magnitude()).ok(),
                _ if is_whole => Some(0),
                _ => None,
            };
            let (Some(index), Data::Enum(variants)) = (index, program.data(ty)) else {
                return evaluate::Value::Any;
            };
            let Some((name, _)) = variants.get(index) else {
                return evaluate::Value::Any;
            };
            let payload = payloads[index].as_ref();
            let payload = payload.map(|it| concrete(program, it, example, is_whole, list));
            evaluate::Value::Enum {
                ty: ty.clone(),
                name: name.to_string(),
                variant: index,
                payload: payload.map(Box::new),
            }
        }
        walk::Value::List { ty, length } => match known(length) {
            Some(Term::Int(length)) => list(ty, usize::try_from(length.magnitude()).ok()),
            _ => list(ty, Some(0)),
        },
        walk::Value::Other => evaluate::Value::Any,
    }
}

/// The walk for clauses knows nothing about lists.
fn no_list(_: &DataName, _: Option<usize>) -> evaluate::Value {
    evaluate::Value::Any
}

/// "`x = 1`, `y = 2` and `z = 3`".
pub(crate) fn list(values: &[(String, String)]) -> String {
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
