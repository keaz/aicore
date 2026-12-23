//! The calling convention of generated code (ADR 0002, rules 7 to 11).
//!
//! [`call_modes`] tells which parameters each function owns. The caller hands
//! those over, and the function releases them. All other parameters stay with
//! the caller, which keeps them alive during the call.
//!
//! The modes come from [`super::analyze_data`]'s analysis, with these
//! differences, all of them towards "take":
//!
//! - The modes of handles count for every type, also for a type parameter that
//!   only some instances bind to a unique type.
//! - `async` functions and `drop` methods own all parameters: the frame of the
//!   future, and the release code, hand them over.
//! - A binding of the generated code owns its value even where the analysis lets
//!   it borrow. So more values go away with a frame in a guaranteed tail call.
//! - A `for` loop over a `Vec` takes the `Vec`: it moves the elements out when
//!   nobody else owns them.
//!
//! The code generator is right with any modes, as long as the caller and the
//! function agree. A mode that is wrong costs a reference count, not a crash.

use super::data::DataAnalysis;
use super::*;

/// What the generated code of each function does with its parameters. A
/// function without an entry owns all of them.
pub type CallModes = BTreeMap<ir::SymbolId, Vec<ParamMode>>;

/// Finds the modes of the functions in `program`, which must have passed
/// [`check`]. The functions in `exported` can be called from C, so they own
/// their parameters.
pub fn call_modes(
    program: &ir::Program,
    checked: &TypecheckOutput,
    exported: &BTreeSet<ir::SymbolId>,
) -> CallModes {
    let analysis = Analysis::new(program, checked, "", None, None);
    let mut owning = exported.clone();
    owning.extend(functions_without_wrapper(&analysis));
    DataAnalysis::new(&analysis, program, checked, Some(owning)).call_modes()
}

/// The functions that something calls without knowing them: function values and
/// the methods of traits. Such a call hands all arguments over.
fn functions_without_wrapper(analysis: &Analysis) -> BTreeSet<ir::SymbolId> {
    let mut found: BTreeSet<_> = analysis.trait_methods.values().flatten().copied().collect();
    let plain: BTreeSet<_> = analysis
        .checked
        .plain_expr_types
        .iter()
        .map(|(node, _)| *node)
        .collect();
    for info in analysis.functions.values() {
        let mut callees = BTreeSet::new();
        visit_block(&info.func.body, &mut |expr| match &expr.kind {
            ir::ExprKind::Call { callee, .. } => {
                callees.insert(callee.node);
            }
            ir::ExprKind::Var(name) if !callees.contains(&expr.node) => {
                let ty = analysis.checked.expr_types.get(&expr.node);
                let is_function = ty.map_or(!plain.contains(&expr.node), |ty| ty.starts_with("Fn"));
                if is_function {
                    found.extend(analysis.function_named(name));
                }
            }
            _ => {}
        });
    }
    found
}
