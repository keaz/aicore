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
//! The functions of `std` that are written in C have such clauses. They are claims about C
//! code: no proof stands behind them, and `tests/std_clause_tests.rs` checks each one with
//! many arguments.

use super::{Atom, Known, Sum, Walk, Way};
use crate::ir;

/// More than the number of each value.
const NO_VALUE: Atom = Atom::MAX;

impl<'p> Walk<'p, '_> {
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
