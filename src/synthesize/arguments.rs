//! Arguments for the `requires` clause of a spec: ones that it accepts, ones at the edge of
//! a comparison, and ones that break one part of it.
//!
//! The search starts with known arguments and changes one number, text, character or `Bool`
//! at a time. The new values come from the clause: the values of the other places, the two
//! sides of each comparison and the way between them, each with its neighbors.

use std::collections::{BTreeMap, BTreeSet};

use super::clauses::{self, conjuncts, Facts, Known};
use super::{
    access_path, boundary_cases, build_param_bindings, operator_name, visit_expr, Binding,
    Dependencies, OverrideMap, ParsedSpec, TypeIndex,
};
use crate::ast::{self, BinOp, Expr, ExprKind, IntPatternValue as ExactInt};

/// The most lists of arguments that one search looks at.
const MAX_TRIED: usize = 2_000;

/// The arguments of the tests for a `requires` clause.
#[derive(Clone)]
pub(super) struct Cases {
    /// Arguments that fulfill the clause.
    pub(super) accepted: Vec<Binding>,
    /// Others at the edge of a comparison, with its name.
    pub(super) edges: Vec<(String, Vec<Binding>)>,
    pub(super) refused: Vec<Refused>,
}

impl Cases {
    /// The cases with those of `other` for the parts that nothing here breaks.
    pub(super) fn completed(mut self, other: Cases) -> Cases {
        for refused in other.refused {
            match self.refused.iter_mut().find(|it| it.part == refused.part) {
                None => self.refused.push(refused),
                Some(known) if !known.is_call => *known = refused,
                Some(_) => {}
            }
        }
        self.refused.sort_by_key(|it| it.part);
        self
    }
}

/// Arguments that break the part of the clause with the number `part`.
#[derive(Clone)]
pub(super) struct Refused {
    pub(super) part: usize,
    pub(super) label: String,
    pub(super) bindings: Vec<Binding>,
    /// Whether the types accept the arguments, so that the call happens.
    pub(super) is_call: bool,
}

/// The names of the parts of the `requires` clause, for the names of the tests.
pub(super) fn labels(spec: &ParsedSpec, type_index: &TypeIndex) -> Vec<String> {
    let parts = spec.function.requires.as_ref().map(conjuncts);
    let mut labels: Vec<String> = Vec::new();
    for (index, part) in parts.unwrap_or_default().into_iter().enumerate() {
        let of_paths = match &part.kind {
            ExprKind::Binary { op, lhs, rhs } if op.is_comparison() => {
                match (access_path(lhs), access_path(rhs)) {
                    (Some(lhs), Some(rhs)) => {
                        let (lhs, rhs) = (lhs.join("_"), rhs.join("_"));
                        Some(format!("{lhs}_{}_{rhs}", operator_name(*op)))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let of_bound = || boundary_cases(&spec.function, part, type_index).pop();
        let label = of_paths.or_else(|| of_bound().map(|it| it.label));
        let label = label.filter(|it| !labels.contains(it));
        labels.push(label.unwrap_or_else(|| format!("part_{}", index + 1)));
    }
    labels
}

/// What a reader should know about the parts of the `requires` clause that `cases` do not
/// test.
pub(super) fn notes(spec: &ParsedSpec, cases: &Cases) -> Vec<String> {
    let parts = spec.function.requires.as_ref().map(conjuncts);
    let mut notes = Vec::new();
    for (index, part) in parts.unwrap_or_default().into_iter().enumerate() {
        let source = &spec.source_map.synthetic_source;
        let text = source.get(part.span.start..part.span.end);
        let text = text.unwrap_or_default().trim();
        notes.extend(match cases.refused.iter().find(|it| it.part == index) {
            None => Some(format!(
                "no test breaks `{text}` of the `requires` clause: found no arguments that do"
            )),
            Some(refused) if !refused.is_call => Some(format!(
                "no call breaks `{text}` of the `requires` clause: the type of an argument \
                 refuses the values that do, and the test shows only this"
            )),
            Some(_) => None,
        });
    }
    notes
}

/// Changed parts of the arguments.
type Changes = BTreeMap<Vec<String>, Known>;

pub(super) struct Search<'s> {
    function: &'s ast::Function,
    type_index: &'s TypeIndex,
    dependencies: &'s Dependencies,
    /// The parts of the clause that the search can evaluate.
    parts: Vec<(usize, &'s Expr)>,
    comparisons: Vec<(BinOp, Expr, Expr)>,
    /// The numbers, texts, characters and `Bool`s that the clause names.
    places: Vec<Vec<String>>,
}

impl<'s> Search<'s> {
    /// `first` has a value for each parameter.
    pub(super) fn new(
        function: &'s ast::Function,
        type_index: &'s TypeIndex,
        dependencies: &'s Dependencies,
        first: &Facts,
    ) -> Self {
        let clause = function.requires.as_ref();
        let parts = clause.map(conjuncts).unwrap_or_default();
        let parts = parts.into_iter().enumerate();
        let parts = parts.filter(|(_, part)| first.holds(part).is_some());
        let mut search = Self {
            function,
            type_index,
            dependencies,
            parts: parts.collect(),
            comparisons: Vec::new(),
            places: Vec::new(),
        };
        for (_, part) in &search.parts {
            visit_expr(part, &mut |expr| match &expr.kind {
                ExprKind::Binary { op, lhs, rhs } if op.is_comparison() => {
                    let sides = (*op, lhs.as_ref().clone(), rhs.as_ref().clone());
                    search.comparisons.push(sides);
                }
                _ => {
                    let Some(path) = access_path(expr) else {
                        return;
                    };
                    let is_param = function.params.iter().any(|it| it.name == path[0]);
                    // `user` in `user.age` names no value of its own here.
                    if is_param && !matches!(first.part(&path), Some(Known::Made(..))) {
                        if first.part(&path).is_some() && !search.places.contains(&path) {
                            search.places.push(path);
                        }
                    }
                }
            });
            // `span == other` compares all of their fields.
            if let ExprKind::Binary { lhs, rhs, .. } = &part.kind {
                for path in [access_path(lhs), access_path(rhs)].into_iter().flatten() {
                    first.leaves(path, &mut search.places);
                }
            }
        }
        search
    }

    /// `known` with the changes that make all parts true, for the values that the search can
    /// evaluate. `None` when it does not find them.
    pub(super) fn accepted(&self, known: &OverrideMap) -> anyhow::Result<Option<OverrideMap>> {
        let facts = self.facts(known)?;
        let changes = self.look_for(&facts, |facts| self.broken(facts, None));
        Ok(changes.map(|it| with_changes(known, &it)))
    }

    /// The arguments of the tests. `accepted` fulfills the clause.
    pub(super) fn cases(&self, spec: &ParsedSpec, accepted: &OverrideMap) -> anyhow::Result<Cases> {
        let bindings = |overrides: &OverrideMap| {
            build_param_bindings(self.function, self.type_index, overrides)
        };
        let labels = labels(spec, self.type_index);
        let first = self.facts(accepted)?;
        let mut cases = Cases {
            accepted: bindings(accepted)?,
            edges: Vec::new(),
            refused: Vec::new(),
        };
        let mut at_edges = vec![first.clone()];
        for (index, part) in &self.parts {
            let bound = boundary_cases(self.function, part, self.type_index).pop();
            let is_at_edge = |facts: &Facts| facts.is_at_edge(part) != Some(false);
            if bound.is_none() && !at_edges.iter().any(is_at_edge) {
                let changes = self.look_for(&first, |facts| {
                    self.broken(facts, None) + usize::from(!is_at_edge(facts))
                });
                if let Some(changes) = changes {
                    let overrides = with_changes(accepted, &changes);
                    at_edges.push(self.facts(&overrides)?);
                    let label = labels[*index].clone();
                    cases.edges.push((label, bindings(&overrides)?));
                }
            }

            let near = bound.map(|bound| {
                let mut overrides = accepted.clone();
                overrides.insert(bound.path, bound.negative_value);
                overrides
            });
            let is_broken = |facts: &Facts| facts.holds(part) == Some(false);
            let mut found = None;
            if let Some(near) = near {
                let facts = self.facts(&near)?;
                let is_alone = is_broken(&facts) && self.broken(&facts, Some(*index)) == 0;
                match is_alone {
                    true => found = Some((near, true)),
                    false if is_broken(&facts) => {
                        let is_call = self.refused_by_types(&facts) == 0;
                        found = self.breaking(&first, accepted, *index, part);
                        found = found.or(Some((near, is_call)));
                    }
                    false => {}
                }
            }
            let found = found.or_else(|| self.breaking(&first, accepted, *index, part));
            if let Some((overrides, is_call)) = found {
                cases.refused.push(Refused {
                    part: *index,
                    label: labels[*index].clone(),
                    bindings: bindings(&overrides)?,
                    is_call,
                });
            }
        }
        Ok(cases)
    }

    /// Arguments that break `part`, and only it when there are such.
    fn breaking(
        &self,
        first: &Facts,
        accepted: &OverrideMap,
        index: usize,
        part: &Expr,
    ) -> Option<(OverrideMap, bool)> {
        let holds = |facts: &Facts| usize::from(facts.holds(part) != Some(false));
        let alone = |facts: &Facts| self.broken(facts, Some(index)) + holds(facts);
        let with_others = |facts: &Facts| self.refused_by_types(facts) + holds(facts);
        let changes = self.look_for(first, alone);
        let changes = changes.or_else(|| self.look_for(first, with_others))?;
        Some((with_changes(accepted, &changes), true))
    }

    fn facts(&self, overrides: &OverrideMap) -> anyhow::Result<Facts> {
        let bindings = build_param_bindings(self.function, self.type_index, overrides)?;
        Facts::new(&self.dependencies.types, self.type_index, &bindings)
    }

    /// How many conditions the arguments break: the parts of the clause without the one with
    /// the number `except`, and the invariants of the types.
    fn broken(&self, facts: &Facts, except: Option<usize>) -> usize {
        let parts = self
            .parts
            .iter()
            .filter(|(index, _)| Some(*index) != except);
        let broken = parts.filter(|(_, part)| facts.holds(part) != Some(true));
        broken.count() + self.refused_by_types(facts)
    }

    fn refused_by_types(&self, facts: &Facts) -> usize {
        facts.broken_invariants(self.type_index)
    }

    /// The changes after which `distance` is 0. Those without negative numbers come first,
    /// then the short ones.
    fn look_for(&self, first: &Facts, distance: impl Fn(&Facts) -> usize) -> Option<Changes> {
        let key = |facts: &Facts, changes: &Changes| {
            let negative = changes.values().filter(|it| it.is_negative()).count();
            (distance(facts), negative, changes.len())
        };
        let mut seen = BTreeSet::from([String::new()]);
        let mut tried = vec![(first.clone(), Changes::new())];
        let mut open = BTreeSet::from([(key(first, &tried[0].1), 0)]);
        while let Some(((distance, ..), index)) = open.pop_first() {
            if distance == 0 {
                return Some(tried.swap_remove(index).1);
            }
            for place in &self.places {
                for value in self.others(&tried[index].0, place) {
                    if tried.len() == MAX_TRIED {
                        break;
                    }
                    let (mut facts, mut changes) = tried[index].clone();
                    facts.set_part(place, value.clone());
                    changes.insert(place.clone(), value);
                    if seen.insert(format!("{changes:?}")) {
                        open.insert((key(&facts, &changes), tried.len()));
                        tried.push((facts, changes));
                    }
                }
            }
        }
        None
    }

    /// Other values for `place`, the near ones first.
    fn others(&self, facts: &Facts, place: &[String]) -> Vec<Known> {
        let Some(now) = facts.part(place) else {
            return Vec::new();
        };
        let mut sources = vec![now.clone()];
        sources.extend(self.places.iter().filter_map(|it| facts.part(it)).cloned());
        for (_, lhs, rhs) in &self.comparisons {
            let (Some(lhs), Some(rhs)) = (facts.value_of(lhs), facts.value_of(rhs)) else {
                continue;
            };
            let (lhs, rhs) = (facts.plain(lhs), facts.plain(rhs));
            sources.extend(now.on_the_way(&lhs, &rhs));
            sources.extend([lhs, rhs]);
        }
        let kind = self.type_index.integer_at(self.function, place);
        let fits = |value: &Known| match (value, now) {
            (Known::Int(value), Known::Int(_)) => {
                kind.is_none_or(|kind| kind.contains(ExactInt::from(*value)))
            }
            _ => std::mem::discriminant(value) == std::mem::discriminant(now),
        };
        let mut others: Vec<Known> = Vec::new();
        for value in sources.iter().flat_map(Known::with_neighbors) {
            if fits(&value) && value != *now && !others.contains(&value) {
                others.push(value);
            }
        }
        others
    }
}

fn with_changes(known: &OverrideMap, changes: &Changes) -> OverrideMap {
    let mut overrides = known.clone();
    for (path, value) in changes {
        if let Some(text) = clauses::text(value) {
            overrides.insert(path.clone(), text);
        }
    }
    overrides
}
