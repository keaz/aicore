//! What the interval verifier knows about a value.

use std::collections::BTreeMap;
use std::rc::Rc;

use super::intervals::TypeNames;
use crate::ast::IntPatternValue as ExactInt;
use crate::condition_ranges::{hull, Allowed, Base};
use crate::const_eval::{IntKind, NumKind};
use crate::ir;

/// The integers from `lower` to `upper`; `None` is no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct IntRange {
    pub(super) lower: Option<i128>,
    pub(super) upper: Option<i128>,
}

impl IntRange {
    pub(super) const ALL: IntRange = IntRange {
        lower: None,
        upper: None,
    };

    pub(super) fn of_kind(kind: IntKind) -> Self {
        // `IntKind::max` is too small for `UInt128`.
        let has_max = kind.signed || kind.bits < 128;
        Self {
            lower: Some(kind.min()),
            upper: has_max.then(|| kind.max()),
        }
    }

    pub(super) fn exactly(value: i128) -> Self {
        Self {
            lower: Some(value),
            upper: Some(value),
        }
    }

    pub(super) fn single_value(self) -> Option<i128> {
        self.lower.filter(|_| self.lower == self.upper)
    }

    pub(super) fn is_empty(self) -> bool {
        matches!((self.lower, self.upper), (Some(lower), Some(upper)) if lower > upper)
    }

    pub(super) fn meet(self, other: Self) -> Self {
        let tighter = |a: Option<i128>, b: Option<i128>, pick: fn(i128, i128) -> i128| match (a, b)
        {
            (Some(a), Some(b)) => Some(pick(a, b)),
            (a, b) => a.or(b),
        };
        Self {
            lower: tighter(self.lower, other.lower, i128::max),
            upper: tighter(self.upper, other.upper, i128::min),
        }
    }

    /// The smallest range with the values of both.
    pub(super) fn join(self, other: Self) -> Self {
        let lower = self.lower.zip(other.lower);
        let upper = self.upper.zip(other.upper);
        Self {
            lower: lower.map(|(a, b)| a.min(b)),
            upper: upper.map(|(a, b)| a.max(b)),
        }
    }

    /// Whether each value of this range is in `limits`.
    pub(super) fn is_within(self, limits: Self) -> bool {
        self.meet(limits) == self
    }

    // A bound that does not fit `i128` is no bound.

    pub(super) fn plus(self, other: Self) -> Self {
        let lower = self.lower.zip(other.lower);
        let upper = self.upper.zip(other.upper);
        Self {
            lower: lower.and_then(|(a, b)| a.checked_add(b)),
            upper: upper.and_then(|(a, b)| a.checked_add(b)),
        }
    }

    pub(super) fn minus(self, other: Self) -> Self {
        let lower = self.lower.zip(other.upper);
        let upper = self.upper.zip(other.lower);
        Self {
            lower: lower.and_then(|(a, b)| a.checked_sub(b)),
            upper: upper.and_then(|(a, b)| a.checked_sub(b)),
        }
    }

    pub(super) fn times(self, other: Self) -> Self {
        self.from_limits(other, i128::checked_mul)
    }

    /// `self / other`, rounded to zero; `None` when `other` can be zero.
    pub(super) fn divided_by(self, other: Self) -> Option<Self> {
        let has_sign = other.lower > Some(0) || other.upper.is_some_and(|upper| upper < 0);
        has_sign.then(|| self.from_limits(other, i128::checked_div))
    }

    /// `self % other`, with the sign of `self`; `None` when `other` can be zero.
    pub(super) fn remainder(self, other: Self) -> Option<Self> {
        self.divided_by(other)?;
        if let Some((a, b)) = self.single_value().zip(other.single_value()) {
            return a.checked_rem(b).map(Self::exactly);
        }
        let largest = |limit: Option<i128>| limit.and_then(i128::checked_abs);
        let largest = largest(other.lower).zip(largest(other.upper));
        let largest = largest.map(|(a, b)| a.max(b) - 1);
        let is_positive = self.lower >= Some(0);
        let is_negative = self.upper.is_some_and(|upper| upper <= 0);
        let limits = Self {
            lower: match is_positive {
                true => Some(0),
                false => largest.map(|largest| -largest),
            },
            upper: match is_negative {
                true => Some(0),
                false => largest,
            },
        };
        // The remainder is not farther from zero than `self`.
        Some(limits.meet(self.join(Self::exactly(0))))
    }

    /// The results of an operation that has its smallest and largest result for
    /// limits of both sides.
    fn from_limits(self, other: Self, compute: fn(i128, i128) -> Option<i128>) -> Self {
        let results = || {
            let mut results = Vec::with_capacity(4);
            for a in [self.lower?, self.upper?] {
                for b in [other.lower?, other.upper?] {
                    results.push(compute(a, b)?);
                }
            }
            Some(results)
        };
        match results() {
            Some(results) => Self {
                lower: results.iter().min().copied(),
                upper: results.iter().max().copied(),
            },
            None => Self::ALL,
        }
    }

    /// `self < other`.
    pub(super) fn less(self, other: Self) -> Outcomes {
        Outcomes {
            yes: !matches!((self.lower, other.upper), (Some(a), Some(b)) if a >= b),
            no: !matches!((self.upper, other.lower), (Some(a), Some(b)) if a < b),
            panics: false,
        }
    }

    pub(super) fn equal(self, other: Self) -> Outcomes {
        let same_value = self.single_value().is_some() && self == other;
        Outcomes {
            yes: !self.meet(other).is_empty(),
            no: !same_value,
            panics: false,
        }
    }

    pub(super) fn at_most(self, upper: Option<i128>) -> Self {
        self.meet(Self { lower: None, upper })
    }

    pub(super) fn at_least(self, lower: Option<i128>) -> Self {
        self.meet(Self { lower, upper: None })
    }

    /// The values that are less than some value of `other`.
    pub(super) fn below(self, other: Self) -> Self {
        self.at_most(other.upper.and_then(|upper| upper.checked_sub(1)))
    }

    /// The values that are greater than some value of `other`.
    pub(super) fn above(self, other: Self) -> Self {
        self.at_least(other.lower.and_then(|lower| lower.checked_add(1)))
    }

    /// The values that differ from `other`, as far as a range can show it.
    pub(super) fn without(self, other: Self) -> Self {
        let Some(value) = other.single_value() else {
            return self;
        };
        let mut rest = self;
        if self.lower == Some(value) {
            rest = rest.above(other);
        }
        if self.upper == Some(value) {
            rest = rest.below(other);
        }
        rest
    }
}

/// What can happen when a condition runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Outcomes {
    pub(super) yes: bool,
    pub(super) no: bool,
    pub(super) panics: bool,
}

impl Outcomes {
    pub(super) const ANY: Outcomes = Outcomes {
        yes: true,
        no: true,
        panics: true,
    };
    pub(super) const YES_OR_NO: Outcomes = Outcomes {
        panics: false,
        ..Outcomes::ANY
    };

    pub(super) fn only(value: bool) -> Self {
        Self {
            yes: value,
            no: !value,
            panics: false,
        }
    }

    pub(super) fn negated(self) -> Self {
        Self {
            yes: self.no,
            no: self.yes,
            ..self
        }
    }

    /// `self && rhs`: the right side runs only after a `true`.
    pub(super) fn and(self, rhs: Self) -> Self {
        Self {
            yes: self.yes && rhs.yes,
            no: self.no || (self.yes && rhs.no),
            panics: self.panics || (self.yes && rhs.panics),
        }
    }

    /// `self || rhs`: the right side runs only after a `false`.
    pub(super) fn or(self, rhs: Self) -> Self {
        self.negated().and(rhs.negated()).negated()
    }

    /// `self == rhs`.
    pub(super) fn equal(self, rhs: Self) -> Self {
        Self {
            yes: (self.yes && rhs.yes) || (self.no && rhs.no),
            no: (self.yes && rhs.no) || (self.no && rhs.yes),
            panics: self.panics || rhs.panics,
        }
    }

    pub(super) fn can_be(self, value: bool) -> bool {
        match value {
            true => self.yes,
            false => self.no,
        }
    }

    /// Whether nothing but `value` can happen.
    pub(super) fn is_only(self, value: bool) -> bool {
        self.yes == value && self.no != value && !self.panics
    }
}

/// What is known about a value.
#[derive(Debug, Clone)]
pub(super) enum Value {
    /// `kind` is unknown for a type with a name of its own.
    Int {
        range: IntRange,
        kind: Option<IntKind>,
    },
    /// The outcomes of the `Bool` as a condition.
    Bool(Outcomes),
    /// A `Char` or `String`: always equal to itself.
    Plain,
    /// A struct with the fields that something is known about. The field
    /// `REFERENCE_FIELD` is the value behind a reference.
    Fields(Rc<BTreeMap<String, Value>>),
    /// A reference: the value behind it can change.
    Reference,
    /// Any other type. It can be different from itself (NaN, an own `Eq`),
    /// and code of the program can run when it is compared.
    Other,
}

impl Value {
    pub(super) fn of_type(ty: ir::TypeId, types: &dyn TypeNames) -> Self {
        Self::of_type_name(types.type_name(ty).unwrap_or("<?>"))
    }

    pub(super) fn of_type_name(name: &str) -> Self {
        match (IntKind::from_type_name(name), name) {
            (Some(kind), _) => Value::Int {
                range: IntRange::of_kind(kind),
                kind: Some(kind),
            },
            (None, "Bool") => Value::Bool(Outcomes::YES_OR_NO),
            (None, "Char" | "String") => Value::Plain,
            (None, _) if name.starts_with("Ref[") || name.starts_with("RefMut[") => {
                Value::Reference
            }
            (None, _) => Value::Other,
        }
    }

    pub(super) fn int(range: IntRange, kind: Option<IntKind>) -> Self {
        Value::Int { range, kind }
    }

    pub(super) fn of_fields(fields: impl IntoIterator<Item = (String, Value)>) -> Self {
        Value::Fields(Rc::new(fields.into_iter().collect()))
    }

    /// The value when it is an integer in `range` too.
    pub(super) fn with_range(self, range: Option<IntRange>) -> Self {
        match (self, range) {
            (Value::Int { range, kind }, Some(other)) => Value::int(range.meet(other), kind),
            (Value::Other, Some(range)) => Value::int(range, None),
            (value, _) => value,
        }
    }

    pub(super) fn range(&self) -> Option<IntRange> {
        match self {
            Value::Int { range, .. } => Some(*range),
            _ => None,
        }
    }

    /// The value, which comes from inside of a type with a condition.
    pub(super) fn allowed_by(self, allowed: &Allowed) -> Self {
        let value = match (allowed.base, hull(&allowed.ranges)) {
            (Base::Number(NumKind::Int(kind)), Some((lower, upper))) => {
                let range = IntRange {
                    lower: lower.to_i128(),
                    upper: upper.to_i128(),
                };
                Value::int(range, Some(kind))
            }
            (Base::Bool, Some(_)) => {
                let has = |value: bool| allowed.contains(ExactInt::from(u128::from(value)));
                Value::Bool(Outcomes {
                    yes: has(true),
                    no: has(false),
                    panics: false,
                })
            }
            _ => return self,
        };
        let both = match (&self, &value) {
            (Value::Int { range, .. }, _) => value.clone().with_range(Some(*range)),
            (Value::Bool(known), Value::Bool(allowed)) => Value::Bool(Outcomes {
                yes: known.yes && allowed.yes,
                no: known.no && allowed.no,
                panics: known.panics,
            }),
            _ => return value,
        };
        // The program stops at a constructor that gets a value without a place here.
        match both {
            Value::Bool(Outcomes {
                yes: false,
                no: false,
                ..
            }) => value,
            both if both.is_impossible() => value,
            both => both,
        }
    }

    pub(super) fn is_impossible(&self) -> bool {
        self.range().is_some_and(IntRange::is_empty)
    }

    /// The field `name`, when something is known about it.
    pub(super) fn field(&self, name: &str) -> Value {
        match self {
            Value::Fields(fields) => fields.get(name).cloned().unwrap_or(Value::Other),
            Value::Reference => Value::Reference,
            _ => Value::Other,
        }
    }

    /// The value with `new` at the end of the fields `path`. `None` when the
    /// value there can change.
    pub(super) fn with_field(&self, path: &[&str], new: Value) -> Option<Value> {
        let Some((name, rest)) = path.split_first() else {
            return Some(new);
        };
        let mut fields = match self {
            Value::Fields(fields) => fields.as_ref().clone(),
            Value::Other => BTreeMap::new(),
            _ => return None,
        };
        let inner = self.field(name).with_field(rest, new)?;
        fields.insert(name.to_string(), inner);
        Some(Value::of_fields(fields))
    }

    /// What `self`, the value of a type, is when the value `known` goes there.
    pub(super) fn when(self, known: &Value) -> Value {
        match (self, known) {
            (value @ (Value::Int { .. } | Value::Other), Value::Int { range, .. }) => {
                value.with_range(Some(*range))
            }
            (Value::Bool(_), Value::Bool(_))
            | (Value::Reference | Value::Other, Value::Fields(_)) => known.clone(),
            (value, _) => value,
        }
    }

    /// What is known when the value is one of the two.
    pub(super) fn join(&self, other: &Value) -> Value {
        match (self, other) {
            (
                Value::Int { range, kind },
                Value::Int {
                    range: other,
                    kind: of_other,
                },
            ) => Value::int(range.join(*other), kind.filter(|_| kind == of_other)),
            (Value::Bool(one), Value::Bool(other)) => Value::Bool(Outcomes {
                yes: one.yes || other.yes,
                no: one.no || other.no,
                panics: one.panics || other.panics,
            }),
            (Value::Fields(one), Value::Fields(other)) => {
                let both = one.iter().filter_map(|(name, value)| {
                    let other = other.get(name)?;
                    Some((name.clone(), value.join(other)))
                });
                Value::of_fields(both)
            }
            (Value::Plain, Value::Plain) => Value::Plain,
            (Value::Reference, _) | (_, Value::Reference) => Value::Reference,
            _ => Value::Other,
        }
    }
}
