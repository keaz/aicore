//! The measures of `decreases` clauses that go from a call to the function it calls
//! (see `contracts::measures`).

use super::*;

/// Where the measure is between the call and the start of the called function. Each
/// thread has its own, and -1 means that the caller handed nothing over.
const HANDED_MEASURE: &str = "@aic_handed_measure";

/// What a call hands over.
pub(super) struct HandedMeasure {
    /// The local with the measure of the present function.
    name: String,
    callee: ir::SymbolId,
    span: crate::span::Span,
}

impl<'a> Generator<'a> {
    /// Notes what the call `expr`, which is lowered now, hands over.
    pub(super) fn enter_measured_call(&mut self, expr: &ir::Expr) {
        let symbol = match &expr.kind {
            ir::ExprKind::Call { symbol, .. } => *symbol,
            _ => None,
        };
        let measure = self.program.measured_calls.get(&expr.node).cloned();
        let measure = measure.zip(symbol);
        let handed = measure.map(|(name, callee)| HandedMeasure {
            name,
            callee,
            span: expr.span,
        });
        self.call_measures.push(handed);
    }

    /// Hands the measure of the present function over, when the call that is lowered now
    /// needs it and calls `callee`. Nothing runs between this and the call.
    pub(super) fn hand_measure_over(&mut self, callee: Option<ir::SymbolId>, fctx: &mut FnCtx) {
        self.mark_proved_call(callee, fctx);
        let handed = self.call_measures.last().and_then(Option::as_ref);
        let Some(handed) = handed.filter(|it| callee == Some(it.callee)) else {
            return;
        };
        let Some(own) = find_local(&fctx.vars, &handed.name) else {
            // Without the check, a wrong measure would stay hidden.
            let message = "the measure of the calling function is unknown during codegen";
            let diagnostic = Diagnostic::error("E5001", message, self.file, handed.span);
            self.diagnostics.push(diagnostic);
            return;
        };
        self.declare_handed_measure();
        let [value, is_negative, handed] = [(); 3].map(|()| self.new_temp());
        // No measure is smaller than the smallest number, so the function panics.
        fctx.lines.extend([
            format!("  {value} = load i64, i64* {}", own.ptr),
            format!("  {is_negative} = icmp slt i64 {value}, 0"),
            format!(
                "  {handed} = select i1 {is_negative}, i64 {}, i64 {value}",
                i64::MIN
            ),
            format!("  store i64 {handed}, i64* {HANDED_MEASURE}"),
        ]);
    }

    /// `$outer_measure()`: takes the measure that the caller handed over, or -1.
    pub(super) fn gen_outer_measure_call(&mut self, fctx: &mut FnCtx) -> Option<Value> {
        self.declare_handed_measure();
        let value = self.new_temp();
        fctx.lines.extend([
            format!("  {value} = load i64, i64* {HANDED_MEASURE}"),
            format!("  store i64 -1, i64* {HANDED_MEASURE}"),
        ]);
        Some(Value {
            ty: LType::Int,
            repr: Some(value),
        })
    }

    fn declare_handed_measure(&mut self) {
        let global = format!("{HANDED_MEASURE} = internal thread_local global i64 -1");
        if !self.globals.contains(&global) {
            self.globals.push(global);
        }
    }
}
