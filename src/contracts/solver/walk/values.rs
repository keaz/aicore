//! The values of the walk: what it knows about each part of a struct or an enum.

use super::{Local, State, Walk};
use crate::ast::{BinOp, IntPatternValue as ExactInt, RangeBound, StructShape};
use crate::const_eval::IntKind;
use crate::contracts::solver::floats::Float;
use crate::contracts::solver::program::{Data, DataName, Type};
use crate::contracts::solver::terms::{Domain, Term, Unknown};
use crate::ir;
use crate::ownership::base_of;

/// How deep the walk looks into a value. The type of a list has no end.
const MAX_DEPTH: usize = 4;
/// How many parts of a value the walk looks at.
const MAX_PARTS: usize = 64;

/// When two values are equal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Equality {
    /// `==` of the program, which a type can define itself.
    OfProgram,
    /// All parts are equal.
    OfParts,
}

/// Which clauses of the types of a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Clauses {
    /// Those of newtypes and refinement types.
    Conditions,
    /// Those of structs with fields that a program can change.
    Invariants,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::contracts::solver) enum Value {
    Int {
        term: Term,
        kind: IntKind,
    },
    Bool(Term),
    Unit,
    /// A struct or a tuple.
    Struct {
        ty: DataName,
        fields: Vec<(String, Value)>,
    },
    Enum {
        ty: DataName,
        /// The number of the variant.
        variant: Term,
        /// The value inside of each variant. `None` for a variant without one, and
        /// for a variant that the value certainly is not.
        payloads: Vec<Option<Value>>,
    },
    /// A `Vec`. Only the walk for operations knows its length.
    List {
        ty: DataName,
        length: Term,
    },
    Other,
}

impl Value {
    pub(super) fn ty(&self) -> Type {
        match self {
            Value::Int { kind, .. } => Type::Int(*kind),
            Value::Bool(_) => Type::Bool,
            Value::Unit => Type::Unit,
            Value::Struct { ty, .. } | Value::Enum { ty, .. } => Type::Data(ty.clone()),
            Value::List { ty, .. } => Type::Other(ty.clone()),
            Value::Other => Type::unknown(),
        }
    }

    /// Two values that go the same way.
    pub(super) fn pair(first: Value, second: Value) -> Value {
        let name = |name: &str| name.to_string();
        Value::Struct {
            ty: "Tuple".into(),
            fields: vec![(name("0"), first), (name("1"), second)],
        }
    }

    pub(super) fn into_pair(self) -> (Value, Value) {
        match self {
            Value::Struct { fields, .. } => {
                let mut values = fields.into_iter().map(|(_, value)| value);
                let mut next = || values.next().unwrap_or(Value::Other);
                (next(), next())
            }
            // No way comes to an end.
            _ => (Value::Other, Value::Other),
        }
    }

    /// The part at the end of `path`. `None` when the walk does not know the value
    /// around it.
    pub(super) fn part(&self, path: &[String]) -> Option<&Value> {
        let Some((name, rest)) = path.split_first() else {
            return Some(self);
        };
        let Value::Struct { fields, .. } = self else {
            return None;
        };
        let (_, field) = fields.iter().find(|(field, _)| field == name)?;
        field.part(rest)
    }

    /// Writes `new` to the part at the end of `path`.
    pub(super) fn set(&mut self, path: &[String], new: Value) {
        let Some((name, rest)) = path.split_first() else {
            *self = new;
            return;
        };
        if let Value::Struct { fields, .. } = self {
            if let Some((_, field)) = fields.iter_mut().find(|(field, _)| field == name) {
                field.set(rest, new);
            }
        }
    }
}

/// Where a value comes from that the walk does not know.
#[derive(Debug, Clone)]
pub(super) enum Source {
    /// The caller of the function chooses it.
    Argument,
    /// The value of this expression.
    Place(String),
    /// The code of this expression.
    Code(String),
    /// An operation with a value of the type `ty`, which the solver does not look into.
    /// `call` is the call that the walk is in.
    Opaque { ty: DataName, call: Option<String> },
}

impl Source {
    pub(super) fn unknown(&self) -> Option<Unknown> {
        let why = match self {
            Source::Argument => return None,
            Source::Place(text) => format!("the solver does not know the value of `{text}`"),
            Source::Code(text) => format!("the solver does not know what `{text}` does"),
            Source::Opaque { ty, call: None } => {
                format!("the solver does not reason about `{ty}` values")
            }
            Source::Opaque {
                ty,
                call: Some(call),
            } => format!(
                "the solver does not know what `{call}` does, because it does not reason about `{ty}` values"
            ),
        };
        Some(Unknown { why })
    }

    /// The source of the field `name` of the struct `def`, or of a tuple. A program does
    /// not name the number inside of a `Port`, which is itself a number.
    fn field(&self, def: Option<&ir::StructDef>, name: &str) -> Source {
        match self {
            _ if def.is_some_and(|def| def.shape == StructShape::Refined) => self.clone(),
            Source::Place(text) => Source::Place(format!("{text}.{name}")),
            other => other.clone(),
        }
    }
}

impl<'p> Walk<'p, '_> {
    /// Any value of the type `ty`.
    pub(super) fn fresh(&mut self, ty: &Type, source: &Source) -> Value {
        let mut room = MAX_PARTS;
        self.fresh_part(ty, source, 0, &mut room)
    }

    fn fresh_part(&mut self, ty: &Type, source: &Source, depth: usize, room: &mut usize) -> Value {
        if *room == 0 {
            return Value::Other;
        }
        *room -= 1;
        let ty = match ty {
            Type::Int(kind) => {
                let term = self.terms.free(Domain::Int(*kind), source.unknown());
                return Value::Int { term, kind: *kind };
            }
            Type::Bool => return Value::Bool(self.terms.free(Domain::Bool, source.unknown())),
            Type::Unit => return Value::Unit,
            Type::Data(ty) if depth < MAX_DEPTH => ty,
            Type::Other(ty) => {
                let list = self.any_list(ty, source.unknown());
                return list.unwrap_or(Value::Other);
            }
            Type::Data(_) | Type::Never => return Value::Other,
        };
        match self.program.data(ty) {
            Data::Struct { def, fields } => {
                let mut values = Vec::new();
                let allowed = def.map_or(&[][..], |def| self.program.allowed_integers(def));
                let allowed = allowed.to_vec();
                for (name, field) in fields {
                    let source = source.field(def, &name);
                    let value = match field {
                        Type::Int(kind) if !allowed.is_empty() => {
                            let (domain, unknown) = (Domain::Int(kind), source.unknown());
                            let term = self.terms.free_in(domain, allowed.clone(), unknown);
                            Value::Int { term, kind }
                        }
                        _ => self.fresh_part(&field, &source, depth + 1, room),
                    };
                    values.push((name, value));
                }
                Value::Struct {
                    ty: ty.clone(),
                    fields: values,
                }
            }
            Data::Enum(variants) => {
                let variant = match variants.len() {
                    1 => number(0),
                    count => self.terms.free(Domain::Variant(count), source.unknown()),
                };
                let mut payloads = Vec::new();
                for (_, payload) in variants {
                    let payload = payload.map(|ty| self.fresh_part(&ty, source, depth + 1, room));
                    payloads.push(payload);
                }
                Value::Enum {
                    ty: ty.clone(),
                    variant,
                    payloads,
                }
            }
        }
    }

    /// `a` when `cond` is true, else `b`.
    pub(super) fn choose(&mut self, cond: Term, a: Value, b: Value) -> Value {
        match (a, b) {
            (
                Value::Int { term: a, kind },
                Value::Int {
                    term: b,
                    kind: other,
                },
            ) if kind == other => {
                let term = self.terms.choose(cond, a, b);
                Value::Int { term, kind }
            }
            (Value::Bool(a), Value::Bool(b)) => Value::Bool(self.terms.choose(cond, a, b)),
            (Value::Unit, Value::Unit) => Value::Unit,
            (
                Value::Struct { ty, fields },
                Value::Struct {
                    ty: other_ty,
                    fields: others,
                },
            ) if ty == other_ty => {
                let fields = fields.into_iter().zip(others);
                let fields = fields.map(|((name, a), (_, b))| (name, self.choose(cond, a, b)));
                let fields = fields.collect();
                Value::Struct { ty, fields }
            }
            (
                Value::Enum {
                    ty,
                    variant,
                    payloads,
                },
                Value::Enum {
                    ty: other_ty,
                    variant: other,
                    payloads: others,
                },
            ) if ty == other_ty => {
                let payloads = payloads.into_iter().zip(others);
                let payloads = payloads.map(|ways| match ways {
                    (Some(a), Some(b)) => Some(self.choose(cond, a, b)),
                    // Only one way can lead to this variant.
                    (a, b) => a.or(b),
                });
                let payloads = payloads.collect();
                Value::Enum {
                    ty,
                    variant: self.terms.choose(cond, variant, other),
                    payloads,
                }
            }
            (Value::List { ty, length }, Value::List { length: other, .. }) => Value::List {
                ty,
                length: self.terms.choose(cond, length, other),
            },
            _ => Value::Other,
        }
    }

    /// `value` in a place of the type `ty`. A part that the walk does not know comes
    /// from `source`.
    pub(super) fn converted(&mut self, value: Value, ty: &Type, source: &Source) -> Value {
        if value.ty() == *ty && value != Value::Other {
            return value;
        }
        match (value, ty) {
            (Value::Int { term, .. }, Type::Int(kind)) => Value::Int { term, kind: *kind },
            // The elements of a literal can get their type from the place.
            (Value::List { length, .. }, Type::Other(ty)) if base_of(ty) == "Vec" => Value::List {
                ty: ty.clone(),
                length,
            },
            // The same type, but the type checker chose a type for a number in it.
            (Value::Struct { ty: old, fields }, Type::Data(new))
                if base_of(&old) == base_of(new) =>
            {
                let Data::Struct { def, fields: types } = self.program.data(new) else {
                    return self.fresh(ty, source);
                };
                let mut converted = Vec::new();
                for ((name, value), (_, ty)) in fields.into_iter().zip(types) {
                    let value = self.converted(value, &ty, &source.field(def, &name));
                    converted.push((name, value));
                }
                Value::Struct {
                    ty: new.clone(),
                    fields: converted,
                }
            }
            (
                Value::Enum {
                    ty: old,
                    variant,
                    payloads,
                },
                Type::Data(new),
            ) if base_of(&old) == base_of(new) => {
                let Data::Enum(types) = self.program.data(new) else {
                    return self.fresh(ty, source);
                };
                let mut converted = Vec::new();
                for (payload, (_, ty)) in payloads.into_iter().zip(types) {
                    converted.push(match (payload, ty) {
                        (Some(value), Some(ty)) => Some(self.converted(value, &ty, source)),
                        _ => None,
                    });
                }
                Value::Enum {
                    ty: new.clone(),
                    variant,
                    payloads: converted,
                }
            }
            _ => self.fresh(ty, source),
        }
    }

    /// Whether `a == b`. `None` when the walk does not know how the program compares
    /// them.
    pub(super) fn equal(&mut self, a: &Value, b: &Value, by: Equality) -> Option<Term> {
        match (a, b) {
            (Value::Int { term: a, .. }, Value::Int { term: b, .. })
            | (Value::Bool(a), Value::Bool(b)) => Some(self.terms.equal(*a, *b)),
            (Value::Unit, Value::Unit) => Some(Term::Bool(true)),
            (
                Value::Struct { ty, fields },
                Value::Struct {
                    ty: other_ty,
                    fields: others,
                },
            ) if self.has_plain_equality(ty, other_ty, by) => {
                let mut equal = Term::Bool(true);
                for ((_, a), (_, b)) in fields.iter().zip(others) {
                    let part = self.equal(a, b, by)?;
                    equal = self.terms.and(equal, part);
                }
                Some(equal)
            }
            (
                Value::Enum {
                    ty,
                    variant,
                    payloads,
                },
                Value::Enum {
                    ty: other_ty,
                    variant: other,
                    payloads: others,
                },
            ) if self.has_plain_equality(ty, other_ty, by) => {
                let mut equal = self.terms.equal(*variant, *other);
                for (index, payloads) in payloads.iter().zip(others).enumerate() {
                    if let (Some(a), Some(b)) = payloads {
                        let part = self.equal(a, b, by)?;
                        let is_variant = self.terms.equal(*variant, number(index));
                        let is_other = self.terms.not(is_variant);
                        let part = self.terms.or(is_other, part);
                        equal = self.terms.and(equal, part);
                    }
                }
                Some(equal)
            }
            _ => None,
        }
    }

    fn has_plain_equality(&self, a: &str, b: &str, by: Equality) -> bool {
        base_of(a) == base_of(b) && (by == Equality::OfParts || !self.program.has_own_equality(a))
    }

    /// Whether the conditions of all types in `value` are true, or the invariants of all
    /// structs.
    pub(super) fn clauses(&mut self, value: &Value, of: Clauses) -> Term {
        let mut all = Term::Bool(true);
        match value {
            Value::Struct { ty, fields } => {
                for (_, field) in fields {
                    let part = self.clauses(field, of);
                    all = self.terms.and(all, part);
                }
                let is_wanted = |def: &ir::StructDef| match of {
                    Clauses::Conditions => def.shape.is_one_value(),
                    Clauses::Invariants => !def.shape.is_one_value(),
                };
                let clause = self.program.invariant(ty);
                let Some((def, clause)) = clause.filter(|(def, _)| is_wanted(def)) else {
                    return all;
                };
                let locals = Vec::new();
                let path = Term::Bool(true);
                let state = self.state.replace(State { path, locals });
                let args = self.program.args_of(def, ty);
                let is_true = self.with_names(fields.clone(), args, |walk| walk.condition(clause));
                // A clause that panics is not true.
                let returns = self.path().unwrap_or(Term::Bool(false));
                self.state = state;
                all = self.terms.and(all, returns);
                self.terms.and(all, is_true)
            }
            Value::Enum {
                variant, payloads, ..
            } => {
                for (index, payload) in payloads.iter().enumerate() {
                    let Some(payload) = payload else {
                        continue;
                    };
                    let inside = self.clauses(payload, of);
                    let is_variant = self.terms.equal(*variant, number(index));
                    let is_other = self.terms.not(is_variant);
                    let part = self.terms.or(is_other, inside);
                    all = self.terms.and(all, part);
                }
                all
            }
            _ => all,
        }
    }

    /// Whether `pattern` matches `value`. Its names are bound after this.
    pub(super) fn pattern(&mut self, pattern: &'p ir::Pattern, value: Value) -> Term {
        match (&pattern.kind, value) {
            (ir::PatternKind::Wildcard | ir::PatternKind::Unit, _) => Term::Bool(true),
            (ir::PatternKind::Var(name), value) => {
                self.bind(name, value, false);
                Term::Bool(true)
            }
            (ir::PatternKind::Binding { name, pattern }, value) => {
                self.bind(name, value.clone(), false);
                self.pattern(pattern, value)
            }
            (ir::PatternKind::Bool(expected), Value::Bool(term)) => match expected {
                true => term,
                false => self.terms.not(term),
            },
            (ir::PatternKind::Int(expected, _), Value::Int { term, .. }) => {
                self.terms.equal(term, Term::Int(*expected))
            }
            (
                ir::PatternKind::Range {
                    start,
                    end,
                    inclusive,
                },
                Value::Int { term, .. },
            ) => self.range(start.as_ref(), end.as_ref(), *inclusive, term),
            (ir::PatternKind::Or { patterns }, value) => self.one_of(patterns, value),
            (
                ir::PatternKind::Variant { name, args },
                Value::Enum {
                    ty,
                    variant,
                    mut payloads,
                },
            ) => {
                let Some(index) = self.program.variant(&ty, name) else {
                    return self.unknown_match(pattern, args);
                };
                let is_variant = self.terms.equal(variant, number(index));
                let payload = payloads[index].take().unwrap_or(Value::Other);
                let inside = match args.as_slice() {
                    [] => Term::Bool(true),
                    [arg] => self.pattern(arg, payload),
                    args => self.tuple(pattern, args, payload),
                };
                self.terms.and(is_variant, inside)
            }
            // A tuple, or a struct without names for its fields.
            (ir::PatternKind::Variant { args, .. }, value @ Value::Struct { .. }) => {
                self.tuple(pattern, args, value)
            }
            (ir::PatternKind::Struct { fields, .. }, value @ Value::Struct { .. }) => {
                let mut matches = Term::Bool(true);
                for field in fields {
                    let part = value.part(std::slice::from_ref(&field.name));
                    let part = part.cloned().unwrap_or(Value::Other);
                    let part = self.pattern(&field.pattern, part);
                    matches = self.terms.and(matches, part);
                }
                matches
            }
            (ir::PatternKind::Variant { args, .. }, _) => self.unknown_match(pattern, args),
            (ir::PatternKind::Struct { fields, .. }, _) => {
                self.unknown_match(pattern, fields.iter().map(|field| &field.pattern))
            }
            _ => self.unknown_match(pattern, []),
        }
    }

    /// Whether the patterns `args` match the fields of `value`.
    fn tuple(&mut self, pattern: &ir::Pattern, args: &'p [ir::Pattern], value: Value) -> Term {
        let fields = match value {
            Value::Struct { fields, .. } if fields.len() == args.len() => fields,
            _ => return self.unknown_match(pattern, args),
        };
        let mut matches = Term::Bool(true);
        for (arg, (_, field)) in args.iter().zip(fields) {
            let part = self.pattern(arg, field);
            matches = self.terms.and(matches, part);
        }
        matches
    }

    /// Whether one of `patterns` matches. All of them bind the same names.
    fn one_of(&mut self, patterns: &'p [ir::Pattern], value: Value) -> Term {
        let scope = self.scope();
        let mut ways = Vec::new();
        for pattern in patterns {
            let matches = self.pattern(pattern, value.clone());
            let state = self.state.as_mut();
            let names = state.map_or(Vec::new(), |state| state.locals.split_off(scope));
            ways.push((matches, names));
        }
        let mut matches = Term::Bool(false);
        let mut names = Vec::<Local>::new();
        for (part, found) in ways.into_iter().rev() {
            let found = found.into_iter().map(|local| {
                let other = names.iter().find(|other| other.name == local.name);
                let Some(other) = other.map(|other| other.value.clone()) else {
                    return local;
                };
                let value = self.choose(part, local.value, other);
                Local { value, ..local }
            });
            names = found.collect();
            matches = self.terms.or(part, matches);
        }
        if let Some(state) = &mut self.state {
            state.locals.extend(names);
        }
        matches
    }

    fn range(
        &mut self,
        start: Option<&RangeBound>,
        end: Option<&RangeBound>,
        is_inclusive: bool,
        term: Term,
    ) -> Term {
        let bound = |bound: Option<&RangeBound>| match bound {
            Some(RangeBound::Int(value)) => Some(Term::Int(*value)),
            _ => None,
        };
        let below = match is_inclusive {
            true => BinOp::Le,
            false => BinOp::Lt,
        };
        let mut matches = Term::Bool(true);
        if let Some(start) = bound(start) {
            matches = self.terms.compare(BinOp::Le, start, term);
        }
        if let Some(end) = bound(end) {
            let is_below = self.terms.compare(below, term, end);
            matches = self.terms.and(matches, is_below);
        }
        matches
    }

    /// Binds the names in the `inside` of a pattern when the walk does not know
    /// whether the pattern matches.
    fn unknown_match(
        &mut self,
        pattern: &ir::Pattern,
        inside: impl IntoIterator<Item = &'p ir::Pattern>,
    ) -> Term {
        let opaque = self.program.opaque_type(&self.matched_type, &|ty| {
            let is_whole = matches!(&self.matched_type, Type::Other(whole) if **whole == *ty);
            match &pattern.kind {
                ir::PatternKind::Char(_) | ir::PatternKind::Range { .. } => ty == "Char",
                ir::PatternKind::String(_) => ty == "String",
                ir::PatternKind::Float(_) => Float::width_of(ty).is_some(),
                _ => is_whole,
            }
        });
        for pattern in inside {
            self.pattern(pattern, Value::Other);
        }
        let unknown = opaque.and_then(|ty| self.opaque(ty).unknown());
        let unknown = unknown.unwrap_or_else(|| Unknown {
            why: "the solver does not know which pattern of a `match` fits".to_string(),
        });
        self.terms.free(Domain::Bool, Some(unknown))
    }
}

/// The number of a variant.
pub(super) fn number(index: usize) -> Term {
    Term::Int(ExactInt::from(index as u128))
}
