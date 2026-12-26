//! Numbers in the run of a function: arithmetic, shifts, bits and conversions.

use super::reasons::Reason;
use super::{ExactInt, Run, Stop, Value};
use crate::ast::{BinOp, CAST_BUILTIN_PREFIX, CONVERT_BUILTIN_PREFIX};
use crate::const_eval::IntKind;
use crate::contracts::solver::floats::Float;
use crate::contracts::solver::program::Type;
use crate::span::Span;

/// `a op b` in the type `kind`, for each operator that gives a number.
pub(super) fn integer_operation<'p>(
    op: BinOp,
    a: ExactInt,
    b: ExactInt,
    kind: IntKind,
    span: Span,
) -> Result<Value, Stop<'p>> {
    let bits = |bits: u128| Value::Int {
        value: ExactInt::from_bits(bits, kind),
        kind,
    };
    if op.is_shift() {
        let is_allowed = !b.is_negative() && b.magnitude() < u128::from(kind.bits);
        if !is_allowed {
            let reason = Reason::Shift {
                op,
                amount: b,
                bits: kind.bits,
            };
            return Err(Stop::Panic(reason, span));
        }
        let amount = b.magnitude() as u32;
        // The bits of the type, with zeros in front.
        let own = a.bits() << (128 - u32::from(kind.bits)) >> (128 - u32::from(kind.bits));
        return Ok(match op {
            BinOp::Shl => bits(own << amount),
            BinOp::Ushr => bits(own >> amount),
            // An unsigned number has no sign to keep.
            _ if kind.signed => bits(((a.bits() as i128) >> amount) as u128),
            _ => bits(own >> amount),
        });
    }
    match op {
        BinOp::BitAnd => Ok(bits(a.bits() & b.bits())),
        BinOp::BitOr => Ok(bits(a.bits() | b.bits())),
        BinOp::BitXor => Ok(bits(a.bits() ^ b.bits())),
        BinOp::Div | BinOp::Mod if b.magnitude() == 0 => {
            Err(Stop::Panic(Reason::ByZero { op }, span))
        }
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
            let value = a.checked_op(op, b).filter(|value| kind.contains(*value));
            let reason = || Reason::Overflow {
                op,
                left: a,
                right: b,
                kind,
            };
            let value = value.ok_or_else(|| Stop::Panic(reason(), span))?;
            Ok(Value::Int { value, kind })
        }
        _ => Err(Stop::Unknown),
    }
}

/// `value`, or the end of `kind` that is next to it.
fn clamped(value: ExactInt, kind: IntKind) -> ExactInt {
    let (min, max) = kind.limits();
    value.max(min).min(max)
}

/// The number that the low bits of `a op b` stand for.
fn wrapped(op: BinOp, a: ExactInt, b: ExactInt, kind: IntKind) -> Option<ExactInt> {
    let (a, b) = (a.bits(), b.bits());
    let bits = match op {
        BinOp::Add => a.wrapping_add(b),
        BinOp::Sub => a.wrapping_sub(b),
        BinOp::Mul => a.wrapping_mul(b),
        _ => return None,
    };
    Some(ExactInt::from_bits(bits, kind))
}

impl<'p> Run<'p, '_> {
    /// `x.wrapping_add(y)` and the other methods that say what happens at an overflow.
    /// `method` is the name with the type: `wrapping_add:Int`.
    pub(super) fn arithmetic_method(
        &mut self,
        method: &str,
        values: &[Value],
        ty: &Type,
    ) -> Result<Value, Stop<'p>> {
        let (name, _) = method.split_once(':').ok_or(Stop::Unknown)?;
        let (mode, op) = name.split_once('_').ok_or(Stop::Unknown)?;
        let zero = ExactInt::from(0u128);
        let (a, b, kind) = match values {
            [Value::Int { value, kind }] if op == "neg" => (zero, *value, *kind),
            [Value::Int { value: a, kind }, Value::Int { value: b, .. }] => (*a, *b, *kind),
            _ => return Err(Stop::Unknown),
        };
        let op = match op {
            "add" => BinOp::Add,
            "sub" | "neg" => BinOp::Sub,
            "mul" => BinOp::Mul,
            "div" => BinOp::Div,
            "rem" => BinOp::Mod,
            _ => return Err(Stop::Unknown),
        };
        let number = |value| Value::Int { value, kind };
        match mode {
            "wrapping" => {
                let value = wrapped(op, a, b, kind).ok_or(Stop::Unknown)?;
                Ok(number(value))
            }
            "checked" => {
                let exact = a.checked_op(op, b).filter(|value| kind.contains(*value));
                // `MIN.checked_rem(-1)` is `None` too, because its division overflows.
                let divides = matches!(op, BinOp::Div | BinOp::Mod);
                let quotient = a.checked_op(BinOp::Div, b);
                let is_defined = !divides || quotient.is_some_and(|it| kind.contains(it));
                self.option(ty, exact.filter(|_| is_defined).map(number))
            }
            "saturating" => {
                let (min, max) = kind.limits();
                let value = match a.checked_op(op, b) {
                    Some(value) => clamped(value, kind),
                    // Only a product and a sum of 128 bits are that large.
                    None if op == BinOp::Mul && a.is_negative() != b.is_negative() => min,
                    None if op != BinOp::Mul && a.is_negative() => min,
                    None => max,
                };
                Ok(number(value))
            }
            _ => Err(Stop::Unknown),
        }
    }

    /// `x as T`, `x.to_f64()`, `x.checked_to_u8()` and the other conversions of a number.
    /// `None` when `name` is none of them.
    pub(super) fn conversion(
        &mut self,
        name: &str,
        value: &Value,
        ty: &Type,
    ) -> Option<Result<Value, Stop<'p>>> {
        let (mode, target) = match name.strip_prefix(CAST_BUILTIN_PREFIX) {
            Some(target) => ("exact", target),
            None => name.strip_prefix(CONVERT_BUILTIN_PREFIX)?.split_once(':')?,
        };
        if let Some(width) = Float::width_of(target) {
            let float = match (mode, value) {
                ("exact" | "round", Value::Int { value, .. }) => Float::of_int(*value, width),
                ("exact" | "round", Value::Float(value)) => value.converted(width),
                _ => return Some(Err(Stop::Unknown)),
            };
            return Some(Ok(Value::Float(float)));
        }
        let Some(kind) = IntKind::from_type_name(target) else {
            return Some(Err(Stop::Unknown));
        };
        let number = |value| Value::Int { value, kind };
        Some(match (mode, value) {
            ("exact", Value::Int { value, .. }) => Ok(number(*value)),
            ("wrapping", Value::Int { value, .. }) => {
                Ok(number(ExactInt::from_bits(value.bits(), kind)))
            }
            ("saturating", Value::Int { value, .. }) => Ok(number(clamped(*value, kind))),
            ("checked", Value::Int { value, .. }) => {
                let fits = kind.contains(*value);
                self.option(ty, fits.then(|| number(*value)))
            }
            ("saturating", Value::Float(value)) => {
                let (min, max) = kind.limits();
                Ok(number(match value.whole() {
                    Some(whole) => clamped(whole, kind),
                    None if value.is_nan() => ExactInt::from(0u128),
                    None if value.is_negative() => min,
                    None => max,
                }))
            }
            ("checked", Value::Float(value)) => {
                let whole = value.whole().filter(|whole| kind.contains(*whole));
                self.option(ty, whole.map(number))
            }
            _ => Err(Stop::Unknown),
        })
    }

    /// The function `name` of `std.math`, without "aic_math_" and "_intrinsic". Only those
    /// with one exact result: `sin` and others depend on the computer.
    pub(super) fn math_function(&mut self, name: &str, args: &[Value]) -> Result<Value, Stop<'p>> {
        match (name, args) {
            ("abs", [Value::Int { value, kind }]) => {
                // The smallest `Int` stays as it is.
                let size = ExactInt::from(value.magnitude());
                let value = if kind.contains(size) { size } else { *value };
                Ok(Value::Int { value, kind: *kind })
            }
            ("min" | "max", [Value::Int { value: a, kind }, Value::Int { value: b, .. }]) => {
                let value = if name == "min" { *a.min(b) } else { *a.max(b) };
                Ok(Value::Int { value, kind: *kind })
            }
            (_, [Value::Float(value)]) => {
                let function = match name {
                    "sqrt" => f64::sqrt,
                    "abs_float" => f64::abs,
                    "trunc" => f64::trunc,
                    "floor_float" => f64::floor,
                    "ceil_float" => f64::ceil,
                    "round_float" => f64::round,
                    _ => return Err(Stop::Unknown),
                };
                Ok(Value::Float(value.exact(function)))
            }
            _ => Err(Stop::Unknown),
        }
    }
}
