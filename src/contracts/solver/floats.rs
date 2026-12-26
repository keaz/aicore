//! Floats in the run of a function: the arithmetic and the comparisons of IEEE 754, as
//! the program does them.
//!
//! Only a run uses these values. The verifiers know nothing about a float, because a
//! rounded sum is not the exact one, and no comparison with NaN is true.

use std::fmt;

use crate::ast::{BinOp, FloatLiteralWidth, IntPatternValue as ExactInt};
use crate::const_eval::{float_op, round_float, NumKind};

/// A `Float32` or a `Float64`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Float {
    /// Each `Float32` is a `Float64` too.
    value: f64,
    width: FloatLiteralWidth,
}

/// The same bits. The program compares with [`Float::compare`].
impl PartialEq for Float {
    fn eq(&self, other: &Self) -> bool {
        self.width == other.width && self.value.to_bits() == other.value.to_bits()
    }
}

impl Eq for Float {}

impl Float {
    /// `value`, rounded to a float of this width.
    pub(crate) fn new(value: f64, width: FloatLiteralWidth) -> Self {
        let value = round_float(value, width);
        Self { value, width }
    }

    /// The float next to `value`.
    pub(crate) fn of_int(value: ExactInt, width: FloatLiteralWidth) -> Self {
        let magnitude = value.magnitude();
        // Not by way of a `Float64`, which would round two times.
        let value = match (width, value.is_negative()) {
            (FloatLiteralWidth::W32, false) => f64::from(magnitude as f32),
            (FloatLiteralWidth::W32, true) => -f64::from(magnitude as f32),
            (FloatLiteralWidth::W64, false) => magnitude as f64,
            (FloatLiteralWidth::W64, true) => -(magnitude as f64),
        };
        Self { value, width }
    }

    /// The width of the float type `name`.
    pub(crate) fn width_of(name: &str) -> Option<FloatLiteralWidth> {
        match NumKind::from_type_name(name) {
            Some(NumKind::Float(width)) => Some(width),
            _ => None,
        }
    }

    pub(super) fn negated(self) -> Self {
        let value = -self.value;
        Self { value, ..self }
    }

    /// `value`, rounded to a float of the same width.
    pub(crate) fn with_value(self, value: f64) -> Self {
        Self::new(value, self.width)
    }

    /// The result of a function that IEEE 754 defines exactly, such as the square root.
    pub(super) fn exact(self, function: fn(f64) -> f64) -> Self {
        let value = function(self.value);
        Self { value, ..self }
    }

    /// The whole number that is left without the digits after the point. `None` for NaN,
    /// an infinity and a number that is too large for each integer type.
    pub(super) fn whole(self) -> Option<ExactInt> {
        let size = self.value.trunc().abs();
        // 2^128 is the first number that `u128` does not have.
        let is_small = size < 2f64.powi(128);
        is_small.then(|| ExactInt::new(self.value < 0.0, size as u128))
    }

    pub(in crate::contracts) fn is_nan(self) -> bool {
        self.value.is_nan()
    }

    pub(super) fn is_negative(self) -> bool {
        self.value < 0.0
    }

    pub(super) fn converted(self, width: FloatLiteralWidth) -> Self {
        Self::new(self.value, width)
    }

    /// `a + b`, `a - b`, `a * b` or `a / b`, rounded one time. It never panics.
    pub(super) fn arithmetic(self, op: BinOp, other: Self) -> Option<Self> {
        let is_arithmetic = matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div);
        if self.width != other.width || !is_arithmetic {
            return None;
        }
        let (a, b, width) = (self.value, other.value, self.width);
        let value = match width {
            FloatLiteralWidth::W32 => f64::from(float_op(op, a as f32, b as f32)),
            FloatLiteralWidth::W64 => float_op(op, a, b),
        };
        Some(Self { value, width })
    }

    /// With NaN only `!=` is true, and `-0.0 == 0.0`.
    pub(super) fn compare(self, op: BinOp, other: Self) -> Option<bool> {
        let (a, b) = (self.value, other.value);
        Some(match op {
            BinOp::Eq => a == b,
            BinOp::Ne => a != b,
            BinOp::Lt => a < b,
            BinOp::Le => a <= b,
            BinOp::Gt => a > b,
            BinOp::Ge => a >= b,
            _ => return None,
        })
    }

    /// The number of the float when all floats of its width are counted from 0.0. The
    /// next float has the next number, and both zeros have the number 0. NaN has none.
    fn place(self) -> Option<ExactInt> {
        if self.value.is_nan() {
            return None;
        }
        let size = self.value.abs();
        let number = match self.width {
            FloatLiteralWidth::W32 => u128::from((size as f32).to_bits()),
            FloatLiteralWidth::W64 => u128::from(size.to_bits()),
        };
        Some(ExactInt::new(self.value < 0.0, number))
    }

    /// The finite float that is `by` places after this one.
    pub(crate) fn moved(self, by: ExactInt) -> Option<Self> {
        let place = self.place()?.checked_op(BinOp::Add, by)?;
        let size = match self.width {
            FloatLiteralWidth::W32 => {
                let bits = u32::try_from(place.magnitude()).ok()?;
                f64::from(f32::from_bits(bits))
            }
            FloatLiteralWidth::W64 => f64::from_bits(u64::try_from(place.magnitude()).ok()?),
        };
        let value = if place.is_negative() { -size } else { size };
        size.is_finite().then_some(Self { value, ..self })
    }

    /// The float in the middle between two others, in the order of the floats.
    pub(crate) fn between(self, other: Self) -> Option<Self> {
        let distance = other.place()?.checked_op(BinOp::Sub, self.place()?)?;
        let half = distance.checked_op(BinOp::Div, ExactInt::from(2u128))?;
        self.moved(half)
    }

    /// The same as [`Self::place`], for the difference of the sides of a comparison.
    pub(crate) fn difference(self, other: Self) -> Option<ExactInt> {
        self.place()?.checked_op(BinOp::Sub, other.place()?)
    }

    pub(crate) fn is_zero(self) -> bool {
        self.value == 0.0
    }
}

/// The value as the program writes it. A literal with this text is this float.
impl fmt::Display for Float {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.width == FloatLiteralWidth::W32 {
            // The program reads a `Float64` first and rounds it then.
            let short = format!("{:?}", self.value as f32);
            let read = short.parse::<f64>().unwrap_or(f64::NAN);
            if f64::from(read as f32) == self.value {
                return f.write_str(&short);
            }
        }
        write!(f, "{:?}", self.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTHS: [FloatLiteralWidth; 2] = [FloatLiteralWidth::W32, FloatLiteralWidth::W64];

    fn step(value: f64, width: FloatLiteralWidth, by: i128) -> Option<f64> {
        let moved = Float::new(value, width).moved(ExactInt::from(by));
        moved.map(|it| it.value)
    }

    #[test]
    fn the_next_float_has_the_next_place() {
        let (narrow, wide) = (WIDTHS[0], WIDTHS[1]);
        assert_eq!(step(1.0, wide, 1), Some(1.0 + f64::EPSILON));
        assert_eq!(step(-1.0, wide, -1), Some(-1.0 - f64::EPSILON));
        assert_eq!(step(1.0, narrow, 1), Some(1.0 + f64::from(f32::EPSILON)));
        for width in WIDTHS {
            // Both zeros are one place.
            let above = step(0.0, width, 1).expect("above");
            assert!(above > 0.0);
            assert_eq!(step(-0.0, width, 1), Some(above));
            assert_eq!(step(0.0, width, -1), Some(-above));
            assert_eq!(step(-above, width, 2), Some(above));
            // No infinity and no NaN.
            let largest = match width {
                FloatLiteralWidth::W32 => f64::from(f32::MAX),
                FloatLiteralWidth::W64 => f64::MAX,
            };
            assert_eq!(step(largest, width, 1), None);
            assert_eq!(step(-largest, width, -1), None);
            assert_eq!(step(f64::NAN, width, 1), None);
        }
    }

    #[test]
    fn nan_is_in_no_order() {
        let nan = Float::new(f64::NAN, WIDTHS[1]);
        let one = Float::new(1.0, WIDTHS[1]);
        for (a, b) in [(nan, one), (one, nan), (nan, nan)] {
            for op in [BinOp::Eq, BinOp::Lt, BinOp::Le, BinOp::Gt, BinOp::Ge] {
                assert_eq!(a.compare(op, b), Some(false));
            }
            assert_eq!(a.compare(BinOp::Ne, b), Some(true));
            assert_eq!(a.difference(b), None);
        }
        assert_eq!(nan, nan);
    }

    #[test]
    fn a_literal_with_the_text_is_the_same_float() {
        let mut bits = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..200_000 {
            bits = bits.wrapping_mul(0xD134_2543_DE82_EF95).wrapping_add(1);
            let wide = Float::new(f64::from_bits(bits), WIDTHS[1]);
            let narrow = f64::from(f32::from_bits((bits >> 32) as u32));
            for float in [wide, Float::new(narrow, WIDTHS[0])] {
                if float.value.is_finite() {
                    let read = float.to_string().parse::<f64>().expect("a float");
                    assert_eq!(Float::new(read, float.width), float);
                    assert!(float.to_string().contains(['.', 'e']), "{float}");
                }
            }
        }
    }

    #[test]
    fn a_whole_number_becomes_the_closest_float() {
        // 2^24 + 1 is between two floats, and 2^24 is the even one.
        let of = |value: i128, width| Float::of_int(ExactInt::from(value), width).value;
        assert_eq!(of(16_777_217, WIDTHS[0]), 16_777_216.0);
        assert_eq!(of(-16_777_217, WIDTHS[1]), -16_777_217.0);
        // A `Float64` on the way would give 2^60.
        let hard = (1i128 << 60) + (1 << 36) + 1;
        assert_eq!(of(hard, WIDTHS[0]), f64::from(hard as f32));
        assert_ne!(of(hard, WIDTHS[0]), f64::from((hard as f64) as f32));
    }
}
