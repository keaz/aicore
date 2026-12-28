//! Values that a program reads in the place where a `Map` keeps them: `map.get(m, key)` and
//! `m[key]`.
//!
//! Each read is a hidden local that stands for the elements of the map, so a name for the
//! value leads to it. Two things give the value an owner at the read itself, as if `map.get`
//! made a copy ([`Owners::reads`]):
//!
//! - The map changes while an operand or a `match` still needs the value, which has no name
//!   that could own it ([`Liveness::own`]).
//! - The program keeps the whole value on each path that uses it. It needs an owner anyway,
//!   and a map that other threads can reach gives one with each read. A second one is
//!   waste ([`Lowering::kept_reads`]).
//!
//! # Several names for one map
//!
//! A change reaches the reads of the map that it names. After `let a = v[0]; let b = v[0];`,
//! `a` and `b` are the same map, and nothing in the code says so. These rules keep a value
//! that is read through one name from a change through the other one:
//!
//! - A variable that stands for a value which something else keeps ([`NameFor::KeptValue`])
//!   gives each value that it reads an owner, and so does a map without a name
//!   ([`Lowering::stays_in_map`]).
//! - A change through such a variable, through a parameter or through a map without a name
//!   concerns each read of a map with this type, unless the read has the same variable
//!   ([`Step::Elsewhere`]). The caller can give a function the same map twice.
//! - Any function can get a map from a `ThreadLocal` and change it. So each read of a map
//!   type that a `ThreadLocal` of the program can hold gives an owner, as before.
//!
//! - A closure that captured a `RefMut` can change what is behind it when it runs, and only
//!   the caller of a function knows which closure that is. So a call that runs a closure, or
//!   hands one on, concerns each read of a map that such a closure of the program can reach
//!   ([`Lowering::change_in_closures`]). A map that a closure captured itself has no other
//!   name (`E1327`, `E1277`).
//!
//! An `Arc`, a lock and a channel need no rule. The runtime marks each map in them, and a
//! read of a marked map makes an owner.

use super::*;

/// The functions that put a value into a `ThreadLocal`.
const THREAD_LOCAL_INTRINSICS: [&str; 2] =
    ["aic_conc_tl_new_intrinsic", "aic_conc_tl_set_intrinsic"];

/// What the rest of the function does with a value: some paths leave it alone, some look at
/// it, and some keep all of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Uses {
    looks: bool,
    keeps: bool,
}

/// The uses on all paths from here, for each read that has some. `None` when no path goes
/// on.
type After = Option<BTreeMap<RootId, Uses>>;

fn join(left: After, right: After) -> After {
    let (Some(mut joined), Some(right)) = (left.clone(), right.clone()) else {
        return left.or(right);
    };
    for (root, uses) in right {
        let known = joined.entry(root).or_default();
        known.looks |= uses.looks;
        known.keeps |= uses.keeps;
    }
    Some(joined)
}

impl DataAnalysis<'_> {
    /// See the field `in_thread_locals`. Only two functions of the runtime put a value into
    /// a `ThreadLocal`. The instances of the generic functions that call them, directly or
    /// through others, have the types.
    pub(super) fn find_thread_locals(&mut self, instances: &[ir::GenericInstantiation]) {
        let functions = &self.analysis.functions;
        let mut makers: BTreeSet<ir::SymbolId> = functions
            .iter()
            .filter(|(_, info)| THREAD_LOCAL_INTRINSICS.contains(&info.func.name.as_str()))
            .map(|(symbol, _)| *symbol)
            .collect();
        if makers.is_empty() {
            return;
        }
        let mut callers = Vec::new();
        for (symbol, info) in functions {
            if info.func.generics.is_empty() || info.func.is_intrinsic {
                continue;
            }
            let mut called = BTreeSet::new();
            visit_block(&info.func.body, &mut |expr| {
                if let ir::ExprKind::Call { symbol, .. } = &expr.kind {
                    called.extend(*symbol);
                }
            });
            callers.push((*symbol, called));
        }
        loop {
            let known = makers.len();
            for (symbol, called) in &callers {
                if !called.is_disjoint(&makers) {
                    makers.insert(*symbol);
                }
            }
            if makers.len() == known {
                break;
            }
        }
        for symbol in makers {
            let of_symbol = instances.iter().filter(|it| it.symbol == Some(symbol));
            let types: Vec<String> = of_symbol.flat_map(|it| it.type_args.clone()).collect();
            // A generic function without an instance has no caller. A method has none
            // either way, so it can hold each type.
            if types.is_empty() && functions[&symbol].func.name.contains("::") {
                self.in_thread_locals.insert(String::new());
            }
            self.in_thread_locals.extend(types);
        }
    }

    /// See the field `in_closures`.
    pub(super) fn find_changing_closures(&mut self, checked: &TypecheckOutput) {
        let behind = |ty: &str| {
            let ty = self.analysis.expand(ty);
            let is_mutable = short_name(&ty) == "RefMut";
            type_args(&ty).pop().filter(|_| is_mutable)
        };
        let mut found = BTreeSet::new();
        for (symbol, info) in &self.analysis.functions {
            if (self.reached.as_ref()).is_some_and(|reached| !reached.contains(symbol)) {
                continue;
            }
            let params = info.func.params.iter();
            let params = params.map(|param| self.analysis.type_of_id(param.ty));
            // The types behind all references of the function, and behind those that a
            // closure captured. The target of an assignment has a name and no type.
            let mut all: BTreeSet<String> = params.filter_map(|ty| behind(&ty)).collect();
            let mut captured_types = BTreeSet::new();
            let mut assigns = false;
            visit_block(&info.func.body, &mut |expr| {
                let ty = checked.expr_types.get(&expr.node);
                all.extend(ty.and_then(|ty| behind(ty)));
                let ir::ExprKind::Closure { params, body, .. } = &expr.kind else {
                    return;
                };
                let of_params = params.iter().filter_map(|param| param.ty);
                all.extend(of_params.filter_map(|ty| behind(&self.analysis.type_of_id(ty))));
                let captured = free_variables(params, body);
                assigns |= assigns_in(body, &captured);
                visit_block(body, &mut |expr| {
                    assigns |= blocks_of(expr).any(|block| assigns_in(block, &captured));
                    if matches!(&expr.kind, ir::ExprKind::Var(name) if captured.contains(name)) {
                        let ty = checked.expr_types.get(&expr.node);
                        captured_types.extend(ty.and_then(|ty| behind(ty)));
                    }
                });
            });
            let generics = generics_of(info.func);
            let types = if assigns { all } else { captured_types };
            // The names of the type parameters mean nothing elsewhere.
            found.extend(
                types
                    .into_iter()
                    .map(|ty| match has_type_param(&ty, &generics) {
                        true => String::new(),
                        false => ty,
                    }),
            );
        }
        self.in_closures = found;
    }

    /// Whether a value of type `ty` can be a map of type `map`, or have one in it. All
    /// type parameters can stand for each type.
    fn can_hold_map(&self, ty: &str, map: &str, generics: &BTreeSet<String>) -> bool {
        let mut open = Vec::new();
        self.can_hold_map_in(ty, map, generics, &mut open)
    }

    fn can_hold_map_in(
        &self,
        ty: &str,
        map: &str,
        generics: &BTreeSet<String>,
        open: &mut Vec<String>,
    ) -> bool {
        let ty = self.analysis.expand(ty);
        let is_unknown = |ty: &str| {
            ty.is_empty() || ty.contains("<?>") || generics.contains(ty) || ty.starts_with("dyn ")
        };
        let short = short_name(&ty);
        if ty == map || is_unknown(&ty) || short == "Fn" || open.len() > 24 {
            return true;
        }
        if self.category(&ty, generics) == ValueCategory::Plain || open.contains(&ty) {
            return false;
        }
        let args = type_args(&ty);
        if short == "Map" && short_name(map) == "Map" {
            let is_open = |ty: &String| has_type_param(ty, generics);
            let mut pairs = args.iter().zip(type_args(map));
            if pairs.all(|(left, right)| *left == right || is_open(left) || is_open(&right)) {
                return true;
            }
        }
        open.push(ty.clone());
        let parts = self.analysis.parts_of(short, &args).unwrap_or_default();
        let mut parts = args.iter().chain(&parts);
        let found = parts.any(|part| self.can_hold_map_in(part, map, generics, open));
        open.pop();
        found
    }
}

/// Whether a statement of `block` itself assigns to one of `names`, or to a part of it.
fn assigns_in(block: &ir::Block, names: &BTreeSet<String>) -> bool {
    let mut stmts = block.stmts.iter();
    stmts.any(|stmt| matches!(stmt, ir::Stmt::Assign { target, .. } if names.contains(target)))
}

/// The blocks that `expr` has directly.
fn blocks_of(expr: &ir::Expr) -> impl Iterator<Item = &ir::Block> {
    let (first, second) = match &expr.kind {
        ir::ExprKind::If {
            then_block,
            else_block,
            ..
        } => (Some(then_block), Some(else_block)),
        ir::ExprKind::While { body, .. }
        | ir::ExprKind::Loop { body, .. }
        | ir::ExprKind::Closure { body, .. }
        | ir::ExprKind::UnsafeBlock { block: body }
        | ir::ExprKind::Block { block: body } => (Some(body), None),
        _ => (None, None),
    };
    first.into_iter().chain(second)
}

/// Whether one of the names in `ty` is in `generics`.
fn has_type_param(ty: &str, generics: &BTreeSet<String>) -> bool {
    ty.split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|name| generics.contains(name))
}

impl Liveness<'_, '_> {
    /// A value of type `ty` changes through one of several names. The values that later code
    /// reads from a map need an owner when that map can be in it. The changes through the
    /// locals `known` have their own step.
    pub(super) fn lose_reads(&mut self, ty: &str, known: &BTreeSet<RootId>, live: &Live) {
        let lowering = self.lowering;
        for (read, through) in live.keys() {
            if lowering.is_read_elsewhere(read.root, ty, known) {
                self.own(through.unwrap_or(read.root), &mut BTreeSet::new());
            }
        }
    }
}

impl Lowering<'_> {
    /// Whether `local` is a value of a map that a change of a value of type `ty` can
    /// concern, when the change is not one of the locals `known`.
    fn is_read_elsewhere(&self, local: RootId, ty: &str, known: &BTreeSet<RootId>) -> bool {
        let read = &self.locals[local];
        read.map_read.is_some()
            && !(self.bases(&Place::root(local)).iter()).all(|base| known.contains(&base.root))
            && self.data.can_hold_map(ty, &read.map_type, &self.generics)
    }

    /// Whether `steps` change a map elsewhere that `value` was read from.
    pub(super) fn is_changed_in(&self, value: &Value, steps: &[Step]) -> bool {
        steps.iter().any(|step| match step {
            Step::Elsewhere(ty, known) => value.places.iter().any(|place| {
                let places = self.read_with(place);
                let mut roots = places.iter().map(|(place, _)| place.root);
                roots.any(|root| self.is_read_elsewhere(root, ty, known))
            }),
            Step::Choice(branches) => branches.iter().any(|it| self.is_changed_in(value, it)),
            Step::Loop(_, body) => self.is_changed_in(value, body),
            _ => false,
        })
    }

    /// The value in `place` changes or goes away. When the variable is not the only way to
    /// it, this concerns other maps than the ones that `place` names.
    pub(super) fn change_elsewhere(&self, place: &Place, out: &mut Vec<Step>) {
        let bases = self.bases(place);
        let names = bases.iter().map(|base| self.locals[base.root].name_for);
        if names.clone().all(|name_for| name_for.is_none()) {
            return;
        }
        let known = match names.max() {
            Some(Some(NameFor::KeptValue)) => BTreeSet::new(),
            _ => bases.iter().map(|base| base.root).collect(),
        };
        let ty = self.place_type(place).unwrap_or_default();
        if !ty.is_empty() && self.is_untracked(&ty) {
            return;
        }
        out.push(Step::Elsewhere(ty, known));
    }

    /// A call runs closures with the references `lent`, or hands them on. Whoever has them
    /// can change the values behind them until the call returns.
    pub(super) fn change_in_closures(&self, lent: &[Lent], out: &mut Vec<Step>) {
        let mut types = BTreeSet::new();
        for lent in lent {
            match lent {
                Lent::Place { place, is_mutable } => {
                    let ty = is_mutable.then(|| self.place_type(place).unwrap_or_default());
                    types.extend(ty.filter(|ty| ty.is_empty() || !self.is_untracked(ty)));
                }
                Lent::InParam(_) | Lent::InClosureParam => {
                    types.extend(self.data.in_closures.iter().cloned());
                }
            }
        }
        let steps = types.into_iter();
        out.extend(steps.map(|ty| Step::Elsewhere(ty, BTreeSet::new())));
    }

    /// Whether a value that a call reads from `map` can stay there: each change of the map
    /// has to be visible.
    pub(super) fn stays_in_map(&self, map: Option<&ir::Expr>, value: Option<&Value>) -> bool {
        let (Some(map), Some(value)) = (map, value) else {
            return false;
        };
        let bases = value.places.iter().flat_map(|place| self.bases(place));
        let mut roots = bases.map(|base| base.root).peekable();
        let has_place = !value.owned && roots.peek().is_some();
        let ty = self.data.analysis.expand(&self.expr_type(map));
        has_place
            && roots.all(|root| self.locals[root].name_for != Some(NameFor::KeptValue))
            && !(self.data.in_thread_locals.iter())
                .any(|held| self.data.can_hold_map(held, &ty, &self.generics))
    }

    /// The value of the call `node`, which reads an element of `map` and leaves it there.
    pub(super) fn read_in_map(
        &mut self,
        node: ir::NodeId,
        (map, map_type): (Value, &str),
        ty: &str,
        span: Span,
        out: &mut Vec<Step>,
    ) -> Value {
        let mut value = self.part(&map, ELEMENT, ty, span);
        if value.places.is_empty() {
            return value;
        }
        let local = self.new_local("", ty, LocalKind::Owned);
        self.locals[local].origins = std::mem::take(&mut value.places);
        self.locals[local].branches = value.branches.clone();
        self.locals[local].map_read = Some(node);
        self.locals[local].map_type = self.data.analysis.expand(map_type);
        out.push(Step::Begin(Place::root(local)));
        value.places.push(Place::root(local));
        value
    }

    /// The reads whose whole value the program keeps on each path that uses it.
    pub(super) fn kept_reads(&self) -> BTreeSet<ir::NodeId> {
        let mut kept = BTreeSet::new();
        if self.locals.iter().any(|local| local.map_read.is_some()) {
            for steps in &self.bodies {
                self.uses_after(
                    steps,
                    Some(BTreeMap::new()),
                    &mut BTreeMap::new(),
                    &mut kept,
                );
            }
        }
        kept
    }

    /// The uses from the start of `steps`, when `after` has those behind them. `loops` has
    /// what comes after each open loop and what comes with its next turn. The reads in
    /// `steps` that need an owner go into `kept`.
    fn uses_after(
        &self,
        steps: &[Step],
        mut after: After,
        loops: &mut BTreeMap<usize, (After, After)>,
        kept: &mut BTreeSet<ir::NodeId>,
    ) -> After {
        for step in steps.iter().rev() {
            match step {
                Step::Read(place, _) | Step::Change(place, _) => {
                    self.use_place(place, false, &mut after);
                }
                Step::Keep(index) => {
                    let keep = &self.keeps[*index];
                    for place in &keep.places {
                        self.use_place(place, !keep.grows && !keep.can_be_lent, &mut after);
                    }
                }
                Step::Begin(place) if place.path.is_empty() => {
                    let uses = after.as_mut().and_then(|after| after.remove(&place.root));
                    let is_kept = uses.is_some_and(|uses| uses.keeps && !uses.looks);
                    kept.extend(self.locals[place.root].map_read.filter(|_| is_kept));
                }
                Step::Begin(_)
                | Step::Write(_)
                | Step::Elsewhere(..)
                | Step::Move(_)
                | Step::Source(_) => {}
                Step::Choice(branches) => {
                    let branches = branches.iter();
                    after = branches
                        .map(|branch| self.uses_after(branch, after.clone(), loops, kept))
                        .fold(None, join);
                }
                Step::Loop(number, body) => {
                    let mut head = None;
                    loop {
                        loops.insert(*number, (after.clone(), head.clone()));
                        // Only the last turn knows all uses.
                        let mut found = BTreeSet::new();
                        let turn = self.uses_after(body, head.clone(), loops, &mut found);
                        let next = join(head.clone(), turn);
                        if next == head {
                            kept.extend(found);
                            break;
                        }
                        head = next;
                    }
                    loops.remove(number);
                    after = head;
                }
                Step::Break(number) => {
                    after = loops.get(number).and_then(|(after, _)| after.clone());
                }
                Step::Continue(number) => {
                    after = loops.get(number).and_then(|(_, next)| next.clone());
                }
                Step::Return => after = Some(BTreeMap::new()),
                Step::Stop => after = None,
            }
        }
        after
    }

    /// Something uses the value in `place`, and with it the values that it stands for.
    fn use_place(&self, place: &Place, is_kept: bool, after: &mut After) {
        let Some(after) = after else {
            return;
        };
        self.follow(place, &mut BTreeSet::new(), &mut |found, local| {
            if local.map_read.is_some() {
                // `map.get` returns an `Option`.
                let is_whole = found.path.is_empty() || found.path == ["Some.0"];
                let uses = match is_kept && is_whole {
                    // What came before on this path does not matter then.
                    true => Uses {
                        looks: false,
                        keeps: true,
                    },
                    false => {
                        let known = after.get(&found.root).copied().unwrap_or_default();
                        Uses {
                            looks: known.looks || !known.keeps,
                            keeps: known.keeps,
                        }
                    }
                };
                after.insert(found.root, uses);
            }
            &local.captures
        });
    }
}
