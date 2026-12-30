//! Functions that change a `Map` or `Set` of their caller (`E1378`).
//!
//! A value of these types is the number of an object in the runtime, so a function that
//! inserts into its parameter changes the map of the caller. After a call, the caller
//! finds its map changed only when the program shows it: the parameter is a `RefMut`
//! (`&mut self` for a method), or the function returns the value or takes it over.
//!
//! [`known_summary`] says which intrinsics change an argument. For every other function,
//! [`walk`] follows the values of the parameters through the body: other names, parts,
//! patterns, elements, references and the results of calls. A name that gets a new value
//! is no longer the parameter, and a map that the function made has no parameter at all.
//!
//! The same walk finds three more things:
//!
//! - A clause of a contract that changes a value from outside of it (`E2002`).
//! - The closures that change what they captured. Their type has the control effect
//!   `change`. The type checker needs them before it can give a closure its type, so a
//!   program with such a closure is checked again with them, see [`changing_closures`]
//!   and `src/typecheck/change_effect.rs`.
//! - The changes of a map from `arc_get`, `read_lock` or `tl_get` that nobody reads
//!   (`E6011`), see `changes/unread.rs`.
//!
//! A map in a `Mutex` or a `RwLock` is not followed: the way there has the effect
//! `concurrency`. `ByteBuffer` is not followed either. For it, the two tables in
//! `intrinsics.rs` need its name and the intrinsics that change it.

use super::intrinsics::CHANGING_TYPES;
use super::*;
use crate::effects::CHANGE;
use unread::StoredReads;
use walk::{Change, ChangeWalker, Changer, How, Source, Walked};

pub use repair::{lend_changed_parameters, Edit, HiddenChange, Limits, Obstacle, Repair};

mod repair;
mod unread;
mod walk;

/// The most parts of one parameter in [`Flows`]. With more of them, the function changes
/// the whole parameter. Only a recursive type has so many.
const MAX_PARTS: usize = 24;

/// The parameter of a function, by its index.
type ParamOf = (ir::SymbolId, usize);

/// The closures that change what they captured.
pub type ChangingClosures = BTreeMap<ir::NodeId, CapturedChange>;

/// The first change that a closure makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedChange {
    /// The captured variable.
    pub name: String,
    pub span: Span,
}

/// What a function does with the values of its parameters. The parts are paths, as in
/// [`FnOwnership::returned`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Flows {
    /// The parts that are a changed `Map` or `Set`.
    changes: BTreeSet<(usize, Vec<String>)>,
    /// The parts that are a called function value.
    calls: BTreeSet<(usize, Vec<String>)>,
    /// The part of the result, and the part of the parameter that is there.
    results: BTreeSet<(Vec<String>, usize, Vec<String>)>,
}

impl Flows {
    /// Whether there is something new in `other`.
    fn join(&mut self, other: Flows) -> bool {
        let before = self.clone();
        self.changes.extend(other.changes);
        self.calls.extend(other.calls);
        self.results.extend(other.results);
        for parts in [&mut self.changes, &mut self.calls] {
            let params: BTreeSet<_> = parts.iter().map(|(param, _)| *param).collect();
            for param in params {
                let whole = (param, Vec::new());
                let count = parts.iter().filter(|(other, _)| *other == param).count();
                if count > MAX_PARTS || parts.contains(&whole) {
                    parts.retain(|(other, _)| *other != param);
                    parts.insert(whole);
                }
            }
        }
        let params: BTreeSet<_> = self.results.iter().map(|(_, param, _)| *param).collect();
        for param in params {
            let whole = (Vec::new(), param, Vec::new());
            let results = self.results.iter();
            let count = results.filter(|(_, other, _)| *other == param).count();
            if count > MAX_PARTS || self.results.contains(&whole) {
                self.results.retain(|(_, other, _)| *other != param);
                self.results.insert(whole);
            }
        }
        *self != before
    }

    /// What the table says about an intrinsic.
    fn of_intrinsic(name: &str) -> Self {
        let mut flows = Flows::default();
        let Some(known) = known_summary(name) else {
            return flows;
        };
        for (param, paths) in &known.changes {
            let parts = paths.iter().map(|path| (*param, path.clone()));
            flows.changes.extend(parts);
        }
        for (param, paths) in &known.returned {
            let paths = paths.iter().cloned();
            let results = paths.map(|path| (Vec::new(), *param, path));
            flows.results.extend(results);
        }
        let element = vec![ELEMENT_STEP.to_string()];
        let (at, path) = match name {
            "aic_vec_slice_intrinsic" => (Vec::new(), Vec::new()),
            _ => (vec!["Some.0".to_string()], element),
        };
        for param in known.viewed {
            flows.results.insert((at.clone(), param, path.clone()));
        }
        flows
    }
}

/// Where a function changes a parameter first.
#[derive(Debug, Clone)]
struct ChangedAt {
    span: Span,
    by: Changer,
}

/// What [`Search::solve`] found.
pub(super) struct FoundChanges {
    flows: BTreeMap<ir::SymbolId, Flows>,
    first_changes: BTreeMap<ParamOf, ChangedAt>,
}

/// What a call runs.
enum Called<'e> {
    /// A function value, such as a closure.
    Value,
    /// The variant of an enum, which is no call.
    Variant,
    Functions {
        /// Every function that can run.
        targets: Vec<ir::SymbolId>,
        /// The arguments, with the receiver of a method.
        operands: Vec<&'e ir::Expr>,
    },
}

struct Search<'s, 'a> {
    analysis: &'s Analysis<'a>,
    program: &'s ir::Program,
    checked: &'s TypecheckOutput,
    /// The fields and payloads whose type has a function type with effects, by the type
    /// and the step, with the type parameters.
    with_effects: BTreeMap<(String, String), (Vec<String>, String)>,
    flows: BTreeMap<ir::SymbolId, Flows>,
    first_changes: BTreeMap<ParamOf, ChangedAt>,
    stored_reads: StoredReads,
    /// The functions whose [`Flows`] were read, see [`Search::solve`].
    read: RefCell<BTreeSet<ir::SymbolId>>,
    /// Answers of `can_change`, by the type parameters in scope and the type.
    known: RefCell<HashMap<BTreeSet<String>, HashMap<String, bool>>>,
}

/// The closures of `program` that change what they captured. `program` has what the type
/// checker resolved, and can have errors.
pub fn changing_closures(program: &ir::Program, checked: &TypecheckOutput) -> ChangingClosures {
    let analysis = Analysis::new(program, checked, "", None, None);
    let mut search = Search::new(&analysis, program, checked);
    if !analysis
        .functions
        .values()
        .any(|info| has_closure(info.func))
    {
        return ChangingClosures::new();
    }
    search.solve();
    let mut found = ChangingClosures::new();
    let functions = analysis.functions.values();
    for info in functions.filter(|info| has_closure(info.func)) {
        for change in search.walk(info).changes {
            if let Source::Captured(closure, name) = change.source {
                let span = change.span;
                found
                    .entry(closure)
                    .or_insert(CapturedChange { name, span });
            }
        }
    }
    found
}

/// Whether the closure uses a variable from outside of it.
pub fn captures_a_variable(params: &[ir::ClosureParam], body: &ir::Block) -> bool {
    !free_variables(params, body).is_empty()
}

fn has_closure(func: &ir::Function) -> bool {
    let mut found = false;
    visit_block(&func.body, &mut |expr| {
        found |= matches!(expr.kind, ir::ExprKind::Closure { .. });
    });
    found
}

impl Analysis<'_> {
    /// Finds the maps in parameters that each function changes. The summaries need them
    /// from the start, and [`Analysis::report_changes`] needs the summaries.
    pub(super) fn find_changes(&mut self, program: &ir::Program) -> FoundChanges {
        let mut search = Search::new(self, program, self.checked);
        search.solve();
        let found = FoundChanges {
            flows: search.flows,
            first_changes: search.first_changes,
        };
        let changed = found.flows.iter();
        let changed = changed.filter(|(_, flows)| !flows.changes.is_empty());
        self.changed_maps = changed
            .map(|(symbol, flows)| (*symbol, flows.changes.clone()))
            .collect();
        found
    }

    /// Reports the changes that the signature of their function does not show.
    pub(super) fn report_changes(
        &self,
        program: &ir::Program,
        found: FoundChanges,
    ) -> Vec<Diagnostic> {
        let mut search = Search::new(self, program, self.checked);
        search.flows = found.flows;
        search.first_changes = found.first_changes;
        search.report()
    }
}

impl<'s, 'a> Search<'s, 'a> {
    fn new(
        analysis: &'s Analysis<'a>,
        program: &'s ir::Program,
        checked: &'s TypecheckOutput,
    ) -> Self {
        let mut with_effects = BTreeMap::new();
        for item in &program.items {
            let (name, generics, parts): (_, _, Vec<_>) = match item {
                ir::Item::Struct(def) => {
                    let fields = def.fields.iter();
                    let fields = fields.map(|field| (field.name.clone(), field.ty));
                    (&def.name, &def.generics, fields.collect())
                }
                ir::Item::Enum(def) => {
                    let variants = def.variants.iter();
                    let payloads = variants.filter_map(|variant| {
                        Some((format!("{}.0", variant.name), variant.payload?))
                    });
                    (&def.name, &def.generics, payloads.collect())
                }
                _ => continue,
            };
            for (step, ty) in parts {
                if let Some(ty) = program.types_with_effects.get(&ty) {
                    let part = (generic_names(generics), ty.clone());
                    with_effects.insert((name.clone(), step), part);
                }
            }
        }
        Search {
            analysis,
            program,
            checked,
            with_effects,
            flows: BTreeMap::new(),
            first_changes: BTreeMap::new(),
            stored_reads: StoredReads::new(analysis),
            read: RefCell::default(),
            known: RefCell::default(),
        }
    }

    // ---- types ----

    fn type_with_effects(&self, id: ir::TypeId) -> String {
        let ty = self.program.types_with_effects.get(&id).cloned();
        ty.unwrap_or_else(|| self.analysis.type_of_id(id))
    }

    /// The type of the part `step`, with the effects of function types.
    fn part_with_effects(&self, ty: &str, step: &str) -> Option<String> {
        let expanded = self.analysis.expand(ty);
        let short = short_name(&expanded);
        let declared = self
            .with_effects
            .get(&(short.to_string(), step.to_string()));
        if let Some((generics, ty)) = declared {
            return Some(substitute(ty, generics, &type_args(&expanded)));
        }
        match step.split_once('.') {
            Some((variant, _)) => self.analysis.payload_type(ty, variant),
            None => self.analysis.field_type(ty, step),
        }
    }

    /// Whether `ty` is a function type with the effect `change`.
    fn has_change(&self, ty: &str) -> bool {
        let ty = self.analysis.expand(ty);
        let result = type_args(&ty).pop().unwrap_or_default();
        short_name(&ty) == "Fn" && crate::fn_effects::split_result(&result).1.contains(&CHANGE)
    }

    /// Whether a value of type `ty` can have a part that the walk follows.
    fn can_change(&self, ty: &str, generics: &BTreeSet<String>) -> bool {
        let known = self.known.borrow();
        if let Some(known) = known.get(generics).and_then(|types| types.get(ty)) {
            return *known;
        }
        drop(known);
        let found = self.has_changing_part(ty, generics, &mut Vec::new());
        let mut known = self.known.borrow_mut();
        let types = known.entry(generics.clone()).or_default();
        types.insert(ty.to_string(), found);
        found
    }

    fn has_changing_part(
        &self,
        ty: &str,
        generics: &BTreeSet<String>,
        open: &mut Vec<String>,
    ) -> bool {
        let ty = ty.trim();
        if projection::is_projection(ty) || generics.contains(base_of(ty)) {
            return true;
        }
        let short = short_name(ty);
        let args = type_args(ty);
        let parts = match short {
            "Fn" | "dyn" | "RefMut" => return true,
            _ if CHANGING_TYPES.contains(&short) => return true,
            // The content of a set is a map.
            "Ref" | "Vec" | "Tuple" | "Option" | "Result" => args,
            _ if short != "Set" && self.analysis.category_of_name(short).is_some() => return false,
            _ if open.iter().any(|seen| seen == ty) || open.len() > 24 => return false,
            _ => self.analysis.declared_parts(short, &args),
        };
        open.push(ty.to_string());
        let mut parts = parts.iter();
        let found = parts.any(|part| self.has_changing_part(part, generics, open));
        open.pop();
        found
    }

    // ---- functions ----

    /// What the call `expr` with the resolved function `symbol` runs.
    fn called<'e>(
        &self,
        expr: &'e ir::Expr,
        symbol: Option<ir::SymbolId>,
        is_local: &dyn Fn(&str) -> bool,
        type_of: &dyn Fn(&ir::Expr) -> String,
    ) -> Called<'e> {
        let ir::ExprKind::Call { callee, args, .. } = &expr.kind else {
            return Called::Value;
        };
        let name = callee_name(callee);
        if symbol.is_none() {
            let is_value = match &callee.kind {
                ir::ExprKind::Var(name) => is_local(name),
                ir::ExprKind::FieldAccess { field, .. } if is_dereference(field) => true,
                ir::ExprKind::FieldAccess { base, .. } => {
                    last_segment(base_of(&type_of(callee))) == "Fn"
                        && !is_module_path(base, is_local)
                }
                _ => true,
            };
            if is_value {
                return Called::Value;
            }
            if self.analysis.is_variant(&name) && self.analysis.function_named(&name).is_empty() {
                return Called::Variant;
            }
        }
        let is_method_syntax = matches!(&callee.kind, ir::ExprKind::FieldAccess { base, .. }
            if !is_module_path(base, is_local));
        let declared = self.program.dyn_calls.get(&expr.node).copied();
        let targets = match symbol.or(declared) {
            Some(symbol) => self.analysis.targets_of(symbol),
            None => {
                let first = args.first().map(type_of);
                (self.analysis).named_targets(&name, first.as_deref(), is_method_syntax)
            }
        };
        let params = targets
            .iter()
            .filter_map(|it| self.analysis.functions.get(it));
        let count = params.map(|info| info.func.params.len()).next();
        let mut operands: Vec<&ir::Expr> = Vec::new();
        if let (true, ir::ExprKind::FieldAccess { base, .. }) = (is_method_syntax, &callee.kind) {
            if count.is_none_or(|count| count != args.len()) {
                operands.push(base);
            }
        }
        operands.extend(args);
        Called::Functions { targets, operands }
    }

    fn flows_of(&self, symbol: ir::SymbolId) -> Flows {
        self.read.borrow_mut().insert(symbol);
        self.flows.get(&symbol).cloned().unwrap_or_default()
    }

    fn walk(&self, info: &FnInfo) -> Walked {
        ChangeWalker::new(self, &info.func.generics).run(info.func)
    }

    /// Finds what each function does with its parameters, as
    /// [`Analysis::solve_summaries`] does.
    fn solve(&mut self) {
        let analysis = self.analysis;
        let mut open = Vec::new();
        for (symbol, info) in &analysis.functions {
            let func = info.func;
            if func.is_intrinsic {
                self.flows.insert(*symbol, Flows::of_intrinsic(&func.name));
                continue;
            }
            let generics = generic_names(&func.generics).into_iter().collect();
            let mut params = func.params.iter();
            // The frame of a future owns the arguments.
            let has_flow = !func.is_extern
                && !func.is_async
                && params.any(|param| self.can_change(&analysis.type_of_id(param.ty), &generics));
            if has_flow {
                open.push(*symbol);
            }
        }
        let order = analysis.call_order();
        let mut pending: BTreeSet<_> = open
            .into_iter()
            .map(|symbol| (order.group_of(symbol), symbol))
            .collect();
        let mut readers: BTreeMap<ir::SymbolId, BTreeSet<ir::SymbolId>> = BTreeMap::new();
        while let Some((_, symbol)) = pending.pop_first() {
            let walked = self.walk(&analysis.functions[&symbol]);
            for callee in self.read.take() {
                readers.entry(callee).or_default().insert(symbol);
            }
            for change in walked.changes {
                if let (Source::Param(param), How::Map) = (change.source, change.how) {
                    let at = ChangedAt {
                        span: change.span,
                        by: change.by,
                    };
                    self.first_changes.entry((symbol, param)).or_insert(at);
                }
            }
            if self.flows.entry(symbol).or_default().join(walked.flows) {
                let again = readers.get(&symbol).into_iter().flatten();
                pending.extend(again.map(|reader| (order.group_of(*reader), *reader)));
            }
        }
    }

    // ---- errors ----

    /// The parameters with a change that the signature does not show.
    fn hidden_params(&self) -> BTreeSet<ParamOf> {
        let mut hidden = BTreeSet::new();
        for (symbol, flows) in &self.flows {
            let info = &self.analysis.functions[symbol];
            if info.func.is_intrinsic {
                continue;
            }
            let changes = flows.changes.iter();
            let changes = changes.filter(|(param, path)| !self.is_shown(info, *param, path));
            hidden.extend(changes.map(|(param, _)| (*symbol, *param)));
        }
        hidden
    }

    fn report(&self) -> Vec<Diagnostic> {
        let hidden = self.hidden_params();
        let mut found = BTreeMap::new();
        for (symbol, info) in &self.analysis.functions {
            let func = info.func;
            let has_changes = |flows: &Flows| !flows.changes.is_empty();
            let is_changing = self.flows.get(symbol).is_some_and(has_changes);
            let has_clause = self.program.own_clauses(func).next().is_some()
                || crate::loop_clauses::measure(&func.body).is_some();
            // The error of a default body is in the trait.
            let is_inherited = func.default_method == ir::DefaultMethod::Inherited;
            if func.is_intrinsic || func.is_extern || is_inherited {
                continue;
            }
            let has_reads = self.is_of_program(*symbol) && self.stored_reads.are_in(func);
            if !is_changing && !has_clause && !has_reads && !has_closure_or_loop(func) {
                continue;
            }
            let walked = self.walk(info);
            let file = &info.file;
            if has_reads {
                for warning in self.lost_changes(info, &walked) {
                    let place = (file.clone(), warning.spans[0].start);
                    found.insert((place, warning.message.clone()), warning);
                }
            }
            let mut params = BTreeSet::new();
            for change in walked.changes {
                let place = (file.clone(), change.span.start);
                let error = match &change.source {
                    Source::Param(param) if change.how == How::Map => {
                        if self.is_shown(info, *param, &change.path) || !params.insert(*param) {
                            continue;
                        }
                        let error = self.hidden_change(info, *param, &change);
                        repair::with_fix(error, self, &hidden, (*symbol, *param))
                    }
                    Source::ClosureParam(closure, param) if change.how == How::Map => {
                        let Some(error) = self.hidden_in_closure(info, *closure, *param, &change)
                        else {
                            continue;
                        };
                        error
                    }
                    Source::OutsideOfClause(name) if change.how != How::Written => {
                        self.change_in_clause(file, name, &change)
                    }
                    _ => continue,
                };
                let key = (place, error.message.clone());
                found.entry(key).or_insert(error);
            }
        }
        found.extend(self.report_invariants());
        found.into_values().collect()
    }

    fn report_invariants(&self) -> BTreeMap<((String, usize), String), Diagnostic> {
        let mut found = BTreeMap::new();
        for (index, item) in self.program.items.iter().enumerate() {
            let ir::Item::Struct(def) = item else {
                continue;
            };
            let Some(clause) = &def.invariant else {
                continue;
            };
            let file = self.analysis.files_of_items[&index].clone();
            let walked = ChangeWalker::new(self, &def.generics).run_invariant(clause, &def.fields);
            for change in walked.changes {
                if let Source::OutsideOfClause(name) = &change.source {
                    let error = self.change_in_clause(&file, name, &change);
                    let place = (file.clone(), change.span.start);
                    found.entry((place, error.message.clone())).or_insert(error);
                }
            }
        }
        found
    }

    /// Whether the way to a part of a value of type `ty` goes through references, and all
    /// of them are `RefMut`.
    fn is_lent_mutable(&self, ty: &str, path: &[String]) -> bool {
        let mut ty = ty.to_string();
        let mut is_mutable = false;
        for step in path {
            if step == REFERENCE_FIELD {
                if short_name(&self.analysis.expand(&ty)) != "RefMut" {
                    return false;
                }
                is_mutable = true;
            }
            ty = self.part_with_effects(&ty, step).unwrap_or_default();
        }
        is_mutable
    }

    /// Whether the caller can see that the part `path` of the parameter changes, or has no
    /// use of it any more.
    fn is_shown(&self, info: &FnInfo, param: usize, path: &[String]) -> bool {
        let func = info.func;
        let summary = self.analysis.summaries.get(&func.symbol);
        let declared = &func.params[param];
        if declared.mutable_receiver
            || func.is_async
            || info.drops
            || summary.is_some_and(|summary| summary.takes(param))
            || self.is_lent_mutable(&self.type_with_effects(declared.ty), path)
        {
            return true;
        }
        let overlaps =
            |returned: &[String]| returned.starts_with(path) || path.starts_with(returned);
        let of_summary = summary.and_then(|summary| summary.returned.get(&param));
        let results = self.flows.get(&func.symbol).map(|flows| &flows.results);
        of_summary.into_iter().flatten().any(|it| overlaps(it))
            || results
                .into_iter()
                .flatten()
                .any(|(_, of, it)| *of == param && overlaps(it))
    }

    fn hidden_change(&self, info: &FnInfo, param: usize, change: &Change) -> Diagnostic {
        let func = info.func;
        let function = &func.name;
        let declared = &func.params[param];
        let name = &declared.name;
        let ty = self.type_with_effects(declared.ty);
        let part = self.part_text(name, &ty, &change.path);
        let what = match &part == name {
            true => format!("its parameter '{name}'"),
            false => format!("the part '{part}' of its parameter '{name}'"),
        };
        let message = format!("'{function}' changes {what}, and its signature does not say so");
        let mut error = Diagnostic::error("E1378", message, &info.file, change.span);
        if let Some(label) = self.label_of(&change.by) {
            error.spans[0].label = Some(shown_string(label));
        }
        self.note_changers(&mut error, &change.by);
        let lent = self.analysis.expand(&ty);
        let value = match short_name(&lent) {
            "Ref" => type_args(&lent).pop().unwrap_or(ty),
            _ => ty,
        };
        let shown = crate::formatter::format_type_repr(&value);
        if name == "self" && function.contains("::") {
            error = error.with_help(
                "when the caller should see the change, take `&mut self`; the variable at the call then needs `let mut`",
            );
            if self.is_called_with_dyn(func.symbol) {
                error = error.with_help(
                    "a trait for `dyn` values cannot have `&mut self`: keep the map in a `Mutex`, or give the caller a type parameter with the trait as its bound",
                );
            }
        } else {
            let before = if param > 0 { ".., " } else { "" };
            let after = if param + 1 < func.params.len() {
                ", .."
            } else {
                ""
            };
            let called = method_name(function);
            error = error.with_help(format!(
                "when the caller should see the change, write `{name}: RefMut[{shown}]` and call `{called}({before}&mut {name}{after})`"
            ));
        }
        let result = self.analysis.type_of_id(func.ret_type);
        let result = match result.as_str() {
            "()" => shown,
            _ => format!("({shown}, {})", crate::formatter::format_type_repr(&result)),
        };
        error.with_help(format!("or return the changed value: `-> {result}`"))
    }

    fn is_called_with_dyn(&self, method: ir::SymbolId) -> bool {
        let mut called = self.program.dyn_calls.values();
        called.any(|declared| self.analysis.targets_of(*declared).contains(&method))
    }

    /// A call takes over the arguments of a closure, but not what they refer to.
    fn hidden_in_closure(
        &self,
        info: &FnInfo,
        closure: ir::NodeId,
        param: usize,
        change: &Change,
    ) -> Option<Diagnostic> {
        let mut found = None;
        visit_block(&info.func.body, &mut |expr| match &expr.kind {
            ir::ExprKind::Closure { params, .. } if expr.node == closure => {
                found = params.get(param).cloned();
            }
            _ => {}
        });
        let param = found?;
        let ty = self.type_with_effects(param.ty?);
        let is_lent = change.path.iter().any(|step| step == REFERENCE_FIELD);
        if !is_lent || self.is_lent_mutable(&ty, &change.path) {
            return None;
        }
        let name = &param.name;
        let message =
            format!("this closure changes its parameter '{name}', and its type does not say so");
        let mut error = Diagnostic::error("E1378", message, &info.file, change.span);
        if let Some(label) = self.label_of(&change.by) {
            error.spans[0].label = Some(shown_string(label));
        }
        self.note_changers(&mut error, &change.by);
        let lent = type_args(&self.analysis.expand(&ty)).pop()?;
        let lent = crate::formatter::format_type_repr(&lent);
        Some(error.with_help(format!(
            "when the caller should see the change, write `{name}: RefMut[{lent}]` and lend the value with `&mut`"
        )))
    }

    /// `E2002`: a contract runs at each call, but not when the verifier proves it.
    fn change_in_clause(&self, file: &str, name: &str, change: &Change) -> Diagnostic {
        let by = &change.by;
        let what = match change.how {
            How::Called => format!(
                "a call of '{}' can change what the function captured",
                by.name
            ),
            _ => format!("'{}' changes '{name}'", by.name),
        };
        let message = format!("contracts must be pure: {what}");
        let mut error = Diagnostic::error("E2002", message, file, change.span);
        self.note_changers(&mut error, by);
        error.with_help("a contract only reads: call a function here that changes nothing")
    }

    /// `shop.stock` for the way `path` from the parameter `name` of type `ty`.
    fn part_text(&self, name: &str, ty: &str, path: &[String]) -> String {
        let mut ty = ty.to_string();
        let mut steps = Vec::new();
        for step in path {
            let expanded = self.analysis.expand(&ty);
            if matches!(short_name(&expanded), "Set" | "Map") {
                break;
            }
            let Some(part) = self.part_with_effects(&ty, step) else {
                break;
            };
            // A step into a payload or through a reference has no text of its own.
            if !step.contains('.') && !is_dereference(step) {
                steps.push(step.clone());
            }
            ty = part;
        }
        render_place(name, &steps)
    }

    /// What the function changes with this parameter, in words.
    fn what(&self, (function, param): ParamOf) -> String {
        let func = self.analysis.functions[&function].func;
        let declared = &func.params[param];
        let mut ty = self.analysis.expand(&self.analysis.type_of_id(declared.ty));
        if self.analysis.is_reference(&ty) {
            ty = type_args(&ty).pop().unwrap_or_default();
        }
        match short_name(&ty) {
            "Map" => "the map".to_string(),
            "Set" => "the set".to_string(),
            _ if declared.name == "self" => "its receiver".to_string(),
            _ => format!("its argument '{}'", declared.name),
        }
    }

    fn label_of(&self, by: &Changer) -> Option<String> {
        let param = by.param?;
        Some(format!("'{}' changes {} here", by.name, self.what(param)))
    }

    /// Whether the program can change the function.
    fn is_of_program(&self, function: ir::SymbolId) -> bool {
        let info = &self.analysis.functions[&function];
        let module = info.module.as_deref();
        !info.func.is_intrinsic
            && !module.is_some_and(|module| module == "std" || module.starts_with("std."))
    }

    /// Shows where the called function makes the change, when that is a function of the
    /// program.
    fn note_changers(&self, error: &mut Diagnostic, by: &Changer) {
        let next_of = |param: ParamOf| {
            let at = self.first_changes.get(&param);
            at.filter(|_| self.is_of_program(param.0))
        };
        let Some((first, at)) = by.param.and_then(|param| Some((param, next_of(param)?))) else {
            return;
        };
        // The change in the called function was there before, so this comes to an end.
        let mut last = first;
        while let Some(next) = next_of(last).and_then(|at| at.by.param) {
            if next_of(next).is_none() || next == last {
                break;
            }
            last = next;
        }
        let info = &self.analysis.functions[&first.0];
        let function = &info.func.name;
        let param = &info.func.params[first.1].name;
        let label = match last == first {
            true => format!("'{function}' changes '{param}' here, with '{}'", at.by.name),
            false => {
                let next = &at.by.name;
                let last = &self.analysis.functions[&last.0].func.name;
                match next == method_name(last) {
                    true => format!("'{function}' passes '{param}' to '{next}' here, which changes it"),
                    false => format!("'{function}' passes '{param}' to '{next}' here, and the last function of these calls, '{last}', changes it"),
                }
            }
        };
        Walker::note(Some(error), &info.file, at.span, label);
    }
}

/// Whether the function has a closure, or a loop that can have clauses.
fn has_closure_or_loop(func: &ir::Function) -> bool {
    let mut found = false;
    visit_block(&func.body, &mut |expr| {
        found |= match &expr.kind {
            ir::ExprKind::Closure { .. } => true,
            ir::ExprKind::While { cond, body, .. } => {
                !crate::loop_clauses::condition(cond).0.is_empty()
                    || crate::loop_clauses::measure(body).is_some()
            }
            ir::ExprKind::Loop { body, .. } => crate::loop_clauses::measure(body).is_some(),
            _ => false,
        };
    });
    found
}
