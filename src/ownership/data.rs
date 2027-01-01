//! Borrow, take and share for data (ADR 0002, rules 4 to 8).
//!
//! [`analyze_data`] answers two questions about values that can have more
//! than one owner. Which parameters does a function take over? And where does
//! something keep a value that is also needed elsewhere, so that the value gets
//! a second owner (a *share*)?
//!
//! It turns each function into [`Step`]s: reads, kept values and changes, in
//! evaluation order. [`Liveness`] then walks the steps backwards with the set of
//! places that are read later. A kept value that is not read later is taken.
//!
//! Bindings borrow where they can: `let name = user.name;`, a pattern binding,
//! the item of a `for` loop and what a closure captures stand for the place
//! they come from. When that place changes or moves while the binding is still
//! used, the binding has to own its value. The walk finds this out, so such a
//! function is turned into steps again with the binding as an owner.
//!
//! Whatever the analysis cannot decide counts as a share.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::*;
use crate::ast::{BinOp, UnaryOp};
use crate::contracts::old::{old_value, old_values};
use crate::ir_builder::PLACE_INDEX_BINDING_PREFIX;
use refill::{Index, Refill};

mod map_reads;
mod refill;

/// What [`analyze_data`] found out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DataOwnership {
    /// What each function does with its parameters. A parameter that is not
    /// data has the mode of its handles, or [`ParamMode::Use`].
    pub params: BTreeMap<ir::SymbolId, Vec<ParamMode>>,
    /// The values that something keeps, by file and position.
    pub kept: Vec<KeptValue>,
}

/// A place in the source where something keeps a value of a data type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptValue {
    pub file: String,
    pub module: Option<String>,
    pub function: String,
    /// The expression whose value is kept.
    pub span: Span,
    /// The name of the value, or a description of it.
    pub value: String,
    pub ty: String,
    pub keeper: Keeper,
    /// Whether this happens on every turn of a loop.
    pub in_loop: bool,
    /// `None` when the value is handed over: this was its last use.
    pub share: Option<Share>,
}

/// Why a kept value needs a second owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Share {
    pub reason: ShareReason,
    pub later_use: Option<Span>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ShareReason {
    /// The value is read again.
    ReadAgain,
    /// The value is an element, and its container keeps it.
    Element,
    /// The value belongs to a closure, which can be called again.
    Closure,
    /// The value belongs to the caller: it is part of `&mut self`, of a
    /// reference, or of a resource that the function only uses.
    Caller,
    /// The value is a part of something whose `drop` method needs all of it.
    Drop,
    /// The value has a closure or a `dyn` value in it. That can hold something
    /// with a `drop` method, which runs when the scope ends.
    ScopeEnd,
}

/// What keeps a value.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Keeper {
    /// The function or method that is called.
    Call(String),
    /// A list literal.
    List,
    Field(String),
    /// An element that is assigned; the name is that of the `Vec`.
    Element(String),
    /// The payload of this enum variant.
    Payload(String),
    Variable(String),
    Closure,
    Result,
    /// A value of this `dyn` type.
    Dyn(String),
    /// The value of an `if`, a `match` or a block, which is a new value on
    /// another path.
    Branch,
    ForLoop,
    /// An operand whose place changes before the operation reads it.
    Operand,
}

impl Keeper {
    /// The kind and the name of the keeper, as the JSON report has them.
    pub fn parts(&self) -> (&'static str, Option<&str>) {
        match self {
            Keeper::Call(name) => ("call", Some(name)),
            Keeper::List => ("list", None),
            Keeper::Field(name) => ("field", Some(name)),
            Keeper::Element(name) => ("element", Some(name)),
            Keeper::Payload(name) => ("payload", Some(name)),
            Keeper::Variable(name) => ("variable", Some(name)),
            Keeper::Closure => ("closure", None),
            Keeper::Result => ("result", None),
            Keeper::Dyn(name) => ("dyn", Some(name)),
            Keeper::Branch => ("branch", None),
            Keeper::ForLoop => ("for_loop", None),
            Keeper::Operand => ("operand", None),
        }
    }
}

impl ShareReason {
    pub fn name(self) -> &'static str {
        match self {
            ShareReason::ReadAgain => "read_again",
            ShareReason::Element => "element",
            ShareReason::Closure => "closure",
            ShareReason::Caller => "caller",
            ShareReason::Drop => "drop",
            ShareReason::ScopeEnd => "scope_end",
        }
    }
}

/// Finds the parameter modes of every function and the values that something
/// keeps, for all types that are not unique, and stores them in
/// `program.ownership.data`. The program must have passed [`check`].
pub fn analyze_data(
    program: &mut ir::Program,
    checked: &TypecheckOutput,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
) {
    let analysis = Analysis::new(program, checked, file, item_modules, module_files);
    let mut data = DataAnalysis::new(&analysis, program, None);
    data.solve();
    let (params, kept) = data.modes_and_kept_values();
    program.ownership.data = DataOwnership { params, kept };
}

/// Closures that captured a reference. `E1332`: something keeps the closure, so
/// it can run after the place behind the reference is gone. `E1340`: the closure
/// runs in `panic.catch` and can change the place, so the program could go on with
/// a value that is half changed. The program must have passed [`check`]. Without
/// such a closure this does nothing.
pub fn check_captured_references(
    program: &ir::Program,
    checked: &TypecheckOutput,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
) -> Vec<Diagnostic> {
    if !program.ownership.captures_references {
        return Vec::new();
    }
    let analysis = Analysis::new(program, checked, file, item_modules, module_files);
    let mut data = DataAnalysis::new(&analysis, program, None);
    data.solve();
    let mut found = BTreeMap::new();
    for (symbol, info) in &analysis.functions {
        if info.func.is_intrinsic || info.func.is_extern || !analysis.touches_references(info.func)
        {
            continue;
        }
        let Analyzed {
            kept_references,
            caught_references,
            ..
        } = data.analyze(*symbol);
        let kept = kept_references.into_iter().map(|(captured, keeper)| {
            let refused = captured.refuse(&keeper, &info.file);
            (captured, refused)
        });
        let caught = caught_references.into_iter().map(|(captured, runner)| {
            let refused = captured.refuse_in_catch(runner.as_deref(), &info.file);
            (captured, refused)
        });
        for (captured, refused) in kept.chain(caught) {
            let key = (info.file.clone(), captured.closure.start, captured.name);
            found.entry(key).or_insert(refused);
        }
    }
    found.into_values().collect()
}

impl Captured {
    fn refuse(&self, keeper: &Keeper, file: &str) -> Diagnostic {
        let what = match keeper {
            Keeper::Result => "returned".to_string(),
            Keeper::Call(name) => format!("passed to '{name}', which keeps it"),
            Keeper::List => "put into a list".to_string(),
            Keeper::Field(name) => format!("stored in field '{name}'"),
            Keeper::Element(name) => format!("stored in an element of '{name}'"),
            Keeper::Payload(name) => format!("stored in '{name}'"),
            Keeper::Dyn(name) => format!("turned into a '{name}'"),
            _ => "kept".to_string(),
        };
        let name = &self.name;
        let message = format!("a closure that captured the reference '{name}' cannot be {what}");
        Diagnostic::error("E1332", message, file, self.closure).with_help(format!(
            "capture the value: read it before the closure, `let value = *{name};`, and use `value` in it"
        ))
    }

    /// `runner` is the function that passes the closure to `panic.catch`.
    fn refuse_in_catch(&self, runner: Option<&str>, file: &str) -> Diagnostic {
        let name = &self.name;
        let place = runner.map(|runner| format!(", where '{runner}' runs it"));
        let message = format!(
            "a closure that captured the `RefMut` '{name}' cannot run in 'panic.catch'{}",
            place.unwrap_or_default()
        );
        Diagnostic::error("E1340", message, file, self.closure).with_help(format!(
            "a panic could leave the value behind '{name}' half changed. To change it, read it before the closure, return the new value from the closure, and assign it to `*{name}` afterwards. To read it only, capture a `Ref`: `let value = &*{name};`"
        ))
    }
}

/// The module with `catch`.
const CATCH_MODULE: &str = "std.panic";
/// What `catch` calls: it runs its argument.
const CATCH_INTRINSIC: &str = "aic_panic_catch_intrinsic";
/// The step from a `Vec` to an element that something reads out of it. It
/// stands for the `Option` around the element too.
const ELEMENT: &str = "[]";
/// The step from the iterator of a loop to its current item. The number of the
/// loop follows.
const LOOP_ITEM: &str = "[item ";
/// The step from the iterator of a loop to the items that are left. Each turn reads it.
const NEXT: &str = "[next]";
/// The step from a value to one that it only leads to, as an `Arc` does.
const SHARED_VALUE: &str = "[shared]";

impl Analysis<'_> {
    /// Whether every part of the type is plain. A type that nothing explains
    /// counts as data.
    pub(super) fn is_plain(&self, ty: &str, open: &mut Vec<String>) -> bool {
        let ty = ty.trim();
        let short = short_name(ty);
        if let Some(category) = self.category_of_name(short) {
            return category == ValueCategory::Plain;
        }
        let args = type_args(ty);
        if matches!(short, "Tuple" | "Option" | "Result") {
            return args.iter().all(|arg| self.is_plain(arg, open));
        }
        // A recursive type needs heap blocks.
        if short == "Vec" || open.iter().any(|seen| seen == ty) || open.len() > 24 {
            return false;
        }
        open.push(ty.to_string());
        let parts = self.parts_of(short, &args);
        let is_plain =
            parts.is_some_and(|parts| parts.iter().all(|part| self.is_plain(part, open)));
        open.pop();
        is_plain
    }

    /// The types of the fields and payloads of a named type, or the type that it is an
    /// alias of. `None` if nothing explains the type.
    fn parts_of(&self, short: &str, args: &[String]) -> Option<Vec<String>> {
        let mut parts = Vec::new();
        let mut is_known = false;
        if let Some((params, target)) = self.alias(short) {
            is_known = true;
            parts.push(self.substitute(target, params, args));
        } else {
            for def in self.structs.get(short).into_iter().flatten() {
                is_known = true;
                let fields = def.fields.iter();
                parts.extend(fields.map(|(_, ty)| self.substitute(ty, &def.generics, args)));
            }
            for def in self.enums.get(short).into_iter().flatten() {
                is_known = true;
                let payloads = def.variants.iter().filter_map(|(_, ty)| ty.as_ref());
                parts.extend(payloads.map(|ty| self.substitute(ty, &def.generics, args)));
            }
        }
        is_known.then_some(parts)
    }

    /// Whether the type has a closure or a `dyn` value in it, which can hold
    /// anything, or a value that may be the last one to keep a channel or a lock
    /// open. The end of such a value can be seen, so it does not come early.
    fn can_hide_handle(&self, ty: &str, open: &mut Vec<String>) -> bool {
        let ty = ty.trim();
        let short = short_name(ty);
        let category = self.category_of_name(short);
        let is_counted = COUNTED_TYPES.contains(&short) && category.is_some();
        if short == "Fn" || ty.starts_with("dyn ") || is_counted {
            return true;
        }
        let args = type_args(ty);
        if matches!(short, "Tuple" | "Option" | "Result" | "Vec") {
            return args.iter().any(|arg| self.can_hide_handle(arg, open));
        }
        if category.is_some() || open.iter().any(|seen| seen == ty) || open.len() > 24 {
            return false;
        }
        open.push(ty.to_string());
        let parts = self.parts_of(short, &args).unwrap_or_default();
        let found = parts.iter().any(|part| self.can_hide_handle(part, open));
        open.pop();
        found
    }

    fn visible_ends(&self) -> BTreeMap<ir::SymbolId, BTreeSet<String>> {
        let mut visible: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for instance in &self.checked.generic_instantiations {
            let is_visible: Vec<bool> = instance
                .type_args
                .iter()
                .map(|ty| {
                    self.holds(ty, &BTreeSet::new()).any()
                        || self.can_hide_handle(ty, &mut Vec::new())
                })
                .collect();
            if !is_visible.contains(&true) {
                continue;
            }
            let symbols = match instance.symbol {
                Some(symbol) => vec![symbol],
                None => self.function_named(&instance.name).to_vec(),
            };
            for symbol in symbols {
                let Some(info) = self.functions.get(&symbol) else {
                    continue;
                };
                let names = info.func.generics.iter().map(|param| &param.name);
                let is_same = names.len() == is_visible.len();
                let names = names
                    .enumerate()
                    .filter(|(index, _)| !is_same || is_visible[*index]);
                let ends = visible.entry(symbol).or_default();
                ends.extend(names.map(|(_, name)| name.clone()));
            }
        }
        visible
    }
}

pub(super) struct Indexes {
    order: CallOrder,
    /// The type parameters of each function that an instance binds to a type whose values have
    /// an end that a program can see, see `lends`.
    visible_ends: BTreeMap<ir::SymbolId, BTreeSet<String>>,
    plain_types: HashMap<ir::NodeId, &'static str>,
}

/// A single report borrows a single immutable program and its checker
/// output. There is no key to validate across edits and no stored solution.
pub(crate) struct ReportInputs<'a> {
    program: &'a ir::Program,
    analysis: Analysis<'a>,
}

impl<'a> ReportInputs<'a> {
    pub(crate) fn new(
        program: &'a ir::Program,
        checked: &'a TypecheckOutput,
        file: &str,
        item_modules: &[Option<Vec<String>>],
        module_files: &BTreeMap<String, String>,
    ) -> Self {
        Self {
            program,
            analysis: Analysis::new(
                program,
                checked,
                file,
                Some(item_modules),
                Some(module_files),
            ),
        }
    }

    pub(crate) fn all_functions(
        &self,
    ) -> (DataOwnership, BTreeMap<ir::SymbolId, Vec<ParameterMode>>) {
        let mut data = DataAnalysis::new(&self.analysis, self.program, None);
        data.solve();
        let modes = modes::of_data(self.program, &self.analysis, &data, &data.params);
        let (params, kept) = data.modes_and_kept_values();
        (DataOwnership { params, kept }, modes)
    }

    /// The all-function solve already belongs to this checked program.
    pub(crate) fn modes_after_analysis(&self) -> BTreeMap<ir::SymbolId, Vec<ParameterMode>> {
        let data = DataAnalysis::new(&self.analysis, self.program, None);
        modes::of_data(
            self.program,
            &self.analysis,
            &data,
            &self.program.ownership.data.params,
        )
    }

    /// A separate fixed point even when every body happens to be reachable.
    pub(crate) fn call_plan(
        &self,
        exported: &BTreeSet<ir::SymbolId>,
        with_code: &BTreeSet<ir::SymbolId>,
    ) -> CallPlan {
        let roots = calls::Roots {
            exported,
            with_code,
        };
        DataAnalysis::new(&self.analysis, self.program, Some(roots)).call_plan()
    }
}

pub(super) struct DataAnalysis<'a> {
    analysis: &'a Analysis<'a>,
    /// What the functions do with handles.
    handles: &'a BTreeMap<ir::SymbolId, FnOwnership>,
    /// Where handles move.
    moves: &'a BTreeMap<ir::NodeId, MovedParts>,
    /// The variables that stand for a value which something else has too.
    names: &'a BTreeMap<BindingKey, NameFor>,
    /// The types of the values in a `ThreadLocal`, see `map_reads.rs`.
    in_thread_locals: BTreeSet<String>,
    /// The types of the values that a closure of the program can change through a `RefMut`
    /// which it captured, see `map_reads.rs`.
    in_closures: BTreeSet<String>,
    order: &'a CallOrder,
    visible_ends: &'a BTreeMap<ir::SymbolId, BTreeSet<String>>,
    /// The types of the expressions that `TypecheckOutput::expr_types` leaves out.
    plain_types: &'a HashMap<ir::NodeId, &'static str>,
    pub(super) params: CallModes,
    /// The parameters of each function that `panic.catch` runs.
    caught_params: BTreeMap<ir::SymbolId, BTreeSet<usize>>,
    /// Set when the modes are for generated code, see `calls.rs`: the functions
    /// that own all their parameters.
    owning: Option<&'a BTreeSet<ir::SymbolId>>,
    /// Set with `owning`: the functions that the program can call. The others
    /// are not analyzed and own their parameters.
    reached: Option<BTreeSet<ir::SymbolId>>,
    /// The functions whose modes were read, see `solve`.
    params_read: RefCell<BTreeSet<ir::SymbolId>>,
    /// Where each function borrows, for generated code.
    borrows: BTreeMap<ir::SymbolId, Borrows>,
    /// What each function keeps, when the modes are not for generated code.
    kept: BTreeMap<ir::SymbolId, Vec<KeptValue>>,
    known_categories: RefCell<HashMap<BTreeSet<String>, HashMap<String, ValueCategory>>>,
}

/// What the result of a call refers to, when it is not a new value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResultView {
    /// An element of the first argument.
    Element(ElementRead),
    /// A value that something outside the function keeps.
    Shared,
}

impl<'a> DataAnalysis<'a> {
    pub(super) fn new(
        analysis: &'a Analysis<'a>,
        program: &'a ir::Program,
        roots: Option<calls::Roots<'a>>,
    ) -> Self {
        let checked = analysis.checked;
        let index = analysis.data_inputs.get_or_init(|| Indexes {
            order: analysis.call_order(),
            visible_ends: analysis.visible_ends(),
            plain_types: checked.plain_expr_types.iter().copied().collect(),
        });
        let mut data = DataAnalysis {
            reached: roots.map(|roots| calls::reached_functions(analysis, &index.order, roots)),
            order: &index.order,
            plain_types: &index.plain_types,
            analysis,
            handles: &program.ownership.functions,
            moves: &program.ownership.moves,
            names: &program.ownership.names,
            in_thread_locals: BTreeSet::new(),
            in_closures: BTreeSet::new(),
            params: BTreeMap::new(),
            caught_params: BTreeMap::new(),
            borrows: BTreeMap::new(),
            kept: BTreeMap::new(),
            owning: roots.map(|roots| roots.exported),
            params_read: RefCell::default(),
            known_categories: RefCell::default(),
            visible_ends: &index.visible_ends,
        };
        // Map reads depend on the functions reached from these roots.
        data.find_thread_locals(&checked.generic_instantiations);
        data.find_changing_closures(checked);
        data
    }

    /// The modes and borrows for generated code.
    pub(super) fn call_plan(mut self) -> (CallModes, Borrows, BTreeSet<ir::SymbolId>) {
        self.solve();
        let mut borrows = Borrows::default();
        for mut found in self.borrows.into_values() {
            borrows.lets.append(&mut found.lets);
            borrows.patterns.append(&mut found.patterns);
            borrows.branches.append(&mut found.branches);
            borrows.elements.append(&mut found.elements);
            borrows.closures.append(&mut found.closures);
            borrows.loops.append(&mut found.loops);
            borrows.refilled.append(&mut found.refilled);
        }
        (self.params, borrows, self.reached.unwrap_or_default())
    }

    /// Computes the modes of all functions, callees first. They only change
    /// from "use" to "take", so this ends.
    pub(super) fn solve(&mut self) {
        let mut pending = BTreeSet::new();
        for (symbol, info) in &self.analysis.functions {
            let func = info.func;
            let mut params = self.handle_modes(*symbol, func);
            let is_data: Vec<bool> = func
                .params
                .iter()
                .map(|param| self.param_is_data(func, param))
                .collect();
            let known = known_summary(&func.name);
            let keeps_all = func.is_async || (func.is_intrinsic && known.is_none());
            for (index, mode) in params.iter_mut().enumerate() {
                let keeps = keeps_all || known.as_ref().is_some_and(|known| known.takes(index));
                if is_data[index] && keeps {
                    *mode = ParamMode::Take;
                }
            }
            let is_reached = self.reached.as_ref().is_none_or(|it| it.contains(symbol));
            if let Some(owning) = self.owning {
                if func.is_async || info.drops || owning.contains(symbol) || !is_reached {
                    params.fill(ParamMode::Take);
                }
                let summary = self.handles.get(symbol);
                for (index, mode) in params.iter_mut().enumerate() {
                    if summary.is_some_and(|summary| summary.takes_or_returns(index)) {
                        *mode = ParamMode::Take;
                    }
                }
            }
            self.params.insert(*symbol, params);
            if func.name == CATCH_INTRINSIC {
                self.caught_params.insert(*symbol, BTreeSet::from([0]));
            }
            if is_reached && !func.is_intrinsic && !func.is_extern {
                pending.insert((self.order.group_of(*symbol), *symbol));
            }
        }
        let mut readers: BTreeMap<ir::SymbolId, BTreeSet<ir::SymbolId>> = BTreeMap::new();
        while let Some((_, symbol)) = pending.pop_first() {
            let Analyzed {
                takes,
                kept,
                caught_params,
                borrows,
                ..
            } = self.analyze(symbol);
            // A function is analyzed again when the modes that it read change. So the last
            // result for each one is the result with the final modes.
            if self.owning.is_some() {
                self.borrows.insert(symbol, borrows);
            } else {
                self.kept.insert(symbol, kept);
            }
            for callee in self.params_read.take() {
                readers.entry(callee).or_default().insert(symbol);
            }
            let mut changed = BTreeSet::new();
            for (symbol, index) in takes {
                let Some(modes) = self.params.get_mut(&symbol) else {
                    continue;
                };
                if modes[index] == ParamMode::Use {
                    modes[index] = ParamMode::Take;
                    changed.insert(symbol);
                }
            }
            for index in caught_params {
                if self.caught_params.entry(symbol).or_default().insert(index) {
                    changed.insert(symbol);
                }
            }
            for symbol in changed {
                let again = readers.get(&symbol).into_iter().flatten();
                pending.extend(again.map(|reader| (self.order.group_of(*reader), *reader)));
            }
        }
    }

    /// What the function does with the handles in its parameters.
    fn handle_modes(&self, symbol: ir::SymbolId, func: &ir::Function) -> Vec<ParamMode> {
        let generics = generics_of(func);
        let summary = self.handles.get(&symbol);
        func.params
            .iter()
            .enumerate()
            .map(|(index, param)| {
                let ty = self.analysis.type_of_id(param.ty);
                let is_unique = self.category(&ty, &generics) == ValueCategory::Unique;
                let takes = summary.is_some_and(|summary| summary.takes_or_returns(index));
                if is_unique && takes {
                    ParamMode::Take
                } else {
                    ParamMode::Use
                }
            })
            .collect()
    }

    /// `&mut self` is an exclusive borrow and never takes.
    fn param_is_data(&self, func: &ir::Function, param: &ir::Param) -> bool {
        let ty = self.analysis.type_of_id(param.ty);
        !param.mutable_receiver && self.category(&ty, &generics_of(func)) == ValueCategory::Data
    }

    /// After [`Self::solve`]: the modes of all functions, and the values that they keep.
    fn modes_and_kept_values(self) -> (CallModes, Vec<KeptValue>) {
        let mut kept: Vec<KeptValue> = self.kept.into_values().flatten().collect();
        kept.sort_by(|a, b| {
            let key = |kept: &KeptValue| (kept.span.start, kept.span.end);
            (&a.file, key(a), &a.keeper).cmp(&(&b.file, key(b), &b.keeper))
        });
        kept.dedup();
        (self.params, kept)
    }

    /// Turns the function into steps and walks them, until no other binding or
    /// closure has to own its value.
    fn analyze(&self, symbol: ir::SymbolId) -> Analyzed {
        let info = &self.analysis.functions[&symbol];
        let mut owners = Owners::default();
        loop {
            let mut lowering = Lowering::new(self, symbol, info, owners.clone());
            lowering.run();
            let mut walk = Liveness {
                lowering: &lowering,
                record: true,
                heads: BTreeMap::new(),
                has_new_head: false,
                owners: owners.clone(),
                shares: vec![None; lowering.keeps.len()],
                last_sources: BTreeSet::new(),
                kept_items: BTreeSet::new(),
            };
            walk.run_all();
            let loops = walk.loop_modes();
            if walk.owners == owners {
                let shares = walk.shares;
                lowering.borrows.loops = loops;
                return lowering.finish(shares);
            }
            owners = walk.owners;
        }
    }

    pub(super) fn category(&self, ty: &str, generics: &BTreeSet<String>) -> ValueCategory {
        let known = self.known_categories.borrow();
        let types = known.get(generics);
        if let Some(category) = types.and_then(|types| types.get(ty)) {
            return *category;
        }
        drop(known);
        let category = match self.analysis.holds_handle(ty, generics) {
            Holds::Yes => ValueCategory::Unique,
            Holds::Generic(_) => ValueCategory::Data,
            Holds::No if self.analysis.is_plain(ty, &mut Vec::new()) => ValueCategory::Plain,
            Holds::No => ValueCategory::Data,
        };
        let mut known = self.known_categories.borrow_mut();
        let types = known.entry(generics.clone()).or_default();
        types.insert(ty.to_string(), category);
        category
    }

    /// Whether a function value in `symbol` borrows an argument of type `ty` when its result
    /// has no storage. A value whose end a program can see goes over: one with a single owner,
    /// and one with a channel, a lock, a closure or a `dyn` value in it. All instances of a
    /// generic function have one plan, so a type parameter that one of them binds to such a
    /// type counts as one. `Generator::callback_borrows` has the same rule for the types of an
    /// instance. Where it borrows more than this, the generated code counts what it keeps.
    fn lends(&self, symbol: ir::SymbolId, ty: &str, generics: &BTreeSet<String>) -> bool {
        let is_visible = match self.analysis.holds(ty, generics) {
            Holds::No => false,
            Holds::Yes => true,
            // An associated type is not one of the type parameters.
            Holds::Generic(names) => names.iter().any(|name| {
                let visible = self.visible_ends.get(&symbol);
                !generics.contains(name) || visible.is_some_and(|visible| visible.contains(name))
            }),
        };
        self.category(ty, generics) == ValueCategory::Data
            && !is_visible
            && !self.analysis.can_hide_handle(ty, &mut Vec::new())
    }

    /// What the result of `symbol` refers to: the element reads of `std.vec`,
    /// the reads of shared values, and functions that only pass their
    /// parameters on to such a function. Generated code runs the read of an
    /// element in the place of the call.
    fn result_view(&self, symbol: ir::SymbolId, depth: usize) -> Option<ResultView> {
        let func = self.analysis.functions.get(&symbol)?.func;
        match func.name.as_str() {
            "aic_vec_get_intrinsic" => return Some(ResultView::Element(ElementRead::Get)),
            "aic_vec_first_intrinsic" => return Some(ResultView::Element(ElementRead::First)),
            "aic_vec_last_intrinsic" => return Some(ResultView::Element(ElementRead::Last)),
            "aic_map_get_intrinsic" => return Some(ResultView::Element(ElementRead::MapGet)),
            name if known_summary(name).is_some_and(|known| known.borrowed_result) => {
                return Some(ResultView::Shared);
            }
            _ => {}
        }
        if func.is_async || !func.body.stmts.is_empty() || depth > 8 {
            return None;
        }
        let ir::ExprKind::Call {
            symbol: Some(callee),
            ..
        } = &func.body.tail.as_ref()?.kind
        else {
            return None;
        };
        match self.result_view(*callee, depth + 1)? {
            ResultView::Shared => Some(ResultView::Shared),
            ResultView::Element(read) => passed_on(func).map(|_| ResultView::Element(read)),
        }
    }

    /// A text operation that can produce items one by one, including a wrapper
    /// that only passes all its arguments on in order.
    fn is_text_source(&self, symbol: ir::SymbolId, arity: usize, depth: usize) -> bool {
        let Some(info) = self.analysis.functions.get(&symbol) else {
            return false;
        };
        if info.func.is_intrinsic {
            return matches!(
                (info.func.name.as_str(), arity),
                ("aic_string_split_intrinsic", 2) | ("aic_char_chars_intrinsic", 1)
            );
        }
        depth <= 8
            && passed_on(info.func)
                .is_some_and(|callee| self.is_text_source(callee, arity, depth + 1))
    }
}

/// The function that gets all parameters of `func` and gives its result, when that call can
/// stand in the place of a call of `func`. A clause is checked around the call.
fn passed_on(func: &ir::Function) -> Option<ir::SymbolId> {
    let has_clause = func.requires.is_some() || func.ensures.is_some();
    if func.is_async || has_clause || !func.body.stmts.is_empty() {
        return None;
    }
    let ir::ExprKind::Call { args, symbol, .. } = &func.body.tail.as_ref()?.kind else {
        return None;
    };
    let passes_on = |(arg, param): (&ir::Expr, &ir::Param)| matches!(&arg.kind, ir::ExprKind::Var(name) if *name == param.name);
    let passes_all =
        args.len() == func.params.len() && args.iter().zip(&func.params).all(passes_on);
    symbol.filter(|_| passes_all)
}

fn generics_of(func: &ir::Function) -> BTreeSet<String> {
    func.generics.iter().map(|g| g.name.clone()).collect()
}

/// The result for one function.
struct Analyzed {
    /// Parameters that turned out to take, of this function and of the ones it
    /// calls in tail position.
    takes: BTreeSet<(ir::SymbolId, usize)>,
    kept: Vec<KeptValue>,
    kept_references: Vec<(Captured, Keeper)>,
    /// The `RefMut`s in closures that `panic.catch` runs, with the function in
    /// between.
    caught_references: Vec<(Captured, Option<String>)>,
    /// The parameters that are such a closure, or that one captured.
    caught_params: BTreeSet<usize>,
    borrows: Borrows,
}

/// The first part of the key of a `let` binding, with its symbol.
const LET_KEY: u8 = 1;
/// The first part of the key of a name in a pattern, with its node.
const PATTERN_KEY: u8 = 5;

/// The bindings and closures that cannot borrow.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Owners {
    bindings: BTreeSet<BindingKey>,
    closures: BTreeSet<ir::NodeId>,
    /// `if` and `match` expressions whose value something takes. Which place
    /// it comes from is only known on each path.
    branches: BTreeSet<ir::NodeId>,
    /// `match` expressions with a guard that changes the matched value. The names
    /// in the arms stand for the value from before.
    matches: BTreeSet<ir::NodeId>,
    /// The hidden iterators of the `for` loops that move the elements out.
    loops: BTreeSet<BindingKey>,
    /// The calls that read a value of a `Map` and give it an owner.
    reads: BTreeSet<ir::NodeId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LocalKind {
    Owned,
    Param(usize),
    /// `&mut self`.
    MutableSelf,
    /// A variable of the function around a closure, inside the closure.
    Captured,
    /// A parameter that a closure borrows, see `DataAnalysis::lends`.
    Lent,
    /// Stands for all values that something outside the function keeps.
    Outside,
}

impl Local {
    fn hold_references(&mut self, references: Vec<Captured>) {
        self.captures.extend(places_behind(&references).cloned());
        self.references.extend(references);
    }

    /// The places that the part `path` of the binding stands for.
    fn places_for<'p>(&'p self, path: &'p [String]) -> impl Iterator<Item = Place> + 'p {
        // `r.*&` is the place that `r` refers to.
        let path = match path.split_first() {
            Some((step, rest)) if self.is_reference && step == REFERENCE_FIELD => rest,
            _ => path,
        };
        self.origins.iter().map(|origin| origin.join(path))
    }
}

#[derive(Debug, Clone)]
struct Local {
    name: String,
    ty: String,
    kind: LocalKind,
    /// The places the binding stands for. Without any, it owns its value.
    origins: Vec<Place>,
    /// For a binding whose value is a closure that borrows: the closure, and
    /// what it captured.
    closures: BTreeSet<ir::NodeId>,
    captures: Vec<Place>,
    /// See [`Value::references`]. `captures` has their places too.
    references: Vec<Captured>,
    /// `None` for a binding that can never become an owner.
    key: Option<BindingKey>,
    /// The `if` and `match` expressions that the value came through, see
    /// [`Value::branches`].
    branches: BTreeSet<ir::NodeId>,
    /// Set for the hidden iterator of a `for` loop over the elements of a
    /// `Vec`.
    vec_loop: Option<VecLoop>,
    /// The binding is a reference; then `origins` has the places that it can
    /// refer to, of all its assignments.
    is_reference: bool,
    /// Set for the hidden local that a read of a `Map` makes: the call.
    map_read: Option<ir::NodeId>,
    /// The type of that `Map`.
    map_type: String,
    /// What the value is when the local is not the only way to it.
    name_for: Option<NameFor>,
}

/// A `for` loop over a `Vec`.
#[derive(Debug, Clone, Copy)]
struct VecLoop {
    /// The loop owns the `Vec`.
    owns: bool,
    /// Where it became the owner, as an index into `Lowering::keeps`.
    kept: Option<usize>,
    /// The elements move out.
    hands_over: bool,
    /// There is no `Vec`, see [`LoopMode::Parts`].
    makes_parts: bool,
}

/// A reference that a closure captured.
#[derive(Debug, Clone)]
struct Captured {
    lent: Lent,
    /// The variable.
    name: String,
    closure: Span,
}

#[derive(Debug, Clone)]
enum Lent {
    /// The place behind the reference.
    Place { place: Place, is_mutable: bool },
    /// Stands for all references in the closure that the caller passes for the
    /// parameter with this index.
    InParam(usize),
    /// The same for a parameter of a closure.
    InClosureParam,
}

/// The places behind the references, as far as the function knows them.
fn places_behind(references: &[Captured]) -> impl Iterator<Item = &Place> {
    let known = references.iter();
    known.filter_map(|captured| match &captured.lent {
        Lent::Place { place, .. } => Some(place),
        Lent::InParam(_) | Lent::InClosureParam => None,
    })
}

/// Where the value of an expression is.
#[derive(Debug, Clone, Default)]
struct Value {
    /// Still in these places. The span is that of the expression.
    places: Vec<Place>,
    span: Option<Span>,
    ty: String,
    /// It belongs to the expression. A value with neither an owner nor a place
    /// needs none: plain data, or a constant.
    owned: bool,
    /// Closures inside the value that borrow what they captured.
    closures: BTreeSet<ir::NodeId>,
    captures: Vec<Place>,
    /// The references that closures in the value captured. The places behind
    /// them stay in use as long as the value.
    references: Vec<Captured>,
    /// The `if` and `match` expressions that the value came through. It is in
    /// one of `places`, but only the paths know in which one.
    branches: BTreeSet<ir::NodeId>,
    refilled: Option<Refilled>,
}

/// The value of a place that the statement around it fills with a new one.
#[derive(Debug, Clone, Copy)]
struct Refilled {
    /// The expression that names the place.
    node: ir::NodeId,
    /// A later operand of the same expression needs the place too.
    after_operands: bool,
}

impl Value {
    fn owned() -> Self {
        Value {
            owned: true,
            ..Value::default()
        }
    }
}

#[derive(Debug)]
enum Step {
    Read(Place, Span),
    /// A value is kept: an index into `Lowering::keeps`.
    Keep(usize),
    /// A new value replaces the one in the place.
    Write(Place),
    /// The value in the place changes.
    Change(Place, Span),
    /// A value of this type changes or goes away through one of several names for it: other
    /// locals than these can stand for it too, see `map_reads.rs`.
    Elsewhere(String, BTreeSet<RootId>),
    /// Values with a single owner move out of these places, with the data in
    /// them.
    Move(Vec<Place>),
    /// A `for` loop starts with the `Vec` that this local stands for.
    Source(RootId),
    /// The place gets its first value; there is nothing in it before.
    Begin(Place),
    Choice(Vec<Vec<Step>>),
    Loop(usize, Vec<Step>),
    Break(usize),
    Continue(usize),
    Return,
    /// The program ends here.
    Stop,
}

struct Keep {
    places: Vec<Place>,
    span: Span,
    ty: String,
    keeper: Keeper,
    /// Set when the value can never be handed over.
    refused: Option<ShareReason>,
    /// See [`Value::branches`].
    branches: BTreeSet<ir::NodeId>,
    /// Set until the end of the statement is known.
    refilled: Option<Refilled>,
    /// The value moves out of its place, and the statement puts another one
    /// there.
    is_refilled: bool,
    /// See [`Operand::Grow`]. No reason for a second owner.
    grows: bool,
    /// A function value gets the value in a generic function. The code of an instance can
    /// lend the value, which its types decide, see [`DataAnalysis::lends`].
    can_be_lent: bool,
}

/// What the code around an expression does with its value.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Need {
    Borrow,
    Keep(Keeper),
}

enum Operand {
    Borrow,
    Keep(Keeper),
    /// A closure for `panic.catch`, which borrows it. The name is that of the
    /// function in between.
    Catch(Option<String>),
    /// The receiver of a `&mut self` method.
    Change,
    /// The left operand of `+` on texts. The result can use its storage, but does
    /// not need it: a text that something else keeps is only read.
    Grow,
}

struct Lowering<'l> {
    data: &'l DataAnalysis<'l>,
    symbol: ir::SymbolId,
    info: &'l FnInfo<'l>,
    generics: BTreeSet<String>,
    owners: Owners,
    locals: Vec<Local>,
    scopes: Vec<BTreeMap<String, RootId>>,
    /// The first local of each scope.
    scope_starts: Vec<RootId>,
    /// The open loops: label and number.
    loops: Vec<(Option<String>, usize)>,
    loop_count: usize,
    /// What `break` gives the open loops: the places of references, and the
    /// references in closures.
    loop_results: BTreeMap<usize, Value>,
    closure_depth: usize,
    keeps: Vec<Keep>,
    /// The references in closures that something outside the function keeps.
    kept_references: Vec<(Captured, Keeper)>,
    /// See [`Analyzed::caught_references`].
    caught_references: Vec<(Captured, Option<String>)>,
    caught_params: BTreeSet<usize>,
    /// The places that steps changed, in the order in which they were added.
    changes: Vec<Place>,
    /// The references that got another place, in the same order.
    new_targets: Vec<RootId>,
    /// The hidden locals with the indexes of an assigned place.
    place_indexes: BTreeMap<String, Index>,
    /// The place that the current assignment fills.
    refilling: Option<Refill>,
    takes: BTreeSet<(ir::SymbolId, usize)>,
    /// The function, and the closures in it.
    bodies: Vec<Vec<Step>>,
    /// What runs after the result of the function is there.
    exit: Vec<Step>,
    borrows: Borrows,
}

/// The local for `LocalKind::Outside`.
const OUTSIDE: RootId = 0;

impl<'l> Lowering<'l> {
    fn new(
        data: &'l DataAnalysis<'l>,
        symbol: ir::SymbolId,
        info: &'l FnInfo<'l>,
        owners: Owners,
    ) -> Self {
        let mut lowering = Lowering {
            data,
            symbol,
            info,
            generics: generics_of(info.func),
            owners,
            locals: Vec::new(),
            scopes: vec![BTreeMap::new()],
            scope_starts: vec![0],
            loops: Vec::new(),
            loop_count: 0,
            loop_results: BTreeMap::new(),
            closure_depth: 0,
            keeps: Vec::new(),
            kept_references: Vec::new(),
            caught_references: Vec::new(),
            caught_params: BTreeSet::new(),
            changes: Vec::new(),
            new_targets: Vec::new(),
            place_indexes: BTreeMap::new(),
            refilling: None,
            takes: BTreeSet::new(),
            bodies: Vec::new(),
            exit: Vec::new(),
            borrows: Borrows::default(),
        };
        lowering.new_local("", "", LocalKind::Outside);
        lowering
    }

    fn run(&mut self) {
        let func = self.info.func;
        for (index, param) in func.params.iter().enumerate() {
            let kind = if param.mutable_receiver {
                LocalKind::MutableSelf
            } else {
                LocalKind::Param(index)
            };
            let ty = self.data.analysis.type_of_id(param.ty);
            let local = self.new_local(&param.name, &ty, kind);
            if short_name(&self.data.analysis.expand(&ty)) == "Fn" {
                self.locals[local].references.push(Captured {
                    lent: Lent::InParam(index),
                    name: param.name.clone(),
                    closure: param.span,
                });
            }
            self.name_local(&param.name, local);
        }
        let mut steps = Vec::new();
        if let Some(requires) = &func.requires {
            self.eval(requires, &Need::Borrow, &mut steps);
        }
        if let Some(ensures) = self.checked_ensures() {
            for old in old_values(ensures) {
                let ty = self.expr_type(old.value);
                let key = (LET_KEY, old.symbol.0, old.name.to_string());
                self.eval_let(key, false, Some(ty), old.value, &mut steps);
            }
            let mut exit = Vec::new();
            self.eval(ensures, &Need::Borrow, &mut exit);
            self.exit = exit;
        }
        let ret = self.data.analysis.type_of_id(func.ret_type);
        self.eval_body(&func.body, &ret, &mut steps);
        self.bodies.push(steps);
    }

    /// The `ensures` clause, when the program checks it after the body.
    fn checked_ensures(&self) -> Option<&'l ir::Expr> {
        let ensures = self.info.func.ensures.as_ref()?;
        crate::contracts::ensures_checked_at_runtime(self.info.func, &self.data.analysis.types)
            .then_some(ensures)
    }

    /// Runs the body of a function or closure and hands its result out.
    fn eval_body(&mut self, body: &ir::Block, ret: &str, out: &mut Vec<Step>) {
        self.open_scope();
        self.eval_stmts(body, out);
        if let Some(tail) = &body.tail {
            if self.closure_depth == 0 && self.data.result_view(self.symbol, 0).is_some() {
                // The caller decides what happens to the value.
                self.eval(tail, &Need::Borrow, out);
            } else {
                self.keep_expr(tail, ret, Keeper::Result, out);
            }
        }
        self.close_scope();
        out.push(Step::Return);
    }

    /// For each kept value, whether a loop makes it again on a later turn. A value that
    /// leaves its loops, as in `return items[i]`, is kept once for each call.
    fn repeated(&self) -> Vec<bool> {
        let mut repeated = vec![false; self.keeps.len()];
        for steps in self.bodies.iter().chain([&self.exit]) {
            find_repeated(steps, BTreeSet::new(), &mut BTreeMap::new(), &mut repeated);
        }
        repeated
    }

    fn finish(self, shares: Vec<Option<Share>>) -> Analyzed {
        let mut takes = self.takes.clone();
        let taken = |keep: &&Keep| keep.refused.is_none() && !keep.is_refilled && !keep.grows;
        for keep in self.keeps.iter().filter(taken) {
            for place in &keep.places {
                for base in self.bases(place) {
                    if let LocalKind::Param(index) = self.locals[base.root].kind {
                        if self.param_is_data(index) {
                            takes.insert((self.symbol, index));
                        }
                    }
                }
            }
        }
        let kept = self
            .keeps
            .iter()
            .zip(shares)
            .zip(self.repeated())
            .filter(|((keep, _), _)| !keep.grows)
            .map(|((keep, share), in_loop)| KeptValue {
                file: self.info.file.clone(),
                module: self.info.module.clone(),
                function: self.info.func.name.clone(),
                span: keep.span,
                value: self.describe(&keep.places[0]),
                ty: keep.ty.clone(),
                keeper: keep.keeper.clone(),
                in_loop,
                share: share.or_else(|| {
                    let stays = self
                        .data
                        .analysis
                        .can_hide_handle(&keep.ty, &mut Vec::new());
                    stays.then_some(Share {
                        reason: ShareReason::ScopeEnd,
                        later_use: None,
                    })
                }),
            })
            .collect();
        Analyzed {
            takes,
            kept,
            kept_references: self.kept_references,
            caught_references: self.caught_references,
            caught_params: self.caught_params,
            borrows: self.borrows,
        }
    }

    fn param_is_data(&self, index: usize) -> bool {
        let func = self.info.func;
        self.data.param_is_data(func, &func.params[index])
    }

    // ---- types ----

    fn category(&self, ty: &str) -> ValueCategory {
        self.data.category(ty, &self.generics)
    }

    /// See [`DataAnalysis::lends`].
    fn lends(&self, ty: &str, result: &str) -> bool {
        self.is_untracked(result) && self.data.lends(self.symbol, ty, &self.generics)
    }

    fn is_text(&self, expr: &ir::Expr) -> bool {
        self.data.analysis.expand(&self.expr_type(expr)) == "String"
    }

    /// Empty for an expression that nothing gives a type.
    fn expr_type(&self, expr: &ir::Expr) -> String {
        let known = self.data.analysis.checked.expr_types.get(&expr.node);
        if known.is_none_or(|ty| ty.contains("<?>")) {
            if let Some(name) = self.data.plain_types.get(&expr.node) {
                return name.to_string();
            }
        }
        self.data.analysis.expr_type(expr, &|name| {
            let local = self.lookup(name)?;
            Some(self.locals[local].ty.clone())
        })
    }

    fn step_type(&self, ty: &str, step: &str) -> Option<String> {
        match step.split_once('.') {
            Some((variant, _)) => self.data.analysis.payload_type(ty, variant),
            None => self.data.analysis.field_type(ty, step),
        }
    }

    /// Whether storing a `from` as a `to` puts it in a box, which keeps it.
    fn boxes(&self, from: &str, to: &str) -> bool {
        let is_dyn = |ty: &str| self.data.analysis.expand(ty).starts_with("dyn ");
        is_dyn(to) && !is_dyn(from)
    }

    // ---- bindings and places ----

    fn open_scope(&mut self) {
        self.scopes.push(BTreeMap::new());
        self.scope_starts.push(self.locals.len());
    }

    fn close_scope(&mut self) {
        self.scopes.pop();
        self.scope_starts.pop();
    }

    fn new_local(&mut self, name: &str, ty: &str, kind: LocalKind) -> RootId {
        self.locals.push(Local {
            name: name.to_string(),
            ty: ty.to_string(),
            kind,
            origins: Vec::new(),
            closures: BTreeSet::new(),
            captures: Vec::new(),
            references: Vec::new(),
            key: None,
            branches: BTreeSet::new(),
            vec_loop: None,
            is_reference: self.is_reference(ty),
            map_read: None,
            map_type: String::new(),
            name_for: match kind {
                LocalKind::Owned => None,
                LocalKind::Outside => Some(NameFor::KeptValue),
                _ => Some(NameFor::Argument),
            },
        });
        self.locals.len() - 1
    }

    fn name_local(&mut self, name: &str, local: RootId) {
        let scope = self.scopes.last_mut().expect("open scope");
        scope.insert(name.to_string(), local);
    }

    fn lookup(&self, name: &str) -> Option<RootId> {
        let mut scopes = self.scopes.iter().rev();
        scopes.find_map(|scope| scope.get(name).copied())
    }

    /// The place that `expr` names. An element of a vector stands for the whole
    /// vector here: a change of one element can copy all of them.
    fn place_of(&self, expr: &ir::Expr) -> Option<Place> {
        let expr = ir::vector_around(expr).unwrap_or(expr);
        match &expr.kind {
            ir::ExprKind::Var(name) => self.lookup(name).map(Place::root),
            ir::ExprKind::FieldAccess { base, field } => {
                self.place_of(base).map(|base| base.child(field.clone()))
            }
            _ => None,
        }
    }

    /// The places that own the value which `place` names.
    fn bases(&self, place: &Place) -> Vec<Place> {
        let mut bases = Vec::new();
        self.follow(place, &mut BTreeSet::new(), &mut |place, local| {
            if local.origins.is_empty() {
                bases.push(place.clone());
            }
            &[]
        });
        bases
    }

    /// Calls `visit` with `place` and each place that it stands for, or that
    /// `visit` returns for one of them. Each place comes once: two branches
    /// often lead to the same one, and in a chain of names there would be twice
    /// as many ways with each name.
    fn follow<'p>(
        &'p self,
        place: &Place,
        seen: &mut BTreeSet<Place>,
        visit: &mut impl FnMut(&Place, &'p Local) -> &'p [Place],
    ) {
        if !seen.insert(place.clone()) {
            return;
        }
        let local = &self.locals[place.root];
        let others = visit(place, local);
        for origin in local.places_for(&place.path) {
            self.follow(&origin, seen, visit);
        }
        for other in others {
            self.follow(other, seen, visit);
        }
    }

    /// Every place that is read when `place` is: also those it stands for, and
    /// what a closure in it borrows. Each comes with the binding that leads
    /// there, when it is not `place` itself.
    fn read_with(&self, place: &Place) -> Vec<(Place, Option<RootId>)> {
        let mut read = Vec::new();
        self.follow(place, &mut BTreeSet::new(), &mut |found, local| {
            let through = (!read.is_empty()).then_some(place.root);
            read.push((found.clone(), through));
            &local.captures
        });
        read
    }

    /// Whether the value in `place` can never leave it, and why.
    fn refusal(&self, place: &Place) -> Option<ShareReason> {
        let read = self.read_with(place);
        if read.iter().any(|(place, _)| place.is_behind_reference()) {
            return Some(ShareReason::Caller);
        }
        let mut found = None;
        for base in self.bases(place) {
            let local = &self.locals[base.root];
            // An item of a loop stays in its `Vec`, unless the loop moves the
            // items out.
            let is_element = |step: &String| step == ELEMENT || step.starts_with(LOOP_ITEM);
            let reason = if base.path.iter().any(is_element) || local.kind == LocalKind::Outside {
                Some(ShareReason::Element)
            } else if local.kind == LocalKind::Captured {
                Some(ShareReason::Closure)
            } else if local.kind == LocalKind::Lent {
                Some(ShareReason::Caller)
            } else {
                self.refusal_on_path(&base)
            };
            found = found.or(reason);
        }
        found
    }

    fn refusal_on_path(&self, base: &Place) -> Option<ShareReason> {
        let local = &self.locals[base.root];
        if let LocalKind::Param(index) = local.kind {
            let mode = self.data.params[&self.symbol].get(index);
            let is_unique = self.category(&local.ty) == ValueCategory::Unique;
            if is_unique && mode != Some(&ParamMode::Take) {
                return Some(ShareReason::Caller);
            }
        }
        let mut ty = local.ty.clone();
        for step in &base.path {
            if matches!(short_name(&ty), "Ref" | "RefMut") {
                return Some(ShareReason::Caller);
            }
            if self.data.analysis.has_drop(&ty, &self.generics) && !self.info.drops {
                return Some(ShareReason::Drop);
            }
            ty = self.step_type(&ty, step)?;
        }
        None
    }

    /// The name of a value in a report.
    fn describe(&self, place: &Place) -> String {
        let local = &self.locals[place.root];
        let is_hidden = |name: &str| name.starts_with('$') || name.starts_with("aic_for_");
        if is_hidden(&local.name) {
            if let Some(origin) = local.places_for(&place.path).next() {
                return self.describe(&origin);
            }
        }
        if local.kind == LocalKind::Outside {
            return "a shared value".to_string();
        }
        let end = place
            .path
            .iter()
            .position(|step| step.starts_with('['))
            .unwrap_or(place.path.len());
        let steps = place.path[..end].iter().filter(|step| !step.contains('.'));
        let mut name = match local.name.as_str() {
            "" => render_place(
                "a temporary value",
                steps.filter(|step| !is_dereference(step)),
            ),
            name => render_place(name, steps),
        };
        if local.name.is_empty() || end == place.path.len() {
            name = quoted(&name, local.name.is_empty());
        } else {
            name = format!("an element of '{name}'");
        }
        name
    }

    // ---- steps ----

    fn read(&self, place: &Place, span: Span, out: &mut Vec<Step>) {
        out.push(Step::Read(place.clone(), span));
    }

    /// The references that the closures in `value` captured.
    fn references_in(&self, value: &Value) -> Vec<Captured> {
        let mut found = value.references.clone();
        for place in value.places.iter().chain(&value.captures) {
            for (place, _) in self.read_with(place) {
                found.extend(self.locals[place.root].references.iter().cloned());
            }
        }
        found
    }

    /// `panic.catch` runs `value`, through the function `runner` if there is one.
    fn catch(&mut self, value: &Value, runner: Option<String>) {
        for captured in self.references_in(value) {
            match captured.lent {
                Lent::InParam(index) => {
                    self.caught_params.insert(index);
                }
                Lent::Place { is_mutable, .. } => {
                    if is_mutable {
                        self.caught_references.push((captured, runner.clone()));
                    }
                }
                Lent::InClosureParam => {}
            }
        }
    }

    /// Something keeps `value`.
    fn keep(&mut self, value: &Value, keeper: Keeper, out: &mut Vec<Step>) {
        // A variable, a branch and a closure do not keep it longer than the
        // function runs.
        let is_local = matches!(
            keeper,
            Keeper::Variable(_) | Keeper::Branch | Keeper::Operand | Keeper::Closure
        );
        if !is_local {
            let references = self.references_in(value).into_iter();
            // A parameter that is kept is one that the function takes.
            let known = references.filter(|it| matches!(it.lent, Lent::Place { .. }));
            let kept = known.map(|captured| (captured, keeper.clone()));
            self.kept_references.extend(kept);
        }
        self.owners.closures.extend(&value.closures);
        let (Some(span), false) = (value.span, value.places.is_empty()) else {
            return;
        };
        for place in &value.places {
            for (read, _) in self.read_with(place) {
                let closures = self.locals[read.root].closures.clone();
                self.owners.closures.extend(closures);
            }
        }
        match self.category(&value.ty) {
            ValueCategory::Plain => return,
            ValueCategory::Unique => {
                for place in &value.places {
                    self.change_elsewhere(place, out);
                }
                out.push(Step::Move(value.places.clone()));
                return;
            }
            ValueCategory::Data => {}
        }
        let mut branches = value.branches.clone();
        for place in &value.places {
            self.collect_branches(place, &mut branches);
        }
        let refused = value.places.iter().find_map(|place| self.refusal(place));
        out.push(Step::Keep(self.keeps.len()));
        self.keeps.push(Keep {
            places: value.places.clone(),
            span,
            ty: value.ty.clone(),
            keeper,
            refused,
            branches,
            refilled: value.refilled,
            is_refilled: false,
            grows: false,
            can_be_lent: false,
        });
    }

    /// The text `value` from the place that the statement fills can move into a
    /// longer one, see [`Operand::Grow`].
    fn grow(&mut self, value: &Value, span: Span, out: &mut Vec<Step>) {
        out.push(Step::Keep(self.keeps.len()));
        self.keeps.push(Keep {
            places: value.places.clone(),
            span: value.span.unwrap_or(span),
            ty: value.ty.clone(),
            keeper: Keeper::Operand,
            refused: None,
            branches: BTreeSet::new(),
            refilled: value.refilled,
            is_refilled: false,
            grows: true,
            can_be_lent: false,
        });
    }

    /// The `if` and `match` expressions between `place` and its owners.
    fn collect_branches(&self, place: &Place, branches: &mut BTreeSet<ir::NodeId>) {
        let local = &self.locals[place.root];
        branches.extend(&local.branches);
        for origin in &local.origins {
            self.collect_branches(origin, branches);
        }
    }

    fn write(&mut self, place: Place, out: &mut Vec<Step>) {
        self.changes.extend(self.changed_with(&place));
        self.change_elsewhere(&place, out);
        out.push(Step::Write(place));
    }

    fn change(&mut self, place: Place, span: Span, out: &mut Vec<Step>) {
        self.changes.extend(self.changed_with(&place));
        self.change_elsewhere(&place, out);
        out.push(Step::Change(place, span));
    }

    /// The places that a change of `place` concerns: a name for another part of
    /// the same box can have an address in it.
    fn changed_with(&self, place: &Place) -> Vec<Place> {
        let storage = place.copied_storage();
        self.bases(storage.as_ref().unwrap_or(place))
    }

    /// Evaluates an expression whose value something of type `to` keeps.
    /// Returns the references that closures in the value captured.
    fn keep_expr(
        &mut self,
        expr: &ir::Expr,
        to: &str,
        keeper: Keeper,
        out: &mut Vec<Step>,
    ) -> Vec<Captured> {
        let keeper = if self.boxes(&self.expr_type(expr), to) {
            Keeper::Dyn(to.to_string())
        } else {
            keeper
        };
        let value = self.eval(expr, &Need::Keep(keeper.clone()), out);
        self.keep(&value, keeper, out);
        self.references_in(&value)
    }

    /// Declares a binding for `value`. It borrows if the value is in a place,
    /// unless it has to own it (`owns`).
    fn bind_value(
        &mut self,
        key: BindingKey,
        ty: &str,
        value: Value,
        owns: bool,
        out: &mut Vec<Step>,
    ) -> RootId {
        let name = key.2.clone();
        let references = self.references_in(&value);
        if owns {
            self.keep(&value, Keeper::Variable(name.clone()), out);
        }
        let local = self.new_local(&name, ty, LocalKind::Owned);
        if !owns {
            // A number is copied, so its name does not stand for a part of the value.
            if !value.owned && !self.is_untracked(ty) {
                match key.0 {
                    LET_KEY => {
                        self.borrows.lets.insert(ir::SymbolId(key.1));
                    }
                    _ => {
                        self.borrows.patterns.insert(ir::NodeId(key.1));
                    }
                }
            }
            self.locals[local].origins = value.places;
            self.locals[local].branches = value.branches;
            self.locals[local].closures = value.closures;
            self.locals[local].captures = value.captures;
            self.locals[local].name_for = self.data.names.get(&key).copied();
            self.locals[local].key = Some(key);
        }
        self.locals[local].hold_references(references);
        out.push(Step::Begin(Place::root(local)));
        self.name_local(&name, local);
        local
    }

    /// Gives a value that belongs to an expression a place, so that its parts
    /// have names.
    fn settle(&mut self, value: Value, ty: &str, out: &mut Vec<Step>) -> Value {
        if !value.owned || !value.places.is_empty() {
            return value;
        }
        let local = self.new_local("", ty, LocalKind::Owned);
        self.locals[local].closures = value.closures;
        self.locals[local].captures = value.captures;
        self.locals[local].hold_references(value.references);
        // A call can give a name for a value that its argument keeps.
        self.locals[local].name_for = Some(NameFor::KeptValue);
        out.push(Step::Begin(Place::root(local)));
        Value {
            places: vec![Place::root(local)],
            ty: ty.to_string(),
            ..Value::default()
        }
    }

    /// The part of `value` behind `step`.
    fn part(&self, value: &Value, step: &str, ty: &str, span: Span) -> Value {
        if value.places.is_empty() || self.is_untracked(ty) {
            return Value::default();
        }
        Value {
            places: value.places.iter().map(|place| place.child(step)).collect(),
            span: Some(span),
            ty: ty.to_string(),
            branches: value.branches.clone(),
            ..Value::default()
        }
    }

    /// A value that needs no owner. A reference needs none either, but the
    /// place behind it matters.
    fn is_untracked(&self, ty: &str) -> bool {
        self.category(ty) == ValueCategory::Plain && !self.is_reference(ty)
    }

    fn is_reference(&self, ty: &str) -> bool {
        self.data.analysis.is_reference(ty)
    }

    fn is_mutable_reference(&self, ty: &str) -> bool {
        short_name(&self.data.analysis.expand(ty)) == "RefMut"
    }

    fn owned_unless_plain(&self, ty: &str) -> Value {
        if self.category(ty) == ValueCategory::Plain {
            Value::default()
        } else {
            Value::owned()
        }
    }

    // ---- statements ----

    fn eval_stmts(&mut self, block: &ir::Block, out: &mut Vec<Step>) {
        for stmt in &block.stmts {
            self.eval_stmt(stmt, out);
        }
    }

    fn eval_stmt(&mut self, stmt: &ir::Stmt, out: &mut Vec<Step>) {
        match stmt {
            ir::Stmt::Let {
                symbol,
                name,
                mutable,
                ty,
                expr,
                ..
            } => {
                let declared = ty.map(|id| self.data.analysis.type_of_id(id));
                let key = (LET_KEY, symbol.0, name.clone());
                self.eval_let(key, *mutable, declared, expr, out);
            }
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                span,
            } => self.eval_assign(target, path, op.is_some(), expr, *span, out),
            ir::Stmt::Expr { expr, .. } | ir::Stmt::Assert { expr, .. } => {
                self.eval(expr, &Need::Borrow, out);
            }
            ir::Stmt::Return { expr, .. } => self.eval_return(expr.as_ref(), out),
        }
    }

    fn eval_let(
        &mut self,
        key: BindingKey,
        mutable: bool,
        declared: Option<String>,
        expr: &ir::Expr,
        out: &mut Vec<Step>,
    ) {
        if key.2 == DISCARD_BINDING {
            self.eval(expr, &Need::Borrow, out);
            return;
        }
        let expr_ty = self.expr_type(expr);
        let ty = match declared {
            Some(declared) if !declared.contains("<?>") => declared,
            _ => expr_ty.clone(),
        };
        if key.2.starts_with(PLACE_INDEX_BINDING_PREFIX) {
            if let Some(index) = self.index_of(expr) {
                self.place_indexes.insert(key.2.clone(), index);
            }
        }
        if let Some(items) = self.for_source(expr) {
            self.bind_iterator(key, &ty, items, out);
            return;
        }
        if self.is_reference(&ty) {
            let value = self.eval(expr, &Need::Borrow, out);
            let local = self.new_local(&key.2, &ty, LocalKind::Owned);
            self.locals[local].origins = value.places;
            out.push(Step::Begin(Place::root(local)));
            self.name_local(&key.2, local);
            return;
        }
        // The hidden iterator of a `for` loop is mutable too, and owns its value.
        if mutable
            || self.owners.bindings.contains(&key)
            || self.boxes(&expr_ty, &ty)
            || self.category(&ty) == ValueCategory::Unique
            || self.is_part_of_destructured(expr)
        {
            let name_for = self.data.names.get(&key).copied();
            let name = key.2;
            let keeper = match &expr.kind {
                ir::ExprKind::Call { callee, .. } if callee_name(callee) == FOR_ITERATOR => {
                    Keeper::ForLoop
                }
                _ => Keeper::Variable(name.clone()),
            };
            let references = self.keep_expr(expr, &ty, keeper, out);
            let local = self.new_local(&name, &ty, LocalKind::Owned);
            self.locals[local].name_for = name_for;
            self.locals[local].hold_references(references);
            out.push(Step::Begin(Place::root(local)));
            self.name_local(&name, local);
            return;
        }
        let first_temporary = self.locals.len();
        let value = self.eval(expr, &Need::Borrow, out);
        // A temporary value ends with the statement.
        let mut bases = value.places.iter().flat_map(|place| self.bases(place));
        let owns = bases.any(|base| base.root >= first_temporary);
        self.bind_value(key, &ty, value, owns, out);
    }

    /// Whether `expr` is a part of the hidden owner of the value of
    /// `let (a, b) = value;`, which ends once its parts have names.
    fn is_part_of_destructured(&self, expr: &ir::Expr) -> bool {
        self.place_of(expr).is_some_and(|place| {
            let local = &self.locals[place.root];
            crate::parser::is_destructured_temporary(&local.name) && local.origins.is_empty()
        })
    }

    /// The value that a `for` loop steps through, when it is a `Vec`: the loop
    /// reads its elements in place, or takes them out. Other iterators, and
    /// those over values with a single owner, are ordinary calls.
    fn for_source<'e>(&self, expr: &'e ir::Expr) -> Option<&'e ir::Expr> {
        let ir::ExprKind::Call { callee, args, .. } = &expr.kind else {
            return None;
        };
        let source = args.first()?;
        if callee_name(callee) != FOR_ITERATOR {
            return None;
        }
        let ty = self.data.analysis.expand(&self.expr_type(source));
        (short_name(&ty) == "Vec" && self.category(&ty) != ValueCategory::Unique).then_some(source)
    }

    /// The text, and for `string.split` also its delimiter.
    fn text_operands<'e>(&self, source: &'e ir::Expr) -> Option<&'e [ir::Expr]> {
        let ir::ExprKind::Call { args, symbol, .. } = &source.kind else {
            return None;
        };
        self.data
            .is_text_source((*symbol)?, args.len(), 0)
            .then_some(args)
    }

    fn bind_iterator(&mut self, key: BindingKey, ty: &str, source: &ir::Expr, out: &mut Vec<Step>) {
        let source_ty = self.expr_type(source);
        // Only the loop sees the parts, so it makes them one by one.
        let text = self.text_operands(source);
        let mut value = match text {
            Some(operands) => {
                let operands = operands
                    .iter()
                    .map(|it| (it, Operand::Keep(Keeper::ForLoop)));
                self.eval_operands(operands.collect(), source.span, out);
                Value::owned()
            }
            None => self.eval(source, &Need::Borrow, out),
        };
        let hands_over = self.owners.loops.contains(&key);
        let mut kept = None;
        if hands_over || self.owners.bindings.contains(&key) {
            kept = Some(self.keeps.len());
            self.keep(&value, Keeper::ForLoop, out);
            kept = kept.filter(|kept| *kept < self.keeps.len());
            value = Value::owned();
        }
        let vec_loop = VecLoop {
            owns: value.owned,
            kept,
            hands_over: hands_over || text.is_some(),
            makes_parts: text.is_some(),
        };
        let value = self.settle(value, &source_ty, out);
        let name = key.2.clone();
        let local = self.new_local(&name, ty, LocalKind::Owned);
        self.locals[local].origins = value.places;
        self.locals[local].branches = value.branches;
        self.locals[local].key = Some(key);
        self.locals[local].vec_loop = Some(vec_loop);
        out.push(Step::Source(local));
        self.name_local(&name, local);
    }

    /// `aic_for_next_iter(iter)` for a `Vec`: the next element, in place unless
    /// the loop moves its elements out.
    fn next_element(&mut self, expr: &ir::Expr, args: &[ir::Expr], out: &mut Vec<Step>) -> Value {
        let iterator = args.first().and_then(|arg| self.place_of(arg));
        let Some(iterator) = iterator else {
            return Value::owned();
        };
        self.read(&iterator.child(NEXT), expr.span, out);
        if self.locals[iterator.root]
            .vec_loop
            .is_some_and(|vec_loop| vec_loop.hands_over)
        {
            return Value::owned();
        }
        // Each turn has an element of its own.
        let element = iterator.child(format!("{LOOP_ITEM}{}]", iterator.root));
        out.push(Step::Begin(element.clone()));
        Value {
            places: vec![element],
            span: Some(expr.span),
            ty: self.expr_type(expr),
            ..Value::default()
        }
    }

    fn eval_assign(
        &mut self,
        target: &str,
        path: &[ir::PlaceProjection],
        compound: bool,
        expr: &ir::Expr,
        span: Span,
        out: &mut Vec<Step>,
    ) {
        let Some(root) = self.lookup(target) else {
            self.eval(expr, &Need::Borrow, out);
            return;
        };
        if self.locals[root].vec_loop.is_some() {
            // The iterator moves on; `next_element` reads it.
            return;
        }
        if path.is_empty() && self.locals[root].is_reference {
            let value = self.eval(expr, &Need::Borrow, out);
            self.locals[root].origins.extend(value.places);
            self.new_targets.push(root);
            return;
        }
        let mut place = Place::root(root);
        let mut into_element = false;
        for projection in path {
            match projection {
                ir::PlaceProjection::Field { name, .. } => place = place.child(name.clone()),
                ir::PlaceProjection::Index { .. } => {
                    into_element = true;
                    break;
                }
            }
        }
        if compound {
            self.eval(expr, &Need::Borrow, out);
            self.change(place, span, out);
            return;
        }
        let keeper = if into_element {
            Keeper::Element(self.plain_name(&place))
        } else if path.is_empty() {
            Keeper::Variable(target.to_string())
        } else {
            Keeper::Field(self.plain_name(&place))
        };
        let to = match into_element {
            // The type of an element is that of the value, unless it is boxed.
            true => self.element_type(&place, path),
            false => self.place_type(&place),
        };
        let to = to.unwrap_or_else(|| self.expr_type(expr));
        let refill = self.refill_of(root, path);
        let outer = std::mem::replace(&mut self.refilling, refill);
        let before = self.before_assigned();
        let mut steps = Vec::new();
        let references = self.keep_expr(expr, &to, keeper, &mut steps);
        if let Some(refill) = std::mem::replace(&mut self.refilling, outer) {
            self.find_refilled(&refill, &steps, before);
        }
        out.append(&mut steps);
        self.locals[root].hold_references(references);
        if into_element {
            self.change(place, span, out);
            return;
        }
        let checked = self.with_invariant(&place);
        if place.is_behind_reference() {
            // The reference can refer to several places, and only one changes.
            self.change(place, span, out);
        } else {
            self.write(place, out);
        }
        if let Some(whole) = checked {
            // The invariant is checked again, and reads the whole struct.
            self.read(&whole, span, out);
        }
    }

    fn plain_name(&self, place: &Place) -> String {
        render_place(&self.locals[place.root].name, &place.path)
    }

    fn place_type(&self, place: &Place) -> Option<String> {
        let mut ty = self.locals[place.root].ty.clone();
        for step in &place.path {
            ty = self.step_type(&ty, step)?;
        }
        Some(ty)
    }

    /// The type of the place that the whole `path` leads to, from the `Vec` in
    /// `place` on.
    fn element_type(&self, place: &Place, path: &[ir::PlaceProjection]) -> Option<String> {
        let mut ty = self.place_type(place)?;
        for projection in &path[place.path.len()..] {
            ty = match projection {
                ir::PlaceProjection::Field { name, .. } => self.step_type(&ty, name)?,
                ir::PlaceProjection::Index { .. } => {
                    type_args(&self.data.analysis.expand(&ty)).first()?.clone()
                }
            };
        }
        Some(ty)
    }

    /// The outermost struct with an invariant around the field `place`.
    fn with_invariant(&self, place: &Place) -> Option<Place> {
        (0..place.path.len()).find_map(|depth| {
            let whole = Place {
                root: place.root,
                path: place.path[..depth].to_vec(),
            };
            let ty = self.data.analysis.expand(&self.place_type(&whole)?);
            let defs = self.data.analysis.structs.get(short_name(&ty))?;
            let has_invariant = defs.iter().any(|def| def.invariant_reads.is_some());
            has_invariant.then_some(whole)
        })
    }

    fn eval_return(&mut self, expr: Option<&ir::Expr>, out: &mut Vec<Step>) {
        if let Some(expr) = expr {
            let ret = match self.closure_depth {
                0 => self.data.analysis.type_of_id(self.info.func.ret_type),
                _ => self.expr_type(expr),
            };
            self.keep_expr(expr, &ret, Keeper::Result, out);
        }
        out.push(Step::Return);
    }

    // ---- expressions ----

    /// Adds the steps of an expression and tells where its value is. With
    /// `Need::Keep`, the branches of an expression keep their values
    /// themselves; the places that are left are for the caller to keep.
    fn eval(&mut self, expr: &ir::Expr, need: &Need, out: &mut Vec<Step>) -> Value {
        // Only the code for the place itself can take the value from there.
        let is_refilled = self.is_refilled(expr);
        let need = if is_refilled { &Need::Borrow } else { need };
        let mut value = self.eval_expr(expr, need, out);
        value.refilled = is_refilled.then_some(Refilled {
            node: expr.node,
            after_operands: false,
        });
        value
    }

    fn eval_expr(&mut self, expr: &ir::Expr, need: &Need, out: &mut Vec<Step>) -> Value {
        if ir::element_access(expr).is_some() {
            return self.eval_place(expr, out);
        }
        match &expr.kind {
            ir::ExprKind::Int(..)
            | ir::ExprKind::Float(..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit => Value::default(),
            ir::ExprKind::Var(_) => self.eval_place(expr, out),
            ir::ExprKind::FieldAccess { base, field } => {
                if self.place_of(expr).is_some() {
                    return self.eval_place(expr, out);
                }
                let value = self.eval(base, &Need::Borrow, out);
                let value = self.settle(value, &self.expr_type(base), out);
                self.part(&value, field, &self.expr_type(expr), expr.span)
            }
            ir::ExprKind::TemplateLiteral { template, args } => {
                let mut operands: Vec<_> = args.iter().map(|arg| (arg, Operand::Borrow)).collect();
                if let Some((first, operand)) = operands.first_mut() {
                    if template.starts_with("{0}") && self.is_text(first) {
                        *operand = Operand::Grow;
                    }
                }
                self.eval_operands(operands, expr.span, out);
                Value::owned()
            }
            ir::ExprKind::Call {
                callee,
                args,
                symbol,
                ..
            } => self.eval_call(expr, callee, args, *symbol, need, out),
            ir::ExprKind::Closure {
                params,
                ret_type,
                body,
            } => self.eval_closure(expr, params, *ret_type, body, out),
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.eval(cond, &Need::Borrow, out);
                let mut branches = Vec::new();
                for block in [then_block, else_block] {
                    let mut steps = Vec::new();
                    let value = self.eval_block(block, need, &mut steps);
                    branches.push((steps, value));
                }
                self.join_branches(expr.node, branches, out)
            }
            ir::ExprKind::While { cond, body, label } => {
                self.eval_loop(label.as_deref(), Some(cond), body, out);
                Value::default()
            }
            ir::ExprKind::Loop { body, label } => {
                let number = self.eval_loop(label.as_deref(), None, body, out);
                let ty = self.expr_type(expr);
                let result = self.loop_results.remove(&number).unwrap_or_default();
                if self.is_reference(&ty) {
                    return Value {
                        places: result.places,
                        span: Some(expr.span),
                        ty,
                        ..Value::default()
                    };
                }
                Value {
                    references: result.references,
                    ..self.owned_unless_plain(&ty)
                }
            }
            ir::ExprKind::Break { expr: value, label } => {
                let number = self.loop_number(label.as_deref());
                if let Some(value) = value {
                    let ty = self.expr_type(value);
                    let mut result = Value::default();
                    if self.is_reference(&ty) {
                        result = self.eval(value, &Need::Borrow, out);
                    } else {
                        result.references = self.keep_expr(value, &ty, Keeper::Branch, out);
                    }
                    let known = self.loop_results.entry(number.unwrap_or_default());
                    let known = known.or_default();
                    known.places.append(&mut result.places);
                    known.references.append(&mut result.references);
                }
                out.push(number.map_or(Step::Stop, Step::Break));
                Value::default()
            }
            ir::ExprKind::Continue { label } => {
                let number = self.loop_number(label.as_deref());
                out.push(number.map_or(Step::Stop, Step::Continue));
                Value::default()
            }
            ir::ExprKind::Return { expr: value } => {
                self.eval_return(value.as_deref(), out);
                Value::default()
            }
            ir::ExprKind::Match {
                expr: scrutinee,
                arms,
            } => self.eval_match(expr.node, scrutinee, arms, need, out),
            ir::ExprKind::Binary { op, lhs, rhs } => {
                if matches!(op, crate::ast::BinOp::And | crate::ast::BinOp::Or) {
                    self.eval(lhs, &Need::Borrow, out);
                    // A call in the right operand can be a tail call.
                    let need = match need {
                        Need::Keep(Keeper::Result) => need,
                        _ => &Need::Borrow,
                    };
                    let mut steps = Vec::new();
                    self.eval(rhs, need, &mut steps);
                    out.push(Step::Choice(vec![steps, Vec::new()]));
                } else {
                    let left = match op {
                        BinOp::Add if self.is_text(lhs) => Operand::Grow,
                        _ => Operand::Borrow,
                    };
                    let operands = vec![(&**lhs, left), (&**rhs, Operand::Borrow)];
                    self.eval_operands(operands, expr.span, out);
                }
                self.owned_unless_plain(&self.expr_type(expr))
            }
            ir::ExprKind::Unary { expr: inner, .. } => {
                self.eval(inner, &Need::Borrow, out);
                self.owned_unless_plain(&self.expr_type(expr))
            }
            ir::ExprKind::Borrow {
                expr: inner,
                mutable,
            } => {
                // The reference stands for the place.
                self.eval(inner, &Need::Borrow, out);
                let place = self.place_of(inner);
                if let Some(place) = place.as_ref().filter(|_| *mutable) {
                    let is_element = ir::vector_around(inner).is_some();
                    if is_element || place.copied_storage().is_some() {
                        // The box or the vector gets a content of its own here,
                        // not when the program writes through the reference.
                        self.change(place.clone(), expr.span, out);
                    }
                }
                Value {
                    places: place.into_iter().collect(),
                    span: Some(expr.span),
                    ty: self.expr_type(expr),
                    ..Value::default()
                }
            }
            ir::ExprKind::Await { expr: inner } => {
                self.eval(inner, &Need::Borrow, out);
                self.owned_unless_plain(&self.expr_type(expr))
            }
            ir::ExprKind::Try { expr: inner } => self.eval_try(expr, inner, out),
            ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
                match old_value(expr) {
                    // The start of the function gave it a name.
                    Some(old) => self.eval(old.named, need, out),
                    None => self.eval_block(block, need, out),
                }
            }
            ir::ExprKind::StructInit { name, fields } => {
                let ty = self.expr_type(expr);
                let operands = fields
                    .iter()
                    .map(|(field, value, _)| {
                        let to = self.data.analysis.field_type(&ty, field);
                        let name = format!("{}.{field}", last_segment(name));
                        self.kept_operand(value, to.as_deref(), Keeper::Field(name))
                    })
                    .collect();
                self.eval_operands(operands, expr.span, out);
                self.owned_unless_plain(&ty)
            }
        }
    }

    fn eval_place(&mut self, expr: &ir::Expr, out: &mut Vec<Step>) -> Value {
        // Without a binding, the name is a function or a constant.
        let Some(place) = self.place_of(expr) else {
            return Value::default();
        };
        for index in ir::place_indexes(expr) {
            self.eval(index, &Need::Borrow, out);
        }
        self.read(&place, expr.span, out);
        let ty = self.expr_type(expr);
        if self.is_untracked(&ty) {
            return Value::default();
        }
        let place = match self.is_reference(&ty) {
            true => place.child(REFERENCE_FIELD),
            false => place,
        };
        Value {
            places: vec![place],
            span: Some(expr.span),
            ty,
            ..Value::default()
        }
    }

    fn eval_block(&mut self, block: &ir::Block, need: &Need, out: &mut Vec<Step>) -> Value {
        self.open_scope();
        self.eval_stmts(block, out);
        let mut value = Value::default();
        if let Some(tail) = &block.tail {
            value = self.eval(tail, need, out);
            value = self.leave(value, need, out);
        }
        self.close_scope();
        value
    }

    /// The value of a block or a branch leaves the current scope.
    fn leave(&mut self, mut value: Value, need: &Need, out: &mut Vec<Step>) -> Value {
        if let Need::Keep(keeper) = need {
            let is_owned = value.owned || !value.places.is_empty();
            self.keep(&value, keeper.clone(), out);
            return Value {
                owned: is_owned,
                references: self.references_in(&value),
                ..Value::default()
            };
        }
        let start = *self.scope_starts.last().expect("open scope");
        let mut outer = Vec::new();
        let mut open = std::mem::take(&mut value.places);
        let mut ends_here = false;
        while let Some(place) = open.pop() {
            let local = &self.locals[place.root];
            if place.root < start {
                outer.push(place);
            } else if local.origins.is_empty() {
                ends_here = true;
                outer.push(place);
            } else {
                value.branches.extend(&local.branches);
                open.extend(local.places_for(&place.path));
            }
        }
        value.places = outer;
        if ends_here || !self.closures_end_here(&value, start).is_empty() {
            self.keep(&value, Keeper::Branch, out);
            return Value {
                references: self.references_in(&value),
                ..Value::owned()
            };
        }
        value
    }

    /// The closures in `value` that borrow a variable of the scope that begins
    /// with the local `start`.
    fn closures_end_here(&self, value: &Value, start: RootId) -> BTreeSet<ir::NodeId> {
        let ends = |place: &Place| place.root >= start;
        if value.captures.iter().any(ends) {
            value.closures.clone()
        } else {
            BTreeSet::new()
        }
    }

    /// The value of an expression with several paths. If it is a new value on
    /// one path, it has to be one on all of them.
    fn join_branches(
        &mut self,
        node: ir::NodeId,
        mut branches: Vec<(Vec<Step>, Value)>,
        out: &mut Vec<Step>,
    ) -> Value {
        let is_unique = |value: &Value| {
            !value.places.is_empty() && self.category(&value.ty) == ValueCategory::Unique
        };
        let is_owned = self.owners.branches.contains(&node)
            || branches
                .iter()
                .any(|(_, value)| value.owned || is_unique(value));
        let mut joined = Value {
            owned: is_owned,
            ..Value::default()
        };
        for (steps, value) in &mut branches {
            joined.closures.extend(&value.closures);
            joined.captures.append(&mut value.captures);
            joined.references.append(&mut value.references);
            if joined.owned {
                self.keep(value, Keeper::Branch, steps);
            } else if !value.places.is_empty() {
                joined.places.append(&mut value.places);
                joined.span = joined.span.or(value.span);
                joined.ty = std::mem::take(&mut value.ty);
                joined.branches.append(&mut value.branches);
                joined.branches.insert(node);
            }
        }
        if !joined.places.is_empty() && !self.is_reference(&joined.ty) {
            self.borrows.branches.insert(node);
        }
        out.push(Step::Choice(
            branches.into_iter().map(|(steps, _)| steps).collect(),
        ));
        joined
    }

    fn loop_number(&self, label: Option<&str>) -> Option<usize> {
        let mut loops = self.loops.iter().rev();
        let found = loops.find(|(name, _)| label.is_none() || name.as_deref() == label);
        found.map(|(_, number)| *number)
    }

    fn eval_loop(
        &mut self,
        label: Option<&str>,
        cond: Option<&ir::Expr>,
        body: &ir::Block,
        out: &mut Vec<Step>,
    ) -> usize {
        self.loop_count += 1;
        let number = self.loop_count;
        self.loops.push((label.map(str::to_string), number));
        let mut steps = Vec::new();
        if let Some(cond) = cond {
            self.eval(cond, &Need::Borrow, &mut steps);
            steps.push(Step::Choice(vec![Vec::new(), vec![Step::Break(number)]]));
        }
        self.eval_block(body, &Need::Borrow, &mut steps);
        self.loops.pop();
        out.push(Step::Loop(number, steps));
        number
    }

    fn eval_match(
        &mut self,
        node: ir::NodeId,
        scrutinee: &ir::Expr,
        arms: &[ir::MatchArm],
        need: &Need,
        out: &mut Vec<Step>,
    ) -> Value {
        let ty = self.expr_type(scrutinee);
        let mut value = self.eval(scrutinee, &Need::Borrow, out);
        if self.owners.matches.contains(&node) {
            self.keep(&value, Keeper::Operand, out);
            value = Value::owned();
        }
        let value = self.settle(value, &ty, out);
        let bases = value.places.iter().flat_map(|place| self.bases(place));
        let bases: Vec<_> = bases.collect();
        let mut branches = Vec::new();
        for arm in arms {
            self.open_scope();
            let mut steps = Vec::new();
            self.bind_pattern(&arm.pattern, &value, &ty, scrutinee.span, &mut steps);
            if let Some(guard) = &arm.guard {
                // The guard runs before the bodies of the later arms too.
                let mut guard_steps = Vec::new();
                let since = self.changes.len();
                self.eval(guard, &Need::Borrow, &mut guard_steps);
                let is_changed_elsewhere = self.is_changed_in(&value, &guard_steps);
                out.push(Step::Choice(vec![guard_steps, Vec::new()]));
                let is_data = self.category(&ty) == ValueCategory::Data;
                if is_data && (is_changed_elsewhere || self.are_changed(&bases, since)) {
                    self.owners.matches.insert(node);
                }
            }
            let result = self.eval(&arm.body, need, &mut steps);
            let result = self.leave(result, need, &mut steps);
            self.close_scope();
            branches.push((steps, result));
        }
        if arms.iter().any(|arm| arm.guard.is_some()) {
            // The arms after a guard look at the value again.
            for place in &value.places {
                self.read(place, scrutinee.span, out);
            }
        }
        self.join_branches(node, branches, out)
    }

    fn bind_pattern(
        &mut self,
        pattern: &ir::Pattern,
        value: &Value,
        ty: &str,
        span: Span,
        out: &mut Vec<Step>,
    ) {
        match &pattern.kind {
            ir::PatternKind::Var(name) => self.bind_part(pattern.node, name, value, ty, span, out),
            ir::PatternKind::Binding {
                name,
                pattern: inner,
            } => {
                self.bind_part(pattern.node, name, value, ty, span, out);
                self.bind_pattern(inner, value, ty, span, out);
            }
            ir::PatternKind::Or { patterns } => {
                for alternative in patterns {
                    self.bind_pattern(alternative, value, ty, span, out);
                }
            }
            ir::PatternKind::Variant { name, args } if name == TUPLE_PATTERN => {
                self.bind_elements(args, value, ty, span, out);
            }
            ir::PatternKind::Variant { name, args } => {
                let payload = self.data.analysis.payload_type(ty, name);
                let payload = payload.unwrap_or_default();
                let step = format!("{}.0", last_segment(name));
                let part = self.part(value, &step, &payload, span);
                match args.as_slice() {
                    [arg] => self.bind_pattern(arg, &part, &payload, span, out),
                    args => self.bind_elements(args, &part, &payload, span, out),
                }
            }
            ir::PatternKind::Struct { fields, .. } => {
                for field in fields {
                    let field_ty = self.data.analysis.field_type(ty, &field.name);
                    let field_ty = field_ty.unwrap_or_default();
                    let part = self.part(value, &field.name, &field_ty, span);
                    self.bind_pattern(&field.pattern, &part, &field_ty, span, out);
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
    fn bind_elements(
        &mut self,
        elements: &[ir::Pattern],
        value: &Value,
        ty: &str,
        span: Span,
        out: &mut Vec<Step>,
    ) {
        for (index, element) in elements.iter().enumerate() {
            let step = index.to_string();
            let element_ty = self.data.analysis.field_type(ty, &step).unwrap_or_default();
            let part = self.part(value, &step, &element_ty, span);
            self.bind_pattern(element, &part, &element_ty, span, out);
        }
    }

    fn bind_part(
        &mut self,
        node: ir::NodeId,
        name: &str,
        value: &Value,
        ty: &str,
        span: Span,
        out: &mut Vec<Step>,
    ) {
        // The alternatives of an or-pattern bind the same name.
        let known = self.scopes.last().and_then(|scope| scope.get(name));
        if let Some(local) = known.copied() {
            let local = &mut self.locals[local];
            if !local.origins.is_empty() {
                local.origins.extend(value.places.iter().cloned());
            }
            return;
        }
        let value = Value {
            span: Some(span),
            ty: ty.to_string(),
            ..value.clone()
        };
        let key = (PATTERN_KEY, node.0, name.to_string());
        let owns = self.owners.bindings.contains(&key);
        self.bind_value(key, ty, value, owns, out);
    }

    fn eval_try(&mut self, expr: &ir::Expr, inner: &ir::Expr, out: &mut Vec<Step>) -> Value {
        let inner_ty = self.expr_type(inner);
        let value = self.eval(inner, &Need::Borrow, out);
        let value = self.settle(value, &inner_ty, out);
        // The other path returns the error.
        let expanded = self.data.analysis.expand(&inner_ty);
        let mut early = Vec::new();
        let is_option = short_name(&expanded) == "Option";
        if !is_option {
            let error = self.data.analysis.payload_type(&expanded, "Err");
            let error = self.part(&value, "Err.0", &error.unwrap_or_default(), inner.span);
            self.keep(&error, Keeper::Result, &mut early);
        }
        early.push(Step::Return);
        out.push(Step::Choice(vec![Vec::new(), early]));
        let step = if is_option { "Some.0" } else { "Ok.0" };
        self.part(&value, step, &self.expr_type(expr), expr.span)
    }

    fn eval_closure(
        &mut self,
        expr: &ir::Expr,
        params: &[ir::ClosureParam],
        ret_type: ir::TypeId,
        body: &ir::Block,
        out: &mut Vec<Step>,
    ) -> Value {
        let moves = self.data.moves.get(&expr.node);
        // A closure that a handle moves into has to release it.
        let owns = self.owners.closures.contains(&expr.node)
            || moves.is_some_and(|moves| !moves.is_empty());
        let mut value = Value::owned();
        let mut captured = Vec::new();
        for name in free_variables(params, body) {
            let Some(local) = self.lookup(&name) else {
                continue;
            };
            let ty = self.locals[local].ty.clone();
            let place = Place::root(local);
            self.read(&place, expr.span, out);
            if moves.is_some_and(|moves| moves.contains(&vec![name.clone()])) {
                self.change_elsewhere(&place, out);
                out.push(Step::Move(vec![place.clone()]));
            }
            let mut references = Vec::new();
            if self.is_reference(&ty) {
                let is_mutable = self.is_mutable_reference(&ty);
                if is_mutable {
                    // Every call of the closure can change it. A name that
                    // borrows from there is older than the closure.
                    self.change(place.child(REFERENCE_FIELD), expr.span, out);
                }
                value.references.push(Captured {
                    lent: Lent::Place {
                        place: place.child(REFERENCE_FIELD),
                        is_mutable,
                    },
                    name: name.clone(),
                    closure: expr.span,
                });
            } else if !self.is_untracked(&ty) {
                let capture = Value {
                    places: vec![place.clone()],
                    span: Some(expr.span),
                    ty: ty.clone(),
                    ..Value::default()
                };
                references = self.references_in(&capture);
                value.references.extend(references.iter().cloned());
                if owns {
                    self.keep(&capture, Keeper::Closure, out);
                } else {
                    value.captures.push(place);
                }
            }
            captured.push((name, ty, references));
        }
        if !owns {
            value.closures.insert(expr.node);
            self.borrows.closures.insert(expr.node);
        }
        let loops = std::mem::take(&mut self.loops);
        self.closure_depth += 1;
        self.open_scope();
        for (name, ty, references) in captured {
            let local = self.new_local(&name, &ty, LocalKind::Captured);
            // The places behind them are in use as long as this closure is.
            self.locals[local].references = references;
            self.name_local(&name, local);
        }
        let result = self.data.analysis.type_of_id(ret_type);
        for param in params {
            let ty = param.ty.map(|id| self.data.analysis.type_of_id(id));
            let ty = ty.unwrap_or_else(|| "<?>".to_string());
            let kind = match self.lends(&ty, &result) {
                true => LocalKind::Lent,
                false => LocalKind::Owned,
            };
            let local = self.new_local(&param.name, &ty, kind);
            self.locals[local].name_for = Some(NameFor::Argument);
            if short_name(&self.data.analysis.expand(&ty)) == "Fn" {
                self.locals[local].references.push(Captured {
                    lent: Lent::InClosureParam,
                    name: param.name.clone(),
                    closure: expr.span,
                });
            }
            self.name_local(&param.name, local);
        }
        let ret = body.tail.as_ref().map(|tail| self.expr_type(tail));
        let mut steps = Vec::new();
        self.eval_body(body, &ret.unwrap_or_default(), &mut steps);
        self.close_scope();
        self.closure_depth -= 1;
        self.loops = loops;
        self.bodies.push(steps);
        value
    }

    // ---- calls ----

    /// An operand that a part of type `to` keeps.
    fn kept_operand<'e>(
        &self,
        expr: &'e ir::Expr,
        to: Option<&str>,
        keeper: Keeper,
    ) -> (&'e ir::Expr, Operand) {
        match to {
            Some(to) if self.boxes(&self.expr_type(expr), to) => {
                (expr, Operand::Keep(Keeper::Dyn(to.to_string())))
            }
            _ => (expr, Operand::Keep(keeper)),
        }
    }

    fn eval_call(
        &mut self,
        expr: &ir::Expr,
        callee: &ir::Expr,
        args: &[ir::Expr],
        symbol: Option<ir::SymbolId>,
        need: &Need,
        out: &mut Vec<Step>,
    ) -> Value {
        let name = callee_name(callee);
        let ty = self.expr_type(expr);
        if name == FOR_NEXT && self.steps_through_vec(args) {
            return self.next_element(expr, args, out);
        }
        let is_local = |name: &str| self.lookup(name).is_some();
        if symbol.is_none() {
            let is_function_value = match &callee.kind {
                ir::ExprKind::Var(name) => is_local(name),
                ir::ExprKind::FieldAccess { field, .. } if is_dereference(field) => true,
                ir::ExprKind::FieldAccess { .. } => {
                    short_name(&self.expr_type(callee)) == "Fn" && self.place_of(callee).is_some()
                }
                _ => true,
            };
            if is_function_value {
                // The type of a function value only says what its result can hold.
                let params = type_args(&self.data.analysis.expand(&self.expr_type(callee)));
                let mut operands = vec![(callee, Operand::Borrow)];
                for (index, arg) in args.iter().enumerate() {
                    let is_lent = params
                        .get(index)
                        .is_some_and(|param| self.lends(param, &ty));
                    let operand = match is_lent {
                        true => Operand::Borrow,
                        false => Operand::Keep(Keeper::Call(name.clone())),
                    };
                    operands.push((arg, operand));
                }
                let first = self.keeps.len();
                self.eval_operands(operands, expr.span, out);
                if !self.generics.is_empty() {
                    let kept = self.keeps[first..].iter_mut();
                    kept.filter(|keep| keep.keeper == Keeper::Call(name.clone()))
                        .for_each(|keep| keep.can_be_lent = true);
                }
                return self.owned_unless_plain(&ty);
            }
            let analysis = self.data.analysis;
            if analysis.is_variant(&name) && analysis.function_named(&name).is_empty() {
                return self.eval_variant(expr, &name, args, out);
            }
        }
        let is_method = matches!(&callee.kind, ir::ExprKind::FieldAccess { base, .. }
            if !is_module_path(base, &is_local));
        let targets = match symbol {
            Some(symbol) => self.data.analysis.targets_of(symbol),
            None => {
                let first = args.first().map(|arg| self.expr_type(arg));
                let analysis = self.data.analysis;
                analysis.named_targets(&name, first.as_deref(), is_method)
            }
        };
        let callee_info = self.callee_info(&name, &targets, &ty);
        let mut exprs: Vec<&ir::Expr> = Vec::new();
        if is_method && callee_info.params != Some(args.len()) {
            if let ir::ExprKind::FieldAccess { base, .. } = &callee.kind {
                exprs.push(base);
            }
        }
        exprs.extend(args);
        let shown_name = match name.as_str() {
            FOR_ITERATOR | FOR_NEXT => Keeper::ForLoop,
            _ if is_list_literal(expr, callee, args) => Keeper::List,
            _ => Keeper::Call(if is_method { name } else { path_text(callee) }),
        };
        let operands = exprs
            .iter()
            .enumerate()
            .map(|(index, operand)| {
                let param = callee_info.param_types.get(index).map(String::as_str);
                if index == 0 && callee_info.changes_receiver {
                    return (*operand, Operand::Change);
                }
                let is_boxed = param.is_some_and(|to| self.boxes(&self.expr_type(operand), to));
                if callee_info.takes(index) || is_boxed {
                    return self.kept_operand(operand, param, shown_name.clone());
                }
                if callee_info.catches.contains(&index) {
                    return (*operand, Operand::Catch(callee_info.runner.clone()));
                }
                (*operand, Operand::Borrow)
            })
            .collect();
        let values = self.eval_operands(operands, expr.span, out);
        if callee_info.changes_receiver {
            let receiver = exprs.first().and_then(|receiver| self.place_of(receiver));
            if let Some(whole) = receiver.and_then(|place| self.with_invariant(&place)) {
                // Its invariant is checked after the call.
                self.read(&whole, expr.span, out);
            }
        }
        if *need == Need::Keep(Keeper::Result) && self.closure_depth == 0 {
            if let (Some(_), [target]) = (symbol, targets.as_slice()) {
                self.take_in_tail_call(*target, &callee_info, &exprs, &values);
            }
        }
        if is_never(&ty) {
            out.push(Step::Stop);
            return Value::default();
        }
        if self.is_untracked(&ty) {
            return Value::default();
        }
        let view = match targets.as_slice() {
            [target] => self.data.result_view(*target, 0),
            _ => None,
        };
        match view {
            None => Value::owned(),
            Some(ResultView::Shared) => Value {
                places: vec![Place::root(OUTSIDE).child(SHARED_VALUE)],
                span: Some(expr.span),
                ty,
                ..Value::default()
            },
            Some(ResultView::Element(ElementRead::MapGet))
                if self.owners.reads.contains(&expr.node)
                    || !self.stays_in_map(exprs.first().copied(), values.first()) =>
            {
                Value::owned()
            }
            Some(ResultView::Element(read)) => {
                self.borrows.elements.insert(expr.node, read);
                if read == ElementRead::MapGet {
                    let map = values.into_iter().next().unwrap_or_default();
                    let map_type = self.expr_type(exprs[0]);
                    return self.read_in_map(expr.node, (map, &map_type), &ty, expr.span, out);
                }
                match values.into_iter().next() {
                    Some(container) if !container.places.is_empty() => {
                        self.part(&container, ELEMENT, &ty, expr.span)
                    }
                    _ => {
                        let container = self.settle(Value::owned(), "", out);
                        self.part(&container, ELEMENT, &ty, expr.span)
                    }
                }
            }
        }
    }

    fn steps_through_vec(&self, args: &[ir::Expr]) -> bool {
        args.first()
            .and_then(|arg| self.place_of(arg))
            .is_some_and(|place| self.locals[place.root].vec_loop.is_some())
    }

    /// What the call can reach, and what that does with the arguments.
    fn callee_info(&self, name: &str, targets: &[ir::SymbolId], ty: &str) -> CalleeInfo {
        let analysis = self.data.analysis;
        self.data.params_read.borrow_mut().extend(targets);
        let infos = targets
            .iter()
            .filter_map(|symbol| analysis.functions.get(symbol));
        let infos: Vec<_> = infos.collect();
        let mut takes = BTreeSet::new();
        for modes in targets.iter().filter_map(|t| self.data.params.get(t)) {
            let kept = modes.iter().enumerate();
            let kept = kept.filter(|(_, mode)| **mode == ParamMode::Take);
            takes.extend(kept.map(|(index, _)| index));
        }
        let catches = targets
            .iter()
            .filter_map(|t| self.data.caught_params.get(t));
        let catches: BTreeSet<_> = catches.flatten().copied().collect();
        let is_catch = |info: &&FnInfo| info.module.as_deref() == Some(CATCH_MODULE);
        // The operators and checks that the compiler inserts, and `panic`, read
        // their arguments. Nothing is known about any other name.
        let is_builtin = name.starts_with('$') || is_never(ty);
        CalleeInfo {
            takes,
            catches,
            runner: (!infos.iter().any(is_catch)).then(|| name.to_string()),
            takes_all: infos.is_empty() && !is_builtin,
            params: infos.first().map(|info| info.func.params.len()),
            param_types: match infos.as_slice() {
                [info] => {
                    let params = info.func.params.iter();
                    params.map(|param| analysis.type_of_id(param.ty)).collect()
                }
                _ => Vec::new(),
            },
            changes_receiver: infos.iter().any(|info| {
                let receiver = info.func.params.first();
                receiver.is_some_and(|param| param.mutable_receiver)
            }),
        }
    }

    /// A tail call ends the current frame, so what the frame owns cannot wait
    /// for the callee to finish: a recursive callee takes it. `values` are the
    /// arguments.
    fn take_in_tail_call(
        &mut self,
        target: ir::SymbolId,
        callee: &CalleeInfo,
        args: &[&ir::Expr],
        values: &[Value],
    ) {
        let order = self.data.order;
        let is_recursive = order.group_of(target) == order.group_of(self.symbol);
        let (caller, called) = (self.info.func, self.data.analysis.functions[&target].func);
        let types = |func: &ir::Function| {
            let params = func.params.iter().map(|param| param.ty);
            params.chain([func.ret_type]).collect::<Vec<_>>()
        };
        // Only a call with the same signature is a guaranteed tail call.
        let is_guaranteed = is_recursive
            && !caller.is_async
            && !called.is_async
            && self.exit.is_empty()
            && types(caller) == types(called);
        if !is_guaranteed {
            return;
        }
        if self.data.owning.is_some() {
            // The modes of the caller decide too.
            self.data.params_read.borrow_mut().insert(self.symbol);
            for (index, arg) in args.iter().enumerate() {
                let ty = called.params.get(index).map(|param| param.ty);
                let ty = ty.map(|ty| self.data.analysis.type_of_id(ty));
                let is_plain = ty.is_some_and(|ty| {
                    self.data.category(&ty, &generics_of(called)) == ValueCategory::Plain
                });
                if !is_plain && !callee.takes(index) && !self.outlives_frame(arg) {
                    self.takes.insert((target, index));
                }
            }
            return;
        }
        for (index, value) in values.iter().enumerate() {
            let is_data = called
                .params
                .get(index)
                .is_some_and(|param| self.data.param_is_data(called, param));
            if is_data && !callee.takes(index) && self.frame_owns(value) {
                self.takes.insert((target, index));
            }
        }
    }

    /// Whether the value of `expr` certainly stays valid when the function
    /// ends: a literal, or a part of a parameter that belongs to the caller,
    /// also under another name. `Generator::outlives_frame` has the same rule.
    fn outlives_frame(&self, expr: &ir::Expr) -> bool {
        if matches!(expr.kind, ir::ExprKind::String(_)) {
            return true;
        }
        let modes = &self.data.params[&self.symbol];
        let Some(place) = self.place_of(expr) else {
            return false;
        };
        let bases = self.bases(&place);
        let mut bases = bases.iter();
        bases.all(|base| match self.locals[base.root].kind {
            LocalKind::Param(index) => {
                let is_element = |step: &String| step == ELEMENT || step.starts_with(LOOP_ITEM);
                modes.get(index) == Some(&ParamMode::Use) && !base.path.iter().any(is_element)
            }
            _ => false,
        })
    }

    /// Whether a value goes away with the current frame.
    fn frame_owns(&self, value: &Value) -> bool {
        value.owned
            || value
                .places
                .iter()
                .any(|place| self.frame_owns_place(place))
    }

    fn frame_owns_place(&self, place: &Place) -> bool {
        let modes = &self.data.params[&self.symbol];
        let mut bases = self.bases(place).into_iter();
        bases.any(|base| match self.locals[base.root].kind {
            LocalKind::Owned => true,
            LocalKind::Param(index) => modes.get(index) == Some(&ParamMode::Take),
            LocalKind::MutableSelf | LocalKind::Captured | LocalKind::Lent | LocalKind::Outside => {
                false
            }
        })
    }

    fn eval_variant(
        &mut self,
        expr: &ir::Expr,
        name: &str,
        args: &[ir::Expr],
        out: &mut Vec<Step>,
    ) -> Value {
        let ty = self.expr_type(expr);
        let payload = self.data.analysis.payload_type(&ty, name);
        let keeper = Keeper::Payload(last_segment(name).to_string());
        let operands = args
            .iter()
            .enumerate()
            .map(|(index, arg)| {
                let to = match &payload {
                    Some(payload) if args.len() > 1 => {
                        self.data.analysis.field_type(payload, &index.to_string())
                    }
                    payload => payload.clone(),
                };
                self.kept_operand(arg, to.as_deref(), keeper.clone())
            })
            .collect();
        self.eval_operands(operands, expr.span, out);
        if args.is_empty() {
            return Value::default();
        }
        self.owned_unless_plain(&ty)
    }

    /// Evaluates operands from left to right, then takes the kept ones
    /// (rule 6). The values that are borrowed are in use until `span` is done.
    fn eval_operands(
        &mut self,
        operands: Vec<(&ir::Expr, Operand)>,
        span: Span,
        out: &mut Vec<Step>,
    ) -> Vec<Value> {
        let mut parts = Vec::with_capacity(operands.len());
        for (expr, operand) in operands {
            let mut steps = Vec::new();
            // Nothing keeps a reference, but the call uses the place behind it.
            let operand = match operand {
                Operand::Keep(_) if self.is_reference(&self.expr_type(expr)) => Operand::Borrow,
                operand => operand,
            };
            let need = match &operand {
                // The branches of an operand keep their values one by one.
                Operand::Keep(keeper) if has_branches(expr) => Need::Keep(keeper.clone()),
                _ => Need::Borrow,
            };
            let mut value = self.eval(expr, &need, &mut steps);
            if let Operand::Catch(runner) = &operand {
                self.catch(&value, runner.clone());
            }
            if value.span.is_some() {
                value.span = Some(expr.span);
            }
            if matches!(operand, Operand::Change) && value.places.is_empty() {
                // A plain receiver can be in a box or in a vector.
                value.places.extend(self.place_of(expr));
                if value.places.is_empty() {
                    let ty = self.expr_type(expr);
                    steps.push(Step::Elsewhere(ty, BTreeSet::new()));
                }
            }
            parts.push((steps, value, operand, self.changes.len()));
        }
        // A later operand can replace the value of an earlier one.
        for (steps, value, operand, since) in &mut parts {
            let bases = value.places.iter().flat_map(|place| self.bases(place));
            let bases: Vec<_> = bases.collect();
            let captured = value.captures.iter().flat_map(|place| self.bases(place));
            let captured: Vec<_> = captured.collect();
            if self.are_changed(&captured, *since) {
                self.owners.closures.extend(&value.closures);
            }
            if self.are_changed(&bases, *since) && !matches!(operand, Operand::Change) {
                let keeper = match operand {
                    Operand::Keep(keeper) => keeper.clone(),
                    _ => Keeper::Operand,
                };
                value.refilled = None;
                self.keep(value, keeper, steps);
                *value = Value::owned();
            }
        }
        for index in 0..parts.len() {
            if parts[index].1.refilled.is_some() {
                let mut later = parts[index + 1..].iter();
                let is_needed = later.any(|(steps, ..)| self.refilled_is_needed_in(steps));
                let refilled = parts[index].1.refilled.as_mut();
                refilled.expect("checked above").after_operands = is_needed;
            }
        }
        let mut values = Vec::with_capacity(parts.len());
        let mut modes = Vec::with_capacity(parts.len());
        for (mut steps, value, operand, _) in parts {
            out.append(&mut steps);
            values.push(value);
            modes.push(operand);
        }
        let mut kept: Vec<usize> = (0..values.len())
            .filter(|index| matches!(modes[*index], Operand::Keep(_)))
            .collect();
        let lent = values.iter().flat_map(|value| self.references_in(value));
        let lent: Vec<Lent> = lent.map(|captured| captured.lent).collect();
        // A part first, then the whole: that shares less.
        kept.sort_by_key(|index| {
            let places = values[*index].places.iter();
            std::cmp::Reverse(places.map(|place| self.depth(place)).max())
        });
        for index in kept {
            if let Operand::Keep(keeper) = &modes[index] {
                self.keep(&values[index], keeper.clone(), out);
                if !values[index].places.is_empty() {
                    values[index] = Value::owned();
                }
            }
        }
        self.change_in_closures(&lent, out);
        for (value, mode) in values.iter().zip(&modes) {
            match mode {
                Operand::Keep(_) => {}
                Operand::Grow if value.refilled.is_some() => self.grow(value, span, out),
                Operand::Borrow | Operand::Catch(_) | Operand::Grow => {
                    let changes = self.is_mutable_reference(&value.ty);
                    for place in &value.places {
                        self.read(place, value.span.unwrap_or(span), out);
                        if changes {
                            self.change(place.clone(), span, out);
                        }
                    }
                    let behind = places_behind(&value.references);
                    for place in value.captures.iter().chain(behind) {
                        self.read(place, span, out);
                    }
                }
                Operand::Change => {
                    for place in &value.places {
                        self.change(place.clone(), span, out);
                    }
                }
            }
        }
        values
    }

    /// Whether one of the changes from the number `since` on is in `places`.
    fn are_changed(&self, places: &[Place], since: usize) -> bool {
        self.changes[since..]
            .iter()
            .any(|changed| places.iter().any(|place| place.overlaps(changed)))
    }

    /// The number of steps to the value that `place` names, from its owner.
    fn depth(&self, place: &Place) -> usize {
        let bases = self.bases(place).into_iter();
        bases.map(|base| base.path.len()).max().unwrap_or(0)
    }
}

struct CalleeInfo {
    takes: BTreeSet<usize>,
    /// The arguments that `panic.catch` runs.
    catches: BTreeSet<usize>,
    /// The name of the function when it is not `panic.catch` itself.
    runner: Option<String>,
    /// Nothing is known about the callee.
    takes_all: bool,
    params: Option<usize>,
    param_types: Vec<String>,
    changes_receiver: bool,
}

impl CalleeInfo {
    fn takes(&self, index: usize) -> bool {
        self.takes_all || self.takes.contains(&index)
    }
}

fn quoted(name: &str, is_description: bool) -> String {
    if is_description {
        name.to_string()
    } else {
        format!("'{name}'")
    }
}

/// The callee as the source has it, such as `vec.push`.
fn path_text(callee: &ir::Expr) -> String {
    match &callee.kind {
        ir::ExprKind::FieldAccess { base, field } => format!("{}.{field}", path_text(base)),
        _ => callee_name(callee),
    }
}

/// Whether the value of an expression comes from one of several paths, or from
/// a scope that ends with it.
fn has_branches(expr: &ir::Expr) -> bool {
    matches!(
        expr.kind,
        ir::ExprKind::If { .. }
            | ir::ExprKind::Match { .. }
            | ir::ExprKind::Block { .. }
            | ir::ExprKind::UnsafeBlock { .. }
    )
}

/// A place that is read later.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LaterUse {
    /// The next read; `None` for the caller of a `&mut self` method.
    span: Option<Span>,
    /// Parts that get a new value before the read.
    replaced: BTreeSet<Vec<String>>,
}

/// Marks the kept values in `steps` that a loop can reach again. `turns` has the loops that
/// can start another turn after `steps`, and `loops` the same for the end of each open loop.
/// Returns the loops that can do so from the start of `steps`.
fn find_repeated(
    steps: &[Step],
    mut turns: BTreeSet<usize>,
    loops: &mut BTreeMap<usize, BTreeSet<usize>>,
    repeated: &mut [bool],
) -> BTreeSet<usize> {
    for step in steps.iter().rev() {
        match step {
            Step::Keep(index) => repeated[*index] |= !turns.is_empty(),
            Step::Choice(branches) => {
                let mut joined = BTreeSet::new();
                for branch in branches {
                    joined.append(&mut find_repeated(branch, turns.clone(), loops, repeated));
                }
                turns = joined;
            }
            Step::Loop(number, body) => {
                loops.insert(*number, turns);
                turns = find_repeated(body, BTreeSet::from([*number]), loops, repeated);
                turns.remove(number);
                loops.remove(number);
            }
            Step::Break(number) => turns = loops.get(number).cloned().unwrap_or_default(),
            Step::Continue(number) => turns = BTreeSet::from([*number]),
            Step::Return | Step::Stop => turns.clear(),
            Step::Read(..)
            | Step::Write(_)
            | Step::Change(..)
            | Step::Elsewhere(..)
            | Step::Move(_)
            | Step::Source(_)
            | Step::Begin(_) => {}
        }
    }
    turns
}

/// The places that are read later. A read through a binding that borrows comes
/// with that binding.
type Live = BTreeMap<(Place, Option<RootId>), LaterUse>;

fn join_live(live: &mut Live, other: Live) {
    for (key, more) in other {
        match live.entry(key) {
            Entry::Vacant(entry) => {
                entry.insert(more);
            }
            Entry::Occupied(mut entry) => {
                let known = entry.get_mut();
                known.span = match (known.span, more.span) {
                    (Some(known), Some(more)) if more.start < known.start => Some(more),
                    (known, more) => known.or(more),
                };
                known.replaced.retain(|part| more.replaced.contains(part));
            }
        }
    }
}

/// Walks the steps backwards and decides for each kept value whether it is
/// read later.
struct Liveness<'w, 'l> {
    lowering: &'w Lowering<'l>,
    /// Off while a loop is walked to find out what its next turn reads.
    record: bool,
    /// What each loop reads from its start on, as far as that is known. The walk goes
    /// through an outermost loop until no turn adds a place, neither to it nor to a loop
    /// in it. A loop in another one never needs turns of its own: with these the time
    /// would grow with a power of the number of levels.
    heads: BTreeMap<usize, Live>,
    /// A turn added a place to one of `heads`.
    has_new_head: bool,
    owners: Owners,
    shares: Vec<Option<Share>>,
    /// The iterators of the loops over a `Vec` that nothing else reads later.
    last_sources: BTreeSet<RootId>,
    /// The iterators of the loops whose elements something keeps.
    kept_items: BTreeSet<RootId>,
}

impl Liveness<'_, '_> {
    fn run_all(&mut self) {
        // The steps came with these.
        self.owners.closures.extend(&self.lowering.owners.closures);
        self.owners.matches.extend(&self.lowering.owners.matches);
        self.owners.reads.extend(self.lowering.kept_reads());
        let mut end = Live::new();
        for (root, local) in self.lowering.locals.iter().enumerate() {
            if local.kind == LocalKind::MutableSelf {
                let later = LaterUse {
                    span: None,
                    replaced: BTreeSet::new(),
                };
                end.insert((Place::root(root), None), later);
            }
        }
        let end = self.run(&self.lowering.exit, end, &mut BTreeMap::new(), &Live::new());
        // The body of the function comes after those of its closures.
        let (body, closures) = self.lowering.bodies.split_last().expect("a body");
        for closure in closures {
            self.run(closure, Live::new(), &mut BTreeMap::new(), &Live::new());
        }
        self.run(body, end.clone(), &mut BTreeMap::new(), &end);
    }

    /// The places that are live before `steps`, when `live` are live after
    /// them. `loops` has what is live after each open loop and before its next
    /// turn, `end` what is live when the function returns.
    fn run(
        &mut self,
        steps: &[Step],
        mut live: Live,
        loops: &mut BTreeMap<usize, (Live, Live)>,
        end: &Live,
    ) -> Live {
        for step in steps.iter().rev() {
            match step {
                Step::Read(place, span) => self.read(place, *span, &mut live),
                Step::Keep(index) => self.keep(*index, &mut live),
                Step::Write(place) => {
                    self.lose_changed(place, &live);
                    for place in self.lowering.bases(place) {
                        replace(&place, &mut live);
                    }
                }
                Step::Change(place, span) => {
                    self.lose_changed(place, &live);
                    self.read(place, *span, &mut live);
                }
                Step::Move(places) => {
                    for place in places.iter().flat_map(|place| self.lowering.bases(place)) {
                        self.lose_borrows(&place, &live);
                    }
                }
                Step::Elsewhere(ty, known) => self.lose_reads(ty, known, &live),
                Step::Source(root) => self.source(*root, &live),
                Step::Begin(place) => {
                    // Other names of the same value have it before this one too, and a
                    // reference can get to a place later than here.
                    let local = &self.lowering.locals[place.root];
                    if !local.is_reference && (local.origins.is_empty() || !place.path.is_empty()) {
                        for place in self.lowering.bases(place) {
                            live.retain(|(read, _), _| !read.is_within(&place));
                        }
                    }
                    let root = place.root;
                    if place.path.is_empty() {
                        live.retain(|(read, through), _| {
                            read.root != root && *through != Some(root)
                        });
                    }
                }
                Step::Choice(branches) => {
                    let mut joined = Live::new();
                    for branch in branches {
                        join_live(&mut joined, self.run(branch, live.clone(), loops, end));
                    }
                    live = joined;
                }
                Step::Loop(number, body) => {
                    if self.record && loops.is_empty() {
                        self.record = false;
                        loop {
                            self.has_new_head = false;
                            self.run_turn(*number, body, live.clone(), loops, end);
                            if !self.has_new_head {
                                break;
                            }
                        }
                        self.record = true;
                    }
                    live = self.run_turn(*number, body, live, loops, end);
                }
                Step::Break(number) => {
                    live = loops
                        .get(number)
                        .map(|(after, _)| after.clone())
                        .unwrap_or_default();
                }
                Step::Continue(number) => {
                    live = loops
                        .get(number)
                        .map(|(_, next)| next.clone())
                        .unwrap_or_default();
                }
                Step::Return => live = end.clone(),
                Step::Stop => live = Live::new(),
            }
        }
        live
    }

    /// Walks one turn of a loop. Returns what is live before the loop, when `after` is live
    /// after it.
    fn run_turn(
        &mut self,
        number: usize,
        body: &[Step],
        after: Live,
        loops: &mut BTreeMap<usize, (Live, Live)>,
        end: &Live,
    ) -> Live {
        let head = self.heads.get(&number).cloned().unwrap_or_default();
        loops.insert(number, (after, head.clone()));
        let before = self.run(body, head.clone(), loops, end);
        loops.remove(&number);
        let mut next = head.clone();
        join_live(&mut next, before.clone());
        if next != head {
            self.heads.insert(number, next);
            self.has_new_head = true;
        }
        before
    }

    fn read(&self, place: &Place, span: Span, live: &mut Live) {
        for key in self.lowering.read_with(place) {
            let read = LaterUse {
                span: Some(span),
                replaced: BTreeSet::new(),
            };
            live.insert(key, read);
        }
    }

    fn keep(&mut self, index: usize, live: &mut Live) {
        let keep = &self.lowering.keeps[index];
        if keep.is_refilled || keep.grows {
            // Whoever borrows the place owns its value because of the change at
            // the end of the statement.
            for place in &keep.places {
                self.read(place, keep.span, live);
            }
            return;
        }
        let mut share = keep.refused.map(|reason| Share {
            reason,
            later_use: None,
        });
        if share.is_none() {
            let later = self.later_use(keep, live);
            share = later.map(|later| Share {
                reason: match later.span {
                    Some(_) => ShareReason::ReadAgain,
                    None => ShareReason::Caller,
                },
                later_use: later.span,
            });
        }
        // With several paths, each decides for its own value.
        if self.record && (share.is_none() || keep.places.len() > 1) {
            self.owners.branches.extend(&keep.branches);
        }
        if self.record && keep.refused == Some(ShareReason::Element) {
            let mut kept = BTreeSet::new();
            for place in &keep.places {
                self.lowering.collect_loops(place, &mut kept);
            }
            // An item that leaves together with the loop is no reason to move all the
            // items before it, too.
            kept.retain(|root| live.contains_key(&(Place::root(*root).child(NEXT), None)));
            self.kept_items.extend(kept);
        }
        if share.is_none() {
            // The value moves away from the bindings that borrow it.
            for place in keep.places.iter().flat_map(|p| self.lowering.bases(p)) {
                self.lose_borrows(&place, live);
            }
        }
        if self.record {
            self.shares[index] = share;
        }
        for place in &keep.places {
            self.read(place, keep.span, live);
        }
    }

    /// A loop starts to go through the `Vec` that its iterator `root` stands
    /// for.
    fn source(&mut self, root: RootId, live: &Live) {
        if !self.record {
            return;
        }
        let lowering = self.lowering;
        let place = Place::root(root);
        let bases = lowering.bases(&place);
        let is_read_later = live.iter().any(|((read, through), later)| {
            *through != Some(root) && bases.iter().any(|base| reads(read, later, base))
        });
        let is_one_place = bases.len() == 1 && lowering.locals[root].branches.is_empty();
        if is_one_place && !is_read_later && lowering.refusal(&place).is_none() {
            self.last_sources.insert(root);
        }
    }

    /// What each loop over a `Vec` does. A loop that has to move the elements
    /// out becomes one of the owners.
    fn loop_modes(&mut self) -> BTreeMap<ir::SymbolId, LoopMode> {
        let lowering = self.lowering;
        let mut modes = BTreeMap::new();
        for (root, local) in lowering.locals.iter().enumerate() {
            let (Some(vec_loop), Some(key)) = (local.vec_loop, &local.key) else {
                continue;
            };
            // Nobody else has the `Vec` once the loop runs.
            let is_last = self.last_sources.contains(&root)
                && vec_loop.kept.is_none_or(|kept| self.shares[kept].is_none());
            let mode = if vec_loop.makes_parts {
                LoopMode::Parts
            } else if vec_loop.hands_over {
                LoopMode::HandOver
            } else if is_last && self.kept_items.contains(&root) {
                self.owners.loops.insert(key.clone());
                LoopMode::HandOver
            } else if vec_loop.owns || (is_last && lowering.frame_owns_place(&Place::root(root))) {
                LoopMode::Own
            } else {
                LoopMode::Borrow
            };
            modes.insert(ir::SymbolId(key.1), mode);
        }
        modes
    }

    /// A later read of the kept value that keeps it where it is. A read
    /// through another binding does not: that binding can own its value.
    fn later_use(&self, keep: &Keep, live: &Live) -> Option<LaterUse> {
        let own: BTreeSet<RootId> = keep
            .places
            .iter()
            .flat_map(|place| self.lowering.read_with(place))
            .map(|(place, _)| place.root)
            .collect();
        let bases = keep.places.iter().flat_map(|p| self.lowering.bases(p));
        let bases: Vec<Place> = bases.collect();
        let uses = live.iter().filter(|((read, through), later)| {
            let counts =
                through.is_none_or(|root| own.contains(&root) || !self.lowering.can_own(root));
            counts && bases.iter().any(|base| reads(read, later, base))
        });
        // The next one in the source, or the first one of the next turn.
        let start = keep.span.start;
        uses.map(|(_, later)| later)
            .min_by_key(|later| match later.span {
                Some(span) => (span.start <= start, span.start),
                None => (true, usize::MAX),
            })
            .cloned()
    }

    /// `place` changes, and with it the content of the box around it.
    fn lose_changed(&mut self, place: &Place, live: &Live) {
        for place in self.lowering.bases(place) {
            self.lose_borrows(&place, live);
        }
        let Some(storage) = place.copied_storage() else {
            return;
        };
        // A box with a value that has one owner is never copied.
        let lowering = self.lowering;
        let is_copied =
            |root: RootId| lowering.category(&lowering.locals[root].ty) != ValueCategory::Unique;
        for place in lowering.bases(&storage) {
            self.lose_borrows_of(&place, live, is_copied);
        }
    }

    /// The value in `place` changes or moves away: bindings that still borrow
    /// it have to own theirs.
    fn lose_borrows(&mut self, place: &Place, live: &Live) {
        self.lose_borrows_of(place, live, |_| true);
    }

    /// The binding `root` has to own its value, or the one that the reference `root` stands
    /// for.
    fn own(&mut self, root: RootId, seen: &mut BTreeSet<RootId>) {
        if !seen.insert(root) {
            return;
        }
        let lowering = self.lowering;
        let local = &lowering.locals[root];
        self.owners.closures.extend(&local.closures);
        self.owners.reads.extend(local.map_read);
        if local.is_reference {
            for origin in &local.origins {
                self.own(origin.root, seen);
            }
        } else if !local.origins.is_empty() {
            self.owners.bindings.extend(local.key.clone());
        }
    }

    fn lose_borrows_of(&mut self, place: &Place, live: &Live, concerns: impl Fn(RootId) -> bool) {
        for ((read, through), later) in live {
            let Some(root) = through else {
                continue;
            };
            if !reads(read, later, place) || !concerns(*root) {
                continue;
            }
            self.own(*root, &mut BTreeSet::new());
        }
    }
}

impl Lowering<'_> {
    /// The iterators of the loops whose current element `place` is, or a part
    /// of it that would move with the element.
    fn collect_loops(&self, place: &Place, loops: &mut BTreeSet<RootId>) {
        let local = &self.locals[place.root];
        if local.vec_loop.is_some() {
            let rest = place.path.get(1..).unwrap_or_default();
            if !rest.iter().any(|step| step.starts_with('[')) {
                loops.insert(place.root);
            }
        }
        for origin in local.places_for(&place.path) {
            self.collect_loops(&origin, loops);
        }
    }

    /// Whether a binding that borrows could own its value instead.
    fn can_own(&self, root: RootId) -> bool {
        let local = &self.locals[root];
        local.key.is_some() || !local.closures.is_empty()
    }
}

/// Whether the later read of `read` needs the value in `place`.
fn reads(read: &Place, later: &LaterUse, place: &Place) -> bool {
    if place.is_within(read) {
        let part = &place.path[read.path.len()..];
        return !later.replaced.iter().any(|known| part.starts_with(known));
    }
    read.is_within(place)
}

/// `place` gets a new value: reads of it and its parts do not need the old one.
fn replace(place: &Place, live: &mut Live) {
    live.retain(|(read, _), _| !read.is_within(place));
    for ((read, _), later) in live.iter_mut() {
        if place.is_within(read) {
            let part = place.path[read.path.len()..].to_vec();
            later.replaced.insert(part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::{run_frontend, run_on_compiler_stack, FrontendOutput};

    /// `relay` and `Shelf::hold` get their first result before the function that they call
    /// has its final modes, because the functions call each other.
    const CIRCLES: &str = "import std.io;\nimport std.string;\nimport std.vec;\n\n\
        struct Shelf { items: Vec[String] }\n\n\
        fn relay(name: String, n: Int) -> Vec[String] {\n    \
        let kept = keep(name, n);\n    vec.push(kept, name)\n}\n\n\
        fn keep(name: String, n: Int) -> Vec[String] {\n    \
        if n > 0 { relay(name, n - 1) } else { [name] }\n}\n\n\
        impl Shelf {\n    fn hold(self, name: String, n: Int) -> Shelf {\n        \
        let next = self.put(name, n);\n        if n > name.len() { next.put(name, 0) } else { next }\n    }\n\n    \
        fn put(self, name: String, n: Int) -> Shelf {\n        \
        if n > 0 { self.hold(name, n - 1) } else { Shelf { items: self.items.push(name) } }\n    }\n}\n\n\
        fn main() -> Int effects { io } capabilities { io } {\n    \
        let shelf = Shelf { items: relay(\"a\", 2) };\n    \
        print_int(shelf.hold(\"b\", 2).items.len());\n    0\n}\n";

    fn checked(source: &str) -> FrontendOutput {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("main.liy");
        std::fs::write(&path, source).expect("write the program");
        let front = run_on_compiler_stack("ownership", || run_frontend(&path));
        let front = front.expect("a thread").expect("the front end");
        assert!(front.diagnostics.is_empty(), "{:#?}", front.diagnostics);
        front
    }

    #[test]
    fn the_last_result_for_each_function_has_the_final_modes() {
        let front = checked(CIRCLES);
        let analysis = Analysis::new(&front.ir, &front.typecheck, "", None, None);
        let mut data = DataAnalysis::new(&analysis, &front.ir, None);
        data.solve();
        for (symbol, info) in &analysis.functions {
            let kept = data.kept.get(symbol).cloned().unwrap_or_default();
            if info.func.is_intrinsic || info.func.is_extern {
                assert!(kept.is_empty(), "{}", info.func.name);
            } else {
                assert_eq!(kept, data.analyze(*symbol).kept, "{}", info.func.name);
            }
        }
        // Without the second look at `relay`, nothing would keep the name in the first call.
        let relay = analysis.function_named("relay")[0];
        let keepers: Vec<&Keeper> = data.kept[&relay].iter().map(|it| &it.keeper).collect();
        let by_call = |name: &str| keepers.contains(&&Keeper::Call(name.to_string()));
        assert!(by_call("keep"), "{keepers:?}");
    }

    #[test]
    fn only_a_resolved_function_value_can_ignore_another_declaration_with_the_same_name() {
        let mut front = checked(
            "fn add(n: Int) -> Int { n + 1 }\n\
             fn other(n: Int) -> Int { n - 1 }\n\
             fn main() -> Int { let f = add; f(0) }\n",
        );
        let inspect = |checked: &TypecheckOutput, resolved: bool| {
            let mut analysis = Analysis::new(&front.ir, checked, "", None, None);
            let add = analysis.function_named("add")[0];
            let other = analysis.function_named("other")[0];
            // Simulate a second module's declaration in the unqualified lookup.
            analysis.by_name.get_mut("add").unwrap().push(other);
            let empty = BTreeSet::new();
            let roots = calls::Roots {
                exported: &empty,
                with_code: &empty,
            };
            let reachable = calls::reached_functions(&analysis, &analysis.call_order(), roots);
            assert!(reachable.contains(&add));
            assert_eq!(reachable.contains(&other), !resolved);
        };
        inspect(&front.typecheck, true);
        front.typecheck.value_symbols.clear();
        inspect(&front.typecheck, false);
    }

    #[test]
    fn reports_share_one_index_but_solve_each_root_set_independently() {
        let front = checked(CIRCLES);
        let empty = BTreeSet::new();
        let inputs = ReportInputs::new(
            &front.ir,
            &front.typecheck,
            &front.file,
            &front.item_modules,
            &front.module_files,
        );
        let relay = inputs.analysis.function_named("relay")[0];
        let public = BTreeSet::from([relay]);
        assert!(inputs.analysis.data_inputs.get().is_none());
        let (data, modes) = inputs.all_functions();
        let index = inputs.analysis.data_inputs.get().unwrap();
        let mut clean = front.ir.clone();
        analyze_data(
            &mut clean,
            &front.typecheck,
            &front.file,
            Some(&front.item_modules),
            Some(&front.module_files),
        );
        assert_eq!(data, clean.ownership.data);
        assert_eq!(modes, parameter_modes(&clean, &front.typecheck));
        for (exports, forced) in [
            (&empty, &empty),
            (&public, &empty),
            (&empty, &public),
            (&public, &public),
            (&empty, &empty),
        ] {
            let expected = call_plan(&front.ir, &front.typecheck, exports, forced);
            let actual = inputs.call_plan(exports, forced);
            assert_eq!(actual, expected);
            assert!(std::ptr::eq(
                index,
                inputs.analysis.data_inputs.get().unwrap()
            ));
        }
        assert_eq!(inputs.all_functions(), (data, modes));
    }

    #[test]
    fn a_new_revision_builds_fresh_uses_and_a_separate_export_solution() {
        let source = r#"
import std.string;
fn len_of(text: String) -> Int { text.len() }
fn forwarded[T](value: T) -> T { value }
fn main() -> Int { 0 }
"#;
        for text in [
            source.to_owned(),
            source.replace("0 }", "len_of(forwarded(\"abc\")) }"),
        ] {
            let front = checked(&text);
            let inputs = ReportInputs::new(
                &front.ir,
                &front.typecheck,
                &front.file,
                &front.item_modules,
                &front.module_files,
            );
            let symbol = inputs.analysis.function_named("len_of")[0];
            let root = BTreeSet::from([symbol]);
            let empty = BTreeSet::new();
            let main = inputs.call_plan(&empty, &empty);
            let library = inputs.call_plan(&root, &empty);
            let forced = inputs.call_plan(&empty, &root);
            assert_eq!(main.2.contains(&symbol), text != source);
            assert!(library.2.contains(&symbol) && forced.2.contains(&symbol));
            assert_eq!(library.0[&symbol], [ParamMode::Take]);
            assert_eq!(forced.0[&symbol], [ParamMode::Use]);
            assert_eq!(main, inputs.call_plan(&empty, &empty));
            assert_eq!(
                library,
                call_plan(&front.ir, &front.typecheck, &root, &empty)
            );
        }
    }

    #[test]
    fn closures_that_change_maps_are_specific_to_the_reached_functions() {
        let front = checked(
            r#"
import std.map;
fn change(m: RefMut[Map[Int, String]]) -> Int {
    let clear = || -> Int { let _ = map.clear(*m); 1 };
    clear()
}
fn main() -> Int { 0 }
"#,
        );
        let analysis = Analysis::new(&front.ir, &front.typecheck, "", None, None);
        let change = analysis.function_named("change")[0];
        let empty = BTreeSet::new();
        let public = BTreeSet::from([change]);
        for (exported, with_code) in [
            (&empty, &empty),
            (&public, &empty),
            (&empty, &public),
            (&empty, &empty),
        ] {
            let roots = calls::Roots {
                exported,
                with_code,
            };
            let data = DataAnalysis::new(&analysis, &front.ir, Some(roots));
            let reaches_change = exported.contains(&change) || with_code.contains(&change);
            assert_eq!(
                data.reached.as_ref().unwrap().contains(&change),
                reaches_change
            );
            assert_eq!(
                data.in_closures.iter().any(|ty| short_name(ty) == "Map"),
                reaches_change,
                "{:?}",
                data.in_closures
            );
        }
    }

    #[test]
    fn one_analysis_has_the_answers_of_two() {
        let mut front = checked(CIRCLES);
        let alone = front.parameter_modes().expect("a program without errors");
        let (shares, modes) = front.all_shares_and_modes();
        assert_eq!(modes, alone);
        let (again, known) = front.all_shares_and_modes();
        assert_eq!(shares, again);
        assert_eq!(modes, known);
        assert!(shares.iter().any(|share| share.function == "relay"));
    }
}
