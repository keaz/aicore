//! The panics of a build that checks the proofs of the compiler (see
//! `contracts::checked_proofs`). In each other build, a panic is a call of `aic_rt_panic`.

use super::*;
use crate::contracts::INVARIANT_HELPER_PREFIX;

/// Says that the call which comes next is proved. The check is in the called function, and
/// each function takes the mark at its start. Each thread has its own.
const PROVED_CALL: &str = "@aic_proved_call";

/// Why the program checks something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CheckOf {
    Place(Check),
    /// A normal build leaves the check out, because the code generator itself proves it.
    LeftOut,
    /// A clause. The proof of a `requires` clause and of the condition of a new value is at
    /// the call.
    Clause {
        is_of_call: bool,
    },
    /// No place of the list.
    Other,
}

impl CheckOf {
    pub(super) fn place(check: Check, is_left_out: bool) -> Self {
        match is_left_out {
            true => CheckOf::LeftOut,
            false => CheckOf::Place(check),
        }
    }

    /// The check with this message.
    pub(super) fn clause(message: &str) -> Self {
        let kinds = ["requires", "invariant"];
        let of_call = kinds.map(|kind| format!("contract_violation{{kind:{kind},"));
        CheckOf::Clause {
            is_of_call: of_call.iter().any(|start| message.starts_with(start)),
        }
    }
}

/// The function that a proved call names. The body that a method has from its trait names
/// no symbol, or the one of the trait.
#[derive(Debug, Clone)]
struct ProvedCall {
    symbol: Option<ir::SymbolId>,
    name: String,
}

/// The calls that are lowered now, the innermost last, and the function around them.
#[derive(Debug, Default)]
pub(super) struct ProvedCalls {
    open: Vec<Option<ProvedCall>>,
    /// The name of the function that is generated now, and the register with its mark.
    current: Option<(String, String)>,
}

impl<'a> Generator<'a> {
    pub(super) fn checks_proofs(&self) -> bool {
        self.program.checked_proofs.is_some()
    }

    fn is_proved(&self, span: crate::span::Span, check: Check) -> bool {
        let proofs = self.program.checked_proofs.as_ref();
        proofs.is_some_and(|proofs| proofs.has(self.file, span, check))
    }

    /// An `i64` that is not 0 when the check at `span` is proved. `None` in a normal build.
    pub(super) fn proof_of(
        &self,
        span: crate::span::Span,
        of: CheckOf,
        fctx: &FnCtx,
    ) -> Option<String> {
        self.program.checked_proofs.as_ref()?;
        let known = |is_proved: bool| Some(i64::from(is_proved).to_string());
        match of {
            CheckOf::LeftOut => known(true),
            CheckOf::Other => known(false),
            CheckOf::Place(check) => known(self.is_proved(span, check)),
            CheckOf::Clause { .. } if self.is_proved(span, Check::Clause) => known(true),
            CheckOf::Clause { is_of_call: false } => known(false),
            CheckOf::Clause { is_of_call: true } => {
                let current = self.proved_calls.current.as_ref();
                let own = current.filter(|(name, _)| *name == fctx.current_fn_llvm_name);
                Some(own.map_or("0".to_string(), |(_, mark)| mark.clone()))
            }
        }
    }

    /// Starts to lower the call `expr`.
    pub(super) fn enter_proved_call(&mut self, expr: &ir::Expr) {
        if !self.checks_proofs() {
            return;
        }
        let named = match &expr.kind {
            ir::ExprKind::Call { callee, symbol, .. } => {
                let name = match &callee.kind {
                    ir::ExprKind::Var(name) => name.as_str(),
                    ir::ExprKind::FieldAccess { field, .. } => field.as_str(),
                    _ => "",
                };
                Some((name, *symbol))
            }
            _ => None,
        };
        let is_proved = self.is_proved(expr.span, Check::Call);
        let call = named
            .filter(|_| is_proved)
            .map(|(name, symbol)| ProvedCall {
                symbol,
                name: last_name(name).to_string(),
            });
        self.proved_calls.open.push(call);
    }

    pub(super) fn leave_proved_call(&mut self) {
        if self.checks_proofs() {
            self.proved_calls.open.pop();
        }
    }

    /// Goes right before a call of `callee`.
    pub(super) fn mark_proved_call(&mut self, callee: Option<ir::SymbolId>, fctx: &mut FnCtx) {
        let Some(Some(call)) = self.proved_calls.open.last() else {
            return;
        };
        let is_called = match callee {
            // The function that checks a new value has no symbol.
            None => call.name.starts_with(INVARIANT_HELPER_PREFIX),
            Some(callee) => {
                let contracts = &self.program.trait_contracts;
                let of_trait = call.symbol.is_none_or(|symbol| {
                    contracts.contains_key(&symbol) || contracts.values().any(|it| *it == symbol)
                });
                let name = self.fn_names_by_symbol.get(&callee);
                call.symbol == Some(callee)
                    || of_trait && name.is_some_and(|name| last_name(name) == call.name)
            }
        };
        if is_called {
            self.write_mark(fctx);
        }
    }

    /// The same for a call through `dyn`, which is the innermost one.
    pub(super) fn mark_proved_dyn_call(&mut self, fctx: &mut FnCtx) {
        if matches!(self.proved_calls.open.last(), Some(Some(_))) {
            self.write_mark(fctx);
        }
    }

    /// Marks the check of the invariant after a change at `span`, which comes next.
    pub(super) fn mark_proved_change(&mut self, span: crate::span::Span, fctx: &mut FnCtx) {
        if self.is_proved(span, Check::Change) {
            self.write_mark(fctx);
        }
        // The call of the check is not the one that is lowered now.
        if self.checks_proofs() {
            self.proved_calls.open.push(None);
        }
    }

    fn write_mark(&mut self, fctx: &mut FnCtx) {
        self.declare_proved_call();
        fctx.lines
            .push(format!("  store i64 1, i64* {PROVED_CALL}"));
    }

    /// Goes to the start of each function.
    pub(super) fn take_proved_call(&mut self, fctx: &mut FnCtx) {
        if !self.checks_proofs() {
            return;
        }
        self.declare_proved_call();
        let mark = self.new_temp();
        fctx.lines.extend([
            format!("  {mark} = load i64, i64* {PROVED_CALL}"),
            format!("  store i64 0, i64* {PROVED_CALL}"),
        ]);
        self.proved_calls.current = Some((fctx.current_fn_llvm_name.clone(), mark));
    }

    fn declare_proved_call(&mut self) {
        let global = format!("{PROVED_CALL} = internal thread_local global i64 0");
        if !self.globals.contains(&global) {
            self.globals.push(global);
        }
    }
}

/// `take` of `Counter::take`.
fn last_name(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}
