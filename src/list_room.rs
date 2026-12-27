//! Loops that fill a list: `for i in a..b { v = vec.push(v, x); }` (SPEED-T7, #596).
//!
//! When each turn of a loop over a range pushes one element, the number of elements is
//! known before the loop. A list with room for them does not have to grow. This module
//! finds these loops and says for each other one what is missing. The ownership report
//! shows both.
//!
//! The proof only looks at the names of one function. `v` is a local variable, so nothing
//! else can change it: a closure and another thread have a value of their own.

use std::collections::{BTreeSet, HashMap};

use serde::Serialize;

use crate::ast::{decode_internal_const, BinOp, UnaryOp};
use crate::const_eval::IntKind;
use crate::driver::FrontendOutput;
use crate::ir;
use crate::lexer;
use crate::span::Span;
use crate::totality::{for_each_child, range_for_loop, Child, RangeForLoop};

/// The first `push` makes room for so many elements.
const FIRST_ROOM: i128 = 4;

/// No `Vec` has room for more elements: `AIC_RT_VEC_CAP_BITS` in the runtime.
const MOST_ROOM: i128 = (1 << 40) - 1;

/// How many constants can stand for each other. The checker refuses a cycle.
const MAX_CONSTANTS: usize = 64;

/// How sure the number of elements is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Count {
    /// The loop pushes one element on each turn. Only a panic can end it earlier.
    Exact,
    /// Not each turn pushes one, or the loop can end earlier.
    AtMost,
    Unknown,
}

/// What stops the compiler from making the room itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// A `while`, a `loop`, or a `for` over something else than `a..b`.
    NotARange,
    /// The loop has more than one `push` for the list.
    SeveralPushes,
    /// The `push` is in an `if`, a `match` or another block.
    ConditionalPush,
    /// The loop does something else with the list than reading an element or the length.
    ListUsed,
    /// `break`, `return`, `?`, `.await`, or a `continue` that jumps over the `push`.
    EarlyExit,
    /// The loop is in another loop or in a closure, and the list is older than that one.
    InnerLoop,
    /// The list does not start as an empty one, or it is a parameter.
    NotEmpty,
    /// Something uses the list between its `let` and the loop.
    UsedBefore,
    /// The program made room before the loop: `vec.reserve` or `new_vec_with_capacity`.
    HasRoom,
    /// The first `push` makes room for as many elements.
    FewElements,
    /// The ends of the range are not of the type `Int`.
    BoundNotInt,
    /// An end of the range is a call, or another expression with work of its own.
    BoundHasWork,
    /// `b - a` can be too large for an `Int`, and the loop would have no turn.
    CountCanOverflow,
    /// No `Vec` can have as many elements.
    CountTooLarge,
    /// The statement needs `std.vec.reserve`, and `std` is a variable here.
    NameTaken,
}

impl Reason {
    pub fn name(self) -> &'static str {
        match self {
            Reason::NotARange => "not_a_range",
            Reason::SeveralPushes => "several_pushes",
            Reason::ConditionalPush => "conditional_push",
            Reason::ListUsed => "list_used",
            Reason::EarlyExit => "early_exit",
            Reason::InnerLoop => "inner_loop",
            Reason::NotEmpty => "not_empty",
            Reason::UsedBefore => "used_before",
            Reason::HasRoom => "has_room",
            Reason::FewElements => "few_elements",
            Reason::BoundNotInt => "bound_not_int",
            Reason::BoundHasWork => "bound_has_work",
            Reason::CountCanOverflow => "count_can_overflow",
            Reason::CountTooLarge => "count_too_large",
            Reason::NameTaken => "name_taken",
        }
    }
}

/// A list that a loop fills.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilledList {
    pub list: String,
    pub ty: String,
    pub loop_span: Span,
    /// The first `push` for the list.
    pub push_span: Span,
    pub count: Count,
    /// The number of turns, as the source can write it before the loop. `None` when it
    /// has no such form, or when an `Int` cannot have the number.
    pub bound: Option<String>,
    /// The number of turns when both ends are constants.
    pub elements: Option<u128>,
    /// The statement to write before the loop.
    pub suggestion: Option<String>,
    pub reasons: BTreeSet<Reason>,
}

/// The functions of `std.vec` that the analysis knows.
#[derive(Debug, Default)]
struct VecFunctions {
    push: Option<ir::SymbolId>,
    new: Option<ir::SymbolId>,
    len: Option<ir::SymbolId>,
    reserve: Option<ir::SymbolId>,
    with_capacity: Option<ir::SymbolId>,
}

/// Finds the lists that the loops of a program fill.
pub struct Finder<'a> {
    front: &'a FrontendOutput,
    vec: VecFunctions,
    /// The constants of the modules.
    constants: HashMap<&'a str, &'a ir::Expr>,
    /// The program has a method `reserve` of its own. `v.reserve(n)` can mean that one.
    has_other_reserve: bool,
}

impl<'a> Finder<'a> {
    pub fn new(front: &'a FrontendOutput) -> Self {
        let mut vec = VecFunctions::default();
        let mut constants = HashMap::new();
        let mut has_other_reserve = false;
        for (item, module) in front.ir.items.iter().zip(&front.item_modules) {
            let is_vec = module.as_ref().is_some_and(|it| it == &["std", "vec"]);
            for function in item.functions() {
                has_other_reserve |= function.name.ends_with("::reserve");
                if let Some(name) = decode_internal_const(&function.name) {
                    constants.extend(function.body.tail.as_deref().map(|value| (name, value)));
                }
            }
            if let ir::Item::Trait(it) = item {
                has_other_reserve |= it.methods.iter().any(|it| it.name.ends_with("reserve"));
            }
            for function in item.functions().iter().filter(|_| is_vec) {
                match function.name.as_str() {
                    "push" => vec.push = Some(function.symbol),
                    "new_vec" => vec.new = Some(function.symbol),
                    "vec_len" => vec.len = Some(function.symbol),
                    "reserve" => vec.reserve = Some(function.symbol),
                    "new_vec_with_capacity" => vec.with_capacity = Some(function.symbol),
                    _ => {}
                }
            }
        }
        Self {
            front,
            vec,
            constants,
            has_other_reserve,
        }
    }

    /// The lists that the loops of `function` fill, in the order of the loops. `text` is
    /// the file with the function.
    pub fn lists_of(&self, function: &'a ir::Function, text: &str) -> Vec<FilledList> {
        let mut walk = Walk {
            finder: self,
            text,
            locals: Vec::new(),
            loops: 0,
            found: Vec::new(),
        };
        for param in &function.params {
            walk.declare(&param.name, None);
        }
        walk.block(&function.body);
        walk.found
    }

    fn is_call_of(&self, expr: &ir::Expr, function: Option<ir::SymbolId>) -> bool {
        matches!(&expr.kind, ir::ExprKind::Call { symbol: Some(symbol), .. }
            if Some(*symbol) == function)
    }

    /// The list and the element of `vec.push(list, element)`.
    fn push<'e>(&self, expr: &'e ir::Expr) -> Option<(&'e ir::Expr, &'e ir::Expr)> {
        match &expr.kind {
            ir::ExprKind::Call {
                args, arg_names, ..
            } if self.is_call_of(expr, self.vec.push) && arg_names.iter().all(Option::is_none) => {
                match args.as_slice() {
                    [list, element] => Some((list, element)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The list of `vec.vec_len(list)`.
    fn len_of<'e>(&self, expr: &'e ir::Expr) -> Option<&'e ir::Expr> {
        match &expr.kind {
            ir::ExprKind::Call { args, .. } if self.is_call_of(expr, self.vec.len) => {
                match args.as_slice() {
                    [list] => Some(list),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Whether the value of `expr` is a length, so it is never below 0.
    fn is_length(&self, expr: &ir::Expr) -> bool {
        self.len_of(expr).is_some()
            || matches!(&expr.kind, ir::ExprKind::FieldAccess { base, field }
                if field == "len" && self.is_list(base))
    }

    fn is_list(&self, expr: &ir::Expr) -> bool {
        let ty = self.front.typecheck.expr_types.get(&expr.node);
        ty.is_some_and(|ty| ty.starts_with("Vec["))
    }

    /// Whether a program can compute `expr` once more, with the same result and without
    /// work that somebody notices.
    fn is_plain(&self, expr: &ir::Expr) -> bool {
        match &expr.kind {
            ir::ExprKind::Int(..) | ir::ExprKind::Var(_) => true,
            ir::ExprKind::FieldAccess { base, .. } => self.is_plain(base),
            ir::ExprKind::Unary {
                op: UnaryOp::Neg,
                expr,
            } => self.is_plain(expr),
            ir::ExprKind::Binary {
                op: BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod,
                lhs,
                rhs,
            } => self.is_plain(lhs) && self.is_plain(rhs),
            _ => self.len_of(expr).is_some_and(|list| self.is_plain(list)),
        }
    }

    fn is_int(&self, expr: &ir::Expr) -> bool {
        let kind = self.front.ir.integer_types.get(&expr.node).copied();
        kind.is_some() && kind == IntKind::from_type_name("Int")
    }
}

/// A name that the code at a place can use.
struct Local<'a> {
    name: String,
    init: Option<&'a ir::Expr>,
    /// How many loops are around the declaration.
    loops: usize,
    is_used: bool,
    has_room: bool,
}

struct Walk<'a, 't> {
    finder: &'t Finder<'a>,
    text: &'t str,
    locals: Vec<Local<'a>>,
    /// The loops and the closures around the place. Both can run more than once.
    loops: usize,
    found: Vec<FilledList>,
}

impl<'a> Walk<'a, '_> {
    fn declare(&mut self, name: &str, init: Option<&'a ir::Expr>) {
        let with_capacity = self.finder.vec.with_capacity;
        self.locals.push(Local {
            name: name.to_string(),
            init,
            loops: self.loops,
            is_used: false,
            has_room: init.is_some_and(|init| self.finder.is_call_of(init, with_capacity)),
        });
    }

    fn local(&self, name: &str) -> Option<&Local<'a>> {
        self.locals.iter().rev().find(|local| local.name == name)
    }

    fn local_mut(&mut self, name: &str) -> Option<&mut Local<'a>> {
        self.locals
            .iter_mut()
            .rev()
            .find(|local| local.name == name)
    }

    fn mark_used(&mut self, name: &str) {
        if let Some(local) = self.local_mut(name) {
            local.is_used = true;
        }
    }

    fn block(&mut self, block: &'a ir::Block) {
        let outside = self.locals.len();
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        if let Some(tail) = &block.tail {
            self.expr(tail);
        }
        self.locals.truncate(outside);
    }

    fn stmt(&mut self, stmt: &'a ir::Stmt) {
        match stmt {
            ir::Stmt::Let {
                name,
                pattern,
                expr,
                ..
            } => {
                self.expr(expr);
                self.declare(name, Some(expr));
                if let Some(pattern) = pattern {
                    self.pattern(pattern);
                }
            }
            ir::Stmt::Assign { target, expr, .. } => {
                self.expr(expr);
                self.mark_used(target);
                if self.finder.is_call_of(expr, self.finder.vec.reserve) {
                    if let Some(local) = self.local_mut(target) {
                        local.has_room = true;
                    }
                }
            }
            ir::Stmt::Expr { expr, .. } | ir::Stmt::Assert { expr, .. } => self.expr(expr),
            ir::Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    self.expr(expr);
                }
            }
        }
    }

    fn pattern(&mut self, pattern: &ir::Pattern) {
        for name in names_in(pattern) {
            self.declare(name, None);
        }
    }

    fn expr(&mut self, expr: &'a ir::Expr) {
        match &expr.kind {
            ir::ExprKind::Var(name) => self.mark_used(name),
            ir::ExprKind::While { cond, body, .. } => {
                self.filled(expr, body);
                self.loops += 1;
                self.expr(cond);
                self.block(body);
                self.loops -= 1;
            }
            ir::ExprKind::Loop { body, .. } => {
                self.filled(expr, body);
                self.loops += 1;
                self.block(body);
                self.loops -= 1;
            }
            ir::ExprKind::Match { expr, arms } => {
                self.expr(expr);
                for arm in arms {
                    let outside = self.locals.len();
                    self.pattern(&arm.pattern);
                    if let Some(guard) = &arm.guard {
                        self.expr(guard);
                    }
                    self.expr(&arm.body);
                    self.locals.truncate(outside);
                }
            }
            ir::ExprKind::Closure { params, body, .. } => {
                let outside = self.locals.len();
                self.loops += 1;
                for param in params {
                    self.declare(&param.name, None);
                }
                self.block(body);
                self.loops -= 1;
                self.locals.truncate(outside);
            }
            _ => for_each_child(expr, &mut |child| match child {
                Child::Expr(expr) => self.expr(expr),
                Child::Block(block) => self.block(block),
            }),
        }
    }

    /// Adds the lists that a `push` in the loop fills. A `push` in a loop inside belongs
    /// to that one.
    fn filled(&mut self, expr: &'a ir::Expr, body: &'a ir::Block) {
        let mut pushes = Pushes {
            finder: self.finder,
            found: Vec::new(),
            declared: BTreeSet::new(),
            loops: 0,
        };
        pushes.block(body);
        let Pushes {
            found, declared, ..
        } = pushes;
        let mut seen = BTreeSet::new();
        for push in &found {
            let is_known = self.local(push.list).is_some() && !declared.contains(push.list);
            if push.is_inside || !is_known || !seen.insert(push.list) {
                continue;
            }
            let of_list = found.iter().filter(|it| it.list == push.list);
            let pushes: Vec<ir::NodeId> = of_list.map(|it| it.call.node).collect();
            let filled = self.filled_list(expr, body, push, &pushes);
            self.found.push(filled);
        }
    }

    fn filled_list(
        &self,
        expr: &'a ir::Expr,
        body: &'a ir::Block,
        push: &Push<'a>,
        pushes: &[ir::NodeId],
    ) -> FilledList {
        let ty = self.finder.front.typecheck.expr_types.get(&push.call.node);
        let mut filled = FilledList {
            list: push.list.to_string(),
            ty: ty.cloned().unwrap_or_default(),
            loop_span: expr.span,
            push_span: push.call.span,
            count: Count::Unknown,
            bound: None,
            elements: None,
            suggestion: None,
            reasons: BTreeSet::new(),
        };
        let reasons = &mut filled.reasons;
        let Some(range) = range_for_loop(body).filter(|it| it.terminates) else {
            reasons.insert(Reason::NotARange);
            return filled;
        };
        let at = range.body.iter().position(|stmt| is_push(stmt, push.call));
        if pushes.len() > 1
            || !matches!(self.finder.push(push.call), Some((list, _)) if is_name(list, push.list))
        {
            reasons.insert(Reason::SeveralPushes);
        } else if at.is_none() {
            reasons.insert(Reason::ConditionalPush);
        }
        let mut uses = Uses {
            finder: self.finder,
            list: push.list,
            pushes,
            is_used: false,
        };
        uses.body(&range);
        if uses.is_used {
            reasons.insert(Reason::ListUsed);
        }
        let label = match &expr.kind {
            ir::ExprKind::Loop { label, .. } => label.as_deref(),
            _ => None,
        };
        if can_leave(&range, at, label) {
            reasons.insert(Reason::EarlyExit);
        }
        let is_known =
            |reason: &Reason| matches!(reason, Reason::ConditionalPush | Reason::EarlyExit);
        filled.count = match (reasons.is_empty(), reasons.iter().all(is_known)) {
            (true, _) => Count::Exact,
            (_, true) => Count::AtMost,
            _ => Count::Unknown,
        };
        if let Some(local) = self.local(push.list) {
            let is_empty = |init: &ir::Expr| self.finder.is_call_of(init, self.finder.vec.new);
            if local.loops < self.loops {
                reasons.insert(Reason::InnerLoop);
            } else if local.has_room {
                reasons.insert(Reason::HasRoom);
            } else if !local.init.is_some_and(is_empty) {
                reasons.insert(Reason::NotEmpty);
            } else if local.is_used {
                reasons.insert(Reason::UsedBefore);
            }
        }
        if filled.count != Count::Unknown {
            self.turns(&range, &mut filled);
        }
        if filled.count == Count::Exact && !filled.reasons.contains(&Reason::InnerLoop) {
            self.suggest(push.call, &mut filled);
        }
        filled
    }

    /// The number of turns of `for i in a..b`, as a number and as text.
    fn turns(&self, range: &RangeForLoop, filled: &mut FilledList) {
        let init = |name: &str| self.local(name).and_then(|local| local.init);
        let (Some(start), Some(end)) = (init(&range.counter), init(&range.end)) else {
            return;
        };
        let last = i128::from(range.is_inclusive);
        let reasons = &mut filled.reasons;
        let known = self.value(start).zip(self.value(end));
        let known = known.map(|(from, to)| (to - from + last).max(0));
        filled.elements = known.and_then(|count| u128::try_from(count).ok());
        match known {
            Some(..=FIRST_ROOM) => drop(reasons.insert(Reason::FewElements)),
            Some(..=MOST_ROOM) | None => {}
            Some(_) => drop(reasons.insert(Reason::CountTooLarge)),
        }
        if known.is_some_and(|count| i64::try_from(count).is_err()) {
            return;
        }
        if let (Some(count), Some(_), Some(_)) = (known, constant(start), constant(end)) {
            filled.bound = Some(count.to_string());
            return;
        }
        if !self.finder.is_int(end) {
            reasons.insert(Reason::BoundNotInt);
            return;
        }
        if !self.finder.is_plain(start) || !self.finder.is_plain(end) {
            reasons.insert(Reason::BoundHasWork);
            return;
        }
        let text = |expr: &ir::Expr| {
            let text = self.one_line(expr.span)?;
            Some(match expr.kind {
                ir::ExprKind::Binary { .. } => format!("({text})"),
                _ => text,
            })
        };
        let (Some(from), Some(to)) = (text(start), text(end)) else {
            return;
        };
        let Some(from_number) = constant(start) else {
            // Both ends can be far from each other, in the wrong order.
            if known.is_none() {
                reasons.insert(Reason::CountCanOverflow);
            }
            let one = if range.is_inclusive { " + 1" } else { "" };
            filled.bound = Some(format!("{to} - {from}{one}"));
            return;
        };
        let more = last - from_number;
        // A sum that is too large belongs to a loop that no memory is enough for.
        let can_overflow = more < 0 && !self.finder.is_length(end) && known.is_none();
        let is_number = i64::try_from(more.unsigned_abs()).is_ok();
        if can_overflow || !is_number {
            reasons.insert(Reason::CountCanOverflow);
        }
        filled.bound = is_number.then(|| match more {
            0 => self.one_line(end.span).unwrap_or(to),
            1.. => format!("{to} + {more}"),
            _ => format!("{to} - {}", more.unsigned_abs()),
        });
    }

    /// The value of a number or of constants, when an `Int` can have it and each part.
    fn value(&self, expr: &ir::Expr) -> Option<i128> {
        self.value_through(expr, 0)
    }

    /// `depth` counts the constants around `expr`. In the value of a constant, no name
    /// is a local one.
    fn value_through(&self, expr: &ir::Expr, depth: usize) -> Option<i128> {
        let value = |expr: &ir::Expr| self.value_through(expr, depth);
        let number = match &expr.kind {
            ir::ExprKind::Int(number, _) => i128::try_from(*number).ok()?,
            ir::ExprKind::Unary {
                op: UnaryOp::Neg,
                expr,
            } => match constant(expr) {
                // `-9223372036854775808` is an `Int`, and the number in it is not.
                Some(number) => number.checked_neg()?,
                None => value(expr)?.checked_neg()?,
            },
            ir::ExprKind::Binary { op, lhs, rhs } => {
                let (left, right) = (value(lhs)?, value(rhs)?);
                match op {
                    BinOp::Add => left.checked_add(right)?,
                    BinOp::Sub => left.checked_sub(right)?,
                    BinOp::Mul => left.checked_mul(right)?,
                    _ => return None,
                }
            }
            ir::ExprKind::Var(name) if depth < MAX_CONSTANTS => {
                if depth == 0 && self.local(name).is_some() {
                    return None;
                }
                self.value_through(self.finder.constants.get(name.as_str())?, depth + 1)?
            }
            _ => return None,
        };
        i64::try_from(number).ok().map(i128::from)
    }

    /// The source at `span` in one line and without comments.
    fn one_line(&self, span: Span) -> Option<String> {
        let text = self.text.get(span.start..span.end)?;
        let (tokens, _) = lexer::lex(text, "");
        let mut line = String::new();
        let mut last = 0;
        for token in tokens.iter().filter(|it| it.span.start < it.span.end) {
            if last > 0 && token.span.start > last {
                line.push(' ');
            }
            line.push_str(text.get(token.span.start..token.span.end)?);
            last = token.span.end;
        }
        Some(line)
    }

    /// Finds the statement with `reserve`, or the reason why there is none.
    fn suggest(&self, call: &ir::Expr, filled: &mut FilledList) {
        let useless = [
            Reason::HasRoom,
            Reason::FewElements,
            Reason::CountCanOverflow,
            Reason::CountTooLarge,
        ];
        let Some(bound) = &filled.bound else {
            return;
        };
        if useless.iter().any(|it| filled.reasons.contains(it)) {
            return;
        }
        let list = &filled.list;
        match self.reserve(call) {
            Some(Reserve::Method) => {
                filled.suggestion = Some(format!("{list} = {list}.reserve({bound});"));
            }
            Some(Reserve::Of(module)) => {
                filled.suggestion = Some(format!("{list} = {module}.reserve({list}, {bound});"));
            }
            None => drop(filled.reasons.insert(Reason::NameTaken)),
        }
    }

    /// How the program can call `reserve` before the loop. It has the form of `call`,
    /// which is a `push`, when `reserve` means the function of `std.vec` in that form.
    fn reserve(&self, call: &ir::Expr) -> Option<Reserve> {
        let ir::ExprKind::Call { callee, args, .. } = &call.kind else {
            return None;
        };
        // The receiver is in front of the name of a method.
        let is_method = args
            .first()
            .is_some_and(|list| list.span.start <= callee.span.start);
        match &callee.kind {
            ir::ExprKind::FieldAccess { .. } if is_method && !self.finder.has_other_reserve => {
                Some(Reserve::Method)
            }
            ir::ExprKind::FieldAccess { base, .. } if !is_method => {
                module_path(base).map(Reserve::Of)
            }
            // A name such as `reserve` can belong to another function of the program.
            _ => {
                let is_free = self.local("std").is_none();
                is_free.then(|| Reserve::Of("std.vec".to_string()))
            }
        }
    }
}

/// The two forms of a call of `reserve`.
enum Reserve {
    /// `list.reserve(n)`
    Method,
    /// `module.reserve(list, n)`
    Of(String),
}

/// `std.vec` in `std.vec.push`.
fn module_path(expr: &ir::Expr) -> Option<String> {
    match &expr.kind {
        ir::ExprKind::Var(name) => Some(name.clone()),
        ir::ExprKind::FieldAccess { base, field } => {
            Some(format!("{}.{field}", module_path(base)?))
        }
        _ => None,
    }
}

/// The value of a number in the source.
fn constant(expr: &ir::Expr) -> Option<i128> {
    match &expr.kind {
        ir::ExprKind::Int(value, _) => i128::try_from(*value).ok(),
        ir::ExprKind::Unary {
            op: UnaryOp::Neg,
            expr,
        } => constant(expr)?.checked_neg(),
        _ => None,
    }
}

fn is_name(expr: &ir::Expr, name: &str) -> bool {
    matches!(&expr.kind, ir::ExprKind::Var(it) if it == name)
}

/// Whether `stmt` is `list = call;`.
fn is_push(stmt: &ir::Stmt, call: &ir::Expr) -> bool {
    matches!(stmt, ir::Stmt::Assign { expr, .. } if expr.node == call.node)
}

fn names_in(pattern: &ir::Pattern) -> Vec<&str> {
    match &pattern.kind {
        ir::PatternKind::Var(name) => vec![name],
        ir::PatternKind::Or { patterns } | ir::PatternKind::Variant { args: patterns, .. } => {
            patterns.iter().flat_map(names_in).collect()
        }
        ir::PatternKind::Struct { fields, .. } => {
            let fields = fields.iter();
            fields.flat_map(|field| names_in(&field.pattern)).collect()
        }
        ir::PatternKind::Binding { name, pattern } => {
            let mut names = names_in(pattern);
            names.push(name);
            names
        }
        _ => Vec::new(),
    }
}

/// `list = vec.push(list, x);`
struct Push<'a> {
    list: &'a str,
    call: &'a ir::Expr,
    /// The place is in another loop inside of the loop.
    is_inside: bool,
}

/// Collects the pushes in the body of a loop and the names that the body declares.
struct Pushes<'a, 't> {
    finder: &'t Finder<'a>,
    found: Vec<Push<'a>>,
    declared: BTreeSet<&'a str>,
    loops: usize,
}

impl<'a> Pushes<'a, '_> {
    fn block(&mut self, block: &'a ir::Block) {
        for stmt in &block.stmts {
            match stmt {
                ir::Stmt::Let {
                    name,
                    pattern,
                    expr,
                    ..
                } => {
                    self.declared.insert(name);
                    if let Some(pattern) = pattern {
                        self.declared.extend(names_in(pattern));
                    }
                    self.expr(expr);
                }
                ir::Stmt::Assign {
                    target,
                    path,
                    op: None,
                    expr,
                    ..
                } if path.is_empty() && self.fills(expr, target) => {
                    self.found.push(Push {
                        list: target,
                        call: expr,
                        is_inside: self.loops > 0,
                    });
                    self.expr(expr);
                }
                ir::Stmt::Assign { expr, .. }
                | ir::Stmt::Expr { expr, .. }
                | ir::Stmt::Assert { expr, .. } => self.expr(expr),
                ir::Stmt::Return { expr, .. } => {
                    if let Some(expr) = expr {
                        self.expr(expr);
                    }
                }
            }
        }
        if let Some(tail) = &block.tail {
            self.expr(tail);
        }
    }

    /// Whether `expr` is `vec.push(list, x)`, also with another `push` in the place of
    /// `list`.
    fn fills(&self, expr: &ir::Expr, list: &str) -> bool {
        self.finder
            .push(expr)
            .is_some_and(|(of, _)| is_name(of, list) || self.fills(of, list))
    }

    fn expr(&mut self, expr: &'a ir::Expr) {
        let is_loop = matches!(
            expr.kind,
            ir::ExprKind::Loop { .. } | ir::ExprKind::While { .. }
        );
        match &expr.kind {
            ir::ExprKind::Match { arms, .. } => {
                let names = arms.iter().flat_map(|arm| names_in(&arm.pattern));
                self.declared.extend(names);
            }
            ir::ExprKind::Closure { params, .. } => {
                let names = params.iter().map(|param| param.name.as_str());
                self.declared.extend(names);
            }
            _ => {}
        }
        self.loops += usize::from(is_loop);
        for_each_child(expr, &mut |child| match child {
            Child::Expr(expr) => self.expr(expr),
            Child::Block(block) => self.block(block),
        });
        self.loops -= usize::from(is_loop);
    }
}

/// Whether the body of a loop does more with the list than each `push`, reading an element
/// and reading the length.
struct Uses<'a, 't> {
    finder: &'t Finder<'a>,
    list: &'t str,
    pushes: &'t [ir::NodeId],
    is_used: bool,
}

impl Uses<'_, '_> {
    fn body(&mut self, range: &RangeForLoop) {
        for stmt in range.body {
            self.stmt(stmt);
        }
        if let Some(tail) = range.tail {
            self.expr(tail);
        }
    }

    fn block(&mut self, block: &ir::Block) {
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        if let Some(tail) = &block.tail {
            self.expr(tail);
        }
    }

    fn stmt(&mut self, stmt: &ir::Stmt) {
        match stmt {
            ir::Stmt::Assign { target, expr, .. } => {
                self.is_used |= target == self.list && !self.pushes.contains(&expr.node);
                self.expr(expr);
            }
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => self.expr(expr),
            ir::Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    self.returned(expr);
                }
            }
        }
    }

    /// `return list;` ends the loop, so it changes nothing for the turns before.
    fn returned(&mut self, expr: &ir::Expr) {
        if !is_name(expr, self.list) {
            self.expr(expr);
        }
    }

    fn expr(&mut self, expr: &ir::Expr) {
        let is_list = |it: &ir::Expr| is_name(it, self.list);
        if is_list(expr) {
            self.is_used = true;
            return;
        }
        if self.pushes.contains(&expr.node) {
            let mut step = expr;
            while let Some((list, element)) = self.finder.push(step) {
                self.expr(element);
                step = list;
            }
            return;
        }
        if let Some((_, index)) = ir::element_read(expr).filter(|(list, _)| is_list(list)) {
            return self.expr(index);
        }
        if self.finder.len_of(expr).is_some_and(is_list) {
            return;
        }
        if let ir::ExprKind::Return { expr: Some(expr) } = &expr.kind {
            return self.returned(expr);
        }
        if matches!(&expr.kind, ir::ExprKind::FieldAccess { base, field }
            if field == "len" && is_list(base))
        {
            return;
        }
        for_each_child(expr, &mut |child| match child {
            Child::Expr(expr) => self.expr(expr),
            Child::Block(block) => self.block(block),
        });
    }
}

/// Whether the body of the loop can end the loop, or start the next turn before the
/// statement `push`.
fn can_leave(range: &RangeForLoop, push: Option<usize>, label: Option<&str>) -> bool {
    let mut exits = Exits {
        label,
        loops: 0,
        labels: Vec::new(),
        has_pushed: false,
        found: false,
    };
    for (at, stmt) in range.body.iter().enumerate() {
        exits.has_pushed = push.is_some_and(|push| at > push);
        exits.stmt(stmt);
    }
    exits.has_pushed = push.is_some();
    if let Some(tail) = range.tail {
        exits.expr(tail);
    }
    exits.found
}

struct Exits<'a> {
    /// The label of the loop.
    label: Option<&'a str>,
    /// The loops inside of the loop that are around the place.
    loops: usize,
    labels: Vec<&'a str>,
    has_pushed: bool,
    found: bool,
}

impl<'a> Exits<'a> {
    fn block(&mut self, block: &'a ir::Block) {
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        if let Some(tail) = &block.tail {
            self.expr(tail);
        }
    }

    fn stmt(&mut self, stmt: &'a ir::Stmt) {
        match stmt {
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Assign { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => self.expr(expr),
            ir::Stmt::Return { .. } => self.found = true,
        }
    }

    /// Whether `break` or `continue` belongs to a loop inside.
    fn is_inside(&self, label: Option<&str>) -> bool {
        match label {
            None => self.loops > 0,
            Some(label) => self.labels.contains(&label),
        }
    }

    fn expr(&mut self, expr: &'a ir::Expr) {
        match &expr.kind {
            ir::ExprKind::Return { .. } | ir::ExprKind::Try { .. } | ir::ExprKind::Await { .. } => {
                self.found = true;
                return;
            }
            ir::ExprKind::Break { label, .. } => {
                self.found |= !self.is_inside(label.as_deref());
            }
            ir::ExprKind::Continue { label } => {
                let label = label.as_deref();
                let is_next_turn = label.is_none() || label == self.label;
                self.found |= !self.is_inside(label) && !(is_next_turn && self.has_pushed);
            }
            // What leaves a closure stays in the loop.
            ir::ExprKind::Closure { .. } => return,
            _ => {}
        }
        let label = match &expr.kind {
            ir::ExprKind::Loop { label, .. } | ir::ExprKind::While { label, .. } => {
                self.loops += 1;
                Some(label.as_deref())
            }
            _ => None,
        };
        self.labels.extend(label.flatten());
        for_each_child(expr, &mut |child| match child {
            Child::Expr(expr) => self.expr(expr),
            Child::Block(block) => self.block(block),
        });
        if let Some(label) = label {
            self.loops -= 1;
            if label.is_some() {
                self.labels.pop();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MOST_ROOM;

    #[test]
    fn the_runtime_has_the_same_limit() {
        let runtime = include_str!("codegen/runtime/part01.c");
        let line = "#define AIC_RT_VEC_CAP_BITS 40\n";
        assert!(runtime.contains(line));
        assert_eq!(MOST_ROOM, (1 << 40) - 1);
    }
}
