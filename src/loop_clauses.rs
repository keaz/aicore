//! `while cond invariant i decreases d { .. }` and `decreases d` of a function.
//!
//! The parser puts the clauses where they run:
//!
//! ```text
//! while { assert(i); cond } { let _$decreases_0 = d; .. }
//! fn f(..) -> T { let _$decreases_1 = d; .. }
//! ```
//!
//! No other condition of a loop starts with an `assert` statement, and no program can
//! write the name of the measure `d`. So everything that knows loops and locals sees the
//! clauses too, and this module finds them again.

use crate::ast;
use crate::ir;

/// The word of the clause. It is an ordinary name everywhere else.
pub(crate) const DECREASES: &str = "decreases";

const MEASURE_PREFIX: &str = "_$decreases_";

/// The name for the value of the measure with the number `id`.
pub(crate) fn measure_name(id: usize) -> String {
    format!("{MEASURE_PREFIX}{id}")
}

/// Whether a local with this name is the measure of a loop or of a function.
pub(crate) fn is_measure(name: &str) -> bool {
    name.starts_with(MEASURE_PREFIX)
}

/// The measure of a loop or of a function.
#[derive(Debug)]
pub(crate) struct Measure<'e, E> {
    pub(crate) name: &'e str,
    pub(crate) value: &'e E,
}

impl<E> Clone for Measure<'_, E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<E> Copy for Measure<'_, E> {}

macro_rules! find_clauses {
    ($tree:ident, $condition:ident, $measure:ident) => {
        /// The invariants of a loop, and its condition without them.
        pub(crate) fn $condition(cond: &$tree::Expr) -> (Vec<&$tree::Expr>, &$tree::Expr) {
            if let $tree::ExprKind::Block { block } = &cond.kind {
                let clauses = block.stmts.iter().map(|stmt| match stmt {
                    $tree::Stmt::Assert { expr, .. } => Some(expr),
                    _ => None,
                });
                let clauses = clauses.collect::<Option<Vec<_>>>().unwrap_or_default();
                if let (false, Some(tail)) = (clauses.is_empty(), &block.tail) {
                    return (clauses, tail);
                }
            }
            (Vec::new(), cond)
        }

        /// The measure at the start of the body of a loop or of a function.
        pub(crate) fn $measure(body: &$tree::Block) -> Option<Measure<'_, $tree::Expr>> {
            match body.stmts.first()? {
                $tree::Stmt::Let { name, expr, .. } if is_measure(name) => {
                    Some(Measure { name, value: expr })
                }
                _ => None,
            }
        }
    };
}

find_clauses!(ast, written_condition, written_measure);
find_clauses!(ir, condition, measure);

/// The clauses of `while` in the source form, each with a space before it. `write`
/// gives the text of an expression.
pub(crate) fn text<E>(
    invariants: &[&E],
    measure: Option<Measure<'_, E>>,
    write: impl Fn(&E) -> String,
) -> String {
    let invariants = invariants.iter();
    let mut out = invariants
        .map(|it| format!(" invariant {}", write(it)))
        .collect::<String>();
    if let Some(measure) = measure {
        out.push_str(&format!(" {DECREASES} {}", write(measure.value)));
    }
    out
}
