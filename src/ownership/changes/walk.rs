//! The walk through one function that follows where its values come from.

use super::unread::Unread;
use super::*;
use crate::loop_clauses;

/// The longest path in a [`Value`] or in [`Flows`]. A longer one stands for the whole
/// value at this depth. Only a recursive type has such paths.
const MAX_PATH: usize = 6;

/// The most origins of one value. With more of them, a value is somewhere in each of its
/// sources.
const MAX_ORIGINS: usize = 48;

/// Whose value a change reaches.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Source {
    Param(usize),
    /// A parameter of the closure.
    ClosureParam(ir::NodeId, usize),
    /// A variable that the closure captured.
    Captured(ir::NodeId, String),
    /// A variable that the clause of a contract reads.
    OutsideOfClause(String),
    /// The value of its own that this call read from an `Arc`, a lock or a thread-local.
    Read(ir::NodeId),
}

/// The part `at` of a value is the part `path` of `source`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Origin {
    at: Vec<String>,
    pub(super) source: Source,
    pub(super) path: Vec<String>,
}

/// What a value has that the code around it did not make.
pub(super) type Value = BTreeSet<Origin>;

/// Whether one of the two parts contains the other one.
pub(super) fn overlaps(left: &[String], right: &[String]) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

fn whole(source: Source) -> Origin {
    Origin {
        at: Vec::new(),
        source,
        path: Vec::new(),
    }
}

/// The part `step` of the value.
fn project(value: &Value, step: &str) -> Value {
    let parts = value.iter().filter_map(|origin| {
        let mut origin = origin.clone();
        if origin.at.is_empty() {
            if origin.path.len() < MAX_PATH {
                origin.path.push(step.to_string());
            }
        } else if origin.at[0] == step {
            origin.at.remove(0);
        } else {
            return None;
        }
        Some(origin)
    });
    parts.collect()
}

fn project_all(value: &Value, path: &[String]) -> Value {
    let start = value.clone();
    path.iter().fold(start, |value, step| project(&value, step))
}

/// A value that has `value` in its part `path`.
fn put_at(path: &[String], value: Value) -> Value {
    let parts = value.into_iter().map(|mut origin| {
        origin.at.splice(0..0, path.iter().cloned());
        origin.at.truncate(MAX_PATH);
        origin
    });
    parts.collect()
}

fn join_values(value: &mut Value, more: Value) {
    value.extend(more);
    if value.len() > MAX_ORIGINS {
        let sources = value.iter().map(|origin| whole(origin.source.clone()));
        *value = sources.collect();
    }
}

/// How something changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum How {
    /// A `Map` or `Set` gets other entries.
    Map,
    /// The code writes through a `RefMut`, or lends it to a call.
    Written,
    /// The code calls the function value, whose type has the effect `change`.
    Called,
}

/// A change of a value that the code around it did not make.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Change {
    pub(super) span: Span,
    pub(super) source: Source,
    pub(super) path: Vec<String>,
    pub(super) how: How,
    pub(super) by: Changer,
}

/// The call that makes a change.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Changer {
    pub(super) name: String,
    /// The parameter of the function that it changes, when the program has its body.
    pub(super) param: Option<ParamOf>,
}

/// What one walk finds.
#[derive(Debug, Default)]
pub(super) struct Walked {
    pub(super) flows: Flows,
    pub(super) changes: BTreeSet<Change>,
    /// The changes of the values with [`Source::Read`].
    pub(super) changes_of_reads: BTreeSet<Unread>,
    /// Those that something can read on some path.
    pub(super) read: BTreeSet<Unread>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct State {
    unreachable: bool,
    /// The variables whose value is not empty.
    pub(super) values: BTreeMap<RootId, Value>,
    /// The changes of the values with [`Source::Read`] that nothing has read yet.
    pub(super) unread: BTreeSet<Unread>,
    /// The values with [`Source::Read`] that something else can have too.
    pub(super) kept: BTreeSet<ir::NodeId>,
}

impl State {
    fn unreachable() -> Self {
        State {
            unreachable: true,
            ..State::default()
        }
    }

    fn join(&mut self, other: State) {
        if other.unreachable {
            return;
        }
        if self.unreachable {
            *self = other;
            return;
        }
        for (root, value) in other.values {
            join_values(self.values.entry(root).or_default(), value);
        }
        self.unread.extend(other.unread);
        self.kept.extend(other.kept);
    }

    fn set(&mut self, root: RootId, value: Value) {
        match value.is_empty() {
            true => self.values.remove(&root),
            false => self.values.insert(root, value),
        };
    }
}

struct Scope {
    names: BTreeMap<String, RootId>,
    /// The number of its first variable. Later ones have larger numbers.
    first: RootId,
}

struct Frame {
    label: Option<String>,
    /// The number of scopes outside of the loop.
    depth: usize,
    breaks: State,
    continues: State,
    result: Value,
}

pub(super) struct ChangeWalker<'w, 'a> {
    pub(super) search: &'w Search<'w, 'a>,
    analysis: &'w Analysis<'a>,
    generics: BTreeSet<String>,
    /// The type of each variable, with the effects of function types.
    roots: Vec<String>,
    scopes: Vec<Scope>,
    loops: Vec<Frame>,
    /// The state at the head of each loop after its last round, by the address of the
    /// body. A loop in another loop starts from it again, so that nested loops do not
    /// repeat all rounds of the inner ones.
    heads: BTreeMap<*const ir::Block, State>,
    pub(super) state: State,
    in_closure: bool,
    in_clause: bool,
    pub(super) found: Walked,
}

impl<'w, 'a> ChangeWalker<'w, 'a> {
    pub(super) fn new(search: &'w Search<'w, 'a>, generics: &[ir::GenericParam]) -> Self {
        ChangeWalker {
            search,
            analysis: search.analysis,
            generics: generic_names(generics).into_iter().collect(),
            roots: Vec::new(),
            scopes: Vec::new(),
            loops: Vec::new(),
            heads: BTreeMap::new(),
            state: State::default(),
            in_closure: false,
            in_clause: false,
            found: Walked::default(),
        }
    }

    pub(super) fn run(mut self, func: &ir::Function) -> Walked {
        self.open_scope();
        for (index, param) in func.params.iter().enumerate() {
            let ty = self.search.type_with_effects(param.ty);
            self.bind(&param.name, ty, Value::from([whole(Source::Param(index))]));
        }
        let start = self.state.clone();
        for clause in self.search.program.own_clauses(func) {
            self.open_scope();
            let ret = self.search.type_with_effects(func.ret_type);
            self.bind("result", ret, Value::new());
            self.eval_clause(clause);
            self.scopes.pop();
        }
        self.state = start;
        let result = self.eval_block(&func.body);
        self.give_result(result);
        self.found
    }

    /// The invariant of a struct names the fields without `self`.
    pub(super) fn run_invariant(mut self, clause: &ir::Expr, fields: &[ir::Field]) -> Walked {
        self.open_scope();
        for field in fields {
            let ty = self.search.type_with_effects(field.ty);
            self.bind(&field.name, ty, Value::new());
        }
        self.eval_clause(clause);
        self.found
    }

    fn give_result(&mut self, value: Value) {
        self.give_away(&value);
        if self.in_closure || self.in_clause || self.state.unreachable {
            return;
        }
        for origin in value {
            if let Source::Param(param) = origin.source {
                let flow = (origin.at, param, origin.path);
                self.found.flows.results.insert(flow);
            }
        }
    }

    // ---- types ----

    fn expr_type(&self, expr: &ir::Expr) -> String {
        self.analysis.expr_type(expr, &|name| {
            let ty = &self.roots[self.lookup(name)?];
            Some(crate::fn_effects::erase(ty).into_owned())
        })
    }

    /// The type of `expr` with the effects of function types.
    fn type_with_effects(&self, expr: &ir::Expr) -> String {
        if let Some(ty) = self.search.checked.types_with_effects.get(&expr.node) {
            return ty.clone();
        }
        match &expr.kind {
            ir::ExprKind::Var(name) => {
                let root = self.lookup(name);
                root.map_or_else(|| self.expr_type(expr), |root| self.roots[root].clone())
            }
            ir::ExprKind::FieldAccess { base, field } => {
                let base = self.type_with_effects(base);
                let ty = self.search.part_with_effects(&base, field);
                ty.unwrap_or_else(|| self.expr_type(expr))
            }
            _ => self.expr_type(expr),
        }
    }

    fn can_change(&self, ty: &str) -> bool {
        self.search.can_change(ty, &self.generics)
    }

    // ---- variables ----

    fn lookup(&self, name: &str) -> Option<RootId> {
        let mut scopes = self.scopes.iter().rev();
        scopes.find_map(|scope| scope.names.get(name).copied())
    }

    fn open_scope(&mut self) {
        self.scopes.push(Scope {
            names: BTreeMap::new(),
            first: self.roots.len(),
        });
    }

    fn bind(&mut self, name: &str, ty: String, value: Value) {
        let value = match self.can_change(&ty) {
            true => value,
            false => Value::new(),
        };
        let root = self.roots.len();
        self.roots.push(ty);
        let scope = self.scopes.last_mut().expect("open scope");
        scope.names.insert(name.to_string(), root);
        self.state.set(root, value);
    }

    fn state_outside(&self, depth: usize) -> State {
        let mut state = self.state.clone();
        if let Some(scope) = self.scopes.get(depth) {
            state.values.split_off(&scope.first);
        }
        state
    }

    fn close_scope(&mut self) {
        self.state = self.state_outside(self.scopes.len() - 1);
        self.scopes.pop();
    }

    // ---- changes ----

    fn change(&mut self, value: &Value, how: How, span: Span, by: &Changer) {
        if self.state.unreachable {
            return;
        }
        for origin in value {
            // A clause has only one thing to say: that something from outside changes.
            let is_outside = matches!(origin.source, Source::OutsideOfClause(_));
            if self.in_clause != is_outside {
                continue;
            }
            if let Source::Read(read) = origin.source {
                self.change_read(read, &origin.path, span, by);
                continue;
            }
            if let Source::Param(param) = origin.source {
                let part = (param, origin.path.clone());
                match how {
                    How::Map => self.found.flows.changes.insert(part),
                    How::Called => self.found.flows.calls.insert(part),
                    How::Written => false,
                };
            }
            self.found.changes.insert(Change {
                span,
                source: origin.source.clone(),
                path: origin.path.clone(),
                how,
                by: by.clone(),
            });
        }
    }

    /// The code calls the function value of the type `ty`.
    fn call_function(&mut self, value: &Value, ty: &str, span: Span, name: &str) {
        let by = Changer {
            name: name.to_string(),
            param: None,
        };
        // A parameter says it in its type, so whoever passes the function decides.
        let is_changing = self.search.has_change(ty);
        let is_param = |origin: &&Origin| matches!(origin.source, Source::Param(_));
        let value = value.iter().filter(|it| is_changing || is_param(it));
        let value = value.cloned().collect();
        self.change(&value, How::Called, span, &by);
    }

    /// The code writes to `place` or lends it with `&mut`. That changes what is behind
    /// the last `RefMut` on the way.
    fn write(&mut self, place: &ir::Expr, span: Span) {
        let mut steps = ir::place_steps(place);
        let reference = steps.find_map(|step| match &step.kind {
            ir::ExprKind::FieldAccess { base, field } if field == REFERENCE_FIELD => Some(base),
            _ => None,
        });
        let Some(reference) = reference.cloned() else {
            return;
        };
        // The indexes on the way have no change that is not found anyway.
        let value = self.eval(&reference);
        self.lend(&value, span);
    }

    fn lend(&mut self, references: &Value, span: Span) {
        let is_reference = |origin: &&Origin| origin.at.is_empty();
        let changed = references.iter().filter(is_reference).cloned().collect();
        let by = Changer {
            name: String::new(),
            param: None,
        };
        self.change(&changed, How::Written, span, &by);
    }

    // ---- statements ----

    fn eval_block(&mut self, block: &ir::Block) -> Value {
        self.open_scope();
        for stmt in &block.stmts {
            self.eval_stmt(stmt);
        }
        let value = match &block.tail {
            Some(tail) => self.value_of(tail),
            None => Value::new(),
        };
        self.close_scope();
        value
    }

    fn eval_stmt(&mut self, stmt: &ir::Stmt) {
        match stmt {
            ir::Stmt::Let { name, expr, .. } if loop_clauses::is_measure(name) => {
                self.eval_clause(expr);
            }
            ir::Stmt::Let { name, ty, expr, .. } => {
                let value = self.value_of(expr);
                let of_value = self.type_with_effects(expr);
                let declared = ty.map(|ty| self.search.type_with_effects(ty));
                let declared = declared.filter(|ty| !ty.contains("<?>"));
                let has_more = crate::fn_effects::has_effects(&of_value);
                let ty = match declared {
                    Some(ty) if !has_more || crate::fn_effects::has_effects(&ty) => ty,
                    _ => of_value,
                };
                self.bind(name, ty, value);
            }
            ir::Stmt::Assign {
                target,
                path,
                expr,
                span,
                ..
            } => self.assign(target, path, expr, *span),
            ir::Stmt::Expr { expr, .. } => {
                self.value_of(expr);
            }
            ir::Stmt::Assert { expr, .. } => {
                self.eval(expr);
            }
            ir::Stmt::Return { expr, .. } => self.eval_return(expr.as_ref()),
        }
    }

    fn eval_return(&mut self, expr: Option<&ir::Expr>) {
        if let Some(expr) = expr {
            let value = self.value_of(expr);
            self.give_result(value);
        }
        self.state.unreachable = true;
    }

    /// The place has a new value now, so it is no longer a part of a parameter.
    fn assign(&mut self, target: &str, path: &[ir::PlaceProjection], expr: &ir::Expr, span: Span) {
        // The value that the place is a part of can be a guard, whose end stores it.
        let value = match path {
            [] => self.value_of(expr),
            _ => self.eval(expr),
        };
        let Some(root) = self.lookup(target) else {
            return;
        };
        let place = Place::assigned(root, path).path;
        let known = self.state.values.get(&root).cloned().unwrap_or_default();
        if let Some(end) = place.iter().rposition(|step| step == REFERENCE_FIELD) {
            let references = project_all(&known, &place[..end]);
            self.lend(&references, span);
            return;
        }
        let ty = self.roots[root].clone();
        let mut new = self.without(known, &place, &ty);
        join_values(&mut new, put_at(&place, value));
        self.state.set(root, new);
    }

    /// `value`, of the type `ty`, without its part `gone`. Nobody knows which element of
    /// a vector gets a new value, so it keeps all of them.
    fn without(&self, value: Value, gone: &[String], ty: &str) -> Value {
        if gone.iter().any(|step| step == ELEMENT_STEP) {
            return value;
        }
        let mut left = Value::new();
        for origin in value {
            if origin.at.starts_with(gone) {
                continue;
            }
            if !gone.starts_with(&origin.at) {
                left.insert(origin);
                continue;
            }
            // The other fields on the way to the part stay.
            let start = origin.at.len();
            let mut around = ty.to_string();
            for (index, step) in gone.iter().enumerate() {
                if index >= start {
                    let fields = self.analysis.fields_of(&around).unwrap_or_default();
                    for (other, _) in fields {
                        if other == *step {
                            continue;
                        }
                        let mut part = origin.clone();
                        for step in gone[start..index].iter().chain([&other]) {
                            part.at.push(step.clone());
                            part.path.push(step.clone());
                        }
                        part.path.truncate(MAX_PATH);
                        left.insert(part);
                    }
                }
                around = self.analysis.field_type(&around, step).unwrap_or_default();
            }
        }
        left
    }

    /// `clause` belongs to a contract: whatever it reads was there before.
    fn eval_clause(&mut self, clause: &ir::Expr) {
        let mut names = BTreeMap::new();
        for scope in &self.scopes {
            names.extend(scope.names.iter().map(|(name, root)| (name.clone(), *root)));
        }
        visit_expr(clause, &mut |expr| {
            if let ir::ExprKind::Var(name) = &expr.kind {
                let value = names.get(name).and_then(|root| self.state.values.get(root));
                self.look_at(&value.cloned().unwrap_or_default());
            }
        });
        let outer = self.state.clone();
        self.state.values.clear();
        for (name, root) in names {
            if self.can_change(&self.roots[root]) {
                let value = Value::from([whole(Source::OutsideOfClause(name))]);
                self.state.values.insert(root, value);
            }
        }
        let in_clause = std::mem::replace(&mut self.in_clause, true);
        self.eval(clause);
        self.in_clause = in_clause;
        self.state = outer;
    }

    // ---- expressions ----

    /// The value of a place or of a part of another value.
    fn part(&self, value: Value, expr: &ir::Expr) -> Value {
        match value.is_empty() || self.can_change(&self.expr_type(expr)) {
            true => value,
            false => Value::new(),
        }
    }

    /// The value of `expr`, which the code uses in a way that can keep it.
    fn eval(&mut self, expr: &ir::Expr) -> Value {
        let value = self.value_of(expr);
        self.give_away(&value);
        value
    }

    /// The value of `expr`. The caller says what happens with it, see `unread.rs`.
    fn value_of(&mut self, expr: &ir::Expr) -> Value {
        if let Some((collection, index)) = ir::element_read(expr) {
            let value = self.value_of(collection);
            self.eval(index);
            self.look_at(&value);
            let element = vec![ELEMENT_STEP.to_string()];
            if self.is_data_in_map(&self.expr_type(collection), &element) {
                return Value::new();
            }
            return self.part(project(&value, ELEMENT_STEP), expr);
        }
        match &expr.kind {
            ir::ExprKind::Int(..)
            | ir::ExprKind::Float(..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit => Value::new(),
            ir::ExprKind::Var(name) => {
                let root = self.lookup(name);
                let value = root.and_then(|root| self.state.values.get(&root));
                value.cloned().unwrap_or_default()
            }
            ir::ExprKind::FieldAccess { base, field } => {
                let value = self.value_of(base);
                self.part(project(&value, field), expr)
            }
            ir::ExprKind::TemplateLiteral { args, .. } => {
                for arg in args {
                    self.eval(arg);
                }
                Value::new()
            }
            ir::ExprKind::Call {
                callee,
                args,
                symbol,
                ..
            } => self.eval_call(expr, callee, args, *symbol),
            ir::ExprKind::Closure { params, body, .. } => {
                self.eval_closure(expr.node, params, body);
                Value::new()
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.eval(cond);
                let before = self.state.clone();
                let mut value = self.eval_block(then_block);
                let after_then = std::mem::replace(&mut self.state, before);
                if after_then.unreachable {
                    value.clear();
                }
                let other = self.eval_block(else_block);
                if !self.state.unreachable {
                    join_values(&mut value, other);
                }
                self.state.join(after_then);
                value
            }
            ir::ExprKind::While { cond, body, label } => {
                self.eval_loop(label.as_deref(), Some(cond), body)
            }
            ir::ExprKind::Loop { body, label } => self.eval_loop(label.as_deref(), None, body),
            ir::ExprKind::Break { expr: value, label } => {
                let value = value.as_ref().map(|value| self.value_of(value));
                if let Some(index) = self.loop_index(label.as_deref()) {
                    let state = self.state_outside(self.loops[index].depth);
                    let is_reached = !state.unreachable;
                    let frame = &mut self.loops[index];
                    frame.breaks.join(state);
                    if is_reached {
                        join_values(&mut frame.result, value.unwrap_or_default());
                    }
                }
                self.state.unreachable = true;
                Value::new()
            }
            ir::ExprKind::Continue { label } => {
                if let Some(index) = self.loop_index(label.as_deref()) {
                    let state = self.state_outside(self.loops[index].depth);
                    self.loops[index].continues.join(state);
                }
                self.state.unreachable = true;
                Value::new()
            }
            ir::ExprKind::Return { expr: value } => {
                self.eval_return(value.as_deref());
                Value::new()
            }
            ir::ExprKind::Match {
                expr: scrutinee,
                arms,
            } => self.eval_match(scrutinee, arms),
            ir::ExprKind::Binary { op, lhs, rhs } => {
                self.eval(lhs);
                let short = self.state.clone();
                self.eval(rhs);
                if matches!(op, crate::ast::BinOp::And | crate::ast::BinOp::Or) {
                    self.state.join(short);
                }
                Value::new()
            }
            ir::ExprKind::Unary { expr: inner, .. } | ir::ExprKind::Await { expr: inner } => {
                self.eval(inner);
                Value::new()
            }
            ir::ExprKind::Borrow {
                mutable,
                expr: place,
            } => {
                if *mutable {
                    self.write(place, expr.span);
                }
                let value = self.value_of(place);
                put_at(&[REFERENCE_FIELD.to_string()], value)
            }
            ir::ExprKind::Try { expr: inner } => {
                let value = self.value_of(inner);
                let ty = self.analysis.expand(&self.expr_type(inner));
                if type_args(&ty).get(1).is_some_and(|ty| self.can_change(ty)) {
                    let error = "Err.0".to_string();
                    self.give_result(put_at(
                        std::slice::from_ref(&error),
                        project(&value, &error),
                    ));
                }
                let step = match last_segment(base_of(&ty)) {
                    "Option" => "Some.0",
                    _ => "Ok.0",
                };
                self.part(project(&value, step), expr)
            }
            ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
                self.eval_block(block)
            }
            ir::ExprKind::StructInit { fields, .. } => {
                let mut value = Value::new();
                for (field, expr, _) in fields {
                    let step = match field == BOX_CELL_FIELD {
                        true => DEREF_FIELD,
                        false => field,
                    };
                    let part = self.eval(expr);
                    join_values(&mut value, put_at(&[step.to_string()], part));
                }
                value
            }
        }
    }

    /// The body of a closure runs with what it captured. The change of a captured value
    /// is a change by the closure, and by the code around it too.
    fn eval_closure(&mut self, node: ir::NodeId, params: &[ir::ClosureParam], body: &ir::Block) {
        let mut captured = Vec::new();
        for name in free_variables(params, body) {
            let Some(root) = self.lookup(&name) else {
                continue;
            };
            let value = self.state.values.get(&root);
            let mut value = value.cloned().unwrap_or_default();
            self.give_away(&value);
            if !self.in_clause {
                value.insert(whole(Source::Captured(node, name.clone())));
            }
            captured.push((name, self.roots[root].clone(), value));
        }
        let outer = self.state.clone();
        let scopes = std::mem::take(&mut self.scopes);
        let loops = std::mem::take(&mut self.loops);
        let in_closure = std::mem::replace(&mut self.in_closure, true);
        self.open_scope();
        for (name, ty, value) in captured {
            self.bind(&name, ty, value);
        }
        for (index, param) in params.iter().enumerate() {
            let ty = param.ty.map(|ty| self.search.type_with_effects(ty));
            let value = Value::from([whole(Source::ClosureParam(node, index))]);
            self.bind(&param.name, ty.unwrap_or_default(), value);
        }
        let result = self.eval_block(body);
        self.give_away(&result);
        self.in_closure = in_closure;
        self.loops = loops;
        self.scopes = scopes;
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

    /// Each round can only add origins at the head of the loop, so what an earlier round
    /// found is in a later one too.
    fn eval_loop(
        &mut self,
        label: Option<&str>,
        cond: Option<&ir::Expr>,
        body: &ir::Block,
    ) -> Value {
        let mut head = self.state.clone();
        if let Some(known) = self.heads.get(&std::ptr::from_ref(body)) {
            head.join(known.clone());
        }
        let first = self.roots.len();
        for round in 1.. {
            self.state = head.clone();
            // The variables of the body get the same numbers in each round.
            self.roots.truncate(first);
            self.loops.push(Frame {
                label: label.map(str::to_string),
                depth: self.scopes.len(),
                breaks: State::unreachable(),
                continues: State::unreachable(),
                result: Value::new(),
            });
            let mut exit = State::unreachable();
            if let Some(cond) = cond {
                let (invariants, cond) = loop_clauses::condition(cond);
                for invariant in invariants {
                    self.eval_clause(invariant);
                }
                self.eval(cond);
                if !matches!(cond.kind, ir::ExprKind::Bool(true)) {
                    exit = self.state.clone();
                }
            }
            self.eval_block(body);
            let frame = self.loops.pop().expect("loop frame");
            let mut next = head.clone();
            next.join(std::mem::take(&mut self.state));
            next.join(frame.continues);
            exit.join(frame.breaks);
            if next == head || round == MAX_LOOP_ROUNDS {
                self.heads.insert(body, head);
                self.state = exit;
                return frame.result;
            }
            head = next;
        }
        unreachable!("the last round returns")
    }

    fn eval_match(&mut self, scrutinee: &ir::Expr, arms: &[ir::MatchArm]) -> Value {
        let matched = self.value_of(scrutinee);
        let ty = self.type_with_effects(scrutinee);
        let mut pending = std::mem::take(&mut self.state);
        let mut after = State::unreachable();
        let mut result = Value::new();
        for arm in arms {
            self.state = pending.clone();
            self.open_scope();
            self.bind_pattern(&arm.pattern, &matched, &ty);
            if let Some(guard) = &arm.guard {
                self.eval(guard);
                pending.join(self.state_outside(self.scopes.len() - 1));
            }
            let value = self.value_of(&arm.body);
            if !self.state.unreachable {
                join_values(&mut result, value);
            }
            self.close_scope();
            after.join(std::mem::take(&mut self.state));
        }
        self.state = if arms.is_empty() { pending } else { after };
        result
    }

    fn bind_pattern(&mut self, pattern: &ir::Pattern, value: &Value, ty: &str) {
        match &pattern.kind {
            ir::PatternKind::Var(name) => self.bind_name(name, value, ty),
            ir::PatternKind::Binding {
                name,
                pattern: inner,
            } => {
                self.bind_name(name, value, ty);
                self.bind_pattern(inner, value, ty);
            }
            ir::PatternKind::Or { patterns } => {
                for alternative in patterns {
                    self.bind_pattern(alternative, value, ty);
                }
            }
            ir::PatternKind::Variant { name, args } if name == TUPLE_PATTERN => {
                self.bind_elements(args, value, ty);
            }
            ir::PatternKind::Variant { name, args } => {
                let step = format!("{}.0", last_segment(name));
                let payload = self.search.part_with_effects(ty, &step);
                let payload = payload.unwrap_or_default();
                let part = project(value, &step);
                match args.as_slice() {
                    [arg] => self.bind_pattern(arg, &part, &payload),
                    args => self.bind_elements(args, &part, &payload),
                }
            }
            ir::PatternKind::Struct { fields, .. } => {
                for field in fields {
                    let part_ty = self.search.part_with_effects(ty, &field.name);
                    let part = project(value, &field.name);
                    self.bind_pattern(&field.pattern, &part, &part_ty.unwrap_or_default());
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

    fn bind_elements(&mut self, elements: &[ir::Pattern], value: &Value, ty: &str) {
        for (index, element) in elements.iter().enumerate() {
            let step = index.to_string();
            let part_ty = self.search.part_with_effects(ty, &step);
            let part = project(value, &step);
            self.bind_pattern(element, &part, &part_ty.unwrap_or_default());
        }
    }

    /// The alternatives of an or-pattern bind the same name.
    fn bind_name(&mut self, name: &str, value: &Value, ty: &str) {
        let scope = self.scopes.last().expect("open scope");
        let known = scope.names.get(name);
        let known = known.and_then(|root| self.state.values.get(root));
        let mut value = value.clone();
        if let Some(known) = known.cloned() {
            join_values(&mut value, known);
        }
        self.bind(name, ty.to_string(), value);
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
        let called =
            self.search
                .called(expr, symbol, &|name| self.lookup(name).is_some(), &|expr| {
                    self.expr_type(expr)
                });
        let (targets, operands) = match called {
            Called::Value => {
                let function = self.eval(callee);
                let ty = self.type_with_effects(callee);
                let args: Vec<_> = args.iter().map(|arg| (arg, self.eval(arg))).collect();
                self.call_function(&function, &ty, expr.span, &name);
                for (arg, value) in args {
                    self.pass(arg, &value);
                }
                return Value::new();
            }
            Called::Variant => return self.eval_variant(&name, args),
            Called::Functions { targets, operands } => (targets, operands),
        };
        let of_map = matches!(targets.as_slice(), [target]
            if self.search.stored_reads.is_of_map(*target));
        let values: Vec<_> = operands
            .iter()
            .map(|operand| match of_map {
                true => self.value_of(operand),
                false => self.eval(operand),
            })
            .collect();
        if of_map {
            self.use_in_map_function(expr, targets[0], &values);
        }
        if targets.is_empty() && matches!(name.as_str(), FOR_ITERATOR | FOR_NEXT) {
            // The value is its own iterator.
            return values.into_iter().next().unwrap_or_default();
        }
        self.call(expr, &name, &targets, &operands, &values)
    }

    fn call(
        &mut self,
        expr: &ir::Expr,
        name: &str,
        targets: &[ir::SymbolId],
        operands: &[&ir::Expr],
        values: &[Value],
    ) -> Value {
        for (operand, value) in operands.iter().zip(values) {
            self.pass(operand, value);
        }
        let search = self.search;
        let mut result = Value::new();
        for target in targets {
            let Some(info) = self.analysis.functions.get(target) else {
                continue;
            };
            let receiver = info.func.params.first().zip(operands.first());
            if let Some((_, place)) = receiver.filter(|(param, _)| param.mutable_receiver) {
                self.write(place, place.span);
            }
            let flows = search.flows_of(*target);
            for (param, path) in &flows.changes {
                let (Some(operand), Some(value)) = (operands.get(*param), values.get(*param))
                else {
                    continue;
                };
                let by = Changer {
                    name: name.to_string(),
                    param: Some((*target, *param)),
                };
                let changed = project_all(value, path);
                self.change(&changed, How::Map, operand.span, &by);
            }
            for (param, path) in &flows.calls {
                let (Some(operand), Some(value)) = (operands.get(*param), values.get(*param))
                else {
                    continue;
                };
                let mut ty = self.type_with_effects(operand);
                for step in path {
                    ty = search.part_with_effects(&ty, step).unwrap_or_default();
                }
                let called = project_all(value, path);
                self.call_function(&called, &ty, operand.span, name);
            }
            for (at, param, path) in &flows.results {
                let (Some(operand), Some(value)) = (operands.get(*param), values.get(*param))
                else {
                    continue;
                };
                if !self.is_data_in_map(&self.type_with_effects(operand), path) {
                    let part = put_at(at, project_all(value, path));
                    join_values(&mut result, part);
                }
            }
        }
        if search.stored_reads.is_reader(targets) {
            self.read_again(expr.node);
            result.insert(whole(Source::Read(expr.node)));
        }
        self.part(result, expr)
    }

    /// The function of `std.map` or `std.set` gets `values`. When it changes one of them, it
    /// returns that one and does not say what was in it.
    fn use_in_map_function(&mut self, expr: &ir::Expr, function: ir::SymbolId, values: &[Value]) {
        let flows = self.search.flows_of(function);
        let can_keep = self.can_change(&self.expr_type(expr));
        for (index, value) in values.iter().enumerate() {
            let is_changed = flows.changes.iter().any(|(param, _)| *param == index);
            if is_changed {
                continue;
            }
            match can_keep {
                true => self.give_away(value),
                false => self.look_at(value),
            }
        }
    }

    /// Whether the part `path` of a value of type `ty` is a value of a map that is data.
    /// Nothing can change it there: a program has only copies of it.
    fn is_data_in_map(&self, ty: &str, path: &[String]) -> bool {
        let mut ty = ty.to_string();
        for step in path {
            let expanded = self.analysis.expand(&ty);
            if step == ELEMENT_STEP && short_name(&expanded) == "Map" {
                ty = type_args(&expanded).pop().unwrap_or_default();
                if !self.analysis.holds(&ty, &self.generics).any() {
                    return true;
                }
            } else {
                let part = self.search.part_with_effects(&ty, step);
                ty = part.unwrap_or_default();
            }
        }
        false
    }

    /// A call gets the operand. With a `RefMut` it can change what is behind it.
    fn pass(&mut self, operand: &ir::Expr, value: &Value) {
        let is_new = matches!(operand.kind, ir::ExprKind::Borrow { .. });
        if value.is_empty() || is_new {
            return;
        }
        let ty = self.analysis.expand(&self.expr_type(operand));
        if short_name(&ty) == "RefMut" {
            self.lend(value, operand.span);
        }
    }

    fn eval_variant(&mut self, name: &str, args: &[ir::Expr]) -> Value {
        let payload = format!("{}.0", last_segment(name));
        let mut value = Value::new();
        for (index, arg) in args.iter().enumerate() {
            let mut path = vec![payload.clone()];
            if args.len() > 1 {
                path.push(index.to_string());
            }
            let part = self.eval(arg);
            join_values(&mut value, put_at(&path, part));
        }
        value
    }
}
