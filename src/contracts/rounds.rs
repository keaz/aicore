//! What is true in each round of a loop, and at each call of a function by itself.
//!
//! [`examine`] follows the ways through a function. On each way it knows integers as
//! sums of numbers that cannot change ([`linear`](super::linear)), and the conditions on
//! the way. A loop starts with new numbers for all that its body changes, so what is
//! true for them is true in each round. This proves, or refutes:
//!
//! - that an `invariant` is true when its loop starts and again after each round;
//! - that the measure of a loop is not negative and gets smaller in each round;
//! - that the measure of a function is not negative at a call that leads back into the
//!   function, and that the measure of the call is smaller;
//! - that an operation of a `total` function does not panic;
//! - that a constructor gets a value that fulfills the condition of its type.
//!
//! [`examine_places`] asks about all other places that can stop a program too ([`places`]).
//!
//! A value of a type with a condition fulfills it, so each read of the value inside adds
//! what the condition says ([`conditions`]).
//!
//! When it asks about all places, the walk also knows what a value of an enum has inside
//! ([`variants`]), how long the lists are that the functions of `std` give ([`lengths`]),
//! and that a condition is true after a check of it that did not stop the program. A normal
//! check does without this, and finds only simple limits of the names that a loop changes
//! ([`loops`] has the others). It would take more time, and the same program would lose
//! checks that it has.
//!
//! A clause that is not proved stays a check at run time. One that can panic itself, for
//! example because `n - i` does not fit into its type, is not proved.

mod conditions;
mod lengths;
mod loops;
mod places;
mod promises;
mod results;
mod trust;
pub(crate) use trust::has_empty_places;
mod types;
mod variants;

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::{Deref, DerefMut};
use std::rc::Rc;
use std::sync::OnceLock;

use super::calls::{all_args, functions};
use super::intervals::TypeNames;
use super::linear::{Atom, Effort, Fact as KnownFact, Facts, QuickHash, Sum};
use super::old::old_values;
use crate::ast::{decode_internal_const, is_dereference, BinOp, IntPatternValue, UnaryOp};
use crate::ast::{RangeBound, CAST_BUILTIN_PREFIX, FOR_RANGE_STEP_BUILTIN};
use crate::condition_ranges::Allowed;
use crate::const_eval::{ConstValue, IntKind};
use crate::ir;
use crate::loop_clauses::{condition, measure, Measure};
use crate::totality::{for_each_child, Child, Operation};
use loops::{Changes, Limit, Term};
pub(super) use places::{examine_places, Asked, Findings, Only, Wanted};
pub(super) use places::{Fact, Lookup, LookupForm, Note, Source};
use places::{Operand, Talk};
use promises::{Waiting, PART_FOR_WAITING};
use results::NumberMethod;
use types::{Arguments, Types};

/// More ways than this at one place become one, which knows what they have in common.
const MAX_WAYS: usize = 24;
/// The work for one function. From half of it on, one way leaves each expression. When all
/// of it is used, nothing more is proved, and much later the walk stops without any answer.
/// The functions that people write need less than a hundredth.
const MAX_EFFORT: usize = 200_000;
/// The same for a walk about all places, which a normal check does not do. It knows more, so
/// it has more to do.
const MAX_EFFORT_FOR_PLACES: usize = 3_000_000;
/// How many functions with one expression are read inside of each other.
const MAX_INLINED: usize = 4;
/// A function with more expressions than this is not read inside of its caller.
const MAX_SMALL: usize = 60;
/// The most work for reading one small function inside of its callers. After that, the walk
/// only knows its clauses. Without this limit, a function with many ways that says nothing about
/// its result takes all the work of its caller.
const MAX_EFFORT_FOR_SMALL: usize = 20_000;
/// The same for the walks of a build, which must be short.
const MAX_EFFORT_FOR_SMALL_IN_BUILD: usize = 5_000;
/// Reading a function with less work than this, like `vec_len`, does not count.
const CHEAP: usize = 100;
/// How many loops around a loop leave time to look for limits of its variables.
const MAX_SEARCHED_LOOPS: usize = 2;
/// How many times a loop is walked to find limits.
const MAX_SEARCHES: usize = 4;
/// The same for a walk about all places, which has more to try.
const MAX_SEARCHES_FOR_PLACES: usize = 6;
const LEN: &str = "len";

/// A question about a function, by the node of a clause or of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Question {
    /// The invariant is true when the loop starts.
    Start(ir::NodeId),
    /// The invariant is true again after a round.
    Again(ir::NodeId),
    /// The measure is not negative when a round starts.
    Bounded(ir::NodeId),
    /// The measure is smaller than in the round before.
    Smaller(ir::NodeId),
    /// The call has a smaller measure than the function around it, whose measure is not
    /// negative.
    Call(ir::NodeId),
    /// The divisor of an operation in a `total` function is not 0.
    Divisor(Operation),
    /// The result of an operation in a `total` function fits into its type.
    Fits(Operation),
    /// The `requires` clauses of the function that the call at this node runs are true
    /// there, and cannot panic. Only for the nodes of [`Operation::Checked`].
    Met(ir::NodeId),
    /// The literal of a struct fulfills its `invariant`, or the constructor of a type gets
    /// a value that fulfills its condition.
    Made(ir::NodeId),
    /// The index or the slice at this node is inside of the list.
    Inside(ir::NodeId),
    /// The index at this step of an assigned place is inside, by the node of the value.
    Stored(ir::NodeId, usize),
    /// The `ensures` clause is true on each way out of the function.
    Ensured(ir::NodeId),
    /// The structs around a changed place still fulfill their invariants.
    Kept(Operation),
    /// The program never gets to this `panic`.
    Reached(ir::NodeId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Answer {
    /// On each way.
    Yes,
    /// On no way.
    No,
    Unknown,
}

/// The answers for the ways that lead to a question.
#[derive(Debug, Clone, Copy, Default)]
struct Ways {
    yes: bool,
    no: bool,
    unknown: bool,
}

/// What [`examine`] found out.
#[derive(Debug, Default)]
pub(super) struct Answers(BTreeMap<Question, Ways>);

impl Answers {
    pub(super) fn to(&self, question: Question) -> Answer {
        match self.0.get(&question) {
            None | Some(Ways { unknown: true, .. }) => Answer::Unknown,
            Some(Ways { no: false, .. }) => Answer::Yes,
            Some(Ways { yes: false, .. }) => Answer::No,
            Some(_) => Answer::Unknown,
        }
    }

    /// Whether the walk saw the place of `question`, and no way gets there.
    pub(super) fn is_never_reached(&self, question: Question) -> bool {
        let ways = self.0.get(&question);
        ways.is_some_and(|ways| !ways.yes && !ways.no && !ways.unknown)
    }
}

/// The parts of a program that a function can use.
pub(super) struct Scope<'p> {
    functions: BTreeMap<ir::SymbolId, &'p ir::Function>,
    types: BTreeMap<ir::TypeId, String>,
    /// The type of each field of each struct.
    fields: BTreeMap<(&'p str, &'p str), ir::TypeId>,
    /// The constants with a name that only one has.
    constants: BTreeMap<String, Option<i128>>,
    paths: BTreeMap<ir::NodeId, i128>,
    /// The structs with an `invariant` and the types with a condition.
    with_invariant: BTreeMap<&'p str, &'p ir::StructDef>,
    /// The types with one value, and what their condition allows.
    one_value: BTreeMap<&'p str, Option<Allowed>>,
    /// Only a list of all places needs them.
    names: OnceLock<Types<'p>>,
    /// The same, see [`trust`].
    trusted: OnceLock<BTreeSet<&'p str>>,
    /// The integer types of the program by the numbers of their nodes, for a list of all
    /// places, which asks for each of them many times.
    kinds: HashMap<ir::NodeId, IntKind, QuickHash>,
    program: &'p ir::Program,
}

impl<'p> Scope<'p> {
    pub(super) fn of_program(program: &'p ir::Program) -> Self {
        let mut constants = BTreeMap::new();
        for func in functions(program) {
            if let Some(name) = decode_internal_const(&func.name) {
                let value = func.body.tail.as_deref().and_then(whole_number);
                let known = constants.entry(name.to_string());
                known.and_modify(|it| *it = None).or_insert(value);
            }
        }
        let paths = program.constant_values.iter();
        let paths = paths.filter_map(|(node, value)| match value {
            ConstValue::Int { value, .. } => Some((*node, value.to_i128()?)),
            _ => None,
        });
        let structs = program.items.iter().filter_map(|item| match item {
            ir::Item::Struct(def) => Some(def),
            _ => None,
        });
        let fields = structs.flat_map(|def| {
            let fields = def.fields.iter();
            fields.map(|field| ((def.name.as_str(), field.name.as_str()), field.ty))
        });
        let types = program.types.iter();
        let with_invariant = program.items.iter().filter_map(|item| match item {
            ir::Item::Struct(def) if def.invariant.is_some() => Some((def.name.as_str(), def)),
            _ => None,
        });
        let mut functions = functions(program)
            .map(|it| (it.symbol, it))
            .collect::<BTreeMap<_, _>>();
        // A call through a bound names the trait method. Every method behind it has the
        // contract of the trait, but it can have another body.
        for (declared, contract) in &program.trait_contracts {
            let contract = functions.get(contract).copied();
            functions.extend(contract.map(|contract| (*declared, contract)));
        }
        Self {
            with_invariant: with_invariant.collect(),
            one_value: conditions::one_value_types(program),
            functions,
            types: types.map(|def| (def.id, def.repr.clone())).collect(),
            fields: fields.collect(),
            constants,
            paths: paths.collect(),
            names: OnceLock::new(),
            trusted: OnceLock::new(),
            kinds: HashMap::default(),
            program,
        }
    }

    /// The same program with other declarations for some functions.
    pub(super) fn with(mut self, functions: &'p BTreeMap<ir::SymbolId, ir::Function>) -> Self {
        let functions = functions.iter().map(|(symbol, func)| (*symbol, func));
        self.functions.extend(functions);
        self
    }

    /// The same program, for questions about many functions.
    pub(super) fn for_places(mut self) -> Self {
        let types = &self.program.integer_types;
        self.kinds = types.iter().map(|(node, kind)| (*node, *kind)).collect();
        self
    }

    pub(super) fn function(&self, symbol: ir::SymbolId) -> Option<&'p ir::Function> {
        self.functions.get(&symbol).copied()
    }

    /// The struct `name`, when it has an invariant or is a type with a condition.
    pub(super) fn struct_with_invariant(&self, name: &str) -> Option<&'p ir::StructDef> {
        self.with_invariant.get(name).copied()
    }

    /// Whether a struct with an invariant has a field with this name.
    pub(super) fn has_invariant_with_field(&self, field: &str) -> bool {
        let mut fields = self.with_invariant.values().flat_map(|def| &def.fields);
        fields.any(|it| it.name == field)
    }

    /// The value of the constant that `expr` names.
    pub(super) fn constant(&self, expr: &ir::Expr) -> Option<i128> {
        match &expr.kind {
            ir::ExprKind::Var(name) => *self.constants.get(name)?,
            _ => None,
        }
    }

    pub(super) fn type_name(&self, id: ir::TypeId) -> Option<&str> {
        self.types.type_name(id)
    }

    /// The type of `expr`, if it is an integer.
    pub(super) fn integer_type(&self, expr: &ir::Expr) -> Option<IntKind> {
        // A later use can give a literal another type.
        if matches!(expr.kind, ir::ExprKind::Int(..)) {
            if let Some(name) = self.program.expr_type_hints.get(&expr.node) {
                return IntKind::from_type_name(name);
            }
        }
        match self.kinds.is_empty() {
            true => self.program.integer_types.get(&expr.node).copied(),
            false => self.kinds.get(&expr.node).copied(),
        }
    }
}

/// The value of a literal, also with a `-`.
pub(super) fn whole_number(expr: &ir::Expr) -> Option<i128> {
    match &expr.kind {
        ir::ExprKind::Int(value, _) => i128::try_from(*value).ok(),
        ir::ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => whole_number(expr)?.checked_neg(),
        _ => None,
    }
}

/// Answers the questions about `func`. `cycle` has the functions that can lead back to
/// it, if it has a measure. `operations` has those to answer, with their types.
pub(super) fn examine<'p>(
    scope: &Scope<'p>,
    func: &'p ir::Function,
    cycle: &BTreeSet<ir::SymbolId>,
    operations: &BTreeMap<Operation, Option<IntKind>>,
) -> Answers {
    walked(scope, func, cycle, operations, None).answers
}

fn walked<'p, 'c>(
    scope: &'c Scope<'p>,
    func: &'p ir::Function,
    cycle: &'c BTreeSet<ir::SymbolId>,
    operations: &'c BTreeMap<Operation, Option<IntKind>>,
    wanted: Option<Asked<'c>>,
) -> Walk<'p, 'c> {
    let mut changed = BTreeSet::new();
    changes_in_closures(&func.body, scope, &mut changed);
    let most_effort = match wanted {
        Some(asked) => asked
            .only
            .map_or(MAX_EFFORT_FOR_PLACES, |it| it.most_effort),
        None => MAX_EFFORT,
    };
    let mut walk = Walk {
        scope,
        cycle,
        own: measure(&func.body).map(|it| it.name),
        operations,
        atoms: Vec::new(),
        kinds: BTreeMap::new(),
        parts: ByName::new(),
        insides: ByName::new(),
        origins: BTreeMap::new(),
        guarded: BTreeSet::new(),
        variants: Vec::new(),
        promises: ByName::new(),
        waiting: Vec::new(),
        arguments: Arguments::new(),
        type_names: RefCell::default(),
        small: BTreeMap::new(),
        results: BTreeMap::new(),
        volatile: changed,
        loops: Vec::new(),
        returned: None,
        is_strict: false,
        can_panic: false,
        silent: 0,
        inlined: 0,
        claims: 0,
        done_in_claims: 0,
        effort: match wanted {
            Some(_) => Effort::focused(most_effort),
            None => Effort::new(most_effort),
        },
        effort_for_waiting: Some(Effort::focused(most_effort / PART_FOR_WAITING)),
        most_ways: wanted
            .and_then(|it| it.only)
            .map_or(MAX_WAYS, |it| it.most_ways),
        beside: 1,
        has_joined: false,
        answers: Answers::default(),
        source: Source::Parameter,
        exits: wanted.map(|_| func),
        talk: wanted.map(Talk::about),
    };
    let mut way = Way::default();
    for param in &func.params {
        let value = walk.any(&mut way, scope.type_name(param.ty));
        walk.bind(&mut way, &param.name, value, param.mutable_receiver);
    }
    walk.source = Source::Other;
    if wanted.is_some() {
        // A function that no way leaves breaks no clause.
        for clause in func.ensures_clauses() {
            let question = Question::Ensured(clause.node);
            walk.answers.0.entry(question).or_default();
        }
    }
    let mut ways = vec![way];
    for clause in func.requires_clauses() {
        ways = walk.when(ways, clause, true);
    }
    for way in ways {
        for (way, value) in walk.block(way, &func.body) {
            walk.leave(&way, value);
        }
    }
    if walk.effort.is_over() {
        // The walk did not see all ways to the questions.
        walk.answers = Answers::default();
    }
    walk
}

/// The local and the fields that `a.b.c` names.
fn place(expr: &ir::Expr) -> Option<(&str, Vec<ir::PlaceProjection>)> {
    match &expr.kind {
        ir::ExprKind::Var(name) => Some((name, Vec::new())),
        ir::ExprKind::FieldAccess { base, field } => {
            let (name, mut path) = place(base)?;
            path.push(ir::PlaceProjection::Field {
                name: field.clone(),
                span: expr.span,
            });
            Some((name, path))
        }
        _ => None,
    }
}

/// What is known about a value.
#[derive(Debug, Clone, PartialEq)]
enum Known {
    /// An integer, and the type of the place with it. The type comes from a declaration
    /// or from the type checker, and never from the value: a small type fits into a place
    /// for a larger one.
    Int(Sum, Option<IntKind>),
    /// A value of another type, by its number in [`Walk::atoms`].
    Data(Atom),
    /// The result of a condition. Only a walk about all places knows it.
    Truth(bool),
    Nothing,
}

impl Known {
    fn kind(&self) -> Option<IntKind> {
        match self {
            Known::Int(_, kind) => *kind,
            _ => None,
        }
    }

    /// The value at a place where a number has the type `kind`.
    fn with_kind(self, kind: Option<IntKind>) -> Self {
        match self {
            Known::Int(sum, _) => Known::Int(sum, kind),
            value => value,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Local {
    /// `None` for a value that waits for others, such as the first argument of a call.
    name: Option<Rc<str>>,
    value: Known,
    can_change: bool,
}

/// Something for some names of each value, such as its fields.
struct ByName<T>(Vec<Vec<(Cow<'static, str>, T)>>);

impl<T> ByName<T> {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn get(&self, atom: Atom, name: &str) -> Option<&T> {
        let mut named = self.0.get(atom as usize)?.iter();
        named.find(|(it, _)| it == name).map(|(_, value)| value)
    }

    /// What is known about the names of the value `first` and all newer ones.
    fn of_all_from(&mut self, first: Atom) -> impl Iterator<Item = &mut T> {
        let values = self.0.iter_mut().skip(first as usize);
        values.flatten().map(|(_, value)| value)
    }

    fn insert(&mut self, atom: Atom, name: impl Into<Cow<'static, str>>, value: T) {
        let atom = atom as usize;
        if self.0.len() <= atom {
            self.0.resize_with(atom + 1, Vec::new);
        }
        let name = name.into();
        match self.0[atom].iter_mut().find(|(it, _)| *it == name) {
            Some((_, known)) => *known = value,
            None => self.0[atom].push((name, value)),
        }
    }
}

/// One way to a place in the function.
#[derive(Debug, Clone, Default)]
struct Way {
    locals: Locals,
    facts: Facts,
}

/// The locals of a way. Ways share them until one of them changes its own.
#[derive(Debug, Clone, Default)]
struct Locals(Rc<Vec<Local>>);

impl FromIterator<Local> for Locals {
    fn from_iter<I: IntoIterator<Item = Local>>(locals: I) -> Self {
        Self(Rc::new(locals.into_iter().collect()))
    }
}

impl PartialEq for Locals {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl Deref for Locals {
    type Target = Vec<Local>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Locals {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Rc::make_mut(&mut self.0)
    }
}

impl Way {
    fn find(&self, name: &str) -> Option<usize> {
        let is_it = |local: &Local| local.name.as_deref() == Some(name);
        self.locals.iter().rposition(is_it)
    }

    /// Keeps a value that waits for others.
    fn hold(&mut self, value: Known) {
        self.locals.push(Local {
            name: None,
            value,
            can_change: false,
        });
    }
}

/// The ways on which an expression has a value, with the value on each.
type Values<T> = Vec<(Way, T)>;

/// An operator, its type as sign and width, and both operands.
type Calculation = (u8, Option<(bool, u8)>, Sum, Sum);

struct OpenLoop<'p> {
    label: Option<&'p String>,
    /// How many locals are outside.
    depth: usize,
    breaks: Vec<(Way, Known)>,
    continues: Vec<Way>,
}

struct Walk<'p, 'c> {
    scope: &'c Scope<'p>,
    cycle: &'c BTreeSet<ir::SymbolId>,
    /// The name of the measure of the function.
    own: Option<&'p str>,
    /// The operations to look at, with the types of their operands.
    operations: &'c BTreeMap<Operation, Option<IntKind>>,
    /// The type of each value that is not an integer, and `None` for an integer.
    atoms: Vec<Option<Rc<str>>>,
    /// The types of the integers.
    kinds: BTreeMap<Atom, IntKind>,
    /// The parts of a value: they cannot change, because a change gives a new value.
    parts: ByName<Known>,
    /// The value in each variant of a value of an enum.
    insides: ByName<Known>,
    /// The value before the change of one field.
    origins: BTreeMap<Atom, (Atom, String)>,
    /// The structs that fulfill their invariant, because the program checked it.
    guarded: BTreeSet<Atom>,
    /// The names of the variants, by their numbers.
    variants: Vec<String>,
    /// What is at least 0 when a value of an enum has a variant.
    promises: ByName<Vec<KnownFact>>,
    /// The clauses that the walk reads only for a place that stays open without them. The
    /// facts of a way have the numbers of those that are true on it.
    waiting: Vec<Rc<Waiting<'p>>>,
    /// The types for the type parameters of the function that the walk reads.
    arguments: Arguments,
    /// The names of the types that the walk asked for.
    type_names: RefCell<BTreeMap<ir::TypeId, Rc<str>>>,
    /// The work that is left for each function that the walk can read inside of its callers.
    /// A function that is not small has none.
    small: BTreeMap<ir::SymbolId, usize>,
    /// The results of operations that are no sums. `n % 2` is the same number each time
    /// that the program works it out for the same `n`.
    results: BTreeMap<Calculation, Atom>,
    /// The names that a closure or a `RefMut` can change at any time.
    volatile: BTreeSet<String>,
    loops: Vec<OpenLoop<'p>>,
    /// The ways that a `return` ends in a function that the walk reads inside of another
    /// one. `None` in the function that the walk is about.
    returned: Option<Values<Known>>,
    /// Whether this is a clause. A proof takes its check away, so it has to prove too that
    /// the clause does not panic.
    is_strict: bool,
    /// Whether the clause can panic, as far as the walk knows.
    can_panic: bool,
    /// Above 0 where the answers do not count.
    silent: usize,
    inlined: usize,
    /// Above 0 in the clauses of a function that is written in C.
    claims: usize,
    /// The work for all these clauses.
    done_in_claims: usize,
    effort: Effort,
    /// The work for reading the waiting clauses, which takes nothing from `effort`. It is
    /// `None` while the walk reads them, so this does not start again inside.
    effort_for_waiting: Option<Effort>,
    /// More ways than this at one place become one.
    most_ways: usize,
    /// How many ways go through the statement that the walk is at, this one included. They
    /// come to the code after it together.
    beside: usize,
    /// Whether ways became one because there were too many of them.
    has_joined: bool,
    answers: Answers,
    /// Where the new values come from.
    source: Source,
    /// The function whose ends count, outside of its closures.
    exits: Option<&'p ir::Function>,
    /// What the walk says about open places, when it asks about all of them.
    talk: Option<Talk<'c>>,
}

impl<'p> Walk<'p, '_> {
    fn atom(&mut self, ty: Option<&str>) -> Atom {
        self.atoms.push(ty.map(Rc::from));
        let atom = (self.atoms.len() - 1) as Atom;
        if let Some(talk) = &mut self.talk {
            talk.note_source(self.source);
        }
        atom
    }

    /// What `make` gives, with values that come from `source`. The values in a function that
    /// the walk looks into come from the outer call, and so for the read of an element.
    fn from<T>(&mut self, source: Source, make: impl FnOnce(&mut Self) -> T) -> T {
        if matches!(self.source, Source::Call(_) | Source::Element) {
            return make(self);
        }
        let before = std::mem::replace(&mut self.source, source);
        let made = make(self);
        self.source = before;
        made
    }

    /// Any integer of the type `kind`.
    fn any_int(&mut self, way: &mut Way, kind: Option<IntKind>) -> Known {
        let atom = self.atom(None);
        if let Some(kind) = kind {
            self.kinds.insert(atom, kind);
        }
        self.number(way, atom, kind)
    }

    /// The integer `atom` of the type `kind`.
    fn number(&mut self, way: &mut Way, atom: Atom, kind: Option<IntKind>) -> Known {
        let sum = Sum::atom(atom);
        if let Some(kind) = kind {
            // The limits of a large type only make the facts longer.
            let above_min = sum.plus(-1, &Sum::number(kind.min()));
            if let Some(fact) = above_min.filter(|_| !kind.signed || kind.bits < 64) {
                way.facts.add(fact);
            }
            let below_max = sum.times(-1);
            let below_max = below_max.and_then(|it| it.plus(1, &Sum::number(kind.max())));
            if let Some(fact) = below_max.filter(|_| kind.bits < 64) {
                way.facts.add(fact);
            }
        }
        Known::Int(sum, kind)
    }

    /// Any value of a type.
    fn any(&mut self, way: &mut Way, ty: Option<&str>) -> Known {
        let Some(ty) = ty else {
            return Known::Nothing;
        };
        if let Some(kind) = IntKind::from_type_name(ty) {
            return self.any_int(way, Some(kind));
        }
        // It can be an integer.
        if self.talk.is_some() && self.scope.names().is_parameter(ty) {
            return Known::Nothing;
        }
        // What is behind a `RefMut` changes without a change of its name.
        match ty.contains("RefMut[") || ty.contains('?') {
            true => Known::Nothing,
            false => {
                let value = Known::Data(self.atom(Some(ty)));
                self.rely_on_invariant(way, &value, ty);
                value
            }
        }
    }

    /// Any value with the type of `value`. It can come from anywhere, so its invariant is a
    /// fact only when the walk may count on it, also when the program checked the one of
    /// `value`.
    fn any_like(&mut self, way: &mut Way, value: &Known) -> Known {
        match value {
            Known::Int(_, kind) => self.any_int(way, *kind),
            Known::Data(atom) => {
                let ty = self.atoms[*atom as usize].clone();
                self.any(way, ty.as_deref())
            }
            Known::Truth(_) => self.any(way, Some("Bool")),
            Known::Nothing => Known::Nothing,
        }
    }

    fn bind(&mut self, way: &mut Way, name: &str, value: Known, can_change: bool) {
        let value = match self.volatile.contains(name) {
            true => Known::Nothing,
            false => value,
        };
        way.locals.push(Local {
            name: Some(Rc::from(name)),
            value,
            can_change,
        });
    }

    /// Knows nothing more about the values of `names`, which a `RefMut` can change from now
    /// on.
    fn forget(&mut self, way: &mut Way, names: &BTreeSet<String>) {
        for name in names {
            if let Some(index) = way.find(name) {
                way.locals[index].value = Known::Nothing;
            }
            self.volatile.insert(name.clone());
        }
    }

    /// The field `field` of `value`.
    fn part(&mut self, way: &mut Way, value: &Known, field: &str) -> Known {
        let Known::Data(atom) = value else {
            return Known::Nothing;
        };
        let known = match (self.parts.get(*atom, field), self.origins.get(atom)) {
            (Some(part), _) => part.clone(),
            (None, Some((origin, changed))) if changed != field => {
                let origin = Known::Data(*origin);
                self.part(way, &origin, field)
            }
            _ => {
                let ty = self.atoms[*atom as usize].clone().unwrap_or_default();
                let ty = self.field_type(&ty, field);
                let is_length = field == LEN && self.has_length(*atom);
                let source = if is_length {
                    Source::Length
                } else {
                    Source::Field
                };
                self.from(source, |walk| walk.any(way, ty.as_deref()))
            }
        };
        match field == LEN {
            true => self.parts.insert(*atom, LEN, known.clone()),
            false => self.parts.insert(*atom, field.to_string(), known.clone()),
        }
        if let (Known::Int(sum, kind), true) = (&known, field == LEN) {
            if kind.is_some() && self.has_length(*atom) {
                let ty = self.atoms[*atom as usize].clone().unwrap_or_default();
                self.limit_length(way, &ty, sum);
            }
        }
        known
    }

    fn has_length(&self, atom: Atom) -> bool {
        let ty = self.atoms[atom as usize].as_deref().unwrap_or_default();
        ty == "String" || ty.starts_with("Vec[")
    }

    fn field_type(&self, ty: &str, field: &str) -> Option<String> {
        let name = ty.split('[').next().unwrap_or(ty);
        if is_dereference(field) {
            let inner = ty.strip_prefix(name)?.strip_prefix('[')?;
            return Some(inner.strip_suffix(']')?.to_string());
        }
        if (name, field) == ("String", LEN) {
            return Some("Int".to_string());
        }
        if self.talk.is_some() {
            return self.scope.type_of_field(ty, field);
        }
        let ty = self.scope.fields.get(&(name, field))?;
        self.scope.type_name(*ty).map(str::to_string)
    }

    /// `value` after the part at `path` got the value `part`.
    fn with_part(
        &mut self,
        way: &mut Way,
        value: &Known,
        path: &[ir::PlaceProjection],
        part: Known,
    ) -> Known {
        let Some((step, path)) = path.split_first() else {
            return part;
        };
        let Known::Data(atom) = value else {
            return Known::Nothing;
        };
        match step {
            ir::PlaceProjection::Field { name, .. } => {
                let inner = self.part(way, value, name);
                let inner = self.with_part(way, &inner, path, part);
                self.with_field(*atom, name, inner)
            }
            ir::PlaceProjection::Index { .. } => self.with_other_elements(way, value),
        }
    }

    /// The value `atom` after its field `name` got the value `part`.
    fn with_field(&mut self, atom: Atom, name: &str, part: Known) -> Known {
        let ty = self.atoms[atom as usize].clone();
        let changed = self.atom(ty.as_deref());
        let field = self.field_type(ty.as_deref().unwrap_or_default(), name);
        let part = part.with_kind(field.as_deref().and_then(IntKind::from_type_name));
        self.parts.insert(changed, name.to_string(), part);
        self.origins.insert(changed, (atom, name.to_string()));
        Known::Data(changed)
    }

    /// The list `value` after an element changed: there are as many as before.
    fn with_other_elements(&mut self, way: &mut Way, value: &Known) -> Known {
        let Known::Data(atom) = value else {
            return Known::Nothing;
        };
        let ty = self.atoms[*atom as usize].clone();
        let changed = self.atom(ty.as_deref());
        let length = self.part(way, value, LEN);
        self.parts.insert(changed, LEN, length);
        Known::Data(changed)
    }

    /// Keeps the number of ways small.
    fn joined(&mut self, ways: Values<Known>) -> Values<Known> {
        let is_few = ways.len() <= self.most_ways / 2 && !self.is_brief();
        if ways.len() < 2 || is_few {
            return ways;
        }
        let ways = ways.into_iter().map(|(mut way, value)| {
            way.hold(value);
            way
        });
        let ways = self.joined_ways(ways.collect()).into_iter();
        ways.map(|mut way| {
            let value = way.locals.pop();
            (way, value.map_or(Known::Nothing, |held| held.value))
        })
        .collect()
    }

    fn joined_ways(&mut self, mut ways: Vec<Way>) -> Vec<Way> {
        let most = if self.is_brief() { 1 } else { self.most_ways };
        if ways.len() > 1 && ways.len() > most / 2 {
            ways.retain(|way| !way.facts.has_conflict(&self.effort));
        }
        self.has_joined |= ways.len() > most;
        if ways.len() > most && self.talk.is_some() {
            ways = self.joined_twins(ways);
        }
        if ways.len() <= most {
            return ways;
        }
        if self.talk.is_some() {
            return self.met(ways).into_iter().collect();
        }
        let others = ways.split_off(1);
        for all in &mut ways {
            for way in &others {
                all.facts = all.facts.common(&way.facts, &self.effort);
            }
            for index in 0..all.locals.len() {
                let value = all.locals[index].value.clone();
                let values = others.iter().map(|way| &way.locals[index].value);
                let differs = values.clone().any(|other| *other != value);
                let has_type = values.clone().all(|other| self.is_alike(&value, other));
                all.locals[index].value = match (differs, has_type) {
                    (false, _) => value,
                    (true, true) => self.any_like(all, &value),
                    (true, false) => Known::Nothing,
                };
            }
        }
        ways
    }

    /// The ways without those that know the same values as another one. Many conditions say
    /// nothing that the walk understands, so both of their ways go on with the same.
    fn joined_twins(&self, ways: Vec<Way>) -> Vec<Way> {
        let mut single: Vec<Way> = Vec::new();
        for way in ways {
            self.effort.spend(1 + single.len() * way.locals.len() / 8);
            match single.iter_mut().find(|it| it.locals == way.locals) {
                Some(twin) => twin.facts = twin.facts.common(&way.facts, &self.effort),
                None => single.push(way),
            }
        }
        single
    }

    /// How far the integers `others` are below and above `value`, when all of these are
    /// numbers.
    fn distance<'v>(
        &self,
        value: &Known,
        others: impl Iterator<Item = &'v Known>,
    ) -> Option<(i128, i128)> {
        let Known::Int(first, _) = value else {
            return None;
        };
        let (mut low, mut high) = (0, 0);
        for other in others {
            let Known::Int(other, _) = other else {
                return None;
            };
            let distance = other.plus(-1, first)?.as_number()?;
            (low, high) = (low.min(distance), high.max(distance));
        }
        Some((low, high))
    }

    /// Any integer that is not further away from `value`.
    fn near(
        &mut self,
        way: &mut Way,
        value: &Known,
        (low, high): (i128, i128),
        kind: Option<IntKind>,
    ) -> Known {
        let near = self.any_int(way, kind);
        if let (Known::Int(value, _), Known::Int(near, _)) = (value, &near) {
            let distance = near.plus(-1, value);
            let above = distance
                .as_ref()
                .and_then(|it| it.plus(-1, &Sum::number(low)));
            let below = distance.and_then(|it| Sum::number(high).plus(-1, &it));
            way.facts.add_all([above, below]);
        }
        near
    }

    /// Whether both are integers, or values with one type.
    fn is_alike(&self, value: &Known, other: &Known) -> bool {
        match (value, other) {
            (Known::Int(_, kind), Known::Int(_, other)) => kind == other,
            (Known::Data(atom), Known::Data(other)) => {
                self.atoms[*atom as usize] == self.atoms[*other as usize]
            }
            _ => false,
        }
    }

    /// Whether the walk has to come to its end. From now on, one way leaves each
    /// expression.
    fn is_brief(&self) -> bool {
        self.effort.is_low()
    }

    /// Takes the first of the ways that wait for the same code. When the walk has to come
    /// to its end, all of them are one way.
    fn next_way(&mut self, waiting: &mut Vec<Way>) -> Option<Way> {
        if waiting.len() > 1 && self.is_brief() {
            *waiting = self.joined_ways(std::mem::take(waiting));
        }
        (!waiting.is_empty()).then(|| waiting.remove(0))
    }

    /// The same for ways with a value.
    fn next_value(&mut self, waiting: &mut Values<Known>) -> Option<(Way, Known)> {
        if waiting.len() > 1 && self.is_brief() {
            *waiting = self.joined(std::mem::take(waiting));
        }
        (!waiting.is_empty()).then(|| waiting.remove(0))
    }

    fn block(&mut self, way: Way, block: &'p ir::Block) -> Values<Known> {
        let depth = way.locals.len();
        let outer = self.beside;
        let mut ways = vec![way];
        for stmt in &block.stmts {
            self.beside = outer.saturating_mul(ways.len());
            let mut next = Vec::new();
            while let Some(way) = self.next_way(&mut ways) {
                next.extend(self.stmt(way, stmt));
            }
            ways = self.joined_ways(next);
        }
        self.beside = outer.saturating_mul(ways.len());
        let mut ends = Vec::new();
        while let Some(way) = self.next_way(&mut ways) {
            match &block.tail {
                Some(tail) => ends.extend(self.expr(way, tail)),
                None => ends.push((way, Known::Nothing)),
            }
        }
        self.beside = outer;
        ends.iter_mut()
            .for_each(|(way, _)| way.locals.truncate(depth));
        self.joined(ends)
    }

    fn stmt(&mut self, way: Way, stmt: &'p ir::Stmt) -> Vec<Way> {
        match stmt {
            ir::Stmt::Let {
                name,
                mutable,
                ty,
                expr,
                ..
            } => {
                let values = match self.own == Some(name.as_str()) {
                    true => self.strictly(way, expr),
                    false => self.expr(way, expr),
                };
                let ty = ty.and_then(|ty| self.type_at(ty));
                let ty = ty.as_deref();
                let bound = values.into_iter().map(|(mut way, value)| {
                    let value = match (value, ty) {
                        (Known::Nothing, _) => self.any(&mut way, ty),
                        (value, Some(ty)) => value.with_kind(IntKind::from_type_name(ty)),
                        (value, None) => value,
                    };
                    self.has_type(&value, ty);
                    self.bind(&mut way, name, value, *mutable);
                    way
                });
                bound.collect()
            }
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                ..
            } => {
                let values = self.expr(way, expr);
                let changed = values.into_iter().map(|(mut way, value)| {
                    self.assign(&mut way, target, path, *op, expr, value);
                    way
                });
                changed.collect()
            }
            ir::Stmt::Expr { expr, .. } => {
                let ends = self.expr(way, expr);
                ends.into_iter().map(|(way, _)| way).collect()
            }
            ir::Stmt::Return { expr, .. } => {
                self.leave_with(way, expr.as_ref());
                Vec::new()
            }
            ir::Stmt::Assert { expr, .. } => self.when(vec![way], expr, true),
        }
    }

    fn assign(
        &mut self,
        way: &mut Way,
        target: &str,
        path: &[ir::PlaceProjection],
        op: Option<BinOp>,
        expr: &ir::Expr,
        value: Known,
    ) {
        let Some(index) = way.find(target) else {
            return;
        };
        let root = way.locals[index].value.clone();
        self.ask_stores(way, &root, (target, path), expr.node);
        let value = match op {
            None => value,
            Some(op) => {
                let mut before = root.clone();
                for step in path {
                    before = match step {
                        ir::PlaceProjection::Field { name, .. } => self.part(way, &before, name),
                        ir::PlaceProjection::Index { .. } => Known::Nothing,
                    };
                }
                let operands = [Operand::Place(target, path), Operand::Expr(expr)];
                let operation = Operation::Change(expr.node);
                self.ask_operation(way, operation, op, [&before, &value], operands);
                let kind = before.kind();
                self.calculate(way, op, kind, before, value)
            }
        };
        let value = match path.is_empty() {
            true => value.with_kind(root.kind()),
            false => value,
        };
        let changed = self.with_part(way, &root, path, value);
        let is_volatile = self.volatile.contains(target);
        way.locals[index].value = match is_volatile {
            true => Known::Nothing,
            false => changed,
        };
        self.ask_changed(way, index, path, Operation::Change(expr.node));
    }

    /// The program leaves the function with the value of `expr`.
    fn leave_with(&mut self, way: Way, expr: Option<&'p ir::Expr>) {
        let ends = match expr {
            Some(expr) => self.expr(way, expr),
            None => vec![(way, Known::Nothing)],
        };
        ends.into_iter()
            .for_each(|(way, value)| self.end(way, value));
    }

    /// The program leaves the function with `value`.
    fn end(&mut self, way: Way, value: Known) {
        match &mut self.returned {
            Some(returned) => returned.push((way, value)),
            None => self.leave(&way, value),
        }
    }

    /// The ways of `ways` on which `cond` has the value `truth`.
    fn when(&mut self, mut ways: Vec<Way>, cond: &'p ir::Expr, truth: bool) -> Vec<Way> {
        let mut fitting = Vec::new();
        while let Some(way) = self.next_way(&mut ways) {
            let (yes, no) = self.branches(way, cond);
            fitting.extend(if truth { yes } else { no });
        }
        self.joined_ways(fitting)
    }

    /// The ways on which `cond` is true, and those on which it is false.
    fn branches(&mut self, way: Way, cond: &'p ir::Expr) -> (Vec<Way>, Vec<Way>) {
        match &cond.kind {
            ir::ExprKind::Bool(true) => (vec![way], Vec::new()),
            ir::ExprKind::Bool(false) => (Vec::new(), vec![way]),
            ir::ExprKind::Unary {
                op: UnaryOp::Not,
                expr,
            } => {
                let (yes, no) = self.branches(way, expr);
                (no, yes)
            }
            ir::ExprKind::Binary {
                op: op @ (BinOp::And | BinOp::Or),
                lhs,
                rhs,
            } => {
                let (yes, no) = self.branches(way, lhs);
                let is_and = *op == BinOp::And;
                let (mut go_on, mut done) = if is_and { (yes, no) } else { (no, yes) };
                let mut last = Vec::new();
                while let Some(way) = self.next_way(&mut go_on) {
                    let (yes, no) = self.branches(way, rhs);
                    let (same, other) = if is_and { (yes, no) } else { (no, yes) };
                    last.extend(same);
                    done.extend(other);
                }
                let (last, done) = (self.joined_ways(last), self.joined_ways(done));
                if is_and {
                    (last, done)
                } else {
                    (done, last)
                }
            }
            ir::ExprKind::Binary { op, lhs, rhs } if op.is_comparison() => {
                let mut yes = Vec::new();
                let mut no = Vec::new();
                for (way, [lhs, rhs]) in self.pairs(way, lhs, rhs) {
                    yes.push(compared(&way, *op, &lhs, &rhs, true));
                    no.push(compared(&way, *op, &lhs, &rhs, false));
                }
                (self.joined_ways(yes), self.joined_ways(no))
            }
            _ => {
                let (mut yes, mut no) = (Vec::new(), Vec::new());
                for (way, value) in self.expr(way, cond) {
                    match value {
                        Known::Truth(true) => yes.push(way),
                        Known::Truth(false) => no.push(way),
                        _ => {
                            yes.push(way.clone());
                            no.push(way);
                        }
                    }
                }
                (yes, no)
            }
        }
    }

    /// The value of the condition `cond` on each way.
    fn truths(&mut self, way: Way, cond: &'p ir::Expr) -> Values<Known> {
        let (yes, no) = self.branches(way, cond);
        let value = |truth| match self.talk {
            Some(_) => Known::Truth(truth),
            None => Known::Nothing,
        };
        let yes = yes.into_iter().map(|way| (way, value(true)));
        let no = no.into_iter().map(|way| (way, value(false)));
        yes.chain(no).collect()
    }

    /// The values of `exprs`, worked out one after the other.
    fn exprs(
        &mut self,
        way: Way,
        exprs: impl IntoIterator<Item = &'p ir::Expr>,
    ) -> Values<Vec<Known>> {
        let depth = way.locals.len();
        let mut ways = vec![way];
        for expr in exprs {
            let mut next = Vec::new();
            while let Some(way) = self.next_way(&mut ways) {
                for (mut way, value) in self.expr(way, expr) {
                    way.hold(value);
                    next.push(way);
                }
            }
            ways = self.joined_ways(next);
        }
        let ends = ways.into_iter().map(|mut way| {
            let held = way.locals.split_off(depth).into_iter();
            (way, held.map(|held| held.value).collect())
        });
        ends.collect()
    }

    /// The values of both operands.
    fn pairs(
        &mut self,
        way: Way,
        lhs: &'p ir::Expr,
        rhs: &'p ir::Expr,
    ) -> impl Iterator<Item = (Way, [Known; 2])> {
        let ends = self.exprs(way, [lhs, rhs]).into_iter();
        ends.map(|(way, values)| {
            let mut values = values.into_iter();
            let mut next = || values.next().unwrap_or(Known::Nothing);
            (way, [next(), next()])
        })
    }

    fn expr(&mut self, way: Way, expr: &'p ir::Expr) -> Values<Known> {
        self.effort.spend(1 + way.locals.len() / 32);
        if self.effort.is_over() || self.has_all_answers() {
            return Vec::new();
        }
        let kind = self.scope.integer_type(expr);
        let mut ends = self.ends(way, expr);
        for (_, value) in &mut ends {
            if let Known::Int(_, known) = value {
                *known = kind;
            }
        }
        self.joined(ends)
    }

    fn ends(&mut self, way: Way, expr: &'p ir::Expr) -> Values<Known> {
        let kind = self.scope.integer_type(expr);
        let value = match &expr.kind {
            ir::ExprKind::Int(value, _) => match i128::try_from(*value) {
                Ok(value) => Known::Int(Sum::number(value), None),
                Err(_) => Known::Nothing,
            },
            ir::ExprKind::Bool(value) if self.talk.is_some() => Known::Truth(*value),
            ir::ExprKind::String(text) if self.talk.is_some() => self.text(text),
            ir::ExprKind::TemplateLiteral { template, args } if self.talk.is_some() => {
                let texts = crate::ast::template_texts(template);
                let bytes = texts.iter().map(String::len).sum();
                if !args.is_empty() {
                    self.trap(&way);
                }
                let ends = self.exprs(way, args).into_iter();
                let ends = ends.map(|(mut way, parts)| {
                    let made = self.text_of(&mut way, bytes, &parts);
                    (way, made)
                });
                return ends.collect();
            }
            ir::ExprKind::Var(name) => match way.find(name) {
                Some(index) => way.locals[index].value.clone(),
                None => match self.scope.constants.get(name) {
                    Some(Some(value)) => Known::Int(Sum::number(*value), None),
                    _ => Known::Nothing,
                },
            },
            ir::ExprKind::FieldAccess { base, field } => {
                if let Some(value) = self.scope.paths.get(&expr.node) {
                    Known::Int(Sum::number(*value), None)
                } else {
                    let bases = self.expr(way, base).into_iter();
                    let parts = bases.map(|(mut way, value)| {
                        let part = match self.scope.program.allowed_at.get(&expr.node) {
                            Some(allowed) => self.value_inside(&mut way, base, value, allowed),
                            None => self.part(&mut way, &value, field),
                        };
                        (way, part)
                    });
                    return parts.collect();
                }
            }
            ir::ExprKind::Binary { op, .. }
                if op.is_comparison() || matches!(op, BinOp::And | BinOp::Or) =>
            {
                return self.truths(way, expr);
            }
            ir::ExprKind::Unary {
                op: UnaryOp::Not, ..
            } if self.talk.is_some() => return self.truths(way, expr),
            ir::ExprKind::Binary { op, lhs, rhs } => {
                let mut ends = Vec::new();
                let operands = [lhs, rhs].map(|expr| Operand::Expr(expr));
                for (mut way, [lhs, rhs]) in self.pairs(way, lhs, rhs) {
                    let operation = Operation::Value(expr.node);
                    self.ask_operation(&way, operation, *op, [&lhs, &rhs], operands);
                    let value = self.calculate(&mut way, *op, kind, lhs, rhs);
                    ends.push((way, value));
                }
                return ends;
            }
            ir::ExprKind::Unary {
                op: UnaryOp::Neg,
                expr: positive,
            } => {
                let zero = Known::Int(Sum::number(0), None);
                let values = self.expr(way, positive).into_iter();
                let values = values.map(|(mut way, value)| {
                    let operation = Operation::Value(expr.node);
                    let operands = [Operand::Zero, Operand::Expr(positive)];
                    self.ask_operation(&way, operation, BinOp::Sub, [&zero, &value], operands);
                    let value = self.calculate(&mut way, BinOp::Sub, kind, zero.clone(), value);
                    (way, value)
                });
                return values.collect();
            }
            ir::ExprKind::Borrow { mutable, expr } => {
                let values = self.expr(way, expr).into_iter();
                let mut changed = BTreeSet::new();
                if *mutable {
                    // Of the function itself, all of these names are known before the walk.
                    // This can be in another one that the walk reads.
                    names_in(expr, &mut changed);
                }
                let values = values.map(|(mut way, value)| {
                    self.forget(&mut way, &changed);
                    let Known::Data(atom) = value else {
                        return (way, Known::Nothing);
                    };
                    let inner = self.atoms[atom as usize].clone();
                    let (Some(inner), false) = (inner, *mutable) else {
                        return (way, Known::Nothing);
                    };
                    let reference = self.atom(Some(&format!("Ref[{inner}]")));
                    for field in [crate::ast::DEREF_FIELD, crate::ast::REFERENCE_FIELD] {
                        self.parts.insert(reference, field, Known::Data(atom));
                    }
                    (way, Known::Data(reference))
                });
                return values.collect();
            }
            ir::ExprKind::StructInit { name, fields } => {
                let values = self.exprs(way, fields.iter().map(|(_, value, _)| value));
                let values = values.into_iter().flat_map(|(mut way, values)| {
                    let made = self.atom(Some(name));
                    for ((field, _, _), value) in fields.iter().zip(values) {
                        let ty = self.field_type(name, field);
                        let value = match value {
                            Known::Nothing => self.any(&mut way, ty.as_deref()),
                            value => {
                                value.with_kind(ty.as_deref().and_then(IntKind::from_type_name))
                            }
                        };
                        self.parts.insert(made, field.clone(), value);
                    }
                    match self.scope.with_invariant.get(name.as_str()) {
                        Some(def) => self.checked(way, expr.node, def, Known::Data(made)),
                        None => vec![(way, Known::Data(made))],
                    }
                });
                return values.collect();
            }
            ir::ExprKind::Block { block } | ir::ExprKind::UnsafeBlock { block } => {
                return self.block(way, block);
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                let (yes, no) = self.branches(way, cond);
                let mut ends = Vec::new();
                for (mut ways, block) in [(yes, then_block), (no, else_block)] {
                    while let Some(way) = self.next_way(&mut ways) {
                        ends.extend(self.block(way, block));
                    }
                }
                return self.joined(ends);
            }
            ir::ExprKind::Match { expr: value, arms } => {
                return match ir::element_read(expr) {
                    Some(_) => self.from(Source::Element, |walk| walk.matched(way, value, arms)),
                    None => self.matched(way, value, arms),
                };
            }
            ir::ExprKind::While { cond, body, label } => {
                self.trap(&way);
                return self.repeat(way, Some(cond), body, label.as_ref());
            }
            ir::ExprKind::Loop { body, label } => {
                self.trap(&way);
                return self.repeat(way, None, body, label.as_ref());
            }
            ir::ExprKind::Break { expr, label } => {
                let ends = match expr {
                    Some(expr) => self.expr(way, expr),
                    None => vec![(way, Known::Nothing)],
                };
                if let Some(target) = self.target(label.as_ref()) {
                    target.breaks.extend(ends);
                }
                return Vec::new();
            }
            ir::ExprKind::Continue { label } => {
                if let Some(target) = self.target(label.as_ref()) {
                    target.continues.push(way);
                }
                return Vec::new();
            }
            ir::ExprKind::Return { expr } => {
                self.leave_with(way, expr.as_deref());
                return Vec::new();
            }
            ir::ExprKind::Try { expr } if self.talk.is_some() => {
                self.trap(&way);
                let ends = self.expr(way, expr).into_iter();
                let ends = ends.map(|(way, value)| {
                    // The `None` or the error leaves the function.
                    self.end(way.clone(), Known::Nothing);
                    self.after_try(way, &value)
                });
                return ends.collect();
            }
            ir::ExprKind::Closure { params, body, .. } => {
                self.closure(way.clone(), params, body);
                Known::Nothing
            }
            ir::ExprKind::Call {
                callee,
                args,
                symbol,
                ..
            } => return self.call(way, expr.node, callee, args, *symbol),
            _ => {
                let mut children = Vec::new();
                for_each_child(expr, &mut |child| {
                    if let Child::Expr(expr) = child {
                        children.push(expr);
                    }
                });
                if !children.is_empty() {
                    self.trap(&way);
                }
                let ends = self.exprs(way, children).into_iter();
                return ends.map(|(way, _)| (way, Known::Nothing)).collect();
            }
        };
        vec![(way, value)]
    }

    fn target(&mut self, label: Option<&String>) -> Option<&mut OpenLoop<'p>> {
        let mut loops = self.loops.iter_mut().rev();
        loops.find(|open| label.is_none() || open.label == label)
    }

    /// A closure runs at any time after this place, so its body knows only what cannot
    /// change.
    fn closure(&mut self, mut way: Way, params: &'p [ir::ClosureParam], body: &'p ir::Block) {
        for local in way.locals.iter_mut() {
            if local.can_change {
                local.value = Known::Nothing;
            }
        }
        for param in params {
            let ty = param.ty.and_then(|ty| self.type_at(ty));
            let value = self.any(&mut way, ty.as_deref());
            self.bind(&mut way, &param.name, value, false);
        }
        let loops = std::mem::take(&mut self.loops);
        let exits = self.exits.take();
        let returned = self.returned.take();
        self.block(way, body);
        self.returned = returned;
        self.exits = exits;
        self.loops = loops;
    }

    fn matched(
        &mut self,
        way: Way,
        scrutinee: &'p ir::Expr,
        arms: &'p [ir::MatchArm],
    ) -> Values<Known> {
        let mut ends = Vec::new();
        let mut values = self.expr(way, scrutinee);
        while let Some((way, value)) = self.next_value(&mut values) {
            let depth = way.locals.len();
            let mut left = vec![way];
            for arm in arms {
                let mut next = Vec::new();
                let mut taken = Vec::new();
                for way in left {
                    let (fitting, other) = self.fitting_ways(way, &arm.pattern, &value);
                    next.extend(other);
                    for mut way in fitting {
                        self.bind_pattern(&mut way, &arm.pattern, &value, true);
                        let Some(guard) = &arm.guard else {
                            taken.push(way);
                            continue;
                        };
                        let (yes, no) = self.branches(way, guard);
                        taken.extend(yes);
                        next.extend(no.into_iter().map(|mut way| {
                            way.locals.truncate(depth);
                            way
                        }));
                    }
                }
                let mut taken = self.joined_ways(taken);
                while let Some(way) = self.next_way(&mut taken) {
                    let mut results = self.expr(way, &arm.body);
                    let ways = results.iter_mut();
                    ways.for_each(|(way, _)| way.locals.truncate(depth));
                    ends.extend(results);
                }
                left = self.joined_ways(next);
            }
        }
        ends
    }

    /// The ways on which `pattern` fits `value`, and those on which it does not.
    fn fitting_ways(
        &mut self,
        way: Way,
        pattern: &ir::Pattern,
        value: &Known,
    ) -> (Vec<Way>, Vec<Way>) {
        match &pattern.kind {
            ir::PatternKind::Binding { pattern, .. } => self.fitting_ways(way, pattern, value),
            ir::PatternKind::Or { patterns } => {
                let mut fitting = Vec::new();
                let mut left = vec![way];
                for pattern in patterns {
                    let mut next = Vec::new();
                    for way in left {
                        let (yes, no) = self.fitting_ways(way, pattern, value);
                        fitting.extend(yes);
                        next.extend(no);
                    }
                    left = self.joined_ways(next);
                }
                (self.joined_ways(fitting), left)
            }
            ir::PatternKind::Struct { name, fields, .. }
                if fields.len() == 1 && self.scope.one_value.contains_key(name.as_str()) =>
            {
                let mut way = way;
                let part = self.part_of_pattern(&mut way, name, &fields[0], value, false);
                self.fitting_ways(way, &fields[0].pattern, &part)
            }
            ir::PatternKind::Variant { name, args } if self.talk.is_some() => {
                self.fitting_variant(way, name, args, value)
            }
            ir::PatternKind::Bool(expected) => match value {
                Known::Truth(value) if value == expected => (vec![way], Vec::new()),
                Known::Truth(_) => (Vec::new(), vec![way]),
                _ => (vec![way.clone()], vec![way]),
            },
            _ => fitting_ways(&way, pattern, value),
        }
    }

    /// Binds the names in `pattern`, which fits `value`. `is_only` is false in one of the
    /// patterns of an `|`, where another one can be the one that fits.
    fn bind_pattern(&mut self, way: &mut Way, pattern: &ir::Pattern, value: &Known, is_only: bool) {
        match &pattern.kind {
            ir::PatternKind::Var(name) => {
                let value = self.named(way, pattern, value);
                self.bind(way, name, value, false);
            }
            ir::PatternKind::Binding { name, pattern: of } => {
                let named = self.named(way, pattern, value);
                self.bind(way, name, named.clone(), false);
                if *value == Known::Nothing && is_only {
                    // Nobody has asked yet what the pattern says about this value.
                    let (mut fitting, _) = self.fitting_ways(way.clone(), of, &named);
                    if let (Some(fitting), true) = (fitting.pop(), fitting.is_empty()) {
                        way.facts = fitting.facts;
                    }
                }
                self.bind_pattern(way, of, &named, is_only);
            }
            ir::PatternKind::Struct { name, fields, .. } => {
                for field in fields {
                    let part = self.part_of_pattern(way, name, field, value, is_only);
                    self.bind_pattern(way, &field.pattern, &part, is_only);
                }
            }
            ir::PatternKind::Variant { name, args } => {
                for (index, pattern) in args.iter().enumerate() {
                    let part = self.part_in_variant(way, name, index, value);
                    self.bind_pattern(way, pattern, &part, is_only);
                }
            }
            // Each pattern binds the same names.
            ir::PatternKind::Or { patterns } => {
                if let Some(pattern) = patterns.first() {
                    self.bind_pattern(way, pattern, &Known::Nothing, false);
                }
            }
            _ => {}
        }
    }

    /// The value of the name that `pattern` binds to `value`: any integer of its type when
    /// nothing is known.
    fn named(&mut self, way: &mut Way, pattern: &ir::Pattern, value: &Known) -> Known {
        let kind = self.scope.program.integer_types.get(&pattern.node);
        match (value, kind) {
            (Known::Nothing, Some(kind)) => {
                self.from(Source::Pattern, |walk| walk.any_int(way, Some(*kind)))
            }
            (Known::Int(sum, None), Some(kind)) if self.talk.is_some() => {
                Known::Int(sum.clone(), Some(*kind))
            }
            _ => value.clone(),
        }
    }

    fn call(
        &mut self,
        way: Way,
        node: ir::NodeId,
        name: &'p ir::Expr,
        args: &'p [ir::Expr],
        symbol: Option<ir::SymbolId>,
    ) -> Values<Known> {
        let is_step =
            matches!(&name.kind, ir::ExprKind::Var(name) if name == FOR_RANGE_STEP_BUILTIN);
        let cast = match &name.kind {
            ir::ExprKind::Var(name) => name.strip_prefix(CAST_BUILTIN_PREFIX),
            _ => None,
        };
        let symbol = symbol.or_else(|| self.dyn_symbol(node));
        let callee = symbol.and_then(|symbol| self.scope.function(symbol));
        let all = callee.and_then(|callee| all_args(callee, name, args));
        let (Some(callee), Some(all)) = (callee, all) else {
            let variant = match symbol {
                None => self.made_variant(&way, name),
                Some(_) => None,
            };
            if let Some(variant) = variant {
                let values = self.exprs(way, args).into_iter();
                let made = values.map(|(way, values)| (way, self.with_variant(variant, values)));
                return made.collect();
            }
            let mut ends = Vec::new();
            for (way, _) in self.expr(way, name) {
                for (mut way, values) in self.exprs(way, args) {
                    if self.panics(&way, node, name) {
                        continue;
                    }
                    let args = args.iter().collect::<Vec<_>>();
                    self.ask_lookup(&mut way, node, &values, &args);
                    let value = match values.first() {
                        Some(list) if self.is_element(name) => {
                            self.trap(&way);
                            self.element_of(&mut way, list, values.get(1))
                        }
                        Some(value) if is_step => {
                            let one = Known::Int(Sum::number(1), None);
                            let kind = value.kind();
                            self.calculate(&mut way, BinOp::Add, kind, value.clone(), one)
                        }
                        // A cast keeps the number.
                        Some(value) if cast.is_some() => value
                            .clone()
                            .with_kind(cast.and_then(IntKind::from_type_name)),
                        _ if self.talk.is_some() && NumberMethod::of(name).is_some() => {
                            self.trap(&way);
                            self.result_of_method(&mut way, NumberMethod::of(name), &values)
                        }
                        _ => {
                            self.trap(&way);
                            Known::Nothing
                        }
                    };
                    self.change_receiver(&mut way, name, false);
                    ends.push((way, value));
                }
            }
            return ends;
        };
        let mut ends = Vec::new();
        for (mut way, values) in self.exprs(way, all.iter().copied()) {
            if self.panics(&way, node, name) {
                continue;
            }
            self.ask_lookup(&mut way, node, &values, &all);
            let arguments = self.arguments_of(node, callee);
            let arguments = std::mem::replace(&mut self.arguments, arguments);
            if self.cycle.contains(&callee.symbol) {
                self.answer_call(&way, node, callee, &values);
            }
            if self.is_checked(node) {
                let entry = self.enter(&way, callee, &values);
                self.answer_clauses(entry, node, &callee.requires_clauses());
            }
            for mut way in self.after_checks(way, node, symbol, callee, &values) {
                if changes_receiver(callee) {
                    self.trap(&way);
                    let is_checked =
                        self.talk.is_some() && Changes::only_fields(callee, self.scope);
                    self.change_receiver(&mut way, name, is_checked);
                    self.ask_changed_receiver(&mut way, node, name);
                    let ty = self.type_at(callee.ret_type);
                    let source = Source::Call(callee.symbol);
                    let value = self.from(source, |walk| walk.any(&mut way, ty.as_deref()));
                    ends.push((way, value));
                } else {
                    ends.extend(self.result(way, callee, values.clone()));
                }
            }
            self.arguments = arguments;
        }
        self.joined(ends)
    }

    /// The ways on which the `requires` clauses of `callee` are true: the program checks them
    /// at the start of the function, so no other way comes back from the call.
    fn after_checks(
        &mut self,
        way: Way,
        node: ir::NodeId,
        symbol: Option<ir::SymbolId>,
        callee: &'p ir::Function,
        values: &[Known],
    ) -> Vec<Way> {
        // A method behind a trait can ask for less than the trait does. An `async` function
        // starts later.
        let is_exact = symbol == Some(callee.symbol)
            && !self.scope.program.dyn_calls.contains_key(&node)
            && !self
                .scope
                .program
                .trait_contracts
                .contains_key(&callee.symbol);
        let has_checks = !callee.is_async && !callee.is_intrinsic;
        let clauses = callee.requires_clauses();
        let is_known = self.talk.is_some() && is_exact && has_checks && !clauses.is_empty();
        if !is_known || self.inlined >= MAX_INLINED || self.is_brief() {
            return vec![way];
        }
        self.silent += 1;
        self.inlined += 1;
        let mut ends = vec![self.enter(&way, callee, values)];
        for clause in clauses {
            ends = self.when(ends, clause, true);
        }
        self.silent -= 1;
        self.inlined -= 1;
        let ends = ends.into_iter().map(|end| Way {
            locals: way.locals.clone(),
            facts: end.facts,
        });
        ends.collect()
    }

    /// Forgets the value before the `.` of a method call that can change it. When `is_checked`,
    /// the program checks the invariant after each change that the method makes.
    fn change_receiver(&mut self, way: &mut Way, callee: &ir::Expr, is_checked: bool) {
        let ir::ExprKind::FieldAccess { base, .. } = &callee.kind else {
            return;
        };
        if let Some((name, path)) = place(base) {
            let Some(index) = way.find(name) else {
                return;
            };
            let root = way.locals[index].value.clone();
            let mut part = root.clone();
            for step in &path {
                if let ir::PlaceProjection::Field { name, .. } = step {
                    part = self.part(way, &part, name);
                }
            }
            let is_guarded = is_checked && self.is_guarded(&part);
            let part = self.from(Source::Change, |walk| walk.any_like(way, &part));
            if is_guarded {
                self.keep_invariant(way, &part);
            }
            way.locals[index].value = self.with_part(way, &root, &path, part);
            return;
        }
        let mut names = BTreeSet::new();
        names_in(base, &mut names);
        for name in names {
            if let Some(index) = way.find(&name) {
                let value = way.locals[index].value.clone();
                way.locals[index].value = self.any_like(way, &value);
            }
        }
    }

    /// Asks about the structs around the receiver of the call `node`, which can change it.
    fn ask_changed_receiver(&mut self, way: &mut Way, node: ir::NodeId, callee: &ir::Expr) {
        let ir::ExprKind::FieldAccess { base, .. } = &callee.kind else {
            return;
        };
        if let Some((name, path)) = place(base) {
            if let Some(index) = way.find(name) {
                self.ask_changed(way, index, &path, Operation::Value(node));
            }
        }
    }

    /// A way into `callee` with these arguments.
    fn enter(&mut self, way: &Way, callee: &'p ir::Function, values: &[Known]) -> Way {
        let mut entry = Way {
            locals: Locals::default(),
            facts: way.facts.clone(),
        };
        for (param, value) in callee.params.iter().zip(values) {
            let ty = self.type_at(param.ty);
            let ty = ty.as_deref();
            let value = match value {
                Known::Nothing => self.any(&mut entry, ty),
                value => value
                    .clone()
                    .with_kind(ty.and_then(IntKind::from_type_name)),
            };
            self.has_type(&value, ty);
            entry.locals.push(Local {
                name: Some(Rc::from(param.name.as_str())),
                value,
                can_change: false,
            });
        }
        entry
    }

    /// What is known about the result of a call.
    fn result(&mut self, way: Way, callee: &'p ir::Function, values: Vec<Known>) -> Values<Known> {
        let source = Source::Call(callee.symbol);
        self.from(source, |walk| walk.result_of(way, callee, values))
    }

    fn result_of(
        &mut self,
        way: Way,
        callee: &'p ir::Function,
        values: Vec<Known>,
    ) -> Values<Known> {
        let mut way = way;
        if let Some(measure) = self.measured(&mut way, callee, &values) {
            return vec![(way, measure)];
        }
        let ty = self.type_at(callee.ret_type);
        let ty = ty.as_deref();
        // The clauses of these functions are short, and a normal check does not use them.
        let is_claim = callee.is_intrinsic && self.claims == 0;
        let is_plain = match callee.is_intrinsic {
            true => self.talk.is_some() && (is_claim || self.inlined < MAX_INLINED),
            false => !callee.is_async && self.inlined < MAX_INLINED && !self.is_brief(),
        };
        let has_clauses = callee.requires.is_some() || callee.ensures.is_some();
        let (inlined, done) = (self.inlined, self.effort.done());
        if is_claim {
            self.inlined = 0;
        }
        self.claims += usize::from(callee.is_intrinsic);
        self.silent += 1;
        self.inlined += 1;
        let read = match is_plain && !has_clauses {
            true => self.read_inside(&way, callee, &values),
            false => None,
        };
        let ends = read.unwrap_or_else(|| self.promised(way, callee, &values, is_plain));
        self.silent -= 1;
        self.inlined = inlined;
        self.claims -= usize::from(callee.is_intrinsic);
        if is_claim {
            self.done_in_claims += self.effort.done() - done;
        }
        // A value without a known type, such as an element of a `Vec[T]`.
        let ends = ends.into_iter().map(|(mut way, value)| match value {
            Known::Nothing if !callee.is_async => {
                let value = self.any(&mut way, ty);
                (way, value)
            }
            value => {
                self.has_type(&value, ty);
                (way, value.with_kind(ty.and_then(IntKind::from_type_name)))
            }
        });
        ends.collect()
    }

    /// The results of `callee` when the walk reads it inside of its caller. The function is a
    /// name for one expression, like `vec_len`, or, when the walk asks about all places, it
    /// has a few of them without a loop.
    fn read_inside(
        &mut self,
        way: &Way,
        callee: &'p ir::Function,
        values: &[Known],
    ) -> Option<Values<Known>> {
        let tail = callee.body.tail.as_ref()?;
        let is_name = callee.body.stmts.is_empty();
        let part = match self.talk.is_some() {
            true => {
                let most = self.effort_for(callee)?;
                Some(self.effort.part(most))
            }
            false if is_name => None,
            false => return None,
        };
        let entry = self.enter(way, callee, values);
        let loops = std::mem::take(&mut self.loops);
        let returned = self.returned.replace(Vec::new());
        let done_in_claims = self.done_in_claims;
        let mut ends = match is_name {
            true => self.expr(entry, tail),
            false => self.block(entry, &callee.body),
        };
        let returned = std::mem::replace(&mut self.returned, returned);
        ends.extend(returned.unwrap_or_default());
        self.loops = loops;
        if let Some(part) = part {
            let (done, was_enough) = self.effort.end(part);
            // The clauses of a function in C are short and say much about its result.
            let done = done.saturating_sub(self.done_in_claims - done_in_claims);
            let left = self.small.entry(callee.symbol).or_default();
            if !was_enough {
                // The walk did not see all ways through the function.
                *left = 0;
                return None;
            }
            if done > CHEAP {
                *left = left.saturating_sub(done);
            }
        }
        let ends = ends.into_iter().map(|(end, value)| {
            let way = Way {
                locals: way.locals.clone(),
                facts: end.facts,
            };
            (way, value)
        });
        Some(ends.collect())
    }

    /// The work that is left for reading `callee` inside of its callers, if it is small.
    fn effort_for(&mut self, callee: &'p ir::Function) -> Option<usize> {
        let is_build = self.talk.is_some() && !self.writes_notes();
        let left = self.small.entry(callee.symbol).or_insert_with(|| {
            let is_name = callee.body.stmts.is_empty();
            match is_name || has_few_expressions(&callee.body, &mut { MAX_SMALL }) {
                true if is_build => MAX_EFFORT_FOR_SMALL_IN_BUILD,
                true => MAX_EFFORT_FOR_SMALL,
                false => 0,
            }
        });
        Some(*left).filter(|left| *left > 0)
    }

    /// Any result that fulfills the `ensures` clauses of `callee`.
    fn promised(
        &mut self,
        way: Way,
        callee: &'p ir::Function,
        values: &[Known],
        is_plain: bool,
    ) -> Values<Known> {
        self.trap(&way);
        if callee.is_async {
            return vec![(way, Known::Nothing)];
        }
        let mut entry = self.enter(&way, callee, values);
        let ty = self.type_of_result(callee, values);
        let own = self.atoms.len() as Atom;
        let has_clauses = is_plain && callee.ensures.is_some() && self.believes(callee);
        let results = match self.talk.is_some() && has_clauses && ty.as_deref() == Some("Bool") {
            // A clause such as `!result || at < len` says something about one of them.
            true => vec![Known::Truth(true), Known::Truth(false)],
            false => vec![self.any(&mut entry, ty.as_deref())],
        };
        let mut all_ends = Vec::new();
        for result in results {
            let mut entry = entry.clone();
            entry.locals.push(Local {
                name: Some(Rc::from("result")),
                value: result.clone(),
                can_change: false,
            });
            let mut ends = vec![entry];
            if has_clauses && result != Known::Nothing {
                for clause in callee.ensures_clauses() {
                    if old_values(clause).is_empty() {
                        ends = self.ways_after_clause(ends, clause, own);
                    }
                }
            }
            all_ends.extend(ends.into_iter().map(|end| {
                let way = Way {
                    locals: way.locals.clone(),
                    facts: end.facts,
                };
                (way, result.clone())
            }));
        }
        all_ends
    }

    fn answer(&mut self, way: &Way, question: Question, proved: &[Sum], refuted: &[Sum]) {
        if self.silent > 0 || way.facts.has_conflict(&self.effort) {
            return;
        }
        let is_proved =
            !proved.is_empty() && proved.iter().all(|sum| way.facts.prove(sum, &self.effort));
        let is_refuted = || refuted.iter().any(|sum| way.facts.prove(sum, &self.effort));
        let ways = self.answers.0.entry(question).or_default();
        match is_proved {
            true => ways.yes = true,
            false if is_refuted() => ways.no = true,
            false => ways.unknown = true,
        }
    }

    /// Asks whether the measure of `callee` for a call is smaller than that of the
    /// function, which is not negative.
    fn answer_call(
        &mut self,
        way: &Way,
        node: ir::NodeId,
        callee: &'p ir::Function,
        values: &[Known],
    ) {
        if self.silent > 0 {
            return;
        }
        let own = self.own.and_then(|own| way.find(own));
        let own = own.map(|index| way.locals[index].value.clone());
        let question = Question::Call(node);
        let (Some(Known::Int(own, _)), Some(measure)) = (own, measure(&callee.body)) else {
            self.answer(way, question, &[], &[]);
            return;
        };
        let entry = self.enter(way, callee, values);
        for (way, value) in self.strictly(entry, measure.value) {
            self.answer_smaller(&way, question, &value, &own, true);
        }
    }

    /// Whether the question about the clauses at `node` needs an answer.
    fn is_checked(&self, node: ir::NodeId) -> bool {
        self.silent == 0 && self.operations.contains_key(&Operation::Checked(node))
    }

    /// Asks whether `clauses`, which the code at `node` has to fulfill, are true on a way
    /// into them.
    fn answer_clauses(&mut self, entry: Way, node: ir::NodeId, clauses: &[&'p ir::Expr]) {
        // The clauses have no questions of their own here.
        self.silent += 1;
        let mut ways = vec![entry];
        for clause in clauses {
            for way in &ways {
                self.answer_invariant(way, clause, Question::Met(node));
            }
            ways = self.when(ways, clause, true);
        }
        self.silent -= 1;
    }

    /// Answers `question` with "`value` is smaller than `before`", and with `before` is not
    /// negative too when `is_bounded`.
    fn answer_smaller(
        &mut self,
        way: &Way,
        question: Question,
        value: &Known,
        before: &Sum,
        is_bounded: bool,
    ) {
        let Known::Int(value, _) = value else {
            self.answer(way, question, &[], &[]);
            return;
        };
        let smaller = before.plus(-1, value);
        let smaller = smaller.and_then(|it| it.plus(-1, &Sum::number(1)));
        let (Some(smaller), Some(not_smaller)) = (smaller, value.plus(-1, before)) else {
            self.answer(way, question, &[], &[]);
            return;
        };
        let mut proved = vec![smaller];
        let mut refuted = vec![not_smaller];
        if is_bounded {
            proved.push(before.clone());
            refuted.extend(negative(before));
        }
        self.answer(way, question, &proved, &refuted);
    }

    /// Says that the clause can panic here.
    fn trap(&mut self, way: &Way) {
        self.can_panic |= self.is_strict && !way.facts.has_conflict(&self.effort);
    }

    /// What `read` finds out about a clause, and whether the clause can panic.
    fn clause<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> (T, bool) {
        let is_strict = std::mem::replace(&mut self.is_strict, true);
        let before = std::mem::replace(&mut self.can_panic, false);
        let known = read(self);
        self.is_strict = is_strict;
        let can_panic = std::mem::replace(&mut self.can_panic, before);
        (known, can_panic)
    }

    /// The values of a measure, which has none when it can panic.
    fn strictly(&mut self, way: Way, expr: &'p ir::Expr) -> Values<Known> {
        let (mut values, can_panic) = self.clause(|walk| walk.expr(way, expr));
        if can_panic {
            let values = values.iter_mut();
            values.for_each(|(_, value)| *value = Known::Nothing);
        }
        values
    }

    /// Asks whether the invariants are true on the way, and gives the ways on which they
    /// are.
    fn invariants(
        &mut self,
        way: Way,
        invariants: &[&'p ir::Expr],
        question: fn(ir::NodeId) -> Question,
    ) -> Vec<Way> {
        let mut ways = vec![way];
        for invariant in invariants {
            if self.silent == 0 {
                for way in &ways {
                    self.answer_invariant(way, invariant, question(invariant.node));
                }
            }
            ways = self.when(ways, invariant, true);
        }
        ways
    }

    fn answer_invariant(&mut self, way: &Way, invariant: &'p ir::Expr, question: Question) {
        if way.facts.has_conflict(&self.effort) {
            return;
        }
        let ((yes, no), can_panic) = self.clause(|walk| walk.branches(way.clone(), invariant));
        let is_possible =
            |ways: &[Way]| ways.iter().any(|way| !way.facts.has_conflict(&self.effort));
        let (can_be_true, can_be_false) = (is_possible(&yes), is_possible(&no));
        let ways = self.answers.0.entry(question).or_default();
        match (can_be_true, can_be_false) {
            (_, false) if !can_panic => {
                ways.yes = true;
                return;
            }
            // Without more work, a way that is not possible looks like one that is.
            (false, true) if !self.effort.is_used_up() => ways.no = true,
            _ => ways.unknown = true,
        }
        self.explain_clause(way, question, invariant, None, can_panic);
    }

    fn repeat(
        &mut self,
        mut way: Way,
        cond: Option<&'p ir::Expr>,
        body: &'p ir::Block,
        label: Option<&'p String>,
    ) -> Values<Known> {
        let (invariants, cond) = match cond {
            Some(cond) => {
                let (invariants, cond) = condition(cond);
                (invariants, Some(cond))
            }
            None => (Vec::new(), None),
        };
        let parts = Parts {
            invariants,
            cond,
            measure: measure(body),
            body,
            label,
        };
        if self.silent == 0 {
            // A loop that no way gets into breaks no clause.
            for invariant in &parts.invariants {
                self.answers
                    .0
                    .entry(Question::Again(invariant.node))
                    .or_default();
            }
            if let Some(measure) = parts.measure {
                let node = measure.value.node;
                self.answers.0.entry(Question::Bounded(node)).or_default();
                self.answers.0.entry(Question::Smaller(node)).or_default();
            }
        }
        self.invariants(way.clone(), &parts.invariants, Question::Start);

        // All that a round changes can have any value when a round starts.
        let mut changed = BTreeSet::new();
        for expr in parts.invariants.iter().copied().chain(parts.cond) {
            changes_of_expr(expr, self.scope, &mut changed);
        }
        changes_of_block(body, self.scope, &mut changed);
        let changes = match self.talk {
            Some(_) => Some(Changes::of_loop(&parts, self.scope)),
            None => None,
        };
        let mut limits = Vec::new();
        let mut before_loop = way.clone();
        for index in 0..way.locals.len() {
            let name = way.locals[index].name.clone();
            let Some(name) = name.filter(|name| changed.contains(&**name)) else {
                continue;
            };
            let before = way.locals[index].value.clone();
            let value = self.from(Source::Loop, |walk| match &changes {
                Some(changes) => walk.renewed(&mut way, &before, changes, &name),
                None => walk.any_like(&mut way, &before),
            });
            way.locals[index].value = value;
            if let (Known::Int(before, _), None) = (before, &changes) {
                let term = Term {
                    index,
                    path: Vec::new(),
                };
                limits.push(Limit {
                    plus: Some(term.clone()),
                    minus: None,
                    rest: before.times(-1).unwrap_or_default(),
                });
                limits.push(Limit {
                    plus: None,
                    minus: Some(term),
                    rest: before,
                });
            }
        }
        if changes.is_some() && self.loops.len() < MAX_SEARCHED_LOOPS && !self.is_brief() {
            limits = self.guesses(&mut before_loop, &mut way, &parts);
        }
        let limits = self.kept_limits(&way, limits, &parts);
        limits
            .iter()
            .for_each(|limit| self.add_limit(&mut way, limit));
        let (_, exits) = self.round(way, &parts);
        self.joined(exits)
    }

    /// The limits that are still true after a round when they are true before it.
    fn kept_limits(&mut self, way: &Way, mut limits: Vec<Limit>, parts: &Parts<'p>) -> Vec<Limit> {
        if self.loops.len() >= MAX_SEARCHED_LOOPS {
            return Vec::new();
        }
        self.silent += 1;
        let most = match self.talk {
            Some(_) => MAX_SEARCHES_FOR_PLACES,
            None => MAX_SEARCHES,
        };
        for _ in 0..most {
            if limits.is_empty() || self.is_brief() {
                break;
            }
            let mut start = way.clone();
            limits
                .iter()
                .for_each(|limit| self.add_limit(&mut start, limit));
            let (mut ends, _) = self.round(start, parts);
            let count = limits.len();
            limits.retain(|limit| ends.iter_mut().all(|end| self.holds(end, limit)));
            if limits.len() == count {
                self.silent -= 1;
                return limits;
            }
        }
        self.silent -= 1;
        Vec::new()
    }

    /// Walks through one round. Gives the ways to the next round, and those that leave the
    /// loop.
    fn round(&mut self, way: Way, parts: &Parts<'p>) -> (Vec<Way>, Values<Known>) {
        let depth = way.locals.len();
        let mut starts = vec![way];
        for invariant in &parts.invariants {
            starts = self.when(starts, invariant, true);
        }
        let (mut starts, left) = self.next_rounds(starts, parts);
        let mut exits = left
            .into_iter()
            .map(|way| (way, Known::Nothing))
            .collect::<Vec<_>>();
        let mut all_ends = Vec::new();
        while let Some(start) = self.next_way(&mut starts) {
            let measured = match parts.measure {
                None => vec![(start, Known::Nothing)],
                Some(measure) => self.strictly(start, measure.value),
            };
            let mut measured = measured;
            while let Some((mut way, before)) = self.next_value(&mut measured) {
                if let Some(measure) = parts.measure {
                    let question = Question::Bounded(measure.value.node);
                    match &before {
                        Known::Int(value, _) => {
                            let refuted = negative(value).into_iter().collect::<Vec<_>>();
                            self.answer(&way, question, std::slice::from_ref(value), &refuted);
                        }
                        _ => self.answer(&way, question, &[], &[]),
                    }
                }
                way.locals.truncate(depth);
                self.loops.push(OpenLoop {
                    label: parts.label,
                    depth,
                    breaks: Vec::new(),
                    continues: Vec::new(),
                });
                let ends = self.block(way, parts.body).into_iter().map(|(way, _)| way);
                let mut ends = ends.collect::<Vec<_>>();
                if let Some(open) = self.loops.pop() {
                    let locals = open.depth;
                    ends.extend(open.continues);
                    exits.extend(open.breaks);
                    ends.iter_mut().for_each(|way| way.locals.truncate(locals));
                }
                self.next(&ends, parts, &before);
                all_ends.extend(ends);
            }
        }
        exits
            .iter_mut()
            .for_each(|(way, _)| way.locals.truncate(depth));
        (all_ends, exits)
    }

    /// The ways on which the condition of the loop is true, and those that leave the loop.
    fn next_rounds(&mut self, ways: Vec<Way>, parts: &Parts<'p>) -> (Vec<Way>, Vec<Way>) {
        let Some(cond) = parts.cond else {
            return (ways, Vec::new());
        };
        let mut next = Vec::new();
        let mut left = Vec::new();
        for way in ways {
            let (yes, no) = self.branches(way, cond);
            next.extend(yes);
            left.extend(no);
        }
        (self.joined_ways(next), self.joined_ways(left))
    }

    /// Asks the questions about the end of a round, where the measure was `before` at the
    /// start.
    fn next(&mut self, ends: &[Way], parts: &Parts<'p>, before: &Known) {
        if self.silent > 0 || (parts.invariants.is_empty() && parts.measure.is_none()) {
            return;
        }
        for end in ends {
            let ways = self.invariants(end.clone(), &parts.invariants, Question::Again);
            let Some(measure) = parts.measure else {
                continue;
            };
            let question = Question::Smaller(measure.value.node);
            for way in self.next_rounds(ways, parts).0 {
                for (way, value) in self.strictly(way, measure.value) {
                    match before {
                        Known::Int(before, _) => {
                            self.answer_smaller(&way, question, &value, before, false);
                        }
                        _ => self.answer(&way, question, &[], &[]),
                    }
                }
            }
        }
    }

    /// Asks whether `lhs op rhs` can panic, if it is one of the operations to look at.
    fn ask_operation(
        &mut self,
        way: &Way,
        operation: Operation,
        op: BinOp,
        [lhs, rhs]: [&Known; 2],
        operands: [Operand<'_>; 2],
    ) {
        if self.silent > 0 || self.is_strict {
            return;
        }
        let Some(kind) = self.operations.get(&operation).copied().flatten() else {
            return;
        };
        let questions = [Question::Divisor(operation), Question::Fits(operation)];
        if way.facts.has_conflict(&self.effort) {
            // Nothing gets here.
            for question in questions {
                self.answers.0.entry(question).or_default();
            }
            return;
        }
        // The proof and its explanation use the same bounds on this way. Each
        // still spends its own effort on the questions that it asks.
        let typed = OnceCell::new();
        let mut is_safe = self.is_safe(way, op, kind, [lhs, rhs], &typed);
        if is_safe != [true; 2] {
            let atoms = [lhs, rhs].into_iter().filter_map(|value| match value {
                Known::Int(sum, _) => Some(sum.atoms()),
                _ => None,
            });
            let atoms = atoms.flatten().collect::<Vec<_>>();
            if let Some(ways) = self.ways_after_waiting(way, &atoms) {
                // Each of these ways has its own facts, so it also has its own bounds.
                let safe = ways
                    .iter()
                    .map(|way| self.is_safe(way, op, kind, [lhs, rhs], &OnceCell::new()));
                is_safe = safe.fold([true; 2], |[a, b], [c, d]| [a && c, b && d]);
            }
        }
        for (question, is_proved) in questions.into_iter().zip(is_safe) {
            let ways = self.answers.0.entry(question).or_default();
            match is_proved {
                true => ways.yes = true,
                false => {
                    ways.unknown = true;
                    self.is_refuted(operation);
                    self.explain_operation(way, (question, op, kind), [lhs, rhs], operands, &typed);
                }
            }
        }
    }

    /// Whether the divisor of `lhs op rhs` is not 0, and whether the result fits into the
    /// type. The result of a shift fits when its amount is allowed.
    fn is_safe(
        &self,
        way: &Way,
        op: BinOp,
        kind: IntKind,
        [lhs, rhs]: [&Known; 2],
        typed: &OnceCell<Facts>,
    ) -> [bool; 2] {
        if op.is_shift() {
            return [true, self.is_shift_amount(way, kind, rhs)];
        }
        let is_division = matches!(op, BinOp::Div | BinOp::Mod);
        let (Known::Int(a, _), Known::Int(b, _)) = (lhs, rhs) else {
            return [!is_division, false];
        };
        let is_never =
            |sum: Option<Sum>| sum.is_some_and(|sum| way.facts.exclude_zero(&sum, &self.effort));
        let has_divisor = !is_division || is_never(Some(b.clone()));
        if kind.bits > 64 {
            return [has_divisor, false];
        }
        if is_division && !kind.signed {
            return [has_divisor, true];
        }
        let facts = typed.get_or_init(|| self.facts_with_types(way, &[a, b], kind));
        let holds = |sum: Option<Sum>| sum.is_some_and(|sum| facts.prove(&sum, &self.effort));
        let result = exact(op, a, b);
        let fits = match is_division {
            // Only `MIN / -1` has no result.
            true => {
                is_never(b.plus(1, &Sum::number(1)))
                    || holds(a.plus(-1, &Sum::number(kind.min() + 1)))
            }
            false => match (result, op) {
                (Some(sum), _) => within(&sum, kind).into_iter().all(holds),
                (None, BinOp::Mul) => self
                    .limits_of_product(way, kind, a, b)
                    .is_some_and(|(low, high)| kind.min() <= low && high <= kind.max()),
                _ => false,
            },
        };
        [has_divisor, fits]
    }

    /// Whether a value of the type `kind` can be shifted by `amount`.
    fn is_shift_amount(&self, way: &Way, kind: IntKind, amount: &Known) -> bool {
        let Known::Int(amount, _) = amount else {
            return false;
        };
        let facts = self.facts_with_types(way, &[amount], kind);
        let is_true = |fact: Option<Sum>| fact.is_some_and(|it| facts.prove(&it, &self.effort));
        limits_of_shift(amount, kind).into_iter().all(is_true)
    }

    /// The facts of `way`, and that `operands` of the type `kind` and all that they depend on
    /// have values of their types.
    fn facts_with_types(&self, way: &Way, operands: &[&Sum], kind: IntKind) -> Facts {
        let atoms = operands.iter().flat_map(|operand| operand.atoms());
        let connected = way.facts.connected(atoms);
        let mut facts = way.facts.with_atom_bounds(&connected, |atom| {
            self.kinds
                .get(&atom)
                .map_or([None, None], |kind| bound_constants(*kind))
        });
        for operand in operands {
            let limits = within(operand, kind).into_iter().flatten();
            limits.for_each(|limit| facts.add(limit));
        }
        facts
    }

    /// The result of `lhs op rhs`, where both sides and the result have the type `kind`.
    fn calculate(
        &mut self,
        way: &mut Way,
        op: BinOp,
        kind: Option<IntKind>,
        lhs: Known,
        rhs: Known,
    ) -> Known {
        if self.is_strict {
            let is_safe =
                kind.map(|kind| self.is_safe(way, op, kind, [&lhs, &rhs], &OnceCell::new()));
            // An operation without an integer type calculates with floats and cannot panic.
            let is_float = kind.is_none() && self.talk.is_some();
            if !is_float && is_safe != Some([true, true]) {
                self.trap(way);
            }
        }
        if let (BinOp::Add, None) = (op, kind) {
            if let Some(text) = self.joined_texts(way, &lhs, &rhs) {
                return text;
            }
        }
        let (Known::Int(a, _), Known::Int(b, _)) = (lhs, rhs) else {
            return match kind {
                Some(_) => self.any_int(way, kind),
                None => Known::Nothing,
            };
        };
        let exact = exact(op, &a, &b);
        let is_unsigned = kind.is_some_and(|kind| !kind.signed);
        if let Some(sum) = exact {
            // A result below 0 has no place in an unsigned type, and panics.
            if is_unsigned {
                way.facts.add(sum.clone());
            }
            return Known::Int(sum, kind);
        }
        // After the operation, its check was true.
        if matches!(op, BinOp::Div | BinOp::Mod) {
            way.facts.add_not_zero(b.clone());
        }
        if let Some(kind) = kind.filter(|_| op.is_shift()) {
            let limits = limits_of_shift(&b, kind).into_iter().flatten();
            limits.for_each(|limit| way.facts.add(limit));
        }
        let of_type = kind.map(|kind| (kind.signed, kind.bits));
        let key = (op as u8, of_type, a.clone(), b.clone());
        let result = match self.results.get(&key).copied() {
            Some(atom) => self.number(way, atom, kind),
            None => {
                let result = self.from(Source::Calculation, |walk| walk.any_int(way, kind));
                self.results.insert(key, (self.atoms.len() - 1) as Atom);
                result
            }
        };
        let Known::Int(value, _) = &result else {
            return result;
        };
        let proves = |sum: &Sum| way.facts.prove(sum, &self.effort);
        let facts = facts_about(proves, op, &a, &b, value);
        facts.into_iter().for_each(|fact| way.facts.add(fact));
        if let (Some(kind), Some(_)) = (kind, &self.talk) {
            let facts = self.limits_of_result(way, op, kind, [&a, &b], value);
            facts.into_iter().for_each(|fact| way.facts.add(fact));
        }
        result
    }
}

/// The parts of a loop.
struct Parts<'p> {
    invariants: Vec<&'p ir::Expr>,
    cond: Option<&'p ir::Expr>,
    measure: Option<Measure<'p, ir::Expr>>,
    body: &'p ir::Block,
    label: Option<&'p String>,
}

/// `a op b`, when that is a sum.
fn exact(op: BinOp, a: &Sum, b: &Sum) -> Option<Sum> {
    match (op, a.as_number(), b.as_number()) {
        (BinOp::Add, _, _) => a.plus(1, b),
        (BinOp::Sub, _, _) => a.plus(-1, b),
        (BinOp::Mul, Some(factor), _) => b.times(factor),
        (BinOp::Mul, _, Some(factor)) => a.times(factor),
        _ => None,
    }
}

/// Constants for `sum - min` and `max - sum`. Neither the opposite of the
/// smallest `Int128` nor the largest `UInt128` fits in an `i128`.
fn bound_constants(kind: IntKind) -> [Option<i128>; 2] {
    let high = (kind.signed || kind.bits < 128).then(|| kind.max());
    [kind.min().checked_neg(), high]
}

/// What is true for a value of the type `kind`: these sums are not negative.
fn within(sum: &Sum, kind: IntKind) -> [Option<Sum>; 2] {
    let [low, high] = bound_constants(kind);
    [
        low.and_then(|n| sum.plus(1, &Sum::number(n))),
        high.and_then(|n| Sum::number(n).plus(-1, sum)),
    ]
}

/// What is true for the amount of a shift of a value of the type `kind`: these sums are not
/// negative.
fn limits_of_shift(amount: &Sum, kind: IntKind) -> [Option<Sum>; 2] {
    let last = Sum::number(i128::from(kind.bits) - 1);
    [Some(amount.clone()), last.plus(-1, amount)]
}

/// `sum < 0`.
fn negative(sum: &Sum) -> Option<Sum> {
    sum.times(-1)?.plus(-1, &Sum::number(1))
}

/// What is true for the result of an operation that has no sum.
fn facts_about(
    proves: impl Fn(&Sum) -> bool,
    op: BinOp,
    a: &Sum,
    b: &Sum,
    value: &Sum,
) -> Vec<Sum> {
    let minus = |left: &Sum, right: &Sum| left.plus(-1, right);
    let less = |left: &Sum, right: &Sum| minus(right, left)?.plus(-1, &Sum::number(1));
    let zero = Sum::number(0);
    let is_positive = |sum: &Sum| less(&zero, sum).is_some_and(|fact| proves(&fact));
    let a_from_0 = proves(a);
    let mut facts = Vec::new();
    match op {
        BinOp::Mul if a_from_0 && proves(b) => facts.push(Some(value.clone())),
        // The remainder has the sign of `a`.
        BinOp::Mod if is_positive(b) => {
            facts.push(less(value, b));
            facts.push(value.plus(1, b).and_then(|it| minus(&it, &Sum::number(1))));
            if a_from_0 {
                facts.extend([Some(value.clone()), minus(a, value)]);
            }
        }
        BinOp::Div => match b.as_number() {
            // `value` is `a / b` without its part after the point.
            Some(divisor) if divisor > 0 => {
                let times = value.times(divisor);
                let rest = times.and_then(|times| minus(a, &times));
                let limit = Sum::number(divisor - 1);
                facts.push(rest.as_ref().and_then(|rest| minus(&limit, rest)));
                facts.push(rest.as_ref().and_then(|rest| rest.plus(1, &limit)));
                if a_from_0 {
                    facts.extend([rest, Some(value.clone())]);
                }
            }
            _ if a_from_0 && is_positive(b) => {
                facts.extend([Some(value.clone()), minus(a, value)]);
                let is_above_1 = less(&Sum::number(1), b);
                if is_above_1.is_some_and(|fact| proves(&fact)) {
                    facts.push(value.times(2).and_then(|twice| minus(a, &twice)));
                }
            }
            _ => {}
        },
        // `>>` rounds down.
        BinOp::Shr => {
            if let Some(bits @ 0..=62) = b.as_number() {
                let rest = value.times(1 << bits).and_then(|times| minus(a, &times));
                let limit = Sum::number((1 << bits) - 1);
                facts.push(rest.as_ref().and_then(|rest| minus(&limit, rest)));
                facts.push(rest);
            }
        }
        BinOp::BitAnd => {
            for side in [a, b] {
                if proves(side) {
                    facts.extend([Some(value.clone()), minus(side, value)]);
                }
            }
        }
        _ => {}
    }
    facts.into_iter().flatten().collect()
}

/// `way` where `lhs op rhs` has the value `truth`.
fn compared(way: &Way, op: BinOp, lhs: &Known, rhs: &Known, truth: bool) -> Way {
    let mut way = way.clone();
    let (Known::Int(lhs, _), Known::Int(rhs, _)) = (lhs, rhs) else {
        return way;
    };
    let (Some(above), Some(below)) = (lhs.plus(-1, rhs), rhs.plus(-1, lhs)) else {
        return way;
    };
    let one = Sum::number(1);
    let fact = match (op, truth) {
        (BinOp::Eq, true) | (BinOp::Ne, false) => {
            way.facts.add_zero(above);
            return way;
        }
        (BinOp::Eq, false) | (BinOp::Ne, true) => {
            way.facts.add_not_zero(above);
            return way;
        }
        (BinOp::Lt, true) | (BinOp::Ge, false) => below.plus(-1, &one),
        (BinOp::Le, true) | (BinOp::Gt, false) => Some(below),
        (BinOp::Gt, true) | (BinOp::Le, false) => above.plus(-1, &one),
        (BinOp::Ge, true) | (BinOp::Lt, false) => Some(above),
        _ => None,
    };
    if let Some(fact) = fact {
        way.facts.add(fact);
    }
    way
}

/// The ways on which a pattern without patterns in it fits `value`, and those on which it
/// does not.
fn fitting_ways(way: &Way, pattern: &ir::Pattern, value: &Known) -> (Vec<Way>, Vec<Way>) {
    let number = |value: IntPatternValue| {
        let value = value.to_i128()?;
        Some(Known::Int(Sum::number(value), None))
    };
    let both = || (vec![way.clone()], vec![way.clone()]);
    match &pattern.kind {
        ir::PatternKind::Wildcard | ir::PatternKind::Var(_) => (vec![way.clone()], Vec::new()),
        ir::PatternKind::Int(literal, _) => match number(*literal) {
            Some(literal) => (
                vec![compared(way, BinOp::Eq, value, &literal, true)],
                vec![compared(way, BinOp::Eq, value, &literal, false)],
            ),
            None => both(),
        },
        ir::PatternKind::Range {
            start,
            end,
            inclusive,
        } => {
            let upper = if *inclusive { BinOp::Le } else { BinOp::Lt };
            let mut inside = way.clone();
            let mut outside = Vec::new();
            for (bound, op) in [(start, BinOp::Ge), (end, upper)] {
                match bound {
                    None => {}
                    Some(RangeBound::Int(bound)) => {
                        let Some(bound) = number(*bound) else {
                            return both();
                        };
                        outside.push(compared(&inside, op, value, &bound, false));
                        inside = compared(&inside, op, value, &bound, true);
                    }
                    Some(RangeBound::Char(_) | RangeBound::Const { .. }) => return both(),
                }
            }
            (vec![inside], outside)
        }
        _ => both(),
    }
}

/// Whether `block` has less than `left` expressions, and no loop and no closure.
fn has_few_expressions(block: &ir::Block, left: &mut usize) -> bool {
    fn visit(expr: &ir::Expr, left: &mut usize) {
        let is_plain = !matches!(
            expr.kind,
            ir::ExprKind::While { .. } | ir::ExprKind::Loop { .. } | ir::ExprKind::Closure { .. }
        );
        *left = if is_plain { left.saturating_sub(1) } else { 0 };
        if *left > 0 {
            each_expr(expr, &mut |expr| visit(expr, left));
        }
    }
    each_expr_of_block(block, &mut |expr| visit(expr, left));
    *left > 0
}

fn changes_receiver(callee: &ir::Function) -> bool {
    callee.params.first().is_some_and(|it| it.mutable_receiver)
}

fn names_in(expr: &ir::Expr, names: &mut BTreeSet<String>) {
    if let ir::ExprKind::Var(name) = &expr.kind {
        names.insert(name.clone());
    }
    each_expr(expr, &mut |expr| names_in(expr, names));
}

/// Calls `f` for the expressions directly in `expr` and in its blocks.
fn each_expr<'e>(expr: &'e ir::Expr, f: &mut dyn FnMut(&'e ir::Expr)) {
    for_each_child(expr, &mut |child| match child {
        Child::Expr(expr) => f(expr),
        Child::Block(block) => each_expr_of_block(block, f),
    });
}

fn each_expr_of_block<'e>(block: &'e ir::Block, f: &mut dyn FnMut(&'e ir::Expr)) {
    for stmt in &block.stmts {
        match stmt {
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Assign { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => f(expr),
            ir::Stmt::Return { expr, .. } => expr.iter().for_each(&mut *f),
        }
    }
    block.tail.iter().for_each(|tail| f(tail));
}

/// Adds the names of the locals that `block` can change to `changed`.
fn changes_of_block(block: &ir::Block, scope: &Scope, changed: &mut BTreeSet<String>) {
    for stmt in &block.stmts {
        if let ir::Stmt::Assign { target, .. } = stmt {
            changed.insert(target.clone());
        }
    }
    each_expr_of_block(block, &mut |expr| changes_of_expr(expr, scope, changed));
}

fn changes_of_expr(expr: &ir::Expr, scope: &Scope, changed: &mut BTreeSet<String>) {
    change_of_expr(expr, scope, changed);
    for_each_child(expr, &mut |child| match child {
        Child::Expr(expr) => changes_of_expr(expr, scope, changed),
        Child::Block(block) => changes_of_block(block, scope, changed),
    });
}

/// The names that `expr` itself can change, without the expressions in it.
pub(super) fn change_of_expr(expr: &ir::Expr, scope: &Scope, changed: &mut BTreeSet<String>) {
    match &expr.kind {
        ir::ExprKind::Call { callee, symbol, .. } => {
            let called = symbol.and_then(|symbol| scope.function(symbol));
            if called.is_none_or(changes_receiver) {
                if let ir::ExprKind::FieldAccess { base, .. } = &callee.kind {
                    names_in(base, changed);
                }
            }
        }
        ir::ExprKind::Borrow {
            mutable: true,
            expr,
        } => names_in(expr, changed),
        _ => {}
    }
}

/// Adds the names of the locals that a closure in `block` or a `RefMut` can change.
fn changes_in_closures(block: &ir::Block, scope: &Scope, changed: &mut BTreeSet<String>) {
    fn visit(expr: &ir::Expr, scope: &Scope, changed: &mut BTreeSet<String>) {
        match &expr.kind {
            ir::ExprKind::Closure { body, .. } => changes_of_block(body, scope, changed),
            ir::ExprKind::Borrow {
                mutable: true,
                expr,
            } => names_in(expr, changed),
            _ => {}
        }
        each_expr(expr, &mut |expr| visit(expr, scope, changed));
    }
    each_expr_of_block(block, &mut |expr| visit(expr, scope, changed));
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::{functions, walked, within, Answer, IntKind, Question, Scope, Sum, MAX_EFFORT};
    use crate::driver::run_frontend;
    use crate::ir;
    use crate::loop_clauses::condition;

    #[test]
    fn type_bounds_keep_only_representable_sums() {
        for bits in [8, 16, 32, 64, 128] {
            for signed in [false, true] {
                let kind = IntKind { bits, signed };
                let values = [Sum::atom(0), Sum::number(i128::MIN), Sum::number(i128::MAX)];
                for value in values {
                    let low = value.plus(-1, &Sum::number(kind.min()));
                    let high = Sum::number(kind.max()).plus(-1, &value);
                    let high = high.filter(|_| signed || bits < 128);
                    assert_eq!(within(&value, kind), [low, high], "{kind:?}, {value:?}");
                }
            }
        }
    }

    /// The work for the function `f`, and whether the invariant of its last loop is proved.
    fn work(name: &str, items: &str, body: &str) -> (usize, bool) {
        let source = format!(
            "{items}fn f(a: Int, b: Int) -> Int {{ {body} let mut last = 0; \
             while last < 3 invariant last <= 3 decreases 3 - last {{ last += 1; }}; last }}\n\
             fn two(a: Int, b: Int) -> Int {{ a + b }}\nfn main() -> Int {{ 0 }}\n"
        );
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("test.liy");
        std::fs::write(&file, source).expect("write source");
        let front = run_frontend(&file).expect("frontend");
        let errors = front.diagnostics.iter().filter(|it| it.is_error());
        let errors = errors.map(|it| &it.message).collect::<Vec<_>>();
        assert!(errors.is_empty(), "{name}: {errors:#?}");
        let scope = Scope::of_program(&front.ir);
        let func = functions(&front.ir).find(|func| func.name == "f").unwrap();
        let (none, no_operations) = (BTreeSet::new(), BTreeMap::new());
        let walk = walked(&scope, func, &none, &no_operations, None);
        let Some(ir::Stmt::Expr { expr, .. }) = func.body.stmts.last() else {
            panic!("the last loop");
        };
        let ir::ExprKind::While { cond, .. } = &expr.kind else {
            panic!("the last loop");
        };
        let invariant = condition(cond).0[0].node;
        let questions = [Question::Start(invariant), Question::Again(invariant)];
        let answers = questions.map(|question| walk.answers.to(question));
        (walk.effort.done(), answers == [Answer::Yes; 2])
    }

    /// A walk that stops did not see all ways to a clause, so it has no answer about one.
    #[test]
    fn a_walk_that_stops_has_no_answers() {
        let calls = |count: usize| {
            let first = "let mut i = 0; while i < 3 invariant i <= 3 { i += 1; };".to_string();
            (0..count).fold(first, |text, k| format!("{text} let x{k} = two(a, b);"))
        };
        let (done, is_proved) = work("a short function", "", &calls(20));
        assert!(done < MAX_EFFORT / 100 && is_proved, "{done}");
        let (done, is_proved) = work("a long function", "", &calls(6000));
        assert!(done > 4 * MAX_EFFORT && !is_proved, "{done}");
        assert!(done < 5 * MAX_EFFORT, "{done}");
    }

    /// Each part of these functions has two or more ways, so all ways through `count`
    /// parts are far too many.
    #[test]
    fn the_work_for_a_function_has_a_limit() {
        let either = |k: usize| format!("(if a > {k} {{ {k} }} else {{ b }})");
        let list = |count: usize, separator: &str, part: &dyn Fn(usize) -> String| {
            (0..count).map(part).collect::<Vec<_>>().join(separator)
        };
        let nested = |count: usize, part: &dyn Fn(usize, String) -> String| {
            (0..count).fold("0".to_string(), |inner, k| part(k, inner))
        };
        for count in [24, 120] {
            let fields = list(count, ", ", &|k| format!("p{k}: Int"));
            let clauses = |kind: &str, name: &str| {
                list(count, " ", &|k| {
                    format!("{kind} ({name} > -{k} || a < {k})")
                })
            };
            let cases = [
                (
                    "a sum",
                    String::new(),
                    format!("let s = {};", list(count, " + ", &either)),
                ),
                (
                    "a sum in a sum",
                    String::new(),
                    format!(
                        "let s = {};",
                        nested(count, &|k, s| format!("{} + ({s})", either(k)))
                    ),
                ),
                (
                    "a call in a call",
                    String::new(),
                    format!(
                        "let s = {};",
                        nested(count, &|k, s| format!("two({}, {s})", either(k)))
                    ),
                ),
                (
                    "the arguments of a call",
                    format!("fn many({fields}) -> Int {{ p0 }}\n"),
                    format!("let s = many({});", list(count, ", ", &either)),
                ),
                (
                    "a struct",
                    format!("struct Many {{ {fields} }}\n"),
                    format!(
                        "let s = Many {{ {} }};",
                        list(count, ", ", &|k| format!("p{k}: {}", either(k)))
                    ),
                ),
                (
                    "a text",
                    String::new(),
                    format!(
                        "let s = f\"{}\";",
                        list(count, " ", &|k| format!("{{{}}}", either(k)))
                    ),
                ),
                (
                    "a block in a block",
                    String::new(),
                    format!(
                        "let s = {};",
                        nested(count, &|k, s| format!(
                            "{{ let x{k} = {}; {s} }}",
                            either(k)
                        ))
                    ),
                ),
                (
                    "a match in a match",
                    String::new(),
                    format!(
                        "let s = {};",
                        nested(count, &|k, s| format!(
                            "match (a + {k}) {{ 1 | 2 | 3 => {}, x if x > b => x, _ => {s} }}",
                            either(k)
                        ))
                    ),
                ),
                (
                    "ranges",
                    String::new(),
                    format!(
                        "let s = match a {{ {} => 1, _ => 2 }};",
                        list(count, " | ", &|k| format!("{}..={}", 3 * k, 3 * k + 1))
                    ),
                ),
                (
                    "a condition",
                    String::new(),
                    format!(
                        "let s = {};",
                        nested(count, &|k, s| format!(
                            "if a > {k} && (b < {k} || a == b) {{ {s} }} else {{ b }}"
                        ))
                    ),
                ),
                (
                    "a condition around a block",
                    String::new(),
                    format!(
                        "let s = {};",
                        nested(count, &|k, s| format!(
                            "if a + {k} > b {{ let x{k} = {}; {s} }} else {{ {k} }}",
                            either(k)
                        ))
                    ),
                ),
                (
                    "invariants",
                    String::new(),
                    format!(
                        "let mut s = 0; while s < 9 {} {{ s += 1; }};",
                        clauses("invariant", "s")
                    ),
                ),
                (
                    "what a function promises",
                    format!(
                        "fn promise(a: Int) -> Int {} {} {{ 7 }}\n",
                        clauses("requires", "a"),
                        clauses("ensures", "result")
                    ),
                    "let s = promise(1) + promise(2);".to_string(),
                ),
                (
                    "a loop in a loop",
                    String::new(),
                    format!(
                        "let mut s = 0; {}",
                        nested(count / 2, &|k, inner| format!(
                            "for i{k} in 0..a {{ if i{k} > s {{ s = i{k}; }}; {inner}; }}"
                        )) + ";"
                    ),
                ),
                (
                    "a function in a function",
                    (0..5).fold(
                        format!(
                            "fn f0(x: Int) -> Int {{ {} }}\n",
                            either(0).replace(['a', 'b'], "x")
                        ),
                        |text, k| {
                            let call = |_| format!("f{k}(x)");
                            format!(
                                "{text}fn f{}(x: Int) -> Int {{ {} }}\n",
                                k + 1,
                                list(count, " + ", &call)
                            )
                        },
                    ),
                    "let s = f5(a);".to_string(),
                ),
            ];
            for (name, items, body) in cases {
                let (work, is_proved) = work(name, &items, &body);
                println!("{count} {name}: {work}");
                // The walk stops when it did four times as much as it should.
                assert!(work < 5 * MAX_EFFORT, "{count} {name}: {work}");
                // With too many ways, a clause can stay a check.
                assert!(is_proved || count > 24, "{count} {name}: {work}");
            }
        }
    }
}
