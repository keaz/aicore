//! Why and where the run of a function stops with a panic.

use std::fmt;

use super::ExactInt;
use crate::ast::BinOp;
use crate::const_eval::IntKind;
use crate::ir;
use crate::span::Span;

/// Why the program stops. The values are those of the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Reason {
    /// The result of `left op right` is not in the type.
    Overflow {
        op: BinOp,
        left: ExactInt,
        right: ExactInt,
        kind: IntKind,
    },
    /// `-value` is not in the type.
    Negation { value: ExactInt, kind: IntKind },
    /// A division or a remainder.
    ByZero { op: BinOp },
    /// `<<`, `>>` or `>>>` by a wrong number of bits.
    Shift {
        op: BinOp,
        amount: ExactInt,
        bits: u8,
    },
    /// The index and the number of elements, when the run knows them.
    Index { found: Option<(ExactInt, usize)> },
    /// An `assert`.
    Assert,
    /// `panic(..)`.
    Called,
}

impl Reason {
    /// The start of the message of the built program.
    pub(crate) fn code(&self) -> String {
        let name = |op: &BinOp| match op {
            BinOp::Add => "add",
            BinOp::Sub => "sub",
            BinOp::Mul => "mul",
            BinOp::Mod => "rem",
            BinOp::Shl => "shl",
            BinOp::Shr => "shr",
            BinOp::Ushr => "ushr",
            _ => "div",
        };
        match self {
            Reason::Overflow { op, .. } => format!("integer_overflow{{op:{}", name(op)),
            Reason::Negation { .. } => "integer_overflow{op:neg".to_string(),
            Reason::ByZero { op } => format!("division_by_zero{{op:{}", name(op)),
            Reason::Shift { op, .. } => format!("shift_out_of_range{{op:{}", name(op)),
            Reason::Index { .. } => "index_out_of_bounds".to_string(),
            Reason::Assert | Reason::Called => String::new(),
        }
    }
}

/// The reason in a message, after "it stops:".
impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Reason::Overflow {
                op,
                left,
                right,
                kind,
            } => {
                let op = match op {
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    _ => "/",
                };
                let range = kind.range_text();
                write!(f, "`{left} {op} {right}` is not in {range}")
            }
            Reason::Negation { value, kind } => {
                write!(f, "`-({value})` is not in {}", kind.range_text())
            }
            Reason::ByZero { op: BinOp::Mod } => f.write_str("it takes a remainder by zero"),
            Reason::ByZero { .. } => f.write_str("it divides by zero"),
            Reason::Shift { amount, bits, .. } => {
                write!(f, "it shifts by {amount} bits, which is not in 0..{bits}")
            }
            Reason::Index { found: None } => f.write_str("the index does not exist"),
            Reason::Index {
                found: Some((index, 0)),
            } => write!(f, "the index is {index} and the `Vec` is empty"),
            Reason::Index {
                found: Some((index, length)),
            } => {
                let plural = if *length == 1 { "" } else { "s" };
                write!(
                    f,
                    "the index is {index} and the `Vec` has {length} element{plural}"
                )
            }
            Reason::Assert => f.write_str("an assertion is false"),
            Reason::Called => f.write_str("it calls `panic`"),
        }
    }
}

/// Where a run is or was: at `span` in the code of `func`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CodePlace<'p> {
    /// `None` outside of a function, in the value of a constant.
    pub(crate) func: Option<&'p ir::Function>,
    pub(crate) span: Span,
}
