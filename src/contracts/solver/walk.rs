//! The walk through a function: from its code to the questions for the solver.
//!
//! The walk goes once through the body, in the order in which the program does.
//! A [`State`] says which condition leads to a place and which value each name
//! has there. Where two ways meet, a value is one or the other. A place that the
//! walk does not know the value of gets a new free name, so the solver tries each
//! value of its type.

use std::collections::{BTreeMap, BTreeSet};

use self::values::{number, Clauses, Equality, Source};
use super::program::{Constant, Data, DataName, Type, TypeArgs, TypedProgram};
use super::terms::{Domain, Term, Terms};
use super::{Contract, Place};
use crate::ast::{
    BinOp, IntPatternValue as ExactInt, UnaryOp, CAST_BUILTIN_PREFIX, DISPLAY_BUILTIN,
    FOR_RANGE_STEP_BUILTIN, REFERENCE_FIELD,
};
use crate::const_eval::{ConstValue, IntKind};
use crate::contracts::calls::all_args;
use crate::contracts::old::{old_value, old_values};
use crate::contracts::places::Kind;
use crate::contracts::rounds::Question;
use crate::contracts::text;
use crate::ir;
use crate::loop_clauses::{condition, measure};
use crate::ownership::FOR_ITERATOR;
use crate::quantifiers::{quantifier, Domain as Values, Quantifier};
use crate::span::Span;
use crate::totality::{for_each_child, range_for_loop, Child};

mod operations;
mod values;

pub(super) use self::operations::{operations, returned, Operation, Operations, Returned};
pub(super) use self::values::Value;

/// A longer expression is cut in a message.
const MAX_TEXT: usize = 60;
/// The most expressions in the body of a function that the walk puts in the place
/// of a call.
const MAX_INLINED: usize = 200;
/// The most expressions that all calls in one function bring in.
const MAX_INLINED_IN_ALL: usize = 5_000;

/// A name that the program can use at a place.
#[derive(Debug, Clone)]
struct Local {
    name: String,
    value: Value,
    is_mutable: bool,
    /// Something else can write to it: a `&mut` reference or a closure.
    is_shared: bool,
}

/// What is true at a place that the program can get to.
#[derive(Debug, Clone)]
struct State {
    /// The condition under which the program gets here.
    path: Term,
    locals: Vec<Local>,
}

/// A way out of a function or a loop.
struct Exit {
    state: State,
    value: Value,
}

struct LoopExits<'p> {
    label: Option<&'p String>,
    /// How many names the program can use around the loop.
    scope: usize,
    exits: Vec<Exit>,
    /// The ways to the next round that a `continue` takes.
    continues: Vec<Exit>,
}

/// A clause that the solver has to prove.
pub(super) struct Obligation<'p> {
    pub(super) place: Place<'p>,
    pub(super) clause: &'p ir::Expr,
    /// True when the program gets to the clause, and it is false or panics.
    pub(super) is_open: Term,
    /// True when the program gets to the clause, and it is false.
    pub(super) is_broken: Term,
}

/// The questions about one function.
pub(super) struct Questions<'p> {
    pub(super) terms: Terms,
    /// The parameters of the function, with free names for their parts.
    pub(super) params: Vec<(&'p ir::Param, Value)>,
    /// True when the invariants of all structs in the parameters are true. This is
    /// no fact for a proof: after a panic, a `drop` method or the code that opens a
    /// lock again can get a struct whose invariant is false.
    pub(super) invariants: Term,
    pub(super) obligations: Vec<Obligation<'p>>,
}

/// Collects the clauses that `func` has to fulfill, without those that `is_proved`
/// knows about.
pub(super) fn questions<'p>(
    program: &TypedProgram<'p>,
    is_proved: &dyn Fn(Contract<'p>, &'p ir::Expr) -> bool,
    func: &'p ir::Function,
) -> Questions<'p> {
    let mut walk = Walk::new(program, is_proved, func, Terms::default());
    let (params, invariants) = walk.params(func, &[]);
    walk.function(func);
    Questions {
        terms: walk.terms,
        params,
        invariants,
        obligations: walk.obligations,
    }
}

/// Two versions of a function with the same arguments.
pub(super) struct Both<'p> {
    pub(super) terms: Terms,
    pub(super) params: Vec<(&'p ir::Param, Value)>,
    /// The invariants of all structs in the parameters are true.
    pub(super) invariants: Term,
    /// True when both versions accept the arguments and return, and the results are not the
    /// same. `None` when the walk does not know how to compare the results.
    pub(super) differs: Option<Term>,
    /// True when both versions accept the arguments and only one of them returns.
    pub(super) one_returns: Term,
}

/// Walks through `old` and then through `new`, which have parameters and results of the same
/// types.
pub(super) fn both<'p>(
    old: (&TypedProgram<'p>, &'p ir::Function),
    new: (&TypedProgram<'p>, &'p ir::Function),
) -> Both<'p> {
    let is_proved = |_: Contract<'p>, _: &'p ir::Expr| true;
    let mut walk = Walk::new(old.0, &is_proved, old.1, Terms::default());
    let (params, invariants) = walk.params(old.1, &[]);
    let of_old = walk.ways(old.1);
    let values = params.iter().map(|(_, value)| value.clone());
    let values = values.collect::<Vec<_>>();
    let mut walk = Walk::new(new.0, &is_proved, new.1, walk.terms);
    walk.params(new.1, &values);
    let of_new = walk.ways(new.1);
    let same = walk.equal(&of_old.value, &of_new.value, Equality::OfParts);
    let terms = &mut walk.terms;
    let accepted = terms.and(of_old.accepted, of_new.accepted);
    let both_return = terms.and(of_old.returns, of_new.returns);
    let both_return = terms.and(accepted, both_return);
    let differs = match both_return {
        Term::Bool(false) => Some(both_return),
        _ => same.map(|same| {
            let is_other = terms.not(same);
            terms.and(both_return, is_other)
        }),
    };
    let same_way = terms.equal(of_old.returns, of_new.returns);
    let other_way = terms.not(same_way);
    let one_returns = terms.and(accepted, other_way);
    Both {
        terms: walk.terms,
        params,
        invariants,
        differs,
        one_returns,
    }
}

/// How a function ends.
struct Ways {
    /// True when the function accepts its arguments.
    accepted: Term,
    /// True when it returns, and then its result.
    returns: Term,
    value: Value,
}

struct Walk<'p, 'c> {
    program: &'c TypedProgram<'p>,
    is_proved: &'c dyn Fn(Contract<'p>, &'p ir::Expr) -> bool,
    terms: Terms,
    /// `None` when the program cannot get to the present place.
    state: Option<State>,
    returns: Vec<Exit>,
    loops: Vec<LoopExits<'p>>,
    obligations: Vec<Obligation<'p>>,
    /// The operations that can stop the program. `None` when nobody asks about them.
    operations: Option<Vec<Operation>>,
    /// The operand of the last `await`.
    awaited: Option<ir::NodeId>,
    /// The type of the value in the last `match`.
    matched_type: Type,
    return_type: Type,
    /// The types behind the type parameters of the present function.
    type_args: TypeArgs,
    /// The walk is in the contract or the body of a called function. That function
    /// has the obligations there.
    is_inside_call: bool,
    /// The functions whose bodies the walk is in.
    open_functions: Vec<ir::SymbolId>,
    /// The call in the function of the question whose body the walk is in.
    inlined_call: Option<String>,
    /// How many expressions of called functions the walk can still go through.
    room: usize,
    /// How many expressions a function has. `None` when it stays a call.
    sizes: BTreeMap<ir::SymbolId, Option<usize>>,
    /// How many quantifiers are around the present place.
    quantifiers: usize,
}

impl<'p, 'c> Walk<'p, 'c> {
    fn new(
        program: &'c TypedProgram<'p>,
        is_proved: &'c dyn Fn(Contract<'p>, &'p ir::Expr) -> bool,
        func: &'p ir::Function,
        terms: Terms,
    ) -> Self {
        Self {
            program,
            is_proved,
            terms,
            state: Some(State {
                path: Term::Bool(true),
                locals: Vec::new(),
            }),
            returns: Vec::new(),
            loops: Vec::new(),
            obligations: Vec::new(),
            operations: None,
            awaited: None,
            matched_type: Type::unknown(),
            return_type: program.type_with_id(func.ret_type, &TypeArgs::new()),
            type_args: TypeArgs::new(),
            is_inside_call: false,
            open_functions: vec![func.symbol],
            inlined_call: None,
            room: MAX_INLINED_IN_ALL,
            sizes: BTreeMap::new(),
            quantifiers: 0,
        }
    }

    /// Binds the parameters of `func` to `values`, or to any values when there are none. The
    /// second result is true when the invariants in them are.
    fn params(
        &mut self,
        func: &'p ir::Function,
        values: &[Value],
    ) -> (Vec<(&'p ir::Param, Value)>, Term) {
        let mut params = Vec::new();
        let mut invariants = Term::Bool(true);
        for (index, param) in func.params.iter().enumerate() {
            let ty = self.program.type_with_id(param.ty, &self.type_args);
            let value = match values.get(index) {
                Some(value) => value.clone(),
                None => self.fresh(&ty, &Source::Argument),
            };
            let are_true = self.clauses(&value, Clauses::Invariants);
            invariants = self.terms.and(invariants, are_true);
            // No code can change a part of a value that fulfills the condition of its type.
            let is_possible = self.clauses(&value, Clauses::Conditions);
            match self.terms.is_known(is_possible) {
                Term::Bool(true) => self.assume(is_possible),
                _ => invariants = self.terms.and(invariants, is_possible),
            }
            params.push((param, value.clone()));
            self.bind(&param.name, value, param.mutable_receiver);
        }
        (params, invariants)
    }

    fn ways(&mut self, func: &'p ir::Function) -> Ways {
        let (accepted, mut exits) = self.function(func);
        for exit in &mut exits {
            exit.state.locals.clear();
        }
        let (state, value) = self.join(exits);
        Ways {
            accepted,
            returns: state.map_or(Term::Bool(false), |state| state.path),
            value,
        }
    }

    /// The condition under which the function accepts its arguments, and the ways on which
    /// it returns with a result that its `ensures` clauses allow.
    fn function(&mut self, func: &'p ir::Function) -> (Term, Vec<Exit>) {
        // The calls in a clause of the trait are questions about the trait.
        let (has_requires, ensures_count) = self.program.clauses_of_trait(func);
        for clause in func.requires_clauses() {
            self.is_inside_call = has_requires;
            self.require(clause, None);
        }
        self.is_inside_call = false;
        let Some(accepted) = self.path() else {
            return (Term::Bool(false), Vec::new());
        };
        let clauses = func.ensures_clauses();
        let mut panics = Vec::new();
        for clause in &clauses {
            let Some(before) = self.path() else {
                return (accepted, Vec::new());
            };
            for (name, value) in self.old_values(clause) {
                self.bind(&name, value, false);
            }
            let after = self.path().unwrap_or(Term::Bool(false));
            let is_past = self.terms.not(after);
            panics.push(self.terms.and(before, is_past));
        }
        let scope = self.scope();
        let result = match func.default_method {
            // Each `impl` has a body.
            ir::DefaultMethod::Contract => self.any(&self.return_type.clone(), "result"),
            _ => self.block(&func.body),
        };
        self.return_value(result, func.body.tail.as_deref());
        let mut ends = Vec::new();
        for exit in std::mem::take(&mut self.returns) {
            self.state = Some(exit.state);
            // The parameters and the old values. Only `&mut self` can have another
            // value now.
            self.leave_scope(scope);
            self.bind("result", exit.value.clone(), false);
            for (index, clause) in clauses.iter().enumerate() {
                let is_proved = (self.is_proved)(Contract::Function(func), clause);
                self.is_inside_call = index < ensures_count;
                self.require(clause, (!is_proved).then_some(Place::Return));
            }
            self.is_inside_call = false;
            let value = exit.value;
            ends.extend(self.state.take().map(|state| Exit { state, value }));
        }
        // A clause whose old value panics is not proved.
        for (clause, panics) in clauses.into_iter().zip(panics) {
            let mut known = self.obligations.iter_mut();
            if let Some(known) = known.find(|known| std::ptr::eq(known.clause, clause)) {
                known.is_open = self.terms.or(known.is_open, panics);
            }
        }
        (accepted, ends)
    }

    /// The names and the present values for each `old(e)` in `clause`.
    fn old_values(&mut self, clause: &'p ir::Expr) -> Vec<(String, Value)> {
        let values = old_values(clause).into_iter();
        let values = values.map(|old| (old.name.to_string(), self.value(old.value)));
        values.collect()
    }

    /// The program goes on only when `clause` is true. This is a question for the
    /// solver when the clause has a `place`.
    fn require(&mut self, clause: &'p ir::Expr, place: Option<Place<'p>>) {
        let Some(before) = self.path() else {
            return;
        };
        let value = self.condition(clause);
        let after = self.path().unwrap_or(Term::Bool(false));
        self.assume(value);
        let Some(place) = place else {
            return;
        };
        self.ask(place, clause, before, after, value);
    }

    /// Asks the solver about `clause`, which has the value `value`. `before` leads to it,
    /// and `after` is the path when it did not panic.
    fn ask(
        &mut self,
        place: Place<'p>,
        clause: &'p ir::Expr,
        before: Term,
        after: Term,
        value: Term,
    ) {
        let is_true = self.terms.and(after, value);
        let is_not_true = self.terms.not(is_true);
        let is_open = self.terms.and(before, is_not_true);
        let is_false = self.terms.not(value);
        let is_broken = self.terms.and(after, is_false);
        // The program gets to the clause on more than one way.
        let known = self
            .obligations
            .iter_mut()
            .find(|known| known.place.site() == place.site() && std::ptr::eq(known.clause, clause));
        match known {
            Some(known) => {
                known.is_open = self.terms.or(known.is_open, is_open);
                known.is_broken = self.terms.or(known.is_broken, is_broken);
            }
            None => self.obligations.push(Obligation {
                place,
                clause,
                is_open,
                is_broken,
            }),
        }
    }

    fn path(&self) -> Option<Term> {
        self.state.as_ref().map(|state| state.path)
    }

    /// The program goes on only when `cond` is true.
    fn assume(&mut self, cond: Term) {
        if let Some(state) = &mut self.state {
            state.path = self.terms.and(state.path, cond);
            if state.path == Term::Bool(false) {
                self.state = None;
            }
        }
    }

    /// The state when `cond` is false. The walk goes on with the other one.
    fn split(&mut self, cond: Term) -> Option<State> {
        let start = self.state.clone();
        let opposite = self.terms.not(cond);
        self.assume(opposite);
        let other = std::mem::replace(&mut self.state, start);
        self.assume(cond);
        other
    }

    /// The place where the `exits` meet, and the value there.
    fn join(&mut self, exits: Vec<Exit>) -> (Option<State>, Value) {
        let mut joined: Option<Exit> = None;
        for first in exits.into_iter().rev() {
            joined = Some(match joined {
                None => first,
                Some(second) => {
                    let is_first = first.state.path;
                    let locals = first.state.locals.into_iter().zip(second.state.locals);
                    let locals = locals.map(|(a, b)| Local {
                        value: self.choose(is_first, a.value, b.value),
                        is_shared: a.is_shared || b.is_shared,
                        ..a
                    });
                    let locals = locals.collect();
                    let path = self.terms.or(is_first, second.state.path);
                    Exit {
                        state: State { path, locals },
                        value: self.choose(is_first, first.value, second.value),
                    }
                }
            });
        }
        match joined {
            Some(exit) => (Some(exit.state), exit.value),
            None => (None, Value::Other),
        }
    }

    fn bind(&mut self, name: &str, value: Value, is_mutable: bool) {
        if let Some(state) = &mut self.state {
            state.locals.push(Local {
                name: name.to_string(),
                value,
                is_mutable,
                is_shared: false,
            });
        }
    }

    fn scope(&self) -> usize {
        self.state.as_ref().map_or(0, |state| state.locals.len())
    }

    fn leave_scope(&mut self, scope: usize) {
        if let Some(state) = &mut self.state {
            state.locals.truncate(scope);
        }
    }

    fn local(&mut self, name: &str) -> Option<&mut Local> {
        let locals = &mut self.state.as_mut()?.locals;
        locals.iter_mut().rev().find(|local| local.name == name)
    }

    fn type_of(&self, expr: &ir::Expr) -> Type {
        self.program.type_of(expr, &self.type_args)
    }

    fn type_with_id(&self, id: ir::TypeId) -> Type {
        self.program.type_with_id(id, &self.type_args)
    }

    /// The source of the value of `text`. A message is about code that the reader
    /// sees in the function, so inside of another function it is the call.
    fn place(&self, text: String) -> Source {
        match &self.inlined_call {
            Some(call) => Source::Code(call.clone()),
            None => Source::Place(text),
        }
    }

    /// Any value of the type `ty`, for the expression `text`.
    fn any(&mut self, ty: &Type, text: &str) -> Value {
        let source = self.place(text.to_string());
        self.fresh(ty, &source)
    }

    /// Any value of the type of `expr`.
    fn unknown(&mut self, expr: &ir::Expr) -> Value {
        self.any(&self.type_of(expr), &short_text(expr))
    }

    /// Any value of the type of `expr`, when its code returns at all.
    fn unknown_code(&mut self, expr: &ir::Expr) -> Value {
        let ty = self.type_of(expr);
        self.may_return(expr);
        if ty == Type::Never {
            self.state = None;
        }
        self.any(&ty, &short_text(expr))
    }

    /// [`Self::unknown_code`] for an operation of the language with `operands`. The reader
    /// knows what `x >= 1.0` does, so the reason is the type that the solver does not know.
    fn unknown_operation<'e>(
        &mut self,
        expr: &ir::Expr,
        operands: impl IntoIterator<Item = &'e ir::Expr>,
    ) -> Value {
        let mut types = operands.into_iter().map(|operand| self.type_of(operand));
        let opaque = types.find_map(|ty| self.program.opaque_type(&ty, &|_| true));
        match opaque.filter(|_| self.type_of(expr) != Type::Never) {
            Some(opaque) => self.opaque_operation(expr, opaque),
            None => self.unknown_code(expr),
        }
    }

    /// Any value of the type of `expr`, an operation with a value of the type `opaque`.
    fn opaque_operation(&mut self, expr: &ir::Expr, opaque: DataName) -> Value {
        let source = self.opaque(opaque);
        let returns = self.terms.free(Domain::Bool, source.unknown());
        self.assume(returns);
        self.fresh(&self.type_of(expr), &source)
    }

    fn opaque(&self, ty: DataName) -> Source {
        let call = self.inlined_call.clone();
        Source::Opaque { ty, call }
    }

    fn may_return(&mut self, expr: &ir::Expr) {
        let code = self.inlined_call.clone();
        let code = Source::Code(code.unwrap_or_else(|| short_text(expr)));
        let returns = self.terms.free(Domain::Bool, code.unknown());
        self.assume(returns);
    }

    /// The `value` of `expr` in a place of the type `ty`.
    fn moved(&mut self, value: Value, ty: &Type, expr: &ir::Expr) -> Value {
        let source = self.place(short_text(expr));
        self.converted(value, ty, &source)
    }

    fn block(&mut self, block: &'p ir::Block) -> Value {
        let scope = self.scope();
        for stmt in &block.stmts {
            if self.state.is_none() {
                return Value::Other;
            }
            self.stmt(stmt);
        }
        let value = match &block.tail {
            Some(tail) => self.value(tail),
            None => Value::Unit,
        };
        self.leave_scope(scope);
        value
    }

    fn stmt(&mut self, stmt: &'p ir::Stmt) {
        match stmt {
            ir::Stmt::Let {
                symbol,
                name,
                mutable,
                ty,
                pattern,
                expr,
                ..
            } => {
                let mut value = self.value(expr);
                let ty = match ty {
                    Some(ty) => self.type_with_id(*ty),
                    None => match self.program.type_of_binding(*symbol, &self.type_args) {
                        Type::Other(_) => value.ty(),
                        ty => ty,
                    },
                };
                value = self.moved(value, &ty, expr);
                if let Some(pattern) = pattern {
                    self.pattern(pattern, value.clone());
                }
                self.bind(name, value, *mutable);
            }
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                span,
            } => self.assign(target, path, *op, expr, *span),
            ir::Stmt::Expr { expr, .. } => {
                self.value(expr);
            }
            ir::Stmt::Return { expr, .. } => self.return_expr(expr.as_ref()),
            ir::Stmt::Assert { expr, .. } => {
                let cond = self.condition(expr);
                self.assume(cond);
            }
        }
    }

    fn assign(
        &mut self,
        target: &'p str,
        path: &[ir::PlaceProjection],
        op: Option<BinOp>,
        expr: &'p ir::Expr,
        span: Span,
    ) {
        let new = self.value(expr);
        let writes_target = names_written(self.program, expr).contains(target);
        self.check_stores(target, path);
        let path = path.iter().map(|step| match step {
            ir::PlaceProjection::Field { name, .. } => name.clone(),
            // The walk knows nothing about elements.
            ir::PlaceProjection::Index { .. } => "[]".to_string(),
        });
        let path = path.collect::<Vec<_>>();
        let place = [&[target.to_string()], path.as_slice()].concat().join(".");
        let old = self.local(target).and_then(|local| local.value.part(&path));
        let Some(old) = old.cloned() else {
            // An element. Nothing keeps its new value.
            let old = op.and_then(|op| Some((op, self.changed_element(&new, &place)?)));
            if let Some((op, old)) = old {
                self.operation(op, old, new, expr, span);
            }
            return;
        };
        let ty = old.ty();
        let value = match (op, old) {
            (_, Value::Other) => return,
            (Some(op), old @ Value::Int { .. }) => match self.operation(op, old, new, expr, span) {
                Some(value) if !writes_target => value,
                _ => self.any(&ty, &place),
            },
            (Some(_), _) => self.any(&ty, &place),
            (None, _) => self.moved(new, &ty, expr),
        };
        self.write(target, &path, value, expr, span);
    }

    /// The program writes `value` to the part of `name` at the end of `path`. The
    /// write has the node of `source`.
    fn write(
        &mut self,
        name: &str,
        path: &[String],
        value: Value,
        source: &'p ir::Expr,
        span: Span,
    ) {
        if let Some(local) = self.local(name) {
            local.value.set(path, value);
        }
        // The program checks the structs around the place, from the inside out.
        for length in (0..path.len()).rev() {
            let whole = self.name(name, source);
            if let Some(around) = whole.part(&path[..length]).cloned() {
                self.check_invariant(&around, source.node, span, true);
            }
        }
    }

    /// The program checks the invariant of the struct `value` at `node`.
    fn check_invariant(&mut self, value: &Value, node: ir::NodeId, span: Span, is_write: bool) {
        let Value::Struct { ty, fields } = value else {
            return;
        };
        let Some((owner, clause)) = self.program.invariant(ty) else {
            return;
        };
        let is_proved = (self.is_proved)(Contract::Struct(owner), clause)
            || (!is_write && self.program.proved_values.contains(&node));
        let is_question = !self.is_inside_call && !is_proved;
        let place = is_question.then_some(Place::Struct {
            node,
            span,
            is_write,
            owner,
        });
        let args = self.program.args_of(owner, ty);
        self.with_names(fields.clone(), args, |walk| walk.require(clause, place));
    }

    /// Runs `work` in other code, which sees only `names`.
    fn with_names<R>(
        &mut self,
        names: Vec<(String, Value)>,
        args: TypeArgs,
        work: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let state = self.state.as_mut();
        let locals = state.map_or(Vec::new(), |state| std::mem::take(&mut state.locals));
        for (name, value) in names {
            self.bind(&name, value, false);
        }
        let args = std::mem::replace(&mut self.type_args, args);
        let was_inside = std::mem::replace(&mut self.is_inside_call, true);
        let result = work(self);
        self.is_inside_call = was_inside;
        self.type_args = args;
        if let Some(state) = &mut self.state {
            state.locals = locals;
        }
        result
    }

    fn return_expr(&mut self, expr: Option<&'p ir::Expr>) {
        let value = expr.map_or(Value::Unit, |expr| self.value(expr));
        self.return_value(value, expr);
    }

    /// The function returns `value`, which `expr` gives.
    fn return_value(&mut self, value: Value, expr: Option<&ir::Expr>) {
        let value = match expr {
            Some(expr) => self.moved(value, &self.return_type.clone(), expr),
            None => value,
        };
        self.returns.extend({
            let state = self.state.take();
            state.map(|state| Exit { state, value })
        });
    }

    /// The value of `expr` as a condition.
    fn condition(&mut self, expr: &'p ir::Expr) -> Term {
        let value = self.value(expr);
        match self.moved(value, &Type::Bool, expr) {
            Value::Bool(term) => term,
            _ => unreachable!("a `Bool`"),
        }
    }

    fn value(&mut self, expr: &'p ir::Expr) -> Value {
        if self.state.is_none() {
            return Value::Other;
        }
        match self.program.constant_of_type(expr.node) {
            Some(ConstValue::Int {
                value,
                kind: Some(kind),
            }) => {
                return Value::Int {
                    term: Term::Int(*value),
                    kind: *kind,
                };
            }
            Some(ConstValue::Bool(value)) => return Value::Bool(Term::Bool(*value)),
            _ => {}
        }
        if let Some(element) = self.element(expr) {
            return element;
        }
        match &expr.kind {
            ir::ExprKind::Int(value, _) => match self.type_of(expr) {
                Type::Int(kind) => Value::Int {
                    term: Term::Int(ExactInt::from(*value)),
                    kind,
                },
                _ => Value::Other,
            },
            ir::ExprKind::Bool(value) => Value::Bool(Term::Bool(*value)),
            ir::ExprKind::Unit => Value::Unit,
            ir::ExprKind::Float(..) | ir::ExprKind::Char(_) | ir::ExprKind::String(_) => {
                Value::Other
            }
            ir::ExprKind::Var(name) => self.name(name, expr),
            ir::ExprKind::Unary { op, expr: inner } => self.unary(*op, inner, expr),
            ir::ExprKind::Binary { op, lhs, rhs } => match op {
                BinOp::And | BinOp::Or => self.logic(*op, lhs, rhs),
                _ => {
                    let (a, b) = (self.value(lhs), self.value(rhs));
                    if self.state.is_none() {
                        return Value::Other;
                    }
                    match self.operation(*op, a, b, expr, expr.span) {
                        Some(value) => value,
                        None => self.unknown_operation(expr, [&**lhs, &**rhs]),
                    }
                }
            },
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                let cond = self.condition(cond);
                let other = self.split(cond);
                let mut exits = Vec::new();
                let value = self.block(then_block);
                exits.extend(self.exit(value, expr));
                self.state = other;
                let value = self.block(else_block);
                exits.extend(self.exit(value, expr));
                self.meet(exits)
            }
            ir::ExprKind::Match {
                expr: matched,
                arms,
            } => self.match_arms(expr, matched, arms),
            ir::ExprKind::While { cond, body, label } => {
                self.repeat(expr, Some(cond), body, label.as_ref())
            }
            ir::ExprKind::Loop { body, label } => self.repeat(expr, None, body, label.as_ref()),
            ir::ExprKind::Break { expr, label } => {
                let value = expr.as_ref().map_or(Value::Unit, |it| self.value(it));
                let state = self.state.take();
                if let (Some(frame), Some(mut state)) = (self.frame(label.as_ref()), state) {
                    state.locals.truncate(frame.scope);
                    frame.exits.push(Exit { state, value });
                }
                Value::Other
            }
            ir::ExprKind::Continue { label } => {
                let state = self.state.take();
                if let (Some(frame), Some(mut state)) = (self.frame(label.as_ref()), state) {
                    state.locals.truncate(frame.scope);
                    let value = Value::Unit;
                    frame.continues.push(Exit { state, value });
                }
                Value::Other
            }
            ir::ExprKind::Return { expr } => {
                self.return_expr(expr.as_deref());
                Value::Other
            }
            ir::ExprKind::Block { block } | ir::ExprKind::UnsafeBlock { block } => {
                match old_value(expr) {
                    Some(old) => self.name(old.name, old.named),
                    None => match quantifier(expr) {
                        Some(parts) => self.quantified(expr, block, &parts),
                        None => self.block(block),
                    },
                }
            }
            ir::ExprKind::Call {
                callee,
                args,
                symbol,
                ..
            } => self.call(expr, callee, args, *symbol),
            ir::ExprKind::Closure { params, body, .. } => {
                self.closure(params, body);
                Value::Other
            }
            // Nothing changes the value while a `Ref` to it is there.
            ir::ExprKind::Borrow {
                mutable: false,
                expr,
            } => self.value(expr),
            ir::ExprKind::Borrow {
                mutable: true,
                expr,
            } => {
                self.value(expr);
                self.share(root_name(expr));
                Value::Other
            }
            ir::ExprKind::Await { expr: operand } => {
                self.awaited = Some(operand.node);
                match self.value(operand) {
                    Value::Other => self.unknown_code(expr),
                    result => result,
                }
            }
            ir::ExprKind::Try { expr: operand } => self.tried(expr, operand),
            ir::ExprKind::TemplateLiteral { args, .. } => {
                for arg in args {
                    self.value(arg);
                }
                self.unknown_operation(expr, [expr])
            }
            ir::ExprKind::StructInit { fields, .. } => self.struct_literal(expr, fields),
            ir::ExprKind::FieldAccess { base, field } => {
                let base = self.value(base);
                if let Some(part) = self.field_of_list(&base, field) {
                    return part;
                }
                let part = match field.as_str() {
                    // The value of a `Ref` stands for the value behind it.
                    REFERENCE_FIELD => Some(&base),
                    _ => base.part(std::slice::from_ref(field)),
                };
                match part {
                    None | Some(Value::Other) => self.unknown(expr),
                    Some(part) => part.clone(),
                }
            }
        }
    }

    /// Ends the present way through `expr` with `value`.
    fn exit(&mut self, value: Value, expr: &ir::Expr) -> Option<Exit> {
        // Each way can know only a part of a type: `Ok(1)` and `Err(true)`.
        let value = match self.type_of(expr) {
            ty @ Type::Data(_) => self.moved(value, &ty, expr),
            _ => value,
        };
        let state = self.state.take()?;
        Some(Exit { state, value })
    }

    /// Goes on where the `exits` meet.
    fn meet(&mut self, exits: Vec<Exit>) -> Value {
        let (state, value) = self.join(exits);
        self.state = state;
        value
    }

    /// Whether `base` in `base.name(..)` is the path of a module and not a value.
    fn is_module(&mut self, base: &ir::Expr) -> bool {
        match &base.kind {
            ir::ExprKind::Var(name) => {
                self.local(name).is_none() && self.program.constant(name).is_none()
            }
            ir::ExprKind::FieldAccess { base, .. } => self.is_module(base),
            _ => false,
        }
    }

    fn name(&mut self, name: &str, expr: &ir::Expr) -> Value {
        if let Some(local) = self.local(name) {
            let (value, is_shared) = (local.value.clone(), local.is_shared);
            return match is_shared {
                true => self.any(&value.ty(), name),
                false => value,
            };
        }
        let Some(Constant { value, ty }) = self.program.constant(name) else {
            return self.unknown(expr);
        };
        let ty = self.program.type_with_id(ty, &TypeArgs::new());
        self.constant(value, &ty, expr)
    }

    /// The `value` of a constant. The compiler works it out, so it cannot panic.
    fn constant(&mut self, value: &'p ir::Expr, ty: &Type, expr: &ir::Expr) -> Value {
        let state = self.state.clone();
        let known = self.with_names(Vec::new(), TypeArgs::new(), |walk| walk.value(value));
        self.state = state;
        self.moved(known, ty, expr)
    }

    /// A struct or a tuple with the `fields` of a literal.
    fn struct_literal(
        &mut self,
        expr: &'p ir::Expr,
        fields: &'p [(String, ir::Expr, Span)],
    ) -> Value {
        let values = fields.iter().map(|(name, field, _)| {
            let value = self.value(field);
            (name, field, value)
        });
        let mut values = values.collect::<Vec<_>>();
        if self.state.is_none() {
            return Value::Other;
        }
        let Type::Data(ty) = self.type_of(expr) else {
            return Value::Other;
        };
        let Data::Struct { def, fields } = self.program.data(&ty) else {
            return Value::Other;
        };
        let mut parts = Vec::new();
        for (index, (name, field_ty)) in fields.into_iter().enumerate() {
            let default = || def?.fields.get(index)?.default_value.as_ref();
            let given = values.iter().position(|(given, ..)| **given == name);
            let part = match (given.map(|given| values.swap_remove(given)), default()) {
                (Some((_, field, value)), _) => self.moved(value, &field_ty, field),
                (None, Some(default)) => self.constant(default, &field_ty, default),
                (None, None) => self.any(&field_ty, &name),
            };
            parts.push((name, part));
        }
        let value = Value::Struct { ty, fields: parts };
        self.check_invariant(&value, expr.node, expr.span, false);
        value
    }

    /// `operand?`: a `None` or an `Err` goes to the caller as it is.
    fn tried(&mut self, expr: &'p ir::Expr, operand: &'p ir::Expr) -> Value {
        let value = self.value(operand);
        if self.state.is_none() {
            return Value::Other;
        }
        let value = self.moved(value, &self.type_of(operand), operand);
        let found = match &value {
            Value::Enum { ty, variant, .. } => {
                let index = self.program.variant(ty, "Some");
                let index = index.or_else(|| self.program.variant(ty, "Ok"));
                index.map(|index| (index, *variant))
            }
            _ => None,
        };
        let goes_on = match found {
            Some((index, variant)) => self.terms.equal(variant, number(index)),
            None => match self.any(&Type::Bool, &short_text(operand)) {
                Value::Bool(goes_on) => goes_on,
                _ => unreachable!("a `Bool`"),
            },
        };
        let other = self.split(goes_on);
        let start = std::mem::replace(&mut self.state, other);
        let mut rest = value;
        let mut inside = None;
        if let (Value::Enum { payloads, .. }, Some((index, _))) = (&mut rest, found) {
            inside = payloads[index].take();
        }
        self.return_value(rest, Some(expr));
        self.state = start;
        match inside {
            None | Some(Value::Other) => self.unknown(expr),
            Some(inside) => inside,
        }
    }

    fn logic(&mut self, op: BinOp, lhs: &'p ir::Expr, rhs: &'p ir::Expr) -> Value {
        let left = self.condition(lhs);
        // The right side runs only when the left one does not decide.
        let needs_right = match op {
            BinOp::And => left,
            _ => self.terms.not(left),
        };
        let other = self.split(needs_right);
        let right = self.condition(rhs);
        let value = Value::Bool(Term::Bool(op == BinOp::Or));
        let mut exits = Vec::new();
        exits.extend(self.exit(Value::Bool(right), rhs));
        exits.extend(other.map(|state| Exit { state, value }));
        self.meet(exits);
        Value::Bool(match op {
            BinOp::And => self.terms.and(left, right),
            _ => self.terms.or(left, right),
        })
    }

    fn unary(&mut self, op: UnaryOp, operand: &'p ir::Expr, expr: &ir::Expr) -> Value {
        match (op, self.value(operand)) {
            (UnaryOp::Not, Value::Bool(term)) => Value::Bool(self.terms.not(term)),
            (UnaryOp::Neg, Value::Int { term, kind }) => {
                let zero = Term::Int(ExactInt::from(0u128));
                let term = self.terms.arithmetic(BinOp::Sub, zero, term);
                self.fitting(term, kind, Some((Kind::Overflow, expr.span)))
            }
            _ => self.unknown_operation(expr, [operand]),
        }
    }

    /// `a op b`, or `None` when the solver does not know the operation. `&&` and
    /// `||` are not among them. The program names `span` when the operation stops it.
    fn operation(
        &mut self,
        op: BinOp,
        a: Value,
        b: Value,
        expr: &ir::Expr,
        span: Span,
    ) -> Option<Value> {
        match (a, b) {
            (a, b) if matches!(op, BinOp::Eq | BinOp::Ne) => {
                let equal = self.equal(&a, &b, Equality::OfProgram)?;
                Some(Value::Bool(match op {
                    BinOp::Eq => equal,
                    _ => self.terms.not(equal),
                }))
            }
            (Value::Int { term: a, .. }, Value::Int { term: b, .. }) if op.is_comparison() => {
                Some(Value::Bool(self.terms.compare(op, a, b)))
            }
            (
                Value::Int { term: a, kind },
                Value::Int {
                    term: b,
                    kind: other,
                },
            ) if kind == other => {
                let what = match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mul => Kind::Overflow,
                    BinOp::Div | BinOp::Mod => {
                        let zero = Term::Int(ExactInt::from(0u128));
                        let can_divide = self.terms.compare(BinOp::Ne, b, zero);
                        self.check_operation(Kind::Division, span, can_divide);
                        if self.state.is_none() {
                            return Some(self.unknown(expr));
                        }
                        Kind::Division
                    }
                    _ if op.is_shift() => {
                        self.check_shift(span, b, kind.bits);
                        return None;
                    }
                    _ => return None,
                };
                let term = self.terms.arithmetic(op, a, b);
                Some(self.fitting(term, kind, Some((what, span))))
            }
            _ => None,
        }
    }

    /// The result `term` of an operation, which panics when it does not fit. `place` is an
    /// operation of the program, and not one that the compiler added.
    fn fitting(&mut self, term: Term, kind: IntKind, place: Option<(Kind, Span)>) -> Value {
        let fits = self.terms.fits(term, kind);
        match place {
            Some((what, span)) => self.check_operation(what, span, fits),
            None => self.assume(fits),
        }
        Value::Int { term, kind }
    }

    fn match_arms(
        &mut self,
        expr: &'p ir::Expr,
        matched: &'p ir::Expr,
        arms: &'p [ir::MatchArm],
    ) -> Value {
        let value = self.value(matched);
        let scope = self.scope();
        let mut exits = Vec::new();
        for (index, arm) in arms.iter().enumerate() {
            if self.state.is_none() {
                break;
            }
            self.matched_type = self.type_of(matched);
            let matches = self.pattern(&arm.pattern, value.clone());
            // The type checker made sure that the arms match each value.
            let is_last = index + 1 == arms.len();
            let mut rest = self.split(match is_last {
                true => Term::Bool(true),
                false => matches,
            });
            if let Some(rest) = &mut rest {
                rest.locals.truncate(scope);
            }
            if let Some(guard) = &arm.guard {
                let cond = self.condition(guard);
                let mut failed = self.split(cond);
                if let Some(failed) = &mut failed {
                    failed.locals.truncate(scope);
                }
                let ways = [failed, rest].into_iter().flatten();
                let ways = ways.map(|state| Exit {
                    state,
                    value: Value::Unit,
                });
                rest = self.join(ways.collect()).0;
            }
            let result = self.value(&arm.body);
            self.leave_scope(scope);
            exits.extend(self.exit(result, expr));
            self.state = rest;
        }
        self.meet(exits)
    }

    /// Walks a loop. Its state stands for the start of any round: the names that
    /// the loop writes to can have each value then.
    /// The loop that a `break` or a `continue` is about.
    fn frame(&mut self, label: Option<&String>) -> Option<&mut LoopExits<'p>> {
        let mut frames = self.loops.iter_mut().rev();
        frames.find(|frame| label.is_none() || frame.label == label)
    }

    /// Asks about the invariants of a loop, and goes on where they are true.
    fn invariants_of_loop(
        &mut self,
        invariants: &[&'p ir::Expr],
        question: fn(ir::NodeId) -> Question,
    ) {
        for invariant in invariants {
            let is_open = !self.is_inside_call && !self.program.checks.is_proved(invariant.node);
            let place = is_open.then(|| Place::Loop(question(invariant.node)));
            self.require(invariant, place);
        }
    }

    /// Works a measure out and asks whether it is 0 or more, or smaller than `last`. It
    /// has the value `None` when the program does not get past it.
    fn measured(
        &mut self,
        measure: &'p ir::Expr,
        place: Option<Place<'p>>,
        last: Option<Term>,
    ) -> Option<Term> {
        let before = self.path()?;
        let value = self.value(measure);
        let after = self.path().unwrap_or(Term::Bool(false));
        let term = match value {
            Value::Int { term, .. } => Some(term),
            _ => None,
        };
        let zero = Term::Int(ExactInt::from(0u128));
        let is_right = match (term, last) {
            (None, _) => Term::Bool(false),
            (Some(term), None) => self.terms.compare(BinOp::Ge, term, zero),
            (Some(term), Some(last)) => self.terms.compare(BinOp::Lt, term, last),
        };
        if let Some(place) = place {
            self.ask(place, measure, before, after, is_right);
        }
        self.assume(is_right);
        term
    }

    /// Asks whether the measure of the call `expr` is smaller than that of the function
    /// around it.
    fn measured_call(
        &mut self,
        expr: &ir::Expr,
        callee: &'p ir::Function,
        type_args: &TypeArgs,
        entry: &[(String, Value)],
    ) {
        let Some(own) = self.program.checks.open_call(expr.node) else {
            return;
        };
        let (Some(theirs), false) = (measure(&callee.body), self.is_inside_call) else {
            return;
        };
        let place = Place::Recursion {
            node: expr.node,
            span: expr.span,
            callee,
        };
        let own = self.local(own).map(|local| local.value.clone());
        let (Some(before), Some(Value::Int { term: own, .. })) = (self.path(), own) else {
            return;
        };
        // No measure is below a negative one here.
        let zero = Term::Int(ExactInt::from(0u128));
        let is_bounded = self.terms.compare(BinOp::Ge, own, zero);
        self.with_names(entry.to_vec(), type_args.clone(), |walk| {
            let value = walk.value(theirs.value);
            let after = walk.path().unwrap_or(Term::Bool(false));
            let is_smaller = match value {
                Value::Int { term, .. } => walk.terms.compare(BinOp::Lt, term, own),
                _ => Term::Bool(false),
            };
            let is_right = walk.terms.and(is_bounded, is_smaller);
            walk.ask(place, theirs.value, before, after, is_right);
            walk.assume(is_right);
        });
    }

    fn repeat(
        &mut self,
        expr: &'p ir::Expr,
        cond: Option<&'p ir::Expr>,
        body: &'p ir::Block,
        label: Option<&'p String>,
    ) -> Value {
        let counter = range_for_loop(body).filter(|_| cond.is_none());
        let counter = counter.filter(|it| it.terminates).map(|it| it.counter);
        let first = counter.and_then(|name| {
            let first = self.local(&name)?.value.clone();
            Some((name, first))
        });
        let written = names_written(self.program, expr);
        let (invariants, plain_cond) = cond.map_or((Vec::new(), None), |cond| {
            let (invariants, cond) = condition(cond);
            (invariants, Some(cond))
        });
        self.invariants_of_loop(&invariants, Question::Start);
        let Some(state) = &self.state else {
            return Value::Other;
        };
        for index in 0..state.locals.len() {
            let Some(state) = &self.state else {
                break;
            };
            let Local { name, value, .. } = state.locals[index].clone();
            if written.contains(name.as_str()) {
                let value = self.any(&value.ty(), &name);
                if let Some(state) = &mut self.state {
                    state.locals[index].value = value;
                }
            }
        }
        // The counter of `for i in a..b` only grows.
        if let Some((name, Value::Int { term: first, .. })) = first {
            let now = self.local(&name).map(|it| it.value.clone());
            if let Some(Value::Int { term, .. }) = now {
                let has_grown = self.terms.compare(BinOp::Le, first, term);
                self.assume(has_grown);
            }
        }
        self.loops.push(LoopExits {
            label,
            scope: self.scope(),
            exits: Vec::new(),
            continues: Vec::new(),
        });
        if let Some(cond) = cond {
            let cond = self.condition(cond);
            let end = self.split(cond);
            if let Some(frame) = self.loops.last_mut() {
                let value = Value::Unit;
                frame.exits.extend(end.map(|state| Exit { state, value }));
            }
        }
        let measure = measure(body).map(|it| it.value);
        let place = |question: fn(ir::NodeId) -> Question| {
            let is_open = |it: &&ir::Expr| !self.program.checks.is_proved(it.node);
            let measure = measure.filter(is_open).filter(|_| !self.is_inside_call);
            measure.map(|it| Place::Loop(question(it.node)))
        };
        let places = [place(Question::Bounded), place(Question::Smaller)];
        let last = measure.and_then(|it| self.measured(it, places[0], None));
        self.block(body);
        let Some(frame) = self.loops.pop() else {
            return Value::Other;
        };
        if !self.is_inside_call && (!invariants.is_empty() || measure.is_some()) {
            // The start of the next round.
            let end = self.state.take().map(|state| Exit {
                state,
                value: Value::Unit,
            });
            self.meet(end.into_iter().chain(frame.continues).collect());
            self.invariants_of_loop(&invariants, Question::Again);
            if let (Some(cond), Some(measure), Some(last)) = (plain_cond, measure, last) {
                let cond = self.condition(cond);
                self.assume(cond);
                self.measured(measure, places[1], Some(last));
            }
        }
        self.meet(frame.exits)
    }

    /// The value of a quantifier. Its formula has one for integers whose condition is
    /// about nothing unknown.
    fn quantified(
        &mut self,
        expr: &'p ir::Expr,
        block: &'p ir::Block,
        parts: &Quantifier<'p, ir::Expr>,
    ) -> Value {
        let is_integer = |expr: &ir::Expr| matches!(self.type_of(expr), Type::Int(_));
        let range = match parts.domain {
            Values::Range {
                start,
                end,
                is_inclusive,
            } if is_integer(start) && is_integer(end) => Some((start, end, is_inclusive)),
            _ => None,
        };
        let written = names_written(self.program, parts.condition);
        let state = self.state.as_ref();
        let mut locals = state.map_or([].iter(), |state| state.locals.iter());
        let writes = locals.any(|local| written.contains(local.name.as_str()));
        let Some((start, end, is_inclusive)) = range.filter(|_| !writes) else {
            let before = self.path();
            self.block(block);
            if let (Some(state), Some(before)) = (&mut self.state, before) {
                // A message is about the quantifier, and not about the loop in it.
                state.path = before;
                return self.unknown_code(expr);
            }
            return Value::Other;
        };
        let (first, last) = (self.value(start), self.value(end));
        let (Value::Int { term: first, kind }, Value::Int { term: last, .. }) = (first, last)
        else {
            return self.unknown_code(expr);
        };
        let Some(before) = self.state.clone() else {
            return Value::Other;
        };
        let names = self.terms.count();
        let term = self.terms.in_quantifier(self.quantifiers, kind);
        let from = self.terms.compare(BinOp::Le, first, term);
        let to = if is_inclusive { BinOp::Le } else { BinOp::Lt };
        let to = self.terms.compare(to, term, last);
        let is_inside = self.terms.and(from, to);
        self.assume(is_inside);
        let Some(start) = self.path() else {
            // There is no value.
            self.state = Some(before);
            return Value::Bool(Term::Bool(parts.is_forall()));
        };
        self.bind(parts.binding, Value::Int { term, kind }, false);
        self.quantifiers += 1;
        let cond = self.condition(parts.condition);
        self.quantifiers -= 1;
        let end = self.path().unwrap_or(Term::Bool(false));
        self.state = Some(before);
        if self.terms.has_free_since(names, &[cond, end]) {
            return self.unknown_code(expr);
        }
        // `exists` is true when its condition is not false for all values.
        let goes_on = match parts.is_forall() {
            true => cond,
            false => self.terms.not(cond),
        };
        let is_outside = self.terms.not(is_inside);
        let for_all = |terms: &mut Terms, body: Term| {
            let body = terms.or(is_outside, body);
            terms.for_all(term, body)
        };
        let goes_through = match end == start {
            true => for_all(&mut self.terms, goes_on),
            false => {
                let is_next = self.terms.and(end, goes_on);
                let goes_through = for_all(&mut self.terms, is_next);
                // The condition can panic. Then the program goes on only when it does
                // so for no value, or when a value decides before.
                let decides = self.terms.not(goes_on);
                let decides = self.terms.and(end, decides);
                let decides_not = self.terms.not(decides);
                let decides_never = for_all(&mut self.terms, decides_not);
                let is_decided = self.terms.not(decides_never);
                let returns = self.terms.or(goes_through, is_decided);
                self.assume(returns);
                goes_through
            }
        };
        Value::Bool(match parts.is_forall() {
            true => goes_through,
            false => self.terms.not(goes_through),
        })
    }

    /// Something else can write to `name` from here on.
    fn share(&mut self, name: Option<&str>) {
        if let Some(local) = name.and_then(|name| self.local(name)) {
            local.is_shared = true;
        }
    }

    /// Walks a closure, which can run at any later place.
    fn closure(&mut self, params: &'p [ir::ClosureParam], body: &'p ir::Block) {
        for name in names_in_block(body) {
            if self.local(name).is_some_and(|local| local.is_mutable) {
                self.share(Some(name));
            }
        }
        let start = self.state.clone();
        for param in params {
            let ty = param.ty.map_or(Type::unknown(), |ty| self.type_with_id(ty));
            let value = self.any(&ty, &param.name);
            self.bind(&param.name, value, false);
        }
        let returns = std::mem::take(&mut self.returns);
        let loops = std::mem::take(&mut self.loops);
        self.block(body);
        (self.returns, self.loops) = (returns, loops);
        self.state = start;
    }

    fn call(
        &mut self,
        expr: &'p ir::Expr,
        name: &'p ir::Expr,
        args: &'p [ir::Expr],
        symbol: Option<ir::SymbolId>,
    ) -> Value {
        let is_awaited = self.awaited == Some(expr.node);
        let written = args;
        let symbol = self.program.callee(expr.node, symbol);
        let mut values = Vec::new();
        match &name.kind {
            ir::ExprKind::FieldAccess { base, .. } if symbol.is_some() => {
                if !self.is_module(base) {
                    values.push(self.value(base));
                }
            }
            ir::ExprKind::Var(_) => {}
            _ => {
                self.value(name);
            }
        }
        for arg in args {
            values.push(self.value(arg));
        }
        if self.state.is_none() {
            return Value::Other;
        }
        if let (ir::ExprKind::Var(name), None) = (&name.kind, symbol) {
            if let Some(value) = self.variant_or_builtin(expr, name, args, &values) {
                return value;
            }
        }
        if let ir::ExprKind::Var(name) = &name.kind {
            if let Some(list) = self.literal_list(expr, name, &values) {
                return list;
            }
        }
        let receiver = written_receiver(self.program, expr, name, args);
        if receiver.is_some_and(|receiver| is_written_by(self.program, receiver, args)) {
            // The method gets the receiver as the arguments leave it.
            values[0] = self.any(&values[0].ty(), &short_text(expr));
        }
        let func = symbol.and_then(|symbol| self.program.function(symbol));
        if let Some(result) = func.and_then(|func| self.promised(expr, func, &values)) {
            return result;
        }
        // The program checks the clauses of an `extern` function around its call. Nothing
        // checks a contract of the runtime.
        let is_code = |func: &&ir::Function| match func.is_extern {
            true => super::super::foreign::is_checked(func),
            false => !func.is_intrinsic,
        };
        let func = func.filter(|func| values.len() == func.params.len());
        let func = func.filter(is_code);
        let args = func.and_then(|func| all_args(func, name, args));
        let (Some(func), Some(args)) = (func, args) else {
            self.share(receiver.and_then(root_name));
            // The compiler writes such a name for an operation: a cast, or a value in a text.
            return match &name.kind {
                // The type checker does not say the type of the text.
                ir::ExprKind::Var(name) if name == DISPLAY_BUILTIN => {
                    self.opaque_operation(expr, "String".into())
                }
                ir::ExprKind::Var(name) if name.starts_with('$') => {
                    self.unknown_operation(expr, written.iter().chain([expr]))
                }
                _ => self.unknown_code(expr),
            };
        };
        if func.is_async && !is_awaited {
            // The function does not run yet.
            return Value::Other;
        }
        let type_args = self.program.type_args(expr.node, func, &self.type_args);
        let is_generic = type_args.is_none();
        let type_args = type_args.unwrap_or_default();
        let mut entry = Vec::new();
        for ((param, arg), value) in func.params.iter().zip(args).zip(values) {
            let ty = self.program.type_with_id(param.ty, &type_args);
            entry.push((param.name.clone(), self.moved(value, &ty, arg)));
        }
        let place = (!self.is_inside_call).then_some(Place::Call {
            node: expr.node,
            span: expr.span,
            callee: func,
        });
        self.run_contract(func, &type_args, &entry, None, place);
        self.measured_call(expr, func, &type_args, &entry);
        let old = self.with_names(entry.clone(), type_args.clone(), |walk| {
            let clauses = func.ensures_clauses().into_iter();
            clauses.flat_map(|clause| walk.old_values(clause)).collect()
        });
        if self.state.is_none() {
            return Value::Other;
        }
        let ty = match self.program.type_with_id(func.ret_type, &type_args) {
            // A type parameter that the type checker did not say.
            Type::Other(_) if !func.is_async => self.type_of(expr),
            ty => ty,
        };
        let inlined = match is_generic || func.is_extern {
            true => None,
            false => self.inline(func, &type_args, &entry, expr),
        };
        // A method can write to its receiver only when that is a place.
        let changes = func.params.first().is_some_and(|it| it.mutable_receiver);
        let result = match inlined {
            Some((result, changed)) => {
                if let (true, Some((_, value))) = (changes, entry.first_mut()) {
                    *value = changed;
                }
                result
            }
            None => {
                if let (true, Some((_, value))) = (changes, entry.first_mut()) {
                    *value = self.any(&value.ty(), &short_text(expr));
                }
                if !func.is_total {
                    self.may_return(expr);
                }
                if ty == Type::Never {
                    self.state = None;
                }
                self.any(&ty, &short_text(expr))
            }
        };
        self.run_contract(func, &type_args, &entry, Some((&result, old)), None);
        let root = receiver.and_then(root_name);
        if let (Some(receiver), Some(root), true) = (receiver, root, self.state.is_some()) {
            let (_, value) = entry.swap_remove(0);
            self.write(root, &path_of(receiver), value, name, expr.span);
            if !self.is_plain(&ty, 0) {
                // The result can have a reference to the receiver.
                self.share(Some(root));
            }
        }
        result
    }

    /// Runs the `requires` clauses of `func` with the arguments `entry`, or its
    /// `ensures` clauses when there is a result, with their old values.
    fn run_contract(
        &mut self,
        func: &'p ir::Function,
        type_args: &TypeArgs,
        entry: &[(String, Value)],
        result: Option<(&Value, Vec<(String, Value)>)>,
        place: Option<Place<'p>>,
    ) {
        let clauses = match result {
            None => func.requires_clauses(),
            Some(_) => func.ensures_clauses(),
        };
        if self.state.is_none() || clauses.is_empty() {
            return;
        }
        let mut names = entry.to_vec();
        if let Some((result, old)) = result {
            names.extend(old);
            names.push(("result".to_string(), result.clone()));
        }
        let is_proved = self.is_proved;
        self.with_names(names, type_args.clone(), |walk| {
            for clause in clauses {
                let is_open = |_: &Place| !is_proved(Contract::Function(func), clause);
                walk.require(clause, place.filter(is_open));
            }
        });
    }

    /// Walks the body of `func` in the place of the call `expr`. The result comes with
    /// the last value of the first parameter, which `&mut self` can change. `None`
    /// when both stay unknown: the function is large, has a loop or calls itself.
    fn inline(
        &mut self,
        func: &'p ir::Function,
        type_args: &TypeArgs,
        entry: &[(String, Value)],
        expr: &ir::Expr,
    ) -> Option<(Value, Value)> {
        let known = self.sizes.get(&func.symbol).copied();
        let size = known.unwrap_or_else(|| inlined_size(func));
        self.sizes.insert(func.symbol, size);
        let size = size.filter(|_| !self.open_functions.contains(&func.symbol))?;
        let locals = self.state.as_ref()?.locals.clone();
        self.room = self.room.checked_sub(size)?;
        self.open_functions.push(func.symbol);
        let call = self.inlined_call.clone();
        self.inlined_call.get_or_insert_with(|| short_text(expr));
        let ty = self.program.type_with_id(func.ret_type, type_args);
        let ty = std::mem::replace(&mut self.return_type, ty);
        let returns = std::mem::take(&mut self.returns);
        let exits = self.with_names(entry.to_vec(), type_args.clone(), |walk| {
            let result = walk.block(&func.body);
            walk.return_value(result, func.body.tail.as_deref());
            std::mem::take(&mut walk.returns)
        });
        self.returns = returns;
        self.return_type = ty;
        self.inlined_call = call;
        self.open_functions.pop();
        let mut ways = Vec::new();
        for Exit { state, value } in exits {
            let State {
                path,
                locals: names,
            } = state;
            let first = match names.into_iter().next() {
                Some(first) if first.is_shared => self.any(&first.value.ty(), &short_text(expr)),
                Some(first) => first.value,
                None => Value::Unit,
            };
            let locals = locals.clone();
            let state = State { path, locals };
            ways.push(Exit {
                state,
                value: Value::pair(value, first),
            });
        }
        Some(self.meet(ways).into_pair())
    }

    /// Whether the walk knows all parts of a value of the type `ty`, so that none of
    /// them is a reference.
    fn is_plain(&self, ty: &Type, depth: usize) -> bool {
        match ty {
            Type::Int(_) | Type::Bool | Type::Unit | Type::Never => true,
            Type::Data(ty) if depth < 4 => match self.program.data(ty) {
                Data::Struct { fields, .. } => {
                    let mut fields = fields.iter();
                    fields.all(|(_, ty)| self.is_plain(ty, depth + 1))
                }
                Data::Enum(variants) => {
                    let mut payloads = variants.iter().filter_map(|(_, ty)| ty.as_ref());
                    payloads.all(|ty| self.is_plain(ty, depth + 1))
                }
            },
            Type::Data(_) | Type::Other(_) => false,
        }
    }

    /// The result of a call of `name` when it makes a variant of an enum or is a
    /// builtin.
    fn variant_or_builtin(
        &mut self,
        expr: &ir::Expr,
        name: &str,
        args: &[ir::Expr],
        values: &[Value],
    ) -> Option<Value> {
        if self.local(name).is_some() {
            return None;
        }
        if let [value] = values {
            if let Some(value) = self.builtin(name, value) {
                return Some(value);
            }
        }
        let Type::Data(ty) = self.type_of(expr) else {
            return None;
        };
        let index = self.program.variant(&ty, name)?;
        let Data::Enum(variants) = self.program.data(&ty) else {
            return None;
        };
        let payload = match (&variants[index].1, values) {
            (None, []) => None,
            (Some(ty), [value]) => Some(self.moved(value.clone(), ty, &args[0])),
            // More values are a tuple.
            (Some(Type::Data(ty)), values) => {
                let Data::Struct { fields: types, .. } = self.program.data(ty) else {
                    return None;
                };
                let mut fields = Vec::new();
                for ((name, ty), (value, arg)) in types.iter().zip(values.iter().zip(args)) {
                    fields.push((name.clone(), self.moved(value.clone(), ty, arg)));
                }
                let ty = ty.clone();
                Some(Value::Struct { ty, fields })
            }
            _ => return None,
        };
        let mut payloads = vec![None; variants.len()];
        payloads[index] = payload;
        Some(Value::Enum {
            ty,
            variant: number(index),
            payloads,
        })
    }

    /// The value of the builtin `name` for `value`.
    fn builtin(&mut self, name: &str, value: &Value) -> Option<Value> {
        let Value::Int { term, kind } = *value else {
            return None;
        };
        if let Some(target) = name.strip_prefix(CAST_BUILTIN_PREFIX) {
            let kind = IntKind::from_type_name(target)?;
            // `as` never loses a part of a number.
            return Some(Value::Int { term, kind });
        }
        if name == FOR_RANGE_STEP_BUILTIN {
            let one = Term::Int(ExactInt::from(1u128));
            let term = self.terms.arithmetic(BinOp::Add, term, one);
            return Some(self.fitting(term, kind, None));
        }
        None
    }
}

/// `expr` as the program writes it, cut when it is long.
fn short_text(expr: &ir::Expr) -> String {
    let text = match &expr.kind {
        // The compiler makes this call for the head of a loop.
        ir::ExprKind::Call { callee, args, .. } if is_named(callee, FOR_ITERATOR) => {
            let items = args.iter().map(text::expr);
            format!("for .. in {}", items.collect::<String>())
        }
        _ => text::expr(expr),
    };
    let line = text.lines().next().unwrap_or_default();
    match line.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None if line.len() < text.len() => format!("{line}..."),
        None => text,
    }
}

fn is_named(callee: &ir::Expr, name: &str) -> bool {
    matches!(&callee.kind, ir::ExprKind::Var(it) if it == name)
}

/// The variable that a place is a part of. A reference stands for another place.
pub(super) fn root_name(place: &ir::Expr) -> Option<&str> {
    match &ir::place_steps(place).last()?.kind {
        ir::ExprKind::Var(name) => Some(name),
        _ => None,
    }
}

/// The way from the variable of `place` to the place, with "[]" for an element.
pub(super) fn path_of(place: &ir::Expr) -> Vec<String> {
    let path = ir::place_steps(place).filter_map(|step| match &step.kind {
        ir::ExprKind::Var(_) => None,
        ir::ExprKind::FieldAccess { field, .. } => Some(field.clone()),
        _ => Some("[]".to_string()),
    });
    let mut path = path.collect::<Vec<_>>();
    path.reverse();
    path
}

/// The names that `expr` can write to.
fn names_written<'e>(program: &TypedProgram, expr: &'e ir::Expr) -> BTreeSet<&'e str> {
    let mut names = BTreeSet::new();
    each_part(Child::Expr(expr), &mut |part| match part {
        Part::Target(name) => names.extend([name]),
        Part::Expr(expr) => match &expr.kind {
            ir::ExprKind::Borrow {
                mutable: true,
                expr,
            } => names.extend(root_name(expr)),
            ir::ExprKind::Closure { body, .. } => names.extend(names_in_block(body)),
            ir::ExprKind::Call { callee, args, .. } => {
                names.extend(written_receiver(program, expr, callee, args).and_then(root_name));
            }
            _ => {}
        },
    });
    names
}

/// The receiver in `value.method(..)` and `Type::method(value, ..)` when the method
/// has a `&mut self`.
pub(super) fn written_receiver<'e>(
    program: &TypedProgram,
    expr: &ir::Expr,
    name: &'e ir::Expr,
    args: &'e [ir::Expr],
) -> Option<&'e ir::Expr> {
    if !program.changes_receiver(expr.node) {
        return None;
    }
    match &name.kind {
        ir::ExprKind::FieldAccess { base, .. } => Some(base),
        _ => args.first(),
    }
}

/// Whether one of the `args` of a method can change its `receiver`.
pub(super) fn is_written_by(
    program: &TypedProgram,
    receiver: &ir::Expr,
    args: &[ir::Expr],
) -> bool {
    let is_written = |name| {
        let mut args = args.iter();
        args.any(|arg| names_written(program, arg).contains(name))
    };
    root_name(receiver).is_none_or(is_written)
}

/// How many expressions the body of `func` has. `None` when the walk does not know
/// its result without a call.
fn inlined_size(func: &ir::Function) -> Option<usize> {
    let mut size = 0;
    let mut is_simple = true;
    each_part(Child::Block(&func.body), &mut |part| {
        if let Part::Expr(expr) = part {
            size += 1;
            is_simple &= !matches!(
                &expr.kind,
                ir::ExprKind::While { .. }
                    | ir::ExprKind::Loop { .. }
                    | ir::ExprKind::Closure { .. }
            );
        }
    });
    (is_simple && size <= MAX_INLINED).then_some(size)
}

/// All names in `block`.
fn names_in_block(block: &ir::Block) -> BTreeSet<&str> {
    let mut names = BTreeSet::new();
    each_part(Child::Block(block), &mut |part| match part {
        Part::Target(name) => names.extend([name]),
        Part::Expr(expr) => {
            if let ir::ExprKind::Var(name) = &expr.kind {
                names.extend([name.as_str()]);
            }
        }
    });
    names
}

enum Part<'e> {
    Expr(&'e ir::Expr),
    /// The variable that an assignment writes to.
    Target(&'e str),
}

/// Calls `f` for each expression and each assignment in `code`.
fn each_part<'e>(code: Child<'e>, f: &mut dyn FnMut(Part<'e>)) {
    let block = match code {
        Child::Expr(expr) => {
            f(Part::Expr(expr));
            return for_each_child(expr, &mut |child| each_part(child, f));
        }
        Child::Block(block) => block,
    };
    for stmt in &block.stmts {
        match stmt {
            ir::Stmt::Assign { target, expr, .. } => {
                f(Part::Target(target));
                each_part(Child::Expr(expr), f);
            }
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => each_part(Child::Expr(expr), f),
            ir::Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    each_part(Child::Expr(expr), f);
                }
            }
        }
    }
    if let Some(tail) = &block.tail {
        each_part(Child::Expr(tail), f);
    }
}
