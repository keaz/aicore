//! The values that the condition of a refinement type or a newtype allows, when it only
//! compares `self` with constants: `1 <= self && self <= 65535`, `self != 0`.
//!
//! The values are ranges of positions. The position of an integer is the number, that of a
//! `Char` its code, `false` and `true` have 0 and 1, and the position of a float counts the
//! floats of its width from `0.0` on. So `self < 1.0` ends at the float before `1.0`, and
//! each rule here is one about integers. NaN has no position: a range never contains it,
//! also when the condition allows it.

use std::collections::BTreeMap;

use crate::ast::{BinOp, IntPatternValue as ExactInt, UnaryOp};
use crate::const_eval::{fit_to_slot, ConstEvalError, ConstValue, IntKind, NumKind};
use crate::ir::{self, FloatLiteralWidth};

/// The type that a condition stands on. `String` has no positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Base {
    Number(NumKind),
    Char,
    Bool,
}

/// A range of positions with both ends.
pub(crate) type Range = (ExactInt, ExactInt);

/// The values of a type that fulfill its condition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allowed {
    pub(crate) base: Base,
    /// Sorted, and with a gap between two of them.
    pub(crate) ranges: Vec<Range>,
}

impl Allowed {
    /// What the conditions of the newtypes and refinement types of `program` allow.
    pub(crate) fn of_types(program: &ir::Program) -> BTreeMap<ir::SymbolId, Self> {
        let types = program.items.iter().filter_map(|item| match item {
            ir::Item::Struct(def) if def.shape.is_one_value() => {
                let ranges = program.allowed_values.get(&def.symbol)?.clone();
                let base = def.fields.first().map(|field| field.ty);
                let base = program.types.iter().find(|it| Some(it.id) == base)?;
                let base = Base::from_type_name(&base.repr)?;
                Some((def.symbol, Self { base, ranges }))
            }
            _ => None,
        });
        types.collect()
    }

    /// The type of the values, when they are integers.
    pub(crate) fn integer(&self) -> Option<IntKind> {
        match self.base {
            Base::Number(NumKind::Int(kind)) => Some(kind),
            _ => None,
        }
    }

    pub(crate) fn is_integer(&self) -> bool {
        self.integer().is_some()
    }

    pub(crate) fn contains(&self, position: ExactInt) -> bool {
        let mut ranges = self.ranges.iter();
        ranges.any(|(low, high)| *low <= position && position <= *high)
    }
}

/// A condition that has ranges.
#[derive(Debug, Clone)]
pub(crate) enum Condition<'e> {
    /// `self`, for a `Bool`.
    Value,
    /// A `Bool` without `self`.
    Constant(&'e ir::Expr),
    /// `self op constant`.
    Compare(BinOp, &'e ir::Expr),
    Not(Box<Self>),
    And(Box<Self>, Box<Self>),
    Or(Box<Self>, Box<Self>),
}

impl Base {
    pub(crate) fn from_type_name(name: &str) -> Option<Self> {
        match name {
            "Char" => Some(Base::Char),
            "Bool" => Some(Base::Bool),
            name => NumKind::from_type_name(name).map(Base::Number),
        }
    }

    fn number(self) -> Option<NumKind> {
        match self {
            Base::Number(kind) => Some(kind),
            Base::Char | Base::Bool => None,
        }
    }

    /// The positions of all values.
    fn all(self) -> Vec<Range> {
        let range = |low: i128, high: i128| (ExactInt::from(low), ExactInt::from(high));
        match self {
            Base::Number(NumKind::Int(kind)) => vec![kind.limits()],
            Base::Number(NumKind::Float(width)) => {
                let last = float_position(f64::INFINITY, width);
                vec![range(-last, last)]
            }
            Base::Char => {
                // The codes between them are no characters.
                vec![range(0, 0xD7FF), range(0xE000, 0x10FFFF)]
            }
            Base::Bool => vec![range(0, 1)],
        }
    }

    /// `None` for NaN.
    pub(crate) fn position(self, value: &ConstValue) -> Option<ExactInt> {
        Some(match (self, value) {
            (Base::Number(NumKind::Int(_)), ConstValue::Int { value, .. }) => *value,
            (Base::Number(NumKind::Float(width)), ConstValue::Float { value, .. }) => {
                if value.is_nan() {
                    return None;
                }
                ExactInt::from(float_position(*value, width))
            }
            (Base::Char, ConstValue::Char(value)) => ExactInt::from(u128::from(u32::from(*value))),
            (Base::Bool, ConstValue::Bool(value)) => ExactInt::from(u128::from(*value)),
            _ => return None,
        })
    }
}

/// How many floats of the width `width` are between `0.0` and `value`, below 0 for a
/// negative one.
fn float_position(value: f64, width: FloatLiteralWidth) -> i128 {
    let size = value.abs();
    let distance = match width {
        FloatLiteralWidth::W32 => i128::from((size as f32).to_bits()),
        FloatLiteralWidth::W64 => i128::from(size.to_bits()),
    };
    if value < 0.0 {
        -distance
    } else {
        distance
    }
}

/// `range` without the infinite values, when it has others.
pub(crate) fn finite(range: Range, width: FloatLiteralWidth) -> Range {
    let last = float_position(f64::INFINITY, width) - 1;
    let ends = (
        range.0.max(ExactInt::from(-last)),
        range.1.min(ExactInt::from(last)),
    );
    if ends.0 <= ends.1 {
        ends
    } else {
        range
    }
}

/// The float with the position `position`.
pub(crate) fn float_at(position: ExactInt, width: FloatLiteralWidth) -> f64 {
    let distance = position.magnitude();
    let size = match width {
        FloatLiteralWidth::W32 => f64::from(f32::from_bits(distance as u32)),
        FloatLiteralWidth::W64 => f64::from_bits(distance as u64),
    };
    if position.is_negative() {
        -size
    } else {
        size
    }
}

/// `self` in a condition, before and after [`ir::resolve_invariant_self`].
fn is_self(expr: &ir::Expr) -> bool {
    matches!(&expr.kind, ir::ExprKind::Var(name) if name == "self" || name == "0")
}

/// Whether the evaluator of constants can compute `expr`. A name that is not `self` is one
/// of a constant.
fn is_constant(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Int(..)
        | ir::ExprKind::Float(..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::Call { is_path: true, .. } => true,
        ir::ExprKind::Var(_) => !is_self(expr),
        ir::ExprKind::Unary { expr, .. } | ir::ExprKind::FieldAccess { base: expr, .. } => {
            is_constant(expr)
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => is_constant(lhs) && is_constant(rhs),
        _ => false,
    }
}

/// `constant op self` as `self op constant`.
fn mirrored(op: BinOp) -> BinOp {
    match op {
        BinOp::Lt => BinOp::Gt,
        BinOp::Le => BinOp::Ge,
        BinOp::Gt => BinOp::Lt,
        BinOp::Ge => BinOp::Le,
        op => op,
    }
}

impl<'e> Condition<'e> {
    /// `None` for a condition that has no ranges, such as `self % 2 == 0`.
    pub(crate) fn of(expr: &'e ir::Expr) -> Option<Self> {
        let of = |expr| Self::of(expr).map(Box::new);
        if is_self(expr) {
            return Some(Self::Value);
        }
        if is_constant(expr) {
            return Some(Self::Constant(expr));
        }
        match &expr.kind {
            ir::ExprKind::Unary {
                op: UnaryOp::Not,
                expr,
            } => of(expr).map(Self::Not),
            ir::ExprKind::Binary { op, lhs, rhs } => match op {
                BinOp::And => Some(Self::And(of(lhs)?, of(rhs)?)),
                BinOp::Or => Some(Self::Or(of(lhs)?, of(rhs)?)),
                op if !op.is_comparison() => None,
                op if is_self(lhs) && is_constant(rhs) => Some(Self::Compare(*op, rhs)),
                op if is_self(rhs) && is_constant(lhs) => Some(Self::Compare(mirrored(*op), lhs)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether NaN can fulfill the condition. `false` is certain.
    pub(crate) fn can_allow_nan(&self) -> bool {
        match self {
            Self::Compare(op, _) => *op == BinOp::Ne,
            Self::And(lhs, rhs) => lhs.can_allow_nan() && rhs.can_allow_nan(),
            Self::Or(lhs, rhs) => lhs.can_allow_nan() || rhs.can_allow_nan(),
            Self::Value | Self::Constant(_) | Self::Not(_) => true,
        }
    }

    /// The positions of the values of `base` that fulfill the condition, in their order and
    /// with a gap between two ranges. `constant` computes a constant, for a slot of a
    /// number type when there is one, and gives `None` for one that already has an error.
    pub(crate) fn ranges(
        &self,
        base: Base,
        constant: &mut dyn FnMut(
            &ir::Expr,
            Option<NumKind>,
        ) -> Result<Option<ConstValue>, ConstEvalError>,
    ) -> Result<Option<Vec<Range>>, ConstEvalError> {
        let mut of = |part: &Self| part.ranges(base, constant);
        Ok(match self {
            Self::Value => {
                let truth = ExactInt::from(1_u128);
                Some(vec![(truth, truth)])
            }
            Self::Not(part) => of(part)?.map(|part| without(&base.all(), &part)),
            Self::And(lhs, rhs) => match (of(lhs)?, of(rhs)?) {
                (Some(lhs), Some(rhs)) => Some(in_both(&lhs, &rhs)),
                _ => None,
            },
            Self::Or(lhs, rhs) => match (of(lhs)?, of(rhs)?) {
                (Some(lhs), Some(rhs)) => {
                    let all = base.all();
                    let neither = in_both(&without(&all, &lhs), &without(&all, &rhs));
                    Some(without(&all, &neither))
                }
                _ => None,
            },
            Self::Constant(expr) => constant(expr, None)?.map(|value| match value {
                ConstValue::Bool(true) => base.all(),
                _ => Vec::new(),
            }),
            Self::Compare(op, expr) => {
                let Some(value) = constant(expr, base.number())? else {
                    return Ok(None);
                };
                let value = fit_to_slot(value, base.number(), expr.span)?;
                let Some(position) = base.position(&value) else {
                    // Only `!=` is true for NaN.
                    let is_true = *op == BinOp::Ne;
                    return Ok(Some(if is_true { base.all() } else { Vec::new() }));
                };
                let (all, at) = (base.all(), [(position, position)]);
                let (Some(&(low, _)), Some(&(_, high))) = (all.first(), all.last()) else {
                    return Ok(None);
                };
                Some(match op {
                    BinOp::Eq => in_both(&all, &at),
                    BinOp::Ne => without(&all, &at),
                    BinOp::Le => in_both(&all, &[(low, position)]),
                    BinOp::Gt => without(&all, &[(low, position)]),
                    BinOp::Ge => in_both(&all, &[(position, high)]),
                    BinOp::Lt => without(&all, &[(position, high)]),
                    _ => return Ok(None),
                })
            }
        })
    }
}

/// The positions in both lists.
fn in_both(lhs: &[Range], rhs: &[Range]) -> Vec<Range> {
    let pairs = lhs.iter().flat_map(|a| rhs.iter().map(move |b| (a, b)));
    let shared = pairs.map(|(a, b)| (a.0.max(b.0), a.1.min(b.1)));
    shared.filter(|(low, high)| low <= high).collect()
}

/// The positions in `ranges` that are not in `taken`.
fn without(ranges: &[Range], taken: &[Range]) -> Vec<Range> {
    let one = ExactInt::from(1_u128);
    let mut left = ranges.to_vec();
    for &(low, high) in taken {
        let cut = |(first, last): Range| {
            if last < low || high < first {
                return [Some((first, last)), None];
            }
            // Both numbers are between the ends of a type, so no result is too large.
            let before = (first < low).then(|| low.checked_op(BinOp::Sub, one));
            let after = (high < last).then(|| high.checked_op(BinOp::Add, one));
            [
                before.flatten().map(|end| (first, end)),
                after.flatten().map(|start| (start, last)),
            ]
        };
        left = left.into_iter().flat_map(cut).flatten().collect();
    }
    left
}

/// Whether each value in `ranges` is in `others` too.
pub(crate) fn is_part_of(ranges: &[Range], others: &[Range]) -> bool {
    without(ranges, others).is_empty()
}

/// The range that contains the values between the ends of `ranges`, for an integer type.
pub(crate) fn hull(ranges: &[Range]) -> Option<Range> {
    Some((ranges.first()?.0, ranges.last()?.1))
}

/// The ranges for a generator of values, each with the position to start from: the one
/// that is nearest to `simplest`. The range that starts nearest to it comes first.
pub(crate) fn from_simplest(ranges: &[Range], simplest: ExactInt) -> Vec<(ExactInt, Range)> {
    let start = |&(low, high): &Range| (simplest.max(low).min(high), (low, high));
    let mut starts: Vec<_> = ranges.iter().map(start).collect();
    let distance = |(start, _): &(ExactInt, Range)| {
        let distance = start.checked_op(BinOp::Sub, simplest);
        (
            distance.map_or(u128::MAX, ExactInt::magnitude),
            *start < simplest,
        )
    };
    starts.sort_by_key(distance);
    starts
}
