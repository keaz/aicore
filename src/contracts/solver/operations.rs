//! Input that breaks an operation, and proofs that the compiler does not have (`liyana check
//! --solver`).
//!
//! The compiler leaves an operation open when its own rules do not prove it. `z3` then looks
//! for arguments with which the operation stops the program. They count only when a run of the
//! function with them stops at this place, as for the examples of clauses.
//!
//! No answer changes what the compiler accepts, and none changes a program.

use std::cell::Cell;
use std::path::PathBuf;

use super::arguments::{values_of, Known, MAX_LENGTH};
use super::evaluate::{items_of, try_call, Outcome, Reason, Stopped, Value, Why};
use super::program::{DataName, KnownTypes, Type, TypeArgs, TypedProgram};
use super::terms::{Answer, Example, Term, Terms};
use super::z3::Solver;
use super::{concrete, in_parallel, walk, LIMITS};
use crate::ast::BinOp;
use crate::contracts::places::Kind;
use crate::ir;
use crate::ownership::type_args;
use crate::span::Span;
use crate::typecheck::TypecheckOutput;

/// The most expressions that a run evaluates.
const MAX_STEPS: u32 = 200_000;
/// `z3` knows only the length of a list. The elements are the values with these numbers in
/// the list of simple values: for integers 0, 1, the largest and the smallest one.
const ELEMENTS: [Element; 4] = [
    Element::FromStart(0),
    Element::FromStart(1),
    Element::FromEnd(1),
    Element::FromEnd(2),
];
/// The lengths for all lists when no run with those of `z3` confirms an example.
const LENGTHS: [usize; 3] = [1, 2, 3];

#[derive(Debug, Clone, Copy)]
enum Element {
    FromStart(usize),
    FromEnd(usize),
}

/// The lists of the arguments for a run.
#[derive(Debug, Clone, Copy)]
struct Lists {
    element: Element,
    /// `None` for the lengths that `z3` found.
    length: Option<usize>,
}

/// An operation that the compiler does not prove.
#[derive(Debug, Clone, Copy)]
pub(in crate::contracts) struct OpenOperation<'p> {
    pub(in crate::contracts) func: &'p ir::Function,
    pub(in crate::contracts) kind: Kind,
    /// The place in the message of the program.
    pub(in crate::contracts) span: Span,
}

/// What `z3` knows about an operation.
pub(in crate::contracts) enum Verdict<'p> {
    /// It never stops the program.
    Proved,
    /// A run with these arguments stops there.
    Stops {
        args: Vec<Value>,
        stopped: Stopped<'p>,
    },
    Open,
}

/// Questions about the operations of a program.
pub(in crate::contracts) struct Asker<'p> {
    pub(super) program: TypedProgram<'p>,
    pub(super) solver: Solver,
}

impl<'p> Asker<'p> {
    /// `answers` is the folder for the answers of `z3`. The error is a message about `z3`.
    pub(in crate::contracts) fn new(
        program: &'p ir::Program,
        checked: &'p TypecheckOutput,
        answers: Option<PathBuf>,
    ) -> Result<Self, String> {
        Ok(Self {
            solver: Solver::find(answers)?,
            program: TypedProgram::new(program, checked),
        })
    }

    /// The answers for `open`, in the same order. The operations of a function stand next to
    /// each other.
    pub(in crate::contracts) fn verdicts(
        &self,
        open: &[OpenOperation<'p>],
    ) -> Result<Vec<Verdict<'p>>, String> {
        let functions = open.chunk_by(|a, b| a.func.symbol == b.func.symbol);
        let functions = functions.collect::<Vec<_>>();
        let verdicts = in_parallel(&functions, |open| self.verdicts_in_function(open));
        let mut all = Vec::new();
        for verdicts in verdicts {
            all.extend(verdicts?);
        }
        Ok(all)
    }

    fn verdicts_in_function(&self, open: &[OpenOperation<'p>]) -> Result<Vec<Verdict<'p>>, String> {
        let Some(first) = open.first() else {
            return Ok(Vec::new());
        };
        // A method knows the clauses that it has from its trait.
        let func = match self.program.function(first.func.symbol) {
            Some(known) if first.func.requires.is_none() => known,
            _ => first.func,
        };
        let walk::Operations {
            mut terms,
            params,
            invariants,
            operations,
        } = walk::operations(&self.program, func);
        // Only an example without unknown values is one of the program.
        let are_known = terms.is_known(invariants);
        let invariants = terms.and(invariants, are_known);
        let of_function = OfFunction {
            asker: self,
            func,
            params: &params,
            known: Known::of_functions(&[(&self.program, func)]),
            types: KnownTypes::default(),
            can_run: !func.params.iter().any(|it| self.program.can_drop(it.ty)),
        };
        let verdicts = open.iter().map(|open| {
            let mut found = operations.iter();
            let found = found.find(|it| it.kind == open.kind && it.span == open.span);
            // The walk does not know each kind of index.
            let Some(found) = found else {
                return Ok(Verdict::Open);
            };
            of_function.verdict(&mut terms, found, invariants)
        });
        verdicts.collect()
    }
}

struct OfFunction<'p, 'a> {
    asker: &'a Asker<'p>,
    func: &'p ir::Function,
    params: &'a [(&'p ir::Param, walk::Value)],
    known: Known,
    types: KnownTypes<'p>,
    /// A `drop` method of an argument runs where the evaluator does not see it.
    can_run: bool,
}

impl<'p> OfFunction<'p, '_> {
    fn verdict(
        &self,
        terms: &mut Terms,
        operation: &walk::Operation,
        invariants: Term,
    ) -> Result<Verdict<'p>, String> {
        let stops = operation.stops;
        if stops == Term::Bool(false) {
            return Ok(Verdict::Proved);
        }
        let solver = &self.asker.solver;
        if solver.answer(&terms.query(&[stops], None))? == Answer::Never {
            return Ok(Verdict::Proved);
        }
        if !self.can_run {
            return Ok(Verdict::Open);
        }
        if self.params.is_empty() {
            // Nothing to look for: there is one run.
            let args = Vec::new();
            return Ok(match self.run(operation, &args) {
                Some(stopped) => Verdict::Stops { args, stopped },
                None => Verdict::Open,
            });
        }
        // First the examples for which no unknown value decides. In a loop there is none, and
        // a run says whether the arguments lead to the pass that `z3` means.
        let is_known = terms.is_known(stops);
        let mut last = None;
        for (facts, limits) in [
            ([stops, invariants, is_known], &LIMITS[..]),
            ([stops, invariants, Term::Bool(true)], &LIMITS[1..]),
        ] {
            if facts.contains(&Term::Bool(false)) {
                continue;
            }
            for limit in limits {
                let answer = solver.answer(&terms.query(&facts, *limit))?;
                let Answer::Example(example) = answer else {
                    continue;
                };
                if let Some(verdict) = self.confirmed(operation, &example, None) {
                    return Ok(verdict);
                }
                last = Some(example);
            }
        }
        let mut lengths = LENGTHS.into_iter();
        let longer = last.and_then(|example| {
            lengths.find_map(|length| self.confirmed(operation, &example, Some(length)))
        });
        Ok(longer.unwrap_or(Verdict::Open))
    }

    /// Runs the function with the arguments of `example`, and once for each kind of elements
    /// when it gets a list. `length` is another length for all lists.
    fn confirmed(
        &self,
        operation: &walk::Operation,
        example: &Example,
        length: Option<usize>,
    ) -> Option<Verdict<'p>> {
        for element in ELEMENTS {
            let (args, has_lists) = self.arguments(example, Lists { element, length });
            if length.is_some() && !has_lists {
                return None;
            }
            if let Some(stopped) = self.run(operation, &args) {
                return Some(Verdict::Stops { args, stopped });
            }
            if !has_lists {
                return None;
            }
        }
        None
    }

    /// The arguments, and whether there is a list in them.
    fn arguments(&self, example: &Example, lists: Lists) -> (Vec<Value>, bool) {
        let program = &self.asker.program;
        let has_lists = Cell::new(false);
        let list = |ty: &DataName, length: Option<usize>| {
            has_lists.set(true);
            self.list(ty, lists, length).unwrap_or(Value::Any)
        };
        let args = self.params.iter().map(|(param, value)| {
            let value = concrete(program, value, example, true, &list);
            match value {
                Value::Any => self.simple_value(param.ty).unwrap_or(Value::Any),
                value => value,
            }
        });
        let args = args.collect();
        (args, has_lists.get())
    }

    /// A value of a type that `z3` knows nothing about, such as a text.
    fn simple_value(&self, ty: ir::TypeId) -> Option<Value> {
        let program = &self.asker.program;
        let ty = program.type_with_id(ty, &TypeArgs::new());
        let values = values_of(program, &self.types, &ty, &self.known, false)?;
        values.values.into_iter().next()
    }

    fn list(&self, ty: &DataName, lists: Lists, length: Option<usize>) -> Option<Value> {
        let length = lists.length.or(length)?;
        if length as i128 > MAX_LENGTH {
            return None;
        }
        let element = type_args(ty).into_iter().next()?;
        let program = &self.asker.program;
        let element: Type = program.type_named(&element, &TypeArgs::new());
        let element = values_of(program, &self.types, &element, &self.known, false);
        let element = element.and_then(|it| {
            let values = it.values;
            let place = match lists.element {
                Element::FromStart(place) => place,
                Element::FromEnd(place) => values.len().checked_sub(place)?,
            };
            values.get(place).cloned()
        });
        // Nobody can make an element of some types here. A run can still count them.
        let element = element.unwrap_or(Value::Any);
        items_of(ty, vec![vec![element; length]]).pop()
    }

    /// Why a run with `args` stops at `operation`, when it does.
    fn run(&self, operation: &walk::Operation, args: &[Value]) -> Option<Stopped<'p>> {
        let program = &self.asker.program;
        let mut known = KnownTypes::default();
        let (outcome, _) = try_call(program, self.func, args, MAX_STEPS, &mut known);
        let Outcome::Stopped(stopped) = outcome else {
            return None;
        };
        let Why::Panic(reason) = &stopped.why else {
            return None;
        };
        let place = stopped.places.last()?;
        let is_here = place.func.is_some_and(|it| it.symbol == self.func.symbol)
            && place.span == operation.span;
        (is_here && kind_of(reason) == Some(operation.kind)).then_some(stopped)
    }
}

/// The kind of the places that can stop the program for this reason.
fn kind_of(reason: &Reason) -> Option<Kind> {
    match reason {
        Reason::Overflow { op, .. } if matches!(op, BinOp::Div | BinOp::Mod) => {
            Some(Kind::Division)
        }
        Reason::Overflow { .. } | Reason::Negation { .. } => Some(Kind::Overflow),
        Reason::ByZero { .. } => Some(Kind::Division),
        Reason::Shift { .. } => Some(Kind::Shift),
        Reason::Index { .. } => Some(Kind::Index),
        Reason::Assert | Reason::Called => None,
    }
}
