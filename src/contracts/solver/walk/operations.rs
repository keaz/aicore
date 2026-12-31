//! The walk for operations that can stop a program: an overflow, a division, a shift and an
//! index of a list (`liyana check --solver`).
//!
//! For a clause, the walk knows nothing about a list. Here it knows its length, because an
//! index depends on it. The questions about clauses stay as they are, so the answers that a
//! project keeps for them stay right.

use super::values::Value;
use super::{Terms, Walk};
use crate::ast::{BinOp, IntPatternValue as ExactInt, VEC_LITERAL_BUILTIN};
use crate::const_eval::IntKind;
use crate::contracts::places::Kind;
use crate::contracts::solver::program::{DataName, Type, TypedProgram};
use crate::contracts::solver::terms::{Domain, Term, Unknown};
use crate::contracts::solver::Contract;
use crate::ir;
use crate::ownership::base_of;
use crate::span::Span;

/// The field of a list with the number of its elements.
const LENGTH: &str = "len";

/// An operation that the program checks when it runs.
pub(in crate::contracts::solver) struct Operation {
    pub(in crate::contracts::solver) kind: Kind,
    pub(in crate::contracts::solver) span: Span,
    /// True when the program gets there and stops.
    pub(in crate::contracts::solver) stops: Term,
}

/// The operations of a function.
pub(in crate::contracts::solver) struct Operations<'p> {
    pub(in crate::contracts::solver) terms: Terms,
    /// The parameters of the function, with free names for their parts.
    pub(in crate::contracts::solver) params: Vec<(&'p ir::Param, Value)>,
    /// True when the invariants of all structs in the parameters are true.
    pub(in crate::contracts::solver) invariants: Term,
    pub(in crate::contracts::solver) operations: Vec<Operation>,
}

/// The operations in the code of `func` itself, and not those in the functions that it calls.
pub(in crate::contracts::solver) fn operations<'p>(
    program: &TypedProgram<'p>,
    func: &'p ir::Function,
) -> Operations<'p> {
    // The clauses are no question here. The program goes on only when they are true.
    let is_proved = |_: Contract<'p>, _: &'p ir::Expr| true;
    let mut walk = Walk::new(program, &is_proved, func, Terms::default());
    walk.operations = Some(Vec::new());
    let (params, invariants) = walk.params(func, &[]);
    walk.function(func);
    Operations {
        params,
        invariants,
        operations: walk.operations.unwrap_or_default(),
        terms: walk.terms,
    }
}

/// What a function returns.
pub(in crate::contracts::solver) struct Returned<'p> {
    pub(in crate::contracts::solver) terms: Terms,
    pub(in crate::contracts::solver) params: Vec<(&'p ir::Param, Value)>,
    /// True when the function returns `value`.
    pub(in crate::contracts::solver) returns: Term,
    pub(in crate::contracts::solver) value: Value,
}

pub(in crate::contracts::solver) fn returned<'p>(
    program: &TypedProgram<'p>,
    func: &'p ir::Function,
) -> Returned<'p> {
    let is_proved = |_: Contract<'p>, _: &'p ir::Expr| true;
    let mut walk = Walk::new(program, &is_proved, func, Terms::default());
    walk.operations = Some(Vec::new());
    let (params, _) = walk.params(func, &[]);
    let ways = walk.ways(func);
    Returned {
        terms: walk.terms,
        params,
        returns: ways.returns,
        value: ways.value,
    }
}

impl<'p> Walk<'p, '_> {
    /// Whether the walk asks about operations.
    fn asks_operations(&self) -> bool {
        self.operations.is_some()
    }

    /// The program stops at `span` when `is_right` is false.
    pub(super) fn check_operation(&mut self, kind: Kind, span: Span, is_right: Term) {
        let path = self.path().filter(|_| !self.is_inside_call);
        if let (Some(path), true) = (path, self.asks_operations()) {
            let is_wrong = self.terms.not(is_right);
            let stops = self.terms.and(path, is_wrong);
            self.add_operation(kind, span, stops);
        }
        self.assume(is_right);
    }

    /// The program can get to an operation on more than one way.
    fn add_operation(&mut self, kind: Kind, span: Span, stops: Term) {
        let Some(operations) = &mut self.operations else {
            return;
        };
        let known = operations.iter_mut();
        let mut known = known.filter(|it| it.kind == kind && it.span == span);
        match known.next() {
            Some(known) => known.stops = self.terms.or(known.stops, stops),
            None => operations.push(Operation { kind, span, stops }),
        }
    }

    /// The program shifts a number with `bits` bits by `amount`.
    pub(super) fn check_shift(&mut self, span: Span, amount: Term, bits: u8) {
        let zero = Term::Int(ExactInt::from(0u128));
        let bits = Term::Int(ExactInt::from(u128::from(bits)));
        let is_right = self.is_between(zero, amount, bits);
        self.check_operation(Kind::Shift, span, is_right);
    }

    /// `low <= value && value < high`.
    fn is_between(&mut self, low: Term, value: Term, high: Term) -> Term {
        let is_from = self.terms.compare(BinOp::Le, low, value);
        let is_below = self.terms.compare(BinOp::Lt, value, high);
        self.terms.and(is_from, is_below)
    }

    /// A list of the type `ty` with any length. `None` for another type, and when the walk
    /// asks about clauses.
    pub(super) fn any_list(&mut self, ty: &DataName, unknown: Option<Unknown>) -> Option<Value> {
        (self.asks_operations() && base_of(ty) == "Vec").then(|| {
            let zero = ExactInt::from(0u128);
            let ranges = vec![(zero, IntKind::INT.limits().1)];
            let domain = Domain::Int(IntKind::INT);
            let length = self.terms.free_in(domain, ranges, unknown);
            let ty = ty.clone();
            Value::List { ty, length }
        })
    }

    /// The value of `list[index]`, when `expr` is one of a list.
    pub(super) fn element(&mut self, expr: &'p ir::Expr) -> Option<Value> {
        if !self.asks_operations() {
            return None;
        }
        let (list, index) = ir::element_read(expr)?;
        if !matches!(self.type_of(list), Type::Other(ty) if base_of(&ty) == "Vec") {
            return None;
        }
        let list = self.value(list);
        let index = self.value(index);
        self.check_index(&list, &index, expr.span);
        if self.path().is_none() {
            return Some(Value::Other);
        }
        Some(self.unknown(expr))
    }

    fn check_index(&mut self, list: &Value, index: &Value, span: Span) {
        if let (Value::List { length, .. }, Value::Int { term, .. }) = (list, index) {
            let zero = Term::Int(ExactInt::from(0u128));
            let is_right = self.is_between(zero, *term, *length);
            self.check_operation(Kind::Index, span, is_right);
        }
    }

    /// The indexes on the way to an assigned place: `v[i].x = 1`.
    pub(super) fn check_stores(&mut self, target: &str, path: &[ir::PlaceProjection]) {
        if !self.asks_operations() {
            return;
        }
        let mut fields = Vec::new();
        for step in path {
            match step {
                ir::PlaceProjection::Field { name, .. } => fields.push(name.clone()),
                ir::PlaceProjection::Index { binding, span } => {
                    let index = self.local(binding).map(|local| local.value.clone());
                    let list = self
                        .local(target)
                        .and_then(|local| local.value.part(&fields));
                    if let (Some(list), Some(index)) = (list.cloned(), index) {
                        self.check_index(&list, &index, *span);
                    }
                    // The walk knows nothing about elements.
                    return;
                }
            }
        }
    }

    /// The present value of the changed element `place`, which has the type of `new`.
    pub(super) fn changed_element(&mut self, new: &Value, place: &str) -> Option<Value> {
        match new {
            Value::Int { .. } if self.asks_operations() => Some(self.any(&new.ty(), place)),
            _ => None,
        }
    }

    /// The field `name` of the list `value`.
    pub(super) fn field_of_list(&self, value: &Value, name: &str) -> Option<Value> {
        match value {
            Value::List { length, .. } if name == LENGTH => Some(Value::Int {
                term: *length,
                kind: IntKind::INT,
            }),
            _ => None,
        }
    }

    /// The list that the literal `expr` makes. `name` is the function that it calls.
    pub(super) fn literal_list(
        &mut self,
        expr: &ir::Expr,
        name: &str,
        values: &[Value],
    ) -> Option<Value> {
        if !self.asks_operations() || name != VEC_LITERAL_BUILTIN {
            return None;
        }
        let Type::Other(ty) = self.type_of(expr) else {
            return None;
        };
        let length = Term::Int(ExactInt::from(values.len() as u128));
        Some(Value::List { ty, length })
    }

    /// What the call `expr` of the intrinsic function `func` returns, when its `ensures`
    /// clauses say something about a list. Such a function always returns.
    pub(super) fn promised(
        &mut self,
        expr: &ir::Expr,
        func: &'p ir::Function,
        values: &[Value],
    ) -> Option<Value> {
        let clauses = func.ensures_clauses();
        let is_claim = self.asks_operations() && func.is_intrinsic && !clauses.is_empty();
        if !is_claim || values.len() != func.params.len() {
            return None;
        }
        let mut result = self.unknown(expr);
        let has_list = result.has_list() || values.iter().any(Value::has_list);
        if !has_list || matches!(result, Value::Other) {
            return None;
        }
        let type_args = self.program.type_args(expr.node, func, &self.type_args);
        let type_args = type_args.unwrap_or_default();
        let names = func.params.iter().map(|param| param.name.clone());
        let entry = names.zip(values.iter().cloned()).collect::<Vec<_>>();
        // The lengths that no clause gave a value yet.
        let mut open = result.lengths().collect::<Vec<_>>();
        for clause in clauses {
            if self.state.is_none() {
                break;
            }
            let mut names = entry.clone();
            names.push(("result".to_string(), result.clone()));
            let defined = self.with_names(names, type_args.clone(), |walk| {
                walk.defined_length(clause, &open)
            });
            if let Some((length, value)) = defined {
                open.retain(|it| *it != length);
                result.set_length(length, value);
            }
        }
        Some(result)
    }

    /// Counts on `clause`. When it is `a == b`, and `a` is one of the `open` lengths, this
    /// gives the length and its value `b` instead: an example of `z3` must not depend on a
    /// value that nobody knows.
    fn defined_length(&mut self, clause: &'p ir::Expr, open: &[Term]) -> Option<(Term, Term)> {
        if let ir::ExprKind::Binary {
            op: BinOp::Eq,
            lhs,
            rhs,
        } = &clause.kind
        {
            let (length, value) = (self.value(lhs), self.value(rhs));
            if let (Value::Int { term: length, .. }, Value::Int { term: value, .. }) =
                (length, value)
            {
                if open.contains(&length) {
                    return Some((length, value));
                }
                let is_right = self.terms.compare(BinOp::Eq, length, value);
                self.assume(is_right);
                return None;
            }
        }
        self.require(clause, None);
        None
    }
}

impl Value {
    fn has_list(&self) -> bool {
        self.lengths().next().is_some()
    }

    /// The lengths of all lists in this value.
    fn lengths(&self) -> Box<dyn Iterator<Item = Term> + '_> {
        match self {
            Value::List { length, .. } => Box::new(std::iter::once(*length)),
            Value::Struct { fields, .. } => {
                Box::new(fields.iter().flat_map(|(_, value)| value.lengths()))
            }
            Value::Enum { payloads, .. } => {
                Box::new(payloads.iter().flatten().flat_map(Value::lengths))
            }
            _ => Box::new(std::iter::empty()),
        }
    }

    /// Writes `new` in the place of the length `old`.
    fn set_length(&mut self, old: Term, new: Term) {
        match self {
            Value::List { length, .. } if *length == old => *length = new,
            Value::Struct { fields, .. } => {
                for (_, value) in fields {
                    value.set_length(old, new);
                }
            }
            Value::Enum { payloads, .. } => {
                for value in payloads.iter_mut().flatten() {
                    value.set_length(old, new);
                }
            }
            _ => {}
        }
    }
}
