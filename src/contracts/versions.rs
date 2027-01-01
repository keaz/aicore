//! Calls two versions of a function with the same arguments (`liyana diff --behavior`).
//!
//! The runs and the values are those of `liyana check` (see [`super::trial`]). The numbers and
//! texts for the values come from the code of both versions. A stop of the program is a
//! result too. Two stops are no difference, as in a proof of the solver, but the first ones
//! with two kinds of reasons are kept.
//!
//! Runs only show differences. That two versions do the same is said only by the solver.

use super::solver::arguments::Known;
use super::solver::evaluate::{try_call, Outcome, Owner, Reason, Stopped, Value, Why};
use super::solver::program::{Data, KnownTypes, Type, TypeArgs, TypedProgram};
use super::solver::search::choices;
use super::solver::{in_parallel, Prover, Sameness};
use super::trial::{more_choices, reason_of, shown, shown_arguments, types_of, values_for};
use crate::diagnostics::{shown_text, TriedValue};
use crate::ir;
use crate::ownership::{base_of, type_args};
use crate::typecheck::TypecheckOutput;

/// How many times the steps of one call all calls of a function can have.
const CALLS_IN_ALL: u64 = 25;
/// The most calls with short values.
const MAX_CALLS: usize = 400;
/// After so many calls without a single known end, the function gets no more calls.
const MAX_UNKNOWN: usize = 20;

/// Two versions of a program.
pub(crate) struct Versions<'p> {
    pub(crate) old: TypedProgram<'p>,
    pub(crate) new: TypedProgram<'p>,
    /// The most steps of one call.
    max_steps: u32,
    prover: Option<Prover>,
}

/// How a call ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum End {
    Returned(String),
    Stopped(String),
}

/// A call with two different ends.
#[derive(Debug, Clone)]
pub(crate) struct Difference {
    pub(crate) arguments: Vec<TriedValue>,
    pub(crate) old: End,
    pub(crate) new: End,
}

/// The calls that only one version accepts.
#[derive(Debug, Clone, Default)]
pub(crate) struct OneSided {
    pub(crate) calls: usize,
    /// The first of them.
    pub(crate) arguments: Vec<TriedValue>,
}

/// What the calls of two versions of a function have shown.
#[derive(Default)]
pub(crate) struct Comparison {
    /// The calls that both versions accept and whose ends are known.
    pub(crate) calls: usize,
    /// How many of them have two different ends, and the shortest one.
    pub(crate) different: usize,
    pub(crate) example: Option<Difference>,
    /// The first call that stops in both versions, for two kinds of reasons.
    pub(crate) other_stop: Option<Difference>,
    /// Only the solver knew the arguments of the example.
    pub(crate) is_from_solver: bool,
    pub(crate) only_old: OneSided,
    pub(crate) only_new: OneSided,
    /// The calls with more steps than allowed, in one version or in both.
    pub(crate) too_long: usize,
    /// The first call that ended in only one version, and whether that was the new one.
    pub(crate) ended_once: Option<(Vec<TriedValue>, bool)>,
    /// The calls with an operation or a result that a run does not know.
    pub(crate) unknown: usize,
    /// Why there were no calls at all.
    pub(crate) no_calls: Option<String>,
    pub(crate) proof: Option<Sameness>,
    /// The solver did not work.
    pub(crate) failure: Option<String>,
}

impl<'p> Versions<'p> {
    pub(crate) fn new(
        old: (&'p ir::Program, &'p TypecheckOutput),
        new: (&'p ir::Program, &'p TypecheckOutput),
        max_steps: u32,
        prover: Option<Prover>,
    ) -> Self {
        Self {
            old: TypedProgram::new(old.0, old.1),
            new: TypedProgram::new(new.0, new.1),
            max_steps,
            prover,
        }
    }

    /// The name of a type that is not the same in `old` and `new`, although the signatures
    /// are.
    pub(crate) fn other_type(&self, old: &ir::Function, new: &ir::Function) -> Option<String> {
        let ids = |func: &ir::Function| {
            let params = func.params.iter().map(|param| param.ty);
            params.chain([func.ret_type]).collect::<Vec<_>>()
        };
        let types = ids(old).into_iter().zip(ids(new));
        let mut seen = Vec::new();
        for (old, new) in types {
            let old = self.old.type_with_id(old, &TypeArgs::new());
            let new = self.new.type_with_id(new, &TypeArgs::new());
            if let Some(other) = self.other_part(&old, &new, &mut seen) {
                return Some(shown_text(other));
            }
        }
        None
    }

    /// The first type in `old` that has other parts in `new`.
    fn other_part(&self, old: &Type, new: &Type, seen: &mut Vec<String>) -> Option<String> {
        let (Type::Data(name) | Type::Other(name)) = old else {
            return (old != new).then(|| match new {
                Type::Data(name) | Type::Other(name) => name.to_string(),
                _ => "a simple type".to_string(),
            });
        };
        if old != new {
            return Some(name.to_string());
        }
        if seen.iter().any(|it| **it == **name) {
            return None;
        }
        seen.push(name.to_string());
        if let Type::Other(_) = old {
            return type_args(name).iter().find_map(|part| {
                let old = self.old.type_named(part, &TypeArgs::new());
                let new = self.new.type_named(part, &TypeArgs::new());
                self.other_part(&old, &new, seen)
            });
        }
        let (old, new) = (parts(self.old.data(name)), parts(self.new.data(name)));
        let names = |parts: &[(String, Option<Type>)]| {
            let names = parts.iter().map(|(name, ty)| (name.clone(), ty.is_some()));
            names.collect::<Vec<_>>()
        };
        if names(&old) != names(&new) {
            return Some(name.to_string());
        }
        let mut both = old.into_iter().zip(new);
        both.find_map(|((_, old), (_, new))| self.other_part(&old?, &new?, seen))
    }

    /// Compares each pair of an old and a new version. Both have the same types in the
    /// signature.
    pub(crate) fn compare_all(
        &self,
        pairs: &[(&'p ir::Function, &'p ir::Function)],
    ) -> Vec<Comparison> {
        in_parallel(pairs, |(old, new)| self.compare(old, new))
    }

    fn compare(&self, old: &'p ir::Function, new: &'p ir::Function) -> Comparison {
        let mut run = Run {
            versions: self,
            old,
            new,
            known_old: KnownTypes::default(),
            known_new: KnownTypes::default(),
            left: u64::from(self.max_steps) * CALLS_IN_ALL,
            found: Comparison::default(),
            length: usize::MAX,
        };
        if let Err(reason) = run.calls() {
            run.found.no_calls = Some(reason);
        }
        if let (Some(prover), 0) = (&self.prover, run.found.different) {
            match prover.compare((&self.old, old), (&self.new, new)) {
                Ok(proof) => {
                    // The calls before can have used all steps.
                    run.left = u64::from(self.max_steps) * 2;
                    for args in &proof.examples {
                        run.call(args);
                    }
                    run.found.is_from_solver = run.found.different > 0;
                    run.found.proof = Some(proof);
                }
                Err(failure) => run.found.failure = Some(failure),
            }
        }
        run.found
    }
}

/// The fields of a struct, or the variants of an enum.
fn parts(data: Data) -> Vec<(String, Option<Type>)> {
    match data {
        Data::Struct { fields, .. } => {
            let fields = fields.into_iter();
            fields.map(|(name, ty)| (name, Some(ty))).collect()
        }
        Data::Enum(variants) => {
            let variants = variants.into_iter();
            variants.map(|(name, ty)| (name.to_string(), ty)).collect()
        }
    }
}

struct Run<'p, 'a> {
    versions: &'a Versions<'p>,
    old: &'p ir::Function,
    new: &'p ir::Function,
    known_old: KnownTypes<'p>,
    known_new: KnownTypes<'p>,
    /// The steps that are left for all calls.
    left: u64,
    found: Comparison,
    /// How long the arguments of the example are.
    length: usize,
}

impl<'p> Run<'p, '_> {
    fn calls(&mut self) -> Result<(), String> {
        let program = &self.versions.new;
        types_of(program, self.new)?;
        types_of(&self.versions.old, self.old)?;
        if self.new.params.is_empty() {
            self.call(&[]);
            return Ok(());
        }
        let known = Known::of_functions(&[(program, self.new), (&self.versions.old, self.old)]);
        let no_values = |name| format!("no run makes a value of the type `{}`", shown_text(name));
        let values = |is_long| {
            values_for(program, &self.known_new, self.new, &known, is_long).map_err(no_values)
        };
        let (short, long) = (values(false)?, values(true)?);
        let lists = short.into_iter().map(|it| it.values).collect::<Vec<_>>();
        for args in choices(&lists, MAX_CALLS) {
            if !self.call(&args) {
                return Ok(());
            }
            let without_end = self.found.unknown + self.found.too_long;
            if self.found.calls == 0 && without_end >= MAX_UNKNOWN {
                return Ok(());
            }
        }
        if self.found.different == 0 {
            for args in more_choices(&long) {
                if !self.call(&args) {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// Calls both versions with `args`. `false` when no steps are left.
    fn call(&mut self, args: &[Value]) -> bool {
        if self.left == 0 {
            return false;
        }
        let Versions {
            old,
            new,
            max_steps,
            ..
        } = self.versions;
        let (old, steps) = try_call(old, self.old, args, *max_steps, &mut self.known_old);
        self.pay(steps);
        let (new, steps) = try_call(new, self.new, args, *max_steps, &mut self.known_new);
        self.pay(steps);
        let has_end = |it: &Outcome| matches!(it, Outcome::Returned(_) | Outcome::Stopped(_));
        let found = &mut self.found;
        match (&old, &new) {
            (Outcome::Refused, Outcome::Refused) => {}
            (Outcome::Refused, it) | (it, Outcome::Refused) if has_end(it) => {
                let one = match old {
                    Outcome::Refused => &mut found.only_new,
                    _ => &mut found.only_old,
                };
                if one.calls == 0 {
                    one.arguments = shown_arguments(self.new, args);
                }
                one.calls += 1;
            }
            (Outcome::Limit, _) | (_, Outcome::Limit) => {
                found.too_long += 1;
                if has_end(&old) || has_end(&new) {
                    let of_new = || (shown_arguments(self.new, args), has_end(&new));
                    found.ended_once.get_or_insert_with(of_new);
                }
            }
            (old, new) => match are_same(old, new) {
                None => found.unknown += 1,
                Some(true) => {
                    found.calls += 1;
                    if found.other_stop.is_none() && stop_for_other_reasons(old, new) {
                        found.other_stop = difference(shown_arguments(self.new, args), old, new);
                    }
                }
                Some(false) => {
                    found.calls += 1;
                    found.different += 1;
                    let arguments = shown_arguments(self.new, args);
                    let length = arguments.iter().map(|it| it.value.len()).sum();
                    if length < self.length {
                        self.length = length;
                        found.example = difference(arguments, old, new);
                    }
                }
            },
        }
        true
    }

    fn pay(&mut self, steps: u32) {
        // The start of a call is work too.
        self.left = self.left.saturating_sub(u64::from(steps) + 10);
    }
}

fn difference(arguments: Vec<TriedValue>, old: &Outcome, new: &Outcome) -> Option<Difference> {
    Some(Difference {
        arguments,
        old: end_of(old)?,
        new: end_of(new)?,
    })
}

/// How a call ends that returned or stopped.
fn end_of(outcome: &Outcome) -> Option<End> {
    match outcome {
        Outcome::Returned(value) => Some(End::Returned(shown(value))),
        Outcome::Stopped(stopped) => Some(End::Stopped(reason_of(stopped))),
        Outcome::Refused | Outcome::Limit | Outcome::Unknown => None,
    }
}

/// Whether two calls end in the same way. `None` when a run does not know it.
fn are_same(old: &Outcome, new: &Outcome) -> Option<bool> {
    match (old, new) {
        (Outcome::Returned(old), Outcome::Returned(new)) => are_equal(old, new),
        (Outcome::Stopped(_), Outcome::Stopped(_)) => Some(true),
        (Outcome::Returned(_), Outcome::Stopped(_))
        | (Outcome::Stopped(_), Outcome::Returned(_)) => Some(false),
        _ => None,
    }
}

fn stop_for_other_reasons(old: &Outcome, new: &Outcome) -> bool {
    match (old, new) {
        (Outcome::Stopped(old), Outcome::Stopped(new)) => kind_of(old) != kind_of(new),
        _ => false,
    }
}

/// Why a program stops, without the values, the operator and the place: `n + n` and `n * 2`
/// leave the type for the same arguments.
fn kind_of(stopped: &Stopped) -> String {
    let kind = match &stopped.why {
        Why::Panic(Reason::Assert) => "assert",
        Why::Panic(Reason::Called) => "panic",
        Why::Panic(reason) => {
            let code = reason.code();
            return code.split('{').next().unwrap_or_default().to_string();
        }
        Why::Broken(broken) => match broken.owner {
            Owner::Requires(_) => "requires",
            Owner::Ensures(_) => "ensures",
            Owner::Invariant(_) => "invariant of a type",
            Owner::Loop => "invariant of a loop",
            Owner::Measure => "decreases",
        },
    };
    kind.to_string()
}

/// Whether two values are the same in all parts. `None` when a run does not know a part and
/// the others are the same.
fn are_equal(a: &Value, b: &Value) -> Option<bool> {
    let all = |mut parts: Vec<Option<bool>>| {
        parts.sort_unstable_by_key(|it| match it {
            Some(false) => 0,
            None => 1,
            Some(true) => 2,
        });
        parts.first().copied().unwrap_or(Some(true))
    };
    match (a, b) {
        (Value::List { items: a, .. }, Value::List { items: b, .. }) => {
            let (a, b) = (a.as_slice(), b.as_slice());
            if a.len() != b.len() {
                return Some(false);
            }
            let parts = a.iter().zip(b);
            all(parts.map(|(a, b)| are_equal(a, b)).collect())
        }
        (
            Value::Struct { fields: a, ty },
            Value::Struct {
                fields: b,
                ty: other,
            },
        ) => {
            if base_of(ty) != base_of(other) || a.len() != b.len() {
                return None;
            }
            let parts = a.iter().zip(b);
            all(parts.map(|((_, a), (_, b))| are_equal(a, b)).collect())
        }
        (
            Value::Enum {
                variant: a,
                payload: inside,
                ..
            },
            Value::Enum {
                variant: b,
                payload: other,
                ..
            },
        ) => match (inside, other) {
            _ if a != b => Some(false),
            (Some(a), Some(b)) => are_equal(a, b),
            _ => Some(true),
        },
        (Value::Map { .. } | Value::Function(_) | Value::Written(_) | Value::Any, _)
        | (_, Value::Map { .. } | Value::Function(_) | Value::Written(_) | Value::Any) => None,
        // The bits of a NaN say nothing to a program. The two zeros are different: `1.0 / x`
        // shows it.
        (Value::Float(a), Value::Float(b)) => Some(a == b || (a.is_nan() && b.is_nan())),
        (a, b) => Some(a == b),
    }
}
