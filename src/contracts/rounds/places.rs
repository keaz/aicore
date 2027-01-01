//! The answers for a list of all places that can stop a program (`liyana check --show-checks`).
//!
//! A normal check asks only about `total` functions, loops with clauses and types with a
//! condition. Here the walk also asks about each index, each way out of a function with
//! `ensures` clauses, each change of a struct with an invariant, and each `panic`. For a
//! place that stays open it notes what is missing and what it knows about the operands.
//!
//! All of this happens only with [`Wanted`]. Without it the walk does the same work as
//! before, so a program keeps the checks that it has.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

use super::{limits_of_shift, place, walked, within, Known, Question, Scope, Walk, Way, LEN};
use super::{Answers, Effort, Facts, Local, Sum};
use crate::ast::{BinOp, INDEX_BUILTIN, REFERENCE_FIELD};
use crate::const_eval::IntKind;
use crate::contracts::old::old_values;
use crate::contracts::text;
use crate::ir;
use crate::totality::Operation;

/// The work for what the walk says about the open places of one function.
const MAX_TALK: usize = 400_000;
/// More names than this in one clause are too many for a message.
const MAX_FACTS_IN_NOTE: usize = 4;

/// The places of a function to ask about.
#[derive(Debug, Default)]
pub(in crate::contracts) struct Wanted {
    pub(in crate::contracts) operations: BTreeMap<Operation, Option<IntKind>>,
    /// The indexes, by the node of the call that looks for the element.
    pub(in crate::contracts) lookups: BTreeMap<ir::NodeId, Lookup>,
    /// The assignments and the calls that change a part of a struct with an invariant.
    pub(in crate::contracts) changes: BTreeSet<Operation>,
    /// The indexes in assigned places, by the names of the hidden locals with them.
    pub(in crate::contracts) stored: BTreeMap<String, String>,
    /// The calls that always panic.
    pub(in crate::contracts) panics: BTreeSet<ir::NodeId>,
}

#[derive(Debug, Clone, Copy)]
pub(in crate::contracts) struct Lookup {
    /// The node of `v[i]`.
    pub(in crate::contracts) place: ir::NodeId,
    pub(in crate::contracts) form: LookupForm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::contracts) enum LookupForm {
    Element,
    /// A character of a text.
    Character,
    Slice {
        has_end: bool,
        is_inclusive: bool,
    },
    /// The key of a map, a slice of a text, or a slice with a value of the type `Range`.
    Other,
}

/// Where a value comes from that has no limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::contracts) enum Source {
    Parameter,
    Field,
    Length,
    Call(ir::SymbolId),
    Loop,
    Change,
    Pattern,
    Element,
    Calculation,
    Other,
}

/// What the walk says about a place that it did not prove.
#[derive(Debug, Clone, Default)]
pub(in crate::contracts) struct Note {
    /// The conditions that are not proved, each once.
    pub(in crate::contracts) missing: Vec<String>,
    pub(in crate::contracts) known: Vec<Fact>,
}

/// What is known about a value in a condition, on all ways to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::contracts) struct Fact {
    /// The value as the program writes it.
    pub(in crate::contracts) text: String,
    pub(in crate::contracts) low: Option<i128>,
    pub(in crate::contracts) high: Option<i128>,
    pub(in crate::contracts) kind: Option<IntKind>,
    pub(in crate::contracts) sources: BTreeSet<Source>,
    /// The walk knows nothing about the value, not even that it is one number.
    pub(in crate::contracts) is_unknown: bool,
}

impl Note {
    fn miss(&mut self, condition: String) {
        if !self.missing.contains(&condition) {
            self.missing.push(condition);
        }
    }

    /// Adds what is known on one more way.
    fn add(&mut self, facts: Vec<Fact>) {
        for fact in facts {
            let known = self.known.iter_mut().find(|it| it.text == fact.text);
            let Some(known) = known else {
                self.known.push(fact);
                continue;
            };
            known.low = known.low.zip(fact.low).map(|(a, b)| a.min(b));
            known.high = known.high.zip(fact.high).map(|(a, b)| a.max(b));
            known.sources.extend(fact.sources);
            known.is_unknown |= fact.is_unknown;
        }
    }
}

/// The places to ask about, and the structs whose invariants the walk counts on, also when
/// the function got the value from somewhere else.
#[derive(Debug, Clone, Copy)]
pub(in crate::contracts) struct Asked<'c> {
    pub(in crate::contracts) wanted: &'c Wanted,
    pub(in crate::contracts) counts_on: &'c BTreeSet<String>,
    /// The `ensures` clauses of C functions are facts, although no proof stands behind them.
    /// They are not when an answer decides which checks the program has.
    pub(in crate::contracts) believes_c: bool,
    /// Only these operations are asked about, and nobody reads a note. Without it, all
    /// places are.
    pub(in crate::contracts) only: Option<Only<'c>>,
}

/// A walk that looks for proofs of some operations, for a build.
#[derive(Debug, Clone, Copy)]
pub(in crate::contracts) struct Only<'c> {
    pub(in crate::contracts) operations: &'c BTreeMap<Operation, Option<IntKind>>,
    /// More ways than this at one place become one.
    pub(in crate::contracts) most_ways: usize,
    /// The work for the function.
    pub(in crate::contracts) most_effort: usize,
}

/// What the walk found out about all places of a function.
pub(in crate::contracts) struct Findings {
    pub(in crate::contracts) answers: Answers,
    pub(in crate::contracts) notes: BTreeMap<Question, Note>,
    /// The work for one function was used up, so the rest of it has no proof.
    pub(in crate::contracts) is_cut: bool,
    /// Whether ways became one because there were too many of them.
    pub(in crate::contracts) has_joined: bool,
    /// The work of the walk.
    pub(in crate::contracts) work: usize,
    /// The structs with an invariant that the walk met and could count on.
    pub(in crate::contracts) met: BTreeSet<String>,
}

/// What the walk needs to write notes.
#[derive(Debug)]
pub(super) struct Talk<'c> {
    pub(super) wanted: &'c Wanted,
    pub(super) counts_on: &'c BTreeSet<String>,
    believes_c: bool,
    /// The operations that can still get a proof, when nobody asks about anything else. One
    /// that has none on one way is not here anymore.
    still_open: Option<BTreeSet<Operation>>,
    pub(super) met: BTreeSet<String>,
    pub(super) notes: BTreeMap<Question, Note>,
    /// Whether the lists of a type have a limit for their length.
    pub(super) limited: BTreeMap<String, bool>,
    /// Where each value comes from, by its number.
    sources: Vec<Source>,
    effort: Effort,
}

impl<'c> Talk<'c> {
    pub(super) fn about(asked: Asked<'c>) -> Self {
        Self {
            wanted: asked.wanted,
            counts_on: asked.counts_on,
            believes_c: asked.believes_c,
            still_open: asked.only.map(|it| it.operations.keys().copied().collect()),
            met: BTreeSet::new(),
            notes: BTreeMap::new(),
            limited: BTreeMap::new(),
            sources: Vec::new(),
            effort: Effort::focused(MAX_TALK),
        }
    }

    /// Notes where the next new value comes from.
    pub(super) fn note_source(&mut self, source: Source) {
        self.sources.push(source);
    }
}

/// Answers all questions about the places of `func` in `wanted`.
pub(in crate::contracts) fn examine_places<'p>(
    scope: &Scope<'p>,
    func: &'p ir::Function,
    cycle: &BTreeSet<ir::SymbolId>,
    asked: Asked,
) -> Findings {
    let operations = match asked.only {
        Some(only) => only.operations,
        None => &asked.wanted.operations,
    };
    let walk = walked(scope, func, cycle, operations, Some(asked));
    let is_cut = walk.effort.is_used_up();
    let for_waiting = walk.effort_for_waiting.as_ref().map_or(0, |it| it.done());
    let work = walk.effort.done() + for_waiting;
    let (notes, met) = walk
        .talk
        .map(|talk| (talk.notes, talk.met))
        .unwrap_or_default();
    Findings {
        answers: walk.answers,
        notes,
        is_cut,
        has_joined: walk.has_joined,
        work,
        met,
    }
}

/// An operand as the program writes it.
#[derive(Clone, Copy)]
pub(super) enum Operand<'e> {
    Expr(&'e ir::Expr),
    Place(&'e str, &'e [ir::PlaceProjection]),
    /// The 0 of `-n`.
    Zero,
}

impl Operand<'_> {
    fn text(&self) -> String {
        match self {
            Operand::Expr(expr) => match expr.kind {
                ir::ExprKind::Binary { .. } => format!("({})", text::expr(expr)),
                _ => text::expr(expr),
            },
            Operand::Place(target, path) => ir::render_place(target, path),
            Operand::Zero => "0".to_string(),
        }
    }
}

/// A condition of a place: the sum is at least 0, and the text for it.
type Condition = (Option<Sum>, String);

impl<'p> Walk<'p, '_> {
    /// Whether the walk asks about all places, and is at one of the function itself.
    fn is_asking(&self) -> bool {
        self.writes_notes() && self.silent == 0 && !self.is_strict
    }

    pub(super) fn writes_notes(&self) -> bool {
        let talk = self.talk.as_ref();
        talk.is_some_and(|talk| talk.still_open.is_none())
    }

    /// `operation` has no proof on one way, so it needs none on the others.
    pub(super) fn is_refuted(&mut self, operation: Operation) {
        let talk = self.talk.as_mut();
        if let Some(open) = talk.and_then(|talk| talk.still_open.as_mut()) {
            open.remove(&operation);
        }
    }

    /// Whether no way can change what the walk says.
    pub(super) fn has_all_answers(&self) -> bool {
        let open = self.talk.as_ref().and_then(|talk| talk.still_open.as_ref());
        open.is_some_and(BTreeSet::is_empty)
    }

    /// Whether the walk may use what the C function `callee` says about its result.
    pub(super) fn believes(&self, callee: &ir::Function) -> bool {
        let is_c = callee.is_intrinsic || callee.is_extern;
        !is_c || self.talk.as_ref().is_none_or(|talk| talk.believes_c)
    }

    fn fact(&self, way: &Way, name: String, value: &Known) -> Option<Fact> {
        let talk = self.talk.as_ref()?;
        let Known::Int(sum, kind) = value else {
            return Some(Fact {
                text: name,
                low: None,
                high: None,
                kind: None,
                sources: BTreeSet::new(),
                is_unknown: true,
            });
        };
        // `3 is 3` says nothing.
        if sum
            .as_number()
            .is_some_and(|number| number.to_string() == name)
        {
            return None;
        }
        let facts = match kind {
            Some(kind) => self.facts_with_types(way, &[sum], *kind),
            None => way.facts.clone(),
        };
        let (low, high) = facts.limits_of(sum, &talk.effort);
        let sources = sum
            .atoms()
            .filter_map(|atom| talk.sources.get(atom as usize));
        Some(Fact {
            text: name,
            low,
            high,
            kind: *kind,
            sources: sources.copied().collect(),
            is_unknown: false,
        })
    }

    fn note(&mut self, question: Question, missing: Vec<String>, facts: Vec<Fact>) {
        if let Some(talk) = &mut self.talk {
            let note = talk.notes.entry(question).or_default();
            missing.into_iter().for_each(|it| note.miss(it));
            note.add(facts);
        }
    }

    /// Answers `question` with "all of `conditions` are true".
    fn ask_conditions(
        &mut self,
        way: &Way,
        question: Question,
        conditions: Vec<Condition>,
        values: Vec<(String, Known)>,
    ) {
        if way.facts.has_conflict(&self.effort) {
            self.answers.0.entry(question).or_default();
            return;
        }
        let is_true = |walk: &Self, way: &Way, sum: &Option<Sum>| {
            sum.as_ref()
                .is_some_and(|sum| way.facts.prove(sum, &walk.effort))
        };
        let mut missing = conditions;
        missing.retain(|(sum, _)| !is_true(self, way, sum));
        let atoms = missing.iter().filter_map(|(sum, _)| sum.as_ref());
        let atoms = atoms.flat_map(Sum::atoms).collect::<Vec<_>>();
        if let Some(ways) = self.ways_after_waiting(way, &atoms) {
            missing.retain(|(sum, _)| !ways.iter().all(|way| is_true(self, way, sum)));
        }
        let missing = missing.into_iter().map(|(_, text)| text);
        let missing = missing.collect::<Vec<_>>();
        let ways = self.answers.0.entry(question).or_default();
        if missing.is_empty() {
            ways.yes = true;
            return;
        }
        ways.unknown = true;
        if !self.writes_notes() {
            return;
        }
        let facts = values
            .into_iter()
            .filter_map(|(name, value)| self.fact(way, name, &value))
            .collect();
        self.note(question, missing, facts);
    }

    /// Notes why `lhs op rhs` stays open on this way.
    pub(super) fn explain_operation(
        &mut self,
        way: &Way,
        (question, op, kind): (Question, BinOp, IntKind),
        values: [&Known; 2],
        operands: [Operand<'_>; 2],
        typed: &OnceCell<Facts>,
    ) {
        if !self.writes_notes() {
            return;
        }
        let [a, b] = operands.map(|operand| operand.text());
        let is_negation = matches!(operands[0], Operand::Zero);
        let written = match is_negation {
            true => format!("-{b}"),
            false => format!("{a} {} {b}", crate::const_eval::binary_op_symbol(op)),
        };
        let Some(talk) = &self.talk else {
            return;
        };
        let is_true = |sum: Option<Sum>| {
            sum.is_some_and(|sum| {
                let facts = typed.get_or_init(|| {
                    let operands = values.iter().filter_map(|value| match value {
                        Known::Int(sum, _) => Some(sum),
                        _ => None,
                    });
                    self.facts_with_types(way, &operands.collect::<Vec<_>>(), kind)
                });
                facts.prove(&sum, &talk.effort)
            })
        };
        let mut missing = Vec::new();
        let max = kind.limits().1;
        match question {
            Question::Divisor(_) => missing.push(format!("{b} != 0")),
            _ if op.is_shift() => {
                let limits = match values[1] {
                    Known::Int(amount, _) => limits_of_shift(amount, kind),
                    _ => [None, None],
                };
                let texts = [format!("{b} >= 0"), format!("{b} < {}", kind.bits)];
                let open = limits.into_iter().zip(texts);
                missing.extend(open.filter_map(|(sum, text)| (!is_true(sum)).then_some(text)));
            }
            _ if matches!(op, BinOp::Div | BinOp::Mod) => {
                missing.push(format!("{a} > {} || {b} != -1", kind.min()));
            }
            _ if is_negation => missing.push(format!("{b} > {}", kind.min())),
            _ => {
                let result = match values {
                    [Known::Int(a, _), Known::Int(b, _)] => super::exact(op, a, b),
                    _ => None,
                };
                let product = match values {
                    [Known::Int(a, _), Known::Int(b, _)] if op == BinOp::Mul => {
                        self.limits_of_product(way, kind, a, b)
                    }
                    _ => None,
                };
                let limits = match (result, product) {
                    (Some(sum), _) if kind.bits <= 64 => within(&sum, kind),
                    (None, Some((low, high))) if kind.bits <= 64 => {
                        let limits = [(low, kind.min()), (kind.max(), high)];
                        limits.map(|(high, low)| Sum::number(high).plus(-1, &Sum::number(low)))
                    }
                    _ => [None, None],
                };
                // The sum and the product of two numbers from 0 on are never below 0.
                let has_min = kind.signed || op == BinOp::Sub;
                let [low, high] = limits.map(is_true);
                if has_min && !low {
                    missing.push(format!("{written} >= {}", kind.min()));
                }
                if !high && (kind.signed || op != BinOp::Sub) {
                    missing.push(format!("{written} <= {max}"));
                }
            }
        }
        let facts = operands
            .iter()
            .zip(values)
            .filter(|(operand, _)| !matches!(operand, Operand::Zero))
            .filter_map(|(operand, value)| self.fact(way, operand.text(), value))
            .collect();
        self.note(question, missing, facts);
    }

    /// Notes which integers in `clause` have which limits.
    pub(super) fn explain_clause(
        &mut self,
        way: &Way,
        question: Question,
        clause: &ir::Expr,
        in_type: Option<&ir::StructDef>,
        can_panic: bool,
    ) {
        if !self.writes_notes() || self.silent > 1 {
            return;
        }
        let write = |expr: &ir::Expr| {
            let text = text::expr(expr);
            match in_type {
                Some(def) => text::in_type(def, text),
                None => text,
            }
        };
        let mut places = Vec::new();
        places_in(clause, &mut places);
        let mut way = way.clone();
        let mut facts: Vec<Fact> = Vec::new();
        for expr in places {
            let name = write(expr);
            if facts.len() == MAX_FACTS_IN_NOTE || facts.iter().any(|it| it.text == name) {
                continue;
            }
            let Some((root, path)) = place(expr) else {
                continue;
            };
            let Some(index) = way.find(root) else {
                continue;
            };
            let mut value = way.locals[index].value.clone();
            for step in &path {
                if let ir::PlaceProjection::Field { name, .. } = step {
                    value = self.part(&mut way, &value, name);
                }
            }
            if let Known::Int(..) = value {
                facts.extend(self.fact(&way, name, &value));
            }
        }
        let mut missing = vec![write(clause)];
        if can_panic {
            missing.push("the clause itself cannot panic".to_string());
        }
        self.note(question, missing, facts);
    }

    /// Whether a call of `name` reads an element of a list.
    pub(super) fn is_element(&self, name: &ir::Expr) -> bool {
        let is_index = matches!(&name.kind, ir::ExprKind::Var(name) if name == INDEX_BUILTIN);
        is_index && self.talk.is_some()
    }

    /// The element at `index` of `list`, after the check that it is there.
    pub(super) fn element_of(
        &mut self,
        way: &mut Way,
        list: &Known,
        index: Option<&Known>,
    ) -> Known {
        let Some(length) = self.length(way, list) else {
            return Known::Nothing;
        };
        self.was_inside(way, index, &length);
        let Known::Data(atom) = list else {
            return Known::Nothing;
        };
        let ty = self.atoms[*atom as usize].clone().unwrap_or_default();
        match super::types::split(&ty) {
            ("Vec", elements) => self.any(way, elements.first().copied()),
            _ => Known::Nothing,
        }
    }

    /// How many elements or bytes a list has. The indexes of a text count characters, so
    /// it has no length here.
    fn length(&mut self, way: &mut Way, list: &Known) -> Option<Sum> {
        let Known::Data(atom) = list else {
            return None;
        };
        let ty = self.atoms[*atom as usize].clone()?;
        let list = match &*ty {
            "Bytes" => self.part(way, list, "data"),
            _ if ty.starts_with("Vec[") => list.clone(),
            _ if ty.starts_with("Ref[") => {
                let inner = self.part(way, list, REFERENCE_FIELD);
                return self.length(way, &inner);
            }
            _ => return None,
        };
        match self.part(way, &list, LEN) {
            Known::Int(length, _) => Some(length),
            _ => None,
        }
    }

    /// Asks whether the call `node` finds what it looks for. `values` are its arguments, and
    /// `args` the same in the program.
    pub(super) fn ask_lookup(
        &mut self,
        way: &mut Way,
        node: ir::NodeId,
        values: &[Known],
        args: &[&ir::Expr],
    ) {
        let lookup = self
            .talk
            .as_ref()
            .and_then(|it| it.wanted.lookups.get(&node));
        let Some(lookup) = lookup.copied().filter(|_| self.is_asking()) else {
            return;
        };
        let question = Question::Inside(lookup.place);
        let texts = args.iter().map(|it| Operand::Expr(it).text());
        let texts = texts.collect::<Vec<_>>();
        let (Some(list), Some(start)) = (texts.first(), texts.get(1)) else {
            return;
        };
        let length = match lookup.form {
            LookupForm::Other => None,
            LookupForm::Character => values.first().and_then(|text| self.characters(way, text)),
            _ => values.first().and_then(|list| self.length(way, list)),
        };
        let number = |value: Option<&Known>| match value {
            Some(Known::Int(sum, _)) => Some(sum.clone()),
            _ => None,
        };
        let one = Sum::number(1);
        let minus = |a: &Option<Sum>, b: &Option<Sum>| a.as_ref()?.plus(-1, b.as_ref()?);
        let first = number(values.get(1));
        // The end is `Some(b)`.
        let end = match values.get(2) {
            Some(end) => Some(self.inside(way, end, "Some")),
            None => None,
        };
        let is_from_zero = (first.clone(), format!("{start} >= 0"));
        let mut shown = Vec::new();
        let conditions = match lookup.form {
            LookupForm::Element | LookupForm::Character => {
                let after = first.as_ref().and_then(|first| first.plus(1, &one));
                shown.push((start.clone(), values.get(1).cloned()));
                let is_below = match lookup.form {
                    LookupForm::Character => format!("{list} has a character {start}"),
                    _ => format!("{start} < {list}.len()"),
                };
                vec![is_from_zero, (minus(&length, &after), is_below)]
            }
            LookupForm::Slice {
                has_end: true,
                is_inclusive,
            } => {
                shown.push((start.clone(), values.get(1).cloned()));
                let known = end.clone();
                let end = number(end.as_ref());
                let end = match is_inclusive {
                    true => end.and_then(|end| end.plus(1, &one)),
                    false => end,
                };
                let written = match args.get(2).map(|it| &it.kind) {
                    Some(ir::ExprKind::Call { args, .. }) if args.len() == 1 => {
                        Operand::Expr(&args[0]).text()
                    }
                    _ => "the end".to_string(),
                };
                shown.push((written.clone(), known));
                let (is_ordered, is_inside) = match is_inclusive {
                    true => (
                        format!("{start} <= {written} + 1"),
                        format!("{written} < {list}.len()"),
                    ),
                    false => (
                        format!("{start} <= {written}"),
                        format!("{written} <= {list}.len()"),
                    ),
                };
                vec![
                    is_from_zero,
                    (minus(&end, &first), is_ordered),
                    (minus(&length, &end), is_inside),
                ]
            }
            LookupForm::Slice { has_end: false, .. } => {
                shown.push((start.clone(), values.get(1).cloned()));
                vec![
                    is_from_zero,
                    (minus(&length, &first), format!("{start} <= {list}.len()")),
                ]
            }
            LookupForm::Other => vec![(None, String::new())],
        };
        let shown = shown
            .into_iter()
            .filter_map(|(text, value)| Some((text, value?)));
        let mut shown = shown.collect::<Vec<_>>();
        // Nobody writes the number of characters that a text has before a broken one.
        let is_length = lookup.form != LookupForm::Character;
        if let Some(length) = length.filter(|_| is_length) {
            let kind = IntKind::from_type_name("Int");
            shown.push((format!("{list}.len()"), Known::Int(length, kind)));
        }
        self.ask_conditions(way, question, conditions, shown);
    }

    /// Asks about the indexes on the way to an assigned place: `v[i].x = 1`.
    pub(super) fn ask_stores(
        &mut self,
        way: &mut Way,
        root: &Known,
        (target, path): (&str, &[ir::PlaceProjection]),
        node: ir::NodeId,
    ) {
        if self.talk.is_none() {
            return;
        }
        let mut value = root.clone();
        for (depth, step) in path.iter().enumerate() {
            match step {
                ir::PlaceProjection::Field { name, .. } => value = self.part(way, &value, name),
                ir::PlaceProjection::Index { binding, .. } => {
                    let index = way
                        .find(binding)
                        .map(|index| way.locals[index].value.clone());
                    let length = self.length(way, &value);
                    let number = match &index {
                        Some(Known::Int(sum, _)) => Some(sum.clone()),
                        _ => None,
                    };
                    let list = ir::render_place(target, &path[..depth]);
                    let talk = self.talk.as_ref();
                    let written = talk.and_then(|it| it.wanted.stored.get(binding));
                    let written = written.map_or("the index", String::as_str).to_string();
                    let after = number.as_ref().and_then(|it| it.plus(1, &Sum::number(1)));
                    let inside = length.as_ref().zip(after);
                    let inside = inside.and_then(|(length, after)| length.plus(-1, &after));
                    let conditions = vec![
                        (number, format!("{written} >= 0")),
                        (inside, format!("{written} < {list}.len()")),
                    ];
                    let mut shown = vec![(written, index.clone().unwrap_or(Known::Nothing))];
                    if let Some(length) = length {
                        let kind = IntKind::from_type_name("Int");
                        shown.push((format!("{list}.len()"), Known::Int(length, kind)));
                    }
                    if self.is_asking() {
                        let question = Question::Stored(node, depth);
                        self.ask_conditions(way, question, conditions, shown);
                    }
                    value = self.element_of(way, &value, index.as_ref());
                }
            }
        }
    }

    /// Asks whether the structs around a changed place still fulfill their invariants. The
    /// place starts at the local with the number `index`, which has its new value.
    pub(super) fn ask_changed(
        &mut self,
        way: &mut Way,
        index: usize,
        path: &[ir::PlaceProjection],
        change: Operation,
    ) {
        let is_wanted = self
            .talk
            .as_ref()
            .is_some_and(|it| it.wanted.changes.contains(&change));
        if !is_wanted {
            return;
        }
        let question = Question::Kept(change);
        let is_asking = self.is_asking();
        if is_asking && way.facts.has_conflict(&self.effort) {
            self.answers.0.entry(question).or_default();
            return;
        }
        let mut value = way.locals[index].value.clone();
        let mut around = Vec::new();
        for step in path {
            value = match step {
                ir::PlaceProjection::Field { name, .. } => {
                    around.push(value.clone());
                    self.part(way, &value, name)
                }
                ir::PlaceProjection::Index { .. } => Known::Nothing,
            };
        }
        for owner in around.into_iter().rev() {
            let Known::Data(atom) = owner else {
                // Somebody else can change the struct, or the walk does not know it.
                if is_asking {
                    self.answers.0.entry(question).or_default().unknown = true;
                    self.note(question, Vec::new(), Vec::new());
                }
                continue;
            };
            let ty = self.atoms[atom as usize].clone().unwrap_or_default();
            let name = ty.split('[').next().unwrap_or(&ty);
            if let Some(def) = self.scope.with_invariant.get(name).copied() {
                if is_asking {
                    self.fulfills(way.clone(), question, def, Known::Data(atom), false);
                }
                self.keep_invariant(way, &Known::Data(atom));
            }
        }
    }

    /// The program leaves the function here with `value`.
    pub(super) fn leave(&mut self, way: &Way, value: Known) {
        let Some(func) = self.exits.filter(|_| self.is_asking()) else {
            return;
        };
        let clauses = func.ensures_clauses();
        if clauses.is_empty() || way.facts.has_conflict(&self.effort) {
            return;
        }
        // The clauses name the parameters, and no local of the body.
        let mut entry = Way {
            locals: way.locals.iter().take(func.params.len()).cloned().collect(),
            facts: way.facts.clone(),
        };
        let ty = self.type_at(func.ret_type);
        let value = match value {
            Known::Nothing => self.any(&mut entry, ty.as_deref()),
            value => value.with_kind(ty.as_deref().and_then(IntKind::from_type_name)),
        };
        entry.locals.push(Local {
            name: Some(std::rc::Rc::from("result")),
            value,
            can_change: false,
        });
        let mut ways = vec![entry];
        for clause in clauses {
            let question = Question::Ensured(clause.node);
            if !old_values(clause).is_empty() {
                // The walk does not keep the values from the start of the function.
                self.answers.0.entry(question).or_default().unknown = true;
                self.note(question, vec![text::expr(clause)], Vec::new());
                continue;
            }
            for way in &ways {
                self.answer_invariant(way, clause, question);
            }
            // The clauses have no questions of their own.
            self.silent += 1;
            ways = self.when(ways, clause, true);
            self.silent -= 1;
        }
    }

    /// Whether the call `node` of `name` always panics. Then no way goes on after it.
    pub(super) fn panics(&mut self, way: &Way, node: ir::NodeId, name: &ir::Expr) -> bool {
        let Some(talk) = &self.talk else {
            return false;
        };
        let is_place = talk.wanted.panics.contains(&node);
        if is_place && self.is_asking() {
            let question = Question::Reached(node);
            let is_reached = !way.facts.has_conflict(&self.effort);
            let ways = self.answers.0.entry(question).or_default();
            ways.unknown |= is_reached;
        }
        let is_index = matches!(
            &name.kind,
            ir::ExprKind::Var(name) if name == crate::ast::INDEX_PANIC_BUILTIN
        );
        // A clause that panics has no value, which the walk must not take for "true".
        (is_place || is_index) && !self.is_strict
    }

    /// The function that a call of a method of a `dyn` value has the contract of.
    pub(super) fn dyn_symbol(&self, node: ir::NodeId) -> Option<ir::SymbolId> {
        self.talk.as_ref()?;
        self.scope.program.dyn_calls.get(&node).copied()
    }
}

/// The names and the fields in `expr` that are no part of another one.
fn places_in<'e>(expr: &'e ir::Expr, found: &mut Vec<&'e ir::Expr>) {
    if place(expr).is_some() {
        found.push(expr);
        return;
    }
    super::each_expr(expr, &mut |expr| places_in(expr, found));
}
