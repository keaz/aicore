//! What the `ensures` clauses of a called function say about its result, when the walk asks
//! about all places.
//!
//! A clause is a condition, so [`Walk::when`] could add it to the facts, and this is what a
//! normal check does. Here the walk looks at two forms first, because they say what the
//! result *is*:
//!
//! - `vec_len(result) == vec_len(v) + 1`: the part of the result gets the value of the
//!   other side. Without this, each call would add one more number and two facts about it.
//!   After `at < 0 || ..` this counts where `at < 0` cannot be true.
//! - `match result { Some(_) => .., None => .. }`: a variant with a condition that cannot be
//!   true here is not possible. The conditions of the others are facts on the ways where the
//!   result has this variant, so the call does not split the way. It does split the way when
//!   one of these conditions does, such as `a || b`.
//!
//! `start < 0 || vec_len(result) == end - start` says nothing about the result where
//! `start < 0`, and most programs never ask that after the call. Where many ways go through the
//! call, two for each would soon be too many. So the walk goes on with one then, and the
//! clause waits ([`Waiting`]): when a place or a limit of a loop stays open and has to do with a
//! number in the clause, the walk reads the clause again with all that it knows there.
//!
//! The functions of `std` that are written in C have such clauses. They are claims about C
//! code: no proof stands behind them, and `tests/std_clause_tests.rs` checks each one with
//! many arguments.

use std::collections::BTreeSet;
use std::rc::Rc;

use super::types::Arguments;
use super::{names_in, Atom, Known, Locals, Sum, Walk, Way};
use crate::ast::BinOp;
use crate::ir;

/// More than the number of each value.
const NO_VALUE: Atom = Atom::MAX;

/// So many ways a loop makes of each way that comes to it. A clause can split ways while the
/// walk still follows all of them after one loop. With too many, it would forget on which one
/// an index is inside.
const WAYS_OF_A_LOOP: usize = 4;
/// The most work for reading the waiting clauses for one place.
const MAX_EFFORT_FOR_WAITING: usize = 20_000;
/// All places together get this part of the work for a function, on top of it. So a function
/// with many calls loses no other proof.
pub(super) const PART_FOR_WAITING: usize = 4;

/// A clause of a call that the walk did not follow on ways of its own. The values of the call
/// never change, so the clause stays true on each way that comes from it. It says nothing about
/// other ways, also when they have the same arguments.
pub(super) struct Waiting<'p> {
    clause: &'p ir::Expr,
    /// The arguments and the result of the call.
    locals: Locals,
    /// The numbers that the clause is about: those of the result, and others that it can say
    /// something about, such as `at` in `at < 0 || at < vec_len(v) && result == at`.
    about: Vec<Atom>,
    arguments: Arguments,
}

impl<'p> Walk<'p, '_> {
    /// The ways after a call whose result fulfills `clause`. The numbers of the result are
    /// `own` or higher.
    pub(super) fn ways_after_clause(
        &mut self,
        ways: Vec<Way>,
        clause: &'p ir::Expr,
        own: Atom,
    ) -> Vec<Way> {
        if self.talk.is_none() || !is_silent_on_one_side(clause) {
            return self.promised_ways(ways, clause, own);
        }
        let value = if ways.len() == 1 { own } else { NO_VALUE };
        let mut all_ends = Vec::new();
        for way in ways {
            let ends = self.promised_ways(vec![way.clone()], clause, value);
            all_ends.extend(self.with_few_ends(&way, ends, clause, own));
        }
        self.joined_ways(all_ends)
    }

    /// `ends`, the ways after `way` on which `clause` is true, or one way instead of them when
    /// there are many.
    fn with_few_ends(
        &mut self,
        way: &Way,
        ends: Vec<Way>,
        clause: &'p ir::Expr,
        own: Atom,
    ) -> Vec<Way> {
        let all = self.beside.saturating_mul(ends.len());
        // Two ways are never too many for a walk that follows only a few.
        let is_few = all <= 2 || all.saturating_mul(WAYS_OF_A_LOOP) <= self.most_ways;
        if ends.len() < 2 || is_few {
            return ends;
        }
        let facts = ends.iter().flat_map(|end| end.facts.since(&way.facts));
        let atoms = facts.flat_map(|fact| fact.atoms().collect::<Vec<_>>());
        let about = atoms.collect::<BTreeSet<_>>();
        if about.last().is_none_or(|atom| *atom < own) {
            // The result has no number, so the clause could not say later which one it was.
            return ends;
        }
        self.has_joined = true;
        let mut ends = self.joined_twins(ends);
        for end in &mut ends {
            end.facts.note(self.waiting.len());
        }
        self.waiting.push(Rc::new(Waiting {
            clause,
            locals: way.locals.clone(),
            about: about.into_iter().collect(),
            arguments: self.arguments.clone(),
        }));
        ends
    }

    /// The ways of `way` on which the waiting clauses are true that have to do with `atoms`,
    /// when there are some.
    pub(super) fn ways_after_waiting(&mut self, way: &Way, atoms: &[Atom]) -> Option<Vec<Way>> {
        let left = self.effort_for_waiting.as_ref();
        let has_work_left = left.is_some_and(|it| !it.is_used_up()) && !self.is_brief();
        if way.facts.noted().is_empty() || atoms.is_empty() || !has_work_left {
            return None;
        }
        let near = way.facts.connected(atoms.iter().copied());
        let waiting = way.facts.noted().iter().map(|it| &self.waiting[*it]);
        let waiting = waiting.filter(|it| it.about.iter().any(|atom| near.contains(*atom)));
        let waiting = waiting.cloned().collect::<Vec<_>>();
        if waiting.is_empty() {
            return None;
        }
        let effort = self.effort_for_waiting.take()?;
        let outer = std::mem::replace(&mut self.effort, effort);
        let part = self.effort.part(MAX_EFFORT_FOR_WAITING);
        // The places in a clause are not those of the function.
        self.silent += 1;
        let mut ways = vec![way.clone()];
        for it in waiting {
            if self.effort.is_used_up() {
                break;
            }
            let arguments = std::mem::replace(&mut self.arguments, it.arguments.clone());
            ways.iter_mut()
                .for_each(|way| way.locals = it.locals.clone());
            ways = self.when(ways, it.clause, true);
            self.keep_possible(&mut ways);
            self.arguments = arguments;
        }
        self.silent -= 1;
        let (_, was_enough) = self.effort.end(part);
        self.effort_for_waiting = Some(std::mem::replace(&mut self.effort, outer));
        was_enough.then_some(ways)
    }

    /// Whether `sum` is at least 0 on `way`, also with the waiting clauses.
    pub(super) fn proves(&mut self, way: &Way, sum: &Sum) -> bool {
        if way.facts.prove(sum, &self.effort) {
            return true;
        }
        let atoms = sum.atoms().collect::<Vec<_>>();
        let ways = self.ways_after_waiting(way, &atoms);
        ways.is_some_and(|ways| ways.iter().all(|it| it.facts.prove(sum, &self.effort)))
    }

    /// The ways on which `clause` is true. It says something about a new value, whose number
    /// and the numbers of its parts are `own` or higher.
    ///
    /// What a value is does not depend on the way. So the two forms count only while there is
    /// one way: after `if n > 0 { .. } else { .. }` there are two, and both have this value.
    pub(super) fn promised_ways(
        &mut self,
        ways: Vec<Way>,
        clause: &'p ir::Expr,
        own: Atom,
    ) -> Vec<Way> {
        if self.talk.is_none() {
            return self.when(ways, clause, true);
        }
        let own = if ways.len() == 1 { own } else { NO_VALUE };
        let mut all_ends = Vec::new();
        for way in ways {
            all_ends.extend(self.promised_on(way, clause, own));
        }
        self.joined_ways(all_ends)
    }

    fn promised_on(&mut self, way: Way, clause: &'p ir::Expr, own: Atom) -> Vec<Way> {
        match &clause.kind {
            ir::ExprKind::Binary {
                op: super::BinOp::And,
                lhs,
                rhs,
            } => {
                let ways = self.promised_on(way, lhs, own);
                return self.promised_ways(ways, rhs, own);
            }
            ir::ExprKind::Binary {
                op: super::BinOp::Eq,
                lhs,
                rhs,
            } => {
                if let Some(way) = self.with_defined_part(&way, lhs, rhs, own) {
                    return vec![way];
                }
            }
            ir::ExprKind::Binary {
                op: super::BinOp::Or,
                lhs,
                rhs,
            } => {
                let (mut ends, others) = self.branches(way, lhs);
                self.keep_possible(&mut ends);
                // With an end here, the other side is only true on the other ways.
                let own = if ends.is_empty() { own } else { NO_VALUE };
                ends.extend(self.promised_ways(others, rhs, own));
                return self.joined_ways(ends);
            }
            ir::ExprKind::Match { expr, arms } => {
                if let Some(ways) = self.with_variants(&way, expr, arms, own) {
                    return ways;
                }
            }
            _ => {}
        }
        let mut ways = self.when(vec![way], clause, true);
        if ways.len() > 1 {
            self.keep_possible(&mut ways);
        }
        ways
    }

    /// Drops the ways that no program takes.
    fn keep_possible(&mut self, ways: &mut Vec<Way>) {
        ways.retain(|way| !way.facts.has_conflict(&self.effort));
    }

    /// The way after `part == value`, when `part` is a part of the new value, and `value` has
    /// one value here. The part gets this value.
    fn with_defined_part(
        &mut self,
        way: &Way,
        part: &'p ir::Expr,
        value: &'p ir::Expr,
        own: Atom,
    ) -> Option<Way> {
        let first = self.atoms.len() as Atom;
        let mut parts = self.expr(way.clone(), part);
        let (Some((_, Known::Int(part, _))), true) = (parts.pop(), parts.is_empty()) else {
            return None;
        };
        let part = part.as_atom().filter(|atom| *atom >= own)?;
        let mut values = self.expr(way.clone(), value);
        if values.len() > 1 {
            values.retain(|(way, _)| !way.facts.has_conflict(&self.effort));
        }
        let (Some((mut way, Known::Int(value, _))), true) = (values.pop(), values.is_empty())
        else {
            return None;
        };
        let is_other = value.atoms().all(|atom| atom != part);
        if !is_other || !self.define(own, part, &value) {
            return None;
        }
        if part < first {
            // A clause before this one can have facts about the part.
            way.facts.add_zero(Sum::atom(part).plus(-1, &value)?);
        }
        Some(way)
    }

    /// Puts `value` in the place of the number `part`, which is a part of one of the values
    /// from `own` on.
    fn define(&mut self, own: Atom, part: Atom, value: &Sum) -> bool {
        let is_part = |known: &Known| match known {
            Known::Int(sum, _) => sum.as_atom() == Some(part),
            _ => false,
        };
        let known = self.parts.of_all_from(own);
        let Some(known) = known.into_iter().find(|known| is_part(known)) else {
            return false;
        };
        *known = Known::Int(value.clone(), known.kind());
        true
    }

    /// The ways after `match value { .. }`, where `value` is a new value of an enum, and each
    /// arm has a condition for one variant.
    fn with_variants(
        &mut self,
        way: &Way,
        value: &'p ir::Expr,
        arms: &'p [ir::MatchArm],
        own: Atom,
    ) -> Option<Vec<Way>> {
        let mut names = Vec::new();
        for arm in arms {
            let ir::PatternKind::Variant { name, args } = &arm.pattern.kind else {
                return None;
            };
            let is_whole = args
                .iter()
                .all(|it| matches!(it.kind, ir::PatternKind::Wildcard | ir::PatternKind::Var(_)));
            if !is_whole || arm.guard.is_some() {
                return None;
            }
            let name = super::variants::last_name(name);
            if names.contains(&name) {
                // The program never comes to the second arm for a variant.
                return None;
            }
            names.push(name);
        }
        let mut values = self.expr(way.clone(), value);
        let (Some((way, value)), true) = (values.pop(), values.is_empty()) else {
            return None;
        };
        let Known::Data(atom) = value else {
            return None;
        };
        if atom < own || names.iter().any(|name| self.is_tuple(name, &value)) {
            return None;
        }
        let mut possible = Vec::new();
        for (arm, name) in arms.iter().zip(names) {
            let mut start = way.clone();
            // Here is only one variant, so only the value in it has no other way.
            let own = self.atoms.len() as Atom;
            self.bind_pattern(&mut start, &arm.pattern, &value, true);
            let ends = self.promised_on(start, &arm.body, own);
            // Also for a variant that is not possible: its facts say which values do not fit.
            // A way that comes here all the same can meet other ways, and a proof about these
            // values looks only at facts about them.
            match &ends[..] {
                [end] => {
                    let facts = end.facts.since(&way.facts);
                    self.promise(atom, name, facts);
                }
                [] => {}
                // A condition such as `a || b` needs a way for each side.
                _ => return None,
            }
            let is_possible = |end: &Way| !end.facts.has_conflict(&self.effort);
            if ends.iter().any(is_possible) {
                possible.push(name);
            }
        }
        if let [name] = possible[..] {
            self.set_variant(atom, name, None);
        }
        Some(match possible.is_empty() {
            true => Vec::new(),
            false => vec![way],
        })
    }
}

/// Whether `clause` is `a || b`, and one side says nothing about the result.
fn is_silent_on_one_side(clause: &ir::Expr) -> bool {
    let ir::ExprKind::Binary {
        op: BinOp::Or,
        lhs,
        rhs,
    } = &clause.kind
    else {
        return false;
    };
    let is_silent = |side: &ir::Expr| {
        let mut names = BTreeSet::new();
        names_in(side, &mut names);
        !names.contains("result")
    };
    is_silent(lhs) || is_silent(rhs)
}
