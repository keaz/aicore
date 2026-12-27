//! The conditions of types on the ways through a function.
//!
//! A constructor compares the value with the condition, so the program goes on only when it
//! is true. After that no code can change the value inside, and each read of it gives a
//! number that the condition allows. The condition itself reads the plain value: nothing
//! here is true before the check.

use std::collections::BTreeMap;
use std::rc::Rc;

use super::types::UNKNOWN;
use super::{each_expr, each_expr_of_block, Known, Local, Question};
use super::{Scope, Sum, Values, Walk, Way, MAX_INLINED};
use crate::ast::IntPatternValue as ExactInt;
use crate::condition_ranges::{hull, Allowed};
use crate::ir;

/// The field with the value inside of a type with one value.
const VALUE: &str = "0";
/// More numbers than this between the ranges of a condition add no facts.
const MAX_GAPS: usize = 4;

/// The newtypes and refinement types, and the values that their conditions allow.
pub(super) fn one_value_types(program: &ir::Program) -> BTreeMap<&str, Option<Allowed>> {
    let mut allowed = Allowed::of_types(program);
    let types = program.items.iter().filter_map(|item| match item {
        ir::Item::Struct(def) if def.shape.is_one_value() => {
            Some((def.name.as_str(), allowed.remove(&def.symbol)))
        }
        _ => None,
    });
    types.collect()
}

/// Numbers that are at least 0, and numbers that are not 0, when `sum` has a value in
/// `allowed`.
fn facts_of(allowed: &Allowed, sum: &Sum) -> (Vec<Sum>, Vec<Sum>) {
    let (Some(kind), Some((low, high))) = (allowed.integer(), hull(&allowed.ranges)) else {
        return (Vec::new(), Vec::new());
    };
    let number = |value: ExactInt| value.to_i128().map(Sum::number);
    let (min, max) = kind.limits();
    let above = number(low).filter(|_| low > min);
    let above = above.and_then(|low| sum.plus(-1, &low));
    let below = number(high).filter(|_| high < max);
    let below = below.and_then(|high| high.plus(-1, sum));

    let mut gaps = Vec::new();
    for ends in allowed.ranges.windows(2) {
        let (before, after) = (ends[0].1.to_i128(), ends[1].0.to_i128());
        let Some((before, after)) = before.zip(after) else {
            continue;
        };
        let is_single = before.checked_add(2) == Some(after);
        gaps.extend(is_single.then(|| before + 1));
        // A divisor is not 0, and `MIN / -1` has no result.
        let is_inside = |value: &i128| !is_single && before < *value && *value < after;
        gaps.extend([0, -1].into_iter().filter(is_inside));
    }
    gaps.truncate(MAX_GAPS);
    let gaps = gaps.into_iter();
    let not_zero = gaps.filter_map(|gap| sum.plus(-1, &Sum::number(gap)));
    (above.into_iter().chain(below).collect(), not_zero.collect())
}

impl<'p> Walk<'p, '_> {
    /// Adds what `allowed` says about `value`.
    fn allow(&mut self, way: &mut Way, value: &Known, allowed: &Allowed) {
        let Known::Int(sum, _) = value else {
            return;
        };
        let (at_least_zero, not_zero) = facts_of(allowed, sum);
        at_least_zero
            .into_iter()
            .for_each(|fact| way.facts.add(fact));
        not_zero
            .into_iter()
            .for_each(|fact| way.facts.add_not_zero(fact));
    }

    /// The number inside of `value`, which `expr` gives. Its type allows only `allowed`.
    pub(super) fn value_inside(
        &mut self,
        way: &mut Way,
        expr: &ir::Expr,
        value: Known,
        allowed: &Allowed,
    ) -> Known {
        let value = match (value, &expr.kind) {
            // Two reads of a name give the same number until the program changes it.
            (Known::Nothing, ir::ExprKind::Var(name)) if !self.volatile.contains(name) => {
                let named = Known::Data(self.atom(Some(UNKNOWN)));
                if let Some(index) = way.find(name) {
                    way.locals[index].value = named.clone();
                }
                named
            }
            (value, _) => value,
        };
        let mut part = self.part(way, &value, VALUE);
        if part == Known::Nothing && allowed.is_integer() {
            part = self.any_int(way, allowed.integer());
            if let Known::Data(atom) = value {
                self.parts.insert(atom, VALUE, part.clone());
            }
        }
        self.allow(way, &part, allowed);
        part
    }

    /// The part of `value` for `field` in a pattern of the type `name`. `is_only` says that
    /// no other pattern of an `|` can be the one that fits, so a part that nobody knows is
    /// a number that the condition allows.
    pub(super) fn part_of_pattern(
        &mut self,
        way: &mut Way,
        name: &str,
        field: &ir::StructPatternField,
        value: &Known,
        is_only: bool,
    ) -> Known {
        let mut part = self.part(way, value, &field.name);
        if let Some(Some(allowed)) = self.scope.one_value.get(name) {
            if part == Known::Nothing && is_only && allowed.is_integer() {
                part = self.any_int(way, allowed.integer());
            }
            self.allow(way, &part, allowed);
        }
        part
    }

    /// The ways on which `made`, a new value of `def` from the expression `node`, fulfills
    /// the invariant. The program checks it there.
    pub(super) fn checked(
        &mut self,
        way: Way,
        node: ir::NodeId,
        def: &'p ir::StructDef,
        made: Known,
    ) -> Values<Known> {
        self.fulfills(way, Question::Made(node), def, made, true)
    }

    /// The same for each value. `is_new` says that the fields without a value have their
    /// defaults.
    pub(super) fn fulfills(
        &mut self,
        mut way: Way,
        question: Question,
        def: &'p ir::StructDef,
        made: Known,
        is_new: bool,
    ) -> Values<Known> {
        let Some(invariant) = &def.invariant else {
            return vec![(way, made)];
        };
        // The clause of another function is no question here, and a clause has its own.
        let is_asked = self.silent == 0 && !self.is_strict;
        if is_asked {
            // No way gets here, or one of those below has an answer.
            self.answers.0.entry(question).or_default();
        }
        if way.facts.has_conflict(&self.effort) {
            return vec![(way, made)];
        }
        // A condition can call a function that makes a value of the same type.
        if self.inlined >= MAX_INLINED || self.is_brief() {
            self.trap(&way);
            if is_asked {
                self.note_answer(question, false, false);
            }
            return vec![(way, made)];
        }
        if is_new {
            self.add_defaults(def, &made);
        }
        let locals = def.fields.iter().map(|field| Local {
            name: Some(Rc::from(field.name.as_str())),
            value: self.part(&mut way, &made, &field.name),
            can_change: false,
        });
        let locals = locals.collect();
        let entry = Way {
            locals,
            facts: way.facts.clone(),
        };
        let before = (is_asked && self.talk.is_some()).then(|| entry.clone());
        self.silent += 1;
        self.inlined += 1;
        let loops = std::mem::take(&mut self.loops);
        // The type parameters of the struct are not those of the function.
        let arguments = std::mem::take(&mut self.arguments);
        let ((yes, no), can_panic) = self.clause(|walk| walk.branches(entry, invariant));
        self.arguments = arguments;
        self.loops = loops;
        self.silent -= 1;
        self.inlined -= 1;

        let is_possible =
            |ways: &[Way]| ways.iter().any(|way| !way.facts.has_conflict(&self.effort));
        let can_fail = can_panic || is_possible(&no);
        // Without more work, a way that is not possible looks like one that is.
        let always_fails = !is_possible(&yes) && !self.effort.is_used_up();
        if can_fail {
            self.trap(&way);
        }
        if is_asked {
            self.note_answer(question, !can_fail, always_fails);
        }
        if let Some(entry) = before.filter(|_| can_fail) {
            self.explain_clause(&entry, question, invariant, Some(def), can_panic);
        }
        let ends = yes.into_iter().map(|end| {
            let way = Way {
                locals: way.locals.clone(),
                facts: end.facts,
            };
            (way, made.clone())
        });
        let ends = ends.collect();
        if let (Known::Data(made), Some(_)) = (made, &self.talk) {
            self.guarded.insert(made);
        }
        self.joined(ends)
    }

    pub(super) fn is_guarded(&self, value: &Known) -> bool {
        matches!(value, Known::Data(atom) if self.guarded.contains(atom))
    }

    /// Knows that the program checked the invariant of the struct `value`.
    pub(super) fn keep_invariant(&mut self, way: &mut Way, value: &Known) {
        let Known::Data(atom) = value else {
            return;
        };
        let ty = self.atoms[*atom as usize].clone().unwrap_or_default();
        let def = self.scope.with_invariant.get(super::types::split(&ty).0);
        let Some(def) = def.copied().filter(|_| self.talk.is_some()) else {
            return;
        };
        self.guarded.insert(*atom);
        let Some(invariant) = &def.invariant else {
            return;
        };
        if self.inlined >= MAX_INLINED || self.is_brief() {
            return;
        }
        let locals = def.fields.iter().map(|field| Local {
            name: Some(Rc::from(field.name.as_str())),
            value: self.part(way, value, &field.name),
            can_change: false,
        });
        let locals = locals.collect();
        let facts = way.facts.clone();
        self.silent += 1;
        self.inlined += 1;
        let loops = std::mem::take(&mut self.loops);
        let arguments = std::mem::take(&mut self.arguments);
        let can_panic = self.can_panic;
        let ways = self.when(vec![Way { locals, facts }], invariant, true);
        self.can_panic = can_panic;
        self.arguments = arguments;
        self.loops = loops;
        self.silent -= 1;
        self.inlined -= 1;
        let facts = ways.into_iter().map(|way| way.facts);
        if let Some(facts) = facts.reduce(|all, facts| all.common(&facts, &self.effort)) {
            way.facts = facts;
        }
    }

    /// The integers of the fields that the literal leaves out.
    fn add_defaults(&mut self, def: &'p ir::StructDef, made: &Known) {
        let Known::Data(made) = made else {
            return;
        };
        for field in &def.fields {
            let default = field.default_value.as_ref();
            let is_known = self.parts.get(*made, &field.name).is_some();
            let Some(default) = default.filter(|_| !is_known) else {
                continue;
            };
            self.silent += 1;
            let arguments = std::mem::take(&mut self.arguments);
            let mut values = self.expr(Way::default(), default);
            self.arguments = arguments;
            self.silent -= 1;
            let value = values.pop().filter(|_| values.is_empty());
            if let Some((_, value @ Known::Int(..))) = value {
                self.parts.insert(*made, field.name.clone(), value);
            }
        }
    }

    /// Notes the answer on one way.
    fn note_answer(&mut self, question: Question, is_true: bool, is_false: bool) {
        let ways = self.answers.0.entry(question).or_default();
        match (is_true, is_false) {
            (true, _) => ways.yes = true,
            (false, true) => ways.no = true,
            (false, false) => ways.unknown = true,
        }
    }
}

impl Scope<'_> {
    /// Whether the program has a struct with an invariant or a type with a condition.
    pub(crate) fn has_conditions(&self) -> bool {
        !self.with_invariant.is_empty()
    }

    /// The expressions of `func` that make a value of such a type.
    pub(crate) fn values_with_conditions(&self, func: &ir::Function) -> Vec<ir::NodeId> {
        let clauses = func.requires.iter().chain(&func.ensures);
        let mut found = Vec::new();
        clauses.for_each(|clause| self.find_made(clause, &mut found));
        each_expr_of_block(&func.body, &mut |expr| self.find_made(expr, &mut found));
        found
    }

    fn find_made(&self, expr: &ir::Expr, found: &mut Vec<ir::NodeId>) {
        if let ir::ExprKind::StructInit { name, .. } = &expr.kind {
            if self.with_invariant.contains_key(name.as_str()) {
                found.push(expr.node);
            }
        }
        each_expr(expr, &mut |expr| self.find_made(expr, found));
    }
}
