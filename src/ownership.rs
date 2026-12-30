//! Ownership (ADR 0002): resource handles and values with a `drop` method have
//! one owner, and data gets a second one only where the program needs it.
//!
//! A resource handle (`Map`, `FileHandle`, a future, ...), a value of a type
//! with a `drop` method and every value that contains one of them has a single
//! owner. Such values are *unique*. The names in this file say "handle" for all
//! of them. This pass follows them through each function: it reports a use
//! after a move (`E1277`), a move of a borrowed value (`E1278`), a move out of
//! something that keeps its value, or a change of it through a second name
//! (`E1327`, `lost_changes.rs`), and a generic call that would copy a unique
//! value (`E1328`). The same walk follows the references to values of
//! every type (`loans.rs`).
//!
//! Data can have several owners, so a second one is no error. [`analyze_data`]
//! follows data: for each parameter it finds out whether the function borrows
//! or takes it, and for each value that something keeps, whether the value can
//! be handed over or needs a second owner.
//!
//! It also decides what each function does with its parameters, because a
//! signature does not say it: a call *takes over* an argument when the callee
//! closes it, stores it, changes it or passes it on to something that does, and
//! only *uses* it otherwise. A result can be the argument itself (`map.insert`
//! returns its map); keeping such a result moves the argument, and dropping it
//! leaves the argument where it was. The code generator reads the same
//! summaries, and the expressions that move a value out of a place
//! (`ir::Program::ownership`).
//!
//! The pass runs on the final IR, after the driver applied what the type
//! checker resolved, and uses the checker's type of every expression.

use std::cell::{Cell, RefCell};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::ast::{
    copied_storage, is_dereference, render_field_access, render_place, BOX_CELL_FIELD, DEREF_FIELD,
    DISCARD_BINDING, ELEMENT_STEP, REFERENCE_FIELD,
};
use crate::diagnostics::{Diagnostic, DiagnosticSpan};
use crate::ir;
use crate::package_loader::Sources;
use crate::parser::is_destructured_temporary;
use crate::projection;
use crate::span::Span;
use crate::type_names::shown_string;
use crate::typecheck::TypecheckOutput;

use loans::{join_loans, Access, Broken, Loans};
use must_end::{duties_in, Duties, Exit, InFlight, Owed, OwnedParam, Protocol};

mod calls;
mod changes;
mod data;
mod drop_effects;
mod intrinsics;
mod loans;
mod lost_changes;
mod map_values;
mod modes;
mod must_end;
mod no_share;
mod report;
mod used_up;

pub use calls::{call_plan, CallModes};
pub use changes::{
    captures_a_variable, changing_closures, lend_changed_parameters, CapturedChange,
    ChangingClosures, Edit, HiddenChange, Limits, Obstacle, Repair,
};
pub use data::{
    analyze_data, check_captured_references, DataOwnership, Keeper, KeptValue, Share, ShareReason,
};
pub use drop_effects::{
    check_drop_circles, drop_effects, has_drop_with_effects, DropEffects, DropPoint, Ending,
};
pub use intrinsics::known_summary;
pub use modes::{parameter_modes, parameter_modes_after_analysis, Mode, ParameterMode, ValueKind};
pub use must_end::{ending_methods, MUST_END};
pub(crate) use must_end::{names_with, with_article};
pub use no_share::{check_no_share, NO_SHARE};
pub use report::{
    all_shares, keeper_words, owner_words, pair_shares, render_share_report, share_report, KeptBy,
    ShareEntry, ShareFacts,
};

/// The std types that the compiler closes when their owner goes away.
pub const HANDLE_TYPES: &[&str] = &[
    "Arc",
    "Async",
    "AsyncReadySet",
    "ByteBuffer",
    "FileHandle",
    "IntMutex",
    "IntRwLock",
    "Map",
    "ProcHandle",
    "Secret",
    "Set",
    "TcpListener",
    "TcpStream",
    "TlsServer",
    "TlsStream",
    "UdpSocket",
];

/// The std types whose values share one object of the runtime. The object
/// counts them, and the last one to go away closes it.
pub const COUNTED_TYPES: &[&str] = &[
    "AsyncAcceptOp",
    "AsyncFsBoolOp",
    "AsyncFsBytesOp",
    "AsyncFsTextOp",
    "AsyncIntOp",
    "AsyncStringOp",
    "AtomicBool",
    "AtomicInt",
    "Mutex",
    "Receiver",
    "RwLock",
    "Sender",
    "Task",
    "ThreadLocal",
];

/// Whether a program can implement `Drop` for this handle type of `std`. Not
/// for `Async`, because generated code runs no `drop` for a future, and not
/// for `Set`, because its functions move the map inside out of it.
pub fn handle_can_have_drop(name: &str) -> bool {
    HANDLE_TYPES.contains(&name) && !matches!(name, "Async" | "Set")
}

/// What the compiler has to do for the owners of a value (ADR 0002). The
/// variants are in the order in which a part decides about the whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ValueCategory {
    /// Copied bit by bit; nothing to release.
    Plain,
    /// Lives in heap blocks that several owners can share.
    Data,
    /// A resource handle, a future, a value of a type with a `drop` method, or
    /// something that contains one of them: it has exactly one owner.
    Unique,
}

/// The category of the types that no declaration explains; `None` for a type
/// whose parts decide, such as a struct or `Option`. A `Vec` is at least data,
/// and its elements can make it unique. `name` has no module path and no type
/// arguments.
pub fn category_of_name(name: &str) -> Option<ValueCategory> {
    if HANDLE_TYPES.contains(&name) {
        return Some(ValueCategory::Unique);
    }
    match name {
        "String" | "Fn" | "dyn" => Some(ValueCategory::Data),
        _ if COUNTED_TYPES.contains(&name) => Some(ValueCategory::Data),
        "()" | "!" | "Bool" | "Char" | "Int" | "ISize" | "USize" | "Int8" | "Int16" | "Int32"
        | "Int64" | "Int128" | "UInt" | "UInt8" | "UInt16" | "UInt32" | "UInt64" | "UInt128"
        | "Float" | "Float32" | "Float64" | "Ref" | "RefMut" => Some(ValueCategory::Plain),
        _ => None,
    }
}

/// The type of the field `guard_kind` of a `MutexGuard`. This field stands for
/// the right to give the lock back, so it has one owner, and the guard with it.
const LOCK_RIGHT: &str = "GuardKind";

/// The name of tuples in patterns.
const TUPLE_PATTERN: &str = "Tuple";

/// The calls a `for` loop turns into: one before the loop, and one for each
/// round.
pub(crate) const FOR_ITERATOR: &str = "aic_for_into_iter";
pub(crate) const FOR_NEXT: &str = "aic_for_next_iter";

/// Loop bodies are analyzed until the state at the loop head stops changing.
/// Each round can only add moves, so a few rounds are enough; the limit only
/// guards against a mistake in the join.
const MAX_LOOP_ROUNDS: usize = 12;

/// The longest field path in a function summary. A longer one stands for the
/// whole value at this depth. Only a recursive type has paths without end.
const MAX_SUMMARY_PATH: usize = 16;

/// The parts of the value of an expression, as field paths, that move out of
/// the place it names. The empty path stands for the whole value.
pub type MovedParts = BTreeSet<Vec<String>>;

/// What identifies a binding: the kind of its declaration, the symbol or the node, and the
/// name.
pub type BindingKey = (u8, u32, String);

/// What a variable with a handle stands for, when it is not the only way to its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum NameFor {
    /// The value came in through a parameter.
    Argument,
    /// Something else keeps the value, on one path at least.
    KeptValue,
}

/// The result of the pass, for the code generator.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ownership {
    pub functions: BTreeMap<ir::SymbolId, FnOwnership>,
    /// The expressions that move a value out of a place. Every other
    /// expression that names a place leaves the value there. For a closure,
    /// the paths are the names of the variables that move into it.
    pub moves: BTreeMap<ir::NodeId, MovedParts>,
    /// Arguments that their call returns, in a variable that owns its value on one path
    /// and is a name for a kept value on another one. The callee gets a second owner of
    /// these parts, because the result can outlive the variable.
    pub shares: BTreeMap<ir::NodeId, MovedParts>,
    /// The arguments with a single owner that the same call can close through a `RefMut`,
    /// as in `with(v[0], &mut v)`. The call needs an owner of its own for them.
    pub overlaps: BTreeSet<ir::NodeId>,
    /// The variables that can stand for a value which another place or the caller has too.
    pub names: BTreeMap<BindingKey, NameFor>,
    /// The same for data; empty until [`analyze_data`] runs.
    pub data: DataOwnership,
    /// The modes that generated code uses; empty until the caller of the code
    /// generator adds the result of [`call_plan`].
    pub calls: CallModes,
    /// Where generated code borrows, from [`call_plan`] too.
    pub borrows: Borrows,
    /// The functions that C code can call. An executable has none.
    pub exported: BTreeSet<ir::SymbolId>,
    /// The functions that get code also when nothing calls them.
    pub with_code: BTreeSet<ir::SymbolId>,
    /// Set by [`Ownership::count_every_copy`].
    pub counts_every_copy: bool,
    /// A closure captured a reference, see [`check_captured_references`].
    pub captures_references: bool,
}

impl Ownership {
    /// Uses no fact that saves the count of a copy: borrowed parameters,
    /// borrowed names and the values that a last use hands over (`last_use.rs`
    /// and the code generator read the flag). Then a value of a data type is
    /// released only when each of its owners has let go of it, whatever the
    /// analysis found out. The memory gates compare every program with this
    /// build of it.
    ///
    /// A program can see when the last copy of a channel or a lock goes. So the
    /// facts about values that hold one stay in use (`borrows_value` and
    /// `type_is_transferable` in the code generator), and these values end at
    /// the same time in both builds.
    pub fn count_every_copy(&mut self) {
        for mode in self.calls.values_mut().flatten() {
            if *mode == ParamMode::Use {
                *mode = ParamMode::Count;
            }
        }
        self.counts_every_copy = true;
    }
}

/// Where generated code can use a value of a data type at the place of its
/// owner. Whatever is missing here owns its value, which is always right.
/// `last_use.rs` checks each entry against the program that the code generator
/// gets, and the code generator checks that the owner lives long enough.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Borrows {
    /// `let` bindings that stand for the place of their value.
    pub lets: BTreeSet<ir::SymbolId>,
    /// The same for the names in patterns. For a name in several alternatives
    /// of an or-pattern, this is the first one.
    pub patterns: BTreeSet<ir::NodeId>,
    /// `if` and `match` expressions whose value stays where it is on every
    /// path.
    pub branches: BTreeSet<ir::NodeId>,
    /// Calls whose result is an element in the place where the `Vec` keeps it.
    /// The `Vec` is the first argument, or the receiver.
    pub elements: BTreeMap<ir::NodeId, ElementRead>,
    /// Closures that borrow what they capture.
    pub closures: BTreeSet<ir::NodeId>,
    /// The hidden iterators of the `for` loops over a `Vec`.
    pub loops: BTreeMap<ir::SymbolId, LoopMode>,
    /// The places in the new value of an assignment that are the assigned place
    /// itself, and whose value can move out: `v[i]` in `v[i] = change(v[i]);`.
    /// `true` when a later operand of the same expression needs the place too, so
    /// that the value moves only after all operands.
    pub refilled: BTreeMap<ir::NodeId, bool>,
}

/// The functions of `std.vec` that read an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementRead {
    Get,
    First,
    Last,
    /// `map.get`: the value stays in the map.
    MapGet,
}

/// How a `for` loop goes through a `Vec` of data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopMode {
    /// The `Vec` belongs to someone else, and the loop reads its elements.
    Borrow,
    /// The loop owns the `Vec` and reads its elements.
    Own,
    /// The loop owns the `Vec` and moves its elements out.
    HandOver,
    /// Only the loop sees the `Vec` from `string.split` or `char.chars`. It owns the
    /// text and produces one string or character at a time without building the `Vec`.
    Parts,
}

/// What a call does with one argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParamMode {
    /// The callee only uses the value; the caller stays its owner.
    #[default]
    Use,
    /// The callee takes the value over.
    Take,
    /// The callee only uses the value, but gets a copy of its own. Only
    /// [`Ownership::count_every_copy`] makes this mode, for generated code.
    Count,
}

/// What a function does with the handles it gets and returns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FnOwnership {
    pub params: Vec<ParamMode>,
    /// Parameters whose handles the result can contain, with the field paths
    /// they come from. Keeping the result moves them out of the argument.
    pub returned: BTreeMap<usize, BTreeSet<Vec<String>>>,
    /// The parameters with one owner that the function changes, see `lost_changes.rs`. It
    /// takes them over, or they are in `returned`.
    pub changed: BTreeSet<usize>,
    /// Parameters the result only refers to: their owner does not change.
    pub viewed: BTreeSet<usize>,
    /// The parts of each parameter with a shared value that the function uses up, see
    /// `used_up.rs`.
    uses_up: BTreeMap<usize, BTreeSet<Vec<String>>>,
    /// The parts of each parameter that are a `Map` or `Set` and get other entries, see
    /// `changes.rs`.
    changes: BTreeMap<usize, BTreeSet<Vec<String>>>,
    /// The parts of each parameter that the function reads. A caller can pass
    /// a value whose other parts were moved out.
    read: BTreeMap<usize, BTreeSet<Vec<String>>>,
    /// The result refers to a value that something else keeps, such as the
    /// value inside an `Arc`.
    pub borrowed_result: bool,
    /// The maps in a borrowed result are those of its owner. `arc_get` and `tl_get` give
    /// each map a handle of its own instead, see [`Owner::Stored`].
    borrows_maps: bool,
    /// Whether the result can belong to the caller although it is a name for a kept value
    /// on another path. A result that comes from a parameter does not count.
    result_may_own: MayOwn,
    /// Type parameters whose values the body copies, with the reason.
    copied_type_params: BTreeMap<String, CopyReason>,
}

impl FnOwnership {
    pub fn takes(&self, index: usize) -> bool {
        self.params.get(index) == Some(&ParamMode::Take)
    }

    /// Whether the function uses up the shared value in this parameter.
    pub fn uses_up(&self, index: usize) -> bool {
        let parts = self.uses_up.get(&index);
        parts.is_some_and(|parts| parts.contains(&Vec::new()))
    }

    /// Whether the function changes a `Map` or `Set` in this parameter.
    pub fn changes(&self, index: usize) -> bool {
        self.changes.contains_key(&index)
    }

    fn change(&mut self, index: usize, part: Vec<String>) {
        self.changes.entry(index).or_default().insert(part);
    }

    /// Returning a parameter takes it over.
    fn takes_or_returns(&self, index: usize) -> bool {
        self.takes(index) || self.returned.contains_key(&index)
    }

    fn take(&mut self, index: usize) {
        if self.params.len() <= index {
            self.params.resize(index + 1, ParamMode::Use);
        }
        self.params[index] = ParamMode::Take;
    }

    fn join(&mut self, other: &FnOwnership) {
        for (index, mode) in other.params.iter().enumerate() {
            if *mode == ParamMode::Take {
                self.take(index);
            }
        }
        let shorten = |path: &Vec<String>| path[..path.len().min(MAX_SUMMARY_PATH)].to_vec();
        for (index, paths) in &other.returned {
            self.returned
                .entry(*index)
                .or_default()
                .extend(paths.iter().map(shorten));
        }
        self.changed.extend(&other.changed);
        self.viewed.extend(other.viewed.iter().copied());
        for (index, parts) in &other.uses_up {
            let known = self.uses_up.entry(*index).or_default();
            known.extend(parts.iter().cloned());
        }
        for (index, parts) in &other.changes {
            let known = self.changes.entry(*index).or_default();
            known.extend(parts.iter().cloned());
        }
        for (index, paths) in &other.read {
            self.read
                .entry(*index)
                .or_default()
                .extend(paths.iter().map(shorten));
        }
        self.borrowed_result |= other.borrowed_result;
        self.borrows_maps |= other.borrows_maps;
        self.result_may_own.join(other.result_may_own);
        for (name, reason) in &other.copied_type_params {
            self.copied_type_params
                .entry(name.clone())
                .or_insert_with(|| reason.clone());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CopyReason {
    file: String,
    span: Span,
}

/// Analyzes every function of `program`, stores what each one does with its
/// handles and where they move in `program.ownership`, and returns the errors.
/// `sources` has the text of the files, for the code in a help text.
pub fn check(
    program: &mut ir::Program,
    checked: &TypecheckOutput,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
    sources: &Sources,
) -> Vec<Diagnostic> {
    let mut analysis = Analysis::new(program, checked, file, item_modules, module_files);
    analysis.sources = Some(sources);
    let changes = analysis.find_changes(program);
    analysis.solve_summaries();
    analysis.solve_duties();
    let (mut diagnostics, moves) = analysis.report();
    diagnostics.extend(analysis.report_changes(program, changes));
    let captures_references = analysis.captures_references.get();
    diagnostics.extend(analysis.check_core_impls());
    program.ownership = Ownership {
        functions: analysis.summaries,
        moves,
        shares: analysis.shares,
        overlaps: analysis.overlaps,
        names: analysis.names,
        data: DataOwnership::default(),
        calls: CallModes::new(),
        borrows: Borrows::default(),
        counts_every_copy: false,
        captures_references,
        exported: BTreeSet::new(),
        with_code: BTreeSet::new(),
    };
    diagnostics
}

/// The parts that [`Analysis::holds_at`] looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Counted {
    /// Handles, values with a `drop` method and values that must be ended.
    All,
    /// [`Self::All`] without the values that must be ended.
    NotMustEnd,
    /// [`Self::All`] without the elements of vectors.
    OutsideOfVec,
}

/// Whether a type holds a handle or a part with a `drop` method.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Holds {
    No,
    /// Only when one of these type parameters is bound to a unique type.
    Generic(BTreeSet<String>),
    Yes,
}

impl Holds {
    fn join(self, other: Holds) -> Holds {
        match (self, other) {
            (Holds::Yes, _) | (_, Holds::Yes) => Holds::Yes,
            (Holds::No, other) | (other, Holds::No) => other,
            (Holds::Generic(mut left), Holds::Generic(right)) => {
                left.extend(right);
                Holds::Generic(left)
            }
        }
    }

    fn any(&self) -> bool {
        *self != Holds::No
    }

    /// `None` when no value of the type holds a handle.
    fn only_if(self) -> Option<OnlyIf> {
        match self {
            Holds::No => None,
            Holds::Generic(params) => Some(Some(params)),
            Holds::Yes => Some(None),
        }
    }
}

type RootId = usize;

/// A binding, or the part of it at a path of field names. The payload of a
/// variant is the step `Variant.0`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    root: RootId,
    path: Vec<String>,
}

impl Place {
    fn root(root: RootId) -> Self {
        Place {
            root,
            path: Vec::new(),
        }
    }

    /// The place that an assignment to a local writes.
    fn assigned(root: RootId, path: &[ir::PlaceProjection]) -> Self {
        let steps = path.iter().map(|projection| match projection {
            ir::PlaceProjection::Field { name, .. } => name.clone(),
            ir::PlaceProjection::Index { .. } => ELEMENT_STEP.to_string(),
        });
        Place {
            root,
            path: steps.collect(),
        }
    }

    fn child(&self, step: impl Into<String>) -> Self {
        let mut path = self.path.clone();
        path.push(step.into());
        Place {
            root: self.root,
            path,
        }
    }

    fn join(&self, path: &[String]) -> Self {
        let mut joined = self.path.clone();
        joined.extend(path.iter().cloned());
        Place {
            root: self.root,
            path: joined,
        }
    }

    /// Whether `self` is `other` or a part of it.
    fn is_within(&self, other: &Place) -> bool {
        self.root == other.root && self.path.starts_with(&other.path)
    }

    fn overlaps(&self, other: &Place) -> bool {
        self.is_within(other) || other.is_within(self)
    }

    /// The first vector on the way to a place in an element.
    fn vector_around(&self) -> Option<Place> {
        let end = self.path.iter().position(|step| step == ELEMENT_STEP)?;
        Some(Place {
            root: self.root,
            path: self.path[..end].to_vec(),
        })
    }

    /// See [`copied_storage`].
    fn copied_storage(&self) -> Option<Place> {
        let path = copied_storage(&self.path)?.to_vec();
        Some(Place {
            root: self.root,
            path,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RootKind {
    Local,
    Param(usize),
    /// `&mut self`: the caller's value, updated in place.
    MutableSelf,
    /// The value of an expression that no binding owns.
    Temporary,
    /// A variable of the function around a closure.
    Captured,
}

#[derive(Debug, Clone)]
struct Root {
    key: BindingKey,
    name: String,
    ty: String,
    kind: RootKind,
    /// The places a pattern binding stands for: moving the binding moves
    /// them.
    origins: Places,
}

/// Places a value is in, with the expressions that read them.
type Places = BTreeMap<Place, BTreeSet<Source>>;

/// An expression that reads a place. When its value is taken, this is where
/// the generated code moves it out.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Source {
    node: ir::NodeId,
    /// The part of the expression's value that is in the place.
    part: Vec<String>,
    /// The expression is an argument, and the value a part of what the call
    /// returns.
    is_argument: bool,
}

/// Why a place no longer holds its value.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Moved {
    span: Span,
    how: MovedHow,
    only_if: OnlyIf,
}

/// The type parameters that decide whether a type holds a handle at all;
/// `None` when it certainly does.
type OnlyIf = Option<BTreeSet<String>>;

/// The owners of values that the current code only refers to.
type Views = BTreeMap<Owner, OnlyIf>;

fn join_views(views: &mut Views, more: impl IntoIterator<Item = (Owner, OnlyIf)>) {
    for (owner, only_if) in more {
        match views.entry(owner) {
            Entry::Vacant(entry) => {
                entry.insert(only_if);
            }
            Entry::Occupied(mut entry) => {
                let joined = match (entry.get(), only_if) {
                    (Some(known), Some(more)) => Some(known.union(&more).cloned().collect()),
                    _ => None,
                };
                entry.insert(joined);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MovedHow {
    /// Moved into a binding, a new value or a result.
    Value,
    Call(Taker),
    Closure,
    /// Used up by a `for` loop.
    Loop,
    /// Put into a list literal.
    List,
    /// The binding referred to a value of this owner, which is gone. When a
    /// call took the owner over, the second part tells which one.
    OwnerGone(String, Option<Taker>),
    /// The binding referred to a value in a map of this owner, and a call changed the
    /// map. See `map_values.rs`.
    MapChanged(String),
}

/// A call that takes an argument over.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Taker {
    /// The function, as the call names it.
    name: String,
    /// The parameter that gets the value. `None` when the body of the function
    /// is not known, or does not show where it keeps the value.
    param: Option<KeptParam>,
    /// The call is one of a trait method, and `param` belongs to one of its
    /// implementations, not always to the one that runs.
    is_any_implementation: bool,
}

impl Taker {
    /// A call that nobody can look into.
    fn unknown(name: &str) -> Self {
        Taker {
            name: name.to_string(),
            param: None,
            is_any_implementation: false,
        }
    }
}

/// A parameter that a function keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct KeptParam {
    function: ir::SymbolId,
    index: usize,
    /// The result contains it. Otherwise the function takes it over.
    returned: bool,
}

/// Where a function keeps a parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
struct KeptAt {
    span: Span,
    how: KeptHow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum KeptHow {
    Moved(MovedHow),
    Returned,
    /// The future of an `async fn` owns all parameters.
    Future,
    /// The method ends the value, see `must_end.rs`.
    Ends,
    /// The function changes the value, in a variable with this name.
    Changed(String),
}

/// The owner of a value that the current code only refers to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    Place(Place),
    /// The closure whose body is checked.
    Closure,
    /// An `Arc` or a thread-local. Whoever reads the value gets maps of its own.
    Stored,
    Other(String),
}

/// A handle that came in through a parameter.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Carried {
    param: usize,
    path: Vec<String>,
}

/// Why the generated code can have an owner in a place that is a name for a kept value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct MayOwn {
    /// On some path nobody else owns the value, or a part of it.
    alone: bool,
    /// The value comes out of a map. When another thread can remove the entry, the place
    /// is a second owner, and the last one closes the value.
    counted: bool,
}

impl MayOwn {
    const ALONE: MayOwn = MayOwn {
        alone: true,
        counted: false,
    };

    fn any(self) -> bool {
        self.alone || self.counted
    }

    fn join(&mut self, other: MayOwn) {
        self.alone |= other.alone;
        self.counted |= other.counted;
    }
}

/// What the analysis knows about the value of an expression that can hold a
/// handle. All parts can be present at once: they are the possibilities of
/// different branches, or the parts of one new value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Flow {
    /// Still in these places; taking the value moves it out of them.
    places: Places,
    /// Belongs to the expression itself.
    owned: bool,
    /// Whether the value, or a part of it, really has an owner here on some path.
    /// `owned` says less: it is also set for the result of a call that gives a view.
    may_own: MayOwn,
    /// Where the value of the path without another owner comes from.
    own_at: Option<Span>,
    /// Belongs to these owners; the value cannot be kept past them.
    views: Views,
    /// Handles of parameters inside an owned value.
    carried: BTreeSet<Carried>,
    /// Whether that is so on one path only: on another one the value is new.
    new_on_a_path: bool,
    /// What the value refers to, when it is a reference or a closure that
    /// captured one.
    borrows: Loans,
    /// The parts of the new value that the program has to end, see `must_end.rs`.
    owes: Duties,
}

impl Flow {
    fn owned() -> Self {
        Flow {
            owned: true,
            may_own: MayOwn::ALONE,
            ..Flow::default()
        }
    }

    /// The value of the expression at `span`, which a binding or a branch gets.
    fn of_new_value(mut self, span: Span) -> Self {
        if self.views.is_empty() && self.may_own.alone {
            self.own_at = self.own_at.or(Some(span));
        }
        self
    }

    fn join(&mut self, other: Flow) {
        let is_new = |flow: &Flow| flow.owned && flow.carried.is_empty() && flow.views.is_empty();
        self.new_on_a_path |= other.new_on_a_path
            || (is_new(self) && !other.carried.is_empty())
            || (is_new(&other) && !self.carried.is_empty());
        for (place, sources) in other.places {
            self.places.entry(place).or_default().extend(sources);
        }
        self.owned |= other.owned;
        self.may_own.join(other.may_own);
        self.own_at = self.own_at.or(other.own_at);
        join_views(&mut self.views, other.views);
        self.carried.extend(other.carried);
        join_loans(&mut self.borrows, other.borrows);
        self.owes.extend(other.owes);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct State {
    unreachable: bool,
    moved: BTreeMap<Place, Moved>,
    /// Shared values that a call used up.
    used_up: BTreeMap<Place, Moved>,
    /// Bindings that refer to a value of another owner.
    views: BTreeMap<RootId, Views>,
    /// Those of them that can own their value.
    may_own: BTreeMap<RootId, MayOwn>,
    /// Where bindings got a value of their own.
    own_at: BTreeMap<RootId, Span>,
    carried: BTreeMap<RootId, BTreeSet<Carried>>,
    /// Those of them that have a new value on another path.
    new_on_a_path: BTreeSet<RootId>,
    /// What the references refer to.
    loans: BTreeMap<RootId, Loans>,
    /// The references that must not be used any more.
    broken: BTreeMap<RootId, Broken>,
    /// The parts of `&mut self` that the method has given a new value.
    filled: BTreeSet<Place>,
    /// The values that the program has to end, see `must_end.rs`.
    owed: BTreeMap<Place, Owed>,
}

impl State {
    fn join(&mut self, other: State) {
        if other.unreachable {
            return;
        }
        if self.unreachable {
            *self = other;
            return;
        }
        // The value of a parameter on one path is a new one on the other, without a view.
        let is_new = |state: &State, root: &RootId| {
            !state.carried.contains_key(root) && !state.views.contains_key(root)
        };
        let names = self.carried.keys().chain(other.carried.keys());
        let new = names.filter(|root| is_new(self, root) || is_new(&other, root));
        let new: Vec<RootId> = new.copied().collect();
        self.new_on_a_path.extend(new);
        self.new_on_a_path.extend(&other.new_on_a_path);
        // Without a view, the binding owns its value on that path.
        let names = self.views.keys().chain(other.views.keys());
        let mixed =
            names.filter(|root| self.views.contains_key(root) != other.views.contains_key(root));
        let mixed: Vec<RootId> = mixed.copied().collect();
        let mixed = mixed.into_iter().map(|root| (root, MayOwn::ALONE));
        for (root, may_own) in mixed.chain(other.may_own) {
            self.may_own.entry(root).or_default().join(may_own);
        }
        for (root, span) in other.own_at {
            self.own_at.entry(root).or_insert(span);
        }
        for (place, moved) in other.moved {
            self.moved.entry(place).or_insert(moved);
        }
        for (place, used) in other.used_up {
            self.used_up.entry(place).or_insert(used);
        }
        for (root, owners) in other.views {
            join_views(self.views.entry(root).or_default(), owners);
        }
        for (root, carried) in other.carried {
            self.carried.entry(root).or_default().extend(carried);
        }
        for (root, loans) in other.loans {
            join_loans(self.loans.entry(root).or_default(), loans);
        }
        for (root, broken) in other.broken {
            self.broken.entry(root).or_insert(broken);
        }
        self.filled.retain(|place| other.filled.contains(place));
        for (place, owed) in other.owed {
            self.owed.entry(place).or_insert(owed);
        }
    }

    fn forget_root(&mut self, root: RootId) {
        self.moved.retain(|place, _| place.root != root);
        self.used_up.retain(|place, _| place.root != root);
        self.views.remove(&root);
        self.may_own.remove(&root);
        self.own_at.remove(&root);
        self.carried.remove(&root);
        self.new_on_a_path.remove(&root);
        self.loans.remove(&root);
        self.broken.remove(&root);
        self.owed.retain(|place, _| place.root != root);
    }
}

/// What happens to the value of an expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    Value,
    /// An expression statement, or a branch of one: nothing keeps the value.
    Nothing,
}

struct LoopFrame {
    label: Option<String>,
    /// Number of scopes outside the loop.
    depth: usize,
    breaks: State,
    continues: State,
    result: Flow,
    /// Number of values in `Walker::in_flight` outside the loop.
    in_flight: usize,
}

struct FnInfo<'a> {
    func: &'a ir::Function,
    file: String,
    module: Option<String>,
    /// The type whose `Drop::drop` this is.
    drops: bool,
}

struct StructFacts {
    generics: Vec<String>,
    fields: Vec<(String, String)>,
    /// The names that the invariant reads, among them its fields.
    invariant_reads: Option<BTreeSet<String>>,
}

struct EnumFacts {
    generics: Vec<String>,
    variants: Vec<(String, Option<String>)>,
}

struct Analysis<'a> {
    checked: &'a TypecheckOutput,
    types: BTreeMap<ir::TypeId, String>,
    structs: BTreeMap<String, Vec<StructFacts>>,
    enums: BTreeMap<String, Vec<EnumFacts>>,
    /// The types with a `Drop` impl, by name, with the type arguments of each
    /// impl and its type parameters.
    drop_types: BTreeMap<String, Vec<(Vec<String>, BTreeSet<String>)>>,
    functions: BTreeMap<ir::SymbolId, FnInfo<'a>>,
    /// The files of the structs with an invariant, by the index of the item.
    files_of_items: BTreeMap<usize, String>,
    by_name: BTreeMap<String, Vec<ir::SymbolId>>,
    /// The implementations a call of a trait method can reach.
    trait_methods: BTreeMap<ir::SymbolId, Vec<ir::SymbolId>>,
    traits: BTreeMap<String, drop_effects::TraitMethods>,
    summaries: BTreeMap<ir::SymbolId, FnOwnership>,
    /// Where the functions keep their parameters, for `E1277`. A place is
    /// recorded once, together with the mode in the summary. If it is a call,
    /// the place in the called function was there before, so following the
    /// calls comes to an end, also when functions call each other.
    kept_at: BTreeMap<KeptParam, KeptAt>,
    /// The functions with a body that handles go through.
    tracked: Vec<ir::SymbolId>,
    /// Whether a closure captured a reference.
    captures_references: Cell<bool>,
    /// Whether the name of a type alias can stand for a reference.
    alias_hides_reference: bool,
    /// The functions whose summaries were read, see `solve_summaries`.
    summaries_read: RefCell<BTreeSet<ir::SymbolId>>,
    /// The moves in each function without an error, from the last time that
    /// `solve_summaries` looked at it. Then all summaries it reads were final.
    moves_without_error: BTreeMap<ir::SymbolId, BTreeMap<ir::NodeId, MovedParts>>,
    /// See [`Ownership::shares`].
    shares: BTreeMap<ir::NodeId, MovedParts>,
    /// See [`Ownership::overlaps`].
    overlaps: BTreeSet<ir::NodeId>,
    /// See [`Ownership::names`].
    names: BTreeMap<BindingKey, NameFor>,
    /// The maps in the parameters of each function that it changes, from `changes.rs`.
    /// `solve_summaries` puts them into the summaries.
    changed_maps: BTreeMap<ir::SymbolId, BTreeSet<(usize, Vec<String>)>>,
    /// Answers of `holds`, by the type parameters in scope and the type.
    known_holds: RefCell<HashMap<BTreeSet<String>, HashMap<String, Holds>>>,
    /// Answers of `can_be_used_up`.
    known_used_up: RefCell<HashMap<String, bool>>,
    sources: Option<&'a Sources>,
    /// The types with `#[must_end(..)]`, by name.
    protocols: BTreeMap<String, Protocol>,
    /// Whether the walk looks for values that nobody ends, see `solve_duties`.
    follows_duties: bool,
    /// Answers of `duty`, as in `known_holds`.
    known_duties: RefCell<HashMap<BTreeSet<String>, HashMap<String, Holds>>>,
    /// The type parameters whose values a function loses.
    lost_type_params: BTreeMap<ir::SymbolId, BTreeMap<String, CopyReason>>,
}

/// The functions of a program in call order: a function comes after the ones
/// it calls, and functions that call each other form one group.
struct CallOrder {
    group: BTreeMap<ir::SymbolId, usize>,
    /// The functions that the calls in each body can reach.
    callees: BTreeMap<ir::SymbolId, BTreeSet<ir::SymbolId>>,
}

impl CallOrder {
    fn group_of(&self, symbol: ir::SymbolId) -> usize {
        self.group.get(&symbol).copied().unwrap_or(usize::MAX)
    }
}

impl<'a> Analysis<'a> {
    fn new(
        program: &'a ir::Program,
        checked: &'a TypecheckOutput,
        file: &str,
        item_modules: Option<&[Option<Vec<String>>]>,
        module_files: Option<&BTreeMap<String, String>>,
    ) -> Self {
        let item_origin = |index: usize| {
            let module = item_modules
                .and_then(|modules| modules.get(index))
                .and_then(|module| module.as_ref())
                .or(program.module.as_ref())
                .map(|module| module.join("."));
            let module_file = module
                .as_ref()
                .and_then(|module| module_files?.get(module))
                .cloned()
                .unwrap_or_else(|| file.to_string());
            (module_file, module)
        };
        let types: BTreeMap<_, _> = program
            .types
            .iter()
            .map(|def| (def.id, def.repr.clone()))
            .collect();
        let mut analysis = Analysis {
            checked,
            types,
            structs: BTreeMap::new(),
            enums: BTreeMap::new(),
            drop_types: BTreeMap::new(),
            functions: BTreeMap::new(),
            files_of_items: BTreeMap::new(),
            by_name: BTreeMap::new(),
            trait_methods: BTreeMap::new(),
            traits: drop_effects::methods_of_traits(program),
            summaries: BTreeMap::new(),
            kept_at: BTreeMap::new(),
            tracked: Vec::new(),
            captures_references: Cell::new(false),
            alias_hides_reference: (checked.type_aliases.values())
                .any(|(_, target)| target.contains("Ref")),
            summaries_read: RefCell::default(),
            moves_without_error: BTreeMap::new(),
            shares: BTreeMap::new(),
            overlaps: BTreeSet::new(),
            names: BTreeMap::new(),
            changed_maps: BTreeMap::new(),
            known_holds: RefCell::default(),
            known_used_up: RefCell::default(),
            sources: None,
            protocols: BTreeMap::new(),
            follows_duties: false,
            known_duties: RefCell::default(),
            lost_type_params: BTreeMap::new(),
        };
        let open = analysis.types.iter();
        let open = open.filter(|(_, ty)| projection::has_projection(ty));
        let known: Vec<_> = open
            .map(|(id, ty)| (*id, analysis.known(ty.clone())))
            .collect();
        analysis.types.extend(known);
        let mut implementations: BTreeMap<(String, String), Vec<ir::SymbolId>> = BTreeMap::new();
        for (index, item) in program.items.iter().enumerate() {
            match item {
                ir::Item::Struct(def) => {
                    let generics = generic_names(&def.generics);
                    let fields = def.fields.iter();
                    let fields = fields.map(|field| match generics.first() {
                        // What matters of a `Box` is the value in it.
                        Some(contents) if field.name == BOX_CELL_FIELD => {
                            (DEREF_FIELD.to_string(), contents.clone())
                        }
                        _ => (field.name.clone(), analysis.types[&field.ty].clone()),
                    });
                    let facts = StructFacts {
                        fields: fields.collect(),
                        generics,
                        invariant_reads: def.invariant.as_ref().map(names_in),
                    };
                    if def.invariant.is_some() {
                        let (file, _) = item_origin(index);
                        analysis.files_of_items.insert(index, file);
                    }
                    let structs = analysis.structs.entry(def.name.clone());
                    structs.or_default().push(facts);
                }
                ir::Item::Enum(def) => {
                    analysis
                        .enums
                        .entry(def.name.clone())
                        .or_default()
                        .push(EnumFacts {
                            generics: generic_names(&def.generics),
                            variants: def
                                .variants
                                .iter()
                                .map(|variant| {
                                    let payload =
                                        variant.payload.map(|ty| analysis.types[&ty].clone());
                                    (variant.name.clone(), payload)
                                })
                                .collect(),
                        })
                }
                ir::Item::Function(func) => analysis.add_function(item_origin(index), func, false),
                ir::Item::Impl(def) => {
                    // A type that cannot have a `drop` method has an error of
                    // its own; its values still have several owners.
                    let is_drop = !def.is_inherent
                        && last_segment(&def.trait_name) == "Drop"
                        && !checked.diagnostics.iter().any(|found| {
                            matches!(found.code.as_str(), "E1353" | "E1375")
                                && (found.spans.first()).is_some_and(|at| {
                                    (at.start, at.end) == (def.span.start, def.span.end)
                                })
                        });
                    let target = def
                        .target
                        .or_else(|| def.trait_args.first().copied())
                        .and_then(|ty| analysis.types.get(&ty).cloned());
                    if let (true, Some(target)) = (is_drop, &target) {
                        let target = analysis.expand(target);
                        analysis
                            .drop_types
                            .entry(last_segment(base_of(&target)).to_string())
                            .or_default()
                            .push((
                                type_args(&target),
                                generic_names(&def.generics).into_iter().collect(),
                            ));
                    }
                    for method in &def.methods {
                        analysis.add_function(item_origin(index), method, is_drop);
                        if !def.is_inherent {
                            implementations
                                .entry((
                                    last_segment(&def.trait_name).to_string(),
                                    method_name(&method.name).to_string(),
                                ))
                                .or_default()
                                .push(method.symbol);
                        }
                    }
                }
                ir::Item::Trait(_) => {
                    let (file, _) = item_origin(index);
                    analysis.files_of_items.insert(index, file);
                }
                ir::Item::Effect(_) => {}
            }
        }
        for item in &program.items {
            let ir::Item::Trait(def) = item else {
                continue;
            };
            for method in &def.methods {
                let key = (
                    last_segment(&def.name).to_string(),
                    method_name(&method.name).to_string(),
                );
                let found = implementations.get(&key).cloned().unwrap_or_default();
                analysis.trait_methods.insert(method.symbol, found);
            }
        }
        analysis.collect_protocols(program);
        analysis
    }

    fn add_function(
        &mut self,
        (file, module): (String, Option<String>),
        func: &'a ir::Function,
        drops: bool,
    ) {
        let info = FnInfo {
            func,
            file,
            module,
            drops,
        };
        self.functions.insert(func.symbol, info);
        self.by_name
            .entry(func.name.clone())
            .or_default()
            .push(func.symbol);
    }

    /// The functions that the calls in each body can reach, as far as names
    /// tell, and the groups of functions that call each other.
    fn call_order(&self) -> CallOrder {
        let mut callees: BTreeMap<ir::SymbolId, BTreeSet<ir::SymbolId>> = BTreeMap::new();
        for (symbol, info) in &self.functions {
            let found = callees.entry(*symbol).or_default();
            visit_block(&info.func.body, &mut |expr| {
                found.extend(self.reached_by(expr))
            });
        }
        CallOrder {
            group: call_groups(&callees),
            callees,
        }
    }

    /// The functions that `expr` calls itself.
    fn reached_by(&self, expr: &ir::Expr) -> Vec<ir::SymbolId> {
        let ir::ExprKind::Call {
            callee,
            args,
            symbol,
            ..
        } = &expr.kind
        else {
            return Vec::new();
        };
        if let Some(symbol) = symbol {
            return self.targets_of(*symbol);
        }
        let first = args.first();
        let first = first.and_then(|arg| self.checked.expr_types.get(&arg.node));
        let is_method = matches!(callee.kind, ir::ExprKind::FieldAccess { .. });
        self.named_targets(&callee_name(callee), first.map(String::as_str), is_method)
    }

    /// The functions a call without a resolved target can reach: the `next` of
    /// a range behind a `for` loop, or a method of a `dyn` value, where any
    /// implementation can run.
    fn named_targets(
        &self,
        name: &str,
        first_arg: Option<&str>,
        is_method_syntax: bool,
    ) -> Vec<ir::SymbolId> {
        let method = match name {
            // The checker names the method `iter` that a loop calls. Without one
            // the value is its own iterator.
            FOR_ITERATOR => return Vec::new(),
            FOR_NEXT => "next",
            _ if is_method_syntax => {
                let suffix = format!("::{name}");
                return self
                    .by_name
                    .iter()
                    .filter(|(candidate, _)| candidate.ends_with(&suffix))
                    .flat_map(|(_, symbols)| symbols.iter().copied())
                    .collect();
            }
            _ => return Vec::new(),
        };
        let ty = self.expand(first_arg.unwrap_or_default());
        let base = last_segment(base_of(&ty));
        self.function_named(&format!("{base}::{method}")).to_vec()
    }

    fn function_named(&self, name: &str) -> &[ir::SymbolId] {
        self.by_name
            .get(name)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// Computes the summary of every function in call order. Functions of one
    /// group depend on each other, so a function is analyzed again when a
    /// summary that it read has changed. This ends because a summary only ever
    /// grows.
    fn solve_summaries(&mut self) {
        let symbols: Vec<_> = self.functions.keys().copied().collect();
        for symbol in symbols {
            let func = self.functions[&symbol].func;
            let mut summary = FnOwnership {
                params: vec![ParamMode::Use; func.params.len()],
                ..FnOwnership::default()
            };
            let is_tracked = self.touches_handles(func) || self.touches_references(func);
            if !func.is_intrinsic && !func.is_extern && is_tracked {
                self.tracked.push(symbol);
            }
            for (param, part) in self.changed_maps.remove(&symbol).unwrap_or_default() {
                summary.change(param, part);
            }
            if let Some(known) = known_summary(&func.name) {
                summary.join(&known);
            } else if func.is_async {
                // The frame of the future owns what the call passes.
                summary.params.fill(ParamMode::Take);
                for (index, param) in func.params.iter().enumerate() {
                    let kept = KeptParam {
                        function: symbol,
                        index,
                        returned: false,
                    };
                    let at = KeptAt {
                        span: param.span,
                        how: KeptHow::Future,
                    };
                    self.kept_at.insert(kept, at);
                }
            }
            self.summaries.insert(symbol, summary);
        }
        let order = self.call_order();
        let mut pending: BTreeSet<_> = self
            .tracked
            .iter()
            .filter(|symbol| known_summary(&self.functions[symbol].func.name).is_none())
            .map(|symbol| (order.group_of(*symbol), *symbol))
            .collect();
        let mut readers: BTreeMap<ir::SymbolId, BTreeSet<ir::SymbolId>> = BTreeMap::new();
        while let Some((_, symbol)) = pending.pop_first() {
            let walked = Walker::analyze(self, &self.functions[&symbol], false);
            let (found, kept_at, shares) = (walked.summary, walked.kept_at, walked.shares);
            let overlaps = walked.overlaps;
            let names = walked.names;
            if walked.has_error {
                self.moves_without_error.remove(&symbol);
            } else {
                self.moves_without_error.insert(symbol, walked.moves);
            }
            self.shares.extend(shares);
            self.overlaps.extend(overlaps);
            for (key, name_for) in names {
                let known = self.names.entry(key).or_insert(name_for);
                *known = name_for.max(*known);
            }
            for callee in self.summaries_read.take() {
                readers.entry(callee).or_default().insert(symbol);
            }
            let summary = self.summaries.get_mut(&symbol).expect("summary exists");
            let before = summary.clone();
            summary.join(&found);
            for (kept, at) in kept_at {
                self.kept_at.entry(kept).or_insert(at);
            }
            if *summary != before {
                let again = readers.get(&symbol).into_iter().flatten();
                pending.extend(again.map(|reader| (order.group_of(*reader), *reader)));
            }
        }
    }

    fn report(&mut self) -> (Vec<Diagnostic>, BTreeMap<ir::NodeId, MovedParts>) {
        let mut diagnostics = Vec::new();
        let mut moves = BTreeMap::new();
        let mut known = std::mem::take(&mut self.moves_without_error);
        for symbol in &self.tracked {
            if let Some(found) = known.remove(symbol) {
                moves.extend(found);
                continue;
            }
            let found = Walker::analyze(self, &self.functions[symbol], true);
            diagnostics.extend(found.diagnostics.into_values());
            moves.extend(found.moves);
        }
        (diagnostics, moves)
    }

    /// Whether any value in the function can hold a handle, or a shared value that
    /// a call uses up. Most functions have none and need no analysis.
    fn touches_handles(&self, func: &ir::Function) -> bool {
        let generics: BTreeSet<_> = func.generics.iter().map(|g| g.name.clone()).collect();
        let holds = |ty: &str| self.holds(ty, &generics).any() || self.can_be_used_up(ty);
        if func
            .params
            .iter()
            .any(|param| self.types.get(&param.ty).is_some_and(|ty| holds(ty)))
        {
            return true;
        }
        let mut found = false;
        visit_block(&func.body, &mut |expr| {
            found |= self
                .checked
                .expr_types
                .get(&expr.node)
                .is_some_and(|ty| holds(ty));
        });
        found
    }

    fn holds(&self, ty: &str, generics: &BTreeSet<String>) -> Holds {
        let known = self.known_holds.borrow();
        let types = known.get(generics);
        if let Some(holds) = types.and_then(|types| types.get(ty)) {
            return holds.clone();
        }
        drop(known);
        let holds = self.holds_at(ty, generics, Counted::All, &mut Vec::new());
        let mut known = self.known_holds.borrow_mut();
        let types = known.entry(generics.clone()).or_default();
        types.insert(ty.to_string(), holds.clone());
        holds
    }

    /// Whether maps and sets are the only parts of `ty` with one owner. A read of such a
    /// value from an `Arc` or a thread-local has nothing that belongs to somebody else.
    fn has_only_own_maps(&self, ty: &str, generics: &BTreeSet<String>) -> bool {
        let mut seen = BTreeSet::new();
        let mut open = vec![ty.to_string()];
        while let Some(ty) = open.pop() {
            let ty = self.expand(&ty);
            if !self.holds(&ty, generics).any() || !seen.insert(ty.clone()) {
                continue;
            }
            let short = short_name(&ty);
            let is_map = matches!(short, "Map" | "Set");
            if generics.contains(base_of(&ty))
                || projection::is_projection(&ty)
                || self.has_drop(&ty, generics)
                || self.must_be_ended(&ty, generics)
                || (!is_map && self.category_of_name(short) == Some(ValueCategory::Unique))
            {
                return false;
            }
            let args = type_args(&ty);
            open.extend(self.declared_parts(short, &args));
            open.extend(args);
        }
        true
    }

    /// Whether a value of type `ty` has a part with one owner outside of its vectors. A
    /// vector counts its owners, so its elements stay until the last one goes.
    fn has_lone_part(&self, ty: &str, generics: &BTreeSet<String>) -> bool {
        self.holds_at(ty, generics, Counted::OutsideOfVec, &mut Vec::new())
            .any()
    }

    fn holds_at(
        &self,
        ty: &str,
        generics: &BTreeSet<String>,
        counted: Counted,
        open: &mut Vec<String>,
    ) -> Holds {
        let ty = ty.trim();
        if projection::is_projection(ty) {
            return Holds::Generic(BTreeSet::from([ty.to_string()]));
        }
        let base = base_of(ty);
        if generics.contains(base) {
            return Holds::Generic(BTreeSet::from([base.to_string()]));
        }
        let short = short_name(ty);
        match self.category_of_name(short) {
            Some(ValueCategory::Unique) => return Holds::Yes,
            Some(_) => return Holds::No,
            None => {}
        }
        if self.has_drop(ty, generics)
            || (counted != Counted::NotMustEnd && self.must_be_ended(ty, generics))
        {
            return Holds::Yes;
        }
        if short == "Vec" && counted == Counted::OutsideOfVec {
            return Holds::No;
        }
        let args = type_args(ty);
        if matches!(short, "Vec" | "Tuple" | "Option" | "Result") {
            return args.iter().fold(Holds::No, |found, arg| {
                found.join(self.holds_at(arg, generics, counted, open))
            });
        }
        if open.iter().any(|seen| seen == ty) || open.len() > 24 {
            return Holds::No;
        }
        open.push(ty.to_string());
        let parts = self.declared_parts(short, &args);
        let found = parts.iter().fold(Holds::No, |found, part| {
            found.join(self.holds_at(part, generics, counted, open))
        });
        open.pop();
        found
    }

    /// The type that the alias `short` stands for, or the types of all fields and
    /// payloads of the declared type `short`.
    fn declared_parts(&self, short: &str, args: &[String]) -> Vec<String> {
        if let Some((params, target)) = self.alias(short) {
            return vec![self.substitute(target, params, args)];
        }
        let mut parts = Vec::new();
        for def in self.structs.get(short).into_iter().flatten() {
            let fields = def.fields.iter();
            parts.extend(fields.map(|(_, field)| self.substitute(field, &def.generics, args)));
        }
        for def in self.enums.get(short).into_iter().flatten() {
            let payloads = def
                .variants
                .iter()
                .filter_map(|(_, payload)| payload.as_ref());
            parts.extend(payloads.map(|ty| self.substitute(ty, &def.generics, args)));
        }
        parts
    }

    /// Whether `GuardKind` is the type of `std.concurrent` and not one of the
    /// program.
    fn is_lock_right_declared(&self) -> bool {
        let defs = self.enums.get(LOCK_RIGHT).into_iter().flatten();
        defs.flat_map(|def| &def.variants)
            .any(|(name, _)| name == "RwLockWriteGuardKind")
    }

    fn is_lock_right(&self, ty: &str) -> bool {
        short_name(ty) == LOCK_RIGHT && self.is_lock_right_declared()
    }

    /// [`category_of_name`], unless a type with the name of a primitive one is
    /// declared: then the parts of that type decide.
    fn category_of_name(&self, short: &str) -> Option<ValueCategory> {
        if self.is_lock_right(short) {
            return Some(ValueCategory::Unique);
        }
        let category = category_of_name(short)?;
        let is_declared = self.structs.contains_key(short) || self.enums.contains_key(short);
        let is_primitive = category != ValueCategory::Unique
            && !COUNTED_TYPES.contains(&short)
            && !matches!(short, "Fn" | "Ref" | "RefMut");
        (!(is_declared && is_primitive)).then_some(category)
    }

    fn type_of_id(&self, id: ir::TypeId) -> String {
        self.types
            .get(&id)
            .cloned()
            .unwrap_or_else(|| "<?>".to_string())
    }

    /// The type of an expression: the checker's, or what the parts tell when it
    /// has none. `local_type` gives the types of the bindings in scope.
    fn expr_type(&self, expr: &ir::Expr, local_type: &dyn Fn(&str) -> Option<String>) -> String {
        if let Some(ty) = self.checked.expr_types.get(&expr.node) {
            return ty.clone();
        }
        match &expr.kind {
            ir::ExprKind::Var(name) => local_type(name).unwrap_or_default(),
            ir::ExprKind::FieldAccess { base, field } => self
                .field_type(&self.expr_type(base, local_type), field)
                .unwrap_or_default(),
            ir::ExprKind::StructInit { name, .. } => name.clone(),
            ir::ExprKind::Block { block } | ir::ExprKind::UnsafeBlock { block } => block
                .tail
                .as_ref()
                .map(|tail| self.expr_type(tail, local_type))
                .unwrap_or_else(|| "()".to_string()),
            ir::ExprKind::Call {
                symbol: Some(symbol),
                ..
            } => self
                .functions
                .get(symbol)
                .map(|info| self.type_of_id(info.func.ret_type))
                .unwrap_or_default(),
            _ => String::new(),
        }
    }

    fn alias(&self, name: &str) -> Option<(&[String], &str)> {
        self.checked
            .type_aliases
            .get(name)
            .map(|(params, target)| (params.as_slice(), target.as_str()))
    }

    /// Replaces the type parameters `params` in `ty` with `args`. That can say what an
    /// associated type in it is.
    fn substitute(&self, ty: &str, params: &[String], args: &[String]) -> String {
        self.known(substitute(ty, params, args))
    }

    /// `ty` with what the `impl` blocks say about the associated types in it.
    fn known(&self, ty: String) -> String {
        if !projection::has_projection(&ty) {
            return ty;
        }
        self.checked.projections.known(self.without_aliases(&ty))
    }

    fn without_aliases(&self, ty: &str) -> String {
        let ty = self.target_of_alias(ty);
        let args = type_args(&ty);
        if args.is_empty() {
            return ty;
        }
        let args: Vec<_> = args.iter().map(|arg| self.without_aliases(arg)).collect();
        format!("{}[{}]", base_of(&ty), args.join(", "))
    }

    fn target_of_alias(&self, ty: &str) -> String {
        let mut current = ty.trim().to_string();
        for _ in 0..16 {
            let Some((params, target)) = self.alias(last_segment(base_of(&current))) else {
                break;
            };
            current = substitute(target, params, &type_args(&current));
        }
        current
    }

    fn expand(&self, ty: &str) -> String {
        self.known(self.target_of_alias(ty))
    }

    fn field_type(&self, ty: &str, field: &str) -> Option<String> {
        let ty = self.expand(ty);
        let args = type_args(&ty);
        let short = last_segment(base_of(&ty));
        if short == "Tuple" {
            return args.get(field.parse::<usize>().ok()?).cloned();
        }
        let is_element = field == ELEMENT_STEP && short == "Vec";
        if field == REFERENCE_FIELD || is_element {
            return args.into_iter().next();
        }
        self.structs.get(short)?.iter().find_map(|def| {
            let (_, field_ty) = def.fields.iter().find(|(name, _)| name == field)?;
            Some(self.substitute(field_ty, &def.generics, &args))
        })
    }

    /// The payload type of a variant; `None` when it has no payload.
    fn payload_type(&self, ty: &str, variant: &str) -> Option<String> {
        let ty = self.expand(ty);
        let args = type_args(&ty);
        let short = last_segment(base_of(&ty));
        let variant = last_segment(variant);
        match (short, variant) {
            ("Option", "Some") | ("Result", "Ok") => return args.first().cloned(),
            ("Result", "Err") => return args.get(1).cloned(),
            _ => {}
        }
        self.enums.get(short)?.iter().find_map(|def| {
            let (_, payload) = def.variants.iter().find(|(name, _)| name == variant)?;
            Some(self.substitute(payload.as_ref()?, &def.generics, &args))
        })
    }

    fn is_variant(&self, name: &str) -> bool {
        let variant = last_segment(name);
        matches!(variant, "Some" | "None" | "Ok" | "Err")
            || self
                .enums
                .values()
                .flatten()
                .any(|def| def.variants.iter().any(|(name, _)| name == variant))
    }

    /// Whether values of `ty` run a `drop` method. In a generic function,
    /// `Wrapper[T]` counts when any instance of `Wrapper` has one.
    fn has_drop(&self, ty: &str, generics: &BTreeSet<String>) -> bool {
        if self.drop_types.is_empty() {
            return false;
        }
        let ty = self.expand(ty);
        let name = last_segment(base_of(&ty));
        // `drop` only runs for structs, enums and handles.
        if matches!(name, "Vec" | "Tuple") {
            return false;
        }
        self.drop_types.get(name).is_some_and(|impls| {
            let args = type_args(&ty);
            impls.iter().any(|(target, params)| {
                self.args_match(target, params, &mut BTreeMap::new(), &args, generics)
            })
        })
    }

    /// Whether the type arguments `args` are `target` with a type for each name in
    /// `params`. `found` has the types that are known already.
    fn args_match(
        &self,
        target: &[String],
        params: &BTreeSet<String>,
        found: &mut BTreeMap<String, String>,
        args: &[String],
        generics: &BTreeSet<String>,
    ) -> bool {
        target.len() == args.len()
            && target.iter().zip(args).all(|(target, arg)| {
                let arg = self.expand(arg);
                if generics.contains(base_of(&arg)) || projection::is_projection(&arg) {
                    return true;
                }
                if params.contains(target) {
                    let known = found.entry(target.clone()).or_insert_with(|| arg.clone());
                    let is_open = |it: &String| crate::type_params::names(known, it);
                    return *known == arg || generics.iter().any(is_open);
                }
                let target = self.expand(target);
                short_name(&target) == short_name(&arg)
                    && self.args_match(
                        &type_args(&target),
                        params,
                        found,
                        &type_args(&arg),
                        generics,
                    )
            })
    }

    /// Why a value of `ty` has one owner, when the reason is a `drop` method or
    /// `#[must_end(..)]` of the type or of a part, and not a resource handle that
    /// comes first.
    fn drop_reason(&self, ty: &str, generics: &BTreeSet<String>) -> Option<String> {
        let mut path = Vec::new();
        let (part_ty, which) = match self.unique_part(ty, generics, &mut path)? {
            UniquePart::Handle(_) => return None,
            UniquePart::Drop(part_ty) => (part_ty, "has a `drop` method"),
            UniquePart::MustEnd(part_ty) => (part_ty, "must be ended"),
        };
        let elements = path.last().is_some_and(|step| step == ELEMENT_STEP);
        if elements {
            path.pop();
        }
        let mut place = String::new();
        let mut in_box = false;
        for step in &path {
            if step == ELEMENT_STEP {
                if place.starts_with('*') {
                    place = format!("({place})");
                }
                place.push_str(ELEMENT_STEP);
            } else if place.is_empty() {
                // What the value itself holds needs no `*`.
                if step == DEREF_FIELD {
                    in_box = true;
                    continue;
                }
                place.push_str(step.strip_suffix(".0").unwrap_or(step));
            } else {
                let prefix = place.starts_with('*');
                place =
                    render_field_access(&place, prefix, step.strip_suffix(".0").unwrap_or(step));
            }
        }
        let part = match (elements, place.is_empty()) {
            (false, true) if in_box => "contents have".to_string(),
            (false, true) => {
                return Some(format!(
                    "'{part_ty}' {which}, so a value of it has one owner"
                ));
            }
            (false, false) => format!("part '{place}' has"),
            (true, true) => "elements have".to_string(),
            (true, false) => format!("part '{place}' has elements of"),
        };
        Some(format!(
            "'{ty}' has one owner: its {part} type '{part_ty}', which {which}"
        ))
    }

    /// The first part of `ty` that makes it unique. `path` gets the way there.
    fn unique_part(
        &self,
        ty: &str,
        generics: &BTreeSet<String>,
        path: &mut Vec<String>,
    ) -> Option<UniquePart> {
        if self.holds(ty, generics) != Holds::Yes || path.len() > MAX_SUMMARY_PATH {
            return None;
        }
        let ty = self.expand(ty);
        if self.has_drop(&ty, generics) {
            return Some(UniquePart::Drop(ty));
        }
        if self.must_be_ended(&ty, generics) {
            return Some(UniquePart::MustEnd(ty));
        }
        let short = short_name(&ty);
        if self.category_of_name(short) == Some(ValueCategory::Unique) {
            return Some(UniquePart::Handle(short.to_string()));
        }
        let args = type_args(&ty);
        let mut parts = Vec::new();
        match short {
            "Vec" => parts.extend(
                args.first()
                    .map(|arg| (ELEMENT_STEP.to_string(), arg.clone())),
            ),
            "Tuple" => {
                let elements = args.iter().enumerate();
                parts.extend(elements.map(|(index, arg)| (index.to_string(), arg.clone())));
            }
            "Option" => parts.extend(args.first().map(|arg| ("Some.0".to_string(), arg.clone()))),
            "Result" => {
                let payloads = ["Ok.0", "Err.0"].into_iter().zip(&args);
                parts.extend(payloads.map(|(step, arg)| (step.to_string(), arg.clone())));
            }
            _ => {
                for def in self.structs.get(short).into_iter().flatten() {
                    let fields = def.fields.iter();
                    parts.extend(fields.map(|(name, field)| {
                        (name.clone(), self.substitute(field, &def.generics, &args))
                    }));
                }
                for def in self.enums.get(short).into_iter().flatten() {
                    parts.extend(def.variants.iter().filter_map(|(name, payload)| {
                        let payload = self.substitute(payload.as_ref()?, &def.generics, &args);
                        Some((format!("{name}.0"), payload))
                    }));
                }
            }
        }
        for (step, part) in parts {
            path.push(step);
            let found = self.unique_part(&part, generics, path);
            if found.is_some() {
                return found;
            }
            path.pop();
        }
        None
    }

    /// The functions a call of `symbol` can reach. A trait method stands for
    /// all its implementations.
    fn targets_of(&self, symbol: ir::SymbolId) -> Vec<ir::SymbolId> {
        match self.trait_methods.get(&symbol) {
            Some(implementations) => implementations.clone(),
            None => vec![symbol],
        }
    }

    /// The first of these functions that shows where it keeps the parameter.
    fn kept_param(
        &self,
        functions: &[ir::SymbolId],
        index: usize,
        returned: bool,
    ) -> Option<KeptParam> {
        functions
            .iter()
            .map(|function| KeptParam {
                function: *function,
                index,
                returned,
            })
            .find(|kept| self.kept_at.contains_key(kept))
    }

    /// The parameter at the end of the calls that pass `kept` on. A trait method ends
    /// them, because its implementations can differ.
    fn last_kept_param(&self, kept: KeptParam) -> KeptParam {
        let mut last = kept;
        while let Some(KeptAt {
            how:
                KeptHow::Moved(MovedHow::Call(Taker {
                    param: Some(next),
                    is_any_implementation: false,
                    ..
                })),
            ..
        }) = self.kept_at.get(&last)
        {
            last = *next;
        }
        last
    }

    /// Whether the function is one of the program, which can change it, and does
    /// not return the parameter.
    fn can_stop_keeping(&self, kept: KeptParam) -> bool {
        let module = self.functions[&kept.function].module.as_deref();
        let is_std = module.is_some_and(|module| module == "std" || module.starts_with("std."));
        !kept.returned && !is_std
    }

    fn note_of_kept_param(&self, kept: KeptParam, last: KeptParam) -> (String, Span, String) {
        let info = &self.functions[&kept.function];
        let at = &self.kept_at[&kept];
        let function = &info.func.name;
        let param = &info.func.params[kept.index].name;
        let label = match &at.how {
            KeptHow::Returned => format!("'{function}' returns '{param}' here"),
            KeptHow::Future => {
                format!("'{function}' is an `async fn`: its future owns '{param}'")
            }
            KeptHow::Ends => format!("'{function}' ends '{param}'"),
            KeptHow::Changed(name) if name == param => {
                format!("'{function}' changes '{param}' here, so it takes the value over")
            }
            KeptHow::Changed(name) => {
                format!(
                    "'{function}' changes '{param}' here, as '{name}', so it takes the value over"
                )
            }
            KeptHow::Moved(MovedHow::Call(next)) => {
                let is_next_last =
                    next.is_any_implementation || next.param.is_none_or(|next| next == last);
                let end = if next.param.is_some_and(|next| next.returned) {
                    " and keeps the result, which contains it".to_string()
                } else if is_next_last {
                    ", which takes it over".to_string()
                } else {
                    let last = &self.functions[&last.function].func.name;
                    format!(", and the last function of these calls, '{last}', takes it over")
                };
                format!("'{function}' passes '{param}' to '{}' here{end}", next.name)
            }
            KeptHow::Moved(MovedHow::Closure) => {
                format!("'{function}' moves '{param}' into a closure here")
            }
            KeptHow::Moved(MovedHow::Loop) => {
                format!("'{function}' uses '{param}' up in a `for` loop here")
            }
            KeptHow::Moved(MovedHow::List) => {
                format!("'{function}' puts '{param}' into a list here")
            }
            KeptHow::Moved(MovedHow::Value | MovedHow::OwnerGone(..) | MovedHow::MapChanged(_)) => {
                format!("'{function}' keeps '{param}' here")
            }
        };
        (info.file.clone(), at.span, label)
    }

    /// `E1357`: comparing, hashing, showing and cloning a value only borrow it, so
    /// a method of a core trait must not take a value with one owner over.
    fn check_core_impls(&self) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        for (core, method) in self.checked.core_impls.methods() {
            let Some(info) = self.functions.get(&method) else {
                continue;
            };
            let summary = &self.summaries[&method];
            let taken = info.func.params.iter().enumerate().find(|(index, param)| {
                let holds = self.holds(&self.type_of_id(param.ty), &BTreeSet::new());
                summary.takes_or_returns(*index) && holds == Holds::Yes
            });
            let Some((index, param)) = taken else {
                continue;
            };
            let mut diagnostic = Diagnostic::error(
                "E1357",
                format!(
                    "'{}' takes '{}' over, but a method of `{}` only borrows its operands",
                    info.func.name,
                    param.name,
                    core.name()
                ),
                &info.file,
                param.span,
            )
            .with_help(format!(
                "values of type '{}' have one owner: read the fields of '{}' and let the caller keep the value",
                self.type_of_id(param.ty),
                param.name
            ));
            let kept = [false, true]
                .iter()
                .find_map(|returned| self.kept_param(&[method], index, *returned));
            if let Some(kept) = kept {
                let last = self.last_kept_param(kept);
                let (file, span, label) = self.note_of_kept_param(kept, last);
                Walker::note(Some(&mut diagnostic), &file, span, label);
            }
            diagnostics.push(diagnostic);
        }
        diagnostics
    }

    fn join_summaries(&self, symbols: &[ir::SymbolId]) -> FnOwnership {
        self.summaries_read.borrow_mut().extend(symbols);
        let mut joined = FnOwnership::default();
        for summary in symbols.iter().filter_map(|s| self.summaries.get(s)) {
            joined.join(summary);
        }
        if symbols.len() > 1 {
            // Type parameters of different functions have nothing in common.
            joined.copied_type_params.clear();
        }
        joined
    }
}

/// The help for a program that needs a second name for a file or a connection, because
/// several values use it.
pub(crate) fn how_to_share(name: &str) -> Option<String> {
    let what = match name {
        "FileHandle" => "a file",
        "TcpStream" | "TlsStream" => "a connection",
        "UdpSocket" => "a socket",
        _ => return None,
    };
    Some(format!(
        "to share {what} between several values, keep it in a `Mutex[{name}]`: see docs/agent-recipes/memory-ownership.md#share-one-connection"
    ))
}

/// What makes a type unique.
enum UniquePart {
    /// A resource handle or a future of this type.
    Handle(String),
    /// A value of this type, which has a `drop` method.
    Drop(String),
    /// A value of this type, which has `#[must_end(..)]`.
    MustEnd(String),
}

impl UniquePart {
    /// What has one owner, in a sentence about any value of the kind.
    fn describe(&self) -> &'static str {
        match self {
            UniquePart::Handle(_) => "a value with a resource handle",
            UniquePart::Drop(_) => "a value with a `drop` method",
            UniquePart::MustEnd(_) => "a value that must be ended",
        }
    }
}

/// The parts a call site needs from its callee.
struct Callee {
    name: String,
    is_list_literal: bool,
    /// The functions that the call can reach.
    targets: Vec<ir::SymbolId>,
    summary: FnOwnership,
    signature: Option<Signature>,
    has_receiver_base: bool,
    mutable_receiver: bool,
    /// The summary comes from the body of the one function the call can reach.
    body_known: bool,
}

impl Callee {
    /// The parts of an argument that must be there. A call that takes the
    /// argument over, or whose code is not known, needs all of it.
    fn parts_read(&self, index: usize) -> Vec<Vec<String>> {
        if !self.body_known || self.summary.takes(index) {
            return vec![Vec::new()];
        }
        let read = self.summary.read.get(&index);
        read.map(|paths| paths.iter().cloned().collect())
            .unwrap_or_default()
    }
}

struct Signature {
    generics: Vec<String>,
    params: Vec<String>,
}

struct Walker<'w, 'a> {
    analysis: &'w Analysis<'a>,
    info: &'w FnInfo<'a>,
    report: bool,
    generics: BTreeSet<String>,
    roots: Vec<Root>,
    /// A binding keeps its root when a loop body is analyzed again.
    root_ids: BTreeMap<(u8, u32, String), RootId>,
    scopes: Vec<BTreeMap<String, RootId>>,
    /// Roots each scope ends, in declaration order.
    scope_roots: Vec<Vec<RootId>>,
    state: State,
    /// The code that is analyzed now, for owners that end without a statement.
    here: Span,
    loops: Vec<LoopFrame>,
    /// The last state at the start of each loop. A loop in another one starts with it
    /// when the outer body is analyzed again. Without it, and with a pass that only
    /// repeats the last round, each level of nested loops doubles the work.
    heads: BTreeMap<*const ir::Block, State>,
    /// Bodies of closures around the current code.
    closures: usize,
    summary: FnOwnership,
    /// Where the function keeps its parameters: the first place for each.
    kept_at: BTreeMap<KeptParam, KeptAt>,
    diagnostics: BTreeMap<(usize, String, String), Diagnostic>,
    /// Whether there is an error, also when `report` is off.
    has_error: bool,
    moves: BTreeMap<ir::NodeId, MovedParts>,
    /// See [`Ownership::shares`].
    shares: BTreeMap<ir::NodeId, MovedParts>,
    /// See [`Ownership::overlaps`].
    overlaps: BTreeSet<ir::NodeId>,
    /// See [`Ownership::names`].
    names: BTreeMap<BindingKey, NameFor>,
    /// Arguments that the result of their call takes along, because something
    /// keeps the result. This is known only after the code behind the call was
    /// analyzed, so it comes from an earlier pass over the function.
    kept_arguments: BTreeMap<ir::NodeId, MovedParts>,
    /// The parts of parameters that the function changes, with the first place.
    changed_params: BTreeMap<Carried, KeptAt>,
    /// Places that got a new value, in the order of evaluation.
    replaced: Vec<(Place, Span)>,
    /// The places without a handle that got a new value or were changed.
    changed: Vec<(Place, Span)>,
    /// The `RefMut` variable that an argument passes on, by the root of the
    /// argument, see `hold_loans`.
    passed_on: BTreeMap<RootId, RootId>,
    /// The places behind references that the statements around the current code
    /// fill again, as in `*m = map.insert(*m, k, v)`, with the number of loops
    /// around the statement. Only they can give their value away.
    refilled: Vec<(Place, usize)>,
    /// Captured references through which their closure changes the place.
    changes_behind: BTreeSet<RootId>,
    /// How the function owns its parameters, for the values that must be ended.
    owned_params: Vec<OwnedParam>,
    /// The operands that the expressions around the current code have taken.
    in_flight: Vec<InFlight>,
    /// The values that the last move took out of their places.
    handed: Vec<(Place, Owed)>,
    /// The operand of the last `await`.
    awaited: Option<ir::NodeId>,
    /// The type parameters whose values the body loses.
    lost_type_params: BTreeMap<String, CopyReason>,
    /// The variables whose capture by a closure is an error of `must_end.rs`.
    refused_captures: BTreeSet<String>,
}

impl<'w, 'a> Walker<'w, 'a> {
    fn analyze(analysis: &'w Analysis<'a>, info: &'w FnInfo<'a>, report: bool) -> Self {
        let mut kept_arguments = BTreeMap::new();
        loop {
            let mut walker = Walker::new(analysis, info, report);
            walker.kept_arguments = std::mem::take(&mut kept_arguments);
            let known = walker.kept_arguments.clone();
            walker.run();
            if walker.kept_arguments == known {
                return walker;
            }
            kept_arguments = walker.kept_arguments;
        }
    }

    fn new(analysis: &'w Analysis<'a>, info: &'w FnInfo<'a>, report: bool) -> Self {
        let generics = info.func.generics.iter().map(|g| g.name.clone()).collect();
        Walker {
            analysis,
            info,
            report,
            generics,
            roots: Vec::new(),
            root_ids: BTreeMap::new(),
            scopes: Vec::new(),
            scope_roots: Vec::new(),
            state: State::default(),
            here: info.func.span,
            loops: Vec::new(),
            heads: BTreeMap::new(),
            closures: 0,
            summary: FnOwnership {
                params: vec![ParamMode::Use; info.func.params.len()],
                ..FnOwnership::default()
            },
            kept_at: BTreeMap::new(),
            diagnostics: BTreeMap::new(),
            has_error: false,
            moves: BTreeMap::new(),
            shares: BTreeMap::new(),
            overlaps: BTreeSet::new(),
            names: BTreeMap::new(),
            kept_arguments: BTreeMap::new(),
            changed_params: BTreeMap::new(),
            replaced: Vec::new(),
            changed: Vec::new(),
            passed_on: BTreeMap::new(),
            refilled: Vec::new(),
            changes_behind: BTreeSet::new(),
            owned_params: Vec::new(),
            in_flight: Vec::new(),
            handed: Vec::new(),
            awaited: None,
            lost_type_params: BTreeMap::new(),
            refused_captures: BTreeSet::new(),
        }
    }

    fn run(&mut self) {
        self.open_scope();
        for (index, param) in self.info.func.params.iter().enumerate() {
            let kind = if param.mutable_receiver {
                RootKind::MutableSelf
            } else {
                RootKind::Param(index)
            };
            let ty = self.type_of_id(param.ty);
            self.bind((0, param.symbol.0), &param.name, ty, kind);
        }
        self.begin_duties();
        let body = &self.info.func.body;
        self.open_scope();
        self.eval_stmts(body);
        let tail = body.tail.as_deref();
        let result = tail.map(|tail| (self.eval(tail, Want::Value), tail));
        let ret = self.type_of_id(self.info.func.ret_type);
        if let Some((flow, tail)) = result {
            self.return_value(flow, &self.expr_type(tail), &ret, tail.span);
        } else {
            self.check_function_exit();
        }
        self.lose_scopes(0, Exit::End(end_of(body.span)), &[]);
        self.keep_changed_params();
    }

    // ---- types ----

    fn type_of_id(&self, id: ir::TypeId) -> String {
        self.analysis.type_of_id(id)
    }

    fn holds(&self, ty: &str) -> Holds {
        self.analysis.holds(ty, &self.generics)
    }

    fn has_drop(&self, ty: &str) -> bool {
        self.analysis.has_drop(ty, &self.generics)
    }

    fn drop_reason(&self, ty: &str) -> Option<String> {
        self.analysis.drop_reason(ty, &self.generics)
    }

    fn expr_type(&self, expr: &ir::Expr) -> String {
        self.analysis.expr_type(expr, &|name| {
            let root = self.lookup(name)?;
            Some(self.roots[root].ty.clone())
        })
    }

    // ---- bindings ----

    fn open_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
        self.scope_roots.push(Vec::new());
    }

    fn close_scope(&mut self) {
        self.scopes.pop();
        let ended = self.scope_roots.pop().unwrap_or_default();
        let mut state = std::mem::take(&mut self.state);
        self.end_roots(&ended, &mut state);
        self.state = state;
    }

    /// The bindings `ended` go away: whatever still refers to their values
    /// must not be used any more.
    fn end_roots(&self, ended: &[RootId], state: &mut State) {
        self.end_loans(ended, state);
        for root in ended.iter().rev() {
            self.lose_owner(&Place::root(*root), state, self.here, None);
        }
        for root in ended {
            state.forget_root(*root);
        }
    }

    /// The state after leaving every scope from `depth` on.
    fn state_outside(&self, depth: usize) -> State {
        let mut state = self.state.clone();
        for ended in self.scope_roots[depth..].iter().rev() {
            self.end_roots(ended, &mut state);
        }
        state
    }

    fn new_root(
        &mut self,
        key: (u8, u32),
        name: &str,
        ty: String,
        kind: RootKind,
        origins: Places,
    ) -> RootId {
        let key = (key.0, key.1, name.to_string());
        let root = Root {
            key: key.clone(),
            name: name.to_string(),
            ty,
            kind,
            origins,
        };
        let id = match self.root_ids.get(&key) {
            Some(id) => {
                self.roots[*id] = root;
                *id
            }
            None => {
                self.roots.push(root);
                self.root_ids.insert(key, self.roots.len() - 1);
                self.roots.len() - 1
            }
        };
        self.state.forget_root(id);
        self.scope_roots.last_mut().expect("open scope").push(id);
        id
    }

    fn bind(&mut self, key: (u8, u32), name: &str, ty: String, kind: RootKind) -> RootId {
        let id = self.new_root(key, name, ty, kind, Places::new());
        self.scopes
            .last_mut()
            .expect("open scope")
            .insert(name.to_string(), id);
        id
    }

    fn lookup(&self, name: &str) -> Option<RootId> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
    }

    fn describe(&self, place: &Place) -> String {
        let root = &self.roots[place.root];
        // The program does not know the names in code that the checker made.
        let origin = root.origins.keys().next();
        if let Some(origin) = origin.filter(|_| root.name.starts_with('$')) {
            return self.describe(&origin.join(&place.path));
        }
        let steps = place.path.iter().filter(|step| !step.contains('.'));
        render_place(&root.name, steps)
    }

    /// The place, and the places it stands for when it is a pattern binding.
    fn with_origins(&self, place: &Place) -> Vec<Place> {
        let mut places = vec![place.clone()];
        for origin in self.roots[place.root].origins.keys() {
            places.extend(self.with_origins(&origin.join(&place.path)));
        }
        places
    }

    /// The arguments whose call returned the value in `place`, which a pattern
    /// took apart.
    fn argument_sources(&self, place: &Place) -> BTreeSet<Source> {
        let mut found = BTreeSet::new();
        for (origin, sources) in &self.roots[place.root].origins {
            found.extend(sources.iter().filter(|source| source.is_argument).cloned());
            found.extend(self.argument_sources(origin));
        }
        found
    }

    fn place_type(&self, place: &Place) -> Option<String> {
        let mut ty = self.roots[place.root].ty.clone();
        for step in &place.path {
            ty = self.step_type(&ty, step)?;
        }
        Some(ty)
    }

    /// The part of a value that is in `place` or that contains it: in
    /// `check(x)?` the new value has `x` inside, in some part of it. A step
    /// that the type of the place does not have leads there.
    fn part_of(&self, place: &Place, path: &[String]) -> Place {
        path.iter().fold(place.clone(), |place, step| {
            let is_inside = self
                .place_type(&place)
                .is_some_and(|ty| self.step_type(&ty, step).is_none());
            if is_inside {
                place
            } else {
                place.child(step)
            }
        })
    }

    fn step_type(&self, ty: &str, step: &str) -> Option<String> {
        match step.split_once('.') {
            Some((variant, _)) => self.analysis.payload_type(ty, variant),
            None => self.analysis.field_type(ty, step),
        }
    }

    fn carried_by(&self, place: &Place) -> BTreeSet<Carried> {
        let mut carried = BTreeSet::new();
        for place in self.with_origins(place) {
            // A reference does not bring the value behind it.
            if place.is_behind_reference() {
                continue;
            }
            if let RootKind::Param(param) = self.roots[place.root].kind {
                carried.insert(Carried {
                    param,
                    path: place.path.clone(),
                });
            }
            if let Some(more) = self.state.carried.get(&place.root) {
                carried.extend(more.iter().cloned());
            }
        }
        carried
    }

    fn views_of(&self, place: &Place) -> Views {
        let mut views = Views::new();
        for place in self.with_origins(place) {
            let more = self.state.views.get(&place.root).cloned();
            join_views(&mut views, more.unwrap_or_default());
            if place.is_behind_reference() {
                if self.is_refilled(&place) {
                    continue;
                }
                let ty = self.place_type(&place).unwrap_or_default();
                if let Some(only_if) = self.holds(&ty).only_if() {
                    let lenders = self.lenders_of(&place);
                    let owners = lenders.map(|lender| {
                        let owner = lender
                            .vector_around()
                            .filter(|_| !lender.is_behind_reference());
                        (Owner::Place(owner.unwrap_or(lender)), only_if.clone())
                    });
                    join_views(&mut views, owners.collect::<Vec<_>>());
                }
            } else if let Some(vec) = place.vector_around() {
                // An element does not leave its vector.
                let ty = self.place_type(&place).unwrap_or_default();
                if let Some(only_if) = self.holds(&ty).only_if() {
                    join_views(&mut views, [(Owner::Place(vec), only_if)]);
                }
            }
        }
        views
    }

    /// Who owns the value in `place`: a pattern binding stands for another
    /// place, and a binding can refer to a value of another owner.
    fn owners_of(&self, place: &Place) -> BTreeSet<Owner> {
        let root = &self.roots[place.root];
        let mut owners: BTreeSet<_> = self.views_of(place).into_keys().collect();
        for origin in root.origins.keys() {
            owners.extend(self.owners_of(&origin.join(&place.path)));
        }
        if owners.is_empty() {
            owners.insert(Owner::Place(place.clone()));
        }
        owners
    }

    /// Whether the value in `place` belongs to another owner, or to the
    /// closure around the code.
    fn is_kept(&self, place: &Place) -> bool {
        self.with_origins(place).iter().any(|place| {
            self.roots[place.root].kind == RootKind::Captured && !place.is_behind_reference()
        }) || !self.views_of(place).is_empty()
    }

    /// Whether the value in `place` has an owner there on some path. A place with
    /// [`Walker::views_of`] is a name for a kept value on the others.
    fn may_own(&self, place: &Place) -> MayOwn {
        if self.views_of(place).is_empty() {
            return MayOwn::ALONE;
        }
        let mut found = MayOwn::default();
        for origin in self.with_origins(place) {
            found.join(
                self.state
                    .may_own
                    .get(&origin.root)
                    .copied()
                    .unwrap_or_default(),
            );
        }
        found
    }

    /// The callee returns the value in `flow`, or the parts `paths` of it, and the value
    /// stays in its variable. See [`Ownership::shares`].
    fn share_argument(&mut self, flow: &Flow, paths: &MovedParts, operand: &ir::Expr) {
        for (place, sources) in &flow.places {
            if self.views_of(place).is_empty() || !self.may_own(place).any() {
                continue;
            }
            for source in sources.iter().filter(|source| source.is_argument) {
                let shares = self.shares.entry(source.node).or_default();
                shares.insert(source.part.clone());
            }
            self.shares
                .entry(operand.node)
                .or_default()
                .extend(paths.iter().cloned());
        }
    }

    // ---- diagnostics ----

    fn error(
        &mut self,
        code: &str,
        message: String,
        span: Span,
        help: String,
    ) -> Option<&mut Diagnostic> {
        self.has_error |= !self.state.unreachable;
        if !self.report || self.state.unreachable {
            return None;
        }
        let key = (span.start, code.to_string(), message.clone());
        let diagnostic = Diagnostic::error(code, message, &self.info.file, span).with_help(help);
        Some(self.diagnostics.entry(key).or_insert(diagnostic))
    }

    /// Like `error` for a value of type `ty`: a type with a `drop` method does
    /// not look as if it had one owner, so the diagnostic says why.
    fn unique_error(
        &mut self,
        code: &str,
        message: String,
        span: Span,
        help: String,
        ty: &str,
    ) -> Option<&mut Diagnostic> {
        let reason = self.drop_reason(ty);
        let diagnostic = self.error(code, message, span, help)?;
        if let (Some(reason), Some(primary)) = (reason, diagnostic.spans.first_mut()) {
            primary.label = Some(shown_string(reason));
        }
        Some(diagnostic)
    }

    fn note(diagnostic: Option<&mut Diagnostic>, file: &str, span: Span, label: String) {
        let Some(diagnostic) = diagnostic else {
            return;
        };
        let label = Some(shown_string(label));
        if diagnostic
            .spans
            .iter()
            .any(|note| note.file == file && note.start == span.start && note.label == label)
        {
            return;
        }
        diagnostic.spans.push(DiagnosticSpan {
            file: file.to_string(),
            start: span.start,
            end: span.end,
            label,
            ..DiagnosticSpan::default()
        });
    }

    /// The body copies a value of these type parameters.
    fn copies_type_params(&mut self, params: &BTreeSet<String>, span: Span) {
        if self.state.unreachable {
            return;
        }
        for param in params {
            let reason = CopyReason {
                file: self.info.file.clone(),
                span,
            };
            self.summary
                .copied_type_params
                .entry(param.clone())
                .or_insert(reason);
        }
    }

    // ---- uses and moves ----

    /// Reads `place`: it and everything in it must still be there.
    fn use_place(&mut self, place: &Place, span: Span) {
        self.use_parts(place, &[Vec::new()], span);
    }

    /// Reads these parts of `place`. The place itself must not be moved; other
    /// parts of it can be.
    fn use_parts(&mut self, place: &Place, parts: &[Vec<String>], span: Span) {
        if self.state.unreachable {
            return;
        }
        for alias in self.with_origins(place) {
            let read: Vec<Place> = parts.iter().map(|part| alias.join(part)).collect();
            let param = match self.roots[alias.root].kind {
                RootKind::Param(param) => Some(param),
                RootKind::MutableSelf => Some(0),
                _ => None,
            };
            if let Some(param) = param {
                let filled = &self.state.filled;
                let is_new = |place: &Place| filled.iter().any(|filled| place.is_within(filled));
                let paths = read.iter().filter(|place| !is_new(place));
                let paths = paths.map(|place| place.path.clone());
                self.summary.read.entry(param).or_default().extend(paths);
            }
            let hit = self
                .state
                .moved
                .iter()
                .find(|(moved, _)| {
                    alias.is_within(moved) || read.iter().any(|read| moved.overlaps(read))
                })
                .map(|(moved, why)| (moved.clone(), why.clone()));
            let Some((moved, why)) = hit else {
                if self.refuse_used_up(place, &alias, &read, span) {
                    return;
                }
                continue;
            };
            if let Some(params) = &why.only_if {
                self.copies_type_params(params, span);
                return;
            }
            self.report_use_after_move(place, &alias, &moved, &why, span);
            if self.report {
                // One error for one move is enough.
                for alias in self.with_origins(place) {
                    self.state.moved.retain(|moved, _| !moved.overlaps(&alias));
                }
            }
            return;
        }
    }

    fn report_use_after_move(
        &mut self,
        place: &Place,
        alias: &Place,
        moved: &Place,
        why: &Moved,
        span: Span,
    ) {
        let name = self.describe(place);
        let moved_name = self.describe(moved);
        let partial = moved.path.len() > alias.path.len();
        let message = match (&why.how, partial) {
            (MovedHow::OwnerGone(owner, _), _) => {
                format!("use of moved value '{name}': its owner '{owner}' no longer holds it")
            }
            (MovedHow::MapChanged(owner), _) => {
                let name = match self.roots[place.root].kind {
                    RootKind::Temporary => "this value".to_string(),
                    _ => format!("'{name}'"),
                };
                format!("{name} is a value of a map in '{owner}', which changed since the read")
            }
            (_, true) if moved_name != name => {
                format!("use of moved value '{name}': '{moved_name}' was moved out of it")
            }
            _ => format!("use of moved value '{name}'"),
        };
        let ty = self.place_type(moved).unwrap_or_default();
        let part = (self.analysis).unique_part(&ty, &self.generics, &mut Vec::new());
        let unique = (part.as_ref()).map_or("a value with a resource handle", UniquePart::describe);
        let sharing = match &part {
            Some(UniquePart::Handle(name)) => how_to_share(name),
            _ => None,
        };
        let or_share = |help: String| match &sharing {
            Some(sharing) => format!("{help}. Or, {sharing}"),
            None => help,
        };
        let help = match &why.how {
            MovedHow::Call(Taker { name, .. })
                if self.analysis.can_be_used_up(&ty) && self.holds(&ty) == Holds::No =>
            format!(
                "'{name}' uses up '{moved_name}'; use the value before the call, or assign a new value to '{moved_name}' first"
            ),
            MovedHow::Call(Taker { name, param, .. })
                if param.is_some_and(|kept| self.analysis.ends_param(kept)) =>
            {
                format!("'{name}' ends '{moved_name}': use the value before the call, use what the call returns, or assign a new value to '{moved_name}' first")
            }
            MovedHow::Call(Taker { name, param, .. }) => {
                let help = format!(
                    "'{name}' takes over '{moved_name}'; use the value before the call, use what the call returns, or assign a new value to '{moved_name}' first"
                );
                if let Some(change) =
                    param.and_then(|kept| self.analysis.how_to_show_change(kept, &moved_name))
                {
                    format!("{help}. {change}")
                } else if param.is_some_and(|kept| self.analysis.can_stop_keeping(kept)) {
                    let owner = match self.duty(&ty) {
                        Holds::Yes => "its owner ends it later",
                        _ => "its owner releases it at the end of its scope",
                    };
                    format!("{help}. When '{name}' only has to read the value, remove what keeps it there: {owner}")
                } else {
                    or_share(help)
                }
            }
            MovedHow::Closure => {
                let help = format!(
                    "the closure owns '{moved_name}' now; use the value inside the closure, or assign a new value to '{moved_name}' first"
                );
                // Tasks often share one socket or process.
                let shared = matches!(
                    ty.as_str(),
                    "ProcHandle"
                        | "Secret"
                        | "TcpListener"
                        | "TcpStream"
                        | "TlsServer"
                        | "TlsStream"
                        | "UdpSocket"
                );
                if shared && self.analysis.category_of_name(&ty) == Some(ValueCategory::Unique) {
                    format!("{help}. For a use on both sides, put it into an `Arc` with `try_arc_new({moved_name})`, make a second owner with `try_arc_clone` for the closure, and call `arc_get` on each side")
                } else {
                    help
                }
            }
            MovedHow::Loop => format!(
                "a `for` loop uses up {unique}; use '{moved_name}' before the loop, or assign a new value to it"
            ),
            MovedHow::List => format!(
                "the list owns '{moved_name}' now; use the value before the list, use it in the list, or assign a new value to '{moved_name}' first"
            ),
            MovedHow::OwnerGone(owner, _) => {
                format!("finish using '{name}' before '{owner}' is moved, assigned or goes out of scope")
            }
            MovedHow::MapChanged(_) => {
                "a change of the map can end its values: use the value before the change, or read it again after it".to_string()
            }
            MovedHow::Value => or_share(format!(
                "{unique} has one owner: use the new owner, or assign a new value to '{moved_name}' before using it again"
            )),
        };
        let mut label = match &why.how {
            MovedHow::Call(Taker { name, .. }) => format!("value moved here, into '{name}'"),
            MovedHow::Closure => "value moved here, into the closure".to_string(),
            MovedHow::Loop => "value moved here, into the `for` loop".to_string(),
            MovedHow::List => "value moved here, into the list".to_string(),
            MovedHow::OwnerGone(owner, _) => format!("'{owner}' gives up the value here"),
            MovedHow::MapChanged(owner) => format!("'{owner}' changes here"),
            MovedHow::Value => "value moved here".to_string(),
        };
        if why.span.start >= span.start && !self.loops.is_empty() {
            label.push_str(", in the previous iteration of the loop");
        }
        let file = self.info.file.clone();
        let mut notes = vec![(file, why.span, label)];
        if let MovedHow::Call(taker) | MovedHow::OwnerGone(_, Some(taker)) = &why.how {
            notes.extend(self.notes_of_taker(taker));
        }
        let mut diagnostic = self.unique_error("E1277", message, span, help, &ty);
        for (file, span, label) in notes {
            Self::note(diagnostic.as_deref_mut(), &file, span, label);
        }
    }

    /// Where the called function keeps the value. When it only passes the
    /// value on, also where the last function of these calls keeps it.
    fn notes_of_taker(&self, taker: &Taker) -> Vec<(String, Span, String)> {
        let Some(first) = taker.param.filter(|_| !taker.is_any_implementation) else {
            return Vec::new();
        };
        let last = self.analysis.last_kept_param(first);
        let mut notes = vec![self.analysis.note_of_kept_param(first, last)];
        if last != first {
            notes.push(self.analysis.note_of_kept_param(last, last));
        }
        notes
    }

    /// Records where the function keeps a parameter.
    fn keep_param(&mut self, index: usize, span: Span, how: KeptHow) {
        let kept = KeptParam {
            function: self.info.func.symbol,
            index,
            returned: how == KeptHow::Returned,
        };
        self.kept_at.entry(kept).or_insert(KeptAt { span, how });
    }

    /// How a call moves the argument at `index`. `returned`: not because the
    /// function takes it over, but because something keeps the result.
    fn moved_into(&self, callee: &Callee, index: usize, returned: bool) -> MovedHow {
        if callee.name == "for" {
            return MovedHow::Loop;
        }
        if callee.is_list_literal {
            return MovedHow::List;
        }
        MovedHow::Call(Taker {
            name: callee.name.clone(),
            param: self.analysis.kept_param(&callee.targets, index, returned),
            is_any_implementation: callee.targets.len() > 1,
        })
    }

    /// Moves the value that `sources` read out of `place`. Returns the parts of it
    /// that must be ended.
    fn move_place(
        &mut self,
        place: &Place,
        sources: &BTreeSet<Source>,
        span: Span,
        how: &MovedHow,
    ) -> Duties {
        if self.state.unreachable {
            return Duties::new();
        }
        let ty = self.place_type(place);
        let holds = ty.as_ref().map_or(Holds::Yes, |ty| self.holds(ty));
        let Some(only_if) = holds.only_if() else {
            return Duties::new();
        };
        let mut places = self.with_origins(place);
        // What is behind a reference stays there, or the statement fills the place.
        places.retain(|place| !place.is_behind_reference() || self.is_refilled(place));
        if places.is_empty() {
            return Duties::new();
        }
        let owed = places.iter().map(|alias| self.hand_over(alias));
        let owed: Vec<Duties> = owed.collect();
        for alias in &places {
            if !self.check_can_move(place, alias, span, &only_if) {
                return Duties::new();
            }
        }
        self.access(place, Access::Move(only_if.clone()), span);
        let taker = match how {
            MovedHow::Call(taker) => Some(taker),
            _ => None,
        };
        for alias in &places {
            let owners = self.reached(alias).0;
            let mut state = std::mem::take(&mut self.state);
            for owner in owners {
                self.lose_owner(&owner, &mut state, span, taker);
            }
            self.state = state;
        }
        for alias in places {
            self.state.moved.retain(|moved, _| !moved.is_within(&alias));
            self.state.moved.insert(
                alias,
                Moved {
                    span,
                    how: how.clone(),
                    only_if: only_if.clone(),
                },
            );
        }
        // The generated code does not know that a value must be ended.
        let is_in_code = ty.is_none_or(|ty| self.analysis.holds_handle(&ty, &self.generics).any());
        for source in sources.iter().chain(&self.argument_sources(place)) {
            if is_in_code {
                let moves = self.moves.entry(source.node).or_default();
                moves.insert(source.part.clone());
            }
            if source.is_argument {
                self.kept_arguments
                    .entry(source.node)
                    .or_default()
                    .insert(source.part.clone());
            }
        }
        owed.into_iter().flatten().collect()
    }

    fn check_can_move(
        &mut self,
        place: &Place,
        alias: &Place,
        span: Span,
        only_if: &OnlyIf,
    ) -> bool {
        if self.roots[alias.root].kind == RootKind::Captured && !alias.is_behind_reference() {
            if self.refused_captures.contains(&self.roots[alias.root].name) {
                return false;
            }
            let owner = Owner::Closure;
            let ty = self.place_type(alias).unwrap_or_default();
            self.report_kept(&self.describe(place), &ty, &owner, span, only_if);
            return false;
        }
        // `drop` and the methods that end a value need the whole value, so nothing
        // may leave it before.
        if !self.info.drops && !self.is_ending_self(alias) {
            let mut ty = self.roots[alias.root].ty.clone();
            for (depth, step) in alias.path.iter().enumerate() {
                let has_drop = self.has_drop(&ty);
                if has_drop || self.must_be_ended(&ty) {
                    let whole = Place {
                        root: alias.root,
                        path: alias.path[..depth].to_vec(),
                    };
                    let whole = self.describe(&whole);
                    let (why, inside) = match has_drop {
                        true => (
                            "has a `drop` method, which needs the whole value".to_string(),
                            "`drop`".to_string(),
                        ),
                        false => self.needs_whole(&ty),
                    };
                    // `let Order { payment, note } = order;` binds a hidden name.
                    let is_pattern = is_destructured_temporary(&self.roots[alias.root].name);
                    let (message, help) = match is_pattern {
                        true => (
                            format!("cannot take a value of type '{ty}' apart: it {why}"),
                            format!("read the fields that you need, or write the pattern inside {inside}"),
                        ),
                        false => (
                            format!(
                                "cannot move '{}' out of '{whole}': type '{ty}' {why}",
                                self.describe(place)
                            ),
                            format!("move '{whole}' as a whole, or move the field inside {inside}"),
                        ),
                    };
                    if let Some(params) = only_if {
                        self.copies_type_params(params, span);
                    } else {
                        self.error("E1327", message, span, help);
                    }
                    return false;
                }
                let Some(next) = self.step_type(&ty, step) else {
                    break;
                };
                ty = next;
            }
        }
        true
    }

    /// Reports that a value of type `ty` which `owner` keeps is moved out of it.
    fn report_kept(&mut self, name: &str, ty: &str, owner: &Owner, span: Span, only_if: &OnlyIf) {
        if let Some(params) = only_if {
            self.copies_type_params(params, span);
            return;
        }
        if let Owner::Place(place) = owner {
            if place.is_behind_reference() {
                let name = self.describe(place);
                let message = format!(
                    "cannot move '{name}': it is behind a reference, and its owner keeps it"
                );
                let help = format!("use the value where it is, or give the place a new value in the same statement: `{name} = change({name})`");
                self.unique_error("E1327", message, span, help, ty);
                return;
            }
        }
        let what = if name.is_empty() {
            "this value".to_string()
        } else {
            format!("'{name}'")
        };
        if self.report_kept_on_one_path(&what, ty, owner, span) {
            return;
        }
        let is_vec = matches!(owner, Owner::Place(place)
            if self.place_type(place).is_some_and(|ty| short_name(&ty) == "Vec"));
        let is_captured = match owner {
            Owner::Place(place) => self.roots[place.root].kind == RootKind::Captured,
            Owner::Closure => true,
            Owner::Stored | Owner::Other(_) => false,
        };
        let owner = self.describe_owner(owner);
        let message = format!("cannot move {what}: it belongs to {owner}, which keeps it");
        let help = if is_captured {
            let is_name =
                !name.is_empty() && !name.contains(|c: char| c != '_' && !c.is_alphanumeric());
            let (value, param) = match name {
                "" => ("value", "value"),
                name if is_name => (name, name),
                name => (name, "value"),
            };
            format!("a closure can run more than once: give it the value as an argument. A task gets it with `concurrent.try_spawn_with({value}, |{param}| ..)` or `concurrent.try_scope_spawn_with`")
        } else if is_vec {
            format!("use the value while {owner} holds it, or take it out: `vec.take_at` and `vec.swap_remove` return the element and the `Vec` without it")
        } else {
            format!("use the value while {owner} holds it, or move {owner} as a whole")
        };
        self.unique_error("E1327", message, span, help, ty);
    }

    /// The case of [`Walker::report_kept`] where `owner` has its value for itself on one
    /// path only, as `p` in `let p = if c { all[0] } else { [open()] };`. Returns whether it
    /// is this case.
    fn report_kept_on_one_path(&mut self, what: &str, ty: &str, owner: &Owner, span: Span) -> bool {
        let Owner::Place(place) = owner else {
            return false;
        };
        let is_mixed = self.state.views.contains_key(&place.root) && self.may_own(place).alone;
        let Some(own_at) = self.state.own_at.get(&place.root).filter(|_| is_mixed) else {
            return false;
        };
        let own_at = *own_at;
        let name = self.describe(place);
        let message =
            format!("cannot move {what}: on one path only '{name}' has it, and '{name}' keeps it");
        let help = format!("use the value while '{name}' is there: declare '{name}' in an outer scope, or let the function return '{name}' and read the value afterwards");
        let file = self.info.file.clone();
        let diagnostic = self.unique_error("E1327", message, span, help, ty);
        let label = format!("on this path, '{name}' owns the value");
        Self::note(diagnostic, &file, own_at, label);
        true
    }

    fn describe_owner(&self, owner: &Owner) -> String {
        match owner {
            Owner::Place(place) if self.roots[place.root].kind == RootKind::Temporary => {
                "a temporary value".to_string()
            }
            Owner::Place(place) if self.roots[place.root].kind == RootKind::Captured => {
                "the closure".to_string()
            }
            Owner::Place(place) => format!("'{}'", self.describe(place)),
            Owner::Closure => "the closure".to_string(),
            Owner::Stored => "the shared value".to_string(),
            Owner::Other(what) => what.clone(),
        }
    }

    /// The value in `place` goes away, into the call `taker` if there is one:
    /// bindings that refer to it are stale.
    fn lose_owner(&self, place: &Place, state: &mut State, span: Span, taker: Option<&Taker>) {
        self.lose_owner_of(place, state, span, taker, None);
    }

    /// As [`Walker::lose_owner`]. With `values`, only names that can refer to a value of
    /// one of these types.
    fn lose_owner_of(
        &self,
        place: &Place,
        state: &mut State,
        span: Span,
        taker: Option<&Taker>,
        values: Option<&BTreeSet<String>>,
    ) {
        let mut stale = Vec::new();
        for (root, owners) in &state.views {
            let is_other =
                || values.is_some_and(|values| !self.can_name(&self.roots[*root].ty, values));
            if *root == place.root || is_other() {
                continue;
            }
            let lost = owners
                .iter()
                .find(|(owner, _)| matches!(owner, Owner::Place(owner) if owner.overlaps(place)));
            if let Some((_, only_if)) = lost {
                stale.push((*root, only_if.clone()));
            }
        }
        for (root, only_if) in stale {
            state.moved.entry(Place::root(root)).or_insert(Moved {
                span,
                how: match values {
                    Some(_) => MovedHow::MapChanged(self.describe(place)),
                    None => MovedHow::OwnerGone(self.describe(place), taker.cloned()),
                },
                only_if,
            });
        }
    }

    /// `place` can have another value from now on: who refers to the old one
    /// has lost it.
    fn lose_names(&mut self, place: &Place, span: Span) {
        self.lose_names_of(place, span, None);
    }

    /// As [`Walker::lose_names`]. With `values`, only names that can refer to a value of
    /// one of these types.
    fn lose_names_of(&mut self, place: &Place, span: Span, values: Option<&BTreeSet<String>>) {
        let replaced = self.reached(place).0;
        let mut state = std::mem::take(&mut self.state);
        for place in &replaced {
            self.lose_owner_of(place, &mut state, span, None, values);
        }
        // The names of a pattern on the old value.
        let names = self.scopes.iter().flat_map(|scope| scope.values().copied());
        let names = names.filter(|name| {
            let mut origins = self.roots[*name].origins.keys();
            *name != place.root
                && values.is_none_or(|values| self.can_name(&self.roots[*name].ty, values))
                && origins.any(|origin| replaced.iter().any(|place| origin.overlaps(place)))
        });
        for name in names.collect::<Vec<RootId>>() {
            let Some(only_if) = self.holds(&self.roots[name].ty).only_if() else {
                continue;
            };
            state.moved.entry(Place::root(name)).or_insert(Moved {
                span,
                how: match values {
                    Some(_) => MovedHow::MapChanged(self.describe(place)),
                    None => MovedHow::OwnerGone(self.describe(place), None),
                },
                only_if,
            });
            self.roots[name].origins.clear();
        }
        self.state = state;
    }

    /// Takes the value: its places give it up. What is left belongs to the
    /// expression, except for the parts another owner keeps.
    fn take(&mut self, flow: Flow, span: Span, how: &MovedHow) -> Flow {
        let mut taken = Flow {
            owned: flow.owned,
            may_own: flow.may_own,
            own_at: flow.own_at,
            views: flow.views,
            carried: flow.carried,
            new_on_a_path: flow.new_on_a_path,
            borrows: flow.borrows,
            places: Places::new(),
            owes: flow.owes,
        };
        for (place, sources) in &flow.places {
            taken.carried.extend(self.carried_by(place));
            taken.new_on_a_path |= self.state.new_on_a_path.contains(&place.root);
            taken.may_own.join(self.may_own(place));
            join_views(&mut taken.views, self.views_of(place));
            let owed = self.move_place(place, sources, span, how);
            // The result of a call has the duties of its type already.
            if !sources.iter().any(|source| source.is_argument) {
                taken.owes.extend(owed);
            }
            taken.owned = true;
        }
        taken
    }

    /// Takes the value, of type `ty`, for something that keeps it: a call that
    /// takes it over, a container, a closure. The value cannot belong to anyone else.
    /// Returns the parts of the value that must be ended.
    fn absorb(&mut self, flow: Flow, ty: &str, span: Span, how: &MovedHow) -> Duties {
        let name = match flow.places.keys().next() {
            Some(place) if flow.places.len() == 1 => self.describe(place),
            _ => String::new(),
        };
        let taken = self.take(flow, span, how);
        if self.state.unreachable {
            return Duties::new();
        }
        self.refuse_views(&name, ty, &taken.views, span, |_| true);
        for carried in taken.carried {
            self.summary.take(carried.param);
            self.keep_param(carried.param, span, KeptHow::Moved(how.clone()));
        }
        taken.owes
    }

    // ---- statements ----

    fn eval_stmts(&mut self, block: &ir::Block) {
        for stmt in &block.stmts {
            self.eval_stmt(stmt);
            self.lose_temporaries();
        }
    }

    fn eval_stmt(&mut self, stmt: &ir::Stmt) {
        match stmt {
            ir::Stmt::Let {
                symbol,
                name,
                ty,
                expr,
                span,
                ..
            } => {
                if name == DISCARD_BINDING {
                    let flow = self.eval(expr, Want::Nothing);
                    self.discard(&flow, expr);
                    return;
                }
                let declared = ty.map(|id| self.type_of_id(id));
                let expr_ty = self.expr_type(expr);
                let binding_ty = match declared {
                    Some(declared) if !declared.contains("<?>") => declared,
                    _ => expr_ty.clone(),
                };
                let flow = self.eval(expr, Want::Value);
                let (how, from) = match &expr.kind {
                    ir::ExprKind::Call { callee, args, .. }
                        if callee_name(callee) == FOR_ITERATOR && !args.is_empty() =>
                    {
                        (MovedHow::Loop, args[0].span)
                    }
                    _ => (MovedHow::Value, expr.span),
                };
                let flow = self.keep(flow, &expr_ty, &binding_ty, from, &how);
                self.refuse_lost_views(&flow, &expr_ty, *span);
                let root = self.bind((1, symbol.0), name, binding_ty, RootKind::Local);
                self.owe(&Place::root(root), &flow.owes, *span);
                self.store_flow(root, flow.of_new_value(expr.span));
            }
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                span,
            } => {
                self.eval_assign(target, path, op.is_some(), expr, *span);
                if let Some(root) = self.lookup(target) {
                    self.read_by_invariants(&Place::assigned(root, path), *span);
                }
            }
            ir::Stmt::Expr { expr, .. } | ir::Stmt::Assert { expr, .. } => {
                let flow = self.eval(expr, Want::Nothing);
                self.discard(&flow, expr);
            }
            ir::Stmt::Return { expr, span } => self.eval_return(expr.as_ref(), *span),
        }
    }

    /// Reports a value that one of these owners keeps, where the code would
    /// need to own it.
    fn refuse_views(
        &mut self,
        name: &str,
        ty: &str,
        views: &Views,
        span: Span,
        refuse: impl Fn(&Owner) -> bool,
    ) {
        for (owner, only_if) in views {
            if refuse(owner) {
                self.report_kept(name, ty, owner, span, only_if);
            }
        }
    }

    /// A binding outlives the temporary values of its statement, so it cannot
    /// refer to one of them, nor to a value that was moved away since.
    fn refuse_lost_views(&mut self, flow: &Flow, ty: &str, span: Span) {
        let lost: BTreeSet<Owner> = flow
            .views
            .keys()
            .filter(|owner| match owner {
                Owner::Place(place) => {
                    self.roots[place.root].kind == RootKind::Temporary || self.is_moved(place)
                }
                Owner::Closure | Owner::Stored | Owner::Other(_) => false,
            })
            .cloned()
            .collect();
        self.refuse_views("", ty, &flow.views, span, |owner| lost.contains(owner));
    }

    /// Whether the value in `place` ends when the variable gets another one, on one path at
    /// least. It does not when the variable is a name for the value of another owner or of
    /// the caller.
    fn owns_value(&self, place: &Place) -> bool {
        let carried = self.carried_by(place);
        if carried.is_empty() || self.state.new_on_a_path.contains(&place.root) {
            return self.may_own(place).alone;
        }
        // Only the end of the function tells whether it takes the parameter over. Then the
        // analysis comes back to it.
        let symbol = self.info.func.symbol;
        self.analysis.summaries_read.borrow_mut().insert(symbol);
        let known = &self.analysis.summaries[&symbol];
        self.may_own(place).alone && carried.iter().any(|carried| known.takes(carried.param))
    }

    /// `place` gets a value of type `ty` that its old value keeps, as in `r = r.parts[0];`.
    /// The old value would end, and take the new one with it. A `Vec` counts its owners, so
    /// it can stay.
    fn refuse_own_part(&mut self, place: &Place, ty: &str, views: &Views, span: Span) {
        if views.is_empty()
            || !self.analysis.has_lone_part(ty, &self.generics)
            || !self.owns_value(place)
        {
            return;
        }
        let replaced = self.reached(place).0;
        self.refuse_views("", ty, views, span, |owner| {
            let Owner::Place(owner) = owner else {
                return false;
            };
            replaced.iter().any(|place| owner.overlaps(place))
        });
    }

    fn is_moved(&self, place: &Place) -> bool {
        self.state.moved.keys().any(|moved| moved.overlaps(place))
    }

    /// See [`Ownership::names`].
    fn note_name(&mut self, root: RootId, name_for: NameFor) {
        let key = self.roots[root].key.clone();
        let known = self.names.entry(key).or_insert(name_for);
        *known = name_for.max(*known);
    }

    fn store_views(&mut self, root: RootId, views: Views, may_own: MayOwn) {
        if views.is_empty() {
            return;
        }
        self.note_name(root, NameFor::KeptValue);
        self.state.views.insert(root, views);
        if may_own.any() {
            self.state.may_own.insert(root, may_own);
        }
    }

    fn store_flow(&mut self, root: RootId, flow: Flow) {
        if !flow.borrows.is_empty() {
            self.state.loans.insert(root, flow.borrows);
        }
        if !self.holds(&self.roots[root].ty).any() {
            return;
        }
        if let Some(span) = flow.own_at {
            self.state.own_at.insert(root, span);
        }
        self.store_views(root, flow.views, flow.may_own);
        if !flow.carried.is_empty() {
            self.note_name(root, NameFor::Argument);
            self.state.carried.insert(root, flow.carried);
            if flow.new_on_a_path {
                self.state.new_on_a_path.insert(root);
            }
        }
    }

    /// Takes a value of type `from` for a slot of type `to`. Turning it into
    /// a `dyn` value boxes it, and the box keeps the handle.
    fn keep(&mut self, flow: Flow, from: &str, to: &str, span: Span, how: &MovedHow) -> Flow {
        if self.boxes_handle(from, to) {
            let owes = self.absorb(flow, from, span, how);
            self.refuse_boxed(from, to, &owes, span);
            return Flow::default();
        }
        if !self.holds(to).any() && !self.holds(from).any() {
            return Flow {
                borrows: flow.borrows,
                ..Flow::default()
            };
        }
        self.take(flow, span, how)
    }

    fn boxes_handle(&self, from: &str, to: &str) -> bool {
        self.analysis.expand(to).starts_with("dyn ") && self.holds(from).any()
    }

    fn eval_assign(
        &mut self,
        target: &str,
        path: &[ir::PlaceProjection],
        compound: bool,
        expr: &ir::Expr,
        span: Span,
    ) {
        let assigned = self
            .lookup(target)
            .map(|root| Place::assigned(root, path))
            .filter(|place| !compound && place.is_behind_reference())
            .filter(|place| place.vector_around().is_none());
        let Some(assigned) = assigned else {
            self.assign(target, path, compound, expr, span);
            return;
        };
        let ty = self.place_type(&assigned).unwrap_or_default();
        self.owe(&assigned, &self.duties_of(&ty), span);
        self.refilled.push((assigned.clone(), self.loops.len()));
        self.assign(target, path, compound, expr, span);
        self.refilled.pop();
        self.state.owed.retain(|unit, _| !unit.is_within(&assigned));
    }

    /// Whether the statement around the current code fills `place` again.
    fn is_refilled(&self, place: &Place) -> bool {
        self.refilled
            .iter()
            .any(|(refilled, _)| fills(refilled, place))
    }

    /// The code leaves its statement, for a loop around it (`Some`) or for the
    /// caller. A place behind a reference must not stay empty.
    fn check_refilled(&mut self, outer_loop: Option<usize>, span: Span) {
        if self.state.unreachable {
            return;
        }
        let is_left = |place: &Place| {
            let mut statements = self
                .refilled
                .iter()
                .filter(|(refilled, _)| fills(refilled, place));
            outer_loop.is_none_or(|index| statements.any(|(_, loops)| index < *loops))
        };
        let mut empty = self.state.moved.clone();
        empty.retain(|place, _| place.is_behind_reference() && is_left(place));
        let ending = StaysEmpty {
            because: "the code can leave the statement",
            help: "compute the value that can leave the statement",
            label: "the code can leave the statement here".to_string(),
        };
        self.report_empty(empty, &ending, span);
    }

    /// The reference `root` gets another place. If the statement around that
    /// fills the present one, the new value would go to the other place.
    fn check_new_target(&mut self, root: RootId, span: Span) {
        if self.state.unreachable || self.refilled.iter().all(|(place, _)| place.root != root) {
            return;
        }
        let mut empty = self.state.moved.clone();
        empty.retain(|place, _| place.root == root && self.is_refilled(place));
        let name = &self.roots[root].name;
        let ending = StaysEmpty {
            because: &format!("'{name}' refers to another place"),
            help: &format!("give '{name}' its new place"),
            label: format!("'{name}' refers to another place from here"),
        };
        self.report_empty(empty, &ending, span);
    }

    fn report_empty(&mut self, empty: BTreeMap<Place, Moved>, ending: &StaysEmpty<'_>, span: Span) {
        for (place, why) in empty {
            self.state.moved.remove(&place);
            if let Some(params) = &why.only_if {
                self.copies_type_params(params, why.span);
                continue;
            }
            let name = self.describe(&place);
            let ty = self.place_type(&place).unwrap_or_default();
            let message = format!(
                "cannot move '{name}': it is behind a reference, and {} before '{name}' has a new value",
                ending.because
            );
            let help = format!("{} before '{name}' is used", ending.help);
            let file = self.info.file.clone();
            let diagnostic = self.unique_error("E1327", message, why.span, help, &ty);
            Self::note(diagnostic, &file, span, ending.label.clone());
        }
    }

    fn assign(
        &mut self,
        target: &str,
        path: &[ir::PlaceProjection],
        compound: bool,
        expr: &ir::Expr,
        span: Span,
    ) {
        let flow = self.eval(expr, Want::Value);
        let Some(root) = self.lookup(target) else {
            return;
        };
        if path.is_empty() && self.analysis.is_reference(&self.roots[root].ty) {
            self.check_new_target(root, span);
        }
        let assigned = Place::assigned(root, path);
        // From here on a change of an element is one of its vector.
        let vector = assigned.vector_around();
        let into_element = vector.is_some();
        let place = vector.unwrap_or_else(|| assigned.clone());
        let expr_ty = self.expr_type(expr);
        if path.is_empty() || self.use_loans(root, span) {
            self.access(&assigned, Access::Assign, span);
        }
        if compound {
            self.use_place(&place, span);
            return;
        }
        self.assign_loans(root, path.is_empty(), flow.borrows.clone());
        let place_ty = self.place_type(&place).unwrap_or_default();
        self.note_changed(&place, span);
        self.state.used_up.retain(|gone, _| !gone.is_within(&place));
        if !self.holds(&place_ty).any() && !self.holds(&expr_ty).any() {
            if !path.is_empty() {
                self.use_place(&place, span);
            }
            return;
        }
        let caller_owns = match self.roots[root].kind {
            _ if place.is_behind_reference() => true,
            RootKind::MutableSelf | RootKind::Param(_) => !path.is_empty(),
            RootKind::Captured => true,
            RootKind::Local | RootKind::Temporary => false,
        };
        let is_boxed = self.boxes_handle(&expr_ty, &place_ty);
        let mut taken = if into_element || caller_owns || is_boxed {
            let owes = self.absorb(flow, &expr_ty, expr.span, &MovedHow::Value);
            Flow {
                owes,
                ..Flow::owned()
            }
        } else {
            self.take(flow, expr.span, &MovedHow::Value)
        };
        if is_boxed {
            let owes = std::mem::take(&mut taken.owes);
            self.refuse_boxed(&expr_ty, &place_ty, &owes, expr.span);
        }
        self.refuse_lost_views(&taken, &expr_ty, expr.span);
        self.refuse_own_part(&assigned, &expr_ty, &taken.views, expr.span);
        if self.state.unreachable {
            return;
        }
        self.lose_old_value(&assigned, span);
        self.refuse_stored(&assigned, &expr_ty, &taken.owes, expr.span);
        if into_element {
            self.owe(&place, &self.duties_of(&place_ty), span);
            self.use_place(&place, span);
            self.lose_names(&place, span);
            return;
        }
        if !place.path.is_empty() {
            // The fields around the assigned one must still be there.
            let parent = Place {
                root,
                path: place.path[..place.path.len() - 1].to_vec(),
            };
            let gone = self.state.moved.keys().any(|moved| parent.is_within(moved));
            if gone {
                self.use_place(&parent, span);
                return;
            }
        }
        self.replaced.push((place.clone(), span));
        self.lose_names(&place, span);
        self.state.moved.retain(|moved, _| !moved.is_within(&place));
        self.owe(&place, &taken.owes, span);
        if self.roots[root].kind == RootKind::MutableSelf {
            self.state.filled.insert(place.clone());
        }
        if path.is_empty() {
            self.state.views.remove(&root);
            self.state.may_own.remove(&root);
            self.state.own_at.remove(&root);
            self.state.carried.remove(&root);
            self.state.new_on_a_path.remove(&root);
            self.store_flow(
                root,
                Flow {
                    borrows: Loans::new(),
                    ..taken.of_new_value(expr.span)
                },
            );
        } else {
            if !taken.views.is_empty() {
                // The parts around the assigned one keep their owner.
                let may_own = self.state.may_own.entry(root).or_default();
                may_own.join(MayOwn::ALONE);
                self.note_name(root, NameFor::KeptValue);
                join_views(self.state.views.entry(root).or_default(), taken.views);
            }
            if !taken.carried.is_empty() {
                self.note_name(root, NameFor::Argument);
                self.state
                    .carried
                    .entry(root)
                    .or_default()
                    .extend(taken.carried);
            }
        }
    }

    /// After a change of `place`, the structs around it check their
    /// invariants. What these read must still be there.
    fn read_by_invariants(&mut self, place: &Place, span: Span) {
        for depth in 0..place.path.len() {
            let whole = Place {
                root: place.root,
                path: place.path[..depth].to_vec(),
            };
            let Some(ty) = self.place_type(&whole) else {
                return;
            };
            let ty = self.analysis.expand(&ty);
            let defs = self.analysis.structs.get(last_segment(base_of(&ty)));
            let read: Vec<Vec<String>> = defs
                .into_iter()
                .flatten()
                .filter_map(|def| Some((def, def.invariant_reads.as_ref()?)))
                .flat_map(|(def, names)| {
                    let fields = def.fields.iter().map(|(field, _)| field);
                    fields.filter(|field| names.contains(*field))
                })
                .map(|field| vec![field.clone()])
                .collect();
            if !read.is_empty() {
                self.use_parts(&whole, &read, span);
            }
        }
    }

    fn eval_return(&mut self, expr: Option<&ir::Expr>, span: Span) {
        match expr {
            Some(expr) => {
                let flow = self.eval(expr, Want::Value);
                let ty = self.expr_type(expr);
                let ret = self.type_of_id(self.info.func.ret_type);
                self.return_value(flow, &ty, &ret, expr.span);
            }
            None => self.check_function_exit(),
        }
        self.check_refilled(None, span);
        self.lose_scopes(0, Exit::Return(span), &[]);
        self.state.unreachable = true;
    }

    /// The value leaves the function, or the closure around the code.
    fn return_value(&mut self, flow: Flow, ty: &str, ret: &str, span: Span) {
        if self.state.unreachable {
            return;
        }
        if self.closures > 0 {
            // The caller of a closure owns the result. What the closure
            // captured stays with it.
            self.absorb(flow, ty, span, &MovedHow::Value);
            return;
        }
        let is_boxed = self.boxes_handle(ty, ret);
        if self.info.func.is_async || is_boxed {
            let owes = self.absorb(flow, ty, span, &MovedHow::Value);
            if is_boxed {
                self.refuse_boxed(ty, ret, &owes, span);
            }
            self.check_function_exit();
            return;
        }
        if !self.holds(ty).any() {
            self.check_function_exit();
            return;
        }
        // A parameter that comes back is in `returned`.
        let is_param = |place: &Place| matches!(self.roots[place.root].kind, RootKind::Param(_));
        let mut may_own = flow.may_own;
        for place in flow.places.keys().filter(|place| !is_param(place)) {
            may_own.join(self.may_own(place));
        }
        self.summary.result_may_own.join(may_own);
        let taken = self.take(flow, span, &MovedHow::Value);
        for carried in &taken.carried {
            let paths = self.summary.returned.entry(carried.param).or_default();
            paths.insert(carried.path.clone());
            self.keep_param(carried.param, span, KeptHow::Returned);
        }
        self.refuse_unclear_result(&taken.owes, ty, span);
        self.refuse_lost_views(&taken, ty, span);
        for (owner, only_if) in &taken.views {
            if matches!(owner, Owner::Place(place) if self.is_moved(place)) {
                continue;
            }
            match self.outer_owner(owner) {
                OuterOwner::Param(param) => {
                    self.summary.viewed.insert(param);
                }
                OuterOwner::Other => {
                    self.summary.borrowed_result = true;
                    self.summary.borrows_maps |= *owner != Owner::Stored;
                }
                OuterOwner::Inner => self.report_kept("", ty, owner, span, only_if),
            }
        }
        self.check_function_exit();
    }

    /// Whether an owner outlives the current function.
    fn outer_owner(&self, owner: &Owner) -> OuterOwner {
        let Owner::Place(place) = owner else {
            return OuterOwner::Other;
        };
        match self.roots[place.root].kind {
            RootKind::Param(param) => OuterOwner::Param(param),
            RootKind::MutableSelf => OuterOwner::Param(0),
            _ => match self.state.carried.get(&place.root) {
                Some(carried) if !carried.is_empty() => {
                    OuterOwner::Param(carried.iter().next().expect("not empty").param)
                }
                _ => OuterOwner::Inner,
            },
        }
    }

    /// A `&mut self` method must leave the caller's value complete.
    fn check_function_exit(&mut self) {
        if self.state.unreachable || self.closures > 0 {
            return;
        }
        self.note_used_up_parameters();
        let missing: Vec<_> = self
            .state
            .moved
            .iter()
            .filter(|(place, _)| self.roots[place.root].kind == RootKind::MutableSelf)
            .map(|(place, why)| (place.clone(), why.clone()))
            .collect();
        for (place, why) in missing {
            if let Some(params) = &why.only_if {
                self.copies_type_params(params, why.span);
                continue;
            }
            let name = self.describe(&place);
            let ty = self.place_type(&place).unwrap_or_default();
            self.unique_error(
                "E1327",
                format!("cannot move '{name}' out of `&mut self`: the caller keeps the value"),
                why.span,
                format!("assign a new value to '{name}' before the method returns, or take `self` by value"),
                &ty,
            );
        }
    }

    // ---- expressions ----

    fn eval_block(&mut self, block: &ir::Block, want: Want) -> Flow {
        self.open_scope();
        self.eval_stmts(block);
        let mut result = Flow::default();
        if let Some(tail) = &block.tail {
            let flow = self.eval(tail, want);
            result = self.finish_branch(flow, tail, want);
        }
        let ending = self.scope_roots.last().cloned().unwrap_or_default();
        if let Some(tail) = &block.tail {
            let is_inner = |owner: &Owner| matches!(owner, Owner::Place(place) if ending.contains(&place.root));
            let ty = self.expr_type(tail);
            self.refuse_views("", &ty, &result.views, tail.span, is_inner);
            result.views.retain(|owner, _| !is_inner(owner));
            if want == Want::Value {
                self.leave_scope_of(&ending, &mut result, tail.span);
            }
        }
        self.here = end_of(block.span);
        self.lose_scopes(self.scopes.len() - 1, Exit::End(self.here), &[]);
        self.close_scope();
        result
    }

    /// The value of a branch or block moves to the expression around it.
    fn finish_branch(&mut self, flow: Flow, value: &ir::Expr, want: Want) -> Flow {
        if want == Want::Nothing {
            self.discard(&flow, value);
        }
        if want == Want::Nothing || !self.holds(&self.expr_type(value)).any() {
            return Flow {
                borrows: flow.borrows,
                ..Flow::default()
            };
        }
        let taken = self.take(flow, value.span, &MovedHow::Value);
        taken.of_new_value(value.span)
    }

    /// The place an expression names, without reading it.
    fn place_of(&self, expr: &ir::Expr) -> Option<Place> {
        match &expr.kind {
            ir::ExprKind::Var(name) => self.lookup(name).map(Place::root),
            ir::ExprKind::FieldAccess { base, field } => {
                self.place_of(base).map(|base| base.child(field.clone()))
            }
            _ => {
                let (vec, _) = ir::element_access(expr)?;
                self.place_of(vec).map(|vec| vec.child(ELEMENT_STEP))
            }
        }
    }

    /// The indexes in the place `expr` get their values before anything
    /// happens to the place.
    fn eval_indexes(&mut self, expr: &ir::Expr) {
        for index in ir::place_indexes(expr) {
            self.eval(index, Want::Value);
        }
    }

    fn eval(&mut self, expr: &ir::Expr, want: Want) -> Flow {
        self.here = expr.span;
        self.refuse_function_value(expr);
        match &expr.kind {
            ir::ExprKind::Int(..)
            | ir::ExprKind::Float(..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit => Flow::default(),
            ir::ExprKind::Var(_) => self.eval_place(expr),
            ir::ExprKind::FieldAccess { base, field } => {
                if self.place_of(expr).is_some() {
                    return self.eval_place(expr);
                }
                let mut flow = self.eval(base, Want::Value);
                self.lose_other_parts(&mut flow, field, base);
                if !self.holds(&self.expr_type(expr)).any() {
                    return Flow::default();
                }
                self.project(flow, field, &self.expr_type(expr))
            }
            ir::ExprKind::TemplateLiteral { args, .. } => {
                for arg in args {
                    self.eval_and_discard(arg);
                }
                Flow::default()
            }
            ir::ExprKind::Call {
                callee,
                args,
                symbol,
                ..
            } => self.eval_call(expr, callee, args, *symbol),
            ir::ExprKind::Closure { params, body, .. } => Flow {
                borrows: self.eval_closure(expr, params, body),
                ..Flow::default()
            },
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.eval(cond, Want::Value);
                let before = self.state.clone();
                self.state.unreachable |= matches!(cond.kind, ir::ExprKind::Bool(false));
                let mut result = self.eval_block(then_block, want);
                let after_then = std::mem::replace(&mut self.state, before);
                // A `for` loop runs its body under `if true`.
                self.state.unreachable |= matches!(cond.kind, ir::ExprKind::Bool(true));
                result.join(self.eval_block(else_block, want));
                self.state.join(after_then);
                result
            }
            ir::ExprKind::While { cond, body, label } => {
                self.eval_loop(label.as_deref(), Some(cond), body)
            }
            ir::ExprKind::Loop { body, label } => self.eval_loop(label.as_deref(), None, body),
            ir::ExprKind::Break { expr: value, label } => {
                let mut flow = Flow::default();
                if let Some(value) = value {
                    let found = self.eval(value, Want::Value);
                    flow = self.finish_branch(found, value, Want::Value);
                }
                if let Some(index) = self.loop_index(label.as_deref()) {
                    self.check_refilled(Some(index), expr.span);
                    self.lose_scopes(self.loops[index].depth, Exit::Break(expr.span, index), &[]);
                    let ended = self.scope_roots[self.loops[index].depth..].concat();
                    self.leave_scope_of(&ended, &mut flow, expr.span);
                    let state = self.state_outside(self.loops[index].depth);
                    self.loops[index].breaks.join(state);
                    self.loops[index].result.join(flow);
                }
                self.state.unreachable = true;
                Flow::default()
            }
            ir::ExprKind::Continue { label } => {
                if let Some(index) = self.loop_index(label.as_deref()) {
                    self.check_refilled(Some(index), expr.span);
                    let exit = Exit::Continue(expr.span, index);
                    self.lose_scopes(self.loops[index].depth, exit, &[]);
                    let state = self.state_outside(self.loops[index].depth);
                    self.loops[index].continues.join(state);
                }
                self.state.unreachable = true;
                Flow::default()
            }
            ir::ExprKind::Return { expr: value } => {
                self.eval_return(value.as_deref(), expr.span);
                Flow::default()
            }
            ir::ExprKind::Match {
                expr: scrutinee,
                arms,
            } => self.eval_match(expr, scrutinee, arms, want),
            ir::ExprKind::Binary { op, lhs, rhs } => {
                self.eval_and_discard(lhs);
                if matches!(op, crate::ast::BinOp::And | crate::ast::BinOp::Or) {
                    let short = self.state.clone();
                    self.eval_and_discard(rhs);
                    self.state.join(short);
                } else {
                    self.eval_and_discard(rhs);
                }
                Flow::default()
            }
            ir::ExprKind::Unary { expr: inner, .. } => {
                self.eval_and_discard(inner);
                Flow::default()
            }
            ir::ExprKind::Borrow {
                expr: inner,
                mutable,
            } => self.eval_borrow(inner, *mutable, expr.span),
            ir::ExprKind::Await { expr: inner } => {
                self.awaited = Some(inner.node);
                let flow = self.eval(inner, Want::Value);
                let ty = self.expr_type(inner);
                if self.holds(&ty).any() {
                    self.absorb(
                        flow,
                        &ty,
                        inner.span,
                        &MovedHow::Call(Taker::unknown("await")),
                    );
                }
                self.end_references(expr.span);
                self.owned_if_handle(expr)
            }
            ir::ExprKind::Try { expr: inner } => {
                let flow = self.eval(inner, Want::Value);
                self.check_refilled(None, expr.span);
                self.check_function_exit();
                // The operand leaves with the error.
                let kept: Vec<Place> = flow.places.keys().cloned().collect();
                self.lose_scopes(0, Exit::Try(expr), &kept);
                if !self.holds(&self.expr_type(expr)).any() {
                    return Flow::default();
                }
                let ty = self.analysis.expand(&self.expr_type(inner));
                let step = if last_segment(base_of(&ty)) == "Option" {
                    "Some.0"
                } else {
                    "Ok.0"
                };
                let mut part = self.project(flow, step, &self.expr_type(expr));
                for sources in part.places.values_mut() {
                    // `?` itself moves the payload out of the place.
                    sources.insert(Source {
                        node: expr.node,
                        part: Vec::new(),
                        is_argument: false,
                    });
                }
                part
            }
            ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
                self.eval_block(block, want)
            }
            ir::ExprKind::StructInit { name, fields } => self.eval_struct(expr, name, fields),
        }
    }

    fn owned_if_handle(&self, expr: &ir::Expr) -> Flow {
        let ty = self.expr_type(expr);
        if self.holds(&ty).any() {
            Flow {
                owes: self.duties_of(&ty),
                ..Flow::owned()
            }
        } else {
            Flow::default()
        }
    }

    fn eval_place(&mut self, expr: &ir::Expr) -> Flow {
        let Some(place) = self.place_of(expr) else {
            return Flow::default();
        };
        self.eval_parts(expr, place, &[Vec::new()])
    }

    /// The value of a place of which only these parts are read.
    fn eval_parts(&mut self, expr: &ir::Expr, place: Place, parts: &[Vec<String>]) -> Flow {
        self.eval_indexes(expr);
        self.here = expr.span;
        let is_usable = self.use_loans(place.root, expr.span);
        let ty = self.expr_type(expr);
        if self.analysis.is_reference(&ty) {
            return match is_usable {
                true => self.eval_reference(&place, &ty, expr.span),
                false => Flow::default(),
            };
        }
        self.use_parts(&place, parts, expr.span);
        if is_usable {
            self.access(&place, Access::Read, expr.span);
        }
        let borrows = match self.state.loans.get(&place.root) {
            Some(loans) if place.path.is_empty() => loans.clone(),
            _ => Loans::new(),
        };
        if !self.holds(&ty).any() {
            return Flow {
                borrows,
                ..Flow::default()
            };
        }
        let source = Source {
            node: expr.node,
            part: Vec::new(),
            is_argument: false,
        };
        Flow {
            views: self.views_of(&place),
            places: Places::from([(place, BTreeSet::from([source]))]),
            borrows,
            ..Flow::default()
        }
    }

    /// A part of a value. The expression that reads the part is the one that
    /// moves it; only an argument moves when its call begins.
    fn project(&self, flow: Flow, step: &str, part_ty: &str) -> Flow {
        let holds = self.holds(part_ty);
        let places = flow
            .places
            .into_iter()
            .map(|(place, mut sources)| {
                sources.retain(|source| source.is_argument);
                (self.part_of(&place, &[step.to_string()]), sources)
            })
            .collect();
        // The part refers to another value only if it holds a handle itself.
        let views = flow
            .views
            .into_iter()
            .filter_map(|(owner, only_if)| match (&holds, only_if) {
                (Holds::No, _) => None,
                (Holds::Generic(params), None) => Some((owner, Some(params.clone()))),
                (_, only_if) => Some((owner, only_if)),
            })
            .collect();
        Flow {
            places,
            views,
            owes: self.duties_of_part(&flow.owes, step, part_ty),
            ..flow
        }
    }

    fn eval_struct(
        &mut self,
        expr: &ir::Expr,
        name: &str,
        fields: &[(String, ir::Expr, Span)],
    ) -> Flow {
        let ty = self.expr_type(expr);
        let mut result = Flow::default();
        let in_flight = self.in_flight.len();
        for (field, value, _) in fields {
            let flow = self.eval(value, Want::Value);
            let value_ty = self.expr_type(value);
            let new = self.begin_flight(&flow);
            let field_ty = self
                .analysis
                .field_type(&ty, field)
                .unwrap_or_else(|| value_ty.clone());
            let mut kept = self.keep(flow, &value_ty, &field_ty, value.span, &MovedHow::Value);
            if self.analysis.is_lock_right(&value_ty) {
                self.note_rebuilt_guard(&kept, value.span);
            }
            self.put_in_flight(new, &value_ty, value.span);
            kept.owes = duties_in(field, &kept.owes);
            result.join(kept);
        }
        self.in_flight.truncate(in_flight);
        // A literal around the number of a handle has no field with an owner.
        if result.views.is_empty() {
            result.may_own.join(MayOwn::ALONE);
        }
        self.finish_new_value(result, &ty, name, expr.span)
    }

    /// A new value of a type with a `drop` method owns its parts for good:
    /// `drop` can close them.
    fn finish_new_value(&mut self, flow: Flow, ty: &str, name: &str, span: Span) -> Flow {
        if !self.holds(ty).any() {
            return Flow::default();
        }
        if self.has_drop(ty) || self.has_drop(name) {
            // `ty` is the type of the new value, not of the part that moves.
            self.absorb(flow, "", span, &MovedHow::Value);
            return Flow::owned();
        }
        Flow {
            owned: true,
            owes: self.duties_of_new(&flow.owes, ty),
            ..flow
        }
    }

    /// Returns what the closure lends: the loans of the references it captured.
    fn eval_closure(
        &mut self,
        expr: &ir::Expr,
        params: &[ir::ClosureParam],
        body: &ir::Block,
    ) -> Loans {
        let mut captured = Vec::new();
        let mut references = Vec::new();
        let mut loans = Loans::new();
        for name in free_variables(params, body) {
            let Some(root) = self.lookup(&name) else {
                continue;
            };
            let ty = self.roots[root].ty.clone();
            let place = Place::root(root);
            if self.analysis.is_reference(&ty) {
                references.push((root, captured.len()));
            } else {
                join_loans(&mut loans, self.capture_loans(root, expr.span));
            }
            if self.holds(&ty).any() {
                self.use_place(&place, expr.span);
                // The code generator reads which variables move in, by name.
                let source = Source {
                    node: expr.node,
                    part: vec![name.clone()],
                    is_argument: false,
                };
                let flow = Flow {
                    views: self.views_of(&place),
                    places: Places::from([(place, BTreeSet::from([source]))]),
                    ..Flow::default()
                };
                let owes = self.absorb(flow, &ty, expr.span, &MovedHow::Closure);
                self.refuse_captured(&name, &ty, &owes, expr.span);
            } else {
                self.refuse_used_up(&place, &place, &[], expr.span);
            }
            captured.push((name, ty));
        }
        let outer = std::mem::take(&mut self.state);
        self.state.unreachable = outer.unreachable;
        let scopes = std::mem::take(&mut self.scopes);
        let scope_roots = std::mem::take(&mut self.scope_roots);
        let loops = std::mem::take(&mut self.loops);
        let refilled = std::mem::take(&mut self.refilled);
        let in_flight = std::mem::take(&mut self.in_flight);
        self.closures += 1;
        self.open_scope();
        let inside: Vec<RootId> = captured
            .into_iter()
            .map(|(name, ty)| self.bind((2, expr.node.0), &name, ty, RootKind::Captured))
            .collect();
        for param in params {
            let ty = param
                .ty
                .map(|id| self.type_of_id(id))
                .unwrap_or_else(|| "<?>".to_string());
            let duties = self.duties_of(&ty);
            let root = self.bind((3, expr.node.0), &param.name, ty, RootKind::Local);
            self.owe(&Place::root(root), &duties, expr.span);
        }
        self.open_scope();
        self.eval_stmts(body);
        if let Some(tail) = &body.tail {
            let flow = self.eval(tail, Want::Value);
            let ty = self.expr_type(tail);
            self.return_value(flow, &ty, &ty, tail.span);
        }
        self.lose_scopes(0, Exit::End(end_of(body.span)), &[]);
        self.closures -= 1;
        self.loops = loops;
        self.refilled = refilled;
        self.in_flight = in_flight;
        self.scope_roots = scope_roots;
        self.scopes = scopes;
        self.state = outer;
        // The body shows whether the closure changes what is behind a `RefMut`.
        for (root, index) in references {
            let changes = self.changes_behind.contains(&inside[index]);
            join_loans(&mut loans, self.capture_reference(root, changes, expr.span));
        }
        loans
    }

    fn loop_index(&self, label: Option<&str>) -> Option<usize> {
        match label {
            None => self.loops.len().checked_sub(1),
            Some(label) => self
                .loops
                .iter()
                .rposition(|frame| frame.label.as_deref() == Some(label)),
        }
    }

    fn eval_loop(
        &mut self,
        label: Option<&str>,
        cond: Option<&ir::Expr>,
        body: &ir::Block,
    ) -> Flow {
        let report = std::mem::replace(&mut self.report, false);
        let mut head = self.state.clone();
        if let Some(known) = self.heads.get(&std::ptr::from_ref(body)) {
            if !head.unreachable {
                head.join(known.clone());
            }
        }
        for _ in 0..MAX_LOOP_ROUNDS {
            self.state = head.clone();
            let (back, exit, result) = self.eval_loop_round(label, cond, body);
            let mut next = head.clone();
            next.join(back);
            if next == head {
                if !report {
                    self.heads.insert(body, head);
                    self.state = exit;
                    return result;
                }
                break;
            }
            head = next;
        }
        self.report = report;
        self.heads.insert(body, head.clone());
        self.state = head;
        let (_, exit, result) = self.eval_loop_round(label, cond, body);
        self.state = exit;
        result
    }

    /// One pass over the loop: the state at its end, the state after it, and
    /// the value `break` gives it.
    fn eval_loop_round(
        &mut self,
        label: Option<&str>,
        cond: Option<&ir::Expr>,
        body: &ir::Block,
    ) -> (State, State, Flow) {
        let unreachable = State {
            unreachable: true,
            ..State::default()
        };
        self.loops.push(LoopFrame {
            label: label.map(str::to_string),
            depth: self.scopes.len(),
            breaks: unreachable.clone(),
            continues: unreachable.clone(),
            result: Flow::default(),
            in_flight: self.in_flight.len(),
        });
        let mut exit = unreachable;
        if let Some(cond) = cond {
            self.eval(cond, Want::Value);
            if !matches!(cond.kind, ir::ExprKind::Bool(true)) {
                exit = self.state.clone();
            }
        }
        self.eval_block(body, Want::Nothing);
        let frame = self.loops.pop().expect("loop frame");
        let mut back = std::mem::take(&mut self.state);
        back.join(frame.continues);
        exit.join(frame.breaks);
        (back, exit, frame.result)
    }

    fn eval_match(
        &mut self,
        expr: &ir::Expr,
        scrutinee: &ir::Expr,
        arms: &[ir::MatchArm],
        want: Want,
    ) -> Flow {
        self.open_scope();
        let flow = self.eval(scrutinee, Want::Value);
        let ty = self.expr_type(scrutinee);
        let flow = self.settle(flow, &ty, (4, expr.node.0), scrutinee.span);
        let matched = flow.places.keys().map(|place| self.with_origins(place));
        let matched: Vec<Vec<Place>> = matched.collect();
        let mut pending = std::mem::take(&mut self.state);
        let mut after = State {
            unreachable: true,
            ..State::default()
        };
        let mut result = Flow::default();
        let mut earlier = Vec::new();
        for arm in arms {
            self.state = pending.clone();
            self.open_scope();
            self.bind_pattern(&arm.pattern, &flow, &ty);
            self.narrow_duties(&flow, &arm.pattern, &earlier, &ty);
            if arm.guard.is_none() {
                earlier.push(&arm.pattern);
            }
            if let Some(guard) = &arm.guard {
                let since = (self.replaced.len(), self.changed.len());
                self.eval(guard, Want::Value);
                for places in &matched {
                    self.refuse_changed_by_guard(places, since);
                }
                let depth = self.scopes.len() - 1;
                pending.join(self.state_outside(depth));
            }
            let value = self.eval(&arm.body, want);
            let mut value = self.finish_branch(value, &arm.body, want);
            if want == Want::Value {
                let ending = self.scope_roots.last().cloned().unwrap_or_default();
                self.leave_scope_of(&ending, &mut value, arm.body.span);
            }
            result.join(value);
            self.lose_arm(&flow, arm.body.span);
            self.close_scope();
            after.join(std::mem::take(&mut self.state));
        }
        if arms.is_empty() {
            after = pending;
        }
        self.state = after;
        self.close_scope();
        result
    }

    /// Something puts a new value into `place`, or changes the one there.
    fn note_changed(&mut self, place: &Place, span: Span) {
        let ty = self.place_type(place).unwrap_or_default();
        if !self.holds(&ty).any() && !self.analysis.is_plain(&ty, &mut Vec::new()) {
            self.changed.push((place.clone(), span));
        }
    }

    /// A matched value with one owner stays in its place, the first of
    /// `places`, which is a part of the others. The names in the arms and the
    /// tests of the later arms need the value from before the guard. `since`
    /// is the number of replacements and of changes before that.
    fn refuse_changed_by_guard(&mut self, places: &[Place], since: (usize, usize)) {
        if self.state.unreachable {
            return;
        }
        let mut changes = self.replaced[since.0..]
            .iter()
            .chain(&self.changed[since.1..]);
        let change = changes.find(|(changed, _)| {
            let mut changed = self.with_origins(changed).into_iter();
            changed.any(|changed| places.iter().any(|place| place.overlaps(&changed)))
        });
        let Some((part, at)) = change.cloned() else {
            return;
        };
        let ty = self.place_type(&places[0]).unwrap_or_default();
        if let Some(Some(params)) = self.holds(&ty).only_if() {
            self.copies_type_params(&params, at);
            return;
        }
        let name = self.describe(&places[0]);
        let part = self.describe(&part);
        let matched = if name == part {
            "it"
        } else {
            &format!("'{name}'")
        };
        let message = format!("the guard changes '{part}' while the `match` looks at {matched}");
        let help = format!(
            "change '{part}' in the body of the arm, or compute the condition before the `match`"
        );
        self.unique_error("E1265", message, at, help, &ty);
        // That the names of the arm lost their value is the same mistake.
        for name in self.scopes.last().into_iter().flat_map(BTreeMap::values) {
            self.state.moved.remove(&Place::root(*name));
        }
    }

    /// Gives a value that belongs to the expression a place of its own, so
    /// that patterns can name its parts.
    fn settle(&mut self, flow: Flow, ty: &str, key: (u8, u32), span: Span) -> Flow {
        if !flow.owned || !self.holds(ty).any() {
            return flow;
        }
        let owes = self.unmet_duties(&flow);
        let root = self.new_root(
            key,
            "<temporary>",
            ty.to_string(),
            RootKind::Temporary,
            Places::new(),
        );
        self.owe(&Place::root(root), &owes, span);
        if !flow.carried.is_empty() {
            self.state.carried.insert(root, flow.carried);
            if flow.new_on_a_path {
                self.state.new_on_a_path.insert(root);
            }
        }
        self.store_views(root, flow.views.clone(), flow.may_own);
        let mut places = flow.places;
        places.insert(Place::root(root), BTreeSet::new());
        Flow {
            places,
            owned: false,
            may_own: flow.may_own,
            own_at: flow.own_at,
            views: flow.views,
            carried: BTreeSet::new(),
            new_on_a_path: false,
            borrows: flow.borrows,
            owes: Duties::new(),
        }
    }

    fn bind_pattern(&mut self, pattern: &ir::Pattern, flow: &Flow, ty: &str) {
        match &pattern.kind {
            ir::PatternKind::Var(name) => self.bind_part(pattern.node, name, flow, ty),
            ir::PatternKind::Binding {
                name,
                pattern: inner,
            } => {
                self.bind_part(pattern.node, name, flow, ty);
                self.bind_pattern(inner, flow, ty);
            }
            ir::PatternKind::Or { patterns } => {
                for alternative in patterns {
                    self.bind_pattern(alternative, flow, ty);
                }
            }
            ir::PatternKind::Variant { name, args } if name == TUPLE_PATTERN => {
                self.bind_elements(args, flow, ty);
            }
            ir::PatternKind::Variant { name, args } => {
                let payload = self.analysis.payload_type(ty, name).unwrap_or_default();
                let step = format!("{}.0", last_segment(name));
                let part = self.project(flow.clone(), &step, &payload);
                match args.as_slice() {
                    [arg] => self.bind_pattern(arg, &part, &payload),
                    args => self.bind_elements(args, &part, &payload),
                }
            }
            ir::PatternKind::Struct { fields, .. } => {
                for field in fields {
                    let field_ty = self
                        .analysis
                        .field_type(ty, &field.name)
                        .unwrap_or_default();
                    let part = self.project(flow.clone(), &field.name, &field_ty);
                    self.bind_pattern(&field.pattern, &part, &field_ty);
                }
            }
            ir::PatternKind::Wildcard
            | ir::PatternKind::Int(..)
            | ir::PatternKind::Bool(_)
            | ir::PatternKind::Char(_)
            | ir::PatternKind::String(_)
            | ir::PatternKind::Unit
            | ir::PatternKind::Float(_)
            | ir::PatternKind::Range { .. } => {}
        }
    }

    /// Binds the elements of a tuple of type `ty`.
    fn bind_elements(&mut self, elements: &[ir::Pattern], flow: &Flow, ty: &str) {
        for (index, element) in elements.iter().enumerate() {
            let step = index.to_string();
            let element_ty = self.analysis.field_type(ty, &step).unwrap_or_default();
            let part = self.project(flow.clone(), &step, &element_ty);
            self.bind_pattern(element, &part, &element_ty);
        }
    }

    fn bind_part(&mut self, node: ir::NodeId, name: &str, flow: &Flow, ty: &str) {
        let tracked = self.holds(ty).any();
        // The alternatives of an or-pattern bind the same name.
        let known = self
            .scopes
            .last()
            .and_then(|scope| scope.get(name).copied());
        if let (Some(root), true) = (known, tracked) {
            for (place, sources) in &flow.places {
                let known = self.roots[root].origins.entry(place.clone());
                known.or_default().extend(sources.iter().cloned());
            }
            return;
        }
        let root = self.bind((5, node.0), name, ty.to_string(), RootKind::Local);
        if !tracked {
            return;
        }
        self.roots[root].origins = flow.places.clone();
        self.store_views(root, flow.views.clone(), flow.may_own);
    }

    // ---- calls ----

    fn eval_call(
        &mut self,
        expr: &ir::Expr,
        callee: &ir::Expr,
        args: &[ir::Expr],
        symbol: Option<ir::SymbolId>,
    ) -> Flow {
        let name = callee_name(callee);
        if symbol.is_none() {
            if self.calls_function_value(callee) {
                // The closure uses the references that it captured when the
                // call runs, after the arguments have their values.
                let flow = self.eval(callee, Want::Value);
                let mut held = Vec::from_iter(self.hold_loans(&flow, callee));
                let in_flight = self.in_flight.len();
                for arg in args {
                    let flow = self.eval(arg, Want::Value);
                    held.extend(self.hold_loans(&flow, arg));
                    let ty = self.expr_type(arg);
                    if self.holds(&ty).any() {
                        let how = MovedHow::Call(Taker::unknown(&name));
                        let new = self.begin_flight(&flow);
                        self.absorb(flow, &ty, arg.span, &how);
                        self.put_in_flight(new, &ty, arg.span);
                    }
                }
                self.in_flight.truncate(in_flight);
                self.use_held(held, expr.span);
                return self.owned_if_handle(expr);
            }
            if self.analysis.is_variant(&name) && self.analysis.function_named(&name).is_empty() {
                return self.eval_variant(expr, &name, args);
            }
        }
        let mut resolved = self.resolve_callee(callee, args, symbol, &name);
        resolved.is_list_literal = is_list_literal(expr, callee, args);
        let mut operands: Vec<&ir::Expr> = Vec::new();
        if resolved.has_receiver_base {
            if let ir::ExprKind::FieldAccess { base, .. } = &callee.kind {
                operands.push(base);
            }
        }
        operands.extend(args);
        self.eval_operands(expr, &resolved, &operands)
    }

    fn calls_function_value(&self, callee: &ir::Expr) -> bool {
        match &callee.kind {
            ir::ExprKind::Var(name) => self.lookup(name).is_some(),
            ir::ExprKind::FieldAccess { field, .. } if is_dereference(field) => true,
            ir::ExprKind::FieldAccess { .. } => {
                last_segment(base_of(&self.expr_type(callee))) == "Fn"
                    && self.place_of(callee).is_some()
            }
            _ => true,
        }
    }

    fn eval_variant(&mut self, expr: &ir::Expr, name: &str, args: &[ir::Expr]) -> Flow {
        let ty = self.expr_type(expr);
        let payload = self.analysis.payload_type(&ty, name);
        let mut result = Flow::default();
        let in_flight = self.in_flight.len();
        for (index, arg) in args.iter().enumerate() {
            let flow = self.eval(arg, Want::Value);
            let new = self.begin_flight(&flow);
            let arg_ty = self.expr_type(arg);
            let slot_ty = match &payload {
                Some(payload) if args.len() == 1 => payload.clone(),
                Some(payload) => self
                    .analysis
                    .field_type(payload, &index.to_string())
                    .unwrap_or_else(|| arg_ty.clone()),
                None => arg_ty.clone(),
            };
            result.join(self.keep(flow, &arg_ty, &slot_ty, arg.span, &MovedHow::Value));
            self.put_in_flight(new, &arg_ty, arg.span);
        }
        self.in_flight.truncate(in_flight);
        if args.is_empty() {
            return result;
        }
        let mut finished = self.finish_new_value(result.clone(), &ty, "", expr.span);
        if result == Flow::default() {
            finished.owned = false;
        }
        finished
    }

    fn resolve_callee(
        &self,
        callee: &ir::Expr,
        args: &[ir::Expr],
        symbol: Option<ir::SymbolId>,
        name: &str,
    ) -> Callee {
        let is_method_syntax = matches!(&callee.kind, ir::ExprKind::FieldAccess { base, .. }
            if !is_module_path(base, &|name| self.lookup(name).is_some()));
        let display_name = match name {
            FOR_ITERATOR | FOR_NEXT => "for",
            _ => name,
        };
        let targets = match symbol {
            Some(symbol) => self.analysis.targets_of(symbol),
            None => {
                let first = args.first().map(|arg| self.expr_type(arg));
                self.analysis
                    .named_targets(name, first.as_deref(), is_method_syntax)
            }
        };
        let infos: Vec<_> = targets
            .iter()
            .filter_map(|symbol| self.analysis.functions.get(symbol))
            .collect();
        let only_target = match infos.as_slice() {
            [info] => Some(info.func),
            _ => None,
        };
        let mut summary = known_summary(name).unwrap_or_default();
        summary.join(&self.analysis.join_summaries(&targets));
        if targets.is_empty() && matches!(name, FOR_ITERATOR | FOR_NEXT) {
            // The value is its own iterator.
            summary.returned.insert(0, BTreeSet::from([Vec::new()]));
        }
        let signature = only_target.map(|func| Signature {
            generics: generic_names(&func.generics),
            params: func
                .params
                .iter()
                .map(|param| self.type_of_id(param.ty))
                .collect(),
        });
        Callee {
            name: display_name.to_string(),
            is_list_literal: false,
            targets,
            has_receiver_base: is_method_syntax
                && infos
                    .first()
                    .is_none_or(|info| info.func.params.len() != args.len()),
            mutable_receiver: infos.iter().any(|info| {
                let receiver = info.func.params.first();
                receiver.is_some_and(|param| param.mutable_receiver)
            }),
            body_known: only_target
                .is_some_and(|func| !func.is_intrinsic && !func.is_extern && !func.is_async),
            summary,
            signature,
        }
    }

    fn eval_operands(&mut self, expr: &ir::Expr, callee: &Callee, operands: &[&ir::Expr]) -> Flow {
        let mut flows = Vec::with_capacity(operands.len());
        let mut types = Vec::with_capacity(operands.len());
        let mut held = Vec::new();
        let mut moved = vec![false; operands.len()];
        let mut replaced = Vec::with_capacity(operands.len());
        let mut duties = vec![Duties::new(); operands.len()];
        let result_ty = self.expr_type(expr);
        let in_flight = self.in_flight.len();
        for (index, operand) in operands.iter().enumerate() {
            let parts = callee.parts_read(index);
            let operand = match (callee.summary.takes(index), handle_owner(operand)) {
                // `close(stream.handle)` closes `stream`.
                (true, Some(owner)) if self.holds(&self.expr_type(owner)).any() => owner,
                _ => operand,
            };
            let flow = match self.place_of(operand) {
                Some(place) => self.eval_parts(operand, place, &parts),
                None => self.eval(operand, Want::Value),
            };
            let ty = self.expr_type(operand);
            held.extend(self.hold_loans(&flow, operand));
            let boxed = callee
                .signature
                .as_ref()
                .and_then(|sig| sig.params.get(index))
                .filter(|param| self.boxes_handle(&ty, param));
            let new = self.begin_flight(&flow);
            if callee.summary.changed.contains(&index) {
                let how = self.moved_into(callee, index, false);
                self.note_passed_to_changer(&flow, how, operand.span);
            }
            let flow = if !self.holds(&ty).any() {
                Flow {
                    borrows: flow.borrows,
                    ..Flow::default()
                }
            } else if callee.summary.takes(index)
                || boxed.is_some()
                || (callee.changes_and_returns(index) && self.is_lent(&flow))
            {
                let how = self.moved_into(callee, index, false);
                duties[index] = self.absorb(flow, &ty, operand.span, &how);
                self.put_in_flight(new, &ty, operand.span);
                if let Some(param) = boxed {
                    self.refuse_boxed(&ty, param, &duties[index], operand.span);
                }
                Flow::owned()
            } else if let Some(kept) = self.kept_arguments.get(&operand.node).cloned() {
                moved[index] = true;
                let how = self.moved_into(callee, index, !callee.changes_and_returns(index));
                let left = self.move_with_result(flow, &kept, operand, &how);
                self.lose_parts_not_kept(&new, &kept, &ty, operand.span);
                self.put_in_flight(new, &ty, operand.span);
                left
            } else {
                self.settle(flow, &ty, (7, operand.node.0), operand.span)
            };
            self.refuse_intrinsic(callee, index, &ty, &duties[index], &result_ty, operand.span);
            flows.push(flow);
            types.push(ty);
            replaced.push(self.replaced.len());
        }
        self.in_flight.truncate(in_flight);
        // A later operand can move or replace what an earlier one still refers
        // to.
        for (index, operand) in operands.iter().enumerate() {
            if callee.summary.takes(index) || moved[index] {
                continue;
            }
            for place in flows[index].places.clone().into_keys() {
                self.use_parts(&place, &callee.parts_read(index), operand.span);
                self.refuse_replaced(&place, replaced[index], operand.span);
            }
        }
        let stays = |index: &usize| !callee.summary.takes(*index) && !moved[*index];
        let staying = (0..operands.len()).filter(stays);
        self.note_overlaps(callee, &held, operands, &flows, staying);
        if let (true, Some(flow)) = (callee.mutable_receiver, flows.first()) {
            // The method can replace any part of the receiver.
            if let Some(receiver) = self.place_of(operands[0]) {
                self.note_changed(&receiver, expr.span);
                self.access(&receiver, Access::BorrowMut, expr.span);
            }
            for place in flow.places.clone().into_keys() {
                self.lose_names(&place, expr.span);
                self.replaced.push((place, expr.span));
            }
            if let Some(receiver) = self.place_of(operands[0]) {
                self.read_by_invariants(&receiver, expr.span);
            }
        }
        self.lose_names_in_changed_maps(callee, operands, &flows, &types, expr.span);
        self.refuse_overlap(&held, operands);
        self.use_held(held, expr.span);
        self.check_copied_type_params(expr, callee, &types);
        self.copy_map_values(callee, &types, expr.span);
        self.refuse_changes_in_boxes(callee, &types, &result_ty, expr.span);
        if self.refuse_lost_arguments(expr, callee, &types, &duties) {
            self.forget_duties(&flows);
        }
        self.leave_to_methods(callee, &types, &flows);
        self.use_up_arguments(callee, operands);
        if is_never(&result_ty) {
            self.state.unreachable = true;
            return Flow::default();
        }
        if !self.holds(&result_ty).any() {
            return Flow::default();
        }
        for (index, paths) in &callee.summary.returned {
            if let (false, Some(flow)) = (callee.summary.takes(*index), flows.get(*index)) {
                self.share_argument(flow, paths, operands[*index]);
            }
        }
        let mut result = self.call_result(callee, operands, flows, &result_ty);
        for (index, operand) in operands.iter().enumerate() {
            if callee.changes_and_returns(index) {
                let how = self.moved_into(callee, index, false);
                self.move_into_result(operand, &how, &mut result);
            }
        }
        result
    }

    /// An argument in `place` whose value a later argument closed, by putting
    /// a new one there. `since` is the number of replacements before that.
    fn refuse_replaced(&mut self, place: &Place, since: usize, span: Span) {
        if self.state.unreachable {
            return;
        }
        let origins = self.with_origins(place);
        let replacement = self.replaced[since..]
            .iter()
            .find(|(replaced, _)| origins.iter().any(|origin| origin.overlaps(replaced)));
        let Some((part, at)) = replacement.cloned() else {
            return;
        };
        let ty = self.place_type(&part).unwrap_or_default();
        if let Some(Some(params)) = self.holds(&ty).only_if() {
            self.copies_type_params(&params, span);
            return;
        }
        let name = self.describe(place);
        let part = self.describe(&part);
        let message =
            format!("use of moved value '{name}': a later argument of the call replaces it");
        let help = format!("assign the new value to '{part}' before or after the call");
        let file = self.info.file.clone();
        let diagnostic = self.unique_error("E1277", message, span, help, &ty);
        Self::note(
            diagnostic,
            &file,
            at,
            format!("'{part}' gives up the value here"),
        );
    }

    /// An argument whose parts `kept` the result of the call takes along.
    fn move_with_result(
        &mut self,
        flow: Flow,
        kept: &MovedParts,
        operand: &ir::Expr,
        how: &MovedHow,
    ) -> Flow {
        let mut left = Flow {
            places: Places::new(),
            ..flow
        };
        for (place, sources) in flow.places {
            if self.is_kept(&place) {
                left.places.insert(place, sources);
                continue;
            }
            for path in kept {
                let part = self.part_of(&place, path);
                left.carried.extend(self.carried_by(&part));
                let arguments = sources.iter().filter(|source| source.is_argument);
                let mut moved: BTreeSet<Source> = arguments.cloned().collect();
                moved.insert(Source {
                    node: operand.node,
                    part: path.clone(),
                    is_argument: true,
                });
                self.move_place(&part, &moved, operand.span, how);
            }
        }
        left
    }

    fn call_result(
        &self,
        callee: &Callee,
        operands: &[&ir::Expr],
        flows: Vec<Flow>,
        ty: &str,
    ) -> Flow {
        let summary = &callee.summary;
        let only_if = self.holds(ty).only_if().unwrap_or_default();
        let mut result = Flow {
            owned: true,
            may_own: summary.result_may_own,
            ..Flow::default()
        };
        for (index, paths) in &summary.returned {
            if summary.takes(*index) {
                result.may_own.join(MayOwn::ALONE);
                continue;
            }
            let Some(flow) = flows.get(*index) else {
                continue;
            };
            result.carried.extend(flow.carried.iter().cloned());
            for (place, sources) in &flow.places {
                let argument_sources = sources.iter().filter(|source| source.is_argument);
                let argument_sources: Vec<_> = argument_sources.cloned().collect();
                if self.is_kept(place) {
                    // The result names a value that its owner keeps.
                    result.may_own.join(self.may_own(place));
                    let owners = self.owners_of(place).into_iter();
                    let owners = owners.map(|owner| (owner, only_if.clone()));
                    join_views(&mut result.views, owners);
                } else {
                    for path in paths {
                        let sources = result.places.entry(self.part_of(place, path)).or_default();
                        sources.extend(argument_sources.iter().cloned());
                        sources.insert(Source {
                            node: operands[*index].node,
                            part: path_of_fields(path),
                            is_argument: true,
                        });
                    }
                }
            }
            join_views(&mut result.views, flow.views.clone());
        }
        if let Some(owner) = self.box_of_result(callee, operands) {
            join_views(&mut result.views, [(owner, only_if.clone())]);
        }
        for index in &summary.viewed {
            let Some(flow) = flows.get(*index) else {
                continue;
            };
            for place in flow.places.keys() {
                let mut owners = self.owners_of(place);
                if self.may_own(place).any() {
                    // On one path nobody else has the container. Or it comes from a map, and
                    // another thread can remove it there.
                    owners.insert(Owner::Place(place.clone()));
                }
                let owners = owners.into_iter().map(|owner| (owner, only_if.clone()));
                join_views(&mut result.views, owners);
            }
            // The result is behind the reference in the argument.
            for place in flow.borrows.keys() {
                let lenders = self.lenders_of(place).map(Owner::Place);
                let owners = lenders.map(|owner| (owner, only_if.clone()));
                join_views(&mut result.views, owners.collect::<Vec<_>>());
            }
            join_views(&mut result.views, flow.views.clone());
        }
        if summary.borrows_maps {
            let owner = Owner::Other("the shared value".to_string());
            join_views(&mut result.views, [(owner, only_if)]);
        } else if summary.borrowed_result && !self.analysis.has_only_own_maps(ty, &self.generics) {
            join_views(&mut result.views, [(Owner::Stored, only_if)]);
        }
        if result.views.is_empty() {
            result.may_own.join(MayOwn::ALONE);
        }
        if result.views.is_empty() && !self.makes_no_value(callee) {
            result.owes = self.duties_of(ty);
        }
        result
    }

    /// A generic function that copies values of a type parameter cannot be
    /// called with a handle type for it.
    fn check_copied_type_params(&mut self, expr: &ir::Expr, callee: &Callee, types: &[String]) {
        let Some(signature) = &callee.signature else {
            return;
        };
        if callee.summary.copied_type_params.is_empty() {
            return;
        }
        let mut bindings = BTreeMap::new();
        for (param, found) in signature.params.iter().zip(types) {
            unify(param, found, &signature.generics, &mut bindings);
        }
        for (param, reason) in &callee.summary.copied_type_params {
            let bound = if projection::is_projection(param) {
                let (names, types): (Vec<_>, Vec<_>) = bindings.clone().into_iter().unzip();
                Some(self.analysis.substitute(param, &names, &types))
            } else {
                bindings.get(param).cloned()
            };
            let Some(bound) = &bound else {
                continue;
            };
            match self.holds(bound) {
                Holds::No => {}
                Holds::Generic(params) => self.copies_type_params(&params, expr.span),
                Holds::Yes => {
                    let message = format!(
                        "'{}' copies values of its type parameter '{param}', but a value of type '{bound}' has a single owner",
                        callee.name
                    );
                    let part = (self.analysis).unique_part(bound, &self.generics, &mut Vec::new());
                    let what = match part {
                        Some(UniquePart::Drop(_)) => "value with the `drop` method",
                        Some(UniquePart::MustEnd(_)) => "value that must be ended",
                        Some(UniquePart::Handle(_)) | None => "handle",
                    };
                    let help = format!("call a function that moves the value, or keep the {what} outside and pass a value that can be shared");
                    let diagnostic = self.unique_error("E1328", message, expr.span, help, bound);
                    Self::note(
                        diagnostic,
                        &reason.file,
                        reason.span,
                        format!("a value of type '{param}' is copied here"),
                    );
                }
            }
        }
    }
}

/// Whether the call is a step of a list literal. The type checker turns
/// `[a, b]` into `vec.push(vec.vec_of(a), b)`, where each callee and each call
/// has the span of the literal. In `list.push(b)`, which it also rewrites, the
/// first argument is shorter than the call and starts with it.
pub(crate) fn is_list_literal(expr: &ir::Expr, callee: &ir::Expr, args: &[ir::Expr]) -> bool {
    let Some(first) = args.first() else {
        return false;
    };
    callee.span == expr.span
        && match callee_name(callee).as_str() {
            "vec_of" => first.span.start > expr.span.start,
            "push" => first.span == expr.span,
            _ => false,
        }
}

/// `x` in `x.handle`.
fn handle_owner(expr: &ir::Expr) -> Option<&ir::Expr> {
    match &expr.kind {
        ir::ExprKind::FieldAccess { base, field } if field == "handle" => Some(base),
        _ => None,
    }
}

/// The closing brace of a block.
fn end_of(block: Span) -> Span {
    Span::new(block.end.saturating_sub(1), block.end)
}

/// Why a place behind a reference would stay empty.
struct StaysEmpty<'s> {
    because: &'s str,
    help: &'s str,
    label: String,
}

/// Whether a new value in `refilled` also fills `place`. An element of a vector
/// inside does not count: nothing marks the element as empty.
fn fills(refilled: &Place, place: &Place) -> bool {
    place.is_within(refilled)
        && !place.path[refilled.path.len()..]
            .iter()
            .any(|step| step == ELEMENT_STEP)
}

/// The part of `path` before the first payload: the generated code moves a
/// payload together with the enum around it.
fn path_of_fields(path: &[String]) -> Vec<String> {
    path.iter()
        .take_while(|step| !step.contains('.'))
        .cloned()
        .collect()
}

enum OuterOwner {
    Param(usize),
    Other,
    Inner,
}

fn is_never(ty: &str) -> bool {
    ty == "!"
}

fn generic_names(generics: &[ir::GenericParam]) -> Vec<String> {
    generics.iter().map(|param| param.name.clone()).collect()
}

fn callee_name(callee: &ir::Expr) -> String {
    match &callee.kind {
        ir::ExprKind::Var(name) => name.clone(),
        ir::ExprKind::FieldAccess { field, .. } => field.clone(),
        _ => "the function value".to_string(),
    }
}

fn method_name(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

/// The name without its module or type path.
pub(crate) fn last_segment(name: &str) -> &str {
    let name = name.rsplit("::").next().unwrap_or(name);
    name.rsplit('.').next().unwrap_or(name)
}

/// `ty` without its type arguments.
pub(crate) fn base_of(ty: &str) -> &str {
    ty.split('[').next().unwrap_or(ty).trim()
}

/// The name that [`category_of_name`] knows a type by.
fn short_name(ty: &str) -> &str {
    if ty.starts_with("dyn ") {
        "dyn"
    } else {
        last_segment(base_of(ty))
    }
}

/// The type arguments in `ty`: `Int` and `Bool` in `Map[Int, Bool]`.
pub(crate) fn type_args(ty: &str) -> Vec<String> {
    let (Some(start), Some(end)) = (ty.find('['), ty.rfind(']')) else {
        return Vec::new();
    };
    if end <= start {
        return Vec::new();
    }
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut current = String::new();
    for ch in ty[start + 1..end].chars() {
        match ch {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                args.push(current.trim().to_string());
                current.clear();
                continue;
            }
            _ => {}
        }
        current.push(ch);
    }
    if !current.trim().is_empty() {
        args.push(current.trim().to_string());
    }
    args
}

/// Replaces the type parameters `params` in `ty` with `args`.
fn substitute(ty: &str, params: &[String], args: &[String]) -> String {
    if params.is_empty() || args.is_empty() {
        return ty.to_string();
    }
    let mut out = String::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        match params.iter().position(|param| param == word) {
            Some(index) if index < args.len() => out.push_str(&args[index]),
            _ => out.push_str(word),
        }
        word.clear();
    };
    for ch in ty.chars() {
        if ch.is_alphanumeric() || matches!(ch, '_' | '.' | ':') {
            word.push(ch);
        } else {
            flush(&mut word, &mut out);
            out.push(ch);
        }
    }
    flush(&mut word, &mut out);
    out
}

/// Binds the type parameters of `param` to the matching parts of `found`.
fn unify(param: &str, found: &str, generics: &[String], bindings: &mut BTreeMap<String, String>) {
    let param = param.trim();
    if generics.iter().any(|name| name == param) {
        if !found.is_empty() && !found.contains("<?>") {
            bindings
                .entry(param.to_string())
                .or_insert_with(|| found.to_string());
        }
        return;
    }
    // `I::Item` does not say what `I` is.
    if projection::is_projection(param) {
        return;
    }
    if last_segment(base_of(param)) != last_segment(base_of(found)) {
        return;
    }
    for (param, found) in type_args(param).iter().zip(type_args(found)) {
        unify(param, &found, generics, bindings);
    }
}

/// Whether `base` in `base.name(...)` is a module path, not a value.
fn is_module_path(base: &ir::Expr, is_local: &dyn Fn(&str) -> bool) -> bool {
    match &base.kind {
        ir::ExprKind::Var(name) => !is_local(name),
        ir::ExprKind::FieldAccess { base, .. } => is_module_path(base, is_local),
        _ => false,
    }
}

/// Numbers the groups of functions that call each other (the strongly connected
/// components, after Tarjan), callees first.
fn call_groups(
    callees: &BTreeMap<ir::SymbolId, BTreeSet<ir::SymbolId>>,
) -> BTreeMap<ir::SymbolId, usize> {
    let mut group = BTreeMap::new();
    let mut groups = 0;
    // The number of each visited function, and the lowest one it reaches.
    let mut seen: BTreeMap<ir::SymbolId, (usize, usize)> = BTreeMap::new();
    let mut open = Vec::new();
    for start in callees.keys() {
        if seen.contains_key(start) {
            continue;
        }
        let mut path = Vec::new();
        let mut next = Some(*start);
        loop {
            if let Some(symbol) = next.take() {
                seen.insert(symbol, (seen.len(), seen.len()));
                open.push(symbol);
                path.push((symbol, callees[&symbol].iter()));
            }
            let Some((symbol, rest)) = path.last_mut() else {
                break;
            };
            let symbol = *symbol;
            if let Some(callee) = rest.find(|callee| callees.contains_key(callee)) {
                match seen.get(callee) {
                    None => next = Some(*callee),
                    Some((number, _)) if !group.contains_key(callee) => {
                        let number = *number;
                        let lowest = &mut seen.get_mut(&symbol).expect("visited").1;
                        *lowest = number.min(*lowest);
                    }
                    Some(_) => {}
                }
                continue;
            }
            path.pop();
            let (number, lowest) = seen[&symbol];
            if let Some((caller, _)) = path.last() {
                let above = &mut seen.get_mut(caller).expect("visited").1;
                *above = lowest.min(*above);
            }
            if number == lowest {
                while let Some(member) = open.pop() {
                    group.insert(member, groups);
                    if member == symbol {
                        break;
                    }
                }
                groups += 1;
            }
        }
    }
    group
}

pub(crate) fn visit_block(block: &ir::Block, visit: &mut dyn FnMut(&ir::Expr)) {
    for stmt in &block.stmts {
        match stmt {
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Assign { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => visit_expr(expr, visit),
            ir::Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    visit_expr(expr, visit);
                }
            }
        }
    }
    if let Some(tail) = &block.tail {
        visit_expr(tail, visit);
    }
}

pub(crate) fn visit_expr(expr: &ir::Expr, visit: &mut dyn FnMut(&ir::Expr)) {
    visit(expr);
    match &expr.kind {
        ir::ExprKind::Call { callee, args, .. } => {
            visit_expr(callee, visit);
            args.iter().for_each(|arg| visit_expr(arg, visit));
        }
        ir::ExprKind::TemplateLiteral { args, .. } => {
            args.iter().for_each(|arg| visit_expr(arg, visit));
        }
        ir::ExprKind::Closure { body, .. }
        | ir::ExprKind::Loop { body, .. }
        | ir::ExprKind::UnsafeBlock { block: body }
        | ir::ExprKind::Block { block: body } => visit_block(body, visit),
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            visit_expr(cond, visit);
            visit_block(then_block, visit);
            visit_block(else_block, visit);
        }
        ir::ExprKind::While { cond, body, .. } => {
            visit_expr(cond, visit);
            visit_block(body, visit);
        }
        ir::ExprKind::Break { expr: value, .. } | ir::ExprKind::Return { expr: value } => {
            if let Some(value) = value {
                visit_expr(value, visit);
            }
        }
        ir::ExprKind::Match { expr, arms } => {
            visit_expr(expr, visit);
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    visit_expr(guard, visit);
                }
                visit_expr(&arm.body, visit);
            }
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            visit_expr(lhs, visit);
            visit_expr(rhs, visit);
        }
        ir::ExprKind::Unary { expr, .. }
        | ir::ExprKind::Borrow { expr, .. }
        | ir::ExprKind::Await { expr }
        | ir::ExprKind::Try { expr }
        | ir::ExprKind::FieldAccess { base: expr, .. } => visit_expr(expr, visit),
        ir::ExprKind::StructInit { fields, .. } => {
            fields
                .iter()
                .for_each(|(_, value, _)| visit_expr(value, visit));
        }
        ir::ExprKind::Int(..)
        | ir::ExprKind::Float(..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_)
        | ir::ExprKind::Continue { .. } => {}
    }
}

/// The names that `expr` uses and does not define.
fn names_in(expr: &ir::Expr) -> BTreeSet<String> {
    let mut free = FreeVariables::default();
    free.expr(expr);
    free.found
}

/// The names a closure body uses that neither its parameters nor its own
/// bindings define, in name order. Names of functions are among them, but not
/// that of a function that is only called: a local can have the same name.
fn free_variables(params: &[ir::ClosureParam], body: &ir::Block) -> BTreeSet<String> {
    let bound = params.iter().map(|param| param.name.clone()).collect();
    let mut free = FreeVariables {
        scopes: vec![bound],
        found: BTreeSet::new(),
    };
    free.block(body);
    free.found
}

/// The names that the guard and the body of a `match` arm use and that neither
/// of them defines. The names of its pattern are among them.
pub(crate) fn free_variables_of_arm(arm: &ir::MatchArm) -> BTreeSet<String> {
    let mut free = FreeVariables {
        scopes: Vec::new(),
        found: BTreeSet::new(),
    };
    arm.guard.iter().for_each(|guard| free.expr(guard));
    free.expr(&arm.body);
    free.found
}

#[derive(Default)]
struct FreeVariables {
    scopes: Vec<BTreeSet<String>>,
    found: BTreeSet<String>,
}

impl FreeVariables {
    fn name(&mut self, name: &str) {
        if !self.scopes.iter().any(|scope| scope.contains(name)) {
            self.found.insert(name.to_string());
        }
    }

    fn define(&mut self, name: &str) {
        self.scopes
            .last_mut()
            .expect("open scope")
            .insert(name.to_string());
    }

    fn scoped(&mut self, visit: impl FnOnce(&mut Self)) {
        self.scopes.push(BTreeSet::new());
        visit(self);
        self.scopes.pop();
    }

    fn block(&mut self, block: &ir::Block) {
        self.scoped(|free| {
            for stmt in &block.stmts {
                match stmt {
                    ir::Stmt::Let { name, expr, .. } => {
                        free.expr(expr);
                        free.define(name);
                    }
                    ir::Stmt::Assign { target, expr, .. } => {
                        free.name(target);
                        free.expr(expr);
                    }
                    ir::Stmt::Expr { expr, .. } | ir::Stmt::Assert { expr, .. } => free.expr(expr),
                    ir::Stmt::Return { expr, .. } => {
                        if let Some(expr) = expr {
                            free.expr(expr);
                        }
                    }
                }
            }
            if let Some(tail) = &block.tail {
                free.expr(tail);
            }
        });
    }

    fn pattern(&mut self, pattern: &ir::Pattern) {
        match &pattern.kind {
            ir::PatternKind::Var(name) => self.define(name),
            ir::PatternKind::Binding { name, pattern } => {
                self.define(name);
                self.pattern(pattern);
            }
            ir::PatternKind::Or { patterns } | ir::PatternKind::Variant { args: patterns, .. } => {
                patterns.iter().for_each(|pattern| self.pattern(pattern));
            }
            ir::PatternKind::Struct { fields, .. } => {
                fields.iter().for_each(|field| self.pattern(&field.pattern));
            }
            _ => {}
        }
    }

    fn expr(&mut self, expr: &ir::Expr) {
        match &expr.kind {
            ir::ExprKind::Var(name) => self.name(name),
            ir::ExprKind::Closure { params, body, .. } => self.scoped(|free| {
                params.iter().for_each(|param| free.define(&param.name));
                free.block(body);
            }),
            ir::ExprKind::Match { expr, arms } => {
                self.expr(expr);
                for arm in arms {
                    self.scoped(|free| {
                        free.pattern(&arm.pattern);
                        if let Some(guard) = &arm.guard {
                            free.expr(guard);
                        }
                        free.expr(&arm.body);
                    });
                }
            }
            ir::ExprKind::Call {
                callee,
                args,
                symbol,
                ..
            } => {
                if !ir::names_function(callee, *symbol) {
                    self.expr(callee);
                }
                args.iter().for_each(|arg| self.expr(arg));
            }
            ir::ExprKind::TemplateLiteral { args, .. } => {
                args.iter().for_each(|arg| self.expr(arg));
            }
            ir::ExprKind::Loop { body, .. }
            | ir::ExprKind::UnsafeBlock { block: body }
            | ir::ExprKind::Block { block: body } => self.block(body),
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.expr(cond);
                self.block(then_block);
                self.block(else_block);
            }
            ir::ExprKind::While { cond, body, .. } => {
                self.expr(cond);
                self.block(body);
            }
            ir::ExprKind::Break { expr: value, .. } | ir::ExprKind::Return { expr: value } => {
                if let Some(value) = value {
                    self.expr(value);
                }
            }
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            ir::ExprKind::Unary { expr, .. }
            | ir::ExprKind::Borrow { expr, .. }
            | ir::ExprKind::Await { expr }
            | ir::ExprKind::Try { expr }
            | ir::ExprKind::FieldAccess { base: expr, .. } => self.expr(expr),
            ir::ExprKind::StructInit { fields, .. } => {
                fields.iter().for_each(|(_, value, _)| self.expr(value));
            }
            ir::ExprKind::Int(..)
            | ir::ExprKind::Float(..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit
            | ir::ExprKind::Continue { .. } => {}
        }
    }
}
