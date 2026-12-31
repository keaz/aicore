//! What `z3` says about the operations that the compiler does not prove (`liyana check --solver`).
//!
//! `liyana check --show-checks` lists these operations. Here each of them gets one of two notes:
//!
//! - `E4029`: arguments with which the program stops there. A run has confirmed them.
//! - `E4005`: `z3` proves that the program never stops there. When an `ensures` clause of a
//!   called function is enough for the compiler to prove it too, the note proposes the clause.
//!
//! Both are notes, so the compiler accepts the same programs with and without `z3`. A proposal
//! is a text for the programmer: the compiler proves the clause in each build again.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::places::{places_of, Kind, PlacesOfFunction, State};
use super::solver::evaluate::{Stopped, Value};
use super::solver::limits::Limit;
use super::solver::operations::{Asker, OpenOperation, Verdict};
use super::trial::{reason_of, shown_arguments};
use super::{head_of, no_solver_error, solver, with_place};
use crate::ast::decode_internal_const;
use crate::checks::{functions_with_places, one_line};
use crate::diagnostics::{Confidence, Diagnostic, Severity, SuggestedFix, TriedCall};
use crate::driver::{
    has_errors, run_frontend_with_sources, sort_diagnostics, FrontendOptions, FrontendOutput,
};
use crate::ir;
use crate::ownership::visit_block;
use crate::package_loader::{source_text, ON_DISK};
use crate::project_root::package_cache_root;
use crate::span::Span;
use crate::suggest_contracts::sources_with;

/// The most called functions that a proposal is about.
const MAX_CALLEES: usize = 8;
/// How often one check compiles the program with other clauses.
const MAX_COMPILES: usize = 100;

/// Asks `z3` about the open operations in the package of the entry file. `front` has no
/// errors. Without `z3` there is an error already, and no note.
pub fn ask_about_operations(
    front: &mut FrontendOutput,
    options: FrontendOptions,
) -> anyhow::Result<()> {
    if has_errors(&front.diagnostics) {
        return Ok(());
    }
    let notes = notes_about(front, options)?;
    front.diagnostics.extend(notes);
    sort_diagnostics(&mut front.diagnostics);
    Ok(())
}

fn notes_about(
    front: &FrontendOutput,
    options: FrontendOptions,
) -> anyhow::Result<Vec<Diagnostic>> {
    let (functions, _) = functions_with_places(front);
    let items = functions.iter().map(|(func, item)| (func.symbol, *item));
    let items = items.collect::<BTreeMap<_, _>>();
    let by_symbol = functions.iter().map(|(func, _)| (func.symbol, *func));
    let by_symbol = by_symbol.collect::<BTreeMap<_, _>>();
    let own = functions.iter().map(|(func, _)| func.symbol).collect();
    let found = places_of(&front.ir, &own, functions.iter().map(|(func, _)| *func));
    let mut operations = Vec::new();
    // The operation in the source, which can be larger than the place in the message.
    let mut spans = Vec::new();
    for PlacesOfFunction {
        function, places, ..
    } in &found
    {
        for place in places {
            let is_operation = matches!(
                place.kind,
                Kind::Overflow | Kind::Division | Kind::Shift | Kind::Index
            );
            let check = place.check.filter(|_| place.state == State::Open);
            if let (true, Some((_, span))) = (is_operation, check) {
                operations.push(OpenOperation {
                    func: by_symbol[function],
                    kind: place.kind,
                    span,
                });
                spans.push(place.span);
            }
        }
    }
    if operations.is_empty() {
        return Ok(Vec::new());
    }
    let answers = package_cache_root(Path::new(&front.file)).map(|cache| cache.join("solver"));
    let asker = Asker::new(&front.ir, &front.typecheck, answers);
    let asked = asker.and_then(|asker| Ok((asker.verdicts(&operations)?, asker)));
    let (verdicts, asker) = match asked {
        Ok(asked) => asked,
        Err(message) => return Ok(vec![no_solver_error(&message, &front.file)]),
    };
    let mut proposals = Proposals {
        front,
        options,
        asker: &asker,
        functions: &by_symbol,
        items: &items,
        open: OpenPlaces::of(&found, |function| front.file_of_item(items[&function])),
        limits: BTreeMap::new(),
        compiles: 0,
    };
    let mut notes = Vec::new();
    for ((operation, span), verdict) in operations.iter().zip(spans).zip(verdicts) {
        let file = front.file_of_item(items[&operation.func.symbol]);
        match verdict {
            Verdict::Open => {}
            Verdict::Stops { args, stopped } => {
                notes.push(stopping_note(operation, file, span, &args, &stopped));
            }
            Verdict::Proved => {
                let proposal = proposals.for_operation(operation, file, span)?;
                notes.push(proved_note(file, span, &proposal));
            }
        }
    }
    Ok(notes)
}

/// Arguments that stop the program.
fn stopping_note(
    operation: &OpenOperation,
    file: &str,
    span: Span,
    args: &[Value],
    stopped: &Stopped,
) -> Diagnostic {
    let name = &operation.func.name;
    let reason = reason_of(stopped);
    let arguments = shown_arguments(operation.func, args);
    let shown = arguments.iter();
    let shown = shown.map(|it| (it.name.clone(), it.value.clone()));
    let shown = shown.collect::<Vec<_>>();
    let message = match shown.is_empty() {
        true => format!("'{name}' stops the program here: {reason}"),
        false => format!(
            "'{name}' stops the program here for {}: {reason}",
            solver::list(&shown)
        ),
    };
    let other = match operation.kind {
        Kind::Index => ", or take the element with `get`, which returns an `Option`",
        Kind::Overflow => ", or use a method such as `checked_add`, which returns an `Option`",
        _ => ", or test the value before",
    };
    let help = format!(
        "limit the values where they come in, with a `requires` clause or a type with a \
         condition{other}"
    );
    let mut note = Diagnostic::error("E4029", message, file, span).with_help(help);
    note.severity = Severity::Note;
    note.tried_call = Some(Box::new(TriedCall {
        function: crate::diagnostics::shown_text(name.clone()),
        arguments,
        result: None,
        reason: Some(reason),
    }));
    note
}

/// The program never stops there, and only `z3` knows it.
fn proved_note(file: &str, span: Span, proposal: &[Clause]) -> Diagnostic {
    let text = source_text(&ON_DISK, file).unwrap_or_default();
    let operation = one_line(text.get(span.start..span.end).unwrap_or_default());
    let message = format!(
        "`{operation}` never stops the program; the solver proved it, the compiler does not, \
         and the check at run time stays"
    );
    let mut note = Diagnostic::error("E4005", message, file, span);
    note.severity = Severity::Note;
    if proposal.is_empty() {
        return note;
    }
    let written = proposal.iter().map(|it| {
        let name = &it.func.name;
        format!("`{}` to '{name}'", it.text())
    });
    let written = written.collect::<Vec<_>>().join(" and ");
    note = note.with_help(format!(
        "add {written}: then the compiler proves this place too, without `z3`"
    ));
    for clause in proposal {
        let head = head_of(clause.func);
        note = with_place(note, clause.file, head, "a clause is missing here");
        // A fix has no file of its own.
        if clause.file == file {
            note.suggested_fixes.push(SuggestedFix {
                message: format!("add `{}` to '{}'", clause.text(), clause.func.name),
                replacement: Some(format!("{} ", clause.text())),
                start: Some(clause.offset()),
                end: Some(clause.offset()),
                confidence: Confidence::Guess,
            });
        }
    }
    note
}

/// `ensures` conditions that a function does not have.
struct Clause<'p> {
    func: &'p ir::Function,
    file: &'p str,
    conditions: Vec<String>,
}

impl Clause<'_> {
    fn text(&self) -> String {
        format!("ensures {}", self.conditions.join(" && "))
    }

    /// The place for the clause, which is before the body.
    fn offset(&self) -> usize {
        self.func.body.span.start
    }
}

/// One condition for a function.
#[derive(Clone)]
struct Condition {
    function: ir::SymbolId,
    limit: Limit,
}

/// A place by its file, its start, its end and its kind.
type PlaceKey = (String, usize, usize, Kind);

/// The places that the compiler does not prove.
struct OpenPlaces(BTreeSet<PlaceKey>);

impl OpenPlaces {
    fn of<'f>(found: &[PlacesOfFunction], file_of: impl Fn(ir::SymbolId) -> &'f str) -> Self {
        let places = found.iter().flat_map(|it| {
            // A proof that relies on an invariant is not enough for a proposal.
            let is_open = |state| matches!(state, State::Open | State::WithInvariant);
            let open = it.places.iter().filter(move |it| is_open(it.state));
            open.map(|place| (it.function, place))
        });
        let keys = places.map(|(function, place)| {
            let file = file_of(function).to_string();
            (file, place.span.start, place.span.end, place.kind)
        });
        Self(keys.collect())
    }

    /// The same places after the source got `clauses`, each with its file and its place.
    fn moved(&self, clauses: &[(&str, usize, String)]) -> Self {
        let moved = |file: &str, offset: usize| {
            let before = clauses.iter();
            let before = before.filter(|(of, at, _)| *of == file && *at <= offset);
            offset + before.map(|(.., text)| text.len()).sum::<usize>()
        };
        let places = self.0.iter();
        let places = places.map(|(file, start, end, kind)| {
            // Nothing is inside of a place, so its end moves as its start does.
            let to = moved(file, *start);
            (file.clone(), to, to + (end - start), *kind)
        });
        Self(places.collect())
    }
}

/// What the compiler says about a program with new conditions.
enum Trial {
    Accepted,
    /// It does not prove these conditions, by their numbers.
    WithoutProof(BTreeSet<usize>),
    /// The place stays open, or something else is wrong.
    Refused,
}

/// Looks for the clauses that are missing.
struct Proposals<'p, 'a> {
    front: &'p FrontendOutput,
    options: FrontendOptions,
    asker: &'a Asker<'p>,
    /// The functions of the package, and the items that they are in.
    functions: &'a BTreeMap<ir::SymbolId, &'p ir::Function>,
    items: &'a BTreeMap<ir::SymbolId, usize>,
    open: OpenPlaces,
    /// The conditions for each function that `z3` knows.
    limits: BTreeMap<ir::SymbolId, Vec<Limit>>,
    compiles: usize,
}

impl<'p> Proposals<'p, '_> {
    /// The clauses with which the compiler proves `operation`, which is at `span`. Empty when
    /// there are none.
    fn for_operation(
        &mut self,
        operation: &OpenOperation<'p>,
        file: &str,
        span: Span,
    ) -> anyhow::Result<Vec<Clause<'p>>> {
        let mut conditions = Vec::new();
        for function in self.callees(operation.func) {
            let limits = match self.limits.get(&function) {
                Some(limits) => limits.clone(),
                None => {
                    let limits = self.asker.limits_of(self.functions[&function]);
                    // An operation without a proposal is still right.
                    let limits = limits.unwrap_or_default();
                    self.limits.insert(function, limits.clone());
                    limits
                }
            };
            let limits = limits.into_iter();
            conditions.extend(limits.map(|limit| Condition { function, limit }));
        }
        let place = (file.to_string(), span.start, span.end, operation.kind);
        // Without a clause that has no proof, another one can lose its proof.
        loop {
            if conditions.is_empty() {
                return Ok(Vec::new());
            }
            match self.trial(&conditions, &place)? {
                Trial::Accepted => break,
                Trial::Refused => return Ok(Vec::new()),
                Trial::WithoutProof(open) => {
                    let mut index = 0;
                    conditions.retain(|_| {
                        index += 1;
                        !open.contains(&(index - 1))
                    });
                }
            }
        }
        // The large numbers go first, because they are hard to read.
        conditions.sort_by_key(|it| std::cmp::Reverse(it.limit.number));
        // Most of them are not needed, so many go at once first.
        let mut count = conditions.len() / 2;
        while count > 0 {
            let mut index = 0;
            while index < conditions.len() && conditions.len() > 1 {
                let end = conditions.len().min(index + count);
                let mut rest = conditions.clone();
                rest.drain(index..end);
                if !rest.is_empty() && matches!(self.trial(&rest, &place)?, Trial::Accepted) {
                    conditions = rest;
                } else {
                    index = end;
                }
            }
            count /= 2;
        }
        Ok(self.clauses(&conditions))
    }

    /// The functions of the package that `func` calls, also through others.
    fn callees(&self, func: &ir::Function) -> Vec<ir::SymbolId> {
        let mut found = Vec::new();
        let mut next = 0;
        let mut from = func;
        loop {
            visit_block(&from.body, &mut |expr| {
                let ir::ExprKind::Call {
                    symbol: Some(symbol),
                    ..
                } = &expr.kind
                else {
                    return;
                };
                let callee = self.functions.get(symbol);
                let can_have_clause = callee.is_some_and(|it| {
                    let is_const = it.is_const || decode_internal_const(&it.name).is_some();
                    let has_code = !it.is_extern && !it.is_intrinsic && !it.is_async;
                    has_code && !is_const && it.generics.is_empty()
                });
                let is_new = *symbol != func.symbol && !found.contains(symbol);
                if can_have_clause && is_new && found.len() < MAX_CALLEES {
                    found.push(*symbol);
                }
            });
            let Some(symbol) = found.get(next) else {
                return found;
            };
            from = self.functions[symbol];
            next += 1;
        }
    }

    /// The conditions as one clause for each function.
    fn clauses(&self, conditions: &[Condition]) -> Vec<Clause<'p>> {
        let mut conditions = conditions.to_vec();
        // `result >= 0 && result < n`, as a reader expects it.
        conditions.sort_by(|a, b| {
            let key = |it: &Condition| (!it.limit.is_lower, it.limit.text.clone());
            key(a).cmp(&key(b))
        });
        let mut clauses: Vec<Clause> = Vec::new();
        for Condition { function, limit } in &conditions {
            let known = clauses.iter_mut().find(|it| it.func.symbol == *function);
            let text = limit.text.clone();
            match known {
                Some(clause) => clause.conditions.push(text),
                None => clauses.push(Clause {
                    func: self.functions[function],
                    file: self.front.file_of_item(self.items[function]),
                    conditions: vec![text],
                }),
            }
        }
        clauses
    }

    /// Compiles the program with `conditions`, without `z3`, and looks at `place`.
    fn trial(&mut self, conditions: &[Condition], place: &PlaceKey) -> anyhow::Result<Trial> {
        if self.compiles == MAX_COMPILES {
            return Ok(Trial::Refused);
        }
        self.compiles += 1;
        // Each condition is a clause of its own here, so that its proof has a place.
        let clauses = conditions.iter().map(|it| {
            let func = self.functions[&it.function];
            let file = self.front.file_of_item(self.items[&it.function]);
            let text = format!("ensures {} ", it.limit.text);
            (file, func.body.span.start, text)
        });
        let clauses = clauses.collect::<Vec<_>>();
        let (added, sources) = sources_with(&clauses)?;
        let path = Path::new(&self.front.file);
        let changed = run_frontend_with_sources(path, self.options, &sources)?;
        if has_errors(&changed.diagnostics) {
            return Ok(Trial::Refused);
        }
        let (functions, _) = functions_with_places(&changed);
        let items = functions.iter().map(|(func, item)| (func.symbol, *item));
        let items = items.collect::<BTreeMap<_, _>>();
        let own = functions.iter().map(|(func, _)| func.symbol).collect();
        let found = places_of(&changed.ir, &own, functions.iter().map(|(func, _)| *func));
        let open = OpenPlaces::of(&found, |function| changed.file_of_item(items[&function]));
        let before = self.open.moved(&clauses);
        let mut without_proof = BTreeSet::new();
        for (file, start, end, kind) in open.0.difference(&before.0) {
            let mut places = clauses.iter().zip(&added);
            let index = places.position(|((of, ..), (from, to))| {
                of == file && from <= start && end <= to && *kind == Kind::Ensures
            });
            match index {
                Some(index) => without_proof.insert(index),
                None => return Ok(Trial::Refused),
            };
        }
        if !without_proof.is_empty() {
            return Ok(Trial::WithoutProof(without_proof));
        }
        let place = OpenPlaces(BTreeSet::from([place.clone()])).moved(&clauses);
        Ok(match open.0.is_disjoint(&place.0) {
            true => Trial::Accepted,
            false => Trial::Refused,
        })
    }
}
