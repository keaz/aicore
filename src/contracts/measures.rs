//! `invariant` and `decreases` clauses: what is wrong with them, and the checks at run
//! time for those that [`rounds`](super::rounds) cannot prove.
//!
//! The measure of a function counts for each call that leads back into it: a call by
//! name, in its body or in a closure there. The caller hands its measure to the function
//! that it calls (`$outer_measure`), and that function compares its own with it. A call
//! from outside hands nothing over, so there is nothing to compare.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::failed_elements::name_failed_elements;
use super::rounds::{examine, Answer, Answers, Question, Scope};
use super::{contract_message, discharge_note, intern_type, residual_note, text, with_place};
use super::{IdAlloc, SourceFiles};
use crate::ast::{BinOp, UnaryOp, OUTER_MEASURE_BUILTIN};
use crate::diagnostics::{ClauseKind, Diagnostic};
use crate::ir;
use crate::loop_clauses::{condition, measure};
use crate::span::Span;
use crate::totality::{for_each_child, Child};

/// A `while` loop with clauses.
struct Loop<'p> {
    invariants: Vec<&'p ir::Expr>,
    measure: Option<&'p ir::Expr>,
}

/// A call by name.
#[derive(Clone, Copy)]
struct NamedCall {
    node: ir::NodeId,
    span: Span,
    callee: ir::SymbolId,
}

/// The loops with clauses and the calls in a function, also in its closures.
#[derive(Default)]
struct Body<'p> {
    loops: Vec<Loop<'p>>,
    calls: Vec<NamedCall>,
}

impl<'p> Body<'p> {
    fn of(func: &'p ir::Function) -> Self {
        let mut body = Self::default();
        body.block(&func.body);
        body
    }

    fn block(&mut self, block: &'p ir::Block) {
        for stmt in &block.stmts {
            match stmt {
                ir::Stmt::Let { expr, .. }
                | ir::Stmt::Assign { expr, .. }
                | ir::Stmt::Expr { expr, .. }
                | ir::Stmt::Assert { expr, .. } => self.expr(expr),
                ir::Stmt::Return { expr, .. } => expr.iter().for_each(|expr| self.expr(expr)),
            }
        }
        block.tail.iter().for_each(|tail| self.expr(tail));
    }

    fn expr(&mut self, expr: &'p ir::Expr) {
        match &expr.kind {
            ir::ExprKind::While { cond, body, .. } => {
                let (invariants, _) = condition(cond);
                let measure = measure(body).map(|it| it.value);
                if !invariants.is_empty() || measure.is_some() {
                    self.loops.push(Loop {
                        invariants,
                        measure,
                    });
                }
            }
            ir::ExprKind::Call {
                symbol: Some(callee),
                ..
            } => self.calls.push(NamedCall {
                node: expr.node,
                span: expr.span,
                callee: *callee,
            }),
            _ => {}
        }
        for_each_child(expr, &mut |child| match child {
            Child::Expr(expr) => self.expr(expr),
            Child::Block(block) => self.block(block),
        });
    }
}

/// A function with clauses.
struct Clauses<'p> {
    func: &'p ir::Function,
    body: Body<'p>,
    /// The functions that lead back to it, with itself. Empty without a measure.
    cycle: BTreeSet<ir::SymbolId>,
}

/// The same with what is known about the clauses.
struct Examined<'p> {
    clauses: Clauses<'p>,
    answers: Answers,
}

impl Clauses<'_> {
    /// The calls that need a smaller measure.
    fn calls_back(&self) -> impl Iterator<Item = &NamedCall> {
        let calls = self.body.calls.iter();
        calls.filter(|call| self.cycle.contains(&call.callee))
    }
}

impl Examined<'_> {
    fn is_proved(&self, questions: [Question; 2]) -> bool {
        let mut questions = questions.into_iter();
        questions.all(|question| self.answers.to(question) == Answer::Yes)
    }

    fn is_open(&self, call: &NamedCall) -> bool {
        self.answers.to(Question::Call(call.node)) != Answer::Yes
    }
}

/// The functions of the program that have clauses.
fn functions_with_clauses(program: &ir::Program) -> Vec<Clauses<'_>> {
    let functions = super::calls::functions(program).filter(|it| !it.is_extern && !it.is_intrinsic);
    let functions = functions.map(|func| (func, Body::of(func)));
    let functions = functions.collect::<Vec<_>>();
    let has_measure = |func: &ir::Function| measure(&func.body).is_some();
    let mut callees = BTreeMap::<_, Vec<_>>::new();
    let mut callers = BTreeMap::<_, Vec<_>>::new();
    if functions.iter().any(|(func, _)| has_measure(func)) {
        for (func, body) in &functions {
            for call in &body.calls {
                callees.entry(func.symbol).or_default().push(call.callee);
                callers.entry(call.callee).or_default().push(func.symbol);
            }
        }
    }
    let with_clauses = functions
        .into_iter()
        .filter(|(func, body)| has_measure(func) || !body.loops.is_empty());
    let with_clauses = with_clauses.map(|(func, body)| {
        let cycle = match has_measure(func) {
            true => {
                let below = reached(&callees, func.symbol);
                let above = reached(&callers, func.symbol);
                below.intersection(&above).copied().collect()
            }
            false => BTreeSet::new(),
        };
        Clauses { func, body, cycle }
    });
    with_clauses.collect()
}

/// The functions with a measure, each with those that lead back to it.
pub(super) fn cycles(program: &ir::Program) -> BTreeMap<ir::SymbolId, BTreeSet<ir::SymbolId>> {
    let clauses = functions_with_clauses(program).into_iter();
    let clauses = clauses.filter(|it| !it.cycle.is_empty());
    clauses.map(|it| (it.func.symbol, it.cycle)).collect()
}

fn examined<'p>(scope: &Scope<'p>, clauses: Vec<Clauses<'p>>) -> Vec<Examined<'p>> {
    let examined = clauses.into_iter().map(|clauses| {
        let answers = examine(scope, clauses.func, &clauses.cycle, &BTreeMap::new());
        Examined { clauses, answers }
    });
    examined.collect()
}

/// The functions on the ways from `start`, which is one of them when a way leads back.
fn reached(
    ways: &BTreeMap<ir::SymbolId, Vec<ir::SymbolId>>,
    start: ir::SymbolId,
) -> BTreeSet<ir::SymbolId> {
    let mut found = BTreeSet::new();
    let mut queue = VecDeque::from([start]);
    while let Some(symbol) = queue.pop_front() {
        for next in ways.get(&symbol).into_iter().flatten() {
            if found.insert(*next) {
                queue.push_back(*next);
            }
        }
    }
    found
}

/// Reports the clauses of a program that the type checker accepted.
pub(super) fn verify(files: SourceFiles) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let clauses = functions_with_clauses(files.program);
    if clauses.is_empty() {
        return diagnostics;
    }
    let scope = Scope::of_program(files.program);
    let mut without_measure = BTreeSet::new();
    for known in examined(&scope, clauses) {
        let clauses = &known.clauses;
        let mut report = Report {
            known: &known,
            file: files.of_symbol(clauses.func.symbol),
            diagnostics: &mut diagnostics,
        };
        for each in &clauses.body.loops {
            each.invariants.iter().for_each(|it| report.invariant(it));
            each.measure.iter().for_each(|it| report.loop_measure(it));
        }
        report.function_measure(&scope);
        for symbol in &clauses.cycle {
            let Some(func) = scope.function(*symbol) else {
                continue;
            };
            if measure(&func.body).is_none() && without_measure.insert(*symbol) {
                let message = format!(
                    "'{}' needs a `decreases` clause: a call of it leads to '{}', which has one, \
                     and back",
                    func.name, clauses.func.name
                );
                let diagnostic =
                    Diagnostic::error("E4011", message, files.of_symbol(*symbol), func.span);
                diagnostics.push(diagnostic.with_help(
                    "add a number to its head that gets smaller with each call in the cycle",
                ));
            }
        }
    }
    diagnostics
}

struct Report<'r, 'p> {
    known: &'r Examined<'p>,
    file: &'r str,
    diagnostics: &'r mut Vec<Diagnostic>,
}

impl Report<'_, '_> {
    fn error(&mut self, code: &str, message: String, span: Span, help: &str) {
        let diagnostic = Diagnostic::error(code, message, self.file, span);
        self.diagnostics.push(diagnostic.with_help(help));
    }

    /// Says that a clause is proved, or that it stays a check at run time.
    fn note(&mut self, about: ClauseKind, is_proved: bool, what: String, span: Span) {
        self.diagnostics.push(match is_proved {
            true => {
                let message = format!("{what} discharged at compile time");
                discharge_note(about, self.file, span, message)
            }
            false => {
                let message = format!("{what} kept as residual runtime obligation");
                residual_note(about, self.file, span, message)
            }
        });
    }

    fn invariant(&mut self, invariant: &ir::Expr) {
        let known = self.known;
        let func = known.clauses.func;
        let name = &func.name;
        let (node, span) = (invariant.node, invariant.span);
        let text = text::expr(invariant);
        let questions = [Question::Start(node), Question::Again(node)];
        let help = "write a condition that is true each time before the loop looks at its own";
        if known.answers.to(questions[0]) == Answer::No {
            let message = format!("the invariant `{text}` is false when the loop starts");
            self.error("E4012", message, span, help);
        } else if known.answers.to(questions[1]) == Answer::No {
            let message = format!("the invariant `{text}` is false after each pass of the loop");
            self.error("E4012", message, span, help);
        } else if func.is_total && !known.is_proved(questions) {
            let message = format!(
                "total function '{name}' may panic: the invariant `{text}` is checked at run time \
                 and panics when it is false"
            );
            let help = "the compiler could not prove it; add an invariant about what it uses, \
                        state it with sums of whole numbers, or remove `total`";
            self.error("E2015", message, span, help);
        } else {
            let what = format!("loop invariant in '{name}'");
            self.note(
                ClauseKind::LoopInvariant,
                known.is_proved(questions),
                what,
                span,
            );
        }
    }

    fn loop_measure(&mut self, measure: &ir::Expr) {
        let known = self.known;
        let func = known.clauses.func;
        let name = &func.name;
        let (node, span) = (measure.node, measure.span);
        let text = text::expr(measure);
        let questions = [Question::Bounded(node), Question::Smaller(node)];
        if known.answers.to(questions[0]) == Answer::No {
            let message = format!("the measure `{text}` is negative in each pass of the loop");
            let help = "take a number that is 0 or more while the condition of the loop is true";
            self.error("E4013", message, span, help);
        } else if known.answers.to(questions[1]) == Answer::No {
            let message = format!("the measure `{text}` does not get smaller in this loop");
            let help = "the second pass always panics; change a number of the measure in each \
                        pass, or take another measure";
            self.error("E4013", message, span, help);
        } else if func.is_total && !known.is_proved(questions) {
            let message = format!(
                "total function '{name}' may not terminate: the compiler could not prove that \
                 `{text}` is 0 or more and gets smaller in each pass"
            );
            self.error("E2014", message, span, UNPROVED_MEASURE);
        } else {
            let what = format!("measure of a loop in '{name}'");
            self.note(ClauseKind::Measure, known.is_proved(questions), what, span);
        }
    }

    fn function_measure(&mut self, scope: &Scope) {
        let known = self.known;
        let clauses = &known.clauses;
        let func = clauses.func;
        let Some(own) = measure(&func.body) else {
            return;
        };
        let name = &func.name;
        if clauses.cycle.is_empty() {
            let message = format!(
                "the `decreases` clause of '{name}' has no use: no call by name in it leads back \
                 to '{name}'"
            );
            let diagnostic = Diagnostic::warning("E4011", message, self.file, own.value.span);
            self.diagnostics.push(diagnostic.with_help(
                "remove the clause; a call of a function value or through `dyn` is not compared",
            ));
            return;
        }
        let mut is_proved = true;
        for call in clauses.calls_back() {
            let callee = scope.function(call.callee);
            let Some((callee, theirs)) =
                callee.and_then(|callee| Some((callee, measure(&callee.body)?)))
            else {
                return;
            };
            let (theirs, ours) = (text::expr(theirs.value), text::expr(own.value));
            match known.answers.to(Question::Call(call.node)) {
                Answer::Yes => {}
                Answer::No => {
                    let message = format!(
                        "the measure `{theirs}` of this call of '{}' is not smaller than `{ours}` \
                         of '{name}', or `{ours}` is negative",
                        callee.name
                    );
                    let help = "this call always panics; call it with arguments that make the \
                                measure smaller, and only where the measure is 0 or more";
                    let diagnostic = Diagnostic::error("E4013", message, self.file, call.span);
                    let label = "the measure of the function";
                    let diagnostic = diagnostic.with_help(help);
                    let diagnostic = with_place(diagnostic, self.file, own.value.span, label);
                    self.diagnostics.push(diagnostic);
                    is_proved = false;
                }
                Answer::Unknown if func.is_total => {
                    let message = format!(
                        "total function '{name}' may not terminate: the compiler could not prove \
                         that the measure `{theirs}` of this call of '{}' is smaller than \
                         `{ours}`, which must be 0 or more",
                        callee.name
                    );
                    self.error("E2014", message, call.span, UNPROVED_MEASURE);
                    is_proved = false;
                }
                Answer::Unknown => {
                    let what = format!("smaller measure of this call in '{name}'");
                    self.note(ClauseKind::Measure, false, what, call.span);
                    is_proved = false;
                }
            }
        }
        if is_proved {
            self.note(
                ClauseKind::Measure,
                true,
                format!("measure of '{name}'"),
                own.value.span,
            );
        }
    }
}

const UNPROVED_MEASURE: &str = "the proof knows the conditions around the place, `requires` \
    clauses and loop invariants, and sums of whole numbers with `/` and `%`; compare the measure \
    with 0 there, or remove `total`";

/// The names of the values that the checks at run time need.
const LAST_PREFIX: &str = "_$last_measure_";
const OUTER_PREFIX: &str = "_$outer_measure_";

/// What stays to do at run time.
#[derive(Debug, Default)]
pub(crate) struct Checks {
    /// The nodes of the clauses that are proved.
    proved: BTreeSet<ir::NodeId>,
    /// The calls that hand the measure of their function over, with its name.
    calls: BTreeMap<ir::NodeId, String>,
    /// The functions that compare their measure with the one that they get.
    compared: BTreeSet<ir::SymbolId>,
    has_clauses: BTreeSet<ir::SymbolId>,
}

impl Checks {
    pub(super) fn is_empty(&self) -> bool {
        self.has_clauses.is_empty()
    }

    pub(super) fn of_program(program: &ir::Program) -> Self {
        let mut checks = Self::default();
        let clauses = functions_with_clauses(program);
        if clauses.is_empty() {
            return checks;
        }
        let scope = Scope::of_program(program);
        for known in examined(&scope, clauses) {
            let Clauses { func, body, .. } = &known.clauses;
            checks.has_clauses.insert(func.symbol);
            for each in &body.loops {
                let invariants = each.invariants.iter().map(|it| {
                    let questions = [Question::Start(it.node), Question::Again(it.node)];
                    (it.node, questions)
                });
                let measure = each.measure.iter().map(|it| {
                    let questions = [Question::Bounded(it.node), Question::Smaller(it.node)];
                    (it.node, questions)
                });
                let proved = invariants
                    .chain(measure)
                    .filter(|(_, questions)| known.is_proved(*questions));
                checks.proved.extend(proved.map(|(node, _)| node));
            }
            let Some(own) = measure(&func.body) else {
                continue;
            };
            let open = known.clauses.calls_back().filter(|it| known.is_open(it));
            for call in open {
                checks.calls.insert(call.node, own.name.to_string());
                checks.compared.insert(call.callee);
            }
        }
        checks
    }

    /// All checks, also of the clauses that are proved.
    pub(super) fn all_of_program(program: &ir::Program) -> Self {
        let mut checks = Self::default();
        for clauses in functions_with_clauses(program) {
            checks.has_clauses.insert(clauses.func.symbol);
            let Some(own) = measure(&clauses.func.body) else {
                continue;
            };
            for call in clauses.calls_back() {
                checks.calls.insert(call.node, own.name.to_string());
                checks.compared.insert(call.callee);
            }
        }
        checks
    }

    /// Whether the `invariant` or the measure of a loop with this node is proved.
    pub(super) fn is_proved(&self, clause: ir::NodeId) -> bool {
        self.proved.contains(&clause)
    }

    /// The name of the measure of the function around the call `node`, when the measure
    /// of the call must be smaller and that is not proved.
    pub(super) fn open_call(&self, node: ir::NodeId) -> Option<&str> {
        self.calls.get(&node).map(String::as_str)
    }

    /// Writes the checks of `func` into its body, without the one that
    /// [`add_outer`](Self::add_outer) needs. Returns whether this could have changed
    /// the body, so a proof of the original body cannot be reused by accident.
    pub(super) fn lower(
        &self,
        func: &mut ir::Function,
        int: ir::TypeId,
        alloc: &mut IdAlloc,
    ) -> bool {
        if !self.has_clauses.contains(&func.symbol) {
            return false;
        }
        let name = func.name.clone();
        let own = measure(&func.body).map(|own| (own.name.to_string(), own.value.span));
        let mut done = BTreeSet::new();
        ir::visit_block_mut(&mut func.body, &mut |expr| {
            if matches!(expr.kind, ir::ExprKind::While { .. }) && done.insert(expr.node) {
                self.lower_loop(expr, &name, int, alloc);
            }
        });
        let Some((own, span)) = own else {
            return true;
        };
        ir::visit_block_mut(&mut func.body, &mut |expr| {
            let ir::ExprKind::Closure { body, .. } = &mut expr.kind else {
                return;
            };
            // A closure has only the names that it uses.
            if self.has_open_call(body) {
                let value = variable(&own, span, alloc);
                let stmt = binding(&own, value, false, int, alloc);
                body.stmts.insert(0, stmt);
            }
        });
        let is_compared = self.compared.contains(&func.symbol);
        if is_compared {
            // `outer == -1 || own < outer`: a negative measure of the caller is the
            // smallest `Int` here.
            let outer = format!("{OUTER_PREFIX}{}", func.symbol.0);
            let is_none = compare(BinOp::Eq, &outer, minus_one(span, alloc), alloc);
            let smaller = variable(&outer, span, alloc);
            let smaller = compare(BinOp::Lt, &own, smaller, alloc);
            let check = ir::Stmt::Assert {
                expr: binary(BinOp::Or, is_none, smaller, alloc),
                message: contract_message("decreases", &name),
                span: func.span,
            };
            func.body.stmts.insert(1, check);
        } else if !self.has_open_call(&func.body) {
            func.body.stmts.remove(0);
        }
        true
    }

    /// Lets `func` take the measure of its caller, before anything else runs.
    pub(super) fn add_outer(&self, func: &mut ir::Function, int: ir::TypeId, alloc: &mut IdAlloc) {
        if !self.compared.contains(&func.symbol) || !self.has_clauses.contains(&func.symbol) {
            return;
        }
        let span = func.span;
        let callee = variable(OUTER_MEASURE_BUILTIN, span, alloc);
        let taken = expr(
            ir::ExprKind::Call {
                callee: Box::new(callee),
                args: Vec::new(),
                arg_names: Vec::new(),
                symbol: None,
                type_args: Vec::new(),
                is_path: false,
            },
            span,
            alloc,
        );
        let outer = format!("{OUTER_PREFIX}{}", func.symbol.0);
        let stmt = binding(&outer, taken, false, int, alloc);
        func.body.stmts.insert(0, stmt);
    }

    pub(super) fn into_calls(self) -> BTreeMap<ir::NodeId, String> {
        self.calls
    }

    fn has_open_call(&self, block: &ir::Block) -> bool {
        let mut body = Body::default();
        body.block(block);
        body.calls
            .iter()
            .any(|it| self.calls.contains_key(&it.node))
    }

    fn lower_loop(&self, whole: &mut ir::Expr, name: &str, int: ir::TypeId, alloc: &mut IdAlloc) {
        let ir::ExprKind::While { cond, body, .. } = &mut whole.kind else {
            return;
        };
        if !condition(cond).0.is_empty() {
            if let ir::ExprKind::Block { block } = &mut cond.kind {
                block.stmts.retain_mut(|stmt| match stmt {
                    ir::Stmt::Assert { expr, message, .. } => {
                        *message = contract_message("loop_invariant", name);
                        name_failed_elements(expr, message, alloc);
                        !self.proved.contains(&expr.node)
                    }
                    _ => true,
                });
                let tail = block.tail.take_if(|_| block.stmts.is_empty());
                if let Some(tail) = tail {
                    *cond = tail;
                }
            }
        }
        let Some(own) = measure(body) else {
            return;
        };
        let span = own.value.span;
        if self.proved.contains(&own.value.node) {
            body.stmts.remove(0);
            return;
        }
        // `d >= 0 && (last < 0 || d < last)`, with -1 before the first pass.
        let own = own.name.to_string();
        let last = format!("{LAST_PREFIX}{}", alloc.next_symbol());
        let zero = |alloc: &mut IdAlloc| expr(ir::ExprKind::Int(0, None), span, alloc);
        let is_bounded = zero(alloc);
        let is_bounded = compare(BinOp::Ge, &own, is_bounded, alloc);
        let is_first = zero(alloc);
        let is_first = compare(BinOp::Lt, &last, is_first, alloc);
        let is_smaller = variable(&last, span, alloc);
        let is_smaller = compare(BinOp::Lt, &own, is_smaller, alloc);
        let is_smaller = binary(BinOp::Or, is_first, is_smaller, alloc);
        let check = ir::Stmt::Assert {
            expr: binary(BinOp::And, is_bounded, is_smaller, alloc),
            message: contract_message("decreases", name),
            span,
        };
        let keep = ir::Stmt::Assign {
            target: last.clone(),
            path: Vec::new(),
            op: None,
            expr: variable(&own, span, alloc),
            span,
        };
        body.stmts.splice(1..1, [check, keep]);
        let none = minus_one(span, alloc);
        let start = binding(&last, none, true, int, alloc);
        let kind = std::mem::replace(&mut whole.kind, ir::ExprKind::Unit);
        let repeated = ir::Expr {
            node: whole.node,
            kind,
            span: whole.span,
        };
        whole.node = ir::NodeId(alloc.next_node());
        whole.kind = ir::ExprKind::Block {
            block: ir::Block {
                node: ir::NodeId(alloc.next_node()),
                stmts: vec![start],
                tail: Some(Box::new(repeated)),
                span: whole.span,
            },
        };
    }
}

/// The type of the measures.
pub(super) fn measure_type(program: &mut ir::Program, alloc: &mut IdAlloc) -> ir::TypeId {
    intern_type(program, "Int", alloc)
}

fn expr(kind: ir::ExprKind, span: Span, alloc: &mut IdAlloc) -> ir::Expr {
    ir::Expr {
        node: ir::NodeId(alloc.next_node()),
        kind,
        span,
    }
}

fn variable(name: &str, span: Span, alloc: &mut IdAlloc) -> ir::Expr {
    expr(ir::ExprKind::Var(name.to_string()), span, alloc)
}

fn minus_one(span: Span, alloc: &mut IdAlloc) -> ir::Expr {
    let one = expr(ir::ExprKind::Int(1, None), span, alloc);
    let negated = ir::ExprKind::Unary {
        op: UnaryOp::Neg,
        expr: Box::new(one),
    };
    expr(negated, span, alloc)
}

fn binary(op: BinOp, lhs: ir::Expr, rhs: ir::Expr, alloc: &mut IdAlloc) -> ir::Expr {
    let span = lhs.span;
    let kind = ir::ExprKind::Binary {
        op,
        lhs: Box::new(lhs),
        rhs: Box::new(rhs),
    };
    expr(kind, span, alloc)
}

fn compare(op: BinOp, name: &str, rhs: ir::Expr, alloc: &mut IdAlloc) -> ir::Expr {
    let lhs = variable(name, rhs.span, alloc);
    binary(op, lhs, rhs, alloc)
}

fn binding(
    name: &str,
    expr: ir::Expr,
    mutable: bool,
    int: ir::TypeId,
    alloc: &mut IdAlloc,
) -> ir::Stmt {
    ir::Stmt::Let {
        symbol: ir::SymbolId(alloc.next_symbol()),
        name: name.to_string(),
        mutable,
        ty: Some(int),
        pattern: None,
        span: expr.span,
        expr,
    }
}
