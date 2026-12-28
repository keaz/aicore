//! The effects of `drop` methods.
//!
//! A value with a written `drop` method runs it when its owner lets it go: at the end
//! of a scope, at an assignment that replaces it, or after the statement that made it.
//! No code there names the method, so the type checker cannot see that it runs. This
//! pass finds these places and says which effects they have, and the checker counts
//! them like the effects of a call (`src/typecheck/drop_effects.rs`).
//!
//! It walks each function with what [`check`] found out: the expressions that move a
//! value away, and the parameters that a function takes over. A place counts when the
//! value *can* be there, so a value that only one path gives away counts for the other.
//!
//! - The parts of a value count too: a field, a payload, an element, and what a box, a
//!   map, a lock or the receiver of a channel has inside.
//! - A generic function does not know what it lets go. Its [`Ends`] have the type
//!   parameters, and a call counts what they stand for there.
//! - What a closure captured goes away with the closure, wherever that is. So the
//!   effects belong to the closure, and its type shows them.
//! - A `dyn` value hides its type. A method of the trait has to declare the effects
//!   (`E2018`).
//! - A panic runs `drop` methods as well. It can happen nearly everywhere, so these
//!   runs do not count, and neither does the closing of a handle of `std`.
//! - A contract is pure, so no such method can run in a clause (`contracts`).

mod circles;
mod contracts;

use super::*;
use crate::loop_clauses;
use contracts::Invariant;

pub use circles::check_drop_circles;

/// The struct that `next` of an iterator returns.
const ITERATOR_STEP: &str = "IterStep";

/// The field of [`ITERATOR_STEP`] with the iterator for the next items.
const ITERATOR: &str = "iter";

/// The name of a value that waits for the operands after it.
const WAITING: &str = "<waiting>";

/// The function that runs `drop` for a value that the runtime keeps by a number.
const DROP_PAYLOAD: &str = "aic_conc_payload_drop_intrinsic";

/// The intrinsics that let values of their type parameters go.
const ENDING: &[&str] = &[
    "aic_conc_cancel_value_intrinsic",
    "aic_conc_send_value_intrinsic",
    "aic_conc_tl_set_intrinsic",
    "aic_map_clear_intrinsic",
    "aic_map_close_intrinsic",
    "aic_map_insert_intrinsic",
    "aic_map_put_back_intrinsic",
    "aic_map_remove_intrinsic",
    "aic_map_take_intrinsic",
    "aic_vec_clear_intrinsic",
    "aic_vec_insert_intrinsic",
    "aic_vec_pop_intrinsic",
    "aic_vec_remove_at_intrinsic",
    "aic_vec_set_intrinsic",
];

/// Where `drop` methods with effects run.
#[derive(Debug, Clone, Default)]
pub struct DropEffects {
    pub functions: BTreeMap<ir::SymbolId, Vec<DropPoint>>,
    /// The ones in the body of a closure, and what the closure captured.
    pub closures: BTreeMap<ir::NodeId, Vec<DropPoint>>,
    /// The functions with `closures`.
    pub around_closures: BTreeMap<ir::SymbolId, Vec<ir::NodeId>>,
    /// What a function lets go that the program uses as a value. It owns its arguments
    /// then, also the ones that it only reads.
    pub values: BTreeMap<ir::SymbolId, Vec<DropPoint>>,
    /// Values that a `dyn` value hides (`E2018`), and the ones that go away in a contract
    /// (`E2002`).
    pub diagnostics: Vec<Diagnostic>,
}

impl DropEffects {
    pub fn is_empty(&self) -> bool {
        self.functions.is_empty() && self.closures.is_empty() && self.values.is_empty()
    }

    /// A clause of a trait method is in the contract of each `impl` too.
    fn add_diagnostics(&mut self, found: BTreeMap<(usize, String), Diagnostic>) {
        for diagnostic in found.into_values() {
            if !self.diagnostics.contains(&diagnostic) {
                self.diagnostics.push(diagnostic);
            }
        }
    }
}

/// A place where a `drop` method runs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DropPoint {
    pub span: Span,
    pub ending: Ending,
    /// The type with the method.
    pub ty: String,
    pub method: ir::SymbolId,
    /// The name of the method, `Lease::drop`.
    pub name: String,
    pub effects: BTreeSet<String>,
    /// The clause of the method.
    pub capabilities: BTreeSet<String>,
}

/// What goes away.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ending {
    /// A variable, at the end of its scope.
    Variable(String),
    /// What is left of a variable after some of its parts moved.
    RestOf(String),
    /// The old value of a place that gets a new one.
    Replaced(String),
    /// The item of a `for` loop, or the items after a `break`.
    LoopItems,
    /// A value that nothing keeps.
    Unnamed,
    /// A finished operand, when a later one leaves the expression: `f(open(), read()?)`.
    EarlyExit,
    /// A value that the called function lets go.
    InCall(String),
    /// A value that a clause of the called function lets go, or the invariant of a struct.
    InContract(String),
    /// A variable that the closure captured.
    Captured(String),
    /// An argument of the function with this name, which the program uses as a value.
    Argument(String),
}

impl Ending {
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::Variable(name) => format!("'{name}' goes away"),
            Self::RestOf(name) => format!("the rest of '{name}' goes away"),
            Self::Replaced(place) => format!("the old value of '{place}' goes away"),
            Self::LoopItems => "the items of the loop go away".to_string(),
            Self::Unnamed => "a value that nothing keeps goes away".to_string(),
            Self::EarlyExit => {
                "a value goes away when an operand after it leaves early".to_string()
            }
            Self::InCall(callee) => format!("'{callee}' lets a value go"),
            Self::InContract(name) => format!("'{name}' runs a contract that lets a value go"),
            Self::Captured(name) => format!("the captured '{name}' goes away"),
            Self::Argument(name) => format!("the argument of '{name}' goes away"),
        }
    }
}

/// Whether a `drop` method of the program has effects. Without one there is nothing to
/// find.
pub fn has_drop_with_effects(program: &ir::Program) -> bool {
    program.items.iter().any(|item| {
        matches!(item, ir::Item::Impl(def)
            if last_segment(&def.trait_name) == "Drop"
                && def.methods.iter().any(|method| !method.effects.is_empty()))
    })
}

/// Finds the places where `drop` methods with effects run. `program` must have the
/// result of [`check`]. A function with one of the `errors` is left out, because its
/// types or moves can be wrong.
pub fn drop_effects(
    program: &ir::Program,
    checked: &TypecheckOutput,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
    errors: &[&Diagnostic],
) -> DropEffects {
    let analysis = Analysis::new(program, checked, file, item_modules, module_files);
    let mut search = Search::new(&analysis, program, |method| !method.effects.is_empty());
    search.invariants = contracts::invariants(program, file, item_modules, module_files);
    search.solve();
    let mut found = DropEffects::default();
    for symbol in &search.followed {
        let info = &analysis.functions[symbol];
        if errors
            .iter()
            .any(|error| is_about(error, &info.file, info.func.span))
        {
            continue;
        }
        let walked = search.walk(info);
        // Only the condition is in `Port::try_new`, which nobody can give a clause. The
        // error of the condition has the place.
        let is_try_new = crate::ir_builder::is_generated_try_new(info.func, program);
        if !walked.points.is_empty() && !is_try_new {
            found.functions.insert(*symbol, listed(walked.points));
        }
        if !walked.closures.is_empty() {
            let closures = walked.closures.keys().copied().collect();
            found.around_closures.insert(*symbol, closures);
        }
        for (closure, points) in walked.closures {
            found.closures.insert(closure, listed(points));
        }
        found.add_diagnostics(walked.diagnostics);
    }
    for invariant in search.invariants.values() {
        if errors
            .iter()
            .any(|error| is_about(error, &invariant.file, invariant.span))
        {
            continue;
        }
        let walked = search.walk_invariant(invariant);
        for (closure, points) in walked.closures {
            found.closures.insert(closure, listed(points));
        }
        found.add_diagnostics(walked.diagnostics);
    }
    let used_as_values: BTreeSet<_> = checked.value_symbols.values().collect();
    for symbol in used_as_values {
        let info = analysis.functions.get(symbol);
        let points = info.map(|info| search.points_of_arguments(info));
        if let Some(points) = points.filter(|points| !points.is_empty()) {
            found.values.insert(*symbol, listed(points));
        }
    }
    found
}

fn listed(points: BTreeSet<DropPoint>) -> Vec<DropPoint> {
    points.into_iter().collect()
}

/// Whether `error` is in the item at `span` and makes its analysis unreliable. Missing
/// effects do not.
fn is_about(error: &Diagnostic, file: &str, span: Span) -> bool {
    let only_effects = matches!(
        error.code.as_str(),
        "E2001" | "E2009" | "E2012" | "E2013" | "E2014" | "E2015" | "E2016" | "E2017"
    );
    !only_effects
        && matches!(error.severity, crate::diagnostics::Severity::Error)
        && error
            .spans
            .first()
            .is_some_and(|at| at.file == file && span.start <= at.start && at.end <= span.end)
}

/// What lets a value of a type go: the `drop` methods with effects that run, and the
/// type parameters and associated types whose values go away with it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Facts {
    methods: BTreeSet<ir::SymbolId>,
    params: BTreeSet<String>,
}

impl Facts {
    fn is_empty(&self) -> bool {
        self.methods.is_empty() && self.params.is_empty()
    }

    fn join(&mut self, other: Facts) {
        self.methods.extend(other.methods);
        self.params.extend(other.params);
    }
}

/// What a generic function does with values of its type parameters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Ends {
    /// The type parameters, and their associated types, whose values the function can let
    /// go.
    params: BTreeSet<String>,
    /// The ones that are iterators whose `next` had no item, when the function lets them
    /// go. Such an iterator can be empty.
    finished: BTreeSet<String>,
    /// The ones that a method behind a bound lets go, with the types whose method does.
    in_methods: BTreeMap<String, BTreeSet<String>>,
    /// The `dyn` types that values of a type parameter turn into.
    boxed: BTreeMap<String, BTreeSet<String>>,
    /// The function lets go of a value that it knows by a number only.
    payload: bool,
}

impl Ends {
    fn is_empty(&self) -> bool {
        *self == Ends::default()
    }

    /// Whether there is something new in `other`.
    fn join(&mut self, other: &Ends) -> bool {
        let before = self.clone();
        self.params.extend(other.params.iter().cloned());
        self.finished.extend(other.finished.iter().cloned());
        for (param, types) in &other.in_methods {
            let known = self.in_methods.entry(param.clone()).or_default();
            known.extend(types.iter().cloned());
        }
        for (param, dyns) in &other.boxed {
            let known = self.boxed.entry(param.clone()).or_default();
            known.extend(dyns.iter().cloned());
        }
        self.payload |= other.payload;
        *self != before
    }
}

struct DropMethod {
    symbol: ir::SymbolId,
    /// The type arguments of the type, and the type parameters of the `impl`.
    args: Vec<String>,
    params: BTreeSet<String>,
}

/// The methods of a trait and of its supertraits.
#[derive(Clone, Default)]
pub(super) struct TraitMethods {
    pub(super) symbols: BTreeMap<String, BTreeSet<ir::SymbolId>>,
    effects: BTreeSet<String>,
}

struct Search<'a> {
    analysis: &'a Analysis<'a>,
    program: &'a ir::Program,
    /// The `drop` methods that the search is for, by the name of the type.
    drops: BTreeMap<String, Vec<DropMethod>>,
    /// The ones that the end of a `dyn` value or a closure can run, by the name of the
    /// trait or `Fn`. For effects it is empty, because the type shows them.
    hidden: BTreeMap<String, BTreeSet<ir::SymbolId>>,
    followed: Vec<ir::SymbolId>,
    ends: BTreeMap<ir::SymbolId, Ends>,
    /// What the clauses of a function do.
    contract_ends: BTreeMap<ir::SymbolId, Ends>,
    /// The structs with an invariant, by name, and what the invariants of generic ones do.
    invariants: BTreeMap<String, Invariant>,
    invariant_ends: BTreeMap<String, Ends>,
    known_facts: RefCell<HashMap<BTreeSet<String>, HashMap<String, Facts>>>,
}

/// Finds the functions with a value that can have such a `drop` method. It looks at the
/// names in the types only, so it finds some functions without one too.
struct TypesWithDrops<'s> {
    search: &'s Search<'s>,
    names: BTreeSet<&'s str>,
    /// Whether every type can have one, because of an `impl` for all types.
    all: bool,
    known: RefCell<HashMap<&'s str, bool>>,
}

impl<'s> TypesWithDrops<'s> {
    fn new(search: &'s Search<'s>) -> Self {
        let analysis = search.analysis;
        let mut types = Self {
            search,
            names: search
                .drops
                .keys()
                .chain(search.hidden.keys())
                .map(String::as_str)
                .collect(),
            all: false,
            known: RefCell::default(),
        };
        // A type with one of the other types inside, or behind another name.
        let mut others: Vec<(Vec<&str>, Vec<&str>)> = Vec::new();
        for (name, defs) in &analysis.structs {
            let fields = defs.iter().flat_map(|def| &def.fields);
            others.push((vec![name], fields.map(|(_, ty)| ty.as_str()).collect()));
        }
        for (name, defs) in &analysis.enums {
            let variants = defs.iter().flat_map(|def| &def.variants);
            let payloads = variants.filter_map(|(_, ty)| ty.as_deref());
            others.push((vec![name], payloads.collect()));
        }
        for (name, (_, target)) in &analysis.checked.type_aliases {
            others.push((vec![last_segment(name)], vec![target]));
        }
        for item in &search.program.items {
            let ir::Item::Impl(def) = item else {
                continue;
            };
            let text = |ty: &ir::TypeId| analysis.types.get(ty).map_or("", String::as_str);
            let types = def.types.iter().filter_map(|it| it.ty.as_ref());
            let types = types.map(text).collect::<Vec<_>>();
            if types.is_empty() {
                continue;
            }
            let heads = def.trait_args.iter().chain(&def.target);
            let heads = heads.map(|ty| last_segment(base_of(text(ty))));
            others.push((heads.collect(), types));
        }
        loop {
            let before = others.len();
            others.retain(|(names, inside)| {
                let has_one = inside.iter().any(|ty| types.is_named_in(ty));
                if has_one {
                    types.names.extend(names);
                }
                !has_one
            });
            if others.len() == before {
                break;
            }
        }
        let params = search.program.items.iter().filter_map(|item| match item {
            ir::Item::Impl(def) if !def.types.is_empty() => Some(&def.generics),
            _ => None,
        });
        let mut params = params.flatten();
        types.all = params.any(|param| types.names.contains(param.name.as_str()));
        types
    }

    fn is_named_in(&self, ty: &str) -> bool {
        let mut names = ty.split(|it: char| !it.is_alphanumeric() && it != '_');
        self.all || names.any(|name| self.names.contains(name))
    }

    fn is_in(&self, ty: &'s str) -> bool {
        let mut known = self.known.borrow_mut();
        *known.entry(ty).or_insert_with(|| self.is_named_in(ty))
    }

    fn are_in(&self, info: &FnInfo<'s>) -> bool {
        let analysis = self.search.analysis;
        if info.func.is_intrinsic || info.func.is_extern {
            return false;
        }
        let mut params = info.func.params.iter();
        let mut found = params.any(|param| {
            let ty = analysis.types.get(&param.ty);
            ty.is_some_and(|ty| self.is_in(ty))
        });
        if !found {
            let mut look = |expr: &ir::Expr| found = found || self.is_type_of(expr);
            visit_block(&info.func.body, &mut look);
            for clause in info.func.requires.iter().chain(&info.func.ensures) {
                visit_expr(clause, &mut look);
            }
        }
        found
    }

    fn is_type_of(&self, expr: &ir::Expr) -> bool {
        let checked = self.search.analysis.checked;
        // `load::[Lease]()` makes one, and nothing else in the text says so.
        let call = checked.call_type_args.get(&expr.node).into_iter();
        let args = call.flat_map(|it| it.own.iter().chain(&it.types).chain(&it.of_method));
        let types = checked.expr_types.get(&expr.node).into_iter();
        types.chain(args).any(|ty| self.is_in(ty))
    }
}

impl<'a> Search<'a> {
    fn new(
        analysis: &'a Analysis<'a>,
        program: &'a ir::Program,
        is_wanted: impl Fn(&ir::Function) -> bool,
    ) -> Self {
        let mut drops: BTreeMap<String, Vec<DropMethod>> = BTreeMap::new();
        for info in analysis.functions.values().filter(|info| info.drops) {
            let Some(own) = info.func.params.first() else {
                continue;
            };
            if !is_wanted(info.func) {
                continue;
            }
            let ty = analysis.expand(&analysis.type_of_id(own.ty));
            let methods = drops.entry(last_segment(base_of(&ty)).to_string());
            methods.or_default().push(DropMethod {
                symbol: info.func.symbol,
                args: type_args(&ty),
                params: generic_names(&info.func.generics).into_iter().collect(),
            });
        }
        Search {
            analysis,
            program,
            drops,
            hidden: BTreeMap::new(),
            followed: Vec::new(),
            ends: BTreeMap::new(),
            contract_ends: BTreeMap::new(),
            invariants: BTreeMap::new(),
            invariant_ends: BTreeMap::new(),
            known_facts: RefCell::default(),
        }
    }

    /// Finds the functions to follow, and the [`Ends`] of the generic ones that they reach.
    /// A generic function is walked again until nothing changes, which happens because
    /// `Ends` only grow.
    fn solve(&mut self) {
        let (followed, invariants) = {
            let types = TypesWithDrops::new(self);
            let functions = self.analysis.functions.iter();
            let functions = functions.filter(|(_, info)| types.are_in(info));
            let invariants = self
                .invariants
                .iter()
                .filter(|(_, it)| types.are_in_clause(it));
            let invariants: BTreeSet<_> = invariants.map(|(name, _)| name.clone()).collect();
            (functions.map(|(symbol, _)| *symbol).collect(), invariants)
        };
        self.followed = followed;
        self.invariants.retain(|name, _| invariants.contains(name));
        let order = self.analysis.call_order();
        let mut open = Vec::new();
        let mut reached = BTreeSet::new();
        let mut next = self.followed.clone();
        for invariant in self.invariants.values() {
            next.extend(self.callees_in(&invariant.clause));
        }
        while let Some(symbol) = next.pop() {
            let info = self.analysis.functions.get(&symbol);
            let Some(info) = info.filter(|_| reached.insert(symbol)) else {
                continue;
            };
            if info.func.is_intrinsic {
                let mut ends = Ends {
                    payload: info.func.name == DROP_PAYLOAD,
                    ..Ends::default()
                };
                if ENDING.contains(&info.func.name.as_str()) {
                    ends.params.extend(generic_names(&info.func.generics));
                }
                self.ends.insert(symbol, ends);
            } else if !info.func.generics.is_empty() || calls_payload_drop(info.func) {
                open.push(symbol);
            }
            next.extend(order.callees.get(&symbol).into_iter().flatten());
            for clause in info.func.requires.iter().chain(&info.func.ensures) {
                next.extend(self.callees_in(clause));
            }
        }
        open.sort_by_key(|symbol| (order.group_of(*symbol), *symbol));
        loop {
            let mut is_new = false;
            for symbol in &open {
                let found = self.walk(&self.analysis.functions[symbol]);
                is_new |= self.ends.entry(*symbol).or_default().join(&found.ends);
                let ends = self.contract_ends.entry(*symbol).or_default();
                is_new |= ends.join(&found.contract_ends);
            }
            is_new |= self.solve_invariants();
            if !is_new {
                break;
            }
        }
    }

    /// What goes away after a call of `info` through a function value: the arguments that
    /// the function neither takes over nor returns. A generic function is no value.
    fn points_of_arguments(&self, info: &FnInfo) -> BTreeSet<DropPoint> {
        let func = info.func;
        let mut points = BTreeSet::new();
        if !func.generics.is_empty() || func.is_async || info.drops {
            return points;
        }
        let summary = self.program.ownership.functions.get(&func.symbol);
        for (index, param) in func.params.iter().enumerate() {
            if param.mutable_receiver || summary.is_some_and(|it| it.takes(index)) {
                continue;
            }
            let returned = summary.and_then(|it| it.returned.get(&index));
            let returned: Vec<_> = returned.into_iter().flatten().map(Vec::as_slice).collect();
            let ty = self.analysis.type_of_id(param.ty);
            let facts = self.remains(&ty, &returned, &BTreeSet::new());
            let ending = Ending::Argument(func.name.clone());
            points.extend(self.points(param.span, &ending, &facts));
        }
        points
    }

    fn points(&self, span: Span, ending: &Ending, facts: &Facts) -> Vec<DropPoint> {
        let methods = facts.methods.iter();
        let points = methods.map(|symbol| {
            let method = self.analysis.functions[symbol].func;
            let ty = method.params.first().map(|own| own.ty);
            DropPoint {
                span,
                ending: ending.clone(),
                ty: ty.map_or_else(String::new, |ty| self.analysis.type_of_id(ty)),
                method: *symbol,
                name: method.name.clone(),
                effects: method.effects.iter().cloned().collect(),
                capabilities: method.capabilities.iter().cloned().collect(),
            }
        });
        points.collect()
    }

    fn walk(&self, info: &'a FnInfo<'a>) -> Walked {
        let mut walker = DropWalker::new(self, &info.func.generics, &info.file);
        walker.run(info);
        walker.run_contract(info);
        walker.found
    }

    fn facts(&self, ty: &str, generics: &BTreeSet<String>) -> Facts {
        let known = self.known_facts.borrow();
        if let Some(facts) = known.get(generics).and_then(|types| types.get(ty)) {
            return facts.clone();
        }
        drop(known);
        let facts = self.facts_at(ty, generics, &mut Vec::new());
        let mut known = self.known_facts.borrow_mut();
        let types = known.entry(generics.clone()).or_default();
        types.insert(ty.to_string(), facts.clone());
        facts
    }

    fn facts_at(&self, ty: &str, generics: &BTreeSet<String>, open: &mut Vec<String>) -> Facts {
        let ty = self.analysis.expand(ty);
        let base = base_of(&ty);
        let open_type = match generics.contains(base) {
            true => Some(base),
            false => projection::is_projection(&ty).then_some(ty.as_str()),
        };
        if let Some(open_type) = open_type {
            return Facts {
                params: BTreeSet::from([open_type.to_string()]),
                ..Facts::default()
            };
        }
        if let name @ ("Fn" | "dyn") = short_name(&ty) {
            let of_trait = ty.strip_prefix("dyn ").map(|it| last_segment(base_of(it)));
            let methods = self.hidden.get(of_trait.unwrap_or(name)).cloned();
            return Facts {
                methods: methods.unwrap_or_default(),
                ..Facts::default()
            };
        }
        // The end of a guard gives the value back to its lock, and the end of a sender
        // leaves the values to the receiver.
        if matches!(short_name(&ty), "Ref" | "RefMut" | "MutexGuard" | "Sender")
            || open.contains(&ty)
            || open.len() > 24
        {
            return Facts::default();
        }
        let mut facts = self.own_facts(&ty, generics);
        open.push(ty.clone());
        for (_, part) in self.parts(&ty) {
            facts.join(self.facts_at(&part, generics, open));
        }
        open.pop();
        facts
    }

    /// The `drop` methods of the type itself. `impl Drop[Lease[Int]]` does not say whether
    /// a `Lease[T]` has one, so the caller decides, as for a `T`.
    fn own_facts(&self, ty: &str, generics: &BTreeSet<String>) -> Facts {
        let args = type_args(ty);
        let is_for = |method: &DropMethod, generics: &BTreeSet<String>| {
            let mut found = BTreeMap::new();
            let target = (&method.args, &method.params);
            let analysis = self.analysis;
            analysis.args_match(target.0, target.1, &mut found, &args, generics)
        };
        let mut facts = Facts::default();
        let methods = self.drops.get(last_segment(base_of(ty)));
        for method in methods.into_iter().flatten() {
            if is_for(method, &BTreeSet::new()) {
                facts.methods.insert(method.symbol);
            } else if is_for(method, generics) {
                facts.params.insert(ty.to_string());
            }
        }
        facts
    }

    /// The parts of a value with the steps to them. `ty` is no alias.
    fn parts(&self, ty: &str) -> Vec<(String, String)> {
        let args = type_args(ty);
        let short = short_name(ty);
        let named = |names: &[&str]| -> Vec<(String, String)> {
            let names = names.iter().map(|name| name.to_string());
            names.zip(args.iter().cloned()).collect()
        };
        match short {
            "Tuple" => {
                let steps = (0..args.len()).map(|index| index.to_string());
                return steps.zip(args.iter().cloned()).collect();
            }
            "Vec" => return named(&[ELEMENT_STEP]),
            "Option" => return named(&["Some.0"]),
            "Result" => return named(&["Ok.0", "Err.0"]),
            _ => {}
        }
        // What a handle holds is not in its fields.
        if matches!(
            self.analysis.category_of_name(short),
            Some(ValueCategory::Unique | ValueCategory::Data)
        ) {
            return args
                .into_iter()
                .map(|arg| ("<>".to_string(), arg))
                .collect();
        }
        let mut parts = Vec::new();
        for def in self.analysis.structs.get(short).into_iter().flatten() {
            let fields = def.fields.iter();
            parts.extend(fields.map(|(name, field)| {
                (
                    name.clone(),
                    self.analysis.substitute(field, &def.generics, &args),
                )
            }));
        }
        for def in self.analysis.enums.get(short).into_iter().flatten() {
            for (name, payload) in &def.variants {
                if let Some(payload) = payload {
                    let payload = self.analysis.substitute(payload, &def.generics, &args);
                    parts.push((format!("{name}.0"), payload));
                }
            }
        }
        parts
    }

    /// What goes away with a value of type `ty` whose parts `gone` are not there.
    fn remains(&self, ty: &str, gone: &[&[String]], generics: &BTreeSet<String>) -> Facts {
        if gone.iter().any(|path| path.is_empty()) {
            return Facts::default();
        }
        if gone.is_empty() {
            return self.facts(ty, generics);
        }
        let ty = self.analysis.expand(ty);
        let mut facts = self.own_facts(&ty, generics);
        for (step, part) in self.parts(&ty) {
            let inside = gone
                .iter()
                .filter(|path| path[0] == step && step != ELEMENT_STEP);
            let inside: Vec<_> = inside.map(|path| &path[1..]).collect();
            facts.join(self.remains(&part, &inside, generics));
        }
        facts
    }

    /// The parts of a value of type `ty` that are not in one of `parts`.
    fn outside(&self, ty: &str, parts: &[&[String]]) -> Vec<Vec<String>> {
        if parts.iter().any(|path| path.is_empty()) {
            return Vec::new();
        }
        if parts.is_empty() {
            return vec![Vec::new()];
        }
        let mut outside = Vec::new();
        for (step, part) in self.parts(&self.analysis.expand(ty)) {
            let inside = parts.iter().filter(|path| path[0] == step);
            let inside: Vec<_> = inside.map(|path| &path[1..]).collect();
            for path in self.outside(&part, &inside) {
                outside.push([vec![step.clone()], path].concat());
            }
        }
        outside
    }
}

fn calls_payload_drop(func: &ir::Function) -> bool {
    let mut found = false;
    visit_block(&func.body, &mut |expr| {
        if let ir::ExprKind::Call { callee, .. } = &expr.kind {
            found |= matches!(&callee.kind, ir::ExprKind::Var(name) if name == DROP_PAYLOAD);
        }
    });
    found
}

pub(super) fn methods_of_traits(program: &ir::Program) -> BTreeMap<String, TraitMethods> {
    let mut own: BTreeMap<String, TraitMethods> = BTreeMap::new();
    let mut above: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for item in &program.items {
        if let ir::Item::Trait(def) = item {
            let name = last_segment(&def.name).to_string();
            let methods = own.entry(name.clone()).or_default();
            for method in &def.methods {
                methods.effects.extend(method.effects.iter().cloned());
                let symbols = methods.symbols.entry(method_name(&method.name).to_string());
                symbols.or_default().insert(method.symbol);
            }
            let supertraits = def.supertraits.iter();
            let supertraits = supertraits.map(|it| last_segment(&it.name).to_string());
            above.entry(name).or_default().extend(supertraits);
        }
    }
    let with_supertraits = own.keys().map(|name| {
        let mut all = TraitMethods::default();
        let mut seen = BTreeSet::new();
        let mut open = vec![name];
        while let Some(next) = open.pop() {
            if !seen.insert(next) {
                continue;
            }
            open.extend(above.get(next).into_iter().flatten());
            let Some(methods) = own.get(next) else {
                continue;
            };
            all.effects.extend(methods.effects.iter().cloned());
            for (name, symbols) in &methods.symbols {
                all.symbols.entry(name.clone()).or_default().extend(symbols);
            }
        }
        (name.clone(), all)
    });
    with_supertraits.collect()
}

/// The value of an expression.
#[derive(Debug, Clone)]
enum Value {
    /// It has no `drop` method with effects.
    Plain,
    /// It belongs to someone else.
    Borrowed,
    /// It is still in these places.
    In(Vec<Place>),
    /// It belongs to the expression. The parts `gone` moved out before.
    New {
        ty: String,
        gone: BTreeSet<Vec<String>>,
    },
}

impl Value {
    /// The value of an expression that has one of two values.
    fn or(self, other: Value) -> Value {
        match (self, other) {
            (Value::New { ty, gone }, Value::New { gone: other, .. }) => Value::New {
                ty,
                gone: gone.intersection(&other).cloned().collect(),
            },
            (Value::New { ty, gone }, _) | (_, Value::New { ty, gone }) => Value::New { ty, gone },
            (Value::In(mut places), Value::In(more)) => {
                places.extend(more);
                Value::In(places)
            }
            (Value::In(places), _) | (_, Value::In(places)) => Value::In(places),
            (Value::Borrowed, _) | (_, Value::Borrowed) => Value::Borrowed,
            (Value::Plain, Value::Plain) => Value::Plain,
        }
    }
}

struct DropRoot {
    name: String,
    ty: String,
    span: Span,
    /// The places that a name in a pattern stands for.
    origins: Vec<Place>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Owned {
    unreachable: bool,
    /// The variables that own a value.
    owners: BTreeSet<RootId>,
    /// The places whose value is not there on any path.
    gone: BTreeSet<Place>,
}

impl Owned {
    fn unreachable() -> Self {
        Owned {
            unreachable: true,
            ..Owned::default()
        }
    }

    fn join(&mut self, other: Owned) {
        if other.unreachable {
            return;
        }
        if self.unreachable {
            *self = other;
            return;
        }
        // A variable that owns a value on one path only has none on the other path. So what
        // is gone on the first path is gone on both.
        let gone_in_both = |one: &Owned, other: &Owned| -> Vec<Place> {
            let is_gone = |place: &&Place| {
                let is_only_here =
                    one.owners.contains(&place.root) && !other.owners.contains(&place.root);
                is_only_here || other.gone.iter().any(|it| place.is_within(it))
            };
            one.gone.iter().filter(is_gone).cloned().collect()
        };
        let mut gone = gone_in_both(self, &other);
        gone.extend(gone_in_both(&other, self));
        self.gone = gone.into_iter().collect();
        self.owners.extend(other.owners);
    }

    fn forget(&mut self, roots: &[RootId]) {
        self.owners.retain(|root| !roots.contains(root));
        self.gone.retain(|place| !roots.contains(&place.root));
    }
}

#[derive(Default)]
struct DropScope {
    names: BTreeMap<String, RootId>,
    roots: Vec<RootId>,
}

struct DropLoop {
    label: Option<String>,
    /// Number of scopes outside the loop.
    depth: usize,
    breaks: Owned,
    continues: Owned,
    result: Value,
}

/// What one walk through a function finds.
#[derive(Clone, Default)]
struct Walked {
    points: BTreeSet<DropPoint>,
    closures: BTreeMap<ir::NodeId, BTreeSet<DropPoint>>,
    ends: Ends,
    /// What the clauses do, also the ones of loops.
    contract_ends: Ends,
    diagnostics: BTreeMap<(usize, String), Diagnostic>,
}

struct DropWalker<'s, 'a> {
    search: &'s Search<'a>,
    analysis: &'a Analysis<'a>,
    file: &'s str,
    /// The type that `return` gives a value of.
    ret: String,
    generics: BTreeSet<String>,
    /// The code is in a clause of a contract.
    in_contract: bool,
    roots: Vec<DropRoot>,
    /// The numbers of the variables with this place and name in the code. A variable keeps
    /// its number when the body of a loop is walked again.
    root_ids: BTreeMap<(usize, usize, String), Vec<RootId>>,
    scopes: Vec<DropScope>,
    loops: Vec<DropLoop>,
    /// The last state at the start of each loop. A loop in another one starts with it when
    /// the outer body is walked again. Without it, each level of nested loops doubles the
    /// work.
    heads: BTreeMap<*const ir::Block, Owned>,
    state: Owned,
    /// The closure around the code, with the number of scopes outside of it.
    closure: Option<(ir::NodeId, usize)>,
    found: Walked,
}

impl<'s, 'a> DropWalker<'s, 'a> {
    fn new(search: &'s Search<'a>, generics: &[ir::GenericParam], file: &'s str) -> Self {
        DropWalker {
            search,
            analysis: search.analysis,
            file,
            ret: String::new(),
            generics: generic_names(generics).into_iter().collect(),
            in_contract: false,
            roots: Vec::new(),
            root_ids: BTreeMap::new(),
            scopes: Vec::new(),
            loops: Vec::new(),
            heads: BTreeMap::new(),
            state: Owned::default(),
            closure: None,
            found: Walked::default(),
        }
    }

    fn run(&mut self, info: &FnInfo) {
        let func = info.func;
        let summary = self.search.program.ownership.functions.get(&func.symbol);
        self.scopes.push(DropScope::default());
        for (index, param) in func.params.iter().enumerate() {
            let ty = self.analysis.type_of_id(param.ty);
            let root = self.bind(&param.name, ty.clone(), param.span);
            // After `drop`, what is left of the value belongs to who let it go.
            if param.mutable_receiver || info.drops {
                continue;
            }
            let is_taken = func.is_async || summary.is_some_and(|it| it.takes(index));
            let returned = summary.and_then(|it| it.returned.get(&index));
            if is_taken || returned.is_some() {
                self.set_owner(root, true);
            }
            if let Some(returned) = returned.filter(|_| !is_taken) {
                // The other parts stay with the caller.
                let returned: Vec<_> = returned.iter().map(Vec::as_slice).collect();
                let others = self.search.outside(&ty, &returned);
                let others = others.iter().map(|path| Place::root(root).join(path));
                self.state.gone.extend(others);
            }
        }
        self.ret = self.analysis.type_of_id(func.ret_type);
        let ret = self.ret.clone();
        self.eval_body(&func.body, Some(&ret));
        self.scopes.pop();
    }

    /// The body of a function or closure. Its scope is open already.
    fn eval_body(&mut self, body: &ir::Block, ret: Option<&str>) {
        self.scopes.push(DropScope::default());
        for stmt in &body.stmts {
            self.eval_stmt(stmt);
        }
        if let Some(tail) = &body.tail {
            let ty = self.expr_type(tail);
            let ret = ret.unwrap_or(&ty).to_string();
            self.eval_into(tail, &ret);
        }
        self.end_scopes(self.outer_scopes());
        self.scopes.pop();
    }

    /// The number of scopes outside of the function or closure around the code.
    fn outer_scopes(&self) -> usize {
        self.closure.map_or(0, |(_, depth)| depth)
    }

    // ---- types ----

    fn expr_type(&self, expr: &ir::Expr) -> String {
        self.analysis.expr_type(expr, &|name| {
            let root = self.lookup(name)?;
            Some(self.roots[root].ty.clone())
        })
    }

    fn facts(&self, ty: &str) -> Facts {
        self.search.facts(ty, &self.generics)
    }

    /// Whether the callers of the function decide what the type is.
    fn is_open(&self, ty: &str) -> bool {
        self.generics.contains(ty) || projection::is_projection(ty)
    }

    /// Adds what is missing in `part` of a new value to `gone`. The part has the type `ty`
    /// and gets `value`. A value that belongs to someone else does not go away with the
    /// one around it.
    fn put(&self, gone: &mut BTreeSet<Vec<String>>, part: &[String], ty: &str, value: &Value) {
        match value {
            Value::Borrowed => {
                gone.insert(part.to_vec());
            }
            // `None` in an `Option[Lease]`.
            Value::Plain if !self.facts(ty).is_empty() => {
                gone.insert(part.to_vec());
            }
            Value::New { gone: inside, .. } => {
                gone.extend(inside.iter().map(|path| [part, path].concat()));
            }
            Value::Plain | Value::In(_) => {}
        }
    }

    fn new_value(&self, ty: String) -> Value {
        self.new_value_without(ty, BTreeSet::new())
    }

    fn new_value_without(&self, ty: String, gone: BTreeSet<Vec<String>>) -> Value {
        match self.facts(&ty).is_empty() {
            true => Value::Plain,
            false => Value::New { ty, gone },
        }
    }

    // ---- variables ----

    fn lookup(&self, name: &str) -> Option<RootId> {
        let mut scopes = self.scopes.iter().rev();
        scopes.find_map(|scope| scope.names.get(name).copied())
    }

    fn new_root(&mut self, name: &str, ty: String, span: Span) -> RootId {
        let ids = self
            .root_ids
            .entry((span.start, span.end, name.to_string()));
        let ids = ids.or_default();
        let in_use = |root: &RootId| self.scopes.iter().any(|scope| scope.roots.contains(root));
        let known = ids.iter().copied().find(|root| !in_use(root));
        let root = known.unwrap_or(self.roots.len());
        let variable = DropRoot {
            name: name.to_string(),
            ty,
            span,
            origins: Vec::new(),
        };
        match self.roots.get_mut(root) {
            Some(known) => *known = variable,
            None => {
                self.roots.push(variable);
                ids.push(root);
            }
        }
        let scope = self.scopes.last_mut().expect("open scope");
        scope.roots.push(root);
        root
    }

    fn bind(&mut self, name: &str, ty: String, span: Span) -> RootId {
        let root = self.new_root(name, ty, span);
        let scope = self.scopes.last_mut().expect("open scope");
        scope.names.insert(name.to_string(), root);
        root
    }

    fn set_owner(&mut self, root: RootId, is_owner: bool) {
        match is_owner {
            true => self.state.owners.insert(root),
            false => self.state.owners.remove(&root),
        };
    }

    /// The value waits for the operands after it. An early exit in one of them (`?`,
    /// `return`, `break`) lets it go. [`Self::release`] ends the wait.
    fn hold(&mut self, value: &Value, span: Span, held: &mut Vec<RootId>) {
        if let Value::New { ty, .. } = value {
            let root = self.new_root(WAITING, ty.clone(), span);
            self.store(root, value.clone());
            held.push(root);
        }
    }

    fn release(&mut self, held: Vec<RootId>) {
        self.state.forget(&held);
        if let Some(scope) = self.scopes.last_mut() {
            scope.roots.retain(|root| !held.contains(root));
        }
    }

    /// Puts the value into the variable, which has none.
    fn store(&mut self, root: RootId, value: Value) {
        self.set_owner(root, matches!(value, Value::New { .. }));
        if let Value::New { gone, .. } = value {
            let place = Place::root(root);
            let gone = gone.iter().map(|path| place.join(path));
            self.state.gone.extend(gone);
        }
    }

    /// The place, and the ones it stands for when it is a name in a pattern.
    fn with_origins(&self, place: &Place) -> Vec<Place> {
        let mut places = vec![place.clone()];
        for origin in &self.roots[place.root].origins {
            places.extend(self.with_origins(&origin.join(&place.path)));
        }
        places
    }

    /// The value in `place` moves out of it.
    fn give_away(&mut self, place: &Place) {
        for place in self.with_origins(place) {
            self.state.gone.insert(place);
        }
    }

    /// Whether the function decides when the value in `place` ends. A variable can stand
    /// for a value that belongs to the caller: `let g = l;` for a parameter `l` that the
    /// function only reads.
    fn is_own(&self, place: &Place) -> bool {
        let origins = &self.roots[place.root].origins;
        if place.is_behind_reference() {
            return false;
        }
        match origins.is_empty() {
            true => self.state.owners.contains(&place.root),
            false => (origins.iter()).all(|origin| self.is_own(&origin.join(&place.path))),
        }
    }

    fn gone_in(&self, place: &Place) -> BTreeSet<Vec<String>> {
        let gone = self.state.gone.iter();
        let inside = gone.filter(|gone| gone.overlaps(place));
        inside
            .map(|gone| gone.path[place.path.len().min(gone.path.len())..].to_vec())
            .collect()
    }

    fn remains(&self, ty: &str, gone: &BTreeSet<Vec<String>>) -> Facts {
        let gone: Vec<_> = gone.iter().map(Vec::as_slice).collect();
        self.search.remains(ty, &gone, &self.generics)
    }

    // ---- what goes away ----

    /// The scopes from `depth` on end here, because the code leaves them.
    fn end_scopes(&mut self, depth: usize) {
        if self.state.unreachable {
            return;
        }
        let roots = self.scopes[depth..].iter().rev();
        let roots: Vec<_> = roots.flat_map(|scope| scope.roots.iter().rev()).collect();
        let roots: Vec<_> = roots
            .into_iter()
            .filter(|root| self.state.owners.contains(root))
            .copied()
            .collect();
        for root in roots {
            let gone = self.gone_in(&Place::root(root));
            let DropRoot { name, ty, span, .. } = &self.roots[root];
            let facts = self.remains(ty, &gone);
            // An enum without the payload of a variant is still a whole value.
            let is_payload = |path: &Vec<String>| path.iter().any(|step| step.contains('.'));
            let ending = if name.starts_with("aic_for_") {
                Ending::LoopItems
            } else if name == WAITING {
                Ending::EarlyExit
            } else if ["$", "<", "__", "_$"].iter().any(|it| name.starts_with(it)) {
                Ending::Unnamed
            } else if gone.iter().all(is_payload) {
                Ending::Variable(name.clone())
            } else {
                Ending::RestOf(name.clone())
            };
            self.record(*span, ending, facts);
        }
    }

    fn close_scope(&mut self) {
        self.end_scopes(self.scopes.len() - 1);
        let scope = self.scopes.pop().expect("open scope");
        self.state.forget(&scope.roots);
    }

    /// The state after leaving every scope from `depth` on.
    fn state_outside(&self, depth: usize) -> Owned {
        let mut state = self.state.clone();
        for scope in &self.scopes[depth..] {
            state.forget(&scope.roots);
        }
        state
    }

    /// Nothing keeps the value, which the code at `span` made.
    fn let_go(&mut self, value: Value, span: Span) {
        if let Value::New { ty, gone } = value {
            let facts = self.remains(&ty, &gone);
            self.record(span, Ending::Unnamed, facts);
        }
    }

    fn record(&mut self, span: Span, ending: Ending, facts: Facts) {
        let closure = self.closure.map(|(closure, _)| closure);
        self.record_for(closure, span, ending, facts);
    }

    fn record_for(
        &mut self,
        closure: Option<ir::NodeId>,
        span: Span,
        ending: Ending,
        facts: Facts,
    ) {
        if self.state.unreachable || facts.is_empty() {
            return;
        }
        let points = self.search.points(span, &ending, &facts);
        match closure {
            Some(closure) => self
                .found
                .closures
                .entry(closure)
                .or_default()
                .extend(points),
            None if self.in_contract => self.refuse_in_contract(points),
            None => self.found.points.extend(points),
        }
        self.ends().params.extend(facts.params);
    }

    // ---- values ----

    /// Something keeps the value of `expr`. A value of a shared type has a second owner
    /// from now on, and the last one lets it go.
    fn own(&mut self, value: Value, expr: &ir::Expr) -> Value {
        let Value::In(places) = value else {
            return value;
        };
        let ty = self.expr_type(expr);
        if self.facts(&ty).is_empty() {
            return Value::Plain;
        }
        let is_unique = self.analysis.holds(&ty, &self.generics).any();
        // `moves` has the places that a value with one owner leaves. A clause leaves each
        // value where it is.
        if is_unique || self.in_contract || !places.iter().all(|place| self.is_own(place)) {
            return Value::Borrowed;
        }
        for place in &places {
            self.give_away(place);
        }
        self.new_value(ty)
    }

    /// The value of `expr` goes into a place of type `to`.
    fn eval_into(&mut self, expr: &ir::Expr, to: &str) -> Value {
        let value = self.eval(expr, Want::Value);
        let from = self.expr_type(expr);
        let value = self.own(value, expr);
        match self.boxes(&from, to) {
            true => {
                self.check_boxed(&from, to, expr.span);
                self.new_value(self.analysis.expand(to))
            }
            false => value,
        }
    }

    fn boxes(&self, from: &str, to: &str) -> bool {
        self.analysis.expand(to).starts_with("dyn ")
            && !self.analysis.expand(from).starts_with("dyn ")
    }

    /// `E2018` when no method of the trait `to` declares the effects of the `drop` that
    /// runs for a value of type `from`.
    fn check_boxed(&mut self, from: &str, to: &str, span: Span) {
        let facts = self.facts(from);
        if self.state.unreachable || facts.is_empty() {
            return;
        }
        let to = self.analysis.expand(to);
        for param in facts.params {
            let boxed = self.ends().boxed.entry(param).or_default();
            boxed.insert(to.clone());
        }
        let name = to.trim_start_matches("dyn ");
        let declared = self.analysis.traits.get(last_segment(base_of(name)));
        for symbol in facts.methods {
            let method = self.analysis.functions[&symbol].func;
            let hidden = method.effects.iter();
            let hidden =
                hidden.filter(|it| !declared.is_some_and(|known| known.effects.contains(*it)));
            let hidden: Vec<_> = hidden.map(String::as_str).collect();
            if hidden.is_empty() {
                continue;
            }
            let ty = method.params.first().map(|own| own.ty);
            let ty = ty.map_or_else(String::new, |ty| self.analysis.type_of_id(ty));
            let effects = hidden.join(", ");
            let message = format!(
                "a '{to}' value would hide the effects of the `drop` method of '{ty}': {effects}"
            );
            let error = Diagnostic::error("E2018", message, self.file, span)
                .with_help(format!(
                    "declare `effects {{ {effects} }}` on a method of '{name}', so that every user of the value sees them"
                ))
                .with_help(format!("or keep the '{ty}' outside of the '{to}' value"));
            self.found.diagnostics.insert((span.start, ty), error);
        }
    }

    // ---- statements ----

    fn eval_stmt(&mut self, stmt: &ir::Stmt) {
        match stmt {
            ir::Stmt::Let {
                name,
                ty,
                expr,
                span,
                ..
            } => {
                if name == DISCARD_BINDING {
                    let value = self.eval(expr, Want::Nothing);
                    self.let_go(value, expr.span);
                    return;
                }
                let declared = ty.map(|ty| self.analysis.type_of_id(ty));
                let declared = declared.filter(|ty| !ty.contains("<?>"));
                let ty = declared.unwrap_or_else(|| self.expr_type(expr));
                let is_clause = self.in_contract || loop_clauses::is_measure(name);
                let value = self.with_contract(is_clause, |it| it.eval_into(expr, &ty));
                let root = self.bind(name, ty, *span);
                self.store(root, value);
            }
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                span,
            } => {
                let Some(root) = self.lookup(target).filter(|_| op.is_none()) else {
                    let value = self.eval(expr, Want::Value);
                    self.let_go(value, expr.span);
                    return;
                };
                self.assign(&Place::assigned(root, path), expr, *span);
            }
            ir::Stmt::Expr { expr, .. } | ir::Stmt::Assert { expr, .. } => {
                let value = self.eval(expr, Want::Nothing);
                self.let_go(value, expr.span);
            }
            ir::Stmt::Return { expr, .. } => self.eval_return(expr.as_ref()),
        }
    }

    /// The old value of the place goes away, unless it moved before.
    fn assign(&mut self, place: &Place, expr: &ir::Expr, span: Span) {
        let ty = self.place_type(place).unwrap_or_default();
        let value = self.eval_into(expr, &ty);
        let is_whole = place.path.is_empty();
        if !is_whole || self.state.owners.contains(&place.root) {
            let facts = self.remains(&ty, &self.gone_in(place));
            let name = &self.roots[place.root].name;
            let ending = match name.starts_with("aic_for_") {
                true => Ending::LoopItems,
                false => {
                    let steps = place.path.iter().filter(|step| !step.contains('.'));
                    Ending::Replaced(render_place(name, steps))
                }
            };
            self.record(span, ending, facts);
        }
        self.state.gone.retain(|gone| !gone.is_within(place));
        if is_whole {
            self.store(place.root, value);
        } else {
            let mut gone = BTreeSet::new();
            self.put(&mut gone, &place.path, &ty, &value);
            let gone = gone.into_iter().map(|path| Place {
                root: place.root,
                path,
            });
            self.state.gone.extend(gone);
        }
    }

    fn place_type(&self, place: &Place) -> Option<String> {
        let mut ty = self.roots[place.root].ty.clone();
        for step in &place.path {
            ty = self.step_type(&ty, step)?;
        }
        Some(ty)
    }

    fn step_type(&self, ty: &str, step: &str) -> Option<String> {
        match step.split_once('.') {
            Some((variant, _)) => self.analysis.payload_type(ty, variant),
            None => self.analysis.field_type(ty, step),
        }
    }

    fn eval_return(&mut self, expr: Option<&ir::Expr>) {
        if let Some(expr) = expr {
            let ret = match self.closure {
                Some(_) => self.expr_type(expr),
                None => self.ret.clone(),
            };
            self.eval_into(expr, &ret);
        }
        self.end_scopes(self.outer_scopes());
        self.state.unreachable = true;
    }

    // ---- expressions ----

    fn eval_block(&mut self, block: &ir::Block, want: Want) -> Value {
        self.scopes.push(DropScope::default());
        for stmt in &block.stmts {
            self.eval_stmt(stmt);
        }
        let value = match &block.tail {
            Some(tail) => self.eval_branch(tail, want),
            None => Value::Plain,
        };
        self.close_scope();
        value
    }

    /// The value of a block or branch moves to the expression around it.
    fn eval_branch(&mut self, expr: &ir::Expr, want: Want) -> Value {
        let value = self.eval(expr, want);
        if want == Want::Value {
            return self.own(value, expr);
        }
        self.let_go(value, expr.span);
        Value::Plain
    }

    /// Reads the value only.
    fn look_at(&mut self, expr: &ir::Expr) {
        let value = self.eval(expr, Want::Value);
        self.let_go(value, expr.span);
    }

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

    fn eval_place(&mut self, expr: &ir::Expr, place: Place) -> Value {
        for index in ir::place_indexes(expr) {
            self.look_at(index);
        }
        let ty = self.expr_type(expr);
        if self.analysis.is_reference(&ty) || self.facts(&ty).is_empty() {
            return Value::Plain;
        }
        let gone = self.gone_in(&place);
        let is_own = self.is_own(&place);
        let moves = self.search.program.ownership.moves.get(&expr.node);
        for part in moves.into_iter().flatten() {
            self.give_away(&place.join(part));
        }
        match moves.is_some_and(|parts| parts.contains(&Vec::new())) {
            true if is_own => Value::New { ty, gone },
            true => Value::Borrowed,
            false => Value::In(vec![place]),
        }
    }

    fn eval(&mut self, expr: &ir::Expr, want: Want) -> Value {
        if let Some(place) = self.place_of(expr) {
            return self.eval_place(expr, place);
        }
        if let Some((vec, index)) = ir::element_read(expr) {
            let value = self.eval(vec, Want::Value);
            self.look_at(index);
            return match value {
                Value::In(places) => Value::In(
                    places
                        .iter()
                        .map(|place| place.child(ELEMENT_STEP))
                        .collect(),
                ),
                Value::New { .. } => {
                    self.let_go(value, vec.span);
                    Value::Borrowed
                }
                value => value,
            };
        }
        match &expr.kind {
            ir::ExprKind::Int(..)
            | ir::ExprKind::Float(..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit
            | ir::ExprKind::Var(_) => Value::Plain,
            ir::ExprKind::FieldAccess { base, field } => {
                let value = self.eval(base, Want::Value);
                self.part_of(value, field, expr, base.span)
            }
            ir::ExprKind::TemplateLiteral { args, .. } => {
                for arg in args {
                    self.look_at(arg);
                }
                Value::Plain
            }
            ir::ExprKind::Call {
                callee,
                args,
                symbol,
                ..
            } => self.eval_call(expr, callee, args, *symbol),
            ir::ExprKind::Closure { params, body, .. } => {
                self.eval_closure(expr, params, body);
                self.new_value(self.expr_type(expr))
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.look_at(cond);
                let before = self.state.clone();
                self.state.unreachable |= matches!(cond.kind, ir::ExprKind::Bool(false));
                let value = self.eval_block(then_block, want);
                let after_then = std::mem::replace(&mut self.state, before);
                self.state.unreachable |= matches!(cond.kind, ir::ExprKind::Bool(true));
                let other = self.eval_block(else_block, want);
                self.state.join(after_then);
                value.or(other)
            }
            ir::ExprKind::While { cond, body, label } => {
                self.eval_loop(label.as_deref(), Some(cond), body)
            }
            ir::ExprKind::Loop { body, label } => self.eval_loop(label.as_deref(), None, body),
            ir::ExprKind::Break { expr: value, label } => {
                let value = match value {
                    Some(value) => self.eval_branch(value, Want::Value),
                    None => Value::Plain,
                };
                if let Some(index) = self.loop_index(label.as_deref()) {
                    let depth = self.loops[index].depth;
                    self.end_scopes(depth);
                    let state = self.state_outside(depth);
                    let frame = &mut self.loops[index];
                    frame.breaks.join(state);
                    let known = std::mem::replace(&mut frame.result, Value::Plain);
                    frame.result = known.or(value);
                }
                self.state.unreachable = true;
                Value::Plain
            }
            ir::ExprKind::Continue { label } => {
                if let Some(index) = self.loop_index(label.as_deref()) {
                    let depth = self.loops[index].depth;
                    self.end_scopes(depth);
                    let state = self.state_outside(depth);
                    self.loops[index].continues.join(state);
                }
                self.state.unreachable = true;
                Value::Plain
            }
            ir::ExprKind::Return { expr: value } => {
                self.eval_return(value.as_deref());
                Value::Plain
            }
            ir::ExprKind::Match {
                expr: scrutinee,
                arms,
            } => self.eval_match(scrutinee, arms, want),
            ir::ExprKind::Binary { op, lhs, rhs } => {
                self.look_at(lhs);
                let short = self.state.clone();
                self.look_at(rhs);
                if matches!(op, crate::ast::BinOp::And | crate::ast::BinOp::Or) {
                    self.state.join(short);
                }
                Value::Plain
            }
            ir::ExprKind::Unary { expr: inner, .. } | ir::ExprKind::Borrow { expr: inner, .. } => {
                self.look_at(inner);
                Value::Plain
            }
            ir::ExprKind::Await { expr: inner } => {
                let value = self.eval(inner, Want::Value);
                self.own(value, inner);
                self.new_value(self.expr_type(expr))
            }
            ir::ExprKind::Try { expr: inner } => self.eval_try(expr, inner),
            ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
                self.eval_block(block, want)
            }
            ir::ExprKind::StructInit { fields, .. } => {
                let ty = self.expr_type(expr);
                let mut gone = BTreeSet::new();
                let mut held = Vec::new();
                for (field, expr, _) in fields {
                    let slot = self.analysis.field_type(&ty, field);
                    let slot = slot.unwrap_or_else(|| self.expr_type(expr));
                    let value = self.eval_into(expr, &slot);
                    self.put(&mut gone, std::slice::from_ref(field), &slot, &value);
                    self.hold(&value, expr.span, &mut held);
                }
                self.release(held);
                self.end_in_invariant(expr, &ty);
                self.new_value_without(ty, gone)
            }
        }
    }

    /// The part `step` of a value that belongs to the expression. The rest goes away.
    fn part_of(&mut self, value: Value, step: &str, part: &ir::Expr, span: Span) -> Value {
        let ty = self.expr_type(part);
        let is_followed = !self.facts(&ty).is_empty();
        match value {
            Value::New { ty: whole, gone } => {
                let steps = |path: &&Vec<String>| path.first().is_some_and(|it| it == step);
                let inside = gone.iter().filter(steps);
                let inside: BTreeSet<_> = inside.map(|path| path[1..].to_vec()).collect();
                let mut rest = gone;
                if is_followed {
                    rest.insert(vec![step.to_string()]);
                }
                self.let_go(
                    Value::New {
                        ty: whole,
                        gone: rest,
                    },
                    span,
                );
                match is_followed {
                    true => Value::New { ty, gone: inside },
                    false => Value::Plain,
                }
            }
            Value::In(places) if is_followed => {
                Value::In(places.iter().map(|place| place.child(step)).collect())
            }
            Value::Borrowed if is_followed => Value::Borrowed,
            _ => Value::Plain,
        }
    }

    /// `inner?`: on one path the function ends here and returns the error.
    fn eval_try(&mut self, expr: &ir::Expr, inner: &ir::Expr) -> Value {
        let value = self.eval(inner, Want::Value);
        let after = self.state.clone();
        if let Value::In(places) = &value {
            for place in places {
                self.give_away(place);
            }
        }
        self.end_scopes(self.outer_scopes());
        self.state = after;
        let ty = self.analysis.expand(&self.expr_type(inner));
        let step = match last_segment(base_of(&ty)) {
            "Option" => "Some.0",
            _ => "Ok.0",
        };
        // Here the value is no error.
        let value = match value {
            Value::New { ty, mut gone } => {
                gone.insert(vec!["Err.0".to_string()]);
                Value::New { ty, gone }
            }
            value => value,
        };
        let part = self.part_of(value, step, expr, inner.span);
        let moves = self.search.program.ownership.moves.get(&expr.node);
        match part {
            Value::In(places) if moves.is_some_and(|parts| parts.contains(&Vec::new())) => {
                for place in &places {
                    self.give_away(place);
                }
                self.new_value(self.expr_type(expr))
            }
            part => part,
        }
    }

    /// What the closure captured belongs to it, and goes away with it.
    fn eval_closure(&mut self, expr: &ir::Expr, params: &[ir::ClosureParam], body: &ir::Block) {
        let moves = self.search.program.ownership.moves.get(&expr.node);
        let mut captured = Vec::new();
        for name in free_variables(params, body) {
            let Some(root) = self.lookup(&name) else {
                continue;
            };
            let ty = self.roots[root].ty.clone();
            let place = Place::root(root);
            let facts = self.facts(&ty);
            let is_moved = moves.is_some_and(|names| names.contains(&vec![name.clone()]));
            let is_shared = !self.in_contract && self.is_own(&place);
            if !facts.is_empty() && (is_moved || is_shared) {
                let facts = self.remains(&ty, &self.gone_in(&place));
                let ending = Ending::Captured(name.clone());
                self.record_for(Some(expr.node), expr.span, ending, facts);
                self.give_away(&place);
            }
            captured.push((name, ty));
        }
        let outer = self.state.clone();
        let outer_scopes = std::mem::take(&mut self.scopes);
        let loops = std::mem::take(&mut self.loops);
        let closure = self.closure.replace((expr.node, 0));
        self.scopes.push(DropScope::default());
        for (name, ty) in captured {
            self.bind(&name, ty, expr.span);
        }
        for param in params {
            let ty = param.ty.map(|ty| self.analysis.type_of_id(ty));
            let root = self.bind(&param.name, ty.unwrap_or_default(), param.span);
            self.set_owner(root, true);
        }
        self.eval_body(body, None);
        self.closure = closure;
        self.loops = loops;
        self.scopes = outer_scopes;
        self.state = outer;
    }

    fn loop_index(&self, label: Option<&str>) -> Option<usize> {
        match label {
            None => self.loops.len().checked_sub(1),
            Some(label) => {
                let mut frames = self.loops.iter();
                frames.rposition(|frame| frame.label.as_deref() == Some(label))
            }
        }
    }

    fn eval_loop(
        &mut self,
        label: Option<&str>,
        cond: Option<&ir::Expr>,
        body: &ir::Block,
    ) -> Value {
        let mut head = self.state.clone();
        if let Some(known) = self.heads.get(&std::ptr::from_ref(body)) {
            if !head.unreachable {
                head.join(known.clone());
            }
        }
        loop {
            let before = self.found.clone();
            self.state = head.clone();
            let (back, exit, result) = self.eval_loop_round(label, cond, body);
            let mut next = head.clone();
            next.join(back);
            // Each round adds owners or takes away places that are gone. Only the last one
            // knows the state at the start of the body.
            if next == head {
                self.heads.insert(body, head);
                self.state = exit;
                return result;
            }
            self.found = before;
            head = next;
        }
    }

    fn eval_loop_round(
        &mut self,
        label: Option<&str>,
        cond: Option<&ir::Expr>,
        body: &ir::Block,
    ) -> (Owned, Owned, Value) {
        self.loops.push(DropLoop {
            label: label.map(str::to_string),
            depth: self.scopes.len(),
            breaks: Owned::unreachable(),
            continues: Owned::unreachable(),
            result: Value::Plain,
        });
        let mut exit = Owned::unreachable();
        if let Some(cond) = cond {
            let (invariants, cond) = loop_clauses::condition(cond);
            for invariant in invariants {
                self.with_contract(true, |it| it.look_at(invariant));
            }
            self.look_at(cond);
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

    fn eval_match(&mut self, scrutinee: &ir::Expr, arms: &[ir::MatchArm], want: Want) -> Value {
        self.scopes.push(DropScope::default());
        let ty = self.expr_type(scrutinee);
        let value = self.eval(scrutinee, Want::Value);
        let places = match value {
            Value::In(places) => places,
            Value::New { .. } => {
                let root = self.new_root("<value>", ty.clone(), scrutinee.span);
                self.store(root, value);
                vec![Place::root(root)]
            }
            Value::Plain | Value::Borrowed => Vec::new(),
        };
        let mut pending = std::mem::take(&mut self.state);
        let mut after = Owned::unreachable();
        let mut result = Value::Plain;
        for arm in arms {
            self.state = pending.clone();
            self.scopes.push(DropScope::default());
            self.bind_pattern(&arm.pattern, &places, &ty);
            for place in self.missing_parts(&arm.pattern, &places, &ty) {
                let iterator = self.place_type(&place).filter(|ty| self.is_open(ty));
                if let Some(iterator) =
                    iterator.filter(|_| place.path.ends_with(&[ITERATOR.into()]))
                {
                    self.found.ends.finished.insert(iterator);
                }
                self.give_away(&place);
            }
            if let Some(guard) = &arm.guard {
                self.look_at(guard);
                pending.join(self.state_outside(self.scopes.len() - 1));
            } else if let Some(payload) = payload_of_all(&arm.pattern) {
                let aliases = places.iter().map(|place| place.join(&payload));
                let aliases: Vec<_> = aliases.flat_map(|it| self.with_origins(&it)).collect();
                pending.gone.extend(aliases);
            }
            result = result.or(self.eval_branch(&arm.body, want));
            self.close_scope();
            after.join(std::mem::take(&mut self.state));
        }
        self.state = if arms.is_empty() { pending } else { after };
        self.close_scope();
        result
    }

    /// The parts that a value in `places` does not have when it matches the pattern: the
    /// payloads of the other variants.
    fn missing_parts(&self, pattern: &ir::Pattern, places: &[Place], ty: &str) -> BTreeSet<Place> {
        let inside = |step: &str, pattern: &ir::Pattern| -> BTreeSet<Place> {
            let places: Vec<_> = places.iter().map(|place| place.child(step)).collect();
            let ty = self.step_type(ty, step).unwrap_or_default();
            self.missing_parts(pattern, &places, &ty)
        };
        match &pattern.kind {
            _ if places.is_empty() => BTreeSet::new(),
            ir::PatternKind::Binding { pattern, .. } => self.missing_parts(pattern, places, ty),
            ir::PatternKind::Or { patterns } => {
                let each = patterns.iter().map(|it| self.missing_parts(it, places, ty));
                each.reduce(|all, more| all.intersection(&more).cloned().collect())
                    .unwrap_or_default()
            }
            ir::PatternKind::Variant { name, args } if name == TUPLE_PATTERN => {
                let elements = args.iter().enumerate();
                let parts = elements.flat_map(|(index, it)| inside(&index.to_string(), it));
                parts.collect()
            }
            ir::PatternKind::Struct { fields, .. } => {
                let parts = fields.iter().flat_map(|it| inside(&it.name, &it.pattern));
                parts.collect()
            }
            ir::PatternKind::Variant { name, args } => {
                let own = format!("{}.0", last_segment(name));
                let others = self.search.parts(&self.analysis.expand(ty)).into_iter();
                let others = others.filter(|(step, _)| *step != own);
                let mut missing: BTreeSet<_> = others
                    .flat_map(|(step, _)| places.iter().map(move |place| place.child(step.clone())))
                    .collect();
                if let [payload] = &args[..] {
                    missing.extend(inside(&own, payload));
                }
                self.add_finished_iterator(name, places, &mut missing);
                missing
            }
            _ => BTreeSet::new(),
        }
    }

    /// When `next` has no item, nothing is left in an iterator over a collection.
    fn add_finished_iterator(&self, name: &str, places: &[Place], missing: &mut BTreeSet<Place>) {
        for place in places {
            let Some((step, around)) = place.path.split_last() else {
                continue;
            };
            let step_place = Place {
                root: place.root,
                path: around.to_vec(),
            };
            let of_step = self.place_type(&step_place).unwrap_or_default();
            let is_end = last_segment(name) == "None"
                && step == "item"
                && last_segment(base_of(&of_step)) == ITERATOR_STEP;
            let iterator = type_args(&of_step).pop().unwrap_or_default();
            // The caller knows what a type parameter stands for, see `Ends::finished`.
            if is_end && (ends_empty(&iterator) || self.is_open(&iterator)) {
                missing.insert(step_place.child(ITERATOR));
            }
        }
    }

    fn bind_pattern(&mut self, pattern: &ir::Pattern, places: &[Place], ty: &str) {
        match &pattern.kind {
            ir::PatternKind::Var(name) => self.bind_part(name, places, ty, pattern.span),
            ir::PatternKind::Binding {
                name,
                pattern: inner,
            } => {
                self.bind_part(name, places, ty, pattern.span);
                self.bind_pattern(inner, places, ty);
            }
            ir::PatternKind::Or { patterns } => {
                for alternative in patterns {
                    self.bind_pattern(alternative, places, ty);
                }
            }
            ir::PatternKind::Variant { name, args } if name == TUPLE_PATTERN => {
                for (index, arg) in args.iter().enumerate() {
                    self.bind_inside(arg, places, ty, &index.to_string());
                }
            }
            ir::PatternKind::Variant { name, args } => {
                let step = format!("{}.0", last_segment(name));
                let payload = self.step_type(ty, &step).unwrap_or_default();
                let inside: Vec<_> = places.iter().map(|place| place.child(&*step)).collect();
                match args.as_slice() {
                    [arg] => self.bind_pattern(arg, &inside, &payload),
                    args => {
                        for (index, arg) in args.iter().enumerate() {
                            self.bind_inside(arg, &inside, &payload, &index.to_string());
                        }
                    }
                }
            }
            ir::PatternKind::Struct { fields, .. } => {
                for field in fields {
                    self.bind_inside(&field.pattern, places, ty, &field.name);
                }
            }
            _ => {}
        }
    }

    fn bind_inside(&mut self, pattern: &ir::Pattern, places: &[Place], ty: &str, step: &str) {
        let ty = self.step_type(ty, step).unwrap_or_default();
        let inside: Vec<_> = places.iter().map(|place| place.child(step)).collect();
        self.bind_pattern(pattern, &inside, &ty);
    }

    /// A name in a pattern stands for the part. The value around it stays the owner.
    fn bind_part(&mut self, name: &str, places: &[Place], ty: &str, span: Span) {
        let scope = self.scopes.last().expect("open scope");
        // The alternatives of an or-pattern bind the same name.
        let root = match scope.names.get(name) {
            Some(root) => *root,
            None => self.bind(name, ty.to_string(), span),
        };
        self.roots[root].origins.extend(places.iter().cloned());
    }

    // ---- calls ----

    fn eval_call(
        &mut self,
        expr: &ir::Expr,
        callee: &ir::Expr,
        args: &[ir::Expr],
        symbol: Option<ir::SymbolId>,
    ) -> Value {
        let name = callee_name(callee);
        let ty = self.expr_type(expr);
        if symbol.is_none() {
            if self.calls_function_value(callee) {
                self.look_at(callee);
                let mut held = Vec::new();
                for arg in args {
                    let value = self.eval(arg, Want::Value);
                    let value = self.own(value, arg);
                    self.hold(&value, arg.span, &mut held);
                }
                self.release(held);
                return self.result_of_call(ty);
            }
            if self.analysis.is_variant(&name) && self.analysis.function_named(&name).is_empty() {
                return self.eval_variant(ty, &name, args);
            }
        }
        self.eval_function_call(expr, callee, args, symbol, &name)
    }

    fn result_of_call(&mut self, ty: String) -> Value {
        if is_never(&ty) {
            self.state.unreachable = true;
            return Value::Plain;
        }
        self.new_value(ty)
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

    fn eval_variant(&mut self, ty: String, name: &str, args: &[ir::Expr]) -> Value {
        let payload = self.analysis.payload_type(&ty, name);
        let own = format!("{}.0", last_segment(name));
        let mut gone = BTreeSet::new();
        let mut held = Vec::new();
        for (index, arg) in args.iter().enumerate() {
            let step = index.to_string();
            let slot = match &payload {
                Some(payload) if args.len() == 1 => Some(payload.clone()),
                Some(payload) => self.analysis.field_type(payload, &step),
                None => None,
            };
            let slot = slot.unwrap_or_else(|| self.expr_type(arg));
            let value = self.eval_into(arg, &slot);
            self.hold(&value, arg.span, &mut held);
            match args.len() {
                1 => self.put(&mut gone, std::slice::from_ref(&own), &slot, &value),
                _ => self.put(&mut gone, &[own.clone(), step], &slot, &value),
            }
        }
        self.release(held);
        // `None` and `Err(1)` hold nothing.
        let parts = self.search.parts(&self.analysis.expand(&ty)).into_iter();
        let others = parts.filter(|(step, _)| *step != own || args.is_empty());
        gone.extend(others.map(|(step, _)| vec![step]));
        self.new_value_without(ty, gone)
    }

    fn eval_function_call(
        &mut self,
        expr: &ir::Expr,
        callee: &ir::Expr,
        args: &[ir::Expr],
        symbol: Option<ir::SymbolId>,
        name: &str,
    ) -> Value {
        let is_method_syntax = matches!(&callee.kind, ir::ExprKind::FieldAccess { base, .. }
            if !is_module_path(base, &|name| self.lookup(name).is_some()));
        let targets = match symbol {
            Some(symbol) => self.analysis.targets_of(symbol),
            None => {
                let first = args.first().map(|arg| self.expr_type(arg));
                self.analysis
                    .named_targets(name, first.as_deref(), is_method_syntax)
            }
        };
        let functions = &self.search.program.ownership.functions;
        let mut summary = known_summary(name).unwrap_or_default();
        for target in &targets {
            if let Some(known) = functions.get(target) {
                summary.join(known);
            }
        }
        if targets.is_empty() && matches!(name, FOR_ITERATOR | FOR_NEXT) {
            // The value is its own iterator.
            summary.take(0);
        }
        let params = targets
            .first()
            .and_then(|it| self.analysis.functions.get(it));
        let params = params.map(|info| info.func.params.len());
        let mut operands: Vec<&ir::Expr> = Vec::new();
        if let ir::ExprKind::FieldAccess { base, .. } = &callee.kind {
            if is_method_syntax && params.is_none_or(|count| count != args.len()) {
                operands.push(base);
            }
        }
        operands.extend(args);
        let types: Vec<_> = operands.iter().map(|arg| self.expr_type(arg)).collect();
        let ty = self.expr_type(expr);
        let slots = self.slots(expr, &targets, &types, &ty);
        let methods = self.implementations(symbol, name, types.first());
        let moves = &self.search.program.ownership.moves;
        let (mut keeps_argument, mut shows_argument) = (false, false);
        let mut after = Vec::new();
        let mut held = Vec::new();
        for (index, operand) in operands.into_iter().enumerate() {
            let slot = slots
                .get(index)
                .filter(|slot| self.boxes(&types[index], slot));
            let boxed = slot.map(|slot| self.eval_into(operand, slot));
            if summary.takes(index) {
                let closed = handle_owner(operand).filter(|owner| {
                    let ty = self.expr_type(owner);
                    self.analysis.holds(&ty, &self.generics).any()
                });
                let operand = closed.unwrap_or(operand);
                let value = boxed.unwrap_or_else(|| {
                    let value = self.eval(operand, Want::Value);
                    self.own(value, operand)
                });
                self.hold(&value, operand.span, &mut held);
                if self.in_contract {
                    // A clause only lends a parameter, so `[a, b]` does not own its items.
                    keeps_argument |= matches!(value, Value::New { .. });
                    shows_argument |= matches!(value, Value::Borrowed);
                }
                if let Value::New { ty, gone } = value {
                    for gone in self.left_by(&methods, index, &gone) {
                        let facts = self.remains(&ty, &gone);
                        self.record(expr.span, in_call_of(name), facts);
                    }
                }
                continue;
            }
            let value = boxed.unwrap_or_else(|| self.eval(operand, Want::Value));
            let returned = summary.returned.get(&index);
            self.hold(&value, operand.span, &mut held);
            match value {
                Value::Plain => {}
                Value::New { ty, mut gone } => {
                    keeps_argument |= returned.is_some();
                    for gone in self.left_by(&methods, index, &gone) {
                        let ty = ty.clone();
                        after.push((Value::New { ty, gone }, operand.span));
                    }
                    gone.extend(returned.into_iter().flatten().cloned());
                    after.push((Value::New { ty, gone }, operand.span));
                }
                // Something keeps the argument in the result, or the result goes away
                // and the argument stays where it is.
                Value::In(_) if moves.contains_key(&operand.node) => {
                    keeps_argument |= returned.is_some();
                    let moved: Vec<_> = moves[&operand.node].iter().map(Vec::as_slice).collect();
                    let stays = self.search.outside(&types[index], &moved);
                    let stays: BTreeSet<_> = stays.into_iter().collect();
                    let moving = self.new_value_without(types[index].clone(), stays.clone());
                    self.hold(&moving, operand.span, &mut held);
                    for gone in self.left_by(&methods, index, &stays) {
                        let facts = self.remains(&types[index], &gone);
                        self.record(expr.span, in_call_of(name), facts);
                    }
                }
                Value::In(_) | Value::Borrowed => shows_argument |= returned.is_some(),
            }
        }
        self.release(held);
        for target in &targets {
            self.end_in_call(expr, *target, name, &types, &ty);
        }
        if is_never(&ty) {
            self.state.unreachable = true;
            return Value::Plain;
        }
        for (value, span) in after {
            self.let_go(value, span);
        }
        // One implementation, or one path, can return a part of its argument, and another one
        // a new value.
        let has_other_owner = |own: &FnOwnership| !own.viewed.is_empty() || own.borrowed_result;
        let known = methods.iter().filter_map(|method| functions.get(method));
        let makes_new = (known.into_iter())
            .any(|own| own.returned.is_empty() && !has_other_owner(own))
            || (summary.result_may_own.alone && has_other_owner(&summary));
        shows_argument &= !makes_new;
        let is_view = !makes_new && has_other_owner(&summary);
        match self.new_value(ty) {
            Value::New { .. } if is_view || (shows_argument && !keeps_argument) => Value::Borrowed,
            value => value,
        }
    }

    /// The implementations behind a call of a trait method.
    fn implementations(
        &self,
        symbol: Option<ir::SymbolId>,
        name: &str,
        receiver: Option<&String>,
    ) -> Vec<ir::SymbolId> {
        let methods = match symbol {
            Some(symbol) => vec![symbol],
            None => {
                let receiver = receiver
                    .map(|ty| self.analysis.expand(ty))
                    .unwrap_or_default();
                let of_dyn = receiver.strip_prefix("dyn ");
                let of_dyn =
                    of_dyn.and_then(|it| self.analysis.traits.get(last_segment(base_of(it))));
                let methods = of_dyn.and_then(|it| it.symbols.get(method_name(name)));
                methods.into_iter().flatten().copied().collect()
            }
        };
        let known = &self.analysis.trait_methods;
        let found = methods.iter().filter_map(|method| known.get(method));
        found.flatten().copied().collect()
    }

    /// The caller gives an argument to a trait method away when one of the `methods` takes
    /// it over or returns it. With each of the others it goes away in the call. This says
    /// which parts are not there then, for a value without the parts `gone`.
    fn left_by(
        &self,
        methods: &[ir::SymbolId],
        index: usize,
        gone: &BTreeSet<Vec<String>>,
    ) -> Vec<BTreeSet<Vec<String>>> {
        let left = methods.iter().filter_map(|method| {
            let own = self.search.program.ownership.functions.get(method)?;
            let func = self.analysis.functions.get(method)?.func;
            if func.is_async || own.takes(index) {
                return None;
            }
            // The method knows more about the type of `self` than the caller.
            if index == 0 {
                let generics = generic_names(&func.generics).into_iter().collect();
                let ty = self.analysis.type_of_id(func.params.first()?.ty);
                if self.search.facts(&ty, &generics).is_empty() {
                    return None;
                }
            }
            let returned = own.returned.get(&index).into_iter().flatten();
            Some(gone.iter().chain(returned).cloned().collect())
        });
        left.collect()
    }

    /// The types of the parameters in this call, for a call that can reach one function
    /// only.
    fn slots(
        &self,
        expr: &ir::Expr,
        targets: &[ir::SymbolId],
        types: &[String],
        ret: &str,
    ) -> Vec<String> {
        let [target] = targets else {
            return Vec::new();
        };
        let Some(info) = self.analysis.functions.get(target) else {
            return Vec::new();
        };
        let bindings = self.bindings(expr, info.func, types, ret);
        let (params, args): (Vec<_>, Vec<_>) = bindings.into_iter().unzip();
        let slots = info.func.params.iter();
        slots
            .map(|param| {
                let ty = self.analysis.type_of_id(param.ty);
                self.analysis.substitute(&ty, &params, &args)
            })
            .collect()
    }

    /// What the type parameters of `func` stand for in a call. The result comes first:
    /// an argument can turn into a `dyn` value.
    fn bindings(
        &self,
        expr: &ir::Expr,
        func: &ir::Function,
        types: &[String],
        ret: &str,
    ) -> BTreeMap<String, String> {
        let generics = generic_names(&func.generics);
        let mut bindings = BTreeMap::new();
        if generics.is_empty() {
            return bindings;
        }
        let expand = |ty: &str| self.analysis.expand(ty);
        let of_ret = self.analysis.type_of_id(func.ret_type);
        unify(&expand(&of_ret), &expand(ret), &generics, &mut bindings);
        for (param, found) in func.params.iter().zip(types) {
            let param = self.analysis.type_of_id(param.ty);
            unify(&expand(&param), &expand(found), &generics, &mut bindings);
        }
        let known = self.analysis.checked.call_type_args.get(&expr.node);
        let known = known
            .filter(|known| known.callee == func.symbol && known.types.len() == generics.len());
        for (generic, ty) in known
            .into_iter()
            .flat_map(|it| generics.iter().zip(&it.types))
        {
            bindings
                .entry(generic.clone())
                .or_insert_with(|| ty.clone());
        }
        bindings
    }

    /// Counts what the called function does with values of its type parameters.
    fn end_in_call(
        &mut self,
        expr: &ir::Expr,
        target: ir::SymbolId,
        name: &str,
        types: &[String],
        ret: &str,
    ) {
        let search = self.search;
        let own = search.ends.get(&target).map(|it| (it, false));
        let of_contract = search.contract_ends.get(&target).map(|it| (it, true));
        let all = own.into_iter().chain(of_contract);
        let all: Vec<_> = all.filter(|(ends, _)| !ends.is_empty()).collect();
        if all.is_empty() {
            return;
        }
        let func = self.analysis.functions[&target].func;
        let generics: BTreeSet<_> = generic_names(&func.generics).into_iter().collect();
        let bindings = self.bindings(expr, func, types, ret);
        // Behind a bound `I: Iterator`, the `I` says what the method is and which items
        // there are. Another function takes the `I` for a type parameter of its own.
        let receiver = types.first().filter(|ty| self.is_open(ty));
        let own = receiver.and(func.params.first());
        let own = own.map(|own| self.analysis.expand(&self.analysis.type_of_id(own.ty)));
        let own = own.filter(|own| !generics.contains(own));
        let own = receiver.zip(own).map(|(receiver, own)| OwnMethod {
            params: search.facts(&own, &generics).params,
            receiver: receiver.clone(),
            ty: base_of(&own).to_string(),
        });
        let in_call = self.replaced(&generics, &bindings);
        for (ends, is_contract) in all {
            let ending = match is_contract {
                true => Ending::InContract(name.to_string()),
                false => in_call_of(name),
            };
            let in_contract = self.in_contract || is_contract;
            self.with_contract(in_contract, |it| {
                it.count(expr.span, ends, &in_call, own.as_ref(), &ending)
            });
        }
    }

    /// What a type of a generic item is where its `generics` stand for `bindings`.
    fn replaced<'b>(
        &self,
        generics: &'b BTreeSet<String>,
        bindings: &'b BTreeMap<String, String>,
    ) -> impl Fn(&String) -> Option<String> + use<'a, 'b> {
        let (params, args): (Vec<_>, Vec<_>) =
            bindings.iter().map(|(a, b)| (a.clone(), b.clone())).unzip();
        let analysis = self.analysis;
        move |ty| match generics.contains(ty) {
            true => bindings.get(ty).cloned(),
            false => Some(analysis.substitute(ty, &params, &args)),
        }
    }

    /// Counts `ends` at `span`, where `in_call` says what the type parameters are.
    fn count(
        &mut self,
        span: Span,
        ends: &Ends,
        in_call: &dyn Fn(&String) -> Option<String>,
        own: Option<&OwnMethod>,
        ending: &Ending,
    ) {
        if ends.payload && !self.state.unreachable {
            match self.generics.is_empty() {
                true => self.ends().payload = true,
                false => {
                    let generics = self.generics.clone();
                    self.ends().params.extend(generics);
                }
            }
        }
        let mut ended = Vec::new();
        let (mut finished, mut in_methods) = (Vec::new(), Vec::new());
        for param in &ends.params {
            match own.filter(|own| own.params.contains(param)) {
                Some(own) => in_methods.push((own.receiver.clone(), own.ty.clone())),
                None => ended.extend(in_call(param)),
            }
        }
        for param in &ends.finished {
            match in_call(param) {
                Some(ty) if self.is_open(&ty) => finished.push(ty),
                ty => ended.extend(ty.filter(|ty| !ends_empty(ty))),
            }
        }
        for (param, methods) in &ends.in_methods {
            match in_call(param).map(|ty| self.analysis.expand(&ty)) {
                Some(ty) if self.is_open(&ty) => {
                    in_methods.extend(methods.iter().map(|method| (ty.clone(), method.clone())));
                }
                ty => ended.extend(ty.filter(|ty| methods.contains(base_of(ty)))),
            }
        }
        let boxed: Vec<_> = (ends.boxed.iter())
            .filter_map(|(param, dyns)| Some((in_call(param)?, dyns)))
            .collect();
        self.ends().finished.extend(finished);
        for (param, method) in in_methods {
            let methods = self.ends().in_methods.entry(param).or_default();
            methods.insert(method);
        }
        for ty in ended {
            let facts = self.facts(&ty);
            self.record(span, ending.clone(), facts);
        }
        for (ty, dyns) in boxed {
            for to in dyns {
                self.check_boxed(&ty, to, span);
            }
        }
    }
}

/// A method behind a bound, whose own type has type parameters.
struct OwnMethod {
    /// The type parameters whose values go away with the receiver.
    params: BTreeSet<String>,
    /// The type of the receiver in the call, a type parameter.
    receiver: String,
    ty: String,
}

fn in_call_of(name: &str) -> Ending {
    match name {
        FOR_ITERATOR | FOR_NEXT => Ending::LoopItems,
        name => Ending::InCall(name.to_string()),
    }
}

fn is_irrefutable(pattern: &ir::Pattern) -> bool {
    match &pattern.kind {
        ir::PatternKind::Wildcard | ir::PatternKind::Var(_) => true,
        ir::PatternKind::Binding { pattern, .. } => is_irrefutable(pattern),
        ir::PatternKind::Variant { name, args } => {
            name == TUPLE_PATTERN && args.iter().all(is_irrefutable)
        }
        ir::PatternKind::Struct { fields, .. } => {
            fields.iter().all(|field| is_irrefutable(&field.pattern))
        }
        _ => false,
    }
}

/// The payload that a value does not have when it does not match the pattern: with
/// `Some(Ok(l))`, a value for the other arms has no `Ok` in its `Some`.
fn payload_of_all(pattern: &ir::Pattern) -> Option<Vec<String>> {
    match &pattern.kind {
        ir::PatternKind::Binding { pattern, .. } => payload_of_all(pattern),
        ir::PatternKind::Variant { name, args } if name != TUPLE_PATTERN => {
            let mut path = vec![format!("{}.0", last_segment(name))];
            match &args[..] {
                args if args.iter().all(is_irrefutable) => {}
                [payload] => path.extend(payload_of_all(payload)?),
                _ => return None,
            }
            Some(path)
        }
        _ => None,
    }
}

/// Whether an iterator that has no next item is empty. `take(2)` keeps the rest.
fn ends_empty(iterator: &str) -> bool {
    let args = type_args(iterator);
    match short_name(iterator) {
        "Vec" | "Map" | "Set" | "Deque" => true,
        "ChainState" => args.iter().skip(1).all(|it| ends_empty(it)),
        "LazyIter" | "EnumerateState" | "FilterState" | "MapState" | "SkipState" => {
            args.last().is_some_and(|it| ends_empty(it))
        }
        _ => false,
    }
}
