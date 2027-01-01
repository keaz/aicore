//! What stays true in each round of a loop, and where several ways meet, when the walk asks
//! about all places.
//!
//! The walk guesses facts, such as "`i` is not above `v.len()`", and keeps those that are
//! true when the loop starts and again after each round. A guess comes from the names of
//! the loop and from its comparisons. A wrong one costs only time: the round does not
//! prove it.
//!
//! A loop that changes `self.at` does not change `self.data`, and `v[i] = x` does not change
//! how long `v` is. So a round starts with new values only for the parts that it changes.

use std::collections::{BTreeMap, BTreeSet};

use super::{change_of_expr, changes_receiver, each_expr, each_expr_of_block, place, whole_number};
use super::{Effort, Known, Parts, Scope, Sum, Walk, Way, LEN};
use crate::ast::BinOp;
use crate::const_eval::IntKind;
use crate::ir;
use crate::totality::{for_each_child, Child};

/// The most guesses for one loop, after a look at its start.
const MAX_LIMITS: usize = 48;
/// The most comparisons of two values that a loop looks at.
const MAX_PAIRS: usize = 160;
/// The most numbers of one local that a loop looks at, such as the fields of a struct.
const MAX_TERMS_OF_LOCAL: usize = 8;
/// Structs inside of each other, to look for numbers.
const MAX_DEPTH: usize = 3;
/// So many lengths and so many changed numbers are compared where many ways meet.
const MAX_LENGTHS: usize = 6;
const MAX_MEETINGS: usize = 8;

/// The parts of a value that some code changes.
#[derive(Debug, Default)]
struct Changed {
    is_whole: bool,
    /// A new whole value can come from somewhere else, so nobody here checked its invariant.
    is_foreign: bool,
    /// An element changes, but not how many there are.
    has_elements: bool,
    fields: BTreeMap<String, Changed>,
}

/// The parts of the locals that some code changes.
#[derive(Debug, Default)]
pub(super) struct Changes {
    names: BTreeMap<String, Changed>,
    /// These are the changes of a called method, and the calls in it are not looked at.
    is_in_method: bool,
}

impl Changes {
    pub(super) fn of_loop(parts: &Parts, scope: &Scope) -> Self {
        let mut changes = Self::default();
        for expr in parts.invariants.iter().copied().chain(parts.cond) {
            changes.expr(expr, scope);
        }
        changes.block(parts.body, scope);
        changes
    }

    /// Whether the method `callee` changes only fields of `self`. The program checks the
    /// invariant after each such change.
    pub(super) fn only_fields(callee: &ir::Function, scope: &Scope) -> bool {
        let Some(receiver) = callee.params.first() else {
            return false;
        };
        let mut changes = Self {
            is_in_method: true,
            ..Self::default()
        };
        changes.block(&callee.body, scope);
        let changed = changes.names.get(&receiver.name);
        let has_body = !callee.is_extern && !callee.is_intrinsic && !callee.is_async;
        has_body && changed.is_none_or(|it| !it.is_whole)
    }

    fn block(&mut self, block: &ir::Block, scope: &Scope) {
        for stmt in &block.stmts {
            if let ir::Stmt::Assign {
                target, path, expr, ..
            } = stmt
            {
                let is_new = matches!(expr.kind, ir::ExprKind::StructInit { .. });
                self.add(target, path, !is_new);
            }
        }
        each_expr_of_block(block, &mut |expr| self.expr(expr, scope));
    }

    fn expr(&mut self, expr: &ir::Expr, scope: &Scope) {
        match receiver(expr) {
            Some((name, path, symbol)) => {
                let called = symbol.and_then(|symbol| scope.function(symbol));
                if called.is_none_or(changes_receiver) {
                    // A method that calls another one counts as foreign, so this ends.
                    let is_foreign =
                        self.is_in_method || !called.is_some_and(|it| Self::only_fields(it, scope));
                    self.add(name, &path, is_foreign);
                }
            }
            None => {
                let mut names = BTreeSet::new();
                change_of_expr(expr, scope, &mut names);
                names.iter().for_each(|name| self.add(name, &[], true));
            }
        }
        for_each_child(expr, &mut |child| match child {
            Child::Expr(expr) => self.expr(expr, scope),
            Child::Block(block) => self.block(block, scope),
        });
    }

    /// The part of `name` at `path` changes.
    fn add(&mut self, name: &str, path: &[ir::PlaceProjection], is_foreign: bool) {
        let mut changed = self.names.entry(name.to_string()).or_default();
        for step in path {
            match step {
                ir::PlaceProjection::Field { name, .. } => {
                    changed = changed.fields.entry(name.clone()).or_default();
                }
                ir::PlaceProjection::Index { .. } => {
                    changed.has_elements = true;
                    return;
                }
            }
        }
        changed.is_whole = true;
        changed.is_foreign |= is_foreign;
    }
}

type Receiver<'e> = (&'e str, Vec<ir::PlaceProjection>, Option<ir::SymbolId>);

/// The place before the `.` of a method call, and the method.
fn receiver(expr: &ir::Expr) -> Option<Receiver<'_>> {
    let ir::ExprKind::Call { callee, symbol, .. } = &expr.kind else {
        return None;
    };
    let ir::ExprKind::FieldAccess { base, .. } = &callee.kind else {
        return None;
    };
    let (name, path) = place(base)?;
    Some((name, path, *symbol))
}

/// A number that a way knows: a local, one of its fields, or a length.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Term {
    /// The number of the local.
    pub(super) index: usize,
    /// The names of the parts on the way to the number.
    pub(super) path: Vec<String>,
}

/// `plus - minus + rest >= 0`.
#[derive(Debug)]
pub(super) struct Limit {
    pub(super) plus: Option<Term>,
    pub(super) minus: Option<Term>,
    pub(super) rest: Sum,
}

/// A number of a loop, with its value before the loop and when a round starts.
struct Changing {
    term: Term,
    before: Sum,
    value: Sum,
}

impl<'p> Walk<'p, '_> {
    /// `value` after a change of the parts `changed`, which now can be any.
    pub(super) fn renewed(
        &mut self,
        way: &mut Way,
        value: &Known,
        changes: &Changes,
        name: &str,
    ) -> Known {
        match changes.names.get(name) {
            Some(changed) => self.renewed_part(way, value, changed),
            None => self.any_like(way, value),
        }
    }

    fn renewed_part(&mut self, way: &mut Way, value: &Known, changed: &Changed) -> Known {
        let is_guarded = self.is_guarded(value) && !changed.is_foreign;
        if changed.is_whole || !matches!(value, Known::Data(_)) {
            let made = self.any_like(way, value);
            if is_guarded {
                self.keep_invariant(way, &made);
            }
            return made;
        }
        let mut value = value.clone();
        if changed.has_elements {
            value = self.with_other_elements(way, &value);
        }
        for (name, changed) in &changed.fields {
            let part = self.part(way, &value, name);
            let part = self.renewed_part(way, &part, changed);
            if let Known::Data(atom) = value {
                value = self.with_field(atom, name, part);
            }
        }
        if is_guarded {
            self.keep_invariant(way, &value);
        }
        value
    }

    /// The value of `term`.
    pub(super) fn value_of(&mut self, way: &mut Way, term: &Term) -> Option<Sum> {
        let mut value = way.locals.get(term.index)?.value.clone();
        for name in &term.path {
            value = self.part(way, &value, name);
        }
        match value {
            Known::Int(sum, _) => Some(sum),
            _ => None,
        }
    }

    /// What `limit` says on this way.
    fn fact_of(&mut self, way: &mut Way, limit: &Limit) -> Option<Sum> {
        let mut fact = limit.rest.clone();
        for (term, factor) in [(&limit.plus, 1), (&limit.minus, -1)] {
            if let Some(term) = term {
                fact = fact.plus(factor, &self.value_of(way, term)?)?;
            }
        }
        Some(fact)
    }

    pub(super) fn add_limit(&mut self, way: &mut Way, limit: &Limit) {
        if let Some(fact) = self.fact_of(way, limit) {
            way.facts.add(fact);
        }
    }

    pub(super) fn holds(&mut self, way: &mut Way, limit: &Limit) -> bool {
        let fact = self.fact_of(way, limit);
        fact.is_some_and(|fact| self.proves(way, &fact))
    }

    /// Adds the numbers in `value`, a part of the local `term.index`.
    fn add_terms(&mut self, way: &mut Way, value: &Known, term: Term, found: &mut Vec<Term>) {
        let is_full = |found: &Vec<Term>| {
            let of_local = found.iter().filter(|it| it.index == term.index);
            of_local.count() >= MAX_TERMS_OF_LOCAL
        };
        let atom = match value {
            Known::Int(..) if !is_full(found) => {
                found.push(term);
                return;
            }
            Known::Data(atom) => *atom,
            _ => return,
        };
        if term.path.len() == MAX_DEPTH || is_full(found) {
            return;
        }
        let names = match self.has_length(atom) {
            true => vec![LEN.to_string()],
            false => {
                let ty = self.atoms[atom as usize].clone().unwrap_or_default();
                self.scope.fields_with_numbers(&ty)
            }
        };
        for name in names {
            let part = self.part(way, value, &name);
            let mut term = term.clone();
            term.path.push(name);
            self.add_terms(way, &part, term, found);
        }
    }

    /// Guesses for a loop with the way `before` into it and the way `start` into a round.
    pub(super) fn guesses(
        &mut self,
        before: &mut Way,
        start: &mut Way,
        parts: &Parts<'p>,
    ) -> Vec<Limit> {
        let mut names = BTreeSet::new();
        for expr in parts.invariants.iter().copied().chain(parts.cond) {
            super::names_in(expr, &mut names);
        }
        each_expr_of_block(parts.body, &mut |expr| super::names_in(expr, &mut names));
        let mut terms = Vec::new();
        for index in 0..start.locals.len() {
            let local = &start.locals[index];
            let is_used = local.name.as_ref().is_some_and(|it| names.contains(&**it));
            let is_changed = before.locals[index].value != local.value;
            if is_used || is_changed {
                let value = local.value.clone();
                let path = Vec::new();
                self.add_terms(start, &value, Term { index, path }, &mut terms);
            }
        }
        let (mut changing, mut fixed) = (Vec::new(), Vec::new());
        for term in terms {
            let values = self
                .value_of(before, &term)
                .zip(self.value_of(start, &term));
            match values {
                Some((before, value)) if before == value => fixed.push((term, value)),
                Some((before, value)) => changing.push(Changing {
                    term,
                    before,
                    value,
                }),
                None => {}
            }
        }
        let values = changing.iter().map(|it| &it.before);
        let values = values.chain(fixed.iter().map(|(_, value)| value));
        let atoms = values.flat_map(Sum::atoms).collect::<Vec<_>>();
        let split = self.ways_after_waiting(before, &atoms).unwrap_or_default();
        let mut guesses = Guesses {
            before,
            split: &split,
            effort: &self.effort,
            limits: Vec::new(),
            pairs: 0,
        };
        for it in &changing {
            guesses.about_start(it);
        }
        for (index, it) in changing.iter().enumerate() {
            for other in &changing[index + 1..] {
                guesses.about_both(it, other);
            }
            for (_, value) in &fixed {
                guesses.about_fixed(it, value);
            }
        }
        let mut limits = guesses.limits;
        let compared = self.compared_in(start, parts, &changing);
        let mut guesses = Guesses {
            before,
            split: &split,
            effort: &self.effort,
            limits: Vec::new(),
            pairs: 0,
        };
        for (index, is_above, bound) in compared {
            guesses.about_bound(&changing[index], is_above, &bound);
        }
        limits.splice(0..0, guesses.limits);
        limits.truncate(MAX_LIMITS);
        limits
    }

    /// The numbers with which the loop compares its changing ones: the place in `changing`,
    /// whether the number is below the other one, and the other one.
    fn compared_in(
        &mut self,
        start: &Way,
        parts: &Parts<'p>,
        changing: &[Changing],
    ) -> Vec<(usize, bool, Sum)> {
        let mut found = Vec::new();
        if let Some(cond) = parts.cond {
            comparisons(cond, &mut |expr| found.push(expr));
        }
        let mut in_body = Vec::new();
        each_expr_of_block(parts.body, &mut |expr| {
            comparisons(expr, &mut |expr| in_body.push(expr));
        });
        // The names of the body do not have their values yet. A number is always the same.
        in_body.retain(|(_, lhs, rhs)| {
            let is_number = |expr| {
                whole_number(expr)
                    .or_else(|| self.scope.constant(expr))
                    .is_some()
            };
            let is_place = |expr| place(expr).is_some_and(|(name, _)| start.find(name).is_some());
            is_number(lhs) && is_place(rhs) || is_place(lhs) && is_number(rhs)
        });
        found.extend(in_body);
        let mut bounds = Vec::new();
        self.silent += 1;
        for (op, lhs, rhs) in found {
            let mut values = self.pairs(start.clone(), lhs, rhs).collect::<Vec<_>>();
            let Some((_, [Known::Int(lhs, _), Known::Int(rhs, _)])) = values.pop() else {
                continue;
            };
            if !values.is_empty() {
                continue;
            }
            for (index, it) in changing.iter().enumerate() {
                // `value + rest` is on one side, and the other side does not change.
                for (own, other, is_left) in [(&lhs, &rhs, true), (&rhs, &lhs, false)] {
                    let Some(rest) = own.plus(-1, &it.value) else {
                        continue;
                    };
                    let is_changing = |atom| {
                        changing
                            .iter()
                            .any(|it| it.value.atoms().any(|own| own == atom))
                    };
                    if rest.atoms().chain(other.atoms()).any(is_changing) {
                        continue;
                    }
                    let Some(bound) = other.plus(-1, &rest) else {
                        continue;
                    };
                    // The last round goes one step further than its condition says.
                    let is_strict = matches!(op, BinOp::Lt | BinOp::Gt);
                    let is_below = matches!(op, BinOp::Lt | BinOp::Le) == is_left;
                    let is_ordered = !matches!(op, BinOp::Eq | BinOp::Ne);
                    for is_above in [true, false] {
                        let further = i128::from(is_ordered && !is_strict && is_above == is_below);
                        let step = if is_above { further } else { -further };
                        let bound = bound.plus(1, &Sum::number(step));
                        bounds.extend(bound.map(|bound| (index, is_above, bound)));
                    }
                }
            }
        }
        self.silent -= 1;
        bounds
    }
}

type Comparison<'p> = (BinOp, &'p ir::Expr, &'p ir::Expr);

/// Calls `found` for each comparison in `expr`.
fn comparisons<'p>(expr: &'p ir::Expr, found: &mut dyn FnMut(Comparison<'p>)) {
    if let ir::ExprKind::Binary { op, lhs, rhs } = &expr.kind {
        if op.is_comparison() {
            found((*op, lhs, rhs));
        }
    }
    each_expr(expr, &mut |expr| comparisons(expr, found));
}

/// The guesses that are true when the loop starts.
struct Guesses<'g> {
    before: &'g Way,
    /// `before` with the waiting clauses: the ways that are possible then, if the walk knows.
    split: &'g [Way],
    effort: &'g Effort,
    limits: Vec<Limit>,
    pairs: usize,
}

impl Guesses<'_> {
    fn is_true(&self, fact: Option<&Sum>) -> bool {
        let is_true = |fact, way: &Way| way.facts.prove(fact, self.effort);
        fact.is_some_and(|fact| {
            is_true(fact, self.before)
                || !self.split.is_empty() && self.split.iter().all(|way| is_true(fact, way))
        })
    }

    fn add(&mut self, plus: Option<&Term>, minus: Option<&Term>, rest: Option<Sum>) {
        if let Some(rest) = rest {
            let (plus, minus) = (plus.cloned(), minus.cloned());
            self.limits.push(Limit { plus, minus, rest });
        }
    }

    /// The number is never below its first value, or never above it, or never negative.
    fn about_start(&mut self, it: &Changing) {
        self.add(Some(&it.term), None, it.before.times(-1));
        self.add(None, Some(&it.term), Some(it.before.clone()));
        if it.before.as_number() != Some(0) && self.is_true(Some(&it.before)) {
            self.add(Some(&it.term), None, Some(Sum::number(0)));
        }
    }

    /// The number is never above `bound`, or never below it.
    fn about_bound(&mut self, it: &Changing, is_above: bool, bound: &Sum) {
        let sign = if is_above { 1 } else { -1 };
        let fact = bound.plus(-1, &it.before);
        if self.is_true(fact.and_then(|fact| fact.times(sign)).as_ref()) {
            match is_above {
                true => self.add(None, Some(&it.term), Some(bound.clone())),
                false => self.add(Some(&it.term), None, bound.times(-1)),
            }
        }
    }

    /// The number stays on its side of `value`, which does not change.
    fn about_fixed(&mut self, it: &Changing, value: &Sum) {
        self.pairs += 1;
        if self.pairs <= MAX_PAIRS && value.as_number().is_none() {
            for is_above in [true, false] {
                self.about_bound(it, is_above, value);
                // `best = i` keeps `best` below the length, and not only at most there.
                let next = Sum::number(if is_above { -1 } else { 1 });
                if let Some(next) = value.plus(1, &next) {
                    self.about_bound(it, is_above, &next);
                }
            }
        }
    }

    /// Both numbers change by the same, or stay on their sides of each other.
    fn about_both(&mut self, it: &Changing, other: &Changing) {
        self.pairs += 1;
        if self.pairs > MAX_PAIRS {
            return;
        }
        let distance = other.before.plus(-1, &it.before);
        let Some((distance, negated)) = distance.and_then(|it| Some((it.clone(), it.times(-1)?)))
        else {
            return;
        };
        let (own, others) = (Some(&it.term), Some(&other.term));
        self.add(own, others, Some(distance.clone()));
        self.add(others, own, Some(negated.clone()));
        if distance.as_number() == Some(0) {
            return;
        }
        if self.is_true(Some(&distance)) {
            self.add(others, own, Some(Sum::number(0)));
        }
        if self.is_true(Some(&negated)) {
            self.add(own, others, Some(Sum::number(0)));
        }
    }
}

impl Scope<'_> {
    /// The fields of the struct `ty` that are integers, or that can have some.
    fn fields_with_numbers(&self, ty: &str) -> Vec<String> {
        let (name, args) = super::types::split(ty);
        if name == super::types::TUPLE {
            return (0..args.len()).map(|index| index.to_string()).collect();
        }
        let fields = self.fields_of(name).into_iter().flatten();
        fields.map(|field| field.name.clone()).collect()
    }
}

/// A number with another value on each way.
struct Meeting {
    /// The new value, and the value on each way.
    value: Sum,
    before: Vec<Sum>,
}

impl<'p> Walk<'p, '_> {
    /// One way that knows what `ways` have in common.
    pub(super) fn met(&mut self, mut ways: Vec<Way>) -> Option<Way> {
        let mut all = ways.first()?.clone();
        for way in &ways[1..] {
            all.facts = all.facts.common(&way.facts, &self.effort);
        }
        let mut meetings = Vec::new();
        let mut lengths = Vec::new();
        for index in 0..all.locals.len() {
            let values = ways.iter().map(|way| way.locals[index].value.clone());
            let values = values.collect::<Vec<_>>();
            if values.iter().all(|it| *it == values[0]) {
                self.add_length(&mut all, &values[0], &mut lengths);
                continue;
            }
            all.locals[index].value =
                self.met_value(&mut all, &mut ways, &values, &mut meetings, 0);
        }
        self.compare_met(&mut all, &ways, &meetings, &lengths);
        Some(all)
    }

    fn add_length(&mut self, way: &mut Way, value: &Known, lengths: &mut Vec<Sum>) {
        let has_length = matches!(value, Known::Data(atom) if self.has_length(*atom));
        if has_length && lengths.len() < MAX_LENGTHS {
            if let Known::Int(length, _) = self.part(way, value, LEN) {
                lengths.push(length);
            }
        }
    }

    /// The value that is one of `values`, one for each of `ways`.
    fn met_value(
        &mut self,
        all: &mut Way,
        ways: &mut [Way],
        values: &[Known],
        meetings: &mut Vec<Meeting>,
        depth: usize,
    ) -> Known {
        let first = &values[0];
        if !values.iter().all(|it| self.is_same_kind(first, it)) {
            return Known::Nothing;
        }
        let atom = match first {
            Known::Int(_, kind) => return self.met_number(all, ways, values, *kind, meetings),
            Known::Data(atom) => *atom,
            _ => return self.any_like(all, first),
        };
        let made = self.any_like(all, first);
        let Known::Data(new) = made else {
            return made;
        };
        let names = match self.has_length(atom) {
            true => vec![LEN.to_string()],
            false if depth < MAX_DEPTH => {
                let ty = self.atoms[atom as usize].clone().unwrap_or_default();
                self.scope.fields_with_numbers(&ty)
            }
            false => Vec::new(),
        };
        for name in names {
            let parts = ways.iter_mut().zip(values);
            let parts = parts.map(|(way, value)| self.part(way, value, &name));
            let parts = parts.collect::<Vec<_>>();
            let part = match parts.iter().all(|it| *it == parts[0]) {
                true => parts[0].clone(),
                false => self.met_value(all, ways, &parts, meetings, depth + 1),
            };
            self.parts.insert(new, name, part);
        }
        if values.iter().all(|value| self.is_guarded(value)) {
            self.keep_invariant(all, &made);
        }
        made
    }

    /// Whether both can be one value of the same type. Two integers can have other types.
    fn is_same_kind(&self, a: &Known, b: &Known) -> bool {
        matches!((a, b), (Known::Int(..), Known::Int(..))) || self.is_alike(a, b)
    }

    fn met_number(
        &mut self,
        all: &mut Way,
        ways: &[Way],
        values: &[Known],
        kind: Option<IntKind>,
        meetings: &mut Vec<Meeting>,
    ) -> Known {
        let kind = kind.filter(|_| values.iter().all(|it| it.kind() == kind));
        if let Some(distance) = self.distance(&values[0], values[1..].iter()) {
            return self.near(all, &values[0], distance, kind);
        }
        let number = self.any_int(all, kind);
        let sums = values.iter().filter_map(|value| match value {
            Known::Int(sum, _) => Some(sum.clone()),
            _ => None,
        });
        let before = sums.collect::<Vec<_>>();
        if let Known::Int(value, _) = &number {
            let mut limits = ways.iter().zip(&before);
            let limits = limits.try_fold((Some(i128::MAX), Some(i128::MIN)), |all, (way, sum)| {
                let (low, high) = way.facts.limits_of(sum, &self.effort);
                let low = all.0.zip(low).map(|(a, b)| a.min(b));
                let high = all.1.zip(high).map(|(a, b)| a.max(b));
                // Without a limit on both sides, the other ways cannot say more.
                (low.is_some() || high.is_some()).then_some((low, high))
            });
            let (low, high) = limits.unwrap_or_default();
            all.facts.add_all([
                low.and_then(|low| value.plus(-1, &Sum::number(low))),
                high.and_then(|high| Sum::number(high).plus(-1, value)),
            ]);
            let value = value.clone();
            meetings.push(Meeting { value, before });
        }
        number
    }

    /// Keeps how the numbers of `meetings` compare with each other and with `lengths`.
    fn compare_met(&mut self, all: &mut Way, ways: &[Way], meetings: &[Meeting], lengths: &[Sum]) {
        let holds = |a: &dyn Fn(usize) -> Sum, b: &dyn Fn(usize) -> Sum| {
            ways.iter().enumerate().all(|(index, way)| {
                let fact = a(index).plus(-1, &b(index));
                fact.is_some_and(|fact| way.facts.prove(&fact, &self.effort))
            })
        };
        // An example of each number on each way. Most pairs are in no order in the examples.
        let examples = |sum: &dyn Fn(usize) -> Sum| {
            let numbers = ways.iter().enumerate();
            numbers
                .map(|(index, way)| way.facts.example_of(&sum(index)))
                .collect::<Vec<_>>()
        };
        let can_hold = |a: &[Option<i128>], b: &[Option<i128>]| {
            let mut pairs = a.iter().zip(b);
            !pairs.any(|(a, b)| a.zip(*b).is_some_and(|(a, b)| a < b))
        };
        let meetings = &meetings[..meetings.len().min(MAX_MEETINGS)];
        let of_meetings = meetings
            .iter()
            .map(|it| examples(&|way| it.before[way].clone()));
        let of_meetings = of_meetings.collect::<Vec<_>>();
        let mut facts = Vec::new();
        for (index, it) in meetings.iter().enumerate() {
            let own = |way: usize| it.before[way].clone();
            for length in lengths {
                let last = length.plus(1, &Sum::number(-1));
                let bounds = [last.as_ref(), Some(length)].into_iter().flatten();
                let mut bounds = bounds.filter(|bound| holds(&|_| (*bound).clone(), &own));
                if let Some(bound) = bounds.next() {
                    facts.push(bound.plus(-1, &it.value));
                }
            }
            for (second, other) in meetings.iter().enumerate().skip(index + 1) {
                let others = |way: usize| other.before[way].clone();
                let (a, b) = (&of_meetings[index], &of_meetings[second]);
                if can_hold(b, a) && holds(&others, &own) {
                    facts.push(other.value.plus(-1, &it.value));
                }
                if can_hold(a, b) && holds(&own, &others) {
                    facts.push(it.value.plus(-1, &other.value));
                }
            }
        }
        all.facts.add_all(facts);
    }
}
