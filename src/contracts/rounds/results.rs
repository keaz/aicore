//! The limits of the results of `*`, `/`, `%`, `&`, `|`, `^` and the shifts, when the walk
//! asks about all places.
//!
//! These results are no sums of their operands. A normal check knows only what
//! [`facts_about`](super::facts_about) says about them.

use super::{within, Known, Source, Sum, Walk, Way};
use crate::ast::{BinOp, ARITH_BUILTIN_PREFIX, CONVERT_BUILTIN_PREFIX};
use crate::const_eval::IntKind;
use crate::ir;

/// `x.saturating_add(y)`, `x.checked_to_u8()` and the like, for which the compiler has
/// functions with names of their own.
#[derive(Clone, Copy)]
pub(super) struct NumberMethod<'a> {
    /// The operation, such as `saturating_add`. A conversion has only a mode.
    name: &'a str,
    /// The type of the number.
    ty: &'a str,
}

impl<'a> NumberMethod<'a> {
    pub(super) fn of(callee: &'a ir::Expr) -> Option<Self> {
        let ir::ExprKind::Var(name) = &callee.kind else {
            return None;
        };
        let method = name.strip_prefix(ARITH_BUILTIN_PREFIX);
        let method = method.or_else(|| name.strip_prefix(CONVERT_BUILTIN_PREFIX))?;
        let (name, ty) = method.split_once(':')?;
        Some(Self { name, ty })
    }
}

fn number(number: i128) -> Sum {
    Sum::number(number)
}

/// `left - right`, which is not negative when `left` is at least `right`.
fn minus(left: &Sum, right: &Sum) -> Option<Sum> {
    left.plus(-1, right)
}

/// `-sum - 1`, which is not negative when `sum` is.
fn below_zero(sum: &Sum) -> Option<Sum> {
    minus(&number(-1), sum)
}

impl<'p> Walk<'p, '_> {
    /// The result of `method`: any value of its type. A `saturating_` function has the exact
    /// sum, or the largest or smallest number when the sum is outside of the type.
    pub(super) fn result_of_method(
        &mut self,
        way: &mut Way,
        method: Option<NumberMethod>,
        values: &[Known],
    ) -> Known {
        let Some(NumberMethod { name, ty }) = method else {
            return Known::Nothing;
        };
        if name.starts_with("checked") {
            let ty = format!("Option[{ty}]");
            return self.from(Source::Calculation, |walk| walk.any(way, Some(&ty)));
        }
        let Some(kind) = IntKind::from_type_name(ty) else {
            return Known::Nothing;
        };
        let value = self.from(Source::Calculation, |walk| walk.any_int(way, Some(kind)));
        // A sum of the walk has no more bits than the largest types.
        let factor = match name {
            _ if kind.bits == 128 => return value,
            "saturating_add" => 1,
            "saturating_sub" => -1,
            _ => return value,
        };
        if let (Known::Int(result, _), [Known::Int(a, _), Known::Int(b, _)]) = (&value, values) {
            let facts = self.facts_with_types(way, &[a, b], kind);
            let holds = |sum: Option<Sum>| sum.is_some_and(|sum| facts.prove(&sum, &self.effort));
            let mut found = Vec::new();
            // Below the largest number, the result is not less than the exact one.
            let exact = a.plus(factor, b);
            if let Some(exact) = &exact {
                if holds(minus(exact, &number(kind.min()))) {
                    found.push(minus(exact, result));
                }
                if holds(minus(&number(kind.max()), exact)) {
                    found.push(minus(result, exact));
                }
            }
            // Without the limits of the type, the step would go in the same direction.
            let step = b.times(factor);
            if holds(step.clone()) {
                found.push(minus(result, a));
            }
            if holds(step.and_then(|step| step.times(-1))) {
                found.push(minus(a, result));
            }
            if factor == 1 && holds(Some(a.clone())) {
                found.push(minus(result, b));
            }
            found
                .into_iter()
                .flatten()
                .for_each(|fact| way.facts.add(fact));
        }
        value
    }

    /// The smallest and the largest value of `a * b`, when both have such limits.
    pub(super) fn limits_of_product(
        &self,
        way: &Way,
        kind: IntKind,
        a: &Sum,
        b: &Sum,
    ) -> Option<(i128, i128)> {
        self.talk.as_ref()?;
        let facts = self.facts_with_types(way, &[a, b], kind);
        let limits = |sum: &Sum| {
            let (low, high) = facts.limits_of(sum, &self.effort);
            low.zip(high)
        };
        let ((a_low, a_high), (b_low, b_high)) = limits(a).zip(limits(b))?;
        let corners = [
            a_low.checked_mul(b_low)?,
            a_low.checked_mul(b_high)?,
            a_high.checked_mul(b_low)?,
            a_high.checked_mul(b_high)?,
        ];
        let (first, last) = (corners.iter().min()?, corners.iter().max()?);
        Some((*first, *last))
    }

    /// What is true for `value`, the result of `a op b` after its check.
    pub(super) fn limits_of_result(
        &self,
        way: &Way,
        op: BinOp,
        kind: IntKind,
        [a, b]: [&Sum; 2],
        value: &Sum,
    ) -> Vec<Sum> {
        let proves = |sum: Option<Sum>| sum.is_some_and(|sum| way.facts.prove(&sum, &self.effort));
        let is_from_0 = |sum: &Sum| proves(Some(sum.clone()));
        let is_negative = |sum: &Sum| proves(below_zero(sum));
        let is_from_1 = |sum: &Sum| proves(minus(sum, &number(1)));
        // `low <= value <= high`
        let between = |low: &Sum, high: &Sum| vec![minus(value, low), minus(high, value)];
        let zero = number(0);
        let amount = b.as_number();
        let facts = match op {
            BinOp::Mul => {
                let mut facts = Vec::new();
                if let Some((low, high)) = self.limits_of_product(way, kind, a, b) {
                    facts = between(&number(low), &number(high));
                }
                for (side, other) in [(a, b), (b, a)] {
                    if is_from_0(side) && is_from_1(other) {
                        facts.push(minus(value, side));
                    }
                }
                facts
            }
            // `facts_about` knows more about these two.
            BinOp::Div if amount.is_some_and(|by| by > 0) => Vec::new(),
            BinOp::Shr if amount.is_some_and(|by| (0..=62).contains(&by)) => Vec::new(),
            BinOp::Div if is_from_0(a) => match a.times(-1) {
                Some(_) if is_from_0(b) => between(&zero, a),
                Some(negated) => between(&negated, a),
                None => Vec::new(),
            },
            BinOp::Div if is_negative(a) && is_from_1(b) => between(a, &zero),
            // The remainder has the sign of `a`, and is never further from 0 than `a`.
            BinOp::Mod => {
                let mut facts = match (is_from_0(a), is_negative(a)) {
                    (true, _) => between(&zero, a),
                    (_, true) => between(a, &zero),
                    _ => Vec::new(),
                };
                if let Some(most) = amount.and_then(i128::checked_abs) {
                    facts.extend(between(&number(1 - most), &number(most - 1)));
                }
                facts
            }
            BinOp::BitAnd if is_negative(a) && is_negative(b) => {
                vec![below_zero(value), minus(a, value), minus(b, value)]
            }
            BinOp::BitOr | BinOp::BitXor if is_from_0(a) && is_from_0(b) => {
                let mut facts = vec![Some(value.clone())];
                facts.push(a.plus(1, b).and_then(|sum| minus(&sum, value)));
                if op == BinOp::BitOr {
                    facts.extend([minus(value, a), minus(value, b)]);
                }
                facts
            }
            // More bits bring a negative number closer to 0.
            BinOp::BitOr => {
                let negative = [a, b].into_iter().filter(|side| is_negative(side));
                let facts = negative.map(|side| [below_zero(value), minus(value, side)]);
                facts.flatten().collect()
            }
            // `a << b` is `a * 2^b` when no bit is lost.
            BinOp::Shl => {
                let times = amount.filter(|bits| (0..=62).contains(bits));
                let times = times.and_then(|bits| a.times(1 << bits));
                match times.filter(|it| within(it, kind).into_iter().all(proves)) {
                    Some(times) => between(&times, &times),
                    None => Vec::new(),
                }
            }
            BinOp::Shr | BinOp::Ushr if is_from_0(a) => between(&zero, a),
            BinOp::Shr if is_negative(a) => vec![minus(value, a), below_zero(value)],
            // The new bits are 0.
            BinOp::Ushr => match amount {
                Some(bits) if bits >= 1 && bits < i128::from(kind.bits) && kind.bits <= 64 => {
                    let left = u32::from(kind.bits) - bits as u32;
                    between(&zero, &number((1 << left) - 1))
                }
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
        facts.into_iter().flatten().collect()
    }
}
