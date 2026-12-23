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

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{BinOp, DISCARD_BINDING};
use crate::ir;

/// The name of tuples in patterns.
const TUPLE_PATTERN: &str = "Tuple";

/// The start of the names of the locals that the parser adds for a `for` loop.
const FOR_LOOP_PREFIX: &str = "aic_for_";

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
        let mut marks = Marks::default();
        for func in functions() {
            analyze_function(func, &mutable_methods, &mut marks);
        }
        marks.into_last_uses()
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
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    var: VarId,
    path: Path,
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
}

#[derive(Debug)]
enum Step {
    /// Reads a place. `None` for a use that can never take the value.
    Use(Place, Option<Mark>),
    /// Overwrites a place, or declares a local: a loop body declares its locals
    /// again in each round. The rest of the local stays in use: assigning to a
    /// field checks the invariant of the whole struct.
    Assign(Place),
    /// Runs one of the branches.
    Choice(Vec<Vec<Step>>),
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
struct Marks(BTreeMap<Mark, bool>);

impl Marks {
    fn record(&mut self, mark: &Mark, is_last: bool) {
        match self.0.get_mut(mark) {
            Some(known) => *known &= is_last,
            None => {
                self.0.insert(mark.clone(), is_last);
            }
        }
    }

    fn into_last_uses(self) -> LastUses {
        let mut result = LastUses::default();
        for (mark, is_last) in self.0 {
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
            }
        }
        result
    }
}

fn analyze_function(func: &ir::Function, mutable_methods: &BTreeSet<String>, marks: &mut Marks) {
    let mut lowering = Lowering {
        mutable_methods,
        scopes: vec![BTreeMap::new()],
        next_var: 0,
        for_loop_vars: BTreeSet::new(),
        loops: Vec::new(),
        next_loop: 0,
        closures: Vec::new(),
        captured: Vec::new(),
    };
    let mut at_exit = Live::new();
    for param in &func.params {
        let var = lowering.declare(&param.name);
        if param.mutable_receiver {
            // The caller reads its value after the call.
            at_exit.insert(var, LiveParts::whole());
        }
    }
    let mut steps = Vec::new();
    lowering.block(&func.body, &mut steps);
    let closures = lowering.closures;
    walk(&steps, at_exit, marks);
    for steps in closures {
        // A closure works on copies of what it captured.
        walk(&steps, Live::new(), marks);
    }
}

/// Turns the body of a function into steps.
struct Lowering<'a> {
    mutable_methods: &'a BTreeSet<String>,
    scopes: Vec<BTreeMap<String, VarId>>,
    next_var: VarId,
    for_loop_vars: BTreeSet<VarId>,
    /// The enclosing loops with their labels.
    loops: Vec<(Option<String>, usize)>,
    next_loop: usize,
    /// The bodies of the closures found so far.
    closures: Vec<Vec<Step>>,
    /// For each enclosing closure: the number of scopes outside of it, and the
    /// variables from there that it reads.
    captured: Vec<(usize, BTreeMap<String, VarId>)>,
}

impl Lowering<'_> {
    fn declare(&mut self, name: &str) -> VarId {
        let var = self.next_var;
        self.next_var += 1;
        if name.starts_with(FOR_LOOP_PREFIX) {
            self.for_loop_vars.insert(var);
        }
        self.scopes
            .last_mut()
            .expect("a function has a scope")
            .insert(name.to_string(), var);
        var
    }

    fn declare_local(&mut self, name: &str, steps: &mut Vec<Step>) {
        let var = self.declare(name);
        let path = Path::new();
        steps.push(Step::Assign(Place { var, path }));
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

    /// The place `expr` names, and the variable it starts from.
    fn place(&mut self, expr: &ir::Expr) -> Option<(Place, ir::NodeId)> {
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

    /// The place whose storage the value of `expr` still refers to. Every other
    /// expression has a value of its own.
    fn borrowed_place(&mut self, expr: &ir::Expr) -> Option<Place> {
        if let Some((place, _)) = self.place(expr) {
            return Some(place);
        }
        match &expr.kind {
            ir::ExprKind::FieldAccess { base: expr, .. }
            | ir::ExprKind::Borrow { expr, .. }
            | ir::ExprKind::Try { expr } => self.borrowed_place(expr),
            _ => None,
        }
    }

    fn block(&mut self, block: &ir::Block, steps: &mut Vec<Step>) {
        self.scopes.push(BTreeMap::new());
        for stmt in &block.stmts {
            self.stmt(stmt, steps);
        }
        if let Some(tail) = &block.tail {
            self.expr(tail, steps);
        }
        self.scopes.pop();
    }

    fn stmt(&mut self, stmt: &ir::Stmt, steps: &mut Vec<Step>) {
        match stmt {
            ir::Stmt::Let { name, expr, .. } => {
                self.expr(expr, steps);
                if name != DISCARD_BINDING {
                    self.declare_local(name, steps);
                }
            }
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                ..
            } => {
                self.expr(expr, steps);
                let Some(var) = self.lookup(target) else {
                    return;
                };
                let fields = path
                    .iter()
                    .map(|step| match step {
                        ir::PlaceProjection::Field { name, .. } => Some(name.clone()),
                        ir::PlaceProjection::Index { .. } => None,
                    })
                    .collect::<Option<Path>>();
                steps.push(match fields {
                    Some(path) if op.is_none() => Step::Assign(Place { var, path }),
                    _ => Step::Use(
                        Place {
                            var,
                            path: Path::new(),
                        },
                        None,
                    ),
                });
            }
            ir::Stmt::Expr { expr, .. } | ir::Stmt::Assert { expr, .. } => self.expr(expr, steps),
            ir::Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    self.expr(expr, steps);
                }
                steps.push(Step::Return);
            }
        }
    }

    fn expr(&mut self, expr: &ir::Expr, steps: &mut Vec<Step>) {
        if let Some((place, root)) = self.place(expr) {
            let of_for_loop = self.for_loop_vars.contains(&place.var);
            steps.push(Step::Use(
                place,
                Some(Mark::Expr {
                    node: expr.node,
                    root,
                    after_operands: false,
                    of_for_loop,
                }),
            ));
            return;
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
            ir::ExprKind::Call { callee, args, .. } => self.call(callee, args, steps),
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
            ir::ExprKind::Binary { lhs, rhs, .. } => self.operands(&[lhs, rhs], false, steps),
            ir::ExprKind::FieldAccess { base: expr, .. }
            | ir::ExprKind::Unary { expr, .. }
            | ir::ExprKind::Borrow { expr, .. }
            | ir::ExprKind::Await { expr } => self.expr(expr, steps),
            ir::ExprKind::Try { expr } => {
                self.expr(expr, steps);
                steps.push(Step::Choice(vec![vec![Step::Return], Vec::new()]));
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.expr(cond, steps);
                let branches = [then_block, else_block].map(|block| {
                    let mut branch = Vec::new();
                    self.block(block, &mut branch);
                    branch
                });
                steps.push(Step::Choice(branches.into()));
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
            }
            ir::ExprKind::Break { expr, label } => {
                if let Some(expr) = expr {
                    self.expr(expr, steps);
                }
                steps.extend(self.target_loop(label).map(Step::Break));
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
            ir::ExprKind::Match { expr, arms } => self.match_arms(expr, arms, steps),
            ir::ExprKind::Closure { params, body, .. } => {
                self.closure(expr.node, params, body, steps);
            }
            ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
                self.block(block, steps);
            }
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

    fn call(&mut self, callee: &ir::Expr, args: &[ir::Expr], steps: &mut Vec<Step>) {
        let mut operands: Vec<&ir::Expr> = Vec::with_capacity(args.len() + 1);
        // A `&mut self` method updates the receiver in its place, so the place
        // stays in use until the call returns.
        let mut updates_first = false;
        match &callee.kind {
            ir::ExprKind::Var(name) => {
                if self.lookup(name).is_some() {
                    operands.push(callee);
                } else {
                    updates_first = self.mutable_methods.contains(last_segment(name));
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
        self.operands(&operands, updates_first, steps);
    }

    /// Operands are evaluated in order, and the expression then uses their
    /// values together.
    fn operands(&mut self, operands: &[&ir::Expr], updates_first: bool, steps: &mut Vec<Step>) {
        let mut lowered: Vec<Vec<Step>> = Vec::with_capacity(operands.len());
        for operand in operands {
            let mut own = Vec::new();
            self.expr(operand, &mut own);
            lowered.push(own);
        }
        let mut read_later = BTreeSet::new();
        let mut is_read_later = vec![false; operands.len()];
        let mut borrowed = Vec::with_capacity(operands.len());
        for (index, operand) in operands.iter().enumerate().rev() {
            let place = self.borrowed_place(operand);
            is_read_later[index] = place
                .as_ref()
                .is_some_and(|place| read_later.contains(&place.var));
            collect_vars(&lowered[index], &mut read_later);
            borrowed.push(place);
        }
        borrowed.reverse();

        let mut after = Vec::new();
        for (index, own) in lowered.into_iter().enumerate() {
            let updates = updates_first && index == 0;
            let place = borrowed[index].take();
            let Some(place) = place.filter(|_| updates || is_read_later[index]) else {
                steps.extend(own);
                continue;
            };
            let is_place = matches!(own.as_slice(), [Step::Use(_, Some(_))]);
            for step in own {
                match step {
                    Step::Use(place, Some(mut mark)) if is_place => {
                        steps.push(Step::Use(place.clone(), None));
                        if let Mark::Expr { after_operands, .. } = &mut mark {
                            *after_operands = true;
                        }
                        after.push(Step::Use(place, (!updates).then_some(mark)));
                    }
                    step => steps.push(step),
                }
            }
            if !is_place {
                after.push(Step::Use(place, None));
            }
        }
        steps.extend(after);
    }

    fn match_arms(&mut self, scrutinee: &ir::Expr, arms: &[ir::MatchArm], steps: &mut Vec<Step>) {
        self.expr(scrutinee, steps);
        // The arms bind parts of the value one after another. Only when an arm
        // that starts to bind also runs can its bindings take the parts.
        let one_arm_binds = arms
            .iter()
            .all(|arm| arm.guard.is_none() && binds_after_tests(&arm.pattern));
        let mut guards = Vec::new();
        let mut bodies = Vec::with_capacity(arms.len());
        for arm in arms {
            self.scopes.push(BTreeMap::new());
            let mut body = Vec::new();
            if let Some(guard) = &arm.guard {
                let mut guard_steps = Vec::new();
                self.declare_pattern(&arm.pattern, &mut guard_steps);
                self.expr(guard, &mut guard_steps);
                guards.push(Step::Choice(vec![guard_steps, Vec::new()]));
            } else {
                self.declare_pattern(&arm.pattern, &mut body);
            }
            self.expr(&arm.body, &mut body);
            bodies.push(body);
            self.scopes.pop();
        }
        steps.extend(guards);
        if !one_arm_binds {
            if let Some(place) = self.borrowed_place(scrutinee) {
                steps.push(Step::Use(place, None));
            }
        }
        steps.push(Step::Choice(bodies));
    }

    fn declare_pattern(&mut self, pattern: &ir::Pattern, steps: &mut Vec<Step>) {
        match &pattern.kind {
            ir::PatternKind::Var(name) => {
                self.declare_local(name, steps);
            }
            ir::PatternKind::Binding { name, pattern } => {
                self.declare_local(name, steps);
                self.declare_pattern(pattern, steps);
            }
            ir::PatternKind::Or { patterns } => {
                // Every alternative binds the same names.
                for pattern in patterns {
                    self.declare_pattern(pattern, steps);
                }
            }
            ir::PatternKind::Variant { args, .. } => {
                for pattern in args {
                    self.declare_pattern(pattern, steps);
                }
            }
            ir::PatternKind::Struct { fields, .. } => {
                for field in fields {
                    self.declare_pattern(&field.pattern, steps);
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

    fn closure(
        &mut self,
        node: ir::NodeId,
        params: &[ir::ClosureParam],
        body: &ir::Block,
        steps: &mut Vec<Step>,
    ) {
        self.captured.push((self.scopes.len(), BTreeMap::new()));
        self.scopes.push(BTreeMap::new());
        for param in params {
            self.declare(&param.name);
        }
        let loops = std::mem::take(&mut self.loops);
        let mut own = Vec::new();
        self.block(body, &mut own);
        self.loops = loops;
        self.scopes.pop();
        let (_, captured) = self.captured.pop().expect("the closure was opened above");
        self.closures.push(own);
        for (name, var) in captured {
            let path = Path::new();
            steps.push(Step::Use(
                Place { var, path },
                Some(Mark::Capture(node, name)),
            ));
        }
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

/// Whether the code generator binds the names of `pattern` only after all its
/// tests succeeded, and each part of the value once.
fn binds_after_tests(pattern: &ir::Pattern) -> bool {
    let is_name = |pattern: &ir::Pattern| {
        matches!(
            pattern.kind,
            ir::PatternKind::Wildcard | ir::PatternKind::Var(_)
        )
    };
    match &pattern.kind {
        ir::PatternKind::Variant { name, args } => {
            name != TUPLE_PATTERN && args.iter().all(is_name)
        }
        ir::PatternKind::Bool(_) => true,
        _ => is_name(pattern),
    }
}

/// The variables that `steps` mention.
fn collect_vars(steps: &[Step], vars: &mut BTreeSet<VarId>) {
    for step in steps {
        match step {
            Step::Use(place, _) | Step::Assign(place) => {
                vars.insert(place.var);
            }
            Step::Choice(branches) => {
                for branch in branches {
                    collect_vars(branch, vars);
                }
            }
            Step::Loop(_, body) => collect_vars(body, vars),
            Step::Break(_) | Step::Continue(_) | Step::Return => {}
        }
    }
}

fn walk(steps: &[Step], at_exit: Live, marks: &mut Marks) {
    let mut walk = Walk {
        at_exit,
        loops: BTreeMap::new(),
        marks,
    };
    let live = walk.at_exit.clone();
    walk.steps(steps, live);
}

struct Walk<'a> {
    at_exit: Live,
    /// What is read after each enclosing loop, and by its next round.
    loops: BTreeMap<usize, (Live, Live)>,
    marks: &'a mut Marks,
}

impl Walk<'_> {
    /// The places that are read from before `steps` on, when `live` are read
    /// after them.
    fn steps(&mut self, steps: &[Step], mut live: Live) -> Live {
        for step in steps.iter().rev() {
            match step {
                Step::Use(place, mark) => {
                    let parts = live.entry(place.var).or_default();
                    if let Some(mark) = mark {
                        self.marks.record(mark, !parts.overlaps(&place.path));
                    }
                    parts.parts.insert(place.path.clone());
                }
                Step::Assign(place) if place.path.is_empty() => {
                    live.remove(&place.var);
                }
                Step::Assign(place) => {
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
                Step::Loop(id, body) => {
                    let after = live;
                    let mut head = Live::new();
                    // Each round can only add places, and marks recorded in an
                    // earlier round are corrected by the last one.
                    loop {
                        self.loops.insert(*id, (after.clone(), head.clone()));
                        let mut next = self.steps(body, head.clone());
                        join(&mut next, &head);
                        if next == head {
                            break;
                        }
                        head = next;
                    }
                    self.loops.remove(id);
                    live = head;
                }
                Step::Break(id) => live = self.loops[id].0.clone(),
                Step::Continue(id) => live = self.loops[id].1.clone(),
                Step::Return => live = self.at_exit.clone(),
            }
        }
        live
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The source with a mark before each last use: `*` where the value can be
    /// taken at once, `+` where that has to wait for the other operands, and
    /// `^name ` before a closure that is the last to use `name`. The hidden
    /// locals of `for` loops are left out.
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
                "match *a { Some(x) => *x, None => *b }",
                "match a { Some(x) => g(*x, *a), None => *b }",
                "match a { Some(x) if g(x) => *x, _ => *b }",
                "match a { Some(Some(x)) => *x, _ => *b }",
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
