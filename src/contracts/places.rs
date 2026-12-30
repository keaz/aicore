//! The places of a program that can stop it, and what the compiler proves about them.
//!
//! [`Finder`] looks for the places in a function: operations with integers, indexes, calls
//! with `requires` clauses, `ensures` clauses, invariants, conditions of types, and `panic`.
//! It proves nothing. The answers come from [`rounds`](super::rounds), and from the ranges
//! with which the code generator leaves checks out.
//!
//! A clause that can panic itself is an open clause, so the operations in a clause are no
//! places of their own.

use std::collections::{BTreeMap, BTreeSet};

use super::checked_proofs::Check;
use super::counters::steps_of_counters;
use super::inherit::TraitContracts;
use super::operations::methods_with_clauses_of_traits;
use super::rounds::{examine_places, Answer, Asked, Findings, Only, Question, Scope, Wanted};
use super::rounds::{Fact, Lookup, LookupForm, Note, Source};
use super::solver::in_parallel;
use super::{foreign, head_of, measures, prove_ensures, requires_checked_at_runtime, text};
use crate::ast::{BinOp, UnaryOp, INDEX_VALUE_BINDING};
use crate::codegen::overflow_facts::{self, Range};
use crate::const_eval::IntKind;
use crate::ir;
use crate::ir_builder::PLACE_INDEX_BINDING_PREFIX;
use crate::loop_clauses::{condition, is_measure, measure};
use crate::span::Span;
use crate::totality::{for_each_child, Child, Operation};

/// What stops the program at a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Overflow,
    Index,
    Division,
    Shift,
    Requires,
    Ensures,
    Invariant,
    Panic,
}

impl Kind {
    pub(crate) const ALL: [Kind; 8] = [
        Kind::Overflow,
        Kind::Index,
        Kind::Division,
        Kind::Shift,
        Kind::Requires,
        Kind::Ensures,
        Kind::Invariant,
        Kind::Panic,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::Overflow => "overflow",
            Kind::Index => "index",
            Kind::Division => "division",
            Kind::Shift => "shift",
            Kind::Requires => "requires",
            Kind::Ensures => "ensures",
            Kind::Invariant => "invariant",
            Kind::Panic => "panic",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum State {
    Proved,
    /// No way of the function leads to the place.
    NotReached,
    /// Proved, or never reached, when the invariants of [`Place::relies_on`] are true for the
    /// values that the function got from somewhere else. Code that the compiler does not see,
    /// such as a program with this package, can make them false.
    WithInvariant,
    /// A counter that needs more than 100 years to get there, see [`counters`](super::counters).
    Counter,
    Open,
}

impl State {
    /// The list says that nothing can stop the program here, not even after a long time. This
    /// is what a build that checks the proofs compares with the run. It is not enough to leave
    /// a check out, see [`State::WithInvariant`].
    pub(crate) fn is_claimed(self) -> bool {
        matches!(
            self,
            State::Proved | State::NotReached | State::WithInvariant
        )
    }
}

/// A place that can stop the program.
#[derive(Debug, Clone)]
pub(crate) struct Place {
    pub(crate) kind: Kind,
    /// Which one of this kind, such as `map key`.
    pub(crate) detail: &'static str,
    pub(crate) span: Span,
    pub(crate) state: State,
    /// The structs of [`State::WithInvariant`].
    pub(crate) relies_on: Vec<String>,
    /// The conditions that are not proved.
    pub(crate) missing: Vec<String>,
    /// What the compiler knows about the values in these conditions.
    pub(crate) known: Vec<String>,
    /// The check in the code and its place, for a build that checks the proofs.
    pub(crate) check: Option<(Check, Span)>,
    /// Whether the program has the check. Only for [`Kind::Overflow`].
    pub(crate) has_check: Option<bool>,
}

/// The places of one function, in the order of the source.
#[derive(Debug, Clone)]
pub(crate) struct PlacesOfFunction {
    pub(crate) function: ir::SymbolId,
    pub(crate) places: Vec<Place>,
    /// The function is so large that the compiler stopped before its end.
    pub(crate) is_cut: bool,
}

/// The places of `functions`, which are parts of `program`. A call of a function that is not
/// in `own` is a place when that function has the effect `panic`.
pub(crate) fn places_of<'p>(
    program: &'p ir::Program,
    own: &BTreeSet<ir::SymbolId>,
    functions: impl IntoIterator<Item = &'p ir::Function>,
) -> Vec<PlacesOfFunction> {
    with_open_places(program, own, functions, |scope, open| {
        // The functions of a program have nothing to do with each other.
        in_parallel(&open, |it| it.answered(scope))
    })
}

/// The steps in `functions` that a build does not check, see
/// [`ProvedSteps`](super::proved_steps::ProvedSteps).
pub(super) fn steps_without_check<'p>(
    program: &'p ir::Program,
    functions: impl IntoIterator<Item = &'p ir::Function>,
) -> Vec<(Step, bool)> {
    with_open_places(program, &BTreeSet::new(), functions, |scope, mut open| {
        open.retain(|it| it.has_steps());
        let found = in_parallel(&open, |it| {
            let shown = it.shown(scope);
            let steps = it.found.iter().filter_map(Found::open_step);
            let steps = steps.map(|step| (step, shown.contains(&step.0)));
            steps.collect::<Vec<_>>()
        });
        found.concat()
    })
}

/// Looks for the places of `functions` and calls `work` with them.
fn with_open_places<'p, R>(
    program: &'p ir::Program,
    own: &BTreeSet<ir::SymbolId>,
    functions: impl IntoIterator<Item = &'p ir::Function>,
    work: impl for<'s, 'q> FnOnce(&Scope<'q>, Vec<OpenFunction<'s, 'q>>) -> R,
) -> R {
    let contracts = TraitContracts::of(program).of_methods();
    let of_traits = methods_with_clauses_of_traits(program, &contracts);
    let scope = Scope::of_program(program).with(&of_traits).for_places();
    let cycles = measures::cycles(program);
    let mut requires = BTreeMap::new();
    let mut has_requires = |symbol: ir::SymbolId| {
        *requires.entry(symbol).or_insert_with(|| {
            scope.function(symbol).is_some_and(|func| {
                // Without a clause of its own, a method has those of its trait.
                let of_trait = contracts.get(&symbol).copied();
                let checked = of_trait.filter(|_| func.requires.is_none()).unwrap_or(func);
                requires_checked_at_runtime(checked, program)
            })
        })
    };
    let no_cycle = BTreeSet::new();
    let functions = functions.into_iter().filter(|func| {
        let is_const = func.is_const || crate::ast::decode_internal_const(&func.name).is_some();
        let has_code = match func.is_extern {
            true => foreign::is_checked(func),
            false => !func.is_intrinsic,
        };
        has_code && !is_const && !crate::ir_builder::is_generated_try_new(func, program)
    });
    let mut open = Vec::new();
    for func in functions {
        // The way in knows the clauses that a method has from its trait.
        let func = match scope.function(func.symbol) {
            Some(known) if func.requires.is_none() => known,
            _ => func,
        };
        let cycle = cycles.get(&func.symbol).unwrap_or(&no_cycle);
        let mut finder = Finder {
            program,
            scope: &scope,
            has_requires: &mut has_requires,
            own,
            cycle,
            names: Vec::new(),
            ranges: match &func.requires {
                Some(requires) => overflow_facts::range_facts_from_requires(func, requires),
                None => BTreeMap::new(),
            },
            wanted: Wanted::default(),
            found: Vec::new(),
        };
        finder.function(func);
        let (mut found, wanted) = (finder.found, finder.wanted);
        found.sort_by_key(|it| (it.span.start, it.span.end, it.kind));
        open.push(OpenFunction {
            func,
            cycle,
            found,
            wanted,
        });
    }
    work(&scope, open)
}

/// The places of a function without their answers.
struct OpenFunction<'s, 'p> {
    func: &'p ir::Function,
    cycle: &'s BTreeSet<ir::SymbolId>,
    found: Vec<Found>,
    wanted: Wanted,
}

/// What the walk found out when it counted on the invariants of some structs.
type Reliant = (BTreeSet<String>, Findings);

/// The walks that look for steps without a check: how many ways lead to one place at most, and
/// how much work the walk may do. Each one looks only at the steps that the walks before it did
/// not prove. With one way, the walk knows only what all branches have in common. This is enough
/// for most steps, and takes a tenth of the work. A short function then gets all ways, and a
/// long one gets some.
const WALKS_FOR_STEPS: [(usize, usize); 3] = [(1, 3_000_000), (24, 10_000), (4, 400_000)];

/// With more structs than this in one function, a proof names all of them.
const MAX_STRUCTS_ONE_BY_ONE: usize = 4;

impl Found {
    /// The step, when the ranges do not prove it.
    fn open_step(&self) -> Option<Step> {
        self.step.filter(|_| !self.is_without_check)
    }

    fn has_answers(&self, findings: &Findings) -> bool {
        let mut questions = self.questions.iter();
        !self.questions.is_empty() && questions.all(|it| findings.answers.to(*it) == Answer::Yes)
    }

    /// Whether `findings`, which come from [`OpenFunction::shown`], are enough to leave the
    /// check of this step out. A place that the walk never reached keeps its check, because
    /// that brings nothing. So do all places of a function that is too large.
    fn is_shown(&self, findings: &Findings) -> bool {
        let answers = &findings.answers;
        let mut questions = self.questions.iter();
        !findings.is_cut
            && self.has_answers(findings)
            && !questions.any(|it| answers.is_never_reached(*it))
    }
}

impl<'p> OpenFunction<'_, 'p> {
    fn examine(&self, scope: &Scope<'p>, counts_on: &BTreeSet<String>) -> Findings {
        let asked = Asked {
            wanted: &self.wanted,
            counts_on,
            believes_c: true,
            only: None,
        };
        examine_places(scope, self.func, self.cycle, asked)
    }

    /// The answers from facts that the compiler shows or the program checks: no invariant of a
    /// value from other code, and no clause of a C function. A build and the list of places
    /// both ask here, so they agree about the checks in the program.
    fn shown(&self, scope: &Scope<'p>) -> BTreeSet<Operation> {
        self.shown_by(&WALKS_FOR_STEPS, scope).0
    }

    /// The operations that `walks` prove, and the work for this.
    fn shown_by(
        &self,
        walks: &[(usize, usize)],
        scope: &Scope<'p>,
    ) -> (BTreeSet<Operation>, usize) {
        let mut shown = BTreeSet::new();
        let mut work = 0;
        for &(most_ways, most_effort) in walks {
            let mut open = self
                .found
                .iter()
                .filter_map(Found::open_step)
                .collect::<Vec<_>>();
            open.retain(|(operation, ..)| !shown.contains(operation));
            let open = open
                .into_iter()
                .map(|(operation, _, kind)| (operation, Some(kind)));
            let operations = open.collect::<BTreeMap<_, _>>();
            if operations.is_empty() {
                break;
            }
            let asked = Asked {
                wanted: &self.wanted,
                counts_on: &BTreeSet::new(),
                believes_c: false,
                only: Some(Only {
                    operations: &operations,
                    most_ways,
                    most_effort,
                }),
            };
            let findings = examine_places(scope, self.func, self.cycle, asked);
            let steps = self.found.iter().filter(|it| it.is_shown(&findings));
            shown.extend(steps.filter_map(Found::open_step).map(|step| step.0));
            work += findings.work;
            if !findings.has_joined {
                // With more ways, the walk would be the same.
                break;
            }
        }
        (shown, work)
    }

    /// Whether the function has a step that the ranges do not prove.
    fn has_steps(&self) -> bool {
        let mut found = self.found.iter();
        found.any(|it| it.open_step().is_some())
    }

    /// Looks again at the places that `findings` leaves open, with the invariants of the
    /// structs that the function got from somewhere else. Those that need only one struct
    /// are first.
    fn reliant(&self, scope: &Scope<'p>, findings: &Findings) -> Vec<Reliant> {
        let mut open = self.found.iter().filter(|it| !it.has_answers(findings));
        let has_open = open.any(|it| !it.is_without_check && !it.questions.is_empty());
        if findings.met.is_empty() || !has_open {
            return Vec::new();
        }
        let trusted = scope.trusted().iter().map(|it| it.to_string()).collect();
        let all = self.examine(scope, &trusted);
        let mut gains = self.found.iter().filter(|it| !it.has_answers(findings));
        if !gains.any(|it| it.has_answers(&all)) {
            return Vec::new();
        }
        let mut found = Vec::new();
        if (2..=MAX_STRUCTS_ONE_BY_ONE).contains(&all.met.len()) {
            for name in &all.met {
                let one = BTreeSet::from([name.clone()]);
                let findings = self.examine(scope, &one);
                found.push((one, findings));
            }
        }
        found.push((all.met.clone(), all));
        found
    }

    fn answered(&self, scope: &Scope<'p>) -> PlacesOfFunction {
        let func = self.func;
        let findings = match self.found.is_empty() {
            true => None,
            false => Some(self.examine(scope, &BTreeSet::new())),
        };
        let reliant = findings.as_ref().map(|it| self.reliant(scope, it));
        let reliant = reliant.unwrap_or_default();
        // Most functions have no open place, or no counter.
        let mut counters = None;
        let is_cut = findings.as_ref().is_some_and(|it| it.is_cut);
        let shown = self.shown(scope);
        let places = self.found.iter().map(|it| {
            let (answers, notes) = match &findings {
                Some(findings) => (&findings.answers, &findings.notes),
                None => unreachable!("a place has an answer"),
            };
            let mut questions = it.questions.iter();
            let is_proved = questions.clone().all(|it| answers.to(*it) == Answer::Yes);
            let has_questions = !it.questions.is_empty();
            let is_never_reached =
                has_questions && questions.all(|it| answers.is_never_reached(*it));
            let is_shown = it.open_step().is_some_and(|step| shown.contains(&step.0));
            let is_without_check = it.is_without_check || is_shown;
            let state = match is_without_check || has_questions && is_proved {
                _ if is_never_reached => State::NotReached,
                true => State::Proved,
                false => {
                    let steps = counters.get_or_insert_with(|| steps_of_counters(func, scope));
                    let is_step = it.kind == Kind::Overflow
                        && it.questions.iter().any(|question| {
                            matches!(question, Question::Fits(step) if steps.contains(step))
                        });
                    match is_step {
                        true => State::Counter,
                        false => State::Open,
                    }
                }
            };
            let with_invariant = match state {
                State::Counter | State::Open => {
                    let mut reliant = reliant.iter();
                    reliant.find(|(_, findings)| it.has_answers(findings))
                }
                _ => None,
            };
            let state = with_invariant.map_or(state, |_| State::WithInvariant);
            let relies_on = with_invariant.map(|(names, _)| names.iter().cloned().collect());
            let mut place = Place {
                kind: it.kind,
                detail: it.detail,
                span: it.span,
                state,
                relies_on: relies_on.unwrap_or_default(),
                missing: Vec::new(),
                known: Vec::new(),
                check: it.check.map(|check| (check, it.check_at)),
                has_check: (it.kind == Kind::Overflow).then_some(!is_without_check),
            };
            if state == State::Open {
                let open = it.questions.iter();
                let open = open.filter(|it| answers.to(**it) != Answer::Yes);
                let notes = open.filter_map(|it| notes.get(it));
                explain(&mut place, notes, &it.condition, scope);
            }
            place
        });
        PlacesOfFunction {
            function: func.symbol,
            places: places.collect(),
            is_cut,
        }
    }
}

/// Writes what the notes say into `place`, or its general condition.
fn explain<'n>(
    place: &mut Place,
    notes: impl Iterator<Item = &'n Note>,
    condition: &str,
    scope: &Scope,
) {
    for note in notes {
        for missing in note.missing.iter().filter(|it| !it.is_empty()) {
            if !place.missing.contains(missing) {
                place.missing.push(missing.clone());
            }
        }
        for fact in &note.known {
            let known = written(fact, scope);
            if !place.known.contains(&known) {
                place.known.push(known);
            }
        }
    }
    if place.missing.is_empty() {
        place.missing.push(condition.to_string());
    }
}

/// `n is any Int (a parameter)`.
fn written(fact: &Fact, scope: &Scope) -> String {
    let name = &fact.text;
    if fact.is_unknown {
        return format!("nothing about {name}");
    }
    let (min, max) = match fact.kind {
        Some(kind) if kind.bits < 128 => (Some(kind.min()), Some(kind.max())),
        Some(kind) => ((!kind.signed).then_some(0), None),
        None => (None, None),
    };
    let low = fact.low.filter(|low| min.is_none_or(|min| *low > min));
    let high = fact.high.filter(|high| max.is_none_or(|max| *high < max));
    let limits = match (low, high) {
        (Some(low), Some(high)) if low == high => return format!("{name} is {low}"),
        (Some(low), Some(high)) => return format!("{name} is from {low} to {high}"),
        (Some(low), None) => format!("{name} is {low} or more"),
        (None, Some(high)) => format!("{name} is {high} or less"),
        (None, None) => match fact.kind {
            Some(kind) => format!("{name} is any {}", kind.type_name()),
            None => format!("{name} is any number"),
        },
    };
    let sources = fact.sources.iter().filter_map(|source| {
        Some(match source {
            Source::Parameter => "a parameter".to_string(),
            Source::Field => "a field".to_string(),
            Source::Length => "a length".to_string(),
            Source::Call(symbol) => {
                format!("the result of {}", scope.function(*symbol)?.name)
            }
            Source::Loop => "a value that the loop changes".to_string(),
            Source::Change => "a value that a call changes".to_string(),
            Source::Pattern => "a value from a pattern".to_string(),
            Source::Element => "an element".to_string(),
            Source::Calculation => "the result of a calculation".to_string(),
            Source::Other => return None,
        })
    });
    let sources = sources.collect::<Vec<_>>();
    match sources.is_empty() {
        true => limits,
        false => format!("{limits} ({})", sources.join(", ")),
    }
}

/// An addition or a subtraction of integers: the operation, its operator and its type.
pub(super) type Step = (Operation, BinOp, IntKind);

/// The largest integers whose steps the walk can prove without a check.
const MAX_BITS_OF_STEP: u8 = 64;

/// A place without its answer.
struct Found {
    kind: Kind,
    detail: &'static str,
    span: Span,
    questions: Vec<Question>,
    /// The condition when the walk says nothing more exact.
    condition: String,
    /// The ranges already prove it, so the program has no check there.
    is_without_check: bool,
    /// The program has no check either when the walk proves this step.
    step: Option<Step>,
    check: Option<Check>,
    /// The place that the message of the check names.
    check_at: Span,
}

struct Finder<'s, 'p> {
    program: &'p ir::Program,
    scope: &'s Scope<'p>,
    has_requires: &'s mut dyn FnMut(ir::SymbolId) -> bool,
    /// The functions of the package.
    own: &'s BTreeSet<ir::SymbolId>,
    cycle: &'s BTreeSet<ir::SymbolId>,
    /// The names of the body, with the range of an integer that never changes.
    names: Vec<(String, Option<Range>)>,
    /// What the `requires` clauses say about the parameters.
    ranges: BTreeMap<String, Range>,
    wanted: Wanted,
    found: Vec<Found>,
}

impl<'p> Finder<'_, 'p> {
    fn add(
        &mut self,
        (kind, check): (Kind, Check),
        detail: &'static str,
        span: Span,
        question: Question,
    ) {
        self.found.push(Found {
            kind,
            detail,
            span,
            questions: vec![question],
            condition: String::new(),
            is_without_check: false,
            step: None,
            check: Some(check),
            check_at: span,
        });
    }

    /// Adds a clause with two questions.
    fn add_clause(&mut self, detail: &'static str, clause: &ir::Expr, questions: [Question; 2]) {
        let condition = match detail {
            "measure" => format!(
                "{} is 0 or more and gets smaller in each pass",
                text::expr(clause)
            ),
            _ => text::expr(clause),
        };
        self.found.push(Found {
            kind: Kind::Invariant,
            detail,
            span: clause.span,
            questions: questions.to_vec(),
            condition,
            is_without_check: false,
            step: None,
            check: Some(Check::Clause),
            check_at: clause.span,
        });
    }

    fn function(&mut self, func: &'p ir::Function) {
        let inherited = self.program.inherited_contracts.get(&func.symbol);
        for (index, clause) in func.ensures_clauses().into_iter().enumerate() {
            let is_from_other_file =
                inherited.is_some_and(|it| it.is_from_other_file && index < it.ensures_count);
            let span = match is_from_other_file {
                true => head_of(func),
                false => clause.span,
            };
            self.found.push(Found {
                kind: Kind::Ensures,
                detail: "",
                span,
                // Nothing proves what C code returns, so its clause stays open.
                questions: match func.is_extern {
                    true => Vec::new(),
                    false => vec![Question::Ensured(clause.node)],
                },
                condition: text::expr(clause),
                is_without_check: prove_ensures(func, clause, self.program).is_proved(),
                step: None,
                check: Some(Check::Clause),
                check_at: span,
            });
        }
        self.block(&func.body);
    }

    fn block(&mut self, block: &'p ir::Block) {
        let depth = self.names.len();
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        block.tail.iter().for_each(|tail| self.expr(tail));
        self.names.truncate(depth);
    }

    fn stmt(&mut self, stmt: &'p ir::Stmt) {
        match stmt {
            ir::Stmt::Let {
                name,
                expr,
                mutable,
                ..
            } => {
                if name.starts_with(PLACE_INDEX_BINDING_PREFIX) {
                    self.wanted.stored.insert(name.clone(), text::expr(expr));
                }
                // The measure is a clause.
                if !is_measure(name) {
                    self.expr(expr);
                }
                let kind = self.scope.integer_type(expr).filter(|_| !*mutable);
                let range = kind.and_then(|kind| self.range(expr, kind));
                self.names.push((name.clone(), range));
            }
            ir::Stmt::Expr { expr, .. } | ir::Stmt::Assert { expr, .. } => self.expr(expr),
            ir::Stmt::Return { expr, .. } => expr.iter().for_each(|expr| self.expr(expr)),
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                span,
            } => {
                if let (Some(op), Some(kind)) = (op, self.scope.integer_type(expr)) {
                    let own = path.is_empty().then(|| self.name_range(target, kind));
                    let own = own.flatten().or_else(|| type_range(kind));
                    let place = ir::render_place(target, path);
                    let operands = (own, place, expr);
                    self.operation(*op, *span, Operation::Change(expr.node), kind, operands);
                }
                for (depth, step) in path.iter().enumerate() {
                    if let ir::PlaceProjection::Index { span: index, .. } = step {
                        let question = Question::Stored(expr.node, depth);
                        self.add((Kind::Index, Check::Index), "assignment", *span, question);
                        if let Some(found) = self.found.last_mut() {
                            found.check_at = *index;
                        }
                    }
                }
                self.changed(path, Operation::Change(expr.node), *span);
                self.expr(expr);
            }
        }
    }

    /// A change at `path` is a change of the structs around it. The program checks the
    /// invariants of those that have one again.
    fn changed(&mut self, path: &[ir::PlaceProjection], change: Operation, span: Span) {
        let has_invariant = path.iter().any(|step| match step {
            // The type of a struct is not always known here, but the name of its field is.
            ir::PlaceProjection::Field { name, .. } => self.scope.has_invariant_with_field(name),
            ir::PlaceProjection::Index { .. } => false,
        });
        if has_invariant {
            self.wanted.changes.insert(change);
            self.found.push(Found {
                kind: Kind::Invariant,
                detail: "changed field",
                span,
                questions: vec![Question::Kept(change)],
                condition: "the invariant of the struct is true after the change".to_string(),
                is_without_check: false,
                step: None,
                check: Some(Check::Change),
                check_at: span,
            });
        }
    }

    fn name_range(&self, name: &str, kind: IntKind) -> Option<Range> {
        let own = self.names.iter().rev().find(|(it, _)| it == name);
        let known = match own {
            Some((_, range)) => *range,
            None => self.ranges.get(name).copied(),
        };
        overflow_facts::name_range(kind.signed, u32::from(kind.bits), known.iter())
    }

    fn place_range(&self, place: &ir::Expr) -> Option<Range> {
        match &place.kind {
            ir::ExprKind::Var(name) => self.name_range(name, self.scope.integer_type(place)?),
            _ => overflow_facts::allowed_range(self.program.allowed_at.get(&place.node)?),
        }
    }

    /// The range of `expr` that the code generator knows too.
    fn range(&self, expr: &ir::Expr, kind: IntKind) -> Option<Range> {
        let place_range = |place: &ir::Expr| self.place_range(place);
        Some(overflow_facts::expr_range(
            expr,
            type_range(kind)?,
            &place_range,
        ))
    }

    /// `lhs op rhs`, where `lhs` has a range and a text.
    fn operation(
        &mut self,
        op: BinOp,
        span: Span,
        operation: Operation,
        kind: IntKind,
        (lhs, lhs_text, rhs): (Option<Range>, String, &ir::Expr),
    ) {
        let place_range = |place: &ir::Expr| self.place_range(place);
        let rhs_text = text::expr(rhs);
        let (what, condition, is_without_check) = match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul => {
                let ranges = lhs.zip(self.range(rhs, kind)).zip(type_range(kind));
                let fits = ranges.is_some_and(|((lhs, rhs), ty)| {
                    overflow_facts::proves_binary(op, lhs, rhs, ty)
                });
                let symbol = crate::const_eval::binary_op_symbol(op);
                let condition = format!(
                    "{lhs_text} {symbol} {rhs_text} fits into {}",
                    kind.type_name()
                );
                (Kind::Overflow, condition, fits)
            }
            BinOp::Div | BinOp::Mod => (Kind::Division, format!("{rhs_text} != 0"), false),
            _ if op.is_shift() => {
                let (signed, bits) = (kind.signed, u32::from(kind.bits));
                let fits = overflow_facts::proves_shift_amount(rhs, signed, bits, &place_range);
                (Kind::Shift, format!("{rhs_text} is in 0..{bits}"), fits)
            }
            _ => return,
        };
        self.wanted.operations.insert(operation, Some(kind));
        let is_step = matches!(op, BinOp::Add | BinOp::Sub) && kind.bits <= MAX_BITS_OF_STEP;
        self.found.push(Found {
            step: is_step.then_some((operation, op, kind)),
            kind: what,
            detail: "",
            span,
            questions: vec![Question::Divisor(operation), Question::Fits(operation)],
            condition,
            is_without_check,
            check: Some(Check::Operation),
            check_at: span,
        });
    }

    fn expr(&mut self, expr: &'p ir::Expr) {
        if self.lookup(expr) {
            return;
        }
        match &expr.kind {
            ir::ExprKind::Binary { op, lhs, rhs } => {
                if let Some(kind) = self.scope.integer_type(expr) {
                    let operands = (self.range(lhs, kind), text::expr(lhs), rhs.as_ref());
                    let operation = Operation::Value(expr.node);
                    self.operation(*op, expr.span, operation, kind, operands);
                }
            }
            ir::ExprKind::Unary {
                op: UnaryOp::Neg,
                expr: positive,
            } if !matches!(positive.kind, ir::ExprKind::Int(..)) => {
                if let Some(kind) = self.scope.integer_type(expr) {
                    let zero = Some(Range::new(0, 0));
                    let operands = (zero, "0".to_string(), positive.as_ref());
                    let operation = Operation::Value(expr.node);
                    self.operation(BinOp::Sub, expr.span, operation, kind, operands);
                    if let Some(found) = self.found.last_mut() {
                        found.step = None;
                    }
                }
            }
            ir::ExprKind::StructInit { name, .. } => {
                if let Some(def) = self.scope.struct_with_invariant(name) {
                    let detail = match def.shape.is_one_value() {
                        true => "condition of a type",
                        false => "new value",
                    };
                    let question = Question::Made(expr.node);
                    self.add((Kind::Invariant, Check::Call), detail, expr.span, question);
                    let clause = def.invariant.as_ref().map(text::expr);
                    if let (Some(found), Some(clause)) = (self.found.last_mut(), clause) {
                        found.condition = text::in_type(def, clause);
                    }
                }
            }
            ir::ExprKind::While { cond, body, .. } => {
                let (invariants, cond) = condition(cond);
                for clause in invariants {
                    let questions = [Question::Start(clause.node), Question::Again(clause.node)];
                    self.add_clause("loop", clause, questions);
                }
                if let Some(measure) = measure(body) {
                    let node = measure.value.node;
                    let questions = [Question::Bounded(node), Question::Smaller(node)];
                    self.add_clause("measure", measure.value, questions);
                }
                self.expr(cond);
                self.block(body);
                return;
            }
            ir::ExprKind::Closure { params, body, .. } => {
                let depth = self.names.len();
                let params = params.iter().map(|param| (param.name.clone(), None));
                self.names.extend(params);
                self.block(body);
                self.names.truncate(depth);
                return;
            }
            ir::ExprKind::Match { expr, arms } => {
                self.expr(expr);
                for arm in arms {
                    let depth = self.names.len();
                    names_of_pattern(&arm.pattern, &mut self.names);
                    arm.guard.iter().for_each(|guard| self.expr(guard));
                    self.expr(&arm.body);
                    self.names.truncate(depth);
                }
                return;
            }
            ir::ExprKind::Call {
                callee,
                symbol,
                args,
                ..
            } => self.call(expr, callee, *symbol, args),
            ir::ExprKind::Var(_) => {
                let symbol = self.program.value_symbols.get(&expr.node).copied();
                if let Some(symbol) = symbol.filter(|symbol| (self.has_requires)(*symbol)) {
                    // Whoever calls the value does not know its clauses.
                    self.found.push(Found {
                        kind: Kind::Requires,
                        detail: "function value",
                        span: expr.span,
                        questions: Vec::new(),
                        condition: self.clauses_of(symbol),
                        is_without_check: false,
                        step: None,
                        check: None,
                        check_at: expr.span,
                    });
                }
            }
            _ => {}
        }
        for_each_child(expr, &mut |child| match child {
            Child::Expr(expr) => self.expr(expr),
            Child::Block(block) => self.block(block),
        });
    }

    fn clauses_of(&self, symbol: ir::SymbolId) -> String {
        let func = self.scope.function(symbol);
        let clauses = func.map(ir::Function::requires_clauses).unwrap_or_default();
        let clauses = clauses.into_iter().map(text::expr).collect::<Vec<_>>();
        clauses.join(" && ")
    }

    fn call(
        &mut self,
        expr: &'p ir::Expr,
        name: &'p ir::Expr,
        symbol: Option<ir::SymbolId>,
        args: &'p [ir::Expr],
    ) {
        if self.always_panics(name, symbol) {
            self.wanted.panics.insert(expr.node);
            // The program names the place of the message.
            let span = args.first().map_or(expr.span, |arg| arg.span);
            self.add(
                (Kind::Panic, Check::Panic),
                "",
                span,
                Question::Reached(expr.node),
            );
            if let Some(found) = self.found.last_mut() {
                found.condition = "the program never gets here".to_string();
            }
            return;
        }
        let symbol = symbol.or_else(|| self.program.dyn_calls.get(&expr.node).copied());
        if let Some(symbol) = symbol {
            if self.is_panic_of_others(symbol) {
                self.found.push(Found {
                    kind: Kind::Panic,
                    detail: "call",
                    span: expr.span,
                    questions: Vec::new(),
                    condition: "the called function does not panic".to_string(),
                    is_without_check: false,
                    step: None,
                    check: None,
                    check_at: expr.span,
                });
            }
            if (self.has_requires)(symbol) {
                let operation = Operation::Checked(expr.node);
                self.wanted.operations.insert(operation, None);
                let question = Question::Met(expr.node);
                self.add((Kind::Requires, Check::Call), "", expr.span, question);
                let condition = self.clauses_of(symbol);
                let callee = self.scope.function(symbol);
                if let Some(found) = self.found.last_mut() {
                    found.condition = condition;
                    // An `async` function runs its checks when somebody awaits it.
                    if callee.is_some_and(|callee| callee.is_async) {
                        found.check = None;
                    }
                }
            }
            if self.cycle.contains(&symbol) {
                self.found.push(Found {
                    kind: Kind::Invariant,
                    detail: "measure of a call",
                    span: expr.span,
                    questions: vec![Question::Call(expr.node)],
                    condition: "the measure is 0 or more, and smaller in this call".to_string(),
                    is_without_check: false,
                    step: None,
                    check: Some(Check::Measure(symbol)),
                    check_at: expr.span,
                });
            }
        }
        // A method that changes its receiver changes the structs around it.
        if let ir::ExprKind::FieldAccess { base, .. } = &name.kind {
            let callee = symbol.and_then(|symbol| self.scope.function(symbol));
            let changes = callee.is_some_and(|callee| {
                let receiver = callee.params.first();
                receiver.is_some_and(|it| it.mutable_receiver)
            });
            if changes {
                let around = ir::fields_around(base).map(|(_, field)| ir::PlaceProjection::Field {
                    name: field.to_string(),
                    span: expr.span,
                });
                let around = around.collect::<Vec<_>>();
                self.changed(&around, Operation::Value(expr.node), expr.span);
            }
        }
    }

    /// Whether the function is not from the package, and says with the effect `panic` that it
    /// can stop the program, like `assert`.
    fn is_panic_of_others(&self, symbol: ir::SymbolId) -> bool {
        let callee = self.scope.function(symbol);
        let has_effect =
            |callee: &ir::Function| callee.effects.iter().any(|effect| effect == "panic");
        !self.own.contains(&symbol) && callee.is_some_and(has_effect)
    }

    /// Whether `name` is `panic`, `unreachable` or `io.panic`.
    fn always_panics(&self, name: &ir::Expr, symbol: Option<ir::SymbolId>) -> bool {
        const OF_STD: &str = "aic_io_panic_intrinsic";
        match (&name.kind, symbol.and_then(|it| self.scope.function(it))) {
            (ir::ExprKind::Var(name), None) => {
                name == "panic" || name == crate::typecheck::UNREACHABLE_BUILTIN || name == OF_STD
            }
            (_, Some(callee)) => {
                let is_panic = |expr: &ir::Expr| {
                    matches!(&expr.kind, ir::ExprKind::Call { callee, .. }
                        if matches!(&callee.kind, ir::ExprKind::Var(name) if name == OF_STD))
                };
                let body = &callee.body;
                let first = match body.stmts.first() {
                    Some(ir::Stmt::Expr { expr, .. }) => Some(expr),
                    None => body.tail.as_deref(),
                    _ => None,
                };
                callee.name == OF_STD || callee.name == "panic" && first.is_some_and(is_panic)
            }
            _ => false,
        }
    }

    /// Whether `expr` is an index or a slice. Then its parts are done too.
    fn lookup(&mut self, expr: &'p ir::Expr) -> bool {
        if let Some((list, index)) = ir::element_access(expr) {
            let form = LookupForm::Element;
            self.index(expr, expr.node, form, "element", &[list, index]);
            return true;
        }
        let ir::ExprKind::Match { expr: call, arms } = &expr.kind else {
            return false;
        };
        let is_lookup = arms.first().is_some_and(
            |arm| matches!(&arm.body.kind, ir::ExprKind::Var(name) if name == INDEX_VALUE_BINDING),
        );
        let ir::ExprKind::Call { args, symbol, .. } = &call.kind else {
            return false;
        };
        if !is_lookup {
            return false;
        }
        let callee = symbol.and_then(|symbol| self.scope.function(symbol));
        let ty = callee.and_then(|callee| self.scope.type_name(callee.params.first()?.ty));
        let ty = ty.unwrap_or_default().trim_start_matches("Ref[");
        let is_text = ty.starts_with("String");
        let is_list = ty.starts_with("Vec[") || ty.starts_with("Bytes");
        match args.as_slice() {
            [list, start, end, inclusive] => {
                let end = match &end.kind {
                    ir::ExprKind::Call { args, .. } => args.first(),
                    _ => None,
                };
                let form = match is_list {
                    true => LookupForm::Slice {
                        has_end: end.is_some(),
                        is_inclusive: matches!(inclusive.kind, ir::ExprKind::Bool(true)),
                    },
                    false => LookupForm::Other,
                };
                let parts = [list, start].into_iter();
                let parts = parts.chain(end).collect::<Vec<_>>();
                let detail = if is_text { "slice of a text" } else { "slice" };
                self.index(expr, call.node, form, detail, &parts);
            }
            [list, index] => {
                let is_range = callee.is_some_and(|callee| callee.name.starts_with("slice_"));
                let (form, detail) = match (is_range, is_list) {
                    (true, _) => (LookupForm::Other, "slice with a range value"),
                    (false, true) => (LookupForm::Element, "element"),
                    (false, false) if is_text => (LookupForm::Character, "character of a text"),
                    (false, false) => (LookupForm::Other, "map key"),
                };
                self.index(expr, call.node, form, detail, &[list, index]);
            }
            _ => return false,
        }
        true
    }

    fn index(
        &mut self,
        expr: &'p ir::Expr,
        call: ir::NodeId,
        form: LookupForm,
        detail: &'static str,
        parts: &[&'p ir::Expr],
    ) {
        let place = expr.node;
        self.wanted.lookups.insert(call, Lookup { place, form });
        let what = (Kind::Index, Check::Index);
        self.add(what, detail, expr.span, Question::Inside(place));
        let texts = parts.iter().map(|it| text::expr(it)).collect::<Vec<_>>();
        if let (Some(found), Some(list)) = (self.found.last_mut(), texts.first()) {
            found.condition = match (detail, texts.get(1)) {
                ("map key", Some(key)) => format!("{list} has the key {key}"),
                (_, Some(index)) => format!("{index} is inside of {list}"),
                _ => String::new(),
            };
        }
        parts.iter().for_each(|part| self.expr(part));
    }
}

fn type_range(kind: IntKind) -> Option<Range> {
    overflow_facts::type_range(kind.signed, u32::from(kind.bits))
}

/// Adds the names that `pattern` binds.
pub(super) fn names_of_pattern(pattern: &ir::Pattern, names: &mut Vec<(String, Option<Range>)>) {
    match &pattern.kind {
        ir::PatternKind::Var(name) => names.push((name.clone(), None)),
        ir::PatternKind::Binding { name, pattern } => {
            names.push((name.clone(), None));
            names_of_pattern(pattern, names);
        }
        ir::PatternKind::Variant { args, .. } | ir::PatternKind::Or { patterns: args } => {
            args.iter().for_each(|it| names_of_pattern(it, names));
        }
        ir::PatternKind::Struct { fields, .. } => {
            let patterns = fields.iter().map(|field| &field.pattern);
            patterns.for_each(|it| names_of_pattern(it, names));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fmt::Write;

    use super::{with_open_places, State, WALKS_FOR_STEPS};
    use crate::contracts::linear::FACT_VISITS;
    use crate::driver::run_frontend;
    use crate::ir;

    /// How many steps of the function `f` each of the lists of walks proves, and with how much
    /// work.
    fn steps_and_work(source: &str, walks: &[&[(usize, usize)]]) -> Vec<(usize, usize)> {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("test.liy");
        std::fs::write(&file, source).expect("write source");
        let front = run_frontend(&file).expect("frontend");
        let errors = front.diagnostics.iter().filter(|it| it.is_error());
        let errors = errors.map(|it| &it.message).collect::<Vec<_>>();
        assert!(errors.is_empty(), "{errors:#?}");
        let functions = front.ir.items.iter().flat_map(ir::Item::functions);
        let func = functions.filter(|func| func.name == "f");
        with_open_places(&front.ir, &BTreeSet::new(), func, |scope, open| {
            let found = walks.iter().map(|walks| open[0].shown_by(walks, scope));
            found.map(|(shown, work)| (shown.len(), work)).collect()
        })
    }

    /// A function with `count` branches one after the other, which change numbers that depend
    /// on each other. The steps in the loop at the end have a proof.
    fn with_branches(count: usize) -> String {
        let mut body = String::new();
        for k in 0..count {
            let (a, b) = (k % 5, (k + 2) % 5);
            writeln!(
                body,
                "    if items.len > {k} {{ x{a} = x{b} % 100 + 1; }} else {{ x{b} = x{a} % 50 + 2; }};"
            )
            .expect("write");
        }
        let names = (0..5).map(|k| format!("    let mut x{k} = items.len % 7;\n"));
        format!(
            "import std.vec;\nfn f(items: Vec[Int]) -> Int {{\n{}{body}    let mut i = 0;\n    \
             while i < items.len {{ i += 1; }};\n    x0 % 9 + x1 % 9 + i % 9\n}}\n\
             fn main() -> Int {{ f([1, 2, 3]) }}\n",
            names.collect::<String>()
        )
    }

    /// Before, one walk with 24 ways did everything (defect 220). A build does this for each
    /// function, so the work has to stay small when a function has many branches.
    #[test]
    fn many_branches_need_little_work() {
        let all_ways: &[(usize, usize)] = &[(24, 3_000_000)];
        let found = steps_and_work(&with_branches(120), &[&WALKS_FOR_STEPS, all_ways]);
        let [(steps, work), (steps_before, work_before)] = found[..] else {
            panic!("two results");
        };
        assert!(steps >= steps_before && steps > 0, "{found:?}");
        assert!(work * 5 < work_before, "{found:?}");
        // The number of facts grows with the branches too, but the number of ways does not.
        let double = steps_and_work(&with_branches(240), &[&WALKS_FOR_STEPS]);
        assert!(double[0].1 < 4 * work, "{double:?} after {found:?}");
    }

    /// Each call can give the sum a new atom. Looking through the bounds of all earlier
    /// atoms for each new bound made both reports take minutes (#764).
    #[test]
    fn a_long_sum_of_calls_has_bounded_work_in_the_reports() {
        let mut source = "fn f0(x: Int) -> Int { if x > 0 { 0 } else { x } }\n".to_string();
        for i in 0..5 {
            let calls = vec![format!("f{i}(x)"); 120].join(" + ");
            writeln!(source, "fn f{}(x: Int) -> Int {{ {calls} }}", i + 1).unwrap();
        }
        source.push_str("fn main() -> Int { 0 }\n");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.liy");
        std::fs::write(&path, source).unwrap();
        let front = run_frontend(&path).unwrap();
        assert!(!front.diagnostics.iter().any(|it| it.is_error()));
        let functions = front.ir.items.iter().flat_map(ir::Item::functions);
        let sums =
            functions.filter(|func| matches!(func.name.as_str(), "f1" | "f2" | "f3" | "f4" | "f5"));
        with_open_places(&front.ir, &BTreeSet::new(), sums, |scope, open| {
            assert_eq!(open.len(), 5);
            for function in open {
                FACT_VISITS.set(0);
                let report = function.answered(scope);
                let visits = FACT_VISITS.get();
                println!("{}: {visits} fact visits", function.func.name);
                assert!(!report.is_cut);
                assert_eq!(report.places.len(), 119);
                for place in &report.places {
                    assert_eq!(place.state, State::Open);
                    assert_eq!(place.has_check, Some(true));
                }
                assert!(visits < 100_000_000, "{}: {visits}", function.func.name);
            }
        });
    }
}
