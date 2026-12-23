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
//! Only functions that the program can call are analyzed.
//!
//! A call through a function value hands all arguments over, and a call of a
//! `dyn` method those that any implementation takes. The code generator adds a
//! wrapper where the function itself only borrows some of them.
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
    DataAnalysis::new(&analysis, program, checked, Some(exported)).call_modes()
}

/// The functions that the program can call, as far as names tell. A function
/// that is missing here owns its parameters, which is right for every caller.
pub(super) fn reached_functions(
    analysis: &Analysis,
    order: &CallOrder,
    exported: &BTreeSet<ir::SymbolId>,
) -> BTreeSet<ir::SymbolId> {
    let mut pending: Vec<_> = exported.iter().copied().collect();
    pending.extend(analysis.function_named("main"));
    pending.extend(analysis.trait_methods.values().flatten());
    pending.extend(
        analysis
            .functions
            .iter()
            .filter_map(|(symbol, info)| info.drops.then_some(*symbol)),
    );
    let mut reached = BTreeSet::new();
    while let Some(symbol) = pending.pop() {
        let Some(info) = analysis.functions.get(&symbol) else {
            continue;
        };
        if !reached.insert(symbol) {
            continue;
        }
        pending.extend(order.callees.get(&symbol).into_iter().flatten());
        visit_block(&info.func.body, &mut |expr| {
            // A function that is used as a value has no call.
            if let ir::ExprKind::Var(name) = &expr.kind {
                pending.extend(analysis.function_named(name));
            }
        });
    }
    reached
}
