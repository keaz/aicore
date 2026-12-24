//! Arithmetic on integers that are exact for every integer type, from `Int128`'s
//! minimum to `UInt128`'s maximum.

use std::ops::Neg;

use super::IntKind;
use crate::ast::{BinOp, IntPatternValue as ExactInt};

impl ExactInt {
    pub(super) fn is_zero(self) -> bool {
        self.magnitude() == 0
    }

    /// The number as 128 bits in two's complement.
    pub(super) fn bits(self) -> u128 {
        self.to_i128_wrapping() as u128
    }

    /// The value of `kind` that the low bits of `bits` stand for.
    pub(super) fn from_bits(bits: u128, kind: IntKind) -> Self {
        let unused = 128 - u32::from(kind.bits);
        if kind.signed {
            Self::from(((bits << unused) as i128) >> unused)
        } else {
            Self::from((bits << unused) >> unused)
        }
    }

    /// `self op rhs` for `+`, `-`, `*`, `/` and `%`. `None` when no integer type
    /// holds the result, or when `rhs` is zero in a division.
    pub(super) fn checked_op(self, op: BinOp, rhs: Self) -> Option<Self> {
        let has_other_sign = self.is_negative() != rhs.is_negative();
        let (a, b) = (self.magnitude(), rhs.magnitude());
        Some(match op {
            BinOp::Add if has_other_sign && a < b => Self::new(rhs.is_negative(), b - a),
            BinOp::Add if has_other_sign => Self::new(self.is_negative(), a - b),
            BinOp::Add => Self::new(self.is_negative(), a.checked_add(b)?),
            BinOp::Sub => return self.checked_op(BinOp::Add, -rhs),
            BinOp::Mul => Self::new(has_other_sign, a.checked_mul(b)?),
            BinOp::Div => Self::new(has_other_sign, a.checked_div(b)?),
            BinOp::Mod => Self::new(self.is_negative(), a.checked_rem(b)?),
            _ => return None,
        })
    }
}

impl From<u128> for ExactInt {
    fn from(value: u128) -> Self {
        Self::new(false, value)
    }
}

impl From<i128> for ExactInt {
    fn from(value: i128) -> Self {
        Self::new(value < 0, value.unsigned_abs())
    }
}

impl Neg for ExactInt {
    type Output = Self;

    fn neg(self) -> Self {
        Self::new(!self.is_negative(), self.magnitude())
    }
}
