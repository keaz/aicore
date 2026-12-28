//! The calling convention of generated code (ADR 0002, rules 7 to 11).
//!
//! [`call_plan`] tells which parameters each function owns. The caller hands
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
//! - In a guaranteed tail call, only a parameter that belongs to the caller
//!   certainly outlives the frame.
//!
//! Only functions that the program can call are analyzed, and those that get code
//! without a call.
//!
//! A call through a function value does not know the function, so the type
//! decides: when the result has no storage, such as `Bool`, the call lends the
//! arguments, and else it hands them over. A value whose end a program can see
//! goes over in any case. A call of a `dyn` method hands over what any
//! implementation takes. The code generator adds a wrapper where the function
//! itself does something else.
//!
//! The code generator is right with any modes, as long as the caller and the
//! function agree. A mode that is wrong costs a reference count, not a crash.

use super::data::DataAnalysis;
use super::*;

/// What the generated code of each function does with its parameters. A
/// function without an entry owns all of them.
pub type CallModes = BTreeMap<ir::SymbolId, Vec<ParamMode>>;

/// Finds the modes of the functions in `program`, which must have passed
/// [`check`], and the places where they borrow. The functions in `exported` can
/// be called from C, so they own their parameters. Those in `with_code` get code also
/// when nothing calls them. The third part of the result has the functions that the program
/// can call, as far as names tell.
pub fn call_plan(
    program: &ir::Program,
    checked: &TypecheckOutput,
    exported: &BTreeSet<ir::SymbolId>,
    with_code: &BTreeSet<ir::SymbolId>,
) -> (CallModes, Borrows, BTreeSet<ir::SymbolId>) {
    let analysis = Analysis::new(program, checked, "", None, None);
    let roots = Roots {
        exported,
        with_code,
    };
    DataAnalysis::new(&analysis, program, Some(roots)).call_plan()
}

/// The functions that generated code has without a call in the program.
#[derive(Debug, Clone, Copy)]
pub(super) struct Roots<'a> {
    pub(super) exported: &'a BTreeSet<ir::SymbolId>,
    pub(super) with_code: &'a BTreeSet<ir::SymbolId>,
}

/// The functions that the program can call, as far as names tell. A function
/// that is missing here owns its parameters, which is right for every caller.
pub(super) fn reached_functions(
    analysis: &Analysis,
    order: &CallOrder,
    roots: Roots,
) -> BTreeSet<ir::SymbolId> {
    let mut pending: Vec<_> = roots.exported.union(roots.with_code).copied().collect();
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
                // A resolved function value names one concrete declaration.
                // Leave unresolved names, implicit calls and trait dispatch on
                // the conservative path, including partial checker output.
                let resolved = analysis.checked.value_symbols.get(&expr.node);
                if let Some(&id) = resolved.filter(|id| {
                    analysis
                        .functions
                        .get(id)
                        .is_some_and(|info| info.func.name == *name)
                        && !analysis.trait_methods.contains_key(id)
                }) {
                    pending.push(id);
                } else {
                    pending.extend(analysis.function_named(name));
                }
            }
        });
    }
    reached
}
