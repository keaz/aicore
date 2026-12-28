//! Last uses of values (ADR 0001, rule 4).
//!
//! A use of a local, or of a field of one, is its last use when nothing reads
//! that value again before it is overwritten or goes out of scope. Whoever
//! keeps the value there can take the local's reference instead of adding one,
//! so that the local has nothing left to release.
//!
//! The pass only looks at names and control flow. The code generator decides
//! by type whether a value may be handed over: moves of values with
//! one owner (resource handles, types with a `drop` method) follow the
//! ownership pass (`ownership.rs`), and a closure or `dyn` value, which may
//! contain one, stays with its local, so that `drop` runs when the
//! documentation says.
//!
//! Each function is first turned into a tree of [`Step`]s in evaluation order.
//! A backward walk over the tree then tracks which places are still read
//! later. The pass runs on the program the code generator gets, after contracts
//! became assertions: these read parameters and results too.
//!
//! A binding can stand for a value that something else owns
//! (`ir::Ownership::borrows`, ADR 0002, rule 5). Each use of such a binding is
//! a use of the place it stands for too, so nobody takes the value while the
//! binding is in use, and the last use of the binding can take it when nothing
//! else reads the place. If the place still changes while the binding is in
//! use, the binding has to own its value after all.
//!
//! A use of a reference is a use of every place that it can refer to. Nobody
//! takes a value through a reference.

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{copied_storage, BinOp, DISCARD_BINDING, REFERENCE_FIELD};
use crate::ir;
use crate::ownership::{Borrows, LoopMode, FOR_ITERATOR, FOR_NEXT};

/// The name of tuples in patterns.
const TUPLE_PATTERN: &str = "Tuple";

/// The start of the names of the locals that the parser adds for a `for` loop.
const FOR_LOOP_PREFIX: &str = "aic_for_";

/// The step from a `Vec` to an element.
const ELEMENT: &str = "[]";

/// How the last use of a value may take it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastUse {
    /// Another operand of the same expression still reads the place: the value
    /// can be taken only once all operands are evaluated.
    pub after_operands: bool,
    /// The local is a hidden one of a `for` loop.
    pub of_for_loop: bool,
}

/// The last uses in a program.
#[derive(Debug, Clone, Default)]
pub struct LastUses {
    exprs: BTreeMap<ir::NodeId, LastUse>,
    /// The variables whose field one of `exprs` names.
    roots: BTreeSet<ir::NodeId>,
    /// Closures with the variables they capture as their last use.
    captures: BTreeSet<(ir::NodeId, String)>,
    /// The names in patterns that own their value and take it out of the
    /// matched one.
    bindings: BTreeSet<ir::NodeId>,
    borrows: Borrows,
    /// The uses of variables that hand on a `RefMut`.
    mutable_references: BTreeSet<ir::NodeId>,
}

impl LastUses {
    pub fn of_program(program: &ir::Program) -> Self {
        let functions = || {
            program.items.iter().flat_map(|item| match item {
                ir::Item::Function(func) => std::slice::from_ref(func),
                ir::Item::Impl(def) => def.methods.as_slice(),
                _ => &[],
            })
        };
        let mutable_methods = functions()
            .filter(|func| func.params.first().is_some_and(|p| p.mutable_receiver))
            .map(|func| last_segment(&func.name).to_string())
            .collect();
        let invariant_fields = program.items.iter().filter_map(|item| match item {
            ir::Item::Struct(def) if def.invariant.is_some() => Some(&def.fields),
            _ => None,
        });
        let invariant_fields = invariant_fields
            .flatten()
            .map(|field| field.name.as_str())
            .collect();
        let references = program.types.iter().filter_map(|def| {
            let kind = ReferenceKind::of_type(&def.repr)?;
            Some((def.id, kind))
        });
        let reference_types = references.collect();
        let mut marks = Marks::default();
        for func in functions() {
            analyze_function(
                func,
                &mutable_methods,
                &invariant_fields,
                &reference_types,
                &program.ownership.borrows,
                &mut marks,
            );
        }
        let mut last_uses = marks.into_last_uses();
        last_uses.borrows.refilled = program.ownership.borrows.refilled.clone();
        if program.ownership.counts_every_copy {
            last_uses.borrows.elements.clear();
        }
        last_uses
    }

    /// Whether the variable `node` hands on a `RefMut`, or the closure `node`
    /// captured one, so that whoever gets it can change the value behind it.
    pub fn hands_on_mutable_reference(&self, node: ir::NodeId) -> bool {
        self.mutable_references.contains(&node)
    }

    /// Whether the value of the expression `node`, a variable or a field path,
    /// is used for the last time.
    pub fn of_expr(&self, node: ir::NodeId) -> Option<LastUse> {
        self.exprs.get(&node).copied()
    }

    /// Whether a field path that starts at the variable `node` is a last use.
    pub fn starts_at(&self, node: ir::NodeId) -> bool {
        self.roots.contains(&node)
    }

    /// Whether the name `node` in a pattern takes its part of the matched value.
    pub fn takes_part(&self, node: ir::NodeId) -> bool {
        self.bindings.contains(&node)
    }

    /// Where the code generator can borrow.
    pub fn borrows(&self) -> &Borrows {
        &self.borrows
    }

    /// Whether the closure `node` is the last to use the variable it captures.
    pub fn captures(&self, node: ir::NodeId, name: &str) -> bool {
        self.captures.contains(&(node, name.to_string()))
    }
}

fn last_segment(name: &str) -> &str {
    name.rsplit([':', '.']).next().unwrap_or(name)
}

type VarId = usize;
type Path = Vec<String>;

/// A local, or a field of one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    var: VarId,
    path: Path,
}

impl Place {
    fn whole(var: VarId) -> Self {
        let path = Path::new();
        Place { var, path }
    }

    fn join(&self, path: &[String]) -> Self {
        let mut joined = self.clone();
        joined.path.extend(path.iter().cloned());
        joined
    }

    fn child(&self, step: impl Into<String>) -> Self {
        self.join(&[step.into()])
    }

    /// See [`copied_storage`].
    fn copied_storage(&self) -> Option<Place> {
        let path = copied_storage(&self.path)?.to_vec();
        Some(Place {
            var: self.var,
            path,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReferenceKind {
    Ref,
    RefMut,
}

impl ReferenceKind {
    fn of_type(repr: &str) -> Option<Self> {
        match repr.split('[').next()?.trim() {
            "Ref" => Some(ReferenceKind::Ref),
            "RefMut" => Some(ReferenceKind::RefMut),
            _ => None,
        }
    }
}

/// What the uses of a local use besides it.
#[derive(Debug, Clone, Default)]
struct Var {
    /// Set for a reference. Then `origins` has the places that it can refer to,
    /// from all its assignments.
    reference: Option<ReferenceKind>,
    /// The places behind the references that the closures in its value
    /// captured. `captures` has them too.
    references: Vec<Place>,
    /// The places it stands for. Without any, it has a value of its own.
    origins: Vec<Place>,
    /// What the closures in its value borrow.
    captures: Vec<Place>,
    /// The entries of [`Borrows`] that let it borrow.
    lenders: Vec<Lender>,
    /// The node of a name in a pattern that owns its value.
    binding: Option<ir::NodeId>,
}

impl Var {
    /// The places that the part `path` of it stands for.
    fn places_for<'p>(&'p self, path: &'p [String]) -> impl Iterator<Item = Place> + 'p {
        // `r.*&` is the place that `r` refers to.
        let path = match path.split_first() {
            Some((step, rest)) if self.reference.is_some() && step == REFERENCE_FIELD => rest,
            _ => path,
        };
        self.origins.iter().map(|origin| origin.join(path))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Lender {
    Let(ir::SymbolId),
    Pattern(ir::NodeId),
    Loop(ir::SymbolId),
    Closure(ir::NodeId),
}

/// `place` and all places that a use of it uses, see [`Var`]. Each place comes
/// once, because two branches often lead to the same one.
fn reached(place: &Place, vars: &[Var]) -> Vec<Place> {
    let mut found = vec![place.clone()];
    let mut seen = BTreeSet::from([place.clone()]);
    let mut next = 0;
    while let Some(place) = found.get(next).cloned() {
        let var = &vars[place.var];
        let further = var
            .places_for(&place.path)
            .chain(var.captures.iter().cloned());
        found.extend(further.filter(|place| seen.insert(place.clone())));
        next += 1;
    }
    found
}

/// What the value of an expression refers to. Without any place, the
/// expression has a value of its own.
#[derive(Debug, Clone, Default)]
struct Value {
    places: Vec<Place>,
    captures: Vec<Place>,
    closures: Vec<ir::NodeId>,
    /// Set for a reference; then `places` has the places that it can refer to.
    reference: Option<ReferenceKind>,
    /// See [`Var::references`].
    references: Vec<Place>,
}

impl Value {
    fn at(place: Place) -> Self {
        Value {
            places: vec![place],
            ..Value::default()
        }
    }

    fn part(mut self, step: &str) -> Self {
        for place in &mut self.places {
            place.path.push(step.to_string());
        }
        self
    }

    /// Adds the references that another path gives.
    fn join_references(&mut self, other: &mut Value) {
        self.references.append(&mut other.references);
        if other.reference.is_some() {
            self.reference = other.reference;
            self.places.append(&mut other.places);
        }
    }
}

/// What a use tells the code generator when it turns out to be the last one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Mark {
    Expr {
        node: ir::NodeId,
        root: ir::NodeId,
        after_operands: bool,
        of_for_loop: bool,
    },
    Capture(ir::NodeId, String),
    /// The name in a pattern that gets the value.
    Binding(ir::NodeId),
}

#[derive(Debug)]
enum Step {
    /// Reads a place. `None` for a use that can never take the value.
    Use(Place, Option<Mark>),
    /// Declares a local. A loop body declares its locals again in each round.
    Declare(VarId),
    /// Overwrites a place. The rest of the local stays in use: assigning to a
    /// field checks the invariant of the whole struct.
    Assign(Place),
    /// Changes the value in a place.
    Change(Place),
    /// Runs one of the branches.
    Choice(Vec<Vec<Step>>),
    /// Never runs, so what it reads does not count.
    Unreached(Vec<Step>),
    /// Repeats until a `Break`.
    Loop(usize, Vec<Step>),
    Break(usize),
    Continue(usize),
    Return,
}

/// The parts of one local that are read later.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct LiveParts {
    /// Parts, and all that they contain. The empty path is the whole value.
    parts: BTreeSet<Path>,
    /// Everything that is not inside this part.
    all_but: Option<Path>,
}

impl LiveParts {
    fn whole() -> Self {
        LiveParts {
            parts: BTreeSet::from([Path::new()]),
            all_but: None,
        }
    }

    fn overlaps(&self, path: &Path) -> bool {
        self.parts
            .iter()
            .any(|part| part.starts_with(path) || path.starts_with(part))
            || self
                .all_but
                .as_ref()
                .is_some_and(|hole| !path.starts_with(hole))
    }

    fn join(&mut self, other: &LiveParts) {
        self.parts.extend(other.parts.iter().cloned());
        self.all_but = match (self.all_but.take(), &other.all_but) {
            (None, hole) => hole.clone(),
            (hole, None) => hole,
            (Some(a), Some(b)) if a.starts_with(b) => Some(a),
            (Some(a), Some(b)) if b.starts_with(&a) => Some(b.clone()),
            _ => {
                self.parts.insert(Path::new());
                None
            }
        };
        // One form for the whole value. With two of them, the rounds of a loop
        // could go from one to the other for ever.
        if self.parts.contains(&Path::new()) {
            self.all_but = None;
        }
    }
}

type Live = BTreeMap<VarId, LiveParts>;

fn join(live: &mut Live, other: &Live) {
    for (var, parts) in other {
        live.entry(*var).or_default().join(parts);
    }
}

/// Every mark with whether all its uses so far were last uses. A node can occur
/// more than once: contracts are copied to each `return`.
#[derive(Default)]
struct Marks {
    marks: BTreeMap<Mark, bool>,
    borrows: Borrows,
    /// Those that lost the value they borrow.
    lost: BTreeSet<Lender>,
    mutable_references: BTreeSet<ir::NodeId>,
}

impl Marks {
    fn record(&mut self, mark: &Mark, is_last: bool) {
        match self.marks.get_mut(mark) {
            Some(known) => *known &= is_last,
            None => {
                self.marks.insert(mark.clone(), is_last);
            }
        }
    }

    fn into_last_uses(self) -> LastUses {
        let mut result = LastUses {
            borrows: self.borrows,
            mutable_references: self.mutable_references,
            ..LastUses::default()
        };
        for lender in self.lost {
            match lender {
                Lender::Let(symbol) => {
                    result.borrows.lets.remove(&symbol);
                }
                Lender::Pattern(node) => {
                    result.borrows.patterns.remove(&node);
                }
                Lender::Loop(symbol) => {
                    result.borrows.loops.remove(&symbol);
                }
                Lender::Closure(node) => {
                    result.borrows.closures.remove(&node);
                }
            }
        }
        for (mark, is_last) in self.marks {
            if !is_last {
                continue;
            }
            match mark {
                Mark::Expr {
                    node,
                    root,
                    after_operands,
                    of_for_loop,
                } => {
                    let last_use = LastUse {
                        after_operands,
                        of_for_loop,
                    };
                    result.exprs.insert(node, last_use);
                    if root != node {
                        result.roots.insert(root);
                    }
                }
                Mark::Capture(node, name) => {
                    result.captures.insert((node, name));
                }
                Mark::Binding(node) => {
                    result.bindings.insert(node);
                }
            }
        }
        result
    }
}

fn analyze_function(
    func: &ir::Function,
    mutable_methods: &BTreeSet<String>,
    invariant_fields: &BTreeSet<&str>,
    reference_types: &BTreeMap<ir::TypeId, ReferenceKind>,
    borrows: &Borrows,
    marks: &mut Marks,
) {
    let mut lowering = Lowering {
        mutable_methods,
        invariant_fields,
        reference_types,
        borrows,
        found: std::mem::take(&mut marks.borrows),
        scopes: vec![BTreeMap::new()],
        vars: Vec::new(),
        for_loop_vars: BTreeSet::new(),
        vec_loops: BTreeSet::new(),
        loops: Vec::new(),
        loop_results: BTreeMap::new(),
        next_loop: 0,
        closures: Vec::new(),
        captured: Vec::new(),
        mutable_references: std::mem::take(&mut marks.mutable_references),
    };
    let mut at_exit = Live::new();
    for param in &func.params {
        let var = lowering.param(param.ty);
        let var = lowering.declare(&param.name, var);
        if param.mutable_receiver {
            // The caller reads its value after the call.
            at_exit.insert(var, LiveParts::whole());
        }
    }
    let mut steps = Vec::new();
    lowering.block(&func.body, &mut steps);
    marks.borrows = lowering.found;
    marks.mutable_references = lowering.mutable_references;
    walk(&steps, &lowering.vars, at_exit, marks);
    for steps in &lowering.closures {
        // A closure works on copies of what it captured.
        walk(steps, &lowering.vars, Live::new(), marks);
    }
}

/// Turns the body of a function into steps.
struct Lowering<'a> {
    mutable_methods: &'a BTreeSet<String>,
    /// The names of the fields of all structs with an invariant.
    invariant_fields: &'a BTreeSet<&'a str>,
    reference_types: &'a BTreeMap<ir::TypeId, ReferenceKind>,
    borrows: &'a Borrows,
    /// The entries of `borrows` that hold for this program.
    found: Borrows,
    scopes: Vec<BTreeMap<String, VarId>>,
    vars: Vec<Var>,
    for_loop_vars: BTreeSet<VarId>,
    /// The hidden iterators of the loops that read the elements of a `Vec` in
    /// their place.
    vec_loops: BTreeSet<VarId>,
    /// The enclosing loops with their labels.
    loops: Vec<(Option<String>, usize)>,
    /// The references that `break` gives the open loops.
    loop_results: BTreeMap<usize, Value>,
    next_loop: usize,
    /// The bodies of the closures found so far.
    closures: Vec<Vec<Step>>,
    /// For each enclosing closure: the number of scopes outside of it, and the
    /// variables from there that it reads.
    captured: Vec<(usize, BTreeMap<String, VarId>)>,
    mutable_references: BTreeSet<ir::NodeId>,
}

impl Lowering<'_> {
    fn param(&self, ty: ir::TypeId) -> Var {
        Var {
            reference: self.reference_types.get(&ty).copied(),
            ..Var::default()
        }
    }

    /// The places behind the references that the closures in `value` captured.
    fn references_in(&self, value: &Value) -> Vec<Place> {
        let mut found = value.references.clone();
        for place in value.places.iter().chain(&value.captures) {
            for place in reached(place, &self.vars) {
                found.extend(self.vars[place.var].references.iter().cloned());
            }
        }
        found
    }

    fn new_var(&mut self, var: Var) -> VarId {
        self.vars.push(var);
        self.vars.len() - 1
    }

    fn declare(&mut self, name: &str, var: Var) -> VarId {
        let var = self.new_var(var);
        if name.starts_with(FOR_LOOP_PREFIX) {
            self.for_loop_vars.insert(var);
        }
        self.scopes
            .last_mut()
            .expect("a function has a scope")
            .insert(name.to_string(), var);
        var
    }

    fn declare_local(&mut self, name: &str, var: Var, steps: &mut Vec<Step>) {
        let var = self.declare(name, var);
        steps.push(Step::Declare(var));
    }

    fn lookup(&mut self, name: &str) -> Option<VarId> {
        let (depth, var) = self
            .scopes
            .iter()
            .enumerate()
            .rev()
            .find_map(|(depth, scope)| Some((depth, *scope.get(name)?)))?;
        for (outside, captured) in &mut self.captured {
            if depth < *outside {
                captured.insert(name.to_string(), var);
            }
        }
        Some(var)
    }

    /// The place `expr` names, and the variable it starts from. An element of a
    /// vector stands for the whole vector: a change of one can copy them all.
    fn place(&mut self, expr: &ir::Expr) -> Option<(Place, ir::NodeId)> {
        let expr = ir::vector_around(expr).unwrap_or(expr);
        match &expr.kind {
            ir::ExprKind::Var(name) => {
                let var = self.lookup(name)?;
                let path = Path::new();
                Some((Place { var, path }, expr.node))
            }
            ir::ExprKind::FieldAccess { base, field } => {
                let (mut place, root) = self.place(base)?;
                place.path.push(field.clone());
                Some((place, root))
            }
            _ => None,
        }
    }

    /// What `value` refers to once the locals from `first` on are gone. A value
    /// that only they own is handed on by whoever ends them.
    fn outlive(&self, mut value: Value, first: VarId) -> Value {
        let mut places = Vec::new();
        while let Some(place) = value.places.pop() {
            if place.var < first {
                places.push(place);
            } else {
                let origins = self.vars[place.var].places_for(&place.path);
                value.places.extend(origins);
            }
        }
        value.places = places;
        value
    }

    fn block(&mut self, block: &ir::Block, steps: &mut Vec<Step>) -> Value {
        self.scopes.push(BTreeMap::new());
        let first = self.vars.len();
        for stmt in &block.stmts {
            self.stmt(stmt, steps);
        }
        let mut value = Value::default();
        if let Some(tail) = &block.tail {
            value = self.expr(tail, steps);
        }
        self.scopes.pop();
        self.outlive(value, first)
    }

    fn stmt(&mut self, stmt: &ir::Stmt, steps: &mut Vec<Step>) {
        match stmt {
            ir::Stmt::Let {
                symbol, name, expr, ..
            } => self.bind(*symbol, name, expr, steps),
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                ..
            } => {
                let iterator = self.lookup(target);
                if iterator.is_some_and(|var| self.vec_loops.contains(&var)) {
                    // The iterator moves on to the next element.
                    return;
                }
                let value = self.expr(expr, steps);
                let Some(var) = self.lookup(target) else {
                    return;
                };
                if path.is_empty() && value.reference.is_some() {
                    self.vars[var].origins.extend(value.places);
                    return;
                }
                let references = self.references_in(&value);
                self.vars[var].captures.extend(references.iter().cloned());
                self.vars[var].references.extend(references);
                let fields: Path = path
                    .iter()
                    .map_while(|step| match step {
                        ir::PlaceProjection::Field { name, .. } => Some(name.clone()),
                        ir::PlaceProjection::Index { .. } => None,
                    })
                    .collect();
                let is_whole_path = fields.len() == path.len();
                let place = Place { var, path: fields };
                let storage = place.copied_storage();
                if is_whole_path && op.is_none() {
                    steps.push(Step::Assign(place));
                } else {
                    steps.push(Step::Use(Place::whole(var), None));
                    steps.push(Step::Change(place));
                }
                steps.extend(storage.map(Step::Change));
            }
            ir::Stmt::Expr { expr, .. } | ir::Stmt::Assert { expr, .. } => {
                self.expr(expr, steps);
            }
            ir::Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    self.expr(expr, steps);
                }
                steps.push(Step::Return);
            }
        }
    }

    fn bind(&mut self, symbol: ir::SymbolId, name: &str, expr: &ir::Expr, steps: &mut Vec<Step>) {
        let first = self.vars.len();
        let loop_mode = self.borrows.loops.get(&symbol).copied();
        // A loop that gives its elements away is like an ordinary iterator.
        let gives_away = matches!(loop_mode, Some(LoopMode::HandOver | LoopMode::Parts));
        let source = for_source(expr).filter(|_| !gives_away);
        if let (Some(mode), Some(source)) = (loop_mode, source) {
            let value = self.expr(source, steps);
            let mut var = Var::default();
            if mode == LoopMode::Borrow {
                // Without a place there is nothing to borrow from.
                var.origins = value.places;
                var.lenders.push(Lender::Loop(symbol));
            }
            self.found.loops.insert(symbol, mode);
            self.declare_local(name, var, steps);
            self.vec_loops.insert(self.vars.len() - 1);
            return;
        }
        if let Some(mode @ (LoopMode::HandOver | LoopMode::Parts)) = loop_mode {
            // The iterator owns each step, even when codegen can walk a buffer directly.
            self.found.loops.insert(symbol, mode);
        }
        let value = self.expr(expr, steps);
        if name == DISCARD_BINDING {
            return;
        }
        if value.reference.is_some() {
            let var = Var {
                reference: value.reference,
                origins: value.places,
                ..Var::default()
            };
            self.declare_local(name, var, steps);
            return;
        }
        let references = self.references_in(&value);
        let captures = value.captures.into_iter();
        let mut var = Var {
            captures: captures.chain(references.iter().cloned()).collect(),
            references,
            lenders: value.closures.into_iter().map(Lender::Closure).collect(),
            ..Var::default()
        };
        // What the statement itself makes ends with it.
        let outlives = |place: &Place| {
            let mut bases = reached(place, &self.vars).into_iter();
            bases.all(|base| base.var < first)
        };
        if self.borrows.lets.contains(&symbol)
            && !value.places.is_empty()
            && value.places.iter().all(outlives)
        {
            var.origins = value.places;
            var.lenders.push(Lender::Let(symbol));
            self.found.lets.insert(symbol);
        }
        self.declare_local(name, var, steps);
    }

    /// An element that is borrowed, or changed by a method: it stays in its
    /// vector, so no use of the vector here is one that could take it.
    fn element(&mut self, expr: &ir::Expr, steps: &mut Vec<Step>) -> Value {
        self.indexes(expr, steps);
        let Some((place, _)) = self.place(expr) else {
            return Value::default();
        };
        steps.push(Step::Use(place.clone(), None));
        Value::at(place)
    }

    fn indexes(&mut self, place: &ir::Expr, steps: &mut Vec<Step>) {
        for index in ir::place_indexes(place) {
            self.expr(index, steps);
        }
    }

    /// Adds the steps of `expr` and tells what its value refers to.
    fn expr(&mut self, expr: &ir::Expr, steps: &mut Vec<Step>) -> Value {
        if ir::vector_around(expr).is_some() {
            return self.element(expr, steps);
        }
        if let Some((place, root)) = self.place(expr) {
            let of_for_loop = self.for_loop_vars.contains(&place.var);
            steps.push(Step::Use(
                place.clone(),
                Some(Mark::Expr {
                    node: expr.node,
                    root,
                    after_operands: false,
                    of_for_loop,
                }),
            ));
            let var = &self.vars[place.var];
            let reference = var.reference.filter(|_| place.path.is_empty());
            if reference.is_none() {
                return Value::at(place);
            }
            if reference == Some(ReferenceKind::RefMut) {
                self.mutable_references.insert(expr.node);
            }
            return Value {
                reference,
                ..Value::at(place.child(REFERENCE_FIELD))
            };
        }
        match &expr.kind {
            ir::ExprKind::Int(..)
            | ir::ExprKind::Float(..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit
            | ir::ExprKind::Var(_) => {}
            ir::ExprKind::TemplateLiteral { args, .. } => {
                self.operands(&args.iter().collect::<Vec<_>>(), false, steps);
            }
            ir::ExprKind::Call {
                callee,
                args,
                symbol,
                ..
            } => {
                let is_function = ir::names_function(callee, *symbol);
                return self.call(expr.node, callee, is_function, args, steps);
            }
            ir::ExprKind::StructInit { fields, .. } => {
                let values: Vec<_> = fields.iter().map(|(_, value, _)| value).collect();
                self.operands(&values, false, steps);
            }
            ir::ExprKind::Binary {
                op: BinOp::And | BinOp::Or,
                lhs,
                rhs,
            } => {
                self.expr(lhs, steps);
                let mut rhs_steps = Vec::new();
                self.expr(rhs, &mut rhs_steps);
                steps.push(Step::Choice(vec![rhs_steps, Vec::new()]));
            }
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.operands(&[lhs, rhs], false, steps);
            }
            ir::ExprKind::FieldAccess { base, field } => {
                return self.expr(base, steps).part(field);
            }
            ir::ExprKind::Borrow { expr, mutable } => {
                let kind = match mutable {
                    true => ReferenceKind::RefMut,
                    false => ReferenceKind::Ref,
                };
                let mut value = Value {
                    reference: Some(kind),
                    ..Value::default()
                };
                let is_element = ir::vector_around(expr).is_some();
                if is_element {
                    self.indexes(expr, steps);
                }
                match self.place(expr) {
                    Some((place, _)) => {
                        steps.push(Step::Use(place.clone(), None));
                        if *mutable {
                            // The box or the vector gets a content of its own
                            // here, not when the program writes through the
                            // reference.
                            let own = is_element.then(|| place.clone());
                            steps.extend(own.map(Step::Change));
                            steps.extend(place.copied_storage().map(Step::Change));
                        }
                        value.places.push(place);
                    }
                    None => {
                        self.expr(expr, steps);
                    }
                }
                return value;
            }
            ir::ExprKind::Unary { expr, .. } | ir::ExprKind::Await { expr } => {
                self.expr(expr, steps);
            }
            ir::ExprKind::Try { expr } => {
                let value = self.expr(expr, steps);
                steps.push(Step::Choice(vec![vec![Step::Return], Vec::new()]));
                // The type decides which of the two it is.
                let mut payload = value.clone().part("Ok.0");
                payload.places.extend(value.part("Some.0").places);
                return payload;
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.expr(cond, steps);
                let mut value = Value::default();
                let mut branches = Vec::new();
                for block in [then_block, else_block] {
                    let mut branch = Vec::new();
                    let result = self.block(block, &mut branch);
                    self.join_value(expr.node, &mut value, result);
                    branches.push(branch);
                }
                // A `for` loop is made of such blocks.
                let unreached = matches!(cond.kind, ir::ExprKind::Bool(true))
                    .then(|| branches.pop())
                    .flatten();
                steps.push(Step::Choice(branches));
                steps.extend(unreached.map(Step::Unreached));
                return value;
            }
            ir::ExprKind::While { cond, body, label } => {
                let id = self.open_loop(label);
                let mut round = Vec::new();
                self.expr(cond, &mut round);
                let mut body_steps = Vec::new();
                self.block(body, &mut body_steps);
                round.push(Step::Choice(vec![body_steps, vec![Step::Break(id)]]));
                self.loops.pop();
                steps.push(Step::Loop(id, round));
            }
            ir::ExprKind::Loop { body, label } => {
                let id = self.open_loop(label);
                let mut round = Vec::new();
                self.block(body, &mut round);
                self.loops.pop();
                steps.push(Step::Loop(id, round));
                return self.loop_results.remove(&id).unwrap_or_default();
            }
            ir::ExprKind::Break { expr, label } => {
                let target = self.target_loop(label);
                if let Some(expr) = expr {
                    let mut value = self.expr(expr, steps);
                    value.references = self.references_in(&value);
                    if let Some(id) = target {
                        let result = self.loop_results.entry(id).or_default();
                        result.join_references(&mut value);
                    }
                }
                steps.extend(target.map(Step::Break));
            }
            ir::ExprKind::Continue { label } => {
                steps.extend(self.target_loop(label).map(Step::Continue));
            }
            ir::ExprKind::Return { expr } => {
                if let Some(expr) = expr {
                    self.expr(expr, steps);
                }
                steps.push(Step::Return);
            }
            ir::ExprKind::Match {
                expr: scrutinee,
                arms,
            } => return self.match_arms(expr.node, scrutinee, arms, steps),
            ir::ExprKind::Closure { params, body, .. } => {
                return self.closure(expr.node, params, body, steps);
            }
            ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
                return self.block(block, steps);
            }
        }
        Value::default()
    }

    /// Adds what the value of one path of the expression `node` refers to. If
    /// the expression makes a value of its own, each path hands one over.
    fn join_value(&mut self, node: ir::NodeId, joined: &mut Value, mut value: Value) {
        value.references = self.references_in(&value);
        joined.join_references(&mut value);
        joined.captures.append(&mut value.captures);
        joined.closures.append(&mut value.closures);
        if self.borrows.branches.contains(&node) {
            joined.places.append(&mut value.places);
            self.found.branches.insert(node);
        }
    }

    fn open_loop(&mut self, label: &Option<String>) -> usize {
        let id = self.next_loop;
        self.next_loop += 1;
        self.loops.push((label.clone(), id));
        id
    }

    fn target_loop(&self, label: &Option<String>) -> Option<usize> {
        self.loops
            .iter()
            .rev()
            .find(|(name, _)| label.is_none() || name == label)
            .map(|(_, id)| *id)
    }

    fn call(
        &mut self,
        node: ir::NodeId,
        callee: &ir::Expr,
        is_function: bool,
        args: &[ir::Expr],
        steps: &mut Vec<Step>,
    ) -> Value {
        let mut operands: Vec<&ir::Expr> = Vec::with_capacity(args.len() + 1);
        // A `&mut self` method updates the receiver in its place, so the place
        // stays in use until the call returns.
        let mut updates_first = false;
        match &callee.kind {
            ir::ExprKind::Var(name) => {
                if !is_function && self.lookup(name).is_some() {
                    operands.push(callee);
                } else {
                    updates_first = self.mutable_methods.contains(last_segment(name));
                }
                if let (FOR_NEXT, [iterator]) = (name.as_str(), args) {
                    if let Some((place, _)) = self.place(iterator) {
                        if self.vec_loops.contains(&place.var) {
                            steps.push(Step::Use(place.clone(), None));
                            return Value::at(place);
                        }
                    }
                }
            }
            ir::ExprKind::FieldAccess { base, field } => {
                updates_first = self.mutable_methods.contains(field.as_str());
                // `vec.push(v, x)`: the base names a module or a type.
                if self.place(base).is_some() || !is_name_path(base) {
                    operands.push(base);
                }
            }
            _ => operands.push(callee),
        }
        operands.extend(args);
        let values = self.operands(&operands, updates_first, steps);
        if let (true, Some(receiver)) = (updates_first, operands.first()) {
            // The structs around the receiver check their invariants then.
            let checked = ir::fields_around(receiver)
                .filter(|(_, field)| self.invariant_fields.contains(field))
                .last();
            let whole = checked.and_then(|(around, _)| self.place(around));
            steps.extend(whole.map(|(whole, _)| Step::Use(whole, None)));
        }
        if let Some(read) = self.borrows.elements.get(&node) {
            self.found.elements.insert(node, *read);
            let vec = values.into_iter().next();
            return vec.unwrap_or_default().part(ELEMENT);
        }
        Value::default()
    }

    /// Operands are evaluated in order, and the expression then uses their
    /// values together.
    fn operands(
        &mut self,
        operands: &[&ir::Expr],
        updates_first: bool,
        steps: &mut Vec<Step>,
    ) -> Vec<Value> {
        let mut lowered: Vec<Vec<Step>> = Vec::with_capacity(operands.len());
        let mut values = Vec::with_capacity(operands.len());
        for operand in operands {
            let mut own = Vec::new();
            let mut value = self.expr(operand, &mut own);
            if !value.closures.is_empty() {
                // A later operand can change what the closure borrows.
                let var = self.new_var(Var {
                    captures: std::mem::take(&mut value.captures),
                    lenders: value
                        .closures
                        .iter()
                        .copied()
                        .map(Lender::Closure)
                        .collect(),
                    ..Var::default()
                });
                own.push(Step::Declare(var));
                value.captures.push(Place::whole(var));
            }
            values.push(value);
            lowered.push(own);
        }
        // The places that each value needs until the end.
        let needed: Vec<Vec<Place>> = values
            .iter()
            .map(|value| {
                let captures = value.captures.iter().chain(&value.references);
                value.places.iter().chain(captures).cloned().collect()
            })
            .collect();
        let mut used_later = BTreeSet::new();
        let mut is_used_later = vec![false; operands.len()];
        for (index, places) in needed.iter().enumerate().rev() {
            is_used_later[index] = places
                .iter()
                .flat_map(|place| reached(place, &self.vars))
                .any(|place| used_later.contains(&place.var));
            self.collect_vars(&lowered[index], &mut used_later);
        }

        // A value that waits is taken after the last operand, and references and
        // closures look into their places even later.
        let held: Vec<Step> = values
            .iter()
            .flat_map(|value| {
                let referred = value.reference.is_some().then_some(&value.places);
                let captures = value.captures.iter().chain(&value.references);
                referred.into_iter().flatten().chain(captures)
            })
            .map(|place| Step::Use(place.clone(), None))
            .collect();

        let mut after = Vec::new();
        for (index, (own, needed)) in lowered.into_iter().zip(needed).enumerate() {
            let updates = updates_first && index == 0
                || values[index].reference == Some(ReferenceKind::RefMut);
            if !updates && !is_used_later[index] {
                steps.extend(own);
                continue;
            }
            if let [Step::Use(place, Some(mark))] = own.as_slice() {
                let mut mark = mark.clone();
                if let Mark::Expr { after_operands, .. } = &mut mark {
                    *after_operands = true;
                }
                steps.push(Step::Use(place.clone(), None));
                after.push(Step::Use(place.clone(), (!updates).then_some(mark)));
            } else {
                steps.extend(own);
                after.extend(needed.iter().map(|place| Step::Use(place.clone(), None)));
            }
            if updates {
                let storage = needed.iter().filter_map(Place::copied_storage);
                let storage: Vec<Place> = storage.collect();
                after.extend(needed.into_iter().chain(storage).map(Step::Change));
            }
        }
        if !after.is_empty() {
            steps.extend(after);
            steps.extend(held);
        }
        values
    }

    fn match_arms(
        &mut self,
        node: ir::NodeId,
        scrutinee: &ir::Expr,
        arms: &[ir::MatchArm],
        steps: &mut Vec<Step>,
    ) -> Value {
        let matched = self.expr(scrutinee, steps);
        let mut places = matched.places;
        if places.is_empty() {
            // The value of the expression has no other name.
            let var = self.new_var(Var {
                captures: matched.captures,
                lenders: matched.closures.into_iter().map(Lender::Closure).collect(),
                ..Var::default()
            });
            steps.push(Step::Declare(var));
            places.push(Place::whole(var));
        }
        let mut first_name = self.vars.len();
        if arms.iter().any(|arm| arm.guard.is_some()) {
            // A guard can put a new value into these places. The names of all arms
            // still stand for the value from before, so its uses count apart.
            let var = self.new_var(Var {
                origins: std::mem::take(&mut places),
                ..Var::default()
            });
            steps.push(Step::Declare(var));
            places.push(Place::whole(var));
            first_name = var;
        }
        let mut value = Value::default();
        let mut guards = Vec::new();
        let mut bodies = Vec::with_capacity(arms.len());
        for arm in arms {
            if let Some(guard) = &arm.guard {
                // The names borrow until the arm is chosen.
                self.scopes.push(BTreeMap::new());
                let mut guard_steps = Vec::new();
                self.declare_pattern(&arm.pattern, &places, true, &mut guard_steps);
                self.expr(guard, &mut guard_steps);
                guards.push(Step::Choice(vec![guard_steps, Vec::new()]));
                self.scopes.pop();
            }
            self.scopes.push(BTreeMap::new());
            let mut body = Vec::new();
            self.declare_pattern(&arm.pattern, &places, false, &mut body);
            let result = self.expr(&arm.body, &mut body);
            self.scopes.pop();
            bodies.push(body);
            let result = self.outlive(result, first_name);
            self.join_value(node, &mut value, result);
        }
        if !guards.is_empty() {
            // The arms after a guard look at the value again.
            steps.extend(guards);
            steps.extend(places.into_iter().map(|place| Step::Use(place, None)));
        }
        steps.push(Step::Choice(bodies));
        value
    }

    /// The variables that `steps` use.
    fn collect_vars(&self, steps: &[Step], vars: &mut BTreeSet<VarId>) {
        for step in steps {
            match step {
                Step::Use(place, _) | Step::Assign(place) | Step::Change(place) => {
                    vars.extend(reached(place, &self.vars).into_iter().map(|used| used.var));
                }
                Step::Choice(branches) => {
                    for branch in branches {
                        self.collect_vars(branch, vars);
                    }
                }
                Step::Loop(_, body) | Step::Unreached(body) => self.collect_vars(body, vars),
                Step::Declare(_) | Step::Break(_) | Step::Continue(_) | Step::Return => {}
            }
        }
    }

    /// Declares the names in `pattern`, which looks at the value in `places`.
    fn declare_pattern(
        &mut self,
        pattern: &ir::Pattern,
        places: &[Place],
        borrows: bool,
        steps: &mut Vec<Step>,
    ) {
        let part =
            |step: &str| -> Vec<Place> { places.iter().map(|place| place.child(step)).collect() };
        match &pattern.kind {
            ir::PatternKind::Var(name) => {
                self.declare_part(pattern.node, name, places, borrows, steps);
            }
            ir::PatternKind::Binding {
                name,
                pattern: inner,
            } => {
                self.declare_part(pattern.node, name, places, borrows, steps);
                self.declare_pattern(inner, places, borrows, steps);
            }
            ir::PatternKind::Or { patterns } => {
                // Every alternative binds the same names.
                for pattern in patterns {
                    self.declare_pattern(pattern, places, borrows, steps);
                }
            }
            ir::PatternKind::Variant { name, args } => {
                let payload = if name == TUPLE_PATTERN {
                    places.to_vec()
                } else {
                    part(&format!("{}.0", last_segment(name)))
                };
                if let (true, [arg]) = (name != TUPLE_PATTERN, args.as_slice()) {
                    self.declare_pattern(arg, &payload, borrows, steps);
                    return;
                }
                for (index, arg) in args.iter().enumerate() {
                    let element = payload.iter().map(|place| place.child(index.to_string()));
                    let element: Vec<_> = element.collect();
                    self.declare_pattern(arg, &element, borrows, steps);
                }
            }
            ir::PatternKind::Struct { fields, .. } => {
                for field in fields {
                    self.declare_pattern(&field.pattern, &part(&field.name), borrows, steps);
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

    /// Declares the name `node` in a pattern for the value in `places`.
    fn declare_part(
        &mut self,
        node: ir::NodeId,
        name: &str,
        places: &[Place],
        borrows: bool,
        steps: &mut Vec<Step>,
    ) {
        let known = self.scopes.last().and_then(|scope| scope.get(name));
        if let Some(var) = known.copied() {
            // Another alternative of an or-pattern has the name too.
            match self.vars[var].lenders.first() {
                Some(_) => self.vars[var].origins.extend(places.iter().cloned()),
                None => {
                    // The code generator only knows the first alternative, so
                    // the name takes its value from all of them or from none.
                    let mark = self.vars[var].binding.map(Mark::Binding);
                    steps.extend(places.iter().map(|p| Step::Use(p.clone(), mark.clone())));
                }
            }
            return;
        }
        let mut var = Var::default();
        if borrows || self.borrows.patterns.contains(&node) {
            var.origins = places.to_vec();
            var.lenders.push(Lender::Pattern(node));
            if !borrows {
                self.found.patterns.insert(node);
            }
        } else {
            var.binding = Some(node);
            let mark = Mark::Binding(node);
            let uses = places
                .iter()
                .map(|place| Step::Use(place.clone(), Some(mark.clone())));
            steps.extend(uses);
        }
        self.declare_local(name, var, steps);
    }

    fn closure(
        &mut self,
        node: ir::NodeId,
        params: &[ir::ClosureParam],
        body: &ir::Block,
        steps: &mut Vec<Step>,
    ) -> Value {
        self.captured.push((self.scopes.len(), BTreeMap::new()));
        self.scopes.push(BTreeMap::new());
        for param in params {
            let var = param.ty.map(|ty| self.param(ty)).unwrap_or_default();
            self.declare(&param.name, var);
        }
        let loops = std::mem::take(&mut self.loops);
        let mut own = Vec::new();
        self.block(body, &mut own);
        self.loops = loops;
        self.scopes.pop();
        let (_, captured) = self.captured.pop().expect("the closure was opened above");
        self.closures.push(own);
        let borrows = self.borrows.closures.contains(&node);
        let mut value = Value::default();
        if borrows {
            self.found.closures.insert(node);
            value.closures.push(node);
        }
        for (name, var) in captured {
            let place = Place::whole(var);
            value
                .references
                .extend(self.references_in(&Value::at(place.clone())));
            if let Some(kind) = self.vars[var].reference {
                let behind = place.child(REFERENCE_FIELD);
                steps.push(Step::Use(place, None));
                if kind == ReferenceKind::RefMut {
                    // Every call of the closure can change it. A name that
                    // borrows from there is older than the closure.
                    steps.push(Step::Change(behind.clone()));
                    self.mutable_references.insert(node);
                }
                value.references.push(behind);
                continue;
            }
            if borrows {
                steps.push(Step::Use(place.clone(), None));
                value.captures.push(place);
            } else {
                steps.push(Step::Use(place, Some(Mark::Capture(node, name))));
            }
        }
        value
    }
}

/// What a `for` loop goes through, if `expr` starts one.
fn for_source(expr: &ir::Expr) -> Option<&ir::Expr> {
    match &expr.kind {
        ir::ExprKind::Call { callee, args, .. } => match (&callee.kind, args.as_slice()) {
            (ir::ExprKind::Var(name), [source]) if name == FOR_ITERATOR => Some(source),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `expr` is a name such as `vec` or `std.vec`.
fn is_name_path(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Var(_) => true,
        ir::ExprKind::FieldAccess { base, .. } => is_name_path(base),
        _ => false,
    }
}

fn walk(steps: &[Step], vars: &[Var], at_exit: Live, marks: &mut Marks) {
    let mut walk = Walk {
        vars,
        at_exit,
        loops: BTreeMap::new(),
        heads: BTreeMap::new(),
        has_new_head: false,
        marks,
    };
    let live = walk.at_exit.clone();
    walk.steps(steps, live);
}

struct Walk<'a> {
    vars: &'a [Var],
    at_exit: Live,
    /// What is read after each enclosing loop, and by its next round.
    loops: BTreeMap<usize, (Live, Live)>,
    /// What each loop reads from its start on, as far as that is known. The walk goes
    /// through an outermost loop until no round adds a place, neither to it nor to a loop
    /// in it. A loop in another one never needs rounds of its own: with these the time
    /// would grow with a power of the number of levels.
    heads: BTreeMap<usize, Live>,
    /// A round added a place to one of `heads`.
    has_new_head: bool,
    marks: &'a mut Marks,
}

impl Walk<'_> {
    /// The places that are read from before `steps` on, when `live` are read
    /// after them.
    fn steps(&mut self, steps: &[Step], mut live: Live) -> Live {
        for step in steps.iter().rev() {
            match step {
                Step::Use(place, mark) => {
                    let used = reached(place, self.vars);
                    if let Some(mark) = mark {
                        let is_last = |place: &Place| {
                            let parts = live.get(&place.var);
                            let is_behind = place.path.iter().any(|step| step == REFERENCE_FIELD);
                            !is_behind && parts.is_none_or(|parts| !parts.overlaps(&place.path))
                        };
                        self.marks.record(mark, used.iter().all(is_last));
                    }
                    for place in used {
                        let parts = live.entry(place.var).or_default();
                        parts.parts.insert(place.path);
                    }
                }
                Step::Declare(var) => {
                    live.remove(var);
                }
                Step::Change(place) => self.end_borrows(place, &live),
                Step::Assign(place) if place.path.is_empty() => {
                    self.end_borrows(place, &live);
                    live.remove(&place.var);
                }
                Step::Assign(place) => {
                    self.end_borrows(place, &live);
                    live.insert(
                        place.var,
                        LiveParts {
                            parts: BTreeSet::new(),
                            all_but: Some(place.path.clone()),
                        },
                    );
                }
                Step::Choice(branches) => {
                    let mut before = Live::new();
                    for branch in branches {
                        let branch = self.steps(branch, live.clone());
                        join(&mut before, &branch);
                    }
                    live = before;
                }
                Step::Unreached(steps) => {
                    self.steps(steps, live.clone());
                }
                Step::Loop(id, body) => {
                    let after = live;
                    let is_outermost = self.loops.is_empty();
                    // Each round can only add places, and marks recorded in an
                    // earlier round are corrected by the last one.
                    live = loop {
                        if is_outermost {
                            self.has_new_head = false;
                        }
                        let before = self.round(*id, body, after.clone());
                        if !is_outermost || !self.has_new_head {
                            break before;
                        }
                    };
                }
                Step::Break(id) => live = self.loops[id].0.clone(),
                Step::Continue(id) => live = self.loops[id].1.clone(),
                Step::Return => live = self.at_exit.clone(),
            }
        }
        live
    }

    /// Walks one round of a loop. Returns what is read from the start of the loop on, when
    /// `after` is read after it.
    fn round(&mut self, id: usize, body: &[Step], after: Live) -> Live {
        let head = self.heads.get(&id).cloned().unwrap_or_default();
        self.loops.insert(id, (after, head.clone()));
        let mut next = self.steps(body, head.clone());
        self.loops.remove(&id);
        join(&mut next, &head);
        if next != head {
            self.heads.insert(id, next.clone());
            self.has_new_head = true;
        }
        next
    }

    /// The value in `changed` changes. Whatever borrows it and is still in use
    /// has to own its value.
    fn end_borrows(&mut self, changed: &Place, live: &Live) {
        let changed = reached(changed, self.vars);
        for (var, parts) in live {
            let borrower = &self.vars[*var];
            if borrower.lenders.is_empty() {
                continue;
            }
            let whole = parts.all_but.as_ref().map(|_| Path::new());
            let uses = parts.parts.iter().cloned().chain(whole).any(|path| {
                let used = reached(&Place { var: *var, path }, self.vars);
                used[1..].iter().any(|used| {
                    changed.iter().any(|changed| {
                        used.var == changed.var
                            && (used.path.starts_with(&changed.path)
                                || changed.path.starts_with(&used.path))
                    })
                })
            });
            if uses {
                self.marks.lost.extend(borrower.lenders.iter().copied());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The source with a mark before each last use: `*` where the value can be
    /// taken at once, `+` where that has to wait for the other operands, and
    /// `^name ` before a closure that is the last to use `name`. The hidden
    /// locals of `for` loops are left out.
    /// Marks the names in `pattern` that take their part of the matched value.
    fn mark_bindings(
        pattern: &ir::Pattern,
        last_uses: &LastUses,
        marks: &mut BTreeSet<(usize, String)>,
    ) {
        if last_uses.takes_part(pattern.node) {
            marks.insert((pattern.span.start, "*".to_string()));
        }
        if let ir::PatternKind::Variant { args: inner, .. }
        | ir::PatternKind::Or { patterns: inner } = &pattern.kind
        {
            for pattern in inner {
                mark_bindings(pattern, last_uses, marks);
            }
        }
    }

    fn marked(source: &str) -> String {
        let (program, diagnostics) = crate::parser::parse(source, "<memory>");
        assert!(diagnostics.is_empty(), "{source}\n{diagnostics:#?}");
        let mut program = crate::ir_builder::build(&program.expect("program"));
        let last_uses = LastUses::of_program(&program);
        let mut marks = BTreeSet::new();
        ir::visit_exprs_mut(&mut program, &mut |expr| {
            match last_uses.of_expr(expr.node) {
                Some(last_use) if !last_use.of_for_loop => {
                    let mark = if last_use.after_operands { "+" } else { "*" };
                    marks.insert((expr.span.start, mark.to_string()));
                }
                _ => {}
            }
            if let ir::ExprKind::Match {
                expr: matched,
                arms,
            } = &expr.kind
            {
                let is_step = |base: &ir::Expr| matches!(&base.kind, ir::ExprKind::Var(name) if name.starts_with(FOR_LOOP_PREFIX));
                if matches!(&matched.kind, ir::ExprKind::FieldAccess { base, .. } if is_step(base))
                {
                    return;
                }
                for arm in arms {
                    mark_bindings(&arm.pattern, &last_uses, &mut marks);
                }
            }
            for (node, name) in &last_uses.captures {
                if *node == expr.node {
                    marks.insert((expr.span.start, format!("^{name} ")));
                }
            }
        });
        let mut out = source.to_string();
        for (at, mark) in marks.into_iter().rev() {
            out.insert_str(at, &mark);
        }
        out
    }

    /// Each case is written with its marks; the pass gets it without them.
    fn check(prefix: &str, cases: &[&str]) {
        for case in cases {
            let expected = format!("{prefix}{case} }}");
            let plain = expected.replace(['*', '+'], "").replace("^a ", "");
            assert_eq!(marked(&plain), expected);
        }
    }

    const FUNCTION: &str = "fn f(a: S, b: S, c: Bool) -> S { ";

    #[test]
    fn the_last_read_on_each_path_is_the_last_use() {
        check(
            FUNCTION,
            &[
                "let x = a; let y = *a; *y",
                "if *c { *a } else { *b }",
                "if *c { g(a); }; *a",
                "if g(1) { return *a; }; g(*a); *b",
                "let x = g(a)?; *a",
                "if g(1) && g(*a) { *b } else { *b }",
                "if g(1) && g(a) { *a } else { *b }",
                "let mut x = *a; x = *b; *x",
            ],
        );
    }

    #[test]
    fn a_loop_reads_again_what_its_next_round_needs() {
        check(
            FUNCTION,
            &[
                "while c { g(a); }; *b",
                "let mut x = *a; while c { g(*x); x = g(1); }; *x",
                "loop { if c { g(*a); break; }; }; *b",
                "while c { if g(1) { continue; }; g(a); }; *b",
                "'outer: while c { while g(1) { g(*a); break 'outer; }; }; *b",
                "while c { let x = g(1); g(x); g(*x); }; *b",
                "for x in *a { g(x); g(*x); }; *b",
                "for x in a { g(*x); }; *a",
            ],
        );
    }

    #[test]
    fn parts_that_are_joined_in_any_order_are_the_same() {
        let path = |text: &str| -> Path { text.split_terminator('.').map(String::from).collect() };
        let parts = |parts: &[&str], all_but: Option<&str>| LiveParts {
            parts: parts.iter().map(|part| path(part)).collect(),
            all_but: all_but.map(path),
        };
        let all = [
            parts(&[], None),
            parts(&["a"], None),
            parts(&["a.b", "c"], None),
            parts(&[], Some("a")),
            parts(&["a"], Some("a")),
            parts(&[], Some("a.b")),
            parts(&["c"], Some("c")),
            parts(&[""], None),
        ];
        let join = |a: &LiveParts, b: &LiveParts| {
            let mut joined = a.clone();
            joined.join(b);
            joined
        };
        for a in &all {
            for b in &all {
                assert_eq!(join(a, b), join(b, a), "{a:?} {b:?}");
                assert_eq!(join(&join(a, b), a), join(a, b), "{a:?} {b:?}");
                for c in &all {
                    assert_eq!(join(&join(a, b), c), join(a, &join(b, c)));
                }
            }
        }
    }

    #[test]
    fn operands_are_taken_after_all_of_them_are_evaluated() {
        check(
            FUNCTION,
            &[
                "g(*a, *b)",
                "g(+a, a)",
                "g(+a, g(a))",
                "g(+a, { a = g(1); 2 })",
                "P { x: +a, y: a.p }",
                "g(a.p, a); *a",
            ],
        );
    }

    #[test]
    fn fields_are_used_on_their_own() {
        check(
            FUNCTION,
            &[
                "let x = *a.p; *a.q",
                "let x = a.p; *a",
                "let x = *a.p; a.p = g(1); *a",
                "let x = a.p.q; *a.p",
                "a.p = g(1); *a.q",
            ],
        );
    }

    #[test]
    fn a_match_gives_its_parts_away_only_to_the_arm_that_runs() {
        check(
            FUNCTION,
            &[
                "match a { Some(*x) => *x, None => *b }",
                "match a { Some(x) => g(*x, *a), None => *b }",
                "match a { Some(*x) if g(x) => *x, _ => *b }",
                "match a { Some(Some(*x)) => *x, _ => *b }",
                "match a { Ok(*x) | Err(x) => *x }",
                "match a { Ok(x) | Err(x) => g(*x, *a) }",
            ],
        );
    }

    #[test]
    fn a_closure_takes_what_nobody_reads_after_it() {
        check(
            FUNCTION,
            &[
                "let k = ^a || -> S { *a }; *k()",
                "let k = || -> S { *a }; *a",
                "while c { g(|| -> S { *a }); }; *b",
            ],
        );
    }

    #[test]
    fn a_method_that_changes_its_receiver_leaves_it_in_place() {
        check(
            "impl S { fn put(&mut self, x: S) -> () { self.p = g(*self.p, *x); } }\n\
             fn f(a: S, b: S) -> S { ",
            &["a.put(*b); *a", "a.put(a.p); *b"],
        );
    }
}
